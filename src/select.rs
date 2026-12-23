//! Selective generation (`--tag`, `--operation`): the spec is cut down to the chosen
//! operations and the components they reach before anything is lowered, so models, routes and
//! diagnostics cover only that part of the API.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, bail};
use serde_json::{Map, Value};

use crate::bundle::Spec;
use crate::ir::FormatTypes;

const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// An operation: (path, method).
type OpKey = (String, String);

/// Which operations to generate. Empty means all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    /// Operations with any of these tags (case ignored), or generated in a module of this name
    /// (`crabspec operations` shows it). An untagged operation also matches `default`.
    pub tags: Vec<String>,
    /// Operations with one of these `operationId`s, or trait method names.
    pub operations: Vec<String>,
    /// Generate the spec's `webhooks` as operations to receive (`--webhooks`): each at
    /// `/<name>`, tagged `webhooks`, so `--tag webhooks` keeps only them.
    pub webhooks: bool,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.tags.is_empty() && self.operations.is_empty() && !self.webhooks
    }
}

/// Moves the spec's `webhooks` into `paths`, at `/<name>` (or `/webhooks/<name>` if that
/// path is taken), each operation tagged `webhooks`.
fn receive_webhooks(doc: &mut Value) -> Result<()> {
    // The document as it was, `webhooks` included, for `$ref`s between path items.
    let original = doc.clone();
    let Some(Value::Object(webhooks)) = doc.as_object_mut().and_then(|d| d.remove("webhooks"))
    else {
        return Ok(());
    };
    let root = doc.as_object_mut().expect("an object");
    // Follows a path item's `$ref`s (a few hops) to the one they name.
    let resolve = |mut item: Value| -> Value {
        for _ in 0..8 {
            match item
                .get("$ref")
                .and_then(Value::as_str)
                .and_then(|r| r.strip_prefix('#'))
                .and_then(|p| original.pointer(p))
            {
                Some(target) => item = target.clone(),
                None => break,
            }
        }
        item
    };
    let paths = root
        .entry("paths")
        .or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(paths) = paths else {
        bail!("`paths` is not an object");
    };
    for (name, item) in webhooks {
        // A `$ref`'d path item is copied in, so its operations can be tagged.
        let mut item = resolve(item);
        let segment: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "-._~".contains(c) {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let path = [format!("/{segment}"), format!("/webhooks/{segment}")]
            .into_iter()
            .find(|p| !paths.contains_key(p));
        let Some(path) = path else {
            bail!(
                "webhook `{name}`: both `/{segment}` and `/webhooks/{segment}` are taken by paths"
            );
        };
        if let Value::Object(item) = &mut item {
            for method in METHODS {
                if let Some(Value::Object(op)) = item.get_mut(method) {
                    op.insert(
                        "tags".into(),
                        Value::Array(vec![Value::String("webhooks".into())]),
                    );
                }
            }
        }
        paths.insert(path, item);
    }
    Ok(())
}

impl Spec {
    /// Cuts the spec down to the operations `selection` picks and the components they use
    /// (`$ref`s, discriminator mappings and subtypes, security schemes), keeping every pointer
    /// as it was. Fails, naming what is available, if a tag or operation matches nothing.
    pub fn select(&mut self, selection: &Selection) -> Result<()> {
        if selection.webhooks {
            receive_webhooks(&mut self.doc)?;
        }
        if selection.tags.is_empty() && selection.operations.is_empty() {
            return Ok(());
        }
        let api = crate::lower_spec(self, FormatTypes::default());
        let modules = crate::emit_server::tag_modules(&api);
        // The lowered operation at each (path, method), for method names and modules.
        let lowered: BTreeMap<(&str, &str), &crate::ir::Operation> = api
            .operations
            .iter()
            .map(|op| ((op.path.as_str(), op.http_method.as_str()), op))
            .collect();
        let mut used_tags = BTreeSet::new();
        let mut used_ops = BTreeSet::new();
        let mut keep: BTreeSet<(String, String)> = BTreeSet::new();
        let mut by_id: BTreeMap<String, Vec<OpKey>> = BTreeMap::new();
        // With each operation's label for messages.
        let mut by_method: BTreeMap<String, Vec<(OpKey, String)>> = BTreeMap::new();
        let mut all_tags = BTreeSet::new();
        let mut all_ids = Vec::new();
        let paths = self.doc.get("paths").and_then(Value::as_object);
        for (path, item) in paths.into_iter().flatten() {
            let item = path_item(&self.doc, item);
            for method in METHODS {
                let Some(op) = item.get(method).filter(|op| op.is_object()) else {
                    continue;
                };
                let lowered = lowered.get(&(path.as_str(), method)).copied();
                let mut tags: Vec<String> = op
                    .get("tags")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
                if tags.is_empty() {
                    tags.push("default".into());
                }
                // The module its trait is generated in, as `crabspec operations` shows it.
                if let Some(op) = lowered {
                    tags.push(modules[op.group.as_str()].clone());
                }
                let mut ids: Vec<String> = op
                    .get("operationId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .into_iter()
                    .collect();
                if let Some(op) = lowered {
                    ids.push(op.operation_id.clone());
                }
                let method_name = lowered.map(|op| op.method_name.clone());
                all_tags.extend(tags.iter().cloned());
                all_ids.push(
                    ids.first()
                        .cloned()
                        .unwrap_or_else(|| format!("{} {path}", method.to_uppercase())),
                );
                let mut picked = false;
                for wanted in &selection.tags {
                    if tags.iter().any(|t| t.eq_ignore_ascii_case(wanted)) {
                        used_tags.insert(wanted.clone());
                        picked = true;
                    }
                }
                let key = (path.clone(), method.to_string());
                for wanted in &selection.operations {
                    if ids.iter().any(|id| id == wanted) {
                        by_id.entry(wanted.clone()).or_default().push(key.clone());
                    }
                    if method_name.as_ref() == Some(wanted) {
                        let label = ids
                            .first()
                            .cloned()
                            .unwrap_or_else(|| format!("{} {path}", method.to_uppercase()));
                        by_method
                            .entry(wanted.clone())
                            .or_default()
                            .push((key.clone(), label));
                    }
                }
                if picked {
                    keep.insert(key);
                }
            }
        }
        // An operationId wins over a method name; a method name in several traits is
        // ambiguous.
        for wanted in &selection.operations {
            if let Some(keys) = by_id.remove(wanted) {
                keep.extend(keys);
                used_ops.insert(wanted.clone());
            } else if let Some(matches) = by_method.remove(wanted) {
                if matches.len() > 1 {
                    let labels: Vec<String> =
                        matches.iter().map(|(_, l)| format!("`{l}`")).collect();
                    bail!(
                        "`{wanted}` is the method name of several operations ({}); select one by its operationId",
                        labels.join(", ")
                    );
                }
                keep.extend(matches.into_iter().map(|(k, _)| k));
                used_ops.insert(wanted.clone());
            }
        }
        let unknown_tags: Vec<&String> = selection
            .tags
            .iter()
            .filter(|t| !used_tags.contains(*t))
            .collect();
        if !unknown_tags.is_empty() {
            let names: Vec<String> = unknown_tags.iter().map(|t| format!("`{t}`")).collect();
            let known: Vec<String> = all_tags.into_iter().collect();
            bail!(
                "no operation has tag {}; tags: {}",
                names.join(", "),
                listed(&known)
            );
        }
        let unknown_ops: Vec<&String> = selection
            .operations
            .iter()
            .filter(|o| !used_ops.contains(*o))
            .collect();
        if !unknown_ops.is_empty() {
            let names: Vec<String> = unknown_ops.iter().map(|o| format!("`{o}`")).collect();
            bail!(
                "no operation {}; operation ids: {} (`crabspec operations <spec>` lists them)",
                names.join(", "),
                listed(&all_ids)
            );
        }
        self.doc = prune(&self.doc, &keep)?;
        Ok(())
    }
}

/// The first 20 names, and how many more.
fn listed(names: &[String]) -> String {
    let mut out = names
        .iter()
        .take(20)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > 20 {
        out.push_str(&format!(" and {} more", names.len() - 20));
    }
    out
}

/// A path item, following a local `$ref` (`#/components/pathItems/Pets`, or another path):
/// the target's fields, then the item's own beside the `$ref`.
fn path_item(doc: &Value, item: &Value) -> Map<String, Value> {
    let mut item = item.clone();
    for _ in 0..16 {
        let Some(target) = item
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|r| r.strip_prefix('#'))
            .and_then(|p| doc.pointer(p))
        else {
            break;
        };
        let mut merged = target.as_object().cloned().unwrap_or_default();
        for (k, v) in item.as_object().into_iter().flatten() {
            if k != "$ref" {
                merged.insert(k.clone(), v.clone());
            }
        }
        item = Value::Object(merged);
    }
    item.as_object().cloned().unwrap_or_default()
}

/// A parameter's `(name, in)`, following a local `$ref`.
fn param_id(doc: &Value, param: &Value) -> Option<(String, String)> {
    let mut param = param;
    for _ in 0..16 {
        match param
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|r| r.strip_prefix('#'))
        {
            Some(pointer) => param = doc.pointer(pointer)?,
            None => break,
        }
    }
    Some((
        param.get("name")?.as_str()?.to_string(),
        param.get("in")?.as_str()?.to_string(),
    ))
}

