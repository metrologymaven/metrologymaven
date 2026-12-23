//! The drawn legend of a colour-mapped deviation field. Every string in it is an edge of the
//! committed `ColorMapSpec`, moved to the display unit by an exact decimal shift, or an integer
//! count from the kernel's band result. Nothing is measured, binned or rounded here.
//!
//! This is the drawing that captures need (`VIZ.CAPTURE.ANIM`). Placement by command, the
//! percentages, the histogram and the IDs of palette and formatter of `VIZ.OVERLAY.LEGEND` are not built: a
//! visitor of a published picture cannot make anything of an ID, and the manifest has them.
use crate::cmap::{
    metal::Metal,
    shade::{Class, Limits, Shade, Shading, NO_DATA_COLOURS},
    side::{self, Below},
    spec::{self, ColorMapSpec, Mode},
};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue as V};
use fid_geo_frame::LengthUnit;
use fid_num::{
    fmt::{format, FormatSpec, FormatterId, Precision, Unit},
    kdec::Decimal,
};
use fid_render::{glyph::panel::Panel, scene::idtab::IdTable};
use fid_report_pdf::text::{bundled_font_bytes, bundled_manifest, LoadedFont, OUTLINE_UNITS};
use fid_scan_cmp::{band::Binned, DevStatus};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{Mesh, Paint, Rgb},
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
    /// The picture is too small for what it has to say.
    Room,
    /// A value that rests on a claim is badged as measured.
    Claimed,
}

/// One band, highest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub colour: [u8; 3],
    /// Decimal edges in the display unit; `None` is open.
    pub lower: Option<String>,
    pub upper: Option<String>,
    pub count: u64,
    /// Drawn as metal in place of the colour, in the realistic look.
    pub metal: bool,
    /// Under the lines of a band below nominal.
    pub below: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Legend {
    pub unit: LengthUnit,
    pub rows: Vec<Row>,
    /// The edges in metres as the colour map has them, where `rows` has them rounded.
    pub exact_edges_m: Option<Vec<String>>,
    pub no_data: u64,
    pub palette: String,
    pub field: Digest,
    pub spec: Digest,
    /// Of the samples and the colour map without any ID, so whoever repeats an example in a project of their
    /// own gets the same one; `field` and `spec` depend on the IDs of the project. The manifest has it.
    pub content: Digest,
    /// What a picture cannot show by itself: points can hide each other, and a triangle has one colour.
    pub facts: Facts,
    /// What is doubtful about the values as a whole, such as a rough alignment. Drawn below the title.
    pub notes: Vec<String>,
    /// Said below the facts, for example what a mark means.
    pub remarks: Vec<String>,
    /// The edges of the rows in metres.
    pub edges_m: Vec<[Option<f64>; 2]>,
}

/// Points that a comparison did not judge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Unjudged {
    /// Those with no nominal surface within the search distance...
    pub far: u64,
    /// ...of them the distance of the furthest, `None` where it is not known, zero without any, and the search distance, in metres.
    pub farthest_m: Option<f64>,
    /// What that distance is at least: the largest one that is known, or the search distance if none is.
    pub least_m: f64,
    pub radius_m: f64,
    /// Those with a surface within that distance that does not match: it faces another way, ends there, or has
    /// no certain side.
    pub unmatched: u64,
    /// Those for which the search for the nearest nominal point had no answer: how far they are is not known.
    pub no_answer: u64,
}
impl Unjudged {
    /// What a person can do about those that are too far away.
    pub const COMPARE_AGAIN: &str = "compare again with a larger search distance";

    pub fn count(&self) -> u64 {
        self.far.saturating_add(self.unmatched).saturating_add(self.no_answer)
    }
    /// To be drawn as what is doubtful: a missing area can be the worst one. Short, so that small pictures hold
    /// them; the largest distance is in the manifest.
    pub fn notes(&self, unit: LengthUnit) -> Result<Vec<String>, Error> {
        let points = |n: u64| format!("{} {} not judged", grouped(n), if n == 1 { "point" } else { "points" });
        let mut out = Vec::new();
        if self.far > 0 {
            let (radius, unit) = length(self.radius_m, unit)?;
            let short = radius.trim_end_matches('0').trim_end_matches('.');
            let radius = if radius.contains('.') { short } else { &radius };
            out.push(format!("{}: no surface within {radius} {}", points(self.far), unit.symbol()));
        }
        if self.unmatched > 0 {
            out.push(format!("{}: no match found there", points(self.unmatched)));
        }
        if self.no_answer > 0 {
            out.push(format!("{}: deviation not found", points(self.no_answer)));
        }
        Ok(out)
    }
}

