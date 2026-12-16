//! `cargo xtask qual evidence assemble`: copies the reports of a release into its evidence bundle
//! and writes the statement to sign (spec node `QUAL.EVID.ASSEMBLE`).
//!
//! The list of members is `release/evidence-members.toml`:
//!
//! ```toml
//! schema = "qual-evidence-members/1"
//!
//! [[member]]
//! kind = "xart_report"                # a kind of `fid_qual::evid::layout`
//! input = "kernel/xart-report.json"   # below --inputs
//! producer = "KRN.MAN.XART"
//! required = true                     # false: the release goes on without it
//! redistribution = "public"           # or "restricted", then with `omission_reason`
//! status = { field = "/gate", pass = "pass", fail = "fail" }   # only "restricted" needs it
//! names = { "/wasm_artifact_sha256" = "kernel_wasm" }
//! ```
//!
//! An input such as `sbom/*.spdx.json` stands for every file in that folder whose name ends so, at
//! least one if required. It is for reports with one file for each download.
//!
//! `names` says which digests a report has to name: the field, and the [`Known`] value of the
//! bundled kernel manifest that it must equal. So a report about another kernel, or with another
//! release of reference data, cannot get into the bundle. Four kinds must name the kernel and two
//! the reference data; a list that leaves this out is refused.
//!
//! Output, in `<out>/evidence/`: [`COMPLETENESS_FILE`] always. When it has no problems also
//! `statement.json` and the members. With a problem there is no statement, so nothing to sign.
//!
//! The tool reads only the list and files below `--inputs`, and uses no network and no clock. The
//! same inputs give the same bytes (D0).

use crate::qual::input::{read, text};
use crate::rel::version::{check_tag, Channel};
use fid_canon::{parse_with_limits, to_canonical_bytes, CValue};
use fid_kci::KernelManifest;
use fid_qual::evid::layout::{self, Member, MemberKind, PassStatus, Statement};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::File;
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use toml::{Table, Value};

/// The schema of the list of members.
pub const MEMBERS_SCHEMA: &str = "qual-evidence-members/1";
/// The schema of [`COMPLETENESS_FILE`].
pub const COMPLETENESS_SCHEMA: &str = "qual-evid-completeness/1";
/// The folder of the bundle below `--out`.
pub const BUNDLE_DIR: &str = "evidence";
/// What is missing or wrong, for the release gate `qual-evid`. It is no member of the bundle.
pub const COMPLETENESS_FILE: &str = "completeness.json";
/// The statement to sign.
pub const STATEMENT_FILE: &str = "statement.json";
/// Deepest nesting of a report.
const MAX_DEPTH: usize = 64;

pub const USAGE: &str = "usage: cargo xtask qual evidence assemble --release <tag> --channel <channel> \
     --commit <sha> --inputs <dir> --members <evidence-members.toml> --out <new dir>";

/// Why the tool could not even check the members.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsmError {
    /// The command line or the list of members is wrong.
    Config(String),
    /// A file could not be read or written.
    Io(String),
}

impl fmt::Display for AsmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AsmError::Config(m) => write!(f, "ASM-CONFIG: {m}"),
            AsmError::Io(m) => write!(f, "ASM-IO: {m}"),
        }
    }
}

fn config<T>(message: impl Into<String>) -> Result<T, AsmError> {
    Err(AsmError::Config(message.into()))
}

fn io(path: &Path) -> impl Fn(std::io::Error) -> AsmError + '_ {
    move |e| AsmError::Io(format!("{}: {e}", path.display()))
}

/// A digest that the bundled kernel manifest fixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Known {
    /// SHA-256 of the manifest itself.
    KernelManifest,
    /// Its `core_digest`.
    KernelCore,
    /// SHA-256 of the one WebAssembly module that it lists.
    KernelWasm,
    /// The suite digest of the frozen release of reference data.
    RdlSuite,
}

impl Known {
    const ALL: [Known; 4] = [Known::KernelManifest, Known::KernelCore, Known::KernelWasm, Known::RdlSuite];

