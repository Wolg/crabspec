use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};

mod cli;

use cli::files::{self, Plan, ScaffoldPlan};
use cli::manifest::{self, Recorded};
use cli::output::{
    Exit, Failure, Format, Outcome, Res, Tag, error_json, invalid, print_json, print_next, usage,
};
use cli::paths::{self, Anchor, shell_quote};

#[derive(Parser)]
#[command(
    name = "crabspec",
    version,
    about = "OpenAPI, Swagger 2.0 or TypeSpec in: a validating Axum server and a typed reqwest client out",
    after_help = "Exit codes: 0 ok, 1 stale (--check), 2 usage, 3 rejected by --strict, 4 invalid input, 5 I/O or internal error."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Generate an Axum server crate (or module) from an OpenAPI 3.0/3.1 document, or with
    /// `--client-only` just a typed client.
    Generate(GenerateArgs),
    /// Check that a generated directory is up to date, with the spec and options recorded in
    /// its `crabspec.json` (`crabspec generate --check -o <DIR>`).
    Check {
        /// The generated directory (the one holding `crabspec.json`).
        #[arg(default_value = ".", conflicts_with = "out")]
        dir: PathBuf,
        /// The generated directory, as `generate -o` takes it (instead of `DIR`).
        #[arg(short, long, value_name = "DIR")]
        out: Option<PathBuf>,
        /// Also fail if any diagnostic weakens the contract.
        #[arg(long)]
        strict: bool,
        /// Write the diagnostics as JSON to this file (`-` for stdout).
        #[arg(long, value_name = "PATH")]
        report: Option<PathBuf>,
        /// Accepted diagnostics (a `--report` file): `--strict` fails only on others.
        #[arg(long, value_name = "PATH")]
        baseline: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = Format::Human)]
        format: Format,
    },
    /// Write handler stubs you own: `impl <Tag>Api for App` with every operation, an
    /// `impl Security` that rejects everything until written, and an AGENTS.md. Existing
    /// files are never overwritten; for those, the methods the spec added are listed instead.
    Scaffold {
        /// OpenAPI document (YAML or JSON), the same one passed to `crabspec generate`; or the
        /// generated directory (one with a `crabspec.json`), for its spec and `--tag`s.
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
        #[command(flatten)]
        select: SelectArgs,
        /// Report what would be created and which methods are missing; write nothing.
        #[arg(long)]
        dry_run: bool,
        #[arg(long, value_enum, default_value_t = Format::Human)]
        format: Format,
    },
    /// Start a server crate from a spec: `Cargo.toml` with the dependencies the code needs,
    /// the API generated into `src/api`, handler stubs in `src/handlers` and a `main.rs`, so
    /// `cargo run` serves every route (stubs answer 501, or 401 where the spec requires auth,
    /// until written).
    New {
        /// OpenAPI document (YAML or JSON), or Swagger 2.0; TypeSpec users: `tsp compile` output.
        spec: PathBuf,
        /// The directory to create (it must not exist, or be empty).
        dir: PathBuf,
        /// Crate name (defaults to the directory's name).
        #[arg(long)]
        name: Option<String>,
        /// As for `crabspec generate`.
        #[arg(long, value_name = "LIST", value_parser = parse_format_types)]
        format_types: Option<crabspec::FormatTypes>,
        /// Also generate a typed client (`crate::api::client`), e.g. for integration tests.
        #[arg(long)]
        client: bool,
        #[command(flatten)]
        select: SelectArgs,
        #[arg(long, value_enum, default_value_t = Format::Human)]
        format: Format,
    },
    /// Explain a diagnostic code: what it means, why, how to fix the spec, and an example.
    /// Without a code, list every code.
    Explain {
        /// A diagnostic code, as in `--report` or the JSON output (e.g. `external-ref`).
        code: Option<String>,
        #[arg(long, value_enum, default_value_t = Format::Human)]
        format: Format,
    },
    /// List operations: method, path, trait method, request and response types, file,
    /// security, and (with `--handlers`) whether your handler exists.
    Operations {
        /// The spec, or a generated directory (one with a `crabspec.json`).
        source: PathBuf,
        /// Only operations with this tag (or trait, or module name).
        #[arg(long)]
        tag: Option<String>,
        /// Only this operation (its operationId or Rust method name); shows its details.
        #[arg(long, value_name = "ID")]
        operation: Option<String>,
        /// Your handlers directory: report whether each operation's method exists there
        /// (implemented, a 501 stub, or missing). Existence is not correctness.
        #[arg(long, value_name = "DIR")]
        handlers: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = Format::Human)]
        format: Format,
    },
    /// Compare two versions of a spec: what changed, and whether clients and servers built
    /// from the old one can break. Exits 1 when a change is breaking.
    Diff {
        /// The old spec (OpenAPI, YAML or JSON).
        old: PathBuf,
        /// The new spec.
        new: PathBuf,
        #[arg(long, value_enum, default_value_t = Format::Human)]
        format: Format,
    },
    /// The crabspec Agent Skill: install it where coding agents find it, or print it.
    Skill {
        #[command(subcommand)]
        action: SkillCommand,
    },
    /// Generate handler bodies for the operations a handlers manifest assigns to a generator,
    /// into each generator's `out` directory (generated files, like the API's).
    Handlers {
        /// OpenAPI document; defaults to the manifest's `spec` (relative to the manifest).
        spec: Option<PathBuf>,
        /// The handlers manifest.
        #[arg(long, default_value = "crabspec.handlers.yaml")]
        manifest: PathBuf,
        /// Only the operations of these tags or ids, as given to `generate`: the manifest's
        /// other operations are skipped.
        #[command(flatten)]
        select: SelectArgs,
        /// Fail instead of writing if the generated files differ from what is on disk (for CI).
        #[arg(long)]
        check: bool,
        /// Report what would be created, changed or removed; write nothing.
        #[arg(long, conflicts_with = "check")]
        dry_run: bool,
        #[arg(long, value_enum, default_value_t = Format::Human)]
        format: Format,
    },
}

#[derive(Subcommand)]
enum SkillCommand {
    /// Write the skill (SKILL.md and references/) into `.claude/skills/crabspec/` (Claude
    /// Code) and `.agents/skills/crabspec/` (Codex and other agents) under the current
    /// directory. Files edited since they were installed are kept unless `--force`.
    Install {
        /// Only `.claude/skills/crabspec/`.
        #[arg(long)]
        claude: bool,
        /// Only `.agents/skills/crabspec/`.
        #[arg(long)]
        agents: bool,
        /// Under your home directory instead of the current one (all your projects).
        #[arg(long, conflicts_with = "dir")]
        user: bool,
        /// Into `<DIR>/crabspec/` instead (DIR is a skills directory).
        #[arg(long, conflicts_with_all = ["claude", "agents"])]
        dir: Option<PathBuf>,
        /// Overwrite skill files even if they were edited.
        #[arg(long)]
        force: bool,
        /// Report what would be written; write nothing.
        #[arg(long)]
        dry_run: bool,
        #[arg(long, value_enum, default_value_t = Format::Human)]
        format: Format,
    },
    /// Print SKILL.md (with this version stamped in its metadata).
    Print,
}

