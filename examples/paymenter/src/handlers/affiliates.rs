//! `AffiliatesApi`: one method per operation. Keep the signatures; fill in the bodies.
#![allow(clippy::doc_lazy_continuation, clippy::doc_overindented_list_items)]

use crate::api::rt;
use crate::api::server::*;
use super::App;

impl AffiliatesApi for App {
    /// `?` works on any std error: it answers 500 without leaking details.
    type Error = rt::Error;

    /// `GET /v1/admin/affiliates`
    ///
    /// List Affiliates
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn index(
        &self,
        request: AffiliatesIndexRequest<Self::Principal>,
    ) -> Result<AffiliatesIndexResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("AffiliatesApi::index").into())
    }

    /// `POST /v1/admin/affiliates`
    ///
    /// Create a new affiliate
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn store(
        &self,
        request: AffiliatesStoreRequest<Self::Principal>,
    ) -> Result<AffiliatesStoreResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("AffiliatesApi::store").into())
    }

    /// `GET /v1/admin/affiliates/{affiliate}`
    ///
    /// Show a specific affiliate
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn show(
        &self,
        request: AffiliatesShowRequest<Self::Principal>,
    ) -> Result<AffiliatesShowResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("AffiliatesApi::show").into())
    }

    /// `PUT /v1/admin/affiliates/{affiliate}`
    ///
    /// Update a specific affiliate
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn update(
        &self,
        request: AffiliatesUpdateRequest<Self::Principal>,
    ) -> Result<AffiliatesUpdateResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("AffiliatesApi::update").into())
    }

    /// `DELETE /v1/admin/affiliates/{affiliate}`
    ///
    /// Delete a specific affiliate
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn destroy(
        &self,
        request: AffiliatesDestroyRequest<Self::Principal>,
    ) -> Result<AffiliatesDestroyResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("AffiliatesApi::destroy").into())
    }
}
