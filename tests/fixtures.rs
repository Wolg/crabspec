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
        },
    )
    .unwrap();

    let out = work_dir().join(fixture);
    for (relative, contents) in &output.files {
        let path = out.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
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

/// Each example's checked-in generated code must match what the generator produces today.
#[test]
fn examples_are_up_to_date() {
    for name in ["typespec-petstore", "secured"] {
        let example = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("examples")
            .join(name);
        let spec = std::fs::read_to_string(example.join("openapi.yaml")).unwrap();
        let output = crabspec::generate(
            &spec,
            &crabspec::Options {
                crate_name: "api".into(),
                module_only: true,
            },
        )
        .unwrap();
        for (relative, contents) in &output.files {
            let on_disk = std::fs::read_to_string(example.join("src/api").join(relative)).unwrap();
            assert!(
                on_disk == *contents,
                "examples/{name}/src/api/{relative} is stale: run\n  cargo run -- generate examples/{name}/openapi.yaml -o examples/{name}/src/api --module"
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
