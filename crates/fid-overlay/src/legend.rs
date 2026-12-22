//! The drawn legend of a colour-mapped deviation field. Every string in it is an edge of the
//! committed `ColorMapSpec`, moved to the display unit by an exact decimal shift, or an integer
//! count from the kernel's band result. Nothing is measured, binned or rounded here.
//!
//! This is the drawing that captures need (`VIZ.CAPTURE.ANIM`). Placement by command, the
//! percentages and the histogram of `VIZ.OVERLAY.LEGEND` are not built.
use crate::cmap::spec::{self, Catalogue, ColorMapSpec, Mode};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue as V};
use fid_geo_frame::LengthUnit;
use fid_num::kdec::Decimal;
use fid_render::{glyph::panel::Panel, scene::idtab::IdTable};
use fid_report_pdf::text::{bundled_font_bytes, bundled_manifest, LoadedFont, OUTLINE_UNITS};
use fid_scan_cmp::{band::Binned, DevStatus};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{Mesh, Rgb},
    state::ViewState,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The band result is not that of this colour map and field.
    Stale,
    /// Continuous maps have no bands to list.
    Mode,
    /// The unit is not a power of ten of the metre.
    Unit,
    Palette,
    Font,
    Ids,
}

/// One band, highest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub colour: [u8; 3],
    /// Decimal edges in the display unit; `None` is open.
    pub lower: Option<String>,
    pub upper: Option<String>,
    pub count: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Legend {
    pub unit: String,
    pub rows: Vec<Row>,
    pub no_data: u64,
    pub no_data_colour: [u8; 3],
    pub palette: String,
    pub field: Digest,
    pub spec: Digest,
    /// Of the samples and the colour map without any ID. It is printed, so whoever repeats an example in
    /// a project of their own gets the same picture; `field` and `spec` depend on the IDs of the project.
    pub content: Digest,
    /// What is doubtful about the values as a whole, such as a rough alignment. Drawn below the title.
    pub notes: Vec<String>,
}

fn rgb(hex: &str) -> Result<[u8; 3], Error> {
    let bits = hex.strip_prefix('#').and_then(|h| u32::from_str_radix(h, 16).ok()).ok_or(Error::Palette)?;
    let [_, r, g, b] = bits.to_be_bytes();
    Ok([r, g, b])
}
/// The renderer takes linear light and encodes it back to the same sRGB code.
pub fn linear(c: [u8; 3]) -> Rgb {
    c.map(|v| {
        let v = f64::from(v) / 255.;
        (if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }) as f32
    })
}

/// An edge in metres as a signed decimal of the display unit.
fn edge(metres: &str, unit: LengthUnit) -> Result<String, Error> {
    let places = match unit.symbol() {
        "m" => 0,
        "cm" => 2,
        "mm" => 3,
        "um" => 6,
        _ => return Err(Error::Unit),
    };
    let value = Decimal::parse(metres).and_then(|d| d.shift10(places)).map_err(|_| Error::Unit)?;
    plain(&value).ok_or(Error::Unit)
}
/// The exact value in positional notation, with a sign unless it is zero.
fn plain(d: &Decimal) -> Option<String> {
    let mut digits = d.coeff().to_string();
    let point = d.exp10();
    if d.is_zero() {
        return Some("0".into());
    }
    if !(-30..=30).contains(&point) {
        return None;
    }
    if point >= 0 {
        digits.extend(std::iter::repeat_n('0', point as usize));
    } else {
        let places = point.unsigned_abs() as usize;
        while digits.len() <= places {
            digits.insert(0, '0');
        }
        digits.insert(digits.len() - places, '.');
        digits = digits.trim_end_matches('0').trim_end_matches('.').to_owned();
    }
    Some(format!("{}{digits}", if d.is_negative() { '-' } else { '+' }))
}

