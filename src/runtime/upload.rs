
// ------------------------------------------------------------------------------ files


/// A file: a part of a `multipart/form-data` body that the spec types `format: binary` (or,
/// in OpenAPI 3.1, `contentMediaType` without `contentEncoding`).
///
/// Received, it holds what the client sent: the part's bytes, and its `filename` and
/// `Content-Type` when the part had them. To send one, build it with [`Upload::new`] and the
/// `with_` methods. Outside a multipart body (a JSON body, a form), a file is text: it is
/// written as a string (invalid UTF-8 replaced) and read from one.
///
/// An operation marked `x-crabspec-upload: disk` saves each file to a temporary file instead
/// of memory: `file` is set and `bytes` is empty. [`Upload::len`] counts either, and the
/// server's `into_bytes` and `persist` read or move either.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Upload {
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub bytes: crabspec_bytes::Bytes,
    /// The temporary file holding the data, for an operation marked
    /// `x-crabspec-upload: disk`; `bytes` is then empty.
    pub file: Option<UploadFile>,
}

impl Upload {
    pub fn new(bytes: impl Into<crabspec_bytes::Bytes>) -> Self {
        Upload { filename: None, content_type: None, bytes: bytes.into(), file: None }
    }

    /// A file of yours to send, read from disk as it is sent rather than into memory; its
    /// name is the file's (change it with [`Upload::with_filename`]). The file must not
    /// change size until the request is sent.
    pub fn from_path(path: impl AsRef<std::path::Path>) -> std::io::Result<Self> {
        let path = path.as_ref();
        let metadata = std::fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{} is not a file", path.display())));
        }
        let file = UploadFile(std::sync::Arc::new(UploadFileInner { path: path.to_path_buf(), len: metadata.len(), digest: None, owned: false }));
        Ok(Upload { filename: path.file_name().map(|n| n.to_string_lossy().into_owned()), content_type: None, bytes: Default::default(), file: Some(file) })
    }

    /// The size of the file in bytes, in memory or on disk.
    pub fn len(&self) -> u64 {
        match &self.file {
            Some(file) => file.len(),
            None => self.bytes.len() as u64,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The temporary file holding the data, when it was saved to disk.
    pub fn path(&self) -> Option<&std::path::Path> {
        self.file.as_ref().map(UploadFile::path)
    }

    pub fn with_filename(mut self, filename: impl Into<String>) -> Self {
        self.filename = Some(filename.into());
        self
    }

    pub fn with_content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = Some(content_type.into());
        self
    }
}

/// A temporary file holding an upload, deleted when the last clone is dropped (unless
/// `persist` moved it).
#[derive(Clone)]
pub struct UploadFile(std::sync::Arc<UploadFileInner>);

struct UploadFileInner {
    path: std::path::PathBuf,
    len: u64,
    /// The data's hash under [`upload_hasher`], so equal files compare and hash alike; `None`
    /// for a file of yours ([`Upload::from_path`]), which is never read to hash it.
    digest: Option<u64>,
    /// A temporary file the server saved, deleted with its last handle; a file of yours
    /// isn't.
    owned: bool,
}

/// The hasher of files saved to disk: keyed once per process, so a client can't choose two
/// files that collide.
#[doc(hidden)]
pub fn upload_hasher() -> std::collections::hash_map::DefaultHasher {
    use std::hash::BuildHasher;
    static KEYS: std::sync::OnceLock<std::collections::hash_map::RandomState> = std::sync::OnceLock::new();
    KEYS.get_or_init(std::collections::hash_map::RandomState::new).build_hasher()
}

impl Drop for UploadFileInner {
    fn drop(&mut self) {
        if self.owned && !self.path.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl UploadFile {
    #[doc(hidden)]
    pub fn new(path: std::path::PathBuf, len: u64, digest: u64) -> Self {
        UploadFile(std::sync::Arc::new(UploadFileInner { path, len, digest: Some(digest), owned: true }))
    }

    /// Whether this is a temporary file the server saved (deleted with its last handle),
    /// rather than a file of yours ([`Upload::from_path`]).
    pub fn is_temporary(&self) -> bool {
        self.0.owned
    }

    pub fn path(&self) -> &std::path::Path {
        &self.0.path
    }

    pub fn len(&self) -> u64 {
        self.0.len
    }

    pub fn is_empty(&self) -> bool {
        self.0.len == 0
    }

    /// The path, if this is the last handle to the file: the file then outlives it.
    #[doc(hidden)]
    pub fn into_kept_path(self) -> Result<std::path::PathBuf, Self> {
        if !self.0.owned {
            return Err(self);
        }
        match std::sync::Arc::try_unwrap(self.0) {
            Ok(mut inner) => Ok(std::mem::take(&mut inner.path)),
            Err(shared) => Err(UploadFile(shared)),
        }
    }
}

impl std::fmt::Debug for UploadFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UploadFile").field("path", &self.0.path).field("len", &self.0.len).finish()
    }
}

