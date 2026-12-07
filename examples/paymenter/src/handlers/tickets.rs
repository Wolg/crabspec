//! `TicketsApi`: one method per operation. Keep the signatures; fill in the bodies.
#![allow(clippy::doc_lazy_continuation, clippy::doc_overindented_list_items)]

use crate::api::rt;
use crate::api::server::*;
use super::App;

impl TicketsApi for App {
    /// `?` works on any std error: it answers 500 without leaking details.
    type Error = rt::Error;

    /// `GET /v1/admin/tickets`
    ///
    /// List Tickets
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn index(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: TicketsIndexRequest,
    ) -> Result<TicketsIndexResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("TicketsApi::index").into())
    }

    /// `POST /v1/admin/tickets`
    ///
    /// Create a new ticket
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn store(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: TicketsStoreRequest,
    ) -> Result<TicketsStoreResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("TicketsApi::store").into())
    }

    /// `GET /v1/admin/tickets/{ticket}`
    ///
    /// Show a specific ticket
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn show(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: TicketsShowRequest,
    ) -> Result<TicketsShowResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("TicketsApi::show").into())
    }

    /// `PUT /v1/admin/tickets/{ticket}`
    ///
    /// Update a specific ticket
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn update(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: TicketsUpdateRequest,
    ) -> Result<TicketsUpdateResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("TicketsApi::update").into())
    }

    /// `DELETE /v1/admin/tickets/{ticket}`
    ///
    /// Delete a specific ticket
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn destroy(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: TicketsDestroyRequest,
    ) -> Result<TicketsDestroyResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("TicketsApi::destroy").into())
    }
}
