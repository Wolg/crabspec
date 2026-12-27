//! Loading an OpenAPI document and the small helpers used to read it.
//!
//! The spec is kept as a `serde_json::Value`. Every schema is identified by its JSON pointer,
//! which gives stable identities for `$ref` targets and inline schemas alike.

use anyhow::{Context, Result, bail};
use serde_json::Value;

/// Parses one document (YAML or JSON) as written: no version check, no normalization.
pub fn parse(text: &str) -> Result<Value> {
    if text.trim_start().starts_with('{') {
        serde_json::from_str(text).context("parsing JSON")
    } else {
        serde_saphyr::from_str(text).context("parsing YAML")
    }
}

/// Parses a single OpenAPI document. `$ref`s to other files are left as written.
pub fn load(text: &str) -> Result<Value> {
    let mut value = parse(text)?;
    prepare(&mut value)?;
    Ok(value)
}

/// Checks the OpenAPI version of a parsed (and, for a multi-file spec, bundled) document and
/// normalizes it.
pub fn prepare(value: &mut Value) -> Result<()> {
    if crate::swagger2::is_swagger2(value) {
        crate::swagger2::convert(value);
    }
    let version = value
        .get("openapi")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut parts = version.split('.');
    let supported = parts.next() == Some("3") && matches!(parts.next(), Some("0" | "1" | "2"));
    if !supported {
        bail!(
            "unsupported OpenAPI version `{version}`: crabspec reads OpenAPI 3.0, 3.1 and 3.2, and Swagger 2.0"
        );
    }
    normalize(value);
    Ok(())
}

/// OpenAPI 3.2's reusable Media Type Objects: a `content` entry that is a
/// `$ref: '#/components/mediaTypes/...'` is replaced by what it points to, so everything
/// else reads media types as in 3.1.
pub(crate) fn inline_media_types(doc: &mut Value) {
    let Some(Value::Object(media_types)) = doc.pointer("/components/mediaTypes").cloned() else {
        return;
    };
    /// The name a `content` entry's `$ref` points to.
    fn target(value: &Value) -> Option<String> {
        let name = value
            .get("$ref")?
            .as_str()?
            .strip_prefix("#/components/mediaTypes/")?;
        Some(name.replace("~1", "/").replace("~0", "~"))
    }
    /// `active`: the media types being expanded, so one that refers to itself (through an
    /// encoding's headers) stops rather than recursing.
    /// `named`: the object's keys are names (responses, schemas...), not fields.
    fn walk(
        value: &mut Value,
        media_types: &serde_json::Map<String, Value>,
        active: &mut Vec<String>,
        named: bool,
    ) {
        match value {
            Value::Object(map) => {
                for (key, child) in map.iter_mut() {
                    if named {
                        walk(child, media_types, active, false);
                        continue;
                    }
                    match key.as_str() {
                        // Values, not structure.
                        "example" | "examples" | "const" | "enum" => {}
                        "content" if child.is_object() => {
                            for media in child
                                .as_object_mut()
                                .into_iter()
                                .flat_map(|m| m.values_mut())
                            {
                                let mut pushed = 0;
                                while let Some(name) = target(media) {
                                    if active.contains(&name) || pushed > 8 {
                                        break;
                                    }
                                    let Some(found) = media_types.get(&name) else {
                                        break;
                                    };
                                    *media = found.clone();
                                    active.push(name);
                                    pushed += 1;
                                }
                                walk(media, media_types, active, false);
                                active.truncate(active.len() - pushed);
                            }
                        }
                        _ => {
                            let names = matches!(
                                key.as_str(),
                                "paths"
                                    | "properties"
                                    | "patternProperties"
                                    | "$defs"
                                    | "definitions"
                                    | "schemas"
                                    | "responses"
                                    | "parameters"
                                    | "requestBodies"
                                    | "headers"
                                    | "encoding"
                                    | "mediaTypes"
                                    | "pathItems"
                                    | "callbacks"
                                    | "webhooks"
                                    | "links"
                                    | "securitySchemes"
                            );
                            walk(child, media_types, active, names)
                        }
                    }
                }
            }
            Value::Array(items) => items
                .iter_mut()
                .for_each(|v| walk(v, media_types, active, false)),
            _ => {}
        }
    }
    walk(doc, &media_types, &mut Vec::new(), false);
}

