//! STEP B-rep topology to GEO CAD bodies (spec node `IO.CAD.STEP.BREP`).
//!
//! [`build_brep`] turns the topology of a parsed file into one [`Body`] per
//! `manifold_solid_brep`, `brep_with_voids` and `shell_based_surface_model`, and one per
//! `open_shell` nothing else uses. It builds and reports; it never heals:
//!
//! - **Imported IDs.** Every face, edge, vertex, loop and oriented edge keeps its entity
//!   number, in decimal, as its imported ID. GEO shells take derived IDs only, so a shell's
//!   entity number is in [`StepBody::shells`], by shell position. The `name` attributes are in
//!   [`BrepBuild::names`] as untrusted text, by entity number.
//! - **Omitted faces.** A face that cannot be represented is left out, listed in
//!   [`BrepBuild::omitted`] with its cause, and its body is in [`BrepBuild::incomplete`].
//! - **Defects.** [`validate`] runs on every body at the length uncertainty its context
//!   declares ([`DEFAULT_VALID_TOL_M`] without one); defects and checks that could not be made
//!   are listed by entity number. Nothing is changed because of them.
//!
//! # Orientation (pinned)
//!
//! GEO edges run along their curve. An `edge_curve` whose `same_sense` is false (or whose curve
//! is a `trimmed_curve` against its basis) runs the other way, so its GEO edge goes from the
//! second vertex to the first and every use of it flips. A bound whose `orientation` is false is
//! walked backwards with every use flipped. A face whose `same_sense` is false is a `Reversed`
//! face. An `oriented_closed_shell`, `oriented_open_shell` or `oriented_face` that is false flips
//! the face and walks its loops backwards, which keeps the material on the same side of them.
//!
//! # What a GEO body cannot hold
//!
//! The GEO builder refuses loops that do not close through shared vertices, and edges used
//! other than at most twice in opposite directions within one shell. Such files are common, so:
//!
//! - a face with a loop whose consecutive edges do not share a vertex is omitted with cause
//!   `open_loop`, and the gap is listed as an `open_loop` defect. (A loop that shares its
//!   vertices but whose *curves* miss each other is kept, and [`validate`] reports it.)
//! - an edge that breaks the pairing rule is held once per use, on the same curve and
//!   vertices; the first keeps the entity number. It is listed as `non_manifold_edge` or
//!   `inconsistent_orientation`.
//! - a shell is declared closed only when it is a `closed_shell` with all of its faces and
//!   every edge is paired in it; an unpaired edge of a complete `closed_shell` is listed as a
//!   `dangling_edge`.
//! - a `vertex_loop` bounds no area and has no edge: it is not kept (the apex of a cone, or a
//!   whole sphere, whose face then has no loop).
//!
//! # Trimming
//!
//! A pcurve is attached when the file gives exactly one for the edge on the face's surface,
//! in parameters GEO can evaluate at the edge's own parameter; otherwise the coedge has none
//! and GEO derives the trimming curve from the edge curve. The two pcurves of a `seam_curve`
//! are never attached: which use each belongs to is a convention this reader has not verified.
//!
//! # Determinism (D0)
//!
//! Bodies in ascending entity number, everything below in file order, B-trees only.

mod edge;
mod style;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use fid_geo_cad::topo::{
    validate, Body, BodyBuilder, Curve2 as TopoCurve2, Defect as GeoDefect, Frame, Sense, SurfaceDef, SurfaceParams,
    TopoBuildError, TopologyId, DEFAULT_VALID_TOL_M,
};
use fid_geo_nurbs::{AnalyticSurface, NurbsSurface, Placement};
use fid_io_reg::UntrustedText;
use fid_uuid::{uuid_v5, Uuid};

use crate::geom::read::{arg, arity, boolean, get, list, reference, references};
use crate::geom::{map_geometry, Approx, Fail, GeomError, GeomMap, GeomOptions, GeomWarning, Skipped, SurfaceRef};
use crate::{P21File, Param, StepHeaderInfo};

use edge::{Bend, EdgeRec};

/// Namespace of the body IDs: a body's ID is the UUIDv5 of the source digest and its entity
/// number (big-endian), so the same bytes always give the same bodies.
pub const BODY_NAMESPACE: Uuid =
    Uuid::from_bytes([0x6d, 0x0b, 0x2f, 0x0e, 0x5a, 0x53, 0x5c, 0x1f, 0x9c, 0x0e, 0x37, 0x51, 0x8e, 0x5d, 0x21, 0xb4]);

/// Most defects kept per body.
pub const DEFAULT_MAX_DEFECTS: u64 = 10_000;

/// Caller choices.
#[derive(Debug, Clone, PartialEq)]
pub struct BrepOptions {
    /// SHA-256 of the source bytes; the body IDs are derived from it.
    pub source: [u8; 32],
    /// Validation tolerance, metres; `None` takes each context's declared uncertainty.
    pub tol_m: Option<f64>,
    /// Most defects kept per body.
    pub max_defects: u64,
    /// Options of the geometry mapping.
    pub geom: GeomOptions,
}

