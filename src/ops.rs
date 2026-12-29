//! Operation lowering: OpenAPI paths -> [`Operation`]s.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::ir::*;
use crate::lower::{Dir, Lowerer};
use crate::naming::{pascal, snake, status_variant, unique};
use crate::spec::{escape, get_ref, ref_pointer, single_ref_wrapper, str_field, strip_null};

const METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

pub fn lower_operations(
    l: &mut Lowerer,
    doc: &Value,
    schemes: &[SecurityScheme],
) -> Vec<Operation> {
    let mut operations = Vec::new();
    let mut prefixes = HashSet::new();
    let mut method_names: std::collections::HashMap<String, HashSet<String>> = Default::default();
    let Some(paths) = doc.get("paths").and_then(Value::as_object) else {
        return operations;
    };
    let interfaces = interfaces_by_group(doc, paths);
    for (path, item) in paths {
        let item_ptr = format!("/paths/{}", escape(path));
        let item = deref(doc, item);
        let shared_params = item
            .get("parameters")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for method in METHODS {
            let Some(op) = item.get(*method) else {
                continue;
            };
            let op_ptr = format!("{item_ptr}/{method}");
            let op_id = str_field(op, "operationId")
                .map(str::to_string)
                .unwrap_or_else(|| format!("{method} {path}"));
            let tag = op
                .get("tags")
                .and_then(|t| t.get(0))
                .and_then(Value::as_str);
            let (interface, short) = split_interface(&op_id);
            let group = group_name(tag, interface);

            // TypeSpec names operations `Interface_operation`. When the trait holds only that
            // interface, or the interface *is* the trait (`Workouts` in `WorkoutsApi`), the
            // method is just `operation`. When a tag mixes interfaces, the others keep their
            // interface as a prefix: `AccountApi::devices_register`, not an ambiguous `register`.
            let mixed = interfaces.get(&group).is_some_and(|set| set.len() > 1);
            let mut method_name = match interface {
                Some(interface) if mixed && format!("{}Api", pascal(interface)) != group => {
                    format!("{interface}_{short}")
                }
                _ => short.to_string(),
            };
            if interface.is_none()
                && let Some(tag) = tag
            {
                for sep in ["_", "."] {
                    let prefix = format!("{tag}{sep}");
                    if method_name.len() > prefix.len()
                        && method_name
                            .to_lowercase()
                            .starts_with(&prefix.to_lowercase())
                    {
                        method_name = method_name[prefix.len()..].to_string();
                    }
                }
            }
            // Laravel route names and similar ids are dotted paths that repeat the tag:
            // `v1.admin.invoices.index` under tag `Invoices` is just `index`.
            let mut dotted = false;
            if interface.is_none()
                && let Some(tag) = tag
                && method_name.contains('.')
            {
                let norm = |s: &str| {
                    s.chars()
                        .filter(char::is_ascii_alphanumeric)
                        .collect::<String>()
                        .to_lowercase()
                };
                let segments: Vec<&str> = method_name.split('.').collect();
                if let Some(at) = segments.iter().rposition(|s| norm(s) == norm(tag))
                    && at + 1 < segments.len()
                {
                    method_name = segments[at + 1..].join("_");
                    dotted = true;
                }
            }
            // Short name first, then the full operation id, then a numbered suffix: a trait
            // can never end up with two methods of the same name.
            let taken = method_names.entry(group.clone()).or_default();
            let short_name = snake(&method_name);
            let method_name = if taken.insert(short_name.clone()) {
                short_name
            } else {
                unique(&snake(&op_id), taken)
            };
            let type_prefix = match (dotted, tag) {
                (true, Some(tag)) => {
                    unique(&pascal(&format!("{tag} {method_name}")), &mut prefixes)
                }
                _ => unique(&pascal(&op_id), &mut prefixes),
            };

            let params = lower_params(l, doc, &shared_params, op, &op_ptr, &item_ptr, &type_prefix);
            let body = op
                .get("requestBody")
                .map(|b| lower_body(l, doc, op, b, &op_ptr, &type_prefix));
            if body.is_none() && op.get(UPLOAD_EXTENSION).is_some() {
                l.warnings.push(
                    crate::diagnostics::Diagnostic::new(
                        "upload-mode",
                        crate::diagnostics::Impact::Other,
                        format!("{type_prefix}: `{UPLOAD_EXTENSION}` is on an operation without a request body; it is ignored"),
                    )
                    .at(format!("{op_ptr}/{UPLOAD_EXTENSION}").as_str()),
                );
            }
            let responses = lower_responses(l, doc, op, &op_ptr, &type_prefix, *method == "head");
            // A response to `HEAD` has no body (RFC 9110 9.3.2; hyper drops one), so a declared
            // body is left out of the types rather than promised and never delivered.
            let mut responses = responses;
            if *method == "head" {
                for r in responses.iter_mut().filter(|r| r.body.is_some()) {
                    r.body = None;
                    l.warnings.push(crate::diagnostics::Diagnostic::new("head-response-body", crate::diagnostics::Impact::Other, format!(
                        "{type_prefix}: the `{}` response of a HEAD operation declares a body; HEAD responses have none, so it is left out",
                        r.variant
                    )).at(op_ptr.as_str()));
                }
            }
            let doc_text = [str_field(op, "summary"), str_field(op, "description")]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n\n");
            let security = crate::security::operation_security(
                doc,
                op,
                schemes,
                &type_prefix,
                &mut l.warnings,
            );
            operations.push(Operation {
                operation_id: op_id.clone(),
                security,
                group,
                tag: tag.map(str::to_string),
                method_name,
                type_prefix,
                http_method: method.to_string(),
                path: path.clone(),
                route: path.clone(),
                params,
                body,
                responses,
                doc: (!doc_text.is_empty()).then_some(doc_text),
            });
        }
    }
    operations
}

fn group_name(tag: Option<&str>, interface: Option<&str>) -> String {
    // `pascal`, not `type_name`: with the `Api` suffix a tag like `Sync` can't clash with the
    // prelude, so it must not become `SyncModelApi`.
    format!(
        "{}Api",
        tag.or(interface)
            .map(pascal)
            .unwrap_or_else(|| "Default".into())
    )
}

