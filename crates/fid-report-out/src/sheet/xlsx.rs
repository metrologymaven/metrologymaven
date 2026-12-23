//! The tables of a resolved report as a spreadsheet workbook (spec node `RPT.OUTPUT.SHEET.XLSX`): the
//! sheets `T01` and so on in the order of the report, and the sheet `meta` with the metadata record.
//!
//! The file is a ZIP archive of XML parts (Office Open XML). Its entries are not compressed and have a
//! fixed order and time, so the same report gives the same bytes everywhere.

use crate::meta::{ExportMeta, RendererVersion};
use crate::sheet::cell::{tables, valid_number, Cell, SafeText, SheetError, SheetTable, LEFT_OUT_TABLE};
use crate::sheet::{event, SheetExportError};
use crate::sink::{ExportError, ExportName, ExportReceipt, ExportSink, PreparedFile};
use fid_canon::CValue;
use fid_io_reg::Principal;
use fid_report::bind::ResolvedReport;
use fid_report_pdf::layout::content::{read, Content, Picture};
use fid_report_pdf::picture::{Pictures, Png};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// The command of this export.
pub const EXPORT_SPREADSHEET: &str = "report.export_spreadsheet@1";
/// The name of the sheet that says what the report does not show.
const LEFT_OUT_SHEET: &str = "Not in this report";
/// The renderer in the metadata record. The version changes whenever the same report gives other bytes.
const RENDERER: (&str, &str) = ("xlsx", "1.3.0");
/// Most rows of a sheet, the header included.
pub const MAX_ROWS: usize = 1_048_576;
/// Most columns of a sheet.
pub const MAX_COLUMNS: usize = 16_384;
/// Most UTF-16 units of a cell's text.
pub const MAX_TEXT: usize = 32_767;
/// Most tables of a workbook: its archive has six more parts, and 65,535 entries stand for another format.
pub const MAX_TABLES: usize = 65_528;
/// Most digits that a spreadsheet keeps of a number.
const MAX_DIGITS: usize = 15;
/// Most decimals of a number cell.
const MAX_DECIMALS: usize = 20;
/// Widest column that the format allows.
const MAX_WIDTH: usize = 255;
/// Widest column made for a text, in characters. Longer texts are cut off on the screen only.
const MAX_TEXT_WIDTH: usize = 60;

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006";
const CONTENT: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml";

/// What to export and where to.
#[derive(Debug, Clone, Copy)]
pub struct XlsxRequest<'a> {
    pub report: &'a ResolvedReport,
    /// The files of the pictures that the report names. A sentence stands in the place of one that is missing.
    pub pictures: &'a Pictures,
    /// `root://<root-id>`.
    pub root: &'a str,
    /// The file name, a valid [`ExportName`](crate::sink::ExportName) that ends with `.xlsx`.
    pub name: &'a str,
    pub overwrite: bool,
    /// Ask for SI units, which the report must have been made with.
    pub si: bool,
}

/// The workbook of `report`.
///
/// A picture stands below the table that follows it in the report, on the sheet of that table.
pub fn workbook(report: &ResolvedReport, si: bool, pictures: &Pictures) -> Result<Vec<u8>, SheetExportError> {
    let tables = tables(report, si)?;
    let (mut shown, mut before) = (BTreeMap::new(), Vec::new());
    for block in report.pages.iter().flat_map(|page| &page.blocks) {
        let id = block.id.to_string();
        match block.kind.as_str() {
            "picture" => match read(&id, "picture", &block.payload, report.digest.as_str()) {
                Ok(Content::Picture(picture)) => {
                    let file = picture.file(pictures);
                    before.push((picture, file));
                }
                _ => {
                    let reason = "a picture that is not as its schema says";
                    return Err(SheetError::UnsupportedBlock { block: Some(id), reason }.into());
                }
            },
            "table" if !before.is_empty() => drop(shown.insert(id, std::mem::take(&mut before))),
            _ => {}
        }
    }
    let meta = ExportMeta::new(report, RendererVersion::new(RENDERER.0, RENDERER.1)?);
    let meta = String::from_utf8(meta.to_canonical_bytes()?).map_err(|_| ExportError::Io { kind: "canonical_json" })?;
    Ok(book(&tables, &shown, &meta)?)
}

