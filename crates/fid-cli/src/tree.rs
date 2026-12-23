//! Generated CLI command tree, help renderer, and runtime resolver. Spec node `AUTO.CLI.TREE`.
//!
//! - [`emit`] builds canonical RFC 8785 `cli-tree.json` bytes from a [`Projection`].
//! - [`parse_tree`] parses a `cli-tree.json` file (tolerating the generator's `_header` member)
//!   with strict size and depth bounds.
//! - [`resolve_args`] routes argv against the tree (newest major by default, older majors via
//!   `--major <N>`, `--help`, `--help --json`, `--version`, reserved host subcommands `ctrl` and
//!   `mcp`, and nearest-match `usage_error` suggestions within edit distance 2).
//!
//! No registry command path is hard-coded here (REQ-AUTO.CLI.TREE-002, AC-5).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_surface::{ArrayInput, ItemSpec, JsonTypes, ParamSpec, Projection};
use fid_types::{CommandId, CommandName, Determinism, Digest, SideEffect};

use crate::dispatch::params_only;
use crate::units::Units;

/// Surface name owned by the CLI emitter.
pub const SURFACE: &str = "cli";
/// Emitted tree filename inside the `cli` surface directory.
pub const TREE_FILE: &str = "cli-tree.json";
/// Schema tag carried inside `cli-tree.json`.
/// v2 (AUTO.CLI.DISPATCH) added the required per-major `lifecycle` and `root_config` fields.
/// v3 (AUTO.CLI.ARGS) added `accepts`, `items` and `path_like` to each parameter.
/// v4 (AUTO.CLI.GATE) added `nested_path_like` to each major.
pub const TREE_SCHEMA: &str = "cli-tree-v4";
/// Maximum accepted size of `cli-tree.json`, in bytes.
pub const MAX_TREE_BYTES: usize = 32 * 1024 * 1024;
/// Maximum JSON nesting depth accepted in `cli-tree.json`.
pub const MAX_TREE_DEPTH: usize = 32;
/// Reserved host subcommands with no registry command IDs of their own.
pub const RESERVED_HOST_SUBCOMMANDS: [&str; 2] = ["ctrl", "mcp"];
/// Maximum Levenshtein edit distance for nearest-match CLI suggestions.
pub const MAX_SUGGEST_DISTANCE: usize = 2;

/// One parameter entry in a [`CliMajor`].
#[derive(Debug, Clone, PartialEq)]
pub struct CliParam {
    pub name: String,
    pub ty: String,
    pub quantity_kind: Option<String>,
    pub unit: Option<String>,
    pub default: Option<CValue>,
    pub required: bool,
    /// Takes a root handle or, from a human, a path.
    pub path_like: bool,
    /// The JSON types the parameter may have.
    pub accepts: JsonTypes,
    /// The elements, when the parameter is an array.
    pub items: Option<ItemSpec>,
    /// String enum options of a string-or-structure schema.
    pub presets: Vec<String>,
    /// The only texts it may have, when the schema lists them; empty otherwise.
    pub choices: Vec<String>,
    pub array_input: Option<ArrayInput>,
}

impl CliParam {
    fn from_spec(spec: &ParamSpec) -> Self {
        Self {
            name: spec.name.clone(),
            ty: spec.ty.clone(),
            quantity_kind: spec.quantity_kind.clone(),
            unit: spec.unit.clone(),
            default: spec.default.clone(),
            required: spec.required,
            path_like: spec.path_like,
            accepts: spec.accepts,
            items: spec.items.clone(),
            presets: spec.presets.clone(),
            choices: spec.choices.clone(),
            array_input: spec.array_input,
        }
    }