/// `--tag` and `--operation`: generate part of the spec.
#[derive(clap::Args, Clone, Default)]
struct SelectArgs {
    /// Only operations with this tag (repeatable; case ignored), and the schemas they use.
    /// Recorded in `crabspec.json`.
    #[arg(long = "tag", value_name = "TAG")]
    tags: Vec<String>,
    /// Only this operation, by operationId or Rust method name (repeatable). Combines with
    /// `--tag`: an operation either picks is generated.
    #[arg(long = "operation", value_name = "ID")]
    operations: Vec<String>,
    /// Also generate the spec's `webhooks`, as operations to receive: each at `/<name>`,
    /// tagged `webhooks` (`--tag webhooks` keeps only them). Recorded in `crabspec.json`.
    #[arg(long)]
    webhooks: bool,
}

impl SelectArgs {
    fn selection(&self) -> crabspec::Selection {
        crabspec::Selection {
            tags: self.tags.clone(),
            operations: self.operations.clone(),
            webhooks: self.webhooks,
        }
    }
}

#[derive(clap::Args)]
struct GenerateArgs {
    /// OpenAPI document (YAML or JSON). TypeSpec users: point this at `tsp compile` output.
    /// Optional when the output directory has a `crabspec.json`: its spec and options are used.
    spec: Option<PathBuf>,
    /// Output directory.
    #[arg(short, long)]
    out: PathBuf,
    /// Crate name (defaults to the output directory's name).
    #[arg(long)]
    name: Option<String>,
    /// Write a module (mod.rs, models/, server/, rt/) to embed in an existing crate.
    #[arg(long)]
    module: bool,
    /// Write nothing; exit 1 if the generated files differ from what is on disk (for CI).
    /// Without a spec, uses the options recorded in `crabspec.json`.
    #[arg(long)]
    check: bool,
    /// Report what would be created, changed or removed; write nothing.
    #[arg(long, conflicts_with = "check")]
    dry_run: bool,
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
    /// An OpenAPI Overlay 1.0 file to apply to the spec before generating (repeatable, in
    /// order): patches for a spec you can't edit, such as a vendor's or one Scramble
    /// generates from a Laravel app. Recorded in `crabspec.json`, so regeneration and
    /// `--check` apply it again.
    #[arg(long, value_name = "FILE")]
    overlay: Vec<PathBuf>,
    #[command(flatten)]
    select: SelectArgs,
    /// Fail (exit 3), writing nothing, if any diagnostic weakens the contract (an ignored
    /// constraint, a lost type, valid input rejected or a skipped operation).
    #[arg(long)]
    strict: bool,
    /// Write the diagnostics as a JSON array of `{code, pointer, impact, message}` to
    /// this file (`-` for stdout). Written even when `--strict` or `--check` fails.
    #[arg(long, value_name = "PATH")]
    report: Option<PathBuf>,
    /// Diagnostics you have accepted: a file `--report` wrote. With `--strict`, only
    /// diagnostics not in it fail (the same code, impact, file, pointer and message, once each).
    #[arg(long, value_name = "PATH")]
    baseline: Option<PathBuf>,
    /// `human` (default) or `json`: one versioned JSON object on stdout.
    #[arg(long, value_enum, default_value_t = Format::Human)]
    format: Format,
}

impl Command {
    fn name(&self) -> &'static str {
        match self {
            Command::Generate(_) => "generate",
            Command::Check { .. } => "check",
            Command::Scaffold { .. } => "scaffold",
            Command::New { .. } => "new",
            Command::Handlers { .. } => "handlers",
            Command::Explain { .. } => "explain",
            Command::Operations { .. } => "operations",
            Command::Diff { .. } => "diff",
            Command::Skill {
                action: SkillCommand::Install { .. },
            } => "skill install",
            Command::Skill {
                action: SkillCommand::Print,
            } => "skill print",
        }
    }

    fn format(&self) -> Format {
        match self {
            Command::Generate(args) => args.format,
            Command::Check { format, .. }
            | Command::Scaffold { format, .. }
            | Command::New { format, .. }
            | Command::Handlers { format, .. }
            | Command::Explain { format, .. }
            | Command::Operations { format, .. }
            | Command::Diff { format, .. }
            | Command::Skill {
                action: SkillCommand::Install { format, .. },
            } => *format,
            Command::Skill {
                action: SkillCommand::Print,
            } => Format::Human,
        }
    }
}

fn read_handlers_manifest(path: &Path) -> Res<crabspec::Manifest> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| invalid(format!("reading {}: {e}", path.display())))?;
    crabspec::Manifest::parse(&text).map_err(|e| invalid(format!("in {}: {e:#}", path.display())))
}

/// Refuses an output directory reached through a symlink: it could lead outside `base`.
/// (`out` itself is checked to be relative and free of `..` when the manifest is read.)
fn no_symlinks(base: &Path, out: &str) -> Res<()> {
    let mut path = base.to_path_buf();
    for part in Path::new(out).components() {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(invalid(format!(
                    "{} is a symlink; a generator's `out` must be a real directory below the manifest",
                    path.display()
                )));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(invalid(format!("reading {}: {e}", path.display()))),
        }
    }
    Ok(())
}

/// Loads a spec, following its `$ref`s to other local files, and says which files were read:
/// `$ref`s can point anywhere on the machine, not only into the spec's directory.
fn load_spec(
    path: &Path,
    overlays: &[PathBuf],
    format: Format,
    outcome: &mut Outcome,
) -> Res<crabspec::Spec> {
    let mut spec = crabspec::Spec::load(path).or_invalid()?;
    for overlay in overlays {
        let text = std::fs::read_to_string(overlay)
            .map_err(|e| invalid(format!("reading {}: {e}", overlay.display())))?;
        spec.apply_overlay(&text, &paths::shown(overlay))
            .or_invalid()?;
    }
    let files = spec.files();
    if !files.is_empty() {
        if format == Format::Human {
            eprintln!(
                "read {} other file(s) referenced by {}: {}",
                files.len(),
                path.display(),
                files.join(", ")
            );
        }
        outcome
            .data
            .insert("referenced_files".into(), serde_json::json!(files));
    }
    Ok(spec)
}

fn mode(check: bool, dry_run: bool) -> &'static str {
    if check {
        "check"
    } else if dry_run {
        "dry-run"
    } else {
        "write"
    }
}

