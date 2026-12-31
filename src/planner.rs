use crate::{
    Generation, Strategy, View,
    deck::{self, Artifact},
    model::{self, Service, selector},
    name, namespace,
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Bound::{Included, Unbounded},
    path::{Path, PathBuf},
    rc::Rc,
};

type Result<T> = std::result::Result<T, String>;

impl Generation {
    pub fn insert(&mut self, path: &str, data: Vec<u8>) -> Result<()> {
        deck::relative(path)?;
        let path = PathBuf::from(path);
        // A path and its descendants are contiguous in component order.
        if let Some((next, previous)) = self.artifacts.range::<PathBuf, _>(&path..).next()
            && next.starts_with(&path)
        {
            if next != &path {
                return Err(format!("file and directory conflict: {}", path.display()));
            }
            if previous != &data {
                return Err(format!(
                    "path collision: {} has different content",
                    path.display()
                ));
            }
            return Ok(());
        }
        // An ancestor file cannot have descendants, so it would be the last
        // key at or before the parent. Often even the first key sorts later.
        let parent = path.parent().unwrap();
        if let Some((first, _)) = self.artifacts.first_key_value()
            && first.as_path() <= parent
            && self
                .artifacts
                .range::<Path, _>((Unbounded, Included(parent)))
                .next_back()
                .is_some_and(|(prev, _)| parent.starts_with(prev))
        {
            return Err(format!("file and directory conflict: {}", path.display()));
        }
        self.artifacts.insert(path, data);
        Ok(())
    }
}

pub type Inspection<'a> = Option<(&'a str, &'a mut Vec<Value>)>;
pub fn aliases(model: &Value, selected: &[Service], models: &[String]) -> Result<Vec<String>> {
    let system = crate::neutral::lower(model, selected, models)?;
    Ok(system
        .models
        .values()
        .filter(|m| matches!(m.kind, crate::neutral::ModelKind::Alias(_)))
        .map(|m| m.id.to_string())
        .collect())
}

/// Even a group with no matching tags must validate its deck.
pub fn skip_empty(
    selected: &[Service],
    entry: &Value,
    available: &[Service],
    marker: &str,
    path: &str,
    result: &mut Generation,
) -> bool {
    if !selected.is_empty() {
        return false;
    }
    let no_tags = selector(entry, "tags").is_empty();
    if !selector(entry, "services").is_empty() && no_tags {
        let all = available.iter().map(|s| s.id.as_str()).collect::<Vec<_>>();
        result.warnings.push(format!(
            "{path}: no @{} matches filter; available services: {}",
            name(marker),
            all.join(", ")
        ));
    }
    available.is_empty() || no_tags
}

/// Shared expansion and path rules for one output and one role.
pub struct Plan<'a> {
    pub model: &'a Value,
    pub settings: &'a Value,
    pub language: &'a str,
    pub entry: &'a Value,
    pub services: &'a [Service],
    pub models: &'a [String],
    pub aliases: &'a [String],
    pub root: &'a Path,
    pub strategy: &'a Strategy,
    pub section: &'a Value,
    pub target: &'a Value,
}

pub struct Group<'a> {
    pub service: &'a Service,
    pub subject: Option<&'a str>,
    pub tag: Option<&'a str>,
    pub members: Option<Vec<String>>,
}

impl<'a> Group<'a> {
    fn service(service: &'a Service) -> Self {
        Self {
            service,
            subject: None,
            tag: None,
            members: None,
        }
    }
}

