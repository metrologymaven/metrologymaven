//! `import.cad_step@1`.
//!
//! **Where it runs** (D-118). The reader runs inside the program, in a thread of its own with a
//! stack of [`STACK_BYTES`]. The calling thread watches it and passes a cancellation on. A panic
//! ends the thread and becomes `reader_crashed`. The limits of [`limits`] are below those of
//! `IO.REG.LIMITS`, and a caller can only lower them.
//!
//! **What comes out.** One element of type [`BODY_TYPE`] per body. Its payload is the canonical
//! encoding of the body or, above one blob, the chunk manifest under which the store keeps it, so
//! the digest in the slot is the address in the store in both cases.

mod answer;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use fid_canon::CValue::{self, Obj, Str};
use fid_geo_cad::{body_digest, encode};
use fid_io_reg::detect::Matcher;
use fid_io_reg::env::import::{self, ImportEnv, ImportError, ImportParams, MemoryBlobs, PreparedImport};
use fid_io_reg::prov::LengthUnit;
use fid_io_reg::{
    Budget, Code, Direction, FormatDescriptor, FormatId, IoError, LimitKind, LimitRequest, Origin, Phase, Position,
    Principal, ReaderId, ReaderInfo, Registry, ReportBuilder, ReportPos, Signature, TypeName, UntrustedText,
    VersionRange, VersionToken,
};
use fid_io_step::brep::{BrepError, Omitted, StepBody};
use fid_io_step::{
    build_bodies, parse_with, products, resolve_header, BrepBuild, BrepOptions, HeaderError, HeaderOptions, P21File,
    ParseOptions, Products, StepError, StepHeaderInfo,
};
use fid_registry::{CommandDef, DefError};
use fid_store::cas::{ChunkManifest, CHUNK_SIZE};
use fid_types::Digest;

/// The format, its command and the type of the elements it makes.
pub const FORMAT: &str = "cad-step";
/// The command.
pub const IMPORT: &str = "import.cad_step@1";
/// The element type of a CAD body.
pub const BODY_TYPE: &str = "geo.cad_body";
/// Stack of the reading thread. The reader does not recurse by the file.
pub const STACK_BYTES: usize = 16 << 20;
/// Largest file.
pub const MAX_FILE_BYTES: u64 = 512 << 20;
/// Most entities of the file.
pub const MAX_ENTITIES: u64 = 20_000_000;
/// Tracked memory.
pub const MAX_ALLOC_BYTES: u64 = 4 << 30;
/// Deepest nesting of lists.
pub const MAX_NESTING: u32 = 64;
/// Longest time, milliseconds.
pub const MAX_WALL_MS: u64 = 600_000;
/// Largest encoding of one body the project reads back.
pub const MAX_BODY_BYTES: u64 = 512 << 20;
/// How often a cancellation is looked for while the reader runs.
const WATCH: Duration = Duration::from_millis(20);

/// The limits of the reader (D-118, condition 1).
pub fn limits() -> LimitRequest {
    LimitRequest::default().bytes(MAX_FILE_BYTES).alloc(MAX_ALLOC_BYTES).depth(MAX_NESTING).wall_ms(MAX_WALL_MS)
}

fn bad(reason: &'static str) -> IoError {
    IoError::Malformed { at: Position::byte(0), reason }
}

/// Registers the format: content signature `ISO-10303-21;`, extensions `.stp`, `.step`, `.p21`.
pub fn register(reg: &mut Registry) -> Result<(), IoError> {
    reg.register(FormatDescriptor::new(
        FormatId::new(FORMAT).map_err(|_| bad("invalid_format"))?,
        VersionRange::new("1", "3")?,
        vec![Signature::new(0, Matcher::Bytes(b"ISO-10303-21;".to_vec()), 100)?],
        vec!["stp".into(), "step".into(), "p21".into()],
        Obj(BTreeMap::new()),
        Phase::new(1).ok_or_else(|| bad("phase"))?,
        Origin::FirstParty,
        Direction::Import,
    )?)?;
    Ok(())
}

