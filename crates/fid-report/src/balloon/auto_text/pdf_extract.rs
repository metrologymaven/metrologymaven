//! Bounded pure-integer PDF content-stream extractor for `RPT.BALLOON.AUTO.TEXT`.
//!
//! Extracts visible vector text runs (`BT`/`ET`, `Tf`, `Tm`, `Td`, `TD`, `T*`, `TL`, `Tc`, `Tw`,
//! `Tz`, `Tr`, `Ts`, `Tj`, `TJ`, `'`, `"`, `q`/`Q`/`cm`), also in form XObjects, and vector callout
//! frame boxes (`m`, `l`, `c`, `v`, `y`, `re`, `h`, `S`, `s`, `f`, `F`, `B`, `b`, `n`) into top-left origin
//! integer `0.01 mm` `SheetRect` bounds.
//!
//! - Zero floating-point types or operations (RPT float rule, `i128` fixed-point micro-units).
//! - Zero `HashMap` (`BTreeMap`/`BTreeSet` only), zero `unwrap`/`expect`/`panic`.
//! - Never executes PDF actions, JavaScript, forms, or external references (`REQ-002`).
//! - Hard caps: 50,000 runs, 10 MiB text, 500,000 operators, 64 gstate depth, 16 MiB streams (`AC-3`).

use super::filter::{ascii85, ascii_hex, undo_predictor, Predictor};
use super::flate::{decompress_zlib, MAX_DECODED_STREAM_BYTES};
use super::font::{GlyphTable, PdfFont, UNKNOWN};
use super::model::{
    AutoTextError, DrawingTextMap, PageKind, SheetRect, TextRun, MAX_TEXT_BYTES_PER_SHEET, MAX_TEXT_RUNS_PER_SHEET,
};
use super::tile::SheetSegment;
use crate::balloon::sheet::SheetId;
use crate::doc::text::Untrusted;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

const MICRO: i128 = 1_000_000;
const MAX_XREF_OBJECTS: usize = 200_000;
/// Readers take no higher number for an object (ISO 32000-1, Annex C).
pub(super) const MAX_OBJECT_NUMBER: u32 = 8_388_607;
const MAX_NESTING: usize = 64;
const MAX_OPERATORS: usize = 500_000;
const MAX_GSTATE_DEPTH: usize = 64;
const MAX_FRAME_BOXES: usize = 50_000;
const MAX_SEGMENTS: usize = 300_000;
/// Most places of words kept for one page.
const MAX_WORDS: usize = 300_000;
const MAX_FORM_DEPTH: usize = 16;
/// Most bytes of content streams read for one page, a form counted each time it is drawn.
const MAX_CONTENT_BYTES: usize = 4 * MAX_DECODED_STREAM_BYTES;
/// Most bytes decoded from one file, so that no chain of small objects takes long.
const MAX_FILE_DECODED_BYTES: usize = 16 * MAX_DECODED_STREAM_BYTES;
/// Most memory for the objects read from one file, an object counted each time it is read: its length and
/// what its values and dictionaries take.
const MAX_PARSED_BYTES: usize = 16 * MAX_DECODED_STREAM_BYTES;
/// Most memory for the values of one object.
const MAX_OBJECT_BYTES: usize = 4 * MAX_DECODED_STREAM_BYTES;
const VALUE_BYTES: usize = 64;
const DICT_BYTES: usize = 640;
/// What an object counts at least towards that.
const MIN_OBJECT_BYTES: usize = 64;
/// To look for the end of a stream takes so much less time than to read an object of the same length.
const SEARCH_SHARE: usize = 64;
/// Most filters of one stream; writers use one or two.
const MAX_FILTERS: usize = 8;
/// Deflate makes no data more than this many times longer.
const MAX_INFLATION: usize = 1032;
/// Most entries of character maps, encodings and width lists of all fonts of a page.
const MAX_FONT_ENTRIES: usize = 1_000_000;
/// What a font counts at least towards that.
const MIN_FONT_ENTRIES: usize = 100;
/// Most characters shown on a page, with the spaces and the invisible ones.
const MAX_GLYPHS: usize = 1_000_000;
/// A number in `TJ` that moves back by this much, in 1/1000000 em, is more than kerning.
const TAKEN_BACK: i128 = 150_000;
/// Longest text of one run in bytes.
const MAX_RUN_BYTES: usize = 4096;

/// Full extraction result including vector path segments for display-tile rendering (`REQ-005`).
#[derive(Debug, Clone)]
pub struct ExtractedPage {
    pub map: DrawingTextMap,
    pub segments: Vec<SheetSegment>,
    /// The places of the words of each text that has more than one, by the ID of the text.
    pub words: BTreeMap<u32, Vec<SheetRect>>,
    /// Whether there are more lines or words than these.
    pub segments_cut: bool,
    pub sheet_bounds_cmm: (i64, i64),
}

/// Pure-integer fixed-point number scaled by `1_000_000`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Fix(i128);

impl Fix {
    pub(super) const ZERO: Fix = Fix(0);
    pub(super) const ONE: Fix = Fix(MICRO);

    /// `v` / 1000.
    pub(super) fn per_mille(v: i64) -> Fix {
        Fix(i128::from(v).saturating_mul(MICRO / 1000))
    }

    fn from_int(v: i64) -> Fix {
        Fix(i128::from(v).saturating_mul(MICRO))
    }

    pub(super) fn mul(self, rhs: Fix) -> Fix {
        Fix(self.0.saturating_mul(rhs.0) / MICRO)
    }

    fn add(self, rhs: Fix) -> Fix {
        Fix(self.0.saturating_add(rhs.0))
    }

    fn sub(self, rhs: Fix) -> Fix {
        Fix(self.0.saturating_sub(rhs.0))
    }

    pub(super) fn abs(self) -> Fix {
        Fix(self.0.saturating_abs())
    }

    fn decimal(self) -> String {
        let size = self.0.unsigned_abs();
        let unit = MICRO.unsigned_abs();
        format!("{}{}.{:06}", if self.0 < 0 { "-" } else { "" }, size / unit, size % unit)
    }

    /// `self` / `rhs`, or 0 if there is no quotient.
    fn over(self, rhs: Fix) -> Fix {
        Fix(self.0.saturating_mul(MICRO).checked_div(rhs.0).unwrap_or(0))
    }
}

/// 2D affine matrix `[a, b, c, d, e, f]` matching PDF row-vector convention:
/// `x' = a*x + c*y + e`, `y' = b*x + d*y + f`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mat([Fix; 6]);

impl Mat {
    const ID: Mat = Mat([Fix::ONE, Fix::ZERO, Fix::ZERO, Fix::ONE, Fix::ZERO, Fix::ZERO]);

    fn concat(self, rhs: Mat) -> Mat {
        // Row-vector multiplication: self * rhs
        let [a1, b1, c1, d1, e1, f1] = self.0;
        let [a2, b2, c2, d2, e2, f2] = rhs.0;
        Mat([
            a1.mul(a2).add(b1.mul(c2)),
            a1.mul(b2).add(b1.mul(d2)),
            c1.mul(a2).add(d1.mul(c2)),
            c1.mul(b2).add(d1.mul(d2)),
            e1.mul(a2).add(f1.mul(c2)).add(e2),
            e1.mul(b2).add(f1.mul(d2)).add(f2),
        ])
    }

    fn apply(self, x: Fix, y: Fix) -> (Fix, Fix) {
        let [a, b, c, d, e, f] = self.0;
        (a.mul(x).add(c.mul(y)).add(e), b.mul(x).add(d.mul(y)).add(f))
    }
}

/// Extracts visible text runs, frame boxes, page classification and vector segments from page
/// `page_index` (0-based) of raw PDF `bytes`.
pub fn extract_pdf_page(
    sheet: SheetId,
    bytes: &[u8],
    page_index: u32,
    include_frame_boxes: bool,
) -> Result<ExtractedPage, AutoTextError> {
    let doc = PdfDoc::parse(bytes)?;
    let mut warnings = Vec::new();
    let catalog_ref = doc
        .trailer_root
        .ok_or_else(|| AutoTextError::PdfMalformed { at: 0, detail: "missing /Root in PDF trailer".into() })?;
    let (catalog_val, _) = doc.resolve_obj(catalog_ref, 0)?;
    let catalog = catalog_val
        .as_dict()
        .ok_or_else(|| AutoTextError::PdfMalformed { at: 0, detail: "/Root is not a dictionary".into() })?;

    if catalog.contains_key("OpenAction") || catalog.contains_key("AA") {
        warnings.push("pdf_action_ignored".to_string());
    }
    if catalog.contains_key("AcroForm") {
        warnings.push("pdf_forms_ignored".to_string());
    }
    if let Some(names_val) = catalog.get("Names") {
        let names = doc.resolve_val(names_val, 0)?;
        if let Some(nd) = names.as_dict() {
            if nd.contains_key("JavaScript") {
                warnings.push("pdf_javascript_ignored".to_string());
            }
            if nd.contains_key("EmbeddedFiles") {
                warnings.push("pdf_embedded_files_ignored".to_string());
            }
        }
    }

    let pages_ref = catalog
        .get("Pages")
        .and_then(PdfVal::as_ref)
        .ok_or_else(|| AutoTextError::PdfMalformed { at: 0, detail: "missing /Pages in /Catalog".into() })?;

    let pages = collect_pages(&doc, pages_ref)?;
    let page = pages.get(page_index as usize).ok_or(AutoTextError::NotFound("page_index"))?;

    let mapper = SheetMapper::of_page(page)?;

    let combined_stream = page_content(&doc, page)?;
    let resources = Resources::new(&doc, page.resources.as_ref().map(|r| &r.members))?;
    let has_image = resources.has_image(&doc)?;
    let mut interp = StreamInterpreter::new(&doc, &mapper, resources, include_frame_boxes);
    interp.run(&combined_stream)?;
    if interp.saw_unknown_char {
        warnings.push("pdf_text_unreadable".to_string());
    }
    if interp.saw_damaged_font {
        warnings.push("pdf_font_damaged".to_string());
    }

    // Sort runs deterministically by (y0, x0, original_order) and assign 1-based sequential IDs.
    let mut raw_runs = interp.runs;
    raw_runs.sort_by(|a, b| {
        a.bbox.y0.cmp(&b.bbox.y0).then_with(|| a.bbox.x0.cmp(&b.bbox.x0)).then_with(|| a.order.cmp(&b.order))
    });
    let words = (1_u32..).zip(&mut raw_runs).map(|(id, r)| (id, std::mem::take(&mut r.words)));
    let words: BTreeMap<u32, Vec<SheetRect>> = words.filter(|(_, w)| !w.is_empty()).collect();
    let runs: Vec<TextRun> = raw_runs
        .into_iter()
        .enumerate()
        .map(|(i, r)| TextRun {
            id: (i as u32) + 1,
            text: r.text,
            bbox: r.bbox,
            font_h_cmm: r.font_h_cmm,
            angle_mdeg: r.angle_mdeg,
        })
        .collect();

    let mut frame_boxes = interp.frame_boxes;
    frame_boxes.sort();
    frame_boxes.dedup();

    let has_text = !runs.is_empty();
    let has_raster = interp.saw_image_do || (!has_text && has_image);
    let page_kind = match (has_text, has_raster) {
        (true, false) => PageKind::Vector,
        (true, true) => PageKind::Mixed,
        (false, true) => PageKind::RasterOnly,
        (false, false) => PageKind::Vector,
    };

    Ok(ExtractedPage {
        map: DrawingTextMap { sheet, page_kind, runs, frame_boxes, warnings },
        segments: interp.segments,
        words,
        segments_cut: interp.segments_cut,
        sheet_bounds_cmm: (mapper.sheet_w_cmm, mapper.sheet_h_cmm),
    })
}

/// The content streams of a page (one, or a list of them), one after the other.
fn page_content(doc: &PdfDoc<'_>, page: &PageInfo) -> Result<Vec<u8>, AutoTextError> {
    let mut combined_stream = Vec::new();
    if let Some(contents_val) = &page.contents {
        let mut stream_refs = Vec::new();
        match contents_val {
            PdfVal::Ref(num, _) => stream_refs.push(*num),
            PdfVal::Arr(arr) => {
                for item in arr {
                    if let Some(r) = item.as_ref() {
                        stream_refs.push(r);
                    }
                }
            }
            _ => {}
        }
        for sr in stream_refs {
            let decoded = doc.decode_stream(sr, 0)?;
            if combined_stream.len().saturating_add(decoded.len()) > MAX_DECODED_STREAM_BYTES {
                return Err(AutoTextError::LimitExceeded {
                    limit: "stream_bytes",
                    detail: "combined page content streams exceed 16 MiB".into(),
                });
            }
            combined_stream.extend_from_slice(&decoded);
            combined_stream.push(b'\n');
        }
    }
    Ok(combined_stream)
}

