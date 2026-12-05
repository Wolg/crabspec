// A realistic TypeSpec design using the features TypeSpec users actually reach for.
// Compiled to OpenAPI, then fed to the Rust generators under test.
import "@typespec/http";
import "@typespec/rest";
import "@typespec/openapi3";
import "@typespec/versioning";

using Http;
using Rest;
using Versioning;

@service(#{ title: "Pet Store" })
@versioned(Versions)
@server("https://api.example.com", "Production")
namespace PetStore;

enum Versions {
  v1: "2026-01-01",
  v2: "2026-06-01",
}

// ---------- Shared building blocks ----------

@format("uuid")
scalar uuid extends string;

/** ISO 11784 microchips have 15 digits (ASCII digits: `\d` follows JSON Schema, not Unicode). */
@pattern("^\\d{15}$")
scalar chipId extends string;

/** A uint8 scalar used inside a union: its range must still be enforced there. */
scalar generationNumber extends uint8;

model Measurement {
  @minValue(0) value: float64;
  unit: string;
}

/** Generic paged list: TypeSpec templates become separate OpenAPI schemas. */
model Page<T> {
  items: T[];
  nextLink?: url;
  @header("x-total-count") totalCount?: int32;
}

@error
model ApiError {
  @statusCode _: 400 | 404 | 409 | 422 | 500;
  code: string;
  message: string;
  details?: Record<string>;
}

/** Visibility: `id` and `createdAt` are output-only, `secret` is create-only. */
model Owner {
  @visibility(Lifecycle.Read) id: uuid;
  @minLength(1) @maxLength(64) name: string;
  email?: string;
  /** Required but nullable: the key must be present, the value may be null. */
  phone: string | null;
  @visibility(Lifecycle.Read) createdAt: utcDateTime;
}

// ---------- Discriminated inheritance ----------

@discriminator("kind")
model Pet {
  @key @visibility(Lifecycle.Read) id: int64;
  @minLength(1) name: string;
  /** Explicitly nullable, and optional: absent, null and a value all differ. */
  nickname?: string | null;
  @minValue(0) @maxValue(40) age?: int32;
  tags?: string[];
  owner?: Owner;
  status: PetStatus;
  size?: Size;
  /** The current chip. `@maxLength` here adds to the scalar's pattern instead of replacing it. */
  @added(Versions.v2) @maxLength(15) microchipId?: chipId;
  /** Earlier chips: every item is checked. */
  previousChips?: chipId[];
  birthDate?: plainDate;
  /** A typed map (`Record<T>`): its values are typed and validated. */
  measurements?: Record<Measurement>;
  /** Breeding generation, or -1 when unknown. */
  generation?: generationNumber | -1;
}

model Cat extends Pet {
  kind: "cat";
  indoor: boolean;
  /** A boolean literal type. */
  purrs?: true;
}

model Dog extends Pet {
  kind: "dog";
  goodBoy: boolean = true;
  /** Recursive reference. */
  bestFriend?: Dog;
}

enum PetStatus {
  available,
  adopted,
  @renamedFrom(Versions.v2, "pending") onHold,
}

/** Integer enum. */
enum Size {
  small: 1,
  medium: 2,
  large: 3,
}

// ---------- Unions ----------

/** Named discriminated union (TypeSpec's newer style). */
@discriminated(#{ discriminatorPropertyName: "type", envelope: "none" })
union Notification {
  email: EmailNotification,
  sms: SmsNotification,
}

model EmailNotification {
  address: string;
  subject: string;
}

model SmsNotification {
  phone: string;
}

/** Plain untagged union of a scalar and a model. */
union SearchTerm {
  string,
  SearchFilter,
}

model SearchFilter {
  text: string;
  statuses?: PetStatus[];
  @maxItems(10) sizes?: Size[];
}

// ---------- Operations ----------

@route("/pets")
@tag("Pets")
interface Pets {
  @get list(
    @query status?: PetStatus,
    @query(#{ explode: false }) tags?: string[],
    @query @minValue(1) @maxValue(100) top?: int32 = 20,
    @query skip?: int32,
    @query since?: utcDateTime,
    @query ownerId?: uuid,
    /** Used when `status` isn't given: remembers the client's last filter. */
    @cookie("default-status") defaultStatus?: PetStatus,
  ): Page<Pet> | ApiError;

  @get read(@path petId: int64, @header ifNoneMatch?: string): {
    @statusCode _: 200;
    @header etag: string;
    @body pet: Pet;
  } | {
    @statusCode _: 304;
  } | ApiError;

  @post create(@body pet: Pet): {
    @statusCode _: 201;
    @header location: url;
    @body pet: Pet;
  } | ApiError;

  /** JSON merge-patch: TypeSpec generates a dedicated patch shape. */
  @patch(#{ implicitOptionality: false }) update(
    @path petId: int64,
    @header contentType: "application/merge-patch+json",
    @body patch: MergePatchUpdate<Pet>,
  ): Pet | ApiError;

  @delete delete(@path petId: int64): NoContentResponse | ApiError;

  @post @route("{petId}/photo") uploadPhoto(
    @path petId: int64,
    @header contentType: "multipart/form-data",
    @multipartBody body: {
      photo: HttpPart<File>;
      caption?: HttpPart<string>;
    },
  ): NoContentResponse | ApiError;

  @post @route("search") search(@body term: SearchTerm): Pet[] | ApiError;
}

/** Two structurally similar variants nesting each other: the shape that makes naive
 * "try every variant" union decoding exponential. */
model LeafA {
  @minValue(0) n: int32;
  child?: Tree;
  a?: boolean;
}

model LeafB {
  @minValue(0) n: int32;
  child?: Tree;
  b?: boolean;
}

union Tree {
  LeafA,
  LeafB,
}

@route("/trees")
@tag("Trees")
interface Trees {
  @post plant(@body tree: Tree): NoContentResponse | ApiError;
}

@route("/notifications")
@tag("Notifications")
interface Notifications {
  @post send(@body notification: Notification): AcceptedResponse | ApiError;
}