impl BrepOptions {
    /// The defaults for a source with this digest.
    pub fn new(source: [u8; 32]) -> BrepOptions {
        BrepOptions { source, tol_m: None, max_defects: DEFAULT_MAX_DEFECTS, geom: GeomOptions::default() }
    }
}

/// Why nothing was built.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BrepError {
    /// A topology entity has the wrong parameters or refers to something it cannot use.
    Malformed { at: u64, what: &'static str },
    /// An option is out of range.
    BadOption { name: &'static str },
}

impl BrepError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            BrepError::Malformed { .. } => "malformed",
            BrepError::BadOption { .. } => "bad_option",
        }
    }
}

impl fmt::Display for BrepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BrepError::Malformed { at, what } => write!(f, "malformed: #{at}: {what}"),
            BrepError::BadOption { name } => write!(f, "bad_option: {name}"),
        }
    }
}

impl std::error::Error for BrepError {}

impl From<GeomError> for BrepError {
    fn from(e: GeomError) -> Self {
        match e {
            GeomError::BadOption { name } => BrepError::BadOption { name },
        }
    }
}

impl From<Fail> for BrepError {
    fn from(e: Fail) -> Self {
        match e {
            Fail::Malformed { at, what } => BrepError::Malformed { at, what },
            Fail::Dangling { to } => BrepError::Malformed { at: to, what: "undefined_entity" },
            Fail::Unsupported { at } | Fail::Nurbs { at, .. } | Fail::Geo { at, .. } => {
                BrepError::Malformed { at, what: "unexpected_entity_type" }
            }
            Fail::NonFinite | Fail::DegenerateNormal | Fail::ApproxBudget | Fail::Fit | Fail::BadDomain => {
                BrepError::Malformed { at: 0, what: "geometry" }
            }
        }
    }
}

/// Why a face was omitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cause {
    /// `IO.CAD.STEP.GEOM` skipped the surface, curve or point `at`.
    GeometrySkipped { at: u64 },
    /// The surface `at` is an approximation over a guessed parameter box.
    SurfaceDomainUnknown { at: u64 },
    /// The loop or edge `at` is of a type this reader does not build (a `poly_loop`, ...).
    UnsupportedTopology { at: u64 },
    /// The vertices of the edge `at` do not bound an increasing range of its curve.
    EdgeRange { at: u64 },
    /// Consecutive edges of the loop `at` do not share a vertex.
    OpenLoop { at: u64 },
}

impl Cause {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            Cause::GeometrySkipped { .. } => "geometry_skipped",
            Cause::SurfaceDomainUnknown { .. } => "surface_domain_unknown",
            Cause::UnsupportedTopology { .. } => "unsupported_topology",
            Cause::EdgeRange { .. } => "edge_range",
            Cause::OpenLoop { .. } => "open_loop",
        }
    }

    /// The entity that causes it.
    pub fn entity(&self) -> u64 {
        match *self {
            Cause::GeometrySkipped { at }
            | Cause::SurfaceDomainUnknown { at }
            | Cause::UnsupportedTopology { at }
            | Cause::EdgeRange { at }
            | Cause::OpenLoop { at } => at,
        }
    }
}

/// A face that is not in its body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Omitted {
    /// The body's entity number.
    pub body: u64,
    /// The face's entity number.
    pub face: u64,
    /// Why.
    pub cause: Cause,
}

/// A body-like entity that gave no body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unbuilt {
    /// Its entity number.
    pub entity: u64,
    /// Its type.
    pub type_name: String,
    /// `no_faces` (every face was omitted), `unsupported_body`, or the GEO builder's code.
    pub reason: &'static str,
}

/// A defect of a built body, by entity number.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Defect {
    /// The body's entity number.
    pub body: u64,
    /// Stable code, for example `open_loop`.
    pub code: &'static str,
    /// The entity it concerns; `None` for one without an entity number.
    pub entity: Option<u64>,
    /// The face, for an edge off its surface.
    pub face: Option<u64>,
    /// The measured value: metres, or a count of uses.
    pub value: Option<f64>,
}

/// A check [`validate`] could not make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unchecked {
    /// The body's entity number.
    pub body: u64,
    /// The defect code the check would report.
    pub check: &'static str,
    /// The entity it could not be made on.
    pub entity: Option<u64>,
    /// GEO's reason code.
    pub reason: &'static str,
}

/// Colour and layer of a face: untrusted metadata, never an identifier.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FaceMeta {
    /// RGB, each 0 to 1.
    pub colour: Option<[f64; 3]>,
    /// The layer's name.
    pub layer: Option<UntrustedText>,
}

/// One built body.
#[derive(Debug, Clone, PartialEq)]
pub struct StepBody {
    /// The entity number of the solid, surface model or free shell.
    pub entity: u64,
    /// The body.
    pub body: Body,
    /// Entity number of each shell, by shell position.
    pub shells: Vec<u64>,
    /// The tolerance it was validated with, metres.
    pub tolerance_m: f64,
}

