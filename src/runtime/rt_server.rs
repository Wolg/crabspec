use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

// ------------------------------------------------------------------------------ security

/// What a `Security` method returns when it does not accept a credential.
#[derive(Debug, Clone)]
pub enum AuthError {
    /// Not this scheme's credential (e.g. a token meant for another scheme sharing the
    /// `Authorization` header): the next alternative in the spec is tried. It does not make
    /// the request anonymous: anonymous access needs a request with no credentials at all.
    Missing,
    /// The credential is wrong: `401 Unauthorized` immediately. Never falls back to anonymous.
    Invalid,
    /// The credential is fine but not allowed here (e.g. missing scopes): `403 Forbidden`.
    Forbidden,
    /// The check itself failed (the session store is down): `500`, with the error attached to
    /// the response as an [`ErrorSource`] for logging. Use [`AuthError::internal`].
    Internal(ErrorSource),
}

impl AuthError {
    /// An [`AuthError::Internal`] from any error, e.g. `.map_err(AuthError::internal)?`.
    pub fn internal(error: impl std::error::Error + Send + Sync + 'static) -> Self {
        AuthError::Internal(ErrorSource(std::sync::Arc::new(error)))
    }
}

/// The error behind a `500`, attached to the response's extensions and never sent to the
/// client. Log it in a layer:
///
/// ```ignore
/// let app = router(service).layer(axum::middleware::map_response(|response: Response| async move {
///     if let Some(rt::ErrorSource(error)) = response.extensions().get::<rt::ErrorSource>() {
///         tracing::error!(%error, "request failed");
///     }
///     response
/// }));
/// ```
#[derive(Debug, Clone)]
pub struct ErrorSource(pub std::sync::Arc<dyn std::error::Error + Send + Sync>);

/// `500` with `error` attached as an [`ErrorSource`].
#[doc(hidden)]
pub fn internal_error(error: ErrorSource) -> Response {
    let mut response = json(StatusCode::INTERNAL_SERVER_ERROR, &TitleBody { title: "internal server error", errors: &[] });
    response.extensions_mut().insert(error);
    response
}

/// Whether `granted` contains every scope in `required`.
pub fn has_scopes<S: AsRef<str>>(required: &[&str], granted: &[S]) -> bool {
    required.iter().all(|r| granted.iter().any(|g| g.as_ref() == *r))
}

/// Compares secrets in time that depends only on their lengths, not on where they differ.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The credential of an `Authorization: <scheme> <credential>` header, matching the scheme
/// case-insensitively. Empty credentials count as absent.
#[doc(hidden)]
pub fn authorization<'a>(headers: &'a HeaderMap, scheme: &str) -> Option<&'a str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?.trim();
    let (given, credential) = value.split_once(' ')?;
    let credential = credential.trim();
    (given.eq_ignore_ascii_case(scheme) && !credential.is_empty()).then_some(credential)
}

/// `Authorization: Basic <base64(user:pass)>`. `Some(Err(()))` means a Basic header that does
/// not decode, which is answered as an invalid credential, not as an absent one.
#[allow(clippy::result_unit_err)]
#[doc(hidden)]
pub fn basic_credentials(headers: &HeaderMap) -> Option<Result<(String, String), ()>> {
    let encoded = authorization(headers, "Basic")?;
    Some(
        decode_base64(encoded)
            .and_then(|bytes| String::from_utf8(bytes).map_err(|_| ()))
            .and_then(|text| {
                let (user, pass) = text.split_once(':').ok_or(())?;
                Ok((user.to_string(), pass.to_string()))
            }),
    )
}

fn decode_base64(input: &str) -> Result<Vec<u8>, ()> {
    fn value(c: u8) -> Result<u32, ()> {
        Ok(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(()),
        } as u32)
    }
    let trimmed = input.trim_end_matches('=');
    if input.len() & 3 != 0 || input.len() - trimmed.len() > 2 {
        return Err(());
    }
    let mut out = Vec::with_capacity(trimmed.len() * 3 / 4);
    for chunk in trimmed.as_bytes().chunks(4) {
        let mut acc = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            acc |= value(c)? << (18 - 6 * i);
        }
        // Reject non-canonical encodings: bits past the last whole byte must be zero, so
        // each credential has exactly one encoding.
        let unused_bits = match chunk.len() {
            2 => 0x00_ff_ff,
            3 => 0x00_00_ff,
            _ => 0,
        };
        if acc & unused_bits != 0 {
            return Err(());
        }
        let bytes = acc.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Ok(out)
}

#[doc(hidden)]
pub fn header_key<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok().filter(|v| !v.is_empty())
}

#[doc(hidden)]
pub fn query_key<'a>(query: &'a [(String, String)], name: &str) -> Option<&'a str> {
    first(query, name).filter(|v| !v.is_empty())
}

#[doc(hidden)]
pub fn cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.split_once('='))
        // Tolerate whitespace around the name and value (`session = abc`).
        .find(|(k, _)| k.trim() == name)
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
}

/// A cookie parameter's value, empty or not (`name=` is the empty string, not absent).
#[doc(hidden)]
pub fn cookie_param<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| k.trim() == name)
        .map(|(_, v)| v.trim())
}

/// Whether a cookie with this name was sent at all, empty or not. A `Cookie` header that
/// isn't valid text counts as sent, so it can't be used to slip past authentication.
#[doc(hidden)]
pub fn cookie_sent(headers: &HeaderMap, name: &str) -> bool {
    headers.get_all(header::COOKIE).iter().any(|v| match v.to_str() {
        Ok(text) => text.split(';').any(|pair| pair.split('=').next().map(str::trim) == Some(name)),
        Err(_) => true,
    })
}

/// `401 Unauthorized`, with a `WWW-Authenticate` challenge per HTTP scheme the operation
/// accepts (e.g. `Bearer`, `Basic realm="api"`).
#[doc(hidden)]
pub fn unauthorized<R: ProblemRenderer>(renderer: &R, challenges: &'static [&'static str]) -> Response {
    let mut problem = Problem::new(ProblemKind::Unauthenticated, StatusCode::UNAUTHORIZED, "authentication required");
    problem.challenges = challenges;
    reject(renderer, problem)
}

#[doc(hidden)]
pub fn auth_failed<R: ProblemRenderer>(renderer: &R, error: AuthError, challenges: &'static [&'static str]) -> Response {
    match error {
        AuthError::Forbidden => reject(renderer, Problem::new(ProblemKind::Forbidden, StatusCode::FORBIDDEN, "not allowed")),
        AuthError::Missing | AuthError::Invalid => unauthorized(renderer, challenges),
        AuthError::Internal(error) => internal_error(error),
    }
}

