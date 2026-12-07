//! `crabspec scaffold`: the files you own. One `impl <Tag>Api for App` per tag with a stub
//! for every operation, an `impl Security` that rejects everything until written, and an
//! `AGENTS.md` that tells coding agents where business logic goes.
//!
//! These files carry no `@generated` marker: the CLI writes each one only if it doesn't
//! exist yet, and never overwrites it.

use indexmap::IndexMap;
use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::emit_models::doc_attr;
use crate::emit_server::{request_name, response_name, tag_modules};
use crate::ir::{Api, KeyLocation, Operation, SchemeKind};
use crate::naming::ident;

#[derive(Debug, Clone)]
pub struct ScaffoldOptions {
    /// Path to the generated API module from the scaffold's crate, e.g. `crate::api`.
    pub api_path: String,
}

/// A file the scaffold proposes, with the trait methods it must contain (so the CLI can list
/// what an existing file is missing after the spec changed).
#[derive(Debug)]
pub struct ScaffoldFile {
    pub path: String,
    pub contents: String,
    /// For a tag file: the trait it implements, and that trait's methods.
    pub trait_name: Option<String>,
    pub methods: Vec<String>,
}

/// A scaffold file before formatting.
pub struct ScaffoldTokens {
    pub path: String,
    pub tokens: TokenStream,
    pub trait_name: Option<String>,
    pub methods: Vec<String>,
}

pub fn has_security(api: &Api) -> bool {
    !api.security_schemes.is_empty() || api.operations.iter().any(|op| op.security.is_some())
}

