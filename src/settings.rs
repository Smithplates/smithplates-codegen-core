//! Decode the unwrapped `plugins.smithplates` object before model or resource lookup.

use serde_json::{Value, json};

mod outputs;
/// Java was previously a custom language. Filesystem replacement decks
/// retain their own base configuration and namespace defaults.
pub fn java_entities(settings: &Value) -> bool {
    settings["sql"].is_object()
        && settings["sql"]["templateDirectory"]
            .as_str()
            .is_none_or(|dir| dir.starts_with("classpath:"))
}

/// SQL checks run per target, then once across all configured languages.
pub struct Sql {
    pub normalize: fn(&mut Language<'_>, &str, &mut Value),
    pub check_locations: fn(&serde_json::Map<String, Value>, &mut Vec<String>),
}

pub type Http = fn(&mut Language<'_>, &str, &mut Value);
pub fn normalize_with(
    settings: &Value,
    http: Option<Http>,
    sql: Option<&Sql>,
) -> Result<Value, String> {
    let mut normalized = settings.clone();
    let languages = normalized
        .as_object_mut()
        .ok_or("smithplates plugin settings must be a JSON object")?;
    if languages.is_empty() {
        return Err(
            "smithplates plugin requires at least one language with `sql` or `http`".into(),
        );
    }

    let mut errors = Vec::new();
    for (id, config) in languages.iter_mut() {
        if id == "openTelemetry" {
            errors.push("smithplates.openTelemetry must be under smithplates.python".into());
            continue;
        }
        Language {
            id,
            external: config["enableExternalTemplates"].as_bool().unwrap_or(false),
            defaults: Telemetry::defaults(config),
            errors: &mut errors,
        }
        .normalize(config, http, sql);
    }

    if let Some(sql) = sql {
        (sql.check_locations)(languages, &mut errors);
    }
    if errors.is_empty() {
        Ok(normalized)
    } else {
        Err(errors.join("\n"))
    }
}

/// `settings` is one language block. Missing targets never need helpers.
pub fn instrumented(settings: &Value, role: &str) -> bool {
    let target = match role {
        "sql" => &settings["sql"],
        "server" | "client" => &settings["http"][role],
        _ => return false,
    };
    target.is_object() && Telemetry::defaults(settings).overridden(target).active()
}

#[derive(Clone, Copy)]
struct Telemetry {
    enabled: bool,
    traces: bool,
    metrics: bool,
}

impl Telemetry {
    fn defaults(settings: &Value) -> Self {
        Self {
            enabled: false,
            traces: true,
            metrics: true,
        }
        .overridden(settings)
    }

    fn overridden(self, target: &Value) -> Self {
        let flags = &target["openTelemetry"];
        Self {
            enabled: flags["enabled"].as_bool().unwrap_or(self.enabled),
            traces: flags["traces"].as_bool().unwrap_or(self.traces),
            metrics: flags["metrics"].as_bool().unwrap_or(self.metrics),
        }
    }

    fn active(self) -> bool {
        self.enabled && (self.traces || self.metrics)
    }

    // Apply the switch only after each signal has inherited its own default.
    fn effective(self) -> Value {
        json!({
            "enabled": self.active(),
            "traces": self.enabled && self.traces,
            "metrics": self.enabled && self.metrics,
        })
    }
}

pub struct Language<'a> {
    pub id: &'a str,
    external: bool,
    defaults: Telemetry,
    pub errors: &'a mut Vec<String>,
}

#[derive(Clone, Copy)]
pub enum Field {
    Text,
    Flag,
    Block,
    Array,
    Selector,
    NamespacePackages,
    OpenTelemetry,
}
use Field::*;

impl Language<'_> {
    fn normalize(&mut self, config: &mut Value, http: Option<Http>, sql: Option<&Sql>) {
        let path = format!("smithplates.{}", self.id);
        let Some(fields) = config.as_object_mut() else {
            self.errors.push(format!("{path} must be an object"));
            return;
        };
        // The language dispatcher matches feature names case-insensitively.
        for key in fields.keys().cloned().collect::<Vec<_>>() {
            let name = key.to_ascii_lowercase();
            match name.as_str() {
                "sql" | "http" if name != key => {
                    if fields.contains_key(&name) {
                        self.errors.push(format!("{path} contains duplicate `{name}` entries"));
                    } else {
                        let value = fields.remove(&key).unwrap();
                        fields.insert(name, value);
                    }
                }
                "enableexternaltemplates" if key != "enableExternalTemplates" => {
                    fields.remove(&key);
                }
                "sql" | "http" | "enableexternaltemplates" => (),
                "sourceoutputdir" | "testoutputdir" => self.errors.push(format!(
                    "{path}.{key}: `sourceOutputDir` and `testOutputDir` have been removed; specify them per-entry in the target's `outputs` array instead"
                )),
                _ if key == "openTelemetry" => (),
                _ if key == "templateSourcesDirectory"
                    && matches!(self.id, "python" | "typescript" | "rust") => {
                    if !self.external {
                        self.errors.push(format!(
                            "{path}.{key} requires `enableExternalTemplates` to be true"
                        ));
                    }
                    if fields[&key].as_str().is_none_or(|s| s.trim().is_empty()) {
                        self.errors.push(format!("{path}.{key} requires a nonempty path"));
                    }
                }
                _ => self.errors.push(format!(
                    "{path} contains unknown key '{key}'; expected `sql`, `http`, `enableExternalTemplates`, `templateSourcesDirectory` for bundled languages, or Python-only `openTelemetry`"
                )),
            }
        }
        if !fields.contains_key("sql") && !fields.contains_key("http") {
            self.errors
                .push(format!("{path} requires at least one of `sql` or `http`"));
        }
        if fields.contains_key("enableExternalTemplates") {
            config["enableExternalTemplates"] = self.external.into();
        }
        self.telemetry(&path, config, false);
        for feature in ["sql", "http"] {
            let default_root = self.bundled()
                && (self.id != "java" || (feature == "sql" && java_entities(config)));
            if let Some(target) = config.get_mut(feature) {
                let path = format!("{path}.{feature}");
                if !target.is_object() {
                    self.errors.push(format!("{path} must be an object"));
                    continue;
                }
                if feature == "sql" {
                    if let Some(sql) = sql {
                        (sql.normalize)(self, &path, target);
                    } else {
                        self.errors.push(format!("{path} requires a SQL generator"));
                    }
                } else if let Some(http) = http {
                    http(self, &path, target);
                } else {
                    self.errors
                        .push(format!("{path} requires an HTTP generator"));
                }
                if default_root && target["rootNamespace"].is_null() {
                    target["rootNamespace"] = "generated".into();
                }
            }
        }
    }

