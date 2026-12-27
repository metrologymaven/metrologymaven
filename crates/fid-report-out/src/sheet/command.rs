//! W1 entry points for the two table exports. Only the host can supply the
//! report store, approved roots, caller identity and journal.

use super::{csv, xlsx, SheetExportError};
use crate::{ExportError, ExportName, ExportReceipt, ExportRoot, ExportSink, MAX_EXPORT_NAME_BYTES};
use fid_canon::{digest_bytes, parse_with_budget, to_canonical_bytes, CValue};
use fid_io_reg::Principal;
use fid_report::bind::{GenError, MemoryResolvedStore, MemoryScratch, ResolvedReport, ScratchStore, UnitOverrideMode};
use fid_report::doc::ReportId;
use fid_types::Digest;
use std::collections::BTreeMap;
use std::fmt;

pub const MCP_CSV: &str = "report_export_csv";
pub const MCP_SPREADSHEET: &str = "report_export_spreadsheet";
pub const MAX_PARAMS_BYTES: usize = 4096;

/// The host scopes reads to the caller's project and journal head. A report
/// ID refers to its most recent saved resolution at that head, never a template.
pub trait ReportResolver {
    fn latest_saved(&self, report: &ReportId) -> Result<Option<Digest>, GenError>;
    fn by_digest(&self, digest: &Digest) -> Result<Option<ResolvedReport>, GenError>;
}

impl ReportResolver for MemoryResolvedStore {
    fn latest_saved(&self, report: &ReportId) -> Result<Option<Digest>, GenError> {
        Ok(self.linked(report).last().copied())
    }

    fn by_digest(&self, digest: &Digest) -> Result<Option<ResolvedReport>, GenError> {
        self.cas_bytes(digest).map(ResolvedReport::from_cas_bytes).transpose()
    }
}

/// Unsaved outputs from generate_report have a digest but no report link.
impl ReportResolver for MemoryScratch {
    fn latest_saved(&self, _: &ReportId) -> Result<Option<Digest>, GenError> {
        Ok(None)
    }

    fn by_digest(&self, digest: &Digest) -> Result<Option<ResolvedReport>, GenError> {
        self.get(digest)
    }
}

/// Append must return success only once the event is durable. If a subsequent
/// move fails, record that outcome against the same event, including the
/// names in `SheetExportError::Partial`. Neither method runs on a dry run.
pub trait ExportJournal {
    fn append(&mut self, event: &CValue) -> Result<(), &'static str>;
    fn placement_failed(&mut self, event: &CValue, failure: &SheetExportError) -> Result<(), &'static str>;
}

pub struct SheetEnv<'a> {
    pub reports: &'a dyn ReportResolver,
    pub sink: ExportSink<'a>,
    pub principal: Principal,
    pub journal: &'a mut dyn ExportJournal,
}

#[derive(Debug)]
pub enum CommandError {
    Report(Box<GenError>),
    Sheet(SheetExportError),
    Journal { reason: &'static str, placement: Option<SheetExportError> },
}

impl CommandError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Report(e) => e.code(),
            Self::Sheet(e) | Self::Journal { placement: Some(e), .. } => e.code(),
            Self::Journal { placement: None, .. } => "report.export_journal",
        }
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Report(e) => e.fmt(f),
            Self::Sheet(e) => e.fmt(f),
            Self::Journal { reason, placement: None } => write!(f, "report.export_journal{{{reason}}}"),
            Self::Journal { reason, placement: Some(e) } => write!(f, "{e} (report.export_journal{{{reason}}})"),
        }
    }
}

impl std::error::Error for CommandError {}

impl From<GenError> for CommandError {
    fn from(e: GenError) -> Self {
        Self::Report(Box::new(e))
    }
}

impl From<SheetExportError> for CommandError {
    fn from(e: SheetExportError) -> Self {
        Self::Sheet(e)
    }
}

impl From<ExportError> for CommandError {
    fn from(e: ExportError) -> Self {
        Self::Sheet(e.into())
    }
}