    pub fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        if let Some(input) = self.array_input {
            o.insert("array_input".into(), CValue::Str(input.as_str().into()));
        }
        for (key, texts) in [("choices", &self.choices), ("presets", &self.presets)] {
            if !texts.is_empty() {
                o.insert(key.into(), CValue::Arr(texts.iter().cloned().map(CValue::Str).collect()));
            }
        }
        o.insert("accepts".to_string(), self.accepts.to_value());
        o.insert("items".to_string(), self.items.as_ref().map_or(CValue::Null, ItemSpec::to_value));
        o.insert("path_like".to_string(), CValue::Bool(self.path_like));
        o.insert("default".to_string(), self.default.clone().unwrap_or(CValue::Null));
        o.insert("name".to_string(), CValue::Str(self.name.clone()));
        o.insert("quantity_kind".to_string(), opt_str(&self.quantity_kind));
        o.insert("required".to_string(), CValue::Bool(self.required));
        o.insert("ty".to_string(), CValue::Str(self.ty.clone()));
        o.insert("unit".to_string(), opt_str(&self.unit));
        CValue::Obj(o)
    }

    fn from_value(v: &CValue, at: &str) -> Result<Self, CliTreeError> {
        let CValue::Obj(o) = v else {
            return Err(CliTreeError::Parse(format!("{at}: param must be an object")));
        };
        let name = req_str(o, "name", at)?;
        let ty = req_str(o, "ty", at)?;
        let quantity_kind = opt_str_val(o, "quantity_kind", at)?;
        let unit = opt_str_val(o, "unit", at)?;
        let required = req_bool(o, "required", at)?;
        let default = match o.get("default") {
            None | Some(CValue::Null) => None,
            Some(other) => Some(other.clone()),
        };
        let path_like = req_bool(o, "path_like", at)?;
        let accepts = req_types(o, at)?;
        let items = match o.get("items") {
            Some(CValue::Null) => None,
            Some(CValue::Obj(i)) => {
                Some(ItemSpec { accepts: req_types(i, at)?, quantity_kind: opt_str_val(i, "quantity_kind", at)? })
            }
            _ => return Err(CliTreeError::Parse(format!("{at}: items must be an object or null"))),
        };
        let texts = |key: &str| {
            let invalid = || CliTreeError::Parse(format!("{at}: {key} must be a string array"));
            match o.get(key) {
                None => Ok(vec![]),
                Some(CValue::Arr(values)) => values
                    .iter()
                    .map(|value| if let CValue::Str(text) = value { Ok(text.clone()) } else { Err(invalid()) })
                    .collect::<Result<Vec<_>, _>>(),
                _ => Err(invalid()),
            }
        };
        let (presets, choices) = (texts("presets")?, texts("choices")?);
        let array_input = match opt_str_val(o, "array_input", at)?.as_deref() {
            None => None,
            Some(key) => {
                Some(ArrayInput::parse(key).ok_or_else(|| CliTreeError::Parse(format!("{at}: bad array input")))?)
            }
        };
        Ok(Self {
            name,
            ty,
            quantity_kind,
            unit,
            default,
            required,
            path_like,
            accepts,
            items,
            presets,
            choices,
            array_input,
        })
    }
}

/// One live major version of a CLI command.
#[derive(Debug, Clone, PartialEq)]
pub struct CliMajor {
    pub major: u32,
    pub command_id: CommandId,
    pub params: Vec<CliParam>,
    pub summary: String,
    pub help: String,
    pub side_effect: SideEffect,
    pub determinism: Determinism,
    pub dry_run: bool,
    pub human_only: bool,
    /// The manifest's lifecycle `state` for this major (`None` when the record names none).
    /// AUTO.CLI.DISPATCH treats `hidden` and `removed` majors as absent.
    pub lifecycle: Option<String>,
    /// `fid_surface::roots::is_root_config` for this major: it changes the file roots, so it is
    /// absent for every principal but `human` (REQ-AUTO.SURF.ROOTS-006).
    pub root_config: bool,
    /// Declares a path below the top level of its parameters, which no gate can check.
    pub nested_path_like: bool,
}

impl CliMajor {
    pub fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        o.insert("command_id".to_string(), CValue::Str(self.command_id.as_str().to_string()));
        o.insert("determinism".to_string(), CValue::Str(self.determinism.as_str().to_string()));
        o.insert("dry_run".to_string(), CValue::Bool(self.dry_run));
        o.insert("help".to_string(), CValue::Str(self.help.clone()));
        o.insert("human_only".to_string(), CValue::Bool(self.human_only));
        o.insert("lifecycle".to_string(), opt_str(&self.lifecycle));
        o.insert("major".to_string(), CValue::Num(f64::from(self.major)));
        o.insert("nested_path_like".to_string(), CValue::Bool(self.nested_path_like));
        o.insert("params".to_string(), CValue::Arr(self.params.iter().map(CliParam::to_value).collect()));
        o.insert("root_config".to_string(), CValue::Bool(self.root_config));
        o.insert("side_effect".to_string(), CValue::Str(self.side_effect.as_str().to_string()));
        o.insert("summary".to_string(), CValue::Str(self.summary.clone()));
        CValue::Obj(o)
    }

    fn from_value(v: &CValue, at: &str) -> Result<Self, CliTreeError> {
        let CValue::Obj(o) = v else {
            return Err(CliTreeError::Parse(format!("{at}: major entry must be an object")));
        };
        let major = req_u32(o, "major", at)?;
        let raw_id = req_str(o, "command_id", at)?;
        let command_id = CommandId::parse(&raw_id)
            .map_err(|_| CliTreeError::Parse(format!("{at}: invalid command_id {raw_id:?}")))?;
        if command_id.major() != major {
            return Err(CliTreeError::Parse(format!("{at}: major {major} disagrees with command_id {raw_id:?}")));
        }
        let summary = req_str(o, "summary", at)?;
        let help = req_str(o, "help", at)?;
        let se_raw = req_str(o, "side_effect", at)?;
        let side_effect = SideEffect::parse(&se_raw)
            .map_err(|_| CliTreeError::Parse(format!("{at}: invalid side_effect {se_raw:?}")))?;
        let det_raw = req_str(o, "determinism", at)?;
        let determinism = Determinism::parse(&det_raw)
            .map_err(|_| CliTreeError::Parse(format!("{at}: invalid determinism {det_raw:?}")))?;
        let dry_run = req_bool(o, "dry_run", at)?;
        let human_only = req_bool(o, "human_only", at)?;
        // Required (string or null): a tree without visibility metadata is refused, not read
        // as "everything visible".
        if !o.contains_key("lifecycle") {
            return Err(CliTreeError::Parse(format!("{at}: missing field \"lifecycle\"")));
        }
        let lifecycle = opt_str_val(o, "lifecycle", at)?;
        let root_config = req_bool(o, "root_config", at)?;
        let nested_path_like = req_bool(o, "nested_path_like", at)?;
        let Some(CValue::Arr(raw_params)) = o.get("params") else {
            return Err(CliTreeError::Parse(format!("{at}: params must be an array")));
        };
        let mut params = Vec::with_capacity(raw_params.len());
        for (i, p) in raw_params.iter().enumerate() {
            params.push(CliParam::from_value(p, &format!("{at}.params[{i}]"))?);
        }
        Ok(Self {
            major,
            command_id,
            params,
            summary,
            help,
            side_effect,
            determinism,
            dry_run,
            human_only,
            lifecycle,
            root_config,
            nested_path_like,
        })
    }
}