/// The definition of `import.cad_step@1`.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let err = || DefError::BadId(FORMAT.into());
    let mut reg = Registry::new();
    register(&mut reg).map_err(|_| err())?;
    let id = FormatId::new(FORMAT).map_err(|_| err())?;
    let Obj(mut def) = import::command::format_def_value(&reg, &id, &[]).map_err(|_| err())? else { return Err(err()) };
    let text = |s: &str| Str(s.into());
    def.insert("title".into(), text("Import a STEP file"));
    def.insert(
        "description".into(),
        text(
            "Reads the CAD bodies of a STEP file (AP203, AP214 or AP242) from an approved import folder and adds \
             each as a nominal element of the project. The answer names the part, its size and everything that was \
             left out.",
        ),
    );
    def.insert("determinism".into(), text("D1"));
    if let Some(Obj(schema)) = def.get_mut("params_schema") {
        if let Some(Obj(props)) = schema.get_mut("properties") {
            props.remove("options");
            // The bus has the trial (`--dry-run`): asked for as a parameter it would leave an entry.
            props.remove("dry_run");
            if let Some(Obj(unit)) = props.get_mut("unit") {
                let words = "The length unit, only for a file that does not say its own.";
                unit.insert("description".into(), text(words));
            }
            if let Some(Obj(source)) = props.get_mut("source") {
                let words = "The STEP file in an approved import folder, such as root:cad/part.stp.";
                source.insert("description".into(), text(words));
            }
        }
    }
    if let Some(Obj(schema)) = def.get_mut("result_schema") {
        answer::extend_schema(schema);
    }
    Ok(vec![CommandDef::from_value(Obj(def))?])
}

/// One body as the project keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredBody {
    /// The ID inside the body, from the digest of the file and the entity number.
    pub body: [u8; 16],
    /// The entity number in the file.
    pub entity: u64,
    /// `fid_geo_cad::body_digest`.
    pub digest: Digest,
    /// The address in the store: `digest`, or that of the chunk manifest above one blob.
    pub object: Digest,
    /// The canonical encoding.
    pub bytes: Vec<u8>,
    /// Smallest and largest coordinates, metres, widened so that they contain the body.
    pub bounds: ([f64; 3], [f64; 3]),
}

/// A prepared import: nothing is stored or committed yet.
#[derive(Debug)]
pub struct StepImport {
    /// The events and the record of the import skeleton.
    pub plan: PreparedImport,
    /// The bodies, in the order of the elements in the record.
    pub bodies: Vec<StoredBody>,
    /// The bytes of the file.
    pub source: Vec<u8>,
    /// The address of the file in the store.
    pub source_object: Digest,
    /// The answer of the command.
    pub answer: CValue,
}

/// A refusal: a stable code, and a sentence for people.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// Stable code (`step_schema_unsupported`, `no_bodies`, `limit_exceeded`, ...).
    pub code: &'static str,
    /// What to do or to know, without text of the file.
    pub detail: String,
    /// The bus error pair of the import skeleton.
    pub bus: (&'static str, &'static str),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.detail)
    }
}

impl std::error::Error for Refusal {}

/// What the reader hands over besides the entities.
struct Taken {
    source: Vec<u8>,
    bodies: Vec<StoredBody>,
    facts: answer::Facts,
}

struct StepReader<'c> {
    format: FormatId,
    info: ReaderInfo,
    cancel: &'c AtomicBool,
    out: Mutex<Option<Taken>>,
    refusal: Mutex<Option<Refusal>>,
}

/// UUIDv5 name space of body IDs: that of URLs, over a URL of this project.
fn body_id(source: &Digest, entity: u64) -> [u8; 16] {
    // The URL name space of RFC 9562.
    const URL: [u8; 16] =
        [0x6b, 0xa7, 0xb8, 0x11, 0x9d, 0xad, 0x11, 0xd1, 0x80, 0xb4, 0x00, 0xc0, 0x4f, 0xd4, 0x30, 0xc8];
    let name = format!(
        "https://github.com/metrologymaven/metrologymaven/spec/io/cad/step/cmd#body-v1/{}/{entity}",
        source.as_str()
    );
    *fid_uuid::uuid_v5(&fid_uuid::Uuid::from_bytes(URL), name.as_bytes()).as_bytes()
}