/// How many samples a reader has to look for, and how far the furthest is from nominal.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    /// Of these samples...
    pub total: u64,
    /// ...so many are outside the tolerance limits. `None` when no limits are known.
    pub outside: Option<u64>,
    /// ...so many beyond the first or last edge of the scale...
    pub beyond: u64,
    /// ...and so many have no value.
    pub no_data: u64,
    /// The value farthest from nominal in metres, with its sign. `None` when no sample has a value.
    pub largest: Option<f64>,
    /// Whether triangles stand for samples.
    pub surface: bool,
    /// Of those without a value the ones that the comparison did not judge.
    pub unjudged: Option<Unjudged>,
}
impl Facts {
    pub fn of(samples: &[Shade], limits: Limits, surface: bool) -> Self {
        let count = |class| samples.iter().filter(|s| s.class == class).count() as u64;
        let outside = limits.are_known().then(|| count(Class::OutsideLimits));
        let values = samples.iter().filter(|s| s.class != Class::NoData).map(|s| s.value);
        Self {
            total: samples.len() as u64,
            outside,
            beyond: count(Class::Beyond),
            no_data: count(Class::NoData),
            largest: values.max_by(|a, b| a.abs().total_cmp(&b.abs()).then(a.total_cmp(b))),
            surface,
            unjudged: None,
        }
    }
    /// For a manifest.
    pub fn to_value(&self) -> V {
        V::Obj(BTreeMap::from([
            ("total".into(), V::Str(self.total.to_string())),
            ("outside_limits".into(), self.outside.map_or(V::Null, |n| V::Str(n.to_string()))),
            ("beyond_scale".into(), V::Str(self.beyond.to_string())),
            ("no_data".into(), V::Str(self.no_data.to_string())),
            ("largest_deviation_m".into(), self.largest.map_or(V::Null, |n| V::Num(n + 0.))),
            ("triangles_show_worst_corner".into(), V::Bool(self.surface)),
            (
                "not_judged".into(),
                self.unjudged.map_or(V::Null, |u| {
                    V::Obj(BTreeMap::from([
                        ("count".into(), V::Str(u.count().to_string())),
                        ("too_far".into(), V::Str(u.far.to_string())),
                        ("unmatched".into(), V::Str(u.unmatched.to_string())),
                        ("no_answer".into(), V::Str(u.no_answer.to_string())),
                        ("largest_distance_m".into(), u.farthest_m.map_or(V::Null, V::Num)),
                        ("search_radius_m".into(), V::Num(u.radius_m)),
                    ]))
                }),
            ),
        ]))
    }
    /// The counts and the largest deviation, a text of the kernel's formatter in the display unit.
    fn counts(&self, unit: LengthUnit, no_data: bool) -> Result<Vec<String>, Error> {
        let of = |n: u64| format!("{} of {} points", grouped(n), grouped(self.total));
        // What was not judged is not counted among the good ones.
        let judged = self.total.saturating_sub(self.no_data);
        let judged = |n: u64| match self.unjudged {
            Some(_) => format!("{} of {} judged", grouped(n), grouped(judged)),
            // Points that were left out by a selection were not compared.
            None if self.no_data > 0 => format!("{} of {} compared", grouped(n), grouped(judged)),
            None => of(n),
        };
        let mut out = vec![match self.outside {
            // The colours decide nothing about the part, and the count does not either.
            Some(n) => format!("Beyond the limits: {}, no decision", judged(n)),
            None => format!("{} beyond the scale", judged(self.beyond)),
        }];
        // The note says it when that is why none of them has a value.
        let said = self.unjudged.is_some_and(|u| u.count() == self.no_data);
        if no_data && self.no_data > 0 && !said {
            out.push(format!("{} without a value", of(self.no_data)));
        }
        out.push(match self.largest {
            Some(metres) => {
                let (text, unit) = length(metres, unit)?;
                // Below the title of a legend, "Deviation", the word is not needed again.
                let what = match (self.unjudged, no_data) {
                    (None, _) => "Largest deviation",
                    (Some(_), true) => "Largest judged deviation",
                    (Some(_), false) => "Largest judged:",
                };
                // What rounds to zero has no sign.
                let plus = if metres > 0. && text.contains(|c| matches!(c, '1'..='9')) { "+" } else { "" };
                format!("{what} {plus}{text} {}", unit.symbol())
            }
            None => "No point has a value".to_owned(),
        });
        Ok(out)
    }
    /// The lines of a picture that has a legend, whose key counts the points without data.
    pub fn lines(&self, unit: LengthUnit) -> Result<Vec<String>, Error> {
        Ok(framed(self.outside.is_none(), self.surface, self.counts(unit, false)?))
    }
}
/// A length as the kernel writes it, a tenth of a micrometre or finer in every unit, so that a deviation
/// never reads as zero.
pub(crate) fn length(metres: f64, unit: LengthUnit) -> Result<(String, Unit), Error> {
    length_beside(metres, unit, None)
}
/// The same, with as many digits more as it takes that a value beyond a limit does not read as the limit.
pub(crate) fn length_beside(
    metres: f64,
    unit: LengthUnit,
    limits: Option<fid_num::fmt::Limits>,
) -> Result<(String, Unit), Error> {
    let (unit, decimals) = match unit {
        LengthUnit::M => (Unit::M, 7),
        LengthUnit::Um => (Unit::Um, 1),
        LengthUnit::In => (Unit::In, 6),
        // The formatter has no centimetres or feet; the text says which unit it uses.
        _ => (Unit::Mm, 4),
    };
    let precision = Precision::Decimals(decimals);
    let spec = FormatSpec { formatter: FormatterId::LENGTH_V1, unit, precision, limits };
    Ok((format(metres, &spec).map_err(|_| Error::Unit)?.value, unit))
}
/// What holds for all of the map, around the counts.
fn framed(no_limits: bool, surface: bool, counts: Vec<String>) -> Vec<String> {
    let before = no_limits.then(|| "No tolerance given".to_owned());
    let after = surface.then(|| "A triangle shows its worst corner".to_owned());
    before.into_iter().chain(counts).chain(after).collect()
}
/// The lines of a picture without a legend that shows the maps of these elements. Each has its unit, and a
/// name that is written when there are several.
pub fn fact_lines(all: &[(String, Facts, LengthUnit)]) -> Result<Vec<String>, Error> {
    let mut counts = Vec::new();
    for (name, facts, unit) in all {
        if all.len() > 1 {
            counts.push(format!("{name}:"));
        }
        counts.extend(facts.counts(*unit, true)?);
    }
    let any = |f: fn(&Facts) -> bool| all.iter().any(|(_, facts, _)| f(facts));
    Ok(framed(any(|f| f.outside.is_none()), any(|f| f.surface), counts))
}

