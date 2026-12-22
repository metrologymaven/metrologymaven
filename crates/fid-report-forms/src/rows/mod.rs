//! Generate a draft first article inspection report from a single journal view
//! (RPT.FORMS.ROWS). The projection and all formatting inputs are read-only.
//! Neither selection nor formatting makes a new conformity decision.

mod command;
mod format;
mod layout;

pub use command::*;
pub use format::FaiForm3Row;

use crate::hdr::{FaiId, FaiRecord, FaiType, PartRevisionId};
use crate::layout::LayoutError;
use fid_gdt::chars::dprof::CharId;
use fid_project::Uuid;
use fid_report::balloon::register::Balloon;
use fid_report::balloon::sheet::DrawingRevId;
use fid_report::bind::{FormatterVersion, GenError, JournalHead, Provenance, ResolvedReport, UnitOverrideMode};
use fid_report::doc::{Text, Untrusted};
use fid_report::fmt::{Characteristic, FmtContext, FmtError, ValueRecord};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// The characteristic as authored, including any drawing callout. Nominal
/// and limit values go to the same formatter as ordinary report values.
pub struct Requirement {
    pub characteristic: Characteristic,
    pub callout: Option<Untrusted<Text>>,
}

/// A journal result projected by the project reader. The algorithm and the
/// program or plan identify the production of this result, not today's setup.
pub struct Reading<'a> {
    /// Decoded by BIND from the committed record at this head.
    pub view: &'a fid_report::bind::ResultView,
    pub run: Uuid,
    pub characteristic: CharId,
    pub seq: u64,
    pub value: ValueRecord<'a>,
    pub algorithm: String,
    pub program_or_plan: Option<Untrusted<Text>>,
}

/// The source resolves the FAI, part's drawing revision, assembly links,
/// run membership and formatting settings together at the requested head.
/// The result index may include other runs and later entries. It must exclude
/// scratch, voided and off-branch records as of this head.
pub struct FaiSnapshot<'a> {
    pub fai: FaiRecord,
    pub related: BTreeMap<FaiId, FaiRecord>,
    pub drawing: DrawingRevId,
    pub run: Uuid,
    pub run_part: PartRevisionId,
    pub head: JournalHead,
    pub head_seq: u64,
    pub balloons: Vec<Balloon>,
    pub requirements: BTreeMap<CharId, Requirement>,
    pub readings: Vec<Reading<'a>>,
    pub fmt: FmtContext<'a>,
    pub kernel_version: String,
}

/// No journal writer or command dispatch is available during generation.
pub trait FaiSource {
    /// Bind the current head once if the caller did not supply one. An
    /// unavailable historic head must not fall back to the current revision.
    fn snapshot(&self, params: &GenerateFaiParams) -> Result<FaiSnapshot<'_>, RowsError>;
}

#[derive(Debug)]
pub enum RowsError {
    BadParams(&'static str),
    NotFound(String),
    RunInvalid,
    Invalid(&'static str),
    Layout(LayoutError),
    Format(FmtError),
    Generate(GenError),
}

impl RowsError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadParams(_) => "report.bad_params",
            Self::NotFound(_) => "report.not_found",
            Self::RunInvalid => "report.fai_run_invalid",
            Self::Invalid(_) => "report.store_invalid",
            Self::Layout(e) => e.code(),
            Self::Format(e) => e.code(),
            Self::Generate(e) => e.code(),
        }
    }
}

impl fmt::Display for RowsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        match self {
            Self::BadParams(reason) | Self::Invalid(reason) => write!(f, " ({reason})"),
            Self::NotFound(id) => write!(f, " ({id})"),
            _ => Ok(()),
        }
    }
}

impl std::error::Error for RowsError {}

impl From<LayoutError> for RowsError {
    fn from(error: LayoutError) -> Self {
        Self::Layout(error)
    }
}

impl From<FmtError> for RowsError {
    fn from(error: FmtError) -> Self {
        Self::Format(error)
    }
}

impl From<GenError> for RowsError {
    fn from(error: GenError) -> Self {
        Self::Generate(error)
    }
}

fn check_snapshot(params: &GenerateFaiParams, snapshot: &FaiSnapshot<'_>) -> Result<(), RowsError> {
    if params.fai != snapshot.fai.id {
        return Err(RowsError::NotFound(params.fai.to_string()));
    }
    if let Some(head) = &params.head {
        if head != &snapshot.head {
            return Err(RowsError::NotFound(head.digest().as_str().to_owned()));
        }
    }
    if snapshot.run != params.run || snapshot.run_part != snapshot.fai.part_rev {
        return Err(RowsError::RunInvalid);
    }
    if snapshot.kernel_version.trim().is_empty() {
        return Err(RowsError::Invalid("missing kernel version"));
    }
    Ok(())
}