/// The payload of a body and its address in the store.
fn payload(bytes: &[u8], digest: Digest) -> Option<(Vec<u8>, Digest)> {
    if bytes.len() as u64 <= CHUNK_SIZE {
        return Some((bytes.to_vec(), digest));
    }
    let size = usize::try_from(CHUNK_SIZE).ok()?;
    let chunks = bytes.chunks(size).map(|c| Digest::from_bytes(fid_canon::digest_bytes(c).0)).collect();
    let manifest = ChunkManifest { size: bytes.len() as u64, chunk_size: CHUNK_SIZE, chunks };
    let text = manifest.to_canonical_bytes().ok()?;
    let object = Digest::from_bytes(fid_canon::digest_bytes(&text).0);
    Some((text, object))
}

/// The extent widened by the tolerance of the body and by rounding.
fn bounds(b: &StepBody) -> Option<([f64; 3], [f64; 3])> {
    let (lo, hi) = b.extent_m?;
    let size = lo.iter().chain(&hi).fold(0.0f64, |a, x| a.max(x.abs()));
    let pad = b.tolerance_m + 1e-9 * size;
    Some((lo.map(|x| x - pad + 0.0), hi.map(|x| x + pad + 0.0)))
}

impl StepReader<'_> {
    fn refuse(&self, code: &'static str, detail: String) -> &'static str {
        let mut slot = self.refusal.lock().unwrap_or_else(PoisonError::into_inner);
        *slot = Some(Refusal { code, detail, bus: ("validation", "bad_artifact") });
        code
    }

    fn header(&self, file: &P21File, unit: Option<LengthUnit>) -> Result<StepHeaderInfo, &'static str> {
        let opts = HeaderOptions { unit, ..HeaderOptions::default() };
        resolve_header(file, &opts).map_err(|e| {
            let words = match &e {
                HeaderError::SchemaUnsupported { .. } => {
                    "The file is STEP, but not a kind that holds CAD bodies this program reads. It reads AP203, AP214 \
                     and AP242. Export the part again as one of these."
                        .to_string()
                }
                HeaderError::UnitRequired { .. } => {
                    "The file does not say its length unit. Give it, for example --unit mm.".to_string()
                }
                HeaderError::UnitConflict { .. } => {
                    "The file says its own length unit, and it is not the one given. Leave out the unit.".to_string()
                }
                other => format!("The head of the file is not valid STEP ({other})."),
            };
            self.refuse(e.code(), words)
        })
    }
}

/// Reads the whole source, charged to its budget.
fn read_all(sink: &mut import::StageSink<'_, '_>) -> Result<Vec<u8>, IoError> {
    let mut data = Vec::new();
    let mut chunk = vec![0u8; 1 << 16];
    loop {
        let n = sink.source().read_bounded(&mut chunk)?;
        if n == 0 {
            return Ok(data);
        }
        sink.source().budget_mut().charge_alloc(n as u64, Position::byte(data.len() as u64))?;
        data.extend_from_slice(chunk.get(..n).ok_or_else(|| bad("read"))?);
    }
}

fn limit_words(limit: &str, value: u64) -> String {
    format!("The file goes beyond the limit of this program for {limit} ({value}).")
}

impl import::Reader for StepReader<'_> {
    fn format(&self) -> &FormatId {
        &self.format
    }

    fn info(&self) -> &ReaderInfo {
        &self.info
    }

    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        match given {
            Obj(o) if o.is_empty() => Ok(given.clone()),
            _ => Err("bad_options"),
        }
    }

    fn read(
        &self,
        _: &CValue,
        sink: &mut import::StageSink<'_, '_>,
        report: &mut ReportBuilder,
    ) -> Result<(), IoError> {
        let source = read_all(sink)?;
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&source).0);
        let unit = sink.caller_unit();
        let budget = sink.source().budget_mut();
        let stop = || self.cancel.load(Ordering::Acquire);
        let opts = ParseOptions { max_instances: MAX_ENTITIES, max_depth: MAX_NESTING, ..ParseOptions::default() };
        // The parser charges the length of its input, which the source has been charged for already,
        // so it has a budget of its own; the memory of what it keeps counts here too.
        let mut own = Budget::new(Principal::Script, &limits())?;
        let parsed = parse_with(&source, &mut own, &opts);
        budget.charge_alloc(own.alloc_used(), Position::byte(source.len() as u64))?;
        let file = match parsed {
            Ok(f) => f,
            Err(e) => return Err(self.syntax(sink, &source, e)),
        };
        if stop() {
            return Err(IoError::Io { kind: std::io::ErrorKind::Interrupted, at: Position::byte(0) });
        }
        let header = match self.header(&file, unit) {
            Ok(h) => h,
            Err(code) => return Err(sink.reject(code, None, [])),
        };
        let made = {
            let budget = sink.source().budget_mut();
            build_bodies(&file, &header, &BrepOptions::default(), &|n| body_id(&digest, n), budget, &stop)
        };
        let built = match made {
            Ok(b) => b,
            Err(BrepError::Cancelled) => {
                return Err(IoError::Io { kind: std::io::ErrorKind::Interrupted, at: Position::byte(0) })
            }
            Err(BrepError::Limit(e)) => return Err(e),
            Err(BrepError::TooMany { name, limit }) => {
                let code = self.refuse("limit_exceeded", limit_words(name, limit));
                return Err(sink.reject(code, None, []));
            }
        };
        let products = products(&file);
        if built.bodies.is_empty() {
            let code = self.refuse("no_bodies", answer::nothing(&built, &products));
            return Err(sink.reject(code, None, []));
        }
        let bodies = self.stage(sink, report, &file, &header, &products, &built)?;
        let facts = answer::Facts::new(&file, &header, &products, &built, &digest);
        *self.out.lock().unwrap_or_else(PoisonError::into_inner) = Some(Taken { source, bodies, facts });
        Ok(())
    }
}

