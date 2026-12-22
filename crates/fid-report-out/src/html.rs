//! A resolved report as one HTML file in an export root (D-102).
//!
//! The file shows what the PDF shows, because both read the blocks with [`fid_report_pdf::layout::content`]:
//! the same digits, the same notes and the same refusals. It loads nothing and runs nothing: the style is in
//! it, and its content security policy allows no script and no other file.

use crate::meta::{ExportMeta, RendererVersion};
use crate::pdf::PdfExportError;
use crate::sheet::event;
use crate::sink::{ExportError, ExportReceipt, ExportSink, PreparedFile};
use fid_canon::CValue;
use fid_io_reg::Principal;
use fid_report::bind::ResolvedReport;
use fid_report_pdf::layout::content::{read, Content, Part, Shown, Table};
use fid_report_pdf::layout::{LayoutError, LayoutWarning};
use fid_types::Digest;

/// The command of this export.
pub const EXPORT_HTML: &str = "report.export_html@1";
/// The renderer in the metadata record. The version changes whenever the same report gives other bytes.
const RENDERER: (&str, &str) = ("html", "1.1.0");
/// Errors of the export: the blocks are read as for the PDF, and the file is written as every export is.
pub type HtmlExportError = PdfExportError;

const STYLE: &str = "\
body{font:14px/1.4 sans-serif;color:#111;background:#fff;margin:2em auto;max-width:70em;padding:0 1em}\
h1{font-size:1.4em}table{border-collapse:collapse;margin:1em 0}\
th,td{border:1px solid #888;padding:.25em .6em;text-align:left;vertical-align:top}\
thead th{background:#eee}tbody{border-top:2px solid #555}.w{white-space:nowrap}\
.s{font-weight:bold}.n{font-size:.85em;margin:.2em 0}.t{white-space:pre-line}@media print{body{margin:0;max-width:none}}";

/// What to export and where to.
#[derive(Debug, Clone, Copy)]
pub struct HtmlRequest<'a> {
    pub report: &'a ResolvedReport,
    /// `root://<root-id>`.
    pub root: &'a str,
    /// The file name, a valid [`ExportName`](crate::sink::ExportName) that ends with `.html`.
    pub name: &'a str,
    pub overwrite: bool,
}

/// The text of a report with the characters of the markup replaced. A control character other than a line
/// break, and one that changes the direction of the text, could make a number look like another one, so
/// `U+FFFD` stands for it.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\n' => out.push(c),
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => out.push('\u{fffd}'),
            c if c.is_control() => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

fn cell(out: &mut String, tag: &str, attributes: &str, shown: &Shown) {
    let whole = if shown.whole { "w " } else { "" };
    let strong = if shown.strong { " s" } else { "" };
    let class = format!("{whole}t{strong}");
    out.push_str(&format!("<{tag}{attributes} class=\"{class}\">{}</{tag}>", escaped(&shown.text)));
}

fn notes(out: &mut String, notes: &[String]) {
    for note in notes {
        out.push_str(&format!("<p class=\"n\">{}</p>\n", escaped(note)));
    }
}

/// The rows of a group are one `tbody`. The name at its head spans the rows that leave theirs empty.
fn table(out: &mut String, table: &Table) {
    out.push_str("<table>\n");
    if table.titles.iter().any(|title| !title.text.is_empty()) {
        out.push_str("<thead><tr>");
        for title in &table.titles {
            cell(out, "th", " scope=\"col\"", title);
        }
        out.push_str("</tr></thead>\n");
    }
    for group in &table.groups {
        let rest = group.get(1..).unwrap_or(&[]);
        let spans = !rest.is_empty() && rest.iter().all(|row| row.first().is_some_and(|c| c.text.is_empty()));
        out.push_str("<tbody>\n");
        for (r, row) in group.iter().enumerate() {
            out.push_str("<tr>");
            for (i, shown) in row.iter().enumerate() {
                match (i, r, spans) {
                    (0, 0, true) => cell(out, "th", &format!(" scope=\"rowgroup\" rowspan=\"{}\"", group.len()), shown),
                    (0, _, true) => {}
                    (0, _, false) => cell(out, "th", " scope=\"row\"", shown),
                    _ => cell(out, "td", "", shown),
                }
            }
            out.push_str("</tr>\n");
        }
        out.push_str("</tbody>\n");
    }
    out.push_str("</table>\n");
    notes(out, &table.notes);
}

