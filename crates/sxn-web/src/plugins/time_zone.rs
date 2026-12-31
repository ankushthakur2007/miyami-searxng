//! The time zone plugin (upstream `plugins/time_zone.py`): the current time
//! of the place in the query (`time Berlin`, `clock Los Angeles`).

use async_trait::async_trait;
use dashmap::DashMap;
use jiff::{
    tz::{self, TimeZone as Tz},
    Timestamp, Zoned,
};
use serde::Deserialize;
use sxn_core::http::HttpClient;
use sxn_core::model::Answer;
use sxn_core::util::encode_query;

use super::{answer, Plugin, PluginInfo, PluginRequest};

const KEYWORDS: &[&str] = &["time", "timezone", "now", "clock", "timezones"];

/// Display the current time on different time zones.
#[derive(Default)]
pub struct TimeZone {
    /// The time zone of a place (upstream caches the geocoding too).
    places: DashMap<String, Tz>,
}

#[async_trait]
impl Plugin for TimeZone {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "time_zone",
            name: "Timezones plugin",
            description: "Display the current time on different time zones.",
            preference_section: Some("query"),
            examples: &["time Berlin", "clock Los Angeles"],
            keywords: KEYWORDS,
        }
    }

    async fn post_search(&self, request: &PluginRequest<'_>) -> Vec<Answer> {
        if request.pageno > 1 {
            return Vec::new();
        }
        let term = search_term(request.query);
        if term.is_empty() {
            return vec![answer(l10n(&Zoned::now(), request.locale))];
        }
        let Some(zone) = self.zone(&term, request.http).await else {
            return Vec::new();
        };
        let now = Timestamp::now().to_zoned(zone.clone());
        let name = zone.iana_name().unwrap_or_default().replace('_', " ");
        let abbreviation = now.strftime("%Z");
        vec![answer(format!(
            "{name}: {} ({abbreviation})",
            l10n(&now, request.locale)
        ))]
    }
}

impl TimeZone {
    /// The time zone of a place: upstream's geocoder (open-meteo) decides.
    async fn zone(&self, term: &str, http: &HttpClient) -> Option<Tz> {
        let key = term.to_lowercase();
        if let Some(zone) = self.places.get(&key) {
            return Some(zone.value().clone());
        }
        let zone = zone_of(term, geocode(term, http).await)?;
        self.places.insert(key, zone.clone());
        Some(zone)
    }
}

/// The zone of the geocoder's first place; only when it knows no place, a
/// time zone name (`Europe/Berlin`, `UTC`) answers (miyami's extra).  The
/// zone names do not come first: an old link like `Pacific/Samoa` is not the
/// place the geocoder finds (`Samoa` is `Pacific/Apia`, a day apart).
fn zone_of(term: &str, geocoded: Result<Option<Tz>, ()>) -> Option<Tz> {
    match geocoded {
        Ok(Some(zone)) => Some(zone),
        Ok(None) => zone_by_name(term),
        Err(()) => None,
    }
}

/// The query without the keywords (upstream: any of them, anywhere).
fn search_term(query: &str) -> String {
    let parts = query.split(' ');
    let parts = parts.filter(|part| !KEYWORDS.contains(&part.to_lowercase().as_str()));
    parts.collect::<Vec<_>>().join(" ").trim().to_string()
}

/// A time zone by its name or the city of its name (`Los Angeles`).
fn zone_by_name(term: &str) -> Option<Tz> {
    let wanted = term.replace(' ', "_");
    // the full name first: `UTC` is not `Etc/UTC`
    let db = tz::db();
    db.get(&wanted)
        .ok()
        .filter(|zone| zone.iana_name().is_some())
        .or_else(|| {
            let name = db.available().find(|name| {
                name.as_str()
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .eq_ignore_ascii_case(&wanted)
            })?;
            db.get(name.as_str()).ok()
        })
}

#[derive(Deserialize)]
struct Geocoding {
    #[serde(default)]
    results: Vec<Place>,
}

#[derive(Deserialize)]
struct Place {
    timezone: String,
}

/// upstream `GeoLocation.by_query`: the first place of open-meteo (`Ok(None)`:
/// no place, `Err`: no answer or no zone).
async fn geocode(term: &str, http: &HttpClient) -> Result<Option<Tz>, ()> {
    let url = format!(
        "https://geocoding-api.open-meteo.com/v1/search?name={}",
        encode_query(term)
    );
    let found: Geocoding = http.get_json(&url).await.map_err(|_| ())?;
    match found.results.first() {
        Some(place) => Tz::get(&place.timezone)
            .ok()
            .filter(|zone| zone.iana_name().is_some())
            .map(Some)
            .ok_or(()),
        None => Ok(None),
    }
}

/// The date and time like babel's `medium` format.
///
/// shortcut: the English pattern for `en` and ISO 8601 for every other
/// locale; use the CLDR patterns when a locale asks for its own.
fn l10n(time: &Zoned, locale: &str) -> String {
    let pattern = if locale.is_empty() || locale.starts_with("en") {
        "%b %-d, %Y, %-I:%M:%S\u{202f}%p"
    } else {
        "%Y-%m-%d %H:%M:%S"
    };
    time.strftime(pattern).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keywords_are_removed_and_the_zone_is_found() {
        assert_eq!(search_term("time Los Angeles"), "Los Angeles");
        assert_eq!(search_term("Clock"), "");
        assert_eq!(
            zone_by_name("Los Angeles").unwrap().iana_name(),
            Some("America/Los_Angeles")
        );
        assert_eq!(
            zone_by_name("europe/berlin").unwrap().iana_name(),
            Some("Europe/Berlin")
        );
        assert_eq!(zone_by_name("UTC").unwrap().iana_name(), Some("UTC"));
        assert!(zone_by_name("Atlantis").is_none());
    }

    #[test]
    fn the_geocoder_wins_over_the_zone_names() {
        // open-meteo's first `Samoa` is the country (Apia, UTC+13); the zone
        // name `Pacific/Samoa` is Pago Pago (UTC-11)
        let apia = Tz::get("Pacific/Apia").unwrap();
        assert_eq!(
            zone_of("Samoa", Ok(Some(apia))).unwrap().iana_name(),
            Some("Pacific/Apia")
        );
        // a zone name the geocoder does not know
        assert_eq!(
            zone_of("Europe/Berlin", Ok(None)).unwrap().iana_name(),
            Some("Europe/Berlin")
        );
        // no answer of the geocoder: no guess (upstream has no answer either)
        assert!(zone_of("Samoa", Err(())).is_none());
    }

    #[test]
    fn the_time_is_written_like_babel() {
        let time = "2026-12-05T14:03:09+01:00[Europe/Berlin]"
            .parse::<Zoned>()
            .unwrap();
        assert_eq!(l10n(&time, "en"), "Dec 5, 2026, 2:03:09\u{202f}PM");
        assert_eq!(l10n(&time, "de"), "2026-12-05 14:03:09");
        assert_eq!(time.strftime("%Z").to_string(), "CET");
        let summer = "2026-07-05T14:03:09+02:00[Europe/Berlin]"
            .parse::<Zoned>()
            .unwrap();
        assert_eq!(summer.strftime("%Z").to_string(), "CEST");
    }
}
