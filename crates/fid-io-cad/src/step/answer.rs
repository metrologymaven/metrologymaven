//! The answer of `import.cad_step@1`: the report of the import skeleton with what a person wants
//! to know beside it (REQ-IO.CAD.STEP.CMD-005, -007 to -009).
//!
//! Every length is in metres and says so in the result schema and in its name, so each surface
//! shows it in the unit of the user. Text of the file (names) is untrusted and marked so.

use std::collections::BTreeMap;

use fid_canon::CValue::{self, Arr, Bool, Null, Num, Obj, Str};
use fid_geo_cad::{Defect, DefectKind, TopologyId};
use fid_io_reg::UntrustedText;
use fid_io_step::brep::{AdjustmentCode, BodyKind, StepBody};
use fid_io_step::geom::ApproxStatus;
use fid_io_step::{BrepBuild, P21File, Products, StepHeaderInfo, StepText};
use fid_types::Digest;
use fid_uuid::Uuid;

/// Entity numbers listed per group.
const LISTED: usize = 20;
/// Bodies listed.
const MAX_BODIES: usize = 1000;
/// Longest name shown, in characters.
const MAX_NAME: usize = 200;

type Fields = BTreeMap<String, CValue>;

fn text(s: &str) -> CValue {
    Str(s.to_string())
}

fn num(n: u64) -> CValue {
    Num(n as f64)
}

fn obj<const N: usize>(pairs: [(&str, CValue); N]) -> CValue {
    Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// A name for display: cut, and without characters that change how a line reads.
fn shown(s: &StepText) -> Option<String> {
    let raw = s.to_untrusted();
    let name: String = raw
        .as_display()
        .to_string()
        .chars()
        .filter(|&c| !c.is_control() && !fid_types::text::is_forbidden_char(c))
        .take(MAX_NAME)
        .collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

fn product_name(products: &Products, representation: Option<u64>) -> Option<String> {
    let product = products.of_representation.get(&representation?)?;
    shown(products.names.get(product)?)
}

/// The name of the element of a body: its own, else that of its product, else `Body <n>`.
pub(super) fn body_name(products: &Products, b: &StepBody, index: usize, bodies: usize) -> UntrustedText {
    let part = product_name(products, b.representation);
    let name = match (shown(&b.name), part) {
        // Exporters write words like these for every body.
        (Some(own), Some(part)) if !own.eq_ignore_ascii_case(&part) && !common(&own) => own,
        (Some(own), None) if !common(&own) => own,
        (_, Some(part)) if bodies == 1 => part,
        (_, Some(part)) => format!("{part} ({})", index + 1),
        _ => format!("Body {}", index + 1),
    };
    UntrustedText::from_string(name)
}

fn common(name: &str) -> bool {
    ["none", "null", "solid", "brep", "body"].iter().any(|w| name.eq_ignore_ascii_case(w))
}

/// The name of what the file shows: the only product, else the only one that is part of no other.
fn part(products: &Products, built: &BrepBuild) -> Option<String> {
    let mut of_bodies: Vec<u64> =
        built.bodies.iter().filter_map(|b| products.of_representation.get(&b.representation?).copied()).collect();
    of_bodies.sort_unstable();
    of_bodies.dedup();
    let one = match (of_bodies.as_slice(), products.tops.as_slice()) {
        ([one], _) if products.placements == 0 => one,
        (_, [top]) => top,
        _ => return None,
    };
    shown(products.names.get(one)?)
}

/// What the file holds instead of bodies.
pub(super) fn nothing(built: &BrepBuild, products: &Products) -> String {
    let mut words = String::from("The file holds no CAD body that can be taken over.");
    let faces = built.empty.iter().filter(|o| o.detail != "malformed" || o.entity != o.because).count();
    if faces > 0 {
        let first = built.empty.iter().find(|o| o.entity != o.because).or(built.empty.first());
        if let Some(o) = first {
            words += &format!(" {faces} faces or shells were left out, the first (#{}) because of ", o.entity);
            words += &format!("#{} {}: {}.", o.because, o.because_type, sentence(o.cause));
        }
    }
    for (kind, n) in &built.unused {
        words += &format!(" It holds {n} x {kind}.");
    }
    if products.placements > 0 && built.unused.is_empty() && faces == 0 {
        words += " It is an assembly whose parts are in files of their own; import those.";
    }
    words
}

/// A group of like things with their entity numbers.
#[derive(Default)]
struct Group {
    count: u64,
    entities: Vec<u64>,
    largest: Option<f64>,
}

impl Group {
    fn add(&mut self, entity: u64, value: Option<f64>) {
        self.count += 1;
        if self.entities.len() < LISTED {
            self.entities.push(entity);
        }
        if let Some(v) = value.filter(|v| v.is_finite()) {
            self.largest = Some(self.largest.map_or(v, |l: f64| l.max(v)));
        }
    }
}

struct Line {
    code: String,
    what: String,
    says: String,
    group: Group,
    /// The largest value is a length.
    length: bool,
}

impl Line {
    fn value(&self) -> CValue {
        let mut o = Fields::from([
            ("code".to_string(), text(&self.code)),
            ("what".to_string(), text(&self.what)),
            ("says".to_string(), text(&self.says)),
            ("count".to_string(), num(self.group.count)),
            ("entities".to_string(), Arr(self.group.entities.iter().map(|&n| num(n)).collect())),
        ]);
        if let (true, Some(v)) = (self.length, self.group.largest) {
            o.insert("largest_m".into(), Num(v));
        }
        Obj(o)
    }
}

/// Why a face is missing, for people.
fn sentence(cause: &str) -> &'static str {
    match cause {
        "geometry_skipped" => "the reader does not know or cannot use this geometry",
        "edge_range" => "an edge does not lie on its own curve",
        "loop_open" => "the boundary of the face is not closed",
        _ => "the entries of the file do not fit together",
    }
}

fn adjusted(code: AdjustmentCode) -> (&'static str, bool) {
    match code {
        AdjustmentCode::VerticesJoined => ("points that the file has twice are one corner here", true),
        AdjustmentCode::EdgeWithoutLength => ("edges without length were left out", false),
        AdjustmentCode::EdgeSharedByMany => {
            ("an edge with more than two faces has a copy for each pair of them", false)
        }
        AdjustmentCode::EdgeSharedByShells => ("an edge shared by two shells has a copy in each", false),
        AdjustmentCode::ShellNotClosed => {
            ("the file calls the shell closed, but some of its edges have one face only; it is open here", false)
        }
        AdjustmentCode::VertexLoopLeftOut => ("a boundary that is a single point (a pole or a tip) is not kept", false),
        AdjustmentCode::SeveralOuterBounds => ("a face names several outer boundaries, so none is marked", false),
        AdjustmentCode::TrimmedAtTolerance => ("edges lie beside their surface by up to this distance", true),
        AdjustmentCode::EntityUsedTwice => ("a face or boundary used twice has another ID the second time", false),
    }
}

fn defective(kind: DefectKind) -> &'static str {
    match kind {
        DefectKind::OpenLoop => "a boundary has a gap",
        DefectKind::SelfIntersectingLoop => "a boundary crosses itself",
        DefectKind::DanglingEdge => "an edge of a solid has one face only",
        DefectKind::NonManifoldEdge => "an edge has more than two faces",
        DefectKind::InconsistentOrientation => "neighbouring faces disagree about the side of the material",
        DefectKind::EdgeOffSurface => "an edge lies beside its surface",
        DefectKind::PcurveMismatch => "an edge and its curve on the surface differ",
        DefectKind::PcurveFailed => "an edge cannot be placed on its surface",
        DefectKind::SeamWinding => "a boundary goes round a closed surface in a way that cannot be used",
    }
}

