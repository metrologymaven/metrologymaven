//! Entities of an IGES file to bodies, curves and points (spec node `IO.CAD.IGES.ENT`), the
//! bodies in the same model of faces that the STEP reader gives.
//!
//! [`build`] reads the entities, makes faces of them, joins loose faces, and lets the builder of
//! `IO.CAD.STEP.BREP` make the bodies from an instance graph in memory, so that ranges of edges,
//! seams, poles, trimming curves and checks have one place for both formats.
//!
//! - Lengths are the numbers of the file times its unit, divided by the model space scale.
//! - Transformations are applied and listed ([`IgesBuild::transforms`], D-132).
//! - Solids of the file (186) keep their shells and directions. Loose faces become a solid only
//!   where they close and enclose a volume; then the side of the material was derived
//!   ([`IgesBody::side_derived`]).
//! - Every directory entry has one [`Fate`]; what was not read has a [`LeftOut`] with its number,
//!   type and cause.
//!
//! What parameters and flags mean is `interpretation: provisional`: written from knowledge of
//! IGES 5.3 and compared with files of an independent program, not checked against the text of
//! the standard.

mod chart;
mod face;
mod geom;
mod graph;
mod join;
mod read;
mod surf;

use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, BTreeSet};

use fid_geo_cad::{CurveDef, Defect, DefectKind};
use fid_io_reg::{Budget, IoError};
use fid_io_step::brep::{AdjustmentCode, BodyKind, MAX_TRIM_M};
use fid_io_step::{build_bodies, BrepError, BrepOptions, StepBody};

use crate::{IgesFile, IgesParam, IgesText, IgesUnit, UnitSource};
use chart::{Chart, Hints, Moments};
use face::{back, turn, Face, Faces, Solid};
use geom::{grow, Mat, P3};
use graph::Graph;
use join::Joined;
use read::{Args, Read, Reader, Stop, Why};

/// Smallest and largest distance at which edges of loose faces are joined.
const JOIN_MIN_M: f64 = 1e-6;
const JOIN_MAX_M: f64 = 1e-5;
/// Results larger or smaller than this get a word.
const LARGE_M: f64 = 50.0;
const SMALL_M: f64 = 1e-4;

/// Options of [`build`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EntOptions {
    /// Limits and approximation of the builder of `IO.CAD.STEP.BREP`.
    pub brep: BrepOptions,
}

/// Why nothing was returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntError {
    /// The caller asked to stop.
    Cancelled,
    /// A limit of the budget.
    Limit(IoError),
    /// A limit of the builder of bodies.
    Brep(BrepError),
}

impl EntError {
    /// Stable code: `cancelled` or that of the limit.
    pub fn code(&self) -> &'static str {
        match self {
            EntError::Cancelled => "cancelled",
            EntError::Limit(e) => e.code(),
            EntError::Brep(e) => e.code(),
        }
    }
}

impl std::fmt::Display for EntError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            EntError::Cancelled => f.write_str("cancelled"),
            EntError::Limit(e) => write!(f, "{e}"),
            EntError::Brep(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for EntError {}

impl From<BrepError> for EntError {
    fn from(e: BrepError) -> EntError {
        match e {
            BrepError::Cancelled => EntError::Cancelled,
            BrepError::Limit(l) => EntError::Limit(l),
            other => EntError::Brep(other),
        }
    }
}

/// An entity that is not in the result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// Its directory entry.
    pub entity: u32,
    /// Its type number.
    pub type_number: i32,
    /// Its form number.
    pub form: i32,
    /// `unsupported`, `malformed`, `dangling`, `transform_invalid`, `geometry_refused`,
    /// `no_boundary`, `no_curve_in_space`, `loop_open`, `not_built`, `owner_left_out`,
    /// `in_subfigure`, `in_assembly`, `parameter_curve`, `construction_geometry` or `not_reached`.
    pub cause: &'static str,
    /// More about the cause, or empty.
    pub detail: &'static str,
    /// The directory entry to blame.
    pub because: u32,
}

/// What became of a directory entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// Used by the body at this place of [`IgesBuild::bodies`].
    Body(usize),
    /// At this place of [`IgesBuild::curves`], or part of it.
    Curve(usize),
    /// At this place of [`IgesBuild::points`].
    Point(usize),
    /// Describes other entities: a transformation, a colour, a property, a group, a view.
    Companion,
    /// At this place of [`IgesBuild::left_out`].
    LeftOut(usize),
}

/// Something that a person should know about the result.
#[derive(Debug, Clone, PartialEq)]
pub struct IgesWarning {
    /// Stable code (closed list, IO.CAD.IGES.ENT Design).
    pub code: &'static str,
    /// The directory entry it is about, or `None` for the file.
    pub entity: Option<u32>,
    /// The numbers it is about.
    pub values: Vec<f64>,
}

/// A body with what is to be said about it. Entity numbers in it are those of [`StepBody`]
/// turned into directory entries.
#[derive(Debug, Clone, PartialEq)]
pub struct IgesBody {
    /// The solid (186), or the first of the faces.
    pub entity: u32,
    /// Its label in the file, untrusted.
    pub label: IgesText,
    /// Blanked in the file.
    pub blanked: bool,
    /// The solid was made from loose faces, so the side of its material was derived.
    pub side_derived: bool,
    /// Edges with one face.
    pub open_edges: u64,
    /// The largest distance between edges that were joined, metres.
    pub largest_gap_m: f64,
    /// The faces of the file in it.
    pub faces: Vec<u32>,
    /// The body with its notes. The label of a face in it is `#` and its directory entry; other
    /// labels have numbers above those of the file.
    pub built: StepBody,
}

/// One curve of a run of curves.
#[derive(Debug, Clone, PartialEq)]
pub struct CurvePart {
    /// The directory entry it comes from.
    pub entity: u32,
    /// The curve, metres.
    pub curve: CurveDef,
    /// It runs forward over this range.
    pub range: [f64; 2],
    /// Its ends, metres.
    pub ends: [[f64; 3]; 2],
}

/// A curve that belongs to no face.
#[derive(Debug, Clone, PartialEq)]
pub struct IgesCurve {
    pub entity: u32,
    /// Untrusted.
    pub label: IgesText,
    pub blanked: bool,
    /// One part follows the other.
    pub parts: Vec<CurvePart>,
}

/// Points of one entity that belongs to no face, metres.
#[derive(Debug, Clone, PartialEq)]
pub struct IgesPoints {
    pub entity: u32,
    /// Untrusted.
    pub label: IgesText,
    pub blanked: bool,
    pub points: Vec<[f64; 3]>,
}

/// The result of [`build`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct IgesBuild {
    /// Solids first, then surface models, each by their first entity.
    pub bodies: Vec<IgesBody>,
    pub curves: Vec<IgesCurve>,
    pub points: Vec<IgesPoints>,
    /// By directory entry.
    pub left_out: Vec<LeftOut>,
    /// What became of each directory entry of the file.
    pub fates: BTreeMap<u32, Fate>,
    /// Entries whose type or form is not read, by type number.
    pub unsupported: BTreeMap<i32, u64>,
    /// Entries that describe others, by type number.
    pub companions: BTreeMap<i32, u64>,
    /// The matrices that were applied to an entity, its own first.
    pub transforms: BTreeMap<u32, Vec<u32>>,
    /// Metres per unit of the file, the model space scale included.
    pub metres_per_unit: f64,
    pub warnings: Vec<IgesWarning>,
}

fn is_surface(t: i32) -> bool {
    matches!(t, 108 | 114 | 118 | 120 | 122 | 128 | 140 | 190 | 192 | 194 | 196 | 198)
}

fn is_curve(t: i32) -> bool {
    matches!(t, 100 | 102 | 104 | 106 | 110 | 112 | 126)
}

