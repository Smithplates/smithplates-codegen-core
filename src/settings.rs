//! Decode the unwrapped `plugins.smithplates` object before model or resource lookup.

use serde_json::{Map, Value};
use std::any::Any;

mod outputs;

pub type LocationCheck = fn(&Map<String, Value>, &mut Vec<String>);

/// Context-aware whole-file check; the provider context is available through the first argument.
pub type ContextLocationCheck = fn(&mut dyn Any, &Map<String, Value>, &mut Vec<String>);

/// One feature section registered by a provider.
#[derive(Clone, Copy)]
pub struct Feature {
    /// Feature key in each language block.
    pub key: &'static str,
    /// Generator description used when this feature has no callback.
    pub missing: &'static str,
    /// Normalize one feature target. `None` rejects standalone use of the key.
    pub normalize: Option<fn(&mut Language<'_>, &str, &mut Value)>,
    /// Whole-file checks run after every language has been normalized.
    /// Ignored when `check_locations_with_context` is present.
    pub check_locations: Option<LocationCheck>,
    /// Context-aware whole-file checks run after every language has been normalized.
    pub check_locations_with_context: Option<ContextLocationCheck>,
}

/// Context-aware language-level hooks supplied by the feature or language owner.
#[derive(Clone, Copy)]
pub struct ContextRules {
    /// Additional expected keys appended to the generic unknown-key diagnostic.
    /// Returning `Some` replaces the static `LanguageRules::expected` suffix.
    pub expected: fn(&mut dyn Any) -> Option<String>,
    /// Diagnostic for a reserved unknown key, or `None` for the generic message.
    pub unknown: fn(&mut dyn Any, &str, &str) -> Option<String>,
    /// Reserved top-level language IDs and their diagnostics.
    pub rejected: fn(&mut dyn Any, &str) -> Option<String>,
}

/// Language-level hooks supplied by the feature or language owner.
pub struct LanguageRules {
    /// Handle an exact-case, provider-owned language key; return false for unknown keys.
    pub key: fn(&mut Language<'_>, &str, &str, &mut Value) -> bool,
    /// Validate provider-owned language fields after traversal.
    pub finish: fn(&mut Language<'_>, &str, &mut Value),
    /// Diagnostic for a reserved unknown key, or `None` for the generic message.
    pub unknown: fn(&str, &str) -> Option<String>,
    /// Additional expected keys appended to the generic unknown-key diagnostic.
    pub expected: &'static str,
    /// Reserved top-level language IDs and their diagnostics.
    pub rejected: &'static [(&'static str, &'static str)],
    /// Optional context-aware language rules.
    pub context: Option<ContextRules>,
}

fn no_key(_: &mut Language<'_>, _: &str, _: &str, _: &mut Value) -> bool {
    false
}

fn no_finish(_: &mut Language<'_>, _: &str, _: &mut Value) {}

fn no_unknown(_: &str, _: &str) -> Option<String> {
    None
}

/// Rules with no provider-owned language keys.
pub const NO_RULES: LanguageRules = LanguageRules {
    key: no_key,
    finish: no_finish,
    unknown: no_unknown,
    expected: "",
    rejected: &[],
    context: None,
};

pub fn normalize_with(
    settings: &Value,
    features: &[Feature],
    rules: &LanguageRules,
) -> Result<Value, String> {
    normalize_with_context(settings, features, rules, &mut ())
}

/// Normalize settings while exposing an opaque provider context to callbacks.
/// The context is available through [`Language::context`] and is ignored by
/// callbacks that do not request it.
pub fn normalize_with_context<C: Any>(
    settings: &Value,
    features: &[Feature],
    rules: &LanguageRules,
    context: &mut C,
) -> Result<Value, String> {
    let mut normalized = settings.clone();
    let languages = normalized
        .as_object_mut()
        .ok_or("smithplates plugin settings must be a JSON object")?;
    if languages.is_empty() {
        return Err(format!(
            "smithplates plugin requires at least one language with {}",
            feature_names(features)
        ));
    }

    let mut errors = Vec::new();
    for (id, config) in languages.iter_mut() {
        if let Some((_, message)) = rules.rejected.iter().find(|(key, _)| id == key) {
            errors.push((*message).to_owned());
            continue;
        }
        if let Some(context_rules) = rules.context
            && let Some(message) = (context_rules.rejected)(&mut *context as &mut dyn Any, id)
        {
            errors.push(message);
            continue;
        }
        let source = config.clone();
        Language {
            id,
            external: config["enableExternalTemplates"].as_bool().unwrap_or(false),
            source: &source,
            rules,
            errors: &mut errors,
            context: Some(&mut *context),
        }
        .normalize(config, features);
    }

    for feature in features {
        if let Some(check) = feature.check_locations_with_context {
            check(&mut *context as &mut dyn Any, languages, &mut errors);
        } else if let Some(check) = feature.check_locations {
            check(languages, &mut errors);
        }
    }
    if errors.is_empty() {
        Ok(normalized)
    } else {
        Err(errors.join("\n"))
    }
}

fn feature_names(features: &[Feature]) -> String {
    let names: Vec<_> = features.iter().map(|f| format!("`{}`", f.key)).collect();
    match names.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, before)) => format!("{} or {last}", before.join(", ")),
    }
}

pub struct Language<'a> {
    pub id: &'a str,
    external: bool,
    /// The original language block before normalization.
    pub source: &'a Value,
    rules: &'a LanguageRules,
    pub errors: &'a mut Vec<String>,
    context: Option<&'a mut dyn Any>,
}

