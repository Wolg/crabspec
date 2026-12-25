
// ------------------------------------------------------------------------------ server-sent events

/// A server-sent event, for [`SseSender::send`]: its `data`, and optionally an `event` type, an
/// `id` and a `retry` delay. See [`sse`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    data: String,
    event: Option<String>,
    id: Option<String>,
    retry: Option<std::time::Duration>,
}

/// An `event` or `id` that can't be sent: it holds a line break (or, in an `id`, a NUL), which
/// would end the field early.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidSseField {
    pub field: &'static str,
}

impl std::fmt::Display for InvalidSseField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "an event's `{}` can't hold a line break", self.field)
    }
}

impl std::error::Error for InvalidSseField {}

impl SseEvent {
    /// An event with this data. Line breaks (`\n`, `\r\n` or `\r`) in it are sent as several
    /// `data:` lines, which the client joins with `\n`.
    pub fn new(data: impl Into<String>) -> Self {
        SseEvent { data: data.into(), event: None, id: None, retry: None }
    }

    /// An event whose data is `value` as JSON (on one line).
    pub fn json(value: &impl serde::Serialize) -> Result<Self, serde_json::Error> {
        Ok(SseEvent::new(serde_json::to_string(value)?))
    }

    /// The event's type: the client's `event` (browsers dispatch it to that listener).
    pub fn event(mut self, event: impl Into<String>) -> Result<Self, InvalidSseField> {
        let event = event.into();
        if event.contains(['\r', '\n']) {
            return Err(InvalidSseField { field: "event" });
        }
        self.event = Some(event);
        Ok(self)
    }

    /// The event's id, which the client sends back as `Last-Event-ID` when it reconnects. An
    /// empty id resets it.
    pub fn id(mut self, id: impl Into<String>) -> Result<Self, InvalidSseField> {
        let id = id.into();
        if id.contains(['\r', '\n', '\0']) {
            return Err(InvalidSseField { field: "id" });
        }
        self.id = Some(id);
        Ok(self)
    }

    /// How long the client waits before reconnecting, from now on.
    pub fn retry(mut self, retry: std::time::Duration) -> Self {
        self.retry = Some(retry);
        self
    }

    /// The event as it goes on the wire, ending with a blank line.
    fn encode(&self) -> String {
        let mut out = String::new();
        if let Some(event) = &self.event {
            out.push_str("event: ");
            out.push_str(event);
            out.push('\n');
        }
        if let Some(id) = &self.id {
            out.push_str("id: ");
            out.push_str(id);
            out.push('\n');
        }
        if let Some(retry) = self.retry {
            out.push_str(&format!("retry: {}\n", retry.as_millis()));
        }
        for line in sse_lines(&self.data) {
            out.push_str("data: ");
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
        out
    }
}

/// `text`'s lines, split at `\r\n`, `\n` or `\r`; an empty text, or a trailing line break, gives
/// an empty last line (so the client sees the same data).
fn sse_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut rest = text;
    loop {
        match rest.find(['\r', '\n']) {
            Some(at) => {
                lines.push(&rest[..at]);
                let skip = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
                rest = &rest[at + skip..];
            }
            None => {
                lines.push(rest);
                return lines;
            }
        }
    }
}

/// The client has gone: the response body was dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SseClosed;

impl std::fmt::Display for SseClosed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the client stopped reading the events")
    }
}

impl std::error::Error for SseClosed {}

struct SseQueue {
    queue: std::collections::VecDeque<Bytes>,
    capacity: usize,
    senders: usize,
    closed: bool,
    reader: Option<std::task::Waker>,
    writers: Vec<std::task::Waker>,
}

type SseShared = std::sync::Arc<std::sync::Mutex<SseQueue>>;

fn sse_lock(shared: &SseShared) -> std::sync::MutexGuard<'_, SseQueue> {
    // A panic while holding the lock leaves the queue consistent (every change is one step).
    shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts a server-sent event stream: the [`SseSender`] to send events with, and the response