/// Which TypeSpec interfaces end up in each trait.
fn interfaces_by_group(
    doc: &Value,
    paths: &serde_json::Map<String, Value>,
) -> std::collections::HashMap<String, HashSet<String>> {
    let mut out: std::collections::HashMap<String, HashSet<String>> = Default::default();
    for item in paths.values() {
        let item = deref(doc, item);
        for method in METHODS {
            let Some(op) = item.get(*method) else {
                continue;
            };
            let Some(op_id) = str_field(op, "operationId") else {
                continue;
            };
            let tag = op
                .get("tags")
                .and_then(|t| t.get(0))
                .and_then(Value::as_str);
            let (interface, _) = split_interface(op_id);
            if let Some(interface) = interface {
                out.entry(group_name(tag, Some(interface)))
                    .or_default()
                    .insert(interface.to_string());
            }
        }
    }
    out
}

/// Splits a TypeSpec-style operation id, `Interface_operation` (a PascalCase interface, then
/// a camelCase operation), into its two parts. Other ids are returned whole.
fn split_interface(op_id: &str) -> (Option<&str>, &str) {
    if let Some((interface, operation)) = op_id.split_once('_') {
        let pascal = interface.starts_with(|c: char| c.is_ascii_uppercase())
            && interface.chars().all(|c| c.is_ascii_alphanumeric());
        let camel = operation.starts_with(|c: char| c.is_ascii_lowercase())
            && operation.chars().all(|c| c.is_ascii_alphanumeric());
        if pascal && camel {
            return (Some(interface), operation);
        }
    }
    (None, op_id)
}

/// Follows a `$ref` to a reusable component (parameter, request body, response, header).
fn deref<'a>(doc: &'a Value, v: &'a Value) -> &'a Value {
    let mut current = v;
    for _ in 0..8 {
        match get_ref(current)
            .and_then(ref_pointer)
            .and_then(|p| doc.pointer(p))
        {
            Some(next) => current = next,
            None => break,
        }
    }
    current
}

/// `X` for a pointer to `<prefix>X`, as a type name.
fn component_name(ptr: &str, prefix: &str) -> Option<String> {
    ptr.strip_prefix(prefix)
        .filter(|rest| !rest.is_empty() && !rest.contains('/'))
        .map(|rest| pascal(&rest.replace("~1", "/").replace("~0", "~")))
}

fn ref_or(v: &Value, fallback: String) -> String {
    get_ref(v)
        .and_then(ref_pointer)
        .map(str::to_string)
        .unwrap_or(fallback)
}

fn lower_params(
    l: &mut Lowerer,
    doc: &Value,
    shared: &[Value],
    op: &Value,
    op_ptr: &str,
    item_ptr: &str,
    type_prefix: &str,
) -> Vec<Param> {
    // Operation-level parameters override path-level ones with the same name and location.
    let mut raw: Vec<(Value, String)> = Vec::new();
    for (i, p) in shared.iter().enumerate() {
        raw.push((
            deref(doc, p).clone(),
            ref_or(p, format!("{item_ptr}/parameters/{i}")),
        ));
    }
    for (i, p) in op
        .get("parameters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        let resolved = deref(doc, p).clone();
        let key = (
            str_field(&resolved, "name").map(str::to_string),
            str_field(&resolved, "in").map(str::to_string),
        );
        raw.retain(|(existing, _)| {
            (
                str_field(existing, "name").map(str::to_string),
                str_field(existing, "in").map(str::to_string),
            ) != key
        });
        raw.push((resolved, ref_or(p, format!("{op_ptr}/parameters/{i}"))));
    }

    let mut idents: HashSet<String> = ["body".to_string(), "auth".to_string()]
        .into_iter()
        .collect();
    let mut params = Vec::new();
    for (p, ptr) in raw {
        let Some(name) = str_field(&p, "name") else {
            continue;
        };
        let location = match str_field(&p, "in") {
            Some("path") => ParamLocation::Path,
            Some("query") => ParamLocation::Query,
            Some("header") if name.eq_ignore_ascii_case("content-type") => continue,
            Some("header") => ParamLocation::Header,
            Some("cookie") => ParamLocation::Cookie,
            other => {
                l.warnings.push(crate::diagnostics::Diagnostic::new("parameter-location-unsupported", crate::diagnostics::Impact::IgnoredConstraint, format!(
                    "{type_prefix}: parameter `{name}` in {other:?} is not supported yet; skipped"
                )).at(ptr.as_str()));
                continue;
            }
        };
        let schema = p
            .get("schema")
            .cloned()
            .unwrap_or(Value::Object(Default::default()));
        let (ty, _, c) = l.ty_of(
            &schema,
            &format!("{ptr}/schema"),
            &format!("{type_prefix}{}", pascal(name)),
            Dir::Read,
        );
        let ty = non_null_items(l, ty, &format!("{type_prefix}: parameter `{name}`"), &ptr);
        if location == ParamLocation::Path
            && p.get("required").and_then(Value::as_bool) != Some(true)
        {
            l.warnings.push(crate::diagnostics::Diagnostic::new("path-parameter-not-required", crate::diagnostics::Impact::Other, format!(
                "{type_prefix}: path parameter `{name}` isn't marked `required: true`; path parameters are always required"
            )).at(ptr.as_str()));
        }
        if str_field(&p, "style") == Some("deepObject") && location != ParamLocation::Query {
            l.warnings.push(crate::diagnostics::Diagnostic::new("deep-object-misplaced", crate::diagnostics::Impact::Other, format!(
                "{type_prefix}: parameter `{name}` has `style: deepObject`, which applies to query parameters only; ignored"
            )).at(ptr.as_str()));
        }
        let (plain, _) = strip_null(&schema);
        let style_form = str_field(&p, "style").is_none_or(|s| s == "form");
        params.push(Param {
            ident: unique(&snake(name), &mut idents),
            wire: name.to_string(),
            location,
            ty,
            required: location == ParamLocation::Path
                || p.get("required").and_then(Value::as_bool).unwrap_or(false),
            default: plain.get("default").cloned(),
            explode: p
                .get("explode")
                .and_then(Value::as_bool)
                .unwrap_or(style_form),
            deep_object: str_field(&p, "style") == Some("deepObject"),
            constraints: c,
            doc: str_field(&p, "description").map(str::to_string),
            route_name: name.to_string(),
            affix: Default::default(),
        });
    }
    params
}

fn is_json(media: &str) -> bool {
    let media = media.split(';').next().unwrap_or_default().trim();
    media == "application/json" || media.ends_with("+json") || media == "*/*"
}