/// Cuts `spec` down to `selection`, returning the operation ids it left out, which a handlers
/// manifest for the whole spec may name.
fn select_spec(
    spec: &mut crabspec::Spec,
    selection: &crabspec::Selection,
) -> Res<BTreeSet<String>> {
    if selection.is_empty() {
        return Ok(BTreeSet::new());
    }
    let all = crabspec::operations_spec(spec);
    spec.select(selection)
        .map_err(|e| usage(format!("{e:#}")))?;
    let kept: BTreeSet<String> = crabspec::operations_spec(spec)
        .into_iter()
        .map(|op| op.operation_id)
        .collect();
    Ok(all
        .into_iter()
        .map(|op| op.operation_id)
        .filter(|id| !kept.contains(id))
        .collect())
}

/// `crabspec handlers`: runs every generator first, so nothing is written unless all succeed.
fn handlers(
    spec: Option<PathBuf>,
    manifest_path: &Path,
    select: SelectArgs,
    check: bool,
    dry_run: bool,
    format: Format,
) -> Res<Outcome> {
    let human = format == Format::Human;
    let mut outcome = Outcome::new("handlers");
    outcome.mode = Some(mode(check, dry_run));
    let mut manifest = read_handlers_manifest(manifest_path)?;
    let base = manifest_path.parent().unwrap_or(Path::new(""));
    let spec = match (spec, &manifest.spec) {
        (Some(spec), _) => spec,
        (None, Some(spec)) => base.join(spec),
        (None, None) => {
            return Err(invalid(format!(
                "no spec: pass it on the command line or set `spec:` in {}",
                manifest_path.display()
            )));
        }
    };
    let mut spec = load_spec(&spec, &[], format, &mut outcome)?;
    let left_out = select_spec(&mut spec, &select.selection())?;
    manifest.forget_operations(|id| left_out.contains(id));
    let outputs = crabspec::handlers_spec(&spec, &manifest).or_invalid()?;
    let mut plans = Vec::new();
    for output in &outputs {
        no_symlinks(base, &output.out)?;
        let out = base.join(&output.out);
        let leftovers = files::stale_files_in(&out, &output.files, files::owned_rust_files(&out))?;
        plans.push((
            out.clone(),
            Plan::new(&out, &output.files, leftovers, check)?,
        ));
    }
    let mut sets = cli::output::FileSets::default();
    for (output, (out, plan)) in outputs.iter().zip(&plans) {
        let these = plan.sets(base);
        // People get the paths as given; JSON gets them relative to the manifest.
        let given = plan.sets(Path::new(""));
        if check {
            if these.is_stale() && human {
                eprintln!(
                    "{} ({}): {}",
                    output.name,
                    out.display(),
                    stale_list(&given)
                );
            }
        } else if dry_run {
            if human {
                eprintln!("{} ({}): {}", output.name, out.display(), would(&these));
            }
        } else {
            plan.apply()?;
            if human {
                for path in &given.removed {
                    eprintln!("removed {path}: no longer generated");
                }
                eprintln!(
                    "generated {} files in {} ({}): {}",
                    output.files.len(),
                    out.display(),
                    output.name,
                    counts(&these)
                );
                for line in &output.setup {
                    eprintln!("  setup: {line}");
                }
            }
        }
        sets.extend(these);
    }
    if check {
        if sets.is_stale() {
            outcome.exit = Exit::Stale;
            outcome
                .next
                .push("handler code is stale: run `crabspec handlers` to regenerate it".into());
        } else if human {
            eprintln!("up to date");
        }
    }
    if dry_run && sets.is_stale() {
        outcome
            .next
            .push("run `crabspec handlers` without `--dry-run` to write these changes".into());
    }
    let setup: Vec<&String> = outputs.iter().flat_map(|o| &o.setup).collect();
    outcome
        .data
        .insert("setup".into(), serde_json::json!(setup));
    outcome.files = Some(sets);
    Ok(outcome)
}

/// `a, b (missing), c (no longer generated)`.
fn stale_list(sets: &cli::output::FileSets) -> String {
    let mut list: Vec<String> = sets.changed.clone();
    list.extend(sets.created.iter().map(|p| format!("{p} (missing)")));
    list.extend(
        sets.removed
            .iter()
            .map(|p| format!("{p} (no longer generated)")),
    );
    format!("out of date: {}", list.join(", "))
}

/// What a dry run would do.
fn would(sets: &cli::output::FileSets) -> String {
    let mut parts = Vec::new();
    for (verb, list) in [
        ("create", &sets.created),
        ("change", &sets.changed),
        ("remove", &sets.removed),
    ] {
        if !list.is_empty() {
            parts.push(format!("would {verb} {}", list.join(", ")));
        }
    }
    if parts.is_empty() {
        parts.push("nothing would change".into());
    }
    format!("{} ({} unchanged)", parts.join("; "), sets.unchanged.len())
}

fn counts(sets: &cli::output::FileSets) -> String {
    format!(
        "{} created, {} changed, {} unchanged, {} removed",
        sets.created.len(),
        sets.changed.len(),
        sets.unchanged.len(),
        sets.removed.len()
    )
}

/// The options that change generated code.
struct Settings {
    name: Option<String>,
    module: bool,
    format_types: crabspec::FormatTypes,
    client: bool,
    client_only: bool,
    selection: crabspec::Selection,
    /// Overlay files, as paths to read.
    overlays: Vec<PathBuf>,
}

/// Flags given with a `crabspec.json`-driven run must agree with it.
fn manifest_conflicts(args: &GenerateArgs, recorded: &Recorded) -> Res<()> {
    let mut conflicts = Vec::new();
    if args.module && !recorded.module {
        conflicts.push("--module".to_string());
    }
    if args.client && !recorded.client {
        conflicts.push("--client".into());
    }
    if args.client_only && !recorded.client_only {
        conflicts.push("--client-only".into());
    }
    if !args.overlay.is_empty() {
        conflicts.push(
            args.overlay
                .iter()
                .map(|o| format!("--overlay {}", shell_quote(&paths::shown(o))))
                .collect::<Vec<_>>()
                .join(" "),
        );
    }
    let selection = args.select.selection();
    if !selection.is_empty() && selection != recorded.selection() {
        conflicts.push(manifest::selection_flags(&selection).trim().to_string());
    }
    if let Some(name) = &args.name
        && recorded.name.as_ref() != Some(name)
    {
        conflicts.push(format!("--name {}", shell_quote(name)));
    }
    if let Some(types) = &args.format_types
        && types.to_arg() != recorded.format_types
    {
        conflicts.push(format!("--format-types {}", types.to_arg()));
    }
    if conflicts.is_empty() {
        return Ok(());
    }
    // The recorded overlays too, as paths from here, so following the advice keeps them.
    let recorded_flags = recorded.flags()
        + &recorded
            .overlays
            .iter()
            .map(|o| {
                format!(
                    " --overlay {}",
                    shell_quote(&paths::shown(&args.out.join(o)))
                )
            })
            .collect::<String>();
    let records = if recorded_flags.is_empty() {
        " no options".to_string()
    } else {
        format!(" `{}`", recorded_flags.trim())
    };
    let suggested: String = conflicts.iter().map(|c| format!(" {c}")).collect();
    Err(usage(format!(
        "{} contradicts {}, which records{records}. To generate with other options, pass the spec and every option: `crabspec generate <spec> -o {}{recorded_flags}{suggested}`",
        conflicts.join(" "),
        args.out.join(manifest::FILE).display(),
        args.out.display(),
    )))
}

