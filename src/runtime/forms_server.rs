
// ------------------------------------------------------------------------------ forms

/// How a form field's text becomes JSON: generated for each body that can arrive as
/// `application/x-www-form-urlencoded` or `multipart/form-data`, from the body's type.
#[doc(hidden)]
#[derive(Debug)]
pub enum FormShape {
    Text,
    Integer,
    Number,
    Boolean,
    File,
    /// Untyped JSON, unions: the text as a string.
    Any,
    /// An empty value is `null`.
    Nullable(&'static FormShape),
    Array(&'static FormShape),
    Map(&'static FormShape),
    /// Properties: name, shape, and whether it is required. A required array left out is
    /// empty (a form can't send an empty array, as with unchecked checkboxes).
    Object(&'static [(&'static str, &'static FormShape, bool)]),
    /// An object with typed `additionalProperties`: its properties, then the other keys' shape.
    ObjectWith(&'static [(&'static str, &'static FormShape, bool)], &'static FormShape),
}

/// The media types a structured body is accepted in, besides JSON.
#[doc(hidden)]
pub struct BodyAccept {
    pub json: bool,
    pub form: Option<&'static FormShape>,
    pub multipart: Option<&'static FormShape>,
    pub xml: Option<&'static FormShape>,
}

/// At most this many fields or parts in a form or multipart body.
const MAX_FORM_FIELDS: usize = 10_000;
/// At most this deep a key's brackets nest (`a[b][c]`).
const MAX_FORM_DEPTH: usize = 32;
/// At most this many keys and nested keys in all, so deep keys can't make memory grow far
/// beyond the body's size.
const MAX_FORM_NODES: usize = 50_000;

/// A body accepted as JSON, a form or multipart (whichever its `Content-Type` says and the
/// operation accepts), decoded into `T` and validated like a JSON body.
#[doc(hidden)]
pub fn body_with<T: DeserializeOwned + Validate>(
    headers: &HeaderMap,
    bytes: &Bytes,
    required: bool,
    accept: &BodyAccept,
    plan: Option<&'static UniquePlan>,
    check: impl FnOnce(&T, &mut Vec<ValidationError>),
) -> Result<Option<T>, Problem> {
    let content_type = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let media = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    let is_json = media == "application/json" || media.ends_with("+json");
    if bytes.is_empty() && (content_type.is_empty() || is_json) {
        return if required {
            Err(Problem::new(ProblemKind::MissingBody, StatusCode::BAD_REQUEST, "request body is required"))
        } else {
            Ok(None)
        };
    }
    if is_json && accept.json {
        return json_body_with(headers, bytes, required, plan, check);
    }
    if media == "application/x-www-form-urlencoded"
        && let Some(shape) = accept.form
    {
        let value = form_value(bytes, shape)?;
        return value_body(value, plan, check).map(Some);
    }
    if media == "multipart/form-data"
        && let Some(shape) = accept.multipart
    {
        let Some(boundary) = media_param(content_type, "boundary") else {
            return Err(Problem::new(ProblemKind::MalformedBody, StatusCode::BAD_REQUEST, "multipart request body without a `boundary`"));
        };
        let marker = new_upload_marker();
        let (value, uploads) = multipart_value(bytes, &boundary, shape, &marker)?;
        return with_uploads(&marker, uploads, || value_body(value, plan, check)).map(Some);
    }
    if (media == "application/xml" || media == "text/xml" || media.ends_with("+xml"))
        && let Some(shape) = accept.xml
    {
        let root = xml_parse(bytes).map_err(|e| form_malformed("XML", e))?;
        let value = xml_json(&root, shape).map_err(|e| form_malformed("XML", e))?;
        return value_body(value, plan, check).map(Some);
    }
    let mut accepted = Vec::new();
    if accept.json {
        accepted.push("`application/json`");
    }
    if accept.form.is_some() {
        accepted.push("`application/x-www-form-urlencoded`");
    }
    if accept.multipart.is_some() {
        accepted.push("`multipart/form-data`");
    }
    if accept.xml.is_some() {
        accepted.push("`application/xml`");
    }
    let got = if media.is_empty() { "none".to_string() } else { format!("`{media}`") };
    Err(Problem::new(ProblemKind::UnsupportedMediaType, StatusCode::UNSUPPORTED_MEDIA_TYPE, format!("expected a request body of type {}, got {got}", accepted.join(" or "))))
}

/// A parameter of a `Content-Type` (`boundary`), unquoted.
fn media_param(content_type: &str, name: &str) -> Option<String> {
    header_params(content_type).into_iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v).filter(|v| !v.is_empty())
}

/// `form-data; name="a;b"; filename=x` -> `[("name", "a;b"), ("filename", "x")]`, skipping
/// the first item. Quoted values may hold `;` and `\"`.
fn header_params(value: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = match value.find(';') {
        Some(i) => &value[i + 1..],
        None => return out,
    };
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return out;
        }
        let eq = rest.find(['=', ';']).unwrap_or(rest.len());
        let key = rest[..eq].trim().to_string();
        if !rest[eq..].starts_with('=') {
            rest = rest.get(eq + 1..).unwrap_or_default();
            continue;
        }
        rest = rest[eq + 1..].trim_start();
        let mut val = String::new();
        if let Some(quoted) = rest.strip_prefix('"') {
            let mut chars = quoted.char_indices();
            let mut end = quoted.len();
            while let Some((i, c)) = chars.next() {
                match c {
                    '\\' => {
                        if let Some((_, next)) = chars.next() {
                            val.push(next);
                        }
                    }
                    '"' => {
                        end = i + 1;
                        break;
                    }
                    c => val.push(c),
                }
            }
            rest = &quoted[end.min(quoted.len())..];
            rest = rest.find(';').map_or("", |i| &rest[i + 1..]);
        } else {
            let end = rest.find(';').unwrap_or(rest.len());
            val = rest[..end].trim().to_string();
            rest = rest.get(end + 1..).unwrap_or_default();
        }
        out.push((key, val));
    }
}

fn form_malformed(what: &str, detail: impl fmt::Display) -> Problem {
    Problem::new(ProblemKind::MalformedBody, StatusCode::BAD_REQUEST, format!("request body is not valid {what}: {detail}"))
}

/// A decoded form value: text, or a multipart part.
enum FormItem {
    Text(String),
    Part { data: Bytes, filename: Option<String>, content_type: Option<String> },
}

/// Form fields by key, with `a[b][0]` keys nested.
enum FormNode {
    Leaf(Vec<FormItem>),
    Branch(Vec<(String, FormNode)>, HashMap<String, usize>),
}

impl FormNode {
    fn branch() -> Self {
        FormNode::Branch(Vec::new(), HashMap::new())
    }

