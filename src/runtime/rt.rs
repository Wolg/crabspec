use std::collections::HashMap;
use std::fmt;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

// ------------------------------------------------------------------------------ validation

/// Location of a value inside a request, e.g. `body.owner.name` or `body.tags[2]`.
/// Built on the stack, so validating a valid request allocates nothing.
#[derive(Clone, Copy)]
pub enum Path<'a> {
    /// A root with a name of its own (`$` in [`Validate::validate`]).
    Root(&'a str),
    /// The request body; shown as `body`.
    Body,
    /// A parameter, by its name in the spec; shown as the name alone (`limit`).
    Param(Location, &'a str),
    Field(&'a Path<'a>, &'a str),
    Index(&'a Path<'a>, usize),
}

impl fmt::Display for Path<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Path::Root(name) | Path::Param(_, name) => f.write_str(name),
            Path::Body => f.write_str("body"),
            Path::Field(parent, name) => write!(f, "{parent}.{name}"),
            Path::Index(parent, i) => write!(f, "{parent}[{i}]"),
        }
    }
}

impl Path<'_> {
    /// Where the path starts, if it starts at a part of the request.
    pub fn location(&self) -> Option<Location> {
        match self {
            Path::Root(_) => None,
            Path::Body => Some(Location::Body),
            Path::Param(location, _) => Some(*location),
            Path::Field(parent, _) | Path::Index(parent, _) => parent.location(),
        }
    }

    /// The path as owned segments: the parameter's name first for parameters, nothing for
    /// the body itself (`body.tags[2]` is `tags`, `2`).
    pub fn segments(&self) -> Vec<Segment> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<Segment>) {
        match self {
            Path::Root(name) | Path::Param(_, name) => out.push(Segment::Key((*name).to_string())),
            Path::Body => {}
            Path::Field(parent, name) => {
                parent.collect(out);
                out.push(Segment::Key((*name).to_string()));
            }
            Path::Index(parent, i) => {
                parent.collect(out);
                out.push(Segment::Index(*i));
            }
        }
    }
}

/// The part of the request a value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Location {
    Path,
    Query,
    Header,
    Cookie,
    Body,
}

impl Location {
    /// `"path"`, `"query"`, `"header"`, `"cookie"` or `"body"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Location::Path => "path",
            Location::Query => "query",
            Location::Header => "header",
            Location::Cookie => "cookie",
            Location::Body => "body",
        }
    }

    fn from_name(name: &str) -> Location {
        match name {
            "path" => Location::Path,
            "header" => Location::Header,
            "cookie" => Location::Cookie,
            "body" => Location::Body,
            _ => Location::Query,
        }
    }
}

/// One step of a [`ValidationError`]'s location: a property or parameter name, or an array index.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Segment {
    Key(String),
    Index(usize),
}

impl fmt::Display for Segment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Segment::Key(key) => f.write_str(key),
            Segment::Index(i) => write!(f, "{i}"),
        }
    }
}

/// What kind of check a [`ValidationError`] failed, for clients and error renderers that
/// map errors to their own messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorCode {
    /// A required parameter or property is missing.
    Required,
    /// The value doesn't parse into its type (wrong type, not an enum value, not finite, ...).
    Invalid,
    /// A key a closed object (`additionalProperties: false`) doesn't declare.
    UnknownProperty,
    MinLength,
    MaxLength,
    Minimum,
    Maximum,
    MultipleOf,
    MinItems,
    MaxItems,
    UniqueItems,
    MinProperties,
    MaxProperties,
    Pattern,
    Format,
    /// The last entry when more than [`MAX_ERRORS`] were found.
    TooManyErrors,
}

impl ErrorCode {
    /// The code in snake case: `"required"`, `"min_length"`, `"unknown_property"`, ...
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::Required => "required",
            ErrorCode::Invalid => "invalid",
            ErrorCode::UnknownProperty => "unknown_property",
            ErrorCode::MinLength => "min_length",
            ErrorCode::MaxLength => "max_length",
            ErrorCode::Minimum => "minimum",
            ErrorCode::Maximum => "maximum",
            ErrorCode::MultipleOf => "multiple_of",
            ErrorCode::MinItems => "min_items",
            ErrorCode::MaxItems => "max_items",
            ErrorCode::UniqueItems => "unique_items",
            ErrorCode::MinProperties => "min_properties",
            ErrorCode::MaxProperties => "max_properties",
            ErrorCode::Pattern => "pattern",
            ErrorCode::Format => "format",
            ErrorCode::TooManyErrors => "too_many_errors",
        }
    }
}

/// One problem with one value of a request.
///
/// `path` and `message` are what crabspec's default error body shows. `location`,
/// `segments` and `code` are the same place and problem as data, for a [`ProblemRenderer`]:
/// `segments` point at the value the error is about (for a missing property, the property
/// itself, whereas `path` names the object that lacks it), without the `body.` prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationError {
    pub path: String,
    pub message: String,
    /// The part of the request; `None` for a value validated on its own ([`Validate::validate`]).
    #[serde(skip)]
    pub location: Option<Location>,
    #[serde(skip)]
    pub segments: Vec<Segment>,
    #[serde(skip)]
    pub code: ErrorCode,
}

impl ValidationError {
    /// An error at `path`.
    pub fn new(path: &Path<'_>, code: ErrorCode, message: impl Into<String>) -> Self {
        ValidationError { path: path.to_string(), message: message.into(), location: path.location(), segments: path.segments(), code }
    }
}