    pub fn name(self) -> &'static str {
        match self {
            Known::KernelManifest => "kernel_manifest",
            Known::KernelCore => "kernel_core",
            Known::KernelWasm => "kernel_wasm",
            Known::RdlSuite => "rdl_suite",
        }
    }

    fn is_kernel(self) -> bool {
        self != Known::RdlSuite
    }

    fn of(self, manifest: &KernelManifest) -> Option<String> {
        match self {
            Known::KernelManifest => Some(manifest.manifest_digest().as_str().to_string()),
            Known::KernelCore => Some(manifest.core_digest().as_str().to_string()),
            Known::KernelWasm => {
                let mut modules = manifest.artifacts().iter().filter(|a| a.role == "wasm");
                let module = modules.next()?;
                modules.next().is_none().then(|| module.sha256.as_str().to_string())
            }
            Known::RdlSuite => Some(manifest.core().reference_suite_digest.as_str().to_string()),
        }
    }
}

/// Where a report says whether it passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusField {
    pub field: String,
    pub pass: String,
    pub fail: String,
}

/// One entry of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberSpec {
    pub kind: MemberKind,
    /// Below `--inputs`, with `/`. The last name may begin with `*`: every file that ends like the rest.
    pub input: String,
    pub required: bool,
    /// Why the file stays out of the public bundle, when it does.
    pub omission_reason: Option<String>,
    pub status: Option<StatusField>,
    /// Field of the report and the digest that it must have.
    pub names: Vec<(String, Known)>,
}

impl MemberSpec {
    /// The path in the bundle: the folder of the kind and the name of the input file.
    pub fn path(&self) -> String {
        self.path_of(self.input.rsplit('/').next().unwrap_or(&self.input))
    }

    fn path_of(&self, file: &str) -> String {
        format!("{}/{file}", self.kind.name())
    }

    /// The files below `root` that this entry stands for, with their paths in the bundle.
    fn files(&self, root: &Path) -> Result<Vec<(String, PathBuf)>, AsmError> {
        let input = root.join(&self.input);
        let Some((folder, ending)) = self.input.split_once('*') else {
            return Ok(real_file(root, &self.input, &input)?.map(|real| (self.path(), real)).into_iter().collect());
        };
        let folder = root.join(folder);
        let entries = match std::fs::read_dir(&folder) {
            Err(e) if is_absent(&e) => return Ok(Vec::new()),
            entries => entries.map_err(io(&folder))?,
        };
        let mut files = BTreeMap::new();
        for entry in entries {
            let path = entry.map_err(io(&folder))?.path();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !name.ends_with(ending) {
                continue;
            }
            if let Some(real) = real_file(root, &name, &path)? {
                files.insert(self.path_of(&name), real);
            }
        }
        Ok(files.into_iter().collect())
    }
}

fn is_absent(e: &std::io::Error) -> bool {
    matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// The place of a file without links, `None` when it is not there. A link could lead out of `root`
/// (REQ-QUAL.EVID.ASSEMBLE-005).
fn real_file(root: &Path, name: &str, path: &Path) -> Result<Option<PathBuf>, AsmError> {
    match path.canonicalize() {
        Ok(real) if !real.starts_with(root) => Err(AsmError::Io(format!("{name}: leads out of --inputs"))),
        Ok(real) if !real.is_file() => Err(AsmError::Io(format!("{name}: is no file"))),
        Ok(real) => Ok(Some(real)),
        Err(e) if is_absent(&e) => Ok(None),
        Err(e) => Err(io(path)(e)),
    }
}

/// What is wrong with a member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemKind {
    Missing,
    Mismatched,
}

impl ProblemKind {
    pub fn name(self) -> &'static str {
        match self {
            ProblemKind::Missing => "missing",
            ProblemKind::Mismatched => "mismatched",
        }
    }
}

/// A member that keeps the release from being signed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub kind: MemberKind,
    /// The path in the bundle.
    pub path: String,
    pub problem: ProblemKind,
    pub detail: String,
}

