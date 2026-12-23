//! STEP topology to GEO CAD bodies (spec node `IO.CAD.STEP.BREP`).
//!
//! [`build_bodies`] makes one [`Body`] per solid, per surface model and per free shell of a
//! parsed file. Faces, loops, edges and vertices keep their entity numbers as imported IDs
//! (`#123`). Nothing is healed: what cannot be taken over is listed in [`StepBody::omitted`]
//! with its entity number, type and cause; where the body model cannot hold what the file says,
//! [`StepBody::adjustments`] says how the body differs; what is wrong with the result stands in
//! [`StepBody::validation`]. Shape data that belongs to no body is counted by type in
//! [`BrepBuild::unused`].
//!
//! The walk is by ascending entity number and without recursion. Every edge, face and body asks
//! the caller whether to stop. The rules for directions, ranges, seams, poles and tolerances are
//! in the node (Design).

mod body;
mod edge;
mod extent;
mod meta;
mod region;
mod side;
mod surface;
mod trim;

pub use extent::extent;
pub use trim::MAX_TRIM_M;

use std::collections::{BTreeMap, BTreeSet};

use fid_geo_cad::{Body, ValidationReport};
use fid_io_reg::{Budget, IoError, Position};

use crate::geom::read::{arg, get, list, part, reference, references};
use crate::geom::{Approx, Fail, GeomOptions, GeomWarning, Scope, SkipReason};
use crate::header::StepHeaderInfo;
use crate::{Instance, P21File, Param, StepText};

/// Smallest and largest tolerance a body is built and checked with, metres. The uncertainty of
/// the file counts between them.
pub const MIN_TOLERANCE_M: f64 = 1e-7;
/// See [`MIN_TOLERANCE_M`].
pub const MAX_TOLERANCE_M: f64 = 1e-5;
/// Most faces of one file.
pub const DEFAULT_MAX_FACES: u64 = 2_000_000;
/// Most coedges of one file.
pub const DEFAULT_MAX_COEDGES: u64 = 20_000_000;

/// Caller choices and limits.
#[derive(Debug, Clone, PartialEq)]
pub struct BrepOptions {
    /// How surfaces without a GEO type are approximated.
    pub geometry: GeomOptions,
    /// Most faces of all bodies together.
    pub max_faces: u64,
    /// Most edge uses of all bodies together.
    pub max_coedges: u64,
    /// Whether a shell that shows its inside, and bounds written against their neighbours, are turned
    /// round (REQ-010, REQ-014). Without it the body is as the file says and the faces are named; for a
    /// caller that decides the sides itself.
    pub turn: bool,
    /// Whether each body is validated and its sides and its extent are found. Without it a body is only
    /// built, for a caller that wants its faces: `validation` is `Err("not_checked")`, and there is no
    /// `extent_m`.
    pub check: bool,
}

impl Default for BrepOptions {
    fn default() -> Self {
        BrepOptions {
            geometry: GeomOptions::default(),
            max_faces: DEFAULT_MAX_FACES,
            max_coedges: DEFAULT_MAX_COEDGES,
            turn: true,
            check: true,
        }
    }
}

/// Why no body was returned at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrepError {
    /// The caller asked to stop.
    Cancelled,
    /// A limit of the budget, or one of [`BrepOptions`] (`name`, `limit`).
    Limit(IoError),
    /// More faces or edge uses than [`BrepOptions`] allows.
    TooMany { name: &'static str, limit: u64 },
}

impl BrepError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            BrepError::Cancelled => "cancelled",
            BrepError::Limit(e) => e.code(),
            BrepError::TooMany { .. } => "limit_exceeded",
        }
    }
}

impl std::fmt::Display for BrepError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BrepError::Limit(e) => write!(f, "{e}"),
            BrepError::TooMany { name, limit } => write!(f, "limit_exceeded: more than {limit} {name}"),
            BrepError::Cancelled => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for BrepError {}

/// What a body was in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BodyKind {
    /// `manifold_solid_brep`, `brep_with_voids` or `faceted_brep`.
    Solid,
    /// `shell_based_surface_model` or `face_based_surface_model`.
    SurfaceModel,
    /// A shell that belongs to no solid and no surface model.
    Shell,
}

impl BodyKind {
    /// Stable name.
    pub fn as_str(self) -> &'static str {
        match self {
            BodyKind::Solid => "solid",
            BodyKind::SurfaceModel => "surface_model",
            BodyKind::Shell => "shell",
        }
    }
}

