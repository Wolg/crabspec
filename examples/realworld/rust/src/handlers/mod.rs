//! The RealWorld API's business logic, ported from the Laravel app in `../laravel`.
//!
//! crabspec generates everything in `src/api` from the spec: routing, parameters, validation,
//! the request and response types. This directory is the hand-written part: the same queries
//! as the Laravel app's Eloquent models, on the same Postgres schema (its migrations), and
//! tokens that either app accepts.

use crate::api::models;
use crate::api::rt::{self, AuthError};
use crate::api::server::{Operation, Security};
use axum::response::{IntoResponse, Response};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

mod articles;
mod comments;
mod favorites;
mod profile;
mod tags;
mod user_and_authentication;

pub struct App {
    pub db: sqlx::PgPool,
    /// Laravel's `JWT_SECRET`: tymon/jwt-auth signs with it as is (HS256).
    pub jwt_secret: String,
}

impl App {
    /// `DATABASE_URL` and `JWT_SECRET`, as the Laravel app's `.env` has them.
    pub async fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let url = std::env::var("DATABASE_URL")?;
        let db = sqlx::postgres::PgPoolOptions::new().max_connections(10).connect(&url).await?;
        Ok(App { db, jwt_secret: std::env::var("JWT_SECRET")? })
    }
}

/// The Axum router for the whole API, errors shaped as RealWorld's `{"errors": {...}}`.
pub fn router(app: App) -> axum::Router {
    axum::Router::new().nest("/api", crate::api::server::router_with_problems(Arc::new(app), RealWorldErrors))
}

/// The caller of a secured operation.
#[derive(Debug, Clone)]
pub struct User {
    pub id: i64,
    /// The token they sent, returned again in `user` responses.
    pub token: String,
}

impl Security for App {
    type Principal = User;

    /// `Authorization: Token <jwt>`, as tymon/jwt-auth issues it.
    async fn token(&self, _: Operation, key: &str, _: &[&str]) -> Result<User, AuthError> {
        let token = key.strip_prefix("Token ").unwrap_or(key).trim();
        let id = jwt::verify(&self.jwt_secret, token).ok_or(AuthError::Invalid)?;
        Ok(User { id, token: token.to_string() })
    }
}

impl App {
    /// The caller of an operation whose auth is optional: a valid token makes `following`
    /// and `favorited` theirs, anything else is anonymous (as the Laravel app's `api` guard).
    fn viewer(&self, ctx: &rt::Ctx) -> Option<i64> {
        let header = ctx.parts.headers.get("authorization")?.to_str().ok()?;
        jwt::verify(&self.jwt_secret, header.strip_prefix("Token ")?.trim())
    }
}

/// tymon/jwt-auth's tokens: HS256 over `iss`, `iat`, `exp`, `nbf`, `jti`, `sub` (the user's
/// id, a string) and `prv` (the SHA-1 of the user model's class), so each app accepts the
/// other's.
pub mod jwt {
    use serde::{Deserialize, Serialize};

    /// `sha1("App\Auth\Models\User")`, the Laravel app's user model.
    fn prv() -> String {
        use sha1::Digest;
        sha1::Sha1::digest(br"App\Auth\Models\User").iter().map(|b| format!("{b:02x}")).collect()
    }

    #[derive(Serialize, Deserialize)]
    struct Claims {
        iss: String,
        iat: i64,
        exp: i64,
        nbf: i64,
        jti: String,
        sub: String,
        prv: Option<String>,
    }

    /// `{"typ":"JWT","alg":"HS256"}`, as tymon writes it.
    const HEADER: &str = "eyJ0eXAiOiJKV1QiLCJhbGciOiJIUzI1NiJ9";

    fn mac(secret: &str, signed: &str) -> hmac::Hmac<sha2::Sha256> {
        use hmac::Mac;
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length");
        mac.update(signed.as_bytes());
        mac
    }

    /// A token for `user_id`, valid for an hour (tymon's default `ttl`).
    pub fn issue(secret: &str, user_id: i64, iss: &str) -> String {
        use base64::Engine;
        use hmac::Mac;
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let now = chrono::Utc::now().timestamp();
        let jti: String = format!("{:016x}", rand_u64());
        let claims = Claims { iss: iss.to_string(), iat: now, exp: now + 3600, nbf: now, jti, sub: user_id.to_string(), prv: Some(prv()) };
        let signed = format!("{HEADER}.{}", b64.encode(serde_json::to_vec(&claims).expect("claims serialize")));
        let signature = b64.encode(mac(secret, &signed).finalize().into_bytes());
        format!("{signed}.{signature}")
    }

    /// The user id in a valid token: HS256 only (any other `alg` is refused), the signature
    /// checked in constant time, then `nbf` and `exp`.
    pub fn verify(secret: &str, token: &str) -> Option<i64> {
        use base64::Engine;
        use hmac::Mac;
        let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let (signed, signature) = token.rsplit_once('.')?;
        let (header, payload) = signed.split_once('.')?;
        let header: serde_json::Value = serde_json::from_slice(&b64.decode(header).ok()?).ok()?;
        if header.get("alg").and_then(|a| a.as_str()) != Some("HS256") {
            return None;
        }
        mac(secret, signed).verify_slice(&b64.decode(signature).ok()?).ok()?;
        let claims: Claims = serde_json::from_slice(&b64.decode(payload).ok()?).ok()?;
        let now = chrono::Utc::now().timestamp();
        if claims.nbf > now || claims.exp <= now {
            return None;
        }
        if claims.prv.as_deref().is_some_and(|p| p != prv()) {
            return None;
        }
        claims.sub.parse().ok()
    }

    fn rand_u64() -> u64 {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
        h.finish()
    }
}

