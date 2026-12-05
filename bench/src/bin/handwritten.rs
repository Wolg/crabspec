//! The same API written directly in idiomatic Axum: the baseline a generator should match.
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::get,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Serialize, Deserialize)]
struct Pet {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tag: Option<String>,
    id: i64,
}

#[derive(Deserialize)]
struct NewPet {
    name: String,
    tag: Option<String>,
}

#[derive(Deserialize)]
struct FindPetsQuery {
    limit: Option<i32>,
}

type Pets = Arc<Vec<Pet>>;

async fn find_pets(State(pets): State<Pets>, Query(q): Query<FindPetsQuery>) -> Json<Vec<Pet>> {
    let limit = q.limit.unwrap_or(20).max(0) as usize;
    Json(pets.iter().take(limit).cloned().collect())
}

async fn add_pet(Json(body): Json<NewPet>) -> Json<Pet> {
    Json(Pet { name: body.name, tag: body.tag, id: 42 })
}

async fn find_pet_by_id(State(pets): State<Pets>, Path(id): Path<i64>) -> Json<Pet> {
    Json(pets[(id as usize) % pets.len()].clone())
}

async fn delete_pet(Path(_id): Path<i64>) -> StatusCode {
    StatusCode::NO_CONTENT
}

#[tokio::main]
async fn main() {
    let pets: Pets = Arc::new(
        (0..100)
            .map(|i| Pet { name: format!("pet-{i}"), tag: Some("dog".into()), id: i })
            .collect(),
    );
    let app = Router::new()
        .route("/v2/pets", get(find_pets).post(add_pet))
        .route("/v2/pets/{id}", get(find_pet_by_id).delete(delete_pet))
        .with_state(pets);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3002").await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
