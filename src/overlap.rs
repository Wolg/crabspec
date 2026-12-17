//! Heuristics for two contract losses crabspec reports but doesn't enforce: `allOf` members
//! that define the same property (the last definition wins), and `oneOf` variants that can
//! match the same value (the first that parses wins). Both err on the side of silence: a
//! warning means the loss is likely, not that every case is caught.

use serde_json::Value;

use crate::spec::{get_ref, ref_pointer, single_ref_wrapper, str_field, strip_null};

/// Keys that don't change which values a schema accepts.
fn is_annotation(key: &str) -> bool {
    matches!(
        key,
        "description"
            | "title"
            | "example"
            | "examples"
            | "default"
            | "deprecated"
            | "readOnly"
            | "writeOnly"
            | "externalDocs"
            | "xml"
            | "$comment"
            | "discriminator"
    ) || key.starts_with("x-")
}

/// A schema's validation keywords, without annotations.
fn validation(s: &Value) -> serde_json::Map<String, Value> {
    s.as_object()
        .map(|o| {
            o.iter()
                .filter(|(k, _)| !is_annotation(k))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// Follows `$ref`s (and `allOf: [{$ref}]` wrappers) to the schema they name, at most a few
/// levels; `None` for a `$ref` crabspec can't follow.
fn deref<'a>(doc: &'a Value, mut s: &'a Value) -> Option<&'a Value> {
    for _ in 0..8 {
        match get_ref(s).or_else(|| single_ref_wrapper(s)) {
            Some(r) => s = doc.pointer(ref_pointer(r)?)?,
            None => return Some(s),
        }
    }
    None
}

/// Whether replacing the property schema `earlier` with `later` (as `allOf` merging does)
/// drops a constraint of `earlier`: some validation keyword of `earlier` isn't repeated in
/// `later`, and isn't implied by `later` either (an `enum`/`const` whose values all satisfy
/// `earlier`, as TypeSpec writes when a subtype narrows `kind: string` to `kind: "cat"`).
pub fn allof_drops(doc: &Value, earlier: &Value, later: &Value) -> bool {
    if earlier == later {
        return false;
    }
    let (old, new) = (validation(earlier), validation(later));
    if old.is_empty() || old.iter().all(|(k, v)| new.get(k) == Some(v)) {
        return false;
    }
    // A narrowing to fixed values: each must pass the earlier schema.
    let values: Option<Vec<&Value>> = match (new.get("enum"), new.get("const")) {
        (_, Some(c)) => Some(vec![c]),
        (Some(Value::Array(values)), None) => Some(values.iter().collect()),
        _ => None,
    };
    if let Some(values) = values
        && let Some(old) = deref(doc, earlier)
    {
        return !values.iter().all(|v| accepts(doc, old, v, 0) == Some(true));
    }
    true
}

/// Whether `schema` accepts `value`, for the keywords that bound fixed values; `None` when it
/// uses others.
fn accepts(doc: &Value, schema: &Value, value: &Value, depth: usize) -> Option<bool> {
    if depth > 8 {
        return None;
    }
    let schema = deref(doc, schema)?;
    let (schema, nullable) = strip_null(schema);
    if value.is_null() && nullable {
        return Some(true);
    }
    let mut ok = true;
    for (key, expected) in validation(&schema) {
        ok &= match key.as_str() {
            "type" => {
                let types: Vec<&str> = match &expected {
                    Value::String(t) => vec![t.as_str()],
                    Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect(),
                    _ => return None,
                };
                types.iter().any(|t| json_type_matches(t, value))
            }
            "enum" => expected.as_array()?.contains(value),
            "const" => &expected == value,
            "format" => true,
            "minLength" | "maxLength" => {
                let len = value.as_str().map(|s| s.chars().count() as u64);
                match (len, expected.as_u64()) {
                    (None, _) => true,
                    (Some(len), Some(n)) if key == "minLength" => len >= n,
                    (Some(len), Some(n)) => len <= n,
                    _ => return None,
                }
            }
            "minimum" | "maximum" => match (value.as_f64(), expected.as_f64()) {
                (None, _) => true,
                (Some(x), Some(n)) if key == "minimum" => x >= n,
                (Some(x), Some(n)) => x <= n,
                _ => return None,
            },
            "allOf" => {
                for member in expected.as_array()? {
                    if !accepts(doc, member, value, depth + 1)? {
                        return Some(false);
                    }
                }
                true
            }
            _ => return None,
        };
    }
    Some(ok)
}

fn json_type_matches(t: &str, v: &Value) -> bool {
    match t {
        "string" => v.is_string(),
        "integer" => v.as_i64().is_some() || v.as_u64().is_some(),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "null" => v.is_null(),
        _ => false,
    }
}

// ------------------------------------------------------------------------------- oneOf

/// The JSON types a schema accepts, as bits; `ANY` when it can't be told.
const STRING: u8 = 1;
const INTEGER: u8 = 2;
/// Non-integral numbers; `type: number` is `NUMBER | INTEGER`.
const NUMBER: u8 = 4;
const BOOLEAN: u8 = 8;
const ARRAY: u8 = 16;
const OBJECT: u8 = 32;
const ANY: u8 = 63;

fn kinds(doc: &Value, s: &Value, depth: usize) -> u8 {
    let Some(s) = deref(doc, s).filter(|_| depth < 8) else {
        return ANY;
    };
    let s = strip_null(s).0;
    let of_type = |t: &str| match t {
        "string" => STRING,
        "integer" => INTEGER,
        "number" => NUMBER | INTEGER,
        "boolean" => BOOLEAN,
        "array" => ARRAY,
        "object" => OBJECT,
        _ => 0,
    };
    let of_value = |v: &Value| match v {
        Value::String(_) => STRING,
        Value::Number(n) if n.is_f64() => NUMBER,
        Value::Number(_) => INTEGER,
        Value::Bool(_) => BOOLEAN,
        Value::Array(_) => ARRAY,
        Value::Object(_) => OBJECT,
        Value::Null => 0,
    };
    if let Some(c) = s.get("const") {
        return of_value(c);
    }
    if let Some(Value::Array(values)) = s.get("enum") {
        return values.iter().fold(0, |k, v| k | of_value(v));
    }
    match s.get("type") {
        Some(Value::String(t)) => return of_type(t),
        Some(Value::Array(ts)) => {
            return ts
                .iter()
                .filter_map(Value::as_str)
                .fold(0, |k, t| k | of_type(t));
        }
        _ => {}
    }
    if s.get("properties").is_some() || s.get("additionalProperties").is_some() {
        return OBJECT;
    }
    if s.get("items").is_some() {
        return ARRAY;
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(Value::Array(members)) = s.get(key) {
            return members.iter().fold(0, |k, m| k | kinds(doc, m, depth + 1));
        }
    }
    if let Some(Value::Array(members)) = s.get("allOf") {
        return members
            .iter()
            .fold(ANY, |k, m| k & kinds(doc, m, depth + 1));
    }
    ANY
}

/// An object schema's properties and required keys, `allOf` members included.
#[derive(Default)]
struct Shape {
    properties: serde_json::Map<String, Value>,
    required: Vec<String>,
    /// Neither properties nor `allOf`: a map or a free-form object.
    free_form: bool,
}

fn shape(doc: &Value, s: &Value, out: &mut Shape, depth: usize) {
    let Some(s) = deref(doc, s).filter(|_| depth < 8) else {
        return;
    };
    let s = strip_null(s).0;
    if let Some(Value::Array(members)) = s.get("allOf") {
        for member in members {
            shape(doc, member, out, depth + 1);
        }
    }
    if let Some(Value::Object(props)) = s.get("properties") {
        for (k, v) in props {
            out.properties.insert(k.clone(), v.clone());
        }
    }
    if let Some(Value::Array(req)) = s.get("required") {
        out.required
            .extend(req.iter().filter_map(Value::as_str).map(str::to_string));
    }
}

fn object_shape(doc: &Value, s: &Value) -> Shape {
    let mut out = Shape::default();
    shape(doc, s, &mut out, 0);
    out.free_form = out.properties.is_empty();
    out
}

/// The fixed values a property schema allows (`const`, `enum`), if it lists them.
fn fixed_values(doc: &Value, s: &Value) -> Option<Vec<Value>> {
    let s = strip_null(deref(doc, s)?).0;
    match (s.get("const"), s.get("enum")) {
        (Some(c), _) => Some(vec![c.clone()]),
        (None, Some(Value::Array(values))) => Some(values.clone()),
        _ => None,
    }
}

/// Whether some required property tells the two object variants apart: one requires a key
/// the other doesn't declare, or both declare it with disjoint fixed values (a tag).
fn distinguished(doc: &Value, a: &Shape, b: &Shape) -> bool {
    let one_way = |x: &Shape, y: &Shape| {
        x.required.iter().any(|key| match y.properties.get(key) {
            None => true,
            Some(theirs) => {
                let ours = x.properties.get(key).and_then(|s| fixed_values(doc, s));
                let theirs = fixed_values(doc, theirs);
                matches!((ours, theirs), (Some(o), Some(t)) if !o.iter().any(|v| t.contains(v)))
            }
        })
    };
    one_way(a, b) || one_way(b, a)
}

/// Whether a scalar variant narrows its values (so two variants of one JSON type may well be
/// disjoint): fixed values, a format, a pattern or bounds.
fn narrowed(doc: &Value, s: &Value) -> bool {
    let Some(s) = deref(doc, s) else {
        return true;
    };
    let s = strip_null(s).0;
    [
        "enum",
        "const",
        "format",
        "pattern",
        "minimum",
        "maximum",
        "exclusiveMinimum",
        "exclusiveMaximum",
        "multipleOf",
        "minLength",
        "maxLength",
    ]
    .iter()
    .any(|k| s.get(*k).is_some())
}

/// For an untagged `oneOf`: the first pair of variants (indexes into `members`) that can
/// match the same value, with the reason. Only clear cases count: two object variants
/// without a required property telling them apart, a free-form object next to another
/// object, an integer next to a number, and two unconstrained variants of one scalar type.
/// Variants of different JSON types, fixed values that differ, and anything crabspec can't
/// classify are taken to be disjoint.
pub fn oneof_ambiguity(doc: &Value, members: &[Value]) -> Option<(usize, usize, &'static str)> {
    let members: Vec<(usize, &Value)> = members
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            deref(doc, m).is_none_or(|m| {
                str_field(m, "type") != Some("null")
                    && m.get("enum")
                        .and_then(Value::as_array)
                        .is_none_or(|e| !(e.len() == 1 && e[0].is_null()))
            })
        })
        .collect();
    let classified: Vec<u8> = members.iter().map(|(_, m)| kinds(doc, m, 0)).collect();
    for a in 0..members.len() {
        for b in a + 1..members.len() {
            let (ka, kb) = (classified[a], classified[b]);
            if ka == ANY || kb == ANY {
                continue;
            }
            let common = ka & kb;
            if common == 0 {
                continue;
            }
            let (ma, mb) = (members[a].1, members[b].1);
            let both_fixed = fixed_values(doc, ma).zip(fixed_values(doc, mb));
            if let Some((va, vb)) = &both_fixed {
                if va.iter().any(|v| vb.contains(v)) {
                    return Some((members[a].0, members[b].0, "they share a fixed value"));
                }
                continue;
            }
            let reason = if common & OBJECT != 0 && ka == OBJECT && kb == OBJECT {
                let (sa, sb) = (object_shape(doc, ma), object_shape(doc, mb));
                if sa.free_form || sb.free_form {
                    Some("one is a free-form object, which matches any object")
                } else if !distinguished(doc, &sa, &sb) {
                    Some("no required property tells them apart")
                } else {
                    None
                }
            } else if common == INTEGER && (ka == NUMBER | INTEGER) != (kb == NUMBER | INTEGER) {
                (!narrowed(doc, ma) && !narrowed(doc, mb))
                    .then_some("every integer is also a number")
            } else if ka == kb && common & (STRING | INTEGER | NUMBER | BOOLEAN) == common {
                (!narrowed(doc, ma) && !narrowed(doc, mb)).then_some("they accept the same values")
            } else {
                None
            };
            if let Some(reason) = reason {
                return Some((members[a].0, members[b].0, reason));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn allof_overlaps() {
        let doc = json!({"components": {"schemas": {
            "Kind": {"type": "string", "enum": ["cat", "dog"]},
        }}});
        // Identical, or only annotations differ.
        let s = json!({"type": "string", "maxLength": 5});
        assert!(!allof_drops(&doc, &s, &s));
        assert!(!allof_drops(
            &doc,
            &json!({"description": "a"}),
            &json!({"type": "integer"})
        ));
        // A superset of the earlier keywords.
        assert!(!allof_drops(
            &doc,
            &json!({"type": "string", "description": "a"}),
            &json!({"type": "string", "enum": ["cat"]})
        ));
        // A narrowing to values the earlier schema accepts (TypeSpec's discriminators).
        assert!(!allof_drops(
            &doc,
            &json!({"$ref": "#/components/schemas/Kind"}),
            &json!({"type": "string", "enum": ["dog"]})
        ));
        assert!(!allof_drops(
            &doc,
            &json!({"type": "string"}),
            &json!({"const": "cat"})
        ));
        // Constraints dropped.
        assert!(allof_drops(
            &doc,
            &json!({"type": "string", "maxLength": 5}),
            &json!({"type": "string"})
        ));
        assert!(allof_drops(
            &doc,
            &json!({"type": "integer", "minimum": 1}),
            &json!({"type": "integer", "minimum": 0})
        ));
        assert!(allof_drops(
            &doc,
            &json!({"$ref": "#/components/schemas/Kind"}),
            &json!({"type": "string", "enum": ["bird"]})
        ));
        assert!(allof_drops(
            &doc,
            &json!({"type": "string"}),
            &json!({"type": "integer"})
        ));
    }

    #[test]
    fn oneof_ambiguities() {
        let doc = json!({"components": {"schemas": {
            "Cat": {"type": "object", "required": ["meow"], "properties": {"meow": {"type": "boolean"}}},
            "Dog": {"type": "object", "required": ["bark"], "properties": {"bark": {"type": "boolean"}}},
            "Named": {"type": "object", "required": ["name"], "properties": {"name": {"type": "string"}}},
            "Titled": {"type": "object", "properties": {"name": {"type": "string"}, "title": {"type": "string"}}},
            "A": {"type": "object", "required": ["kind"], "properties": {"kind": {"const": "a"}}},
            "B": {"type": "object", "required": ["kind"], "properties": {"kind": {"enum": ["b"]}}},
        }}});
        let r = |name: &str| json!({"$ref": format!("#/components/schemas/{name}")});
        let flagged = |members: Vec<Value>| oneof_ambiguity(&doc, &members).map(|(a, b, _)| (a, b));
        // Disjoint: distinct JSON types, distinguishing required properties, distinct tags.
        assert_eq!(
            flagged(vec![json!({"type": "string"}), json!({"type": "integer"})]),
            None
        );
        assert_eq!(
            flagged(vec![json!({"type": "string"}), json!({"type": "null"})]),
            None
        );
        assert_eq!(flagged(vec![r("Cat"), r("Dog")]), None);
        assert_eq!(flagged(vec![r("A"), r("B")]), None);
        assert_eq!(
            flagged(vec![json!({"const": "x"}), json!({"const": "y"})]),
            None
        );
        assert_eq!(
            flagged(vec![
                json!({"type": "string", "format": "uuid"}),
                json!({"type": "string", "format": "email"})
            ]),
            None
        );
        assert_eq!(
            flagged(vec![json!({"type": "number"}), json!({"type": "string"})]),
            None
        );
        // Unclassifiable variants aren't flagged.
        assert_eq!(flagged(vec![json!({}), json!({"type": "string"})]), None);
        // Ambiguous.
        assert_eq!(flagged(vec![r("Named"), r("Titled")]), Some((0, 1)));
        assert_eq!(
            flagged(vec![json!({"type": "integer"}), json!({"type": "number"})]),
            Some((0, 1))
        );
        assert_eq!(
            flagged(vec![json!({"type": "string"}), json!({"type": "string"})]),
            Some((0, 1))
        );
        assert_eq!(
            flagged(vec![
                r("Cat"),
                json!({"type": "object", "additionalProperties": {"type": "string"}})
            ]),
            Some((0, 1))
        );
        assert_eq!(
            flagged(vec![json!({"enum": ["a", "b"]}), json!({"enum": ["b"]})]),
            Some((0, 1))
        );
    }
}
