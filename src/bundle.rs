//! Specs split across files: following `$ref`s to other local files and bundling everything
//! into one document, so the rest of crabspec reads a single document as before.
//!
//! A referenced node is identified by its file's canonical path and its JSON pointer there.
//! Schemas, parameters, responses, request bodies and headers from other files become
//! components of the root document (`#/components/<section>/<Name>`), and the `$ref`s to them
//! are rewritten to point there: the same node referenced twice is one component. Path items
//! are inlined where they are referenced, as a path item can't be shared in OpenAPI 3.0.
//!
//! Names: a component is named after the last segment of its pointer, or after the file's stem
//! for a `$ref` to a whole file. A name already taken in that section, by the root document or
//! by a node imported earlier, gets the first free numeric suffix (`Pet2`, `Pet3`...). Nodes
//! are imported in the order the root document's `$ref`s reach them, so names depend only on
//! the files' contents.
//!
//! Remote `$ref`s (`https://...`) are never fetched: they are left as written and reported as
//! `external-ref`. A `$ref` to a missing file, or to a place missing from an existing file, is
//! left as written and reported as `dangling-ref`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Map, Value};

use crate::diagnostics::Diagnostic;
use crate::spec::{self, escape, is_remote};

/// A parsed OpenAPI document, with what was bundled into it from other files.
///
/// [`Spec::load`] reads a spec from a file and follows its `$ref`s to other local files;
/// [`Spec::parse`] reads a single document from text, leaving such `$ref`s as written.
#[derive(Debug, Clone)]
pub struct Spec {
    pub(crate) doc: Value,
    /// The other files read, relative to the root spec's directory, in the order first read.
    files: Vec<String>,
    /// `$ref`s (and discriminator mappings) that couldn't be followed: by the pointer of the
    /// `$ref` in the bundled document, why.
    pub(crate) failures: BTreeMap<String, String>,
    /// Where nodes from other files sit in the bundled document: `(pointer in the bundled
    /// document, file, pointer in that file)`.
    origins: Vec<(String, String, String)>,
    /// Component schemas renamed because their name was taken (`Cat` imported as `Cat2`):
    /// pointer in the bundled document -> the name they would have had, which stays their
    /// implicit discriminator value.
    pub(crate) implicit_wires: BTreeMap<String, String>,
    /// Warnings from the overlays applied (a target that matched nothing).
    pub(crate) overlay_warnings: Vec<Diagnostic>,
}

impl Spec {
    /// Applies an [OpenAPI Overlay 1.0](https://spec.openapis.org/overlay/v1.0.0.html)
    /// document (YAML or JSON) to the spec: its actions' JSONPath targets select from the
    /// OpenAPI 3 document (a Swagger 2.0 spec is converted first, and a multi-file one is
    /// bundled, with other files' schemas under `components`). `name` is how messages name
    /// the overlay file.
    pub fn apply_overlay(&mut self, text: &str, name: &str) -> Result<()> {
        let warnings = crate::overlay::apply(&mut self.doc, text, name)?;
        self.overlay_warnings.extend(warnings);
        spec::prepare(&mut self.doc)
    }

    /// Parses one OpenAPI 3.0, 3.1 or 3.2 document (YAML or JSON). `$ref`s to other files are
    /// not followed (there is no file to resolve them against): they are reported as
    /// `external-ref`.
    pub fn parse(text: &str) -> Result<Spec> {
        Ok(Spec {
            doc: spec::load(text)?,
            files: Vec::new(),
            failures: BTreeMap::new(),
            origins: Vec::new(),
            implicit_wires: BTreeMap::new(),
            overlay_warnings: Vec::new(),
        })
    }

