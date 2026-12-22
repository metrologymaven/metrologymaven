//! `report.export_balloon_pack@1` (spec node `RPT.BALLOON.AUTO.EXPORT`): a drawing with its balloons as
//! `ballooned.pdf`, and one row for each balloon as `form3-starter.csv`.
//!
//! An export has two steps, so that a command can journal in between: [`prepare`] writes both files
//! under temporary names, and [`PreparedPack::place`] moves them to their own.

use crate::sheet::cell::{Cell, HeaderCell, SafeText, SheetTable};
use crate::sheet::csv::{place_all, render_form3};
use crate::sheet::SheetExportError;
use crate::sink::{ExportError, ExportName, ExportReceipt, ExportSink, PreparedFile};
use fid_canon::CValue;
use fid_io_reg::Principal;
use fid_num::fmt::Unit;
use fid_report::balloon::auto_export::{
    pack, Form3Result, Form3Row, Pack, PackError, PackOptions, PackSources, EXPORT_BALLOON_PACK,
};
use fid_report::balloon::sheet::DrawingRevId;
use fid_report::fmt::{Label, LabelText};
use std::fmt;
use std::time::Instant;

/// The renderer in the event. The version changes whenever the same state gives other bytes.
const RENDERER: (&str, &str) = ("balloon_pack", "1.0.0");
/// The decision of a characteristic without a result.
const NOT_EVALUATED: &str = "not_evaluated";
const HEADER: [&str; 17] = [
    "Balloon",
    "Sheet",
    "Zone",
    "Characteristic",
    "Type",
    "Nominal",
    "Lower limit",
    "Upper limit",
    "Limits are",
    "Tolerance",
    "Unit",
    "Also required",
    "Standards",
    "Result",
    "Result unit",
    "Decision",
    "Notes",
];

/// Errors of the export. [`BalloonPackError::code`] is stable.
#[derive(Debug, Clone, PartialEq)]
pub enum BalloonPackError {
    BadParams(&'static str),
    /// `out_dir` is a path, names no export root, or names one that is not local.
    RootViolation(ExportError),
    Pack(PackError),
    Export(SheetExportError),
}

impl BalloonPackError {
    pub fn code(&self) -> &'static str {
        match self {
            BalloonPackError::BadParams(_) => "report.bad_params",
            BalloonPackError::RootViolation(_) => "io.root_violation",
            BalloonPackError::Pack(e) => e.code(),
            BalloonPackError::Export(e) => e.code(),
        }
    }
}

impl fmt::Display for BalloonPackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BalloonPackError::BadParams(what) => write!(f, "{}{{{what}}}", self.code()),
            BalloonPackError::RootViolation(cause) => write!(f, "{}{{{cause}}}", self.code()),
            BalloonPackError::Pack(e) => e.fmt(f),
            BalloonPackError::Export(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for BalloonPackError {}

impl From<PackError> for BalloonPackError {
    fn from(e: PackError) -> Self {
        BalloonPackError::Pack(e)
    }
}

impl From<SheetExportError> for BalloonPackError {
    fn from(e: SheetExportError) -> Self {
        BalloonPackError::Export(e)
    }
}

impl From<ExportError> for BalloonPackError {
    fn from(e: ExportError) -> Self {
        match e {
            ExportError::RawPathForbidden | ExportError::RootNotFound | ExportError::RootNotLocal { .. } => {
                BalloonPackError::RootViolation(e)
            }
            other => BalloonPackError::Export(other.into()),
        }
    }
}

/// The parameters of the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackRequest {
    pub options: PackOptions,
    /// `root://<root-id>`.
    pub out_dir: String,
    /// What the file names start with, before a hyphen.
    pub base: Option<String>,
}