/// Why a face was left out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Cause {
    /// GEOM could not map the geometry.
    Geometry(Fail),
    /// GEO refused the converted geometry.
    GeometryInvalid,
    /// The edge does not lie between its vertices on its curve.
    EdgeRange,
    /// Units that no context gives, or that contexts contradict.
    Units(SkipReason),
    /// A topology entity with wrong references.
    Malformed(Fail),
    /// The loop is not closed by its vertices.
    LoopOpen,
}

impl Cause {
    fn code(self) -> &'static str {
        match self {
            Cause::Geometry(_) | Cause::GeometryInvalid | Cause::Units(_) => "geometry_skipped",
            Cause::EdgeRange => "edge_range",
            Cause::Malformed(_) => "malformed",
            Cause::LoopOpen => "loop_open",
        }
    }

    /// The code of the reason behind a skipped geometry.
    fn detail(self) -> &'static str {
        match self {
            Cause::Geometry(f) | Cause::Malformed(f) => f.reason().code(),
            Cause::Units(r) => r.code(),
            Cause::GeometryInvalid => "geo_invalid",
            Cause::EdgeRange | Cause::LoopOpen => "",
        }
    }
}

/// A face, or a shell or body without a face, that is not in the result.
#[derive(Debug, Clone, PartialEq)]
pub struct Omitted {
    /// The entity that is missing.
    pub entity: u64,
    /// Its type in the file.
    pub type_name: String,
    /// `geometry_skipped`, `edge_range`, `loop_open` or `malformed`.
    pub cause: &'static str,
    /// The code of GEOM behind the cause (`unsupported`, `nurbs_invalid`, ...), or empty.
    pub detail: &'static str,
    /// The entity that is to blame, and its type.
    pub because: u64,
    /// See `because`.
    pub because_type: String,
}

/// How the body differs from the file (closed list, IO.CAD.STEP.BREP Design).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AdjustmentCode {
    /// Several vertices of the file are one vertex of the body; the value is their distance.
    VerticesJoined,
    /// An edge whose ends are one point of its curve was left out of its loops.
    EdgeWithoutLength,
    /// An edge with more than two uses, or two in the same direction, became several edges.
    EdgeSharedByMany,
    /// An edge used by several shells of the body became one edge per shell.
    EdgeSharedByShells,
    /// A closed shell of the file has edges with one use, so the body has it as an open one;
    /// the value is their number.
    ShellNotClosed,
    /// A loop that is one point was left out.
    VertexLoopLeftOut,
    /// A face names more than one outer bound, so none is marked.
    SeveralOuterBounds,
    /// The edge lies off the surface by more than the default tolerance of GEO.CAD.TOPO.PCURVE;
    /// it was trimmed at the value given.
    TrimmedAtTolerance,
    /// A face or loop used a second time in one body has a derived ID there.
    EntityUsedTwice,
    /// A closed shell showed its inside to the outside, or a void its outside, and was turned round;
    /// the value is the number of its faces.
    ShellTurned,
    /// The bounds of a face on a ball or a ring run against those of all its neighbours in the file; the
    /// body has them the other way round.
    BoundsTurned,
    /// It could not be seen on which side of a closed shell the material is.
    SideUnknown,
}

impl AdjustmentCode {
    /// Stable code.
    pub fn as_str(self) -> &'static str {
        match self {
            AdjustmentCode::VerticesJoined => "vertices_joined",
            AdjustmentCode::EdgeWithoutLength => "edge_without_length",
            AdjustmentCode::EdgeSharedByMany => "edge_shared_by_many",
            AdjustmentCode::EdgeSharedByShells => "edge_shared_by_shells",
            AdjustmentCode::ShellNotClosed => "shell_not_closed",
            AdjustmentCode::VertexLoopLeftOut => "vertex_loop_left_out",
            AdjustmentCode::SeveralOuterBounds => "several_outer_bounds",
            AdjustmentCode::TrimmedAtTolerance => "trimmed_at_tolerance",
            AdjustmentCode::EntityUsedTwice => "entity_used_twice",
            AdjustmentCode::ShellTurned => "shell_turned",
            AdjustmentCode::BoundsTurned => "bounds_turned",
            AdjustmentCode::SideUnknown => "side_unknown",
        }
    }
}

