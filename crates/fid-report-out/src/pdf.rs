//! A resolved report as a PDF file in an export root (the command step of spec node
//! `RPT.OUTPUT.PDF.WRITE`). The pages and the bytes come from `fid-report-pdf`.

use crate::meta::{ExportMeta, RendererVersion};
use crate::sheet::event;
use crate::sink::{ExportError, ExportReceipt, ExportSink, PreparedFile};
use fid_canon::CValue;
use fid_io_reg::Principal;
use fid_report::bind::ResolvedReport;
use fid_report_pdf::layout::{lay_out, LayoutError, LayoutWarning, PageSetup, Setup};
use fid_report_pdf::text::{FontSet, TextError};
use fid_report_pdf::write::write;
use fid_types::Digest;
use std::fmt;

/// The command of this export.
pub const EXPORT_PDF: &str = "report.export_pdf@1";
/// The renderer in the metadata record. The version changes whenever the same report gives other bytes.
const RENDERER: (&str, &str) = ("pdf", "1.0.0");

/// Errors of the export. [`PdfExportError::code`] is stable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfExportError {
    Layout(LayoutError),
    Export(ExportError),
}

impl PdfExportError {
    pub fn code(&self) -> &'static str {
        match self {
            PdfExportError::Layout(e) => e.code(),
            PdfExportError::Export(e) => e.code(),
        }
    }
}

impl fmt::Display for PdfExportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PdfExportError::Layout(e) => e.fmt(f),
            PdfExportError::Export(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for PdfExportError {}

impl From<LayoutError> for PdfExportError {
    fn from(e: LayoutError) -> Self {
        PdfExportError::Layout(e)
    }
}

impl From<TextError> for PdfExportError {
    fn from(e: TextError) -> Self {
        PdfExportError::Layout(e.into())
    }
}

impl From<ExportError> for PdfExportError {
    fn from(e: ExportError) -> Self {
        PdfExportError::Export(e)
    }
}

/// What to export and where to.
#[derive(Debug, Clone, Copy)]
pub struct PdfRequest<'a> {
    pub report: &'a ResolvedReport,
    /// Every page that it names has to be in the report.
    pub setup: &'a Setup,
    /// `root://<root-id>`.
    pub root: &'a str,
    /// The file name, a valid [`ExportName`](crate::sink::ExportName) that ends with `.pdf`.
    pub name: &'a str,
    pub overwrite: bool,
}

/// The PDF of `report`, and what its pages do not show as it is.
pub fn pdf(report: &ResolvedReport, setup: &Setup) -> Result<(Vec<u8>, Vec<LayoutWarning>), PdfExportError> {
    if !setup.pages.keys().all(|id| report.pages.iter().any(|page| page.id.to_string() == *id)) {
        return Err(LayoutError::Invalid {
            field: "pages",
            reason: "a set-up of a page that the report does not have",
        }
        .into());
    }
    let fonts = FontSet::bundled()?;
    let layout = lay_out(&report.to_value(), setup, &fonts)?;
    let meta = ExportMeta::new(report, RendererVersion::new(RENDERER.0, RENDERER.1)?);
    let meta = String::from_utf8(meta.to_canonical_bytes()?).map_err(|_| ExportError::Io { kind: "canonical_json" })?;
    Ok((write(&layout, &fonts, &report.digest, &meta)?, layout.warnings))
}

fn bytes(request: &PdfRequest<'_>) -> Result<(Vec<u8>, Vec<LayoutWarning>), PdfExportError> {
    if !request.name.ends_with(".pdf") {
        return Err(ExportError::NameInvalid.into());
    }
    pdf(request.report, request.setup)
}

/// A dry run: the receipt that the export would give, and its warnings. Nothing is created or changed.
pub fn check(
    request: &PdfRequest<'_>,
    sink: &ExportSink<'_>,
    principal: Principal,
) -> Result<(ExportReceipt, Vec<LayoutWarning>), PdfExportError> {
    let (bytes, warnings) = bytes(request)?;
    Ok((sink.check(principal, request.root, request.name, &bytes, request.overwrite)?, warnings))
}

/// Writes the PDF under a temporary name. Dropping the result removes it.
pub fn prepare(
    request: &PdfRequest<'_>,
    sink: &ExportSink<'_>,
    principal: Principal,
) -> Result<PreparedPdf, PdfExportError> {
    let (bytes, warnings) = bytes(request)?;
    let file = sink.prepare(principal, request.root, request.name, &bytes, request.overwrite)?;
    let setup = setup_value(request.setup);
    Ok(PreparedPdf { report: request.report.digest, setup, overwrite: request.overwrite, file, warnings })
}

/// The lengths in 0.01 mm.
fn setup_value(setup: &Setup) -> CValue {
    let object = |members: Vec<(&str, CValue)>| {
        CValue::Obj(members.into_iter().map(|(key, value)| (key.to_owned(), value)).collect())
    };
    let page = |&PageSetup { width, height, top, right, bottom, left, header, footer }: &PageSetup| {
        let lengths = [
            ("width", width),
            ("height", height),
            ("top", top),
            ("right", right),
            ("bottom", bottom),
            ("left", left),
            ("header", header),
            ("footer", footer),
        ];
        object(lengths.map(|(key, length)| (key, CValue::I64(length))).into())
    };
    let pages = setup.pages.iter().map(|(id, own)| (id.as_str(), page(own))).collect();
    object(vec![("default", page(&setup.default)), ("pages", object(pages))])
}

/// An export that is complete but for the name of its file.
#[derive(Debug)]
pub struct PreparedPdf {
    report: Digest,
    setup: CValue,
    overwrite: bool,
    file: PreparedFile,
    warnings: Vec<LayoutWarning>,
}

impl PreparedPdf {
    pub const fn receipt(&self) -> &ExportReceipt {
        self.file.receipt()
    }

    /// Columns of the template that the report does not have, and characters without a glyph.
    pub fn warnings(&self) -> &[LayoutWarning] {
        &self.warnings
    }

    /// The one journal event of the export. It has all that the bytes of the file come from: the report, the
    /// page set-up and the renderer.
    pub fn event(&self) -> CValue {
        let mut event = event(EXPORT_PDF, &self.report, self.overwrite, std::slice::from_ref(self.receipt()));
        if let CValue::Obj(members) = &mut event {
            let renderer = [("id", RENDERER.0), ("version", RENDERER.1)];
            let renderer = renderer.map(|(key, value)| (key.to_owned(), CValue::Str(value.to_owned())));
            members.insert("page_setup".to_owned(), self.setup.clone());
            members.insert("renderer".to_owned(), CValue::Obj(renderer.into()));
        }
        event
    }

    /// Moves the file to its name. After an error that name is as it was.
    pub fn place(self) -> Result<ExportReceipt, PdfExportError> {
        Ok(self.file.place()?)
    }
}
