//! Typed formats (`crabspec generate --format-types`): string formats held as Rust types.
//!
//! Lowering picks the type (see `FormatTypes::typed`); this module keeps it only where it
//! can hold everything the spec checks, finds which types the API uses, and writes
//! `formats.rs`, which implements `rt::FormatType` for the third-party ones.

use std::collections::BTreeSet;

use crate::ir::*;

/// A typed format holds a value, not the text that was sent: where a use adds a length, a
/// pattern or another format to it, it stays a `String`, and those are checked as usual.
pub fn keep_constrained_as_strings(api: &mut Api) {
    fn fix(ty: &Ty, c: &Constraints, models: &Models, depth: usize) -> Option<Ty> {
        if depth > 16 {
            return None;
        }
        match ty {
            Ty::Format(format) => {
                let text_checks = c.min_length.is_some()
                    || c.max_length.is_some()
                    || !c.patterns.is_empty()
                    || c.formats.iter().any(|f| *f != format.format());
                text_checks.then_some(Ty::String)
            }
            Ty::Nullable(inner) => Some(Ty::Nullable(Box::new(fix(inner, c, models, depth + 1)?))),
            Ty::Vec(inner) | Ty::Map(inner) => {
                let items = c.items.as_deref().cloned().unwrap_or_default();
                let inner = fix(inner, &items, models, depth + 1)?;
                Some(match ty {
                    Ty::Vec(_) => Ty::Vec(Box::new(inner)),
                    _ => Ty::Map(Box::new(inner)),
                })
            }
            // An alias is expanded at this use only.
            Ty::Named(name) => match models.get(name).map(|m| &m.kind) {
                Some(ModelKind::Alias(inner)) => fix(inner, c, models, depth + 1),
                _ => None,
            },
            _ => None,
        }
    }
    let models = api.models.clone();
    for model in api.models.values_mut() {
        match &mut model.kind {
            ModelKind::Struct {
                fields,
                additional,
                additional_constraints,
                ..
            } => {
                for f in fields.iter_mut() {
                    if let Some(ty) = fix(&f.ty, &f.constraints, &models, 0) {
                        f.ty = ty;
                    }
                }
                if let Some(ty) = additional
                    && let Some(fixed) = fix(ty, additional_constraints, &models, 0)
                {
                    *ty = fixed;
                }
            }
            ModelKind::Untagged { variants, .. } => {
                for v in variants.iter_mut() {
                    if let Some(ty) = fix(&v.ty, &v.constraints, &models, 0) {
                        v.ty = ty;
                    }
                }
            }
            _ => {}
        }
    }
    for op in &mut api.operations {
        for p in &mut op.params {
            if let Some(ty) = fix(&p.ty, &p.constraints, &models, 0) {
                p.ty = ty;
            }
        }
        if let Some(RequestBody {
            kind: BodyKind::Json(ty),
            constraints,
            ..
        }) = &mut op.body
            && let Some(fixed) = fix(ty, constraints, &models, 0)
        {
            *ty = fixed;
        }
    }
}