/// Types that describe other entities and have no geometry of their own.
fn is_companion(t: i32) -> bool {
    matches!(
        t,
        0 | 123
            | 124
            | 132
            | 302
            | 304
            | 306
            | 310
            | 312
            | 314
            | 316
            | 320
            | 322
            | 402
            | 404
            | 406
            | 410
            | 416
            | 502
            | 504
    )
}

/// The entities that the geometry of `de` consists of.
fn parts_of(file: &IgesFile, de: u32) -> Vec<u32> {
    let (Some(d), Some(p)) = (file.directory.get(&de), file.params.get(&de)) else { return Vec::new() };
    let n = |i: usize| p.get(i).and_then(IgesParam::as_int).unwrap_or(0);
    let count = |i: usize| usize::try_from(n(i)).map_or(0, |c| c.min(p.len()));
    let mut at: Vec<usize> = match d.entity_type {
        102 => (1..=count(0)).collect(),
        108 | 140 => vec![4],
        118 | 120 => vec![0, 1],
        122 | 130 => vec![0],
        141 => {
            let mut v = vec![2];
            let mut at = 4;
            for _ in 0..count(3) {
                let k = count(at + 2);
                v.push(at);
                v.extend(at + 3..at + 3 + k);
                at += 3 + k;
                if at > p.len() {
                    break;
                }
            }
            v
        }
        142 => vec![1, 2, 3],
        143 => std::iter::once(1).chain(3..3 + count(2)).collect(),
        144 => [0, 3].into_iter().chain(4..4 + count(2)).collect(),
        // Assemblies: boolean trees, solid instances and solid assemblies; subfigures.
        180 => (1..=count(0)).collect(),
        182 => vec![1],
        184 => (1..=count(0)).collect(),
        186 => std::iter::once(0).chain((0..count(2)).map(|i| 3 + 2 * i)).collect(),
        190 | 192 | 194 | 198 => vec![0, 1, 2, 3, 4],
        196 => vec![0, 2, 3],
        308 => (3..3 + count(2)).collect(),
        430 => vec![0],
        504 => (0..count(0)).flat_map(|i| [1, 2, 4].map(|k| 5 * i + k)).collect(),
        508 => {
            let mut v = Vec::new();
            let mut at = 1;
            for _ in 0..count(0) {
                v.push(at + 1);
                let k = count(at + 4);
                v.extend((0..k).map(|i| at + 6 + 2 * i));
                at += 5 + 2 * k;
                if at > p.len() {
                    break;
                }
            }
            v
        }
        510 => std::iter::once(0).chain(3..3 + count(1)).collect(),
        514 => (0..count(0)).map(|i| 1 + 2 * i).collect(),
        _ => Vec::new(),
    };
    // Sizes of quadrics are numbers and not pointers.
    if matches!(d.entity_type, 190) {
        at.truncate(3);
    }
    let real = |i: &usize| matches!(p.get(*i), Some(IgesParam::Real(..)));
    at.retain(|i| !real(i));
    at.into_iter()
        .filter_map(|i| u32::try_from(n(i)).ok())
        .filter(|c| *c != 0 && *c != de && file.directory.contains_key(c))
        .collect()
}

/// The state of a run.
struct Run<'a, 'b> {
    reader: Reader<'a>,
    opts: &'a EntOptions,
    body_id: &'b dyn Fn(u32) -> [u8; 16],
    out: IgesBuild,
    last: u32,
}

/// A loose face with its place in the parameter plane settled.
struct Loose {
    face: Face,
    outer: Option<usize>,
    /// Its part of the volume, about the middle of all loose faces.
    volume: Option<f64>,
    area: f64,
    /// The body of the face alone, to look at it from a point.
    alone: StepBody,
    hints: Hints,
    /// The solid it was in, when that did not close.
    solid: Option<u32>,
    /// Turned to run its edges against its neighbours.
    turned: bool,
}

/// Bodies, curves and points of `file` (REQ-IO.CAD.IGES.ENT-001 to -015). `body_id` gives the ID
/// of the body of a directory entry; `cancel` says whether to stop.
pub fn build(
    file: &IgesFile,
    opts: &EntOptions,
    body_id: &dyn Fn(u32) -> [u8; 16],
    budget: &mut Budget,
    cancel: &dyn Fn() -> bool,
) -> Result<IgesBuild, EntError> {
    let mut out = IgesBuild::default();
    let k = size(file, &mut out.warnings);
    out.metres_per_unit = k;
    let last = file.directory.keys().next_back().copied().unwrap_or(0);
    let mut run = Run { reader: Reader::new(file, k, budget, cancel), opts, body_id, out, last };
    run.all()?;
    Ok(run.out)
}

/// Metres per unit of the file, with a word where the global section is odd.
fn size(file: &IgesFile, warnings: &mut Vec<IgesWarning>) -> f64 {
    let mut warn = |code, values| warnings.push(IgesWarning { code, entity: None, values });
    let scale = match file.global.param(13) {
        None | Some(IgesParam::Default) => 1.0,
        Some(p) => match p.as_f64() {
            Some(s) if s > 0.0 && s.is_finite() => {
                if s != 1.0 {
                    warn("model_space_scale", vec![s]);
                }
                s
            }
            other => {
                warn("scale_invalid", other.into_iter().collect());
                1.0
            }
        },
    };
    let unit = file.units.unit();
    if file.units.source() == UnitSource::Flag {
        if let Some(IgesParam::Str(t)) = file.global.param(15) {
            if let Some(named) = IgesUnit::from_name(t.raw()).filter(|u| *u != unit) {
                warn("unit_contradicted", vec![unit.factor_m(), named.factor_m()]);
            }
        }
    }
    unit.factor_m() / scale
}

impl Run<'_, '_> {
    fn all(&mut self) -> Result<(), EntError> {
        let file = self.reader.file;
        let mut held: BTreeMap<u32, u32> = BTreeMap::new();
        for &de in file.directory.keys() {
            self.reader.step(64)?;
            for c in parts_of(file, de) {
                held.entry(c).or_insert(de);
            }
        }
        let mut all = Faces::default();
        let mut solids: Vec<Solid> = Vec::new();
        let mut loose: Vec<(Face, Option<u32>)> = Vec::new();
        for (&de, d) in &file.directory {
            if held.contains_key(&de) {
                continue;
            }
            let t = d.entity_type;
            // Geometry that only helped to construct the rest.
            if d.status.entity_use == 6 && (is_surface(t) || matches!(t, 143 | 144 | 186 | 510 | 514)) {
                self.leave(de, "construction_geometry", "", de);
                continue;
            }
            if t == 186 {
                match self.reader.solid(de, &mut all) {
                    Ok(s) => solids.push(s),
                    Err(e) => self.refuse(de, e)?,
                }
            } else if matches!(t, 510 | 514) {
                match self.reader.shell(de, &mut all) {
                    Ok(s) => solids.push(s),
                    Err(e) => self.refuse(de, e)?,
                }
            } else if matches!(t, 143 | 144) || is_surface(t) {
                match self.reader.face(de, &mut all) {
                    Ok(f) => loose.push((f, None)),
                    Err(e) => self.refuse(de, e)?,
                }
            }
        }
        loose.extend(self.solids(&all, solids)?);
        let loose = self.alone(&all, loose)?;
        self.join(&all, loose)?;
        self.curves_and_points(&held)?;
        self.rest(&held);
        self.finish(&held);
        Ok(())
    }

    fn type_of(&self, de: u32) -> (i32, i32) {
        self.reader.file.directory.get(&de).map_or((0, 0), |d| (d.entity_type, d.form))
    }

    fn label(&self, de: u32) -> IgesText {
        self.reader.file.directory.get(&de).map(|d| d.label.clone()).unwrap_or_default()
    }