/// Two files are equal when they hold the same data (as `uniqueItems` compares them): the
/// same size and the same 64-bit hash, keyed per process so a client can't choose a collision.
impl PartialEq for UploadFile {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
            || match (self.0.digest, other.0.digest) {
                (Some(a), Some(b)) => self.0.len == other.0.len && a == b,
                // Files of yours: the same file.
                (None, None) => self.0.path == other.0.path,
                _ => false,
            }
    }
}

impl Eq for UploadFile {}

impl std::hash::Hash for UploadFile {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        match self.0.digest {
            Some(digest) => (self.0.len, digest).hash(state),
            None => self.0.path.hash(state),
        }
    }
}

impl Upload {
    /// The file's identity for `uniqueItems`: its size and keyed hash, the same in memory
    /// and on disk, and binary-safe.
    #[doc(hidden)]
    pub fn unique_key(&self) -> String {
        let digest = match &self.file {
            Some(file) if file.0.digest.is_some() => file.0.digest.unwrap_or_default(),
            Some(file) => {
                use std::hash::Hasher;
                let mut hasher = upload_hasher();
                hasher.write(file.0.path.as_os_str().as_encoded_bytes());
                hasher.finish()
            }
            None => {
                use std::hash::Hasher;
                let mut hasher = upload_hasher();
                hasher.write(&self.bytes);
                hasher.finish()
            }
        };
        format!("\u{0}crabspec-file:{}:{digest:016x}", self.len())
    }
}

/// The key of the file behind a marker, while [`with_uploads`] decodes.
fn marker_key(text: &str) -> Option<String> {
    UPLOADS.with(|u| {
        u.borrow().as_ref().filter(|(_, _, collecting)| !*collecting).and_then(|(marker, uploads, _)| upload_index(text, marker).and_then(|i| uploads.get(i)).map(Upload::unique_key))
    })
}

impl Validate for Upload {
    #[inline]
    fn validate_at(&self, _: &Path<'_>, _: &mut Vec<ValidationError>) {}
}

thread_local! {
    /// The files of the multipart body being decoded (`false`) or encoded (`true`), and the
    /// request's marker.
    static UPLOADS: std::cell::RefCell<Option<(String, Vec<Upload>, bool)>> = const { std::cell::RefCell::new(None) };
}

/// A marker no client can guess: files travel through `serde_json::Value` as
/// `"<marker><index>"`.
fn upload_marker() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(0);
    format!("\u{0}crabspec-file-{:016x}:", hasher.finish())
}

/// Runs `f` with `uploads` behind `marker`: an [`Upload`] deserialized from `"<marker><i>"`
/// takes `uploads[i]`.
#[doc(hidden)]
pub fn with_uploads<T>(marker: &str, uploads: Vec<Upload>, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<(String, Vec<Upload>, bool)>, Option<UploadKey>);
    impl Drop for Restore {
        fn drop(&mut self) {
            UPLOADS.with(|u| *u.borrow_mut() = self.0.take());
            set_upload_key(self.1);
        }
    }
    let _restore = Restore(UPLOADS.with(|u| u.borrow_mut().replace((marker.to_string(), uploads, false))), set_upload_key(Some(marker_key)));
    f()
}

/// Runs `f` collecting the files it serializes: each [`Upload`] is written as
/// `"<marker><i>"`. Returns `f`'s result, the marker and the files.
#[doc(hidden)]
pub fn collect_uploads<T>(f: impl FnOnce() -> T) -> (T, String, Vec<Upload>) {
    let marker = upload_marker();
    let previous = UPLOADS.with(|u| u.borrow_mut().replace((marker.clone(), Vec::new(), true)));
    let out = f();
    let (_, uploads, _) = UPLOADS.with(|u| std::mem::replace(&mut *u.borrow_mut(), previous)).unwrap_or_default();
    (out, marker, uploads)
}

/// The index in `"<marker><i>"`.
#[doc(hidden)]
pub fn upload_index(text: &str, marker: &str) -> Option<usize> {
    text.strip_prefix(marker)?.parse().ok()
}

/// A fresh marker, for a decoder that fills the files in itself.
#[doc(hidden)]
pub fn new_upload_marker() -> String {
    upload_marker()
}

impl Serialize for Upload {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let marked = UPLOADS.with(|u| {
            u.borrow_mut().as_mut().filter(|(_, _, collecting)| *collecting).map(|(marker, uploads, _)| {
                uploads.push(self.clone());
                format!("{marker}{}", uploads.len() - 1)
            })
        });
        match marked {
            Some(text) => s.serialize_str(&text),
            None if in_canonical() => s.serialize_str(&self.unique_key()),
            None if self.file.is_some() => Err(serde::ser::Error::custom("a file saved to disk can't be written as text; read it with `into_bytes` first")),
            None => s.serialize_str(&String::from_utf8_lossy(&self.bytes)),
        }
    }
}

impl<'de> Deserialize<'de> for Upload {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        let found = UPLOADS.with(|u| {
            u.borrow().as_ref().filter(|(_, _, collecting)| !*collecting).and_then(|(marker, uploads, _)| upload_index(&text, marker).and_then(|i| uploads.get(i).cloned()))
        });
        Ok(found.unwrap_or_else(|| Upload::new(text.into_bytes())))
    }
}