/// One adjustment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Adjustment {
    /// What was adjusted.
    pub code: AdjustmentCode,
    /// The entity it concerns.
    pub entity: u64,
    /// A distance in metres or a number, where the code has one.
    pub value: Option<f64>,
}

/// Names and display attributes of a face. Untrusted, never an identifier (REQ-005).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FaceMeta {
    /// The `name` attribute, if not empty.
    pub name: Option<StepText>,
    /// Red, green and blue as in the file.
    pub colour: Option<[f64; 3]>,
    /// The layer.
    pub layer: Option<StepText>,
}

/// One body with what is to be said about it.
#[derive(Debug, Clone, PartialEq)]
pub struct StepBody {
    /// The solid, surface model or shell.
    pub entity: u64,
    /// What it is.
    pub kind: BodyKind,
    /// Its `name` attribute, untrusted.
    pub name: StepText,
    /// The representation whose item it is, if any (the way to its product).
    pub representation: Option<u64>,
    /// The body, in metres.
    pub body: Body,
    /// The tolerance it was built and checked with, metres.
    pub tolerance_m: f64,
    /// Faces left out, by entity number. The body is incomplete when there are any.
    pub omitted: Vec<Omitted>,
    /// How the body differs from the file, by code and entity.
    pub adjustments: Vec<Adjustment>,
    /// The error of each face whose surface is approximated.
    pub approximations: BTreeMap<u64, Approx>,
    /// The smallest and largest coordinates, metres; found on B-spline faces by search, so a
    /// statement for people and not a bound. `None` when a face whose boundary is not known could
    /// reach further than everything that is known.
    pub extent_m: Option<([f64; 3], [f64; 3])>,
    /// The box around what is known of it, also where there is no `extent_m`: it reaches at least so far.
    /// Never to be shown as its size.
    pub at_least_m: Option<([f64; 3], [f64; 3])>,
    /// The box that it cannot leave, as far as it can be told: that of the whole surfaces where a boundary
    /// is not known.
    pub at_most_m: Option<([f64; 3], [f64; 3])>,
    /// Faces that no point can be compared with, by entity number, with the reason:
    /// `boundary_undecided`, `surface_unsupported`, `no_closest_point`, `not_evaluated`,
    /// `approximated_too_far` or `bounds_cross`.
    pub blind: Vec<(u64, &'static str)>,
    /// Faces of which the file contradicts itself about the side the material is on. A deviation from
    /// such a body can have the wrong sign, so nobody may measure on it when there are any.
    pub turned: BTreeSet<u64>,
    /// Faces on a ball, a ring or a closed spline surface of which nothing in the shape says that the part
    /// is meant that the file names: the larger one, or any when the shell is inside out. A deviation from
    /// this body can have the wrong sign, or be measured to a surface that the part does not have.
    pub unsure: BTreeSet<u64>,
    /// The defects GEO.CAD.TOPO.VALID found at `tolerance_m`; `Err` holds its code when it could
    /// not run.
    pub validation: Result<ValidationReport, &'static str>,
    /// Names, colours and layers, by the entity number of the face.
    pub faces: BTreeMap<u64, FaceMeta>,
}

impl StepBody {
    /// Whether faces of the file are missing.
    pub fn incomplete(&self) -> bool {
        !self.omitted.is_empty()
    }
}

/// The result of [`build_bodies`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BrepBuild {
    /// The bodies, by ascending entity number.
    pub bodies: Vec<StepBody>,
    /// Solids, models and shells of which no face could be taken over, with every omission.
    pub empty: Vec<Omitted>,
    /// Shape entities that belong to no body, by type.
    pub unused: BTreeMap<String, u64>,
    /// Observations of GEOM.
    pub warnings: Vec<GeomWarning>,
}

/// A shell as a body uses it.
#[derive(Debug, Clone)]
struct ShellIn {
    entity: u64,
    closed: bool,
    /// The faces with their numbers; `true` when the use turns the face round.
    faces: Vec<(u64, bool)>,
}

/// A solid, model or shell to build.
struct Root {
    entity: u64,
    kind: BodyKind,
    shells: Vec<(u64, bool, bool)>,
}

/// The state of one run.
struct Run<'a> {
    file: &'a P21File,
    scope: Scope,
    opts: &'a BrepOptions,
    budget: &'a mut Budget,
    cancel: &'a dyn Fn() -> bool,
    faces: u64,
    coedges: u64,
    warnings: Vec<GeomWarning>,
}

