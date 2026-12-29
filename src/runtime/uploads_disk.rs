
// ------------------------------------------------------------------------------ files saved to disk

/// At most this many bytes of a disk-saving operation's body other than its files are held
/// in memory, however large the body may be: a multipart body's other parts, or a body of
/// another type.
const MAX_SPOOLED_TEXT: usize = 2 * 1024 * 1024;
/// At most this long a part's headers.
const MAX_PART_HEAD: usize = 16 * 1024;
/// A frame is taken into the parser's buffer at most this much at a time.
const SPOOL_CHUNK: usize = 64 * 1024;

/// A request body read for an operation marked `x-crabspec-upload: disk`: a multipart
/// body's parts, its files in temporary files, or any other body whole.
#[doc(hidden)]
pub struct SpooledBody(Spooled);

enum Spooled {
    Bytes(Bytes),
    Multipart(Vec<(String, FormItem)>),
}

/// Reads the body of an operation marked `x-crabspec-upload: disk`. A multipart body is read
/// as it arrives: the parts that `shape` makes files go to temporary files, and the others
/// stay in memory. Other bodies are read whole. Either way at most [`MAX_SPOOLED_TEXT`] bytes
/// besides files are held, and axum's `DefaultBodyLimit` bounds the whole body.
#[doc(hidden)]
pub async fn read_body_spooled(parts: &axum::http::request::Parts, body: Body, shape: &'static FormShape) -> Result<SpooledBody, Problem> {
    use axum::RequestExt;
    let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let media = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    let body = axum::http::Request::from_parts(parts.clone(), body).into_limited_body();
    let mut reader = BodyReader { body, buf: Vec::new(), at: 0, pending: Bytes::new(), eof: false };
    if media != "multipart/form-data" {
        while reader.fill().await? {
            if reader.buf.len() > MAX_SPOOLED_TEXT {
                return Err(too_much_text());
            }
        }
        return Ok(SpooledBody(Spooled::Bytes(Bytes::from(reader.buf))));
    }
    let Some(boundary) = media_param(content_type, "boundary") else {
        return Err(Problem::new(ProblemKind::MalformedBody, StatusCode::BAD_REQUEST, "multipart request body without a `boundary`"));
    };
    if boundary.len() > 200 {
        return Err(form_malformed("multipart", "the boundary is too long"));
    }
    let parts = spool_parts(&mut reader, &boundary, shape).await?;
    // The epilogue is read (and dropped), so the body limit and read errors apply to it.
    loop {
        reader.buf.clear();
        reader.at = 0;
        if !reader.fill().await? {
            break;
        }
    }
    Ok(SpooledBody(Spooled::Multipart(parts)))
}

/// [`body_with`] for a body read by [`read_body_spooled`].
#[doc(hidden)]
pub fn body_with_spooled<T: DeserializeOwned + Validate>(
    headers: &HeaderMap,
    body: SpooledBody,
    required: bool,
    accept: &BodyAccept,
    plan: Option<&'static UniquePlan>,
    check: impl FnOnce(&T, &mut Vec<ValidationError>),
) -> Result<Option<T>, Problem> {
    match (body.0, accept.multipart) {
        (Spooled::Multipart(parts), Some(shape)) => {
            let marker = new_upload_marker();
            let (value, uploads) = multipart_from_parts(parts, shape, &marker)?;
            with_uploads(&marker, uploads, || value_body(value, plan, check)).map(Some)
        }
        (Spooled::Multipart(_), None) => body_with(headers, &Bytes::new(), required, accept, plan, check),
        (Spooled::Bytes(bytes), _) => body_with(headers, &bytes, required, accept, plan, check),
    }
}

fn too_much_text() -> Problem {
    Problem::new(ProblemKind::BodyTooLarge, StatusCode::PAYLOAD_TOO_LARGE, format!("the request body, besides its files, is larger than {MAX_SPOOLED_TEXT} bytes"))
}

