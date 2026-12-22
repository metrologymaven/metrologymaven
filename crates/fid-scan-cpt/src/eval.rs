//! Evaluation: value, uncertainty, decision and the record of every point.
use super::*;
use fid_gdt::chars::dprof::Branch;
use fid_gdt::chars::interp::{requires_provisional_label, Interpreted};
use fid_gdt::chars::model::Wire;
use fid_gdt::chars::record::{
    AlgorithmRef, EvaluationBasis, InputDigests, KernelVersion, LeftOut, Measurand, NotDecidableReason, Quantity,
    ResultRecord, ResultRecordBuilder, RunId, Uncertainty,
};
use fid_gdt::resolve::{resolve_chain, CharacteristicRef, CHAR_SCHEMA};
use fid_gps::resolve::Resolution;
use fid_kdec::eval::DEFAULT_WARN_RATIO;
use fid_kdec::{evaluate as decide, Catalog, DecisionRule, EvalInput, Outcome, RuleId, RuleRef, Tolerance};
use fid_kunc::{EvidenceClass, StatementParts, Uec0Reason};
use fid_num::kdec::Decimal;
use fid_scan_cmd::trace::{named, origins, Trace};
use fid_scan_cmd::{Allowed, Displacement, Element, Excluded, Outside, Record};

const UNIT: &str = "si:m";
/// What the displacement of a point covers and what it does not.
const DISPLACEMENT_IS: &str = "the most that steps of this project after the scan can have changed the value by; the \
     noise and error of the scan itself are not in it and belong to the uncertainty";
/// The component of a station of an edge comparison, as `SCAN.EDGE.EDEV` defines it.
const EDGE_ALGORITHM: &str = "scan.edge.edev@1.0.0";
/// The part of the tolerance width that the uncertainty of a pose may be for a decision [unverified:
/// provisional, `SCAN.CMP.CPT`].
const SMALL: f64 = 0.1;
/// So many measured points must be left at a place where some were left out, and as many as those
/// [unverified: provisional, `SCAN.CMP.CPT`].
const ENOUGH: u64 = 3;
/// What helps where data was changed that cannot be followed.
const HELP_WHOLE: &str =
    "a thickness and an edge are decided only on data that no step of this project moved, removed \
     or cut: use a mesh that was imported, or compare the original cloud at places on the surface";
/// What helps where points far from the nominal cannot be attributed.
const HELP_FAR: &str =
    "points below the part, such as those of a table, have to be excluded by name, or use a nominal \
     with two sides";

/// What helps where the shape was changed.
const HELP_SHAPE: &str =
    "compare the cloud before it was meshed, smoothed or thinned, or repeat that step with smaller cells or a \
     smaller deviation";
/// What helps where the face was not measured all around the place.
const HELP_GAP: &str =
    "the scan has no points of this face at the place, or a gap beside it wider than widest_gap_allowed, which \
     follows the distance between the points and is at most 1 mm; a mesh across a gap is no measurement. Scan the place again or more densely, or compare the scan before points \
     were removed";
/// What helps while the program decides no place of a scan.
const HELP_NOT_RELEASED: &str =
    "not decided: decisions on scans are not released yet. comparison says whether the value lies within the \
     limits, which is no decision; points_outside, displacement and speaks_against say what was measured around it";
/// What a comparison of a value with its limits is.
const COMPARISON_IS: &str = "a comparison of the value with the limits, not a decision";
/// What helps where another face is near and the sides of the points were guessed, with the commands for each
/// scan that has no measured normals.
fn help_side(project: &Project, actual: Option<Uuid>) -> String {
    let mut out = String::from(
        "the program guessed which side the points are on, and here that proves nothing: another face is within reach, \
         or the points lie so irregularly that a missing one would not show. Import the mesh that the software of the \
         scanner makes, or a cloud file with normals; meshing the cloud here does not help. Or give the position of \
         the scanner",
    );
    let scans = actual.and_then(|id| project.measured(id).ok()).unwrap_or_default();
    let bare = scans
        .iter()
        .map(|(id, _)| id)
        .filter(|id| project.cloud(**id).is_ok_and(|c| c.sparse.is_none() && c.data.attributes().normal.is_none()));
    let commands: Vec<String> = bare
        .take(NAMED_SCANS)
        .map(|id| {
            format!(
                "fid cloud estimate-normals --cloud {id} --k 12 ; fid cloud orient-normals --cloud NEW --mode \
                 sensor_origin --origin X,Y,Z"
            )
        })
        .collect();
    if !commands.is_empty() {
        out.push_str(&format!(
            ", for each scan before scans are merged: {}. NEW is the element that the first command makes, X,Y,Z the \
             position in metres in the frame of that scan",
            commands.join(" ; ")
        ));
    }
    out
}
/// Most scans whose commands are written out.
const NAMED_SCANS: usize = 8;
/// What helps where a point can have come from this face to another.
const HELP_SWAPPED: &str =
    "look at the points that points_outside.swapped names: each lies on another face where this one has a hole. If \
     it is an outlier, exclude it by name with a reason; else scan the place again, or give the position of the \
     scanner with cloud orient-normals --origin";

