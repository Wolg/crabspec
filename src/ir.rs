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
    /// `minimum`/`maximum` exactly, when the spec wrote an integer: `f64` can't hold every
    /// `i64`, and integer checks compare against these.
    pub exact_minimum: Option<i128>,
    pub exact_maximum: Option<i128>,
    pub min_items: Option<u64>,
    pub max_items: Option<u64>,
    /// Regular expressions the string must contain a match for (JSON Schema `pattern`, in
    /// ECMAScript syntax). Several when a `$ref` and its use both declare one.
    pub patterns: Vec<String>,
    /// String formats crabspec checks (`date-time`, `date`, `time`, `uuid`). A value must
    /// satisfy all of them (several when a `$ref` and its use declare different ones).
    pub formats: Vec<StringFormat>,
    /// `multipleOf` divisors (several when a `$ref` and its use both declare one). Values
    /// that aren't positive numbers are dropped with a warning after lowering.
    pub multiple_of: Vec<Divisor>,
    /// `uniqueItems: true`: no two items may be equal as JSON values.
    pub unique_items: bool,
    /// Constraints on each array item or map value.
    pub items: Option<Box<Constraints>>,
}

/// A `multipleOf` value: the number, and the exact integer when the spec wrote one (an
/// `f64` can't hold every integer: 9007199254740993 would become 9007199254740992).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Divisor {
    pub value: f64,
    pub exact: Option<i128>,
}

impl Divisor {
    /// From the spec's JSON value; a value that isn't a number becomes NaN, so it is reported.
    pub fn from_json(v: &serde_json::Value) -> Divisor {
        let exact = v
            .as_i64()
            .map(i128::from)
            .or_else(|| v.as_u64().map(i128::from))
            .or_else(|| {
                v.as_f64()
                    .filter(|f| f.fract() == 0.0 && f.abs() < 9.0e15)
                    .map(|f| f as i128)
            });
        Divisor {
            value: v.as_f64().unwrap_or(f64::NAN),
            exact,
        }
    }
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
        let side = |value: Option<f64>, exact, exclusive| {
            value.map(|value| Bound {
                value,
                exact,
                exclusive,
            })
        };
        let min = merge_bound(
            side(self.minimum, self.exact_minimum, self.exclusive_minimum),
            side(other.minimum, other.exact_minimum, other.exclusive_minimum),
            true,
        );
        self.minimum = min.map(|b| b.value);
        self.exact_minimum = min.and_then(|b| b.exact);
        self.exclusive_minimum = min.is_some_and(|b| b.exclusive);
        let max = merge_bound(
            side(self.maximum, self.exact_maximum, self.exclusive_maximum),
            side(other.maximum, other.exact_maximum, other.exclusive_maximum),
            false,
        );
        self.maximum = max.map(|b| b.value);
        self.exact_maximum = max.and_then(|b| b.exact);
        self.exclusive_maximum = max.is_some_and(|b| b.exclusive);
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
        for divisor in other.multiple_of {
            // `!=` (not `contains`) so a NaN placeholder for an invalid value is kept and
            // reported once per declaration.
            if self.multiple_of.iter().all(|d| *d != divisor) {
                self.multiple_of.push(divisor);
            }
        }
        self.unique_items |= other.unique_items;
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
/// One side of a numeric bound: its value, the exact integer when the spec wrote one, and
/// whether it is exclusive. The three are merged together.
#[derive(Debug, Clone, Copy)]
struct Bound {
    value: f64,
    exact: Option<i128>,
    exclusive: bool,
}

impl Bound {
    /// The bound as an exact integer, when it is one.
    fn integer(&self) -> Option<i128> {
        self.exact.or_else(|| {
            (self.value.fract() == 0.0 && self.value.abs() < 1e38).then_some(self.value as i128)
        })
    }
}

/// The tighter of two bounds (`lower`: the larger minimum; otherwise the smaller maximum).
/// Integers compare exactly; exclusivity is combined only when the bounds are equal.
fn merge_bound(a: Option<Bound>, b: Option<Bound>, lower: bool) -> Option<Bound> {
    use std::cmp::Ordering;
    let (a, b) = match (a, b) {
        (Some(a), Some(b)) => (a, b),
        (a, b) => return a.or(b),
    };
    let order = match (a.integer(), b.integer()) {
        (Some(x), Some(y)) => x.cmp(&y),
        _ => a.value.partial_cmp(&b.value).unwrap_or(Ordering::Equal),
    };
    Some(match order {
        Ordering::Equal => Bound {
            exclusive: a.exclusive || b.exclusive,
            exact: a.exact.or(b.exact),
            ..a
        },
        Ordering::Less if lower => b,
        Ordering::Greater if !lower => b,
        _ => a,
    })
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
    /// The spec's `default`, applied when an optional property is absent. Checked against
    /// the schema after lowering (see `defaults`); `None` when absent or unusable.
    pub default: Option<serde_json::Value>,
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
// The IR is built once per generation; boxing the struct variant isn't worth the noise.
#[allow(clippy::large_enum_variant)]
pub enum ModelKind {
    Struct {
        fields: Vec<Field>,
        additional: Option<Ty>,
        /// Constraints on each value of `additional` (e.g. `additionalProperties: {pattern}`).
        additional_constraints: Constraints,
        /// `additionalProperties: false` (or `unevaluatedProperties: false`) on the schema or
        /// one of its `allOf` members: keys other than the fields (and `extra_keys`) are
        /// rejected. Ignored when `additional` holds the extra keys.
        closed: bool,
        /// Keys a closed struct accepts and ignores although it has no field for them: a
        /// discriminator the struct doesn't declare, and properties dropped from this view
        /// (`readOnly` ones in an `...Input` model).
        extra_keys: Vec<String>,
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
    /// For path parameters: the name the router captures it under (see
    /// `ops::normalize_routes`), and literal text around it in its segment, as in `{sid}.json`.
    pub route_name: String,
    pub affix: (String, String),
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
    /// The operation's first tag in the spec, if any.
    pub tag: Option<String>,
    /// Trait method name, e.g. `list`.
    pub method_name: String,
    /// Prefix of the generated request/response types and handler, e.g. `PetsList`.
    pub type_prefix: String,
    pub http_method: String,
    /// The path as the spec writes it, for docs and messages.
    pub path: String,
    /// The path the router registers (what axum's `MatchedPath` shows): the spec's parameter
    /// names where routable, positional names where routes disagree, each parameter a whole
    /// segment. Set by `ops::normalize_routes`.
    pub route: String,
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