    fn insert(&mut self, path: &[String], item: FormItem, nodes: &mut usize) -> Result<(), String> {
        const CLASH: &str = "a key is used both for a value and for nested values";
        match (self, path) {
            (FormNode::Leaf(items), []) => {
                items.push(item);
                Ok(())
            }
            (FormNode::Branch(children, index), [first, rest @ ..]) => {
                let i = match index.get(first) {
                    Some(&i) => i,
                    None => {
                        *nodes += 1;
                        if *nodes > MAX_FORM_NODES {
                            return Err(format!("more than {MAX_FORM_NODES} keys"));
                        }
                        index.insert(first.clone(), children.len());
                        let child = if rest.is_empty() { FormNode::Leaf(Vec::new()) } else { FormNode::branch() };
                        children.push((first.clone(), child));
                        children.len() - 1
                    }
                };
                children[i].1.insert(rest, item, nodes)
            }
            _ => Err(CLASH.into()),
        }
    }
}

/// `a[b][]` -> `["a", "b"]` (a trailing `[]` appends, like a repeated key); a key without
/// well-formed brackets is a plain name.
fn form_key(key: &str) -> Result<Vec<String>, String> {
    let Some(open) = key.find('[') else {
        return Ok(vec![key.to_string()]);
    };
    if open == 0 || !key.ends_with(']') {
        return Ok(vec![key.to_string()]);
    }
    let mut out = vec![key[..open].to_string()];
    let mut rest = &key[open..];
    while let Some(inner) = rest.strip_prefix('[') {
        let Some(close) = inner.find(']') else {
            return Ok(vec![key.to_string()]);
        };
        out.push(inner[..close].to_string());
        rest = &inner[close + 1..];
    }
    if !rest.is_empty() {
        return Ok(vec![key.to_string()]);
    }
    if out.last().is_some_and(String::is_empty) {
        out.pop();
    }
    if out.iter().skip(1).any(String::is_empty) {
        return Err(format!("`{key}`: `[]` is only supported at the end of a key"));
    }
    if out.len() > MAX_FORM_DEPTH {
        return Err(format!("`{key}` is nested too deeply"));
    }
    Ok(out)
}

fn percent_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(b) => {
                        out.push(b);
                        i += 2;
                    }
                    None => return Err("a `%` isn't followed by two hex digits".into()),
                }
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).map_err(|_| "a value isn't UTF-8 once decoded".to_string())
}

