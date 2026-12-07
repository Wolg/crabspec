# Validation and error responses

Requests are checked against the spec before your handler runs. A request that fails a check below never reaches it.

## What is checked

- **Types**: parameters and bodies must parse into their schema's type. Integers must be integers, required fields present, and so on.
- **Strings**: `minLength` and `maxLength`, counted in characters (not bytes), as JSON Schema defines it.
- **Numbers**: `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, and the ranges implied by sized formats (`uint8` is 0 to 255).
- **Arrays**: `minItems` and `maxItems`.
- **Enums and constants**: only the spec's values.
- **Patterns**: `pattern` is read as an ECMAScript regular expression with the `u` flag, as most JSON Schema validators do, and translated so Rust matches exactly the same strings (`\d` is ASCII digits; `.` stops at every line terminator). Each pattern is compiled once. Patterns that can't be expressed in Rust's regex dialect (lookaround, backreferences) are reported when generating and are not enforced.
- **Formats**: `date-time`, `date` and `time` (RFC 3339, with real month lengths and leap years) and `uuid`.

These checks apply to parameters and to model properties: on a field, next to a `$ref` (they add to the referenced schema's), on array items and map values, at any depth.

## What isn't checked

- Constraints directly on a request body's root schema.
- `multipleOf`, `uniqueItems`, and `additionalProperties: false`. Structs without an additional-properties map ignore unknown keys; map-shaped schemas keep them.
- `email`, `uri` and other formats beyond the four above.
- Patterns that need lookaround or backreferences.

crabspec prints a warning when generating for some of these (unsupported patterns, unions it can't type precisely), and lists those warnings in the generated `AGENTS.md`. The warnings aren't an exhaustive report: keywords like `multipleOf` are ignored silently. See [Limitations](limitations.md).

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

Messages are plain: ``expected an integer, got `abc` ``. Paths point at the exact field, such as `body.owner.name`. At most 100 errors are reported per request; the last entry says when more were found.

A body whose schema is an object must be a JSON object: `["Rex", 3]` is rejected even though it lists the fields in order.

Requiring `Content-Type` on JSON bodies isn't pedantry: a cross-site `fetch` with a Blob body sends none and needs no CORS preflight, so an operation authenticated by a cookie would otherwise accept it.

## Cost limits

Untagged unions (`oneOf`/`anyOf` without a discriminator) buffer their part of the request to try each variant, and a nested union buffers its part again. To keep decoding close to linear in the body size, each outermost union value gets a work budget of about 8 JSON nodes per node it contains: a value that would need more (a large payload under many levels of nested unions, or many failing retries) is rejected with `422` as a whole. Unions nested more than 32 deep are always rejected. Variants whose required keys are missing are skipped without parsing. In practice, a 2 MB adversarial body costs well under a second of CPU.

## Validation that's yours

crabspec checks what the spec can express. Business rules ("the due date must be after the start date", "the email must be unique") belong in your handlers, and return a response variant the spec defines, such as a `409` or `422`.
