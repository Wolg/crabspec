//! What the enclosing crate's `Cargo.toml` already depends on, so module mode names only the
//! dependencies that are missing. A small reader for the parts of TOML that `[dependencies]`
//! use, not a TOML parser: anything it can't read counts as absent (a warning too many, never
//! one too few).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A dependency as declared: its features, whether it defers to the workspace, is optional,
/// or names another package.
#[derive(Debug, Default, Clone)]
struct Declared {
    features: Vec<String>,
    workspace: bool,
    optional: bool,
    package: Option<String>,
}

/// The crate's unconditional dependencies (not target-specific, optional, renamed, dev or
/// build ones: none of those reliably provides the crate under its own name), with features.
#[derive(Debug)]
pub struct CrateDeps {
    pub manifest: PathBuf,
    deps: BTreeMap<String, Vec<String>>,
}

impl CrateDeps {
    /// The features declared for `name`, if it is a dependency.
    pub fn features(&self, name: &str) -> Option<&[String]> {
        self.deps.get(&normalize(name)).map(Vec::as_slice)
    }

    pub fn has(&self, name: &str) -> bool {
        self.deps.contains_key(&normalize(name))
    }
}

fn normalize(name: &str) -> String {
    name.trim()
        .trim_matches('"')
        .trim_matches('\'')
        .replace('-', "_")
}

/// The directories `dir` and above that may hold its crate's (or workspace's) manifest:
/// up to the first with `.git`, never above the home directory.
fn bounded_ancestors(dir: &Path) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(|h| super::paths::resolve(Path::new(&h)));
    let mut out = Vec::new();
    for d in dir.ancestors() {
        out.push(d.to_path_buf());
        if d.join(".git").exists() || home.as_deref() == Some(d) {
            break;
        }
    }
    out
}

/// The nearest `Cargo.toml` with a `[package]` at or above `dir`, within the project (and the
/// workspace root's `[workspace.dependencies]` for `workspace = true` entries). `None` if
/// there is none.
pub fn enclosing_crate(dir: &Path) -> Option<CrateDeps> {
    let dirs = bounded_ancestors(&super::paths::resolve(dir));
    let (at, manifest, text) = dirs.iter().enumerate().find_map(|(i, d)| {
        let path = d.join("Cargo.toml");
        let text = std::fs::read_to_string(&path).ok()?;
        has_table(&text, "package").then_some((i, path, text))
    })?;
    let workspace = if has_table(&text, "workspace") {
        Some(text.clone())
    } else {
        dirs[at + 1..].iter().find_map(|d| {
            let text = std::fs::read_to_string(d.join("Cargo.toml")).ok()?;
            has_table(&text, "workspace").then_some(text)
        })
    };
    Some(CrateDeps {
        manifest,
        deps: resolve_deps(&text, workspace.as_deref()),
    })
}

/// The dependencies that provide their crate under its own name: `workspace = true` resolved
/// against the workspace's table (unresolved ones dropped), optional and renamed ones dropped.
fn resolve_deps(text: &str, workspace: Option<&str>) -> BTreeMap<String, Vec<String>> {
    let shared = workspace.map(|t| declared(t, true)).unwrap_or_default();
    let mut out = BTreeMap::new();
    for (name, mut d) in declared(text, false) {
        if d.workspace {
            let Some(w) = shared.get(&name) else {
                continue;
            };
            d.features.extend(w.features.iter().cloned());
            d.package = w.package.clone();
            d.optional |= w.optional;
        }
        if d.optional || d.package.as_deref().is_some_and(|p| normalize(p) != name) {
            continue;
        }
        out.insert(name, d.features);
    }
    out
}

fn header(line: &str) -> Option<String> {
    let line = line.trim();
    let inner = line.strip_prefix('[')?.split(']').next()?;
    (!line.starts_with("[[")).then(|| inner.trim().to_string())
}

fn has_table(text: &str, name: &str) -> bool {
    text.lines().filter_map(header).any(|h| h == name)
}

/// Which table a header opens: a dependencies table, or one dependency's own table
/// (`[dependencies.serde]`).
enum Table {
    Deps,
    One(String),
    Other,
}

