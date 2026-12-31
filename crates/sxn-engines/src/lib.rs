//! Engine implementations for searxng-rs.

pub mod bangs;
pub mod brave;
pub mod currency;
pub mod dictionary;
pub mod extra;
pub mod fam_av;
pub mod fam_images;
pub mod fam_misc;
pub mod fam_social;
pub mod general;
pub mod html;
pub mod instances;
pub mod instant;
pub mod json_engine;
pub mod media;
pub mod registry;
pub mod rss;
pub mod science;
pub mod tech;
pub mod traits;
pub mod vertical;
pub mod wiby;
pub mod wikidata;
pub mod xml;
pub mod xpath;

pub use registry::EngineRegistry;

use sxn_core::settings::Settings;

/// Build the engine registry from the settings.
pub fn build_engines(settings: &Settings) -> EngineRegistry {
    EngineRegistry::from_settings(settings)
}
