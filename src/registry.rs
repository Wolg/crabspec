//! Every diagnostic code crabspec emits, with what it means and how to fix the spec. The one
//! source for `crabspec explain`, the diagnostics table in docs/cli.md and the skill's
//! `references/diagnostics.md` (tests keep both in step), and checked by `Diagnostic::new`.

use crate::diagnostics::Impact;

/// What a diagnostic code means.
#[derive(Debug, Clone, Copy)]
pub struct CodeInfo {
    /// Stable identifier, as in `--report`.
    pub code: &'static str,
    /// The impacts its diagnostics can have (some codes depend on where the construct is).
    pub impacts: &'static [Impact],
    /// One line: what happened.
    pub title: &'static str,
    /// Why crabspec reports it.
    pub cause: &'static str,
    /// What to change, in the spec (never in the generated code).
    pub fix: &'static str,
    /// A spec fragment (YAML) that doesn't trigger it.
    pub example: &'static str,
}

const IGNORED: &[Impact] = &[Impact::IgnoredConstraint];
const LOST: &[Impact] = &[Impact::LostType];
const REJECTS: &[Impact] = &[Impact::RejectsValidInput];
const SKIPPED: &[Impact] = &[Impact::SkippedOperation];
const OTHER: &[Impact] = &[Impact::Other];
const BY_PLACE: &[Impact] = &[
    Impact::IgnoredConstraint,
    Impact::LostType,
    Impact::SkippedOperation,
    Impact::Other,
];

