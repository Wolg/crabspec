//! HTTP-level conformance tests for the generated pet store.
//!
//! The first group reproduces the cases where OpenAPI Generator's `rust-axum` output fails on
//! the same TypeSpec spec (see FINDINGS in the research notes): read-only fields, inheritance,
//! integer enums and recursion.

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Value,
}

async fn send(
    app: &Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
    content_type: &str,
    extra: &[(&str, &str)],
) -> Reply {
    let mut request = Request::builder().method(method).uri(uri);
    if body.is_some() {
        request = request.header("content-type", content_type);
    }
    for (name, value) in extra {
        request = request.header(*name, *value);
    }
    let body = body
        .map(|b| Body::from(b.to_string()))
        .unwrap_or_else(Body::empty);
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Reply {
        status,
        headers,
        body,
    }
}

async fn post(app: &Router, uri: &str, body: Value) -> Reply {
    send(app, "POST", uri, Some(body), "application/json", &[]).await
}

async fn get(app: &Router, uri: &str) -> Reply {
    send(app, "GET", uri, None, "", &[]).await
}

/// The title plus every error message, for "does the error mention X" checks.
fn error_text(reply: &Reply) -> String {
    let mut text = reply.body["title"].as_str().unwrap_or_default().to_string();
    for error in reply.body["errors"].as_array().into_iter().flatten() {
        text.push_str(&format!(
            " | {}: {}",
            error["path"].as_str().unwrap_or_default(),
            error["message"].as_str().unwrap_or_default()
        ));
    }
    text
}

fn error_paths(reply: &Reply) -> Vec<String> {
    reply.body["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| e["path"].as_str().unwrap().to_string())
        .collect()
}

// ------------------------------------------------------------------- where rust-axum fails

#[tokio::test]
async fn create_without_read_only_id_is_accepted() {
    let app = typespec_petstore::app();
    let reply = post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "Tom", "status": "available", "indoor": true}),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    assert!(reply.body["id"].is_i64(), "server assigns the read-only id");
    assert_eq!(
        reply.headers["location"],
        format!("/pets/{}", reply.body["id"])
    );
}

#[tokio::test]
async fn subtype_fields_and_discriminator_survive() {
    let app = typespec_petstore::app();
    let reply = post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "Tom", "status": "available", "indoor": true}),
    )
    .await;
    assert_eq!(reply.body["kind"], "cat");
    assert_eq!(reply.body["indoor"], true);

    let id = reply.body["id"].as_i64().unwrap();
    let read = get(&app, &format!("/pets/{id}")).await;
    assert_eq!(read.status, StatusCode::OK);
    assert_eq!(read.body["kind"], "cat");
    assert_eq!(read.body["indoor"], true);
}

#[tokio::test]
async fn integer_enum_is_a_number_on_the_wire() {
    let app = typespec_petstore::app();
    let reply = post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "Tom", "status": "available", "indoor": false, "size": 2}),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    assert_eq!(reply.body["size"], 2);

    let bad = post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "Tom", "status": "available", "indoor": false, "size": 7}),
    )
    .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn recursive_types_work() {
    let app = typespec_petstore::app();
    let reply = post(
        &app,
        "/pets",
        json!({
            "kind": "dog", "name": "Rex", "status": "available", "goodBoy": true,
            "bestFriend": {"kind": "dog", "name": "Fido", "status": "adopted", "goodBoy": true}
        }),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    assert_eq!(reply.body["bestFriend"]["name"], "Fido");
    assert!(reply.body["bestFriend"]["id"].is_i64());
}

#[tokio::test]
async fn unknown_discriminator_is_rejected() {
    let app = typespec_petstore::app();
    let reply = post(
        &app,
        "/pets",
        json!({"kind": "fish", "name": "Nemo", "status": "available"}),
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(error_text(&reply).contains("fish"), "{}", reply.body);
}

// ------------------------------------------------------------------- validation

#[tokio::test]
async fn body_constraints_are_enforced_with_paths() {
    let app = typespec_petstore::app();
    let reply = post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "", "status": "available", "indoor": true, "age": 41, "owner": {"name": "", "phone": null}}),
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    let mut paths = error_paths(&reply);
    paths.sort();
    assert_eq!(paths, ["body.age", "body.name", "body.owner.name"]);
}