/// The shape of the field a multipart part's key (`a[b][0]`) names, as `form_json` walks it.
fn shape_at(shape: &'static FormShape, path: &[String]) -> &'static FormShape {
    let mut shape = shape;
    for key in path {
        shape = unwrap_nullable(shape);
        shape = match shape {
            FormShape::Object(fields) => fields.iter().find(|(name, _, _)| name == key).map_or(&FormShape::Any, |(_, s, _)| *s),
            FormShape::ObjectWith(fields, other) => fields.iter().find(|(name, _, _)| name == key).map_or(*other, |(_, s, _)| *s),
            FormShape::Map(inner) => *inner,
            // `files[0]`; other keys make the array an object, of `Any` (see `form_json`).
            FormShape::Array(inner) if !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit()) => *inner,
            _ => &FormShape::Any,
        };
    }
    shape
}

fn unwrap_nullable(mut shape: &'static FormShape) -> &'static FormShape {
    while let FormShape::Nullable(inner) = shape {
        shape = inner;
    }
    shape
}

/// Whether a part sent for a field of this shape is a file, as `form_json` and `form_item`
/// decide: a file, or an array of them, either perhaps nullable.
fn is_file_shape(shape: &'static FormShape) -> bool {
    let shape = match unwrap_nullable(shape) {
        FormShape::Array(inner) => unwrap_nullable(inner),
        shape => shape,
    };
    matches!(shape, FormShape::File)
}

/// A body read into a buffer, whose consumed bytes end at `at`. Frames wait in `pending` and
/// enter the buffer [`SPOOL_CHUNK`] bytes at a time, so it stays small.
struct BodyReader {
    body: Body,
    buf: Vec<u8>,
    at: usize,
    pending: Bytes,
    eof: bool,
}

impl BodyReader {
    fn rest(&self) -> &[u8] {
        &self.buf[self.at..]
    }

    /// Adds more of the body to the buffer; `false` at its end.
    async fn fill(&mut self) -> Result<bool, Problem> {
        while self.pending.is_empty() {
            if self.eof {
                return Ok(false);
            }
            let frame = std::future::poll_fn(|cx| http_body::Body::poll_frame(std::pin::Pin::new(&mut self.body), cx)).await;
            match frame {
                None => self.eof = true,
                Some(Err(error)) => return Err(body_read_error(error)),
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        self.pending = data;
                    }
                }
            }
        }
        if self.at > 0 && self.at * 2 >= self.buf.len() {
            self.buf.drain(..self.at);
            self.at = 0;
        }
        let take = self.pending.len().min(SPOOL_CHUNK);
        let chunk = self.pending.split_to(take);
        self.buf.extend_from_slice(&chunk);
        Ok(true)
    }

    /// Reads until at least `n` bytes are unconsumed, or the body ends.
    async fn want(&mut self, n: usize) -> Result<(), Problem> {
        while self.rest().len() < n && self.fill().await? {}
        Ok(())
    }
}

/// `413` for a body over axum's `DefaultBodyLimit`, as when it's read whole.
fn body_read_error(error: axum::Error) -> Problem {
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(&error);
    while let Some(e) = source {
        if e.is::<http_body_util::LengthLimitError>() {
            return Problem::new(ProblemKind::BodyTooLarge, StatusCode::PAYLOAD_TOO_LARGE, "Failed to buffer the request body: length limit exceeded");
        }
        source = e.source();
    }
    Problem::new(ProblemKind::UnreadableBody, StatusCode::BAD_REQUEST, format!("Failed to read the request body: {error}"))
}

fn disk_error(error: std::io::Error) -> Problem {
    Problem::new(ProblemKind::UnreadableBody, StatusCode::INTERNAL_SERVER_ERROR, format!("could not save an uploaded file: {error}"))
}

/// Deletes a temporary file unless `keep` takes its path.
struct TempGuard(std::path::PathBuf);

