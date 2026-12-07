//! Business logic for Paymenter's admin API: yours to edit.
//!
//! Written once by `crabspec scaffold`; regenerating the API never touches these files.
//! See `AGENTS.md` in this directory. Invoices and invoice items are implemented (in memory);
//! the other resources still answer `501` from their scaffolded stubs.

use std::sync::{Arc, Mutex};
use crate::api::rt::AuthError;
use crate::api::server::Operation;
use crate::api::server::Security;

mod affiliates;
mod categories;
mod users;
mod orders;
mod products;
mod services;
mod credits;
mod invoices;
mod invoice_items;
mod store;
mod tickets;
mod ticket_messages;

/// The service: Paymenter keeps these in MySQL through Eloquent; this example keeps them in
/// memory.
#[derive(Default)]
pub struct App {
    store: Mutex<store::Store>,
}

/// The Axum router for the whole API, served by `app`.
pub fn router(app: App) -> axum::Router {
    crate::api::server::router(Arc::new(app))
}

/// Who is calling: secured operations receive it as `request.auth`.
#[derive(Debug, Clone)]
pub struct User {
    pub name: String,
}

/// Paymenter's admin API uses Sanctum personal access tokens (`{id}|{secret}`). A real port
/// would look the token up and compare its hash; this example knows one admin token.
pub const ADMIN_TOKEN: &str = "1|paymenter-admin-token";

impl Security for App {
    type Principal = User;

    /// `http`: a Sanctum token in `Authorization: Bearer ...`.
    async fn http(
        &self,
        _operation: Operation,
        token: &str,
        _required_scopes: &[&str],
    ) -> Result<User, AuthError> {
        if crate::api::rt::constant_time_eq(token.as_bytes(), ADMIN_TOKEN.as_bytes()) {
            Ok(User { name: "admin".into() })
        } else {
            Err(AuthError::Invalid)
        }
    }
}