impl StepReader<'_> {
    fn syntax(&self, sink: &mut import::StageSink<'_, '_>, source: &[u8], e: StepError) -> IoError {
        let at = e.position();
        let place = at
            .and_then(|p| source.get(..usize::try_from(p.byte).ok()?))
            .map_or(String::new(), |before| format!(" at line {}", before.iter().filter(|&&b| b == b'\n').count() + 1));
        let words = match &e {
            StepError::Reader(io) => return io.clone(),
            StepError::LimitExceeded { bound, value, .. } => limit_words(bound.as_str(), *value),
            StepError::TruncatedFile { .. } => format!("The file ends too early{place}. Get a complete copy of it."),
            StepError::FeatureUnsupported { feature, .. } => {
                format!("The file uses a part of STEP that this program does not read ({feature}{place}).")
            }
            StepError::Malformed { reason: "not_part21", .. } => "The file does not begin like a STEP file.".into(),
            StepError::Malformed { reason, entity, .. } => {
                let entity = entity.map_or(String::new(), |n| format!(", entity #{n}"));
                format!("The file is not valid STEP{place} ({reason}{entity}).")
            }
            StepError::DanglingReference { from, to } => {
                format!("Entity #{from} of the file names #{to}, which is not there.")
            }
        };
        let code = e.code();
        let code = self.refuse(code, words);
        sink.reject(code, at, [])
    }

    /// Hands the bodies to the skeleton, and everything that was left out to its report.
    fn stage(
        &self,
        sink: &mut import::StageSink<'_, '_>,
        report: &mut ReportBuilder,
        file: &P21File,
        header: &StepHeaderInfo,
        products: &Products,
        built: &BrepBuild,
    ) -> Result<Vec<StoredBody>, IoError> {
        if let Some(c) = header.primary_context() {
            sink.declare_unit(c.length_unit.to_length_unit());
        }
        let items = header.provenance_items().map_err(|_| bad("too_many_units"))?;
        for (key, value) in items {
            sink.declare(&key, value);
        }
        header.record_warnings(report).map_err(|_| bad("warning"))?;
        let at = |n: u64| Position::byte(file.get(n).map_or(0, |i| i.offset));
        let count = |report: &mut ReportBuilder, name: &str, n: usize| -> Result<(), IoError> {
            report.count(&TypeName::new(name).map_err(|_| bad("type"))?, n as u64);
            Ok(())
        };
        let left = |report: &mut ReportBuilder, o: &Omitted| -> Result<(), IoError> {
            let kind = TypeName::new("cad.face").map_err(|_| bad("type"))?;
            let reason = Code::new(o.cause).map_err(|_| bad("code"))?;
            let pos = ReportPos::new(at(o.entity)).map_err(|_| bad("position"))?;
            let words =
                format!("#{} {} because of #{} {} {}", o.entity, o.type_name, o.because, o.because_type, o.detail);
            report.drop_item(&kind, pos, &reason, &UntrustedText::new(words.trim_end()));
            Ok(())
        };
        for o in &built.empty {
            left(report, o)?;
        }
        let mut out = Vec::with_capacity(built.bodies.len());
        for (i, b) in built.bodies.iter().enumerate() {
            let bytes = encode(&b.body);
            let digest = body_digest(&b.body);
            if bytes.len() as u64 > MAX_BODY_BYTES {
                let value = MAX_BODY_BYTES;
                return Err(IoError::LimitExceeded { limit: LimitKind::Alloc, value, at: at(b.entity) });
            }
            sink.source().budget_mut().charge_alloc(bytes.len() as u64, at(b.entity))?;
            let Some(bounds) = bounds(b) else { return Err(bad("extent")) };
            let (payload, object) = payload(&bytes, digest).ok_or_else(|| bad("body_encoding"))?;
            let name = answer::body_name(products, b, i, built.bodies.len());
            sink.add_entity(BODY_TYPE, &name, &payload, at(b.entity), report)?;
            count(report, "cad.face", b.body.faces().len())?;
            count(report, "cad.edge", b.body.edges().len())?;
            for o in &b.omitted {
                left(report, o)?;
            }
            out.push(StoredBody { body: *b.body.id(), entity: b.entity, digest, object, bytes, bounds });
        }
        Ok(out)
    }
}