impl Legend {
    /// `bands` is the kernel's result for the field and the edges of `spec`. `samples` is the digest of what
    /// was measured where, from [`samples`].
    pub fn new(
        spec: &ColorMapSpec,
        catalogue: &Catalogue,
        bands: &Binned,
        field: Digest,
        samples: Digest,
    ) -> Result<Self, Error> {
        let input = spec.input();
        let set = spec::to_band_set(spec).map_err(|_| Error::Stale)?;
        if bands.band_set_digest != set.digest() || bands.field_digest != field {
            return Err(Error::Stale);
        }
        if input.mode != Mode::Stepped {
            return Err(Error::Mode);
        }
        let colours = catalogue.colours(&input.palette).ok_or(Error::Palette)?;
        let edges = input.edges_m.iter().map(|e| edge(e, input.display_unit)).collect::<Result<Vec<_>, _>>()?;
        if colours.len() != edges.len() + 1 || bands.summary.len() != colours.len() {
            return Err(Error::Palette);
        }
        let mut rows = Vec::new();
        for (i, (colour, band)) in colours.iter().zip(&bands.summary).enumerate() {
            let lower = i.checked_sub(1).and_then(|k| edges.get(k)).cloned();
            rows.push(Row { colour: rgb(colour)?, lower, upper: edges.get(i).cloned(), count: band.count });
        }
        rows.reverse();
        let mut content = spec.content_json().map_err(|_| Error::Stale)?;
        content.extend(samples.as_str().bytes());
        Ok(Self {
            unit: input.display_unit.symbol().to_owned(),
            rows,
            no_data: bands.no_data_count,
            no_data_colour: NO_DATA,
            palette: format!("{}@{}", input.palette.id, input.palette.version),
            field,
            spec: spec.digest(),
            content: Digest::from_bytes(digest_bytes(&content).0),
            notes: Vec::new(),
        })
    }

    pub fn to_value(&self) -> V {
        let text = |s: &str| V::Str(s.to_owned());
        let opt = |s: &Option<String>| s.as_ref().map_or(V::Null, |s| text(s));
        let hex = |[r, g, b]: [u8; 3]| V::Str(format!("#{r:02x}{g:02x}{b:02x}"));
        let rows = self
            .rows
            .iter()
            .map(|r| {
                V::Obj(BTreeMap::from([
                    ("colour".into(), hex(r.colour)),
                    ("lower".into(), opt(&r.lower)),
                    ("upper".into(), opt(&r.upper)),
                    ("count".into(), V::Str(r.count.to_string())),
                ]))
            })
            .collect();
        let mut out = BTreeMap::from([
            ("colormap".into(), text(self.spec.as_str())),
            ("content".into(), text(self.content.as_str())),
            ("field".into(), text(self.field.as_str())),
            ("no_data".into(), V::Str(self.no_data.to_string())),
            ("no_data_colour".into(), hex(self.no_data_colour)),
            ("palette".into(), text(&self.palette)),
            ("rows".into(), V::Arr(rows)),
            ("unit".into(), text(&self.unit)),
        ]);
        if !self.notes.is_empty() {
            out.insert("notes".into(), V::Arr(self.notes.iter().map(|n| text(n)).collect()));
        }
        V::Obj(out)
    }
    /// SHA-256 of the canonical content.
    pub fn digest(&self) -> Result<Digest, Error> {
        let bytes = to_canonical_bytes(&self.to_value()).map_err(|_| Error::Stale)?;
        Ok(Digest::from_bytes(digest_bytes(&bytes).0))
    }
}

/// The digest of what is shown: where each sample is, its value and its status, and the corners of the
/// triangles between them. The digests of pieces are hashed again, so the memory it takes is small.
pub fn samples<E>(
    all: impl IntoIterator<Item = Result<([f64; 3], f64, DevStatus), E>>,
    triangles: impl IntoIterator<Item = [u64; 3]>,
) -> Result<Digest, E> {
    const PIECE: usize = 1 << 17;
    let (mut piece, mut digests) = (Vec::new(), Vec::new());
    let mut close = |piece: &mut Vec<u8>, least: usize| {
        if piece.len() >= least {
            digests.extend(digest_bytes(piece).0);
            piece.clear();
        }
    };
    for sample in all {
        let (at, value, status) = sample?;
        for x in at.into_iter().chain([value]) {
            // Adding zero makes negative zero positive.
            piece.extend((x + 0.).to_le_bytes());
        }
        piece.push(status as u8);
        close(&mut piece, PIECE);
    }
    // The end of the samples, always, so that none can be taken for a triangle.
    close(&mut piece, 0);
    for corner in triangles.into_iter().flatten() {
        piece.extend(corner.to_le_bytes());
        close(&mut piece, PIECE);
    }
    close(&mut piece, 0);
    Ok(Digest::from_bytes(digest_bytes(&digests).0))
}

