//! `ArticlesApi`: listing, the feed, and an article's lifecycle.

use super::{ARTICLE_SELECT, App, ArticleRow, article_by_slug, blank, errors, slug};
use crate::api::models;
use crate::api::rt;
use crate::api::server::*;

/// The filters of `GET /articles` and the feed; `$1` is the viewer.
const FILTERS: &str = "
    WHERE ($2::text IS NULL OR EXISTS(SELECT 1 FROM article_tags t WHERE t.article_id = a.id AND t.title = $2))
      AND ($3::text IS NULL OR u.username = $3)
      AND ($4::text IS NULL OR EXISTS(SELECT 1 FROM article_favorites f JOIN users fu ON fu.id = f.user_id WHERE f.article_id = a.id AND fu.username = $4))
      AND (NOT $5 OR a.user_id IN (SELECT followed_id FROM user_followers WHERE follower_id = $1))";

struct Filter<'a> {
    viewer: Option<i64>,
    tag: Option<&'a str>,
    author: Option<&'a str>,
    favorited: Option<&'a str>,
    feed: bool,
    limit: i64,
    offset: i64,
}

impl App {
    /// Newest first, as Eloquent's `latest()`.
    async fn list(&self, f: Filter<'_>) -> Result<models::MultipleArticlesResponse, sqlx::Error> {
        let rows: Vec<ArticleRow> = sqlx::query_as(&format!("{ARTICLE_SELECT} {FILTERS} ORDER BY a.created_at DESC, a.id DESC LIMIT $6 OFFSET $7"))
            .bind(f.viewer)
            .bind(f.tag)
            .bind(f.author)
            .bind(f.favorited)
            .bind(f.feed)
            .bind(f.limit.max(0))
            .bind(f.offset.max(0))
            .fetch_all(&self.db)
            .await?;
        let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM articles a JOIN users u ON u.id = a.user_id {FILTERS}"))
            .bind(f.viewer)
            .bind(f.tag)
            .bind(f.author)
            .bind(f.favorited)
            .bind(f.feed)
            .fetch_one(&self.db)
            .await?;
        Ok(models::MultipleArticlesResponse { articles: rows.into_iter().map(ArticleRow::item).collect(), articles_count: count })
    }

    /// A slug no other article has: the title's, then `-2`, `-3`, ...
    async fn free_slug(&self, title: &str, except: Option<i64>) -> Result<String, sqlx::Error> {
        let base = slug(title);
        let mut candidate = base.clone();
        for n in 2.. {
            let taken: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM articles WHERE slug = $1 AND id IS DISTINCT FROM $2)").bind(&candidate).bind(except).fetch_one(&self.db).await?;
            if !taken {
                break;
            }
            candidate = format!("{base}-{n}");
        }
        Ok(candidate)
    }

    /// Replaces an article's tags with `tags`, in order, each once.
    async fn set_tags(&self, tx: &mut sqlx::PgConnection, article: i64, tags: &[String]) -> Result<(), sqlx::Error> {
        sqlx::query("DELETE FROM article_tags WHERE article_id = $1").bind(article).execute(&mut *tx).await?;
        let mut seen = std::collections::HashSet::new();
        for tag in tags.iter().filter(|t| !t.trim().is_empty() && seen.insert(t.as_str())) {
            sqlx::query("INSERT INTO article_tags (title, article_id, created_at, updated_at) VALUES ($1, $2, now(), now())").bind(tag).bind(article).execute(&mut *tx).await?;
        }
        Ok(())
    }
}

impl ArticlesApi for App {
    type Error = rt::Error;

    /// `GET /articles/feed`: articles by the authors the caller follows.
    async fn get_articles_feed(&self, ctx: rt::Ctx<Self::Principal>, request: GetArticlesFeedRequest) -> Result<GetArticlesFeedResponse, Self::Error> {
        let list = self.list(Filter { viewer: Some(ctx.auth.id), tag: None, author: None, favorited: None, feed: true, limit: request.limit, offset: request.offset.unwrap_or(0) }).await?;
        Ok(GetArticlesFeedResponse::Ok(list))
    }

    /// `GET /articles`
    async fn get_articles(&self, ctx: rt::Ctx, request: GetArticlesRequest) -> Result<GetArticlesResponse, Self::Error> {
        let list = self
            .list(Filter {
                viewer: self.viewer(&ctx),
                tag: request.tag.as_deref(),
                author: request.author.as_deref(),
                favorited: request.favorited.as_deref(),
                feed: false,
                limit: request.limit,
                offset: request.offset.unwrap_or(0),
            })
            .await?;
        Ok(GetArticlesResponse::Ok(list))
    }

