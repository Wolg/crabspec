//! `FavoritesApi`

use super::{App, article_by_slug, errors};
use crate::api::models;
use crate::api::rt;
use crate::api::server::*;

impl FavoritesApi for App {
    type Error = rt::Error;

    /// `POST /articles/{slug}/favorite`
    async fn create_article_favorite(&self, ctx: rt::Ctx<Self::Principal>, request: CreateArticleFavoriteRequest) -> Result<CreateArticleFavoriteResponse, Self::Error> {
        let Some(row) = article_by_slug(&self.db, Some(ctx.auth.id), &request.slug).await? else {
            return Ok(CreateArticleFavoriteResponse::NotFound(errors("article", "not found")));
        };
        if !row.favorited {
            sqlx::query("INSERT INTO article_favorites (user_id, article_id) VALUES ($1, $2)").bind(ctx.auth.id).bind(row.id).execute(&self.db).await?;
        }
        let row = article_by_slug(&self.db, Some(ctx.auth.id), &request.slug).await?.expect("exists");
        Ok(CreateArticleFavoriteResponse::Ok(models::SingleArticleResponse { article: row.article() }))
    }

    /// `DELETE /articles/{slug}/favorite`
    async fn delete_article_favorite(&self, ctx: rt::Ctx<Self::Principal>, request: DeleteArticleFavoriteRequest) -> Result<DeleteArticleFavoriteResponse, Self::Error> {
        let Some(row) = article_by_slug(&self.db, Some(ctx.auth.id), &request.slug).await? else {
            return Ok(DeleteArticleFavoriteResponse::NotFound(errors("article", "not found")));
        };
        sqlx::query("DELETE FROM article_favorites WHERE user_id = $1 AND article_id = $2").bind(ctx.auth.id).bind(row.id).execute(&self.db).await?;
        let row = article_by_slug(&self.db, Some(ctx.auth.id), &request.slug).await?.expect("exists");
        Ok(DeleteArticleFavoriteResponse::Ok(models::SingleArticleResponse { article: row.article() }))
    }
}