/// Points without a value: a grey that no palette holds, never a band colour.
pub const NO_DATA: [u8; 3] = [0x6E, 0x74, 0x7C];

const PANEL: [u8; 3] = [0x20, 0x28, 0x31];
const TEXT: [u8; 3] = [0xF2, 0xF5, 0xF8];
const QUIET: [u8; 3] = [0xB6, 0xC0, 0xCB];
/// Notes stand out from the rest of the text; no palette has this yellow.
const NOTE: [u8; 3] = [0xFF, 0xD2, 0x4A];
const NOTE_LOOK: Look = Look { colour: NOTE, strong: true, right: false };
/// The height of a line of notes in units of the text height.
const NOTE_STEP: f64 = 1.45;
/// Width and margin of the panel in units of its text height.
const WIDTH: f64 = 16.5;
const MARGIN: f64 = 1.2;

/// The bundled report faces.
pub struct Pen {
    regular: LoadedFont,
    strong: LoadedFont,
}
impl Pen {
    pub fn new() -> Result<Self, Error> {
        let list = bundled_manifest().map_err(|_| Error::Font)?;
        let load = |bold: bool| {
            let entry = list
                .fonts
                .iter()
                .find(|f| f.id.as_str().contains("sans") && (f.weight >= 600) == bold)
                .ok_or(Error::Font)?;
            LoadedFont::load(entry, bundled_font_bytes(entry.id.as_str()).ok_or(Error::Font)?).map_err(|_| Error::Font)
        };
        Ok(Self { regular: load(false)?, strong: load(true)? })
    }
    fn font(&self, strong: bool) -> &LoadedFont {
        if strong {
            &self.strong
        } else {
            &self.regular
        }
    }
    pub fn width(&self, text: &str, size: f64, strong: bool) -> Result<f64, Error> {
        let font = self.font(strong);
        let mut units = 0u64;
        for c in text.chars() {
            units += u64::from(font.advance_units(font.glyph_for(c).ok_or(Error::Font)?));
        }
        Ok(units as f64 * size / f64::from(font.units_per_em()))
    }
    /// `at` is the left end of the baseline, in pixels from the top left corner.
    fn write(&self, panel: &mut Panel, text: &str, at: [f64; 2], size: f64, look: Look) -> Result<(), Error> {
        let font = self.font(look.strong);
        let scale = size / f64::from(font.units_per_em());
        let mut x = if look.right { at[0] - self.width(text, size, look.strong)? } else { at[0] };
        for c in text.chars() {
            let glyph = font.glyph_for(c).ok_or(Error::Font)?;
            let outline = font.outline(glyph).ok_or(Error::Font)?;
            let units = |v: i64| v as f64 / OUTLINE_UNITS as f64 * scale;
            let placed: Vec<Vec<_>> =
                outline.iter().map(|c| c.iter().map(|p| [x + units(p[0]), at[1] - units(p[1])]).collect()).collect();
            panel.fill(&placed, linear(look.colour));
            x += f64::from(font.advance_units(glyph)) * scale;
        }
        Ok(())
    }
}
#[derive(Clone, Copy)]
struct Look {
    colour: [u8; 3],
    strong: bool,
    right: bool,
}
const PLAIN: Look = Look { colour: TEXT, strong: false, right: false };

/// Digits in groups of three.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Text height that keeps the legend readable when the picture is shown at half its width.
pub fn text_px(view: &ViewState) -> f64 {
    let v = view.viewport;
    (f64::from(v.height_px) / 34.).min(f64::from(v.width_px) / 52.)
}
/// Pixels from the left edge that the legend and its margin take.
pub fn reserved_px(view: &ViewState) -> f64 {
    text_px(view) * (WIDTH + MARGIN)
}

/// The notes as lines that fit into a panel of `width`: broken between words, never cut.
fn lines(notes: &[String], pen: &Pen, size: f64, width: f64) -> Result<Vec<String>, Error> {
    let mut out: Vec<String> = Vec::new();
    for note in notes {
        let mut line = String::new();
        for word in note.split_whitespace() {
            let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if line.is_empty() || pen.width(&longer, size, true)? <= width {
                line = longer;
            } else {
                out.push(std::mem::replace(&mut line, word.to_owned()));
            }
        }
        out.push(line);
    }
    Ok(out)
}
/// Width that the text of a panel has.
fn inner_width(size: f64) -> f64 {
    size * (WIDTH - 1.8)
}

