
// ------------------------------------------------------------------------------ files


/// A file: a part of a `multipart/form-data` body that the spec types `format: binary` (or,
/// in OpenAPI 3.1, `contentMediaType` without `contentEncoding`).
///
/// Received, it holds what the client sent: the part's bytes, and its `filename` and
/// `Content-Type` when the part had them. To send one, build it with [`Upload::new`] and the
/// `with_` methods. Outside a multipart body (a JSON body, a form), a file is text: it is
/// written as a string (invalid UTF-8 replaced) and read from one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Upload {
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub bytes: crabspec_bytes::Bytes,
}

impl Upload {
    pub fn new(bytes: impl Into<crabspec_bytes::Bytes>) -> Self {
        Upload { filename: None, content_type: None, bytes: bytes.into() }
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
    struct Restore(Option<(String, Vec<Upload>, bool)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            UPLOADS.with(|u| *u.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(UPLOADS.with(|u| u.borrow_mut().replace((marker.to_string(), uploads, false))));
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
