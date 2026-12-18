//! What the enclosing crate's `Cargo.toml` already depends on, so module mode names only the
//! dependencies that are missing. A small reader for the parts of TOML that `[dependencies]`
//! use, not a TOML parser: anything it can't read counts as absent (a warning too many, never
//! one too few).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A dependency as declared: its features, and whether it defers to the workspace.
#[derive(Debug, Default, Clone)]
struct Declared {
    features: Vec<String>,
    workspace: bool,
}

/// The crate's dependencies (normal and target-specific, not dev or build), with features.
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

/// The nearest `Cargo.toml` with a `[package]` above `dir` (and the workspace root's
/// `[workspace.dependencies]` for `workspace = true` entries). `None` if there is none.
pub fn enclosing_crate(dir: &Path) -> Option<CrateDeps> {
    let dir = super::paths::resolve(dir);
    let (manifest, text) = dir.ancestors().find_map(|d| {
        let path = d.join("Cargo.toml");
        let text = std::fs::read_to_string(&path).ok()?;
        has_table(&text, "package").then_some((path, text))
    })?;
    let own = declared(&text, false);
    let workspace = if own.values().any(|d| d.workspace) {
        let root = if has_table(&text, "workspace") {
            Some(text.clone())
        } else {
            manifest.parent()?.ancestors().skip(1).find_map(|d| {
                let text = std::fs::read_to_string(d.join("Cargo.toml")).ok()?;
                has_table(&text, "workspace").then_some(text)
            })
        };
        root.map(|t| declared(&t, true)).unwrap_or_default()
    } else {
        BTreeMap::new()
    };
    let deps = own
        .into_iter()
        .map(|(name, d)| {
            let mut features = d.features;
            if d.workspace
                && let Some(w) = workspace.get(&name)
            {
                features.extend(w.features.iter().cloned());
            }
            (name, features)
        })
        .collect();
    Some(CrateDeps { manifest, deps })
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
    } else if parts.first() == Some(&"target") && deps_at(2) {
        Some(3)
    } else {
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
        let line = raw.split(" #").next().unwrap_or(raw);
        if pending.is_empty() && line.trim_start().starts_with('#') {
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
                        d.features.extend(features_in(value));
                        d.workspace |= value.contains("workspace") && value.contains("true");
                    }
                    Some("features") => {
                        d.features.extend(features_in(&format!("features={value}")))
                    }
                    Some("workspace") => d.workspace |= value.trim() == "true",
                    Some(_) => {}
                }
            }
            Table::One(name) => {
                let d = out.entry(name.clone()).or_default();
                match key {
                    "features" => d.features.extend(features_in(&format!("features={value}"))),
                    "workspace" => d.workspace |= value.trim() == "true",
                    _ => {}
                }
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
                "uuid"
            ]
        );
        assert_eq!(deps["serde"].features, ["derive"]);
        assert!(deps["tokio"].workspace && deps["regex"].workspace);
        assert_eq!(deps["regex"].features, ["unicode"]);
        assert!(deps["uuid"].features.is_empty());
        let ws = declared(
            "[workspace]\n[workspace.dependencies]\nserde = { version = \"1\", features = [\"derive\"] }\n",
            true,
        );
        assert_eq!(ws["serde"].features, ["derive"]);
    }
}
