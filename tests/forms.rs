//! Form and multipart request bodies: `tests/fixtures/forms.yaml` generated with the server
//! and the client into a crate whose tests send hand-written wire bodies to the router (so an
//! encoder and decoder that agree on a mistake can't hide it), and call it through the client.
//! A `--client-only` build checks the client's encoding against hand-checked expectations.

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

fn build(name: &str, client_only: bool, test: &str, dev_deps: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let spec = std::fs::read_to_string(root.join("tests/fixtures/forms.yaml")).unwrap();
    let crate_name = name.replace('-', "_");
    let output = crabspec::generate(
        &spec,
        &crabspec::Options {
            crate_name: crate_name.clone(),
            module_only: false,
            command: None,
            format_types: Default::default(),
            client: !client_only,
            client_only,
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
    let manifest = out.join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest).unwrap().replace(
        "reqwest = \"0.13\"",
        "reqwest = { version = \"0.13\", default-features = false }",
    );
    std::fs::write(&manifest, format!("{text}\n[dev-dependencies]\n{dev_deps}")).unwrap();
    std::fs::create_dir_all(out.join("tests")).unwrap();
    std::fs::write(
        out.join("tests/forms.rs"),
        test.replace("CRATE", &crate_name),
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

#[test]
fn forms_and_multipart_reach_handlers_typed() {
    build(
        "forms",
        false,
        SERVER,
        "tokio = { version = \"1\", features = [\"macros\", \"rt\", \"net\", \"time\"] }\ntower = { version = \"0.5\", features = [\"util\"] }\nfutures-util = \"0.3\"\n",
    );
}

#[test]
fn the_client_only_crate_encodes_forms_and_multipart() {
    build(
        "forms-client-only",
        true,
        CLIENT_ONLY,
        "tokio = { version = \"1\", features = [\"macros\", \"rt\"] }\n",
    );
}

const SERVER: &str = r###"
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{Request, Response, StatusCode};
use tower::ServiceExt;
use CRATE::client::{Client, ClientError, Transport};
use CRATE::models::*;
use CRATE::rt::{self, Ctx, Presence, Upload};
use CRATE::server::*;

struct App;

impl DefaultApi for App {
    type Error = rt::Error;

    async fn create_pet(&self, _: Ctx, request: CreatePetRequest) -> Result<CreatePetResponse, rt::Error> {
        Ok(CreatePetResponse::ok(request.body))
    }

    async fn import_pets(&self, _: Ctx, request: ImportPetsRequest) -> Result<ImportPetsResponse, rt::Error> {
        Ok(ImportPetsResponse::ok(request.body))
    }

    async fn create_xml_pet(&self, _: Ctx, request: CreateXmlPetRequest) -> Result<CreateXmlPetResponse, rt::Error> {
        Ok(CreateXmlPetResponse::ok(request.body))
    }

    async fn one_xml_pet(&self, _: Ctx, _: OneXmlPetRequest) -> Result<OneXmlPetResponse, rt::Error> {
        let parent = XmlPet { alias: None, code: None, id: Some(1), name: "Mum".into(), tags: None, photos: None, parent: None, counts: None };
        Ok(OneXmlPetResponse::ok(XmlPet { alias: Some("A".into()), code: Some("K".into()), id: Some(7), name: "Rex & Co".into(), tags: Some(vec!["a".into(), "b".into()]), photos: Some(vec!["p1".into()]), parent: Some(Box::new(parent)), counts: None }))
    }

    async fn xml_pet_names(&self, _: Ctx, _: XmlPetNamesRequest) -> Result<XmlPetNamesResponse, rt::Error> {
        Ok(XmlPetNamesResponse::ok(vec!["a".into(), "b".into()]))
    }

    async fn login(&self, _: Ctx, request: LoginRequest) -> Result<LoginResponse, rt::Error> {
        let body = request.body;
        Ok(LoginResponse::ok(LoginOkBody { user: Some(format!("{}:{}:{}", body.username, body.password, body.scopes.join(","))), remember: body.remember }))
    }

    async fn events(&self, _: Ctx, request: EventsRequest) -> Result<EventsResponse, rt::Error> {
        let topic = request.topic.unwrap_or_default();
        if topic == "missing" {
            return Ok(EventsResponse::not_found());
        }
        // One event of room: the second waits until the client reads the first.
        let (events, body) = rt::sse(1);
        tokio::spawn(async move {
            events.send(rt::SseEvent::new(format!("hello {topic}")).event("greeting").unwrap()).await.unwrap();
            events.comment("keep-alive").await.unwrap();
            events.send(rt::SseEvent::json(&serde_json::json!({"n": 1})).unwrap().id("2").unwrap()).await.unwrap();
            if topic == "lines" {
                events.send(rt::SseEvent::new("a\r\nb\rc\n").retry(std::time::Duration::from_millis(1500))).await.unwrap();
            }
            // `forever` keeps the stream open: only a client that streams sees the events.
            if topic == "forever" {
                while events.comment("").await.is_ok() {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                CLOSED.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });
        Ok(EventsResponse::ok(body))
    }

    async fn stream_upload(&self, _: Ctx, mut request: StreamUploadParts) -> Result<StreamUploadResponse, rt::Error> {
        let (mut title, mut filename, mut text, mut attachments) = (None, None, None, Vec::new());
        while let Some(mut part) = request.body.next_part().await? {
            match part.name.as_str() {
                "title" => title = Some(part.text(100).await?),
                "file" => {
                    filename = part.filename.clone();
                    let mut data = Vec::new();
                    while let Some(chunk) = part.chunk().await? {
                        data.extend_from_slice(&chunk);
                    }
                    text = Some(String::from_utf8(data).unwrap());
                }
                "attachments" => {
                    let name = part.filename.clone().unwrap_or_default();
                    attachments.push(format!("{name}={}", part.text(100).await?));
                }
                // The rest is skipped: `next_part` reads past it.
                _ => {}
            }
        }
        Ok(StreamUploadResponse::ok(UploadSummary { title, count: None, filename, content_type: None, text, attachments: Some(attachments), meta_name: None }))
    }

    async fn ticks(&self, _: Ctx, _: TicksRequest) -> Result<TicksResponse, rt::Error> {
        let (events, body) = rt::sse(4);
        tokio::spawn(async move {
            for count in 1..=2 {
                events.send(rt::SseEvent::json(&Tick { count, label: Some(format!("t{count}")) }).unwrap().event("tick").unwrap()).await.unwrap();
            }
            // Data that isn't a Tick: the client reports it, and reads on.
            events.send(rt::SseEvent::new("not json")).await.unwrap();
            events.send(rt::SseEvent::json(&Tick { count: 3, label: None }).unwrap()).await.unwrap();
        });
        Ok(TicksResponse::ok(body))
    }

    async fn note(&self, _: Ctx, request: NoteRequest) -> Result<NoteResponse, rt::Error> {
        let text: String = request.body;
        Ok(NoteResponse::ok(text.to_uppercase()))
    }

    async fn mood(&self, _: Ctx, request: MoodRequest) -> Result<MoodResponse, rt::Error> {
        assert!(request.body == "happy" || request.body == "sad");
        Ok(MoodResponse::no_content())
    }

    async fn any_text(&self, _: Ctx, request: AnyTextRequest) -> Result<AnyTextResponse, rt::Error> {
        let _: Option<String> = request.body;
        Ok(AnyTextResponse::no_content())
    }

    async fn disk_upload(&self, _: Ctx, request: DiskUploadRequest) -> Result<DiskUploadResponse, rt::Error> {
        let form = request.body;
        assert!(form.file.bytes.is_empty());
        let len = form.file.len();
        if let Some(path) = form.file.path() {
            assert!(path.exists());
            assert_eq!(std::fs::metadata(path).unwrap().len(), len);
            *DISK_PATH.lock().unwrap() = Some(path.to_path_buf());
        }
        let (filename, content_type) = (form.file.filename.clone(), form.file.content_type.clone());
        let text = if form.title == "persist" {
            let to = std::env::temp_dir().join(format!("crabspec-persisted-{}", std::process::id()));
            let path = form.file.path().unwrap().to_path_buf();
            form.file.persist(&to).await.unwrap();
            assert!(!path.exists());
            let text = std::fs::read_to_string(&to).unwrap();
            std::fs::remove_file(&to).unwrap();
            text
        } else {
            let bytes = form.file.into_bytes().await.unwrap();
            if len > 1000 { format!("{len} bytes") } else { String::from_utf8(bytes.to_vec()).unwrap() }
        };
        let mut attachments = None;
        if let Some(files) = form.attachments {
            let mut out = Vec::new();
            for f in files {
                let name = f.filename.clone().unwrap_or_default();
                out.push(format!("{name}={}", String::from_utf8_lossy(&f.into_bytes().await.unwrap())));
            }
            attachments = Some(out);
        }
        Ok(DiskUploadResponse::ok(UploadSummary { title: Some(form.title), count: form.count, filename, content_type, text: Some(text), attachments, meta_name: form.meta.and_then(|m| m.name) }))
    }

    async fn raw_disk(&self, _: Ctx, request: RawDiskParts) -> Result<RawDiskResponse, rt::Error> {
        let file = request.body;
        let len = file.len();
        if let Some(path) = file.path() {
            assert_eq!(std::fs::metadata(path).unwrap().len(), len);
        }
        let content_type = file.content_type.clone();
        let bytes = file.into_bytes().await.unwrap();
        let text = if len > 1000 { format!("{len} bytes") } else { String::from_utf8(bytes.to_vec()).unwrap() };
        Ok(RawDiskResponse::ok(UploadSummary { title: None, count: None, filename: None, content_type, text: Some(text), attachments: None, meta_name: None }))
    }

    async fn raw_stream(&self, _: Ctx, mut request: RawStreamParts) -> Result<RawStreamResponse, rt::Error> {
        let mut chunks = 0;
        let mut len = 0;
        while let Some(chunk) = request.body.chunk().await? {
            chunks += 1;
            len += chunk.len();
        }
        let summary = UploadSummary { title: Some(format!("{chunks} chunks")), count: None, filename: None, content_type: request.body.content_type.clone(), text: Some(format!("{len} bytes")), attachments: None, meta_name: None };
        Ok(RawStreamResponse::ok(summary))
    }

    async fn raw_marked(&self, _: Ctx, request: RawMarkedRequest) -> Result<RawMarkedResponse, rt::Error> {
        let _: Bytes = request.body;
        Ok(RawMarkedResponse::no_content())
    }

    async fn picture(&self, _: Ctx, request: PictureRequest) -> Result<PictureResponse, rt::Error> {
        let kind = request.kind.unwrap_or_else(|| "png".into());
        Ok(PictureResponse::ok(Body::from("picture"), format!("image/{kind}")))
    }

    async fn document(&self, _: Ctx, _: DocumentRequest) -> Result<DocumentResponse, rt::Error> {
        Ok(DocumentResponse::ok(Body::from("%PDF"), "application/pdf".into()))
    }

    async fn upload(&self, _: Ctx, request: UploadRequest) -> Result<UploadResponse, rt::Error> {
        let form = request.body;
        Ok(UploadResponse::ok(UploadSummary {
            title: Some(form.title),
            count: form.count,
            filename: form.file.filename.clone(),
            content_type: form.file.content_type.clone(),
            text: Some(String::from_utf8(form.file.bytes.to_vec()).unwrap()),
            attachments: form.attachments.map(|files| {
                files.iter().map(|f| format!("{}={}", f.filename.clone().unwrap_or_default(), String::from_utf8_lossy(&f.bytes))).collect()
            }),
            meta_name: form.meta.and_then(|m| m.name),
        }))
    }
}

/// The temporary file of the last `/disk-uploads` file, to check it's gone afterwards.
static DISK_PATH: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

async fn send(content_type: &str, body: impl Into<Body>, path: &str) -> (StatusCode, serde_json::Value) {
    let request = Request::post(path).header("content-type", content_type).body(body.into()).unwrap();
    let response = router(Arc::new(App)).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::String(String::from_utf8_lossy(&bytes).into())))
}

const FORM: &str = "application/x-www-form-urlencoded";


/// Set once the `forever` stream's sender sees the client gone.
static CLOSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[tokio::test]
async fn a_form_is_typed_like_json() {
    let body = "name=Rex+the+%22dog%22&age=3&weight=4.5&vaccinated=true&tags=a&tags%5B%5D=b&nickname=&owner%5Bname%5D=Ann&visits%5B1%5D%5Bday%5D=2&visits%5B0%5D%5Bday%5D=1";
    let (status, pet) = send(FORM, body, "/pets").await;
    assert_eq!(status, StatusCode::OK, "{pet}");
    assert_eq!(
        pet,
        serde_json::json!({
            "name": "Rex the \"dog\"", "age": 3, "weight": 4.5, "vaccinated": true, "tags": ["a", "b"],
            "nickname": null, "owner": {"name": "Ann"}, "visits": [{"day": 1}, {"day": 2}]
        })
    );
    // Extra keys of an object take its `additionalProperties` type.
    let (status, pet) = send(FORM, "name=Rex&age=1&scores%5Bname%5D=s&scores%5Bmath%5D=5", "/pets").await;
    assert_eq!((status, &pet["scores"]), (StatusCode::OK, &serde_json::json!({"name": "s", "math": 5})));
    // One empty element of an unwrapped array of objects is one empty object (`[{}]`):
    // `Visit` requires `day`, so it is rejected at `visits[0]`.
    let (status, problem) = send("application/xml", "<Pet><name>a</name><age>1</age><visits/></Pet>", "/pets").await;
    assert_eq!((status, problem["errors"][0]["path"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("body.visits[0]")), "{problem}");
    // An empty item of a nullable array is `null`.
    let (status, pet) = send(FORM, "name=Rex&age=1&ids=1&ids=", "/pets").await;
    assert_eq!((status, &pet["ids"]), (StatusCode::OK, &serde_json::json!([1, null])));
    // JSON still works.
    let (status, pet) = send("application/json", r#"{"name": "Rex", "age": 1}"#, "/pets").await;
    assert_eq!((status, pet), (StatusCode::OK, serde_json::json!({"name": "Rex", "age": 1})));
}

#[tokio::test]
async fn xml_is_typed_like_json() {
    let body = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- a comment -->
<Pet xmlns="urn:x" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">
  <name>Rex &amp; <![CDATA[<Co>]]> &#x263A;</name>
  <age>3</age>
  <vaccinated>true</vaccinated>
  <tags><tag>a</tag><tag>b</tag></tags>
  <nickname xsi:nil="true"/>
  <owner name="Ann"><phone>1</phone></owner>
  <visits><day>1</day></visits>
  <visits><day>2</day></visits>
</Pet>"#;
    let (status, pet) = send("application/xml", body, "/pets").await;
    assert_eq!(status, StatusCode::OK, "{pet}");
    assert_eq!(
        pet,
        serde_json::json!({
            "name": "Rex & <Co> \u{263A}", "age": 3, "vaccinated": true, "tags": ["a", "b"], "nickname": null,
            "owner": {"name": "Ann", "phone": "1"}, "visits": [{"day": 1}, {"day": 2}]
        })
    );
    // Validated like JSON.
    let (status, problem) = send("application/xml", "<Pet><name>Rex</name><age>x</age></Pet>", "/pets").await;
    assert_eq!((status, problem["errors"][0]["path"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("body.age")));
    // Not XML, or with a document type (entities): malformed.
    assert_eq!(send("application/xml", "<Pet><name>Rex</Pet>", "/pets").await.0, StatusCode::BAD_REQUEST);
    let xxe = r#"<?xml version="1.0"?><!DOCTYPE p [<!ENTITY x SYSTEM "file:///etc/passwd">]><Pet><name>&x;</name><age>1</age></Pet>"#;
    assert_eq!(send("application/xml", xxe, "/pets").await.0, StatusCode::BAD_REQUEST);
    // Strings keep their spaces; an empty element for an object is `{}`; a nil array is null.
    let (status, pet) = send("application/xml", r#"<Pet xmlns:i="http://www.w3.org/2001/XMLSchema-instance"><name> A </name><age>1</age><owner/><nickname i:nil="true"/></Pet>"#, "/pets").await;
    assert_eq!((status, &pet["name"], &pet["owner"], &pet["nickname"]), (StatusCode::OK, &serde_json::json!(" A "), &serde_json::json!({}), &serde_json::Value::Null), "{pet}");
    // `xsi:nil` on a property that can't be null is rejected, as JSON `null` is.
    let (status, _) = send("application/xml", r#"<Pet xmlns:i="http://www.w3.org/2001/XMLSchema-instance"><name>A</name><age>1</age><tags i:nil="true"/></Pet>"#, "/pets").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // An empty root for an array body is an empty array.
    let (status, pets) = send("text/xml", "<pets/>", "/pets/import").await;
    assert_eq!((status, pets), (StatusCode::OK, serde_json::json!([])));
    // An array body: a root element of items.
    let (status, pets) = send("text/xml", "<pets><Pet><name>A</name><age>1</age></Pet><Pet><name>B</name><age>2</age></Pet></pets>", "/pets/import").await;
    assert_eq!((status, pets.as_array().map(Vec::len)), (StatusCode::OK, Some(2)), "{pets}");
}

const XML_PET: &str = r#"<?xml version="1.0" encoding="UTF-8"?><pet xmlns="urn:pets" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" id="7"><c:code xmlns:c="urn:code">X</c:code><petName>Rex</petName><photo>p1</photo><photo>p2</photo><tags><tag>a</tag><tag>b</tag></tags></pet>"#;

async fn send_accepting(content_type: &str, accept: &str, body: &str, path: &str) -> (StatusCode, Option<String>, String) {
    let request = Request::post(path).header("content-type", content_type).header("accept", accept).body(Body::from(body.to_string())).unwrap();
    let response = router(Arc::new(App)).oneshot(request).await.unwrap();
    let status = response.status();
    let content_type = response.headers().get("content-type").map(|v| v.to_str().unwrap().to_string());
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, content_type, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn xml_names_attributes_and_wrapping_follow_the_spec() {
    // Read by the `xml` objects' names: an attribute, a renamed element, wrapped and unwrapped arrays.
    let (status, content_type, body) = send_accepting("application/xml", "application/json", XML_PET, "/xmlpets").await;
    assert_eq!((status, content_type.as_deref()), (StatusCode::OK, Some("application/json")));
    assert_eq!(serde_json::from_str::<serde_json::Value>(&body).unwrap(), serde_json::json!({"code": "X", "id": 7, "name": "Rex", "tags": ["a", "b"], "photos": ["p1", "p2"]}));
    // `Accept` asks for XML: written with the same names.
    let (status, content_type, body) = send_accepting("application/xml", "text/html, application/xml;q=0.9, application/json;q=0.5", XML_PET, "/xmlpets").await;
    assert_eq!((status, content_type.as_deref(), body.as_str()), (StatusCode::OK, Some("application/xml"), XML_PET));
    // JSON refused outright (`q=0`) wins over a wildcard.
    let (_, content_type, _) = send_accepting("application/xml", "application/json;q=0, application/xml;q=0.8, */*", XML_PET, "/xmlpets").await;
    assert_eq!(content_type.as_deref(), Some("application/xml"));
    // Many repeated unknown elements: one flat array, not a nesting that grows with each.
    let many: String = (0..5000).map(|_| "<x>1</x>").collect();
    let (status, _, _) = send_accepting("application/xml", "application/json", &format!("<pet><petName>a</petName>{many}</pet>"), "/xmlpets").await;
    assert_eq!(status, StatusCode::OK);
    // Validation uses the property's name, not the element's.
    let (status, _, body) = send_accepting("application/xml", "application/json", "<pet><petName>a-much-too-long-name</petName></pet>", "/xmlpets").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(body.contains("body.name"), "{body}");
    // An XML-only response is XML whatever `Accept` says.
    let request = Request::get("/xmlpets/one").body(Body::empty()).unwrap();
    let response = router(Arc::new(App)).oneshot(request).await.unwrap();
    assert_eq!(response.headers()["content-type"], "application/xml");
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let text = String::from_utf8_lossy(&bytes).to_string();
    assert!(text.contains("<petName>Rex &amp; Co</petName>"), "{text}");
    // A prefix with its namespace is declared where used; one without a binding is dropped.
    assert!(text.contains(r#"<alias>A</alias><c:code xmlns:c="urn:code">K</c:code>"#), "{text}");
    // A recursive property is an element of the same shape.
    assert!(text.contains(r#"<parent id="1"><petName>Mum</petName></parent>"#), "{text}");
    // A root array: named after the schema's `xml.name`, items after the items'.
    let response = router(Arc::new(App)).oneshot(Request::get("/xmlpets/names").body(Body::empty()).unwrap()).await.unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(String::from_utf8_lossy(&bytes).ends_with(r#"<names xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><n>a</n><n>b</n></names>"#), "{}", String::from_utf8_lossy(&bytes));
}

#[tokio::test]
async fn a_form_is_validated_like_json() {
    let error = |pet: serde_json::Value| pet["errors"][0]["path"].as_str().unwrap_or_default().to_string();
    let (status, pet) = send(FORM, "name=Rex&age=x", "/pets").await;
    assert_eq!((status, error(pet)), (StatusCode::UNPROCESSABLE_ENTITY, "body.age".to_string()));
    let (status, pet) = send(FORM, "name=&age=1", "/pets").await;
    assert_eq!((status, error(pet)), (StatusCode::UNPROCESSABLE_ENTITY, "body.name".to_string()));
    let (status, pet) = send(FORM, "name=Rex", "/pets").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{pet}");
    let (status, pet) = send(FORM, "name=Rex&age=1&visits%5B0%5D%5Bday%5D=40", "/pets").await;
    assert_eq!((status, error(pet)), (StatusCode::UNPROCESSABLE_ENTITY, "body.visits[0].day".to_string()));
    // A scalar sent twice isn't silently one of them.
    let (status, _) = send(FORM, "name=Rex&age=1&age=2", "/pets").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // Broken encoding and clashing keys are malformed.
    assert_eq!(send(FORM, "name=%ZZ&age=1", "/pets").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send(FORM, "owner=x&owner%5Bname%5D=y&name=a&age=1", "/pets").await.0, StatusCode::BAD_REQUEST);
    // Media types the operation doesn't take.
    let (status, body) = send("text/plain", "name=Rex&age=1", "/pets").await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(body.to_string().contains("application/x-www-form-urlencoded"), "{body}");
    assert_eq!(send("multipart/form-data; boundary=x", "--x--", "/pets").await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(send("application/json", "{}", "/login").await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn a_form_only_operation_reads_booleans_and_escapes() {
    let (status, body) = send(FORM, "username=a+b&password=p%26w%3D&remember=1&scopes=x&scopes=y", "/login").await;
    assert_eq!((status, body), (StatusCode::OK, serde_json::json!({"user": "a b:p&w=:x,y", "remember": true})));
    // A required array left out is empty: a form can't send an empty one.
    let (status, body) = send(FORM, "username=a&password=p", "/login").await;
    assert_eq!((status, body), (StatusCode::OK, serde_json::json!({"user": "a:p:"})));
    // Deep keys can't grow memory far past the body's size.
    let deep: Vec<String> = (0..2000).map(|i| format!("k{i}{}=1", "%5Ba%5D".repeat(30))).collect();
    assert_eq!(send(FORM, deep.join("&"), "/login").await.0, StatusCode::BAD_REQUEST);
    // An empty form is an empty object: the required fields are missing.
    assert_eq!(send(FORM, "", "/login").await.0, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn responses_are_checked_when_the_renderer_asks() {
    let request = || Request::post("/login").header("content-type", FORM).body(Body::from("username=a-much-much-longer-name&password=p")).unwrap();
    // Off by default: the handler's answer goes out as it is.
    let response = router(Arc::new(App)).oneshot(request()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let checked = router_with_problems(Arc::new(App), rt::ValidateResponses(rt::DefaultRenderer));
    let response = checked.clone().oneshot(request()).await.unwrap();
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["errors"][0]["path"], "response.user", "{body}");
    // A valid answer passes.
    let ok = Request::post("/login").header("content-type", FORM).body(Body::from("username=a&password=p")).unwrap();
    assert_eq!(checked.oneshot(ok).await.unwrap().status(), StatusCode::OK);
}

const MULTIPART: &str = "multipart/form-data; boundary=----b0undary";

#[tokio::test]
async fn multipart_files_and_fields_arrive_typed() {
    // As curl -F sends it: a JSON part, repeated file parts, a text field.
    let body = concat!(
        "preamble\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"title\"\r\n\r\n",
        "My \"files\"\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"count\"\r\n\r\n",
        "2\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"file\"; filename=\"a;b.txt\"\r\n",
        "Content-Type: text/plain\r\n\r\n",
        "hello\r\n--not a boundary\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"attachments\"; filename=\"x\"\r\n\r\n",
        "1\r\n",
        "------b0undary\r\n",
        "content-disposition: form-data; name=\"attachments\"; filename=\"y\"\r\n\r\n",
        "\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"meta\"\r\n",
        "Content-Type: application/json\r\n\r\n",
        "{\"name\": \"Ann\"}\r\n",
        "------b0undary--\r\n",
        "epilogue",
    );
    let (status, summary) = send(MULTIPART, body, "/uploads").await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(
        summary,
        serde_json::json!({
            "title": "My \"files\"", "count": 2, "filename": "a;b.txt", "content_type": "text/plain",
            "text": "hello\r\n--not a boundary", "attachments": ["x=1", "y="], "meta_name": "Ann"
        })
    );
}

#[tokio::test]
async fn multipart_text_for_a_file_and_bad_bodies() {
    // curl -F file=hello: a file field sent as text has no filename.
    let body = "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--b\r\nContent-Disposition: form-data; name=\"file\"\r\n\r\nhello\r\n--b--\r\n";
    let (status, summary) = send("multipart/form-data; boundary=\"b\"", body, "/uploads").await;
    assert_eq!((status, &summary["text"], &summary["filename"]), (StatusCode::OK, &serde_json::json!("hello"), &serde_json::Value::Null));
    // Validation applies to multipart fields too.
    let long = body.replace("\r\n\r\nt\r\n", &format!("\r\n\r\n{}\r\n", "t".repeat(21)));
    let (status, problem) = send("multipart/form-data; boundary=b", long, "/uploads").await;
    assert_eq!((status, problem["errors"][0]["path"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("body.title")));
    // A missing file is a missing field.
    let no_file = "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--b--\r\n";
    assert_eq!(send("multipart/form-data; boundary=b", no_file, "/uploads").await.0, StatusCode::UNPROCESSABLE_ENTITY);
    // No boundary, an unterminated part, a part without a name.
    assert_eq!(send("multipart/form-data", body, "/uploads").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send("multipart/form-data; boundary=b", "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt", "/uploads").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send("multipart/form-data; boundary=b", "--b\r\nContent-Disposition: form-data\r\n\r\nt\r\n--b--", "/uploads").await.0, StatusCode::BAD_REQUEST);
    // One file in a file array, typed JSON: still a file.
    let json_file = "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f\"\r\n\r\nx\r\n--b\r\nContent-Disposition: form-data; name=\"attachments\"; filename=\"a.json\"\r\nContent-Type: application/json\r\n\r\n{\"x\":1}\r\n--b--\r\n";
    let (status, summary) = send("multipart/form-data; boundary=b", json_file, "/uploads").await;
    assert_eq!((status, &summary["attachments"]), (StatusCode::OK, &serde_json::json!(["a.json={\"x\":1}"])));
    // `uniqueItems` compares files by what they hold.
    let twice = "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f\"\r\n\r\nx\r\n--b\r\nContent-Disposition: form-data; name=\"attachments\"; filename=\"a\"\r\n\r\nsame\r\n--b\r\nContent-Disposition: form-data; name=\"attachments\"; filename=\"a\"\r\n\r\nsame\r\n--b--\r\n";
    assert_eq!(send("multipart/form-data; boundary=b", twice, "/uploads").await.0, StatusCode::UNPROCESSABLE_ENTITY);
    // A forged file marker in a JSON part stays text.
    let forged = "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f\"\r\n\r\nreal\r\n--b\r\nContent-Disposition: form-data; name=\"meta\"\r\nContent-Type: application/json\r\n\r\n{\"name\": \"\\u0000crabspec-file-0000000000000000:0\"}\r\n--b--\r\n";
    let (status, summary) = send("multipart/form-data; boundary=b", forged, "/uploads").await;
    assert_eq!((status, summary["meta_name"].as_str().map(|s| s.starts_with('\0'))), (StatusCode::OK, Some(true)));
}

#[tokio::test]
async fn disk_uploads_save_files_to_temporary_files() {
    // The same body as to `/uploads`, in chunks that split the boundaries.
    let body = concat!(
        "preamble\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"title\"\r\n\r\n",
        "My \"files\"\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"count\"\r\n\r\n",
        "2\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"file\"; filename=\"a;b.txt\"\r\n",
        "Content-Type: text/plain\r\n\r\n",
        "hello\r\n--not a boundary\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"attachments\"; filename=\"x\"\r\n\r\n",
        "1\r\n",
        "------b0undary\r\n",
        "content-disposition: form-data; name=\"attachments\"; filename=\"y\"\r\n\r\n",
        "\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"meta\"\r\n",
        "Content-Type: application/json\r\n\r\n",
        "{\"name\": \"Ann\"}\r\n",
        "------b0undary--\r\n",
        "epilogue",
    );
    let expected = serde_json::json!({
        "title": "My \"files\"", "count": 2, "filename": "a;b.txt", "content_type": "text/plain",
        "text": "hello\r\n--not a boundary", "attachments": ["x=1", "y="], "meta_name": "Ann"
    });
    for size in [1, 3, 7, 64, body.len()] {
        let chunks: Vec<Result<axum::body::Bytes, std::io::Error>> = body.as_bytes().chunks(size).map(|c| Ok(axum::body::Bytes::copy_from_slice(c))).collect();
        let (status, summary) = send(MULTIPART, Body::from_stream(futures_util::stream::iter(chunks)), "/disk-uploads").await;
        assert_eq!((status, &summary), (StatusCode::OK, &expected), "chunks of {size}");
        let path = DISK_PATH.lock().unwrap().take().expect("the file was on disk");
        // The handler's `Upload` is dropped as the response goes out: wait for it.
        for _ in 0..100 {
            if !path.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(!path.exists(), "the temporary file is deleted after the request");
    }
    // Validation, missing files and bad bodies answer as for a body in memory.
    let body = "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--b\r\nContent-Disposition: form-data; name=\"file\"\r\n\r\nhello\r\n--b--\r\n";
    let long = body.replace("\r\n\r\nt\r\n", &format!("\r\n\r\n{}\r\n", "t".repeat(21)));
    let (status, problem) = send("multipart/form-data; boundary=b", long, "/disk-uploads").await;
    assert_eq!((status, problem["errors"][0]["path"].as_str()), (StatusCode::UNPROCESSABLE_ENTITY, Some("body.title")));
    let no_file = "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--b--\r\n";
    assert_eq!(send("multipart/form-data; boundary=b", no_file, "/disk-uploads").await.0, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(send("multipart/form-data", body, "/disk-uploads").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send("multipart/form-data; boundary=b", "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt", "/disk-uploads").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send("multipart/form-data; boundary=b", "--b\r\nContent-Disposition: form-data\r\n\r\nt\r\n--b--", "/disk-uploads").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(send("multipart/form-data; boundary=b", "", "/disk-uploads").await.0, StatusCode::BAD_REQUEST);
    // A closing boundary with something after it on its line is malformed, in every parser.
    let garbage = "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--b--garbage\r\n";
    for path in ["/uploads", "/disk-uploads", "/stream-uploads"] {
        assert_eq!(send("multipart/form-data; boundary=b", garbage, path).await.0, StatusCode::BAD_REQUEST, "{path}");
    }
    // A blank first header line ends the headers, in memory and on disk alike.
    let blank = "--b\r\n\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--b--\r\n";
    for path in ["/uploads", "/disk-uploads"] {
        assert_eq!(send("multipart/form-data; boundary=b", blank, path).await.0, StatusCode::BAD_REQUEST, "{path}");
    }
    // `uniqueItems` compares files on disk by what they hold.
    let twice = "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f\"\r\n\r\nx\r\n--b\r\nContent-Disposition: form-data; name=\"attachments\"; filename=\"a\"\r\n\r\nsame\r\n--b\r\nContent-Disposition: form-data; name=\"attachments\"; filename=\"a\"\r\n\r\nsame\r\n--b--\r\n";
    assert_eq!(send("multipart/form-data; boundary=b", twice, "/disk-uploads").await.0, StatusCode::UNPROCESSABLE_ENTITY);
    let different = twice.replacen("same", "other", 1);
    assert_eq!(send("multipart/form-data; boundary=b", different, "/disk-uploads").await.0, StatusCode::OK);
    // Files are compared by what they hold, not their names.
    let renamed = twice.replacen("filename=\"a\"", "filename=\"b\"", 1);
    for path in ["/uploads", "/disk-uploads"] {
        assert_eq!(send("multipart/form-data; boundary=b", renamed.clone(), path).await.0, StatusCode::UNPROCESSABLE_ENTITY, "{path}");
    }
    // So do files inside unique objects, in memory and on disk.
    let pairs = |a: &str, b: &str| format!("--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f\"\r\n\r\nx\r\n--b\r\nContent-Disposition: form-data; name=\"pairs[0][doc]\"; filename=\"a\"\r\n\r\n{a}\r\n--b\r\nContent-Disposition: form-data; name=\"pairs[1][doc]\"; filename=\"a\"\r\n\r\n{b}\r\n--b--\r\n");
    for path in ["/uploads", "/disk-uploads"] {
        assert_eq!(send("multipart/form-data; boundary=b", pairs("same", "same"), path).await.0, StatusCode::UNPROCESSABLE_ENTITY, "{path}");
        assert_eq!(send("multipart/form-data; boundary=b", pairs("same", "other"), path).await.0, StatusCode::OK, "{path}");
        // Bytes that aren't UTF-8 are told apart.
        let (a, b) = (pairs("\u{fe}", "\u{ff}"), pairs("\u{fe}", "\u{fe}"));
        assert_eq!(send("multipart/form-data; boundary=b", a, path).await.0, StatusCode::OK, "{path}");
        assert_eq!(send("multipart/form-data; boundary=b", b, path).await.0, StatusCode::UNPROCESSABLE_ENTITY, "{path}");
    }
    // `persist` moves the file.
    let persist = "--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\npersist\r\n--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f\"\r\n\r\nkept\r\n--b--\r\n";
    let (status, summary) = send("multipart/form-data; boundary=b", persist, "/disk-uploads").await;
    assert_eq!((status, &summary["text"]), (StatusCode::OK, &serde_json::json!("kept")));
    // A JSON body is read whole, as usual.
    let (status, _) = send("application/json", r#"{"title": "t", "file": "inline"}"#, "/disk-uploads").await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
}

#[tokio::test]
async fn stream_uploads_hand_the_parts_to_the_handler() {
    let body = concat!(
        "preamble\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"title\"\r\n\r\n",
        "My \"files\"\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"count\"\r\n\r\n",
        "2\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"file\"; filename=\"a;b.txt\"\r\n",
        "Content-Type: text/plain\r\n\r\n",
        "hello\r\n--not a boundary\r\n",
        "------b0undary\r\n",
        "Content-Disposition: form-data; name=\"attachments\"; filename=\"x\"\r\n\r\n",
        "1\r\n",
        "------b0undary--\r\n",
    );
    for size in [1, 5, body.len()] {
        let chunks: Vec<Result<axum::body::Bytes, std::io::Error>> = body.as_bytes().chunks(size).map(|c| Ok(axum::body::Bytes::copy_from_slice(c))).collect();
        let (status, summary) = send(MULTIPART, Body::from_stream(futures_util::stream::iter(chunks)), "/stream-uploads").await;
        assert_eq!(status, StatusCode::OK, "{summary}");
        assert_eq!(
            summary,
            serde_json::json!({"title": "My \"files\"", "filename": "a;b.txt", "text": "hello\r\n--not a boundary", "attachments": ["x=1"]}),
            "chunks of {size}"
        );
    }
    // Another type is a 415 before the handler; a broken body is the handler's `?`, a 400.
    assert_eq!(send("application/json", "{}", "/stream-uploads").await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(send("multipart/form-data; boundary=b", "--b\r\nContent-Disposition: form-data; name=\"file\"\r\n\r\ncut", "/stream-uploads").await.0, StatusCode::BAD_REQUEST);
    // The client sends it as any multipart body.
    let form = UploadForm { title: "t".into(), count: None, file: Upload::new(b"via client".to_vec()).with_filename("c"), attachments: None, meta: None, pairs: None };
    let StreamUploadResponse::Ok(summary) = client().default().stream_upload(StreamUploadRequest { body: form }).await.unwrap();
    assert_eq!((summary.title.as_deref(), summary.text.as_deref()), (Some("t"), Some("via client")));
}

#[tokio::test]
async fn raw_bodies_go_to_disk_or_arrive_as_a_stream() {
    let chunks: Vec<Result<Bytes, std::io::Error>> = (0..3).map(|i| Ok(Bytes::from(format!("part{i}")))).collect();
    let (status, summary) = send("application/octet-stream", Body::from_stream(futures_util::stream::iter(chunks)), "/raw-disk").await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary, serde_json::json!({"content_type": "application/octet-stream", "text": "part0part1part2"}));
    let (status, summary) = send("application/octet-stream", "", "/raw-disk").await;
    assert_eq!((status, &summary["text"]), (StatusCode::OK, &serde_json::json!("")));
    let chunks: Vec<Result<Bytes, std::io::Error>> = (0..3).map(|_| Ok(Bytes::from_static(b"abcd"))).collect();
    let (status, summary) = send("application/x-anki", Body::from_stream(futures_util::stream::iter(chunks)), "/raw-stream").await;
    assert_eq!(status, StatusCode::OK, "{summary}");
    assert_eq!(summary, serde_json::json!({"title": "3 chunks", "content_type": "application/x-anki", "text": "12 bytes"}));
    // axum's default limit applies to both; `DefaultBodyLimit` raises it.
    let big = "x".repeat(3 << 20);
    assert_eq!(send("application/octet-stream", big.clone(), "/raw-disk").await.0, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(send("application/octet-stream", big.clone(), "/raw-stream").await.0, StatusCode::PAYLOAD_TOO_LARGE);
    let app = router(Arc::new(App)).layer(axum::extract::DefaultBodyLimit::max(16 << 20));
    let request = Request::post("/raw-disk").header("content-type", "application/octet-stream").body(Body::from(big)).unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let summary: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(summary["text"], serde_json::json!(format!("{} bytes", 3 << 20)));
    // The client sends them as raw bytes.
    let RawDiskResponse::Ok(summary) = client().default().raw_disk(RawDiskRequest { body: Bytes::from_static(b"via client") }).await.unwrap();
    assert_eq!(summary.text.as_deref(), Some("via client"));
}

#[tokio::test]
async fn a_runtime_media_type_is_sent_as_the_handler_names_it() {
    let get = |path: &'static str| async move {
        let response = router(Arc::new(App)).oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
        (response.status(), response.headers().get("content-type").map(|v| v.to_str().unwrap().to_string()))
    };
    assert_eq!(get("/pictures?kind=webp").await, (StatusCode::OK, Some("image/webp".into())));
    assert_eq!(get("/documents").await, (StatusCode::OK, Some("application/pdf".into())));
    // A value that isn't a header value is a 500, not a panic.
    assert_eq!(get("/pictures?kind=a%0Ab").await.0, StatusCode::INTERNAL_SERVER_ERROR);
    // The client reads it back.
    let PictureResponse::Ok { body, content_type } = client().default().picture(PictureRequest { kind: Some("gif".into()) }).await.unwrap();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    assert_eq!((&body[..], content_type.as_str()), (&b"picture"[..], "image/gif"));
}

#[tokio::test]
async fn disk_uploads_keep_body_limits() {
    let file = |size: usize| format!("--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nbig\r\n--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f\"\r\n\r\n{}\r\n--b--\r\n", "x".repeat(size));
    // axum's default limit (2 MiB) applies to the whole body...
    assert_eq!(send("multipart/form-data; boundary=b", file(3 << 20), "/disk-uploads").await.0, StatusCode::PAYLOAD_TOO_LARGE);
    // ...and `DefaultBodyLimit` raises it.
    let send_big = |body: String| async move {
        let app = router(Arc::new(App)).layer(axum::extract::DefaultBodyLimit::max(16 << 20));
        let request = Request::post("/disk-uploads").header("content-type", "multipart/form-data; boundary=b").body(Body::from(body)).unwrap();
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default())
    };
    let (status, summary) = send_big(file(3 << 20)).await;
    assert_eq!((status, &summary["text"]), (StatusCode::OK, &serde_json::json!(format!("{} bytes", 3 << 20))));
    // The epilogue counts toward the limit too, and a body of another type stays under 2 MiB.
    let epilogue = format!("{}{}", file(10), "e".repeat(3 << 20));
    assert_eq!(send("multipart/form-data; boundary=b", epilogue, "/disk-uploads").await.0, StatusCode::PAYLOAD_TOO_LARGE);
    let app = router(Arc::new(App)).layer(axum::extract::DefaultBodyLimit::max(16 << 20));
    let json = Request::post("/disk-uploads").header("content-type", "application/json").body(Body::from("x".repeat(3 << 20))).unwrap();
    assert_eq!(app.oneshot(json).await.unwrap().status(), StatusCode::PAYLOAD_TOO_LARGE);
    // Fields that aren't files stay in memory, at most 2 MiB of them.
    let text = format!("--b\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\n{}\r\n--b--\r\n", "t".repeat(3 << 20));
    assert_eq!(send_big(text).await.0, StatusCode::PAYLOAD_TOO_LARGE);
}

/// A client that calls the router in process.
fn client() -> Client<impl Transport> {
    let router = router(Arc::new(App));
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
        "http://localhost/",
    )
}

/// `text/plain` bodies are `String`s, checked against the string schema, both ways.
#[tokio::test]
async fn text_bodies_are_strings() {
    let (status, body) = send("text/plain; charset=utf-8", "héllo", "/notes").await;
    assert_eq!((status, body), (StatusCode::OK, serde_json::json!("HÉLLO")));
    let (status, _) = send("application/json", "\"hi\"", "/notes").await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let (status, problem) = send("text/plain", "this note is far too long", "/notes").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{problem}");
    let (status, _) = send("text/plain", "a # b", "/notes").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = send("text/plain", "", "/notes").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = send("text/plain", &b"\xff\xfe"[..], "/notes").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    // Any media type the spec lists with the schema; a `$ref`'d string schema is checked.
    let (status, _) = send("text/csv", "a,b", "/notes").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send("text/csv", "this csv is far too long", "/notes").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    // A string `enum`: one of its values.
    let request = Request::put("/mood").header("content-type", "text/plain").body(Body::from("sad")).unwrap();
    assert_eq!(router(Arc::new(App)).oneshot(request).await.unwrap().status(), StatusCode::NO_CONTENT);
    let request = Request::put("/mood").header("content-type", "text/plain").body(Body::from("meh")).unwrap();
    assert_eq!(router(Arc::new(App)).oneshot(request).await.unwrap().status(), StatusCode::UNPROCESSABLE_ENTITY);
    // `text/*` takes any text.
    let request = Request::put("/anytext").header("content-type", "text/markdown").body(Body::from("# hi")).unwrap();
    assert_eq!(router(Arc::new(App)).oneshot(request).await.unwrap().status(), StatusCode::NO_CONTENT);
    let request = Request::put("/anytext").header("content-type", "application/json").body(Body::from("1")).unwrap();
    assert_eq!(router(Arc::new(App)).oneshot(request).await.unwrap().status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let AnyTextResponse::NoContent = client().default().any_text(AnyTextRequest { body: Some("x".into()) }).await.unwrap();
    let NoteResponse::Ok(shouted) = client().default().note(NoteRequest { body: "quiet".into() }).await.unwrap();
    assert_eq!(shouted, "QUIET");
}

#[tokio::test]
async fn the_client_sends_forms_and_files() {
    let LoginResponse::Ok(body) = client()
        .default()
        .login(LoginRequest { body: LoginBody { username: "a&b c".into(), password: "=%".into(), remember: Some(false), scopes: vec![] } })
        .await
        .unwrap();
    assert_eq!((body.user.as_deref(), body.remember), (Some("a&b c:=%:"), Some(false)));

    let form = UploadForm {
        title: "t".into(),
        count: Some(7),
        file: Upload::new(b"bytes\r\n--crabspec".to_vec()).with_filename("quote\".bin").with_content_type("application/x-thing"),
        attachments: Some(vec![Upload::new(Bytes::from_static(b"1")).with_filename("one"), Upload::new(Bytes::from_static(b"2"))]),
        meta: Some(Owner { name: Some("Ann".into()), phone: None }),
        pairs: None,
    };
    let UploadResponse::Ok(summary) = client().default().upload(UploadRequest { body: form }).await.unwrap();
    assert_eq!(summary.title.as_deref(), Some("t"));
    assert_eq!(summary.count, Some(7));
    assert_eq!(summary.filename.as_deref(), Some("quote%22.bin"));
    assert_eq!(summary.content_type.as_deref(), Some("application/x-thing"));
    assert_eq!(summary.text.as_deref(), Some("bytes\r\n--crabspec"));
    assert_eq!(summary.attachments, Some(vec!["one=1".to_string(), "attachments=2".to_string()]));
    assert_eq!(summary.meta_name.as_deref(), Some("Ann"));

    // XML with the spec's names both ways: sent, and read back from an XML-only response.
    let pet = XmlPet { alias: None, code: None, id: Some(3), name: "Mo".into(), tags: Some(vec!["t".into()]), photos: Some(vec!["p".into(), "q".into()]), parent: Some(Box::new(XmlPet { alias: None, code: None, id: None, name: "P".into(), tags: None, photos: None, parent: None, counts: None })), counts: Some([("a".to_string(), vec![1, 2]), ("b".to_string(), vec![3])].into_iter().collect()) };
    let CreateXmlPetResponse::Ok(back) = client().default().create_xml_pet(CreateXmlPetRequest { body: pet.clone() }).await.unwrap();
    assert_eq!(back, pet);
    let OneXmlPetResponse::Ok(one) = client().default().one_xml_pet(OneXmlPetRequest {}).await.unwrap();
    assert_eq!((one.id, one.name.as_str(), one.tags.as_deref().map(<[String]>::len)), (Some(7), "Rex & Co", Some(2)));
    assert_eq!(one.parent.map(|p| p.name), Some("Mum".to_string()));
    let XmlPetNamesResponse::Ok(names) = client().default().xml_pet_names(XmlPetNamesRequest {}).await.unwrap();
    assert_eq!(names, ["a", "b"]);

    // An XML-only operation is called with XML.
    let one = Pet { name: "A&B <c>".into(), age: 1, weight: Some(2.5), vaccinated: Some(true), tags: Some(vec!["x".into(), "y".into()]), nickname: Presence::Absent, ids: Some(vec![Some(1), None, Some(2)]), owner: Some(Owner { name: Some("Ann".into()), phone: None }), scores: None, visits: Some(vec![Visit { day: 3 }]) };
    let ImportPetsResponse::Ok(back) = client().default().import_pets(ImportPetsRequest { body: vec![one.clone(), one.clone()] }).await.unwrap();
    assert_eq!(back, vec![one.clone(), one]);

    // A pet goes as JSON (the operation takes both); nullable `null` survives.
    let pet = Pet { name: "Rex".into(), age: 2, weight: None, vaccinated: None, tags: Some(vec!["a".into()]), nickname: Presence::Null, ids: None, owner: None, scores: None, visits: None };
    let CreatePetResponse::Ok(back) = client().default().create_pet(CreatePetRequest { body: pet.clone() }).await.unwrap();
    assert_eq!(back, pet);
}

#[tokio::test]
async fn server_sent_events_arrive_one_by_one() {
    // In process, the default `Transport::open` reads the whole body first.
    let mut events = client().default().events_events(EventsRequest { topic: Some("cats".into()) }).await.unwrap();
    let first = events.next_event().await.unwrap().unwrap();
    assert_eq!((first.event.as_str(), first.data.as_str(), first.id.as_deref()), ("greeting", "hello cats", None));
    let second = events.next_event().await.unwrap().unwrap();
    assert_eq!((second.event.as_str(), second.id.as_deref()), ("message", Some("2")));
    #[derive(serde::Deserialize)]
    struct N { n: i64 }
    assert_eq!(second.json::<N>().unwrap().n, 1);
    assert!(events.next_event().await.unwrap().is_none());
    // Line breaks in data become `data:` lines, joined with `\n` again.
    let mut events = client().default().events_events(EventsRequest { topic: Some("lines".into()) }).await.unwrap();
    events.next_event().await.unwrap().unwrap();
    events.next_event().await.unwrap().unwrap();
    let third = events.next_event().await.unwrap().unwrap();
    assert_eq!((third.data.as_str(), third.retry), ("a\nb\nc\n", Some(1500)));
    // Fields that would break the stream are refused.
    assert!(rt::SseEvent::new("x").event("a\nb").is_err());
    assert!(rt::SseEvent::new("x").id("a\0").is_err());
    // Another status is an error with its body.
    let missing = client().default().events_events(EventsRequest { topic: Some("missing".into()) }).await;
    assert!(matches!(missing, Err(ClientError::UnexpectedStatus { status, .. }) if status == 404));
}

#[tokio::test]
async fn reqwest_streams_events_from_a_stream_that_stays_open() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(Arc::new(App))).await.unwrap() });
    let client = Client::new(format!("http://{address}"));
    let mut events = client.default().events_events(EventsRequest { topic: Some("forever".into()) }).await.unwrap();
    let read = async {
        let first = events.next_event().await.unwrap().unwrap();
        let second = events.next_event().await.unwrap().unwrap();
        (first.data, second.data)
    };
    let (first, second) = tokio::time::timeout(std::time::Duration::from_secs(10), read).await.expect("events arrive before the stream ends");
    assert_eq!((first.as_str(), second.as_str()), ("hello forever", "{\"n\":1}"));
    // The sender sees the client go.
    drop(events);
    let closed = async {
        while !CLOSED.load(std::sync::atomic::Ordering::SeqCst) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), closed).await.expect("the sender sees the client go");
}

#[tokio::test]
async fn the_client_streams_files_from_disk() {
    let path = std::env::temp_dir().join(format!("crabspec-send-{}.txt", std::process::id()));
    std::fs::write(&path, "from disk\r\n--x").unwrap();
    let form = |file: Upload| UploadForm {
        title: "t".into(),
        count: None,
        file,
        attachments: Some(vec![Upload::from_path(&path).unwrap().with_filename("a"), Upload::new(b"mem".to_vec()).with_filename("b")]),
        meta: None,
        pairs: None,
    };
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    // In process: the default `send_stream` reads the files into memory.
    let UploadResponse::Ok(summary) = client().default().upload(UploadRequest { body: form(Upload::from_path(&path).unwrap()) }).await.unwrap();
    assert_eq!((summary.text.as_deref(), summary.filename.as_deref()), (Some("from disk\r\n--x"), Some(name.as_str())));
    assert_eq!(summary.attachments, Some(vec!["a=from disk\r\n--x".to_string(), "b=mem".to_string()]));
    // Over TCP, reqwest streams them, here to the server that saves them to disk.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router(Arc::new(App))).await.unwrap() });
    let tcp = Client::new(format!("http://{address}"));
    let DiskUploadResponse::Ok(summary) = tcp.default().disk_upload(DiskUploadRequest { body: form(Upload::from_path(&path).unwrap()) }).await.unwrap();
    assert_eq!(summary.text.as_deref(), Some("from disk\r\n--x"));
    assert_eq!(summary.attachments, Some(vec!["a=from disk\r\n--x".to_string(), "b=mem".to_string()]));
    // A file that changed size since `from_path` is refused, and files of yours stay.
    let stale = form(Upload::from_path(&path).unwrap());
    std::fs::write(&path, "x").unwrap();
    assert!(tcp.default().disk_upload(DiskUploadRequest { body: stale }).await.is_err());
    assert!(path.exists());
    std::fs::remove_file(&path).unwrap();
}

#[tokio::test]
async fn typed_events_parse_their_data() {
    let mut ticks = client().default().ticks_events(TicksRequest {}).await.unwrap();
    let first = ticks.next_event().await.unwrap().unwrap();
    assert_eq!((first.event.as_str(), first.data.count, first.data.label.as_deref()), ("tick", 1, Some("t1")));
    assert_eq!(ticks.next_event().await.unwrap().unwrap().data.count, 2);
    assert!(matches!(ticks.next_event().await, Err(ClientError::Decode { .. })));
    assert_eq!(ticks.next_event().await.unwrap().unwrap().data.count, 3);
    assert!(ticks.next_event().await.unwrap().is_none());
}

#[test]
fn a_file_outside_multipart_is_text() {
    let json = serde_json::to_string(&Upload::new(b"hi".to_vec()).with_filename("x")).unwrap();
    assert_eq!(json, "\"hi\"");
    let back: Upload = serde_json::from_str("\"hi\"").unwrap();
    assert_eq!((&back.bytes[..], back.filename), (&b"hi"[..], None));
}
"###;

const CLIENT_ONLY: &str = r###"
use std::sync::{Arc, Mutex};

use bytes::Bytes;
use http::{Request, Response};
use CRATE::client::*;
use CRATE::models::*;
use CRATE::rt::Upload;

/// Records what the client sent and answers with an empty JSON object.
fn client(seen: Arc<Mutex<Option<Request<Bytes>>>>) -> Client<impl Transport> {
    Client::with_transport(
        move |request: Request<Bytes>| {
            let seen = seen.clone();
            async move {
                *seen.lock().unwrap() = Some(request);
                Ok(Response::builder().status(200).header("content-type", "application/json").body(Bytes::from_static(b"{}")).unwrap())
            }
        },
        "http://localhost/",
    )
}

/// Answers with `BODY`, one byte per chunk, as a streaming transport would.
struct Trickle;

const BODY: &[u8] = b"\xEF\xBB\xBF: a comment\r\nretry: 1500\r\nevent: first\rdata: one\r\ndata:two\r\n\r\nid: 7\ndata: {\"x\": 1}\n\nevent: ignored\n\ndata: cut off";

struct Bytewise(usize);

impl ChunkSource for Bytewise {
    fn next_chunk(&mut self) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<Bytes>, ClientError>> + Send + '_>> {
        Box::pin(async move {
            let i = self.0;
            self.0 += 1;
            Ok(BODY.get(i).map(|b| Bytes::copy_from_slice(&[*b])))
        })
    }
}

impl Transport for Trickle {
    async fn send(&self, _: Request<Bytes>) -> Result<Response<Bytes>, ClientError> {
        unreachable!("events are opened")
    }

    async fn open(&self, request: Request<Bytes>) -> Result<Response<ByteStream>, ClientError> {
        assert_eq!(request.headers()["accept"], "text/event-stream");
        Ok(Response::builder().status(200).header("content-type", "text/event-stream; charset=utf-8").body(ByteStream::chunks(Bytewise(0))).unwrap())
    }
}

#[tokio::test]
async fn events_parse_across_chunks_and_line_ends() {
    let client = Client::with_transport(Trickle, "http://localhost/");
    let mut events = client.default().events_events(EventsRequest { topic: None }).await.unwrap();
    let first = events.next_event().await.unwrap().unwrap();
    assert_eq!(first, Event { event: "first".into(), data: "one\ntwo".into(), id: None, retry: Some(1500) });
    let second = events.next_event().await.unwrap().unwrap();
    assert_eq!((second.event.as_str(), second.data.as_str(), second.id.as_deref()), ("message", "{\"x\": 1}", Some("7")));
    // An event without data isn't one; an unfinished event at the end is dropped.
    assert!(events.next_event().await.unwrap().is_none());
}

#[tokio::test]
async fn forms_are_urlencoded() {
    let seen = Arc::new(Mutex::new(None));
    client(seen.clone()).default().login(LoginRequest { body: LoginBody { username: "a b&c".into(), password: "é".into(), remember: Some(true), scopes: vec!["s".into()] } }).await.unwrap();
    let request = seen.lock().unwrap().take().unwrap();
    assert_eq!(request.headers()["content-type"], "application/x-www-form-urlencoded");
    assert_eq!(&request.body()[..], b"password=%C3%A9&remember=true&scopes=s&username=a+b%26c");
}

#[tokio::test]
async fn multipart_has_one_part_per_field_and_file() {
    let seen = Arc::new(Mutex::new(None));
    let form = UploadForm {
        title: "t".into(),
        count: None,
        file: Upload::new(b"data".to_vec()).with_filename("f.bin"),
        attachments: None,
        meta: Some(Owner { name: Some("Ann".into()), phone: None }),
        pairs: None,
    };
    client(seen.clone()).default().upload(UploadRequest { body: form }).await.unwrap();
    let request = seen.lock().unwrap().take().unwrap();
    let content_type = request.headers()["content-type"].to_str().unwrap().to_string();
    let boundary = content_type.strip_prefix("multipart/form-data; boundary=").unwrap();
    let expected = format!(
        // Fields in the order `serde_json` keeps them (sorted).
        "--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"f.bin\"\r\nContent-Type: application/octet-stream\r\n\r\ndata\r\n--{b}\r\nContent-Disposition: form-data; name=\"meta\"\r\nContent-Type: application/json\r\n\r\n{{\"name\":\"Ann\"}}\r\n--{b}\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nt\r\n--{b}--\r\n",
        b = boundary
    );
    assert_eq!(String::from_utf8_lossy(request.body()), expected);
}
"###;
