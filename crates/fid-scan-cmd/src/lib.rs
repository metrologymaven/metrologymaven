//! Native adapters. A command is resolved and computed against immutable inputs,
//! then committed with its complete output set and one canonical journal entry.
mod args;
mod around;
mod cloud;
mod compare;
mod cut;
mod decim;
mod earlier;
mod edge;
pub use compare::{behind, SURFACE_BIN};
mod group;
mod help;
mod index;
pub use index::Indexes;
mod label;
pub mod limits;
pub use label::{frame_text, Judged, Label, PointResult};
mod mesh;
mod overlap_view;
mod pair;
mod params;
mod place;
mod point;
pub use overlap_view::ChunkedScan;
mod poly;
mod quantities;
mod recompute;
mod record;
mod refusals;
mod repair;
mod scans;
mod sect;
mod select;
mod thk;
mod told;
pub use told::{Told, AGAINST};
pub mod trace;
pub use args::{cli as parse_flags, Args, Spec};
pub use around::{Allowed, Around, Excluded};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_geo_cmd::{
    derive_id,
    scan_def::{obj, text},
    Derivation,
};
use fid_geo_types::PointCloud;
use fid_registry::{CommandDef, DefError};
pub use fid_scan_cloud::process::normals::Normals;
use fid_types::{CommandId, Digest};
use fid_uuid::Uuid;
pub use place::Displacement;
pub use point::{FieldPlace, Probe, POINT_RESULT};
pub use poly::reconstruct_chunks;
pub use record::Record;
pub use sect::Section;
pub use select::{Region, Rows};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub code: &'static str,
    pub detail: String,
}
impl Error {
    fn new(code: &'static str) -> Self {
        Self { code, detail: refusals::words(code).to_owned() }
    }
    fn with(code: &'static str, detail: String) -> Self {
        Self { code, detail }
    }
}
pub type Result<T> = std::result::Result<T, Error>;
fn bad() -> Error {
    Error::new("scan.cloud.invalid_parameter")
}
/// A refusal of the parameters that says which and why.
fn wrong(why: impl Into<String>) -> Error {
    Error::with("scan.cloud.invalid_parameter", why.into())
}
fn hash(v: &CValue) -> Result<Digest> {
    Ok(Digest::from_bytes(digest_bytes(&to_canonical_bytes(v).map_err(|_| bad())?).0))
}
/// Every command, with the kinds of its parameters.
pub fn specs() -> impl Iterator<Item = &'static Spec> {
    cloud::SPECS
        .iter()
        .chain([&poly::SPEC])
        .chain(mesh::SPECS)
        .chain(compare::SPECS)
        .chain(sect::SPECS)
        .chain(thk::SPECS)
        .chain(label::SPECS)
        .chain(limits::SPECS)
        .chain(cut::SPECS)
        .chain(select::SPECS)
        .chain(decim::SPECS)
        .chain(repair::SPECS)
        .chain(group::SPECS)
        .chain([&scans::SPEC, &pair::SPEC, &edge::SPEC])
}
pub fn command_defs() -> std::result::Result<Vec<CommandDef>, DefError> {
    specs().map(|spec| spec.definition().map(fid_registry::say_units)).collect()
}

/// Immutable evidence retained on a registered cloud version. A merge of versions of one registration
/// keeps it: the marker, whose pose is then that of the first merged version, and the digest of the
/// merged data in both places.
#[derive(Debug, Clone, PartialEq)]
pub struct Registration {
    /// GEO content digest as recorded in the registration report.
    pub input_digest: fid_geo_types::digest::ElementDigest,
    /// Identity of the source version, including any partial normal channel.
    pub source_digest: Digest,
    pub marker: fid_scan_cloud::RegisteredMarker,
    /// What the pair registration said about the pose; `None` for a global one.
    pub fit: Option<PairFit>,
}