/// One CLI command path (`fid <domain> <verb-object>`) with all its live majors.
#[derive(Debug, Clone, PartialEq)]
pub struct CliCommand {
    /// Full CLI path `["fid", domain, verb-object]`.
    pub path: Vec<String>,
    /// Bare command name without `@major`.
    pub command_id: String,
    /// Live majors sorted ascending by major number; newest is last.
    pub majors: Vec<CliMajor>,
}

impl CliCommand {
    /// The CLI verb-object segment (`path[2]`).
    pub fn verb(&self) -> Option<&str> {
        self.path.get(2).map(String::as_str)
    }

    /// The newest (highest-numbered) major, exposed at the plain path (REQ-AUTO.CLI.TREE-003).
    pub fn default_major(&self) -> Option<&CliMajor> {
        self.majors.last()
    }

    /// Looks up a specific major version (for `--major <N>`).
    pub fn major(&self, n: u32) -> Option<&CliMajor> {
        self.majors.iter().find(|m| m.major == n)
    }

    pub fn to_value(&self) -> CValue {
        let mut o = BTreeMap::new();
        o.insert("command_id".to_string(), CValue::Str(self.command_id.clone()));
        o.insert("majors".to_string(), CValue::Arr(self.majors.iter().map(CliMajor::to_value).collect()));
        o.insert("path".to_string(), CValue::Arr(self.path.iter().map(|s| CValue::Str(s.clone())).collect()));
        CValue::Obj(o)
    }

    fn from_value(v: &CValue, at: &str) -> Result<Self, CliTreeError> {
        let CValue::Obj(o) = v else {
            return Err(CliTreeError::Parse(format!("{at}: command must be an object")));
        };
        let command_id = req_str(o, "command_id", at)?;
        if !CommandName::is_valid(&command_id) {
            return Err(CliTreeError::Parse(format!("{at}: invalid command_id {command_id:?}")));
        }
        let Some(CValue::Arr(raw_path)) = o.get("path") else {
            return Err(CliTreeError::Parse(format!("{at}: path must be an array")));
        };
        let mut path = Vec::with_capacity(raw_path.len());
        for item in raw_path {
            let CValue::Str(s) = item else {
                return Err(CliTreeError::Parse(format!("{at}: path items must be strings")));
            };
            path.push(s.clone());
        }
        if path.len() != 3 || path[0] != "fid" {
            return Err(CliTreeError::Parse(format!("{at}: path must have form [\"fid\", domain, verb]")));
        }
        let Some(CValue::Arr(raw_majors)) = o.get("majors") else {
            return Err(CliTreeError::Parse(format!("{at}: majors must be an array")));
        };
        if raw_majors.is_empty() {
            return Err(CliTreeError::Parse(format!("{at}: majors must not be empty")));
        }
        let mut majors = Vec::with_capacity(raw_majors.len());
        for (i, m) in raw_majors.iter().enumerate() {
            majors.push(CliMajor::from_value(m, &format!("{at}.majors[{i}]"))?);
        }
        majors.sort_by_key(|m| m.major);
        Ok(Self { path, command_id, majors })
    }
}

/// Complete generated CLI tree (`cli-tree.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct CliTree {
    pub schema: String,
    pub manifest_digest: Digest,
    pub domains: BTreeMap<String, Vec<CliCommand>>,
    /// The result schemas of the manifest by command ID, for the units of the readable output
    /// ([`crate::units`]). They are not part of the file; a tree without them shows fewer units.
    pub results: Arc<BTreeMap<String, CValue>>,
    /// The parameters that mean an entity, from the same manifest ([`crate::names`]).
    pub refs: Arc<crate::names::Refs>,
    /// The parameter schemas likewise, for what is typed as JSON ([`crate::written`]).
    pub params: Arc<BTreeMap<String, CValue>>,
    /// The units of the readable text, those of the user (`I18N.UNITS.PREF`).
    pub units: Units,
    /// The columns of the terminal that the answer goes to; `None` for a pipe or a file ([`crate::show`]).
    pub terminal: Option<usize>,
    /// Commands that this program knows and cannot carry out yet. The program fills it in; it is no part of
    /// the emitted file. Help marks them.
    pub not_available: BTreeSet<CommandId>,
}