/// RealWorld's error body: `{"errors": {"<field>": ["<message>"]}}`.
pub fn errors(field: &str, message: &str) -> models::GenericErrorModel {
    models::GenericErrorModel { errors: HashMap::from([(field.to_string(), vec![message.to_string()])]) }
}

/// crabspec's rejections (a missing field, a missing token), in RealWorld's shape and words.
pub struct RealWorldErrors;

impl rt::ProblemRenderer for RealWorldErrors {
    fn render(&self, problem: rt::Problem) -> Response {
        use axum::http::StatusCode;
        use rt::ProblemKind as K;
        let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let status = match problem.kind {
            K::Unauthenticated => {
                errors.insert("token".into(), vec!["is missing".into()]);
                StatusCode::UNAUTHORIZED
            }
            K::MissingParameter | K::MalformedParameter | K::InvalidParameters | K::MissingBody | K::MalformedBody | K::BodyMismatch | K::InvalidBody => {
                for error in &problem.errors {
                    // The field's own name: `user.email` is `email`.
                    let field = error.segments.iter().rev().map(ToString::to_string).find(|s| !s.chars().all(|c| c.is_ascii_digit())).unwrap_or_else(|| "body".into());
                    let message = if error.code == rt::ErrorCode::Required { "can't be blank" } else { "is invalid" };
                    errors.entry(field).or_default().push(message.into());
                }
                if errors.is_empty() {
                    errors.insert("body".into(), vec!["is invalid".into()]);
                }
                StatusCode::UNPROCESSABLE_ENTITY
            }
            _ => {
                errors.insert("body".into(), vec![problem.title.clone()]);
                problem.status
            }
        };
        (status, axum::Json(serde_json::json!({ "errors": errors }))).into_response()
    }
}

/// A timestamp as Laravel's `toIso8601String()` writes it.
pub fn iso8601(t: chrono::NaiveDateTime) -> String {
    t.format("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

/// Whether a required text field is empty, as Laravel's `required` rule sees it.
pub fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// A profile as `viewer` sees it.
pub async fn profile_of(db: &sqlx::PgPool, viewer: Option<i64>, user_id: i64) -> Result<models::Profile, sqlx::Error> {
    let (username, bio, image, following): (String, Option<String>, Option<String>, bool) = sqlx::query_as(
        "SELECT u.username, u.bio, u.image,
                EXISTS(SELECT 1 FROM user_followers f WHERE f.follower_id = $2 AND f.followed_id = u.id)
         FROM users u WHERE u.id = $1",
    )
    .bind(user_id)
    .bind(viewer)
    .fetch_one(db)
    .await?;
    Ok(models::Profile { username, bio, image, following })
}

/// An article with its author, tags and favorites, as one row.
#[derive(sqlx::FromRow)]
pub struct ArticleRow {
    pub id: i64,
    pub user_id: i64,
    pub slug: String,
    pub title: String,
    pub description: String,
    pub body: String,
    pub created_at: chrono::NaiveDateTime,
    pub updated_at: chrono::NaiveDateTime,
    pub username: String,
    pub bio: Option<String>,
    pub image: Option<String>,
    pub tags: Vec<String>,
    pub favorites_count: i64,
    pub favorited: bool,
    pub following: bool,
}

/// The select behind every article response; `$1` is the viewer (or `NULL`).
pub const ARTICLE_SELECT: &str = "
    SELECT a.id, a.user_id, a.slug, a.title, a.description, a.body, a.created_at, a.updated_at,
           u.username, u.bio, u.image,
           COALESCE((SELECT array_agg(t.title ORDER BY t.id) FROM article_tags t WHERE t.article_id = a.id), '{}') AS tags,
           (SELECT count(*) FROM article_favorites f WHERE f.article_id = a.id) AS favorites_count,
           EXISTS(SELECT 1 FROM article_favorites f WHERE f.article_id = a.id AND f.user_id = $1) AS favorited,
           EXISTS(SELECT 1 FROM user_followers uf WHERE uf.followed_id = a.user_id AND uf.follower_id = $1) AS following
    FROM articles a JOIN users u ON u.id = a.user_id";

impl ArticleRow {
    fn author(&self) -> models::Profile {
        models::Profile { username: self.username.clone(), bio: self.bio.clone(), image: self.image.clone(), following: self.following }
    }

    pub fn article(self) -> models::Article {
        models::Article {
            author: self.author(),
            slug: self.slug,
            title: self.title,
            description: self.description,
            body: self.body,
            tag_list: self.tags,
            created_at: iso8601(self.created_at),
            updated_at: iso8601(self.updated_at),
            favorited: self.favorited,
            favorites_count: self.favorites_count,
        }
    }

    /// In a list, without the body.
    pub fn item(self) -> models::MultipleArticlesResponseArticlesItem {
        models::MultipleArticlesResponseArticlesItem {
            author: self.author(),
            slug: self.slug,
            title: self.title,
            description: self.description,
            tag_list: self.tags,
            created_at: iso8601(self.created_at),
            updated_at: iso8601(self.updated_at),
            favorited: self.favorited,
            favorites_count: self.favorites_count,
        }
    }
}

/// The article with this slug, as `viewer` sees it.
pub async fn article_by_slug(db: &sqlx::PgPool, viewer: Option<i64>, slug: &str) -> Result<Option<ArticleRow>, sqlx::Error> {
    sqlx::query_as(&format!("{ARTICLE_SELECT} WHERE a.slug = $2")).bind(viewer).bind(slug).fetch_optional(db).await
}

/// Laravel's `Str::slug`: ASCII letters and digits, lowercase, runs of anything else as one
/// `-`, none at either end.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}
