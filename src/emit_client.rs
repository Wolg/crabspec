//! Emits `client/`: a typed async client that shares the server's request and response
//! types. `client/mod.rs` holds `Client` (with a credential setter per security scheme) and
//! the client runtime; `client/<tag>.rs` holds one `<Tag>Client` per tag with a method per
//! operation, named like the server's trait methods.

use std::collections::HashSet;

use indexmap::IndexMap;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::emit_models::{doc_attr, is_stringish, resolve, ty_tokens, wire_tokens};
use crate::emit_server::{is_display, tag_modules};
use crate::ir::*;
use crate::naming::{ident, unique};
use crate::shape::{method_ident, models_prefix, request_name, response_name};

/// The client's runtime, appended to `client/mod.rs`.
pub const RUNTIME: &str = include_str!("runtime/client.rs");

/// The client's form and multipart encoding, for APIs with such bodies.
pub const RUNTIME_FORMS: &str = include_str!("runtime/client_forms.rs");

/// The client's XML encoding and decoding, for APIs with XML bodies.
pub const RUNTIME_XML: &str = include_str!("runtime/client_xml.rs");

/// How the reqwest transport sends files from disk: streamed when the API has files, and
/// otherwise (when a stream body holds only bytes) at once.
pub const RUNTIME_STREAM: &str = include_str!("runtime/client_stream.rs");
pub const RUNTIME_STREAM_BUFFERED: &str = include_str!("runtime/client_stream_buffered.rs");

