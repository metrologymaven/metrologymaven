//! `import.cad_step@1` (`IO.CAD.STEP.CMD`): the exact bodies of a STEP file as elements, one for each
//! place a body has in the assembly.
//!
//! The file is stored as it is before it is read. Each body is stored once, in metres and in the
//! coordinates of its part; an element names the body, the file and the place of the part
//! ([`crate::doc`]). The IDs inside a body come from the digest of the file and its entity numbers,
//! so the same file gives the same bodies in every project.
//!
//! What is not a perfect reading is in the report, each with its entity number: skipped geometry,
//! omitted faces, defects of the topology, approximated surfaces.
//!
//! The reader runs inside the program ([D-121](../../../decisions/D-121-step-reader-inside-the-program-first.md)):
//! the isolated worker of `IO.CAD.WORKER` is not built, and the report and the provenance say
//! `isolation: in_process` and `sandbox: none`. What works on the bytes of the file has a thread of its own with a stack of
//! [`STACK_BYTES`]. It looks between entities and faces whether the import was cancelled, and a
//! panic in it ends the import with `reader_crashed` and not the program.

use crate::doc::{self, BlobRef, CadDoc, ELEMENT_TYPE};
use fid_canon::CValue;
use fid_geo_cad::{Defect, DefectKind, TopologyId};
use fid_geo_frame::Rigid;
use fid_io_reg::detect::{Matcher, Origin, Phase, Signature, VersionRange};
use fid_io_reg::env::import::{unit_differs, Counted, ElementSize, ImportCommand, ImportError, Reader, StageSink};
use fid_io_reg::prov::{ReaderId, ReaderInfo, UnitSource, VersionToken};
use fid_io_reg::report::{Code, FormatId, ReportBuilder, ReportPos, TypeName};
use fid_io_reg::{
    Budget, DetectError, Direction, FormatDescriptor, IoError, LimitKind, LimitRequest, Position, Principal, Registry,
    UntrustedText, MAX_DETAIL_CHARS,
};
use fid_io_step::brep::{extent, AdjustmentCode, BrepBuild, BrepError, BrepOptions, Omitted, StepBody};
use fid_io_step::{
    build_bodies, parse_with, read_products, resolve_header, AsmError, HeaderError, HeaderOptions, P21File,
    ParseOptions, ProductTree, StepError, StepHeaderInfo,
};
use fid_uuid::{uuid_v5, Uuid};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

pub const FORMAT: &str = "cad-step";
/// Most elements of one import. The record of an import names every one, and with some 80,000 it is larger than
/// the project can store.
const MAX_ELEMENTS: usize = 20_000;
/// Stack of the thread that reads. The reader has no recursion whose depth the file decides.
pub const STACK_BYTES: usize = 16 << 20;
/// Namespace of the IDs of bodies.
pub const BODY_NAMESPACE: Uuid =
    Uuid::from_bytes([0x6d, 0x0b, 0x2f, 0x0e, 0x5a, 0x53, 0x5c, 0x1f, 0x9c, 0x0e, 0x37, 0x51, 0x8e, 0x5d, 0x21, 0xb4]);

/// The ID of the body of entity `n`: the UUIDv5 of the digest of the file and the number
/// (big-endian), so the same bytes always give the same bodies.
pub fn body_id(source: &[u8; 32], n: u64) -> [u8; 16] {
    let mut name = source.to_vec();
    name.extend_from_slice(&n.to_be_bytes());
    *uuid_v5(&BODY_NAMESPACE, &name).as_bytes()
}

/// The entity number of an imported ID: 12 of `#12`.
pub fn number(id: &TopologyId) -> Option<u64> {
    match id {
        TopologyId::Imported(l) => l.as_str().strip_prefix('#')?.parse().ok(),
        TopologyId::Derived(_) => None,
    }
}

/// Registers the import format.
pub fn register(reg: &mut Registry) -> Result<(), DetectError> {
    let invalid = |field| move |_| DetectError::Invalid { field, reason: "STEP" };
    let options = [
        ("type", CValue::Str("object".into())),
        ("additionalProperties", CValue::Bool(false)),
        ("properties", CValue::Obj(BTreeMap::new())),
    ];
    reg.register(FormatDescriptor::new(
        FormatId::new(FORMAT).map_err(invalid("format"))?,
        VersionRange::new("1", "*")?,
        vec![Signature::new(0, Matcher::Bytes(b"ISO-10303-21;".to_vec()), 90)?],
        vec!["stp".into(), "step".into(), "p21".into()],
        CValue::Obj(options.into_iter().map(|(k, v)| (k.to_string(), v)).collect()),
        Phase::new(1).ok_or(DetectError::Invalid { field: "phase", reason: "STEP" })?,
        Origin::FirstParty,
        Direction::Import,
    )?)
}

