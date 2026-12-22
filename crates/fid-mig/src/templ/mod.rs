//! Customer forms. A form map is an immutable report-template extension.
//! The host supplies observed UUIDv7 IDs and authenticated identity, never workbook content.
pub mod adopt;
pub mod check;
mod defs;
pub mod fill;
pub mod map;
mod snapshot;
use adopt::Provenance;
pub use defs::command_defs;
use fid_canon::CValue::{self, Arr, Bool, Null, Obj, Str};
use fid_io_reg::{Budget, Principal, RootHandle, RootSet};
use fid_io_res::csv::xlsx;
use fid_project::Uuid;
use fid_report::doc::{TemplateRef, Untrusted};
use fid_report::tmpl::{
    format,
    ver::{MemoryTemplateBackend, SaveSource, TemplateBackend, TemplateEvent},
};
use fid_types::{Digest, PrincipalKind};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub binding: String,
}
impl From<&'static str> for Error {
    fn from(code: &'static str) -> Self {
        Self { code, binding: String::new() }
    }
}
impl From<xlsx::Error> for Error {
    fn from(e: xlsx::Error) -> Self {
        e.code().into()
    }
}
impl From<fid_io_reg::IoError> for Error {
    fn from(e: fid_io_reg::IoError) -> Self {
        e.code().into()
    }
}
pub type Result<T> = std::result::Result<T, Error>;
fn s(x: impl ToString) -> CValue {
    Str(x.to_string())
}
fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    Obj(items.into_iter().map(|(k, v)| (k.into(), v)).collect())
}
fn canonical(v: &CValue) -> Result<Vec<u8>> {
    Ok(fid_canon::to_canonical_bytes(v).map_err(|e| e.code())?)
}
fn digest(bytes: &[u8]) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(bytes).0)
}
fn budget() -> Result<Budget> {
    Ok(Budget::new(Principal::Script, &Default::default())?)
}
fn read(roots: &RootSet, source: &str, max: u64) -> Result<Vec<u8>> {
    // The command bus uses root:id/leaf, IO.REG uses root://id/leaf.
    let translated;
    let source = if source.starts_with("root://") {
        source
    } else {
        let handle = fid_bus::policy::fs::FileHandle::parse(source).map_err(|_| "raw_path_forbidden")?;
        translated = format!("root://{}/{}", handle.root, handle.rel);
        &translated
    };
    RootHandle::parse(source)?;
    let mut bytes = vec![];
    roots
        .resolve_import(Principal::Script, source)?
        .file
        .take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "read_error")?;
    if bytes.len() as u64 > max {
        return Err("limit_exceeded".into());
    }
    Ok(bytes)
}

#[derive(Debug, Clone)]
pub enum Actor {
    Human {
        user: String,
    },
    Agent {
        agent: String,
        session: String,
    },
    /// Neither a person nor an agent.
    Program {
        kind: PrincipalKind,
        name: String,
        session: String,
    },
}
impl Actor {
    /// What the record calls it.
    fn kind(&self) -> PrincipalKind {
        match self {
            Self::Human { .. } => PrincipalKind::Human,
            Self::Agent { .. } => PrincipalKind::Agent,
            Self::Program { kind, .. } => *kind,
        }
    }
    fn name(&self) -> &str {
        match self {
            Self::Human { user: name } | Self::Agent { agent: name, .. } | Self::Program { name, .. } => name,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Branch {
    Working,
    Agent(String),
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub branch: Branch,
    pub template: Uuid,
    pub version: u32,
}
/// Captured by the host at creation and replayed verbatim.
#[derive(Clone, Debug)]
pub struct Observations {
    pub template: Uuid,
    pub page: Uuid,
    pub block: Uuid,
}
#[derive(Clone, Debug)]
pub struct Draft {
    ids: Observations,
    name: String,
    source: String,
    form: map::FormMap,
    provenance: Provenance,
}
impl Draft {
    pub fn form(&self) -> &map::FormMap {
        &self.form
    }
    pub fn provenance(&self) -> &Provenance {
        &self.provenance
    }
    fn template_bytes(&self) -> Result<Vec<u8>> {
        let payload = obj([("form_map", self.form.json.clone()), ("provenance", self.provenance.value())]);
        let block = obj([
            ("id", s(self.ids.block)),
            ("kind", s("mig_formmap")),
            ("kind_version", s(1)),
            ("payload", obj([("untrusted", Bool(true)), ("value", payload)])),
            ("slot", Null),
            ("continuation_block", Null),
            ("repeat_header_rows", s(0)),
        ]);
        let page = obj([("id", s(self.ids.page)), ("blocks", Arr(vec![block]))]);
        let doc = obj([
            ("media_type", s(format::MEDIA_TYPE)),
            ("schema_version", s(format::SCHEMA_VERSION)),
            ("template_id", s(self.ids.template)),
            ("title", obj([("text", s(&self.name)), ("untrusted", Bool(true))])),
            ("locked", Bool(false)),
            ("clearance", Null),
            ("pages", Arr(vec![page])),
        ]);
        let template = format::parse_template(&canonical(&doc)?).map_err(|_| "invalid_template")?;
        Ok(format::serialise(&template).map_err(|_| "invalid_template")?.into_vec())
    }
}
/// The report CAS, branch views and migration journal are mutated only after validation.
#[derive(Clone)]
pub struct Store {
    project: Uuid,
    branches: BTreeMap<Branch, MemoryTemplateBackend>,
    versions: BTreeMap<Version, Draft>,
    journal: Vec<CValue>,
}
impl Store {
    pub fn new(project: Uuid) -> Self {
        Self { project, branches: BTreeMap::new(), versions: BTreeMap::new(), journal: vec![] }
    }
    pub fn journal(&self) -> &[CValue] {
        &self.journal
    }
    pub fn branch(&self, b: &Branch) -> Option<&MemoryTemplateBackend> {
        self.branches.get(b)
    }
    pub fn draft(&self, v: &Version) -> Result<&Draft> {
        self.versions.get(v).ok_or_else(|| "template_not_found".into())
    }
    fn save(&mut self, d: Draft, cmd: &str) -> Result<Version> {
        let branch = match &d.provenance {
            Provenance::Proposed { agent, .. } => Branch::Agent(agent.clone()),
            _ => Branch::Working,
        };
        let bytes = d.template_bytes()?;
        let handle = Untrusted::text(&d.source).map_err(|_| "invalid_source")?;
        let backend = self.branches.entry(branch.clone()).or_insert_with(|| MemoryTemplateBackend::new(self.project));
        let latest = backend
            .template_events()
            .map_err(|_| "template_store_invalid")?
            .iter()
            .rev()
            .map(TemplateEvent::template)
            .find(|r| r.id == d.ids.template);
        let version = latest.map_or(Some(1), |r| r.version.checked_add(1)).ok_or("limit_exceeded")?;
        let template = TemplateRef { id: d.ids.template, version, digest: digest(&bytes), builtin: false };
        let event = obj([
            ("type", s(cmd)),
            ("template", template.to_value()),
            ("form_map_digest", s(d.form.digest.as_str())),
            ("provenance", d.provenance.value()),
            ("source_workbook_sha256", s(d.form.source.as_str())),
        ]);
        backend
            .commit_save(
                bytes,
                latest.map(|r| (r.version, r.digest)),
                TemplateEvent::Save { template, source: SaveSource::File { handle } },
            )
            .map_err(|_| "template_commit_failed")?;
        let key = Version { branch, template: d.ids.template, version };
        self.versions.insert(key.clone(), d);
        self.journal.push(event);
        Ok(key)
    }
}
