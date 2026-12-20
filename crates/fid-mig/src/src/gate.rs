//! MIG.SRC.GATE. The probe and the envelope reader share one admission decision.
//! Import handles are resolved by the host. No path from command input is opened here.

use super::reg::{self, obj, s, str_prop, strs, ArtefactKind, SourceEntry, SourceRegister, Status};
use crate::proj::{object, text};
use fid_canon::CValue;
use fid_io_reg::{
    env::import::{prepare_import, BlobSink, ImportEnv, ImportError, ImportParams, PreparedImport, Reader, StageSink},
    FormatId, IoError, Position, ReaderInfo, Registry, ReportBuilder, RootHandle,
};
use fid_registry::{CommandDef, DefError};
use std::{collections::BTreeSet, io::Read};

pub const CHECK_SOURCE: &str = "migrate.check_source@1";
pub const MCP: &str = "migrate_check_source";
pub const CLI: &str = "fid migrate check-source";
pub const BAD_PARAMS: &str = "check_source_bad_params";
pub const REFUSED: &str = "source_not_admitted";

#[derive(Debug, PartialEq, Eq)]
pub struct AdmittedSource<'a> {
    pub entry: &'a SourceEntry,
    pub register_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceNotAdmitted {
    pub format_id: String,
    pub entry_id: Option<String>,
    pub status: Option<Status>,
    pub export_route: Option<String>,
}

impl SourceNotAdmitted {
    pub fn code(&self) -> &'static str {
        REFUSED
    }
}

pub fn source_gate<'a>(
    reg: &'a SourceRegister,
    format: &str,
    entry: Option<&str>,
) -> Result<AdmittedSource<'a>, SourceNotAdmitted> {
    let mut matches =
        reg.entries().iter().filter(|e| e.format.to_string() == format && entry.is_none_or(|id| id == e.id));
    // A format shared by several products must be disambiguated by a profile.
    let found = matches.next().filter(|_| matches.next().is_none());
    match found {
        Some(e) if matches!(e.status, Status::Admitted | Status::OpenExportOnly) => {
            Ok(AdmittedSource { entry: e, register_version: reg.version().to_string() })
        }
        _ => Err(SourceNotAdmitted {
            format_id: format.to_owned(),
            entry_id: found.map(|e| e.id.clone()),
            status: found.map(|e| e.status),
            export_route: found.and_then(|e| e.export_route.as_ref()).map(|r| reg::route_format(r).to_owned()),
        }),
    }
}

/// Detector IDs have no colon. A native signature is registered under its slug.
/// Fail closed if that slug collides with a registered open format.
fn detected(reg: &SourceRegister, id: &FormatId) -> String {
    let native = format!("native:{}", id.as_str());
    if reg.entries().iter().any(|e| e.format.is_native() && e.format.to_string() == native) {
        native
    } else {
        id.as_str().to_owned()
    }
}

/// Wrap a MIG format reader before registering it in IO.REG.ENV. The envelope
/// calls read only after detection. The inner reader never sees a refused source.
pub struct GatedReader<'a, R> {
    pub reader: R,
    pub register: &'a SourceRegister,
    pub entry: Option<&'a str>,
}

/// Keep the refusal separate from IO errors. It includes the source's
/// registered route even though the IO reader trait only transports IoError.
#[derive(Debug)]
pub enum MigrationImportError {
    Refused(SourceNotAdmitted),
    Envelope(Box<ImportError>),
}

impl MigrationImportError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Refused(e) => e.code(),
            Self::Envelope(e) => e.code(),
        }
    }
}

