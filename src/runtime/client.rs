// ------------------------------------------------------------------------------ client runtime
//
// Everything below is the client's runtime, the same for every spec. The generated operation
// methods call the hidden helpers; your code uses [`Client`], [`Transport`] and [`ClientError`].

/// Sends a request and returns the whole response. [`ReqwestTransport`] is the default; any
/// `Fn(http::Request<Bytes>) -> impl Future<Output = Result<http::Response<Bytes>, ClientError>>`
/// is one too, e.g. a closure that calls an in-process `axum::Router` in tests.
pub trait Transport: Send + Sync {
    fn send(&self, request: http::Request<Bytes>) -> impl Future<Output = Result<http::Response<Bytes>, ClientError>> + Send;

    /// Sends a request and returns the response as its body arrives, for server-sent events
    /// (the `_events` methods). By default the whole body is read with [`Transport::send`] and
    /// handed over at once; [`ReqwestTransport`] streams it.
    fn open(&self, request: http::Request<Bytes>) -> impl Future<Output = Result<http::Response<ByteStream>, ClientError>> + Send {
        let response = self.send(request);
        async move { Ok(response.await?.map(ByteStream::whole)) }
    }

    /// Sends a request whose body includes files read from disk ([`super::rt::Upload::from_path`]).
    /// By default the files are read into memory and the request goes through
    /// [`Transport::send`]; [`ReqwestTransport`] streams them.
    fn send_stream(&self, request: http::Request<StreamBody>) -> impl Future<Output = Result<http::Response<Bytes>, ClientError>> + Send {
        async move {
            let (parts, body) = request.into_parts();
            let body = body.read_all()?;
            self.send(http::Request::from_parts(parts, body)).await
        }
    }

    /// [`Transport::open`] for a request with files from disk. By default they are read into
    /// memory and the request goes through [`Transport::open`]; [`ReqwestTransport`] streams
    /// them.
    fn open_stream(&self, request: http::Request<StreamBody>) -> impl Future<Output = Result<http::Response<ByteStream>, ClientError>> + Send {
        async move {
            let (parts, body) = request.into_parts();
            let body = body.read_all()?;
            self.open(http::Request::from_parts(parts, body)).await
        }
    }
}

/// A request body that includes files on disk, sent as they are read: from
/// [`Transport::send_stream`].
#[derive(Debug, Default)]
pub struct StreamBody {
    segments: Vec<Segment>,
}

#[derive(Debug)]
enum Segment {
    Bytes(Bytes),
    File { path: std::path::PathBuf, len: u64 },
}

impl StreamBody {
    fn push(&mut self, bytes: impl Into<Bytes>) {
        let bytes = bytes.into();
        if !bytes.is_empty() {
            self.segments.push(Segment::Bytes(bytes));
        }
    }

    fn push_file(&mut self, path: &std::path::Path, len: u64) {
        self.segments.push(Segment::File { path: path.to_path_buf(), len });
    }

    fn has_files(&self) -> bool {
        self.segments.iter().any(|s| matches!(s, Segment::File { .. }))
    }

    /// The body's length in bytes.
    pub fn len(&self) -> u64 {
        self.segments.iter().map(|s| match s {
            Segment::Bytes(b) => b.len() as u64,
            Segment::File { len, .. } => *len,
        }).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The whole body in memory, the files read (blocking).
    pub fn read_all(self) -> Result<Bytes, ClientError> {
        let mut out = Vec::new();
        for segment in self.segments {
            match segment {
                Segment::Bytes(bytes) => out.extend_from_slice(&bytes),
                Segment::File { path, len } => {
                    let data = std::fs::read(&path).map_err(|e| ClientError::Request(format!("reading {}: {e}", path.display())))?;
                    if data.len() as u64 != len {
                        return Err(ClientError::Request(format!("{} changed size after the request was built", path.display())));
                    }
                    out.extend_from_slice(&data);
                }
            }
        }
        Ok(Bytes::from(out))
    }
}

/// A request ready to send: whole, or with files to stream.
#[doc(hidden)]
pub enum Outgoing {
    Whole(http::Request<Bytes>),
    Stream(http::Request<StreamBody>),
}

/// A response body read as it arrives: from [`Transport::open`].
pub struct ByteStream(ByteSource);

enum ByteSource {
    Whole(Option<Bytes>),
    Chunks(Box<dyn ChunkSource>),
}

/// Where a [`ByteStream`]'s chunks come from, for a [`Transport`] of your own that streams.
pub trait ChunkSource: Send {
    /// The next chunk; `None` at the end.
    fn next_chunk(&mut self) -> std::pin::Pin<Box<dyn Future<Output = Result<Option<Bytes>, ClientError>> + Send + '_>>;
}

impl ByteStream {
    /// A body that has already arrived.
    pub fn whole(body: Bytes) -> Self {
        ByteStream(ByteSource::Whole(Some(body)))
    }

