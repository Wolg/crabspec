//! The intermediate representation: what the generator decided, independent of syntax.

use indexmap::IndexMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Ty {
    String,
    Bool,
    I32,
    I64,
    /// `format: uint64`: the whole unsigned range, beyond `i64::MAX`.
    U64,
    F32,
    F64,
    /// Any JSON value.
    Json,
    Named(String),
    Vec(Box<Ty>),
    Map(Box<Ty>),
    /// A value that may be JSON `null`, as `Option<T>`. Only array items and map values
    /// (`items: {type: [string, "null"]}`): fields and parameters carry nullability apart.
    Nullable(Box<Ty>),
    /// A string format as a Rust type (`--format-types`), e.g. `uuid::Uuid`.
    Format(TypedFormat),
    /// A file: `format: binary` (or OpenAPI 3.1's `contentMediaType` without
    /// `contentEncoding`), as `rt::Upload`. A file part of a multipart body; elsewhere, text.
    Upload,
}

/// A string format held as a Rust type instead of a validated `String`. Chosen with
/// `--format-types`; the generated code reads and writes it through `rt::Wire`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TypedFormat {
    /// `date-time` as `chrono::DateTime<chrono::FixedOffset>`.
    ChronoDateTime,
    /// `date` as `chrono::NaiveDate`.
    ChronoDate,
    /// `date-time` as `time::OffsetDateTime`.
    TimeDateTime,
    /// `date` as `time::Date`.
    TimeDate,
    /// `uuid` as `uuid::Uuid`.
    Uuid,
    /// `ipv4` as `std::net::Ipv4Addr`.
    Ipv4,
    /// `ipv6` as `std::net::Ipv6Addr`.
    Ipv6,
    /// `byte` (base64) as `Vec<u8>`.
    Bytes,
}

impl TypedFormat {
    /// The string format the value is written in.
    pub fn format(self) -> StringFormat {
        match self {
            TypedFormat::ChronoDateTime | TypedFormat::TimeDateTime => StringFormat::DateTime,
            TypedFormat::ChronoDate | TypedFormat::TimeDate => StringFormat::Date,
            TypedFormat::Uuid => StringFormat::Uuid,
            TypedFormat::Ipv4 => StringFormat::Ipv4,
            TypedFormat::Ipv6 => StringFormat::Ipv6,
            TypedFormat::Bytes => StringFormat::Byte,
        }
    }

    /// The Rust type, as written in generated code.
    pub fn rust_type(self) -> &'static str {
        match self {
            TypedFormat::ChronoDateTime => "::chrono::DateTime<::chrono::FixedOffset>",
            TypedFormat::ChronoDate => "::chrono::NaiveDate",
            TypedFormat::TimeDateTime => "::time::OffsetDateTime",
            TypedFormat::TimeDate => "::time::Date",
            TypedFormat::Uuid => "::uuid::Uuid",
            TypedFormat::Ipv4 => "std::net::Ipv4Addr",
            TypedFormat::Ipv6 => "std::net::Ipv6Addr",
            TypedFormat::Bytes => "Vec<u8>",
        }
    }

    /// The crate the type comes from, when it isn't `std`: `(name, Cargo.toml line)`.
    pub fn dependency(self) -> Option<(&'static str, &'static str)> {
        match self {
            TypedFormat::ChronoDateTime | TypedFormat::ChronoDate => Some((
                "chrono",
                "chrono = { version = \"0.4\", default-features = false }",
            )),
            TypedFormat::TimeDateTime | TypedFormat::TimeDate => Some((
                "time",
                "time = { version = \"0.3\", default-features = false }",
            )),
            TypedFormat::Uuid => Some((
                "uuid",
                "uuid = { version = \"1\", default-features = false }",
            )),
            TypedFormat::Ipv4 | TypedFormat::Ipv6 | TypedFormat::Bytes => None,
        }
    }

    /// Whether the Rust type is `Copy`.
    pub fn is_copy(self) -> bool {
        self != TypedFormat::Bytes
    }
}

