//! The crabspec-generated API, served by Laravel: requests go through Laravel's HTTP stack
//! and its `api` middleware group, then crabspec's parsing and validation, then the handlers.

use laravel::testing::prelude::*;

#[laravel::test]
async fn todos_round_trip(app: Application) {
    // `done` is optional on create and defaults to false.
    app.post("/api/todos")
        .json(json!({ "title": "Ship crabspec" }))
        .await
        .assert_status(201)
        .assert_header("location", "/api/todos/1")
        .assert_json(json!({ "id": 1, "title": "Ship crabspec", "done": false }));

    app.patch("/api/todos/1")
        .json(json!({ "done": true }))
        .await
        .assert_ok();
    app.get("/api/todos?done=true")
        .await
        .assert_ok()
        .assert_json(json!([{ "id": 1, "title": "Ship crabspec", "done": true }]));

    app.delete("/api/todos/1").await.assert_status(204);
    app.get("/api/todos/1")
        .await
        .assert_status(404)
        .assert_json(json!({ "message": "no todo 1" }));
}

#[laravel::test]
async fn the_spec_is_enforced_before_handlers_run(app: Application) {
    // An empty title breaks `minLength: 1`.
    app.post("/api/todos")
        .json(json!({ "title": "" }))
        .await
        .assert_status(422);
    // A todo is an object, not an array of its fields.
    app.post("/api/todos")
        .json(json!(["Ship it", false]))
        .await
        .assert_status(422);
    // A title must be a string.
    app.post("/api/todos")
        .json(json!({ "title": 5 }))
        .await
        .assert_status(422);
    // `limit` must be 1..=100, and ids are integers.
    app.get("/api/todos?limit=0").await.assert_status(400);
    app.get("/api/todos/abc").await.assert_status(400);
}

#[laravel::test]
async fn laravel_still_serves_its_own_routes(app: Application) {
    app.get("/").await.assert_ok();
}