impl<R: Reader> GatedReader<'_, R> {
    pub fn admission(&self) -> Result<AdmittedSource<'_>, SourceNotAdmitted> {
        source_gate(self.register, &detected(self.register, self.reader.format()), self.entry)
    }

    /// Pass this wrapper to the IO envelope, preserving the ordinary staging,
    /// cancellation, approved-root and resource checks. Only this wrapper gets
    /// the stage sink until the detected format has passed the gate.
    pub fn prepare(
        &self,
        env: &ImportEnv<'_>,
        command: &fid_types::CommandId,
        params: &ImportParams,
        blobs: Option<&mut dyn BlobSink>,
    ) -> Result<PreparedImport, MigrationImportError> {
        prepare_import(env, command, self, params, blobs).map_err(|e| {
            if matches!(e, ImportError::Reader(IoError::Malformed { reason: REFUSED, .. })) {
                if let Err(refusal) = self.admission() {
                    return MigrationImportError::Refused(refusal);
                }
            }
            MigrationImportError::Envelope(Box::new(e))
        })
    }
}
impl<R: Reader> Reader for GatedReader<'_, R> {
    fn format(&self) -> &FormatId {
        self.reader.format()
    }
    fn info(&self) -> &ReaderInfo {
        self.reader.info()
    }
    fn options(&self, given: &CValue) -> Result<CValue, &'static str> {
        self.reader.options(given)
    }
    fn read(&self, options: &CValue, sink: &mut StageSink<'_, '_>, report: &mut ReportBuilder) -> Result<(), IoError> {
        after_detection(self.register, &detected(self.register, self.reader.format()), self.entry, |_| {
            self.reader.read(options, sink, report)
        })
        .map_err(|_| IoError::Malformed { at: Position::byte(0), reason: REFUSED })?
    }
}

/// A MIG envelope hook. The reader continuation cannot run until admission
/// succeeds. A caller receiving a refusal can report the open export route.
pub fn after_detection<'a, T>(
    register: &'a SourceRegister,
    format: &str,
    entry: Option<&str>,
    read: impl FnOnce(AdmittedSource<'a>) -> T,
) -> Result<T, SourceNotAdmitted> {
    source_gate(register, format, entry).map(read)
}

/// Register the open exports targeted by the built-in migration profiles.
/// This is a detection catalogue only. A signature match neither grants
/// admission nor claims that a reader accepts the rest of the document.
pub fn probe_formats() -> Result<Registry, fid_io_reg::DetectError> {
    use fid_io_reg::{DetectError, Direction, FormatDescriptor, Matcher, Origin, Phase, Signature, VersionRange};

    let mut formats = Registry::new();
    let mut add = |id: &str, extensions: &[&str], signatures: Vec<Signature>| {
        formats.register(FormatDescriptor::new(
            FormatId::new(id).map_err(|_| DetectError::Invalid { field: "id", reason: "invalid migration format" })?,
            VersionRange::new("*", "*")?,
            signatures,
            extensions.iter().map(|e| (*e).to_owned()).collect(),
            obj([("type", s("object")), ("properties", obj([])), ("additionalProperties", CValue::Bool(false))]),
            Phase::new(1).ok_or(DetectError::Invalid { field: "phase", reason: "invalid migration phase" })?,
            Origin::FirstParty,
            Direction::Import,
        )?)
    };
    let start = |text: &str| Signature::new(0, Matcher::Bytes(text.as_bytes().to_vec()), 10);
    let contains =
        |text: &str| Signature::new(0, Matcher::Contains { needle: text.as_bytes().to_vec(), window: 1024 }, 10);
    add(
        "csv-points",
        &["csv"],
        vec![
            start("id,x,y,z")?,
            start("ID,X,Y,Z")?,
            start("x,y,z")?,
            start("X,Y,Z")?,
            start("\u{feff}id,x,y,z")?,
            start("\u{feff}ID,X,Y,Z")?,
            start("\u{feff}x,y,z")?,
            start("\u{feff}X,Y,Z")?,
        ],
    )?;
    add("qif-project", &["qif", "xml"], vec![contains("<QIFDocument")?, contains(":QIFDocument")?])?;
    // Both DMISMN and FILNAM occur in programs too. Match the actual feature
    // and tolerance records that distinguish the exported results.
    add(
        "dmis-output",
        &["dmo", "dmi", "dmis"],
        vec![
            start("FA(")?,
            start("TA(")?,
            contains("\nFA(")?,
            contains("\nTA(")?,
            start("fa(")?,
            start("ta(")?,
            contains("\nfa(")?,
            contains("\nta(")?,
        ],
    )?;
    Ok(formats)
}

