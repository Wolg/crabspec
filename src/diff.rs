//! `crabspec diff`: what changed between two versions of a spec, for the clients and servers
//! built from the old one. A change is *breaking* when a client or server written against the
//! old spec can stop working: a request the old spec allowed is now rejected (a new required
//! parameter or property, a narrower type, a tighter constraint), or a response can now hold
//! something the old spec ruled out (a wider type, a removed required property, a new enum
//! value). The rest is compatible.
//!
//! Schemas are compared through `$ref`s (in both documents), with `allOf` members merged;
//! union variants are matched by `$ref` name, else by position. A change crabspec can't judge
//! precisely is reported as breaking, saying so.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value};

use crate::bundle::Spec;
use crate::spec::{escape, get_ref, ref_pointer, strip_null};

/// One difference between two specs.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// Whether clients or servers built from the old spec can break.
    pub breaking: bool,
    /// A stable kebab-case name for the kind of change, e.g. `parameter-required`.
    pub code: &'static str,
    /// `GET /pets/{id}`, or `None` for a change outside operations.
    pub operation: Option<String>,
    /// Where in the new spec (or, for something removed, the old one): a JSON Pointer.
    pub pointer: String,
    pub message: String,
}

impl Change {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "breaking": self.breaking,
            "code": self.code,
            "operation": self.operation,
            "pointer": self.pointer,
            "message": self.message,
        })
    }
}

/// The changes from `old` to `new`, breaking ones first, each group in document order.
pub fn diff(old: &Spec, new: &Spec) -> Vec<Change> {
    let mut d = Differ {
        old: &old.doc,
        new: &new.doc,
        out: Vec::new(),
        seen: HashSet::new(),
    };
    d.operations();
    let mut out = d.out;
    out.sort_by_key(|c| !c.breaking);
    out
}

const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// Which side a schema is read on: a request's schemas break by narrowing, a response's by
/// widening.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Request,
    Response,
}

struct Differ<'a> {
    old: &'a Value,
    new: &'a Value,
    out: Vec<Change>,
    /// Schema pairs (old pointer, new pointer, side) already compared, so recursive schemas end.
    seen: HashSet<(String, String, bool)>,
}

/// An operation in one document: its pointer and the operation object.
struct Op<'a> {
    ptr: String,
    path: &'a str,
    method: &'a str,
    op: &'a Value,
    path_item: &'a Value,
}

/// `/pets/{petId}` and `/pets/{id}` are the same route.
fn route_key(path: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in path.chars() {
        match c {
            '{' => {
                depth += 1;
                if depth == 1 {
                    out.push_str("{}");
                }
            }
            '}' => depth -= 1,
            _ if depth > 0 => {}
            c => out.push(c),
        }
    }
    out
}

fn operations(doc: &Value) -> BTreeMap<(String, String), Op<'_>> {
    let mut out = BTreeMap::new();
    let Some(paths) = doc.get("paths").and_then(Value::as_object) else {
        return out;
    };
    for (path, item) in paths {
        let item = resolve(doc, item);
        for method in METHODS {
            if let Some(op) = item.get(method) {
                out.insert(
                    (route_key(path), method.to_string()),
                    Op {
                        ptr: format!("/paths/{}/{method}", escape(path)),
                        path,
                        method,
                        op,
                        path_item: item,
                    },
                );
            }
        }
    }
    out
}

/// Follows `$ref`s (a few levels) to what they point to.
fn resolve<'v>(doc: &'v Value, mut v: &'v Value) -> &'v Value {
    for _ in 0..16 {
        match get_ref(v)
            .and_then(ref_pointer)
            .and_then(|p| doc.pointer(p))
        {
            Some(target) => v = target,
            None => break,
        }
    }
    v
}

/// The pointer a `$ref` chain ends at, or `ptr` itself.
fn resolved_ptr(doc: &Value, v: &Value, ptr: &str) -> String {
    let mut ptr = ptr.to_string();
    let mut v = v;
    for _ in 0..16 {
        match get_ref(v).and_then(ref_pointer) {
            Some(p) => match doc.pointer(p) {
                Some(target) => {
                    ptr = p.to_string();
                    v = target;
                }
                None => break,
            },
            None => break,
        }
    }
    ptr
}

/// An operation's parameters, path-level ones included (the operation's win), by
/// `(location, name)`, with their pointers.
fn parameters<'v>(doc: &'v Value, op: &Op<'v>) -> BTreeMap<(String, String), (&'v Value, String)> {
    let mut out = BTreeMap::new();
    let path_ptr = op
        .ptr
        .rsplit_once('/')
        .map_or(String::new(), |(p, _)| p.to_string());
    for (source, ptr) in [(op.path_item, path_ptr), (op.op, op.ptr.clone())] {
        if let Some(Value::Array(params)) = source.get("parameters") {
            for (i, p) in params.iter().enumerate() {
                let param = resolve(doc, p);
                let (Some(name), Some(location)) = (
                    param.get("name").and_then(Value::as_str),
                    param.get("in").and_then(Value::as_str),
                ) else {
                    continue;
                };
                // Path parameters by position: renaming one keeps the route.
                let key = match location {
                    "header" => name.to_ascii_lowercase(),
                    "path" => path_position(op.path, name)
                        .map_or_else(|| name.to_string(), |i| format!("#{i}")),
                    _ => name.to_string(),
                };
                out.insert(
                    (location.to_string(), key),
                    (param, format!("{ptr}/parameters/{i}")),
                );
            }
        }
    }
    out
}

/// A parameter's effective `style` and `explode`, with OpenAPI's defaults.
fn serialization(p: &Value, location: &str) -> (String, bool) {
    let style = p
        .get("style")
        .and_then(Value::as_str)
        .unwrap_or(match location {
            "query" | "cookie" => "form",
            _ => "simple",
        });
    let explode = p
        .get("explode")
        .and_then(Value::as_bool)
        .unwrap_or(style == "form");
    (style.to_string(), explode)
}

/// Which `{...}` of the path template names `name`.
fn path_position(path: &str, name: &str) -> Option<usize> {
    let wanted = format!("{{{name}}}");
    let mut i = 0;
    let mut rest = path;
    while let Some(start) = rest.find('{') {
        let end = rest[start..].find('}')? + start;
        if rest[start..=end] == wanted {
            return Some(i);
        }
        i += 1;
        rest = &rest[end + 1..];
    }
    None
}