/// Which string formats become Rust types (`crabspec generate --format-types`). The default,
/// none, keeps every format a validated `String` and needs no extra dependency.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FormatTypes {
    /// `date-time` and `date` (`time` stays a `String`: neither crate has a time of day
    /// with an offset).
    pub dates: Option<DateCrate>,
    /// `uuid` as `uuid::Uuid`.
    pub uuid: bool,
    /// `ipv4` and `ipv6` as `std::net::Ipv4Addr` and `Ipv6Addr`.
    pub ip: bool,
    /// `byte` (base64) as `Vec<u8>`.
    pub bytes: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateCrate {
    Chrono,
    Time,
}

impl FormatTypes {
    /// Parses the `--format-types` list: `chrono` or `time`, `uuid`, `ip`, `bytes`,
    /// comma-separated.
    pub fn parse(list: &str) -> Result<FormatTypes, String> {
        let mut out = FormatTypes::default();
        for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let dates = match item {
                "chrono" => Some(DateCrate::Chrono),
                "time" => Some(DateCrate::Time),
                "uuid" => {
                    out.uuid = true;
                    None
                }
                "ip" => {
                    out.ip = true;
                    None
                }
                "bytes" => {
                    out.bytes = true;
                    None
                }
                other => {
                    return Err(format!(
                        "unknown format type `{other}`; expected `chrono`, `time`, `uuid`, `ip` or `bytes`"
                    ));
                }
            };
            if let Some(dates) = dates {
                if out.dates.is_some_and(|d| d != dates) {
                    return Err("choose one of `chrono` and `time` for dates".into());
                }
                out.dates = Some(dates);
            }
        }
        Ok(out)
    }

    /// The canonical `--format-types` value (`chrono,uuid,ip,bytes`), empty for the default.
    pub fn to_arg(&self) -> String {
        let mut parts = Vec::new();
        match self.dates {
            Some(DateCrate::Chrono) => parts.push("chrono"),
            Some(DateCrate::Time) => parts.push("time"),
            None => {}
        }
        if self.uuid {
            parts.push("uuid");
        }
        if self.ip {
            parts.push("ip");
        }
        if self.bytes {
            parts.push("bytes");
        }
        parts.join(",")
    }

    /// The Rust type for a string schema's `format`, when it is to be typed.
    pub fn typed(&self, format: &str) -> Option<TypedFormat> {
        match (format, self.dates) {
            ("date-time", Some(DateCrate::Chrono)) => Some(TypedFormat::ChronoDateTime),
            ("date", Some(DateCrate::Chrono)) => Some(TypedFormat::ChronoDate),
            ("date-time", Some(DateCrate::Time)) => Some(TypedFormat::TimeDateTime),
            ("date", Some(DateCrate::Time)) => Some(TypedFormat::TimeDate),
            ("uuid", _) if self.uuid => Some(TypedFormat::Uuid),
            ("ipv4", _) if self.ip => Some(TypedFormat::Ipv4),
            ("ipv6", _) if self.ip => Some(TypedFormat::Ipv6),
            ("byte", _) if self.bytes => Some(TypedFormat::Bytes),
            _ => None,
        }
    }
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
    /// String formats crabspec checks (`date-time`, `uuid`, `email`, ...). A value must
    /// satisfy all of them (several when a `$ref` and its use declare different ones).
    pub formats: Vec<StringFormat>,
    /// `multipleOf` divisors (several when a `$ref` and its use both declare one). Values
    /// that aren't positive numbers are dropped with a warning after lowering.
    pub multiple_of: Vec<Divisor>,
    /// `uniqueItems: true`: no two items may be equal as JSON values.
    pub unique_items: bool,
    /// `minProperties`/`maxProperties` of a map. (A struct's are in `KeyRules`.)
    pub min_properties: Option<u64>,
    pub max_properties: Option<u64>,
    /// Constraints on each array item or map value.
    pub items: Option<Box<Constraints>>,
    /// Constraints on each key of a map (`propertyNames` with string keywords only).
    pub keys: Option<Box<Constraints>>,
    /// `not` schemas made only of keywords crabspec checks: a value that passes all of one's
    /// checks is rejected.
    pub not: Vec<NotRule>,
    /// `contains` (with `minContains`/`maxContains`) on an array, made only of keywords
    /// crabspec checks: how many items must pass its checks.
    pub contains: Vec<ContainsRule>,
    /// `prefixItems`: rules for the item at each position (an item past the array's end is
    /// absent, not checked).
    pub prefix: Vec<Constraints>,
    /// `if`/`then`/`else`: a value that passes `when` must pass `then`, others `otherwise`.
    pub conditions: Vec<Condition>,
    /// `patternProperties` on a map: values whose key matches the first rules' pattern must
    /// pass the second.
    pub pattern_values: Vec<(Constraints, Constraints)>,
}

