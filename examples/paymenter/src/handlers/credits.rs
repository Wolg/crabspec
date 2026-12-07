//! `CreditsApi`: one method per operation. Keep the signatures; fill in the bodies.
#![allow(clippy::doc_lazy_continuation, clippy::doc_overindented_list_items)]

use crate::api::rt;
use crate::api::server::*;
use super::App;

impl CreditsApi for App {
    /// `?` works on any std error: it answers 500 without leaking details.
    type Error = rt::Error;

    /// `GET /v1/admin/credits`
    ///
    /// List Credits
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn index(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: CreditsIndexRequest,
    ) -> Result<CreditsIndexResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("CreditsApi::index").into())
    }

    /// `POST /v1/admin/credits`
    ///
    /// Create a new credit
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn store(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: CreditsStoreRequest,
    ) -> Result<CreditsStoreResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("CreditsApi::store").into())
    }

    /// `GET /v1/admin/credits/{credit}`
    ///
    /// Show a specific credit
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn show(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: CreditsShowRequest,
    ) -> Result<CreditsShowResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("CreditsApi::show").into())
    }

    /// `PUT /v1/admin/credits/{credit}`
    ///
    /// Update a specific credit
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn update(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: CreditsUpdateRequest,
    ) -> Result<CreditsUpdateResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("CreditsApi::update").into())
    }

    /// `DELETE /v1/admin/credits/{credit}`
    ///
    /// Delete a specific credit
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn destroy(
        &self,
        ctx: rt::Ctx<Self::Principal>,
        request: CreditsDestroyRequest,
    ) -> Result<CreditsDestroyResponse, Self::Error> {
        let _ = (ctx, request);
        Err(rt::NotImplemented("CreditsApi::destroy").into())
    }
}