/// Turns the properties a multipart `encoding` gives a file's content type into files
/// (`Ty::Upload`, or an array of them), where their schema left them untyped or text.
fn files_from_encoding(l: &mut Lowerer, ty: &Ty, content: &Value) {
    let Some(Value::Object(encoding)) = content.get("encoding") else {
        return;
    };
    let files: Vec<&String> = encoding
        .iter()
        .filter(|(_, e)| {
            e.get("contentType")
                .and_then(Value::as_str)
                .is_some_and(|types| {
                    types.split(',').all(|t| {
                        let t = t
                            .split(';')
                            .next()
                            .unwrap_or_default()
                            .trim()
                            .to_ascii_lowercase();
                        !(t == "application/json" || t.ends_with("+json") || t.starts_with("text/"))
                    })
                })
        })
        .map(|(name, _)| name)
        .collect();
    if files.is_empty() {
        return;
    }
    let Ty::Named(name) = crate::emit_models::resolve(ty, &l.models).clone() else {
        return;
    };
    let Some(ModelKind::Struct { fields, .. }) = l.models.get_mut(&name).map(|m| &mut m.kind)
    else {
        return;
    };
    for field in fields.iter_mut().filter(|f| files.contains(&&f.wire)) {
        field.ty = match &field.ty {
            Ty::Json | Ty::String => Ty::Upload,
            Ty::Vec(item) if matches!(**item, Ty::Json | Ty::String) => {
                Ty::Vec(Box::new(Ty::Upload))
            }
            other => other.clone(),
        };
        // A file has no text to check.
        if field.ty != Ty::String {
            field.constraints.min_length = None;
            field.constraints.max_length = None;
            field.constraints.patterns.clear();
        }
    }
}

/// A media type crabspec decodes into the body's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Structured {
    Json,
    Form,
    Multipart,
    Xml,
}

fn structured_media(media: &str) -> Option<Structured> {
    let bare = media.split(';').next().unwrap_or_default().trim();
    if is_json(media) {
        Some(Structured::Json)
    } else if bare.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
        Some(Structured::Form)
    } else if bare.eq_ignore_ascii_case("multipart/form-data") {
        Some(Structured::Multipart)
    } else if is_xml(bare) {
        Some(Structured::Xml)
    } else {
        None
    }
}

/// A `text/*` media type read as a `String`: not XML (typed from its schema) and not an
/// event stream (read as it arrives).
fn is_text(media: &str) -> bool {
    let bare = media
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    bare.starts_with("text/") && bare != "text/event-stream" && !is_xml(&bare)
}

/// The constraints a text body's schema puts on the string (`minLength`, `maxLength`,
/// `pattern`, a format) and the values its `enum` or `const` allows; none unless the schema
/// is a string.
fn text_constraints(l: &Lowerer, content: &Value) -> (Constraints, Vec<String>) {
    let none = (Constraints::default(), Vec::new());
    let Some(schema) = content.get("schema") else {
        return none;
    };
    // What the text is, following `$ref`s and `allOf: [{$ref}]` wrappers: a string, or
    // (OpenAPI 3.1) only string values with no other type. (`type: [string]` is `string`,
    // and `null` is stripped, as everywhere else.)
    let (schema, _) = strip_null(schema);
    let mut types = Vec::new();
    // Every `enum`/`const` on the way applies: the values are those all of them allow.
    let mut values: Option<Vec<String>> = None;
    // Every schema reached through a `$ref` or an `allOf: [{$ref}]` member, each once.
    let mut pending = vec![schema.clone()];
    let mut seen = HashSet::new();
    while let Some(current) = pending.pop() {
        if let Some(ty) = current.get("type").and_then(Value::as_str) {
            types.push(ty.to_string());
        }
        let here = match (current.get("const"), current.get("enum")) {
            (Some(Value::String(one)), _) => Some(vec![one.clone()]),
            (_, Some(Value::Array(all))) if all.iter().all(Value::is_string) => Some(
                all.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect(),
            ),
            _ => None,
        };
        if let Some(here) = here {
            values = Some(match values {
                Some(before) => before.into_iter().filter(|v| here.contains(v)).collect(),
                None => here,
            });
        }
        let targets = [get_ref(&current), single_ref_wrapper(&current)];
        for target in targets.into_iter().flatten().filter_map(ref_pointer) {
            if seen.insert(target.to_string()) {
                pending.push(strip_null(l.resolve(target)).0);
            }
        }
    }
    let values = values.unwrap_or_default();
    let string = types.iter().any(|t| t == "string") || (types.is_empty() && !values.is_empty());
    if !string {
        return none;
    }
    // The text's checks, with those of what it references, as for any other value (a format
    // is checked on the text: it stays a `String`).
    (l.full_constraints(&schema, &mut Vec::new()), values)
}

fn is_xml(bare: &str) -> bool {
    let bare = bare.to_ascii_lowercase();
    bare == "application/xml" || bare == "text/xml" || bare.ends_with("+xml")
}

fn pick_content(content: &serde_json::Map<String, Value>) -> Option<(&String, &Value)> {
    content
        .iter()
        .find(|(media, _)| is_json(media))
        .or_else(|| content.iter().next())
}

/// Parameters and headers are text: an array of them can't hold `null` items. Nullable items
/// (`Option<T>`, see `Ty::Nullable`) are read as plain items instead, with a warning.
fn no_files(ty: Ty, models: &Models) -> Ty {
    fn has(ty: &Ty, models: &Models) -> bool {
        match crate::emit_models::resolve(ty, models) {
            Ty::Upload => true,
            Ty::Vec(inner) | Ty::Map(inner) | Ty::Nullable(inner) => has(inner, models),
            _ => false,
        }
    }
    if !has(&ty, models) {
        return ty;
    }
    match crate::emit_models::resolve(&ty, models).clone() {
        Ty::Upload => Ty::String,
        Ty::Vec(inner) => Ty::Vec(Box::new(no_files(*inner, models))),
        Ty::Map(inner) => Ty::Map(Box::new(no_files(*inner, models))),
        Ty::Nullable(inner) => Ty::Nullable(Box::new(no_files(*inner, models))),
        other => other,
    }
}

fn non_null_items(l: &mut Lowerer, ty: Ty, what: &str, ptr: &str) -> Ty {
    // Parameters and headers are text: a `format: binary` one is a string.
    let ty = no_files(ty, &l.models);
    match crate::emit_models::resolve(&ty, &l.models) {
        Ty::Vec(item) => match item.as_ref() {
            Ty::Nullable(inner) => {
                let inner = inner.as_ref().clone();
                l.warn_once(
                    crate::diagnostics::Diagnostic::new(
                        "array-nullable-items",
                        crate::diagnostics::Impact::RejectsValidInput,
                        format!("{what}: nullable array items aren't supported in parameters and headers; an empty or `null` item is rejected"),
                    )
                    .at(ptr),
                );
                Ty::Vec(Box::new(inner))
            }
            _ => ty,
        },
        _ => ty,
    }
}

