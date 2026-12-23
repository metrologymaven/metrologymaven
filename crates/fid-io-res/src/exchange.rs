//! Shared checked result import and IO.REG command adapters.
pub mod command;
use crate::{
    csv::map::{ColumnMap, Field},
    trans::model::*,
};
use fid_canon::CValue;
use fid_io_reg::{
    env::{export, import},
    *,
};
use fid_project::{IdService, ReplaySource, Uuid};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub at: String,
    pub column: String,
}
impl From<&'static str> for Error {
    fn from(code: &'static str) -> Self {
        Self { code, at: String::new(), column: String::new() }
    }
}
impl Error {
    pub fn malformed(at: impl ToString, column: impl ToString) -> Self {
        Self { code: "malformed", at: at.to_string(), column: column.to_string() }
    }
}
pub type Result<T> = std::result::Result<T, Error>;
pub const LINE: usize = 65536;
pub const MAX_INPUT: usize = 64 << 20;
/// Units of results that are certainly no lengths. Any other unit that is not known here may be one,
/// such as `inch`, and is asked for.
const NOT_LENGTHS: [&str; 10] = ["deg", "\u{b0}", "rad", "mrad", "urad", "gon", "arcmin", "arcsec", "%", "1"];
#[derive(Debug)]
pub struct Batch {
    pub transcription: Transcription,
    pub warnings: Vec<(&'static str, String)>,
    pub dropped: Vec<Error>,
    pub normalized: usize,
    pub map: Option<CValue>,
}
/// The host supplies an immutable characteristic index for the selected run and captures
/// the import timestamp once. The same observations are inputs to exact replay.
pub struct Input<'a> {
    pub project: Uuid,
    pub imported_at: &'a str,
    pub software: Option<&'a str>,
    pub version: Option<&'a str>,
    pub by_id: BTreeSet<String>,
    pub by_name: BTreeMap<String, String>,
    /// IDs that more than one characteristic has. A row with one of them is linked by its name or not at
    /// all.
    pub ambiguous: BTreeSet<String>,
    /// The plan of the selected run. A file may name a characteristic as `<plan>/<ID>` with it.
    pub plan: Option<String>,
    pub create_missing: bool,
}
impl Input<'_> {
    pub(crate) fn link(&self, id: Option<&str>, name: Option<&str>) -> Result<String> {
        let known = |id: &&str| self.by_id.contains(*id) || self.ambiguous.contains(*id);
        // An ID may have a slash in it, so the whole comes first.
        fn within<'s>(id: &'s str, plan: Option<&str>) -> Option<&'s str> {
            id.strip_prefix(plan?)?.strip_prefix('/').filter(|s| !s.is_empty())
        }
        let plan = self.plan.as_deref();
        let id = id.map(|s| if known(&s) { s } else { within(s, plan).unwrap_or(s) });
        let local = id.filter(known);
        let several = local.is_some_and(|id| self.ambiguous.contains(id));
        if let Some(id) = local.filter(|_| !several) {
            return Ok(id.to_owned());
        }
        if let Some(id) = name.and_then(|n| self.by_name.get(n)) {
            return Ok(id.clone());
        }
        if several {
            return Err("characteristic_ambiguous".into());
        }
        if self.create_missing {
            return id.or(name).map(str::to_owned).ok_or_else(|| "missing_characteristic".into());
        }
        Err("characteristic_not_found".into())
    }
    pub(crate) fn batch(
        &self,
        bytes: &[u8],
        format: &str,
        software: Option<&str>,
        rows: &[SourceRow],
        raw: Vec<SourceText>,
        skipped: Vec<SkippedRow>,
    ) -> Result<Batch> {
        let software = software.or(self.software).filter(|s| !s.trim().is_empty()).ok_or("source_software_required")?;
        let source = SourceInfo {
            software: software.into(),
            version: self.version.map(str::to_owned),
            file_sha256: Digest::from_bytes(fid_canon::digest_bytes(bytes).0),
            imported_at: self.imported_at.into(),
            format: format.into(),
        };
        let mut replay = ReplaySource::new(vec![]);
        let existing = Vec::new();
        let ids = IdService::new(self.project, &mut replay, &existing);
        let table = format == "results_csv";
        let mut rows = rows.to_vec();
        // DFQ defines what stands there as limits.
        for row in rows.iter_mut().filter(|_| !table) {
            row.limits_are = row.limits_are.or(Some(compare::LimitsAre::Format));
        }
        let warnings = compare::warnings(&rows, table);
        let transcription = transcribe_with_fields(&rows, &source, &ids, raw, skipped).map_err(|e| e.code())?;
        if let Some(drop) = transcription.dropped().first() {
            return Err(Error::malformed(drop.row + 1, drop.reason.as_str()));
        }
        Ok(Batch { transcription, normalized: 0, dropped: vec![], warnings, map: None })
    }
}
pub(crate) fn source_row(fields: &BTreeMap<Field, String>, characteristic: String) -> SourceRow {
    use Field::*;
    let get = |k| fields.get(&k).cloned();
    let status_text = get(Status);
    let status = match status_text.as_deref() {
        Some("CONFORMS") => SourceStatus::Pass,
        Some("NONCONFORMS") => SourceStatus::Fail,
        Some("INDETERMINATE" | "NOT_DECIDABLE") => SourceStatus::Undecided,
        None => SourceStatus::Absent,
        _ => SourceStatus::Unrecognized,
    };
    SourceRow {
        characteristic: Some(characteristic),
        part: get(PartId),
        measurand: get(CharacteristicName),
        value: get(Actual),
        unit: get(Unit),
        status,
        status_text,
        nominal: get(Nominal),
        lower_limit: get(LowerLimit),
        upper_limit: get(UpperLimit),
        decision_rule: get(DecisionRule),
        measured_at: get(TimestampText),
        ..Default::default()
    }
}
pub enum Table<'a> {
    Csv { map: &'a ColumnMap, sheet: Option<&'a str>, skip: bool },
    Aqdef,
}
pub struct Reader<'a> {
    format: FormatId,
    info: ReaderInfo,
    input: Input<'a>,
    table: Table<'a>,
}
fn malformed(reason: &'static str) -> IoError {
    IoError::Malformed { at: Position::byte(0), reason }
}
pub fn import_command<'a>(input: Input<'a>, table: Table<'a>) -> Result<import::ImportCommand<Reader<'a>>> {
    let format = match &table {
        Table::Csv { .. } => "results-csv",
        Table::Aqdef => "results-aqdef",
    };
    let info = ReaderInfo {
        id: ReaderId::new(format).map_err(|_| "invalid_reader")?,
        version: VersionToken::new("1").map_err(|_| "invalid_reader")?,
    };
    import::ImportCommand::new(
        Reader { format: FormatId::new(format).map_err(|_| "invalid_reader")?, info, input, table },
        &[],
    )
    .map_err(|e| e.code().into())
}
impl import::Reader for Reader<'_> {
    fn format(&self) -> &FormatId {
        &self.format
    }
    fn info(&self) -> &ReaderInfo {
        &self.info
    }
    fn options(&self, given: &CValue) -> std::result::Result<CValue, &'static str> {
        let CValue::Obj(mut o) = given.clone() else { return Err("bad_options") };
        o.insert("imported_at".into(), CValue::Str(self.input.imported_at.into()));
        o.insert("create_missing".into(), CValue::Bool(self.input.create_missing));
        if let Some(s) = self.input.software {
            o.insert("source_software".into(), CValue::Str(s.into()));
        }
        if let Some(s) = self.input.version {
            o.insert("source_version".into(), CValue::Str(s.into()));
        }
        if let Table::Csv { map, sheet, skip } = self.table {
            o.insert("map".into(), map.identity().to_cvalue());
            o.insert("skip_bad_rows".into(), CValue::Bool(skip));
            if let Some(name) = sheet {
                o.insert("sheet".into(), CValue::Str(name.into()));
            }
        }
        Ok(CValue::Obj(o))
    }
    fn read(
        &self,
        _: &CValue,
        sink: &mut import::StageSink<'_, '_>,
        report: &mut ReportBuilder,
    ) -> std::result::Result<(), IoError> {
        let mut bytes = vec![];
        let mut buf = [0; 8192];
        loop {
            let n = sink.source().read_bounded(&mut buf)?;
            if n == 0 {
                break;
            }
            if n + bytes.len() > MAX_INPUT {
                return Err(malformed("limit_exceeded"));
            }
            sink.source().budget_mut().charge_alloc(n as u64, Position::byte(bytes.len() as u64))?;
            bytes.extend_from_slice(buf.get(..n).ok_or_else(|| malformed("read"))?);
        }
        let batch = match &self.table {
            Table::Csv { map, sheet, skip } => crate::csv::r#in::import(&bytes, Some(map), *sheet, *skip, &self.input),
            Table::Aqdef => crate::aqdef::r#in::import(&bytes, &self.input),
        }
        .map_err(|e| {
            let at = e.at.parse::<u32>().ok().map(|line| {
                let offset = if line <= 1 {
                    0
                } else {
                    bytes
                        .iter()
                        .enumerate()
                        .filter(|(_, b)| **b == b'\n')
                        .nth((line - 2) as usize)
                        .map_or(0, |(i, _)| i + 1)
                };
                Position { byte: offset as u64, line: Some(line), col: None }
            });
            let details = [e.at, e.column].into_iter().filter(|s| !s.is_empty());
            sink.reject(e.code, at, details)
        })?;
        let units = || batch.transcription.results().iter().map(|r| r.unit());
        let length = |u: &SourceText| prov::LengthUnit::ALL.into_iter().find(|l| u.is(l.symbol()));
        if let Some(unit) = units().flatten().find_map(length) {
            sink.declare_unit(unit);
        } else if sink.caller_unit().is_none()
            && units().next().is_some()
            && units().all(|u| u.is_some_and(|u| NOT_LENGTHS.iter().any(|n| u.is(n))))
        {
            // Nothing in the file is a length, so nobody is asked for a unit of length. The record has
            // one all the same: that of the project, by which nothing is changed.
            sink.declare_unit(prov::LengthUnit::M);
            sink.declare("lengths", UntrustedText::new("none"));
        }
        for (code, detail) in batch.warnings {
            report.warn(&Code::new(code).map_err(|_| malformed("code"))?, None, &UntrustedText::new(&detail));
        }
        for drop in &batch.dropped {
            report.drop_item(
                &TypeName::new("row").map_err(|_| malformed("row"))?,
                ReportPos::byte(0),
                &Code::new("row_dropped").map_err(|_| malformed("code"))?,
                &UntrustedText::new(&format!("{} {}", drop.at, drop.column)),
            );
        }
        let normalized = UntrustedText::new(&batch.normalized.to_string());
        report.metadata(Code::new("normalized_decimals").map_err(|_| malformed("code"))?, &normalized);
        sink.declare("normalized_decimals", normalized);
        let record = batch.transcription.record();
        sink.add_entity(
            "results.transcription_record",
            &UntrustedText::new(&record.id().to_string()),
            &record.to_canonical_json().map_err(|e| malformed(e.code()))?,
            Position::byte(0),
            report,
        )?;
        for result in batch.transcription.results() {
            sink.add_entity(
                "results.transcribed_result",
                &UntrustedText::new(&result.id().to_string()),
                &result.to_canonical_json().map_err(|e| malformed(e.code()))?,
                Position::byte(0),
                report,
            )?;
        }
        Ok(())
    }
}
pub fn register(reg: &mut Registry, table: &str) -> Result<()> {
    for (id, dir, ext) in [
        ("results-csv", Direction::Import, "csv"),
        ("results-aqdef", Direction::Import, "dfq"),
        ("results-aqdef", Direction::Export, "dfq"),
        ("results-piweb", Direction::Export, "dfq"),
    ] {
        if id == "results-piweb" && !crate::piweb::available(table) {
            continue;
        }
        let signatures = if dir == Direction::Import && ext == "dfq" {
            vec![Signature::new(0, Matcher::Bytes(b"K0100 ".to_vec()), 8).map_err(|e| e.code())?]
        } else {
            vec![]
        };
        let extensions = if ext == "csv" { vec!["csv".into(), "tsv".into(), "xlsx".into()] } else { vec![ext.into()] };
        reg.register(
            FormatDescriptor::new(
                FormatId::new(id).map_err(|_| "invalid_format")?,
                VersionRange::new("1", "*").map_err(|e| e.code())?,
                signatures,
                extensions,
                CValue::Obj(BTreeMap::new()),
                Phase::new(1).ok_or("invalid_phase")?,
                Origin::FirstParty,
                dir,
            )
            .map_err(|e| e.code())?,
        )
        .map_err(|e| e.code())?;
    }
    Ok(())
}
pub fn command_defs() -> std::result::Result<Vec<fid_registry::CommandDef>, fid_registry::DefError> {
    let mut reg = Registry::new();
    register(&mut reg, crate::aqdef::kset::TABLE).map_err(|e| fid_registry::DefError::BadId(e.code.into()))?;
    let mut defs = vec![];
    for dir in [Direction::Import, Direction::Export] {
        for d in reg.list(dir, OriginFilter::Any) {
            let id = d.id();
            let invalid = || fid_registry::DefError::BadId(id.as_str().into());
            defs.push(command::project(if dir == Direction::Import {
                import::command::format_def(&reg, id, &[]).map_err(|_| invalid())?
            } else {
                export::command::format_def(&reg, id, &[]).map_err(|_| invalid())?
            })?);
        }
    }
    Ok(defs)
}
