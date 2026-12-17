//! Security schemes end to end: every scheme type in `openapi.yaml`, checked by a toy
//! credential store. Real services would verify JWTs, sessions or hashed keys here.
//!
//! It is also the example the [tutorial](../../docs/tutorial.md) walks through: a merge-patch
//! `PATCH /profile` (`rt::Presence`), errors rendered in the API's own shape ([`ApiProblems`]) and
//! declared in the spec so the generated client decodes them, and the recipes of
//! [docs/recipes.md](../../docs/recipes.md) ([`docs`], [`observability`], [`transport`]).
//!
//! Regenerate the `api` module with:
//!
//! ```sh
//! crabspec generate openapi.yaml -o src/api --module --client
//! ```

pub mod api;
pub mod docs;
pub mod observability;
pub mod transport;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use api::models::{ApiError, Caller, FieldError, Profile, ProfilePatch};
use api::rt::{self, AuthError, Ctx, Error, NotImplemented, Presence, Problem, ProblemKind};
use api::server::*;
use axum::response::{IntoResponse, Response};

/// Who is calling. Every secured operation receives it as `ctx.auth`.
#[derive(Debug, Clone)]
pub struct User {
    pub name: String,
    pub scopes: Vec<String>,
}

fn user(name: &str, scopes: &[&str]) -> User {
    User { name: name.into(), scopes: scopes.iter().map(|s| s.to_string()).collect() }
}

/// The service. Profiles live in memory, keyed by the caller's name.
#[derive(Default)]
pub struct Service {
    profiles: Mutex<HashMap<String, Profile>>,
}

impl Service {
    fn profile(&self, name: &str) -> Profile {
        let profiles = self.profiles.lock().unwrap();
        profiles.get(name).cloned().unwrap_or_else(|| empty_profile(name))
    }
}

fn empty_profile(name: &str) -> Profile {
    Profile { name: name.into(), nickname: None, bio: None }
}

/// Applies one merge-patch field: a missing key keeps the value, `null` clears it.
fn apply(field: &mut Option<String>, patch: Presence<String>) {
    match patch {
        Presence::Absent => {}
        Presence::Null => *field = None,
        Presence::Value(value) => *field = Some(value),
    }
}

/// Renders every request crabspec rejects (bad JSON, failed validation, failed authentication)
/// as the spec's `ApiError`, so the `400`, `401` and `422` responses declared in `openapi.yaml`
/// are what the server really sends, and the generated client decodes them.
///
/// A `401` keeps its `WWW-Authenticate` challenge: crabspec adds it to the rendered response.
pub struct ApiProblems;