/// `(file name, tokens)`: `mod.rs` first (the runtime is appended to it by the caller), then
/// one file per tag.
///
/// With `client_only` there is no `server/` to share types with: each tag file also holds its
/// operations' request and response types, and nothing depends on axum (the `http` and `bytes`
/// crates instead; a raw response body is `Bytes`).
pub fn client_files(api: &Api, client_only: bool) -> Vec<(String, TokenStream)> {
    let mut groups: IndexMap<&str, Vec<&Operation>> = IndexMap::new();
    for op in &api.operations {
        groups.entry(op.group.as_str()).or_default().push(op);
    }
    let modules = tag_modules(api);

    // Method names on `Client`: the fixed ones, a setter per scheme, then an accessor per tag.
    let mut taken: HashSet<String> = [
        "new",
        "with_http",
        "with_transport",
        "with_max_response_size",
        "send",
        "open",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let schemes: Vec<&SecurityScheme> = api
        .security_schemes
        .iter()
        .filter(|s| !matches!(s.kind, SchemeKind::Unsupported { .. }))
        .collect();
    let mut setters = Vec::new();
    let mut fields = Vec::new();
    for scheme in &schemes {
        let field = ident(&scheme.method);
        let setter = format_ident!("{}", unique(&format!("with_{}", scheme.method), &mut taken));
        let mut doc = match &scheme.kind {
            SchemeKind::Bearer => format!(
                " Sends `Authorization: Bearer <token>` for operations that accept `{}`.",
                scheme.name
            ),
            SchemeKind::HttpOther { scheme: s } => format!(
                " Sends `Authorization: {s} <credentials>` for operations that accept `{}`.",
                scheme.name
            ),
            SchemeKind::Basic => format!(
                " Sends `Authorization: Basic ...` for operations that accept `{}`.",
                scheme.name
            ),
            SchemeKind::ApiKey { location, name } => {
                let place = match location {
                    KeyLocation::Header => "header",
                    KeyLocation::Query => "query parameter",
                    KeyLocation::Cookie => "cookie",
                };
                format!(
                    " Sends the key as the `{name}` {place} for operations that accept `{}`.",
                    scheme.name
                )
            }
            SchemeKind::Unsupported { .. } => unreachable!("filtered out above"),
        };
        if let Some(d) = &scheme.doc {
            doc = format!("{doc}\n\n{d}");
        }
        let doc = doc_attr(&Some(doc));
        fields.push(quote!(#field: Option<String>,));
        setters.push(if matches!(scheme.kind, SchemeKind::Basic) {
            quote! {
                #doc
                pub fn #setter(mut self, username: &str, password: &str) -> Self {
                    self.credentials.#field = Some(basic(username, password));
                    self
                }
            }
        } else {
            quote! {
                #doc
                pub fn #setter(mut self, credential: impl Into<String>) -> Self {
                    self.credentials.#field = Some(credential.into());
                    self
                }
            }
        });
    }

    let mut struct_names: HashSet<String> = HashSet::new();
    let mut tags = Vec::new();
    for (group, ops) in &groups {
        let base = group
            .strip_suffix("Api")
            .filter(|b| !b.is_empty())
            .unwrap_or(group);
        let name = format_ident!("{}", unique(&format!("{base}Client"), &mut struct_names));
        let accessor = format_ident!("{}", unique(&modules[group], &mut taken));
        tags.push((*group, name, accessor, ops));
    }

    let module_items = tags.iter().map(|(group, ..)| {
        let module = format_ident!("{}", modules[group]);
        quote! {
            mod #module;
            pub use #module::*;
        }
    });
    let accessors = tags.iter().map(|(group, name, accessor, _)| {
        let doc = format!(" The operations of `{group}`.");
        quote! {
            #[doc = #doc]
            pub fn #accessor(&self) -> #name<'_, T> {
                #name { client: self }
            }
        }
    });
    let title = crate::naming::one_line(&api.title, 120);
    let example = match tags.first() {
        Some((_, _, accessor, ops)) => format!(
            "\nlet response = client.{accessor}().{}({} {{ .. }}).await?;",
            method_ident(ops[0]),
            request_name(ops[0])
        ),
        None => String::new(),
    };
    let client_doc = doc_attr(&Some(format!(
        "A client for {title}.\n\n```ignore\nlet client = Client::new(\"https://api.example.com\");{example}\n```"
    )));
    let imports = if client_only {
        quote! {
            use bytes::Bytes;
            use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
            use serde::Serialize;
            use serde::de::DeserializeOwned;

            use super::{models, rt};
        }
    } else {
        quote! {
            use axum::body::{Body, Bytes};
            use axum::http::{self, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
            use serde::Serialize;
            use serde::de::DeserializeOwned;

            use super::server::*;
            use super::{models, rt};
        }
    };
    let mut files = vec![(
        "mod.rs".to_string(),
        quote! {
            //! A typed client for the API: [`Client`], with one method per operation, grouped
            //! by tag like the server. It sends the server's `*Request` types and returns its
            //! `*Response` enums.
            #![allow(unused_imports)]

            use std::future::Future;

            #imports

            #(#module_items)*

            /// Credentials set with the `with_*` methods, one per security scheme.
            #[derive(Clone, Default)]
            struct Credentials {
                #(#fields)*
            }

            #client_doc
            #[derive(Clone)]
            pub struct Client<T = ReqwestTransport> {
                transport: T,
                base_url: String,
                credentials: Credentials,
                max_response_size: usize,
            }

            impl Client {
                /// A client for the API at `base_url` (e.g. `https://api.example.com/v1`).
                ///
                /// Its `reqwest::Client` follows no redirects and sends no `Referer`: a
                /// redirect to another host would otherwise carry API-key headers there, and
                /// a `Referer` the query (with any query API key).
                ///
                /// The methods are `async` and need a tokio runtime (reqwest runs on tokio).
                pub fn new(base_url: impl Into<String>) -> Self {
                    let http = reqwest::Client::builder()
                        .redirect(reqwest::redirect::Policy::none())
                        .referer(false)
                        .build()
                        .expect("a reqwest client with no redirects builds");
                    Self::with_http(http, base_url)
                }

                /// A client that sends its requests with `http` (timeouts, proxies, TLS settings).
                ///
                /// Its redirect and `Referer` settings are yours: with reqwest's defaults, a
                /// redirect to another host keeps API-key headers (only `Authorization` and
                /// `Cookie` are dropped), and `Referer` carries query API keys.
                pub fn with_http(http: reqwest::Client, base_url: impl Into<String>) -> Self {
                    Self::with_transport(ReqwestTransport(http), base_url)
                }
            }

            impl<T: Transport> Client<T> {
                /// A client that sends its requests with `transport`.
                pub fn with_transport(transport: T, base_url: impl Into<String>) -> Self {
                    let base_url = base_url.into().trim_end_matches('/').to_string();
                    Client {
                        transport,
                        base_url,
                        credentials: Credentials::default(),
                        max_response_size: DEFAULT_MAX_RESPONSE_SIZE,
                    }
                }

                /// The most bytes a response body may have, error bodies included (default
                /// [`DEFAULT_MAX_RESPONSE_SIZE`], 32 MiB). A longer one fails the call with
                /// [`ClientError::ResponseTooLarge`]; [`ReqwestTransport`] stops reading as
                /// soon as the limit is passed. Other transports get it as a [`ResponseLimit`]
                /// request extension.
                pub fn with_max_response_size(mut self, bytes: usize) -> Self {
                    self.max_response_size = bytes;
                    self
                }

                #(#setters)*
                #(#accessors)*

                /// Sends `call` and reads its response as server-sent events.
                async fn open(&self, call: Call) -> Result<EventStream, ClientError> {
                    let limit = ResponseLimit(self.max_response_size);
                    let response = match call.into_request(&self.base_url)? {
                        Outgoing::Whole(mut request) => {
                            request.extensions_mut().insert(limit);
                            self.transport.open(request).await?
                        }
                        Outgoing::Stream(mut request) => {
                            request.extensions_mut().insert(limit);
                            self.transport.open_stream(request).await?
                        }
                    };
                    open_events(response, self.max_response_size).await
                }

                async fn send(&self, call: Call) -> Result<http::Response<Bytes>, ClientError> {
                    let limit = self.max_response_size;
                    // Files from disk (`Upload::from_path`) are streamed.
                    let response = match call.into_request(&self.base_url)? {
                        Outgoing::Whole(mut request) => {
                            request.extensions_mut().insert(ResponseLimit(limit));
                            self.transport.send(request).await?
                        }
                        Outgoing::Stream(mut request) => {
                            request.extensions_mut().insert(ResponseLimit(limit));
                            self.transport.send_stream(request).await?
                        }
                    };
                    if response.body().len() > limit {
                        return Err(ClientError::ResponseTooLarge { status: response.status(), limit });
                    }
                    Ok(response)
                }
            }
        },
    )];
    for (group, name, _, ops) in &tags {
        let mut names: HashSet<String> =
            ops.iter().map(|op| method_ident(op).to_string()).collect();
        let methods: Vec<TokenStream> = ops
            .iter()
            .map(|op| operation(op, &api.models, &schemes, &mut names))
            .collect();
        let types = ops
            .iter()
            .filter(|_| client_only)
            .map(|op| crate::emit_server::op_types(op, &quote!(Bytes)));
        let doc = if client_only {
            format!(" `{group}`: request and response types, and the client.")
        } else {
            format!(" `{group}`: the client side.")
        };
        let struct_doc = format!(" The operations of `{group}`, from [`Client`].");
        files.push((
            format!("{}.rs", modules[group]),
            quote! {
                #![doc = #doc]
                #![allow(unused_imports)]

                use super::*;

                #(#types)*

                #[doc = #struct_doc]
                pub struct #name<'a, T = ReqwestTransport> {
                    pub(super) client: &'a Client<T>,
                }

                impl<T: Transport> #name<'_, T> {
                    #(#methods)*
                }
            },
        ));
    }
    files
}