/// Reads the list of members for a release on `channel`.
pub fn parse_members(bytes: &[u8], channel: Channel) -> Result<Vec<MemberSpec>, AsmError> {
    let Ok(source) = std::str::from_utf8(bytes) else { return config("the list is not UTF-8") };
    let doc: Table = source.parse().or_else(|e: toml::de::Error| config(format!("the list: {}", e.message())))?;
    only(&doc, &["schema", "member"], "the list")?;
    if doc.get("schema").and_then(Value::as_str) != Some(MEMBERS_SCHEMA) {
        return config(format!("the list needs schema = \"{MEMBERS_SCHEMA}\""));
    }
    let Some(Value::Array(entries)) = doc.get("member") else { return config("the list has no [[member]]") };
    let mut specs = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        specs.push(parse_member(entry).or_else(|m| config(format!("member {}: {m}", i + 1)))?);
    }
    let mut inputs = BTreeSet::new();
    if let Some(twice) = specs.iter().find(|s| !inputs.insert(s.input.as_str())) {
        return config(format!("{} is in the list twice", twice.input));
    }
    let manifests: Vec<&MemberSpec> = specs.iter().filter(|s| s.kind == MemberKind::KernelManifest).collect();
    if !matches!(manifests.as_slice(), [one] if !one.input.contains('*')) {
        return config("the list needs exactly one kernel_manifest: the reports are compared with it");
    }
    // REQ-QUAL.EVID.ASSEMBLE-001. A nightly build is no release.
    if channel != Channel::Nightly {
        let lacks = |k: &&MemberKind| !specs.iter().any(|s| s.kind == **k && s.required);
        if let Some(kind) = MemberKind::ALL.iter().find(lacks) {
            return config(format!("channel {} needs a required member of kind {}", channel.name(), kind.name()));
        }
    }
    Ok(specs)
}

fn only(table: &Table, names: &[&str], what: &str) -> Result<(), AsmError> {
    match table.keys().find(|k| !names.contains(&k.as_str())) {
        Some(k) => config(format!("{what} has no field {k:?}")),
        None => Ok(()),
    }
}

fn parse_member(entry: &Value) -> Result<MemberSpec, String> {
    let Value::Table(t) = entry else { return Err("must be a table".into()) };
    let fields = ["kind", "input", "producer", "required", "redistribution", "omission_reason", "status", "names"];
    if let Some(k) = t.keys().find(|k| !fields.contains(&k.as_str())) {
        return Err(format!("there is no field {k:?}"));
    }
    let line = |name: &str| text(t.get(name), layout::MAX_REASON_CHARS).map_err(|m| format!("{name} {m}"));
    let kind = line("kind")?;
    let kind = MemberKind::parse(&kind).ok_or_else(|| format!("{kind:?} is no kind of member"))?;
    let input = line("input")?;
    if input.contains('\\') || !Path::new(&input).components().all(|c| matches!(c, Component::Normal(_))) {
        return Err("input must be a plain path below --inputs".into());
    }
    // `folder/*ending`: nothing between the last `/` and the only `*`, and an ending after it.
    if let Some((folder, ending)) = input.split_once('*') {
        let whole_name = folder.is_empty() || folder.ends_with('/');
        if !whole_name || ending.is_empty() || ending.contains(['*', '/']) {
            return Err("input may have one *, at the start of the last name and with an ending after it".into());
        }
    }
    line("producer")?;
    let Some(Value::Boolean(required)) = t.get("required") else {
        return Err("required must be true or false".into());
    };
    let status = match t.get("status") {
        None => None,
        Some(Value::Table(s)) if s.len() == 3 => {
            let part =
                |name: &str| text(s.get(name), layout::MAX_REASON_CHARS).map_err(|m| format!("status.{name} {m}"));
            let status = StatusField { field: part("field")?, pass: part("pass")?, fail: part("fail")? };
            if !is_field(&status.field) || status.pass == status.fail {
                return Err("status needs a field such as \"/gate\", and two different texts for pass and fail".into());
            }
            Some(status)
        }
        Some(_) => return Err("status must have field, pass and fail".into()),
    };
    let omission_reason = match (line("redistribution")?.as_str(), t.contains_key("omission_reason")) {
        ("public", false) => None,
        ("restricted", true) if status.is_some() => Some(line("omission_reason")?),
        ("public", true) => return Err("a public member has no omission_reason".into()),
        ("restricted", _) => return Err("a restricted member needs omission_reason and status".into()),
        _ => return Err("redistribution must be public or restricted".into()),
    };
    let mut names = Vec::new();
    match t.get("names") {
        None => {}
        Some(Value::Table(list)) => {
            for (field, value) in list {
                let known = Known::ALL.into_iter().find(|k| Some(k.name()) == value.as_str());
                match known {
                    Some(known) if is_field(field) => names.push((field.clone(), known)),
                    _ => return Err(format!("names: {field:?} = {value:?} is no field with a known digest")),
                }
            }
        }
        Some(_) => return Err("names must be a table".into()),
    }
    use MemberKind::{OrsStats, RdlRelease, ReplayCorpus, ValidationReport, XartReport};
    if matches!(kind, ValidationReport | OrsStats | ReplayCorpus | XartReport) && !names.iter().any(|n| n.1.is_kernel())
    {
        return Err(format!(
            "a {} has to name the kernel: names lacks kernel_manifest, kernel_core or kernel_wasm",
            kind.name()
        ));
    }
    if matches!(kind, ValidationReport | RdlRelease) && !names.iter().any(|n| n.1 == Known::RdlSuite) {
        return Err(format!("a {} has to name the reference data: names lacks rdl_suite", kind.name()));
    }
    Ok(MemberSpec { kind, input, required: *required, omission_reason, status, names })
}