fn required(v: &Value) -> bool {
    v.get("required").and_then(Value::as_bool).unwrap_or(false)
}

/// The security an operation needs: its own, else the document's. `None`: none.
fn security<'v>(doc: &'v Value, op: &'v Value) -> Option<&'v Vec<Value>> {
    let list = op
        .get("security")
        .or_else(|| doc.get("security"))?
        .as_array()?;
    // `[]` or an alternative `{}`: anonymous access is allowed.
    if list.is_empty()
        || list
            .iter()
            .any(|r| r.as_object().is_some_and(Map::is_empty))
    {
        return None;
    }
    Some(list)
}

fn media_kind(media: &str) -> &'static str {
    let bare = media
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if bare == "application/json" || bare.ends_with("+json") {
        "json"
    } else {
        match bare.as_str() {
            "application/x-www-form-urlencoded" => "form",
            "multipart/form-data" => "multipart",
            _ => "other",
        }
    }
}

impl<'a> Differ<'a> {
    fn push(
        &mut self,
        breaking: bool,
        code: &'static str,
        operation: Option<&str>,
        pointer: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.out.push(Change {
            breaking,
            code,
            operation: operation.map(str::to_string),
            pointer: pointer.into(),
            message: message.into(),
        });
    }

    fn operations(&mut self) {
        let (old, new) = (operations(self.old), operations(self.new));
        for (key, o) in &old {
            let name = format!("{} {}", o.method.to_ascii_uppercase(), o.path);
            match new.get(key) {
                None => self.push(
                    true,
                    "operation-removed",
                    Some(&name),
                    o.ptr.clone(),
                    format!("`{name}` was removed"),
                ),
                Some(n) => {
                    let name = format!("{} {}", n.method.to_ascii_uppercase(), n.path);
                    self.operation(&name, o, n);
                }
            }
        }
        for (key, n) in &new {
            if !old.contains_key(key) {
                let name = format!("{} {}", n.method.to_ascii_uppercase(), n.path);
                self.push(
                    false,
                    "operation-added",
                    Some(&name),
                    n.ptr.clone(),
                    format!("`{name}` was added"),
                );
            }
        }
    }

    fn operation(&mut self, name: &str, o: &Op<'a>, n: &Op<'a>) {
        let op = Some(name);
        // Parameters.
        let (op_params, np_params) = (parameters(self.old, o), parameters(self.new, n));
        for ((location, key), (p, ptr)) in &op_params {
            let label = format!(
                "{location} parameter `{}`",
                p.get("name").and_then(Value::as_str).unwrap_or(key)
            );
            match np_params.get(&(location.clone(), key.clone())) {
                None => self.push(
                    false,
                    "parameter-removed",
                    op,
                    ptr.clone(),
                    format!("{label} was removed (a server ignores it if a client still sends it)"),
                ),
                Some((np, nptr)) => {
                    if required(np) && !required(p) {
                        self.push(
                            true,
                            "parameter-required",
                            op,
                            nptr.clone(),
                            format!("{label} is now required"),
                        );
                    } else if required(p) && !required(np) {
                        self.push(
                            false,
                            "parameter-optional",
                            op,
                            nptr.clone(),
                            format!("{label} is now optional"),
                        );
                    }
                    // How the value is written (`ids=1,2` or `ids=1&ids=2`): another way
                    // breaks clients written for the old one.
                    if serialization(p, location) != serialization(np, location) {
                        self.push(
                            true,
                            "parameter-style-changed",
                            op,
                            nptr.clone(),
                            format!("{label} is now written another way (`style`/`explode`)"),
                        );
                    }
                    if let (Some(os), Some(ns)) = (p.get("schema"), np.get("schema")) {
                        self.schema(
                            op,
                            &label,
                            os,
                            &format!("{ptr}/schema"),
                            ns,
                            &format!("{nptr}/schema"),
                            Side::Request,
                            0,
                        );
                    }
                }
            }
        }
        for ((location, key), (np, nptr)) in &np_params {
            if !op_params.contains_key(&(location.clone(), key.clone())) {
                let label = format!(
                    "{location} parameter `{}`",
                    np.get("name").and_then(Value::as_str).unwrap_or(key)
                );
                if required(np) {
                    self.push(
                        true,
                        "parameter-added-required",
                        op,
                        nptr.clone(),
                        format!("required {label} was added"),
                    );
                } else {
                    self.push(
                        false,
                        "parameter-added",
                        op,
                        nptr.clone(),
                        format!("optional {label} was added"),
                    );
                }
            }
        }
        self.request_body(op, o, n);
        self.responses(op, o, n);
        // Security.
        match (security(self.old, o.op), security(self.new, n.op)) {
            (None, Some(_)) => self.push(
                true,
                "security-added",
                op,
                n.ptr.clone(),
                "authentication is now required",
            ),
            (Some(_), None) => self.push(
                false,
                "security-removed",
                op,
                n.ptr.clone(),
                "authentication is no longer required",
            ),
            (Some(old), Some(new)) => {
                for requirement in old {
                    if !new.contains(requirement) {
                        self.push(
                            true,
                            "security-changed",
                            op,
                            n.ptr.clone(),
                            format!(
                                "the security alternative {requirement} was removed or changed"
                            ),
                        );
                        continue;
                    }
                    // The same names, but a scheme may now read another header or cookie.
                    for name in requirement.as_object().into_iter().flat_map(Map::keys) {
                        let pointer = format!("/components/securitySchemes/{}", escape(name));
                        let (was, now) = (
                            self.old.pointer(&pointer).map(|s| resolve(self.old, s)),
                            self.new.pointer(&pointer).map(|s| resolve(self.new, s)),
                        );
                        if was != now {
                            self.push(
                                true,
                                "security-scheme-changed",
                                op,
                                pointer,
                                format!("the security scheme `{name}` changed"),
                            );
                        }
                    }
                }
            }
            (None, None) => {}
        }
    }