impl CliTree {
    /// The tree of a call whose answer goes to a terminal with so many columns, or to none.
    pub fn with_terminal(self, terminal: Option<usize>) -> CliTree {
        CliTree { terminal, ..self }
    }

    /// The tree of a call whose readable text has these units.
    pub fn with_units(self, units: Units) -> CliTree {
        CliTree { units, ..self }
    }

    /// The tree with the schemas of the manifest it was made from.
    pub fn with_result_schemas(self, manifest: &[u8]) -> Result<CliTree, CliTreeError> {
        let bad = |m: &str| CliTreeError::Parse(format!("result schemas: {m}"));
        let manifest = fid_canon::parse(manifest).map_err(|e| bad(e.code()))?;
        let CValue::Obj(mut top) = manifest else { return Err(bad("the manifest is not an object")) };
        let Some(CValue::Arr(commands)) = top.remove("commands") else { return Err(bad("there are no commands")) };
        let (mut results, mut params, mut refs) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        for command in commands {
            let CValue::Obj(mut c) = command else { return Err(bad("a command is not an object")) };
            let taken = c.remove("params_schema");
            if let (Some(CValue::Str(id)), Some(CValue::Num(major)), Some(schema)) =
                (c.remove("id"), c.remove("major"), c.remove("result_schema"))
            {
                if let Some(taken) = taken {
                    refs.insert(format!("{id}@{major}"), crate::names::refs_of(&taken));
                    params.insert(format!("{id}@{major}"), taken);
                }
                results.insert(format!("{id}@{major}"), schema);
            }
        }
        Ok(CliTree { results: Arc::new(results), params: Arc::new(params), refs: Arc::new(refs), ..self })
    }

    fn missing(&self, major: &CliMajor) -> bool {
        self.not_available.contains(&major.command_id)
    }

    /// Looks up a command by `(domain, verb-object)`.
    pub fn find(&self, domain: &str, verb: &str) -> Option<&CliCommand> {
        self.domains.get(domain)?.iter().find(|c| c.verb() == Some(verb))
    }

    /// Canonical JSON representation.
    pub fn to_value(&self) -> CValue {
        let mut domains = BTreeMap::new();
        for (dom, cmds) in &self.domains {
            domains.insert(dom.clone(), CValue::Arr(cmds.iter().map(CliCommand::to_value).collect()));
        }
        let mut o = BTreeMap::new();
        o.insert("domains".to_string(), CValue::Obj(domains));
        o.insert("manifest_digest".to_string(), CValue::Str(self.manifest_digest.as_str().to_string()));
        o.insert("schema".to_string(), CValue::Str(self.schema.clone()));
        CValue::Obj(o)
    }

