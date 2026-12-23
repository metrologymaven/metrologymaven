//! A resolved report as one HTML file in an export root (D-102).
//!
//! The file shows what the PDF shows, because both read the blocks with [`fid_report_pdf::layout::content`]:
//! the same digits, the same notes and the same refusals. It loads nothing and runs nothing: the style is in
//! it, and its content security policy allows no script and no other file.

use crate::meta::{ExportMeta, RendererVersion};
use crate::pdf::PdfExportError;
use crate::sheet::cell::turns_text;
use crate::sheet::event;
use crate::sink::{ExportError, ExportName, ExportReceipt, ExportSink, PreparedFile};
use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use fid_canon::CValue;
use fid_io_reg::Principal;
use fid_report::bind::ResolvedReport;
use fid_report_pdf::layout::content::{identifiers, read, unbroken, Content, Look, Part, Picture, Shown, Table};
use fid_report_pdf::layout::{on_paper, LayoutError, LayoutWarning, OnPaper};
use fid_report_pdf::picture::Pictures;
use fid_report_pdf::text::FontSet;
use fid_types::Digest;
use std::ops::Range;

/// The command of this export.
pub const EXPORT_HTML: &str = "report.export_html@1";
/// The renderer in the metadata record. The version changes whenever the same report gives other bytes.
const RENDERER: (&str, &str) = ("html", "1.3.0");
/// Errors of the export: the blocks are read as for the PDF, and the file is written as every export is.
pub type HtmlExportError = PdfExportError;

/// On paper a table is as wide as the page. Half of its outer line lies outside of it, so the page keeps a pixel for that.
const STYLE: &str = "\
body{font:14px/1.4 sans-serif;color:#111;background:#fff;margin:2em auto;max-width:70em;padding:0 1em}\
h1{font-size:1.4em}table{border-collapse:collapse;margin:1em 0}\
th,td{border:1px solid #888;padding:.25em .6em;text-align:left;vertical-align:top}\
thead th{background:#eee}tbody{border-top:2px solid #555}.w{white-space:nowrap}\
.s{font-weight:bold}.n{font-size:.85em;margin:.2em 0}.t{white-space:pre-line}\
.b,p,h1,caption{overflow-wrap:anywhere}@page{margin:10mm}\
@media print{body{margin:0;padding:0 1px;max-width:none}table{font-size:7.5pt}th,td{padding:.19em .38em}\
tr{break-inside:avoid}}";

/// The style of forms, only in a file that has one.
const FORM_STYLE: &str = "\
table.f{width:100%;margin:.6em 0}.f th,.f td{border-color:#555}.f caption{font-weight:bold;text-align:left;\
border:1px solid #555;border-bottom:0;padding:.25em .6em}.l,.f caption,.f thead th{background:#e6e6e6;font-weight:bold}\
.g{color:#595959;font-weight:normal}.m{background:#e6e6e6;font-weight:bold;outline:2px solid #111;outline-offset:-2px}\
.f td.n{margin:0}";

/// The style of pictures, only in a file that has one.
const PICTURE_STYLE: &str = "\
figure{margin:1em 0;break-inside:avoid}figure img{display:block;width:100%;height:auto}h1{break-after:avoid}";

/// What to export and where to.
#[derive(Debug, Clone, Copy)]
pub struct HtmlRequest<'a> {
    pub report: &'a ResolvedReport,
    /// The files of the pictures that the report names. A sentence stands in the place of one that is missing.
    pub pictures: &'a Pictures,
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
            c if c.is_control() || turns_text(c) => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

/// The longest word that stays whole in a table that is too wide whatever is broken.
const SHORT: usize = 6;
/// The part of a form in percent that the notes of its rows get.
const ROW_NOTES: i64 = 25;

