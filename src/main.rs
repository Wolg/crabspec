use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "crabspec",
    version,
    about = "OpenAPI / TypeSpec in, fast idiomatic Axum out"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Generate an Axum server crate (or module) from an OpenAPI 3.0/3.1 document, or with
    /// `--client-only` just a typed client.
    Generate {
        /// OpenAPI document (YAML or JSON). TypeSpec users: point this at `tsp compile` output.
        spec: PathBuf,
        /// Output directory.
        #[arg(short, long)]
        out: PathBuf,
        /// Crate name (defaults to the output directory's name).
        #[arg(long)]
        name: Option<String>,
        /// Write a module (mod.rs, models.rs, server.rs, rt.rs) to embed in an existing crate.
        #[arg(long)]
        module: bool,
        /// Fail instead of writing if the generated files differ from what is on disk (for CI).
        /// Pass the same options as when generating.
        #[arg(long)]
        check: bool,
        /// String formats to hold as Rust types instead of validated `String`s, comma-separated:
        /// `chrono` or `time` (date-time, date), `uuid`, `ip` (ipv4, ipv6 as std::net types),
        /// `bytes` (byte as Vec<u8>). Your crate needs the chosen crates as dependencies.
        #[arg(long, value_name = "LIST", value_parser = parse_format_types)]
        format_types: Option<crabspec::FormatTypes>,
        /// Also generate `client/`: a typed async client (reqwest) that shares the server's
        /// request and response types. Adds `reqwest` to the crate's dependencies.
        #[arg(long)]
        client: bool,
        /// Generate only the client: `client/` (with the request and response types), the
        /// models and the runtime, without `server/` and without axum. The crate depends on
        /// `reqwest`, `http` and `bytes` instead.
        #[arg(long, conflicts_with = "client")]
        client_only: bool,
        /// Fail, writing nothing, if any diagnostic weakens the contract (an ignored
        /// constraint, a lost type, valid input rejected or a skipped operation).
        #[arg(long)]
        strict: bool,
        /// Write the diagnostics as a JSON array of `{code, pointer, impact, message}` to
        /// this file (`-` for stdout). Written even when `--strict` or `--check` fails.
        #[arg(long, value_name = "PATH")]
        report: Option<PathBuf>,
    },
    /// Write handler stubs you own: `impl <Tag>Api for App` with every operation, an
    /// `impl Security` that rejects everything until written, and an AGENTS.md. Existing
    /// files are never overwritten; for those, the methods the spec added are listed instead.
    Scaffold {
        /// OpenAPI document (YAML or JSON), the same one passed to `crabspec generate`.
        spec: PathBuf,
        /// Output directory, e.g. `src/handlers`.
        #[arg(short, long)]
        out: PathBuf,
        /// Rust path to the generated API module from this crate.
        #[arg(long, default_value = "crate::api")]
        api: String,
        /// A handlers manifest (`crabspec.handlers.yaml`): operations it assigns to a
        /// generator get a one-line delegate to the generated function instead of a stub.
        #[arg(long, value_name = "MANIFEST")]
        handlers: Option<PathBuf>,
    },
    /// Generate handler bodies for the operations a handlers manifest assigns to a generator,
    /// into each generator's `out` directory (generated files, like the API's).
    Handlers {
        /// OpenAPI document; defaults to the manifest's `spec` (relative to the manifest).
        spec: Option<PathBuf>,
        /// The handlers manifest.
        #[arg(long, default_value = "crabspec.handlers.yaml")]
        manifest: PathBuf,
        /// Fail instead of writing if the generated files differ from what is on disk (for CI).
        #[arg(long)]
        check: bool,
    },
}

fn read_manifest(path: &Path) -> Result<crabspec::Manifest> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    crabspec::Manifest::parse(&text).with_context(|| format!("in {}", path.display()))
}

/// Refuses an output directory reached through a symlink: it could lead outside `base`.
/// (`out` itself is checked to be relative and free of `..` when the manifest is read.)
fn no_symlinks(base: &Path, out: &str) -> Result<()> {
    let mut path = base.to_path_buf();
    for part in Path::new(out).components() {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => bail!(
                "{} is a symlink; a generator's `out` must be a real directory below the manifest",
                path.display()
            ),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }
    Ok(())
}

