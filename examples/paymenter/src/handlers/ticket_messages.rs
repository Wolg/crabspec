//! `TicketMessagesApi`: one method per operation. Keep the signatures; fill in the bodies.
#![allow(clippy::doc_lazy_continuation, clippy::doc_overindented_list_items)]

use crate::api::rt;
use crate::api::server::*;
use super::App;

impl TicketMessagesApi for App {
    /// `?` works on any std error: it answers 500 without leaking details.
    type Error = rt::Error;

    /// `GET /v1/admin/ticket-messages`
    ///
    /// List TicketMessages
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn index(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: TicketMessagesIndexRequest,
    ) -> Result<TicketMessagesIndexResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("TicketMessagesApi::index").into())
    }

    /// `POST /v1/admin/ticket-messages`
    ///
    /// Create a new ticketMessage
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn store(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: TicketMessagesStoreRequest,
    ) -> Result<TicketMessagesStoreResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("TicketMessagesApi::store").into())
    }

    /// `GET /v1/admin/ticket-messages/{ticketMessage}`
    ///
    /// Show a specific ticketMessage
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn show(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: TicketMessagesShowRequest,
    ) -> Result<TicketMessagesShowResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("TicketMessagesApi::show").into())
    }

    /// `DELETE /v1/admin/ticket-messages/{ticketMessage}`
    ///
    /// Delete a specific ticketMessage
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn destroy(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: TicketMessagesDestroyRequest,
    ) -> Result<TicketMessagesDestroyResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("TicketMessagesApi::destroy").into())
    }
}