impl TempGuard {
    fn keep(mut self) -> std::path::PathBuf {
        std::mem::take(&mut self.0)
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// Creates a new file in `dir` (readable only by its owner, on Unix), named `prefix` and
/// random digits. Blocking: call it from `spawn_blocking`, where the guard is made with the
/// file, so a cancelled request can't leave the file behind.
fn create_temp(dir: &std::path::Path, prefix: &str) -> std::io::Result<(std::fs::File, TempGuard)> {
    let mut last = None;
    for _ in 0..8 {
        // The marker's 16 random hex digits.
        let path = dir.join(format!("{prefix}{}", &new_upload_marker()[15..31]));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&path) {
            Ok(file) => return Ok((file, TempGuard(path))),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => last = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free file name")))
}

/// Runs blocking file work on tokio's blocking threads.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> std::io::Result<T> + Send + 'static) -> std::io::Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(std::io::Error::other)?
}

/// Where a part's data goes.
enum Sink {
    Memory(Vec<u8>),
    File(Option<(tokio::fs::File, TempGuard)>, u64, std::collections::hash_map::DefaultHasher),
}

impl Sink {
    async fn write(&mut self, data: &[u8], text: &mut usize) -> Result<(), Problem> {
        if data.is_empty() {
            return Ok(());
        }
        match self {
            Sink::Memory(buf) => {
                *text += data.len();
                if *text > MAX_SPOOLED_TEXT {
                    return Err(too_much_text());
                }
                buf.extend_from_slice(data);
            }
            Sink::File(file, len, hasher) => {
                use std::hash::Hasher;
                use tokio::io::AsyncWriteExt;
                hasher.write(data);
                if file.is_none() {
                    let (created, guard) = blocking(|| create_temp(&std::env::temp_dir(), "crabspec-upload-")).await.map_err(disk_error)?;
                    *file = Some((tokio::fs::File::from_std(created), guard));
                }
                let (handle, _) = file.as_mut().expect("just created");
                handle.write_all(data).await.map_err(disk_error)?;
                *len += data.len() as u64;
            }
        }
        Ok(())
    }

    /// The part's data, or its file (`None` for an empty one).
    async fn finish(self) -> Result<(Bytes, Option<UploadFile>), Problem> {
        match self {
            Sink::Memory(buf) => Ok((Bytes::from(buf), None)),
            Sink::File(None, _, _) => Ok((Bytes::new(), None)),
            Sink::File(Some((mut handle, guard)), len, hasher) => {
                use std::hash::Hasher;
                use tokio::io::AsyncWriteExt;
                handle.flush().await.map_err(disk_error)?;
                drop(handle);
                Ok((Bytes::new(), Some(UploadFile::new(guard.keep(), len, hasher.finish()))))
            }
        }
    }
}

/// After a closing delimiter's `--`: transport padding, then a line break or the body's end,
/// as `multipart_parts` requires.
async fn closing_line(r: &mut BodyReader) -> Result<(), Problem> {
    loop {
        let padding = r.rest().iter().take_while(|b| **b == b' ' || **b == b'\t').count();
        r.at += padding;
        if !r.rest().is_empty() || !r.fill().await? {
            break;
        }
    }
    r.want(2).await?;
    if r.rest().is_empty() || r.rest().starts_with(b"\r\n") {
        Ok(())
    } else {
        Err(form_malformed("multipart", "a closing boundary isn't followed by a line break"))
    }
}

/// The parts of a multipart body read as it arrives, as `multipart_parts` reads a whole one.
async fn spool_parts(r: &mut BodyReader, boundary: &str, shape: &'static FormShape) -> Result<Vec<(String, FormItem)>, Problem> {
    let bad = |detail: &str| form_malformed("multipart", detail);
    let delimiter = format!("--{boundary}").into_bytes();
    let next = format!("\r\n--{boundary}").into_bytes();
    // The first delimiter: at the start, or after a preamble ending with a line break. The
    // preamble is dropped as it is searched, but for what could start the delimiter.
    r.want(delimiter.len()).await?;
    if r.rest().starts_with(&delimiter) {
        r.at += delimiter.len();
    } else {
        loop {
            if let Some(i) = find(r.rest(), &next, 0) {
                r.at += i + next.len();
                break;
            }
            r.at += r.rest().len().saturating_sub(next.len() - 1);
            if !r.fill().await? {
                return Err(bad("no boundary found"));
            }
        }
    }
    let mut parts = Vec::new();
    let mut text = 0;
    loop {
        r.want(2).await?;
        if r.rest().starts_with(b"--") {
            r.at += 2;
            closing_line(r).await?;
            return Ok(parts);
        }
        // Transport padding, then a line break.
        loop {
            let padding = r.rest().iter().take_while(|b| **b == b' ' || **b == b'\t').count();
            r.at += padding;
            if !r.rest().is_empty() || !r.fill().await? {
                break;
            }
        }
        r.want(2).await?;
        if !r.rest().starts_with(b"\r\n") {
            return Err(bad("a boundary isn't followed by a line break"));
        }
        r.at += 2;
        if parts.len() >= MAX_FORM_FIELDS {
            return Err(form_malformed("multipart", format!("more than {MAX_FORM_FIELDS} parts")));
        }
        // The headers, up to a blank line (at once, for a part without any). The search
        // resumes where the last one stopped.
        r.want(2).await?;
        let head_len = if r.rest().starts_with(b"\r\n") {
            0
        } else {
            let mut searched = 0;
            loop {
                if let Some(i) = find(r.rest(), b"\r\n\r\n", searched) {
                    break i + 2;
                }
                searched = r.rest().len().saturating_sub(3);
                if r.rest().len() > MAX_PART_HEAD + 4 {
                    return Err(bad("a part's headers are too long"));
                }
                if !r.fill().await? {
                    return Err(bad("a part's headers don't end"));
                }
            }
        };
        if head_len > MAX_PART_HEAD {
            return Err(bad("a part's headers are too long"));
        }
        let (name, filename, content_type) = part_head(&r.rest()[..head_len]).map_err(|e| form_malformed("multipart", e))?;
        r.at += head_len + 2;
        // Headers are kept (name, filename, type), so they count toward the budget.
        text += head_len;
        if text > MAX_SPOOLED_TEXT {
            return Err(too_much_text());
        }
        let name = name.ok_or_else(|| bad("a part has no name"))?;
        let path = form_key(&name).map_err(|e| form_malformed("multipart", e))?;
        let mut sink = if is_file_shape(shape_at(shape, &path)) { Sink::File(None, 0, upload_hasher()) } else { Sink::Memory(Vec::new()) };
        loop {
            let rest = &r.buf[r.at..];
            if let Some(i) = find(rest, &next, 0) {
                sink.write(&rest[..i], &mut text).await?;
                r.at += i + next.len();
                break;
            }
            // All but what could be the start of the delimiter.
            let safe = rest.len().saturating_sub(next.len() - 1);
            sink.write(&rest[..safe], &mut text).await?;
            r.at += safe;
            if !r.fill().await? {
                return Err(bad("the body ends inside a part"));
            }
        }
        let (data, file) = sink.finish().await?;
        parts.push((name, FormItem::Part { data, filename, content_type, file }));
    }
}

impl Upload {
    /// The file's data, read from its temporary file if it was saved to disk.
    pub async fn into_bytes(self) -> std::io::Result<Bytes> {
        match self.file {
            Some(file) => tokio::fs::read(file.path()).await.map(Bytes::from),
            None => Ok(self.bytes),
        }
    }

    /// Moves the file to `to`, replacing what is there (a symbolic link there is replaced,
    /// not followed). A temporary file held by this `Upload` alone is renamed when `to` is
    /// on the same file system; otherwise (and for a file in memory) the data is written to
    /// a new file beside `to`, which is then renamed over it, so `to` is never left half
    /// written.
    pub async fn persist(self, to: impl AsRef<std::path::Path>) -> std::io::Result<()> {
        let to = to.as_ref().to_path_buf();
        enum Source {
            Memory(Bytes),
            Own(TempGuard),
            Shared(UploadFile),
        }
        let source = match self.file {
            None => Source::Memory(self.bytes),
            Some(file) => match file.into_kept_path() {
                Ok(path) => Source::Own(TempGuard(path)),
                Err(shared) => Source::Shared(shared),
            },
        };
        blocking(move || {
            use std::io::Write;
            if let Source::Own(guard) = &source {
                match std::fs::rename(&guard.0, &to) {
                    Ok(()) => {
                        if let Source::Own(guard) = source {
                            guard.keep();
                        }
                        return Ok(());
                    }
                    // Another file system: copied below.
                    Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {}
                    Err(error) => return Err(error),
                }
            }
            let dir = match to.parent() {
                Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
                _ => std::path::PathBuf::from("."),
            };
            let (mut file, guard) = create_temp(&dir, ".crabspec-persist-")?;
            match &source {
                Source::Memory(bytes) => file.write_all(bytes)?,
                Source::Own(from) => {
                    std::io::copy(&mut std::fs::File::open(&from.0)?, &mut file)?;
                }
                Source::Shared(from) => {
                    std::io::copy(&mut std::fs::File::open(from.path())?, &mut file)?;
                }
            }
            file.sync_all()?;
            drop(file);
            std::fs::rename(&guard.0, &to)?;
            guard.keep();
            Ok(())
        })
        .await
    }
}

// ------------------------------------------------------------------------------ streamed parts

/// The multipart body of an operation marked `x-crabspec-upload: stream`, read part by part
/// as it arrives (after authentication, within axum's `DefaultBodyLimit`): pass a file to
/// object storage without holding it in memory or on disk. crabspec checks the
/// `Content-Type` and the framing; the parts' contents are the handler's to check.
///
/// ```ignore
/// while let Some(mut part) = request.body.next_part().await? {
///     match part.name.as_str() {
///         "title" => title = Some(part.text(1024).await?),
///         "file" => while let Some(chunk) = part.chunk().await? { upload.write(&chunk).await? },
///         _ => {}
///     }
/// }
/// ```
pub struct MultipartStream {
    reader: BodyReader,
    delimiter: Vec<u8>,
    next: Vec<u8>,
    state: StreamState,
    parts: usize,
}

#[derive(PartialEq)]
enum StreamState {
    Start,
    Between,
    InPart,
    Done,
}

/// One part of a [`MultipartStream`]: its name, file name and `Content-Type`, and its data
/// read with [`StreamPart::chunk`].
pub struct StreamPart<'a> {
    stream: &'a mut MultipartStream,
    /// The part's name (the form field).
    pub name: String,
    /// The file name, for a file.
    pub filename: Option<String>,
    pub content_type: Option<String>,
}

impl MultipartStream {
    #[doc(hidden)]
    pub fn new(parts: &axum::http::request::Parts, body: Body) -> Result<Self, Problem> {
        use axum::RequestExt;
        let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let media = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
        if media != "multipart/form-data" {
            let got = if media.is_empty() { "none".to_string() } else { format!("`{media}`") };
            return Err(Problem::new(ProblemKind::UnsupportedMediaType, StatusCode::UNSUPPORTED_MEDIA_TYPE, format!("expected a request body of type `multipart/form-data`, got {got}")));
        }
        let Some(boundary) = media_param(content_type, "boundary").filter(|b| b.len() <= 200) else {
            return Err(Problem::new(ProblemKind::MalformedBody, StatusCode::BAD_REQUEST, "multipart request body without a valid `boundary`"));
        };
        let body = axum::http::Request::from_parts(parts.clone(), body).into_limited_body();
        Ok(MultipartStream {
            reader: BodyReader { body, buf: Vec::new(), at: 0, pending: Bytes::new(), eof: false },
            delimiter: format!("--{boundary}").into_bytes(),
            next: format!("\r\n--{boundary}").into_bytes(),
            state: StreamState::Start,
            parts: 0,
        })
    }