impl Run<'_> {
    /// Charges one step of `bytes` memory at `inst` and asks whether to go on.
    fn step(&mut self, at: u64, bytes: u64) -> Result<(), BrepError> {
        if (self.cancel)() {
            return Err(BrepError::Cancelled);
        }
        let at = Position::byte(self.file.get(at).map_or(0, |i| i.offset));
        self.budget.charge_alloc(bytes, at).map_err(BrepError::Limit)?;
        self.budget.check_wall(at).map_err(BrepError::Limit)
    }
}

/// The parameters of the part `name` of an entity, simple or complex.
fn of<'a>(inst: &'a Instance, name: &str) -> Option<&'a [Param]> {
    part(inst, name).ok().flatten()
}

fn is(inst: &Instance, name: &str) -> bool {
    inst.names().any(|n| n.as_str() == name)
}

/// The `name` attribute: the first parameter of a simple entity, or that of the
/// `REPRESENTATION_ITEM` part of a complex one.
fn name_of(inst: &Instance) -> StepText {
    let p = match inst.parts.as_slice() {
        [(_, p)] => Some(p.as_slice()),
        _ => of(inst, "REPRESENTATION_ITEM"),
    };
    match p.and_then(<[Param]>::first) {
        Some(Param::Str(s)) => s.clone(),
        _ => StepText::default(),
    }
}

/// The last parameter of the part `name`: `outer` of a solid, `cfs_faces` of a shell.
fn last<'a>(inst: &'a Instance, name: &str) -> Option<&'a Param> {
    of(inst, name).and_then(<[Param]>::last)
}

const SHELLS: [&str; 2] = ["CLOSED_SHELL", "OPEN_SHELL"];

/// A shell entity: `(shell, closed, turned)` after following oriented shells.
fn shell_use(file: &P21File, n: u64) -> Result<(u64, bool, bool), Fail> {
    let mut at = n;
    let mut turned = false;
    for _ in 0..8 {
        let inst = get(file, at)?;
        let oriented = of(inst, "ORIENTED_CLOSED_SHELL").or_else(|| of(inst, "ORIENTED_OPEN_SHELL"));
        if let Some(p) = oriented {
            // The two parameters of their own come last, after the derived ones.
            let count = p.len();
            let own = |back: usize| arg(p, count.wrapping_sub(back), at);
            turned ^= !crate::geom::read::boolean(own(1)?, at)?;
            at = reference(own(2)?, at)?;
            continue;
        }
        if is(inst, "CLOSED_SHELL") || is(inst, "CONNECTED_FACE_SET") {
            return Ok((at, is(inst, "CLOSED_SHELL"), turned));
        }
        if is(inst, "OPEN_SHELL") {
            return Ok((at, false, turned));
        }
        break;
    }
    Err(Fail::Malformed { at, what: "shell" })
}

