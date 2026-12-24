//! Specs split across files: `$ref`s to other local files are followed and bundled into one
//! document, with the same result as bundling the spec by hand.

use std::path::{Path, PathBuf};

fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(path)
}

fn options() -> crabspec::Options {
    crabspec::Options {
        crate_name: "multi".into(),
        module_only: false,
        command: None,
        format_types: Default::default(),
        client: true,
        client_only: false,
    }
}

fn generate(path: &Path) -> crabspec::Output {
    let spec = crabspec::Spec::load(path).unwrap();
    crabspec::generate_spec(&spec, &options()).unwrap()
}

/// The strong test: the multi-file spec and its hand-bundled equivalent generate the same
/// files, byte for byte, with no diagnostics.
#[test]
fn multi_file_spec_generates_what_its_bundle_does() {
    let multi = generate(&fixture("multi-file/openapi.yaml"));
    let bundled = generate(&fixture("multi-file/bundled.yaml"));
    assert!(multi.diagnostics.is_empty(), "{:?}", multi.warnings);
    assert_eq!(multi.files.len(), bundled.files.len());
    for ((path, a), (other, b)) in multi.files.iter().zip(&bundled.files) {
        assert_eq!(path, other);
        assert!(
            a == b,
            "{path} differs from the bundled spec's:\n{a}\n---\n{b}"
        );
    }
    let all: String = multi
        .files
        .iter()
        .filter(|(p, _)| p.starts_with("src/models"))
        .map(|(_, c)| c.as_str())
        .collect();
    // Same name in two files, and a name the root already uses, get a suffix; the recursive
    // `parent` (a `$ref: '#'` to its own file) and the pet <-> owner cycle stay typed.
    for name in [
        "pub struct Pet ",
        "pub struct Pet2 ",
        "pub struct Tag ",
        "pub struct Tag2 ",
        "pub struct Owner ",
        "pub struct MoneyAmount ",
        "pub struct PriceTag ",
    ] {
        assert!(all.contains(name), "missing `{name}` in:\n{all}");
    }
    assert!(!all.contains(": serde_json::Value"), "{all}");

    // `Animal: {$ref: schemas/animal.yaml}` is the file's schema itself: `Dog` inherits its
    // fields through `allOf`, and the discriminated base is a union of its subtypes.
    let dog = model(&multi, "dog.rs");
    assert!(dog.contains("pub id: i64"), "{dog}");
    assert!(dog.contains("pub bark: Option<bool>"), "{dog}");
    let animal = model(&multi, "animal.rs");
    assert!(animal.contains("pub enum Animal"), "{animal}");
    // zoo.yaml's bare mapping value `Cat` is its own `Cat`, renamed `Cat2`; its implicit
    // `Bird`, renamed `Bird2`, keeps "Bird" on the wire.
    let pen = model(&multi, "pen.rs");
    assert!(pen.contains("Cat2(Cat2)"), "{pen}");
    assert!(pen.contains("\"cat\""), "{pen}");
    assert!(pen.contains("\"Bird\""), "{pen}");
    assert!(!pen.contains("\"Bird2\""), "{pen}");
}

fn model(output: &crabspec::Output, file: &str) -> String {
    let path = format!("src/models/{file}");
    output
        .files
        .iter()
        .find(|(p, _)| *p == path)
        .unwrap_or_else(|| {
            let names: Vec<&String> = output.files.iter().map(|(p, _)| p).collect();
            panic!("no {path} in {names:?}")
        })
        .1
        .clone()
}

#[test]
fn files_read_are_listed_relative_to_the_spec() {
    let spec = crabspec::Spec::load(&fixture("multi-file/openapi.yaml")).unwrap();
    assert_eq!(
        spec.files(),
        [
            "schemas/animal.yaml",
            "paths/pets.yaml",
            "shared/common.yaml",
            "schemas/pet.yaml",
            "legacy/pet.yaml",
            "shared/zoo.yaml",
            "schemas/owner.yaml",
        ]
    );
    let single = crabspec::Spec::load(&fixture("petstore.yaml")).unwrap();
    assert!(single.files().is_empty());
}