    fn request_body(&mut self, op: Option<&str>, o: &Op<'a>, n: &Op<'a>) {
        let ob = o.op.get("requestBody").map(|b| resolve(self.old, b));
        let nb = n.op.get("requestBody").map(|b| resolve(self.new, b));
        let (optr, nptr) = (
            format!("{}/requestBody", o.ptr),
            format!("{}/requestBody", n.ptr),
        );
        match (ob, nb) {
            (None, Some(nb)) if required(nb) => self.push(
                true,
                "request-body-added-required",
                op,
                nptr,
                "a required request body was added",
            ),
            (None, Some(_)) => self.push(
                false,
                "request-body-added",
                op,
                nptr,
                "an optional request body was added",
            ),
            (Some(_), None) => self.push(
                false,
                "request-body-removed",
                op,
                optr,
                "the request body was removed",
            ),
            (Some(ob), Some(nb)) => {
                if required(nb) && !required(ob) {
                    self.push(
                        true,
                        "request-body-required",
                        op,
                        nptr.clone(),
                        "the request body is now required",
                    );
                }
                let empty = Map::new();
                let oc = ob
                    .get("content")
                    .and_then(Value::as_object)
                    .unwrap_or(&empty);
                let nc = nb
                    .get("content")
                    .and_then(Value::as_object)
                    .unwrap_or(&empty);
                for (media, content) in oc {
                    let same = nc.get(media).or_else(|| {
                        // `application/json; charset=utf-8` and the like.
                        nc.iter()
                            .find(|(m, _)| {
                                media_kind(m) == media_kind(media) && media_kind(media) != "other"
                            })
                            .map(|(_, c)| c)
                    });
                    match same {
                        None => self.push(
                            true,
                            "media-type-removed",
                            op,
                            format!("{optr}/content/{}", escape(media)),
                            format!("request bodies of type `{media}` are no longer accepted"),
                        ),
                        Some(ncontent) => {
                            let nmedia = nc
                                .iter()
                                .find(|(_, c)| std::ptr::eq(*c, ncontent))
                                .map_or(media.as_str(), |(m, _)| m.as_str());
                            if let (os, ns) = (
                                content.get("schema").unwrap_or(&ANY),
                                ncontent.get("schema").unwrap_or(&ANY),
                            ) && (content.get("schema").is_some()
                                || ncontent.get("schema").is_some())
                                // A raw body (CSV, images) is bytes whatever its schema says.
                                && media_kind(media) != "other"
                            {
                                self.schema(
                                    op,
                                    &format!("request body (`{media}`)"),
                                    os,
                                    &format!("{optr}/content/{}/schema", escape(media)),
                                    ns,
                                    &format!("{nptr}/content/{}/schema", escape(nmedia)),
                                    Side::Request,
                                    0,
                                );
                            }
                        }
                    }
                }
                for media in nc.keys() {
                    if !oc.keys().any(|m| {
                        m == media
                            || (media_kind(m) == media_kind(media) && media_kind(m) != "other")
                    }) {
                        self.push(
                            false,
                            "media-type-added",
                            op,
                            format!("{nptr}/content/{}", escape(media)),
                            format!("request bodies of type `{media}` are now accepted"),
                        );
                    }
                }
            }
            (None, None) => {}
        }
    }

    fn responses(&mut self, op: Option<&str>, o: &Op<'a>, n: &Op<'a>) {
        let empty = Map::new();
        let or =
            o.op.get("responses")
                .and_then(Value::as_object)
                .unwrap_or(&empty);
        let nr =
            n.op.get("responses")
                .and_then(Value::as_object)
                .unwrap_or(&empty);
        for (status, response) in or {
            let optr = format!("{}/responses/{}", o.ptr, escape(status));
            let Some(nresponse) = nr.get(status) else {
                self.push(
                    false,
                    "response-removed",
                    op,
                    optr,
                    format!("the `{status}` response was removed"),
                );
                continue;
            };
            let nptr = format!("{}/responses/{}", n.ptr, escape(status));
            let (response, nresponse) = (resolve(self.old, response), resolve(self.new, nresponse));
            let oc = response
                .get("content")
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            let nc = nresponse
                .get("content")
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            for (media, content) in oc {
                let found = nc.get(media).map(|c| (media.as_str(), c)).or_else(|| {
                    nc.iter()
                        .find(|(m, _)| {
                            media_kind(m) == media_kind(media) && media_kind(media) != "other"
                        })
                        .map(|(m, c)| (m.as_str(), c))
                });
                match found {
                    None => self.push(
                        true,
                        "response-media-type-changed",
                        op,
                        format!("{optr}/content/{}", escape(media)),
                        format!("the `{status}` response is no longer `{media}`"),
                    ),
                    Some((nmedia, ncontent)) => {
                        if let (os, ns) = (
                            content.get("schema").unwrap_or(&ANY),
                            ncontent.get("schema").unwrap_or(&ANY),
                        ) && (content.get("schema").is_some()
                            || ncontent.get("schema").is_some())
                            // A raw body (CSV, images) is bytes whatever its schema says.
                            && media_kind(media) != "other"
                        {
                            self.schema(
                                op,
                                &format!("`{status}` response"),
                                os,
                                &format!("{optr}/content/{}/schema", escape(media)),
                                ns,
                                &format!("{nptr}/content/{}/schema", escape(nmedia)),
                                Side::Response,
                                0,
                            );
                        }
                    }
                }
            }
            if oc.is_empty() && !nc.is_empty() {
                self.push(
                    false,
                    "response-body-added",
                    op,
                    nptr.clone(),
                    format!("the `{status}` response now has a body"),
                );
            }
            // Headers a client reads: one that is no longer always sent breaks it.
            if let Some(Value::Object(headers)) = response.get("headers") {
                for (header, h) in headers {
                    let h = resolve(self.old, h);
                    let nh = nresponse
                        .get("headers")
                        .and_then(|hs| hs.get(header))
                        .map(|h| resolve(self.new, h));
                    if required(h) && !nh.is_some_and(required) {
                        self.push(true, "response-header-removed", op, format!("{nptr}/headers/{}", escape(header)), format!("the `{status}` response's required header `{header}` may now be missing"));
                    }
                    if let (Some(os), Some(ns)) =
                        (h.get("schema"), nh.and_then(|nh| nh.get("schema")))
                    {
                        let at = format!("the `{status}` response's header `{header}`");
                        let (optr, nptr) = (
                            format!("{optr}/headers/{}/schema", escape(header)),
                            format!("{nptr}/headers/{}/schema", escape(header)),
                        );
                        self.schema(op, &at, os, &optr, ns, &nptr, Side::Response, 0);
                    }
                }
            }
        }
        for status in nr.keys() {
            if !or.contains_key(status) {
                self.push(false, "response-added", op, format!("{}/responses/{}", n.ptr, escape(status)), format!("a `{status}` response was added (a client built from the old spec reports it as an unexpected status)"));
            }
        }
    }