/// Every code, sorted by code.
pub const CODES: &[CodeInfo] = &[
    CodeInfo {
        code: "allof-overlap",
        impacts: IGNORED,
        title: "An `allOf` member redefines a property and loosens it",
        cause: "Two `allOf` members define the same property; the later definition replaces the earlier one, so constraints only the earlier one had are not enforced. A stricter redefinition is fine.",
        fix: "Define the property once, or repeat every constraint in the later definition.",
        example: "Child:\n  allOf:\n    - $ref: '#/components/schemas/Base'\n    - properties:\n        extra: {type: string}",
    },
    CodeInfo {
        code: "array-nullable-items",
        impacts: REJECTS,
        title: "Nullable array items in a parameter or response header",
        cause: "Parameters and response headers hold arrays of plain values; an empty or `null` item is rejected even though the schema allows it. (Arrays in bodies support nullable items.)",
        fix: "Make the items non-nullable, or move the array into a request or response body.",
        example: "- name: ids\n  in: query\n  schema: {type: array, items: {type: string}}",
    },
    CodeInfo {
        code: "callbacks-ignored",
        impacts: SKIPPED,
        title: "An operation's `callbacks` are not generated",
        cause: "crabspec generates the server's routes and a client for them; nothing sends callbacks.",
        fix: "Send callbacks from your handler with the generated client of the callback's API, or describe them as a separate spec. Remove `callbacks` to silence it.",
        example: "post:\n  operationId: subscribe\n  responses: {'201': {description: subscribed}}",
    },
    CodeInfo {
        code: "dangling-ref",
        impacts: BY_PLACE,
        title: "A `$ref` points to nothing",
        cause: "The `$ref` names a place missing from the document, a file that doesn't exist, or a place missing from an existing file (the message says which). It is handled like `external-ref`: a schema becomes any JSON, a parameter is skipped, a body loses its content, a path item's operations are not generated.",
        fix: "Fix the `$ref` (the JSON Pointer is case-sensitive; `/` in names is `~1`), or add the missing component.",
        example: "schema: {$ref: '#/components/schemas/Pet'}  # and components/schemas/Pet exists",
    },
    CodeInfo {
        code: "deep-object-misplaced",
        impacts: OTHER,
        title: "`style: deepObject` outside the query",
        cause: "`deepObject` applies to query parameters only; elsewhere it is ignored.",
        fix: "Remove `style: deepObject`, or move the parameter to the query.",
        example: "- name: filter\n  in: query\n  style: deepObject\n  schema: {type: object, properties: {name: {type: string}}}",
    },
    CodeInfo {
        code: "default-null-disallowed",
        impacts: OTHER,
        title: "A `default: null` the schema doesn't allow",
        cause: "The default is `null` but the schema isn't nullable, so the default can't be valid; the field has no `_or_default()` accessor.",
        fix: "Make the schema nullable (`type: [string, 'null']`) or remove the default.",
        example: "nickname: {type: [string, 'null'], default: null}",
    },
    CodeInfo {
        code: "default-unused",
        impacts: OTHER,
        title: "A property's `default` is not used",
        cause: "The default doesn't fit the schema (wrong type, out of range, not in the enum...) or can't be expressed as a Rust value; the message says why. The field has no `_or_default()` accessor.",
        fix: "Give a default that the property's own schema accepts.",
        example: "limit: {type: integer, minimum: 1, maximum: 100, default: 20}",
    },
    CodeInfo {
        code: "enum-integer-range",
        impacts: IGNORED,
        title: "An integer enum with values beyond 64 bits",
        cause: "An enum value doesn't fit `i64`; the type is kept but the enum is not enforced, so any integer of the type is accepted.",
        fix: "Keep enum values within the signed 64-bit range, or use a string enum.",
        example: "code: {type: integer, enum: [1, 2, 3]}",
    },
    CodeInfo {
        code: "enum-mixed-types",
        impacts: LOST,
        title: "An enum mixing value types",
        cause: "The enum holds values of different JSON types (say strings and numbers), which no single Rust enum can hold; it is typed as any JSON and not validated.",
        fix: "Use values of one type, or a `oneOf` of two enums.",
        example: "size: {type: string, enum: [small, medium, large]}",
    },
    CodeInfo {
        code: "enum-null-only",
        impacts: LOST,
        title: "An enum allowing only `null`",
        cause: "`enum: [null]` has no Rust type; it is typed as any JSON.",
        fix: "Use `type: 'null'`, or give the enum real values.",
        example: "status: {type: string, enum: [active, retired]}",
    },
    CodeInfo {
        code: "enum-value-unmatchable",
        impacts: OTHER,
        title: "An enum value its own `pattern` rejects",
        cause: "The value can never be valid: the schema's pattern rejects it.",
        fix: "Fix the value or the pattern.",
        example: "code: {type: string, pattern: '^[A-Z]{3}$', enum: [EUR, USD]}",
    },
    CodeInfo {
        code: "external-ref",
        impacts: BY_PLACE,
        title: "A remote `$ref`, which crabspec never fetches",
        cause: "The `$ref` points to a URL (`https://...`). crabspec doesn't fetch over the network: a schema becomes any JSON, a parameter or header is skipped, a body loses its content, a path item's operations are not generated. (Library callers that pass spec text get it for `$ref`s to local files too.)",
        fix: "Download the document next to the spec and `$ref` it by relative path (local files are followed), or bundle the spec first (`redocly bundle`).",
        example: "schema: {$ref: 'schemas/thing.yaml'}",
    },
    CodeInfo {
        code: "head-response-body",
        impacts: OTHER,
        title: "A HEAD response declaring a body",
        cause: "HEAD responses have no body, so the declared content is left out.",
        fix: "Remove `content` from the HEAD operation's responses (keep the headers).",
        example: "head:\n  responses:\n    '200': {description: exists}",
    },
    CodeInfo {
        code: "keyword-collision",
        impacts: &[Impact::IgnoredConstraint],
        title: "Item rules defined twice in an array's `allOf`",
        cause: "`allOf` members give an array `items` that differ in more than bounds (a type, an `enum`, a format). crabspec keeps one and doesn't merge them, so the other's rules are not enforced; bounds, patterns and counts do merge.",
        fix: "Define the items once, with every rule.",
        example: "allOf:\n  - {type: array, items: {type: string}}\n  - {items: {type: string, enum: [a]}}",
    },
    CodeInfo {
        code: "media-type-ignored",
        impacts: &[Impact::RejectsValidInput, Impact::IgnoredConstraint],
        title: "A request body media type that isn't accepted",
        cause: "A request body is decoded from JSON, `application/x-www-form-urlencoded`, `multipart/form-data` and XML, under one schema: the first of those the spec lists types it. Other media types (plain text, binary, ...), and those with another schema, are answered with `415`; another JSON media type (`application/problem+json`) with another schema is read with the first one's.",
        fix: "Give the media types the same schema, or remove the ones you don't serve. For raw bytes, list that media type alone.",
        example: "requestBody:\n  content:\n    application/json:\n      schema: {$ref: '#/components/schemas/Pet'}\n    application/x-www-form-urlencoded:\n      schema: {$ref: '#/components/schemas/Pet'}",
    },
    CodeInfo {
        code: "module-dependency",
        impacts: OTHER,
        title: "A dependency missing from your Cargo.toml (`--module`)",
        cause: "In module mode crabspec doesn't edit your Cargo.toml. It reads the enclosing crate's (following `workspace = true`) and reports each crate the generated code needs that isn't there: axum, serde (with the `derive` feature), serde_json, serde_path_to_error, and regex, reqwest, http, bytes or the `--format-types` crates when used. Versions aren't compared. Target-specific (`[target.'cfg(..)'.dependencies]`), optional and renamed dependencies, and `workspace = true` entries the workspace doesn't define, count as missing. The search stops at the repository root (`.git`) and the home directory; without a Cargo.toml, every one is reported.",
        fix: "Add the line from the message to your crate's `[dependencies]` (for serde, add the `derive` feature). Nothing to change in the spec.",
        example: "[dependencies]\nregex = \"1\"",
    },
    CodeInfo {
        code: "multiple-of-invalid",
        impacts: IGNORED,
        title: "A `multipleOf` that isn't a positive number",
        cause: "`multipleOf` must be greater than zero; it is not enforced.",
        fix: "Use a positive `multipleOf`, or remove it.",
        example: "amount: {type: number, multipleOf: 0.01}",
    },
    CodeInfo {
        code: "oneof-ambiguous",
        impacts: OTHER,
        title: "A `oneOf` whose variants can match the same value",
        cause: "The variants have no distinguishing required property (or are integer vs number, or a free-form object beside another). A value matching both is rejected with `422`, as `oneOf` requires, which is rarely what the spec means. (Before 0.6.0 the first variant that parsed won.)",
        fix: "Add a `discriminator` with a required property, or make each variant require a property the others don't have.",
        example: "Pet:\n  oneOf:\n    - $ref: '#/components/schemas/Cat'\n    - $ref: '#/components/schemas/Dog'\n  discriminator: {propertyName: kind}",
    },
    CodeInfo {
        code: "openapi-32-unsupported",
        impacts: &[
            Impact::SkippedOperation,
            Impact::RejectsValidInput,
            Impact::Other,
        ],
        title: "An OpenAPI 3.2 feature crabspec doesn't read yet",
        cause: "OpenAPI 3.2 is read as 3.1 plus `itemSchema` and reusable media types. What else it adds is reported: the QUERY method and `additionalOperations` (not generated), `discriminator.defaultMapping` (an unmapped tag is rejected), `xml.nodeType` `text`/`cdata`/`none`, `prefixEncoding`/`itemEncoding`, `style: cookie` and `$self`.",
        fix: "Where the 3.1 form says the same thing, use it (a `post` instead of `query`, a mapping entry for each tag); otherwise accept the diagnostic with `--baseline`.",
        example: "paths:\n  /search:\n    query:\n      operationId: search",
    },
    CodeInfo {
        code: "overlay-target-unmatched",
        impacts: OTHER,
        title: "An overlay action whose target matches nothing",
        cause: "The action's JSONPath selects no node of the spec, so it changes nothing: the spec may have moved on (a renamed path or schema), or the path is mistyped.",
        fix: "Point `target` at a node the spec has (`$.paths['/articles'].get`), or remove the action.",
        example: "overlay: 1.0.0\ninfo: {title: fixes, version: '1'}\nactions:\n  - target: \"$.paths['/articles'].get.parameters\"\n    update: {name: tag, in: query, schema: {type: string}}",
    },
    CodeInfo {
        code: "parameter-default-unused",
        impacts: OTHER,
        title: "A parameter's `default` is not used",
        cause: "The default doesn't fit the parameter's schema or can't be expressed in Rust (the message says why); the parameter stays an `Option`.",
        fix: "Give a default that the parameter's schema accepts.",
        example: "- name: limit\n  in: query\n  schema: {type: integer, minimum: 1, default: 20}",
    },
    CodeInfo {
        code: "parameter-location-unsupported",
        impacts: IGNORED,
        title: "A parameter in a location crabspec doesn't support",
        cause: "Only `path`, `query`, `header` and `cookie` parameters are generated; this one is skipped.",
        fix: "Use one of those locations (`in: query`), or describe the data in the request body.",
        example: "- name: page\n  in: query\n  schema: {type: integer}",
    },
    CodeInfo {
        code: "path-fragment",
        impacts: OTHER,
        title: "A path containing a `#` fragment",
        cause: "Clients never send fragments, so the path is routed without it.",
        fix: "Remove the fragment from the path.",
        example: "/pets/{id}:",
    },
    CodeInfo {
        code: "path-parameter-duplicate",
        impacts: SKIPPED,
        title: "A path parameter appearing twice in the path",
        cause: "axum can't route a path that names a parameter twice; the operation is skipped.",
        fix: "Give each path parameter a distinct name.",
        example: "/users/{userId}/friends/{friendId}:",
    },
    CodeInfo {
        code: "path-parameter-missing",
        impacts: OTHER,
        title: "A path template variable without a parameter",
        cause: "`{name}` is in the path but no `in: path` parameter describes it; its value is ignored.",
        fix: "Add the parameter, at the path item or the operation.",
        example: "/pets/{id}:\n  parameters:\n    - {name: id, in: path, required: true, schema: {type: string}}",
    },
    CodeInfo {
        code: "path-parameter-not-in-path",
        impacts: OTHER,
        title: "An `in: path` parameter that isn't in the path",
        cause: "The parameter has no `{name}` in the path template, so it is ignored.",
        fix: "Add `{name}` to the path, or remove the parameter (or move it to the query).",
        example: "/pets/{id}:\n  parameters:\n    - {name: id, in: path, required: true, schema: {type: string}}",
    },
    CodeInfo {
        code: "path-parameter-not-required",
        impacts: OTHER,
        title: "A path parameter without `required: true`",
        cause: "Path parameters are always required (the spec says so); crabspec treats it as required.",
        fix: "Add `required: true`.",
        example: "- {name: id, in: path, required: true, schema: {type: string}}",
    },
    CodeInfo {
        code: "path-segment-malformed",
        impacts: SKIPPED,
        title: "A malformed path segment",
        cause: "A segment has unbalanced or nested braces (or similar); the operation is skipped.",
        fix: "Write each variable as `{name}` with balanced braces.",
        example: "/pets/{id}/photos:",
    },
    CodeInfo {
        code: "path-segment-multiple-parameters",
        impacts: SKIPPED,
        title: "Several parameters in one path segment",
        cause: "axum routes at most one parameter per segment (`/{a}-{b}` can't be routed); the operation is skipped.",
        fix: "Split the parameters into separate segments, or use one parameter and parse it in the handler.",
        example: "/files/{name}/{ext}:",
    },
    CodeInfo {
        code: "pattern-unsupported",
        impacts: IGNORED,
        title: "A `pattern` Rust's regex engine can't check",
        cause: "The pattern uses a feature the `regex` crate lacks (look-around, backreferences) or is invalid; it is not enforced.",
        fix: "Rewrite the pattern without look-around or backreferences, or check it in your handler.",
        example: "code: {type: string, pattern: '^[A-Z]{2}[0-9]{4}$'}",
    },
    CodeInfo {
        code: "raw-request-body",
        impacts: LOST,
        title: "A request body passed through as raw bytes",
        cause: "The media type isn't JSON, a form, multipart, XML or text (`text/*`, read as a checked `String`), so the body arrives unparsed and unvalidated.",
        fix: "If raw bytes are what you want (uploads), mark the body `x-crabspec-raw: true`, or `x-crabspec-upload: disk` or `stream` to keep a large body out of memory: then there's no diagnostic. Or accept the existing ones with `--baseline`. For structured data, use `application/json`.",
        example: "requestBody:\n  x-crabspec-upload: disk\n  content:\n    application/octet-stream:\n      schema: {type: string, format: binary}",
    },
    CodeInfo {
        code: "required-not-string",
        impacts: &[Impact::IgnoredConstraint],
        title: "A `required` entry that isn't a property name",
        cause: "`required` lists something other than a string, so it requires nothing. In YAML, an unquoted `y`, `n`, `yes`, `no`, `on` or `off` is a boolean: `required: [n]` lists `false`.",
        fix: "Quote the name: `required: ['n']`.",
        example: "required: ['on', 'off']",
    },
    CodeInfo {
        code: "response-content-type",
        impacts: OTHER,
        title: "A response whose media type the handler chooses",
        cause: "A raw response lists a media range (`image/*`, `*/*`) or several media types, so the type to send is known only at run time.",
        fix: "Nothing: set it in the response's `content_type` (`Response::ok(bytes.into(), \"image/png\".into())`); it's sent as the `Content-Type` header. List one concrete type instead to fix it in the spec.",
        example: "responses:\n  '200':\n    content:\n      image/*:\n        schema: {type: string, format: binary}",
    },
    CodeInfo {
        code: "response-header-invalid",
        impacts: IGNORED,
        title: "A response header whose name isn't a valid HTTP header name",
        cause: "The header can't be sent; it is skipped.",
        fix: "Use a valid header name (letters, digits and `-`).",
        example: "headers:\n  X-Rate-Limit: {schema: {type: integer}}",
    },
    CodeInfo {
        code: "response-key-unrecognised",
        impacts: IGNORED,
        title: "A `responses` key that isn't a status code",
        cause: "Keys must be status codes (`200`), ranges (`2XX`) or `default`; this response is skipped.",
        fix: "Use a status code, a range or `default` as the key (quoted in YAML).",
        example: "responses:\n  '404': {description: not found}",
    },
    CodeInfo {
        code: "responses-missing",
        impacts: LOST,
        title: "An operation without responses",
        cause: "With no response described, the handler answers with a raw status and body: nothing is typed.",
        fix: "Describe at least one response.",
        example: "responses:\n  '204': {description: deleted}",
    },
    CodeInfo {
        code: "route-conflict",
        impacts: SKIPPED,
        title: "Two operations that route the same",
        cause: "Two paths differ only in their parameter names (`/pets/{id}` and `/pets/{petId}`) with the same method; the later operation is skipped.",
        fix: "Use the same path for both and merge the operations, or make the paths differ in a literal segment.",
        example: "/pets/{id}:\n  get: {operationId: readPet}\n  delete: {operationId: deletePet}",
    },
    CodeInfo {
        code: "route-invalid",
        impacts: SKIPPED,
        title: "A path axum can't route",
        cause: "The router rejects the path (the message has its reason, such as a wildcard that isn't the last segment); the operation is skipped.",
        fix: "Change the path to one the router accepts.",
        example: "/files/{path}:",
    },
    CodeInfo {
        code: "security-scheme-unknown",
        impacts: REJECTS,
        title: "A security requirement naming an undefined scheme",
        cause: "The requirement names a scheme missing from `components/securitySchemes`; that alternative never passes.",
        fix: "Define the scheme, or fix the name in the requirement.",
        example: "security: [{bearer: []}]\ncomponents:\n  securitySchemes:\n    bearer: {type: http, scheme: bearer}",
    },
    CodeInfo {
        code: "security-scheme-unsupported",
        impacts: REJECTS,
        title: "A security scheme crabspec can't check from the request",
        cause: "OAuth2 flows other than bearer tokens, OpenID Connect discovery or mutual TLS can't be read from the request; operations that require it always answer 401.",
        fix: "Describe what clients send (`type: http, scheme: bearer` for an OAuth2 access token), or check it in middleware and drop the requirement.",
        example: "components:\n  securitySchemes:\n    oauth: {type: http, scheme: bearer, bearerFormat: JWT}",
    },
    CodeInfo {
        code: "union-duplicate-tag",
        impacts: IGNORED,
        title: "Two union variants with the same discriminator value",
        cause: "Both variants claim the same tag value; they are tried in order, so the second is never chosen by tag.",
        fix: "Give each variant its own discriminator value (`mapping`).",
        example: "discriminator:\n  propertyName: kind\n  mapping: {cat: '#/components/schemas/Cat', dog: '#/components/schemas/Dog'}",
    },
    CodeInfo {
        code: "union-inline-members",
        impacts: IGNORED,
        title: "A discriminated union with inline members",
        cause: "A discriminator needs named members (`$ref`s) to map tags to; the union is treated as untagged.",
        fix: "Move each inline member to `components/schemas` and `$ref` it.",
        example: "oneOf:\n  - $ref: '#/components/schemas/Cat'\n  - $ref: '#/components/schemas/Dog'\ndiscriminator: {propertyName: kind}",
    },
    CodeInfo {
        code: "union-nullable-member",
        impacts: REJECTS,
        title: "A nullable member inside a union",
        cause: "`null` as one member's value isn't representable in the generated enum; `null` is rejected.",
        fix: "Make the union itself nullable (`oneOf: [..., {type: 'null'}]` at the property) instead of a member.",
        example: "pet:\n  oneOf:\n    - $ref: '#/components/schemas/Cat'\n    - type: 'null'",
    },
    CodeInfo {
        code: "union-tag-mismatch",
        impacts: OTHER,
        title: "A variant whose tag disagrees with the mapping",
        cause: "The variant's discriminator property has a `const`/`enum` value different from the mapping's; the mapping wins.",
        fix: "Make the variant's tag value and the mapping agree.",
        example: "Cat:\n  properties:\n    kind: {const: cat}",
    },
    CodeInfo {
        code: "unsupported-keyword",
        impacts: &[Impact::IgnoredConstraint, Impact::LostType],
        title: "A schema keyword crabspec doesn't implement",
        cause: "`dependentRequired`, `dependentSchemas`, `dependencies`, `additionalItems`, `unevaluatedItems` and `unevaluatedProperties` (next to `additionalProperties`) are not enforced, nor are `if`/`then`/`else`, `prefixItems`, `patternProperties` and `contains`/`minContains`/`maxContains` beyond the forms in Validation (schemas made of bounds, lengths, `pattern`, `multipleOf` and item counts on plain strings, integers and arrays), `not` (except a `not` made of bounds, lengths, `pattern`, `multipleOf` and item counts on a plain string, integer or array) and `propertyNames` (except string keywords on a map), nor are `minProperties`, `maxProperties` and `dependentRequired` beside `oneOf`/`anyOf` or on a schema that isn't an object; `$dynamicRef` and `$recursiveRef` make the schema any JSON.",
        fix: "Express the rule with supported keywords (`required`, `enum`, `oneOf` with a discriminator, `additionalProperties`), or check it in your handler.",
        example: "Box:\n  type: object\n  required: [name]\n  properties: {name: {type: string, minLength: 1}}",
    },
    CodeInfo {
        code: "upload-mode",
        impacts: OTHER,
        title: "An `x-crabspec-upload` that doesn't apply",
        cause: "`x-crabspec-upload` is `memory`, `disk` or `stream`, and `disk` and `stream` apply only to an operation whose request body is raw (such as `application/octet-stream`) or `multipart/form-data` with properties; otherwise it is ignored.",
        fix: "Put `x-crabspec-upload: disk` on an operation (or request body) that accepts a raw body or `multipart/form-data`, or remove it.",
        example: "post:\n  x-crabspec-upload: disk\n  requestBody:\n    content:\n      multipart/form-data:\n        schema:\n          type: object\n          properties:\n            file: {type: string, format: binary}",
    },
    CodeInfo {
        code: "webhooks-ignored",
        impacts: SKIPPED,
        title: "The document's `webhooks` are not generated",
        cause: "Without `--webhooks`, nothing is generated for webhooks: they are requests the API sends to its clients.",
        fix: "To receive them, generate with `--webhooks` (each webhook becomes an operation at `/<name>`, tagged `webhooks`; add `--tag webhooks` for only them). Remove `webhooks` from the spec to silence it.",
        example: "paths:\n  /hooks/payment:\n    post: {operationId: paymentHook, responses: {'204': {description: received}}}",
    },
];

