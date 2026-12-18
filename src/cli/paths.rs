//! Paths written into generated files: always relative, never absolute.

use std::path::{Component, Path, PathBuf};

/// Lexically normalized absolute form of `path`, for comparing directories.
pub fn absolute(path: &Path) -> PathBuf {
    let joined = std::env::current_dir().unwrap_or_default().join(path);
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// `path` made absolute with symlinks in its existing part resolved, so two paths to the same
/// place compare equal (`/var` and `/private/var` on macOS). The part that doesn't exist yet
/// is kept as written.
pub fn resolve(path: &Path) -> PathBuf {
    let abs = absolute(path);
    let mut existing = abs.as_path();
    let mut rest = Vec::new();
    loop {
        if let Ok(real) = existing.canonicalize() {
            let mut out = real;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                existing = parent;
            }
            _ => return abs,
        }
    }
}

/// `to` relative to the directory `from`, both resolved; `None` if they share no root (two
/// Windows drives).
pub fn relative(from: &Path, to: &Path) -> Option<PathBuf> {
    let from: Vec<Component> = from.components().collect();
    let to: Vec<Component> = to.components().collect();
    if from.first() != to.first() {
        return None;
    }
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for part in &to[common..] {
        out.push(part);
    }
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    Some(out)
}

/// `path` with `/` separators, for files read on any platform.
pub fn slash(path: &Path) -> String {
    // The root is the empty part before the first `/`, so `/a` stays `/a`, not `//a`.
    path.components()
        .map(|c| match c {
            Component::RootDir => String::new(),
            c => c.as_os_str().to_string_lossy().into_owned(),
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// `path` relative to the working directory, without `..` detours (`src/api/../../x.yaml`)
/// and never absolute: for commands in `next` hints, which run from there.
/// When they share only the filesystem root, the relative path would spell out the absolute
/// one, so it becomes `<absolute path>/name`, as for files a spec's `$ref`s read.
pub fn shown(path: &Path) -> String {
    let cwd = resolve(Path::new("."));
    let path = resolve(path);
    let shared = cwd
        .components()
        .zip(path.components())
        .take_while(|(a, b)| a == b)
        .count();
    match relative(&cwd, &path) {
        Some(p) if shared > 1 => slash(&p),
        _ => format!(
            "<absolute path>/{}",
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        ),
    }
}

/// The project a generated directory belongs to: the nearest directory above `dir` (resolved)
/// with a `Cargo.toml` or `.git`. Recorded commands are relative to it.
pub fn project_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .skip(1)
        .find(|d| d.join("Cargo.toml").is_file() || d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Quotes `arg` for a POSIX shell when it contains anything beyond safe path characters, so
/// recorded commands can be pasted back.
pub fn shell_quote(arg: &str) -> String {
    let safe = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-./:=@+,".contains(c));
    if safe {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// A path for a command written into Markdown: quoted, or `None` if it can't be written
/// faithfully and safely (not UTF-8, control characters, backticks).
pub fn markdown_arg(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if text.chars().any(|c| c.is_control() || c == '`') {
        return None;
    }
    Some(shell_quote(&slash(Path::new(text))))
}

/// Where recorded commands for the directory `out` run from, and how to name paths there.
pub struct Anchor {
    /// Resolved directory the commands run from.
    pub dir: PathBuf,
    /// How AGENTS.md (in `out`) describes it.
    pub description: String,
}

impl Anchor {
    pub fn for_dir(out: &Path) -> Anchor {
        let out = resolve(out);
        match project_root(&out) {
            Some(root) => {
                let up = relative(&out, &root).unwrap_or_else(|| PathBuf::from("."));
                Anchor {
                    description: format!(
                        "from the project root ({} from this directory)",
                        slash(&up)
                    ),
                    dir: root,
                }
            }
            None => Anchor {
                description: "from this directory".into(),
                dir: out,
            },
        }
    }

    /// `path` relative to the anchor, for a Markdown command. `None` when the only thing
    /// they share is the filesystem root: `../../../Users/me/spec.yaml` would spell out the
    /// absolute path anyway.
    pub fn arg(&self, path: &Path) -> Option<String> {
        let path = resolve(path);
        let shared = self
            .dir
            .components()
            .zip(path.components())
            .take_while(|(a, b)| a == b)
            .count();
        if shared <= 1 {
            return None;
        }
        markdown_arg(&relative(&self.dir, &path)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths() {
        let r = |a: &str, b: &str| slash(&relative(Path::new(a), Path::new(b)).unwrap());
        assert_eq!(r("/a/b/src/api", "/a/b/openapi.yaml"), "../../openapi.yaml");
        assert_eq!(r("/a/b", "/a/b/src/api"), "src/api");
        assert_eq!(r("/a/b", "/a/b"), ".");
        assert_eq!(r("/a/b", "/c/d.yaml"), "../../c/d.yaml");
        assert_eq!(slash(Path::new("/private/var/x")), "/private/var/x");
        assert_eq!(slash(Path::new("a/b")), "a/b");
    }

    #[test]
    fn shell_quote_leaves_plain_paths_alone() {
        assert_eq!(shell_quote("specs/api.yaml"), "specs/api.yaml");
        assert_eq!(shell_quote("my spec.yaml"), "'my spec.yaml'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(markdown_arg(Path::new("a\nb")), None);
        assert_eq!(markdown_arg(Path::new("a`b")), None);
    }
}
