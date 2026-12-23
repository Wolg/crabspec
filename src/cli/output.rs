//! What a command reports: an exit code, a human summary on stderr, or (with `--format json`)
//! one versioned JSON envelope on stdout.

use serde_json::{Map, Value, json};

/// The version of the `--format json` envelope. Bumped only for incompatible changes; new
/// fields can appear without a bump.
pub const ENVELOPE_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    /// Concise text: summaries and logs on stderr, query results on stdout.
    #[default]
    Human,
    /// One JSON object on stdout, nothing else there; nothing on stderr.
    Json,
}

/// The process exit codes, documented in docs/cli.md.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Ok = 0,
    /// `--check`: the generated files differ from what would be generated now.
    Stale = 1,
    /// Invalid arguments: unknown flags, conflicting options, flags that contradict
    /// `crabspec.json`, an unknown diagnostic code.
    Usage = 2,
    /// `--strict`: a diagnostic weakens the contract; nothing was written.
    Rejected = 3,
    /// The input can't be used: the spec (or a manifest) can't be read or parsed, or the
    /// output directory holds a file in the way.
    Invalid = 4,
    /// An I/O error while writing, or a bug in crabspec.
    Error = 5,
}

impl Exit {
    pub fn status(self) -> &'static str {
        match self {
            Exit::Ok => "ok",
            Exit::Stale => "stale",
            Exit::Rejected => "rejected",
            Exit::Usage | Exit::Invalid | Exit::Error => "error",
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Exit::Usage => "usage",
            Exit::Invalid => "invalid-input",
            _ => "io-or-internal",
        }
    }
}

/// An error with the exit code it maps to.
#[derive(Debug)]
pub struct Failure {
    pub exit: Exit,
    pub error: anyhow::Error,
}

impl From<anyhow::Error> for Failure {
    fn from(error: anyhow::Error) -> Self {
        Failure {
            exit: Exit::Error,
            error,
        }
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Failure::from(anyhow::Error::from(error))
    }
}

pub type Res<T> = Result<T, Failure>;

pub fn usage(message: impl std::fmt::Display) -> Failure {
    Failure {
        exit: Exit::Usage,
        error: anyhow::anyhow!("{message}"),
    }
}

pub fn invalid(message: impl std::fmt::Display) -> Failure {
    Failure {
        exit: Exit::Invalid,
        error: anyhow::anyhow!("{message}"),
    }
}

/// Tags an error with its exit code.
pub trait Tag<T> {
    fn or_invalid(self) -> Res<T>;
}

impl<T, E: Into<anyhow::Error>> Tag<T> for Result<T, E> {
    fn or_invalid(self) -> Res<T> {
        self.map_err(|e| Failure {
            exit: Exit::Invalid,
            error: e.into(),
        })
    }
}

/// Paths a command created, changed, left alone, removed or skipped (or, with `--check` and
/// `--dry-run`, would have).
#[derive(Debug, Default)]
pub struct FileSets {
    pub created: Vec<String>,
    pub changed: Vec<String>,
    pub unchanged: Vec<String>,
    pub removed: Vec<String>,
    /// Files left alone because they are the user's: no `@generated` marker (generate,
    /// handlers) or already there (scaffold).
    pub skipped: Vec<String>,
}

impl FileSets {
    pub fn extend(&mut self, other: FileSets) {
        self.created.extend(other.created);
        self.changed.extend(other.changed);
        self.unchanged.extend(other.unchanged);
        self.removed.extend(other.removed);
        self.skipped.extend(other.skipped);
    }

    /// Whether `--check` fails: something would be created, changed or removed.
    pub fn is_stale(&self) -> bool {
        !(self.created.is_empty() && self.changed.is_empty() && self.removed.is_empty())
    }

    fn to_json(&self) -> Value {
        json!({
            "created": self.created,
            "changed": self.changed,
            "unchanged": self.unchanged,
            "removed": self.removed,
            "skipped": self.skipped,
        })
    }
}

/// What a command did, for both output formats.
#[derive(Debug)]
pub struct Outcome {
    pub command: &'static str,
    pub exit: Exit,
    /// `write`, `check` or `dry-run`, for commands that write files.
    pub mode: Option<&'static str>,
    pub files: Option<FileSets>,
    /// Trait methods missing from handler files (scaffold).
    pub missing_handlers: Vec<Value>,
    /// In the `--report` shape.
    pub diagnostics: Vec<Value>,
    /// Actionable next steps, as plain sentences with the command in backticks.
    pub next: Vec<String>,
    /// Command-specific data (operations, explanations...).
    pub data: Map<String, Value>,
}

impl Outcome {
    pub fn new(command: &'static str) -> Self {
        Outcome {
            command,
            exit: Exit::Ok,
            mode: None,
            files: None,
            missing_handlers: Vec::new(),
            diagnostics: Vec::new(),
            next: Vec::new(),
            data: Map::new(),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("version".into(), json!(ENVELOPE_VERSION));
        map.insert("command".into(), json!(self.command));
        // `diff` exits 1 for breaking changes, not stale code.
        let status = match (self.command, self.exit) {
            ("diff", Exit::Stale) => "breaking",
            (_, exit) => exit.status(),
        };
        map.insert("status".into(), json!(status));
        map.insert("exit_code".into(), json!(self.exit as i32));
        if let Some(mode) = self.mode {
            map.insert("mode".into(), json!(mode));
        }
        if let Some(files) = &self.files {
            map.insert("files".into(), files.to_json());
        }
        if self.mode.is_some() {
            map.insert("missing_handlers".into(), json!(self.missing_handlers));
            map.insert("diagnostics".into(), json!(self.diagnostics));
        }
        for (key, value) in &self.data {
            map.insert(key.clone(), value.clone());
        }
        map.insert("next".into(), json!(self.next));
        Value::Object(map)
    }
}

/// The envelope for a command that failed before producing an outcome.
pub fn error_json(command: &str, failure: &Failure) -> Value {
    json!({
        "version": ENVELOPE_VERSION,
        "command": command,
        "status": failure.exit.status(),
        "exit_code": failure.exit as i32,
        "error": {"kind": failure.exit.kind(), "message": format!("{:#}", failure.error)},
        "next": [],
    })
}

pub fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).expect("JSON values always serialize")
    );
}

/// Prints the `next` hints for a human.
pub fn print_next(next: &[String]) {
    for hint in next {
        eprintln!("next: {hint}");
    }
}