/// Rewrites equivalent spellings into the one the rest of crabspec reads.
///
/// `unevaluatedProperties` (JSON Schema 2020-12, used by OpenAPI 3.1 and by TypeSpec for
/// `Record<T>` and `...Record<T>`) means the same as `additionalProperties` for the object
/// schemas crabspec generates, so it is renamed when `additionalProperties` is absent.
///
/// Only Schema Objects are rewritten: a property or component that happens to be *named*
/// `unevaluatedProperties`, and example or default values, are left alone.
fn normalize(doc: &mut Value) {
    if let Some(Value::Object(schemas)) = doc.pointer_mut("/components/schemas") {
        schemas.values_mut().for_each(normalize_schema);
    }
    find_schemas(doc);
}

/// Walks the non-schema parts of the document (paths, parameters, media types, headers) and
/// normalizes every `schema` found there.
fn find_schemas(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, child) in map.iter_mut() {
                match key.as_str() {
                    "schema" => normalize_schema(child),
                    // Values, not structure: never rewrite them. Component schemas are
                    // handled by `normalize`.
                    "example" | "examples" | "default" | "schemas" => {}
                    _ => find_schemas(child),
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(find_schemas),
        _ => {}
    }
}

fn normalize_schema(schema: &mut Value) {
    let Value::Object(map) = schema else { return };
    if !map.contains_key("additionalProperties")
        && let Some(extra) = map.remove("unevaluatedProperties")
    {
        map.insert("additionalProperties".into(), extra);
    }
    for (key, child) in map.iter_mut() {
        match key.as_str() {
            "properties" | "patternProperties" | "$defs" | "definitions" | "dependentSchemas" => {
                if let Value::Object(named) = child {
                    named.values_mut().for_each(normalize_schema);
                }
            }
            "items"
            | "additionalProperties"
            | "not"
            | "if"
            | "then"
            | "else"
            | "contains"
            | "propertyNames"
            | "unevaluatedItems" => normalize_schema(child),
            "allOf" | "anyOf" | "oneOf" | "prefixItems" => {
                if let Value::Array(members) = child {
                    members.iter_mut().for_each(normalize_schema);
                }
            }
            _ => {}
        }
    }
}