/// The result of [`build_brep`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BrepBuild {
    /// The bodies, by ascending entity number.
    pub bodies: Vec<StepBody>,
    /// Entity numbers of the bodies with an omitted face.
    pub incomplete: BTreeSet<u64>,
    /// The omitted faces.
    pub omitted: Vec<Omitted>,
    /// Body-like entities that gave no body.
    pub unbuilt: Vec<Unbuilt>,
    /// The defects.
    pub defects: Vec<Defect>,
    /// Defects beyond [`BrepOptions::max_defects`].
    pub defects_truncated: u64,
    /// The checks that could not be made.
    pub unchecked: Vec<Unchecked>,
    /// Colour and layer by face entity number.
    pub metadata: BTreeMap<u64, FaceMeta>,
    /// Non-empty names by entity number.
    pub names: BTreeMap<u64, UntrustedText>,
    /// Coedges with an attached pcurve.
    pub pcurves_attached: u64,
    /// Geometry `IO.CAD.STEP.GEOM` skipped.
    pub skipped: Vec<Skipped>,
    /// Geometry `IO.CAD.STEP.GEOM` approximated, by surface entity number.
    pub approximations: BTreeMap<u64, Approx>,
    /// Geometry warnings.
    pub warnings: Vec<GeomWarning>,
}

impl BrepBuild {
    /// The body built from this entity.
    pub fn body(&self, entity: u64) -> Option<&StepBody> {
        self.bodies.binary_search_by_key(&entity, |b| b.entity).ok().and_then(|i| self.bodies.get(i))
    }
}

/// Builds every body of `file`; `header` is its resolved header.
pub fn build_brep(file: &P21File, header: &StepHeaderInfo, opts: &BrepOptions) -> Result<BrepBuild, BrepError> {
    if opts.tol_m.is_some_and(|t| !(t.is_finite() && t > 0.0)) {
        return Err(BrepError::BadOption { name: "tol_m" });
    }
    let geom = map_geometry(file, header, &opts.geom)?;
    let skipped = geom.skipped.iter().map(|s| s.entity).collect();
    let mut walk = Walk { file, geom: &geom, skipped, angle: angle_factor(header), edges: BTreeMap::new() };
    let mut out = BrepBuild::default();
    let contexts = item_contexts(file, header);
    let mut roots: BTreeMap<u64, Vec<(u64, bool)>> = BTreeMap::new();
    let mut used: BTreeSet<u64> = BTreeSet::new();
    for (&n, inst) in &file.data {
        let [(name, p)] = inst.parts.as_slice() else { continue };
        let shells = match name.as_str() {
            "MANIFOLD_SOLID_BREP" => {
                arity(p, 2, n)?;
                vec![reference(arg(p, 1, n)?, n)?]
            }
            "BREP_WITH_VOIDS" => {
                arity(p, 3, n)?;
                let mut s = vec![reference(arg(p, 1, n)?, n)?];
                s.extend(references(arg(p, 2, n)?, n)?);
                s
            }
            "SHELL_BASED_SURFACE_MODEL" => {
                arity(p, 2, n)?;
                references(arg(p, 1, n)?, n)?
            }
            "FACETED_BREP"
            | "FACE_BASED_SURFACE_MODEL"
            | "GEOMETRIC_CURVE_SET"
            | "GEOMETRIC_SET"
            | "CSG_SOLID"
            | "SWEPT_FACE_SOLID"
            | "EXTRUDED_FACE_SOLID"
            | "REVOLVED_FACE_SOLID"
            | "TESSELLATED_SOLID"
            | "TESSELLATED_SHELL" => {
                out.unbuilt.push(Unbuilt {
                    entity: n,
                    type_name: name.as_str().to_string(),
                    reason: "unsupported_body",
                });
                continue;
            }
            _ => continue,
        };
        let mut oriented = Vec::with_capacity(shells.len());
        for s in shells {
            let (shell, forward) = walk.oriented_shell(s)?;
            used.insert(shell);
            oriented.push((shell, forward));
        }
        roots.insert(n, oriented);
    }
    for (&n, inst) in &file.data {
        if let [(name, _)] = inst.parts.as_slice() {
            if name.as_str() == "OPEN_SHELL" && !used.contains(&n) {
                roots.insert(n, vec![(n, true)]);
            }
        }
    }
    for (&n, shells) in &roots {
        let tol = opts.tol_m.or_else(|| contexts.tolerance(n)).unwrap_or(DEFAULT_VALID_TOL_M);
        walk.body(n, shells, tol, opts, &mut out)?;
    }
    style::attach(file, &roots, &mut out)?;
    out.skipped = geom.skipped.clone();
    out.approximations = geom.approximations.clone();
    out.warnings = geom.warnings.clone();
    Ok(out)
}

// ------------------------------------------------------------------ contexts