/// An `application/x-www-form-urlencoded` body as the JSON its shape says.
fn form_value(bytes: &Bytes, shape: &'static FormShape) -> Result<serde_json::Value, Problem> {
    let text = std::str::from_utf8(bytes).map_err(|_| form_malformed("form data", "it isn't UTF-8"))?;
    let mut root = FormNode::branch();
    let mut nodes = 0;
    for (count, pair) in text.split('&').filter(|p| !p.is_empty()).enumerate() {
        if count >= MAX_FORM_FIELDS {
            return Err(form_malformed("form data", format!("more than {MAX_FORM_FIELDS} fields")));
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = percent_decode(key).map_err(|e| form_malformed("form data", e))?;
        let value = percent_decode(value).map_err(|e| form_malformed("form data", e))?;
        let path = form_key(&key).map_err(|e| form_malformed("form data", e))?;
        root.insert(&path, FormItem::Text(value), &mut nodes).map_err(|e| form_malformed("form data", format!("`{key}`: {e}")))?;
    }
    let mut files = Vec::new();
    form_json(root, shape, "", &mut files).map_err(|e| form_malformed("form data", e))
}

/// A `multipart/form-data` body as the JSON its shape says, and the files it holds.
fn multipart_value(bytes: &Bytes, boundary: &str, shape: &'static FormShape, marker: &str) -> Result<(serde_json::Value, Vec<Upload>), Problem> {
    let parts = multipart_parts(bytes, boundary).map_err(|e| form_malformed("multipart", e))?;
    let mut root = FormNode::branch();
    let mut nodes = 0;
    for (name, item) in parts {
        let path = form_key(&name).map_err(|e| form_malformed("multipart", e))?;
        root.insert(&path, item, &mut nodes).map_err(|e| form_malformed("multipart", format!("`{name}`: {e}")))?;
    }
    let mut files = Vec::new();
    let value = form_json(root, shape, marker, &mut files).map_err(|e| form_malformed("multipart", e))?;
    Ok((value, files))
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    let first = needle[0];
    let mut i = from;
    while i + needle.len() <= haystack.len() {
        i += haystack[i..haystack.len() - needle.len() + 1].iter().position(|&b| b == first)?;
        if &haystack[i..i + needle.len()] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// The parts of a multipart body, by name.
fn multipart_parts(bytes: &Bytes, boundary: &str) -> Result<Vec<(String, FormItem)>, String> {
    if boundary.len() > 200 {
        return Err("the boundary is too long".into());
    }
    let delimiter = format!("--{boundary}");
    let delimiter = delimiter.as_bytes();
    let next = format!("\r\n--{boundary}");
    let next = next.as_bytes();
    let mut at = match find(bytes, delimiter, 0) {
        Some(0) => delimiter.len(),
        // A preamble ends with a line break before the first delimiter.
        _ => find(bytes, next, 0).ok_or("no boundary found")? + next.len(),
    };
    let mut parts = Vec::new();
    loop {
        if bytes[at..].starts_with(b"--") {
            return Ok(parts);
        }
        // Transport padding, then a line break.
        while bytes.get(at).is_some_and(|b| *b == b' ' || *b == b'\t') {
            at += 1;
        }
        if !bytes[at..].starts_with(b"\r\n") {
            return Err("a boundary isn't followed by a line break".into());
        }
        at += 2;
        if parts.len() >= MAX_FORM_FIELDS {
            return Err(format!("more than {MAX_FORM_FIELDS} parts"));
        }
        let headers_end = find(bytes, b"\r\n\r\n", at)
            .map(|i| i + 2)
            .or_else(|| bytes[at..].starts_with(b"\r\n").then_some(at))
            .ok_or("a part's headers don't end")?;
        if headers_end - at > 16 * 1024 {
            return Err("a part's headers are too long".into());
        }
        let head = std::str::from_utf8(&bytes[at..headers_end]).map_err(|_| "a part's headers aren't UTF-8")?;
        let (mut name, mut filename, mut content_type) = (None, None, None);
        for line in head.split("\r\n").filter(|l| !l.is_empty()) {
            let Some((key, value)) = line.split_once(':') else {
                return Err(format!("invalid part header `{line}`"));
            };
            if key.trim().eq_ignore_ascii_case("content-disposition") {
                for (k, v) in header_params(value) {
                    if k.eq_ignore_ascii_case("name") {
                        name = Some(v);
                    } else if k.eq_ignore_ascii_case("filename") {
                        filename = Some(v);
                    }
                }
            } else if key.trim().eq_ignore_ascii_case("content-type") {
                content_type = Some(value.trim().to_string());
            }
        }
        let data_start = headers_end + 2;
        let end = find(bytes, next, data_start).ok_or("the body ends inside a part")?;
        let name = name.ok_or("a part has no name")?;
        parts.push((name, FormItem::Part { data: bytes.slice(data_start..end), filename, content_type }));
        at = end + next.len();
    }
}

fn is_json_media(content_type: &str) -> bool {
    let media = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    media == "application/json" || media.ends_with("+json")
}

/// The JSON for the fields under one key.
fn form_json(node: FormNode, shape: &'static FormShape, marker: &str, files: &mut Vec<Upload>) -> Result<serde_json::Value, String> {
    use serde_json::Value;
    match (shape, node) {
        (FormShape::Nullable(_), FormNode::Leaf(items)) if matches!(items.as_slice(), [FormItem::Text(t)] if t.is_empty()) => Ok(Value::Null),
        (FormShape::Nullable(_), FormNode::Leaf(items)) if matches!(items.as_slice(), [FormItem::Part { data, filename: None, .. }] if data.is_empty()) => Ok(Value::Null),
        (FormShape::Nullable(inner), node) => form_json(node, inner, marker, files),
        // A whole array sent as one JSON part (the default for multipart).
        (FormShape::Array(inner), FormNode::Leaf(mut items))
            if !matches!(inner, FormShape::File | FormShape::Nullable(FormShape::File)) && matches!(items.as_slice(), [FormItem::Part { content_type: Some(t), .. }] if is_json_media(t)) =>
        {
            let value = form_item(items.pop().expect("one item"), shape, marker, files)?;
            Ok(if value.is_array() { value } else { Value::Array(vec![value]) })
        }
        (FormShape::Array(inner), FormNode::Leaf(items)) => items.into_iter().map(|item| form_item(item, inner, marker, files)).collect::<Result<Vec<_>, _>>().map(Value::Array),
        (FormShape::Array(inner), FormNode::Branch(children, _)) if children.iter().all(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit())) => {
            let mut children: Vec<(u128, FormNode)> = children.into_iter().map(|(k, v)| (k.parse().unwrap_or(u128::MAX), v)).collect();
            children.sort_by_key(|(i, _)| *i);
            children.into_iter().map(|(_, node)| form_json(node, inner, marker, files)).collect::<Result<Vec<_>, _>>().map(Value::Array)
        }
        (shape, FormNode::Branch(children, _)) => {
            let mut object = serde_json::Map::new();
            if let FormShape::Object(fields) | FormShape::ObjectWith(fields, _) = shape {
                for (name, field, required) in fields.iter() {
                    if *required && matches!(field, FormShape::Array(_) | FormShape::Nullable(FormShape::Array(_))) && !children.iter().any(|(k, _)| k == name) {
                        object.insert(name.to_string(), Value::Array(Vec::new()));
                    }
                }
            }
            for (key, node) in children {
                let inner = match shape {
                    FormShape::Object(fields) => fields.iter().find(|(name, _, _)| *name == key).map_or(&FormShape::Any, |(_, s, _)| *s),
                    FormShape::ObjectWith(fields, other) => fields.iter().find(|(name, _, _)| *name == key).map_or(*other, |(_, s, _)| *s),
                    FormShape::Map(inner) => *inner,
                    _ => &FormShape::Any,
                };
                let value = form_json(node, inner, marker, files)?;
                object.insert(key, value);
            }
            Ok(Value::Object(object))
        }
        (shape, FormNode::Leaf(mut items)) => {
            if items.len() == 1 {
                form_item(items.pop().expect("one item"), shape, marker, files)
            } else {
                items.into_iter().map(|item| form_item(item, shape, marker, files)).collect::<Result<Vec<_>, _>>().map(Value::Array)
            }
        }
    }
}

/// The JSON for one value: a file is the marker of its place in `files`; JSON parts are
/// parsed; text is converted to the scalar its shape says, staying a string when it isn't one
/// (so decoding reports the field).
fn form_item(item: FormItem, shape: &'static FormShape, marker: &str, files: &mut Vec<Upload>) -> Result<serde_json::Value, String> {
    use serde_json::Value;
    let shape = match shape {
        // An empty value is `null` where `null` is allowed.
        FormShape::Nullable(inner) => {
            let empty = match &item {
                FormItem::Text(text) => text.is_empty(),
                FormItem::Part { data, filename, .. } => data.is_empty() && filename.is_none(),
            };
            if empty {
                return Ok(Value::Null);
            }
            *inner
        }
        shape => shape,
    };
    let text = match item {
        FormItem::Part { data, filename, content_type } if matches!(shape, FormShape::File) && !marker.is_empty() => {
            files.push(Upload { filename, content_type, bytes: data });
            return Ok(Value::String(format!("{marker}{}", files.len() - 1)));
        }
        FormItem::Part { data, content_type: Some(content_type), .. } if is_json_media(&content_type) => {
            return serde_json::from_slice(&data).map_err(|e| format!("a JSON part isn't valid JSON: {e}"));
        }
        FormItem::Part { data, .. } => String::from_utf8(data.to_vec()).map_err(|_| "a part that isn't a file isn't UTF-8".to_string())?,
        FormItem::Text(text) => text,
    };
    Ok(match shape {
        FormShape::Integer => text
            .parse::<i64>()
            .map(Value::from)
            .or_else(|_| text.parse::<u64>().map(Value::from))
            .unwrap_or(Value::String(text)),
        FormShape::Number => match text.parse::<f64>().ok().filter(|x| x.is_finite()).and_then(serde_json::Number::from_f64) {
            // Integers stay integers, so `1` reads as an integer and a float alike.
            Some(_) if text.parse::<i64>().is_ok() => Value::from(text.parse::<i64>().expect("checked")),
            Some(n) => Value::Number(n),
            None => Value::String(text),
        },
        FormShape::Boolean => match text.as_str() {
            "true" | "1" => Value::Bool(true),
            "false" | "0" => Value::Bool(false),
            _ => Value::String(text),
        },
        // An object or array sent as one value is JSON (the default for multipart).
        FormShape::Object(_) | FormShape::ObjectWith(..) | FormShape::Map(_) | FormShape::Array(_) => match serde_json::from_str::<Value>(&text) {
            Ok(value @ (Value::Object(_) | Value::Array(_))) => value,
            _ => Value::String(text),
        },
        _ => Value::String(text),
    })
}

/// A body decoded into JSON by some other means than parsing it (a form, multipart), checked
/// like a JSON body.
fn value_body<T: DeserializeOwned + Validate>(value: serde_json::Value, plan: Option<&'static UniquePlan>, check: impl FnOnce(&T, &mut Vec<ValidationError>)) -> Result<T, Problem> {
    if let Some(plan) = plan
        && let Err((path, message)) = plan.check(&value)
    {
        let mut segments = Vec::new();
        segments_from_str(&path, &mut segments);
        let mut problem = Problem::new(ProblemKind::BodyMismatch, StatusCode::UNPROCESSABLE_ENTITY, "request body does not match the schema");
        problem.errors.push(shape_error(format!("body{}", dotted(&path)), Location::Body, segments, message));
        return Err(problem);
    }
    let parsed: T = match serde_path_to_error::deserialize::<_, T>(&value) {
        Ok(parsed) => parsed,
        Err(located) => {
            let message = located.inner().to_string();
            let (inner, message) = split_nested(&message);
            let mut segments = path_segments(located.path());
            if let Some(inner) = inner {
                segments_from_str(inner, &mut segments);
            }
            let path = join_paths(&located.path().to_string(), inner);
            let mut problem = Problem::new(ProblemKind::BodyMismatch, StatusCode::UNPROCESSABLE_ENTITY, "request body does not match the schema");
            problem.errors.push(shape_error(if path == "." { "body".to_string() } else { format!("body.{path}") }, Location::Body, segments, message.to_string()));
            return Err(problem);
        }
    };
    let mut errors = Vec::new();
    check(&parsed, &mut errors);
    let checked = errors.len();
    parsed.validate_at(&Path::Body, &mut errors);
    if checked > 0 {
        let mut seen = std::collections::HashSet::new();
        errors.retain(|e| seen.insert((e.path.clone(), e.message.clone())));
    }
    if !errors.is_empty() {
        let mut problem = Problem::new(ProblemKind::InvalidBody, StatusCode::UNPROCESSABLE_ENTITY, "request body failed validation");
        problem.errors = errors;
        return Err(problem);
    }
    Ok(parsed)
}

// ------------------------------------------------------------------------------ XML

/// An XML element: its name (without a namespace prefix), attributes, child elements and text.
struct XmlElement {
    name: String,
    attributes: Vec<(String, String)>,
    children: Vec<XmlElement>,
    text: String,
}

/// At most this deep XML elements nest.
const MAX_XML_DEPTH: usize = 64;

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// Parses an XML document into its root element. Document type declarations are refused, so
/// there are no entities beyond XML's five and character references (no XXE, no expansion).
fn xml_parse(bytes: &Bytes) -> Result<XmlElement, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "it isn't UTF-8".to_string())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut p = XmlParser { s: text.as_bytes(), i: 0, nodes: 0 };
    p.misc()?;
    if !p.peek("<") {
        return Err("no root element".into());
    }
    let root = p.element(0)?;
    p.misc()?;
    if p.i != p.s.len() {
        return Err("content after the root element".into());
    }
    Ok(root)
}

