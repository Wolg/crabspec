//! Schema lowering: OpenAPI schemas -> [`Model`]s.
//!
//! Every schema is identified by its JSON pointer, and every model by `(pointer, direction)`:
//! a schema with `readOnly`/`writeOnly` properties somewhere inside it gets a separate
//! `...Input` model for request bodies. Schemas without such properties produce one model
//! that is used both ways.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::ir::*;
use crate::naming::{pascal, snake, type_name, unique, variant_name};
use crate::spec::{
    bool_field, escape, get_ref, last_segment, ref_pointer, single_ref_wrapper, str_field,
    strip_null,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dir {
    /// Server output: `writeOnly` properties are dropped.
    Read,
    /// Server input: `readOnly` properties are dropped.
    Write,
}

pub struct Lowerer<'a> {
    doc: &'a Value,
    pub models: Models,
    pub warnings: Vec<crate::diagnostics::Diagnostic>,
    memo: HashMap<(String, Dir), String>,
    taken: HashSet<String>,
    /// Names reserved up front for component schemas, so they don't depend on traversal order.
    component_names: HashMap<String, String>,
    /// Component pointer -> whether its read and write views differ.
    differs: HashMap<String, bool>,
    /// Polymorphic base pointer -> child pointers (children list the base in `allOf`).
    children: HashMap<String, Vec<String>>,
    /// Which string formats become Rust types (`--format-types`).
    pub format_types: FormatTypes,
    /// Implicit discriminator values for component schemas that bundling a multi-file spec
    /// renamed (`Cat` imported as `Cat2` still goes by `"Cat"` on the wire).
    pub implicit_wires: std::collections::BTreeMap<String, String>,
    /// Whether a `not` or `propertyNames` in the `items`/`additionalProperties` beside a
    /// `$ref` was left unchecked (see `full_constraints`); reported once by `finish`.
    rules_beside_ref: std::cell::Cell<bool>,
}

impl<'a> Lowerer<'a> {
    pub fn new(doc: &'a Value) -> Self {
        let mut lowerer = Lowerer {
            doc,
            models: Models::new(),
            warnings: Vec::new(),
            memo: HashMap::new(),
            taken: HashSet::new(),
            component_names: HashMap::new(),
            differs: HashMap::new(),
            children: HashMap::new(),
            format_types: FormatTypes::default(),
            implicit_wires: Default::default(),
            rules_beside_ref: Default::default(),
        };
        let components: Vec<String> = lowerer.component_pointers();
        for ptr in &components {
            let name = unique(&type_name(&last_segment(ptr)), &mut lowerer.taken);
            lowerer.component_names.insert(ptr.clone(), name);
            if let Some(Value::Array(all_of)) = lowerer.resolve(ptr).get("allOf") {
                for member in all_of {
                    if let Some(base) = get_ref(member).and_then(ref_pointer) {
                        lowerer
                            .children
                            .entry(base.to_string())
                            .or_default()
                            .push(ptr.clone());
                    }
                }
            }
        }
        lowerer.compute_differs(&components);
        lowerer
    }

    /// Records a warning unless the same one was already recorded (a schema is lowered once
    /// per view, and a shared one at every use).
    pub fn warn_once(&mut self, diagnostic: crate::diagnostics::Diagnostic) {
        if !self.warnings.contains(&diagnostic) {
            self.warnings.push(diagnostic);
        }
    }