/// Maps the errors of the skeleton to a sentence.
fn refusal(e: ImportError, own: Option<Refusal>) -> Refusal {
    let bus = e.bus_code();
    if let (Some(mut r), ImportError::Diagnostic { .. }) = (own, &e) {
        if r.code == "limit_exceeded" {
            r.bus = ("validation", "effect_limit");
        }
        return r;
    }
    let detail = match &e {
        ImportError::Io(IoError::LimitExceeded { limit, value, .. })
        | ImportError::Reader(IoError::LimitExceeded { limit, value, .. }) => limit_words(limit.as_str(), *value),
        ImportError::Io(IoError::FormatMismatch | IoError::FormatUnknown) => {
            "The file does not begin like a STEP file.".to_string()
        }
        ImportError::Io(IoError::Io { kind: std::io::ErrorKind::NotFound, .. }) => {
            "There is no such file in the folder.".to_string()
        }
        ImportError::Tree(t) if t.code() == "id_collision" => {
            "This file is in the project already, in the same stage. Undo the first import to read it again."
                .to_string()
        }
        other => other.to_string(),
    };
    Refusal { code: e.code(), detail, bus }
}

fn crashed() -> Refusal {
    Refusal {
        code: "reader_crashed",
        detail: "The reader failed on this file. The project is unchanged. Please report the file.".into(),
        bus: ("internal", "handler_failed"),
    }
}

/// Why nothing was prepared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepFailure {
    /// The caller cancelled.
    Cancelled,
    /// The file or the call was refused.
    Refused(Refusal),
}

/// Runs `work` in a thread of its own with [`STACK_BYTES`]. While it runs, `cancelled` is asked
/// every 20 ms on the calling thread and passed on through `flag`. A panic of `work` is the refusal
/// `reader_crashed`.
fn guarded<T: Send>(
    work: impl FnOnce() -> T + Send,
    flag: &AtomicBool,
    cancelled: &dyn Fn() -> bool,
) -> Result<T, Refusal> {
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new().name("step-reader".into()).stack_size(STACK_BYTES);
        let Ok(worker) = worker.spawn_scoped(scope, work) else {
            let detail = "The system gives no thread to read the file.".into();
            return Err(Refusal { code: "internal", detail, bus: ("internal", "handler_failed") });
        };
        while !worker.is_finished() {
            if cancelled() {
                flag.store(true, Ordering::Release);
            }
            std::thread::park_timeout(WATCH);
        }
        worker.join().map_err(|_| crashed())
    })
}