/// `text` in the markup. A line ends neither within a number nor before its unit, on a screen and on paper, and in a
/// cell that is `whole` only between two words ([`unbroken`]). A word of more than `longest` characters can be broken
/// anywhere, so that it pushes no column off the paper. None breaks every word where its line ends.
fn marked_up(text: &str, longest: Option<usize>, whole: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let long = |word: &str| longest.is_some_and(|most| word.trim_end().chars().count() > most);
    let mut put = |piece: &str, class: &str| match class {
        "" => out.push_str(&escaped(piece)),
        class => out.push_str(&format!("<span class=\"{class}\">{}</span>", escaped(piece))),
    };
    let at = |range: Range<usize>| text.get(range).unwrap_or_default();
    // Of itself, a browser ends no line within these.
    let plain = |part: &str| part.chars().all(|c| c.is_alphanumeric() || c == '.');
    let mut kept = unbroken(text, whole);
    kept.retain(|part| !plain(at(part.clone())) || long(at(part.clone())));
    // Another word with digits is a name of something. It is broken only if it is long.
    let names = identifiers(text).into_iter().filter(|word| !plain(at(word.clone())) && !long(at(word.clone())));
    let names: Vec<_> = names.filter(|w| !kept.iter().any(|k| k.start < w.end && w.start < k.end)).collect();
    kept.extend(names.into_iter().filter(|_| longest.is_some()));
    kept.sort_by_key(|part| part.start);
    // What comes after the last one, too.
    kept.push(text.len()..text.len());
    let mut done = 0;
    for part in kept {
        for piece in at(done..part.start).split_inclusive([' ', '\n']) {
            put(piece, if long(piece) { "b" } else { "" });
        }
        if !part.is_empty() {
            put(at(part.clone()), "w");
        }
        done = part.end;
    }
    out
}

fn cell(out: &mut String, tag: &str, attributes: &str, shown: &Shown, longest: usize) {
    let strong = if shown.strong { " s" } else { "" };
    let look = match shown.look {
        Look::Plain => "",
        Look::Label => " l",
        Look::Faint => " g",
        Look::Marked => " m",
    };
    let class = format!("t{strong}{look}");
    out.push_str(&format!(
        "<{tag}{attributes} class=\"{class}\">{}</{tag}>",
        marked_up(&shown.text, Some(longest), shown.whole)
    ));
}

fn notes(out: &mut String, notes: &[String]) {
    for note in notes {
        out.push_str(&format!("<p class=\"n\">{}</p>\n", marked_up(note, None, false)));
    }
}

/// The picture itself is in the file, so that the file needs no other one.
fn picture(out: &mut String, picture: &Picture, file: &[u8]) {
    let Picture { width, height, alt, .. } = picture;
    let alt = escaped(alt);
    out.push_str(&format!(
        "<figure>\n<img width=\"{width}\" height=\"{height}\" alt=\"{alt}\" src=\"data:image/png;base64,"
    ));
    STANDARD.encode_string(file, out);
    out.push_str("\">\n");
    notes(out, &picture.lines);
    out.push_str("</figure>\n");
}

/// The rows of a group are one `tbody`. The name at its head spans the rows that leave theirs empty.
fn table(out: &mut String, table: &Table, longest: usize) {
    let Some(form) = &table.form else {
        out.push_str(if table.is_facts() { "<table style=\"width:100%\">\n" } else { "<table>\n" });
        return rows(out, table, longest);
    };
    out.push_str("<table class=\"f\">\n");
    if let Some(band) = &form.band {
        out.push_str(&format!("<caption>{}</caption>\n", marked_up(&band.text, None, false)));
    }
    if let Some(widths) = &form.widths {
        let mut widths: Vec<u32> = widths.iter().map(|w| u32::from(*w)).collect();
        if has_row_notes(table) {
            widths.iter_mut().for_each(|w| *w = *w * (100 - ROW_NOTES as u32) / 100);
            widths.push(100_u32.saturating_sub(widths.iter().sum()));
        }
        let columns: String = widths.iter().map(|w| format!("<col style=\"width:{w}%\">")).collect();
        out.push_str(&format!("<colgroup>{columns}</colgroup>\n"));
    }
    rows(out, table, longest);
}

fn has_row_notes(table: &Table) -> bool {
    table.row_notes.iter().any(|notes| !notes.is_empty())
}