#[tokio::test]
async fn html_like_text_is_data_not_an_attack() {
    let app = typespec_petstore::app();
    let reply = post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "Tom <3 <b>fish</b>", "status": "available", "indoor": true}),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.body["name"], "Tom <3 <b>fish</b>");
}

#[tokio::test]
async fn query_parameters_are_parsed_and_checked() {
    let app = typespec_petstore::app();
    for (name, tags) in [("A", "x,y"), ("B", "x"), ("C", "y")] {
        let tags: Vec<&str> = tags.split(',').collect();
        post(&app, "/pets", json!({"kind": "cat", "name": name, "status": "available", "indoor": true, "tags": tags})).await;
    }
    let all = get(&app, "/pets").await;
    assert_eq!(all.status, StatusCode::OK);
    assert_eq!(all.headers["x-total-count"], "3");

    let both = get(&app, "/pets?tags=x,y").await;
    assert_eq!(
        both.body["items"].as_array().unwrap().len(),
        1,
        "comma-separated array (explode: false)"
    );

    let page = get(&app, "/pets?top=1&skip=1").await;
    assert_eq!(page.body["items"][0]["name"], "B");

    let too_many = get(&app, "/pets?top=500").await;
    assert_eq!(too_many.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_paths(&too_many), ["top"]);

    let not_a_number = get(&app, "/pets?top=lots").await;
    assert_eq!(not_a_number.status, StatusCode::BAD_REQUEST);

    let bad_enum = get(&app, "/pets?status=sleeping").await;
    assert_eq!(bad_enum.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn wrong_content_type_and_malformed_json() {
    let app = typespec_petstore::app();
    let text = send(&app, "POST", "/pets", Some(json!({})), "text/plain", &[]).await;
    assert_eq!(text.status, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let request = Request::post("/pets")
        .header("content-type", "application/json")
        .body(Body::from("{not json"))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

// ------------------------------------------------------------------- responses

#[tokio::test]
async fn typed_errors_headers_and_conditional_requests() {
    let app = typespec_petstore::app();
    let missing = get(&app, "/pets/999").await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.body["code"], "not_found");

    let created = post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "Tom", "status": "available", "indoor": true}),
    )
    .await;
    let id = created.body["id"].as_i64().unwrap();
    let read = get(&app, &format!("/pets/{id}")).await;
    let etag = read.headers["etag"].to_str().unwrap().to_string();

    let again = send(
        &app,
        "GET",
        &format!("/pets/{id}"),
        None,
        "",
        &[("if-none-match", &etag)],
    )
    .await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);

    let deleted = send(&app, "DELETE", &format!("/pets/{id}"), None, "", &[]).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
}

// ------------------------------------------------------------------- merge patch

#[tokio::test]
async fn merge_patch_distinguishes_absent_null_and_value() {
    let app = typespec_petstore::app();
    let created = post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "Tom", "nickname": "Tommy", "age": 3, "status": "available", "indoor": true}),
    )
    .await;
    let uri = format!("/pets/{}", created.body["id"]);
    let patch = |body: Value| {
        send(
            &app,
            "PATCH",
            &uri,
            Some(body),
            "application/merge-patch+json",
            &[],
        )
    };

    // Absent fields stay as they are.
    let renamed = patch(json!({"kind": "cat", "name": "Thomas"})).await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.body);
    assert_eq!(renamed.body["name"], "Thomas");
    assert_eq!(renamed.body["nickname"], "Tommy");
    assert_eq!(renamed.body["age"], 3);

    // null removes a field.
    let cleared = patch(json!({"kind": "cat", "nickname": null, "age": null})).await;
    assert!(cleared.body.get("nickname").is_none(), "{}", cleared.body);
    assert!(cleared.body.get("age").is_none());
    assert_eq!(cleared.body["name"], "Thomas");

    let wrong_kind = patch(json!({"kind": "dog"})).await;
    assert_eq!(wrong_kind.status, StatusCode::CONFLICT);
}