#[test]
fn generating_twice_is_byte_identical() {
    let a = generate(&fixture("multi-file/openapi.yaml"));
    let b = generate(&fixture("multi-file/openapi.yaml"));
    assert_eq!(a.files, b.files);
}

/// Existing single-file specs are bundled into themselves: same output as before.
#[test]
fn single_file_specs_are_unchanged() {
    for name in ["petstore.yaml", "torture.yaml", "edge-cases.yaml"] {
        let path = fixture(name);
        let text = std::fs::read_to_string(&path).unwrap();
        let before = crabspec::generate(&text, &options()).unwrap();
        let after = generate(&path);
        assert_eq!(before.files, after.files, "{name}");
        assert_eq!(before.diagnostics, after.diagnostics, "{name}");
    }
}

#[test]
fn refs_that_cant_be_followed_are_diagnosed_in_their_file() {
    let output = generate(&fixture("multi-file-broken/openapi.yaml"));
    let found: Vec<(&str, Option<&str>, Option<&str>, &str)> = output
        .diagnostics
        .iter()
        .map(|d| {
            (
                d.code,
                d.file.as_deref(),
                d.pointer.as_deref(),
                d.message.as_str(),
            )
        })
        .collect();
    let expected: Vec<(&str, Option<&str>, &str, &str)> = vec![
        (
            "dangling-ref",
            None,
            "/paths/~1things/get/parameters/0/$ref",
            "points to nothing: `missing.yaml` does not exist; it is skipped",
        ),
        (
            "dangling-ref",
            None,
            "/paths/~1things/get/responses/404/content/application~1json/schema/$ref",
            "points to nothing: `thing.yaml` has nothing at `#/Nope`",
        ),
        (
            "external-ref",
            None,
            "/paths/~1things/get/responses/500/content/application~1json/schema/$ref",
            "points to a remote document, which crabspec doesn't fetch",
        ),
        (
            "unsupported-keyword",
            Some("thing.yaml"),
            "/Thing/propertyNames",
            "thing.yaml#/Thing: schema keyword `propertyNames`",
        ),
        (
            "dangling-ref",
            Some("thing.yaml"),
            "/Thing/properties/part/$ref",
            "thing.yaml#/Thing/properties/part: `$ref: parts/missing.yaml` points to nothing: `parts/missing.yaml` does not exist",
        ),
    ];
    assert_eq!(found.len(), expected.len(), "{found:#?}");
    for ((code, file, pointer, message), (e_code, e_file, e_pointer, e_message)) in
        found.iter().zip(&expected)
    {
        assert_eq!(code, e_code, "{found:#?}");
        assert_eq!(file, e_file, "{found:#?}");
        assert_eq!(*pointer, Some(*e_pointer), "{found:#?}");
        assert!(
            message.contains(e_message),
            "{message:?} lacks {e_message:?}"
        );
    }
    let report: serde_json::Value =
        serde_json::from_str(&crabspec::report_json(&output.diagnostics)).unwrap();
    assert!(report[0].get("file").is_none(), "only set when known");
    assert_eq!(report[4]["file"], "thing.yaml");
    // No absolute paths anywhere the user sees.
    let root = env!("CARGO_MANIFEST_DIR");
    for (path, contents) in &output.files {
        assert!(!contents.contains(root), "{path} leaks an absolute path");
    }
    for warning in &output.warnings {
        assert!(!warning.contains(root), "{warning}");
    }
}

