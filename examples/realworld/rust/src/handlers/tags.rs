//! `TagsApi`

use super::App;
use crate::api::models;
use crate::api::rt;
use crate::api::server::*;

impl TagsApi for App {
    type Error = rt::Error;

    /// `GET /tags`: every tag in use, once.
    async fn get_tags(&self, _: rt::Ctx, _: GetTagsRequest) -> Result<GetTagsResponse, Self::Error> {
        let tags = sqlx::query_scalar("SELECT DISTINCT title FROM article_tags ORDER BY title").fetch_all(&self.db).await?;
        Ok(GetTagsResponse::Ok(models::TagsResponse { tags }))
    }
}