/// Every typed format the generated code names.
pub fn used(api: &Api) -> BTreeSet<TypedFormat> {
    fn walk(ty: &Ty, out: &mut BTreeSet<TypedFormat>) {
        match ty {
            Ty::Format(format) => {
                out.insert(*format);
            }
            Ty::Vec(inner) | Ty::Map(inner) | Ty::Nullable(inner) => walk(inner, out),
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    for model in api.models.values() {
        match &model.kind {
            ModelKind::Struct {
                fields, additional, ..
            } => {
                fields.iter().for_each(|f| walk(&f.ty, &mut out));
                if let Some(ty) = additional {
                    walk(ty, &mut out);
                }
            }
            ModelKind::Untagged { variants, .. } => {
                variants.iter().for_each(|v| walk(&v.ty, &mut out))
            }
            ModelKind::Alias(ty) | ModelKind::Newtype(ty) => walk(ty, &mut out),
            _ => {}
        }
    }
    for op in &api.operations {
        op.params.iter().for_each(|p| walk(&p.ty, &mut out));
        if let Some(RequestBody {
            kind: BodyKind::Json(ty),
            ..
        }) = &op.body
        {
            walk(ty, &mut out);
        }
        for r in &op.responses {
            if let Some(BodyKind::Json(ty)) = &r.body {
                walk(ty, &mut out);
            }
            r.headers.iter().for_each(|h| walk(&h.ty, &mut out));
        }
    }
    out
}

/// The `Cargo.toml` lines for the crates the typed formats in `used` come from.
pub fn dependencies(used: &BTreeSet<TypedFormat>) -> Vec<&'static str> {
    let mut lines: Vec<&'static str> = used
        .iter()
        .filter_map(|f| f.dependency().map(|(_, line)| line))
        .collect();
    lines.dedup();
    lines
}

/// `formats.rs`: `rt::FormatType` for the third-party types in `used`. `None` when every
/// type used is std's (those are implemented in `rt`).
pub fn formats_file(used: &BTreeSet<TypedFormat>, arg: &str) -> Option<String> {
    let impls: Vec<&str> = used.iter().filter_map(|f| impl_text(*f)).collect();
    if impls.is_empty() {
        return None;
    }
    let deps = dependencies(used)
        .iter()
        .map(|line| format!("//! {line}\n"))
        .collect::<String>();
    Some(format!(
        "//! `rt::FormatType` for the types chosen with `--format-types {arg}`. Values are read and\n\
         //! written by crabspec's own format checks (see `rt/formats.rs`), not by the crates' serde\n\
         //! impls, so no serde feature is needed. The dependencies, in your Cargo.toml:\n\
         //!\n\
         {deps}\n\
         use super::rt;\n\n{}",
        impls.join("\n")
    ))
}

fn impl_text(format: TypedFormat) -> Option<&'static str> {
    Some(match format {
        TypedFormat::ChronoDateTime => CHRONO_DATE_TIME,
        TypedFormat::ChronoDate => CHRONO_DATE,
        TypedFormat::TimeDateTime => TIME_DATE_TIME,
        TypedFormat::TimeDate => TIME_DATE,
        TypedFormat::Uuid => UUID,
        TypedFormat::Ipv4 | TypedFormat::Ipv6 | TypedFormat::Bytes => return None,
    })
}

const CHRONO_DATE_TIME: &str = r#"/// `date-time`. The offset is kept as sent; written with `Z` for UTC, and a fraction of 3, 6
/// or 9 digits when there is one.
impl rt::FormatType for ::chrono::DateTime<::chrono::FixedOffset> {
    const FORMAT: rt::Format = rt::Format::DateTime;

    fn from_checked(text: &str) -> Option<Self> {
        let ((year, month, day), t) = rt::date_time_parts(text)?;
        // chrono holds a leap second as the 59th second's second billion nanoseconds.
        let (second, nanosecond) = match t.second {
            60 => (59, 1_000_000_000 + t.nanosecond),
            s => (u32::from(s), t.nanosecond),
        };
        let local = ::chrono::NaiveDate::from_ymd_opt(year, month.into(), day.into())?
            .and_hms_nano_opt(t.hour.into(), t.minute.into(), second, nanosecond)?;
        let offset = ::chrono::FixedOffset::east_opt(t.offset_minutes * 60)?;
        local.and_local_timezone(offset).single()
    }

    fn write(&self, out: &mut dyn std::fmt::Write) -> std::fmt::Result {
        use ::chrono::{Datelike, Timelike};
        let local = self.naive_local();
        let (second, nanosecond) = match local.nanosecond() {
            n if n >= 1_000_000_000 => (60, n - 1_000_000_000),
            n => (local.second() as u8, n),
        };
        let time = rt::TimeParts {
            hour: local.hour() as u8,
            minute: local.minute() as u8,
            second,
            nanosecond,
            offset_minutes: self.offset().local_minus_utc() / 60,
        };
        rt::write_date_time(out, (local.year(), local.month() as u8, local.day() as u8), time)
    }
}
"#;

const CHRONO_DATE: &str = r#"/// `date`.
impl rt::FormatType for ::chrono::NaiveDate {
    const FORMAT: rt::Format = rt::Format::Date;

    fn from_checked(text: &str) -> Option<Self> {
        let (year, month, day) = rt::date_parts(text)?;
        ::chrono::NaiveDate::from_ymd_opt(year, month.into(), day.into())
    }

    fn write(&self, out: &mut dyn std::fmt::Write) -> std::fmt::Result {
        use ::chrono::Datelike;
        write!(out, "{:04}-{:02}-{:02}", self.year(), self.month(), self.day())
    }
}
"#;

