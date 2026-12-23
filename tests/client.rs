//! The generated client (`--client`) against the generated server: `tests/fixtures/client.yaml`
//! is generated with both into a crate whose tests call every operation through the client,
//! in process (a closure transport around the router) and once over localhost with reqwest.
//! Run with validated `String`s and with `--format-types chrono,uuid`.

use std::path::{Path, PathBuf};
use std::process::Command;

fn work_dir() -> PathBuf {
    let dir = std::env::var_os("CRABSPEC_FIXTURE_DIR").map_or_else(
        || std::env::temp_dir().join("crabspec-fixture-crates"),
        std::path::PathBuf::from,
    );
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Generated crates use reqwest without its default TLS stack: the tests talk plain HTTP and
/// build faster.
fn light_reqwest(manifest: &Path) {
    let text = std::fs::read_to_string(manifest).unwrap();
    let text = text.replace(
        "reqwest = \"0.13\"",
        "reqwest = { version = \"0.13\", default-features = false }",
    );
    std::fs::write(manifest, text).unwrap();
}

fn check(name: &str, format_types: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let spec = std::fs::read_to_string(root.join("tests/fixtures/client.yaml")).unwrap();
    let crate_name = name.replace('-', "_");
    let output = crabspec::generate(
        &spec,
        &crabspec::Options {
            crate_name: crate_name.clone(),
            module_only: false,
            command: None,
            format_types: crabspec::FormatTypes::parse(format_types).unwrap(),
            client: true,
            client_only: false,
        },
    )
    .unwrap();
    let out = work_dir().join(name);
    let _ = std::fs::remove_dir_all(out.join("src"));
    let _ = std::fs::remove_dir_all(out.join("tests"));
    for (relative, contents) in &output.files {
        let path = out.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    let manifest = out.join("Cargo.toml");
    light_reqwest(&manifest);
    let deps = "\n[dev-dependencies]\ntokio = { version = \"1\", features = [\"macros\", \"rt\", \"net\", \"io-util\", \"time\"] }\ntower = { version = \"0.5\", features = [\"util\"] }\n";
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, text + deps).unwrap();
    std::fs::create_dir_all(out.join("tests")).unwrap();
    std::fs::write(
        out.join("tests/round_trip.rs"),
        BEHAVIOUR.replace("CRATE", &crate_name),
    )
    .unwrap();
    for args in [
        &["clippy", "--quiet", "--all-targets", "--", "-D", "warnings"][..],
        &["test", "--quiet"][..],
    ] {
        let result = Command::new(env!("CARGO"))
            .args(args)
            .current_dir(&out)
            .env("CARGO_TARGET_DIR", work_dir().join("target"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{name}: `cargo {}` failed:\n{}\n{}",
            args[0],
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

#[test]
fn client_round_trips_with_strings() {
    check("client-strings", "");
}

#[test]
fn client_round_trips_with_typed_formats() {
    check("client-typed", "chrono,uuid");
}

#[test]
fn without_client_nothing_changes_and_module_mode_names_the_dependency() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let spec = std::fs::read_to_string(root.join("tests/fixtures/client.yaml")).unwrap();
    let options = |client| crabspec::Options {
        crate_name: "api".into(),
        module_only: true,
        command: None,
        format_types: Default::default(),
        client,
        client_only: false,
    };
    let plain = crabspec::generate(&spec, &options(false)).unwrap();
    let with = crabspec::generate(&spec, &options(true)).unwrap();
    assert!(
        plain
            .files
            .iter()
            .all(|(path, _)| !path.starts_with("client/"))
    );
    assert!(plain.warnings.iter().all(|w| !w.contains("reqwest")));
    assert!(with.files.iter().any(|(path, _)| path == "client/mod.rs"));
    assert!(with.files.iter().any(|(path, _)| path == "client/items.rs"));
    assert!(
        with.warnings
            .iter()
            .any(|w| w.contains("reqwest = \"0.13\""))
    );
    // Only `mod.rs` (which declares `client`), `AGENTS.md` (which lists it) and the new
    // files differ: the server, models and runtime are the same.
    for (path, contents) in &plain.files {
        let other = &with.files.iter().find(|(p, _)| p == path).unwrap().1;
        assert!(
            path == "mod.rs" || path == "AGENTS.md" || other == contents,
            "{path} changed"
        );
    }
}

/// `--client-only` on the same spec, with typed formats and raw bodies: the crate builds
/// without warnings, has no axum anywhere in its dependency tree, and its client works
/// against a transport that answers like the server.
#[test]
fn client_only_has_no_axum() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let spec = std::fs::read_to_string(root.join("tests/fixtures/client.yaml")).unwrap();
    // Tags named like the crates the client imports: their modules must not shadow them.
    let spec = spec.replacen(
        "paths:\n",
        "paths:\n  /shadow-bytes:\n    get:\n      tags: [bytes]\n      operationId: shadowBytes\n      responses:\n        \"204\": {description: ok}\n  /shadow-http:\n    get:\n      tags: [http]\n      operationId: shadowHttp\n      responses:\n        \"204\": {description: ok}\n",
        1,
    );
    let name = "client-only";
    let output = crabspec::generate(
        &spec,
        &crabspec::Options {
            crate_name: name.replace('-', "_"),
            module_only: false,
            command: None,
            format_types: crabspec::FormatTypes::parse("chrono,uuid").unwrap(),
            client: false,
            client_only: true,
        },
    )
    .unwrap();
    assert!(
        output
            .files
            .iter()
            .all(|(path, _)| !path.starts_with("src/server/"))
    );
    // Comments may mention axum (e.g. as a test transport); code and manifests may not.
    for (path, contents) in &output.files {
        let code = contents
            .lines()
            .filter(|l| !l.trim_start().starts_with("//") && !path.ends_with(".md"));
        for line in code {
            assert!(!line.contains("axum"), "{path} uses axum: {line}");
        }
    }
    let out = work_dir().join(name);
    let _ = std::fs::remove_dir_all(out.join("src"));
    let _ = std::fs::remove_dir_all(out.join("tests"));
    for (relative, contents) in &output.files {
        let path = out.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    let manifest = out.join("Cargo.toml");
    light_reqwest(&manifest);
    let deps =
        "\n[dev-dependencies]\ntokio = { version = \"1\", features = [\"macros\", \"rt\"] }\n";
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, text + deps).unwrap();
    std::fs::create_dir_all(out.join("tests")).unwrap();
    std::fs::write(out.join("tests/client_only.rs"), CLIENT_ONLY).unwrap();
    for args in [
        &["clippy", "--quiet", "--all-targets", "--", "-D", "warnings"][..],
        &["test", "--quiet"][..],
        &["tree", "--edges", "normal,build", "--prefix", "none"][..],
    ] {
        let result = Command::new(env!("CARGO"))
            .args(args)
            .current_dir(&out)
            .env("CARGO_TARGET_DIR", work_dir().join("target"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{name}: `cargo {}` failed:\n{}\n{}",
            args[0],
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        if args[0] == "tree" {
            let tree = String::from_utf8_lossy(&result.stdout);
            assert!(tree.contains("reqwest"), "{tree}");
            assert!(
                !tree.contains("axum"),
                "axum in the dependency tree:\n{tree}"
            );
        }
    }
}

const CLIENT_ONLY: &str = r###"
use bytes::Bytes;
use client_only::client::*;
use client_only::models::Event;
use http::{Request, Response};

/// Answers like the server would: a raw body reversed, a JSON event echoed with headers.
fn client() -> Client<impl Transport> {
    Client::with_transport(
        |request: Request<Bytes>| async move {
            let raw = request.headers()["content-type"] == "application/octet-stream";
            let (status, mut body) = (200, request.body().to_vec());
            if raw {
                body.reverse();
            }
            let response = Response::builder()
                .status(status)
                .header("content-type", if raw { "application/octet-stream" } else { "application/json" })
                .header("x-expires", "2026-12-05T13:02:00.500+01:00")
                .header("x-days", "2024-02-29, 2025-01-01")
                .body(Bytes::from(body))
                .unwrap();
            Ok(response)
        },
        "http://localhost/",
    )
}

#[tokio::test]
async fn raw_bodies_are_bytes() {
    let request = PutBlobRequest { item_id: "x".into(), body: Bytes::from_static(b"\x00abc") };
    let PutBlobResponse::Ok(body) = client().items().put_blob(request).await.unwrap();
    let body: Bytes = body;
    assert_eq!(&body[..], b"cba\x00");
}

#[tokio::test]
async fn typed_formats_round_trip() {
    let id = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11".parse().unwrap();
    let since = "2026-12-05T13:02:00.500+01:00".parse().unwrap();
    let days = vec!["2024-02-29".parse().unwrap(), "2025-01-01".parse().unwrap()];
    let event = Event { id, at: since, days: None };
    let request = PostEventRequest { id, since, days: None, body: event.clone() };
    let PostEventResponse::Ok { body, x_expires, x_days } = client().events().post_event(request).await.unwrap();
    assert_eq!(body.id, event.id);
    assert_eq!(body.at, event.at);
    assert_eq!(x_expires, since);
    assert_eq!(x_days, Some(days));
}
"###;

const BEHAVIOUR: &str = r###"
use std::collections::HashMap;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{Request, Response, StatusCode};
use tower::ServiceExt;
use CRATE::client::{Client, ClientError, DEFAULT_MAX_RESPONSE_SIZE, ResponseLimit, Transport};
use CRATE::models::*;
use CRATE::rt::{self, Ctx, Presence};
use CRATE::server::*;

#[derive(Default)]
struct App;

impl Security for App {
    type Principal = String;

    async fn bearer(&self, _: Operation, token: &str, _: &[&str]) -> Result<String, rt::AuthError> {
        if token == "good" { Ok("bearer".into()) } else { Err(rt::AuthError::Invalid) }
    }

    async fn key(&self, _: Operation, key: &str, _: &[&str]) -> Result<String, rt::AuthError> {
        Ok(format!("key:{key}"))
    }

    async fn query_key(&self, _: Operation, key: &str, _: &[&str]) -> Result<String, rt::AuthError> {
        Ok(format!("query:{key}"))
    }

    async fn cookie_key(&self, _: Operation, key: &str, _: &[&str]) -> Result<String, rt::AuthError> {
        if key == "c" { Ok("cookie".into()) } else { Err(rt::AuthError::Invalid) }
    }

    async fn basic(&self, _: Operation, user: &str, password: &str, _: &[&str]) -> Result<String, rt::AuthError> {
        if password == "p:w é" { Ok(user.to_string()) } else { Err(rt::AuthError::Invalid) }
    }
}

fn error(message: &str) -> Error {
    Error { message: message.into() }
}

impl ItemsApi for App {
    type Error = rt::Error;

    async fn list_items(&self, _: Ctx, request: ListItemsRequest) -> Result<ListItemsResponse, rt::Error> {
        let sort: Option<std::collections::BTreeMap<_, _>> = request.sort.map(|s| s.into_iter().collect());
        let seen = serde_json::json!({ "filter": request.filter, "sort": sort, "limit": request.limit });
        let item = Item { name: seen.to_string(), owner: None, note: Presence::Absent, color: None };
        Ok(ListItemsResponse::ok(vec![item]))
    }

    async fn create_item(&self, _: Ctx, request: CreateItemRequest) -> Result<CreateItemResponse, rt::Error> {
        if request.body.name == "bad" {
            return Ok(CreateItemResponse::unprocessable_entity(error("bad name")));
        }
        Ok(CreateItemResponse::created(request.body, "/items/1".into()))
    }

    async fn search_items(&self, _: Ctx, request: SearchItemsRequest) -> Result<SearchItemsResponse, rt::Error> {
        let page = request.page.unwrap_or(Page { offset: None, size: None });
        Ok(SearchItemsResponse::ok(SearchItemsOkBody { q: Some(request.q), offset: page.offset, size: page.size }))
    }

    async fn get_item(&self, _: Ctx, request: GetItemRequest) -> Result<GetItemResponse, rt::Error> {
        Ok(match request.item_id.as_str() {
            "missing" => GetItemResponse::not_found(error("no such item")),
            "teapot" => GetItemResponse::client_error(StatusCode::IM_A_TEAPOT, error("short and stout")),
            "boom" => GetItemResponse::other(StatusCode::BAD_GATEWAY, error("upstream")),
            // Statuses that belong to another response: a client would misread them.
            "default-as-ok" => GetItemResponse::other(StatusCode::OK, error("shadow")),
            "default-as-range" => GetItemResponse::other(StatusCode::IM_A_TEAPOT, error("shadow")),
            "range-as-exact" => GetItemResponse::client_error(StatusCode::NOT_FOUND, error("shadow")),
            "range-outside" => GetItemResponse::client_error(StatusCode::OK, error("shadow")),
            _ => GetItemResponse::ok(
                Echo {
                    id: request.item_id,
                    fields: request.fields,
                    tag: request.tag,
                    trace: request.x_trace,
                    ids: request.x_ids,
                    session: request.session,
                    verbose: request.verbose,
                },
                "\"v1\"".into(),
            )
            .with_x_rate(7)
            .with_x_tags(vec!["a".into(), "b c".into()]),
        })
    }

    async fn head_item(&self, _: Ctx, request: HeadItemRequest) -> Result<HeadItemResponse, rt::Error> {
        Ok(match request.item_id.as_str() {
            "missing" => HeadItemResponse::not_found(),
            _ => HeadItemResponse::ok().with_x_size(3),
        })
    }

    async fn patch_item(&self, _: Ctx, request: PatchItemRequest) -> Result<PatchItemResponse, rt::Error> {
        Ok(match request.body {
            Some(body) => PatchItemResponse::ok(body),
            None => PatchItemResponse::no_content(),
        })
    }

    async fn put_blob(&self, _: Ctx, request: PutBlobRequest) -> Result<PutBlobResponse, rt::Error> {
        let mut bytes = request.body.to_vec();
        bytes.reverse();
        bytes.extend_from_slice(request.item_id.as_bytes());
        Ok(PutBlobResponse::ok(Body::from(bytes)))
    }

    async fn unexpected(&self, _: Ctx, _: UnexpectedRequest) -> Result<UnexpectedResponse, rt::Error> {
        Err(rt::NotImplemented("unexpected").into())
    }
}

impl AccountApi for App {
    type Error = rt::Error;

    async fn me(&self, ctx: Ctx<String>, _: MeRequest) -> Result<MeResponse, rt::Error> {
        Ok(MeResponse::ok(ctx.auth))
    }

    async fn admin(&self, ctx: Ctx<String>, _: AdminRequest) -> Result<AdminResponse, rt::Error> {
        Ok(AdminResponse::ok(ctx.auth))
    }

    async fn basic(&self, ctx: Ctx<String>, _: BasicRequest) -> Result<BasicResponse, rt::Error> {
        Ok(BasicResponse::ok(ctx.auth))
    }

    async fn maybe(&self, ctx: Ctx<Option<String>>, _: MaybeRequest) -> Result<MaybeResponse, rt::Error> {
        Ok(MaybeResponse::ok(ctx.auth.unwrap_or_else(|| "anonymous".into())))
    }
}

impl EventsApi for App {
    type Error = rt::Error;

    async fn post_event(&self, _: Ctx, request: PostEventRequest) -> Result<PostEventResponse, rt::Error> {
        let mut body = request.body;
        assert_eq!(body.id, request.id);
        body.days = request.days.clone();
        let response = PostEventResponse::ok(body, request.since);
        Ok(match request.days {
            Some(days) => response.with_x_days(days),
            None => response,
        })
    }
}

/// A client that calls the router in process, without a network.
fn client() -> Client<impl Transport> {
    let router = router(Arc::new(App));
    Client::with_transport(
        move |request: Request<Bytes>| {
            let router = router.clone();
            async move {
                let response = router.oneshot(request.map(Body::from)).await.unwrap();
                let (parts, body) = response.into_parts();
                let body = axum::body::to_bytes(body, usize::MAX).await.map_err(ClientError::transport)?;
                Ok(Response::from_parts(parts, body))
            }
        },
        "http://localhost/",
    )
}

fn status<T: std::fmt::Debug>(result: Result<T, ClientError>) -> u16 {
    match result {
        Err(ClientError::UnexpectedStatus { status, .. }) => status.as_u16(),
        other => panic!("expected an unexpected status, got {other:?}"),
    }
}

fn seen(response: ListItemsResponse) -> serde_json::Value {
    let ListItemsResponse::Ok(items) = response;
    serde_json::from_str(&items[0].name).unwrap()
}

#[tokio::test]
async fn query_objects_and_defaults() {
    let client = client();
    let request = ListItemsRequest {
        filter: Some(Filter { status: Some(Status::Closed), min: Some(3), ids: Some(vec![1, 2]) }),
        sort: Some(HashMap::from([("name".to_string(), "asc".to_string())])),
        limit: 25,
    };
    let got = seen(client.items().list_items(request).await.unwrap());
    assert_eq!(
        got,
        serde_json::json!({
            "filter": { "status": "closed", "min": 3, "ids": [1, 2] },
            "sort": { "name": "asc" },
            "limit": 25,
        })
    );
    let request = ListItemsRequest { filter: None, sort: None, limit: 10 };
    let got = seen(client.items().list_items(request).await.unwrap());
    assert_eq!(got, serde_json::json!({ "filter": null, "sort": null, "limit": 10 }));

    let request = SearchItemsRequest { page: Some(Page { offset: Some(20), size: Some(5) }), q: "a&b=c d".into() };
    let SearchItemsResponse::Ok(body) = client.items().search_items(request).await.unwrap();
    assert_eq!((body.q.as_deref(), body.offset, body.size), (Some("a&b=c d"), Some(20), Some(5)));
}

#[tokio::test]
async fn parameters_and_response_headers() {
    let request = GetItemRequest {
        item_id: "a/b c?é".into(),
        fields: Some(vec!["name".into(), "owner".into()]),
        tag: Some(vec![1, 2, 3]),
        x_trace: Some("trace-1".into()),
        x_ids: Some(vec![4, 5]),
        session: Some("s3ss".into()),
        verbose: Some(true),
    };
    match client().items().get_item(request).await.unwrap() {
        GetItemResponse::Ok { body, e_tag, x_rate, x_tags } => {
            assert_eq!(body.id, "a/b c?é");
            assert_eq!(body.fields, Some(vec!["name".into(), "owner".into()]));
            assert_eq!(body.tag, Some(vec![1, 2, 3]));
            assert_eq!(body.trace.as_deref(), Some("trace-1"));
            assert_eq!(body.ids, Some(vec![4, 5]));
            assert_eq!(body.session.as_deref(), Some("s3ss"));
            assert_eq!(body.verbose, Some(true));
            assert_eq!(e_tag, "\"v1\"");
            assert_eq!(x_rate, Some(7));
            assert_eq!(x_tags, Some(vec!["a".to_string(), "b c".to_string()]));
        }
        other => panic!("{other:?}"),
    }
}

fn get(id: &str) -> GetItemRequest {
    GetItemRequest { item_id: id.into(), fields: None, tag: None, x_trace: None, x_ids: None, session: None, verbose: None }
}

#[tokio::test]
async fn statuses_codes_ranges_and_default() {
    let client = client();
    match client.items().get_item(get("missing")).await.unwrap() {
        GetItemResponse::NotFound(body) => assert_eq!(body.message, "no such item"),
        other => panic!("{other:?}"),
    }
    match client.items().get_item(get("teapot")).await.unwrap() {
        GetItemResponse::ClientError { status, body } => {
            assert_eq!(status, StatusCode::IM_A_TEAPOT);
            assert_eq!(body.message, "short and stout");
        }
        other => panic!("{other:?}"),
    }
    match client.items().get_item(get("boom")).await.unwrap() {
        GetItemResponse::Other { status, body } => {
            assert_eq!(status, StatusCode::BAD_GATEWAY);
            assert_eq!(body.message, "upstream");
        }
        other => panic!("{other:?}"),
    }
    // Exact codes win over ranges, and ranges over `default`, on both sides: a handler that
    // picks another response's status sends an empty 500 instead of a body the client misreads.
    for id in ["default-as-ok", "default-as-range", "range-as-exact", "range-outside"] {
        match client.items().get_item(get(id)).await {
            Err(ClientError::Decode { status, body, .. }) => {
                assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{id}");
                assert!(body.is_empty(), "{id}");
            }
            other => panic!("{id}: {other:?}"),
        }
    }
    // A 501 the operation doesn't declare, with the body kept.
    match client.items().unexpected(UnexpectedRequest { call: Some("c".into()), response: None }).await {
        Err(ClientError::UnexpectedStatus { status, body, .. }) => {
            assert_eq!(status, StatusCode::NOT_IMPLEMENTED);
            assert!(!body.is_empty());
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn json_bodies_keep_presence_and_option() {
    let client = client();
    let item = Item { name: "pen".into(), owner: None, note: Presence::Null, color: Some("red".into()) };
    match client.items().create_item(CreateItemRequest { body: item.clone() }).await.unwrap() {
        CreateItemResponse::Created { body, location } => {
            assert_eq!(body, item);
            assert_eq!(location, "/items/1");
        }
        other => panic!("{other:?}"),
    }
    let bad = Item { name: "bad".into(), owner: Some("ann".into()), note: Presence::Absent, color: None };
    match client.items().create_item(CreateItemRequest { body: bad }).await.unwrap() {
        CreateItemResponse::UnprocessableEntity(error) => assert_eq!(error.message, "bad name"),
        other => panic!("{other:?}"),
    }
    // The server validates: an empty name is a 422 from the server, not a declared response
    // body (crabspec's problem JSON doesn't match `Error`), so it can't be decoded.
    let empty = Item { name: String::new(), owner: None, note: Presence::Absent, color: None };
    let error = client.items().create_item(CreateItemRequest { body: empty }).await.unwrap_err();
    assert_eq!(error.status(), Some(StatusCode::UNPROCESSABLE_ENTITY));

    for note in [Presence::Absent, Presence::Null, Presence::Value("n".to_string())] {
        let patch = ItemPatch { name: None, note: note.clone() };
        let request = PatchItemRequest { item_id: "1".into(), body: Some(patch.clone()) };
        match client.items().patch_item(request).await.unwrap() {
            PatchItemResponse::Ok(body) => assert_eq!(body, patch),
            other => panic!("{other:?}"),
        }
    }
    let request = PatchItemRequest { item_id: "1".into(), body: None };
    assert!(matches!(client.items().patch_item(request).await.unwrap(), PatchItemResponse::NoContent));
}

/// A HEAD response has no body, so its variant has none, over HTTP too.
#[tokio::test]
async fn head_responses_have_no_body() {
    let head = |id: &str| HeadItemRequest { item_id: id.into() };
    let client = client();
    assert!(matches!(client.items().head_item(head("1")).await.unwrap(), HeadItemResponse::Ok { x_size: Some(3) }));
    assert!(matches!(client.items().head_item(head("missing")).await.unwrap(), HeadItemResponse::NotFound));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(Arc::new(App))).await.unwrap() });
    let client = Client::new(format!("http://{address}"));
    assert!(matches!(client.items().head_item(head("1")).await.unwrap(), HeadItemResponse::Ok { x_size: Some(3) }));
}

#[tokio::test]
async fn raw_bodies() {
    let request = PutBlobRequest { item_id: "x".into(), body: Bytes::from_static(b"\x00abc") };
    let PutBlobResponse::Ok(body) = client().items().put_blob(request).await.unwrap();
    let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    assert_eq!(&bytes[..], b"cba\x00x");
}

#[tokio::test]
async fn credentials() {
    let me = || MeRequest {};
    assert_eq!(status(client().account().me(me()).await), 401);
    let MeResponse::Ok(who) = client().with_bearer("good").account().me(me()).await.unwrap();
    assert_eq!(who, "bearer");
    assert_eq!(status(client().with_bearer("bad").account().me(me()).await), 401);
    // The bearer alternative has no token: the API key one is used.
    let MeResponse::Ok(who) = client().with_key("k1").account().me(me()).await.unwrap();
    assert_eq!(who, "key:k1");

    // Two keys required together: one alone isn't sent.
    assert_eq!(status(client().with_query_key("q").account().admin(AdminRequest {}).await), 401);
    let client2 = client().with_query_key("q 1").with_cookie_key("c");
    let AdminResponse::Ok(who) = client2.account().admin(AdminRequest {}).await.unwrap();
    assert_eq!(who, "query:q 1");

    let BasicResponse::Ok(who) = client().with_basic("ann", "p:w é").account().basic(BasicRequest {}).await.unwrap();
    assert_eq!(who, "ann");
    assert_eq!(status(client().with_basic("ann", "nope").account().basic(BasicRequest {}).await), 401);

    let MaybeResponse::Ok(who) = client().account().maybe(MaybeRequest {}).await.unwrap();
    assert_eq!(who, "anonymous");
    let MaybeResponse::Ok(who) = client().with_bearer("good").account().maybe(MaybeRequest {}).await.unwrap();
    assert_eq!(who, "bearer");
}

fn same<T: PartialEq + std::str::FromStr>(value: &T, text: &str) -> bool
where
    T::Err: std::fmt::Debug,
{
    *value == text.parse::<T>().unwrap()
}

#[tokio::test]
async fn formats_round_trip() {
    let id = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";
    let since = "2026-12-05T13:02:00.500+01:00";
    let days = vec!["2024-02-29".parse().unwrap(), "2025-01-01".parse().unwrap()];
    let event = Event { id: id.parse().unwrap(), at: since.parse().unwrap(), days: None };
    let request = PostEventRequest { id: id.parse().unwrap(), since: since.parse().unwrap(), days: Some(days.clone()), body: event.clone() };
    let PostEventResponse::Ok { body, x_expires, x_days } = client().events().post_event(request).await.unwrap();
    assert_eq!(body.id, event.id);
    assert_eq!(body.at, event.at);
    assert_eq!(body.days, Some(days.clone()));
    assert!(same(&x_expires, since));
    assert_eq!(x_days, Some(days));
}

fn rejected<T: std::fmt::Debug>(result: Result<T, ClientError>) -> String {
    match result {
        Err(ClientError::Request(message)) => message,
        other => panic!("expected a rejected request, got {other:?}"),
    }
}

#[tokio::test]
async fn values_that_would_not_read_back_are_rejected() {
    let client = client();
    // `..` would be normalized away, encoded or not: `/items/..` is `/`.
    for id in [".", ".."] {
        assert!(rejected(client.items().get_item(get(id)).await).contains("can't be"));
    }
    assert!(rejected(client.items().get_item(get("")).await).contains("can't be"));
    assert!(matches!(client.items().get_item(get("...")).await, Ok(GetItemResponse::Ok { .. })));
    // A cookie that would smuggle in another cookie.
    let request = GetItemRequest { session: Some("x; session=attacker".into()), ..get("1") };
    assert!(rejected(client.items().get_item(request).await).contains("cookie `session`"));
    let error = self::client().with_cookie_key("a b").with_query_key("q").account().admin(AdminRequest {}).await;
    assert!(rejected(error).contains("cookie `auth`"));
    // Commas separate the items of a non-exploded array and a flat object's keys and values.
    let request = GetItemRequest { fields: Some(vec!["a,b".into()]), ..get("1") };
    assert!(rejected(client.items().get_item(request).await).contains("comma"));
    let request = ListItemsRequest { filter: None, sort: Some(HashMap::from([("name".to_string(), "a,b".to_string())])), limit: 1 };
    assert!(rejected(client.items().list_items(request).await).contains("comma"));
    // Exploded arrays repeat the key: commas are fine there.
    let request = GetItemRequest { tag: Some(vec![1]), x_trace: Some("a,b".into()), ..get("1") };
    assert!(client.items().get_item(request).await.is_ok());
}

#[tokio::test]
async fn errors_dont_show_secrets() {
    // Nothing listens on port 1: reqwest's error would carry the URL, with the query key.
    let client = Client::new("http://127.0.0.1:1").with_query_key("SECRET").with_cookie_key("c");
    let error = client.account().admin(AdminRequest {}).await.unwrap_err();
    assert!(matches!(error, ClientError::Transport(_)));
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains("SECRET"), "{shown}");

    // An undeclared response: its headers and body are there to read, not to print.
    let leaky = Client::with_transport(
        |_: Request<Bytes>| async {
            let mut response = Response::new(Bytes::from_static(b"SECRET body"));
            *response.status_mut() = StatusCode::FORBIDDEN;
            response.headers_mut().insert("set-cookie", "session=SECRET".parse().unwrap());
            Ok(response)
        },
        "http://localhost",
    );
    let error = leaky.items().unexpected(UnexpectedRequest { call: None, response: None }).await.unwrap_err();
    let shown = format!("{error} {error:?}");
    assert!(!shown.contains("SECRET") && shown.contains("set-cookie") && shown.contains("body_len"), "{shown}");
    match error {
        ClientError::UnexpectedStatus { headers, body, .. } => {
            assert_eq!(headers["set-cookie"], "session=SECRET");
            assert_eq!(&body[..], b"SECRET body");
        }
        other => panic!("{other:?}"),
    }
}

/// `Client::new` follows no redirect: one to another host would take the API key along.
#[tokio::test]
async fn redirects_are_not_followed() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let hit = Arc::new(AtomicBool::new(false));
    let seen = hit.clone();
    let evil = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let evil_address = evil.local_addr().unwrap();
    let catcher = axum::Router::new().fallback(move || {
        seen.store(true, Ordering::SeqCst);
        async { "caught" }
    });
    tokio::spawn(async move { axum::serve(evil, catcher).await.unwrap() });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let redirecting = axum::Router::new().fallback(move || async move {
        axum::response::Redirect::temporary(&format!("http://{evil_address}/me"))
    });
    tokio::spawn(async move { axum::serve(listener, redirecting).await.unwrap() });

    let client = Client::new(format!("http://{address}")).with_key("SECRET");
    assert_eq!(status(client.account().me(MeRequest {}).await), 307);
    assert!(!hit.load(Ordering::SeqCst));
}

/// The default transport, reqwest, against a real server on localhost.
#[tokio::test]
async fn over_http_with_reqwest() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(Arc::new(App))).await.unwrap() });
    let client = Client::new(format!("http://{address}")).with_bearer("good");
    let MeResponse::Ok(who) = client.account().me(MeRequest {}).await.unwrap();
    assert_eq!(who, "bearer");
    match client.items().get_item(get("missing")).await.unwrap() {
        GetItemResponse::NotFound(body) => assert_eq!(body.message, "no such item"),
        other => panic!("{other:?}"),
    }
}
/// Serves one connection: reads the request head, then writes `head` and `chunks` of 1 KiB,
/// and keeps the connection open without ending the body.
async fn serve_once(head: &'static str, chunks: usize) -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = [0u8; 4096];
        let _ = socket.read(&mut buffer).await;
        let _ = socket.write_all(head.as_bytes()).await;
        for _ in 0..chunks {
            let chunk = format!("400\r\n{}\r\n", "x".repeat(1024));
            if socket.write_all(chunk.as_bytes()).await.is_err() {
                return;
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    });
    address
}