/// One physical balloon per characteristic in this drawing revision.
/// Use the numeric register order even when a partial scope is reversed.
fn in_scope<'a>(snapshot: &'a FaiSnapshot<'_>) -> Result<BTreeMap<u32, &'a Balloon>, RowsError> {
    let header = &snapshot.fai.header;
    let scope: BTreeSet<_> = header.scope.iter().collect();
    let partial = header.fai_type == FaiType::Partial;
    if partial && (scope.is_empty() || scope.len() != header.scope.len()) {
        return Err(RowsError::Invalid("invalid partial scope"));
    }
    let mut ordered = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for b in &snapshot.balloons {
        if b.drawing_rev != snapshot.drawing || (partial && !scope.contains(&b.characteristic)) {
            continue;
        }
        if ordered.len() == fid_report::bind::MAX_ROWS {
            return Err(RowsError::Invalid("FAI row limit"));
        }
        if b.number == 0
            || !seen.insert(&b.characteristic)
            || !ids.insert(b.id)
            || ordered.insert(b.number, b).is_some()
        {
            return Err(RowsError::Invalid("inconsistent balloon register"));
        }
    }
    if partial {
        let missing: Vec<_> = scope.iter().filter(|id| !seen.contains(*id)).map(|id| id.as_str()).collect();
        if !missing.is_empty() {
            return Err(RowsError::NotFound(format!("no balloon for {}", missing.join(", "))));
        }
    }
    Ok(ordered)
}

/// Form 3 is driven by the register, not by the set of results. Missing
/// readings therefore cannot shrink the report. Journal position determines
/// recency, regardless of the underlying index's iteration order.
fn build_rows(
    snapshot: &FaiSnapshot<'_>,
    formatters: &mut BTreeSet<FormatterVersion>,
) -> Result<Vec<FaiForm3Row>, RowsError> {
    let ordered = in_scope(snapshot)?;
    let mut history: BTreeMap<&CharId, Vec<&Reading<'_>>> = BTreeMap::new();
    let mut positions = BTreeSet::new();
    let mut records = BTreeSet::new();
    for r in &snapshot.readings {
        if r.run != snapshot.run || r.seq > snapshot.head_seq {
            continue;
        }
        if !positions.insert((&r.characteristic, r.seq)) || !records.insert(&r.value.id) {
            return Err(RowsError::Invalid("ambiguous result history"));
        }
        history.entry(&r.characteristic).or_default().push(r);
    }
    for readings in history.values_mut() {
        readings.sort_unstable_by_key(|r| r.seq);
    }
    ordered
        .into_values()
        .map(|b| {
            let req = snapshot
                .requirements
                .get(&b.characteristic)
                .ok_or_else(|| RowsError::NotFound(b.characteristic.as_str().to_owned()))?;
            let readings = history.get(&b.characteristic).map_or(&[][..], Vec::as_slice);
            format::format_row(b, req, readings, snapshot.run, &snapshot.fmt, formatters)
        })
        .collect()
}

/// Resolve all three locked forms into one scratch document. Per-form
/// template identities are on the blocks. There is no single template
/// reference that could describe all three forms.
pub fn generate_fai(params: &GenerateFaiParams, source: &dyn FaiSource) -> Result<ResolvedReport, RowsError> {
    let snapshot = source.snapshot(params)?;
    check_snapshot(params, &snapshot)?;
    let units = [UnitOverrideMode::Authored, UnitOverrideMode::Si]
        .into_iter()
        .find(|mode| mode.to_unit_override() == snapshot.fmt.units)
        .ok_or(RowsError::Invalid("unsupported unit override"))?;
    let mut formatters = BTreeSet::new();
    let mut warnings = Vec::new();
    let rows = build_rows(&snapshot, &mut formatters)?;
    let pages = layout::pages(&snapshot, &rows, &mut warnings)?;
    let provenance = Provenance {
        head: snapshot.head,
        template: None,
        kernel_version: snapshot.kernel_version,
        formatters: formatters.into_iter().collect(),
        locale: snapshot.fmt.locale.id().to_owned(),
        locale_release: snapshot.fmt.locale.release().to_owned(),
        units: Some(units),
    };
    Ok(ResolvedReport::finalize(provenance, pages, warnings)?)
}