/// Checks the constraints from the spec (`minLength`, `maximum`, `maxItems`, ...).
pub trait Validate {
    fn validate_at(&self, path: &Path<'_>, errors: &mut Vec<ValidationError>);

    fn validate(&self) -> Result<(), Vec<ValidationError>> {
        let mut errors = Vec::new();
        self.validate_at(&Path::Root("$"), &mut errors);
        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }
}

macro_rules! leaf {
    ($($t:ty),*) => {$(
        impl Validate for $t {
            #[inline]
            fn validate_at(&self, _: &Path<'_>, _: &mut Vec<ValidationError>) {}
        }
    )*};
}
leaf!(String, bool, i32, i64, u64, serde_json::Value);

// JSON like `1e39` decodes to infinity in an `f32`: a float is valid only when finite. (This
// covers floats at a body's root and inside root arrays and maps; model fields check their
// own floats.)
impl Validate for f32 {
    fn validate_at(&self, path: &Path<'_>, errors: &mut Vec<ValidationError>) {
        if !self.is_finite() {
            push(errors, path, "must be a finite number".to_string());
        }
    }
}

impl Validate for f64 {
    fn validate_at(&self, path: &Path<'_>, errors: &mut Vec<ValidationError>) {
        if !self.is_finite() {
            push(errors, path, "must be a finite number".to_string());
        }
    }
}

impl<T: Validate> Validate for Vec<T> {
    fn validate_at(&self, path: &Path<'_>, errors: &mut Vec<ValidationError>) {
        for (i, item) in self.iter().enumerate() {
            item.validate_at(&Path::Index(path, i), errors);
        }
    }
}

impl<T: Validate> Validate for Option<T> {
    fn validate_at(&self, path: &Path<'_>, errors: &mut Vec<ValidationError>) {
        if let Some(v) = self {
            v.validate_at(path, errors);
        }
    }
}

impl<T: Validate + ?Sized> Validate for Box<T> {
    fn validate_at(&self, path: &Path<'_>, errors: &mut Vec<ValidationError>) {
        (**self).validate_at(path, errors);
    }
}

impl<T: Validate> Validate for HashMap<String, T> {
    fn validate_at(&self, path: &Path<'_>, errors: &mut Vec<ValidationError>) {
        for (key, value) in self {
            value.validate_at(&Path::Field(path, key), errors);
        }
    }
}

/// At most this many validation errors are collected per request. The last slot says that
/// more were found, so a huge invalid body can't produce a huge error response.
pub const MAX_ERRORS: usize = 100;

fn push(errors: &mut Vec<ValidationError>, path: &Path<'_>, message: String) {
    push_as(errors, path, ErrorCode::Invalid, message);
}

fn push_as(errors: &mut Vec<ValidationError>, path: &Path<'_>, code: ErrorCode, message: String) {
    match errors.len() {
        n if n < MAX_ERRORS - 1 => errors.push(ValidationError::new(path, code, message)),
        n if n == MAX_ERRORS - 1 => errors.push(ValidationError {
            path: String::new(),
            message: format!("more than {} errors; the rest are omitted", MAX_ERRORS - 1),
            location: None,
            segments: Vec::new(),
            code: ErrorCode::TooManyErrors,
        }),
        _ => {}
    }
}

/// `1 character`, `2 characters`.
fn properties(n: u64) -> String {
    if n == 1 { "1 property".to_string() } else { format!("{n} properties") }
}

fn count(n: u64, unit: &str) -> String {
    if n == 1 { format!("1 {unit}") } else { format!("{n} {unit}s") }
}

/// Length in characters (not bytes), as JSON Schema defines it.
#[doc(hidden)]
pub fn check_length(path: &Path<'_>, len: usize, min: Option<u64>, max: Option<u64>, errors: &mut Vec<ValidationError>) {
    let len = len as u64;
    if let Some(min) = min.filter(|min| len < *min) {
        let message = if min == 1 { "must not be empty".to_string() } else { format!("must be at least {} long", count(min, "character")) };
        push_as(errors, path, ErrorCode::MinLength, message);
    }
    if let Some(max) = max.filter(|max| len > *max) {
        push_as(errors, path, ErrorCode::MaxLength, format!("must be at most {} long", count(max, "character")));
    }
}

#[doc(hidden)]
pub fn check_items(path: &Path<'_>, len: usize, min: Option<u64>, max: Option<u64>, errors: &mut Vec<ValidationError>) {
    let len = len as u64;
    if let Some(min) = min.filter(|min| len < *min) {
        let message = if min == 1 { "must not be empty".to_string() } else { format!("must have at least {}", count(min, "item")) };
        push_as(errors, path, ErrorCode::MinItems, message);
    }
    if let Some(max) = max.filter(|max| len > *max) {
        push_as(errors, path, ErrorCode::MaxItems, format!("must have at most {}", count(max, "item")));
    }
}

#[doc(hidden)]
pub fn check_properties(path: &Path<'_>, len: usize, min: Option<u64>, max: Option<u64>, errors: &mut Vec<ValidationError>) {
    let len = len as u64;
    if let Some(min) = min.filter(|min| len < *min) {
        let message = if min == 1 { "must not be empty".to_string() } else { format!("must have at least {}", properties(min)) };
        push_as(errors, path, ErrorCode::MinProperties, message);
    }
    if let Some(max) = max.filter(|max| len > *max) {
        push_as(errors, path, ErrorCode::MaxProperties, format!("must have at most {}", properties(max)));
    }
}

#[doc(hidden)]
pub fn check_number(
    path: &Path<'_>,
    value: f64,
    min: Option<f64>,
    max: Option<f64>,
    exclusive_min: bool,
    exclusive_max: bool,
    errors: &mut Vec<ValidationError>,
) {
    if !value.is_finite() {
        push(errors, path, "must be a finite number".to_string());
        return;
    }
    if let Some(min) = min.filter(|&min| value < min || (exclusive_min && value == min)) {
        let word = if exclusive_min { "greater than" } else { "at least" };
        push_as(errors, path, ErrorCode::Minimum, format!("must be {word} {min}"));
    }
    if let Some(max) = max.filter(|&max| value > max || (exclusive_max && value == max)) {
        let word = if exclusive_max { "less than" } else { "at most" };
        push_as(errors, path, ErrorCode::Maximum, format!("must be {word} {max}"));
    }
}

/// Bounds on an integer, compared exactly: the generator passes integer bounds (`i64`
/// values beyond 2^53 don't survive a trip through `f64`, and fractional bounds are rounded
/// inward when generating).
#[doc(hidden)]
pub fn check_integer(
    path: &Path<'_>,
    value: impl Into<i128>,
    min: Option<i128>,
    max: Option<i128>,
    exclusive_min: bool,
    exclusive_max: bool,
    errors: &mut Vec<ValidationError>,
) {
    let value: i128 = value.into();
    if let Some(min) = min.filter(|&min| value < min || (exclusive_min && value == min)) {
        let word = if exclusive_min { "greater than" } else { "at least" };
        push_as(errors, path, ErrorCode::Minimum, format!("must be {word} {min}"));
    }
    if let Some(max) = max.filter(|&max| value > max || (exclusive_max && value == max)) {
        let word = if exclusive_max { "less than" } else { "at most" };
        push_as(errors, path, ErrorCode::Maximum, format!("must be {word} {max}"));
    }
}

/// `pattern`: the generated code runs the (precompiled) regex and passes the result.
#[doc(hidden)]
pub fn check_pattern(path: &Path<'_>, matched: bool, pattern: &str, errors: &mut Vec<ValidationError>) {
    if !matched {
        push_as(errors, path, ErrorCode::Pattern, format!("must match the pattern `{pattern}`"));
    }
}

/// String formats checked by crabspec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum Format {
    DateTime,
    Date,
    Time,
    Uuid,
    Email,
    Hostname,
    Ipv4,
    Ipv6,
    Uri,
    Byte,
}

impl Format {
    /// Whether `value` is in this format.
    #[doc(hidden)]
    pub fn matches(self, value: &str) -> bool {
        match self {
            Format::DateTime => is_date_time(value),
            Format::Date => is_date(value),
            Format::Time => is_time(value),
            Format::Uuid => is_uuid(value),
            Format::Email => is_email(value),
            Format::Hostname => is_hostname(value),
            Format::Ipv4 => is_ipv4(value),
            Format::Ipv6 => is_ipv6(value),
            Format::Uri => is_uri(value),
            Format::Byte => is_base64(value),
        }
    }

    /// What a value in this format is, for messages.
    fn expected(self) -> &'static str {
        match self {
            Format::DateTime => "an RFC 3339 date-time, e.g. 2026-12-05T13:02:00Z",
            Format::Date => "a date, e.g. 2026-12-05",
            Format::Time => "a time with an offset, e.g. 13:02:00Z",
            Format::Uuid => "a UUID, e.g. 5f0c2f7e-1d7b-4a8e-b0b4-2f9a6c3e7d10",
            Format::Email => "an email address, e.g. someone@example.com",
            Format::Hostname => "a host name, e.g. api.example.com",
            Format::Ipv4 => "an IPv4 address, e.g. 192.0.2.1",
            Format::Ipv6 => "an IPv6 address, e.g. 2001:db8::1",
            Format::Uri => "an absolute URI, e.g. https://example.com/a?b=c",
            Format::Byte => "base64 (RFC 4648, padded), e.g. aGVsbG8=",
        }
    }
}

