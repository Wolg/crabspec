//! Diagnostics: what crabspec couldn't carry from the spec into the generated code.
//!
//! Each has a stable `code`, a JSON Pointer into the spec when one is known, and an
//! [`Impact`] saying how the contract is weakened. `--strict` fails on the impacts for which
//! [`Impact::is_contract_loss`] holds; `--report` writes them as JSON.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::spec::escape;

/// How a diagnostic weakens the contract the generated code enforces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Impact {
    /// A constraint of the spec is not checked: invalid input can get through.
    IgnoredConstraint,
    /// A type is weakened (typically to `serde_json::Value` or raw bytes).
    LostType,
    /// Input the spec allows is rejected.
    RejectsValidInput,
    /// An operation (or a part of the API the spec describes, such as a webhook) is not
    /// generated.
    SkippedOperation,
    /// Everything else: notes about the spec or the build, no contract loss.
    Other,
}

impl Impact {
    /// The name used in `--report` output.
    pub fn as_str(self) -> &'static str {
        match self {
            Impact::IgnoredConstraint => "ignored-constraint",
            Impact::LostType => "lost-type",
            Impact::RejectsValidInput => "rejects-valid-input",
            Impact::SkippedOperation => "skipped-operation",
            Impact::Other => "other",
        }
    }

    /// Whether `--strict` fails on it: every impact except [`Impact::Other`].
    pub fn is_contract_loss(self) -> bool {
        !matches!(self, Impact::Other)
    }
}

/// One thing crabspec couldn't carry from the spec into the generated code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Stable identifier, e.g. `external-ref`.
    pub code: &'static str,
    /// JSON Pointer into the spec (without the leading `#`), when known: into [`Self::file`]
    /// when that is set, otherwise into the spec file itself.
    pub pointer: Option<String>,
    /// For a spec split across files: the file `pointer` is into, relative to the root spec's
    /// directory (with `/` separators), when it is not the root spec.
    pub file: Option<String>,
    pub impact: Impact,
    /// The human-readable text printed as `warning: ...` and listed in `AGENTS.md`.
    pub message: String,
}

impl Diagnostic {
    pub fn new(code: &'static str, impact: Impact, message: impl Into<String>) -> Self {
        debug_assert!(
            crate::registry::lookup(code).is_some_and(|info| info.impacts.contains(&impact)),
            "diagnostic `{code}` with impact {impact:?} is not in the registry (src/registry.rs)"
        );
        Diagnostic {
            code,
            pointer: None,
            file: None,
            impact,
            message: message.into(),
        }
    }

    /// Sets the JSON Pointer into the spec.
    pub fn at(mut self, pointer: impl Into<String>) -> Self {
        self.pointer = Some(pointer.into());
        self
    }

    /// The `--report` form: `{code, pointer, impact, message}`, plus `file` when the pointer
    /// is into another file than the root spec.
    pub fn to_json(&self) -> Value {
        let mut value = json!({
            "code": self.code,
            "pointer": self.pointer,
            "impact": self.impact.as_str(),
            "message": self.message,
        });
        if let Some(file) = &self.file {
            value["file"] = json!(file);
        }
        value
    }
}

/// `diagnostics` as the JSON array `--report` writes.
pub fn report_json(diagnostics: &[Diagnostic]) -> String {
    let array = Value::Array(diagnostics.iter().map(Diagnostic::to_json).collect());
    serde_json::to_string_pretty(&array).expect("JSON values always serialize") + "\n"
}

