//! Paymenter's admin API through Laravel's HTTP stack and test client: auth, JSON:API
//! envelopes, pagination, filters, includes, validation and 404s.

use app::handlers::ADMIN_TOKEN;
use laravel::testing::prelude::*;

fn bearer() -> String {
    format!("Bearer {ADMIN_TOKEN}")
}

#[laravel::test]
async fn invoices_and_items_round_trip(app: Application) {
    let invoice = app
        .post("/api/v1/admin/invoices")
        .header("authorization", bearer())
        .json(json!({ "user_id": 7, "currency_code": "EUR", "status": "pending" }))
        .await;
    invoice.assert_ok().assert_json_path("data.type", json!("invoices"));
    invoice.assert_json_path("data.attributes.status", json!("pending"));
    invoice.assert_json_path("data.relationships.user.data.id", json!("7"));

    app.post("/api/v1/admin/invoice-items")
        .header("authorization", bearer())
        .json(json!({ "invoice_id": 1, "description": "Hosting, December", "price": 12.5, "quantity": 2 }))
        .await
        .assert_ok()
        .assert_json_path("data.attributes.price", json!("12.50"));

    // `include=items` adds the items as JSON:API `included` resources.
    let shown = app.get("/api/v1/admin/invoices/1?include=items").header("authorization", bearer()).await;
    shown.assert_ok();
    shown.assert_json_path("data.relationships.items.data.0.id", json!("1"));
    shown.assert_json_path("included.0.type", json!("invoiceItems"));

    // PUT sends only what changes; `due_at: null` would clear the due date.
    app.put("/api/v1/admin/invoices/1")
        .header("authorization", bearer())
        .json(json!({ "status": "paid" }))
        .await
        .assert_ok()
        .assert_json_path("data.attributes.status", json!("paid"));

    app.delete("/api/v1/admin/invoices/1").header("authorization", bearer()).await.assert_status(204);
    app.get("/api/v1/admin/invoice-items/1")
        .header("authorization", bearer())
        .await
        .assert_status(404)
        .assert_json_path("message", json!("No query results for model [Paymenter\\Models\\InvoiceItem] 1"));
}

#[laravel::test]
async fn a_partial_put_keeps_fields_it_leaves_out(app: Application) {
    // `status` has a spec default (`pending`), but leaving it out of a PUT doesn't reset it:
    // crabspec keeps "left out" apart from "sent the default".
    app.post("/api/v1/admin/invoices")
        .header("authorization", bearer())
        .json(json!({ "user_id": 7, "currency_code": "EUR", "status": "paid" }))
        .await
        .assert_ok();
    app.put("/api/v1/admin/invoices/1")
        .header("authorization", bearer())
        .json(json!({ "currency_code": "USD" }))
        .await
        .assert_ok()
        .assert_json_path("data.attributes.currency_code", json!("USD"))
        .assert_json_path("data.attributes.status", json!("paid"));
}

#[laravel::test]
async fn lists_paginate_and_filter_like_laravel(app: Application) {
    for status in ["paid", "pending", "paid"] {
        app.post("/api/v1/admin/invoices")
            .header("authorization", bearer())
            .json(json!({ "user_id": 1, "currency_code": "USD", "status": status }))
            .await
            .assert_ok();
    }
    let page = app.get("/api/v1/admin/invoices?per_page=2&page=2").header("authorization", bearer()).await;
    page.assert_ok();
    page.assert_json_path("meta.current_page", json!(2));
    page.assert_json_path("meta.from", json!(3));
    page.assert_json_path("links.prev", json!("/api/v1/admin/invoices?per_page=2&page=1"));

    let paid = app.get("/api/v1/admin/invoices?filter[status]=paid").header("authorization", bearer()).await;
    paid.assert_ok();
    paid.assert_json_path("meta.to", json!(2));

    // Following `next` keeps the filter and page size: it's the second paid invoice.
    let first = app.get("/api/v1/admin/invoices?filter[status]=paid&per_page=1").header("authorization", bearer()).await;
    let next = first.json()["links"]["next"].as_str().unwrap().to_string();
    let second = app.get(&next).header("authorization", bearer()).await;
    second.assert_ok();
    second.assert_json_path("meta.current_page", json!(2));
    second.assert_json_path("meta.per_page", json!(1));
    second.assert_json_path("data.0.attributes.status", json!("paid"));
    second.assert_json_path("data.0.id", json!("3"));
}

#[laravel::test]
async fn the_spec_is_enforced_before_handlers_run(app: Application) {
    // No token, or a wrong one: 401 before anything else.
    app.get("/api/v1/admin/invoices").await.assert_status(401);
    app.get("/api/v1/admin/invoices").header("authorization", "Bearer 2|stolen").await.assert_status(401);
    // `status` must be one of the spec's values, `due_at` a date-time.
    app.post("/api/v1/admin/invoices")
        .header("authorization", bearer())
        .json(json!({ "user_id": 1, "currency_code": "USD", "status": "refunded" }))
        .await
        .assert_status(422);
    app.post("/api/v1/admin/invoices")
        .header("authorization", bearer())
        .json(json!({ "user_id": 1, "currency_code": "USD", "status": "paid", "due_at": "tomorrow" }))
        .await
        .assert_status(422);
    // Path ids are integers.
    app.get("/api/v1/admin/invoices/abc").header("authorization", bearer()).await.assert_status(400);
    // Business rules stay in handlers: the invoice must exist (Laravel's `exists:` rule).
    app.post("/api/v1/admin/invoice-items")
        .header("authorization", bearer())
        .json(json!({ "invoice_id": 99, "description": "x", "price": 1, "quantity": 1 }))
        .await
        .assert_status(422)
        .assert_json_path("errors.invoice_id.0", json!("The selected invoice id is invalid."));
}

#[laravel::test]
async fn extreme_pages_are_empty_not_crashes(app: Application) {
    let url = format!("/api/v1/admin/invoices?page={}&per_page={}", i64::MAX, i64::MAX);
    app.get(&url).header("authorization", bearer()).await.assert_ok().assert_json_path("data", json!([]));
    // The store is still usable afterwards (a panic would have poisoned its lock).
    app.get("/api/v1/admin/invoices").header("authorization", bearer()).await.assert_ok();
}

#[laravel::test]
async fn unported_resources_answer_501(app: Application) {
    app.get("/api/v1/admin/tickets").header("authorization", bearer()).await.assert_status(501);
}