/// The plane-angle factor, when every context has the same one.
fn angle_factor(header: &StepHeaderInfo) -> Option<f64> {
    let mut found: Option<f64> = None;
    for c in header.contexts.values() {
        let f = c.angle.map_or(1.0, |a| a.factor_rad());
        match found {
            None => found = Some(f),
            Some(g) if g.to_bits() == f.to_bits() => {}
            Some(_) => return None,
        }
    }
    found
}

/// The declared uncertainty of the representation each entity is an item of.
struct ItemContexts {
    items: BTreeMap<u64, u64>,
    tolerance: BTreeMap<u64, f64>,
}

impl ItemContexts {
    fn tolerance(&self, body: u64) -> Option<f64> {
        match self.items.get(&body) {
            Some(c) => self.tolerance.get(c).copied(),
            None if self.tolerance.len() == 1 => self.tolerance.values().next().copied(),
            None => None,
        }
    }
}

fn item_contexts(file: &P21File, header: &StepHeaderInfo) -> ItemContexts {
    let mut tolerance = BTreeMap::new();
    for (&n, c) in &header.contexts {
        if let Some(u) = &c.uncertainty {
            let t = u.value * u.length_factor_m;
            if t.is_finite() && t > 0.0 {
                tolerance.insert(n, t);
            }
        }
    }
    let mut items = BTreeMap::new();
    for inst in file.data.values() {
        for (_, p) in &inst.parts {
            if let [_, Param::List(refs), Param::Ref(c)] = p.as_slice() {
                if header.contexts.contains_key(c) {
                    for r in refs {
                        if let Param::Ref(r) = r {
                            items.entry(*r).or_insert(*c);
                        }
                    }
                }
            }
        }
    }
    ItemContexts { items, tolerance }
}

// ------------------------------------------------------------------ walking the topology

/// One use of an edge: the oriented edge's number, the edge's number, and whether the use
/// runs along the edge's curve.
#[derive(Debug, Clone, Copy)]
struct Use {
    oriented: u64,
    edge: u64,
    along: bool,
}

struct LoopRec {
    entity: u64,
    outer: bool,
    uses: Vec<Use>,
}

struct FaceRec {
    entity: u64,
    surface_entity: u64,
    surface: SurfaceDef,
    sense: bool,
    loops: Vec<LoopRec>,
}

struct ShellRec {
    entity: u64,
    closed: bool,
    faces: Vec<FaceRec>,
}

/// A failure below a face: the file is malformed, or the face cannot be built.
enum Stop {
    Error(BrepError),
    Omit(Cause),
}

impl From<Fail> for Stop {
    fn from(e: Fail) -> Self {
        Stop::Error(e.into())
    }
}

struct Walk<'a> {
    file: &'a P21File,
    geom: &'a GeomMap,
    skipped: BTreeSet<u64>,
    angle: Option<f64>,
    edges: BTreeMap<u64, Result<EdgeRec, Cause>>,
}

impl<'a> Walk<'a> {
    /// The single record of `n`: its type name and parameters.
    fn record(&self, n: u64) -> Result<(&'a str, &'a [Param]), Fail> {
        match get(self.file, n)?.parts.as_slice() {
            [(name, p)] => Ok((name.as_str(), p.as_slice())),
            _ => Err(Fail::Malformed { at: n, what: "unexpected_entity_type" }),
        }
    }

    /// A geometry reference that mapping did not deliver: skipped, or not geometry at all.
    fn missing(&self, geometry: u64, at: u64) -> Stop {
        if self.skipped.contains(&geometry) {
            Stop::Omit(Cause::GeometrySkipped { at: geometry })
        } else {
            Stop::Error(BrepError::Malformed { at, what: "geometry_reference" })
        }
    }

    /// The shell behind `n` and whether it is used as written.
    fn oriented_shell(&self, n: u64) -> Result<(u64, bool), Fail> {
        let (name, p) = self.record(n)?;
        match name {
            "CLOSED_SHELL" | "OPEN_SHELL" => Ok((n, true)),
            "ORIENTED_CLOSED_SHELL" | "ORIENTED_OPEN_SHELL" => {
                arity(p, 4, n)?;
                let shell = reference(arg(p, 2, n)?, n)?;
                match self.record(shell)?.0 {
                    "CLOSED_SHELL" | "OPEN_SHELL" => Ok((shell, boolean(arg(p, 3, n)?, n)?)),
                    _ => Err(Fail::Malformed { at: n, what: "shell_reference" }),
                }
            }
            _ => Err(Fail::Malformed { at: n, what: "expected_shell" }),
        }
    }

    fn name(&self, n: u64, out: &mut BrepBuild) {
        if out.names.contains_key(&n) {
            return;
        }
        if let Ok((_, [Param::Str(text), ..])) = self.record(n) {
            if !text.is_empty() {
                out.names.insert(n, text.to_untrusted());
            }
        }
    }

