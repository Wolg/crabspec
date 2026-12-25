//! `ProfileApi`: profiles and following.

use super::{App, errors, profile_of};
use crate::api::models;
use crate::api::rt;
use crate::api::server::*;

impl App {
    async fn user_id(&self, username: &str) -> Result<Option<i64>, sqlx::Error> {
        sqlx::query_scalar("SELECT id FROM users WHERE username = $1").bind(username).fetch_optional(&self.db).await
    }
}

impl ProfileApi for App {
    type Error = rt::Error;

    /// `GET /profiles/{username}`: public; a token makes `following` the caller's.
    async fn get_profile_by_username(&self, ctx: rt::Ctx, request: GetProfileByUsernameRequest) -> Result<GetProfileByUsernameResponse, Self::Error> {
        let Some(id) = self.user_id(&request.username).await? else {
            return Ok(GetProfileByUsernameResponse::NotFound(errors("profile", "not found")));
        };
        let profile = profile_of(&self.db, self.viewer(&ctx), id).await?;
        Ok(GetProfileByUsernameResponse::Ok(models::ProfileResponse { profile }))
    }

    /// `POST /profiles/{username}/follow`
    async fn follow_user_by_username(&self, ctx: rt::Ctx<Self::Principal>, request: FollowUserByUsernameRequest) -> Result<FollowUserByUsernameResponse, Self::Error> {
        let Some(id) = self.user_id(&request.username).await? else {
            return Ok(FollowUserByUsernameResponse::NotFound(errors("profile", "not found")));
        };
        sqlx::query("INSERT INTO user_followers (follower_id, followed_id) VALUES ($1, $2) ON CONFLICT DO NOTHING").bind(ctx.auth.id).bind(id).execute(&self.db).await?;
        let profile = profile_of(&self.db, Some(ctx.auth.id), id).await?;
        Ok(FollowUserByUsernameResponse::Ok(models::ProfileResponse { profile }))
    }

    /// `DELETE /profiles/{username}/follow`
    async fn unfollow_user_by_username(&self, ctx: rt::Ctx<Self::Principal>, request: UnfollowUserByUsernameRequest) -> Result<UnfollowUserByUsernameResponse, Self::Error> {
        let Some(id) = self.user_id(&request.username).await? else {
            return Ok(UnfollowUserByUsernameResponse::NotFound(errors("profile", "not found")));
        };
        sqlx::query("DELETE FROM user_followers WHERE follower_id = $1 AND followed_id = $2").bind(ctx.auth.id).bind(id).execute(&self.db).await?;
        let profile = profile_of(&self.db, Some(ctx.auth.id), id).await?;
        Ok(UnfollowUserByUsernameResponse::Ok(models::ProfileResponse { profile }))
    }
}
