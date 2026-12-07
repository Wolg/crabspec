//! `CategoriesApi`: one method per operation. Keep the signatures; fill in the bodies.
#![allow(clippy::doc_lazy_continuation, clippy::doc_overindented_list_items)]

use crate::api::rt;
use crate::api::server::*;
use super::App;

impl CategoriesApi for App {
    /// `?` works on any std error: it answers 500 without leaking details.
    type Error = rt::Error;

    /// `GET /v1/admin/categories`
    ///
    /// List Categories
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn index(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: CategoriesIndexRequest,
    ) -> Result<CategoriesIndexResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("CategoriesApi::index").into())
    }

    /// `GET /v1/admin/categories/{category}`
    ///
    /// Show a specific category
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn show(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: CategoriesShowRequest,
    ) -> Result<CategoriesShowResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("CategoriesApi::show").into())
    }
}
