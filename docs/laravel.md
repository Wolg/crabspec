# Porting a Laravel API to Rust

A Laravel API already has a contract: its routes, its FormRequest rules and its API resources. Turn that into an OpenAPI document, and crabspec gives you a Rust server that checks requests the way the Laravel app did, answers validation errors in Laravel's shape, and reads the same forms, PHP-style arrays and file uploads. You port the handlers; existing clients don't notice.

## 1. Get the spec

- **[Scramble](https://scramble.dedoc.co)** reads your routes, FormRequests and resources: `php artisan scramble:export --path=openapi.json`. [`examples/paymenter`](../examples/paymenter) is a real Laravel app ported from Scramble's output. [`examples/realworld`](../examples/realworld) is a whole Laravel API ported to Rust: CI runs the RealWorld test suite against both apps, and both pass it.
- **[L5-Swagger](https://github.com/DarkaOnLine/L5-Swagger)** builds it from annotations: `php artisan l5-swagger:generate`.
- Or write it by hand, or in [TypeSpec](getting-started.md).

Then see what crabspec can't enforce yet, before writing any Rust:

```sh
crabspec generate openapi.json -o src/api --report report.json
crabspec explain <code>     # for each code in the report
```

Fix what you can in the spec (or in the Laravel code that generates it); accept the rest with [`--baseline`](cli.md#accepting-known-diagnostics).

Scramble documents what it can infer. A controller that reads `$request->tag` without validating it gets no query parameter in the spec, and a `201` or `204` that a resource or a `response()->noContent()` doesn't make visible may be documented as `200`. Patch those in an [overlay](cli.md#patching-a-spec-you-cant-edit) rather than editing the exported spec, so re-exporting it doesn't lose the fixes: `crabspec generate openapi.json -o src/api --overlay fixes.yaml`.

## 2. Validation rules

Most FormRequest rules have an OpenAPI equivalent that crabspec checks before your handler runs:

| Laravel rule | In the spec | Checked by crabspec |
|---|---|---|
| `required` / `sometimes` | `required: [field]` / not listed | yes |
| `nullable` | `nullable: true` (3.0) or `type: [string, "null"]` (3.1) | yes |
| `string`, `integer`, `numeric`, `boolean`, `array` | `type` | yes |
| `min:`/`max:` on strings, numbers, arrays | `minLength`/`maxLength`, `minimum`/`maximum`, `minItems`/`maxItems` | yes |
| `size:`, `between:` | both bounds | yes |
| `in:a,b` | `enum: [a, b]` | yes |
| `email`, `uuid`, `date`, `ip`, `url` | `format: email`, `uuid`, `date`, `ipv4`/`ipv6`, `uri` | yes |
| `regex:` | `pattern` (ECMAScript syntax; no lookaround) | yes |
| `multiple_of:` | `multipleOf` | yes |
| `distinct` | `uniqueItems: true` | yes |
| `required_with:a` | `dependentRequired` | yes |
| `file`, `image`, `mimes:` | `type: string, format: binary` in a `multipart/form-data` body | the file, not its type |
| `exists:`, `unique:`, `confirmed`, `current_password` | — | no: check in the handler |

Rules that need the database or another field's value stay in your handler, as they did in the controller.

## 3. Errors in Laravel's shape

Laravel answers validation errors with `422 {"message": ..., "errors": {"field": [...]}}`. Clients written against it parse exactly that, so pass `rt::LaravelRenderer`:

```rust
let app = api::server::router_with_problems(Arc::new(App::default()), api::rt::LaravelRenderer);
```

```json
{
  "message": "The title field is required. (and 1 more error)",
  "errors": {
    "title": ["The title field is required."],
    "tags.1": ["The tags.1 field must be at most 3 characters long."]
  }
}
```

Fields are named with dots (`items.0.name`), as Laravel names them. Missing and invalid parameters are `422` too, as Laravel's validator makes them; `401` is `{"message": "Unauthenticated."}` and `403` `{"message": "This action is unauthorized."}`. Messages are English, in Laravel's style rather than its exact wording for every rule. For other wording (translations, your own texts), write a renderer: each error has a `code` (`required`, `max_length`, ...). See [Your own error format](validation.md#your-own-error-format).

## 4. Forms, PHP arrays and uploads

Laravel apps are often called with forms rather than JSON. List the media types the endpoint accepts, with the same schema:

```yaml
requestBody:
  content:
    application/json:
      schema: {$ref: '#/components/schemas/StoreOrder'}
    application/x-www-form-urlencoded:
      schema: {$ref: '#/components/schemas/StoreOrder'}
```

The body arrives in the same struct either way. PHP's bracket syntax works: `items[0][sku]=a&items[0][qty]=2&tags[]=x` becomes `items: [{sku: "a", qty: 2}]` and `tags: ["x"]`, with the text read as the schema's types. An empty value is `null` where the field is nullable, as Laravel's `ConvertEmptyStringsToNull` middleware makes it. A required array left out is empty (unchecked checkboxes send nothing). A boolean takes `true`/`false`/`1`/`0`.

Uploads (`$request->file('avatar')`) are `multipart/form-data` bodies with `format: binary` properties, and arrive as `rt::Upload` with the bytes, the client's file name and content type. For large files, mark the operation `x-crabspec-upload: disk` and they are saved to temporary files instead, as PHP does. See [Forms and file uploads](implementing.md#forms-and-file-uploads).

Form posts can come from any site (browsers send them without a CORS preflight): if the Rust service authenticates by session cookie, keep CSRF protection in front of it, as Laravel's `VerifyCsrfToken` did.

## 5. Serve it

- **Inside [Laravel for Rust](https://github.com/laravel/rust)**: keep Laravel's structure (middleware groups, ORM, queues) and mount the crabspec router in the `api` group. See [Frameworks](frameworks.md#laravel-for-rust) and [`examples/laravel`](../examples/laravel).
- **Plain Axum**: `axum::serve(listener, router)`, with your own tower layers. Laravel's routes live under `/api`: nest the router there (`Router::new().nest("/api", router)`) to keep the URLs.

## 6. Port one part at a time

You don't have to port everything at once. `crabspec generate --tag orders` generates only the operations tagged `orders` (and the schemas they use), so the Rust service can take over one area while the PHP app keeps the rest behind the same gateway or reverse proxy. Add tags as you go; `crabspec.json` records the selection, so `crabspec check` and `crabspec scaffold` follow it. See [Generating part of a spec](cli.md#generating-part-of-a-spec).

## 7. Check that nothing changed for clients

- **Compare the contracts.** When the spec is regenerated from the Laravel code, `crabspec diff old.json new.json` lists what changed and fails on changes that break existing clients or servers (a new required field, a narrower type, a removed response property). Run it in CI.
- **Compare the behavior.** Run [Schemathesis](recipes.md#fuzz-the-running-server-with-schemathesis) against the PHP app and against the Rust service: both should accept and reject the same requests. Replaying recorded production requests against both, and comparing statuses and bodies, catches what the spec doesn't say (Paymenter's spec, for example, said `200` where the app answered `201`; see [`examples/paymenter`](../examples/paymenter)).
- **Check your answers.** In tests and staging, wrap the renderer in `rt::ValidateResponses` so a handler whose response breaks the spec answers `500` with what is wrong, instead of silently sending clients something new. See [Validation](validation.md#checking-responses).
