//! [OpenAPI Overlay 1.0](https://spec.openapis.org/overlay/v1.0.0.html): patches for a spec
//! you can't edit (a vendor's, or one generated from code, such as Scramble's from a Laravel
//! app), kept in their own file and applied before generation.
//!
//! Each action selects nodes with a JSONPath (RFC 9535) `target`, then removes them
//! (`remove: true`) or merges `update` into them: into an object, recursively (objects merge,
//! anything else replaces); into an array, appended as one more item.

use crate::diagnostics::{Diagnostic, Impact};
use anyhow::{Context, Result, bail};
use serde_json::Value;

/// Applies the overlay in `text` (YAML or JSON) to `doc`, its actions in order, each
/// selecting from the document the actions before it left. `name` is how messages name the
/// overlay file. Returns warnings for actions whose target matched nothing.
pub fn apply(doc: &mut Value, text: &str, name: &str) -> Result<Vec<Diagnostic>> {
    let overlay = crate::spec::parse(text).with_context(|| format!("in overlay {name}"))?;
    let version = overlay
        .get("overlay")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !version.starts_with("1.") {
        bail!("{name}: not an OpenAPI Overlay 1.x document (`overlay: 1.0.0` is missing)");
    }
    let Some(actions) = overlay.get("actions").and_then(Value::as_array) else {
        bail!("{name}: `actions` must be an array");
    };
    let mut warnings = Vec::new();
    for (i, action) in actions.iter().enumerate() {
        let at = format!("{name}#/actions/{i}");
        let Some(target) = action.get("target").and_then(Value::as_str) else {
            bail!("{at}: `target` must be a JSONPath string");
        };
        let path = serde_json_path::JsonPath::parse(target)
            .map_err(|e| anyhow::anyhow!("{at}/target: `{target}` is not a JSONPath: {e}"))?;
        let mut pointers: Vec<String> = Vec::new();
        for pointer in path
            .query_located(doc)
            .locations()
            .map(|p| p.to_json_pointer())
        {
            if !pointers.contains(&pointer) {
                pointers.push(pointer);
            }
        }
        if pointers.is_empty() {
            let mut d = Diagnostic::new(
                "overlay-target-unmatched",
                Impact::Other,
                format!(
                    "{at}: target `{target}` matches nothing in the spec, so the action changes nothing"
                ),
            );
            d.file = Some(name.to_string());
            d.pointer = Some(format!("/actions/{i}/target"));
            warnings.push(d);
            continue;
        }
        // Overlay 1.0 targets objects and arrays only.
        for pointer in &pointers {
            if !matches!(
                doc.pointer(pointer),
                Some(Value::Object(_) | Value::Array(_))
            ) {
                bail!(
                    "{at}/target: `{pointer}` is not an object or an array; target the object holding it"
                );
            }
        }
        // Deepest first, and later array items before earlier ones, so each pointer still
        // names its node when its turn comes.
        pointers.sort_by(|a, b| compare_for_removal(a, b));
        if action
            .get("remove")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            for pointer in &pointers {
                remove(doc, pointer).with_context(|| format!("{at}: removing `{pointer}`"))?;
            }
            continue;
        }
        let Some(update) = action.get("update") else {
            bail!("{at}: an action needs `update` or `remove: true`");
        };
        for pointer in &pointers {
            let Some(node) = doc.pointer_mut(pointer) else {
                bail!(
                    "{at}/target: `{pointer}` was replaced by an update to a node holding it; target them in separate actions"
                );
            };
            match node {
                Value::Object(_) => {
                    let Value::Object(_) = update else {
                        bail!(
                            "{at}/update: `{pointer}` is an object, so the update must be one too"
                        );
                    };
                    merge(node, update);
                }
                Value::Array(items) => items.push(update.clone()),
                _ => unreachable!("checked above"),
            }
        }
    }
    Ok(warnings)
}