/// The document with only the `keep` operations (path, method) and what they reach.
fn prune(doc: &Value, keep: &BTreeSet<(String, String)>) -> Result<Value> {
    let mut out = doc.clone();
    let Some(root) = out.as_object_mut() else {
        return Ok(out);
    };
    let mut inliner = Inliner {
        doc,
        keep,
        stack: Vec::new(),
        budget: 10_000,
        depth: 0,
    };
    // Paths: the kept operations, with their path item's shared fields.
    let mut paths = Map::new();
    for (path, item) in doc
        .get("paths")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        let kept: Vec<&str> = METHODS
            .into_iter()
            .filter(|m| keep.contains(&(path.clone(), m.to_string())))
            .collect();
        if kept.is_empty() {
            continue;
        }
        let mut fields = Map::new();
        let mut item = path_item(doc, item);
        // Path-level parameters every kept operation redefines aren't used.
        if let Some(Value::Array(shared)) = item.get("parameters").cloned() {
            let redefined = |param: &Value| {
                let id = param_id(doc, param);
                id.is_some()
                    && kept.iter().all(|m| {
                        item.get(*m)
                            .and_then(|op| op.get("parameters"))
                            .and_then(Value::as_array)
                            .is_some_and(|own| own.iter().any(|p| param_id(doc, p) == id))
                    })
            };
            let used: Vec<Value> = shared.iter().filter(|p| !redefined(p)).cloned().collect();
            item.insert("parameters".into(), Value::Array(used));
        }
        for (k, v) in item {
            if !METHODS.contains(&k.as_str()) || kept.contains(&k.as_str()) {
                let value = match Ctx::Node.child(&k, &v) {
                    Some(ctx) => inliner.inline_in(&v, ctx)?,
                    None => v,
                };
                fields.insert(k, value);
            }
        }
        paths.insert(path.clone(), Value::Object(fields));
    }
    // Global security no kept operation falls back to names no scheme they need.
    let overridden = paths.values().all(|item| {
        METHODS
            .iter()
            .filter_map(|m| item.get(*m))
            .all(|op| op.get("security").is_some())
    });
    if overridden {
        root.remove("security");
    }
    root.insert("paths".into(), Value::Object(paths));
    // Webhooks aren't generated, and aren't part of a selection.
    root.remove("webhooks");

    // Components reachable from what's left.
    let mut reached: BTreeMap<(String, String), Value> = BTreeMap::new();
    let mut queue: Vec<(String, String)> = Vec::new();
    let start = Value::Object(
        root.iter()
            .filter(|(k, _)| k.as_str() != "components")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
    );
    refs(&start, &mut queue);
    let components = doc.get("components").and_then(Value::as_object);
    let schemas = components
        .and_then(|c| c.get("schemas"))
        .and_then(Value::as_object);
    while let Some(key) = queue.pop() {
        if reached.contains_key(&key) {
            continue;
        }
        let Some(node) = components
            .and_then(|c| c.get(&key.0))
            .and_then(|kind| kind.get(&key.1))
        else {
            continue;
        };
        // A component example's `value` is data.
        let ctx = if key.0 == "examples" {
            Ctx::Example
        } else {
            Ctx::Node
        };
        let node = inliner.inline_in(node, ctx)?;
        refs_in(&node, ctx, &mut queue);
        // A discriminator without a full mapping also means the schemas built on this one.
        if key.0 == "schemas" && node.get("discriminator").is_some() {
            let pointer = format!("#/components/schemas/{}", crate::spec::escape(&key.1));
            for (name, schema) in schemas.into_iter().flatten() {
                let parents = schema.get("allOf").and_then(Value::as_array);
                if parents
                    .into_iter()
                    .flatten()
                    .any(|p| p.get("$ref").and_then(Value::as_str) == Some(pointer.as_str()))
                {
                    queue.push(("schemas".into(), name.clone()));
                }
            }
        }
        reached.insert(key, node);
    }
    if let Some(Value::Object(components)) = root.get_mut("components") {
        for (kind, entries) in components.iter_mut() {
            let Value::Object(entries) = entries else {
                continue;
            };
            entries.retain(|name, _| reached.contains_key(&(kind.clone(), name.clone())));
            for (name, value) in entries.iter_mut() {
                if let Some(inlined) = reached.remove(&(kind.clone(), name.clone())) {
                    *value = inlined;
                }
            }
        }
    }
    Ok(out)
}