fn bad(field: &'static str) -> CommandError {
    GenError::BadParams(field).into()
}

enum Resolved {
    Digest(Digest),
    Report(ReportId),
}

impl Resolved {
    fn parse(s: &str) -> Result<Self, CommandError> {
        if let Ok(digest) = Digest::parse(s) {
            return Ok(Self::Digest(digest));
        }
        let id = s.parse().ok().and_then(ReportId::new).filter(|id| id.uuid().to_string() == s);
        id.map(Self::Report).ok_or_else(|| bad("resolved"))
    }

    fn read(&self, reports: &dyn ReportResolver) -> Result<ResolvedReport, CommandError> {
        let digest = match self {
            Self::Digest(digest) => *digest,
            Self::Report(id) => reports.latest_saved(id)?.ok_or_else(|| GenError::NotFound(id.uuid().to_string()))?,
        };
        let report = reports.by_digest(&digest)?.ok_or(GenError::ResolvedNotFound(digest))?;
        // The envelope carries a public digest field. Check the actual content
        // as well, so even a stale or mis-keyed host response cannot be exported.
        if report.digest != digest
            || Digest::from_bytes(digest_bytes(&report.to_content_canonical_bytes()?).0) != digest
        {
            return Err(GenError::StoreInvalid("resolved digest mismatch").into());
        }
        Ok(report)
    }
}

enum Output {
    Csv(ExportName),
    Spreadsheet { name: ExportName, units: UnitOverrideMode },
}

struct Request {
    resolved: Resolved,
    root: ExportRoot,
    output: Output,
    overwrite: bool,
    dry_run: bool,
}

type Fields = BTreeMap<String, CValue>;

fn string(p: &mut Fields, key: &'static str) -> Result<String, CommandError> {
    match p.remove(key) {
        Some(CValue::Str(s)) => Ok(s),
        _ => Err(bad(key)),
    }
}

fn flag(p: &mut Fields, key: &'static str) -> Result<bool, CommandError> {
    match p.remove(key) {
        None => Ok(false),
        Some(CValue::Bool(b)) => Ok(b),
        _ => Err(bad(key)),
    }
}

impl Request {
    fn parse(command: &str, mut p: Fields) -> Result<Self, CommandError> {
        let resolved = Resolved::parse(&string(&mut p, "resolved")?)?;
        let handle = string(&mut p, "root")?;
        let root = ExportRoot::parse(&handle)?;
        if root.to_string() != handle {
            return Err(ExportError::RawPathForbidden.into());
        }
        let overwrite = flag(&mut p, "overwrite")?;
        let dry_run = flag(&mut p, "preview")?;
        let output = match command {
            csv::EXPORT_CSV => {
                let base = ExportName::parse(&string(&mut p, "base")?)?;
                if base.as_str().len() + "-meta.json".len() > MAX_EXPORT_NAME_BYTES {
                    return Err(ExportError::NameInvalid.into());
                }
                Output::Csv(base)
            }
            xlsx::EXPORT_SPREADSHEET => {
                let name = ExportName::parse(&string(&mut p, "name")?)?;
                if !name.as_str().ends_with(".xlsx") {
                    return Err(ExportError::NameInvalid.into());
                }
                let units = match p.remove("units") {
                    None => UnitOverrideMode::Authored,
                    Some(CValue::Str(s)) => UnitOverrideMode::parse(&s).ok_or_else(|| bad("units"))?,
                    _ => return Err(bad("units")),
                };
                Output::Spreadsheet { name, units }
            }
            _ => return Err(bad("command")),
        };
        if !p.is_empty() {
            return Err(bad("unknown parameter"));
        }
        Ok(Self { resolved, root, output, overwrite, dry_run })
    }

    fn run(self, env: &mut SheetEnv<'_>) -> Result<ExportResult, CommandError> {
        let (result, plan) = self.stage(env.reports, &env.sink, env.principal)?;
        if let Some(plan) = plan {
            publish(env.journal, plan.event(), || plan.place())?;
        }
        Ok(result)
    }

