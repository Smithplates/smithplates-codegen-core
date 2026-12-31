//! Process arguments, Smithy environment variables, projected input and publication.

use crate::Generation;
use serde_json::Value;
use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[doc(hidden)]
pub mod files;
#[cfg(test)]
mod tests;

type Transform = fn(&Value, &Value) -> Result<Value, String>;

/// Run a generator with the projected model, unwrapped settings and project root.
/// Inspection also receives the requested relative artifact path. Supplying a
/// transform enables `--openapi`. Return `Ok(None)` from generation only for
/// an intentional no-op; an empty artifact map otherwise fails publication.
pub fn run_with(
    program: &str,
    version: &str,
    transform: Option<Transform>,
    generate: impl FnOnce(Value, &Value, &Path) -> Result<Option<Generation>, String>,
    inspect: impl FnOnce(Value, &Value, &Path, &str) -> Result<Value, String>,
) -> ExitCode {
    let input = read_input(
        program,
        version,
        transform,
        env::args_os().skip(1),
        io::stdin().lock(),
    );
    let result = input.and_then(|input| {
        let Some(Input {
            model,
            settings,
            root,
            output,
            inspect: path,
            openapi,
        }) = input
        else {
            return Ok(());
        };
        if let Some(path) = path {
            let path = path.to_str().ok_or("expected a UTF-8 output path")?;
            let contexts = inspect(model, &settings, &root, path)?;
            return serde_json::to_writer_pretty(io::stdout().lock(), &contexts)
                .map_err(|e| format!("stdout: {e}"));
        }
        let artifacts = if let Some(transform) = openapi {
            let staged = transform(&model, &settings)?;
            let bytes = serde_json::to_vec(&staged).map_err(|e| format!("model.json: {e}"))?;
            BTreeMap::from([(PathBuf::from("model.json"), bytes)])
        } else {
            let Some(generation) = generate(model, &settings, &root)? else {
                return Ok(());
            };
            for warning in generation.warnings {
                eprintln!("smithplates: warning: {warning}");
            }
            generation.artifacts
        };
        files::publish(&output, &artifacts).map_err(|e| format!("output {}: {e}", output.display()))
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("smithplates: {error}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Debug)]
struct Input {
    model: Value,
    settings: Value,
    root: PathBuf,
    output: PathBuf,
    inspect: Option<PathBuf>,
    openapi: Option<Transform>,
}

fn usage(program: &str, openapi: bool) -> String {
    let mut text = format!(
        "usage: {program} --settings FILE [--output DIR] < projected-model.json
       {program} --settings FILE --inspect RELATIVE_PATH < projected-model.json"
    );
    if openapi {
        text.push_str(&format!(
            "\n       {program} --openapi [--settings FILE] [--output DIR] < projected-model.json"
        ));
    }
    text.push_str(
        "\n\nSettings are relative to SMITHY_ROOT_DIR or the working directory.
Output defaults to SMITHY_PLUGIN_DIR or the working directory.",
    );
    if openapi {
        text.push_str("\n--openapi stages the transformed Smithy AST as model.json.");
    }
    text
}

fn read_input(
    program: &str,
    version: &str,
    transform: Option<Transform>,
    mut args: impl Iterator<Item = OsString>,
    mut stdin: impl Read,
) -> Result<Option<Input>, String> {
    let usage = || usage(program, transform.is_some());
    let mut settings = None;
    let mut output = None;
    let mut openapi = None;
    let mut inspect = None;
    while let Some(arg) = args.next() {
        let mut path = || {
            args.next()
                .filter(|s| !s.is_empty() && !s.as_encoded_bytes().starts_with(b"-"))
                .map(PathBuf::from)
                .ok_or_else(|| format!("{} needs a path\n{}", arg.display(), usage()))
        };
        match arg.to_str() {
            Some("--help" | "-h") => {
                println!("{}", usage());
                return Ok(None);
            }
            Some("--version") => {
                println!("{program} {version}");
                return Ok(None);
            }
            Some("--settings") if settings.is_none() => settings = Some(path()?),
            Some("--output") if output.is_none() => output = Some(path()?),
            Some("--openapi") if transform.is_some() && openapi.is_none() => openapi = transform,
            Some("--inspect") if inspect.is_none() => inspect = Some(path()?),
            // Also accept the original run:: command's positional settings path.
            _ if settings.is_none()
                && !arg.is_empty()
                && !arg.as_encoded_bytes().starts_with(b"-") =>
            {
                settings = Some(PathBuf::from(arg));
            }
            _ => {
                return Err(format!(
                    "unexpected argument: {}\n{}",
                    arg.display(),
                    usage()
                ));
            }
        }
    }

    if inspect.is_some() && (openapi.is_some() || output.is_some()) {
        let incompatible = if transform.is_some() {
            "--openapi or --output"
        } else {
            "--output"
        };
        return Err(format!("--inspect cannot be combined with {incompatible}"));
    }
    let cwd = env::current_dir().map_err(|e| format!("working directory: {e}"))?;
    let root = env::var_os("SMITHY_ROOT_DIR").map_or_else(|| cwd.clone(), |p| cwd.join(p));
    // Smithy can pass a project-relative plugin directory while already running inside it.
    let output = match output {
        Some(path) => cwd.join(path),
        None => env::var_os("SMITHY_PLUGIN_DIR").map_or(cwd, |p| root.join(p)),
    };
    let settings = match settings {
        Some(path) => {
            let path = root.join(path);
            files::read_settings(&path).map_err(|e| format!("settings {}: {e}", path.display()))?
        }
        None if openapi.is_some() => serde_json::json!({}),
        None => return Err(format!("missing --settings\n{}", usage())),
    };
    let mut input = Vec::new();
    stdin
        .read_to_end(&mut input)
        .map_err(|e| format!("stdin: {e}"))?;
    let model: Value =
        serde_json::from_slice(&input).map_err(|e| format!("projected model on stdin: {e}"))?;
    if model["smithy"] != "2.0" || !model["shapes"].is_object() {
        return Err("expected a Smithy 2.0 JSON AST with a shapes object on stdin".into());
    }
    Ok(Some(Input {
        model,
        settings,
        root,
        output,
        inspect,
        openapi,
    }))
}