fn default_crate_name(out: &Path) -> String {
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
}

/// The commands written into the generated AGENTS.md: relative to the project root, never
/// absolute.
fn agents_commands(
    out: &Path,
    spec: &Path,
    flags: &str,
    overlays: &[PathBuf],
    selected: bool,
) -> Option<String> {
    let anchor = Anchor::for_dir(out);
    let out_arg = anchor.arg(out)?;
    let mut flags = flags.to_string();
    for overlay in overlays {
        flags.push_str(&format!(" --overlay {}", anchor.arg(overlay)?));
    }
    let mut lines = vec![
        format!("# Run {}.", anchor.description),
        format!("crabspec check {out_arg}  # exits 1 if the code is stale"),
        format!("crabspec generate -o {out_arg}  # regenerate with the options in crabspec.json"),
    ];
    if let Some(spec_arg) = anchor.arg(spec) {
        lines.push(format!(
            "crabspec generate {spec_arg} -o {out_arg}{flags}  # to change options, pass them all"
        ));
    }
    lines.push(format!(
        "crabspec operations {out_arg} [--tag <tag>] [--handlers <dir>]  # where each operation is"
    ));
    if selected {
        lines.push(format!(
            "crabspec scaffold {out_arg} -o <handlers dir>  # stubs for just the operations generated here (part of the spec)"
        ));
    }
    lines.push("crabspec explain <code>  # what a warning means, how to fix the spec".into());
    lines.push("cargo build && cargo test".into());
    Some(lines.join("\n"))
}

