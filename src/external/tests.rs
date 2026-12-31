use super::{Interpreter, Projection, Protection, inspect_with};
use crate::{Strategy, View};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn render(v: &View<'_>, root: &Path) -> super::Result<String> {
    Interpreter::default().render(v, root)
}

fn example(run: impl FnOnce(View<'_>, &Path)) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let model = json!({"shapes":{
        "demo#Catalog":{"type":"service","version":"1.0","traits":{"demo#custom":{"prefix":"greeting","enabled":true}}},
        "demo#GetItem":{"type":"operation","input":{"target":"demo#Item"},"traits":{"smithy.api#tags":["shop"]}},
        "demo#Item":{"type":"structure","members":{
            "async":{"target":"smithy.api#String","traits":{"smithy.api#jsonName":"display-name"}},
            "itemId":{"target":"smithy.api#String","traits":{"smithy.api#required":{}}}
        }},
        "smithy.api#String":{"type":"string"}
    }});
    let strategy = Strategy::new("rust").unwrap();
    run(
        View {
            model: &model,
            language: "rust",
            service: "demo#Catalog",
            operations: &["demo#GetItem".into()],
            models: &["demo#Item".into()],
            subject: None,
            tag: None,
            role: "client",
            variant: "reqwest",
            template: "client.txt",
            id: "custom.catalog",
            package: "catalog",
            strategy: &strategy,
            settings: &json!({"enableExternalTemplates":true}),
            output: &Value::Null,
            root: &root,
        },
        &root,
    );
}

#[test]
fn reuse_binds_each_job_and_rechecks_different_schemas_and_directories() {
    example(|mut v, root| {
        let mut programs = Interpreter::default();
        fs::write(
            root.join(v.template),
            "{{ package }}:{{ model.name }}:{{ operations.len() }}",
        )
        .unwrap();
        v.subject = Some("demo#Item");
        assert_eq!(programs.render(&v, root).unwrap(), "catalog:Item:1");
        v.subject = Some("demo#Catalog");
        v.package = "second";
        v.operations = &[];
        assert_eq!(programs.render(&v, root).unwrap(), "second:Catalog:0");
        v.subject = Some("demo#GetItem");
        assert!(
            programs
                .render(&v, root)
                .unwrap_err()
                .contains("Operation binding")
        );
        v.subject = None;
        assert!(
            programs
                .render(&v, root)
                .unwrap_err()
                .contains("requires a single")
        );
        v.subject = Some("demo#Item");
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        fs::write(other.join(v.template), "{{ model.kind }}").unwrap();
        assert_eq!(programs.render(&v, &other).unwrap(), "structure");
    });
}

#[test]
fn scope_options_and_relative_includes() {
    example(|v, root| {
        fs::create_dir(root.join("parts")).unwrap();
        fs::write(root.join(v.template), concat!(
            "{# comment #}{{ crate::quote(&service.id) }}:",
            "{% if let Some(version) = service.version %}{{ version }}{% else %}?{% endif %}",
            "{% for op in operations %}{% include \"parts/op.txt\" %}{% endfor %}",
            "{% if tag.is_some() %}bad{% else if !operations.is_empty() && operations.len() == 1 %}ok{% endif %}"
        )).unwrap();
        fs::write(
            root.join("parts/op.txt"),
            concat!(
                " {{ function(op.name) }} ",
                "{% if let Some(input) = op.input %}",
                "{% for field in input.fields %}{% include \"field.txt\" %}{% endfor %}",
                "{% endif %}{% for err in op.errors %}{{ err.id }}{% else %}: {% endfor %}"
            ),
        )
        .unwrap();
        let field = root.join("parts/field.txt");
        fs::write(&field, concat!(
            "{% let ty = field.ty %}{{ loop.index }}.{{ field.name }}({{ field.wire }}):{{ ty }}",
            "{% if !loop.last %}, {% endif %}"
        )).unwrap();
        assert_eq!(
            render(&v, root).unwrap(),
            "\"demo#Catalog\":1.0 get_item 1.async_(display-name):Option<String>, 2.item_id(itemId):String: ok"
        );
        fs::write(&field, "{{ loop.index0 }}").unwrap();
        assert_eq!(
            render(&v, root).unwrap(),
            "\"demo#Catalog\":1.0 get_item 01: ok"
        );
    });
}