/// The entry for `code`.
pub fn lookup(code: &str) -> Option<&'static CodeInfo> {
    CODES.iter().find(|c| c.code == code)
}

/// What a diagnostic code means and how to fix the spec (`crabspec explain`).
pub fn diagnostic_code(code: &str) -> Option<&'static CodeInfo> {
    lookup(code)
}

/// Every diagnostic code crabspec emits, sorted.
pub fn diagnostic_codes() -> &'static [CodeInfo] {
    CODES
}

/// The Markdown table of codes in docs/cli.md (and the skill's reference).
pub fn diagnostics_table() -> String {
    let mut out = String::from("| `code` | Impact | What happened | Fix |\n|---|---|---|---|\n");
    for info in CODES {
        let impacts: Vec<&str> = info.impacts.iter().map(|i| i.as_str()).collect();
        out.push_str(&format!(
            "| `{}` | {} | {} | {} |\n",
            info.code,
            impacts.join(", "),
            info.title,
            info.fix.replace('|', "\\|")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_sorted_unique_and_complete() {
        let codes: Vec<&str> = CODES.iter().map(|c| c.code).collect();
        let mut sorted = codes.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(codes, sorted, "keep CODES sorted and unique");
        for info in CODES {
            assert!(!info.impacts.is_empty() && !info.fix.is_empty() && !info.example.is_empty());
        }
        // Every code the sources emit is registered.
        let re = regex::Regex::new(r#"Diagnostic::new\(\s*"([a-z0-9-]+)""#).unwrap();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        let mut emitted = std::collections::BTreeSet::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                for cap in re.captures_iter(&text) {
                    emitted.insert(cap[1].to_string());
                }
            }
        }
        // The two codes chosen at run time in `check_ref`.
        emitted.insert("external-ref".into());
        emitted.insert("dangling-ref".into());
        for code in &emitted {
            assert!(
                lookup(code).is_some(),
                "`{code}` is emitted but not in CODES"
            );
        }
        for code in &codes {
            assert!(
                emitted.contains(*code),
                "`{code}` is in CODES but never emitted"
            );
        }
    }
}

#[cfg(test)]
mod docs {
    /// Replaces what is between the `diagnostic-codes` markers in `path` with the table, or
    /// with `CRABSPEC_UPDATE_DOCS=1` writes it there. Fails when they differ.
    pub fn check_generated(path: &str, table: &str) {
        let full = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
        let text = std::fs::read_to_string(&full).unwrap();
        let (start, end) = (
            "<!-- diagnostic-codes:start -->\n",
            "<!-- diagnostic-codes:end -->",
        );
        let a = text.find(start).expect("start marker") + start.len();
        let b = text.find(end).expect("end marker");
        let expected = format!("{}{table}{}", &text[..a], &text[b..]);
        if text != expected {
            if std::env::var_os("CRABSPEC_UPDATE_DOCS").is_some() {
                std::fs::write(&full, expected).unwrap();
            } else {
                panic!(
                    "{path} is out of step with src/registry.rs: run `CRABSPEC_UPDATE_DOCS=1 cargo test -p crabspec --lib docs`"
                );
            }
        }
    }

    #[test]
    fn docs_cli_table_matches_the_registry() {
        check_generated("docs/cli.md", &super::diagnostics_table());
    }

    #[test]
    fn skill_reference_matches_the_registry() {
        check_generated(
            "skills/crabspec/references/diagnostics.md",
            &super::diagnostics_table(),
        );
    }
}