pub(crate) struct Item {
    pub char: CharId,
    /// The element that holds the latest result: the characteristic's own ID.
    pub element: Uuid,
    pub position: [f64; 3],
    /// The frame of the position; `None` when the element it is of is gone.
    pub frame: Option<fid_geo_types::FrameRef>,
    /// `deviation` or `thickness`.
    pub quantity: &'static str,
    /// The lower and the upper limit, in metres.
    pub limits: [f64; 2],
    /// The search radius in metres; zero for an edge and a thickness.
    pub radius: f64,
    pub value: Option<f64>,
    /// All but the journal entry.
    pub record: Option<ResultRecordBuilder<Interpreted>>,
    pub outcome: String,
    pub reason: Option<String>,
    /// While decisions are not released: the reason that would have withheld this one anyway.
    pub against: Option<String>,
    /// The record with an empty journal entry.
    pub trial: Option<ResultRecord>,
    /// How far earlier steps displaced the measured surface at the point.
    pub displaced: Displacement,
    /// The measured points beside it that are outside its tolerance; `None` where nobody looked.
    pub outside: Option<Outside>,
    /// Those of them that were left out by name.
    pub left_out: Option<LeftOut>,
    /// What a user can do about a refusal.
    pub help: Option<String>,
}
pub(crate) struct Evaluated {
    pub run: RunId,
    pub inputs: Vec<(Uuid, Digest)>,
    /// What happened to them before.
    pub traces: Vec<(Uuid, Trace)>,
    pub items: Vec<Item>,
    pub exclusion_reason: Option<String>,
    /// Triangles of the mesh that was read which are joined wrongly and were not used.
    pub not_used: u64,
}

fn optional(v: Option<f64>) -> CValue {
    v.map_or(CValue::Null, CValue::Num)
}

fn outside(o: &Outside) -> CValue {
    let worst =
        o.worst.iter().map(|(id, i, d)| obj([("deviation", CValue::Num(*d)), ("point", text(&format!("{id}:{i}")))]));
    let from = o.swapped_points.iter().map(|(id, i)| text(&format!("{id}:{i}")));
    let note = "the face of the place has a hole here and another face a point too many, so these points can belong \
                here";
    let swapped =
        [("count", CValue::Num(o.swapped as f64)), ("note", text(note)), ("points", CValue::Arr(from.collect()))];
    obj([
        ("gap", CValue::Bool(o.gap)),
        ("no_gap_of", if o.no_gap_of > 0. { CValue::Num(o.no_gap_of) } else { CValue::Null }),
        ("widest_gap_allowed", CValue::Num(o.widest)),
        (
            "excluded_outside",
            obj([
                ("count", CValue::Num(o.excluded_outside as f64)),
                ("worst", if o.excluded_outside > 0 { CValue::Num(o.excluded_worst) } else { CValue::Null }),
            ]),
        ),
        ("side_guessed", CValue::Bool(o.side_guessed)),
        ("swapped", if o.swapped > 0 { obj(swapped) } else { CValue::Null }),
        ("count", CValue::Num(o.count as f64)),
        ("excluded", CValue::Num(o.excluded as f64)),
        ("not_judged", fid_scan_cmd::behind(o.far, o.farthest)),
        ("of", CValue::Num(o.total as f64)),
        ("worst", CValue::Arr(worst.collect())),
    ])
}

/// The points a user leaves out: `element:index` or `element:first-last`, separated by commas.
fn exclusions(a: &Args<'_>) -> Result<Vec<Excluded>> {
    let wrong = || Error::Parameter("excluded");
    if a.has("excluded") != a.has("exclusion_reason") {
        return Err(wrong());
    }
    if !a.has("excluded") {
        return Ok(Vec::new());
    }
    if a.string("exclusion_reason")?.trim().is_empty() {
        return Err(Error::Parameter("exclusion_reason"));
    }
    let one = |s: &str| {
        let (element, range) = s.trim().split_once(':').ok_or_else(wrong)?;
        let (first, last) = range.split_once('-').unwrap_or((range, range));
        let index = |s: &str| s.parse::<u64>().map_err(|_| wrong());
        Ok(Excluded { element: Uuid::parse(element).map_err(|_| wrong())?, first: index(first)?, last: index(last)? })
    };
    a.string("excluded")?.split(',').map(one).collect()
}