/// Lexically normalized absolute form of `path`, for comparing directories.
fn absolute(path: &Path) -> PathBuf {
    let joined = std::env::current_dir().unwrap_or_default().join(path);
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// `crabspec handlers`: runs every generator first, so nothing is written unless all succeed.
fn handlers(spec: Option<PathBuf>, manifest_path: &Path, check: bool) -> Result<()> {
    let manifest = read_manifest(manifest_path)?;
    let base = manifest_path.parent().unwrap_or(Path::new(""));
    let spec = match (spec, &manifest.spec) {
        (Some(spec), _) => spec,
        (None, Some(spec)) => base.join(spec),
        (None, None) => bail!(
            "no spec: pass it on the command line or set `spec:` in {}",
            manifest_path.display()
        ),
    };
    let spec = load_spec(&spec)?;
    let outputs = crabspec::handlers_spec(&spec, &manifest)?;
    let mut planned = Vec::new();
    for output in &outputs {
        no_symlinks(base, &output.out)?;
        let out = base.join(&output.out);
        let leftovers = stale_files_in(&out, &output.files, owned_rust_files(&out))?;
        planned.push((out, leftovers));
    }
    if check {
        let mut failures = Vec::new();
        for (output, (out, leftovers)) in outputs.iter().zip(&planned) {
            if let Err(e) = check_files(out, &output.files, leftovers, "crabspec handlers") {
                failures.push(format!("{} ({}): {e}", output.name, out.display()));
            }
        }
        if !failures.is_empty() {
            bail!("{}", failures.join("\n"));
        }
        return Ok(());
    }
    for (output, (out, leftovers)) in outputs.iter().zip(&planned) {
        write_files(out, &output.files)?;
        for path in leftovers {
            std::fs::remove_file(path).with_context(|| format!("removing {}", path.display()))?;
            eprintln!("removed {}: no longer generated", path.display());
        }
        eprintln!(
            "generated {} files in {} ({})",
            output.files.len(),
            out.display(),
            output.name
        );
        for line in &output.setup {
            eprintln!("  setup: {line}");
        }
    }
    Ok(())
}

/// Loads a spec, following its `$ref`s to other local files, and says which files were read:
/// `$ref`s can point anywhere on the machine, not only into the spec's directory.
fn load_spec(path: &Path) -> Result<crabspec::Spec> {
    let spec = crabspec::Spec::load(path)?;
    let files = spec.files();
    if !files.is_empty() {
        eprintln!(
            "read {} other file(s) referenced by {}: {}",
            files.len(),
            path.display(),
            files.join(", ")
        );
    }
    Ok(spec)
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Handlers {
            spec,
            manifest,
            check,
        } => handlers(spec, &manifest, check),
        Command::Scaffold {
            spec,
            out,
            api,
            handlers,
        } => {
            let loaded = load_spec(&spec)?;
            let mut command = format!(
                "crabspec scaffold {} -o {}",
                command_path(&spec),
                command_path(&out)
            );
            if api != "crate::api" {
                command.push_str(&format!(" --api {}", shell_quote(&api)));
            }
            let manifest = match &handlers {
                Some(path) => {
                    command.push_str(&format!(" --handlers {}", command_path(path)));
                    let manifest = read_manifest(path)?;
                    let base = path.parent().unwrap_or(Path::new(""));
                    for (name, generator_out) in manifest.outputs() {
                        let (a, b) = (absolute(&base.join(&generator_out)), absolute(&out));
                        if a.starts_with(&b) || b.starts_with(&a) {
                            bail!(
                                "generator `{name}` writes {}, which overlaps the scaffold's {}",
                                a.display(),
                                b.display()
                            );
                        }
                    }
                    Some(manifest)
                }
                None => None,
            };
            let files = crabspec::scaffold_spec(
                &loaded,
                &crabspec::ScaffoldOptions {
                    api_path: api,
                    handlers: manifest.clone(),
                },
                &command,
            )?;
            let mod_existed = read_existing(&out.join("mod.rs"))?.is_some();
            scaffold_files(&out, &files)?;
            if let Some(manifest) = &manifest {
                let notes = crabspec::scaffold_setup_spec(&loaded, manifest)?;
                if !notes.is_empty() {
                    eprintln!(
                        "methods assigned in the manifest delegate to generated code; it needs:"
                    );
                    for (module, dependency) in notes {
                        eprintln!(
                            "  - `mod {module};` in the crate root (run `crabspec handlers` to generate it)"
                        );
                        if mod_existed {
                            eprintln!("  - in {}: {dependency}", out.join("mod.rs").display());
                        }
                    }
                }
            }
            Ok(())
        }
        Command::Generate {
            spec,
            out,
            name,
            module,
            check,
            format_types,
            client,
            client_only,
            strict,
            report,
        } => {
            let format_types = format_types.unwrap_or_default();
            let loaded = load_spec(&spec)?;
            let crate_name = name.clone().unwrap_or_else(|| {
                out.file_name()
                    .map(|n| {
                        // Cargo package names: letters, digits, `_`, `-`; `my.api` becomes `my_api`.
                        let name: String = n
                            .to_string_lossy()
                            .chars()
                            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                            .collect();
                        if name.starts_with(|c: char| c.is_ascii_digit()) {
                            format!("api_{name}")
                        } else {
                            name
                        }
                    })
                    .unwrap_or_else(|| "api".into())
            });
            let mut command = format!(
                "crabspec generate {} -o {}",
                command_path(&spec),
                command_path(&out)
            );
            if let Some(name) = &name {
                command.push_str(&format!(" --name {}", shell_quote(name)));
            }
            if module {
                command.push_str(" --module");
            }
            let format_arg = format_types.to_arg();
            if !format_arg.is_empty() {
                command.push_str(&format!(" --format-types {format_arg}"));
            }
            if client {
                command.push_str(" --client");
            }
            if client_only {
                command.push_str(" --client-only");
            }
            let output = crabspec::generate_spec(
                &loaded,
                &crabspec::Options {
                    crate_name,
                    module_only: module,
                    command: Some(command),
                    format_types,
                    client,
                    client_only,
                },
            )?;
            let base = if module { out.clone() } else { out.join("src") };
            legacy_conflicts(&base)?;
            let leftovers = stale_files(&out, &base, &output.files)?;
            for warning in &output.warnings {
                eprintln!("warning: {warning}");
            }
            if let Some(report) = &report {
                let json = crabspec::report_json(&output.diagnostics);
                if report.as_os_str() == "-" {
                    print!("{json}");
                } else {
                    std::fs::write(report, json)
                        .with_context(|| format!("writing {}", report.display()))?;
                }
            }
            if strict {
                let fatal = output
                    .diagnostics
                    .iter()
                    .filter(|d| d.impact.is_contract_loss())
                    .count();
                if fatal > 0 {
                    bail!(
                        "--strict: {fatal} diagnostic(s) weaken the contract; nothing was written"
                    );
                }
            }
            if check {
                return check_files(&out, &output.files, &leftovers, "crabspec generate").map_err(|e| {
                    match recorded_format_types(&base) {
                        Some(recorded) if recorded != format_arg => e.context(format!(
                            "the code on disk was generated with `--format-types {recorded}`; pass the same option to `--check`"
                        )),
                        None if !format_arg.is_empty() && base.join(if module { "mod.rs" } else { "lib.rs" }).exists() => e.context(
                            "the code on disk was generated without `--format-types`",
                        ),
                        _ => e,
                    }
                });
            }
            write_files(&out, &output.files)?;
            for path in &leftovers {
                std::fs::remove_file(path)
                    .with_context(|| format!("removing {}", path.display()))?;
                eprintln!("removed {}: no longer generated", path.display());
            }
            eprintln!(
                "generated {} files in {}",
                output.files.len(),
                out.display()
            );
            Ok(())
        }
    }
}