struct XmlParser<'a> {
    s: &'a [u8],
    i: usize,
    nodes: usize,
}

impl XmlParser<'_> {
    fn peek(&self, t: &str) -> bool {
        self.s[self.i..].starts_with(t.as_bytes())
    }

    fn skip_space(&mut self) {
        while self.s.get(self.i).is_some_and(|b| b.is_ascii_whitespace()) {
            self.i += 1;
        }
    }

    fn skip_past(&mut self, end: &str) -> Result<(), String> {
        match find(self.s, end.as_bytes(), self.i) {
            Some(at) => {
                self.i = at + end.len();
                Ok(())
            }
            None => Err(format!("`{end}` missing")),
        }
    }

    /// Whitespace, comments and processing instructions (the XML declaration among them).
    fn misc(&mut self) -> Result<(), String> {
        loop {
            self.skip_space();
            if self.peek("<?") {
                self.skip_past("?>")?;
            } else if self.peek("<!--") {
                self.skip_past("-->")?;
            } else if self.peek("<!") {
                return Err("document type declarations aren't accepted".into());
            } else {
                return Ok(());
            }
        }
    }

    fn name(&mut self) -> Result<String, String> {
        let start = self.i;
        while self.s.get(self.i).is_some_and(|b| !b.is_ascii_whitespace() && !b"/>=<\"'".contains(b)) {
            self.i += 1;
        }
        if start == self.i {
            return Err("a name is missing".into());
        }
        Ok(String::from_utf8_lossy(&self.s[start..self.i]).into_owned())
    }

    fn element(&mut self, depth: usize) -> Result<XmlElement, String> {
        if depth > MAX_XML_DEPTH {
            return Err("elements are nested too deeply".into());
        }
        self.nodes += 1;
        if self.nodes > MAX_FORM_FIELDS {
            return Err(format!("more than {MAX_FORM_FIELDS} elements"));
        }
        self.i += 1; // `<`
        let name = self.name()?;
        let mut element = XmlElement { name: local_name(&name).to_string(), attributes: Vec::new(), children: Vec::new(), text: String::new() };
        loop {
            self.skip_space();
            if self.peek("/>") {
                self.i += 2;
                return Ok(element);
            }
            if self.peek(">") {
                self.i += 1;
                break;
            }
            let key = self.name()?;
            self.skip_space();
            if !self.peek("=") {
                return Err(format!("attribute `{key}` has no value"));
            }
            self.i += 1;
            self.skip_space();
            let quote = match self.s.get(self.i) {
                Some(q @ (b'"' | b'\'')) => *q,
                _ => return Err(format!("attribute `{key}` isn't quoted")),
            };
            self.i += 1;
            let start = self.i;
            while self.s.get(self.i).is_some_and(|b| *b != quote) {
                self.i += 1;
            }
            if self.i >= self.s.len() {
                return Err("an attribute value doesn't end".into());
            }
            let raw = std::str::from_utf8(&self.s[start..self.i]).map_err(|_| "not UTF-8")?;
            self.i += 1;
            // Namespace declarations aren't data.
            if key != "xmlns" && !key.starts_with("xmlns:") {
                element.attributes.push((local_name(&key).to_string(), unescape(raw)?));
            }
        }
        loop {
            if self.i >= self.s.len() {
                return Err(format!("`<{name}>` doesn't end"));
            }
            if self.peek("</") {
                self.i += 2;
                let close = self.name()?;
                self.skip_space();
                if close != name || !self.peek(">") {
                    return Err(format!("`<{name}>` is closed by `</{close}>`"));
                }
                self.i += 1;
                return Ok(element);
            } else if self.peek("<!--") {
                self.skip_past("-->")?;
            } else if self.peek("<![CDATA[") {
                self.i += 9;
                let start = self.i;
                self.skip_past("]]>")?;
                element.text.push_str(std::str::from_utf8(&self.s[start..self.i - 3]).map_err(|_| "not UTF-8")?);
            } else if self.peek("<?") {
                self.skip_past("?>")?;
            } else if self.peek("<!") {
                return Err("declarations aren't accepted inside elements".into());
            } else if self.peek("<") {
                let child = self.element(depth + 1)?;
                element.children.push(child);
            } else {
                let start = self.i;
                while self.s.get(self.i).is_some_and(|b| *b != b'<') {
                    self.i += 1;
                }
                let raw = std::str::from_utf8(&self.s[start..self.i]).map_err(|_| "not UTF-8")?;
                element.text.push_str(&unescape(raw)?);
            }
        }
    }
}