const TIME_DATE_TIME: &str = r#"/// `date-time`. The offset is kept as sent; written with `Z` for UTC, and a fraction of 3, 6
/// or 9 digits when there is one. `time` has no leap seconds: `23:59:60` is read as
/// `23:59:59.999999999`.
impl rt::FormatType for ::time::OffsetDateTime {
    const FORMAT: rt::Format = rt::Format::DateTime;

    fn from_checked(text: &str) -> Option<Self> {
        let ((year, month, day), t) = rt::date_time_parts(text)?;
        let (second, nanosecond) = match t.second {
            60 => (59, 999_999_999),
            s => (s, t.nanosecond),
        };
        let date = ::time::Date::from_calendar_date(year, ::time::Month::try_from(month).ok()?, day).ok()?;
        let time = ::time::Time::from_hms_nano(t.hour, t.minute, second, nanosecond).ok()?;
        let offset = ::time::UtcOffset::from_whole_seconds(t.offset_minutes * 60).ok()?;
        Some(::time::PrimitiveDateTime::new(date, time).assume_offset(offset))
    }

    fn write(&self, out: &mut dyn std::fmt::Write) -> std::fmt::Result {
        let time = rt::TimeParts {
            hour: self.hour(),
            minute: self.minute(),
            second: self.second(),
            nanosecond: self.nanosecond(),
            offset_minutes: self.offset().whole_seconds() / 60,
        };
        rt::write_date_time(out, (self.year(), u8::from(self.month()), self.day()), time)
    }
}
"#;

const TIME_DATE: &str = r#"/// `date`.
impl rt::FormatType for ::time::Date {
    const FORMAT: rt::Format = rt::Format::Date;

    fn from_checked(text: &str) -> Option<Self> {
        let (year, month, day) = rt::date_parts(text)?;
        ::time::Date::from_calendar_date(year, ::time::Month::try_from(month).ok()?, day).ok()
    }

    fn write(&self, out: &mut dyn std::fmt::Write) -> std::fmt::Result {
        write!(out, "{:04}-{:02}-{:02}", self.year(), u8::from(self.month()), self.day())
    }
}
"#;

const UUID: &str = r#"/// `uuid`. Written in lowercase.
impl rt::FormatType for ::uuid::Uuid {
    const FORMAT: rt::Format = rt::Format::Uuid;

    fn from_checked(text: &str) -> Option<Self> {
        ::uuid::Uuid::parse_str(text).ok()
    }

    fn write(&self, out: &mut dyn std::fmt::Write) -> std::fmt::Result {
        write!(out, "{}", self.hyphenated())
    }
}
"#;

#[cfg(test)]
mod tests {
    use crate::ir::*;
    use crate::rt_formats as f;

    #[test]
    fn format_types_parse_and_print_canonically() {
        let t = FormatTypes::parse("bytes, uuid,chrono,ip").unwrap();
        assert_eq!(t.to_arg(), "chrono,uuid,ip,bytes");
        assert_eq!(FormatTypes::parse("").unwrap(), FormatTypes::default());
        assert!(FormatTypes::parse("chrono,time").is_err());
        assert!(FormatTypes::parse("jiff").is_err());
        assert_eq!(
            t.typed("time"),
            None,
            "no crate has a time of day with an offset"
        );
        assert_eq!(t.typed("date"), Some(TypedFormat::ChronoDate));
        assert_eq!(FormatTypes::default().typed("uuid"), None);
    }

    #[test]
    fn emails() {
        for ok in [
            "joe.bloggs@example.com",
            "te~st@example.com",
            "\"joe bloggs\"@example.com",
            "\"joe..bloggs\"@example.com",
            "\"joe@bloggs\"@example.com",
            "joe.bloggs@[127.0.0.1]",
            "joe.bloggs@[IPv6:::1]",
            "user+tag@localhost",
        ] {
            assert!(f::is_email(ok), "{ok}");
        }
        for bad in [
            "2962",
            "test..2962@example.com",
            ".test@example.com",
            "test.@example.com",
            "joe.bloggs@[127.0.0.300]",
            "joe.bloggs@invalid=domain.com",
            "@example.com",
            "a@",
            "\"unterminated@example.com",
            "jöe@example.com",
        ] {
            assert!(!f::is_email(bad), "{bad}");
        }
        assert!(!f::is_email(&format!("{}@example.com", "a".repeat(65))));
    }

