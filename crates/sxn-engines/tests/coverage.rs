//! The fixture coverage guard: `COVERAGE.md` has one row per engine
//! implementation the factory builds, and each row's test and fixtures exist,
//! so a new engine cannot land without an offline fixture test.

use std::collections::BTreeSet;

#[test]
fn every_engine_the_factory_builds_has_a_fixture_test() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests");
    let table = std::fs::read_to_string(format!("{dir}/COVERAGE.md")).unwrap();
    let rows: Vec<Vec<String>> = table
        .lines()
        .filter(|line| line.starts_with("| `"))
        .map(|line| {
            let cells = line.trim_matches('|').split('|');
            cells.map(|cell| cell.trim().replace('`', "")).collect()
        })
        .collect();

    let listed: BTreeSet<&str> = rows.iter().map(|row| row[0].as_str()).collect();
    assert_eq!(listed.len(), rows.len(), "an engine has two rows");
    let built: BTreeSet<&str> = sxn_engines::registry::implementations()
        .into_iter()
        .collect();
    let untested: Vec<_> = built.difference(&listed).collect();
    assert!(
        untested.is_empty(),
        "engines without a fixture test in COVERAGE.md: {untested:?}"
    );
    let unknown: Vec<_> = listed.difference(&built).collect();
    assert!(
        unknown.is_empty(),
        "COVERAGE.md lists engines the factory does not build: {unknown:?}"
    );

    for row in &rows {
        let [engine, test, fixtures, source] = &row[..] else {
            panic!("not 4 cells: {row:?}");
        };
        let (file, function) = test.split_once("::").expect("file.rs::test");
        let code = std::fs::read_to_string(format!("{dir}/{file}"))
            .unwrap_or_else(|error| panic!("{engine}: {file}: {error}"));
        assert!(
            code.contains(&format!("fn {function}()")),
            "{engine}: no test {test}"
        );
        for fixture in fixtures.split(", ").filter(|fixture| *fixture != "-") {
            let path = format!("{dir}/fixtures/{fixture}");
            assert!(
                std::path::Path::new(&path).is_file(),
                "{engine}: no fixture {fixture}"
            );
            let quoted = format!("\"{fixture}\"");
            assert!(
                code.contains(&quoted),
                "{engine}: {file} does not read {fixture}"
            );
        }
        assert!(
            ["recorded live 20", "hand-built from upstream", "no HTTP"]
                .iter()
                .any(|kind| source.starts_with(kind)),
            "{engine}: the source of the fixture is unknown: {source}"
        );
    }
}
