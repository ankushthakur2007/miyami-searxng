//! Core crate of searxng-rs.
//!
//! Contains the domain model, the settings loader, the query parser and the
//! abstractions (`Engine`, `HttpClient`, ...) used by the engine and web
//! crates.

pub mod cache;
pub mod engine;
pub mod http;
pub mod model;
pub mod operators;
pub mod preferences;
pub mod query;
pub mod settings;
pub mod util;

pub use engine::{Engine, EngineError, EngineResponse, EngineResult, SearchContext};
pub use model::{
    categories, Answer, EngineRef, EngineStatus, Infobox, InfoboxLink, SafeSearch, SearchQuery,
    SearchResponse, SearchResult, TimeRange,
};
pub use settings::{EngineSettings, Settings};
