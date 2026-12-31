//! Text and attribute decoding shared by the XML feed parsers.

use quick_xml::escape::resolve_xml_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::XmlVersion;

/// Append a text fragment, CDATA or XML reference to the current field.
/// The reader emits references separately from text. An invalid reference
/// invalidates the field, and only predefined entities are resolved.
pub fn append_text(text: &mut Option<String>, event: Event<'_>) {
    let Some(target) = text.as_mut() else {
        return;
    };
    let appended = match event {
        Event::Text(value) => value.decode().ok().map(|value| target.push_str(&value)),
        Event::CData(value) => value.decode().ok().map(|value| target.push_str(&value)),
        Event::GeneralRef(value) => match value.resolve_char_ref() {
            Ok(Some(character)) => {
                target.push(character);
                Some(())
            }
            Ok(None) => value
                .decode()
                .ok()
                .and_then(|entity| resolve_xml_entity(&entity))
                .map(|value| target.push_str(value)),
            Err(_) => None,
        },
        _ => return,
    };
    if appended.is_none() {
        *text = None;
    }
}

pub(crate) fn attribute_value(element: &BytesStart<'_>, name: &[u8]) -> Option<String> {
    element
        .attributes()
        .flatten()
        .find(|attr| attr.key.as_ref() == name)
        .and_then(|attr| {
            attr.decoded_and_normalized_value(XmlVersion::Implicit1_0, element.decoder())
                .ok()
                .map(|value| value.into_owned())
        })
}
