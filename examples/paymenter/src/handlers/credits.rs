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
        request: CreditsIndexRequest<Self::Principal>,
    ) -> Result<CreditsIndexResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("CreditsApi::index").into())
    }

    /// `POST /v1/admin/credits`
    ///
    /// Create a new credit
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn store(
        &self,
        request: CreditsStoreRequest<Self::Principal>,
    ) -> Result<CreditsStoreResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("CreditsApi::store").into())
    }

    /// `GET /v1/admin/credits/{credit}`
    ///
    /// Show a specific credit
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn show(
        &self,
        request: CreditsShowRequest<Self::Principal>,
    ) -> Result<CreditsShowResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("CreditsApi::show").into())
    }

    /// `PUT /v1/admin/credits/{credit}`
    ///
    /// Update a specific credit
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn update(
        &self,
        request: CreditsUpdateRequest<Self::Principal>,
    ) -> Result<CreditsUpdateResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("CreditsApi::update").into())
    }

    /// `DELETE /v1/admin/credits/{credit}`
    ///
    /// Delete a specific credit
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn destroy(
        &self,
        request: CreditsDestroyRequest<Self::Principal>,
    ) -> Result<CreditsDestroyResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("CreditsApi::destroy").into())
    }
}
