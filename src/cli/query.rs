//! Read-only queries: `crabspec explain` and `crabspec operations`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::files;
use super::manifest;
use super::output::{Format, Outcome, Res, Tag, invalid, usage};

fn code_json(info: &crabspec::CodeInfo) -> Value {
    json!({
        "code": info.code,
        "impacts": info.impacts.iter().map(|i| i.as_str()).collect::<Vec<_>>(),
        "fails_strict": info.impacts.iter().any(|i| i.is_contract_loss()),
        "title": info.title,
        "cause": info.cause,
        "fix": info.fix,
        "example": info.example,
    })
}

/// `crabspec explain [CODE]`: one code in full, or the list of codes.
pub fn explain(code: Option<String>, format: Format) -> Res<Outcome> {
    let mut outcome = Outcome::new("explain");
    let human = format == Format::Human;
    let Some(code) = code else {
        let codes = crabspec::diagnostic_codes();
        if human {
            for info in codes {
                let impacts: Vec<&str> = info.impacts.iter().map(|i| i.as_str()).collect();
                println!("{:<34} {:<22} {}", info.code, impacts.join(","), info.title);
            }
        }
        outcome.data.insert(
            "codes".into(),
            json!(
                codes
                    .iter()
                    .map(|i| json!({"code": i.code, "title": i.title}))
                    .collect::<Vec<_>>()
            ),
        );
        outcome
            .next
            .push("run `crabspec explain <code>` for one code's cause, fix and example".into());
        return Ok(outcome);
    };
    let Some(info) = crabspec::diagnostic_code(&code) else {
        let available: Vec<&str> = crabspec::diagnostic_codes()
            .iter()
            .map(|i| i.code)
            .collect();
        return Err(usage(format!(
            "unknown diagnostic code `{code}`; available: {}",
            available.join(", ")
        )));
    };
    if human {
        let impacts: Vec<&str> = info.impacts.iter().map(|i| i.as_str()).collect();
        let strict = if info.impacts.iter().any(|i| i.is_contract_loss()) {
            "fails --strict"
        } else {
            "doesn't fail --strict"
        };
        println!("{}: {}", info.code, info.title);
        println!("impact: {} ({strict})\n", impacts.join(", "));
        println!("Cause: {}\n", info.cause);
        println!("Fix (in the spec, not the generated code): {}\n", info.fix);
        println!("Example:");
        for line in info.example.lines() {
            println!("    {line}");
        }
    }
    outcome.data.insert("code".into(), code_json(info));
    Ok(outcome)
}

/// `crabspec diff OLD NEW`: the changes, breaking ones first; exit 1 if any is breaking.
pub fn diff(old: &Path, new: &Path, format: Format) -> Res<Outcome> {
    let mut outcome = Outcome::new("diff");
    let load = |path: &Path| {
        crabspec::Spec::load(path).map_err(|e| invalid(format!("{}: {e:#}", path.display())))
    };
    let changes = crabspec::diff(&load(old)?, &load(new)?);
    let breaking = changes.iter().filter(|c| c.breaking).count();
    if format == Format::Human {
        for change in &changes {
            let kind = if change.breaking {
                "breaking"
            } else {
                "compatible"
            };
            let operation = change
                .operation
                .as_deref()
                .map_or(String::new(), |op| format!("{op}: "));
            println!("{kind}: {operation}{} [{}]", change.message, change.code);
        }
        println!(
            "{} change(s): {breaking} breaking, {} compatible",
            changes.len(),
            changes.len() - breaking
        );
    }
    outcome.data.insert(
        "changes".into(),
        Value::Array(changes.iter().map(crabspec::Change::to_json).collect()),
    );
    outcome.data.insert("breaking".into(), json!(breaking));
    outcome
        .data
        .insert("compatible".into(), json!(changes.len() - breaking));
    if breaking > 0 {
        outcome.exit = super::output::Exit::Stale;
        outcome.next.push(format!(
            "{breaking} breaking change(s): clients or servers built from the old spec can break; version the API, or make the change compatible (an optional parameter, a wider request, a narrower response)"
        ));
    }
    Ok(outcome)
}

/// What `--handlers` found for a trait method.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Handler {
    Implemented,
    Stub,
    Missing,
    /// An impl behind `cfg`, through an odd path, or a file that doesn't parse.
    Unknown,
}

impl Handler {
    fn as_str(self) -> &'static str {
        match self {
            Handler::Implemented => "implemented",
            Handler::Stub => "stub",
            Handler::Missing => "missing",
            Handler::Unknown => "unknown",
        }
    }
}

