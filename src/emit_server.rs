//! Emits `server.rs`: request/response types, one trait per tag, handlers and the router.

use heck::ToShoutySnakeCase;
use indexmap::IndexMap;
use proc_macro2::{Literal, TokenStream};
use quote::{format_ident, quote};

use crate::emit_models::{constraint_checks, doc_attr, is_stringish, resolve, ty_tokens};
use crate::ir::*;
use crate::naming::{ident, snake};

fn models_prefix() -> TokenStream {
    quote!(models::)
}

pub fn server_file(api: &Api) -> TokenStream {
    let mut groups: IndexMap<&str, Vec<&Operation>> = IndexMap::new();
    for op in &api.operations {
        groups.entry(op.group.as_str()).or_default().push(op);
    }
    let types = api.operations.iter().map(|op| op_types(op, &api.models));
    let traits = groups.iter().map(|(group, ops)| group_trait(group, ops));
    let handlers = api.operations.iter().map(|op| handler(op, &api.models));
    let router = router(api, &groups);
    quote! {
        #![allow(unused_imports)]

        use std::future::Future;
        use std::sync::Arc;

        use axum::Router;
        use axum::body::{Body, Bytes};
        use axum::extract::{Query, State};
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::{IntoResponse, Response};

        use super::{models, rt};

        #(#types)*
        #(#traits)*
        #router
        #(#handlers)*
    }
}

fn request_name(op: &Operation) -> proc_macro2::Ident {
    format_ident!("{}Request", op.type_prefix)
}

fn response_name(op: &Operation) -> proc_macro2::Ident {
    format_ident!("{}Response", op.type_prefix)
}

fn param_ty(p: &Param) -> TokenStream {
    let ty = ty_tokens(&p.ty, &models_prefix());
    if p.required || p.default.is_some() {
        ty
    } else {
        quote!(Option<#ty>)
    }
}

fn body_ty(body: &RequestBody) -> TokenStream {
    match &body.kind {
        BodyKind::Json(ty) => {
            let ty = ty_tokens(ty, &models_prefix());
            if body.required {
                ty
            } else {
                quote!(Option<#ty>)
            }
        }
        BodyKind::Raw(_) => quote!(Bytes),
    }
}

fn op_types(op: &Operation, models: &Models) -> TokenStream {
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
            BodyKind::Json(_) => " Request body.".to_string(),
        };
        quote!(#[doc = #doc] pub body: #ty,)
    });
    let request_doc = format!(" Input of `{} {}`.", op.http_method.to_uppercase(), op.path);

    let variants = op.responses.iter().map(response_variant);
    let arms = op.responses.iter().map(|r| response_arm(r, models));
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

        impl IntoResponse for #response {
            fn into_response(self) -> Response {
                match self {
                    #(#arms)*
                }
            }
        }
    }
}

fn response_body_ty(body: &BodyKind) -> TokenStream {
    match body {
        BodyKind::Json(ty) => ty_tokens(ty, &models_prefix()),
        BodyKind::Raw(_) => quote!(Body),
    }
}

