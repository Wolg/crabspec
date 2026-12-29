//! Emits `server/`: request/response types, one trait per tag, handlers and the router.

use heck::ToShoutySnakeCase;
use indexmap::IndexMap;
use proc_macro2::{Literal, TokenStream};
use quote::{format_ident, quote};

use crate::emit_models::{
    constraint_checks, doc_attr, format_tokens, is_stringish, resolve, ty_tokens, wire_tokens,
};
use crate::ir::*;
use crate::naming::{ident, snake, variant_name};
use crate::shape::{
    body_ty, constructor_name, constructor_takes_status, method_ident, models_prefix, param_ty,
};
pub(crate) use crate::shape::{request_name, response_name};

/// Names that tag modules must not take: they are already used in `server/mod.rs`.
const RESERVED_MODULES: &[&str] = &[
    "rt",
    "models",
    "server",
    "patterns",
    "serde",
    "serde_json",
    "regex",
    "axum",
    "http",
    "bytes",
    "reqwest",
    "std",
    "core",
    "alloc",
];

/// The module (and file) each tag's operations go in, keyed by trait name.
pub fn tag_modules(api: &Api) -> IndexMap<&str, String> {
    let mut taken = std::collections::HashSet::new();
    let mut modules = IndexMap::new();
    for op in &api.operations {
        if !modules.contains_key(op.group.as_str()) {
            let base = op
                .group
                .strip_suffix("Api")
                .filter(|b| !b.is_empty())
                .unwrap_or(&op.group);
            modules.insert(
                op.group.as_str(),
                crate::naming::module_name(base, RESERVED_MODULES, &mut taken),
            );
        }
    }
    modules
}

