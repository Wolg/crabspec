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
