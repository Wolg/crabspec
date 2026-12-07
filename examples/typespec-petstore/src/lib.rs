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
use api::rt::{Ctx, Error, NotImplemented};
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

impl PetsApi for PetStore {
    type Error = Error;

    async fn list(&self, _ctx: Ctx, request: PetsListRequest) -> Result<PetsListResponse, Error> {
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
        Ok(PetsListResponse::ok(PetsListOkBody { items, next_link: None }).with_x_total_count(total))
    }

    async fn read(&self, ctx: Ctx, request: PetsReadRequest) -> Result<PetsReadResponse, Error> {
        // A header the spec doesn't declare, added through the context.
        ctx.add_response_header(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
        // Repeated headers are all sent.
        ctx.add_response_header(axum::http::header::SET_COOKIE, axum::http::HeaderValue::from_static("seen=1"));
        ctx.add_response_header(axum::http::header::SET_COOKIE, axum::http::HeaderValue::from_static("theme=dark"));
        let state = self.state.lock().unwrap();
        let Some(pet) = state.pets.get(&request.pet_id) else {
            return Ok(PetsReadResponse::not_found(not_found(request.pet_id)));
        };
        let etag = etag(pet);
        if request.if_none_match.as_deref() == Some(etag.as_str()) {
            return Ok(PetsReadResponse::not_modified());
        }
        Ok(PetsReadResponse::ok(pet.clone(), etag))
    }

    async fn create(&self, _ctx: Ctx, request: PetsCreateRequest) -> Result<PetsCreateResponse, Error> {
        let mut state = self.state.lock().unwrap();
        let id = state.next_id();
        let pet: Pet = match request.body {
            PetInput::Cat(cat) => state.cat(cat, id).into(),
            PetInput::Dog(dog) => state.dog(dog, id).into(),
        };
        state.pets.insert(id, pet.clone());
        Ok(PetsCreateResponse::created(pet, format!("/pets/{id}")))
    }

    async fn update(&self, _ctx: Ctx, request: PetsUpdateRequest) -> Result<PetsUpdateResponse, Error> {
        let mut state = self.state.lock().unwrap();
        let Some(pet) = state.pets.get_mut(&request.pet_id) else {
            return Ok(PetsUpdateResponse::not_found(not_found(request.pet_id)));
        };
        let PetMergePatchUpdate { name, nickname, age, tags, owner: _, status, size, microchip_id, kind, measurements: _, generation: _, birth_date: _, previous_chips: _ } = request.body;
        let current_kind = each!(pet, p => p.kind.to_string());
        if kind != current_kind {
            return Ok(PetsUpdateResponse::conflict(ApiError {
                code: "kind_mismatch".into(),
                message: format!("pet {} is a {current_kind}, not a {kind}", request.pet_id),
                details: None,
            }));
        }
        // JSON merge patch: a value replaces, `null` clears, a missing key leaves it alone.
        each!(pet, p => {
            if let Some(name) = name { p.name = name; }
            if let Some(status) = status { p.status = status; }
            nickname.merge(&mut p.nickname);
            age.patch(&mut p.age);
            tags.patch(&mut p.tags);
            size.patch(&mut p.size);
            microchip_id.patch(&mut p.microchip_id);
        });
        Ok(PetsUpdateResponse::ok(pet.clone()))
    }

    async fn delete(&self, _ctx: Ctx, request: PetsDeleteRequest) -> Result<PetsDeleteResponse, Error> {
        let removed = self.state.lock().unwrap().pets.remove(&request.pet_id);
        Ok(match removed {
            Some(_) => PetsDeleteResponse::no_content(),
            None => PetsDeleteResponse::not_found(not_found(request.pet_id)),
        })
    }

    /// Not served yet: answers 501, after the request has been parsed and validated.
    async fn upload_photo(&self, _ctx: Ctx, _request: PetsUploadPhotoRequest) -> Result<PetsUploadPhotoResponse, Error> {
        Err(NotImplemented("PetsApi::upload_photo").into())
    }

    async fn search(&self, _ctx: Ctx, request: PetsSearchRequest) -> Result<PetsSearchResponse, Error> {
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
        Ok(PetsSearchResponse::ok(hits))
    }
}

impl NotificationsApi for PetStore {
    type Error = Error;

    async fn send(&self, _ctx: Ctx, request: NotificationsSendRequest) -> Result<NotificationsSendResponse, Error> {
        match request.body {
            Notification::EmailNotification(email) => println!("email to {}: {}", email.address, email.subject),
            Notification::SmsNotification(sms) => println!("sms to {}", sms.phone),
        }
        Ok(NotificationsSendResponse::accepted())
    }
}

/// Nothing implemented yet: `plant` answers 501, but requests are still parsed and validated
/// against the spec first.
impl TreesApi for PetStore {
    type Error = Error;

    async fn plant(&self, _ctx: Ctx, _request: TreesPlantRequest) -> Result<TreesPlantResponse, Error> {
        Err(NotImplemented("TreesApi::plant").into())
    }
}

pub fn app() -> axum::Router {
    router(Arc::new(PetStore::default()))
}