/// Only the notes, at the lower left: for a picture that has colours but no legend.
pub fn draw_notes(
    notes: &[String],
    pen: &Pen,
    view: &ViewState,
    entity: Uuid,
    ids: &mut IdTable,
) -> Result<Mesh, Error> {
    let size = text_px(view);
    let list = lines(notes, pen, size, inner_width(size))?;
    let mut panel = Panel::new(entity, view, ids).map_err(|_| Error::Ids)?;
    let height = size * (NOTE_STEP * list.len() as f64 + 1.);
    let (left, top) = (size * MARGIN, f64::from(view.viewport.height_px) - height - size * MARGIN);
    panel.rect([left, top, size * WIDTH, height], linear(PANEL));
    panel.raise();
    for (i, line) in list.iter().enumerate() {
        pen.write(&mut panel, line, [left + size * 0.9, top + size * (NOTE_STEP * (i + 1) as f64)], size, NOTE_LOOK)?;
    }
    Ok(panel.into_mesh())
}

/// A panel at the left edge, centred in height: title, notes, one row per band, points without a value
/// and the digests that tie it to the result.
pub fn draw(legend: &Legend, pen: &Pen, view: &ViewState, entity: Uuid, ids: &mut IdTable) -> Result<Mesh, Error> {
    let size = text_px(view);
    let step = size * 1.75;
    let small = size * 0.78;
    let mut panel = Panel::new(entity, view, ids).map_err(|_| Error::Ids)?;
    let notes = lines(&legend.notes, pen, size, inner_width(size))?;
    let height = size * (5.4 + NOTE_STEP * notes.len() as f64) + step * (legend.rows.len() + 1) as f64 + small * 4.05;
    let (left, top) = (size * MARGIN, (f64::from(view.viewport.height_px) - height).max(0.) / 2.);
    let right = left + size * (WIDTH - 0.9);
    panel.rect([left, top, size * WIDTH, height], linear(PANEL));
    panel.raise();
    let inner = left + size * 0.9;
    let mut y = top + size * 1.8;
    let title = format!("Deviation ({})", legend.unit);
    pen.write(&mut panel, &title, [inner, y], size * 1.2, Look { strong: true, ..PLAIN })?;
    for line in &notes {
        y += size * NOTE_STEP;
        pen.write(&mut panel, line, [inner, y], size, NOTE_LOOK)?;
    }
    y += size * 1.8;
    let quiet = Look { colour: QUIET, ..PLAIN };
    pen.write(&mut panel, "Band", [inner, y], small, quiet)?;
    pen.write(&mut panel, "Scan points", [right, y], small, Look { right: true, ..quiet })?;
    y += size * 0.7;
    let count = Look { right: true, ..PLAIN };
    for row in &legend.rows {
        panel.rect([inner, y, size * 1.7, step], linear(row.colour));
        let base = y + step / 2. + size * 0.35;
        let label = match (&row.lower, &row.upper) {
            (Some(a), Some(b)) => format!("{a} to {b}"),
            (Some(a), None) => format!("above {a}"),
            (None, Some(b)) => format!("below {b}"),
            (None, None) => "all".to_owned(),
        };
        pen.write(&mut panel, &label, [inner + size * 2.4, base], size, PLAIN)?;
        pen.write(&mut panel, &grouped(row.count), [right, base], size, count)?;
        y += step;
    }
    y += size * 0.4;
    panel.rect([inner, y + step * 0.15, size * 1.7, step * 0.7], linear(legend.no_data_colour));
    let base = y + step / 2. + size * 0.35;
    pen.write(&mut panel, "no value", [inner + size * 2.4, base], size, PLAIN)?;
    pen.write(&mut panel, &grouped(legend.no_data), [right, base], size, count)?;
    y += step + small * 1.9;
    let short = |d: Digest| d.hex().chars().take(12).collect::<String>();
    for line in [format!("palette {}", legend.palette), format!("content {}", short(legend.content))] {
        pen.write(&mut panel, &line, [inner, y], small, quiet)?;
        y += small * 1.35;
    }
    Ok(panel.into_mesh())
}
