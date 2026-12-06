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
    let result = Command::new(env!("CARGO"))
        .args(["clippy", "--quiet", "--", "-D", "warnings"])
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
    for name in ["typespec-petstore", "secured", "laravel"] {
        let example = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name);
        let spec = std::fs::read_to_string(example.join("openapi.yaml")).unwrap();
        let output = crabspec::generate(
            &spec,
            &crabspec::Options {
                crate_name: "api".into(),
                module_only: true,
                // What the CLI records when run from the example's directory.
                command: Some("crabspec generate openapi.yaml -o src/api --module".into()),
            },
        )
        .unwrap();
        for (relative, contents) in &output.files {
            let on_disk = std::fs::read_to_string(example.join("src/api").join(relative)).unwrap();
            assert!(
                on_disk == *contents,
                "examples/{name}/src/api/{relative} is stale: in examples/{name}, run\n  cargo run --manifest-path ../../Cargo.toml -p crabspec -- generate openapi.yaml -o src/api --module"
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