/// The solids, models and free shells of the file, by ascending number, and what in them has no
/// shell that can be read.
fn roots(file: &P21File) -> (Vec<Root>, Vec<Omitted>) {
    let mut out: Vec<Root> = Vec::new();
    let mut bad: Vec<Omitted> = Vec::new();
    let mut used: BTreeSet<u64> = BTreeSet::new();
    let mut free: Vec<u64> = Vec::new();
    for (&n, inst) in &file.data {
        let mut shells: Vec<Result<u64, Fail>> = Vec::new();
        let kind = if is(inst, "MANIFOLD_SOLID_BREP") || is(inst, "BREP_WITH_VOIDS") || is(inst, "FACETED_BREP") {
            // name, outer (and voids) in the simple forms; each part its own in the complex one.
            let simple = inst.parts.len() == 1;
            for (name, p) in &inst.parts {
                let own = if simple { p.get(1..) } else { Some(p.as_slice()) };
                match name.as_str() {
                    "MANIFOLD_SOLID_BREP" | "BREP_WITH_VOIDS" | "FACETED_BREP" => {
                        for q in own.unwrap_or(&[]) {
                            match q {
                                Param::List(_) => match references(q, n) {
                                    Ok(voids) => shells.extend(voids.into_iter().map(Ok)),
                                    Err(e) => shells.push(Err(e)),
                                },
                                other => shells.push(reference(other, n)),
                            }
                        }
                    }
                    _ => {}
                }
            }
            BodyKind::Solid
        } else if let Some(q) =
            last(inst, "SHELL_BASED_SURFACE_MODEL").or_else(|| last(inst, "FACE_BASED_SURFACE_MODEL"))
        {
            match references(q, n) {
                Ok(list) => shells.extend(list.into_iter().map(Ok)),
                Err(e) => shells.push(Err(e)),
            }
            BodyKind::SurfaceModel
        } else {
            if SHELLS.iter().any(|s| is(inst, s))
                && !is(inst, "ORIENTED_CLOSED_SHELL")
                && !is(inst, "ORIENTED_OPEN_SHELL")
            {
                free.push(n);
            }
            continue;
        };
        let mut root = Root { entity: n, kind, shells: Vec::new() };
        if shells.is_empty() {
            shells.push(Err(Fail::Malformed { at: n, what: "shell" }));
        }
        for s in shells {
            match s.and_then(|s| shell_use(file, s)) {
                Ok(s) => {
                    used.insert(s.0);
                    root.shells.push(s);
                }
                Err(e) => bad.push(omission(file, n, Cause::Malformed(e), n)),
            }
        }
        out.push(root);
    }
    for n in free {
        if !used.contains(&n) {
            if let Ok(s) = shell_use(file, n) {
                out.push(Root { entity: n, kind: BodyKind::Shell, shells: vec![s] });
            }
        }
    }
    out.sort_by_key(|r| r.entity);
    (out, bad)
}

fn type_of(file: &P21File, n: u64) -> String {
    file.get(n).map(crate::geom::type_name).unwrap_or_default()
}

/// The entity a failure of GEOM blames, else `near`.
fn blamed(f: Fail, near: u64) -> u64 {
    match f {
        Fail::Unsupported { at } | Fail::Malformed { at, .. } | Fail::Geo { at, .. } | Fail::Dangling { to: at } => at,
        Fail::Nurbs { at, .. } if at != 0 => at,
        _ => near,
    }
}

fn omission(file: &P21File, entity: u64, cause: Cause, near: u64) -> Omitted {
    let because = match cause {
        Cause::Geometry(f) | Cause::Malformed(f) => blamed(f, near),
        _ => near,
    };
    Omitted {
        entity,
        type_name: type_of(file, entity),
        cause: cause.code(),
        detail: cause.detail(),
        because,
        because_type: type_of(file, because),
    }
}

/// The faces of a shell. A face may be given as an oriented face.
fn shell(file: &P21File, (n, closed, turned): (u64, bool, bool), bad: &mut Vec<Omitted>) -> ShellIn {
    let mut out = ShellIn { entity: n, closed, faces: Vec::new() };
    let faces = get(file, n).and_then(|inst| {
        let p = last(inst, "CLOSED_SHELL")
            .filter(|_| inst.parts.len() == 1)
            .or_else(|| last(inst, "OPEN_SHELL").filter(|_| inst.parts.len() == 1))
            .or_else(|| last(inst, "CONNECTED_FACE_SET"));
        list(p.ok_or(Fail::Malformed { at: n, what: "shell" })?, n)
    });
    let faces = match faces {
        Ok(f) => f,
        Err(e) => {
            bad.push(omission(file, n, Cause::Malformed(e), n));
            return out;
        }
    };
    for f in faces {
        let face = reference(f, n).and_then(|at| {
            let inst = get(file, at)?;
            match of(inst, "ORIENTED_FACE") {
                Some(p) => {
                    let count = p.len();
                    let face = reference(arg(p, count.wrapping_sub(2), at)?, at)?;
                    let same = crate::geom::read::boolean(arg(p, count.wrapping_sub(1), at)?, at)?;
                    Ok((face, turned != !same))
                }
                None => Ok((at, turned)),
            }
        });
        match face {
            Ok(f) => out.faces.push(f),
            Err(e) => bad.push(omission(file, n, Cause::Malformed(e), n)),
        }
    }
    out
}

/// The tolerance of the context of each representation, and the representation of each item.
struct Representations {
    of_item: BTreeMap<u64, u64>,
    tolerance: BTreeMap<u64, f64>,
    default: f64,
}

fn clamp(value: Option<f64>) -> f64 {
    match value {
        Some(v) if v > MAX_TOLERANCE_M => MAX_TOLERANCE_M,
        Some(v) if v > MIN_TOLERANCE_M => v,
        _ => MIN_TOLERANCE_M,
    }
}