/// Detect within the signature window, applying the same extension check
/// as the import envelope. Only unnamed streams may omit the filename.
pub fn detect<R: Read>(
    reg: &SourceRegister,
    formats: &Registry,
    input: R,
    size: u64,
    file_name: Option<&str>,
) -> Result<String, &'static str> {
    let id = formats.detect_reader(input, size, file_name, None).map_err(|e| e.code())?;
    Ok(detected(reg, &id))
}

/// Probe an IO.REG handle or a format ID. Hosts using CORE.BUS handles instead
/// use their own capability-aware resolver and the same detect + check_format.
pub fn check_source<R: Read>(
    reg: &SourceRegister,
    formats: &Registry,
    params: &CValue,
    resolve: impl FnOnce(&RootHandle) -> Result<(R, u64), &'static str>,
) -> Result<CValue, &'static str> {
    let p = object(params).filter(|p| p.len() == 1).ok_or(BAD_PARAMS)?;
    if let Some(f) = text(p, "format") {
        return check_format(reg, f);
    }
    let handle = RootHandle::parse(text(p, "file").ok_or(BAD_PARAMS)?).map_err(|_| BAD_PARAMS)?;
    let file_name = handle.rel.components().last().ok_or(BAD_PARAMS)?;
    let (input, len) = resolve(&handle)?;
    let format = detect(reg, formats, input, len, Some(file_name))?;
    check_format(reg, &format)
}

/// Report the same admission decision for explicit and detected format IDs.
pub fn check_format(reg: &SourceRegister, format: &str) -> Result<CValue, &'static str> {
    if FormatId::new(format.strip_prefix("native:").unwrap_or(format)).is_err() {
        return Err(BAD_PARAMS);
    }
    let (admitted, entry, status, route) = match source_gate(reg, format, None) {
        Ok(a) => (
            true,
            Some(a.entry.id.clone()),
            Some(a.entry.status),
            a.entry.export_route.as_ref().map(|r| reg::route_format(r).to_owned()),
        ),
        Err(e) => (false, e.entry_id, e.status, e.export_route),
    };
    let mut result = std::collections::BTreeMap::from([
        ("admitted".to_owned(), CValue::Bool(admitted)),
        ("format".to_owned(), s(format)),
        ("register_version".to_owned(), s(&reg.version().to_string())),
    ]);
    if let Some(id) = entry {
        result.insert("entry".into(), s(&id));
    }
    if let Some(status) = status {
        result.insert("status".into(), s(status.as_str()));
    }
    if let Some(route) = route {
        result.insert("export_route".into(), s(&route));
    }
    Ok(CValue::Obj(result))
}

