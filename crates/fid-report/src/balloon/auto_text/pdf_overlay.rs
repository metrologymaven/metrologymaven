//! Draws something over the pages of a PDF without changing a byte of it: the new objects are appended
//! as an incremental update (ISO 32000-1, 7.5.6), so that the drawing in the file stays the one that was
//! imported. The same input gives the same bytes.

use super::model::AutoTextError;
use super::pdf_extract::{
    collect_pages, content_end, parse_pdf_val, skip_pdf_ws, PageInfo, PdfDoc, PdfVal, SheetMapper, XrefKind,
    MAX_OBJECT_NUMBER,
};
use fid_canon::digest_bytes;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Most pages above a page in the page tree.
const MAX_PARENTS: usize = 64;

/// What to draw over one page.
pub struct PageDrawing {
    /// Index of the page, from 0.
    pub page: u32,
    /// Width and height of the sheet that the content is made for, in 0.01 mm. The page has to be as large.
    pub size: (i64, i64),
    /// PDF operators in the coordinates of the sheet: 0.01 mm, from the upper left corner of the page
    /// as it is seen, y downwards. Text has to be turned over in y by its own matrix.
    pub content: Vec<u8>,
}

/// Objects that the drawings of all pages use, such as a font.
pub struct SharedObjects {
    /// Bodies of the objects, which get numbers one after the other.
    pub objects: Vec<Vec<u8>>,
    /// The resource dictionary of the drawings.
    pub resources: Vec<u8>,
}

fn malformed(detail: &str) -> AutoTextError {
    AutoTextError::PdfMalformed { at: 0, detail: detail.into() }
}

/// `source` with `drawings` over its pages. `shared` gets the number of the first shared object.
pub fn overlay_pages(
    source: &[u8],
    drawings: &[PageDrawing],
    shared: impl FnOnce(u32) -> SharedObjects,
) -> Result<Vec<u8>, AutoTextError> {
    let doc = PdfDoc::parse(source)?;
    let pages = collect_pages(&doc, doc.page_tree()?)?;
    let distinct: BTreeSet<u32> = drawings.iter().map(|d| d.page).collect();
    if distinct.len() != drawings.len() {
        return Err(malformed("two drawings for one page"));
    }

    let mut out = Update { bytes: source.to_vec(), next: doc.first_free(), entries: BTreeMap::new() };
    out.bytes.push(b'\n');
    let first = out.next;
    let shared = shared(first);
    for body in &shared.objects {
        out.add(body)?;
    }
    for drawing in drawings {
        let page = pages.get(drawing.page as usize).ok_or(AutoTextError::NotFound("page_index"))?;
        if out.entries.contains_key(&page.object) {
            return Err(malformed("two pages are one object"));
        }
        let over = out.add(&form(page, drawing, &shared.resources)?)?;
        draw_over(&doc, page, over, &mut out)?;
    }
    out.finish(&doc)
}

/// The drawing as a form, whose space is the sheet.
fn form(page: &PageInfo, drawing: &PageDrawing, resources: &[u8]) -> Result<Vec<u8>, AutoTextError> {
    let sheet = SheetMapper::of_page(page)?;
    let (w, h) = drawing.size;
    // Both are rounded.
    if w.abs_diff(sheet.sheet_w_cmm) > 1 || h.abs_diff(sheet.sheet_h_cmm) > 1 {
        return Err(malformed("the page is not as large as its sheet"));
    }
    let head = format!(
        "<< /Type /XObject /Subtype /Form /BBox [0 0 {} {}] /Length {} /Resources ",
        sheet.sheet_w_cmm,
        sheet.sheet_h_cmm,
        drawing.content.len()
    );
    let mut body = head.into_bytes();
    body.extend_from_slice(resources);
    body.extend_from_slice(b" >>\nstream\n");
    body.extend_from_slice(&drawing.content);
    body.extend_from_slice(b"\nendstream");
    Ok(body)
}

