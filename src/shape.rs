//! Names and Rust shapes of generated items, decided in one place.
//!
//! `emit_server`, `emit_models`, `scaffold` and the handler generators (`handler_gen`) all
//! name the same items: a request struct's field types, a response's constructor, a model
//! field's `Option` or `rt::Presence`. They read them from here so they can't disagree.

use proc_macro2::{Ident, TokenStream};
use quote::{format_ident, quote};

use crate::emit_models::ty_tokens;
use crate::ir::{BodyKind, Field, Operation, Param, RequestBody, Response, Status};
use crate::naming::{ident, snake};

/// `models::`, how the server module qualifies model names.
pub(crate) fn models_prefix() -> TokenStream {
    quote!(models::)
}

/// The trait method (and handler entry) for an operation; keywords become raw identifiers.
pub(crate) fn method_ident(op: &Operation) -> Ident {
    ident(&op.method_name)
}

pub(crate) fn request_name(op: &Operation) -> Ident {
    format_ident!("{}Request", op.type_prefix)
}

pub(crate) fn response_name(op: &Operation) -> Ident {
    format_ident!("{}Response", op.type_prefix)
}

/// A request field's type: `Option<T>` unless the parameter is required or has a default.
pub(crate) fn param_ty(p: &Param) -> TokenStream {
    let ty = ty_tokens(&p.ty, &models_prefix());
    if p.required || p.default.is_some() {
        ty
    } else {
        quote!(Option<#ty>)
    }
}

/// The request's `body` field type.
pub(crate) fn body_ty(body: &RequestBody) -> TokenStream {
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
        BodyKind::Text(_) if body.required => quote!(String),
        BodyKind::Text(_) => quote!(Option<String>),
    }
}

/// The name of a response's constructor, e.g. `ok`, `not_found`.
pub(crate) fn constructor_name(r: &Response) -> String {
    snake(&r.variant)
}

/// Whether the constructor takes the status code first (ranges and `default`).
pub(crate) fn constructor_takes_status(r: &Response) -> bool {
    !matches!(r.status, Status::Code(_))
}

/// How a model field holds its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldShape {
    /// Required and not nullable: `T`.
    Plain,
    /// Optional, or required but nullable: `Option<T>`.
    Option,
    /// Optional and nullable: `rt::Presence<T>` (missing, `null` and a value differ).
    Presence,
}

pub(crate) fn field_shape(f: &Field) -> FieldShape {
    match (f.required, f.nullable) {
        (true, false) => FieldShape::Plain,
        (true, true) | (false, false) => FieldShape::Option,
        (false, true) => FieldShape::Presence,
    }
}

/// `ty` wrapped as `shape` holds it.
pub(crate) fn shaped(shape: FieldShape, ty: TokenStream) -> TokenStream {
    match shape {
        FieldShape::Plain => ty,
        FieldShape::Option => quote!(Option<#ty>),
        FieldShape::Presence => quote!(rt::Presence<#ty>),
    }
}