#[doc(hidden)]
pub fn check_format(path: &Path<'_>, value: &str, format: Format, errors: &mut Vec<ValidationError>) {
    if !format.matches(value) {
        push_as(errors, path, ErrorCode::Format, format!("must be {}", format.expected()));
    }
}

// ------------------------------------------------------------------------------ typed formats
//
// With `crabspec generate --format-types`, some formats become Rust types (`uuid::Uuid`,
// `chrono::NaiveDate`, `std::net::Ipv4Addr`, ...). They are read and written through
// `FormatType` and `Wire`, never through the types' own serde impls: a typed value accepts
// exactly the text a `String` with that format accepts, writes the format back, and needs
// no serde feature of its crate.

/// A Rust type for a string format. Implemented in `rt` for the std types and `Vec<u8>`,
/// and in the generated `formats.rs` for third-party types.
#[doc(hidden)]
pub trait FormatType: Sized {
    const FORMAT: Format;
    /// Builds the value from text that passed `FORMAT`'s check; `None` when the type can't
    /// hold it.
    fn from_checked(text: &str) -> Option<Self>;
    /// Writes the value as text in the format.
    fn write(&self, out: &mut dyn fmt::Write) -> fmt::Result;
}

/// Parses text in `T`'s format, with the message a `String` field's format check gives.
#[doc(hidden)]
pub fn parse_format<T: FormatType>(text: &str) -> Result<T, String> {
    if !T::FORMAT.matches(text) {
        return Err(format!("must be {}", T::FORMAT.expected()));
    }
    T::from_checked(text).ok_or_else(|| format!("must be {} in the range this server supports", T::FORMAT.expected()))
}

/// A typed format value as its text, e.g. for a response header.
#[doc(hidden)]
pub struct Text<'a, T: FormatType>(pub &'a T);

impl<T: FormatType> fmt::Display for Text<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.write(f)
    }
}

/// How a value holding typed formats is read and written: [`Fmt`] for a typed format
/// itself, and `Vec`s, maps, `Option`s and [`Presence`]s of those. `Plain` is the Rust type.
#[doc(hidden)]
pub trait Wire {
    type Plain;
    fn de<'de, D: Deserializer<'de>>(d: D) -> Result<Self::Plain, D::Error>;
    fn ser<S: Serializer>(value: &Self::Plain, s: S) -> Result<S::Ok, S::Error>;
}

/// The [`Wire`] of a typed format `T`: text in `T`'s format.
#[doc(hidden)]
pub struct Fmt<T>(std::marker::PhantomData<T>);

impl<T: FormatType> Wire for Fmt<T> {
    type Plain = T;

    fn de<'de, D: Deserializer<'de>>(d: D) -> Result<T, D::Error> {
        struct Text<T>(std::marker::PhantomData<T>);
        impl<T: FormatType> serde::de::Visitor<'_> for Text<T> {
            type Value = T;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(T::FORMAT.expected())
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<T, E> {
                parse_format(v).map_err(E::custom)
            }
        }
        d.deserialize_str(Text(std::marker::PhantomData))
    }

    fn ser<S: Serializer>(value: &T, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&Text(value))
    }
}

/// A `W::Plain` read through `W`: a typed request body or parameter, an item of a typed array.
#[doc(hidden)]
pub struct De<W: Wire>(pub W::Plain, std::marker::PhantomData<W>);

impl<'de, W: Wire> Deserialize<'de> for De<W> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        W::de(d).map(|v| De(v, std::marker::PhantomData))
    }
}

// Typed formats are checked while parsing: nothing is left to validate.
impl<W: Wire> Validate for De<W> {
    fn validate_at(&self, _: &Path<'_>, _: &mut Vec<ValidationError>) {}
}

/// A `W::Plain` written through `W`: a typed response body, an item of a typed array.
#[doc(hidden)]
pub struct Ser<'a, W: Wire>(pub &'a W::Plain, std::marker::PhantomData<W>);

impl<'a, W: Wire> Ser<'a, W> {
    pub fn new(value: &'a W::Plain) -> Self {
        Ser(value, std::marker::PhantomData)
    }
}

impl<W: Wire> Serialize for Ser<'_, W> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        W::ser(self.0, s)
    }
}

impl<W: Wire> Wire for Vec<W> {
    type Plain = Vec<W::Plain>;

    fn de<'de, D: Deserializer<'de>>(d: D) -> Result<Self::Plain, D::Error> {
        Ok(Vec::<De<W>>::deserialize(d)?.into_iter().map(|v| v.0).collect())
    }

    fn ser<S: Serializer>(value: &Self::Plain, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(value.iter().map(Ser::<W>::new))
    }
}

impl<W: Wire> Wire for HashMap<String, W> {
    type Plain = HashMap<String, W::Plain>;

    fn de<'de, D: Deserializer<'de>>(d: D) -> Result<Self::Plain, D::Error> {
        Ok(HashMap::<String, De<W>>::deserialize(d)?.into_iter().map(|(k, v)| (k, v.0)).collect())
    }

    fn ser<S: Serializer>(value: &Self::Plain, s: S) -> Result<S::Ok, S::Error> {
        s.collect_map(value.iter().map(|(k, v)| (k, Ser::<W>::new(v))))
    }
}

/// A required nullable field: `null` is `None`.
impl<W: Wire> Wire for Option<W> {
    type Plain = Option<W::Plain>;

    fn de<'de, D: Deserializer<'de>>(d: D) -> Result<Self::Plain, D::Error> {
        Ok(Option::<De<W>>::deserialize(d)?.map(|v| v.0))
    }

    fn ser<S: Serializer>(value: &Self::Plain, s: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(v) => s.serialize_some(&Ser::<W>::new(v)),
            None => s.serialize_none(),
        }
    }
}

impl<W: Wire> Wire for Presence<W> {
    type Plain = Presence<W::Plain>;

    /// Only called when the key is present, as for [`Presence`] itself.
    fn de<'de, D: Deserializer<'de>>(d: D) -> Result<Self::Plain, D::Error> {
        Ok(match Presence::<De<W>>::deserialize(d)? {
            Presence::Value(v) => Presence::Value(v.0),
            Presence::Null => Presence::Null,
            Presence::Absent => Presence::Absent,
        })
    }

    fn ser<S: Serializer>(value: &Self::Plain, s: S) -> Result<S::Ok, S::Error> {
        match value {
            Presence::Value(v) => W::ser(v, s),
            // `Absent` is skipped by the field's `skip_serializing_if`.
            _ => s.serialize_none(),
        }
    }
}

/// [`non_null`] for an optional field read through `W`.
#[doc(hidden)]
pub fn non_null_wire<'de, D: Deserializer<'de>, W: Wire>(d: D) -> Result<Option<W::Plain>, D::Error> {
    W::de(d).map(Some)
}

impl FormatType for std::net::Ipv4Addr {
    const FORMAT: Format = Format::Ipv4;
    fn from_checked(text: &str) -> Option<Self> {
        text.parse().ok()
    }
    fn write(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        write!(out, "{self}")
    }
}

impl FormatType for std::net::Ipv6Addr {
    const FORMAT: Format = Format::Ipv6;
    fn from_checked(text: &str) -> Option<Self> {
        text.parse().ok()
    }
    /// The RFC 5952 form: lowercase, longest run of zeros compressed.
    fn write(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        write!(out, "{self}")
    }
}