    /// A body read from `source` chunk by chunk.
    pub fn chunks(source: impl ChunkSource + 'static) -> Self {
        ByteStream(ByteSource::Chunks(Box::new(source)))
    }

    /// The next chunk; `None` at the end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, ClientError> {
        match &mut self.0 {
            ByteSource::Whole(body) => Ok(body.take().filter(|b| !b.is_empty())),
            ByteSource::Chunks(source) => source.next_chunk().await,
        }
    }

    /// The rest of the body, up to `limit` bytes.
    async fn read_all(&mut self, status: StatusCode, limit: usize) -> Result<Bytes, ClientError> {
        let mut body = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            if body.len() + chunk.len() > limit {
                return Err(ClientError::ResponseTooLarge { status, limit });
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Bytes::from(body))
    }
}

struct ReqwestChunks(reqwest::Response);

impl ChunkSource for ReqwestChunks {
    fn next_chunk(&mut self) -> std::pin::Pin<Box<dyn Future<Output = Result<Option<Bytes>, ClientError>> + Send + '_>> {
        Box::pin(async move { self.0.chunk().await.map_err(|e| ClientError::transport(e.without_url())) })
    }
}

/// One server-sent event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The `event:` field; `message` when the server sent none.
    pub event: String,
    /// The `data:` lines, joined with `\n`.
    pub data: String,
    /// The last `id:` the server sent (it carries over to later events).
    pub id: Option<String>,
    /// The `retry:` the server asked for, in milliseconds.
    pub retry: Option<u64>,
}

impl Event {
    /// The data as JSON.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, ClientError> {
        serde_json::from_str(&self.data).map_err(|e| ClientError::Decode { status: StatusCode::OK, message: format!("event data: {e}"), body: Bytes::from(self.data.clone()) })
    }
}

/// The events of a `text/event-stream` response, read as they arrive (WHATWG's parsing
/// rules: `\r\n`, `\n` or `\r` line ends, `:` comments, a leading space after the colon
/// dropped). One event may have at most the client's response size limit.
pub struct EventStream {
    body: ByteStream,
    status: StatusCode,
    headers: HeaderMap,
    limit: usize,
    buffer: Vec<u8>,
    /// A chunk ended in `\r`: a `\n` starting the next one belongs to it.
    after_cr: bool,
    started: bool,
    done: bool,
    event: String,
    data: String,
    has_data: bool,
    /// The bytes of the event being read (all its lines), against the limit.
    event_bytes: usize,
    id: Option<String>,
    retry: Option<u64>,
}

impl EventStream {
    #[doc(hidden)]
    pub fn new(response: http::Response<ByteStream>, limit: usize) -> Self {
        let (parts, body) = response.into_parts();
        EventStream { body, status: parts.status, headers: parts.headers, limit, buffer: Vec::new(), after_cr: false, started: false, done: false, event: String::new(), data: String::new(), has_data: false, event_bytes: 0, id: None, retry: None }
    }

    /// The response status.
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The response headers.
    pub fn headers(&self) -> &HeaderMap {
        &self.headers
    }

