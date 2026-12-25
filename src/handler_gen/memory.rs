//! The built-in `memory` generator: CRUD on an in-memory table, for prototypes, tests and
//! examples that need no database.
//!
//! It handles one flat resource shape: a struct model whose fields are scalars, enums or
//! constants (plain, `Option` or `rt::Presence`), keyed by an integer or string field.
//! Anything else is an error naming the operation and the shape.

use indexmap::IndexMap;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};
use serde_json::{Map, Value};

use super::{AppDependency, Generator};
use crate::ir::{Api, BodyKind, Field, ModelKind, Models, Operation, ParamLocation, Status, Ty};
use crate::naming::{ident, snake};
use crate::shape::{
    FieldShape, constructor_name, constructor_takes_status, field_shape, method_ident,
    response_name,
};

pub(super) fn app_dependency(name: &str, module: &str) -> AppDependency {
    AppDependency {
        field: snake(name),
        ty: format!("{module}::MemoryStore"),
        trait_path: format!("{module}::HasMemoryStore"),
        method: "memory_store".into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Index,
    Show,
    Store,
    Update,
    Destroy,
}

/// A model stored in a table: its key field and the key's Rust type.
struct Table<'a> {
    model: &'a str,
    fields: &'a [Field],
    key: &'a Field,
}

fn kind(config: &Map<String, Value>) -> Result<Kind, String> {
    Ok(match config.get("kind").and_then(Value::as_str) {
        Some("index") => Kind::Index,
        Some("show") => Kind::Show,
        Some("store") => Kind::Store,
        Some("update") => Kind::Update,
        Some("destroy") => Kind::Destroy,
        Some(other) => {
            return Err(format!(
                "unknown `kind: {other}` (expected index, show, store, update or destroy)"
            ));
        }
        None => return Err("`kind` is required".into()),
    })
}

/// Whether the generator can store and copy a value of this type: scalars, string formats,
/// enums and constants (through aliases).
fn supported_ty(ty: &Ty, models: &Models) -> bool {
    match crate::emit_models::resolve(ty, models) {
        Ty::String | Ty::Bool | Ty::I32 | Ty::I64 | Ty::U64 | Ty::F32 | Ty::F64 | Ty::Format(_) => {
            true
        }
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
    }
}

fn is_constant(ty: &Ty, models: &Models) -> bool {
    match crate::emit_models::resolve(ty, models) {
        Ty::Named(name) => matches!(
            models.get(name).map(|m| &m.kind),
            Some(ModelKind::Const { .. } | ModelKind::BoolConst { .. })
        ),
        _ => false,
    }
}

fn describe(ty: &Ty) -> String {
    match ty {
        Ty::Vec(_) => "an array".into(),
        Ty::Map(_) => "a map".into(),
        Ty::Json => "arbitrary JSON".into(),
        Ty::Named(n) => format!("`{n}`"),
        other => format!("{other:?}"),
    }
}

/// The fields of a flat struct model, or why it isn't one.
fn flat_struct<'a>(name: &str, models: &'a Models) -> Result<&'a [Field], String> {
    let Some(model) = models.get(name) else {
        return Err(format!("the spec has no model `{name}`"));
    };
    let ModelKind::Struct {
        fields, additional, ..
    } = &model.kind
    else {
        return Err(format!(
            "model `{name}` is not an object with fixed properties (unsupported shape)"
        ));
    };
    if additional.is_some() {
        return Err(format!(
            "model `{name}` has additionalProperties (unsupported shape)"
        ));
    }
    for f in fields {
        if f.boxed || !supported_ty(&f.ty, models) {
            return Err(format!(
                "model `{name}` field `{}` is {} (unsupported shape: memory stores scalars, enums and constants only)",
                f.wire,
                describe(&f.ty)
            ));
        }
    }
    Ok(fields)
}