/// What a handler gets besides its typed request: who is calling, the rest of the HTTP
/// request, and a way to add response headers the spec doesn't declare.
///
/// `auth` is your `Security::Principal` for operations that require authentication,
/// `Option<Principal>` where the spec also allows anonymous access, and `()` without
/// security. `parts` holds the method, URI, headers and extensions, e.g. a request id or
/// a span set by a tower layer, or a header the spec doesn't declare.
#[derive(Debug, Clone)]
pub struct Ctx<A = ()> {
    pub auth: A,
    pub parts: axum::http::request::Parts,
    extra_headers: std::sync::Arc<std::sync::Mutex<HeaderMap>>,
}

impl<A> Ctx<A> {
    /// A context for `auth` and the given request parts.
    pub fn new(auth: A, parts: axum::http::request::Parts) -> Self {
        Ctx { auth, parts, extra_headers: Default::default() }
    }

    /// A context for `auth` with an empty `GET /` request, for calling handlers in tests.
    pub fn from_auth(auth: A) -> Self {
        let (parts, ()) = axum::http::Request::new(()).into_parts();
        Self::new(auth, parts)
    }

    /// Adds a header the spec doesn't declare (`Set-Cookie`, `Cache-Control`, ...) to the
    /// response, whatever the handler returns.
    pub fn add_response_header(&self, name: HeaderName, value: HeaderValue) {
        self.extra_headers.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).append(name, value);
    }

    /// The headers added with [`Ctx::add_response_header`], for the generated handler.
    #[doc(hidden)]
    pub fn response_headers(&self) -> std::sync::Arc<std::sync::Mutex<HeaderMap>> {
        self.extra_headers.clone()
    }
}

/// Appends the handler's extra headers to its response.
#[doc(hidden)]
pub fn with_extra_headers(mut response: Response, extra: &std::sync::Mutex<HeaderMap>) -> Response {
    let mut extra = extra.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // `drain` names only the first value of each header: later ones come with `None`.
    let mut current = None;
    for (name, value) in extra.drain() {
        if let Some(name) = name {
            current = Some(name);
        }
        if let Some(name) = &current {
            response.headers_mut().append(name.clone(), value);
        }
    }
    response
}

/// Reads a request body, after authentication when the operation is secured, through axum's
/// `Bytes` extractor: the size limit is axum's `DefaultBodyLimit` (2 MB unless you change it
/// with that layer). Rejections are answered in crabspec's JSON format.
#[doc(hidden)]
pub async fn read_body(parts: &axum::http::request::Parts, body: Body) -> Result<Bytes, Problem> {
    use axum::extract::FromRequest;
    let request = axum::http::Request::from_parts(parts.clone(), body);
    Bytes::from_request(request, &()).await.map_err(|rejection| {
        let kind = if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE { ProblemKind::BodyTooLarge } else { ProblemKind::UnreadableBody };
        Problem::new(kind, rejection.status(), rejection.body_text())
    })
}

// ------------------------------------------------------------------------------ observability

/// Which operation a request was routed to, for logs, traces and metrics.
///
/// The generated handler inserts it (and the generated `Operation` enum value) into the
/// request's extensions before authentication runs, so `ctx.parts.extensions` has it, and
/// into the response's extensions, whatever the response, so any tower layer or `from_fn`
/// middleware can read it once the inner service returns:
///
/// ```ignore
/// let app = router(service).layer(axum::middleware::from_fn(|request: Request, next: Next| async move {
///     let response = next.run(request).await;
///     if let Some(operation) = response.extensions().get::<rt::OperationInfo>() {
///         tracing::info!(operation = operation.id, route = operation.template, status = %response.status());
///     }
///     response
/// }));
/// ```
///
/// Middleware wraps the handler, so it can't see what the handler inserts into the request.
/// To know the operation before calling `next`, look it up from axum's `MatchedPath`
/// with the generated `Operation::from_route(method, matched_path)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OperationInfo {
    /// The spec's `operationId`, or `<method> <path>` when it has none.
    pub id: &'static str,
    /// The HTTP method, upper case: `"GET"`.
    pub method: &'static str,
    /// The path as the spec writes it: `"/pets/{petId}"`.
    pub template: &'static str,
    /// The route axum matched (what `MatchedPath` shows, without a `nest` prefix). Usually
    /// the same as `template`; it differs where crabspec had to adjust the path to route it
    /// (see the generated `router`).
    pub route: &'static str,
    /// The operation's first tag in the spec, if it has one.
    pub tag: Option<&'static str>,
    /// The trait the operation belongs to: `"PetsApi"`.
    pub api: &'static str,
}

// --------------------------------------------------------------------------- end observability

// ------------------------------------------------------------------------------ http

/// A request crabspec rejected before your handler ran: a parameter or body that doesn't match
/// the spec, a body that can't be read, or failed authentication.
///
/// By default it is answered as `{"title": ..., "errors": [{"path", "message"}]}` (see
/// [`DefaultRenderer`]). Pass a [`ProblemRenderer`] to the generated `router_with_problems`
/// to answer it your own way.
#[derive(Debug)]
#[non_exhaustive]
pub struct Problem {
    /// The status crabspec answers with: 400, 401, 403, 404, 413, 415 or 422 (or another 4xx
    /// for a body that can't be read).
    pub status: StatusCode,
    pub kind: ProblemKind,
    /// A one-line summary, e.g. `request body failed validation` or
    /// ``invalid query parameter `limit`: expected an integer, got `abc` ``.
    pub title: String,
    /// One entry per problem value. Parameter problems (missing, malformed or invalid) and
    /// body problems past parsing (shape and constraints) have entries; the others don't.
    pub errors: Vec<ValidationError>,
    /// For `401`: the `WWW-Authenticate` challenges of the schemes the operation accepts.
    /// They are added to the rendered response when it is still a `401` and the renderer
    /// didn't set `WWW-Authenticate` itself.
    pub challenges: &'static [&'static str],
}

/// Why a request was rejected. Each kind has one status, except [`ProblemKind::UnreadableBody`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProblemKind {
    /// `400`: the URL can't be decoded (e.g. a path parameter that isn't UTF-8 once
    /// percent-decoded). Answered as plain text by default, as axum does.
    MalformedUri,
    /// `400`: a required path, query, header or cookie parameter is missing.
    MissingParameter,
    /// `400`: a parameter doesn't parse into its type.
    MalformedParameter,
    /// `400`: parameters parsed but break the spec's constraints.
    InvalidParameters,
    /// `404`: a path segment lacks the literal text around its parameter (`{sid}.json`).
    NotFound,
    /// `401`: no acceptable credential.
    Unauthenticated,
    /// `403`: the credential is valid but not allowed.
    Forbidden,
    /// `413`: the body is larger than axum's `DefaultBodyLimit`.
    BodyTooLarge,
    /// The body could not be read (another status from axum's body extractor).
    UnreadableBody,
    /// `400`: a required JSON body is missing.
    MissingBody,
    /// `400`: the body isn't valid JSON.
    MalformedBody,
    /// `415`: a JSON body without a JSON `Content-Type`.
    UnsupportedMediaType,
    /// `422`: valid JSON of the wrong shape (missing field, wrong type, unknown property).
    BodyMismatch,
    /// `422`: the body parsed but breaks the spec's constraints.
    InvalidBody,
    /// `500`: a handler's response body breaks the spec (only with [`ValidateResponses`]).
    InvalidResponse,
}

