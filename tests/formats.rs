//! String formats, in each mode: validated `String`s (the default), and typed with
//! `--format-types` (`chrono`, `time`, `uuid`, `ip`, `bytes`). Each mode generates
//! `tests/fixtures/formats.yaml` into a crate that must pass clippy and its behaviour tests.
//!
//! Generated crates are written outside this workspace, next to the ones `fixtures.rs`
//! builds, and share their target directory.

use std::path::{Path, PathBuf};
use std::process::Command;

fn work_dir() -> PathBuf {
    let dir = std::env::var_os("CRABSPEC_FIXTURE_DIR").map_or_else(
        || std::env::temp_dir().join("crabspec-fixture-crates"),
        std::path::PathBuf::from,
    );
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Generates the formats fixture as crate `name` with `format_types`, adds `behaviour` as a
/// test, and runs clippy and the tests.
fn check(name: &str, format_types: &str, behaviour: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let spec = std::fs::read_to_string(root.join("tests/fixtures/formats.yaml")).unwrap();
    let output = crabspec::generate(
        &spec,
        &crabspec::Options {
            crate_name: name.replace('-', "_"),
            module_only: false,
            command: None,
            format_types: crabspec::FormatTypes::parse(format_types).unwrap(),
            client: false,
            client_only: false,
        },
    )
    .unwrap();
    let out = work_dir().join(name);
    let _ = std::fs::remove_dir_all(out.join("src"));
    let _ = std::fs::remove_dir_all(out.join("tests"));
    for (relative, contents) in &output.files {
        let path = out.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    // The scaffold compiles against typed code too.
    let handlers = crabspec::scaffold(
        &spec,
        &crabspec::ScaffoldOptions {
            api_path: "crate".into(),
            handlers: None,
        },
        "crabspec scaffold spec.yaml -o src/handlers --api crate",
    )
    .unwrap();
    for file in &handlers {
        let path = out.join("src/handlers").join(&file.path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, &file.contents).unwrap();
    }
    let lib = out.join("src/lib.rs");
    let with_handlers = std::fs::read_to_string(&lib).unwrap() + "\npub mod handlers;\n";
    std::fs::write(&lib, with_handlers).unwrap();
    let manifest = out.join("Cargo.toml");
    let deps = "\n[dev-dependencies]\ntokio = { version = \"1\", features = [\"macros\", \"rt\"] }\ntower = { version = \"0.5\", features = [\"util\"] }\n";
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, text + deps).unwrap();
    std::fs::create_dir_all(out.join("tests")).unwrap();
    std::fs::write(
        out.join("tests/behaviour.rs"),
        format!("{COMMON}{behaviour}").replace("CRATE", &name.replace('-', "_")),
    )
    .unwrap();
    for args in [
        &["clippy", "--quiet", "--all-targets", "--", "-D", "warnings"][..],
        &["test", "--quiet"][..],
    ] {
        let result = Command::new(env!("CARGO"))
            .args(args)
            .current_dir(&out)
            .env("CARGO_TARGET_DIR", work_dir().join("target"))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{name}: `cargo {}` failed:\n{}\n{}",
            args[0],
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
    }
}

/// Helpers for every mode: requests through the router, and an `EventsApi` that echoes what
/// it was sent.
const COMMON: &str = r###"
#![allow(dead_code)]
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;
use CRATE::models::*;
use CRATE::rt::{self, Validate};
use CRATE::server::*;

/// An event with every required field, in the format the server writes.
const EVENT: &str = r#"{"id": "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11", "at": "2026-12-05T13:02:00.500+01:00", "day": "2024-02-29", "stamp": null, "ip": "192.0.2.1""#;

fn event(extra: &str) -> String {
    format!("{EVENT}{extra}}}")
}

fn parse(text: &str) -> Result<Event, String> {
    let event: Event = serde_json::from_str(text).map_err(|e| e.to_string())?;
    event.validate().map_err(|errors| format!("{errors:?}"))?;
    Ok(event)
}

fn rejected(text: &str) -> String {
    parse(text).expect_err(text)
}

/// The event as JSON after a round trip through the Rust types.
fn written(text: &str) -> serde_json::Value {
    serde_json::to_value(parse(text).unwrap()).unwrap()
}

struct Echo;

impl EventsApi for Echo {
    type Error = rt::Error;

    async fn get_event(&self, _: rt::Ctx, request: GetEventRequest) -> Result<GetEventResponse, rt::Error> {
        let mut event: Event = serde_json::from_str(&event("")).unwrap();
        event.id = request.id;
        event.start = Some(request.since);
        event.calendar = request
            .days
            .map(|days| days.into_iter().enumerate().map(|(i, d)| (i.to_string(), d)).collect());
        let response = GetEventResponse::ok(event);
        Ok(match request.x_request_time {
            Some(time) => response.with_last_modified_at(time),
            None => response,
        })
    }

    async fn put_event(&self, _: rt::Ctx, request: PutEventRequest) -> Result<PutEventResponse, rt::Error> {
        Ok(PutEventResponse::ok(request.body))
    }

    async fn echo_ids(&self, _: rt::Ctx, request: EchoIdsRequest) -> Result<EchoIdsResponse, rt::Error> {
        Ok(EchoIdsResponse::ok(request.body))
    }
}

async fn send(method: &str, uri: &str, headers: &[(&str, &str)], body: Option<&str>) -> (StatusCode, Vec<(String, String)>, String) {
    let app = router(Arc::new(Echo));
    let mut request = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(body.map(|b| Body::from(b.to_string())).unwrap_or_default()).unwrap();
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response
        .headers()
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap().to_string()))
        .collect();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (status, headers, String::from_utf8(bytes.to_vec()).unwrap())
}

