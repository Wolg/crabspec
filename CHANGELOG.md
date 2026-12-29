# Changelog

## 0.20.0 — 2026-12-29

This is a minor release: a raw response whose media type is a range (`image/*`) or one of several now takes a `content_type`, so its constructor and variant change. It answers the first production feedback.

### Added
- `x-crabspec-upload: disk` and `stream` apply to raw request bodies (`application/octet-stream`, `image/png`): the handler takes `<Op>Parts` with the body in a temporary file (`rt::Upload`) or as it arrives (`rt::RawStream`), instead of `Bytes` in memory.
- `x-crabspec-raw: true` on a request body marks raw bytes as intended: no `raw-request-body`, so `--strict` passes. An upload mode does the same.
- `server::authenticate` (and `authenticate_with_problems`): a route written by hand checks its caller the way a named operation does, with the app's `Security` implementation and the same `401`/`403`.
- `crabspec check -o <DIR>`, as `generate` takes it, beside the positional `DIR`.

### Changed
- A raw response whose media type is a range (`image/*`, `*/*`) or one of several has a required `content_type: String`, sent as `Content-Type` (it was sent without one, or always as the first type). The client reads it back. A new note, `response-content-type`, lists these.
- The `raw-request-body` fix, and the hint printed when diagnostics weaken the contract, mention the markers and `--baseline`.

## 0.19.0 — 2026-12-27