    /// `POST /articles`
    async fn create_article(&self, ctx: rt::Ctx<Self::Principal>, request: CreateArticleRequest) -> Result<CreateArticleResponse, Self::Error> {
        let article = request.body.article;
        for (field, value) in [("title", &article.title), ("description", &article.description), ("body", &article.body)] {
            if blank(value) {
                return Ok(CreateArticleResponse::UnprocessableEntity(errors(field, "can't be blank")));
            }
        }
        let slug = self.free_slug(&article.title, None).await?;
        let mut tx = self.db.begin().await?;
        let id: i64 = sqlx::query_scalar("INSERT INTO articles (title, slug, description, body, user_id, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, now(), now()) RETURNING id")
            .bind(&article.title)
            .bind(&slug)
            .bind(&article.description)
            .bind(&article.body)
            .bind(ctx.auth.id)
            .fetch_one(&mut *tx)
            .await?;
        self.set_tags(&mut tx, id, article.tag_list.as_deref().unwrap_or_default()).await?;
        tx.commit().await?;
        let row = article_by_slug(&self.db, Some(ctx.auth.id), &slug).await?.expect("just created");
        Ok(CreateArticleResponse::Created(models::SingleArticleResponse { article: row.article() }))
    }

    /// `GET /articles/{slug}`
    async fn get_article(&self, ctx: rt::Ctx, request: GetArticleRequest) -> Result<GetArticleResponse, Self::Error> {
        Ok(match article_by_slug(&self.db, self.viewer(&ctx), &request.slug).await? {
            Some(row) => GetArticleResponse::Ok(models::SingleArticleResponse { article: row.article() }),
            None => GetArticleResponse::NotFound(errors("article", "not found")),
        })
    }

    /// `PUT /articles/{slug}`: the fields sent change; a new title, a new slug; `tagList`
    /// replaces the tags (left out, they stay).
    async fn update_article(&self, ctx: rt::Ctx<Self::Principal>, request: UpdateArticleRequest) -> Result<UpdateArticleResponse, Self::Error> {
        let Some(row) = article_by_slug(&self.db, Some(ctx.auth.id), &request.slug).await? else {
            return Ok(UpdateArticleResponse::NotFound(errors("article", "not found")));
        };
        if row.user_id != ctx.auth.id {
            return Ok(UpdateArticleResponse::Forbidden(errors("article", "forbidden")));
        }
        let change = request.body.article;
        for (field, value) in [("title", &change.title), ("description", &change.description), ("body", &change.body)] {
            if value.as_deref().is_some_and(blank) {
                return Ok(UpdateArticleResponse::UnprocessableEntity(errors(field, "can't be blank")));
            }
        }
        let slug = match &change.title {
            Some(title) if *title != row.title => self.free_slug(title, Some(row.id)).await?,
            _ => row.slug.clone(),
        };
        let mut tx = self.db.begin().await?;
        sqlx::query("UPDATE articles SET title = COALESCE($2, title), description = COALESCE($3, description), body = COALESCE($4, body), slug = $5,
                updated_at = GREATEST(date_trunc('second', now()), updated_at + interval '1 second') WHERE id = $1")
            .bind(row.id)
            .bind(&change.title)
            .bind(&change.description)
            .bind(&change.body)
            .bind(&slug)
            .execute(&mut *tx)
            .await?;
        if let Some(tags) = &change.tag_list {
            self.set_tags(&mut tx, row.id, tags).await?;
        }
        tx.commit().await?;
        let row = article_by_slug(&self.db, Some(ctx.auth.id), &slug).await?.expect("just updated");
        Ok(UpdateArticleResponse::Ok(models::SingleArticleResponse { article: row.article() }))
    }

    /// `DELETE /articles/{slug}`: its comments, tags and favorites go with it (cascades).
    async fn delete_article(&self, ctx: rt::Ctx<Self::Principal>, request: DeleteArticleRequest) -> Result<DeleteArticleResponse, Self::Error> {
        let found: Option<(i64, i64)> = sqlx::query_as("SELECT id, user_id FROM articles WHERE slug = $1").bind(&request.slug).fetch_optional(&self.db).await?;
        let Some((id, author)) = found else {
            return Ok(DeleteArticleResponse::NotFound(errors("article", "not found")));
        };
        if author != ctx.auth.id {
            return Ok(DeleteArticleResponse::Forbidden(errors("article", "forbidden")));
        }
        sqlx::query("DELETE FROM articles WHERE id = $1").bind(id).execute(&self.db).await?;
        Ok(DeleteArticleResponse::NoContent)
    }
}