fn lower_body(
    l: &mut Lowerer,
    doc: &Value,
    op: &Value,
    body: &Value,
    op_ptr: &str,
    type_prefix: &str,
) -> RequestBody {
    let body_ptr = ref_or(body, format!("{op_ptr}/requestBody"));
    let raw_body = body;
    let body = deref(doc, body);
    let required = body
        .get("required")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut constraints = Constraints::default();
    let mut text_values = Vec::new();
    let mut media = BodyMedia::default();
    let mut xml_media: Option<String> = None;
    let mut xml = XmlInfo::default();
    let empty = serde_json::Map::new();
    let content = body
        .get("content")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    // The structured media types, JSON first, then forms, then multipart: the first one's
    // schema types the body, and the others are accepted where they repeat it.
    let mut structured: Vec<(&String, &Value, Structured)> = content
        .iter()
        .filter_map(|(media, c)| structured_media(media).map(|kind| (media, c, kind)))
        .collect();
    structured.sort_by_key(|(_, _, kind)| *kind);
    let kind = match structured.first() {
        Some(&(primary, primary_content, _)) => {
            let schema = primary_content
                .get("schema")
                .cloned()
                .unwrap_or(Value::Bool(true));
            let ptr = format!("{body_ptr}/content/{}/schema", escape(primary));
            let name = component_name(&body_ptr, "/components/requestBodies/")
                .unwrap_or_else(|| format!("{type_prefix}Body"));
            let (ty, _, c) = l.ty_of(&schema, &ptr, &name, Dir::Write);
            constraints = c;
            xml = l.xml_info(&schema, true);
            // A multipart `encoding` with a file's content type (`*/*`, `image/png`; not JSON or
            // text) makes the property a file, whatever its schema says (TypeSpec writes
            // `HttpPart<File>` as `{}` with `contentType: '*/*'`).
            for (_, content, kind) in &structured {
                if *kind == Structured::Multipart
                    && content.get("schema").cloned().unwrap_or(Value::Bool(true)) == schema
                {
                    files_from_encoding(l, &ty, content);
                }
            }
            for (other, other_content, kind) in &structured {
                let other_schema = other_content
                    .get("schema")
                    .cloned()
                    .unwrap_or(Value::Bool(true));
                if other_schema != schema && *kind == Structured::Json {
                    // Every JSON media type is read as JSON: with the first one's schema.
                    l.warnings.push(
                        crate::diagnostics::Diagnostic::new(
                            "media-type-ignored",
                            crate::diagnostics::Impact::IgnoredConstraint,
                            format!("{type_prefix}: the `{other}` request body has another schema than `{primary}`; it is read with `{primary}`'s schema"),
                        )
                        .at(format!("{body_ptr}/content/{}", escape(other))),
                    );
                    continue;
                }
                if other_schema != schema {
                    l.warnings.push(
                        crate::diagnostics::Diagnostic::new(
                            "media-type-ignored",
                            crate::diagnostics::Impact::RejectsValidInput,
                            format!("{type_prefix}: the `{other}` request body has another schema than `{primary}`; only bodies with `{primary}`'s schema are accepted, so `{other}` is answered with `415`"),
                        )
                        .at(format!("{body_ptr}/content/{}", escape(other))),
                    );
                    continue;
                }
                match kind {
                    Structured::Json => media.json = true,
                    Structured::Form => media.form = true,
                    Structured::Multipart => media.multipart = true,
                    Structured::Xml => {
                        media.xml = true;
                        xml_media.get_or_insert_with(|| {
                            other
                                .split(';')
                                .next()
                                .unwrap_or_default()
                                .trim()
                                .to_string()
                        });
                    }
                }
            }
            for other in content.keys() {
                if structured_media(other).is_none() {
                    l.warnings.push(
                        crate::diagnostics::Diagnostic::new(
                            "media-type-ignored",
                            crate::diagnostics::Impact::RejectsValidInput,
                            format!("{type_prefix}: `{other}` request bodies aren't supported beside `{primary}`, and are answered with `415`"),
                        )
                        .at(format!("{body_ptr}/content/{}", escape(other))),
                    );
                }
            }
            BodyKind::Json(ty)
        }
        None => {
            // A concrete text type types the body before a range like `text/*`.
            let wildcard = |m: &str| {
                m.split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .ends_with("/*")
            };
            let first_text = content
                .iter()
                .filter(|(m, _)| is_text(m))
                .min_by_key(|(m, _)| wildcard(m));
            match content.iter().next() {
                Some((first, _)) if is_text(first) => {
                    let (media, text) = first_text.expect("a text media type");
                    (constraints, text_values) = text_constraints(l, text);
                    // Every text media type with the same schema is accepted; a range only
                    // when no text type has another schema, which the range would let through.
                    let differs = |c: &Value| c.get("schema") != text.get("schema");
                    let others = content.iter().any(|(m, c)| is_text(m) && differs(c));
                    let mut medias = Vec::new();
                    for (m, c) in content.iter().filter(|(m, _)| is_text(m)) {
                        if differs(c) || (others && wildcard(m)) {
                            l.warnings.push(
                                crate::diagnostics::Diagnostic::new(
                                    "media-type-ignored",
                                    crate::diagnostics::Impact::RejectsValidInput,
                                    format!("{type_prefix}: the `{m}` request body has another schema than `{media}`, or would accept text of another schema; only `{media}`'s are accepted, so `{m}` is answered with `415`"),
                                )
                                .at(format!("{body_ptr}/content/{}", escape(m))),
                            );
                        } else {
                            medias.push(m.clone());
                        }
                    }
                    BodyKind::Text(medias)
                }
                Some((media, _)) => {
                    // Raw bytes on purpose: `x-crabspec-raw: true`, or an upload mode.
                    // The request body's own marker wins over the operation's, as for uploads.
                    let body_value = deref(doc, raw_body);
                    let effective = |key: &str| body_value.get(key).or_else(|| op.get(key));
                    let marked = effective(RAW_EXTENSION) == Some(&Value::Bool(true))
                        || matches!(
                            effective(UPLOAD_EXTENSION).and_then(Value::as_str),
                            Some("disk" | "stream")
                        );
                    if !marked {
                        l.warnings.push(
                            crate::diagnostics::Diagnostic::new(
                                "raw-request-body",
                                crate::diagnostics::Impact::LostType,
                                format!("{type_prefix}: `{media}` request body is passed through as raw bytes"),
                            )
                            .at(body_ptr.as_str()),
                        );
                    }
                    BodyKind::Raw(media.clone())
                }
                None => BodyKind::Raw("application/octet-stream".into()),
            }
        }
    };
    let mut body = RequestBody {
        kind,
        text_values,
        media,
        xml_media,
        xml,
        required,
        constraints,
        disk_uploads: false,
        stream_uploads: false,
    };
    // `x-crabspec-upload` on the request body, else on the operation.
    let (upload, upload_ptr) = match (
        deref(doc, raw_body).get(UPLOAD_EXTENSION),
        op.get(UPLOAD_EXTENSION),
    ) {
        (Some(v), _) => (Some(v), format!("{body_ptr}/{UPLOAD_EXTENSION}")),
        (None, Some(v)) => (Some(v), format!("{op_ptr}/{UPLOAD_EXTENSION}")),
        (None, None) => (None, String::new()),
    };
    match upload.map(|v| v.as_str()) {
        None | Some(Some("memory")) => {}
        Some(Some(mode @ ("disk" | "stream"))) => {
            body.disk_uploads = mode == "disk";
            body.stream_uploads = mode == "stream";
            if !body.saves_to_disk() && !body.streams() && !body.raw_upload() {
                l.warnings.push(
                    crate::diagnostics::Diagnostic::new(
                        "upload-mode",
                        crate::diagnostics::Impact::Other,
                        format!("{type_prefix}: `{UPLOAD_EXTENSION}: {mode}` applies to a raw body (such as `application/octet-stream`) or a `multipart/form-data` body of properties ({}), which this operation doesn't have; it is ignored", if mode == "stream" { "required, and the only media type" } else { "beside other media types or not" }),
                    )
                    .at(upload_ptr.as_str()),
                );
            }
        }
        Some(_) => l.warnings.push(
            crate::diagnostics::Diagnostic::new(
                "upload-mode",
                crate::diagnostics::Impact::Other,
                format!("{type_prefix}: `{UPLOAD_EXTENSION}` is `memory`, `disk` or `stream`; another value is ignored"),
            )
            .at(upload_ptr.as_str()),
        ),
    }
    body
}

