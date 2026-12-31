//! Minimal RSS/Atom parser used by the news engines and the RSS output.

use once_cell::sync::Lazy;
use quick_xml::events::Event;
use quick_xml::Reader;

/// A single item of an RSS feed.
#[derive(Debug, Clone, Default)]
pub struct RssItem {
    pub title: String,
    pub link: String,
    pub description: String,
    pub pub_date: Option<String>,
}

static ITEM_TAG: Lazy<Vec<String>> =
    Lazy::new(|| ["item", "entry"].iter().map(|s| s.to_string()).collect());

/// Parse all `<item>` / `<entry>` elements of an RSS or Atom document.
pub fn parse_items(xml: &str) -> Vec<RssItem> {
    let mut reader = Reader::from_str(xml);

    let mut items = Vec::new();
    let mut current: Option<RssItem> = None;
    let mut tag_stack: Vec<String> = Vec::new();
    let mut text = Some(String::new());

    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => {
                let name = String::from_utf8_lossy(event.name().as_ref()).to_lowercase();
                let local = name.rsplit(':').next().unwrap_or(&name).to_string();
                if ITEM_TAG.contains(&local) {
                    current = Some(RssItem::default());
                }
                tag_stack.push(local);
                text = Some(String::new());
            }
            Ok(Event::Empty(event)) => {
                let name = String::from_utf8_lossy(event.name().as_ref()).to_lowercase();
                let local = name.rsplit(':').next().unwrap_or(&name).to_string();
                if let Some(item) = current.as_mut() {
                    if local == "link" {
                        if let Some(href) = crate::xml::attribute_value(&event, b"href") {
                            item.link = href;
                        }
                    }
                }
            }
            Ok(event @ (Event::Text(_) | Event::CData(_) | Event::GeneralRef(_))) => {
                crate::xml::append_text(&mut text, event);
            }
            Ok(Event::End(event)) => {
                let name = String::from_utf8_lossy(event.name().as_ref()).to_lowercase();
                let local = name.rsplit(':').next().unwrap_or(&name).to_string();
                if let Some(item) = current.as_mut() {
                    let text = text.as_deref().unwrap_or_default().trim();
                    match local.as_str() {
                        "title" => item.title = text.to_string(),
                        "link" => {
                            if item.link.is_empty() {
                                item.link = text.to_string();
                            }
                        }
                        "description" | "summary" | "content" => {
                            item.description = text.to_string();
                        }
                        "pubdate" | "published" | "updated" | "date" => {
                            item.pub_date = Some(text.to_string());
                        }
                        _ => {}
                    }
                }
                if ITEM_TAG.contains(&local) {
                    if let Some(item) = current.take() {
                        items.push(item);
                    }
                }
                tag_stack.pop();
                text = Some(String::new());
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }

    items
}

/// Render an RSS 2.0 document for a list of results.
pub fn render(
    query: &str,
    results: &[sxn_core::model::SearchResult],
    description: &str,
    link: &str,
) -> String {
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let (query, description) = (escape(query), escape(description));
    out.push_str("<rss version=\"2.0\">\n");
    out.push_str("  <channel>\n");
    out.push_str(&format!("    <title>{query} - {description}</title>\n"));
    out.push_str(&format!("    <link>{}</link>\n", escape(link)));
    out.push_str(&format!(
        "    <description>{description} search results for {query}</description>\n"
    ));
    for result in results {
        out.push_str("    <item>\n");
        out.push_str(&format!("      <title>{}</title>\n", escape(&result.title)));
        out.push_str(&format!("      <link>{}</link>\n", escape(&result.url)));
        out.push_str(&format!(
            "      <description>{}</description>\n",
            escape(&result.content)
        ));
        out.push_str(&format!(
            "      <pubDate>{}</pubDate>\n",
            escape(result.published_date.as_deref().unwrap_or(""))
        ));
        out.push_str("    </item>\n");
    }
    out.push_str("  </channel>\n");
    out.push_str("</rss>\n");
    out
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rss() {
        let xml = r#"<?xml version="1.0"?><rss><channel>
            <item><title>Hello</title><link>https://example.com/</link><description>World</description></item>
        </channel></rss>"#;
        let items = parse_items(xml);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Hello");
        assert_eq!(items[0].link, "https://example.com/");
        assert_eq!(items[0].description, "World");
    }

    #[test]
    fn parses_split_references_and_cdata() {
        let xml = r#"<rss><channel><item>
            <title> A &amp; B &#x2603; </title>
            <link>https://example.com/?a=1&amp;b=2</link>
            <description>before <![CDATA[<b>]]> &lt;after&gt;</description>
        </item></channel></rss>"#;
        let items = parse_items(xml);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "A & B ☃");
        assert_eq!(items[0].link, "https://example.com/?a=1&b=2");
        assert_eq!(items[0].description, "before <b> <after>");
    }

    #[test]
    fn does_not_expand_custom_entities_or_accept_partial_fields() {
        let xml = r#"<!DOCTYPE rss [<!ENTITY example "expanded">]>
        <rss><channel>
            <item><title>before &example; after</title><link>https://example.com/&#0;path</link></item>
            <item><title>valid &amp; complete</title></item>
            <item><title>incomplete</title>
        </channel></rss>"#;
        let items = parse_items(xml);
        assert_eq!(items.len(), 2);
        assert!(items[0].title.is_empty());
        assert!(items[0].link.is_empty());
        assert_eq!(items[1].title, "valid & complete");
    }

    #[test]
    fn the_channel_escapes_the_query() {
        let xml = render(
            "AT&T <x>",
            &[],
            "AT&T search",
            "http://h/search?q=AT%26T&x=1",
        );
        assert!(xml.contains("<title>AT&amp;T &lt;x&gt; - AT&amp;T search</title>"));
        assert!(xml.contains("search results for AT&amp;T &lt;x&gt;</description>"));
        assert!(xml.contains("<link>http://h/search?q=AT%26T&amp;x=1</link>"));
        // the document is well formed
        let mut reader = Reader::from_str(&xml);
        loop {
            match reader.read_event() {
                Ok(Event::Eof) => break,
                Ok(_) => {}
                Err(error) => panic!("invalid xml: {error}"),
            }
        }
    }

    #[test]
    fn parses_atom() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom">
            <entry><title>Hi</title><link href="https://example.com/a?x=1&amp;y=2"/><summary>Text</summary></entry>
        </feed>"#;
        let items = parse_items(xml);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Hi");
        assert_eq!(items[0].link, "https://example.com/a?x=1&y=2");
    }
}
