//! Emits `models.rs`: one Rust type per model, with serde and validation impls.

use proc_macro2::TokenStream;
use quote::quote;

use crate::ir::*;
use crate::naming::ident;
use crate::shape::{field_shape, shaped};

/// Tokens for a type. `prefix` qualifies model names (`models::` from the server module).
pub fn ty_tokens(ty: &Ty, prefix: &TokenStream) -> TokenStream {
    match ty {
        Ty::String => quote!(String),
        Ty::Bool => quote!(bool),
        Ty::I32 => quote!(i32),
        Ty::I64 => quote!(i64),
        Ty::U64 => quote!(u64),
        Ty::F32 => quote!(f32),
        Ty::F64 => quote!(f64),
        Ty::Json => quote!(serde_json::Value),
        Ty::Named(name) => {
            let name = ident(name);
            quote!(#prefix #name)
        }
        Ty::Vec(inner) => {
            let inner = ty_tokens(inner, prefix);
            quote!(Vec<#inner>)
        }
        Ty::Map(inner) => {
            let inner = ty_tokens(inner, prefix);
            quote!(std::collections::HashMap<String, #inner>)
        }
        Ty::Nullable(inner) => {
            let inner = ty_tokens(inner, prefix);
            quote!(Option<#inner>)
        }
        Ty::Format(format) => format_tokens(*format),
        Ty::Upload => quote!(rt::Upload),
    }
}

/// The Rust type of a typed format, e.g. `::uuid::Uuid`.
pub fn format_tokens(format: TypedFormat) -> TokenStream {
    format
        .rust_type()
        .parse()
        .expect("typed format paths are valid Rust")
}

/// The `rt::Wire` type that reads and writes a value of `ty` when it holds a typed format
/// (`--format-types`), directly or in arrays and maps: `Vec<rt::Fmt<::uuid::Uuid>>`. `None`
/// when serde's own impls read it. Aliases are expanded, so the result never names a model.
pub fn wire_tokens(ty: &Ty, models: &Models) -> Option<TokenStream> {
    match resolve(ty, models) {
        Ty::Format(format) => {
            let ty = format_tokens(*format);
            Some(quote!(rt::Fmt<#ty>))
        }
        Ty::Vec(inner) => wire_tokens(inner, models).map(|w| quote!(Vec<#w>)),
        Ty::Map(inner) => {
            wire_tokens(inner, models).map(|w| quote!(std::collections::HashMap<String, #w>))
        }
        Ty::Nullable(inner) => wire_tokens(inner, models).map(|w| quote!(Option<#w>)),
        _ => None,
    }
}

pub fn doc_attr(doc: &Option<String>) -> TokenStream {
    match doc {
        Some(text) if !text.trim().is_empty() => {
            // A bare `\r` isn't allowed in a doc comment: treat it as a line break.
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            let lines = text
                .trim()
                .lines()
                .map(|line| format!(" {}", line.trim_end()));
            quote!(#(#[doc = #lines])*)
        }
        _ => quote!(),
    }
}

/// Follows type aliases to the underlying type, for choosing which checks apply.
pub fn resolve<'a>(ty: &'a Ty, models: &'a Models) -> &'a Ty {
    let mut current = ty;
    for _ in 0..16 {
        match current {
            Ty::Named(name) => match models.get(name).map(|m| &m.kind) {
                Some(ModelKind::Alias(inner)) => current = inner,
                _ => return current,
            },
            _ => return current,
        }
    }
    current
}

/// Whether a type is a string on the wire (so a URL parameter is parsed as a JSON string).
pub fn is_stringish(ty: &Ty, models: &Models) -> bool {
    match resolve(ty, models) {
        Ty::String | Ty::Format(_) => true,
        Ty::Named(name) => matches!(
            models.get(name).map(|m| &m.kind),
            Some(ModelKind::StringEnum { .. } | ModelKind::Const { .. })
        ),
        _ => false,
    }
}

/// Module names a model can't take: they are already used in `models/mod.rs`, or are crates
/// the generated code names by path.
const RESERVED_MODULES: &[&str] = &[
    "rt",
    "patterns",
    "models",
    "server",
    "serde",
    "serde_json",
    "regex",
    "axum",
    "std",
    "core",
    "alloc",
];

/// `models/mod.rs` (the compiled patterns and re-exports), then one `models/<model>.rs` per
/// model. Every model is re-exported, so paths stay `models::Pet`.
pub fn models_files(api: &Api) -> Vec<(String, TokenStream)> {
    let mut taken = std::collections::HashSet::new();
    let files: Vec<(String, TokenStream)> = api
        .models
        .values()
        .map(|m| {
            let module = crate::naming::module_name(&m.name, RESERVED_MODULES, &mut taken);
            let tokens = model(m, &api.models);
            (module, tokens)
        })
        .collect();
    let patterns = patterns_module(api);
    let modules = files.iter().map(|(module, _)| {
        let module = quote::format_ident!("{module}");
        quote! {
            mod #module;
            pub use #module::*;
        }
    });
    let mut out = vec![(
        "mod.rs".to_string(),
        quote! {
            //! Every schema in the spec, one file each, all re-exported here.
            // A spec without schemas leaves these unused.
            #![allow(unused_imports)]

            use serde::{Deserialize, Serialize};
            use super::rt;

            #patterns
            #(#modules)*
        },
    )];
    out.extend(files.into_iter().map(|(module, tokens)| {
        (
            format!("{module}.rs"),
            quote! {
                #![allow(unused_imports)]

                use super::*;

                #tokens
            },
        )
    }));
    out
}

/// Every constraint in the API (models, union variants, parameters).
pub fn all_constraints(api: &Api) -> Vec<&Constraints> {
    let mut out = Vec::new();
    for model in api.models.values() {
        match &model.kind {
            ModelKind::Struct {
                fields,
                additional_constraints,
                ..
            } => {
                out.extend(fields.iter().map(|f| &f.constraints));
                out.push(additional_constraints);
            }
            ModelKind::Untagged { variants, .. } => {
                out.extend(variants.iter().map(|v| &v.constraints))
            }
            _ => {}
        }
    }
    for op in &api.operations {
        out.extend(op.params.iter().map(|p| &p.constraints));
        out.extend(op.body.iter().map(|b| &b.constraints));
        out.extend(op.responses.iter().map(|r| &r.constraints));
    }
    out
}

/// The static holding a pattern's compiled regex, named by a stable hash of the pattern so
/// both generated modules agree on it without sharing state.
pub fn pattern_static(pattern: &str) -> proc_macro2::Ident {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in pattern.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    quote::format_ident!("PATTERN_{hash:016X}")
}

/// `pub mod patterns`: one lazily compiled regex per distinct pattern in the spec.
fn patterns_module(api: &Api) -> TokenStream {
    fn collect(c: &Constraints, seen: &mut std::collections::BTreeSet<String>) {
        seen.extend(c.patterns.iter().cloned());
        if let Some(items) = &c.items {
            collect(items, seen);
        }
        if let Some(keys) = &c.keys {
            collect(keys, seen);
        }
        for rule in &c.not {
            collect(&rule.constraints, seen);
        }
        for rule in &c.contains {
            collect(&rule.constraints, seen);
        }
        for rules in &c.prefix {
            collect(rules, seen);
        }
        for condition in &c.conditions {
            for rules in std::iter::once(&condition.when)
                .chain(&condition.then)
                .chain(&condition.otherwise)
            {
                collect(rules, seen);
            }
        }
        for (key, rules) in &c.pattern_values {
            collect(key, seen);
            collect(rules, seen);
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    for c in all_constraints(api) {
        collect(c, &mut seen);
    }
    if seen.is_empty() {
        return quote!();
    }
    let statics = seen.iter().map(|pattern| {
        let name = pattern_static(pattern);
        // The spec's ECMAScript pattern, rewritten so Rust's regex matches the same strings.
        let translated = crate::ecma::translate(pattern).expect("unsupported patterns are dropped when lowering");
        let doc = format!(" `{pattern}`");
        quote! {
            #[doc = #doc]
            pub static #name: LazyLock<regex::Regex> =
                LazyLock::new(|| regex::Regex::new(#translated).expect("crabspec checked this pattern when generating"));
        }
    });
    quote! {
        /// Regular expressions from the spec's `pattern`s, compiled on first use.
        pub mod patterns {
            use std::sync::LazyLock;

            #(#statics)*
        }
    }
}

fn model(m: &Model, models: &Models) -> TokenStream {
    let name = ident(&m.name);
    let doc = doc_attr(&m.doc);
    let none = quote!();
    match &m.kind {
        ModelKind::Struct {
            fields,
            additional,
            additional_constraints,
            closed,
            extra_keys,
            key_rules,
        } => {
            let field_defs = fields.iter().map(|f| field_def(f, &none, models));
            let (default_fns, accessors): (Vec<_>, Vec<_>) = fields
                .iter()
                .filter_map(|f| default_accessor(f, models))
                .unzip();
            let accessors = (!accessors.is_empty()).then(|| {
                quote! {
                    impl #name {
                        #(#accessors)*
                    }
                }
            });
            let raw_fns = fields
                .iter()
                .filter_map(|f| raw_unique_fn(f, models).or_else(|| wire_fns(f, models)));
            // Extra keys of the map hold arrays checked for `uniqueItems` while parsing.
            let additional_plan = additional.as_ref().and_then(|ty| {
                unique_plan(
                    &Ty::Map(Box::new(ty.clone())),
                    &Constraints {
                        items: Some(Box::new(additional_constraints.clone())),
                        ..Constraints::default()
                    },
                    models,
                )
            });
            // `rt::Closed` rejects keys that are neither fields nor `extra_keys`
            // (`additionalProperties: false`); `rt::MapOnly` ignores them.
            let reader = if *closed {
                quote!(rt::Closed(d, &[#(#extra_keys),*]))
            } else {
                quote!(rt::MapOnly(d))
            };
            // `minProperties`, `maxProperties` and `dependentRequired`, on the keys as sent.
            let reader = if key_rules.is_empty() {
                reader
            } else {
                let (min, max) = (opt_u64(key_rules.min), opt_u64(key_rules.max));
                let dependent = key_rules
                    .dependent
                    .iter()
                    .map(|(key, required)| quote!((#key, &[#(#required),*])));
                quote!(rt::Counted(#reader, &rt::KeyRules { min: #min, max: #max, dependent: &[#(#dependent),*] }))
            };
            // Typed formats in the extra keys' values are read and written through `rt::Wire`.
            let additional_wire = additional
                .as_ref()
                .and_then(|ty| wire_tokens(&Ty::Map(Box::new(ty.clone())), models));
            let extra = additional.as_ref().map(|ty| {
                let ty = ty_tokens(ty, &none);
                let with = if additional_wire.is_some() {
                    Some(quote!(#[serde(deserialize_with = "de_additional_properties", serialize_with = "ser_additional_properties")]))
                } else {
                    additional_plan
                        .is_some()
                        .then(|| quote!(#[serde(deserialize_with = "de_additional_properties")]))
                };
                quote! {
                    /// Properties not listed in the schema.
                    #[serde(flatten)]
                    #with
                    pub additional_properties: std::collections::HashMap<String, #ty>,
                }
            });
            let additional_wire_fns = additional_wire.as_ref().map(|wire| {
                let ty = ty_tokens(additional.as_ref().expect("a wire implies a map"), &none);
                quote! {
                    fn de_additional_properties<'de, D: serde::Deserializer<'de>>(d: D) -> Result<std::collections::HashMap<String, #ty>, D::Error> {
                        <#wire as rt::Wire>::de(d)
                    }

                    fn ser_additional_properties<S: serde::Serializer>(v: &std::collections::HashMap<String, #ty>, s: S) -> Result<S::Ok, S::Error> {
                        <#wire as rt::Wire>::ser(v, s)
                    }
                }
            });
            let additional_raw = additional_plan.as_ref().map(|plan| {
                let ty = ty_tokens(additional.as_ref().expect("plan implies a map"), &none);
                quote! {
                    fn de_additional_properties<'de, D: serde::Deserializer<'de>>(d: D) -> Result<std::collections::HashMap<String, #ty>, D::Error> {
                        rt::unique_raw(d, #plan)
                    }
                }
            });
            let checks = fields.iter().map(|f| field_checks(f, models));
            let extra_check = additional.as_ref().map(|ty| {
                let checks = constraint_checks(
                    ty,
                    additional_constraints,
                    models,
                    &quote!(errors),
                    &quote!(patterns::),
                );
                let each = (!checks.is_empty()).then(|| {
                    quote! {
                        for (k, v) in &self.additional_properties {
                            let p = rt::Path::Field(path, k);
                            #checks
                        }
                    }
                });
                // Like fields: recurse only into values that hold more to check, so a float's
                // finite check isn't reported twice.
                let nested = may_need_validation(ty, models)
                    .then(|| quote!(rt::Validate::validate_at(&self.additional_properties, path, errors);));
                quote! {
                    #each
                    #nested
                }
            });
            quote! {
                #doc
                // `remote = "Self"` turns the derives into inherent functions, so the trait
                // impls below can route deserialization through `rt::MapOnly`: a struct is a
                // JSON object, never an array of its fields.
                #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
                #[serde(remote = "Self")]
                pub struct #name {
                    #(#field_defs)*
                    #extra
                }

                impl Serialize for #name {
                    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                        #name::serialize(self, s)
                    }
                }

                impl<'de> Deserialize<'de> for #name {
                    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                        #name::deserialize(#reader)
                    }
                }

                #(#default_fns)*
                #accessors
                #(#raw_fns)*
                #additional_raw
                #additional_wire_fns

                impl rt::Validate for #name {
                    #[allow(unused_variables)]
                    fn validate_at(&self, path: &rt::Path<'_>, errors: &mut Vec<rt::ValidationError>) {
                        #(#checks)*
                        #extra_check
                    }
                }
            }
        }
        ModelKind::StringEnum { variants } => {
            let defs = variants.iter().map(|(wire, v)| {
                let v = ident(v);
                quote!(#[serde(rename = #wire)] #v,)
            });
            let strs = variants.iter().map(|(wire, v)| {
                let v = ident(v);
                quote!(Self::#v => #wire,)
            });
            quote! {
                #doc
                #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
                pub enum #name {
                    #(#defs)*
                }

                impl #name {
                    pub fn as_str(&self) -> &'static str {
                        match self {
                            #(#strs)*
                        }
                    }
                }

                impl std::fmt::Display for #name {
                    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str(self.as_str())
                    }
                }

                impl rt::Validate for #name {
                    fn validate_at(&self, _: &rt::Path<'_>, _: &mut Vec<rt::ValidationError>) {}
                }
            }
        }
        ModelKind::BoolConst { value } => quote! {
            #doc
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
            pub struct #name;

            impl #name {
                pub const VALUE: bool = #value;
            }

            impl Serialize for #name {
                fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                    s.serialize_bool(Self::VALUE)
                }
            }

            impl<'de> Deserialize<'de> for #name {
                fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                    if bool::deserialize(d)? == Self::VALUE {
                        Ok(#name)
                    } else {
                        Err(serde::de::Error::custom(format_args!("expected {}", Self::VALUE)))
                    }
                }
            }

            impl rt::Validate for #name {
                fn validate_at(&self, _: &rt::Path<'_>, _: &mut Vec<rt::ValidationError>) {}
            }
        },
        ModelKind::Const { value } => quote! {
            #doc
            #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
            pub struct #name;

            impl #name {
                pub const VALUE: &'static str = #value;
            }

            impl Serialize for #name {
                fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                    s.serialize_str(Self::VALUE)
                }
            }

            impl<'de> Deserialize<'de> for #name {
                fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                    rt::expect_const(d, Self::VALUE).map(|()| #name)
                }
            }

            impl std::fmt::Display for #name {
                fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str(Self::VALUE)
                }
            }

            impl rt::Validate for #name {
                fn validate_at(&self, _: &rt::Path<'_>, _: &mut Vec<rt::ValidationError>) {}
            }
        },
        ModelKind::IntEnum { variants } => {
            let defs = variants.iter().map(|(n, v)| {
                let v = ident(v);
                quote!(#v = #n,)
            });
            let arms = variants.iter().map(|(n, v)| {
                let v = ident(v);
                quote!(#n => Ok(Self::#v),)
            });
            let expected = format!(
                "expected one of {}",
                variants
                    .iter()
                    .map(|(n, _)| n.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            quote! {
                #doc
                #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
                #[repr(i64)]
                pub enum #name {
                    #(#defs)*
                }

                impl Serialize for #name {
                    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                        s.serialize_i64(*self as i64)
                    }
                }

                impl<'de> Deserialize<'de> for #name {
                    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                        match i64::deserialize(d)? {
                            #(#arms)*
                            other => Err(serde::de::Error::custom(format_args!("invalid value {other}, {}", #expected))),
                        }
                    }
                }

                impl std::fmt::Display for #name {
                    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        write!(f, "{}", *self as i64)
                    }
                }

                impl rt::Validate for #name {
                    fn validate_at(&self, _: &rt::Path<'_>, _: &mut Vec<rt::ValidationError>) {}
                }
            }
        }
        ModelKind::Tagged { tag, variants } => {
            let defs = variants.iter().map(|v| {
                let vi = ident(&v.ident);
                let ty = ident(&v.model);
                if v.boxed {
                    quote!(#vi(Box<#ty>),)
                } else {
                    quote!(#vi(#ty),)
                }
            });
            let ser = variants.iter().map(|v| {
                let vi = ident(&v.ident);
                let wire = &v.wire;
                if v.has_tag_field {
                    quote!(Self::#vi(v) => v.serialize(s),)
                } else {
                    quote!(Self::#vi(v) => rt::serialize_tagged(s, #tag, #wire, v),)
                }
            });
            // Variants sharing a tag value (OpenAI's InputMessage/OutputMessage are both
            // `"message"`) are tried in order; the last one reports the error.
            let mut by_wire: indexmap::IndexMap<&str, Vec<&TaggedVariant>> =
                indexmap::IndexMap::new();
            for v in variants {
                by_wire.entry(v.wire.as_str()).or_default().push(v);
            }
            let de = by_wire.iter().map(|(wire, group)| {
                let wrap = |v: &TaggedVariant| {
                    let vi = ident(&v.ident);
                    if v.boxed {
                        quote!(|v| Self::#vi(Box::new(v)))
                    } else {
                        quote!(Self::#vi)
                    }
                };
                let (last, earlier) = group.split_last().expect("non-empty group");
                let attempts = earlier.iter().map(|v| {
                    let ty = ident(&v.model);
                    let wrap = wrap(v);
                    quote! {
                        if let Ok(v) = <#ty as Deserialize>::deserialize(&value) {
                            return Ok((#wrap)(v));
                        }
                    }
                });
                let last_wrap = wrap(last);
                quote! {
                    Some(#wire) => {
                        #(#attempts)*
                        rt::from_value(value).map(#last_wrap)
                    }
                }
            });
            let checks = variants.iter().map(|v| {
                let vi = ident(&v.ident);
                quote!(Self::#vi(v) => rt::Validate::validate_at(v, path, errors),)
            });
            // `From` only for structs used by exactly one variant, or the impls would conflict.
            let froms = variants
                .iter()
                .filter(|v| variants.iter().filter(|o| o.model == v.model).count() == 1)
                .map(|v| {
                    let vi = ident(&v.ident);
                    let ty = ident(&v.model);
                    let body = if v.boxed {
                        quote!(Self::#vi(Box::new(v)))
                    } else {
                        quote!(Self::#vi(v))
                    };
                    quote! {
                        impl From<#ty> for #name {
                            fn from(v: #ty) -> Self { #body }
                        }
                    }
                });
            let expected = format!(
                "unknown `{tag}` value; expected one of: {}",
                variants
                    .iter()
                    .map(|v| v.wire.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            quote! {
                #doc
                #[derive(Debug, Clone, PartialEq)]
                pub enum #name {
                    #(#defs)*
                }

                impl Serialize for #name {
                    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                        match self {
                            #(#ser)*
                        }
                    }
                }

                impl<'de> Deserialize<'de> for #name {
                    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                        let value = serde_json::Value::deserialize(d)?;
                        let tag = value.get(#tag).and_then(serde_json::Value::as_str).map(str::to_string);
                        match tag.as_deref() {
                            #(#de)*
                            Some(other) => Err(serde::de::Error::custom(format_args!("{}, found `{other}`", #expected))),
                            None => Err(serde::de::Error::missing_field(#tag)),
                        }
                    }
                }

                impl rt::Validate for #name {
                    fn validate_at(&self, path: &rt::Path<'_>, errors: &mut Vec<rt::ValidationError>) {
                        match self {
                            #(#checks)*
                        }
                    }
                }

                #(#froms)*
            }
        }
        ModelKind::Untagged {
            variants,
            exclusive,
        } => {
            // A variant holding a typed format is written through `rt::Wire` (`ser_<variant>`).
            let ser_fn = |v: &UntaggedVariant| {
                quote::format_ident!("ser_{}", crate::naming::snake(&v.ident))
            };
            let defs = variants.iter().map(|v| {
                let vi = ident(&v.ident);
                let ty = ty_tokens(&v.ty, &none);
                let with = (!v.boxed && wire_tokens(&v.ty, models).is_some()).then(|| {
                    let name = ser_fn(v).to_string();
                    quote!(#[serde(serialize_with = #name)])
                });
                if v.boxed {
                    quote!(#vi(Box<#ty>),)
                } else {
                    quote!(#with #vi(#ty),)
                }
            });
            let ser_fns = variants.iter().filter(|v| !v.boxed).filter_map(|v| {
                let wire = wire_tokens(&v.ty, models)?;
                let name = ser_fn(v);
                let ty = ty_tokens(&v.ty, &none);
                Some(quote! {
                    fn #name<S: serde::Serializer>(v: &#ty, s: S) -> Result<S::Ok, S::Error> {
                        <#wire as rt::Wire>::ser(v, s)
                    }
                })
            });
            // Each variant checks its own constraints (e.g. `uint8` vs the literal `-1`).
            let checks = variants.iter().map(|v| {
                let vi = ident(&v.ident);
                let own = if v.boxed {
                    quote!()
                } else {
                    constraint_checks(
                        &v.ty,
                        &v.constraints,
                        models,
                        &quote!(errors),
                        &quote!(patterns::),
                    )
                };
                let nested = may_need_validation(&v.ty, models)
                    .then(|| quote!(rt::Validate::validate_at(v, &p, errors);));
                if own.is_empty() && nested.is_none() {
                    return (false, quote!(Self::#vi(_) => {}));
                }
                (
                    true,
                    quote!(Self::#vi(v) => {
                        let p = *path;
                        #own
                        #nested
                    }),
                )
            });
            let (uses, checks): (Vec<bool>, Vec<TokenStream>) = checks.unzip();
            // A union of typed formats and plain values may have nothing to check.
            let unused = (!uses.contains(&true)).then(|| quote!(#[allow(unused_variables)]));
            // serde's `untagged` takes the first variant that parses. crabspec takes the first
            // that parses *and* passes validation, falling back to the first that parsed so the
            // validation errors are reported. An exclusive union (`oneOf`) tries every variant
            // and rejects a value that two of them accept.
            let attempts = variants.iter().map(|v| {
                let vi = ident(&v.ident);
                let ty = ty_tokens(&v.ty, &none);
                let wrap = if v.boxed {
                    quote!(Self::#vi(Box::new(v)))
                } else {
                    quote!(Self::#vi(v))
                };
                // An object variant can't match a value that isn't an object or lacks one of
                // its required keys: skip it before parsing a possibly huge subtree.
                let guard = match resolve(&v.ty, models) {
                    Ty::Named(n) => match models.get(n).map(|m| &m.kind) {
                        Some(ModelKind::Struct { fields, .. }) => {
                            let required: Vec<_> =
                                fields.iter().filter(|f| f.required).map(|f| &f.wire).collect();
                            if required.is_empty() {
                                quote!(value.is_object() &&)
                            } else {
                                quote!(value.as_object().is_some_and(|o| true #(&& o.contains_key(#required))*) &&)
                            }
                        }
                        _ => quote!(),
                    },
                    _ => quote!(),
                };
                // Arrays whose items can't be compared once parsed are checked as sent.
                let unique = unique_plan(&v.ty, &v.constraints, models)
                    .map(|plan| quote!(rt::UniquePlan::check(#plan, &value).is_ok() &&));
                let parse = match wire_tokens(&v.ty, models) {
                    Some(wire) if !v.boxed => quote!(<#wire as rt::Wire>::de(&value)),
                    _ => quote!(<#ty as Deserialize>::deserialize(&value)),
                };
                let variant = &v.ident;
                // Exclusivity is checked at any depth (the work budget still applies).
                let deep_exclusive = if *exclusive {
                    quote!(&& !exclusive)
                } else {
                    // Inside an exclusive union, every match counts: keep validating.
                    quote!(&& !rt::UnionScope::under_exclusive())
                };
                let accept = if *exclusive {
                    quote! {
                        if !exclusive {
                            return Ok(candidate);
                        }
                        if let Some((first, _)) = &matched {
                            return Err(serde::de::Error::custom(format_args!("data matches both `{first}` and `{}`; `oneOf` allows exactly one", #variant)));
                        }
                        matched = Some((#variant, candidate));
                    }
                } else {
                    quote!(return Ok(candidate);)
                };
                quote! {
                    if scope.attempt() && #guard #unique let Ok(v) = #parse {
                        let candidate = #wrap;
                        if !scope.explore() #deep_exclusive {
                            return Ok(candidate);
                        }
                        if rt::Validate::validate(&candidate).is_ok() {
                            #accept
                        } else {
                            parsed.get_or_insert(candidate);
                        }
                    }
                }
            });
            let no_match = format!("data did not match any variant of `{}`", m.name);
            let (exclusive_setup, exclusive_result) = if *exclusive {
                (
                    quote! {
                        // Generated clients decode responses leniently: the first match wins.
                        let exclusive = !rt::UnionScope::lenient();
                        let _exclusive_scope = exclusive.then(rt::UnionScope::exclusive);
                        let mut matched: Option<(&str, Self)> = None;
                    },
                    quote! {
                        if let Some((_, v)) = matched {
                            return Ok(v);
                        }
                    },
                )
            } else {
                (quote!(), quote!())
            };
            quote! {
                #doc
                #[derive(Debug, Clone, PartialEq, Serialize)]
                #[serde(untagged)]
                pub enum #name {
                    #(#defs)*
                }

                #(#ser_fns)*

                impl<'de> Deserialize<'de> for #name {
                    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                        let scope = rt::UnionScope::enter();
                        if scope.too_deep() {
                            return Err(serde::de::Error::custom("unions are nested too deeply"));
                        }
                        let value = serde_json::Value::deserialize(d)?;
                        if !scope.buffered(&value) {
                            return Err(serde::de::Error::custom("value is too deeply nested or too complex to match"));
                        }
                        let mut parsed: Option<Self> = None;
                        #exclusive_setup
                        #(#attempts)*
                        if scope.aborted() {
                            return Err(serde::de::Error::custom("value is too deeply nested or too complex to match"));
                        }
                        #exclusive_result
                        parsed.ok_or_else(|| serde::de::Error::custom(#no_match))
                    }
                }

                impl rt::Validate for #name {
                    #unused
                    fn validate_at(&self, path: &rt::Path<'_>, errors: &mut Vec<rt::ValidationError>) {
                        match self {
                            #(#checks)*
                        }
                    }
                }
            }
        }
        ModelKind::Newtype(ty) => {
            let ty = ty_tokens(ty, &none);
            quote! {
                #doc
                #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
                #[serde(transparent)]
                pub struct #name(pub #ty);

                impl rt::Validate for #name {
                    fn validate_at(&self, path: &rt::Path<'_>, errors: &mut Vec<rt::ValidationError>) {
                        rt::Validate::validate_at(&self.0, path, errors);
                    }
                }
            }
        }
        ModelKind::Alias(ty) => {
            let ty = ty_tokens(ty, &none);
            quote! {
                #doc
                pub type #name = #ty;
            }
        }
    }
}

fn field_def(f: &Field, prefix: &TokenStream, models: &Models) -> TokenStream {
    let name = ident(&f.ident);
    let doc = doc_attr(&f.doc);
    let mut ty = ty_tokens(&f.ty, prefix);
    if f.boxed {
        ty = quote!(Box<#ty>);
    }
    let rename = (f.wire != f.ident).then(|| {
        let wire = &f.wire;
        quote!(#[serde(rename = #wire)])
    });
    // Arrays whose items Rust can't compare as JSON are checked for `uniqueItems` while
    // parsing, by the field's own `de_<field>` (see `raw_unique_fn`).
    let raw = unique_plan(&f.ty, &f.constraints, models).is_some();
    let de = format!("de_{}", f.ident);
    // Typed formats are read and written by the field's `de_<field>` and `ser_<field>` (see
    // `wire_fns`). Only plain arrays and maps hold them, so `raw` never applies too.
    if !f.boxed && wire_tokens(&f.ty, models).is_some() {
        let ser = format!("ser_{}", f.ident);
        let attrs = match (f.required, f.nullable) {
            (true, _) => quote!(#[serde(deserialize_with = #de, serialize_with = #ser)]),
            (false, false) => {
                quote!(#[serde(default, deserialize_with = #de, serialize_with = #ser, skip_serializing_if = "Option::is_none")])
            }
            (false, true) => {
                quote!(#[serde(default, deserialize_with = #de, serialize_with = #ser, skip_serializing_if = "rt::Presence::is_absent")])
            }
        };
        let ty = shaped(field_shape(f), ty);
        return quote! {
            #doc
            #rename
            #attrs
            pub #name: #ty,
        };
    }
    let attrs = match (f.required, f.nullable) {
        (true, false) if raw => quote!(#[serde(deserialize_with = #de)]),
        (true, false) => quote!(),
        (true, true) => {
            let with = if raw {
                de.as_str()
            } else {
                "rt::required_nullable"
            };
            quote!(#[serde(deserialize_with = #with)])
        }
        (false, false) => {
            let with = if raw { de.as_str() } else { "rt::non_null" };
            quote!(#[serde(default, deserialize_with = #with, skip_serializing_if = "Option::is_none")])
        }
        (false, true) if raw => {
            quote!(#[serde(default, deserialize_with = #de, skip_serializing_if = "rt::Presence::is_absent")])
        }
        (false, true) => {
            quote!(#[serde(default, skip_serializing_if = "rt::Presence::is_absent")])
        }
    };
    let ty = shaped(field_shape(f), ty);
    quote! {
        #doc
        #rename
        #attrs
        pub #name: #ty,
    }
}

fn opt_u64(v: Option<u64>) -> TokenStream {
    match v {
        Some(n) => quote!(Some(#n)),
        None => quote!(None),
    }
}

/// An integer bound as an exact `i128` literal: the spec's integer when it wrote one, else
/// the `f64` rounded inward (`minimum: 0.5` is `minimum: 1` for an integer, and no longer
/// exclusive). Returns the tokens and whether it's exclusive.
fn int_bound(
    float: Option<f64>,
    exact: Option<i128>,
    exclusive: bool,
    lower: bool,
) -> (TokenStream, bool) {
    let (value, exclusive) = match (exact, float) {
        (Some(n), _) => (n, exclusive),
        (None, Some(f)) if f.fract() == 0.0 => (f as i128, exclusive),
        (None, Some(f)) if lower => (f.ceil() as i128, false),
        (None, Some(f)) => (f.floor() as i128, false),
        (None, None) => return (quote!(None), false),
    };
    let lit = proc_macro2::Literal::i128_unsuffixed(value);
    (quote!(Some(#lit)), exclusive)
}

fn opt_f64(v: Option<f64>) -> TokenStream {
    match v {
        Some(n) => quote!(Some(#n)),
        None => quote!(None),
    }
}

/// Constraint checks for a value bound to `v` (a reference) at path `p`.
/// `errors` names the `&mut Vec<ValidationError>` in scope.
pub fn constraint_checks(
    ty: &Ty,
    c: &Constraints,
    models: &Models,
    errors: &TokenStream,
    patterns: &TokenStream,
) -> TokenStream {
    // A nullable value's `not` applies to the value inside, checked by the recursion.
    let rules = !c.not.is_empty()
        || !c.contains.is_empty()
        || !c.prefix.is_empty()
        || !c.conditions.is_empty()
        || !c.pattern_values.is_empty();
    if !rules || matches!(resolve(ty, models), Ty::Nullable(_)) {
        return value_checks(ty, c, models, errors, patterns);
    }
    let rest = Constraints {
        not: Vec::new(),
        contains: Vec::new(),
        prefix: Vec::new(),
        conditions: Vec::new(),
        pattern_values: Vec::new(),
        ..c.clone()
    };
    let checks = value_checks(ty, &rest, models, errors, patterns);
    // `not`: the value is rejected when the `not` schema's checks find nothing wrong.
    let nots = c.not.iter().map(|rule| {
        let inner = quote!(__not_errors);
        let checks = constraint_checks(ty, &rule.constraints, models, &inner, patterns);
        let message = format!("must not match `{}`", rule.shown);
        let error =
            quote!(#errors.push(rt::ValidationError::new(&p, rt::ErrorCode::Invalid, #message)););
        // Nothing to check for this type: every value matches the `not` schema.
        if checks.is_empty() {
            return error;
        }
        quote! {
            {
                let mut __not: Vec<rt::ValidationError> = Vec::new();
                {
                    let __not_errors = &mut __not;
                    #checks
                }
                if __not.is_empty() {
                    #error
                }
            }
        }
    });
    // `contains`: the items that pass its checks are counted.
    let containses = c.contains.iter().map(|rule| {
        let Ty::Vec(item) = resolve(ty, models) else {
            return quote!();
        };
        let inner = quote!(__contains_errors);
        let checks = constraint_checks(item, &rule.constraints, models, &inner, patterns);
        let min = rule.min;
        let max = match rule.max {
            Some(max) => quote!(Some(#max)),
            None => quote!(None::<u64>),
        };
        let shown = &rule.shown;
        // `minContains: 0`: no lower bound to compare.
        let below = if min == 0 { quote!(false) } else { quote!(__count < #min) };
        let count = if checks.is_empty() {
            quote!(v.len() as u64)
        } else {
            quote!(v.iter().filter(|__item| {
                let v = *__item;
                let mut __matched: Vec<rt::ValidationError> = Vec::new();
                {
                    let __contains_errors = &mut __matched;
                    #checks
                }
                __matched.is_empty()
            }).count() as u64)
        };
        quote! {
            {
                let __count: u64 = #count;
                let __max: Option<u64> = #max;
                if #below || __max.is_some_and(|m| __count > m) {
                    #errors.push(rt::ValidationError::new(&p, rt::ErrorCode::Invalid, format!("must contain {} item(s) matching `{}`, found {__count}", match __max { Some(m) if m == #min => format!("exactly {m}"), Some(m) => format!("{}..={m}", #min), None => format!("at least {}", #min) }, #shown)));
                }
            }
        }
    });
    // `prefixItems`: the item at each position, when there is one.
    let prefix = c.prefix.iter().enumerate().map(|(i, rules)| {
        let Ty::Vec(item) = resolve(ty, models) else {
            return quote!();
        };
        let checks = constraint_checks(item, rules, models, errors, patterns);
        if checks.is_empty() {
            return quote!();
        }
        let item = if i == 0 {
            quote!(v.first())
        } else {
            quote!(v.get(#i))
        };
        quote! {
            if let Some(v) = #item {
                let p = rt::Path::Index(&p, #i);
                #checks
            }
        }
    });
    // `if`/`then`/`else`: `then` for a value that passes `if`, `else` for others.
    let conditions = c.conditions.iter().map(|condition| {
        let when = constraint_checks(ty, &condition.when, models, &quote!(__if_errors), patterns);
        let branch = |rules: &Option<Constraints>| {
            rules
                .as_ref()
                .map(|r| constraint_checks(ty, r, models, errors, patterns))
                .unwrap_or_default()
        };
        let (then, otherwise) = (branch(&condition.then), branch(&condition.otherwise));
        if when.is_empty() {
            return then;
        }
        // Only the branches that check something.
        let branches = match (then.is_empty(), otherwise.is_empty()) {
            (true, true) => return quote!(),
            (false, true) => quote!(if __if.is_empty() { #then }),
            (true, false) => quote!(if !__if.is_empty() { #otherwise }),
            (false, false) => quote!(if __if.is_empty() { #then } else { #otherwise }),
        };
        quote! {
            {
                let mut __if: Vec<rt::ValidationError> = Vec::new();
                {
                    let __if_errors = &mut __if;
                    #when
                }
                #branches
            }
        }
    });
    // `patternProperties`: the values whose key matches.
    let pattern_values = c.pattern_values.iter().map(|(key, rules)| {
        let Ty::Map(value) = resolve(ty, models) else {
            return quote!();
        };
        let matches = string_checks(key, &quote!(__key_errors), patterns);
        let checks = constraint_checks(value, rules, models, errors, patterns);
        if checks.is_empty() {
            return quote!();
        }
        quote! {
            for (k, v) in v.iter() {
                let p = rt::Path::Field(&p, k);
                let mut __key: Vec<rt::ValidationError> = Vec::new();
                {
                    let __key_errors = &mut __key;
                    let v = k.as_str();
                    #matches
                }
                if __key.is_empty() {
                    #checks
                }
            }
        }
    });
    quote!(#checks #(#nots)* #(#containses)* #(#prefix)* #(#conditions)* #(#pattern_values)*)
}

/// `constraint_checks` without `not`.
fn value_checks(
    ty: &Ty,
    c: &Constraints,
    models: &Models,
    errors: &TokenStream,
    patterns: &TokenStream,
) -> TokenStream {
    // Floats are checked even without constraints (infinity), so only skip types that
    // contain none.
    if c.is_empty() && !contains_float(ty, models) {
        return quote!();
    }
    match resolve(ty, models) {
        Ty::String => string_checks(c, errors, patterns),
        // A `$ref` to a string enum or const can carry its own `pattern`/`format`/length:
        // check the value's text.
        Ty::Named(name)
            if matches!(
                models.get(name).map(|m| &m.kind),
                Some(ModelKind::StringEnum { .. } | ModelKind::Const { .. })
            ) =>
        {
            let checks = string_checks(c, errors, patterns);
            if checks.is_empty() {
                quote!()
            } else {
                quote! {
                    {
                        let text = v.to_string();
                        let v = text.as_str();
                        #checks
                    }
                }
            }
        }
        // An integer enum (`enum: [2, 3]`) can carry `minimum`/`multipleOf` beside it: check
        // its number.
        Ty::Named(name)
            if matches!(
                models.get(name).map(|m| &m.kind),
                Some(ModelKind::IntEnum { .. })
            ) =>
        {
            let checks = constraint_checks(&Ty::I64, c, models, errors, patterns);
            if checks.is_empty() {
                quote!()
            } else {
                quote! {
                    {
                        let n = *v as i64;
                        let v = &n;
                        #checks
                    }
                }
            }
        }
        Ty::Vec(inner) => {
            let count = (c.min_items.is_some() || c.max_items.is_some()).then(|| {
                let (min, max) = (opt_u64(c.min_items), opt_u64(c.max_items));
                quote!(rt::check_items(&p, v.len(), #min, #max, #errors);)
            });
            // Items whose Rust value drops part of their JSON are checked while parsing
            // instead (`unique_plan`).
            let unique = (c.unique_items && !lossy(inner, models))
                .then(|| unique_check(inner, models, errors));
            // Items are checked even without item constraints: float items still need their
            // finite check. An empty check list emits no loop.
            let items = c.items.as_deref().cloned().unwrap_or_default();
            let each = Some(constraint_checks(inner, &items, models, errors, patterns));
            let each = each.filter(|checks| !checks.is_empty()).map(|checks| {
                quote! {
                    for (i, v) in v.iter().enumerate() {
                        let p = rt::Path::Index(&p, i);
                        #checks
                    }
                }
            });
            quote!(#count #unique #each)
        }
        Ty::Map(inner) => {
            let count = (c.min_properties.is_some() || c.max_properties.is_some()).then(|| {
                let (min, max) = (opt_u64(c.min_properties), opt_u64(c.max_properties));
                quote!(rt::check_properties(&p, v.len(), #min, #max, #errors);)
            });
            // `propertyNames`: each key is checked as a string, at the key's path.
            let keys = c
                .keys
                .as_deref()
                .map(|keys| string_checks(keys, errors, patterns))
                .filter(|checks| !checks.is_empty())
                .map(|checks| {
                    quote! {
                        for k in v.keys() {
                            let p = rt::Path::Field(&p, k);
                            let v = k.as_str();
                            #checks
                        }
                    }
                });
            // Items are checked even without item constraints: float items still need their
            // finite check. An empty check list emits no loop.
            let items = c.items.as_deref().cloned().unwrap_or_default();
            let each = Some(constraint_checks(inner, &items, models, errors, patterns));
            let each = each.filter(|checks| !checks.is_empty()).map(|checks| {
                quote! {
                    for (k, v) in v.iter() {
                        let p = rt::Path::Field(&p, k);
                        #checks
                    }
                }
            });
            quote!(#count #keys #each)
        }
        // Null items pass; the others are checked as the inner type.
        Ty::Nullable(inner) => {
            let checks = constraint_checks(inner, c, models, errors, patterns);
            if checks.is_empty() {
                quote!()
            } else {
                quote!(if let Some(v) = v { #checks })
            }
        }
        Ty::I32 | Ty::I64 | Ty::U64 => {
            let value = if matches!(resolve(ty, models), Ty::I32) {
                quote!(i64::from(*v))
            } else {
                quote!(*v)
            };
            let bounds = (c.minimum.is_some() || c.maximum.is_some()).then(|| {
                let (min, emin) = int_bound(c.minimum, c.exact_minimum, c.exclusive_minimum, true);
                let (max, emax) = int_bound(c.maximum, c.exact_maximum, c.exclusive_maximum, false);
                quote!(rt::check_integer(&p, #value, #min, #max, #emin, #emax, #errors);)
            });
            // Both exactly: integral divisors in integer arithmetic, fractional ones
            // (`multipleOf: 0.5` on an integer) in decimal arithmetic.
            let multiples = c.multiple_of.iter().map(|d| match d.exact {
                Some(n) => {
                    let n = proc_macro2::Literal::i128_unsuffixed(n);
                    quote!(rt::check_multiple_of_integer(&p, #value, #n, #errors);)
                }
                None => {
                    let d = d.value;
                    quote!(rt::check_integer_multiple_of(&p, #value, #d, #errors);)
                }
            });
            quote!(#bounds #(#multiples)*)
        }
        // Every float, bounded or not: JSON like `1e39` decodes to infinity in an `f32`.
        Ty::F32 | Ty::F64 => {
            let (min, max) = (opt_f64(c.minimum), opt_f64(c.maximum));
            let (emin, emax) = (c.exclusive_minimum, c.exclusive_maximum);
            let value = if matches!(resolve(ty, models), Ty::F64) {
                quote!(*v)
            } else {
                quote!(f64::from(*v))
            };
            let f32 = matches!(resolve(ty, models), Ty::F32);
            let multiples = c.multiple_of.iter().map(|d| {
                let d = d.value;
                if f32 {
                    quote!(rt::check_multiple_of_f32(&p, *v, #d, #errors);)
                } else {
                    quote!(rt::check_multiple_of(&p, #value, #d, #errors);)
                }
            });
            quote! {
                rt::check_number(&p, #value, #min, #max, #emin, #emax, #errors);
                #(#multiples)*
            }
        }
        _ => quote!(),
    }
}

/// `uniqueItems` on an array bound to `v`. Items that are plain values in Rust too (strings,
/// integers, booleans, enums) are compared by hash directly; floats by value (`-0.0` equals
/// `0.0`); anything else through its JSON form, so `1` equals `1.0` and key order doesn't
/// matter. Linear in the array's size either way.
fn unique_check(item: &Ty, models: &Models, errors: &TokenStream) -> TokenStream {
    // Nullable items (`Option<T>`) compare like their inner type, with `None` as one more value.
    let (inner, nullable) = match resolve(item, models) {
        Ty::Nullable(inner) => (inner.as_ref(), true),
        _ => (item, false),
    };
    let hashable = match resolve(inner, models) {
        Ty::String | Ty::Bool | Ty::I32 | Ty::I64 | Ty::U64 | Ty::Format(_) => true,
        Ty::Named(name) => matches!(
            models.get(name).map(|m| &m.kind),
            Some(
                ModelKind::StringEnum { .. }
                    | ModelKind::IntEnum { .. }
                    | ModelKind::Const { .. }
                    | ModelKind::BoolConst { .. }
            )
        ),
        _ => false,
    };
    // Arrays of typed formats (at any depth) are `Hash + Eq` too, and compare as values like
    // typed items do.
    fn typed_vecs(ty: &Ty, models: &Models) -> bool {
        match resolve(ty, models) {
            Ty::Format(_) => true,
            Ty::Vec(inner) => typed_vecs(inner, models),
            _ => false,
        }
    }
    let hashable = hashable || typed_vecs(inner, models);
    // `widen` turns the float bound to `x` into an `f64`.
    let float = |widen: fn(TokenStream) -> TokenStream| {
        if nullable {
            let x = widen(quote!(f));
            if x.to_string() == "f" {
                quote!(x.map(rt::float_key))
            } else {
                quote!(x.map(|f| rt::float_key(#x)))
            }
        } else {
            let x = widen(quote!(*x));
            quote!(rt::float_key(#x))
        }
    };
    match resolve(inner, models) {
        _ if hashable => quote!(rt::check_unique(&p, v.iter(), #errors);),
        // Files by what they hold (not their names), in memory or on disk alike.
        Ty::Upload if nullable => {
            quote!(rt::check_unique(&p, v.iter().map(|x| x.as_ref().map(rt::Upload::unique_key)), #errors);)
        }
        Ty::Upload => quote!(rt::check_unique(&p, v.iter().map(rt::Upload::unique_key), #errors);),
        // Other values holding typed formats (maps of them) are compared as the JSON they are
        // written as.
        _ if wire_tokens(item, models).is_some() => {
            let wire = wire_tokens(item, models);
            quote!(rt::check_unique(&p, v.iter().map(|x| rt::canonical(&rt::Ser::<#wire>::new(x))), #errors);)
        }
        Ty::F32 => {
            let key = float(|x| quote!(f64::from(#x)));
            quote!(rt::check_unique(&p, v.iter().map(|x| #key), #errors);)
        }
        Ty::F64 => {
            let key = float(|x| x);
            quote!(rt::check_unique(&p, v.iter().map(|x| #key), #errors);)
        }
        _ => quote!(rt::check_unique(&p, v.iter().map(rt::canonical), #errors);),
    }
}

/// Whether a value of this type may have lost part of its JSON when parsed: structs ignore
/// unknown keys (and `readOnly` ones in an `...Input` view), unions hold one of those.
/// Comparing such values for `uniqueItems` would call `{"a": 1, "x": 1}` and
/// `{"a": 1, "x": 2}` equal, so they are compared as the JSON that was sent.
fn lossy(ty: &Ty, models: &Models) -> bool {
    match resolve(ty, models) {
        Ty::Named(name) => matches!(
            models.get(name).map(|m| &m.kind),
            Some(
                ModelKind::Struct { .. }
                    | ModelKind::Tagged { .. }
                    | ModelKind::Untagged { .. }
                    | ModelKind::Newtype(_)
            )
        ),
        Ty::Vec(inner) | Ty::Map(inner) | Ty::Nullable(inner) => lossy(inner, models),
        _ => false,
    }
}

/// Where a value of this type holds arrays with `uniqueItems` whose items are `lossy`, as an
/// `rt::UniquePlan` expression; `None` when there are none. Those arrays are checked on the
/// JSON as sent, before it is parsed into Rust types.
pub fn unique_plan(ty: &Ty, c: &Constraints, models: &Models) -> Option<TokenStream> {
    let items = c.items.as_deref().cloned().unwrap_or_default();
    match resolve(ty, models) {
        Ty::Vec(inner) => {
            let unique = c.unique_items && lossy(inner, models);
            let nested = unique_plan(inner, &items, models);
            if !unique && nested.is_none() {
                return None;
            }
            let nested = nested.unwrap_or_else(|| quote!(&rt::UniquePlan::Leaf));
            Some(quote!(&rt::UniquePlan::Array { unique: #unique, items: #nested }))
        }
        Ty::Map(inner) => {
            let nested = unique_plan(inner, &items, models)?;
            Some(quote!(&rt::UniquePlan::Map { values: #nested }))
        }
        // `null` passes the plan's checks.
        Ty::Nullable(inner) => unique_plan(inner, c, models),
        _ => None,
    }
}

/// `fn de_<field>`: parses a field that holds arrays checked by `unique_plan`, through
/// `rt::unique_raw`, in the field's shape (`Option`, `Presence`, ...).
fn raw_unique_fn(f: &Field, models: &Models) -> Option<TokenStream> {
    let plan = unique_plan(&f.ty, &f.constraints, models)?;
    let name = quote::format_ident!("de_{}", f.ident);
    let mut ty = ty_tokens(&f.ty, &quote!());
    if f.boxed {
        ty = quote!(Box<#ty>);
    }
    let (out, body) = match (f.required, f.nullable) {
        (true, false) => (ty.clone(), quote!(rt::unique_raw::<D, #ty>(d, #plan))),
        (true, true) => (
            quote!(Option<#ty>),
            quote!(rt::unique_raw::<D, Option<#ty>>(d, #plan)),
        ),
        // Only called when the key is there: `null` is an error.
        (false, false) => (
            quote!(Option<#ty>),
            quote!(rt::unique_raw::<D, #ty>(d, #plan).map(Some)),
        ),
        (false, true) => (
            quote!(rt::Presence<#ty>),
            quote!(rt::unique_raw::<D, rt::Presence<#ty>>(d, #plan)),
        ),
    };
    Some(quote! {
        fn #name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<#out, D::Error> {
            #body
        }
    })
}

/// `fn de_<field>` and `fn ser_<field>` for a field holding typed formats: they read and write
/// it through `rt::Wire`, in the field's shape (`Option`, `Presence`, ...).
fn wire_fns(f: &Field, models: &Models) -> Option<TokenStream> {
    if f.boxed {
        return None;
    }
    let wire = wire_tokens(&f.ty, models)?;
    let de = quote::format_ident!("de_{}", f.ident);
    let ser = quote::format_ident!("ser_{}", f.ident);
    let ty = ty_tokens(&f.ty, &quote!());
    let (out, read, write) = match (f.required, f.nullable) {
        (true, false) => (
            ty.clone(),
            quote!(<#wire as rt::Wire>::de(d)),
            quote!(<#wire as rt::Wire>::ser(v, s)),
        ),
        (true, true) => (
            quote!(Option<#ty>),
            quote!(<Option<#wire> as rt::Wire>::de(d)),
            quote!(<Option<#wire> as rt::Wire>::ser(v, s)),
        ),
        // Only called when the key is there: `null` is an error.
        (false, false) => (
            quote!(Option<#ty>),
            quote!(rt::non_null_wire::<D, #wire>(d)),
            quote!(<Option<#wire> as rt::Wire>::ser(v, s)),
        ),
        (false, true) => (
            quote!(rt::Presence<#ty>),
            quote!(<rt::Presence<#wire> as rt::Wire>::de(d)),
            quote!(<rt::Presence<#wire> as rt::Wire>::ser(v, s)),
        ),
    };
    Some(quote! {
        fn #de<'de, D: serde::Deserializer<'de>>(d: D) -> Result<#out, D::Error> {
            #read
        }

        fn #ser<S: serde::Serializer>(v: &#out, s: S) -> Result<S::Ok, S::Error> {
            #write
        }
    })
}

/// Whether a value of this type is, or directly holds (in arrays and maps), a float.
fn contains_float(ty: &Ty, models: &Models) -> bool {
    match resolve(ty, models) {
        Ty::F32 | Ty::F64 => true,
        Ty::Vec(inner) | Ty::Map(inner) | Ty::Nullable(inner) => contains_float(inner, models),
        _ => false,
    }
}

/// Whether values of this type can contain anything to validate.
fn may_need_validation(ty: &Ty, models: &Models) -> bool {
    match resolve(ty, models) {
        Ty::Named(name) => !matches!(
            models.get(name).map(|m| &m.kind),
            Some(
                ModelKind::StringEnum { .. } | ModelKind::Const { .. } | ModelKind::IntEnum { .. }
            )
        ),
        Ty::Vec(inner) | Ty::Map(inner) | Ty::Nullable(inner) => may_need_validation(inner, models),
        _ => false,
    }
}

fn field_checks(f: &Field, models: &Models) -> TokenStream {
    let checks = constraint_checks(
        &f.ty,
        &f.constraints,
        models,
        &quote!(errors),
        &quote!(patterns::),
    );
    let nested = may_need_validation(&f.ty, models)
        .then(|| quote!(rt::Validate::validate_at(v, &p, errors);));
    if checks.is_empty() && nested.is_none() {
        return quote!();
    }
    let name = ident(&f.ident);
    let wire = &f.wire;
    let body = quote! {
        let p = rt::Path::Field(path, #wire);
        #checks
        #nested
    };
    match (f.required, f.nullable) {
        (true, false) => quote!({ let v = &self.#name; #body }),
        (false, true) => quote!(if let rt::Presence::Value(v) = &self.#name { #body }),
        _ => quote!(if let Some(v) = &self.#name { #body }),
    }
}

/// For a field whose default survived `defaults::apply`: `fn default_<field>() -> T`,
/// private to the model's file, and the public accessor `<field>_or_default()`, which
/// returns the value sent or, when the key was left out, the default. The field itself keeps
/// its `Option`/`Presence` type, so "left out" stays distinguishable from "sent the default".
/// (Methods and fields live in different namespaces, and field names are unique, so the
/// accessor names can't collide.)
fn default_accessor(f: &Field, models: &Models) -> Option<(TokenStream, TokenStream)> {
    let value = f.default.as_ref()?;
    if f.required {
        return None;
    }
    let default = quote::format_ident!("default_{}", f.ident);
    let accessor = quote::format_ident!("{}_or_default", f.ident);
    let name = ident(&f.ident);
    let ty = ty_tokens(&f.ty, &quote!());
    let expr = default_expr(&f.ty, value, models);
    let doc = format!(" The spec's default for `{}`: `{value}`.", f.wire);
    let function = quote! {
        #[doc = #doc]
        fn #default() -> #ty {
            #expr
        }
    };
    // Copy types are copied; the rest (boxed ones included) cloned.
    let copy = !f.boxed
        && match resolve(&f.ty, models) {
            Ty::Bool | Ty::I32 | Ty::I64 | Ty::U64 | Ty::F32 | Ty::F64 => true,
            Ty::Format(format) => format.is_copy(),
            Ty::Named(n) => matches!(
                models.get(n).map(|m| &m.kind),
                Some(
                    ModelKind::StringEnum { .. }
                        | ModelKind::IntEnum { .. }
                        | ModelKind::Const { .. }
                        | ModelKind::BoolConst { .. }
                )
            ),
            _ => false,
        };
    let take = if copy {
        quote!(*v)
    } else {
        quote!(<#ty>::clone(v))
    };
    let method = if f.nullable {
        let doc = format!(
            " `{}` as sent; when it was left out, the spec's default `{value}`. `None` when it was sent as `null`.",
            f.wire
        );
        quote! {
            #[doc = #doc]
            pub fn #accessor(&self) -> Option<#ty> {
                match &self.#name {
                    rt::Presence::Absent => Some(#default()),
                    rt::Presence::Null => None,
                    rt::Presence::Value(v) => Some(#take),
                }
            }
        }
    } else {
        let doc = format!(
            " `{}` as sent, or the spec's default `{value}` when it was left out.",
            f.wire
        );
        quote! {
            #[doc = #doc]
            pub fn #accessor(&self) -> #ty {
                match &self.#name {
                    Some(v) => #take,
                    None => #default(),
                }
            }
        }
    };
    Some((function, method))
}

/// A default value as a Rust expression of type `ty`. Scalars and enum values are literals;
/// anything else is parsed from the spec's JSON (checked when generating, so it can't fail).
fn default_expr(ty: &Ty, value: &serde_json::Value, models: &Models) -> TokenStream {
    use proc_macro2::Literal;
    let resolved = resolve(ty, models);
    let parsed = || {
        let text = value.to_string();
        quote!(serde_json::from_str(#text).expect("crabspec checked this default when generating"))
    };
    match (resolved, value) {
        (Ty::String, serde_json::Value::String(s)) => quote!(String::from(#s)),
        (Ty::Format(format), serde_json::Value::String(s)) => {
            let ty = format_tokens(*format);
            quote!(rt::parse_format::<#ty>(#s).expect("crabspec checked this default when generating"))
        }
        // Arrays and maps of typed formats are read through `rt::Wire`.
        _ if wire_tokens(ty, models).is_some() => {
            let wire = wire_tokens(ty, models);
            let text = value.to_string();
            quote!(serde_json::from_str::<rt::De<#wire>>(#text).expect("crabspec checked this default when generating").0)
        }
        (Ty::Bool, serde_json::Value::Bool(b)) => quote!(#b),
        (Ty::I32, v) if v.as_i64().is_some() => {
            let lit = Literal::i32_suffixed(v.as_i64().unwrap_or_default() as i32);
            quote!(#lit)
        }
        (Ty::I64, v) if v.as_i64().is_some() => {
            let lit = Literal::i64_suffixed(v.as_i64().unwrap_or_default());
            quote!(#lit)
        }
        (Ty::U64, v) if v.as_u64().is_some() => {
            let lit = Literal::u64_suffixed(v.as_u64().unwrap_or_default());
            quote!(#lit)
        }
        (Ty::F32, v) if v.as_f64().is_some() => {
            let lit = Literal::f32_suffixed(v.as_f64().unwrap_or_default() as f32);
            quote!(#lit)
        }
        (Ty::F64, v) if v.as_f64().is_some() => {
            let lit = Literal::f64_suffixed(v.as_f64().unwrap_or_default());
            quote!(#lit)
        }
        (Ty::Named(name), v) => {
            let model = ident(name);
            match models.get(name).map(|m| &m.kind) {
                Some(ModelKind::StringEnum { variants }) => {
                    match variants
                        .iter()
                        .find(|(wire, _)| Some(wire.as_str()) == v.as_str())
                    {
                        Some((_, variant)) => {
                            let variant = ident(variant);
                            quote!(#model::#variant)
                        }
                        None => parsed(),
                    }
                }
                Some(ModelKind::IntEnum { variants }) => {
                    match variants.iter().find(|(n, _)| Some(*n) == v.as_i64()) {
                        Some((_, variant)) => {
                            let variant = ident(variant);
                            quote!(#model::#variant)
                        }
                        None => parsed(),
                    }
                }
                Some(ModelKind::Const { .. } | ModelKind::BoolConst { .. }) => quote!(#model),
                _ => parsed(),
            }
        }
        _ => parsed(),
    }
}

/// Length, pattern and format checks for a string bound to `v` at path `p`.
fn string_checks(c: &Constraints, errors: &TokenStream, patterns: &TokenStream) -> TokenStream {
    let length = (c.min_length.is_some() || c.max_length.is_some()).then(|| {
        let (min, max) = (opt_u64(c.min_length), opt_u64(c.max_length));
        quote!(rt::check_length(&p, v.chars().count(), #min, #max, #errors);)
    });
    let pattern = c.patterns.iter().map(|pattern| {
        let name = pattern_static(pattern);
        quote!(rt::check_pattern(&p, #patterns #name.is_match(v), #pattern, #errors);)
    });
    let format = c.formats.iter().map(|format| {
        let variant = quote::format_ident!("{}", format.rt_variant());
        quote!(rt::check_format(&p, v, rt::Format::#variant, #errors);)
    });
    quote!(#length #(#pattern)* #(#format)*)
}