    fn bundled(&self) -> bool {
        self.id == "java"
            || matches!(
                self.id.to_ascii_lowercase().as_str(),
                "python" | "typescript" | "rust"
            )
    }

    // Legacy strict decoding checks allowed keys without case, then reads exact
    // spellings. Split-output fields additionally reject wrong case and null.
    pub fn fields(&mut self, path: &str, value: &mut Value, schema: &[(&str, Field)]) {
        let mut unknown = Vec::new();
        value.as_object_mut().unwrap().retain(|key, field| {
            let Some(&(name, kind)) = schema.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)) else {
                if key == "openTelemetry" {
                    self.errors.push(format!(
                        "{path}.openTelemetry is unsupported; use python, python.http.server, python.http.client or python.sql"
                    ));
                } else {
                    unknown.push(key.clone());
                }
                return false;
            };
            if (matches!(kind, Selector | NamespacePackages) || name == "bindingsOnly") && (key != name || field.is_null()) {
                self.errors.push(format!("{path}.{key}: HTTP field '{key}' must use exact case and be non-null"));
                return false;
            }
            if matches!(name, "migrationDiff" | "migrationEngine") && (key != name || field.is_null()) {
                self.errors.push(format!("{path}.{key}: use `{name}` with a non-null object"));
                return false;
            }
            if matches!(kind, OpenTelemetry) {
                if key != name {
                    unknown.push(key.clone());
                }
                return key == name;
            }
            if key != name || field.is_null() {
                return false;
            }
            let expected = match kind {
                Text if !field.is_string() => "a string",
                Flag | NamespacePackages if !field.is_boolean() => "a boolean",
                Block if !field.is_object() => "an object",
                Array | Selector if !field.is_array() => "an array",
                _ => return true,
            };
            self.errors.push(format!("{path}.{key} must be {expected}"));
            false
        });
        if !unknown.is_empty() {
            unknown.sort();
            let mut keys: Vec<_> = schema.iter().map(|(key, _)| *key).collect();
            keys.sort_unstable();
            self.errors.push(format!(
                "{path} contains unknown key(s) '{}'; expected {}",
                unknown.join("', '"),
                keys.join(", ")
            ));
        }
    }

    pub fn telemetry(&mut self, path: &str, value: &mut Value, target: bool) {
        if let Some(flags) = value.get("openTelemetry") {
            let path = format!("{path}.openTelemetry");
            if self.id != "python" {
                self.errors
                    .push(format!("{path} is supported only for python"));
            } else if let Some(fields) = flags.as_object() {
                for (key, field) in fields {
                    if !matches!(key.as_str(), "enabled" | "traces" | "metrics") {
                        self.errors.push(format!(
                            "{path}.{key} is unknown; expected enabled, traces or metrics"
                        ));
                    } else if !field.is_boolean() {
                        self.errors.push(format!("{path}.{key} must be a boolean"));
                    }
                }
            } else {
                self.errors.push(format!("{path} must be an object"));
            }
        }
        if target && self.id == "python" {
            value["openTelemetry"] = self.defaults.overridden(value).effective();
        }
    }

    /// Validate the roots and report whether bundled variant rules apply.
    pub fn templates(&mut self, path: &str, target: &Value, feature: &str) -> bool {
        for key in ["templateDirectory", "additionalTemplatesDirectory"] {
            if let Some(root) = target[key].as_str()
                && !root.starts_with("classpath:")
                && !self.external
            {
                self.errors.push(format!(
                    "{path}.{key} '{root}' is not on the classpath; set `enableExternalTemplates` to true on smithplates.{}",
                    self.id
                ));
            }
        }
        let default = format!("classpath:{}/src/{feature}", self.id);
        let available = self.id == "python"
            || (feature == "db" && self.id == "java")
            || (feature == "http/client" && matches!(self.id, "typescript" | "rust"));
        if let Some(root) = target["templateDirectory"].as_str() {
            // Replacement decks supply their own defaults and variants.
            return available && root.trim_end_matches('/') == default;
        }
        if !self.bundled() {
            self.errors.push(format!(
                "{path} requires `templateDirectory` because bundled templates are not available for '{}'; supported bundled languages: java, python, rust, typescript",
                self.id
            ));
        } else if !available {
            self.errors.push(format!("{path}: missing codegen output deck: {default}/outputs.json; specify `templateDirectory`"));
        }
        available
    }
}