    fn stage(
        self,
        reports: &dyn ReportResolver,
        sink: &ExportSink<'_>,
        principal: Principal,
    ) -> Result<(ExportResult, Option<PreparedSheet>), CommandError> {
        let report = self.resolved.read(reports)?;
        let root = self.root.to_string();
        let overwrite = self.overwrite;
        let (files, plan) = match self.output {
            Output::Csv(base) => {
                let req = csv::CsvRequest { report: &report, root: &root, base: base.as_str(), overwrite, si: false };
                if self.dry_run {
                    (csv::check(&req, sink, principal)?, None)
                } else {
                    let staged = csv::prepare(&req, sink, principal)?;
                    (staged.receipts(), Some(PreparedSheet::Csv(staged)))
                }
            }
            Output::Spreadsheet { name, units } => {
                let si = units == UnitOverrideMode::Si;
                let req = xlsx::XlsxRequest { report: &report, root: &root, name: name.as_str(), overwrite, si };
                if self.dry_run {
                    (vec![xlsx::check(&req, sink, principal)?], None)
                } else {
                    let staged = xlsx::prepare(&req, sink, principal)?;
                    (vec![staged.receipt().clone()], Some(PreparedSheet::Workbook(Box::new(staged))))
                }
            }
        };
        Ok((ExportResult { report: report.digest, dry_run: self.dry_run, files }, plan))
    }
}

/// The bus holds the entire batch until the corresponding journal entry
/// commits. Dropping the plan discards all unpublished files.
pub enum PreparedSheet {
    Csv(csv::PreparedCsv),
    Workbook(Box<xlsx::PreparedXlsx>),
}

impl PreparedSheet {
    pub fn event(&self) -> CValue {
        match self {
            Self::Csv(batch) => batch.event(),
            Self::Workbook(book) => book.event(),
        }
    }

    pub fn place(self) -> Result<(), SheetExportError> {
        match self {
            Self::Csv(batch) => batch.place().map(|_| ()),
            Self::Workbook(book) => book.place().map(|_| ()),
        }
    }
}

/// Prepare the same validated request as the direct command. A bus dry run
/// overrides the preview flag and never acquires a writable file.
pub fn stage(
    command: &str,
    params: &[u8],
    reports: &dyn ReportResolver,
    sink: &ExportSink<'_>,
    principal: Principal,
    dry: bool,
) -> Result<(ExportResult, CValue, Option<PreparedSheet>), CommandError> {
    let mut request = Request::parse(command, fields(params)?)?;
    request.dry_run |= dry;
    let renderer = match request.output {
        Output::Csv(_) => csv::RENDERER,
        Output::Spreadsheet { .. } => xlsx::RENDERER,
    };
    let overwrite = request.overwrite;
    let (result, batch) = request.stage(reports, sink, principal)?;
    let event = super::event(command, renderer, &result.report, overwrite, &result.files);
    Ok((result, event, batch))
}