/// Reads the STEP file that `params` name and prepares its import. `cancelled` is asked every
/// 20 ms from the calling thread. The limits of `env` are replaced by those of [`limits`].
pub fn prepare(env: ImportEnv<'_>, params: &CValue, cancelled: &dyn Fn() -> bool) -> Result<StepImport, StepFailure> {
    let refused = |code, detail: &str| {
        StepFailure::Refused(Refusal { code, detail: detail.into(), bus: ("validation", "schema") })
    };
    let mut p = ImportParams::from_value(params, false).map_err(|e| StepFailure::Refused(refusal(e, None)))?;
    if p.dry_run {
        return Err(refused("schema", "a trial is asked for at the bus, not as a parameter"));
    }
    if !p.source.starts_with("root://") {
        if let Some(rest) = p.source.strip_prefix("root:") {
            p.source = format!("root://{rest}");
        }
    }
    let flag = AtomicBool::new(false);
    let internal = |_| refused("internal", "invalid reader");
    let reader = StepReader {
        format: FormatId::new(FORMAT).map_err(|_| refused("internal", "invalid format"))?,
        info: ReaderInfo {
            id: ReaderId::new("fid-io-step").map_err(internal)?,
            version: VersionToken::new("1.0.0").map_err(|_| refused("internal", "invalid version"))?,
        },
        cancel: &flag,
        out: Mutex::new(None),
        refusal: Mutex::new(None),
    };
    let command = import::format_command_id(&reader.format, &[]).map_err(|e| StepFailure::Refused(refusal(e, None)))?;
    let mut blobs = MemoryBlobs::default();
    let mut env = env;
    env.limits = limits();
    env.cancel = Some(&flag);
    let work = || import::prepare_import(&env, &command, &reader, &p, Some(&mut blobs));
    let result = guarded(work, &flag, cancelled).map_err(StepFailure::Refused);
    let own = reader.refusal.lock().unwrap_or_else(PoisonError::into_inner).take();
    let plan = match result? {
        Ok(p) => p,
        Err(ImportError::Cancelled) => return Err(StepFailure::Cancelled),
        Err(e) => return Err(StepFailure::Refused(refusal(e, own))),
    };
    let read = reader.out.lock().unwrap_or_else(PoisonError::into_inner).take();
    let Some(Taken { source, bodies, facts }) = read else { return Err(refused("internal", "no result")) };
    // In the form that a reader of the JSON sees, where a count is a text.
    let report = fid_canon::to_canonical_bytes(&plan.report().to_cvalue()).ok();
    let report = report.and_then(|b| fid_canon::parse_with_limits(&b, import::MAX_JSON_BYTES, 64).ok());
    let report = report.ok_or_else(|| refused("internal", "the report is not canonical"))?;
    let answer = facts.answer(report, &plan.event().entities);
    let kept = payload(&source, Digest::from_bytes(fid_canon::digest_bytes(&source).0));
    let source_object = kept.ok_or_else(|| refused("internal", "the address of the file"))?.1;
    Ok(StepImport { plan, bodies, source, source_object, answer })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::panic, clippy::unwrap_used)]
    use super::*;

    #[test]
    fn ac4_a_crash_of_the_reader_is_a_refusal() {
        let flag = AtomicBool::new(false);
        let r = guarded(|| -> u8 { panic!("a fault in the reader") }, &flag, &|| false).unwrap_err();
        assert_eq!((r.code, r.bus), ("reader_crashed", ("internal", "handler_failed")));
        assert!(r.detail.contains("The project is unchanged."));
        assert_eq!(guarded(|| 7, &flag, &|| false), Ok(7));
        assert!(!flag.load(Ordering::Acquire));
    }

    #[test]
    fn ac11_a_cancellation_reaches_the_reader() {
        let flag = AtomicBool::new(false);
        let work = || {
            let start = std::time::Instant::now();
            while !flag.load(Ordering::Acquire) {
                assert!(start.elapsed() < Duration::from_secs(20), "never cancelled");
                std::thread::yield_now();
            }
        };
        assert_eq!(guarded(work, &flag, &|| true), Ok(()));
    }

    #[test]
    fn a_body_above_one_blob_has_the_address_of_its_manifest() {
        let size = usize::try_from(CHUNK_SIZE).unwrap();
        for n in [0, 10, size] {
            let bytes = vec![7u8; n];
            let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
            assert_eq!(payload(&bytes, digest).unwrap(), (bytes, digest));
        }
        let bytes: Vec<u8> = (0..size + 5).map(|i| (i % 251) as u8).collect();
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        let (text, object) = payload(&bytes, digest).unwrap();
        assert_ne!(object, digest);
        assert_eq!(object, Digest::from_bytes(fid_canon::digest_bytes(&text).0));
    }
}