// ------------------------------------------------------------------- unions

#[tokio::test]
async fn discriminated_union_without_tag_field_in_variants() {
    let app = typespec_petstore::app();
    let email = post(
        &app,
        "/notifications",
        json!({"type": "email", "address": "a@b.c", "subject": "hi"}),
    )
    .await;
    assert_eq!(email.status, StatusCode::ACCEPTED);
    let untagged = post(
        &app,
        "/notifications",
        json!({"address": "a@b.c", "subject": "hi"}),
    )
    .await;
    assert_eq!(untagged.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn untagged_union_of_string_and_object() {
    let app = typespec_petstore::app();
    post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "Tom", "status": "available", "indoor": true}),
    )
    .await;
    post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "Tim", "status": "adopted", "indoor": true}),
    )
    .await;

    let by_text = post(&app, "/pets/search", json!("T")).await;
    assert_eq!(by_text.body.as_array().unwrap().len(), 2);

    let by_filter = post(
        &app,
        "/pets/search",
        json!({"text": "T", "statuses": ["adopted"]}),
    )
    .await;
    assert_eq!(by_filter.body.as_array().unwrap().len(), 1);
    assert_eq!(by_filter.body[0]["name"], "Tim");
}

// ------------------------------------------------------------------- presence and null

#[tokio::test]
async fn required_nullable_and_optional_nullable_fields() {
    let app = typespec_petstore::app();
    let cat = |owner: Value| json!({"kind": "cat", "name": "Tom", "status": "available", "indoor": true, "owner": owner});

    // `phone` is required but nullable: null is fine, a missing key is not.
    let with_null = post(&app, "/pets", cat(json!({"name": "Ann", "phone": null}))).await;
    assert_eq!(with_null.status, StatusCode::CREATED, "{}", with_null.body);
    assert_eq!(with_null.body["owner"]["phone"], Value::Null);
    assert!(
        with_null.body["owner"]
            .as_object()
            .unwrap()
            .contains_key("phone"),
        "null is sent, not dropped"
    );

    let missing = post(&app, "/pets", cat(json!({"name": "Ann"}))).await;
    assert_eq!(missing.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(error_text(&missing).contains("phone"), "{}", missing.body);

    // `email` is optional and not nullable: absent is fine, null is not.
    let null_email = post(
        &app,
        "/pets",
        cat(json!({"name": "Ann", "phone": "1", "email": null})),
    )
    .await;
    assert_eq!(null_email.status, StatusCode::UNPROCESSABLE_ENTITY);

    // `nickname` is optional and nullable: absent, null and a value are three states.
    let with_value = post(&app, "/pets", cat(json!({"name": "Ann", "phone": "1"}))).await;
    assert!(with_value.body.get("nickname").is_none());
}

// ------------------------------------------------------------------- shapes from real specs

fn cat_with(extra: Value) -> Value {
    let mut cat = json!({"kind": "cat", "name": "Tom", "status": "available", "indoor": true});
    cat.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    cat
}

#[tokio::test]
async fn typed_maps_are_typed_and_validated() {
    let app = typespec_petstore::app();
    let ok = post(
        &app,
        "/pets",
        cat_with(json!({"measurements": {"weight": {"value": 4.5, "unit": "kg"}}})),
    )
    .await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);
    assert_eq!(ok.body["measurements"]["weight"]["value"], 4.5);

    let negative = post(
        &app,
        "/pets",
        cat_with(json!({"measurements": {"weight": {"value": -1, "unit": "kg"}}})),
    )
    .await;
    assert_eq!(negative.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error_paths(&negative), ["body.measurements.weight.value"]);

    let wrong_type = post(
        &app,
        "/pets",
        cat_with(json!({"measurements": {"weight": {"value": "lots", "unit": "kg"}}})),
    )
    .await;
    assert_eq!(wrong_type.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        error_paths(&wrong_type),
        ["body.measurements.weight.value"],
        "{}",
        wrong_type.body
    );
}

