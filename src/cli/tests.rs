use super::*;
use std::fs;

const MODEL: &str =
    r#"{"smithy":"2.0","metadata":{"z":12345678901234567890.123456789,"a":0},"shapes":{}}"#;

fn standalone(args: &[&str], model: &str) -> Result<Option<Input>, String> {
    read_input(
        "smithplates-example",
        "1.0",
        None,
        args.iter().map(OsString::from),
        model.as_bytes(),
    )
}

#[test]
fn standalone_reads_language_settings_and_preserves_projected_nodes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let path = root.join("client settings.json");
    let settings = serde_json::json!({"example":{"feature":{"outputs":[]}}});
    fs::write(&path, settings.to_string()).unwrap();
    let path = path.to_str().unwrap();
    let input = standalone(&["--settings", path, "--output", "out"], MODEL)
        .unwrap()
        .unwrap();
    assert_eq!(input.model.to_string(), MODEL);
    assert_eq!(input.settings, settings);
    assert_eq!(input.output, env::current_dir().unwrap().join("out"));
    assert!(input.inspect.is_none());

    let input = standalone(&[path, "--inspect", "src/client.rs"], MODEL)
        .unwrap()
        .unwrap();
    assert_eq!(input.settings, settings);
    assert_eq!(input.inspect.as_deref(), Some(Path::new("src/client.rs")));
}

#[test]
fn standalone_checks_options_before_reading_files_or_stdin() {
    assert!(!usage("smithplates-example", false).contains("--openapi"));
    for (args, error) in [
        (&["--openapi"][..], "unexpected argument: --openapi"),
        (&["--settings", "--output"], "--settings needs a path"),
        (
            &["config", "--settings", "other"],
            "unexpected argument: --settings",
        ),
        (
            &["--inspect", "x", "--output", "out"],
            "--inspect cannot be combined with --output",
        ),
        (&[], "missing --settings"),
    ] {
        assert!(standalone(args, "").unwrap_err().starts_with(error));
    }
}

#[test]
fn rejects_wrapped_settings_before_invalid_stdin() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("settings.json");
    let args = [path.to_str().unwrap()];
    for text in ["[]", r#"{"plugins":{}}"#, r#"{"smithplates":{}}"#] {
        fs::write(&path, text).unwrap();
        let error = standalone(&args, "").unwrap_err();
        assert!(error.contains("expected the unwrapped plugins.smithplates settings object"));
    }
    fs::write(&path, "{}").unwrap();
    for model in ["", "null", r#"{"smithy":"2.0","shapes":[]}"#, "{} {}"] {
        assert!(standalone(&args, model).unwrap_err().contains("stdin"));
    }
}

#[cfg(unix)]
#[test]
fn rejects_links_to_settings_and_their_ancestors() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fs::create_dir(root.join("config")).unwrap();
    fs::write(root.join("config/settings.json"), "{}").unwrap();
    symlink("config", root.join("link")).unwrap();
    symlink("config/settings.json", root.join("link.json")).unwrap();
    for name in ["link/settings.json", "link.json"] {
        let error = files::read_settings(&root.join(name)).unwrap_err();
        assert!(error.contains("symbolic link"), "{error}");
    }
}