impl Problem {
    pub fn new(kind: ProblemKind, status: StatusCode, title: impl Into<String>) -> Self {
        Problem { status, kind, title: title.into(), errors: Vec::new(), challenges: &[] }
    }

    /// A rejection from axum's own extractors (path and query decoding).
    #[doc(hidden)]
    pub fn uri(status: StatusCode, text: String) -> Self {
        Problem::new(ProblemKind::MalformedUri, status, text)
    }

    /// Whether crabspec's default body lists `errors`: parameter parse problems already name
    /// the parameter and the problem in the title.
    fn lists_errors(&self) -> bool {
        !matches!(self.kind, ProblemKind::MissingParameter | ProblemKind::MalformedParameter)
    }
}

/// crabspec's default body for a [`Problem`]: `{"title", "errors"?}`.
impl Serialize for Problem {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let errors: &[ValidationError] = if self.lists_errors() { &self.errors } else { &[] };
        TitleBody { title: &self.title, errors }.serialize(s)
    }
}

#[derive(Serialize)]
struct TitleBody<'a> {
    title: &'a str,
    #[serde(skip_serializing_if = "<[ValidationError]>::is_empty")]
    errors: &'a [ValidationError],
}

/// The default rendering: JSON (plain text for [`ProblemKind::MalformedUri`]), with the
/// `WWW-Authenticate` challenges of a `401`.
impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let mut response = if self.kind == ProblemKind::MalformedUri {
            (self.status, self.title).into_response()
        } else {
            json(self.status, &self)
        };
        add_challenges(&mut response, self.challenges);
        response
    }
}

fn add_challenges(response: &mut Response, challenges: &[&str]) {
    for challenge in challenges {
        if let Ok(value) = HeaderValue::from_str(challenge) {
            response.headers_mut().append(header::WWW_AUTHENTICATE, value);
        }
    }
}

/// Turns the requests crabspec rejects ([`Problem`]s) into responses. Pass one to the
/// generated `router_with_problems(service, renderer)`; `router(service)` uses
/// [`DefaultRenderer`].
///
/// It is called only for rejections, so it costs nothing on requests that pass. Closures
/// `Fn(Problem) -> Response` implement it:
///
/// ```ignore
/// let app = server::router_with_problems(Arc::new(app), |problem: rt::Problem| {
///     (problem.status, axum::Json(serde_json::json!({ "message": problem.title }))).into_response()
/// });
/// ```
///
/// It doesn't see what your handlers return (`type Error` and response variants are yours
/// already), nor a `500` from a failing `Security` method.
pub trait ProblemRenderer: Send + Sync + 'static {
    fn render(&self, problem: Problem) -> Response;

    /// Whether handlers' JSON response bodies are checked against the spec before they are
    /// sent; one that fails is replaced by a `500` [`ProblemKind::InvalidResponse`]. Off by
    /// default: wrap the renderer in [`ValidateResponses`] (in tests, or in staging).
    fn validate_responses(&self) -> bool {
        false
    }
}

/// Turns on response validation for a renderer: `router_with_problems(app,
/// rt::ValidateResponses(rt::DefaultRenderer))`. A handler's JSON body that breaks the spec
/// (a missing required field can't happen in Rust, but a `maxLength`, a `pattern` or an
/// `enum` in a string can) is answered with a `500` listing what is wrong, rendered by `R`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidateResponses<R>(pub R);

impl<R: ProblemRenderer> ProblemRenderer for ValidateResponses<R> {
    fn render(&self, problem: Problem) -> Response {
        self.0.render(problem)
    }

    fn validate_responses(&self) -> bool {
        true
    }
}

thread_local! {
    /// While a response is built with validation on: the errors found in its body.
    static RESPONSE_ERRORS: std::cell::RefCell<Option<Vec<ValidationError>>> = const { std::cell::RefCell::new(None) };
}

/// Builds a handler's response, checking its JSON body when the renderer asks for it.
#[doc(hidden)]
pub fn checked_response<R: ProblemRenderer>(renderer: &R, build: impl FnOnce() -> Response) -> Response {
    if !renderer.validate_responses() {
        return build();
    }
    let previous = RESPONSE_ERRORS.with(|e| e.borrow_mut().replace(Vec::new()));
    let response = build();
    let errors = RESPONSE_ERRORS.with(|e| std::mem::replace(&mut *e.borrow_mut(), previous)).unwrap_or_default();
    if errors.is_empty() {
        return response;
    }
    let mut problem = Problem::new(ProblemKind::InvalidResponse, StatusCode::INTERNAL_SERVER_ERROR, "response body failed validation");
    problem.errors = errors;
    reject(renderer, problem)
}

/// Checks a response body's root constraints (and, with a plan, `uniqueItems` on its JSON)
/// when [`checked_response`] asks for it.
#[doc(hidden)]
pub fn check_response<T: ?Sized>(body: &T, check: impl FnOnce(&T, &mut Vec<ValidationError>)) {
    RESPONSE_ERRORS.with(|e| {
        if let Some(errors) = e.borrow_mut().as_mut() {
            check(body, errors);
        }
    });
}

/// `uniqueItems` on a response body's JSON, for items Rust values don't compare exactly.
fn check_response_plan<T: Serialize + ?Sized>(body: &T, plan: Option<&'static UniquePlan>) {
    RESPONSE_ERRORS.with(|e| {
        if let Some(errors) = e.borrow_mut().as_mut()
            && let Some(plan) = plan
            && let Ok(value) = serde_json::to_value(body)
            && let Err((path, message)) = plan.check(&value)
        {
            let mut segments = Vec::new();
            segments_from_str(&path, &mut segments);
            errors.push(ValidationError { path: format!("response{}", dotted(&path)), message, location: None, segments, code: ErrorCode::UniqueItems });
        }
    });
}

/// A JSON response, its body checked when [`checked_response`] asks for it.
#[doc(hidden)]
pub fn json_checked<T: Serialize + Validate>(status: StatusCode, body: &T, plan: Option<&'static UniquePlan>, check: impl FnOnce(&T, &mut Vec<ValidationError>)) -> Response {
    validate_response(body, plan, check);
    json(status, body)
}

