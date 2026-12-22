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
use fid_geo_cad::{Defect, DefectKind, EntityIx, TopologyId};
use fid_geo_frame::Rigid;
use fid_io_reg::detect::{Matcher, Origin, Phase, Signature, VersionRange};
use fid_io_reg::env::import::{unit_differs, Counted, ElementSize, ImportCommand, ImportError, Reader, StageSink};
use fid_io_reg::prov::{ReaderId, ReaderInfo, UnitSource, VersionToken};
use fid_io_reg::report::{Code, FormatId, ReportBuilder, ReportPos, TypeName};
use fid_io_reg::{
    Budget, DetectError, Direction, FormatDescriptor, IoError, LimitKind, LimitRequest, Position, Principal, Registry,
    UntrustedText,
};
use fid_io_step::brep::{extent, Adjustment, AdjustmentCode, BrepBuild, BrepError, BrepOptions, Omitted, StepBody};
use fid_io_step::{
    build_bodies, parse_with, read_products, resolve_header, AsmError, HeaderError, HeaderOptions, P21File,
    ParseOptions, ProductTree, StepError, StepHeaderInfo,
};
use fid_uuid::{uuid_v5, Uuid};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

pub const FORMAT: &str = "cad-step";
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
                version: VersionToken::new("1.0.0").map_err(bad)?,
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

    fn adjusted(&mut self, body: u64, a: &Adjustment) -> Result<(), IoError> {
        let value = match (a.code, a.value) {
            (_, None) => String::new(),
            (AdjustmentCode::VerticesJoined, Some(v)) => format!(", {v:e} m apart"),
            (AdjustmentCode::TrimmedAtTolerance, Some(v)) => format!(", {v:e} m"),
            (AdjustmentCode::ShellNotClosed, Some(v)) => format!(", {v} open edges"),
            (_, Some(v)) => format!(", {v}"),
        };
        self.warn(a.code.as_str(), a.entity, &format!("in body #{body}{value}"))
    }

    fn body(&mut self, b: &StepBody) -> Result<(), IoError> {
        for o in &b.omitted {
            self.omitted(o, Some(b.entity))?;
        }
        for a in &b.adjustments {
            self.adjusted(b.entity, a)?;
        }
        for (face, a) in &b.approximations {
            let detail = format!("within {:e} m of the exact surface at {} points", a.max_dev_m, a.samples);
            self.warn("surface_approximated", *face, &detail)?;
        }
        let checked = match &b.validation {
            Ok(v) => v,
            Err(why) => return self.warn(&words(why), b.entity, "the topology was not checked"),
        };
        for d in &checked.defects {
            let face = d.second().and_then(number).map_or(String::new(), |f| format!(", face #{f}"));
            let value = distance(d).map_or(String::new(), |v| format!(", {v:e} m"));
            let at = number(d.entity()).unwrap_or(b.entity);
            self.warn(&words(d.kind().code()), at, &format!("in body #{}{face}{value}", b.entity))?;
        }
        if checked.truncated > 0 {
            self.warn("more_defects", b.entity, &checked.truncated.to_string())?;
        }
        for u in &checked.unchecked {
            let at = number(&u.entity).unwrap_or(b.entity);
            if u.check == DefectKind::SelfIntersectingLoop {
                let what = "it is not known which part of its surface belongs to the body, so a comparison that needs this face is refused";
                self.warn(
                    "face_inside_undecided",
                    at,
                    &format!("in body #{}: {what} ({})", b.entity, words(u.reason)),
                )?;
                continue;
            }
            self.warn(&words(u.reason), at, &format!("check {} of body #{}", words(u.check.code()), b.entity))?;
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
        for w in &b.warnings {
            self.warn(w.code, w.entity, &format!("{:e}", w.value))?;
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
/// Whether the kernel does not know which part of a surface belongs to the body, on a face that is
/// not the whole surface: one that shares an edge with another face. The box around the body
/// would then be that of the whole surface, which is too large.
fn cut_somewhere_unknown(b: &StepBody) -> bool {
    let Ok(checked) = &b.validation else { return true };
    let mut faces_of: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for c in b.body.coedges() {
        if let Some(l) = b.body.r#loop(c.r#loop()) {
            faces_of.entry(c.edge()).or_default().insert(l.face());
        }
    }
    let shared = |f: &TopologyId| {
        let Some(EntityIx::Face(ix)) = b.body.lookup(f) else { return true };
        faces_of.values().any(|faces| faces.len() > 1 && faces.contains(&ix))
    };
    checked.unchecked.iter().any(|u| u.check == DefectKind::SelfIntersectingLoop && shared(&u.entity))
}

impl Sizes {
    /// The size of `b` at `place`, without a box when none can be told.
    fn of(&mut self, b: &StepBody, place: &Rigid) -> ElementSize {
        let turn = place.r();
        let own = b.extent_m.map(|(lo, hi)| [lo, hi]).filter(|_| !cut_somewhere_unknown(b));
        let corners = if own.is_none() || turn == Rigid::IDENTITY.r() {
            own
        } else {
            let measured = || {
                let turned = Rigid::new(turn, [0.0; 3]).ok().and_then(|r| doc::placed(&b.body, &r).ok());
                turned.and_then(|t| extent(&t)).map(|(lo, hi)| [lo, hi])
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
            Err(Refused::File(code, at, about)) => return Err(sink.reject(code, at, [about])),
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
            listed.drop("cad.instance", s.occurrence, s.cause, "")?;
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

        for b in build.bodies.iter().filter(|b| b.incomplete()) {
            let n = b.omitted.len();
            let what = format!("{n} of its faces could not be read, so it cannot be measured against");
            listed.warn("body_incomplete", b.entity, &what)?;
        }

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
                };
                let payload = doc.to_bytes().ok_or(IoError::Malformed { at: end, reason: "cad_document" })?;
                let name = name.unwrap_or_else(|| UntrustedText::new(""));
                sink.add_entity(ELEMENT_TYPE, &name, &payload, end, listed.report)?;
                sink.size_in_metres(sizes.of(made, &i.world));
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