/// `/a/b`: the member `b` of the member `a` of a JSON object.
fn is_field(field: &str) -> bool {
    field.strip_prefix('/').is_some_and(|f| f.split('/').all(|name| !name.is_empty()))
}

fn at<'a>(doc: &'a CValue, field: &str) -> Option<&'a str> {
    let mut v = doc;
    for name in field.split('/').skip(1) {
        let CValue::Obj(map) = v else { return None };
        v = map.get(name)?;
    }
    match v {
        CValue::Str(s) => Some(s),
        _ => None,
    }
}

/// The checked members of a release.
#[derive(Debug)]
pub struct Assembly {
    pub problems: Vec<Problem>,
    /// Entries with `required = false` whose file is not there, by their path in the bundle.
    pub left_out: Vec<String>,
    /// The members and the files that they come from. Whole only when there are no problems.
    members: Vec<(Member, PathBuf)>,
}

/// Checks every member of the list below `inputs`.
pub fn check(specs: &[MemberSpec], inputs: &Path) -> Result<Assembly, AsmError> {
    let root = inputs.canonicalize().map_err(io(inputs))?;
    let mut out = Assembly { problems: Vec::new(), left_out: Vec::new(), members: Vec::new() };
    let mut found = Vec::new();
    for spec in specs {
        let files = spec.files(&root)?;
        if files.is_empty() && spec.required {
            out.problem(spec, &spec.path(), ProblemKind::Missing, format!("there is no {}", spec.input));
        } else if files.is_empty() {
            out.left_out.push(spec.path());
        }
        found.extend(files.into_iter().map(|(path, file)| (spec, path, file)));
    }
    let manifest = match found.iter().find(|(s, ..)| s.kind == MemberKind::KernelManifest) {
        None => None,
        Some((spec, path, file)) => match KernelManifest::parse_canonical(&read(file).map_err(AsmError::Io)?) {
            Ok(manifest) => Some(manifest),
            Err(e) => {
                out.problem(spec, path, ProblemKind::Mismatched, format!("no kernel manifest: {e}"));
                None
            }
        },
    };
    for (spec, path, file) in found {
        let (sha256, size) = hash(&file, None)?;
        if size == 0 {
            out.problem(spec, &path, ProblemKind::Mismatched, "the file is empty".into());
        }
        let mut pass_status = None;
        if !spec.names.is_empty() || spec.status.is_some() {
            match parse_with_limits(&read(&file).map_err(AsmError::Io)?, crate::qual::input::MAX_INPUT_BYTES, MAX_DEPTH)
            {
                Err(e) => out.problem(spec, &path, ProblemKind::Mismatched, format!("cannot be read as JSON: {e}")),
                Ok(doc) => {
                    // Without a manifest there is nothing to compare with, and that is a problem already.
                    for (field, known) in &spec.names {
                        if let Some(detail) = manifest.as_ref().and_then(|m| mismatch(&doc, field, *known, m)) {
                            out.problem(spec, &path, ProblemKind::Mismatched, format!("{field}: {detail}"));
                        }
                    }
                    if let Some(s) = &spec.status {
                        pass_status = match at(&doc, &s.field) {
                            Some(v) if v == s.pass => Some(PassStatus::Pass),
                            Some(v) if v == s.fail => Some(PassStatus::Fail),
                            _ => {
                                let detail = format!("{} is neither {:?} nor {:?}", s.field, s.pass, s.fail);
                                out.problem(spec, &path, ProblemKind::Mismatched, detail);
                                None
                            }
                        };
                    }
                }
            }
        }
        let member = Member {
            kind: spec.kind,
            path,
            sha256,
            size,
            published: spec.omission_reason.is_none(),
            pass_status,
            omission_reason: spec.omission_reason.clone(),
        };
        out.members.push((member, file));
    }
    out.problems.sort_by(|a, b| (a.kind.name(), &a.path, &a.detail).cmp(&(b.kind.name(), &b.path, &b.detail)));
    Ok(out)
}

