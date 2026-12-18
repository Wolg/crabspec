//! `crabspec skill`: the Agent Skill in `skills/crabspec`, embedded in the binary, installed
//! where coding agents look for skills.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde_json::{Value, json};

use super::files::read_existing;
use super::output::{FileSets, Format, Outcome, Res, invalid, usage};

/// The skill's files, relative to its directory.
pub const FILES: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("../../skills/crabspec/SKILL.md")),
    (
        "references/cli.md",
        include_str!("../../skills/crabspec/references/cli.md"),
    ),
    (
        "references/diagnostics.md",
        include_str!("../../skills/crabspec/references/diagnostics.md"),
    ),
    (
        "references/typespec.md",
        include_str!("../../skills/crabspec/references/typespec.md"),
    ),
];

/// What `install` wrote, so a later install can tell its own files from files the user
/// edited: `{"crabspec": version, "files": {path: hash}}`.
const RECORD: &str = ".crabspec-skill.json";

/// A file's contents as installed: `SKILL.md` gets this binary's version in `metadata`.
pub fn render(path: &str, text: &str) -> String {
    if path != "SKILL.md" {
        return text.to_string();
    }
    text.lines()
        .map(|line| {
            if line.trim_start().starts_with("crabspec-version:") {
                format!("  crabspec-version: \"{}\"", env!("CARGO_PKG_VERSION"))
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// FNV-1a, 64 bits: stable across Rust versions, unlike `DefaultHasher`. Only detects edits.
fn hash(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

pub struct InstallArgs {
    pub claude: bool,
    pub agents: bool,
    pub user: bool,
    pub dir: Option<PathBuf>,
    pub force: bool,
    pub dry_run: bool,
    pub format: Format,
}

/// The skill directories to install into: `(root, directory relative to it)`. Paths are
/// shown relative to the root, and no symlink below it is written through.
fn targets(args: &InstallArgs) -> Res<Vec<(PathBuf, PathBuf)>> {
    if let Some(dir) = &args.dir {
        return Ok(vec![(dir.clone(), PathBuf::from("crabspec"))]);
    }
    let base = if args.user {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .ok_or_else(|| usage("--user: neither HOME nor USERPROFILE is set; use --dir"))?;
        PathBuf::from(home)
    } else {
        PathBuf::new()
    };
    // Neither flag: both, so Claude Code and agents reading `.agents/skills` (Codex) find it.
    let (claude, agents) = if args.claude || args.agents {
        (args.claude, args.agents)
    } else {
        (true, true)
    };
    let mut out = Vec::new();
    if claude {
        out.push((base.clone(), PathBuf::from(".claude/skills/crabspec")));
    }
    if agents {
        out.push((base, PathBuf::from(".agents/skills/crabspec")));
    }
    Ok(out)
}

/// Whether `path` itself is a symlink.
fn is_symlink(path: &Path) -> Res<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_symlink()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(invalid(format!("reading {}: {e}", path.display()))),
    }
}

/// Refuses a symlink anywhere on `root/relative` below `root`: writing through one could land
/// outside the project. `--force` allows symlinked directories; a symlinked file is never
/// written through (it is replaced), and that is `--force` only too.
fn check_symlinks(root: &Path, relative: &Path, force: bool) -> Res<()> {
    let mut path = root.to_path_buf();
    for part in relative.components() {
        path.push(part);
        if !force && is_symlink(&path)? {
            return Err(invalid(format!(
                "{} is a symlink; refusing to write the skill through it (remove it, or pass --force)",
                path.display()
            )));
        }
    }
    Ok(())
}

/// Writes `contents` to `path`, replacing a symlink there instead of writing through it.
fn write_file(path: &Path, contents: &str) -> Res<()> {
    if is_symlink(path)? {
        std::fs::remove_file(path).with_context(|| format!("removing {}", path.display()))?;
    }
    std::fs::write(path, contents).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

fn read_record(dir: &Path) -> Res<BTreeMap<String, String>> {
    let Some(bytes) = read_existing(&dir.join(RECORD))? else {
        return Ok(BTreeMap::new());
    };
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|e| invalid(format!("{}: {e}", dir.join(RECORD).display())))?;
    Ok(value["files"]
        .as_object()
        .map(|files| {
            files
                .iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default())
}

/// `crabspec skill install`.
pub fn install(args: InstallArgs) -> Res<Outcome> {
    let human = args.format == Format::Human;
    let mut outcome = Outcome::new("skill install");
    outcome.mode = Some(if args.dry_run { "dry-run" } else { "write" });
    let mut sets = FileSets::default();
    let mut installed = Vec::new();
    for (root, skill_dir) in targets(&args)? {
        let dir = root.join(&skill_dir);
        // Everything is checked before anything is written.
        for (relative, _) in FILES {
            check_symlinks(&root, &skill_dir.join(relative), args.force)?;
        }
        check_symlinks(&root, &skill_dir.join(RECORD), args.force)?;
        // A symlinked record (only with --force) is replaced, never read or truncated.
        let old = if is_symlink(&dir.join(RECORD))? {
            BTreeMap::new()
        } else {
            read_record(&dir)?
        };
        let mut record = BTreeMap::new();
        let mut writes = Vec::new();
        for (relative, text) in FILES {
            let contents = render(relative, text);
            let path = dir.join(relative);
            let shown = super::paths::slash(&skill_dir.join(relative));
            match read_existing(&path)? {
                None => {
                    sets.created.push(shown);
                    writes.push((path, contents.clone()));
                }
                Some(existing) if existing == contents.as_bytes() => sets.unchanged.push(shown),
                Some(existing) if args.force || old.get(*relative) == Some(&hash(&existing)) => {
                    sets.changed.push(shown);
                    writes.push((path, contents.clone()));
                }
                Some(_) => {
                    // Edited since it was installed (or not installed by crabspec): kept.
                    sets.skipped.push(shown);
                    if let Some(previous) = old.get(*relative) {
                        record.insert(relative.to_string(), previous.clone());
                    }
                    continue;
                }
            }
            record.insert(relative.to_string(), hash(contents.as_bytes()));
        }
        if !args.dry_run {
            for (path, contents) in &writes {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("creating {}", parent.display()))?;
                }
                write_file(path, contents)?;
            }
            let value = json!({"crabspec": env!("CARGO_PKG_VERSION"), "files": record});
            write_file(
                &dir.join(RECORD),
                &(serde_json::to_string_pretty(&value).expect("JSON values always serialize")
                    + "\n"),
            )?;
        }
        installed.push(super::paths::slash(&skill_dir));
    }
    if human {
        let verb = if args.dry_run {
            "would install"
        } else {
            "installed"
        };
        eprintln!(
            "{verb} the crabspec skill ({}) in {}: {} created, {} updated, {} unchanged",
            env!("CARGO_PKG_VERSION"),
            installed.join(", "),
            sets.created.len(),
            sets.changed.len(),
            sets.unchanged.len()
        );
        for path in &sets.skipped {
            eprintln!("kept {path}: edited since it was installed");
        }
    }
    if !sets.skipped.is_empty() {
        outcome.next.push(format!(
            "{} skill file(s) were edited and kept: compare with `crabspec skill print`, or pass `--force` to overwrite them",
            sets.skipped.len()
        ));
    }
    outcome.data.insert("directories".into(), json!(installed));
    outcome.files = Some(sets);
    Ok(outcome)
}

/// `crabspec skill print`: `SKILL.md` as `install` writes it.
pub fn print() -> Res<Outcome> {
    let (path, text) = FILES[0];
    print!("{}", render(path, text));
    Ok(Outcome::new("skill print"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Agent Skills spec (agentskills.io/specification): `name` matches the directory,
    /// a `description` of at most 1024 characters, only the allowed fields, a short body,
    /// and references one level deep that exist.
    #[test]
    fn the_skill_follows_the_agent_skills_spec() {
        let skill = FILES[0].1;
        let rest = skill.strip_prefix("---\n").expect("frontmatter");
        let end = rest.find("\n---\n").expect("frontmatter end");
        let (front, body) = (&rest[..end], &rest[end + 5..]);
        let mut keys = Vec::new();
        for line in front.lines().filter(|l| !l.starts_with(' ')) {
            let (key, value) = line.split_once(':').unwrap();
            keys.push(key);
            match key {
                "name" => assert_eq!(value.trim(), "crabspec"),
                "description" => {
                    let value = value.trim();
                    assert!(
                        value.len() <= 1024 && value.starts_with("Generates"),
                        "{value}"
                    );
                    assert!(value.contains("Use when"));
                }
                "license" | "compatibility" | "metadata" | "allowed-tools" => {}
                other => panic!("`{other}` isn't a field of the Agent Skills spec"),
            }
        }
        assert!(keys.contains(&"name") && keys.contains(&"description"));
        assert!(front.contains("  crabspec-version: \""));
        assert!(body.lines().count() < 500);
        assert!(render("SKILL.md", skill).contains(&format!(
            "crabspec-version: \"{}\"",
            env!("CARGO_PKG_VERSION")
        )));
        for (path, _) in &FILES[1..] {
            assert!(path.starts_with("references/") && path.matches('/').count() == 1);
            assert!(
                skill.contains(&format!("]({path})")),
                "SKILL.md doesn't link {path}"
            );
        }
    }
}