fn representations(file: &P21File, header: &StepHeaderInfo) -> Representations {
    let of = |c: &crate::UnitContext| clamp(c.uncertainty.as_ref().map(|u| u.value * u.length_factor_m));
    let mut out = Representations {
        of_item: BTreeMap::new(),
        tolerance: BTreeMap::new(),
        default: header.primary_context().map_or(MIN_TOLERANCE_M, of),
    };
    for (&n, inst) in &file.data {
        for (_, p) in &inst.parts {
            let [_, Param::List(items), Param::Ref(c)] = p.as_slice() else { continue };
            let Some(context) = header.contexts.get(c) else { continue };
            out.tolerance.insert(n, of(context));
            for i in items {
                if let Param::Ref(i) = i {
                    out.of_item.entry(*i).or_insert(n);
                }
            }
        }
    }
    out
}

/// Builds the bodies of `file` (REQ-IO.CAD.STEP.BREP-001 to -009). `header` is the resolved
/// header of the same file; `body_id` gives the ID of the body of an entity number; `cancel`
/// says whether to stop.
pub fn build_bodies(
    file: &P21File,
    header: &StepHeaderInfo,
    opts: &BrepOptions,
    body_id: &dyn Fn(u64) -> [u8; 16],
    budget: &mut Budget,
    cancel: &dyn Fn() -> bool,
) -> Result<BrepBuild, BrepError> {
    let scope = Scope::new(file, header);
    let mut run = Run { file, scope, opts, budget, cancel, faces: 0, coedges: 0, warnings: Vec::new() };
    run.step(0, 0)?;
    let reps = representations(file, header);
    let looks = meta::Looks::read(file);
    let (roots, mut empty) = roots(file);
    let mut out = BrepBuild::default();
    let mut seen: BTreeSet<u64> = BTreeSet::new();
    for root in &roots {
        run.step(root.entity, 0)?;
        let mut omitted: Vec<Omitted> = Vec::new();
        empty.retain(|o| {
            let here = o.entity == root.entity;
            if here {
                omitted.push(o.clone());
            }
            !here
        });
        let shells: Vec<ShellIn> = root.shells.iter().map(|&s| shell(file, s, &mut omitted)).collect();
        let representation = reps.of_item.get(&root.entity).copied();
        let tolerance = representation.and_then(|r| reps.tolerance.get(&r)).copied().unwrap_or(reps.default);
        for s in &shells {
            seen.insert(s.entity);
            seen.extend(s.faces.iter().map(|f| f.0));
        }
        let source = body::Source {
            bounds: &BTreeSet::new(),
            entity: root.entity,
            shells: &shells,
            solid: root.kind == BodyKind::Solid,
            tol: tolerance,
            id: body_id(root.entity),
        };
        let made = body::build(&mut run, &source, &omitted, &mut seen)?;
        match made {
            Ok(b) => {
                let faces = b.faces.iter().map(|&n| (n, looks.face(file, n, root.entity))).collect();
                let inst = file.get(root.entity);
                run.step(root.entity, 0)?;
                out.bodies.push(StepBody {
                    extent_m: b.extent_m,
                    at_least_m: b.at_least_m,
                    at_most_m: b.at_most_m,
                    blind: b.blind,
                    turned: b.turned,
                    unsure: b.unsure,
                    entity: root.entity,
                    kind: root.kind,
                    name: inst.map(name_of).unwrap_or_default(),
                    representation,
                    body: b.body,
                    tolerance_m: tolerance,
                    omitted: b.omitted,
                    adjustments: b.adjustments,
                    approximations: b.approximations,
                    validation: b.validation,
                    faces,
                });
            }
            Err(mut left) => {
                let none = Cause::Malformed(Fail::Malformed { at: root.entity, what: "no_face" });
                out.empty.push(omission(file, root.entity, none, root.entity));
                out.empty.append(&mut left);
            }
        }
    }
    out.empty.append(&mut empty);
    out.unused = meta::unused(file, &seen);
    out.warnings = run.warnings;
    out.warnings.sort_by(|a, b| (a.entity, a.code).cmp(&(b.entity, b.code)));
    out.warnings.dedup_by(|a, b| a.entity == b.entity && a.code == b.code);
    Ok(out)
}
