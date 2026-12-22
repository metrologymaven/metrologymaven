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
//! The reader runs in the document process. The isolated worker of `IO.CAD.WORKER` is not built:
//! the report and the provenance say `sandbox: none`.

use crate::doc::{self, BlobRef, CadDoc, ELEMENT_TYPE};
use fid_canon::CValue;
use fid_geo_cad::TopologyId;
use fid_geo_frame::Rigid;
use fid_io_reg::detect::{Matcher, Origin, Phase, Signature, VersionRange};
use fid_io_reg::env::import::{ImportCommand, ImportError, Reader, StageSink};
use fid_io_reg::prov::{ReaderId, ReaderInfo, UnitSource, VersionToken};
use fid_io_reg::report::{Code, FormatId, ReportBuilder, ReportPos, TypeName};
use fid_io_reg::{
    Budget, DetectError, Direction, FormatDescriptor, IoError, LimitKind, LimitRequest, Position, Principal, Registry,
    UntrustedText,
};
use fid_io_step::brep::{build_brep, number, BrepBuild, BrepOptions};
use fid_io_step::{parse_with, read_products, resolve_header, HeaderOptions, P21File, ParseOptions, StepError};
use std::collections::{BTreeMap, BTreeSet};

pub const FORMAT: &str = "cad-step";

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

fn syntax(sink: &mut StageSink<'_, '_>, e: StepError) -> IoError {
    let about = e.to_string();
    match (e, sink.source().budget_mut().check_wall(Position::byte(0))) {
        (_, Err(late)) => late,
        (StepError::Reader(e), _) => e,
        (e, _) => sink.reject(e.code(), e.position(), [about]),
    }
}