/// `server/mod.rs` (security items and the router), then one `server/<tag>.rs` per tag
/// holding that tag's request and response types, its trait and its handlers.
pub fn server_files(api: &Api) -> Vec<(String, TokenStream)> {
    let mut groups: IndexMap<&str, Vec<&Operation>> = IndexMap::new();
    for op in &api.operations {
        groups.entry(op.group.as_str()).or_default().push(op);
    }
    let modules = tag_modules(api);
    let router = router(api, &groups, &modules);
    let operations = operation_items(api);
    let security = security_items(api);
    let authenticate = authenticate_items(api, &modules);
    let module_items = groups.keys().map(|group| {
        let module = format_ident!("{}", modules[group]);
        quote! {
            mod #module;
            pub use #module::*;
        }
    });
    let mut files = vec![(
        "mod.rs".to_string(),
        quote! {
            //! The HTTP layer: [`router`], plus one module per tag with its `*Api` trait,
            //! request and response types, and handlers.
            #![allow(unused_imports)]

            use std::future::Future;
            use std::sync::Arc;

            use axum::Router;
            use axum::body::{Body, Bytes};
            use axum::extract::{FromRequestParts, Query, State};
            use axum::http::{HeaderMap, StatusCode};
            use axum::response::{IntoResponse, Response};

            use super::{models, rt};

            #(#module_items)*
            #operations
            #security
            #authenticate
            #router
        },
    )];
    for (group, ops) in &groups {
        let types = ops.iter().map(|op| {
            let types = op_types(op, &quote!(Body));
            let stream = stream_request(op);
            let into_response = into_response(op, &api.models);
            quote!(#types #stream #into_response)
        });
        let group_trait = group_trait(group, ops);
        let handlers = ops
            .iter()
            .map(|op| handler(op, &api.models, &api.security_schemes));
        let doc = format!(
            " `{group}`: request and response types, the trait to implement, and its handlers."
        );
        files.push((
            format!("{}.rs", modules[group]),
            quote! {
                #![doc = #doc]
                #![allow(unused_imports)]

                use super::*;

                #(#types)*
                #group_trait
                #(#handlers)*
            },
        ));
    }
    files
}

/// The request type the server's handler takes: the shared request, or for an operation
/// marked `x-crabspec-upload: stream` (or `disk`, for a raw body), `<Op>Parts` with the body
/// as a stream (or a file).
pub(crate) fn server_request_name(op: &Operation) -> proc_macro2::Ident {
    if op.body.as_ref().is_some_and(|b| b.own_request()) {
        format_ident!("{}Parts", op.type_prefix)
    } else {
        request_name(op)
    }
}

/// `<Op>Parts`: the parameters, and the body as `rt::MultipartStream` (a raw body as
/// `rt::RawStream`, or saved to disk as `rt::Upload`).
pub(crate) fn stream_request(op: &Operation) -> Option<TokenStream> {
    let b = op.body.as_ref().filter(|b| b.own_request())?;
    let name = server_request_name(op);
    let fields = op.params.iter().map(|p| {
        let field = ident(&p.ident);
        let ty = param_ty(p);
        let doc = doc_attr(&p.doc);
        quote!(#doc pub #field: #ty,)
    });
    let (how, body_doc, body_ty) = if b.raw_streams() {
        (
            "its body read as it arrives (`x-crabspec-upload: stream`)",
            " The body, read as it arrives.",
            quote!(rt::RawStream),
        )
    } else if b.raw_to_disk() {
        (
            "its body saved to a temporary file (`x-crabspec-upload: disk`)",
            " The body in a temporary file (deleted when dropped, unless persisted).",
            quote!(rt::Upload),
        )
    } else {
        (
            "its multipart body read as it arrives (`x-crabspec-upload: stream`)",
            " The parts, in the order the client sent them.",
            quote!(rt::MultipartStream),
        )
    };
    let doc = format!(
        " Input of `{} {}`, {how}.",
        op.http_method.to_uppercase(),
        op.path
    );
    Some(quote! {
        #[doc = #doc]
        pub struct #name {
            #(#fields)*
            #[doc = #body_doc]
            pub body: #body_ty,
        }
    })
}

/// The `ctx` argument's type: the caller is `principal` when authentication is required,
/// `Option<principal>` when anonymous access is allowed, and `()` without security.
pub(crate) fn ctx_ty(op: &Operation, principal: TokenStream) -> TokenStream {
    match &op.security {
        Some(security) if security.anonymous => quote!(rt::Ctx<Option<#principal>>),
        Some(_) => quote!(rt::Ctx<#principal>),
        None => quote!(rt::Ctx),
    }
}

/// The request struct and response enum of `op`, with the response's constructors: the
/// types the server and the client share. `raw_body` is the type of a raw response body.
pub(crate) fn op_types(op: &Operation, raw_body: &TokenStream) -> TokenStream {
    let request = request_name(op);
    let response = response_name(op);
    let fields = op.params.iter().map(|p| {
        let name = ident(&p.ident);
        let ty = param_ty(p);
        let doc = doc_attr(&p.doc);
        quote!(#doc pub #name: #ty,)
    });
    let body = op.body.as_ref().map(|b| {
        let ty = body_ty(b);
        let doc = match &b.kind {
            BodyKind::Raw(media) => format!(" Raw `{media}` request body."),
            BodyKind::Text(medias) => format!(" `{}` request body.", medias.join("`, `")),
            BodyKind::Json(_) => " Request body.".to_string(),
        };
        quote!(#[doc = #doc] pub body: #ty,)
    });
    let request_doc = format!(" Input of `{} {}`.", op.http_method.to_uppercase(), op.path);

    let variants = op.responses.iter().map(|r| response_variant(r, raw_body));
    let constructors = response_constructors(op, raw_body);
    let response_doc = format!(
        " Responses of `{} {}`.",
        op.http_method.to_uppercase(),
        op.path
    );
    quote! {
        #[doc = #request_doc]
        #[derive(Debug, Clone)]
        pub struct #request {
            #(#fields)*
            #body
        }

        #[doc = #response_doc]
        #[derive(Debug)]
        pub enum #response {
            #(#variants)*
        }

        #constructors
    }
}

/// `impl IntoResponse` for `op`'s response enum.
fn into_response(op: &Operation, models: &Models) -> TokenStream {
    let response = response_name(op);
    let arms = op.responses.iter().map(|r| response_arm(op, r, models));
    quote! {
        impl IntoResponse for #response {
            fn into_response(self) -> Response {
                match self {
                    #(#arms)*
                }
            }
        }
    }
}

/// `impl Response { fn ok(body) -> Self, ..., fn with_etag(self, value) -> Self }`: one
/// constructor per variant (status if it's a range or `default`, then the body, then
/// required headers), and a setter per optional header. Code built on these keeps compiling
/// when the spec adds an optional header, which changes the variant's shape.
fn response_constructors(op: &Operation, raw_body: &TokenStream) -> TokenStream {
    let response = response_name(op);
    let constructors = op.responses.iter().map(|r| {
        let variant = ident(&r.variant);
        let method = ident(&constructor_name(r));
        let fixed = !constructor_takes_status(r);
        let mut params = Vec::new();
        let mut fields = Vec::new();
        if !fixed {
            params.push(quote!(status: StatusCode));
            fields.push(quote!(status));
        }
        if let Some(body) = &r.body {
            let ty = response_body_ty(body, raw_body);
            params.push(quote!(body: #ty));
            fields.push(quote!(body));
        }
        for h in &r.headers {
            let name = ident(&h.ident);
            if h.required {
                let ty = header_ty(h);
                params.push(quote!(#name: #ty));
                fields.push(quote!(#name));
            } else {
                fields.push(quote!(#name: None));
            }
        }
        let value = if fixed && r.headers.is_empty() {
            match &r.body {
                Some(_) => quote!(Self::#variant(body)),
                None => quote!(Self::#variant),
            }
        } else {
            quote!(Self::#variant { #(#fields),* })
        };
        let doc = format!(" The `{}` response.", status_label(&r.status));
        quote! {
            #[doc = #doc]
            pub fn #method(#(#params),*) -> Self {
                #value
            }
        }
    });
    // Setters for optional headers. A header declared with one type gets one setter,
    // `with_<header>`, that sets it on every response declaring it. A header declared with
    // different types on different responses gets one setter per response instead,
    // `with_<header>_for_<response>`, so no setter's type depends on response order.
    // Method names are unique across the impl (`X-Foo` and `X_Foo` can't both be `with_x_foo`).
    struct Target {
        variant: proc_macro2::Ident,
        variant_name: String,
        field: proc_macro2::Ident,
        ty: TokenStream,
    }
    let mut by_wire: IndexMap<String, Vec<Target>> = IndexMap::new();
    for r in &op.responses {
        for h in r.headers.iter().filter(|h| !h.required) {
            by_wire
                .entry(h.wire.to_ascii_lowercase())
                .or_default()
                .push(Target {
                    variant: ident(&r.variant),
                    variant_name: r.variant.clone(),
                    field: ident(&h.ident),
                    ty: ty_tokens(&h.ty, &models_prefix()),
                });
        }
    }
    let mut taken: std::collections::HashSet<String> =
        op.responses.iter().map(constructor_name).collect();
    let all = op.responses.len();
    let mut setters = Vec::new();
    for (wire, targets) in &by_wire {
        let same_type = targets
            .iter()
            .all(|t| t.ty.to_string() == targets[0].ty.to_string());
        let groups: Vec<(String, Vec<&Target>)> = if same_type {
            vec![(format!("with_{}", snake(wire)), targets.iter().collect())]
        } else {
            targets
                .iter()
                .map(|t| {
                    (
                        format!("with_{}_for_{}", snake(wire), snake(&t.variant_name)),
                        vec![t],
                    )
                })
                .collect()
        };
        for (name, group) in groups {
            let method = format_ident!("{}", crate::naming::unique(&name, &mut taken));
            let ty = &group[0].ty;
            let patterns = group.iter().map(|t| {
                let (variant, field) = (&t.variant, &t.field);
                quote!(Self::#variant { #field: slot, .. })
            });
            // When every response has the header the pattern always matches: a plain `let`
            // (an or-pattern in a `let` needs parentheses; a single pattern mustn't have them).
            let set = if group.len() == all {
                let pattern = if group.len() > 1 {
                    quote!((#(#patterns)|*))
                } else {
                    quote!(#(#patterns)*)
                };
                quote! {
                    let #pattern = &mut self;
                    *slot = Some(value);
                }
            } else {
                quote! {
                    if let #(#patterns)|* = &mut self {
                        *slot = Some(value);
                    }
                }
            };
            let doc = if same_type {
                format!(
                    " Sets the optional `{wire}` header on the responses that declare it; on others it does nothing."
                )
            } else {
                format!(
                    " Sets the optional `{wire}` header on the `{}` response; on others it does nothing.",
                    group[0].variant_name
                )
            };
            setters.push(quote! {
                #[doc = #doc]
                pub fn #method(mut self, value: #ty) -> Self {
                    #set
                    self
                }
            });
        }
    }
    quote! {
        impl #response {
            #(#constructors)*
            #(#setters)*
        }
    }
}

fn status_label(status: &Status) -> String {
    match status {
        Status::Code(code) => code.to_string(),
        Status::Range(class) => format!("{class}XX"),
        Status::Default => "default".to_string(),
    }
}

fn response_body_ty(body: &BodyKind, raw_body: &TokenStream) -> TokenStream {
    match body {
        BodyKind::Json(ty) => ty_tokens(ty, &models_prefix()),
        BodyKind::Raw(_) => raw_body.clone(),
        BodyKind::Text(_) => quote!(String),
    }
}

fn header_ty(h: &ResponseHeader) -> TokenStream {
    let ty = ty_tokens(&h.ty, &models_prefix());
    if h.required { ty } else { quote!(Option<#ty>) }
}

fn response_variant(r: &Response, raw_body: &TokenStream) -> TokenStream {
    let name = ident(&r.variant);
    let mut doc = r.doc.clone().unwrap_or_default();
    match r.status {
        Status::Code(code) => doc = format!("`{code}` {doc}"),
        Status::Range(class) => {
            doc = format!(
                "`{class}XX` {doc} (the status must be in this range and not one another response declares, or an empty 500 is sent)"
            )
        }
        Status::Default => {
            doc = format!(
                "Any other status. {doc} (a status another response declares sends an empty 500)"
            )
        }
    }
    if matches!(&r.body, Some(BodyKind::Raw(media)) if crate::is_event_stream(media)) {
        doc.push_str(" Server-sent events: build the body with `rt::sse`.");
        if let Some(data) = &r.event_data {
            let data = crate::emit_models::ty_tokens(data, &quote!(models::))
                .to_string()
                .replace(' ', "");
            doc.push_str(&format!(
                " Each event's data is a `{data}`: send `rt::SseEvent::json(&value)?`."
            ));
        }
    }
    let doc = doc_attr(&Some(doc));
    let fixed = matches!(r.status, Status::Code(_));
    if fixed && r.headers.is_empty() {
        return match &r.body {
            Some(body) => {
                let ty = response_body_ty(body, raw_body);
                quote!(#doc #name(#ty),)
            }
            None => quote!(#doc #name,),
        };
    }
    let status = (!fixed).then(|| quote!(status: StatusCode,));
    let body = r.body.as_ref().map(|b| {
        let ty = response_body_ty(b, raw_body);
        quote!(body: #ty,)
    });
    let headers = r.headers.iter().map(|h| {
        let name = ident(&h.ident);
        let ty = header_ty(h);
        let doc = if h.wire == "content-type" {
            " The body's media type (`image/png`), sent as `Content-Type`: the spec leaves it to the handler.".to_string()
        } else {
            format!(" `{}` response header.", h.wire)
        };
        quote!(#[doc = #doc] #name: #ty,)
    });
    quote!(#doc #name { #status #body #(#headers)* },)
}

fn status_expr(r: &Response) -> TokenStream {
    match r.status {
        Status::Code(code) if !r.variant.starts_with("Status") => {
            let constant = format_ident!("{}", r.variant.to_shouty_snake_case());
            let _ = code;
            quote!(StatusCode::#constant)
        }
        Status::Code(code) => {
            quote!(StatusCode::from_u16(#code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        }
        // Checked by `status_guard`, which rebinds `status`.
        Status::Range(_) | Status::Default => quote!(status),
    }
}

/// For a range or `default` response: `let Some(status) = ... else { return 500 };`, so the
/// status sent is one a client reads back as this response. Exact codes win over ranges, and
/// ranges over `default`, the order clients match in.
fn status_guard(op: &Operation, r: &Response) -> TokenStream {
    let class = match r.status {
        Status::Code(_) => return quote!(),
        Status::Range(class) => class,
        Status::Default => 0,
    };
    let exact = op.responses.iter().filter_map(|other| match other.status {
        Status::Code(code) => Some(proc_macro2::Literal::u16_unsuffixed(code)),
        _ => None,
    });
    let ranges = op.responses.iter().filter_map(|other| match other.status {
        Status::Range(c) if r.status == Status::Default => {
            Some(proc_macro2::Literal::u16_unsuffixed(c))
        }
        _ => None,
    });
    let class = proc_macro2::Literal::u16_unsuffixed(class);
    quote! {
        let Some(status) = rt::declared_status(status, #class, &[#(#exact),*], &[#(#ranges),*]) else {
            return rt::empty(StatusCode::INTERNAL_SERVER_ERROR);
        };
    }
}

pub(crate) fn is_display(ty: &Ty, models: &Models) -> bool {
    match resolve(ty, models) {
        Ty::String | Ty::Bool | Ty::I32 | Ty::I64 | Ty::U64 | Ty::F32 | Ty::F64 => true,
        Ty::Named(name) => matches!(
            models.get(name).map(|m| &m.kind),
            Some(
                ModelKind::StringEnum { .. } | ModelKind::Const { .. } | ModelKind::IntEnum { .. }
            )
        ),
        _ => false,
    }
}

/// A closure checking a response body's root constraints, for `rt::json_checked`.
fn response_check(ty: &Ty, c: &Constraints, models: &Models) -> TokenStream {
    match root_checks(ty, c, models) {
        Some((checks, _)) if !checks.is_empty() => {
            let ty = ty_tokens(ty, &models_prefix());
            quote!(|v: &#ty, __errors: &mut Vec<rt::ValidationError>| {
                let p = rt::Path::Root("response");
                #checks
            })
        }
        _ => quote!(|_, _| {}),
    }
}

fn response_arm(op: &Operation, r: &Response, models: &Models) -> TokenStream {
    let name = ident(&r.variant);
    let status = status_expr(r);
    let guard = status_guard(op, r);
    let build = match &r.body {
        Some(BodyKind::Json(ty)) => match wire_tokens(ty, models) {
            // Typed formats (`--format-types`) are written through `rt::Wire`; their root
            // constraints (`minItems`, ...) are checked when the router validates responses.
            // Typed formats (`--format-types`) are written through `rt::Ser`, in JSON or XML;
            // their root constraints (`minItems`, ...) are checked when the router validates
            // responses.
            Some(wire) => {
                let check = match root_checks(ty, &r.constraints, models) {
                    Some((checks, _)) if !checks.is_empty() => {
                        let check = response_check(ty, &r.constraints, models);
                        quote!(rt::check_response(&body, #check);)
                    }
                    _ => quote!(),
                };
                let json = quote!(rt::json(#status, &rt::Ser::<#wire>::new(&body)));
                let written = match &r.xml_media {
                    Some(media) => {
                        let (statics, root) = xml_shapes(ty, &r.xml, models);
                        let root_name = xml_root(ty, &r.xml, models);
                        let xml = quote!(rt::xml_plain(#status, &rt::Ser::<#wire>::new(&body), &#root, #root_name, #media));
                        if r.json {
                            quote!({ #statics if rt::wants_xml() { #xml } else { #json } })
                        } else {
                            quote!({ #statics #xml })
                        }
                    }
                    None => json,
                };
                quote!({ #check #written })
            }
            // Checked against the schema when the router validates responses.
            None => {
                let check = response_check(ty, &r.constraints, models);
                let plan = root_checks(ty, &r.constraints, models)
                    .and_then(|(_, plan)| plan)
                    .map_or_else(|| quote!(None), |plan| quote!(Some(#plan)));
                let json = quote!(rt::json_checked(#status, &body, #plan, #check));
                match &r.xml_media {
                    Some(media) => {
                        let (statics, root) = xml_shapes(ty, &r.xml, models);
                        let root_name = xml_root(ty, &r.xml, models);
                        let xml = quote!(rt::xml_checked(#status, &body, #plan, &#root, #root_name, #media, #check));
                        if r.json {
                            quote!({ #statics if rt::wants_xml() { #xml } else { #json } })
                        } else {
                            quote!({ #statics #xml })
                        }
                    }
                    None => json,
                }
            }
        },
        Some(BodyKind::Raw(media)) => quote!(rt::raw(#status, #media, body)),
        Some(BodyKind::Text(medias)) => {
            // `text/*` names no type to send: plain text.
            let media = medias
                .iter()
                .find(|m| {
                    !m.split(';')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .ends_with("/*")
                })
                .cloned()
                .unwrap_or_else(|| "text/plain; charset=utf-8".into());
            quote!(rt::raw(#status, #media, body.into()))
        }
        None => quote!(rt::empty(#status)),
    };
    let fixed = matches!(r.status, Status::Code(_));
    if fixed && r.headers.is_empty() {
        return match &r.body {
            Some(_) => quote!(Self::#name(body) => #build,),
            None => quote!(Self::#name => #build,),
        };
    }
    let status_bind = (!fixed).then(|| quote!(status,));
    let body_bind = r.body.as_ref().map(|_| quote!(body,));
    let header_binds = r.headers.iter().map(|h| ident(&h.ident));
    let sets = r.headers.iter().map(|h| {
        let var = ident(&h.ident);
        let wire = &h.wire;
        let value = if is_display(&h.ty, models) {
            quote!(v)
        } else if matches!(resolve(&h.ty, models), Ty::Format(_)) {
            quote!(&rt::Text(v))
        } else if matches!(resolve(&h.ty, models), Ty::Vec(item) if matches!(resolve(item, models), Ty::Format(_)))
        {
            quote!(
                &v.iter()
                    .map(|x| rt::Text(x).to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            )
        } else if matches!(resolve(&h.ty, models), Ty::Vec(item) if is_display(item, models)) {
            quote!(
                &v.iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            )
        } else if let Some(wire) = wire_tokens(&h.ty, models) {
            quote!(&serde_json::to_string(&rt::Ser::<#wire>::new(v)).unwrap_or_default())
        } else {
            quote!(&serde_json::to_string(v).unwrap_or_default())
        };
        if h.required {
            quote!({ let v = &#var; rt::set_header(&mut response, #wire, #value); })
        } else {
            quote!(if let Some(v) = &#var { rt::set_header(&mut response, #wire, #value); })
        }
    });
    if r.headers.is_empty() && fixed {
        return quote!(Self::#name { #status_bind #body_bind } => #build,);
    }
    if r.headers.is_empty() {
        return quote!(Self::#name { #status_bind #body_bind } => { #guard #build });
    }
    quote! {
        Self::#name { #status_bind #body_bind #(#header_binds,)* } => {
            #guard
            let mut response = #build;
            #(#sets)*
            response
        }
    }
}

fn group_trait(group: &str, ops: &[&Operation]) -> TokenStream {
    let name = ident(group);
    let secured = ops.iter().any(|op| op.security.is_some());
    let methods = ops.iter().map(|op| {
        let method = method_ident(op);
        let request = server_request_name(op);
        let ctx = ctx_ty(op, quote!(Self::Principal));
        let response = response_name(op);
        let mut doc = format!("`{} {}`", op.http_method.to_uppercase(), op.path);
        if let Some(d) = &op.doc {
            doc = format!("{doc}\n\n{d}");
        }
        let doc = doc_attr(&Some(doc));
        quote! {
            #doc
            fn #method(&self, ctx: #ctx, request: #request) -> impl Future<Output = Result<#response, Self::Error>> + Send;
        }
    });
    let doc = format!(
        " Operations of `{}`. Implement every method with a plain `async fn`; `crabspec\n scaffold` writes stubs that answer `501 Not Implemented` until you fill them in.",
        group.trim_end_matches("Api")
    );
    let supertraits = if secured {
        quote!(Security)
    } else {
        quote!(Send + Sync + 'static)
    };
    quote! {
        #[doc = #doc]
        pub trait #name: #supertraits {
            /// Returned for failures the spec does not describe (e.g. a database outage).
            /// [`rt::Error`] works out of the box and accepts any error via `?`.
            type Error: IntoResponse + Send;

            #(#methods)*
        }
    }
}

fn router(
    api: &Api,
    groups: &IndexMap<&str, Vec<&Operation>>,
    modules: &IndexMap<&str, String>,
) -> TokenStream {
    let bounds: Vec<_> = groups.keys().map(|g| ident(g)).collect();
    let mut by_path: IndexMap<&str, Vec<&Operation>> = IndexMap::new();
    for op in &api.operations {
        by_path.entry(op.route.as_str()).or_default().push(op);
    }
    let routes = by_path.iter().map(|(path, ops)| {
        let mut chain = TokenStream::new();
        for (i, op) in ops.iter().enumerate() {
            let method = format_ident!("{}", op.http_method);
            let module = format_ident!("{}", modules[op.group.as_str()]);
            let handler = format_ident!("handle_{}", snake(&op.type_prefix));
            let handler = quote!(#module::#handler);
            if i == 0 {
                chain = quote!(axum::routing::#method(#handler::<S, P>));
            } else {
                chain = quote!(#chain.#method(#handler::<S, P>));
            }
        }
        quote!(.route(#path, #chain))
    });
    let title = format!(" Routes for every operation in {}.", api.title);
    quote! {
        #[doc = #title]
        ///
        /// ```ignore
        /// let app = router(Arc::new(MyService::new()));
        /// let listener = tokio::net::TcpListener::bind("0.0.0.0:8080").await?;
        /// axum::serve(listener, app).await?;
        /// ```
        pub fn router<S>(service: Arc<S>) -> Router
        where
            // Always bounded, so a spec without operations still compiles.
            S: Send + Sync + 'static #(+ #bounds)*,
        {
            router_with_problems(service, rt::DefaultRenderer)
        }

        /// Like [`router`], with requests that don't match the spec (and failed
        /// authentication) answered by `problems` instead of crabspec's default JSON. See
        /// [`rt::ProblemRenderer`].
        pub fn router_with_problems<S, P>(service: Arc<S>, problems: P) -> Router
        where
            S: Send + Sync + 'static #(+ #bounds)*,
            P: rt::ProblemRenderer,
        {
            // OpenAPI paths are literal: a segment like `:health` or `*all` is just a name,
            // not axum 0.7 syntax, so axum's checks for that syntax are turned off.
            Router::new()
                .without_v07_checks()
                #(#routes)*
                .with_state(Arc::new(rt::RouterState { service, problems }))
        }
    }
}

fn default_expr(p: &Param, value: &serde_json::Value, models: &Models) -> TokenStream {
    match (resolve(&p.ty, models), value) {
        (Ty::I32, v) if v.as_i64().is_some() => {
            let lit = Literal::i32_suffixed(v.as_i64().unwrap() as i32);
            quote!(#lit)
        }
        (Ty::I64, v) if v.as_i64().is_some() => {
            let lit = Literal::i64_suffixed(v.as_i64().unwrap());
            quote!(#lit)
        }
        (Ty::U64, v) if v.as_u64().is_some() => {
            let lit = Literal::u64_suffixed(v.as_u64().unwrap());
            quote!(#lit)
        }
        (Ty::F32 | Ty::F64, v) if v.as_f64().is_some() => {
            let lit = Literal::f64_unsuffixed(v.as_f64().unwrap());
            quote!(#lit as _)
        }
        (Ty::Bool, serde_json::Value::Bool(b)) => quote!(#b),
        (Ty::String, serde_json::Value::String(s)) => quote!(String::from(#s)),
        (Ty::Format(format), serde_json::Value::String(s)) => {
            let ty = format_tokens(*format);
            quote!(rt::parse_format::<#ty>(#s).expect("default value from the spec"))
        }
        _ if wire_tokens(&p.ty, models).is_some() => {
            let wire = wire_tokens(&p.ty, models);
            let text = value.to_string();
            quote!(serde_json::from_str::<rt::De<#wire>>(#text).expect("default value from the spec").0)
        }
        _ => {
            let text = value.to_string();
            quote!(serde_json::from_str(#text).expect("default value from the spec"))
        }
    }
}

/// The checks for constraints on a JSON body's root, and the `rt::UniquePlan` for its
/// `uniqueItems` arrays of items that are checked on the JSON as sent; `None` when there are
/// neither.
fn root_checks(
    ty: &Ty,
    c: &Constraints,
    models: &Models,
) -> Option<(TokenStream, Option<TokenStream>)> {
    // Floats are checked by `Validate` already (finite): only the spec's constraints count.
    if c.is_empty() {
        return None;
    }
    let checks = constraint_checks(
        ty,
        c,
        models,
        &quote!(__errors),
        &quote!(models::patterns::),
    );
    let plan = crate::emit_models::unique_plan(ty, c, models);
    (!checks.is_empty() || plan.is_some()).then_some((checks, plan))
}

fn handler(op: &Operation, models: &Models, schemes: &[SecurityScheme]) -> TokenStream {
    // `handle_`, `build_` and `authenticate_` prefixes keep the three families of generated
    // functions apart: an operation named `buildFoo` can't collide with `foo`'s builder.
    let handler = format_ident!("handle_{}", snake(&op.type_prefix));
    let build = format_ident!("build_{}", snake(&op.type_prefix));
    let request = server_request_name(op);
    let group = ident(&op.group);
    let method = method_ident(op);

    let has = |loc: ParamLocation| op.params.iter().any(|p| p.location == loc);
    let (uses_path, uses_query) = (has(ParamLocation::Path), has(ParamLocation::Query));
    let json_body = matches!(
        op.body.as_ref().map(|b| &b.kind),
        Some(BodyKind::Json(_) | BodyKind::Text(_))
    );
    let uses_headers = has(ParamLocation::Header) || has(ParamLocation::Cookie) || json_body;
    let uses_body = op.body.is_some();

    let auth_uses_query = op.security.as_ref().is_some_and(|s| {
        s.alternatives
            .iter()
            .flat_map(|r| &r.schemes)
            .any(|(name, _)| {
                schemes.iter().any(|sc| {
                    &sc.name == name
                        && matches!(
                            &sc.kind,
                            SchemeKind::ApiKey {
                                location: KeyLocation::Query,
                                ..
                            }
                        )
                })
            })
    });

    let mut build_args = Vec::new();
    let mut build_params = Vec::new();
    // The handler takes the whole request: its parts end up in `ctx.parts` for the handler.
    let path_step = uses_path.then(|| {
        quote! {
            let path = match axum::extract::Path::<Vec<(String, String)>>::from_request_parts(&mut parts, &()).await {
                Ok(axum::extract::Path(path)) => path,
                Err(rejection) => return rt::reject(problems, rt::Problem::uri(rejection.status(), rejection.body_text())),
            };
        }
    });
    let query_step = (uses_query || auth_uses_query).then(|| {
        quote! {
            let query = match Query::<Vec<(String, String)>>::try_from_uri(&parts.uri) {
                Ok(Query(query)) => query,
                Err(rejection) => return rt::reject(problems, rt::Problem::uri(rejection.status(), rejection.body_text())),
            };
        }
    });
    if uses_path {
        build_args.push(quote!(&path));
        build_params.push(quote!(__path: &[(String, String)]));
    }
    if uses_query {
        build_args.push(quote!(&query));
        build_params.push(quote!(__query: &[(String, String)]));
    }
    if uses_headers {
        build_args.push(quote!(&parts.headers));
        build_params.push(quote!(__headers: &HeaderMap));
    }
    // The body is read after authentication, so an unauthenticated client can't make the
    // server read a large one.
    // `x-crabspec-upload: disk`: a multipart body is read as it arrives, its files saved to
    // temporary files.
    let disk = op.body.as_ref().filter(|b| b.saves_to_disk());
    let stream = op.body.as_ref().is_some_and(|b| b.streams());
    let raw_stream = op.body.as_ref().is_some_and(|b| b.raw_streams());
    let raw_disk = op.body.as_ref().is_some_and(|b| b.raw_to_disk());
    let read_body = uses_body.then(|| match disk.map(|b| &b.kind) {
        // A raw body: as it arrives, or into a temporary file.
        _ if raw_stream => quote! {
            let body = rt::RawStream::new(&parts, body);
        },
        _ if raw_disk => quote! {
            let body = match rt::read_raw_to_disk(&parts, body).await {
                Ok(body) => body,
                Err(problem) => return rt::reject(problems, problem),
            };
        },
        // `x-crabspec-upload: stream`: the handler reads the parts.
        _ if stream => quote! {
            let body = match rt::MultipartStream::new(&parts, body) {
                Ok(body) => body,
                Err(problem) => return rt::reject(problems, problem),
            };
        },
        Some(BodyKind::Json(ty)) => {
            let (statics, root) = form_shapes(ty, models);
            quote! {
                let body = {
                    #statics
                    match rt::read_body_spooled(&parts, body, &#root).await {
                        Ok(body) => body,
                        Err(problem) => return rt::reject(problems, problem),
                    }
                };
            }
        }
        _ => quote! {
            let body = match rt::read_body(&parts, body).await {
                Ok(body) => body,
                Err(problem) => return rt::reject(problems, problem),
            };
        },
    });
    if uses_body {
        build_args.push(quote!(body));
        if stream {
            build_params.push(quote!(__body: rt::MultipartStream));
        } else if raw_stream {
            build_params.push(quote!(__body: rt::RawStream));
        } else if raw_disk {
            build_params.push(quote!(__body: rt::Upload));
        } else if disk.is_some() {
            build_params.push(quote!(__body: rt::SpooledBody));
        } else {
            build_params.push(quote!(__body: Bytes));
        }
    }

    let parses = op.params.iter().map(|p| {
        let style = is_query_object(p, models).then(|| object_style(op, p, models, schemes));
        param_parse(p, models, style)
    });
    let checks: Vec<TokenStream> = op
        .params
        .iter()
        .filter_map(|p| {
            let mut checks = constraint_checks(
                &p.ty,
                &p.constraints,
                models,
                &quote!(__errors),
                &quote!(models::patterns::),
            );
            // An object's properties carry their own constraints. (Typed formats, in a map
            // of them, are checked while parsing.)
            if is_query_object(p, models) && wire_tokens(&p.ty, models).is_none() {
                checks.extend(quote!(rt::Validate::validate_at(v, &p, __errors);));
            }
            if checks.is_empty() {
                return None;
            }
            let name = ident(&p.ident);
            let wire = &p.wire;
            let location = format_ident!(
                "{}",
                match p.location {
                    ParamLocation::Path => "Path",
                    ParamLocation::Query => "Query",
                    ParamLocation::Header => "Header",
                    ParamLocation::Cookie => "Cookie",
                }
            );
            let body = quote!(let p = rt::Path::Param(rt::Location::#location, #wire); #checks);
            Some(if p.required || p.default.is_some() {
                quote!({ let v = &#name; #body })
            } else {
                quote!(if let Some(v) = &#name { #body })
            })
        })
        .collect();
    let check_block = (!checks.is_empty()).then(|| {
        quote! {
            let mut __collected = Vec::new();
            let __errors = &mut __collected;
            #(#checks)*
            rt::check_params(__collected)?;
        }
    });
    let body_parse = op.body.as_ref().map(|b| match &b.kind {
        _ if b.own_request() => quote!(let body = __body;),
        // Accepted as a form or multipart too: decoded per `Content-Type`, then checked as one.
        BodyKind::Json(ty) if !b.media.json_only() => {
            let (checks, plan) = root_checks(ty, &b.constraints, models).unwrap_or((quote!(), None));
            let required = b.required;
            let plan = plan.map_or_else(|| quote!(None), |plan| quote!(Some(#plan)));
            let (parsed, unwrap, bind) = match wire_tokens(ty, models) {
                Some(wire) => (quote!(rt::De<#wire>), quote!(.map(|b| b.0)), quote!(let v = &v.0;)),
                None => (ty_tokens(ty, &models_prefix()), quote!(), quote!()),
            };
            let check = if checks.is_empty() {
                quote!(|_, _| {})
            } else {
                quote!(|v: &#parsed, __errors: &mut Vec<rt::ValidationError>| {
                    #bind
                    let p = rt::Path::Body;
                    #checks
                })
            };
            let (statics, root) = form_shapes(ty, models);
            let json = b.media.json;
            let form = if b.media.form { quote!(Some(&#root)) } else { quote!(None) };
            let multipart = if b.media.multipart { quote!(Some(&#root)) } else { quote!(None) };
            let (xml_statics, xml) = if b.media.xml {
                let (statics, root) = xml_shapes(ty, &b.xml, models);
                (statics, quote!(Some(&#root)))
            } else {
                (quote!(), quote!(None))
            };
            let call = if b.saves_to_disk() {
                quote!(rt::body_with_spooled::<#parsed>(__headers, __body, #required, &__ACCEPT, #plan, #check)?#unwrap)
            } else {
                quote!(rt::body_with::<#parsed>(__headers, &__body, #required, &__ACCEPT, #plan, #check)?#unwrap)
            };
            let bind = if b.required {
                quote!(let body = #call.expect("required body checked");)
            } else {
                quote!(let body = #call;)
            };
            quote! {
                #statics
                #xml_statics
                static __ACCEPT: rt::BodyAccept = rt::BodyAccept { json: #json, form: #form, multipart: #multipart, xml: #xml };
                #bind
            }
        }
        // Constraints on the root of the body (`maxItems` on an array body, ...), checked in
        // the same `422` as the value's own.
        BodyKind::Json(ty) if root_checks(ty, &b.constraints, models).is_some() => {
            let (checks, plan) = root_checks(ty, &b.constraints, models).expect("checked above");
            let required = b.required;
            let plan = plan.map_or_else(|| quote!(None), |plan| quote!(Some(#plan)));
            let (parsed, unwrap, bind) = match wire_tokens(ty, models) {
                Some(wire) => (quote!(rt::De<#wire>), quote!(.map(|b| b.0)), quote!(let v = &v.0;)),
                None => (ty_tokens(ty, &models_prefix()), quote!(), quote!()),
            };
            let check = if checks.is_empty() {
                quote!(|_, _| {})
            } else {
                quote!(|v: &#parsed, __errors: &mut Vec<rt::ValidationError>| {
                    #bind
                    let p = rt::Path::Body;
                    #checks
                })
            };
            let call = quote!(rt::json_body_with::<#parsed>(__headers, &__body, #required, #plan, #check)?#unwrap);
            if b.required {
                quote!(let body = #call.expect("required body checked");)
            } else {
                quote!(let body = #call;)
            }
        }
        // Typed formats (`--format-types`) are read through `rt::Wire`.
        BodyKind::Json(ty) if wire_tokens(ty, models).is_some() => {
            let wire = wire_tokens(ty, models);
            if b.required {
                quote!(let body = rt::json_body::<rt::De<#wire>>(__headers, &__body, true)?.expect("required body checked").0;)
            } else {
                quote!(let body = rt::json_body::<rt::De<#wire>>(__headers, &__body, false)?.map(|b| b.0);)
            }
        }
        BodyKind::Json(ty) => {
            let ty = ty_tokens(ty, &models_prefix());
            if b.required {
                quote!(let body = rt::json_body::<#ty>(__headers, &__body, true)?.expect("required body checked");)
            } else {
                quote!(let body = rt::json_body::<#ty>(__headers, &__body, false)?;)
            }
        }
        BodyKind::Raw(_) => quote!(let body = __body;),
        BodyKind::Text(medias) => {
            let checks = root_checks(&Ty::String, &b.constraints, models)
                .map(|(checks, _)| checks)
                .unwrap_or_default();
            // A string `enum` or `const`: one of its values.
            let values = &b.text_values;
            let checks = if values.is_empty() {
                checks
            } else {
                let message = format!(
                    "must be one of {}",
                    values.iter().map(|v| format!("`{v}`")).collect::<Vec<_>>().join(", ")
                );
                quote! {
                    #checks
                    if ![#(#values),*].contains(&v.as_str()) {
                        __errors.push(rt::ValidationError::new(&p, rt::ErrorCode::Invalid, #message));
                    }
                }
            };
            let check = if checks.is_empty() {
                quote!(|_, _| {})
            } else {
                quote!(|v: &String, __errors: &mut Vec<rt::ValidationError>| {
                    let p = rt::Path::Body;
                    #checks
                })
            };
            let required = b.required;
            let call = quote!(rt::text_body(__headers, &__body, #required, &[#(#medias),*], #check)?);
            if b.required {
                quote!(let body = #call.expect("required body checked");)
            } else {
                quote!(let body = #call;)
            }
        }
    });
    let field_names = op.params.iter().map(|p| ident(&p.ident));
    let body_field = uses_body.then(|| quote!(body,));

    let authenticate = op.security.as_ref().map(|security| {
        let authenticate = format_ident!("authenticate_{}", snake(&op.type_prefix));
        let query_arg = if auth_uses_query {
            quote!(&query)
        } else {
            quote!(&[])
        };
        let function = authenticate_fn(op, security, schemes, &authenticate);
        (
            quote! {
                let auth = match #authenticate(service, problems, &parts.headers, #query_arg).await {
                    Ok(auth) => auth,
                    Err(response) => return response,
                };
            },
            function,
        )
    });
    let (auth_step, auth_fn) = match authenticate {
        Some((step, function)) => (step, function),
        None => (quote!(let auth = ();), quote!()),
    };
    let body_binding = if uses_body { quote!(body) } else { quote!(_) };
    let parts_binding = if uses_path {
        quote!(mut parts)
    } else {
        quote!(parts)
    };

    // Responses in JSON or XML answer in what `Accept` prefers.
    let negotiates = op.responses.iter().any(|r| r.json && r.xml_media.is_some());
    let wants_xml_step =
        negotiates.then(|| quote!(let wants_xml = rt::accepts_xml(&parts.headers);));
    let build_response = if negotiates {
        quote!(rt::with_wants_xml(wants_xml, || rt::checked_response(
            problems,
            || response.into_response()
        )))
    } else {
        quote!(rt::checked_response(problems, || response.into_response()))
    };
    let operation = ident(&variant_name(&op.type_prefix));
    quote! {
        pub(super) async fn #handler<S: #group, P: rt::ProblemRenderer>(State(state): State<Arc<rt::RouterState<S, P>>>, mut request: axum::extract::Request) -> Response {
            // Which operation this is, for the handler (`ctx.parts.extensions`) and, on the
            // response, for middleware and layers: every response carries it, rejections too.
            const OPERATION: Operation = Operation::#operation;
            request.extensions_mut().insert(OPERATION);
            request.extensions_mut().insert(OPERATION.info());
            let mut response = async move {
                let (service, problems) = (&*state.service, &state.problems);
                let (#parts_binding, #body_binding) = request.into_parts();
                #path_step
                #query_step
                #auth_step
                #read_body
                let request = match #build(#(#build_args),*) {
                    Ok(request) => request,
                    Err(problem) => return rt::reject(problems, problem),
                };
                #wants_xml_step
                let ctx = rt::Ctx::new(auth, parts);
                let extra_headers = ctx.response_headers();
                let response = match <S as #group>::#method(service, ctx, request).await {
                    Ok(response) => #build_response,
                    Err(error) => error.into_response(),
                };
                rt::with_extra_headers(response, &extra_headers)
            }
            .await;
            response.extensions_mut().insert(OPERATION);
            response.extensions_mut().insert(OPERATION.info());
            response
        }

        #auth_fn

        fn #build(#(#build_params),*) -> Result<#request, rt::Problem> {
            #(#parses)*
            #check_block
            #body_parse
            Ok(#request { #(#field_names,)* #body_field })
        }
    }
}

/// `WWW-Authenticate` challenges for the HTTP schemes an operation accepts.
fn challenges(security: &OperationSecurity, schemes: &[SecurityScheme]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (name, _) in security.alternatives.iter().flat_map(|r| &r.schemes) {
        let challenge = match schemes.iter().find(|s| &s.name == name).map(|s| &s.kind) {
            Some(SchemeKind::Bearer) => "Bearer".to_string(),
            Some(SchemeKind::Basic) => "Basic realm=\"api\", charset=\"UTF-8\"".to_string(),
            Some(SchemeKind::HttpOther { scheme }) => format!("{scheme} realm=\"api\""),
            // API keys have no registered HTTP scheme, but every 401 needs a challenge, so
            // name where the key goes.
            Some(SchemeKind::ApiKey { location, name }) => {
                let place = match location {
                    KeyLocation::Header => "header",
                    KeyLocation::Query => "query",
                    KeyLocation::Cookie => "cookie",
                };
                format!("ApiKey realm=\"api\", in=\"{place}\", name=\"{name}\"")
            }
            _ => continue,
        };
        if !out.contains(&challenge) {
            out.push(challenge);
        }
    }
    out
}

/// `static`s describing how a value is written in XML (see `rt::XmlShape`), with the names
/// of the spec's `xml` objects: one per struct the type reaches. Returns them and the root's.
pub(crate) fn xml_shapes(
    ty: &Ty,
    root_xml: &XmlInfo,
    models: &Models,
) -> (TokenStream, proc_macro2::Ident) {
    type Names = indexmap::IndexMap<String, proc_macro2::Ident>;

    fn reference(ty: &Ty, models: &Models, names: &mut Names) -> TokenStream {
        if let Ty::Named(name) = resolve(ty, models)
            && matches!(
                models.get(name).map(|m| &m.kind),
                Some(ModelKind::Struct { .. } | ModelKind::Newtype(_))
            )
        {
            let next = format_ident!("__XML_{}", names.len());
            let shape = names.entry(name.clone()).or_insert(next).clone();
            return quote!(&#shape);
        }
        let value = value(ty, None, models, names);
        quote!(&#value)
    }

    /// The shape of `ty`; `xml` is the property's `xml` object, for arrays.
    fn value(ty: &Ty, xml: Option<&XmlInfo>, models: &Models, names: &mut Names) -> TokenStream {
        match resolve(ty, models) {
            Ty::String | Ty::Format(_) | Ty::Upload => quote!(rt::XmlShape::Text),
            Ty::Bool => quote!(rt::XmlShape::Boolean),
            Ty::I32 | Ty::I64 | Ty::U64 => quote!(rt::XmlShape::Integer),
            Ty::F32 | Ty::F64 => quote!(rt::XmlShape::Number),
            Ty::Json => quote!(rt::XmlShape::Any),
            Ty::Vec(inner) => {
                let item = reference(inner, models, names);
                let wrapped = xml.is_some_and(|x| x.wrapped);
                // Items take their own `xml.name`, or their model's.
                let item_name = xml.and_then(|x| x.item_name.clone()).or_else(|| {
                    match resolve(inner, models) {
                        Ty::Named(n) => models.get(n).and_then(|m| m.xml_name.clone()),
                        _ => None,
                    }
                });
                let item_name = item_name.map_or_else(|| quote!(None), |n| quote!(Some(#n)));
                quote!(rt::XmlShape::Array { item: #item, item_name: #item_name, wrapped: #wrapped })
            }
            Ty::Map(inner) => {
                let inner = reference(inner, models, names);
                quote!(rt::XmlShape::Map(#inner))
            }
            Ty::Nullable(inner) => {
                let inner = reference(inner, models, names);
                quote!(rt::XmlShape::Nullable(#inner))
            }
            Ty::Named(name) => match models.get(name).map(|m| &m.kind) {
                Some(ModelKind::Struct {
                    fields, additional, ..
                }) => {
                    let fields: Vec<TokenStream> = fields
                        .iter()
                        .map(|f| {
                            let wire = &f.wire;
                            let xml_name = f.xml.name.clone().unwrap_or_else(|| f.wire.clone());
                            let attribute = f.xml.attribute;
                            let required = f.required;
                            // A struct goes through its static (recursive models end there);
                            // anything else carries the property's `xml` object (arrays).
                            let inner = match resolve(&f.ty, models) {
                                Ty::Named(n) if matches!(models.get(n).map(|m| &m.kind), Some(ModelKind::Struct { .. } | ModelKind::Newtype(_))) => reference(&f.ty, models, names),
                                _ => {
                                    let v = value(&f.ty, Some(&f.xml), models, names);
                                    quote!(&#v)
                                }
                            };
                            let shape = if f.nullable { quote!(&rt::XmlShape::Nullable(#inner)) } else { inner };
                            let opt = |v: &Option<String>| v.as_ref().map_or_else(|| quote!(None), |v| quote!(Some(#v)));
                            let (prefix, namespace) = (opt(&f.xml.prefix), opt(&f.xml.namespace));
                            quote!(rt::XmlField { wire: #wire, xml: #xml_name, prefix: #prefix, namespace: #namespace, attribute: #attribute, required: #required, shape: #shape })
                        })
                        .collect();
                    let other = match additional {
                        Some(ty) => {
                            let other = reference(ty, models, names);
                            quote!(Some(#other))
                        }
                        None => quote!(None),
                    };
                    quote!(rt::XmlShape::Object { fields: &[#(#fields),*], other: #other })
                }
                Some(ModelKind::Newtype(inner)) if !matches!(inner, Ty::Named(_)) => {
                    value(inner, xml, models, names)
                }
                Some(ModelKind::StringEnum { .. } | ModelKind::Const { .. }) => {
                    quote!(rt::XmlShape::Text)
                }
                Some(ModelKind::IntEnum { .. }) => quote!(rt::XmlShape::Integer),
                Some(ModelKind::BoolConst { .. }) => quote!(rt::XmlShape::Boolean),
                _ => quote!(rt::XmlShape::Any),
            },
        }
    }

    let mut names = Names::new();
    let root_value = value(ty, Some(root_xml), models, &mut names);
    let root = format_ident!("__XML");
    let mut statics = vec![quote!(static #root: rt::XmlShape = #root_value;)];
    let mut done = 0;
    while done < names.len() {
        let (name, shape) = names
            .get_index(done)
            .map(|(n, s)| (n.clone(), s.clone()))
            .expect("in range");
        let value = value(&Ty::Named(name), None, models, &mut names);
        statics.push(quote!(static #shape: rt::XmlShape = #value;));
        done += 1;
    }
    (quote!(#(#statics)*), root)
}

/// The root element's name for an XML body of type `ty`: its model's `xml.name`, else the
/// model's name; `root` for anything else.
pub(crate) fn xml_root(ty: &Ty, root_xml: &XmlInfo, models: &Models) -> TokenStream {
    let name = root_xml
        .name
        .clone()
        .unwrap_or_else(|| match resolve(ty, models) {
            Ty::Named(name) => models
                .get(name)
                .and_then(|m| m.xml_name.clone())
                .unwrap_or_else(|| name.clone()),
            _ => "root".into(),
        });
    let opt = |v: &Option<String>| {
        v.as_ref()
            .map_or_else(|| quote!(None), |v| quote!(Some(#v)))
    };
    let (prefix, namespace) = (opt(&root_xml.prefix), opt(&root_xml.namespace));
    quote!(&rt::XmlRoot { name: #name, prefix: #prefix, namespace: #namespace })
}

/// `static`s describing how a form or multipart body's fields become the body's type (see
/// `rt::FormShape`): one per struct the type reaches, so recursive models can refer to
/// themselves. Returns them and the root's name.
fn form_shapes(ty: &Ty, models: &Models) -> (TokenStream, proc_macro2::Ident) {
    type Names = indexmap::IndexMap<String, proc_macro2::Ident>;

    /// A `&'static rt::FormShape` for `ty`.
    fn reference(ty: &Ty, models: &Models, names: &mut Names) -> TokenStream {
        match resolve(ty, models) {
            Ty::Named(name) => match models.get(name).map(|m| &m.kind) {
                Some(ModelKind::Struct { .. } | ModelKind::Newtype(_)) => {
                    let next = format_ident!("__SHAPE_{}", names.len());
                    let shape = names.entry(name.clone()).or_insert(next).clone();
                    quote!(&#shape)
                }
                _ => {
                    let value = value(ty, models, names);
                    quote!(&#value)
                }
            },
            _ => {
                let value = value(ty, models, names);
                quote!(&#value)
            }
        }
    }

    /// An `rt::FormShape` value for `ty` (a struct's fields, not a reference to its static).
    fn value(ty: &Ty, models: &Models, names: &mut Names) -> TokenStream {
        match resolve(ty, models) {
            Ty::String | Ty::Format(_) => quote!(rt::FormShape::Text),
            Ty::Bool => quote!(rt::FormShape::Boolean),
            Ty::I32 | Ty::I64 | Ty::U64 => quote!(rt::FormShape::Integer),
            Ty::F32 | Ty::F64 => quote!(rt::FormShape::Number),
            Ty::Json => quote!(rt::FormShape::Any),
            Ty::Upload => quote!(rt::FormShape::File),
            Ty::Vec(inner) => {
                let inner = reference(inner, models, names);
                quote!(rt::FormShape::Array(#inner))
            }
            Ty::Map(inner) => {
                let inner = reference(inner, models, names);
                quote!(rt::FormShape::Map(#inner))
            }
            Ty::Nullable(inner) => {
                let inner = reference(inner, models, names);
                quote!(rt::FormShape::Nullable(#inner))
            }
            Ty::Named(name) => match models.get(name).map(|m| &m.kind) {
                Some(ModelKind::Struct {
                    fields, additional, ..
                }) => {
                    let fields: Vec<TokenStream> = fields
                        .iter()
                        .map(|f| {
                            let wire = &f.wire;
                            let shape = reference(&f.ty, models, names);
                            let required = f.required;
                            if f.nullable {
                                quote!((#wire, &rt::FormShape::Nullable(#shape), #required))
                            } else {
                                quote!((#wire, #shape, #required))
                            }
                        })
                        .collect();
                    match additional {
                        Some(other) => {
                            let other = reference(other, models, names);
                            quote!(rt::FormShape::ObjectWith(&[#(#fields),*], #other))
                        }
                        None => quote!(rt::FormShape::Object(&[#(#fields),*])),
                    }
                }
                Some(ModelKind::Newtype(inner)) if !matches!(inner, Ty::Named(_)) => {
                    value(inner, models, names)
                }
                Some(ModelKind::StringEnum { .. } | ModelKind::Const { .. }) => {
                    quote!(rt::FormShape::Text)
                }
                Some(ModelKind::IntEnum { .. }) => quote!(rt::FormShape::Integer),
                Some(ModelKind::BoolConst { .. }) => quote!(rt::FormShape::Boolean),
                _ => quote!(rt::FormShape::Any),
            },
        }
    }

    let mut names = Names::new();
    let root_value = value(ty, models, &mut names);
    let root = format_ident!("__SHAPE");
    let mut statics = vec![quote!(static #root: rt::FormShape = #root_value;)];
    let mut done = 0;
    while done < names.len() {
        let (name, shape) = names
            .get_index(done)
            .map(|(n, s)| (n.clone(), s.clone()))
            .expect("in range");
        let value = value(&Ty::Named(name), models, &mut names);
        statics.push(quote!(static #shape: rt::FormShape = #value;));
        done += 1;
    }
    (quote!(#(#statics)*), root)
}

/// The per-operation check: try each alternative in order. A missing credential moves on
/// to the next alternative; a rejected one ends the request (401/403) and never falls back
/// to anonymous access.
fn authenticate_fn(
    op: &Operation,
    security: &OperationSecurity,
    schemes: &[SecurityScheme],
    name: &proc_macro2::Ident,
) -> TokenStream {
    let operation = ident(&variant_name(&op.type_prefix));
    let challenges = challenges(security, schemes);
    let usable = security.alternatives.iter().filter(|r| {
        r.schemes.iter().all(|(name, _)| {
            schemes
                .iter()
                .any(|s| &s.name == name && !matches!(s.kind, SchemeKind::Unsupported { .. }))
        })
    });
    let alternatives: Vec<TokenStream> = usable
        .map(|requirement| {
            let mut extract = Vec::new();
            let mut calls = Vec::new();
            for (i, (scheme_name, scopes)) in requirement.schemes.iter().enumerate() {
                let scheme = schemes
                    .iter()
                    .find(|s| &s.name == scheme_name)
                    .expect("usable scheme");
                let credential = format_ident!("credential_{i}");
                let method = ident(&scheme.method);
                let (get, args) = match &scheme.kind {
                    SchemeKind::Bearer => (
                        quote!(rt::authorization(__headers, "Bearer")),
                        quote!(#credential),
                    ),
                    SchemeKind::HttpOther { scheme } => (
                        quote!(rt::authorization(__headers, #scheme)),
                        quote!(#credential),
                    ),
                    SchemeKind::Basic => (
                        quote!(rt::basic_credentials(__headers)),
                        quote!(&#credential.0, &#credential.1),
                    ),
                    SchemeKind::ApiKey {
                        location: KeyLocation::Header,
                        name,
                    } => (
                        quote!(rt::header_key(__headers, #name)),
                        quote!(#credential),
                    ),
                    SchemeKind::ApiKey {
                        location: KeyLocation::Query,
                        name,
                    } => (quote!(rt::query_key(__query, #name)), quote!(#credential)),
                    SchemeKind::ApiKey {
                        location: KeyLocation::Cookie,
                        name,
                    } => (quote!(rt::cookie(__headers, #name)), quote!(#credential)),
                    SchemeKind::Unsupported { .. } => unreachable!("filtered out above"),
                };
                extract.push(quote!(let Some(#credential) = #get else { break 'alternative; };));
                if matches!(scheme.kind, SchemeKind::Basic) {
                    // A Basic header that doesn't decode is a bad credential, not a missing one.
                    extract.push(quote! {
                        let Ok(#credential) = #credential else {
                            return Err(rt::unauthorized(problems, CHALLENGES));
                        };
                    });
                }
                let call =
                    quote!(service.#method(Operation::#operation, #args, &[#(#scopes),*]).await);
                calls.push(if i == 0 {
                    quote! {
                        let principal = match #call {
                            Ok(principal) => principal,
                            Err(rt::AuthError::Missing) => break 'alternative,
                            Err(rt::AuthError::Forbidden) => {
                                forbidden = true;
                                break 'alternative;
                            }
                            Err(rt::AuthError::Invalid) => return Err(rt::unauthorized(problems, CHALLENGES)),
                            Err(rt::AuthError::Internal(error)) => return Err(rt::internal_error(error)),
                        };
                    }
                } else {
                    quote! {
                        match #call {
                            Ok(_) => {}
                            Err(rt::AuthError::Missing) => break 'alternative,
                            Err(rt::AuthError::Forbidden) => {
                                forbidden = true;
                                break 'alternative;
                            }
                            Err(rt::AuthError::Invalid) => return Err(rt::unauthorized(problems, CHALLENGES)),
                            Err(rt::AuthError::Internal(error)) => return Err(rt::internal_error(error)),
                        }
                    }
                });
            }
            let found = if security.anonymous {
                quote!(Some(principal))
            } else {
                quote!(principal)
            };
            quote! {
                'alternative: {
                    #(#extract)*
                    #(#calls)*
                    return Ok(#found);
                }
            }
        })
        .collect();
    let principal = if security.anonymous {
        quote!(Option<S::Principal>)
    } else {
        quote!(S::Principal)
    };
    // Anonymous access is the last resort and only for a request that carries no credential
    // input at all for this operation's schemes. Any Authorization header, key header, key
    // query parameter or key cookie (valid, invalid, malformed or part of an incomplete
    // combination) rules it out, so a bad credential can never be downgraded to anonymous.
    let fallback = if security.anonymous {
        let mut checks: Vec<TokenStream> = Vec::new();
        for (scheme_name, _) in security.alternatives.iter().flat_map(|r| &r.schemes) {
            let Some(scheme) = schemes.iter().find(|s| &s.name == scheme_name) else {
                continue;
            };
            let check = match &scheme.kind {
                SchemeKind::Bearer | SchemeKind::Basic | SchemeKind::HttpOther { .. } => {
                    quote!(__headers.contains_key(axum::http::header::AUTHORIZATION))
                }
                SchemeKind::ApiKey {
                    location: KeyLocation::Header,
                    name,
                } => quote!(__headers.contains_key(#name)),
                SchemeKind::ApiKey {
                    location: KeyLocation::Query,
                    name,
                } => quote!(__query.iter().any(|(k, _)| k == #name)),
                SchemeKind::ApiKey {
                    location: KeyLocation::Cookie,
                    name,
                } => quote!(rt::cookie_sent(__headers, #name)),
                SchemeKind::Unsupported { .. } => continue,
            };
            let text = check.to_string();
            if !checks.iter().any(|c| c.to_string() == text) {
                checks.push(check);
            }
        }
        if checks.is_empty() {
            quote!(Ok(None))
        } else {
            quote! {
                if #(#checks)||* {
                    return Err(rt::unauthorized(problems, CHALLENGES));
                }
                Ok(None)
            }
        }
    } else {
        quote!(Err(rt::unauthorized(problems, CHALLENGES)))
    };
    let (unused, forbidden_state) = if alternatives.is_empty() {
        (quote!(let _ = (service, problems);), quote!())
    } else {
        (
            quote!(),
            quote!(
                // Set when a credential was valid but lacked access for an alternative: if no
                // later alternative passes, the answer is 403 rather than 401.
                let mut forbidden = false;
            ),
        )
    };
    let forbidden_check = (!alternatives.is_empty()).then(|| {
        quote! {
            if forbidden {
                return Err(rt::auth_failed(problems, rt::AuthError::Forbidden, CHALLENGES));
            }
        }
    });
    quote! {
        pub(super) async fn #name<S: Security, P: rt::ProblemRenderer>(
            service: &S,
            problems: &P,
            __headers: &HeaderMap,
            __query: &[(String, String)],
        ) -> Result<#principal, Response> {
            const CHALLENGES: &[&str] = &[#(#challenges),*];
            #unused
            #forbidden_state
            #(#alternatives)*
            #forbidden_check
            #fallback
        }
    }
}

/// The `Operation` enum, for every spec: which operation a request is for, in `Security`
/// methods, request and response extensions, and middleware.
fn operation_items(api: &Api) -> TokenStream {
    let variant = |op: &Operation| ident(&variant_name(&op.type_prefix));
    let variants = api.operations.iter().map(|op| {
        let variant = variant(op);
        let doc = format!(
            " `{} {}` (`{}`)",
            op.http_method.to_uppercase(),
            op.path,
            op.operation_id
        );
        quote!(#[doc = #doc] #variant,)
    });
    let all = api.operations.iter().map(variant);
    let ids = api.operations.iter().map(|op| {
        let variant = variant(op);
        let id = &op.operation_id;
        quote!(Self::#variant => #id,)
    });
    let infos = api.operations.iter().map(|op| {
        let variant = variant(op);
        let id = &op.operation_id;
        let method = op.http_method.to_uppercase();
        let template = &op.path;
        let route = &op.route;
        let tag = match &op.tag {
            Some(tag) => quote!(Some(#tag)),
            None => quote!(None),
        };
        let api = &op.group;
        quote! {
            Self::#variant => rt::OperationInfo {
                id: #id,
                method: #method,
                template: #template,
                route: #route,
                tag: #tag,
                api: #api,
            },
        }
    });
    let lookup = if api.operations.is_empty() {
        quote! {
            let _ = (method, route);
            None
        }
    } else {
        let arms = api.operations.iter().map(|op| {
            let variant = variant(op);
            let method = op.http_method.to_uppercase();
            let route = &op.route;
            quote!((#method, #route) => Some(Self::#variant),)
        });
        quote! {
            let found = match (method.as_str(), route) {
                #(#arms)*
                _ => None,
            };
            // axum answers `HEAD` with the `GET` handler when the spec has no `HEAD`.
            if found.is_none() && method == axum::http::Method::HEAD {
                return Self::from_route(&axum::http::Method::GET, route);
            }
            found
        }
    };
    quote! {
        /// Every operation, for per-operation decisions in [`Security`] and for logs, traces
        /// and metrics. The handler inserts the operation and its [`rt::OperationInfo`] into
        /// the request's and the response's extensions.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Operation {
            #(#variants)*
        }

        impl Operation {
            /// Every operation the router serves.
            pub const ALL: &'static [Operation] = &[#(Self::#all),*];

            /// The `operationId` from the spec.
            pub fn operation_id(&self) -> &'static str {
                match *self {
                    #(#ids)*
                }
            }

            /// The operation's id, method, spec path and trait.
            pub const fn info(self) -> rt::OperationInfo {
                match self {
                    #(#infos)*
                }
            }

            /// The operation axum routes `method` and `route` (the route as registered, as
            /// axum's `MatchedPath` shows it) to, for middleware that runs before the
            /// handler. With `Router::nest`, `MatchedPath` includes the prefix: strip it first.
            pub fn from_route(method: &axum::http::Method, route: &str) -> Option<Self> {
                #lookup
            }
        }
    }
}

/// The `Security` trait, when the spec declares security schemes.
/// `authenticate`: a route written by hand checks its caller the way an operation does.
fn authenticate_items(api: &Api, modules: &IndexMap<&str, String>) -> TokenStream {
    if api.operations.iter().all(|op| op.security.is_none()) {
        return quote!();
    }
    let arms = api.operations.iter().map(|op| {
        let variant = ident(&variant_name(&op.type_prefix));
        match &op.security {
            None => quote!(Operation::#variant => Ok(None),),
            Some(security) => {
                let module = format_ident!("{}", modules[op.group.as_str()]);
                let function = format_ident!("authenticate_{}", snake(&op.type_prefix));
                let wrap = (!security.anonymous).then(|| quote!(.map(Some)));
                quote!(Operation::#variant => #module::#function(service, problems, headers, &query).await #wrap,)
            }
        }
    });
    quote! {
        /// Checks the caller of a route you wrote yourself (one outside the spec) the way
        /// `operation` checks its own: the same security schemes and scopes, the same
        /// [`Security`] methods (called with `operation`), and the same `401` and `403`
        /// responses. `Ok(None)` when `operation` isn't secured, or lets an anonymous caller in
        /// and the request has no credential.
        ///
        /// ```ignore
        /// async fn avatar(State(app): State<Arc<App>>, headers: HeaderMap, uri: Uri) -> Response {
        ///     let user = match server::authenticate(&*app, server::Operation::GetMe, &headers, &uri).await {
        ///         Ok(Some(user)) => user,
        ///         Ok(None) => unreachable!("`GetMe` requires a caller"),
        ///         Err(response) => return response,
        ///     };
        ///     // ...
        /// }
        /// ```
        pub async fn authenticate<S: Security>(
            service: &S,
            operation: Operation,
            headers: &HeaderMap,
            uri: &axum::http::Uri,
        ) -> Result<Option<S::Principal>, Response> {
            authenticate_with_problems(service, &rt::DefaultRenderer, operation, headers, uri).await
        }

        /// [`authenticate`], its `401` and `403` rendered by `problems` (as the router's are by
        /// [`router_with_problems`]).
        pub async fn authenticate_with_problems<S: Security, P: rt::ProblemRenderer>(
            service: &S,
            problems: &P,
            operation: Operation,
            headers: &HeaderMap,
            uri: &axum::http::Uri,
        ) -> Result<Option<S::Principal>, Response> {
            // A query parameter credential (an API key) is read from the URI.
            let query = Query::<Vec<(String, String)>>::try_from_uri(uri)
                .map(|q| q.0)
                .unwrap_or_default();
            match operation {
                #(#arms)*
            }
        }
    }
}

fn security_items(api: &Api) -> TokenStream {
    if api.security_schemes.is_empty() && api.operations.iter().all(|op| op.security.is_none()) {
        return quote!();
    }
    let methods = api.security_schemes.iter().filter_map(|scheme| {
        let method = ident(&scheme.method);
        let (what, args) = match &scheme.kind {
            SchemeKind::Bearer => ("the bearer token from `Authorization: Bearer ...`".to_string(), quote!(token: &str)),
            SchemeKind::HttpOther { scheme } => (format!("the credential from `Authorization: {scheme} ...`"), quote!(credentials: &str)),
            SchemeKind::Basic => ("the username and password from `Authorization: Basic ...`".to_string(), quote!(username: &str, password: &str)),
            SchemeKind::ApiKey { location, name } => {
                let place = match location {
                    KeyLocation::Header => format!("the `{name}` header"),
                    KeyLocation::Query => format!("the `{name}` query parameter"),
                    KeyLocation::Cookie => format!("the `{name}` cookie"),
                };
                (format!("the API key from {place}"), quote!(key: &str))
            }
            SchemeKind::Unsupported { .. } => return None,
        };
        let mut doc = format!(
            "`{}`: checks {what}.\n\nReturn the caller's principal, [`rt::AuthError::Invalid`] (401) for a bad credential,\n[`rt::AuthError::Forbidden`] (403) when it lacks `required_scopes` or access, or\n[`rt::AuthError::Missing`] to treat it as absent and try the next alternative.\nIf the check itself fails (a store is down), return [`rt::AuthError::internal`] (500).",
            scheme.name
        );
        if let Some(d) = &scheme.doc {
            doc = format!("{doc}\n\n{d}");
        }
        let doc = doc_attr(&Some(doc));
        Some(quote! {
            #doc
            fn #method(
                &self,
                operation: Operation,
                #args,
                required_scopes: &[&str],
            ) -> impl Future<Output = Result<Self::Principal, rt::AuthError>> + Send;
        })
    });
    quote! {
        /// The spec's security schemes. Every method must be implemented (there are no
        /// defaults), so a server can't be built with a secured operation left open.
        ///
        /// crabspec extracts the credentials and enforces the spec's rules: alternatives are
        /// tried in order, schemes required together must all pass, and authentication runs
        /// before the request body is read.
        pub trait Security: Send + Sync + 'static {
            /// Your caller type (a user, claims, a service account), handed to every secured
            /// operation as `ctx.auth`.
            type Principal: Clone + Send + Sync + 'static;

            #(#methods)*
        }
    }
}

/// Whether a parameter is an object (a struct or a map) read from several query keys.
fn is_query_object(p: &Param, models: &Models) -> bool {
    p.location == ParamLocation::Query
        && match resolve(&p.ty, models) {
            Ty::Map(_) => true,
            Ty::Named(name) => matches!(
                models.get(name).map(|m| &m.kind),
                Some(ModelKind::Struct { .. })
            ),
            _ => false,
        }
}

/// A struct's declared property names and its `additionalProperties` type.
fn struct_shape<'a>(ty: &'a Ty, models: &'a Models) -> Option<(Vec<&'a str>, Option<&'a Ty>)> {
    let Ty::Named(name) = resolve(ty, models) else {
        return None;
    };
    match models.get(name).map(|m| &m.kind) {
        Some(ModelKind::Struct {
            fields, additional, ..
        }) => Some((
            fields.iter().map(|f| f.wire.as_str()).collect(),
            additional.as_ref(),
        )),
        _ => None,
    }
}

/// `rt::ObjectStyle` for an object query parameter. An exploded object (`?status=paid`)
/// takes every key no other parameter claims: other parameters' names, query API keys,
/// `name[...]` for deepObject parameters, and properties only another exploded object
/// declares (a property two of them declare goes to both).
fn object_style(
    op: &Operation,
    p: &Param,
    models: &Models,
    schemes: &[SecurityScheme],
) -> TokenStream {
    if p.deep_object {
        return quote!(rt::ObjectStyle::Deep);
    }
    if !p.explode {
        return quote!(rt::ObjectStyle::Flat);
    }
    let own: Vec<&str> = struct_shape(&p.ty, models)
        .map(|(fields, _)| fields)
        .unwrap_or_default();
    let mut claimed: Vec<&str> = Vec::new();
    let mut deep: Vec<&str> = Vec::new();
    let others = op
        .params
        .iter()
        .filter(|q| q.location == ParamLocation::Query && q.wire != p.wire);
    for q in others {
        let object = is_query_object(q, models);
        if object && q.deep_object {
            if !deep.contains(&q.wire.as_str()) {
                deep.push(&q.wire);
            }
            continue;
        }
        if !claimed.contains(&q.wire.as_str()) {
            claimed.push(&q.wire);
        }
        if object && q.explode {
            for field in struct_shape(&q.ty, models)
                .map(|(fields, _)| fields)
                .unwrap_or_default()
            {
                if !own.contains(&field) && !claimed.contains(&field) {
                    claimed.push(field);
                }
            }
        }
    }
    for key in query_api_keys(op, schemes) {
        if !claimed.contains(&key) {
            claimed.push(key);
        }
    }
    quote!(rt::ObjectStyle::Exploded { claimed: &[#(#claimed),*], deep: &[#(#deep),*] })
}

/// Names of the query API keys an operation's security reads.
fn query_api_keys<'a>(op: &'a Operation, schemes: &'a [SecurityScheme]) -> Vec<&'a str> {
    let mut keys = Vec::new();
    for (name, _) in op
        .security
        .iter()
        .flat_map(|s| &s.alternatives)
        .flat_map(|r| &r.schemes)
    {
        for scheme in schemes.iter().filter(|s| &s.name == name) {
            if let SchemeKind::ApiKey {
                location: KeyLocation::Query,
                name,
            } = &scheme.kind
                && !keys.contains(&name.as_str())
            {
                keys.push(name.as_str());
            }
        }
    }
    keys
}

fn param_parse(p: &Param, models: &Models, object_style: Option<TokenStream>) -> TokenStream {
    let name = ident(&p.ident);
    let wire = &p.wire;
    let (location, source) = match p.location {
        ParamLocation::Path => {
            let route_name = &p.route_name;
            let (prefix, suffix) = &p.affix;
            (
                "path",
                quote!(rt::path_param(__path, #route_name, #prefix, #suffix)?),
            )
        }
        ParamLocation::Query => ("query", quote!(rt::first(__query, #wire))),
        ParamLocation::Header => ("header", quote!(rt::header_value(__headers, #wire)?)),
        ParamLocation::Cookie => ("cookie", quote!(rt::cookie_param(__headers, #wire))),
    };
    let ty = ty_tokens(&p.ty, &models_prefix());
    let full_ty = param_ty(p);

    // Objects: `?filter[status]=paid` (deepObject), `?status=paid` (form, exploded) or
    // `?filter=status,paid` (form).
    if let Some(style) = object_style {
        let parsed = match (struct_shape(&p.ty, models), wire_tokens(&p.ty, models)) {
            // Declared properties and `additionalProperties`: a struct reads its extra keys
            // untyped (`#[serde(flatten)]`), so they are read on their own, as their type.
            (Some((fields, Some(additional))), _) => {
                let map = Ty::Map(Box::new(additional.clone()));
                let (extra_ty, unwrap) = match wire_tokens(&map, models) {
                    Some(w) => (quote!(rt::De<#w>), quote!(.0)),
                    None => (ty_tokens(&map, &models_prefix()), quote!()),
                };
                quote! {
                    rt::query_object_split::<#ty, #extra_ty>(__query, #wire, #style, &[#(#fields),*])?
                        .map(|(mut value, extra)| {
                            value.additional_properties = extra #unwrap;
                            value
                        })
                }
            }
            // A map of typed formats is read through `rt::Wire`.
            (_, Some(w)) => {
                quote!(rt::query_object::<rt::De<#w>>(__query, #wire, #style)?.map(|v| v.0))
            }
            _ => quote!(rt::query_object::<#ty>(__query, #wire, #style)?),
        };
        return if p.required {
            quote! {
                let #name: #full_ty = match #parsed {
                    Some(value) => value,
                    None => return Err(rt::missing("query", #wire)),
                };
            }
        } else if let Some(default) = &p.default {
            let default = default_expr(p, default, models);
            quote! {
                let #name: #full_ty = match #parsed {
                    Some(value) => value,
                    None => #default,
                };
            }
        } else {
            quote!(let #name: #full_ty = #parsed;)
        };
    }

    // Arrays: repeated keys (`?a=1&a=2`) or comma-separated (`?a=1,2`).
    if let Ty::Vec(item) = resolve(&p.ty, models) {
        let parse_fn = if is_stringish(item, models) {
            quote!(rt::parse_string)
        } else {
            quote!(rt::parse_scalar)
        };
        // Typed formats (`--format-types`) are read through `rt::Wire`.
        let item_parse = match wire_tokens(item, models) {
            Some(w) => quote!(rt::parse_string::<rt::De<#w>>(#location, #wire, raw).map(|v| v.0)),
            None => quote!(#parse_fn(#location, #wire, raw)),
        };
        let raw_values = match (p.location, p.explode) {
            (ParamLocation::Query, true) => quote!(rt::all(__query, #wire).collect::<Vec<_>>()),
            _ => quote!(#source.map(|raw| raw.split(',').collect::<Vec<_>>()).unwrap_or_default()),
        };
        let finish = if p.required {
            quote!(if values.is_empty() { return Err(rt::missing(#location, #wire)); } values)
        } else if let Some(default) = &p.default {
            let default = default_expr(p, default, models);
            quote!(if values.is_empty() { #default } else { values })
        } else {
            quote!(if values.is_empty() {
                None
            } else {
                Some(values)
            })
        };
        return quote! {
            let #name: #full_ty = {
                let values: #ty = #raw_values
                    .into_iter()
                    .map(|raw| #item_parse)
                    .collect::<Result<_, _>>()?;
                #finish
            };
        };
    }

    let parse_fn = if is_stringish(&p.ty, models) {
        quote!(rt::parse_string)
    } else {
        quote!(rt::parse_scalar)
    };
    let parsed = match wire_tokens(&p.ty, models) {
        Some(w) => quote!(rt::parse_string::<rt::De<#w>>(#location, #wire, raw)?.0),
        None => quote!(#parse_fn::<#ty>(#location, #wire, raw)?),
    };
    if p.required {
        quote! {
            let #name: #full_ty = match #source {
                Some(raw) => #parsed,
                None => return Err(rt::missing(#location, #wire)),
            };
        }
    } else if let Some(default) = &p.default {
        let default = default_expr(p, default, models);
        quote! {
            let #name: #full_ty = match #source {
                Some(raw) => #parsed,
                None => #default,
            };
        }
    } else {
        quote! {
            let #name: #full_ty = match #source {
                Some(raw) => Some(#parsed),
                None => None,
            };
        }
    }
}
