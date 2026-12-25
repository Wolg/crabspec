
// ------------------------------------------------------------------------------ forms

impl Call {
    /// An `application/x-www-form-urlencoded` body: properties as fields, arrays as repeated
    /// fields, nested objects with brackets (`filter[status]`), `null` as an empty field. An
    /// empty array sends nothing, which the server reads as empty where it is required.
    pub fn form<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ClientError> {
        let value = serde_json::to_value(value).map_err(|e| ClientError::Request(format!("request body: {e}")))?;
        let mut pairs = Vec::new();
        form_pairs(String::new(), &value, &mut pairs)?;
        let body: Vec<String> = pairs.iter().map(|(k, v)| format!("{}={}", form_encode(k), form_encode(v))).collect();
        self.body = Bytes::from(body.join("&"));
        self.headers.insert(http::header::CONTENT_TYPE, HeaderValue::from_static("application/x-www-form-urlencoded"));
        Ok(())
    }

    /// A `multipart/form-data` body: each property a part, files ([`super::rt::Upload`]) as file
    /// parts, arrays as repeated parts, objects as JSON parts, `null` as an empty part.
    pub fn multipart<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ClientError> {
        let (value, marker, files) = super::rt::collect_uploads(|| serde_json::to_value(value));
        let value = value.map_err(|e| ClientError::Request(format!("request body: {e}")))?;
        let serde_json::Value::Object(fields) = value else {
            return Err(ClientError::Request("a multipart body must be an object".into()));
        };
        // The marker's 16 random hex digits.
        let boundary = format!("crabspec{}", &super::rt::new_upload_marker()[15..31]);
        let mut body = Vec::new();
        // Files on disk are streamed: the bytes so far, then the file, in `stream`.
        let mut stream = StreamBody::default();
        for (name, value) in &fields {
            let items: Vec<&serde_json::Value> = match value {
                serde_json::Value::Array(items) if items.iter().all(|i| !i.is_object() && !i.is_array()) => items.iter().collect(),
                value => vec![value],
            };
            for item in items {
                let file = item.as_str().and_then(|s| super::rt::upload_index(s, &marker)).and_then(|i| files.get(i));
                let (filename, content_type, data): (Option<&str>, Option<&str>, std::borrow::Cow<'_, [u8]>) = match (file, item) {
                    // `null` is an empty field, which the server reads as `null` where allowed.
                    (_, serde_json::Value::Null) => (None, None, std::borrow::Cow::Borrowed(&b""[..])),
                    (Some(file), _) => (Some(file.filename.as_deref().unwrap_or(name)), Some(file.content_type.as_deref().unwrap_or("application/octet-stream")), std::borrow::Cow::Borrowed(&file.bytes[..])),
                    (None, serde_json::Value::String(text)) => (None, None, std::borrow::Cow::Borrowed(text.as_bytes())),
                    (None, serde_json::Value::Object(_) | serde_json::Value::Array(_)) => {
                        if has_marker(item, &marker) {
                            return Err(ClientError::Request(format!("`{name}`: files must be properties of the body, or arrays of them")));
                        }
                        (None, Some("application/json"), std::borrow::Cow::Owned(item.to_string().into_bytes()))
                    }
                    (None, scalar) => (None, None, std::borrow::Cow::Owned(scalar.to_string().into_bytes())),
                };
                body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"", disposition_value(name)).as_bytes());
                if let Some(filename) = filename {
                    body.extend_from_slice(format!("; filename=\"{}\"", disposition_value(filename)).as_bytes());
                }
                body.extend_from_slice(b"\r\n");
                if let Some(content_type) = content_type {
                    let content_type: String = content_type.chars().filter(|c| *c != '\r' && *c != '\n').collect();
                    body.extend_from_slice(format!("Content-Type: {content_type}\r\n").as_bytes());
                }
                body.extend_from_slice(b"\r\n");
                match file.and_then(|f| f.file.as_ref()) {
                    Some(on_disk) if !item.is_null() => {
                        stream.push(std::mem::take(&mut body));
                        stream.push_file(on_disk.path(), on_disk.len());
                    }
                    _ => body.extend_from_slice(&data),
                }
                body.extend_from_slice(b"\r\n");
            }
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        if stream.has_files() {
            stream.push(body);
            self.stream = Some(stream);
            self.body = Bytes::new();
        } else {
            self.body = Bytes::from(body);
        }
        let content_type = HeaderValue::from_str(&format!("multipart/form-data; boundary={boundary}")).map_err(|e| ClientError::Request(e.to_string()))?;
        self.headers.insert(http::header::CONTENT_TYPE, content_type);
        Ok(())
    }
}

/// Whether a file's marker is anywhere inside `value`.
fn has_marker(value: &serde_json::Value, marker: &str) -> bool {
    match value {
        serde_json::Value::String(text) => text.starts_with(marker),
        serde_json::Value::Array(items) => items.iter().any(|v| has_marker(v, marker)),
        serde_json::Value::Object(fields) => fields.values().any(|v| has_marker(v, marker)),
        _ => false,
    }
}

/// A name or filename in `Content-Disposition`, escaped as browsers do.
fn disposition_value(text: &str) -> String {
    text.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A")
}

fn form_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'*' => out.push(b as char),
            b' ' => out.push('+'),
            b => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn form_pairs(key: String, value: &serde_json::Value, out: &mut Vec<(String, String)>) -> Result<(), ClientError> {
    match value {
        // An empty field, which the server reads as `null` where allowed.
        serde_json::Value::Null if !key.is_empty() => out.push((key, String::new())),
        serde_json::Value::Null => {}
        // An empty object has no fields to send: it goes as JSON, which the server reads.
        serde_json::Value::Object(fields) if fields.is_empty() && !key.is_empty() => out.push((key, "{}".to_string())),
        serde_json::Value::Object(fields) => {
            for (name, value) in fields {
                let key = if key.is_empty() { name.clone() } else { format!("{key}[{name}]") };
                form_pairs(key, value, out)?;
            }
        }
        serde_json::Value::Array(items) => {
            // Arrays of scalars repeat the key; arrays with objects index every item.
            let indexed = items.iter().any(|item| item.is_object() || item.is_array());
            for (i, item) in items.iter().enumerate() {
                let key = if indexed { format!("{key}[{i}]") } else { key.clone() };
                form_pairs(key, item, out)?;
            }
        }
        serde_json::Value::String(text) if key.is_empty() => return Err(ClientError::Request(format!("a form body must be an object, not `{text}`"))),
        serde_json::Value::String(text) => out.push((key, text.clone())),
        scalar if key.is_empty() => return Err(ClientError::Request(format!("a form body must be an object, not `{scalar}`"))),
        scalar => out.push((key, scalar.to_string())),
    }
    Ok(())
}