/// Schema keywords that change what a schema accepts but that crabspec doesn't implement,
/// with what ignoring them does.
const UNSUPPORTED_KEYWORDS: &[(&str, Impact)] = &[
    ("not", Impact::IgnoredConstraint),
    ("if", Impact::IgnoredConstraint),
    ("then", Impact::IgnoredConstraint),
    ("else", Impact::IgnoredConstraint),
    ("dependentRequired", Impact::IgnoredConstraint),
    ("dependentSchemas", Impact::IgnoredConstraint),
    ("dependencies", Impact::IgnoredConstraint),
    ("prefixItems", Impact::IgnoredConstraint),
    ("additionalItems", Impact::IgnoredConstraint),
    ("unevaluatedItems", Impact::IgnoredConstraint),
    // Renamed to `additionalProperties` when that is absent (see `spec::normalize`), so
    // only reported next to an explicit `additionalProperties`.
    ("unevaluatedProperties", Impact::IgnoredConstraint),
    ("contains", Impact::IgnoredConstraint),
    ("minContains", Impact::IgnoredConstraint),
    ("maxContains", Impact::IgnoredConstraint),
    ("propertyNames", Impact::IgnoredConstraint),
    ("patternProperties", Impact::IgnoredConstraint),
    ("minProperties", Impact::IgnoredConstraint),
    ("maxProperties", Impact::IgnoredConstraint),
    ("$dynamicRef", Impact::LostType),
    ("$recursiveRef", Impact::LostType),
];

/// Diagnostics found by walking the (normalized) document itself rather than while
/// lowering it: `$ref`s that can't be followed, callbacks and webhooks, and schema
/// keywords crabspec doesn't implement. In document order.
///
/// `failures`: the local `$ref`s (and discriminator mappings) to other files that couldn't
/// be followed when the spec was bundled, by the pointer of the `$ref` (or mapping value), with
/// why.
pub fn scan(doc: &Value, failures: &BTreeMap<String, String>) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let Value::Object(root) = doc else {
        return out;
    };
    let doc = &Doc { doc, failures };
    for (key, value) in root {
        let ptr = format!("/{}", escape(key));
        match key.as_str() {
            "webhooks" => {
                if value.as_object().is_some_and(|m| !m.is_empty()) {
                    out.push(
                        Diagnostic::new(
                            "webhooks-ignored",
                            Impact::SkippedOperation,
                            "`webhooks` are not generated: pass `--webhooks` to receive them",
                        )
                        .at(ptr),
                    );
                }
            }
            "paths" => walk(doc, value, &ptr, Keys::Names { extensions: true }, &mut out),
            "components" => walk(doc, value, &ptr, Keys::Fields, &mut out),
            _ => {}
        }
    }
    openapi_32(doc.doc, &mut out);
    out
}