/// Overlay's merge: keys of `update` are added to `target`; an object under both merges,
/// anything else replaces what was there.
fn merge(target: &mut Value, update: &Value) {
    match (target, update) {
        (Value::Object(target), Value::Object(update)) => {
            for (key, value) in update {
                match target.get_mut(key) {
                    Some(existing @ Value::Object(_)) if value.is_object() => {
                        merge(existing, value)
                    }
                    _ => {
                        target.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (target, update) => *target = update.clone(),
    }
}

/// The segments of a JSON pointer, unescaped.
fn segments(pointer: &str) -> Vec<String> {
    pointer
        .split('/')
        .skip(1)
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect()
}

/// Deeper pointers first; among siblings, larger array indexes first. A total order: same
/// depth groups by parent, then by the last segment (numbers by value, descending).
fn compare_for_removal(a: &str, b: &str) -> std::cmp::Ordering {
    let (sa, sb) = (segments(a), segments(b));
    sb.len().cmp(&sa.len()).then_with(|| {
        let (pa, la) = sa.split_at(sa.len().saturating_sub(1));
        let (pb, lb) = sb.split_at(sb.len().saturating_sub(1));
        let number = |l: &[String]| l.first().and_then(|l| l.parse::<usize>().ok());
        // Numbers (array indexes) before names, each group in a fixed order.
        pa.cmp(pb).then_with(|| match (number(la), number(lb)) {
            (Some(x), Some(y)) => y.cmp(&x),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => lb.cmp(la),
        })
    })
}

fn remove(doc: &mut Value, pointer: &str) -> Result<()> {
    let mut parts = segments(pointer);
    let Some(last) = parts.pop() else {
        bail!("the whole document can't be removed");
    };
    let parent_pointer: String = parts
        .iter()
        .map(|s| format!("/{}", s.replace('~', "~0").replace('/', "~1")))
        .collect();
    match doc.pointer_mut(&parent_pointer) {
        Some(Value::Object(map)) => {
            map.remove(&last);
        }
        Some(Value::Array(items)) => {
            if let Ok(i) = last.parse::<usize>()
                && i < items.len()
            {
                items.remove(i);
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    fn apply(doc: serde_json::Value, overlay: &str) -> (serde_json::Value, Vec<String>) {
        let mut doc = doc;
        let warnings = super::apply(&mut doc, overlay, "o.yaml").unwrap();
        (doc, warnings.into_iter().map(|d| d.message).collect())
    }

    #[test]
    fn updates_merge_append_and_remove() {
        let doc = json!({
            "paths": {"/a": {"get": {"parameters": [{"name": "x", "in": "query"}], "responses": {"200": {"description": "ok", "content": {}}}}}},
            "info": {"title": "t", "x-tags": ["a"]}
        });
        let overlay = r#"
overlay: 1.0.0
info: {title: fix, version: 1}
actions:
  - target: "$.paths['/a'].get.parameters"
    update: {name: limit, in: query, schema: {type: integer}}
  - target: "$.paths['/a'].get.responses"
    update: {"201": {description: created}}
  - target: "$.paths['/a'].get.responses['200']"
    remove: true
  - target: "$.info"
    update: {title: patched, x-tags: [b]}
  - target: "$.paths['/missing']"
    update: {x: 1}
"#;
        let (doc, warnings) = apply(doc, overlay);
        assert_eq!(doc["paths"]["/a"]["get"]["parameters"][1]["name"], "limit");
        assert_eq!(
            doc["paths"]["/a"]["get"]["responses"],
            json!({"201": {"description": "created"}})
        );
        assert_eq!(doc["info"], json!({"title": "patched", "x-tags": ["b"]}));
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("o.yaml#/actions/4"), "{warnings:?}");
    }

    #[test]
    fn removes_array_items_from_the_end_and_filters_select() {
        let doc = json!({"tags": [{"name": "a"}, {"name": "b"}, {"name": "c"}]});
        let overlay =
            "overlay: 1.0.0\nactions:\n  - target: \"$.tags[?@.name != 'b']\"\n    remove: true\n";
        let (doc, _) = apply(doc, overlay);
        assert_eq!(doc, json!({"tags": [{"name": "b"}]}));
    }

    #[test]
    fn duplicate_and_nested_matches_apply_once() {
        let doc = json!({"tags": [{"name": "a"}, {"name": "b"}, {"name": "c"}]});
        let (out, _) = apply(
            doc.clone(),
            "overlay: 1.0.0\nactions:\n  - target: '$.tags[0,1,0]'\n    remove: true\n",
        );
        assert_eq!(out, json!({"tags": [{"name": "c"}]}));
        let (out, _) = apply(
            doc,
            "overlay: 1.0.0\nactions:\n  - target: '$..[?@.name]'\n    update: {x: 1}\n",
        );
        assert_eq!(out["tags"][2], json!({"name": "c", "x": 1}));
        let mut doc = json!({"a": 1});
        assert!(
            super::apply(
                &mut doc,
                "overlay: 1.0.0\nactions:\n  - target: '$.a'\n    remove: true\n",
                "o"
            )
            .is_err()
        );
    }

    #[test]
    fn mixed_numeric_and_named_keys_sort() {
        let keys: serde_json::Map<String, serde_json::Value> = (1..=50)
            .flat_map(|i| [(i.to_string(), json!({})), (format!("{i}x"), json!({}))])
            .collect();
        let (out, _) = apply(
            json!({"m": keys}),
            "overlay: 1.0.0\nactions:\n  - target: '$.m.*'\n    remove: true\n",
        );
        assert_eq!(out, json!({"m": {}}));
    }

    #[test]
    fn bad_overlays_are_errors() {
        let mut doc = json!({"a": 1});
        assert!(super::apply(&mut doc, "actions: []", "o").is_err());
        assert!(
            super::apply(
                &mut doc,
                "overlay: 1.0.0\nactions:\n  - target: '$['\n    update: {}\n",
                "o"
            )
            .is_err()
        );
        assert!(
            super::apply(
                &mut doc,
                "overlay: 1.0.0\nactions:\n  - target: '$.a'\n    update: {b: 1}\n",
                "o"
            )
            .is_err()
        );
    }
}