    fn warn(&mut self, code: &'static str, entity: Option<u32>, values: Vec<f64>) {
        self.out.warnings.push(IgesWarning { code, entity, values });
    }

    fn leave(&mut self, entity: u32, cause: &'static str, detail: &'static str, because: u32) {
        if self.out.fates.contains_key(&entity) {
            return;
        }
        if !self.reader.file.directory.contains_key(&entity) {
            // A face of a shell that the file does not have: the shell is the one to name.
            self.warn("dangling", Some(because), vec![f64::from(entity)]);
            return;
        }
        let (type_number, form) = self.type_of(entity);
        if cause == "unsupported" && because == entity {
            *self.out.unsupported.entry(type_number).or_insert(0) += 1;
        }
        self.out.fates.insert(entity, Fate::LeftOut(self.out.left_out.len()));
        self.out.left_out.push(LeftOut { entity, type_number, form, cause, detail, because });
    }

    /// Leaves out what could not be read, with its parts, or ends the run.
    fn refuse(&mut self, de: u32, e: Stop) -> Result<(), EntError> {
        match e {
            Stop::Fatal(e) => Err(e),
            Stop::Out(Why { cause, detail, because }) => {
                self.leave(de, cause, detail, because);
                Ok(())
            }
        }
    }

    /// The sides are decided here ([`sides`]), so the builder leaves them as they are.
    fn brep(&self) -> BrepOptions {
        BrepOptions { turn: false, ..self.opts.brep.clone() }
    }

    /// Builds the graph with the builder of STEP bodies.
    fn bodies(&mut self, g: Graph<'_>, tol: f64) -> Result<(Vec<StepBody>, BTreeMap<u64, u32>), EntError> {
        let (file, header, origin) = g.finish(tol);
        let id = |n: u64| (self.body_id)(origin.get(&n).copied().unwrap_or(0));
        let made = build_bodies(&file, &header, &self.brep(), &id, self.reader.budget, self.reader.cancel)?;
        Ok((made.bodies, origin))
    }

    fn tolerance(&self) -> f64 {
        let r = self.reader.file.global.min_resolution().unwrap_or(0.0) * self.reader.k;
        if r.is_finite() {
            r.clamp(JOIN_MIN_M, JOIN_MAX_M)
        } else {
            JOIN_MIN_M
        }
    }

    /// Builds the solids of the file. The faces of those that do not close come back.
    fn solids(&mut self, all: &Faces, solids: Vec<Solid>) -> Result<Vec<(Face, Option<u32>)>, EntError> {
        let mut back_out = Vec::new();
        let mut todo = solids;
        // A second round for solids that were inside out.
        for round in 0..2 {
            if todo.is_empty() {
                break;
            }
            let tol = self.tolerance();
            let mut g = Graph::new(all, self.last);
            let mut of: BTreeMap<u64, usize> = BTreeMap::new();
            for (i, s) in todo.iter().enumerate() {
                let shells: Vec<u64> = s
                    .shells
                    .iter()
                    .map(|faces| {
                        let numbers: Vec<u64> = faces.iter().map(|f| g.face(f, None).0).collect();
                        g.shell(&numbers, true, s.de)
                    })
                    .collect();
                of.insert(g.solid(&shells, s.de), i);
            }
            let (bodies, origin) = self.bodies(g, tol)?;
            let mut made: BTreeMap<usize, StepBody> =
                bodies.into_iter().filter_map(|b| Some((*of.get(&b.entity)?, b))).collect();
            let mut again = Vec::new();
            for (i, mut s) in todo.into_iter().enumerate() {
                let built = made.remove(&i);
                let sound = built.as_ref().is_some_and(|b| {
                    s.lost.is_empty()
                        && !s.free
                        && b.omitted.is_empty()
                        && defects(b) == 0
                        && !b.adjustments.iter().any(|a| {
                            matches!(a.code, AdjustmentCode::ShellNotClosed | AdjustmentCode::EdgeSharedByMany)
                        })
                });
                let sides = match built.as_ref().filter(|_| sound) {
                    Some(b) => sides(b, &mut || self.reader.step(0))?,
                    None => Sides::Wrong,
                };
                match (built, sides) {
                    (Some(b), Sides::Right) => {
                        if round > 0 {
                            self.warn("solid_inside_out", Some(s.de), Vec::new());
                        }
                        let faces = s.shells.iter().flatten().map(|f| f.de).collect();
                        self.add(b, &origin, s.de, faces, s.blanked, &s.entities, None);
                    }
                    (Some(_), Sides::Turned) if round == 0 => {
                        s.shells.iter_mut().flatten().for_each(turn);
                        again.push(s);
                    }
                    _ => {
                        if !s.free {
                            self.warn("solid_rejoined", Some(s.de), Vec::new());
                        }
                        for (de, w) in std::mem::take(&mut s.lost) {
                            self.leave(de, w.cause, w.detail, w.because);
                        }
                        self.out.transforms.extend(self.reader.moved.get(&s.de).map(|m| (s.de, m.clone())));
                        for mut f in s.shells.into_iter().flatten() {
                            f.entities.extend(&s.entities);
                            f.blanked = s.blanked;
                            back_out.push((f, Some(s.de)));
                        }
                    }
                }
            }
            todo = again;
        }
        Ok(back_out)
    }

    /// Builds each loose face by itself, and turns its loops so that the face is on their left.
    fn alone(&mut self, all: &Faces, faces: Vec<(Face, Option<u32>)>) -> Result<Vec<Loose>, EntError> {
        if faces.is_empty() {
            return Ok(Vec::new());
        }
        let mut g = Graph::new(all, self.last);
        let mut shells: BTreeMap<u64, usize> = BTreeMap::new();
        let mut loops: Vec<Vec<u64>> = Vec::with_capacity(faces.len());
        for (i, (f, _)) in faces.iter().enumerate() {
            let (n, l) = g.face(f, None);
            loops.push(l);
            shells.insert(g.shell(&[n], false, f.de), i);
        }
        let (bodies, _) = {
            let (file, header, origin) = g.finish(self.tolerance());
            // The joined body is looked at; here only its faces are wanted.
            let only = BrepOptions { check: false, ..self.brep() };
            let made = build_bodies(&file, &header, &only, &|_| [0; 16], self.reader.budget, self.reader.cancel)?;
            for o in &made.empty {
                // The shell itself says only that it has no face.
                if o.detail == "no_face" || o.type_name.ends_with("SHELL") {
                    continue;
                }
                if let Some(&de) = origin.get(&o.entity) {
                    let because = origin.get(&o.because).copied().filter(|&b| b != 0).unwrap_or(de);
                    let detail = if o.detail.is_empty() { o.cause } else { o.detail };
                    self.leave(de, "not_built", detail, because);
                }
            }
            (made.bodies, origin)
        };
        let mut made: BTreeMap<usize, StepBody> =
            bodies.into_iter().filter_map(|b| Some((*shells.get(&b.entity)?, b))).collect();
        let origin = middle(made.values());
        let mut out = Vec::with_capacity(made.len());
        for (i, (mut face, solid)) in faces.into_iter().enumerate() {
            self.reader.step(0)?;
            let Some(alone) = made.remove(&i) else {
                self.leave(face.de, "not_built", "", face.de);
                continue;
            };
            let hints = Hints { holes_only: face.holes_only, span: face.surf.span };
            let chart = Chart::new(&alone.body, 0, &hints);
            let (mut outer, mut volume, mut area) = (None, None, 0.0);
            match &chart {
                Some(c) => {
                    if !c.certain {
                        self.warn("direction_from_file", Some(face.de), Vec::new());
                    }
                    // The body names a loop by its number in the graph.
                    let numbers = loops.get(i).map_or(&[][..], Vec::as_slice);
                    let place = |k: usize| {
                        let l = alone.body.loops().get(k)?.id().to_string();
                        let n: u64 = l.trim_matches('"').strip_prefix('#')?.parse().ok()?;
                        numbers.iter().position(|&x| x == n)
                    };
                    for (k, &flip) in c.flips.iter().enumerate() {
                        if let (true, Some(l)) = (flip, place(k).and_then(|p| face.loops.get_mut(p))) {
                            back(l);
                        }
                    }
                    outer = c.outer.and_then(place);
                    volume = c.volume(origin);
                    area = c.area().unwrap_or(0.0);
                }
                None => self.warn("direction_from_file", Some(face.de), Vec::new()),
            }
            out.push(Loose { face, outer, volume, area, alone, hints, solid, turned: false });
        }
        Ok(out)
    }