#[test]
fn checks_every_branch_before_rendering() {
    example(|v, root| {
        for (src, message) in [
            (
                "{% if false %}{{ service.fields }}{% endif %}",
                "no field `fields` on Service",
            ),
            (
                "{% if true %}a{% else if false %}{{ model.name }}{% endif %}",
                "binding",
            ),
            (
                "{% if true %}a{% else %}{{ service.version.name }}{% endif %}",
                "Optional",
            ),
            (
                "{% for op in operations %}{% else %}{{ op.id }}{% endfor %}",
                "unknown template variable",
            ),
            (
                "{% for op in operations %}{% for e in op.errors %}{{ e.operations }}{% endfor %}{% endfor %}",
                "on Model",
            ),
            (
                "{% if false && service.id %}bad{% endif %}",
                "expected Bool",
            ),
            (
                "{% if let Some(id) = service.name %}bad{% endif %}",
                "expected Optional",
            ),
            (
                "{% for ch in service.name %}bad{% endfor %}",
                "expected List",
            ),
            (
                "{% if tag.is_none() %}{% let local = id %}{% endif %}{{ local }}",
                "unknown template variable",
            ),
            ("{{ render_type(service.id) }}", "expected 2 arguments"),
            (
                "{{ render_type(service.id, service.name) }}",
                "expected Bool",
            ),
            ("{{ quote(service.version) }}", "expected Text"),
            ("{{ service.version.unwrap() }}", "no method"),
            ("{{ service.version }}", "cannot print"),
            ("{{ std::env::var(\"HOME\") }}", "only named"),
            ("{{ include_str!(\"file\") }}", "unsupported expression"),
            (
                "{% macro unused() %}{{ unknown }}{% endmacro %}",
                "unsupported tag",
            ),
            ("<% val ignored = 1 %>", "Scala SSP"),
        ] {
            fs::write(root.join(v.template), src).unwrap();
            let error = render(&v, root).unwrap_err();
            assert!(
                error.contains("client.txt:1:") && error.contains(message),
                "{src}: {error}"
            );
        }
    });
}

#[test]
fn included_errors_use_fragment_coordinates_and_recover_after_edit() {
    example(|v, root| {
        fs::write(
            root.join(v.template),
            "first\n{% if service.version.is_none() %}{% include \"header.txt\" %}{% endif %}",
        )
        .unwrap();
        let header = root.join("header.txt");
        assert!(render(&v, root).unwrap_err().contains("header.txt"));
        fs::write(&header, "a\né {{ crate::quote(42) }}").unwrap();
        let error = render(&v, root).unwrap_err();
        assert!(
            error.contains("header.txt:2:19:")
                && error.contains("expected Text, got Int")
                && error.contains("client.txt:2:"),
            "{error}"
        );
        fs::write(&header, "{{ unmatched").unwrap();
        assert!(render(&v, root).unwrap_err().contains("header.txt:1:"));
        fs::write(&header, "corrected").unwrap();
        assert_eq!(render(&v, root).unwrap(), "first\n");
    });
}

#[test]
fn includes_cannot_escape_or_recurse() {
    example(|v, root| {
        for name in [
            "../secret",
            "/tmp/secret",
            "dir/../../secret",
            "C:/private",
            "./file",
            "client.txt",
        ] {
            fs::write(root.join(v.template), format!("{{% include \"{name}\" %}}")).unwrap();
            let err = render(&v, root).unwrap_err();
            assert!(
                err.contains("unsafe relative") || err.contains("include cycle"),
                "{err}"
            );
        }
        for i in 0..16 {
            let here = if i == 0 {
                v.template.into()
            } else {
                format!("{i}.txt")
            };
            fs::write(
                root.join(here),
                format!("{{% include \"{}.txt\" %}}", i + 1),
            )
            .unwrap();
        }
        fs::write(root.join("16.txt"), "end").unwrap();
        assert!(render(&v, root).unwrap_err().contains("depth"));
    });
}