/// XML's five entities and character references.
fn unescape(raw: &str) -> Result<String, String> {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let end = rest[at..].find(';').ok_or("an `&` without `;`")? + at;
        let entity = &rest[at + 1..end];
        let c = match entity {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let code = if let Some(hex) = entity.strip_prefix("#x") {
                    u32::from_str_radix(hex, 16).ok()
                } else if let Some(dec) = entity.strip_prefix('#') {
                    dec.parse().ok()
                } else {
                    None
                };
                code.and_then(char::from_u32).ok_or_else(|| format!("unknown entity `&{entity};`"))?
            }
        };
        out.push(c);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The JSON for an XML element, as its shape says: child elements and attributes are
/// properties (repeated ones arrays), text is a scalar, and an array may be wrapped in one
/// element (`<tags><tag>a</tag><tag>b</tag></tags>`) or not (repeated `<tags>`).
fn xml_json(element: &XmlElement, shape: &'static FormShape) -> Result<serde_json::Value, String> {
    use serde_json::Value;
    // `xsi:nil` is `null`, whatever the shape; validation decides whether it is allowed.
    if element.attributes.iter().any(|(k, v)| k == "nil" && v == "true") {
        return Ok(Value::Null);
    }
    match shape {
        FormShape::Nullable(inner) => {
            if element.children.is_empty() && element.attributes.is_empty() && element.text.trim().is_empty() && !matches!(inner, FormShape::Text) {
                return Ok(Value::Null);
            }
            xml_json(element, inner)
        }
        // An object (even an empty element: `{}`), or untyped content with structure.
        FormShape::Object(_) | FormShape::ObjectWith(..) | FormShape::Map(_) => xml_object(element, shape),
        FormShape::Any if !element.children.is_empty() || !element.attributes.is_empty() => xml_object(element, shape),
        // An element whose shape is an array holds the items (a root array, nested arrays).
        FormShape::Array(inner) => element.children.iter().map(|e| xml_json(e, inner)).collect::<Result<Vec<_>, _>>().map(Value::Array),
        // A scalar: its text, read as the shape says (whitespace kept in strings).
        shape => {
            let text = if matches!(shape, FormShape::Text | FormShape::Any) { element.text.clone() } else { element.text.trim().to_string() };
            form_item(FormItem::Text(text), shape, "", &mut Vec::new())
        }
    }
}

