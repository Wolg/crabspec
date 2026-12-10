//! Every fixture spec must generate a crate that compiles without warnings.
//!
//! Generated crates are written outside this workspace (so cargo does not treat them as
//! members) into a persistent directory, which keeps their dependency builds cached.

use std::path::{Path, PathBuf};
use std::process::Command;

fn work_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("crabspec-fixture-crates");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn generate_and_check(fixture: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    generate_and_check_file(
        fixture,
        &root.join("tests/fixtures").join(format!("{fixture}.yaml")),
    );
}

fn generate_and_check_file(fixture: &str, spec_path: &Path) {
    let spec = std::fs::read_to_string(spec_path).unwrap();
    let crate_name = fixture.replace('-', "_");
    let output = crabspec::generate(
        &spec,
        &crabspec::Options {
            crate_name,
            module_only: false,
            command: None,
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
    let handlers = crabspec::scaffold(
        &spec,
        &crabspec::ScaffoldOptions {
            api_path: "crate".into(),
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

#[test]
fn typespec_openapi_30_compiles() {
    generate_and_check("typespec-v30");
}

#[test]
fn typespec_openapi_31_compiles() {
    generate_and_check("typespec-v31");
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

/// Each example's checked-in generated code must match what the generator produces today.
#[test]
fn examples_are_up_to_date() {
    for (name, spec_file) in [
        ("typespec-petstore", "openapi.yaml"),
        ("secured", "openapi.yaml"),
        ("laravel", "openapi.yaml"),
        ("paymenter", "openapi.json"),
    ] {
        let example = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name);
        let spec = std::fs::read_to_string(example.join(spec_file)).unwrap();
        let output = crabspec::generate(
            &spec,
            &crabspec::Options {
                crate_name: "api".into(),
                module_only: true,
                // What the CLI records when run from the example's directory.
                command: Some(format!("crabspec generate {spec_file} -o src/api --module")),
            },
        )
        .unwrap();
        for (relative, contents) in &output.files {
            let on_disk = std::fs::read_to_string(example.join("src/api").join(relative)).unwrap();
            assert!(
                on_disk == *contents,
                "examples/{name}/src/api/{relative} is stale: in examples/{name}, run\n  cargo run --manifest-path ../../Cargo.toml -p crabspec -- generate {spec_file} -o src/api --module"
            );
        }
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
        generate_and_check_file(&name, &spec);
    }
}
