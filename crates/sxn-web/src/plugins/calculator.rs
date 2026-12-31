//! The calculator: upstream evaluates the query with mathjs in the browser
//! (`client/simple/src/js/plugin/Calculator.ts`); this is the same subset of
//! mathjs on the server, with the precedence of its parser: `+ - * / % mod ^
//! !`, the percentage (`100 + 10%`), implicit multiplication (`2pi`, tighter
//! than `*` and `/`), the constants `e` and `pi` and the functions abs, exp,
//! factorial, gcd, lcm, log, log10, log1p, log2, mod, nthRoot, pow, round,
//! sign and sqrt.

use async_trait::async_trait;
use sxn_core::model::Answer;

use super::{numbers, Plugin, PluginInfo, PluginRequest};

/// Parses and solves mathematical expressions.
pub struct Calculator;

#[async_trait]
impl Plugin for Calculator {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "calculator",
            name: "Calculator",
            description: "Parses and solves mathematical expressions.",
            preference_section: Some("query"),
            examples: &["(3 + 5) / 2", "e ^ 2 + pi", "gcd(48, 18) + lcm(4, 5)"],
            keywords: &[],
        }
    }

    async fn post_search(&self, request: &PluginRequest<'_>) -> Vec<Answer> {
        let query = request.query.trim();
        // a long expression is not a search, and it could keep the server busy
        if request.pageno > 1 || query.is_empty() || query.len() > 100 {
            return Vec::new();
        }
        let (decimal, _) = numbers::symbols(request.locale);
        let expression = if decimal == ',' {
            decimal_commas(query)
        } else {
            query.to_string()
        };
        // a number alone is not a calculation
        if expression.parse::<f64>().is_ok() {
            return Vec::new();
        }
        let Some(value) = evaluate(&expression) else {
            return Vec::new();
        };
        let mut value = format_number(value);
        if decimal == ',' {
            value = value.replace('.', ",");
        }
        vec![super::answer(format!("{query} = {value}"))]
    }
}

/// `1,5` -> `1.5`: in a locale with a decimal comma, a comma between two
/// digits is the decimal symbol; inside the parentheses of a function call
/// it stays the argument separator like in mathjs (`log(8,2)`, `gcd(4, 6)`).
fn decimal_commas(query: &str) -> String {
    let chars: Vec<char> = query.chars().collect();
    let digit = |index: Option<usize>| {
        index
            .and_then(|i| chars.get(i))
            .is_some_and(char::is_ascii_digit)
    };
    // for each open parenthesis: is it the one of a function call?
    let mut calls: Vec<bool> = Vec::new();
    let mut converted = String::with_capacity(query.len());
    for (i, c) in chars.iter().enumerate() {
        match c {
            '(' => {
                // a name (`log10`) right before it: a call
                let name = chars[..i]
                    .iter()
                    .rev()
                    .take_while(|c| c.is_ascii_alphanumeric());
                calls.push(name.last().is_some_and(char::is_ascii_alphabetic));
            }
            ')' => {
                calls.pop();
            }
            ',' if calls.last() != Some(&true) && digit(i.checked_sub(1)) && digit(Some(i + 1)) => {
                converted.push('.');
                continue;
            }
            _ => {}
        }
        converted.push(*c);
    }
    converted
}

/// The value as JavaScript writes it, rounded to 15 significant digits: the
/// binary64 format loses precision above (upstream b5605b8,
/// `Number(value.toPrecision(15))`).
pub fn format_number(value: f64) -> String {
    let value: f64 = format!("{value:.14e}").parse().unwrap_or(value);
    if value == 0.0 {
        return "0".into();
    }
    if value.abs() >= 1e21 || value.abs() < 1e-6 {
        let text = format!("{value:e}");
        return match text.split_once('e') {
            Some((mantissa, exponent)) if !exponent.starts_with('-') => {
                format!("{mantissa}e+{exponent}")
            }
            _ => text,
        };
    }
    value.to_string()
}

/// Evaluate an expression; `None`: not an expression, or no finite number.
pub fn evaluate(expression: &str) -> Option<f64> {
    let tokens = tokenize(expression)?;
    let mut parser = Parser { tokens, index: 0 };
    let value = parser.expression()?;
    (parser.index == parser.tokens.len() && value.is_finite()).then_some(value)
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Name(String),
    Op(char),
}

