//! `ProductsApi`: one method per operation. Keep the signatures; fill in the bodies.
#![allow(clippy::doc_lazy_continuation, clippy::doc_overindented_list_items)]

use crate::api::rt;
use crate::api::server::*;
use super::App;

impl ProductsApi for App {
    /// `?` works on any std error: it answers 500 without leaking details.
    type Error = rt::Error;

    /// `GET /v1/admin/products`
    ///
    /// List Products
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn index(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: ProductsIndexRequest,
    ) -> Result<ProductsIndexResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("ProductsApi::index").into())
    }

    /// `GET /v1/admin/products/{product}`
    ///
    /// Show a specific product
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn show(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: ProductsShowRequest,
    ) -> Result<ProductsShowResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("ProductsApi::show").into())
    }
}