/// An object from an element's attributes and child elements.
fn xml_object(element: &XmlElement, shape: &'static FormShape) -> Result<serde_json::Value, String> {
    use serde_json::Value;
    let mut groups: Vec<(&str, Vec<&XmlElement>)> = Vec::new();
    for child in &element.children {
        match groups.iter_mut().find(|(n, _)| *n == child.name) {
            Some((_, list)) => list.push(child),
            None => groups.push((&child.name, vec![child])),
        }
    }
    let mut object = serde_json::Map::new();
    for (key, value) in &element.attributes {
        if key == "nil" {
            continue;
        }
        let field = field_shape(shape, key);
        object.insert(key.clone(), form_item(FormItem::Text(value.clone()), field, "", &mut Vec::new())?);
    }
    for (name, list) in groups {
        let field = field_shape(shape, name);
        let nil = |e: &XmlElement| e.attributes.iter().any(|(k, v)| k == "nil" && v == "true");
        let value = match field {
            // One nil element: `[null]` for an array of nullable items, else the property is
            // `null` (validation decides whether that is allowed).
            FormShape::Array(FormShape::Nullable(_)) if list.len() == 1 && nil(list[0]) => Value::Array(vec![Value::Null]),
            _ if list.len() == 1 && nil(list[0]) => Value::Null,
            FormShape::Array(inner) | FormShape::Nullable(FormShape::Array(inner)) => xml_array(&list, inner)?,
            _ if list.len() > 1 => Value::Array(list.iter().map(|e| xml_json(e, field)).collect::<Result<_, _>>()?),
            _ => xml_json(list[0], field)?,
        };
        object.insert(name.to_string(), value);
    }
    if let FormShape::Object(fields) | FormShape::ObjectWith(fields, _) = shape {
        for (name, field, required) in fields.iter() {
            if *required && matches!(field, FormShape::Array(_)) && !object.contains_key(*name) {
                object.insert(name.to_string(), Value::Array(Vec::new()));
            }
        }
    }
    Ok(Value::Object(object))
}