This is a minor release: servers enforce rules they dropped, so they reject input they accepted. It fixes what the review of 0.18.0 found (#56).

### Fixed
- A schema whose own `type` leaves out `null` rejects it beside a nullable `$ref` member (`type: [string], anyOf: [{$ref: MaybeString}, {type: 'null'}]`).
- `allOf: [{$ref}]` with `items` beside it (or beside the `$ref`) applies those items instead of the `$ref`'s alone.
- Keywords beside a `$ref` member of an `allOf` (`{$ref: List, items: {type: string}}`) apply with its target's.
- The same `contains` counted differently (`minContains: 0` beside an implicit `1`) is two rules, both checked.

## 0.18.0 — 2026-12-27

This is a minor release: servers enforce rules they dropped, so they reject input they accepted. It fixes what a review of 0.17.0 found.

### Fixed
- An outer `type` listed as an array without `null` (`type: [string]`) rejects `null` beside a union with a `null` member, as a plain `type: string` does.
- A nullable union's member whose `contains` differs from the schema's keeps its own, with its `minContains`/`maxContains` and `items`: both rules apply.
- `items: true` (or `{}`) in an array `allOf` member adds nothing, so the elements keep the other members' type.
- An array `allOf` of a `$ref` and a member that refines its items reads the refined items instead of the `$ref`'s.
- A schema's own item rules apply when its type comes from a nested `allOf`.

## 0.17.0 — 2026-12-26

This is a minor release: servers enforce rules they dropped, so they reject input they accepted.

### Fixed
- A nullable union's member and the schema around it that both define a rule (`minLength` here and there) now both apply, instead of the outer one only.
- An outer `type` that doesn't list `null` rejects it, even beside a union with a `null` member.
- In a string, number or array `allOf`, a member's `enum` or `const` without `null` rejects `null`; and every member's `items` apply, whatever their order.
- The outer schema's own item rules beside a lone `$ref` union member apply without an outer `type` too.
- A multipart closing boundary must end its line (`--b--garbage` is a `400`), as every other boundary does, in memory, on disk and streamed.

## 0.16.1 — 2026-12-26

### Fixed
- A lone `$ref` union member read as `allOf` (0.16.0) kept the outer schema's own item rules too (`items: {minLength: 1}` beside it); and item types that disagree between them are reported (`keyword-collision`).

## 0.16.0 — 2026-12-26

This is a minor release: servers enforce rules they dropped.

### Fixed
- A one-member `anyOf`/`oneOf` of a `$ref`, beside `items` or `additionalProperties` of its own, applies both too (as `allOf`), instead of the `$ref`'s only.

## 0.15.0 — 2026-12-26

This is a minor release: servers enforce rules they dropped, so they reject input they accepted.

### Fixed
- A one-member `anyOf`/`oneOf` of an inline schema, beside `items` or `additionalProperties` of its own, applies both (as `allOf` would) instead of the member's only. A lone `$ref` member is still reported (`keyword-collision`).

## 0.14.0 — 2026-12-25

This is a minor release: servers reject input that the newly enforced keywords forbid.

### Added
- `if`/`then`/`else`, `prefixItems` and `patternProperties` are enforced in their constraint-only forms, as `not` and `contains` are: each made of bounds, lengths, `pattern`, `multipleOf` or item counts on a plain string, integer or array. `prefixItems` needs `items` without rules of its own, and `patternProperties` a typed map whose `additionalProperties` has none, since those cover only the other items and keys. Other forms are still reported.

## 0.13.0 — 2026-12-25

This is a minor release: servers reject arrays that the newly enforced `contains` forbids.

### Added
- `contains` (with `minContains`/`maxContains`) on an array of plain strings, integers or arrays is enforced when its schema uses only bounds, lengths, `pattern`, `multipleOf` or item counts, as `not` is: the items that pass it are counted (`422` with the count otherwise). Other `contains` schemas are still reported.

## 0.12.0 — 2026-12-25

This is a minor release: servers enforce rules they dropped before, so they reject input they accepted.

### Fixed
- An object's `allOf` members that each define `additionalProperties` now both apply (their `allOf`), instead of the last one; likewise `items` or `additionalProperties` on a nullable union's member and the schema around it.
- OpenAPI 3.1's numeric `exclusiveMinimum` (or `exclusiveMaximum`) beside a `minimum` (`maximum`) keeps the stricter of the two, instead of replacing it: `minimum: 10, exclusiveMinimum: 5` still needs 10.

## 0.11.1 — 2026-12-25

### Added
- `x-crabspec-upload: stream`: the handler reads a multipart body part by part as it arrives, to pass a file on without memory or a temporary file. It takes `<Op>Parts` with `body: rt::MultipartStream` (`next_part()`, each part's `name`, `filename`, `content_type`, `chunk()`, `bytes(limit)`, `text(limit)`). crabspec checks the `Content-Type` and the framing; the client sends the body typed, as before.
- `rt::Error` from `rt::Problem` (`?` on a stream keeps the `400` or `413`).

## 0.11.0 — 2026-12-25

This is a minor release: an `allOf` refining a non-object type changes type, from an empty struct to that type.

### Fixed
- An `allOf` that refines a string, a number or an array (`allOf: [{$ref: '#/components/schemas/Name'}, {maxLength: 10}]`, `allOf: [{type: integer}, {minimum: 1}]`) was generated as an empty struct, which rejected every value. It is now that type with every member's rules: the named type of a `$ref` member (or else the type the members agree on, `null` only if all allow it, the `enum` values all allow), every member's bounds, patterns, `multipleOf`s and item rules.

### Added
- `keyword-collision`: `additionalProperties` defined differently by an object's `allOf` members (or the object itself), or `items`/`additionalProperties` by a single `anyOf`/`oneOf` member and the schema around it, is reported, since crabspec keeps only one of them.

## 0.10.0 — 2026-12-25

This is a minor release: an event stream whose `itemSchema` types its data now gives the client `TypedEvents<T>` instead of `EventStream`, and `--strict` fails on a `required` entry that isn't a string (`required-not-string`).

### Added
- OpenAPI 3.2 documents are read, as 3.1 plus:
  - Reusable media types (`components.mediaTypes`) resolve, within the spec file.
  - `xml.nodeType: attribute`/`element` act as `attribute`/`wrapped`.
  - An event stream's `itemSchema` types the client's events: `<operation>_events` returns `TypedEvents<T>` when the events' `data` is JSON with a `contentSchema`.
  - What crabspec doesn't read yet is reported (`openapi-32-unsupported`): the `QUERY` method and `additionalOperations` (not generated), `discriminator.defaultMapping`, `xml.nodeType` `text`/`cdata`/`none`, `prefixEncoding`/`itemEncoding`, `style: cookie`, and `$self`.
- `required-not-string`: a `required` entry that isn't a string is reported. YAML reads an unquoted `n`, `y`, `on` or `off` as a boolean, so `required: [n]` requires nothing.

### Fixed
- An OpenAPI version such as `3.10.0` is refused rather than read as 3.1.

## 0.9.2 — 2026-12-25

### Added
- The client sends files from disk without holding them in memory: `rt::Upload::from_path(path)?` in a multipart body is streamed by `ReqwestTransport` as the request is sent, with a `Content-Length`. Transports of your own get the request through the new `Transport::send_stream`, whose default reads the files into memory and calls `send`, so existing transports keep working. A server's `Upload` saved to disk (`x-crabspec-upload: disk`) can be sent on the same way. A crate whose API has files gets `tokio` (`fs`, `io-util`) and `http-body` with the client.
- `rt::UploadFile::is_temporary`. A file of yours (`from_path`) is never deleted or moved: `persist` copies it.

## 0.9.1 — 2026-12-25

### Added
- `crabspec generate --overlay fixes.yaml` (repeatable): an [OpenAPI Overlay 1.0](https://spec.openapis.org/overlay/v1.0.0.html) document patches the spec before generating (JSONPath targets, `update` merged, `remove`), for a spec you can't edit, such as a vendor's or one Scramble exports from a Laravel app. Recorded in `crabspec.json`, so regeneration and `--check` apply it again. A target that matches nothing is reported (`overlay-target-unmatched`).
- `Spec::apply_overlay` in the library.

## 0.9.0 — 2026-12-25

This is a minor release: `rt::Upload` gains a field, so code that builds one with a struct literal needs `file: None` (or `Upload::new`).

### Added
- `x-crabspec-upload: disk` on an operation (or its request body): its multipart body is read as it arrives, after authentication, and each file is saved to a temporary file instead of memory, so large uploads don't fill RAM. The handler gets the same `rt::Upload`, with `file` set (`path()`, `len()`) and empty `bytes`; `into_bytes().await` reads it and `persist(path).await` moves it. The temporary file is deleted with the last `Upload` holding it. Fields other than files stay in memory, at most 2 MiB; axum's `DefaultBodyLimit` still bounds the whole body. A value other than `disk` or `memory` (the default), or `disk` where there is no multipart body, is reported (`upload-mode`).
- `rt::Upload::len`, `is_empty` and `path`.

### Changed
- `uniqueItems` on an array of files compares what they hold, not their names or content types; and it applies to files inside an array of objects with `uniqueItems` (`pairs[0][doc]`, `pairs[1][doc]`), which it missed.
- A multipart part whose first header line is blank has no headers (so it is rejected for having no name), rather than taking the lines after it as headers.

## 0.8.0 — 2026-12-25

This is a minor release: servers reject input that the newly enforced keywords forbid.

### Added
- `propertyNames` with string keywords on a map checks each key (`422`, at the key's path).
- `not` on a plain string, integer or array is enforced when its schema uses only bounds, lengths, `pattern`, `multipleOf`, or item counts (`not: {minimum: 0, maximum: 0}` rejects `0`); a default that matches it is reported. Other `not` schemas are still reported, as is a `not` on a nullable schema (which `null` would fail), on a `number`, or in a place whose Rust type the check can't reach.
- `rt::sse(capacity)` on the server: a sender of server-sent events (`SseEvent::new`/`json`, `event`, `id`, `retry`, comments) and the response body, with backpressure and an error once the client has gone. Generated when a response is `text/event-stream`; the crate gets `http-body = "1"`, which axum already uses.

### Fixed
- Keywords beside the `$ref` in an `allOf: [{$ref, ...}]` wrapper member (`items: {maxLength: 3}`, ...) apply, along with the `$ref`'s.
- An object's `items` no longer constrains its map values; `additionalProperties` does.
- `text/*` bodies follow `$ref` chains and `allOf: [{$ref}]` wrappers for their checks and `enum`, and accept `type: [string]`.

## 0.7.0 — 2026-12-24

This is a minor release: text bodies change type, and servers reject text requests with another `Content-Type`. See [Upgrading to 0.7.0](docs/implementing.md#upgrading-to-070-text-bodies-are-strings).

### Changed
- `text/*` request and response bodies (`text/plain`, `text/csv`, `text/html`; not XML or event streams) are `String`s on server and client instead of raw bytes. Requests need the spec's `Content-Type` (`415`), UTF-8 (`400`), and pass a string schema's `minLength`, `maxLength`, `pattern` and format (`422`).

### Added
- `crabspec new <spec> <dir>`: a server crate that runs at once: `Cargo.toml` with exactly the dependencies the generated code needs, the API in `src/api`, handler stubs in `src/handlers` and a `main.rs`; `cargo run` serves every route (stubs answer 501, protected routes 401 until `impl Security` is written; requests are already checked).
- ROADMAP.md: what comes next, and the criteria for 1.0. README and Limitations no longer say "expect breaking changes": they come only in minor releases.

## 0.6.1 — 2026-12-23

### Added
- XML is written with the spec's `xml.prefix` and `xml.namespace`, on the root element (from the body schema) and on properties (`<c:code xmlns:c="urn:code">`), including prefixed attributes. Reading still matches local names.

### Changed
- README: "crabspec or something else?" (when to use code-first libraries, progenitor or OpenAPI Generator instead) and a Stability section (what patch and minor releases may change, what stays stable across 0.x). `rust-version = "1.89"` is declared (generated code still needs only 1.88).
- The crate description and `--help` mention Swagger 2.0 and the client.
- Corpus rerun with this version, Swagger 2.0 included: all 2,529 APIs.guru specs (1,521 OpenAPI 3.x, 1,008 Swagger 2.0) generate with no errors or crashes, with 27,183 warnings in all (42,010 for the 1,520 OpenAPI 3.x specs of 2026-12-14); 40 sampled crates, 12 from Swagger 2.0, pass `cargo check`. `corpus/fetch_apisguru.py` downloads Swagger 2.0 specs too.
- CI: the fixture crates build in a directory the cache keeps (`CRABSPEC_FIXTURE_DIR`), so their dependencies don't recompile on every run; the Intel macOS release binary is cross-compiled on Apple silicon instead of waiting for an Intel runner.

### Fixed
- Documentation: one empty element of an unwrapped XML array of objects reads as one empty object (`[{}]`); only a `wrapped: true` array's empty wrapper is an empty array.

## 0.6.0 — 2026-12-22

### Added
- Form and multipart request bodies are typed. A body the spec lists as `application/x-www-form-urlencoded` or `multipart/form-data` (alone, or beside JSON with the same schema) is read into the same struct as JSON, whichever `Content-Type` the client sends, and validated the same way. Text becomes the schema's types (`age=3`, `vaccinated=true` or `1`; an empty value is `null` where allowed); arrays are repeated keys, PHP's `tags[]=a`, or indexes (`visits[0][day]=1`); objects use brackets (`owner[name]=Ann`) or, in multipart, an `application/json` part; a required array left out is empty. Limits on fields, nesting depth and keys bound the work. See [Forms and file uploads](docs/implementing.md#forms-and-file-uploads).
- XML bodies (`application/xml`, `text/xml`, `+xml`) are typed like JSON, both ways: requests are read and responses written following the spec's `xml` objects (`name`, `attribute`, `wrapped`, items' `name`); text is read as the schema's types, `xsi:nil` is `null`. A response that lists JSON and XML answers in what `Accept` prefers. Document type declarations are refused (no XXE, no entity expansion). The client sends XML for operations that take only XML, and reads XML responses.
- Files: `format: binary` (and OpenAPI 3.1's `contentMediaType` without `contentEncoding`, other than JSON and `text/*`) is `rt::Upload`, unless the schema has lengths or a pattern (then it stays a checked `String`); so is a multipart property whose `encoding` gives a file's content type (TypeSpec's `HttpPart<File>`). It holds the part's `bytes`, `filename` and `content_type`; arrays take repeated file parts. Outside multipart it reads and writes as a string.
- The client sends forms and multipart bodies for operations that take them and not JSON (`rt::Upload::new(bytes).with_filename(..)`).
- Server-sent events in the client: an operation answering `text/event-stream` gets `<method>_events`, returning a `client::EventStream` read as the events arrive (`next_event()`, `Event::json()`), parsed by the WHATWG rules, each event bounded by the response size limit. `Transport::open` (a provided method, so existing transports keep working) returns a `client::ByteStream`; `ReqwestTransport` streams. See [Server-sent events](docs/client.md#server-sent-events).
- `crabspec diff OLD NEW`: what changed between two versions of a spec, breaking changes first (a request the old spec allowed now rejected; a response that can now hold what the old spec ruled out), through `$ref`s and `allOf`; exit 1 when a change is breaking. Library: `crabspec::diff`, `Change`. See [docs/cli.md](docs/cli.md#crabspec-diff).
- `rt::LaravelRenderer`: Laravel's validation error body (`422 {"message", "errors": {"items.0.name": [...]}}`) and its `401`/`403` bodies, for clients written against a Laravel API.
- Response validation, opt in: `router_with_problems(app, rt::ValidateResponses(renderer))` checks handlers' JSON response bodies against the spec (constraints at the root and inside), answering a `500` (`ProblemKind::InvalidResponse`) that lists what is wrong. `ProblemRenderer::validate_responses` (default `false`).
- `minProperties`, `maxProperties` and `dependentRequired` are enforced on objects, counting the keys as sent; `minProperties`/`maxProperties` on maps. `ErrorCode::MinProperties`, `MaxProperties`.
- [Porting a Laravel API to Rust](docs/laravel.md): the spec from Scramble or L5-Swagger, FormRequest rules as spec constraints, Laravel-shaped errors, forms and uploads, porting a tag at a time, and checking parity.
- Swagger 2.0 documents are read directly, converted to OpenAPI 3.0 as they are read: `definitions`, shared parameters and responses, `securityDefinitions`, `body` and `formData` parameters (`file` as `rt::Upload`), `consumes`/`produces`, `collectionFormat`, `x-nullable`, `host`/`basePath`. See [Recipes](docs/recipes.md#swagger-20-specs).
- `--webhooks` (on `generate`, `scaffold`, `handlers`): the spec's `webhooks` become operations to receive, at `/<name>`, tagged `webhooks` (`--tag webhooks` for only them); recorded in `crabspec.json`. See [Receiving webhooks](docs/cli.md#receiving-webhooks).
- Release binaries: each tag's GitHub release gets prebuilt `crabspec` for Linux (x86_64, arm64), macOS and Windows, with SHA-256 sums; `cargo binstall crabspec` and `mise use github:Wolg/crabspec` install them.
- A `oneOf` whose members accept `null` through a `$ref` (two or more in all) rejects `null`, as it does for members written inline.
- `media-type-ignored` diagnostic: a request body media type that isn't accepted (plain text, a form with another schema), or another JSON media type read with the first one's schema.

### Changed (breaking)
- `oneOf` without a discriminator is exclusive, as JSON Schema says: a value that two variants accept (parse and validate) is rejected with `422`. `anyOf` still takes the first match. The generated client reads responses leniently (first match). `oneof-ambiguous` is now a note (impact `other`) about variants that clearly overlap; `union-untagged` is no longer reported.
- `allOf` members that redefine a property intersect: the earlier definition's lengths, bounds, patterns, formats and nullability apply to the later one, so requests that only passed the later definition are now rejected. `allof-overlap` is reported only where they can't be combined.
- `format: binary` properties are `rt::Upload` instead of `String` (unless they have lengths or a pattern).
- A request body listed with several media types accepts each structured one (JSON, form, multipart) that has the same schema; other media types beside it are reported (`media-type-ignored`) and still answered with `415`.
- `minProperties`, `maxProperties` and `dependentRequired` on objects are enforced, so requests that break them are rejected; they are no longer reported as `unsupported-keyword` there.
- See [Upgrading to 0.6.0](docs/implementing.md#upgrading-to-060-exclusive-oneof-intersected-allof-and-files).

## 0.5.1 — 2026-12-22

### Added
- Selective generation: `--tag <TAG>` and `--operation <ID>` (both repeatable; an operation either picks is generated) on `generate` and `scaffold`. The spec is cut down, before anything is generated, to those operations and the components they reach (`$ref`s, discriminator mappings, schemas extending a polymorphic base, the security schemes they name), so models, routes, the client, `AGENTS.md` and diagnostics cover only that part. A tag matches any of an operation's tags or the module its trait is generated in (untagged operations also match `default`), case ignored; an id is an operationId or Rust method name. Unknown tags or ids are a usage error (exit 2) listing the valid ones, before anything is written. The selection is recorded in `crabspec.json` (`options.tags`, `options.operations`, only when given), so `crabspec check`, `generate -o`, `operations <dir>` and the new `scaffold <dir>` follow it. See [Generating part of a spec](docs/cli.md#generating-part-of-a-spec). Library: `Spec::select`, `crabspec::Selection`.
- `crabspec scaffold <dir>`: given a generated directory instead of a spec, scaffolds with its spec and selection. `scaffold` and `handlers` also take `--tag`/`--operation`; a handlers manifest for the whole spec then skips the operations left out.
- Diagnostic baselines: `--baseline <FILE>` on `generate` and `check` takes a file `--report` wrote. With `--strict`, only diagnostics not in it fail. A diagnostic matches an entry only with the same code, impact, file, pointer and message, each entry once, so the same problem on another endpoint, in another file or with a worse impact is new. The JSON output marks each diagnostic `baselined` and counts `accepted`, `new` and `resolved` entries; human output prints `warning (baselined):`. See [Accepting known diagnostics](docs/cli.md#accepting-known-diagnostics).

### Fixed
- A range (`4XX`) or `default` response could be sent with a status another response of the operation declares: `Other { status: 200, .. }` next to a declared `200` went out as a `200` with the error body, which the generated client (and any client matching exact codes first) then failed to parse. The server now applies the client's precedence (exact codes, then ranges, then `default`) and sends an empty `500` for a status that belongs to another response, as it already did for a status outside a range. A range response with a status outside its range now gets an empty `500` too, instead of a `500` carrying the body.

### Changed
- `pattern-unsupported` and `multiple-of-invalid`, reported once per pattern or divisor, name the places that use it (the first ten), such as `in Pet.name, Owner.name`, so a baseline that accepted it doesn't also accept a new place.
- README: leads with contract checking; documents selective generation and baselines.

## 0.5.0 — 2026-12-18

### Added
- Specs split across files: `$ref`s to other local files (YAML or JSON, relative to the file that contains them, at any depth, cycles included) are followed by `generate` (and `--check`), `scaffold` and `handlers`, with the same result as bundling the spec into one file first. Schemas, parameters, responses, request bodies and headers from other files become components named after their pointer's last segment or, for a whole-file `$ref`, the file's stem; a name already taken gets a number (`Pet2`) but keeps its own name as its implicit discriminator value. A root component that is only a `$ref` to another file (`Pet: {$ref: pet.yaml}`) gets that node's content under its own name. Bare discriminator mapping values in another file name that file's schemas. Path items are inlined. Every command that reads the spec prints the other files it read (`$ref`s can point outside its directory); absolute paths are shown as `<absolute path>/name.yaml`, never in full. Remote `$ref`s are never fetched. See [Recipes](docs/recipes.md#specs-split-across-files).
- Library: `crabspec::Spec` (`Spec::load(path)`, `Spec::parse(text)`, `Spec::files()`) and `generate_spec`, `scaffold_spec`, `scaffold_setup_spec`, `handlers_spec`. The text-taking functions are unchanged and still read one document.
- `crabspec.json`: `generate` records, in the output directory, the spec's path (relative to that directory) and every option that changes the output. `crabspec check [DIR]` (and `crabspec generate --check -o DIR` without a spec) checks the code with those options, and `crabspec generate -o DIR` regenerates with them; options given on the command line that contradict it are an error. `generate SPEC -o DIR [options]` works as before. See [docs/cli.md](docs/cli.md#crabspecjson).
- `--format json` for every command (`generate`, `check`, `scaffold`, `handlers`, `operations`, `explain`, `skill install`): one versioned JSON object on stdout (`status`, `files` created/changed/unchanged/removed/skipped, `missing_handlers`, `diagnostics` as in `--report`, actionable `next` steps), nothing on stderr. Argument errors, `--help` and `--version` come in the same shape. Paths are relative (files to the directory written into, commands in `next` to the working directory), never absolute. See [JSON output](docs/cli.md#json-output).
- `--dry-run` for `generate`, `scaffold` and `handlers`: reports what would be created, changed and removed, and writes nothing.
- `--check` lists the files it skipped because they are yours (no `@generated` marker), so "up to date" says what it covered.
- `crabspec explain <code>`: a diagnostic's impact, cause, fix (in the spec) and a spec fragment that doesn't trigger it; without a code, the list of codes. Every code is in one registry, which `Diagnostic::new` checks (in debug builds) and the diagnostics table in [docs/cli.md](docs/cli.md#diagnostics) is generated from. Library: `crabspec::diagnostic_code`, `diagnostic_codes`, `diagnostics_table`, `CodeInfo`.
- `crabspec operations <spec | dir>`: each operation's method, path, operationId, trait method, request and response types, generated file and security schemes, filtered with `--tag` or `--operation`; with `--handlers <dir>`, whether your handler method is implemented, still a 501 stub, or missing. Library: `crabspec::operations_spec`, `OperationInfo`.
- The crabspec Agent Skill (`skills/crabspec/`, following the [Agent Skills spec](https://agentskills.io/specification)): `SKILL.md` with the workflow for coding agents (find the spec, compile TypeSpec, generate, scaffold, implement, build, `crabspec check`, fix diagnostics in the spec) and `references/` (command reference, every diagnostic code, TypeSpec tips). Built into the binary: `crabspec skill install` writes it to `.claude/skills/crabspec/` and `.agents/skills/crabspec/` (`--claude`, `--agents`, `--user`, `--dir`), stamping the version, updating files it wrote and keeping files you edited (`--force` overwrites), and refusing to write through symlinks; `crabspec skill print` prints it. See [docs/agents.md](docs/agents.md).
- Human output ends with `next:` lines when there is something to do: stale output to regenerate, diagnostics to look up, handler methods to add.
- `Diagnostic::file` and, in `--report`, a `file` field on entries about another file of a multi-file spec: `pointer` and the message then point into that file (`schemas/pet.yaml#/properties/tags`). Absent for the spec file itself.

### Changed
- `generate` and `handlers` write only files whose contents change: unchanged files keep their timestamps, so builds and watchers don't redo work.

### Changed (breaking)
- Module mode reads the enclosing crate's `Cargo.toml` (following `workspace = true`) and reports a `module-dependency` warning only for each crate the generated code needs that is missing, now including the base ones (axum, serde with the `derive` feature, serde_json, serde_path_to_error), each with the exact line to add and a `next` hint; present dependencies are no longer reported on every run. Target-specific, optional and renamed dependencies count as missing; the search for the Cargo.toml stops at the repository root and the home directory; without one, all are listed. Library: `Output::dependencies` (`crabspec::Dependency`) lists them; `crabspec::generate` in module mode emits a diagnostic for each.
- The generated `AGENTS.md` says that requests breaking the spec are rejected before the handler (400, 413, 415, 422, 401/403), even where the spec declares no such response.
- Exit codes are stable and distinct (see [docs/cli.md](docs/cli.md#exit-codes)): 0 ok, 1 stale (`--check`), 2 usage, 3 rejected by `--strict` (was 1), 4 invalid input (an unreadable or invalid spec or manifest), 5 I/O or internal error. Errors are printed as `error: ...` instead of `Error: ...`. See [Upgrading to 0.5.0](docs/implementing.md#upgrading-to-050-specs-split-across-files-allof-aliases-and-the-command-line).
- The generated `AGENTS.md` records `crabspec check <dir>` and `crabspec generate -o <dir>`, run from the project root, instead of the command as typed: paths are relative to the project root (the nearest directory above the output with a `Cargo.toml` or `.git`, else the output directory), never absolute. A recorded path that would only be relative through the filesystem root is left out. Every generated directory gains `crabspec.json`, so `--check` on code generated by 0.4 reports it missing until you regenerate once.
- The generated `AGENTS.md` is shorter: commands (check, regenerate, `operations`, `explain`, build), what not to edit, where handlers go. APIs with more than 30 operations get one line per trait instead of every operation (`crabspec operations` lists them), and more than 12 warnings are grouped by code.
- Library: `Diagnostic::new` asserts (in debug builds) that the code and impact are in the registry (`crabspec::diagnostic_codes()`).
- Library: `Options::command` may hold several lines (one command each); a line with a control character or a backtick drops them all, as before.
- Code generated from a spec with `$ref`s to other local files changes: what was `serde_json::Value` (or a skipped parameter, response body or path item) is now typed and validated, so requests that got through before can be rejected and handler signatures change. Those `$ref`s are no longer `external-ref` warnings: `external-ref` is now only for remote `$ref`s (message: "points to a remote document, which crabspec doesn't fetch"), and a missing file or a place missing from a file is a `dangling-ref` that names it.
- `Diagnostic` has a new public field, `file`.
- Single-file specs too (see [Upgrading to 0.5.0](docs/implementing.md#upgrading-to-050-specs-split-across-files-allof-aliases-and-the-command-line)): an `allOf` member that is an alias (a schema that is only a `$ref`, such as `Base: {$ref: '#/components/schemas/Real'}`), or an inline member with a `$ref` next to its own `properties`, now contributes the fields of what it points to. They were left out of the derived struct, so it gains fields (and required ones are enforced). No fixture or example changes.

## 0.4.1 — 2026-12-17

Documentation and examples; the generator is unchanged.

### Added
- [Tutorial](docs/tutorial.md): a secured API end to end, on `examples/secured`: authentication, a merge-patch `PATCH` with `rt::Presence` and stored state, errors rendered as the API's own `ApiError` with `router_with_problems` and declared in the spec, the generated client (`--client`) decoding them, tested in process and over localhost, and `--check` catching a spec change.
- [Recipes](docs/recipes.md): serving the spec and a pinned Scalar API reference; `TraceLayer` spans with the operation id and OpenTelemetry export (the example's `otel` feature); a client `Transport` over `reqwest-middleware`/`reqwest-retry` that keeps the response size limit and retries only replay-safe methods and keeps query API keys out of errors and spans; Prism mocks; Swagger 2.0 conversion; bundling multi-file specs; Schemathesis. The Rust recipes are code in `examples/secured`, tested in CI.
- CI: a bounded Schemathesis run against the secured example's implemented operations, and clippy with the example's `otel` feature.

## 0.4.0 — 2026-12-17

### Changed (breaking)
- Constraints on a request body's root schema are enforced: arrays (`minItems`, `maxItems`, `uniqueItems`, item constraints), maps (value constraints), scalars (`minLength`, `pattern`, `format`, `minimum`, `multipleOf`, ...) and `$ref`'d aliases with their own constraints. A body that breaks them, accepted before, is a `422` with paths `body`, `body[3]`, `body.key`. See [docs/validation.md](docs/validation.md#what-is-checked).
- Nullable array items and map values (`type: [T, "null"]`, `nullable: true`, `anyOf` with null) are `Vec<Option<T>>` / `HashMap<String, Option<T>>`; `null` items, rejected before, are accepted. Item constraints apply to the other items and `uniqueItems` treats `null` as a value. Arrays in parameters and response headers keep `T` items (still `array-nullable-items`).
- `format: uint64` is `u64` instead of `i64`, so values above `i64::MAX` are accepted; fields, parameters and defaults change type.
- New diagnostics that can make `--strict` fail: `allof-overlap` (an `allOf` member redefines a property and drops or loosens an earlier definition's constraint; stricter bounds, narrower enums and types don't count), `enum-integer-range` (an integer `enum` with values beyond `i64`, such as `uint64` ones, is no longer cast into wrong values: the type is kept and the enum is reported as not enforced) and `oneof-ambiguous` (an untagged `oneOf` whose variants can match the same value: objects without a distinguishing required property, integer vs number, a free-form object beside another). `oneof-ambiguous` replaces `union-untagged` for the unions it flags.
- `rt`: `check_integer`, `check_multiple_of_integer` and `check_integer_multiple_of` take `impl Into<i128>`; new `json_body_with`. See [Upgrading](docs/implementing.md#upgrading-to-040-requests-that-are-now-rejected-or-typed-differently).

## 0.3.1 — 2026-12-16

### Added
- Diagnostics: every warning now has a stable code, the JSON Pointer of its place in the spec (when known) and an impact (`ignored-constraint`, `lost-type`, `rejects-valid-input`, `skipped-operation`, `other`). The printed text and the generated `AGENTS.md` are unchanged. See [docs/cli.md](docs/cli.md#diagnostics).
- `crabspec generate --strict`: fails, writing nothing, if any diagnostic weakens the contract. Works with `--check`.
- `crabspec generate --report <PATH>`: writes the diagnostics as a JSON array of `{code, pointer, impact, message}` (`-` for stdout).
- Client: responses are limited to 32 MiB by default, error bodies included, and read incrementally; a longer one fails with the new `ClientError::ResponseTooLarge`. Set the limit with `Client::with_max_response_size`.

### Fixed
- Contract losses that were silent are now warnings (and listed under "Not enforced" in `AGENTS.md`): `$ref`s to other files and `$ref`s to places missing from the document (both became `serde_json::Value`, or dropped a parameter, response body or path item), operation `callbacks` and top-level `webhooks` (nothing generated), and schema keywords crabspec doesn't implement (`not`, `if`/`then`/`else`, `dependentRequired`, `dependentSchemas`, `prefixItems`, `contains`, `propertyNames`, `patternProperties`, `minProperties`/`maxProperties` and others). Output is otherwise unchanged.
- Client: `ReqwestTransport` read response bodies without a bound.

## 0.3.0 — 2026-12-16

### Added
- `--client-only`: generates the typed client with its request and response types, the models and the validation runtime, without `server/` and without an `axum` dependency (the crate depends on `reqwest`, `http` and `bytes`). Raw response bodies are `bytes::Bytes`. See [docs/client.md](docs/client.md#client-only).

### Changed
- The generated `rt.rs` is assembled from a framework-free core (validation and serde helpers) and the server runtime; its contents are the same, in a different order.
- Tags named `http`, `bytes` or `reqwest` get a renamed module, so they don't shadow those crates.

## 0.2.0 — 2026-12-15

### Added
- `--client`: generates a typed async client (reqwest) next to the server, sharing its request and response types. Calls look like `client.pets().read(req).await` and return the same response enums the server uses. Supports every parameter style, JSON and raw bodies, typed formats, and bearer, API-key and basic credentials. A `Transport` trait lets tests call an in-process `axum::Router` without a network. See [docs/client.md](docs/client.md).
  - Safe defaults: no redirects, no `Referer`, credentials redacted from `Debug`/`Display` and errors, `.`/`..`/empty path parameters rejected, cookie values limited to RFC 6265 octets.

### Changed
- HEAD operations: a response body declared in the spec is dropped from the generated types, with a warning (HTTP forbids a body on HEAD responses).

## 0.1.0 — 2026-12-14

First release.