/// Writes the page again, with the form `over` after its own content.
fn draw_over(doc: &PdfDoc<'_>, page: &PageInfo, over: u32, out: &mut Update) -> Result<(), AutoTextError> {
    let raw = doc.raw_object(page.object)?;
    let dict = Entries::of(&raw)?;

    let resources = match inherited(doc, &raw, "Resources")? {
        Some(r) => r,
        None => b"<< >>".to_vec(),
    };
    let parts = Entries::of(&resources)?;
    let forms = match parts.value("XObject") {
        Some(v) => present(follow(doc, v)?)?,
        None => None,
    };
    let forms = forms.unwrap_or_else(|| b"<< >>".to_vec());
    let known = Entries::of(&forms)?;
    let mut name = "FidOverlay".to_string();
    let mut n = 1;
    while known.value(&name).is_some() {
        n += 1;
        name = format!("FidOverlay{n}");
    }
    let forms = known.with(&[("XObject", None)], &format!("/{name} {over} 0 R"));
    let resources = parts.with(&[("XObject", Some(&forms))], "");

    // The page's own content may leave the graphics state changed, and may restore more states than it
    // saved. Enough states are saved before it, and all restored after it. What it leaves open is closed.
    let end = content_end(doc, page)?;
    let before = out.stream("q\n".repeat(end.missing + 1).as_bytes())?;
    let matrix = SheetMapper::of_page(page)?.sheet_to_page();
    let after = format!("\n{}{}q {matrix} cm /{name} Do Q\n", end.closing, "Q\n".repeat(end.open + 1));
    let after = out.stream(after.as_bytes())?;
    let mut contents = format!("[{before} 0 R").into_bytes();
    if let Some(own) = dict.value("Contents") {
        let list = match parse_value(own)? {
            PdfVal::Ref(..) => {
                let target = follow(doc, own)?;
                if target.first() == Some(&b'[') {
                    target
                } else {
                    own.to_vec()
                }
            }
            _ => own.to_vec(),
        };
        contents.push(b' ');
        match list.strip_prefix(b"[").and_then(|l| l.strip_suffix(b"]")) {
            Some(items) => contents.extend_from_slice(items),
            None => contents.extend_from_slice(&list),
        }
    }
    contents.extend_from_slice(format!(" {after} 0 R]").as_bytes());

    let body = dict.with(&[("Contents", Some(&contents)), ("Resources", Some(&resources))], "");
    out.replace(page.object, doc.generation(page.object)?, &body)
}

/// The value of a key that a page has itself or from a node above it.
fn inherited(doc: &PdfDoc<'_>, page: &[u8], key: &str) -> Result<Option<Vec<u8>>, AutoTextError> {
    let mut node = page.to_vec();
    for _ in 0..MAX_PARENTS {
        let entries = Entries::of(&node)?;
        if let Some(v) = entries.value(key) {
            let found = present(follow(doc, v)?)?;
            if found.is_some() {
                return Ok(found);
            }
        }
        let Some(parent) = entries.value("Parent") else { return Ok(None) };
        node = follow(doc, parent)?;
    }
    Err(malformed("page tree too deep"))
}

/// A value that is `null` is the same as none.
fn present(raw: Vec<u8>) -> Result<Option<Vec<u8>>, AutoTextError> {
    Ok(if matches!(parse_value(&raw)?, PdfVal::Null) { None } else { Some(raw) })
}

fn parse_value(raw: &[u8]) -> Result<PdfVal, AutoTextError> {
    parse_pdf_val(raw, &mut 0, 0)
}