/// Checks a response body (root constraints, `uniqueItems`, the model's own checks) when
/// [`checked_response`] asks for it.
#[doc(hidden)]
pub fn validate_response<T: Serialize + Validate>(body: &T, plan: Option<&'static UniquePlan>, check: impl FnOnce(&T, &mut Vec<ValidationError>)) {
    let on = RESPONSE_ERRORS.with(|e| e.borrow().is_some());
    if !on {
        return;
    }
    let before = RESPONSE_ERRORS.with(|e| e.borrow().as_ref().map_or(0, Vec::len));
    check_response(body, check);
    check_response_plan(body, plan);
    RESPONSE_ERRORS.with(|e| {
        if let Some(errors) = e.borrow_mut().as_mut() {
            let checked = errors.len() > before;
            body.validate_at(&Path::Root("response"), errors);
            if checked {
                let mut seen = std::collections::HashSet::new();
                errors.retain(|e| seen.insert((e.path.clone(), e.message.clone())));
            }
        }
    });
}

/// crabspec's own error body: `{"title", "errors": [{"path", "message"}]}` (plain text for
/// [`ProblemKind::MalformedUri`]).
#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultRenderer;

impl ProblemRenderer for DefaultRenderer {
    #[inline]
    fn render(&self, problem: Problem) -> Response {
        problem.into_response()
    }
}

/// Laravel's validation error body, for clients written against a Laravel API (and for ports
/// of one): `{"message": "The title field is required. (and 1 more error)", "errors":
/// {"title": ["The title field is required."], "tags.1": ["The tags.1 field must be at most 3
/// characters long."]}}`.
///
/// - Missing, malformed and invalid parameters and bodies answer `422`, as Laravel's
///   validator does, with each field under its dotted name (`filter.user_id`, `items.0.name`).
///   A problem with a body's root value is under `body`.
/// - `401` answers `{"message": "Unauthenticated."}` and `403` `{"message": "This action is
///   unauthorized."}`, Laravel's texts.
/// - Everything else (`400` for a body that isn't JSON, `404`, `413`, `415`) answers
///   `{"message": ...}` with crabspec's status.
#[derive(Debug, Clone, Copy, Default)]
pub struct LaravelRenderer;

impl ProblemRenderer for LaravelRenderer {
    fn render(&self, problem: Problem) -> Response {
        let mut errors: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
        let mut first = None;
        let mut count = 0;
        for error in &problem.errors {
            if error.code == ErrorCode::TooManyErrors {
                continue;
            }
            let key = if error.segments.is_empty() {
                "body".to_string()
            } else {
                error.segments.iter().map(ToString::to_string).collect::<Vec<_>>().join(".")
            };
            let field = key.replace('_', " ");
            let message = match error.code {
                ErrorCode::Required => format!("The {field} field is required."),
                ErrorCode::UnknownProperty => format!("The {field} field is prohibited."),
                _ if error.message.starts_with("must ") || error.message.starts_with("is ") => {
                    format!("The {field} field {}.", error.message.trim_end_matches('.'))
                }
                _ => format!("The {field} field is invalid: {}.", error.message.trim_end_matches('.')),
            };
            first.get_or_insert_with(|| message.clone());
            count += 1;
            errors.entry(key).or_default().push(message);
        }
        let validation = matches!(
            problem.kind,
            ProblemKind::MissingParameter | ProblemKind::MalformedParameter | ProblemKind::InvalidParameters | ProblemKind::MissingBody | ProblemKind::BodyMismatch | ProblemKind::InvalidBody
        );
        let (status, body) = match problem.kind {
            _ if validation => {
                let message = match (first, count) {
                    (None, _) => problem.title,
                    (Some(first), 1) => first,
                    (Some(first), n) => format!("{first} (and {} more error{})", n - 1, if n == 2 { "" } else { "s" }),
                };
                (StatusCode::UNPROCESSABLE_ENTITY, serde_json::json!({ "message": message, "errors": errors }))
            }
            ProblemKind::Unauthenticated => (problem.status, serde_json::json!({ "message": "Unauthenticated." })),
            ProblemKind::Forbidden => (problem.status, serde_json::json!({ "message": "This action is unauthorized." })),
            _ => (problem.status, serde_json::json!({ "message": problem.title })),
        };
        (status, axum::Json(body)).into_response()
    }
}

impl<F: Fn(Problem) -> Response + Send + Sync + 'static> ProblemRenderer for F {
    fn render(&self, problem: Problem) -> Response {
        self(problem)
    }
}

/// Renders a rejection, adding a `401`'s challenges when the response is still a `401` and the
/// renderer didn't set `WWW-Authenticate` itself.
#[doc(hidden)]
pub fn reject<R: ProblemRenderer>(renderer: &R, problem: Problem) -> Response {
    let challenges = problem.challenges;
    let mut response = renderer.render(problem);
    if !challenges.is_empty() && response.status() == StatusCode::UNAUTHORIZED && !response.headers().contains_key(header::WWW_AUTHENTICATE) {
        add_challenges(&mut response, challenges);
    }
    response
}

/// The router's state: your service and the [`ProblemRenderer`].
#[doc(hidden)]
pub struct RouterState<S, R> {
    pub service: std::sync::Arc<S>,
    pub problems: R,
}

/// What an operation you have not implemented yet returns: `501 Not Implemented`.
#[derive(Debug, Clone, Copy)]
pub struct NotImplemented(pub &'static str);

/// A ready-made `type Error` for the generated traits.
///
/// Any `std::error::Error` converts into it with `?` (answering 500, with the details kept out
/// of the response), and unimplemented operations answer 501.
#[derive(Debug)]
pub struct Error {
    status: StatusCode,
    title: String,
    source: Option<ErrorSource>,
}

impl Error {
    pub fn new(status: StatusCode, title: impl Into<String>) -> Self {
        Error { status, title: title.into(), source: None }
    }

    /// The underlying error, if this came from `?`. It's never sent to the client; the
    /// response carries it as an [`ErrorSource`] extension, for a logging layer.
    pub fn source(&self) -> Option<&(dyn std::error::Error + Send + Sync)> {
        self.source.as_ref().map(|s| &*s.0)
    }
}

impl From<NotImplemented> for Error {
    fn from(e: NotImplemented) -> Self {
        Error::new(StatusCode::NOT_IMPLEMENTED, format!("{} is not implemented", e.0))
    }
}

impl<E: std::error::Error + Send + Sync + 'static> From<E> for Error {
    fn from(e: E) -> Self {
        Error { status: StatusCode::INTERNAL_SERVER_ERROR, title: "internal server error".into(), source: Some(ErrorSource(std::sync::Arc::new(e))) }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let mut response = json(self.status, &TitleBody { title: &self.title, errors: &[] });
        if let Some(source) = self.source {
            response.extensions_mut().insert(source);
        }
        response
    }
}

