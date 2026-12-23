//! World-space iterative 3-2-1 and mixed hit/surface vector alignment commands.
//! Source geometry is supplied by the project. Its ID and digest, the original
//! recipe and all SI conversions are recorded, never a machine-local file path.
use crate::{
    element::{id_value, obj, parse_id, transform_from, transform_value},
    store::{ensure_room, recorded_parent, store_new, usable_parent},
    workspace::{
        self as w, arr, field, id, invalid, length, lengths, optional, string, text, vector, EditError, Fields,
        Workspace, R,
    },
    AlgorithmId, AlignError, Alignment, AlignmentSolver, AlignmentStatus, ElementRef, InputRef, ParamSet,
    PrincipalKind, Provenance, SolveStatus, SolverError, SolverOutput, SolverRegistry, Transform,
};
use fid_align_solve::{
    rps321::RpsElement,
    rps_surface::{MeasuredSource, SurfaceParams, SurfaceProvider},
    rps_vector::*,
};
use fid_canon::{to_canonical_bytes, CValue as V};
use fid_dep::ElementState;
use fid_fit::contract::FittedFeature;
use fid_geo_dist::{MeshTarget, SignTarget};
use fid_geo_frame::Rigid;
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::{FrameRef, Mesh, PointSet};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{atomic::AtomicBool, Arc},
};
pub const ITERATIVE: &str = "align.run_321_iterative@1";
pub const VECTOR: &str = "align.run_rps_vector@1";
pub const ITER_ALGORITHM: &str = "align.rps.iterative_321@1.1.0";
/// The version that looked at the last change alone (D-091). Runs that are recorded with it are opened with it.
const ITER_ALGORITHM_1_0: &str = "align.rps.iterative_321@1.0.0";
const GROUPS: [(&str, usize); 3] = [("primary", 3), ("secondary", 2), ("tertiary", 1)];
type Point = [f64; 3];
#[derive(Clone)]
pub struct Hit {
    pub digest: Digest,
    pub measured: Point,
    pub nominal: Point,
    pub direction: Point,
}
pub struct Surface {
    pub digest: Digest,
    pub mesh: Mesh,
    pub bvh: PrimitiveBvh,
    pub frame: FrameRef,
}
/// The points of a measured element: a point set, a cloud, or the vertices of a mesh.
pub struct Cloud {
    pub digest: Digest,
    pub points: PointSet,
}
/// A fitted or constructed feature.
#[derive(Clone)]
pub struct Feature {
    pub digest: Digest,
    pub feature: FittedFeature,
    /// The largest distance from the feature's point to a point it was fitted to, metres.
    pub extent: Option<f64>,
}
/// A CAD body with its topology.
pub struct CadSource {
    pub digest: Digest,
    pub body: Box<fid_geo_cad::Body>,
    pub frame: FrameRef,
}
/// The elements a command names, as they are in the project now or were when it ran.
#[derive(Clone, Default)]
pub struct Sources {
    pub points: BTreeMap<Uuid, Arc<Cloud>>,
    pub features: BTreeMap<Uuid, Feature>,
    pub bodies: BTreeMap<Uuid, Arc<CadSource>>,
    pub hits: BTreeMap<Uuid, Hit>,
    /// None indicates a build without a surface provider. An empty map
    /// distinguishes a missing mesh from that case.
    pub surfaces: Option<BTreeMap<Uuid, Arc<Surface>>>,
    /// Set by whoever wants the run to end; the run then fails with `cancelled` and stores nothing.
    pub cancel: Option<Arc<AtomicBool>>,
}
impl Sources {
    pub(crate) fn stop_flag(&self) -> &AtomicBool {
        static NEVER: AtomicBool = AtomicBool::new(false);
        self.cancel.as_deref().unwrap_or(&NEVER)
    }
}
impl crate::model::ElementLookup for Sources {
    fn digest_of(&self, key: &Uuid) -> Option<Digest> {
        self.hits
            .get(key)
            .map(|h| h.digest)
            .or_else(|| self.surfaces.as_ref()?.get(key).map(|m| m.digest))
            .or_else(|| self.points.get(key).map(|c| c.digest))
            .or_else(|| self.features.get(key).map(|f| f.digest))
            .or_else(|| self.bodies.get(key).map(|b| b.digest))
    }
}
impl Sources {
    /// The only point of a one-point set.
    fn single(&self, key: &Uuid) -> Option<(Digest, Option<Point>)> {
        let cloud = self.points.get(key)?;
        Some((cloud.digest, if cloud.points.len() == 1 { cloud.points.point(0) } else { None }))
    }
    /// A probed point: a hit with its nominal, or a one-point set, whose nominal the call must state.
    fn touch(&self, key: &Uuid) -> Option<(Digest, Point, Option<&Hit>)> {
        if let Some(h) = self.hits.get(key) {
            return Some((h.digest, h.measured, Some(h)));
        }
        self.single(key).and_then(|(d, p)| Some((d, p?, None)))
    }
    /// What a classic 3-2-1 takes from an element: a feature or a one-point set. The axis of a cone keeps
    /// its sense, which is part of the cone; see [`sense`] for the others.
    pub(crate) fn rps_element(&self, key: &Uuid) -> Option<(Digest, Option<RpsElement>)> {
        if let Some(f) = self.features.get(key) {
            let element = match f.feature {
                FittedFeature::Point { c } => Some(RpsElement::Point { position: c }),
                FittedFeature::Line3 { p, d } => Some(RpsElement::Line { point: p, direction: sense(d) }),
                FittedFeature::Plane { p, n } => Some(RpsElement::Plane { point: p, normal: sense(n) }),
                FittedFeature::Circle3 { c, n, .. } => Some(RpsElement::Circle { center: c, normal: sense(n) }),
                FittedFeature::Sphere { c, .. } => Some(RpsElement::Sphere { center: c }),
                FittedFeature::Cylinder { p, d, .. } => Some(RpsElement::Cylinder { point: p, axis: sense(d) }),
                FittedFeature::Cone { apex, d, .. } => Some(RpsElement::Cone { point: apex, axis: d }),
                _ => None,
            };
            return Some((f.digest, element));
        }
        self.single(key).map(|(d, p)| (d, p.map(|position| RpsElement::Point { position })))
    }
    /// The one point that stands for an element: a fitted point or a centre, or a one-point set.
    pub(crate) fn nominal_point(&self, key: &Uuid) -> Option<(Digest, Option<Point>)> {
        if let Some(f) = self.features.get(key) {
            let point = match f.feature {
                FittedFeature::Point { c }
                | FittedFeature::Circle3 { c, .. }
                | FittedFeature::Sphere { c, .. }
                | FittedFeature::Ellipse { c, .. }
                | FittedFeature::Slot { c, .. }
                | FittedFeature::Rectangle { c, .. } => Some(c),
                _ => None,
            };
            return Some((f.digest, point));
        }
        self.single(key)
    }
}
/// The sense in which an alignment takes the direction of a fitted plane, line, circle or cylinder: its
/// largest component is positive, the first of equals.
///
/// A fit has no sense to give. It makes the first component that is not zero positive
/// (REQ-KRN.LSQ.TRAIT-007), and for a face that lies along the axes that component is noise: the next scan
/// of the same face would turn the part upside down.
///
/// See [`sense_is_unsure`] for where even that is noise.
fn sense(d: Point) -> Point {
    let largest = d.iter().fold(0.0f64, |m, x| if x.abs() > m.abs() { *x } else { m });
    if largest < 0.0 {
        d.map(|x| if x == 0.0 { 0.0 } else { -x })
    } else {
        d
    }
}
/// Whether [`sense`] hangs on the last digits: a component that is nearly as large as the largest one has the other sign,
/// so that the next scan of the same face could look the other way.
pub(crate) fn sense_is_unsure(d: Point) -> bool {
    /// Some 0.6 degrees of tilt at 45 degrees.
    const NEARLY: f64 = 0.98;
    let largest = sense(d).iter().fold(0.0f64, |m, x| m.max(*x));
    sense(d).iter().any(|x| -*x >= NEARLY * largest)
}
enum Slot<'a, 'b> {
    Hit(Point),
    Surface(Box<SurfaceProvider<'a, 'b>>),
}
struct Mixed<'a, 'b>(Vec<Slot<'a, 'b>>);
impl DeviationProvider for Mixed<'_, '_> {
    fn counterpart(&self, i: usize, pose: &Rigid) -> Result<Counterpart, ProviderError> {
        match self.0.get(i).ok_or(ProviderError::new("point_out_of_range"))? {
            Slot::Hit(hit) => Ok(Counterpart::At(*hit)),
            Slot::Surface(provider) => provider.counterpart(0, pose),
        }
    }
}
fn algorithm(cmd: &str, earlier: bool) -> R<AlgorithmId> {
    AlgorithmId::parse(match (cmd, earlier) {
        (ITERATIVE, false) => ITER_ALGORITHM,
        (ITERATIVE, true) => ITER_ALGORITHM_1_0,
        (VECTOR, false) => VECTOR_ALGORITHM_ID,
        (VECTOR, true) => VECTOR_ALGORITHM_1_0,
        _ => return Err(invalid()),
    })
    .map_err(|_| invalid())
}
fn display(v: Point) -> V {
    V::Arr(v.into_iter().map(V::F64Bits).collect())
}
fn digest(v: &V) -> R<Digest> {
    Ok(Digest::from_bytes(fid_canon::digest(v).map_err(w::graph)?.0))
}
fn miss(k: Uuid) -> EditError {
    EditError::with("element_not_found", id_value(&k))
}
fn normalized(v: Point, name: &str) -> R<Point> {
    let bad = || EditError::with("invalid_vector", text(name));
    let n = fid_num::red::norm2(&v).map_err(|_| bad())?;
    if (n - 1.).abs() > 1e-9 {
        return Err(bad());
    }
    Ok(if (n - 1.).abs() > UNIT_VECTOR_TOL { v.map(|x| x / n) } else { v })
}
struct Prepared {
    inputs: Vec<ElementRef>,
    params: ParamSet,
    output: VectorOutput,
    local: Transform,
    resolved: Vec<V>,
    conversions: Vec<V>,
    rms: Fields,
    earlier: bool,
}
fn flattened<'a>(cmd: &str, p: &'a Fields) -> R<Vec<(&'static str, &'a Fields)>> {
    let mut out = Vec::new();
    let mut add = |label: &'static str, min: usize| -> R<()> {
        let a = arr(field(p, label)?)?;
        if a.len() < min {
            return Err(EditError::with("insufficient_group_points", text(label)));
        }
        if out.len() + a.len() > MAX_VECTOR_POINTS {
            return Err(EditError::new("input_limit"));
        }
        for item in a {
            let V::Obj(row) = item else { return Err(invalid()) };
            out.push((label, row));
        }
        Ok(())
    };
    if cmd == ITERATIVE {
        for (k, n) in GROUPS {
            add(k, n)?
        }
    } else {
        add("points", 0)?
    }
    Ok(out)
}
/// Refuses nominal points that lie much further from each other, or much nearer, than the measured ones do: then one of
/// the two is in another unit, and the fit would settle all the same, 80 m off. Not for what is recorded already.
fn units_fit(cmd: &str, p: &Fields, sources: &Sources) -> R<()> {
    /// No part is that far from its drawing, and the units in use differ by 10 at least.
    const FACTOR: f64 = 5.0;
    let rows = flattened(cmd, p)?;
    let nominals = rows.iter().filter_map(|(_, row)| row.get("nominal")).filter_map(|v| arr(v).ok()).flatten();
    let unit = w::unit_for(p, nominals.chain(p.get("threshold")).chain(p.get("search_length")))?;
    let (mut given, mut measured) = (Vec::new(), Vec::new());
    for (_, row) in &rows {
        let source = match row.get("source") {
            Some(V::Obj(s)) => match s.get("Hit") {
                Some(V::Obj(hit)) => hit.get("element"),
                _ => None,
            },
            _ => row.get("point"),
        };
        let hit = source.and_then(|v| id(v).ok()).and_then(|k| sources.touch(&k));
        if let (Some(v), Some((_, hit, _))) = (row.get("nominal"), hit) {
            given.push(lengths(v, unit, &mut Vec::new())?);
            measured.push(hit);
        }
    }
    let (given, measured) = (across(&given), across(&measured));
    if given > 0.0 && measured > 0.0 && (given > FACTOR * measured || measured > FACTOR * given) {
        let why = format!(
            "the nominal points lie up to {:.6} mm from each other and the measured ones {:.6} mm, so one of the two is in \
             another unit. The plain numbers of this call were read in {unit}; name the unit they are in, for example \
             `--unit {}`",
            1e3 * given,
            1e3 * measured,
            if unit == "mm" { "m" } else { "mm" }
        );
        return Err(EditError::said("unit_mismatch", &why));
    }
    Ok(())
}
/// The longest side of the box around the points.
fn across(points: &[Point]) -> f64 {
    let side = |k: usize| {
        let of = points.iter().map(|p| p[k]);
        of.clone().fold(f64::NEG_INFINITY, f64::max) - of.fold(f64::INFINITY, f64::min)
    };
    (0..3).map(side).fold(0.0, f64::max)
}
fn prepare(cmd: &str, p: &Fields, sources: &Sources, parent: Transform, earlier: bool) -> R<Prepared> {
    let iterative = cmd == ITERATIVE;
    let Transform::Rigid(start) = parent else { return Err(EditError::new("non_rigid_parent")) };
    let rows = flattened(cmd, p)?;
    let nominals = rows.iter().filter_map(|(_, row)| row.get("nominal")).filter_map(|v| w::arr(v).ok()).flatten();
    let unit = w::unit_for(p, nominals.chain(p.get("threshold")).chain(p.get("search_length")))?;
    let mut conversions = Vec::new();
    let mut params = ParamSet::new();
    let mut quantity = |k: &str, default: &str| -> R<f64> {
        let q = match p.get(k) {
            Some(v) => length(v, unit)?,
            None => length(&text(default), "m")?,
        };
        params.insert(k, q.text(), q.unit().symbol()).map_err(|_| invalid())?;
        conversions.push(fid_canon::parse(q.to_record_json().as_bytes()).map_err(w::graph)?);
        Ok(q.si())
    };
    let on_surface =
        |(_, row): &(&str, &Fields)| matches!(row.get("source"), Some(V::Obj(s)) if s.contains_key("Surface"));
    let slides = !earlier && flattened(cmd, p)?.iter().any(on_surface);
    let threshold = quantity("threshold", if slides { "0.000000001" } else { "0.000001" })?;
    let search = quantity("search_length", "0.005")?;
    let limit = match p.get("max_iterations") {
        None => DEFAULT_VECTOR_MAX_ITERATIONS,
        Some(V::Num(n)) if *n >= 1. && *n <= f64::from(MAX_VECTOR_ITERATIONS) && n.fract() == 0. => *n as u32,
        _ => return Err(invalid()),
    };
    let opts = VectorParams::new(threshold, limit).map_err(|e| EditError::new(e.code()))?;
    let opts = if earlier { opts.of_version_1_0() } else { opts };
    let surf = SurfaceParams::new(search, 1).map_err(|e| EditError::new(e.code()))?;
    let mut inputs = vec![];
    let mut seen = BTreeSet::new();
    let mut points = vec![];
    let mut resolved = vec![];
    let mut targets = BTreeMap::new();
    let mut keys = vec![];
    let mut groups = vec![];
    for (idx, (group, row)) in flattened(cmd, p)?.into_iter().enumerate() {
        let (key, surface, locked) = if iterative {
            (id(field(row, "point")?)?, false, true)
        } else {
            let V::Bool(locked) = field(row, "locked")? else { return Err(invalid()) };
            let V::Obj(source) = field(row, "source")? else { return Err(invalid()) };
            if source.len() != 1 {
                return Err(invalid());
            }
            let (variant, value) = source.first_key_value().ok_or_else(invalid)?;
            let V::Obj(refs) = value else { return Err(invalid()) };
            match variant.as_str() {
                "Hit" => (id(field(refs, "element")?)?, false, *locked),
                "Surface" => (id(field(refs, "mesh")?)?, true, *locked),
                _ => return Err(invalid()),
            }
        };
        let name = if iterative { key.to_string() } else { string(field(row, "name")?)?.to_owned() };
        let (source_digest, default) = if surface {
            let m = sources
                .surfaces
                .as_ref()
                .ok_or_else(|| EditError::with("source_unavailable", text(&name)))?
                .get(&key)
                .ok_or_else(|| miss(key))?;
            if let std::collections::btree_map::Entry::Vacant(e) = targets.entry(key) {
                let target = MeshTarget::new(&m.mesh, &m.bvh).map_err(|_| invalid())?;
                e.insert((SignTarget::new(target).map_err(|_| invalid())?, m.frame));
            }
            (m.digest, None)
        } else {
            let (digest, _, hit) = sources.touch(&key).ok_or_else(|| miss(key))?;
            (digest, hit)
        };
        if seen.insert(key) {
            inputs.push(ElementRef { id: key, digest: source_digest })
        } else if !surface {
            return Err(EditError::new("shared_hit"));
        }
        let nominal = match row.get("nominal") {
            Some(v) => lengths(v, unit, &mut conversions)?,
            None if iterative => default.ok_or_else(invalid)?.nominal,
            _ => return Err(invalid()),
        };
        let direction = match row.get(if iterative { "direction" } else { "vector" }) {
            Some(v) => vector(v)?,
            None if iterative => default.ok_or_else(invalid)?.direction,
            _ => return Err(invalid()),
        };
        let dir = normalized(direction, &name)?;
        resolved.push(obj([
            ("name", text(&name)),
            ("nominal", display(nominal)),
            ("vector", display(dir)),
            ("locked", V::Bool(locked)),
            ("group", text(group)),
            ("source", id_value(&key)),
            ("source_kind", text(if surface { "surface" } else { "hit" })),
            ("digest", text(source_digest.as_str())),
        ]));
        let source = if surface { SourceRef::Surface(idx as u64) } else { SourceRef::Hit(idx as u64) };
        points.push(VectorPoint { name, nominal, vector: dir, locked, source });
        keys.push(key);
        groups.push(group);
    }
    let mut slots = vec![];
    for (pt, key) in points.iter().zip(keys) {
        slots.push(match pt.source {
            SourceRef::Hit(_) => Slot::Hit(sources.touch(&key).ok_or_else(|| miss(key))?.1),
            SourceRef::Surface(_) => {
                let (target, frame) = targets.get(&key).ok_or_else(|| miss(key))?;
                let provider =
                    SurfaceProvider::new(MeasuredSource::Mesh(target), *frame, std::slice::from_ref(pt), &surf)
                        .map_err(|e| EditError::new(e.code()))?;
                Slot::Surface(Box::new(provider))
            }
        });
    }
    let output = solve_vector_points(&points, &Mixed(slots), &opts, &start).map_err(|e| EditError::new(e.code()))?;
    let final_pose = output.final_pose().or_else(|| output.not_converged_pose()).ok_or_else(invalid)?.pose();
    let local = parent.inverse().map_err(w::graph)?.compose(&Transform::Rigid(final_pose)).map_err(w::graph)?;
    let mut rms = Fields::new();
    if iterative {
        for (g, _) in GROUPS {
            let values: Vec<_> = groups
                .iter()
                .zip(output.points())
                .filter(|(k, _)| **k == g)
                .filter_map(|(_, pt)| pt.deviation_m)
                .collect();
            if !values.is_empty() {
                let sum = fid_num::red::sum_sq(&values).map_err(|_| invalid())?;
                let value = fid_num::f::sqrt(sum / values.len() as f64).map_err(|_| invalid())?;
                rms.insert(g.into(), V::F64Bits(value));
            }
        }
    }
    params.bind(digest(&V::Obj(p.clone()))?);
    Ok(Prepared { inputs, params, output, local, resolved, conversions, rms, earlier })
}