/// Until the append succeeds, dropping the closure removes every temporary file.
fn publish<T>(
    journal: &mut dyn ExportJournal,
    event: CValue,
    place: impl FnOnce() -> Result<T, SheetExportError>,
) -> Result<T, CommandError> {
    journal.append(&event).map_err(|reason| CommandError::Journal { reason, placement: None })?;
    place().map_err(|failure| match journal.placement_failed(&event, &failure) {
        Ok(()) => CommandError::Sheet(failure),
        Err(reason) => CommandError::Journal { reason, placement: Some(failure) },
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportResult {
    pub report: Digest,
    pub dry_run: bool,
    pub files: Vec<ExportReceipt>,
}

impl ExportResult {
    pub fn to_value(&self) -> CValue {
        // The receipt writer uses U64, whose canonical wire form is a decimal
        // string. Direct bus result validation runs before serialization.
        let files = self.files.iter().map(|receipt| {
            let mut value = receipt.to_value();
            if let CValue::Obj(fields) = &mut value {
                fields.insert("bytes".into(), CValue::Str(receipt.bytes.to_string()));
            }
            value
        });
        CValue::Obj(
            [
                ("report".into(), CValue::Str(self.report.as_str().to_owned())),
                ("dry_run".into(), CValue::Bool(self.dry_run)),
                ("files".into(), CValue::Arr(files.collect())),
            ]
            .into(),
        )
    }

    fn json(&self) -> Result<Vec<u8>, CommandError> {
        to_canonical_bytes(&self.to_value()).map_err(|_| ExportError::Io { kind: "canonical_json" }.into())
    }
}

fn fields(params: &[u8]) -> Result<Fields, CommandError> {
    let value = parse_with_budget(params, MAX_PARAMS_BYTES, 2, 16).map_err(|_| bad("params"))?;
    let CValue::Obj(p) = value else { return Err(bad("params")) };
    Ok(p)
}

/// Run a versioned registry command with a bounded, duplicate-free parameter object.
pub fn execute(command: &str, params: &[u8], env: &mut SheetEnv<'_>) -> Result<ExportResult, CommandError> {
    Request::parse(command, fields(params)?)?.run(env)
}

/// The direct MCP adapter also understands the original `dry_run` spelling.
/// The projected tool schema uses `preview` to avoid a reserved CLI flag.
pub fn invoke_mcp(tool: &str, params: &[u8], env: &mut SheetEnv<'_>) -> Result<Vec<u8>, CommandError> {
    let command = match tool {
        MCP_CSV => csv::EXPORT_CSV,
        MCP_SPREADSHEET => xlsx::EXPORT_SPREADSHEET,
        _ => return Err(bad("tool")),
    };
    let mut p = fields(params)?;
    if let Some(value) = p.remove("dry_run") {
        if p.insert("preview".into(), value).is_some() {
            return Err(bad("repeated preview"));
        }
    }
    Request::parse(command, p)?.run(env)?.json()
}

/// Full argv including `fid report`. The adapter always returns canonical JSON;
/// the CLI host may choose a human presentation when `--json` is absent.
pub fn invoke_cli(args: &[&str], env: &mut SheetEnv<'_>) -> Result<Vec<u8>, CommandError> {
    if args.len() > 14 || args.iter().fold(0usize, |n, arg| n.saturating_add(arg.len())) > MAX_PARAMS_BYTES {
        return Err(bad("arguments"));
    }
    let ["fid", "report", verb, rest @ ..] = args else { return Err(bad("command")) };
    let command = match *verb {
        "export-csv" => csv::EXPORT_CSV,
        "export-spreadsheet" => xlsx::EXPORT_SPREADSHEET,
        _ => return Err(bad("command")),
    };
    let mut p = Fields::new();
    let mut json = false;
    let mut args = rest.iter().copied();
    while let Some(arg) = args.next() {
        let (key, value) = match arg {
            "--json" if !json => {
                json = true;
                continue;
            }
            "--dry-run" | "--preview" => ("preview", CValue::Bool(true)),
            "--overwrite" => ("overwrite", CValue::Bool(true)),
            // An explicit equals sign disambiguates file names starting with "--".
            arg if arg.starts_with("--name=") => ("name", CValue::Str(arg[7..].to_owned())),
            arg if arg.starts_with("--base=") => ("base", CValue::Str(arg[7..].to_owned())),
            "--resolved" | "--root" | "--name" | "--base" | "--units" => {
                let s = args.next().filter(|s| !s.starts_with("--")).ok_or_else(|| bad("missing argument"))?;
                (&arg[2..], CValue::Str(s.to_owned()))
            }
            _ => return Err(bad("option")),
        };
        if p.insert(key.to_owned(), value).is_some() {
            return Err(bad("repeated option"));
        }
    }
    Request::parse(command, p)?.run(env)?.json()
}