#[doc(hidden)]
pub fn json<T: Serialize + ?Sized>(status: StatusCode, body: &T) -> Response {
    match serde_json::to_vec(body) {
        Ok(bytes) => {
            let mut response = Response::new(Body::from(bytes));
            *response.status_mut() = status;
            response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
            response
        }
        Err(err) => text(StatusCode::INTERNAL_SERVER_ERROR, format!("failed to serialize response: {err}")),
    }
}

fn text(status: StatusCode, message: String) -> Response {
    let mut response = Response::new(Body::from(message));
    *response.status_mut() = status;
    response
}

/// A raw response with the spec's media type. A wildcard (`*/*`, `image/*`) or anything that
/// isn't `type/subtype` isn't a real `Content-Type`, so none is set.
#[doc(hidden)]
pub fn raw(status: StatusCode, content_type: &'static str, body: Body) -> Response {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    // A media type is `type/subtype` (parameters after `;`), with token characters only.
    let token = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(&b));
    let essence = content_type.split(';').next().unwrap_or_default().trim();
    let well_formed = essence.split_once('/').is_some_and(|(t, s)| token(t) && token(s));
    if well_formed
        && let Ok(value) = HeaderValue::from_str(content_type)
    {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    response
}

#[doc(hidden)]
pub fn empty(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}

#[doc(hidden)]
pub fn set_header(response: &mut Response, name: &'static str, value: &dyn fmt::Display) {
    match HeaderValue::try_from(value.to_string()) {
        Ok(value) => {
            response.headers_mut().insert(HeaderName::from_static(name), value);
        }
        Err(_) => *response = text(StatusCode::INTERNAL_SERVER_ERROR, format!("invalid value for response header `{name}`")),
    }
}

/// The status a range (`4XX`, `class` 4) or `default` (`class` 0) response may send: inside its
/// class, and not one of the operation's exact codes or (for `default`) its ranges, since a client
/// would read those back as the other response. `None` means the handler picked a status that
/// belongs to another response.
#[doc(hidden)]
pub fn declared_status(status: StatusCode, class: u16, exact: &[u16], ranges: &[u16]) -> Option<StatusCode> {
    let code = status.as_u16();
    let inside = class == 0 || code / 100 == class;
    (inside && !exact.contains(&code) && !ranges.contains(&(code / 100))).then_some(status)
}

/// A path parameter captured as `name`, with the literal text around it in its segment
/// (`{sid}.json` has suffix `.json`) checked and removed. A segment without that text isn't
/// this route: `404`.
#[doc(hidden)]
pub fn path_param<'a>(pairs: &'a [(String, String)], name: &str, prefix: &str, suffix: &str) -> Result<Option<&'a str>, Problem> {
    let Some(raw) = first(pairs, name) else { return Ok(None) };
    raw.strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(suffix))
        .filter(|value| !value.is_empty() || (prefix.is_empty() && suffix.is_empty()))
        .map(Some)
        .ok_or_else(|| Problem::new(ProblemKind::NotFound, StatusCode::NOT_FOUND, "not found"))
}

#[doc(hidden)]
pub fn first<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

#[doc(hidden)]
pub fn all<'a>(pairs: &'a [(String, String)], name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
    pairs.iter().filter(move |(k, _)| k == name).map(|(_, v)| v.as_str())
}

#[doc(hidden)]
pub fn header_value<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, Problem> {
    match headers.get(name) {
        None => Ok(None),
        Some(v) => v.to_str().map(Some).map_err(|_| {
            let mut problem = Problem::new(ProblemKind::MalformedParameter, StatusCode::BAD_REQUEST, format!("header `{name}` is not valid text"));
            problem.errors.push(ValidationError::new(&Path::Param(Location::Header, name), ErrorCode::Invalid, "is not valid text"));
            problem
        }),
    }
}

#[doc(hidden)]
pub fn missing(location: &str, name: &str) -> Problem {
    let mut problem = Problem::new(ProblemKind::MissingParameter, StatusCode::BAD_REQUEST, format!("missing required {location} parameter `{name}`"));
    problem.errors.push(ValidationError::new(&Path::Param(Location::from_name(location), name), ErrorCode::Required, "is required"));
    problem
}

/// A parameter that doesn't parse: `message` describes the value.
fn malformed(location: &str, name: &str, message: String) -> Problem {
    let mut problem = Problem::new(ProblemKind::MalformedParameter, StatusCode::BAD_REQUEST, format!("invalid {location} parameter `{name}`: {message}"));
    problem.errors.push(ValidationError::new(&Path::Param(Location::from_name(location), name), ErrorCode::Invalid, message));
    problem
}

/// Parses a parameter whose type is a string on the wire (strings, string enums).
#[doc(hidden)]
pub fn parse_string<T: DeserializeOwned>(location: &str, name: &str, raw: &str) -> Result<T, Problem> {
    text_string(raw).map_err(|message| malformed(location, name, message))
}

/// Parses a parameter whose type is a JSON scalar (numbers, booleans, integer enums).
#[doc(hidden)]
pub fn parse_scalar<T: DeserializeOwned>(location: &str, name: &str, raw: &str) -> Result<T, Problem> {
    scalar(raw).map_err(|message| malformed(location, name, message))
}

// ------------------------------------------------------------------------------ object parameters

/// How an object query parameter is spread over the query string.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub enum ObjectStyle<'a> {
    /// `style: deepObject`: `?filter[status]=paid&filter[user_id]=3`.
    Deep,
    /// `style: form, explode: true`: the properties are top-level keys (`?status=paid`).
    /// Keys other parameters claim are skipped: `claimed` (other parameters' names, query
    /// API keys, and properties only another exploded object declares) and `name[...]` for
    /// each deepObject parameter in `deep`.
    Exploded { claimed: &'a [&'a str], deep: &'a [&'a str] },
    /// `style: form, explode: false`: `?filter=status,paid,user_id,3`.
    Flat,
}

