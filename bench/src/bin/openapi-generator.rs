//! Server built from OpenAPI Generator's rust-axum output for petstore-expanded.yaml.
use async_trait::async_trait;
use axum_extra::extract::CookieJar;
use headers::Host;
use http::Method;
use petstore_api::{apis, models};

#[derive(Clone)]
struct Api {
    pets: std::sync::Arc<Vec<models::Pet>>,
}

impl AsRef<Api> for Api {
    fn as_ref(&self) -> &Api {
        self
    }
}

impl apis::ErrorHandler<()> for Api {}

#[async_trait]
impl apis::default::Default<()> for Api {
    async fn add_pet(
        &self,
        _method: &Method,
        _host: &Host,
        _cookies: &CookieJar,
        body: &models::NewPet,
    ) -> Result<apis::default::AddPetResponse, ()> {
        Ok(apis::default::AddPetResponse::Status200_PetResponse(models::Pet {
            name: body.name.clone(),
            tag: body.tag.clone(),
            id: 42,
        }))
    }

    async fn delete_pet(
        &self,
        _method: &Method,
        _host: &Host,
        _cookies: &CookieJar,
        _path_params: &models::DeletePetPathParams,
    ) -> Result<apis::default::DeletePetResponse, ()> {
        Ok(apis::default::DeletePetResponse::Status204_PetDeleted)
    }

    async fn find_pet_by_id(
        &self,
        _method: &Method,
        _host: &Host,
        _cookies: &CookieJar,
        path_params: &models::FindPetByIdPathParams,
    ) -> Result<apis::default::FindPetByIdResponse, ()> {
        let pet = self.pets[(path_params.id as usize) % self.pets.len()].clone();
        Ok(apis::default::FindPetByIdResponse::Status200_PetResponse(pet))
    }

    async fn find_pets(
        &self,
        _method: &Method,
        _host: &Host,
        _cookies: &CookieJar,
        query_params: &models::FindPetsQueryParams,
    ) -> Result<apis::default::FindPetsResponse, ()> {
        let limit = query_params.limit.unwrap_or(20).max(0) as usize;
        let pets = self.pets.iter().take(limit).cloned().collect();
        Ok(apis::default::FindPetsResponse::Status200_PetResponse(pets))
    }
}

#[tokio::main]
async fn main() {
    let pets = (0..100)
        .map(|i| models::Pet { name: format!("pet-{i}"), tag: Some("dog".into()), id: i })
        .collect();
    let app = petstore_api::server::new(Api { pets: std::sync::Arc::new(pets) });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3001").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
