//! Swagger 2.0 documents, converted to OpenAPI 3.0 when read, so the rest of crabspec sees
//! one format: `definitions` become `components/schemas`, `body` and `formData` parameters a
//! `requestBody` (in each `consumes` media type, or a form or multipart body), responses get
//! `content` per `produces`, `securityDefinitions` become `securitySchemes`, `host` and
//! `basePath` a server, and `$ref`s are rewritten to match.

use serde_json::{Map, Value, json};

/// Whether `doc` is a Swagger 2.0 document.
pub fn is_swagger2(doc: &Value) -> bool {
    doc.get("swagger")
        .and_then(Value::as_str)
        .is_some_and(|v| v.starts_with("2."))
}

/// Rewrites a Swagger 2.0 document in place as OpenAPI 3.0.3.
pub fn convert(doc: &mut Value) {
    let Value::Object(root) = doc else { return };
    let global_consumes = media_list(root.get("consumes"));
    let global_produces = media_list(root.get("produces"));
    let global_params = root
        .remove("parameters")
        .and_then(into_map)
        .unwrap_or_default();

    let mut components = Map::new();
    if let Some(definitions) = root.remove("definitions").and_then(into_map) {
        let schemas: Map<String, Value> = definitions
            .into_iter()
            .map(|(k, mut v)| {
                schema(&mut v);
                (k, v)
            })
            .collect();
        components.insert("schemas".into(), Value::Object(schemas));
    }
    // Shared parameters: `body` and `formData` ones become request bodies.
    let mut parameters = Map::new();
    let mut request_bodies = Map::new();
    for (name, p) in &global_params {
        match p.get("in").and_then(Value::as_str) {
            Some("body") | Some("formData") => {
                request_bodies.insert(
                    name.clone(),
                    request_body(std::slice::from_ref(p), &global_consumes),
                );
            }
            _ => {
                let mut p = p.clone();
                parameter(&mut p);
                parameters.insert(name.clone(), p);
            }
        }
    }
    if !parameters.is_empty() {
        components.insert("parameters".into(), Value::Object(parameters));
    }
    if !request_bodies.is_empty() {
        components.insert("requestBodies".into(), Value::Object(request_bodies));
    }
    let shared_responses = root
        .get("responses")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if let Some(responses) = root.remove("responses").and_then(into_map) {
        let responses: Map<String, Value> = responses
            .into_iter()
            .map(|(k, v)| (k, response(v, &global_produces)))
            .collect();
        components.insert("responses".into(), Value::Object(responses));
    }
    if let Some(schemes) = root.remove("securityDefinitions").and_then(into_map) {
        let schemes: Map<String, Value> = schemes
            .into_iter()
            .map(|(k, v)| (k, security_scheme(v)))
            .collect();
        components.insert("securitySchemes".into(), Value::Object(schemes));
    }

    // Servers.
    let host = root
        .remove("host")
        .and_then(|h| h.as_str().map(str::to_string));
    let base = root
        .remove("basePath")
        .and_then(|b| b.as_str().map(str::to_string))
        .unwrap_or_default();
    let schemes = root
        .remove("schemes")
        .map(|s| media_list(Some(&s)))
        .unwrap_or_default();
    let servers: Vec<Value> = match host {
        Some(host) if schemes.is_empty() => vec![json!({"url": format!("https://{host}{base}")})],
        Some(host) => schemes
            .iter()
            .map(|s| json!({"url": format!("{s}://{host}{base}")}))
            .collect(),
        None if !base.is_empty() => vec![json!({"url": base})],
        None => Vec::new(),
    };
    if !servers.is_empty() {
        root.insert("servers".into(), Value::Array(servers));
    }
    root.remove("consumes");
    root.remove("produces");

    // Operations.
    if let Some(Value::Object(paths)) = root.get_mut("paths") {
        for item in paths.values_mut() {
            let Value::Object(item) = item else { continue };
            let shared: Vec<Value> = item
                .get("parameters")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let (shared_body, shared_rest) = split_body(&shared, &global_params);
            if shared_rest.is_empty() {
                item.remove("parameters");
            } else {
                item.insert("parameters".into(), Value::Array(shared_rest));
            }
            for (method, op) in item.iter_mut() {
                if !matches!(
                    method.as_str(),
                    "get" | "put" | "post" | "delete" | "options" | "head" | "patch"
                ) {
                    continue;
                }
                let Value::Object(op) = op else { continue };
                let own_consumes = op.remove("consumes").map(|c| media_list(Some(&c)));
                let own_produces = op.remove("produces").map(|p| media_list(Some(&p)));
                // Shared bodies and responses were converted with the global media types.
                let shared_media_differ =
                    own_consumes.as_ref().is_some_and(|c| *c != global_consumes);
                let responses_differ = own_produces.as_ref().is_some_and(|p| *p != global_produces);
                let consumes = own_consumes.unwrap_or_else(|| global_consumes.clone());
                let produces = own_produces.unwrap_or_else(|| global_produces.clone());
                let own: Vec<Value> = op
                    .get("parameters")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let (own_body, rest) = split_body(&own, &global_params);
                // The path item's body and form parameters apply, unless the operation redefines
                // them (a body parameter, or a form field of the same name).
                let name_of = |b: &BodyParam| -> (Option<String>, Option<String>) {
                    let p = match b {
                        BodyParam::Inline(p) => Some(p),
                        BodyParam::Ref(name) => global_params.get(name),
                    };
                    let field = |k: &str| {
                        p.and_then(|p| p.get(k))
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    };
                    (field("in"), field("name"))
                };
                let own_has_body = own_body
                    .iter()
                    .any(|b| name_of(b).0.as_deref() == Some("body"));
                let mut body: Vec<BodyParam> = if own_has_body {
                    Vec::new()
                } else {
                    shared_body
                        .iter()
                        .filter(|s| !own_body.iter().any(|o| name_of(o) == name_of(s)))
                        .cloned()
                        .collect()
                };
                if own_has_body
                    || body.iter().any(|b| name_of(b).0.as_deref() == Some("body"))
                        && !own_body.is_empty()
                {
                    body.clear();
                }
                body.extend(own_body);
                if rest.is_empty() {
                    op.remove("parameters");
                } else {
                    op.insert("parameters".into(), Value::Array(rest));
                }
                op.remove("schemes");
                if !body.is_empty() {
                    let body = match body.as_slice() {
                        // A shared body parameter by reference stays a reference, unless the
                        // operation's `consumes` differs from the one it was converted with.
                        [BodyParam::Ref(name)] if !shared_media_differ => {
                            json!({"$ref": format!("#/components/requestBodies/{name}")})
                        }
                        _ => {
                            let params: Vec<Value> = body
                                .iter()
                                .map(|b| match b {
                                    BodyParam::Inline(p) => p.clone(),
                                    BodyParam::Ref(name) => {
                                        global_params.get(name).cloned().unwrap_or(Value::Null)
                                    }
                                })
                                .collect();
                            request_body(&params, &consumes)
                        }
                    };
                    op.insert("requestBody".into(), body);
                }
                if let Some(Value::Object(responses)) = op.get_mut("responses") {
                    for r in responses.values_mut() {
                        // A shared response under another `produces`: inlined with this one's.
                        let shared = r
                            .get("$ref")
                            .and_then(Value::as_str)
                            .and_then(|p| p.strip_prefix("#/responses/"))
                            .and_then(|n| shared_responses.get(n));
                        *r = match shared {
                            Some(shared) if responses_differ => response(shared.clone(), &produces),
                            _ => response(std::mem::take(r), &produces),
                        };
                    }
                }
            }
        }
    }

    // Components a multi-file spec's bundling already added stay; Swagger's join them.
    if let Some(Value::Object(existing)) = root.get_mut("components") {
        for (kind, entries) in components {
            match (existing.get_mut(&kind), entries) {
                (Some(Value::Object(have)), Value::Object(more)) => {
                    for (k, v) in more {
                        have.entry(k).or_insert(v);
                    }
                }
                (_, entries) => {
                    existing.insert(kind, entries);
                }
            }
        }
    } else if !components.is_empty() {
        root.insert("components".into(), Value::Object(components));
    }
    root.remove("swagger");
    root.insert("openapi".into(), json!("3.0.3"));
    rewrite_refs(doc);
}