    /// Compares a schema in the old and new documents, as read on `side`.
    #[allow(clippy::too_many_arguments)]
    fn schema(
        &mut self,
        op: Option<&str>,
        at: &str,
        old: &Value,
        optr: &str,
        new: &Value,
        nptr: &str,
        side: Side,
        depth: usize,
    ) {
        if depth > 64 {
            return;
        }
        let (optr, nptr) = (
            resolved_ptr(self.old, old, optr),
            resolved_ptr(self.new, new, nptr),
        );
        // Keywords beside a `$ref` make it another schema than the target alone.
        let siblings = |v: &Value| match v.as_object() {
            Some(map) if get_ref(v).is_some() && map.len() > 1 => {
                Value::Object(map.clone()).to_string()
            }
            _ => String::new(),
        };
        if !self.seen.insert((
            format!("{optr}{}", siblings(old)),
            format!("{nptr}{}", siblings(new)),
            side == Side::Request,
        )) {
            return;
        }
        let (old, old_null) = normalized(self.old, old);
        let (new, new_null) = normalized(self.new, new);
        let request = side == Side::Request;
        // A change is breaking when a request narrows or a response widens.
        let narrows = |breaking_if_request: bool| {
            if request {
                breaking_if_request
            } else {
                !breaking_if_request
            }
        };

        // Types.
        let (ot, nt) = (types(&old), types(&new));
        if !ot.is_empty() || !nt.is_empty() {
            let covers = |wide: &[String], narrow: &[String]| {
                !wide.is_empty()
                    && narrow.iter().all(|t| {
                        wide.contains(t) || (t == "integer" && wide.iter().any(|w| w == "number"))
                    })
            };
            let changed = if request {
                !nt.is_empty() && (ot.is_empty() || !covers(&nt, &ot))
            } else {
                !ot.is_empty() && (nt.is_empty() || !covers(&ot, &nt))
            };
            if changed {
                self.push(
                    true,
                    "type-changed",
                    op,
                    nptr.clone(),
                    format!(
                        "{at}: the type changed from {} to {}",
                        type_list(&ot),
                        type_list(&nt)
                    ),
                );
                return;
            }
            if ot != nt {
                self.push(
                    false,
                    "type-changed",
                    op,
                    nptr.clone(),
                    format!(
                        "{at}: the type changed from {} to {}",
                        type_list(&ot),
                        type_list(&nt)
                    ),
                );
            }
        }
        // Nullability.
        if old_null != new_null {
            let breaking = narrows(old_null && !new_null);
            let what = if new_null {
                "may now be null"
            } else {
                "may no longer be null"
            };
            self.push(
                breaking,
                "nullable-changed",
                op,
                nptr.clone(),
                format!("{at} {what}"),
            );
        }
        // Enums.
        let (oe, ne) = (enum_values(&old), enum_values(&new));
        match (&oe, &ne) {
            (Some(oe), Some(ne)) => {
                let removed: Vec<&Value> = oe.iter().filter(|v| !ne.contains(v)).collect();
                let added: Vec<&Value> = ne.iter().filter(|v| !oe.contains(v)).collect();
                if !removed.is_empty() {
                    self.push(
                        request,
                        "enum-value-removed",
                        op,
                        nptr.clone(),
                        format!("{at}: {} no longer allowed", values(&removed)),
                    );
                }
                if !added.is_empty() {
                    let note = if request {
                        ""
                    } else {
                        " (a client built from the old spec can't read them)"
                    };
                    self.push(
                        !request,
                        "enum-value-added",
                        op,
                        nptr.clone(),
                        format!("{at}: {} now allowed{note}", values(&added)),
                    );
                }
            }
            (None, Some(_)) => self.push(
                request,
                "enum-added",
                op,
                nptr.clone(),
                format!("{at}: values are now limited to an enum"),
            ),
            (Some(_), None) => self.push(
                !request,
                "enum-removed",
                op,
                nptr.clone(),
                format!("{at}: values are no longer limited to an enum"),
            ),
            (None, None) => {}
        }
        // Bounds: (keyword, a higher value is stricter).
        for (key, higher_stricter) in [
            ("minLength", true),
            ("maxLength", false),
            ("minimum", true),
            ("maximum", false),
            ("exclusiveMinimum", true),
            ("exclusiveMaximum", false),
            ("minItems", true),
            ("maxItems", false),
            ("minProperties", true),
            ("maxProperties", false),
            ("multipleOf", true),
        ] {
            let (ov, nv) = (old.get(key), new.get(key));
            if ov == nv {
                continue;
            }
            let (on, nn) = (ov.and_then(Value::as_f64), nv.and_then(Value::as_f64));
            // Divisors: the multiples of `o` are all multiples of `n` when `o / n` is whole.
            if key == "multipleOf"
                && let (Some(o), Some(n)) = (on, nn)
            {
                let within = |a: f64, b: f64| {
                    let q = a / b;
                    b != 0.0 && (q - q.round()).abs() <= 1e-9 * q.abs().max(1.0)
                };
                let breaking = if request {
                    !within(o, n)
                } else {
                    !within(n, o)
                };
                self.push(
                    breaking,
                    "constraint-changed",
                    op,
                    nptr.clone(),
                    format!("{at}: `multipleOf` changed from {o} to {n}"),
                );
                continue;
            }
            let stricter = match (on, nn) {
                (None, Some(_)) => true,
                (Some(_), None) => false,
                (Some(o), Some(n)) => {
                    if higher_stricter {
                        n > o
                    } else {
                        n < o
                    }
                }
                // The 3.0 boolean forms of `exclusiveMinimum`/`exclusiveMaximum`.
                (None, None) => nv == Some(&Value::Bool(true)),
            };
            let describe = |v: Option<&Value>| v.map_or("none".to_string(), Value::to_string);
            self.push(
                narrows(stricter),
                "constraint-changed",
                op,
                nptr.clone(),
                format!(
                    "{at}: `{key}` changed from {} to {}",
                    describe(ov),
                    describe(nv)
                ),
            );
        }
        for key in ["pattern", "format"] {
            let (ov, nv) = (old.get(key), new.get(key));
            if ov != nv {
                // Another pattern or format can reject old values and allow new ones alike.
                let breaking = match (ov, nv) {
                    (None, Some(_)) => request,
                    (Some(_), None) => !request,
                    _ => true,
                };
                let describe = |v: Option<&Value>| v.map_or("none".to_string(), Value::to_string);
                self.push(
                    breaking,
                    "constraint-changed",
                    op,
                    nptr.clone(),
                    format!(
                        "{at}: `{key}` changed from {} to {}",
                        describe(ov),
                        describe(nv)
                    ),
                );
            }
        }
        let unique = |s: &Value| s.get("uniqueItems").is_some_and(|v| v == true);
        if unique(&old) && !unique(&new) {
            self.push(
                !request,
                "constraint-changed",
                op,
                nptr.clone(),
                format!("{at}: items no longer have to be unique"),
            );
        }
        if !unique(&old) && unique(&new) {
            self.push(
                request,
                "constraint-changed",
                op,
                nptr.clone(),
                format!("{at}: items must now be unique"),
            );
        }
        // Objects.
        let empty = Map::new();
        let op_props = old
            .get("properties")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let np_props = new
            .get("properties")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let (oreq, nreq) = (required_set(&old), required_set(&new));
        let old_closed = old.get("additionalProperties") == Some(&Value::Bool(false));
        let new_closed = new.get("additionalProperties") == Some(&Value::Bool(false));
        for (name, os) in op_props {
            let label = format!("{at}: property `{name}`");
            let optr_p = format!("{optr}/properties/{}", escape(name));
            match np_props.get(name) {
                None => {
                    let breaking = if request {
                        new_closed
                    } else {
                        oreq.contains(name.as_str())
                    };
                    let note = match (request, breaking) {
                        (true, true) => " (the object is closed: sending it is now rejected)",
                        (false, true) => {
                            " (it was required: a client built from the old spec can't read the response)"
                        }
                        _ => "",
                    };
                    self.push(
                        breaking,
                        "property-removed",
                        op,
                        optr_p,
                        format!("{label} was removed{note}"),
                    );
                }
                Some(ns) => {
                    let nptr_p = format!("{nptr}/properties/{}", escape(name));
                    self.schema(op, &label, os, &optr_p, ns, &nptr_p, side, depth + 1);
                }
            }
        }
        for (name, _) in np_props {
            if !op_props.contains_key(name) {
                let label = format!("{at}: property `{name}`");
                let nptr_p = format!("{nptr}/properties/{}", escape(name));
                let breaking = if request {
                    nreq.contains(name.as_str())
                } else {
                    old_closed
                };
                let code = if request && nreq.contains(name.as_str()) {
                    "property-added-required"
                } else {
                    "property-added"
                };
                self.push(
                    breaking,
                    code,
                    op,
                    nptr_p,
                    format!(
                        "{label} was added{}",
                        if breaking && !request {
                            " (the object was closed: a client built from the old spec rejects it)"
                        } else if breaking {
                            " as required"
                        } else {
                            ""
                        }
                    ),
                );
            }
        }
        for name in nreq.difference(&oreq) {
            if op_props.contains_key(*name) {
                self.push(
                    request,
                    "property-required",
                    op,
                    format!("{nptr}/required"),
                    format!("{at}: property `{name}` is now required"),
                );
            }
        }
        for name in oreq.difference(&nreq) {
            if np_props.contains_key(*name) {
                self.push(
                    !request,
                    "property-optional",
                    op,
                    format!("{nptr}/required"),
                    format!(
                        "{at}: property `{name}` is no longer required{}",
                        if request {
                            ""
                        } else {
                            " (a client built from the old spec expects it)"
                        }
                    ),
                );
            }
        }
        if old_closed != new_closed {
            let breaking = narrows(new_closed);
            let what = if new_closed {
                "no longer allows"
            } else {
                "now allows"
            };
            self.push(
                breaking,
                "additional-properties-changed",
                op,
                nptr.clone(),
                format!("{at} {what} properties beyond those listed"),
            );
        }
        // Extra properties allowed with any value, then only with a schema's (or the reverse).
        let any_extra = |s: &Value| {
            matches!(
                s.get("additionalProperties"),
                None | Some(Value::Bool(true))
            )
        };
        let typed_extra = |s: &Value| s.get("additionalProperties").is_some_and(Value::is_object);
        if any_extra(&old) && typed_extra(&new) {
            self.push(
                request,
                "additional-properties-changed",
                op,
                nptr.clone(),
                format!("{at}: properties beyond those listed now need a schema"),
            );
        } else if typed_extra(&old) && any_extra(&new) {
            self.push(
                !request,
                "additional-properties-changed",
                op,
                nptr.clone(),
                format!("{at}: properties beyond those listed may now hold any value"),
            );
        }
        // Items now constrained (or no longer).
        match (old.get("items").is_some(), new.get("items").is_some()) {
            (false, true) if types(&new).iter().any(|t| t == "array") => self.push(
                request,
                "items-changed",
                op,
                nptr.clone(),
                format!("{at}: items now have a schema"),
            ),
            (true, false) => self.push(
                !request,
                "items-changed",
                op,
                nptr.clone(),
                format!("{at}: items no longer have a schema"),
            ),
            _ => {}
        }
        // `dependentRequired`: keys needed when another is present.
        let dependencies = |s: &Value| -> Vec<(String, String)> {
            s.get("dependentRequired")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .flat_map(|(k, list)| {
                    list.as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .map(move |r| (k.clone(), r.to_string()))
                })
                .collect()
        };
        let (od, nd) = (dependencies(&old), dependencies(&new));
        for (key, needed) in nd.iter().filter(|d| !od.contains(d)) {
            self.push(
                request,
                "dependency-added",
                op,
                nptr.clone(),
                format!("{at}: `{needed}` is now required when `{key}` is present"),
            );
        }
        for (key, needed) in od.iter().filter(|d| !nd.contains(d)) {
            self.push(
                !request,
                "dependency-removed",
                op,
                nptr.clone(),
                format!("{at}: `{needed}` is no longer required when `{key}` is present"),
            );
        }
        // Items and map values.
        for key in ["items", "additionalProperties"] {
            if let (Some(os), Some(ns)) = (old.get(key), new.get(key))
                && os.is_object()
                && ns.is_object()
            {
                let label = if key == "items" {
                    format!("{at}: items")
                } else {
                    format!("{at}: values")
                };
                self.schema(
                    op,
                    &label,
                    os,
                    &format!("{optr}/{key}"),
                    ns,
                    &format!("{nptr}/{key}"),
                    side,
                    depth + 1,
                );
            }
        }
        // Unions.
        for key in ["oneOf", "anyOf"] {
            let (ov, nv) = (
                old.get(key).and_then(Value::as_array),
                new.get(key).and_then(Value::as_array),
            );
            match (ov, nv) {
                (Some(ov), Some(nv)) => {
                    let name_of = |v: &Value| {
                        get_ref(v).map(|r| r.rsplit('/').next().unwrap_or(r).to_string())
                    };
                    let mut matched = HashSet::new();
                    for (i, ovariant) in ov.iter().enumerate() {
                        let found = match name_of(ovariant) {
                            Some(name) => nv
                                .iter()
                                .position(|v| name_of(v).as_deref() == Some(name.as_str())),
                            None => (i < nv.len() && name_of(&nv[i]).is_none()).then_some(i),
                        };
                        let label = format!(
                            "{at}: `{key}` variant {}",
                            name_of(ovariant).unwrap_or_else(|| (i + 1).to_string())
                        );
                        match found {
                            Some(j) => {
                                matched.insert(j);
                                self.schema(
                                    op,
                                    &label,
                                    ovariant,
                                    &format!("{optr}/{key}/{i}"),
                                    &nv[j],
                                    &format!("{nptr}/{key}/{j}"),
                                    side,
                                    depth + 1,
                                );
                            }
                            None => self.push(
                                request,
                                "variant-removed",
                                op,
                                format!("{optr}/{key}/{i}"),
                                format!("{label} was removed"),
                            ),
                        }
                    }
                    // A `oneOf` rejects a value two variants accept: a new variant that overlaps
                    // another can reject requests that were valid.
                    let overlap = (key == "oneOf")
                        .then(|| crate::overlap::oneof_ambiguity(self.new, nv))
                        .flatten();
                    for (j, nvariant) in nv.iter().enumerate() {
                        if !matched.contains(&j) {
                            let label = format!(
                                "{at}: `{key}` variant {}",
                                name_of(nvariant).unwrap_or_else(|| (j + 1).to_string())
                            );
                            let overlaps = overlap.is_some_and(|(a, b, _)| a == j || b == j);
                            let note = if overlaps && request {
                                " (it can match the same values as another variant, which `oneOf` then rejects)"
                            } else {
                                ""
                            };
                            self.push(
                                !request || overlaps,
                                "variant-added",
                                op,
                                format!("{nptr}/{key}/{j}"),
                                format!("{label} was added{note}"),
                            );
                        }
                    }
                }
                (None, Some(_)) | (Some(_), None) => {
                    self.push(
                        true,
                        "schema-changed",
                        op,
                        nptr.clone(),
                        format!(
                            "{at}: `{key}` was {}; crabspec can't compare the two precisely",
                            if nv.is_some() { "added" } else { "removed" }
                        ),
                    );
                }
                (None, None) => {}
            }
        }
    }
}