    fn face(&mut self, n: u64, forward: bool, tol: f64) -> Result<FaceRec, Stop> {
        let (name, p) = self.record(n)?;
        if name == "ORIENTED_FACE" {
            arity(p, 4, n)?;
            let inner = reference(arg(p, 2, n)?, n)?;
            if !matches!(self.record(inner)?.0, "ADVANCED_FACE" | "FACE_SURFACE") {
                return Err(Stop::Omit(Cause::UnsupportedTopology { at: inner }));
            }
            let along = boolean(arg(p, 3, n)?, n)?;
            return self.face(inner, forward == along, tol);
        }
        if name != "ADVANCED_FACE" && name != "FACE_SURFACE" {
            return match name {
                "FACE" | "SUBFACE" => Err(Stop::Omit(Cause::UnsupportedTopology { at: n })),
                _ => Err(Fail::Malformed { at: n, what: "expected_face" }.into()),
            };
        }
        arity(p, 4, n)?;
        let surface_entity = reference(arg(p, 2, n)?, n)?;
        let same = boolean(arg(p, 3, n)?, n)?;
        let mut loops = Vec::new();
        let mut outer_seen = false;
        for b in references(arg(p, 1, n)?, n)? {
            let (kind, q) = self.record(b)?;
            let outer = match kind {
                "FACE_OUTER_BOUND" => true,
                "FACE_BOUND" => false,
                _ => return Err(Fail::Malformed { at: b, what: "expected_face_bound" }.into()),
            };
            arity(q, 3, b)?;
            let lp = reference(arg(q, 1, b)?, b)?;
            let along = boolean(arg(q, 2, b)?, b)?;
            let Some(uses) = self.edge_loop(lp, along == forward, tol)? else { continue };
            // A second outer bound is an error in the file; the first one keeps the mark.
            loops.push(LoopRec { entity: lp, outer: outer && !outer_seen, uses });
            outer_seen |= outer;
        }
        let surface = self.surface(surface_entity, n, &loops)?;
        Ok(FaceRec { entity: n, surface_entity, surface, sense: same == forward, loops })
    }

    /// The uses of an edge loop, in walking order; `None` for a vertex loop.
    fn edge_loop(&mut self, n: u64, forward: bool, tol: f64) -> Result<Option<Vec<Use>>, Stop> {
        let (name, p) = self.record(n)?;
        match name {
            "EDGE_LOOP" => {}
            "VERTEX_LOOP" => return Ok(None),
            "POLY_LOOP" => return Err(Stop::Omit(Cause::UnsupportedTopology { at: n })),
            _ => return Err(Fail::Malformed { at: n, what: "expected_loop" }.into()),
        }
        arity(p, 2, n)?;
        let mut uses = Vec::new();
        for item in list(arg(p, 1, n)?, n)? {
            let oriented = reference(item, n)?;
            let (kind, q) = self.record(oriented)?;
            if kind != "ORIENTED_EDGE" {
                return Err(Fail::Malformed { at: oriented, what: "expected_oriented_edge" }.into());
            }
            arity(q, 5, oriented)?;
            let edge = reference(arg(q, 3, oriented)?, oriented)?;
            let along = boolean(arg(q, 4, oriented)?, oriented)?;
            let rec = self.edge(edge, tol)?;
            uses.push(Use { oriented, edge, along: (along == forward) != rec.flipped });
        }
        if uses.is_empty() {
            return Err(Fail::Malformed { at: n, what: "empty_loop" }.into());
        }
        if !forward {
            uses.reverse();
        }
        Ok(Some(uses))
    }

    /// The GEO surface of a face; an extrusion is rebuilt over the range its edges need.
    fn surface(&self, n: u64, face: u64, loops: &[LoopRec]) -> Result<SurfaceDef, Stop> {
        let Some(s) = self.geom.surfaces.get(&n) else { return Err(self.missing(n, face)) };
        let skipped = |_| Stop::Omit(Cause::GeometrySkipped { at: n });
        match s {
            SurfaceRef::Analytic(a) => SurfaceDef::analytic(surface_params(a)).map_err(skipped),
            SurfaceRef::Nurbs(s) | SurfaceRef::Revolution { nurbs: s, .. } => {
                SurfaceDef::nurbs(s.clone()).map_err(skipped)
            }
            SurfaceRef::Approximated(s) => {
                if self.geom.approximations.get(&n).is_none_or(|a| a.domain_defaulted) {
                    return Err(Stop::Omit(Cause::SurfaceDomainUnknown { at: n }));
                }
                SurfaceDef::nurbs(s.clone()).map_err(skipped)
            }
            SurfaceRef::Extrusion { nurbs, domain_defaulted: false, .. } => {
                SurfaceDef::nurbs(nurbs.clone()).map_err(skipped)
            }
            SurfaceRef::Extrusion { nurbs, .. } => {
                let bends = loops
                    .iter()
                    .flat_map(|l| &l.uses)
                    .filter_map(|u| self.edges.get(&u.edge).and_then(|e| e.as_ref().ok()))
                    .map(|e| &e.bend);
                match extruded(nurbs, bends) {
                    Some(s) => SurfaceDef::nurbs(s).map_err(skipped),
                    None => Err(Stop::Omit(Cause::SurfaceDomainUnknown { at: n })),
                }
            }
        }
    }