#[test]
fn traits_bindings_and_whitespace() {
    example(|mut v, root| {
        v.subject = Some("demo#Item");
        fs::write(
            root.join(v.template),
            concat!(
                "{% let found = service.has_trait(\"demo#custom\") %}",
                "{% if found %}{% if let Some(node) = service.get_trait(\"demo#custom\") %}",
                "{% if let Some(prefix) = node.get(\"prefix\") %}{{ prefix.json }}{% endif %}",
                "{% endif %}{% endif %}",
                "   {{- model.id -}}   {{ subject.kind }}\n",
                "{% raw %}{{ no_interpolation }}{% endraw %}\n"
            ),
        )
        .unwrap();
        assert_eq!(
            render(&v, root).unwrap(),
            "\"greeting\"demo#Itemstructure\n{{ no_interpolation }}\n"
        );
        assert_eq!(
            Interpreter::default().inspect(&v).unwrap()["values"]["model"]["fields"][0]["ty"],
            "Option<String>"
        );
        v.subject = Some("demo#GetItem");
        assert!(render(&v, root).unwrap_err().contains("Operation binding"));
    });
}

#[test]
fn explicit_opt_in_precedes_any_file_read() {
    example(|v, root| {
        for settings in [
            json!({}),
            json!({"enableExternalTemplates":false}),
            json!({"enableExternalTemplates":"true"}),
        ] {
            let v = View {
                settings: &settings,
                ..v
            };
            assert!(
                render(&v, root)
                    .unwrap_err()
                    .contains("enableExternalTemplates")
            );
        }
    });
}

#[test]
fn enum_and_union_values_do_not_inherit_structure_optionality() {
    example(|v, root| {
        let mut model = v.model.clone();
        model["shapes"]["demo#Color"] = json!({"type":"enum","members":{
            "red":{"target":"smithy.api#Unit","traits":{"smithy.api#enumValue":"r"}},
            "blue":{"target":"smithy.api#Unit"}
        }});
        model["shapes"]["demo#Message"] = json!({"type":"union","members":{
            "byName":{"target":"smithy.api#String"}
        }});
        model["shapes"]["demo#Catalog"]["traits"]["demo#custom"]["items"] =
            json!([1, "two", false]);
        let models = ["demo#Color".into(), "demo#Message".into()];
        let v = View {
            model: &model,
            models: &models,
            ..v
        };
        fs::write(
            root.join(v.template),
            concat!(
                "{% for m in models %}{% for f in m.fields %}",
                "{{ f.name }}/{{ f.wire }}/{{ f.ty }}/{{ f.optional }} ",
                "{% endfor %}{% endfor %}",
                "{% if let Some(custom) = service.get_trait(\"demo#custom\") %}",
                "{% if let Some(node) = custom.get(\"items\") %}",
                "{% if let Some(items) = node.as_array() %}",
                "{% for item in items %}{{ item.json }}{% endfor %}",
                "{% endif %}{% endif %}{% endif %}"
            ),
        )
        .unwrap();
        assert_eq!(
            render(&v, root).unwrap(),
            "Blue/blue/String/false Red/r/String/false ByName/byName/String/false 1\"two\"false"
        );
    });
}

#[test]
fn repeated_includes_share_checked_code_until_a_local_changes() {
    example(|v, root| {
        fs::write(root.join("nested.txt"), "{% include \"name.txt\" %}").unwrap();
        fs::write(root.join("name.txt"), "{{ item }}|").unwrap();
        fs::write(
            root.join(v.template),
            concat!(
                "{% let item = service.name %}",
                "{% include \"nested.txt\" %}{% include \"nested.txt\" %}",
                "{% let item = package %}",
                "{% include \"nested.txt\" %}{% include \"nested.txt\" %}",
            ),
        )
        .unwrap();
        let mut programs = Interpreter::default();
        assert_eq!(
            programs.render(&v, root).unwrap(),
            "Catalog|Catalog|catalog|catalog|"
        );
        let steps = &programs.deck.as_ref().unwrap().block;
        let include = |index: usize| match &steps[index] {
            super::Step::Include(_, body) => body,
            _ => panic!("expected include at {index}"),
        };
        assert!(std::rc::Rc::ptr_eq(include(1), include(2)));
        assert!(!std::rc::Rc::ptr_eq(include(2), include(4)));
        assert!(std::rc::Rc::ptr_eq(include(4), include(5)));
    });
}

