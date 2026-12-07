//! Emits `models.rs`: one Rust type per model, with serde and validation impls.

use proc_macro2::TokenStream;
use quote::quote;

use crate::ir::*;
use crate::naming::ident;

/// Tokens for a type. `prefix` qualifies model names (`models::` from the server module).
pub fn ty_tokens(ty: &Ty, prefix: &TokenStream) -> TokenStream {
    match ty {
        Ty::String => quote!(String),
        Ty::Bool => quote!(bool),
        Ty::I32 => quote!(i32),
        Ty::I64 => quote!(i64),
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
    }
}

pub fn doc_attr(doc: &Option<String>) -> TokenStream {
    match doc {
        Some(text) if !text.trim().is_empty() => {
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
        Ty::String => true,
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
            ModelKind::Untagged { variants } => out.extend(variants.iter().map(|v| &v.constraints)),
            _ => {}
        }
    }
    for op in &api.operations {
        out.extend(op.params.iter().map(|p| &p.constraints));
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
        } => {
            let field_defs = fields.iter().map(|f| field_def(f, &none));
            let extra = additional.as_ref().map(|ty| {
                let ty = ty_tokens(ty, &none);
                quote! {
                    /// Properties not listed in the schema.
                    #[serde(flatten)]
                    pub additional_properties: std::collections::HashMap<String, #ty>,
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
                        #name::deserialize(rt::MapOnly(d))
                    }
                }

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
        ModelKind::Untagged { variants } => {
            let defs = variants.iter().map(|v| {
                let vi = ident(&v.ident);
                let ty = ty_tokens(&v.ty, &none);
                if v.boxed {
                    quote!(#vi(Box<#ty>),)
                } else {
                    quote!(#vi(#ty),)
                }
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
                    return quote!(Self::#vi(_) => {});
                }
                quote!(Self::#vi(v) => {
                    let p = *path;
                    #own
                    #nested
                })
            });
            // serde's `untagged` takes the first variant that parses. crabspec takes the first
            // that parses *and* passes validation, falling back to the first that parsed so the
            // validation errors are reported.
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
                            let required = fields.iter().filter(|f| f.required).map(|f| &f.wire);
                            quote!(value.as_object().is_some_and(|o| true #(&& o.contains_key(#required))*) &&)
                        }
                        _ => quote!(),
                    },
                    _ => quote!(),
                };
                quote! {
                    if scope.attempt() && #guard let Ok(v) = <#ty as Deserialize>::deserialize(&value) {
                        let candidate = #wrap;
                        if !scope.explore() || rt::Validate::validate(&candidate).is_ok() {
                            return Ok(candidate);
                        }
                        parsed.get_or_insert(candidate);
                    }
                }
            });
            let no_match = format!("data did not match any variant of `{}`", m.name);
            quote! {
                #doc
                #[derive(Debug, Clone, PartialEq, Serialize)]
                #[serde(untagged)]
                pub enum #name {
                    #(#defs)*
                }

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
                        #(#attempts)*
                        if scope.aborted() {
                            return Err(serde::de::Error::custom("value is too deeply nested or too complex to match"));
                        }
                        parsed.ok_or_else(|| serde::de::Error::custom(#no_match))
                    }
                }

                impl rt::Validate for #name {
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

fn field_def(f: &Field, prefix: &TokenStream) -> TokenStream {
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
    let (ty, attrs) = match (f.required, f.nullable) {
        (true, false) => (ty, quote!()),
        (true, true) => (
            quote!(Option<#ty>),
            quote!(#[serde(deserialize_with = "rt::required_nullable")]),
        ),
        (false, false) => (
            quote!(Option<#ty>),
            quote!(#[serde(default, deserialize_with = "rt::non_null", skip_serializing_if = "Option::is_none")]),
        ),
        (false, true) => (
            quote!(Option<Option<#ty>>),
            quote!(#[serde(default, deserialize_with = "rt::double_option", skip_serializing_if = "Option::is_none")]),
        ),
    };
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
        Ty::Vec(inner) => {
            let count = (c.min_items.is_some() || c.max_items.is_some()).then(|| {
                let (min, max) = (opt_u64(c.min_items), opt_u64(c.max_items));
                quote!(rt::check_items(&p, v.len(), #min, #max, #errors);)
            });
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
            quote!(#count #each)
        }
        Ty::Map(inner) => {
            // Items are checked even without item constraints: float items still need their
            // finite check. An empty check list emits no loop.
            let items = c.items.as_deref().cloned().unwrap_or_default();
            let each = Some(constraint_checks(inner, &items, models, errors, patterns));
            match each.filter(|checks| !checks.is_empty()) {
                Some(checks) => quote! {
                    for (k, v) in v.iter() {
                        let p = rt::Path::Field(&p, k);
                        #checks
                    }
                },
                None => quote!(),
            }
        }
        Ty::I32 | Ty::I64 if c.minimum.is_some() || c.maximum.is_some() => {
            let (min, emin) = int_bound(c.minimum, c.exact_minimum, c.exclusive_minimum, true);
            let (max, emax) = int_bound(c.maximum, c.exact_maximum, c.exclusive_maximum, false);
            let value = if matches!(resolve(ty, models), Ty::I64) {
                quote!(*v)
            } else {
                quote!(i64::from(*v))
            };
            quote!(rt::check_integer(&p, #value, #min, #max, #emin, #emax, #errors);)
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
            quote!(rt::check_number(&p, #value, #min, #max, #emin, #emax, #errors);)
        }
        _ => quote!(),
    }
}

/// Whether a value of this type is, or directly holds (in arrays and maps), a float.
fn contains_float(ty: &Ty, models: &Models) -> bool {
    match resolve(ty, models) {
        Ty::F32 | Ty::F64 => true,
        Ty::Vec(inner) | Ty::Map(inner) => contains_float(inner, models),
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
        Ty::Vec(inner) | Ty::Map(inner) => may_need_validation(inner, models),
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
        (false, true) => quote!(if let Some(Some(v)) = &self.#name { #body }),
        _ => quote!(if let Some(v) = &self.#name { #body }),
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
        let format = match format {
            StringFormat::DateTime => quote!(rt::Format::DateTime),
            StringFormat::Date => quote!(rt::Format::Date),
            StringFormat::Time => quote!(rt::Format::Time),
            StringFormat::Uuid => quote!(rt::Format::Uuid),
        };
        quote!(rt::check_format(&p, v, #format, #errors);)
    });
    quote!(#length #(#pattern)* #(#format)*)
}