/// What is wrong when `field` of a report does not have the digest of the manifest.
fn mismatch(doc: &CValue, field: &str, known: Known, manifest: &KernelManifest) -> Option<String> {
    let Some(expected) = known.of(manifest) else {
        return Some(format!("the kernel manifest has not exactly one {}", known.name()));
    };
    match at(doc, field) {
        Some(v) if v == expected => None,
        Some(v) => {
            let v: String = v.chars().take(80).collect();
            Some(format!("names {v:?}, but {} of the kernel manifest is {expected}", known.name()))
        }
        None => Some("is not there or no text".into()),
    }
}

impl Assembly {
    fn problem(&mut self, spec: &MemberSpec, path: &str, problem: ProblemKind, detail: String) {
        self.problems.push(Problem { kind: spec.kind, path: path.to_string(), problem, detail });
    }

    /// [`COMPLETENESS_FILE`] for the release `version`.
    fn completeness(&self, version: &str) -> Result<Vec<u8>, AsmError> {
        let s = |t: &str| CValue::Str(t.to_string());
        let obj = |fields: Vec<(&str, CValue)>| {
            CValue::Obj(fields.into_iter().map(|(k, v)| (k.to_string(), v)).collect::<BTreeMap<_, _>>())
        };
        let problems = self.problems.iter().map(|p| {
            obj(vec![
                ("detail", s(&p.detail)),
                ("kind", s(p.kind.name())),
                ("path", s(&p.path)),
                ("problem", s(p.problem.name())),
            ])
        });
        let mut withheld: Vec<&str> =
            self.members.iter().filter(|(m, _)| !m.published).map(|(m, _)| m.path.as_str()).collect();
        withheld.sort_unstable();
        let doc = obj(vec![
            ("problems", CValue::Arr(problems.collect())),
            ("release", s(version)),
            ("restricted", CValue::Arr(withheld.into_iter().map(s).collect())),
            ("schema", s(COMPLETENESS_SCHEMA)),
            ("status", s(if self.problems.is_empty() { "complete" } else { "incomplete" })),
        ]);
        to_canonical_bytes(&doc).or_else(|e| config(format!("{COMPLETENESS_FILE}: {e}")))
    }
}

/// SHA-256 and size of a file, which is also copied to `to`.
fn hash(path: &Path, mut to: Option<&mut File>) -> Result<(String, u64), AsmError> {
    let mut file = File::open(path).map_err(io(path))?;
    let (mut hasher, mut size, mut buffer) = (Sha256::new(), 0_u64, vec![0_u8; 1 << 16]);
    loop {
        let n = file.read(&mut buffer).map_err(io(path))?;
        let Some(part) = buffer.get(..n).filter(|p| !p.is_empty()) else { break };
        hasher.update(part);
        size = size.saturating_add(part.len() as u64);
        if let Some(to) = to.as_deref_mut() {
            to.write_all(part).map_err(io(path))?;
        }
    }
    let hex = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((hex, size))
}