/// What OpenAPI 3.2 adds that crabspec reads differently or not at all.
fn openapi_32(doc: &Value, out: &mut Vec<Diagnostic>) {
    let note = |out: &mut Vec<Diagnostic>, impact, ptr: String, message: String| {
        out.push(Diagnostic::new("openapi-32-unsupported", impact, message).at(ptr));
    };
    if doc.get("$self").is_some() {
        note(
            out,
            Impact::Other,
            "/$self".into(),
            "`$self` is not used: relative `$ref`s resolve against the spec file's own location"
                .into(),
        );
    }
    if let Some(Value::Object(paths)) = doc.get("paths") {
        for (path, item) in paths.iter().filter(|(p, _)| !p.starts_with("x-")) {
            let item_ptr = format!("/paths/{}", escape(path));
            // A path item may be a `$ref` to `components/pathItems`.
            let item = match item
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|r| r.strip_prefix('#'))
            {
                Some(pointer) => doc.pointer(pointer).unwrap_or(item),
                None => item,
            };
            if item.get("query").is_some() {
                note(
                    out,
                    Impact::SkippedOperation,
                    format!("{item_ptr}/query"),
                    format!(
                        "`QUERY {path}` is not generated: the QUERY method isn't supported yet"
                    ),
                );
            }
            if let Some(Value::Object(extra)) = item.get("additionalOperations") {
                for method in extra.keys() {
                    note(
                        out,
                        Impact::SkippedOperation,
                        format!("{item_ptr}/additionalOperations/{}", escape(method)),
                        format!(
                            "`{method} {path}` is not generated: `additionalOperations` aren't supported yet"
                        ),
                    );
                }
            }
        }
    }
    /// `named`: the object's keys are names (properties, responses, media types...), so
    /// they aren't read as fields, but their values are walked.
    fn walk(value: &Value, ptr: &str, named: bool, out: &mut Vec<Diagnostic>) {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    let child_ptr = format!("{ptr}/{}", escape(key));
                    if named {
                        // A named map's extensions are values.
                        if !key.starts_with("x-") {
                            walk(child, &child_ptr, false, out);
                        }
                        continue;
                    }
                    match key.as_str() {
                        // Values and extensions, not structure.
                        "example" | "examples" | "const" | "enum" | "default" => continue,
                        _ if key.starts_with("x-") => continue,
                        "discriminator" if child.get("defaultMapping").is_some() => out.push(
                            Diagnostic::new("openapi-32-unsupported", Impact::RejectsValidInput, format!("#{child_ptr}: `defaultMapping` is not supported: a value whose tag is missing or unmapped is rejected"))
                                .at(format!("{child_ptr}/defaultMapping")),
                        ),
                        "xml" if matches!(child.get("nodeType").and_then(Value::as_str), Some("text" | "cdata" | "none")) => out.push(
                            Diagnostic::new("openapi-32-unsupported", Impact::Other, format!("#{child_ptr}: `nodeType: {}` is not supported: the value is read and written as an element", child["nodeType"].as_str().unwrap_or_default()))
                                .at(format!("{child_ptr}/nodeType")),
                        ),
                        "prefixEncoding" | "itemEncoding" if ptr.contains("/content/") => out.push(
                            Diagnostic::new("openapi-32-unsupported", Impact::Other, format!("#{ptr}: `{key}` is not supported: parts are encoded as `encoding` says, or by default"))
                                .at(child_ptr.clone()),
                        ),
                        "style" if child.as_str() == Some("cookie") => out.push(
                            Diagnostic::new("openapi-32-unsupported", Impact::Other, format!("#{ptr}: `style: cookie` is not supported: the cookie is read and written as `style: form`"))
                                .at(child_ptr.clone()),
                        ),
                        _ => {}
                    }
                    // Maps whose keys are names (`responses` holds `default` as a name).
                    let names = matches!(
                        key.as_str(),
                        "paths"
                            | "properties"
                            | "patternProperties"
                            | "$defs"
                            | "definitions"
                            | "dependentSchemas"
                            | "schemas"
                            | "responses"
                            | "parameters"
                            | "requestBodies"
                            | "headers"
                            | "content"
                            | "encoding"
                            | "mediaTypes"
                            | "pathItems"
                            | "securitySchemes"
                            | "links"
                            | "callbacks"
                            | "webhooks"
                            | "mapping"
                            | "variables"
                    ) && child.is_object();
                    walk(child, &child_ptr, names, out);
                }
            }
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    walk(item, &format!("{ptr}/{i}"), false, out);
                }
            }
            _ => {}
        }
    }
    walk(doc, "", false, out);
}

/// What an object's keys are: spec-defined field names, or names the spec author chose
/// (status codes, header names, media types, component names...), where `default` or
/// `x-request-id` is a name, not a keyword. `extensions`: `x-` keys there are extensions.
#[derive(Clone, Copy)]
enum Keys {
    Fields,
    Names { extensions: bool },
}

/// The keys under which an object's children are named entries rather than fields.
fn child_keys(ptr: &str, key: &str) -> Keys {
    match key {
        "responses" => Keys::Names { extensions: true },
        "headers" | "content" | "encoding" => Keys::Names { extensions: false },
        _ if ptr == "/components" => Keys::Names { extensions: false },
        _ => Keys::Fields,
    }
}