#[test]
fn repeated_includes_charge_nested_sources_and_report_the_failing_site() {
    example(|v, root| {
        let source = concat!(
            "{% if false %}{% include \"nested.txt\" %}\n",
            "{% include \"nested.txt\" %}{% endif %}"
        );
        let nested = "first\n{% include \"leaf.txt\" %}";
        fs::write(root.join(v.template), source).unwrap();
        fs::write(root.join("nested.txt"), nested).unwrap();
        let leaf = root.join("leaf.txt");
        let available = (4 * 1024 * 1024 - source.len() - 256) / 2 - nested.len() - 512;
        fs::write(&leaf, "x".repeat(available)).unwrap();
        assert_eq!(render(&v, root).unwrap(), "");
        fs::write(&leaf, "x".repeat(available + 1)).unwrap();
        let error = render(&v, root).unwrap_err();
        assert!(
            error.contains("expanded template source exceeds 4 MiB")
                && error.contains("nested.txt:2:")
                && error.contains("client.txt:2:"),
            "{error}"
        );
    });
}

#[test]
fn lexical_includes_are_checked_in_each_scope() {
    example(|v, root| {
        fs::write(root.join("fragment.txt"), "{{ item.fields.len() }}").unwrap();
        fs::write(root.join(v.template), concat!(
            "{% for item in models %}{% include \"fragment.txt\" %}{% endfor %}",
            "{% if false %}{% for item in operations %}{% include \"fragment.txt\" %}{% endfor %}{% endif %}",
        )).unwrap();
        let error = render(&v, root).unwrap_err();
        assert!(
            error.contains("fragment.txt:1:9:") && error.contains("on Operation"),
            "{error}"
        );
        fs::write(
            root.join(v.template),
            concat!(
                "{% if false %}{% for item in models %}{% include \"fragment.txt\" %}",
                "{% let item = service %}{% include \"fragment.txt\" %}{% endfor %}{% endif %}",
            ),
        )
        .unwrap();
        let error = render(&v, root).unwrap_err();
        assert!(
            error.contains("fragment.txt:1:9:") && error.contains("on Service"),
            "{error}"
        );
        fs::write(
            root.join(v.template),
            "{% include \"nested.txt\" %}{{ local }}",
        )
        .unwrap();
        fs::write(root.join("nested.txt"), "{% let local = service.name %}").unwrap();
        assert!(
            render(&v, root)
                .unwrap_err()
                .contains("unknown template variable `local`")
        );
    });
}

#[test]
fn rendering_and_inspection_reject_shadowed_roots_before_evaluation() {
    example(|v, root| {
        let reserved = [
            "id",
            "subject",
            "operation",
            "models",
            "service",
            "loop",
            "true",
            "false",
            "_",
            "crate",
            "super",
            "self",
        ];
        for key in reserved
            .into_iter()
            .chain(["", "1", "2nd", "Some", "a.b", "a-b"])
        {
            let collision = || Some(Projection::new(key, || Ok(true)));
            let kind = if reserved.contains(&key) {
                "reserved"
            } else {
                "invalid"
            };
            let error = format!("{kind} template variable `{key}`");
            assert_eq!(inspect_with(&v, collision()).unwrap_err(), error);
            assert_eq!(
                Interpreter::default()
                    .render_with(&v, root, collision())
                    .unwrap_err(),
                error
            );
        }
    });
}