/// A schema with its `$ref`s followed (also one left once `null` is taken out of a union),
/// `allOf` merged, and `null` taken out: whether it allows `null`.
fn normalized(doc: &Value, v: &Value) -> (Value, bool) {
    let (mut schema, mut nullable) = strip_null(&flatten(doc, &with_siblings(doc, v)));
    for _ in 0..4 {
        if get_ref(&schema).is_none() {
            break;
        }
        let (next, null) = strip_null(&flatten(doc, &with_siblings(doc, &schema)));
        schema = next;
        nullable |= null;
    }
    // OpenAPI 3.0's `minimum: 0, exclusiveMinimum: true` is 3.1's `exclusiveMinimum: 0`.
    if let Value::Object(map) = &mut schema {
        for (bound, exclusive) in [
            ("minimum", "exclusiveMinimum"),
            ("maximum", "exclusiveMaximum"),
        ] {
            if map.get(exclusive) == Some(&Value::Bool(true))
                && let Some(value) = map.remove(bound)
            {
                map.insert(exclusive.to_string(), value);
            } else if map.get(exclusive) == Some(&Value::Bool(false)) {
                map.remove(exclusive);
            }
        }
    }
    (schema, nullable)
}

/// The schema of a media type without one: anything.
const ANY: Value = Value::Bool(true);