/// The non-schema parts of the document: path items, operations, parameters, responses...
fn walk(doc: &Doc, value: &Value, ptr: &str, keys: Keys, out: &mut Vec<Diagnostic>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                let child_ptr = format!("{ptr}/{}", escape(key));
                if let Keys::Names { extensions } = keys {
                    if !(extensions && key.starts_with("x-")) {
                        walk(doc, child, &child_ptr, Keys::Fields, out);
                    }
                    continue;
                }
                match key.as_str() {
                    "$ref" => {
                        if let Some(r) = child.as_str() {
                            check_ref(doc, r, &child_ptr, false, out);
                        }
                    }
                    "schema" => walk_schema(doc, child, &child_ptr, out),
                    "schemas" if ptr == "/components" => {
                        if let Value::Object(schemas) = child {
                            for (name, schema) in schemas {
                                let p = format!("{child_ptr}/{}", escape(name));
                                walk_schema(doc, schema, &p, out);
                            }
                        }
                    }
                    "callbacks" => {
                        // Any operation's callbacks, wherever the operation sits (a path or
                        // a `components/pathItems` entry); not the `components/callbacks`
                        // definitions themselves.
                        if ptr != "/components" && child.as_object().is_some_and(|m| !m.is_empty())
                        {
                            out.push(
                                Diagnostic::new(
                                    "callbacks-ignored",
                                    Impact::SkippedOperation,
                                    format!(
                                        "#{ptr}: `callbacks` are not generated: no code sends them"
                                    ),
                                )
                                .at(child_ptr),
                            );
                        }
                    }
                    "example" | "examples" | "default" | "links" | "securitySchemes" => {}
                    k if k.starts_with("x-") => {}
                    _ => walk(doc, child, &child_ptr, child_keys(ptr, key), out),
                }
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                walk(doc, item, &format!("{ptr}/{i}"), Keys::Fields, out);
            }
        }
        _ => {}
    }
}

/// `minProperties`/`maxProperties` on a schema that becomes a struct or a map, and
/// `dependentRequired` on one that becomes a struct, and string-only `propertyNames` on one
/// that becomes a map: crabspec checks those. Elsewhere (next
/// to `oneOf`, on a schema without a type) they are reported.
fn enforced_object_keyword(schema: &serde_json::Map<String, Value>, key: &str) -> bool {
    let union = ["oneOf", "anyOf", "discriminator", "enum", "const"]
        .iter()
        .any(|k| schema.contains_key(*k));
    // `allOf: [{$ref}]` alone is the `$ref`'s type, which doesn't take these.
    let wrapper = !schema.contains_key("properties")
        && schema
            .get("allOf")
            .and_then(Value::as_array)
            .is_some_and(|members| members.len() == 1 && members[0].get("$ref").is_some());
    let structure = !wrapper && (schema.contains_key("properties") || schema.contains_key("allOf"));
    let map = schema.get("type").and_then(Value::as_str) == Some("object")
        || schema
            .get("additionalProperties")
            .is_some_and(Value::is_object);
    match key {
        "minProperties" | "maxProperties" => !union && (structure || map),
        "dependentRequired" => !union && structure,
        // Lowering sees the schema with `null` stripped (`type: [string]` becomes `string`;
        // a nullable schema loses its `not`).
        "if" | "then" | "else" => {
            let (stripped, _) = crate::spec::strip_null(&Value::Object(schema.clone()));
            crate::lower::checkable_condition(&stripped).is_some()
        }
        "prefixItems" => {
            let (stripped, _) = crate::spec::strip_null(&Value::Object(schema.clone()));
            crate::lower::checkable_prefix_items(&stripped).is_some()
        }
        "patternProperties" => {
            let (stripped, _) = crate::spec::strip_null(&Value::Object(schema.clone()));
            crate::lower::checkable_pattern_properties(&stripped).is_some()
        }
        "contains" | "minContains" | "maxContains" => {
            // `null` isn't an array, so a nullable one is checked when present.
            let (stripped, _) = crate::spec::strip_null(&Value::Object(schema.clone()));
            crate::lower::checkable_contains(&stripped).is_some()
        }
        "not" => {
            // (A `not` there can be one hoisted from a `oneOf` member, not this one.)
            let (stripped, nullable) = crate::spec::strip_null(&Value::Object(schema.clone()));
            !nullable && crate::lower::checkable_not(&stripped).is_some()
        }
        // Lowering sees the schema with `null` stripped (`type: [object, "null"]`).
        "propertyNames" => {
            let (stripped, _) = crate::spec::strip_null(&Value::Object(schema.clone()));
            crate::lower::checkable_property_names_on(&stripped).is_some()
        }
        _ => false,
    }
}

fn walk_schema(doc: &Doc, schema: &Value, ptr: &str, out: &mut Vec<Diagnostic>) {
    walk_member(doc, schema, ptr, false, out);
}