    /// Canonical JSON for `fid --help --json` (AC-1).
    pub fn help_json(&self, version: &str) -> Result<Vec<u8>, CliTreeError> {
        let mut commands = Vec::new();
        for cmds in self.domains.values() {
            for cmd in cmds {
                let Some(latest) = cmd.default_major() else {
                    continue;
                };
                let mut entry = BTreeMap::new();
                entry.insert("command_id".to_string(), CValue::Str(cmd.command_id.clone()));
                entry.insert(
                    "majors".to_string(),
                    CValue::Arr(cmd.majors.iter().map(|m| CValue::Num(f64::from(m.major))).collect()),
                );
                entry
                    .insert("path".to_string(), CValue::Arr(cmd.path.iter().map(|s| CValue::Str(s.clone())).collect()));
                entry.insert("side_effect".to_string(), CValue::Str(latest.side_effect.as_str().to_string()));
                entry.insert("summary".to_string(), CValue::Str(latest.summary.clone()));
                if self.not_available.contains(&latest.command_id) {
                    entry.insert("available".to_string(), CValue::Bool(false));
                }
                commands.push(CValue::Obj(entry));
            }
        }
        let mut o = BTreeMap::new();
        o.insert("commands".to_string(), CValue::Arr(commands));
        o.insert(
            "host_subcommands".to_string(),
            CValue::Arr(RESERVED_HOST_SUBCOMMANDS.iter().map(|s| CValue::Str((*s).to_string())).collect()),
        );
        o.insert("manifest_digest".to_string(), CValue::Str(self.manifest_digest.as_str().to_string()));
        o.insert("version".to_string(), CValue::Str(version.to_string()));
        let mut bytes = to_canonical_bytes(&CValue::Obj(o))
            .map_err(|e| CliTreeError::Emit(format!("canonical json failed: {}", e.code())))?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    /// Renders top-level `fid --help` text.
    pub fn render_root_help(&self, version: &str) -> String {
        let mut out = String::new();
        out.push_str(&format!("fid {version}\n"));
        out.push_str(&format!("Manifest: {}\n\n", self.manifest_digest.as_str()));
        out.push_str("USAGE:\n");
        out.push_str("    fid <domain> <command> [--major <N>] [--json] [--si] [--show-ids] [--help]\n");
        out.push_str("    fid <host-subcommand> [args...]\n");
        out.push_str("    fid --version\n");
        out.push_str("    fid --help [--json]\n\n");
        out.push_str(
            "Without --json, lengths, areas and angles that a command declares are shown in mm, mm^2\nand deg, or as the settings units.length (mm, in) and units.angle (deg, rad) of the user\nsay, with 15 digits; a number without a unit is SI. --si shows all of them in SI, with\nevery digit of the stored number. --show-ids adds the IDs to tables. In a pipe, the result is one\nline of JSON.\n\nA length, area or angle that you type needs its unit, such as 0.1mm or 0.1in, whatever the\nsettings say; only 0 may stand alone, also in JSON that you type. In a file, as\nfor --params, a number is in SI.\n\n",
        );
        out.push_str("DOMAINS:\n");
        for (domain, cmds) in &self.domains {
            let missing = cmds.iter().filter(|c| c.default_major().is_some_and(|m| self.missing(m))).count();
            let missing = if missing == 0 { String::new() } else { format!(", {missing} not available yet") };
            out.push_str(&format!("    {domain:<16} {} command(s){missing}\n", cmds.len()));
        }
        out.push_str("\nHOST SUBCOMMANDS:\n");
        for host in RESERVED_HOST_SUBCOMMANDS {
            out.push_str(&format!("    {host}\n"));
        }
        out.push_str("\nEXIT CODES (docs/cli/exit-codes.md):\n");
        for code in crate::ExitCode::ALL {
            out.push_str(&format!("    {}  {:<15} {}\n", code.code(), code.name(), code.meaning()));
        }
        out
    }

    /// Renders `fid <domain> --help` text.
    pub fn render_domain_help(&self, domain: &str) -> Option<String> {
        let cmds = self.domains.get(domain)?;
        let mut out = String::new();
        out.push_str(&format!("fid {domain}\n"));
        out.push_str(&format!("Manifest: {}\n\n", self.manifest_digest.as_str()));
        out.push_str("COMMANDS:\n");
        for cmd in cmds {
            let Some(verb) = cmd.verb() else { continue };
            let Some(latest) = cmd.default_major() else { continue };
            let mark = if self.missing(latest) { "(not available yet) " } else { "" };
            out.push_str(&format!("    {verb:<24} [{}] {mark}{}\n", latest.side_effect.as_str(), latest.summary));
        }
        if let Some(note) = domain_note(domain) {
            out.push_str(&format!("\nNOTE:\n{note}"));
        }
        Some(out)
    }

    /// Renders `fid <domain> <verb-object> [--major <N>] --help` text (REQ-AUTO.CLI.TREE-004, AC-2).
    /// `schema` is the parameter schema of that major in the manifest of this tree. With it the help says
    /// what each parameter means; the tree alone has only their types.
    pub fn render_command_help(&self, cmd: &CliCommand, major: &CliMajor, schema: Option<&CValue>) -> String {
        let mut out = String::new();
        out.push_str(&format!("{}\n", cmd.path.join(" ")));
        out.push_str(&format!("{}\n\n", major.summary));
        if self.missing(major) {
            out.push_str("Not available yet: this version of fid knows the command and cannot carry it out.\n\n");
        }
        out.push_str(&format!("{}\n\n", major.help));
        out.push_str(&format!("Command: {}\n", major.command_id.as_str()));
        out.push_str(&format!("Manifest: {}\n", self.manifest_digest.as_str()));
        out.push_str(&format!("Side-effect class: {}\n", major.side_effect.as_str()));
        out.push_str(&format!("Determinism: {}\n", major.determinism.as_str()));
        out.push_str(&format!("Dry run: {}\n", if major.dry_run { "supported" } else { "unsupported" }));
        let majors_list: Vec<String> = cmd.majors.iter().map(|m| m.major.to_string()).collect();
        out.push_str(&format!(
            "Majors: {} (default: {})\n",
            majors_list.join(", "),
            cmd.default_major().map_or(major.major, |m| m.major)
        ));
        if let Some(schema) = schema {
            out.push_str(&crate::help::params(cmd, major, schema));
            return out;
        }
        out.push_str("\nParameters:\n");
        if major.params.is_empty() {
            out.push_str("    (none)\n");
        }
        major.params.iter().for_each(|p| out.push_str(&crate::help::heading(p)));
        out.push_str(crate::help::unit_note(major, None));
        out
    }

    /// Formats `fid --version` output (REQ-AUTO.CLI.TREE-005).
    pub fn render_version(&self, version: &str) -> String {
        format!("fid {version} (manifest {})", self.manifest_digest.as_str())
    }
}

/// What a person has to know before the commands of a domain are of use to them.
fn domain_note(domain: &str) -> Option<&'static str> {
    match domain {
        "unc" => Some(
            "    The calculations of a version of fid can be relied on once they have been released together\n    \
             with reviewed reference data. In any other version create-model, bind-model, propagate-lpu\n    \
             and propagate-mcm work, so that a budget can be tried out. Everything they give is marked\n    \
             kernel_unreleased: no decision is made with it (NOT_DECIDABLE), and nothing of it can be\n    \
             released. A released version calculates it again. For a decision until then, give a known\n    \
             expanded uncertainty with declare-uncertainty.\n",
        ),
        _ => None,
    }
}