    fn component_pointers(&self) -> Vec<String> {
        self.doc
            .pointer("/components/schemas")
            .and_then(Value::as_object)
            .map(|schemas| {
                schemas
                    .keys()
                    .map(|k| format!("/components/schemas/{}", escape(k)))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn resolve(&self, ptr: &str) -> &'a Value {
        static NULL: Value = Value::Null;
        self.doc.pointer(ptr).unwrap_or(&NULL)
    }

    /// Lowers every component schema in its read view, so all named types exist even if
    /// no operation references them.
    pub fn lower_components(&mut self) {
        for ptr in self.component_pointers() {
            self.model_for(&ptr, Dir::Read);
        }
    }

    // ---------------------------------------------------------------- read/write views

    fn compute_differs(&mut self, components: &[String]) {
        for ptr in components {
            self.differs.insert(ptr.clone(), false);
        }
        // Fixpoint: a schema differs if it has readOnly/writeOnly properties itself or
        // reaches one that does.
        loop {
            let mut changed = false;
            for ptr in components {
                if self.differs[ptr] {
                    continue;
                }
                let schema = self.resolve(ptr);
                let mut result = self.differs_local(schema);
                if let Some(children) = self.children.get(ptr) {
                    result |= children
                        .iter()
                        .any(|c| self.differs.get(c).copied().unwrap_or(false));
                }
                if result {
                    self.differs.insert(ptr.clone(), true);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn differs_local(&self, schema: &Value) -> bool {
        if let Some(target) = get_ref(schema).and_then(ref_pointer) {
            return self.differs.get(target).copied().unwrap_or(false);
        }
        let Some(obj) = schema.as_object() else {
            return false;
        };
        if let Some(Value::Object(props)) = obj.get("properties") {
            if props
                .values()
                .any(|p| bool_field(p, "readOnly") || bool_field(p, "writeOnly"))
            {
                return true;
            }
            if props.values().any(|p| self.differs_local(p)) {
                return true;
            }
        }
        for key in ["items", "additionalProperties"] {
            if let Some(inner) = obj.get(key)
                && self.differs_local(inner)
            {
                return true;
            }
        }
        for key in ["allOf", "anyOf", "oneOf"] {
            if let Some(Value::Array(members)) = obj.get(key)
                && members.iter().any(|m| self.differs_local(m))
            {
                return true;
            }
        }
        false
    }

    // ---------------------------------------------------------------- models

    /// The model for a component schema (or any schema reached by `$ref`).
    pub fn model_for(&mut self, ptr: &str, dir: Dir) -> String {
        let dir = if dir == Dir::Write && !self.differs.get(ptr).copied().unwrap_or(false) {
            Dir::Read
        } else {
            dir
        };
        if let Some(name) = self.memo.get(&(ptr.to_string(), dir)) {
            return name.clone();
        }
        let base = match self.component_names.get(ptr) {
            Some(name) => name.clone(),
            None => unique(&type_name(&last_segment(ptr)), &mut self.taken),
        };
        let name = match dir {
            Dir::Read => base,
            Dir::Write => unique(&format!("{base}Input"), &mut self.taken),
        };
        let schema = self.resolve(ptr).clone();
        self.define(ptr, dir, name.clone(), &schema);
        name
    }

    /// A model for a schema written inline (not via `$ref`), named after where it appears.
    fn inline_model(&mut self, schema: &Value, ptr: &str, hint: &str, dir: Dir) -> String {
        let dir = if dir == Dir::Write && !self.differs_local(schema) {
            Dir::Read
        } else {
            dir
        };
        if let Some(name) = self.memo.get(&(ptr.to_string(), dir)) {
            return name.clone();
        }
        let name = unique(&type_name(hint), &mut self.taken);
        self.define(ptr, dir, name.clone(), schema);
        name
    }

    fn define(&mut self, ptr: &str, dir: Dir, name: String, schema: &Value) {
        self.memo.insert((ptr.to_string(), dir), name.clone());
        // Insert a placeholder first so models appear in a stable, readable order
        // and recursive references resolve to this name.
        self.models.insert(
            name.clone(),
            Model {
                name: name.clone(),
                doc: None,
                kind: ModelKind::Alias(Ty::Json),
                xml_name: None,
            },
        );
        let model = self.lower_model(schema, ptr, &name, dir);
        self.models.insert(name, model);
    }

    fn lower_model(&mut self, schema: &Value, ptr: &str, name: &str, dir: Dir) -> Model {
        let (s, _) = strip_null(schema);
        let doc = str_field(&s, "description").map(str::to_string);
        let kind = self.lower_kind(&s, ptr, name, dir);
        Model {
            name: name.to_string(),
            doc,
            kind,
            xml_name: s
                .get("xml")
                .and_then(|x| str_field(x, "name"))
                .map(str::to_string),
        }
    }

    /// An `allOf` whose members (and the schema around them) describe one non-object type: a
    /// string `$ref` refined by a `maxLength`, an integer and a `minimum`, an array and a
    /// `maxItems`. Its rules are every member's, merged by `full_constraints`; its type is
    /// the named type of its first `$ref` member, or else the type the members agree on
    /// (`integer` with `number` is `integer`), `null` allowed only if every member allows it,
    /// and only the `enum`/`const` values every member allows.
    /// `None` when a member is an object, a union or can't be followed, or the types differ.
    fn scalar_all_of(&self, s: &Value) -> Option<ScalarAllOf> {
        let members = s.get("allOf")?.as_array()?;
        let structural = [
            "properties",
            "additionalProperties",
            "patternProperties",
            "discriminator",
            "allOf",
            "anyOf",
            "oneOf",
        ];
        let outer = s.as_object()?;
        if structural
            .iter()
            .any(|k| *k != "allOf" && outer.contains_key(*k))
        {
            return None;
        }
        let mut first_ref = None;
        let mut schemas: Vec<&serde_json::Map<String, Value>> = vec![outer];
        // Members that are themselves only an `allOf` (a `$ref` to one, a nested one) count
        // as their members.
        let mut queue: Vec<&Value> = members.iter().rev().collect();
        let mut expanded = 0;
        while let Some(member) = queue.pop() {
            // Keywords beside a member's `$ref` (`items`, `maxItems`) apply with its target's.
            if let Some(object) = member.as_object()
                && object.contains_key("$ref")
                && object.len() > 1
            {
                schemas.push(object);
            }
            let mut resolved = member;
            for _ in 0..8 {
                match get_ref(resolved).and_then(ref_pointer) {
                    Some(target) => {
                        if first_ref.is_none() && std::ptr::eq(resolved, member) {
                            first_ref = Some(target.to_string());
                        }
                        resolved = self.doc.pointer(target)?;
                    }
                    None => break,
                }
            }
            let object = resolved.as_object()?;
            if let Some(Value::Array(inner)) = object.get("allOf")
                && expanded < 64
                && !structural
                    .iter()
                    .any(|k| *k != "allOf" && object.contains_key(*k))
            {
                expanded += 1;
                schemas.push(object);
                queue.extend(inner.iter().rev());
                continue;
            }
            if object.contains_key("$ref") || structural.iter().any(|k| object.contains_key(*k)) {
                return None;
            }
            schemas.push(object);
        }
        // Each schema's type without `null`, and whether it allows `null`.
        let mut ty: Option<String> = None;
        let mut nullable = true;
        for schema in &schemas {
            // An `enum` or `const` allows `null` only if it lists it.
            let listed_null = match (schema.get("enum"), schema.get("const")) {
                (_, Some(c)) => Some(c.is_null()),
                (Some(Value::Array(e)), None) => Some(e.iter().any(Value::is_null)),
                _ => None,
            };
            nullable &= listed_null.unwrap_or(true);
            let (types, null) = match schema.get("type") {
                None => (Vec::new(), true),
                Some(Value::String(t)) => (
                    vec![t.as_str()],
                    t == "null" || schema.get("nullable").and_then(Value::as_bool) == Some(true),
                ),
                Some(Value::Array(ts)) => {
                    let ts: Vec<&str> = ts.iter().filter_map(Value::as_str).collect();
                    (
                        ts.iter().copied().filter(|t| *t != "null").collect(),
                        ts.contains(&"null"),
                    )
                }
                _ => return None,
            };
            nullable &= null;
            match types.as_slice() {
                [] => {}
                [t] => {
                    if *t == "object" {
                        return None;
                    }
                    ty = Some(match (ty.as_deref(), *t) {
                        (None, t) => t.to_string(),
                        (Some(a), b) if a == b => b.to_string(),
                        (Some("integer"), "number") | (Some("number"), "integer") => {
                            "integer".to_string()
                        }
                        _ => return None,
                    });
                }
                _ => return None,
            }
        }
        let ty = ty?;
        // The values every schema allows.
        let mut values: Option<Vec<Value>> = None;
        for schema in &schemas {
            let allowed: Option<Vec<Value>> = match (schema.get("enum"), schema.get("const")) {
                (Some(Value::Array(e)), Some(c)) => {
                    Some(e.iter().filter(|v| *v == c).cloned().collect())
                }
                (_, Some(c)) => Some(vec![c.clone()]),
                (Some(Value::Array(e)), None) => Some(e.clone()),
                _ => None,
            };
            if let Some(allowed) = allowed {
                values = Some(match values {
                    None => allowed,
                    Some(previous) => previous
                        .into_iter()
                        .filter(|v| allowed.contains(v))
                        .collect(),
                });
            }
        }
        // No value fits every member: left to the struct path, which reports nothing fits
        // poorly but doesn't widen it to any JSON.
        if values.as_ref().is_some_and(Vec::is_empty) {
            return None;
        }
        // Every member's `items` apply: one `allOf` of the different ones (`true` and `{}`
        // add nothing).
        let mut items: Vec<Value> = Vec::new();
        for item in schemas.iter().filter_map(|s| s.get("items")) {
            let empty =
                item == &Value::Bool(true) || item.as_object().is_some_and(|m| m.is_empty());
            if !empty && !items.contains(item) {
                items.push(item.clone());
            }
        }
        // The `$ref`'s named type, when it is the merged type (not `number` for `integer`)
        // and no other member's `items` refine its elements.
        if let (Some(target), None) = (&first_ref, &values)
            && (items.is_empty()
                || (items.len() == 1
                    && self.doc.pointer(target).and_then(|t| t.get("items")) == Some(&items[0])))
            && followed_type(self, &serde_json::json!({ "$ref": format!("#{target}") }))
                .as_ref()
                .and_then(Value::as_str)
                == Some(ty.as_str())
        {
            return Some(ScalarAllOf::Ref(target.clone(), nullable));
        }
        let mut merged = serde_json::Map::new();
        // `null` as a type, which every version reads.
        let ty = Value::String(ty);
        merged.insert(
            "type".into(),
            if nullable {
                Value::Array(vec![ty, Value::String("null".into())])
            } else {
                ty
            },
        );
        if let Some(values) = values {
            merged.insert("enum".into(), Value::Array(values));
        }
        // A typed format (`--format-types`) would skip length and pattern rules: kept only
        // without them.
        let text_rules = schemas.iter().any(|s| {
            ["minLength", "maxLength", "pattern"]
                .iter()
                .any(|k| s.contains_key(*k))
        });
        match items.len() {
            0 => {}
            1 => {
                merged.insert("items".into(), items.remove(0));
            }
            _ => {
                merged.insert("items".into(), serde_json::json!({ "allOf": items }));
            }
        }
        for key in ["format", "description", "readOnly", "writeOnly"] {
            if key == "format" && text_rules {
                continue;
            }
            if let Some(value) = schemas.iter().find_map(|s| s.get(key)) {
                merged.insert(key.into(), value.clone());
            }
        }
        Some(ScalarAllOf::Inline(Value::Object(merged), nullable))
    }

    fn lower_kind(&mut self, s: &Value, ptr: &str, name: &str, dir: Dir) -> ModelKind {
        // A component that is only a reference is an alias of its target.
        if let Some(target) = get_ref(s)
            .or_else(|| single_ref_wrapper(s))
            .and_then(ref_pointer)
        {
            let target = target.to_string();
            return ModelKind::Alias(Ty::Named(self.model_for(&target, dir)));
        }
        // `allOf` refining a value that isn't an object (a string `$ref` with a `maxLength`,
        // an array with `maxItems`): one schema with every member's rules.
        match self.scalar_all_of(s) {
            Some(ScalarAllOf::Ref(target, _)) => {
                return ModelKind::Alias(Ty::Named(self.model_for(&target, dir)));
            }
            // Its `null` applies where it is used, as a component's does.
            Some(ScalarAllOf::Inline(merged, _)) => {
                return self.lower_kind(&strip_null(&merged).0, ptr, name, dir);
            }
            None => {}
        }
        let tag = s
            .pointer("/discriminator/propertyName")
            .and_then(Value::as_str);
        let union_key = ["oneOf", "anyOf"].into_iter().find(|k| s.get(*k).is_some());

        // A base schema carrying `discriminator` with subtypes that `allOf` it.
        // Policy: such a base is a closed union of the subtypes in its mapping (or, without
        // a mapping, of every schema that lists it in `allOf`). This is how TypeSpec models
        // inheritance.
        // Only targets that really extend this schema count: TypeSpec copies the discriminator
        // mapping onto derived schemas such as `PetMergePatchUpdate`, which nothing extends.
        if let (Some(tag), None) = (tag, union_key) {
            let children = self.children.get(ptr).cloned().unwrap_or_default();
            let entries: Vec<(String, String, bool)> = self
                .mapping_entries(s, children.clone())
                .into_iter()
                .filter(|(_, target, _)| children.contains(target))
                .collect();
            if !entries.is_empty() {
                return self.tagged(tag, entries, dir);
            }
        }

        if let Some(key) = union_key {
            let members = s[key].as_array().cloned().unwrap_or_default();
            if let Some(tag) = tag {
                let refs: Vec<String> = members
                    .iter()
                    .filter_map(|m| get_ref(m).and_then(ref_pointer).map(str::to_string))
                    .collect();
                if refs.len() == members.len() {
                    let entries = self.mapping_entries(s, refs);
                    return self.tagged(tag, entries, dir);
                }
                self.warnings.push(crate::diagnostics::Diagnostic::new("union-inline-members", crate::diagnostics::Impact::IgnoredConstraint, format!(
                    "{name}: discriminated union has inline members; treating it as untagged"
                )).at(ptr));
            }
            return self.untagged(&members, ptr, key, name, dir, tag.is_some());
        }

        if let Some(Value::Array(values)) = s.get("enum") {
            return self.enumeration(values, s, name);
        }
        // OpenAPI 3.1 `const` is a single-value enum.
        if let Some(value) = s.get("const") {
            return self.enumeration(std::slice::from_ref(value), s, name);
        }

        if s.get("properties").is_some() || s.get("allOf").is_some() || closed_empty_object(s) {
            return self.structure(s, ptr, name, dir);
        }

        let (ty, _, _) = self.ty_of_plain(s, ptr, name, dir);
        ModelKind::Alias(ty)
    }

    /// `(wire value, schema pointer)` pairs from `discriminator.mapping`, falling back to
    /// the schema names of `candidates`.
    /// The bool is `true` when the wire value is the implicit default (the schema name).
    fn mapping_entries(&self, s: &Value, candidates: Vec<String>) -> Vec<(String, String, bool)> {
        let mut entries: Vec<(String, String, bool)> = Vec::new();
        if let Some(Value::Object(mapping)) = s.pointer("/discriminator/mapping") {
            entries = mapping
                .iter()
                .filter_map(|(wire, target)| {
                    let target = target.as_str()?;
                    let ptr = ref_pointer(target)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("/components/schemas/{}", escape(target)));
                    Some((wire.clone(), ptr, false))
                })
                .collect();
        }
        // A mapping may list only some members; the rest keep the implicit value (schema name).
        let mapped: HashSet<String> = entries.iter().map(|(_, ptr, _)| ptr.clone()).collect();
        // A component renamed by bundling keeps its original name on the wire, unless another
        // member already goes by that value: through the mapping, or implicitly by its own
        // name.
        let own_names: HashSet<String> = candidates
            .iter()
            .filter(|ptr| !mapped.contains(*ptr) && !self.implicit_wires.contains_key(*ptr))
            .map(|ptr| last_segment(ptr))
            .collect();
        for ptr in candidates {
            if !mapped.contains(&ptr) {
                let wire = self
                    .implicit_wires
                    .get(&ptr)
                    .filter(|original| {
                        !own_names.contains(*original)
                            && !entries.iter().any(|(w, _, _)| w == *original)
                    })
                    .cloned()
                    .unwrap_or_else(|| last_segment(&ptr));
                entries.push((wire, ptr, true));
            }
        }
        entries
    }

    fn tagged(&mut self, tag: &str, entries: Vec<(String, String, bool)>, dir: Dir) -> ModelKind {
        let mut idents = HashSet::new();
        let mut uses: HashMap<String, usize> = HashMap::new();
        for (_, ptr, _) in &entries {
            *uses.entry(ptr.clone()).or_default() += 1;
        }
        let variants = entries
            .into_iter()
            .map(|(wire, ptr, implicit_wire)| {
                let model = self.model_for(&ptr, dir);
                // One schema under several values (`cat`, `kitten` -> Cat): name variants after
                // the values so they stay distinct.
                let base = if uses[&ptr] > 1 {
                    wire.clone()
                } else {
                    self.component_names
                        .get(&ptr)
                        .cloned()
                        .unwrap_or_else(|| model.clone())
                };
                TaggedVariant {
                    ident: unique(&variant_name(&base), &mut idents),
                    wire,
                    model,
                    boxed: false,
                    has_tag_field: false,
                    implicit_wire,
                }
            })
            .collect();
        ModelKind::Tagged {
            tag: tag.to_string(),
            variants,
        }
    }

    fn untagged(
        &mut self,
        members: &[Value],
        ptr: &str,
        key: &str,
        name: &str,
        dir: Dir,
        discriminated: bool,
    ) -> ModelKind {
        // An untagged `oneOf` rejects a value that more than one variant accepts. Where two
        // variants can clearly match one value, that is likely a mistake in the spec.
        let exclusive = key == "oneOf" && !discriminated;
        let ambiguous = (key == "oneOf" && !discriminated)
            .then(|| crate::overlap::oneof_ambiguity(self.doc, members))
            .flatten();
        let mut idents = HashSet::new();
        let mut variants: Vec<UntaggedVariant> = members
            .iter()
            .enumerate()
            .map(|(i, member)| {
                let hint = format!("{name}Variant{}", i + 1);
                let (ty, nullable, constraints) =
                    self.ty_of(member, &format!("{ptr}/{key}/{i}"), &hint, dir);
                if nullable {
                    self.warnings.push(
                        crate::diagnostics::Diagnostic::new(
                            "union-nullable-member",
                            crate::diagnostics::Impact::RejectsValidInput,
                            format!("{name}: nullable union member {} ignored null", i + 1),
                        )
                        .at(ptr),
                    );
                }
                let base = match &ty {
                    Ty::Named(n) => n.clone(),
                    Ty::String => "String".into(),
                    Ty::I32 | Ty::I64 | Ty::U64 => "Integer".into(),
                    Ty::F32 | Ty::F64 => "Number".into(),
                    Ty::Bool => "Boolean".into(),
                    Ty::Vec(_) => "Array".into(),
                    Ty::Map(_) => "Object".into(),
                    Ty::Nullable(_) => "Nullable".into(),
                    Ty::Json => "Any".into(),
                    Ty::Upload => "File".into(),
                    Ty::Format(f) => match f.format() {
                        StringFormat::DateTime => "DateTime",
                        StringFormat::Date => "Date",
                        StringFormat::Uuid => "Uuid",
                        StringFormat::Ipv4 => "Ipv4",
                        StringFormat::Ipv6 => "Ipv6",
                        _ => "Bytes",
                    }
                    .into(),
                };
                UntaggedVariant {
                    ident: unique(&variant_name(&base), &mut idents),
                    ty,
                    boxed: false,
                    constraints,
                }
            })
            .collect();
        // serde tries untagged variants in order: keep "any JSON" last so it can't shadow others.
        variants.sort_by_key(|v| v.ty == Ty::Json);
        if let Some((a, b, reason)) = ambiguous {
            self.warn_once(crate::diagnostics::Diagnostic::new("oneof-ambiguous", crate::diagnostics::Impact::Other, format!(
                "{name}: `oneOf` variants {} and {} can match the same value ({reason}); a value matching both is rejected, as `oneOf` requires",
                a + 1,
                b + 1
            )).at(ptr));
        }
        ModelKind::Untagged {
            variants,
            exclusive,
        }
    }

    fn enumeration(&mut self, values: &[Value], s: &Value, name: &str) -> ModelKind {
        let values: Vec<&Value> = values.iter().filter(|v| !v.is_null()).collect();
        if values.is_empty() {
            // `enum: [null]`: no value but null, which an empty Rust enum can't hold.
            self.warnings.push(crate::diagnostics::Diagnostic::new(
                "enum-null-only",
                crate::diagnostics::Impact::LostType,
                format!("{name}: enum allows only null; typed as `serde_json::Value`"),
            ));
            return ModelKind::Alias(Ty::Json);
        }
        if values.iter().all(|v| v.is_string()) {
            let strings: Vec<String> = values
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            if let Some(pattern) = str_field(s, "pattern")
                && let Ok(translated) = crate::ecma::translate(pattern)
            {
                let regex = regex::Regex::new(&translated).expect("translate checks compilation");
                for value in strings.iter().filter(|v| !regex.is_match(v)) {
                    self.warnings.push(crate::diagnostics::Diagnostic::new("enum-value-unmatchable", crate::diagnostics::Impact::Other, format!(
                            "{name}: enum value \"{value}\" doesn't match the schema's own pattern `{pattern}`, so the spec can never accept it"
                        )));
                }
            }
            if strings.len() == 1 {
                return ModelKind::Const {
                    value: strings[0].clone(),
                };
            }
            let mut idents = HashSet::new();
            let variants = strings
                .into_iter()
                .map(|wire| {
                    let base = if wire.is_empty() {
                        "Empty".into()
                    } else {
                        variant_name(&wire)
                    };
                    (wire, unique(&base, &mut idents))
                })
                .collect();
            return ModelKind::StringEnum { variants };
        }
        // Integers an `i64` holds exactly (a float such as `1e3` only up to 2^53).
        let exact_i64 = |v: &Value| {
            v.as_i64().or_else(|| {
                v.as_f64()
                    .filter(|f| f.fract() == 0.0 && f.abs() <= 9_007_199_254_740_992.0)
                    .map(|f| f as i64)
            })
        };
        let integral =
            |v: &Value| v.as_u64().is_some() || v.as_f64().is_some_and(|f| f.fract() == 0.0);
        if values.iter().all(|v| integral(v)) && !values.iter().all(|v| exact_i64(v).is_some()) {
            // An integer enum is an `i64`; rather than change a value, keep the type and
            // report the enum as not enforced.
            self.warnings.push(
                crate::diagnostics::Diagnostic::new(
                    "enum-integer-range",
                    crate::diagnostics::Impact::IgnoredConstraint,
                    format!("{name}: enum has integers beyond the 64-bit signed range; any integer of the type is accepted"),
                ),
            );
            let all_unsigned = values.iter().all(|v| v.as_u64().is_some());
            return ModelKind::Alias(if all_unsigned { Ty::U64 } else { Ty::F64 });
        }
        if values.iter().all(|v| exact_i64(v).is_some()) {
            let names = ["x-enum-varnames", "x-enumNames"]
                .iter()
                .find_map(|k| s.get(*k).and_then(Value::as_array))
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                });
            let mut idents = HashSet::new();
            let variants = values
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let n = exact_i64(v).expect("checked above");
                    let base = match names.as_ref().and_then(|names| names.get(i)) {
                        Some(name) => variant_name(name),
                        None if n < 0 => format!("Minus{}", -n),
                        None => format!("V{n}"),
                    };
                    (n, unique(&base, &mut idents))
                })
                .collect();
            return ModelKind::IntEnum { variants };
        }
        if values.iter().all(|v| v.is_boolean()) {
            return match values.as_slice() {
                [single] => ModelKind::BoolConst {
                    value: single.as_bool().unwrap(),
                },
                _ => ModelKind::Alias(Ty::Bool),
            };
        }
        let kinds: Vec<&str> = values
            .iter()
            .map(|v| match v {
                Value::String(_) => "string",
                Value::Number(_) => "number",
                Value::Bool(_) => "boolean",
                _ => "other",
            })
            .collect();
        self.warnings.push(crate::diagnostics::Diagnostic::new(
            "enum-mixed-types",
            crate::diagnostics::Impact::LostType,
            format!(
                "{name}: enum mixes value types ({}); generated as any JSON",
                kinds.join(", ")
            ),
        ));
        ModelKind::Alias(Ty::Json)
    }

    fn structure(&mut self, s: &Value, ptr: &str, name: &str, dir: Dir) -> ModelKind {
        let mut props: indexmap::IndexMap<String, (Value, String)> = indexmap::IndexMap::new();
        let mut earlier: HashMap<String, Vec<(Value, String)>> = HashMap::new();
        let mut key_rules = KeyRules::default();
        let mut required: HashSet<String> = HashSet::new();
        let mut additional: Option<(Value, String)> = None;
        let mut closed = false;
        let mut visited = HashSet::new();
        self.collect_fields(
            s,
            ptr,
            &mut Collected {
                props: &mut props,
                required: &mut required,
                additional: &mut additional,
                closed: &mut closed,
                earlier: &mut earlier,
                key_rules: &mut key_rules,
            },
            &mut visited,
        );
        // Each earlier definition of a property is intersected with the one that replaced it
        // where the difference is only constraints crabspec checks (bounds, lengths, patterns,
        // formats, ...): both then apply. Anything else (another type, nested properties, an
        // enum the later one doesn't narrow) is reported, and the later definition wins.
        let mut merges: HashMap<String, Vec<Value>> = HashMap::new();
        for (wire, (later, later_ptr)) in &props {
            for (schema, earlier_ptr) in earlier.get(wire).into_iter().flatten() {
                if !crate::overlap::allof_drops(self.doc, schema, later) {
                    continue;
                }
                if crate::overlap::mergeable(self.doc, schema, later) {
                    merges.entry(wire.clone()).or_default().push(schema.clone());
                    continue;
                }
                self.warn_once(
                    crate::diagnostics::Diagnostic::new(
                        "allof-overlap",
                        crate::diagnostics::Impact::IgnoredConstraint,
                        format!("property `{wire}` is defined by more than one `allOf` member; the definition at {later_ptr} replaces the one at {earlier_ptr}, whose constraints are not enforced"),
                    )
                    .at(later_ptr.as_str()),
                );
            }
        }

        let mut idents = HashSet::new();
        if additional.is_some() {
            idents.insert("additional_properties".to_string());
        }
        let mut fields = Vec::new();
        // Properties left out of this view are still known keys: a client may send back the
        // `id` it read, even to a closed schema.
        let mut extra_keys = Vec::new();
        for (wire, (schema, prop_ptr)) in props {
            if (dir == Dir::Write && bool_field(&schema, "readOnly"))
                || (dir == Dir::Read && bool_field(&schema, "writeOnly"))
            {
                extra_keys.push(wire);
                continue;
            }
            // Inherited properties are named after the schema that declares them, so `Cat`
            // and `Dog` share `PetGeneration` instead of both using `CatGeneration`.
            let owner_ptr = prop_ptr.split("/properties/").next().unwrap_or_default();
            let owner = match self.component_names.get(owner_ptr) {
                Some(owner) if owner_ptr != ptr && name.ends_with("Input") => {
                    format!("{owner}Input")
                }
                Some(owner) if owner_ptr != ptr => owner.clone(),
                _ => name.to_string(),
            };
            let hint = format!("{owner}{}", pascal(&wire));
            let (mut ty, mut nullable, mut constraints) =
                self.ty_of(&schema, &prop_ptr, &hint, dir);
            for earlier in merges.get(&wire).into_iter().flatten() {
                let (resolved, earlier_nullable) = strip_null(earlier);
                let extra = self.full_constraints(&resolved, &mut Vec::new());
                // A typed format (`--format-types`) doesn't keep the text, so lengths and
                // patterns can't be added to it.
                let text_rules = extra.min_length.is_some()
                    || extra.max_length.is_some()
                    || !extra.patterns.is_empty();
                if text_rules
                    && matches!(
                        crate::emit_models::resolve(&ty, &self.models),
                        Ty::Format(_)
                    )
                {
                    self.warn_once(
                        crate::diagnostics::Diagnostic::new(
                            "allof-overlap",
                            crate::diagnostics::Impact::IgnoredConstraint,
                            format!("property `{wire}` is defined by more than one `allOf` member; the lengths and patterns of an earlier definition can't apply to its typed format, and are not enforced"),
                        )
                        .at(prop_ptr.as_str()),
                    );
                    continue;
                }
                // A file has no text to check: with lengths or patterns, it is a string.
                if text_rules && *crate::emit_models::resolve(&ty, &self.models) == Ty::Upload {
                    ty = Ty::String;
                }
                constraints.merge(extra);
                nullable &= earlier_nullable || self.ref_nullable(&resolved, 0);
            }
            fields.push(Field {
                ident: unique(&snake(&wire), &mut idents),
                required: required.contains(&wire),
                doc: str_field(&schema, "description").map(str::to_string),
                wire,
                ty,
                nullable,
                boxed: false,
                constraints,
                default: schema.get("default").cloned(),
                xml: self.xml_info(&schema, false),
            });
        }
        let (additional, additional_constraints) = match additional {
            Some((schema, ap_ptr)) => {
                let (ty, nullable, constraints) =
                    self.ty_of(&schema, &ap_ptr, &format!("{name}Value"), dir);
                (Some(nullable_ty(ty, nullable)), constraints)
            }
            None => (None, Constraints::default()),
        };
        ModelKind::Struct {
            closed: closed && additional.is_none(),
            fields,
            additional,
            additional_constraints,
            extra_keys,
            key_rules,
        }
    }

    /// A `oneOf` whose members accept `null` two or more times (inline, as `{type: null}`, or
    /// through a `$ref`) rejects `null`, unless the schema itself allows it.
    fn oneof_rejects_null(&self, schema: &Value) -> bool {
        self.oneof_rejects_null_at(schema, 0)
    }

    fn oneof_rejects_null_at(&self, schema: &Value, depth: usize) -> bool {
        let Some(Value::Array(members)) = schema.get("oneOf") else {
            return false;
        };
        if bool_field(schema, "nullable")
            || schema
                .get("type")
                .and_then(Value::as_array)
                .is_some_and(|t| t.iter().any(|t| t == "null"))
        {
            return false;
        }
        members
            .iter()
            .filter(|m| {
                crate::spec::is_null_schema(m) || strip_null(m).1 || self.ref_nullable(m, depth)
            })
            .count()
            >= 2
    }

    /// A schema's `xml` object, and its array items' element name. For a body's root
    /// (`follow`), a `$ref`'d schema's own `xml` counts; for a property it doesn't (a
    /// referenced model's name names its items and roots, not the property's element).
    pub fn xml_info(&self, schema: &Value, follow: bool) -> XmlInfo {
        let resolved = |s: &Value| -> Value {
            match get_ref(s).and_then(ref_pointer) {
                Some(target) => self.resolve(target).clone(),
                None => s.clone(),
            }
        };
        let own = schema
            .get("xml")
            .cloned()
            .or_else(|| {
                follow
                    .then(|| resolved(schema).get("xml").cloned())
                    .flatten()
            })
            .unwrap_or(Value::Null);
        let items = resolved(schema).get("items").map(resolved);
        XmlInfo {
            name: str_field(&own, "name").map(str::to_string),
            prefix: str_field(&own, "prefix").map(str::to_string),
            namespace: str_field(&own, "namespace").map(str::to_string),
            // OpenAPI 3.2's `nodeType`: `attribute` is `attribute: true`, and `element` on an
            // array is `wrapped: true` (its items inside one element).
            attribute: bool_field(&own, "attribute")
                || str_field(&own, "nodeType") == Some("attribute"),
            wrapped: bool_field(&own, "wrapped") || str_field(&own, "nodeType") == Some("element"),
            item_name: items
                .as_ref()
                .and_then(|i| i.get("xml"))
                .and_then(|x| str_field(x, "name"))
                .map(str::to_string),
        }
    }

    /// Whether the schema a `$ref` (chain) points to allows `null`.
    fn ref_nullable(&self, s: &Value, depth: usize) -> bool {
        match get_ref(s)
            .or_else(|| single_ref_wrapper(s))
            .and_then(ref_pointer)
        {
            Some(target) if depth < 16 => {
                let original = self.resolve(target).clone();
                // A `oneOf` that rejects `null` (matched by two members) doesn't allow it.
                if depth < 8 && self.oneof_rejects_null_at(&original, depth + 1) {
                    return false;
                }
                if let Some(ScalarAllOf::Ref(_, null) | ScalarAllOf::Inline(_, null)) =
                    self.scalar_all_of(&original)
                {
                    return null;
                }
                let (target, nullable) = strip_null(&original);
                nullable || self.ref_nullable(&target, depth + 1)
            }
            _ => false,
        }
    }

    /// A `$ref`'d schema merged into a struct (by `allOf`, or beside `properties`) loses its
    /// `not` and `propertyNames`: where `diagnostics::scan` counts them as checked (on the
    /// schema itself), they are reported here.
    fn warn_merged_keywords(&mut self, target_schema: &Value, target: &str) {
        let checked = [
            ("not", checkable_not(target_schema).is_some()),
            (
                "propertyNames",
                checkable_property_names_on(target_schema).is_some(),
            ),
        ];
        for (key, checked) in checked {
            if checked {
                self.warn_once(
                    crate::diagnostics::Diagnostic::new(
                        "unsupported-keyword",
                        crate::diagnostics::Impact::IgnoredConstraint,
                        format!("#{target}: schema keyword `{key}` is not enforced where the schema is merged into an object by `allOf`"),
                    )
                    .at(format!("{target}/{key}")),
                );
            }
        }
    }

    /// Flattens `allOf` into one property set. Later definitions override earlier ones, which
    /// lets a subtype narrow an inherited property (e.g. `kind: string` -> `kind: "cat"`).
    ///
    /// `additionalProperties: false` on any member closes the merged struct over *all* the
    /// merged properties: read literally, a closed base would reject every property its
    /// subtypes add, which is never what the spec means (and is what TypeSpec's
    /// `unevaluatedProperties: false` says outright).
    fn collect_fields(
        &mut self,
        s: &Value,
        ptr: &str,
        out: &mut Collected<'_>,
        visited: &mut HashSet<String>,
    ) {
        // A `$ref`'d schema's fields: an alias (`Base: {$ref: ...}`) used in `allOf` has the
        // fields of what it points to, and in OpenAPI 3.1 a `$ref` next to `properties` adds
        // to them.
        if let Some(target) = get_ref(s).and_then(ref_pointer)
            && visited.insert(target.to_string())
        {
            let target_schema = strip_null(self.resolve(target)).0;
            self.warn_merged_keywords(&target_schema, target);
            self.collect_fields(&target_schema, target, out, visited);
        }
        if let Some(Value::Array(members)) = s.get("allOf") {
            for (i, member) in members.iter().enumerate() {
                match get_ref(member).and_then(ref_pointer) {
                    Some(target) => {
                        if visited.insert(target.to_string()) {
                            let target_schema = strip_null(self.resolve(target)).0;
                            self.warn_merged_keywords(&target_schema, target);
                            self.collect_fields(&target_schema, target, out, visited);
                        }
                    }
                    None => {
                        let member_ptr = format!("{ptr}/allOf/{i}");
                        self.collect_fields(member, &member_ptr, out, visited);
                    }
                }
            }
        }
        if let Some(Value::Object(own)) = s.get("properties") {
            for (wire, schema) in own {
                let prop_ptr = format!("{ptr}/properties/{}", escape(wire));
                if let Some(previous) = out.props.get(wire).cloned() {
                    out.earlier.entry(wire.clone()).or_default().push(previous);
                }
                out.props.insert(wire.clone(), (schema.clone(), prop_ptr));
            }
        }
        if let Some(Value::Array(req)) = s.get("required") {
            out.required
                .extend(req.iter().filter_map(Value::as_str).map(str::to_string));
        }
        // Every `allOf` member's key rules apply: the stricter bounds, all dependencies.
        let rules = &mut *out.key_rules;
        if let Some(min) = s.get("minProperties").and_then(Value::as_u64) {
            rules.min = Some(rules.min.map_or(min, |m| m.max(min)));
        }
        if let Some(max) = s.get("maxProperties").and_then(Value::as_u64) {
            rules.max = Some(rules.max.map_or(max, |m| m.min(max)));
        }
        if let Some(Value::Object(dependent)) = s.get("dependentRequired") {
            for (key, required) in dependent {
                let required: Vec<String> = required
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect();
                if !required.is_empty() {
                    rules.dependent.push((key.clone(), required));
                }
            }
        }
        match s.get("additionalProperties") {
            // (A member's `false` beside another's typed values leaves the extra keys to the
            // map: composition by `allOf` extends, as `closed_structs_know_their_extra_keys`
            // documents.)
            Some(ap) if ap.is_object() => {
                // Every member's value schema applies: one flat `allOf` of them, at this
                // object's own pointer (so two objects refining one base don't share it).
                let at = format!("{ptr}/additionalProperties");
                *out.additional = Some(match out.additional.take() {
                    Some((earlier, _)) if earlier != *ap => {
                        let mut all = match earlier.get("allOf") {
                            Some(Value::Array(members))
                                if earlier.as_object().is_some_and(|m| m.len() == 1) =>
                            {
                                members.clone()
                            }
                            _ => vec![earlier],
                        };
                        all.push(ap.clone());
                        (serde_json::json!({ "allOf": all }), at)
                    }
                    _ => (ap.clone(), at),
                });
            }
            Some(Value::Bool(false)) => *out.closed = true,
            _ => {}
        }
    }

    // ---------------------------------------------------------------- types

    /// The Rust type for a schema used at `ptr`, plus whether null is allowed and the
    /// validation constraints found there.
    pub fn ty_of(
        &mut self,
        schema: &Value,
        ptr: &str,
        hint: &str,
        dir: Dir,
    ) -> (Ty, bool, Constraints) {
        let (s, mut nullable) = strip_null(schema);
        // An `allOf` refining a value allows `null` only if every member does.
        if let Some(ScalarAllOf::Ref(_, null) | ScalarAllOf::Inline(_, null)) =
            self.scalar_all_of(schema)
        {
            nullable = null;
        }
        let mut null_rejected = false;
        // `null` that two `oneOf` members accept, a `$ref`'d one included, matches both: the
        // `oneOf` rejects it.
        if nullable && self.oneof_rejects_null(schema) {
            nullable = false;
            null_rejected = true;
        }
        let constraints = self.full_constraints(&s, &mut Vec::new());
        if let Some(target) = get_ref(&s)
            .or_else(|| single_ref_wrapper(&s))
            .and_then(ref_pointer)
        {
            let target = target.to_string();
            // Nullability and constraints declared on the referenced schema apply here too
            // (e.g. `MaybeText: {type: [string, "null"]}` or `PositiveInt: {minimum: 1}`).
            // (Its constraints were merged in by `full_constraints`.)
            // (Unless a `oneOf` around it rejects `null`, matched by two of its members.)
            let target_schema = self.resolve(&target).clone();
            // (An `allOf` refining a value allows it only if every member does.)
            let target_null = match self.scalar_all_of(&target_schema) {
                Some(ScalarAllOf::Ref(_, null) | ScalarAllOf::Inline(_, null)) => null,
                None => strip_null(&target_schema).1,
            };
            // (Nor where the schema's own `type` leaves `null` out: both apply.)
            let type_rejects_null = !crate::spec::bool_field(schema, "nullable")
                && schema.get("type").is_some_and(|t| match t {
                    Value::String(t) => t != "null",
                    Value::Array(ts) => !ts.iter().any(|t| t == "null"),
                    _ => false,
                });
            nullable |= !null_rejected
                && !type_rejects_null
                && target_null
                && !self.oneof_rejects_null(&target_schema);
            return (
                Ty::Named(self.model_for(&target, dir)),
                nullable,
                constraints,
            );
        }
        let needs_model = s.get("enum").is_some()
            || s.get("const").is_some()
            || s.get("oneOf").is_some()
            || s.get("anyOf").is_some()
            || s.get("allOf").is_some()
            || s.get("properties").is_some()
            || closed_empty_object(&s);
        if needs_model {
            return (
                Ty::Named(self.inline_model(&s, ptr, hint, dir)),
                nullable,
                constraints,
            );
        }
        let (ty, _, _) = self.ty_of_plain(&s, ptr, hint, dir);
        (ty, nullable, constraints)
    }

    /// The constraints at a schema, merged with those of the schema it references (a
    /// constraint next to a `$ref` adds to the target's instead of replacing them) and with
    /// those of its array items or map values. `visiting` holds the `$ref`s being followed,
    /// so recursive schemas end instead of looping; any depth of plain nesting is followed.
    pub fn full_constraints(&self, s: &Value, visiting: &mut Vec<String>) -> Constraints {
        // An `allOf` refining a non-object value: its own rules and every member's.
        if self.scalar_all_of(s).is_some() {
            // Its own rules, element rules included (`items: {minLength: 2}` beside the
            // `allOf`), then every member's.
            let agreed = s.get("type").cloned().or_else(|| {
                s["allOf"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find_map(|m| followed_type(self, m))
            });
            let own = match s {
                Value::Object(map) => {
                    let mut map = map.clone();
                    map.remove("allOf");
                    // Typed as the members are, so its `items` are read as element rules.
                    if let Some(agreed) = agreed {
                        map.entry("type").or_insert(agreed);
                    }
                    Value::Object(map)
                }
                other => other.clone(),
            };
            let mut c = self.full_constraints(&own, visiting);
            // A member without a type (`{maxItems: 3, items: ...}`) is read as the type the
            // others give, so its `items` count.
            let members: Vec<Value> = s["allOf"]
                .as_array()
                .into_iter()
                .flatten()
                .cloned()
                .collect();
            let ty = s
                .get("type")
                .cloned()
                .or_else(|| members.iter().find_map(|m| followed_type(self, m)));
            for member in &members {
                let mut member = member.clone();
                if let (Some(object), Some(ty)) = (member.as_object_mut(), &ty)
                    && !object.contains_key("type")
                    && !object.contains_key("$ref")
                {
                    object.insert("type".into(), ty.clone());
                }
                c.merge(self.full_constraints(&member, visiting));
            }
            return c;
        }
        let mut c = constraints(s);
        // `allOf: [{$ref, ...}]`: the member's own keywords (`items`, ...) apply too, with its
        // `$ref`'s.
        if single_ref_wrapper(s).is_some() {
            c.merge(self.full_constraints(&s["allOf"][0], visiting));
        }
        if let Some(target) = get_ref(s).and_then(ref_pointer)
            && !visiting.iter().any(|v| v == target)
        {
            visiting.push(target.to_string());
            let (resolved, _) = strip_null(self.resolve(target));
            c.merge(self.full_constraints(&resolved, visiting));
            visiting.pop();
        }
        // `items` constrains elements wherever it appears, even next to a `$ref` whose
        // target says `type: array` (the use site needn't repeat the type).
        // (An object's `items` constrains nothing: its values are `additionalProperties`.)
        let map_values = || match str_field(s, "type") {
            Some("object") | None if s.get("properties").is_none() => {
                s.get("additionalProperties").filter(|v| v.is_object())
            }
            _ => None,
        };
        let referenced = get_ref(s).is_some() || single_ref_wrapper(s).is_some();
        if referenced && rules_in_elements(s) {
            self.rules_beside_ref.set(true);
        }
        // An array's elements are `items`, a map's `additionalProperties`, as `ty_of_plain`
        // decides (following a `$ref`: the use site needn't repeat the type).
        let element = match self.container(s, &mut HashSet::new()) {
            Some(Container::Array) => s.get("items"),
            Some(Container::Map) => map_values(),
            None => None,
        };
        if let Some(element) = element {
            let (element, _) = strip_null(element);
            let mut inner = self.full_constraints(&element, visiting);
            // Beside a `$ref`, the element's shape comes from the target, which these
            // keywords' checks don't follow reliably: they are dropped, and reported.
            if referenced && strip_rules(&mut inner) {
                self.rules_beside_ref.set(true);
            }
            if !inner.is_empty() {
                c.merge(Constraints {
                    items: Some(Box::new(inner)),
                    ..Constraints::default()
                });
            }
        }
        c
    }

    /// Whether a schema becomes an array or a map (`ty_of_plain`), following `$ref`s.
    fn container(&self, s: &Value, seen: &mut HashSet<String>) -> Option<Container> {
        match str_field(s, "type") {
            Some("array") => return Some(Container::Array),
            Some("object") => return Some(Container::Map),
            Some(_) => return None,
            None => {}
        }
        // A `$ref` use is what its target is, whatever keywords sit beside it.
        let Some(target) = get_ref(s)
            .or_else(|| single_ref_wrapper(s))
            .and_then(ref_pointer)
        else {
            return s
                .get("additionalProperties")
                .is_some_and(Value::is_object)
                .then_some(Container::Map);
        };
        if !seen.insert(target.to_string()) {
            return None;
        }
        let (target, _) = strip_null(self.resolve(target));
        self.container(&target, seen)
    }

    /// Types that never need their own model: scalars, arrays and maps.
    fn ty_of_plain(
        &mut self,
        s: &Value,
        ptr: &str,
        hint: &str,
        dir: Dir,
    ) -> (Ty, bool, Constraints) {
        let file = str_field(s, "format") == Some("binary")
            || (s.get("contentEncoding").is_none()
                && str_field(s, "contentMediaType").is_some_and(|m| {
                    let m = m.split(';').next().unwrap_or_default().trim();
                    !(m == "application/json" || m.ends_with("+json") || m.starts_with("text/"))
                }));
        // Lengths and patterns are about text: a schema with them stays a checked `String`.
        let text_rules = ["minLength", "maxLength", "pattern"]
            .iter()
            .any(|k| s.get(*k).is_some());
        if file && !text_rules && matches!(str_field(s, "type"), Some("string") | None) {
            return (Ty::Upload, false, Constraints::default());
        }
        let ty = match str_field(s, "type") {
            // A format with a Rust type (`--format-types`), unless the schema also constrains
            // the text: lengths and patterns apply to what was sent, which the type doesn't keep.
            Some("string") => match str_field(s, "format").and_then(|f| self.format_types.typed(f))
            {
                Some(typed)
                    if ["minLength", "maxLength", "pattern"]
                        .iter()
                        .all(|k| s.get(*k).is_none()) =>
                {
                    Ty::Format(typed)
                }
                _ => Ty::String,
            },
            Some("boolean") => Ty::Bool,
            Some("integer") => match str_field(s, "format") {
                Some("int32" | "int16" | "int8" | "uint8" | "uint16") => Ty::I32,
                // Beyond `i64::MAX`, up to `u64::MAX`.
                Some("uint64") => Ty::U64,
                // uint32 does not fit in i32.
                _ => Ty::I64,
            },
            Some("number") => match str_field(s, "format") {
                Some("float") => Ty::F32,
                _ => Ty::F64,
            },
            Some("array") => {
                let items = s.get("items").cloned().unwrap_or(Value::Bool(true));
                let (item, item_nullable, _) =
                    self.ty_of(&items, &format!("{ptr}/items"), &format!("{hint}Item"), dir);
                Ty::Vec(Box::new(nullable_ty(item, item_nullable)))
            }
            Some("object") | None
                if s.get("additionalProperties").is_some_and(Value::is_object) =>
            {
                let ap = &s["additionalProperties"];
                let (value, value_nullable, _) = self.ty_of(
                    ap,
                    &format!("{ptr}/additionalProperties"),
                    &format!("{hint}Value"),
                    dir,
                );
                Ty::Map(Box::new(nullable_ty(value, value_nullable)))
            }
            Some("object") => Ty::Map(Box::new(Ty::Json)),
            _ => Ty::Json,
        };
        (ty, false, Constraints::default())
    }

    // ---------------------------------------------------------------- post passes

    /// Runs the passes that need every model to exist.
    pub fn finish(&mut self) {
        if self.rules_beside_ref.get() {
            self.warn_once(crate::diagnostics::Diagnostic::new(
                "unsupported-keyword",
                crate::diagnostics::Impact::IgnoredConstraint,
                "schema keywords `not`, `propertyNames` and `contains` in the `items` or `additionalProperties` beside a `$ref` are not enforced (the `$ref`'d schema decides the type)",
            ));
        }
        self.fix_tag_fields();
        self.newtype_recursive_aliases();
        self.box_cycles();
    }

    /// `type Node = Vec<Node>` is illegal Rust, so a recursive alias becomes a newtype:
    /// `struct Node(Vec<Node>)`, which serializes exactly like the alias would.
    fn newtype_recursive_aliases(&mut self) {
        let aliases: Vec<String> = self
            .models
            .values()
            .filter(|m| matches!(m.kind, ModelKind::Alias(_)))
            .map(|m| m.name.clone())
            .collect();
        for name in aliases {
            let mut stack: Vec<String> = match &self.models[&name].kind {
                ModelKind::Alias(ty) => named_in(ty),
                _ => continue,
            };
            let mut seen = HashSet::new();
            let mut recursive = false;
            while let Some(node) = stack.pop() {
                if node == name {
                    recursive = true;
                    break;
                }
                if !seen.insert(node.clone()) {
                    continue;
                }
                if let Some(ModelKind::Alias(ty)) = self.models.get(&node).map(|m| &m.kind) {
                    stack.extend(named_in(ty));
                }
            }
            if recursive && let ModelKind::Alias(ty) = self.models[&name].kind.clone() {
                self.models[&name].kind = ModelKind::Newtype(ty);
            }
        }
    }

    /// Makes every subtype's discriminator field a single-value type (`CatKind`), so a
    /// `Cat` serializes correctly on its own and inside the `Pet` union.
    fn fix_tag_fields(&mut self) {
        let tagged: Vec<String> = self
            .models
            .values()
            .filter(|m| matches!(m.kind, ModelKind::Tagged { .. }))
            .map(|m| m.name.clone())
            .collect();
        for union_name in tagged {
            let ModelKind::Tagged { tag, variants } = self.models[&union_name].kind.clone() else {
                continue;
            };
            let mut updated = variants.clone();
            for variant in updated.iter_mut() {
                // A struct shared by several tag values can't be pinned to one of them: it keeps
                // a plain string field that the caller sets.
                if variants.iter().filter(|v| v.model == variant.model).count() > 1 {
                    variant.has_tag_field = matches!(
                        self.models.get(&variant.model).map(|m| &m.kind),
                        Some(ModelKind::Struct { fields, .. }) if fields.iter().any(|f| f.wire == tag)
                    );
                    continue;
                }
                let (has_field, pinned) = self.ensure_tag_field(
                    &variant.model,
                    &tag,
                    &variant.wire,
                    variant.implicit_wire,
                    &union_name,
                );
                variant.has_tag_field = has_field;
                if let Some(value) = pinned {
                    variant.wire = value;
                }
            }
            // The union reads the tag from the same object, so a closed variant that doesn't
            // declare it must still accept it.
            for variant in updated.iter().filter(|v| !v.has_tag_field) {
                if let Some(Model {
                    kind: ModelKind::Struct { extra_keys, .. },
                    ..
                }) = self.models.get_mut(&variant.model)
                    && !extra_keys.contains(&tag)
                {
                    extra_keys.push(tag.clone());
                }
            }
            let mut seen: HashMap<&str, &str> = HashMap::new();
            for v in &updated {
                if let Some(first) = seen.insert(v.wire.as_str(), v.model.as_str())
                    && first != v.model
                {
                    self.warnings.push(crate::diagnostics::Diagnostic::new("union-duplicate-tag", crate::diagnostics::Impact::IgnoredConstraint, format!(
                            "{union_name}: {first} and {} share {tag} = \"{}\"; they are tried in order",
                            v.model, v.wire
                        )));
                }
            }
            if let ModelKind::Tagged { variants, .. } = &mut self.models[&union_name].kind {
                *variants = updated;
            }
        }
    }

    /// Returns whether the variant carries the tag field, and the tag value the variant pins
    /// itself to when the union has no explicit mapping.
    fn ensure_tag_field(
        &mut self,
        model: &str,
        tag: &str,
        wire: &str,
        implicit_wire: bool,
        union_name: &str,
    ) -> (bool, Option<String>) {
        let Some(ModelKind::Struct { fields, .. }) = self.models.get(model).map(|m| m.kind.clone())
        else {
            return (false, None);
        };
        let Some(index) = fields.iter().position(|f| f.wire == tag) else {
            return (false, None);
        };
        let field = &fields[index];
        if let Ty::Named(existing) = &field.ty
            && let Some(ModelKind::Const { value }) = self.models.get(existing).map(|m| &m.kind)
        {
            if value == wire {
                return (true, None);
            }
            // Without an explicit mapping the default tag value is the schema name, but a
            // variant that pins its tag to a constant says what is really sent on the wire.
            if implicit_wire {
                return (true, Some(value.clone()));
            }
            self.warnings.push(crate::diagnostics::Diagnostic::new("union-tag-mismatch", crate::diagnostics::Impact::Other, format!(
                    "{union_name}: variant {model} has {tag} = \"{value}\" but the mapping says \"{wire}\""
                )));
            return (true, None);
        }
        if field.ty != Ty::String {
            return (false, None);
        }
        let const_name = unique(&format!("{model}{}", pascal(tag)), &mut self.taken);
        self.models.insert(
            const_name.clone(),
            Model {
                name: const_name.clone(),
                doc: Some(format!(
                    "The `{tag}` discriminator of [`{model}`]: always `\"{wire}\"`."
                )),
                kind: ModelKind::Const {
                    value: wire.to_string(),
                },
                xml_name: None,
            },
        );
        if let Some(Model {
            kind: ModelKind::Struct { fields, .. },
            ..
        }) = self.models.get_mut(model)
        {
            let field = &mut fields[index];
            field.ty = Ty::Named(const_name);
            field.required = true;
            field.nullable = false;
        }
        (true, None)
    }

    /// Boxes exactly the fields and variants that would otherwise make a type infinitely
    /// sized. `Vec` and maps already add indirection, so only direct containment counts.
    fn box_cycles(&mut self) {
        let edges: HashMap<String, Vec<String>> = self
            .models
            .values()
            .map(|m| (m.name.clone(), direct_targets(&m.kind)))
            .collect();
        let reaches = |from: &str, to: &str| -> bool {
            let mut stack = vec![from.to_string()];
            let mut seen = HashSet::new();
            while let Some(node) = stack.pop() {
                if node == to {
                    return true;
                }
                if seen.insert(node.clone()) {
                    stack.extend(edges.get(&node).into_iter().flatten().cloned());
                }
            }
            false
        };
        let mut plan: Vec<(String, usize)> = Vec::new();
        for model in self.models.values() {
            let targets: Vec<Option<String>> = match &model.kind {
                ModelKind::Struct { fields, .. } => {
                    fields.iter().map(|f| direct_name(&f.ty)).collect()
                }
                ModelKind::Tagged { variants, .. } => {
                    variants.iter().map(|v| Some(v.model.clone())).collect()
                }
                ModelKind::Untagged { variants, .. } => {
                    variants.iter().map(|v| direct_name(&v.ty)).collect()
                }
                _ => continue,
            };
            for (i, target) in targets.into_iter().enumerate() {
                if let Some(target) = target
                    && reaches(&target, &model.name)
                {
                    plan.push((model.name.clone(), i));
                }
            }
        }
        for (name, i) in plan {
            match &mut self.models[&name].kind {
                ModelKind::Struct { fields, .. } => fields[i].boxed = true,
                ModelKind::Tagged { variants, .. } => variants[i].boxed = true,
                ModelKind::Untagged { variants, .. } => variants[i].boxed = true,
                _ => {}
            }
        }
    }
}

/// Every model named anywhere inside a type, including inside `Vec`s and maps.
/// An array item's or map value's type, as `Option<T>` when it may be `null`. Any JSON
/// already holds `null`.
fn nullable_ty(ty: Ty, nullable: bool) -> Ty {
    if nullable && ty != Ty::Json {
        Ty::Nullable(Box::new(ty))
    } else {
        ty
    }
}

fn named_in(ty: &Ty) -> Vec<String> {
    match ty {
        Ty::Named(n) => vec![n.clone()],
        Ty::Vec(inner) | Ty::Map(inner) | Ty::Nullable(inner) => named_in(inner),
        _ => Vec::new(),
    }
}

fn direct_name(ty: &Ty) -> Option<String> {
    match ty {
        Ty::Named(n) => Some(n.clone()),
        _ => None,
    }
}

fn direct_targets(kind: &ModelKind) -> Vec<String> {
    match kind {
        ModelKind::Struct { fields, .. } => {
            fields.iter().filter_map(|f| direct_name(&f.ty)).collect()
        }
        ModelKind::Tagged { variants, .. } => variants.iter().map(|v| v.model.clone()).collect(),
        ModelKind::Untagged { variants, .. } => {
            variants.iter().filter_map(|v| direct_name(&v.ty)).collect()
        }
        ModelKind::Alias(ty) | ModelKind::Newtype(ty) => direct_name(ty).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// What `collect_fields` gathers from a schema and its `allOf` members.
struct Collected<'a> {
    props: &'a mut indexmap::IndexMap<String, (Value, String)>,
    required: &'a mut HashSet<String>,
    additional: &'a mut Option<(Value, String)>,
    closed: &'a mut bool,
    /// Every definition of a property that a later `allOf` member replaced, in order.
    earlier: &'a mut HashMap<String, Vec<(Value, String)>>,
    key_rules: &'a mut KeyRules,
}

/// `{type: object, additionalProperties: false}` without properties: only `{}` is valid, so
/// it becomes an empty struct that rejects every key instead of a map that keeps them.
fn closed_empty_object(s: &Value) -> bool {
    str_field(s, "type") == Some("object")
        && s.get("additionalProperties") == Some(&Value::Bool(false))
}

/// Whether `constraints` reads this keyword's value: one it drops (`maxLength: 2.0`, a number
/// `pattern`) must not count as checked.
fn read_by_constraints(key: &str, value: &Value) -> bool {
    match key {
        "minLength" | "maxLength" | "minItems" | "maxItems" => value.is_u64(),
        "minimum" | "maximum" | "multipleOf" => value.is_number(),
        "exclusiveMinimum" | "exclusiveMaximum" => value.is_number() || value.is_boolean(),
        "pattern" | "format" => value.is_string(),
        _ => false,
    }
}

/// Clears `not` and `keys` (`propertyNames`) at every depth; whether there were any.
fn strip_rules(c: &mut Constraints) -> bool {
    let mut any = !c.not.is_empty()
        || c.keys.is_some()
        || !c.contains.is_empty()
        || !c.prefix.is_empty()
        || !c.conditions.is_empty()
        || !c.pattern_values.is_empty();
    c.not.clear();
    c.contains.clear();
    c.prefix.clear();
    c.conditions.clear();
    c.pattern_values.clear();
    c.keys = None;
    if let Some(items) = c.items.as_deref_mut() {
        any |= strip_rules(items);
    }
    any
}

/// Whether `not` or `propertyNames` appear in a schema's `items` or `additionalProperties`,
/// at any depth of them.
fn rules_in_elements(s: &Value) -> bool {
    ["items", "additionalProperties"].iter().any(|k| {
        s.get(*k).is_some_and(|e| {
            e.get("not").is_some()
                || e.get("propertyNames").is_some()
                || e.get("contains").is_some()
                || rules_in_elements(e)
        })
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Container {
    Array,
    Map,
}

/// Whether a `propertyNames` schema only constrains strings in ways crabspec checks on a map's
/// keys: length, `pattern` and `format`.
fn checkable_property_names(names: &Value) -> bool {
    let Value::Object(names) = names else {
        return false;
    };
    names.iter().all(|(key, value)| match key.as_str() {
        "type" => value == "string",
        "minLength" | "maxLength" | "pattern" | "format" => read_by_constraints(key, value),
        "description" | "title" | "example" | "examples" | "$comment" | "deprecated" => true,
        _ => false,
    })
}

/// The keywords a `not` schema may use for crabspec to check it: those `constraints` reads,
/// plus annotations. (Anything else, `required`, `enum`, `type`, is reported.)
const NOT_KEYWORDS: &[&str] = &[
    "minimum",
    "maximum",
    "exclusiveMinimum",
    "exclusiveMaximum",
    "multipleOf",
    "minLength",
    "maxLength",
    "pattern",
    "minItems",
    "maxItems",
];

/// A schema's `not`, when crabspec checks it: the schema itself is a plain `string` (without
/// a `format`, which may make it another Rust type), `integer` or `array`, and the
/// `not` uses only `NOT_KEYWORDS`, at least one of them.
/// An array's `contains` (and `minContains`/`maxContains`), when crabspec checks it: the
/// array's items are a plain string, integer or array (as for `not`), and `contains` uses
/// only the keywords `not` may.
pub fn checkable_contains(schema: &Value) -> Option<ContainsRule> {
    // As lowering sees it: `null` stripped (`type: [string, "null"]` is `string`).
    let stripped = strip_null(schema).0;
    let schema = &stripped;
    // (`null` isn't an array: a nullable one is checked when present.)
    if schema.get("type").and_then(Value::as_str) != Some("array") {
        return None;
    }
    let contains = schema.get("contains")?;
    let items = schema.get("items").filter(|i| i.get("$ref").is_none())?;
    if !checkable_not_for(items, contains) {
        return None;
    }
    // `2.0` is an integer too; a count that isn't one leaves the rule unchecked.
    let count = |key: &str| -> Result<Option<u64>, ()> {
        match schema.get(key) {
            None => Ok(None),
            Some(v) => match (v.as_u64(), v.as_f64()) {
                (Some(n), _) => Ok(Some(n)),
                (None, Some(f)) if f >= 0.0 && f.fract() == 0.0 && f < 9.0e15 => Ok(Some(f as u64)),
                _ => Err(()),
            },
        }
    };
    let (min, max) = (count("minContains").ok()?, count("maxContains").ok()?);
    let mut shown = contains.clone();
    if let Value::Object(map) = &mut shown {
        map.retain(|k, _| NOT_KEYWORDS.contains(&k.as_str()));
    }
    Some(ContainsRule {
        constraints: constraints(contains),
        min: min.unwrap_or(1),
        max,
        shown: serde_json::to_string(&shown).unwrap_or_default(),
    })
}

/// Whether a schema has no rules at any depth of its items or values (it only types them).
fn rule_free(schema: &Value) -> bool {
    constraints(schema).is_empty()
        && ["items", "additionalProperties"].iter().all(|k| {
            schema
                .get(*k)
                .is_none_or(|e| !e.is_object() || rule_free(e))
        })
        && [
            "not",
            "contains",
            "prefixItems",
            "patternProperties",
            "if",
            "propertyNames",
            "$ref",
        ]
        .iter()
        .all(|k| schema.get(*k).is_none())
}

/// The schema without `nullable`: `null` is skipped by the checks below (an absent value).
fn without_null(schema: &Value) -> Value {
    let mut schema = schema.clone();
    if let Value::Object(map) = &mut schema {
        map.remove("nullable");
    }
    schema
}

/// `if`/`then`/`else` on a plain string, integer or array, each made of the keywords `not`
/// may use (a `then` or `else` alone may be absent).
pub fn checkable_condition(schema: &Value) -> Option<Condition> {
    // As lowering sees it: `null` stripped (`type: [string, "null"]` is `string`).
    let stripped = strip_null(schema).0;
    let schema = &stripped;
    let base = without_null(schema);
    let when = schema.get("if")?;
    let (then, otherwise) = (schema.get("then"), schema.get("else"));
    if !checkable_not_for(&base, when)
        || then.is_some_and(|t| !checkable_not_for(&base, t))
        || otherwise.is_some_and(|e| !checkable_not_for(&base, e))
    {
        return None;
    }
    Some(Condition {
        when: constraints(when),
        then: then.map(constraints),
        otherwise: otherwise.map(constraints),
    })
}

/// `prefixItems` on an array whose `items` is a plain string, integer or array with no rules
/// of its own (which, beside `prefixItems`, cover only the items after the prefix), each
/// position made of the keywords `not` may use.
pub fn checkable_prefix_items(schema: &Value) -> Option<Vec<Constraints>> {
    // As lowering sees it: `null` stripped (`type: [string, "null"]` is `string`).
    let stripped = strip_null(schema).0;
    let schema = &stripped;
    let prefix = schema.get("prefixItems")?.as_array()?;
    if schema.get("type").and_then(Value::as_str) != Some("array") {
        return None;
    }
    let items = schema.get("items").filter(|i| i.get("$ref").is_none())?;
    if !rule_free(items) {
        return None;
    }
    prefix
        .iter()
        .map(|p| checkable_not_for(items, p).then(|| constraints(p)))
        .collect()
}

/// `patternProperties` on a map (no `properties`) whose `additionalProperties` is a plain
/// string, integer or array with no rules of its own (which cover only the keys that match
/// no pattern), each pattern's schema made of the keywords `not` may use.
pub fn checkable_pattern_properties(schema: &Value) -> Option<Vec<(Constraints, Constraints)>> {
    // As lowering sees it: `null` stripped (`type: [string, "null"]` is `string`).
    let stripped = strip_null(schema).0;
    let schema = &stripped;
    let Value::Object(patterns) = schema.get("patternProperties")? else {
        return None;
    };
    if schema.get("properties").is_some() {
        return None;
    }
    let values = schema
        .get("additionalProperties")
        .filter(|v| v.is_object() && v.get("$ref").is_none())?;
    if !rule_free(values) {
        return None;
    }
    patterns
        .iter()
        .map(|(pattern, rules)| {
            checkable_not_for(values, rules).then(|| {
                (
                    Constraints {
                        patterns: vec![pattern.clone()],
                        ..Default::default()
                    },
                    constraints(rules),
                )
            })
        })
        .collect()
}

pub fn checkable_not(schema: &Value) -> Option<&Value> {
    let not = schema.get("not")?;
    checkable_not_for(schema, not).then_some(not)
}

/// Whether crabspec checks the `not` schema `not` on `schema`.
fn checkable_not_for(schema: &Value, not: &Value) -> bool {
    let (Value::Object(map), Value::Object(not)) = (schema, not) else {
        return false;
    };
    // `null` would fail the `not` (see `spec::strip_null`, which drops it while lowering).
    if map.get("nullable") == Some(&Value::Bool(true)) {
        return false;
    }
    let plain = match map.get("type").and_then(Value::as_str) {
        // A `format`, `contentMediaType` or `contentEncoding` can make it another Rust type
        // (a date, an upload, bytes).
        Some("string") => !["format", "contentMediaType", "contentEncoding"]
            .iter()
            .any(|k| map.contains_key(*k)),
        // Not `number`: an `f64` rounds the value sent (`9007199254740993` arrives as
        // `9007199254740992`), so a `not` could match a value it doesn't.
        Some("integer" | "array") => true,
        _ => false,
    };
    let shaped = [
        "$ref",
        "enum",
        "const",
        "oneOf",
        "anyOf",
        "allOf",
        "properties",
        "discriminator",
    ]
    .iter()
    .any(|k| map.contains_key(*k));
    let annotation = |k: &str| matches!(k, "description" | "title" | "$comment");
    // Each value must be one `constraints` reads: a keyword it drops (`minLength: 2.0`) would
    // make the `not` match more, and reject valid values.
    let keywords = not
        .iter()
        .all(|(k, v)| (k != "format" && read_by_constraints(k, v)) || annotation(k));
    let any = not.keys().any(|k| NOT_KEYWORDS.contains(&k.as_str()));
    // Bounds are integers written as integers below 2^53: a decimal literal is rounded on
    // reading (`1.0000000000000001` is `1`), and so are larger integers in an `f64`, so the
    // `not` could match values next to its bound.
    let exact = not.values().all(|v| match v {
        Value::Number(n) => {
            n.as_i64().is_some_and(|n| n.unsigned_abs() < 1 << 53)
                || n.as_u64().is_some_and(|n| n < 1 << 53)
        }
        _ => true,
    });
    // A numeric `exclusiveMinimum` replaces `minimum` in `constraints` instead of combining
    // with it: fine for a constraint (the looser bound is kept), wrong under `not`.
    plain && !shaped && keywords && any && exact
}

/// A schema's `propertyNames`, when crabspec checks it: the schema (with `null` stripped)
/// becomes a map, not a struct, union or `$ref`, and `propertyNames` is
/// `checkable_property_names`.
pub fn checkable_property_names_on(schema: &Value) -> Option<&Value> {
    let names = schema.get("propertyNames")?;
    checkable_names_for(schema, names).then_some(names)
}

/// Whether crabspec checks the `propertyNames` schema `names` on `schema`.
fn checkable_names_for(schema: &Value, names: &Value) -> bool {
    let Value::Object(map) = schema else {
        return false;
    };
    let shaped = [
        "$ref",
        "enum",
        "const",
        "oneOf",
        "anyOf",
        "allOf",
        "properties",
        "discriminator",
    ]
    .iter()
    .any(|k| map.contains_key(*k));
    let object = map.get("type").and_then(Value::as_str) == Some("object")
        || map
            .get("additionalProperties")
            .is_some_and(Value::is_object);
    object && !shaped && !closed_empty_object(schema) && checkable_property_names(names)
}

/// Validation keywords crabspec enforces. Handles both the 3.0 (boolean) and 3.1 (numeric)
/// forms of `exclusiveMinimum`/`exclusiveMaximum`.
pub fn constraints(s: &Value) -> Constraints {
    let num = |k: &str| s.get(k).and_then(Value::as_f64);
    let int = |k: &str| s.get(k).and_then(Value::as_u64);
    let exact = |k: &str| {
        s.get(k).and_then(|v| {
            v.as_i64()
                .map(i128::from)
                .or_else(|| v.as_u64().map(i128::from))
        })
    };
    let mut c = Constraints {
        min_length: int("minLength"),
        max_length: int("maxLength"),
        minimum: num("minimum"),
        maximum: num("maximum"),
        exclusive_minimum: bool_field(s, "exclusiveMinimum"),
        exclusive_maximum: bool_field(s, "exclusiveMaximum"),
        exact_minimum: exact("minimum"),
        exact_maximum: exact("maximum"),
        min_items: int("minItems"),
        max_items: int("maxItems"),
        patterns: Vec::new(),
        formats: Vec::new(),
        // A value that isn't a number is kept as NaN, so it is reported (and dropped) with
        // the other invalid divisors after lowering.
        multiple_of: s
            .get("multipleOf")
            .map(Divisor::from_json)
            .into_iter()
            .collect(),
        unique_items: bool_field(s, "uniqueItems"),
        min_properties: int("minProperties"),
        max_properties: int("maxProperties"),
        items: None,
        keys: None,
        not: Vec::new(),
        contains: Vec::new(),
        prefix: Vec::new(),
        conditions: Vec::new(),
        pattern_values: Vec::new(),
    };
    if let Some(names) = checkable_property_names_on(s) {
        let keys = constraints(names);
        if !keys.is_empty() {
            c.keys = Some(Box::new(keys));
        }
    }
    if let Some(not) = s.get("not").filter(|not| checkable_not_for(s, not)) {
        let mut shown = not.clone();
        if let Value::Object(map) = &mut shown {
            map.retain(|k, _| NOT_KEYWORDS.contains(&k.as_str()));
        }
        c.not.push(NotRule {
            constraints: constraints(not),
            shown: serde_json::to_string(&shown).unwrap_or_default(),
        });
    }
    if let Some(rule) = checkable_contains(s) {
        c.contains.push(rule);
    }
    if let Some(prefix) = checkable_prefix_items(s) {
        c.prefix = prefix;
    }
    if let Some(condition) = checkable_condition(s) {
        c.conditions.push(condition);
    }
    if let Some(patterns) = checkable_pattern_properties(s) {
        c.pattern_values = patterns;
    }
    if str_field(s, "type").is_none_or(|t| t == "string") {
        c.patterns = str_field(s, "pattern")
            .map(str::to_string)
            .into_iter()
            .collect();
        c.formats = str_field(s, "format")
            .and_then(StringFormat::from_name)
            .into_iter()
            .collect();
    }
    // OpenAPI 3.1's numeric `exclusiveMinimum` beside a `minimum`: the stricter of the two
    // (`minimum: 10, exclusiveMinimum: 5` still needs 10).
    if let Some(v) = num("exclusiveMinimum") {
        c.merge(Constraints {
            minimum: Some(v),
            exact_minimum: exact("exclusiveMinimum"),
            exclusive_minimum: true,
            ..Default::default()
        });
    }
    if let Some(v) = num("exclusiveMaximum") {
        c.merge(Constraints {
            maximum: Some(v),
            exact_maximum: exact("exclusiveMaximum"),
            exclusive_maximum: true,
            ..Default::default()
        });
    }
    // Sized integer formats imply their range (TypeSpec's uint8, int16, ...), since they are
    // stored in a wider Rust integer.
    let range = match (str_field(s, "type"), str_field(s, "format")) {
        (Some("integer" | "number"), Some("int8")) => Some((-128_i128, 127_i128)),
        (Some("integer" | "number"), Some("int16")) => Some((-32768, 32767)),
        (Some("integer" | "number"), Some("uint8")) => Some((0, 255)),
        (Some("integer" | "number"), Some("uint16")) => Some((0, 65535)),
        (Some("integer" | "number"), Some("uint32")) => Some((0, 4294967295)),
        (Some("integer" | "number"), Some("uint64")) => Some((0, i128::from(u64::MAX))),
        _ => None,
    };
    // Intersect with explicit bounds: `uint8` with `minimum: -100` still can't go below 0.
    if let Some((min, max)) = range {
        c.merge(Constraints {
            minimum: Some(min as f64),
            maximum: Some(max as f64),
            exact_minimum: Some(min),
            exact_maximum: Some(max),
            ..Constraints::default()
        });
    }
    c
}

/// What `Lowerer::scalar_all_of` makes of an `allOf` refining a non-object value.
enum ScalarAllOf {
    /// The named type of its first `$ref` member; whether every member allows `null`.
    Ref(String, bool),
    /// One schema of the type the members agree on; whether every member allows `null`.
    Inline(Value, bool),
}

/// The `type` of a schema, its `$ref`s followed.
fn followed_type(lowerer: &Lowerer<'_>, schema: &Value) -> Option<Value> {
    let mut schema = schema;
    for _ in 0..8 {
        match get_ref(schema)
            .and_then(ref_pointer)
            .and_then(|t| lowerer.doc.pointer(t))
        {
            Some(next) => schema = next,
            None => break,
        }
    }
    // Without one of its own, the type its `allOf` members agree on.
    schema.get("type").cloned().or_else(|| {
        schema
            .get("allOf")?
            .as_array()?
            .iter()
            .find_map(|m| followed_type(lowerer, m))
    })
}
