//! Every fixture spec must generate a crate that compiles without warnings.
//!
//! Generated crates are written outside this workspace (so cargo does not treat them as
//! members) into a persistent directory, which keeps their dependency builds cached.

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

fn generate_and_check(fixture: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    generate_and_check_file(
        fixture,
        &root.join("tests/fixtures").join(format!("{fixture}.yaml")),
        "",
    );
}

/// Generates a spec with `--format-types format_types` ("" for none) and checks the crate.
fn generate_and_check_file(fixture: &str, spec_path: &Path, format_types: &str) {
    // Loaded like the CLI does: `$ref`s to other files are followed.
    let spec = crabspec::Spec::load(spec_path).unwrap();
    generate_and_check_spec(fixture, &spec, format_types);
}

fn generate_and_check_spec(fixture: &str, spec: &crabspec::Spec, format_types: &str) {
    let crate_name = fixture.replace('-', "_");
    let output = crabspec::generate_spec(
        spec,
        &crabspec::Options {
            crate_name,
            module_only: false,
            command: None,
            format_types: crabspec::FormatTypes::parse(format_types).unwrap(),
            client: true,
            client_only: false,
        },
    )
    .unwrap();

    let out = work_dir().join(fixture);
    // Start from a clean `src/`: files from an earlier layout would otherwise linger. (The
    // shared target directory, which keeps builds cached, lives elsewhere.)
    let _ = std::fs::remove_dir_all(out.join("src"));
    let _ = std::fs::remove_dir_all(out.join("tests"));
    for (relative, contents) in &output.files {
        let path = out.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    // The scaffold must compile against the generated code too, for every spec shape.
    let handlers = crabspec::scaffold_spec(
        spec,
        &crabspec::ScaffoldOptions {
            api_path: "crate".into(),
            handlers: None,
        },
        "crabspec scaffold spec.yaml -o src/handlers --api crate",
    )
    .unwrap();
    for file in &handlers {
        let path = out.join("src/handlers").join(&file.path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, &file.contents).unwrap();
    }
    let lib = out.join("src/lib.rs");
    let with_handlers = std::fs::read_to_string(&lib).unwrap() + "\npub mod handlers;\n";
    std::fs::write(&lib, with_handlers).unwrap();
    // Every fixture gets a client too. Without reqwest's default TLS stack: it builds faster.
    let manifest = out.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap().replace(
        "reqwest = \"0.13\"",
        "reqwest = { version = \"0.13\", default-features = false }",
    );
    std::fs::write(&manifest, text).unwrap();
    // Compiling isn't enough: axum validates routes when the router is built, and panics on
    // ones it can't register. Build it in a test.
    let crate_name = fixture.replace('-', "_");
    std::fs::create_dir_all(out.join("tests")).unwrap();
    std::fs::write(
        out.join("tests/router_builds.rs"),
        format!(
            "#[test]\nfn the_router_builds() {{\n    let _ = {crate_name}::handlers::router({crate_name}::handlers::App::default());\n}}\n"
        ),
    )
    .unwrap();
    let result = Command::new(env!("CARGO"))
        .args(["test", "--quiet", "--test", "router_builds"])
        .current_dir(&out)
        .env("CARGO_TARGET_DIR", work_dir().join("target"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{fixture}: the generated router panics when built:\n{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let result = Command::new(env!("CARGO"))
        .args(["clippy", "--quiet", "--all-targets", "--", "-D", "warnings"])
        .current_dir(&out)
        .env("CARGO_TARGET_DIR", work_dir().join("target"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{fixture}: generated crate failed to compile:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn petstore_compiles() {
    generate_and_check("petstore");
}

#[test]
fn torture_compiles() {
    generate_and_check("torture");
}

/// Part of a spec (`--tag`, `--operation`) compiles with its scaffold: every schema the
/// selected operations need is kept.
#[test]
fn a_selection_compiles() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut spec = crabspec::Spec::load(&root.join("tests/fixtures/torture.yaml")).unwrap();
    spec.select(&crabspec::Selection {
        tags: vec!["pets".into()],
        operations: vec!["search".into()],
        webhooks: false,
    })
    .unwrap();
    generate_and_check_spec("torture-selected", &spec, "");
}

#[test]
fn typespec_openapi_30_compiles() {
    generate_and_check("typespec-v30");
}

#[test]
fn typespec_openapi_31_compiles() {
    generate_and_check("typespec-v31");
}

#[test]
fn multi_file_spec_compiles() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    generate_and_check_file(
        "multi-file",
        &root.join("tests/fixtures/multi-file/openapi.yaml"),
        "",
    );
}

/// A spec's webhooks, generated to receive (`--webhooks --tag webhooks`): only the receivers.
#[test]
fn webhook_receivers_compile() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut spec = crabspec::Spec::load(&root.join("tests/fixtures/webhooks.yaml")).unwrap();
    spec.select(&crabspec::Selection {
        tags: vec!["webhooks".into()],
        operations: vec![],
        webhooks: true,
    })
    .unwrap();
    let ops: Vec<String> = crabspec::operations_spec(&spec)
        .into_iter()
        .map(|o| format!("{} {}", o.method, o.path))
        .collect();
    assert_eq!(
        ops,
        ["POST /payment.succeeded", "POST /dispute", "POST /refund"]
    );
    generate_and_check_spec("webhooks", &spec, "");
}

#[test]
fn swagger_2_compiles() {
    generate_and_check("swagger2");
}

#[test]
fn edge_cases_compile() {
    generate_and_check("edge-cases");
}

#[test]
fn real_world_shapes_compile() {
    generate_and_check("real-world-shapes");
}

#[test]
fn security_compiles() {
    generate_and_check("security");
}

/// The examples' real specs, as whole crates with a client.
#[test]
fn example_specs_compile_with_a_client() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (name, spec) in [
        (
            "example-typespec-petstore",
            "typespec-petstore/openapi.yaml",
        ),
        ("example-paymenter", "paymenter/openapi.json"),
    ] {
        generate_and_check_file(name, &root.join("examples").join(spec), "");
    }
}

#[test]
fn undeclared_security_scheme_compiles_and_stays_closed() {
    generate_and_check("security-undeclared");
}

/// Paths axum can't register as written are normalized, and requests reach the right handler
/// with the right parameters.
#[test]
fn route_shapes_are_routable() {
    generate_and_check("routes");
    let out = work_dir().join("routes");
    let manifest = out.join("Cargo.toml");
    let deps = "\n[dev-dependencies]\ntokio = { version = \"1\", features = [\"macros\", \"rt\"] }\ntower = { version = \"0.5\", features = [\"util\"] }\n";
    let text = std::fs::read_to_string(&manifest).unwrap();
    if !text.contains("[dev-dependencies]") {
        std::fs::write(&manifest, text + deps).unwrap();
    }
    std::fs::write(
        out.join("tests/routing.rs"),
        r###"
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

async fn status(method: &str, uri: &str) -> StatusCode {
    let app = routes::handlers::router(routes::handlers::App::default());
    let request = Request::builder().method(method).uri(uri).body(Body::empty()).unwrap();
    app.oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn parameters_with_different_names_share_a_route() {
    // Both reach their (unimplemented) handler, with their own parameter parsed.
    assert_eq!(status("GET", "/things/abc").await, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(status("DELETE", "/things/7").await, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(status("DELETE", "/things/abc").await, StatusCode::BAD_REQUEST, "`id` is an integer");
    assert_eq!(status("GET", "/things/abc/parts").await, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn text_around_a_parameter_is_checked_and_stripped() {
    assert_eq!(status("GET", "/calls/CA12ab.json").await, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(status("GET", "/calls/CA12ab.xml").await, StatusCode::NOT_FOUND);
    // The pattern sees `CA12ab`, without `.json`; a value that breaks it is a 400.
    assert_eq!(status("GET", "/calls/XX.json").await, StatusCode::BAD_REQUEST);
    assert_eq!(status("GET", "/files/3/thumbnail.png").await, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(status("GET", "/files/3/thumbnail.gif").await, StatusCode::BAD_REQUEST, "enum");
    assert_eq!(status("GET", "/files/3/preview.png").await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn unroutable_operations_are_skipped_not_fatal() {
    assert_eq!(status("GET", "/files/3").await, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(status("GET", "/ranges/1-2").await, StatusCode::NOT_FOUND);
    assert_eq!(status("DELETE", "/keys").await, StatusCode::NOT_IMPLEMENTED);
}

#[test]
fn optional_header_setters_cover_every_response_that_declares_them() {
    use axum::response::IntoResponse;
    use routes::server::SharedResponse;
    // `ETag` has one type: one setter for both responses. `X-Foo` and `X_Foo` are different
    // headers whose names would collide: the second setter gets a suffix.
    let ok = SharedResponse::ok("x".into())
        .with_etag("e1".into())
        .with_value("v".into())
        .with_x_foo("a".into())
        .with_x_foo2("b".into());
    let response = ok.into_response();
    assert_eq!(response.headers()["etag"], "e1");
    assert_eq!(response.headers()["value"], "v");
    assert_eq!(response.headers()["x-foo"], "a");
    assert_eq!(response.headers()["x_foo"], "b");
    // `X-Trace` is a string on 200 and an integer on 201: one setter per response, so no
    // setter's type depends on the order the responses are declared in.
    let response = SharedResponse::ok("x".into()).with_x_trace_for_ok("t".into()).into_response();
    assert_eq!(response.headers()["x-trace"], "t");
    let response = SharedResponse::created("x".into()).with_etag("e2".into()).with_x_trace_for_created(7).into_response();
    assert_eq!(response.headers()["etag"], "e2");
    assert_eq!(response.headers()["x-trace"], "7");
}

#[tokio::test]
async fn literal_colons_and_stars_and_reused_names_route() {
    assert_eq!(status("GET", "/legacy/:health").await, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(status("GET", "/legacy/*all").await, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(status("GET", "/nested/1").await, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(status("GET", "/nested/1/children/abc").await, StatusCode::NOT_IMPLEMENTED);
    assert_eq!(status("GET", "/nested/x/children/abc").await, StatusCode::BAD_REQUEST, "parent is an integer");
}
"###,
    )
    .unwrap();
    let result = Command::new(env!("CARGO"))
        .args(["test", "--quiet", "--test", "routing"])
        .current_dir(&out)
        .env("CARGO_TARGET_DIR", work_dir().join("target"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "routing tests failed:\n{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

/// `rt::OperationInfo` and `Operation` reach the handler (request extensions) and every
/// response (response extensions); middleware can look the operation up from `MatchedPath`.
#[test]
fn operation_info_reaches_handlers_and_middleware() {
    generate_and_check("observability");
    let out = work_dir().join("observability");
    let manifest = out.join("Cargo.toml");
    let deps = "\n[dev-dependencies]\ntokio = { version = \"1\", features = [\"macros\", \"rt\"] }\ntower = { version = \"0.5\", features = [\"util\"] }\n";
    let text = std::fs::read_to_string(&manifest).unwrap();
    if !text.contains("[dev-dependencies]") {
        std::fs::write(&manifest, text + deps).unwrap();
    }
    std::fs::write(
        out.join("tests/observability.rs"),
        r###"
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{MatchedPath, Request};
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::Response;
use observability::rt::{self, Ctx, OperationInfo};
use observability::server::*;
use tower::ServiceExt;

type Seen = Arc<Mutex<Vec<(OperationInfo, Operation)>>>;

#[derive(Default)]
struct Probe {
    seen: Seen,
}

impl Probe {
    fn record(&self, ctx: &Ctx) {
        let info = *ctx.parts.extensions.get::<OperationInfo>().expect("OperationInfo in the request");
        let operation = *ctx.parts.extensions.get::<Operation>().expect("Operation in the request");
        self.seen.lock().unwrap().push((info, operation));
    }
}

impl PetsApi for Probe {
    type Error = rt::Error;
    async fn get_pet(&self, ctx: Ctx, _request: GetPetRequest) -> Result<GetPetResponse, Self::Error> {
        self.record(&ctx);
        Ok(GetPetResponse::no_content())
    }
}

impl ThingsApi for Probe {
    type Error = rt::Error;
    async fn get_thing(&self, ctx: Ctx, _request: GetThingRequest) -> Result<GetThingResponse, Self::Error> {
        self.record(&ctx);
        Ok(GetThingResponse::no_content())
    }
    async fn list_parts(&self, ctx: Ctx, _request: ListPartsRequest) -> Result<ListPartsResponse, Self::Error> {
        self.record(&ctx);
        Ok(ListPartsResponse::no_content())
    }
}

/// What a `route_layer` middleware sees before the handler: (matched path, looked-up
/// operation, whether the request already had an `OperationInfo`).
type Before = Arc<Mutex<Vec<(String, Option<Operation>, bool)>>>;

async fn send(method: Method, uri: &str) -> (Response, Seen, Before) {
    let probe = Probe::default();
    let seen = probe.seen.clone();
    let before: Before = Default::default();
    let record = before.clone();
    let app = router(Arc::new(probe)).route_layer(middleware::from_fn(move |request: Request, next: Next| {
        let record = record.clone();
        async move {
            let path = request.extensions().get::<MatchedPath>().unwrap().as_str().to_string();
            let operation = Operation::from_route(request.method(), &path);
            let early = request.extensions().get::<OperationInfo>().is_some();
            record.lock().unwrap().push((path, operation, early));
            next.run(request).await
        }
    }));
    let request = Request::builder().method(method).uri(uri).body(Body::empty()).unwrap();
    (app.oneshot(request).await.unwrap(), seen, before)
}

#[tokio::test]
async fn the_handler_and_the_response_carry_the_operation() {
    let (response, seen, before) = send(Method::GET, "/pets/7").await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let expected = OperationInfo {
        id: "getPet",
        method: "GET",
        template: "/pets/{petId}",
        route: "/pets/{petId}",
        tag: Some("Pets"),
        api: "PetsApi",
    };
    assert_eq!(response.extensions().get::<OperationInfo>(), Some(&expected));
    assert_eq!(response.extensions().get::<Operation>(), Some(&Operation::GetPet));
    assert_eq!(*seen.lock().unwrap(), vec![(expected, Operation::GetPet)]);
    // Middleware runs after routing but before the handler: `MatchedPath` has the spec's
    // name, the lookup finds the operation, and the handler hasn't inserted anything yet.
    assert_eq!(*before.lock().unwrap(), vec![("/pets/{petId}".to_string(), Some(Operation::GetPet), false)]);
    assert_eq!(Operation::GetPet.info(), expected);
    assert_eq!(Operation::ALL.len(), 3);
}

#[tokio::test]
async fn rejections_carry_the_operation_too() {
    let (response, seen, _) = send(Method::GET, "/pets/abc").await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(response.extensions().get::<OperationInfo>().map(|i| i.id), Some("getPet"));
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn conflicting_names_are_positional_in_the_route_only() {
    let (response, _, before) = send(Method::GET, "/things/abc/parts").await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    let info = response.extensions().get::<OperationInfo>().copied().unwrap();
    assert_eq!((info.id, info.template, info.route), ("listParts", "/things/{digest}/parts", "/things/{p1}/parts"));
    assert_eq!(*before.lock().unwrap(), vec![("/things/{p1}/parts".to_string(), Some(Operation::ListParts), false)]);
    let (_, _, before) = send(Method::HEAD, "/things/abc").await;
    assert_eq!(before.lock().unwrap()[0].1, Some(Operation::GetThing), "HEAD is served by GET");
    assert_eq!(Operation::from_route(&Method::POST, "/things/{p1}"), None);
}
"###,
    )
    .unwrap();
    let result = Command::new(env!("CARGO"))
        .args(["test", "--quiet", "--test", "observability"])
        .current_dir(&out)
        .env("CARGO_TARGET_DIR", work_dir().join("target"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "observability tests failed:\n{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

/// Generates `validation-extras` and runs behaviour checks inside the generated crate.
#[test]
fn validation_extras_behave() {
    generate_and_check("validation-extras");
    let out = work_dir().join("validation-extras");
    std::fs::create_dir_all(out.join("tests")).unwrap();
    std::fs::write(
        out.join("tests/behaviour.rs"),
        r###"
use validation_extras::models::*;
use validation_extras::rt::Validate;

#[test]
fn integer_bounds_are_exact_and_floats_finite() {
    // 2^53 + 1: an f64 bound would round down to 2^53 and accept 2^53.
    let below: Precise = serde_json::from_str(r#"{"big": 9007199254740992}"#).unwrap();
    assert!(below.validate().is_err());
    let at: Precise = serde_json::from_str(r#"{"big": 9007199254740993}"#).unwrap();
    assert!(at.validate().is_ok());
    // `1e39` overflows an f32 to infinity; no bounds are needed to reject it.
    let inf: Precise = serde_json::from_str(r#"{"ratio": 1e39}"#).unwrap();
    assert_eq!(inf.validate().unwrap_err()[0].path, "$.ratio");
    let inf_item: Precise = serde_json::from_str(r#"{"ratios": [1.5, 1e39]}"#).unwrap();
    assert_eq!(inf_item.validate().unwrap_err()[0].path, "$.ratios[1]");
}

#[test]
fn a_non_finite_float_is_reported_once() {
    let map: FloatMap = serde_json::from_str(r#"{"name": "n", "x": 1e39}"#).unwrap();
    assert_eq!(map.validate().unwrap_err().len(), 1);
    let union: FloatOrText = serde_json::from_str("1e39").unwrap();
    assert_eq!(union.validate().unwrap_err().len(), 1);
}

#[test]
fn root_float_bodies_reject_infinity() {
    use std::collections::HashMap;
    use validation_extras::rt::json_body;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("content-type", "application/json".parse().unwrap());
    let body = |text: &str| axum::body::Bytes::from(text.to_string());
    assert!(json_body::<f32>(&headers, &body("1e39"), true).is_err());
    assert!(json_body::<Vec<f32>>(&headers, &body("[1, 1e39]"), true).is_err());
    assert!(json_body::<HashMap<String, f32>>(&headers, &body(r#"{"a": 1e39}"#), true).is_err());
    assert!(json_body::<Vec<f32>>(&headers, &body("[1, 2.5]"), true).is_ok());
}

#[test]
fn additional_properties_are_validated() {
    let ok: Labels = serde_json::from_str(r#"{"name": "n", "env": "PROD"}"#).unwrap();
    assert!(ok.validate().is_ok());
    let bad: Labels = serde_json::from_str(r#"{"name": "n", "env": "prod"}"#).unwrap();
    let errors = bad.validate().unwrap_err();
    assert_eq!(errors[0].path, "$.env");
}

#[test]
fn constraints_next_to_an_enum_ref_are_validated() {
    let ok: Holder = serde_json::from_str(r#"{"level": "alpha"}"#).unwrap();
    assert!(ok.validate().is_ok());
    let bad: Holder = serde_json::from_str(r#"{"level": "beta"}"#).unwrap();
    assert_eq!(bad.validate().unwrap_err()[0].path, "$.level");
}

// ---------------------------------------------------------------- helpers

fn body<T: serde::de::DeserializeOwned + Validate>(text: &str) -> Result<T, validation_extras::rt::Problem> {
    let mut headers = axum::http::HeaderMap::new();
    headers.insert("content-type", "application/json".parse().unwrap());
    validation_extras::rt::json_body::<T>(&headers, &axum::body::Bytes::from(text.to_string()), true)
        .map(|v| v.unwrap())
}

/// The first error of a rejected body, as `(status, path, message)`.
fn rejected<T: serde::de::DeserializeOwned + Validate + std::fmt::Debug>(text: &str) -> (u16, String, String) {
    let problem = body::<T>(text).expect_err(text);
    let first = problem.errors.first().cloned().unwrap_or_else(|| panic!("no errors for {text}: {}", problem.title));
    (problem.status.as_u16(), first.path, first.message)
}

/// A body that doesn't decode, as `(status, path, message)`; the message is the problem's
/// title and errors joined.
fn rejected_shape<T: serde::de::DeserializeOwned + Validate + std::fmt::Debug>(text: &str) -> (u16, String, String) {
    let problem = body::<T>(text).expect_err(text);
    let messages: Vec<String> = problem.errors.iter().map(|e| e.message.clone()).collect();
    let path = problem.errors.first().map(|e| e.path.clone()).unwrap_or_default();
    (problem.status.as_u16(), path, format!("{} {}", problem.title, messages.join("; ")))
}

// ---------------------------------------------------------------- defaults

#[test]
fn defaults_never_change_what_was_sent() {
    // Fields keep their `Option`/`Presence` type: a handler can tell "left out" apart.
    let s: Settings = body(r#"{"name": "n"}"#).unwrap();
    assert_eq!(s.theme, None);
    assert_eq!(s.retries, None);
    assert!(s.nickname.is_absent());
    // Serialized back, nothing appears that wasn't there.
    let json = serde_json::to_value(&s).unwrap();
    assert_eq!(json, serde_json::json!({"name": "n"}));
}

#[test]
fn accessors_fill_in_the_spec_default() {
    let s: Settings = body(r#"{"name": "n"}"#).unwrap();
    assert_eq!(s.theme_or_default(), "dark");
    assert_eq!(s.retries_or_default(), 3);
    assert_eq!(s.ratio_or_default(), 0.5);
    assert!(s.enabled_or_default());
    assert_eq!(s.level_or_default(), Level::Beta);
    assert_eq!(s.tags_or_default(), vec!["a".to_string(), "b".to_string()]);
    assert_eq!(s.meta_or_default().get("x"), Some(&1));
    assert_eq!(s.good_float_or_default(), 16_777_216.0);
    assert_eq!(s.good_floats_or_default(), vec![1.5_f32, 2.5]);
    assert_eq!(s.good_doubles_or_default(), vec![9007199254740992.0, 9007199254740994.0]);
    assert_eq!(s.good_integers_or_default(), vec![9007199254740992_i64, 9007199254740993]);
    assert_eq!(s.good_anything_or_default().len(), 2);
    let window = s.window_or_default();
    assert_eq!((window.start, window.size, window.size_or_default()), (1, None, 10));
    assert_eq!(s.any_value_or_default(), serde_json::json!({"k": 1}));
    // A field named like another field's accessor has its own.
    assert_eq!(s.theme_or_default_or_default(), "other");
    // Optional and nullable: left out is the default, `null` stays `None`.
    assert_eq!(s.nickname_or_default().as_deref(), Some("auto"));
    let s: Settings = body(r#"{"name": "n", "nickname": null, "theme": "light", "retries": 6}"#).unwrap();
    assert_eq!(s.nickname_or_default(), None);
    assert_eq!((s.theme_or_default().as_str(), s.retries_or_default()), ("light", 6));
    let s: Settings = body(r#"{"name": "n", "nickname": "x"}"#).unwrap();
    assert_eq!(s.nickname_or_default().as_deref(), Some("x"));
}

#[test]
fn sent_values_are_validated_and_null_is_still_rejected() {
    assert_eq!(rejected::<Settings>(r#"{"name": "n", "retries": 4}"#).1, "body.retries");
    assert_eq!(rejected::<Settings>(r#"{"name": "n", "theme": "x"}"#).1, "body.theme");
    for field in ["theme", "retries", "tags", "window"] {
        let (status, path, _) = rejected::<Settings>(&format!(r#"{{"name": "n", "{field}": null}}"#));
        assert_eq!((status, path), (422, format!("body.{field}")), "{field}");
    }
    // An untyped schema allows `null` (it is a JSON value like any other).
    let s: Settings = body(r#"{"name": "n", "anyValue": null}"#).unwrap();
    assert_eq!(s.any_value, Some(serde_json::Value::Null));
}

#[test]
fn patch_bodies_keep_left_out_fields_left_out() {
    let p: WidgetPatch = body(r#"{"part": {}}"#).unwrap();
    assert_eq!(p.color, None);
    assert!(p.size.is_absent());
    assert_eq!(p.part.as_ref().unwrap().label, None);
    // The default is there when the handler asks for it.
    assert_eq!(p.color_or_default(), "red");
    assert_eq!(p.part.unwrap().label_or_default(), "plain");
    let w: WidgetInput = body(r#"{"name": "w", "size": null}"#).unwrap();
    assert_eq!((w.color_or_default().as_str(), w.size_or_default()), ("red", None));
}

#[test]
fn recursive_defaults_are_built_one_level_at_a_time() {
    // `child` defaults to `{}`, a `Node` whose own `child` defaults to `{}` again: nothing is
    // expanded until asked for, so this terminates.
    let n: Node = body("{}").unwrap();
    let child = n.child_or_default();
    assert_eq!(child.child, None);
    assert_eq!(child.label_or_default(), "leaf");
    assert_eq!(child.child_or_default().child_or_default().child, None);
    let children = n.children_or_default();
    assert_eq!(children.len(), 2);
    assert_eq!(children[1].label_or_default(), "x");
}

// ---------------------------------------------------------------- additionalProperties: false

#[test]
fn unknown_properties_of_closed_objects_are_rejected_at_their_path() {
    assert!(body::<Part>(r#"{"label": "a"}"#).is_ok());
    let (status, path, message) = rejected::<Part>(r#"{"label": "a", "colour": 1}"#);
    assert_eq!((status, path.as_str()), (422, "body.colour"));
    assert!(message.contains("unknown property") && message.contains("`label`"), "{message}");
    // Nested objects and arrays of objects.
    assert_eq!(rejected::<Outer>(r#"{"inner": {"label": "a", "x": 1}}"#).1, "body.inner.x");
    assert_eq!(
        rejected::<WidgetInput>(r#"{"name": "w", "parts": [{"label": "a"}, {"label": "b", "y": [1]}]}"#).1,
        "body.parts[1].y"
    );
    // An open object inside a closed one keeps unknown keys.
    assert!(body::<Outer>(r#"{"open": {"x": 1, "y": 2}}"#).is_ok());
    // `{type: object, additionalProperties: false}` without properties takes only `{}`.
    assert!(body::<Outer>(r#"{"nothing": {}}"#).is_ok());
    assert_eq!(rejected::<Outer>(r#"{"nothing": {"a": 1}}"#).1, "body.nothing.a");
    // Outside a request, the error still names the problem.
    let error = serde_json::from_str::<Part>(r#"{"label": "a", "colour": 1}"#).unwrap_err();
    assert!(error.to_string().starts_with("unknown property"), "{error}");
}

#[test]
fn read_only_properties_may_be_sent_back_to_a_closed_input() {
    let w: WidgetInput = body(r#"{"id": "w1", "name": "w"}"#).unwrap();
    assert_eq!(w.name, "w");
    // The response view has the field itself.
    let w: Widget = serde_json::from_str(r#"{"id": "w1", "name": "w"}"#).unwrap();
    assert_eq!(w.id.as_deref(), Some("w1"));
    assert_eq!(rejected::<WidgetInput>(r#"{"name": "w", "ident": "w1"}"#).1, "body.ident");
}

#[test]
fn closed_all_of_members_close_the_merged_object() {
    assert!(body::<ClosedChild>(r#"{"id": 1, "extra": "x"}"#).is_ok());
    assert_eq!(rejected::<ClosedChild>(r#"{"id": 1, "other": "x"}"#).1, "body.other");
    // TypeSpec's `unevaluatedProperties: false`.
    assert!(body::<TypeSpecClosed>(r#"{"a": "x"}"#).is_ok());
    assert_eq!(rejected::<TypeSpecClosed>(r#"{"b": "x"}"#).1, "body.b");
    // A member with a typed `additionalProperties` keeps extra keys in the map.
    let m: ClosedWithMap = body(r#"{"a": "x", "n": 1}"#).unwrap();
    assert_eq!(m.additional_properties.get("n"), Some(&1));
}

#[test]
fn discriminators_are_known_keys() {
    assert!(matches!(body::<Shape>(r#"{"kind": "circle", "radius": 1}"#).unwrap(), Shape::Circle(_)));
    // `Square` doesn't declare `kind`, but the union reads it from the same object.
    assert!(matches!(body::<Shape>(r#"{"kind": "square", "side": 1}"#).unwrap(), Shape::Square(_)));
    let (status, path, _) = rejected::<Shape>(r#"{"kind": "square", "side": 1, "radius": 2}"#);
    assert_eq!((status, path.as_str()), (422, "body.radius"));
    // Each closed variant of an untagged union rejects the other's keys.
    assert!(matches!(body::<ClosedOrText>(r#"{"label": "a"}"#).unwrap(), ClosedOrText::Part(_)));
    assert!(matches!(body::<ClosedOrText>(r#"{"inner": {"label": "a"}}"#).unwrap(), ClosedOrText::Outer(_)));
    assert_eq!(rejected::<ClosedOrText>(r#"{"label": "a", "inner": {"label": "a"}}"#).0, 422);
}

#[test]
fn one_of_accepts_exactly_one_variant() {
    assert!(body::<EitherKey>(r#"{"a": "x"}"#).is_ok());
    assert!(body::<EitherKey>(r#"{"b": "x"}"#).is_ok());
    let (status, _, message) = rejected_shape::<EitherKey>(r#"{"a": "x", "b": "y"}"#);
    assert_eq!(status, 422);
    assert!(message.contains("exactly one"), "{message}");
    // 1 is an integer and a number.
    assert!(body::<IntOrNumber>("1.5").is_ok());
    assert_eq!(rejected_shape::<IntOrNumber>("1").0, 422);
    // `anyOf` takes the first match.
    assert!(matches!(body::<AnyKey>(r#"{"a": "x", "b": "y"}"#).unwrap(), AnyKey::AnyKeyVariant1(_)));
    // A generated client reads a server's ambiguous answer: the first variant wins.
    let lenient = validation_extras::rt::lenient_unions(|| serde_json::from_str::<EitherKey>(r#"{"a": "x", "b": "y"}"#));
    assert!(lenient.is_ok());
    assert!(serde_json::from_str::<EitherKey>(r#"{"a": "x", "b": "y"}"#).is_err());
    // Four unions deep, past the depth where variants stop being validated.
    assert!(body::<Nest1>("[[[1.5]]]").is_ok());
    assert_eq!(rejected_shape::<Nest1>("[[[1]]]").0, 422);
}

#[test]
fn key_rules_count_the_keys_sent() {
    assert!(body::<Patch>(r#"{"name": "a"}"#).is_ok());
    assert!(body::<Patch>(r#"{"card": "1", "cvv": "2"}"#).is_ok());
    assert!(rejected_shape::<Patch>("{}").2.contains("at least 1 property"));
    // Unknown keys count, though the struct doesn't keep them.
    assert!(rejected_shape::<Patch>(r#"{"name": "a", "x": 1, "y": 2}"#).2.contains("at most 2 properties"));
    assert!(rejected_shape::<Patch>(r#"{"card": "1"}"#).2.contains("`cvv`"));
    // A client reads a server's answer leniently.
    assert!(validation_extras::rt::lenient_unions(|| serde_json::from_str::<Patch>("{}")).is_ok());
    assert!(body::<WithLabels>(r#"{"labels": {"a": "1", "b": "2"}}"#).is_ok());
    assert_eq!(rejected::<WithLabels>(r#"{"labels": {"a": "1", "b": "2", "c": "3"}}"#).2, "must have at most 2 properties");
    // `propertyNames`: keys are checked, at the key's path.
    assert!(body::<WithLabels>(r#"{"tags": {"ab": 1}}"#).is_ok());
    let (_, path, message) = rejected::<WithLabels>(r#"{"tags": {"ab": 1, "Ab": 2}}"#);
    assert_eq!(path, "body.tags.Ab");
    assert!(message.contains("pattern"), "{message}");
    assert!(rejected::<WithLabels>(r#"{"tags": {"abcdef": 1}}"#).2.contains('5'));
}

#[test]
fn not_rejects_what_its_schema_accepts() {
    assert!(body::<NotRules>(r#"{"port": 65533, "code": "ab", "tags": ["a"]}"#).is_ok());
    assert!(body::<NotRules>(r#"{"keyed": null}"#).is_ok());
    assert!(body::<NotRules>(r#"{"keyed": {"ab": "x"}}"#).is_ok());
    assert_eq!(rejected::<NotRules>(r#"{"keyed": {"abc": "x"}}"#).1, "body.keyed.abc");
    assert_eq!(rejected::<NotRules>(r#"{"never": ""}"#).1, "body.never");
    let (_, path, message) = rejected::<NotRules>(r#"{"port": 65534}"#);
    assert_eq!(path, "body.port");
    assert!(message.contains("must not match"), "{message}");
    assert_eq!(rejected::<NotRules>(r#"{"code": "xy"}"#).1, "body.code");
    assert_eq!(rejected::<NotRules>(r#"{"tags": []}"#).1, "body.tags");
}

#[test]
fn if_prefix_items_and_pattern_properties_are_checked() {
    assert!(body::<KeywordRules>(r#"{"code": "xab", "pair": [1, 9, 100], "labels": {"x-a": "abc", "y": "long text"}}"#).is_ok());
    assert!(body::<KeywordRules>(r#"{"code": "ab", "pair": [5]}"#).is_ok());
    // `if` matched, `then` broken; not matched, `else` broken.
    assert_eq!(rejected::<KeywordRules>(r#"{"code": "xa"}"#).1, "body.code");
    assert_eq!(rejected::<KeywordRules>(r#"{"code": "abc"}"#).1, "body.code");
    assert_eq!(rejected::<KeywordRules>(r#"{"pair": [0]}"#).1, "body.pair[0]");
    assert_eq!(rejected::<KeywordRules>(r#"{"pair": [1, 10]}"#).1, "body.pair[1]");
    assert_eq!(rejected::<KeywordRules>(r#"{"labels": {"x-a": "abcd"}}"#).1, "body.labels.x-a");
    // `then` alone, `else` alone.
    assert!(body::<KeywordRules>(r#"{"short": "ab", "long": "bbbbbb"}"#).is_ok());
    assert!(body::<KeywordRules>(r#"{"short": "a", "long": "abc"}"#).is_ok());
    assert_eq!(rejected::<KeywordRules>(r#"{"short": "A"}"#).1, "body.short");
    assert_eq!(rejected::<KeywordRules>(r#"{"long": "bcd"}"#).1, "body.long");
}

#[test]
fn contains_counts_the_matching_items() {
    assert!(body::<ContainsRules>(r#"{"codes": ["a", "xb"], "scores": [1, 10, 20]}"#).is_ok());
    assert!(body::<ContainsRules>(r#"{"scores": [10, 11, 12]}"#).is_ok());
    let (_, path, message) = rejected::<ContainsRules>(r#"{"codes": ["a", "b"]}"#);
    assert_eq!(path, "body.codes");
    assert!(message.contains("at least 1"), "{message}");
    assert_eq!(rejected::<ContainsRules>(r#"{"scores": [10, 1]}"#).1, "body.scores");
    assert_eq!(rejected::<ContainsRules>(r#"{"scores": [10, 11, 12, 13]}"#).1, "body.scores");
    // `minContains: 0`, nullable: at most one short item, `null` fine.
    assert!(body::<ContainsRules>(r#"{"optional": null}"#).is_ok());
    assert!(body::<ContainsRules>(r#"{"optional": ["long", "a"]}"#).is_ok());
    assert_eq!(rejected::<ContainsRules>(r#"{"optional": ["a", "b"]}"#).1, "body.optional");
}

#[test]
fn binary_text_with_a_length_is_checked() {
    assert!(body::<BinaryText>(r#"{"b": "abc"}"#).is_ok());
    assert_eq!(rejected::<BinaryText>(r#"{"b": "abcd"}"#).1, "body.b");
}

#[test]
fn all_of_intersects_redefined_properties() {
    assert!(body::<Narrowed>(r#"{"name": "abc", "score": 5}"#).is_ok());
    assert_eq!(rejected::<Narrowed>(r#"{"name": "a"}"#).1, "body.name");
    assert_eq!(rejected::<Narrowed>(r#"{"name": "abcdef"}"#).1, "body.name");
    assert_eq!(rejected::<Narrowed>(r#"{"name": "abc", "score": -1}"#).1, "body.score");
    assert_eq!(rejected::<Narrowed>(r#"{"name": "abc", "score": 11}"#).1, "body.score");
    assert!(body::<Widened>(r#"{"w": "a"}"#).is_ok());
    assert_eq!(rejected_shape::<Widened>(r#"{"w": null}"#).0, 422);
    assert!(body::<TwoNullable>(r#"{"v": 1}"#).is_ok());
    assert_eq!(rejected_shape::<TwoNullable>(r#"{"v": null}"#).0, 422);
    assert!(body::<RefNullable>(r#"{"v": "a"}"#).is_ok());
    assert_eq!(rejected_shape::<RefNullable>(r#"{"v": null}"#).0, 422);
    assert!(body::<RefOrNull>(r#"{"v": "a"}"#).is_ok());
    assert_eq!(rejected_shape::<RefOrNull>(r#"{"v": null}"#).0, 422);
    assert!(body::<UsesNamedRefOrNull>(r#"{"v": "a"}"#).is_ok());
    assert_eq!(rejected_shape::<UsesNamedRefOrNull>(r#"{"v": null}"#).0, 422);
    // That union rejects `null`, so here only `{type: null}` accepts it.
    assert!(body::<OuterOneOf>(r#"{"v": null}"#).is_ok());
    assert!(body::<NullNarrowed>(r#"{"x": "ab"}"#).is_ok());
    assert_eq!(rejected_shape::<NullNarrowed>(r#"{"x": null}"#).0, 422);
    assert_eq!(rejected::<NullNarrowed>(r#"{"x": "a"}"#).1, "body.x");
}

// ---------------------------------------------------------------- uniqueItems

#[test]
fn unique_items_use_json_equality() {
    let ok = |text: &str| body::<Collections>(text).is_ok();
    let dup = |text: &str| rejected::<Collections>(text);
    assert!(ok(r#"{"names": ["a", "b"], "counts": [1, 2], "ratios": [1.5, 2], "levels": ["alpha", "beta"]}"#));
    assert_eq!(dup(r#"{"names": ["a", "b", "a"]}"#).1, "body.names");
    assert!(dup(r#"{"names": ["a", "b", "a"]}"#).2.contains("items 0 and 2"));
    assert_eq!(dup(r#"{"counts": [3, 3]}"#).1, "body.counts");
    assert_eq!(dup(r#"{"ratios": [1, 1.0]}"#).1, "body.ratios");
    assert_eq!(dup(r#"{"ratios": [0.0, -0.0]}"#).1, "body.ratios");
    assert_eq!(dup(r#"{"levels": ["beta", "beta"]}"#).1, "body.levels");
    // Any JSON: numbers by value, objects regardless of key order, arrays in order.
    assert_eq!(dup(r#"{"anything": [1, "1", 1.0]}"#).1, "body.anything");
    // However the number is written or stored: u64, f64 in exponent form, negative zero.
    assert_eq!(dup(r#"{"anything": [10000000000000000000, 1e19]}"#).1, "body.anything");
    assert_eq!(dup(r#"{"anything": [-5, -0.5e1]}"#).1, "body.anything");
    assert_eq!(dup(r#"{"windows": [{"start": 1, "x": 10000000000000000000}, {"start": 1, "x": 1e19}]}"#).1, "body.windows");
    assert!(ok(r#"{"anything": [9007199254740993, 9007199254740992.0, -5, 5]}"#));
    // An integral float is the integer it equals, even past i64.
    assert_eq!(dup(r#"{"anything": [9223372036854775808, 9223372036854775808.0]}"#).1, "body.anything");
    assert_eq!(dup(r#"{"anything": [-9223372036854775808, -9223372036854775808.0]}"#).1, "body.anything");
    assert_eq!(dup(r#"{"anything": [18446744073709551616.0, 1.8446744073709552e19]}"#).1, "body.anything");
    assert!(ok(r#"{"anything": [18446744073709551615, 18446744073709551616.0, 9007199254740993, 9007199254740993.0]}"#));
    assert_eq!(dup(r#"{"anything": [{"a": 1, "b": [2]}, {"b": [2.0], "a": 1}]}"#).1, "body.anything");
    assert!(ok(r#"{"anything": [[1, 2], [2, 1], {"a": 1}, {"a": "1"}, null, false, 0]}"#));
    // Arrays of objects, and nested arrays at each level.
    assert!(ok(r#"{"windows": [{"start": 1}, {"start": 1, "size": 5}]}"#));
    assert_eq!(dup(r#"{"windows": [{"start": 1}, {"start": 2}, {"start": 1}]}"#).1, "body.windows");
    assert!(ok(r#"{"grid": [[1, 2], [2, 1]]}"#));
    assert_eq!(dup(r#"{"grid": [[1, 2], [1, 2]]}"#).1, "body.grid");
    assert_eq!(dup(r#"{"grid": [[1], [2, 2]]}"#).1, "body.grid[1]");
}

#[test]
fn unique_items_compare_objects_as_sent() {
    let ok = |text: &str| body::<Collections>(text).is_ok();
    let dup = |text: &str| rejected::<Collections>(text);
    // `Window` ignores keys it doesn't declare; the items still differ as JSON.
    assert!(ok(r#"{"windows": [{"start": 1, "x": 1}, {"start": 1, "x": 2}]}"#));
    assert_eq!(dup(r#"{"windows": [{"start": 1, "x": 1}, {"x": 1.0, "start": 1}]}"#).1, "body.windows");
    // Nested arrays, nullable fields, extra keys of the map, union variants.
    assert!(ok(r#"{"windowGrid": [[{"start": 1, "x": 1}, {"start": 1}]]}"#));
    assert_eq!(dup(r#"{"windowGrid": [[{"start": 1}], [{"start": 2}, {"start": 2}]]}"#).1, "body.windowGrid[1]");
    assert!(ok(r#"{"maybeWindows": null}"#));
    assert_eq!(dup(r#"{"maybeWindows": [{"start": 1}, {"start": 1}]}"#).1, "body.maybeWindows");
    assert!(ok(r#"{"extra": [{"start": 1, "x": 1}, {"start": 1, "x": 2}]}"#));
    assert_eq!(dup(r#"{"extra": [{"start": 1}, {"start": 1}]}"#).1, "body.extra");
    assert!(ok(r#"{"windowsOrText": [{"start": 1, "x": 1}, {"start": 1, "x": 2}]}"#));
    assert!(dup(r#"{"windowsOrText": [{"start": 1}, {"start": 1}]}"#).0 == 422);
    // Errors inside still have their path.
    assert_eq!(dup(r#"{"windows": [{"start": 1}, {"start": "x"}]}"#).1, "body.windows[1].start");
    // Required and required-nullable fields.
    assert!(body::<NeedsWindows>(r#"{"windows": [], "maybe": null}"#).is_ok());
    assert_eq!(rejected::<NeedsWindows>(r#"{"maybe": null}"#).0, 422);
    assert_eq!(rejected::<NeedsWindows>(r#"{"windows": []}"#).0, 422, "required even when nullable");
    assert_eq!(rejected::<NeedsWindows>(r#"{"windows": [{"start": 1}, {"start": 1}], "maybe": null}"#).1, "body.windows");
    assert_eq!(rejected::<NeedsWindows>(r#"{"windows": [], "maybe": [{"start": 1}, {"start": 1}]}"#).1, "body.maybe");
    let n: NeedsWindows = body(r#"{"windows": [], "maybe": null, "later": null}"#).unwrap();
    assert!(n.later.is_null());
    let n: NeedsWindows = body(r#"{"windows": [], "maybe": null}"#).unwrap();
    assert!(n.later.is_absent());
}

#[test]
fn ignored_read_only_keys_make_input_items_different() {
    let c: CollectionsInput = body(r#"{"widgets": [{"id": "a", "name": "w"}, {"id": "b", "name": "w"}]}"#).unwrap();
    assert_eq!(c.widgets.unwrap().len(), 2);
    assert_eq!(rejected::<CollectionsInput>(r#"{"widgets": [{"id": "a", "name": "w"}, {"name": "w", "id": "a"}]}"#).1, "body.widgets");
}

#[test]
fn unique_items_stay_linear_on_large_arrays() {
    // Pairwise comparison would take billions of steps here.
    let many: Vec<String> = (0..50_000).map(|i| format!(r#"{{"start": {i}}}"#)).collect();
    let text = format!(r#"{{"windows": [{}]}}"#, many.join(","));
    let started = std::time::Instant::now();
    assert!(body::<Collections>(&text).is_ok());
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

// ---------------------------------------------------------------- multipleOf

#[test]
fn multiples_are_exact() {
    let ok = |text: &str| body::<Multiples>(text).is_ok();
    let bad = |text: &str| rejected::<Multiples>(text);
    assert!(ok(r#"{"five": 15, "half": 3, "cents": 19.99, "tenth": 0.3, "both": 12, "items": [4, 8]}"#));
    assert!(ok(r#"{"five": -10, "cents": 0.07, "tenth": 2.7}"#));
    assert!(ok(r#"{"five": 0}"#));
    assert_eq!(bad(r#"{"five": 7}"#), (422, "body.five".into(), "must be a multiple of 5".into()));
    assert_eq!(bad(r#"{"cents": 0.001}"#).1, "body.cents");
    assert_eq!(bad(r#"{"cents": 19.995}"#).1, "body.cents");
    assert_eq!(bad(r#"{"tenth": 0.35}"#).1, "body.tenth");
    // Both divisors of a `$ref` and its use apply.
    assert_eq!(bad(r#"{"both": 4}"#).1, "body.both");
    assert_eq!(bad(r#"{"both": 9}"#).1, "body.both");
    assert_eq!(bad(r#"{"items": [4, 6]}"#).1, "body.items[1]");
    // 2^53 + 1 stays exact: an f64 divisor would be 2^53.
    assert!(ok(r#"{"huge": 0}"#));
    assert!(ok(r#"{"huge": -9007199254740993}"#));
    assert_eq!(bad(r#"{"huge": 9007199254740992}"#).1, "body.huge");
    // Exact decimals, however large the quotient.
    assert!(ok(r#"{"big": 100000000000000.1}"#));
    assert_eq!(bad(r#"{"big": 100000000000000.05}"#).1, "body.big");
    // A huge divisor is shown as written, not as 301 digits.
    assert_eq!(bad(r#"{"huger": 5}"#).2, "must be a multiple of 1e300");
    // Integer enums keep the constraints next to them.
    assert!(ok(r#"{"pair": 2, "inlinePair": 2}"#));
    assert_eq!(bad(r#"{"pair": 3}"#).1, "body.pair");
    assert_eq!(bad(r#"{"inlinePair": 3}"#).1, "body.inlinePair");
    // Divisors that aren't positive are dropped (with a warning when generating).
    assert!(ok(r#"{"zero": 7, "negative": 0.5}"#));
}
"###,
    )
    .unwrap();
    let result = Command::new(env!("CARGO"))
        .args(["test", "--quiet"])
        .current_dir(&out)
        .env("CARGO_TARGET_DIR", work_dir().join("target"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "behaviour tests failed:\n{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

/// Generates `fixture`, adds tokio and tower as dev-dependencies, and runs `source` as an
/// integration test of the generated crate.
fn run_in_generated_crate(fixture: &str, test: &str, source: &str) {
    run_in_typed_crate(fixture, fixture, "", test, source);
}

/// [`run_in_generated_crate`] for `spec` (a fixture name) generated as crate `fixture` with
/// `--format-types format_types`.
fn run_in_typed_crate(fixture: &str, spec: &str, format_types: &str, test: &str, source: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    generate_and_check_file(
        fixture,
        &root.join("tests/fixtures").join(format!("{spec}.yaml")),
        format_types,
    );
    let out = work_dir().join(fixture);
    let manifest = out.join("Cargo.toml");
    let deps = "\n[dev-dependencies]\ntokio = { version = \"1\", features = [\"macros\", \"rt\"] }\ntower = { version = \"0.5\", features = [\"util\"] }\n";
    let text = std::fs::read_to_string(&manifest).unwrap();
    if !text.contains("[dev-dependencies]") {
        std::fs::write(&manifest, text + deps).unwrap();
    }
    std::fs::write(out.join("tests").join(format!("{test}.rs")), source).unwrap();
    let result = Command::new(env!("CARGO"))
        .args(["test", "--quiet", "--test", test])
        .current_dir(&out)
        .env("CARGO_TARGET_DIR", work_dir().join("target"))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{fixture}: {test} failed:\n{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

/// `deepObject` and form-style object query parameters parse into structs and maps, are
/// validated at `name.property`, and report problems like other parameters.
#[test]
fn query_objects_parse_and_validate() {
    run_in_generated_crate(
        "query-objects",
        "query_objects",
        r###"
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use query_objects::models::*;
use query_objects::rt::{self, Ctx};
use query_objects::server::*;
use tower::ServiceExt;

#[derive(Default)]
struct Probe {
    orders: Mutex<Option<ListOrdersRequest>>,
    search: Mutex<Option<SearchRequest>>,
    counts: Mutex<Option<CountsRequest>>,
    closed: Mutex<Option<ClosedFilterRequest>>,
    spread: Mutex<Option<SpreadRequest>>,
    flat: Mutex<Option<FlatRequest>>,
    extra: Mutex<Option<ExtraRequest>>,
    mix: Mutex<Option<MixRequest>>,
    two: Mutex<Option<TwoRequest>>,
}

impl DefaultApi for Probe {
    type Error = rt::Error;
    async fn list_orders(&self, _: Ctx, request: ListOrdersRequest) -> Result<ListOrdersResponse, Self::Error> {
        *self.orders.lock().unwrap() = Some(request);
        Ok(ListOrdersResponse::no_content())
    }
    async fn search(&self, _: Ctx, request: SearchRequest) -> Result<SearchResponse, Self::Error> {
        *self.search.lock().unwrap() = Some(request);
        Ok(SearchResponse::no_content())
    }
    async fn counts(&self, _: Ctx, request: CountsRequest) -> Result<CountsResponse, Self::Error> {
        *self.counts.lock().unwrap() = Some(request);
        Ok(CountsResponse::no_content())
    }
    async fn closed_filter(&self, _: Ctx, request: ClosedFilterRequest) -> Result<ClosedFilterResponse, Self::Error> {
        *self.closed.lock().unwrap() = Some(request);
        Ok(ClosedFilterResponse::no_content())
    }
    async fn spread(&self, _: Ctx, request: SpreadRequest) -> Result<SpreadResponse, Self::Error> {
        *self.spread.lock().unwrap() = Some(request);
        Ok(SpreadResponse::no_content())
    }
    async fn flat(&self, _: Ctx, request: FlatRequest) -> Result<FlatResponse, Self::Error> {
        *self.flat.lock().unwrap() = Some(request);
        Ok(FlatResponse::no_content())
    }
    async fn extra(&self, _: Ctx, request: ExtraRequest) -> Result<ExtraResponse, Self::Error> {
        *self.extra.lock().unwrap() = Some(request);
        Ok(ExtraResponse::no_content())
    }
    async fn mix(&self, _: Ctx, request: MixRequest) -> Result<MixResponse, Self::Error> {
        *self.mix.lock().unwrap() = Some(request);
        Ok(MixResponse::no_content())
    }
    async fn two(&self, _: Ctx, request: TwoRequest) -> Result<TwoResponse, Self::Error> {
        *self.two.lock().unwrap() = Some(request);
        Ok(TwoResponse::no_content())
    }
}

/// Sends `GET uri`: the status, the body as JSON (`null` when empty), and the probe.
async fn get(uri: &str) -> (StatusCode, serde_json::Value, Arc<Probe>) {
    let probe = Arc::new(Probe::default());
    let app = router(probe.clone());
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body = if bytes.is_empty() { serde_json::Value::Null } else { serde_json::from_slice(&bytes).unwrap() };
    (status, body, probe)
}

/// The rejection's title and its errors as `(path, message)`.
async fn rejected(uri: &str) -> (StatusCode, String, Vec<(String, String)>) {
    let (status, body, probe) = get(uri).await;
    assert!(probe.orders.lock().unwrap().is_none() && probe.search.lock().unwrap().is_none(), "{uri} reached the handler");
    let errors = body["errors"].as_array().cloned().unwrap_or_default();
    let errors = errors.iter().map(|e| (e["path"].as_str().unwrap().to_string(), e["message"].as_str().unwrap().to_string())).collect();
    (status, body["title"].as_str().unwrap().to_string(), errors)
}

#[tokio::test]
async fn deep_objects_parse_into_the_schema_type() {
    let (status, _, probe) = get("/orders?filter[status]=paid&filter[user_id]=3&filter[ids]=1&filter[ids][]=2&filter[price]=9.5&filter[active]=true&page=2&other=x").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let request = probe.orders.lock().unwrap().clone().unwrap();
    let filter = request.filter.unwrap();
    assert_eq!(filter.status, Some(OrderFilterStatus::Paid));
    assert_eq!(filter.user_id, Some(3));
    assert_eq!(filter.ids, Some(vec![1, 2]), "repeated keys, and PHP's `[]`, make an array in the order sent");
    assert_eq!(filter.price, Some(9.5));
    assert_eq!(filter.active, Some(true));
    assert_eq!(filter.name, None);
    assert_eq!(request.page, Some(2));
    // Percent-encoded brackets are the same keys.
    let (status, _, probe) = get("/orders?filter%5Bstatus%5D=open").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(probe.orders.lock().unwrap().clone().unwrap().filter.unwrap().status, Some(OrderFilterStatus::Open));
}

#[tokio::test]
async fn optional_objects_are_none_without_their_keys() {
    let (status, _, probe) = get("/orders?page=1&filter=paid").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(probe.orders.lock().unwrap().clone().unwrap().filter.is_none());
    let (status, _, probe) = get("/counts").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(probe.counts.lock().unwrap().clone().unwrap().min.is_none());
}

#[tokio::test]
async fn required_objects_must_be_sent() {
    let (status, title, errors) = rejected("/search").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(title, "missing required query parameter `filter`");
    assert!(errors.is_empty(), "the title says it all, as for other parameters");
    let (status, title, _) = rejected("/closed?status=paid").await;
    assert_eq!((status, title.as_str()), (StatusCode::BAD_REQUEST, "missing required query parameter `f`"));
}

#[tokio::test]
async fn maps_take_any_key() {
    let (status, _, probe) = get("/search?filter[name]=rex&filter[city]=paris").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let filter = probe.search.lock().unwrap().clone().unwrap().filter;
    assert_eq!(filter, HashMap::from([("name".to_string(), "rex".to_string()), ("city".to_string(), "paris".to_string())]));
    let (status, _, probe) = get("/counts?min[a]=1&min[b]=0").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(probe.counts.lock().unwrap().clone().unwrap().min.unwrap(), HashMap::from([("a".to_string(), 1), ("b".to_string(), 0)]));
}

#[tokio::test]
async fn values_are_validated_at_their_property() {
    let (status, title, errors) = rejected("/orders?filter[user_id]=0&filter[name]=a&filter[ids]=1&filter[ids]=2&filter[ids]=3&filter[ids]=4").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(title, "invalid request parameters");
    let mut errors = errors;
    errors.sort();
    assert_eq!(
        errors,
        vec![
            ("filter.ids".to_string(), "must have at most 3 items".to_string()),
            ("filter.name".to_string(), "must be at least 2 characters long".to_string()),
            ("filter.user_id".to_string(), "must be at least 1".to_string()),
        ]
    );
    let (_, _, errors) = rejected("/search?filter[name]=toolong").await;
    assert_eq!(errors, vec![("filter.name".to_string(), "must be at most 5 characters long".to_string())]);
    let (_, _, errors) = rejected("/counts?min[a]=-1").await;
    assert_eq!(errors, vec![("min.a".to_string(), "must be at least 0".to_string())]);
}

#[tokio::test]
async fn values_that_do_not_parse_are_400s() {
    let (status, title, _) = rejected("/orders?filter[user_id]=abc").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(title, "invalid query parameter `filter[user_id]`: expected an integer, got `abc`");
    let (_, title, _) = rejected("/orders?filter[status]=gone").await;
    assert!(title.starts_with("invalid query parameter `filter[status]`: unknown variant `gone`"), "{title}");
    let (_, title, _) = rejected("/orders?filter[active]=yes").await;
    assert_eq!(title, "invalid query parameter `filter[active]`: expected `true` or `false`, got `yes`");
    let (_, title, _) = rejected("/orders?filter[price]=inf").await;
    assert_eq!(title, "invalid query parameter `filter[price]`: `inf` is out of range", "as for plain parameters");
    let (_, title, _) = rejected("/orders?filter[ids]=1&filter[ids]=x").await;
    assert_eq!(title, "invalid query parameter `filter[ids]`: expected an integer, got `x`");
    let (_, title, _) = rejected("/counts?min[a]=1.5").await;
    assert_eq!(title, "invalid query parameter `min[a]`: expected an integer, got `1.5`");
}

#[tokio::test]
async fn a_single_value_sent_twice_is_rejected() {
    let (status, title, _) = rejected("/orders?filter[status]=paid&filter[status]=open").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(title, "invalid query parameter `filter[status]`: expected one value, got 2");
}

#[tokio::test]
async fn nested_keys_are_rejected() {
    let (status, title, _) = rejected("/orders?filter[user][id]=3").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(title, "invalid query parameter `filter[user][id]`: nested keys aren't supported: send `name[property]=value`");
}

#[tokio::test]
async fn closed_objects_reject_unknown_keys_and_need_required_ones() {
    let (status, _, probe) = get("/closed?f[status]=open&f[min]=2").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let f = probe.closed.lock().unwrap().clone().unwrap().f;
    assert_eq!((f.status, f.min), (ClosedFilterFStatus::Open, Some(2)));
    let (status, title, _) = rejected("/closed?f[status]=open&f[colour]=red").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(title, "invalid query parameter `f[colour]`: unknown property; expected one of `status`, `min`");
    let (_, title, _) = rejected("/closed?f[min]=2").await;
    assert_eq!(title, "invalid query parameter `f`: missing field `status`");
}

#[tokio::test]
async fn form_objects_spread_their_properties() {
    let (status, _, probe) = get("/spread?x=1&y=2&label=a").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let request = probe.spread.lock().unwrap().clone().unwrap();
    let point = request.point.unwrap();
    assert_eq!((point.x, point.y, request.label.as_deref()), (Some(1), Some(2), Some("a")));
    let (status, _, probe) = get("/spread?label=a").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(probe.spread.lock().unwrap().clone().unwrap().point.is_none(), "other parameters' keys aren't the object's");
    let (_, title, errors) = rejected("/spread?y=101").await;
    assert_eq!((title.as_str(), errors), ("invalid request parameters", vec![("point.y".to_string(), "must be at most 100".to_string())]));
    let (_, title, _) = rejected("/spread?x=a").await;
    assert_eq!(title, "invalid query parameter `x` (in `point`): expected an integer, got `a`");
}

#[tokio::test]
async fn numbers_parse_as_plain_parameters_do() {
    for bad in ["05", "+5", "5.0", "-"] {
        let (status, title, _) = rejected(&format!("/orders?filter[user_id]={}", bad.replace('+', "%2B"))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(title, format!("invalid query parameter `filter[user_id]`: expected an integer, got `{bad}`"));
        let (status, _, _) = get(&format!("/orders?page={}", bad.replace('+', "%2B"))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "plain parameters agree: {bad}");
    }
    let (_, title, _) = rejected("/orders?filter[price]=1e999").await;
    assert_eq!(title, "invalid query parameter `filter[price]`: `1e999` is out of range");
}

#[tokio::test]
async fn empty_property_names_are_rejected() {
    let (status, title, _) = rejected("/orders?filter[]=x").await;
    assert_eq!((status, title.as_str()), (StatusCode::BAD_REQUEST, "invalid query parameter `filter[]`: empty property name"));
    let (status, title, _) = rejected("/search?filter[]=x").await;
    assert_eq!((status, title.as_str()), (StatusCode::BAD_REQUEST, "invalid query parameter `filter[]`: empty property name"));
}

#[tokio::test]
async fn declared_and_additional_properties_are_both_typed() {
    let (status, _, probe) = get("/extra?filter[name]=rex&filter[count]=3&filter[age]=7").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let filter = probe.extra.lock().unwrap().clone().unwrap().filter.unwrap();
    assert_eq!(filter.name.as_deref(), Some("rex"));
    assert_eq!(filter.additional_properties, HashMap::from([("count".to_string(), 3), ("age".to_string(), 7)]));
    let (_, title, _) = rejected("/extra?filter[count]=x").await;
    assert_eq!(title, "invalid query parameter `filter[count]`: expected an integer, got `x`");
    let (_, _, errors) = rejected("/extra?filter[count]=-1").await;
    assert_eq!(errors, vec![("filter.count".to_string(), "must be at least 0".to_string())]);
}

#[tokio::test]
async fn keys_belong_to_the_parameter_that_declares_them() {
    // A deepObject's keys never reach an exploded (and closed) object.
    let (status, _, probe) = get("/mix?filter[a]=s&x=1").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let request = probe.mix.lock().unwrap().clone().unwrap();
    assert_eq!(request.filter.unwrap().a.as_deref(), Some("s"));
    assert_eq!(request.point.unwrap().x, Some(1));
    // Two exploded objects each take the properties they declare.
    let (status, _, probe) = get("/two?x=1&y=2&shared=s").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let request = probe.two.lock().unwrap().clone().unwrap();
    let (a, b) = (request.a.unwrap(), request.b.unwrap());
    assert_eq!((a.x, a.shared.as_deref(), b.y, b.shared.as_deref()), (Some(1), Some("s"), Some(2), Some("s")));
    // A key no parameter declares is rejected by the closed object it reaches.
    let (status, title, _) = rejected("/two?x=1&utm_source=mail").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(title, "invalid query parameter `utm_source` (in `a`): unknown property; expected one of `x`, `shared`");
}

#[tokio::test]
async fn unexploded_form_objects_are_key_value_lists() {
    let (status, _, probe) = get("/flat?color=R,100,G,200").await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let color = probe.flat.lock().unwrap().clone().unwrap().color;
    assert_eq!((color.r, color.g), (Some(100), Some(200)));
    let (_, title, _) = rejected("/flat?color=R,100,G").await;
    assert_eq!(title, "invalid query parameter `color`: expected comma-separated `key,value` pairs");
}
"###,
    );
}

/// Object query parameters holding typed formats (`--format-types chrono,uuid,ip`) read
/// them through `rt::Wire`, in structs, maps and `additionalProperties`.
#[test]
fn typed_query_objects_parse() {
    run_in_typed_crate(
        "query-objects-typed",
        "query-objects-typed",
        "chrono,uuid,ip",
        "typed",
        r###"
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use query_objects_typed::rt::{self, Ctx};
use query_objects_typed::server::*;
use tower::ServiceExt;

#[derive(Default)]
struct Probe(Mutex<Option<ListEventsRequest>>);

impl DefaultApi for Probe {
    type Error = rt::Error;
    async fn list_events(&self, _: Ctx, request: ListEventsRequest) -> Result<ListEventsResponse, Self::Error> {
        *self.0.lock().unwrap() = Some(request);
        Ok(ListEventsResponse::no_content())
    }
}

const ID: &str = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";

async fn get(uri: &str) -> (StatusCode, String, Option<ListEventsRequest>) {
    let probe = Arc::new(Probe::default());
    let request = Request::builder().uri(uri).body(Body::empty()).unwrap();
    let response = router(probe.clone()).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let request = probe.0.lock().unwrap().clone();
    (status, String::from_utf8(bytes.to_vec()).unwrap(), request)
}

#[tokio::test]
async fn typed_values_are_parsed() {
    let uri = format!(
        "/events?owners[alice]={ID}&filter[day]=2024-02-29&filter[from]=192.0.2.1&filter[ids]={ID}&filter[at]=2026-12-05T13:02:00Z&start=2024-01-01"
    );
    let (status, body, request) = get(&uri).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let request = request.unwrap();
    let id: uuid::Uuid = ID.parse().unwrap();
    assert_eq!(request.owners.unwrap()["alice"], id);
    let filter = request.filter.unwrap();
    assert_eq!(filter.day, Some(chrono::NaiveDate::from_ymd_opt(2024, 2, 29).unwrap()));
    assert_eq!(filter.from, Some(std::net::Ipv4Addr::new(192, 0, 2, 1)));
    assert_eq!(filter.ids, Some(vec![id]));
    assert_eq!(filter.additional_properties["at"], chrono::DateTime::parse_from_rfc3339("2026-12-05T13:02:00Z").unwrap());
    assert_eq!(request.window.unwrap().start, Some(chrono::NaiveDate::from_ymd_opt(2024, 1, 1).unwrap()));
}

#[tokio::test]
async fn typed_values_are_checked() {
    for uri in [
        "/events?owners[alice]=nope",
        "/events?filter[day]=2024-02-30",
        "/events?filter[from]=300.0.0.1",
        "/events?filter[at]=2026-12-05",
        "/events?start=1",
    ] {
        let (status, body, _) = get(uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
    }
    let (_, body, _) = get("/events?owners[alice]=nope").await;
    assert!(body.contains("owners[alice]"), "{body}");
}
"###,
    );
}

/// Every request crabspec rejects goes through the router's `ProblemRenderer`; the default
/// one keeps crabspec's own body.
#[test]
fn problems_can_be_rendered_by_the_app() {
    run_in_generated_crate(
        "problems",
        "problems",
        r###"
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderValue, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use problems::rt::{self, AuthError, Ctx, Problem, ProblemKind, ProblemRenderer};
use problems::server::*;
use tower::ServiceExt;

struct App;

impl Security for App {
    type Principal = ();
    async fn bearer(&self, _: Operation, token: &str, _: &[&str]) -> Result<(), AuthError> {
        match token {
            "ok" => Ok(()),
            "no" => Err(AuthError::Forbidden),
            _ => Err(AuthError::Invalid),
        }
    }
}

impl DefaultApi for App {
    type Error = rt::Error;
    async fn put_todo(&self, _: Ctx<()>, _: PutTodoRequest) -> Result<PutTodoResponse, Self::Error> {
        Ok(PutTodoResponse::no_content())
    }
    async fn secret(&self, _: Ctx<()>, _: SecretRequest) -> Result<SecretResponse, Self::Error> {
        Ok(SecretResponse::no_content())
    }
}

/// `{message, errors: {field: [messages]}}`, with the kind in a header for the tests.
#[derive(Clone)]
struct FieldErrors;

impl ProblemRenderer for FieldErrors {
    fn render(&self, problem: Problem) -> Response {
        let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for error in &problem.errors {
            let field = error.segments.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(".");
            let location = error.location.map_or("", |l| l.as_str());
            errors.entry(field).or_default().push(format!("{location}:{}:{}", error.code.as_str(), error.message));
        }
        let body = serde_json::json!({ "message": problem.title, "errors": errors });
        let mut response = (problem.status, axum::Json(body)).into_response();
        response.headers_mut().insert("x-kind", HeaderValue::from_str(&format!("{:?}", problem.kind)).unwrap());
        response
    }
}

struct Sent {
    status: StatusCode,
    kind: Option<String>,
    challenge: Option<String>,
    body: String,
}

async fn send(app: axum::Router, request: Request<Body>) -> Sent {
    let response = app.layer(DefaultBodyLimit::max(64)).oneshot(request).await.unwrap();
    let header = |name| response.headers().get(name).map(|v: &HeaderValue| v.to_str().unwrap().to_string());
    let (status, kind, challenge) = (response.status(), header("x-kind"), header("www-authenticate"));
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    Sent { status, kind, challenge, body: String::from_utf8(bytes.to_vec()).unwrap() }
}

fn put(uri: &str, content_type: Option<&str>, body: &str) -> Request<Body> {
    let mut request = Request::builder().method(Method::PUT).uri(uri);
    if let Some(content_type) = content_type {
        request = request.header(header::CONTENT_TYPE, content_type);
    }
    request.body(Body::from(body.to_string())).unwrap()
}

const JSON: Option<&str> = Some("application/json");

fn secret(token: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().uri("/secret");
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    request.body(Body::empty()).unwrap()
}

/// Every kind of rejection: the request, its status, kind, the default body and the custom one.
fn cases() -> Vec<(Request<Body>, StatusCode, &'static str, &'static str, &'static str)> {
    vec![
        (
            put("/todos/%FF.json?limit=1", JSON, r#"{"title":"ok"}"#),
            StatusCode::BAD_REQUEST,
            "MalformedUri",
            "Invalid URL: Invalid UTF-8 in `id`",
            r#"{"errors":{},"message":"Invalid URL: Invalid UTF-8 in `id`"}"#,
        ),
        (
            put("/todos/1.xml?limit=1", JSON, r#"{"title":"ok"}"#),
            StatusCode::NOT_FOUND,
            "NotFound",
            r#"{"title":"not found"}"#,
            r#"{"errors":{},"message":"not found"}"#,
        ),
        (
            put("/todos/1.json", JSON, r#"{"title":"ok"}"#),
            StatusCode::BAD_REQUEST,
            "MissingParameter",
            r#"{"title":"missing required query parameter `limit`"}"#,
            r#"{"errors":{"limit":["query:required:is required"]},"message":"missing required query parameter `limit`"}"#,
        ),
        (
            put("/todos/x.json?limit=1", JSON, r#"{"title":"ok"}"#),
            StatusCode::BAD_REQUEST,
            "MalformedParameter",
            r#"{"title":"invalid path parameter `id`: expected an integer, got `x`"}"#,
            r#"{"errors":{"id":["path:invalid:expected an integer, got `x`"]},"message":"invalid path parameter `id`: expected an integer, got `x`"}"#,
        ),
        (
            put("/todos/1.json?limit=1&filter[user_id]=me", JSON, r#"{"title":"ok"}"#),
            StatusCode::BAD_REQUEST,
            "MalformedParameter",
            r#"{"title":"invalid query parameter `filter[user_id]`: expected an integer, got `me`"}"#,
            r#"{"errors":{"filter.user_id":["query:invalid:expected an integer, got `me`"]},"message":"invalid query parameter `filter[user_id]`: expected an integer, got `me`"}"#,
        ),
        (
            {
                let mut request = put("/todos/1.json?limit=1", JSON, r#"{"title":"ok"}"#);
                request.headers_mut().insert("x-trace", HeaderValue::from_bytes(b"\xff").unwrap());
                request
            },
            StatusCode::BAD_REQUEST,
            "MalformedParameter",
            r#"{"title":"header `X-Trace` is not valid text"}"#,
            r#"{"errors":{"X-Trace":["header:invalid:is not valid text"]},"message":"header `X-Trace` is not valid text"}"#,
        ),
        (
            put("/todos/1.json?limit=11", JSON, r#"{"title":"ok"}"#),
            StatusCode::BAD_REQUEST,
            "InvalidParameters",
            r#"{"title":"invalid request parameters","errors":[{"path":"limit","message":"must be at most 10"}]}"#,
            r#"{"errors":{"limit":["query:maximum:must be at most 10"]},"message":"invalid request parameters"}"#,
        ),
        (
            put("/todos/1.json?limit=1", None, ""),
            StatusCode::BAD_REQUEST,
            "MissingBody",
            r#"{"title":"request body is required"}"#,
            r#"{"errors":{},"message":"request body is required"}"#,
        ),
        (
            put("/todos/1.json?limit=1", JSON, "{"),
            StatusCode::BAD_REQUEST,
            "MalformedBody",
            r#"{"title":"request body is not valid JSON: EOF while parsing an object"}"#,
            r#"{"errors":{},"message":"request body is not valid JSON: EOF while parsing an object"}"#,
        ),
        (
            put("/todos/1.json?limit=1", Some("text/plain"), r#"{"title":"ok"}"#),
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "UnsupportedMediaType",
            r#"{"title":"expected a JSON request body, got `text/plain`"}"#,
            r#"{"errors":{},"message":"expected a JSON request body, got `text/plain`"}"#,
        ),
        (
            put("/todos/1.json?limit=1", JSON, &format!(r#"{{"title":"{}"}}"#, "x".repeat(100))),
            StatusCode::PAYLOAD_TOO_LARGE,
            "BodyTooLarge",
            r#"{"title":"Failed to buffer the request body: length limit exceeded"}"#,
            r#"{"errors":{},"message":"Failed to buffer the request body: length limit exceeded"}"#,
        ),
        (
            put("/todos/1.json?limit=1", JSON, r#"{"tags":[]}"#),
            StatusCode::UNPROCESSABLE_ENTITY,
            "BodyMismatch",
            r#"{"title":"request body does not match the schema","errors":[{"path":"body","message":"missing field `title`"}]}"#,
            r#"{"errors":{"title":["body:required:missing field `title`"]},"message":"request body does not match the schema"}"#,
        ),
        (
            put("/todos/1.json?limit=1", JSON, r#"{"title":"ok","colour":1}"#),
            StatusCode::UNPROCESSABLE_ENTITY,
            "BodyMismatch",
            r#"{"title":"request body does not match the schema","errors":[{"path":"body.colour","message":"unknown property; expected one of `title`, `tags`"}]}"#,
            r#"{"errors":{"colour":["body:unknown_property:unknown property; expected one of `title`, `tags`"]},"message":"request body does not match the schema"}"#,
        ),
        (
            put("/todos/1.json?limit=1", JSON, r#"{"title":"a","tags":["ok","long"]}"#),
            StatusCode::UNPROCESSABLE_ENTITY,
            "InvalidBody",
            r#"{"title":"request body failed validation","errors":[{"path":"body.title","message":"must be at least 2 characters long"},{"path":"body.tags[1]","message":"must be at most 3 characters long"}]}"#,
            r#"{"errors":{"tags.1":["body:max_length:must be at most 3 characters long"],"title":["body:min_length:must be at least 2 characters long"]},"message":"request body failed validation"}"#,
        ),
        (
            secret(None),
            StatusCode::UNAUTHORIZED,
            "Unauthenticated",
            r#"{"title":"authentication required"}"#,
            r#"{"errors":{},"message":"authentication required"}"#,
        ),
        (
            secret(Some("bad")),
            StatusCode::UNAUTHORIZED,
            "Unauthenticated",
            r#"{"title":"authentication required"}"#,
            r#"{"errors":{},"message":"authentication required"}"#,
        ),
        (
            secret(Some("no")),
            StatusCode::FORBIDDEN,
            "Forbidden",
            r#"{"title":"not allowed"}"#,
            r#"{"errors":{},"message":"not allowed"}"#,
        ),
    ]
}

#[tokio::test]
async fn the_default_body_is_crabspecs_own() {
    for (request, status, kind, default, _) in cases() {
        let sent = send(router(Arc::new(App)), request).await;
        assert_eq!((sent.status, sent.body.as_str()), (status, default), "{kind}");
        assert_eq!(sent.kind, None);
        assert_eq!(sent.challenge.is_some(), status == StatusCode::UNAUTHORIZED, "{kind}");
    }
}

#[tokio::test]
async fn a_renderer_answers_every_rejection() {
    for (request, status, kind, _, custom) in cases() {
        let sent = send(router_with_problems(Arc::new(App), FieldErrors), request).await;
        assert_eq!((sent.status, sent.kind.as_deref(), sent.body.as_str()), (status, Some(kind), custom), "{kind}");
        // A 401 keeps its challenge, though the renderer doesn't set it.
        if status == StatusCode::UNAUTHORIZED {
            assert_eq!(sent.challenge.as_deref(), Some("Bearer"));
        }
    }
}

#[tokio::test]
async fn the_laravel_renderer_answers_like_laravel() {
    let laravel = || router_with_problems(Arc::new(App), rt::LaravelRenderer);
    let sent = send(laravel(), put("/todos/1.json", JSON, r#"{"title":"ok"}"#)).await;
    assert_eq!(
        (sent.status, sent.body.as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, r#"{"errors":{"limit":["The limit field is required."]},"message":"The limit field is required."}"#)
    );
    let sent = send(laravel(), put("/todos/1.json?limit=1", JSON, r#"{"title":"a","tags":["ok","long"]}"#)).await;
    assert_eq!(
        (sent.status, sent.body.as_str()),
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            r#"{"errors":{"tags.1":["The tags.1 field must be at most 3 characters long."],"title":["The title field must be at least 2 characters long."]},"message":"The title field must be at least 2 characters long. (and 1 more error)"}"#
        )
    );
    let sent = send(laravel(), put("/todos/1.json?limit=1&filter[user_id]=me", JSON, r#"{"title":"ok"}"#)).await;
    assert_eq!(sent.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(sent.body.contains(r#""filter.user_id":["The filter.user id field is invalid: expected an integer, got `me`."]"#), "{}", sent.body);
    let sent = send(laravel(), put("/todos/1.json?limit=1", JSON, r#"{"title":"ok","colour":1}"#)).await;
    assert!(sent.body.contains(r#""colour":["The colour field is prohibited."]"#), "{}", sent.body);
    let sent = send(laravel(), secret(None)).await;
    assert_eq!((sent.status, sent.body.as_str(), sent.challenge.as_deref()), (StatusCode::UNAUTHORIZED, r#"{"message":"Unauthenticated."}"#, Some("Bearer")));
    let sent = send(laravel(), secret(Some("no"))).await;
    assert_eq!((sent.status, sent.body.as_str()), (StatusCode::FORBIDDEN, r#"{"message":"This action is unauthorized."}"#));
    let sent = send(laravel(), put("/todos/1.json?limit=1", JSON, "{")).await;
    assert_eq!(sent.status, StatusCode::BAD_REQUEST);
    assert!(sent.body.starts_with(r#"{"message":"request body is not valid JSON"#), "{}", sent.body);
}

#[tokio::test]
async fn closures_are_renderers_and_valid_requests_never_reach_them() {
    let app = || router_with_problems(Arc::new(App), |problem: Problem| (StatusCode::IM_A_TEAPOT, problem.title).into_response());
    let sent = send(app(), put("/todos/1.json?limit=11", JSON, r#"{"title":"ok"}"#)).await;
    assert_eq!((sent.status, sent.body.as_str()), (StatusCode::IM_A_TEAPOT, "invalid request parameters"));
    let sent = send(app(), put("/todos/1.json?limit=1&filter[user_id]=3", JSON, r#"{"title":"ok"}"#)).await;
    assert_eq!(sent.status, StatusCode::NO_CONTENT);
    let sent = send(app(), secret(Some("ok"))).await;
    assert_eq!(sent.status, StatusCode::NO_CONTENT);
    assert_eq!(ProblemKind::BodyTooLarge, ProblemKind::BodyTooLarge);
}

#[tokio::test]
async fn challenges_are_only_added_to_a_401() {
    let app = router_with_problems(Arc::new(App), |problem: Problem| (StatusCode::BAD_REQUEST, problem.title).into_response());
    let sent = send(app, secret(None)).await;
    assert_eq!((sent.status, sent.challenge), (StatusCode::BAD_REQUEST, None));
}

#[tokio::test]
async fn a_renderer_may_set_its_own_challenge() {
    let app = router_with_problems(Arc::new(App), |problem: Problem| {
        let mut response = problem.status.into_response();
        response.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer realm=\"mine\""));
        response
    });
    let sent = send(app, secret(None)).await;
    assert_eq!(sent.challenge.as_deref(), Some("Bearer realm=\"mine\""));
}
"###,
    );
}

/// Each example's checked-in generated code must match what the generator produces today,
/// with the spec and options recorded in its `crabspec.json`.
#[test]
fn examples_are_up_to_date() {
    for name in ["typespec-petstore", "secured", "laravel", "paymenter"] {
        let api = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name)
            .join("src/api");
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_crabspec"))
            .arg("check")
            .arg(&api)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "examples/{name}/src/api is stale: run\n  cargo run -p crabspec -- generate -o examples/{name}/src/api\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

/// Specs that can't live in this repo (unlicensed or copyleft real-world APIs) can be checked
/// locally: `CRABSPEC_EXTRA_SPECS=/path/to/dir cargo test --test fixtures -- --ignored`.
#[test]
#[ignore = "set CRABSPEC_EXTRA_SPECS to a directory of OpenAPI files"]
fn extra_specs_compile() {
    let dir = std::env::var("CRABSPEC_EXTRA_SPECS").expect("CRABSPEC_EXTRA_SPECS is not set");
    let mut specs: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|p| {
            matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("yaml" | "yml" | "json")
            )
        })
        .collect();
    specs.sort();
    for spec in specs {
        let name = format!(
            "extra-{}",
            spec.file_stem()
                .unwrap()
                .to_string_lossy()
                .replace('.', "-")
        );
        eprintln!("checking {}", spec.display());
        generate_and_check_file(&name, &spec, "");
    }
}

/// Constraints on a request body's root, nullable array items and `uint64`, on the wire.
#[test]
fn root_bodies_behave() {
    run_in_generated_crate(
        "root-bodies",
        "wire",
        r###"
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use root_bodies::models::*;
use root_bodies::rt::{self, Ctx};
use root_bodies::server::*;
use tower::ServiceExt;

struct App;

impl DefaultApi for App {
    type Error = rt::Error;
    async fn put_tags(&self, _: Ctx, _: PutTagsRequest) -> Result<PutTagsResponse, Self::Error> { Ok(PutTagsResponse::no_content()) }
    async fn put_alias_tags(&self, _: Ctx, _: PutAliasTagsRequest) -> Result<PutAliasTagsResponse, Self::Error> { Ok(PutAliasTagsResponse::no_content()) }
    async fn put_code(&self, _: Ctx, _: PutCodeRequest) -> Result<PutCodeResponse, Self::Error> { Ok(PutCodeResponse::no_content()) }
    async fn put_count(&self, _: Ctx, _: PutCountRequest) -> Result<PutCountResponse, Self::Error> { Ok(PutCountResponse::no_content()) }
    async fn put_scores(&self, _: Ctx, _: PutScoresRequest) -> Result<PutScoresResponse, Self::Error> { Ok(PutScoresResponse::no_content()) }
    async fn put_points(&self, _: Ctx, _: PutPointsRequest) -> Result<PutPointsResponse, Self::Error> { Ok(PutPointsResponse::no_content()) }
    async fn put_slots(&self, _: Ctx, request: PutSlotsRequest) -> Result<PutSlotsResponse, Self::Error> { Ok(PutSlotsResponse::ok(request.body)) }
    async fn put_big(&self, _: Ctx, request: PutBigRequest) -> Result<PutBigResponse, Self::Error> { Ok(PutBigResponse::ok(request.body)) }
}

/// `(status, body)` for a JSON `POST`.
async fn post(uri: &str, json: &str) -> (StatusCode, serde_json::Value) {
    let request = Request::post(uri)
        .header("content-type", "application/json")
        .body(Body::from(json.to_string()))
        .unwrap();
    let response = router(Arc::new(App)).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
}

/// The `(path, message)` pairs of a rejection.
async fn errors(uri: &str, json: &str) -> (StatusCode, Vec<(String, String)>) {
    let (status, body) = post(uri, json).await;
    let errors = body["errors"].as_array().cloned().unwrap_or_default();
    let pairs = errors
        .iter()
        .map(|e| (e["path"].as_str().unwrap().to_string(), e["message"].as_str().unwrap().to_string()))
        .collect();
    (status, pairs)
}

#[tokio::test]
async fn root_array_constraints_are_enforced() {
    assert_eq!(post("/tags", r#"["a", "b"]"#).await.0, StatusCode::NO_CONTENT);
    let (status, errs) = errors("/tags", "[]").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(errs[0].0, "body");
    let (_, errs) = errors("/tags", r#"["a", "b", "c", "d"]"#).await;
    assert_eq!(errs[0].0, "body");
    let (_, errs) = errors("/tags", r#"["a", "a"]"#).await;
    assert_eq!(errs, vec![("body".to_string(), "must not contain duplicates: items 0 and 1 are equal".to_string())]);
    let (status, errs) = errors("/tags", r#"["a", "toolong"]"#).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(errs[0].0, "body[1]");
}

#[tokio::test]
async fn constraints_of_a_referenced_root_alias_are_enforced() {
    assert_eq!(post("/alias-tags", r#"["a", "b"]"#).await.0, StatusCode::NO_CONTENT);
    let (status, errs) = errors("/alias-tags", r#"["a", "b", "c"]"#).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(errs[0].0, "body");
}

#[tokio::test]
async fn root_scalar_constraints_are_enforced() {
    assert_eq!(post("/code", r#""ABC""#).await.0, StatusCode::NO_CONTENT);
    assert_eq!(errors("/code", r#""abc""#).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(post("/count", "4").await.0, StatusCode::NO_CONTENT);
    for bad in ["0", "12", "3"] {
        let (status, errs) = errors("/count", bad).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
        assert_eq!(errs[0].0, "body");
    }
}

#[tokio::test]
async fn root_map_values_are_checked() {
    assert_eq!(post("/scores", r#"{"a": 1}"#).await.0, StatusCode::NO_CONTENT);
    let (status, errs) = errors("/scores", r#"{"a": 1, "b": -1}"#).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(errs[0].0, "body.b");
}

#[tokio::test]
async fn root_unique_objects_compare_as_sent() {
    assert_eq!(post("/points", r#"[{"x": 1}, {"x": 1, "y": 2}]"#).await.0, StatusCode::NO_CONTENT);
    let (status, errs) = errors("/points", r#"[{"x": 1}, {"x": 2}, {"x": 1}]"#).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(errs[0], ("body".to_string(), "must not contain duplicates: items 0 and 2 are equal".to_string()));
}

#[tokio::test]
async fn nullable_items_accept_null() {
    let sent = r#"{"names": ["ab", null], "ratios": [1.5, null], "points": [{"x": 1}, null], "labels": {"a": null, "b": "xyz"}}"#;
    let (status, body) = post("/slots", sent).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, serde_json::from_str::<serde_json::Value>(sent).unwrap());
    let slots: Slots = serde_json::from_str(sent).unwrap();
    assert_eq!(slots.names, Some(vec![Some("ab".to_string()), None]));
}

#[tokio::test]
async fn nullable_items_keep_their_constraints() {
    // Item constraints apply to the other items.
    let (status, errs) = errors("/slots", r#"{"names": ["a", null]}"#).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(errs[0].0, "body.names[0]");
    let (_, errs) = errors("/slots", r#"{"labels": {"a": "toolong"}}"#).await;
    assert_eq!(errs[0].0, "body.labels.a");
    // `null` is one value for `uniqueItems`.
    for dup in [r#"{"names": [null, "ab", null]}"#, r#"{"ratios": [null, null]}"#, r#"{"points": [null, null]}"#] {
        assert_eq!(errors("/slots", dup).await.0, StatusCode::UNPROCESSABLE_ENTITY, "{dup}");
    }
    assert_eq!(post("/slots", r#"{"names": [null, "ab"], "ratios": [null, 1.0]}"#).await.0, StatusCode::OK);
}

#[tokio::test]
async fn uint64_takes_the_whole_unsigned_range() {
    let sent = r#"{"id": 18446744073709551615, "ids": [18446744073709551615, 1]}"#;
    let (status, body) = post("/big", sent).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], serde_json::json!(18446744073709551615u64));
    assert_eq!(errors("/big", r#"{"id": -1}"#).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(errors("/big", r#"{"id": 18446744073709551616}"#).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, errs) = errors("/big", r#"{"limit": 18446744073709551001}"#).await;
    assert_eq!(errs[0].0, "body.limit");
    assert_eq!(errors("/big", r#"{"even": 18446744073709551615}"#).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(post("/big", r#"{"even": 18446744073709551614}"#).await.0, StatusCode::OK);
    assert_eq!(errors("/big", r#"{"ids": [18446744073709551615, 18446744073709551615]}"#).await.0, StatusCode::UNPROCESSABLE_ENTITY);
    let big: Big = serde_json::from_str("{}").unwrap();
    assert_eq!(big.limit_or_default(), 18446744073709550000u64);
}
"###,
    );
}