/// `format: byte`: the bytes, sent as base64.
impl FormatType for Vec<u8> {
    const FORMAT: Format = Format::Byte;
    fn from_checked(text: &str) -> Option<Self> {
        base64_decode(text)
    }
    fn write(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        base64_encode(self, out)
    }
}

/// `multipleOf` with an integral divisor, on an integer: exact.
#[doc(hidden)]
pub fn check_multiple_of_integer(path: &Path<'_>, value: impl Into<i128>, divisor: i128, errors: &mut Vec<ValidationError>) {
    if divisor != 0 && value.into() % divisor != 0 {
        push_as(errors, path, ErrorCode::MultipleOf, format!("must be a multiple of {divisor}"));
    }
}

/// `multipleOf` on a float: see [`is_multiple_of`].
#[doc(hidden)]
pub fn check_multiple_of(path: &Path<'_>, value: f64, divisor: f64, errors: &mut Vec<ValidationError>) {
    if value.is_finite() && !decimal_multiple(decimal(&format!("{value:e}")), decimal(&format!("{divisor:e}"))) {
        push_as(errors, path, ErrorCode::MultipleOf, format!("must be a multiple of {}", shortest(divisor)));
    }
}

/// `multipleOf` on an `f32`, read as the shortest decimal that is that `f32` (`0.3`, not the
/// `0.30000001192...` it widens to).
#[doc(hidden)]
pub fn check_multiple_of_f32(path: &Path<'_>, value: f32, divisor: f64, errors: &mut Vec<ValidationError>) {
    if value.is_finite() && !decimal_multiple(decimal(&format!("{value:e}")), decimal(&format!("{divisor:e}"))) {
        push_as(errors, path, ErrorCode::MultipleOf, format!("must be a multiple of {}", shortest(divisor)));
    }
}

/// `multipleOf` with a fractional divisor on an integer (`multipleOf: 0.5`), exactly.
#[doc(hidden)]
pub fn check_integer_multiple_of(path: &Path<'_>, value: impl Into<i128>, divisor: f64, errors: &mut Vec<ValidationError>) {
    if !decimal_multiple((value.into().unsigned_abs(), 0), decimal(&format!("{divisor:e}"))) {
        push_as(errors, path, ErrorCode::MultipleOf, format!("must be a multiple of {}", shortest(divisor)));
    }
}

/// A number as people write it: `0.1`, `5`, `1e300` (not 301 digits).
fn shortest(x: f64) -> String {
    let plain = x.to_string();
    if plain.len() > 21 { format!("{x:e}") } else { plain }
}

/// Whether `value` is a multiple of `divisor`, both read as the shortest decimal that
/// round-trips to the parsed float (for a JSON number with up to 15 significant digits, the
/// number as written). The check is exact decimal arithmetic: `0.3` is a multiple of `0.1`,
/// `100000000000000.05` is not.
#[doc(hidden)]
pub fn is_multiple_of(value: f64, divisor: f64) -> bool {
    !value.is_finite() || decimal_multiple(decimal(&format!("{value:e}")), decimal(&format!("{divisor:e}")))
}

/// `d.ddde±x` (Rust's shortest `{:e}` form) as `(digits, exponent)`: `1.5e-2` is `(15, -3)`.
/// Trailing zeros are moved into the exponent. The sign is dropped.
fn decimal(text: &str) -> (u128, i32) {
    let text = text.trim_start_matches('-');
    let (mantissa, exponent) = text.split_once('e').unwrap_or((text, "0"));
    let fraction = mantissa.split_once('.').map_or(0, |(_, f)| f.len());
    let mut digits: u128 = mantissa.chars().filter(char::is_ascii_digit).collect::<String>().parse().unwrap_or(0);
    let mut exponent = exponent.parse::<i32>().unwrap_or(0) - fraction as i32;
    while digits != 0 && digits.is_multiple_of(10) {
        digits /= 10;
        exponent += 1;
    }
    (digits, exponent)
}

/// Whether `a * 10^p` is an integer multiple of `b * 10^q` (with `b > 0`).
fn decimal_multiple((a, p): (u128, i32), (b, q): (u128, i32)) -> bool {
    if a == 0 {
        return true;
    }
    if b == 0 {
        return false;
    }
    let shift = p - q;
    if shift >= 0 {
        // `b` must divide `a * 10^shift`: what is left of `b` after `gcd(a, b)` may only be
        // made of 2s and 5s, at most `shift` of each.
        let (mut x, mut y) = (a, b);
        while y != 0 {
            (x, y) = (y, x % y);
        }
        let mut rest = b / x;
        let (mut twos, mut fives) = (0, 0);
        while rest.is_multiple_of(2) {
            rest /= 2;
            twos += 1;
        }
        while rest.is_multiple_of(5) {
            rest /= 5;
            fives += 1;
        }
        rest == 1 && twos <= shift && fives <= shift
    } else {
        // `b * 10^-shift` must divide `a` (which has at most 17 digits).
        10u128
            .checked_pow(shift.unsigned_abs())
            .and_then(|scale| scale.checked_mul(b))
            .is_some_and(|m| a.is_multiple_of(m))
    }
}

/// `uniqueItems`: one hash set over the items' keys, so linear in the array's size. Reports
/// the first repeated item.
#[doc(hidden)]
pub fn check_unique<T: std::hash::Hash + Eq>(path: &Path<'_>, items: impl IntoIterator<Item = T>, errors: &mut Vec<ValidationError>) {
    let mut seen: HashMap<T, usize> = HashMap::new();
    for (i, item) in items.into_iter().enumerate() {
        if let Some(first) = seen.insert(item, i) {
            push_as(errors, path, ErrorCode::UniqueItems, format!("must not contain duplicates: items {first} and {i} are equal"));
            return;
        }
    }
}

/// A float's identity for [`check_unique`]: its value, with `-0.0` equal to `0.0`.
#[doc(hidden)]
pub fn float_key(x: f64) -> u64 {
    if x == 0.0 { 0 } else { x.to_bits() }
}

/// An item's identity for [`check_unique`] as JSON Schema defines equality: numbers by value
/// (`1` equals `1.0`), objects by their keys and values regardless of order.
#[doc(hidden)]
pub fn canonical<T: Serialize>(item: &T) -> String {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            CANONICAL.with(|c| c.set(self.0));
        }
    }
    let _reset = Reset(CANONICAL.with(|c| c.replace(true)));
    let mut out = String::new();
    match serde_json::to_value(item) {
        Ok(value) => write_canonical(&value, &mut out),
        // Generated types always serialize; an item that doesn't is never a duplicate.
        Err(e) => out = format!("!{e}{:p}", item),
    }
    out
}