    // -------------------------------------------------------------- one body

    fn body(
        &mut self,
        n: u64,
        shells: &[(u64, bool)],
        tol: f64,
        opts: &BrepOptions,
        out: &mut BrepBuild,
    ) -> Result<(), BrepError> {
        self.name(n, out);
        let mut recs: Vec<ShellRec> = Vec::with_capacity(shells.len());
        let mut defects: Vec<Defect> = Vec::new();
        let mut seen: BTreeSet<u64> = BTreeSet::new();
        for &(shell, forward) in shells {
            self.name(shell, out);
            let (kind, p) = self.record(shell)?;
            arity(p, 2, shell)?;
            let mut rec = ShellRec { entity: shell, closed: kind == "CLOSED_SHELL", faces: Vec::new() };
            for f in references(arg(p, 1, shell)?, shell)? {
                self.name(f, out);
                let made = self.face(f, forward, tol);
                let made = made.and_then(|face| match self.gap(&face) {
                    None => Ok(face),
                    Some((at, value)) => {
                        defects.push(Defect { body: n, code: "open_loop", entity: Some(at), face: None, value });
                        Err(Stop::Omit(Cause::OpenLoop { at }))
                    }
                });
                match made {
                    Ok(face) => {
                        for e in std::iter::once(face.entity).chain(face.loops.iter().map(|l| l.entity)) {
                            if !seen.insert(e) {
                                return Err(BrepError::Malformed { at: e, what: "used_twice" });
                            }
                        }
                        rec.faces.push(face);
                    }
                    Err(Stop::Error(e)) => return Err(e),
                    Err(Stop::Omit(cause)) => {
                        rec.closed = false;
                        out.omitted.push(Omitted { body: n, face: f, cause });
                        out.incomplete.insert(n);
                    }
                }
            }
            if !rec.faces.is_empty() {
                recs.push(rec);
            }
        }
        let type_name = || self.record(n).map(|(k, _)| k.to_string()).unwrap_or_default();
        if recs.is_empty() {
            out.unbuilt.push(Unbuilt { entity: n, type_name: type_name(), reason: "no_faces" });
            out.defects.append(&mut defects);
            return Ok(());
        }
        let mut name = opts.source.to_vec();
        name.extend_from_slice(&n.to_be_bytes());
        let id = *uuid_v5(&BODY_NAMESPACE, &name).as_bytes();
        let body = match self.assemble(n, id, &mut recs, tol, &mut defects, out) {
            Ok(b) => b,
            Err(e) => {
                out.unbuilt.push(Unbuilt { entity: n, type_name: type_name(), reason: e.code() });
                out.defects.append(&mut defects);
                return Ok(());
            }
        };
        match validate(&body, tol, Some(opts.max_defects)) {
            Ok(report) => {
                defects.extend(report.defects.iter().map(|d| defect(n, d)));
                out.defects_truncated = out.defects_truncated.saturating_add(report.truncated);
                out.unchecked.extend(report.unchecked.iter().map(|u| Unchecked {
                    body: n,
                    check: check_code(u.check),
                    entity: number(&u.entity),
                    reason: u.reason,
                }));
            }
            Err(e) => out.unchecked.push(Unchecked { body: n, check: "validation", entity: Some(n), reason: e.code() }),
        }
        let keep = usize::try_from(opts.max_defects).unwrap_or(usize::MAX);
        if defects.len() > keep {
            out.defects_truncated = out.defects_truncated.saturating_add((defects.len() - keep) as u64);
            defects.truncate(keep);
        }
        out.defects.append(&mut defects);
        out.bodies.push(StepBody {
            entity: n,
            body,
            shells: recs.iter().map(|s| s.entity).collect(),
            tolerance_m: tol,
        });
        Ok(())
    }

    /// The first loop of `face` whose edges do not follow each other through shared vertices,
    /// with the distance between the two vertices.
    fn gap(&self, face: &FaceRec) -> Option<(u64, Option<f64>)> {
        let ends = |u: &Use| {
            let e = self.edges.get(&u.edge)?.as_ref().ok()?;
            Some(if u.along { (e.start, e.end) } else { (e.end, e.start) })
        };
        for l in &face.loops {
            for (k, u) in l.uses.iter().enumerate() {
                let next = l.uses.get(k + 1).or(l.uses.first());
                let (Some((_, end)), Some((start, _))) = (ends(u), next.and_then(ends)) else { continue };
                if end != start {
                    let at = |v: u64| self.vertex_point(v).ok();
                    let d = at(end).zip(at(start)).map(|(a, b)| edge::distance(a, b));
                    return Some((l.entity, d));
                }
            }
        }
        None
    }