impl Item {
    /// What a label reads.
    pub fn latest(&self, record: Option<&ResultRecord>) -> CValue {
        let of = |f: fn(&ResultRecord) -> &str| record.map_or(CValue::Null, |r| text(f(r)));
        obj([
            ("char", text(self.char.as_str())),
            ("coverage", self.coverage().as_deref().map_or(CValue::Null, text)),
            ("decision", text(&self.outcome)),
            ("evaluation_basis", of(|r| r.evaluation_basis().wire())),
            ("frame", self.frame.map_or(CValue::Null, fid_scan_cmd::frame_text)),
            ("help", self.help.as_deref().map_or(CValue::Null, text)),
            ("lower", CValue::Num(self.limits[0])),
            ("inside", self.inside().map_or(CValue::Null, CValue::Bool)),
            ("points_left_out", self.left_out.map_or(CValue::Null, |l| text(&l.note()))),
            ("quantity", text(self.quantity)),
            ("position", CValue::Arr(self.position.iter().map(|x| CValue::Num(*x)).collect())),
            // Without a record nothing says that the reading of the rules was signed off.
            ("provisional", CValue::Bool(record.is_none_or(requires_provisional_label))),
            ("reason", self.reason.as_deref().map_or(CValue::Null, text)),
            ("record", record.map_or(CValue::Null, |r| text(r.digest().as_str()))),
            ("uncertainty", of(|r| r.uncertainty().class().wire())),
            ("upper", CValue::Num(self.limits[1])),
            ("value", optional(self.value)),
        ])
    }
    /// Whether the value lies within the limits. This decides nothing.
    fn inside(&self) -> Option<bool> {
        let [lower, upper] = self.limits;
        self.value.map(|v| (lower..=upper).contains(&v))
    }
    /// How finely the place was looked at, so that nobody takes a good value for a proof against a pinhole.
    fn coverage(&self) -> Option<String> {
        let gap = self.outside.as_ref().map(|o| o.no_gap_of).filter(|g| *g > 0.)?;
        // Rounded up, so that it never says more than was looked at.
        let shown = (gap * 1e5).ceil() / 100.;
        Some(format!(
            "no gap wider than {shown:.2} mm between the measured points within {:.2} mm of the place; a smaller hole \
             would not be seen",
            self.radius * 1e3
        ))
    }
    fn comparison(&self) -> CValue {
        obj([
            ("inside", self.inside().map_or(CValue::Null, CValue::Bool)),
            ("lower", CValue::Num(self.limits[0])),
            ("note", text(COMPARISON_IS)),
            ("upper", CValue::Num(self.limits[1])),
        ])
    }
    fn row(&self) -> BTreeMap<String, CValue> {
        let reason = self.reason.as_deref().map_or(CValue::Null, text);
        let mut row: BTreeMap<String, CValue> = [
            ("char", text(self.char.as_str())),
            ("decision", text(&self.outcome)),
            ("help", self.help.as_deref().map_or(CValue::Null, text)),
            ("reason", reason),
            ("comparison", self.comparison()),
            ("coverage", self.coverage().as_deref().map_or(CValue::Null, text)),
            ("speaks_against", self.against.as_deref().map_or(CValue::Null, text)),
            ("value", optional(self.value)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        row.extend(self.displacement());
        row.insert("points_outside".into(), self.outside.as_ref().map_or(CValue::Null, outside));
        let left_out = self.left_out.map(|l| {
            let count = |v: u64| CValue::Num(v as f64);
            obj([("count", count(l.count)), ("note", text(&l.note())), ("of", count(l.of))])
        });
        row.insert("points_left_out".into(), left_out.unwrap_or(CValue::Null));
        row
    }
    /// The displacement used and where it was taken.
    fn displacement(&self) -> [(String, CValue); 2] {
        let from = if self.displaced.whole_mesh { "whole_mesh" } else { "place" };
        [
            ("displacement".into(), optional(Some(self.displaced.metres).filter(|d| d.is_finite()))),
            ("displacement_of".into(), text(from)),
        ]
    }
    /// For the event: the record cannot name its own entry, so the one with an empty entry stands for it.
    pub fn journalled(&self) -> CValue {
        let mut row = self.row();
        let trial = self.trial.as_ref().map_or(CValue::Null, |r| text(r.digest().as_str()));
        row.insert("record_without_entry".into(), trial);
        CValue::Obj(row)
    }
}

impl Evaluated {
    pub fn report(&self, records: &[ResultRecord]) -> CValue {
        let mut made = records.iter();
        let rows = self.items.iter().map(|item| {
            let mut row = item.row();
            let record = if item.record.is_some() { made.next() } else { None };
            row.insert("record".into(), record.map_or(CValue::Null, |r| text(r.digest().as_str())));
            if let Some(r) = record {
                row.insert("evaluation_basis".into(), text(r.evaluation_basis().wire()));
                row.insert("interpretation".into(), text(r.interpretation().as_str()));
                row.insert("provisional".into(), CValue::Bool(requires_provisional_label(r)));
                row.insert("uncertainty".into(), text(r.uncertainty().class().wire()));
            }
            CValue::Obj(row)
        });
        let rows = CValue::Arr(rows.collect());
        let mut report = BTreeMap::from([
            ("points".to_owned(), rows),
            ("run".to_owned(), text(self.run.as_str())),
            ("unit".to_owned(), text(UNIT)),
        ]);
        report.extend(named(&self.traces));
        report.extend(origins(&self.traces));
        if let Some(reason) = &self.exclusion_reason {
            report.insert("exclusion_reason".to_owned(), text(reason));
        }
        let changed = NotDecidableReason::ShapeChanged.wire();
        let undecided = self.items.iter().filter(|i| i.reason.as_deref() == Some(changed)).count() as f64;
        let row = [
            ("count", CValue::Num(undecided)),
            ("points", CValue::Num(self.items.len() as f64)),
            ("share", CValue::Num(undecided / self.items.len() as f64)),
        ];
        report.insert("not_decidable_shape_changed".to_owned(), obj(row));
        report.insert("displacement_is".to_owned(), text(DISPLACEMENT_IS));
        if self.not_used > 0 {
            let note = "these triangles of the mesh are joined wrongly, so that one of them faces inwards, and were \
                        not used; mesh check-defects says where they are and mesh repair mends them";
            let row = [("count", CValue::Num(self.not_used as f64)), ("note", text(note))];
            report.insert("triangles_not_used".to_owned(), obj(row));
        }
        CValue::Obj(report)
    }
}

/// The built-in rule a reference names, ready to run.
pub(crate) fn rule(r: &RuleRef) -> Result<DecisionRule> {
    if matches!(r.id, RuleId::GuardBand { r: None }) {
        return Err(Error::Decision("the guard band has no width factor".into()));
    }
    Catalog::builtin().and_then(|c| c.resolve(r)).map_err(|e| Error::Decision(e.to_string()))
}

pub(crate) fn vector(v: Option<&CValue>) -> Option<[f64; 3]> {
    let Some(CValue::Arr(a)) = v else { return None };
    let v: Vec<f64> = a.iter().filter_map(|x| if let CValue::Num(x) = x { Some(*x) } else { None }).collect();
    v.try_into().ok()
}
pub(crate) fn station(r: &Record, index: u64) -> Option<&BTreeMap<String, CValue>> {
    let Some(CValue::Arr(rows)) = r.get("stations") else { return None };
    match rows.get(usize::try_from(index).ok()?) {
        Some(CValue::Obj(o)) => Some(o),
        _ => None,
    }
}

/// A point with the name of its chain's characteristic, its measurand and its algorithm.
struct Asked {
    id: CharId,
    element: Uuid,
    digest: Digest,
    point: Point,
}
impl Asked {
    fn characteristic(&self) -> &'static str {
        if matches!(self.point.source, Source::Thickness { .. }) {
            "thickness"
        } else {
            "deviation"
        }
    }
    fn frame(&self, p: &Project) -> Option<fid_geo_types::FrameRef> {
        match &self.point.source {
            Source::Surface { frame, .. } => Some(*frame),
            Source::Edge { comparison, .. } => {
                p.record(*comparison, "edge_comparison").and_then(|r| p.frame_of(r.source).ok())
            }
            Source::Thickness { field, .. } => p.scalar(*field).and_then(|f| p.frame_of(f.source).ok()),
        }
    }
    fn measurand(&self) -> String {
        match &self.point.source {
            Source::Surface { along, .. } => format!("deviation(comparison_point, {})", along.as_str()),
            Source::Edge { station, component, .. } => {
                format!("deviation(edge station {station}, {})", component.as_str())
            }
            Source::Thickness { point, .. } => format!("thickness(field point {point})"),
        }
    }
}

fn chain(id: &CharId, characteristic: &str) -> Result<CharacteristicRef> {
    let doc = obj([
        ("char", text(id.as_str())),
        ("characteristic", text(characteristic)),
        ("modifiers", CValue::Arr(Vec::new())),
        ("override", CValue::Null),
        ("schema", text(CHAR_SCHEMA)),
    ]);
    CharacteristicRef::parse(&canonical(&doc)?).map_err(Error::Chain)
}

/// A place on the surface, by its index among the points asked for, and the direction of its value.
type Probed = (usize, fid_scan_cmd::Probe, [f64; 3]);
/// A value with its algorithm and what it was read from.
struct Value {
    value: Option<f64>,
    algorithm: String,
    digests: Vec<Digest>,
    /// The elements that hold measured data.
    sources: Vec<Uuid>,
    /// How far earlier steps displaced the surface there; `None` when only the whole is known.
    displaced: Option<Displacement>,
    outside: Option<Outside>,
}
/// A position and a direction.
type Place = ([f64; 3], [f64; 3]);
/// Values in the order of `asked`, and all inputs.
type Read = (Vec<Value>, Vec<(Uuid, Digest)>);

fn read(p: &Project, a: &Args<'_>, asked: &[Asked]) -> Result<Read> {
    let mut inputs = Vec::new();
    let mut probes: BTreeMap<[u8; 16], Vec<Probed>> = BTreeMap::new();
    let mut out = Vec::new();
    let mut placed: BTreeMap<Uuid, Vec<Place>> = BTreeMap::new();
    for (i, q) in asked.iter().enumerate() {
        out.push(match &q.point.source {
            Source::Surface { nominal: (id, digest), frame, probe, along } => {
                // The point was put on that nominal, and its value is a deviation from it.
                if p.elements.get(id).is_none_or(|e| e.digest() != *digest) {
                    return Err(Error::Stale(id.to_string()));
                }
                inputs.push((*id, *digest));
                placed.entry(*id).or_default().push((probe.position, probe.direction));
                if let Along::Axis(_, Some(named)) = along {
                    inputs.push(*named);
                }
                let along = along.vector(p, *frame, probe.direction)?;
                probes.entry(frame.to_bytes()).or_default().push((i, *probe, along));
                Value {
                    value: None,
                    algorithm: Project::probe_algorithm().to_owned(),
                    digests: vec![q.digest],
                    sources: Vec::new(),
                    displaced: None,
                    outside: None,
                }
            }
            Source::Edge { comparison, digest, station: at, component } => {
                let stale = || Error::Stale(comparison.to_string());
                let r = p.record(*comparison, "edge_comparison").filter(|r| r.digest() == *digest).ok_or_else(stale)?;
                let row = station(r, *at).ok_or_else(stale)?;
                let value = match row.get(component.as_str()) {
                    Some(CValue::Num(v)) => Some(*v),
                    _ => None,
                };
                inputs.push((*comparison, *digest));
                Value {
                    value,
                    algorithm: EDGE_ALGORITHM.to_owned(),
                    digests: vec![q.digest, *digest],
                    sources: vec![*comparison],
                    displaced: None,
                    outside: None,
                }
            }
            Source::Thickness { field, digest, point } => {
                let stale = || Error::Stale(field.to_string());
                let Some(Element::Thickness { field: f, .. }) = p.elements.get(field) else { return Err(stale()) };
                let scalar = p.scalar(*field).filter(|s| s.digest == *digest).ok_or_else(stale)?;
                let i = usize::try_from(*point).map_err(|_| stale())?;
                let valid = scalar.status.get(i).ok_or_else(stale)?.as_str() == "VALID";
                // A ball held back by an edge is smaller than the wall is thick there (D-095).
                let limited = scalar.marked.is_some_and(|m| m.get(i) == Some(&true));
                let value = scalar.values.get(i).copied().filter(|_| valid && !limited);
                inputs.push((*field, *digest));
                let algorithm = f.provenance().definition.method().to_owned();
                Value {
                    value,
                    algorithm,
                    digests: vec![q.digest, *digest],
                    sources: vec![*field],
                    displaced: None,
                    outside: None,
                }
            }
        });
    }
    // An edit of the characteristic can have moved it.
    for (nominal, places) in &placed {
        p.on_nominal(*nominal, places, point::ON_NOMINAL)?;
    }
    if probes.is_empty() {
        if a.has("actual") || a.has("alignment") || a.has("excluded") || a.has("exclusion_reason") {
            return Err(Error::Parameter("actual"));
        }
        inputs.sort();
        inputs.dedup();
        return Ok((out, inputs));
    }
    let actual = a.id("actual")?;
    let alignment = if a.has("alignment") { Some(a.id("alignment")?) } else { None };
    let mut read = Vec::new();
    for id in [Some(actual), alignment].into_iter().flatten() {
        let e = p.elements.get(&id).ok_or(Error::Parameter("actual"))?;
        read.push((id, e.digest()));
    }
    // The measured points beside every place, by the nominal it is on.
    let excluded = exclusions(a)?;
    let mut around: BTreeMap<usize, Outside> = BTreeMap::new();
    for nominal in placed.keys() {
        let mut places = Vec::new();
        for (i, probe, along) in probes.values().flatten() {
            let Some(q) = asked.get(*i) else { continue };
            if matches!(&q.point.source, Source::Surface { nominal: (id, _), .. } if id == nominal) {
                places.push((*i, (*probe, Allowed { lower: q.point.lower, upper: q.point.upper, along: *along })));
            }
        }
        let list: Vec<_> = places.iter().map(|p| p.1).collect();
        let found = p.outside(actual, alignment, *nominal, &list, &excluded)?;
        around.extend(places.iter().map(|p| p.0).zip(found));
    }
    for (frame, group) in probes {
        let list: Vec<_> = group.iter().map(|g| g.1).collect();
        let found = p.read_probes(actual, alignment, fid_geo_types::FrameRef::from_bytes(frame), &list)?;
        let displaced = p.displaced_at_probes(actual, alignment, &list, &found)?;
        for (((i, _, along), v), displaced) in group.into_iter().zip(found).zip(displaced) {
            if let Some(slot) = out.get_mut(i) {
                slot.value = v.map(|v| (v[0] * along[0] + v[1] * along[1]) + v[2] * along[2] + 0.);
                slot.digests.extend(read.iter().map(|r| r.1));
                slot.sources.extend(read.iter().map(|r| r.0));
                slot.displaced = Some(displaced);
                slot.outside = around.get_mut(&i).map(std::mem::take);
            }
        }
    }
    inputs.extend(read);
    inputs.sort();
    inputs.dedup();
    Ok((out, inputs))
}

pub(crate) fn evaluate(s: &State, env: &Env<'_>, who: Principal, a: &Args<'_>) -> Result<Evaluated> {
    let branch = Branch::for_principal(who);
    let mut asked: Vec<Asked> = Vec::new();
    for element in a.ids("points")? {
        let name = element.to_string();
        let id = CharId::parse(&name).ok_or_else(|| Error::NotAPoint(name.clone()))?;
        let stored = s.gdt.get(branch, &id).ok_or(CharError::NotFound)?;
        let c = stored.characteristic();
        let point = Point::of(&c.parts().kind).ok_or(Error::NotAPoint(name))?;
        if asked.iter().any(|q| q.id == id) {
            return Err(RecordError::DuplicateResult.into());
        }
        asked.push(Asked { id, element, digest: hash(&canonical(&c.to_value())?), point });
    }
    if asked.is_empty() {
        return Err(Error::Parameter("points"));
    }
    // The governing spec and the operator chain come first: without them nothing is measured.
    let mut resolved = Vec::new();
    for q in &asked {
        let r = chain(&q.id, q.characteristic())?;
        match resolve_chain(&s.gdt.specs, &s.gdt.dprof, who, &r, env.table).map_err(Error::Chain)? {
            Resolution::Resolved(r) => resolved.push(r),
            other => return Err(Error::NoChain(other.outcome())),
        }
    }
    let (values, inputs) = read(&s.project, a, &asked)?;
    let traces: Vec<(Uuid, Trace)> = inputs.iter().map(|(id, _)| (*id, s.project.trace(*id))).collect();
    let run = match a.string("run") {
        Ok(r) => r.to_owned(),
        // One run per set of measured data with what happened to it, points as they are defined, and uncertainties.
        Err(_) => {
            let mut bytes: Vec<u8> = inputs.iter().flat_map(|(_, d)| d.to_bytes()).collect();
            for q in &asked {
                bytes.extend(q.digest.to_bytes());
                bytes.extend(env.statements.get(&q.id).map_or(Digest::TOMBSTONE, |s| s.digest()).to_bytes());
            }
            // Two meshes can be equal although only one of them lost something on the way.
            let before = named(&traces);
            if !before.is_empty() {
                bytes.extend(hash(&canonical(&CValue::Obj(before.into_iter().collect()))?).to_bytes());
            }
            if a.has("excluded") {
                bytes.extend(a.string("excluded")?.as_bytes());
                bytes.push(0);
                bytes.extend(a.string("exclusion_reason")?.as_bytes());
            }
            let digest = hash(&bytes);
            format!("scan-{}", digest.as_str().trim_start_matches("sha256:"))
        }
    };
    let run = RunId::parse(&run)?;
    let mut items = Vec::new();
    for ((q, chain), read) in asked.into_iter().zip(resolved).zip(values) {
        let Value { value, algorithm, mut digests, sources, displaced, outside } = read;
        let left_out =
            outside.as_ref().filter(|o| o.excluded > 0).map(|o| LeftOut { count: o.excluded, of: o.total, by: who });
        let mut item = Item {
            char: q.id.clone(),
            element: q.element,
            position: q.point.position,
            frame: q.frame(&s.project),
            quantity: q.characteristic(),
            value,
            record: None,
            limits: [q.point.lower, q.point.upper],
            radius: if let Source::Surface { probe, .. } = &q.point.source { probe.search_radius } else { 0. },
            outcome: "NOT_DECIDABLE".into(),
            reason: Some("no_match".into()),
            against: None,
            trial: None,
            displaced: displaced.unwrap_or_default(),
            outside,
            left_out,
            help: None,
        };
        // Points that a user left out are a reason of their own.
        let nothing = item.outside.as_ref().is_some_and(|o| o.nothing_here && o.excluded == 0);
        let within = |v: &f64| (q.point.lower..=q.point.upper).contains(v);
        let Some(value) = value.filter(|v| !(nothing && within(v))) else {
            item.value = None;
            item.help = item.outside.as_ref().map(|_| HELP_GAP.to_owned());
            items.push(item);
            continue;
        };
        if s.results.is_taken(who, &run, &q.id, None) {
            return Err(RecordError::DuplicateResult.into());
        }
        let statement = match env.statements.get(&q.id) {
            Some(s) => s.clone(),
            None => {
                let mut parts = StatementParts::new(EvidenceClass::Uec0);
                parts.uec0_reason = Some(Uec0Reason::UMissing);
                UncertaintyStatement::new(parts).map_err(|e| Error::Decision(e.to_string()))?
            }
        };
        // The record names what was read and what had happened to it before.
        let before: Vec<(Uuid, Trace)> = traces.iter().filter(|(id, _)| sources.contains(id)).cloned().collect();
        // An edge and a thickness have no place that could be followed or looked at. No bound is known for
        // them: a turned normal or the angle between two faces changes them by more than the displacement.
        let followed = matches!(q.point.source, Source::Surface { .. });
        let removed = before.iter().flat_map(|(_, t)| &t.steps);
        let removed = removed.map(|s| s.change.removed_points + s.change.removed_triangles).sum::<u64>() > 0;
        let whole = before.iter().map(|(_, t)| t.displacement).sum::<f64>();
        let displaced = displaced.unwrap_or(Displacement { metres: whole, whole_mesh: whole > 0. });
        item.displaced = displaced;
        let mut known = named(&before);
        let beside = item.outside.as_ref().filter(|o| o.count + o.excluded + o.far + o.swapped > 0);
        if let Some(o) = beside {
            known.push(("points_outside".into(), self::outside(o)));
            if let Ok(reason) = a.string("exclusion_reason") {
                known.push(("exclusion_reason".into(), text(reason)));
            }
        }
        if !known.is_empty() {
            known.extend(item.displacement());
            digests.push(hash(&canonical(&CValue::Obj(known.into_iter().collect()))?));
        }
        let mut doubt = None;
        let decision = match &q.point.decision_rule {
            None => None,
            Some(r) => {
                let tolerance = Tolerance {
                    lsl: Some(point::decimal(q.point.lower)?),
                    usl: Some(point::decimal(q.point.upper)?),
                    unit: UNIT.to_owned(),
                };
                let failed = |e: &dyn fmt::Display| Error::Decision(e.to_string());
                let rule = rule(r)?;
                let at = |value: f64| {
                    let input = EvalInput {
                        value,
                        statement: &statement,
                        tolerance: &tolerance,
                        rule: &rule,
                        warn_ratio: Decimal::parse(DEFAULT_WARN_RATIO).map_err(|e| failed(&e))?,
                    };
                    Ok::<_, Error>(decide(&input).map_err(|e| failed(&e))?.decision().clone())
                };
                let decision = at(value)?;
                if !matches!(decision.outcome(), Outcome::NotDecidable(_)) {
                    let small = SMALL * (q.point.upper - q.point.lower);
                    let moved = displaced.metres;
                    let mut fits = before.iter().flat_map(|(_, t)| &t.fits);
                    let middle = 0.5 * (q.point.lower + q.point.upper);
                    // The unchanged surface could give any value up to `moved` away. The outcome changes
                    // only at the limits, so the two ends show it, and the middle of the tolerance when it
                    // lies between them.
                    let other = |v: f64| Ok::<_, Error>(at(v)?.outcome() != decision.outcome());
                    if removed && !followed {
                        doubt = Some(NotDecidableReason::PointsNotChecked);
                    } else if moved > 0.
                        && (!followed
                            || !moved.is_finite()
                            || other(value - moved)?
                            || other(value + moved)?
                            || ((value - middle).abs() < moved && other(middle)?))
                    {
                        doubt = Some(NotDecidableReason::ShapeChanged);
                    } else if fits.any(|f| !f.warnings.is_empty() || f.pose_uncertainty.is_none_or(|u| u > small)) {
                        doubt = Some(NotDecidableReason::DoubtfulRegistration);
                    } else if left_out.is_some_and(|l| l.of - l.count < ENOUGH.max(l.count)) {
                        doubt = Some(NotDecidableReason::TooFewPointsLeft);
                    } else if decision.outcome() == Outcome::Conforms {
                        if beside.is_some_and(|o| o.count > 0) {
                            doubt = Some(NotDecidableReason::PointsOutsideTolerance);
                        } else if beside.is_some_and(|o| o.swapped > 0) {
                            doubt = Some(NotDecidableReason::PointsSwapped);
                        } else if item.outside.as_ref().is_some_and(|o| o.side_guessed) {
                            doubt = Some(NotDecidableReason::SideNotMeasured);
                        } else if left_out.is_some_and(|l| l.by != Principal::Human) {
                            doubt = Some(NotDecidableReason::ExclusionNotAccepted);
                        }
                    }
                }
                if !s.decides {
                    let own =
                        matches!(decision.outcome(), Outcome::NotDecidable(_)).then(|| decision.outcome().reason());
                    item.against = doubt.map(|d| d.wire().to_owned()).or(own.flatten().map(|r| r.wire().to_owned()));
                    doubt = Some(NotDecidableReason::DecisionNotReleased);
                }
                doubt.is_none().then_some(decision)
            }
        };
        // Good is only what was measured all around.
        let good = decision.as_ref().is_some_and(|d| d.outcome() == Outcome::Conforms);
        if good && item.outside.as_ref().is_some_and(|o| !o.proves()) {
            item.value = None;
            item.help = Some(HELP_GAP.to_owned());
            items.push(item);
            continue;
        }
        let missing = || Error::NoChain("UNRESOLVED");
        let row = env.table.and_then(|t| t.get(chain.row().as_str())).ok_or_else(missing)?;
        let wrong = |e| Error::Chain(CommandError::Spec(e));
        let gs = s.gdt.specs.require_governing_spec(who, q.id.as_str(), &s.gdt.dprof).map_err(wrong)?;
        let profile = s.gdt.dprof.resolve(branch, gs.defaults_profile()).map_err(|e| wrong(e.into()))?;
        let record = ResultRecordBuilder::new(run.clone(), q.id.clone())
            .measurand(Measurand::parse(&q.measurand())?)
            .evaluation_basis(EvaluationBasis::Points)
            .value(Quantity::new(value, UNIT)?)
            .uncertainty(Uncertainty::of(&statement))
            .spec(gs.clone())
            .algorithm(AlgorithmRef::parse(&algorithm)?)
            .kernel_version(KernelVersion::parse(env!("CARGO_PKG_VERSION"))?)
            .input_digests(InputDigests::new(digests)?)
            .resolved(&chain)
            .interpretation(&[row], Some(profile.doc()), env.register);
        let radius = if let Source::Surface { probe, .. } = &q.point.source { probe.search_radius } else { 0. };
        // While nothing is decided, what would help against the reason behind it is said as well.
        let behind = NotDecidableReason::ALL.iter().find(|r| item.against.as_deref() == Some(r.wire())).copied();
        let of = |reason: Option<NotDecidableReason>| match reason {
            Some(NotDecidableReason::PointsNotChecked | NotDecidableReason::ShapeChanged) if !followed => {
                Some(HELP_WHOLE.to_owned())
            }
            Some(NotDecidableReason::PointsOutsideTolerance) => {
                let far = beside.and_then(|o| o.worst.first()).filter(|w| w.2.abs() > radius);
                far.map(|_| HELP_FAR.to_owned())
            }
            Some(NotDecidableReason::ShapeChanged) => Some(HELP_SHAPE.to_owned()),
            Some(NotDecidableReason::SideNotMeasured) => Some(help_side(&s.project, a.id("actual").ok())),
            Some(NotDecidableReason::PointsSwapped) => Some(HELP_SWAPPED.to_owned()),
            _ => None,
        };
        item.help = if doubt == Some(NotDecidableReason::DecisionNotReleased) {
            let more = of(behind).map(|h| format!(". What would help besides: {h}")).unwrap_or_default();
            Some(format!("{HELP_NOT_RELEASED}{more}"))
        } else {
            of(doubt)
        };
        let record = match left_out {
            Some(l) => record.points_left_out(l),
            None => record,
        };
        let record = match (doubt, &q.point.decision_rule) {
            (Some(reason), Some(rule)) => record.doubt(rule, reason),
            (_, rule) => record.bind_decision(rule.as_ref(), decision),
        };
        let trial = record.clone().journal_entry(Digest::TOMBSTONE).finish()?;
        item.outcome = trial.decision().outcome().to_owned();
        item.reason = trial.decision().reason().map(str::to_owned);
        item.record = Some(record);
        item.trial = Some(trial);
        items.push(item);
    }
    let exclusion_reason = a.string("exclusion_reason").ok().map(str::to_owned);
    let not_used = if a.has("actual") { s.project.badly_joined(a.id("actual")?) } else { 0 };
    Ok(Evaluated { run, inputs, traces, items, exclusion_reason, not_used })
}
