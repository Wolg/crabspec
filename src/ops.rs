//! Operation lowering: OpenAPI paths -> [`Operation`]s.

use std::collections::HashSet;

use serde_json::Value;

use crate::ir::*;
use crate::lower::{Dir, Lowerer};
use crate::naming::{pascal, snake, status_variant, unique};
use crate::spec::{escape, get_ref, ref_pointer, str_field, strip_null};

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
            // Short name first, then the full operation id, then a numbered suffix: a trait
            // can never end up with two methods of the same name.
            let taken = method_names.entry(group.clone()).or_default();
            let short_name = snake(&method_name);
            let method_name = if taken.insert(short_name.clone()) {
                short_name
            } else {
                unique(&snake(&op_id), taken)
            };
            let type_prefix = unique(&pascal(&op_id), &mut prefixes);

            let params = lower_params(l, doc, &shared_params, op, &op_ptr, &item_ptr, &type_prefix);
            let body = op
                .get("requestBody")
                .map(|b| lower_body(l, doc, b, &op_ptr, &type_prefix));
            let responses = lower_responses(l, doc, op, &op_ptr, &type_prefix);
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
                method_name,
                type_prefix,
                http_method: method.to_string(),
                path: path.clone(),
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
                l.warnings.push(format!(
                    "{type_prefix}: parameter `{name}` in {other:?} is not supported yet; skipped"
                ));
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
            constraints: c,
            doc: str_field(&p, "description").map(str::to_string),
        });
    }
    params
}

fn is_json(media: &str) -> bool {
    let media = media.split(';').next().unwrap_or_default().trim();
    media == "application/json" || media.ends_with("+json") || media == "*/*"
}

fn pick_content(content: &serde_json::Map<String, Value>) -> Option<(&String, &Value)> {
    content
        .iter()
        .find(|(media, _)| is_json(media))
        .or_else(|| content.iter().next())
}

fn lower_body(
    l: &mut Lowerer,
    doc: &Value,
    body: &Value,
    op_ptr: &str,
    type_prefix: &str,
) -> RequestBody {
    let body_ptr = ref_or(body, format!("{op_ptr}/requestBody"));
    let body = deref(doc, body);
    let required = body
        .get("required")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let kind = match body
        .get("content")
        .and_then(Value::as_object)
        .and_then(pick_content)
    {
        Some((media, content)) if is_json(media) => {
            let schema = content.get("schema").cloned().unwrap_or(Value::Bool(true));
            let ptr = format!("{body_ptr}/content/{}/schema", escape(media));
            let (ty, _, _) = l.ty_of(&schema, &ptr, &format!("{type_prefix}Body"), Dir::Write);
            BodyKind::Json(ty)
        }
        Some((media, _)) => {
            l.warnings.push(format!(
                "{type_prefix}: `{media}` request body is passed through as raw bytes"
            ));
            BodyKind::Raw(media.clone())
        }
        None => BodyKind::Raw("application/octet-stream".into()),
    };
    RequestBody { kind, required }
}

fn lower_responses(
    l: &mut Lowerer,
    doc: &Value,
    op: &Value,
    op_ptr: &str,
    type_prefix: &str,
) -> Vec<Response> {
    let mut variants = HashSet::new();
    let mut out = Vec::new();
    let Some(responses) = op.get("responses").and_then(Value::as_object) else {
        return out;
    };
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
            l.warnings.push(format!(
                "{type_prefix}: unrecognised response key `{key}`; skipped"
            ));
            continue;
        };
        let variant = unique(&status_variant(key), &mut variants);

        let body = response
            .get("content")
            .and_then(Value::as_object)
            .and_then(pick_content)
            .map(|(media, content)| {
                if is_json(media) {
                    let schema = content.get("schema").cloned().unwrap_or(Value::Bool(true));
                    let ptr = format!("{resp_ptr}/content/{}/schema", escape(media));
                    let (ty, _, _) = l.ty_of(
                        &schema,
                        &ptr,
                        &format!("{type_prefix}{variant}Body"),
                        Dir::Read,
                    );
                    BodyKind::Json(ty)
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
        out.push(Response {
            variant,
            status,
            body,
            headers,
            doc: str_field(response, "description").map(str::to_string),
        });
    }
    out
}