/// The text of a value, or of the object that it refers to. An object that the file does not have is `null`
/// (ISO 32000-1, 7.3.10).
fn follow(doc: &PdfDoc<'_>, raw: &[u8]) -> Result<Vec<u8>, AutoTextError> {
    let mut raw = raw.to_vec();
    for _ in 0..MAX_PARENTS {
        match parse_value(&raw)? {
            PdfVal::Ref(num, _) if !doc.has_object(num) => return Ok(b"null".to_vec()),
            PdfVal::Ref(num, _) => raw = doc.raw_object(num)?,
            _ => return Ok(raw),
        }
    }
    Err(malformed("cyclic reference"))
}

/// The entries of a dictionary as they are written in the file, so that what is not changed is copied
/// and not written anew.
struct Entries<'a> {
    list: Vec<Entry<'a>>,
    /// The place of each key in the list.
    places: BTreeMap<String, usize>,
}

/// A key as it is written, with its slash, and its value. To write the key anew would change one that is not
/// UTF-8.
struct Entry<'a> {
    key: &'a [u8],
    value: &'a [u8],
}

impl<'a> Entries<'a> {
    fn of(raw: &'a [u8]) -> Result<Entries<'a>, AutoTextError> {
        let mut pos = 0;
        skip_pdf_ws(raw, &mut pos);
        if raw.get(pos..pos + 2) != Some(b"<<") {
            return Err(malformed("expected a dictionary"));
        }
        pos += 2;
        let (mut list, mut places) = (Vec::new(), BTreeMap::new());
        loop {
            skip_pdf_ws(raw, &mut pos);
            match raw.get(pos) {
                Some(b'/') => {
                    let start = pos;
                    let PdfVal::Name(name) = parse_pdf_val(raw, &mut pos, 0)? else {
                        return Err(malformed("expected a key"));
                    };
                    let key = &raw[start..pos];
                    skip_pdf_ws(raw, &mut pos);
                    let from = pos;
                    parse_pdf_val(raw, &mut pos, 0)?;
                    // Of two entries with one key, the reader takes the last.
                    let entry = Entry { key, value: &raw[from..pos] };
                    match places.get(&name).and_then(|at: &usize| list.get_mut(*at)) {
                        Some(earlier) => *earlier = entry,
                        None => {
                            places.insert(name, list.len());
                            list.push(entry);
                        }
                    }
                }
                Some(b'>') => return Ok(Entries { list, places }),
                _ => return Err(malformed("unterminated dictionary")),
            }
        }
    }

    fn value(&self, key: &str) -> Option<&'a [u8]> {
        self.list.get(*self.places.get(key)?).map(|e| e.value)
    }

    /// The dictionary with other values for some keys (`None` leaves a key as it is), and `more` at
    /// its end. The keys of `changes` have only letters.
    fn with(&self, changes: &[(&str, Option<&[u8]>)], more: &str) -> Vec<u8> {
        let changed = |(k, v): &(&str, Option<&[u8]>)| v.and_then(|_| self.places.get(*k).copied());
        let changed: Vec<usize> = changes.iter().filter_map(changed).collect();
        let mut out = b"<<".to_vec();
        for (_, Entry { key, value }) in self.list.iter().enumerate().filter(|(i, _)| !changed.contains(i)) {
            out.push(b' ');
            out.extend_from_slice(key);
            out.push(b' ');
            out.extend_from_slice(value);
        }
        for (key, value) in changes.iter().filter_map(|(k, v)| Some((k, (*v)?))) {
            out.extend_from_slice(format!(" /{key} ").as_bytes());
            out.extend_from_slice(value);
        }
        out.push(b' ');
        out.extend_from_slice(more.as_bytes());
        out.extend_from_slice(b" >>");
        out
    }
}

/// The file with what is appended to it.
struct Update {
    bytes: Vec<u8>,
    next: u32,
    /// Offset and generation of each object of the update.
    entries: BTreeMap<u32, (usize, u16)>,
}