    fn assemble(
        &self,
        n: u64,
        id: [u8; 16],
        shells: &mut [ShellRec],
        tol: f64,
        defects: &mut Vec<Defect>,
        out: &mut BrepBuild,
    ) -> Result<Body, TopoBuildError> {
        // How often, in which direction and in which shell every edge is used.
        let mut uses: BTreeMap<u64, Vec<(usize, bool)>> = BTreeMap::new();
        for (s, shell) in shells.iter().enumerate() {
            for u in shell.faces.iter().flat_map(|f| &f.loops).flat_map(|l| &l.uses) {
                uses.entry(u.edge).or_default().push((s, u.along));
            }
        }
        let mut split: BTreeSet<u64> = BTreeSet::new();
        for (&edge, u) in &uses {
            let count = Some(u.len() as f64);
            let mut bad = |code| defects.push(Defect { body: n, code, entity: Some(edge), face: None, value: count });
            match u.as_slice() {
                [(s, _)] => {
                    if let Some(shell) = shells.get_mut(*s) {
                        if shell.closed {
                            bad("dangling_edge");
                        }
                    }
                }
                [(s, a), (t, b)] if s == t && a != b => {}
                [(s, a), (t, b)] => {
                    bad(if s == t && a == b { "inconsistent_orientation" } else { "non_manifold_edge" });
                    split.insert(edge);
                }
                _ => {
                    bad("non_manifold_edge");
                    split.insert(edge);
                }
            }
        }
        for u in uses.values() {
            let paired = matches!(u.as_slice(), [(s, a), (t, b)] if s == t && a != b);
            if !paired {
                for (s, _) in u {
                    if let Some(shell) = shells.get_mut(*s) {
                        shell.closed = false;
                    }
                }
            }
        }

        let mut b = BodyBuilder::new(id);
        let mut vertices: BTreeMap<u64, usize> = BTreeMap::new();
        let mut edges: BTreeMap<u64, usize> = BTreeMap::new();
        let mut oriented: BTreeSet<u64> = BTreeSet::new();
        for shell in shells.iter() {
            let mut face_ix = Vec::with_capacity(shell.faces.len());
            for face in &shell.faces {
                let mut loop_ix = Vec::with_capacity(face.loops.len());
                for l in &face.loops {
                    self.name(l.entity, out);
                    let mut coedges = Vec::with_capacity(l.uses.len());
                    for u in &l.uses {
                        let Some(Ok(e)) = self.edges.get(&u.edge) else { continue };
                        let known = edges.get(&u.edge).copied();
                        let ix = match known {
                            Some(ix) if !split.contains(&u.edge) => ix,
                            _ => {
                                let mut vertex = |v: u64, b: &mut BodyBuilder, out: &mut BrepBuild| {
                                    *vertices.entry(v).or_insert_with(|| {
                                        self.name(v, out);
                                        let p = self.vertex_point(v).unwrap_or([f64::NAN; 3]);
                                        b.add_vertex(p, Some(&v.to_string()))
                                    })
                                };
                                let (start, end) = (vertex(e.start, &mut b, out), vertex(e.end, &mut b, out));
                                let label = u.edge.to_string();
                                let first = known.is_none();
                                if first {
                                    self.name(u.edge, out);
                                    if let Some(off) = e.off_curve_m.filter(|d| *d > tol) {
                                        defects.push(Defect {
                                            body: n,
                                            code: "vertex_off_curve",
                                            entity: Some(u.edge),
                                            face: None,
                                            value: Some(off),
                                        });
                                    }
                                }
                                let label = first.then_some(label.as_str());
                                let ix = b.add_edge(Some(e.curve.clone()), start, end, e.range, label);
                                edges.entry(u.edge).or_insert(ix);
                                ix
                            }
                        };
                        let sense = if u.along { Sense::Same } else { Sense::Reversed };
                        let pcurve = self.pcurve(e, face.surface_entity, tol);
                        out.pcurves_attached += u64::from(pcurve.is_some());
                        // An oriented edge listed twice keeps its number only once.
                        let label = oriented.insert(u.oriented).then(|| u.oriented.to_string());
                        coedges.push(b.add_coedge(ix, sense, pcurve, label.as_deref()));
                    }
                    loop_ix.push(b.add_loop(coedges, l.outer, Some(&l.entity.to_string())));
                }
                let sense = if face.sense { Sense::Same } else { Sense::Reversed };
                let label = face.entity.to_string();
                face_ix.push(b.add_face(face.surface.clone(), sense, loop_ix, Some(&label)));
            }
            b.add_shell(face_ix, shell.closed);
        }
        b.build()
    }

    /// The pcurve of an edge on a surface, if the file gives exactly one GEO can use.
    fn pcurve(&self, e: &EdgeRec, surface: u64, tol: f64) -> Option<TopoCurve2> {
        let factor = e.param_factor?;
        let mut on = e.pcurves.iter().filter_map(|p| self.geom.pcurves.get(p)).filter(|p| p.surface == surface);
        let p = on.next()?;
        if on.next().is_some() || !p.param_exact {
            return None;
        }
        edge::pcurve(&p.curve, factor, e.range, tol)
    }
}

// ------------------------------------------------------------------ helpers