/// An object parameter's pairs, and whether the query mentions it at all.
fn object_entries<'a>(query: &'a [(String, String)], name: &str, style: ObjectStyle<'_>) -> Result<Option<Vec<(&'a str, &'a str)>>, Problem> {
    let empty = |wire: &str| {
        object_problem(wire, vec![Segment::Key(name.to_string())], name.to_string(), "empty property name".to_string())
    };
    let mut entries: Vec<(&str, &str)> = Vec::new();
    let present = match style {
        ObjectStyle::Deep => {
            for (key, value) in query {
                let Some(inner) = key.strip_prefix(name).and_then(|k| k.strip_prefix('[')) else { continue };
                // `filter[ids][]=1` (PHP's array syntax) is `filter[ids]=1`.
                let inner = inner.strip_suffix("[]").unwrap_or(inner);
                match inner.strip_suffix(']') {
                    Some("") => return Err(empty(key)),
                    Some(property) if !property.contains(['[', ']']) => entries.push((property, value)),
                    _ => {
                        return Err(object_problem(
                            key,
                            vec![Segment::Key(name.to_string())],
                            name.to_string(),
                            "nested keys aren't supported: send `name[property]=value`".to_string(),
                        ));
                    }
                }
            }
            !entries.is_empty()
        }
        ObjectStyle::Exploded { claimed, deep } => {
            let others = |key: &str| {
                key.is_empty()
                    || claimed.contains(&key)
                    || deep.iter().any(|d| key.strip_prefix(d).is_some_and(|rest| rest.starts_with('[')))
            };
            entries.extend(query.iter().filter(|(key, _)| !others(key)).map(|(k, v)| (k.as_str(), v.as_str())));
            !entries.is_empty()
        }
        ObjectStyle::Flat => match first(query, name) {
            Some(raw) => {
                let mut parts = raw.split(',');
                while let Some(key) = parts.next().filter(|_| !raw.is_empty()) {
                    let Some(value) = parts.next() else {
                        return Err(object_problem(
                            name,
                            vec![Segment::Key(name.to_string())],
                            name.to_string(),
                            "expected comma-separated `key,value` pairs".to_string(),
                        ));
                    };
                    if key.is_empty() {
                        return Err(empty(name));
                    }
                    entries.push((key, value));
                }
                true
            }
            None => false,
        },
    };
    if !present {
        return Ok(None);
    }
    // Sorted (stably), so a repeated property's values are adjacent and in the order sent.
    entries.sort_by(|a, b| a.0.cmp(b.0));
    Ok(Some(entries))
}

/// Parses an object query parameter into a struct or map, `None` when the query has none of
/// its keys. Values are read as the property's type asks (`3` for an integer, `paid` for a
/// string), as plain parameters are; a property sent several times is an array, and an
/// error for a single value. The pairs are borrowed from the parsed query: the only
/// allocation is the list of them.
#[doc(hidden)]
pub fn query_object<T: DeserializeOwned>(query: &[(String, String)], name: &str, style: ObjectStyle<'_>) -> Result<Option<T>, Problem> {
    match object_entries(query, name, style)? {
        Some(entries) => object_from(&entries, name, style).map(Some),
        None => Ok(None),
    }
}

/// [`query_object`] for a struct with declared `fields` and `additionalProperties` of type
/// `M`'s values: the declared keys are read into `T`, the others into `M`, each value as its
/// own type asks (a struct reads the extra keys of `#[serde(flatten)]` untyped).
#[doc(hidden)]
pub fn query_object_split<T: DeserializeOwned, M: DeserializeOwned>(query: &[(String, String)], name: &str, style: ObjectStyle<'_>, fields: &[&str]) -> Result<Option<(T, M)>, Problem> {
    let Some(entries) = object_entries(query, name, style)? else { return Ok(None) };
    let (declared, extra): (Vec<_>, Vec<_>) = entries.into_iter().partition(|(key, _)| fields.contains(key));
    Ok(Some((object_from(&declared, name, style)?, object_from(&extra, name, style)?)))
}

/// Reads `T` from sorted pairs.
fn object_from<T: DeserializeOwned>(entries: &[(&str, &str)], name: &str, style: ObjectStyle<'_>) -> Result<T, Problem> {
    let e = match T::deserialize(Entries(entries)) {
        Ok(value) => return Ok(value),
        Err(e) => e,
    };
    // Only on failure: again, with the path of the problem.
    Err(match serde_path_to_error::deserialize::<_, T>(Entries(entries)) {
        Err(located) => {
            let message = without_position(located.inner());
            let (inner, message) = split_nested(&message);
            let mut segments = vec![Segment::Key(name.to_string())];
            segments.extend(path_segments(located.path()));
            if let Some(inner) = inner {
                segments_from_str(inner, &mut segments);
            }
            let path = match join_paths(&located.path().to_string(), inner) {
                p if p == "." => name.to_string(),
                p if p.starts_with('[') => format!("{name}{p}"),
                p => format!("{name}.{p}"),
            };
            // The key the client sent, for the title.
            let wire = match (style, segments.get(1)) {
                (ObjectStyle::Deep, Some(Segment::Key(key))) => format!("`{name}[{key}]`"),
                (ObjectStyle::Exploded { .. }, Some(Segment::Key(key))) => format!("`{key}` (in `{name}`)"),
                _ => format!("`{name}`"),
            };
            let error = shape_error(path, Location::Query, segments, message.to_string());
            let mut problem = Problem::new(ProblemKind::MalformedParameter, StatusCode::BAD_REQUEST, format!("invalid query parameter {wire}: {}", error.message));
            problem.errors.push(error);
            problem
        }
        Ok(_) => object_problem(name, vec![Segment::Key(name.to_string())], name.to_string(), readable(&e)),
    })
}

fn object_problem(wire: &str, segments: Vec<Segment>, path: String, message: String) -> Problem {
    let mut problem = Problem::new(ProblemKind::MalformedParameter, StatusCode::BAD_REQUEST, format!("invalid query parameter `{wire}`: {message}"));
    problem.errors.push(ValidationError { path, message, location: Some(Location::Query), segments, code: ErrorCode::Invalid });
    problem
}

/// An object parameter's `(property, value)` pairs, sorted by property.
struct Entries<'a, 'b>(&'b [(&'a str, &'a str)]);

impl<'de> Deserializer<'de> for Entries<'de, '_> {
    type Error = serde_json::Error;

    fn deserialize_any<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_map(EntryMap { rest: self.0, values: &[] })
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct newtype_struct seq tuple tuple_struct map struct enum
        identifier ignored_any
    }
}

struct EntryMap<'a, 'b> {
    rest: &'b [(&'a str, &'a str)],
    /// The values of the key just read.
    values: &'b [(&'a str, &'a str)],
}

impl<'de> serde::de::MapAccess<'de> for EntryMap<'de, '_> {
    type Error = serde_json::Error;

    fn next_key_seed<K: serde::de::DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Self::Error> {
        let Some(&(key, _)) = self.rest.first() else { return Ok(None) };
        let n = self.rest.iter().take_while(|(k, _)| *k == key).count();
        (self.values, self.rest) = self.rest.split_at(n);
        seed.deserialize(serde::de::value::BorrowedStrDeserializer::new(key)).map(Some)
    }