impl rt::ProblemRenderer for ApiProblems {
    fn render(&self, problem: Problem) -> Response {
        let code = match problem.kind {
            ProblemKind::Unauthenticated => "unauthenticated",
            ProblemKind::Forbidden => "forbidden",
            ProblemKind::MissingParameter | ProblemKind::MalformedParameter | ProblemKind::InvalidParameters => "invalid_parameter",
            ProblemKind::MissingBody | ProblemKind::MalformedBody => "malformed_body",
            ProblemKind::BodyMismatch | ProblemKind::InvalidBody => "invalid_body",
            ProblemKind::UnsupportedMediaType => "unsupported_media_type",
            ProblemKind::BodyTooLarge => "body_too_large",
            _ => "bad_request",
        };
        let fields: Vec<FieldError> = problem.errors.into_iter().map(|e| FieldError { path: e.path, message: e.message }).collect();
        let body = ApiError { code: code.into(), message: problem.title, fields: (!fields.is_empty()).then_some(fields) };
        (problem.status, axum::Json(body)).into_response()
    }
}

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

    async fn health(&self, _ctx: Ctx, _request: HealthRequest) -> Result<HealthResponse, Error> {
        Ok(HealthResponse::no_content())
    }

    async fn me(&self, ctx: Ctx<User>, _request: MeRequest) -> Result<MeResponse, Error> {
        Ok(MeResponse::ok(caller(&ctx.auth)))
    }

    async fn feed(&self, ctx: Ctx<Option<User>>, _request: FeedRequest) -> Result<FeedResponse, Error> {
        let name = ctx.auth.map(|u| u.name).unwrap_or_else(|| "anonymous".into());
        Ok(FeedResponse::ok(Caller { name }))
    }

    async fn upload(&self, ctx: Ctx<User>, _request: UploadRequest) -> Result<UploadResponse, Error> {
        Ok(UploadResponse::ok(caller(&ctx.auth)))
    }

    async fn partner(&self, ctx: Ctx<User>, _request: PartnerRequest) -> Result<PartnerResponse, Error> {
        Ok(PartnerResponse::ok(caller(&ctx.auth)))
    }

    async fn combo(&self, ctx: Ctx<Option<User>>, _request: ComboRequest) -> Result<ComboResponse, Error> {
        let name = ctx.auth.map(|u| u.name).unwrap_or_else(|| "anonymous".into());
        Ok(ComboResponse::ok(Caller { name }))
    }

    // Not served yet. Authentication still runs first, so callers get 401/403 before the 501.
    async fn admin_stats(&self, _ctx: Ctx<User>, _request: AdminStatsRequest) -> Result<AdminStatsResponse, Error> {
        Err(NotImplemented("admin_stats").into())
    }

    async fn tls_only(&self, _ctx: Ctx<User>, _request: TlsOnlyRequest) -> Result<TlsOnlyResponse, Error> {
        Err(NotImplemented("tls_only").into())
    }

    async fn self_(&self, _ctx: Ctx<User>, _request: SelfRequest) -> Result<SelfResponse, Error> {
        Err(NotImplemented("self").into())
    }

    async fn authenticate_feed(&self, _ctx: Ctx<User>, _request: AuthenticateFeedRequest) -> Result<AuthenticateFeedResponse, Error> {
        Err(NotImplemented("authenticate_feed").into())
    }

    async fn build_me(&self, _ctx: Ctx<User>, _request: BuildMeRequest) -> Result<BuildMeResponse, Error> {
        Err(NotImplemented("build_me").into())
    }

    async fn partial_undeclared(&self, _ctx: Ctx<Option<User>>, _request: PartialUndeclaredRequest) -> Result<PartialUndeclaredResponse, Error> {
        Err(NotImplemented("partial_undeclared").into())
    }

    async fn cookie_optional(&self, _ctx: Ctx<Option<User>>, _request: CookieOptionalRequest) -> Result<CookieOptionalResponse, Error> {
        Err(NotImplemented("cookie_optional").into())
    }

    async fn get_profile(&self, ctx: Ctx<User>, _request: GetProfileRequest) -> Result<GetProfileResponse, Error> {
        Ok(GetProfileResponse::ok(self.profile(&ctx.auth.name)))
    }

    async fn update_profile(&self, ctx: Ctx<User>, request: UpdateProfileRequest) -> Result<UpdateProfileResponse, Error> {
        // The body was parsed and validated (`minLength`, `maxLength`, no unknown keys) before
        // this runs; a bad one never gets here and is answered `422` by `ApiProblems`.
        let ProfilePatch { nickname, bio } = request.body;
        let mut profiles = self.profiles.lock().unwrap();
        let profile = profiles.entry(ctx.auth.name.clone()).or_insert_with(|| empty_profile(&ctx.auth.name));
        apply(&mut profile.nickname, nickname);
        apply(&mut profile.bio, bio);
        Ok(UpdateProfileResponse::ok(profile.clone()))
    }

    async fn reports(&self, _ctx: Ctx<User>, _request: ReportsRequest) -> Result<ReportsResponse, Error> {
        Err(NotImplemented("reports").into())
    }
}

/// The API: generated routes, errors rendered by [`ApiProblems`].
pub fn app() -> axum::Router {
    router_with_problems(Arc::new(Service::default()), ApiProblems)
}

/// What `src/main.rs` serves: [`app`], plus the spec and its API reference ([`docs::routes`]),
/// traced ([`observability::trace_layer`]).
pub fn server() -> axum::Router {
    app().merge(docs::routes()).layer(observability::trace_layer())
}