    #[test]
    fn hostnames() {
        for ok in [
            "www.example.com",
            "a",
            "xn--4gbwdl.xn--wgbh1c",
            "1host",
            "a-b",
            &"a".repeat(63),
        ] {
            assert!(f::is_hostname(ok), "{ok}");
        }
        for bad in [
            "",
            ".",
            "a.",
            ".a",
            "-a",
            "a-",
            "a_b",
            "a..b",
            "a b",
            &"a".repeat(64),
        ] {
            assert!(!f::is_hostname(bad), "{bad}");
        }
        let long = ["a".repeat(63).as_str(); 4].join(".");
        assert!(!f::is_hostname(&long), "254 characters");
    }

    #[test]
    fn uris() {
        for ok in [
            "http://foo.bar/?baz=qux#quux",
            "http://foo.com/blah_(wikipedia)_blah#cite-1",
            "http://foo.bar/?q=Test%20URL-encoded%20stuff",
            "http://xn--nw2a.xn--j6w193g/",
            "http://-.~_!$&'()*+,;=:%40:80%2f::::::@example.com",
            "http://223.255.255.254",
            "ftp://ftp.is.co.za/rfc/rfc1808.txt",
            "http://www.ietf.org/rfc/rfc2396.txt",
            "ldap://[2001:db8::7]/c=GB?objectClass?one",
            "mailto:John.Doe@example.com",
            "news:comp.infosystems.www.servers.unix",
            "tel:+1-816-555-1212",
            "urn:oasis:names:specification:docbook:dtd:xml:4.1.2",
            "file:///etc/hosts",
            "http://[v1.fe80::a+en1]/",
        ] {
            assert!(f::is_uri(ok), "{ok}");
        }
        for bad in [
            "//foo.bar/?baz=qux#quux",
            "/abc",
            "\\\\WINDOWS\\fileshare",
            "abc",
            "http:// shouldfail.com",
            ":// should fail",
            "bar,baz:foo",
            "http://example.com/a#b#c",
            "http://example.com:8o/",
            "http://[2001:db8::7/",
            "http://ex[ample].com/",
            "http://example.com/%2",
            "https://例え.jp/",
        ] {
            assert!(!f::is_uri(bad), "{bad}");
        }
    }

    #[test]
    fn ip_addresses() {
        assert!(f::is_ipv4("192.168.0.1") && f::is_ipv4("0.0.0.0"));
        for bad in [
            "256.0.0.1",
            "1.2.3",
            "01.2.3.4",
            " 1.2.3.4",
            "1.2.3.4\n",
            "0x7f.0.0.1",
        ] {
            assert!(!f::is_ipv4(bad), "{bad}");
        }
        assert!(f::is_ipv6("::1") && f::is_ipv6("::ffff:192.0.2.1") && f::is_ipv6("2001:DB8::1"));
        for bad in [
            "12345::",
            "1::2::3",
            "fe80::1%eth0",
            "::ffff:01.2.3.4",
            ":::",
        ] {
            assert!(!f::is_ipv6(bad), "{bad}");
        }
    }

    #[test]
    fn base64_round_trips() {
        for (text, bytes) in [
            ("", &b""[..]),
            ("Zg==", b"f"),
            ("Zm8=", b"fo"),
            ("Zm9v", b"foo"),
            ("Zm9vYg==", b"foob"),
            ("+/+/", &[0xfb, 0xff, 0xbf]),
        ] {
            assert_eq!(f::base64_decode(text).as_deref(), Some(bytes), "{text}");
            let mut out = String::new();
            f::base64_encode(bytes, &mut out).unwrap();
            assert_eq!(out, text);
        }
        for bad in [
            "Zg", "Zg=", "Z===", "====", "Zm9v\n", "Zm-v", "Zm9v=", "Z=g=", "Zh==", "Zm9=",
        ] {
            assert!(!f::is_base64(bad), "{bad}");
        }
    }