    fn next_value_seed<T: serde::de::DeserializeSeed<'de>>(&mut self, seed: T) -> Result<T::Value, Self::Error> {
        seed.deserialize(QueryValue(self.values))
    }
}

/// The values one property was sent with: one for a scalar, any number for an array.
struct QueryValue<'a, 'b>(&'b [(&'a str, &'a str)]);

impl<'a> QueryValue<'a, '_> {
    fn one(&self) -> Result<&'a str, serde_json::Error> {
        match self.0 {
            [(_, value)] => Ok(value),
            many => Err(serde::de::Error::custom(format!("expected one value, got {}", many.len()))),
        }
    }

    /// A scalar, read as plain parameters are (`05` and `+5` aren't integers).
    fn scalar<T: DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        scalar(self.one()?).map_err(serde::de::Error::custom)
    }
}

macro_rules! query_scalars {
    ($($method:ident $visit:ident $t:ty),* $(,)?) => {$(
        fn $method<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
            visitor.$visit(self.scalar::<$t>()?)
        }
    )*};
}

impl<'de> Deserializer<'de> for QueryValue<'de, '_> {
    type Error = serde_json::Error;

    fn deserialize_any<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        match self.0 {
            [(_, value)] => visitor.visit_borrowed_str(value),
            _ => self.deserialize_seq(visitor),
        }
    }

    query_scalars!(
        deserialize_i8 visit_i8 i8, deserialize_i16 visit_i16 i16, deserialize_i32 visit_i32 i32,
        deserialize_i64 visit_i64 i64, deserialize_u8 visit_u8 u8, deserialize_u16 visit_u16 u16,
        deserialize_u32 visit_u32 u32, deserialize_u64 visit_u64 u64, deserialize_f32 visit_f32 f32,
        deserialize_f64 visit_f64 f64, deserialize_bool visit_bool bool,
    );

    fn deserialize_str<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_borrowed_str(self.one()?)
    }

    fn deserialize_string<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_str(visitor)
    }

    fn deserialize_char<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_str(visitor)
    }

    fn deserialize_identifier<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_str(visitor)
    }

    fn deserialize_bytes<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_str(visitor)
    }

    fn deserialize_byte_buf<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_str(visitor)
    }

    /// A property in the query is present: `null` can't be sent.
    fn deserialize_option<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_some(self)
    }

    fn deserialize_unit<V: serde::de::Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Self::Error> {
        Err(serde::de::Error::custom("expected no value"))
    }

    fn deserialize_unit_struct<V: serde::de::Visitor<'de>>(self, _name: &'static str, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_unit(visitor)
    }

    fn deserialize_newtype_struct<V: serde::de::Visitor<'de>>(self, _name: &'static str, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_seq(QueryItems(self.0))
    }

    fn deserialize_tuple<V: serde::de::Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: serde::de::Visitor<'de>>(self, _name: &'static str, _len: usize, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_map<V: serde::de::Visitor<'de>>(self, _visitor: V) -> Result<V::Value, Self::Error> {
        Err(serde::de::Error::custom("expected a single value: objects can't be nested in a query parameter"))
    }

    fn deserialize_struct<V: serde::de::Visitor<'de>>(self, _name: &'static str, _fields: &'static [&'static str], visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_map(visitor)
    }

    fn deserialize_enum<V: serde::de::Visitor<'de>>(self, _name: &'static str, _variants: &'static [&'static str], visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_enum(serde::de::value::BorrowedStrDeserializer::new(self.one()?))
    }

    fn deserialize_ignored_any<V: serde::de::Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_unit()
    }
}

/// An array property's values, one at a time.
struct QueryItems<'a, 'b>(&'b [(&'a str, &'a str)]);

impl<'de> serde::de::SeqAccess<'de> for QueryItems<'de, '_> {
    type Error = serde_json::Error;

    fn next_element_seed<T: serde::de::DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>, Self::Error> {
        let Some((item, rest)) = self.0.split_first() else { return Ok(None) };
        self.0 = rest;
        seed.deserialize(QueryValue(std::slice::from_ref(item))).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.0.len())
    }
}


/// Builds the error for a body that failed to deserialize. Only on this failure path is the
/// body parsed a second time, with path tracking, to say where the problem is.
fn body_error<T: DeserializeOwned>(bytes: &Bytes, e: serde_json::Error) -> Problem {
    if e.classify() != serde_json::error::Category::Data {
        return Problem::new(ProblemKind::MalformedBody, StatusCode::BAD_REQUEST, format!("request body is not valid JSON: {}", without_position(&e)));
    }
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let (path, segments, message) = match serde_path_to_error::deserialize::<_, T>(&mut deserializer) {
        Err(located) => {
            let message = without_position(located.inner());
            let (inner, message) = split_nested(&message);
            let mut segments = path_segments(located.path());
            if let Some(inner) = inner {
                segments_from_str(inner, &mut segments);
            }
            (join_paths(&located.path().to_string(), inner), segments, message.to_string())
        }
        Ok(_) => (".".to_string(), Vec::new(), without_position(&e)),
    };
    let mut problem = Problem::new(ProblemKind::BodyMismatch, StatusCode::UNPROCESSABLE_ENTITY, "request body does not match the schema");
    problem.errors.push(shape_error(
        if path == "." { "body".to_string() } else { format!("body.{path}") },
        Location::Body,
        segments,
        message,
    ));
    problem
}

/// A shape error from serde, with its code read from the message, and a missing property's
/// name added to its segments.
fn shape_error(path: String, location: Location, mut segments: Vec<Segment>, message: String) -> ValidationError {
    let code = if let Some(field) = message.strip_prefix("missing field `").and_then(|m| m.strip_suffix('`')) {
        segments.push(Segment::Key(field.to_string()));
        ErrorCode::Required
    } else if message.starts_with("unknown property") {
        ErrorCode::UnknownProperty
    } else if message.starts_with("must not contain duplicates") {
        ErrorCode::UniqueItems
    } else {
        ErrorCode::Invalid
    };
    ValidationError { path, message, location: Some(location), segments, code }
}

/// serde_path_to_error's path as segments.
fn path_segments(path: &serde_path_to_error::Path) -> Vec<Segment> {
    path.iter()
        .filter_map(|segment| match segment {
            serde_path_to_error::Segment::Seq { index } => Some(Segment::Index(*index)),
            serde_path_to_error::Segment::Map { key } => Some(Segment::Key(key.clone())),
            serde_path_to_error::Segment::Enum { .. } | serde_path_to_error::Segment::Unknown => None,
        })
        .collect()
}

