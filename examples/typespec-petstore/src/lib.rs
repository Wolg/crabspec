//! An in-memory pet store implementing the crabspec-generated traits for `main.tsp`.
//!
//! Regenerate the `api` module with:
//!
//! ```sh
//! npx tsp compile .                      # main.tsp -> OpenAPI
//! crabspec generate openapi.yaml -o src/api --module
//! ```

pub mod api;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::Mutex;

use api::models::{
    ApiError, Cat, CatInput, Dog, DogInput, Notification, Owner, OwnerInput, Pet, PetInput,
    PetMergePatchUpdate, PetsListOkBody, SearchTerm,
};
use api::rt::Error;
use api::server::*;

/// Runs `$body` with `$p` bound to the `Cat` or `Dog` inside a `Pet`: both share the base fields.
macro_rules! each {
    ($pet:expr, $p:ident => $body:expr) => {
        match $pet {
            Pet::Cat($p) => $body,
            Pet::Dog($p) => $body,
        }
    };
}

#[derive(Default)]
pub struct PetStore {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    pets: BTreeMap<i64, Pet>,
    next_id: i64,
}

impl State {
    fn next_id(&mut self) -> i64 {
        self.next_id += 1;
        self.next_id
    }

    fn owner(&mut self, input: OwnerInput) -> Owner {
        let n = self.next_id();
        Owner {
            id: format!("00000000-0000-4000-8000-{n:012}"),
            name: input.name,
            email: input.email,
            phone: input.phone,
            created_at: "2026-12-04T00:00:00Z".into(),
        }
    }

    fn cat(&mut self, input: CatInput, id: i64) -> Cat {
        Cat {
            id,
            name: input.name,
            nickname: input.nickname,
            age: input.age,
            tags: input.tags,
            owner: input.owner.map(|o| self.owner(o)),
            status: input.status,
            size: input.size,
            microchip_id: input.microchip_id,
            measurements: input.measurements,
            birth_date: input.birth_date,
            previous_chips: input.previous_chips,
            generation: input.generation,
            kind: input.kind,
            indoor: input.indoor,
            purrs: input.purrs,
        }
    }

    fn dog(&mut self, input: DogInput, id: i64) -> Dog {
        let best_friend = input.best_friend.map(|friend| {
            let friend_id = self.next_id();
            Box::new(self.dog(*friend, friend_id))
        });
        Dog {
            id,
            name: input.name,
            nickname: input.nickname,
            age: input.age,
            tags: input.tags,
            owner: input.owner.map(|o| self.owner(o)),
            status: input.status,
            size: input.size,
            microchip_id: input.microchip_id,
            measurements: input.measurements,
            birth_date: input.birth_date,
            previous_chips: input.previous_chips,
            generation: input.generation,
            kind: input.kind,
            good_boy: input.good_boy,
            best_friend,
        }
    }
}

fn not_found(id: i64) -> ApiError {
    ApiError { code: "not_found".into(), message: format!("no pet with id {id}"), details: None }
}

fn etag(pet: &Pet) -> String {
    format!("\"{}\"", each!(pet, p => p.id))
}

/// Applies a JSON merge patch: absent leaves a field alone, `null` removes it.
fn merge<T>(target: &mut Option<T>, patch: Option<Option<T>>) {
    if let Some(value) = patch {
        *target = value;
    }
}

impl PetsApi for PetStore {
    type Error = Error;

    async fn list(&self, request: PetsListRequest) -> Result<PetsListResponse, Error> {
        let state = self.state.lock().unwrap();
        let matching: Vec<Pet> = state
            .pets
            .values()
            // The `default-status` cookie applies when the query doesn't say.
            .filter(|pet| request.status.or(request.default_status).is_none_or(|s| each!(pet, p => p.status) == s))
            .filter(|pet| {
                request.tags.as_ref().is_none_or(|wanted| {
                    let tags = each!(pet, p => p.tags.clone()).unwrap_or_default();
                    wanted.iter().all(|t| tags.contains(t))
                })
            })
            .cloned()
            .collect();
        let total = matching.len() as i32;
        let items = matching
            .into_iter()
            .skip(request.skip.unwrap_or(0).max(0) as usize)
            .take(request.top as usize)
            .collect();
        Ok(PetsListResponse::Ok {
            body: PetsListOkBody { items, next_link: None },
            x_total_count: Some(total),
        })
    }