/// The HTML of `report`, and what it does not show as it is.
///
/// Every page of the report is a section, and a page number is the number of its section.
pub fn html(report: &ResolvedReport) -> Result<(Vec<u8>, Vec<LayoutWarning>), HtmlExportError> {
    let mut body = String::new();
    let mut title = None;
    let mut warnings = Vec::new();
    for (i, page) in report.pages.iter().enumerate() {
        body.push_str("<section>\n");
        for block in &page.blocks {
            let id = block.id.to_string();
            match read(&id, block.kind.as_str(), &block.payload, report.digest.as_str())? {
                // A single page needs no number, and a printer gives it another one.
                Content::Text { parts, .. } if report.pages.len() == 1 && parts.contains(&Part::PageCount) => {}
                Content::Text { parts, heading, notes: of_text } => {
                    let text: String = parts
                        .iter()
                        .map(|part| match part {
                            Part::Text(text) | Part::Whole(text) => text.clone(),
                            Part::PageNumber => (i + 1).to_string(),
                            Part::PageCount => report.pages.len().to_string(),
                        })
                        .collect();
                    let tag = if heading { "h1" } else { "p" };
                    body.push_str(&format!("<{tag} class=\"t\">{}</{tag}>\n", escaped(&text)));
                    notes(&mut body, &of_text);
                    if heading && title.is_none() {
                        title = Some(text);
                    }
                }
                Content::Table(of_block) => {
                    table(&mut body, &of_block);
                    warnings.extend(
                        of_block
                            .absent
                            .into_iter()
                            .map(|column| LayoutWarning::ColumnAbsent { block: id.clone(), column }),
                    );
                }
            }
        }
        body.push_str("</section>\n");
    }
    if report.pages.is_empty() {
        return Err(LayoutError::Report("no pages").into());
    }
    let meta = ExportMeta::new(report, RendererVersion::new(RENDERER.0, RENDERER.1)?);
    let meta = String::from_utf8(meta.to_canonical_bytes()?).map_err(|_| ExportError::Io { kind: "canonical_json" })?;
    let file = format!(
        "<!DOCTYPE html>\n<html lang=\"{}\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\n\
         <meta name=\"viewport\" content=\"width=device-width\">\n<meta name=\"export-meta\" content=\"{}\">\n\
         <title>{}</title>\n<style>{STYLE}</style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        escaped(&report.provenance.locale),
        escaped(&meta),
        escaped(title.as_deref().unwrap_or("Report")),
    );
    Ok((file.into_bytes(), warnings))
}

fn bytes(request: &HtmlRequest<'_>) -> Result<(Vec<u8>, Vec<LayoutWarning>), HtmlExportError> {
    if !request.name.ends_with(".html") {
        return Err(ExportError::NameInvalid.into());
    }
    html(request.report)
}

/// A dry run: the receipt that the export would give, and its warnings. Nothing is created or changed.
pub fn check(
    request: &HtmlRequest<'_>,
    sink: &ExportSink<'_>,
    principal: Principal,
) -> Result<(ExportReceipt, Vec<LayoutWarning>), HtmlExportError> {
    let (bytes, warnings) = bytes(request)?;
    Ok((sink.check(principal, request.root, request.name, &bytes, request.overwrite)?, warnings))
}

/// Writes the HTML under a temporary name. Dropping the result removes it.
pub fn prepare(
    request: &HtmlRequest<'_>,
    sink: &ExportSink<'_>,
    principal: Principal,
) -> Result<PreparedHtml, HtmlExportError> {
    let (bytes, warnings) = bytes(request)?;
    let file = sink.prepare(principal, request.root, request.name, &bytes, request.overwrite)?;
    Ok(PreparedHtml { report: request.report.digest, overwrite: request.overwrite, file, warnings })
}

/// An export that is complete but for the name of its file.
#[derive(Debug)]
pub struct PreparedHtml {
    report: Digest,
    overwrite: bool,
    file: PreparedFile,
    warnings: Vec<LayoutWarning>,
}

impl PreparedHtml {
    pub const fn receipt(&self) -> &ExportReceipt {
        self.file.receipt()
    }

    /// Columns of the template that the report does not have.
    pub fn warnings(&self) -> &[LayoutWarning] {
        &self.warnings
    }

    /// The one journal event of the export.
    pub fn event(&self) -> CValue {
        event(EXPORT_HTML, RENDERER, &self.report, self.overwrite, std::slice::from_ref(self.receipt()))
    }

    /// Moves the file to its name. After an error that name is as it was.
    pub fn place(self) -> Result<ExportReceipt, HtmlExportError> {
        Ok(self.file.place()?)
    }
}