/// Every place a `$ref` can sit, in a scratch directory: whole files, `..`, escaped and
/// percent-encoded pointers, a ref back into the root, `components/pathItems`, and
/// discriminator mappings.
#[test]
fn refs_resolve_against_their_own_file() {
    let dir = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "api/openapi.yaml",
        "openapi: 3.1.0
info: {title: t, version: '1'}
paths:
  /a: {$ref: '#/components/pathItems/A'}
components:
  schemas:
    Local: {type: string, minLength: 2}
  pathItems:
    A: {$ref: '../defs/items.json#/A'}
",
    );
    write(
        "defs/items.json",
        r#"{"A": {"post": {"operationId": "post", "requestBody": {"content": {"application/json":
            {"schema": {"$ref": "shapes/shape.yaml#/Shape"}}}},
            "responses": {"204": {"description": "ok"}}}}}"#,
    );
    write(
        "defs/shapes/shape.yaml",
        "Shape:
  oneOf: [{$ref: '#/Circle'}, {$ref: '#/Odd~1Name'}]
  discriminator:
    propertyName: kind
    mapping:
      circle: '#/Circle'
      odd: 'shape.yaml#/Odd~1Name'
Circle:
  type: object
  required: [kind]
  properties:
    kind: {type: string}
    label: {$ref: '../../api/openapi.yaml#/components/schemas/Local'}
Odd/Name:
  type: object
  required: [kind]
  properties:
    kind: {type: string}
",
    );
    let spec = crabspec::Spec::load(&dir.path().join("api/openapi.yaml")).unwrap();
    assert_eq!(
        spec.files(),
        ["../defs/items.json", "../defs/shapes/shape.yaml"]
    );
    let output = crabspec::generate_spec(&spec, &options()).unwrap();
    assert!(output.diagnostics.is_empty(), "{:?}", output.warnings);
    let models: String = output
        .files
        .iter()
        .filter(|(p, _)| p.starts_with("src/models"))
        .map(|(_, c)| c.as_str())
        .collect();
    for needle in [
        "pub enum Shape",
        "pub struct Circle",
        "pub struct OddName",
        "\"circle\"",
        "\"odd\"",
    ] {
        assert!(models.contains(needle), "missing {needle:?} in:\n{models}");
    }
    assert!(!models.contains("pub struct Local2"), "{models}");
    // Typed fields, not `serde_json::Value` (which the union's deserializer itself uses).
    assert!(models.contains("pub label: Option<Local>"), "{models}");
    assert!(!models.contains(": serde_json::Value"), "{models}");
}

/// An alias used as an `allOf` base passes on the fields of what it points to, in a single
/// file too (and in a multi-file spec when a second alias of a node remains).
#[test]
fn alias_chains_pass_on_fields_through_all_of() {
    let spec = crabspec::Spec::parse(
        "openapi: 3.1.0
info: {title: t, version: '1'}
paths: {}
components:
  schemas:
    Real:
      type: object
      required: [id]
      properties: {id: {type: integer, format: int64}}
    Base: {$ref: '#/components/schemas/Real'}
    Again: {$ref: '#/components/schemas/Base'}
    Child:
      allOf:
        - $ref: '#/components/schemas/Again'
        - type: object
          properties: {name: {type: string}}
",
    )
    .unwrap();
    let output = crabspec::generate_spec(&spec, &options()).unwrap();
    let child = model(&output, "child.rs");
    assert!(child.contains("pub id: i64"), "{child}");
    assert!(child.contains("pub name: Option<String>"), "{child}");
}