impl Plan<'_> {
    pub fn jobs<'a>(
        &'a self,
        artifact: &'a Artifact,
        paths: &mut BTreeMap<String, &'a str>,
        jobs: &mut Vec<(String, &'a Artifact, Group<'a>)>,
    ) -> Result<()> {
        for group in self.expand(artifact) {
            let path = self.path(artifact, &group)?;
            if let Some(id) = paths.insert(path.clone(), &artifact.id) {
                return Err(format!(
                    "Duplicate resolved output path '{path}': {id}, {}",
                    artifact.id
                ));
            }
            jobs.push((path, artifact, group));
        }
        Ok(())
    }

    pub fn job_view<'a>(
        &'a self,
        artifact: &'a Artifact,
        group: &'a Group<'_>,
        package: &'a str,
    ) -> View<'a> {
        let mut view = self.view(group.service, package);
        view.id = &artifact.id;
        view.template = &artifact.template;
        view.role = &artifact.role;
        view.variant = &artifact.variant;
        view.subject = group.subject;
        view.tag = group.tag;
        if let Some(members) = &group.members {
            if artifact.binding.kind == "operation" {
                view.operations = members;
            } else {
                view.models = members;
            }
        }
        view
    }

    pub fn view<'a>(&'a self, service: &'a Service, package: &'a str) -> View<'a> {
        View {
            model: self.model,
            language: self.language,
            settings: self.settings,
            output: self.entry,
            service: &service.id,
            operations: &service.operations,
            models: self.models,
            subject: None,
            tag: None,
            role: "sql",
            variant: "",
            template: "",
            id: "",
            package,
            strategy: self.strategy,
            root: self.root,
        }
    }

    pub fn expand<'a>(&'a self, a: &Artifact) -> Vec<Group<'a>> {
        let namespaces = selector(self.entry, "namespaces");
        let matches = |id: &str| namespaces.is_empty() || namespaces.contains(namespace(id));
        let mut result = vec![];
        let mut emitted = BTreeSet::new();
        for service in self.services {
            let ids = match a.binding.kind.as_str() {
                "once" => {
                    let first = self.services.iter().min_by_key(|s| name(&s.id)).unwrap();
                    result.push(Group::service(first));
                    break;
                }
                "service" => {
                    if a.template.starts_with("models/") && !matches(&service.id) {
                        continue;
                    }
                    if a.path.contains("{{service") || emitted.insert(namespace(&service.id)) {
                        result.push(Group::service(service));
                    }
                    continue;
                }
                "model" if a.binding.filters.iter().any(|f| f["kind"] == "alias") => self.aliases,
                "model" => self.models,
                _ => &service.operations,
            };
            let mut groups: BTreeMap<Option<&str>, Vec<String>> = BTreeMap::new();
            for id in ids {
                if a.binding.kind == "model" && !matches(id) {
                    continue;
                }
                let shape = &self.model["shapes"][id];
                if !a.binding.matches(shape) {
                    continue;
                }
                match a.binding.group_by.as_deref() {
                    Some("tag") => {
                        for tag in model::tags(shape) {
                            groups.entry(Some(tag)).or_default().push(id.clone());
                        }
                    }
                    Some("all") => groups.entry(None).or_default().push(id.clone()),
                    _ => result.push(Group {
                        subject: Some(id),
                        ..Group::service(service)
                    }),
                }
            }
            for (tag, ids) in groups {
                result.push(Group {
                    tag,
                    members: Some(ids),
                    ..Group::service(service)
                });
            }
            if a.binding.kind == "model" {
                break;
            }
        }
        result
    }

    pub fn package(&self, ns: &str) -> String {
        if let Some(package) = self.entry["packageName"]
            .as_str()
            .or_else(|| self.target["packageName"].as_str())
        {
            return package.to_string();
        }
        let mut parts: Vec<_> = self
            .root_namespace()
            .split('.')
            .filter(|s| !s.is_empty())
            .collect();
        let package = self.strategy.package(ns);
        if !package.is_empty() {
            parts.push(&package)
        }
        parts.join(self.strategy.separator())
    }

    pub fn root_namespace(&self) -> &str {
        self.section["rootNamespace"].as_str().unwrap_or_default()
    }

    pub fn destination(&self, test: bool, path: &str) -> Result<String> {
        if path.contains("{{") || path.contains("}}") {
            return Err(format!("unresolved path placeholder: {path}"));
        }
        let base = self.entry[if test {
            "testOutputDir"
        } else {
            "sourceOutputDir"
        }]
        .as_str()
        .ok_or("missing output directory")?;
        if base.starts_with('/') || base.is_empty() {
            return Err(format!("unsafe output directory: {base:?}"));
        }
        let base = base.trim_end_matches('/');
        deck::relative(path)?;
        if base == "." {
            return Ok(path.to_owned());
        }
        let path = format!("{base}/{path}");
        deck::relative(&path)?;
        Ok(path)
    }

    pub fn path(&self, a: &Artifact, g: &Group<'_>) -> Result<String> {
        let mut path = a.path.clone();
        let mut set =
            |key: &str, value: &str| path = path.replace(&format!("{{{{{key}}}}}"), value);
        let service = &g.service.id;
        let mut ns = Some(namespace(service));
        if a.binding.kind == "model" {
            ns = g.subject.map(namespace).or_else(|| {
                g.members.as_ref().and_then(|ids| {
                    let first = namespace(ids.first()?);
                    ids.iter().all(|id| namespace(id) == first).then_some(first)
                })
            });
        } else if a.binding.kind == "once" {
            if !self
                .services
                .iter()
                .all(|s| namespace(&s.id) == namespace(service))
            {
                ns = None
            }
        } else {
            set("serviceName", name(service));
            set("serviceClassName", &self.strategy.base_class(name(service)));
            set("serviceFileName", &self.strategy.base_file(name(service)));
            set("serviceModuleName", &self.strategy.member(name(service)));
            set("serviceShapeId", service);
            set("serviceNamespace", namespace(service));
            set(
                "serviceVersion",
                self.model["shapes"][service]["version"]
                    .as_str()
                    .unwrap_or_default(),
            );
        }
        if let Some(ns) = ns {
            set("packageName", &self.package(ns));
            set("smithyNamespaceDir", &ns.replace('.', "/"));
            if matches!(a.binding.kind.as_str(), "model" | "once") {
                set("modelNamespace", ns)
            }
        } else if [
            "{{packageName}}",
            "{{modelNamespace}}",
            "{{smithyNamespaceDir}}",
        ]
        .iter()
        .any(|token| a.path.contains(token))
        {
            return Err(format!(
                "{}: {} binding spans multiple namespaces",
                a.id, a.binding.kind
            ));
        }
        if let Some(id) = g.subject {
            let kind = &a.binding.kind;
            set(&format!("{kind}Name"), name(id));
            let (class, file) = if kind == "model" {
                (self.strategy.class(name(id)), self.strategy.file(name(id)))
            } else {
                (
                    self.strategy.base_class(name(id)),
                    self.strategy.base_file(name(id)),
                )
            };
            set(&format!("{kind}ClassName"), &class);
            set(&format!("{kind}FileName"), &file);
            set(&format!("{kind}ShapeId"), id);
            set(&format!("{kind}Namespace"), namespace(id));
        }
        if let Some(tag) = g.tag {
            set("tagName", &self.strategy.member(tag))
        }
        let root = self.root_namespace().replace('.', "/");
        if root.is_empty() {
            path = path.replace("{{rootNamespaceDir}}/", "")
        }
        path = path.replace("{{rootNamespaceDir}}", &root);
        self.destination(a.test, &path)
            .map_err(|e| format!("{}: {e}", a.id))
    }
}