/// The shape of an object's property, by name.
fn field_shape(shape: &'static FormShape, key: &str) -> &'static FormShape {
    match shape {
        FormShape::Object(fields) => fields.iter().find(|(n, _, _)| *n == key).map_or(&FormShape::Any, |(_, s, _)| *s),
        FormShape::ObjectWith(fields, other) => fields.iter().find(|(n, _, _)| *n == key).map_or(*other, |(_, s, _)| *s),
        FormShape::Map(inner) => inner,
        _ => &FormShape::Any,
    }
}

/// An array from the elements of one name: unwrapped (each element an item) or, when there is
/// one element whose children all share a name, wrapped (its children the items).
fn xml_array(list: &[&XmlElement], inner: &'static FormShape) -> Result<serde_json::Value, String> {
    let wrapped = match list {
        [one] => one.attributes.is_empty()
            && one.text.trim().is_empty()
            && one.children.first().is_some_and(|first| one.children.iter().all(|c| c.name == first.name))
            // An item that is an object with one repeated property looks the same: an item's
            // shape that is an object of that property decides.
            && !matches!(inner, FormShape::Object(f) if f.iter().any(|(n, _, _)| *n == one.children[0].name)),
        _ => false,
    };
    let items: Vec<&XmlElement> = if wrapped { list[0].children.iter().collect() } else { list.to_vec() };
    // An empty wrapper is an empty array.
    if let [one] = list
        && one.children.is_empty()
        && one.attributes.is_empty()
        && one.text.trim().is_empty()
        && !matches!(inner, FormShape::Text | FormShape::Any)
    {
        return Ok(serde_json::Value::Array(Vec::new()));
    }
    items.into_iter().map(|e| xml_json(e, inner)).collect::<Result<Vec<_>, _>>().map(serde_json::Value::Array)
}