/// The renderer takes linear light and encodes it back to the same sRGB code.
pub fn linear(c: [u8; 3]) -> Rgb {
    c.map(|v| {
        let v = f64::from(v) / 255.;
        (if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }) as f32
    })
}

/// An edge in metres as a signed decimal of the display unit.
pub(crate) fn edge(metres: &str, unit: LengthUnit) -> Result<String, Error> {
    let places = match unit.symbol() {
        "m" => 0,
        "cm" => 2,
        "mm" => 3,
        "um" => 6,
        // Inches are no power of ten of the metre. An edge that was typed in inches comes out as it was typed,
        // any other to a millionth, as the kernel rounds it.
        "in" => {
            let metres = Decimal::parse(metres).and_then(|d| d.to_f64()).map_err(|_| Error::Unit)?;
            let (text, _) = length(metres, unit)?;
            let short = text.trim_end_matches('0').trim_end_matches('.');
            let above = !short.starts_with('-') && short.contains(|c| ('1'..='9').contains(&c));
            return Ok(match short {
                // Not an edge at zero, only too near to it to be written.
                "" | "0" | "-0" if metres != 0. => return Err(Error::Unit),
                "" | "0" | "-0" => "0".to_owned(),
                _ if above => format!("+{short}"),
                _ => short.to_owned(),
            });
        }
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

/// Said below the facts when the edges are not exact.
const ROUNDED: &str = "Edges rounded to 0.000001 in";

impl Legend {
    /// `bands` is the kernel's result for the field and the edges of `spec`, and `shading` what
    /// [`crate::cmap::shade::shade_field`] made of it, so that the key has the colours of the part.
    /// `samples` is the digest of what was measured where, from [`samples`].
    pub fn new(
        spec: &ColorMapSpec,
        bands: &Binned,
        shading: &Shading,
        field: Digest,
        samples: Digest,
        surface: bool,
    ) -> Result<Self, Error> {
        let input = spec.input();
        let set = spec::to_band_set(spec).map_err(|_| Error::Stale)?;
        if bands.band_set_digest != set.digest() || bands.field_digest != field {
            return Err(Error::Stale);
        }
        if input.mode != Mode::Stepped {
            return Err(Error::Mode);
        }
        let edges = input.edges_m.iter().map(|e| edge(e, input.display_unit)).collect::<Result<Vec<_>, _>>()?;
        // Two edges that are written alike would give a band without a width.
        if edges.windows(2).any(|e| e[0] == e[1]) {
            return Err(Error::Unit);
        }
        if shading.key.len() != edges.len() + 1 {
            return Err(Error::Palette);
        }
        let mut rows = Vec::new();
        for (i, band) in shading.key.iter().enumerate() {
            let lower = i.checked_sub(1).and_then(|k| edges.get(k)).cloned();
            let count = band.count.ok_or(Error::Mode)?;
            rows.push(Row {
                colour: band.colour,
                lower,
                upper: edges.get(i).cloned(),
                count,
                metal: false,
                below: false,
            });
        }
        rows.reverse();
        let mut content = spec.content_json().map_err(|_| Error::Stale)?;
        content.extend(samples.as_str().bytes());
        // An edge that was typed in inches is written as it was typed; any other is off by up to half a
        // millionth of an inch, far above the noise of this comparison.
        let is_rounded = |(metres, shown): (&String, &String)| {
            let shown = shown.trim_start_matches('+').parse::<f64>().ok();
            let metres = metres.parse::<f64>().ok();
            shown.zip(metres).is_none_or(|(s, m)| (s * 0.0254 - m).abs() > 1e-15)
        };
        let rounded = matches!(input.display_unit, LengthUnit::In) && input.edges_m.iter().zip(&edges).any(is_rounded);
        Ok(Self {
            unit: input.display_unit,
            rows,
            exact_edges_m: rounded.then(|| input.edges_m.iter().map(|e| e.to_string()).collect()),
            no_data: shading.no_data,
            palette: format!("{}@{}", input.palette.id, input.palette.version),
            field,
            spec: spec.digest(),
            content: Digest::from_bytes(digest_bytes(&content).0),
            facts: Facts::of(&shading.samples, shading.limits, surface),
            notes: Vec::new(),
            remarks: Vec::new(),
            edges_m: shading.key.iter().rev().map(|b| [b.from, b.to]).collect(),
        })
    }

    /// Says which band is metal in the realistic look. The words name the band and judge nothing.
    pub fn show_metal(&mut self, metal: Metal) -> Result<(), Error> {
        for (row, edges) in self.rows.iter_mut().zip(&self.edges_m) {
            row.metal = metal.has_band(row.colour, *edges);
        }
        self.remarks.extend(metal_words(metal, &self.rows, &self.edges_m, self.unit)?);
        Ok(())
    }

    /// Puts the lines of what is below nominal on its bands, and says what they mean. A band that is metal has none.
    pub fn show_below(&mut self, below: &Below) {
        self.rows.iter_mut().for_each(|r| r.below = !r.metal && below.has(r.colour));
        self.remarks.extend(side::words([below]));
    }

    pub fn to_value(&self) -> V {
        let text = |s: &str| V::Str(s.to_owned());
        let opt = |s: &Option<String>| s.as_ref().map_or(V::Null, |s| text(s));
        let hex = |[r, g, b]: [u8; 3]| V::Str(format!("#{r:02x}{g:02x}{b:02x}"));
        let rows = self
            .rows
            .iter()
            .map(|r| {
                let mut row = BTreeMap::from([
                    ("colour".into(), hex(r.colour)),
                    ("lower".into(), opt(&r.lower)),
                    ("upper".into(), opt(&r.upper)),
                    ("count".into(), V::Str(r.count.to_string())),
                ]);
                if r.metal {
                    row.insert("shown_as".into(), text("metal"));
                }
                if r.below {
                    row.insert("under_lines".into(), V::Bool(true));
                }
                V::Obj(row)
            })
            .collect();
        let mut out = BTreeMap::from([
            ("colormap".into(), text(self.spec.as_str())),
            ("content".into(), text(self.content.as_str())),
            ("field".into(), text(self.field.as_str())),
            // Of the largest deviation. The edges are the decimals of the colour map, moved to the unit, or for
            // inches rounded by the same formatter.
            ("formatter".into(), text(&FormatterId::LENGTH_V1.to_string())),
            ("no_data".into(), V::Str(self.no_data.to_string())),
            ("no_data_colours".into(), V::Arr(NO_DATA_COLOURS.map(hex).to_vec())),
            ("palette".into(), text(&self.palette)),
            ("rows".into(), V::Arr(rows)),
            ("unit".into(), text(self.unit.symbol())),
            ("facts".into(), self.facts.to_value()),
        ]);
        if let Some(edges) = &self.exact_edges_m {
            out.insert("edges_rounded".into(), V::Bool(true));
            out.insert("exact_edges_m".into(), V::Arr(edges.iter().map(|e| text(e)).collect()));
        }
        if !self.notes.is_empty() {
            out.insert("notes".into(), V::Arr(self.notes.iter().map(|n| text(n)).collect()));
        }
        if !self.remarks.is_empty() {
            out.insert("remarks".into(), V::Arr(self.remarks.iter().map(|n| text(n)).collect()));
        }
        V::Obj(out)
    }
    /// SHA-256 of the canonical content.
    pub fn digest(&self) -> Result<Digest, Error> {
        let bytes = to_canonical_bytes(&self.to_value()).map_err(|_| Error::Stale)?;
        Ok(Digest::from_bytes(digest_bytes(&bytes).0))
    }
}

/// "Within -0.02 to +0.02 mm: shown as metal".
fn metal_words(
    metal: Metal,
    rows: &[Row],
    edges_m: &[[Option<f64>; 2]],
    unit: LengthUnit,
) -> Result<Option<String>, Error> {
    let limit = |x: Option<f64>| -> Result<_, Error> {
        let Some(metres) = x else { return Ok(None) };
        let (text, unit) = length(metres, unit)?;
        let short = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
        Ok(Some(format!("{}{short} {}", if metres > 0. { "+" } else { "" }, unit.symbol())))
    };
    let what = match metal {
        Metal::Limits(l, _) => match (limit(l.lower)?, limit(l.upper)?) {
            (Some(a), Some(b)) => format!("the limits {a} to {b}"),
            (Some(a), None) => format!("the lower limit {a}"),
            (None, Some(b)) => format!("the upper limit {b}"),
            (None, None) => return Ok(None),
        },
        Metal::Band(colour) => match rows.iter().find(|r| r.colour == colour) {
            Some(row) => format!("{} {}", row.label(), unit.symbol()),
            None => return Ok(None),
        },
        Metal::Nothing => return Ok(None),
    };
    let scale = if metal.ends_with_scale(edges_m) { " and the scale" } else { "" };
    Ok(Some(format!("Within {what}{scale}: shown as metal")))
}
/// The same words for a picture without a legend.
pub fn metal_line(metal: Metal, spec: &ColorMapSpec, shading: &Shading) -> Result<Option<String>, Error> {
    let input = spec.input();
    let edges = input.edges_m.iter().map(|e| edge(e, input.display_unit)).collect::<Result<Vec<_>, _>>()?;
    let row = |(i, b): (usize, &crate::cmap::shade::KeyBand)| Row {
        colour: b.colour,
        lower: i.checked_sub(1).and_then(|k| edges.get(k)).cloned(),
        upper: edges.get(i).cloned(),
        count: b.count.unwrap_or(0),
        metal: false,
        below: false,
    };
    let rows: Vec<Row> = shading.key.iter().enumerate().map(row).collect();
    let edges: Vec<_> = shading.key.iter().map(|b| [b.from, b.to]).collect();
    metal_words(metal, &rows, &edges, input.display_unit)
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

pub(crate) const PANEL: [u8; 3] = [0x20, 0x28, 0x31];
pub(crate) const TEXT: [u8; 3] = [0xF2, 0xF5, 0xF8];
pub(crate) const QUIET: [u8; 3] = [0xB6, 0xC0, 0xCB];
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
    /// Whether both faces have this letter.
    pub(crate) fn has(&self, c: char) -> bool {
        [&self.regular, &self.strong].iter().all(|f| f.glyph_for(c).is_some_and(|g| f.outline(g).is_some()))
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
    pub(crate) fn write(
        &self,
        panel: &mut Panel,
        text: &str,
        at: [f64; 2],
        size: f64,
        look: Look,
    ) -> Result<(), Error> {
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
pub(crate) struct Look {
    pub colour: [u8; 3],
    pub strong: bool,
    pub right: bool,
}
pub(crate) const PLAIN: Look = Look { colour: TEXT, strong: false, right: false };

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

/// Least text height in pixels. The small lines are 0.78 of it.
const LEAST: f64 = 9.;
/// Least height of any text in rendered pixels. With less, the thin strokes of a letter fall between the
/// samples, and a plus can lose a bar and read as a minus.
const LEAST_RENDERED: f64 = 20.;
const SMALL: f64 = 0.78;

/// Text height that keeps the legend readable when the picture is shown at half its width.
pub fn text_px(view: &ViewState) -> f64 {
    let v = view.viewport;
    (f64::from(v.height_px) / 34.).min(f64::from(v.width_px) / 52.).max(LEAST)
}
/// Pixels from the left edge that the legend or the notes and their margin take.
pub fn reserved_px(view: &ViewState) -> f64 {
    text_px(view) * (WIDTH + MARGIN)
}
/// How many times larger a picture has to be rendered, so that its smallest text of `px` is all there.
pub fn supersample(px: f64) -> u32 {
    (LEAST_RENDERED / px.max(1.)).ceil().max(1.) as u32
}
/// The text height at which something fits: `height` of a text height. An error when that is too small.
fn fitted(view: &ViewState, height: impl Fn(f64) -> Result<f64, Error>) -> Result<f64, Error> {
    let (width_px, height_px) = (f64::from(view.viewport.width_px), f64::from(view.viewport.height_px));
    let mut size = text_px(view);
    let (needs, room) = (height(size)?, height_px * 0.96);
    if needs > room {
        // Lines break at the same words at any size, so one step is enough.
        size *= room / needs;
    }
    let wide = size * (WIDTH + MARGIN);
    if size < LEAST * 0.999 || wide > width_px * 0.6 {
        return Err(Error::Room);
    }
    Ok(size)
}

/// The notes as lines that fit into a panel of `width`: broken between words, never cut.
fn lines(notes: &[String], pen: &Pen, size: f64, width: f64) -> Result<Vec<String>, Error> {
    let mut out: Vec<String> = Vec::new();
    for note in notes {
        let mut line = String::new();
        for word in note.split_whitespace() {
            let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
            if pen.width(&longer, size, true)? <= width {
                line = longer;
                continue;
            }
            if !line.is_empty() {
                out.push(std::mem::take(&mut line));
            }
            // A word that is longer than a row goes over several.
            for c in word.chars() {
                line.push(c);
                if line.chars().count() > 1 && pen.width(&line, size, true)? > width {
                    line.pop();
                    out.push(std::mem::replace(&mut line, c.to_string()));
                }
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

/// Notes and facts of a picture that has a map but no legend, laid out for its size.
pub struct NotePanel {
    size: f64,
    lines: Vec<(String, f64, Look)>,
}
impl NotePanel {
    pub fn new(notes: &[String], facts: &[String], pen: &Pen, view: &ViewState) -> Result<Self, Error> {
        let laid = |size: f64| -> Result<Vec<_>, Error> {
            let notes = lines(notes, pen, size, inner_width(size))?.into_iter().map(|l| (l, size, NOTE_LOOK));
            let facts = lines(facts, pen, size * 0.9, inner_width(size))?.into_iter().map(|l| (l, size * 0.9, PLAIN));
            Ok(notes.chain(facts).collect())
        };
        let size = fitted(view, |size| Ok(size * (NOTE_STEP * laid(size)?.len() as f64 + 1. + 2. * MARGIN)))?;
        Ok(Self { size, lines: laid(size)? })
    }
    /// Height of the smallest text in pixels.
    pub fn smallest_px(&self) -> f64 {
        self.size * 0.9
    }
    /// Where the panel stands, in pixels: left, top, width and height. At the lower left.
    pub fn rect(&self, view: &ViewState) -> [f64; 4] {
        let height = self.size * (NOTE_STEP * self.lines.len() as f64 + 1.);
        let left = self.size * MARGIN;
        [left, f64::from(view.viewport.height_px) - height - left, self.size * WIDTH, height]
    }
    pub fn draw(&self, pen: &Pen, view: &ViewState, entity: Uuid, ids: &mut IdTable) -> Result<Mesh, Error> {
        let size = self.size;
        let mut panel = Panel::new(entity, view, ids).map_err(|_| Error::Ids)?;
        let [left, top, wide, height] = self.rect(view);
        panel.rect([left, top, wide, height], linear(PANEL));
        panel.raise();
        for (i, (line, high, look)) in self.lines.iter().enumerate() {
            let at = [left + size * 0.9, top + size * (NOTE_STEP * (i + 1) as f64)];
            pen.write(&mut panel, line, at, *high, *look)?;
        }
        Ok(panel.into_mesh())
    }
}

/// A field that looks like metal: grey, with a bright streak across.
fn sheen(panel: &mut Panel, [left, top, wide, high]: [f64; 4]) {
    const STRIPES: [u8; 12] = [0x6c, 0x78, 0x8a, 0xa2, 0xc4, 0xee, 0xf6, 0xd0, 0xac, 0x92, 0x80, 0x72];
    let each = wide / STRIPES.len() as f64;
    for (i, grey) in STRIPES.iter().enumerate() {
        panel.rect([left + i as f64 * each, top, each, high], linear([*grey; 3]));
    }
}

impl Row {
    /// A band holds its upper edge and not its lower one.
    fn label(&self) -> String {
        match (&self.lower, &self.upper) {
            (Some(a), Some(b)) => format!("{a} to {b}"),
            (Some(a), None) => format!("Above {a}"),
            (None, Some(b)) => format!("Up to {b}"),
            (None, None) => "all".to_owned(),
        }
    }
}

/// A legend laid out for the size of a picture: title, notes, one row per band, points without data, the
/// facts. Everything becomes smaller when it would not fit.
pub struct Layout<'a> {
    legend: &'a Legend,
    size: f64,
    /// Text height of the bands.
    label: f64,
    height: f64,
    notes: Vec<String>,
    facts: Vec<String>,
}
impl<'a> Layout<'a> {
    pub fn new(legend: &'a Legend, pen: &Pen, view: &ViewState) -> Result<Self, Error> {
        let mut all = legend.facts.lines(legend.unit)?;
        all.extend(legend.exact_edges_m.is_some().then(|| ROUNDED.to_owned()));
        all.extend(legend.remarks.iter().cloned());
        let laid = |size: f64| -> Result<_, Error> {
            let notes = lines(&legend.notes, pen, size, inner_width(size))?;
            let facts = lines(&all, pen, size * 0.9, inner_width(size))?;
            let rows = size * 1.75 * (legend.rows.len() + 1) as f64;
            let height = size * (5.2 + NOTE_STEP * (notes.len() + facts.len()) as f64) + rows + size * 1.1;
            Ok((notes, facts, height))
        };
        let size = fitted(view, |size| Ok(laid(size)?.2))?;
        let (notes, facts, height) = laid(size)?;
        // Long edges are written smaller, all of them alike, so that none runs into its count.
        let mut widest = 0f64;
        for row in &legend.rows {
            let count = pen.width(&grouped(row.count), 1., false)?;
            widest = widest.max(pen.width(&row.label(), 1., false)? + count);
        }
        let label = size.min(size * (WIDTH - 1.8 - 2.4 - 0.6) / widest.max(1.));
        if label < LEAST * SMALL * 0.999 {
            return Err(Error::Room);
        }
        Ok(Self { legend, size, label, height, notes, facts })
    }
    /// Height of the text of the bands in pixels.
    pub fn band_px(&self) -> f64 {
        self.label
    }
    /// Height of the smallest text in pixels.
    pub fn smallest_px(&self) -> f64 {
        (self.size * SMALL).min(self.label)
    }
    /// Where the panel stands, in pixels: left, top, width and height. At the left edge, centred in height.
    pub fn rect(&self, view: &ViewState) -> [f64; 4] {
        let top = (f64::from(view.viewport.height_px) - self.height).max(0.) / 2.;
        [self.size * MARGIN, top, self.size * WIDTH, self.height]
    }
    pub fn draw(&self, pen: &Pen, view: &ViewState, entity: Uuid, ids: &mut IdTable) -> Result<Mesh, Error> {
        let Self { legend, size, label, .. } = *self;
        let step = size * 1.75;
        let small = size * SMALL;
        let mut panel = Panel::new(entity, view, ids).map_err(|_| Error::Ids)?;
        let [left, top, wide, height] = self.rect(view);
        let right = left + size * (WIDTH - 0.9);
        panel.rect([left, top, wide, height], linear(PANEL));
        panel.raise();
        let inner = left + size * 0.9;
        let mut y = top + size * 1.8;
        let title = format!("Deviation ({})", legend.unit.symbol());
        pen.write(&mut panel, &title, [inner, y], size * 1.2, Look { strong: true, ..PLAIN })?;
        for line in &self.notes {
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
            if row.metal {
                sheen(&mut panel, [inner, y, size * 1.7, step]);
            } else if row.below {
                panel.painted([inner, y, size * 1.7, step], linear(row.colour), Paint::Below);
            } else {
                panel.rect([inner, y, size * 1.7, step], linear(row.colour));
            }
            let base = y + step / 2. + label * 0.35;
            pen.write(&mut panel, &row.label(), [inner + size * 2.4, base], label, PLAIN)?;
            pen.write(&mut panel, &grouped(row.count), [right, base], label, count)?;
            y += step;
        }
        y += size * 0.4;
        // The chequer of the part, drawn in the same way.
        panel.painted([inner, y + step * 0.15, size * 1.7, step * 0.7], linear(NO_DATA_COLOURS[0]), Paint::NoData);
        let base = y + step / 2. + label * 0.35;
        pen.write(&mut panel, "No value", [inner + size * 2.4, base], label, PLAIN)?;
        pen.write(&mut panel, &grouped(legend.no_data), [right, base], label, count)?;
        y += step + size * 0.3;
        for line in &self.facts {
            y += size * NOTE_STEP;
            pen.write(&mut panel, line, [inner, y], size * 0.9, PLAIN)?;
        }
        Ok(panel.into_mesh())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// Two long names without a space stay whole, in as many rows as they take.
    #[test]
    fn a_word_that_is_longer_than_a_row_is_broken() {
        let pen = Pen::new().unwrap();
        let width = inner_width(20.);
        for name in ["Gehaeuse_Vorderachse_links_Messung_2026", "Gehaeuse_Vorderachse_links_Messung_2027"] {
            let rows = lines(&[format!("a {name}: b")], &pen, 20., width).unwrap();
            assert_eq!(rows.concat().replace(' ', ""), format!("a{name}:b"));
            assert!(rows.len() > 1 && rows.iter().all(|r| pen.width(r, 20., true).unwrap() <= width), "{rows:?}");
        }
    }
}