/// `if`/`then`/`else`, each made of keywords crabspec checks.
#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub when: Constraints,
    pub then: Option<Constraints>,
    pub otherwise: Option<Constraints>,
}

/// An array's `contains`: items that pass `constraints` are counted, and the count must be
/// at least `min` (default 1) and at most `max`.
#[derive(Debug, Clone, PartialEq)]
pub struct ContainsRule {
    pub constraints: Constraints,
    pub min: u64,
    pub max: Option<u64>,
    /// The `contains` schema, for messages.
    pub shown: String,
}

/// A `not` schema: its checks, and the schema as written, for the error message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NotRule {
    pub constraints: Constraints,
    pub shown: String,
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
    /// An RFC 5321 mailbox, checked pragmatically (see `rt::is_email`).
    Email,
    /// An RFC 1123 host name.
    Hostname,
    Ipv4,
    Ipv6,
    /// An absolute RFC 3986 URI.
    Uri,
    /// Base64 (OpenAPI's `format: byte`).
    Byte,
}

impl StringFormat {
    /// The format named by a schema's `format`, when crabspec checks it.
    pub fn from_name(name: &str) -> Option<StringFormat> {
        Some(match name {
            "date-time" => StringFormat::DateTime,
            "date" => StringFormat::Date,
            "time" => StringFormat::Time,
            "uuid" => StringFormat::Uuid,
            "email" => StringFormat::Email,
            "hostname" => StringFormat::Hostname,
            "ipv4" => StringFormat::Ipv4,
            "ipv6" => StringFormat::Ipv6,
            "uri" => StringFormat::Uri,
            "byte" => StringFormat::Byte,
            _ => return None,
        })
    }

    /// Whether `s` is in this format (the check the generated `rt` runs).
    pub fn matches(self, s: &str) -> bool {
        use crate::rt_formats as f;
        match self {
            StringFormat::DateTime => f::is_date_time(s),
            StringFormat::Date => f::is_date(s),
            StringFormat::Time => f::is_time(s),
            StringFormat::Uuid => f::is_uuid(s),
            StringFormat::Email => f::is_email(s),
            StringFormat::Hostname => f::is_hostname(s),
            StringFormat::Ipv4 => f::is_ipv4(s),
            StringFormat::Ipv6 => f::is_ipv6(s),
            StringFormat::Uri => f::is_uri(s),
            StringFormat::Byte => f::is_base64(s),
        }
    }