    /// The group (402) of each face, where a group holds nothing but faces.
    fn groups(&self) -> BTreeMap<u32, u32> {
        let file = self.reader.file;
        let mut out = BTreeMap::new();
        for (&de, d) in &file.directory {
            if d.entity_type != 402 || !matches!(d.form, 1 | 7 | 14 | 15) {
                continue;
            }
            let Some(p) = file.params.get(&de) else { continue };
            let n = p.first().and_then(IgesParam::as_int).and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
            for m in p.iter().skip(1).take(n) {
                if let Some(m) = m.as_int().and_then(|m| u32::try_from(m).ok()) {
                    out.entry(m).or_insert(de);
                }
            }
        }
        out
    }

    /// Joins loose faces: first those of one solid or one group, then what is left open. Which
    /// shell is a void of which is settled at the end, over all of them.
    fn join(&mut self, all: &Faces, loose: Vec<Loose>) -> Result<(), EntError> {
        let groups = self.groups();
        // By blanked, then what holds them together: solid, group, or the file.
        let mut pools: BTreeMap<(bool, u8, u32), Vec<Loose>> = BTreeMap::new();
        for l in loose {
            let key = match (l.solid, groups.get(&l.face.de)) {
                (Some(s), _) => (l.face.blanked, 0, s),
                (_, Some(&g)) => (l.face.blanked, 1, g),
                _ => (l.face.blanked, 2, 0),
            };
            pools.entry(key).or_default().push(l);
        }
        let several = pools.keys().filter(|k| k.1 != 0).count() > 1;
        let mut done: BTreeMap<bool, Gathered> = BTreeMap::new();
        let mut left: BTreeMap<bool, Vec<Loose>> = BTreeMap::new();
        for ((blanked, kind, holder), pool) in pools {
            // The open faces of a solid stay by themselves; those of a group may have their
            // neighbours in another.
            let last = kind == 0 || !several;
            let rest = self.pool(all, pool, last, (kind, holder), done.entry(blanked).or_default())?;
            left.entry(blanked).or_default().extend(rest);
        }
        for (blanked, mut pool) in left {
            pool.sort_by_key(|l| l.face.de);
            self.pool(all, pool, true, (2, 0), done.entry(blanked).or_default())?;
        }
        for (_, mut g) in done {
            self.nest(&mut g)?;
            self.emit(&g)?;
        }
        Ok(())
    }

    /// Joins the faces of a pool into `done`. The faces of open parts come back unless this is
    /// their `last` chance.
    fn pool(
        &mut self,
        all: &Faces,
        pool: Vec<Loose>,
        last: bool,
        key: (u8, u32),
        done: &mut Gathered,
    ) -> Result<Vec<Loose>, EntError> {
        if pool.is_empty() {
            return Ok(pool);
        }
        let faces: Vec<&Face> = pool.iter().map(|l| &l.face).collect();
        let mut best: Option<(usize, f64, Joined)> = None;
        for tol in [self.tolerance(), JOIN_MAX_M] {
            if best.as_ref().is_some_and(|b| b.0 == 0 || b.1 == tol) {
                break;
            }
            let reader = &mut self.reader;
            let j = join::join(all, &faces, tol, &mut |bytes| reader.step(bytes))?;
            let open = j.parts.iter().filter(|p| !p.closed).map(|p| p.faces.len()).sum();
            if best.as_ref().map_or(true, |b| open < b.0) {
                best = Some((open, tol, j));
            }
        }
        let Some((_, tol, mut j)) = best else { return Ok(pool) };
        let model = done.models;
        done.models += 1;
        let (e0, v0) = (done.all.edges.len(), done.all.vertices.len());
        done.all.vertices.append(&mut j.all.vertices);
        done.all.edges.extend(std::mem::take(&mut j.all.edges).into_iter().map(|mut e| {
            e.ends = e.ends.map(|v| v + v0);
            e
        }));
        let mut pool: Vec<Option<Loose>> = pool.into_iter().map(Some).collect();
        for part in std::mem::take(&mut j.parts) {
            let turned = |i: usize| j.turned.get(i) == Some(&true);
            let members = || part.faces.iter().filter_map(|&i| pool.get(i)?.as_ref().map(|l| (i, l)));
            let volume =
                members().map(|(i, l)| Some(l.volume? * if turned(i) { -1.0 } else { 1.0 })).sum::<Option<f64>>();
            let area: f64 = members().map(|(_, l)| l.area).sum();
            let mut boxes = [[[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]]; 2];
            for (_, l) in members() {
                for (all, one) in boxes.iter_mut().zip([l.alone.at_least_m, l.alone.at_most_m]) {
                    one.iter().flat_map(|(lo, hi)| [lo, hi]).for_each(|p| grow(all, *p));
                }
            }
            let [bounds, most] = boxes;
            // A face that lost a loop is another face, whatever closes round it.
            let whole = members().all(|(i, l)| j.loops.get(i).is_some_and(|n| n.len() == l.face.loops.len()));
            let volume = volume.filter(|v| part.closed && whole && v.abs() > tol * area);
            if volume.is_none() && !last {
                continue;
            }
            let mut faces = Vec::with_capacity(part.faces.len());
            for &i in &part.faces {
                let Some(mut l) = pool.get_mut(i).and_then(Option::take) else { continue };
                let mut loops = j.loops.get_mut(i).map(std::mem::take).unwrap_or_default();
                loops.iter_mut().flatten().for_each(|u| u.edge += e0);
                if loops.len() != l.face.loops.len() {
                    l.outer = None;
                    self.warn("loop_vanished", Some(l.face.de), Vec::new());
                }
                l.face.loops = loops;
                l.face.settle_seams(&done.all);
                l.outer = l.outer.filter(|&o| o < l.face.loops.len());
                l.turned = turned(i);
                faces.push(done.faces.len());
                done.faces.push(l);
            }
            done.shells.push(Shell {
                faces,
                model: volume.is_none().then_some(model),
                inward: volume.is_some_and(|v| v < 0.0),
                volume: volume.map_or(0.0, f64::abs),
                bounds,
                most,
                inside: Vec::new(),
                tol,
                gap: j.gap,
                open_edges: part.open_edges,
                shared_by_many: j.shared_by_many,
                key,
            });
        }
        Ok(pool.into_iter().flatten().collect())
    }