    /// The next event; `None` when the server closes the stream (an event it didn't finish
    /// with a blank line is dropped, as browsers do).
    pub async fn next_event(&mut self) -> Result<Option<Event>, ClientError> {
        loop {
            while let Some(line) = self.take_line() {
                if let Some(event) = self.line(line)? {
                    return Ok(Some(event));
                }
            }
            if self.done {
                return Ok(None);
            }
            // The event being read: what is left of its line, and its data so far.
            if self.buffer.len() + self.data.len() > self.limit {
                self.done = true;
                self.buffer = Vec::new();
                self.data = String::new();
                return Err(ClientError::ResponseTooLarge { status: self.status, limit: self.limit });
            }
            let chunk = match self.body.chunk().await {
                Ok(chunk) => chunk,
                Err(error) => {
                    // The stream ends with the error: nothing half-read is kept.
                    self.done = true;
                    self.buffer = Vec::new();
                    self.data = String::new();
                    return Err(error);
                }
            };
            match chunk {
                Some(chunk) => {
                    let mut chunk = &chunk[..];
                    if self.after_cr && chunk.first() == Some(&b'\n') {
                        chunk = &chunk[1..];
                    }
                    self.after_cr = false;
                    self.buffer.extend_from_slice(chunk);
                    if !self.started && self.buffer.len() >= 3 {
                        self.started = true;
                        if self.buffer.starts_with(&[0xEF, 0xBB, 0xBF]) {
                            self.buffer.drain(..3);
                        }
                    }
                }
                None => self.done = true,
            }
        }
    }

    /// The next whole line in the buffer, without its line end.
    fn take_line(&mut self) -> Option<Vec<u8>> {
        let end = self.buffer.iter().position(|b| *b == b'\n' || *b == b'\r')?;
        let cr = self.buffer[end] == b'\r';
        if cr && end + 1 == self.buffer.len() && !self.done {
            // `\r` at the end of what arrived: a `\n` may follow in the next chunk.
            self.after_cr = true;
        }
        let mut line: Vec<u8> = self.buffer.drain(..=end).collect();
        line.pop();
        if cr && self.buffer.first() == Some(&b'\n') {
            self.buffer.remove(0);
            self.after_cr = false;
        }
        Some(line)
    }

    /// Processes one line; an event when the line is blank and one is complete.
    fn line(&mut self, line: Vec<u8>) -> Result<Option<Event>, ClientError> {
        // Invalid UTF-8 becomes U+FFFD, as browsers decode event streams.
        let line = String::from_utf8_lossy(&line).into_owned();
        if line.is_empty() {
            self.event_bytes = 0;
            let event = std::mem::take(&mut self.event);
            if !self.has_data {
                return Ok(None);
            }
            self.has_data = false;
            let mut data = std::mem::take(&mut self.data);
            data.pop();
            let event = if event.is_empty() { "message".to_string() } else { event };
            return Ok(Some(Event { event, data, id: self.id.clone(), retry: self.retry }));
        }
        // Every line of one event (names, ids, data, comments) counts against the limit.
        self.event_bytes += line.len() + 1;
        if self.event_bytes > self.limit {
            self.done = true;
            self.buffer = Vec::new();
            self.data = String::new();
            return Err(ClientError::ResponseTooLarge { status: self.status, limit: self.limit });
        }
        if line.starts_with(':') {
            return Ok(None);
        }
        let (field, value) = match line.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (line.as_str(), ""),
        };
        match field {
            "event" => self.event = value.to_string(),
            "data" => {
                self.data.push_str(value);
                self.data.push('\n');
                self.has_data = true;
                // One event's data, however it arrived, is bounded by the limit.
                if self.data.len() > self.limit {
                    self.done = true;
                    self.buffer = Vec::new();
                    self.data = String::new();
                    return Err(ClientError::ResponseTooLarge { status: self.status, limit: self.limit });
                }
            }
            "id" if !value.contains('\0') => self.id = Some(value.to_string()),
            "retry" if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => self.retry = value.parse().ok(),
            _ => {}
        }
        Ok(None)
    }
}

#[doc(hidden)]
/// An event whose data is the spec's type (OpenAPI 3.2 `itemSchema`).
#[derive(Debug, Clone)]
pub struct TypedEvent<T> {
    /// The `event:` field; `message` when the server sent none.
    pub event: String,
    /// The `data:` lines, parsed as JSON.
    pub data: T,
    /// The last `id:` the server sent.
    pub id: Option<String>,
    /// The `retry:` the server asked for, in milliseconds.
    pub retry: Option<u64>,
}