/// `import.cad_step@1`.
pub fn import_command() -> Result<ImportCommand<StepReader>, ImportError> {
    ImportCommand::new(StepReader::new()?, &[])
}

#[derive(Debug, Clone)]
pub struct StepReader {
    format: FormatId,
    info: ReaderInfo,
}
impl StepReader {
    pub fn new() -> Result<StepReader, ImportError> {
        let bad = |_| ImportError::Internal("STEP reader");
        Ok(StepReader {
            format: FormatId::new(FORMAT).map_err(|_| ImportError::Internal("STEP format"))?,
            info: ReaderInfo {
                id: ReaderId::new("fid-io-cad-step").map_err(bad)?,
                version: VersionToken::new("1.1.0").map_err(bad)?,
            },
        })
    }
}

/// A code of a report. The geometry crates name some of theirs like a type: `NoPcurve` is `no_pcurve`.
fn code(s: &str) -> Result<Code, IoError> {
    let mut snake = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        if c.is_ascii_uppercase() && !snake.is_empty() {
            snake.push('_');
        }
        snake.push(c.to_ascii_lowercase());
    }
    Code::new(&snake).map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "report_code" })
}

/// Runs `work` in a thread of its own. A panic in it is [`IoError::ReaderCrashed`].
fn guarded<T: Send>(work: impl FnOnce() -> T + Send) -> Result<T, IoError> {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().name("step-reader".into()).stack_size(STACK_BYTES);
        let thread =
            thread.spawn_scoped(scope, work).map_err(|e| IoError::Io { kind: e.kind(), at: Position::byte(0) })?;
        thread.join().map_err(|_| IoError::ReaderCrashed)
    })
}

/// What the file says, before any of it is an element.
struct Read {
    file: P21File,
    header: StepHeaderInfo,
    build: BrepBuild,
    tree: ProductTree,
}