/// Writes `files` (path, contents) into a fresh directory.
fn scratch(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

fn models(output: &crabspec::Output) -> String {
    output
        .files
        .iter()
        .filter(|(p, _)| p.starts_with("src/models"))
        .map(|(_, c)| c.as_str())
        .collect()
}

/// The root's `Cat` is mapped as "domestic", so "Cat" is free: the imported `Cat`, renamed
/// `Cat2`, keeps it as its implicit value.
#[test]
fn renamed_variants_keep_a_wire_value_no_one_else_uses() {
    let dir = scratch(&[
        (
            "openapi.yaml",
            "openapi: 3.1.0
info: {title: t, version: '1'}
paths: {}
components:
  schemas:
    Cat:
      type: object
      required: [kind]
      properties: {kind: {type: string}, indoor: {type: boolean}}
    Pets:
      oneOf: [{$ref: '#/components/schemas/Cat'}, {$ref: 'wild.yaml#/Cat'}]
      discriminator:
        propertyName: kind
        mapping: {domestic: '#/components/schemas/Cat'}
",
        ),
        (
            "wild.yaml",
            "Cat:
  type: object
  required: [kind]
  properties: {kind: {type: string}, prey: {type: string}}
",
        ),
    ]);
    let spec = crabspec::Spec::load(&dir.path().join("openapi.yaml")).unwrap();
    let output = crabspec::generate_spec(&spec, &options()).unwrap();
    let pets = model(&output, "pets.rs");
    assert!(pets.contains("\"domestic\""), "{pets}");
    assert!(pets.contains("\"Cat\""), "{pets}");
    assert!(!models(&output).contains("\"Cat2\""), "{pets}");
}

/// `Animal: {$ref: a.yaml}`, where a.yaml is only `$ref: b.yaml`: b.yaml's discriminated
/// base takes `Animal`'s place, and other `$ref`s to a.yaml lead to `Animal` too.
#[test]
fn root_aliases_follow_chains_of_files() {
    let dir = scratch(&[
        (
            "openapi.yaml",
            "openapi: 3.1.0
info: {title: t, version: '1'}
paths:
  /a:
    get:
      operationId: getA
      responses:
        '200':
          description: ok
          content: {application/json: {schema: {$ref: 'a.yaml'}}}
components:
  schemas:
    Animal: {$ref: 'a.yaml'}
    Dog:
      allOf:
        - $ref: '#/components/schemas/Animal'
        - {type: object, properties: {bark: {type: boolean}}}
",
        ),
        ("a.yaml", "$ref: 'b.yaml'\n"),
        (
            "b.yaml",
            "type: object
required: [kind, id]
properties: {kind: {type: string}, id: {type: integer, format: int64}}
discriminator: {propertyName: kind}
",
        ),
    ]);
    let spec = crabspec::Spec::load(&dir.path().join("openapi.yaml")).unwrap();
    let output = crabspec::generate_spec(&spec, &options()).unwrap();
    assert!(output.diagnostics.is_empty(), "{:?}", output.warnings);
    assert!(model(&output, "animal.rs").contains("pub enum Animal"));
    assert!(model(&output, "dog.rs").contains("pub id: i64"));
    let all = models(&output);
    assert!(
        !all.contains("pub struct A ") && !all.contains("pub type A "),
        "{all}"
    );
    assert!(
        !all.contains("pub struct B ") && !all.contains("pub type B "),
        "{all}"
    );
}

/// An absolute `$ref` never puts its directories into diagnostics, `--report`, `AGENTS.md`
/// or the list of files read.
#[test]
fn absolute_paths_are_never_shown() {
    let outside = tempfile::tempdir().unwrap();
    let secret = outside.path().join("private");
    std::fs::create_dir_all(&secret).unwrap();
    std::fs::write(
        secret.join("thing.yaml"),
        "type: object\npatternProperties: {\"^x\": {type: string}}\n",
    )
    .unwrap();
    let secret = secret.to_str().unwrap().to_string();
    let dir = scratch(&[(
        "openapi.yaml",
        &format!(
            "openapi: 3.1.0
info: {{title: t, version: '1'}}
paths:
  /a:
    get:
      operationId: getA
      responses:
        '200':
          description: ok
          content: {{application/json: {{schema: {{$ref: '{secret}/missing.yaml#/X'}}}}}}
        '201':
          description: ok
          content: {{application/json: {{schema: {{$ref: '{secret}/thing.yaml'}}}}}}
"
        ),
    )]);
    let spec = crabspec::Spec::load(&dir.path().join("openapi.yaml")).unwrap();
    assert_eq!(spec.files(), ["<absolute path>/thing.yaml"]);
    let output = crabspec::generate_spec(&spec, &options()).unwrap();
    let report = crabspec::report_json(&output.diagnostics);
    assert!(
        report.contains("`$ref: <absolute path>/missing.yaml#/X` points to nothing: `<absolute path>/missing.yaml` does not exist"),
        "{report}"
    );
    assert!(
        report.contains("\"file\": \"<absolute path>/thing.yaml\""),
        "{report}"
    );
    let root = outside.path().to_str().unwrap();
    assert!(!report.contains(root), "{report}");
    for (path, contents) in &output.files {
        assert!(!contents.contains(root), "{path} leaks an absolute path");
    }
}