/// Server-sent events whose data the spec types: each event's `data` parsed as `T`.
pub struct TypedEvents<T> {
    inner: EventStream,
    data: std::marker::PhantomData<fn() -> T>,
}

impl<T: DeserializeOwned> TypedEvents<T> {
    #[doc(hidden)]
    pub fn new(inner: EventStream) -> Self {
        TypedEvents { inner, data: std::marker::PhantomData }
    }

    pub fn status(&self) -> StatusCode {
        self.inner.status()
    }

    pub fn headers(&self) -> &HeaderMap {
        self.inner.headers()
    }

    /// The next event, its data parsed; `None` when the stream ends. Data that isn't a `T`
    /// is a [`ClientError::Decode`] (the stream goes on with the next event).
    pub async fn next_event(&mut self) -> Result<Option<TypedEvent<T>>, ClientError> {
        let Some(event) = self.inner.next_event().await? else {
            return Ok(None);
        };
        let data = serde_json::from_str(&event.data).map_err(|e| ClientError::Decode { status: self.inner.status(), message: format!("event data: {e}"), body: Bytes::from(event.data.clone()) })?;
        Ok(Some(TypedEvent { data, event: event.event, id: event.id, retry: event.retry }))
    }

    /// The events as they arrive, data unparsed.
    pub fn into_inner(self) -> EventStream {
        self.inner
    }
}

pub async fn open_events(response: http::Response<ByteStream>, limit: usize) -> Result<EventStream, ClientError> {
    let status = response.status();
    let is_events = response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().unwrap_or_default().trim().eq_ignore_ascii_case("text/event-stream"));
    if status.is_success() && is_events {
        return Ok(EventStream::new(response, limit));
    }
    let (parts, mut body) = response.into_parts();
    let body = body.read_all(status, limit).await?;
    if status.is_success() {
        return Err(ClientError::Decode { status, message: "expected a `text/event-stream` response".into(), body });
    }
    Err(ClientError::UnexpectedStatus { status, headers: parts.headers, body })
}

impl<F, Fut> Transport for F
where
    F: Fn(http::Request<Bytes>) -> Fut + Send + Sync,
    Fut: Future<Output = Result<http::Response<Bytes>, ClientError>> + Send,
{
    fn send(&self, request: http::Request<Bytes>) -> impl Future<Output = Result<http::Response<Bytes>, ClientError>> + Send {
        self(request)
    }
}

/// The default most bytes a response body may have: 32 MiB. See `Client::with_max_response_size`.
pub const DEFAULT_MAX_RESPONSE_SIZE: usize = 32 * 1024 * 1024;

/// The most bytes the response to this request may have, set by the `Client` as a request
/// extension for its [`Transport`]. [`ReqwestTransport`] stops reading once it is passed; a
/// transport of your own may do the same (the `Client` checks the body it returns either way).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResponseLimit(pub usize);

/// The default [`Transport`]: a `reqwest::Client`.
#[derive(Debug, Clone, Default)]
pub struct ReqwestTransport(pub reqwest::Client);

impl Transport for ReqwestTransport {
    async fn open(&self, request: http::Request<Bytes>) -> Result<http::Response<ByteStream>, ClientError> {
        let request = reqwest::Request::try_from(request).map_err(ClientError::transport)?;
        self.open_request(request).await
    }

    async fn open_stream(&self, request: http::Request<StreamBody>) -> Result<http::Response<ByteStream>, ClientError> {
        let (parts, body) = request.into_parts();
        let request = reqwest::Request::try_from(http::Request::from_parts(parts, reqwest_body(body)?)).map_err(ClientError::transport)?;
        self.open_request(request).await
    }

    async fn send(&self, request: http::Request<Bytes>) -> Result<http::Response<Bytes>, ClientError> {
        let limit = request.extensions().get::<ResponseLimit>().map_or(DEFAULT_MAX_RESPONSE_SIZE, |l| l.0);
        let request = reqwest::Request::try_from(request).map_err(ClientError::transport)?;
        self.execute(request, limit).await
    }