impl PackRequest {
    /// Reads `{base?, drawing_rev, include_unmeasured?, out_dir, outcome_marking?}`.
    pub fn from_value(v: &CValue) -> Result<PackRequest, BalloonPackError> {
        const KNOWN: [&str; 5] = ["base", "drawing_rev", "include_unmeasured", "out_dir", "outcome_marking"];
        let CValue::Obj(m) = v else { return Err(BalloonPackError::BadParams("params")) };
        if m.keys().any(|k| !KNOWN.contains(&k.as_str())) {
            return Err(BalloonPackError::BadParams("unknown parameter"));
        }
        let text = |key: &'static str| match m.get(key) {
            Some(CValue::Str(s)) => Ok(Some(s.clone())),
            None | Some(CValue::Null) => Ok(None),
            _ => Err(BalloonPackError::BadParams(key)),
        };
        let flag = |key: &'static str, default| match m.get(key) {
            Some(CValue::Bool(b)) => Ok(*b),
            None => Ok(default),
            _ => Err(BalloonPackError::BadParams(key)),
        };
        let rev = text("drawing_rev")?.ok_or(BalloonPackError::BadParams("drawing_rev"))?;
        Ok(PackRequest {
            options: PackOptions {
                drawing_rev: DrawingRevId::parse(&rev).map_err(|_| BalloonPackError::BadParams("drawing_rev"))?,
                outcome_marking: flag("outcome_marking", false)?,
                include_unmeasured: flag("include_unmeasured", true)?,
            },
            out_dir: text("out_dir")?.ok_or(BalloonPackError::BadParams("out_dir"))?,
            base: text("base")?,
        })
    }

    /// The names of the PDF and of the CSV file.
    fn names(&self) -> Result<[String; 2], ExportError> {
        let base = self.base.as_deref().map(ExportName::parse).transpose()?;
        let name = |file: &str| base.as_ref().map_or_else(|| file.to_owned(), |b| format!("{}-{file}", b.as_str()));
        Ok([name("ballooned.pdf"), name("form3-starter.csv")])
    }

    fn params(&self) -> CValue {
        let options = &self.options;
        let base = self.base.as_ref().map_or(CValue::Null, |b| CValue::Str(b.clone()));
        object([
            ("base", base),
            ("drawing_rev", CValue::Str(options.drawing_rev.to_string())),
            ("include_unmeasured", CValue::Bool(options.include_unmeasured)),
            ("out_dir", CValue::Str(self.out_dir.clone())),
            ("outcome_marking", CValue::Bool(options.outcome_marking)),
        ])
    }
}