/// The `--format-types` the code in `base` was generated with, from the comment crabspec
/// writes into `mod.rs` (or `lib.rs`).
fn recorded_format_types(base: &Path) -> Option<String> {
    ["mod.rs", "lib.rs"].iter().find_map(|file| {
        let text = std::fs::read_to_string(base.join(file)).ok()?;
        let line = text
            .lines()
            .find_map(|l| l.strip_prefix("// Generated with `--format-types "))?;
        Some(line.trim_end_matches("`.").to_string())
    })
}

fn parse_format_types(list: &str) -> Result<crabspec::FormatTypes, String> {
    crabspec::FormatTypes::parse(list)
}

/// The marker every generated file carries. Its presence anywhere means "regeneration may
/// overwrite this file"; removing it hands the file over to the user.
const GENERATED_MARKER: &str = "@generated by crabspec";

/// How generated Rust files start. Deleting a file needs more than the marker somewhere in
/// it: only a file that starts like crabspec's own output counts as crabspec's.
const GENERATED_HEADER: &str = "// @generated by crabspec.";

/// Whether a file starts with the generated header (after a UTF-8 BOM, if an editor added one).
fn starts_with_header(text: &[u8]) -> bool {
    text.strip_prefix(b"\xEF\xBB\xBF".as_slice())
        .unwrap_or(text)
        .starts_with(GENERATED_HEADER.as_bytes())
}

