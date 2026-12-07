# Limitations

crabspec is **v0.1 and experimental**. Expect breaking changes. A spec that breaks crabspec is the best bug report.

## Not supported yet

- **Clients**: only servers are generated.
- **Non-JSON request bodies**: multipart and form bodies arrive as raw `Bytes`.
- **Non-JSON responses**: server-sent events and files take a raw `axum::body::Body`.
- **Defaults on body fields**: a body property's `default` isn't applied. An optional property arrives as `Option`; a required one stays required. (Parameter defaults are applied.)

## Mapped loosely

- **Formats as strings**: dates, times and UUIDs are validated `String`s, not `chrono` or `uuid` types. Other formats (`email`, `uri`, ...) aren't checked.
- **Untagged unions** take the first variant that parses and validates (through three levels of nesting; deeper, the first that parses). `oneOf`'s "exactly one" isn't checked. crabspec warns about these.
- **Constants** that are non-integral numbers, and enums mixing value types, become `serde_json::Value`.
- **Polymorphism** follows TypeSpec's convention: a schema with a `discriminator` is the union of the schemas that extend it with `allOf`.
- **Shared discriminator values**: variants with the same tag value are tried in order.

## Validation not enforced yet

- Constraints directly on a request body's root schema.
- `multipleOf`, `uniqueItems` and `additionalProperties: false`, silently.
- `allOf` members that constrain the same property: the last definition wins, instead of the two being intersected.
- Patterns that need lookaround or backreferences (reported when generating).
- Untagged unions nested more than 32 deep, or large payloads deep inside nested untagged unions (rejected with `422`; see [Validation](validation.md#cost-limits)).
- `mutualTLS` security (operations that need only it always answer `401`).

Every warning crabspec prints when generating is also listed in the generated `AGENTS.md`, under "Not enforced". Not every gap produces a warning: the ones marked "silently" above don't.