/// body, which ends once every sender is dropped (after the events already sent).
///
/// ```ignore
/// let (events, body) = rt::sse(16);
/// tokio::spawn(async move {
///     for n in 0..3 {
///         if events.send(rt::SseEvent::json(&n).unwrap()).await.is_err() {
///             break; // the client went away
///         }
///     }
/// });
/// Ok(StreamResponse::ok(body))
/// ```
///
/// At most `capacity` events wait for the client to read them (at least 1): past that,
/// [`SseSender::send`] waits, so a slow client slows the sender instead of filling memory.
pub fn sse(capacity: usize) -> (SseSender, Body) {
    let shared: SseShared = std::sync::Arc::new(std::sync::Mutex::new(SseQueue {
        queue: std::collections::VecDeque::new(),
        capacity: capacity.max(1),
        senders: 1,
        closed: false,
        reader: None,
        writers: Vec::new(),
    }));
    (SseSender { shared: shared.clone() }, Body::new(SseBody { shared }))
}

/// Sends events to one client; see [`sse`]. Cloning it gives another sender for the same
/// stream.
pub struct SseSender {
    shared: SseShared,
}

impl Clone for SseSender {
    fn clone(&self) -> Self {
        sse_lock(&self.shared).senders += 1;
        SseSender { shared: self.shared.clone() }
    }
}

impl Drop for SseSender {
    fn drop(&mut self) {
        let reader = {
            let mut state = sse_lock(&self.shared);
            state.senders -= 1;
            if state.senders == 0 { state.reader.take() } else { None }
        };
        if let Some(reader) = reader {
            reader.wake();
        }
    }
}

impl SseSender {
    /// Sends an event, waiting while `capacity` events are already waiting for the client.
    /// `Err(SseClosed)` once the client has gone (stop sending then).
    pub async fn send(&self, event: SseEvent) -> Result<(), SseClosed> {
        self.push(Bytes::from(event.encode())).await
    }

    /// Sends a comment, which clients ignore: a keep-alive for proxies that close idle
    /// connections.
    pub async fn comment(&self, text: &str) -> Result<(), SseClosed> {
        let mut out = String::new();
        for line in sse_lines(text) {
            out.push(':');
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
        self.push(Bytes::from(out)).await
    }

    /// Whether the client has gone.
    pub fn is_closed(&self) -> bool {
        sse_lock(&self.shared).closed
    }

    fn push(&self, bytes: Bytes) -> impl std::future::Future<Output = Result<(), SseClosed>> + '_ {
        let mut bytes = Some(bytes);
        std::future::poll_fn(move |cx| {
            // Cloned (and later dropped) outside the lock: waker code may call back in.
            let waker = cx.waker().clone();
            let reader = {
                let mut state = sse_lock(&self.shared);
                if state.closed {
                    return std::task::Poll::Ready(Err(SseClosed));
                }
                if state.queue.len() >= state.capacity {
                    if !state.writers.iter().any(|w| w.will_wake(&waker)) {
                        state.writers.push(waker);
                    }
                    return std::task::Poll::Pending;
                }
                state.queue.push_back(bytes.take().expect("polled after completion"));
                state.reader.take()
            };
            if let Some(reader) = reader {
                reader.wake();
            }
            std::task::Poll::Ready(Ok(()))
        })
    }
}

struct SseBody {
    shared: SseShared,
}

impl Drop for SseBody {
    fn drop(&mut self) {
        let writers = {
            let mut state = sse_lock(&self.shared);
            state.closed = true;
            state.queue.clear();
            std::mem::take(&mut state.writers)
        };
        for writer in writers {
            writer.wake();
        }
    }
}

impl axum::body::HttpBody for SseBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Bytes>, Self::Error>>> {
        // Wakers are woken and dropped after unlocking: dropping one can drop a task holding
        // a sender, whose `Drop` takes the lock.
        let waker = cx.waker().clone();
        let (poll, writers, _replaced) = {
            let mut state = sse_lock(&self.shared);
            match state.queue.pop_front() {
                // Room for one more: every waiting sender tries again (those that lose the race
                // wait again).
                Some(bytes) => (
                    std::task::Poll::Ready(Some(Ok(http_body::Frame::data(bytes)))),
                    std::mem::take(&mut state.writers),
                    None,
                ),
                None if state.senders == 0 => (std::task::Poll::Ready(None), Vec::new(), None),
                None => {
                    let replaced = state.reader.replace(waker);
                    (std::task::Poll::Pending, Vec::new(), replaced)
                }
            }
        };
        for writer in writers {
            writer.wake();
        }
        poll
    }
}