fn tokenize(input: &str) -> Option<Vec<Token>> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit)) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            // 1e5, 2.5e-3
            if matches!(chars.get(i), Some('e' | 'E')) {
                let sign = usize::from(matches!(chars.get(i + 1), Some('+' | '-')));
                if chars.get(i + 1 + sign).is_some_and(char::is_ascii_digit) {
                    i += 1 + sign;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let number: String = chars[start..i].iter().collect();
            tokens.push(Token::Number(number.parse().ok()?));
        } else if c.is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            tokens.push(Token::Name(chars[start..i].iter().collect()));
        } else if "+-*/%^!(),".contains(c) {
            tokens.push(Token::Op(c));
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else {
            return None;
        }
    }
    (!tokens.is_empty()).then_some(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    index: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.index)
    }

    fn eat(&mut self, op: char) -> bool {
        let found = self.peek() == Some(&Token::Op(op));
        if found {
            self.index += 1;
        }
        found
    }

    /// `multiplication ((+|-) multiplication)*`; mathjs `parseAddSubtract`:
    /// a percentage alone on the right is one of the left (`100 + 10%`).
    fn expression(&mut self) -> Option<f64> {
        let mut value = self.multiplication()?.0;
        loop {
            let sign = if self.eat('+') {
                1.0
            } else if self.eat('-') {
                -1.0
            } else {
                return Some(value);
            };
            let (operand, node) = self.multiplication()?;
            let operand = if node == Node::Percentage {
                value * operand
            } else {
                operand
            };
            value += sign * operand;
        }
    }

    /// `implicit ((*|/|%|mod) implicit)*`
    fn multiplication(&mut self) -> Parsed {
        let (mut value, mut node) = self.implicit()?;
        loop {
            let operator = if self.eat('*') || self.eat('/') || self.eat('%') {
                self.tokens[self.index - 1].clone()
            } else if self.peek() == Some(&Token::Name("mod".into())) {
                self.index += 1;
                Token::Op('%')
            } else {
                return Some((value, node));
            };
            let right = self.implicit()?.0;
            value = match operator {
                Token::Op('*') => value * right,
                Token::Op('/') => value / right,
                _ => modulo(value, right),
            };
            node = Node::Operator;
        }
    }

    /// mathjs `parseImplicitMultiplication`: tighter than `*` and `/`
    /// (`pi / 2 pi` is `pi / (2 pi)`); a number only follows a name, a call,
    /// parentheses or a factorial (`(1 + 2) 3`, not `2 3`).
    fn implicit(&mut self) -> Parsed {
        let (mut value, mut node) = self.rule2()?;
        let mut last = node;
        loop {
            let follows = match self.peek() {
                Some(Token::Name(name)) => name != "mod",
                Some(Token::Op('(')) => true,
                Some(Token::Number(_)) => matches!(last, Node::Other | Node::Factorial),
                _ => false,
            };
            if !follows {
                return Some((value, node));
            }
            let (right, right_node) = self.rule2()?;
            value *= right;
            node = Node::Operator;
            last = right_node;
        }
    }

    /// mathjs `parseRule2`: a number divided by a number that a name or a
    /// parenthesis follows is one factor (`1/2x` is `(1/2) x`).
    fn rule2(&mut self) -> Parsed {
        let (mut value, mut node) = self.percentage()?;
        let mut last = node;
        let at = |parser: &Self, offset: usize| parser.tokens.get(parser.index + offset).cloned();
        while matches!(last, Node::Constant | Node::SignedConstant)
            && at(self, 0) == Some(Token::Op('/'))
            && matches!(at(self, 1), Some(Token::Number(_)))
            && match at(self, 2) {
                Some(Token::Name(name)) => name != "mod",
                Some(Token::Op('(')) => true,
                _ => false,
            }
        {
            self.index += 1;
            let (right, right_node) = self.percentage()?;
            value /= right;
            node = Node::Operator;
            last = right_node;
        }
        Some((value, node))
    }

    /// mathjs `parsePercentage`: `x%` that no operand follows is `x / 100`
    /// (`50%`); with an operand `%` is the modulo.
    fn percentage(&mut self) -> Parsed {
        let (value, node) = self.unary()?;
        if self.peek() != Some(&Token::Op('%')) {
            return Some((value, node));
        }
        let start = self.index;
        self.index += 1;
        let operand = self.unary().is_some();
        self.index = start;
        if operand {
            return Some((value, node));
        }
        self.index += 1;
        Some((value / 100.0, Node::Percentage))
    }

    /// `-x^2` is `-(x^2)` like mathjs.
    fn unary(&mut self) -> Parsed {
        let sign = if self.eat('-') {
            -1.0
        } else if self.eat('+') {
            1.0
        } else {
            return self.power();
        };
        let (value, node) = self.unary()?;
        let node = if node == Node::Constant {
            Node::SignedConstant
        } else {
            Node::Operator
        };
        Some((sign * value, node))
    }

    /// `postfix (^ unary)?`, right associative.
    fn power(&mut self) -> Parsed {
        let (base, node) = self.postfix()?;
        if self.eat('^') {
            return Some((base.powf(self.unary()?.0), Node::Operator));
        }
        Some((base, node))
    }

    /// `atom !*`
    fn postfix(&mut self) -> Parsed {
        let (mut value, mut node) = self.atom()?;
        while self.eat('!') {
            value = factorial(value)?;
            node = Node::Factorial;
        }
        Some((value, node))
    }

    fn atom(&mut self) -> Parsed {
        let value = match self.peek().cloned()? {
            Token::Number(value) => {
                self.index += 1;
                return Some((value, Node::Constant));
            }
            Token::Op('(') => {
                self.index += 1;
                let value = self.expression()?;
                self.eat(')').then_some(value)
            }
            Token::Name(name) => {
                self.index += 1;
                if self.eat('(') {
                    let mut args = vec![self.expression()?];
                    while self.eat(',') {
                        args.push(self.expression()?);
                    }
                    if !self.eat(')') {
                        return None;
                    }
                    call(&name, &args)
                } else {
                    match name.as_str() {
                        "pi" => Some(std::f64::consts::PI),
                        "e" => Some(std::f64::consts::E),
                        _ => None,
                    }
                }
            }
            Token::Op(_) => None,
        };
        value.map(|value| (value, Node::Other))
    }
}