#[derive(Clone, Copy)]
pub enum FieldKind {
    Text,
    Flag,
    Block,
    Array,
}

#[derive(Clone, Copy)]
pub enum ExactRule {
    Error(fn(&str, &str, &str) -> String),
    Unknown,
}

#[derive(Clone, Copy)]
pub struct Field {
    kind: Option<FieldKind>,
    exact: Option<ExactRule>,
}

impl Field {
    pub const TEXT: Self = Self {
        kind: Some(FieldKind::Text),
        exact: None,
    };
    pub const FLAG: Self = Self {
        kind: Some(FieldKind::Flag),
        exact: None,
    };
    pub const BLOCK: Self = Self {
        kind: Some(FieldKind::Block),
        exact: None,
    };
    pub const ARRAY: Self = Self {
        kind: Some(FieldKind::Array),
        exact: None,
    };
    /// A provider-validated value that requires exact case; wrong case is unknown.
    pub const PROVIDER: Self = Self {
        kind: None,
        exact: Some(ExactRule::Unknown),
    };

    /// Require exact case and a non-null value, reporting `message` otherwise.
    pub const fn exact(self, message: fn(&str, &str, &str) -> String) -> Self {
        Self {
            exact: Some(ExactRule::Error(message)),
            ..self
        }
    }
}

