# Diagnostic codes

Every warning crabspec prints has a code. Fix the spec, then regenerate and confirm the warning is gone. `crabspec explain <code>` gives the cause and a spec fragment that doesn't trigger it. Impacts other than `other` fail `--strict`.

<!-- diagnostic-codes:start -->
| `code` | Impact | What happened | Fix |
|---|---|---|---|
| `allof-overlap` | ignored-constraint | An `allOf` member redefines a property and loosens it | Define the property once, or repeat every constraint in the later definition. |
| `array-nullable-items` | rejects-valid-input | Nullable array items in a parameter or response header | Make the items non-nullable, or move the array into a request or response body. |
| `callbacks-ignored` | skipped-operation | An operation's `callbacks` are not generated | Send callbacks from your handler with the generated client of the callback's API, or describe them as a separate spec. Remove `callbacks` to silence it. |
| `dangling-ref` | ignored-constraint, lost-type, skipped-operation, other | A `$ref` points to nothing | Fix the `$ref` (the JSON Pointer is case-sensitive; `/` in names is `~1`), or add the missing component. |
| `deep-object-misplaced` | other | `style: deepObject` outside the query | Remove `style: deepObject`, or move the parameter to the query. |
| `default-null-disallowed` | other | A `default: null` the schema doesn't allow | Make the schema nullable (`type: [string, 'null']`) or remove the default. |
| `default-unused` | other | A property's `default` is not used | Give a default that the property's own schema accepts. |
| `enum-integer-range` | ignored-constraint | An integer enum with values beyond 64 bits | Keep enum values within the signed 64-bit range, or use a string enum. |
| `enum-mixed-types` | lost-type | An enum mixing value types | Use values of one type, or a `oneOf` of two enums. |
| `enum-null-only` | lost-type | An enum allowing only `null` | Use `type: 'null'`, or give the enum real values. |
| `enum-value-unmatchable` | other | An enum value its own `pattern` rejects | Fix the value or the pattern. |
| `external-ref` | ignored-constraint, lost-type, skipped-operation, other | A remote `$ref`, which crabspec never fetches | Download the document next to the spec and `$ref` it by relative path (local files are followed), or bundle the spec first (`redocly bundle`). |
| `head-response-body` | other | A HEAD response declaring a body | Remove `content` from the HEAD operation's responses (keep the headers). |
| `keyword-collision` | ignored-constraint | Item rules defined twice in an array's `allOf` | Define the items once, with every rule. |
| `media-type-ignored` | rejects-valid-input, ignored-constraint | A request body media type that isn't accepted | Give the media types the same schema, or remove the ones you don't serve. For raw bytes, list that media type alone. |
| `module-dependency` | other | A dependency missing from your Cargo.toml (`--module`) | Add the line from the message to your crate's `[dependencies]` (for serde, add the `derive` feature). Nothing to change in the spec. |
| `multiple-of-invalid` | ignored-constraint | A `multipleOf` that isn't a positive number | Use a positive `multipleOf`, or remove it. |
| `oneof-ambiguous` | other | A `oneOf` whose variants can match the same value | Add a `discriminator` with a required property, or make each variant require a property the others don't have. |
| `openapi-32-unsupported` | skipped-operation, rejects-valid-input, other | An OpenAPI 3.2 feature crabspec doesn't read yet | Where the 3.1 form says the same thing, use it (a `post` instead of `query`, a mapping entry for each tag); otherwise accept the diagnostic with `--baseline`. |
| `overlay-target-unmatched` | other | An overlay action whose target matches nothing | Point `target` at a node the spec has (`$.paths['/articles'].get`), or remove the action. |
| `parameter-default-unused` | other | A parameter's `default` is not used | Give a default that the parameter's schema accepts. |
| `parameter-location-unsupported` | ignored-constraint | A parameter in a location crabspec doesn't support | Use one of those locations (`in: query`), or describe the data in the request body. |
| `path-fragment` | other | A path containing a `#` fragment | Remove the fragment from the path. |
| `path-parameter-duplicate` | skipped-operation | A path parameter appearing twice in the path | Give each path parameter a distinct name. |
| `path-parameter-missing` | other | A path template variable without a parameter | Add the parameter, at the path item or the operation. |
| `path-parameter-not-in-path` | other | An `in: path` parameter that isn't in the path | Add `{name}` to the path, or remove the parameter (or move it to the query). |
| `path-parameter-not-required` | other | A path parameter without `required: true` | Add `required: true`. |
| `path-segment-malformed` | skipped-operation | A malformed path segment | Write each variable as `{name}` with balanced braces. |
| `path-segment-multiple-parameters` | skipped-operation | Several parameters in one path segment | Split the parameters into separate segments, or use one parameter and parse it in the handler. |
| `pattern-unsupported` | ignored-constraint | A `pattern` Rust's regex engine can't check | Rewrite the pattern without look-around or backreferences, or check it in your handler. |
| `raw-request-body` | lost-type | A request body passed through as raw bytes | If raw bytes are what you want (uploads), mark the body `x-crabspec-raw: true`, or `x-crabspec-upload: disk` or `stream` to keep a large body out of memory: then there's no diagnostic. Or accept the existing ones with `--baseline`. For structured data, use `application/json`. |
| `required-not-string` | ignored-constraint | A `required` entry that isn't a property name | Quote the name: `required: ['n']`. |
| `response-content-type` | other | A response whose media type the handler chooses | Nothing: set it in the response's `content_type` (`Response::ok(bytes.into(), "image/png".into())`); it's sent as the `Content-Type` header. List one concrete type instead to fix it in the spec. |
| `response-header-invalid` | ignored-constraint | A response header whose name isn't a valid HTTP header name | Use a valid header name (letters, digits and `-`). |
| `response-key-unrecognised` | ignored-constraint | A `responses` key that isn't a status code | Use a status code, a range or `default` as the key (quoted in YAML). |
| `responses-missing` | lost-type | An operation without responses | Describe at least one response. |
| `route-conflict` | skipped-operation | Two operations that route the same | Use the same path for both and merge the operations, or make the paths differ in a literal segment. |
| `route-invalid` | skipped-operation | A path axum can't route | Change the path to one the router accepts. |
| `security-scheme-unknown` | rejects-valid-input | A security requirement naming an undefined scheme | Define the scheme, or fix the name in the requirement. |
| `security-scheme-unsupported` | rejects-valid-input | A security scheme crabspec can't check from the request | Describe what clients send (`type: http, scheme: bearer` for an OAuth2 access token), or check it in middleware and drop the requirement. |
| `union-duplicate-tag` | ignored-constraint | Two union variants with the same discriminator value | Give each variant its own discriminator value (`mapping`). |
| `union-inline-members` | ignored-constraint | A discriminated union with inline members | Move each inline member to `components/schemas` and `$ref` it. |
| `union-nullable-member` | rejects-valid-input | A nullable member inside a union | Make the union itself nullable (`oneOf: [..., {type: 'null'}]` at the property) instead of a member. |
| `union-tag-mismatch` | other | A variant whose tag disagrees with the mapping | Make the variant's tag value and the mapping agree. |
| `unsupported-keyword` | ignored-constraint, lost-type | A schema keyword crabspec doesn't implement | Express the rule with supported keywords (`required`, `enum`, `oneOf` with a discriminator, `additionalProperties`), or check it in your handler. |
| `upload-mode` | other | An `x-crabspec-upload` that doesn't apply | Put `x-crabspec-upload: disk` on an operation (or request body) that accepts a raw body or `multipart/form-data`, or remove it. |
| `webhooks-ignored` | skipped-operation | The document's `webhooks` are not generated | To receive them, generate with `--webhooks` (each webhook becomes an operation at `/<name>`, tagged `webhooks`; add `--tag webhooks` for only them). Remove `webhooks` from the spec to silence it. |
<!-- diagnostic-codes:end -->