pub fn command_def() -> Result<CommandDef, DefError> {
    let schema = |required: &[&str], properties: CValue| {
        obj([
            ("type", s("object")),
            ("required", strs(required)),
            ("properties", properties),
            ("additionalProperties", CValue::Bool(false)),
        ])
    };
    let mut params = schema(
        &[],
        obj([
            (
                "file",
                obj([
                    ("type", s("string")),
                    ("path_like", CValue::Bool(true)),
                    ("x-extensions", strs(&["bin", "csv", "dmi", "dmis", "dmo", "qif", "txt", "xlsx", "xml"])),
                    ("maxLength", CValue::Num(4096.0)),
                    ("description", s("An approved import root handle. Supply exactly one of file and format.")),
                ]),
            ),
            ("format", str_prop("A register format ID.")),
        ]),
    );
    if let CValue::Obj(ref mut properties) = params {
        properties.insert("minProperties".into(), CValue::Num(1.0));
        properties.insert("maxProperties".into(), CValue::Num(1.0));
    }
    let result = schema(
        &["admitted", "register_version", "format"],
        obj([
            ("admitted", obj([("type", s("boolean"))])),
            ("format", str_prop("Detected or supplied format.")),
            ("entry", str_prop("Matched register entry.")),
            ("status", str_prop("Register status.")),
            ("export_route", str_prop("Open export route.")),
            ("register_version", str_prop("Checked register version.")),
        ]),
    );
    CommandDef::from_value(obj([
        ("id", s("migrate.check_source")),
        ("major", CValue::Num(1.0)),
        ("title", s("Check source admission")),
        ("description", s("Check a detected file or format against the incumbent source register.")),
        ("params_schema", params),
        ("result_schema", result),
        ("side_effect", s("R1")),
        ("mcp_projection", s("exposed")),
        ("determinism", s("D0")),
        ("idempotency", s("natural")),
        ("fs_effect", s("read_root")),
        ("undo", s("not_undoable")),
        ("preconditions", strs(&[])),
        ("effects", strs(&[])),
        ("algorithms", strs(&[])),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", s("active")), ("since", s("2026-12-19"))])),
        ("human_only", CValue::Bool(false)),
        ("network", s("none")),
        ("web", s("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))
}

#[derive(Debug, Clone, Copy)]
pub struct CommandInputs<'a> {
    pub command: &'a str,
    pub inputs: &'a [(&'a str, ArtefactKind)],
}

/// The probe performs detection only. Coverage consumes internal reports only.
/// Neither is authorised to import an incumbent artefact. New import commands
/// must enumerate their format and artefact pairs here before they can ship.
pub const MIG_COMMAND_INPUTS: &[CommandInputs<'static>] = &[
    CommandInputs { command: CHECK_SOURCE, inputs: &[] },
    CommandInputs { command: "migrate.generate_coverage@1", inputs: &[] },
];

fn import_handle(v: &CValue) -> bool {
    match v {
        CValue::Obj(o) => o.get("path_like") == Some(&CValue::Bool(true)) || o.values().any(import_handle),
        CValue::Arr(a) => a.iter().any(import_handle),
        CValue::Str(t) => {
            matches!(t.as_str(), "ImportHandle" | "import_handle" | "import-handle") || t.ends_with("/ImportHandle")
        }
        _ => false,
    }
}

pub fn check(
    register: &SourceRegister,
    manifest: &[u8],
    table: &[CommandInputs<'_>],
) -> Result<Vec<String>, &'static str> {
    const INVALID: &str = "GATE-MANIFEST";
    let v = fid_canon::parse_with_limits(manifest, reg::MAX_MANIFEST_BYTES, 64).map_err(|_| INVALID)?;
    let Some(CValue::Arr(commands)) = object(&v).and_then(|o| o.get("commands")) else {
        return Err(INVALID);
    };
    let mut known = BTreeSet::new();
    let mut findings = BTreeSet::new();
    for command in commands {
        let o = object(command).ok_or(INVALID)?;
        let name = text(o, "id").ok_or(INVALID)?;
        let major = match o.get("major") {
            Some(CValue::Num(n)) if n.fract() == 0.0 && (1.0..=f64::from(u32::MAX)).contains(n) => *n as u32,
            Some(CValue::Str(s)) => s.parse::<u32>().map_err(|_| INVALID)?,
            _ => return Err(INVALID),
        };
        let id = fid_types::CommandId::parse(&format!("{name}@{major}")).map_err(|_| INVALID)?.as_str().to_owned();
        if !known.insert(id.clone()) {
            return Err(INVALID);
        }
        if (name.starts_with("migrate.") || name.starts_with("correlate."))
            && o.get("params_schema").is_some_and(import_handle)
            && !table.iter().any(|c| c.command == id)
        {
            findings.insert(format!("GATE-UNDECLARED {id}"));
        }
    }
    for cmd in table {
        if !known.contains(cmd.command) {
            findings.insert(format!("GATE-UNKNOWN {}", cmd.command));
        }
        for (format, kind) in cmd.inputs {
            if !register.entries().iter().any(|e| e.format.to_string() == *format && e.kind == *kind) {
                findings.insert(format!("GATE-UNREGISTERED {} {format}", cmd.command));
            }
        }
    }
    Ok(findings.into_iter().collect())
}