/// The titles and the rows of a table, its end and its notes.
///
/// Who copies a row out of the file must not lose what its signs stand for. So the notes that a table has for
/// each row stand in the row, in a last column, and not below the table.
fn rows(out: &mut String, table: &Table, longest: usize) {
    let (in_rows, form) = (has_row_notes(table), table.form.is_some());
    let mut of_rows = table.row_notes.iter();
    if table.titles.iter().any(|title| !title.text.is_empty()) {
        out.push_str("<thead><tr>");
        for title in &table.titles {
            cell(out, "th", " scope=\"col\"", title, longest);
        }
        if in_rows {
            out.push_str("<th scope=\"col\" class=\"t s\">Notes</th>");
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
                    (0, 0, true) => {
                        cell(out, "th", &format!(" scope=\"rowgroup\" rowspan=\"{}\"", group.len()), shown, longest)
                    }
                    (0, _, true) => {}
                    // The only cell of a row is no name of it.
                    (0, _, false) if form && row.len() == 1 => cell(out, "td", "", shown, longest),
                    (0, _, false) => cell(out, "th", " scope=\"row\"", shown, longest),
                    _ if shown.look == Look::Label => cell(out, "th", " scope=\"row\"", shown, longest),
                    _ => cell(out, "td", "", shown, longest),
                }
            }
            if in_rows {
                let of_row = of_rows.next().map(|notes| notes.join("\n")).unwrap_or_default();
                out.push_str(&format!("<td class=\"t n\">{}</td>", marked_up(&of_row, Some(longest), false)));
            }
            out.push_str("</tr>\n");
        }
        out.push_str("</tbody>\n");
    }
    out.push_str("</table>\n");
    if !in_rows {
        notes(out, &table.notes);
    }
}

/// The HTML of `report`, and what it does not show as it is.
///
/// Every page of the report is a section, and a page number is the number of its section.
pub fn html(report: &ResolvedReport, pictures: &Pictures) -> Result<(Vec<u8>, Vec<LayoutWarning>), HtmlExportError> {
    let mut body = String::new();
    let mut title = None;
    let mut warnings = Vec::new();
    let (mut form_style, mut picture_style, mut images) = ("", "", "");
    let fonts = FontSet::bundled()?;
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
                    body.push_str(&format!("<{tag} class=\"t\">{}</{tag}>\n", marked_up(&text, None, false)));
                    notes(&mut body, &of_text);
                    if heading && title.is_none() {
                        title = Some(text);
                    }
                }
                Content::Picture(of_block) => match of_block.file(pictures) {
                    Some(png) => {
                        picture(&mut body, &of_block, &png.file);
                        (picture_style, images) = (PICTURE_STYLE, " img-src data:;");
                    }
                    None => body.push_str(&format!("<p>{}</p>\n", marked_up(&of_block.absent(), None, false))),
                },
                Content::Table(of_block) => {
                    let extra = if has_row_notes(&of_block) { ROW_NOTES } else { 0 };
                    let longest = match on_paper(&id, &of_block, extra, &fonts)? {
                        OnPaper::Fits { word } => word,
                        OnPaper::TooWide { column } => {
                            warnings.push(LayoutWarning::TableWide { block: id.clone(), column });
                            // Breaking the shortest words, too, would not bring it onto the page.
                            SHORT
                        }
                    };
                    table(&mut body, &of_block, longest);
                    if of_block.form.is_some() {
                        form_style = FORM_STYLE;
                    }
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
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none';{images} style-src 'unsafe-inline'\">\n\
         <meta name=\"viewport\" content=\"width=device-width\">\n<meta name=\"export-meta\" content=\"{}\">\n\
         <title>{}</title>\n<style>{STYLE}{form_style}{picture_style}</style>\n</head>\n<body>\n{body}</body>\n</html>\n",
        escaped(&report.provenance.locale),
        escaped(&meta),
        escaped(title.as_deref().unwrap_or("Report")),
    );
    Ok((file.into_bytes(), warnings))
}

fn bytes(request: &HtmlRequest<'_>) -> Result<(Vec<u8>, Vec<LayoutWarning>), HtmlExportError> {
    ExportName::ending(request.name, ".html")?;
    html(request.report, request.pictures)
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