    /// Finds which closed shells lie inside which others.
    fn nest(&mut self, g: &mut Gathered) -> Result<(), EntError> {
        let mut found: Vec<(usize, usize)> = Vec::new();
        let mut undecided: Vec<(usize, usize)> = Vec::new();
        let closed = |s: &&Shell| s.model.is_none();
        for (a, outer) in g.shells.iter().enumerate().filter(|(_, s)| closed(s)) {
            let mut skin = None;
            for (b, inner) in g.shells.iter().enumerate().filter(|(_, s)| closed(s)) {
                let within =
                    (0..3).all(|k| inner.bounds[0][k] >= outer.most[0][k] && inner.bounds[1][k] <= outer.most[1][k]);
                if a == b || !within || inner.volume >= outer.volume {
                    continue;
                }
                let skin = skin.get_or_insert_with(|| {
                    Skin::new(outer.faces.iter().map(|&i| {
                        let l = g.faces.get(i)?;
                        Some((Chart::new(&l.alone.body, 0, &l.hints)?, l.turned))
                    }))
                });
                // Points of the inner shell until one is clearly inside or outside.
                let points = inner.faces.iter().filter_map(|&i| g.faces.get(i)).flat_map(|l| {
                    let edges = l.alone.body.vertices().iter().map(|v| v.point()).take(2);
                    edges.chain(l.face.surf.srf.normal().map(|n| n.0).filter(|_| l.face.loops.is_empty()))
                });
                let mut seen = None;
                for q in points.take(8) {
                    self.reader.step(0)?;
                    seen = match skin {
                        Some(s) => s.holds(q, &mut || self.reader.step(0))?,
                        None => None,
                    };
                    if seen.is_some() {
                        break;
                    }
                }
                match seen {
                    Some(true) => found.push((a, b)),
                    Some(false) => {}
                    None => undecided.push((a, b)),
                }
            }
        }
        for (a, b) in undecided {
            let of = |i: usize| {
                let faces = g.shells.get(i).map_or(&[][..], |s| s.faces.as_slice());
                faces.iter().filter_map(|&i| g.faces.get(i)).map(|l| l.face.de).min().unwrap_or(0)
            };
            self.warn("void_undecided", Some(of(a)), vec![f64::from(of(b))]);
        }
        for (a, b) in found {
            if let Some(s) = g.shells.get_mut(b) {
                s.inside.push(a);
            }
        }
        Ok(())
    }

    /// Builds the bodies of joined faces, those with one tolerance together.
    fn emit(&mut self, g: &Gathered) -> Result<(), EntError> {
        // Each body as its shells: the outer one and its voids, or the open ones of a pool.
        let mut plans: Vec<(bool, Vec<&Shell>)> = Vec::new();
        let mut models: BTreeMap<usize, Vec<&Shell>> = BTreeMap::new();
        for (i, s) in g.shells.iter().enumerate() {
            match s.model {
                Some(m) => models.entry(m).or_default().push(s),
                None if s.inside.len() % 2 == 0 => {
                    let voids =
                        g.shells.iter().filter(|v| v.inside.len() == s.inside.len() + 1 && v.inside.contains(&i));
                    plans.push((true, std::iter::once(s).chain(voids).collect()));
                }
                None => {}
            }
        }
        plans.extend(models.into_values().map(|m| (false, m)));
        let tol = |p: &(bool, Vec<&Shell>)| p.1.iter().map(|s| s.tol).fold(0.0, f64::max);
        let mut tols: Vec<f64> = plans.iter().map(tol).collect();
        tols.sort_by(f64::total_cmp);
        tols.dedup();
        for t in tols {
            self.build_plans(g, plans.iter().filter(|p| tol(p) == t).collect(), t)?;
        }
        Ok(())
    }

    fn build_plans(&mut self, all: &Gathered, plans: Vec<&(bool, Vec<&Shell>)>, tol: f64) -> Result<(), EntError> {
        let mut g = Graph::new(&all.all, self.last);
        let mut made: BTreeMap<u64, &(bool, Vec<&Shell>)> = BTreeMap::new();
        let members = |s: &&Shell| s.faces.iter().filter_map(|&i| all.faces.get(i)).collect::<Vec<&Loose>>();
        let first = |s: &[&Shell]| s.iter().flat_map(members).map(|l| l.face.de).min().unwrap_or(0);
        for plan in plans {
            let (solid, shells) = plan;
            let mut numbers = Vec::with_capacity(shells.len());
            for (k, s) in shells.iter().enumerate() {
                // Outwards; the faces of a void look into it, away from the material.
                let over = *solid && s.inward != (k > 0);
                let faces: Vec<u64> = members(s)
                    .into_iter()
                    .map(|l| {
                        let mut f = l.face.clone();
                        if l.turned != over {
                            turn(&mut f);
                        }
                        g.face(&f, l.outer).0
                    })
                    .collect();
                numbers.push(g.shell(&faces, *solid, first(&[s])));
            }
            let de = first(shells);
            made.insert(if *solid { g.solid(&numbers, de) } else { g.model(&numbers, de) }, plan);
        }
        let (bodies, origin) = self.bodies(g, tol)?;
        for b in bodies {
            let Some((solid, shells)) = made.get(&b.entity) else { continue };
            let entity = first(shells);
            let mut b = b;
            if *solid && sides(&b, &mut || self.reader.step(0))? != Sides::Right {
                self.warn("side_undecided", Some(entity), Vec::new());
                b.kind = BodyKind::SurfaceModel;
            }
            if shells.first().is_some_and(|o| *solid && shells.iter().any(|v| v.key != o.key)) {
                // Two parts, one inside the other, look the same.
                self.warn("void_from_another_group", Some(entity), Vec::new());
            }
            let inside: Vec<&Loose> = shells.iter().flat_map(members).collect();
            let mut faces: Vec<u32> = inside.iter().map(|l| l.face.de).collect();
            faces.sort_unstable();
            let used: BTreeSet<u32> = inside.iter().flat_map(|l| l.face.entities.iter().copied()).collect();
            let blanked = inside.first().is_some_and(|l| l.face.blanked);
            let open_edges = shells.iter().map(|s| s.open_edges as u64).sum();
            let many = shells.iter().map(|s| s.shared_by_many).max().unwrap_or(0);
            if !solid {
                self.warn("material_side_unknown", Some(entity), vec![open_edges as f64]);
            }
            if many > 0 {
                self.warn("edge_shared_by_many", Some(entity), vec![many as f64]);
            }
            let gap = shells.iter().map(|s| s.gap).fold(0.0, f64::max);
            self.add(b, &origin, entity, faces, blanked, &used, Some((open_edges, gap)));
        }
        Ok(())
    }