/// What the parser read last: mathjs decides by the type of the node.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Node {
    /// A number (`ConstantNode`).
    Constant,
    /// A sign on a number (`-2`).
    SignedConstant,
    /// `x%` with no operand after it.
    Percentage,
    /// `x!`
    Factorial,
    /// Any other operation.
    Operator,
    /// A name, a call or parentheses.
    Other,
}

/// A value and the node it came from.
type Parsed = Option<(f64, Node)>;

/// mathjs `mod`: the sign of the divisor, `mod(x, 0)` is `x`.
fn modulo(x: f64, y: f64) -> f64 {
    if y == 0.0 {
        x
    } else {
        x - y * (x / y).floor()
    }
}

fn factorial(n: f64) -> Option<f64> {
    // 171! is no finite number anymore
    if n < 0.0 || n.fract() != 0.0 || n > 170.0 {
        return None;
    }
    Some((2..=n as u64).fold(1.0, |product, k| product * k as f64))
}

fn integer(value: f64) -> Option<f64> {
    (value.fract() == 0.0).then_some(value)
}

fn gcd(a: f64, b: f64) -> Option<f64> {
    let (mut a, mut b) = (integer(a)?.abs(), integer(b)?.abs());
    while b != 0.0 {
        (a, b) = (b, a % b);
    }
    Some(a)
}

