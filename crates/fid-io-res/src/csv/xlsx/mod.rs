//! Bounded, non-executing SpreadsheetML reader (IO.RES.CSV.XLSX).
mod package;
use fid_io_reg::{
    BoundedSource, Budget, DetectError, Direction, FormatDescriptor, FormatId, Matcher, Origin, Phase, Position,
    Registry, Signature, VersionRange,
};
use fid_xml::{Element, EventKind, XmlReader, XmlText};
pub use package::Package;
use std::collections::{BTreeMap, BTreeSet};
pub const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
pub const ID: &str = "xlsx-workbook";
const BAD: Error = Error::Malformed;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Unknown,
    Container,
    Limit,
    Malformed,
    Strict,
    Xml(&'static str),
}
impl Error {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unknown => "format_unknown",
            Self::Container => "xlsx_container_invalid",
            Self::Limit => "limit_exceeded",
            Self::Malformed => "malformed",
            Self::Strict => "xlsx_strict_unsupported",
            Self::Xml(s) => s,
        }
    }
}
pub type Result<T> = std::result::Result<T, Error>;
pub fn register(reg: &mut Registry) -> std::result::Result<(), DetectError> {
    reg.register(FormatDescriptor::new(
        FormatId::new(ID).map_err(|_| DetectError::Unknown)?,
        VersionRange::new("1", "*")?,
        vec![Signature::new(0, Matcher::Bytes(b"PK\x03\x04".to_vec()), 1)?],
        vec!["xlsx".into(), "xlsm".into()],
        fid_canon::CValue::Obj(BTreeMap::new()),
        Phase::new(1).ok_or(DetectError::Unknown)?,
        Origin::FirstParty,
        Direction::Import,
    )?)
}
/// One-based (row, column). Never allocate a dense grid from a dimension.
pub type Address = (u32, u32);
pub fn address(s: &str) -> Result<Address> {
    let i = s.find(|c: char| !c.is_ascii_uppercase()).ok_or(BAD)?;
    if !(1..=3).contains(&i) || s.len() > 10 {
        return Err(BAD);
    }
    let (col, row) = s.split_at(i);
    let col = col.bytes().fold(0, |n, b| 26 * n + u32::from(b - b'A' + 1));
    let row = row.parse::<u32>().map_err(|_| BAD)?;
    if row == 0 || row > 1048576 || col > 16384 || a1((row, col)) != s {
        return Err(BAD);
    }
    Ok((row, col))
}
pub fn a1((row, mut col): Address) -> String {
    let mut s = row.to_string();
    while col > 0 {
        col -= 1;
        s.insert(0, char::from(b'A' + (col % 26) as u8));
        col /= 26
    }
    s
}
pub fn range(s: &str) -> Result<(Address, Address)> {
    let (a, b) = s.split_once(':').unwrap_or((s, s));
    let (a, b) = (address(a)?, address(b)?);
    if a.0 > b.0 || a.1 > b.1 {
        return Err(BAD);
    }
    Ok((a, b))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Number,
    Str,
    Boolean,
    Error,
    Formula,
}
#[derive(Clone, Debug)]
pub struct Cell {
    pub kind: Kind,
    /// Text of the formula itself for a formula cell. All strings are untrusted.
    pub text: XmlText,
    pub cached: Option<XmlText>,
    pub style: Option<u32>,
    pub format: Option<XmlText>,
    /// Exact span for replacing this cell only, preserving its start-tag attributes.
    pub span: std::ops::Range<usize>,
    pub start: Element,
}
impl Cell {
    /// Whether the cell holds a number that is shown as a date or a time.
    pub fn is_date(&self) -> bool {
        matches!(self.kind, Kind::Number | Kind::Formula)
            && self.format.as_ref().is_some_and(|f| shows_a_date(f.raw()))
            && self.value().is_ok_and(|v| v.trim().parse::<f64>().is_ok())
    }
    /// What the sheet shows beside the number of this cell.
    pub fn shows_more(&self) -> Option<String> {
        let number = matches!(self.kind, Kind::Number | Kind::Formula);
        self.format.as_ref().filter(|_| number).and_then(|f| shows_more(f.raw()))
    }
    pub fn value(&self) -> std::result::Result<&str, &'static str> {
        if self.kind == Kind::Formula {
            self.cached.as_ref().map(XmlText::raw).ok_or("no_cached_value")
        } else {
            Ok(self.text.raw())
        }
    }
}
/// What a format with a percent sign of its own does. A quoted one is only a text.
pub(in crate::csv) const PERCENT: &str = "% as 100 times the number";
/// What a number format puts beside the number and a reader of the sheet sees: a percent sign, which also makes the
/// number 100 times as large, a comma that makes it 1000 times smaller, or a text such as a unit.
fn shows_more(format: &str) -> Option<String> {
    let (mut quoted, mut seen, mut percent, mut scaled) = (false, String::new(), false, false);
    let mut chars = format.chars();
    // Only the part for positive numbers.
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => break,
            '\\' if !quoted => seen.extend(chars.next()),
            '%' if !quoted => percent = true,
            // `[$in]` and `[$€-407]` are texts, `[Red]` and `[>5]` are none.
            '[' if !quoted => {
                let inside: String = chars.by_ref().take_while(|c| *c != ']').collect();
                if let Some(text) = inside.strip_prefix('$') {
                    seen.push_str(text.split('-').next().unwrap_or_default());
                }
            }
            '0' | '#' | '?' if !quoted => scaled = false,
            ',' if !quoted => scaled = true,
            _ if quoted => seen.push(c),
            _ => {}
        }
    }
    let seen = seen.trim().to_owned();
    match (percent, seen.is_empty()) {
        _ if scaled => Some("a comma for thousands left out".to_owned()),
        (true, _) => Some(PERCENT.to_owned()),
        (false, false) => Some(seen),
        (false, true) => None,
    }
}
/// The number of a cell as a spreadsheet shows it: with at most 15 significant digits. A workbook stores the binary
/// number, so that a typed 9.95 stands in the file as 9.949999999999999. `None` if it needs no change.
pub(super) fn shown_number(stored: &str) -> Option<String> {
    let text = stored.trim();
    let mantissa = text.split(['e', 'E']).next().unwrap_or_default();
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    if digits.trim_start_matches('0').trim_end_matches('0').len() <= 15 {
        return None;
    }
    let value = text.parse::<f64>().ok().filter(|v| v.is_finite())?;
    // A whole number with so many digits is the number of a part and no measured value.
    if value.fract() == 0.0 && value.abs() >= 1e15 {
        return None;
    }
    let rounded = format!("{value:.14e}");
    let (mantissa, exponent) = rounded.split_once('e')?;
    let exponent = exponent.parse::<i32>().ok()?;
    let (sign, mantissa) = mantissa.strip_prefix('-').map_or(("", mantissa), |m| ("-", m));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    if !(-30..=30).contains(&exponent) {
        let (first, rest) = digits.split_at(1);
        let point = if rest.is_empty() { "" } else { "." };
        return Some(format!("{sign}{first}{point}{rest}e{exponent}"));
    }
    let whole = usize::try_from(exponent.saturating_add(1)).unwrap_or(0);
    Some(if exponent < 0 {
        format!("{sign}0.{}{digits}", "0".repeat(usize::try_from(-exponent - 1).unwrap_or(0)))
    } else if digits.len() <= whole {
        format!("{sign}{digits}{}", "0".repeat(whole - digits.len()))
    } else {
        let (whole, rest) = digits.split_at(whole);
        format!("{sign}{whole}.{rest}")
    })
}
/// Whether a number format has a part of a date or a time in it, outside of quoted text.
fn shows_a_date(format: &str) -> bool {
    // `General` is no format of its own, and `E+` is an exponent; `e` alone is the year of some languages.
    let format = format.to_ascii_lowercase().replace("general", "").replace("e+", "").replace("e-", "");
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => while chars.next().is_some_and(|c| c != '"') {},
            // The character behind is text, or its width is left free.
            '\\' | '_' | '*' => drop(chars.next()),
            '[' => {
                let inside: String = chars.by_ref().take_while(|c| *c != ']').collect();
                let elapsed =
                    !inside.is_empty() && inside.chars().all(|c| matches!(c.to_ascii_lowercase(), 'h' | 'm' | 's'));
                if elapsed {
                    return true;
                }
            }
            'y' | 'd' | 'h' | 'm' | 's' | 'e' => return true,
            _ => {}
        }
    }
    false
}
#[derive(Debug)]
pub struct Sheet {
    pub name: XmlText,
    pub part: String,
    pub used: Option<(Address, Address)>,
    pub merged: Vec<(Address, Address)>,
    pub cells: BTreeMap<Address, Cell>,
    /// The sheet itself, or some of its rows and columns, are not shown. A filter hides rows too.
    pub hidden: bool,
    pub hidden_rows: BTreeSet<u32>,
    pub hidden_columns: Vec<(u32, u32)>,
}
impl Sheet {
    pub fn table(&self) -> BTreeMap<u32, BTreeMap<u32, &Cell>> {
        let mut rows: BTreeMap<u32, BTreeMap<u32, &Cell>> = BTreeMap::new();
        for (&(row, col), c) in &self.cells {
            if c.kind == Kind::Formula || !c.text.is_empty() {
                rows.entry(row).or_default().insert(col, c);
            }
        }
        rows
    }
    pub fn position(&self, pos: Address) -> String {
        format!("{}!{}", self.name.to_untrusted().as_display(), a1(pos))
    }
}
#[derive(Debug, Default)]
pub struct Workbook {
    pub sheets: Vec<Sheet>,
    pub defined_names: Vec<(XmlText, XmlText)>,
    pub macros_present: bool,
    pub external_links: Vec<XmlText>,
    pub embedded_objects: usize,
}
fn attr<'a>(e: &'a Element, key: &str) -> Option<&'a str> {
    e.attrs.iter().find(|a| a.name.local == key).map(|a| a.value.raw())
}
fn req<'a>(e: &'a Element, key: &str) -> Result<&'a str> {
    attr(e, key).ok_or(BAD)
}
fn events(
    pkg: &Package<'_>,
    path: &str,
    mut budget: Budget,
    root: &str,
    mut on: impl FnMut(EventKind, &str) -> Result<()>,
) -> Result<Budget> {
    let input = pkg.xml(path, &mut budget)?;
    let mut reader = XmlReader::new(BoundedSource::new(&input[..], budget));
    let mut stack: Vec<String> = Vec::new();
    let ns = if path.ends_with(".rels") { REL } else { NS };
    while let Some(ev) = reader.next_event().map_err(|e| Error::Xml(e.code()))? {
        let parent = stack.last().map_or("", String::as_str);
        match &ev.kind {
            EventKind::Start(e) => {
                if e.name.ns.as_deref().is_some_and(|s| s.starts_with("http://purl.oclc.org/ooxml/")) {
                    return Err(Error::Strict);
                }
                if stack.is_empty() && (e.name.ns.as_deref() != Some(ns) || e.name.local != root) {
                    return Err(BAD);
                }
                if e.name.ns.as_deref() == Some(ns) {
                    reader.charge_retained(&ev).map_err(|_| Error::Limit)?;
                    let name = e.name.local.clone();
                    on(ev.kind, parent)?;
                    stack.push(name)
                } else {
                    stack.push(String::new())
                }
            }
            EventKind::End { name, .. } => {
                if name.ns.as_deref() == Some(ns) {
                    on(ev.kind, parent)?;
                }
                stack.pop();
            }
            _ => on(ev.kind, parent)?,
        }
    }
    Ok(reader.into_source().into_parts().1)
}
fn read_styles(pkg: &Package<'_>, budget: Budget) -> Result<(Vec<Option<XmlText>>, Budget)> {
    if !pkg.has("xl/styles.xml") {
        return Ok((vec![], budget));
    }
    let mut formats = BTreeMap::from([("1".to_owned(), XmlText::new("0")), ("2".to_owned(), XmlText::new("0.00"))]);
    formats.extend([("9".to_owned(), XmlText::new("0%")), ("10".to_owned(), XmlText::new("0.00%"))]);
    // The numbers of the built-in formats of dates and times, those of some languages among them. The file does
    // not say how they look.
    for id in (14..=17).chain(27..=31).chain([36]).chain(50..=58) {
        formats.insert(id.to_string(), XmlText::new("yyyy-mm-dd"));
    }
    for id in (18..=22).chain(32..=35).chain(45..=47) {
        formats.insert(id.to_string(), XmlText::new("h:mm:ss"));
    }
    let mut styles = vec![];
    let b = events(pkg, "xl/styles.xml", budget, "styleSheet", |ev, p| {
        if let EventKind::Start(e) = ev {
            match (p, e.name.local.as_str()) {
                ("numFmts", "numFmt") => {
                    let code = req(&e, "formatCode")?;
                    if code.len() > 256 {
                        return Err(Error::Limit);
                    }
                    formats.insert(req(&e, "numFmtId")?.into(), XmlText::new(code));
                }
                ("cellXfs", "xf") => {
                    if styles.len() >= 65536 {
                        return Err(Error::Limit);
                    }
                    styles.push(attr(&e, "numFmtId").and_then(|id| formats.get(id)).cloned());
                }
                _ => {}
            }
        }
        Ok(())
    })?;
    Ok((styles, b))
}
pub fn read(data: &[u8], budget: Budget) -> Result<Workbook> {
    selected(data, budget, None)
}
/// Preflight the complete archive, but only materialise the requested worksheet.
pub(super) fn selected(data: &[u8], mut budget: Budget, selected: Option<&str>) -> Result<Workbook> {
    budget.charge_bytes(data.len() as u64).map_err(|_| Error::Limit)?;
    let pkg = Package::open(data)?;
    let mut book = Workbook::default();
    let mut rels = BTreeMap::new();
    for name in pkg.names() {
        if name.to_ascii_lowercase().ends_with("/vbaproject.bin") {
            book.macros_present = true
        }
        if name.starts_with("xl/embeddings/") && !name.ends_with('/') {
            book.embedded_objects += 1;
        }
        if name.ends_with(".rels") {
            budget = events(&pkg, name, budget, "Relationships", |ev, _| {
                if let EventKind::Start(e) = ev {
                    if e.name.local == "Relationship" {
                        let target = req(&e, "Target")?;
                        if attr(&e, "TargetMode") == Some("External") {
                            book.external_links.push(XmlText::new(target))
                        } else if name == "xl/_rels/workbook.xml.rels" && req(&e, "Type")?.ends_with("/worksheet") {
                            let part = target.strip_prefix('/').map_or_else(|| format!("xl/{target}"), str::to_owned);
                            if !part.starts_with("xl/worksheets/")
                                || part.len() > 1024
                                || rels.insert(req(&e, "Id")?.to_string(), part).is_some()
                            {
                                return Err(BAD);
                            }
                        }
                    }
                }
                Ok(())
            })?;
        }
    }
    let mut defined = None;
    let mut content = String::new();
    let mut names = BTreeSet::new();
    budget = events(&pkg, "xl/workbook.xml", budget, "workbook", |ev, p| {
        match ev {
            EventKind::Start(e) if e.name.local == "sheet" => {
                if book.sheets.len() >= 64 {
                    return Err(Error::Limit);
                }
                let name = req(&e, "name")?;
                if name.len() > 128 || !names.insert(name.to_lowercase()) {
                    return Err(BAD);
                }
                let part = rels.remove(req(&e, "id")?).ok_or(BAD)?;
                book.sheets.push(Sheet {
                    name: XmlText::new(name),
                    part,
                    used: None,
                    merged: vec![],
                    cells: BTreeMap::new(),
                    hidden: attr(&e, "state").is_some_and(|s| s != "visible"),
                    hidden_rows: BTreeSet::new(),
                    hidden_columns: Vec::new(),
                });
            }
            EventKind::Start(e) if e.name.local == "definedName" => {
                defined = Some(XmlText::new(req(&e, "name")?));
                content.clear()
            }
            EventKind::Text(t) | EventKind::CData(t) if p == "definedName" => content.push_str(t.raw()),
            EventKind::End { name, .. } if name.local == "definedName" => {
                book.defined_names.push((defined.take().ok_or(BAD)?, XmlText::new(&content)))
            }
            _ => {}
        }
        Ok(())
    })?;
    if book.sheets.is_empty() {
        return Err(BAD);
    }
    let (styles, mut budget) = read_styles(&pkg, budget)?;
    let mut strings = vec![];
    if pkg.has("xl/sharedStrings.xml") {
        budget = events(&pkg, "xl/sharedStrings.xml", budget, "sst", |ev, p| {
            match ev {
                EventKind::Start(e) if e.name.local == "si" => content.clear(),
                EventKind::Text(t) | EventKind::CData(t) if p == "t" => content.push_str(t.raw()),
                EventKind::End { name, .. } if name.local == "si" => {
                    if strings.len() >= 200000 || content.len() > 131072 {
                        return Err(Error::Limit);
                    }
                    strings.push(XmlText::new(&content))
                }
                _ => {}
            }
            Ok(())
        })?;
    }
    let mut count = 0;
    let mut retained = 0;
    let mut parts = BTreeSet::new();
    for sheet in &mut book.sheets {
        if !parts.insert(sheet.part.clone()) {
            return Err(BAD);
        }
        if selected.is_some_and(|name| sheet.name.raw() != name) {
            continue;
        }
        let mut cell = None;
        let mut formula = None;
        let mut value = None;
        budget = events(&pkg, &sheet.part, budget, "worksheet", |ev, p| {
            match ev {
                EventKind::Start(e) => match e.name.local.as_str() {
                    "dimension" => sheet.used = Some(range(req(&e, "ref")?)?),
                    "row" if attr(&e, "hidden").is_some_and(|v| matches!(v, "1" | "true")) => {
                        let row = req(&e, "r")?.parse::<u32>().map_err(|_| BAD)?;
                        if sheet.hidden_rows.len() < 200_000 {
                            sheet.hidden_rows.insert(row);
                        }
                    }
                    "col" if p == "cols" && attr(&e, "hidden").is_some_and(|v| matches!(v, "1" | "true")) => {
                        let number = |key| req(&e, key)?.parse::<u32>().map_err(|_| BAD);
                        if sheet.hidden_columns.len() < 16_384 {
                            sheet.hidden_columns.push((number("min")?, number("max")?));
                        }
                    }
                    "mergeCell" => sheet.merged.push(range(req(&e, "ref")?)?),
                    "c" => {
                        count += 1;
                        if count > 200000 {
                            return Err(Error::Limit);
                        }
                        if p != "row" || cell.replace(e).is_some() {
                            return Err(BAD);
                        }
                        value = None;
                        formula = None;
                    }
                    "f" if p == "c" => formula = Some(String::new()),
                    "v" if p == "c" => value = Some(String::new()),
                    "t" if cell.is_some() => {
                        value.get_or_insert_with(String::new);
                    }
                    _ => {}
                },
                EventKind::Text(t) | EventKind::CData(t) if cell.is_some() => {
                    if let Some(s) = match p {
                        "f" => formula.as_mut(),
                        "t" | "v" => value.as_mut(),
                        _ => None,
                    } {
                        s.push_str(t.raw());
                        if s.len() > 131072 {
                            return Err(Error::Limit);
                        }
                    }
                }
                EventKind::End { name, element } if name.local == "c" => {
                    let start = cell.take().ok_or(BAD)?;
                    let pos = address(req(&start, "r")?)?;
                    let style = attr(&start, "s").map(str::parse::<u32>).transpose().map_err(|_| BAD)?;
                    let format = style.and_then(|i| styles.get(i as usize)).cloned().flatten();
                    let mut raw = value.as_deref();
                    let kind = match attr(&start, "t").unwrap_or("n") {
                        "s" => {
                            let i = raw.ok_or(BAD)?.parse::<usize>().map_err(|_| BAD)?;
                            raw = Some(strings.get(i).ok_or(BAD)?.raw());
                            Kind::Str
                        }
                        "inlineStr" | "str" | "d" => Kind::Str,
                        "n" => Kind::Number,
                        "b" => Kind::Boolean,
                        "e" => Kind::Error,
                        _ => return Err(BAD),
                    };
                    retained += raw.map_or(0, str::len)
                        + formula.as_ref().map_or(0, String::len)
                        + format.as_ref().map_or(0, XmlText::len);
                    if retained > 256 << 20 {
                        return Err(Error::Limit);
                    }
                    let (kind, text, cached) = if let Some(f) = &formula {
                        (Kind::Formula, XmlText::new(f), raw.map(XmlText::new))
                    } else {
                        (kind, XmlText::new(raw.unwrap_or("")), None)
                    };
                    let span = element.start as usize..element.end as usize;
                    if sheet.cells.insert(pos, Cell { kind, text, cached, span, style, format, start }).is_some() {
                        return Err(BAD);
                    }
                }
                _ => {}
            }
            Ok(())
        })?;
    }
    budget.charge_alloc(retained as u64, Position::byte(0)).map_err(|_| Error::Limit)?;
    Ok(book)
}