#[tokio::test]
async fn sized_integer_union_picks_the_variant_that_validates() {
    let app = typespec_petstore::app();
    for (generation, expected) in [
        (json!(5), StatusCode::CREATED),
        (json!(-1), StatusCode::CREATED),
        (json!(255), StatusCode::CREATED),
    ] {
        let reply = post(&app, "/pets", cat_with(json!({"generation": generation}))).await;
        assert_eq!(
            reply.status, expected,
            "generation {generation}: {}",
            reply.body
        );
        assert_eq!(reply.body["generation"], generation);
    }
    for generation in [json!(256), json!(-7)] {
        let reply = post(&app, "/pets", cat_with(json!({"generation": generation}))).await;
        assert_eq!(
            reply.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "generation {generation} must be rejected"
        );
    }
}

#[tokio::test]
async fn boolean_literal_accepts_only_its_value() {
    let app = typespec_petstore::app();
    let yes = post(&app, "/pets", cat_with(json!({"purrs": true}))).await;
    assert_eq!(yes.status, StatusCode::CREATED);
    assert_eq!(yes.body["purrs"], true);
    let no = post(&app, "/pets", cat_with(json!({"purrs": false}))).await;
    assert_eq!(no.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn error_messages_say_what_was_expected() {
    let app = typespec_petstore::app();
    let reply = get(&app, "/pets?top=abc").await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        reply.body["title"],
        "invalid query parameter `top`: expected an integer, got `abc`"
    );

    let typed = post(&app, "/pets", cat_with(json!({"age": "old"}))).await;
    assert_eq!(error_paths(&typed), ["body.age"]);
    assert!(
        !error_text(&typed).contains("line 1"),
        "no parser positions: {}",
        typed.body
    );
}

#[tokio::test]
async fn unimplemented_operations_answer_501() {
    let app = typespec_petstore::app();
    // A binary photo: TypeSpec's `HttpPart<File>` is a file part.
    let mut body = b"--x\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"p.png\"\r\nContent-Type: image/png\r\n\r\n".to_vec();
    body.extend_from_slice(&[0x89, b'P', b'N', b'G', 0xff, 0x00]);
    body.extend_from_slice(b"\r\n--x--\r\n");
    let request = Request::post("/pets/1/photo")
        .header("content-type", "multipart/form-data; boundary=x")
        .body(Body::from(body))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_IMPLEMENTED);
    // Without the required photo, it never reaches the handler.
    let request = Request::post("/pets/1/photo")
        .header("content-type", "multipart/form-data; boundary=x")
        .body(Body::from("--x--"))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}

// ------------------------------------------------------------------- review regressions

#[tokio::test]
async fn deeply_nested_union_body_is_answered_quickly() {
    let app = typespec_petstore::app();
    // 40 levels where every variant parses but fails validation (`n` must be >= 0).
    let mut tree = json!({"n": -1});
    for _ in 0..40 {
        tree = json!({"n": -1, "child": tree});
    }
    let started = std::time::Instant::now();
    let reply = post(&app, "/trees", tree).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn undeclared_response_headers_come_from_the_context() {
    let app = typespec_petstore::app();
    let created = post(&app, "/pets", json!({"kind": "cat", "name": "Tom", "status": "available", "indoor": true})).await;
    let reply = get(&app, &format!("/pets/{}", created.body["id"])).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.headers["cache-control"], "no-cache");
    let cookies: Vec<_> = reply.headers.get_all("set-cookie").iter().collect();
    assert_eq!(cookies, ["seen=1", "theme=dark"]);
    // Also on responses that aren't 200.
    assert_eq!(get(&app, "/pets/999").await.headers["cache-control"], "no-cache");
}

#[tokio::test]
async fn axums_body_limit_applies() {
    let app = typespec_petstore::app().layer(axum::extract::DefaultBodyLimit::max(16));
    let reply = post(&app, "/pets", json!({"kind": "cat", "name": "a name long enough", "status": "available", "indoor": true})).await;
    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(reply.body["title"].is_string(), "a JSON problem: {}", reply.body);
}