pub(crate) fn frame(p: &Placement) -> Frame {
    Frame { origin: p.origin(), axis: p.axis(), ref_dir: p.ref_dir() }
}

fn surface_params(a: &AnalyticSurface) -> SurfaceParams {
    match a {
        AnalyticSurface::Plane(s) => SurfaceParams::Plane { frame: frame(s.placement()) },
        AnalyticSurface::Cylinder(s) => SurfaceParams::Cylinder { frame: frame(s.placement()), radius: s.radius() },
        AnalyticSurface::Cone(s) => {
            SurfaceParams::Cone { frame: frame(s.placement()), radius: s.radius(), half_angle: s.half_angle() }
        }
        AnalyticSurface::Sphere(s) => SurfaceParams::Sphere { frame: frame(s.placement()), radius: s.radius() },
        AnalyticSurface::Torus(s) => {
            let (major_radius, minor_radius) = s.radii();
            SurfaceParams::Torus { frame: frame(s.placement()), major_radius, minor_radius }
        }
    }
}

/// An extrusion rebuilt over the `v` range that reaches every one of `bends`, with a margin
/// of 1 % of the range. The first pass gave it `[0, 1]`, so its two control rows are the
/// swept curve and the swept curve plus the extrusion vector.
fn extruded<'b>(s: &NurbsSurface, bends: impl Iterator<Item = &'b Bend>) -> Option<NurbsSurface> {
    let mut parts = s.clone().into_parts();
    if parts.n_v != 2 || parts.ctrl.len() != parts.n_u.checked_mul(2)? {
        return None;
    }
    let (&a, &b) = (parts.ctrl.first()?, parts.ctrl.get(1)?);
    let v = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let len2 = edge::dot(v, v);
    if !(len2.is_finite() && len2 > 0.0) {
        return None;
    }
    let dot = edge::dot;
    let mut curve = (f64::INFINITY, f64::NEG_INFINITY);
    for row in parts.ctrl.chunks_exact(2) {
        curve = widen(curve, dot(row[0], v));
    }
    let mut reach = (f64::INFINITY, f64::NEG_INFINITY);
    for bend in bends {
        let (lo, hi) = bend.extent(v);
        reach = widen(widen(reach, lo), hi);
    }
    let (lo, hi) = ((reach.0 - curve.1) / len2, (reach.1 - curve.0) / len2);
    let margin = 0.01 * (hi - lo);
    let (lo, hi) = (lo - margin, hi + margin);
    if !(lo.is_finite() && hi.is_finite() && lo < hi) {
        return None;
    }
    let rows: Vec<[f64; 3]> = parts.ctrl.chunks_exact(2).map(|r| r[0]).collect();
    parts.ctrl =
        rows.iter().flat_map(|p| [lo, hi].map(|t| [p[0] + t * v[0], p[1] + t * v[1], p[2] + t * v[2]])).collect();
    parts.knots_v = vec![lo, lo, hi, hi];
    NurbsSurface::new(parts).ok()
}

fn widen(r: (f64, f64), x: f64) -> (f64, f64) {
    (if x < r.0 { x } else { r.0 }, if x > r.1 { x } else { r.1 })
}

/// The entity number an imported ID carries.
pub fn number(id: &TopologyId) -> Option<u64> {
    match id {
        TopologyId::Imported(l) => l.as_str().parse().ok(),
        TopologyId::Derived(_) => None,
    }
}

fn check_code(kind: fid_geo_cad::topo::DefectKind) -> &'static str {
    use fid_geo_cad::topo::DefectKind as K;
    match kind {
        K::OpenLoop => "open_loop",
        K::SelfIntersectingLoop => "self_intersecting_loop",
        K::DanglingEdge => "dangling_edge",
        K::NonManifoldEdge => "non_manifold_edge",
        K::InconsistentOrientation => "inconsistent_orientation",
        K::EdgeOffSurface => "edge_off_surface",
        K::PcurveMismatch => "pcurve_mismatch",
        K::PcurveFailed => "pcurve_failed",
        K::SeamWinding => "seam_winding",
    }
}

fn defect(body: u64, d: &GeoDefect) -> Defect {
    let value = match d {
        GeoDefect::OpenLoop { gap_m, .. } => Some(*gap_m),
        GeoDefect::EdgeOffSurface { deviation_m, .. } | GeoDefect::PcurveMismatch { deviation_m, .. } => {
            Some(*deviation_m)
        }
        GeoDefect::PcurveFailed { best_deviation_m, .. } => Some(*best_deviation_m),
        GeoDefect::DanglingEdge { uses, .. } | GeoDefect::NonManifoldEdge { uses, .. } => Some(*uses as f64),
        GeoDefect::SelfIntersectingLoop { .. }
        | GeoDefect::InconsistentOrientation { .. }
        | GeoDefect::SeamWinding { .. } => None,
    };
    Defect {
        body,
        code: check_code(d.kind()),
        entity: number(d.entity()),
        face: d.second().and_then(number),
        // An infinite gap means that it could not be measured.
        value: value.filter(|v| v.is_finite()),
    }
}