    async fn read(&self, request: PetsReadRequest) -> Result<PetsReadResponse, Error> {
        let state = self.state.lock().unwrap();
        let Some(pet) = state.pets.get(&request.pet_id) else {
            return Ok(PetsReadResponse::NotFound(not_found(request.pet_id)));
        };
        let etag = etag(pet);
        if request.if_none_match.as_deref() == Some(etag.as_str()) {
            return Ok(PetsReadResponse::NotModified);
        }
        Ok(PetsReadResponse::Ok { body: pet.clone(), etag })
    }

    async fn create(&self, request: PetsCreateRequest) -> Result<PetsCreateResponse, Error> {
        let mut state = self.state.lock().unwrap();
        let id = state.next_id();
        let pet: Pet = match request.body {
            PetInput::Cat(cat) => state.cat(cat, id).into(),
            PetInput::Dog(dog) => state.dog(dog, id).into(),
        };
        state.pets.insert(id, pet.clone());
        Ok(PetsCreateResponse::Created { body: pet, location: format!("/pets/{id}") })
    }

    async fn update(&self, request: PetsUpdateRequest) -> Result<PetsUpdateResponse, Error> {
        let mut state = self.state.lock().unwrap();
        let Some(pet) = state.pets.get_mut(&request.pet_id) else {
            return Ok(PetsUpdateResponse::NotFound(not_found(request.pet_id)));
        };
        let PetMergePatchUpdate { name, nickname, age, tags, owner: _, status, size, microchip_id, kind, measurements: _, generation: _, birth_date: _, previous_chips: _ } = request.body;
        let current_kind = each!(pet, p => p.kind.to_string());
        if kind != current_kind {
            return Ok(PetsUpdateResponse::Conflict(ApiError {
                code: "kind_mismatch".into(),
                message: format!("pet {} is a {current_kind}, not a {kind}", request.pet_id),
                details: None,
            }));
        }
        each!(pet, p => {
            if let Some(name) = name { p.name = name; }
            if let Some(status) = status { p.status = status; }
            if let Some(nickname) = nickname { p.nickname = nickname.map(Some); }
            merge(&mut p.age, age);
            merge(&mut p.tags, tags);
            merge(&mut p.size, size);
            merge(&mut p.microchip_id, microchip_id);
        });
        Ok(PetsUpdateResponse::Ok(pet.clone()))
    }

    async fn delete(&self, request: PetsDeleteRequest) -> Result<PetsDeleteResponse, Error> {
        let removed = self.state.lock().unwrap().pets.remove(&request.pet_id);
        Ok(match removed {
            Some(_) => PetsDeleteResponse::NoContent,
            None => PetsDeleteResponse::NotFound(not_found(request.pet_id)),
        })
    }

    // `upload_photo` is not overridden: the generated default answers 501 Not Implemented.

    async fn search(&self, request: PetsSearchRequest) -> Result<PetsSearchResponse, Error> {
        let (text, statuses) = match request.body {
            SearchTerm::String(text) => (text, None),
            SearchTerm::SearchFilter(filter) => (filter.text, filter.statuses),
        };
        let state = self.state.lock().unwrap();
        let hits = state
            .pets
            .values()
            .filter(|pet| each!(pet, p => p.name.contains(&text)))
            .filter(|pet| statuses.as_ref().is_none_or(|s| s.contains(&each!(pet, p => p.status))))
            .cloned()
            .collect();
        Ok(PetsSearchResponse::Ok(hits))
    }
}

impl NotificationsApi for PetStore {
    type Error = Error;

    async fn send(&self, request: NotificationsSendRequest) -> Result<NotificationsSendResponse, Error> {
        match request.body {
            Notification::EmailNotification(email) => println!("email to {}: {}", email.address, email.subject),
            Notification::SmsNotification(sms) => println!("sms to {}", sms.phone),
        }
        Ok(NotificationsSendResponse::Accepted)
    }
}

/// Nothing implemented yet: every `TreesApi` operation answers 501, but requests are still
/// parsed and validated against the spec first.
impl TreesApi for PetStore {
    type Error = Error;
}

pub fn app() -> axum::Router {
    router(Arc::new(PetStore::default()))
}