impl Language<'_> {
    /// Whether non-classpath template directories are enabled for this language.
    pub fn external(&self) -> bool {
        self.external
    }

    /// Access the provider context supplied to [`normalize_with_context`].
    pub fn context<T: Any>(&mut self) -> Option<&mut T> {
        self.context.as_mut()?.downcast_mut::<T>()
    }

    fn normalize(&mut self, config: &mut Value, features: &[Feature]) {
        let path = format!("smithplates.{}", self.id);
        let Some(fields) = config.as_object_mut() else {
            self.errors.push(format!("{path} must be an object"));
            return;
        };
        // Feature keys match case-insensitively.
        for key in fields.keys().cloned().collect::<Vec<_>>() {
            if let Some(feature) = features
                .iter()
                .find(|feature| feature.key.eq_ignore_ascii_case(&key))
            {
                let name = feature.key;
                if name != key {
                    if fields.contains_key(name) {
                        self.errors
                            .push(format!("{path} contains duplicate `{name}` entries"));
                    } else {
                        let value = fields.remove(&key).unwrap();
                        fields.insert(name.to_owned(), value);
                    }
                }
                continue;
            }
            let name = key.to_ascii_lowercase();
            match name.as_str() {
                "enableexternaltemplates" if key != "enableExternalTemplates" => {
                    fields.remove(&key);
                }
                "enableexternaltemplates" => (),
                "sourceoutputdir" | "testoutputdir" => self.errors.push(format!(
                    "{path}.{key}: `sourceOutputDir` and `testOutputDir` have been removed; specify them per-entry in the target's `outputs` array instead"
                )),
                _ => {
                    let key_rule = self.rules.key;
                    let handled = key_rule(
                        self,
                        &path,
                        &key,
                        fields.get_mut(&key).expect("key came from this map"),
                    );
                    if !handled {
                        if let Some(message) = self.unknown_message(&path, &key) {
                            self.errors.push(message);
                        } else {
                            let expected = self.expected_keys(features);
                            self.errors.push(format!(
                                "{path} contains unknown key '{key}'; expected {expected}"
                            ));
                        }
                    }
                }
            }
        }
        if !features
            .iter()
            .any(|feature| fields.contains_key(feature.key))
        {
            self.errors.push(format!(
                "{path} requires at least one of {}",
                feature_names(features)
            ));
        }
        if fields.contains_key("enableExternalTemplates") {
            config["enableExternalTemplates"] = self.external.into();
        }
        (self.rules.finish)(self, &path, config);
        for feature in features {
            let Some(target) = config.get_mut(feature.key) else {
                continue;
            };
            let path = format!("{path}.{}", feature.key);
            if !target.is_object() {
                self.errors.push(format!("{path} must be an object"));
                continue;
            }
            if let Some(normalize) = feature.normalize {
                normalize(self, &path, target);
            } else {
                self.errors
                    .push(format!("{path} requires {}", feature.missing));
            }
        }
    }

    fn unknown_message(&mut self, path: &str, key: &str) -> Option<String> {
        if let Some(message) = (self.rules.unknown)(path, key) {
            return Some(message);
        }
        let context_rules = self.rules.context?;
        let context = self.context.as_mut()?;
        (context_rules.unknown)(&mut **context, path, key)
    }

    fn expected_keys(&mut self, features: &[Feature]) -> String {
        let mut keys: Vec<_> = features
            .iter()
            .map(|feature| format!("`{}`", feature.key))
            .collect();
        keys.push("`enableExternalTemplates`".into());
        let mut expected = keys.join(", ");
        let context_expected = if let Some(context_rules) = self.rules.context {
            self.context
                .as_mut()
                .and_then(|context| (context_rules.expected)(&mut **context))
        } else {
            None
        };
        let extra = context_expected.as_deref().unwrap_or(self.rules.expected);
        if !extra.is_empty() {
            expected.push_str(", ");
            expected.push_str(extra);
        }
        expected
    }

    /// Validate schema fields with legacy case/null handling or explicit rules.
    pub fn fields(&mut self, path: &str, value: &mut Value, schema: &[(&str, Field)]) {
        let mut unknown = Vec::new();
        value.as_object_mut().unwrap().retain(|key, field| {
            let Some(&(name, metadata)) = schema
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(key))
            else {
                if let Some(message) = self.unknown_message(path, key) {
                    self.errors.push(message);
                } else {
                    unknown.push(key.clone());
                }
                return false;
            };
            match metadata.exact {
                Some(ExactRule::Error(message)) => {
                    if key != name || field.is_null() {
                        self.errors.push(message(path, key, name));
                        return false;
                    }
                }
                Some(ExactRule::Unknown) => {
                    if key != name {
                        unknown.push(key.clone());
                        return false;
                    }
                    return true;
                }
                None => {
                    if key != name || field.is_null() {
                        return false;
                    }
                }
            }
            let Some(kind) = metadata.kind else {
                return true;
            };
            let valid = match kind {
                FieldKind::Text => field.is_string(),
                FieldKind::Flag => field.is_boolean(),
                FieldKind::Block => field.is_object(),
                FieldKind::Array => field.is_array(),
            };
            if valid {
                return true;
            }
            let expected = match kind {
                FieldKind::Text => "a string",
                FieldKind::Flag => "a boolean",
                FieldKind::Block => "an object",
                FieldKind::Array => "an array",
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

    /// Validate generic external and classpath template root rules.
    pub fn template_roots(&mut self, path: &str, target: &Value) {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Policy {
        default: &'static str,
    }

    fn apply(language: &mut Language<'_>, _path: &str, target: &mut Value) {
        if let Some(policy) = language.context::<Policy>()
            && target["root"].is_null()
        {
            target["root"] = policy.default.into();
        }
    }

    const FEATURE: Feature = Feature {
        key: "sql",
        missing: "a SQL generator",
        normalize: Some(apply),
        check_locations: None,
        check_locations_with_context: None,
    };

    #[test]
    fn provider_context_is_optional_and_typed() {
        let settings = json!({"custom": {"sql": {}}});
        let mut policy = Policy { default: "value" };
        let normalized =
            normalize_with_context(&settings, &[FEATURE], &NO_RULES, &mut policy).unwrap();
        assert_eq!(normalized["custom"]["sql"]["root"], "value");
        assert!(
            normalize_with(&settings, &[FEATURE], &NO_RULES).unwrap()["custom"]["sql"]
                .get("root")
                .is_none()
        );
    }

    const CONTEXT_FEATURE: Feature = Feature {
        key: "sql",
        missing: "a SQL generator",
        normalize: Some(apply),
        check_locations: Some(|_, errors| errors.push("fallback".into())),
        check_locations_with_context: Some(|context, languages, errors| {
            let policy = context
                .downcast_mut::<Policy>()
                .expect("provider policy context");
            if languages
                .get("custom")
                .and_then(|language| language["sql"]["root"].as_str())
                == Some(policy.default)
            {
                errors.push("context-check".into());
            }
        }),
    };

    const CONTEXT_RULES: LanguageRules = LanguageRules {
        key: no_key,
        finish: no_finish,
        unknown: no_unknown,
        expected: "fallback",
        rejected: &[],
        context: Some(ContextRules {
            expected: |context| Some(context.downcast_mut::<Policy>()?.default.to_owned()),
            unknown: |_, path, key| {
                (key == "invalid").then(|| format!("{path}.{key}: context-unknown"))
            },
            rejected: |_, id| (id == "reserved").then(|| "reserved-by-policy".to_owned()),
        }),
    };

    #[test]
    fn context_location_checks_and_language_rules_receive_provider_context() {
        let settings = json!({"custom": {"SQL": {"root": "value"}}});
        let mut policy = Policy { default: "value" };
        let error =
            normalize_with_context(&settings, &[CONTEXT_FEATURE], &CONTEXT_RULES, &mut policy)
                .unwrap_err();
        assert_eq!(error, "context-check");
        let settings = json!({"reserved": {"sql": {}}});
        let error =
            normalize_with_context(&settings, &[CONTEXT_FEATURE], &CONTEXT_RULES, &mut policy)
                .unwrap_err();
        assert_eq!(error, "reserved-by-policy");
        let settings = json!({"custom": {"sql": {}, "invalid": true}});
        let error =
            normalize_with_context(&settings, &[CONTEXT_FEATURE], &CONTEXT_RULES, &mut policy)
                .unwrap_err();
        assert!(
            error.contains("smithplates.custom.invalid: context-unknown"),
            "{error}"
        );
        let settings = json!({"custom": {"sql": {}, "unknown": true}});
        let error =
            normalize_with_context(&settings, &[CONTEXT_FEATURE], &CONTEXT_RULES, &mut policy)
                .unwrap_err();
        assert!(
            error.contains(
                "contains unknown key 'unknown'; expected `sql`, `enableExternalTemplates`, value"
            ),
            "{error}"
        );
    }
}