/// Where a multipart body's files, or a raw body, go: `memory` (the default), `disk` or
/// `stream`.
const UPLOAD_EXTENSION: &str = "x-crabspec-upload";
/// `true` on a request body (or its operation): a raw body is meant as bytes, not a
/// lost type.
const RAW_EXTENSION: &str = "x-crabspec-raw";

fn lower_responses(
    l: &mut Lowerer,
    doc: &Value,
    op: &Value,
    op_ptr: &str,
    type_prefix: &str,
    head: bool,
) -> Vec<Response> {
    let mut variants = HashSet::new();
    let mut out = Vec::new();
    let empty = serde_json::Map::new();
    let responses = op
        .get("responses")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    for (key, response) in responses {
        let resp_ptr = ref_or(response, format!("{op_ptr}/responses/{}", escape(key)));
        let response = deref(doc, response);
        let status = if key == "default" {
            Status::Default
        } else if let Ok(code) = key.parse::<u16>() {
            Status::Code(code)
        } else if key.len() == 3 && key[1..].eq_ignore_ascii_case("xx") {
            Status::Range(key[..1].parse().unwrap_or(5))
        } else {
            l.warnings.push(
                crate::diagnostics::Diagnostic::new(
                    "response-key-unrecognised",
                    crate::diagnostics::Impact::IgnoredConstraint,
                    format!("{type_prefix}: unrecognised response key `{key}`; skipped"),
                )
                .at(resp_ptr.as_str()),
            );
            continue;
        };
        let variant = unique(&status_variant(key), &mut variants);

        let mut constraints = Constraints::default();
        let mut xml = XmlInfo::default();
        let content_map = response.get("content").and_then(Value::as_object);
        // An XML representation: alone, or beside JSON with the same schema.
        let xml_entry = content_map.and_then(|c| {
            c.iter().find(|(m, c)| {
                is_xml(m.split(';').next().unwrap_or_default().trim()) && c.get("schema").is_some()
            })
        });
        let json_entry = content_map.and_then(|c| c.iter().find(|(m, _)| is_json(m)));
        let xml_media = match (json_entry, xml_entry) {
            (Some((_, j)), Some((m, x))) if j.get("schema") == x.get("schema") => Some(m.clone()),
            (None, Some((m, _))) => Some(m.clone()),
            _ => None,
        };
        let json = json_entry.is_some();
        let body = content_map
            .and_then(|c| match (json_entry, xml_entry) {
                (None, Some(entry)) => Some(entry),
                _ => pick_content(c),
            })
            .map(|(media, content)| {
                if is_json(media) || xml_media.as_deref() == Some(media.as_str()) {
                    let schema = content.get("schema").cloned().unwrap_or(Value::Bool(true));
                    let ptr = format!("{resp_ptr}/content/{}/schema", escape(media));
                    // A shared `components/responses/X` is named `X`, not after whichever
                    // operation happens to use it first.
                    let name = component_name(&resp_ptr, "/components/responses/")
                        .unwrap_or_else(|| format!("{type_prefix}{variant}Body"));
                    let (ty, _, c) = l.ty_of(&schema, &ptr, &name, Dir::Read);
                    constraints = c;
                    xml = l.xml_info(&schema, true);
                    BodyKind::Json(ty)
                } else if is_text(media) {
                    // Every text type listed, so a concrete one is sent before a range.
                    let medias = content_map
                        .into_iter()
                        .flatten()
                        .filter(|(m, _)| is_text(m))
                        .map(|(m, _)| m.clone())
                        .collect();
                    BodyKind::Text(medias)
                } else {
                    BodyKind::Raw(media.clone())
                }
            });

        let mut idents: HashSet<String> = ["body".to_string(), "status".to_string()]
            .into_iter()
            .collect();
        let mut headers = Vec::new();
        if let Some(Value::Object(hs)) = response.get("headers") {
            for (name, header) in hs {
                if name.eq_ignore_ascii_case("content-type") {
                    continue;
                }
                // HTTP header names are tokens (RFC 9110). Anything else would panic when the
                // response is built.
                let token = !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
                if !token {
                    l.warnings.push(crate::diagnostics::Diagnostic::new("response-header-invalid", crate::diagnostics::Impact::IgnoredConstraint, format!(
                        "{type_prefix}: response header `{name}` isn't a valid HTTP header name; skipped"
                    )).at(format!("{resp_ptr}/headers/{}", escape(name))));
                    continue;
                }
                let header_ptr = ref_or(header, format!("{resp_ptr}/headers/{}", escape(name)));
                let header = deref(doc, header);
                let schema = header
                    .get("schema")
                    .cloned()
                    .unwrap_or(Value::Object(Default::default()));
                let (ty, _, _) = l.ty_of(
                    &schema,
                    &format!("{header_ptr}/schema"),
                    &format!("{type_prefix}{}", pascal(name)),
                    Dir::Read,
                );
                let ty = non_null_items(
                    l,
                    ty,
                    &format!("{type_prefix}: response header `{name}`"),
                    &header_ptr,
                );
                headers.push(ResponseHeader {
                    ident: unique(&snake(name), &mut idents),
                    wire: name.to_lowercase(),
                    ty,
                    required: header
                        .get("required")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                });
            }
        }
        // A raw body whose media type is a range (`image/*`) or one of several: the handler
        // names the type it sends, in a required `content_type` (a `Content-Type` header).
        // (Not for `HEAD`, whose responses have no body.)
        if let Some(BodyKind::Raw(media)) = &body
            && !crate::is_event_stream(media)
            && !head
        {
            let raw_types = content_map
                .into_iter()
                .flatten()
                .filter(|(m, _)| {
                    !is_json(m)
                        && !is_text(m)
                        && !is_xml(m.split(';').next().unwrap_or_default().trim())
                })
                .count();
            let essence = media.split(';').next().unwrap_or_default();
            if essence.contains('*') || raw_types > 1 {
                headers.push(ResponseHeader {
                    ident: unique("content_type", &mut idents),
                    wire: "content-type".into(),
                    ty: Ty::String,
                    required: true,
                });
                l.warnings.push(
                    crate::diagnostics::Diagnostic::new(
                        "response-content-type",
                        crate::diagnostics::Impact::Other,
                        format!("{type_prefix}: the `{key}` response's media type is chosen at run time (`{media}`{}); the handler sets it in the response's `content_type`", if raw_types > 1 { " or another" } else { "" }),
                    )
                    .at(format!("{resp_ptr}/content")),
                );
            }
        }
        let xml_media = xml_media.filter(|_| matches!(body, Some(BodyKind::Json(_))));
        // OpenAPI 3.2: an event stream's `itemSchema` describes each event; its `data` typed
        // as JSON gives the events a type.
        let event_data = match &body {
            Some(BodyKind::Raw(media)) if crate::is_event_stream(media) => {
                let content = content_map
                    .and_then(|c| c.get(media))
                    .unwrap_or(&Value::Null);
                let ptr = format!("{resp_ptr}/content/{}/itemSchema", escape(media));
                event_data_type(
                    l,
                    doc,
                    content,
                    &ptr,
                    &format!("{type_prefix}{variant}Event"),
                )
            }
            _ => None,
        };
        out.push(Response {
            variant,
            status,
            body,
            constraints,
            json,
            xml_media,
            xml,
            headers,
            doc: str_field(response, "description").map(str::to_string),
            event_data,
        });
    }
    if out.is_empty() {
        // Without a variant the handler could only fail. Let it answer anything instead.
        l.warnings.push(crate::diagnostics::Diagnostic::new("responses-missing", crate::diagnostics::Impact::LostType, format!(
            "{type_prefix}: the spec describes no responses; the handler answers with a raw status and body"
        )).at(format!("{op_ptr}/responses")));
        out.push(Response {
            variant: "Other".into(),
            status: Status::Default,
            body: Some(BodyKind::Raw("*/*".into())),
            constraints: Constraints::default(),
            json: false,
            xml_media: None,
            xml: XmlInfo::default(),
            headers: Vec::new(),
            doc: Some("The spec describes no responses: any status, any body.".into()),
            event_data: None,
        });
    }
    out
}

