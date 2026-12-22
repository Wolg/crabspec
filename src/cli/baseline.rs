//! `--baseline FILE`: diagnostics a team has accepted, recorded with `--report FILE`, so
//! `--strict` fails only on new or worsened ones.
//!
//! A diagnostic matches an entry only if its code, impact, file, pointer and message are all
//! the same, each entry matching once: the same problem on another endpoint, in another file,
//! or with a worse impact is new. Pointerless diagnostics match by message too, never by code
//! alone.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use super::output::{Res, invalid};

type Key = (String, String, Option<String>, Option<String>, String);

pub struct Baseline {
    entries: BTreeMap<Key, usize>,
}

/// How the current diagnostics compare with a baseline.
pub struct Comparison {
    /// For each diagnostic, in order: whether the baseline accepts it.
    pub accepted: Vec<bool>,
    /// Entries no diagnostic matched any more: fixed, or changed.
    pub resolved: usize,
}

fn key(value: &Value) -> Option<Key> {
    let text = |name: &str| value.get(name).and_then(Value::as_str).map(str::to_string);
    Some((
        text("code")?,
        text("impact")?,
        text("file"),
        text("pointer"),
        text("message")?,
    ))
}

impl Baseline {
    pub fn read(path: &Path) -> Res<Baseline> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| invalid(format!("reading baseline {}: {e}", path.display())))?;
        let shape = || {
            invalid(format!(
                "{} is not a baseline: expected the JSON array `--report` writes",
                path.display()
            ))
        };
        let value: Value = serde_json::from_str(&text).map_err(|_| shape())?;
        let mut entries = BTreeMap::new();
        for entry in value.as_array().ok_or_else(shape)? {
            *entries.entry(key(entry).ok_or_else(shape)?).or_insert(0) += 1;
        }
        Ok(Baseline { entries })
    }

    /// `diagnostics` in the `--report` shape.
    pub fn compare(&self, diagnostics: &[Value]) -> Comparison {
        let mut left = self.entries.clone();
        let accepted = diagnostics
            .iter()
            .map(|d| {
                key(d)
                    .and_then(|k| left.get_mut(&k))
                    .filter(|n| **n > 0)
                    .map(|n| *n -= 1)
                    .is_some()
            })
            .collect();
        Comparison {
            accepted,
            resolved: left.values().sum(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn baseline(entries: Value) -> Baseline {
        let mut map = BTreeMap::new();
        for e in entries.as_array().unwrap() {
            *map.entry(key(e).unwrap()).or_insert(0) += 1;
        }
        Baseline { entries: map }
    }

    #[test]
    fn matches_whole_entries_once_each() {
        let a = json!({"code": "union-untagged", "impact": "ignored-constraint", "pointer": "/a", "message": "m"});
        let b = json!({"code": "pattern-unsupported", "impact": "ignored-constraint", "pointer": null, "message": "p1"});
        let base = baseline(json!([a, b]));
        let moved = json!({"code": "union-untagged", "impact": "ignored-constraint", "pointer": "/b", "message": "m"});
        let worse = json!({"code": "union-untagged", "impact": "lost-type", "pointer": "/a", "message": "m"});
        let other_file = json!({"code": "union-untagged", "impact": "ignored-constraint", "pointer": "/a", "message": "m", "file": "x.yaml"});
        let other_pattern = json!({"code": "pattern-unsupported", "impact": "ignored-constraint", "pointer": null, "message": "p2"});
        let result = base.compare(&[
            a.clone(),
            a.clone(),
            moved,
            worse,
            other_file,
            other_pattern,
        ]);
        assert_eq!(result.accepted, [true, false, false, false, false, false]);
        assert_eq!(result.resolved, 1);
    }
}