/// Why there is no [`Read`].
enum Refused {
    /// The caller cancelled.
    Cancelled,
    /// A limit, or a fault of reading.
    Reader(IoError),
    /// The file, with a code and what a person needs to know.
    File(&'static str, Option<Position>, String),
}
impl From<StepError> for Refused {
    fn from(e: StepError) -> Refused {
        match e {
            StepError::Reader(e) => Refused::Reader(e),
            // The place is given beside the text.
            StepError::Malformed { reason, entity, at } => {
                let what = entity.map_or(reason.to_string(), |n| format!("#{n}: {reason}"));
                Refused::File("malformed", Some(at), what)
            }
            e => Refused::File(e.code(), e.position(), e.to_string()),
        }
    }
}
impl From<BrepError> for Refused {
    fn from(e: BrepError) -> Refused {
        match e {
            BrepError::Cancelled => Refused::Cancelled,
            BrepError::Limit(e) => Refused::Reader(e),
            e => Refused::File(e.code(), None, e.to_string()),
        }
    }
}
impl From<AsmError> for Refused {
    fn from(e: AsmError) -> Refused {
        Refused::File(e.code(), None, e.to_string())
    }
}

fn read_file(
    bytes: &[u8],
    source: &[u8; 32],
    options: &HeaderOptions,
    budget: &mut Budget,
    stop: &dyn Fn() -> bool,
) -> Result<Read, Refused> {
    let file = parse_with(bytes, budget, &ParseOptions::default())?;
    let header = resolve_header(&file, options).map_err(|e| {
        let declared = || {
            let header = resolve_header(&file, &HeaderOptions::default()).ok()?;
            Some(header.primary_context()?.length_unit.to_length_unit())
        };
        let about = match (&e, options.unit) {
            (HeaderError::UnitConflict { .. }, Some(given)) => declared().map(|d| unit_differs(d, given)),
            _ => None,
        };
        Refused::File(e.code(), None, about.unwrap_or_else(|| e.to_string()))
    })?;
    let build = build_bodies(&file, &header, &BrepOptions::default(), &|n| body_id(source, n), budget, stop)?;
    let numbers: BTreeSet<u64> = build.bodies.iter().map(|b| b.entity).collect();
    // Without a body there is nothing to place, and the report says what the file has instead.
    let tree =
        if numbers.is_empty() { ProductTree::default() } else { read_products(&file, &header, &numbers, budget)? };
    if stop() {
        return Err(Refused::Cancelled);
    }
    Ok(Read { file, header, build, tree })
}

struct Listed<'a> {
    file: &'a P21File,
    report: &'a mut ReportBuilder,
}
impl Listed<'_> {
    fn at(&self, entity: u64) -> ReportPos {
        ReportPos::byte(self.file.data.get(&entity).map_or(0, |i| i.offset))
    }
    /// Something of the file that the import does not have.
    fn drop(&mut self, kind: &str, entity: u64, why: &str, detail: &str) -> Result<(), IoError> {
        let kind =
            TypeName::new(kind).map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "report_type" })?;
        let detail = if detail.is_empty() { format!("#{entity}") } else { format!("#{entity}: {detail}") };
        self.report.drop_item(&kind, self.at(entity), &code(why)?, &UntrustedText::new(&detail));
        Ok(())
    }
    fn warn(&mut self, what: &str, entity: u64, detail: &str) -> Result<(), IoError> {
        let detail = format!("#{entity}{}{detail}", if detail.is_empty() { "" } else { ": " });
        self.report.warn(&code(what)?, Some(self.at(entity)), &UntrustedText::new(&detail));
        Ok(())
    }

    fn omitted(&mut self, o: &Omitted, body: Option<u64>) -> Result<(), IoError> {
        let kind = if o.type_name.contains("FACE") && !o.type_name.contains("MODEL") { "cad.face" } else { "cad.body" };
        let of = body.map_or(String::new(), |b| format!("of body #{b}, "));
        let why = if o.detail.is_empty() { String::new() } else { format!(" ({})", o.detail) };
        self.drop(kind, o.entity, o.cause, &format!("{of}by #{} {}{why}", o.because, o.because_type))
    }

    /// One sentence for all entities of a body to which the same applies.
    fn group(&mut self, what: &str, body: u64, at: &[u64], text: &str) -> Result<(), IoError> {
        let first = at.first().copied().unwrap_or(body);
        self.report.warn(&code(what)?, Some(self.at(first)), &UntrustedText::new(&sentence(body, text, at)));
        Ok(())
    }

    fn body(&mut self, b: &StepBody) -> Result<(), IoError> {
        for o in &b.omitted {
            self.omitted(o, Some(b.entity))?;
        }
        if b.incomplete() {
            let of: Vec<u64> = b.omitted.iter().map(|o| o.entity).collect();
            let text = format!(
                "{} could not be read. Nothing can be measured against this body: export the part again, or repair \
                 the file",
                many(of.len(), "of its faces")
            );
            self.group("body_incomplete", b.entity, &of, &text)?;
        }
        if !b.turned.is_empty() {
            let faces: Vec<u64> = b.turned.iter().copied().collect();
            self.group("faces_turned", b.entity, &faces, &turned(faces.len()))?;
        }
        if !b.unsure.is_empty() {
            let faces: Vec<u64> = b.unsure.iter().copied().collect();
            self.group("faces_unsure", b.entity, &faces, &unsure(faces.len()))?;
        }
        let mut blind: BTreeMap<&str, Vec<u64>> = BTreeMap::new();
        b.blind.iter().for_each(|(face, why)| blind.entry(why).or_default().push(*face));
        for (why, faces) in blind {
            let (what, text) = not_comparable(why, faces.len());
            self.group(what, b.entity, &faces, &text)?;
        }
        if !b.approximations.is_empty() {
            let faces: Vec<u64> = b.approximations.keys().copied().collect();
            let most = b.approximations.values().fold(0.0, |m: f64, a| m.max(a.max_dev_m));
            let n = many(faces.len(), "of its faces");
            let text =
                format!("{n} are written in a way that was replaced by a close surface, within {}", length(most));
            self.group("surface_approximated", b.entity, &faces, &text)?;
        }

        let mut notes: BTreeMap<AdjustmentCode, (Vec<u64>, f64)> = BTreeMap::new();
        for a in &b.adjustments {
            let (at, most) = notes.entry(a.code).or_default();
            at.push(a.entity);
            *most = most.max(a.value.unwrap_or(0.0));
        }
        for (what, (at, most)) in &notes {
            self.group(what.as_str(), b.entity, at, &adjusted(*what, at.len(), *most))?;
        }

        let checked = match &b.validation {
            Ok(v) => v,
            Err(why) => {
                let text = "the shape could not be checked. A result can be wrong without a warning";
                return self.group(&words(why), b.entity, &[], text);
            }
        };
        let mut found: BTreeMap<&str, (DefectKind, Vec<u64>, f64)> = BTreeMap::new();
        for d in &checked.defects {
            // What the comparison does not need is no defect for it, and what it needs was named above.
            if matches!(d.kind(), DefectKind::PcurveFailed | DefectKind::SeamWinding) {
                continue;
            }
            // The outlines are not those of the file: they were made for this import, and how far they are from
            // their edges is what `trimmed_at_tolerance` says.
            if d.kind() == DefectKind::PcurveMismatch && distance(d).is_some() {
                continue;
            }
            let (_, at, most) = found.entry(d.kind().code()).or_insert((d.kind(), Vec::new(), 0.0));
            at.push(number(d.entity()).unwrap_or(b.entity));
            *most = most.max(distance(d).unwrap_or(0.0));
        }
        for (name, (kind, at, most)) in &found {
            let text = defect(*kind, at.len(), *most, !(b.turned.is_empty() && b.unsure.is_empty()));
            self.group(&words(name), b.entity, at, &text)?;
        }
        if checked.truncated > 0 {
            let text = format!("{} more defects of the file are not listed", checked.truncated);
            self.group("more_defects", b.entity, &[], &text)?;
        }
        Ok(())
    }

    fn build(&mut self, b: &BrepBuild) -> Result<(), IoError> {
        for o in &b.empty {
            self.omitted(o, None)?;
        }
        for body in &b.bodies {
            self.body(body)?;
        }
        for (kind, n) in &b.unused {
            self.report.warn(&code("not_a_body")?, None, &UntrustedText::new(&format!("{n} {kind}")));
        }
        if let Some(w) = b.warnings.first() {
            let most = b.warnings.iter().fold(0.0, |m: f64, w| m.max(w.value));
            let at: Vec<u64> = b.warnings.iter().map(|w| w.entity).collect();
            let what = format!(
                "{} not exactly square and were made square, by at most {most:.1e} of a radian ({})",
                if at.len() == 1 { "1 axis system is" } else { "axis systems are" },
                named(&at)
            );
            self.warn(w.code, w.entity, &what)?;
        }
        Ok(())
    }
}