/// `walk_schema` for a schema that is `hoisted` into the schema around it: an `allOf`
/// member, or the one non-null member of an `anyOf`/`oneOf` with a null member. Its `not`
/// and `propertyNames` aren't kept (see `spec::strip_null`), so they are reported.
fn walk_member(doc: &Doc, schema: &Value, ptr: &str, hoisted: bool, out: &mut Vec<Diagnostic>) {
    let Value::Object(map) = schema else { return };
    collisions(doc, map, ptr, out);
    for (key, child) in map {
        let child_ptr = format!("{ptr}/{}", escape(key));
        let dropped = hoisted
            && matches!(
                key.as_str(),
                "not" | "propertyNames" | "if" | "then" | "else"
            );
        if let Some((_, impact)) = UNSUPPORTED_KEYWORDS.iter().find(|(k, _)| k == key)
            && (dropped || !enforced_object_keyword(map, key))
        {
            let effect = match impact {
                Impact::LostType => "the schema is typed as any JSON",
                _ => "it is not enforced",
            };
            out.push(
                Diagnostic::new(
                    "unsupported-keyword",
                    *impact,
                    format!("#{ptr}: schema keyword `{key}` is not supported; {effect}"),
                )
                .at(child_ptr),
            );
            continue;
        }
        // YAML 1.1 reads unquoted `y`, `n`, `yes`, `no`, `on`, `off` as booleans: a property
        // with such a name, listed unquoted, isn't required at all.
        if key == "required"
            && let Value::Array(items) = child
        {
            for (i, item) in items.iter().enumerate().filter(|(_, v)| !v.is_string()) {
                out.push(
                    Diagnostic::new(
                        "required-not-string",
                        Impact::IgnoredConstraint,
                        format!("#{ptr}: `required` lists `{item}`, which isn't a property name, so nothing is required by it (YAML reads an unquoted `y`, `n`, `yes`, `no`, `on` or `off` as a boolean: quote it)"),
                    )
                    .at(format!("{child_ptr}/{i}")),
                );
            }
        }
        match key.as_str() {
            "$ref" => {
                if let Some(r) = child.as_str() {
                    check_ref(doc, r, &child_ptr, true, out);
                }
            }
            "properties" | "$defs" | "definitions" => {
                if let Value::Object(named) = child {
                    for (name, s) in named {
                        walk_schema(doc, s, &format!("{child_ptr}/{}", escape(name)), out);
                    }
                }
            }
            "discriminator" => {
                if let Some(Value::Object(mapping)) = child.get("mapping") {
                    for (wire, target) in mapping {
                        let p = format!("{child_ptr}/mapping/{}", escape(wire));
                        if let (Some(reason), Some(target)) = (
                            doc.failures.get(&p),
                            target.as_str().map(crate::spec::redact_ref),
                        ) {
                            out.push(
                                Diagnostic::new(
                                    "dangling-ref",
                                    Impact::LostType,
                                    format!("#{ptr}: discriminator mapping `{wire}: {target}` points to nothing: {reason}; the value is not mapped"),
                                )
                                .at(p),
                            );
                        }
                    }
                }
            }
            "items" | "additionalProperties" => match child {
                // 3.0-era tuple form: `items: [..]`.
                Value::Array(members) => {
                    for (i, s) in members.iter().enumerate() {
                        walk_schema(doc, s, &format!("{child_ptr}/{i}"), out);
                    }
                }
                _ => walk_schema(doc, child, &child_ptr, out),
            },
            "allOf" | "anyOf" | "oneOf" => {
                if let Value::Array(members) = child {
                    // As `spec::strip_null` decides it.
                    let rest = members
                        .iter()
                        .filter(|m| !crate::spec::is_null_schema(m))
                        .count();
                    let nulls = members
                        .iter()
                        .filter(|m| crate::spec::is_null_schema(m) || crate::spec::strip_null(m).1)
                        .count();
                    // `allOf` members are merged into one schema, which doesn't keep their `not` and
                    // `propertyNames` either.
                    let hoists =
                        key == "allOf" || (rest == 1 && (rest != members.len() || nulls > 0));
                    for (i, s) in members.iter().enumerate() {
                        let hoisted = hoists && !crate::spec::is_null_schema(s);
                        walk_member(doc, s, &format!("{child_ptr}/{i}"), hoisted, out);
                    }
                }
            }
            _ => {}
        }
    }
}