/// The workbook of `tables` and the metadata record `meta`.
pub fn render(tables: &[SheetTable], meta: &str) -> Result<Vec<u8>, SheetError> {
    book(tables, &BTreeMap::new(), meta)
}

/// Pictures with their files, by the block of the table that they belong to.
type Shown = BTreeMap<String, Vec<(Picture, Option<Png>)>>;

fn book(tables: &[SheetTable], shown: &Shown, meta: &str) -> Result<Vec<u8>, SheetError> {
    if tables.len() > MAX_TABLES {
        return Err(SheetError::UnsupportedBlock { block: None, reason: "too many tables" });
    }
    let mut decimals = BTreeSet::new();
    for table in tables {
        collect_formats(table, &mut decimals)
            .map_err(|reason| SheetError::UnsupportedBlock { block: Some(table.block.clone()), reason })?;
    }
    let decimals: Vec<usize> = decimals.into_iter().collect();
    let mut names: Vec<String> = (1_usize..)
        .zip(tables)
        .map(|(n, table)| if table.name == LEFT_OUT_TABLE { LEFT_OUT_SHEET.to_owned() } else { format!("T{n:02}") })
        .collect();
    names.push("meta".to_owned());
    let mut drawings = Vec::new();
    let mut parts = vec![
        ("_rels/.rels".to_owned(), relations(&[("officeDocument", "xl/workbook.xml".to_owned())])),
        ("xl/workbook.xml".to_owned(), workbook_part(&names)),
        ("xl/_rels/workbook.xml.rels".to_owned(), workbook_relations(names.len())),
        ("xl/styles.xml".to_owned(), styles(&decimals)),
    ];
    let sheet_name = |n: usize| format!("xl/worksheets/sheet{n}.xml");
    for (i, table) in tables.iter().enumerate() {
        let refused = |reason| SheetError::UnsupportedBlock { block: Some(table.block.clone()), reason };
        let pictures = shown.get(&table.block).map_or(&[][..], Vec::as_slice);
        let part = sheet(table, &decimals, pictures).map_err(refused)?;
        if pictures.iter().any(|(_, file)| file.is_some()) {
            let n = drawings.len() + 1;
            let to = relations(&[("drawing", format!("../drawings/drawing{n}.xml"))]);
            parts.push((format!("xl/worksheets/_rels/sheet{}.xml.rels", i + 1), to));
            drawings.push((table.rows.len(), pictures));
        }
        parts.push((sheet_name(i + 1), part));
    }
    let refused = |reason| SheetError::UnsupportedBlock { block: None, reason };
    parts.push((sheet_name(names.len()), meta_sheet(meta).map_err(refused)?));
    let types = content_types(names.len(), drawings.len());
    parts.insert(0, ("[Content_Types].xml".to_owned(), types));
    let mut parts: Vec<(String, Vec<u8>)> = parts.into_iter().map(|(name, part)| (name, part.into_bytes())).collect();
    let mut images = 0;
    for (n, (rows, pictures)) in (1_usize..).zip(drawings) {
        let files: Vec<_> = pictures.iter().filter_map(|(_, file)| file.as_ref()).collect();
        let targets: Vec<_> =
            (images + 1..).zip(&files).map(|(i, _)| ("image", format!("../media/image{i}.png"))).collect();
        parts.push((format!("xl/drawings/drawing{n}.xml"), drawing(rows, pictures).into_bytes()));
        parts.push((format!("xl/drawings/_rels/drawing{n}.xml.rels"), relations(&targets).into_bytes()));
        for file in files {
            images += 1;
            parts.push((format!("xl/media/image{images}.png"), file.file.to_vec()));
        }
    }
    zip(&parts).map_err(refused)
}

// Direct callers of render can construct a SheetTable themselves. Validate
// before zipping each row with its columns or inserting decimal text into XML.
fn collect_formats(table: &SheetTable, formats: &mut BTreeSet<usize>) -> Result<(), &'static str> {
    if table.rows.len() >= MAX_ROWS {
        return Err("too many rows");
    }
    if table.header.len() > MAX_COLUMNS {
        return Err("too many columns");
    }
    if table.header.is_empty() {
        return Err("no columns");
    }
    for row in &table.rows {
        if row.len() != table.header.len() {
            return Err("row width differs from header");
        }
        for cell in row {
            if let Cell::Number { canonical, decimals } = cell {
                if !valid_number(canonical, *decimals) {
                    return Err("invalid decimal number");
                }
                if is_kept(canonical, *decimals) {
                    formats.insert(*decimals);
                }
            }
        }
    }
    Ok(())
}