    /// The next part, the rest of the current one skipped; `None` after the last.
    pub async fn next_part(&mut self) -> Result<Option<StreamPart<'_>>, Problem> {
        let bad = |detail: &str| form_malformed("multipart", detail);
        while self.state == StreamState::InPart {
            self.read_chunk().await?;
        }
        let r = &mut self.reader;
        if self.state == StreamState::Start {
            r.want(self.delimiter.len()).await?;
            if r.rest().starts_with(&self.delimiter) {
                r.at += self.delimiter.len();
            } else {
                loop {
                    if let Some(i) = find(r.rest(), &self.next, 0) {
                        r.at += i + self.next.len();
                        break;
                    }
                    r.at += r.rest().len().saturating_sub(self.next.len() - 1);
                    if !r.fill().await? {
                        return Err(bad("no boundary found"));
                    }
                }
            }
            self.state = StreamState::Between;
        }
        if self.state == StreamState::Done {
            return Ok(None);
        }
        r.want(2).await?;
        if r.rest().starts_with(b"--") {
            r.at += 2;
            closing_line(r).await?;
            self.state = StreamState::Done;
            // The epilogue is read (and dropped), so the body limit applies to it.
            loop {
                r.buf.clear();
                r.at = 0;
                if !r.fill().await? {
                    return Ok(None);
                }
            }
        }
        loop {
            let padding = r.rest().iter().take_while(|b| **b == b' ' || **b == b'\t').count();
            r.at += padding;
            if !r.rest().is_empty() || !r.fill().await? {
                break;
            }
        }
        r.want(2).await?;
        if !r.rest().starts_with(b"\r\n") {
            return Err(bad("a boundary isn't followed by a line break"));
        }
        r.at += 2;
        if self.parts >= MAX_FORM_FIELDS {
            return Err(form_malformed("multipart", format!("more than {MAX_FORM_FIELDS} parts")));
        }
        self.parts += 1;
        r.want(2).await?;
        let head_len = if r.rest().starts_with(b"\r\n") {
            0
        } else {
            let mut searched = 0;
            loop {
                if let Some(i) = find(r.rest(), b"\r\n\r\n", searched) {
                    break i + 2;
                }
                searched = r.rest().len().saturating_sub(3);
                if r.rest().len() > MAX_PART_HEAD + 4 {
                    return Err(bad("a part's headers are too long"));
                }
                if !r.fill().await? {
                    return Err(bad("a part's headers don't end"));
                }
            }
        };
        if head_len > MAX_PART_HEAD {
            return Err(bad("a part's headers are too long"));
        }
        let (name, filename, content_type) = part_head(&r.rest()[..head_len]).map_err(|e| form_malformed("multipart", e))?;
        r.at += head_len + 2;
        let name = name.ok_or_else(|| bad("a part has no name"))?;
        self.state = StreamState::InPart;
        Ok(Some(StreamPart { stream: self, name, filename, content_type }))
    }

