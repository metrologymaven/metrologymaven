//! Evaluation: value, uncertainty, statement and the record of every point.
use super::against::{self, Before};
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
use fid_kunc::{EvidenceClass, StatementParts, Uec0Reason};
use fid_scan_cmd::trace::{named, origins, Trace};
use fid_scan_cmd::{Allowed, Around, Displacement, Element, Excluded, Record, Told};

const UNIT: &str = "si:m";
/// What the displacement of a point covers and what it does not.
const DISPLACEMENT_IS: &str = "the most that steps of this project after the scan can have changed the value by; the \
     noise and error of the scan itself are not in it and belong to the uncertainty";
/// The component of a station of an edge comparison, as `SCAN.EDGE.EDEV` defines it.
const EDGE_ALGORITHM: &str = "scan.edge.edev@1.0.0";
/// The part of the width between the limits that the uncertainty of a pose may have without a word
/// [unverified: provisional, `SCAN.CMP.CPT`].
const SMALL: f64 = 0.1;

pub(crate) struct Item {
    pub char: CharId,
    /// The element that holds the latest result: the characteristic's own ID.
    pub element: Uuid,
    /// The name a person gave the point.
    pub name: Option<String>,
    pub position: [f64; 3],
    /// The frame of the position; `None` when the element it is of is gone.
    pub frame: Option<fid_geo_types::FrameRef>,
    /// `deviation` or `thickness`.
    pub quantity: &'static str,
    /// The lower and the upper limit, in metres.
    pub limits: [f64; 2],
    pub value: Option<f64>,
    /// All but the journal entry.
    pub record: Option<ResultRecordBuilder<Interpreted>>,
    pub outcome: String,
    pub reason: String,
    /// The record with an empty journal entry.
    pub trial: Option<ResultRecord>,
    /// How far earlier steps displaced the measured surface at the point.
    pub displaced: Displacement,
    /// What was measured around it, and what speaks against relying on the value.
    pub told: Told,
    /// Those of them that were left out by name.
    pub left_out: Option<LeftOut>,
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
            ("decision", text(&self.outcome)),
            ("evaluation_basis", of(|r| r.evaluation_basis().wire())),
            ("frame", self.frame.map_or(CValue::Null, fid_scan_cmd::frame_text)),
            ("lower", CValue::Num(self.limits[0])),
            ("name", self.name.as_deref().map_or(CValue::Null, text)),
            ("inside", self.inside().map_or(CValue::Null, CValue::Bool)),
            ("points_left_out", self.left_out.map_or(CValue::Null, |l| text(&l.note()))),
            ("quantity", text(self.quantity)),
            ("position", CValue::Arr(self.position.iter().map(|x| CValue::Num(*x)).collect())),
            // Without a record nothing says that the reading of the rules was signed off.
            ("provisional", CValue::Bool(record.is_none_or(requires_provisional_label))),
            ("reason", text(&self.reason)),
            ("statement", self.told.data()),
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
    fn comparison(&self) -> CValue {
        obj([
            ("inside", self.inside().map_or(CValue::Null, CValue::Bool)),
            ("lower", CValue::Num(self.limits[0])),
            ("upper", CValue::Num(self.limits[1])),
        ])
    }
    /// The row of a report: what the project keeps and its words.
    fn worded(&self) -> BTreeMap<String, CValue> {
        let mut row = self.row();
        let against = self.told.reasons().map(|(code, means, help)| {
            obj([("help", help.map_or(CValue::Null, text)), ("means", text(means)), ("reason", text(code))])
        });
        row.insert("speaks_against".into(), CValue::Arr(against.collect()));
        if let Some(CValue::Obj(statement)) = row.get_mut("statement") {
            statement.remove("against");
            statement.insert("text".into(), text(&self.told.words()));
        }
        row
    }
    /// What the project keeps of the point. It has no sentences, so that another wording changes no project.
    fn row(&self) -> BTreeMap<String, CValue> {
        let reason = text(&self.reason);
        let mut row: BTreeMap<String, CValue> = [
            ("char", text(self.char.as_str())),
            ("decision", text(&self.outcome)),
            ("reason", reason),
            ("comparison", self.comparison()),
            ("statement", self.told.data()),
            ("value", optional(self.value)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        row.extend(self.displacement());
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
            let mut row = item.worded();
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
    name: Option<String>,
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

/// A place to look from and what is allowed there.
type Look = (fid_scan_cmd::Probe, Allowed);
/// A place on the surface, by its index among the points asked for, and the direction of its value.
type Probed = (usize, fid_scan_cmd::Probe, Option<[f64; 3]>);
/// A value with its algorithm and what it was read from.
struct Value {
    value: Option<f64>,
    algorithm: String,
    digests: Vec<Digest>,
    /// The elements that hold measured data.
    sources: Vec<Uuid>,
    /// How far earlier steps displaced the surface there; `None` when only the whole is known.
    displaced: Option<Displacement>,
    around: Option<Around>,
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
                let axis = along.axis(p, *frame)?;
                probes.entry(frame.to_bytes()).or_default().push((i, *probe, axis));
                Value {
                    value: None,
                    algorithm: Project::probe_algorithm().to_owned(),
                    digests: vec![q.digest],
                    sources: Vec::new(),
                    displaced: None,
                    around: None,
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
                    around: None,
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
                    around: None,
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
    let alignment = a.alignment()?;
    let mut read = Vec::new();
    for id in [Some(actual), alignment].into_iter().flatten() {
        let e = p.elements.get(&id).ok_or(Error::Parameter("actual"))?;
        read.push((id, e.digest()));
    }
    // The measured points beside every place, by the nominal it is on.
    let excluded = exclusions(a)?;
    let mut around: BTreeMap<usize, Around> = BTreeMap::new();
    for nominal in placed.keys() {
        let mut places = Vec::new();
        for (i, probe, along) in probes.values().flatten() {
            let Some(q) = asked.get(*i) else { continue };
            if matches!(&q.point.source, Source::Surface { nominal: (id, _), .. } if id == nominal) {
                places.push((*i, (*probe, Allowed { lower: q.point.lower, upper: q.point.upper, along: *along })));
            }
        }
        let list: Vec<_> = places.iter().map(|p| p.1).collect();
        let found = p.around(actual, alignment, *nominal, &list, &excluded)?;
        around.extend(places.iter().map(|p| p.0).zip(found));
    }
    for (frame, group) in probes {
        let list: Vec<_> = group.iter().map(|g| g.1).collect();
        let mut found = p.read_probes(actual, alignment, fid_geo_types::FrameRef::from_bytes(frame), &list)?;
        // Where the side of a normal was guessed wrong, the point is read without it.
        let mut again: BTreeMap<Uuid, Vec<(usize, Look)>> = BTreeMap::new();
        for (slot, (i, probe, along)) in group.iter().enumerate().filter(|(slot, _)| found.get(*slot) == Some(&None)) {
            let Some(q) = asked.get(*i) else { continue };
            let Source::Surface { nominal: (nominal, _), .. } = &q.point.source else { continue };
            let allowed = Allowed { lower: q.point.lower, upper: q.point.upper, along: *along };
            again.entry(*nominal).or_default().push((slot, (*probe, allowed)));
        }
        for (nominal, places) in again {
            let list: Vec<_> = places.iter().map(|p| p.1).collect();
            for ((slot, _), v) in places.iter().zip(p.read_guessed(actual, alignment, nominal, &list)?) {
                if let Some(slot) = found.get_mut(*slot) {
                    *slot = v;
                }
            }
        }
        let displaced = p.displaced_at_probes(actual, alignment, &list, &found)?;
        for (((i, probe, axis), v), displaced) in group.into_iter().zip(found).zip(displaced) {
            if let Some(slot) = out.get_mut(i) {
                let along = axis.unwrap_or(probe.direction);
                slot.value = v.map(|v| (v[0] * along[0] + v[1] * along[1]) + v[2] * along[2] + 0.);
                slot.digests.extend(read.iter().map(|r| r.1));
                slot.sources.extend(read.iter().map(|r| r.0));
                slot.displaced = Some(displaced);
                slot.around = around.get_mut(&i).map(std::mem::take);
            }
        }
    }
    inputs.extend(read);
    inputs.sort();
    inputs.dedup();
    Ok((out, inputs))
}

pub(crate) fn evaluate(s: &State, env: &Env<'_>, who: Principal, a: &Args<'_>) -> Result<Evaluated> {
    let holder = s.holder(who);
    let branch = Branch::for_principal(holder);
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
        let name = c.parts().definition.name.as_ref().map(|n| n.as_str().to_owned());
        asked.push(Asked { id, name, element, digest: hash(&canonical(&c.to_value())?), point });
    }
    if asked.is_empty() {
        return Err(Error::Parameter("points"));
    }
    // The governing spec and the operator chain come first: without them nothing is measured.
    let mut resolved = Vec::new();
    for q in &asked {
        // A point without a governing spec is compared and described, and gets no record.
        if !matches!(s.gdt.specs.governing_spec(branch, &q.id), Some(Some(_))) {
            resolved.push(None);
            continue;
        }
        let r = chain(&q.id, q.characteristic())?;
        match resolve_chain(&s.gdt.specs, &s.gdt.dprof, holder, &r, env.table).map_err(Error::Chain)? {
            Resolution::Resolved(r) => resolved.push(Some(r)),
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
        let Value { value, algorithm, mut digests, sources, displaced, around } = read;
        let left_out = around.as_ref().filter(|o| o.left_out > 0).map(|o| LeftOut {
            count: o.left_out,
            of: o.within + o.outside + o.left_out,
            by: who,
        });
        // A mesh across a gap is no measurement, unless its value shows that something is wrong. And a point of a
        // scan that may lie elsewhere shows neither.
        let within = |v: &f64| (q.point.lower..=q.point.upper).contains(v);
        let withheld = |o: &Around, v: &f64| {
            // Whatever a user left out, it does not make a point of a doubtful scan, or one without an answer, a sure one.
            o.nothing_here && (o.unplaced + o.no_answer > 0 || (o.left_out == 0 && within(v)))
        };
        let value = value.filter(|v| !around.as_ref().is_some_and(|o| withheld(o, v)));
        let lost = around.as_ref().is_some_and(|o| o.nothing_here && o.no_answer > 0);
        let statement = match env.statements.get(&q.id) {
            Some(s) => s.clone(),
            None => {
                let mut parts = StatementParts::new(EvidenceClass::Uec0);
                parts.uec0_reason = Some(Uec0Reason::UMissing);
                UncertaintyStatement::new(parts).map_err(|_| Error::Parameter("uncertainty"))?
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
        let small = SMALL * (q.point.upper - q.point.lower);
        let mut fits = before.iter().flat_map(|(_, t)| &t.fits);
        let doubtful = (followed
            && env.pose_doubts.is_some_and(|d| d.iter().any(|d| d != "not_aligned" && d != "made_from_this_scan")))
            || fits.any(|f| !f.warnings.is_empty() || f.pose_uncertainty_at_least.is_none_or(|u| u > small));
        let no_uncertainty = statement.class() == EvidenceClass::Uec0;
        let mut item = Item {
            char: q.id.clone(),
            element: q.element,
            name: q.name.clone(),
            position: q.point.position,
            frame: q.frame(&s.project),
            quantity: q.characteristic(),
            value,
            record: None,
            limits: [q.point.lower, q.point.upper],
            outcome: "NOT_DECIDABLE".into(),
            reason: match value {
                Some(_) => NotDecidableReason::SampledOnly.wire(),
                None if lost => "points_not_judged",
                None => "no_match",
            }
            .into(),
            trial: None,
            displaced,
            told: Told {
                around,
                radius: if let Source::Surface { probe, .. } = &q.point.source { probe.search_radius } else { 0. },
                pose: env.pose_doubts.map(<[String]>::to_vec).filter(|_| followed),
                against: Vec::new(),
            },
            left_out,
        };
        item.told.against =
            against::of(&item, &Before { followed, removed, doubtful, no_spec: chain.is_none(), no_uncertainty });
        let (Some(value), Some(chain)) = (value, chain) else {
            items.push(item);
            continue;
        };
        if s.results.is_taken(holder, &run, &q.id, None) {
            return Err(RecordError::DuplicateResult.into());
        }
        let mut known = named(&before);
        if item.told.around.is_some() {
            known.push(("statement".into(), item.told.data()));
            if let Ok(reason) = a.string("exclusion_reason") {
                known.push(("exclusion_reason".into(), text(reason)));
            }
        }
        known.extend(item.displacement());
        digests.push(hash(&canonical(&CValue::Obj(known.into_iter().collect()))?));
        let missing = || Error::NoChain("UNRESOLVED");
        let row = env.table.and_then(|t| t.get(chain.row().as_str())).ok_or_else(missing)?;
        let wrong = |e| Error::Chain(CommandError::Spec(e));
        let gs = s.gdt.specs.require_governing_spec(holder, q.id.as_str(), &s.gdt.dprof).map_err(wrong)?;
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
            .interpretation(&[row], Some(profile.doc()), env.register)
            .sampled_only();
        let record = match left_out {
            Some(l) => record.points_left_out(l),
            None => record,
        };
        item.trial = Some(record.clone().journal_entry(Digest::TOMBSTONE).finish()?);
        item.record = Some(record);
        items.push(item);
    }
    let exclusion_reason = a.string("exclusion_reason").ok().map(str::to_owned);
    let not_used = if a.has("actual") { s.project.badly_joined(a.id("actual")?) } else { 0 };
    Ok(Evaluated { run, inputs, traces, items, exclusion_reason, not_used })
}
