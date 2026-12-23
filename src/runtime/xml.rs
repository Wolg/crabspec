
// ------------------------------------------------------------------------------ XML

/// How a value is written in XML, from its schema and the schema's `xml` objects: generated
/// for each XML request or response body.
#[doc(hidden)]
#[derive(Debug)]
pub enum XmlShape {
    Text,
    Integer,
    Number,
    Boolean,
    /// Untyped JSON, unions: text as a string, elements as objects.
    Any,
    Nullable(&'static XmlShape),
    /// Items named `item_name` (else the property's name), inside one wrapping element when
    /// `wrapped`. Reading accepts either form.
    Array { item: &'static XmlShape, item_name: Option<&'static str>, wrapped: bool },
    Map(&'static XmlShape),
    Object { fields: &'static [XmlField], other: Option<&'static XmlShape> },
}

/// A property in XML: its name in JSON (`wire`) and in XML, whether it is an attribute.
#[doc(hidden)]
#[derive(Debug)]
pub struct XmlField {
    pub wire: &'static str,
    pub xml: &'static str,
    /// Written as `prefix:name`, declaring `namespace` (reading matches local names).
    pub prefix: Option<&'static str>,
    pub namespace: Option<&'static str>,
    pub attribute: bool,
    pub required: bool,
    pub shape: &'static XmlShape,
}

/// The root element of an XML body: its name, and the `prefix` and `namespace` it is
/// written with.
#[doc(hidden)]
#[derive(Debug)]
pub struct XmlRoot {
    pub name: &'static str,
    pub prefix: Option<&'static str>,
    pub namespace: Option<&'static str>,
}

/// An XML element: its name (without a namespace prefix), attributes, children and text.
#[doc(hidden)]
pub struct XmlElement {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<XmlElement>,
    pub text: String,
}

/// At most this deep XML elements nest, and this many there are.
const MAX_XML_DEPTH: usize = 64;
const MAX_XML_NODES: usize = 100_000;

fn xml_local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn xml_find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > haystack.len() || needle.is_empty() {
        return None;
    }
    haystack[from..].windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

/// Parses an XML document into its root element. Document type declarations are refused, so
/// there are no entities beyond XML's five and character references (no XXE, no expansion).
#[doc(hidden)]
pub fn xml_parse(bytes: &[u8]) -> Result<XmlElement, String> {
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
        match xml_find(self.s, end.as_bytes(), self.i) {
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

    fn text(&self, start: usize, end: usize) -> Result<&str, String> {
        std::str::from_utf8(&self.s[start..end]).map_err(|_| "it isn't UTF-8".to_string())
    }

    fn element(&mut self, depth: usize) -> Result<XmlElement, String> {
        if depth > MAX_XML_DEPTH {
            return Err("elements are nested too deeply".into());
        }
        self.nodes += 1;
        if self.nodes > MAX_XML_NODES {
            return Err(format!("more than {MAX_XML_NODES} elements"));
        }
        self.i += 1; // `<`
        let name = self.name()?;
        let mut element = XmlElement { name: xml_local(&name).to_string(), attributes: Vec::new(), children: Vec::new(), text: String::new() };
        loop {
            self.skip_space();
            if self.i >= self.s.len() {
                return Err(format!("`<{name}` doesn't end"));
            }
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
            let raw = self.text(start, self.i)?.to_string();
            self.i += 1;
            // Namespace declarations aren't data.
            if key != "xmlns" && !key.starts_with("xmlns:") {
                element.attributes.push((xml_local(&key).to_string(), xml_unescape(&raw)?));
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
                let text = self.text(start, self.i - 3)?.to_string();
                element.text.push_str(&text);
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
                let raw = self.text(start, self.i)?.to_string();
                element.text.push_str(&xml_unescape(&raw)?);
            }
        }
    }
}

/// XML's five entities and character references.
fn xml_unescape(raw: &str) -> Result<String, String> {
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

fn xml_nil(element: &XmlElement) -> bool {
    element.attributes.iter().any(|(k, v)| k == "nil" && v == "true")
}

/// Text as the scalar its shape says; text that isn't one stays a string (so decoding reports
/// the field).
fn xml_scalar(text: &str, shape: &'static XmlShape) -> serde_json::Value {
    use serde_json::Value;
    let shape = match shape {
        XmlShape::Nullable(inner) => *inner,
        shape => shape,
    };
    let trimmed = text.trim();
    match shape {
        XmlShape::Integer => trimmed.parse::<i64>().map(Value::from).or_else(|_| trimmed.parse::<u64>().map(Value::from)).unwrap_or_else(|_| Value::String(text.to_string())),
        XmlShape::Number => match trimmed.parse::<f64>().ok().filter(|x| x.is_finite()) {
            Some(_) if trimmed.parse::<i64>().is_ok() => Value::from(trimmed.parse::<i64>().expect("checked")),
            Some(x) => serde_json::Number::from_f64(x).map_or_else(|| Value::String(text.to_string()), Value::Number),
            None => Value::String(text.to_string()),
        },
        XmlShape::Boolean => match trimmed {
            "true" | "1" => Value::Bool(true),
            "false" | "0" => Value::Bool(false),
            _ => Value::String(text.to_string()),
        },
        _ => Value::String(text.to_string()),
    }
}

/// The JSON for an XML element, as its shape says.
#[doc(hidden)]
pub fn xml_to_json(element: &XmlElement, shape: &'static XmlShape) -> Result<serde_json::Value, String> {
    use serde_json::Value;
    // `xsi:nil` is `null`, whatever the shape; validation decides whether it is allowed.
    if xml_nil(element) {
        return Ok(Value::Null);
    }
    match shape {
        XmlShape::Nullable(inner) => {
            // An empty element is `null` only for a number or boolean (an object is `{}`, text
            // is `""`; `xsi:nil` says `null` for those).
            if element.children.is_empty() && element.attributes.is_empty() && element.text.trim().is_empty() && matches!(inner, XmlShape::Integer | XmlShape::Number | XmlShape::Boolean) {
                return Ok(Value::Null);
            }
            xml_to_json(element, inner)
        }
        XmlShape::Object { .. } | XmlShape::Map(_) => xml_object(element, shape),
        XmlShape::Any if !element.children.is_empty() || !element.attributes.is_empty() => xml_object(element, shape),
        // An element whose shape is an array holds the items (a root array, nested arrays).
        XmlShape::Array { item, .. } => element.children.iter().map(|e| xml_to_json(e, item)).collect::<Result<Vec<_>, _>>().map(Value::Array),
        shape => Ok(xml_scalar(&element.text, shape)),
    }
}

fn xml_object(element: &XmlElement, shape: &'static XmlShape) -> Result<serde_json::Value, String> {
    use serde_json::Value;
    let (fields, other): (&[XmlField], Option<&'static XmlShape>) = match shape {
        XmlShape::Object { fields, other } => (fields, *other),
        XmlShape::Map(inner) => (&[], Some(*inner)),
        _ => (&[], Some(&XmlShape::Any)),
    };
    let mut object = serde_json::Map::new();
    let mut used = vec![false; element.children.len()];
    for field in fields {
        if field.attribute {
            if let Some((_, value)) = element.attributes.iter().find(|(k, _)| k == field.xml) {
                object.insert(field.wire.to_string(), xml_scalar(value, field.shape));
            }
            continue;
        }
        let array = match field.shape {
            XmlShape::Array { item, item_name, wrapped } | XmlShape::Nullable(XmlShape::Array { item, item_name, wrapped }) => Some((*item, *item_name, *wrapped)),
            _ => None,
        };
        let value = match array {
            Some((item, item_name, wrapped)) => {
                let item_name = item_name.unwrap_or(field.xml);
                // Wrapped: one element named after the property, holding the items.
                // Each element is read once, for the first property that claims it.
                let wrapper = element.children.iter().enumerate().position(|(i, c)| !used[i] && c.name == field.xml && (wrapped || item_name != field.xml || xml_looks_wrapped(c, item)));
                match wrapper {
                    Some(i) if xml_nil(&element.children[i]) => {
                        used[i] = true;
                        Some(Value::Null)
                    }
                    Some(i) => {
                        used[i] = true;
                        let items: Vec<&XmlElement> = element.children[i].children.iter().filter(|c| item_name == field.xml || c.name == item_name).collect();
                        Some(Value::Array(items.into_iter().map(|e| xml_to_json(e, item)).collect::<Result<_, _>>()?))
                    }
                    None => {
                        let items: Vec<usize> = element.children.iter().enumerate().filter(|(i, c)| !used[*i] && c.name == item_name).map(|(i, _)| i).collect();
                        if items.is_empty() {
                            None
                        } else if let [one] = items.as_slice()
                            && xml_nil(&element.children[*one])
                            && !matches!(item, XmlShape::Nullable(_))
                        {
                            // One nil element for an array of non-null items: the property is null.
                            used[*one] = true;
                            Some(Value::Null)
                        } else {
                            items.iter().for_each(|i| used[*i] = true);
                            Some(Value::Array(items.into_iter().map(|i| xml_to_json(&element.children[i], item)).collect::<Result<_, _>>()?))
                        }
                    }
                }
            }
            None => {
                let found: Vec<usize> = element.children.iter().enumerate().filter(|(i, c)| !used[*i] && c.name == field.xml).map(|(i, _)| i).collect();
                found.iter().for_each(|i| used[*i] = true);
                match found.as_slice() {
                    // Leniently, an attribute of that name (`<owner name="Ann">`).
                    [] => element.attributes.iter().find(|(k, _)| k == field.xml).map(|(_, v)| xml_scalar(v, field.shape)),
                    [one] => Some(xml_to_json(&element.children[*one], field.shape)?),
                    many => Some(Value::Array(many.iter().map(|i| xml_to_json(&element.children[*i], field.shape)).collect::<Result<_, _>>()?)),
                }
            }
        };
        match value {
            Some(value) => {
                object.insert(field.wire.to_string(), value);
            }
            // A form of XML can't send an empty array: a required one left out is empty.
            None if field.required && array.is_some() => {
                object.insert(field.wire.to_string(), Value::Array(Vec::new()));
            }
            None => {}
        }
    }
    // Other elements and attributes: extra properties (a closed object then rejects them).
    // Repeated elements of one name become one flat array, in order.
    let mut extra: Vec<(&str, Vec<Value>)> = Vec::new();
    let mut index: HashMap<&str, usize> = HashMap::new();
    for (i, child) in element.children.iter().enumerate() {
        if used[i] || object.contains_key(&child.name) {
            continue;
        }
        // A nil element for a nullable array value: the value is `null`.
        if xml_nil(child) && matches!(other, Some(XmlShape::Nullable(XmlShape::Array { .. }))) && !index.contains_key(child.name.as_str()) {
            object.insert(child.name.clone(), Value::Null);
            continue;
        }
        // Extra properties typed as arrays are written as repeated elements: each is an item.
        let shape = match other {
            Some(XmlShape::Array { item, .. }) | Some(XmlShape::Nullable(XmlShape::Array { item, .. })) => *item,
            other => other.unwrap_or(&XmlShape::Any),
        };
        let value = xml_to_json(child, shape)?;
        match index.get(child.name.as_str()) {
            Some(&at) => extra[at].1.push(value),
            None => {
                index.insert(&child.name, extra.len());
                extra.push((&child.name, vec![value]));
            }
        }
    }
    let arrays = matches!(other, Some(XmlShape::Array { .. } | XmlShape::Nullable(XmlShape::Array { .. })));
    for (name, mut values) in extra {
        let value = if values.len() == 1 && !arrays { values.pop().expect("one value") } else { Value::Array(values) };
        object.insert(name.to_string(), value);
    }
    for (key, value) in &element.attributes {
        if key == "nil" || fields.iter().any(|f| f.xml == key) {
            continue;
        }
        if let Some(inner) = other {
            object.insert(key.clone(), xml_scalar(value, inner));
        }
    }
    Ok(Value::Object(object))
}

/// Whether an element named like an array property holds its items (`<tags><tag/></tags>`)
/// rather than being one of them.
fn xml_looks_wrapped(element: &XmlElement, item: &'static XmlShape) -> bool {
    let item_has = |name: &str| matches!(item, XmlShape::Object { fields, .. } if fields.iter().any(|f| f.xml == name));
    element.attributes.is_empty()
        && element.text.trim().is_empty()
        && element.children.first().is_some_and(|first| element.children.iter().all(|c| c.name == first.name) && !item_has(&first.name))
}

fn xml_escape_into(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

fn xml_name(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
    if name.is_empty() || name.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.') { format!("_{name}") } else { name }
}

fn xml_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// A JSON value as an XML document with the root element `root`, written as `shape` says.
#[doc(hidden)]
pub fn json_to_xml(value: &serde_json::Value, shape: &'static XmlShape, root: &XmlRoot) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let name = XmlName { local: root.name, prefix: root.prefix, namespace: root.namespace };
    xml_write(&name, &[], value, shape, true, &mut out);
    out
}

/// An element's or attribute's name as the spec gives it.
#[derive(Clone, Copy)]
struct XmlName<'a> {
    local: &'a str,
    prefix: Option<&'a str>,
    namespace: Option<&'a str>,
}

impl XmlName<'_> {
    fn plain(local: &str) -> XmlName<'_> {
        XmlName { local, prefix: None, namespace: None }
    }
}

/// The opening tag's pieces for `name` in a scope where `bound` prefixes are declared: the
/// written name, and a declaration to add (once per tag, tracked in `declared`). A prefix with
/// no namespace and no binding in scope is dropped, so the name never refers to an undeclared
/// prefix.
fn xml_resolve(name: &XmlName<'_>, bound: &[String], declared: &mut Vec<String>) -> (String, String) {
    let local = xml_name(name.local);
    match (name.prefix.map(xml_name), name.namespace) {
        (Some(prefix), Some(namespace)) => {
            let qualified = format!("{prefix}:{local}");
            if declared.contains(&prefix) {
                return (qualified, String::new());
            }
            declared.push(prefix.clone());
            let mut uri = String::new();
            xml_escape_into(namespace, &mut uri);
            (qualified, format!(" xmlns:{prefix}=\"{uri}\""))
        }
        (Some(prefix), None) if bound.contains(&prefix) || declared.contains(&prefix) => (format!("{prefix}:{local}"), String::new()),
        (None, Some(namespace)) => {
            let mut uri = String::new();
            xml_escape_into(namespace, &mut uri);
            (local, format!(" xmlns=\"{uri}\""))
        }
        _ => (local, String::new()),
    }
}

/// One element. `bound`: the prefixes declared by its ancestors. The root declares the `xsi`
/// namespace that `xsi:nil` uses.
fn xml_write(name: &XmlName<'_>, bound: &[String], value: &serde_json::Value, shape: &'static XmlShape, root: bool, out: &mut String) {
    use serde_json::Value;
    let shape = match shape {
        XmlShape::Nullable(inner) => *inner,
        shape => shape,
    };
    let mut declared: Vec<String> = Vec::new();
    let (tag, decl) = xml_resolve(name, bound, &mut declared);
    let xsi = if root && !declared.iter().any(|p| p == "xsi") && !bound.iter().any(|p| p == "xsi") {
        // Recorded, so an attribute with the `xsi` prefix doesn't declare it again.
        declared.push("xsi".to_string());
        " xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\""
    } else {
        ""
    };
    match value {
        Value::Null => out.push_str(&format!("<{tag}{decl}{xsi} xsi:nil=\"true\"/>")),
        Value::Object(map) => {
            let (fields, other): (&[XmlField], &'static XmlShape) = match shape {
                XmlShape::Object { fields, other } => (fields, other.unwrap_or(&XmlShape::Any)),
                XmlShape::Map(inner) => (&[], *inner),
                _ => (&[], &XmlShape::Any),
            };
            out.push_str(&format!("<{tag}{decl}{xsi}"));
            for field in fields.iter().filter(|f| f.attribute) {
                if let Some(v) = map.get(field.wire).filter(|v| !v.is_null()) {
                    // An attribute without a prefix is in no namespace: a namespace alone is
                    // ignored for it.
                    let attribute = XmlName { local: field.xml, prefix: field.prefix, namespace: field.namespace.filter(|_| field.prefix.is_some()) };
                    let (name, decl) = xml_resolve(&attribute, bound, &mut declared);
                    out.push_str(&format!("{decl} {name}=\""));
                    xml_escape_into(&xml_text(v), out);
                    out.push('"');
                }
            }
            out.push('>');
            let scope: Vec<String> = bound.iter().cloned().chain(declared.iter().cloned()).collect();
            for (key, v) in map {
                match fields.iter().find(|f| f.wire == key) {
                    Some(field) if field.attribute => {}
                    Some(field) => xml_property(&XmlName { local: field.xml, prefix: field.prefix, namespace: field.namespace }, &scope, v, field.shape, out),
                    None => xml_property(&XmlName::plain(key), &scope, v, other, out),
                }
            }
            out.push_str(&format!("</{tag}>"));
        }
        Value::Array(items) => {
            // A root (or nested) array: one element holding the items.
            let (item, item_name) = match shape {
                XmlShape::Array { item, item_name, .. } => (*item, item_name.unwrap_or("item")),
                _ => (&XmlShape::Any, "item"),
            };
            out.push_str(&format!("<{tag}{decl}{xsi}>"));
            let scope: Vec<String> = bound.iter().cloned().chain(declared.iter().cloned()).collect();
            for v in items {
                xml_write(&XmlName::plain(item_name), &scope, v, item, false, out);
            }
            out.push_str(&format!("</{tag}>"));
        }
        scalar => {
            out.push_str(&format!("<{tag}{decl}{xsi}>"));
            xml_escape_into(&xml_text(scalar), out);
            out.push_str(&format!("</{tag}>"));
        }
    }
}

/// A property: an array as repeated elements (each with the property's name), or inside one
/// wrapping element.
fn xml_property(name: &XmlName<'_>, bound: &[String], value: &serde_json::Value, shape: &'static XmlShape, out: &mut String) {
    let array = match shape {
        XmlShape::Array { item, item_name, wrapped } | XmlShape::Nullable(XmlShape::Array { item, item_name, wrapped }) => Some((*item, *item_name, *wrapped)),
        _ => None,
    };
    match (value, array) {
        (serde_json::Value::Array(items), Some((item, item_name, true))) => {
            let mut declared = Vec::new();
            let (tag, decl) = xml_resolve(name, bound, &mut declared);
            out.push_str(&format!("<{tag}{decl}>"));
            let scope: Vec<String> = bound.iter().cloned().chain(declared).collect();
            let item_name = item_name.map_or(XmlName::plain(name.local), XmlName::plain);
            for v in items {
                xml_write(&item_name, &scope, v, item, false, out);
            }
            out.push_str(&format!("</{tag}>"));
        }
        (serde_json::Value::Array(items), Some((item, item_name, false))) => {
            let item_name = item_name.map_or(*name, XmlName::plain);
            for v in items {
                xml_write(&item_name, bound, v, item, false, out);
            }
        }
        (serde_json::Value::Array(items), None) => {
            for v in items {
                xml_write(name, bound, v, &XmlShape::Any, false, out);
            }
        }
        (value, _) => xml_write(name, bound, value, shape, false, out),
    }
}
