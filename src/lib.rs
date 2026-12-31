//! Model, rendering and output contracts shared by Smithplates providers.
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub mod cli;
pub mod deck;
pub mod external;
pub mod model;
pub mod neutral;
pub mod planner;
pub mod settings;
pub mod strategy;
pub use strategy::Strategy;

/// Look up a path relative to a provider's resource or template directory.
pub type Lookup = fn(&str) -> Option<&'static [u8]>;
/// Generation is side-effect free. Hosts publish the complete set after success.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct Generation {
    pub artifacts: BTreeMap<PathBuf, Vec<u8>>,
    pub warnings: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub stage: &'static str,
    pub message: String,
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.stage, self.message)
    }
}
impl std::error::Error for Diagnostic {}
/// One planned render. All IDs are absolute Smithy shape IDs.
#[derive(Clone, Copy)]
pub struct View<'a> {
    pub model: &'a Value,
    pub language: &'a str,
    pub settings: &'a Value,
    pub output: &'a Value,
    pub service: &'a str,
    pub operations: &'a [String],
    pub models: &'a [String],
    pub subject: Option<&'a str>,
    pub tag: Option<&'a str>,
    pub role: &'a str,
    pub variant: &'a str,
    pub template: &'a str,
    pub id: &'a str,
    pub package: &'a str,
    pub strategy: &'a Strategy,
    pub root: &'a Path,
}

impl View<'_> {
    pub fn shape(&self, id: &str) -> &Value {
        &self.model["shapes"][id]
    }
}

pub fn name(id: &str) -> &str {
    id.rsplit_once('#').map_or(id, |(_, name)| name)
}

pub fn namespace(id: &str) -> &str {
    id.split_once('#').map_or("", |(namespace, _)| namespace)
}

/// Shared naming conventions and telemetry resources.
pub fn asset(key: &str) -> Option<&'static [u8]> {
    match key {
        "python/src/telemetry/_otel.py" => {
            Some(include_bytes!("../resources/python/src/telemetry/_otel.py"))
        }
        "python/src/telemetry/_otel_db.py" => Some(include_bytes!(
            "../resources/python/src/telemetry/_otel_db.py"
        )),
        "python/src/telemetry/_otel_db_metrics.py" => Some(include_bytes!(
            "../resources/python/src/telemetry/_otel_db_metrics.py"
        )),
        "python/src/telemetry/_otel_http.py" => Some(include_bytes!(
            "../resources/python/src/telemetry/_otel_http.py"
        )),
        "python/src/telemetry/_otel_server.py" => Some(include_bytes!(
            "../resources/python/src/telemetry/_otel_server.py"
        )),
        "python/src/telemetry/_otel_websocket.py" => Some(include_bytes!(
            "../resources/python/src/telemetry/_otel_websocket.py"
        )),
        "python/src/telemetry/outputs.json" => Some(include_bytes!(
            "../resources/python/src/telemetry/outputs.json"
        )),
        _ => strategy::base_config(key),
    }
}