/// Whether a spreadsheet shows the number as it is: it keeps 15 digits, and no minus on a zero.
fn is_kept(canonical: &str, decimals: usize) -> bool {
    let whole = canonical.split('.').next().unwrap_or_default().trim_start_matches(['-', '0']).len();
    let digits: String = canonical.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.trim_start_matches('0');
    let negative_zero = digits.is_empty() && canonical.starts_with('-');
    !negative_zero
        && whole <= MAX_DIGITS
        && digits.trim_end_matches('0').len() <= MAX_DIGITS
        && decimals <= MAX_DECIMALS
}

/// A sheet with the header in bold and columns wide enough for every number. One that is too wide for
/// its column would be shown as `###`.
fn sheet(table: &SheetTable, decimals: &[usize], pictures: &[(Picture, Option<Png>)]) -> Result<String, &'static str> {
    let widest = |s: &str| s.lines().map(|l| l.chars().count()).max().unwrap_or(0).min(MAX_TEXT_WIDTH);
    let columns: Vec<String> = (0..table.header.len()).map(column_name).collect();
    let mut widths: Vec<usize> = table.header.iter().map(|h| widest(h.text.safe())).collect();
    let mut rows = String::from("<row r=\"1\">");
    for (column, title) in columns.iter().zip(&table.header) {
        text_cell(&mut rows, column, 1, 1, title.text.safe())?;
    }
    rows.push_str("</row>");
    for (r, cells) in (2_usize..).zip(&table.rows) {
        let _ = write!(rows, "<row r=\"{r}\">");
        for ((column, width), cell) in columns.iter().zip(&mut widths).zip(cells) {
            let shown = match cell {
                Cell::Number { canonical, decimals: d } => match decimals.binary_search(d) {
                    Ok(i) if is_kept(canonical, *d) => {
                        let _ = write!(rows, "<c r=\"{column}{r}\" s=\"{}\"><v>{canonical}</v></c>", i + 2);
                        canonical.len()
                    }
                    _ => {
                        text_cell(&mut rows, column, r, 0, canonical)?;
                        widest(canonical)
                    }
                },
                Cell::Text(text) | Cell::Quantities(text) => {
                    text_cell(&mut rows, column, r, 0, text.safe())?;
                    widest(text.safe())
                }
                Cell::Empty => 0,
            };
            *width = (*width).max(shown);
        }
        rows.push_str("</row>");
    }
    // They do not make the first column wider: the cells beside them are empty.
    for (row, line) in captions(table.rows.len(), pictures) {
        if row > MAX_ROWS {
            return Err("too many rows");
        }
        let _ = write!(rows, "<row r=\"{row}\">");
        text_cell(&mut rows, "A", row, 0, SafeText::new(&line).safe())?;
        rows.push_str("</row>");
    }
    let mut columns = String::new();
    for (n, width) in (1_usize..).zip(&widths) {
        let _ = write!(
            columns,
            "<col min=\"{n}\" max=\"{n}\" width=\"{}\" customWidth=\"1\"/>",
            (width + 3).min(MAX_WIDTH)
        );
    }
    let (space, drawing) = match pictures.iter().any(|(_, file)| file.is_some()) {
        true => (format!(" xmlns:r=\"{RELATIONSHIPS}\""), "<drawing r:id=\"rId1\"/>"),
        false => (String::new(), ""),
    };
    Ok(format!(
        "{XML}<worksheet xmlns=\"{MAIN}\"{space}><cols>{columns}</cols><sheetData>{rows}</sheetData>{drawing}</worksheet>"
    ))
}

/// Of a picture on a sheet, in English Metric Units: 17 cm, as on an A4 page.
const PICTURE_WIDTH: u64 = 6_120_000;
/// The least height of a row that a program shows, 12 points. So a picture covers no text, whatever the program is.
const LEAST_ROW: u64 = 152_400;

fn picture_height(file: &Png) -> u64 {
    PICTURE_WIDTH * u64::from(file.height) / u64::from(file.width.max(1))
}