fn header_ty(h: &ResponseHeader) -> TokenStream {
    let ty = ty_tokens(&h.ty, &models_prefix());
    if h.required { ty } else { quote!(Option<#ty>) }
}

fn response_variant(r: &Response) -> TokenStream {
    let name = ident(&r.variant);
    let mut doc = r.doc.clone().unwrap_or_default();
    match r.status {
        Status::Code(code) => doc = format!("`{code}` {doc}"),
        Status::Range(class) => {
            doc = format!("`{class}XX` {doc} (the status must be in this range, or a 500 is sent)")
        }
        Status::Default => doc = format!("Any other status. {doc}"),
    }
    let doc = doc_attr(&Some(doc));
    let fixed = matches!(r.status, Status::Code(_));
    if fixed && r.headers.is_empty() {
        return match &r.body {
            Some(body) => {
                let ty = response_body_ty(body);
                quote!(#doc #name(#ty),)
            }
            None => quote!(#doc #name,),
        };
    }
    let status = (!fixed).then(|| quote!(status: StatusCode,));
    let body = r.body.as_ref().map(|b| {
        let ty = response_body_ty(b);
        quote!(body: #ty,)
    });
    let headers = r.headers.iter().map(|h| {
        let name = ident(&h.ident);
        let ty = header_ty(h);
        let doc = format!(" `{}` response header.", h.wire);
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
        Status::Range(class) => quote!(rt::in_class(status, #class)),
        Status::Default => quote!(status),
    }
}

fn is_display(ty: &Ty, models: &Models) -> bool {
    match resolve(ty, models) {
        Ty::String | Ty::Bool | Ty::I32 | Ty::I64 | Ty::F32 | Ty::F64 => true,
        Ty::Named(name) => matches!(
            models.get(name).map(|m| &m.kind),
            Some(
                ModelKind::StringEnum { .. } | ModelKind::Const { .. } | ModelKind::IntEnum { .. }
            )
        ),
        _ => false,
    }
}

fn response_arm(r: &Response, models: &Models) -> TokenStream {
    let name = ident(&r.variant);
    let status = status_expr(r);
    let build = match &r.body {
        Some(BodyKind::Json(_)) => quote!(rt::json(#status, &body)),
        Some(BodyKind::Raw(media)) => quote!(rt::raw(#status, #media, body)),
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
        } else if matches!(resolve(&h.ty, models), Ty::Vec(item) if is_display(item, models)) {
            quote!(
                &v.iter()
                    .map(|x| x.to_string())
                    .collect::<Vec<_>>()
                    .join(",")
            )
        } else {
            quote!(&serde_json::to_string(v).unwrap_or_default())
        };
        if h.required {
            quote!({ let v = &#var; rt::set_header(&mut response, #wire, #value); })
        } else {
            quote!(if let Some(v) = &#var { rt::set_header(&mut response, #wire, #value); })
        }
    });
    if r.headers.is_empty() {
        return quote!(Self::#name { #status_bind #body_bind } => #build,);
    }
    quote! {
        Self::#name { #status_bind #body_bind #(#header_binds,)* } => {
            let mut response = #build;
            #(#sets)*
            response
        }
    }
}

fn group_trait(group: &str, ops: &[&Operation]) -> TokenStream {
    let name = ident(group);
    let methods = ops.iter().map(|op| {
        let method = ident(&op.method_name);
        let request = request_name(op);
        let response = response_name(op);
        let mut doc = format!("`{} {}`", op.http_method.to_uppercase(), op.path);
        if let Some(d) = &op.doc {
            doc = format!("{doc}\n\n{d}");
        }
        let doc = doc_attr(&Some(doc));
        let label = format!("{group}::{}", op.method_name);
        quote! {
            #doc
            ///
            /// Not overriding it answers `501 Not Implemented`.
            fn #method(&self, request: #request) -> impl Future<Output = Result<#response, Self::Error>> + Send {
                let _ = request;
                async { Err(rt::NotImplemented(#label).into()) }
            }
        }
    });
    let doc = format!(
        " Operations of `{}`. Override the methods you serve with plain `async fn`s; the\n rest answer `501 Not Implemented`.",
        group.trim_end_matches("Api")
    );
    quote! {
        #[doc = #doc]
        pub trait #name: Send + Sync + 'static {
            /// Returned for failures the spec does not describe (e.g. a database outage).
            /// [`rt::Error`] works out of the box and accepts any error via `?`.
            type Error: IntoResponse + Send + From<rt::NotImplemented>;

            #(#methods)*
        }
    }
}

fn router(api: &Api, groups: &IndexMap<&str, Vec<&Operation>>) -> TokenStream {
    let bounds = groups.keys().map(|g| ident(g));
    let mut by_path: IndexMap<&str, Vec<&Operation>> = IndexMap::new();
    for op in &api.operations {
        by_path.entry(op.path.as_str()).or_default().push(op);
    }
    let routes = by_path.iter().map(|(path, ops)| {
        let mut chain = TokenStream::new();
        for (i, op) in ops.iter().enumerate() {
            let method = format_ident!("{}", op.http_method);
            let handler = format_ident!("{}", snake(&op.type_prefix));
            if i == 0 {
                chain = quote!(axum::routing::#method(#handler::<S>));
            } else {
                chain = quote!(#chain.#method(#handler::<S>));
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
            S: #(#bounds)+*,
        {
            Router::new()
                #(#routes)*
                .with_state(service)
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
        (Ty::F32 | Ty::F64, v) if v.as_f64().is_some() => {
            let lit = Literal::f64_unsuffixed(v.as_f64().unwrap());
            quote!(#lit as _)
        }
        (Ty::Bool, serde_json::Value::Bool(b)) => quote!(#b),
        (Ty::String, serde_json::Value::String(s)) => quote!(String::from(#s)),
        _ => {
            let text = value.to_string();
            quote!(serde_json::from_str(#text).expect("default value from the spec"))
        }
    }
}

fn handler(op: &Operation, models: &Models) -> TokenStream {
    let handler = format_ident!("{}", snake(&op.type_prefix));
    let build = format_ident!("build_{}", snake(&op.type_prefix));
    let request = request_name(op);
    let group = ident(&op.group);
    let method = ident(&op.method_name);

    let has = |loc: ParamLocation| op.params.iter().any(|p| p.location == loc);
    let (uses_path, uses_query) = (has(ParamLocation::Path), has(ParamLocation::Query));
    let json_body = matches!(op.body.as_ref().map(|b| &b.kind), Some(BodyKind::Json(_)));
    let uses_headers = has(ParamLocation::Header) || json_body;
    let uses_body = op.body.is_some();

    let mut extractors = vec![quote!(State(service): State<Arc<S>>)];
    let mut build_args = Vec::new();
    let mut build_params = Vec::new();
    if uses_path {
        extractors
            .push(quote!(axum::extract::Path(path): axum::extract::Path<Vec<(String, String)>>));
        build_args.push(quote!(&path));
        build_params.push(quote!(__path: &[(String, String)]));
    }
    if uses_query {
        extractors.push(quote!(Query(query): Query<Vec<(String, String)>>));
        build_args.push(quote!(&query));
        build_params.push(quote!(__query: &[(String, String)]));
    }
    if uses_headers {
        extractors.push(quote!(headers: HeaderMap));
        build_args.push(quote!(&headers));
        build_params.push(quote!(__headers: &HeaderMap));
    }
    if uses_body {
        extractors.push(quote!(body: Bytes));
        build_args.push(quote!(body));
        build_params.push(quote!(__body: Bytes));
    }

    let parses = op.params.iter().map(|p| param_parse(p, models));
    let checks: Vec<TokenStream> = op
        .params
        .iter()
        .filter_map(|p| {
            let checks = constraint_checks(&p.ty, &p.constraints, models, &quote!(__errors));
            if checks.is_empty() {
                return None;
            }
            let name = ident(&p.ident);
            let wire = &p.wire;
            let body = quote!(let p = rt::Path::Root(#wire); #checks);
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
        BodyKind::Json(ty) => {
            let ty = ty_tokens(ty, &models_prefix());
            if b.required {
                quote!(let body = rt::json_body::<#ty>(__headers, &__body, true)?.expect("required body checked");)
            } else {
                quote!(let body = rt::json_body::<#ty>(__headers, &__body, false)?;)
            }
        }
        BodyKind::Raw(_) => quote!(let body = __body;),
    });
    let field_names = op.params.iter().map(|p| ident(&p.ident));
    let body_field = uses_body.then(|| quote!(body,));

    quote! {
        async fn #handler<S: #group>(#(#extractors),*) -> Response {
            let request = match #build(#(#build_args),*) {
                Ok(request) => request,
                Err(problem) => return problem.into_response(),
            };
            match <S as #group>::#method(&service, request).await {
                Ok(response) => response.into_response(),
                Err(error) => error.into_response(),
            }
        }

        fn #build(#(#build_params),*) -> Result<#request, rt::Problem> {
            #(#parses)*
            #check_block
            #body_parse
            Ok(#request { #(#field_names,)* #body_field })
        }
    }
}

fn param_parse(p: &Param, models: &Models) -> TokenStream {
    let name = ident(&p.ident);
    let wire = &p.wire;
    let (location, source) = match p.location {
        ParamLocation::Path => ("path", quote!(rt::first(__path, #wire))),
        ParamLocation::Query => ("query", quote!(rt::first(__query, #wire))),
        ParamLocation::Header => ("header", quote!(rt::header_value(__headers, #wire)?)),
    };
    let ty = ty_tokens(&p.ty, &models_prefix());
    let full_ty = param_ty(p);

    // Arrays: repeated keys (`?a=1&a=2`) or comma-separated (`?a=1,2`).
    if let Ty::Vec(item) = resolve(&p.ty, models) {
        let parse_fn = if is_stringish(item, models) {
            quote!(rt::parse_string)
        } else {
            quote!(rt::parse_scalar)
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
                    .map(|raw| #parse_fn(#location, #wire, raw))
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
    let parsed = quote!(#parse_fn::<#ty>(#location, #wire, raw)?);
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
