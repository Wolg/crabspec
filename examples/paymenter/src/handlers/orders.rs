//! `OrdersApi`: one method per operation. Keep the signatures; fill in the bodies.
#![allow(clippy::doc_lazy_continuation, clippy::doc_overindented_list_items)]

use crate::api::rt;
use crate::api::server::*;
use super::App;

impl OrdersApi for App {
    /// `?` works on any std error: it answers 500 without leaking details.
    type Error = rt::Error;

    /// `GET /v1/admin/orders`
    ///
    /// List Orders
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn index(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: OrdersIndexRequest,
    ) -> Result<OrdersIndexResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("OrdersApi::index").into())
    }

    /// `POST /v1/admin/orders`
    ///
    /// Create a new order
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn store(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: OrdersStoreRequest,
    ) -> Result<OrdersStoreResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("OrdersApi::store").into())
    }

    /// `GET /v1/admin/orders/{order}`
    ///
    /// Show a specific order
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn show(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: OrdersShowRequest,
    ) -> Result<OrdersShowResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("OrdersApi::show").into())
    }

    /// `PUT /v1/admin/orders/{order}`
    ///
    /// Update a specific order
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn update(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: OrdersUpdateRequest,
    ) -> Result<OrdersUpdateResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("OrdersApi::update").into())
    }

    /// `DELETE /v1/admin/orders/{order}`
    ///
    /// Delete a specific order
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn destroy(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: OrdersDestroyRequest,
    ) -> Result<OrdersDestroyResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("OrdersApi::destroy").into())
    }
}