    /// Streams the files from disk as the request is sent.
    async fn send_stream(&self, request: http::Request<StreamBody>) -> Result<http::Response<Bytes>, ClientError> {
        let limit = request.extensions().get::<ResponseLimit>().map_or(DEFAULT_MAX_RESPONSE_SIZE, |l| l.0);
        let (parts, body) = request.into_parts();
        let request = reqwest::Request::try_from(http::Request::from_parts(parts, reqwest_body(body)?)).map_err(ClientError::transport)?;
        self.execute(request, limit).await
    }
}

impl ReqwestTransport {
    /// Sends a request and hands its response's body over as it arrives.
    async fn open_request(&self, request: reqwest::Request) -> Result<http::Response<ByteStream>, ClientError> {
        let response = self.0.execute(request).await.map_err(|e| ClientError::transport(e.without_url()))?;
        let mut out = http::Response::new(());
        *out.status_mut() = response.status();
        *out.headers_mut() = response.headers().clone();
        Ok(out.map(|()| ByteStream::chunks(ReqwestChunks(response))))
    }

    /// Sends a request, reading the response's body up to `limit` bytes.
    async fn execute(&self, request: reqwest::Request, limit: usize) -> Result<http::Response<Bytes>, ClientError> {
        // reqwest's errors carry the URL, which may hold a query API key: dropped.
        let mut response = self.0.execute(request).await.map_err(|e| ClientError::transport(e.without_url()))?;
        let status = response.status();
        let too_large = ClientError::ResponseTooLarge { status, limit };
        // A declared length over the limit fails before reading; the body is still counted
        // as it arrives, since the header may be absent or wrong.
        if response.content_length().is_some_and(|n| n > limit as u64) {
            return Err(too_large);
        }
        let headers = response.headers().clone();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|e| ClientError::transport(e.without_url()))? {
            if body.len() + chunk.len() > limit {
                return Err(too_large);
            }
            body.extend_from_slice(&chunk);
        }
        let body = Bytes::from(body);
        let mut out = http::Response::new(body);
        *out.status_mut() = status;
        *out.headers_mut() = headers;
        Ok(out)
    }
}

/// Why a call failed. Its `Debug` and `Display` leave out header values and bodies (they may
/// hold credentials or cookies); match on the variant to read them.
#[non_exhaustive]
pub enum ClientError {
    /// The request couldn't be sent, or the response couldn't be read.
    Transport(Box<dyn std::error::Error + Send + Sync>),
    /// A value in the request couldn't be written (e.g. a header value that isn't valid text).
    Request(String),
    /// The server answered with a status the operation doesn't declare.
    UnexpectedStatus { status: StatusCode, headers: HeaderMap, body: Bytes },
    /// The response has a declared status, but its body or a header doesn't match the spec.
    Decode { status: StatusCode, message: String, body: Bytes },
    /// The response body is longer than the limit (`Client::with_max_response_size`).
    ResponseTooLarge { status: StatusCode, limit: usize },
}

impl ClientError {
    #[doc(hidden)]
    pub fn transport(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        ClientError::Transport(error.into())
    }

    /// The response status, for errors that have a response.
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            ClientError::UnexpectedStatus { status, .. } | ClientError::Decode { status, .. } | ClientError::ResponseTooLarge { status, .. } => Some(*status),
            _ => None,
        }
    }
}

impl std::fmt::Debug for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Transport(error) => f.debug_tuple("Transport").field(error).finish(),
            ClientError::Request(message) => f.debug_tuple("Request").field(message).finish(),
            ClientError::UnexpectedStatus { status, headers, body } => f
                .debug_struct("UnexpectedStatus")
                .field("status", status)
                .field("headers", &headers.keys().collect::<Vec<_>>())
                .field("body_len", &body.len())
                .finish(),
            ClientError::Decode { status, message, body } => f
                .debug_struct("Decode")
                .field("status", status)
                .field("message", message)
                .field("body_len", &body.len())
                .finish(),
            ClientError::ResponseTooLarge { status, limit } => f
                .debug_struct("ResponseTooLarge")
                .field("status", status)
                .field("limit", limit)
                .finish(),
        }
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Transport(error) => write!(f, "request failed: {error}"),
            ClientError::Request(message) => write!(f, "invalid request: {message}"),
            ClientError::UnexpectedStatus { status, .. } => write!(f, "unexpected status {status}"),
            ClientError::Decode { status, message, .. } => write!(f, "invalid {status} response: {message}"),
            ClientError::ResponseTooLarge { status, limit } => write!(f, "{status} response body is longer than the {limit}-byte limit"),
        }
    }
}