fn measured(d: &Defect) -> Option<f64> {
    match d {
        Defect::OpenLoop { gap_m, .. } => Some(*gap_m),
        Defect::EdgeOffSurface { deviation_m, .. } | Defect::PcurveMismatch { deviation_m, .. } => Some(*deviation_m),
        Defect::PcurveFailed { best_deviation_m, .. } => Some(*best_deviation_m),
        _ => None,
    }
}

/// The entity number in an imported ID; 0 for a derived one.
fn entity(id: &TopologyId) -> u64 {
    match id {
        TopologyId::Imported(l) => l.as_str().strip_prefix('#').and_then(|n| n.parse().ok()).unwrap_or(0),
        TopologyId::Derived(_) => 0,
    }
}

struct BodyFacts {
    name: Option<String>,
    kind: BodyKind,
    entity: u64,
    faces: u64,
    missing: u64,
    extent: Option<([f64; 3], [f64; 3])>,
    digest: String,
}

/// Everything the answer says, gathered on the thread of the reader.
pub(super) struct Facts {
    part: Option<String>,
    schema: &'static str,
    system: Option<String>,
    unit: Option<&'static str>,
    source: String,
    bodies: Vec<BodyFacts>,
    left_out: Vec<Line>,
    changed: Vec<Line>,
    defects: Vec<Line>,
    not_checked: Vec<Line>,
    approximated: Group,
    beyond_tolerance: u64,
    tolerance: f64,
    placements: u64,
    entities: u64,
}