/// The reader's own bounds on what it keeps, as the budget of the import counts them.
fn parsed(sink: &mut StageSink<'_, '_>, bytes: &[u8], end: Position) -> Result<P21File, IoError> {
    // The source already counted these bytes against the import, so the parser gets a budget of the
    // same size of its own, and what it held is counted afterwards.
    let limits = *sink.source().budget_mut().limits();
    let request = LimitRequest::default()
        .bytes(limits.bytes())
        .elements(limits.elements())
        .depth(limits.depth())
        .alloc(limits.alloc())
        .wall_ms(limits.value(LimitKind::Wall));
    let mut budget = Budget::new(Principal::Human, &request)?;
    let file = parse_with(bytes, &mut budget, &ParseOptions::default()).map_err(|e| syntax(sink, e))?;
    sink.source().budget_mut().charge_alloc(budget.alloc_used(), end)?;
    Ok(file)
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

    fn build(&mut self, b: &BrepBuild) -> Result<(), IoError> {
        for u in &b.unbuilt {
            self.drop("cad.body", u.entity, u.reason, &u.type_name)?;
        }
        for o in &b.omitted {
            let detail = format!("of body #{}, by #{}", o.body, o.cause.entity());
            self.drop("cad.face", o.face, o.cause.code(), &detail)?;
        }
        for s in &b.skipped {
            self.drop("cad.geometry", s.entity, s.reason.code(), &s.type_name)?;
        }
        for d in &b.defects {
            let face = d.face.map_or(String::new(), |f| format!(", face #{f}"));
            let value = d.value.map_or(String::new(), |v| format!(", {v:e} m"));
            self.warn(d.code, d.entity.unwrap_or(d.body), &format!("in body #{}{face}{value}", d.body))?;
        }
        if b.defects_truncated > 0 {
            let more = UntrustedText::new(&b.defects_truncated.to_string());
            self.report.warn(&code("more_defects")?, None, &more);
        }
        for u in &b.unchecked {
            self.warn(u.reason, u.entity.unwrap_or(u.body), &format!("check {} of body #{}", u.check, u.body))?;
        }
        for (surface, a) in &b.approximations {
            let detail = format!("within {:e} m of the exact surface at {} points", a.max_dev_m, a.samples);
            self.warn("surface_approximated", *surface, &detail)?;
        }
        for w in &b.warnings {
            self.warn(w.code, w.entity, &format!("{:e}", w.value))?;
        }
        Ok(())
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
        let file = parsed(sink, &bytes, end)?;
        drop(bytes);

        let options = HeaderOptions { unit: sink.caller_unit(), ..HeaderOptions::default() };
        let header = resolve_header(&file, &options);
        let unit = header.as_ref().map_err(Clone::clone).and_then(|h| h.provenance_unit(&options));
        let (header, unit) = match (header, unit) {
            (Ok(h), Ok(u)) => (h, u),
            (Err(e), _) | (_, Err(e)) => {
                return Err(match e.code() {
                    "unit_required" => IoError::UnitRequired,
                    "unit_conflict" => IoError::UnitConflict,
                    other => sink.reject(other, None, [e.to_string()]),
                })
            }
        };
        if unit.source() != UnitSource::Caller {
            sink.declare_unit(unit.unit());
        }
        for (key, value) in [
            ("schema", header.schema.as_str()),
            ("unit", unit.unit().symbol()),
            // REQ-IO.CAD-010 asks for a separate process, which is not built.
            ("sandbox", "none"),
        ] {
            report.metadata(code(key)?, &UntrustedText::new(value));
            if key != "unit" {
                sink.declare(&format!("step_{key}"), UntrustedText::new(value));
            }
        }

        let build = build_brep(&file, &header, &BrepOptions::new(source.address.to_bytes()))
            .map_err(|e| sink.reject(e.code(), None, [e.to_string()]))?;
        sink.source().budget_mut().check_wall(end)?;
        let mut listed = Listed { file: &file, report };
        for w in &header.warnings {
            listed.warn(w.code, w.entity, &w.authored)?;
        }
        listed.build(&build)?;
        if build.bodies.is_empty() {
            let types: BTreeSet<&str> = build.unbuilt.iter().map(|u| u.type_name.as_str()).collect();
            let types = types.into_iter().map(|t| format!("not supported: {t}"));
            return Err(sink.reject("step_no_body", None, types));
        }

        let numbers: BTreeSet<u64> = build.bodies.iter().map(|b| b.entity).collect();
        let tree = read_products(&file, &header, &numbers, sink.source().budget_mut())
            .map_err(|e| sink.reject(e.code(), None, [e.to_string()]))?;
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

        let mut missing: BTreeMap<u64, u64> = BTreeMap::new();
        for o in build.omitted.iter().filter(|o| build.incomplete.contains(&o.body)) {
            *missing.entry(o.body).or_default() += 1;
        }
        for (body, n) in missing.iter().filter(|(b, _)| numbers.contains(b)) {
            let what = format!("{n} of its faces could not be read, so it cannot be measured against");
            listed.warn("body_incomplete", *body, &what)?;
        }

        let mut placed = BTreeSet::new();
        for i in &tree.instances {
            let Some(part) = tree.parts.get(&i.part) else { continue };
            for entity in &part.bodies {
                let Some(body) = stored.get(entity) else { continue };
                placed.insert(*entity);
                let own = build.names.get(entity);
                let shared = part.name.as_ref();
                // Several bodies of one part need their own names to be told apart.
                let name = if part.bodies.len() > 1 { own.or(shared) } else { shared.or(own) };
                let doc = CadDoc {
                    body: *body,
                    source,
                    entity: *entity,
                    part: i.part,
                    path: i.path.clone(),
                    placement: Some(i.world).filter(|w| *w != Rigid::IDENTITY),
                    missing_faces: missing.get(entity).copied().unwrap_or(0),
                };
                let payload = doc.to_bytes().ok_or(IoError::Malformed { at: end, reason: "cad_document" })?;
                let name = name.cloned().unwrap_or_else(|| UntrustedText::new(""));
                sink.add_entity(ELEMENT_TYPE, &name, &payload, end, listed.report)?;
                if let Some(b) = build.bodies.iter().find(|b| b.entity == *entity) {
                    sink.size_in_metres(doc::size(&b.body, &i.world));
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
