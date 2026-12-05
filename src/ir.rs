//! The intermediate representation: what the generator decided, independent of syntax.

use indexmap::IndexMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    String,
    Bool,
    I32,
    I64,
    F32,
    F64,
    /// Any JSON value.
    Json,
    Named(String),
    Vec(Box<Ty>),
    Map(Box<Ty>),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Constraints {
    pub min_length: Option<u64>,
    pub max_length: Option<u64>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    pub exclusive_minimum: bool,
    pub exclusive_maximum: bool,
    pub min_items: Option<u64>,
    pub max_items: Option<u64>,
    /// Regular expressions the string must contain a match for (JSON Schema `pattern`, in
    /// ECMAScript syntax). Several when a `$ref` and its use both declare one.
    pub patterns: Vec<String>,
    /// String formats crabspec checks (`date-time`, `date`, `time`, `uuid`). A value must
    /// satisfy all of them (several when a `$ref` and its use declare different ones).
    pub formats: Vec<StringFormat>,
    /// Constraints on each array item or map value.
    pub items: Option<Box<Constraints>>,
}

/// String formats with a precise definition, checked without extra dependencies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringFormat {
    /// RFC 3339 `date-time`, e.g. `2026-12-05T13:02:00Z`.
    DateTime,
    /// RFC 3339 `full-date`, e.g. `2026-12-05`.
    Date,
    /// RFC 3339 `full-time`, e.g. `13:02:00+01:00`.
    Time,
    Uuid,
}

impl Constraints {
    pub fn is_empty(&self) -> bool {
        *self == Constraints::default()
    }

    /// Adds `other`'s requirements: a value must satisfy both (the stricter bound wins, and
    /// every pattern applies).
    pub fn merge(&mut self, other: Constraints) {
        fn tighter<T: PartialOrd + Copy>(
            a: Option<T>,
            b: Option<T>,
            pick_larger: bool,
        ) -> Option<T> {
            match (a, b) {
                (Some(a), Some(b)) => Some(if (b > a) == pick_larger { b } else { a }),
                (a, b) => a.or(b),
            }
        }
        self.min_length = tighter(self.min_length, other.min_length, true);
        self.max_length = tighter(self.max_length, other.max_length, false);
        self.min_items = tighter(self.min_items, other.min_items, true);
        self.max_items = tighter(self.max_items, other.max_items, false);
        let (min, exclusive_min) = merge_bound(
            self.minimum,
            self.exclusive_minimum,
            other.minimum,
            other.exclusive_minimum,
            true,
        );
        self.minimum = min;
        self.exclusive_minimum = exclusive_min;
        let (max, exclusive_max) = merge_bound(
            self.maximum,
            self.exclusive_maximum,
            other.maximum,
            other.exclusive_maximum,
            false,
        );
        self.maximum = max;
        self.exclusive_maximum = exclusive_max;
        for pattern in other.patterns {
            if !self.patterns.contains(&pattern) {
                self.patterns.push(pattern);
            }
        }
        for format in other.formats {
            if !self.formats.contains(&format) {
                self.formats.push(format);
            }
        }
        self.items = match (self.items.take(), other.items) {
            (Some(mut a), Some(b)) => {
                a.merge(*b);
                Some(a)
            }
            (a, b) => a.or(b),
        };
    }
}

/// The stricter of two numeric bounds; at equal values, exclusive is stricter.
fn merge_bound(
    a: Option<f64>,
    a_excl: bool,
    b: Option<f64>,
    b_excl: bool,
    lower: bool,
) -> (Option<f64>, bool) {
    match (a, b) {
        (Some(x), Some(y)) if x == y => (Some(x), a_excl || b_excl),
        (Some(x), Some(y)) if (y > x) == lower => (Some(y), b_excl),
        (Some(x), Some(_)) => (Some(x), a_excl),
        (Some(x), None) => (Some(x), a_excl),
        (None, Some(y)) => (Some(y), b_excl),
        (None, None) => (None, false),
    }
}