    #[test]
    fn date_times_take_apart_and_write_back() {
        let (date, time) = f::date_time_parts("2026-12-05t13:02:00.1234567891-05:30").unwrap();
        assert_eq!(date, (2026, 12, 5));
        assert_eq!((time.nanosecond, time.offset_minutes), (123_456_789, -330));
        let mut out = String::new();
        f::write_date_time(&mut out, date, time).unwrap();
        assert_eq!(out, "2026-12-05T13:02:00.123456789-05:30");
        let (date, time) = f::date_time_parts("2026-12-05T13:02:00.5+00:00").unwrap();
        let mut out = String::new();
        f::write_date_time(&mut out, date, time).unwrap();
        assert_eq!(out, "2026-12-05T13:02:00.500Z");
        assert!(f::date_time_parts("2026-12-05T23:59:60Z").is_some());
        assert!(f::date_time_parts("2026-12-05T22:59:60Z").is_none());
        assert!(f::date_time_parts("2026-12-05T13:02:00.Z").is_none());
    }

    fn lower(yaml: &str, types: &str) -> Api {
        crate::lower_with(
            &crate::spec::load(yaml).unwrap(),
            FormatTypes::parse(types).unwrap(),
        )
    }

    fn field<'a>(api: &'a Api, model: &str, name: &str) -> &'a Field {
        let ModelKind::Struct { fields, .. } = &api.models[model].kind else {
            panic!("{model} is not a struct");
        };
        fields.iter().find(|f| f.wire == name).unwrap()
    }

    #[test]
    fn parameter_defaults_that_break_their_schema_are_dropped() {
        let yaml = r##"
openapi: 3.1.0
info: {title: t, version: "1"}
paths:
  /x:
    get:
      operationId: x
      parameters:
        - {name: day, in: query, schema: {type: string, format: date, default: "2024-02-30"}}
        - {name: limit, in: query, schema: {type: integer, minimum: 1, default: 0}}
        - {name: kind, in: query, schema: {type: integer, default: "many"}}
        - {name: since, in: query, schema: {type: string, format: date, default: "2024-02-29"}}
      responses: {"204": {description: ok}}
"##;
        for types in ["", "chrono"] {
            let api = lower(yaml, types);
            let params = &api.operations[0].params;
            let default = |name: &str| {
                params
                    .iter()
                    .find(|p| p.wire == name)
                    .unwrap()
                    .default
                    .clone()
            };
            assert_eq!(default("day"), None, "{types}");
            assert_eq!(default("limit"), None);
            assert_eq!(default("kind"), None);
            assert_eq!(default("since"), Some(serde_json::json!("2024-02-29")));
            let dropped = api
                .warnings
                .iter()
                .filter(|w| w.message.contains("default"))
                .count();
            assert_eq!(dropped, 3, "{:?}", api.warnings);
        }
    }

    #[test]
    fn text_constraints_keep_a_format_a_string() {
        let yaml = r##"
openapi: 3.1.0
info: {title: t, version: "1"}
paths: {}
components:
  schemas:
    Id: {type: string, format: uuid}
    S:
      type: object
      properties:
        plain: {type: string, format: uuid}
        pattern: {type: string, format: uuid, pattern: "^a"}
        ref: {$ref: "#/components/schemas/Id"}
        refLength: {allOf: [{$ref: "#/components/schemas/Id"}], maxLength: 36}
        list: {type: array, items: {$ref: "#/components/schemas/Id"}}
        listPattern: {type: array, items: {allOf: [{$ref: "#/components/schemas/Id"}], pattern: "^a"}}
        mixed: {allOf: [{$ref: "#/components/schemas/Id"}], format: date}
"##;
        let api = lower(yaml, "uuid,chrono");
        let uuid = Ty::Format(TypedFormat::Uuid);
        assert_eq!(field(&api, "S", "plain").ty, uuid);
        assert_eq!(field(&api, "S", "pattern").ty, Ty::String);
        assert_eq!(field(&api, "S", "ref").ty, Ty::Named("Id".into()));
        assert_eq!(field(&api, "S", "refLength").ty, Ty::String);
        assert_eq!(
            field(&api, "S", "list").ty,
            Ty::Vec(Box::new(Ty::Named("Id".into())))
        );
        assert_eq!(
            field(&api, "S", "listPattern").ty,
            Ty::Vec(Box::new(Ty::String))
        );
        assert_eq!(field(&api, "S", "mixed").ty, Ty::String, "two formats");
        // The String keeps its format check.
        assert!(
            field(&api, "S", "refLength")
                .constraints
                .formats
                .contains(&StringFormat::Uuid)
        );
        // Without the option, nothing is typed.
        let api = lower(yaml, "");
        assert_eq!(field(&api, "S", "plain").ty, Ty::String);
    }
}