    /// Takes a body into the result. `joined` holds the open edges and the largest gap of one
    /// made from loose faces.
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        mut built: StepBody,
        origin: &BTreeMap<u64, u32>,
        entity: u32,
        faces: Vec<u32>,
        blanked: bool,
        used: &BTreeSet<u32>,
        joined: Option<(u64, f64)>,
    ) {
        let place = self.out.bodies.len();
        let de = |n: u64| origin.get(&n).copied().map_or(0, u64::from);
        built.entity = u64::from(entity);
        for o in &mut built.omitted {
            o.entity = de(o.entity);
            o.because = de(o.because);
        }
        let (mut open, largest_gap_m) = joined.unwrap_or((0, 0.0));
        for a in &mut built.adjustments {
            if a.code == AdjustmentCode::ShellNotClosed {
                open += a.value.map_or(1, |v| v as u64);
            }
            a.entity = de(a.entity);
        }
        let wrong = defects(&built);
        let (off, farthest) = edges_off(&built);
        if wrong + off > 0 {
            self.warn("edges_off_surface", Some(entity), vec![(wrong + off) as f64, farthest]);
        }
        let off: Vec<f64> =
            built.approximations.values().filter(|a| a.max_dev_m > a.tolerance_m).map(|a| a.max_dev_m).collect();
        if !off.is_empty() {
            let farthest = off.iter().fold(0.0, |m, &x| if x > m { x } else { m });
            self.warn("approximated", Some(entity), vec![off.len() as f64, farthest]);
        }
        if open > 0 || wrong > 0 || !built.omitted.is_empty() {
            built.kind = BodyKind::SurfaceModel;
        }
        let lost: Vec<(u32, &'static str)> = built
            .omitted
            .iter()
            .filter_map(|o| Some((u32::try_from(o.entity).ok()?, if o.detail.is_empty() { o.cause } else { o.detail })))
            .collect();
        for (n, detail) in lost {
            self.leave(n, "not_built", detail, n);
        }
        for &n in used {
            if !is_companion(self.type_of(n).0) || matches!(self.type_of(n).0, 123 | 502 | 504) {
                self.out.fates.entry(n).or_insert(Fate::Body(place));
            }
        }
        let solid = built.kind == BodyKind::Solid;
        self.out.bodies.push(IgesBody {
            entity,
            label: self.label(entity),
            blanked,
            side_derived: joined.is_some() && solid,
            open_edges: open,
            largest_gap_m,
            faces,
            built,
        });
    }

    /// Curves and points that no other entity holds.
    fn curves_and_points(&mut self, held: &BTreeMap<u32, u32>) -> Result<(), EntError> {
        let file = self.reader.file;
        for (&de, d) in &file.directory {
            let t = d.entity_type;
            if held.contains_key(&de) || !(is_curve(t) || t == 116) {
                continue;
            }
            // A curve in a parameter plane, and what an entity that is not read consists of.
            if d.status.entity_use == 5 {
                self.leave(de, "parameter_curve", "", de);
                continue;
            }
            if d.status.entity_use == 6 {
                self.leave(de, "construction_geometry", "", de);
                continue;
            }
            if matches!(d.status.subordinate, 1 | 3) {
                self.leave(de, "owner_left_out", "", de);
                continue;
            }
            self.reader.trace.clear();
            let (label, blanked) = (d.label.clone(), d.status.blank == 1);
            if t == 116 || (t == 106 && matches!(d.form, 1..=3)) {
                match self.points(de) {
                    Ok(points) => {
                        self.out.fates.insert(de, Fate::Point(self.out.points.len()));
                        self.out.points.push(IgesPoints { entity: de, label, blanked, points });
                    }
                    Err(e) => self.refuse(de, e)?,
                }
                continue;
            }
            let made = self.reader.curve(de, de, &Mat::ONE, false, 0).and_then(|pieces| {
                let parts: Vec<CurvePart> = pieces
                    .iter()
                    .filter_map(|p| {
                        let (curve, range) = p.def()?;
                        Some(CurvePart { entity: p.from, curve, range, ends: [p.start(), p.end()] })
                    })
                    .collect();
                if parts.is_empty() || parts.len() != pieces.len() {
                    return read::out("malformed", "curve_without_length", de);
                }
                Ok(parts)
            });
            match made {
                Ok(parts) => {
                    let place = self.out.curves.len();
                    for n in std::mem::take(&mut self.reader.trace) {
                        if !is_companion(self.type_of(n).0) {
                            self.out.fates.entry(n).or_insert(Fate::Curve(place));
                        }
                    }
                    self.out.curves.push(IgesCurve { entity: de, label, blanked, parts });
                }
                Err(e) => self.refuse(de, e)?,
            }
        }
        Ok(())
    }

    fn points(&mut self, de: u32) -> Read<Vec<P3>> {
        if self.type_of(de).0 == 116 {
            return Ok(vec![self.reader.point_entity(de, de, &Mat::ONE)?]);
        }
        let (_, a): (_, Args<'_>) = self.reader.get(de, de)?;
        let m = self.reader.matrix(de)?;
        self.reader.points(&a, &m)
    }

    /// Gives every entry that has none a fate.
    fn rest(&mut self, held: &BTreeMap<u32, u32>) {
        let file = self.reader.file;
        // Where the way up from an entry ends, so that a long chain is climbed once.
        let mut tops: BTreeMap<u32, u32> = BTreeMap::new();
        // What is not read has a name before its parts do.
        for (&de, d) in &file.directory {
            let t = d.entity_type;
            let known =
                is_curve(t) || is_surface(t) || is_companion(t) || matches!(t, 116 | 141..=144 | 186 | 508 | 510 | 514);
            if !known {
                self.leave(de, "unsupported", "", de);
            }
        }
        for (&de, d) in &file.directory {
            if self.out.fates.contains_key(&de) {
                continue;
            }
            // Up to the outermost entity that holds this one.
            let mut top = de;
            let mut seen = BTreeSet::from([de]);
            while let Some(&up) = held.get(&top) {
                if let Some(&known) = tops.get(&up) {
                    top = known;
                    break;
                }
                if !seen.insert(up) {
                    break;
                }
                top = up;
            }
            tops.extend(seen.into_iter().map(|n| (n, top)));
            if is_companion(d.entity_type) {
                self.out.fates.insert(de, Fate::Companion);
                *self.out.companions.entry(d.entity_type).or_insert(0) += 1;
                continue;
            }
            match self.type_of(top).0 {
                _ if top == de => self.leave(de, "not_reached", "", de),
                308 => self.leave(de, "in_subfigure", "", top),
                180 | 182 | 184 | 430 => self.leave(de, "in_assembly", "", top),
                _ => self.leave(de, "owner_left_out", "", top),
            }
        }
    }

    /// Order, transformations and the size of the result.
    fn finish(&mut self, held: &BTreeMap<u32, u32>) {
        self.out.transforms.append(&mut self.reader.moved);
        for &de in &self.reader.closed {
            self.out.warnings.push(IgesWarning { code: "arc_closed", entity: Some(de), values: Vec::new() });
        }
        for &de in &self.reader.mirrored {
            // On a curve or a surface inside a face, such a matrix is a way to write it.
            if !held.contains_key(&de) && !is_curve(self.type_of(de).0) {
                self.out.warnings.push(IgesWarning { code: "transform_mirrors", entity: Some(de), values: Vec::new() });
            }
        }
        let mut order: Vec<usize> = (0..self.out.bodies.len()).collect();
        order.sort_by_key(|&i| self.out.bodies.get(i).map(|b| (b.built.kind, b.entity)));
        let new: BTreeMap<usize, usize> = order.iter().enumerate().map(|(to, &from)| (from, to)).collect();
        let mut bodies: Vec<(usize, IgesBody)> = std::mem::take(&mut self.out.bodies)
            .into_iter()
            .enumerate()
            .map(|(i, b)| (new.get(&i).copied().unwrap_or(i), b))
            .collect();
        bodies.sort_by_key(|b| b.0);
        self.out.bodies = bodies.into_iter().map(|b| b.1).collect();
        for f in self.out.fates.values_mut() {
            if let Fate::Body(i) = f {
                *i = new.get(i).copied().unwrap_or(*i);
            }
        }
        let mut b = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        for (lo, hi) in self.out.bodies.iter().filter_map(|b| b.built.at_least_m) {
            grow(&mut b, lo);
            grow(&mut b, hi);
        }
        for p in self.out.curves.iter().flat_map(|c| c.parts.iter().flat_map(|p| p.ends)) {
            grow(&mut b, p);
        }
        for p in self.out.points.iter().flat_map(|p| &p.points) {
            grow(&mut b, *p);
        }
        let reach = b.iter().flatten().filter(|x| x.is_finite()).fold(0.0f64, |m, x| m.max(x.abs()));
        let across = (0..3).map(|k| b[1][k] - b[0][k]).filter(|x| x.is_finite()).fold(0.0f64, f64::max);
        let stated = self.reader.file.global.max_coordinate().unwrap_or(0.0) * self.reader.k;
        if stated > 0.0 && reach > 2.0 * stated {
            self.warn("larger_than_stated", None, vec![reach, stated]);
        }
        let sure = self.out.bodies.iter().all(|b| b.built.extent_m.is_some());
        if across > LARGE_M || (sure && across > 0.0 && across < SMALL_M) {
            self.warn("size_unusual", None, vec![across]);
        }
        let place = |w: &IgesWarning| (w.entity, w.code);
        self.out.warnings.sort_by(|a, b| place(a).cmp(&place(b)));
        self.out.warnings.dedup();
        let mut order: Vec<usize> = (0..self.out.left_out.len()).collect();
        order.sort_by_key(|&i| self.out.left_out.get(i).map(|l| l.entity));
        self.out.left_out.sort_by_key(|l| l.entity);
        let new: BTreeMap<usize, usize> = order.iter().enumerate().map(|(to, &from)| (from, to)).collect();
        for f in self.out.fates.values_mut() {
            if let Fate::LeftOut(i) = f {
                *i = new.get(i).copied().unwrap_or(*i);
            }
        }
    }
}

/// Faces that hang together, in [`Gathered`].
struct Shell {
    faces: Vec<usize>,
    /// The surface model it belongs to; `None` when it is closed.
    model: Option<usize>,
    /// Its faces as joined look inwards.
    inward: bool,
    volume: f64,
    /// The box around its edges, and the one that it cannot leave.
    bounds: [P3; 2],
    most: [P3; 2],
    /// The closed shells that it lies in.
    inside: Vec<usize>,
    tol: f64,
    gap: f64,
    open_edges: usize,
    shared_by_many: usize,
    /// What held its faces together: a solid, a group or the file.
    key: (u8, u32),
}

/// Joined faces of several pools.
#[derive(Default)]
struct Gathered {
    all: Faces,
    faces: Vec<Loose>,
    shells: Vec<Shell>,
    models: usize,
}

/// The middle of the extents of bodies.
fn middle<'a>(bodies: impl Iterator<Item = &'a StepBody>) -> P3 {
    let mut b = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
    for (lo, hi) in bodies.filter_map(|b| b.extent_m.or(b.at_least_m)) {
        grow(&mut b, lo);
        grow(&mut b, hi);
    }
    let m = [0, 1, 2].map(|k| 0.5 * (b[0][k] + b[1][k]));
    if geom::finite(m) {
        m
    } else {
        [0.0; 3]
    }
}