/// A rendered path from inside a union (`items[2].name`) as segments. Keys containing `.` or
/// `[` can't be told apart from nesting here; they are rare in schemas with unions.
fn segments_from_str(path: &str, out: &mut Vec<Segment>) {
    for part in path.split('.').filter(|p| !p.is_empty()) {
        let (key, mut rest) = part.split_once('[').map_or((part, ""), |(k, r)| (k, r));
        if !key.is_empty() {
            out.push(Segment::Key(key.to_string()));
        }
        while let Some((index, after)) = rest.split_once(']') {
            match index.parse() {
                Ok(i) => out.push(Segment::Index(i)),
                Err(_) => out.push(Segment::Key(index.to_string())),
            }
            rest = after.strip_prefix('[').unwrap_or(after);
        }
    }
}

#[doc(hidden)]
pub fn check_params(errors: Vec<ValidationError>) -> Result<(), Problem> {
    if errors.is_empty() {
        return Ok(());
    }
    let mut problem = Problem::new(ProblemKind::InvalidParameters, StatusCode::BAD_REQUEST, "invalid request parameters");
    problem.errors = errors;
    Err(problem)
}

/// Reads a text request body in one of `media` (`text/plain`, `text/csv`, `text/*`): 415 for
/// another content type, 400 for bytes that aren't UTF-8, 422 for text that breaks the schema's
/// constraints (`check`).
#[doc(hidden)]
pub fn text_body(
    headers: &HeaderMap,
    bytes: &Bytes,
    required: bool,
    media: &[&'static str],
    check: impl FnOnce(&String, &mut Vec<ValidationError>),
) -> Result<Option<String>, Problem> {
    if bytes.is_empty() && headers.get(header::CONTENT_TYPE).is_none() {
        return if required {
            Err(Problem::new(ProblemKind::MissingBody, StatusCode::BAD_REQUEST, "request body is required"))
        } else {
            Ok(None)
        };
    }
    let essence = |m: &'static str| m.split(';').next().unwrap_or_default().trim();
    let expected = essence(media.first().copied().unwrap_or("text/plain"));
    let given = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or_default().trim().to_ascii_lowercase());
    let accepted = |g: &str| {
        media.iter().any(|m| {
            let m = essence(m);
            match m.strip_suffix("/*") {
                // `text/*`: any subtype of it.
                Some(kind) => g.split_once('/').is_some_and(|(t, s)| t.eq_ignore_ascii_case(kind) && !s.is_empty()),
                None => g.eq_ignore_ascii_case(m),
            }
        })
    };
    if given.as_deref().is_none_or(|g| !accepted(g)) {
        return Err(Problem::new(
            ProblemKind::UnsupportedMediaType,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            match given {
                Some(given) => format!("expected a `{expected}` request body, got `{given}`"),
                None => format!("expected a `{expected}` request body: send `Content-Type: {expected}`"),
            },
        ));
    }
    let text = String::from_utf8(bytes.to_vec())
        .map_err(|_| Problem::new(ProblemKind::MalformedBody, StatusCode::BAD_REQUEST, "request body isn't UTF-8 text"))?;
    let mut errors = Vec::new();
    check(&text, &mut errors);
    if !errors.is_empty() {
        let mut problem = Problem::new(ProblemKind::InvalidBody, StatusCode::UNPROCESSABLE_ENTITY, "request body failed validation");
        problem.errors = errors;
        return Err(problem);
    }
    Ok(Some(text))
}

/// Reads a JSON request body: 415 for a non-JSON content type, 400 for malformed JSON,
/// 422 for JSON of the wrong shape or values that break the spec's constraints.
#[doc(hidden)]
pub fn json_body<T: DeserializeOwned + Validate>(headers: &HeaderMap, bytes: &Bytes, required: bool) -> Result<Option<T>, Problem> {
    json_body_with(headers, bytes, required, None, |_, _| {})
}

/// [`json_body`] for a body whose root schema has constraints of its own (`maxItems` on an
/// array body, `pattern` on a string one): `check` adds their errors before the value's own,
/// in the same `422`. `plan` checks `uniqueItems` on the JSON as sent, for items that lose
/// part of it when parsed (see [`UniquePlan`]).
#[doc(hidden)]
pub fn json_body_with<T: DeserializeOwned + Validate>(
    headers: &HeaderMap,
    bytes: &Bytes,
    required: bool,
    plan: Option<&'static UniquePlan>,
    check: impl FnOnce(&T, &mut Vec<ValidationError>),
) -> Result<Option<T>, Problem> {
    if bytes.is_empty() {
        return if required {
            Err(Problem::new(ProblemKind::MissingBody, StatusCode::BAD_REQUEST, "request body is required"))
        } else {
            Ok(None)
        };
    }
    // A JSON body must say so. Without this check a cross-site `fetch` with a Blob body (no
    // `Content-Type`, so no CORS preflight) could reach an operation authenticated by cookie.
    let Some(content_type) = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()) else {
        return Err(Problem::new(ProblemKind::UnsupportedMediaType, StatusCode::UNSUPPORTED_MEDIA_TYPE, "expected a JSON request body: send `Content-Type: application/json`"));
    };
    let media = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    if !(media == "application/json" || media.ends_with("+json")) {
        return Err(Problem::new(ProblemKind::UnsupportedMediaType, StatusCode::UNSUPPORTED_MEDIA_TYPE, format!("expected a JSON request body, got `{media}`")));
    }
    if let Some(plan) = plan {
        let raw: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| body_error::<T>(bytes, e))?;
        if let Err((path, message)) = plan.check(&raw) {
            let mut segments = Vec::new();
            segments_from_str(&path, &mut segments);
            let mut problem = Problem::new(ProblemKind::BodyMismatch, StatusCode::UNPROCESSABLE_ENTITY, "request body does not match the schema");
            problem.errors.push(shape_error(format!("body{}", dotted(&path)), Location::Body, segments, message));
            return Err(problem);
        }
    }
    let value: T = serde_json::from_slice(bytes).map_err(|e| body_error::<T>(bytes, e))?;
    let mut errors = Vec::new();
    check(&value, &mut errors);
    let checked = errors.len();
    value.validate_at(&Path::Body, &mut errors);
    if checked > 0 {
        // Both see a root float (or floats in a root array) that isn't finite: report it once.
        let mut seen = std::collections::HashSet::new();
        errors.retain(|e| seen.insert((e.path.clone(), e.message.clone())));
    }
    if !errors.is_empty() {
        let mut problem = Problem::new(ProblemKind::InvalidBody, StatusCode::UNPROCESSABLE_ENTITY, "request body failed validation");
        problem.errors = errors;
        return Err(problem);
    }
    Ok(Some(value))
}
