//! `crabspec handlers` and `scaffold --handlers`: the `memory` generator end to end, the
//! manifest's errors, and the generated directory's lifecycle (`--check`, stale files).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

fn fixture(name: &str) -> String {
    std::fs::read_to_string(Path::new(FIXTURES).join(name)).unwrap()
}

fn manifest(text: &str) -> crabspec::Manifest {
    crabspec::Manifest::parse(text).unwrap()
}

/// The memory generator's output for the Todo fixture.
fn memory_files() -> Vec<(String, String)> {
    let outputs = crabspec::handlers(
        &fixture("todos.yaml"),
        &manifest(&fixture("todos.handlers.yaml")),
    )
    .unwrap();
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].out, "src/memory");
    outputs.into_iter().next().unwrap().files
}

/// A crate with the generated API, the scaffold (delegating), and the generated handlers.
/// It must pass clippy with `-D warnings` and the behaviour tests below, which call secured,
/// optional-auth and unsecured operations.
#[test]
fn generated_handlers_compile_and_behave() {
    let spec = fixture("todos.yaml");
    let work = std::env::var_os("CRABSPEC_FIXTURE_DIR").map_or_else(
        || std::env::temp_dir().join("crabspec-fixture-crates"),
        std::path::PathBuf::from,
    );
    let out = work.join("todos-memory");
    let _ = std::fs::remove_dir_all(out.join("src"));
    let _ = std::fs::remove_dir_all(out.join("tests"));
    let api = crabspec::generate(
        &spec,
        &crabspec::Options {
            crate_name: "todos_memory".into(),
            module_only: false,
            command: None,
            format_types: Default::default(),
            client: false,
            client_only: false,
        },
    )
    .unwrap();
    let write = |relative: &Path, contents: &str| {
        let path = out.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    };
    for (relative, contents) in &api.files {
        write(Path::new(relative), contents);
    }
    let handlers_manifest = manifest(&fixture("todos.handlers.yaml"));
    let scaffold = crabspec::scaffold(
        &spec,
        &crabspec::ScaffoldOptions {
            api_path: "crate".into(),
            handlers: Some(handlers_manifest.clone()),
        },
        "crabspec scaffold todos.yaml -o src/handlers --api crate --handlers todos.handlers.yaml",
    )
    .unwrap();
    for file in &scaffold {
        write(&Path::new("src/handlers").join(&file.path), &file.contents);
    }
    let todos = scaffold.iter().find(|f| f.path == "todos.rs").unwrap();
    assert!(
        todos
            .contents
            .contains("crate::memory::todos::get_todo(self, ctx, request).await"),
        "{}",
        todos.contents
    );
    assert!(
        todos
            .contents
            .contains("rt::NotImplemented(\"TodosApi::export_todo\")"),
        "a custom operation keeps its stub"
    );
    for (relative, contents) in memory_files() {
        write(&Path::new("src/memory").join(relative), &contents);
    }
    let lib = out.join("src/lib.rs");
    let text = std::fs::read_to_string(&lib).unwrap() + "\npub mod handlers;\npub mod memory;\n";
    std::fs::write(&lib, text).unwrap();
    let cargo_toml = out.join("Cargo.toml");
    let text = std::fs::read_to_string(&cargo_toml).unwrap()
        + "\n[dev-dependencies]\ntokio = { version = \"1\", features = [\"macros\", \"rt\"] }\ntower = { version = \"0.5\", features = [\"util\"] }\n";
    std::fs::write(&cargo_toml, text).unwrap();
    write(Path::new("tests/behaviour.rs"), BEHAVIOUR);

    for args in [
        &["clippy", "--quiet", "--all-targets", "--", "-D", "warnings"][..],
        &["test", "--quiet", "--test", "behaviour"][..],
    ] {
        let result = Command::new(env!("CARGO"))
            .args(args)
            .current_dir(&out)
            .env("CARGO_TARGET_DIR", work.join("target"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "cargo {}:\n{}{}",
            args[0],
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

const BEHAVIOUR: &str = r##"
use axum::response::IntoResponse;
use todos_memory::handlers::{App, User};
use todos_memory::models::*;
use todos_memory::rt::{Ctx, Presence};
use todos_memory::server::*;
use tower::ServiceExt;

fn user() -> Ctx<User> {
    Ctx::from_auth(User { id: "ada".into() })
}

fn anonymous() -> Ctx<Option<User>> {
    Ctx::from_auth(None)
}

async fn get(app: &App, id: i64) -> GetTodoResponse {
    app.get_todo(anonymous(), GetTodoRequest { id }).await.unwrap()
}

async fn update(app: &App, id: i64, body: TodoUpdate) -> UpdateTodoResponse {
    app.update_todo(user(), UpdateTodoRequest { id, body }).await.unwrap()
}

fn patch() -> TodoUpdate {
    TodoUpdate { title: None, done: None, note: Presence::Absent, priority: Presence::Absent }
}

#[tokio::test]
async fn todos_round_trip() {
    let app = App::default();
    let created = app
        .create_todo(user(), CreateTodoRequest {
            body: TodoCreate {
                title: "write docs".into(),
                done: None,
                note: Presence::Value("short".into()),
                priority: Some(Priority::High),
            },
        })
        .await
        .unwrap();
    let CreateTodoResponse::Created(todo) = created;
    assert_eq!(todo.id, 1);
    assert!(!todo.done, "the spec's default applies");
    let second = app
        .create_todo(user(), CreateTodoRequest {
            body: TodoCreate { title: "ship".into(), done: Some(true), note: Presence::Absent, priority: None },
        })
        .await
        .unwrap();
    let CreateTodoResponse::Created(second) = second;
    assert_eq!(second.id, 2);
    assert_eq!(second.note, Presence::Value("none".into()), "a nullable property's default applies too");

    // Unsecured: `Ctx<()>`.
    let listed = app.list_todos(Ctx::from_auth(()), ListTodosRequest {}).await.unwrap();
    let ListTodosResponse::Ok(page) = listed;
    assert_eq!(page.items.iter().map(|t| t.id).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(page.next, None);

    // Optional auth: `Ctx<Option<User>>`.
    let GetTodoResponse::Ok(found) = get(&app, 1).await else { panic!() };
    assert_eq!(found, todo);
    let missing = get(&app, 99).await;
    let GetTodoResponse::NotFound(NotFound { message }) = missing else { panic!("{missing:?}") };
    assert_eq!(message, "Todo 99 not found");

    // Missing keys keep the stored value.
    let UpdateTodoResponse::Ok(updated) = update(&app, 1, TodoUpdate { done: Some(true), ..patch() }).await else { panic!() };
    assert!(updated.done);
    assert_eq!(updated.title, "write docs");
    assert_eq!(updated.note, Presence::Value("short".into()));
    assert_eq!(updated.priority, Some(Priority::High));
    // `null` clears.
    let UpdateTodoResponse::Ok(cleared) = update(&app, 1, TodoUpdate { note: Presence::Null, priority: Presence::Null, ..patch() }).await else { panic!() };
    assert_eq!(cleared.note, Presence::Absent);
    assert_eq!(cleared.priority, None);
    assert!(cleared.done);
    let GetTodoResponse::Ok(stored) = get(&app, 1).await else { panic!() };
    assert_eq!(stored, cleared);
    assert!(matches!(update(&app, 99, patch()).await, UpdateTodoResponse::NotFound(_)));

    let deleted = app.delete_todo(Ctx::from_auth(()), DeleteTodoRequest { id: 1 }).await.unwrap();
    assert!(matches!(deleted, DeleteTodoResponse::NoContent));
    assert!(matches!(get(&app, 1).await, GetTodoResponse::NotFound(_)));
    let again = app.delete_todo(Ctx::from_auth(()), DeleteTodoRequest { id: 1 }).await.unwrap();
    assert!(matches!(again, DeleteTodoResponse::NotFound));

    // An explicit `null` is kept, not replaced by the default.
    let CreateTodoResponse::Created(third) = app
        .create_todo(user(), CreateTodoRequest {
            body: TodoCreate { title: "rest".into(), done: None, note: Presence::Null, priority: None },
        })
        .await
        .unwrap();
    assert_eq!(third.note, Presence::Null);
}

#[tokio::test]
async fn string_keys_and_errors_without_a_declared_404() {
    let app = App::default();
    let label = Label { name: "work".into(), color: Some("red".into()) };
    let created = app.create_label(Ctx::from_auth(()), CreateLabelRequest { body: label.clone() }).await.unwrap();
    let CreateLabelResponse::Created(created) = created;
    assert_eq!(created, label);
    let duplicate = app.create_label(Ctx::from_auth(()), CreateLabelRequest { body: label.clone() }).await.unwrap_err();
    assert_eq!(duplicate.into_response().status(), 409);
    let missing = app.get_label(Ctx::from_auth(()), GetLabelRequest { name: "home".into() }).await.unwrap_err();
    assert_eq!(missing.into_response().status(), 404);
    let ListLabelsResponse::Ok(all) = app.list_labels(Ctx::from_auth(()), ListLabelsRequest {}).await.unwrap();
    assert_eq!(all, [label]);
}

#[tokio::test]
async fn through_the_router() {
    let router = todos_memory::handlers::router(App::default());
    let request = axum::http::Request::post("/labels")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(r#"{"name":"home"}"#))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), 201);
    let request = axum::http::Request::get("/labels/home").body(axum::body::Body::empty()).unwrap();
    assert_eq!(router.clone().oneshot(request).await.unwrap().status(), 200);
    let request = axum::http::Request::get("/todos/7").body(axum::body::Body::empty()).unwrap();
    assert_eq!(router.oneshot(request).await.unwrap().status(), 404);
}
"##;

#[test]
fn generation_is_deterministic() {
    assert_eq!(memory_files(), memory_files());
}

fn error_for(manifest_text: &str) -> String {
    let result = crabspec::Manifest::parse(manifest_text)
        .and_then(|m| crabspec::handlers(&fixture("todos.yaml"), &m));
    format!("{:#}", result.unwrap_err())
}

const GENERATORS: &str = "version: 1\napi: crate\ngenerators:\n  memory: { builtin: memory, out: src/memory, module: crate::memory }\n";

#[test]
fn manifest_mistakes_are_errors() {
    let e = error_for(&format!(
        "{GENERATORS}operations:\n  getTodos: {{ generator: memory, kind: show, model: Todo }}\n"
    ));
    assert!(e.contains("getTodos"), "{e}");
    let e = error_for(&format!(
        "{GENERATORS}operations:\n  getTodo: {{ generator: sql, kind: show, model: Todo }}\n"
    ));
    assert!(e.contains("unknown generator `sql`"), "{e}");
    let e = error_for("version: 2\n");
    assert!(e.contains("version"), "{e}");
    let e = error_for(
        "version: 1\ngenerators:\n  memory: { command: gen, out: src/m, module: crate::m }\n",
    );
    assert!(e.contains("external generators"), "{e}");
}

fn gen_error(generators: &str) -> String {
    format!(
        "{:#}",
        crabspec::Manifest::parse(&format!("version: 1\ngenerators:\n{generators}")).unwrap_err()
    )
}

#[test]
fn output_directories_stay_confined_and_apart() {
    for (out, expected) in [
        ("/tmp/memory", "relative path"),
        ("../memory", "relative path"),
        ("src/x/../memory", "relative path"),
        ("src/api", "generated API"),
        ("src/./api/models", "generated API"),
        ("src", "generated API"),
        ("src/handlers/memory", "handlers directory"),
        (".", "relative path"),
    ] {
        let e = gen_error(&format!(
            "  memory: {{ builtin: memory, out: '{out}', module: crate::memory }}\n"
        ));
        assert!(e.contains(expected), "{out}: {e}");
    }
    // A whole generated crate (`api: crate`) owns src/models and src/server, not src/memory.
    let e = format!("{:#}", crabspec::Manifest::parse(
        "version: 1\napi: crate\ngenerators:\n  m: { builtin: memory, out: src/server/m, module: crate::m }\n",
    ).unwrap_err());
    assert!(e.contains("generated API"), "{e}");
    let e = gen_error(
        "  memory: { builtin: memory, out: src/a, module: crate::a }\n  mem: { builtin: memory, out: src/./a/b, module: crate::b }\n",
    );
    assert!(e.contains("overlaps generator `memory`"), "{e}");
}

#[test]
fn generator_names_must_give_distinct_app_fields() {
    let e = gen_error(
        "  cache-one: { builtin: memory, out: src/a, module: crate::a }\n  cache_one: { builtin: memory, out: src/b, module: crate::b }\n",
    );
    assert!(e.contains("`cache_one`"), "{e}");
}

#[test]
fn scaffold_rejects_operations_the_generator_rejects() {
    let broken = fixture("todos.handlers.yaml")
        .replace("kind: show, model: Todo", "kind: show, model: TodoPage");
    let e = crabspec::scaffold(
        &fixture("todos.yaml"),
        &crabspec::ScaffoldOptions {
            api_path: "crate".into(),
            handlers: Some(manifest(&broken)),
        },
        "crabspec scaffold",
    )
    .unwrap_err();
    assert!(format!("{e:#}").contains("error[memory] getTodo"), "{e:#}");
}

#[cfg(unix)]
#[test]
fn symlinks_are_neither_written_through_nor_cleaned() {
    let dir = scratch("symlink");
    let elsewhere = dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let victim = elsewhere.join("old.rs");
    std::fs::write(&victim, "// @generated by crabspec. Generator `memory`.\n").unwrap();
    // `out` reached through a symlinked directory: refused.
    std::os::unix::fs::symlink(&elsewhere, dir.join("link")).unwrap();
    let linked = fixture("todos.handlers.yaml").replace("out: src/memory", "out: link/memory");
    std::fs::write(dir.join("linked.yaml"), linked).unwrap();
    let output = crabspec(&dir, &["handlers", "--manifest", "linked.yaml"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("symlink"));
    // A symlinked directory inside `out` isn't searched for stale files.
    std::fs::create_dir_all(dir.join("src/memory")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, dir.join("src/memory/nested")).unwrap();
    let output = crabspec(&dir, &["handlers", "--manifest", "todos.handlers.yaml"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(victim.exists());
}

#[test]
fn unsupported_shapes_name_the_operation_and_the_shape() {
    let e = error_for(&format!(
        "{GENERATORS}operations:\n  getTodo: {{ generator: memory, kind: show, model: TodoPage }}\n"
    ));
    assert!(e.contains("error[memory] getTodo"), "{e}");
    assert!(e.contains("field `items` is an array"), "{e}");
    let e = error_for(&format!(
        "{GENERATORS}operations:\n  exportTodo: {{ generator: memory, kind: show, model: Todo }}\n"
    ));
    assert!(e.contains("exportTodo: show must answer `Todo`"), "{e}");
}

fn crabspec(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_crabspec"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("crabspec-handlers-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for file in ["todos.yaml", "todos.handlers.yaml"] {
        std::fs::write(dir.join(file), fixture(file)).unwrap();
    }
    dir
}

#[test]
fn check_detects_stale_output_and_regeneration_cleans_up() {
    let dir = scratch("check");
    let run = |args: &[&str]| crabspec(&dir, args);
    let output = run(&["handlers", "--manifest", "todos.handlers.yaml", "--check"]);
    assert!(!output.status.success(), "nothing generated yet");
    assert!(
        run(&["handlers", "--manifest", "todos.handlers.yaml"])
            .status
            .success()
    );
    let todos = dir.join("src/memory/todos.rs");
    let first = std::fs::read(&todos).unwrap();
    assert!(
        run(&[
            "handlers",
            "todos.yaml",
            "--manifest",
            "todos.handlers.yaml"
        ])
        .status
        .success()
    );
    assert_eq!(
        std::fs::read(&todos).unwrap(),
        first,
        "regeneration is byte-identical"
    );
    let output = run(&["handlers", "--manifest", "todos.handlers.yaml", "--check"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // An edited file that keeps the marker is stale.
    std::fs::write(&todos, [first.as_slice(), b"\n// edited\n"].concat()).unwrap();
    let output = run(&["handlers", "--manifest", "todos.handlers.yaml", "--check"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("todos.rs"));

    // A generated file no longer produced is reported, then removed; the user's file stays.
    let old = dir.join("src/memory/old.rs");
    std::fs::write(&old, "// @generated by crabspec. Generator `memory`.\n").unwrap();
    let mine = dir.join("src/memory/mine.rs");
    std::fs::write(&mine, "// mine\n").unwrap();
    std::fs::write(&todos, &first).unwrap();
    let output = run(&["handlers", "--manifest", "todos.handlers.yaml", "--check"]);
    assert!(String::from_utf8_lossy(&output.stderr).contains("old.rs"));
    assert!(
        run(&["handlers", "--manifest", "todos.handlers.yaml"])
            .status
            .success()
    );
    assert!(!old.exists());
    assert!(mine.exists());

    // Nothing is written when a generator fails.
    let broken = fixture("todos.handlers.yaml")
        .replace("kind: show, model: Todo", "kind: show, model: TodoPage");
    std::fs::write(dir.join("broken.yaml"), broken).unwrap();
    std::fs::remove_file(&todos).unwrap();
    let output = run(&["handlers", "--manifest", "broken.yaml"]);
    assert!(!output.status.success());
    assert!(!todos.exists());
}

#[test]
fn scaffold_with_handlers_writes_delegates_and_reports_setup() {
    let dir = scratch("scaffold");
    let output = crabspec(
        &dir,
        &[
            "scaffold",
            "todos.yaml",
            "-o",
            "src/handlers",
            "--handlers",
            "todos.handlers.yaml",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("`mod memory;`"), "{stderr}");
    let mod_rs = std::fs::read_to_string(dir.join("src/handlers/mod.rs")).unwrap();
    assert!(
        mod_rs.contains("impl crate::memory::HasMemoryStore for App"),
        "{mod_rs}"
    );
    let labels = std::fs::read_to_string(dir.join("src/handlers/labels.rs")).unwrap();
    assert!(labels.contains("crate::memory::labels::get_label(self, ctx, request).await"));
    // Existing files are never touched.
    std::fs::write(dir.join("src/handlers/labels.rs"), "// mine\n").unwrap();
    let output = crabspec(
        &dir,
        &[
            "scaffold",
            "todos.yaml",
            "-o",
            "src/handlers",
            "--handlers",
            "todos.handlers.yaml",
        ],
    );
    assert!(output.status.success());
    assert_eq!(
        std::fs::read_to_string(dir.join("src/handlers/labels.rs")).unwrap(),
        "// mine\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("HasMemoryStore"));
}

/// `format: uint64` keys (`u64`) are integer keys like `int64` ones.
#[test]
fn uint64_keys_are_supported() {
    let spec = fixture("todos.yaml").replace("format: int64", "format: uint64");
    let outputs = crabspec::handlers(&spec, &manifest(&fixture("todos.handlers.yaml"))).unwrap();
    let code: String = outputs[0].files.iter().map(|(_, c)| c.as_str()).collect();
    assert!(code.contains("next_id().unsigned_abs()"), "{code}");
}