fn classify(header: &str, workspace: bool) -> Table {
    let parts: Vec<&str> = split_dotted(header);
    let deps_at = |i: usize| parts.get(i).is_some_and(|p| *p == "dependencies");
    let base = if workspace {
        (parts.first() == Some(&"workspace") && deps_at(1)).then_some(2)
    } else if deps_at(0) {
        Some(1)
    } else {
        // `[target.'cfg(..)'.dependencies]` can't be evaluated here: not counted.
        None
    };
    match base {
        Some(n) if parts.len() == n => Table::Deps,
        Some(n) if parts.len() == n + 1 => Table::One(normalize(parts[n])),
        _ => Table::Other,
    }
}

/// `target.'cfg(unix)'.dependencies` as its parts, quotes respected.
fn split_dotted(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quote) = (0, None);
    for (i, c) in text.char_indices() {
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (q, Some(open)) if q == open => quote = None,
            ('.', None) => {
                parts.push(text[start..i].trim().trim_matches(['"', '\'']));
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(text[start..].trim().trim_matches(['"', '\'']));
    parts
}

/// `line` without its `#` comment (a `#` inside a string is kept).
fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    for (i, c) in line.char_indices() {
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (q, Some(open)) if q == open => quote = None,
            ('#', None) => return &line[..i],
            _ => {}
        }
    }
    line
}