/// Escapes one JSON pointer segment.
pub fn escape(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

/// `#/components/schemas/Pet` -> `/components/schemas/Pet`.
pub fn ref_pointer(reference: &str) -> Option<&str> {
    reference.strip_prefix('#')
}

/// Whether a `$ref` names a resource by URI scheme (`https://...`, `urn:...`) rather than a
/// path: crabspec never fetches those. A one-letter "scheme" is a Windows drive.
pub fn is_remote(reference: &str) -> bool {
    let Some((scheme, _)) = reference.split_once(':') else {
        return false;
    };
    scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// What stands for the directories of an absolute path in what crabspec shows and writes.
pub const ABSOLUTE: &str = "<absolute path>/";

/// Whether a `$ref`'s path is absolute (`/home/me/x.yaml`, `C:\\x.yaml`).
pub fn is_absolute_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with(['/', '\\'])
        || (bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic())
}

/// `reference` as diagnostics show it: an absolute path loses its directories
/// (`<absolute path>/missing.yaml#/X`), so they never reach `--report` or `AGENTS.md`.
pub fn redact_ref(reference: &str) -> String {
    let (path, fragment) = match reference.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (reference, None),
    };
    // A `file:` URI names a local path (`file:///home/me/x.yaml`, `file://host/x.yaml`,
    // `file:/x.yaml`): it is redacted like an absolute path, never shown whole.
    let file_uri = path
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"));
    if !file_uri && (is_remote(reference) || !is_absolute_path(path)) {
        return reference.to_string();
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
    match fragment {
        Some(fragment) => format!("{ABSOLUTE}{name}#{fragment}"),
        None => format!("{ABSOLUTE}{name}"),
    }
}

/// The last segment of a pointer, unescaped.
pub fn last_segment(pointer: &str) -> String {
    pointer
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .replace("~1", "/")
        .replace("~0", "~")
}

pub fn get_ref(schema: &Value) -> Option<&str> {
    schema.get("$ref").and_then(Value::as_str)
}

pub fn is_null_schema(schema: &Value) -> bool {
    schema.get("type").and_then(Value::as_str) == Some("null")
        || schema
            .get("enum")
            .and_then(Value::as_array)
            .is_some_and(|e| e.len() == 1 && e[0].is_null())
}

/// Separates "null" from a schema, covering every spelling seen in the wild:
/// OpenAPI 3.0 `nullable: true`, 3.1 `type: [T, "null"]`, and `anyOf`/`oneOf` with a
/// `{type: null}` member (including TypeSpec's nested `anyOf: [anyOf: [T, null], null]`).
///
/// Returns the non-null schema and whether null is allowed. Sibling keywords such as
/// `description` or `minimum` are kept on the returned schema.
/// Keywords that describe rather than constrain: when a hoisted member and the schema around
/// it both have one, the outer one is kept.
const ANNOTATIONS: &[&str] = &[
    "description",
    "title",
    "example",
    "examples",
    "default",
    "deprecated",
    "readOnly",
    "writeOnly",
    "xml",
    "externalDocs",
    "discriminator",
    "x-nullable",
];

pub fn strip_null(schema: &Value) -> (Value, bool) {
    let Some(obj) = schema.as_object() else {
        return (schema.clone(), false);
    };
    let mut nullable = obj
        .get("nullable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut out = obj.clone();
    out.remove("nullable");
    if let Some(Value::Array(types)) = obj.get("type") {
        let rest: Vec<Value> = types
            .iter()
            .filter(|t| t.as_str() != Some("null"))
            .cloned()
            .collect();
        if rest.len() != types.len() {
            nullable = true;
        }
        match rest.len() {
            1 => {
                out.insert("type".into(), rest[0].clone());
            }
            _ => {
                out.insert("type".into(), Value::Array(rest));
            }
        }
    }

    for key in ["anyOf", "oneOf"] {
        let Some(Value::Array(members)) = obj.get(key) else {
            continue;
        };
        let mut rest = Vec::new();
        let mut null_matches = 0;
        let outer_nullable = nullable;
        for member in members {
            if is_null_schema(member) {
                null_matches += 1;
                continue;
            }
            let (inner, inner_nullable) = strip_null(member);
            null_matches += usize::from(inner_nullable);
            rest.push(inner);
        }
        // `null` that two `oneOf` members accept matches both, so `oneOf` rejects it.
        nullable = outer_nullable || (null_matches > 0 && (key == "anyOf" || null_matches == 1));
        // An outer `type` that doesn't list `null` rejects it, whatever the union allows.
        if !outer_nullable
            && obj.get("type").is_some_and(|t| match t {
                Value::String(t) => t != "null",
                Value::Array(ts) => !ts.iter().any(|t| t == "null"),
                _ => false,
            })
        {
            nullable = false;
        }
        // A union of one inline member beside keywords of its own (`items`,
        // `additionalProperties`) is that member and those keywords: hoisted too, so both
        // apply. (One with nothing beside it stays as it is.)
        let lone = members.len() == 1
            && rest.len() == 1
            && ["items", "additionalProperties"]
                .iter()
                .any(|k| obj.contains_key(*k));
        if rest.len() == members.len() && null_matches == 0 && !lone {
            continue;
        }
        out.remove(key);
        // The lone member and the schema around it both apply: read as `allOf`, which
        // merges every rule (bounds, `not`, conditions), rather than hoisted.
        if lone && null_matches == 0 {
            let mut member = rest.pop().expect("one member");
            // Their element schemas combine where the element rules are read.
            for key in ["items", "additionalProperties"] {
                if let (Some(outer), Some(inner)) = (
                    out.get(key).cloned(),
                    member.as_object_mut().and_then(|m| m.remove(key)),
                ) {
                    let both = match (&outer, &inner) {
                        (Value::Bool(false), _) | (_, Value::Bool(false)) => Value::Bool(false),
                        (Value::Bool(true), _) => inner,
                        (_, Value::Bool(true)) => outer,
                        _ if outer == inner => outer,
                        _ => serde_json::json!({ "allOf": [outer, inner] }),
                    };
                    out.insert(key.into(), both);
                }
            }
            match out.get_mut("allOf") {
                Some(Value::Array(all)) => all.push(member),
                _ => {
                    out.insert("allOf".into(), Value::Array(vec![member]));
                }
            }
            continue;
        }
        if rest.len() == 1 {
            // Hoist the single remaining member, keeping the outer schema's annotations.
            if let Value::Object(inner) = rest.pop().unwrap() {
                let mut collided = false;
                let mut kept = serde_json::Map::new();
                // Two different `contains`: the member's `minContains`/`maxContains` count
                // its own, so they stay with it rather than meet the outer one.
                // (The same `contains` counted differently is two rules too.)
                let counts = |m: &serde_json::Map<String, Value>| {
                    (
                        m.get("contains").cloned(),
                        m.get("minContains").cloned(),
                        m.get("maxContains").cloned(),
                    )
                };
                let contains_apart = inner.contains_key("contains")
                    && out.contains_key("contains")
                    && counts(&inner) != counts(&out);
                for (k, v) in inner {
                    if contains_apart
                        && matches!(k.as_str(), "contains" | "minContains" | "maxContains")
                    {
                        collided = true;
                        kept.insert(k, v);
                        continue;
                    }
                    // A member's `not` and `propertyNames` aren't hoisted: merged into the
                    // outer schema they could meet its own or its `format`, so they aren't
                    // checked, and `diagnostics::scan` reports them.
                    // (Nor its `if`/`then`/`else`: they belong together, and the outer
                    // schema may have a branch of its own.)
                    if matches!(k.as_str(), "not" | "propertyNames" | "if" | "then" | "else") {
                        continue;
                    }
                    // `items` or `additionalProperties` on both: both apply. `true` adds
                    // nothing, `false` allows nothing.
                    if matches!(k.as_str(), "items" | "additionalProperties")
                        && let Some(outer) = out.get(&k).cloned()
                    {
                        let both = match (&outer, &v) {
                            (Value::Bool(false), _) | (_, Value::Bool(false)) => Value::Bool(false),
                            (Value::Bool(true), _) => v.clone(),
                            (_, Value::Bool(true)) => outer,
                            _ if outer == v => outer,
                            _ => serde_json::json!({ "allOf": [outer, v.clone()] }),
                        };
                        out.insert(k.clone(), both);
                        // Kept with the member too: its `contains` is read against them.
                        kept.insert(k, v);
                        continue;
                    }
                    // A keyword both define (`minLength` here and there): both apply, the
                    // member's through `allOf` (below). Annotations keep the outer schema's.
                    match out.get(&k) {
                        Some(existing) if *existing != v && !ANNOTATIONS.contains(&k.as_str()) => {
                            collided = true;
                        }
                        Some(_) => {}
                        None => {
                            out.insert(k.clone(), v.clone());
                        }
                    }
                    kept.insert(k, v);
                }
                // The whole member, so a rule that depends on others beside it (`contains`
                // with its `minContains`, `items`) keeps them.
                if collided {
                    for key in ANNOTATIONS {
                        kept.remove(*key);
                    }
                    match out.get_mut("allOf") {
                        Some(Value::Array(all)) => all.push(Value::Object(kept)),
                        _ => {
                            out.insert("allOf".into(), Value::Array(vec![Value::Object(kept)]));
                        }
                    }
                }
            }
        } else {
            out.insert(key.into(), Value::Array(rest));
        }
    }
    if nullable && obj.contains_key("not") {
        // The schema's own `not` applies to `null` too, and `null` matches one made of
        // string, number and array keywords: crabspec doesn't check that, and
        // `diagnostics::scan` reports it.
        out.remove("not");
    }
    (Value::Object(out), nullable)
}

/// `allOf: [{$ref}]` with nothing else is a 3.0-era way to attach siblings to a `$ref`.
pub fn single_ref_wrapper(schema: &Value) -> Option<&str> {
    let all_of = schema.get("allOf")?.as_array()?;
    if all_of.len() != 1 || schema.get("properties").is_some() {
        return None;
    }
    // `items` beside it, or beside its `$ref`, may refine the elements: read as an `allOf`
    // then (`Lowerer::scalar_all_of`), not as the `$ref` alone.
    if schema.get("items").is_some() || all_of[0].get("items").is_some() {
        return None;
    }
    get_ref(&all_of[0])
}

pub fn str_field<'a>(schema: &'a Value, key: &str) -> Option<&'a str> {
    schema.get(key).and_then(Value::as_str)
}