/// Output produced by [`emit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliEmitOutput {
    pub bytes: Vec<u8>,
    pub commands: Vec<CommandId>,
}

/// Errors emitted when building or parsing a [`CliTree`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliTreeError {
    Emit(String),
    Parse(String),
}

impl CliTreeError {
    pub fn code(&self) -> &'static str {
        match self {
            CliTreeError::Emit(_) => "cli_emit_error",
            CliTreeError::Parse(_) => "cli_tree_invalid",
        }
    }
}

impl fmt::Display for CliTreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CliTreeError::Emit(msg) | CliTreeError::Parse(msg) => write!(f, "{}: {msg}", self.code()),
        }
    }
}

impl std::error::Error for CliTreeError {}

/// Builds `cli-tree.json` canonical bytes and covered command IDs from a [`Projection`]
/// (REQ-AUTO.CLI.TREE-001).
pub fn emit(p: &Projection) -> Result<CliEmitOutput, CliTreeError> {
    let (tree, covered) = build(p)?;
    let bytes = to_canonical_bytes(&tree.to_value())
        .map_err(|e| CliTreeError::Emit(format!("canonical json failed: {}", e.code())))?;
    Ok(CliEmitOutput { bytes, commands: covered })
}

/// The [`CliTree`] of a [`Projection`] and the command IDs it covers, as [`emit`] writes them.
/// The completion scripts (`AUTO.CLI.COMP`) are generated from this same tree.
pub fn build(p: &Projection) -> Result<(CliTree, Vec<CommandId>), CliTreeError> {
    let mut grouped: BTreeMap<(String, String), CliCommand> = BTreeMap::new();
    let mut covered: Vec<CommandId> = Vec::with_capacity(p.commands.len());

    for cmd in &p.commands {
        if cmd.cli_path.len() != 3 || cmd.cli_path[0] != "fid" {
            return Err(CliTreeError::Emit(format!(
                "{}: unexpected CLI path {:?}",
                cmd.command_id.as_str(),
                cmd.cli_path
            )));
        }
        let domain = cmd.cli_path[1].clone();
        let verb = cmd.cli_path[2].clone();
        if RESERVED_HOST_SUBCOMMANDS.contains(&domain.as_str()) {
            return Err(CliTreeError::Emit(format!(
                "{}: domain {domain:?} collides with a reserved host subcommand",
                cmd.command_id.as_str()
            )));
        }
        covered.push(cmd.command_id.clone());
        let entry = grouped.entry((domain, verb)).or_insert_with(|| CliCommand {
            path: cmd.cli_path.clone(),
            command_id: cmd.command_id.name().to_string(),
            majors: Vec::new(),
        });
        entry.majors.push(CliMajor {
            major: cmd.major,
            command_id: cmd.command_id.clone(),
            params: cmd.params.iter().map(CliParam::from_spec).collect(),
            summary: cmd.help.title.clone(),
            help: cmd.help.description.clone(),
            side_effect: cmd.side_effect,
            determinism: cmd.determinism,
            dry_run: cmd.dry_run,
            human_only: cmd.human_only,
            lifecycle: cmd.lifecycle.clone(),
            root_config: fid_surface::roots::is_root_config(cmd),
            nested_path_like: cmd.nested_path_like,
        });
    }

    let mut domains: BTreeMap<String, Vec<CliCommand>> = BTreeMap::new();
    for ((domain, _verb), mut cli_cmd) in grouped {
        cli_cmd.majors.sort_by_key(|m| m.major);
        domains.entry(domain).or_default().push(cli_cmd);
    }

    let tree = CliTree {
        schema: TREE_SCHEMA.to_string(),
        manifest_digest: p.manifest_digest,
        domains,
        results: Arc::default(),
        refs: Arc::default(),
        params: Arc::default(),
        units: Units::default(),
        terminal: None,
        not_available: BTreeSet::new(),
    };
    Ok((tree, covered))
}

/// Parses a `cli-tree.json` byte slice into a [`CliTree`] (tolerating `_header`).
pub fn parse_tree(bytes: &[u8]) -> Result<CliTree, CliTreeError> {
    let val = parse_with_limits(bytes, MAX_TREE_BYTES, MAX_TREE_DEPTH)
        .map_err(|e| CliTreeError::Parse(format!("json parse failed: {}", e.code())))?;
    let CValue::Obj(o) = val else {
        return Err(CliTreeError::Parse("cli-tree root must be a JSON object".to_string()));
    };
    let schema = req_str(&o, "schema", "root")?;
    if schema != TREE_SCHEMA {
        return Err(CliTreeError::Parse(format!("unsupported schema {schema:?} (expected {TREE_SCHEMA:?})")));
    }
    let raw_digest = req_str(&o, "manifest_digest", "root")?;
    let manifest_digest = Digest::parse(&raw_digest)
        .map_err(|_| CliTreeError::Parse(format!("invalid manifest_digest {raw_digest:?}")))?;
    let Some(CValue::Obj(raw_domains)) = o.get("domains") else {
        return Err(CliTreeError::Parse("domains must be an object".to_string()));
    };
    let mut domains = BTreeMap::new();
    for (dom, val) in raw_domains {
        let CValue::Arr(items) = val else {
            return Err(CliTreeError::Parse(format!("domains.{dom} must be an array")));
        };
        let mut cmds = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            cmds.push(CliCommand::from_value(item, &format!("domains.{dom}[{i}]"))?);
        }
        domains.insert(dom.clone(), cmds);
    }
    Ok(CliTree {
        schema,
        manifest_digest,
        domains,
        results: Arc::default(),
        refs: Arc::default(),
        params: Arc::default(),
        units: Units::default(),
        terminal: None,
        not_available: BTreeSet::new(),
    })
}