/// Defects that no solid can have: a loop that does not close, an edge that could not be trimmed on its
/// face, or faces that lie against each other.
fn defects(b: &StepBody) -> usize {
    let bad = |d: &&Defect| match d {
        Defect::EdgeOffSurface { deviation_m, .. } => !trimmed(*deviation_m),
        d => matches!(d.kind(), DefectKind::OpenLoop | DefectKind::PcurveFailed | DefectKind::InconsistentOrientation),
    };
    b.validation.as_ref().map_or(1, |v| v.defects.iter().filter(bad).count())
}

/// How many edges lie off a face and are trimmed where they lie, and how far the farthest is, in metres.
fn edges_off(b: &StepBody) -> (usize, f64) {
    let all = b.validation.iter().flat_map(|v| &v.defects).filter_map(|d| match d {
        Defect::EdgeOffSurface { deviation_m, .. } => Some(*deviation_m),
        _ => None,
    });
    all.fold((0, 0.0), |(n, far), d| (n + usize::from(trimmed(d)), if d > far { d } else { far }))
}

fn trimmed(deviation_m: f64) -> bool {
    deviation_m <= MAX_TRIM_M
}

/// Whether a full view of a closed shell says that a point is inside; `None` when it is neither
/// whole nor nothing.
fn inside(view: f64) -> Option<bool> {
    let v = view.abs();
    if (v - 1.0).abs() < 0.2 {
        Some(true)
    } else if v < 0.2 {
        Some(false)
    } else {
        None
    }
}

/// Where the material of a solid is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sides {
    /// Inside the outer shell and outside each void, and the voids are in the outer shell.
    Right,
    /// Everywhere on the other side.
    Turned,
    /// Neither, or it cannot be said.
    Wrong,
}

/// A shell in the parameter planes of its faces.
struct Skin<'a> {
    /// Each face, and whether it is turned against its body.
    faces: Vec<(Chart<'a>, bool)>,
    /// The parts of the faces with their boxes.
    parts: Vec<(usize, Option<usize>, [P3; 2])>,
    bounds: [P3; 2],
    /// How many points were looked at, and after many of them what the faces look like from far
    /// away.
    seen: Cell<usize>,
    far: OnceCell<Vec<Option<Moments>>>,
}

/// Points after which the moments of the faces of a shell are worth their time.
const MANY_POINTS: usize = 24;
/// Half sizes of a face from which its moments stand for it.
const FAR: f64 = 3.0;

/// Whether two boxes come closer than what vertices are joined at.
fn meet(a: &[P3; 2], b: &[P3; 2]) -> bool {
    (0..3).all(|k| a[0][k] <= b[1][k] + JOIN_MAX_M && b[0][k] <= a[1][k] + JOIN_MAX_M)
}