impl std::error::Error for ClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ClientError::Transport(error) => Some(&**error),
            _ => None,
        }
    }
}

/// How an object query parameter is spread over the query string, as the server reads it.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub enum QueryStyle {
    /// `?filter[status]=paid`.
    Deep,
    /// `?status=paid`.
    Exploded,
    /// `?filter=status,paid`.
    Flat,
}

/// A request being built by an operation method.
#[doc(hidden)]
pub struct Call {
    method: Method,
    path: String,
    query: Vec<(String, String)>,
    headers: HeaderMap,
    cookies: Vec<String>,
    body: Bytes,
    /// A body with files on disk, instead of `body`.
    stream: Option<StreamBody>,
}

impl Call {
    pub fn new(method: Method, path: &str) -> Self {
        Call { method, path: path.to_string(), query: Vec::new(), headers: HeaderMap::new(), cookies: Vec::new(), body: Bytes::new(), stream: None }
    }

    /// Fills in `{name}`, percent-encoded. Arrays are comma-separated.
    pub fn path<T: Serialize + ?Sized>(&mut self, name: &str, value: &T) -> Result<(), ClientError> {
        let text = joined("path", name, value)?;
        // An empty segment can't match the route, and percent-encoding doesn't help with dot
        // segments: URLs are normalized, `/items/..` is `/`.
        if text.is_empty() || text == "." || text == ".." {
            return Err(ClientError::Request(format!("path parameter `{name}` can't be `{text}`")));
        }
        self.path = self.path.replace(&format!("{{{name}}}"), &encode(&text));
        Ok(())
    }

    /// A query parameter. Arrays are repeated keys (`explode`) or comma-separated.
    pub fn query<T: Serialize + ?Sized>(&mut self, name: &str, value: &T, explode: bool) -> Result<(), ClientError> {
        let (values, list) = texts(value)?;
        if list && explode {
            self.query.extend(values.into_iter().map(|v| (name.to_string(), v)));
        } else if !list || !values.is_empty() {
            let text = joined("query", name, value)?;
            self.query.push((name.to_string(), text));
        }
        Ok(())
    }

    /// An object query parameter: its properties as `style` spreads them. `null`s are left out
    /// and arrays repeat the property.
    pub fn query_object<T: Serialize + ?Sized>(&mut self, name: &str, value: &T, style: QueryStyle) -> Result<(), ClientError> {
        let serde_json::Value::Object(properties) = to_json(value)? else {
            return Err(ClientError::Request(format!("query parameter `{name}` isn't an object")));
        };
        let mut pairs = Vec::new();
        for (key, value) in properties {
            match value {
                serde_json::Value::Null => {}
                serde_json::Value::Array(items) => pairs.extend(items.iter().map(|item| (key.clone(), text(item)))),
                value => pairs.push((key, text(&value))),
            }
        }
        match style {
            QueryStyle::Deep => self.query.extend(pairs.into_iter().map(|(k, v)| (format!("{name}[{k}]"), v))),
            QueryStyle::Exploded => self.query.extend(pairs),
            QueryStyle::Flat => {
                if let Some((k, v)) = pairs.iter().find(|(k, v)| k.contains(',') || v.contains(',')) {
                    let what = if k.contains(',') { k } else { v };
                    return Err(ClientError::Request(format!("query parameter `{name}`: `{what}` contains a comma, which separates its keys and values")));
                }
                let flat: Vec<String> = pairs.into_iter().flat_map(|(k, v)| [k, v]).collect();
                self.query.push((name.to_string(), flat.join(",")));
            }
        }
        Ok(())
    }

    /// A header. Arrays are comma-separated.
    pub fn header<T: Serialize + ?Sized>(&mut self, name: &'static str, value: &T) -> Result<(), ClientError> {
        let text = joined("header", name, value)?;
        self.raw_header(name, &text)
    }