/// Replaces `$ref`s into `/paths` by copies of what they point to: once operations are cut,
/// such a `$ref` could dangle.
struct Inliner<'a> {
    doc: &'a Value,
    keep: &'a BTreeSet<(String, String)>,
    /// The pointers being inlined, outermost first: a cycle can't be inlined.
    stack: Vec<String>,
    /// `$ref`s left to inline, so shared references can't blow up.
    budget: usize,
    /// How deep `inline_in` is.
    depth: usize,
}

impl Inliner<'_> {
    /// Whether `pointer` (`/paths/~1pets/get/...`) is still in the document once cut.
    fn kept(&self, pointer: &str) -> bool {
        let mut segments = pointer.trim_start_matches("/paths/").split('/');
        let path = unescape(segments.next().unwrap_or_default());
        match segments.next() {
            // Path-level parameters can be dropped, shifting the rest: always copied.
            Some("parameters") => false,
            Some(method) if METHODS.contains(&method) => {
                self.keep.contains(&(path, method.to_string()))
            }
            _ => self.keep.iter().any(|(p, _)| *p == path),
        }
    }

    fn inline_in(&mut self, node: &Value, ctx: Ctx) -> Result<Value> {
        // Nested values and `$ref`s together: deep enough that the stack could run out.
        if self.depth >= 1_000 {
            bail!(
                "`$ref`s into `/paths` or `/webhooks` nest too deeply to copy out of the operations --tag/--operation leave out; move their targets to `components`"
            );
        }
        self.depth += 1;
        let result = self.inline_node(node, ctx);
        self.depth -= 1;
        result
    }

    fn inline_node(&mut self, node: &Value, ctx: Ctx) -> Result<Value> {
        match node {
            Value::Object(map) => {
                let pointer = map
                    .get("$ref")
                    .and_then(Value::as_str)
                    .filter(|_| ctx.has_fields())
                    .and_then(|r| r.strip_prefix('#'))
                    .filter(|p| {
                        (p.starts_with("/paths/") && !self.kept(p)) || p.starts_with("/webhooks/")
                    });
                if let Some(pointer) = pointer
                    && let Some(target) = self.doc.pointer(pointer)
                {
                    if self.stack.iter().any(|p| p == pointer) {
                        bail!(
                            "`#{pointer}` refers to itself, so it can't be copied out of the operations --tag/--operation leave out; move it to `components`"
                        );
                    }
                    if self.budget == 0 || self.stack.len() >= 64 {
                        bail!(
                            "too many `$ref`s into `/paths` or `/webhooks` to copy out of the operations --tag/--operation leave out; move their targets to `components`"
                        );
                    }
                    self.budget -= 1;
                    self.stack.push(pointer.to_string());
                    let inlined = self.inline_in(target, ctx);
                    self.stack.pop();
                    let inlined = inlined?;
                    let mut siblings = Map::new();
                    for (k, v) in map.iter().filter(|(k, _)| k.as_str() != "$ref") {
                        let value = match ctx.child(k, v) {
                            Some(child) => self.inline_in(v, child)?,
                            None => v.clone(),
                        };
                        siblings.insert(k.clone(), value);
                    }
                    return with_siblings(pointer, inlined, siblings);
                }
                let mut out = Map::new();
                for (k, v) in map {
                    let value = match ctx.child(k, v) {
                        Some(child) => self.inline_in(v, child)?,
                        None => v.clone(),
                    };
                    out.insert(k.clone(), value);
                }
                Ok(Value::Object(out))
            }
            Value::Array(items) => Ok(Value::Array(
                items
                    .iter()
                    .map(|v| self.inline_in(v, Ctx::Node))
                    .collect::<Result<_>>()?,
            )),
            other => Ok(other.clone()),
        }
    }
}