    /// The name the spec uses, as in `format: date-time`.
    pub fn name(self) -> &'static str {
        match self {
            StringFormat::DateTime => "date-time",
            StringFormat::Date => "date",
            StringFormat::Time => "time",
            StringFormat::Uuid => "uuid",
            StringFormat::Email => "email",
            StringFormat::Hostname => "hostname",
            StringFormat::Ipv4 => "ipv4",
            StringFormat::Ipv6 => "ipv6",
            StringFormat::Uri => "uri",
            StringFormat::Byte => "byte",
        }
    }

    /// `rt::Format::<variant>`.
    pub fn rt_variant(self) -> &'static str {
        match self {
            StringFormat::DateTime => "DateTime",
            StringFormat::Date => "Date",
            StringFormat::Time => "Time",
            StringFormat::Uuid => "Uuid",
            StringFormat::Email => "Email",
            StringFormat::Hostname => "Hostname",
            StringFormat::Ipv4 => "Ipv4",
            StringFormat::Ipv6 => "Ipv6",
            StringFormat::Uri => "Uri",
            StringFormat::Byte => "Byte",
        }
    }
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
        self.min_properties = tighter(self.min_properties, other.min_properties, true);
        self.max_properties = tighter(self.max_properties, other.max_properties, false);
        self.items = match (self.items.take(), other.items) {
            (Some(mut a), Some(b)) => {
                a.merge(*b);
                Some(a)
            }
            (a, b) => a.or(b),
        };
        for rule in other.not {
            if !self.not.contains(&rule) {
                self.not.push(rule);
            }
        }
        for rule in other.contains {
            if !self.contains.contains(&rule) {
                self.contains.push(rule);
            }
        }
        for (i, rules) in other.prefix.into_iter().enumerate() {
            match self.prefix.get_mut(i) {
                Some(mine) => mine.merge(rules),
                None => self.prefix.push(rules),
            }
        }
        for rule in other.conditions {
            if !self.conditions.contains(&rule) {
                self.conditions.push(rule);
            }
        }
        for rule in other.pattern_values {
            if !self.pattern_values.contains(&rule) {
                self.pattern_values.push(rule);
            }
        }
        self.keys = match (self.keys.take(), other.keys) {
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
    /// The property's `xml` object.
    pub xml: XmlInfo,
}

/// An `xml` object: the element (or attribute) name, and for arrays the wrapping and the
/// items' element name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct XmlInfo {
    pub name: Option<String>,
    /// `prefix` and `namespace`, written on the element (reading ignores namespaces).
    pub prefix: Option<String>,
    pub namespace: Option<String>,
    pub attribute: bool,
    pub wrapped: bool,
    pub item_name: Option<String>,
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

/// `minProperties`, `maxProperties` and `dependentRequired` of an object, checked against the
/// keys as sent (unknown keys too, which the struct doesn't keep).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeyRules {
    pub min: Option<u64>,
    pub max: Option<u64>,
    /// `(key, keys required when it is present)`.
    pub dependent: Vec<(String, Vec<String>)>,
}

impl KeyRules {
    pub fn is_empty(&self) -> bool {
        *self == KeyRules::default()
    }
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
        /// Rules about which keys the object has, checked on the keys as sent.
        key_rules: KeyRules,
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
        /// A `oneOf` without a discriminator: a value that two variants accept is rejected.
        /// (`anyOf`, and unions told apart by a tag, take the first variant that matches.)
        exclusive: bool,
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
    /// The schema's `xml.name`: its element name as an XML root.
    pub xml_name: Option<String>,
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
    /// `style: deepObject`: an object in the query as `?a[key]=value`.
    pub deep_object: bool,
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
    /// A `text/*` body (other than XML and event streams) as a UTF-8 `String`, in the media
    /// types given (the first is sent; a request is accepted in any); for a request, checked
    /// against a string schema's constraints.
    Text(Vec<String>),
}

/// The media types a structured request body (`BodyKind::Json`) is accepted in: those the
/// spec lists with the same schema.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BodyMedia {
    /// `application/json` (or `+json`).
    pub json: bool,
    /// `application/x-www-form-urlencoded`.
    pub form: bool,
    /// `multipart/form-data`.
    pub multipart: bool,
    /// `application/xml`, `text/xml` or `+xml`.
    pub xml: bool,
}