/// A path for a recorded command. Non-UTF-8 paths can't be written into the Markdown
/// faithfully: say so instead of recording a command that points elsewhere.
fn command_path(path: &Path) -> String {
    match path.to_str() {
        Some(text) => shell_quote(text),
        None => {
            eprintln!(
                "warning: {} isn't valid UTF-8; AGENTS.md shows an approximate command",
                path.display()
            );
            shell_quote(&path.display().to_string())
        }
    }
}

/// Quotes `arg` for a POSIX shell when it contains anything beyond safe path characters, so
/// recorded commands can be pasted back.
fn shell_quote(arg: &str) -> String {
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

/// Reads a file that may not exist. `Ok(None)` only for "not found": any other error (no
/// permission, a directory) is reported rather than treated as absence, so nothing is ever
/// overwritten because it couldn't be read. Contents are bytes: invalid UTF-8 is still a file.
fn read_existing(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

/// Formats one new Rust file through rustfmt's stdin, so rustfmt can't follow `mod`
/// declarations into other (user-owned) files. Best effort: without rustfmt, or if it fails,
/// the file is still valid, just denser.
fn rustfmt(code: &str) -> String {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let child = Command::new("rustfmt")
        .args(["--edition", "2024", "--emit", "stdout"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return code.to_string();
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(code.as_bytes());
    }
    match child.wait_with_output() {
        Ok(output) if output.status.success() && !output.stdout.is_empty() => {
            String::from_utf8(output.stdout).unwrap_or_else(|_| code.to_string())
        }
        _ => code.to_string(),
    }
}

/// What an existing scaffold file implements of `trait_name`.
struct Implemented {
    methods: Vec<String>,
    /// Something can't be judged without compiling: an impl or method behind `cfg`/`cfg_attr`,
    /// or an impl whose trait or type is named through a path that may mean something else.
    uncertain: bool,
}

/// Reads `impl <trait_name> for App` blocks from an existing scaffold file. Confident
/// matches: the trait named bare or through a `crate::`/`super::` path ending in
/// `server::<trait_name>`, for the type `App` named bare. Other impls that might be the same
/// (`impl x::PetsApi for App`, `impl PetsApi for x::App`) mark the result uncertain instead of
/// counting. `None` if the file doesn't parse.
fn implemented_methods(source: &[u8], trait_name: &str) -> Option<Implemented> {
    use syn::ext::IdentExt;
    let conditional = |attrs: &[syn::Attribute]| {
        attrs
            .iter()
            .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
    };
    let source = std::str::from_utf8(source).ok()?;
    let file = syn::parse_file(source).ok()?;
    let mut found = Implemented {
        methods: Vec::new(),
        uncertain: false,
    };
    for item in file.items {
        let syn::Item::Impl(block) = item else {
            continue;
        };
        let Some((path, _)) = &block.trait_ else {
            continue;
        };
        let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        if segments.last().is_none_or(|last| last != trait_name) {
            continue;
        }
        let trait_sure = path.leading_colon.is_none()
            && match segments.as_slice() {
                [_] => true,
                [root, .., parent, _] => (root == "crate" || root == "super") && parent == "server",
                _ => false,
            };
        let (type_named_app, type_sure) = match &*block.self_ty {
            syn::Type::Path(p) if p.qself.is_none() => {
                let last_is_app = p.path.segments.last().is_some_and(|s| s.ident == "App");
                (
                    last_is_app,
                    last_is_app && p.path.segments.len() == 1 && p.path.leading_colon.is_none(),
                )
            }
            _ => (false, false),
        };
        if !type_named_app {
            continue;
        }
        if !(trait_sure && type_sure) {
            found.uncertain = true;
            continue;
        }
        found.uncertain |= conditional(&block.attrs);
        for item in block.items {
            if let syn::ImplItem::Fn(f) = item {
                found.uncertain |= conditional(&f.attrs);
                found.methods.push(f.sig.ident.unraw().to_string());
            }
        }
    }
    Some(found)
}

/// Writes scaffold files that don't exist yet. Existing files are the user's: they are only
/// read, to report trait methods the spec added since they were written.
fn scaffold_files(out: &Path, files: &[crabspec::ScaffoldFile]) -> Result<()> {
    let mod_exists = read_existing(&out.join("mod.rs"))?.is_some();
    let mut created = 0;
    for file in files {
        let path = out.join(&file.path);
        if let Some(existing) = read_existing(&path)? {
            let Some(trait_name) = &file.trait_name else {
                continue;
            };
            match implemented_methods(&existing, trait_name) {
                Some(done) => {
                    if done.uncertain {
                        eprintln!(
                            "{}: an `impl {trait_name}` here uses cfg attributes or qualified paths; check it against the spec by hand",
                            path.display()
                        );
                    }
                    let missing: Vec<&str> = file
                        .methods
                        .iter()
                        .filter(|m| !done.methods.contains(m))
                        .map(String::as_str)
                        .collect();
                    if !missing.is_empty() {
                        eprintln!(
                            "{}: `impl {trait_name} for App` lacks {} (the build fails until they are added)",
                            path.display(),
                            missing.join(", ")
                        );
                    }
                }
                None => eprintln!(
                    "{}: couldn't parse it to compare with the spec; check `impl {trait_name}` by hand",
                    path.display()
                ),
            }
            continue;
        }
        let contents = if file.path.ends_with(".rs") {
            rustfmt(&file.contents)
        } else {
            file.contents.clone()
        };
        std::fs::create_dir_all(out)?;
        // `create_new` fails instead of truncating if the file appeared since it was checked.
        let mut handle = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .with_context(|| format!("creating {}", path.display()))?;
        std::io::Write::write_all(&mut handle, contents.as_bytes())
            .with_context(|| format!("writing {}", path.display()))?;
        created += 1;
        eprintln!("created {}", path.display());
        if mod_exists && file.path.ends_with(".rs") && file.path != "mod.rs" {
            let module = file.path.trim_end_matches(".rs");
            eprintln!("  add `mod {module};` to {}", out.join("mod.rs").display());
        }
    }
    if created == 0 {
        eprintln!("nothing to create: every file exists");
    }
    Ok(())
}

fn write_files(out: &Path, files: &[(String, String)]) -> Result<()> {
    for (relative, contents) in files {
        let path = out.join(relative);
        if let Some(existing) = read_existing(&path)?
            && !contains(&existing, GENERATED_MARKER)
        {
            eprintln!(
                "skipping {}: it has no `{GENERATED_MARKER}` marker, so it was edited by hand",
                path.display()
            );
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, contents).with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}

/// `models.rs`/`server.rs` from the single-file layout, taken over by hand (no generated
/// header), can't coexist with the `models/`/`server/` directories crabspec now writes: Rust
/// rejects the ambiguous module. They are the user's, so stop rather than delete them.
fn legacy_conflicts(base: &Path) -> Result<()> {
    for name in ["models", "server"] {
        let legacy = base.join(format!("{name}.rs"));
        if let Some(text) = read_existing(&legacy)?
            && !starts_with_header(&text)
        {
            bail!(
                "{} was edited by hand, but crabspec now generates {name}/ instead (one file per {}). \
                 Move your changes out of it and delete it, then generate again.",
                legacy.display(),
                if name == "models" { "schema" } else { "tag" }
            );
        }
    }
    Ok(())
}

/// Generated files from an earlier run that this run no longer produces: models and tags
/// removed from the spec, and `models.rs`/`server.rs` from the single-file layout. Only files
/// that start with crabspec's generated header count: anything else is left alone.
fn stale_files(out: &Path, base: &Path, files: &[(String, String)]) -> Result<Vec<PathBuf>> {
    // `formats.rs` exists only with `--format-types`.
    let mut candidates = vec![
        base.join("models.rs"),
        base.join("server.rs"),
        base.join("formats.rs"),
    ];
    for dir in ["models", "server", "client"] {
        if let Ok(entries) = std::fs::read_dir(base.join(dir)) {
            candidates.extend(entries.flatten().map(|e| e.path()));
        }
    }
    stale_files_in(out, files, candidates)
}

/// Every `.rs` file under `dir`, recursively: a generator owns its whole output directory.
fn owned_rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            // Symlinks are never followed or collected: they may point anywhere.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                found.push(entry.path());
            }
        }
    }
    found.sort();
    found
}