#[test]
fn projection_types_are_checked_before_use_and_values_are_scoped_to_each_job() {
    struct Item {
        name: String,
    }
    struct Catalog {
        items: Vec<Item>,
        note: Option<String>,
    }
    crate::expose!(Catalog { items, note });
    crate::expose!(Item { name });

    example(|v, root| {
        let mut programs = Interpreter::default();
        let path = root.join(v.template);
        let unused = || {
            Projection::new("catalog", || -> super::Result<Catalog> {
                panic!("unvisited projection was evaluated")
            })
        };
        fs::write(
            &path,
            "{% if false %}{% for i in catalog.items %}{{ i.missing }}{% endfor %}{% endif %}",
        )
        .unwrap();
        assert!(
            programs
                .render_with(&v, root, Some(unused()))
                .unwrap_err()
                .contains("no field `missing` on Item")
        );
        fs::write(&path, "{{ catalog.items }}").unwrap();
        assert!(
            programs
                .render_with(&v, root, Some(unused()))
                .unwrap_err()
                .contains("cannot print List(Item);")
        );
        fs::write(&path, "{% if false %}{{ catalog.items.len() }}{% endif %}").unwrap();
        assert_eq!(programs.render_with(&v, root, Some(unused())).unwrap(), "");

        let mut programs = Interpreter::default();
        fs::write(
            &path,
            concat!(
                "{% let c = catalog %}{{ service.name }}:{{ catalog.items.len() }}",
                "{% for i in c.items %}:{{ i.name }}{% endfor %}",
            ),
        )
        .unwrap();
        let projection =
            |items| Projection::new("catalog", move || Ok(Catalog { items, note: None }));
        let items = || {
            vec![Item {
                name: "first".into(),
            }]
        };
        assert_eq!(
            programs
                .render_with(&v, root, Some(projection(items())))
                .unwrap(),
            "Catalog:1:first"
        );
        assert_eq!(
            programs
                .render_with(&v, root, Some(projection(vec![])))
                .unwrap(),
            "Catalog:0"
        );
        let context = inspect_with(&v, Some(projection(items()))).unwrap();
        assert_eq!(context["types"]["catalog"], "Catalog");
        assert_eq!(
            context["values"]["catalog"],
            json!({"items":[{"name":"first"}],"note":null})
        );
        assert!(
            programs
                .render_with(&v, root, Some(Projection::new("catalog", || Ok(false))))
                .unwrap_err()
                .contains("on Bool")
        );
        assert!(
            programs
                .render(&v, root)
                .unwrap_err()
                .contains("unknown template variable `catalog`")
        );
    });
}

#[test]
fn protection_rechecks_cached_includes_and_verbatim_helpers() {
    #[derive(askama::Template)]
    #[template(source = "bundled", ext = "txt")]
    struct Page {}
    crate::expose!(Page {});

    example(|v, root| {
        let settings = json!({"enableExternalTemplates":true,"templateSourcesDirectory":"."});
        let v = View {
            settings: &settings,
            ..v
        };
        let mut programs = Interpreter::default();
        fs::create_dir(root.join("shared")).unwrap();
        let fragment = root.join("shared/header.txt");
        fs::write(&fragment, "edited").unwrap();
        let source = "{% include \"shared/header.txt\" %}";
        fs::write(root.join("other.txt"), source).unwrap();
        fs::write(root.join(v.template), source).unwrap();
        assert_eq!(programs.page(&v, "other.txt", &Page {}).unwrap(), "edited");
        assert_eq!(programs.render(&v, root).unwrap(), "edited");
        programs.protect(Protection {
            lookup: |key| (key == "shared/header.txt").then_some(b"original"),
            reason: "expected bundled source",
        });
        for error in [
            programs.page(&v, "other.txt", &Page {}).unwrap_err(),
            programs.render(&v, root).unwrap_err(),
            programs
                .verbatim(&v, "shared/header.txt", "original")
                .unwrap_err(),
        ] {
            assert!(
                error.contains("shared/header.txt") && error.contains("expected bundled source"),
                "{error}"
            );
        }
        fs::write(&fragment, "original").unwrap();
        assert_eq!(
            programs.page(&v, "other.txt", &Page {}).unwrap(),
            "original"
        );
        assert_eq!(programs.render(&v, root).unwrap(), "original");
    });
}