/// Result of resolving CLI arguments against a [`CliTree`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveOutcome {
    /// `fid --version`
    Version,
    /// `fid --help` (with optional `--json`)
    RootHelp { json: bool },
    /// `fid <domain> --help`
    DomainHelp { domain: String },
    /// `fid <domain> <verb-object> [--major <N>] --help`
    CommandHelp { domain: String, verb: String, major: u32 },
    /// Reserved host subcommand (`ctrl`, `mcp`) with remaining arguments.
    HostSubcommand { name: String, rest: Vec<String> },
    /// Resolved registry command invocation (`command_id@major`) and remaining args.
    Invoke { command_id: CommandId, major: u32, json: bool, rest: Vec<String> },
    /// Usage error (exit code 2), optionally with a nearest-match suggestion.
    UsageError { message: String, suggestion: Option<String>, json: bool },
}

/// Resolves CLI argv (excluding `argv[0]`) against `tree` (REQ-AUTO.CLI.TREE-002..005).
pub fn resolve_args(tree: &CliTree, args: &[String]) -> ResolveOutcome {
    let json = args.iter().any(|a| a == "--json");
    match args.first().map(String::as_str) {
        None => return ResolveOutcome::RootHelp { json: false },
        Some("--version" | "-V") => return ResolveOutcome::Version,
        Some("--help" | "-h" | "help") => return ResolveOutcome::RootHelp { json },
        Some(host) if RESERVED_HOST_SUBCOMMANDS.contains(&host) => {
            return ResolveOutcome::HostSubcommand { name: host.to_string(), rest: args[1..].to_vec() };
        }
        Some(flag) if flag.starts_with('-') => {
            if flag == "--json" && args.len() == 2 && matches!(args[1].as_str(), "--help" | "-h") {
                return ResolveOutcome::RootHelp { json: true };
            }
            return ResolveOutcome::UsageError { message: format!("unknown option `{flag}`"), suggestion: None, json };
        }
        Some(_) => {}
    }

    let domain = &args[0];
    if !tree.domains.contains_key(domain.as_str()) {
        let mut candidates: Vec<&str> = tree.domains.keys().map(String::as_str).collect();
        candidates.extend_from_slice(&RESERVED_HOST_SUBCOMMANDS);
        let suggestion = nearest_match(domain, &candidates);
        let message = match &suggestion {
            Some(s) => format!("unknown command `{domain}`; did you mean `{s}`?"),
            None => format!("unknown command `{domain}`; `fid --help` lists the commands"),
        };
        return ResolveOutcome::UsageError { message, suggestion, json };
    }

    if args.len() == 1 || matches!(args[1].as_str(), "--help" | "-h") {
        return ResolveOutcome::DomainHelp { domain: domain.clone() };
    }

    let verb = &args[1];
    let Some(cmd) = tree.find(domain, verb) else {
        let candidates: Vec<&str> = tree
            .domains
            .get(domain.as_str())
            .map_or_else(Vec::new, |list| list.iter().filter_map(CliCommand::verb).collect());
        let suggestion = nearest_match(verb, &candidates);
        let message = match &suggestion {
            Some(s) => format!("unknown command `{domain} {verb}`; did you mean `{s}`?"),
            None => {
                format!("unknown command `{domain} {verb}`; `fid {domain} --help` lists the commands of `{domain}`")
            }
        };
        return ResolveOutcome::UsageError { message, suggestion, json };
    };

    // Parse `--major <N>` and `--help` from remaining args.
    let mut requested_major: Option<u32> = None;
    let mut want_help = false;
    let mut rest = Vec::new();
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => {
                want_help = true;
                i += 1;
            }
            "--major" => {
                let Some(val) = args.get(i + 1) else {
                    return ResolveOutcome::UsageError {
                        message: "`--major` requires an integer argument".to_string(),
                        suggestion: None,
                        json,
                    };
                };
                match val.parse::<u32>() {
                    Ok(n) => {
                        requested_major = Some(n);
                        i += 2;
                    }
                    Err(_) => {
                        return ResolveOutcome::UsageError {
                            message: format!("invalid `--major` value `{val}`"),
                            suggestion: None,
                            json,
                        };
                    }
                }
            }
            s if s.starts_with("--major=") => {
                let val = s.trim_start_matches("--major=");
                match val.parse::<u32>() {
                    Ok(n) => {
                        requested_major = Some(n);
                        i += 1;
                    }
                    Err(_) => {
                        return ResolveOutcome::UsageError {
                            message: format!("invalid `--major` value `{val}`"),
                            suggestion: None,
                            json,
                        };
                    }
                }
            }
            _ => {
                rest.push(args[i].clone());
                i += 1;
            }
        }
    }

    let selected = match requested_major {
        Some(n) => match cmd.major(n) {
            Some(m) => m,
            None => {
                let valid: Vec<String> = cmd.majors.iter().map(|m| m.major.to_string()).collect();
                let named = cmd.majors.iter().any(|m| m.params.iter().any(|p| p.name == "major"));
                let hint = if named { params_only("major") } else { String::new() };
                return ResolveOutcome::UsageError {
                    message: format!("`{domain} {verb}` has no major {n} (available: {}){hint}", valid.join(", ")),
                    suggestion: None,
                    json,
                };
            }
        },
        None => match cmd.default_major() {
            Some(m) => m,
            None => {
                return ResolveOutcome::UsageError {
                    message: format!("`{domain} {verb}` has no available major"),
                    suggestion: None,
                    json,
                };
            }
        },
    };

    if want_help {
        return ResolveOutcome::CommandHelp { domain: domain.clone(), verb: verb.clone(), major: selected.major };
    }

    ResolveOutcome::Invoke { command_id: selected.command_id.clone(), major: selected.major, json, rest }
}