fn generate(args: GenerateArgs) -> Res<Outcome> {
    let format = args.format;
    let human = format == Format::Human;
    if format == Format::Json && args.report.as_deref() == Some(Path::new("-")) {
        return Err(usage(
            "`--report -` and `--format json` both write to stdout: give `--report` a file, or read `diagnostics` from the JSON",
        ));
    }
    let mut outcome = Outcome::new("generate");
    outcome.mode = Some(mode(args.check, args.dry_run));
    let out = args.out.clone();
    let on_disk = manifest::read(&out).or_invalid()?;
    let (spec_path, settings, from_manifest) = match (&args.spec, &on_disk) {
        (Some(spec), _) => (
            spec.clone(),
            Settings {
                name: args.name.clone(),
                module: args.module,
                format_types: args.format_types.unwrap_or_default(),
                client: args.client,
                client_only: args.client_only,
                selection: args.select.selection(),
                overlays: args.overlay.clone(),
            },
            false,
        ),
        (None, Some(recorded)) => {
            manifest_conflicts(&args, recorded)?;
            let format_types = crabspec::FormatTypes::parse(&recorded.format_types)
                .map_err(|e| invalid(format!("{}: {e}", out.join(manifest::FILE).display())))?;
            (
                out.join(&recorded.spec),
                Settings {
                    name: recorded.name.clone(),
                    module: recorded.module,
                    format_types,
                    client: recorded.client,
                    client_only: recorded.client_only,
                    selection: recorded.selection(),
                    overlays: recorded.overlays.iter().map(|o| out.join(o)).collect(),
                },
                true,
            )
        }
        (None, None) => {
            return Err(invalid(format!(
                "no spec given and no {} in {}: pass the spec, e.g. `crabspec generate openapi.yaml -o {}`",
                manifest::FILE,
                out.display(),
                out.display()
            )));
        }
    };
    let baseline = args
        .baseline
        .as_deref()
        .map(cli::baseline::Baseline::read)
        .transpose()?;
    let mut loaded = load_spec(&spec_path, &settings.overlays, format, &mut outcome)?;
    loaded
        .select(&settings.selection)
        .map_err(|e| usage(format!("{e:#}")))?;
    let crate_name = settings
        .name
        .clone()
        .unwrap_or_else(|| default_crate_name(&out));
    let format_arg = settings.format_types.to_arg();
    let spec_rel = paths::relative(&paths::resolve(&out), &paths::resolve(&spec_path))
        .ok_or_else(|| {
            invalid(format!(
                "{} and {} have no common root, so the spec can't be recorded relative to the output",
                spec_path.display(),
                out.display()
            ))
        })?;
    let recorded = Recorded {
        version: env!("CARGO_PKG_VERSION").to_string(),
        spec: paths::slash(&spec_rel),
        module: settings.module,
        name: (!settings.module).then(|| crate_name.clone()),
        format_types: format_arg.clone(),
        client: settings.client,
        client_only: settings.client_only,
        tags: settings.selection.tags.clone(),
        operations: settings.selection.operations.clone(),
        webhooks: settings.selection.webhooks,
        overlays: settings
            .overlays
            .iter()
            .map(|o| {
                paths::relative(&paths::resolve(&out), &paths::resolve(o))
                    .map(|r| paths::slash(&r))
                    .ok_or_else(|| invalid(format!("{} and {} have no common root, so the overlay can't be recorded relative to the output", o.display(), out.display())))
            })
            .collect::<Res<Vec<_>>>()?,
    };
    // For `next` hints: relative to the working directory, never absolute.
    let regenerate = if from_manifest {
        format!("crabspec generate -o {}", shell_quote(&paths::shown(&out)))
    } else {
        format!(
            "crabspec generate {} -o {}{}{}",
            shell_quote(&paths::shown(&spec_path)),
            shell_quote(&paths::shown(&out)),
            recorded.flags(),
            settings
                .overlays
                .iter()
                .map(|o| format!(" --overlay {}", shell_quote(&paths::shown(o))))
                .collect::<String>()
        )
    };
    let output = crabspec::generate_spec(
        &loaded,
        &crabspec::Options {
            crate_name,
            module_only: settings.module,
            command: agents_commands(
                &out,
                &spec_path,
                &recorded.flags(),
                &settings.overlays,
                !settings.selection.is_empty(),
            ),
            format_types: settings.format_types,
            client: settings.client,
            client_only: settings.client_only,
        },
    )?;
    let mut output = output;
    if settings.module {
        let hints = module_dependencies(&mut output, &out, settings.client_only, args.check);
        outcome.next.extend(hints);
    }
    let mut generated = output.files;
    generated.push((manifest::FILE.to_string(), recorded.render()));
    let base = if settings.module {
        out.clone()
    } else {
        out.join("src")
    };
    files::legacy_conflicts(&base).or_invalid()?;
    let leftovers = files::stale_files(&out, &base, &generated)?;
    outcome.diagnostics = output
        .diagnostics
        .iter()
        .map(crabspec::Diagnostic::to_json)
        .collect();
    let accepted = match &baseline {
        Some(baseline) => {
            let comparison = baseline.compare(&outcome.diagnostics);
            for (json, accepted) in outcome.diagnostics.iter_mut().zip(&comparison.accepted) {
                json["baselined"] = serde_json::json!(accepted);
            }
            let count = comparison.accepted.iter().filter(|a| **a).count();
            outcome.data.insert(
                "baseline".into(),
                serde_json::json!({
                    "accepted": count,
                    "new": comparison.accepted.len() - count,
                    "resolved": comparison.resolved,
                }),
            );
            if comparison.resolved > 0 {
                outcome.next.push(format!(
                    "{} baseline entr{} no longer occur (fixed, or changed): re-record the baseline with `--report <file>`",
                    comparison.resolved,
                    if comparison.resolved == 1 { "y" } else { "ies" }
                ));
            }
            comparison.accepted
        }
        None => vec![false; output.diagnostics.len()],
    };
    if human {
        for (diagnostic, accepted) in output.diagnostics.iter().zip(&accepted) {
            let label = if *accepted {
                "warning (baselined)"
            } else {
                "warning"
            };
            eprintln!("{label}: {}", diagnostic.message);
        }
    }
    if let Some(report) = &args.report {
        let json = crabspec::report_json(&output.diagnostics);
        if report.as_os_str() == "-" {
            print!("{json}");
        } else {
            std::fs::write(report, json)
                .map_err(|e| anyhow::anyhow!("writing {}: {e}", report.display()))?;
        }
    }
    // Contract losses the baseline doesn't accept.
    let losses: Vec<&crabspec::Diagnostic> = output
        .diagnostics
        .iter()
        .zip(&accepted)
        .filter(|(d, accepted)| d.impact.is_contract_loss() && !**accepted)
        .map(|(d, _)| d)
        .collect();
    if !losses.is_empty() {
        let codes: BTreeSet<&str> = losses.iter().map(|d| d.code).collect();
        let new = if baseline.is_some() { " new" } else { "" };
        outcome.next.push(format!(
            "{}{new} diagnostic(s) weaken the contract ({}): see `crabspec explain <code>`, then fix the spec, not the generated code (or, if one is intended, accept it with `--report accepted.json` and then `--baseline accepted.json`)",
            losses.len(),
            codes.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    if args.strict && !losses.is_empty() {
        outcome.exit = Exit::Rejected;
        if human {
            eprintln!(
                "error: --strict: {} {}diagnostic(s) weaken the contract; nothing was written",
                losses.len(),
                if baseline.is_some() { "new " } else { "" }
            );
        }
        return Ok(outcome);
    }
    let plan = Plan::new(&out, &generated, leftovers, args.check)?;
    let sets = plan.sets(&out);
    let given = plan.sets(Path::new(""));
    if args.check {
        if sets.is_stale() {
            outcome.exit = Exit::Stale;
            let mut message = format!(
                "generated code is stale; run `{regenerate}` again. {}",
                stale_list(&given)
            );
            let disk_types = on_disk
                .as_ref()
                .map(|r| r.format_types.clone())
                .or_else(|| recorded_format_types(&base));
            match disk_types {
                Some(types) if types != format_arg && !types.is_empty() => message.push_str(&format!(
                    "\nthe code on disk was generated with `--format-types {types}`; pass the same option to `--check`"
                )),
                None if !format_arg.is_empty()
                    && base
                        .join(if settings.module { "mod.rs" } else { "lib.rs" })
                        .exists() =>
                {
                    message.push_str("\nthe code on disk was generated without `--format-types`")
                }
                _ => {}
            }
            if !from_manifest
                && on_disk
                    .as_ref()
                    .is_some_and(|r| r.flags() != recorded.flags())
            {
                message.push_str(&format!(
                    "\nthe options differ from those in {}: `crabspec check {}` uses those",
                    out.join(manifest::FILE).display(),
                    shell_quote(&out.display().to_string())
                ));
            }
            // Another crabspec wrote the code: the difference may be the version's alone.
            let generated_by = on_disk
                .as_ref()
                .map(|r| r.version.clone())
                .filter(|v| !v.is_empty() && v != env!("CARGO_PKG_VERSION"));
            if let Some(version) = &generated_by {
                message.push_str(&format!(
                    "
generated by crabspec {version}, this is {}: the code may differ because of the version alone, not the spec",
                    env!("CARGO_PKG_VERSION")
                ));
                outcome
                    .data
                    .insert("generated_by".into(), serde_json::json!(version));
                outcome.data.insert(
                    "running".into(),
                    serde_json::json!(env!("CARGO_PKG_VERSION")),
                );
            }
            outcome.data.insert(
                "version_changed".into(),
                serde_json::json!(generated_by.is_some()),
            );
            if human {
                eprintln!("error: {message}");
            }
            let hint = match &generated_by {
                Some(version) => format!(
                    "output is stale, and was generated by crabspec {version} (this is {}): run `{regenerate}` to update it to this version, or install crabspec {version} to check the contract alone",
                    env!("CARGO_PKG_VERSION")
                ),
                None => format!("output is stale: run `{regenerate}`"),
            };
            outcome.next.insert(0, hint);
        } else if human {
            eprintln!("up to date: {} files", sets.unchanged.len());
        }
    } else if args.dry_run {
        if human {
            // Relative to the output directory, like the JSON: short.
            eprintln!("dry run in {}: {}", out.display(), would(&sets));
        }
        if sets.is_stale() {
            outcome
                .next
                .push("run again without `--dry-run` to write these changes".into());
        }
    } else {
        plan.apply()?;
        if human {
            for path in &given.removed {
                eprintln!("removed {path}: no longer generated");
            }
            eprintln!(
                "generated {} files in {}: {}",
                generated.len(),
                out.display(),
                counts(&sets)
            );
        }
    }
    if human && !sets.skipped.is_empty() {
        eprintln!(
            "skipped (no `{}` marker, so yours): {}",
            files::GENERATED_MARKER,
            given.skipped.join(", ")
        );
    }
    outcome.files = Some(sets);
    Ok(outcome)
}

/// Module mode: keeps the `module-dependency` diagnostics only for the crates (or features)
/// missing from the enclosing crate's `Cargo.toml` (all of them without one), and returns the
/// `next` hints: the lines to add, and tokio to serve the router.
fn module_dependencies(
    output: &mut crabspec::Output,
    out: &Path,
    client_only: bool,
    check: bool,
) -> Vec<String> {
    let krate = cli::cargo::enclosing_crate(out);
    output.diagnostics.retain(|d| d.code != "module-dependency");
    let mut lines = Vec::new();
    for dep in &output.dependencies {
        let lacks = match krate.as_ref().map(|k| k.features(dep.name)) {
            Some(Some(features)) => {
                if dep.features.iter().all(|f| features.iter().any(|g| g == f)) {
                    continue;
                }
                true
            }
            _ => false,
        };
        output.diagnostics.push(dep.diagnostic(lacks));
        lines.push(format!("`{}`", dep.line));
    }
    output.warnings = output
        .diagnostics
        .iter()
        .map(|d| d.message.clone())
        .collect();
    let target = krate
        .as_ref()
        .map(|k| paths::shown(&k.manifest))
        .unwrap_or_else(|| "your Cargo.toml".into());
    let mut hints = Vec::new();
    if !lines.is_empty() {
        hints.push(format!(
            "add to [dependencies] in {target}: {}",
            lines.join(", ")
        ));
    }
    if !check && !client_only && krate.as_ref().is_none_or(|k| !k.has("tokio")) {
        hints.push(format!(
            "to serve the router from a binary, add `tokio = {{ version = \"1\", features = [\"macros\", \"rt-multi-thread\"] }}` to {target}"
        ));
    }
    hints
}

/// The `--format-types` the code in `base` was generated with, from the comment crabspec
/// writes into `mod.rs` (or `lib.rs`): for output from before `crabspec.json`.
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

fn scaffold(
    spec: PathBuf,
    out: PathBuf,
    api: String,
    handlers: Option<PathBuf>,
    select: SelectArgs,
    dry_run: bool,
    format: Format,
) -> Res<Outcome> {
    let human = format == Format::Human;
    let mut outcome = Outcome::new("scaffold");
    outcome.mode = Some(mode(false, dry_run));
    let given = select.selection();
    // A generated directory: its spec, and the operations it was generated with.
    let (spec_path, selection, overlays): (PathBuf, crabspec::Selection, Vec<PathBuf>) = if spec
        .is_dir()
    {
        let Some(recorded) = manifest::read(&spec).or_invalid()? else {
            return Err(invalid(format!(
                "{} has no {}: pass the spec, or a directory `crabspec generate` wrote",
                spec.display(),
                manifest::FILE
            )));
        };
        if !given.is_empty() && given != recorded.selection() {
            return Err(usage(format!(
                "`{}` contradicts {}, which records{}; pass the spec instead to scaffold other operations",
                manifest::selection_flags(&given).trim(),
                spec.join(manifest::FILE).display(),
                match manifest::selection_flags(&recorded.selection()) {
                    flags if flags.is_empty() => " every operation".to_string(),
                    flags => format!(" `{}`", flags.trim()),
                }
            )));
        }
        (
            spec.join(&recorded.spec),
            recorded.selection(),
            recorded.overlays.iter().map(|o| spec.join(o)).collect(),
        )
    } else {
        (spec.clone(), given, Vec::new())
    };
    let mut loaded = load_spec(&spec_path, &overlays, format, &mut outcome)?;
    // Operations a selection leaves out, for the handlers manifest.
    let left_out = select_spec(&mut loaded, &selection)?;
    let anchor = Anchor::for_dir(&out);
    let mut command = match (anchor.arg(&spec), anchor.arg(&out)) {
        (Some(spec), Some(out)) => Some(format!("crabspec scaffold {spec} -o {out}")),
        _ => None,
    };
    if !spec.is_dir()
        && let Some(command) = &mut command
    {
        command.push_str(&manifest::selection_flags(&selection));
    }
    if api != "crate::api"
        && let Some(command) = &mut command
    {
        command.push_str(&format!(" --api {}", shell_quote(&api)));
    }
    let manifest = match &handlers {
        Some(path) => {
            command = command.and_then(|c| Some(format!("{c} --handlers {}", anchor.arg(path)?)));
            let mut manifest = read_handlers_manifest(path)?;
            manifest.forget_operations(|id| left_out.contains(id));
            let base = path.parent().unwrap_or(Path::new(""));
            for (name, generator_out) in manifest.outputs() {
                let (a, b) = (
                    paths::absolute(&base.join(&generator_out)),
                    paths::absolute(&out),
                );
                if a.starts_with(&b) || b.starts_with(&a) {
                    return Err(usage(format!(
                        "generator `{name}` writes {}, which overlaps the scaffold's {}",
                        a.display(),
                        b.display()
                    )));
                }
            }
            Some(manifest)
        }
        None => None,
    };
    let generated = crabspec::scaffold_spec(
        &loaded,
        &crabspec::ScaffoldOptions {
            api_path: api,
            handlers: manifest.clone(),
        },
        command
            .as_deref()
            .unwrap_or("crabspec scaffold <spec> -o <this directory>"),
    )
    .or_invalid()?;
    let plan = ScaffoldPlan::new(&out, &generated)?;
    let mod_existed = files::read_existing(plan.mod_rs())?.is_some();
    let sets = plan.sets(&out);
    let given = plan.sets(Path::new(""));
    if !dry_run {
        plan.apply()?;
    }
    if human {
        if dry_run {
            for path in &sets.created {
                eprintln!("would create {path} in {}", out.display());
            }
        } else {
            for path in &given.created {
                eprintln!("created {path}");
            }
        }
        for module in &plan.new_modules {
            eprintln!("  add `mod {module};` to {}", plan.mod_rs().display());
        }
        if sets.created.is_empty() {
            eprintln!("nothing to create: every file exists");
        }
        for note in &plan.notes {
            eprintln!("{note}");
        }
        for missing in &plan.missing {
            eprintln!(
                "{}: `impl {} for App` lacks {} (the build fails until they are added)",
                missing.path.display(),
                missing.trait_name,
                missing.methods.join(", ")
            );
        }
    }
    if let Some(manifest) = &manifest {
        let notes = crabspec::scaffold_setup_spec(&loaded, manifest).or_invalid()?;
        if !notes.is_empty() && human {
            eprintln!("methods assigned in the manifest delegate to generated code; it needs:");
            for (module, dependency) in notes {
                eprintln!(
                    "  - `mod {module};` in the crate root (run `crabspec handlers` to generate it)"
                );
                if mod_existed {
                    eprintln!("  - in {}: {dependency}", plan.mod_rs().display());
                }
            }
        }
    }
    let missing_count: usize = plan.missing.iter().map(|m| m.methods.len()).sum();
    if missing_count > 0 {
        outcome.next.push(format!(
            "{missing_count} operation(s) have no handler method: add them to the files listed (`cargo build` fails until they exist)"
        ));
    }
    for module in &plan.new_modules {
        outcome.next.push(format!(
            "add `mod {module};` to {}",
            paths::shown(plan.mod_rs())
        ));
    }
    if dry_run && !sets.created.is_empty() {
        outcome
            .next
            .push("run again without `--dry-run` to create these files".into());
    } else if !sets.created.is_empty() {
        outcome.next.push(
            "fill in the new stubs (they answer 501 until written), then `cargo build`".into(),
        );
    }
    outcome.missing_handlers = plan
        .missing
        .iter()
        .map(|m| serde_json::json!({"file": m.file, "trait": m.trait_name, "methods": m.methods}))
        .collect();
    outcome.files = Some(sets);
    Ok(outcome)
}

/// `crabspec new`: a server crate that builds and serves before any handler is written.
fn new_crate(
    spec: PathBuf,
    dir: PathBuf,
    name: Option<String>,
    format_types: Option<crabspec::FormatTypes>,
    client: bool,
    select: SelectArgs,
    format: Format,
) -> Res<Outcome> {
    let human = format == Format::Human;
    if dir.exists() {
        let empty = std::fs::read_dir(&dir)
            .map_err(|e| invalid(format!("reading {}: {e}", dir.display())))?
            .next()
            .is_none();
        if !empty {
            return Err(invalid(format!(
                "{} exists and isn't empty: `crabspec new` starts a crate; to add the API to an existing one, use `crabspec generate --module` and `crabspec scaffold`",
                dir.display()
            )));
        }
    }
    let crate_name = name.unwrap_or_else(|| default_crate_name(&dir).replace('_', "-"));
    if crate_name.is_empty()
        || crate_name.starts_with(|c: char| c.is_ascii_digit())
        || !crate_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(usage(format!(
            "`{crate_name}` isn't a Cargo package name: letters, digits, `-` and `_`, not starting with a digit"
        )));
    }
    if RESERVED_NAMES.contains(&crate_name.replace('-', "_").as_str()) {
        return Err(usage(format!(
            "`{crate_name}` is reserved (a Rust keyword, a standard crate or a Cargo directory): pass another with `--name`"
        )));
    }
    // The dependencies, from a first generation that writes nothing; with them in
    // `Cargo.toml`, the real one (module mode) has nothing to report missing.
    let mut outcome = Outcome::new("new");
    outcome.mode = Some("write");
    let mut loaded = load_spec(&spec, &[], format, &mut outcome)?;
    loaded
        .select(&select.selection())
        .map_err(|e| usage(format!("{e:#}")))?;
    let probe = crabspec::generate_spec(
        &loaded,
        &crabspec::Options {
            crate_name: crate_name.clone(),
            module_only: true,
            command: None,
            format_types: format_types.unwrap_or_default(),
            client,
            client_only: false,
        },
    )?;
    // The project's `main` needs tokio too: one line with every feature either needs.
    let mut tokio_features = vec!["macros", "rt-multi-thread"];
    let mut dependencies = String::new();
    for d in &probe.dependencies {
        if d.name == "tokio" {
            for f in &d.features {
                if !tokio_features.contains(f) {
                    tokio_features.push(f);
                }
            }
        } else {
            dependencies.push_str(&format!("{}\n", d.line));
        }
    }
    let features: Vec<String> = tokio_features.iter().map(|f| format!("\"{f}\"")).collect();
    dependencies.push_str(&format!(
        "tokio = {{ version = \"1\", features = [{}] }}\n",
        features.join(", ")
    ));
    let write = |path: &str, text: String| -> Res<()> {
        let path = dir.join(path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| anyhow::anyhow!("creating {}: {e}", parent.display()))?;
        }
        // Never over a file, whatever the path resolves to.
        use std::io::Write as _;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .map_err(|e| invalid(format!("writing {}: {e}", path.display())))?;
        Ok(())
    };
    write(
        "Cargo.toml",
        format!(
            "[package]\nname = \"{crate_name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\npublish = false\n\n[dependencies]\n{dependencies}"
        ),
    )?;
    write(".gitignore", "/target\n".into())?;
    write("src/main.rs", NEW_MAIN.into())?;
    let generated = generate(GenerateArgs {
        overlay: Vec::new(),
        spec: Some(spec.clone()),
        out: dir.join("src/api"),
        name: None,
        module: true,
        check: false,
        dry_run: false,
        format_types,
        client,
        client_only: false,
        select: select.clone(),
        strict: false,
        report: None,
        baseline: None,
        format,
    })?;
    outcome.diagnostics = generated.diagnostics;
    if generated.exit != Exit::Ok {
        outcome.exit = generated.exit;
        return Ok(outcome);
    }
    let scaffolded = scaffold(
        spec,
        dir.join("src/handlers"),
        "crate::api".into(),
        None,
        select,
        false,
        format,
    )?;
    if scaffolded.exit != Exit::Ok {
        outcome.exit = scaffolded.exit;
        return Ok(outcome);
    }
    let shown = shell_quote(&paths::shown(&dir));
    if human {
        eprintln!(
            "created {}: `cargo run` there serves the API on 127.0.0.1:3000",
            dir.display()
        );
    }
    outcome
        .data
        .insert("dir".into(), serde_json::json!(paths::shown(&dir)));
    outcome.next.push(format!(
        "`cd {shown} && cargo run` serves every route (501 until written, 401 where the spec requires auth until `impl Security` in src/handlers/mod.rs is); write the handlers in src/handlers"
    ));
    outcome.next.push(
        "when the spec changes, run in the crate `crabspec generate -o src/api` (the spec and options are in src/api/crabspec.json), then `crabspec scaffold src/api -o src/handlers` for new operations".into(),
    );
    Ok(outcome)
}

/// Names `cargo new` refuses for a binary: Rust keywords, standard crates, and the
/// directories Cargo keeps in `target/<profile>`.
const RESERVED_NAMES: &[&str] = &[
    "abstract",
    "alignof",
    "as",
    "async",
    "await",
    "become",
    "box",
    "break",
    "const",
    "continue",
    "crate",
    "do",
    "dyn",
    "else",
    "enum",
    "extern",
    "false",
    "final",
    "fn",
    "for",
    "gen",
    "if",
    "impl",
    "in",
    "let",
    "loop",
    "macro",
    "match",
    "mod",
    "move",
    "mut",
    "offsetof",
    "override",
    "priv",
    "proc",
    "pub",
    "pure",
    "ref",
    "return",
    "self",
    "sizeof",
    "static",
    "struct",
    "super",
    "trait",
    "true",
    "try",
    "type",
    "typeof",
    "unsafe",
    "unsized",
    "use",
    "virtual",
    "where",
    "while",
    "yield",
    "alloc",
    "core",
    "proc_macro",
    "std",
    "test",
    "build",
    "deps",
    "examples",
    "incremental",
];

/// The `main.rs` of `crabspec new`: yours, written once.
const NEW_MAIN: &str = r#"mod api;
mod handlers;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    // `ADDR=0.0.0.0:8080 cargo run` to listen elsewhere.
    let addr = std::env::var("ADDR").unwrap_or_else(|_| "127.0.0.1:3000".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    eprintln!("listening on http://{addr}");
    axum::serve(listener, handlers::router(handlers::App::default())).await
}
"#;

fn run(command: Command) -> Res<Outcome> {
    match command {
        Command::Generate(args) => generate(args),
        Command::Check {
            dir,
            out,
            strict,
            report,
            baseline,
            format,
        } => {
            let mut outcome = generate(GenerateArgs {
                overlay: Vec::new(),
                spec: None,
                out: out.unwrap_or(dir),
                name: None,
                module: false,
                check: true,
                dry_run: false,
                format_types: None,
                client: false,
                select: SelectArgs::default(),
                client_only: false,
                strict,
                report,
                baseline,
                format,
            })?;
            outcome.command = "check";
            Ok(outcome)
        }
        Command::Handlers {
            spec,
            manifest,
            select,
            check,
            dry_run,
            format,
        } => handlers(spec, &manifest, select, check, dry_run, format),
        Command::Scaffold {
            spec,
            out,
            api,
            handlers,
            select,
            dry_run,
            format,
        } => scaffold(spec, out, api, handlers, select, dry_run, format),
        Command::New {
            spec,
            dir,
            name,
            format_types,
            client,
            select,
            format,
        } => new_crate(spec, dir, name, format_types, client, select, format),
        Command::Explain { code, format } => cli::query::explain(code, format),
        Command::Diff { old, new, format } => cli::query::diff(&old, &new, format),
        Command::Skill { action } => match action {
            SkillCommand::Install {
                claude,
                agents,
                user,
                dir,
                force,
                dry_run,
                format,
            } => cli::skill::install(cli::skill::InstallArgs {
                claude,
                agents,
                user,
                dir,
                force,
                dry_run,
                format,
            }),
            SkillCommand::Print => cli::skill::print(),
        },
        Command::Operations {
            source,
            tag,
            operation,
            handlers,
            format,
        } => cli::query::operations(cli::query::OperationsArgs {
            source,
            tag,
            operation,
            handlers,
            format,
        }),
    }
}

/// Whether the raw arguments ask for JSON, for reporting argument errors clap finds.
fn wants_json(args: &[String]) -> bool {
    args.iter()
        .zip(args.iter().skip(1))
        .any(|(a, b)| a == "--format" && b == "json")
        || args.iter().any(|a| a == "--format=json")
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            use clap::error::ErrorKind;
            let args: Vec<String> = std::env::args().collect();
            let help = matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion);
            if help && wants_json(&args) {
                // Help and version inside the envelope, so stdout stays one JSON object.
                let command = args
                    .get(1)
                    .filter(|a| !a.starts_with('-'))
                    .map(String::as_str)
                    .unwrap_or("");
                print_json(&serde_json::json!({
                    "version": cli::output::ENVELOPE_VERSION,
                    "command": command,
                    "status": "ok",
                    "exit_code": 0,
                    "help": e.render().to_string().trim_end(),
                    "next": [],
                }));
                return ExitCode::SUCCESS;
            }
            if !help && wants_json(&args) {
                let command = args.get(1).map(String::as_str).unwrap_or("");
                let message = e.render().to_string();
                print_json(&error_json(command, &usage(message.trim())));
                return ExitCode::from(Exit::Usage as u8);
            }
            e.exit();
        }
    };
    let format = cli.command.format();
    let name = cli.command.name();
    match run(cli.command) {
        Ok(outcome) => {
            if format == Format::Json {
                print_json(&outcome.to_json());
            } else {
                print_next(&outcome.next);
            }
            ExitCode::from(outcome.exit as u8)
        }
        Err(Failure { exit, error }) => {
            if format == Format::Json {
                print_json(&error_json(name, &Failure { exit, error }));
            } else {
                eprintln!("error: {error:#}");
            }
            ExitCode::from(exit as u8)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    /// A command written in the docs, made concrete: placeholders get values, an optional
    /// group `[a | b]` its first alternative, comments go.
    fn concrete(line: &str) -> Vec<String> {
        let line = line.split("  #").next().unwrap();
        let group = regex::Regex::new(r"\[([^\[\]]*)\]").unwrap();
        let mut line = line.to_string();
        while group.is_match(&line) {
            line = group
                .replace_all(&line, |c: &regex::Captures| {
                    c[1].split(" | ").next().unwrap().to_string()
                })
                .into_owned();
        }
        let placeholder = regex::Regex::new(r"<([^<>]*)>").unwrap();
        let line = placeholder.replace_all(&line, |c: &regex::Captures| {
            match c[1].to_lowercase().as_str() {
                "format" => "json".to_string(),
                "list" => "uuid".to_string(),
                _ => "x".to_string(),
            }
        });
        line.split_whitespace().map(str::to_string).collect()
    }

    fn commands(text: &str) -> (Vec<String>, Vec<String>) {
        let (mut fenced, mut inline) = (Vec::new(), Vec::new());
        let mut in_block = false;
        let span = regex::Regex::new(r"`(crabspec [^`]+)`").unwrap();
        for line in text.lines() {
            if line.trim_start().starts_with("```") {
                in_block = !in_block;
                continue;
            }
            if in_block {
                if line.trim_start().starts_with("crabspec ") {
                    fenced.push(line.trim().to_string());
                }
            } else {
                inline.extend(span.captures_iter(line).map(|c| c[1].to_string()));
            }
        }
        (fenced, inline)
    }

    /// Every `crabspec ...` command the skill shows is one the parser accepts: commands in
    /// code blocks parse completely; mentions in the text (`crabspec scaffold`) may leave out
    /// required arguments, but never use an unknown flag or value.
    #[test]
    fn every_command_in_the_skill_parses() {
        let mut checked = 0;
        for (path, text) in cli::skill::FILES {
            let (fenced, inline) = commands(text);
            for line in &fenced {
                let args = concrete(line);
                if let Err(e) = Cli::try_parse_from(&args) {
                    assert!(
                        matches!(e.kind(), ErrorKind::DisplayVersion | ErrorKind::DisplayHelp),
                        "{path}: `{line}` doesn't parse ({args:?}): {e}"
                    );
                }
                checked += 1;
            }
            for line in &inline {
                let args = concrete(line);
                if let Err(e) = Cli::try_parse_from(&args) {
                    assert!(
                        matches!(
                            e.kind(),
                            ErrorKind::DisplayVersion
                                | ErrorKind::DisplayHelp
                                | ErrorKind::MissingRequiredArgument
                                | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
                                | ErrorKind::MissingSubcommand
                        ),
                        "{path}: `{line}` doesn't parse ({args:?}): {e}"
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 30, "found only {checked} commands");
        // The checker itself catches mistakes.
        assert!(Cli::try_parse_from(concrete("crabspec check src/api --bogus")).is_err());
        assert!(
            Cli::try_parse_from(concrete("crabspec generate x -o y --check --dry-run")).is_err()
        );
    }
}