/// The top-level `key = value` pairs of an inline table `{ ... }` (or a plain value: none).
fn inline_fields(value: &str) -> Vec<(String, String)> {
    let value = value.trim();
    let Some(inner) = value.strip_prefix('{').and_then(|v| v.strip_suffix('}')) else {
        return Vec::new();
    };
    let (mut fields, mut start, mut depth, mut quote) = (Vec::new(), 0, 0i32, None);
    let mut push = |part: &str| {
        if let Some((k, v)) = part.split_once('=') {
            fields.push((
                k.trim().trim_matches(['"', '\'']).to_string(),
                v.trim().to_string(),
            ));
        }
    };
    for (i, c) in inner.char_indices() {
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (q, Some(open)) if q == open => quote = None,
            ('[' | '{', None) => depth += 1,
            (']' | '}', None) => depth -= 1,
            (',', None) if depth == 0 => {
                push(&inner[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    push(&inner[start..]);
    fields
}

/// Applies one field of a dependency (`features`, `workspace`, `optional`, `package`).
fn apply(d: &mut Declared, key: &str, value: &str) {
    let value = value.trim();
    match key {
        "features" => d.features.extend(features_in(&format!("features={value}"))),
        "workspace" => d.workspace |= value == "true",
        "optional" => d.optional |= value == "true",
        "package" => d.package = Some(value.trim_matches(['"', '\'']).to_string()),
        _ => {}
    }
}

/// The quoted strings of a `features = [...]` in `value`.
fn features_in(value: &str) -> Vec<String> {
    let Some(at) = value.find("features") else {
        return Vec::new();
    };
    let rest = &value[at..];
    if rest.starts_with("features") && value[..at].ends_with("default-") {
        return features_in(&rest["features".len()..]);
    }
    let Some(open) = rest.find('[') else {
        return Vec::new();
    };
    let Some(close) = rest[open..].find(']') else {
        return Vec::new();
    };
    rest[open + 1..open + close]
        .split(',')
        .map(|f| f.trim().trim_matches(['"', '\'']).to_string())
        .filter(|f| !f.is_empty())
        .collect()
}

/// Whether brackets and braces outside strings are balanced (a value may span lines).
fn balanced(text: &str) -> bool {
    let (mut depth, mut quote) = (0i32, None);
    for c in text.chars() {
        match (c, quote) {
            ('"' | '\'', None) => quote = Some(c),
            (q, Some(open)) if q == open => quote = None,
            ('[' | '{', None) => depth += 1,
            (']' | '}', None) => depth -= 1,
            _ => {}
        }
    }
    depth <= 0
}

/// The dependencies a manifest declares (`workspace`: in `[workspace.dependencies]`).
fn declared(text: &str, workspace: bool) -> BTreeMap<String, Declared> {
    let mut out: BTreeMap<String, Declared> = BTreeMap::new();
    let mut table = Table::Other;
    let mut pending = String::new();
    for raw in text.lines() {
        let line = strip_comment(raw);
        if pending.is_empty() && line.trim().is_empty() {
            continue;
        }
        if pending.is_empty()
            && let Some(h) = header(line)
        {
            table = classify(&h, workspace);
            if let Table::One(name) = &table {
                out.entry(name.clone()).or_default();
            }
            continue;
        }
        pending.push_str(line);
        pending.push('\n');
        if !balanced(&pending) {
            continue;
        }
        let entry = std::mem::take(&mut pending);
        let Some((key, value)) = entry.split_once('=') else {
            continue;
        };
        let key = key.trim();
        match &table {
            Table::Deps => {
                // `serde = ...`, or dotted: `serde.workspace = true`, `serde.features = [..]`.
                let parts = split_dotted(key);
                let name = normalize(parts[0]);
                let d = out.entry(name).or_default();
                match parts.get(1).copied() {
                    None => {
                        for (k, v) in inline_fields(value) {
                            apply(d, &k, &v);
                        }
                    }
                    Some(field) => apply(d, field, value),
                }
            }
            Table::One(name) => {
                apply(out.entry(name.clone()).or_default(), key, value);
            }
            Table::Other => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_dependency_forms() {
        let text = r#"
[package]
name = "x"

[dependencies]
axum = "0.8.1"
"serde_json" = { version = "1.0" }
serde = { version = "1",
  features = [
    "derive",
  ] }
tokio.workspace = true
regex = { workspace = true, features = ["unicode"] }
# reqwest = "0.13"

[dependencies.serde-path-to-error]
version = "0.1"

[target.'cfg(unix)'.dependencies]
uuid = { version = "1", default-features = false }

[dev-dependencies]
reqwest = "0.13"
"#;
        let deps = declared(text, false);
        let names: Vec<&str> = deps.keys().map(String::as_str).collect();
        assert_eq!(
            names,
            [
                "axum",
                "regex",
                "serde",
                "serde_json",
                "serde_path_to_error",
                "tokio",
            ]
        );
        assert_eq!(deps["serde"].features, ["derive"]);
        assert!(deps["tokio"].workspace && deps["regex"].workspace);
        assert_eq!(deps["regex"].features, ["unicode"]);
        let ws = declared(
            "[workspace]\n[workspace.dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\n",
            true,
        );
        assert_eq!(ws["serde"].features, ["derive"]);
    }

    /// Everything that doesn't reliably provide the crate under its own name counts as
    /// missing: a warning too many, never one too few.
    #[test]
    fn doubtful_dependencies_count_as_missing() {
        let text = r##"
[package]
name = "x"

[dependencies]
serde = "1"# features = ["derive"]
serde_json.workspace = true
axum = { version = "0.8", optional = true }
regex = { package = "fancy-regex", version = "0.13" }
json = { package = "serde_path_to_error", version = "0.1" }
reqwest = { package = "reqwest", version = "0.13" }
uuid = { workspace = true }
bytes = "1" # a "comment" with # inside

[target.'cfg(windows)'.dependencies]
http = "1"
"##;
        let workspace =
            "[workspace]\n[workspace.dependencies]\nuuid = { version = \"1\", optional = true }\n";
        let deps = resolve_deps(text, Some(workspace));
        let names: Vec<&str> = deps.keys().map(String::as_str).collect();
        assert_eq!(names, ["bytes", "reqwest", "serde"]);
        assert!(
            deps["serde"].is_empty(),
            "the commented-out derive doesn't count"
        );
        assert_eq!(strip_comment(r#"a = "x#y" # z"#), r#"a = "x#y" "#);
    }

    #[test]
    fn the_search_stops_at_the_repository() {
        let root = tempfile::tempdir().unwrap();
        let outer = root.path();
        std::fs::write(
            outer.join("Cargo.toml"),
            "[package]\nname = \"outer\"\n[dependencies]\naxum = \"0.8\"\n",
        )
        .unwrap();
        let repo = outer.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src/api")).unwrap();
        assert!(enclosing_crate(&repo.join("src/api")).is_none());
        std::fs::write(
            repo.join("Cargo.toml"),
            "[package]\nname = \"inner\"\n[dependencies]\nserde_json = \"1\"\n",
        )
        .unwrap();
        let krate = enclosing_crate(&repo.join("src/api")).unwrap();
        assert!(krate.has("serde_json") && !krate.has("axum"));
    }
}
