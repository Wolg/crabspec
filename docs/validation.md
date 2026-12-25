# Validation and error responses

Requests are checked against the spec before your handler runs. A request that fails a check below never reaches it.

## What is checked

- **Types**: parameters and bodies must parse into their schema's type. Integers must be integers, required fields present, and so on.
- **Strings**: `minLength` and `maxLength`, counted in characters (not bytes), as JSON Schema defines it.
- **Numbers**: `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, and the ranges implied by sized formats (`uint8` is 0 to 255).
- **Numbers**: `multipleOf`, exactly. Integer divisors on integers use integer arithmetic, with the divisor exactly as written (`9007199254740993` isn't rounded to an `f64`). Otherwise both numbers are read as decimals, the shortest decimal that is the parsed float (for a JSON number with up to 15 significant digits, the number as written; an `f32` field is read at `f32` precision), and compared in exact decimal arithmetic: `0.3` is a multiple of `0.1`, `100000000000000.05` isn't, however large the quotient. Constraints next to an integer `enum` (`enum: [2, 3], multipleOf: 2`) apply too. A `multipleOf` that isn't a positive number is dropped with a warning.
- **Arrays**: `minItems`, `maxItems` and `uniqueItems`. Items are equal as JSON values: numbers by value however they are written (`1`, `1.0` and `0.1e1` are equal, as are `10000000000000000000` and `1e19`; `0` equals `-0.0`), objects are compared regardless of key order, and keys a struct ignores still count (`{"a": 1, "x": 1}` and `{"a": 1, "x": 2}` differ even when the schema only declares `a`). The check hashes each item once, so it is linear in the array's size. The first repeated item is reported: ``must not contain duplicates: items 0 and 3 are equal``.
  - Strings, numbers, booleans, enums and untyped JSON are compared after parsing, as a validation error (`422`, "request body failed validation", with the other constraint errors).
  - Objects and unions lose keys when parsed into Rust types, so arrays of them (at any depth: nested arrays, map values, union members) are compared on the JSON as sent, while parsing. The field's JSON is buffered once for that. A repeat is reported like a shape error: `422`, "request body does not match the schema", first problem only.
- **Objects**: `additionalProperties: false` rejects keys the schema doesn't declare (see [Unknown properties](#unknown-properties)). On an object with properties, `minProperties` and `maxProperties` count the keys as sent (unknown ones too, though the struct doesn't keep them), and `dependentRequired` (`card: [cvv]`) requires keys whenever another one is present; these are reported like shape errors. On a map (only `additionalProperties`), `minProperties` and `maxProperties` are checked like other constraints; `dependentRequired` there is reported, not enforced. A map's `propertyNames` with string keywords only (`maxLength`, `pattern`, ...) checks each key, with the error at the key's path (`body.tags.Bad`).
- **`not`** on a plain `string` (no `format`), `integer` or `array` (not `number`: a float rounds the value sent), when the `not` schema uses only `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `multipleOf`, `minLength`, `maxLength`, `pattern`, `minItems` or `maxItems`: a value that passes all of the `not` schema's checks is rejected (`not: {minimum: 0, maximum: 0}` rejects `0`). Other `not` schemas, and `not` on a nullable schema (which `null` would fail), are reported, not enforced.
- **`contains`** (with `minContains`, default 1, and `maxContains`) on an array whose items are a plain string, integer or array, when its schema uses the keywords `not` may: the items that pass it are counted, and a count outside the range is rejected (`contains: {pattern: '^x'}` needs an item starting with `x`). Other `contains` schemas are reported, not enforced.
- **`if`/`then`/`else`** on a plain string, integer or array, each made of those keywords too: a value that passes `if` must pass `then`, others `else` (`if: {pattern: '^x'}, then: {minLength: 3}`).
- **`prefixItems`** on an array whose `items` is a plain string, integer or array with no rules of its own (beside `prefixItems`, `items` covers only the items after the prefix): each position's rules, made of those keywords, apply to the item there (`body.pair[1]`).
- **`patternProperties`** on a map whose `additionalProperties` is a plain string, integer or array with no rules of its own (it covers only the keys that match no pattern): the values whose key matches a pattern must pass its rules (`body.labels.x-a`).
- **Unions**: an untagged `oneOf` value must match exactly one variant (one that two variants accept is rejected); `anyOf` takes the first that matches. `allOf` members that redefine a property apply both definitions' constraints.
- **Forms and multipart bodies** are read into the same types as JSON and checked the same way (see [Forms and file uploads](implementing.md#forms-and-file-uploads)).
- **Enums and constants**: only the spec's values.
- **Patterns**: `pattern` is read as an ECMAScript regular expression with the `u` flag, as most JSON Schema validators do, and translated so Rust matches exactly the same strings (`\d` is ASCII digits; `.` stops at every line terminator). Each pattern is compiled once. Patterns that can't be expressed in Rust's regex dialect (lookaround, backreferences) are reported when generating and are not enforced.
- **Formats** (also when they are Rust types, see [String formats](types.md#string-formats)). Every check is linear in the length of the value and needs no extra dependency:
  - `date-time`, `date` and `time`: RFC 3339, with real month lengths and leap years. A date-time needs `T` (or `t`) and an offset (`Z` or `+01:00`); so does a `time`. A leap second is accepted only at the end of a UTC day (`23:59:60Z`).
  - `uuid`: `8-4-4-4-12` hexadecimal digits, either case.
  - `ipv4`: four decimal numbers from 0 to 255, without leading zeros (`01.2.3.4` is rejected: some parsers read it as octal).
  - `ipv6`: RFC 4291 text forms (`2001:db8::1`, `::ffff:192.0.2.1`), without a zone (`%eth0`).
  - `hostname`: RFC 1123: dot-separated labels of ASCII letters, digits and hyphens, 1 to 63 characters each, not starting or ending with a hyphen, 253 characters in all. A trailing dot is rejected, and A-labels (`xn--...`) aren't checked as punycode.
  - `email`: a pragmatic RFC 5321 check, ASCII only: a dot-atom local part (`first.last+tag`, no leading, trailing or double dots) or a quoted one (`"a b"`), at most 64 characters; `@`; a host name as above or an address literal (`[192.0.2.1]`, `[IPv6:2001:db8::1]`); 254 characters in all. Whether the domain exists or accepts mail isn't checked: send a confirmation email for that.
  - `uri`: an absolute RFC 3986 URI: a scheme, then an optional `//authority` (user info, a host name, IPv4 address or `[IPv6]` literal, a numeric port), a path, a query and a fragment, each made of the characters RFC 3986 allows there, with valid `%XX` escapes. ASCII only, so internationalized URIs (`iri`) fail; relative references (`/a/b`) fail too.
  - `byte`: base64 as RFC 4648 defines it: the standard alphabet (`+`, `/`), padded with `=` to a multiple of 4 characters, no line breaks or spaces, and the bits a padded end leaves over must be zero (`Zg==`, not `Zh==`), so every byte string has one encoding.

These checks apply to parameters, to model properties and to the root of a request body: on a field, next to a `$ref` (they add to the referenced schema's), on array items and map values, at any depth. A body whose schema is an array, a map, a scalar or a `$ref` to one (`TagList: {type: array, maxItems: 2}`) gets its own constraints checked with the rest, at `body` (`maxItems`, `uniqueItems`, `pattern`, ...) and `body[3]` or `body.key` for its items; errors are a `422` like any other body error.

## What isn't checked

- Unknown keys in objects that aren't closed with `additionalProperties: false`: they are ignored.
- Formats beyond those above (`uri-reference`, `iri`, `idn-email`, `idn-hostname`, `json-pointer`, `regex`, `duration`, ...): any string is accepted.
- Patterns that need lookaround or backreferences.

- Schema keywords crabspec doesn't implement: `dependentSchemas`, and `if`/`then`/`else`, `prefixItems`, `contains` and `patternProperties` beyond the checked forms, `not` and `propertyNames` beyond the forms above, and the others listed in [Command line](cli.md#diagnostics), and `minProperties`, `maxProperties` and `dependentRequired` next to `oneOf`/`anyOf` or on a schema that isn't an object.
- Schemas behind a remote `$ref` (`https://...`), or a `$ref` to a missing file or a place missing from a document: any JSON is accepted. `$ref`s to other local files are followed and validated like the rest.

crabspec prints a warning when generating for these (unsupported patterns and keywords, unfollowed `$ref`s, unions it can't type precisely), and lists those warnings in the generated `AGENTS.md`; `--report` writes them as JSON and `--strict` fails on them (see [Command line](cli.md#diagnostics)). Annotations (`description`, `example`, `x-*`, ...) and formats aren't reported, and neither is the first item above. See [Limitations](limitations.md).

## Error responses

crabspec's request-validation and authentication errors are JSON, with a `title` and, when there are field-level details, an `errors` array:

```json
{
  "title": "request body failed validation",
  "errors": [
    { "path": "body.title", "message": "must not be empty" },
    { "path": "body.tags[2]", "message": "must be at most 20 characters long" }
  ]
}
```

| Problem | Status |
|---|---|
| A path, query, header or cookie parameter is missing or invalid | `400` |
| A JSON body isn't valid JSON, or a required JSON body is missing | `400` |
| A JSON body has no `Content-Type`, or one that isn't JSON (`application/json` or any `+json` type) | `415` |
| The body is valid JSON but doesn't match the schema or its constraints | `422` |
| The body is too large | `413` |

Bodies are read after authentication, through Axum's body extractor, so its limit applies: 2 MB by default, changed with Axum's `DefaultBodyLimit` layer (`router.layer(DefaultBodyLimit::max(10 << 20))`). An oversized body is a `413` in the same JSON format. Axum's own path and query rejections (for example, invalid UTF-8 in a path parameter) are plain text.

Messages are plain: ``expected an integer, got `abc` ``. Paths point at the exact field, such as `body.owner.name`, or `filter.user_id` for a property of an [object query parameter](implementing.md#object-query-parameters). At most 100 errors are reported per request; the last entry says when more were found.

A body whose schema is an object must be a JSON object: `["Rex", 3]` is rejected even though it lists the fields in order.

### Unknown properties

A key that a closed object (`additionalProperties: false`) doesn't declare is a `422`, with the path of the key itself:

```json
{
  "title": "request body does not match the schema",
  "errors": [
    { "path": "body.parts[1].colour", "message": "unknown property; expected one of `label`, `size`" }
  ]
}
```

It is found while the body is parsed, like a missing field or a value of the wrong type, so it is reported the same way: the first one only, and parsing stops there. (Reporting every unknown key together with the constraint errors would need each struct to carry the keys it ignored, or a second pass over the body.) Defaults are never filled in while parsing; see [Types](types.md#defaults).

Requiring `Content-Type` on JSON bodies isn't pedantry: a cross-site `fetch` with a Blob body sends none and needs no CORS preflight, so an operation authenticated by a cookie would otherwise accept it.

### Your own error format

The body above is crabspec's default. To answer in your API's own format (the spec's error schema, or what your clients already parse), pass an `rt::ProblemRenderer` to `router_with_problems` instead of calling `router`:

```rust
use std::collections::BTreeMap;
use axum::response::{IntoResponse, Response};

/// `{"message": "...", "errors": {"title": ["..."], "filter.user_id": ["..."]}}`
struct FieldErrors;

impl rt::ProblemRenderer for FieldErrors {
    fn render(&self, problem: rt::Problem) -> Response {
        let mut errors: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for error in problem.errors {
            let field = error.segments.iter().map(ToString::to_string).collect::<Vec<_>>().join(".");
            errors.entry(field).or_default().push(error.message);
        }
        let body = serde_json::json!({ "message": problem.title, "errors": errors });
        (problem.status, axum::Json(body)).into_response()
    }
}

let app = api::server::router_with_problems(Arc::new(app), FieldErrors);
```

A closure works too: `router_with_problems(service, |problem: rt::Problem| ...)`.

For clients written against a Laravel API, `rt::LaravelRenderer` answers like Laravel's validator: `422 {"message": "The title field is required.", "errors": {"title": ["The title field is required."]}}`, with dotted field names (`items.0.name`), and Laravel's `401`/`403` bodies. See [Porting a Laravel API](laravel.md#3-errors-in-laravels-shape).

The renderer gets every request crabspec rejects, as data rather than a rendered body:

- `problem.status`, and `problem.kind`, an `rt::ProblemKind`: `MissingParameter`, `MalformedParameter` and `InvalidParameters` (400), `MissingBody` and `MalformedBody` (400), `UnsupportedMediaType` (415), `BodyTooLarge` (413), `UnreadableBody` (the status axum's body extractor gave), `BodyMismatch` and `InvalidBody` (422), `Unauthenticated` (401), `Forbidden` (403), `NotFound` (a path segment without the text around its parameter, as in `{sid}.json`), and `MalformedUri` (axum couldn't decode the path or query; plain text by default, as axum sends it).
- `problem.title`, the one-line summary of the default body.
- `problem.errors`, one `rt::ValidationError` per problem value. Besides the default body's `path` and `message`, each has a `location` (`rt::Location::Query`, `Body`, ...), `segments` (`["filter", "user_id"]`, or `["tags", 2]` for `body.tags[2]`: body paths don't start with `body`), and a `code` (`rt::ErrorCode::Required`, `MinLength`, `UnknownProperty`, ...; `code.as_str()` is `"min_length"`) for clients that translate messages. For a missing property, `segments` name the property itself, while `path` names the object that lacks it. Missing and malformed parameters have one entry each, though the default body only shows the title.
- `problem.challenges`, for a `401`: they are added to the rendered response when it is still a `401` and the renderer didn't set `WWW-Authenticate` itself.

The renderer runs only for rejected requests, so the default costs nothing and a custom one costs nothing on requests that pass. It is set for the whole router: every operation and tag answers the same way. It doesn't see what your handlers return (response variants and `type Error` are already yours), nor a `500` from a `Security` method that failed, nor axum's own `404` for an unknown route and `405` for an unknown method (those never reach a generated handler; use `Router::fallback` and `method_not_allowed_fallback`). A renderer that panics takes the request down like a panicking handler: add tower-http's `CatchPanicLayer` if it might.

## Checking responses

The handlers' responses are Rust values, so their shape always matches the spec, but their contents may not: a string longer than its `maxLength`, a number past its `maximum`, a value its `pattern` rejects. In tests and staging, have the router check them:

```rust
let app = api::server::router_with_problems(Arc::new(app), rt::ValidateResponses(rt::DefaultRenderer));
```

A JSON response body that breaks a constraint is then replaced by a `500`, `ProblemKind::InvalidResponse`, rendered by the wrapped renderer with the errors at `response.<field>`: the bug shows up in your tests instead of in a client. It costs a validation pass per response, so it is off unless you ask for it (`ValidateResponses` works with any renderer, `LaravelRenderer` included). What is checked is what `rt::Validate` checks: lengths, bounds, patterns, formats, `multipleOf` and `uniqueItems`, at the root and inside. Rules read while parsing aren't: `minProperties`, `maxProperties` and `dependentRequired` on structs, and `oneOf` exclusivity. Errors your handlers return (`type Error`) and raw bodies aren't checked either. The generated client doesn't check what it receives; call `rt::Validate::validate(&body)` on a decoded body for that.

## Cost limits

Untagged unions (`oneOf`/`anyOf` without a discriminator) buffer their part of the request to try each variant, and a nested union buffers its part again. To keep decoding close to linear in the body size, each outermost union value gets a work budget of about 8 JSON nodes per node it contains: a value that would need more (a large payload under many levels of nested unions, or many failing retries) is rejected with `422` as a whole. Unions nested more than 32 deep are always rejected. Variants whose required keys are missing are skipped without parsing. In practice, a 2 MB adversarial body costs well under a second of CPU.

## Validation that's yours

crabspec checks what the spec can express. Business rules ("the due date must be after the start date", "the email must be unique") belong in your handlers, and return a response variant the spec defines, such as a `409` or `422`.