#[derive(Debug, Clone)]
pub struct Field {
    /// Name on the wire.
    pub wire: String,
    /// Rust field name (may be a keyword; emitted as a raw identifier).
    pub ident: String,
    pub ty: Ty,
    pub required: bool,
    pub nullable: bool,
    /// Set by the cycle pass when the type must be boxed to have a finite size.
    pub boxed: bool,
    pub constraints: Constraints,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TaggedVariant {
    pub wire: String,
    pub ident: String,
    pub model: String,
    pub boxed: bool,
    /// Whether the variant struct carries the tag field itself.
    pub has_tag_field: bool,
    /// Whether `wire` is the schema-name default because the spec gives no explicit mapping.
    pub implicit_wire: bool,
}

#[derive(Debug, Clone)]
pub struct UntaggedVariant {
    pub ident: String,
    pub ty: Ty,
    pub boxed: bool,
    /// Constraints that pick between variants, e.g. `uint8` vs the literal `-1`.
    pub constraints: Constraints,
}

#[derive(Debug, Clone)]
pub enum ModelKind {
    Struct {
        fields: Vec<Field>,
        additional: Option<Ty>,
        /// Constraints on each value of `additional` (e.g. `additionalProperties: {pattern}`).
        additional_constraints: Constraints,
    },
    StringEnum {
        variants: Vec<(String, String)>,
    },
    /// A string that can only hold one value, e.g. a discriminator `kind: "cat"`.
    Const {
        value: String,
    },
    /// A boolean that can only hold one value, e.g. TypeSpec's `result: true`.
    BoolConst {
        value: bool,
    },
    IntEnum {
        variants: Vec<(i64, String)>,
    },
    Tagged {
        tag: String,
        variants: Vec<TaggedVariant>,
    },
    Untagged {
        variants: Vec<UntaggedVariant>,
    },
    Alias(Ty),
    /// A recursive alias, emitted as a transparent tuple struct.
    Newtype(Ty),
}

#[derive(Debug, Clone)]
pub struct Model {
    pub name: String,
    pub doc: Option<String>,
    pub kind: ModelKind,
}

pub type Models = IndexMap<String, Model>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamLocation {
    Path,
    Query,
    Header,
    Cookie,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub wire: String,
    pub ident: String,
    pub location: ParamLocation,
    pub ty: Ty,
    pub required: bool,
    /// Default value as JSON, used when the parameter is absent.
    pub default: Option<serde_json::Value>,
    /// For arrays in the query: `true` means `?a=1&a=2`, `false` means `?a=1,2`.
    pub explode: bool,
    pub constraints: Constraints,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub enum BodyKind {
    Json(Ty),
    /// Passed through as bytes; the content type is recorded for documentation.
    Raw(String),
}

#[derive(Debug, Clone)]
pub struct RequestBody {
    pub kind: BodyKind,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Code(u16),
    /// A range such as 4XX; holds the class digit (4).
    Range(u16),
    Default,
}

#[derive(Debug, Clone)]
pub struct ResponseHeader {
    pub wire: String,
    pub ident: String,
    pub ty: Ty,
    pub required: bool,
}

#[derive(Debug, Clone)]
pub struct Response {
    pub variant: String,
    pub status: Status,
    pub body: Option<BodyKind>,
    pub headers: Vec<ResponseHeader>,
    pub doc: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Operation {
    /// Trait the operation belongs to, e.g. `PetsApi`.
    pub group: String,
    /// Trait method name, e.g. `list`.
    pub method_name: String,
    /// Prefix of the generated request/response types and handler, e.g. `PetsList`.
    pub type_prefix: String,
    pub http_method: String,
    pub path: String,
    pub params: Vec<Param>,
    pub body: Option<RequestBody>,
    pub responses: Vec<Response>,
    pub doc: Option<String>,
    /// The operation id from the spec (or `method path`), for the generated `Operation` enum.
    pub operation_id: String,
    /// `None` when the operation needs no credentials.
    pub security: Option<OperationSecurity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyLocation {
    Header,
    Query,
    Cookie,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemeKind {
    /// `http` with `scheme: bearer`, and `oauth2`/`openIdConnect` (bearer tokens with scopes).
    Bearer,
    Basic,
    ApiKey {
        location: KeyLocation,
        name: String,
    },
    /// Any other `http` scheme (e.g. `digest`): the raw `Authorization` header value.
    HttpOther {
        scheme: String,
    },
    /// Can't be checked from the request (e.g. `mutualTLS`): requirements using it never pass.
    Unsupported {
        kind: String,
    },
}

#[derive(Debug, Clone)]
pub struct SecurityScheme {
    /// Key under `components.securitySchemes`.
    pub name: String,
    /// The `Security` trait method that checks it.
    pub method: String,
    pub kind: SchemeKind,
    pub doc: Option<String>,
}

/// Schemes that must *all* pass (one entry of the spec's `security` list).
#[derive(Debug, Clone, PartialEq)]
pub struct Requirement {
    /// `(scheme name, required scopes)`.
    pub schemes: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OperationSecurity {
    /// Alternatives: the first that passes wins.
    pub alternatives: Vec<Requirement>,
    /// `{}` is one of the alternatives: no credentials at all is fine.
    pub anonymous: bool,
}

#[derive(Debug, Default)]
pub struct Api {
    pub title: String,
    pub models: Models,
    pub operations: Vec<Operation>,
    pub security_schemes: Vec<SecurityScheme>,
    pub warnings: Vec<String>,
}