impl<'a> Skin<'a> {
    fn new(faces: impl Iterator<Item = Option<(Chart<'a>, bool)>>) -> Option<Skin<'a>> {
        let mut bounds = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
        let faces = faces.collect::<Option<Vec<_>>>()?;
        let mut parts = Vec::with_capacity(faces.len());
        for (i, (c, _)) in faces.iter().enumerate() {
            for part in c.parts() {
                let b = c.bounds(part)?;
                b.iter().for_each(|&p| grow(&mut bounds, p));
                parts.push((i, part, b));
            }
        }
        Some(Skin { faces, parts, bounds, seen: Cell::new(0), far: OnceCell::new() })
    }

    /// A shell of a body with the directions that the body has.
    fn of(b: &'a StepBody, shell: &fid_geo_cad::Shell) -> Option<Skin<'a>> {
        Skin::new(shell.faces().iter().map(|f| {
            let mut c = Chart::new(&b.body, f.index(), &Hints::default())?;
            if c.against() {
                return None;
            }
            c.as_given();
            Some((c, false))
        }))
    }

    fn volume(&self, o: P3) -> Option<f64> {
        self.faces.iter().map(|f| f.0.volume(o)).sum()
    }

    /// Whether `q` is in the shell; `None` where that cannot be said.
    fn holds(&self, q: P3, step: Step<'_>) -> Result<Option<bool>, EntError> {
        self.seen.set(self.seen.get().saturating_add(1));
        if self.seen.get() > MANY_POINTS && self.far.get().is_none() {
            let mut all = Vec::with_capacity(self.parts.len());
            for (i, part, b) in &self.parts {
                step()?;
                all.push(self.faces.get(*i).and_then(|f| f.0.moments(*part, geom::lerp(b[0], b[1], 0.5))));
            }
            self.far.get_or_init(|| all);
        }
        let from_afar = |i: usize, b: &[P3; 2]| {
            let away = geom::dist(q, geom::lerp(b[0], b[1], 0.5)) > FAR * 0.5 * geom::dist(b[0], b[1]);
            self.far.get().filter(|_| away)?.get(i)?.map(|m| m.view(q))
        };
        for exact in [self.far.get().is_none(), true] {
            let mut sum = 0.0;
            for (k, (i, part, b)) in self.parts.iter().enumerate() {
                step()?;
                let Some((c, turned)) = self.faces.get(*i) else { return Ok(None) };
                let v = if exact { None } else { from_afar(k, b) };
                let Some(v) = v.or_else(|| c.view(*part, q)) else { return Ok(None) };
                sum += if *turned { -v } else { v };
            }
            // Of the short way only a clear answer counts.
            let clear = sum.abs().min((sum.abs() - 1.0).abs()) < 0.1;
            if exact || clear {
                return Ok(inside(sum));
            }
        }
        Ok(None)
    }

    /// Whether all of `other` is in the shell, or, if not `within`, all of it outside.
    fn has(&self, other: &Skin<'_>, within: bool, step: Step<'_>) -> Result<bool, EntError> {
        // Clear of every face, it is on one side as a whole.
        let touches = self.parts.iter().any(|p| meet(&p.2, &other.bounds));
        let mut any = false;
        let mut last = None;
        for (i, _, b) in &other.parts {
            if last == Some(i) || (any && !self.parts.iter().any(|p| meet(&p.2, b))) {
                continue;
            }
            last = Some(i);
            let Some((c, _)) = other.faces.get(*i) else { return Ok(false) };
            for q in c.points() {
                any = true;
                if self.holds(q, step)? != Some(within) {
                    return Ok(false);
                }
                if !touches {
                    return Ok(true);
                }
            }
        }
        Ok(any)
    }
}

/// Says whether to stop.
type Step<'a> = &'a mut dyn FnMut() -> Result<(), EntError>;

/// The shells of a body.
fn skins(b: &StepBody) -> Option<Vec<Skin<'_>>> {
    b.body.shells().iter().map(|s| Skin::of(b, s)).collect()
}

fn sides(b: &StepBody, step: Step<'_>) -> Result<Sides, EntError> {
    step()?;
    let Some(skins) = skins(b) else { return Ok(Sides::Wrong) };
    let o = middle(std::iter::once(b));
    let mut volumes = Vec::with_capacity(skins.len());
    for s in &skins {
        step()?;
        let area: Option<f64> = s.faces.iter().map(|f| f.0.area()).sum();
        let (Some(v), Some(area)) = (s.volume(o), area) else { return Ok(Sides::Wrong) };
        // Less than a sheet of a nanometre: its faces have no inside.
        if v.is_nan() || area.is_nan() || v.abs() <= 1e-9 * area {
            return Ok(Sides::Wrong);
        }
        volumes.push(v);
    }
    let Some((outer, &most)) = volumes.iter().enumerate().max_by(|a, b| a.1.abs().total_cmp(&b.1.abs())) else {
        return Ok(Sides::Wrong);
    };
    let side = most.signum();
    let voids: Vec<(usize, &Skin<'_>)> = skins.iter().enumerate().filter(|(i, _)| *i != outer).collect();
    let opposite = |i: usize| volumes.get(i).is_some_and(|v| v * side < 0.0);
    if most == 0.0 || !most.is_finite() || !voids.iter().all(|(i, _)| opposite(*i)) {
        return Ok(Sides::Wrong);
    }
    let Some(around) = skins.get(outer) else { return Ok(Sides::Wrong) };
    for (i, v) in &voids {
        if !around.has(v, true, step)? {
            return Ok(Sides::Wrong);
        }
        // Nor may a void reach into another.
        for (_, w) in voids.iter().filter(|(j, w)| j > i && meet(&v.bounds, &w.bounds)) {
            if !v.has(w, false, step)? || !w.has(v, false, step)? {
                return Ok(Sides::Wrong);
            }
        }
    }
    Ok(if side > 0.0 { Sides::Right } else { Sides::Turned })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use core::f64::consts::PI;
    use fid_io_reg::{LimitRequest, Principal};

    /// The box of each face of every fixture holds points all over it, and its poles.
    #[test]
    fn boxes_hold_their_faces() {
        let root = format!("{}/../../fixtures/io/cad/iges", env!("CARGO_MANIFEST_DIR"));
        let mut tried = 0;
        for f in ["ent", "occt"].iter().flat_map(|d| std::fs::read_dir(format!("{root}/{d}")).unwrap()) {
            let path = f.unwrap().path();
            if path.extension().is_none_or(|e| e != "igs") {
                continue;
            }
            let file = crate::parse(&std::fs::read(&path).unwrap()).unwrap();
            let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
            let got = build(&file, &EntOptions::default(), &|_| [0; 16], &mut budget, &|| false).unwrap();
            for s in got.bodies.iter().filter_map(|b| skins(&b.built)).flatten() {
                for (c, _) in &s.faces {
                    let b = c.bounds(None).unwrap();
                    let poles = c.reached_pole().map(|p| c.at(p).unwrap().p);
                    for p in c.points().into_iter().chain(poles) {
                        let holds = (0..3).all(|k| p[k] >= b[0][k] - JOIN_MAX_M && p[k] <= b[1][k] + JOIN_MAX_M);
                        assert!(holds, "{path:?}: {p:?} is not in {b:?}");
                        tried += 1;
                    }
                }
            }
        }
        assert!(tried > 5_000, "{tried}");
    }

    /// From far away, the moments of a face show what a look at each point of it does.
    #[test]
    fn a_face_from_far_away() {
        for name in ["ent/ball_drilled", "ent/solid_wedge", "ent/bend_of_circles", "occt/plate__brep"] {
            let path = format!("{}/../../fixtures/io/cad/iges/{name}.igs", env!("CARGO_MANIFEST_DIR"));
            let file = crate::parse(&std::fs::read(path).unwrap()).unwrap();
            let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
            let got = build(&file, &EntOptions::default(), &|_| [0; 16], &mut budget, &|| false).unwrap();
            let skins = skins(&got.bodies[0].built).unwrap();
            for (i, part, b) in &skins[0].parts {
                let (c, size) = (geom::lerp(b[0], b[1], 0.5), 0.5 * geom::dist(b[0], b[1]));
                let chart = &skins[0].faces[*i].0;
                let m = chart.moments(*part, c).unwrap();
                for d in [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.6, 0.8], [0.48, 0.6, -0.64]] {
                    for far in [6.0, 12.0] {
                        let q = geom::axpy(c, far * size, d);
                        let off = (m.view(q) - chart.view(*part, q).unwrap()).abs();
                        assert!(off < 0.3 / far.powi(4), "{name} {i} {part:?} {d:?} {far}: {off}");
                    }
                }
            }
        }
    }

    /// Faces of a torus that GEO.CAD.TOPO.TRIM cannot decide, measured with the integral that
    /// finds the side of the material.
    #[test]
    fn volumes_of_tori_with_a_seam_or_a_ring() {
        let half = |out: f64| {
            // Pappus: the half disc of 3 about an axis at 10.
            2.0 * PI * (10.0 + out * 4.0 * 3.0 / (3.0 * PI)) * PI * 9.0 / 2.0
        };
        // A flat ring from 18.5 to 19 and 2 high, and half a round section of 1 about 19.
        let slim = PI * (19.0 * 19.0 - 18.5 * 18.5) * 2.0 + 2.0 * PI * (19.0 + 4.0 / (3.0 * PI)) * PI / 2.0;
        for (name, volume) in [
            ("occt/torus_part__faces", 3_701.101_650_4),
            ("occt/torus_part__brep", 3_701.101_650_4),
            ("occt/torus_cut__faces", 4_934.802_200_5),
            ("occt/torus_cut__brep", 4_934.802_200_5),
            ("ent/ring_outside", half(1.0)),
            ("ent/ring_inside", half(-1.0)),
            ("ent/ring_slim", slim),
            ("ent/ring_slim_of_circles", slim),
            // A quarter of a ring of 10 and 3.
            ("ent/bend_with_a_seam", 45.0 * PI * PI),
            ("ent/bend_of_circles", 45.0 * PI * PI),
            ("occt/plate__brep", 99_115.045_6),
        ] {
            let path = format!("{}/../../fixtures/io/cad/iges/{name}.igs", env!("CARGO_MANIFEST_DIR"));
            let file = crate::parse(&std::fs::read(path).unwrap()).unwrap();
            let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
            let got = build(&file, &EntOptions::default(), &|_| [0; 16], &mut budget, &|| false).unwrap();
            let [body] = got.bodies.as_slice() else { panic!("{name}") };
            let v = skins(&body.built).unwrap().iter().map(|s| s.volume([0.0; 3]).unwrap()).sum::<f64>() * 1e9;
            assert!((v - volume).abs() < 1e-6 * volume, "{name}: {v} is not {volume}");
        }
    }
}