thread_local! {
    /// While [`canonical`] runs: values that can't be JSON (a file saved to disk) write a key.
    static CANONICAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The key of the file a marker string stands for (see [`set_upload_key`]).
#[doc(hidden)]
pub type UploadKey = fn(&str) -> Option<String>;

thread_local! {
    /// While a multipart body is decoded: the key of the file a marker string stands for.
    static UPLOAD_KEY: std::cell::Cell<Option<UploadKey>> = const { std::cell::Cell::new(None) };
}

/// Sets the resolver of file markers for `uniqueItems` (see [`UPLOAD_KEY`]), returning the
/// previous one.
#[doc(hidden)]
pub fn set_upload_key(key: Option<UploadKey>) -> Option<UploadKey> {
    UPLOAD_KEY.with(|k| k.replace(key))
}

/// Whether [`canonical`] is serializing, for values with no JSON form of their own.
#[doc(hidden)]
pub fn in_canonical() -> bool {
    CANONICAL.with(|c| c.get())
}

/// The canonical form behind [`canonical`]: equal strings for equal JSON values.
fn write_canonical(value: &serde_json::Value, out: &mut String) {
    use serde_json::Value;
    use std::fmt::Write;
    match value {
        Value::Null => out.push('n'),
        Value::Bool(b) => out.push(if *b { 't' } else { 'f' }),
        Value::Number(n) => {
            // Equal numbers get equal keys however they were written or stored (`1`, `1.0`,
            // `10000000000000000000` as a u64 and `1e19` as an f64): the decimal digits
            // without trailing zeros, and the power of ten.
            let (digits, exponent) = number_decimal(n);
            let negative = digits != 0 && n.as_f64().is_some_and(|f| f < 0.0);
            let _ = write!(out, "#{}{digits}e{exponent};", if negative { "-" } else { "" });
        }
        Value::String(s) => match UPLOAD_KEY.with(|k| k.get()).and_then(|key| key(s)) {
            // A file's marker: the file's own key, as `canonical` writes it.
            Some(key) => {
                let _ = write!(out, "s{}:{key}", key.len());
            }
            None => {
                let _ = write!(out, "s{}:{s}", s.len());
            }
        },
        Value::Array(items) => {
            out.push('[');
            items.iter().for_each(|item| write_canonical(item, out));
            out.push(']');
        }
        Value::Object(map) => {
            // Sorted here: `serde_json`'s `preserve_order` feature may be on in the build.
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            out.push('{');
            for (key, v) in entries {
                let _ = write!(out, "{}:{key}", key.len());
                write_canonical(v, out);
            }
            out.push('}');
        }
    }
}

/// A JSON number as `(digits, exponent)`: integers exactly, floats by their shortest
/// round-tripping decimal.
fn number_decimal(n: &serde_json::Number) -> (u128, i32) {
    match (n.as_i64(), n.as_u64(), n.as_f64()) {
        (Some(i), _, _) => decimal(&i.to_string()),
        (_, Some(u), _) => decimal(&u.to_string()),
        // An integral float is an integer: `9223372036854775808.0` is 2^63 exactly, like the
        // u64 `9223372036854775808` (an `as i128` conversion is exact below 2^127).
        (_, _, Some(f)) if f.fract() == 0.0 && f.abs() < 1.7e38 => decimal(&(f as i128).to_string()),
        (_, _, Some(f)) => decimal(&format!("{f:e}")),
        _ => decimal(&n.to_string()),
    }
}

/// Where arrays with `uniqueItems` sit inside a field's JSON, for items that lose part of
/// their JSON when parsed (a struct ignores unknown keys): those arrays are checked on the
/// JSON as sent, by [`unique_raw`].
#[doc(hidden)]
pub enum UniquePlan {
    /// Nothing to check here.
    Leaf,
    Array { unique: bool, items: &'static UniquePlan },
    Map { values: &'static UniquePlan },
}

impl UniquePlan {
    /// The first repeated item, as `(path relative to the value, message)`. Values of the
    /// wrong type pass: parsing reports them.
    pub fn check(&self, value: &serde_json::Value) -> Result<(), (String, String)> {
        match (self, value) {
            (UniquePlan::Array { unique, items: plan }, serde_json::Value::Array(items)) => {
                if *unique {
                    let mut seen: HashMap<String, usize> = HashMap::with_capacity(items.len());
                    for (i, item) in items.iter().enumerate() {
                        if let Some(first) = seen.insert({ let mut key = String::new(); write_canonical(item, &mut key); key }, i) {
                            return Err((String::new(), format!("must not contain duplicates: items {first} and {i} are equal")));
                        }
                    }
                }
                if !matches!(plan, UniquePlan::Leaf) {
                    for (i, item) in items.iter().enumerate() {
                        plan.check(item).map_err(|(path, message)| (format!("[{i}]{}", dotted(&path)), message))?;
                    }
                }
                Ok(())
            }
            (UniquePlan::Map { values: plan }, serde_json::Value::Object(map)) => {
                for (key, item) in map {
                    plan.check(item).map_err(|(path, message)| (format!("{key}{}", dotted(&path)), message))?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// A relative path continued after a segment: `[1]` stays, `key` becomes `.key`.
fn dotted(path: &str) -> String {
    if path.is_empty() || path.starts_with('[') { path.to_string() } else { format!(".{path}") }
}

/// Parses a value after checking `plan` on its JSON. The JSON is buffered once, as untagged
/// unions do; errors inside keep their path.
#[doc(hidden)]
pub fn unique_raw<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D, plan: &'static UniquePlan) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    if let Err((path, message)) = plan.check(&value) {
        return Err(serde::de::Error::custom(if path.is_empty() { message } else { nest(&path, &message) }));
    }
    from_value(value)
}

/// Like [`MapOnly`], for structs with `additionalProperties: false`: a key that is neither a
/// field nor one of `.1` (keys the struct accepts and ignores, such as a discriminator it
/// doesn't declare) fails deserialization, with the error located at that key
/// (`body.owner.nickname`). The request is answered `422`, like a value of the wrong type.
#[doc(hidden)]
pub struct Closed<D>(pub D, pub &'static [&'static str]);

macro_rules! closed_forward {
    ($($method:ident),* $(,)?) => {$(
        fn $method<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            self.0.$method(visitor)
        }
    )*};
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for Closed<D> {
    type Error = D::Error;

    closed_forward!(
        deserialize_any, deserialize_bool, deserialize_i8, deserialize_i16, deserialize_i32,
        deserialize_i64, deserialize_i128, deserialize_u8, deserialize_u16, deserialize_u32,
        deserialize_u64, deserialize_u128, deserialize_f32, deserialize_f64, deserialize_char,
        deserialize_str, deserialize_string, deserialize_bytes, deserialize_byte_buf,
        deserialize_option, deserialize_unit, deserialize_seq, deserialize_map,
        deserialize_identifier, deserialize_ignored_any,
    );

    fn deserialize_unit_struct<V: serde::de::Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_unit_struct(name, visitor)
    }
    fn deserialize_newtype_struct<V: serde::de::Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_newtype_struct(name, visitor)
    }
    fn deserialize_tuple<V: serde::de::Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_tuple(len, visitor)
    }
    fn deserialize_tuple_struct<V: serde::de::Visitor<'de>>(self, name: &'static str, len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_tuple_struct(name, len, visitor)
    }
    /// A struct is read as a map only (never an array of its fields), and its keys are
    /// checked against `fields`.
    fn deserialize_struct<V: serde::de::Visitor<'de>>(self, _name: &'static str, fields: &'static [&'static str], visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_map(ClosedVisitor { inner: visitor, fields, extra: self.1 })
    }
    fn deserialize_enum<V: serde::de::Visitor<'de>>(self, name: &'static str, variants: &'static [&'static str], visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_enum(name, variants, visitor)
    }
    fn is_human_readable(&self) -> bool {
        self.0.is_human_readable()
    }
}

struct ClosedVisitor<V> {
    inner: V,
    fields: &'static [&'static str],
    extra: &'static [&'static str],
}

impl<'de, V: serde::de::Visitor<'de>> serde::de::Visitor<'de> for ClosedVisitor<V> {
    type Value = V::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(f)
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<V::Value, A::Error> {
        self.inner.visit_map(ClosedMap { map, fields: self.fields, extra: self.extra, unknown: false })
    }
}

