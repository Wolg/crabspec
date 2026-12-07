# How schemas become Rust types

Every schema in `components/schemas` becomes a type in `api/models/`, one file each, all re-exported from `api::models`. Inline schemas get names from where they appear (`UploadBody` for an inline request body of `upload`).

## Scalars

| Schema | Rust |
|---|---|
| `string` | `String` |
| `boolean` | `bool` |
| `integer` with `format: int32`, `int16`, `int8`, `uint8`, `uint16` | `i32`, with the format's range enforced |
| other `integer` (`int64`, `uint32`, `uint64`, none) | `i64` |
| `number` with `format: float` | `f32` |
| other `number` | `f64` |
| no type, or an untyped schema | `serde_json::Value` |
| `string` with `format: date-time`, `date`, `time`, `uuid` | `String`, validated against the format |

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

`additionalProperties` (or `unevaluatedProperties`, which TypeSpec emits for 3.1) with a schema:

- on a schema that is only a map, becomes `HashMap<String, T>`, with values validated;
- on an object that also declares properties, becomes a struct with a flattened `additional_properties: HashMap<String, T>` field.

Without a typed `additionalProperties` schema, an object with no properties is `HashMap<String, serde_json::Value>`. `additionalProperties: false` isn't enforced: structs without an additional-properties map ignore unknown keys, and map-shaped schemas keep them.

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
- `allOf` without a discriminator merges the members' properties into one struct.

## Recursion

Recursive types are boxed only where needed. An optional `Dog.bestFriend: Dog` becomes `Option<Box<Dog>>`; a required one becomes `Box<Dog>`. Recursive aliases become newtypes.

## Naming

Type names are PascalCase versions of schema names. Names that would clash with Rust or with generated items get a suffix (`Model`, or a number). Rust keywords as field or method names become raw identifiers (`r#type`).