    /// The next piece of the current part's data; `None` at its end.
    async fn read_chunk(&mut self) -> Result<Option<Bytes>, Problem> {
        if self.state != StreamState::InPart {
            return Ok(None);
        }
        let r = &mut self.reader;
        loop {
            let rest = r.rest();
            match find(rest, &self.next, 0) {
                Some(0) => {
                    r.at += self.next.len();
                    self.state = StreamState::Between;
                    return Ok(None);
                }
                Some(i) => {
                    let data = Bytes::copy_from_slice(&rest[..i]);
                    r.at += i;
                    return Ok(Some(data));
                }
                None => {
                    // All but what could be the start of the delimiter.
                    let safe = rest.len().saturating_sub(self.next.len() - 1);
                    if safe > 0 {
                        let data = Bytes::copy_from_slice(&rest[..safe]);
                        r.at += safe;
                        return Ok(Some(data));
                    }
                    if !r.fill().await? {
                        return Err(form_malformed("multipart", "the body ends inside a part"));
                    }
                }
            }
        }
    }
}

impl StreamPart<'_> {
    /// The next piece of the part's data, as it arrives; `None` at its end.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, Problem> {
        self.stream.read_chunk().await
    }

    /// The whole part, at most `limit` bytes (`413` beyond).
    pub async fn bytes(&mut self, limit: usize) -> Result<Bytes, Problem> {
        let mut out = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            if out.len() + chunk.len() > limit {
                return Err(Problem::new(ProblemKind::BodyTooLarge, StatusCode::PAYLOAD_TOO_LARGE, format!("multipart part `{}` is larger than {limit} bytes", self.name)));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(Bytes::from(out))
    }

    /// The whole part as UTF-8 text, at most `limit` bytes.
    pub async fn text(&mut self, limit: usize) -> Result<String, Problem> {
        let bytes = self.bytes(limit).await?;
        String::from_utf8(bytes.to_vec()).map_err(|_| form_malformed("multipart", format!("part `{}` isn't UTF-8", self.name)))
    }
}