/// What the content of a page leaves behind.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct ContentEnd {
    /// How many more graphics states it restores than it saved, at the place where that is the most.
    pub(super) missing: usize,
    /// How many are open at its end if so many are saved before it.
    pub(super) open: usize,
    /// Operators that close a text, marked content and a path that is not painted.
    pub(super) closing: String,
}

/// An operator that no content has.
const END: &[u8] = b" FidEnd";

/// Reads the content of a page to its end. It is refused if what is appended to it would not be read as
/// operators, or if readers disagree on what it shows: a state that is restored but was never saved has no
/// effect in some of them, so a drawing after it would change if a state were saved before it.
pub(super) fn content_end(doc: &PdfDoc<'_>, page: &PageInfo) -> Result<ContentEnd, AutoTextError> {
    let refused = |detail: &str| Err(AutoTextError::PdfMalformed { at: 0, detail: detail.into() });
    let mut content = page_content(doc, page)?;
    content.extend_from_slice(END);
    let (mut depth, mut least, mut pos) = (0i64, 0i64, 0);
    // States that are really open; whether the first one was changed; and whether it was restored after that.
    let (mut level, mut changed, mut undone) = (0usize, false, false);
    let (mut text, mut marks, mut path, mut whole) = (false, 0usize, false, false);
    while let Some(tok) = next_cs_tok(&content, &mut pos, 0)? {
        let CsTok::Op(op) = tok else { continue };
        match op.as_str() {
            "q" => (depth, level) = (depth + 1, level + 1),
            "Q" => {
                depth -= 1;
                undone |= level == 0 && changed;
                level = level.saturating_sub(1);
            }
            "ID" => skip_inline_image(&content, &mut pos),
            "BT" => text = true,
            "ET" => text = false,
            "BMC" | "BDC" => marks += 1,
            "EMC" => marks = marks.saturating_sub(1),
            "m" | "l" | "c" | "v" | "y" | "h" | "re" => path = true,
            "n" | "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => path = false,
            "FidEnd" => whole = pos == content.len(),
            // `"` is not among them: it sets the spacing of words and letters.
            "Tj" | "TJ" | "'" | "sh" | "Do" | "BI" | "EI" | "Td" | "Tm" | "T*" | "MP" | "DP" | "BX" | "EX" => {}
            _ => changed |= level == 0,
        }
        let paints = matches!(
            op.as_str(),
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "Tj" | "TJ" | "'" | "\"" | "sh" | "Do" | "BI"
        );
        if paints && undone {
            return refused("the page restores a graphics state that it did not save, and goes on drawing");
        }
        least = least.min(depth);
    }
    if !whole {
        return refused("the content of the page ends within a string, a list or an image");
    }
    let count = |n: i64| usize::try_from(n).unwrap_or(0);
    let closing =
        format!("{}{}{}", if text { "ET\n" } else { "" }, "EMC\n".repeat(marks), if path { "n\n" } else { "" });
    Ok(ContentEnd { missing: count(-least), open: count(depth - least), closing })
}

// ------------------------------------------------------------------ coordinate mapping (integer 0.01 mm)

pub(super) struct SheetMapper {
    x0: Fix,
    y0: Fix,
    w_pt: Fix,
    h_pt: Fix,
    rotation: u16,
    user_unit: Fix,
    pub(super) sheet_w_cmm: i64,
    pub(super) sheet_h_cmm: i64,
}

impl SheetMapper {
    /// The sheet of a page: its CropBox, else its MediaBox, with Rotate and UserUnit.
    pub(super) fn of_page(page: &PageInfo) -> Result<Self, AutoTextError> {
        let box_rect = page.crop_box.or(page.media_box).ok_or_else(|| AutoTextError::PdfMalformed {
            at: 0,
            detail: "page has neither CropBox nor MediaBox".into(),
        })?;
        SheetMapper::new(box_rect, page.rotation, page.user_unit.unwrap_or(Fix::ONE))
    }

    /// The matrix from the sheet to the user space of the page, as the operands of `cm`: the inverse of
    /// [`SheetMapper::point_to_sheet_cmm`] without its rounding.
    pub(super) fn sheet_to_page(&self) -> String {
        // Points in 0.01 mm, in units of 10^-12; over an A0 sheet that is less than 10^-6 points off.
        let scale = 72 * MICRO * MICRO * MICRO / (2540 * self.user_unit.0.max(1));
        let s = |sign: i128| {
            let v = sign * scale;
            format!("{}{}.{:012}", if v < 0 { "-" } else { "" }, v.abs() / (MICRO * MICRO), v.abs() % (MICRO * MICRO))
        };
        let (x1, y1) = (self.x0.add(self.w_pt), self.y0.add(self.h_pt));
        match self.rotation {
            90 => format!("0 {} {} 0 {} {}", s(1), s(1), self.x0.decimal(), self.y0.decimal()),
            180 => format!("{} 0 0 {} {} {}", s(-1), s(1), x1.decimal(), self.y0.decimal()),
            270 => format!("0 {} {} 0 {} {}", s(-1), s(-1), x1.decimal(), y1.decimal()),
            _ => format!("{} 0 0 {} {} {}", s(1), s(-1), self.x0.decimal(), y1.decimal()),
        }
    }

    fn new(box_rect: [Fix; 4], rotation: u16, user_unit: Fix) -> Result<Self, AutoTextError> {
        let x0 = Fix(box_rect[0].0.min(box_rect[2].0));
        let x1 = Fix(box_rect[0].0.max(box_rect[2].0));
        let y0 = Fix(box_rect[1].0.min(box_rect[3].0));
        let y1 = Fix(box_rect[1].0.max(box_rect[3].0));
        let w_pt = x1.sub(x0);
        let h_pt = y1.sub(y0);
        if w_pt.0 <= 0 || h_pt.0 <= 0 || user_unit.0 <= 0 {
            return Err(AutoTextError::PdfMalformed { at: 0, detail: "non-positive page box".into() });
        }
        let rot = rotation % 360;
        let (eff_w, eff_h) = if rot == 90 || rot == 270 { (h_pt, w_pt) } else { (w_pt, h_pt) };
        let sheet_w_cmm = pt_to_cmm(eff_w.mul(user_unit));
        let sheet_h_cmm = pt_to_cmm(eff_h.mul(user_unit));
        Ok(SheetMapper { x0, y0, w_pt, h_pt, rotation: rot, user_unit, sheet_w_cmm, sheet_h_cmm })
    }

    /// Maps a PDF user-space point `(px, py)` (bottom-left origin, PDF points) to top-left origin
    /// integer `0.01 mm` sheet coordinates with single half-even rounding.
    fn point_to_sheet_cmm(&self, px: Fix, py: Fix) -> (i64, i64) {
        let rx = px.sub(self.x0);
        let ry = py.sub(self.y0);
        // /Rotate turns the page clockwise: at 90 the lower left corner of the box comes to the
        // top left corner of the sheet, at 270 the upper right corner does.
        let (sx_pt, sy_top_pt) = match self.rotation {
            90 => (ry, rx),
            180 => (self.w_pt.sub(rx), ry),
            270 => (self.h_pt.sub(ry), self.w_pt.sub(rx)),
            _ => (rx, self.h_pt.sub(ry)),
        };
        (pt_to_cmm(sx_pt.mul(self.user_unit)), pt_to_cmm(sy_top_pt.mul(self.user_unit)))
    }

    fn length_to_cmm(&self, len_pt: Fix) -> i64 {
        pt_to_cmm(len_pt.abs().mul(self.user_unit))
    }
}

/// Converts PDF points (scaled by `MICRO`) to integer `0.01 mm`: `pt * 2540 / 72`, half-even.
fn pt_to_cmm(pt: Fix) -> i64 {
    let neg = pt.0 < 0;
    let mag = pt.0.unsigned_abs();
    let num = mag.saturating_mul(2540);
    let den = (MICRO as u128) * 72;
    let q = num / den;
    let r = num % den;
    let rounded = match (2 * r).cmp(&den) {
        std::cmp::Ordering::Greater => q + 1,
        std::cmp::Ordering::Less => q,
        std::cmp::Ordering::Equal => q + (q & 1),
    };
    let val = rounded.min(i64::MAX as u128) as i64;
    if neg {
        -val
    } else {
        val
    }
}

/// Integer Euclidean norm `sqrt(x^2 + y^2)` in `Fix` micro-units via exact Newton iteration.
fn fix_hypot(x: Fix, y: Fix) -> Fix {
    let a = x.0.unsigned_abs();
    let b = y.0.unsigned_abs();
    let sum = a.saturating_mul(a).saturating_add(b.saturating_mul(b));
    Fix(isqrt_u128(sum) as i128)
}

fn isqrt_u128(n: u128) -> u128 {
    if n == 0 {
        return 0;
    }
    let mut x = 1u128 << ((128 - n.leading_zeros()).div_ceil(2));
    loop {
        let next = (x + n / x) / 2;
        if next >= x {
            return x;
        }
        x = next;
    }
}

/// atan(2^-i) in 0.000001 degrees.
const ARC_TANGENTS: [i32; 24] = [
    45_000_000, 26_565_051, 14_036_243, 7_125_016, 3_576_334, 1_789_911, 895_174, 447_614, 223_811, 111_906, 55_953,
    27_976, 13_988, 6_994, 3_497, 1_749, 874, 437, 219, 109, 55, 27, 14, 7,
];

/// The angle of `(x, y)` above the x axis in 0.001 degrees, both above 0, to about that much. The
/// vector is turned onto the axis by the angles of [`ARC_TANGENTS`] (CORDIC).
fn quadrant_angle(x: u128, y: u128) -> i32 {
    // As large as possible below 2^60, so that the shifts keep enough digits.
    let used = 128 - x.max(y).leading_zeros();
    let sized = |v: u128| i128::try_from(if used > 60 { v >> (used - 60) } else { v << (60 - used) }).unwrap_or(0);
    let (mut x, mut y, mut angle) = (sized(x), sized(y), 0i32);
    for (i, turn) in ARC_TANGENTS.iter().enumerate() {
        if y > 0 {
            (x, y, angle) = (x + (y >> i), y - (x >> i), angle + turn);
        } else {
            (x, y, angle) = (x - (y >> i), y + (x >> i), angle - turn);
        }
    }
    (angle + 500) / 1000
}

/// Pure-integer counter-clockwise angle in millidegrees (`0..360_000`) from vector `(dx, dy)` in
/// PDF user space (Y-up), adjusted for page `/Rotate`.
fn angle_mdeg_from_vec(dx: Fix, dy: Fix, page_rotation: u16) -> i32 {
    if dx.0 == 0 && dy.0 == 0 {
        return 0;
    }
    let raw = if dy.0 == 0 {
        if dx.0 >= 0 {
            0
        } else {
            180_000
        }
    } else if dx.0 == 0 {
        if dy.0 >= 0 {
            90_000
        } else {
            270_000
        }
    } else {
        let oct = quadrant_angle(dx.0.unsigned_abs(), dy.0.unsigned_abs());
        match (dx.0 >= 0, dy.0 >= 0) {
            (true, true) => oct,
            (false, true) => 180_000 - oct,
            (false, false) => 180_000 + oct,
            (true, false) => 360_000 - oct,
        }
    };
    let rot_adj = i32::from(page_rotation) * 1000;
    (raw - rot_adj).rem_euclid(360_000)
}

// ------------------------------------------------------------------ content stream interpreter

#[derive(Debug, Clone)]
struct RawRun {
    order: u32,
    text: Untrusted<crate::doc::text::Text>,
    bbox: SheetRect,
    /// Its words, if there are more than one.
    words: Vec<SheetRect>,
    font_h_cmm: i64,
    angle_mdeg: i32,
}

#[derive(Debug, Clone)]
struct GState {
    ctm: Mat,
    font: Rc<PdfFont>,
    font_size: Fix,
    leading: Fix,
    char_space: Fix,
    word_space: Fix,
    h_scale: Fix,
    rise: Fix,
    render_mode: i64,
}

impl GState {
    fn new(font: Rc<PdfFont>) -> Self {
        GState {
            ctm: Mat::ID,
            font,
            font_size: Fix::from_int(12),
            leading: Fix::ZERO,
            char_space: Fix::ZERO,
            word_space: Fix::ZERO,
            h_scale: Fix::from_int(100),
            rise: Fix::ZERO,
            render_mode: 0,
        }
    }
}