pub fn bool_field(schema: &Value, key: &str) -> bool {
    schema.get(key).and_then(Value::as_bool).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uris_and_absolute_paths_are_redacted() {
        for (reference, shown) in [
            (
                "file:///Users/alice/private/schema.yaml#/X",
                "<absolute path>/schema.yaml#/X",
            ),
            ("FILE://host/share/x.yaml", "<absolute path>/x.yaml"),
            ("file:/srv/x.yaml#/a", "<absolute path>/x.yaml#/a"),
            ("/home/me/x.yaml#/a", "<absolute path>/x.yaml#/a"),
            ("C:\\specs\\x.yaml", "<absolute path>/x.yaml"),
            (
                "https://example.com/x.yaml#/a",
                "https://example.com/x.yaml#/a",
            ),
            ("shared/x.yaml#/a", "shared/x.yaml#/a"),
        ] {
            assert_eq!(redact_ref(reference), shown, "{reference}");
        }
    }
    use serde_json::json;

    #[test]
    fn normalize_only_touches_schema_objects() {
        let mut doc = json!({
            "openapi": "3.1.0",
            "components": {"schemas": {
                "unevaluatedProperties": {"type": "string"},
                "Bag": {
                    "type": "object",
                    "required": ["unevaluatedProperties"],
                    "properties": {
                        "unevaluatedProperties": {"type": "string"},
                        "map": {"type": "object", "unevaluatedProperties": {"type": "integer"}}
                    },
                    "example": {"unevaluatedProperties": 1}
                }
            }},
            "paths": {"/x": {"get": {"parameters": [{"name": "q", "in": "query",
                "schema": {"type": "object", "unevaluatedProperties": {"type": "string"}}}]}}}
        });
        normalize(&mut doc);
        let bag = &doc["components"]["schemas"]["Bag"];
        assert!(
            doc["components"]["schemas"]
                .get("unevaluatedProperties")
                .is_some(),
            "component names stay"
        );
        assert!(
            bag["properties"].get("unevaluatedProperties").is_some(),
            "property names stay"
        );
        assert_eq!(
            bag["example"],
            json!({"unevaluatedProperties": 1}),
            "examples stay"
        );
        assert_eq!(
            bag["properties"]["map"]["additionalProperties"],
            json!({"type": "integer"})
        );
        let q = &doc["paths"]["/x"]["get"]["parameters"][0]["schema"];
        assert_eq!(q["additionalProperties"], json!({"type": "string"}));
    }

    #[test]
    fn strip_null_variants() {
        let (s, n) = strip_null(&json!({"type": "string", "nullable": true}));
        assert!(n);
        assert_eq!(s, json!({"type": "string"}));

        let (s, n) = strip_null(&json!({"type": ["integer", "null"], "format": "int32"}));
        assert!(n);
        assert_eq!(s, json!({"type": "integer", "format": "int32"}));

        let (s, n) = strip_null(&json!({
            "anyOf": [{"anyOf": [{"type": "string"}, {"type": "null"}]}, {"type": "null"}],
            "description": "d"
        }));
        assert!(n);
        assert_eq!(s, json!({"type": "string", "description": "d"}));

        let (s, n) = strip_null(&json!({"anyOf": [{"$ref": "#/x"}, {"type": "null"}]}));
        assert!(n);
        assert_eq!(s, json!({"$ref": "#/x"}));

        let (_, n) = strip_null(&json!({"anyOf": [{"type": "string"}, {"type": "integer"}]}));
        assert!(!n);
    }
}