// ------------------------------------------------------------------------------ raw bodies

/// The raw body (`application/octet-stream`, `image/png`, ...) of an operation marked
/// `x-crabspec-upload: stream`, read as it arrives (after authentication, within axum's
/// `DefaultBodyLimit`): pass a large upload on without holding it in memory.
///
/// ```ignore
/// while let Some(chunk) = request.body.chunk().await? {
///     file.write_all(&chunk).await?;
/// }
/// ```
pub struct RawStream {
    reader: BodyReader,
    /// The request's `Content-Type`, if it sent one.
    pub content_type: Option<String>,
}

impl RawStream {
    #[doc(hidden)]
    pub fn new(parts: &axum::http::request::Parts, body: Body) -> Self {
        use axum::RequestExt;
        let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_string);
        let body = axum::http::Request::from_parts(parts.clone(), body).into_limited_body();
        RawStream { reader: BodyReader { body, buf: Vec::new(), at: 0, pending: Bytes::new(), eof: false }, content_type }
    }

    /// The next piece of the body, as it arrives; `None` at its end. A body over axum's
    /// `DefaultBodyLimit` is a `413`.
    pub async fn chunk(&mut self) -> Result<Option<Bytes>, Problem> {
        let r = &mut self.reader;
        if !r.pending.is_empty() {
            return Ok(Some(std::mem::take(&mut r.pending)));
        }
        while !r.eof {
            let frame = std::future::poll_fn(|cx| http_body::Body::poll_frame(std::pin::Pin::new(&mut r.body), cx)).await;
            match frame {
                None => r.eof = true,
                Some(Err(error)) => return Err(body_read_error(error)),
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data()
                        && !data.is_empty()
                    {
                        return Ok(Some(data));
                    }
                }
            }
        }
        Ok(None)
    }

    /// The whole body, at most `limit` bytes (`413` beyond).
    pub async fn bytes(&mut self, limit: usize) -> Result<Bytes, Problem> {
        let mut out = Vec::new();
        while let Some(chunk) = self.chunk().await? {
            if out.len() + chunk.len() > limit {
                return Err(Problem::new(ProblemKind::BodyTooLarge, StatusCode::PAYLOAD_TOO_LARGE, format!("the request body is larger than {limit} bytes")));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(Bytes::from(out))
    }
}

/// Reads the raw body of an operation marked `x-crabspec-upload: disk` into a temporary
/// file as it arrives (within axum's `DefaultBodyLimit`): an [`Upload`] with the request's
/// `Content-Type`, whose `file` is the temporary file (`None`, with empty `bytes`, for an
/// empty body).
#[doc(hidden)]
pub async fn read_raw_to_disk(parts: &axum::http::request::Parts, body: Body) -> Result<Upload, Problem> {
    let mut stream = RawStream::new(parts, body);
    let mut sink = Sink::File(None, 0, upload_hasher());
    let mut text = 0;
    while let Some(chunk) = stream.chunk().await? {
        sink.write(&chunk, &mut text).await?;
    }
    let (_, file) = sink.finish().await?;
    Ok(Upload { filename: None, content_type: stream.content_type, bytes: Bytes::new(), file })
}

/// A stream's rejection (`?` on [`MultipartStream`]) keeps its status (`400`, `413`).
impl From<Problem> for Error {
    fn from(problem: Problem) -> Self {
        Error::new(problem.status, problem.title)
    }
}