/// The document `scan` walks, with the `$ref`s bundling couldn't follow.
struct Doc<'a> {
    doc: &'a Value,
    failures: &'a BTreeMap<String, String>,
}

/// `items` or `additionalProperties` defined twice where crabspec keeps one: by two `allOf`
/// members, or by a nullable union's one member and the schema around it.
fn collisions(
    doc: &Doc,
    map: &serde_json::Map<String, Value>,
    ptr: &str,
    out: &mut Vec<Diagnostic>,
) {
    let local = |v: &'_ Value| -> Option<Value> {
        let mut v = v.clone();
        for _ in 0..8 {
            match v
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|r| r.strip_prefix('#'))
            {
                Some(pointer) => v = doc.doc.pointer(pointer)?.clone(),
                None => return Some(v),
            }
        }
        None
    };
    let is_null = crate::spec::is_null_schema;
    let mut report = |keyword: &str, kept: String, dropped: String| {
        out.push(
            Diagnostic::new(
                "keyword-collision",
                Impact::IgnoredConstraint,
                format!("#{ptr}: `{keyword}` is defined at {kept} and at {dropped}, differently; crabspec keeps one of them, so the other's rules are not enforced"),
            )
            .at(dropped.trim_start_matches('#').to_string()),
        );
    };
    for union in ["anyOf", "oneOf"] {
        let Some(Value::Array(members)) = map.get(union) else {
            continue;
        };
        let rest: Vec<(usize, &Value)> = members
            .iter()
            .enumerate()
            .filter(|(_, m)| !is_null(m))
            .collect();
        if rest.len() != 1 {
            continue;
        }
        // With a `null` member it is hoisted, and inline it is read as `allOf`: both apply
        // (`spec::strip_null`). Only a lone `$ref` member keeps its own.
        if rest.len() != members.len() || rest[0].1.get("$ref").is_none() {
            continue;
        }
        let (i, member) = rest[0];
        // The lone `$ref` member's own keywords, against the schema around it.
        let Some(member) = local(member) else {
            continue;
        };
        let member = &member;
        for keyword in ["items", "additionalProperties"] {
            if let (Some(outer), Some(inner)) = (map.get(keyword), member.get(keyword))
                && outer != inner
            {
                report(
                    keyword,
                    format!("#{ptr}/{keyword}"),
                    format!("#{ptr}/{union}/{i}/{keyword}"),
                );
            }
        }
    }
    if let Some(Value::Array(members)) = map.get("allOf") {
        // Arrays: item rules that aren't bounds (a type, `enum`, `const`, a format, a `$ref`)
        // aren't merged, so differing ones are reported.
        let typed = |v: &Value| {
            [
                "type",
                "enum",
                "const",
                "format",
                "$ref",
                "properties",
                "items",
            ]
            .iter()
            .any(|k| v.get(*k).is_some())
        };
        let items: Vec<(String, Value)> = map
            .get("items")
            .map(|v| (format!("#{ptr}/items"), v.clone()))
            .into_iter()
            .chain(members.iter().enumerate().filter_map(|(i, m)| {
                Some((
                    format!("#{ptr}/allOf/{i}/items"),
                    local(m)?.get("items")?.clone(),
                ))
            }))
            .collect();
        if let Some((first, first_value)) = items.first() {
            for (at, value) in items.iter().skip(1) {
                if value != first_value
                    && typed(value)
                    && typed(first_value)
                    && strip_bounds(value) != strip_bounds(first_value)
                {
                    report("items", first.clone(), at.clone());
                }
            }
        }
    }
}

