//! `UserAndAuthenticationApi`: registration, login and the current user.

use super::{App, blank, errors, jwt};
use crate::api::models;
use crate::api::rt;
use crate::api::server::*;

/// Laravel's `email` rule, as far as RealWorld's tests reach: one `@`, text either side, a dot
/// in the domain.
fn valid_email(email: &str) -> bool {
    match email.split_once('@') {
        Some((local, domain)) => !local.is_empty() && !domain.contains('@') && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.'),
        None => false,
    }
}

/// Laravel's `Hash::make`: bcrypt, cost 12, the `$2y$` prefix PHP writes.
fn hash_password(password: &str) -> Result<String, bcrypt::BcryptError> {
    Ok(bcrypt::hash_with_result(password, 12)?.format_for_version(bcrypt::Version::TwoY))
}

/// The `iss` claim tymon writes: the URL the token was issued at.
fn issuer(ctx_parts: &axum::http::request::Parts) -> String {
    let host = ctx_parts.headers.get("host").and_then(|h| h.to_str().ok()).unwrap_or("localhost");
    format!("http://{host}{}", ctx_parts.uri.path())
}

impl App {
    async fn user_response(&self, id: i64, token: String) -> Result<models::UserResponse, sqlx::Error> {
        let (email, username, bio, image): (String, String, Option<String>, Option<String>) =
            sqlx::query_as("SELECT email, username, bio, image FROM users WHERE id = $1").bind(id).fetch_one(&self.db).await?;
        Ok(models::UserResponse { user: models::User { email, token, username, bio, image } })
    }
}

impl UserAndAuthenticationApi for App {
    type Error = rt::Error;

    /// `POST /users/login`
    async fn login(&self, ctx: rt::Ctx, request: LoginRequest) -> Result<LoginResponse, Self::Error> {
        let user = request.body.user;
        if blank(&user.email) {
            return Ok(LoginResponse::UnprocessableEntity(errors("email", "can't be blank")));
        }
        if blank(&user.password) {
            return Ok(LoginResponse::UnprocessableEntity(errors("password", "can't be blank")));
        }
        if !valid_email(&user.email) {
            return Ok(LoginResponse::UnprocessableEntity(errors("email", "is invalid")));
        }
        let found: Option<(i64, String)> = sqlx::query_as("SELECT id, password FROM users WHERE email = $1").bind(&user.email).fetch_optional(&self.db).await?;
        let Some((id, hash)) = found.filter(|(_, hash)| bcrypt::verify(&user.password, hash).unwrap_or(false)) else {
            return Ok(LoginResponse::Unauthorized(errors("credentials", "invalid")));
        };
        let _ = hash;
        let token = jwt::issue(&self.jwt_secret, id, &issuer(&ctx.parts));
        Ok(LoginResponse::Ok(self.user_response(id, token).await?))
    }

    /// `POST /users`
    async fn create_user(&self, ctx: rt::Ctx, request: CreateUserRequest) -> Result<CreateUserResponse, Self::Error> {
        let user = request.body.user;
        for (field, value) in [("username", &user.username), ("email", &user.email), ("password", &user.password)] {
            if blank(value) {
                return Ok(CreateUserResponse::UnprocessableEntity(errors(field, "can't be blank")));
            }
        }
        if !valid_email(&user.email) {
            return Ok(CreateUserResponse::UnprocessableEntity(errors("email", "is invalid")));
        }
        if user.password.chars().count() < 8 {
            return Ok(CreateUserResponse::UnprocessableEntity(errors("password", "is too short (minimum is 8 characters)")));
        }
        let taken: (bool, bool) = sqlx::query_as("SELECT EXISTS(SELECT 1 FROM users WHERE username = $1), EXISTS(SELECT 1 FROM users WHERE email = $2)")
            .bind(&user.username)
            .bind(&user.email)
            .fetch_one(&self.db)
            .await?;
        if taken.0 {
            return Ok(CreateUserResponse::Conflict(errors("username", "has already been taken")));
        }
        if taken.1 {
            return Ok(CreateUserResponse::Conflict(errors("email", "has already been taken")));
        }
        let (id,): (i64,) = sqlx::query_as("INSERT INTO users (username, email, password, created_at, updated_at) VALUES ($1, $2, $3, now(), now()) RETURNING id")
            .bind(&user.username)
            .bind(&user.email)
            .bind(hash_password(&user.password)?)
            .fetch_one(&self.db)
            .await?;
        let token = jwt::issue(&self.jwt_secret, id, &issuer(&ctx.parts));
        Ok(CreateUserResponse::Created(self.user_response(id, token).await?))
    }

    /// `GET /user`
    async fn get_current_user(&self, ctx: rt::Ctx<Self::Principal>, _: GetCurrentUserRequest) -> Result<GetCurrentUserResponse, Self::Error> {
        Ok(GetCurrentUserResponse::Ok(self.user_response(ctx.auth.id, ctx.auth.token).await?))
    }

    /// `PUT /user`: the fields sent change; `bio` and `image` may be `null`.
    async fn update_current_user(&self, ctx: rt::Ctx<Self::Principal>, request: UpdateCurrentUserRequest) -> Result<UpdateCurrentUserResponse, Self::Error> {
        let user = request.body.user;
        let invalid = |field, message| Ok(UpdateCurrentUserResponse::UnprocessableEntity(errors(field, message)));
        if let Some(email) = &user.email {
            if blank(email) {
                return invalid("email", "can't be blank");
            }
            if !valid_email(email) {
                return invalid("email", "is invalid");
            }
        }
        if user.username.as_deref().is_some_and(blank) {
            return invalid("username", "can't be blank");
        }
        if let Some(password) = &user.password {
            if blank(password) {
                return invalid("password", "can't be blank");
            }
            if password.chars().count() < 8 {
                return invalid("password", "is too short (minimum is 8 characters)");
            }
        }
        let taken: (bool, bool) = sqlx::query_as("SELECT EXISTS(SELECT 1 FROM users WHERE username = $1 AND id <> $3), EXISTS(SELECT 1 FROM users WHERE email = $2 AND id <> $3)")
            .bind(&user.username)
            .bind(&user.email)
            .bind(ctx.auth.id)
            .fetch_one(&self.db)
            .await?;
        if taken.0 {
            return invalid("username", "has already been taken");
        }
        if taken.1 {
            return invalid("email", "has already been taken");
        }
        let password = user.password.as_deref().map(hash_password).transpose()?;
        // An empty string is `null`, as Laravel's `ConvertEmptyStringsToNull` makes it.
        let presence = |p: &rt::Presence<String>| match p {
            rt::Presence::Absent => (false, None),
            rt::Presence::Null => (true, None),
            rt::Presence::Value(v) if v.is_empty() => (true, None),
            rt::Presence::Value(v) => (true, Some(v.clone())),
        };
        let (set_bio, bio) = presence(&user.bio);
        let (set_image, image) = presence(&user.image);
        sqlx::query(
            "UPDATE users SET
                email = COALESCE($2, email), username = COALESCE($3, username), password = COALESCE($4, password),
                bio = CASE WHEN $5 THEN $6 ELSE bio END, image = CASE WHEN $7 THEN $8 ELSE image END,
                updated_at = now()
             WHERE id = $1",
        )
        .bind(ctx.auth.id)
        .bind(&user.email)
        .bind(&user.username)
        .bind(password)
        .bind(set_bio)
        .bind(bio)
        .bind(set_image)
        .bind(image)
        .execute(&self.db)
        .await?;
        Ok(UpdateCurrentUserResponse::Ok(self.user_response(ctx.auth.id, ctx.auth.token).await?))
    }
}