/// `value` as passed to a `Call` method: typed formats go through `rt::Ser`.
fn arg(ty: &Ty, models: &Models, value: TokenStream) -> TokenStream {
    match wire_tokens(ty, models) {
        Some(wire) => quote!(&rt::Ser::<#wire>::new(#value)),
        None => value,
    }
}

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

fn operation(
    op: &Operation,
    models: &Models,
    schemes: &[&SecurityScheme],
    taken: &mut HashSet<String>,
) -> TokenStream {
    let method = method_ident(op);
    let request = request_name(op);
    let response = response_name(op);
    let http_method = format_ident!("{}", op.http_method.to_uppercase());
    let path = &op.path;
    let mut doc = format!("`{} {}`", op.http_method.to_uppercase(), op.path);
    if let Some(d) = &op.doc {
        doc = format!("{doc}\n\n{d}");
    }
    let doc = doc_attr(&Some(doc));

    // Fields are read through `request.`: a parameter named `call` or `response` can't
    // shadow the method's own locals.
    let unused = (op.params.is_empty() && op.body.is_none()).then(|| quote!(let _ = request;));
    let params = op.params.iter().map(|p| {
        let name = ident(&p.ident);
        let wire = &p.wire;
        let always = p.required || p.default.is_some();
        let value = arg(
            &p.ty,
            models,
            if always {
                quote!(&request.#name)
            } else {
                quote!(v)
            },
        );
        let call = match p.location {
            ParamLocation::Path => quote!(call.path(#wire, #value)?;),
            ParamLocation::Query if is_query_object(p, models) => {
                let style = if p.deep_object {
                    quote!(QueryStyle::Deep)
                } else if p.explode {
                    quote!(QueryStyle::Exploded)
                } else {
                    quote!(QueryStyle::Flat)
                };
                quote!(call.query_object(#wire, #value, #style)?;)
            }
            ParamLocation::Query => {
                let explode = p.explode;
                quote!(call.query(#wire, #value, #explode)?;)
            }
            ParamLocation::Header => quote!(call.header(#wire, #value)?;),
            ParamLocation::Cookie => quote!(call.cookie(#wire, #value)?;),
        };
        if always {
            call
        } else {
            quote!(if let Some(v) = &request.#name { #call })
        }
    });
    let body = op.body.as_ref().map(|b| match &b.kind {
        BodyKind::Json(ty) => {
            // JSON when the operation takes it, else a form, else multipart.
            let encode = if b.media.json {
                "json"
            } else if b.media.form {
                "form"
            } else if b.media.multipart {
                "multipart"
            } else {
                "xml"
            };
            let encode_ident = format_ident!("{}", encode);
            // XML in the media type the spec names, with the names of its `xml` objects.
            let (statics, media) = if encode == "xml" {
                let media = b.xml_media.clone().unwrap_or_else(|| "application/xml".into());
                let (statics, root) = crate::emit_server::xml_shapes(ty, &b.xml, models);
                let root_name = crate::emit_server::xml_root(ty, &b.xml, models);
                (statics, quote!(, &#root, #root_name, #media))
            } else {
                (quote!(), quote!())
            };
            if b.required {
                let value = arg(ty, models, quote!(&request.body));
                quote!({ #statics call.#encode_ident(#value #media)?; })
            } else {
                let value = arg(ty, models, quote!(body));
                quote!(if let Some(body) = &request.body { #statics call.#encode_ident(#value #media)?; })
            }
        }
        BodyKind::Raw(media) => quote!(call.raw(request.body, #media);),
        BodyKind::Text(medias) => {
            // The first concrete media type; for only `text/*`, plain text.
            let media = medias
                .iter()
                .find(|m| !m.split(';').next().unwrap_or_default().trim().ends_with("/*"))
                .cloned()
                .unwrap_or_else(|| "text/plain; charset=utf-8".into());
            if b.required {
                quote!(call.raw(request.body.into(), #media);)
            } else {
                quote!(if let Some(body) = request.body { call.raw(body.into(), #media); })
            }
        }
    });
    let auth = auth(op, schemes);
    let arms = response_arms(op, models);
    // Responses only in XML: ask for it.
    let accept_xml = op
        .responses
        .iter()
        .find(|r| !r.json && r.xml_media.is_some())
        .and_then(|r| r.xml_media.clone())
        .map(|media| quote!(call.accept_xml(#media);));
    let mutable =
        (!op.params.is_empty() || op.body.is_some() || !auth.is_empty() || accept_xml.is_some())
            .then(|| quote!(mut));
    let params: Vec<TokenStream> = params.collect();
    // An operation that answers with server-sent events also gets `<method>_events`, which
    // reads them as they arrive.
    let events = op
        .responses
        .iter()
        .any(|r| {
            matches!(&r.body, Some(BodyKind::Raw(media)) if crate::is_event_stream(media))
                && matches!(r.status, Status::Code(200..=299) | Status::Range(2))
        })
        .then(|| {
            // The events' data type, when every successful event stream gives the same one
            // (OpenAPI 3.2 `itemSchema`).
            let typed: Vec<&Ty> = op
                .responses
                .iter()
                // `default` may cover a 2xx too.
                .filter(|r| matches!(&r.body, Some(BodyKind::Raw(media)) if crate::is_event_stream(media)) && matches!(r.status, Status::Code(200..=299) | Status::Range(2) | Status::Default))
                .map(|r| r.event_data.as_ref())
                .collect::<Option<Vec<&Ty>>>()
                .unwrap_or_default();
            // Typed formats (`--format-types`) read through `rt::Wire`: those events stay untyped.
            let data = typed
                .first()
                .filter(|first| typed.iter().all(|t| t == *first) && wire_tokens(first, models).is_none())
                .map(|t| ty_tokens(t, &models_prefix()));
            let (returns, wrap) = match &data {
                Some(data) => (quote!(TypedEvents<#data>), quote!(.map(TypedEvents::new))),
                None => (quote!(EventStream), quote!()),
            };
            // `list_events` may be another operation's method: then `list_events2`.
            let events = format_ident!("{}", unique(&format!("{method}_events"), taken));
            let doc = doc_attr(&Some(format!(
                "`{} {}`, read as server-sent events as they arrive. A status other than 2xx is a [`ClientError::UnexpectedStatus`].",
                op.http_method.to_uppercase(),
                op.path
            )));
            quote! {
                #doc
                pub async fn #events(&self, request: #request) -> Result<#returns, ClientError> {
                    #unused
                    let mut call = Call::new(Method::#http_method, #path);
                    #(#params)*
                    #body
                    #auth
                    call.raw_header("accept", "text/event-stream")?;
                    self.client.open(call).await #wrap
                }
            }
        });
    quote! {
        #doc
        pub async fn #method(&self, request: #request) -> Result<#response, ClientError> {
            #unused
            let #mutable call = Call::new(Method::#http_method, #path);
            #(#params)*
            #body
            #auth
            #accept_xml
            let response = self.client.send(call).await?;
            #arms
        }

        #events
    }
}

/// Credentials for the first of the operation's alternatives whose schemes all have one set.
/// With none set, the request goes without (the server decides).
fn auth(op: &Operation, schemes: &[&SecurityScheme]) -> TokenStream {
    let Some(security) = &op.security else {
        return quote!();
    };
    let usable: Vec<Vec<&SecurityScheme>> = security
        .alternatives
        .iter()
        .filter_map(|r| {
            r.schemes
                .iter()
                .map(|(name, _)| schemes.iter().find(|s| &s.name == name).copied())
                .collect::<Option<Vec<_>>>()
        })
        .filter(|r| !r.is_empty())
        .collect();
    let count = usable.len();
    let alternatives = usable.iter().enumerate().map(|(n, requirement)| {
        let credentials: Vec<_> = (0..requirement.len())
            .map(|i| format_ident!("c{i}"))
            .collect();
        let fields = requirement.iter().map(|s| {
            let field = ident(&s.method);
            quote!(&self.client.credentials.#field)
        });
        let applies = requirement.iter().zip(&credentials).map(|(s, c)| {
            let authorization = |scheme: &str| {
                let text = format!("{} {{{c}}}", scheme.replace('{', "{{").replace('}', "}}"));
                quote!(call.raw_header("authorization", &format!(#text))?;)
            };
            match &s.kind {
                SchemeKind::Bearer => authorization("Bearer"),
                SchemeKind::Basic => authorization("Basic"),
                SchemeKind::HttpOther { scheme } => authorization(scheme),
                SchemeKind::ApiKey { location, name } => match location {
                    KeyLocation::Header => quote!(call.raw_header(#name, #c)?;),
                    KeyLocation::Query => quote!(call.raw_query(#name, #c);),
                    KeyLocation::Cookie => quote!(call.raw_cookie(#name, #c)?;),
                },
                SchemeKind::Unsupported { .. } => unreachable!("filtered out"),
            }
        });
        let brk = (count > 1 && n + 1 < count).then(|| quote!(break 'auth;));
        let pattern = if credentials.len() == 1 {
            quote!(Some(#(#credentials)*))
        } else {
            quote!((#(Some(#credentials)),*))
        };
        let fields = if credentials.len() == 1 {
            quote!(#(#fields)*)
        } else {
            quote!((#(#fields),*))
        };
        quote! {
            if let #pattern = #fields {
                #(#applies)*
                #brk
            }
        }
    });
    match count {
        0 => quote!(),
        1 => quote!(#(#alternatives)*),
        _ => quote!('auth: { #(#alternatives)* }),
    }
}

/// `match` on the status: exact codes, then ranges, then `default` (or an error).
fn response_arms(op: &Operation, models: &Models) -> TokenStream {
    let response = response_name(op);
    let mut ordered: Vec<&Response> = op
        .responses
        .iter()
        .filter(|r| matches!(r.status, Status::Code(_)))
        .collect();
    ordered.extend(
        op.responses
            .iter()
            .filter(|r| matches!(r.status, Status::Range(_))),
    );
    let default = op.responses.iter().find(|r| r.status == Status::Default);
    let mut arms: Vec<TokenStream> = ordered
        .iter()
        .map(|r| {
            let pattern = match r.status {
                Status::Code(code) => {
                    let code = proc_macro2::Literal::u16_unsuffixed(code);
                    quote!(#code)
                }
                Status::Range(class) => {
                    let low = proc_macro2::Literal::u16_unsuffixed(class * 100);
                    let high = proc_macro2::Literal::u16_unsuffixed(class * 100 + 99);
                    quote!(#low..=#high)
                }
                Status::Default => unreachable!(),
            };
            let value = variant_value(&response, r, models);
            quote!(#pattern => Ok(#value),)
        })
        .collect();
    let fallback = match default {
        Some(r) => {
            let value = variant_value(&response, r, models);
            quote!(Ok(#value))
        }
        None => quote!(unexpected(response)),
    };
    if arms.is_empty() {
        return fallback;
    }
    arms.push(quote!(_ => #fallback,));
    quote! {
        match response.status().as_u16() {
            #(#arms)*
        }
    }
}

fn variant_value(response: &proc_macro2::Ident, r: &Response, models: &Models) -> TokenStream {
    let variant = ident(&r.variant);
    let body = r.body.as_ref().map(|b| match b {
        BodyKind::Json(ty) => match wire_tokens(ty, models) {
            Some(wire) if r.xml_media.is_some() => {
                let (statics, root) = crate::emit_server::xml_shapes(ty, &r.xml, models);
                quote!({ #statics json_or_xml::<rt::De<#wire>>(&response, &#root)?.0 })
            }
            Some(wire) => quote!(json::<rt::De<#wire>>(&response)?.0),
            // In XML or JSON, as the response's `Content-Type` says.
            None if r.xml_media.is_some() => {
                let (statics, root) = crate::emit_server::xml_shapes(ty, &r.xml, models);
                let ty = ty_tokens(ty, &models_prefix());
                quote!({ #statics json_or_xml::<#ty>(&response, &#root)? })
            }
            None => {
                let ty = ty_tokens(ty, &models_prefix());
                quote!(json::<#ty>(&response)?)
            }
        },
        BodyKind::Raw(_) => quote!(raw(&response)),
        BodyKind::Text(_) => quote!(text_body(&response)?),
    });
    let fixed = matches!(r.status, Status::Code(_));
    if fixed && r.headers.is_empty() {
        return match body {
            Some(body) => quote!(#response::#variant(#body)),
            None => quote!(#response::#variant),
        };
    }
    let status = (!fixed).then(|| quote!(status: response.status(),));
    let body = body.map(|b| quote!(body: #b,));
    let headers = r.headers.iter().map(|h| {
        let name = ident(&h.ident);
        let wire = &h.wire;
        let value = header_value(&h.ty, wire, models);
        if h.wire == "content-type" {
            // The handler's runtime media type; a server may leave it out.
            quote!(#name: #value.unwrap_or_default(),)
        } else if h.required {
            quote!(#name: required(&response, #value, #wire)?,)
        } else {
            quote!(#name: #value,)
        }
    });
    quote!(#response::#variant { #status #body #(#headers)* })
}

/// A response header as `Option<T>`, read the way the server writes it.
fn header_value(ty: &Ty, wire: &str, models: &Models) -> TokenStream {
    if let Ty::Vec(item) = resolve(ty, models)
        && (is_display(item, models) || matches!(resolve(item, models), Ty::Format(_)))
    {
        let stringish = is_stringish(item, models);
        return match wire_tokens(item, models) {
            Some(w) => quote!(header_list::<rt::De<#w>>(&response, #wire, #stringish)?
                .map(|v| v.into_iter().map(|x| x.0).collect())),
            None => {
                let item = ty_tokens(item, &models_prefix());
                quote!(header_list::<#item>(&response, #wire, #stringish)?)
            }
        };
    }
    let stringish = is_stringish(ty, models);
    match wire_tokens(ty, models) {
        Some(w) => quote!(header::<rt::De<#w>>(&response, #wire, #stringish)?.map(|v| v.0)),
        None => {
            let ty = ty_tokens(ty, &models_prefix());
            quote!(header::<#ty>(&response, #wire, #stringish)?)
        }
    }
}