#[derive(Debug, Clone)]
enum CsTok {
    Fixed(Fix),
    Name(String),
    Str(Vec<u8>),
    Arr(Vec<CsTok>),
    Op(String),
}

/// The fonts and XObjects that the names in a content stream stand for.
#[derive(Debug, Default)]
struct Resources {
    fonts: Rc<SharedDict>,
    xobjects: Rc<SharedDict>,
    states: Rc<SharedDict>,
}

/// A dictionary that several others may share, with what was read of its members, by name.
#[derive(Debug, Default)]
struct SharedDict {
    members: PdfDict,
    fonts: RefCell<BTreeMap<String, Rc<PdfFont>>>,
    /// Font and size that a graphics state sets, if it does.
    states: RefCell<BTreeMap<String, Option<SizedFont>>>,
}

type PdfDict = BTreeMap<String, PdfVal>;
/// A font and its size.
type SizedFont = (Rc<PdfFont>, Fix);

impl Resources {
    fn new(doc: &PdfDoc<'_>, dict: Option<&PdfDict>) -> Result<Rc<Resources>, AutoTextError> {
        let part = |key: &str| -> Result<Rc<SharedDict>, AutoTextError> {
            match dict.and_then(|d| d.get(key)) {
                Some(v) => Ok(doc.dict(v)?.unwrap_or_default()),
                None => Ok(Rc::default()),
            }
        };
        Ok(Rc::new(Resources { fonts: part("Font")?, xobjects: part("XObject")?, states: part("ExtGState")? }))
    }