/// Checks the members and writes the bundle to the new folder `out`.
pub fn run(
    tag: &str,
    channel: Channel,
    commit: &str,
    inputs: &Path,
    list: &Path,
    out: &Path,
) -> Result<Assembly, AsmError> {
    let version = check_tag(tag, channel).or_else(|e| config(e.to_string()))?.to_string();
    let layout_channel = layout::Channel::parse(channel.name());
    let layout_channel = layout_channel.map_or_else(|| config("the statement does not know this channel"), Ok)?;
    let specs = parse_members(&read(list).map_err(AsmError::Io)?, channel)?;
    // Files of an earlier run would end up in the bundle.
    match std::fs::read_dir(out).map(|mut d| d.next().is_some()) {
        Ok(false) => {}
        Ok(true) => return config(format!("--out {} is not empty", out.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(io(out)(e)),
    }
    let assembly = check(&specs, inputs)?;
    let completeness = assembly.completeness(&version)?;
    let bundle = out.join(BUNDLE_DIR);
    let write = |name: &str, bytes: &[u8]| {
        let path = bundle.join(name);
        std::fs::write(&path, bytes).map_err(io(&path))
    };
    if assembly.problems.is_empty() {
        let members = assembly.members.iter().map(|(m, _)| m.clone()).collect();
        let statement = Statement::new(&version, layout_channel, commit, members).or_else(|e| config(e.to_string()))?;
        let statement = statement.to_json().or_else(|e| config(e.to_string()))?;
        for (member, source) in assembly.members.iter().filter(|(m, _)| m.published) {
            let dest = bundle.join(&member.path);
            std::fs::create_dir_all(dest.parent().unwrap_or(&bundle)).map_err(io(&dest))?;
            let copied = hash(source, Some(&mut File::create_new(&dest).map_err(io(&dest))?))?;
            if copied != (member.sha256.clone(), member.size) {
                return Err(AsmError::Io(format!("{}: changed while it was read", source.display())));
            }
        }
        write(STATEMENT_FILE, &statement)?;
    } else {
        std::fs::create_dir_all(&bundle).map_err(io(&bundle))?;
    }
    write(COMPLETENESS_FILE, &completeness)?;
    Ok(assembly)
}

/// The command line. Exit 0: the bundle is whole; 1: a member is missing or does not fit; 2: bad
/// usage, a wrong list, or a file that cannot be read or written.
pub fn cli(args: &[String]) -> ExitCode {
    let names = ["--release", "--channel", "--commit", "--inputs", "--members", "--out"];
    let mut given: BTreeMap<&str, &str> = BTreeMap::new();
    let pairs = args.chunks(2).all(|pair| match pair {
        [name, value] if names.contains(&name.as_str()) => given.insert(name, value).is_none(),
        _ => false,
    });
    let value = |name: &str| given.get(name).copied();
    let (true, Some(tag), Some(channel), Some(commit), Some(inputs), Some(list), Some(out)) = (
        pairs,
        value("--release"),
        value("--channel").and_then(Channel::parse),
        value("--commit"),
        value("--inputs"),
        value("--members"),
        value("--out"),
    ) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match run(tag, channel, commit, Path::new(inputs), Path::new(list), Path::new(out)) {
        Ok(assembly) => {
            for path in &assembly.left_out {
                println!("note: {path} is not required and not there");
            }
            for p in &assembly.problems {
                println!("{} {} ({}): {}", p.problem.name(), p.path, p.kind.name(), p.detail);
            }
            if assembly.problems.is_empty() {
                println!("evidence: complete, {} members", assembly.members.len());
                ExitCode::SUCCESS
            } else {
                println!("evidence: incomplete, nothing to sign");
                ExitCode::from(1)
            }
        }
        Err(e) => {
            println!("{e}");
            ExitCode::from(2)
        }
    }
}