/// The type of an event stream's data, from its `itemSchema` (OpenAPI 3.2): the `data`
/// property's `contentSchema`, when `contentMediaType` says it's JSON.
fn event_data_type(
    l: &mut Lowerer,
    doc: &Value,
    content: &Value,
    ptr: &str,
    name: &str,
) -> Option<Ty> {
    let item = deref(doc, content.get("itemSchema")?);
    let data = deref(doc, item.get("properties")?.get("data")?);
    let media = data.get("contentMediaType")?.as_str()?;
    if !is_json(media) || data.get("contentEncoding").is_some() {
        return None;
    }
    let schema = data.get("contentSchema")?;
    let (ty, nullable, _) = l.ty_of(
        schema,
        &format!("{ptr}/properties/data/contentSchema"),
        name,
        Dir::Read,
    );
    Some(if nullable {
        Ty::Nullable(Box::new(ty))
    } else {
        ty
    })
}

/// One segment of a path, as the router will see it.
enum Segment {
    Literal(String),
    /// A parameter, with the literal text around it in its segment (`{sid}.json`).
    Param {
        wire: String,
        prefix: String,
        suffix: String,
    },
}

/// Makes every operation's path routable by axum, whose router (matchit) requires:
/// - one parameter name per position under the same prefix (`/a/{id}` and `/a/{digest}`
///   can't both be registered). Captures keep the spec's names (`/pets/{petId}`), so
///   `MatchedPath` and tracing show the spec's route; only a position where routes disagree
///   is renamed after the position (`/a/{p1}`), for every route through it;
/// - parameters that fill a whole segment, so `/calls/{sid}.json` is routed as `/calls/{sid}`
///   and the `.json` is checked and stripped when the parameter is read.
///
/// `#fragment`s are dropped (browsers never send them). Whatever axum still can't route
/// (several parameters in one segment, two operations on the same route and method, any
/// other conflict) is skipped with a warning, so the generated router never panics.
pub fn normalize_routes(
    ops: &mut Vec<Operation>,
    warnings: &mut Vec<crate::diagnostics::Diagnostic>,
) {
    // 1. Split each path into segments; drop what can't be routed at all.
    let mut parsed: Vec<(Operation, String, Vec<Segment>)> = Vec::with_capacity(ops.len());
    'ops: for op in ops.drain(..) {
        let label = format!("{} {}", op.http_method.to_uppercase(), op.path);
        let mut path = op.path.clone();
        if let Some(at) = path.find('#') {
            warnings.push(
                crate::diagnostics::Diagnostic::new(
                    "path-fragment",
                    crate::diagnostics::Impact::Other,
                    format!(
                        "{label}: `{}` is a fragment, which clients never send; routed without it",
                        &path[at..]
                    ),
                )
                .at(format!(
                    "/paths/{}/{}",
                    crate::spec::escape(&op.path),
                    op.http_method
                )),
            );
            path.truncate(at);
        }
        let mut segments = Vec::new();
        let mut seen = HashSet::new();
        for segment in path.trim_start_matches('/').split('/') {
            match segment.matches('{').count() {
                0 => segments.push(Segment::Literal(segment.to_string())),
                1 => {
                    let (Some(open), Some(close)) = (segment.find('{'), segment.find('}')) else {
                        warnings.push(
                            crate::diagnostics::Diagnostic::new(
                                "path-segment-malformed",
                                crate::diagnostics::Impact::SkippedOperation,
                                format!(
                                    "{label}: malformed path segment `{segment}`; operation skipped"
                                ),
                            )
                            .at(format!(
                                "/paths/{}/{}",
                                crate::spec::escape(&op.path),
                                op.http_method
                            )),
                        );
                        continue 'ops;
                    };
                    let name = &segment[open + 1..close.max(open + 1)];
                    if close < open || name.is_empty() || name.starts_with('*') {
                        warnings.push(
                            crate::diagnostics::Diagnostic::new(
                                "path-segment-malformed",
                                crate::diagnostics::Impact::SkippedOperation,
                                format!(
                                    "{label}: malformed path segment `{segment}`; operation skipped"
                                ),
                            )
                            .at(format!(
                                "/paths/{}/{}",
                                crate::spec::escape(&op.path),
                                op.http_method
                            )),
                        );
                        continue 'ops;
                    }
                    if !seen.insert(name.to_string()) {
                        warnings.push(crate::diagnostics::Diagnostic::new("path-parameter-duplicate", crate::diagnostics::Impact::SkippedOperation, format!(
                            "{label}: path parameter `{name}` appears twice; operation skipped"
                        )).at(format!("/paths/{}/{}", crate::spec::escape(&op.path), op.http_method)));
                        continue 'ops;
                    }
                    segments.push(Segment::Param {
                        wire: name.to_string(),
                        prefix: segment[..open].to_string(),
                        suffix: segment[close + 1..].to_string(),
                    });
                }
                _ => {
                    warnings.push(crate::diagnostics::Diagnostic::new("path-segment-multiple-parameters", crate::diagnostics::Impact::SkippedOperation, format!(
                        "{label}: path segment `{segment}` has several parameters, which axum can't route; operation skipped"
                    )).at(format!("/paths/{}/{}", crate::spec::escape(&op.path), op.http_method)));
                    continue 'ops;
                }
            }
        }
        parsed.push((op, label, segments));
    }

    // 2. Name every parameter position. A position is the route up to it, with parameters
    // abstracted (`/things/{}`): routes through the same position share a node in matchit's
    // tree, so they must agree on its name. Where they do, the spec's name is kept; where
    // they don't, the position is named after its index (`p1`) in every route through it.
    let position_key = |segments: &[Segment], at: usize| -> String {
        let mut key = String::new();
        for segment in &segments[..at] {
            key.push('/');
            match segment {
                Segment::Literal(text) => key.push_str(text),
                Segment::Param { .. } => key.push_str("{}"),
            }
        }
        key
    };
    let mut spec_names: HashMap<String, Vec<String>> = HashMap::new();
    for (_, _, segments) in &parsed {
        for (at, segment) in segments.iter().enumerate() {
            if let Segment::Param { wire, .. } = segment {
                let names = spec_names.entry(position_key(segments, at)).or_default();
                if !names.contains(wire) {
                    names.push(wire.clone());
                }
            }
        }
    }
    let mut names: HashMap<String, String> = spec_names
        .iter()
        .filter(|(_, names)| names.len() == 1)
        .map(|(key, names)| (key.clone(), names[0].clone()))
        .collect();
    // A positional name must not collide with a spec name kept elsewhere in the same route
    // (`/a/{x}`, `/a/{y}/b/{p1}`): add underscores until it doesn't. Positional names can't
    // collide with each other, as their positions differ.
    let mut conflicting: Vec<(&String, usize)> = spec_names
        .iter()
        .filter(|(_, names)| names.len() > 1)
        .map(|(key, _)| (key, key.matches('/').count()))
        .collect();
    conflicting.sort();
    for (key, position) in conflicting {
        let mut taken = HashSet::new();
        for (_, _, segments) in &parsed {
            let passes = segments.iter().enumerate().any(|(at, s)| {
                matches!(s, Segment::Param { .. }) && &position_key(segments, at) == key
            });
            if passes {
                for at in 0..segments.len() {
                    if let Some(name) = names.get(&position_key(segments, at)) {
                        taken.insert(name.clone());
                    }
                }
            }
        }
        let mut name = format!("p{position}");
        while taken.contains(&name) {
            name.push('_');
        }
        names.insert(key.clone(), name);
    }

    // 3. Register the routes, checking each with matchit, as axum will.
    let mut router: matchit::Router<()> = matchit::Router::new();
    let mut registered: HashMap<String, HashSet<String>> = HashMap::new();
    let mut kept = Vec::with_capacity(parsed.len());
    for (mut op, label, segments) in parsed {
        // wire name -> (route name, prefix, suffix)
        let mut found: HashMap<String, (String, String, String)> = HashMap::new();
        let mut rendered = Vec::with_capacity(segments.len());
        for (at, segment) in segments.iter().enumerate() {
            match segment {
                Segment::Literal(text) => rendered.push(text.clone()),
                Segment::Param {
                    wire,
                    prefix,
                    suffix,
                } => {
                    let name = names[&position_key(&segments, at)].clone();
                    rendered.push(format!("{{{name}}}"));
                    found.insert(wire.clone(), (name, prefix.clone(), suffix.clone()));
                }
            }
        }
        let route = format!("/{}", rendered.join("/"));
        let methods = registered.entry(route.clone()).or_default();
        if methods.contains(&op.http_method) {
            warnings.push(crate::diagnostics::Diagnostic::new("route-conflict", crate::diagnostics::Impact::SkippedOperation, format!(
                "{label}: routes the same as another {} operation (`{route}`); operation skipped",
                op.http_method.to_uppercase()
            )).at(format!("/paths/{}/{}", crate::spec::escape(&op.path), op.http_method)));
            continue;
        }
        if methods.is_empty()
            && let Err(e) = router.insert(route.as_str(), ())
        {
            warnings.push(
                crate::diagnostics::Diagnostic::new(
                    "route-invalid",
                    crate::diagnostics::Impact::SkippedOperation,
                    format!("{label}: axum can't route `{route}` ({e}); operation skipped"),
                )
                .at(format!(
                    "/paths/{}/{}",
                    crate::spec::escape(&op.path),
                    op.http_method
                )),
            );
            continue;
        }
        methods.insert(op.http_method.clone());
        op.params.retain(|p| {
            if p.location != ParamLocation::Path || found.contains_key(&p.wire) {
                return true;
            }
            warnings.push(
                crate::diagnostics::Diagnostic::new(
                    "path-parameter-not-in-path",
                    crate::diagnostics::Impact::Other,
                    format!(
                        "{label}: path parameter `{}` isn't in the path; ignored",
                        p.wire
                    ),
                )
                .at(format!(
                    "/paths/{}/{}",
                    crate::spec::escape(&op.path),
                    op.http_method
                )),
            );
            false
        });
        for p in op
            .params
            .iter_mut()
            .filter(|p| p.location == ParamLocation::Path)
        {
            let (name, prefix, suffix) = found[&p.wire].clone();
            p.route_name = name;
            p.affix = (prefix, suffix);
        }
        for name in segments.iter().filter_map(|s| match s {
            Segment::Param { wire, .. } => Some(wire),
            Segment::Literal(_) => None,
        }) {
            if !op
                .params
                .iter()
                .any(|p| p.location == ParamLocation::Path && &p.wire == name)
            {
                warnings.push(crate::diagnostics::Diagnostic::new("path-parameter-missing", crate::diagnostics::Impact::Other, format!(
                    "{label}: `{{{name}}}` has no matching path parameter; its value is ignored"
                )).at(format!("/paths/{}/{}", crate::spec::escape(&op.path), op.http_method)));
            }
        }
        op.route = route;
        kept.push(op);
    }
    *ops = kept;
}

