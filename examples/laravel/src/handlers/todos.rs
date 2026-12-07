//! `TodosApi`: one method per operation. The signatures came from `crabspec scaffold`;
//! the bodies are the only hand-written part of the API.

use super::App;
use crate::api::models::{NotFound, Todo};
use crate::api::rt::{self, Ctx};
use crate::api::server::*;

fn not_found(id: i64) -> NotFound {
    NotFound {
        message: format!("no todo {id}"),
    }
}

impl TodosApi for App {
    type Error = rt::Error;

    /// `GET /todos`: `limit` is already within 1..=100 and defaults to 20.
    async fn list(&self, _ctx: Ctx, request: ListRequest) -> Result<ListResponse, Self::Error> {
        let store = self.store.lock().unwrap();
        let todos = store
            .todos
            .values()
            .filter(|todo| request.done.is_none_or(|done| todo.done == done))
            .take(request.limit as usize)
            .cloned()
            .collect();
        Ok(ListResponse::Ok(todos))
    }

    /// `POST /todos`: the title is already a string of 1 to 200 characters.
    async fn create(&self, _ctx: Ctx, request: CreateRequest) -> Result<CreateResponse, Self::Error> {
        let mut store = self.store.lock().unwrap();
        store.next_id += 1;
        let todo = Todo {
            id: store.next_id,
            title: request.body.title,
            // The spec's `default: false`: defaults are applied to parameters, not body fields.
            done: request.body.done.unwrap_or(false),
        };
        store.todos.insert(todo.id, todo.clone());
        Ok(CreateResponse::created(todo.clone()).with_location(format!("/api/todos/{}", todo.id)))
    }

    /// `GET /todos/{id}`
    async fn read(&self, _ctx: Ctx, request: ReadRequest) -> Result<ReadResponse, Self::Error> {
        let store = self.store.lock().unwrap();
        Ok(match store.todos.get(&request.id) {
            Some(todo) => ReadResponse::Ok(todo.clone()),
            None => ReadResponse::NotFound(not_found(request.id)),
        })
    }

    /// `PATCH /todos/{id}`
    async fn update(&self, _ctx: Ctx, request: UpdateRequest) -> Result<UpdateResponse, Self::Error> {
        let mut store = self.store.lock().unwrap();
        let Some(todo) = store.todos.get_mut(&request.id) else {
            return Ok(UpdateResponse::NotFound(not_found(request.id)));
        };
        if let Some(title) = request.body.title {
            todo.title = title;
        }
        if let Some(done) = request.body.done {
            todo.done = done;
        }
        Ok(UpdateResponse::Ok(todo.clone()))
    }

    /// `DELETE /todos/{id}`
    async fn delete(&self, _ctx: Ctx, request: DeleteRequest) -> Result<DeleteResponse, Self::Error> {
        let mut store = self.store.lock().unwrap();
        Ok(match store.todos.remove(&request.id) {
            Some(_) => DeleteResponse::NoContent,
            None => DeleteResponse::NotFound(not_found(request.id)),
        })
    }
}