#[tokio::test]
async fn malformed_leaf_under_nested_unions_is_answered_quickly() {
    let app = typespec_petstore::app();
    // Under the nesting limit, but the leaf parses as no variant: every level fails, and
    // without a shared budget each parent would retry its other variants on the same subtree.
    let mut tree = json!({"n": "not a number"});
    for _ in 0..25 {
        tree = json!({"n": 1, "child": tree});
    }
    let started = std::time::Instant::now();
    let reply = post(&app, "/trees", tree).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn map_keys_with_separators_keep_their_error_path() {
    let app = typespec_petstore::app();
    let reply = post(
        &app,
        "/pets",
        cat_with(json!({"measurements": {"a: b": {"value": "x", "unit": "kg"}}})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        error_paths(&reply),
        ["body.measurements.a: b.value"],
        "{}",
        reply.body
    );
    assert!(
        !reply.body.to_string().contains('\u{1}'),
        "internal marker leaked: {}",
        reply.body
    );
}

// ------------------------------------------------------------------- patterns, formats, cookies

#[tokio::test]
async fn patterns_are_enforced() {
    let app = typespec_petstore::app();
    let ok = post(
        &app,
        "/pets",
        cat_with(json!({"microchipId": "900123456789012"})),
    )
    .await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);
    let short = post(&app, "/pets", cat_with(json!({"microchipId": "123"}))).await;
    assert_eq!(short.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error_paths(&short), ["body.microchipId"]);
    assert!(
        error_text(&short).contains(r"^\d{15}$"),
        "the spec's own pattern is reported: {}",
        short.body
    );
}

#[tokio::test]
async fn dates_and_uuids_are_checked() {
    let app = typespec_petstore::app();
    let leap = post(&app, "/pets", cat_with(json!({"birthDate": "2024-02-29"}))).await;
    assert_eq!(leap.status, StatusCode::CREATED, "{}", leap.body);
    for bad in [
        "2026-02-30",
        "2026-13-01",
        "05/12/2026",
        "2026-12-05T10:00:00Z",
    ] {
        let reply = post(&app, "/pets", cat_with(json!({"birthDate": bad}))).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert_eq!(error_paths(&reply), ["body.birthDate"], "{bad}");
    }

    assert_eq!(
        get(&app, "/pets?since=2026-12-05T10:00:00Z").await.status,
        StatusCode::OK
    );
    assert_eq!(
        get(&app, "/pets?since=2026-12-05T10:00:00.123%2B01:00")
            .await
            .status,
        StatusCode::OK
    );
    let bad_time = get(&app, "/pets?since=yesterday").await;
    assert_eq!(bad_time.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_paths(&bad_time), ["since"]);

    assert_eq!(
        get(&app, "/pets?ownerId=5f0c2f7e-1d7b-4a8e-b0b4-2f9a6c3e7d10")
            .await
            .status,
        StatusCode::OK
    );
    let bad_uuid = get(&app, "/pets?ownerId=42").await;
    assert_eq!(bad_uuid.status, StatusCode::BAD_REQUEST);
    assert_eq!(error_paths(&bad_uuid), ["ownerId"]);
}

#[tokio::test]
async fn cookie_parameters_are_parsed() {
    let app = typespec_petstore::app();
    post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "Tom", "status": "available", "indoor": true}),
    )
    .await;
    post(
        &app,
        "/pets",
        json!({"kind": "cat", "name": "Tim", "status": "adopted", "indoor": true}),
    )
    .await;

    let adopted = send(
        &app,
        "GET",
        "/pets",
        None,
        "",
        &[("cookie", "theme=dark; default-status=adopted")],
    )
    .await;
    assert_eq!(adopted.status, StatusCode::OK);
    assert_eq!(adopted.body["items"].as_array().unwrap().len(), 1);
    assert_eq!(adopted.body["items"][0]["name"], "Tim");

    // The query wins over the cookie.
    let available = send(
        &app,
        "GET",
        "/pets?status=available",
        None,
        "",
        &[("cookie", "default-status=adopted")],
    )
    .await;
    assert_eq!(available.body["items"][0]["name"], "Tom");

    let bad = send(
        &app,
        "GET",
        "/pets",
        None,
        "",
        &[("cookie", "default-status=sleeping")],
    )
    .await;
    assert_eq!(bad.status, StatusCode::BAD_REQUEST);
    assert!(
        error_text(&bad).contains("cookie parameter `default-status`"),
        "{}",
        bad.body
    );
}