    pub fn raw_header(&mut self, name: &str, value: &str) -> Result<(), ClientError> {
        let name = HeaderName::try_from(name).map_err(|_| ClientError::Request(format!("`{name}` isn't a valid header name")))?;
        let value = HeaderValue::try_from(value).map_err(|_| ClientError::Request(format!("header `{name}` isn't valid text")))?;
        self.headers.append(name, value);
        Ok(())
    }

    /// A cookie, sent as is (the server doesn't decode cookies). Arrays are comma-separated.
    pub fn cookie<T: Serialize + ?Sized>(&mut self, name: &str, value: &T) -> Result<(), ClientError> {
        let (values, _) = texts(value)?;
        for value in &values {
            cookie_value(name, value)?;
        }
        self.cookies.push(format!("{name}={}", joined("cookie", name, value)?));
        Ok(())
    }

    /// A cookie credential.
    pub fn raw_cookie(&mut self, name: &str, value: &str) -> Result<(), ClientError> {
        cookie_value(name, value)?;
        self.cookies.push(format!("{name}={value}"));
        Ok(())
    }

    pub fn raw_query(&mut self, name: &str, value: &str) {
        self.query.push((name.to_string(), value.to_string()));
    }

    /// A JSON body.
    pub fn json<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), ClientError> {
        let bytes = serde_json::to_vec(value).map_err(|e| ClientError::Request(format!("request body: {e}")))?;
        self.body = Bytes::from(bytes);
        self.headers.insert(http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        Ok(())
    }

    /// A raw body with the spec's media type (none for a wildcard like `*/*`).
    pub fn raw(&mut self, body: Bytes, content_type: &'static str) {
        self.body = body;
        let concrete = content_type.split(';').next().unwrap_or_default().split_once('/').is_some_and(|(t, s)| !t.is_empty() && !s.is_empty() && t != "*" && s != "*");
        if concrete && let Ok(value) = HeaderValue::from_str(content_type) {
            self.headers.insert(http::header::CONTENT_TYPE, value);
        }
    }

    /// The request for `base_url` (no trailing `/`).
    /// The request, streaming the files it sends from disk when it has any.
    #[doc(hidden)]
    pub fn into_request(mut self, base_url: &str) -> Result<Outgoing, ClientError> {
        match self.stream.take() {
            Some(stream) => Ok(Outgoing::Stream(self.build(base_url)?.map(|_| stream))),
            None => self.build(base_url).map(Outgoing::Whole),
        }
    }

    pub fn build(mut self, base_url: &str) -> Result<http::Request<Bytes>, ClientError> {
        if let Some(stream) = self.stream.take() {
            self.body = stream.read_all()?;
        }
        let mut uri = format!("{base_url}{}", self.path);
        for (i, (key, value)) in self.query.iter().enumerate() {
            uri.push(if i == 0 { '?' } else { '&' });
            uri.push_str(&encode(key));
            uri.push('=');
            uri.push_str(&encode(value));
        }
        if !self.cookies.is_empty() {
            let cookies = self.cookies.join("; ");
            self.raw_header("cookie", &cookies)?;
        }
        let mut request = http::Request::new(self.body);
        *request.method_mut() = self.method;
        // The URL isn't quoted: its query may hold an API key.
        *request.uri_mut() = uri.parse().map_err(|e| ClientError::Request(format!("invalid URL: {e}")))?;
        *request.headers_mut() = self.headers;
        Ok(request)
    }
}

fn to_json<T: Serialize + ?Sized>(value: &T) -> Result<serde_json::Value, ClientError> {
    serde_json::to_value(value).map_err(|e| ClientError::Request(e.to_string()))
}

/// A parameter as the server reads it: strings as they are, other scalars as JSON, arrays item
/// by item; and whether it is an array.
fn texts<T: Serialize + ?Sized>(value: &T) -> Result<(Vec<String>, bool), ClientError> {
    Ok(match to_json(value)? {
        serde_json::Value::Array(items) => (items.iter().map(text).collect(), true),
        value => (vec![text(&value)], false),
    })
}

/// A parameter as one text, arrays comma-separated. The server splits arrays on commas, so an
/// item holding one can't be sent.
fn joined<T: Serialize + ?Sized>(location: &str, name: &str, value: &T) -> Result<String, ClientError> {
    let (values, list) = texts(value)?;
    if list && let Some(item) = values.iter().find(|v| v.contains(',')) {
        return Err(ClientError::Request(format!("{location} parameter `{name}`: item `{item}` contains a comma, which separates the items")));
    }
    Ok(values.join(","))
}