impl Registration {
    /// What is known of the pose. A pose that nothing was said about, and one accepted although the solver
    /// had not settled, are in doubt as well.
    pub fn fits(&self) -> Vec<PairFit> {
        let doubt = |code, words: &str| PairFit {
            warnings: vec![code],
            condition_number: None,
            pose_uncertainty_at_least: None,
            weakness: Some(words.into()),
        };
        let unknown = "it is not known how well this registration fixes the pose of the scans";
        let mut out = vec![self.fit.clone().unwrap_or_else(|| doubt("pose_not_known", unknown))];
        if self.marker.status().as_str() != "converged" {
            out.push(doubt("not_converged", "the registration was accepted before it had settled"));
        }
        out
    }
}

/// How well a pair registration fixes the pose.
#[derive(Debug, Clone, PartialEq)]
pub struct PairFit {
    pub warnings: Vec<&'static str>,
    pub condition_number: Option<f64>,
    /// At least so large is the standard deviation in metres of the point that the pose places worst. It is a lower
    /// bound and no uncertainty.
    pub pose_uncertainty_at_least: Option<f64>,
    /// The warning about a weak pose in words, with the direction it is weak in.
    pub weakness: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Cloud {
    pub data: std::sync::Arc<PointCloud>,
    /// Partial channels live beside the dense GEO element because it requires a
    /// unit vector at every row. They are included in the version identity.
    pub sparse: Option<std::sync::Arc<Normals>>,
    pub registration: Option<Registration>,
}
impl Cloud {
    pub fn new(data: PointCloud) -> Self {
        Self { data: data.into(), sparse: None, registration: None }
    }
    pub fn digest(&self) -> Digest {
        let data = self.data_digest();
        let Some(registration) = &self.registration else { return data };
        let mut bytes = b"fid.scan.registered-cloud@1".to_vec();
        bytes.extend(data.to_bytes());
        bytes.extend(registration.input_digest.0);
        bytes.extend(registration.source_digest.to_bytes());
        bytes.extend(registration.marker.group_id());
        bytes.extend(registration.marker.report_digest().to_bytes());
        Digest::from_bytes(digest_bytes(&bytes).0)
    }
    fn data_digest(&self) -> Digest {
        let base = fid_geo_types::digest_point_cloud(&self.data);
        let Some(normals) = &self.sparse else { return base.into() };
        let mut bytes = b"fid.scan.sparse-normals@1".to_vec();
        bytes.extend(base.0);
        for n in &normals.vectors {
            bytes.push(u8::from(n.is_some()));
            if let Some(v) = n {
                for &x in v {
                    bytes.extend(x.to_le_bytes());
                }
            }
        }
        Digest::from_bytes(digest_bytes(&bytes).0)
    }
}

#[derive(Clone, Debug)]
pub enum Element {
    Cad {
        body: Box<fid_geo_cad::Body>,
        frame: fid_geo_types::FrameRef,
    },
    Alignment {
        from: fid_geo_types::FrameRef,
        to: fid_geo_types::FrameRef,
        pose: fid_geo_frame::Rigid,
    },
    Field {
        actual: Uuid,
        field: Box<fid_scan_cmp::DeviationField>,
    },
    Cloud(Box<Cloud>),
    Mesh(Box<fid_geo_types::Mesh>),
    DerivedMesh(Box<fid_scan_mesh::MeshOpOutput>),
    Section(Box<Section>),
    SectionComparison {
        section: Uuid,
        comparison: Box<fid_scan_sect::whisk::SectionComparison>,
    },
    Slice(Box<fid_scan_sect::slice::SliceElement>),
    Thickness {
        source: Uuid,
        field: Box<fid_scan_thk::ThicknessField>,
    },
    Record(Box<Record>),
    /// A selection made by a command.
    Region(Box<Region>),
}
impl Element {
    fn same_output(&self, output: &Self, digest: Digest) -> bool {
        // Version digests omit some provenance, including the field's owner,
        // each member's pose in a registration and mesh operation history.
        let same_metadata = match (self, output) {
            (Self::Field { actual: a, .. }, Self::Field { actual: b, .. }) => a == b,
            (Self::Cloud(a), Self::Cloud(b)) => a.registration == b.registration && a.sparse == b.sparse,
            (Self::DerivedMesh(a), Self::DerivedMesh(b)) => a.record_digest() == b.record_digest(),
            (Self::Mesh(_), Self::Mesh(_))
            | (Self::Section(_), Self::Section(_))
            | (Self::Slice(_), Self::Slice(_))
            | (Self::Record(_), Self::Record(_))
            | (Self::Region(_), Self::Region(_)) => true,
            (Self::Thickness { source: a, .. }, Self::Thickness { source: b, .. }) => a == b,
            (Self::SectionComparison { section: a, .. }, Self::SectionComparison { section: b, .. }) => a == b,
            _ => false,
        };
        same_metadata && self.digest() == digest
    }

