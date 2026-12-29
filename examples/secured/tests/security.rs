//! HTTP tests for generated security: 401 vs 403, WWW-Authenticate, alternatives, schemes
//! required together, anonymous access, and authentication before the body is read.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    challenges: Vec<String>,
    body: Value,
}

async fn send(app: &Router, method: &str, uri: &str, headers: &[(&str, &str)], body: Option<&str>) -> Reply {
    let mut request = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let body = body.map(|b| Body::from(b.to_string())).unwrap_or_else(Body::empty);
    let response = app.clone().oneshot(request.body(body).unwrap()).await.unwrap();
    let status = response.status();
    let challenges = response
        .headers()
        .get_all("www-authenticate")
        .iter()
        .map(|v| v.to_str().unwrap().to_string())
        .collect();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Reply { status, challenges, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null) }
}

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

/// `partner:s3cret` in base64.
const PARTNER_BASIC: &str = "Basic cGFydG5lcjpzM2NyZXQ=";

#[tokio::test]
async fn operations_can_opt_out_of_global_security() {
    let app = secured::app();
    assert_eq!(send(&app, "GET", "/health", &[], None).await.status, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn bearer_required_globally() {
    let app = secured::app();
    let none = send(&app, "GET", "/me", &[], None).await;
    assert_eq!(none.status, StatusCode::UNAUTHORIZED);
    assert_eq!(none.challenges, ["Bearer"]);

    let ok = send(&app, "GET", "/me", &[("authorization", &bearer("alice-token"))], None).await;
    assert_eq!(ok.status, StatusCode::OK);
    assert_eq!(ok.body["name"], "alice");

    let lowercase = send(&app, "GET", "/me", &[("authorization", "bearer alice-token")], None).await;
    assert_eq!(lowercase.status, StatusCode::OK, "the scheme name is case-insensitive");

    let wrong = send(&app, "GET", "/me", &[("authorization", &bearer("stolen"))], None).await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);

    let empty = send(&app, "GET", "/me", &[("authorization", "Bearer ")], None).await;
    assert_eq!(empty.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn scopes_distinguish_401_from_403_before_the_handler() {
    let app = secured::app();
    // `admin_stats` isn't implemented: authentication still decides first.
    let none = send(&app, "GET", "/admin/stats", &[], None).await;
    assert_eq!(none.status, StatusCode::UNAUTHORIZED);
    let no_scope = send(&app, "GET", "/admin/stats", &[("authorization", &bearer("alice-token"))], None).await;
    assert_eq!(no_scope.status, StatusCode::FORBIDDEN);
    let admin = send(&app, "GET", "/admin/stats", &[("authorization", &bearer("admin-token"))], None).await;
    assert_eq!(admin.status, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn anonymous_alternative_never_hides_a_bad_credential() {
    let app = secured::app();
    let anonymous = send(&app, "GET", "/feed", &[], None).await;
    assert_eq!(anonymous.status, StatusCode::OK);
    assert_eq!(anonymous.body["name"], "anonymous");

    let alice = send(&app, "GET", "/feed", &[("authorization", &bearer("alice-token"))], None).await;
    assert_eq!(alice.body["name"], "alice");

    let bad = send(&app, "GET", "/feed", &[("authorization", &bearer("stolen"))], None).await;
    assert_eq!(bad.status, StatusCode::UNAUTHORIZED, "an invalid token must not fall back to anonymous");
}

#[tokio::test]
async fn any_of_several_schemes() {
    let app = secured::app();
    let body = Some(r#"{"size": 1}"#);
    for (uri, headers, who) in [
        ("/uploads", vec![("x-api-key", "key-123")], "key-holder"),
        ("/uploads?api_key=key-123", vec![], "key-holder"),
        ("/uploads", vec![("cookie", "theme=dark; session=session-abc")], "cookie-user"),
        ("/uploads", vec![("authorization", PARTNER_BASIC)], "partner"),
    ] {
        let reply = send(&app, "POST", uri, &headers, body).await;
        assert_eq!(reply.status, StatusCode::OK, "{uri} {headers:?}: {}", reply.body);
        assert_eq!(reply.body["name"], who);
    }

    let none = send(&app, "POST", "/uploads", &[], body).await;
    assert_eq!(none.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        none.challenges,
        [
            r#"ApiKey realm="api", in="header", name="X-Api-Key""#,
            r#"ApiKey realm="api", in="query", name="api_key""#,
            r#"ApiKey realm="api", in="cookie", name="session""#,
            r#"Basic realm="api", charset="UTF-8""#,
        ],
        "one challenge per accepted scheme"
    );

    let garbled_basic = send(&app, "POST", "/uploads", &[("authorization", "Basic not-base64!")], body).await;
    assert_eq!(garbled_basic.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn authentication_happens_before_the_body_is_read() {
    let app = secured::app();
    // Invalid JSON from an anonymous caller: 401, not 400. The body is never parsed.
    let anonymous = send(&app, "POST", "/uploads", &[], Some("{not json")).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    // Once authenticated, the body is validated as usual.
    let invalid = send(&app, "POST", "/uploads", &[("x-api-key", "key-123")], Some(r#"{"size": -1}"#)).await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn schemes_required_together_must_all_pass() {
    let app = secured::app();
    let key_only = send(&app, "GET", "/partner", &[("x-api-key", "key-123")], None).await;
    assert_eq!(key_only.status, StatusCode::UNAUTHORIZED);

    let both = send(&app, "GET", "/partner", &[("x-api-key", "key-123"), ("authorization", PARTNER_BASIC)], None).await;
    assert_eq!(both.status, StatusCode::OK);
    assert_eq!(both.body["name"], "key-holder", "the first scheme's principal is used");

    let bad_password = send(&app, "GET", "/partner", &[("x-api-key", "key-123"), ("authorization", "Basic cGFydG5lcjp3cm9uZw==")], None).await;
    assert_eq!(bad_password.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn unsupported_schemes_stay_closed() {
    let app = secured::app();
    let reply = send(&app, "GET", "/tls", &[("authorization", &bearer("admin-token"))], None).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn any_credential_input_rules_out_anonymous_access() {
    let app = secured::app();
    // `/combo` is anonymous, or bearer + API key together.
    let anonymous = send(&app, "GET", "/combo", &[], None).await;
    assert_eq!(anonymous.body["name"], "anonymous");

    let both = send(&app, "GET", "/combo", &[("authorization", &bearer("alice-token")), ("x-api-key", "key-123")], None).await;
    assert_eq!(both.body["name"], "alice");

    // Half of the combination, even with a valid token, is not anonymous: 401.
    for headers in [
        vec![("authorization", "Bearer stolen")],
        vec![("authorization", "Bearer alice-token")],
        vec![("x-api-key", "wrong")],
    ] {
        let reply = send(&app, "GET", "/combo", &headers, None).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{headers:?}");
    }
}

#[tokio::test]
async fn malformed_credentials_are_not_absent_credentials() {
    let app = secured::app();
    // An Authorization header that isn't valid text, on an anonymous-friendly route.
    let request = Request::get("/feed")
        .header("authorization", axum::http::HeaderValue::from_bytes(b"Bearer \x80").unwrap())
        .body(Body::empty())
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    // A scheme the operation doesn't use is still a credential, not "no credentials".
    let other_scheme = send(&app, "GET", "/feed", &[("authorization", "Digest abc")], None).await;
    assert_eq!(other_scheme.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn generated_names_never_collide() {
    let app = secured::app();
    for uri in ["/self", "/authenticate-feed", "/build-me"] {
        let reply = send(&app, "GET", uri, &[("authorization", &bearer("alice-token"))], None).await;
        assert_eq!(reply.status, StatusCode::NOT_IMPLEMENTED, "{uri}");
    }
}

#[tokio::test]
async fn cookie_names_match_exactly() {
    let app = secured::app();
    let body = Some(r#"{"size": 1}"#);
    for cookie in ["xsession=session-abc", "session2=session-abc", "session-abc"] {
        let reply = send(&app, "POST", "/uploads", &[("cookie", cookie)], body).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{cookie}");
    }
    let exact = send(&app, "POST", "/uploads", &[("cookie", "a=1;session=session-abc")], body).await;
    assert_eq!(exact.status, StatusCode::OK);
}

#[tokio::test]
async fn second_review_regressions() {
    let app = secured::app();

    // An alternative naming an undeclared scheme still blocks anonymous access when its
    // declared scheme's credential is sent.
    let bad = send(&app, "GET", "/partial-undeclared", &[("authorization", "Bearer bad")], None).await;
    assert_eq!(bad.status, StatusCode::UNAUTHORIZED);
    let anonymous = send(&app, "GET", "/partial-undeclared", &[], None).await;
    assert_eq!(anonymous.status, StatusCode::NOT_IMPLEMENTED, "no credentials: anonymous, handled by the 501 default");

    // Whitespace around a cookie name is still that cookie.
    let spaced = send(&app, "GET", "/cookie-optional", &[("cookie", "session =bad")], None).await;
    assert_eq!(spaced.status, StatusCode::UNAUTHORIZED);
    let spaced_ok = send(&app, "GET", "/cookie-optional", &[("cookie", "session = session-abc")], None).await;
    assert_eq!(spaced_ok.status, StatusCode::NOT_IMPLEMENTED);

    // A token failing the first alternative's scopes can pass the second's.
    let read_scope = send(&app, "GET", "/reports", &[("authorization", &bearer("alice-token"))], None).await;
    assert_eq!(read_scope.status, StatusCode::NOT_IMPLEMENTED, "alice has `read`: second alternative passes");
    let no_scope = send(&app, "GET", "/reports", &[("authorization", &bearer("bob-token"))], None).await;
    assert_eq!(no_scope.status, StatusCode::FORBIDDEN, "valid token, no alternative's scopes: 403");

    // Non-canonical base64 (same bytes, different trailing bits) is rejected.
    let noncanonical = send(&app, "GET", "/partner", &[("x-api-key", "key-123"), ("authorization", "Basic cGFydG5lcjpzM2NyZXR=")], None).await;
    assert_eq!(noncanonical.status, StatusCode::UNAUTHORIZED);

    // Every 401 carries a challenge, API-key-only operations included.
    let key_only = send(&app, "GET", "/cookie-optional", &[("cookie", "session=nope")], None).await;
    assert_eq!(key_only.challenges, [r#"ApiKey realm="api", in="cookie", name="session""#]);
}

#[tokio::test]
async fn an_object_body_must_be_a_json_object() {
    let app = secured::app();
    // serde would read `[5]` as `{size: 5}` (fields in order); JSON Schema says it's not an object.
    for body in ["[5]", "[]", "\"size\"", "5"] {
        let reply = send(&app, "POST", "/uploads", &[("x-api-key", "key-123")], Some(body)).await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY, "{body}: {}", reply.body);
    }
    let object = send(&app, "POST", "/uploads", &[("x-api-key", "key-123")], Some(r#"{"size": 5}"#)).await;
    assert_eq!(object.status, StatusCode::OK);
}

#[tokio::test]
async fn a_json_body_needs_a_json_content_type() {
    // A cross-site `fetch` with a Blob body sends no Content-Type and skips the CORS
    // preflight: such a body must not reach an operation, cookie-authenticated or not.
    let app = secured::app();
    let request = Request::post("/uploads")
        .header("cookie", "session=session-abc")
        .body(Body::from(r#"{"size": 1}"#))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let upper = Request::post("/uploads")
        .header("x-api-key", "key-123")
        .header("content-type", "Application/JSON")
        .body(Body::from(r#"{"size": 1}"#))
        .unwrap();
    let response = app.clone().oneshot(upper).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK, "media types are case-insensitive");
}

/// A route outside the spec checks its caller the way `GET /me` does, with the same
/// `Security` methods and the same `401`.
#[tokio::test]
async fn a_handwritten_route_reuses_an_operations_authentication() {
    use axum::extract::State;
    use axum::http::{HeaderMap, Uri};
    use axum::response::{IntoResponse, Response};
    use secured::api::server::{self, Operation};
    use std::sync::Arc;

    async fn avatar(State(service): State<Arc<secured::Service>>, headers: HeaderMap, uri: Uri) -> Response {
        match server::authenticate(&*service, Operation::Me, &headers, &uri).await {
            Ok(Some(user)) => format!("avatar of {}", user.name).into_response(),
            Ok(None) => unreachable!("`GET /me` requires a caller"),
            Err(response) => response,
        }
    }
    async fn maybe(State(service): State<Arc<secured::Service>>, headers: HeaderMap, uri: Uri) -> Response {
        match server::authenticate(&*service, Operation::Feed, &headers, &uri).await {
            Ok(user) => format!("{:?}", user.map(|u| u.name)).into_response(),
            Err(response) => response,
        }
    }
    let app = axum::Router::new()
        .route("/avatar", axum::routing::get(avatar))
        .route("/maybe", axum::routing::get(maybe))
        .with_state(Arc::new(secured::Service::default()));
    let text = |app: &axum::Router, uri: &'static str, auth: Option<String>| {
        let app = app.clone();
        async move {
            let mut request = Request::get(uri);
            if let Some(auth) = auth {
                request = request.header("authorization", auth);
            }
            let response = app.oneshot(request.body(Body::empty()).unwrap()).await.unwrap();
            let status = response.status();
            let challenge = response.headers().get("www-authenticate").map(|v| v.to_str().unwrap().to_string());
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            (status, challenge, String::from_utf8(bytes.to_vec()).unwrap())
        }
    };
    let (status, _, body) = text(&app, "/avatar", Some(bearer("alice-token"))).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "avatar of alice"));
    let (status, challenge, _) = text(&app, "/avatar", None).await;
    assert_eq!((status, challenge.as_deref()), (StatusCode::UNAUTHORIZED, Some("Bearer")));
    assert_eq!(text(&app, "/avatar", Some(bearer("nope"))).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(text(&app, "/maybe", None).await.2, "None");
    assert_eq!(text(&app, "/maybe", Some(bearer("alice-token"))).await.2, "Some(\"alice\")");
}