    /// Reads an OpenAPI 3.0, 3.1 or 3.2 document from a file (YAML or JSON) and follows its
    /// `$ref`s to other local files, relative to the file that contains them. Remote `$ref`s
    /// are never fetched.
    pub fn load(path: &Path) -> Result<Spec> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut doc = spec::parse(&text).with_context(|| format!("in {}", path.display()))?;
        let canonical =
            std::fs::canonicalize(path).with_context(|| format!("reading {}", path.display()))?;
        let mut bundler = Bundler {
            root: doc.clone(),
            files: vec![File {
                canonical: canonical.clone(),
                display: display_name(&canonical),
                value: Value::Null,
            }],
            by_path: HashMap::from([(canonical, 0)]),
            taken: HashMap::new(),
            imported: HashMap::new(),
            queue: Vec::new(),
            inlining: Vec::new(),
            components: BTreeMap::new(),
            order: Vec::new(),
            failures: BTreeMap::new(),
            origins: Vec::new(),
            implicit_wires: BTreeMap::new(),
            replacements: Vec::new(),
        };
        bundler.reserve_root_names();
        bundler.adopt_root_aliases()?;
        let root = Loc {
            file: 0,
            bundled: String::new(),
        };
        bundler.walk(&mut doc, Kind::Root, &root)?;
        bundler.drain()?;
        bundler.insert_components(&mut doc);
        spec::prepare(&mut doc)?;
        Ok(Spec {
            doc,
            files: bundler.files[1..]
                .iter()
                .map(|f| f.display.clone())
                .collect(),
            failures: bundler.failures,
            origins: bundler.origins,
            implicit_wires: bundler.implicit_wires,
            overlay_warnings: Vec::new(),
        })
    }

    /// The other files read for this spec, relative to its directory, in the order they were
    /// first referenced.
    pub fn files(&self) -> &[String] {
        &self.files
    }

    /// Points diagnostics about nodes that came from other files at those files: sets
    /// [`Diagnostic::file`], makes the pointer one into that file and rewrites the message's
    /// `#/...` location to `file#/...`.
    pub(crate) fn relocate(&self, diagnostics: &mut [Diagnostic]) {
        for d in diagnostics {
            let Some(pointer) = &d.pointer else { continue };
            let Some((prefix, file, source)) = self
                .origins
                .iter()
                .filter(|(prefix, _, _)| under(pointer, prefix))
                .max_by_key(|(prefix, _, _)| prefix.len())
            else {
                continue;
            };
            let rest = &pointer[prefix.len()..];
            d.pointer = Some(format!("{source}{rest}"));
            d.file = Some(file.clone());
            d.message = relocate_message(&d.message, prefix, file, source);
        }
    }
}