/// Per trait: the methods found in `impl <Trait> for <any type>` blocks anywhere under `dir`.
struct HandlerScan {
    found: BTreeMap<String, files::Implemented>,
}

impl HandlerScan {
    fn new(dir: &Path, traits: &[&str]) -> Res<HandlerScan> {
        if !dir.is_dir() {
            return Err(invalid(format!("{} is not a directory", dir.display())));
        }
        let mut found: BTreeMap<String, files::Implemented> = BTreeMap::new();
        for path in files::owned_rust_files(dir) {
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let Some(source) = files::read_existing(&path).or_invalid()? else {
                continue;
            };
            // Generated code (the API itself) is never where handlers are.
            if files::starts_with_header(&source) {
                continue;
            }
            for trait_name in traits {
                let entry = found
                    .entry(trait_name.to_string())
                    .or_insert(files::Implemented {
                        methods: Vec::new(),
                        stubs: Vec::new(),
                        uncertain: false,
                    });
                match files::trait_impls(&source, trait_name, None) {
                    Some(done) => {
                        entry.methods.extend(done.methods);
                        entry.stubs.extend(done.stubs);
                        entry.uncertain |= done.uncertain;
                    }
                    None => entry.uncertain = true,
                }
            }
        }
        Ok(HandlerScan { found })
    }

    fn status(&self, trait_name: &str, method: &str) -> Handler {
        match self.found.get(trait_name) {
            Some(found) if found.stubs.iter().any(|m| m == method) => Handler::Stub,
            Some(found) if found.methods.iter().any(|m| m == method) => Handler::Implemented,
            Some(found) if found.uncertain => Handler::Unknown,
            _ => Handler::Missing,
        }
    }
}

pub struct OperationsArgs {
    pub source: PathBuf,
    pub tag: Option<String>,
    pub operation: Option<String>,
    pub handlers: Option<PathBuf>,
    pub format: Format,
}