#[cfg(test)]
mod tests {
    use crate::ir::{Api, Operation, ParamLocation};

    fn lower(paths: &str) -> Api {
        let text = format!("openapi: 3.1.0\ninfo: {{title: t, version: '1'}}\npaths:\n{paths}");
        crate::lower(&crate::spec::load(&text).unwrap())
    }

    fn op<'a>(api: &'a Api, id: &str) -> &'a Operation {
        api.operations
            .iter()
            .find(|op| op.operation_id == id)
            .unwrap_or_else(|| panic!("`{id}` was skipped: {:?}", api.warnings))
    }

    fn route_name(op: &Operation, wire: &str) -> String {
        op.params
            .iter()
            .find(|p| p.location == ParamLocation::Path && p.wire == wire)
            .unwrap()
            .route_name
            .clone()
    }

    fn get(path: &str, id: &str, params: &[&str]) -> String {
        let params: Vec<String> = params
            .iter()
            .map(|p| format!("{{name: {p}, in: path, required: true, schema: {{type: string}}}}"))
            .collect();
        format!(
            "  {path}:\n    get:\n      operationId: {id}\n      parameters: [{}]\n      responses: {{\"204\": {{description: ok}}}}\n",
            params.join(", ")
        )
    }

    #[test]
    fn spec_parameter_names_are_kept_when_routable() {
        let api = lower(
            &[
                get("/pets/{petId}", "getPet", &["petId"]),
                get("/pets/{petId}/toys/{toyId}", "getToy", &["petId", "toyId"]),
                get("/calls/{Sid}.json", "fetchCall", &["Sid"]),
            ]
            .concat(),
        );
        assert_eq!(op(&api, "getPet").route, "/pets/{petId}");
        assert_eq!(op(&api, "getToy").route, "/pets/{petId}/toys/{toyId}");
        assert_eq!(route_name(op(&api, "getToy"), "toyId"), "toyId");
        // Text around a parameter is stripped from the route, not from its name.
        assert_eq!(op(&api, "fetchCall").route, "/calls/{Sid}");
        assert_eq!(op(&api, "fetchCall").path, "/calls/{Sid}.json");
    }

    #[test]
    fn only_conflicting_positions_fall_back_to_positional_names() {
        let api = lower(
            &[
                get("/things/{id}", "getThing", &["id"]),
                get("/things/{digest}/blob", "getBlob", &["digest"]),
                get(
                    "/things/{key}/parts/{partId}",
                    "getPart",
                    &["key", "partId"],
                ),
                get("/nested/{id}", "nestedOne", &["id"]),
                get(
                    "/nested/{parent}/children/{id}",
                    "nestedChild",
                    &["parent", "id"],
                ),
                get("/files/{fileId}", "getFile", &["fileId"]),
            ]
            .concat(),
        );
        assert_eq!(op(&api, "getThing").route, "/things/{p1}");
        assert_eq!(op(&api, "getBlob").route, "/things/{p1}/blob");
        // Only position 1 conflicts: `partId` keeps its name.
        assert_eq!(op(&api, "getPart").route, "/things/{p1}/parts/{partId}");
        assert_eq!(route_name(op(&api, "getPart"), "key"), "p1");
        assert_eq!(route_name(op(&api, "getPart"), "partId"), "partId");
        assert_eq!(op(&api, "nestedOne").route, "/nested/{p1}");
        assert_eq!(op(&api, "nestedChild").route, "/nested/{p1}/children/{id}");
        // Unrelated routes are untouched.
        assert_eq!(op(&api, "getFile").route, "/files/{fileId}");
        assert_eq!(api.operations.len(), 6, "{:?}", api.warnings);
    }

    #[test]
    fn positional_names_avoid_spec_names_in_the_same_route() {
        let api = lower(
            &[
                get("/a/{x}", "one", &["x"]),
                get("/a/{w}/b/{p1}", "two", &["w", "p1"]),
            ]
            .concat(),
        );
        assert_eq!(op(&api, "one").route, "/a/{p1_}");
        assert_eq!(op(&api, "two").route, "/a/{p1_}/b/{p1}");
        assert_eq!(route_name(op(&api, "two"), "w"), "p1_");
        assert_eq!(route_name(op(&api, "two"), "p1"), "p1");
    }

    #[test]
    fn same_shape_and_method_is_still_skipped() {
        let api = lower(
            &[
                get("/a/{x}", "one", &["x"]),
                "  /a/{y}:\n    get:\n      operationId: two\n      parameters: [{name: y, in: path, required: true, schema: {type: string}}]\n      responses: {\"204\": {description: ok}}\n    delete:\n      operationId: three\n      parameters: [{name: y, in: path, required: true, schema: {type: string}}]\n      responses: {\"204\": {description: ok}}\n".to_string(),
            ]
            .concat(),
        );
        assert_eq!(op(&api, "one").route, "/a/{p1}");
        assert_eq!(op(&api, "three").route, "/a/{p1}");
        assert!(api.operations.iter().all(|op| op.operation_id != "two"));
        assert!(
            api.warnings
                .iter()
                .any(|w| w.message.contains("routes the same"))
        );
    }
}