fn object<const N: usize>(members: [(&str, CValue); N]) -> CValue {
    CValue::Obj(members.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn text(s: &str) -> Cell {
    if s.is_empty() {
        Cell::Empty
    } else {
        Cell::Text(SafeText::new(s))
    }
}

fn number(s: &str) -> Cell {
    let decimals = s.split_once('.').map_or(0, |(_, digits)| digits.len());
    Cell::Number { canonical: s.to_owned(), decimals }
}

/// Each label once, in the order it comes.
fn add_notes(notes: &mut Vec<String>, labels: &[LabelText]) {
    for label in labels.iter().filter(|l| !matches!(l.label, Label::Outcome(_) | Label::Undecided(_))) {
        if !notes.contains(&label.text) {
            notes.push(label.text.clone());
        }
    }
}

/// Result, unit, decision and notes. A value with a marker is a text that holds the marker, and so is an angle in
/// degrees, minutes and seconds with its unit.
fn result_cells(result: Option<&Form3Result>) -> [Cell; 4] {
    let Some(result) = result else { return [Cell::Empty, Cell::Empty, text(NOT_EVALUATED), Cell::Empty] };
    let (value, outcome) = (result.value.text(), result.outcome.text());
    let shown = if value.markers.is_empty() && value.unit != Unit::Dms {
        number(value.canonical)
    } else {
        let unit = (value.unit == Unit::Dms).then(|| value.unit.symbol());
        let marks = value.markers.iter().map(|m| m.text.as_str());
        text(&std::iter::once(value.canonical).chain(unit).chain(marks).collect::<Vec<_>>().join(" "))
    };
    let mut notes = Vec::new();
    add_notes(&mut notes, value.labels);
    add_notes(&mut notes, outcome.labels);
    let decision = match outcome.rule_text {
        Some(rule) => format!("{} ({rule})", outcome.text),
        None => outcome.text.to_owned(),
    };
    [shown, text(value.unit.symbol()), text(&decision), text(&notes.join("; "))]
}

fn cells(row: &Form3Row) -> Vec<Cell> {
    let of = &row.requirement;
    // Without a common unit each number comes with its own, as a text.
    let amount = |a: &Option<String>| match a {
        Some(a) if of.unit.is_some() => number(a),
        Some(a) => text(a),
        None => Cell::Empty,
    };
    let mut cells = vec![
        number(&row.number.to_string()),
        number(&row.sheet.to_string()),
        text(row.zone.as_deref().unwrap_or_default()),
        text(&of.name),
        text(&of.kind),
        amount(&of.nominal),
        amount(&of.lower),
        amount(&of.upper),
        text(of.limits.unwrap_or_default()),
        text(of.tolerance.as_deref().unwrap_or_default()),
        text(of.unit.as_deref().unwrap_or_default()),
        text(&of.more.join("; ")),
        text(&row.standards.join("; ")),
    ];
    cells.extend(result_cells(row.result.as_ref()));
    cells
}

/// The rows as a CSV file: UTF-8, commas, a header, CRLF. A text that a spreadsheet could take for a
/// formula gets an apostrophe in front.
pub fn form3_csv(rows: &[Form3Row]) -> String {
    render_form3(&SheetTable {
        name: "form3".to_owned(),
        block: String::new(),
        header: HEADER.iter().map(|h| HeaderCell { text: SafeText::new(h), unit: None }).collect(),
        rows: rows.iter().map(cells).collect(),
    })
}

/// The result of the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalloonPackResult {
    pub pdf: ExportReceipt,
    pub csv: ExportReceipt,
    pub balloon_count: usize,
    pub row_count: usize,
    /// Balloons that go over the edge of their sheet.
    pub over_edge: Vec<u32>,
}

impl BalloonPackResult {
    pub fn to_value(&self) -> CValue {
        let path = |r: &ExportReceipt| CValue::Str(format!("{}/{}", r.root, r.name.as_str()));
        let digest = |r: &ExportReceipt| CValue::Str(r.sha256.as_str().to_owned());
        object([
            ("balloon_count", CValue::Str(self.balloon_count.to_string())),
            ("csv_digest", digest(&self.csv)),
            ("csv_path", path(&self.csv)),
            ("over_edge", CValue::Arr(self.over_edge.iter().map(|n| CValue::Str(n.to_string())).collect())),
            ("pdf_digest", digest(&self.pdf)),
            ("pdf_path", path(&self.pdf)),
            ("row_count", CValue::Str(self.row_count.to_string())),
        ])
    }

    fn new(pack: &Pack, pdf: ExportReceipt, csv: ExportReceipt) -> BalloonPackResult {
        BalloonPackResult {
            pdf,
            csv,
            balloon_count: pack.balloons,
            row_count: pack.rows.len(),
            over_edge: pack.cut.clone(),
        }
    }
}

/// A dry run: the result that the export would give. Nothing is created or changed.
pub fn check(
    request: &PackRequest,
    from: PackSources<'_>,
    sink: &ExportSink<'_>,
    principal: Principal,
) -> Result<BalloonPackResult, BalloonPackError> {
    let made = pack(from, &request.options)?;
    let [pdf, csv] = request.names()?;
    let receipt = |name: &str, bytes: &[u8]| sink.check(principal, &request.out_dir, name, bytes, false);
    let (pdf, csv) = (receipt(&pdf, &made.pdf)?, receipt(&csv, form3_csv(&made.rows).as_bytes())?);
    Ok(BalloonPackResult::new(&made, pdf, csv))
}

/// Writes both files under temporary names. Dropping the result removes them.
pub fn prepare(
    request: &PackRequest,
    from: PackSources<'_>,
    sink: &ExportSink<'_>,
    principal: Principal,
) -> Result<PreparedPack, BalloonPackError> {
    let made = pack(from, &request.options)?;
    let [pdf, csv] = request.names()?;
    let file = |name: &str, bytes: &[u8]| sink.prepare(principal, &request.out_dir, name, bytes, false);
    let (pdf, csv) = (file(&pdf, &made.pdf)?, file(&csv, form3_csv(&made.rows).as_bytes())?);
    let result = BalloonPackResult::new(&made, pdf.receipt().clone(), csv.receipt().clone());
    let record = |row: &Form3Row| {
        let record = row.result.as_ref()?.value.record().to_owned();
        Some(object([("balloon", CValue::Str(row.number.to_string())), ("record", CValue::Str(record))]))
    };
    let event = object([
        ("files", CValue::Arr([&pdf, &csv].map(|f| f.receipt().to_value()).into())),
        ("params", request.params()),
        ("renderer", object([("id", CValue::Str(RENDERER.0.into())), ("version", CValue::Str(RENDERER.1.into()))])),
        ("results", CValue::Arr(made.rows.iter().filter_map(record).collect())),
        ("source", CValue::Str(made.source.as_str().to_owned())),
        ("type", CValue::Str(EXPORT_BALLOON_PACK.to_owned())),
    ]);
    Ok(PreparedPack { files: vec![pdf, csv], result, event, prepared: Instant::now() })
}

/// An export that is complete but for the names of its files.
#[derive(Debug)]
pub struct PreparedPack {
    files: Vec<PreparedFile>,
    result: BalloonPackResult,
    event: CValue,
    prepared: Instant,
}

impl PreparedPack {
    pub const fn result(&self) -> &BalloonPackResult {
        &self.result
    }

    /// The one journal event of the export: the parameters, the digest of the drawing and of both files,
    /// the record of each result that is shown, and the renderer.
    pub const fn event(&self) -> &CValue {
        &self.event
    }

    /// Moves the files to their names, the PDF first. If the second one cannot be moved, the first stays
    /// and the error names it.
    pub fn place(self) -> Result<BalloonPackResult, BalloonPackError> {
        place_all(self.files, self.prepared)?;
        Ok(self.result)
    }
}