/// For each picture the first row of its lines, its lines, and the row below them, where it starts. The table has a
/// header and `rows` rows, and an empty row stands before every picture.
fn places(rows: usize, pictures: &[(Picture, Option<Png>)]) -> Vec<(usize, Vec<String>, usize)> {
    let mut next = rows + 3;
    let place = |(picture, file): &(Picture, Option<Png>)| {
        let mut lines = picture.lines.clone();
        if file.is_none() {
            lines.insert(0, picture.absent());
        }
        let (first, start) = (next, next + lines.len());
        next = start + 1;
        if let Some(file) = file {
            next += usize::try_from(picture_height(file).div_ceil(LEAST_ROW)).unwrap_or_default();
        }
        (first, lines, start)
    };
    pictures.iter().map(place).collect()
}

fn captions(rows: usize, pictures: &[(Picture, Option<Png>)]) -> Vec<(usize, String)> {
    places(rows, pictures).into_iter().flat_map(|(first, lines, _)| (first..).zip(lines)).collect()
}

/// The pictures of a sheet, each from its row on, and with its description for a reader who cannot see it.
fn drawing(rows: usize, pictures: &[(Picture, Option<Png>)]) -> String {
    const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006";
    let mut out = format!(
        "{XML}<xdr:wsDr xmlns:xdr=\"{DRAWING}/spreadsheetDrawing\" xmlns:a=\"{DRAWING}/main\" xmlns:r=\"{RELATIONSHIPS}\">"
    );
    let placed = places(rows, pictures).into_iter().zip(pictures);
    let placed = placed.filter_map(|((.., start), (picture, file))| Some((start, picture, file.as_ref()?)));
    for (n, (start, picture, file)) in (1_usize..).zip(placed) {
        let (height, about) = (picture_height(file), escaped(&picture.alt).replace('"', "&quot;"));
        // Rows are counted from 0 here.
        let _ = write!(
            out,
            "<xdr:oneCellAnchor><xdr:from><xdr:col>0</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{}</xdr:row>\
             <xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx=\"{PICTURE_WIDTH}\" cy=\"{height}\"/><xdr:pic>\
             <xdr:nvPicPr><xdr:cNvPr id=\"{}\" name=\"Picture {n}\" descr=\"{about}\"/><xdr:cNvPicPr>\
             <a:picLocks noChangeAspect=\"1\"/></xdr:cNvPicPr></xdr:nvPicPr><xdr:blipFill><a:blip r:embed=\"rId{n}\"/>\
             <a:stretch><a:fillRect/></a:stretch></xdr:blipFill><xdr:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/>\
             <a:ext cx=\"{PICTURE_WIDTH}\" cy=\"{height}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>\
             </xdr:spPr></xdr:pic><xdr:clientData/></xdr:oneCellAnchor>",
            start - 1,
            n + 1
        );
    }
    out + "</xdr:wsDr>"
}

/// The sheet with the metadata record as one text.
fn meta_sheet(meta: &str) -> Result<String, &'static str> {
    let mut cell = String::new();
    text_cell(&mut cell, "A", 1, 0, meta).map_err(|_| "a metadata record that is too long")?;
    Ok(format!("{XML}<worksheet xmlns=\"{MAIN}\"><sheetData><row r=\"1\">{cell}</row></sheetData></worksheet>"))
}

/// A text in the cell itself, which no program takes for a formula.
fn text_cell(out: &mut String, column: &str, row: usize, style: usize, text: &str) -> Result<(), &'static str> {
    if text.encode_utf16().count() > MAX_TEXT {
        return Err("a text that is too long");
    }
    if !text.is_empty() {
        let _ = write!(
            out,
            "<c r=\"{column}{row}\" s=\"{style}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
            escaped(text)
        );
    }
    Ok(())
}

/// `text` for XML. Characters that XML cannot hold, or would change, are written as `_x000D_`, as the
/// format has it, and the `_` of a text that would look like that, as it is or with what follows it, is
/// written so too.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '_' if is_escape(&text[i..]) => out.push_str("_x005F_"),
            c if is_escaped(c) => {
                let _ = write!(out, "_x{:04X}_", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}

fn is_escaped(c: char) -> bool {
    matches!(c, '\0'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
}

/// Whether `text` starts with `_x000D_`, or with `_x000D` and a character whose own escape starts with `_`.
fn is_escape(text: &str) -> bool {
    let Some((head, tail)) = text.split_at_checked(6) else { return false };
    let hex = head.strip_prefix("_x").is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()));
    hex && tail.starts_with(|c| c == '_' || is_escaped(c))
}