/// A copied `$ref` target with the fields written beside the `$ref` (OpenAPI 3.1), which
/// constrain it too: annotations beside it win, bounds take the stricter value, `allOf`s are
/// joined. Any other keyword on both sides can't be merged without changing what the schema
/// means: an error.
fn with_siblings(pointer: &str, target: Value, siblings: Map<String, Value>) -> Result<Value> {
    const ANNOTATIONS: [&str; 4] = ["summary", "description", "title", "deprecated"];
    const UPPER: [&str; 5] = [
        "maxLength",
        "maxItems",
        "maxProperties",
        "maximum",
        "exclusiveMaximum",
    ];
    const LOWER: [&str; 5] = [
        "minLength",
        "minItems",
        "minProperties",
        "minimum",
        "exclusiveMinimum",
    ];
    if siblings.is_empty() {
        return Ok(target);
    }
    let conflict = |key: &str| {
        anyhow::anyhow!(
            "`#{pointer}`: `{key}` beside the `$ref` can't be combined with its target when copying it out of the operations --tag/--operation leave out; move the target to `components`"
        )
    };
    let mut fields = match target {
        // `true` accepts anything: only the siblings constrain.
        Value::Bool(true) => Map::new(),
        Value::Object(fields) => fields,
        _ => return Err(conflict("$ref")),
    };
    for (key, value) in siblings {
        let merged = match (fields.get(&key), key.as_str()) {
            (None, _) => value,
            (Some(_), k) if ANNOTATIONS.contains(&k) => value,
            (Some(old), _) if *old == value => value,
            (Some(Value::Array(old)), "allOf") if value.is_array() => {
                let mut all = old.clone();
                all.extend(value.as_array().into_iter().flatten().cloned());
                Value::Array(all)
            }
            (Some(old), k) if UPPER.contains(&k) || LOWER.contains(&k) => {
                let (Value::Number(a), Value::Number(b)) = (old, &value) else {
                    return Err(conflict(&key));
                };
                // Integers compared as integers: an `f64` would round large bounds.
                let ordering = match (a.as_i64(), b.as_i64(), a.as_u64(), b.as_u64()) {
                    (Some(a), Some(b), _, _) => a.cmp(&b),
                    (_, _, Some(a), Some(b)) => a.cmp(&b),
                    // A negative `i64` against a `u64` too large for `i64`.
                    (Some(_), None, None, Some(_)) => std::cmp::Ordering::Less,
                    (None, Some(_), Some(_), None) => std::cmp::Ordering::Greater,
                    _ => a
                        .as_f64()
                        .zip(b.as_f64())
                        .and_then(|(a, b)| a.partial_cmp(&b))
                        .ok_or_else(|| conflict(&key))?,
                };
                if ordering.is_le() == UPPER.contains(&k) {
                    old.clone()
                } else {
                    value
                }
            }
            _ => return Err(conflict(&key)),
        };
        fields.insert(key, merged);
    }
    Ok(Value::Object(fields))
}

