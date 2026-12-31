//! Build helper for a provider's `resources/` tree and editable `templates/`.
use std::{env, fs, path::Path};

/// Write two deterministic byte lookups to `OUT_DIR/assets.rs`.
/// Call from the language crate's `build.rs`.
pub fn embed() {
    let mut output = String::new();
    for (lookup, root) in [("asset", "resources"), ("http_page", "templates")] {
        let root = Path::new(root);
        let mut entries = Vec::new();
        collect(root, root, &mut entries);
        entries.sort_unstable();
        output.push_str(&format!(
            "pub fn {lookup}(key: &str) -> Option<&'static [u8]> {{ match key {{ {} _ => None }} }}\n",
            entries.join("\n")
        ));
    }
    fs::write(
        Path::new(&env::var_os("OUT_DIR").unwrap()).join("assets.rs"),
        output,
    )
    .unwrap();
}

fn collect(root: &Path, dir: &Path, entries: &mut Vec<String>) {
    println!("cargo:rerun-if-changed={}", dir.display());
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let ty = entry.file_type().unwrap();
        if ty.is_dir() {
            collect(root, &path, entries);
        } else if ty.is_file() {
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if !matches!(
                ext,
                "json" | "py" | "pyi" | "ts" | "rs" | "txt" | "askama" | "j2"
            ) {
                continue;
            }
            let key = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            entries.push(format!(
                "{key:?} => Some(include_bytes!({:?})),",
                path.canonicalize().unwrap()
            ));
        }
    }
}