    pub fn digest(&self) -> Digest {
        match self {
            Self::Cloud(c) => c.digest(),
            Self::Cad { body, .. } => fid_geo_cad::body_digest(body),
            Self::Alignment { from, to, pose } => compare::alignment_digest(*from, *to, *pose),
            Self::Field { field, .. } => field.digest(),
            Self::DerivedMesh(m) => m.output_digest(),
            Self::Mesh(m) => fid_geo_types::digest_mesh(m).into(),
            Self::Section(s) => s.digest(),
            Self::SectionComparison { comparison, .. } => comparison.digest(),
            Self::Slice(s) => s.digest(),
            Self::Thickness { field, .. } => field.digest(),
            Self::Record(r) => r.digest(),
            Self::Region(r) => r.identity(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct JournalEntry {
    pub command: CommandId,
    pub params: CValue,
    pub inputs: Vec<(Uuid, Digest)>,
    pub outputs: Vec<(Uuid, Digest)>,
    pub result_digest: Digest,
}
#[derive(Clone, Debug)]
pub struct Selection {
    pub target: Uuid,
    pub digest: Digest,
    pub mask: Vec<bool>,
}

/// Asked by long commands now and then; by default nothing cancels.
#[derive(Clone, Default)]
pub struct Cancel(Option<std::sync::Arc<dyn Fn() -> bool + Send + Sync>>);
impl Cancel {
    pub fn when(asked: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Some(std::sync::Arc::new(asked)))
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.as_ref().is_some_and(|f| f())
    }
}

#[derive(Clone)]
pub struct Project {
    pub namespace: Uuid,
    pub elements: BTreeMap<Uuid, Element>,
    pub selections: BTreeMap<Uuid, Selection>,
    pub journal: Vec<JournalEntry>,
    /// Outputs of the journal that somebody deleted ([`Project::forget`]): a repeat makes them again.
    pub forgotten: BTreeSet<Uuid>,
    pub cancel: Cancel,
    /// Worker threads of the thickness methods, 1 to 256; the results do not depend on it.
    pub threads: usize,
    /// What a command did to the shape of measured points, by the cloud or mesh it made.
    pub effects: BTreeMap<Uuid, Effect>,
    /// Where elements that no scan command made come from, as `imported from part.3mf`. The host fills it in.
    pub origins: BTreeMap<Uuid, String>,
    /// Elements that hold the data of others and that no scan command made: a cloud stored in another way,
    /// or a file that this project wrote and read again. They keep the history of those others. The host
    /// fills it in.
    pub copies: BTreeMap<Uuid, Vec<Uuid>>,
    pub indexes: Indexes,
    /// Whether a statement about a place says how large a defect could be missed. Off: two readers found cases in
    /// which the size was too small (D-130).
    pub sizes: bool,
    /// The limits of comparisons, by the ID of the comparison.
    pub limits: BTreeMap<Uuid, limits::Band>,
}

/// What meshing a cloud, or taking points out of it, did to the shape.
#[derive(Debug, Clone)]
pub struct Effect {
    pub change: fid_scan_mesh::ShapeChange,
    /// The largest distance in metres of a removed point from the nearest one that was kept.
    pub removed_distance: f64,
    /// The displacement by triangle.
    pub shifts: std::sync::Arc<[fid_scan_mesh::Shift]>,
}
struct Pending {
    inputs: Vec<Uuid>,
    outputs: Vec<Element>,
    report: CValue,
    /// Only when points were meshed or removed.
    effect: Option<Effect>,
}

impl Project {
    /// Takes a deleted element out; returns it. Its limits go with it, also where it was not loaded.
    pub fn forget(&mut self, id: Uuid) -> Option<Element> {
        self.limits.remove(&id);
        let element = self.elements.remove(&id)?;
        self.forgotten.insert(id);
        Some(element)
    }

    pub fn cloud(&self, id: Uuid) -> Result<&Cloud> {
        match self.elements.get(&id) {
            Some(Element::Cloud(c)) => Ok(c),
            _ => Err(Error::new("scan.cloud.not_found")),
        }
    }
    fn selection(&self, args: &Args, key: &str, id: Uuid, stale: &'static str, rows: Rows) -> Result<Option<&[bool]>> {
        if !args.has(key) {
            return Ok(None);
        }
        let chosen = args.id(key)?;
        let (target, digest, mask) = self
            .chosen(chosen, rows)
            .ok_or_else(|| Error::with("geo.selection.not_found", format!("there is no selection {chosen}")))?;
        if target != id || self.elements.get(&id).is_none_or(|v| v.digest() != digest) {
            return Err(Error::new(stale));
        }
        Ok(Some(mask))
    }
    pub fn invoke_cli(&mut self, group: &str, sub: &str, flags: &[&str]) -> Result<CValue> {
        let name = format!("{group}.{}", sub.replace('-', "_"));
        let spec = specs().find(|s| s.id == name).ok_or_else(bad)?;
        self.execute(spec, args::cli(spec, flags)?)
    }
    pub fn invoke_mcp(&mut self, tool: &str, raw: &[u8]) -> Result<CValue> {
        let spec = specs().find(|s| s.id.replace('.', "_") == tool).ok_or_else(bad)?;
        let params = fid_canon::parse_with_limits(raw, 65536, 6).map_err(|_| bad())?;
        self.execute(spec, params)
    }
    pub fn replay(&mut self, entry: &JournalEntry) -> Result<()> {
        let spec = specs().find(|s| s.id == entry.command.name()).ok_or_else(bad)?;
        let mut trial = self.clone();
        trial.execute(spec, entry.params.clone())?;
        if trial.journal.last() != Some(entry) {
            return Err(Error::new("scan.replay_mismatch"));
        }
        *self = trial;
        Ok(())
    }
    fn execute(&mut self, spec: &Spec, params: CValue) -> Result<CValue> {
        let a = Args::new(spec, &params)?;
        if limits::SPECS.iter().any(|s| s.id == spec.id) {
            return self.run_limits(spec.id, &a);
        }
        if let (true, (rest, Some(CValue::Obj(limits)))) = (limits::takes(spec.id), limits::split(&params)) {
            // Refused before anything is measured.
            limits::given(&a)?;
            let mut result = self.execute(spec, rest)?;
            return self.limit_result(&mut result, limits).map(|_| result);
        }
        let pending = self.compute(spec, &a, None)?;
        self.publish(spec, params, pending)
    }
    /// Resolves and computes a command without changing the project. `stream` replaces the points of
    /// the cloud a comparison reads.
    fn compute(&self, spec: &Spec, a: &Args, stream: Option<&mut dyn fid_geo_types::PointSource>) -> Result<Pending> {
        if spec.id == poly::SPEC.id {
            poly::run(self, a, None)
        } else if spec.id.starts_with("compare.section_") {
            sect::run(self, spec.id, a, stream)
        } else if spec.id.starts_with("compare.thickness_") {
            thk::run(self, spec.id, a, stream)
        } else if spec.id.starts_with("compare.extreme_") || spec.id.starts_with("compare.point_") {
            label::run(self, spec.id, a)
        } else if spec.id == edge::SPEC.id {
            edge::run(self, a)
        } else if spec.id.starts_with("compare.") {
            compare::run(self, spec.id, a, stream)
        } else if cut::SPECS.iter().any(|s| s.id == spec.id) {
            cut::run(self, spec.id, a)
        } else if select::SPECS.iter().any(|s| s.id == spec.id) {
            select::run(self, spec.id, a)
        } else if decim::SPECS.iter().any(|s| s.id == spec.id) {
            decim::run(self, spec.id, a)
        } else if repair::SPECS.iter().any(|s| s.id == spec.id) {
            repair::run(self, spec.id, a)
        } else if group::SPECS.iter().any(|s| s.id == spec.id) {
            group::run(self, spec.id, a)
        } else if spec.id == scans::SPEC.id {
            scans::run(self, a)
        } else if spec.id == pair::SPEC.id {
            pair::run(self, a)
        } else if spec.id.starts_with("mesh.") {
            mesh::run(self, spec.id, a)
        } else {
            cloud::run(self, spec.id, a, None)
        }
    }
    fn publish(&mut self, spec: &Spec, params: CValue, mut pending: Pending) -> Result<CValue> {
        self.name_changed(spec, &mut pending);
        if pending.outputs.is_empty() {
            // A read returns its answer; a write that made nothing says so.
            if spec.reads() {
                return Ok(pending.report);
            }
            return Ok(obj([("outputs", CValue::Arr(Vec::new())), ("report", pending.report)]));
        }
        let inputs = pending
            .inputs
            .iter()
            .map(|id| {
                if let Some(el) = self.elements.get(id) {
                    return Ok((*id, el.digest()));
                }
                let sel = self.selections.get(id).ok_or_else(bad)?;
                let mut bytes = sel.digest.to_bytes().to_vec();
                bytes.extend(sel.mask.iter().copied().map(u8::from));
                Ok((*id, Digest::from_bytes(digest_bytes(&bytes).0)))
            })
            .collect::<Result<Vec<_>>>()?;
        let command = CommandId::parse(&format!("{}@1", spec.id)).map_err(|_| bad())?;
        let mut outputs = Vec::new();
        let params_hash = hash(&params)?;
        for (i, out) in pending.outputs.iter().enumerate() {
            let id = derive_id(
                self.namespace,
                &Derivation {
                    command: command.clone(),
                    params: params_hash,
                    output: format!("scan_{i}"),
                    inputs: inputs.clone(),
                },
            )
            .map_err(|_| bad())?;
            if self.selections.contains_key(&id) {
                return Err(Error::new("scan.id_collision"));
            }
            let d = out.digest();
            outputs.push((id, d));
        }
        let answer = |outputs: &[(Uuid, Digest)], report: CValue| {
            let row =
                |(id, d): &(Uuid, Digest)| obj([("element", text(&id.to_string())), ("digest", text(d.as_str()))]);
            obj([("outputs", CValue::Arr(outputs.iter().map(row).collect())), ("report", report)])
        };
        let mut result = answer(&outputs, pending.report.clone());
        let result_digest = hash(&result)?;
        let mut entry = JournalEntry { command, params, inputs, outputs, result_digest };
        // A repeat of the same derivation names the same immutable elements.
        // Only reuse a complete, journalled output set. Never replace an import
        // or silently repair a missing or modified member of a previous set.
        let occupied = entry.outputs.iter().any(|(id, _)| self.elements.contains_key(id));
        let prior =
            self.journal.iter().rev().find(|old| {
                old.outputs.iter().any(|(id, _)| entry.outputs.iter().any(|(candidate, _)| candidate == id))
            });
        if occupied || prior.is_some() {
            let stands = prior.and_then(|prior| self.repeated(prior, &entry, &pending.outputs));
            entry = stands.ok_or_else(|| Error::new("scan.id_collision"))?;
            result = answer(&entry.outputs, pending.report);
        }
        for ((id, _), el) in entry.outputs.iter().zip(pending.outputs) {
            self.forgotten.remove(id);
            if let std::collections::btree_map::Entry::Vacant(new) = self.elements.entry(*id) {
                new.insert(el);
                if let Some(effect) = &pending.effect {
                    self.effects.insert(*id, effect.clone());
                }
            }
        }
        self.journal.push(entry);
        Ok(result)
    }
}

impl Default for Project {
    fn default() -> Self {
        Self {
            namespace: Uuid::NIL,
            elements: BTreeMap::new(),
            selections: BTreeMap::new(),
            journal: Vec::new(),
            forgotten: BTreeSet::new(),
            cancel: Cancel::default(),
            threads: 1,
            effects: BTreeMap::new(),
            origins: BTreeMap::new(),
            copies: BTreeMap::new(),
            indexes: Indexes::default(),
            sizes: false,
            limits: BTreeMap::new(),
        }
    }
}

/// Shared authored length and angle parsing for display-only counterparts.
pub use args::quantity as cli_quantity;