/// Where a JSON value sits, so that values written as data (examples, defaults, enums, `x-`
/// extensions) aren't read as `$ref`s, and names (property names, status codes) aren't read
/// as keywords.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    /// An OpenAPI or JSON Schema object: keys are fields.
    Node,
    /// A map whose keys are names (`properties`, `responses`, `content`...).
    Names,
    /// OpenAPI `examples`: names to Example objects.
    Examples,
    /// An Example object: its `value` is data.
    Example,
}

impl Ctx {
    fn has_fields(self) -> bool {
        matches!(self, Ctx::Node | Ctx::Example)
    }

    /// The context of `value`, found under `key` in an object in this context; `None` for
    /// data.
    fn child(self, key: &str, value: &Value) -> Option<Ctx> {
        const NAMES: [&str; 20] = [
            "properties",
            "patternProperties",
            "$defs",
            "definitions",
            "dependentSchemas",
            "responses",
            "callbacks",
            "content",
            "headers",
            "encoding",
            "links",
            "schemas",
            "requestBodies",
            "securitySchemes",
            "pathItems",
            "variables",
            "paths",
            "webhooks",
            "components",
            "mapping",
        ];
        const DATA: [&str; 4] = ["example", "default", "enum", "const"];
        match self {
            Ctx::Names => Some(Ctx::Node),
            Ctx::Examples => Some(Ctx::Example),
            Ctx::Example if key == "value" => None,
            Ctx::Node | Ctx::Example => {
                if key.starts_with("x-") || DATA.contains(&key) {
                    return None;
                }
                match (key, value) {
                    // JSON Schema `examples` is a list of values; OpenAPI's is a map.
                    ("examples", Value::Array(_)) => None,
                    ("examples", _) => Some(Ctx::Examples),
                    // `parameters` is a list of objects, or under `components` a map.
                    ("parameters", Value::Object(_)) => Some(Ctx::Names),
                    _ if NAMES.contains(&key) => Some(Ctx::Names),
                    _ => Some(Ctx::Node),
                }
            }
        }
    }
}

/// Collects the components `node` refers to: `$ref`s (`#/components/<kind>/<name>`),
/// discriminator mappings, and the security schemes its `security` requirements name.
fn refs(node: &Value, queue: &mut Vec<(String, String)>) {
    refs_in(node, Ctx::Node, queue)
}