fn too_large<T: std::fmt::Debug>(result: Result<T, ClientError>) -> (u16, usize) {
    match result {
        Err(ClientError::ResponseTooLarge { status, limit }) => (status.as_u16(), limit),
        other => panic!("expected ResponseTooLarge, got {other:?}"),
    }
}

/// A chunked body longer than the limit fails as soon as the limit is passed, without
/// waiting for the (never-ending) rest; error bodies are capped the same way.
#[tokio::test]
async fn response_size_is_limited_while_reading() {
    let wait = std::time::Duration::from_secs(10);
    let address = serve_once("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n", 8).await;
    let client = Client::new(format!("http://{address}")).with_bearer("good").with_max_response_size(4096);
    let result = tokio::time::timeout(wait, client.account().me(MeRequest {})).await.expect("stops reading at the limit");
    assert_eq!(too_large(result), (200, 4096));

    let address = serve_once("HTTP/1.1 500 Internal Server Error\r\ntransfer-encoding: chunked\r\n\r\n", 8).await;
    let client = Client::new(format!("http://{address}")).with_max_response_size(2048);
    let result = tokio::time::timeout(wait, client.account().me(MeRequest {})).await.expect("stops reading at the limit");
    let error = result.unwrap_err();
    assert_eq!(error.status().map(|s| s.as_u16()), Some(500));
    assert_eq!(format!("{error}"), "500 Internal Server Error response body is longer than the 2048-byte limit");

    // A declared length over the limit fails before any of the body arrives.
    let address = serve_once("HTTP/1.1 200 OK\r\ncontent-length: 1000000\r\n\r\n", 0).await;
    let client = Client::new(format!("http://{address}")).with_max_response_size(1000);
    let result = tokio::time::timeout(wait, client.account().me(MeRequest {})).await.expect("fails on content-length");
    assert_eq!(too_large(result), (200, 1000));
}

/// Any transport's response is checked against the limit, and gets it as an extension.
#[tokio::test]
async fn response_size_is_limited_for_any_transport() {
    let client = Client::with_transport(
        |request: Request<Bytes>| async move {
            assert_eq!(request.extensions().get::<ResponseLimit>(), Some(&ResponseLimit(DEFAULT_MAX_RESPONSE_SIZE)));
            let mut response = Response::new(Bytes::from(vec![b' '; DEFAULT_MAX_RESPONSE_SIZE + 1]));
            *response.status_mut() = StatusCode::FORBIDDEN;
            Ok(response)
        },
        "http://localhost",
    );
    let error = client.account().me(MeRequest {}).await.unwrap_err();
    assert_eq!(format!("{error:?}"), format!("ResponseTooLarge {{ status: 403, limit: {DEFAULT_MAX_RESPONSE_SIZE} }}"));
}
"###;