struct ClosedMap<A> {
    map: A,
    fields: &'static [&'static str],
    extra: &'static [&'static str],
    /// The key just read is unknown: its value is rejected instead of skipped.
    unknown: bool,
}

/// A map key, borrowed from the input when possible.
enum Key<'de> {
    Borrowed(&'de str),
    Owned(String),
}

impl<'de> Deserialize<'de> for Key<'de> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct KeyVisitor;
        impl<'de> serde::de::Visitor<'de> for KeyVisitor {
            type Value = Key<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a property name")
            }
            fn visit_borrowed_str<E: serde::de::Error>(self, v: &'de str) -> Result<Key<'de>, E> {
                Ok(Key::Borrowed(v))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Key<'de>, E> {
                Ok(Key::Owned(v.to_string()))
            }
            fn visit_string<E: serde::de::Error>(self, v: String) -> Result<Key<'de>, E> {
                Ok(Key::Owned(v))
            }
        }
        d.deserialize_str(KeyVisitor)
    }
}

/// Fails as soon as it is asked to read a value: read in place of an unknown key's value, so
/// path-tracking deserializers report the error at that key.
struct Reject(&'static [&'static str]);

enum Never {}

impl<'de> serde::de::DeserializeSeed<'de> for Reject {
    type Value = Never;

    fn deserialize<D: Deserializer<'de>>(self, _: D) -> Result<Never, D::Error> {
        const SHOWN: usize = 12;
        let mut known = self.0.iter().take(SHOWN).map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", ");
        if self.0.len() > SHOWN {
            known.push_str(&format!(" and {} more", self.0.len() - SHOWN));
        }
        Err(serde::de::Error::custom(if self.0.is_empty() {
            "unknown property: this object takes none".to_string()
        } else {
            format!("unknown property; expected one of {known}")
        }))
    }
}

impl<'de, A: serde::de::MapAccess<'de>> serde::de::MapAccess<'de> for ClosedMap<A> {
    type Error = A::Error;

    fn next_key_seed<K: serde::de::DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        use serde::de::IntoDeserializer;
        let Some(key) = self.map.next_key::<Key<'de>>()? else {
            return Ok(None);
        };
        let name = match &key {
            Key::Borrowed(s) => *s,
            Key::Owned(s) => s.as_str(),
        };
        self.unknown = !self.fields.contains(&name) && !self.extra.contains(&name);
        match key {
            Key::Borrowed(s) => seed.deserialize(serde::de::value::BorrowedStrDeserializer::new(s)),
            Key::Owned(s) => seed.deserialize(s.into_deserializer()),
        }
        .map(Some)
    }

    fn next_value_seed<T: serde::de::DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, A::Error> {
        if self.unknown {
            return self.map.next_value_seed(Reject(self.fields)).map(|never| match never {});
        }
        self.map.next_value_seed(seed)
    }

    fn size_hint(&self) -> Option<usize> {
        self.map.size_hint()
    }
}

// ------------------------------------------------------------------------------ serde

/// For required-but-nullable fields: `null` is accepted, a missing field is an error.
/// (Without `deserialize_with`, serde would quietly turn a missing field into `None`.)
#[doc(hidden)]
pub fn required_nullable<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d)
}

/// For optional fields that are not nullable: absent -> `None`, a value -> `Some(v)`, and
/// `null` is an error. (Plain serde would quietly read `null` as absent.)
#[doc(hidden)]
pub fn non_null<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

/// An optional, nullable field: the key can be missing, `null`, or a value, and the three
/// mean different things (in a JSON merge-patch body, `null` clears and a missing key keeps).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Presence<T> {
    /// The key wasn't sent.
    Absent,
    /// The key was sent as `null`.
    Null,
    /// The key was sent with a value.
    Value(T),
}

// Written out so `Presence<T>` is `Default` for every `T` (a derive would require
// `T: Default`).
#[allow(clippy::derivable_impls)]
impl<T> Default for Presence<T> {
    fn default() -> Self {
        Presence::Absent
    }
}

impl<T> Presence<T> {
    pub fn is_absent(&self) -> bool {
        matches!(self, Presence::Absent)
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Presence::Null)
    }

    /// The value, if one was sent.
    pub fn value(&self) -> Option<&T> {
        match self {
            Presence::Value(v) => Some(v),
            _ => None,
        }
    }

    /// The value, if one was sent; `null` and a missing key are both `None`.
    pub fn into_value(self) -> Option<T> {
        match self {
            Presence::Value(v) => Some(v),
            _ => None,
        }
    }

    /// Applies this merge-patch field to a stored optional field, as JSON merge-patch does: a
    /// value replaces it, `null` removes it (the key disappears), a missing key keeps it.
    pub fn merge(self, target: &mut Presence<T>) {
        match self {
            Presence::Absent => {}
            Presence::Null => *target = Presence::Absent,
            Presence::Value(v) => *target = Presence::Value(v),
        }
    }

    /// Applies the field to `target` as JSON merge-patch does: a value replaces it, `null`
    /// clears it, and a missing key leaves it alone.
    pub fn patch(self, target: &mut Option<T>) {
        match self {
            Presence::Absent => {}
            Presence::Null => *target = None,
            Presence::Value(v) => *target = Some(v),
        }
    }
}

impl<T: Serialize> Serialize for Presence<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Presence::Value(v) => v.serialize(s),
            // `Absent` is skipped by the field's `skip_serializing_if`.
            _ => s.serialize_none(),
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Presence<T> {
    /// Only called when the key is present (a missing key is `Default`): `null` or a value.
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Option::<T>::deserialize(d)?.map_or(Presence::Null, Presence::Value))
    }
}

impl<T: Validate> Validate for Presence<T> {
    fn validate_at(&self, path: &Path<'_>, errors: &mut Vec<ValidationError>) {
        if let Presence::Value(v) = self {
            v.validate_at(path, errors);
        }
    }
}

#[doc(hidden)]
pub fn expect_const<'de, D: Deserializer<'de>>(d: D, expected: &'static str) -> Result<(), D::Error> {
    let found = std::borrow::Cow::<str>::deserialize(d)?;
    if found == expected {
        Ok(())
    } else {
        Err(serde::de::Error::custom(format_args!("expected \"{expected}\", found \"{found}\"")))
    }
}

/// Serializes a union variant whose struct does not carry the tag field itself.
#[doc(hidden)]
pub fn serialize_tagged<S: Serializer, T: Serialize>(s: S, tag: &str, value: &str, inner: &T) -> Result<S::Ok, S::Error> {
    let mut json = serde_json::to_value(inner).map_err(serde::ser::Error::custom)?;
    if let serde_json::Value::Object(map) = &mut json {
        map.insert(tag.to_string(), serde_json::Value::String(value.to_string()));
    }
    json.serialize(s)
}

/// Untagged unions decode each variant from a buffered value, so a union nested inside a
/// union is decoded again for every outer attempt. Trying *every* variant (to find one that
/// also validates) is therefore limited to the outermost levels; deeper ones take the first
/// variant that parses, as serde does. This bounds the extra work for crafted, deeply nested
/// bodies to a small constant factor instead of 2^depth.
const MAX_EXPLORE_DEPTH: u32 = 3;