/// The functions of upstream's mathjs bundle.
fn call(name: &str, args: &[f64]) -> Option<f64> {
    Some(match (name, args) {
        ("abs", [x]) => x.abs(),
        ("exp", [x]) => x.exp(),
        ("factorial", [x]) => factorial(*x)?,
        ("gcd", [first, rest @ ..]) if !rest.is_empty() => {
            rest.iter().try_fold(*first, |a, b| gcd(a, *b))?
        }
        ("lcm", [first, rest @ ..]) if !rest.is_empty() => {
            rest.iter().try_fold(*first, |a, b| {
                let divisor = gcd(a, *b)?;
                Some(if divisor == 0.0 {
                    0.0
                } else {
                    (a * b / divisor).abs()
                })
            })?
        }
        ("log", [x]) => x.ln(),
        ("log", [x, base]) => x.ln() / base.ln(),
        ("log10", [x]) => x.log10(),
        ("log1p", [x]) => x.ln_1p(),
        ("log2", [x]) => x.log2(),
        ("mod", [x, y]) => modulo(*x, *y),
        ("nthRoot", [x]) => x.sqrt(),
        ("nthRoot", [x, n]) if *n != 0.0 => {
            // the real root of a negative number for an odd n (mathjs)
            if *x < 0.0 && n.fract() == 0.0 && (*n as i64) % 2 != 0 {
                -(-x).powf(1.0 / n)
            } else {
                x.powf(1.0 / n)
            }
        }
        ("pow", [x, y]) => x.powf(*y),
        ("round", [x]) => x.round(),
        ("round", [x, digits]) if integer(*digits).is_some_and(|d| (0.0..=15.0).contains(&d)) => {
            let factor = 10f64.powi(*digits as i32);
            (x * factor).round() / factor
        }
        ("sign", [x]) if *x == 0.0 => 0.0,
        ("sign", [x]) => x.signum(),
        ("sqrt", [x]) => x.sqrt(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_like_mathjs() {
        assert_eq!(evaluate("2+2"), Some(4.0));
        assert_eq!(evaluate("10 / 4"), Some(2.5));
        assert_eq!(evaluate("(3 + 5) / 2"), Some(4.0));
        assert_eq!(evaluate("2^10"), Some(1024.0));
        assert_eq!(evaluate("2^3^2"), Some(512.0));
        assert_eq!(evaluate("-2^2"), Some(-4.0));
        assert_eq!(evaluate("2^-1"), Some(0.5));
        assert_eq!(evaluate("3!"), Some(6.0));
        assert_eq!(evaluate("-8 % 3"), Some(1.0));
        assert_eq!(evaluate("7 mod 4"), Some(3.0));
        assert_eq!(evaluate("gcd(48, 18) + lcm(4, 5)"), Some(26.0));
        assert_eq!(evaluate("nthRoot(-8, 3)"), Some(-2.0));
        assert_eq!(evaluate("round(2.567, 2)"), Some(2.57));
        assert_eq!(evaluate("log(8, 2)"), Some(3.0));
        assert_eq!(evaluate("2pi"), Some(2.0 * std::f64::consts::PI));
        assert_eq!(evaluate("2(3+4)"), Some(14.0));
        assert_eq!(evaluate("1.5e3 + 1"), Some(1501.0));
        // mathjs 15: the percentage, implicit multiplication before `*` and
        // `/`, and rule 2 (`1/2x` is `(1/2) x`)
        assert_eq!(evaluate("100 + 10%"), Some(110.0));
        assert_eq!(evaluate("100 - 10%"), Some(90.0));
        assert_eq!(evaluate("200 * 15%"), Some(30.0));
        assert_eq!(evaluate("50%"), Some(0.5));
        assert_eq!(evaluate("10 % 4"), Some(2.0));
        assert_eq!(evaluate("pi / 2 pi"), Some(0.5));
        assert_eq!(
            format_number(evaluate("(1+1)/2pi").unwrap()),
            "0.318309886183791"
        );
        assert_eq!(evaluate("1/2pi"), Some(std::f64::consts::FRAC_PI_2));
        assert_eq!(evaluate("pi 2"), Some(2.0 * std::f64::consts::PI));
        assert_eq!(evaluate("3! 2"), Some(12.0));
        assert_eq!(evaluate("2 3"), None);
        for broken in [
            "abc",
            "2+",
            "sha256 test",
            "1/0",
            "sqrt(-1)",
            "171!",
            "(1",
            "1,5",
        ] {
            assert_eq!(evaluate(broken), None, "{broken}");
        }
    }

    #[test]
    fn the_result_has_15_significant_digits() {
        assert_eq!(format_number(0.1 + 0.2), "0.3");
        assert_eq!(
            format_number(std::f64::consts::E.powi(2) + std::f64::consts::PI),
            "10.5306487525204"
        );
        assert_eq!(format_number(1e21), "1e+21");
        assert_eq!(format_number(1.5e-7), "1.5e-7");
        assert_eq!(format_number(-0.0), "0");
        assert_eq!(format_number(4.0), "4");
    }

    #[test]
    fn a_decimal_comma_is_read_in_its_locale() {
        assert_eq!(decimal_commas("1,5 + 2,25"), "1.5 + 2.25");
        assert_eq!(decimal_commas("gcd(4, 6)"), "gcd(4, 6)");
        assert_eq!(decimal_commas("(1,5 + 2) * 2,5"), "(1.5 + 2) * 2.5");
        // the comma of a call separates its arguments, like in mathjs
        for call in ["log(8,2)", "nthRoot(27,3)", "gcd(4,6)", "log10(100,5)"] {
            assert_eq!(decimal_commas(call), call);
        }
        assert_eq!(
            decimal_commas("round(2.567,2) + 1,5"),
            "round(2.567,2) + 1.5"
        );
    }

    #[test]
    fn a_call_in_a_decimal_comma_locale_keeps_its_arguments() {
        let answers = |query: &str| {
            let http = sxn_core::http::HttpClient::new(&Default::default()).unwrap();
            let mut request = super::super::tests::request(query, &http);
            request.locale = "de";
            let future = Calculator.post_search(&request);
            let answers = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(future);
            answers
                .into_iter()
                .map(|answer| answer.answer)
                .collect::<Vec<_>>()
        };
        assert_eq!(answers("log(8,2)"), ["log(8,2) = 3"]);
        assert_eq!(answers("nthRoot(27,3)"), ["nthRoot(27,3) = 3"]);
        assert_eq!(answers("gcd(4,6)"), ["gcd(4,6) = 2"]);
        assert_eq!(answers("round(2.567,2)"), ["round(2.567,2) = 2,57"]);
        assert_eq!(answers("1,5 + 1"), ["1,5 + 1 = 2,5"]);
    }
}