/// `crabspec operations <SPEC|DIR>`.
pub fn operations(args: OperationsArgs) -> Res<Outcome> {
    let human = args.format == Format::Human;
    let mut outcome = Outcome::new("operations");
    // A generated directory: its spec, and its real file paths.
    let (spec_path, file_prefix, kind, selection, overlays) = if args.source.is_dir() {
        let Some(recorded) = manifest::read(&args.source).or_invalid()? else {
            return Err(invalid(format!(
                "{} has no {}: pass the spec, or a directory `crabspec generate` wrote",
                args.source.display(),
                manifest::FILE
            )));
        };
        // Files relative to the generated directory, never as given (it may be absolute).
        let base = if recorded.module { "" } else { "src/" };
        let kind = if recorded.client_only {
            "client"
        } else {
            "server"
        };
        (
            args.source.join(&recorded.spec),
            base.to_string(),
            kind,
            recorded.selection(),
            recorded
                .overlays
                .iter()
                .map(|o| args.source.join(o))
                .collect::<Vec<_>>(),
        )
    } else {
        (
            args.source.clone(),
            String::new(),
            "server",
            crabspec::Selection::default(),
            Vec::new(),
        )
    };
    let mut spec = crabspec::Spec::load(&spec_path).or_invalid()?;
    for overlay in &overlays {
        let text = std::fs::read_to_string(overlay)
            .map_err(|e| invalid(format!("reading {}: {e}", overlay.display())))?;
        spec.apply_overlay(&text, &super::paths::shown(overlay))
            .or_invalid()?;
    }
    // Only what the directory was generated with.
    spec.select(&selection).or_invalid()?;
    let all = crabspec::operations_spec(&spec);
    let tag_of = |op: &crabspec::OperationInfo| op.tag.clone().unwrap_or_else(|| op.module.clone());
    let mut selected: Vec<&crabspec::OperationInfo> = all.iter().collect();
    if let Some(tag) = &args.tag {
        let wanted = tag.to_lowercase();
        selected.retain(|op| {
            tag_of(op).to_lowercase() == wanted
                || op.module == wanted
                || op.trait_name.to_lowercase() == wanted
        });
        if selected.is_empty() {
            let mut tags: Vec<String> = all.iter().map(tag_of).collect();
            tags.dedup();
            tags.sort();
            tags.dedup();
            return Err(usage(format!(
                "no operation has tag `{tag}`; tags: {}",
                tags.join(", ")
            )));
        }
    }
    if let Some(id) = &args.operation {
        selected.retain(|op| &op.operation_id == id || &op.method_name == id);
        if selected.is_empty() {
            let ids: Vec<&str> = all.iter().map(|op| op.operation_id.as_str()).collect();
            return Err(usage(format!(
                "no operation `{id}`; operation ids: {}",
                ids.join(", ")
            )));
        }
    }
    let scan = match &args.handlers {
        Some(dir) => {
            let mut traits: Vec<&str> = selected.iter().map(|op| op.trait_name.as_str()).collect();
            traits.dedup();
            Some(HandlerScan::new(dir, &traits)?)
        }
        None => None,
    };
    let mut rows = Vec::new();
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for op in &selected {
        let file = format!("{file_prefix}{kind}/{}.rs", op.module);
        let handler = scan
            .as_ref()
            .map(|scan| scan.status(&op.trait_name, &op.method_name));
        if let Some(h) = handler {
            *counts.entry(h.as_str()).or_default() += 1;
        }
        let mut row = json!({
            "operation_id": op.operation_id,
            "method": op.method,
            "path": op.path,
            "tag": op.tag,
            "trait": op.trait_name,
            "rust_method": op.method_name,
            "file": file,
            "request_type": op.request_type,
            "response_type": op.response_type,
            "security": op.security,
            "anonymous": op.anonymous,
            "summary": op.summary,
        });
        if let Some(h) = handler {
            row["handler"] = json!(h.as_str());
        }
        rows.push((op, file, handler, row));
    }
    if human {
        if rows.len() == 1 {
            let (op, file, handler, _) = &rows[0];
            println!("{} {}  ({})", op.method, op.path, op.operation_id);
            if let Some(summary) = &op.summary {
                println!("  summary:  {summary}");
            }
            println!("  trait:    {}::{}", op.trait_name, op.method_name);
            println!("  file:     {file}");
            println!("  request:  {}", op.request_type);
            println!("  response: {}", op.response_type);
            if !op.security.is_empty() {
                println!(
                    "  security: {}{}",
                    op.security.join(", "),
                    if op.anonymous { " (or anonymous)" } else { "" }
                );
            }
            if let Some(h) = handler {
                println!("  handler:  {}", h.as_str());
            }
        } else {
            let width = |f: &dyn Fn(&crabspec::OperationInfo) -> usize| {
                rows.iter().map(|(op, ..)| f(op)).max().unwrap_or(0)
            };
            let path_w = width(&|op| op.path.len()).min(48);
            let id_w = width(&|op| op.operation_id.len()).min(32);
            let method_w = width(&|op| op.trait_name.len() + op.method_name.len() + 2).min(48);
            for (op, file, handler, _) in &rows {
                let lock = if op.security.is_empty() {
                    ""
                } else if op.anonymous {
                    " auth?"
                } else {
                    " auth"
                };
                let handler = handler
                    .map(|h| format!(" {}", h.as_str()))
                    .unwrap_or_default();
                println!(
                    "{:<7} {:<path_w$} {:<id_w$} {:<method_w$} {file}{lock}{handler}",
                    op.method,
                    op.path,
                    op.operation_id,
                    format!("{}::{}", op.trait_name, op.method_name),
                );
            }
        }
        let secured = selected.iter().filter(|op| !op.security.is_empty()).count();
        eprintln!("{} operation(s), {secured} secured", selected.len());
        if scan.is_some() {
            eprintln!(
                "handlers: {} implemented, {} stub, {} missing, {} unknown (a method exists; that says nothing about whether it is correct)",
                counts.get("implemented").unwrap_or(&0),
                counts.get("stub").unwrap_or(&0),
                counts.get("missing").unwrap_or(&0),
                counts.get("unknown").unwrap_or(&0),
            );
        }
    }
    if let Some(dir) = &args.handlers {
        let missing = counts.get("missing").copied().unwrap_or(0);
        if missing > 0 {
            outcome.next.push(format!(
                "{missing} operation(s) have no handler: run `crabspec scaffold {} -o {}` (new tags get files; existing files get the list of missing methods)",
                super::paths::shell_quote(&super::paths::shown(&spec_path)),
                super::paths::shell_quote(&super::paths::shown(dir))
            ));
        }
        let stubs = counts.get("stub").copied().unwrap_or(0);
        if stubs > 0 {
            outcome.next.push(format!(
                "{stubs} handler(s) are still stubs answering 501: implement them"
            ));
        }
    }
    outcome.data.insert(
        "operations".into(),
        json!(rows.into_iter().map(|(.., row)| row).collect::<Vec<_>>()),
    );
    if args.handlers.is_some() {
        outcome.data.insert(
            "handler_note".into(),
            json!("`handler` says whether a method exists in an `impl <Trait> for ...` (and whether it is still the scaffold's 501 stub), not whether it is correct"),
        );
    }
    Ok(outcome)
}
