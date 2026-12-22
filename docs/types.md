# How schemas become Rust types

Every schema in `components/schemas` becomes a type in `api/models/`, one file each, all re-exported from `api::models`. Inline schemas get names from where they appear (`UploadBody` for an inline request body of `upload`).

## Scalars

| Schema | Rust |
|---|---|
| `string` | `String` |
| `boolean` | `bool` |
| `integer` with `format: int32`, `int16`, `int8`, `uint8`, `uint16` | `i32`, with the format's range enforced |
| `integer` with `format: uint64` | `u64` (0 to 18446744073709551615) |
| other `integer` (`int64`, `uint32`, none) | `i64` |
| `number` with `format: float` | `f32` |
| other `number` | `f64` |
| no type, or an untyped schema | `serde_json::Value` |
| `string` with a format crabspec checks (`date-time`, `date`, `time`, `uuid`, `email`, `hostname`, `ipv4`, `ipv6`, `uri`, `byte`) | `String`, validated against the format; some can be Rust types instead, see [String formats](#string-formats) |

## String formats

By default every `format` stays a `String`, checked against the format (see [Validation](validation.md#what-is-checked)), and the generated code needs no extra dependency. `crabspec generate --format-types <list>` makes some of them Rust types instead:

| `--format-types` | `format` | Rust |
|---|---|---|
| `chrono` | `date-time` | `chrono::DateTime<chrono::FixedOffset>` |
| `chrono` | `date` | `chrono::NaiveDate` |
| `time` | `date-time` | `time::OffsetDateTime` |
| `time` | `date` | `time::Date` |
| `uuid` | `uuid` | `uuid::Uuid` |
| `ip` | `ipv4`, `ipv6` | `std::net::Ipv4Addr`, `std::net::Ipv6Addr` |
| `bytes` | `byte` (base64) | `Vec<u8>` |

```sh
crabspec generate openapi.yaml -o src/api --module --format-types chrono,uuid
```

- Choose `chrono` or `time`, not both. `format: time` stays a `String` either way: RFC 3339's `full-time` has an offset (`13:02:00+01:00`), and neither crate has a time of day with one.
- Your crate needs the chosen crates. For a whole crate, crabspec adds them to the generated `Cargo.toml`; with `--module` it prints the lines to add and lists them in the generated `AGENTS.md`: `chrono = { version = "0.4", default-features = false }`, `time = { version = "0.3", default-features = false }`, `uuid = { version = "1", default-features = false }` (any features you already enable are fine). No `serde` feature is needed: values are read and written by crabspec's own format code (`rt::FormatType`, implemented for the crates' types in the generated `formats.rs`), not by the crates' serde impls.
- A typed value accepts exactly the text a `String` with that format accepts, no more: `2026-12-05 13:02:00Z` (a space instead of `T`), `{a0eebc99-...}` or a UUID without hyphens are rejected even though the crates' own parsers take them. The difference is how a bad value is reported: a `String` fails validation (with the other constraint errors), a typed value fails parsing (`422` "does not match the schema", first problem only; `400` for parameters).
- They apply everywhere the format appears: fields, array items, map values, union variants, parameters, request and response bodies and response headers. Defaults become typed values too (`created_or_default()` returns a `NaiveDate`); a default that isn't in the format is dropped with a warning, as for strings.
- Where a use adds `minLength`, `maxLength`, `pattern` or a second format, that property (or parameter) stays a `String`: those apply to the text as sent, which a typed value doesn't keep.
- Values are written back in the format, which isn't always the text that was sent:
  - date-times keep their offset and are written with `Z` for UTC (`+00:00` and `-00:00` come back as `Z`), a fraction of 3, 6 or 9 digits when there is one (`.5` comes back as `.500`), and `T`. A fraction finer than nanoseconds is truncated.
  - A leap second (`23:59:60Z`) is kept by `chrono`; `time` has none and reads it as `23:59:59.999999999`.
  - UUIDs are written in lowercase, IPv6 addresses in RFC 5952 form (`2001:db8::1`), base64 padded.
- `uniqueItems` compares typed items, and arrays of them, as values: two date-times naming the same instant with different offsets, or a UUID in upper and lower case, are duplicates. Maps of typed values are compared as the JSON they are written as.

## Objects

An object with properties becomes a struct. Field names are snake_case and keep their wire names through serde.

Required and nullable are separate in the spec, and crabspec keeps all four combinations apart:

| Spec | Rust | Absent key | `null` |
|---|---|---|---|
| required | `T` | rejected | rejected |
| required, nullable | `Option<T>` | rejected | `None` |
| optional | `Option<T>` | `None` | rejected |
| optional, nullable | `rt::Presence<T>` | `Absent` | `Null` |

The optional nullable case keeps "absent" and `null` apart (a value is `Presence::Value(v)`), which is what JSON merge-patch bodies need. `value()`, `into_value()`, `patch(&mut Option<T>)` and `merge(&mut Presence<T>)` cover the usual cases.

Nullable array items and map values (`items: {type: [string, "null"]}`, `nullable: true`, or `anyOf` with `{type: "null"}`) are `Option<T>`: `Vec<Option<String>>`, `HashMap<String, Option<i64>>`. The item's constraints apply to the items that aren't `null`, and for `uniqueItems` `null` is one more value (`[null, null]` repeats). Query, header, path and cookie arrays can't carry `null`: there the items stay `T`, with a warning.

### Defaults

A `default` never changes a field's type. An optional property stays `Option<T>` (or `rt::Presence<T>` when nullable), so your handler can still tell "left out" from "sent the default value". That matters for a partial `PUT` and for merge-patch `PATCH` bodies, where a left-out key means "keep what is stored": filling in the default while parsing would silently overwrite it.

Instead, each optional property with a usable default gets an accessor on its struct, `<field>_or_default()`:

| Field | Accessor | Left out | `null` | Sent `v` |
|---|---|---|---|---|
| `Option<T>` | `fn done_or_default(&self) -> T` | the default | rejected when parsing | `v` |
| `rt::Presence<T>` | `fn note_or_default(&self) -> Option<T>` | `Some(default)` | `None` | `Some(v)` |

```rust
let done = request.body.done_or_default(); // `false` when the client left it out
```

- The default is built on each call from a private function in the model's file (`fn default_done() -> bool`). An object default is built one level at a time: in `Node.child: Node` with `default: {}`, `child_or_default()` is a `Node` whose own `child` is `None` until you ask for its default too.
- Defaults are checked against their schema when generating, as the field's Rust type holds them (`16777217` is `16777216.0` in an `f32`, so it fails `minimum: 16777217`): type, enum values, lengths, ranges, `multipleOf`, `uniqueItems`, patterns, formats and, for objects, required and unknown properties. A default that fails, or whose type is a union, gets no accessor, with a warning. Strings, numbers, booleans and enum values become literals; arrays, maps and objects are parsed from the spec's JSON.
- `default: null`, and defaults on required properties, get no accessor: they never say anything the field doesn't.
- Parameter defaults *are* filled in when the parameter is left out (the request field is then `T`, not `Option<T>`). They are checked the same way when generating; one that fails its schema (a wrong type, a bound, a pattern, a format such as `2024-02-30`) is dropped with a warning, and the parameter becomes an `Option<T>` without a default.
- Accessor names can't collide: a field named `theme_or_default` gets `theme_or_default_or_default()`, and methods don't share a namespace with fields.
- Serializing a model writes only what it holds: a default is never added to a response unless your handler puts it there.

`additionalProperties` (or `unevaluatedProperties`, which TypeSpec emits for 3.1) with a schema:

- on a schema that is only a map, becomes `HashMap<String, T>`, with values validated;
- on an object that also declares properties, becomes a struct with a flattened `additional_properties: HashMap<String, T>` field.

Without a typed `additionalProperties` schema, an object with no properties is `HashMap<String, serde_json::Value>`, and a struct ignores keys it has no field for.

`additionalProperties: false` (or `unevaluatedProperties: false`) makes a struct **closed**: an unknown key is rejected with `422` at its path (`body.owner.nickname`; see [Validation](validation.md#unknown-properties)).

- `false` on any `allOf` member closes the merged struct over all of the merged properties, as TypeSpec's `unevaluatedProperties: false` means. (Read literally, a closed base would reject every property its subtypes add.)
- A struct that also gets a typed `additionalProperties` map, from another `allOf` member, keeps unknown keys in the map.
- The discriminator of a union is always accepted, even by a member that doesn't declare it. So are `readOnly` properties sent to an `...Input` model: a client may send back the `id` it read; it is ignored.
- `{type: object, additionalProperties: false}` without properties is an empty struct that only accepts `{}`.

## Read-only and write-only

When a schema has `readOnly` or `writeOnly` properties, the request and response views differ. crabspec generates both, only when they differ: `Todo` for responses, and `TodoInput` (without the read-only `id`) for request bodies.

## Enums and constants

- String enums become Rust enums that serialize to the spec's strings.
- Integer enums serialize as numbers: `size: 2`, not `"2"`.
- A single-value enum or `const` (string, integer or boolean) becomes a type that only accepts that value.
- Non-integral numeric constants and enums that mix value types fall back to `serde_json::Value`, with a warning when generating.

## Unions and inheritance

- A schema with a `discriminator`, extended by others through `allOf`, becomes an enum of the subtypes: `enum Pet { Cat(Cat), Dog(Dog) }`. This follows TypeSpec's convention for inheritance. Each subtype also serializes correctly on its own, tag included.
- `oneOf`/`anyOf` with a discriminator becomes a tagged enum when every member is a `$ref`. Inline members make it fall back to an untagged enum, with a warning.
- `oneOf`/`anyOf` without one becomes an untagged enum. A value takes the first variant that both parses and passes validation, so `uint8 | -1` sends `-1` to the right variant. This validation-aware choice applies through three levels of nested unions; deeper than that, the first variant that parses wins.
- `oneOf` without a discriminator is exclusive, as JSON Schema says: a value that two variants accept (parse and validate) is rejected with `422` (`data matches both ...`). `anyOf` takes the first match. Where two `oneOf` variants can clearly match the same value (two objects without a required property that tells them apart, an integer next to a number), crabspec notes it with `oneof-ambiguous`: such a spec rejects more than its author likely meant. The generated client reads responses leniently: an answer two variants accept takes the first.
- `allOf` without a discriminator merges the members' properties into one struct. When two members define the same property, both definitions apply: the later one gives the type, and the earlier one's constraints (`maxLength: 5`, `minimum: 0`, a `pattern`, ...) are added to it. Where they can't be combined (another type, an `enum` the later definition doesn't narrow, nested properties), the later definition wins and crabspec warns with `allof-overlap`.
- `format: binary` (and OpenAPI 3.1's `contentMediaType` without `contentEncoding`, other than JSON and `text/*`) is an `rt::Upload`, unless the schema has `minLength`, `maxLength` or a `pattern` (those are about text: it stays a checked `String`). So is a multipart property whose `encoding` gives a file's content type (`*/*`, `image/png`), as TypeSpec writes `HttpPart<File>`. An upload is a file part of a multipart body, with its bytes, filename and content type. Elsewhere (JSON) it reads and writes as a string. In parameters and headers it stays a `String`.

## Recursion

Recursive types are boxed only where needed. An optional `Dog.bestFriend: Dog` becomes `Option<Box<Dog>>`; a required one becomes `Box<Dog>`. Recursive aliases become newtypes.

## Naming

Type names are PascalCase versions of schema names. Names that would clash with Rust or with generated items get a suffix (`Model`, or a number). Rust keywords as field or method names become raw identifiers (`r#type`).
