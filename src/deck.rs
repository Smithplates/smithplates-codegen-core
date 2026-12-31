use crate::{Lookup, model::selector};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Deck {
    default_variant: Option<String>,
    #[serde(default)]
    shared: Vec<Output>,
    #[serde(default)]
    variants: BTreeMap<String, Vec<Output>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Output {
    id: String,
    artifact_kind: String,
    overrides: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    template: Option<String>,
    binding: Option<Binding>,
    output_path: Option<String>,
    file_path: Option<String>,
    copy_to_path: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Binding {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub filters: Vec<Value>,
    pub group_by: Option<String>,
}

impl Binding {
    pub fn matches(&self, shape: &Value) -> bool {
        let tagged = crate::model::tags(shape).next().is_some();
        self.filters.iter().all(|f| match f.as_str() {
            Some("tagged") => tagged,
            Some("untagged") => !tagged,
            Some("all") => true,
            _ => {
                f["kind"] == shape["type"]
                    || (f["kind"] == "enum" && shape["type"] == "intEnum")
                    || (f["kind"] == "alias"
                        && !matches!(
                            shape["type"].as_str(),
                            Some("structure" | "union" | "enum" | "intEnum")
                        ))
            }
        })
    }
    fn validate(&self, id: &str) -> Result<(), String> {
        match self.kind.as_str() {
            "service" | "once" if self.filters.is_empty() && self.group_by.is_none() => {
                return Ok(());
            }
            "model" | "operation"
                if matches!(
                    self.group_by.as_deref(),
                    None | Some("none" | "all" | "tag")
                ) => {}
            _ => return Err(format!("{id}: invalid binding or grouping")),
        }
        for filter in &self.filters {
            if matches!(filter.as_str(), Some("tagged" | "untagged" | "all")) {
                continue;
            }
            if self.kind == "model"
                && filter.as_object().is_some_and(|m| m.len() == 1)
                && matches!(
                    filter["kind"].as_str(),
                    Some("structure" | "enum" | "union" | "alias")
                )
            {
                continue;
            }
            return Err(format!("{id}: invalid {} filter {filter}", self.kind));
        }
        Ok(())
    }
}

pub enum Source {
    Bundled,
    Template(PathBuf),
    Copy(Vec<u8>),
}

pub struct Artifact {
    pub id: String,
    pub role: String,
    pub variant: String,
    pub binding: Binding,
    pub path: String,
    pub template: String,
    pub source: Source,
    pub test: bool,
    owner: String,
    overrides: Option<String>,
}

pub fn relative(path: &str) -> Result<(), String> {
    if path.contains(['\\', ':', '\0']) || path.split('/').any(|p| matches!(p, "" | "." | "..")) {
        Err(format!("unsafe relative path: {path:?}"))
    } else {
        Ok(())
    }
}

pub enum Directory {
    Builtin(String, Lookup),
    External(PathBuf),
}

impl Directory {
    pub fn locate(value: &str, root: &Path, enabled: bool, asset: Lookup) -> Result<Self, String> {
        let value = value.trim_end_matches('/');
        if value.trim().is_empty() {
            return Err("expected a nonempty template directory".into());
        }
        if let Some(key) = value.strip_prefix("classpath:") {
            relative(key)?;
            Ok(Self::Builtin(key.to_owned(), asset))
        } else if enabled {
            let path = root.join(value);
            let canonical = path
                .canonicalize()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            if !canonical.is_dir() {
                return Err(format!("expected a template directory: {value}"));
            }
            Ok(Self::External(canonical))
        } else {
            Err(format!("enableExternalTemplates required for {value}"))
        }
    }

    fn file(&self, file: &str) -> Result<Vec<u8>, String> {
        relative(file)?;
        match self {
            Self::Builtin(prefix, asset) => {
                let dir = if file.starts_with("models/") && prefix.ends_with("/models") {
                    prefix.trim_end_matches("/models")
                } else {
                    prefix
                };
                let key = format!("{dir}/{file}");
                asset(&key)
                    .map(<[u8]>::to_vec)
                    .ok_or_else(|| format!("missing resource: {key}"))
            }
            Self::External(root) => {
                let path = root.join(file);
                let canonical = path
                    .canonicalize()
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                if !canonical.starts_with(root) || !canonical.is_file() {
                    return Err(format!("unsafe template file: {file}"));
                }
                fs::read(&canonical).map_err(|e| format!("{}: {e}", canonical.display()))
            }
        }
    }

    pub fn load(&self) -> Result<Deck, String> {
        let raw = self
            .file("outputs.json")
            .map_err(|e| format!("missing codegen output deck: {e}"))?;
        let deck: Deck = serde_json::from_slice(&raw).map_err(|e| format!("outputs.json: {e}"))?;
        if let Some(key) = &deck.default_variant
            && !deck.variants.contains_key(key)
        {
            return Err(format!("unknown defaultVariant {key}"));
        }
        Ok(deck)
    }

    fn artifact(&self, output: Output, role: &str, variant: &str) -> Result<Artifact, String> {
        let id = output.id;
        if id.trim().is_empty() {
            return Err("empty output id".into());
        }
        let test = match output.artifact_kind.as_str() {
            "test" => true,
            "src" => false,
            _ => return Err(format!("{id}: expected src or test")),
        };
        let (template, path, binding, copy) = match (
            output.kind.as_deref(),
            output.template,
            output.output_path,
            output.binding,
            output.file_path,
            output.copy_to_path,
        ) {
            (None | Some("template"), Some(t), Some(p), Some(b), None, None) => (t, p, b, false),
            (Some("static"), None, None, None, Some(t), Some(p)) => (
                t,
                p,
                Binding {
                    kind: "service".into(),
                    ..Default::default()
                },
                true,
            ),
            _ => return Err(format!("{id}: invalid template or static output fields")),
        };
        relative(&template)?;
        let owner = match binding.kind.as_str() {
            "once" => "runtime",
            "model" => "models",
            _ if template.starts_with("models/") => "models",
            _ => role,
        }
        .to_owned();
        let source = match self {
            Self::Builtin(..) if !copy && template.ends_with(".ssp") => Source::Bundled,
            Self::External(_) if !copy && template.ends_with(".ssp") => {
                return Err(format!(
                    "{id}: migrate {template} from Scala SSP to a typed Askama template"
                ));
            }
            Self::External(dir)
                if !copy
                    && [".txt", ".askama", ".j2"]
                        .iter()
                        .any(|ext| template.ends_with(ext)) =>
            {
                self.file(&template)?;
                Source::Template(dir.clone())
            }
            _ => Source::Copy(self.file(&template)?),
        };
        Ok(Artifact {
            id,
            role: role.into(),
            variant: variant.into(),
            test,
            template,
            path,
            binding,
            source,
            owner,
            overrides: output.overrides,
        })
    }
}

pub fn language_config(root: &Path, dir: &str) -> Result<Value, String> {
    let bytes = Directory::locate(dir, root, true, crate::strategy::base_config)?
        .file("base_config.json")?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{dir}/base_config.json: {e}"))
}

impl Deck {
    /// Resolve the declared default or an unambiguous single variant.
    pub fn default_key(&self, role: &str) -> Result<Option<&str>, String> {
        match (self.default_variant.as_deref(), self.variants.len()) {
            (Some(key), _) => Ok(Some(key)),
            (_, 0) => Ok(None),
            (_, 1) => Ok(self.variants.keys().next().map(String::as_str)),
            _ => Err(format!("ambiguous {role} deck variant")),
        }
    }

    /// Check shared outputs and enabled variants before any output filtering.
    pub fn overrides(&self, keys: &[String]) -> bool {
        self.shared.iter().any(|o| o.overrides.is_some())
            || keys.iter().any(|key| {
                self.variants
                    .get(key)
                    .into_iter()
                    .flatten()
                    .any(|o| o.overrides.is_some())
            })
    }
    pub fn expand(
        mut self,
        dir: &Directory,
        role: &str,
        keys: &[String],
        strict: bool,
    ) -> Result<Vec<Artifact>, String> {
        let common = keys
            .first()
            .map_or("", String::as_str)
            .trim_end_matches(".sync");
        let mut result = self
            .shared
            .into_iter()
            .map(|o| dir.artifact(o, role, common))
            .collect::<Result<Vec<_>, _>>()?;
        let require_variant = strict && !self.variants.is_empty();
        for key in keys {
            if let Some(outputs) = self.variants.remove(key) {
                for output in outputs {
                    result.push(dir.artifact(output, role, key)?);
                }
            } else if require_variant {
                return Err(format!("unknown deck variant '{key}'"));
            }
        }
        Ok(result)
    }
}

/// Detect collisions and resolve override chains before selecting jobs.
pub fn resolve(
    mut outputs: Vec<Artifact>,
    entry: &Value,
    allow: impl Fn(&Artifact, &Artifact) -> Result<bool, String>,
) -> Result<Vec<Artifact>, String> {
    let mut ids = BTreeMap::new();
    let mut overridden = BTreeSet::new();
    for (index, a) in outputs.iter().enumerate() {
        if ids.insert(a.id.clone(), index).is_some() {
            return Err(format!("duplicate output id: {}", a.id));
        }
        if let Some(parent) = &a.overrides
            && !overridden.insert(parent.clone())
        {
            return Err(format!("multiple overrides of {parent}"));
        }
    }
    let targets = selector(entry, "targets");
    let mut keep = BTreeSet::new();
    for a in &outputs {
        let mut current = a;
        let mut seen = BTreeSet::new();
        while let Some(parent) = &current.overrides {
            if !seen.insert(parent) {
                return Err(format!("cyclic output override: {parent}"));
            }
            current = &outputs[*ids
                .get(parent)
                .ok_or_else(|| format!("{}: unknown output override {parent}", a.id))?];
        }
        if overridden.contains(&a.id) {
            continue;
        }
        let enabled = allow(a, current)?;
        a.binding.validate(&a.id)?;
        if enabled && (targets.is_empty() || targets.contains(current.owner.as_str())) {
            keep.insert(a.id.clone());
        }
    }
    outputs.retain(|a| keep.contains(&a.id));
    Ok(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller_asset(key: &str) -> Option<&'static [u8]> {
        match key {
            "custom/outputs.json" => Some(
                br#"{"shared":[{"id":"helper","artifactKind":"src","template":"helper.py","outputPath":"helper.py","binding":{"type":"once"}}]}"#,
            ),
            "custom/helper.py" => Some(b"caller helper"),
            _ => None,
        }
    }

    #[test]
    fn builtin_decks_only_read_caller_assets() {
        let missing = Directory::Builtin("python/src/telemetry".into(), |_| None);
        assert_eq!(
            missing.load().err().unwrap(),
            "missing codegen output deck: missing resource: python/src/telemetry/outputs.json"
        );

        let supplied = Directory::Builtin("custom".into(), caller_asset);
        let deck = supplied.load().unwrap();
        let artifacts = deck.expand(&supplied, "server", &[], true).unwrap();
        assert_eq!(artifacts.len(), 1);
        assert_eq!(artifacts[0].id, "helper");
        assert!(matches!(&artifacts[0].source, Source::Copy(bytes) if bytes == b"caller helper"));
    }
}