impl Prepared {
    fn summary(&self, cmd: &str) -> R<Fields> {
        let o = &self.output;
        let V::Obj(mut fields) = obj([
            ("algorithm", text(&algorithm(cmd, self.earlier)?.to_string())),
            ("status", text(o.status().code())),
            ("mode", text(o.mode().code())),
            ("iterations", V::Num(o.last_iteration() as f64)),
            ("stop_reason", text(if o.status() == VectorStatus::Converged { "threshold" } else { "max_iterations" })),
            ("transform", transform_value(&self.local)),
            (
                "history",
                V::Arr(
                    o.iterations()
                        .iter()
                        .map(|i| {
                            obj([
                                ("iteration", V::Num(i.iteration as f64)),
                                ("max_change_m", i.max_change_m.map_or(V::Null, V::F64Bits)),
                                ("exclusions_changed", V::Bool(i.exclusions_changed)),
                                ("objective", V::F64Bits(i.objective)),
                            ])
                        })
                        .collect(),
                ),
            ),
            ("excluded", V::Arr(o.excluded().iter().map(|&i| V::Num(i as f64)).collect())),
            ("deviations", V::Arr(o.points().iter().map(|pt| pt.deviation_m.map_or(V::Null, V::Num)).collect())),
            ("rms", V::Obj(self.rms.clone())),
            ("rederive", text("along_nominal")),
            ("inputs", V::Arr(self.inputs.iter().map(ElementRef::to_value).collect())),
            ("conversions", V::Arr(self.conversions.clone())),
            ("points", V::Arr(self.resolved.clone())),
            ("report_digest", text(o.report().digest().as_str())),
            ("parameters", self.params.to_value()),
            ("max_iterations", V::Num(f64::from(o.params().max_iterations()))),
        ]) else {
            return Err(invalid());
        };
        if !self.earlier {
            let points = self.output.unsettled().iter().map(|&i| V::Num(i as f64)).collect();
            fields.extend([
                ("estimated_rest_m".to_string(), o.rest().map_or(V::Null, V::Num)),
                ("unsettled".into(), V::Arr(points)),
                ("advice".into(), o.advice().map_or(V::Null, text)),
            ]);
        }
        Ok(fields)
    }
}
#[derive(Clone)]
pub struct Actor<'a> {
    pub principal: &'a str,
    pub kind: PrincipalKind,
    /// The session of an agent. A person is known without one.
    pub session: Option<u64>,
}
impl Workspace {
    /// For live execution, supply the UUID assigned by the project's observation
    /// source. A preview needs no ID. The stored transform is parent-relative.
    pub fn run_rps(&mut self, cmd: &str, key: Option<Uuid>, v: &V, sources: &Sources, actor: Actor<'_>) -> R<V> {
        let (asked, params) = crate::names::split(v)?;
        let name = self.new_name(asked.as_deref(), cmd, None)?;
        self.run_rps_named(cmd, key, &params, sources, actor, &name)
    }
    /// The same with `name` apart from the parameters.
    pub(crate) fn run_rps_named(
        &mut self,
        cmd: &str,
        key: Option<Uuid>,
        v: &V,
        sources: &Sources,
        actor: Actor<'_>,
        name: &str,
    ) -> R<V> {
        if let V::Obj(p) = v {
            let parent = optional(p.get("parent"))?.map(|k| usable_parent(&self.model, &self.edges, k));
            parent.transpose().map_err(|e| self.no_parent(e))?;
        }
        if let V::Obj(p) = v {
            units_fit(cmd, p, sources)?;
        }
        let mut result = self.run_recorded(cmd, key, v, sources, actor, (false, Some(name)))?;
        // Not in the event, which older projects have without it.
        if let (V::Obj(p), V::Obj(o)) = (v, &mut result) {
            // The numbers are texts in the written form only, which is what a transform is read from.
            let written = to_canonical_bytes(field(o, "transform")?).map_err(w::graph)?;
            let local = fid_canon::parse(&written).map_err(w::graph)?;
            let local = transform_from(&local).map_err(|e| EditError::new(e.code()))?;
            let root = match optional(p.get("parent"))? {
                Some(k) => {
                    let parent = crate::compose_to_root(&self.model, k).map_err(|e| EditError::new(e.code()))?;
                    parent.compose(&local).map_err(w::graph)?
                }
                None => local,
            };
            o.insert("root_transform".into(), transform_value(&root));
        }
        if let Some(key) = key {
            self.answer_name(key, &mut result);
        }
        Ok(result)
    }
    fn run_recorded(
        &mut self,
        cmd: &str,
        key: Option<Uuid>,
        v: &V,
        sources: &Sources,
        actor: Actor<'_>,
        // Whether by the earlier algorithm, and the name when the event has one.
        (earlier, name): (bool, Option<&str>),
    ) -> R<V> {
        let V::Obj(p) = v else { return Err(invalid()) };
        let alg = algorithm(cmd, earlier)?;
        let parent_id = optional(p.get("parent"))?;
        let parent = parent_id
            .map(|k| recorded_parent(&self.model, &self.edges, k))
            .transpose()
            .map_err(|e| EditError::new(e.code()))?;
        let pose = parent_id
            .map(|k| crate::compose_to_root(&self.model, k))
            .transpose()
            .map_err(|e| EditError::new(e.code()))?
            .unwrap_or(Transform::IDENTITY);
        let prep = prepare(cmd, p, sources, pose, earlier)?;
        let mut result = prep.summary(cmd)?;
        match p.get("dry_run") {
            Some(V::Bool(true)) => return Ok(V::Obj(result)),
            Some(V::Bool(false)) | None => {}
            _ => return Err(invalid()),
        }
        let key = key.ok_or_else(invalid)?;
        if self.edges.contains(&key) || parse_id(&key.to_string()).is_none() {
            return Err(EditError::new("id_collision"));
        }
        ensure_room(&self.model, &self.reports).map_err(|e| EditError::new(e.code()))?;
        let status = if prep.output.status() == VectorStatus::Converged {
            AlignmentStatus::Ok
        } else {
            AlignmentStatus::NotConverged
        };
        let provenance = Provenance::for_creation(actor.principal, actor.kind).map_err(|_| invalid())?;
        let report = crate::runs::report_reference(prep.output.report(), Some(prep.output.diagnostics()));
        let a = Alignment::assemble(
            key,
            alg,
            prep.inputs,
            prep.params,
            prep.local,
            parent,
            report,
            provenance,
            status,
            None,
        )
        .map_err(|e| EditError::new(e.code()))?;
        result.insert("id".into(), id_value(&key));
        result.insert("digest".into(), text(a.digest().as_str()));
        let result = V::Obj(result);
        let mut event = Fields::from([
            ("command".to_string(), text(cmd)),
            ("entity".into(), id_value(&key)),
            ("params".into(), v.clone()),
            ("result".into(), result.clone()),
        ]);
        event.extend(name.map(|n| ("name".to_string(), text(n))));
        event.extend(actor.members());
        let bytes = to_canonical_bytes(&V::Obj(event.clone())).map_err(w::graph)?;
        let mut stage = self.clone();
        let edges = stage.edges_of(&a)?;
        store_new(&mut stage.model, &mut stage.edges, &mut stage.reports, &a, &edges, prep.output.report())
            .map_err(|e| EditError::new(e.code()))?;
        stage
            .reports
            .insert_diagnostics(report.id, prep.output.diagnostics().clone())
            .map_err(|e| EditError::new(e.code()))?;
        stage.states.insert(key, ElementState::Current);
        stage.custody.insert(key, crate::Custody { session: actor.session, ..Default::default() });
        stage.runs.insert(key, (cmd.into(), p.clone(), result.clone()));
        stage.takes_name(key, &event, cmd)?;
        stage.made(key, None);
        stage.journal.push(bytes);
        *self = stage;
        Ok(result)
    }
    pub fn rps_record(&self, key: Uuid) -> Option<&V> {
        self.runs.get(&key).map(|record| &record.2)
    }
    pub fn replay_rps(&mut self, bytes: &[u8], sources: &Sources) -> R<V> {
        let V::Obj(event) = fid_canon::parse(bytes).map_err(w::graph)? else { return Err(invalid()) };
        let actor = crate::adopt::recorded(&event)?;
        let mut stage = self.clone();
        let command = string(field(&event, "command")?)?;
        let V::Obj(result) = field(&event, "result")? else { return Err(invalid()) };
        let earlier = string(field(result, "algorithm")?)? == algorithm(command, true)?.to_string();
        let result = stage.run_recorded(
            command,
            Some(id(field(&event, "entity")?)?),
            field(&event, "params")?,
            sources,
            actor,
            (earlier, event.get("name").map(string).transpose()?),
        )?;
        if !stage.journal.last().is_some_and(|own| w::same_entry(own, bytes)) {
            return Err(EditError::new("replay_mismatch"));
        }
        *self = stage;
        Ok(result)
    }
    /// Register both methods for a recompute pass against the latest resolved
    /// geometry. Recipes are bound to ParamSet by digest and checked on lookup.
    pub fn register_rps(&self, registry: &mut SolverRegistry, sources: Arc<Sources>) -> Result<(), AlignError> {
        for (cmd, earlier) in [(ITERATIVE, false), (ITERATIVE, true), (VECTOR, false), (VECTOR, true)] {
            let alg = algorithm(cmd, earlier).map_err(|_| AlignError::Internal("rps algorithm"))?;
            let mut recipes = BTreeMap::new();
            for (command, p, _) in self.runs.values().filter(|(command, _, _)| command == cmd) {
                let d = digest(&V::Obj(p.clone())).map_err(|_| AlignError::Internal("rps parameters"))?;
                recipes.insert(d, (command.clone(), p.clone()));
            }
            registry.register(Box::new(Registered { alg, sources: sources.clone(), recipes, earlier }))?;
        }
        Ok(())
    }
}
struct Registered {
    alg: AlgorithmId,
    sources: Arc<Sources>,
    recipes: BTreeMap<Digest, (String, Fields)>,
    earlier: bool,
}
impl AlignmentSolver for Registered {
    fn composed_parent(&self) -> bool {
        true
    }
    fn algorithm_id(&self) -> AlgorithmId {
        self.alg.clone()
    }
    fn solve(
        &self,
        inputs: &[InputRef],
        params: &ParamSet,
        parent: Option<&Transform>,
    ) -> Result<SolverOutput, SolverError> {
        let (cmd, p) = params
            .recipe()
            .and_then(|d| self.recipes.get(&d))
            .ok_or_else(|| SolverError::from_run("recipe_missing"))?;
        let prep = prepare(cmd, p, &self.sources, parent.copied().unwrap_or(Transform::IDENTITY), self.earlier)
            .map_err(|e| SolverError::from_run(&e.code))?;
        if prep.inputs != inputs || &prep.params != params {
            return Err(SolverError::from_run("stale_input"));
        }
        Ok(SolverOutput {
            transform: prep.local,
            report: crate::runs::report_reference(prep.output.report(), Some(prep.output.diagnostics())),
            status: if prep.output.status() == VectorStatus::Converged {
                SolveStatus::Ok
            } else {
                SolveStatus::NotConverged
            },
        })
    }
}