/// Each nested untagged union buffers its part of the request, so decoding costs about
/// nesting depth x body size. Deeper values are rejected to keep that bounded.
#[doc(hidden)]
pub const MAX_UNION_NESTING: u32 = 32;

/// Work allowed while decoding one outermost untagged union, in JSON nodes, per node of the
/// value itself (plus a constant for small values). Each nested union buffers its part of
/// the value again, and failing subtrees make parents retry other variants; this keeps the
/// total close to linear. A value that needs more is rejected as a whole, at once.
#[doc(hidden)]
pub const UNION_WORK_PER_NODE: u64 = 8;
const UNION_WORK_BASE: u64 = 10_000;

thread_local! {
    static UNION_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static UNION_WORK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static UNION_LIMIT: std::cell::Cell<u64> = const { std::cell::Cell::new(u64::MAX) };
    static UNION_ABORTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The number of JSON values in `value`, counting itself.
fn count_nodes(value: &serde_json::Value) -> u64 {
    let mut stack = vec![value];
    let mut n = 0;
    while let Some(v) = stack.pop() {
        n += 1;
        match v {
            serde_json::Value::Array(items) => stack.extend(items),
            serde_json::Value::Object(map) => stack.extend(map.values()),
            _ => {}
        }
    }
    n
}

/// Adds `amount` to the work spent; false (and the value aborted) once over the limit.
fn spend(amount: u64) -> bool {
    let spent = UNION_WORK.with(|w| {
        let n = w.get().saturating_add(amount);
        w.set(n);
        n
    });
    if spent > UNION_LIMIT.with(|l| l.get()) {
        UNION_ABORTED.with(|a| a.set(true));
        return false;
    }
    true
}

/// Wraps a deserializer so a struct only accepts a JSON object. serde's derived `Deserialize`
/// for a struct also accepts an array of its fields in order (`["Rex", 3]` for `{name, age}`),
/// which JSON Schema doesn't allow; generated structs deserialize through this instead.
#[doc(hidden)]
pub struct MapOnly<D>(pub D);

/// `minProperties`, `maxProperties` and `dependentRequired` of a struct.
#[doc(hidden)]
pub struct KeyRules {
    pub min: Option<u64>,
    pub max: Option<u64>,
    pub dependent: &'static [(&'static str, &'static [&'static str])],
}

/// Reads a struct through `D` (`MapOnly` or `Closed`), checking `KeyRules` against the keys
/// sent, unknown ones included. Off while a generated client decodes a response.
#[doc(hidden)]
pub struct Counted<D>(pub D, pub &'static KeyRules);

struct CountedVisitor<V> {
    inner: V,
    rules: &'static KeyRules,
}

struct CountedMap<'k, A> {
    inner: A,
    keys: &'k mut Vec<String>,
}

struct KeySeed<'k, S> {
    seed: S,
    keys: &'k mut Vec<String>,
}

impl<'de, S: serde::de::DeserializeSeed<'de>> serde::de::DeserializeSeed<'de> for KeySeed<'_, S> {
    type Value = S::Value;
    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<S::Value, D::Error> {
        let key = String::deserialize(d)?;
        self.keys.push(key.clone());
        self.seed.deserialize(serde::de::IntoDeserializer::<D::Error>::into_deserializer(key))
    }
}

impl<'de, A: serde::de::MapAccess<'de>> serde::de::MapAccess<'de> for CountedMap<'_, A> {
    type Error = A::Error;
    fn next_key_seed<K: serde::de::DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, A::Error> {
        self.inner.next_key_seed(KeySeed { seed, keys: self.keys })
    }
    fn next_value_seed<V: serde::de::DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, A::Error> {
        self.inner.next_value_seed(seed)
    }
    fn size_hint(&self) -> Option<usize> {
        self.inner.size_hint()
    }
}

impl<'de, V: serde::de::Visitor<'de>> serde::de::Visitor<'de> for CountedVisitor<V> {
    type Value = V::Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.inner.expecting(f)
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<V::Value, A::Error> {
        let mut keys = Vec::new();
        let value = self.inner.visit_map(CountedMap { inner: map, keys: &mut keys })?;
        if UnionScope::lenient() {
            return Ok(value);
        }
        let n = keys.len() as u64;
        if let Some(min) = self.rules.min.filter(|min| n < *min) {
            return Err(serde::de::Error::custom(format_args!("must have at least {}", properties(min))));
        }
        if let Some(max) = self.rules.max.filter(|max| n > *max) {
            return Err(serde::de::Error::custom(format_args!("must have at most {}", properties(max))));
        }
        for (key, required) in self.rules.dependent {
            if keys.iter().any(|k| k == key)
                && let Some(missing) = required.iter().find(|r| !keys.iter().any(|k| k == *r))
            {
                return Err(serde::de::Error::custom(format_args!("missing field `{missing}`, required when `{key}` is present")));
            }
        }
        Ok(value)
    }
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for Counted<D> {
    type Error = D::Error;

    fn deserialize_any<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_any(visitor)
    }
    fn deserialize_map<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_map(CountedVisitor { inner: visitor, rules: self.1 })
    }
    fn deserialize_struct<V: serde::de::Visitor<'de>>(self, name: &'static str, fields: &'static [&'static str], visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_struct(name, fields, CountedVisitor { inner: visitor, rules: self.1 })
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct enum identifier ignored_any
    }
}

macro_rules! forward {
    ($($method:ident),* $(,)?) => {$(
        fn $method<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            self.0.$method(visitor)
        }
    )*};
}

impl<'de, D: Deserializer<'de>> Deserializer<'de> for MapOnly<D> {
    type Error = D::Error;

    forward!(
        deserialize_any, deserialize_bool, deserialize_i8, deserialize_i16, deserialize_i32,
        deserialize_i64, deserialize_i128, deserialize_u8, deserialize_u16, deserialize_u32,
        deserialize_u64, deserialize_u128, deserialize_f32, deserialize_f64, deserialize_char,
        deserialize_str, deserialize_string, deserialize_bytes, deserialize_byte_buf,
        deserialize_option, deserialize_unit, deserialize_seq, deserialize_map,
        deserialize_identifier, deserialize_ignored_any,
    );

    fn deserialize_unit_struct<V: serde::de::Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_unit_struct(name, visitor)
    }
    fn deserialize_newtype_struct<V: serde::de::Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_newtype_struct(name, visitor)
    }
    fn deserialize_tuple<V: serde::de::Visitor<'de>>(self, len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_tuple(len, visitor)
    }
    fn deserialize_tuple_struct<V: serde::de::Visitor<'de>>(self, name: &'static str, len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_tuple_struct(name, len, visitor)
    }
    /// The point of the wrapper: a struct is read as a map only.
    fn deserialize_struct<V: serde::de::Visitor<'de>>(self, _name: &'static str, _fields: &'static [&'static str], visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_map(visitor)
    }
    fn deserialize_enum<V: serde::de::Visitor<'de>>(self, name: &'static str, variants: &'static [&'static str], visitor: V) -> Result<V::Value, Self::Error> {
        self.0.deserialize_enum(name, variants, visitor)
    }
    fn is_human_readable(&self) -> bool {
        self.0.is_human_readable()
    }
}

/// Marks entry into an untagged union's decoding; the depth is restored on drop.
#[doc(hidden)]
pub struct UnionScope {
    explore: bool,
    too_deep: bool,
    outermost: bool,
}

