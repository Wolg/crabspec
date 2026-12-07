//! `ServicesApi`: one method per operation. Keep the signatures; fill in the bodies.
#![allow(clippy::doc_lazy_continuation, clippy::doc_overindented_list_items)]

use crate::api::rt;
use crate::api::server::*;
use super::App;

impl ServicesApi for App {
    /// `?` works on any std error: it answers 500 without leaking details.
    type Error = rt::Error;

    /// `GET /v1/admin/services`
    ///
    /// List Services
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn index(
        &self,
        request: ServicesIndexRequest<Self::Principal>,
    ) -> Result<ServicesIndexResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("ServicesApi::index").into())
    }

    /// `POST /v1/admin/services`
    ///
    /// Create a new service
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn store(
        &self,
        request: ServicesStoreRequest<Self::Principal>,
    ) -> Result<ServicesStoreResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("ServicesApi::store").into())
    }

    /// `GET /v1/admin/services/{service}`
    ///
    /// Show a specific service
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn show(
        &self,
        request: ServicesShowRequest<Self::Principal>,
    ) -> Result<ServicesShowResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("ServicesApi::show").into())
    }

    /// `PUT /v1/admin/services/{service}`
    ///
    /// Update a specific service
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn update(
        &self,
        request: ServicesUpdateRequest<Self::Principal>,
    ) -> Result<ServicesUpdateResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("ServicesApi::update").into())
    }

    /// `DELETE /v1/admin/services/{service}`
    ///
    /// Delete a specific service
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn destroy(
        &self,
        request: ServicesDestroyRequest<Self::Principal>,
    ) -> Result<ServicesDestroyResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("ServicesApi::destroy").into())
    }
}