impl BodyMedia {
    pub const JSON: BodyMedia = BodyMedia {
        json: true,
        form: false,
        multipart: false,
        xml: false,
    };

    /// Only JSON, as before forms and multipart bodies were typed.
    pub fn json_only(self) -> bool {
        self == BodyMedia::JSON
    }
}

#[derive(Debug, Clone)]
pub struct RequestBody {
    pub kind: BodyKind,
    /// For a structured body: the media types it is accepted in.
    pub media: BodyMedia,
    /// The XML media type the spec names (`text/xml`, `application/atom+xml`), which the
    /// client sends.
    pub xml_media: Option<String>,
    /// The body schema's own `xml` object (root name, array items' name).
    pub xml: XmlInfo,
    pub required: bool,
    /// Constraints on the body's root (`minItems` on an array body, `pattern` on a string
    /// one, those of a `$ref`'d alias, ...), checked before the handler like a field's.
    pub constraints: Constraints,
    /// For a text body: the values a string `enum` (or `const`) allows; empty for any.
    pub text_values: Vec<String>,
    /// `x-crabspec-upload: disk`: the server saves a multipart body's files to temporary
    /// files as they arrive, instead of reading the body into memory.
    pub disk_uploads: bool,
    /// `x-crabspec-upload: stream`: the handler reads the multipart body's parts itself, as
    /// they arrive (`rt::MultipartStream`).
    pub stream_uploads: bool,
}

impl RequestBody {
    /// Whether the server reads this body with its files saved to disk.
    pub fn saves_to_disk(&self) -> bool {
        self.disk_uploads && self.media.multipart && matches!(self.kind, BodyKind::Json(_))
    }

    /// Whether the server hands the handler this raw body as a stream
    /// (`x-crabspec-upload: stream`).
    pub fn raw_streams(&self) -> bool {
        self.stream_uploads && matches!(self.kind, BodyKind::Raw(_))
    }

    /// Whether the server saves this raw body to a temporary file (`x-crabspec-upload: disk`).
    pub fn raw_to_disk(&self) -> bool {
        self.disk_uploads && matches!(self.kind, BodyKind::Raw(_))
    }

    /// Whether a raw body is streamed or saved to disk.
    pub fn raw_upload(&self) -> bool {
        self.raw_streams() || self.raw_to_disk()
    }

    /// Whether the server hands the handler its own `<Op>Parts` request: a streamed body, or
    /// a raw body saved to disk.
    pub fn own_request(&self) -> bool {
        self.streams() || self.raw_upload()
    }

    /// Whether the server hands this body to the handler as a stream of parts.
    /// Only a required body that is multipart alone: a client sending JSON or a form, or no
    /// body, couldn't be handed a stream of parts.
    pub fn streams(&self) -> bool {
        self.stream_uploads
            && self.required
            && self.media.multipart
            && !self.media.json
            && !self.media.form
            && !self.media.xml
            && matches!(self.kind, BodyKind::Json(_))
    }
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
    /// Constraints on the body's root, checked when response validation is on.
    pub constraints: Constraints,
    /// Whether the spec lists JSON for the body.
    pub json: bool,
    /// The XML media type the spec lists with the body's schema: the body is written in XML
    /// (always without JSON, else when the request's `Accept` prefers it).
    pub xml_media: Option<String>,
    /// The body schema's own `xml` object.
    pub xml: XmlInfo,
    pub headers: Vec<ResponseHeader>,
    pub doc: Option<String>,
    /// For a `text/event-stream` body: the type of each event's data, from OpenAPI 3.2's
    /// `itemSchema` when it says the data is JSON (`contentMediaType` and `contentSchema`).
    pub event_data: Option<Ty>,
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
    pub warnings: Vec<crate::diagnostics::Diagnostic>,
}