impl Update {
    fn add(&mut self, body: &[u8]) -> Result<u32, AutoTextError> {
        let num = self.next;
        // One number stays for the cross-reference stream.
        if num >= MAX_OBJECT_NUMBER {
            return Err(malformed("no object numbers left"));
        }
        self.next = num + 1;
        self.replace(num, 0, body)?;
        Ok(num)
    }

    fn stream(&mut self, content: &[u8]) -> Result<u32, AutoTextError> {
        let mut body = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        body.extend_from_slice(content);
        body.extend_from_slice(b"\nendstream");
        self.add(&body)
    }

    fn replace(&mut self, num: u32, generation: u16, body: &[u8]) -> Result<(), AutoTextError> {
        self.entries.insert(num, (self.bytes.len(), generation));
        self.bytes.extend_from_slice(format!("{num} {generation} obj\n").as_bytes());
        self.bytes.extend_from_slice(body);
        self.bytes.extend_from_slice(b"\nendobj\n");
        Ok(())
    }

    /// Appends the cross-reference section, of the kind that the file has.
    fn finish(mut self, doc: &PdfDoc<'_>) -> Result<Vec<u8>, AutoTextError> {
        let mut trailer = format!("/Prev {}", doc.last_xref);
        for key in ["Root", "Info"] {
            if let Some(PdfVal::Ref(num, generation)) = doc.trailer.get(key) {
                let _ = write!(trailer, " /{key} {num} {generation} R");
            }
        }
        // The first part of the ID names the document, the second this version of it.
        if let Some([PdfVal::Str(first), _]) = doc.trailer.get("ID").and_then(PdfVal::as_arr) {
            let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02X}")).collect::<String>();
            let first = hex(first);
            let version = hex(&digest_bytes(&self.bytes).0[..16]);
            let _ = write!(trailer, " /ID [<{first}> <{version}>]");
        }

        let at = self.bytes.len();
        match doc.xref_kind {
            XrefKind::Table => {
                let mut table = String::from("xref\n");
                for section in sections(&self.entries) {
                    let _ = writeln!(table, "{} {}", section[0].0, section.len());
                    for (_, (offset, generation)) in section {
                        let _ = writeln!(table, "{offset:010} {generation:05} n ");
                    }
                }
                let _ = write!(table, "trailer\n<< /Size {} {trailer} >>", self.next);
                self.bytes.extend_from_slice(table.as_bytes());
            }
            XrefKind::Stream => {
                let num = self.next;
                self.entries.insert(num, (at, 0));
                let mut rows = Vec::new();
                let mut index = String::new();
                for section in sections(&self.entries) {
                    let _ = write!(index, " {} {}", section[0].0, section.len());
                    for (_, (offset, generation)) in section {
                        rows.push(1);
                        rows.extend_from_slice(&(offset as u64).to_be_bytes());
                        rows.extend_from_slice(&generation.to_be_bytes());
                    }
                }
                let head = format!(
                    "{num} 0 obj\n<< /Type /XRef /Size {} /W [1 8 2] /Index [{}] {trailer} /Length {} >>\nstream\n",
                    u64::from(num) + 1,
                    index.trim_start(),
                    rows.len()
                );
                self.bytes.extend_from_slice(head.as_bytes());
                self.bytes.extend_from_slice(&rows);
                self.bytes.extend_from_slice(b"\nendstream\nendobj");
            }
        }
        self.bytes.extend_from_slice(format!("\nstartxref\n{at}\n%%EOF\n").as_bytes());
        Ok(self.bytes)
    }
}

type Row = (u32, (usize, u16));

/// The entries in groups of consecutive numbers.
fn sections(entries: &BTreeMap<u32, (usize, u16)>) -> Vec<Vec<Row>> {
    let mut out: Vec<Vec<Row>> = Vec::new();
    for (&num, &entry) in entries {
        match out.last_mut() {
            Some(group) if group.last().is_some_and(|(last, _)| last + 1 == num) => group.push((num, entry)),
            _ => out.push(vec![(num, entry)]),
        }
    }
    out
}