/// The `candidates` that this run doesn't produce and that start with crabspec's generated
/// header (anything else is the user's and stays).
fn stale_files_in(
    out: &Path,
    files: &[(String, String)],
    candidates: Vec<PathBuf>,
) -> Result<Vec<PathBuf>> {
    let produced: std::collections::HashSet<PathBuf> = files
        .iter()
        .map(|(relative, _)| out.join(relative))
        .collect();
    let mut stale = Vec::new();
    for path in candidates {
        if path.extension().is_none_or(|e| e != "rs") || produced.contains(&path) || !path.is_file()
        {
            continue;
        }
        if read_existing(&path)?.is_some_and(|text| starts_with_header(&text)) {
            stale.push(path);
        }
    }
    Ok(stale)
}

/// Lists generated files that are missing or differ from what would be generated now, and
/// leftovers that regeneration would remove. Files without the marker were taken over by
/// hand and are not checked.
fn check_files(
    out: &Path,
    files: &[(String, String)],
    leftovers: &[PathBuf],
    command: &str,
) -> Result<()> {
    let mut stale = Vec::new();
    for (relative, contents) in files {
        let outdated = match read_existing(&out.join(relative))? {
            None => true,
            Some(existing) => {
                contains(&existing, GENERATED_MARKER) && existing != contents.as_bytes()
            }
        };
        if outdated {
            stale.push(relative.clone());
        }
    }
    stale.extend(
        leftovers
            .iter()
            .map(|p| format!("{} (no longer generated)", p.display())),
    );
    if stale.is_empty() {
        eprintln!("up to date");
        Ok(())
    } else {
        bail!(
            "generated code is stale; run `{command}` again. Out of date: {}",
            stale.join(", ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn implemented_methods_reads_the_trait_impl_only() {
        let source = br#"
            // fn create(&self) is coming
            impl PetsApi for App {
                async fn r#type(&self) {}
                async fn list(&self) {}
            }
            impl Other for App { fn create(&self) {} }
        "#;
        let found = implemented_methods(source, "PetsApi").unwrap();
        assert_eq!(found.methods, ["type", "list"]);
        assert!(!found.uncertain);

        // A confident `crate::`-rooted path counts; a disabled method makes it uncertain.
        let found = implemented_methods(
            br#"impl crate::api::server::PetsApi for App { #[cfg(any())] async fn create(&self) {} }"#,
            "PetsApi",
        )
        .unwrap();
        assert_eq!(found.methods, ["create"]);
        assert!(found.uncertain);

        // Impls that might be something else never count, and flag the result.
        for source in [
            "impl PetsApi for Other { fn feed(&self) {} }",
            "impl elsewhere::PetsApi for App { fn feed(&self) {} }",
            "impl other::server::PetsApi for App { fn feed(&self) {} }",
            "impl PetsApi for other::App { fn feed(&self) {} }",
            "impl PetsApi for App { #[cfg_attr(all(), cfg(any()))] fn feed(&self) {} }",
        ] {
            let found = implemented_methods(source.as_bytes(), "PetsApi").unwrap();
            let counted_and_certain =
                found.methods.contains(&"feed".to_string()) && !found.uncertain;
            assert!(!counted_and_certain, "{source}");
        }
        assert!(starts_with_header(
            b"\xEF\xBB\xBF// @generated by crabspec. Do not edit."
        ));
        assert!(implemented_methods(b"fn broken(", "PetsApi").is_none());
        assert!(implemented_methods(b"\xff", "PetsApi").is_none());
    }

    #[test]
    fn shell_quote_leaves_plain_paths_alone() {
        assert_eq!(shell_quote("specs/api.yaml"), "specs/api.yaml");
        assert_eq!(shell_quote("my spec.yaml"), "'my spec.yaml'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote(""), "''");
    }
}
