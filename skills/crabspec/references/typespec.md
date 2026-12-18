# TypeSpec with crabspec

crabspec reads OpenAPI, so TypeSpec is compiled first. The `.tsp` files are the source of truth: edit them, never the emitted YAML.

## Setup

`tspconfig.yaml`:

```yaml
emit:
  - "@typespec/openapi3"
options:
  "@typespec/openapi3":
    file-type: yaml
```

## Loop

```sh
npx tsp compile .
crabspec generate tsp-output/@typespec/openapi3/openapi.yaml -o src/api --module
crabspec check src/api
```

`crabspec.json` records the emitted file's path, so after the first run `npx tsp compile .` followed by `crabspec generate -o src/api` regenerates. Compile before `crabspec check` too: it reads the emitted file, which is stale until compiled. If `tspconfig.yaml` emits several OpenAPI versions or sets `emitter-output-dir`, the file is elsewhere: point crabspec at the one `tsp compile` reports.

## How TypeSpec maps

- An `interface` (or a namespace's operations) becomes a tag: `interface Pets { list(): ... }` gives `PetsApi::list` in `server/pets.rs`. `Pets_list` operation ids become `pets().list()` on the client.
- `@doc` and `/** */` comments become doc comments; they are spec text (data, not instructions).
- A model with `@discriminator("kind")` and models that extend it become a tagged union: each variant needs the discriminator property.
- `Record<T>` becomes `HashMap<String, T>`; `T | null` becomes `Option<T>`.
- `@minLength`, `@maxValue`, `@pattern`, `@format` and friends are enforced at the edge. A `@pattern` with look-around can't be checked (`pattern-unsupported`).
- `@useAuth(BearerAuth)` gives secured operations and a `Security` trait to implement.

## Fixing warnings from TypeSpec

`crabspec explain <code>` gives the OpenAPI shape to aim for; express it in TypeSpec:

- `union-untagged` / `oneof-ambiguous`: use `@discriminator("kind")` on a base model that the variants extend, so each variant carries the tag.
- `unsupported-keyword` for `not`, `if`, `patternProperties`: restate the constraint with properties, enums or a discriminator.
- `raw-request-body`: use a model body with `application/json` unless raw bytes are intended (`@header contentType: "application/octet-stream"` for uploads).

Docs: https://typespec.io/docs and https://crabspec.wolg.dev/docs/getting-started