// ------------------------------------------------------------------- pattern/format review fixes

#[tokio::test]
async fn patterns_follow_json_schema_semantics() {
    let app = typespec_petstore::app();
    // Arabic-Indic digits are Unicode digits, but JSON Schema's `\d` is ASCII only.
    let arabic = post(
        &app,
        "/pets",
        cat_with(json!({"microchipId": "٩٠٠١٢٣٤٥٦٧٨٩٠١٢"})),
    )
    .await;
    assert_eq!(arabic.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn constraints_next_to_a_ref_add_to_the_target() {
    let app = typespec_petstore::app();
    // `@maxLength(15)` at the use site must not switch off the scalar's own pattern.
    let letters = post(
        &app,
        "/pets",
        cat_with(json!({"microchipId": "ABCDEFGHIJKLMNO"})),
    )
    .await;
    assert_eq!(letters.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error_paths(&letters), ["body.microchipId"]);
}

#[tokio::test]
async fn array_items_are_validated() {
    let app = typespec_petstore::app();
    let ok = post(
        &app,
        "/pets",
        cat_with(json!({"previousChips": ["900123456789012", "900123456789013"]})),
    )
    .await;
    assert_eq!(ok.status, StatusCode::CREATED, "{}", ok.body);
    let bad = post(
        &app,
        "/pets",
        cat_with(json!({"previousChips": ["900123456789012", "nope"]})),
    )
    .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error_paths(&bad), ["body.previousChips[1]"]);
}

#[tokio::test]
async fn empty_cookie_is_a_value_not_absence() {
    let app = typespec_petstore::app();
    // `default-status=` is an empty (invalid) status, not a missing cookie.
    let reply = send(
        &app,
        "GET",
        "/pets",
        None,
        "",
        &[("cookie", "default-status=")],
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
}

#[tokio::test]
async fn date_time_edge_cases() {
    let app = typespec_petstore::app();
    for (since, ok) in [
        ("2026-12-31T23:59:60Z", true),
        ("2027-01-01T00:59:60%2B01:00", true),
        ("2026-12-05T12:34:60Z", false),
        ("2026-12-05%2013:02:00Z", false),
        ("2026-12-05t13:02:00z", true),
    ] {
        let reply = get(&app, &format!("/pets?since={since}")).await;
        let expected = if ok {
            StatusCode::OK
        } else {
            StatusCode::BAD_REQUEST
        };
        assert_eq!(reply.status, expected, "since={since}: {}", reply.body);
    }
}

#[test]
fn validation_messages_read_naturally() {
    use typespec_petstore::api::rt::{Path, ValidationError, check_items, check_length};
    let messages = |check: &dyn Fn(&mut Vec<ValidationError>)| {
        let mut errors = Vec::new();
        check(&mut errors);
        errors.into_iter().map(|e| e.message).collect::<Vec<_>>()
    };
    let at = Path::Root("name");
    for (len, min, max, expected) in [
        (0, Some(1), None, "must not be empty"),
        (1, Some(2), None, "must be at least 2 characters long"),
        (2, None, Some(1), "must be at most 1 character long"),
        (5, None, Some(3), "must be at most 3 characters long"),
    ] {
        assert_eq!(
            messages(&|e| check_length(&at, len, min, max, e)),
            [expected],
            "{len} {min:?} {max:?}"
        );
    }
    for (len, min, max, expected) in [
        (0, Some(1), None, "must not be empty"),
        (1, Some(3), None, "must have at least 3 items"),
        (2, None, Some(1), "must have at most 1 item"),
    ] {
        assert_eq!(
            messages(&|e| check_items(&at, len, min, max, e)),
            [expected],
            "{len} {min:?} {max:?}"
        );
    }
    assert!(messages(&|e| check_length(&at, 0, Some(0), Some(0), e)).is_empty());
}