/// RFC 6265's cookie-octets: no whitespace, controls, `"`, `,`, `;` or `\`. Anything else
/// could end the value early (`x; session=other`) or not read back as sent.
fn cookie_value(name: &str, value: &str) -> Result<(), ClientError> {
    let ok = |b: u8| matches!(b, 0x21 | 0x23..=0x2B | 0x2D..=0x3A | 0x3C..=0x5B | 0x5D..=0x7E);
    if value.bytes().all(ok) {
        Ok(())
    } else {
        Err(ClientError::Request(format!("cookie `{name}` can't hold whitespace, `\"`, `,`, `;`, `\\`, control or non-ASCII characters")))
    }
}

fn text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Percent-encodes everything but RFC 3986's unreserved characters.
fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// `Basic` credentials: `base64(username:password)`.
#[doc(hidden)]
pub fn basic(username: &str, password: &str) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let input = format!("{username}:{password}");
    let mut out = String::new();
    for chunk in input.as_bytes().chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |acc, (i, &b)| acc | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A JSON response body.
#[doc(hidden)]
pub fn json<T: DeserializeOwned>(response: &http::Response<Bytes>) -> Result<T, ClientError> {
    // A server's answer that two `oneOf` variants accept still decodes (the first wins).
    super::rt::lenient_unions(|| serde_json::from_slice(response.body()))
        .map_err(|e| decode(response, format!("body: {e}")))
}

/// A raw response body.
#[doc(hidden)]
pub fn raw<B: From<Bytes>>(response: &http::Response<Bytes>) -> B {
    B::from(response.body().clone())
}

/// A text response body, which must be UTF-8.
#[doc(hidden)]
pub fn text_body(response: &http::Response<Bytes>) -> Result<String, ClientError> {
    String::from_utf8(response.body().to_vec()).map_err(|e| decode(response, format!("body isn't UTF-8 text: {e}")))
}

fn decode(response: &http::Response<Bytes>, message: String) -> ClientError {
    ClientError::Decode { status: response.status(), message, body: response.body().clone() }
}

fn header_text<'a>(response: &'a http::Response<Bytes>, name: &str) -> Result<Option<&'a str>, ClientError> {
    match response.headers().get(name) {
        None => Ok(None),
        Some(value) => value.to_str().map(Some).map_err(|_| decode(response, format!("header `{name}` isn't valid text"))),
    }
}

fn header_item<T: DeserializeOwned>(response: &http::Response<Bytes>, name: &str, raw: &str, stringish: bool) -> Result<T, ClientError> {
    let parsed = if stringish { rt::text_string(raw) } else { rt::scalar(raw) };
    parsed.map_err(|message| decode(response, format!("invalid header parameter `{name}`: {message}")))
}

/// A response header, read as the server writes it; `stringish` for types that are strings on
/// the wire.
#[doc(hidden)]
pub fn header<T: DeserializeOwned>(response: &http::Response<Bytes>, name: &str, stringish: bool) -> Result<Option<T>, ClientError> {
    header_text(response, name)?.map(|raw| header_item(response, name, raw, stringish)).transpose()
}

/// A comma-separated response header.
#[doc(hidden)]
pub fn header_list<T: DeserializeOwned>(response: &http::Response<Bytes>, name: &str, stringish: bool) -> Result<Option<Vec<T>>, ClientError> {
    header_text(response, name)?.map(|raw| raw.split(',').map(|item| header_item(response, name, item.trim(), stringish)).collect()).transpose()
}

/// A required response header.
#[doc(hidden)]
pub fn required<T>(response: &http::Response<Bytes>, value: Option<T>, name: &str) -> Result<T, ClientError> {
    value.ok_or_else(|| decode(response, format!("missing required header `{name}`")))
}

/// A status the operation doesn't declare.
#[doc(hidden)]
pub fn unexpected<T>(response: http::Response<Bytes>) -> Result<T, ClientError> {
    let (parts, body) = response.into_parts();
    Err(ClientError::UnexpectedStatus { status: parts.status, headers: parts.headers, body })
}
