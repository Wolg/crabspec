//! Server built from crabspec's output for petstore-expanded.yaml.
#[path = "../../generated/crabspec/mod.rs"]
mod api;

use std::convert::Infallible;
use std::sync::Arc;

use api::models::Pet;
use api::server::*;

struct Api {
    pets: Vec<Pet>,
}

impl DefaultApi for Api {
    type Error = Infallible;

    async fn find_pets(&self, request: FindPetsRequest) -> Result<FindPetsResponse, Infallible> {
        let limit = request.limit.unwrap_or(20).max(0) as usize;
        Ok(FindPetsResponse::Ok(self.pets.iter().take(limit).cloned().collect()))
    }

    async fn add_pet(&self, request: AddPetRequest) -> Result<AddPetResponse, Infallible> {
        Ok(AddPetResponse::Ok(Pet { name: request.body.name, tag: request.body.tag, id: 42 }))
    }

    async fn find_pet_by_id(&self, request: FindPetByIdRequest) -> Result<FindPetByIdResponse, Infallible> {
        Ok(FindPetByIdResponse::Ok(self.pets[(request.id as usize) % self.pets.len()].clone()))
    }

    async fn delete_pet(&self, _request: DeletePetRequest) -> Result<DeletePetResponse, Infallible> {
        Ok(DeletePetResponse::NoContent)
    }
}

#[tokio::main]
async fn main() {
    let pets = (0..100).map(|i| Pet { name: format!("pet-{i}"), tag: Some("dog".into()), id: i }).collect();
    // The generator does not prefix routes with the server URL's path; mount them where the
    // other two servers serve them.
    let app = axum::Router::new().nest("/v2", router(Arc::new(Api { pets })));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3003").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
