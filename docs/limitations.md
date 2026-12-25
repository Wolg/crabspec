# Limitations

crabspec is **v0.6**: breaking changes come only in minor releases, with upgrade notes. The [roadmap](../ROADMAP.md) lists what comes next. A spec that breaks crabspec is the best bug report.

## Not supported yet

- **Other request bodies**: `text/*` bodies are checked `String`s; binary and other media types arrive as raw `Bytes` (when the spec lists only them) or are answered with `415` beside a structured body (`media-type-ignored`). Form, multipart and XML bodies are typed, and read whole, up to axum's `DefaultBodyLimit`; a multipart body's files can be saved to temporary files as they arrive instead (`x-crabspec-upload: disk`), but not handed to the handler as a stream.
- **XML** follows the spec's `xml` objects (`name`, `attribute`, `wrapped`, `prefix`, `namespace`, and items' `name`). Reading matches local names and ignores namespaces, and is lenient: an unwrapped array also accepts a wrapping element, and a property may come from an attribute of its name.
- **Other responses**: `text/*` bodies are `String`s; server-sent events and files take a raw `axum::body::Body` (`rt::sse` builds an event stream); the events' data isn't typed from the spec (OpenAPI 3.2's `itemSchema` isn't read). The client reads events as they arrive, and other bodies whole.

## Mapped loosely

- **Formats as strings** by default: `date-time`, `uuid`, `email` and the other checked formats are validated `String`s. `--format-types` makes dates, UUIDs, IP addresses and base64 Rust types (`chrono` or `time`, `uuid`, `std::net`, `Vec<u8>`), written back in a normalized form (`Z` for UTC, lowercase UUIDs). `format: time` stays a `String`, as do formats that also have a length or a pattern. See [Types](types.md#string-formats). Formats like `uri-reference`, `iri` and `duration` aren't checked.
- **Untagged unions** try every variant: `oneOf` rejects a value two variants accept, `anyOf` takes the first that parses and validates. Through three levels of nested unions; deeper, the first variant that parses wins, without validation or exclusivity.
- **Constants** that are non-integral numbers, and enums mixing value types, become `serde_json::Value`.
- **Polymorphism** follows TypeSpec's convention: a schema with a `discriminator` is the union of the schemas that extend it with `allOf`.
- **Shared discriminator values**: variants with the same tag value are tried in order.
- **Body-field defaults** aren't filled in: an optional field stays `Option`, and `<field>_or_default()` returns the default when it was left out, so a partial `PUT` or a `PATCH` can tell "left out" from "sent". Union-typed defaults and defaults that break their own schema get no accessor (with a warning); a parameter default that breaks its schema is dropped (with a warning), leaving the parameter an `Option`. See [Types](types.md#defaults).
- **Unknown properties** of a closed object (`additionalProperties: false`) are reported one at a time, like other shape errors, not all at once. See [Validation](validation.md#unknown-properties).
- **Object query parameters** (`deepObject`, and `form` objects) are one level deep: `filter[user][id]` is rejected. Repeated keys are arrays, a convention OpenAPI leaves open; properties typed as unions or untyped JSON receive the text as a string. See [Implementing](implementing.md#object-query-parameters).
- **Route parameter names**: where operations name the same path position differently (`/things/{id}`, `/things/{digest}`), the route names it after its index (`/things/{p1}`), so `MatchedPath` shows that. `rt::OperationInfo::template` keeps the spec's path. See [Observability](observability.md).

## Validation not enforced yet

- `allOf` members that define the same property in ways that can't be combined (another type, an `enum` on array items, nested properties): the last definition wins (reported as `allof-overlap`). Constraints like lengths, bounds, patterns and formats are combined.
- Patterns that need lookaround or backreferences (reported when generating).
- Untagged unions nested more than 32 deep, or large payloads deep inside nested untagged unions (rejected with `422`; see [Validation](validation.md#cost-limits)).
- `mutualTLS` security (operations that need only it always answer `401`).

## Reported, not supported

- **Remote `$ref`s** (`https://...`) aren't fetched, and a `$ref` to a missing file or to a place missing from a document is treated as any JSON. `$ref`s to other local files are followed (see [Specs split across files](recipes.md#specs-split-across-files)); bundle a spec with remote `$ref`s first.
- **Callbacks** generate nothing. **Webhooks** generate nothing unless you pass `--webhooks`, which makes them operations to receive (see [Command line](cli.md#receiving-webhooks)); nothing sends them for you.
- **A one-member union of a `$ref` beside its own keywords**: `anyOf: [{$ref: X}]` (or `oneOf`, no `null` member) whose schema also defines `items` or `additionalProperties` keeps the `$ref`'s only; this is reported (`keyword-collision`). Everywhere else both apply: an inline one-member union and the schema around it, an object's `allOf` members' `additionalProperties`, a nullable union's member and the schema around it, and an `allOf` refining a string, number or array (`allOf: [{$ref: Name}, {maxLength: 10}]`), which is that type with every member's rules.
- **Schema keywords** that change validation but aren't implemented: `dependentSchemas` and others, `if`/`then`/`else`, `prefixItems`, `contains` and `patternProperties` beyond the checked forms, plus `not` and `propertyNames` beyond the forms in [Validation](validation.md) (the full list is in [Command line](cli.md#diagnostics)); `minProperties`, `maxProperties` and `dependentRequired` work on objects, not next to `oneOf`/`anyOf`.

Each of these is a warning since 0.3.1.

Every warning crabspec prints when generating is also listed in the generated `AGENTS.md`, under "Not enforced", and can be written as JSON with `--report`; `--strict` fails on those that weaken the contract (see [Command line](cli.md#diagnostics)). Not every gap produces a warning: `allof-overlap` stays silent when it can't tell whether a redefinition loosens the earlier one.
