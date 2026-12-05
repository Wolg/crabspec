//! Security schemes end to end: every scheme type in `openapi.yaml`, checked by a toy
//! credential store. Real services would verify JWTs, sessions or hashed keys here.
//!
//! Regenerate the `api` module with:
//!
//! ```sh
//! crabspec generate openapi.yaml -o src/api --module
//! ```

pub mod api;

use std::sync::Arc;

use api::models::Caller;
use api::rt::{self, AuthError, Error};
use api::server::*;

/// Who is calling. Every secured operation receives it as `request.auth`.
#[derive(Debug, Clone)]
pub struct User {
    pub name: String,
    pub scopes: Vec<String>,
}

fn user(name: &str, scopes: &[&str]) -> User {
    User { name: name.into(), scopes: scopes.iter().map(|s| s.to_string()).collect() }
}

pub struct Service;

/// Checks one bearer/OAuth2 token against the toy store, enforcing `required_scopes`.
fn check_token(token: &str, required_scopes: &[&str]) -> Result<User, AuthError> {
    let found = match token {
        "alice-token" => user("alice", &["read"]),
        "bob-token" => user("bob", &[]),
        "admin-token" => user("admin", &["admin:read"]),
        _ => return Err(AuthError::Invalid),
    };
    if rt::has_scopes(required_scopes, &found.scopes) { Ok(found) } else { Err(AuthError::Forbidden) }
}

fn check_key(key: &str) -> Result<User, AuthError> {
    // Compare secrets in constant time.
    if rt::constant_time_eq(key.as_bytes(), b"key-123") { Ok(user("key-holder", &[])) } else { Err(AuthError::Invalid) }
}

impl Security for Service {
    type Principal = User;

    async fn bearer_auth(&self, _operation: Operation, token: &str, required_scopes: &[&str]) -> Result<User, AuthError> {
        check_token(token, required_scopes)
    }

    async fn basic_auth(&self, _operation: Operation, username: &str, password: &str, _required_scopes: &[&str]) -> Result<User, AuthError> {
        if username == "partner" && rt::constant_time_eq(password.as_bytes(), b"s3cret") {
            Ok(user("partner", &[]))
        } else {
            Err(AuthError::Invalid)
        }
    }

    async fn api_key_header(&self, _operation: Operation, key: &str, _required_scopes: &[&str]) -> Result<User, AuthError> {
        check_key(key)
    }

    async fn api_key_query(&self, _operation: Operation, key: &str, _required_scopes: &[&str]) -> Result<User, AuthError> {
        check_key(key)
    }

    async fn session_cookie(&self, _operation: Operation, key: &str, _required_scopes: &[&str]) -> Result<User, AuthError> {
        match key {
            "session-abc" => Ok(user("cookie-user", &[])),
            _ => Err(AuthError::Invalid),
        }
    }

    async fn oauth2(&self, _operation: Operation, token: &str, required_scopes: &[&str]) -> Result<User, AuthError> {
        check_token(token, required_scopes)
    }
}

fn caller(user: &User) -> Caller {
    Caller { name: user.name.clone() }
}

impl DefaultApi for Service {
    type Error = Error;

    async fn health(&self, _request: HealthRequest) -> Result<HealthResponse, Error> {
        Ok(HealthResponse::NoContent)
    }

    async fn me(&self, request: MeRequest<User>) -> Result<MeResponse, Error> {
        Ok(MeResponse::Ok(caller(&request.auth)))
    }

    async fn feed(&self, request: FeedRequest<User>) -> Result<FeedResponse, Error> {
        let name = request.auth.map(|u| u.name).unwrap_or_else(|| "anonymous".into());
        Ok(FeedResponse::Ok(Caller { name }))
    }

    async fn upload(&self, request: UploadRequest<User>) -> Result<UploadResponse, Error> {
        Ok(UploadResponse::Ok(caller(&request.auth)))
    }

    async fn partner(&self, request: PartnerRequest<User>) -> Result<PartnerResponse, Error> {
        Ok(PartnerResponse::Ok(caller(&request.auth)))
    }

    async fn combo(&self, request: ComboRequest<User>) -> Result<ComboResponse, Error> {
        let name = request.auth.map(|u| u.name).unwrap_or_else(|| "anonymous".into());
        Ok(ComboResponse::Ok(Caller { name }))
    }

    // `admin_stats` and `tls_only` are left to the generated 501 default: authentication
    // still runs first, so callers get 401/403 before they ever see the 501.
}

pub fn app() -> axum::Router {
    router(Arc::new(Service))
}