const ID: &str = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";

#[tokio::test]
async fn parameters_are_checked_in_every_mode() {
    let ok = |s: StatusCode| assert_eq!(s, StatusCode::OK);
    ok(send("GET", &format!("/events/{ID}"), &[], None).await.0);
    // `until` and `limit` have defaults that break their schema: they were dropped when
    // generating, so leaving the parameters out is fine and sending a bad value isn't.
    let (status, _, _) = send("GET", &format!("/events/{ID}?limit=0"), &[], None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    ok(send("GET", &format!("/events/{ID}?limit=3&until=2024-02-29"), &[], None).await.0);
    let bad = |s: StatusCode| assert_eq!(s, StatusCode::BAD_REQUEST);
    bad(send("GET", "/events/not-a-uuid", &[], None).await.0);
    // Braced and simple UUIDs, which `uuid` itself parses, aren't the format.
    bad(send("GET", "/events/a0eebc999c0b4ef8bb6d6bb9bd380a11", &[], None).await.0);
    bad(send("GET", &format!("/events/{ID}?days=2024-02-30"), &[], None).await.0);
    bad(send("GET", &format!("/events/{ID}?since=2024-1-01"), &[], None).await.0);
    bad(send("GET", &format!("/events/{ID}"), &[("x-request-time", "2026-12-05 13:02:00Z")], None).await.0);
    ok(send("GET", &format!("/events/{ID}?days=2024-01-01&days=2024-01-02"), &[("x-request-time", "2026-12-05T13:02:00+01:00")], None).await.0);
}

#[tokio::test]
async fn bodies_are_checked_in_every_mode() {
    let (status, _, body) = send("POST", "/ids", &[], Some(&format!(r#"["{ID}"]"#))).await;
    assert_eq!((status, body), (StatusCode::OK, format!(r#"["{ID}"]"#)));
    let (status, _, body) = send("PUT", &format!("/events/{ID}"), &[], Some(&event(""))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&body).unwrap(), serde_json::from_str::<serde_json::Value>(&event("")).unwrap());
    let (status, _, _) = send("PUT", &format!("/events/{ID}"), &[], Some(&event(r#", "ends": "2026-12-05T13:02:00""#))).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "no offset");
}

#[test]
fn every_format_is_checked() {
    assert!(parse(&event("")).is_ok());
    for bad in [
        // date-time: a space separator, no seconds, no offset, a leap second mid-day.
        r#", "ends": "2026-12-05 13:02:00Z""#,
        r#", "ends": "2026-12-05T13:02Z""#,
        r#", "ends": "2026-12-05T13:02:00""#,
        r#", "ends": "2026-12-05T12:59:60Z""#,
        r#", "ends": "2026-12-05T13:02:00 UTC""#,
        r#", "start": "2023-02-29""#,
        r#", "start": "2024-1-01""#,
        r#", "owner": "urn:uuid:a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11""#,
        r#", "hosts": ["01.2.3.4"]"#,
        r#", "ip6": "fe80::1%eth0""#,
        r#", "data": "aGVsbG8""#,
        r#", "data": "aGVs bG8=""#,
        r#", "email": "a..b@example.com""#,
        r#", "email": "someone@-example.com""#,
        r#", "host": "-api.example.com""#,
        r#", "host": "api_1.example.com""#,
        r#", "link": "/relative/path""#,
        r#", "link": "https://example.com/a b""#,
        r#", "link": "https://example.com/%zz""#,
        r#", "time": "13:02:00""#,
        r#", "lowerId": "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11""#,
        r#", "shortId": "not-a-uuid""#,
    ] {
        rejected(&event(bad));
    }
    for good in [
        r#", "ends": "2026-12-31T23:59:60Z""#,
        r#", "ends": "2027-01-01T00:59:60+01:00""#,
        r#", "ends": "2026-12-05t13:02:00.1234567891z""#,
        r#", "data": "", "ip6": "::ffff:192.0.2.1""#,
        r#", "email": "\"a b\"@[IPv6:2001:db8::1]", "host": "localhost", "link": "urn:isbn:0451450523""#,
        r#", "link": "http://user:pw@[2001:db8::7]:8080/c=GB?objectClass?one#frag", "time": "23:59:60Z""#,
    ] {
        assert!(parse(&event(good)).is_ok(), "{good}");
    }
}
"###;

#[test]
fn formats_are_validated_strings_by_default() {
    check(
        "formats-plain",
        "",
        r###"
#[test]
fn strings_are_kept_as_sent() {
    let text = event(r#", "ends": "2026-12-05t13:02:00.1Z", "owner": "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11""#);
    let back = written(&text);
    assert_eq!(back["ends"], "2026-12-05t13:02:00.1Z");
    assert_eq!(back["owner"], "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11");
    let e = parse(&text).unwrap();
    assert_eq!(e.start_or_default(), "2024-01-01");
    assert_eq!(e.hosts_or_default(), vec!["127.0.0.1".to_string()]);
}

#[test]
fn format_errors_are_validation_errors() {
    let message = rejected(&event(r#", "email": "nope", "host": "a..b""#));
    assert!(message.contains("email") && message.contains("must be an email address"), "{message}");
    assert!(message.contains("host") && message.contains("must be a host name"), "{message}");
}
"###,
    );
}

#[test]
fn chrono_uuid_ip_and_bytes_are_typed() {
    check(
        "formats-chrono",
        "chrono,uuid,ip,bytes",
        r###"
use chrono::{FixedOffset, NaiveDate, TimeZone, Timelike};

#[test]
fn values_are_typed() {
    let e = parse(&event(r#", "note": null, "data": "aGVsbG8=", "ip6": "2001:DB8::1""#)).unwrap();
    assert_eq!(e.id, uuid::Uuid::parse_str("a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11").unwrap());
    let plus_one = FixedOffset::east_opt(3600).unwrap();
    assert_eq!(e.at, plus_one.with_ymd_and_hms(2026, 12, 5, 13, 2, 0).unwrap() + chrono::Duration::milliseconds(500));
    assert_eq!(e.at.offset(), &plus_one, "the offset is kept");
    assert_eq!(e.day, NaiveDate::from_ymd_opt(2024, 2, 29).unwrap());
    assert_eq!(e.stamp, None);
    assert!(e.note.is_null());
    assert_eq!(e.ip, std::net::Ipv4Addr::new(192, 0, 2, 1));
    assert_eq!(e.ip6, Some("2001:db8::1".parse().unwrap()));
    assert_eq!(e.data.as_deref(), Some(&b"hello"[..]));
    // Text constraints kept these `String`s.
    let _: Option<String> = e.short_id;
    let _: Option<String> = e.lower_id;
}

#[test]
fn values_are_written_in_their_format() {
    let back = written(&event(r#", "ends": "2026-12-05T13:02:00.123+00:00", "note": "2024-01-01", "ip6": "2001:DB8:0:0:0:0:0:1", "data": "aGk=", "related": ["A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11"], "calendar": {"a": "2024-03-01"}, "when": "2026-12-05T13:02:00Z", "hosts": ["10.0.0.1"]"#));
    assert_eq!(back["at"], "2026-12-05T13:02:00.500+01:00");
    assert_eq!(back["ends"], "2026-12-05T13:02:00.123Z", "UTC is written as Z");
    assert_eq!(back["day"], "2024-02-29");
    assert_eq!(back["stamp"], serde_json::Value::Null);
    assert_eq!(back["note"], "2024-01-01");
    assert_eq!(back["ip6"], "2001:db8::1", "RFC 5952");
    assert_eq!(back["data"], "aGk=");
    assert_eq!(back["related"][0], "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11", "lowercase");
    assert_eq!(back["calendar"]["a"], "2024-03-01");
    assert_eq!(back["when"], "2026-12-05T13:02:00Z");
    assert_eq!(back["hosts"][0], "10.0.0.1");
    // What is written reads back as the same value.
    let again = parse(&back.to_string()).unwrap();
    assert_eq!(serde_json::to_value(&again).unwrap(), back);
}

#[test]
fn leap_seconds_and_long_fractions() {
    let e = parse(&event(r#", "ends": "2026-12-31T23:59:60.25Z", "when": "2026-12-05T13:02:00.1234567891Z""#)).unwrap();
    let ends = e.ends.unwrap();
    assert_eq!((ends.second(), ends.nanosecond()), (59, 1_250_000_000), "chrono's leap second");
    let back = serde_json::to_value(&e).unwrap();
    assert_eq!(back["ends"], "2026-12-31T23:59:60.250Z");
    assert_eq!(back["when"], "2026-12-05T13:02:00.123456789Z", "nanoseconds, truncated");
}

#[test]
fn typed_format_errors_are_parse_errors() {
    let message = rejected(&event(r#", "ends": "2026-12-05 13:02:00Z""#));
    assert!(message.contains("must be an RFC 3339 date-time"), "{message}");
    assert!(rejected(&event(r#", "ends": null"#)).contains("null"));
}

#[test]
fn defaults_are_typed() {
    let e = parse(&event("")).unwrap();
    assert_eq!(e.start_or_default(), NaiveDate::from_ymd_opt(2024, 1, 1).unwrap());
    assert_eq!(e.owner_or_default(), uuid::Uuid::parse_str("00000000-0000-4000-8000-000000000000").unwrap());
    assert_eq!(e.hosts_or_default(), vec![std::net::Ipv4Addr::LOCALHOST]);
}

#[test]
fn unique_items_compare_values() {
    let message = rejected(&event(r#", "related": ["a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11", "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a12", "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11"]"#));
    assert!(message.contains("duplicates"), "{message}");
}

#[test]
fn nested_typed_collections_are_unique_by_value_or_written_json() {
    let id = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";
    let upper = id.to_uppercase();
    assert!(parse(&event(&format!(r#", "groups": [["{id}"], ["{id}", "{id}"]]"#))).is_ok());
    // Arrays of UUIDs compare as values: the case doesn't matter.
    let message = rejected(&event(&format!(r#", "groups": [["{id}"], ["{upper}"]]"#)));
    assert!(message.contains("duplicates"), "{message}");
    // Maps of dates compare as the JSON they are written as.
    assert!(parse(&event(r#", "schedules": [{"a": "2024-01-01"}, {"a": "2024-01-02"}]"#)).is_ok());
    let message = rejected(&event(r#", "schedules": [{"a": "2024-01-01", "b": "2024-01-02"}, {"b": "2024-01-02", "a": "2024-01-01"}]"#));
    assert!(message.contains("duplicates"), "{message}");
}

#[test]
fn unions_and_extra_keys() {
    assert!(matches!(serde_json::from_str::<When>(r#""2026-12-05T13:02:00Z""#), Ok(When::DateTime(_))));
    assert!(matches!(serde_json::from_str::<When>("5"), Ok(When::Integer(5))));
    assert!(serde_json::from_str::<When>(r#""2026-12-05 13:02:00Z""#).is_err());
    let tags: Tags = serde_json::from_str(r#"{"name": "x", "k": "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11"}"#).unwrap();
    assert_eq!(tags.additional_properties["k"].to_string(), "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11");
    assert_eq!(serde_json::to_value(&tags).unwrap()["k"], "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11");
    assert!(serde_json::from_str::<Tags>(r#"{"k": "nope"}"#).is_err());
}

#[tokio::test]
async fn typed_formats_in_xml() {
    let id = "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11";
    let (status, headers, body) = send("POST", "/ids", &[("accept", "application/xml")], Some(&format!("[\"{id}\"]"))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(headers.iter().any(|(k, v)| k == "content-type" && v == "application/xml"), "{headers:?}");
    assert!(body.contains(&format!("<item>{id}</item>")), "{body}");
}

#[tokio::test]
async fn root_bodies_are_typed() {
    // A root array's items are parsed by their type (a `String` root body isn't validated:
    // constraints on a body's root schema aren't enforced).
    let upper = ID.to_uppercase();
    let (status, _, body) = send("POST", "/ids", &[], Some(&format!(r#"["{upper}"]"#))).await;
    assert_eq!((status, body), (StatusCode::OK, format!(r#"["{ID}"]"#)));
    let (status, _, _) = send("POST", "/ids", &[], Some(r#"["{a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11}"]"#)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn parameters_and_headers_are_typed() {
    let (status, headers, body) = send(
        "GET",
        &format!("/events/{}?days=2024-01-01&days=2024-01-02&since=2023-06-30", ID.to_uppercase()),
        &[("x-request-time", "2026-12-05t13:02:00.5+00:00")],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let header = headers.iter().find(|(k, _)| k == "last-modified-at").map(|(_, v)| v.as_str());
    assert_eq!(header, Some("2026-12-05T13:02:00.500Z"));
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["id"], ID);
    assert_eq!(body["start"], "2023-06-30");
    assert_eq!(body["calendar"]["1"], "2024-01-02");
    let (_, _, body) = send("GET", &format!("/events/{ID}"), &[], None).await;
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["start"], "2024-01-01", "the parameter's default");
}
"###,
    );
}

#[test]
fn time_and_uuid_are_typed() {
    check(
        "formats-time",
        "time,uuid",
        r###"
#[test]
fn values_are_typed_and_written_in_their_format() {
    let e = parse(&event(r#", "ends": "2026-12-31T23:59:60Z", "note": "2024-01-01""#)).unwrap();
    assert_eq!(e.at.offset().whole_seconds(), 3600);
    assert_eq!(e.at.millisecond(), 500);
    assert_eq!(e.day, time::Date::from_calendar_date(2024, time::Month::February, 29).unwrap());
    assert_eq!(e.ends.unwrap().nanosecond(), 999_999_999, "time has no leap seconds");
    // Formats without `--format-types` stay strings.
    let _: String = e.ip;
    let back = written(&event(r#", "ends": "2026-12-05T13:02:00-05:30", "note": "2024-01-01""#));
    assert_eq!(back["at"], "2026-12-05T13:02:00.500+01:00");
    assert_eq!(back["ends"], "2026-12-05T13:02:00-05:30");
    assert_eq!(back["day"], "2024-02-29");
    assert_eq!(back["note"], "2024-01-01");
    assert_eq!(e.start_or_default(), time::Date::from_calendar_date(2024, time::Month::January, 1).unwrap());
}

#[test]
fn the_string_check_decides() {
    let message = rejected(&event(r#", "ends": "2026-12-05T13:02:00+24:00""#));
    assert!(message.contains("must be an RFC 3339 date-time"), "{message}");
    // The far ends of the range still parse.
    assert!(parse(&event(r#", "ends": "0000-01-01T00:00:00+23:59", "when": "9999-12-31T23:59:59-23:59""#)).is_ok());
}
"###,
    );
}