/// `A` for 0, `Z` for 25, `AA` for 26.
fn column_name(index: usize) -> String {
    let mut letters = Vec::new();
    let mut n = index + 1;
    while n > 0 {
        letters.push(char::from(b'A' + u8::try_from((n - 1) % 26).unwrap_or_default()));
        n = (n - 1) / 26;
    }
    letters.iter().rev().collect()
}

fn content_types(sheets: usize, drawings: usize) -> String {
    let images = if drawings > 0 { "<Default Extension=\"png\" ContentType=\"image/png\"/>" } else { "" };
    let mut out = format!(
        "{XML}<Types xmlns=\"{PACKAGE}/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>{images}\
         <Override PartName=\"/xl/workbook.xml\" ContentType=\"{CONTENT}.sheet.main+xml\"/>\
         <Override PartName=\"/xl/styles.xml\" ContentType=\"{CONTENT}.styles+xml\"/>"
    );
    for n in 1..=sheets {
        let _ =
            write!(out, "<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"{CONTENT}.worksheet+xml\"/>");
    }
    for n in 1..=drawings {
        let _ = write!(
            out,
            "<Override PartName=\"/xl/drawings/drawing{n}.xml\" \
             ContentType=\"application/vnd.openxmlformats-officedocument.drawing+xml\"/>"
        );
    }
    out + "</Types>"
}

/// Relations `rId1` and so on, each with its type and target.
fn relations(targets: &[(&str, String)]) -> String {
    let mut out = format!("{XML}<Relationships xmlns=\"{PACKAGE}/relationships\">");
    for (n, (kind, target)) in (1_usize..).zip(targets) {
        let _ = write!(out, "<Relationship Id=\"rId{n}\" Type=\"{RELATIONSHIPS}/{kind}\" Target=\"{target}\"/>");
    }
    out + "</Relationships>"
}

fn workbook_relations(sheets: usize) -> String {
    let mut targets: Vec<(&str, String)> =
        (1..=sheets).map(|n| ("worksheet", format!("worksheets/sheet{n}.xml"))).collect();
    targets.push(("styles", "styles.xml".to_owned()));
    relations(&targets)
}

fn workbook_part(names: &[String]) -> String {
    let mut sheets = String::new();
    for (n, name) in (1_usize..).zip(names) {
        let _ = write!(sheets, "<sheet name=\"{name}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>");
    }
    format!("{XML}<workbook xmlns=\"{MAIN}\" xmlns:r=\"{RELATIONSHIPS}\"><sheets>{sheets}</sheets></workbook>")
}

/// Style 0 is plain, 1 the header's, and from 2 on one for each number of decimals.
fn styles(decimals: &[usize]) -> String {
    let (mut formats, mut cells) = (String::new(), String::new());
    for (id, d) in (164_usize..).zip(decimals) {
        let code = if *d == 0 { "0".to_owned() } else { format!("0.{}", "0".repeat(*d)) };
        let _ = write!(formats, "<numFmt numFmtId=\"{id}\" formatCode=\"{code}\"/>");
        let _ = write!(
            cells,
            "<xf numFmtId=\"{id}\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\"/>"
        );
    }
    if !decimals.is_empty() {
        formats = format!("<numFmts count=\"{}\">{formats}</numFmts>", decimals.len());
    }
    format!(
        "{XML}<styleSheet xmlns=\"{MAIN}\">{formats}\
         <fonts count=\"2\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font>\
         <font><b/><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts>\
         <fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill>\
         <fill><patternFill patternType=\"gray125\"/></fill></fills>\
         <borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>\
         <cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>\
         <cellXfs count=\"{}\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>\
         <xf numFmtId=\"0\" fontId=\"1\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyFont=\"1\"/>{cells}</cellXfs>\
         <cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>",
        decimals.len() + 2
    )
}