/// One renderer in one output plan. Operations can belong to several services
/// with different auth and errors, and a group can select a subset of them.
pub struct OperationCache<'a, T> {
    shapes: &'a Value,
    services: BTreeMap<String, ServiceOperations<'a, T>>,
}

struct ServiceOperations<'a, T> {
    by_id: HashMap<&'a str, Rc<T>>,
    ordered: BTreeMap<Vec<String>, Vec<Rc<T>>>,
}

impl<'a, T> OperationCache<'a, T> {
    pub fn new(model: &'a Value) -> Self {
        Self {
            shapes: &model["shapes"],
            services: BTreeMap::new(),
        }
    }

    pub fn select(
        &mut self,
        v: &View<'_>,
        build: impl Fn(&'a Value, &'a str) -> Result<T>,
        key: impl Fn(&T) -> (&'a str, &'a str),
    ) -> Result<&[Rc<T>]> {
        let service = self
            .services
            .entry(v.service.to_owned())
            .or_insert_with(|| ServiceOperations {
                by_id: HashMap::new(),
                ordered: BTreeMap::new(),
            });
        if !service.ordered.contains_key(v.operations) {
            // Build in the first requesting view's order so failures precede sorting.
            let shapes = self.shapes.as_object().ok_or("missing shapes")?;
            let mut ops = Vec::with_capacity(v.operations.len());
            for id in v.operations {
                if let Some(op) = service.by_id.get(id.as_str()) {
                    ops.push(Rc::clone(op));
                } else {
                    let (id, _) = shapes
                        .get_key_value(id)
                        .ok_or_else(|| format!("{}: unresolved operation {id}", v.service))?;
                    let op = Rc::new(build(self.shapes, id)?);
                    service.by_id.insert(id, Rc::clone(&op));
                    ops.push(op);
                }
            }
            ops.sort_by_key(|op| key(op));
            service.ordered.insert(v.operations.to_vec(), ops);
        }
        Ok(&service.ordered[v.operations])
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn nested_siblings_keep_component_order_and_reject_conflicts_and_aliases() {
        let paths = ["a/b/c", "a/b.txt", "a/bb", "a.txt", "aa/file", "β"];
        let mut reversed = paths;
        reversed.reverse();
        for order in [paths, reversed] {
            let mut result = Generation::default();
            for path in order {
                result.insert(path, vec![1]).unwrap();
            }
            for path in ["a", "a/b", "a/b/c/d", "aa/file/x/y", "β/child"] {
                assert_eq!(
                    result.insert(path, vec![1]).unwrap_err(),
                    format!("file and directory conflict: {path}")
                );
            }
            for alias in ["a//b/c", "a/./b/c", "a/b/c/", r"a\b\c"] {
                assert_eq!(
                    result.insert(alias, vec![1]).unwrap_err(),
                    format!("unsafe relative path: {alias:?}")
                );
            }
            assert!(result.artifacts.keys().eq(paths.map(Path::new)));
        }
    }

    #[test]
    fn paths_conflict_in_both_orders_but_shared_directories_and_identical_files_are_valid() {
        for (first, second) in [("src/a", "src/a/b/c"), ("src/a/b/c", "src/a")] {
            let mut result = Generation::default();
            for path in ["src/a.py", "src/aa", "src/b", first, first] {
                result.insert(path, vec![1]).unwrap();
            }
            assert!(
                result
                    .insert(first, vec![2])
                    .unwrap_err()
                    .contains("path collision")
            );
            assert!(
                result
                    .insert(second, vec![1])
                    .unwrap_err()
                    .contains("file and directory conflict")
            );
            assert_eq!(result.artifacts.len(), 4);
        }
    }
}