/// Whether `pointer` is `prefix` or below it.
fn under(pointer: &str, prefix: &str) -> bool {
    pointer
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Rewrites each `#<prefix>...` in `message` to `<file>#<source>...`.
fn relocate_message(message: &str, prefix: &str, file: &str, source: &str) -> String {
    let needle = format!("#{prefix}");
    let mut out = String::new();
    let mut rest = message;
    while let Some(i) = rest.find(&needle) {
        let after = &rest[i + needle.len()..];
        out.push_str(&rest[..i]);
        // Only a whole segment: `#/components/schemas/Pet` must not match `.../Pet2`.
        if after.is_empty() || after.starts_with(['/', ':', ' ', '`', ',', ';', ')']) {
            out.push_str(&format!("{file}#{source}"));
        } else {
            out.push_str(&needle);
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// What a node is, which says where its `$ref`s point and how its children are read.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Kind {
    Root,
    Components,
    PathItem,
    Operation,
    Parameter,
    Header,
    RequestBody,
    Response,
    MediaType,
    Encoding,
    Schema,
}

impl Kind {
    /// The `components` section nodes of this kind from other files are imported into.
    fn section(self) -> Option<&'static str> {
        Some(match self {
            Kind::Schema => "schemas",
            Kind::Parameter => "parameters",
            Kind::Header => "headers",
            Kind::RequestBody => "requestBodies",
            Kind::Response => "responses",
            _ => return None,
        })
    }
}

/// How a field's value holds children of a kind.
enum Children {
    One(Kind),
    /// A list, or for `items` a single schema or a list.
    List(Kind),
    /// A map of named entries; `extensions`: `x-` keys there are extensions, skipped.
    Map {
        kind: Kind,
        extensions: bool,
    },
}

const METHODS: &[&str] = &[
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// The children of a `kind` node under `key`, if they can hold `$ref`s crabspec follows.
/// Examples, links, callbacks, webhooks and extensions are values or not generated.
fn children(kind: Kind, key: &str) -> Option<Children> {
    use Children::*;
    Some(match (kind, key) {
        (Kind::Root, "paths") => Map {
            kind: Kind::PathItem,
            extensions: true,
        },
        (Kind::Root, "components") => One(Kind::Components),
        (Kind::Components, section) => Map {
            kind: match section {
                "schemas" => Kind::Schema,
                "parameters" => Kind::Parameter,
                "headers" => Kind::Header,
                "requestBodies" => Kind::RequestBody,
                "responses" => Kind::Response,
                "pathItems" => Kind::PathItem,
                "mediaTypes" => Kind::MediaType,
                _ => return None,
            },
            extensions: false,
        },
        (Kind::PathItem, "parameters") | (Kind::Operation, "parameters") => List(Kind::Parameter),
        (Kind::PathItem, method) if METHODS.contains(&method) => One(Kind::Operation),
        (Kind::Operation, "requestBody") => One(Kind::RequestBody),
        (Kind::Operation, "responses") => Map {
            kind: Kind::Response,
            extensions: true,
        },
        (Kind::Parameter | Kind::Header | Kind::MediaType, "schema") => One(Kind::Schema),
        (Kind::MediaType, "itemSchema") => One(Kind::Schema),
        (Kind::Parameter | Kind::Header | Kind::RequestBody | Kind::Response, "content") => Map {
            kind: Kind::MediaType,
            extensions: false,
        },
        (Kind::Response | Kind::Encoding, "headers") => Map {
            kind: Kind::Header,
            extensions: false,
        },
        (Kind::MediaType, "encoding") => Map {
            kind: Kind::Encoding,
            extensions: false,
        },
        (
            Kind::Schema,
            "properties" | "patternProperties" | "$defs" | "definitions" | "dependentSchemas",
        ) => Map {
            kind: Kind::Schema,
            extensions: false,
        },
        (
            Kind::Schema,
            "items"
            | "additionalProperties"
            | "additionalItems"
            | "not"
            | "if"
            | "then"
            | "else"
            | "contains"
            | "propertyNames"
            | "unevaluatedItems"
            | "unevaluatedProperties"
            | "contentSchema",
        ) => List(Kind::Schema),
        (Kind::Schema, "allOf" | "anyOf" | "oneOf" | "prefixItems") => List(Kind::Schema),
        _ => return None,
    })
}

struct File {
    canonical: PathBuf,
    /// Relative to the root spec's directory, `/`-separated: what diagnostics show.
    display: String,
    value: Value,
}

/// A node being walked: the file it comes from and where it sits in the bundled document.
struct Loc {
    file: usize,
    bundled: String,
}

/// A node of another file, imported as a component.
struct Pending {
    kind: Kind,
    name: String,
    file: usize,
    pointer: String,
    /// It replaces the root's own component `name`, which is only a `$ref` to it.
    into_root: bool,
}

struct Bundler {
    /// The root document as written, to check `$ref`s into it from other files.
    root: Value,
    /// Every file read; the root spec is `files[0]` (its value is in `root`).
    files: Vec<File>,
    by_path: HashMap<PathBuf, usize>,
    /// Component names in use, by section.
    taken: HashMap<&'static str, BTreeSet<String>>,
    /// `(section, file, pointer)` -> component name.
    imported: HashMap<(&'static str, usize, String), String>,
    queue: Vec<Pending>,
    /// Path items being inlined, to stop on a cycle.
    inlining: Vec<(usize, String)>,
    /// Imported components, by section then name.
    components: BTreeMap<&'static str, Map<String, Value>>,
    /// Sections in the order they first got a component.
    order: Vec<&'static str>,
    failures: BTreeMap<String, String>,
    origins: Vec<(String, String, String)>,
    implicit_wires: BTreeMap<String, String>,
    /// Root components that were only a `$ref` to another file, with that file's node.
    replacements: Vec<(&'static str, String, Value)>,
}

/// Where a `$ref` leads.
enum Target {
    /// Leave it as written: a remote `$ref`, or one within the root document.
    Keep,
    /// Into the root document, at this pointer.
    Root(String),
    /// A node of another file.
    Node { file: usize, pointer: String },
    /// Nowhere, with why.
    Missing(String),
}

/// What a path item's `$ref` becomes.
enum Inlined {
    Keep,
    Rewrite(String),
    /// The target's fields, walked.
    Item(Map<String, Value>),
}

impl Bundler {
    fn reserve_root_names(&mut self) {
        let Some(Value::Object(components)) = self.root.get("components") else {
            return;
        };
        for kind in [
            Kind::Schema,
            Kind::Parameter,
            Kind::Header,
            Kind::RequestBody,
            Kind::Response,
        ] {
            let section = kind.section().expect("importable kinds have a section");
            if let Some(Value::Object(entries)) = components.get(section) {
                self.taken
                    .entry(section)
                    .or_default()
                    .extend(entries.keys().cloned());
            }
        }
    }

    /// A root component that is only a `$ref` to another file (`Pet: {$ref: pet.yaml}`)
    /// takes the node's place: the node is imported under the root's name, as if it had been
    /// written there, rather than as a second component the root's name is an alias of. An
    /// alias would hide the node from the conventions that look at a schema's own content
    /// (an `allOf` base, a discriminated base and its implicit name).
    fn adopt_root_aliases(&mut self) -> Result<()> {
        let mut aliases = Vec::new();
        if let Some(Value::Object(components)) = self.root.get("components") {
            for kind in [
                Kind::Schema,
                Kind::Parameter,
                Kind::Header,
                Kind::RequestBody,
                Kind::Response,
            ] {
                let section = kind.section().expect("importable kinds have a section");
                let Some(Value::Object(entries)) = components.get(section) else {
                    continue;
                };
                for (name, entry) in entries {
                    if let Value::Object(map) = entry
                        && map.len() == 1
                        && let Some(Value::String(reference)) = map.get("$ref")
                    {
                        aliases.push((kind, section, name.clone(), reference.clone()));
                    }
                }
            }
        }
        for (kind, section, name, reference) in aliases {
            // Anything else (a `$ref` within the root, a missing file) is left to `walk`.
            if let Target::Node { file, pointer } = self.target(&reference, 0)? {
                let chain = self.alias_chain(file, pointer)?;
                let (file, pointer) = chain.last().cloned().expect("a chain has its start");
                if self
                    .imported
                    .contains_key(&(section, file, pointer.clone()))
                {
                    continue;
                }
                // `$ref`s to any node of the chain lead to the root's name.
                for (file, pointer) in chain {
                    self.imported
                        .entry((section, file, pointer))
                        .or_insert_with(|| name.clone());
                }
                self.queue.push(Pending {
                    kind,
                    name,
                    file,
                    pointer,
                    into_root: true,
                });
            }
        }
        Ok(())
    }

    /// The chain of nodes of other files that are only a `$ref` (`a.yaml` is `$ref: b.yaml`),
    /// from `(file, pointer)` to the node with content. Stops at a cycle, or before a `$ref`
    /// that leads back into the root or nowhere.
    fn alias_chain(&mut self, file: usize, pointer: String) -> Result<Vec<(usize, String)>> {
        let mut chain = vec![(file, pointer)];
        loop {
            let (file, pointer) = chain.last().cloned().expect("a chain has its start");
            let reference = match self.files[file].value.pointer(&pointer) {
                Some(Value::Object(map)) if map.len() == 1 => match map.get("$ref") {
                    Some(Value::String(reference)) => reference.clone(),
                    _ => return Ok(chain),
                },
                _ => return Ok(chain),
            };
            match self.target(&reference, file)? {
                Target::Node { file, pointer } if !chain.contains(&(file, pointer.clone())) => {
                    chain.push((file, pointer));
                }
                _ => return Ok(chain),
            }
        }
    }

    /// Follows the `$ref`s in `node` (of `kind`, at `at`) and in everything below it,
    /// rewriting them in place.
    fn walk(&mut self, node: &mut Value, kind: Kind, at: &Loc) -> Result<()> {
        let Value::Object(map) = node else {
            return Ok(());
        };
        for (key, child) in map.iter_mut() {
            if key == "$ref" {
                continue;
            }
            let child_ptr = format!("{}/{}", at.bundled, escape(key));
            if kind == Kind::Schema && key == "discriminator" {
                self.mapping(child, &child_ptr, at.file)?;
                continue;
            }
            match children(kind, key) {
                Some(Children::One(kind)) => self.walk(child, kind, &at.child(child_ptr))?,
                Some(Children::List(kind)) => match child {
                    Value::Array(items) => {
                        for (i, item) in items.iter_mut().enumerate() {
                            self.walk(item, kind, &at.child(format!("{child_ptr}/{i}")))?;
                        }
                    }
                    _ => self.walk(child, kind, &at.child(child_ptr))?,
                },
                Some(Children::Map { kind, extensions }) => {
                    if let Value::Object(entries) = child {
                        for (name, entry) in entries.iter_mut() {
                            if extensions && name.starts_with("x-") {
                                continue;
                            }
                            let p = format!("{child_ptr}/{}", escape(name));
                            self.walk(entry, kind, &at.child(p))?;
                        }
                    }
                }
                None => {}
            }
        }
        let Some(Value::String(reference)) = map.get("$ref") else {
            return Ok(());
        };
        let reference = reference.clone();
        let ref_ptr = format!("{}/$ref", at.bundled);
        if kind == Kind::PathItem {
            match self.inline_path_item(&reference, at, &ref_ptr)? {
                Inlined::Keep => {}
                Inlined::Rewrite(rewritten) => {
                    map.insert("$ref".into(), Value::String(rewritten));
                }
                Inlined::Item(item) => {
                    map.shift_remove("$ref");
                    // Fields next to the `$ref` were walked above and win over the target's.
                    for (key, value) in item {
                        map.entry(key).or_insert(value);
                    }
                }
            }
            return Ok(());
        }
        let Some(section) = kind.section() else {
            return Ok(());
        };
        if let Some(rewritten) = self.follow(&reference, kind, section, at.file, &ref_ptr)? {
            map.insert("$ref".into(), Value::String(rewritten));
        }
        Ok(())
    }

    /// `discriminator.mapping` values are `$ref`s too, or bare schema names: in another file,
    /// names of that file's `components/schemas`.
    fn mapping(&mut self, discriminator: &mut Value, ptr: &str, file: usize) -> Result<()> {
        let Some(Value::Object(mapping)) = discriminator.get_mut("mapping") else {
            return Ok(());
        };
        for (wire, target) in mapping.iter_mut() {
            let Value::String(reference) = target else {
                continue;
            };
            let is_ref = reference.contains(['#', '/'])
                || [".yaml", ".yml", ".json"]
                    .iter()
                    .any(|ext| reference.ends_with(ext));
            let reference = if is_ref {
                reference.clone()
            } else if file != 0 {
                format!("#/components/schemas/{}", escape(reference))
            } else {
                continue;
            };
            let at = format!("{ptr}/mapping/{}", escape(wire));
            if let Some(rewritten) = self.follow(&reference, Kind::Schema, "schemas", file, &at)? {
                *target = Value::String(rewritten);
            }
        }
        Ok(())
    }

    /// The internal `$ref` replacing `reference` (found in `file`, at `ref_ptr` in the
    /// bundled document), importing its target; `None` to leave it as written.
    fn follow(
        &mut self,
        reference: &str,
        kind: Kind,
        section: &'static str,
        file: usize,
        ref_ptr: &str,
    ) -> Result<Option<String>> {
        match self.target(reference, file)? {
            Target::Keep => Ok(None),
            Target::Root(pointer) => Ok(Some(format!("#{pointer}"))),
            Target::Missing(reason) => {
                self.failures.insert(ref_ptr.to_string(), reason);
                Ok(None)
            }
            Target::Node { file, pointer } => {
                let key = (section, file, pointer);
                let name = match self.imported.get(&key) {
                    Some(name) => name.clone(),
                    None => {
                        let name = self.allocate(section, &key.2, file);
                        self.queue.push(Pending {
                            kind,
                            name: name.clone(),
                            file,
                            pointer: key.2.clone(),
                            into_root: false,
                        });
                        self.imported.insert(key, name.clone());
                        name
                    }
                };
                Ok(Some(format!("#/components/{section}/{}", escape(&name))))
            }
        }
    }

    /// The path item a `$ref` to another file leads to, walked.
    fn inline_path_item(&mut self, reference: &str, at: &Loc, ref_ptr: &str) -> Result<Inlined> {
        let (file, pointer) = match self.target(reference, at.file)? {
            Target::Keep => return Ok(Inlined::Keep),
            Target::Root(pointer) => return Ok(Inlined::Rewrite(format!("#{pointer}"))),
            Target::Missing(reason) => {
                self.failures.insert(ref_ptr.to_string(), reason);
                return Ok(Inlined::Keep);
            }
            Target::Node { file, pointer } => (file, pointer),
        };
        if self.inlining.contains(&(file, pointer.clone())) {
            self.failures.insert(
                ref_ptr.to_string(),
                "the path item refers to itself".to_string(),
            );
            return Ok(Inlined::Keep);
        }
        let mut item = self.files[file]
            .value
            .pointer(&pointer)
            .cloned()
            .unwrap_or(Value::Null);
        self.inlining.push((file, pointer.clone()));
        self.walk(
            &mut item,
            Kind::PathItem,
            &Loc {
                file,
                bundled: at.bundled.clone(),
            },
        )?;
        self.inlining.pop();
        self.origins.push((
            at.bundled.clone(),
            self.files[file].display.clone(),
            pointer,
        ));
        Ok(match item {
            Value::Object(map) => Inlined::Item(map),
            _ => Inlined::Keep,
        })
    }

    /// Resolves `reference`, found in `file`.
    fn target(&mut self, reference: &str, file: usize) -> Result<Target> {
        if is_remote(reference) {
            return Ok(Target::Keep);
        }
        let (path, fragment) = reference.split_once('#').unwrap_or((reference, ""));
        if path.is_empty() && file == 0 {
            return Ok(Target::Keep);
        }
        let pointer = percent_decode(fragment);
        if !(pointer.is_empty() || pointer.starts_with('/')) {
            return Ok(Target::Missing(format!(
                "`#{fragment}` is not a JSON pointer (anchors are not supported)"
            )));
        }
        let target = if path.is_empty() {
            file
        } else {
            let dir = self.files[file]
                .canonical
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            let written = percent_decode(path);
            let shown = self.shown(file, &written);
            let path = dir.join(&written);
            match std::fs::canonicalize(&path) {
                Ok(canonical) => self.read(canonical, shown)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(Target::Missing(format!("`{shown}` does not exist")));
                }
                Err(e) => {
                    return Err(e).with_context(|| format!("reading {shown}"));
                }
            }
        };
        let doc = if target == 0 {
            &self.root
        } else {
            &self.files[target].value
        };
        if doc.pointer(&pointer).is_none() {
            return Ok(Target::Missing(format!(
                "`{}` has nothing at `#{pointer}`",
                self.files[target].display
            )));
        }
        Ok(if target == 0 {
            Target::Root(pointer)
        } else {
            Target::Node {
                file: target,
                pointer,
            }
        })
    }

    /// The index of the file at `canonical`, reading it the first time; `display` is how
    /// it is shown.
    fn read(&mut self, canonical: PathBuf, display: String) -> Result<usize> {
        if let Some(&i) = self.by_path.get(&canonical) {
            return Ok(i);
        }
        let text =
            std::fs::read_to_string(&canonical).with_context(|| format!("reading {display}"))?;
        let value = spec::parse(&text).with_context(|| format!("in {display}"))?;
        self.files.push(File {
            canonical: canonical.clone(),
            display,
            value,
        });
        self.by_path.insert(canonical, self.files.len() - 1);
        Ok(self.files.len() - 1)
    }

    /// How the file a `$ref` in `file` reaches by `path` is shown: relative to the root
    /// spec's directory, as the `$ref`s spell it (`/`-separated, symlinks not followed), so
    /// it says nothing the spec doesn't. An absolute path, or a path relative to a file
    /// reached by one, keeps only the file name (`<absolute path>/x.yaml`).
    fn shown(&self, file: usize, path: &str) -> String {
        let referrer = &self.files[file].display;
        if spec::is_absolute_path(path) || referrer.starts_with(spec::ABSOLUTE) {
            let name = path.rsplit(['/', '\\']).next().unwrap_or_default();
            return format!("{}{name}", spec::ABSOLUTE);
        }
        let mut parts: Vec<&str> = referrer.split('/').collect();
        parts.pop();
        for segment in path.split(['/', '\\']) {
            match segment {
                "" | "." => {}
                ".." if parts.last().is_some_and(|p| *p != "..") => {
                    parts.pop();
                }
                segment => parts.push(segment),
            }
        }
        parts.join("/")
    }

    /// A free component name in `section` for the node at `pointer` in `file`.
    fn allocate(&mut self, section: &'static str, pointer: &str, file: usize) -> String {
        let stem = self.files[file]
            .canonical
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let last = if pointer.is_empty() {
            String::new()
        } else {
            spec::last_segment(pointer)
        };
        let base = if last.starts_with(|c: char| c.is_alphabetic()) {
            last
        } else {
            // A whole file, or a segment such as `0` that makes a poor type name.
            format!("{stem}{last}")
        };
        let taken = self.taken.entry(section).or_default();
        let mut name = base.clone();
        let mut n = 2;
        while taken.contains(&name) {
            name = format!("{base}{n}");
            n += 1;
        }
        taken.insert(name.clone());
        if section == "schemas" && name != base {
            self.implicit_wires
                .insert(format!("/components/schemas/{}", escape(&name)), base);
        }
        name
    }

    /// Imports the queued components (which can queue more) until none are left.
    fn drain(&mut self) -> Result<()> {
        let mut next = 0;
        while next < self.queue.len() {
            let Pending {
                kind,
                name,
                file,
                pointer,
                into_root,
            } = std::mem::replace(
                &mut self.queue[next],
                Pending {
                    kind: Kind::Root,
                    name: String::new(),
                    file: 0,
                    pointer: String::new(),
                    into_root: false,
                },
            );
            next += 1;
            let section = kind.section().expect("only importable kinds are queued");
            let bundled = format!("/components/{section}/{}", escape(&name));
            let mut value = self.files[file]
                .value
                .pointer(&pointer)
                .cloned()
                .unwrap_or(Value::Null);
            self.walk(
                &mut value,
                kind,
                &Loc {
                    file,
                    bundled: bundled.clone(),
                },
            )?;
            self.origins
                .push((bundled, self.files[file].display.clone(), pointer));
            if into_root {
                self.replacements.push((section, name, value));
                continue;
            }
            if !self.order.contains(&section) {
                self.order.push(section);
            }
            self.components
                .entry(section)
                .or_default()
                .insert(name, value);
        }
        Ok(())
    }

    /// Adds the imported components to the root document, after its own.
    fn insert_components(&mut self, doc: &mut Value) {
        for (section, name, value) in std::mem::take(&mut self.replacements) {
            if let Some(slot) = doc.pointer_mut(&format!("/components/{section}/{}", escape(&name)))
            {
                *slot = value;
            }
        }
        if self.order.is_empty() {
            return;
        }
        let Value::Object(root) = doc else { return };
        let components = root
            .entry("components")
            .or_insert_with(|| Value::Object(Map::new()));
        let Value::Object(components) = components else {
            return;
        };
        for section in &self.order {
            let entries = self.components.remove(section).unwrap_or_default();
            let target = components
                .entry(*section)
                .or_insert_with(|| Value::Object(Map::new()));
            if let Value::Object(target) = target {
                target.extend(entries);
            }
        }
    }
}

impl Loc {
    fn child(&self, bundled: String) -> Loc {
        Loc {
            file: self.file,
            bundled,
        }
    }
}

/// The file name of `path`.
fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Decodes `%XX` escapes (a `$ref` is a URI reference); anything else is kept as written.
fn percent_decode(text: &str) -> String {
    if !text.contains('%') {
        return text.to_string();
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("%C3%A9"), "é");
    }

    #[test]
    fn messages_are_relocated_by_whole_segments() {
        assert_eq!(
            relocate_message(
                "#/components/schemas/Pet/properties/x: a; #/components/schemas/Pet2: b",
                "/components/schemas/Pet",
                "pet.yaml",
                ""
            ),
            "pet.yaml#/properties/x: a; #/components/schemas/Pet2: b"
        );
    }

    #[test]
    fn remote_refs() {
        assert!(is_remote("https://example.com/a.yaml#/x"));
        assert!(is_remote("urn:x"));
        assert!(!is_remote("a.yaml#/x"));
        assert!(!is_remote("C:/specs/a.yaml"));
        assert!(!is_remote("#/components/schemas/a:b"));
    }
}
