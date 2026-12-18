# Tutorial: a secured API, its errors and its client

[Getting started](getting-started.md) gets a server running. This tutorial goes one step further, through the code of [`examples/secured`](../examples/secured), which is tested on every commit:

1. an operation behind authentication;
2. a `PATCH` that tells a missing key, `null` and a value apart, and keeps the result;
3. errors in your API's own shape, declared in the spec;
4. a generated client that decodes those errors, tested without a network;
5. `--check` in CI, so the code can't drift from the spec.

## 1. The spec

The example's [`openapi.yaml`](../examples/secured/openapi.yaml) requires a bearer token everywhere unless an operation says otherwise, and adds a profile:

```yaml
security:
  - BearerAuth: []
paths:
  /profile:
    get:
      operationId: getProfile
      responses:
        "200": {description: ok, content: {application/json: {schema: {$ref: "#/components/schemas/Profile"}}}}
        "401": {$ref: "#/components/responses/Unauthorized"}
    patch:
      operationId: updateProfile
      description: A merge patch. A missing key keeps the stored value, `null` clears it, a value replaces it.
      requestBody:
        required: true
        content: {application/json: {schema: {$ref: "#/components/schemas/ProfilePatch"}}}
      responses:
        "200": {description: The profile after the patch, content: {application/json: {schema: {$ref: "#/components/schemas/Profile"}}}}
        "400": {$ref: "#/components/responses/BadRequest"}
        "401": {$ref: "#/components/responses/Unauthorized"}
        "422": {$ref: "#/components/responses/Unprocessable"}
components:
  schemas:
    ProfilePatch:
      type: object
      additionalProperties: false
      properties:
        nickname: {type: [string, "null"], minLength: 1, maxLength: 20}
        bio: {type: [string, "null"], maxLength: 140}
```

`400`, `401` and `422` all use one schema, `ApiError` (`{code, message, fields?}`). Declaring them is what lets the client decode them in step 4; the server sends them in step 3.

Generate the server and the client into a module:

```sh
crabspec generate openapi.yaml -o src/api --module --client
```

The command is recorded in the generated files, and the example's `Cargo.toml` adds `reqwest = { version = "0.13", default-features = false }` (plain HTTP; keep the default features for TLS).

## 2. Authentication

`Security` gets one method per scheme. The example checks tokens against a toy store; [`src/lib.rs`](../examples/secured/src/lib.rs):

```rust
impl Security for Service {
    type Principal = User;

    async fn bearer_auth(&self, _operation: Operation, token: &str, required_scopes: &[&str]) -> Result<User, AuthError> {
        check_token(token, required_scopes)
    }
    // ...
}
```

Authentication runs before the body is read. An operation that requires it receives the principal as `ctx.auth`; without a valid credential the handler never runs and the caller gets a `401` with `WWW-Authenticate: Bearer`. See [Security schemes](security.md).

## 3. A merge-patch `PATCH`

`nickname` is optional and nullable, so its type is `rt::Presence<String>`: `Absent` (the key wasn't sent), `Null` or `Value(..)`. The handler applies each field and stores the result:

```rust
fn apply(field: &mut Option<String>, patch: Presence<String>) {
    match patch {
        Presence::Absent => {}
        Presence::Null => *field = None,
        Presence::Value(value) => *field = Some(value),
    }
}

async fn update_profile(&self, ctx: Ctx<User>, request: UpdateProfileRequest) -> Result<UpdateProfileResponse, Error> {
    let ProfilePatch { nickname, bio } = request.body;
    let mut profiles = self.profiles.lock().unwrap();
    let profile = profiles.entry(ctx.auth.name.clone()).or_insert_with(|| empty_profile(&ctx.auth.name));
    apply(&mut profile.nickname, nickname);
    apply(&mut profile.bio, bio);
    Ok(UpdateProfileResponse::ok(profile.clone()))
}
```

By the time it runs, the body has been validated: an empty `nickname` (`minLength: 1`), a 141-character `bio` or an unknown key never reach it. See [How schemas become Rust types](types.md).

## 4. Errors in your own shape

crabspec answers rejected requests (bad JSON, failed validation, failed authentication) with its own JSON by default. To answer with `ApiError` instead, pass a `ProblemRenderer` to `router_with_problems`:

```rust
pub struct ApiProblems;

impl rt::ProblemRenderer for ApiProblems {
    fn render(&self, problem: Problem) -> Response {
        let code = match problem.kind {
            ProblemKind::Unauthenticated => "unauthenticated",
            ProblemKind::BodyMismatch | ProblemKind::InvalidBody => "invalid_body",
            // ...
            _ => "bad_request",
        };
        let fields: Vec<FieldError> = problem.errors.into_iter().map(|e| FieldError { path: e.path, message: e.message }).collect();
        let body = ApiError { code: code.into(), message: problem.title, fields: (!fields.is_empty()).then_some(fields) };
        (problem.status, axum::Json(body)).into_response()
    }
}

pub fn app() -> axum::Router {
    router_with_problems(Arc::new(Service::default()), ApiProblems)
}
```

The renderer builds the generated `ApiError` model, so the body can't drift from the schema the spec declares. A `401` keeps its `WWW-Authenticate` challenge: crabspec adds it unless the renderer set one. See [Validation and error responses](validation.md).

## 5. The client, tested in process

The generated client sends the server's request structs and returns its response enums. Because `401` and `422` are declared, they arrive as variants with a decoded `ApiError`, not as `ClientError::UnexpectedStatus`. [`tests/tutorial.rs`](../examples/secured/tests/tutorial.rs) calls the router through a `Transport` closure, without a socket:

```rust
fn in_process() -> Client<impl Transport + Clone> {
    let router = secured::app();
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
        "http://localhost",
    )
}

#[tokio::test]
async fn a_missing_credential_is_a_declared_401_with_a_challenge() {
    let response = in_process().default().update_profile(patch(Presence::Absent, Presence::Absent)).await.unwrap();
    let UpdateProfileResponse::Unauthorized { body, www_authenticate } = response else { panic!() };
    assert_eq!(body.code, "unauthenticated");
    assert!(www_authenticate.as_deref().is_some_and(|c| c.starts_with("Bearer")));
}
```

The same file checks an authenticated `422` (field paths `body.nickname`, `body.bio`), that `Absent` keeps and `Null` clears a stored value across calls, and, once, the real thing over localhost with reqwest:

```rust
let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
let url = format!("http://{}", listener.local_addr().unwrap());
tokio::spawn(async move { axum::serve(listener, secured::server()).await.unwrap() });
let client = Client::new(&url).with_bearer_auth("admin-token");
```

An operation that doesn't declare `401` (`feed` in the example) still returns it as `ClientError::UnexpectedStatus`. See [The generated client](client.md).

## 6. Keep the code in step with the spec

When the spec changes, regenerate (`crabspec generate -o src/api` reuses the spec and options recorded in `src/api/crabspec.json`); the compiler then points at every handler and call site that no longer fits. In CI, check instead:

```sh
crabspec check src/api
```

It writes nothing and fails when the generated code differs from what the spec produces today: a new field on `ProfilePatch` fails it until you regenerate. crabspec's own test suite does exactly this to a copy of the example (`check_catches_a_spec_change_in_the_tutorial_example` in `tests/cli.rs`).

## Next

- [Recipes](recipes.md): serve the spec and an API reference, tracing with the operation id, client retries, mock servers, fuzzing with Schemathesis.
- Run the example: `cargo run -p secured`, then open <http://127.0.0.1:3000/docs>.