thread_local! {
    static UNION_LENIENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static UNION_EXCLUSIVE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Marks an exclusive union (`oneOf`) being decoded; see [`UnionScope::under_exclusive`].
#[doc(hidden)]
pub struct ExclusiveScope;

impl Drop for ExclusiveScope {
    fn drop(&mut self) {
        UNION_EXCLUSIVE.with(|e| e.set(e.get().saturating_sub(1)));
    }
}

/// Runs `f` with `oneOf` exclusivity off: a value two variants accept takes the first. Generated
/// clients decode responses this way, so a server's ambiguous answer still decodes.
#[doc(hidden)]
pub fn lenient_unions<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            UNION_LENIENT.with(|l| l.set(self.0));
        }
    }
    let _restore = Restore(UNION_LENIENT.with(|l| l.replace(true)));
    f()
}

impl UnionScope {
    /// Whether `oneOf` exclusivity is off (see [`lenient_unions`]).
    pub fn lenient() -> bool {
        UNION_LENIENT.with(|l| l.get())
    }

    /// Enters an exclusive union: until the guard drops, nested unions validate every
    /// candidate at any depth, since each match counts.
    pub fn exclusive() -> ExclusiveScope {
        UNION_EXCLUSIVE.with(|e| e.set(e.get() + 1));
        ExclusiveScope
    }

    /// Whether an exclusive union is being decoded around this one.
    pub fn under_exclusive() -> bool {
        UNION_EXCLUSIVE.with(|e| e.get() > 0)
    }

    pub fn enter() -> Self {
        let depth = UNION_DEPTH.with(|d| {
            let depth = d.get();
            d.set(depth + 1);
            depth
        });
        if depth == 0 {
            UNION_WORK.with(|w| w.set(0));
            UNION_LIMIT.with(|l| l.set(u64::MAX));
            UNION_ABORTED.with(|a| a.set(false));
        }
        let too_deep = depth >= MAX_UNION_NESTING;
        if too_deep {
            UNION_ABORTED.with(|a| a.set(true));
        }
        UnionScope { explore: depth < MAX_EXPLORE_DEPTH, too_deep, outermost: depth == 0 }
    }

    /// Records the value this union just buffered. The outermost union's value sets the work
    /// limit; nested ones spend from it. False once the value is too expensive to decode.
    pub fn buffered(&self, value: &serde_json::Value) -> bool {
        if UNION_ABORTED.with(|a| a.get()) {
            return false;
        }
        let nodes = count_nodes(value);
        if self.outermost {
            UNION_LIMIT.with(|l| l.set(nodes.saturating_mul(UNION_WORK_PER_NODE).saturating_add(UNION_WORK_BASE)));
        }
        spend(nodes)
    }

    /// Whether this union is nested deeper than [`MAX_UNION_NESTING`].
    pub fn too_deep(&self) -> bool {
        self.too_deep
    }

    /// Whether decoding may try another variant: false once the value was found too deep or
    /// too expensive anywhere in it, so no enclosing union retries the same subtree.
    pub fn attempt(&self) -> bool {
        !UNION_ABORTED.with(|a| a.get()) && spend(1)
    }

    /// Whether decoding gave up on this value (too deep or too expensive).
    pub fn aborted(&self) -> bool {
        UNION_ABORTED.with(|a| a.get())
    }

    /// Whether to keep looking for a variant that validates after one has parsed.
    pub fn explore(&self) -> bool {
        self.explore
    }
}

impl Drop for UnionScope {
    fn drop(&mut self) {
        UNION_DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

// ------------------------------------------------------------------------------ text

/// A value that is a string on the wire (strings, string enums), read from text such as a
/// parameter or header: the error describes the problem with `raw`.
#[doc(hidden)]
pub fn text_string<T: DeserializeOwned>(raw: &str) -> Result<T, String> {
    serde_json::from_value(serde_json::Value::String(raw.to_string())).map_err(|e| readable(&e))
}

/// A scalar read as JSON, as `parse_scalar` reads parameters and object properties do: the
/// message describes the problem with `raw`.
#[doc(hidden)]
pub fn scalar<T: DeserializeOwned>(raw: &str) -> Result<T, String> {
    // serde_json turns an out-of-range float (`1e39` as `f32`) into infinity: refuse it.
    let float = matches!(std::any::type_name::<T>(), "f32" | "f64");
    if float {
        let finite = match raw.trim().parse::<f64>() {
            Ok(v) if std::any::type_name::<T>() == "f32" => (v as f32).is_finite(),
            Ok(v) => v.is_finite(),
            Err(_) => true, // reported as "expected a number" below
        };
        if !finite {
            return Err(format!("`{raw}` is out of range"));
        }
    }
    serde_json::from_str(raw).map_err(|e| {
        let expected = match std::any::type_name::<T>() {
            "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64" => "an integer".to_string(),
            "f32" | "f64" => "a number".to_string(),
            "bool" => "`true` or `false`".to_string(),
            _ => readable(&e),
        };
        format!("expected {expected}, got `{raw}`")
    })
}

/// serde_json messages end in " at line 1 column 7", which means nothing to an API client.
fn without_position(e: &serde_json::Error) -> String {
    let message = e.to_string();
    match message.rfind(" at line ") {
        Some(i) => message[..i].to_string(),
        None => message,
    }
}

/// Marks an error message that carries the path where it happened inside a union, so the
/// outer path can be joined to it. Never shown to clients as is.
///
/// Encoded as `\u{1}{byte length of path}:{path}{message}`: length-prefixed, so paths may
/// contain any character (map keys such as `"a: b"` included).
const NESTED: char = '\u{1}';

fn nest(path: &str, message: &str) -> String {
    format!("{NESTED}{}:{path}{message}", path.len())
}

/// Splits a [`nest`]ed message into its path and message.
fn split_nested(message: &str) -> (Option<&str>, &str) {
    let parsed = message.strip_prefix(NESTED).and_then(|rest| {
        let (len, rest) = rest.split_once(':')?;
        let len: usize = len.parse().ok()?;
        (rest.is_char_boundary(len) && len <= rest.len()).then(|| rest.split_at(len))
    });
    match parsed {
        Some((path, message)) => (Some(path), message),
        None => (None, message),
    }
}

/// A serde_json error as a client-facing message: no parser positions, and a nested union
/// path (if any) spelled out as `path: message`.
fn readable(e: &serde_json::Error) -> String {
    let message = without_position(e);
    match split_nested(&message) {
        (Some(path), inner) => format!("{path}: {inner}"),
        (None, inner) => inner.to_string(),
    }
}

/// `outer` and `inner` are serde_path_to_error paths (`.` is the root).
fn join_paths(outer: &str, inner: Option<&str>) -> String {
    match (outer, inner) {
        (".", None) => ".".into(),
        (".", Some(inner)) => inner.into(),
        (outer, None) => outer.into(),
        (outer, Some(inner)) if inner.starts_with('[') => format!("{outer}{inner}"),
        (outer, Some(inner)) => format!("{outer}.{inner}"),
    }
}

/// Deserializes a buffered union variant, keeping the path of any error inside it.
#[doc(hidden)]
pub fn from_value<T: DeserializeOwned, E: serde::de::Error>(value: serde_json::Value) -> Result<T, E> {
    serde_path_to_error::deserialize(value).map_err(|e| {
        let message = e.inner().to_string();
        let (inner, message) = split_nested(&message);
        let path = join_paths(&e.path().to_string(), inner);
        if path == "." {
            E::custom(message)
        } else {
            E::custom(nest(&path, message))
        }
    })
}
