//! `UsersApi`: one method per operation. Keep the signatures; fill in the bodies.
#![allow(clippy::doc_lazy_continuation, clippy::doc_overindented_list_items)]

use crate::api::rt;
use crate::api::server::*;
use super::App;

impl UsersApi for App {
    /// `?` works on any std error: it answers 500 without leaking details.
    type Error = rt::Error;

    /// `GET /v1/admin/users`
    ///
    /// List Users
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn index(
        &self,
        request: UsersIndexRequest<Self::Principal>,
    ) -> Result<UsersIndexResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("UsersApi::index").into())
    }

    /// `POST /v1/admin/users`
    ///
    /// Create a new user
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn store(
        &self,
        request: UsersStoreRequest<Self::Principal>,
    ) -> Result<UsersStoreResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("UsersApi::store").into())
    }

    /// `GET /v1/admin/users/{user}`
    ///
    /// Show a specific user
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn show(
        &self,
        request: UsersShowRequest<Self::Principal>,
    ) -> Result<UsersShowResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("UsersApi::show").into())
    }

    /// `PUT /v1/admin/users/{user}`
    ///
    /// Update a specific user
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn update(
        &self,
        request: UsersUpdateRequest<Self::Principal>,
    ) -> Result<UsersUpdateResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("UsersApi::update").into())
    }

    /// `DELETE /v1/admin/users/{user}`
    ///
    /// Delete a specific user
    ///
    /// TODO: implement. Until then this answers `501 Not Implemented`.
    async fn destroy(
        &self,
        request: UsersDestroyRequest<Self::Principal>,
    ) -> Result<UsersDestroyResponse, Self::Error> {
        let _ = request;
        Err(rt::NotImplemented("UsersApi::destroy").into())
    }
}