/// A struct literal for model `name` whose required string fields hold `message`; `None`
/// when other required fields make it impossible.
fn message_body(name: &str, models: &Models, message: &TokenStream) -> Option<(TokenStream, bool)> {
    let ModelKind::Struct {
        fields,
        additional: None,
        ..
    } = &models.get(name)?.kind
    else {
        return None;
    };
    let mut values = Vec::new();
    let mut uses_message = false;
    for f in fields {
        let field = ident(&f.ident);
        let value = match field_shape(f) {
            FieldShape::Option => quote!(None),
            FieldShape::Presence => quote!(rt::Presence::Absent),
            FieldShape::Plain if f.boxed => return None,
            FieldShape::Plain if f.ty == Ty::String => {
                uses_message = true;
                quote!(#message.clone())
            }
            FieldShape::Plain if is_constant(&f.ty, models) => quote!(Default::default()),
            FieldShape::Plain => return None,
        };
        values.push(quote!(#field: #value));
    }
    let model = ident(name);
    Some((quote!(models::#model { #(#values),* }), uses_message))
}

pub(super) fn generate(
    api: &Api,
    modules: &IndexMap<&str, String>,
    api_path: &syn::Path,
    generator: &Generator,
    ops: &[(&Operation, &Map<String, Value>)],
) -> Result<Vec<(String, String)>, Vec<String>> {
    let models = &api.models;
    let mut errors = Vec::new();
    // Each operation's kind and model, then each model's key, agreed by all its operations.
    let mut planned = Vec::new();
    let mut keys: IndexMap<&str, Vec<(&str, String)>> = IndexMap::new();
    for (op, config) in ops {
        let id = &op.operation_id;
        let fail = |e: String| format!("{id}: {e}");
        if let Some(key) = config
            .keys()
            .find(|k| !["kind", "model", "key"].contains(&k.as_str()))
        {
            errors.push(fail(format!(
                "unknown key `{key}` (memory reads kind, model and key)"
            )));
            continue;
        }
        let kind = match kind(config) {
            Ok(kind) => kind,
            Err(e) => {
                errors.push(fail(e));
                continue;
            }
        };
        let Some(model) = config.get("model").and_then(Value::as_str) else {
            errors.push(fail("`model` is required".into()));
            continue;
        };
        if let Err(e) = flat_struct(model, models) {
            errors.push(fail(e));
            continue;
        }
        let path_params: Vec<_> = op
            .params
            .iter()
            .filter(|p| p.location == ParamLocation::Path)
            .collect();
        let entry = keys.entry(model).or_default();
        if let Some(key) = config.get("key").and_then(Value::as_str) {
            entry.push((id, key.to_string()));
        }
        if matches!(kind, Kind::Show | Kind::Update | Kind::Destroy) {
            match path_params.as_slice() {
                [p] => entry.push((id, p.wire.clone())),
                _ => {
                    errors.push(fail(format!(
                        "{kind:?} needs exactly one path parameter (the key), found {} (unsupported shape)",
                        path_params.len()
                    )));
                    continue;
                }
            }
        }
        planned.push((*op, kind, model));
    }
    // The key field of each model.
    let mut tables: IndexMap<&str, Table> = IndexMap::new();
    for (model, candidates) in &keys {
        let Ok(fields) = flat_struct(model, models) else {
            continue;
        };
        let wire = candidates.first().map(|(_, k)| k.as_str()).unwrap_or("id");
        if let Some((op, other)) = candidates.iter().find(|(_, k)| k != wire) {
            errors.push(format!(
                "{op}: key `{other}` of `{model}` disagrees with `{wire}` used by {}",
                candidates[0].0
            ));
            continue;
        }
        let Some(key) = fields.iter().find(|f| f.wire == wire) else {
            errors.push(format!(
                "{}: model `{model}` has no key field `{wire}` (set `key:` to the field that identifies a `{model}`)",
                candidates.first().map(|(op, _)| *op).unwrap_or("?")
            ));
            continue;
        };
        if field_shape(key) != FieldShape::Plain
            || !matches!(key.ty, Ty::I32 | Ty::I64 | Ty::U64 | Ty::String)
        {
            errors.push(format!(
                "{}: key field `{model}.{wire}` must be a required integer or string (unsupported shape)",
                candidates.first().map(|(op, _)| *op).unwrap_or("?")
            ));
            continue;
        }
        tables.insert(model, Table { model, fields, key });
    }

    let mut functions: IndexMap<&str, Vec<TokenStream>> = IndexMap::new();
    for (op, kind, model) in planned {
        let Some(table) = tables.get(model) else {
            continue;
        };
        match function(op, kind, table, models) {
            Ok(tokens) => functions
                .entry(modules[op.group.as_str()].as_str())
                .or_default()
                .push(tokens),
            Err(e) => errors.push(format!("{}: {e}", op.operation_id)),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    let mut files = Vec::new();
    let mod_items = functions.keys().map(|m| {
        let m = format_ident!("{}", m);
        quote!(pub mod #m;)
    });
    let table_fields = tables.values().map(|t| {
        let field = ident(&snake(t.model));
        let model = ident(t.model);
        let key = crate::emit_models::ty_tokens(&t.key.ty, &quote!());
        let doc = format!(" `{}` rows by `{}`.", t.model, t.key.wire);
        quote!(#[doc = #doc] pub #field: Table<#key, models::#model>,)
    });
    let models_use = (!tables.is_empty()).then(|| quote!(use #api_path::models;));
    let module_doc = [
        " In-memory storage for the operations the handlers manifest assigns to this generator.",
        "",
        " Give `App` a `MemoryStore` field and implement `HasMemoryStore` for it. Rows live as",
        " long as the process; locks are never held across an `.await`.",
    ];
    let mod_rs = quote! {
        #(#![doc = #module_doc])*
        #![allow(dead_code)]

        use std::collections::BTreeMap;
        use std::sync::atomic::{AtomicI64, Ordering};
        use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

        #models_use

        #(#mod_items)*

        /// What the generated functions need from your service.
        pub trait HasMemoryStore {
            fn memory_store(&self) -> &MemoryStore;
        }

        /// One table per stored model.
        #[derive(Debug, Default)]
        pub struct MemoryStore {
            #(#table_fields)*
        }

        /// Rows by key, in key order. Integer keys are assigned by `next_id`.
        #[derive(Debug)]
        pub struct Table<K, T> {
            rows: RwLock<BTreeMap<K, T>>,
            last_id: AtomicI64,
        }

        impl<K, T> Default for Table<K, T> {
            fn default() -> Self {
                Table { rows: RwLock::new(BTreeMap::new()), last_id: AtomicI64::new(0) }
            }
        }

        impl<K: Ord, T: Clone> Table<K, T> {
            fn read(&self) -> RwLockReadGuard<'_, BTreeMap<K, T>> {
                self.rows.read().unwrap_or_else(PoisonError::into_inner)
            }

            fn write(&self) -> RwLockWriteGuard<'_, BTreeMap<K, T>> {
                self.rows.write().unwrap_or_else(PoisonError::into_inner)
            }

            /// Every row, in key order.
            pub fn list(&self) -> Vec<T> {
                self.read().values().cloned().collect()
            }

            pub fn get(&self, key: &K) -> Option<T> {
                self.read().get(key).cloned()
            }

            /// Inserts `row` unless `key` is taken; `false` if it was.
            pub fn insert(&self, key: K, row: T) -> bool {
                match self.write().entry(key) {
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        slot.insert(row);
                        true
                    }
                    std::collections::btree_map::Entry::Occupied(_) => false,
                }
            }

            /// Changes the row at `key` with `change`; `None` if there is none.
            pub fn update<R>(&self, key: &K, change: impl FnOnce(&mut T) -> R) -> Option<R> {
                self.write().get_mut(key).map(change)
            }

            pub fn remove(&self, key: &K) -> Option<T> {
                self.write().remove(key)
            }

            /// The next integer key: 1, 2, 3, ...
            pub fn next_id(&self) -> i64 {
                self.last_id.fetch_add(1, Ordering::Relaxed) + 1
            }
        }
    };
    let format = |path: &str, tokens: TokenStream| {
        crate::format_tokens(tokens)
            .map(|code| crate::space_items(&code))
            .map_err(|e| vec![format!("formatting {}/{path}: {e:#}", generator.out)])
    };
    files.push(("mod.rs".to_string(), format("mod.rs", mod_rs)?));
    for (module, fns) in &functions {
        let path = format!("{module}.rs");
        let tokens = quote! {
            use #api_path::{models, rt, server};

            use super::HasMemoryStore;

            #(#fns)*
        };
        files.push((path.clone(), format(&path, tokens)?));
    }
    Ok(files)
}

/// The success response: the first 2XX with a fixed status. Its constructor may take a body
/// but no required header.
fn success(op: &Operation) -> Result<&crate::ir::Response, String> {
    let r = op
        .responses
        .iter()
        .find(|r| matches!(r.status, Status::Code(200..=299)))
        .ok_or("no 2XX response with a fixed status (unsupported shape)")?;
    if r.headers.iter().any(|h| h.required) || constructor_takes_status(r) {
        return Err(format!(
            "the `{}` response has required headers (unsupported shape)",
            r.variant
        ));
    }
    Ok(r)
}

fn json_body(r: &crate::ir::Response) -> Option<&Ty> {
    match &r.body {
        Some(BodyKind::Json(ty)) => Some(ty),
        _ => None,
    }
}

fn function(
    op: &Operation,
    kind: Kind,
    table: &Table,
    models: &Models,
) -> Result<TokenStream, String> {
    let model_name = table.model;
    let field = ident(&snake(model_name));
    let method = method_ident(op);
    let request = crate::emit_server::server_request_name(op);
    let response = response_name(op);
    let group = ident(&op.group);
    let ok = success(op)?;
    let ok_method = ident(&constructor_name(ok));
    let is_model = |ty: Option<&Ty>| matches!(ty, Some(Ty::Named(n)) if n == model_name);
    let key_param = op.params.iter().find(|p| p.location == ParamLocation::Path);
    if let Some(p) = key_param
        && p.ty != table.key.ty
    {
        return Err(format!(
            "path parameter `{}` is {:?} but `{model_name}.{}` is {:?}",
            p.wire, p.ty, table.key.wire, table.key.ty
        ));
    }
    let key_ident = key_param.map(|p| ident(&p.ident));
    let not_found = || not_found(op, model_name, &response, models);
    let body = match kind {
        Kind::Index => {
            if key_param.is_some() {
                return Err("index takes no path parameters (unsupported shape)".into());
            }
            let rows = quote!(app.memory_store().#field.list());
            let value = match json_body(ok) {
                Some(Ty::Vec(item)) if is_model(Some(item)) => rows,
                Some(Ty::Named(page)) => page_body(page, model_name, models, rows)?,
                _ => {
                    return Err(format!(
                        "index must answer `{model_name}[]` or an object with one `{model_name}[]` property (unsupported shape)"
                    ));
                }
            };
            quote! {
                let _ = (ctx, request);
                Ok(server::#response::#ok_method(#value))
            }
        }
        Kind::Show => {
            if !is_model(json_body(ok)) {
                return Err(format!(
                    "show must answer `{model_name}` (unsupported shape)"
                ));
            }
            let not_found = not_found();
            quote! {
                let _ = ctx;
                let key = request.#key_ident;
                match app.memory_store().#field.get(&key) {
                    Some(row) => Ok(server::#response::#ok_method(row)),
                    None => #not_found,
                }
            }
        }
        Kind::Destroy => {
            if ok.body.is_some() {
                return Err(format!(
                    "destroy must answer without a body, but `{}` has one (unsupported shape)",
                    ok.variant
                ));
            }
            let not_found = not_found();
            quote! {
                let _ = ctx;
                let key = request.#key_ident;
                if app.memory_store().#field.remove(&key).is_some() {
                    Ok(server::#response::#ok_method())
                } else {
                    #not_found
                }
            }
        }
        Kind::Store | Kind::Update => {
            if !is_model(json_body(ok)) {
                return Err(format!(
                    "{} must answer `{model_name}` (unsupported shape)",
                    if kind == Kind::Store {
                        "store"
                    } else {
                        "update"
                    }
                ));
            }
            let body_fields = request_body(op, models)?;
            if kind == Kind::Store {
                if key_param.is_some() {
                    return Err("store takes no path parameters (unsupported shape)".into());
                }
                store(table, body_fields, models, &response, &ok_method)?
            } else {
                let updates = update(table, body_fields)?;
                let not_found = not_found();
                quote! {
                    let _ = ctx;
                    let key = request.#key_ident;
                    let body = request.body;
                    let updated = app.memory_store().#field.update(&key, move |row| {
                        #(#updates)*
                        row.clone()
                    });
                    match updated {
                        Some(row) => Ok(server::#response::#ok_method(row)),
                        None => #not_found,
                    }
                }
            }
        }
    };
    let doc = format!(
        " `{} {}`: {} of `{model_name}`, in memory.",
        op.http_method.to_uppercase(),
        op.path,
        format!("{kind:?}").to_lowercase()
    );
    Ok(quote! {
        #[doc = #doc]
        pub async fn #method<S, A>(
            app: &S,
            ctx: rt::Ctx<A>,
            request: server::#request,
        ) -> Result<server::#response, <S as server::#group>::Error>
        where
            S: server::#group + HasMemoryStore,
            <S as server::#group>::Error: From<rt::Error>,
        {
            #body
        }
    })
}

/// An index response object: one property holds the rows, the others are optional and left out.
fn page_body(
    page: &str,
    model: &str,
    models: &Models,
    rows: TokenStream,
) -> Result<TokenStream, String> {
    let unsupported = || {
        format!(
            "index answers `{page}`, which must have exactly one `{model}[]` property and only optional others (unsupported shape)"
        )
    };
    let Some(ModelKind::Struct {
        fields,
        additional: None,
        ..
    }) = models.get(page).map(|m| &m.kind)
    else {
        return Err(unsupported());
    };
    let holds_rows =
        |f: &Field| !f.boxed && matches!(&f.ty, Ty::Vec(item) if **item == Ty::Named(model.into()));
    if fields.iter().filter(|f| holds_rows(f)).count() != 1 {
        return Err(unsupported());
    }
    let mut values = Vec::new();
    for f in fields {
        let name = ident(&f.ident);
        let value = match (holds_rows(f), field_shape(f)) {
            (true, FieldShape::Plain) => rows.clone(),
            (true, FieldShape::Option) => quote!(Some(#rows)),
            (true, FieldShape::Presence) => quote!(rt::Presence::Value(#rows)),
            (false, FieldShape::Option) => quote!(None),
            (false, FieldShape::Presence) => quote!(rt::Presence::Absent),
            (false, FieldShape::Plain) if is_constant(&f.ty, models) => {
                quote!(Default::default())
            }
            (false, FieldShape::Plain) => return Err(unsupported()),
        };
        values.push(quote!(#name: #value));
    }
    let page = ident(page);
    Ok(quote!(models::#page { #(#values),* }))
}

/// What a missing row answers: the operation's `404` response when its body can be built
/// (no body, a string, or an object whose required properties are strings, which get the
/// message), otherwise `rt::Error` with `404 Not Found`. `key` is in scope.
fn not_found(
    op: &Operation,
    model: &str,
    response: &proc_macro2::Ident,
    models: &Models,
) -> TokenStream {
    let text = format!("{model} {{key}} not found");
    let message = quote!(format!(#text));
    let declared = op
        .responses
        .iter()
        .find(|r| r.status == Status::Code(404) && !r.headers.iter().any(|h| h.required));
    let built = declared.and_then(|r| {
        let method = ident(&constructor_name(r));
        match &r.body {
            None => Some(quote!(Ok(server::#response::#method()))),
            Some(BodyKind::Json(Ty::String)) => {
                Some(quote!(Ok(server::#response::#method(#message))))
            }
            Some(BodyKind::Json(Ty::Named(name))) => message_body(name, models, &quote!(message))
                .map(|(body, uses_message)| {
                    let message = uses_message.then(|| quote!(let message = #message;));
                    quote! {{
                        #message
                        Ok(server::#response::#method(#body))
                    }}
                }),
            _ => None,
        }
    });
    built.unwrap_or_else(
        || quote!(Err(rt::Error::new(axum::http::StatusCode::NOT_FOUND, #message).into())),
    )
}

/// The request body's model and fields: a required JSON object of a flat struct model.
fn request_body<'a>(op: &'a Operation, models: &'a Models) -> Result<&'a [Field], String> {
    match &op.body {
        Some(body) if body.streams() => {
            Err("the request body is streamed (`x-crabspec-upload: stream`)".into())
        }
        Some(body) if body.required => match &body.kind {
            BodyKind::Json(Ty::Named(name)) => flat_struct(name, models),
            _ => Err("the request body must be a JSON object model (unsupported shape)".into()),
        },
        _ => Err("needs a required JSON request body (unsupported shape)".into()),
    }
}

fn mismatch(body: &Field, target: &Field, model: &str) -> String {
    format!(
        "body field `{}` is {:?} but `{model}.{}` is {:?}",
        body.wire, body.ty, target.wire, target.ty
    )
}

fn store(
    table: &Table,
    body_fields: &[Field],
    models: &Models,
    response: &proc_macro2::Ident,
    ok_method: &proc_macro2::Ident,
) -> Result<TokenStream, String> {
    let model = table.model;
    let field = ident(&snake(model));
    let key = table.key;
    let string_key = key.ty == Ty::String;
    let mut pre = Vec::new();
    match &key.ty {
        Ty::I64 => pre.push(quote!(let key = table.next_id();)),
        // `next_id` counts up from 1, so it is never negative.
        Ty::U64 => pre.push(quote!(let key = table.next_id().unsigned_abs();)),
        Ty::I32 => pre.push(quote! {
            let key = i32::try_from(table.next_id()).map_err(|_| {
                rt::Error::new(axum::http::StatusCode::INSUFFICIENT_STORAGE, "no keys left")
            })?;
        }),
        _ => {
            let Some(source) = body_fields.iter().find(|f| f.wire == key.wire) else {
                return Err(format!(
                    "string key `{model}.{}` must be sent in the body, which has no `{}` (unsupported shape)",
                    key.wire, key.wire
                ));
            };
            if field_shape(source) != FieldShape::Plain || source.ty != key.ty {
                return Err(format!(
                    "body field `{}` must be a required string: it is the key",
                    source.wire
                ));
            }
            let name = ident(&source.ident);
            pre.push(quote!(let key = body.#name.clone();));
        }
    }
    for f in body_fields {
        if f.wire != key.wire && !table.fields.iter().any(|m| m.wire == f.wire) {
            return Err(format!(
                "body field `{}` has no counterpart in `{model}` (unsupported shape)",
                f.wire
            ));
        }
    }
    let mut values = Vec::new();
    for target in table.fields {
        let name = ident(&target.ident);
        let value = if target.wire == key.wire {
            if string_key {
                quote!(key.clone())
            } else {
                quote!(key)
            }
        } else if let Some(source) = body_fields.iter().find(|f| f.wire == target.wire) {
            if source.ty != target.ty {
                return Err(mismatch(source, target, model));
            }
            let source_name = ident(&source.ident);
            let mut shape = field_shape(source);
            let mut expr = quote!(body.#source_name);
            // A nullable one's accessor is `None` for an explicit `null`: still an `Option`.
            let defaulted = match shape {
                FieldShape::Option => !source.required,
                FieldShape::Presence => true,
                FieldShape::Plain => false,
            } && source.default.is_some();
            if defaulted {
                // The spec's default, through the accessor the model has for it.
                let local = format_ident!("{}_value", source.ident);
                let accessor = format_ident!("{}_or_default", source.ident);
                pre.push(quote!(let #local = body.#accessor();));
                expr = quote!(#local);
                shape = if source.nullable {
                    FieldShape::Option
                } else {
                    FieldShape::Plain
                };
            }
            match (shape, field_shape(target)) {
                (FieldShape::Plain, FieldShape::Plain)
                | (FieldShape::Option, FieldShape::Option)
                | (FieldShape::Presence, FieldShape::Presence) => expr,
                (FieldShape::Plain, FieldShape::Option) => quote!(Some(#expr)),
                (FieldShape::Plain, FieldShape::Presence) => quote!(rt::Presence::Value(#expr)),
                (FieldShape::Option, FieldShape::Presence) => {
                    let missing = if source.nullable {
                        quote!(rt::Presence::Null)
                    } else {
                        quote!(rt::Presence::Absent)
                    };
                    quote!(#expr.map_or(#missing, rt::Presence::Value))
                }
                (FieldShape::Presence, FieldShape::Option) => quote!(#expr.into_value()),
                (_, FieldShape::Plain) => {
                    return Err(format!(
                        "body field `{}` is optional but `{model}.{}` is required (unsupported shape)",
                        source.wire, target.wire
                    ));
                }
            }
        } else {
            match field_shape(target) {
                FieldShape::Option => quote!(None),
                FieldShape::Presence => quote!(rt::Presence::Absent),
                FieldShape::Plain if is_constant(&target.ty, models) => quote!(Default::default()),
                FieldShape::Plain => {
                    return Err(format!(
                        "`{model}.{}` is required but the request body has no `{}`",
                        target.wire, target.wire
                    ));
                }
            }
        };
        values.push(quote!(#name: #value));
    }
    let model_ident = ident(model);
    let key_arg = if string_key {
        quote!(key.clone())
    } else {
        quote!(key)
    };
    let conflict = format!("{model} {{key}} already exists");
    Ok(quote! {
        let _ = ctx;
        let body = request.body;
        let table = &app.memory_store().#field;
        #(#pre)*
        let row = models::#model_ident { #(#values),* };
        if !table.insert(#key_arg, row.clone()) {
            return Err(rt::Error::new(axum::http::StatusCode::CONFLICT, format!(#conflict)).into());
        }
        Ok(server::#response::#ok_method(row))
    })
}

/// Statements that apply the body to `row`: a missing optional property keeps the stored
/// value; `null` in an `rt::Presence` property clears it. The key comes from the path.
fn update(table: &Table, body_fields: &[Field]) -> Result<Vec<TokenStream>, String> {
    let model = table.model;
    let mut out = Vec::new();
    for source in body_fields {
        if source.wire == table.key.wire {
            continue;
        }
        let Some(target) = table.fields.iter().find(|m| m.wire == source.wire) else {
            return Err(format!(
                "body field `{}` has no counterpart in `{model}` (unsupported shape)",
                source.wire
            ));
        };
        if source.ty != target.ty {
            return Err(mismatch(source, target, model));
        }
        let from = ident(&source.ident);
        let to = ident(&target.ident);
        let statement = match (field_shape(source), source.required, field_shape(target)) {
            (FieldShape::Plain, _, FieldShape::Plain) => quote!(row.#to = body.#from;),
            (FieldShape::Plain, _, FieldShape::Option) => quote!(row.#to = Some(body.#from);),
            (FieldShape::Plain, _, FieldShape::Presence) => {
                quote!(row.#to = rt::Presence::Value(body.#from);)
            }
            // Required but nullable: always sent, `null` clears.
            (FieldShape::Option, true, FieldShape::Option) => quote!(row.#to = body.#from;),
            (FieldShape::Option, true, FieldShape::Presence) => {
                quote!(row.#to = body.#from.map_or(rt::Presence::Null, rt::Presence::Value);)
            }
            // Optional: only a sent value changes the row.
            (FieldShape::Option, false, FieldShape::Plain) => {
                quote!(if let Some(value) = body.#from { row.#to = value; })
            }
            (FieldShape::Option, false, FieldShape::Option) => {
                quote!(if let Some(value) = body.#from { row.#to = Some(value); })
            }
            (FieldShape::Option, false, FieldShape::Presence) => {
                quote!(if let Some(value) = body.#from { row.#to = rt::Presence::Value(value); })
            }
            (FieldShape::Presence, _, FieldShape::Option) => {
                quote!(body.#from.patch(&mut row.#to);)
            }
            (FieldShape::Presence, _, FieldShape::Presence) => {
                quote!(body.#from.merge(&mut row.#to);)
            }
            (_, _, FieldShape::Plain) => {
                return Err(format!(
                    "body field `{}` may be null but `{model}.{}` is required (unsupported shape)",
                    source.wire, target.wire
                ));
            }
        };
        out.push(statement);
    }
    if out.is_empty() {
        return Err("the update body has no property to apply (unsupported shape)".into());
    }
    Ok(out)
}
