//! Business logic for Todos: yours to edit.
//!
//! Written once by `crabspec scaffold`; regenerating the API never touches these files.
//! See `AGENTS.md` in this directory.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use crate::api::models::Todo;

mod todos;

/// The service. A real app would hold a database pool here (or use Laravel's ORM).
#[derive(Default)]
pub struct App {
    store: Mutex<Store>,
}

#[derive(Default)]
struct Store {
    next_id: i64,
    todos: BTreeMap<i64, Todo>,
}

/// The Axum router for the whole API, served by `app`.
pub fn router(app: App) -> axum::Router {
    crate::api::server::router(Arc::new(app))
}
