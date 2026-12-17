//! The tutorial's journey (docs/tutorial.md), through the generated client: in process with a
//! `Transport` that calls the router, and once over localhost with reqwest.

use axum::body::{Body, Bytes};
use axum::http::{Request, Response};
use secured::api::client::{Client, ClientError, Transport};
use secured::api::models::{Profile, ProfilePatch};
use secured::api::rt::Presence;
use secured::api::server::*;
use tower::ServiceExt;

/// A client whose requests go straight into `secured::app()`, without a socket.
fn in_process() -> Client<impl Transport + Clone> {
    let router = secured::app();
    Client::with_transport(
        move |request: Request<Bytes>| {
            let router = router.clone();
            async move {
                let response = router.oneshot(request.map(Body::from)).await.unwrap();
                let (parts, body) = response.into_parts();
                let body = axum::body::to_bytes(body, usize::MAX).await.map_err(ClientError::transport)?;
                Ok(Response::from_parts(parts, body))
            }
        },
        "http://localhost",
    )
}

fn patch(nickname: Presence<String>, bio: Presence<String>) -> UpdateProfileRequest {
    UpdateProfileRequest { body: ProfilePatch { nickname, bio } }
}

async fn update(client: &Client<impl Transport>, request: UpdateProfileRequest) -> Profile {
    match client.default().update_profile(request).await.unwrap() {
        UpdateProfileResponse::Ok(profile) => profile,
        other => panic!("expected 200, got {other:?}"),
    }
}

#[tokio::test]
async fn an_authenticated_call_succeeds() {
    let client = in_process().with_bearer_auth("alice-token");
    match client.default().me(MeRequest {}).await.unwrap() {
        MeResponse::Ok(caller) => assert_eq!(caller.name, "alice"),
        other => panic!("expected 200, got {other:?}"),
    }
}

#[tokio::test]
async fn a_missing_credential_is_a_declared_401_with_a_challenge() {
    let client = in_process();
    let response = client.default().update_profile(patch(Presence::Absent, Presence::Absent)).await.unwrap();
    let UpdateProfileResponse::Unauthorized { body, www_authenticate } = response else { panic!("expected 401, got {response:?}") };
    // `ApiProblems` renders the body; crabspec adds the challenge.
    assert_eq!(body.code, "unauthenticated");
    assert!(www_authenticate.as_deref().is_some_and(|c| c.starts_with("Bearer")), "{www_authenticate:?}");

    // Same for an invalid token.
    let client = in_process().with_bearer_auth("wrong-token");
    let response = client.default().get_profile(GetProfileRequest {}).await.unwrap();
    assert!(matches!(response, GetProfileResponse::Unauthorized { .. }), "{response:?}");
}

#[tokio::test]
async fn an_invalid_body_is_a_declared_422_after_authentication() {
    let client = in_process().with_bearer_auth("alice-token");
    // `minLength: 1`, `maxLength: 140`: the server checks the spec's constraints.
    let request = patch(Presence::Value(String::new()), Presence::Value("x".repeat(141)));
    let response = client.default().update_profile(request).await.unwrap();
    let UpdateProfileResponse::UnprocessableEntity(error) = response else { panic!("expected 422, got {response:?}") };
    assert_eq!(error.code, "invalid_body");
    let paths: Vec<_> = error.fields.unwrap().into_iter().map(|f| f.path).collect();
    assert_eq!(paths, ["body.nickname", "body.bio"]);
}

#[tokio::test]
async fn patch_tells_absent_null_and_value_apart_and_persists() {
    let client = in_process().with_bearer_auth("bob-token");

    // Value: set both fields.
    let profile = update(&client, patch(Presence::Value("Bobby".into()), Presence::Value("Builds things".into()))).await;
    assert_eq!((profile.nickname.as_deref(), profile.bio.as_deref()), (Some("Bobby"), Some("Builds things")));

    // Absent: the key isn't sent, the stored value is kept. Null: the value is cleared.
    let profile = update(&client, patch(Presence::Absent, Presence::Null)).await;
    assert_eq!((profile.nickname.as_deref(), profile.bio.as_deref()), (Some("Bobby"), None));

    // A later read sees the stored state; another caller has their own.
    let GetProfileResponse::Ok(stored) = client.default().get_profile(GetProfileRequest {}).await.unwrap() else { panic!() };
    assert_eq!(stored, profile);
    let alice = in_process().with_bearer_auth("alice-token");
    let GetProfileResponse::Ok(other) = alice.default().get_profile(GetProfileRequest {}).await.unwrap() else { panic!() };
    assert_eq!((other.name.as_str(), other.nickname), ("alice", None));
}

#[tokio::test]
async fn the_client_works_over_localhost() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, secured::server()).await.unwrap() });

    let client = Client::new(&url).with_bearer_auth("admin-token");
    let profile = update(&client, patch(Presence::Value("root".into()), Presence::Absent)).await;
    assert_eq!(profile.nickname.as_deref(), Some("root"));

    let response = Client::new(&url).default().me(MeRequest {}).await.unwrap();
    assert!(matches!(response, MeResponse::Unauthorized { .. }), "{response:?}");

    // `feed` doesn't declare a 401: a bad token comes back undecoded.
    let response = Client::new(&url).with_bearer_auth("wrong").default().feed(FeedRequest {}).await;
    assert!(matches!(response, Err(ClientError::UnexpectedStatus { status, .. }) if status == 401), "{response:?}");
}