/// `OpenLoop` as `open_loop`: the codes of the report are written in one way.
fn words(code: &str) -> String {
    let mut out = String::new();
    for c in code.chars() {
        if c.is_ascii_uppercase() && !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// `1 of its faces`, `12 of its faces`.
fn many(n: usize, what: &str) -> String {
    format!("{n} {what}")
}

/// What a warning says of a body and its entities, with as many of their numbers as the report has room for: it
/// cuts a longer text, and with the end go the numbers, by which a person finds the face in their CAD program.
fn sentence(body: u64, text: &str, at: &[u64]) -> String {
    let with = |shown| format!("body #{body}: {text} ({})", first_of(at, shown));
    let fits = |s: &String| s.chars().count() <= MAX_DETAIL_CHARS;
    (2..=SHOWN).rev().map(with).find(fits).unwrap_or_else(|| with(1))
}

/// Why nothing is measured against a body with faces that the file turns against those beside them.
fn turned(n: usize) -> String {
    format!(
        "the file turns {} against the faces beside, so a deviation could have the wrong sign. No comparison with \
         this body is possible. Take a STEP file of another program, or a mesh (STL, 3MF)",
        many(n, "of its faces")
    )
}

/// The same for faces on a ball or a ring of which the file may mean the other part.
fn unsure(n: usize) -> String {
    format!(
        "for {} on a ball or a ring it is not certain which part is meant, so a deviation could have the wrong \
         sign. No comparison with this body is possible. Export it again, or as a mesh (STL, 3MF)",
        many(n, "of its faces")
    )
}

/// The code and the text for faces on which no closest point can be found.
fn not_comparable(why: &str, n: usize) -> (&'static str, String) {
    let (what, reason) = match why {
        "boundary_undecided" => ("face_inside_undecided", "it is not known where on its surface the face ends"),
        "surface_unsupported" => ("face_not_comparable", "the surface has a crease inside"),
        _ => ("face_not_comparable", "no closest point could be found on the surface"),
    };
    let text = format!(
        "no comparison with this body is possible, because of {}: {reason}. Export the part as a mesh (STL, OBJ or \
         3MF, finely) and import that as the nominal",
        many(n, "of its faces")
    );
    (what, text)
}

const SHOWN: usize = 8;

/// The first entities of a list: `#4, #7 and 12 more`.
fn named(at: &[u64]) -> String {
    first_of(at, SHOWN)
}

fn first_of(at: &[u64], shown: usize) -> String {
    let mut first: Vec<u64> = at.to_vec();
    first.dedup();
    let more = first.len().saturating_sub(shown);
    first.truncate(shown);
    let list = first.iter().map(|n| format!("#{n}")).collect::<Vec<_>>().join(", ");
    match (list.is_empty(), more) {
        (true, _) => "the whole body".into(),
        (_, 0) => list,
        _ => format!("{list} and {more} more"),
    }
}

/// A small length for a person.
fn length(m: f64) -> String {
    match m {
        m if m >= 1e-3 => format!("{:.3} mm", m * 1e3),
        m if m >= 1e-6 => format!("{:.2} um", m * 1e6),
        _ => format!("{:.2} nm", m * 1e9),
    }
}

/// What was changed to make a body of the file, and what that means for a result.
fn adjusted(what: AdjustmentCode, n: usize, most: f64) -> String {
    let same = "The shape is the same";
    match what {
        AdjustmentCode::VerticesJoined => {
            format!("{n} corners were joined with a corner at most {} away. {same}", length(most))
        }
        AdjustmentCode::EdgeWithoutLength => format!("{n} edges have no length and were left out. {same}"),
        AdjustmentCode::EdgeSharedByMany => format!(
            "{n} edges have more than two faces, or two that run along them the same way. Beside them the side of \
             the material can be unknown, and a point there gets no sign"
        ),
        AdjustmentCode::EdgeSharedByShells => format!("{n} edges are shared by several shells. {same}"),
        AdjustmentCode::ShellNotClosed => format!(
            "the shell is said to be closed and is open at {most} edges. Near them a deviation can go to the edge \
             and not to a face"
        ),
        AdjustmentCode::VertexLoopLeftOut => format!("{n} outlines are one point and were left out. {same}"),
        AdjustmentCode::SeveralOuterBounds => format!("{n} faces name more than one outer outline. {same}"),
        AdjustmentCode::TrimmedAtTolerance => format!(
            "{n} edges lie at most {} off their faces. Beside them a deviation can be off by that much",
            length(most)
        ),
        AdjustmentCode::EntityUsedTwice => format!("{n} faces or outlines are used twice. {same}"),
        AdjustmentCode::ShellTurned => format!(
            "CHECK THE SIGN: the file has the body inside out, with the material on the outside, and it was turned \
             round. Its {most} faces are the same"
        ),
        AdjustmentCode::BoundsTurned => format!(
            "the outlines of {n} faces on a ball or a ring run the wrong way round in the file, against all the faces \
             beside them. They were turned round. Compare the shape with the drawing"
        ),
        AdjustmentCode::SideUnknown => {
            "it could not be checked on which side of the surface the material is. Check the sign of a deviation".into()
        }
    }
}

/// What a defect of the file means for a result.
fn defect(what: DefectKind, n: usize, most: f64, turned: bool) -> String {
    match what {
        DefectKind::OpenLoop => format!(
            "{n} outlines of faces have a gap of at most {}. Beside it a deviation can be off by that much",
            length(most)
        ),
        DefectKind::SelfIntersectingLoop => format!(
            "{n} outlines of faces touch or cross themselves. If one crosses itself, a point there can be compared \
             with a part of the surface that is not on the body"
        ),
        DefectKind::EdgeOffSurface => format!(
            "{n} edges lie at most {} off their faces. Beside them a deviation can be off by that much",
            length(most)
        ),
        DefectKind::PcurveMismatch => format!(
            "how far {n} edges are from the outlines of their faces could not be measured. Beside them a deviation \
             can be wrong"
        ),
        DefectKind::InconsistentOrientation if !turned => format!(
            "{n} edges have faces whose outlines do not run as on a flat face. That is usual where a face goes round \
             a ball or a ring, and no face was found to be turned"
        ),
        DefectKind::InconsistentOrientation => {
            format!("{n} edges have two faces that do not agree about the side the material is on")
        }
        DefectKind::DanglingEdge => {
            format!("{n} edges have a face on one side only. Near them a deviation can go to the edge")
        }
        _ => format!("{n} edges have more than two faces. Beside them a point can get no sign"),
    }
}

/// How far a defect is off, if it has a distance that could be measured.
fn distance(d: &Defect) -> Option<f64> {
    match d {
        Defect::OpenLoop { gap_m: v, .. }
        | Defect::EdgeOffSurface { deviation_m: v, .. }
        | Defect::PcurveMismatch { deviation_m: v, .. }
        | Defect::PcurveFailed { best_deviation_m: v, .. } => Some(*v).filter(|v| v.is_finite()),
        _ => None,
    }
}

/// The IDs of what was made, by the entity number in the file: the bodies, and in each its shells,
/// faces, loops and edges that keep their number.
fn entity_map(build: &BrepBuild, source: &BlobRef) -> Result<Vec<u8>, IoError> {
    let text = |s: &str| CValue::Str(s.to_string());
    let bodies = build.bodies.iter().map(|b| {
        let (mut faces, mut loops, mut edges, mut vertices) =
            (BTreeMap::new(), BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        let add = |map: &mut BTreeMap<String, CValue>, id: &TopologyId| {
            if let (Some(n), TopologyId::Imported(label)) = (number(id), id) {
                map.insert(n.to_string(), text(label.as_str()));
            }
        };
        b.body.faces().iter().for_each(|f| add(&mut faces, f.id()));
        b.body.loops().iter().for_each(|l| add(&mut loops, l.id()));
        b.body.edges().iter().for_each(|e| add(&mut edges, e.id()));
        b.body.vertices().iter().for_each(|v| add(&mut vertices, v.id()));
        let kinds = [("faces", faces), ("loops", loops), ("edges", edges), ("vertices", vertices)];
        let mut o: BTreeMap<String, CValue> = kinds.into_iter().map(|(k, m)| (k.to_string(), CValue::Obj(m))).collect();
        o.insert("id".into(), text(&fid_uuid::Uuid::from_bytes(*b.body.id()).to_string()));
        (b.entity.to_string(), CValue::Obj(o))
    });
    let map = [
        ("blob", text(source.address.as_str())),
        ("format", text("fid-step-entities@1")),
        ("bodies", CValue::Obj(bodies.collect())),
    ];
    fid_canon::to_canonical_bytes(&CValue::Obj(map.into_iter().map(|(k, v)| (k.to_string(), v)).collect()))
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: "entity_map" })
}

/// The boxes around bodies at their places. Turned bodies are measured once for each turn.
#[derive(Default)]
struct Sizes(BTreeMap<(u64, [[u64; 3]; 3]), Corners>);
/// The lowest and the highest corner of a box, in metres.
type Corners = Option<[[f64; 3]; 2]>;

impl Sizes {
    /// The size of `b` at `place`, without a box when none can be told.
    fn of(&mut self, b: &StepBody, place: &Rigid) -> ElementSize {
        let turn = place.r();
        let own = b.extent_m.map(|(lo, hi)| [lo, hi]);
        let corners = if own.is_none() || turn == Rigid::IDENTITY.r() {
            own
        } else {
            let measured = || {
                let turned = Rigid::new(turn, [0.0; 3]).ok().and_then(|r| doc::placed(&b.body, &r).ok());
                turned
                    .and_then(|t| extent(&t, &fid_geo_cad::derive_pcurves(&t, fid_geo_cad::DEFAULT_TOL_M).ok()?))
                    .map(|(lo, hi)| [lo, hi])
            };
            *self.0.entry((b.entity, turn.map(|row| row.map(f64::to_bits)))).or_insert_with(measured)
        };
        ElementSize::around(Counted::Faces, b.body.faces().len() as u64, corners.into_iter().flatten())
    }
}

impl Reader for StepReader {
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn info(&self) -> &ReaderInfo {
        &self.info
    }
    fn stores_file(&self) -> bool {
        true
    }
    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        match given {
            CValue::Obj(o) if o.is_empty() => Ok(given.clone()),
            _ => Err("a STEP import has no options"),
        }
    }

    fn read(&self, _: &CValue, sink: &mut StageSink<'_, '_>, report: &mut ReportBuilder) -> Result<(), IoError> {
        let mut bytes = Vec::new();
        let mut chunk = vec![0u8; 256 << 10];
        loop {
            let n = sink.source().read_bounded(&mut chunk)?;
            if n == 0 {
                break;
            }
            let at = Position::byte(sink.source().bytes_hashed());
            sink.source().budget_mut().charge_alloc(n as u64, at)?;
            bytes.extend_from_slice(chunk.get(..n).unwrap_or_default());
        }
        let end = Position::byte(sink.source().bytes_hashed());
        let source = BlobRef { address: sink.add_part(&bytes)?, bytes: bytes.len() as u64 };
        // The source counted these bytes against the import, so the reader gets a budget of the same
        // size of its own, and what it held is counted afterwards.
        let limits = *sink.source().budget_mut().limits();
        let request = LimitRequest::default()
            .bytes(limits.bytes())
            .elements(limits.elements())
            .depth(limits.depth())
            .alloc(limits.alloc())
            .wall_ms(limits.value(LimitKind::Wall));
        let mut budget = Budget::new(Principal::Human, &request)?;
        let options = HeaderOptions { unit: sink.caller_unit(), ..HeaderOptions::default() };
        let flag = sink.cancel_flag();
        let stop = || flag.is_some_and(|f: &AtomicBool| f.load(Ordering::Acquire));
        let digest = source.address.to_bytes();
        let read = guarded(|| read_file(&bytes, &digest, &options, &mut budget, &stop))?;
        drop(bytes);
        sink.source().budget_mut().check_wall(end)?;
        let Read { file, header, build, tree } = match read {
            Ok(r) => r,
            Err(Refused::Cancelled) => return Err(IoError::Io { kind: std::io::ErrorKind::Interrupted, at: end }),
            Err(Refused::Reader(e)) => return Err(e),
            Err(Refused::File("unit_required", ..)) => return Err(IoError::UnitRequired),
            Err(Refused::File(code, at, about)) => {
                let about = about.strip_prefix(code).and_then(|a| a.strip_prefix(": ")).unwrap_or(&about).to_string();
                return Err(sink.reject(code, at, [about]));
            }
        };
        sink.source().budget_mut().charge_alloc(budget.alloc_used(), end)?;
        let unit = header.provenance_unit(&options).map_err(|e| match e.code() {
            "unit_required" => IoError::UnitRequired,
            "unit_conflict" => IoError::UnitConflict,
            other => sink.reject(other, None, [e.to_string()]),
        })?;
        if unit.source() != UnitSource::Caller {
            sink.declare_unit(unit.unit());
        }
        for (key, value) in [
            ("schema", header.schema.as_str()),
            ("unit", unit.unit().symbol()),
            // REQ-IO.CAD-010 asks for a separate process, which is not built.
            ("isolation", "in_process"),
            ("sandbox", "none"),
        ] {
            report.metadata(code(key)?, &UntrustedText::new(value));
            if key != "unit" {
                sink.declare(&format!("step_{key}"), UntrustedText::new(value));
            }
        }

        let bad = |_| IoError::Malformed { at: end, reason: "header_warning" };
        header.record_warnings(report).map_err(bad)?;
        let mut listed = Listed { file: &file, report };
        for n in &file.report.bare_lists {
            let what =
                "a common datum without the brackets of its list, as some programs write it; it was read as the list";
            listed.warn("common_datum_without_brackets", *n, what)?;
        }
        listed.build(&build)?;
        if build.bodies.is_empty() {
            let empty = build.empty.iter().map(|o| format!("{} #{}: {}", o.type_name, o.entity, o.cause));
            let facets: Vec<String> = build
                .unused
                .iter()
                .filter(|(kind, _)| kind.starts_with("TESSELLATED_"))
                .map(|(kind, n)| format!("{n} {kind}"))
                .collect();
            if build.empty.is_empty() && !facets.is_empty() {
                let why = format!(
                    "the file holds the part only as facets ({}), not with its exact surfaces. Export it again with \
                     exact geometry (a B-rep). Or export the facets as STL, OBJ or 3MF and import that as the nominal",
                    facets.join(", ")
                );
                return Err(sink.reject("step_no_body", None, [why]));
            }
            let types: Vec<String> =
                empty.chain(build.unused.iter().map(|(kind, n)| format!("no body: {n} {kind}"))).collect();
            return Err(sink.reject("step_no_body", None, types));
        }

        let numbers: BTreeSet<u64> = build.bodies.iter().map(|b| b.entity).collect();
        for s in &tree.skipped {
            let why = if s.cause == fid_io_step::asm::PLACEMENT_MISSING {
                "the file does not say where the part is"
            } else {
                "the part is mirrored or scaled, which is not supported"
            };
            let bodies = if s.bodies == 1 { "1 body is".into() } else { format!("{} bodies are", s.bodies) };
            listed.drop("cad.instance", s.occurrence, s.cause, &format!("{why}, so {bodies} missing here"))?;
        }

        let elements: usize =
            tree.instances.iter().filter_map(|i| tree.parts.get(&i.part)).map(|p| p.bodies.len()).sum();
        if elements > MAX_ELEMENTS {
            let why = format!(
                "the assembly has {elements} bodies, and one import can take {MAX_ELEMENTS}. Export only the parts \
                 that were measured, or a smaller assembly, and import that"
            );
            return Err(sink.reject("too_many_bodies", None, [why]));
        }

        let mut stored: BTreeMap<u64, BlobRef> = BTreeMap::new();
        let mut counts = [0u64; 3];
        for b in &build.bodies {
            let encoded = fid_geo_cad::encode(&b.body);
            sink.source().budget_mut().charge_alloc(encoded.len() as u64, end)?;
            let entities = b.body.entity_count() as u64;
            sink.source().budget_mut().charge_elements(entities, end)?;
            stored.insert(b.entity, BlobRef { address: sink.add_part(&encoded)?, bytes: encoded.len() as u64 });
            for (total, n) in counts.iter_mut().zip([1, b.body.faces().len(), b.body.edges().len()]) {
                *total += n as u64;
            }
        }
        let map = sink.add_part(&entity_map(&build, &source)?)?;
        sink.declare("step_entity_map", UntrustedText::new(map.as_str()));

        let bodies: BTreeMap<u64, &StepBody> = build.bodies.iter().map(|b| (b.entity, b)).collect();
        let mut sizes = Sizes::default();
        let mut placed = BTreeSet::new();
        for i in &tree.instances {
            let Some(part) = tree.parts.get(&i.part) else { continue };
            for entity in &part.bodies {
                let (Some(body), Some(made)) = (stored.get(entity), bodies.get(entity)) else { continue };
                placed.insert(*entity);
                let own = Some(&made.name).filter(|n| !n.is_empty()).map(|n| n.to_untrusted());
                let shared = part.name.clone();
                // Several bodies of one part need their own names to be told apart.
                let name = if part.bodies.len() > 1 { own.or(shared) } else { shared.or(own) };
                let doc = CadDoc {
                    body: *body,
                    source,
                    entity: *entity,
                    part: i.part,
                    path: i.path.clone(),
                    placement: Some(i.world).filter(|w| *w != Rigid::IDENTITY),
                    missing_faces: made.omitted.len() as u64,
                    turned_faces: made.turned.union(&made.unsure).count() as u64,
                };
                let payload = doc.to_bytes().ok_or(IoError::Malformed { at: end, reason: "cad_document" })?;
                let name = name.unwrap_or_else(|| UntrustedText::new(""));
                sink.add_entity(ELEMENT_TYPE, &name, &payload, end, listed.report)?;
                sink.size_in_metres(sizes.of(made, &i.world));
                if made.incomplete() || !(made.turned.is_empty() && made.unsure.is_empty() && made.blind.is_empty()) {
                    sink.not_comparable();
                }
            }
        }
        for entity in numbers.difference(&placed) {
            listed.drop("cad.body", *entity, "body_without_instance", "")?;
        }
        if sink.is_empty() {
            return Err(sink.reject("step_no_body", None, ["no body has a place in the assembly".into()]));
        }
        let [bodies, faces, edges] = counts;
        for (kind, n) in [
            ("cad.body", bodies),
            ("cad.face", faces),
            ("cad.edge", edges),
            ("cad.part", tree.parts.len() as u64),
            ("cad.instance", tree.instances.len() as u64),
        ] {
            if let Ok(kind) = TypeName::new(kind) {
                listed.report.count(&kind, n);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_of_the_reader_is_an_error() {
        assert_eq!(guarded(|| 7), Ok(7));
        let crashed: Result<(), IoError> = guarded(|| std::panic::resume_unwind(Box::new("a defect")));
        assert_eq!(crashed, Err(IoError::ReaderCrashed));
    }

    /// The report cuts a text that is too long, and the numbers of the faces stand at its end.
    #[test]
    fn a_warning_about_faces_is_never_cut() {
        let many: Vec<u64> = (12_345_678..12_345_678 + 9_999).collect();
        let n = many.len();
        let mut texts = vec![turned(n), unsure(n)];
        texts.extend(["boundary_undecided", "surface_unsupported", "other"].map(|why| not_comparable(why, n).1));
        use AdjustmentCode as A;
        let all = [
            A::VerticesJoined,
            A::EdgeWithoutLength,
            A::EdgeSharedByMany,
            A::EdgeSharedByShells,
            A::ShellNotClosed,
            A::VertexLoopLeftOut,
            A::SeveralOuterBounds,
            A::TrimmedAtTolerance,
            A::EntityUsedTwice,
            A::ShellTurned,
            A::BoundsTurned,
            A::SideUnknown,
        ];
        texts.extend(all.map(|a| adjusted(a, n, 9_999.0)));
        for kind in [
            DefectKind::OpenLoop,
            DefectKind::SelfIntersectingLoop,
            DefectKind::EdgeOffSurface,
            DefectKind::PcurveMismatch,
            DefectKind::InconsistentOrientation,
            DefectKind::DanglingEdge,
            DefectKind::NonManifoldEdge,
        ] {
            texts.extend([true, false].map(|t| defect(kind, n, 0.123_456, t)));
        }
        for text in texts {
            let said = sentence(12_345_678, &text, &many);
            assert!(said.chars().count() <= MAX_DETAIL_CHARS, "{} characters: {said}", said.chars().count());
            assert!(said.ends_with("more)") && said.contains("(#12345678"), "{said}");
        }
        assert_eq!(sentence(3, "text", &[4, 7]), "body #3: text (#4, #7)");
        assert_eq!(sentence(3, "text", &[]), "body #3: text (the whole body)");
    }

    #[test]
    fn a_cancelled_import_builds_no_body() {
        let cube = include_bytes!("../../../fixtures/io/cad/step/brep/cube_ap242.stp");
        let run = |stop: bool| {
            let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).ok()?;
            Some(read_file(cube, &[7; 32], &HeaderOptions::default(), &mut budget, &|| stop))
        };
        assert!(matches!(run(true), Some(Err(Refused::Cancelled))));
        assert!(matches!(run(false), Some(Ok(r)) if r.build.bodies.len() == 1));
    }
}