/// What a `$ref` points to, with the keywords written beside it (OpenAPI 3.1) on top.
fn with_siblings(doc: &Value, v: &Value) -> Value {
    let target = resolve(doc, v);
    match v.as_object() {
        Some(map) if get_ref(v).is_some() && map.len() > 1 => {
            let mut out = target.as_object().cloned().unwrap_or_default();
            for (k, value) in map {
                if k != "$ref" {
                    out.insert(k.clone(), value.clone());
                }
            }
            Value::Object(out)
        }
        _ => target.clone(),
    }
}

/// `allOf` members merged into one schema: properties, `required`, closedness and the
/// constraints of every member (the later member's keyword wins where both have one).
fn flatten(doc: &Value, schema: &Value) -> Value {
    fn walk(
        doc: &Value,
        schema: &Value,
        out: &mut Map<String, Value>,
        depth: usize,
        seen: &mut HashSet<String>,
    ) {
        if depth > 16 {
            return;
        }
        // Each referenced schema is merged once: repeats and cycles add nothing more.
        if let Some(target) = get_ref(schema).and_then(ref_pointer)
            && !seen.insert(target.to_string())
        {
            return;
        }
        let schema = resolve(doc, schema);
        let Value::Object(map) = schema else { return };
        if let Some(Value::Array(members)) = map.get("allOf") {
            for member in members {
                walk(doc, member, out, depth + 1, seen);
            }
        }
        for (key, value) in map {
            match key.as_str() {
                "allOf" | "$ref" => {}
                "properties" => {
                    let props = out
                        .entry("properties")
                        .or_insert_with(|| Value::Object(Map::new()));
                    if let (Value::Object(props), Value::Object(more)) = (props, value) {
                        for (k, v) in more {
                            // Redefined by a later member: both definitions apply, as in the
                            // generated code.
                            let merged = match props.remove(k) {
                                Some(earlier) => {
                                    flatten(doc, &serde_json::json!({ "allOf": [earlier, v] }))
                                }
                                None => v.clone(),
                            };
                            props.insert(k.clone(), merged);
                        }
                    }
                }
                "required" => {
                    let list = out
                        .entry("required")
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let (Value::Array(list), Value::Array(more)) = (list, value) {
                        for v in more {
                            if !list.contains(v) {
                                list.push(v.clone());
                            }
                        }
                    }
                }
                _ => {
                    let merged = match out.get(key) {
                        Some(earlier) => stricter(key, earlier, value),
                        None => value.clone(),
                    };
                    out.insert(key.clone(), merged);
                }
            }
        }
    }
    if schema.get("allOf").is_none() {
        return schema.clone();
    }
    let mut out = Map::new();
    walk(doc, schema, &mut out, 0, &mut HashSet::new());
    Value::Object(out)
}

