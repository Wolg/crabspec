
// ------------------------------------------------------------------------------ files sent from disk

/// The body for reqwest: its files opened now (and checked against the sizes the request
/// was built with), read as reqwest sends it.
fn reqwest_body(body: StreamBody) -> Result<reqwest::Body, ClientError> {
    let mut parts = std::collections::VecDeque::new();
    for segment in body.segments {
        match segment {
            Segment::Bytes(bytes) => parts.push_back(StreamPart::Bytes(bytes)),
            Segment::File { path, len } => {
                let file = std::fs::File::open(&path).map_err(|e| ClientError::Request(format!("opening {}: {e}", path.display())))?;
                let size = file.metadata().map_err(|e| ClientError::Request(format!("reading {}: {e}", path.display())))?.len();
                if size != len {
                    return Err(ClientError::Request(format!("{} changed size after the request was built", path.display())));
                }
                parts.push_back(StreamPart::File { file: tokio::fs::File::from_std(file), left: len, path });
            }
        }
    }
    Ok(reqwest::Body::wrap(FileStreamBody { parts, buf: Vec::new() }))
}

enum StreamPart {
    Bytes(Bytes),
    File { file: tokio::fs::File, left: u64, path: std::path::PathBuf },
}

/// A body of bytes and files, each file read 64 KiB at a time, no further than its size.
struct FileStreamBody {
    parts: std::collections::VecDeque<StreamPart>,
    buf: Vec<u8>,
}

impl http_body::Body for FileStreamBody {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<Option<Result<http_body::Frame<Bytes>, std::io::Error>>> {
        use std::task::Poll;
        let FileStreamBody { parts, buf } = &mut *self;
        loop {
            match parts.front_mut() {
                None => return Poll::Ready(None),
                Some(StreamPart::Bytes(_)) => {
                    let Some(StreamPart::Bytes(bytes)) = parts.pop_front() else { unreachable!() };
                    return Poll::Ready(Some(Ok(http_body::Frame::data(bytes))));
                }
                Some(StreamPart::File { left: 0, .. }) => {
                    parts.pop_front();
                }
                Some(StreamPart::File { file, left, path }) => {
                    let want = (*left).min(64 * 1024) as usize;
                    buf.resize(want, 0);
                    let mut read = tokio::io::ReadBuf::new(&mut buf[..want]);
                    return match tokio::io::AsyncRead::poll_read(std::pin::Pin::new(file), cx, &mut read) {
                        Poll::Pending => Poll::Pending,
                        Poll::Ready(Err(e)) => Poll::Ready(Some(Err(e))),
                        Poll::Ready(Ok(())) if read.filled().is_empty() => Poll::Ready(Some(Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, format!("{} got shorter while it was sent", path.display()))))),
                        Poll::Ready(Ok(())) => {
                            let n = read.filled().len();
                            *left -= n as u64;
                            Poll::Ready(Some(Ok(http_body::Frame::data(Bytes::copy_from_slice(&buf[..n])))))
                        }
                    };
                }
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.parts.is_empty()
    }

    fn size_hint(&self) -> http_body::SizeHint {
        let len = self.parts.iter().map(|p| match p {
            StreamPart::Bytes(b) => b.len() as u64,
            StreamPart::File { left, .. } => *left,
        }).sum();
        http_body::SizeHint::with_exact(len)
    }
}