/// A ZIP archive of `parts` in their order: not compressed, every time 1980-01-01 00:00, no extra fields
/// and no comments. The names are ASCII.
fn zip(parts: &[(String, Vec<u8>)]) -> Result<Vec<u8>, &'static str> {
    let size = |n: usize| u32::try_from(n).map_err(|_| "a workbook of more than 4 GiB");
    let short = |n: usize| u16::try_from(n).map_err(|_| "too many tables");
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    for (name, part) in parts {
        let offset = size(out.len())?;
        // Version 1.0, no flags, stored, 00:00, 1980-01-01.
        let mut entry: Vec<u8> = [10_u16, 0, 0, 0, 0x21].iter().flat_map(|v| v.to_le_bytes()).collect();
        for v in [crc32(part), size(part.len())?, size(part.len())?] {
            entry.extend(v.to_le_bytes());
        }
        entry.extend(short(name.len())?.to_le_bytes());
        entry.extend([0; 2]);
        out.extend(b"PK\x03\x04");
        out.extend(&entry);
        out.extend(name.as_bytes());
        out.extend(part);
        directory.extend(b"PK\x01\x02");
        directory.extend(10_u16.to_le_bytes());
        directory.extend(&entry);
        // No comment, the first disk, no attributes.
        directory.extend([0; 10]);
        directory.extend(offset.to_le_bytes());
        directory.extend(name.as_bytes());
    }
    let (entries, start, length) = (short(parts.len())?.to_le_bytes(), size(out.len())?, size(directory.len())?);
    out.extend(directory);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([entries, entries].concat());
    out.extend(length.to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0; 2]);
    Ok(out)
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, &b| {
        (0..8).fold(crc ^ u32::from(b), |c, _| if c & 1 == 1 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 })
    })
}

fn bytes(request: &XlsxRequest<'_>) -> Result<Vec<u8>, SheetExportError> {
    // Programs refuse a workbook with another ending.
    ExportName::ending(request.name, ".xlsx")?;
    workbook(request.report, request.si, request.pictures)
}

/// A dry run: the receipt that the export would give. Nothing is created or changed.
pub fn check(
    request: &XlsxRequest<'_>,
    sink: &ExportSink<'_>,
    principal: Principal,
) -> Result<ExportReceipt, SheetExportError> {
    Ok(sink.check(principal, request.root, request.name, &bytes(request)?, request.overwrite)?)
}

/// Writes the workbook under a temporary name. Dropping the result removes it.
pub fn prepare(
    request: &XlsxRequest<'_>,
    sink: &ExportSink<'_>,
    principal: Principal,
) -> Result<PreparedXlsx, SheetExportError> {
    let file = sink.prepare(principal, request.root, request.name, &bytes(request)?, request.overwrite)?;
    Ok(PreparedXlsx { report: request.report.digest, overwrite: request.overwrite, file })
}

/// An export that is complete but for the name of its file.
#[derive(Debug)]
pub struct PreparedXlsx {
    report: Digest,
    overwrite: bool,
    file: PreparedFile,
}

impl PreparedXlsx {
    pub const fn receipt(&self) -> &ExportReceipt {
        self.file.receipt()
    }

    /// The one journal event of the export.
    pub fn event(&self) -> CValue {
        event(EXPORT_SPREADSHEET, RENDERER, &self.report, self.overwrite, std::slice::from_ref(self.receipt()))
    }

    /// Moves the file to its name. After an error that name is as it was.
    pub fn place(self) -> Result<ExportReceipt, SheetExportError> {
        Ok(self.file.place()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sheet::cell::HeaderCell;

    #[test]
    fn direct_render_rejects_malformed_rows_and_numeric_payloads() {
        for row in [
            vec![],
            vec![Cell::Empty, Cell::Empty],
            vec![Cell::Number { canonical: "12.30".into(), decimals: 1 }],
            vec![Cell::Number { canonical: "<invalid/>".into(), decimals: 0 }],
        ] {
            let table = SheetTable {
                name: "table_01".into(),
                block: "bad".into(),
                header: vec![HeaderCell { text: SafeText::new("Value"), unit: None }],
                rows: vec![row],
            };
            assert!(matches!(
                render(&[table], "{}"),
                Err(SheetError::UnsupportedBlock { block: Some(id), .. }) if id == "bad"
            ));
        }
    }
}