    fn has_image(&self, doc: &PdfDoc<'_>) -> Result<bool, AutoTextError> {
        for v in self.xobjects.members.values() {
            if doc.member(&doc.resolve_val(v, 0)?, "Subtype")?.as_name() == Some("Image") {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// What `Do` draws.
#[derive(Debug, Clone)]
enum XObject {
    Image,
    Form(Rc<Form>),
    Other,
}

#[derive(Debug)]
struct Form {
    matrix: Mat,
    /// Its own resources; a form without them uses those of the page.
    resources: Option<Rc<Resources>>,
    content: Vec<u8>,
}

/// A text that is being put together from the strings of one operator. `start` and `end` are on the
/// baseline, in text space.
struct Piece {
    text: String,
    start: Fix,
    end: Fix,
    /// From where to where each word goes.
    words: Vec<(Fix, Fix)>,
}

struct StreamInterpreter<'a> {
    doc: &'a PdfDoc<'a>,
    mapper: &'a SheetMapper,
    include_frame_boxes: bool,
    glyph_table: GlyphTable,
    unknown_font: Rc<PdfFont>,
    /// What was read already, by object number.
    fonts: BTreeMap<u32, Rc<PdfFont>>,
    xobjects: BTreeMap<u32, XObject>,
    form_resources: BTreeMap<u32, Rc<Resources>>,
    resources: Rc<Resources>,
    page_resources: Rc<Resources>,
    form_depth: usize,
    content_bytes: usize,
    gstack: Vec<GState>,
    gs: GState,
    in_text: bool,
    tm: Mat,
    tlm: Mat,
    path_pts: Vec<(Fix, Fix)>,
    path_cur: Option<(Fix, Fix)>,
    path_start: Option<(Fix, Fix)>,
    runs: Vec<RawRun>,
    total_text_bytes: usize,
    frame_boxes: Vec<SheetRect>,
    segments: Vec<SheetSegment>,
    segments_cut: bool,
    word_count: usize,
    /// Where the lines of the path that is being built begin in `segments`.
    path_from: usize,
    saw_image_do: bool,
    saw_unknown_char: bool,
    saw_damaged_font: bool,
    op_count: usize,
    glyph_count: usize,
}

impl<'a> StreamInterpreter<'a> {
    fn new(doc: &'a PdfDoc<'a>, mapper: &'a SheetMapper, resources: Rc<Resources>, include_frame_boxes: bool) -> Self {
        let glyph_table = GlyphTable::new();
        let unknown_font = Rc::new(PdfFont::unknown());
        StreamInterpreter {
            doc,
            mapper,
            include_frame_boxes,
            gs: GState::new(Rc::clone(&unknown_font)),
            glyph_table,
            unknown_font,
            fonts: BTreeMap::new(),
            xobjects: BTreeMap::new(),
            form_resources: BTreeMap::new(),
            page_resources: Rc::clone(&resources),
            resources,
            form_depth: 0,
            content_bytes: 0,
            gstack: Vec::new(),
            in_text: false,
            tm: Mat::ID,
            tlm: Mat::ID,
            path_pts: Vec::new(),
            path_cur: None,
            path_start: None,
            runs: Vec::new(),
            total_text_bytes: 0,
            frame_boxes: Vec::new(),
            segments: Vec::new(),
            segments_cut: false,
            word_count: 0,
            path_from: 0,
            saw_image_do: false,
            saw_unknown_char: false,
            saw_damaged_font: false,
            op_count: 0,
            glyph_count: 0,
        }
    }

    /// The font of a name, in a form also one of the page. Nothing is known of the text in a font that
    /// neither has.
    fn font(&mut self, name: &str) -> Result<Rc<PdfFont>, AutoTextError> {
        for resources in [Rc::clone(&self.resources), Rc::clone(&self.page_resources)] {
            let Some(entry) = resources.fonts.members.get(name) else { continue };
            let known = resources.fonts.fonts.borrow().get(name).cloned();
            if let Some(font) = known {
                return Ok(font);
            }
            let font = self.read_font(entry)?;
            resources.fonts.fonts.borrow_mut().insert(name.to_string(), Rc::clone(&font));
            return Ok(font);
        }
        Ok(Rc::clone(&self.unknown_font))
    }

    fn read_font(&mut self, entry: &PdfVal) -> Result<Rc<PdfFont>, AutoTextError> {
        if let Some(known) = entry.as_ref().and_then(|num| self.fonts.get(&num)) {
            return Ok(Rc::clone(known));
        }
        let dict = self.doc.resolve_val(entry, 0)?;
        let font = Rc::new(PdfFont::read(self.doc, &dict, &self.glyph_table)?);
        if let Some(num) = entry.as_ref() {
            self.fonts.insert(num, Rc::clone(&font));
        }
        Ok(font)
    }

    /// The font and its size that a graphics state sets, if it does.
    fn state_font(&mut self, name: &str) -> Result<Option<SizedFont>, AutoTextError> {
        let states = Rc::clone(&self.resources.states);
        let Some(entry) = states.members.get(name) else { return Ok(None) };
        let known = states.states.borrow().get(name).cloned();
        if let Some(found) = known {
            return Ok(found);
        }
        let font = self.doc.member(&self.doc.resolve_val(entry, 0)?, "Font")?;
        let found = match font.as_arr() {
            Some([font, size]) => {
                let size = self.doc.resolve_val(size, 0)?.as_fix().unwrap_or(Fix::ZERO);
                Some((self.read_font(font)?, size))
            }
            _ => None,
        };
        states.states.borrow_mut().insert(name.to_string(), found.clone());
        Ok(found)
    }

    /// The resources of a form, read once for all forms that share them.
    fn form_resources(&mut self, form: &PdfVal) -> Result<Option<Rc<Resources>>, AutoTextError> {
        let Some(entry) = form.as_dict().and_then(|d| d.get("Resources")) else { return Ok(None) };
        if let Some(known) = entry.as_ref().and_then(|num| self.form_resources.get(&num)) {
            return Ok(Some(Rc::clone(known)));
        }
        let Some(dict) = self.doc.dict(entry)? else { return Ok(None) };
        let resources = Resources::new(self.doc, Some(&dict.members))?;
        if let Some(num) = entry.as_ref() {
            self.form_resources.insert(num, Rc::clone(&resources));
        }
        Ok(Some(resources))
    }

    fn xobject(&mut self, name: &str) -> Result<XObject, AutoTextError> {
        let Some(num) = self.resources.xobjects.members.get(name).and_then(PdfVal::as_ref) else {
            return Ok(XObject::Other);
        };
        if let Some(known) = self.xobjects.get(&num) {
            return Ok(known.clone());
        }
        let dict = self.doc.resolve_val(&PdfVal::Ref(num, 0), 0)?;
        let found = match self.doc.member(&dict, "Subtype")?.as_name() {
            Some("Image") => XObject::Image,
            Some("Form") => {
                let matrix = self.doc.member(&dict, "Matrix")?;
                let matrix: Vec<Fix> = matrix.as_arr().unwrap_or_default().iter().filter_map(PdfVal::as_fix).collect();
                XObject::Form(Rc::new(Form {
                    matrix: <[Fix; 6]>::try_from(matrix).map_or(Mat::ID, Mat),
                    resources: self.form_resources(&dict)?,
                    content: self.doc.decode_stream(num, 0)?,
                }))
            }
            _ => XObject::Other,
        };
        self.xobjects.insert(num, found.clone());
        Ok(found)
    }

    fn draw_form(&mut self, form: &Form) -> Result<(), AutoTextError> {
        if self.form_depth >= MAX_FORM_DEPTH {
            return Err(AutoTextError::LimitExceeded {
                limit: "form_depth",
                detail: format!("form XObjects nested deeper than {MAX_FORM_DEPTH}"),
            });
        }
        // A form cannot change the state of what draws it.
        let state = self.gs.clone();
        let stack = std::mem::take(&mut self.gstack);
        let text = (self.in_text, self.tm, self.tlm);
        let resources = form.resources.clone().unwrap_or_else(|| Rc::clone(&self.resources));
        let outer = std::mem::replace(&mut self.resources, resources);
        self.form_depth += 1;
        self.gs.ctm = form.matrix.concat(self.gs.ctm);
        self.in_text = false;
        self.drop_path();
        self.run(&form.content)?;
        self.drop_path();
        self.form_depth -= 1;
        self.resources = outer;
        (self.in_text, self.tm, self.tlm) = text;
        self.gstack = stack;
        self.gs = state;
        Ok(())
    }

    fn drop_path(&mut self) {
        self.path_pts.clear();
        self.path_cur = None;
        self.path_start = None;
        self.path_from = self.segments.len();
    }

    fn run(&mut self, stream: &[u8]) -> Result<(), AutoTextError> {
        let mut pos = 0usize;
        let mut operands: Vec<CsTok> = Vec::new();
        self.content_bytes = self.content_bytes.saturating_add(stream.len());
        if self.content_bytes > MAX_CONTENT_BYTES {
            return Err(AutoTextError::LimitExceeded {
                limit: "stream_bytes",
                detail: "content streams of the page exceed 64 MiB".into(),
            });
        }
        while let Some(tok) = next_cs_tok(stream, &mut pos, 0)? {
            match tok {
                CsTok::Op(op) => {
                    self.op_count += 1;
                    if self.op_count > MAX_OPERATORS {
                        return Err(AutoTextError::LimitExceeded {
                            limit: "operators",
                            detail: format!("content stream exceeds {MAX_OPERATORS} operators"),
                        });
                    }
                    if op == "ID" {
                        skip_inline_image(stream, &mut pos);
                        self.saw_image_do = true;
                    } else {
                        self.exec_op(&op, &operands)?;
                    }
                    operands.clear();
                }
                other => {
                    if operands.len() < 4096 {
                        operands.push(other);
                    }
                }
            }
        }
        Ok(())
    }

    fn exec_op(&mut self, op: &str, ops: &[CsTok]) -> Result<(), AutoTextError> {
        match op {
            "q" => {
                if self.gstack.len() >= MAX_GSTATE_DEPTH {
                    return Err(AutoTextError::LimitExceeded {
                        limit: "gstate_depth",
                        detail: "graphics state stack depth > 64".into(),
                    });
                }
                self.gstack.push(self.gs.clone());
            }
            "Q" => {
                if let Some(prev) = self.gstack.pop() {
                    self.gs = prev;
                }
            }
            "cm" => {
                if ops.len() >= 6 {
                    let m = Mat([
                        as_fix(&ops[ops.len() - 6]),
                        as_fix(&ops[ops.len() - 5]),
                        as_fix(&ops[ops.len() - 4]),
                        as_fix(&ops[ops.len() - 3]),
                        as_fix(&ops[ops.len() - 2]),
                        as_fix(&ops[ops.len() - 1]),
                    ]);
                    self.gs.ctm = m.concat(self.gs.ctm);
                }
            }
            "BT" => {
                self.in_text = true;
                self.tm = Mat::ID;
                self.tlm = Mat::ID;
            }
            "ET" => {
                self.in_text = false;
            }
            "Tf" => {
                if ops.len() >= 2 {
                    if let CsTok::Name(n) = &ops[ops.len() - 2] {
                        self.gs.font = self.font(n)?;
                    }
                    self.gs.font_size = as_fix(&ops[ops.len() - 1]);
                }
            }
            // A stated graphics state may have a font and its size.
            "gs" => {
                let Some(CsTok::Name(name)) = ops.last() else { return Ok(()) };
                if let Some((font, size)) = self.state_font(name)? {
                    self.gs.font = font;
                    self.gs.font_size = size;
                }
            }
            "TL" => {
                if let Some(v) = ops.last() {
                    self.gs.leading = as_fix(v);
                }
            }
            "Tc" => {
                if let Some(v) = ops.last() {
                    self.gs.char_space = as_fix(v);
                }
            }
            "Tw" => {
                if let Some(v) = ops.last() {
                    self.gs.word_space = as_fix(v);
                }
            }
            "Tz" => {
                if let Some(v) = ops.last() {
                    self.gs.h_scale = as_fix(v);
                }
            }
            "Tr" => {
                if let Some(v) = ops.last() {
                    self.gs.render_mode = (as_fix(v).0 / MICRO) as i64;
                }
            }
            "Ts" => {
                if let Some(v) = ops.last() {
                    self.gs.rise = as_fix(v);
                }
            }
            "Tm" => {
                if ops.len() >= 6 {
                    let m = Mat([
                        as_fix(&ops[ops.len() - 6]),
                        as_fix(&ops[ops.len() - 5]),
                        as_fix(&ops[ops.len() - 4]),
                        as_fix(&ops[ops.len() - 3]),
                        as_fix(&ops[ops.len() - 2]),
                        as_fix(&ops[ops.len() - 1]),
                    ]);
                    self.tm = m;
                    self.tlm = m;
                }
            }
            "Td" => {
                if ops.len() >= 2 {
                    let tx = as_fix(&ops[ops.len() - 2]);
                    let ty = as_fix(&ops[ops.len() - 1]);
                    let trans = Mat([Fix::ONE, Fix::ZERO, Fix::ZERO, Fix::ONE, tx, ty]);
                    self.tlm = trans.concat(self.tlm);
                    self.tm = self.tlm;
                }
            }
            "TD" => {
                if ops.len() >= 2 {
                    let tx = as_fix(&ops[ops.len() - 2]);
                    let ty = as_fix(&ops[ops.len() - 1]);
                    self.gs.leading = Fix(-ty.0);
                    let trans = Mat([Fix::ONE, Fix::ZERO, Fix::ZERO, Fix::ONE, tx, ty]);
                    self.tlm = trans.concat(self.tlm);
                    self.tm = self.tlm;
                }
            }
            "T*" => {
                let trans = Mat([Fix::ONE, Fix::ZERO, Fix::ZERO, Fix::ONE, Fix::ZERO, Fix(-self.gs.leading.0)]);
                self.tlm = trans.concat(self.tlm);
                self.tm = self.tlm;
            }
            "Tj" => {
                if let Some(text) = ops.last() {
                    self.show_text(std::slice::from_ref(text))?;
                }
            }
            "'" => {
                let trans = Mat([Fix::ONE, Fix::ZERO, Fix::ZERO, Fix::ONE, Fix::ZERO, Fix(-self.gs.leading.0)]);
                self.tlm = trans.concat(self.tlm);
                self.tm = self.tlm;
                if let Some(text) = ops.last() {
                    self.show_text(std::slice::from_ref(text))?;
                }
            }
            "\"" => {
                if ops.len() >= 3 {
                    self.gs.word_space = as_fix(&ops[ops.len() - 3]);
                    self.gs.char_space = as_fix(&ops[ops.len() - 2]);
                    let trans = Mat([Fix::ONE, Fix::ZERO, Fix::ZERO, Fix::ONE, Fix::ZERO, Fix(-self.gs.leading.0)]);
                    self.tlm = trans.concat(self.tlm);
                    self.tm = self.tlm;
                    self.show_text(&ops[ops.len() - 1..])?;
                }
            }
            "TJ" => {
                if let Some(CsTok::Arr(items)) = ops.last() {
                    self.show_text(items)?;
                }
            }
            "Do" => {
                if let Some(CsTok::Name(name)) = ops.last() {
                    match self.xobject(name)? {
                        XObject::Image => self.saw_image_do = true,
                        XObject::Form(form) => self.draw_form(&form)?,
                        XObject::Other => {}
                    }
                }
            }
            // Path construction for callout frame boxes and display-tile segments.
            "m" => {
                if ops.len() >= 2 {
                    let p = (as_fix(&ops[ops.len() - 2]), as_fix(&ops[ops.len() - 1]));
                    self.path_cur = Some(p);
                    self.path_start = Some(p);
                    self.push_path_pt(p);
                }
            }
            "l" => {
                if ops.len() >= 2 {
                    let p = (as_fix(&ops[ops.len() - 2]), as_fix(&ops[ops.len() - 1]));
                    if let Some(prev) = self.path_cur {
                        self.push_segment(prev, p);
                    }
                    self.path_cur = Some(p);
                    self.push_path_pt(p);
                }
            }
            // A curve: its ends count for the box, and as a line it is bent once, in its middle.
            "c" | "v" | "y" => {
                if ops.len() >= 2 {
                    let p = (as_fix(&ops[ops.len() - 2]), as_fix(&ops[ops.len() - 1]));
                    if let Some(from) = self.path_cur {
                        let at = |i: usize| (as_fix(&ops[ops.len() - i]), as_fix(&ops[ops.len() - i + 1]));
                        let controls = match op {
                            "c" if ops.len() >= 6 => Some((at(6), at(4))),
                            "v" if ops.len() >= 4 => Some((from, at(4))),
                            "y" if ops.len() >= 4 => Some((at(4), p)),
                            _ => None,
                        };
                        let middle = |a: Fix, b: Fix, c: Fix, d: Fix| {
                            let inner = b.add(c);
                            Fix(a.add(d).add(inner).add(inner).add(inner).0 / 8)
                        };
                        if let Some((b, c)) = controls {
                            let bend = (middle(from.0, b.0, c.0, p.0), middle(from.1, b.1, c.1, p.1));
                            self.push_segment(from, bend);
                            self.push_segment(bend, p);
                        }
                    }
                    self.path_cur = Some(p);
                    self.push_path_pt(p);
                }
            }
            "re" => {
                if ops.len() >= 4 {
                    let x = as_fix(&ops[ops.len() - 4]);
                    let y = as_fix(&ops[ops.len() - 3]);
                    let w = as_fix(&ops[ops.len() - 2]);
                    let h = as_fix(&ops[ops.len() - 1]);
                    let p0 = (x, y);
                    let p1 = (x.add(w), y);
                    let p2 = (x.add(w), y.add(h));
                    let p3 = (x, y.add(h));
                    self.push_segment(p0, p1);
                    self.push_segment(p1, p2);
                    self.push_segment(p2, p3);
                    self.push_segment(p3, p0);
                    // All four, because the rectangle may be turned.
                    for p in [p0, p1, p2, p3] {
                        self.push_path_pt(p);
                    }
                    self.path_cur = Some(p0);
                    self.path_start = Some(p0);
                }
            }
            "h" => {
                if let (Some(cur), Some(st)) = (self.path_cur, self.path_start) {
                    self.push_segment(cur, st);
                    self.path_cur = Some(st);
                }
            }
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" => {
                if matches!(op, "s" | "b" | "b*") {
                    if let (Some(cur), Some(st)) = (self.path_cur, self.path_start) {
                        self.push_segment(cur, st);
                    }
                }
                if matches!(op, "f" | "F" | "f*") && self.is_background() {
                    self.segments.truncate(self.path_from);
                }
                if self.include_frame_boxes && self.path_pts.len() >= 2 && self.frame_boxes.len() < MAX_FRAME_BOXES {
                    if let Some(rect) = self.current_path_bbox() {
                        // Record callout-sized rectangles (filter out full-sheet borders > 80% of page width).
                        if rect.width() >= 100
                            && rect.height() >= 100
                            && rect.width().saturating_mul(5) < self.mapper.sheet_w_cmm.saturating_mul(4)
                        {
                            self.frame_boxes.push(rect);
                        }
                    }
                }
                self.drop_path();
            }
            // Not drawn, for example the edge of an area to draw in.
            "n" => {
                self.segments.truncate(self.path_from);
                self.drop_path();
            }
            _ => {}
        }
        Ok(())
    }

    fn push_path_pt(&mut self, p: (Fix, Fix)) {
        if self.path_pts.len() < 4096 {
            self.path_pts.push(self.gs.ctm.apply(p.0, p.1));
        }
    }

    fn push_segment(&mut self, a: (Fix, Fix), b: (Fix, Fix)) {
        if self.segments.len() >= MAX_SEGMENTS {
            self.segments_cut = true;
            return;
        }
        let pa = self.gs.ctm.apply(a.0, a.1);
        let pb = self.gs.ctm.apply(b.0, b.1);
        let (x0, y0) = self.mapper.point_to_sheet_cmm(pa.0, pa.1);
        let (x1, y1) = self.mapper.point_to_sheet_cmm(pb.0, pb.1);
        self.segments.push(SheetSegment { x0, y0, x1, y1 });
    }

    /// Whether the path is one rectangle of at least 1 mm by 1 mm. Filled, it is an area behind something
    /// and not the lines around it.
    fn is_background(&self) -> bool {
        let lines = self.segments.get(self.path_from..).unwrap_or(&[]);
        let Some(b) = self.current_path_bbox().filter(|b| b.width() >= 100 && b.height() >= 100) else { return false };
        let on_edge = |s: &SheetSegment| {
            (s.x0 == s.x1 && (s.x0 == b.x0 || s.x0 == b.x1)) || (s.y0 == s.y1 && (s.y0 == b.y0 || s.y0 == b.y1))
        };
        lines.iter().all(on_edge)
    }

    fn current_path_bbox(&self) -> Option<SheetRect> {
        let mut iter = self.path_pts.iter().map(|&(px, py)| self.mapper.point_to_sheet_cmm(px, py));
        let (fx, fy) = iter.next()?;
        let (mut min_x, mut max_x) = (fx, fx);
        let (mut min_y, mut max_y) = (fy, fy);
        for (x, y) in iter {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
        Some(SheetRect::new(min_x, min_y, max_x, max_y))
    }

    /// Shows the strings of one operator and moves on by their widths. Numbers between them move back
    /// by thousandths of an em. A gap that is as wide as a narrow space separates what it stands between,
    /// and one of a whole em or a step back by half an em begins a new run (the next column of a table).
    /// Spacing that is the same after every character is no gap. But where numbers take it back, the
    /// characters are placed by hand, and what is left of it counts wherever it is.
    fn show_text(&mut self, items: &[CsTok]) -> Result<(), AutoTextError> {
        if !self.in_text {
            return Ok(());
        }
        let font = Rc::clone(&self.gs.font);
        let h_ratio = Fix(self.gs.h_scale.0 / 100);
        let em = self.gs.font_size.mul(h_ratio);
        let spacing = self.gs.char_space.over(self.gs.font_size);
        let takes_back = |kern: Fix| kern.0 <= -TAKEN_BACK;
        let numbers = items.iter().filter_map(|i| if let CsTok::Fixed(v) = i { Some(Fix(-v.0 / 1000)) } else { None });
        let (taken, all) = numbers.fold((0, 0), |(taken, all), v| (taken + usize::from(takes_back(v)), all + 1));
        let placed = taken > 0 && (taken * 2 >= all || spacing >= font.space_gap);
        let mut x = Fix::ZERO;
        let mut kern = Fix::ZERO;
        let mut piece: Option<Piece> = None;
        for item in items {
            match item {
                CsTok::Fixed(back) => {
                    let gap = Fix(-back.0 / 1000);
                    kern = kern.add(gap);
                    x = x.add(gap.mul(em));
                }
                CsTok::Str(raw) => {
                    for glyph in font.glyphs(raw) {
                        self.glyph_count += 1;
                        if self.glyph_count > MAX_GLYPHS {
                            return Err(AutoTextError::LimitExceeded {
                                limit: "glyphs",
                                detail: format!("page shows more than {MAX_GLYPHS} characters"),
                            });
                        }
                        let kern = std::mem::replace(&mut kern, Fix::ZERO);
                        let apart = kern.add(spacing);
                        let gap = if placed || takes_back(kern) { apart } else { kern.min(apart) };
                        if apart >= Fix::ONE || apart.0 <= -MICRO / 2 {
                            self.emit_piece(piece.take())?;
                        } else if let Some(p) = piece.as_mut().filter(|_| gap >= font.space_gap) {
                            if !p.text.ends_with(' ') {
                                p.text.push(' ');
                            }
                        }
                        let end = x.add(glyph.width.mul(em));
                        if !glyph.text.trim().is_empty() {
                            let p = piece.get_or_insert_with(|| Piece {
                                text: String::new(),
                                start: x,
                                end,
                                words: Vec::new(),
                            });
                            if p.text.len() > MAX_RUN_BYTES {
                                return Err(run_too_long());
                            }
                            match p.words.last_mut().filter(|_| !p.text.ends_with(char::is_whitespace)) {
                                Some(word) => word.1 = end,
                                None => p.words.push((x, end)),
                            }
                            p.text.push_str(&glyph.text);
                            p.end = end;
                        } else if let Some(p) = piece.as_mut().filter(|p| p.text.len() <= MAX_RUN_BYTES) {
                            p.text.push_str(&glyph.text);
                        }
                        let word = if glyph.is_space_code { self.gs.word_space } else { Fix::ZERO };
                        x = end.add(self.gs.char_space.add(word).mul(h_ratio));
                    }
                }
                _ => {}
            }
        }
        self.emit_piece(piece)?;
        self.tm = Mat([Fix::ONE, Fix::ZERO, Fix::ZERO, Fix::ONE, x, Fix::ZERO]).concat(self.tm);
        Ok(())
    }

    fn emit_piece(&mut self, piece: Option<Piece>) -> Result<(), AutoTextError> {
        let Some(Piece { text, start, end, words }) = piece else { return Ok(()) };
        if matches!(self.gs.render_mode, 3 | 7) {
            // Invisible text (e.g. a hidden OCR layer).
            return Ok(());
        }
        let text = text.trim();
        self.saw_unknown_char |= text.contains(UNKNOWN);
        self.saw_damaged_font |= self.gs.font.damaged;
        if self.runs.len() >= MAX_TEXT_RUNS_PER_SHEET {
            return Err(AutoTextError::LimitExceeded {
                limit: "text_runs",
                detail: format!("extracted text runs exceed {MAX_TEXT_RUNS_PER_SHEET}"),
            });
        }
        self.total_text_bytes = self.total_text_bytes.saturating_add(text.len());
        if self.total_text_bytes > MAX_TEXT_BYTES_PER_SHEET {
            return Err(AutoTextError::LimitExceeded {
                limit: "text_bytes",
                detail: format!("extracted text exceeds {MAX_TEXT_BYTES_PER_SHEET} bytes"),
            });
        }

        let size = self.gs.font_size;
        let to_page = self.tm.concat(self.gs.ctm);
        let above = if self.gs.font.upside_down { Fix::ZERO.sub(size) } else { size };
        let top = self.gs.rise.add(Fix::per_mille(800).mul(above));
        let bottom = self.gs.rise.add(Fix::per_mille(-200).mul(above));
        let area = |start: Fix, end: Fix| {
            let corners = [(start, bottom), (end, bottom), (end, top), (start, top)].map(|(x, y)| {
                let (px, py) = to_page.apply(x, y);
                self.mapper.point_to_sheet_cmm(px, py)
            });
            SheetRect::new(
                corners.iter().fold(i64::MAX, |m, c| m.min(c.0)),
                corners.iter().fold(i64::MAX, |m, c| m.min(c.1)),
                corners.iter().fold(i64::MIN, |m, c| m.max(c.0)),
                corners.iter().fold(i64::MIN, |m, c| m.max(c.1)),
            )
        };
        let bbox = area(start, end);
        let mut places = Vec::new();
        if words.len() > 1 {
            self.word_count = self.word_count.saturating_add(words.len());
            if self.word_count <= MAX_WORDS {
                places = words.into_iter().map(|(start, end)| area(start, end)).collect();
            } else {
                self.segments_cut = true;
            }
        }

        // The vectors of one em up and along the text give the font height (0.01 mm) and the angle.
        let origin = to_page.apply(Fix::ZERO, Fix::ZERO);
        let up = to_page.apply(Fix::ZERO, size);
        let along = to_page.apply(size.mul(Fix(self.gs.h_scale.0 / 100)), Fix::ZERO);
        let font_h_cmm = self.mapper.length_to_cmm(fix_hypot(up.0.sub(origin.0), up.1.sub(origin.1)));
        let angle_mdeg = angle_mdeg_from_vec(along.0.sub(origin.0), along.1.sub(origin.1), self.mapper.rotation);

        let text = Untrusted::text(text).map_err(|_| run_too_long())?;
        let order = self.runs.len() as u32;
        self.runs.push(RawRun { order, text, bbox, words: places, font_h_cmm, angle_mdeg });
        Ok(())
    }
}

fn run_too_long() -> AutoTextError {
    AutoTextError::LimitExceeded { limit: "run_length", detail: format!("text run > {MAX_RUN_BYTES} bytes") }
}

/// Moves past the data of an inline image, which ends at an `EI` between white space.
fn skip_inline_image(stream: &[u8], pos: &mut usize) {
    let rest = &stream[(*pos).min(stream.len())..];
    let is_end = |w: &[u8]| is_ws(w[0]) && &w[1..3] == b"EI" && w.get(3).is_none_or(|&b| is_ws(b));
    let found = (0..rest.len().saturating_sub(2)).find(|&i| is_end(&rest[i..rest.len().min(i + 4)]));
    *pos += found.map_or(rest.len(), |i| i + 3);
}

fn as_fix(t: &CsTok) -> Fix {
    match t {
        CsTok::Fixed(f) => *f,
        _ => Fix::ZERO,
    }
}

fn next_cs_tok(data: &[u8], pos: &mut usize, depth: usize) -> Result<Option<CsTok>, AutoTextError> {
    if depth > MAX_NESTING {
        return Err(AutoTextError::LimitExceeded { limit: "nesting", detail: "content stream nesting > 64".into() });
    }
    skip_pdf_ws(data, pos);
    if *pos >= data.len() {
        return Ok(None);
    }
    let b = data[*pos];
    if b == b'(' {
        return Ok(Some(CsTok::Str(parse_lit_str(data, pos)?)));
    }
    if b == b'<' {
        if data.get(*pos + 1) == Some(&b'<') {
            // Inline dict (e.g. BDC properties): skip cleanly.
            let _ = parse_pdf_val(data, pos, depth + 1)?;
            return next_cs_tok(data, pos, depth + 1);
        }
        return Ok(Some(CsTok::Str(parse_hex_str(data, pos)?)));
    }
    if b == b'[' {
        *pos += 1;
        let mut items = Vec::new();
        loop {
            skip_pdf_ws(data, pos);
            if *pos >= data.len() {
                break;
            }
            if data[*pos] == b']' {
                *pos += 1;
                break;
            }
            if let Some(it) = next_cs_tok(data, pos, depth + 1)? {
                if items.len() < 4096 {
                    items.push(it);
                }
            } else {
                break;
            }
        }
        return Ok(Some(CsTok::Arr(items)));
    }
    if b == b'/' {
        return Ok(Some(CsTok::Name(parse_name(data, pos))));
    }
    let start = *pos;
    while *pos < data.len() && !is_delim(data[*pos]) && !is_ws(data[*pos]) {
        *pos += 1;
    }
    if *pos == start {
        *pos += 1;
        return next_cs_tok(data, pos, depth + 1);
    }
    let slice = &data[start..*pos];
    if let Some(f) = parse_fixed(slice) {
        return Ok(Some(CsTok::Fixed(f)));
    }
    let op = String::from_utf8_lossy(slice).into_owned();
    Ok(Some(CsTok::Op(op)))
}

// ------------------------------------------------------------------ minimal bounded PDF object loader

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(super) enum PdfVal {
    Null,
    Bool(bool),
    Int(i64),
    Fixed(Fix),
    Name(String),
    Str(Vec<u8>),
    Arr(Vec<PdfVal>),
    Dict(BTreeMap<String, PdfVal>),
    Ref(u32, u16),
}

impl PdfVal {
    pub(super) fn as_dict(&self) -> Option<&BTreeMap<String, PdfVal>> {
        match self {
            PdfVal::Dict(d) => Some(d),
            _ => None,
        }
    }
    pub(super) fn as_arr(&self) -> Option<&[PdfVal]> {
        match self {
            PdfVal::Arr(a) => Some(a),
            _ => None,
        }
    }
    pub(super) fn as_name(&self) -> Option<&str> {
        match self {
            PdfVal::Name(s) => Some(s),
            _ => None,
        }
    }
    fn as_ref(&self) -> Option<u32> {
        match self {
            PdfVal::Ref(n, _) => Some(*n),
            _ => None,
        }
    }
    pub(super) fn as_int(&self) -> Option<i64> {
        match self {
            PdfVal::Int(i) => Some(*i),
            _ => None,
        }
    }
    pub(super) fn as_fix(&self) -> Option<Fix> {
        match self {
            PdfVal::Int(i) => Some(Fix::from_int(*i)),
            PdfVal::Fixed(f) => Some(*f),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum XrefEntry {
    Offset(usize),
    Compressed { objstm: u32, index: usize },
}

/// A decoded stream of objects.
struct ObjectStream {
    /// Number of each object and where it begins after `first`.
    index: Vec<(u64, usize)>,
    first: usize,
    content: Vec<u8>,
}

impl ObjectStream {
    /// Where the object begins in the content that the table of the file gives this place.
    fn place(&self, index: usize, object: u32) -> Result<usize, AutoTextError> {
        let malformed = |detail: String| AutoTextError::PdfMalformed { at: 0, detail };
        let &(num, at) = self.index.get(index).ok_or_else(|| malformed("ObjStm index out of range".into()))?;
        if num != u64::from(object) {
            return Err(malformed(format!("object {num} in the stream where the table has object {object}")));
        }
        let start = self.first.checked_add(at).filter(|start| *start < self.content.len());
        start.ok_or_else(|| malformed("ObjStm offset out of bounds".into()))
    }
}

/// How a file writes its cross-reference section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum XrefKind {
    Table,
    Stream,
}

pub(super) struct PdfDoc<'a> {
    data: &'a [u8],
    xref: BTreeMap<u32, XrefEntry>,
    trailer_root: Option<u32>,
    /// Offset and kind of the newest cross-reference section, and its trailer.
    pub(super) last_xref: usize,
    pub(super) xref_kind: XrefKind,
    pub(super) trailer: PdfDict,
    /// Decoded object streams.
    object_streams: RefCell<BTreeMap<u32, Rc<ObjectStream>>>,
    /// Dictionaries that several others share.
    dicts: RefCell<BTreeMap<u32, Option<Rc<SharedDict>>>>,
    decoded: Budget,
    parsed: Cell<usize>,
    font_entries: Cell<usize>,
}

/// The bytes that went through the filters of a file, whether or not the streams could be read.
#[derive(Default)]
struct Budget(Cell<usize>);

impl Budget {
    fn charge(&self, bytes: usize) -> Result<(), AutoTextError> {
        self.0.set(self.0.get().saturating_add(bytes));
        if self.0.get() > MAX_FILE_DECODED_BYTES {
            return Err(AutoTextError::LimitExceeded {
                limit: "stream_bytes",
                detail: "decoded streams of the PDF exceed 256 MiB".into(),
            });
        }
        Ok(())
    }
}

impl<'a> PdfDoc<'a> {
    /// A member of a dictionary, with references followed; `Null` if there is none.
    pub(super) fn member(&self, dict: &PdfVal, key: &str) -> Result<PdfVal, AutoTextError> {
        match dict.as_dict().and_then(|d| d.get(key)) {
            Some(v) => self.resolve_val(v, 0),
            None => Ok(PdfVal::Null),
        }
    }

    /// The content of a member that is a stream; `None` if it is not or is damaged.
    pub(super) fn member_stream(&self, dict: &PdfVal, key: &str) -> Result<Option<Vec<u8>>, AutoTextError> {
        let Some(num) = dict.as_dict().and_then(|d| d.get(key)).and_then(PdfVal::as_ref) else { return Ok(None) };
        match self.decode_stream(num, 0) {
            Ok(content) => Ok(Some(content)),
            Err(AutoTextError::PdfMalformed { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// A dictionary, read once however often it is asked for.
    fn dict(&self, v: &PdfVal) -> Result<Option<Rc<SharedDict>>, AutoTextError> {
        let known = v.as_ref().and_then(|num| self.dicts.borrow().get(&num).cloned());
        if let Some(known) = known {
            return Ok(known);
        }
        let found = match self.resolve_val(v, 0)? {
            PdfVal::Dict(members) => Some(Rc::new(SharedDict { members, ..SharedDict::default() })),
            _ => None,
        };
        if let Some(num) = v.as_ref() {
            self.dicts.borrow_mut().insert(num, found.clone());
        }
        Ok(found)
    }

    /// Counts one more object of `bytes`, which left `room` of [`MAX_OBJECT_BYTES`].
    fn charge_object(&self, bytes: usize, room: usize) -> Result<(), AutoTextError> {
        let values = MAX_OBJECT_BYTES.saturating_sub(room);
        let all = [values, bytes, MIN_OBJECT_BYTES].into_iter().fold(self.parsed.get(), usize::saturating_add);
        self.parsed.set(all);
        if all > MAX_PARSED_BYTES {
            return Err(objects_too_large());
        }
        Ok(())
    }

    /// Counts the entries of one more font.
    pub(super) fn charge_font(&self, entries: usize) -> Result<(), AutoTextError> {
        self.font_entries.set(self.font_entries.get().saturating_add(entries.max(MIN_FONT_ENTRIES)));
        if self.font_entries.get() > MAX_FONT_ENTRIES {
            return Err(AutoTextError::LimitExceeded {
                limit: "font_entries",
                detail: format!("fonts of the page have more than {MAX_FONT_ENTRIES} entries"),
            });
        }
        Ok(())
    }

    pub(super) fn parse(data: &'a [u8]) -> Result<Self, AutoTextError> {
        if data.len() < 8 || !data[..data.len().min(1024)].windows(5).any(|w| w == b"%PDF-") {
            return Err(AutoTextError::PdfMalformed { at: 0, detail: "missing %PDF- header".into() });
        }
        let startxref = find_startxref(data)?;
        let mut xref = BTreeMap::new();
        let mut visited_xrefs = BTreeSet::new();
        let mut trailer_root = None;
        let mut newest: Option<(XrefKind, PdfDict)> = None;
        let mut cur = Some(startxref);
        let decoded = Budget::default();

        while let Some(off) = cur {
            if !visited_xrefs.insert(off) || visited_xrefs.len() > 64 {
                return Err(AutoTextError::PdfMalformed { at: off as u64, detail: "cyclic xref chain".into() });
            }
            if off >= data.len() {
                return Err(AutoTextError::PdfMalformed { at: off as u64, detail: "xref offset past EOF".into() });
            }
            let mut pos = off;
            skip_pdf_ws(data, &mut pos);
            if data.get(pos..pos + 4) == Some(b"xref") {
                pos += 4;
                let td = parse_xref_table(data, &mut pos, &mut xref)?;
                if td.contains_key("Encrypt") {
                    return Err(AutoTextError::PdfMalformed {
                        at: off as u64,
                        detail: "encrypted PDF unsupported".into(),
                    });
                }
                if trailer_root.is_none() {
                    trailer_root = td.get("Root").and_then(PdfVal::as_ref);
                }
                cur = td.get("Prev").and_then(PdfVal::as_int).and_then(|p| usize::try_from(p).ok());
                newest.get_or_insert((XrefKind::Table, td));
            } else {
                let mut at = off;
                let mut room = MAX_OBJECT_BYTES;
                let (_, val, stream) = parse_indirect_obj(data, &mut at, &mut room)?;
                let dict = val.as_dict().ok_or_else(|| AutoTextError::PdfMalformed {
                    at: off as u64,
                    detail: "xref stream not a dict".into(),
                })?;
                if dict.contains_key("Encrypt") {
                    return Err(AutoTextError::PdfMalformed {
                        at: off as u64,
                        detail: "encrypted PDF unsupported".into(),
                    });
                }
                if trailer_root.is_none() {
                    trailer_root = dict.get("Root").and_then(PdfVal::as_ref);
                }
                let raw_stream = stream.ok_or_else(|| AutoTextError::PdfMalformed {
                    at: off as u64,
                    detail: "xref stream missing payload".into(),
                })?;
                let table = decode_stream_bytes(dict, raw_stream, &decoded)?;
                parse_xref_stream(dict, &table, &mut xref)?;
                cur = dict.get("Prev").and_then(PdfVal::as_int).and_then(|p| usize::try_from(p).ok());
                newest.get_or_insert_with(|| (XrefKind::Stream, dict.clone()));
            }
        }

        let (xref_kind, trailer) = newest.unwrap_or((XrefKind::Table, PdfDict::new()));
        Ok(PdfDoc {
            data,
            xref,
            trailer_root,
            last_xref: startxref,
            xref_kind,
            trailer,
            object_streams: RefCell::default(),
            dicts: RefCell::default(),
            decoded,
            parsed: Cell::new(0),
            font_entries: Cell::new(0),
        })
    }

    /// The root of the page tree.
    pub(super) fn page_tree(&self) -> Result<u32, AutoTextError> {
        let missing = |detail: &str| AutoTextError::PdfMalformed { at: 0, detail: detail.into() };
        let root = self.trailer_root.ok_or_else(|| missing("missing /Root in PDF trailer"))?;
        let (catalog, _) = self.resolve_obj(root, 0)?;
        let pages = catalog.as_dict().and_then(|c| c.get("Pages")).and_then(PdfVal::as_ref);
        pages.ok_or_else(|| missing("missing /Pages in /Catalog"))
    }

    /// Whether the file has an object with this number.
    pub(super) fn has_object(&self, num: u32) -> bool {
        self.xref.contains_key(&num)
    }

    /// The first number above those of all objects. `Size` can say that there are free ones above them; it is
    /// wrong if it leaves no room below [`MAX_OBJECT_NUMBER`].
    pub(super) fn first_free(&self) -> u32 {
        let stated = self.trailer.get("Size").and_then(PdfVal::as_int).and_then(|s| u32::try_from(s).ok());
        let used = self.xref.keys().next_back().copied().unwrap_or(0).saturating_add(1);
        used.max(stated.filter(|s| *s <= MAX_OBJECT_NUMBER / 2).unwrap_or(1))
    }

    pub(super) fn generation(&self, num: u32) -> Result<u16, AutoTextError> {
        let Some(XrefEntry::Offset(mut pos)) = self.xref.get(&num).copied() else { return Ok(0) };
        read_uint_tok(self.data, &mut pos)?;
        let generation = read_uint_tok(self.data, &mut pos)?;
        u16::try_from(generation)
            .map_err(|_| AutoTextError::PdfMalformed { at: pos as u64, detail: "generation".into() })
    }

    /// The value of an object as it is written in the file; of a stream, its dictionary.
    pub(super) fn raw_object(&self, num: u32) -> Result<Vec<u8>, AutoTextError> {
        let malformed = || AutoTextError::PdfMalformed { at: 0, detail: format!("object {num} not found") };
        let (data, mut pos) = match self.xref.get(&num).copied().ok_or_else(malformed)? {
            XrefEntry::Offset(mut pos) => {
                if read_uint_tok(self.data, &mut pos)? != u64::from(num) {
                    return Err(malformed());
                }
                read_uint_tok(self.data, &mut pos)?;
                skip_pdf_ws(self.data, &mut pos);
                if self.data.get(pos..pos + 3) != Some(b"obj") {
                    return Err(malformed());
                }
                (None, pos + 3)
            }
            XrefEntry::Compressed { objstm, index } => {
                let stream = self.object_stream(objstm, 1)?;
                let pos = stream.place(index, num)?;
                (Some(stream), pos)
            }
        };
        let data = data.as_ref().map_or(self.data, |s| s.content.as_slice());
        skip_pdf_ws(data, &mut pos);
        let from = pos;
        let mut room = MAX_OBJECT_BYTES;
        let read = parse_value(data, &mut pos, 0, &mut room);
        self.charge_object(pos - from, room)?;
        read.map(|_| data[from..pos].to_vec())
    }

    pub(super) fn resolve_val(&self, v: &PdfVal, depth: usize) -> Result<PdfVal, AutoTextError> {
        if depth > MAX_NESTING {
            return Err(AutoTextError::LimitExceeded {
                limit: "nesting",
                detail: "indirect reference nesting > 64".into(),
            });
        }
        match v {
            PdfVal::Ref(num, _) => Ok(self.resolve_obj(*num, depth + 1)?.0),
            other => Ok(other.clone()),
        }
    }

    fn resolve_obj(&self, obj_num: u32, depth: usize) -> Result<(PdfVal, Option<&'a [u8]>), AutoTextError> {
        if depth > MAX_NESTING {
            return Err(AutoTextError::LimitExceeded { limit: "nesting", detail: "object nesting > 64".into() });
        }
        let Some(&entry) = self.xref.get(&obj_num) else {
            return Ok((PdfVal::Null, None));
        };
        match entry {
            XrefEntry::Offset(off) => {
                let (mut end, mut room) = (off, MAX_OBJECT_BYTES);
                let read = parse_indirect_obj(self.data, &mut end, &mut room);
                // An object that cannot be read takes time too.
                let searched = match &read {
                    Ok((.., stream)) => stream.map_or(0, <[u8]>::len),
                    Err(_) => self.data.len().saturating_sub(end),
                };
                self.charge_object(end.saturating_sub(off).saturating_add(searched / SEARCH_SHARE), room)?;
                let (num, v, s) = read?;
                if num != u64::from(obj_num) {
                    let detail = format!("object {num} where the table has object {obj_num}");
                    return Err(AutoTextError::PdfMalformed { at: off as u64, detail });
                }
                Ok((v, s))
            }
            XrefEntry::Compressed { objstm, index } => {
                let stream = self.object_stream(objstm, depth + 1)?;
                let start = stream.place(index, obj_num)?;
                let (mut end, mut room) = (start, MAX_OBJECT_BYTES);
                let val = parse_value(&stream.content, &mut end, depth + 1, &mut room);
                self.charge_object(end - start, room)?;
                Ok((val?, None))
            }
        }
    }

    fn object_stream(&self, num: u32, depth: usize) -> Result<Rc<ObjectStream>, AutoTextError> {
        if let Some(known) = self.object_streams.borrow().get(&num) {
            return Ok(Rc::clone(known));
        }
        let (val, raw) = self.resolve_obj(num, depth)?;
        let dict = val
            .as_dict()
            .ok_or_else(|| AutoTextError::PdfMalformed { at: 0, detail: "ObjStm is not a dict".into() })?;
        let raw = raw.ok_or_else(|| AutoTextError::PdfMalformed { at: 0, detail: "ObjStm missing stream".into() })?;
        let size =
            |key: &str| dict.get(key).and_then(PdfVal::as_int).and_then(|v| usize::try_from(v).ok()).unwrap_or(0);
        let content = decode_stream_bytes(dict, raw, &self.decoded)?;
        let mut index = Vec::new();
        let mut pos = 0;
        while index.len() < size("N").min(MAX_XREF_OBJECTS) {
            let (Ok(num), Ok(at)) = (read_uint_tok(&content, &mut pos), read_uint_tok(&content, &mut pos)) else {
                break;
            };
            index.push((num, usize::try_from(at).unwrap_or(usize::MAX)));
        }
        let stream = Rc::new(ObjectStream { index, first: size("First"), content });
        self.object_streams.borrow_mut().insert(num, Rc::clone(&stream));
        Ok(stream)
    }

    fn decode_stream(&self, obj_num: u32, depth: usize) -> Result<Vec<u8>, AutoTextError> {
        let (val, raw) = self.resolve_obj(obj_num, depth)?;
        let dict = val
            .as_dict()
            .ok_or_else(|| AutoTextError::PdfMalformed { at: 0, detail: "stream object is not a dict".into() })?;
        let raw_bytes =
            raw.ok_or_else(|| AutoTextError::PdfMalformed { at: 0, detail: "missing stream bytes".into() })?;
        // The filters may be objects of their own.
        let mut dict = dict.clone();
        for key in ["Filter", "DecodeParms"] {
            if let Some(v) = dict.get(key) {
                let v = match self.resolve_val(v, depth)? {
                    PdfVal::Arr(a) => {
                        PdfVal::Arr(a.iter().map(|v| self.resolve_val(v, depth)).collect::<Result<_, _>>()?)
                    }
                    v => v,
                };
                dict.insert(key.to_string(), v);
            }
        }
        decode_stream_bytes(&dict, raw_bytes, &self.decoded)
    }
}

/// `/Rotate` as 0, 90, 180 or 270. What is no multiple of 90, which the standard asks for, is no
/// rotation.
fn quarter_turns(rotate: &PdfVal) -> u16 {
    let turned = rotate.as_fix().map_or(0, |r| r.0.rem_euclid(360 * MICRO));
    if turned % (90 * MICRO) == 0 {
        u16::try_from(turned / MICRO).unwrap_or(0)
    } else {
        0
    }
}

pub(super) struct PageInfo {
    pub(super) object: u32,
    media_box: Option<[Fix; 4]>,
    crop_box: Option<[Fix; 4]>,
    rotation: u16,
    user_unit: Option<Fix>,
    resources: Option<Rc<SharedDict>>,
    contents: Option<PdfVal>,
}

pub(super) fn collect_pages(doc: &PdfDoc<'_>, root_pages_ref: u32) -> Result<Vec<PageInfo>, AutoTextError> {
    struct Frame {
        obj_num: u32,
        media: Option<[Fix; 4]>,
        crop: Option<[Fix; 4]>,
        rot: u16,
        res: Option<Rc<SharedDict>>,
    }
    let mut pages = Vec::new();
    let mut visited = BTreeSet::new();
    let mut stack = vec![Frame { obj_num: root_pages_ref, media: None, crop: None, rot: 0, res: None }];

    while let Some(frame) = stack.pop() {
        if !visited.insert(frame.obj_num) {
            return Err(AutoTextError::PdfMalformed { at: 0, detail: "cyclic PDF page tree".into() });
        }
        let (val, _) = doc.resolve_obj(frame.obj_num, 0)?;
        let dict = val
            .as_dict()
            .ok_or_else(|| AutoTextError::PdfMalformed { at: 0, detail: "page tree node not a dict".into() })?;
        let media = extract_rect(doc, dict.get("MediaBox"))?.or(frame.media);
        let crop = extract_rect(doc, dict.get("CropBox"))?.or(frame.crop);
        let rot = match doc.member(&val, "Rotate")? {
            PdfVal::Null => frame.rot,
            r => quarter_turns(&r),
        };
        let res = match dict.get("Resources") {
            Some(rv) => doc.dict(rv)?.or(frame.res),
            None => frame.res,
        };
        // As in the importer, a node that does not say what it is but has kids is no page.
        let node_type = doc.member(&val, "Type")?;
        let has_kids = || node_type.as_name().is_none() && dict.contains_key("Kids");
        if node_type.as_name() == Some("Pages") || has_kids() {
            let kids_val = dict
                .get("Kids")
                .ok_or_else(|| AutoTextError::PdfMalformed { at: 0, detail: "/Pages missing /Kids".into() })?;
            let kids_resolved = doc.resolve_val(kids_val, 0)?;
            let kids = kids_resolved
                .as_arr()
                .ok_or_else(|| AutoTextError::PdfMalformed { at: 0, detail: "/Kids is not an array".into() })?;
            for kid in kids.iter().rev() {
                if let Some(kref) = kid.as_ref() {
                    stack.push(Frame { obj_num: kref, media, crop, rot, res: res.clone() });
                }
            }
        } else {
            if pages.len() >= 200 {
                return Err(AutoTextError::LimitExceeded { limit: "pages", detail: "PDF exceeds 200 pages".into() });
            }
            let user_unit = doc.member(&val, "UserUnit")?.as_fix().filter(|u| u.0 > 0);
            let crop = match (crop, media) {
                (Some(crop), Some(media)) => Some(overlap(crop, media)?),
                (crop, _) => crop,
            };
            let contents = match dict.get("Contents") {
                Some(c @ PdfVal::Ref(_, _)) => {
                    // Contents may be an indirect reference to either a stream or an array of streams.
                    let resolved = doc.resolve_val(c, 0)?;
                    if resolved.as_arr().is_some() {
                        Some(resolved)
                    } else {
                        Some(c.clone())
                    }
                }
                Some(other) => Some(other.clone()),
                None => None,
            };
            pages.push(PageInfo {
                object: frame.obj_num,
                media_box: media,
                crop_box: crop,
                rotation: rot,
                user_unit,
                resources: res,
                contents,
            });
        }
    }
    Ok(pages)
}

/// The part of the CropBox that is within the MediaBox, which is what is seen of the page. The importer of
/// drawings does the same, so that a sheet is as large as its page.
fn overlap(crop: [Fix; 4], media: [Fix; 4]) -> Result<[Fix; 4], AutoTextError> {
    let side = |a: usize, b: usize| {
        let low = crop[a].0.min(crop[b].0).max(media[a].0.min(media[b].0));
        (low, crop[a].0.max(crop[b].0).min(media[a].0.max(media[b].0)))
    };
    let ((x0, x1), (y0, y1)) = (side(0, 2), side(1, 3));
    if x0 >= x1 || y0 >= y1 {
        return Err(AutoTextError::PdfMalformed { at: 0, detail: "CropBox is not within the MediaBox".into() });
    }
    Ok([x0, y0, x1, y1].map(Fix))
}

fn extract_rect(doc: &PdfDoc<'_>, v: Option<&PdfVal>) -> Result<Option<[Fix; 4]>, AutoTextError> {
    let Some(val) = v else { return Ok(None) };
    let resolved = doc.resolve_val(val, 0)?;
    let Some(arr) = resolved.as_arr() else { return Ok(None) };
    if arr.len() != 4 {
        return Ok(None);
    }
    let (Some(a), Some(b), Some(c), Some(d)) = (arr[0].as_fix(), arr[1].as_fix(), arr[2].as_fix(), arr[3].as_fix())
    else {
        return Ok(None);
    };
    Ok(Some([a, b, c, d]))
}

/// Every filter counts towards `budget` with what it makes, also if it fails.
fn decode_stream_bytes(dict: &PdfDict, raw: &[u8], budget: &Budget) -> Result<Vec<u8>, AutoTextError> {
    let list = |key: &str| match dict.get(key) {
        None | Some(PdfVal::Null) => Vec::new(),
        Some(PdfVal::Arr(a)) => a.clone(),
        Some(one) => vec![one.clone()],
    };
    let params = list("DecodeParms");
    let filters = list("Filter");
    if filters.len() > MAX_FILTERS {
        let detail = format!("more than {MAX_FILTERS} filters of one stream");
        return Err(AutoTextError::PdfMalformed { at: 0, detail });
    }
    budget.charge(raw.len())?;
    let mut data = raw.to_vec();
    for (i, filter) in filters.iter().enumerate() {
        data = match filter.as_name() {
            Some("FlateDecode" | "Fl") => {
                let plain = decompress_zlib(&data, MAX_DECODED_STREAM_BYTES);
                let failed = data.len().saturating_mul(MAX_INFLATION).min(MAX_DECODED_STREAM_BYTES);
                budget.charge(plain.as_ref().map_or(failed, Vec::len))?;
                let plain = plain?;
                let int = |key: &str| params.get(i).and_then(PdfVal::as_dict).and_then(|d| d.get(key)?.as_int());
                let size = |key: &str, usual| int(key).map_or(usual, |v| usize::try_from(v).unwrap_or(0));
                match int("Predictor").unwrap_or(1) {
                    1 => plain,
                    10..=15 => {
                        let p = Predictor {
                            colors: size("Colors", 1),
                            bits: size("BitsPerComponent", 8),
                            columns: size("Columns", 1),
                        };
                        undo_predictor(&plain, &p)?
                    }
                    other => {
                        let detail = format!("unsupported stream predictor {other}");
                        return Err(AutoTextError::PdfMalformed { at: 0, detail });
                    }
                }
            }
            Some("ASCII85Decode" | "A85") => {
                let plain = ascii85(&data, MAX_DECODED_STREAM_BYTES);
                // A `z` stands for four bytes.
                let failed = data.len().saturating_mul(4).min(MAX_DECODED_STREAM_BYTES);
                budget.charge(plain.as_ref().map_or(failed, Vec::len))?;
                plain?
            }
            Some("ASCIIHexDecode" | "AHx") => {
                budget.charge(data.len())?;
                ascii_hex(&data)
            }
            other => {
                let detail = format!("unsupported stream filter /{}", other.unwrap_or("?"));
                return Err(AutoTextError::PdfMalformed { at: 0, detail });
            }
        };
    }
    if data.len() > MAX_DECODED_STREAM_BYTES {
        return Err(AutoTextError::LimitExceeded { limit: "stream_bytes", detail: "PDF stream exceeds 16 MiB".into() });
    }
    Ok(data)
}

fn find_startxref(data: &[u8]) -> Result<usize, AutoTextError> {
    let tail_start = data.len().saturating_sub(4096);
    let tail = &data[tail_start..];
    let key = b"startxref";
    let mut found = None;
    for i in (0..=tail.len().saturating_sub(key.len())).rev() {
        if &tail[i..i + key.len()] == key {
            found = Some(tail_start + i + key.len());
            break;
        }
    }
    let mut pos = found
        .ok_or_else(|| AutoTextError::PdfMalformed { at: data.len() as u64, detail: "missing startxref".into() })?;
    let off = read_uint_tok(data, &mut pos)?;
    usize::try_from(off)
        .map_err(|_| AutoTextError::PdfMalformed { at: pos as u64, detail: "startxref overflow".into() })
}

fn parse_xref_table(
    data: &[u8],
    pos: &mut usize,
    xref: &mut BTreeMap<u32, XrefEntry>,
) -> Result<BTreeMap<String, PdfVal>, AutoTextError> {
    loop {
        skip_pdf_ws(data, pos);
        if data.get(*pos..*pos + 7) == Some(b"trailer") {
            *pos += 7;
            let v = parse_pdf_val(data, pos, 0)?;
            return match v {
                PdfVal::Dict(d) => Ok(d),
                _ => Err(AutoTextError::PdfMalformed { at: *pos as u64, detail: "trailer is not a dict".into() }),
            };
        }
        let first = read_uint_tok(data, pos)? as u32;
        let count = read_uint_tok(data, pos)? as u32;
        if xref.len().saturating_add(count as usize) > MAX_XREF_OBJECTS {
            return Err(AutoTextError::LimitExceeded { limit: "xref_objects", detail: "too many xref entries".into() });
        }
        for i in 0..count {
            let off = read_uint_tok(data, pos)? as usize;
            let _gen = read_uint_tok(data, pos)?;
            skip_pdf_ws(data, pos);
            let flag = *data.get(*pos).ok_or_else(|| AutoTextError::PdfMalformed {
                at: *pos as u64,
                detail: "truncated xref entry".into(),
            })?;
            *pos += 1;
            if flag == b'n' {
                xref.entry(first.saturating_add(i)).or_insert(XrefEntry::Offset(off));
            }
        }
    }
}

fn parse_xref_stream(
    dict: &BTreeMap<String, PdfVal>,
    decoded: &[u8],
    xref: &mut BTreeMap<u32, XrefEntry>,
) -> Result<(), AutoTextError> {
    let w_arr = dict
        .get("W")
        .and_then(PdfVal::as_arr)
        .ok_or_else(|| AutoTextError::PdfMalformed { at: 0, detail: "xref stream missing /W".into() })?;
    if w_arr.len() != 3 {
        return Err(AutoTextError::PdfMalformed { at: 0, detail: "xref /W length != 3".into() });
    }
    let w0 = w_arr[0].as_int().unwrap_or(0).clamp(0, 8) as usize;
    let w1 = w_arr[1].as_int().unwrap_or(0).clamp(0, 8) as usize;
    let w2 = w_arr[2].as_int().unwrap_or(0).clamp(0, 8) as usize;
    let entry_len = w0 + w1 + w2;
    if entry_len == 0 {
        return Err(AutoTextError::PdfMalformed { at: 0, detail: "xref /W sum is 0".into() });
    }
    let size = dict.get("Size").and_then(PdfVal::as_int).unwrap_or(0).max(0) as u32;
    let mut ranges = Vec::new();
    if let Some(idx) = dict.get("Index").and_then(PdfVal::as_arr) {
        for pair in idx.chunks_exact(2) {
            let s = pair[0].as_int().unwrap_or(0).max(0) as u32;
            let c = pair[1].as_int().unwrap_or(0).max(0) as u32;
            ranges.push((s, c));
        }
    } else {
        ranges.push((0, size));
    }
    let mut p = 0usize;
    for (first, count) in ranges {
        if xref.len().saturating_add(count as usize) > MAX_XREF_OBJECTS {
            return Err(AutoTextError::LimitExceeded {
                limit: "xref_objects",
                detail: "too many xref stream entries".into(),
            });
        }
        for i in 0..count {
            if p + entry_len > decoded.len() {
                break;
            }
            let ty = if w0 == 0 { 1 } else { read_be_uint(&decoded[p..p + w0]) };
            let f2 = read_be_uint(&decoded[p + w0..p + w0 + w1]);
            let f3 = read_be_uint(&decoded[p + w0 + w1..p + entry_len]);
            p += entry_len;
            match ty {
                1 => {
                    xref.entry(first.saturating_add(i)).or_insert(XrefEntry::Offset(f2 as usize));
                }
                2 => {
                    xref.entry(first.saturating_add(i))
                        .or_insert(XrefEntry::Compressed { objstm: f2 as u32, index: f3 as usize });
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn read_be_uint(slice: &[u8]) -> u64 {
    let mut v = 0u64;
    for &b in slice {
        v = (v << 8) | u64::from(b);
    }
    v
}

/// The number of the object at `at`, the object, and the data of its stream. Leaves `at` behind the object
/// without its stream, or where it cannot be read.
fn parse_indirect_obj<'a>(
    data: &'a [u8],
    at: &mut usize,
    room: &mut usize,
) -> Result<(u64, PdfVal, Option<&'a [u8]>), AutoTextError> {
    let num = read_uint_tok(data, at)?;
    let _gen = read_uint_tok(data, at)?;
    skip_pdf_ws(data, at);
    let mut pos = *at;
    if data.get(pos..pos + 3) != Some(b"obj") {
        return Err(AutoTextError::PdfMalformed { at: pos as u64, detail: "expected 'obj'".into() });
    }
    *at = pos + 3;
    let val = parse_value(data, at, 0, room)?;
    skip_pdf_ws(data, at);
    pos = *at;
    let stream = if data.get(pos..pos + 6) == Some(b"stream") {
        pos += 6;
        if data.get(pos) == Some(&b'\r') && data.get(pos + 1) == Some(&b'\n') {
            pos += 2;
        } else if data.get(pos) == Some(&b'\n') || data.get(pos) == Some(&b'\r') {
            pos += 1;
        }
        let declared_len = val.as_dict().and_then(|d| d.get("Length")).and_then(PdfVal::as_int);
        let end = if let Some(len) = declared_len.and_then(|l| usize::try_from(l).ok()) {
            let cand = pos.saturating_add(len);
            if cand <= data.len() {
                cand
            } else {
                find_endstream(data, pos)?
            }
        } else {
            find_endstream(data, pos)?
        };
        Some(&data[pos..end])
    } else {
        None
    };
    Ok((num, val, stream))
}

fn find_endstream(data: &[u8], start: usize) -> Result<usize, AutoTextError> {
    let key = b"endstream";
    if let Some(rel) = data[start..].windows(key.len()).position(|w| w == key) {
        let mut end = start + rel;
        while end > start && (data[end - 1] == b'\n' || data[end - 1] == b'\r') {
            end -= 1;
        }
        Ok(end)
    } else {
        Err(AutoTextError::PdfMalformed { at: start as u64, detail: "missing endstream".into() })
    }
}

fn objects_too_large() -> AutoTextError {
    AutoTextError::LimitExceeded {
        limit: "object_bytes",
        detail: "objects of the PDF need more than 64 MiB each or 256 MiB in all".into(),
    }
}

pub(super) fn parse_pdf_val(data: &[u8], pos: &mut usize, depth: usize) -> Result<PdfVal, AutoTextError> {
    let mut room = MAX_OBJECT_BYTES;
    parse_value(data, pos, depth, &mut room)
}

/// Reads one value. Takes from `room` what its parts need in memory.
fn parse_value(data: &[u8], pos: &mut usize, depth: usize, room: &mut usize) -> Result<PdfVal, AutoTextError> {
    if depth > MAX_NESTING {
        return Err(AutoTextError::LimitExceeded { limit: "nesting", detail: "PDF object nesting > 64".into() });
    }
    skip_pdf_ws(data, pos);
    if *pos >= data.len() {
        return Err(AutoTextError::PdfMalformed { at: *pos as u64, detail: "unexpected EOF".into() });
    }
    let is_dict = data[*pos..].starts_with(b"<<");
    let need = if is_dict { DICT_BYTES } else { VALUE_BYTES };
    *room = room.checked_sub(need).ok_or_else(objects_too_large)?;
    match data[*pos] {
        b'<' if is_dict => {
            *pos += 2;
            let mut map = BTreeMap::new();
            loop {
                skip_pdf_ws(data, pos);
                if data.get(*pos..*pos + 2) == Some(b">>") {
                    *pos += 2;
                    break;
                }
                if *pos >= data.len() {
                    return Err(AutoTextError::PdfMalformed { at: *pos as u64, detail: "unterminated dict".into() });
                }
                let k = parse_name(data, pos);
                let v = parse_value(data, pos, depth + 1, room)?;
                map.insert(k, v);
            }
            Ok(PdfVal::Dict(map))
        }
        b'<' => Ok(PdfVal::Str(parse_hex_str(data, pos)?)),
        b'(' => Ok(PdfVal::Str(parse_lit_str(data, pos)?)),
        b'[' => {
            *pos += 1;
            let mut arr = Vec::new();
            loop {
                skip_pdf_ws(data, pos);
                if data.get(*pos) == Some(&b']') {
                    *pos += 1;
                    break;
                }
                if *pos >= data.len() {
                    return Err(AutoTextError::PdfMalformed { at: *pos as u64, detail: "unterminated array".into() });
                }
                arr.push(parse_value(data, pos, depth + 1, room)?);
            }
            Ok(PdfVal::Arr(arr))
        }
        b'/' => Ok(PdfVal::Name(parse_name(data, pos))),
        _ => {
            let start = *pos;
            while *pos < data.len() && !is_ws(data[*pos]) && !is_delim(data[*pos]) {
                *pos += 1;
            }
            let tok = &data[start..*pos];
            match tok {
                b"null" => Ok(PdfVal::Null),
                b"true" => Ok(PdfVal::Bool(true)),
                b"false" => Ok(PdfVal::Bool(false)),
                _ => {
                    if let Ok(s) = std::str::from_utf8(tok) {
                        if let Ok(i) = s.parse::<i64>() {
                            // Look ahead for indirect reference `<obj> <gen> R`.
                            if i >= 0 {
                                let saved = *pos;
                                skip_pdf_ws(data, pos);
                                let gs = *pos;
                                while *pos < data.len() && data[*pos].is_ascii_digit() {
                                    *pos += 1;
                                }
                                if *pos > gs {
                                    if let Ok(gen_num) =
                                        std::str::from_utf8(&data[gs..*pos]).unwrap_or("").parse::<u16>()
                                    {
                                        skip_pdf_ws(data, pos);
                                        if data.get(*pos) == Some(&b'R')
                                            && data.get(*pos + 1).is_none_or(|&c| is_ws(c) || is_delim(c))
                                        {
                                            *pos += 1;
                                            return Ok(PdfVal::Ref(i as u32, gen_num));
                                        }
                                    }
                                }
                                *pos = saved;
                            }
                            return Ok(PdfVal::Int(i));
                        }
                    }
                    if let Some(f) = parse_fixed(tok) {
                        return Ok(PdfVal::Fixed(f));
                    }
                    Err(AutoTextError::PdfMalformed { at: start as u64, detail: "invalid PDF token".into() })
                }
            }
        }
    }
}

fn parse_name(data: &[u8], pos: &mut usize) -> String {
    if data.get(*pos) == Some(&b'/') {
        *pos += 1;
    }
    let mut out = Vec::new();
    while *pos < data.len() && !is_ws(data[*pos]) && !is_delim(data[*pos]) {
        if data[*pos] == b'#' && *pos + 2 < data.len() {
            if let (Some(h), Some(l)) = (hex_nibble(data[*pos + 1]), hex_nibble(data[*pos + 2])) {
                out.push((h << 4) | l);
                *pos += 3;
                continue;
            }
        }
        out.push(data[*pos]);
        *pos += 1;
    }
    // Other bytes keep apart names that differ only in them; no name that is compared has any.
    match String::from_utf8(out) {
        Ok(name) => name,
        Err(e) => e.as_bytes().iter().filter_map(|&b| byte_char(b)).collect(),
    }
}

fn byte_char(b: u8) -> Option<char> {
    if b.is_ascii() {
        Some(char::from(b))
    } else {
        char::from_u32(0xE000 + u32::from(b))
    }
}

fn parse_lit_str(data: &[u8], pos: &mut usize) -> Result<Vec<u8>, AutoTextError> {
    if data.get(*pos) != Some(&b'(') {
        return Err(AutoTextError::PdfMalformed { at: *pos as u64, detail: "expected '('".into() });
    }
    *pos += 1;
    let mut out = Vec::new();
    let mut depth = 1usize;
    while *pos < data.len() && depth > 0 {
        let b = data[*pos];
        *pos += 1;
        match b {
            b'\\' if *pos < data.len() => {
                let esc = data[*pos];
                *pos += 1;
                match esc {
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0C),
                    b'0'..=b'7' => {
                        let mut val = esc - b'0';
                        for _ in 0..2 {
                            if let Some(&d) = data.get(*pos) {
                                if (b'0'..=b'7').contains(&d) {
                                    val = val.wrapping_mul(8).wrapping_add(d - b'0');
                                    *pos += 1;
                                } else {
                                    break;
                                }
                            }
                        }
                        out.push(val);
                    }
                    b'\r' => {
                        if data.get(*pos) == Some(&b'\n') {
                            *pos += 1;
                        }
                    }
                    b'\n' => {}
                    other => out.push(other),
                }
            }
            b'(' => {
                depth += 1;
                out.push(b'(');
            }
            b')' => {
                depth -= 1;
                if depth > 0 {
                    out.push(b')');
                }
            }
            other => out.push(other),
        }
    }
    Ok(out)
}

fn parse_hex_str(data: &[u8], pos: &mut usize) -> Result<Vec<u8>, AutoTextError> {
    if data.get(*pos) != Some(&b'<') {
        return Err(AutoTextError::PdfMalformed { at: *pos as u64, detail: "expected '<'".into() });
    }
    *pos += 1;
    let mut out = Vec::new();
    let mut hi: Option<u8> = None;
    while *pos < data.len() {
        let b = data[*pos];
        *pos += 1;
        if b == b'>' {
            if let Some(h) = hi {
                out.push(h << 4);
            }
            return Ok(out);
        }
        if is_ws(b) {
            continue;
        }
        if let Some(nib) = hex_nibble(b) {
            if let Some(h) = hi.take() {
                out.push((h << 4) | nib);
            } else {
                hi = Some(nib);
            }
        }
    }
    Err(AutoTextError::PdfMalformed { at: *pos as u64, detail: "unterminated hex string".into() })
}

fn parse_fixed(slice: &[u8]) -> Option<Fix> {
    if slice.is_empty() {
        return None;
    }
    let mut i = 0usize;
    let neg = match slice[0] {
        b'-' => {
            i = 1;
            true
        }
        b'+' => {
            i = 1;
            false
        }
        _ => false,
    };
    if i >= slice.len() {
        return None;
    }
    let mut int_part: i128 = 0;
    let mut frac_part: i128 = 0;
    let mut frac_scale: i128 = MICRO;
    let mut saw_digit = false;
    let mut in_frac = false;
    while i < slice.len() {
        let b = slice[i];
        i += 1;
        if b == b'.' {
            if in_frac {
                return None;
            }
            in_frac = true;
        } else if b.is_ascii_digit() {
            saw_digit = true;
            let d = i128::from(b - b'0');
            if !in_frac {
                int_part = int_part.saturating_mul(10).saturating_add(d);
            } else if frac_scale > 1 {
                frac_scale /= 10;
                frac_part = frac_part.saturating_add(d.saturating_mul(frac_scale));
            }
        } else {
            return None;
        }
    }
    if !saw_digit {
        return None;
    }
    let mag = int_part.saturating_mul(MICRO).saturating_add(frac_part);
    Some(Fix(if neg { -mag } else { mag }))
}

fn read_uint_tok(data: &[u8], pos: &mut usize) -> Result<u64, AutoTextError> {
    skip_pdf_ws(data, pos);
    let start = *pos;
    while *pos < data.len() && data[*pos].is_ascii_digit() {
        *pos += 1;
    }
    if *pos == start {
        return Err(AutoTextError::PdfMalformed { at: start as u64, detail: "expected unsigned integer".into() });
    }
    std::str::from_utf8(&data[start..*pos])
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| AutoTextError::PdfMalformed { at: start as u64, detail: "integer overflow".into() })
}

pub(super) fn skip_pdf_ws(data: &[u8], pos: &mut usize) {
    while *pos < data.len() {
        let b = data[*pos];
        if is_ws(b) {
            *pos += 1;
        } else if b == b'%' {
            while *pos < data.len() && data[*pos] != b'\n' && data[*pos] != b'\r' {
                *pos += 1;
            }
        } else {
            break;
        }
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).and_then(|d| u8::try_from(d).ok())
}

fn is_ws(b: u8) -> bool {
    matches!(b, 0x00 | 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}

fn is_delim(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}