#[derive(Clone)]
enum BodyParam {
    Inline(Value),
    /// A shared parameter, by name.
    Ref(String),
}

/// Splits parameters into body and form ones (by value or by reference to a shared one) and
/// the rest, converted.
fn split_body(params: &[Value], shared: &Map<String, Value>) -> (Vec<BodyParam>, Vec<Value>) {
    let (mut body, mut rest) = (Vec::new(), Vec::new());
    for p in params {
        if let Some(name) = p
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|r| r.strip_prefix("#/parameters/"))
        {
            match shared
                .get(name)
                .and_then(|s| s.get("in"))
                .and_then(Value::as_str)
            {
                Some("body") | Some("formData") => body.push(BodyParam::Ref(name.to_string())),
                _ => rest.push(p.clone()),
            }
            continue;
        }
        match p.get("in").and_then(Value::as_str) {
            Some("body") | Some("formData") => body.push(BodyParam::Inline(p.clone())),
            _ => {
                let mut p = p.clone();
                parameter(&mut p);
                rest.push(p);
            }
        }
    }
    (body, rest)
}

fn into_map(v: Value) -> Option<Map<String, Value>> {
    match v {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

fn media_list(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// The keywords of a Swagger 2.0 parameter or header that describe its value.
const VALUE_KEYS: &[&str] = &[
    "type",
    "format",
    "items",
    "enum",
    "default",
    "maximum",
    "exclusiveMaximum",
    "minimum",
    "exclusiveMinimum",
    "maxLength",
    "minLength",
    "pattern",
    "maxItems",
    "minItems",
    "uniqueItems",
    "multipleOf",
];

/// Moves a value's keywords into a `schema`.
fn value_schema(map: &mut Map<String, Value>) -> Value {
    let mut s = Map::new();
    for key in VALUE_KEYS {
        if let Some(v) = map.remove(*key) {
            s.insert((*key).to_string(), v);
        }
    }
    let mut s = Value::Object(s);
    schema(&mut s);
    s
}

/// A non-body parameter: its value keywords move into `schema`, `collectionFormat` becomes
/// `style`/`explode`.
fn parameter(p: &mut Value) {
    let Value::Object(map) = p else { return };
    if map.contains_key("$ref") {
        return;
    }
    let location = map
        .get("in")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let format = map
        .remove("collectionFormat")
        .and_then(|f| f.as_str().map(str::to_string));
    let is_array = map.get("type").and_then(Value::as_str) == Some("array");
    let s = value_schema(map);
    map.insert("schema".into(), s);
    if is_array {
        match (format.as_deref().unwrap_or("csv"), location.as_str()) {
            ("multi", _) => {
                map.insert("style".into(), json!("form"));
                map.insert("explode".into(), json!(true));
            }
            ("ssv", "query") => {
                map.insert("style".into(), json!("spaceDelimited"));
                map.insert("explode".into(), json!(false));
            }
            ("pipes", "query") => {
                map.insert("style".into(), json!("pipeDelimited"));
                map.insert("explode".into(), json!(false));
            }
            (_, "query") => {
                map.insert("style".into(), json!("form"));
                map.insert("explode".into(), json!(false));
            }
            _ => {
                map.insert("style".into(), json!("simple"));
            }
        }
    }
}

/// A request body from `body` or `formData` parameters.
fn request_body(params: &[Value], consumes: &[String]) -> Value {
    if let Some(p) = params
        .iter()
        .find(|p| p.get("in").and_then(Value::as_str) == Some("body"))
    {
        let mut s = p.get("schema").cloned().unwrap_or(json!({}));
        schema(&mut s);
        let media: Vec<&String> = consumes.iter().filter(|m| !is_form(m)).collect();
        let content: Map<String, Value> = if media.is_empty() {
            [("application/json".to_string(), json!({"schema": s}))]
                .into_iter()
                .collect()
        } else {
            media
                .into_iter()
                .map(|m| (m.clone(), json!({"schema": s.clone()})))
                .collect()
        };
        let mut body = json!({"content": content, "required": p.get("required").and_then(Value::as_bool).unwrap_or(false)});
        if let Some(d) = p.get("description") {
            body["description"] = d.clone();
        }
        return body;
    }
    // Form parameters: one object, multipart when a file is among them or `consumes` says so.
    let mut properties = Map::new();
    let mut required = Vec::new();
    let mut file = false;
    for p in params {
        let Value::Object(map) = p.clone() else {
            continue;
        };
        let mut map = map;
        let Some(name) = map.get("name").and_then(Value::as_str).map(str::to_string) else {
            continue;
        };
        file |= map.get("type").and_then(Value::as_str) == Some("file");
        if map
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            required.push(json!(name));
        }
        let mut s = value_schema(&mut map);
        if let (Some(d), Value::Object(o)) = (map.get("description"), &mut s) {
            o.insert("description".into(), d.clone());
        }
        properties.insert(name, s);
    }
    let multipart = file
        || consumes
            .iter()
            .any(|m| m.starts_with("multipart/form-data"));
    let media = if multipart {
        "multipart/form-data"
    } else {
        "application/x-www-form-urlencoded"
    };
    let mut object = json!({"type": "object", "properties": properties});
    if !required.is_empty() {
        object["required"] = Value::Array(required.clone());
    }
    json!({"content": {media: {"schema": object}}, "required": !required.is_empty()})
}

fn is_form(media: &str) -> bool {
    media.starts_with("multipart/form-data")
        || media.starts_with("application/x-www-form-urlencoded")
}

/// A response: `schema` becomes `content` per `produces`, headers get a `schema`.
fn response(r: Value, produces: &[String]) -> Value {
    let Value::Object(mut map) = r else { return r };
    if map.contains_key("$ref") {
        return Value::Object(map);
    }
    if let Some(mut s) = map.remove("schema") {
        schema(&mut s);
        let media: Vec<String> = if produces.is_empty() {
            vec!["application/json".into()]
        } else {
            produces.to_vec()
        };
        let content: Map<String, Value> = media
            .into_iter()
            .map(|m| (m, json!({"schema": s.clone()})))
            .collect();
        map.insert("content".into(), Value::Object(content));
    }
    map.remove("examples");
    if let Some(Value::Object(headers)) = map.get_mut("headers") {
        for h in headers.values_mut() {
            if let Value::Object(h) = h {
                h.remove("collectionFormat");
                let s = value_schema(h);
                h.insert("schema".into(), s);
            }
        }
    }
    if !map.contains_key("description") {
        map.insert("description".into(), json!(""));
    }
    Value::Object(map)
}

fn security_scheme(s: Value) -> Value {
    let Value::Object(mut map) = s else { return s };
    match map.get("type").and_then(Value::as_str) {
        Some("basic") => {
            map.insert("type".into(), json!("http"));
            map.insert("scheme".into(), json!("basic"));
        }
        Some("oauth2") => {
            let flow = map
                .remove("flow")
                .and_then(|f| f.as_str().map(str::to_string))
                .unwrap_or_default();
            let mut f = Map::new();
            for key in ["authorizationUrl", "tokenUrl"] {
                if let Some(v) = map.remove(key) {
                    f.insert(key.into(), v);
                }
            }
            f.insert("scopes".into(), map.remove("scopes").unwrap_or(json!({})));
            let name = match flow.as_str() {
                "implicit" => "implicit",
                "password" => "password",
                "application" => "clientCredentials",
                _ => "authorizationCode",
            };
            map.insert("flows".into(), json!({ name: f }));
        }
        _ => {}
    }
    Value::Object(map)
}

/// Swagger 2.0 schema spellings: `type: file`, `x-nullable`, a string `discriminator`.
fn schema(s: &mut Value) {
    let Value::Object(map) = s else { return };
    if map.get("type").and_then(Value::as_str) == Some("file") {
        map.insert("type".into(), json!("string"));
        map.insert("format".into(), json!("binary"));
    }
    if let Some(Value::Bool(true)) = map.remove("x-nullable") {
        map.insert("nullable".into(), json!(true));
    }
    if let Some(Value::String(property)) = map.get("discriminator").cloned() {
        map.insert("discriminator".into(), json!({"propertyName": property}));
    }
    for key in ["items", "additionalProperties", "not"] {
        if let Some(child) = map.get_mut(key) {
            schema(child);
        }
    }
    for key in ["allOf", "anyOf", "oneOf"] {
        if let Some(Value::Array(members)) = map.get_mut(key) {
            members.iter_mut().for_each(schema);
        }
    }
    if let Some(Value::Object(props)) = map.get_mut("properties") {
        props.values_mut().for_each(schema);
    }
}

/// `#/definitions/X` -> `#/components/schemas/X`, and so on, everywhere a `$ref` is.
fn rewrite_refs(v: &mut Value) {
    match v {
        Value::Object(map) => {
            if let Some(Value::String(r)) = map.get_mut("$ref") {
                for (old, new) in [
                    ("#/definitions/", "#/components/schemas/"),
                    ("#/parameters/", "#/components/parameters/"),
                    ("#/responses/", "#/components/responses/"),
                ] {
                    if let Some(rest) = r.strip_prefix(old) {
                        *r = format!("{new}{rest}");
                        break;
                    }
                    if let Some(i) = r.find(old).filter(|_| !r.starts_with('#')) {
                        // `other.yaml#/definitions/X`.
                        *r = format!("{}{new}{}", &r[..i], &r[i + old.len()..]);
                        break;
                    }
                }
            }
            map.values_mut().for_each(rewrite_refs);
        }
        Value::Array(items) => items.iter_mut().for_each(rewrite_refs),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_petstore_converts() {
        let mut doc: Value = serde_yaml_ng_like(
            r##"{
            "swagger": "2.0",
            "info": {"title": "t", "version": "1"},
            "host": "api.example.com", "basePath": "/v1", "schemes": ["https"],
            "consumes": ["application/json"], "produces": ["application/json"],
            "securityDefinitions": {"basic": {"type": "basic"}, "oauth": {"type": "oauth2", "flow": "application", "tokenUrl": "https://t", "scopes": {"read": "r"}}},
            "parameters": {"limit": {"name": "limit", "in": "query", "type": "integer", "maximum": 50}},
            "paths": {
                "/pets": {
                    "get": {"parameters": [{"$ref": "#/parameters/limit"}, {"name": "tags", "in": "query", "type": "array", "items": {"type": "string"}, "collectionFormat": "multi"}],
                            "responses": {"200": {"description": "ok", "schema": {"type": "array", "items": {"$ref": "#/definitions/Pet"}}, "headers": {"X-Total": {"type": "integer"}}}}},
                    "post": {"parameters": [{"name": "pet", "in": "body", "required": true, "schema": {"$ref": "#/definitions/Pet"}}],
                             "responses": {"201": {"description": "created"}}}
                },
                "/pets/{id}/photo": {
                    "post": {"consumes": ["multipart/form-data"],
                             "parameters": [{"name": "id", "in": "path", "required": true, "type": "integer"}, {"name": "file", "in": "formData", "type": "file", "required": true}, {"name": "caption", "in": "formData", "type": "string"}],
                             "responses": {"204": {"description": "ok"}}}
                }
            },
            "definitions": {"Pet": {"type": "object", "required": ["name"], "discriminator": "kind", "properties": {"name": {"type": "string"}, "kind": {"type": "string"}, "tag": {"type": "string", "x-nullable": true}}}}
        }"##,
        );
        convert(&mut doc);
        assert_eq!(doc["openapi"], "3.0.3");
        assert_eq!(doc["servers"][0]["url"], "https://api.example.com/v1");
        assert_eq!(
            doc["components"]["securitySchemes"]["basic"],
            json!({"type": "http", "scheme": "basic"})
        );
        assert_eq!(
            doc["components"]["securitySchemes"]["oauth"]["flows"]["clientCredentials"]["tokenUrl"],
            "https://t"
        );
        assert_eq!(
            doc["components"]["parameters"]["limit"]["schema"],
            json!({"type": "integer", "maximum": 50})
        );
        let get = &doc["paths"]["/pets"]["get"];
        assert_eq!(
            get["parameters"][0]["$ref"],
            "#/components/parameters/limit"
        );
        assert_eq!(get["parameters"][1]["explode"], true);
        assert_eq!(
            get["responses"]["200"]["content"]["application/json"]["schema"]["items"]["$ref"],
            "#/components/schemas/Pet"
        );
        assert_eq!(
            get["responses"]["200"]["headers"]["X-Total"]["schema"]["type"],
            "integer"
        );
        let post = &doc["paths"]["/pets"]["post"];
        assert_eq!(post["requestBody"]["required"], true);
        assert_eq!(
            post["requestBody"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/Pet"
        );
        let photo = &doc["paths"]["/pets/{id}/photo"]["post"]["requestBody"]["content"]["multipart/form-data"]
            ["schema"];
        assert_eq!(
            photo["properties"]["file"],
            json!({"type": "string", "format": "binary"})
        );
        assert_eq!(photo["required"], json!(["file"]));
        let pet = &doc["components"]["schemas"]["Pet"];
        assert_eq!(pet["discriminator"], json!({"propertyName": "kind"}));
        assert_eq!(pet["properties"]["tag"]["nullable"], true);
        assert!(doc.get("definitions").is_none() && doc.get("swagger").is_none());
    }

    #[test]
    fn operation_media_types_and_inherited_form_fields() {
        let mut doc = serde_yaml_ng_like(
            r##"{
            "swagger": "2.0", "info": {"title": "t", "version": "1"},
            "consumes": ["application/json"], "produces": ["application/json"],
            "parameters": {"body": {"name": "body", "in": "body", "schema": {"type": "object"}}},
            "responses": {"Gone": {"description": "gone", "schema": {"type": "string"}}},
            "paths": {
                "/xml": {"post": {"consumes": ["application/xml"], "produces": ["application/xml"],
                    "parameters": [{"$ref": "#/parameters/body"}], "responses": {"410": {"$ref": "#/responses/Gone"}}}},
                "/form": {
                    "parameters": [{"name": "token", "in": "formData", "type": "string", "required": true}],
                    "post": {"consumes": ["application/x-www-form-urlencoded"],
                        "parameters": [{"name": "note", "in": "formData", "type": "string"}], "responses": {"204": {"description": "ok"}}}}
            }
        }"##,
        );
        convert(&mut doc);
        let xml = &doc["paths"]["/xml"]["post"];
        assert!(
            xml["requestBody"]["content"]["application/xml"].is_object(),
            "{xml}"
        );
        assert!(
            xml["responses"]["410"]["content"]["application/xml"].is_object(),
            "{xml}"
        );
        let form = &doc["paths"]["/form"]["post"]["requestBody"]["content"]["application/x-www-form-urlencoded"]
            ["schema"];
        assert!(
            form["properties"]["token"].is_object() && form["properties"]["note"].is_object(),
            "{form}"
        );
        assert_eq!(form["required"], json!(["token"]));
    }

    fn serde_yaml_ng_like(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }
}