fn refs_in(node: &Value, ctx: Ctx, queue: &mut Vec<(String, String)>) {
    match node {
        Value::Object(map) => {
            for (key, value) in map {
                if ctx.has_fields() {
                    match (key.as_str(), value) {
                        ("$ref", Value::String(r)) => queue.extend(component(r)),
                        ("security", Value::Array(requirements)) => {
                            for requirement in requirements.iter().filter_map(Value::as_object) {
                                queue.extend(
                                    requirement
                                        .keys()
                                        .map(|name| ("securitySchemes".to_string(), name.clone())),
                                );
                            }
                        }
                        ("discriminator", Value::Object(d)) => {
                            let mapping = d.get("mapping").and_then(Value::as_object);
                            for target in mapping
                                .into_iter()
                                .flatten()
                                .filter_map(|(_, v)| v.as_str())
                            {
                                match component(target) {
                                    Some(key) => queue.push(key),
                                    // A bare schema name.
                                    None if !target.contains(['/', '#']) => {
                                        queue.push(("schemas".into(), target.to_string()))
                                    }
                                    None => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(child) = ctx.child(key, value) {
                    refs_in(value, child, queue);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| refs_in(v, Ctx::Node, queue)),
        _ => {}
    }
}

/// `#/components/schemas/Pet/properties/id` -> `("schemas", "Pet")`.
fn component(reference: &str) -> Option<(String, String)> {
    let rest = reference.strip_prefix("#/components/")?;
    let mut parts = rest.split('/');
    let kind = unescape(parts.next()?);
    let name = unescape(parts.next()?);
    Some((kind, name))
}

fn unescape(segment: &str) -> String {
    segment.replace("~1", "/").replace("~0", "~")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r##"
openapi: 3.0.3
info: { title: t, version: "1" }
security: [{ global: [] }]
paths:
  /pets:
    parameters:
      - $ref: "#/components/parameters/Limit"
    get:
      operationId: listPets
      tags: [pets, shared]
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema: { type: array, items: { $ref: "#/components/schemas/Pet" } }
    post:
      operationId: addPet
      tags: [pets]
      security: [{ key: [] }]
      requestBody:
        $ref: "#/components/requestBodies/NewPet"
      responses:
        "201": { $ref: "#/paths/~1stores/get/responses/200" }
  /stores:
    get:
      operationId: listStores
      tags: [stores]
      security: [{ other: [] }]
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema: { $ref: "#/components/schemas/Store" }
components:
  parameters:
    Limit: { name: limit, in: query, schema: { type: integer } }
  requestBodies:
    NewPet:
      content:
        application/json:
          schema: { $ref: "#/components/schemas/NewPet" }
  schemas:
    Pet:
      type: object
      required: [kind]
      properties: { kind: { type: string }, owner: { $ref: "#/components/schemas/Owner" } }
      discriminator:
        propertyName: kind
        mapping: { bird: Bird }
    Cat:
      allOf: [{ $ref: "#/components/schemas/Pet" }, { type: object, properties: { purrs: { type: boolean } } }]
    Bird:
      type: object
      properties: { kind: { type: string } }
    Owner: { type: object, properties: { name: { type: string } } }
    NewPet: { type: object, properties: { name: { type: string } } }
    Store: { type: object, properties: { id: { type: string } } }
    Unused: { type: object }
  securitySchemes:
    global: { type: http, scheme: bearer }
    key: { $ref: "#/components/securitySchemes/realKey" }
    realKey: { type: apiKey, in: header, name: X-Key }
    other: { type: apiKey, in: header, name: X-Other }
"##;

    fn select(tags: &[&str], operations: &[&str]) -> Result<Value> {
        let mut spec = Spec::parse(SPEC).unwrap();
        spec.select(&Selection {
            tags: tags.iter().map(|s| s.to_string()).collect(),
            operations: operations.iter().map(|s| s.to_string()).collect(),
            webhooks: false,
        })?;
        Ok(spec.doc)
    }

    fn names(doc: &Value, kind: &str) -> Vec<String> {
        doc.pointer(&format!("/components/{kind}"))
            .and_then(Value::as_object)
            .map(|m| {
                let mut keys: Vec<String> = m.keys().cloned().collect();
                keys.sort();
                keys
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_tag_keeps_its_operations_and_what_they_reach() {
        let doc = select(&["PETS"], &[]).unwrap();
        let paths: Vec<&String> = doc["paths"].as_object().unwrap().keys().collect();
        assert_eq!(paths, ["/pets"]);
        // Refs, a bare mapping name, and a subtype found through `allOf`.
        // (Store: the inlined response below refers to it.)
        assert_eq!(
            names(&doc, "schemas"),
            ["Bird", "Cat", "NewPet", "Owner", "Pet", "Store"]
        );
        assert_eq!(names(&doc, "parameters"), ["Limit"]);
        assert_eq!(names(&doc, "requestBodies"), ["NewPet"]);
        assert_eq!(names(&doc, "securitySchemes"), ["global", "key", "realKey"]);
        // A `$ref` into a path that was cut is inlined.
        let response = &doc["paths"]["/pets"]["post"]["responses"]["201"];
        assert_eq!(
            response["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/Store"
        );
    }

    #[test]
    fn any_tag_matches_and_operations_combine() {
        let doc = select(&["shared"], &["listStores"]).unwrap();
        let ops: Vec<String> = doc["paths"]
            .as_object()
            .unwrap()
            .iter()
            .flat_map(|(p, item)| {
                METHODS
                    .into_iter()
                    .filter(|m| item.get(*m).is_some())
                    .map(move |m| format!("{m} {p}"))
            })
            .collect();
        assert_eq!(ops, ["get /pets", "get /stores"]);
        assert_eq!(names(&doc, "securitySchemes"), ["global", "other"]);
        // Rust method names work too.
        select(&[], &["add_pet"]).unwrap();
    }

    #[test]
    fn unknown_selectors_fail_naming_what_exists() {
        let err = select(&["nope"], &[]).unwrap_err().to_string();
        assert!(
            err.contains("`nope`") && err.contains("pets, shared, stores"),
            "{err}"
        );
        let err = select(&["pets"], &["nope"]).unwrap_err().to_string();
        assert!(
            err.contains("no operation `nope`") && err.contains("listPets"),
            "{err}"
        );
    }

    #[test]
    fn an_empty_selection_changes_nothing() {
        assert_eq!(select(&[], &[]).unwrap(), Spec::parse(SPEC).unwrap().doc);
    }

    fn select_in(spec: &str, tags: &[&str], operations: &[&str]) -> Result<Value> {
        let mut spec = Spec::parse(spec).unwrap();
        spec.select(&Selection {
            tags: tags.iter().map(|s| s.to_string()).collect(),
            operations: operations.iter().map(|s| s.to_string()).collect(),
            webhooks: false,
        })?;
        Ok(spec.doc)
    }

    const SHAPES: &str = r##"
openapi: 3.1.0
info: { title: t, version: "1" }
paths:
  /pets:
    $ref: "#/components/pathItems/Pets"
  /things:
    get:
      operationId: Things_list
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                type: object
                properties: { next: { type: string, maxLength: 3 } }
  /loop:
    get:
      operationId: loop
      tags: [loop]
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                type: object
                properties:
                  a: { $ref: "#/paths/~1loop/get/responses/200/content/application~1json/schema" }
components:
  pathItems:
    Pets:
      get:
        operationId: listPets
        tags: [pets]
        responses:
          "200": { $ref: "#/components/responses/Things" }
  responses:
    Things:
      description: ok
      content:
        application/json:
          schema: { $ref: "#/paths/~1things/get/responses/200/content/application~1json/schema" }
  schemas:
    Self:
      type: object
      properties:
        a: { $ref: "#/paths/~1loop/get/responses/200/content/application~1json/schema" }
"##;

    #[test]
    fn path_item_refs_untagged_operations_and_refs_into_cut_paths() {
        // An operation in `components/pathItems`, whose response (a component) points into a
        // path that is cut: the component gets a copy.
        let doc = select_in(SHAPES, &["pets"], &[]).unwrap();
        assert!(doc.pointer("/paths/~1pets/get").is_some(), "{doc}");
        assert!(doc.pointer("/paths/~1things").is_none());
        let schema = doc
            .pointer("/components/responses/Things/content/application~1json/schema")
            .unwrap();
        assert_eq!(schema["properties"]["next"]["maxLength"], 3, "{doc}");
        select_in(SHAPES, &[], &["listPets"]).unwrap();
        // An untagged operation is `default`, and also matches its module (`Things_list`
        // goes in `things`).
        for tag in ["default", "things"] {
            let doc = select_in(SHAPES, &[tag], &[]).unwrap();
            assert!(doc.pointer("/paths/~1things/get").is_some(), "{tag}: {doc}");
        }
    }

    #[test]
    fn a_cycle_through_a_cut_path_fails_instead_of_growing() {
        // Kept, the path's own `$ref`s stay as they are.
        select_in(SHAPES, &["loop"], &[]).unwrap();
        // Cut, they would have to be copied forever.
        let spec = SHAPES.replace(
            "schema: { $ref: \"#/paths/~1things/get/responses/200/content/application~1json/schema\" }",
            "schema: { $ref: \"#/components/schemas/Self\" }",
        );
        let err = select_in(&spec, &["pets"], &[]).unwrap_err().to_string();
        assert!(err.contains("refers to itself"), "{err}");
    }

    #[test]
    fn siblings_are_kept_whole() {
        let target = serde_json::json!({"type": "string", "maxLength": 10});
        let siblings = |v: Value| v.as_object().unwrap().clone();
        // The stricter bound, the sibling's description.
        let merged = with_siblings(
            "/x",
            target,
            siblings(serde_json::json!({"maxLength": 50, "minLength": 2, "description": "d"})),
        )
        .unwrap();
        assert_eq!(
            merged,
            serde_json::json!({"type": "string", "maxLength": 10, "minLength": 2, "description": "d"})
        );
        // Large integers compare exactly.
        let merged = with_siblings(
            "/x",
            serde_json::json!({"maximum": 9007199254740993u64}),
            siblings(serde_json::json!({"maximum": 9007199254740992u64})),
        );
        assert_eq!(merged.unwrap()["maximum"], 9007199254740992u64);
        // Beside `true`, only the siblings constrain.
        let merged = with_siblings(
            "/x",
            Value::Bool(true),
            siblings(serde_json::json!({"maxLength": 5})),
        );
        assert_eq!(merged.unwrap(), serde_json::json!({"maxLength": 5}));
        // Two patterns can't be one: an error, not a lost constraint.
        let patterned = serde_json::json!({"type": "string", "pattern": "a"});
        let err = with_siblings(
            "/x",
            patterned,
            siblings(serde_json::json!({"pattern": "b"})),
        );
        assert!(err.unwrap_err().to_string().contains("`pattern`"));
    }

    #[test]
    fn data_siblings_webhooks_and_deep_chains() {
        let spec = r##"
openapi: 3.1.0
info: { title: t, version: "1" }
paths:
  /a:
    get:
      operationId: a
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema:
                $ref: "#/paths/~1b/get/responses/200/content/application~1json/schema"
                maxLength: 5
              example: { $ref: "#/components/schemas/Nope" }
              examples:
                one: { value: { $ref: "#/components/schemas/Nope" } }
        "201":
          description: ok
          content:
            application/json:
              schema: { $ref: "#/webhooks/ping/post/requestBody/content/application~1json/schema" }
  /b:
    get:
      operationId: b
      responses:
        "200":
          description: ok
          content:
            application/json:
              schema: { type: string, maxLength: 10, x-note: { $ref: "#/nowhere" } }
webhooks:
  ping:
    post:
      requestBody:
        content:
          application/json:
            schema: { type: integer }
"##;
        let doc = select_in(spec, &[], &["a"]).unwrap();
        let content = doc
            .pointer("/paths/~1a/get/responses/200/content/application~1json")
            .unwrap();
        // The stricter maxLength: the sibling's.
        assert_eq!(content["schema"]["maxLength"], 5, "{doc}");
        assert_eq!(content["schema"]["type"], "string", "{doc}");
        // Examples are data: left alone.
        assert_eq!(content["example"]["$ref"], "#/components/schemas/Nope");
        let webhook = doc
            .pointer("/paths/~1a/get/responses/201/content/application~1json/schema")
            .unwrap();
        assert_eq!(webhook["type"], "integer", "{doc}");
        assert!(doc.get("webhooks").is_none());

        // A long chain of `$ref`s through cut paths fails cleanly.
        let mut paths = serde_json::Map::new();
        for i in 0..200 {
            let next = format!("#/paths/~1p{}/get/responses/200", i + 1);
            let mut op = serde_json::json!({"responses": {"200": {"$ref": next}}});
            if i == 0 {
                op["operationId"] = "first".into();
            }
            paths.insert(format!("/p{i}"), serde_json::json!({ "get": op }));
        }
        paths.insert(
            "/p200".into(),
            serde_json::json!({"get": {"responses": {"200": {"description": "ok"}}}}),
        );
        let chain = serde_json::json!({"openapi": "3.1.0", "info": {"title": "t", "version": "1"}, "paths": paths});
        let err = select_in(&chain.to_string(), &[], &["first"])
            .unwrap_err()
            .to_string();
        assert!(err.contains("too many"), "{err}");
    }

    #[test]
    fn an_operation_id_wins_over_a_method_name_and_a_shared_method_name_is_ambiguous() {
        let spec = r##"
openapi: 3.1.0
info: { title: t, version: "1" }
paths:
  /admins:
    get: { operationId: Admins_list, responses: { "200": { description: ok } } }
  /users:
    get: { operationId: Users_list, responses: { "200": { description: ok } } }
  /list:
    get: { operationId: list, responses: { "200": { description: ok } } }
"##;
        let doc = select_in(spec, &[], &["list"]).unwrap();
        let paths: Vec<&String> = doc["paths"].as_object().unwrap().keys().collect();
        assert_eq!(paths, ["/list"]);
        let without_exact = spec.replace("  /list:\n    get: { operationId: list, responses: { \"200\": { description: ok } } }\n", "");
        let err = select_in(&without_exact, &[], &["list"])
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("several operations") && err.contains("Admins_list"),
            "{err}"
        );
        let doc = select_in(&without_exact, &[], &["Users_list"]).unwrap();
        assert!(doc.pointer("/paths/~1admins").is_none());
    }

    #[test]
    fn global_security_every_selected_operation_overrides_is_dropped() {
        let spec = r##"
openapi: 3.1.0
info: { title: t, version: "1" }
security: [{ tls: [] }]
paths:
  /public:
    get: { operationId: public, security: [], responses: { "200": { description: ok } } }
  /private:
    get: { operationId: private, responses: { "200": { description: ok } } }
components:
  securitySchemes:
    tls: { type: mutualTLS }
"##;
        let doc = select_in(spec, &[], &["public"]).unwrap();
        assert!(doc.get("security").is_none());
        assert!(names(&doc, "securitySchemes").is_empty());
        let doc = select_in(spec, &[], &["private"]).unwrap();
        assert_eq!(names(&doc, "securitySchemes"), ["tls"]);
    }

    #[test]
    fn path_parameters_every_kept_operation_redefines_are_dropped() {
        let spec = r##"
openapi: 3.1.0
info: { title: t, version: "1" }
paths:
  /x:
    parameters:
      - $ref: "#/components/parameters/Q"
    get:
      operationId: a
      parameters: [{ name: q, in: query, schema: { type: string } }]
      responses: { "200": { description: ok } }
    post:
      operationId: b
      responses: { "200": { description: ok } }
components:
  parameters:
    Q: { name: q, in: query, schema: { $ref: "#/components/schemas/Odd" } }
  schemas:
    Odd: { type: string, pattern: "(?=a)a" }
"##;
        let doc = select_in(spec, &[], &["a"]).unwrap();
        assert!(names(&doc, "schemas").is_empty(), "{doc}");
        // A `$ref` to a path-level parameter by index still finds the same parameter once
        // others are dropped.
        let shifted = spec
            .replace(
                "    post:
      operationId: b
",
                "    post:
      operationId: b
      parameters: [{ name: q, in: query, schema: { type: string } }, { $ref: \"#/paths/~1x/parameters/1\" }]
",
            )
            .replace(
                "      - $ref: \"#/components/parameters/Q\"
",
                "      - $ref: \"#/components/parameters/Q\"
      - { name: sort, in: query, required: true, schema: { type: string } }
",
            );
        let doc = select_in(&shifted, &[], &["a", "b"]).unwrap();
        // (`Q` is dropped: both operations redefine `q`.)
        let shared = doc.pointer("/paths/~1x/parameters").unwrap();
        assert_eq!(shared.as_array().unwrap().len(), 1, "{doc}");
        let param = doc.pointer("/paths/~1x/post/parameters/1").unwrap();
        assert_eq!(param["name"], "sort", "{doc}");
        let doc = select_in(spec, &[], &["b"]).unwrap();
        assert_eq!(names(&doc, "schemas"), ["Odd"]);
    }
}