fn lines<K: Ord>(groups: BTreeMap<K, Group>, line: impl Fn(&K) -> (String, String, String, bool)) -> Vec<Line> {
    groups
        .into_iter()
        .map(|(k, group)| {
            let (code, what, says, length) = line(&k);
            Line { code, what, says, group, length }
        })
        .collect()
}

impl Facts {
    pub(super) fn new(
        file: &P21File,
        header: &StepHeaderInfo,
        products: &Products,
        built: &BrepBuild,
        source: &Digest,
    ) -> Facts {
        let mut omitted: BTreeMap<(&'static str, &'static str, String), Group> = BTreeMap::new();
        let all = built.empty.iter().chain(built.bodies.iter().flat_map(|b| b.omitted.iter()));
        for o in all {
            omitted.entry((o.cause, o.detail, o.because_type.clone())).or_default().add(o.entity, None);
        }
        let mut left_out = lines(omitted, |(cause, detail, kind)| {
            let code = if detail.is_empty() { (*cause).to_string() } else { format!("{cause}.{detail}") };
            (code, "face".into(), format!("{} ({kind})", sentence(cause)), false)
        });
        for (kind, n) in &built.unused {
            let group = Group { count: *n, ..Group::default() };
            let says = "it belongs to no body, and only bodies are imported".to_string();
            left_out.push(Line { code: "no_body".into(), what: kind.clone(), says, group, length: false });
        }
        let placements = products.placements.max(products.mapped);
        if placements > 0 {
            let says = "every part stands where its own coordinates put it, not where the assembly does".to_string();
            let group = Group { count: placements, ..Group::default() };
            let code = "placement_not_applied".to_string();
            left_out.push(Line { code, what: "placement of a part".into(), says, group, length: false });
        }
        let mut changed: BTreeMap<AdjustmentCode, Group> = BTreeMap::new();
        let mut defects: BTreeMap<DefectKind, Group> = BTreeMap::new();
        let mut unchecked: BTreeMap<(DefectKind, &'static str), Group> = BTreeMap::new();
        let mut approximated = Group::default();
        let mut beyond_tolerance = 0;
        let mut tolerance = 0.0f64;
        for b in &built.bodies {
            tolerance = tolerance.max(b.tolerance_m);
            for a in &b.adjustments {
                changed.entry(a.code).or_default().add(a.entity, a.value);
            }
            for (&n, a) in &b.approximations {
                approximated.add(n, Some(a.max_dev_m));
                beyond_tolerance += u64::from(a.status == ApproxStatus::OutOfTolerance);
            }
            match &b.validation {
                Ok(v) => {
                    for d in &v.defects {
                        if d.kind() == DefectKind::SelfIntersectingLoop {
                            // GEO.CAD.TOPO.VALID reports this on sound faces too (IO.CAD.STEP.BREP,
                            // Open questions), so it is no statement about the part.
                            unchecked.entry((d.kind(), "not_reliable")).or_default().add(entity(d.entity()), None);
                        } else {
                            defects.entry(d.kind()).or_default().add(entity(d.entity()), measured(d));
                        }
                    }
                    for u in &v.unchecked {
                        unchecked.entry((u.check, u.reason)).or_default().add(entity(&u.entity), None);
                    }
                }
                Err(code) => unchecked.entry((DefectKind::OpenLoop, code)).or_default().add(b.entity, None),
            }
        }
        Facts {
            part: part(products, built),
            schema: header.schema.as_str(),
            system: shown(&header.originating_system),
            unit: header.primary_context().map(|c| c.length_unit.symbol()),
            source: source.as_str().to_string(),
            bodies: built
                .bodies
                .iter()
                .enumerate()
                .map(|(i, b)| BodyFacts {
                    name: Some(body_name(products, b, i, built.bodies.len()).as_display().to_string()),
                    kind: b.kind,
                    entity: b.entity,
                    faces: b.body.faces().len() as u64,
                    missing: b.omitted.len() as u64,
                    extent: b.extent_m,
                    digest: fid_geo_cad::body_digest(&b.body).as_str().to_string(),
                })
                .collect(),
            left_out,
            changed: lines(changed, |c| {
                let (says, length) = adjusted(*c);
                (c.as_str().into(), "body".into(), says.into(), length)
            }),
            defects: lines(defects, |k| (k.code().into(), "body".into(), defective(*k).into(), true)),
            not_checked: lines(unchecked, |(k, reason)| {
                let says = format!("whether {}, could not be decided ({reason})", defective(*k));
                (k.code().into(), "body".into(), says, false)
            }),
            approximated,
            beyond_tolerance,
            tolerance,
            placements,
            entities: file.data.len() as u64,
        }
    }

    /// Sentences for a person, the most important first.
    fn notes(&self) -> Vec<String> {
        let mut out = Vec::new();
        let missing: u64 = self.bodies.iter().map(|b| b.missing).sum();
        if missing > 0 {
            out.push(format!("{missing} faces are missing, so the CAD part is not complete. See left_out."));
        }
        if self.placements > 0 {
            out.push(format!(
                "The file is an assembly. Its {} placements were not applied, so its parts do not stand together yet.",
                self.placements
            ));
        }
        if self.beyond_tolerance > 0 {
            out.push(format!(
                "{} faces are approximated by more than the tolerance. See approximated.",
                self.beyond_tolerance
            ));
        }
        if !self.defects.is_empty() {
            out.push("The file has faults that were kept as they are. See defects.".into());
        }
        if self.left_out.iter().any(|l| l.code == "no_body") {
            out.push("The file also holds things that are not bodies. They were left out. See left_out.".into());
        }
        out
    }

    /// The report of the skeleton with the members of [`extend_schema`]. `ids` are the elements in
    /// the order of the bodies.
    pub(super) fn answer(&self, report: CValue, ids: &[Uuid]) -> CValue {
        let Obj(mut o) = report else { return report };
        let mut put = |k: &str, v: CValue| {
            o.insert(k.to_string(), v);
        };
        let opt = |s: &Option<String>| s.as_deref().map_or(Null, text);
        let point = |p: [f64; 3]| Arr(p.iter().map(|x| Num(x + 0.0)).collect());
        let extent = |e: Option<([f64; 3], [f64; 3])>| match e {
            Some((lo, hi)) => {
                let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
                obj([("size_m", point(size)), ("min_m", point(lo)), ("max_m", point(hi))])
            }
            None => Null,
        };
        let whole = self.bodies.iter().filter_map(|b| b.extent).reduce(|(a, b), (c, d)| {
            let pick = |x: [f64; 3], y: [f64; 3], low: bool| {
                std::array::from_fn(|k| if (x[k] < y[k]) == low { x[k] } else { y[k] })
            };
            (pick(a, c, true), pick(b, d, false))
        });
        put("part", opt(&self.part));
        put("bodies", num(self.bodies.len() as u64));
        put("faces", num(self.bodies.iter().map(|b| b.faces).sum()));
        put("extent", extent(whole));
        put("unit_of_file", self.unit.map_or(Null, text));
        put("schema", text(&self.schema.to_uppercase()));
        put("written_by", opt(&self.system));
        put("source_sha256", text(&self.source));
        put("entities_in_file", num(self.entities));
        put("complete", Bool(self.left_out.is_empty()));
        put("left_out_count", num(self.left_out.iter().map(|l| l.group.count).sum()));
        for (key, list) in [
            ("left_out", &self.left_out),
            ("changed", &self.changed),
            ("defects", &self.defects),
            ("not_checked", &self.not_checked),
        ] {
            put(key, Arr(list.iter().map(Line::value).collect()));
        }
        put(
            "approximated",
            obj([
                ("faces", num(self.approximated.count)),
                ("largest_m", self.approximated.largest.map_or(Null, Num)),
                ("beyond_tolerance", num(self.beyond_tolerance)),
            ]),
        );
        put("tolerance_m", Num(self.tolerance));
        put("isolation", text("in_process"));
        let elements = self.bodies.iter().zip(ids).take(MAX_BODIES).map(|(b, id)| {
            obj([
                ("id", text(&id.to_string())),
                ("name", opt(&b.name)),
                ("role", text("nominal")),
                ("kind", text(b.kind.as_str())),
                ("entity", num(b.entity)),
                ("faces", num(b.faces)),
                ("faces_missing", num(b.missing)),
                ("extent", extent(b.extent)),
                ("body_digest", text(&b.digest)),
            ])
        });
        put("elements", Arr(elements.collect()));
        put("notes", Arr(self.notes().iter().map(|n| text(n)).collect()));
        Obj(o)
    }
}

/// Adds the members of [`Facts::answer`] to the result schema of the import skeleton.
pub(super) fn extend_schema(schema: &mut Fields) {
    let kind = |t: &str| obj([("type", text(t))]);
    let or_null = |t: &str| ("type", Arr(vec![text(t), text("null")]));
    let said = |d: &str| obj([("type", text("integer")), ("minimum", Num(0.0)), ("description", text(d))]);
    let name = |d: &str| obj([or_null("string"), ("x-untrusted", Bool(true)), ("description", text(d))]);
    let length = |t: (&str, CValue), d: &str| {
        obj([t, ("x-quantity", text("length")), ("x-unit", text("m")), ("description", text(d))])
    };
    let number = || ("type", text("number"));
    let list = |items: CValue, d: &str| obj([("type", text("array")), ("items", items), ("description", text(d))]);
    let closed = |props: Vec<(&str, CValue)>, required: &[&str], nullable: bool, d: &str| {
        let props: Fields = props.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        obj([
            if nullable { or_null("object") } else { ("type", text("object")) },
            ("additionalProperties", Bool(false)),
            ("required", Arr(required.iter().map(|r| text(r)).collect())),
            ("properties", Obj(props)),
            ("description", text(d)),
        ])
    };
    let point = |d: &str| {
        obj([
            ("type", text("array")),
            ("items", length(number(), "One coordinate.")),
            ("minItems", Num(3.0)),
            ("maxItems", Num(3.0)),
            ("description", text(d)),
        ])
    };
    let extent = |d: &str| {
        let props = vec![
            ("size_m", point("Length along x, y and z.")),
            ("min_m", point("Smallest coordinates.")),
            ("max_m", point("Largest coordinates.")),
        ];
        closed(props, &["max_m", "min_m", "size_m"], true, d)
    };
    let line = || {
        let props = vec![
            ("code", kind("string")),
            ("what", obj([("type", text("string")), ("x-untrusted", Bool(true))])),
            ("says", obj([("type", text("string")), ("x-untrusted", Bool(true))])),
            ("count", said("How many.")),
            ("entities", list(said("An entity number of the file."), "The first 20 entity numbers of the file.")),
            ("largest_m", length(number(), "The largest distance among them.")),
        ];
        closed(props, &["code", "count", "entities", "says", "what"], false, "One group of like things.")
    };
    let element = closed(
        vec![
            ("id", obj([("type", text("string")), ("description", text("The element in the project."))])),
            ("name", name("Name from the file.")),
            ("role", kind("string")),
            ("kind", kind("string")),
            ("entity", said("Entity number in the file.")),
            ("faces", said("Faces.")),
            ("faces_missing", said("Faces of the file that are missing.")),
            ("extent", extent("Extent of this body.")),
            ("body_digest", kind("string")),
        ],
        &["body_digest", "entity", "extent", "faces", "faces_missing", "id", "kind", "name", "role"],
        false,
        "One body.",
    );
    let approximated = closed(
        vec![
            ("faces", said("Faces with an approximated surface.")),
            ("largest_m", length(or_null("number"), "Largest measured distance to the exact surface.")),
            ("beyond_tolerance", said("Those beyond the tolerance.")),
        ],
        &["beyond_tolerance", "faces", "largest_m"],
        false,
        "Surfaces that this program has no exact form for.",
    );
    let props: Vec<(&str, CValue)> = vec![
        ("part", name("Name of the part from the file.")),
        ("bodies", said("CAD bodies.")),
        ("faces", said("Faces of all bodies.")),
        ("extent", extent("Extent of all bodies together.")),
        ("unit_of_file", obj([or_null("string"), ("description", text("Length unit of the file."))])),
        ("schema", kind("string")),
        ("written_by", name("The program that wrote the file, as it says.")),
        ("source_sha256", obj([("type", text("string")), ("description", text("Digest of the file."))])),
        ("entities_in_file", said("Entities in the file.")),
        ("complete", obj([("type", text("boolean")), ("description", text("True when nothing was left out."))])),
        ("left_out_count", said("How many things of the file were left out.")),
        ("left_out", list(line(), "What was left out and why.")),
        ("changed", list(line(), "How the bodies differ from what the file says.")),
        ("defects", list(line(), "Faults of the file that were kept.")),
        ("not_checked", list(line(), "Checks of the bodies that could not be made.")),
        ("approximated", approximated),
        ("tolerance_m", length(number(), "The tolerance the bodies were checked with.")),
        ("isolation", kind("string")),
        ("elements", list(element, "The bodies; the first 1000.")),
        ("notes", list(obj([("type", text("string"))]), "What a person should know, in sentences.")),
    ];
    if let Some(Arr(required)) = schema.get_mut("required") {
        required.extend(props.iter().map(|(k, _)| text(k)));
        required.sort_by_key(|v| if let Str(s) = v { s.clone() } else { String::new() });
    }
    if let Some(Obj(all)) = schema.get_mut("properties") {
        all.extend(props.into_iter().map(|(k, v)| (k.to_string(), v)));
    }
}