/// A schema without the bounds that merge (lengths, counts, numbers, patterns).
fn strip_bounds(schema: &Value) -> Value {
    let mut schema = schema.clone();
    if let Value::Object(map) = &mut schema {
        for key in [
            "minLength",
            "maxLength",
            "pattern",
            "minimum",
            "maximum",
            "exclusiveMinimum",
            "exclusiveMaximum",
            "multipleOf",
            "minItems",
            "maxItems",
            "uniqueItems",
            "description",
        ] {
            map.remove(key);
        }
    }
    schema
}

/// Reports a `$ref` (found at `ptr`, pointing to `reference`) that can't be followed.
fn check_ref(doc: &Doc, reference: &str, ptr: &str, in_schema: bool, out: &mut Vec<Diagnostic>) {
    let (code, what) = if let Some(reason) = doc.failures.get(ptr) {
        ("dangling-ref", format!("points to nothing: {reason}"))
    } else {
        match reference.strip_prefix('#') {
            Some(target) if doc.doc.pointer(target).is_some() => return,
            Some(_) => ("dangling-ref", "points to nothing in this document".into()),
            None if crate::spec::is_remote(reference) => (
                "external-ref",
                "points to a remote document, which crabspec doesn't fetch".into(),
            ),
            None => (
                "external-ref",
                "points to another document, which crabspec doesn't load".into(),
            ),
        }
    };
    let at = ptr.strip_suffix("/$ref").unwrap_or(ptr);
    let segments: Vec<&str> = at.split('/').collect();
    let parent = segments.len().checked_sub(2).map(|i| segments[i]);
    let (impact, effect) = if in_schema {
        (
            Impact::LostType,
            "the schema is typed as any JSON and not validated",
        )
    } else if (segments.len() == 3 && segments[1] == "paths") || parent == Some("pathItems") {
        (
            Impact::SkippedOperation,
            "the path item's operations are not generated",
        )
    } else if parent == Some("parameters") || parent == Some("headers") {
        (Impact::IgnoredConstraint, "it is skipped")
    } else if matches!(parent, Some("responses" | "requestBodies"))
        || segments.last() == Some(&"requestBody")
    {
        (Impact::LostType, "its content is not generated")
    } else {
        (Impact::Other, "it is ignored")
    };
    out.push(
        Diagnostic::new(
            code,
            impact,
            format!(
                "#{at}: `$ref: {}` {what}; {effect}",
                crate::spec::redact_ref(reference)
            ),
        )
        .at(ptr),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(yaml: &str) -> Vec<(String, String, Impact)> {
        let doc = crate::spec::load(yaml).unwrap();
        scan(&doc, &BTreeMap::new())
            .into_iter()
            .map(|d| (d.code.to_string(), d.pointer.unwrap_or_default(), d.impact))
            .collect()
    }

    const HEAD: &str = "openapi: 3.1.0\ninfo: {title: t, version: '1'}\n";

    #[test]
    fn external_and_dangling_refs() {
        let found = codes(&format!(
            "{HEAD}paths:
  /a:
    get:
      parameters:
        - $ref: 'common.yaml#/components/parameters/Limit'
      requestBody: {{$ref: '#/components/requestBodies/Missing'}}
      responses:
        '200': {{$ref: 'common.yaml#/components/responses/Ok'}}
        '201':
          description: ok
          content:
            application/json:
              schema: {{$ref: 'other.yaml#/components/schemas/Thing'}}
  /b: {{$ref: 'items.yaml#/Item'}}
components:
  schemas:
    A:
      type: object
      properties:
        b: {{$ref: '#/components/schemas/Nope'}}
        c: {{$ref: '#/components/schemas/A'}}
"
        ));
        assert_eq!(
            found,
            vec![
                (
                    "external-ref".into(),
                    "/paths/~1a/get/parameters/0/$ref".into(),
                    Impact::IgnoredConstraint
                ),
                (
                    "dangling-ref".into(),
                    "/paths/~1a/get/requestBody/$ref".into(),
                    Impact::LostType
                ),
                (
                    "external-ref".into(),
                    "/paths/~1a/get/responses/200/$ref".into(),
                    Impact::LostType
                ),
                (
                    "external-ref".into(),
                    "/paths/~1a/get/responses/201/content/application~1json/schema/$ref".into(),
                    Impact::LostType
                ),
                (
                    "external-ref".into(),
                    "/paths/~1b/$ref".into(),
                    Impact::SkippedOperation
                ),
                (
                    "dangling-ref".into(),
                    "/components/schemas/A/properties/b/$ref".into(),
                    Impact::LostType
                ),
            ]
        );
    }

    #[test]
    fn callbacks_webhooks_and_keywords() {
        let found = codes(&format!(
            "{HEAD}paths:
  /a:
    post:
      callbacks:
        done: {{'{{$request.body#/url}}': {{post: {{responses: {{'200': {{description: ok}}}}}}}}}}
      responses: {{'200': {{description: ok}}}}
webhooks:
  ping: {{post: {{responses: {{'200': {{description: ok}}}}}}}}
components:
  schemas:
    A:
      type: object
      description: not this
      example: {{not: 1}}
      x-not: 1
      minProperties: 1
      properties:
        not: {{type: string}}
        list: {{type: array, items: {{type: string}}, contains: {{const: a}}}}
        either: {{anyOf: [{{type: string, not: {{const: ''}}}}, {{type: integer}}], minProperties: 1}}
      unevaluatedProperties: false
"
        ));
        let found: Vec<(&str, &str)> = found
            .iter()
            .map(|(c, p, _)| (c.as_str(), p.as_str()))
            .collect();
        assert_eq!(
            found,
            vec![
                ("callbacks-ignored", "/paths/~1a/post/callbacks"),
                ("webhooks-ignored", "/webhooks"),
                // `A`'s `minProperties` is checked; `either`'s, beside `anyOf`, isn't.
                (
                    "unsupported-keyword",
                    "/components/schemas/A/properties/list/contains"
                ),
                (
                    "unsupported-keyword",
                    "/components/schemas/A/properties/either/anyOf/0/not"
                ),
                (
                    "unsupported-keyword",
                    "/components/schemas/A/properties/either/minProperties"
                ),
            ]
        );
    }

    /// `default` and `x-...` are names in responses and headers, not keywords to skip; and
    /// callbacks on an operation in `components/pathItems` are reported too.
    #[test]
    fn named_entries_and_component_callbacks() {
        let found = codes(&format!(
            "{HEAD}paths:
  /a:
    get:
      responses:
        default: {{$ref: 'other.yaml#/Error'}}
        x-note: {{$ref: 'other.yaml#/Ignored'}}
        '200':
          description: ok
          headers:
            x-request-id: {{$ref: 'other.yaml#/Id'}}
  /jobs: {{$ref: '#/components/pathItems/Jobs'}}
components:
  pathItems:
    Jobs:
      post:
        callbacks:
          done: {{'{{$request.body#/url}}': {{post: {{responses: {{'200': {{description: ok}}}}}}}}}}
        responses: {{'200': {{description: ok}}}}
  callbacks:
    Unused: {{'{{$request.body#/url}}': {{post: {{responses: {{'200': {{description: ok}}}}}}}}}}
"
        ));
        let found: Vec<(&str, &str)> = found
            .iter()
            .map(|(c, p, _)| (c.as_str(), p.as_str()))
            .collect();
        assert_eq!(
            found,
            vec![
                ("external-ref", "/paths/~1a/get/responses/default/$ref"),
                (
                    "external-ref",
                    "/paths/~1a/get/responses/200/headers/x-request-id/$ref"
                ),
                (
                    "callbacks-ignored",
                    "/components/pathItems/Jobs/post/callbacks"
                ),
            ]
        );
    }

    #[test]
    fn report_shape() {
        let d = Diagnostic::new("enum-null-only", Impact::LostType, "m").at("/a");
        assert_eq!(
            report_json(&[d, Diagnostic::new("path-fragment", Impact::Other, "n")]),
            "[\n  {\n    \"code\": \"enum-null-only\",\n    \"pointer\": \"/a\",\n    \"impact\": \"lost-type\",\n    \"message\": \"m\"\n  },\n  {\n    \"code\": \"path-fragment\",\n    \"pointer\": null,\n    \"impact\": \"other\",\n    \"message\": \"n\"\n  }\n]\n"
        );
    }
}
