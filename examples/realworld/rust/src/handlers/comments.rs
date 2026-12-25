//! `CommentsApi`

use super::{App, blank, errors, iso8601, profile_of};
use crate::api::models;
use crate::api::rt;
use crate::api::server::*;

impl App {
    async fn article_id(&self, slug: &str) -> Result<Option<i64>, sqlx::Error> {
        sqlx::query_scalar("SELECT id FROM articles WHERE slug = $1").bind(slug).fetch_optional(&self.db).await
    }

    async fn comment(&self, viewer: Option<i64>, id: i64, body: String, author: i64, created: chrono::NaiveDateTime, updated: chrono::NaiveDateTime) -> Result<models::Comment, sqlx::Error> {
        Ok(models::Comment { id, body, created_at: iso8601(created), updated_at: iso8601(updated), author: profile_of(&self.db, viewer, author).await? })
    }
}

type CommentRow = (i64, String, i64, chrono::NaiveDateTime, chrono::NaiveDateTime);

impl CommentsApi for App {
    type Error = rt::Error;

    /// `GET /articles/{slug}/comments`: public, oldest first.
    async fn get_article_comments(&self, ctx: rt::Ctx, request: GetArticleCommentsRequest) -> Result<GetArticleCommentsResponse, Self::Error> {
        let Some(article) = self.article_id(&request.slug).await? else {
            return Ok(GetArticleCommentsResponse::NotFound(errors("article", "not found")));
        };
        let viewer = self.viewer(&ctx);
        let rows: Vec<CommentRow> = sqlx::query_as("SELECT id, body, user_id, created_at, updated_at FROM comments WHERE article_id = $1 ORDER BY id").bind(article).fetch_all(&self.db).await?;
        let mut comments = Vec::with_capacity(rows.len());
        for (id, body, author, created, updated) in rows {
            comments.push(self.comment(viewer, id, body, author, created, updated).await?);
        }
        Ok(GetArticleCommentsResponse::Ok(models::MultipleCommentsResponse { comments }))
    }

    /// `POST /articles/{slug}/comments`
    async fn create_article_comment(&self, ctx: rt::Ctx<Self::Principal>, request: CreateArticleCommentRequest) -> Result<CreateArticleCommentResponse, Self::Error> {
        let Some(article) = self.article_id(&request.slug).await? else {
            return Ok(CreateArticleCommentResponse::NotFound(errors("article", "not found")));
        };
        let body = request.body.comment.body;
        if blank(&body) {
            return Ok(CreateArticleCommentResponse::UnprocessableEntity(errors("body", "can't be blank")));
        }
        let (id, body, author, created, updated): CommentRow = sqlx::query_as("INSERT INTO comments (body, user_id, article_id, created_at, updated_at) VALUES ($1, $2, $3, now(), now()) RETURNING id, body, user_id, created_at, updated_at")
            .bind(&body)
            .bind(ctx.auth.id)
            .bind(article)
            .fetch_one(&self.db)
            .await?;
        let comment = self.comment(Some(ctx.auth.id), id, body, author, created, updated).await?;
        Ok(CreateArticleCommentResponse::Created(models::SingleCommentResponse { comment }))
    }

    /// `DELETE /articles/{slug}/comments/{id}`: by its author only.
    async fn delete_article_comment(&self, ctx: rt::Ctx<Self::Principal>, request: DeleteArticleCommentRequest) -> Result<DeleteArticleCommentResponse, Self::Error> {
        let Some(article) = self.article_id(&request.slug).await? else {
            return Ok(DeleteArticleCommentResponse::NotFound(errors("article", "not found")));
        };
        let author: Option<i64> = sqlx::query_scalar("SELECT user_id FROM comments WHERE id = $1 AND article_id = $2").bind(request.id).bind(article).fetch_optional(&self.db).await?;
        match author {
            None => Ok(DeleteArticleCommentResponse::NotFound(errors("comment", "not found"))),
            Some(author) if author != ctx.auth.id => Ok(DeleteArticleCommentResponse::Forbidden(errors("comment", "forbidden"))),
            Some(_) => {
                sqlx::query("DELETE FROM comments WHERE id = $1").bind(request.id).execute(&self.db).await?;
                Ok(DeleteArticleCommentResponse::NoContent)
            }
        }
    }
}