/// Whether every word of `input` may be a misspelled one of `cand`: it differs in one letter, in less than a
/// third of them, or only in their order. `remove` is no misspelled `move`, and a command that does something else
/// must not be offered.
fn is_misspelled(input: &str, cand: &str) -> bool {
    let (a, b): (Vec<&str>, Vec<&str>) = (input.split('-').collect(), cand.split('-').collect());
    let sorted = |word: &str| {
        let mut letters: Vec<char> = word.chars().collect();
        letters.sort_unstable();
        letters
    };
    let near = |(a, b): (&&str, &&str)| {
        let longer = a.chars().count().max(b.chars().count());
        let far = levenshtein(a, b);
        far <= 1 || far * 3 < longer || sorted(a) == sorted(b)
    };
    a.len() != b.len() || a.iter().zip(&b).all(near)
}

/// Returns the nearest candidate within Levenshtein distance `<= MAX_SUGGEST_DISTANCE` (ties
/// broken deterministically by ASCII byte order).
pub fn nearest_match(input: &str, candidates: &[&str]) -> Option<String> {
    if input.len() > 128 {
        return None;
    }
    let mut best: Option<(usize, &str)> = None;
    for &cand in candidates {
        if cand.len() > 128 {
            continue;
        }
        let d = levenshtein(input, cand);
        if d <= MAX_SUGGEST_DISTANCE && is_misspelled(input, cand) {
            let better = match best {
                None => true,
                Some((bd, bc)) => d < bd || (d == bd && cand.as_bytes() < bc.as_bytes()),
            };
            if better {
                best = Some((d, cand));
            }
        }
    }
    best.map(|(_, c)| c.to_string())
}

/// Exact Levenshtein edit distance on Unicode scalar values.
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr: Vec<usize> = vec![0; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

fn opt_str(v: &Option<String>) -> CValue {
    match v {
        Some(s) => CValue::Str(s.clone()),
        None => CValue::Null,
    }
}

fn req_str(o: &BTreeMap<String, CValue>, key: &str, at: &str) -> Result<String, CliTreeError> {
    match o.get(key) {
        Some(CValue::Str(s)) => Ok(s.clone()),
        _ => Err(CliTreeError::Parse(format!("{at}: missing string field {key:?}"))),
    }
}

fn opt_str_val(o: &BTreeMap<String, CValue>, key: &str, at: &str) -> Result<Option<String>, CliTreeError> {
    match o.get(key) {
        None | Some(CValue::Null) => Ok(None),
        Some(CValue::Str(s)) => Ok(Some(s.clone())),
        Some(_) => Err(CliTreeError::Parse(format!("{at}: {key:?} must be string or null"))),
    }
}

fn req_types(o: &BTreeMap<String, CValue>, at: &str) -> Result<JsonTypes, CliTreeError> {
    let names = match o.get("accepts") {
        Some(CValue::Arr(names)) => names.iter().map(|n| if let CValue::Str(n) = n { n.as_str() } else { "" }),
        _ => return Err(CliTreeError::Parse(format!("{at}: accepts must be an array"))),
    };
    JsonTypes::from_names(names).ok_or_else(|| CliTreeError::Parse(format!("{at}: accepts holds an unknown type")))
}

fn req_bool(o: &BTreeMap<String, CValue>, key: &str, at: &str) -> Result<bool, CliTreeError> {
    match o.get(key) {
        Some(CValue::Bool(b)) => Ok(*b),
        _ => Err(CliTreeError::Parse(format!("{at}: missing boolean field {key:?}"))),
    }
}

fn req_u32(o: &BTreeMap<String, CValue>, key: &str, at: &str) -> Result<u32, CliTreeError> {
    match o.get(key) {
        Some(CValue::Num(n)) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n) => Ok(*n as u32),
        _ => Err(CliTreeError::Parse(format!("{at}: missing integer field {key:?}"))),
    }
}