/// One keyword two `allOf` members both set: the stricter where that is clear (bounds, enums,
/// `uniqueItems`), else the later one.
fn stricter(key: &str, earlier: &Value, later: &Value) -> Value {
    let (a, b) = (earlier.as_f64(), later.as_f64());
    match key {
        "minLength" | "minItems" | "minProperties" | "minimum" | "exclusiveMinimum"
            if a.is_some() && b.is_some() =>
        {
            if a >= b {
                earlier.clone()
            } else {
                later.clone()
            }
        }
        "maxLength" | "maxItems" | "maxProperties" | "maximum" | "exclusiveMaximum"
            if a.is_some() && b.is_some() =>
        {
            if a <= b {
                earlier.clone()
            } else {
                later.clone()
            }
        }
        "uniqueItems" | "exclusiveMinimum" | "exclusiveMaximum" => {
            Value::Bool(earlier == &Value::Bool(true) || later == &Value::Bool(true))
        }
        "enum" => match (earlier.as_array(), later.as_array()) {
            (Some(a), Some(b)) => {
                Value::Array(a.iter().filter(|v| b.contains(v)).cloned().collect())
            }
            _ => later.clone(),
        },
        _ => later.clone(),
    }
}

fn types(s: &Value) -> Vec<String> {
    let mut out: Vec<String> = match s.get("type") {
        Some(Value::String(t)) => vec![t.clone()],
        Some(Value::Array(ts)) => ts
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    out.sort();
    out
}

fn type_list(types: &[String]) -> String {
    if types.is_empty() {
        "any".to_string()
    } else {
        format!("`{}`", types.join(" | "))
    }
}

fn enum_values(s: &Value) -> Option<Vec<Value>> {
    match (s.get("enum"), s.get("const")) {
        (_, Some(c)) => Some(vec![c.clone()]),
        (Some(Value::Array(values)), None) => {
            Some(values.iter().filter(|v| !v.is_null()).cloned().collect())
        }
        _ => None,
    }
}

fn values(values: &[&Value]) -> String {
    let shown: Vec<String> = values.iter().take(10).map(|v| v.to_string()).collect();
    let more = values.len().saturating_sub(10);
    let list = shown.join(", ");
    match (values.len(), more) {
        (1, _) => format!("{list} is"),
        (_, 0) => format!("{list} are"),
        _ => format!("{list} and {more} more are"),
    }
}

fn required_set(s: &Value) -> HashSet<&str> {
    s.get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes(old: &str, new: &str) -> Vec<(bool, &'static str, String)> {
        let (old, new) = (Spec::parse(old).unwrap(), Spec::parse(new).unwrap());
        diff(&old, &new)
            .into_iter()
            .map(|c| (c.breaking, c.code, c.message))
            .collect()
    }

    const BASE: &str = r##"
openapi: 3.0.3
info: {title: t, version: "1"}
paths:
  /pets/{petId}:
    get:
      operationId: getPet
      parameters:
        - {name: petId, in: path, required: true, schema: {type: integer}}
        - {name: verbose, in: query, schema: {type: boolean}}
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema: {$ref: "#/components/schemas/Pet"}
  /pets:
    post:
      operationId: createPet
      requestBody:
        required: true
        content:
          application/json:
            schema: {$ref: "#/components/schemas/NewPet"}
      responses:
        "201": {description: created}
components:
  schemas:
    Pet:
      type: object
      required: [id, name]
      properties:
        id: {type: integer}
        name: {type: string}
        status: {type: string, enum: [available, sold]}
        tag: {type: string}
    NewPet:
      type: object
      required: [name]
      properties:
        name: {type: string, maxLength: 50}
        tag: {type: string}
"##;

    #[test]
    fn the_same_spec_has_no_changes() {
        assert!(changes(BASE, BASE).is_empty());
    }

    #[test]
    fn requests_break_by_narrowing() {
        let new = BASE
            .replace("name: {type: string, maxLength: 50}", "name: {type: string, maxLength: 20}")
            .replace("      required: [name]\n      properties:\n        name: {type: string, maxLength", "      required: [name, tag]\n      properties:\n        name: {type: string, maxLength")
            .replace("{name: verbose, in: query, schema: {type: boolean}}", "{name: verbose, in: query, required: true, schema: {type: boolean}}");
        let found = changes(BASE, &new);
        let codes: Vec<(bool, &str)> = found.iter().map(|(b, c, _)| (*b, *c)).collect();
        assert!(codes.contains(&(true, "parameter-required")), "{found:?}");
        assert!(codes.contains(&(true, "constraint-changed")), "{found:?}");
        assert!(codes.contains(&(true, "property-required")), "{found:?}");
        // Loosening a request is fine.
        let looser = BASE.replace(
            "name: {type: string, maxLength: 50}",
            "name: {type: string, maxLength: 80}",
        );
        assert_eq!(changes(BASE, &looser), vec![(false, "constraint-changed", "request body (`application/json`): property `name`: `maxLength` changed from 50 to 80".to_string())]);
    }

    #[test]
    fn responses_break_by_widening() {
        let new = BASE
            .replace(
                "status: {type: string, enum: [available, sold]}",
                "status: {type: string, enum: [available, sold, pending]}",
            )
            .replace("      required: [id, name]\n", "      required: [id]\n")
            .replace("        tag: {type: string}\n    NewPet", "    NewPet");
        let found = changes(BASE, &new);
        let codes: Vec<(bool, &str)> = found.iter().map(|(b, c, _)| (*b, *c)).collect();
        assert!(codes.contains(&(true, "enum-value-added")), "{found:?}");
        assert!(codes.contains(&(true, "property-optional")), "{found:?}");
        // An optional response property removed: a client reads `None`.
        assert!(codes.contains(&(false, "property-removed")), "{found:?}");
    }

    #[test]
    fn operations_parameters_and_security() {
        let new = BASE
            .replace("  /pets:\n    post:", "  /animals:\n    post:")
            .replace("/pets/{petId}", "/pets/{id}")
            .replace("name: petId", "name: id")
            .replace("      operationId: getPet\n", "      operationId: getPet\n      security: [{key: []}]\n")
            .replace("{name: verbose, in: query, schema: {type: boolean}}", "{name: verbose, in: query, schema: {type: boolean}}\n        - {name: lang, in: header, required: true, schema: {type: string}}");
        let found = changes(BASE, &new);
        let codes: Vec<(bool, &str)> = found.iter().map(|(b, c, _)| (*b, *c)).collect();
        // A renamed path parameter is the same route and the same parameter.
        assert!(!found.iter().any(|c| c.2.contains("petId")), "{found:?}");
        assert!(codes.contains(&(true, "operation-removed")), "{found:?}");
        assert!(codes.contains(&(false, "operation-added")), "{found:?}");
        assert!(codes.contains(&(true, "security-added")), "{found:?}");
        assert!(
            codes.contains(&(true, "parameter-added-required")),
            "{found:?}"
        );
        // Breaking changes come first.
        assert!(found.iter().position(|c| !c.0) > found.iter().rposition(|c| c.0));
    }

    #[test]
    fn divisors_siblings_maps_and_schemes() {
        let spec = |body: &str, scheme: &str| {
            format!(
                "openapi: 3.1.0\ninfo: {{title: t, version: '1'}}\npaths:\n  /x:\n    post:\n      security: [{{key: []}}]\n      requestBody:\n        content:\n          application/json:\n            schema: {body}\n      responses:\n        '204': {{description: ok}}\ncomponents:\n  securitySchemes:\n    key: {{type: apiKey, in: header, name: {scheme}}}\n  schemas:\n    Name: {{type: string}}\n"
            )
        };
        let found = |a: &str, b: &str| changes(&spec(a, "X-Key"), &spec(b, "X-Key"));
        // Multiples of 4 are multiples of 2, not the reverse.
        assert!(
            found(
                "{type: integer, multipleOf: 2}",
                "{type: integer, multipleOf: 4}"
            )[0]
            .0
        );
        assert!(
            !found(
                "{type: integer, multipleOf: 4}",
                "{type: integer, multipleOf: 2}"
            )[0]
            .0
        );
        // Keywords beside a `$ref` count.
        let tighter = found(
            "{$ref: '#/components/schemas/Name', maxLength: 20}",
            "{$ref: '#/components/schemas/Name', maxLength: 10}",
        );
        assert!(tighter.len() == 1 && tighter[0].0, "{tighter:?}");
        // Extra properties that now need a schema.
        assert!(
            found(
                "{type: object}",
                "{type: object, additionalProperties: {type: string}}"
            )
            .iter()
            .any(|c| c.0 && c.1 == "additional-properties-changed")
        );
        // The same scheme name reading another header.
        let moved = changes(
            &spec("{type: string}", "X-Key"),
            &spec("{type: string}", "X-Token"),
        );
        assert!(
            moved
                .iter()
                .any(|c| c.0 && c.1 == "security-scheme-changed"),
            "{moved:?}"
        );
        // Self-references in `allOf` end quickly.
        let looping = "{allOf: [{$ref: '#/components/schemas/Name'}, {$ref: '#/components/schemas/Name'}, {$ref: '#/components/schemas/Name'}, {$ref: '#/components/schemas/Name'}]}";
        assert!(found(looping, looping).is_empty());
    }

    #[test]
    fn a_tightened_all_of_member_is_breaking() {
        let spec = |max: u32| {
            format!(
                "openapi: 3.0.3\ninfo: {{title: t, version: '1'}}\npaths:\n  /x:\n    post:\n      requestBody:\n        content:\n          application/json:\n            schema: {{$ref: '#/components/schemas/Narrow'}}\n      responses:\n        '204': {{description: ok}}\ncomponents:\n  schemas:\n    Base:\n      type: object\n      properties:\n        name: {{type: string, maxLength: {max}}}\n    Narrow:\n      allOf:\n        - $ref: '#/components/schemas/Base'\n        - type: object\n          properties:\n            name: {{type: string, minLength: 1}}\n"
            )
        };
        let found = changes(&spec(20), &spec(10));
        assert!(
            found.iter().any(|c| c.0 && c.2.contains("maxLength")),
            "{found:?}"
        );
    }

    #[test]
    fn parameter_styles_and_header_schemas() {
        let spec = |explode: bool, header: &str| {
            format!(
                "openapi: 3.0.3\ninfo: {{title: t, version: '1'}}\npaths:\n  /x:\n    get:\n      parameters:\n        - {{name: ids, in: query, explode: {explode}, schema: {{type: array, items: {{type: integer}}}}}}\n      responses:\n        '200':\n          description: ok\n          headers:\n            X-Count: {{required: true, schema: {{type: {header}}}}}\n"
            )
        };
        let found = changes(&spec(false, "integer"), &spec(true, "integer"));
        assert!(
            found
                .iter()
                .any(|c| c.0 && c.1 == "parameter-style-changed"),
            "{found:?}"
        );
        let found = changes(&spec(false, "integer"), &spec(false, "string"));
        assert!(
            found.iter().any(|c| c.0 && c.1 == "type-changed"),
            "{found:?}"
        );
    }

    #[test]
    fn recursive_schemas_end() {
        let spec = |extra: &str| {
            format!(
                "openapi: 3.0.3\ninfo: {{title: t, version: '1'}}\npaths:\n  /n:\n    get:\n      responses:\n        '200':\n          description: ok\n          content:\n            application/json:\n              schema: {{$ref: '#/components/schemas/Node'}}\ncomponents:\n  schemas:\n    Node:\n      type: object\n      properties:\n        children: {{type: array, items: {{$ref: '#/components/schemas/Node'}}}}{extra}\n"
            )
        };
        let found = changes(&spec(""), &spec("\n        label: {type: string}"));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].1, "property-added");
    }
}