/// Token-level files, formatted by the caller: `(path, tokens, methods)`.
pub fn files(api: &Api, options: &ScaffoldOptions) -> anyhow::Result<Vec<ScaffoldTokens>> {
    let api_path: syn::Path = syn::parse_str(&options.api_path)
        .map_err(|e| anyhow::anyhow!("--api `{}` is not a Rust path: {e}", options.api_path))?;
    let modules = tag_modules(api);
    let mut groups: IndexMap<&str, Vec<&Operation>> = IndexMap::new();
    for op in &api.operations {
        groups.entry(op.group.as_str()).or_default().push(op);
    }

    let mod_items = groups.keys().map(|group| {
        let module = format_ident!("{}", modules[group]);
        quote!(mod #module;)
    });
    let (security_imports, security) = if has_security(api) {
        security_impl(api, &api_path)
    } else {
        (quote!(), quote!())
    };
    let doc = format!(
        " Business logic for {}: yours to edit.\n\n Written once by `crabspec scaffold`; regenerating the API never touches these files.\n See `AGENTS.md` in this directory.",
        api.title
    );
    let doc: Vec<String> = doc.lines().map(str::to_string).collect();
    let mut out = vec![ScaffoldTokens {
        path: "mod.rs".to_string(),
        tokens: quote! {
            #(#![doc = #doc])*

            use std::sync::Arc;

            #security_imports

            #(#mod_items)*

            /// Your service. Put database pools, clients and configuration here.
            #[derive(Default)]
            pub struct App {}

            /// The Axum router for the whole API, served by `app`.
            pub fn router(app: App) -> axum::Router {
                #api_path::server::router(Arc::new(app))
            }

            #security
        },
        trait_name: None,
        methods: Vec::new(),
    }];

    for (group, ops) in &groups {
        let trait_name = ident(group);
        let methods = ops.iter().map(|op| {
            let method = ident(&op.method_name);
            let request = request_name(op);
            let request = if op.security.is_some() {
                quote!(#request<Self::Principal>)
            } else {
                quote!(#request)
            };
            let response = response_name(op);
            let mut doc = format!("`{} {}`", op.http_method.to_uppercase(), op.path);
            if let Some(d) = &op.doc {
                doc = format!("{doc}\n\n{d}");
            }
            doc.push_str("\n\nTODO: implement. Until then this answers `501 Not Implemented`.");
            let doc = doc_attr(&Some(doc));
            let label = format!("{group}::{}", op.method_name);
            quote! {
                #doc
                async fn #method(&self, request: #request) -> Result<#response, Self::Error> {
                    let _ = request;
                    Err(rt::NotImplemented(#label).into())
                }
            }
        });
        let doc = format!(
            " `{group}`: one method per operation. Keep the signatures; fill in the bodies."
        );
        let doc: Vec<String> = doc.lines().map(str::to_string).collect();
        out.push(ScaffoldTokens {
            path: format!("{}.rs", modules[group]),
            tokens: quote! {
                #(#![doc = #doc])*
                // Method docs quote the spec's own Markdown, wrapped any which way.
                #![allow(clippy::doc_lazy_continuation, clippy::doc_overindented_list_items)]

                use #api_path::rt;
                use #api_path::server::*;

                use super::App;

                impl #trait_name for App {
                    /// `?` works on any std error: it answers 500 without leaking details.
                    type Error = rt::Error;

                    #(#methods)*
                }
            },
            trait_name: Some(group.to_string()),
            methods: ops.iter().map(|op| op.method_name.clone()).collect(),
        });
    }
    Ok(out)
}

fn security_impl(api: &Api, api_path: &syn::Path) -> (TokenStream, TokenStream) {
    let methods: Vec<TokenStream> = api.security_schemes.iter().filter_map(|scheme| {
        let method = ident(&scheme.method);
        let (params, names) = match &scheme.kind {
            SchemeKind::Bearer => (quote!(token: &str), quote!(token)),
            SchemeKind::HttpOther { .. } => (quote!(credentials: &str), quote!(credentials)),
            SchemeKind::Basic => (quote!(username: &str, password: &str), quote!((username, password))),
            SchemeKind::ApiKey { .. } => (quote!(key: &str), quote!(key)),
            SchemeKind::Unsupported { .. } => return None,
        };
        let what = match &scheme.kind {
            SchemeKind::ApiKey { location, name } => {
                let place = match location {
                    KeyLocation::Header => "header",
                    KeyLocation::Query => "query parameter",
                    KeyLocation::Cookie => "cookie",
                };
                format!("the API key from the `{name}` {place}")
            }
            SchemeKind::Basic => "the username and password".to_string(),
            _ => "the token".to_string(),
        };
        let doc = format!(
            " `{}`: TODO: check {what} and `required_scopes`.\n\n Return the caller, `AuthError::Invalid` (401) or `AuthError::Forbidden` (403).\n Until written, it rejects every credential.",
            scheme.name
        );
        let doc: Vec<String> = doc.lines().map(str::to_string).collect();
        Some(quote! {
            #(#[doc = #doc])*
            async fn #method(
                &self,
                operation: Operation,
                #params,
                required_scopes: &[&str],
            ) -> Result<User, AuthError> {
                let _ = (operation, #names, required_scopes);
                Err(AuthError::Invalid)
            }
        })
    }).collect();
    // A spec whose requirements name only undeclared schemes leaves the trait without
    // methods: nothing to check, so nothing to import.
    let imports = (!methods.is_empty()).then(|| {
        quote! {
            use #api_path::rt::AuthError;
            use #api_path::server::Operation;
        }
    });
    let imports = quote! {
        #imports
        use #api_path::server::Security;
    };
    let body = quote! {
        /// Who is calling: secured operations receive it as `request.auth`.
        #[derive(Debug, Clone)]
        pub struct User {
            pub id: String,
        }

        impl Security for App {
            type Principal = User;

            #(#methods)*
        }
    };
    (imports, body)
}

/// The scaffold's `AGENTS.md` (no marker: it's yours) and `CLAUDE.md`.
pub fn agent_files(api: &Api, options: &ScaffoldOptions, command: &str) -> (String, String) {
    let api_path = &options.api_path;
    let security = if has_security(api) {
        "\n- `mod.rs` also implements `Security`: one method per scheme in the spec. Until you write them, every credential is rejected: operations that require authentication answer 401, while operations that also allow anonymous access still serve anonymous callers (`request.auth` is `None`). The `User` you return arrives in handlers as `request.auth`.\n"
    } else {
        "\n"
    };
    let agents = format!(
        "# {title}: business logic\n\n\
         The files here are yours: `crabspec scaffold` wrote them once and never overwrites them.\n\n\
         - The generated API lives in `{api_path}` (its own `AGENTS.md` explains it). Don't edit it; change the spec and regenerate instead.\n\
         - Each file here implements one `*Api` trait from `{api_path}::server`, one method per operation. Fill in the bodies and keep the signatures.\n\
         - Return a variant of the operation's `*Response` enum. Requests arrive parsed and checked against the constraints crabspec enforces (the generated API's `AGENTS.md` lists any it can't); business rules are yours.\n\
         - `App` in `mod.rs` is the service: add database pools, clients and configuration as its fields. `router(app)` builds the `axum::Router`.{security}\
         - After the spec changes, regenerate the API, then run `{command}` again: it creates files for new tags and lists methods missing from existing files. `cargo build` reports any signature that no longer matches.\n",
        title = crate::naming::one_line(&api.title, 120),
        command = crate::naming::markdown_command(command)
            .unwrap_or("crabspec scaffold <spec> -o <this directory>"),
    );
    (agents, "@AGENTS.md\n".to_string())
}
