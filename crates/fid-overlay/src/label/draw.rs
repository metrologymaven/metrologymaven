//! What a label says and how it looks (spec node `VIZ.OVERLAY.LABEL.DRAW`).
//!
//! A number is the string of the kernel formatter for the stored f64. Nothing is computed or rounded here. A
//! label without a value says so and shows no number. The size of a box depends on its content and the text
//! height only, by the advance widths of the bundled fonts.
//!
//! The provenance of a number is written as a word: the design system has no drawings for the badges.
use super::{
    layout::{place, Item, Rank, Rect, Space},
    model::{Field, Template},
};
use crate::{
    legend::{length, linear, Error, Look, Pen, PANEL, PLAIN, QUIET, TEXT},
    status::{self, DisplayState, Provenance, Theme},
};
use fid_geo_frame::LengthUnit;
use fid_num::fmt::FormatterId;
use fid_render::{glyph::panel::Panel, scene::idtab::IdTable};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{cross, dot, sub, unit, Mesh, Point},
    state::{Projection, ViewState},
};

/// The values of record of one source, as they were read at `digest`. All lengths are in metres.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub id: Uuid,
    pub digest: Digest,
    pub name: Option<String>,
    pub anchor_m: Point,
    pub values: Values,
    /// The decision, when there is one.
    pub state: Option<DisplayState>,
    /// Said below the values, in words.
    pub note: Option<String>,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Values {
    /// Nothing was found at the place (`NO_MATCH`), or the source is gone.
    None,
    Some {
        nominal: Option<f64>,
        actual: Option<f64>,
        deviation: Option<f64>,
        /// Lower and upper limit; an open side has none.
        tolerance: [Option<f64>; 2],
        uncertainty: Option<f64>,
        provenance: Provenance,
    },
}

/// One row of a label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub field: Field,
    /// What stands before the numbers.
    pub words: String,
    /// Each as the kernel writes it. A deviation or limit above zero is drawn with a plus before it.
    pub numbers: Vec<Number>,
    pub unit: Option<&'static str>,
    pub provenance: Option<Provenance>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Number {
    pub text: String,
    pub plus: bool,
    pub formatter: FormatterId,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    pub id: Uuid,
    pub source_digest: Digest,
    pub anchor_m: Point,
    pub lines: Vec<Line>,
    pub state: Option<DisplayState>,
    pub note: Option<String>,
}

/// What a label shows of its source, all of it from the same digest.
pub fn resolve(source: &Source, template: &Template, unit: LengthUnit) -> Result<Content, Error> {
    let mut lines = Vec::new();
    let mut missing = false;
    for &field in template.fields() {
        let words = |s: &str| Line { field, words: s.to_owned(), numbers: vec![], unit: None, provenance: None };
        let Values::Some { nominal, actual, deviation, tolerance, uncertainty, provenance } = &source.values else {
            match (&source.name, field) {
                (Some(name), Field::Name) => lines.push(words(name)),
                _ => missing = true,
            }
            continue;
        };
        let mut numbers = |before: &str, given: &[f64], signed: bool| -> Result<(), Error> {
            let mut line = Line { provenance: Some(*provenance), ..words(before) };
            for metres in given {
                let (text, shown) = length(*metres, unit)?;
                line.unit = Some(shown.symbol());
                let plus = signed && !text.starts_with('-') && text.contains(|c| ('1'..='9').contains(&c));
                line.numbers.push(Number { text, plus, formatter: FormatterId::LENGTH_V1 });
            }
            lines.push(line);
            Ok(())
        };
        match (field, tolerance) {
            (Field::Name, _) => lines.extend(source.name.as_deref().map(words)),
            // The decision has its glyph and its own row.
            (Field::Status, _) => {}
            (Field::Nominal, _) => nominal.map_or(Ok(()), |v| numbers("Nominal", &[v], false))?,
            (Field::Actual, _) => actual.map_or(Ok(()), |v| numbers("Actual", &[v], false))?,
            (Field::Deviation, _) => deviation.map_or(Ok(()), |v| numbers("", &[v], true))?,
            (Field::Uncertainty, _) => uncertainty.map_or(Ok(()), |v| numbers("Uncertainty", &[v], false))?,
            (Field::Tolerance, [Some(a), Some(b)]) => numbers("Limits", &[*a, *b], true)?,
            (Field::Tolerance, [Some(a), None]) => numbers("At least", &[*a], true)?,
            (Field::Tolerance, [None, Some(b)]) => numbers("At most", &[*b], true)?,
            (Field::Tolerance, [None, None]) => {}
        }
    }
    if missing {
        let none = "no value".to_owned();
        lines.push(Line { field: Field::Deviation, words: none, numbers: vec![], unit: None, provenance: None });
    }
    let state = source.state.filter(|_| template.fields().contains(&Field::Status));
    let note = source.note.clone();
    Ok(Content { id: source.id, source_digest: source.digest, anchor_m: source.anchor_m, lines, state, note })
}

/// Height of a row, and free space at the sides, in text heights.
const STEP: f64 = 1.45;
const SIDE: f64 = 0.6;
const SMALL: f64 = 0.78;

/// A piece of text in a box: where its baseline begins, from the top left of the box.
struct Piece {
    text: String,
    at: [f64; 2],
    size: f64,
    look: Look,
}
/// The text of a box and its size.
fn set(content: &Content, pen: &Pen, size: f64) -> Result<(Vec<Piece>, [f64; 2]), Error> {
    let quiet = Look { colour: QUIET, ..PLAIN };
    let mut pieces: Vec<Piece> = Vec::new();
    let mut widest = 0f64;
    let mut row = |parts: Vec<(String, f64, Look)>, indent: f64, row: usize| -> Result<(), Error> {
        let mut x = size * SIDE + indent;
        let y = size * (0.35 + STEP * row as f64 + 0.95);
        for (text, size, look) in parts.into_iter().filter(|(t, ..)| !t.is_empty()) {
            let width = pen.width(&text, size, look.strong)?;
            pieces.push(Piece { text, at: [x, y], size, look });
            x += width + size * 0.35;
        }
        widest = widest.max(x - size * 0.35);
        Ok(())
    };
    let mut rows = 0;
    for line in &content.lines {
        let number = |n: &Number| if n.plus { format!("+{}", n.text) } else { n.text.clone() };
        let numbers = line.numbers.iter().map(number).collect::<Vec<_>>().join(" to ");
        let strong = Look { strong: matches!(line.field, Field::Name | Field::Deviation), ..PLAIN };
        let before = if line.numbers.is_empty() {
            (line.words.clone(), size, strong)
        } else {
            (line.words.clone(), size * SMALL, quiet)
        };
        let unit = line.unit.unwrap_or_default().to_owned();
        let from = line.provenance.map(|p| status::provenance_badge(p).text.to_lowercase()).unwrap_or_default();
        row(vec![before, (numbers, size, strong), (unit, size, PLAIN), (from, size * SMALL, quiet)], 0., rows)?;
        rows += 1;
    }
    if let Some(state) = content.state {
        let words = status::status_glyph(state, Theme::Dark).text.to_owned();
        row(vec![(words, size, PLAIN)], size * 1.4, rows)?;
        rows += 1;
    }
    if let Some(note) = &content.note {
        row(vec![(note.clone(), size * SMALL, quiet)], 0., rows)?;
        rows += 1;
    }
    Ok((pieces, [widest + size * SIDE, size * (STEP * rows as f64 + 0.5)]))
}
/// Width and height of the box in pixels at this text height.
pub fn measure(content: &Content, pen: &Pen, size: f64) -> Result<[f64; 2], Error> {
    Ok(set(content, pen, size)?.1)
}

/// Where a point of the scene is in the picture; `None` behind the camera.
pub fn project(view: &ViewState, p: Point) -> Option<[f64; 2]> {
    let c = &view.camera;
    let ahead = unit(sub(c.target_m, c.eye_m));
    let right = unit(cross(ahead, c.up));
    let up = cross(right, ahead);
    let v = sub(p, c.eye_m);
    let depth = dot(v, ahead);
    let (w, h) = (f64::from(view.viewport.width_px), f64::from(view.viewport.height_px));
    let per_px = match c.projection {
        Projection::Perspective { fov_y_rad } => 2. * depth * (fov_y_rad / 2.).tan() / h,
        Projection::Ortho { height_m } => height_m / h,
    };
    let at = [w / 2. + dot(v, right) / per_px, h / 2. - dot(v, up) / per_px];
    (depth > 0. && at.iter().all(|v| v.is_finite())).then_some(at)
}

/// The glyph of a state as strokes on a field of 15 by 15, the shapes of `design/icons/svg/state.*.16.svg`.
fn strokes(state: DisplayState) -> Vec<Vec<[f64; 2]>> {
    // A circle in 24 pieces, about the middle.
    const RING: [[f64; 2]; 25] = {
        const A: f64 = 0.965_925_826_289_068_3;
        const B: f64 = 0.866_025_403_784_438_6;
        const C: f64 = std::f64::consts::FRAC_1_SQRT_2;
        const D: f64 = 0.258_819_045_102_520_74;
        [
            [1., 0.],
            [A, D],
            [B, 0.5],
            [C, C],
            [0.5, B],
            [D, A],
            [0., 1.],
            [-D, A],
            [-0.5, B],
            [-C, C],
            [-B, 0.5],
            [-A, D],
            [-1., 0.],
            [-A, -D],
            [-B, -0.5],
            [-C, -C],
            [-0.5, -B],
            [-D, -A],
            [0., -1.],
            [D, -A],
            [0.5, -B],
            [C, -C],
            [B, -0.5],
            [A, -D],
            [1., 0.],
        ]
    };
    let ring = || RING.map(|[x, y]| [7.5 + 6. * x, 7.5 + 6. * y]).to_vec();
    match state {
        DisplayState::Conforms => vec![ring(), vec![[4.5, 7.5], [6.5, 9.5], [10.5, 5.5]]],
        DisplayState::Nonconforms => vec![
            vec![[1.5, 1.5], [13.5, 1.5], [13.5, 13.5], [1.5, 13.5], [1.5, 1.5]],
            vec![[5., 5.], [10., 10.]],
            vec![[10., 5.], [5., 10.]],
        ],
        DisplayState::Indeterminate => {
            vec![vec![[7.5, 1.5], [13.5, 7.5], [7.5, 13.5], [1.5, 7.5], [7.5, 1.5]], vec![[5., 7.5], [10., 7.5]]]
        }
        DisplayState::NotDecidable => vec![ring(), vec![[3.5, 11.5], [11.5, 3.5]]],
        DisplayState::NotEvaluated => [3.5, 7.5, 11.5].map(|x| vec![[x - 0.01, 7.5], [x + 0.01, 7.5]]).to_vec(),
        DisplayState::Stale => {
            vec![vec![[3.5, 1.5], [11.5, 1.5], [7.5, 7.5], [11.5, 13.5], [3.5, 13.5], [7.5, 7.5], [3.5, 1.5]]]
        }
    }
}
/// A line of `width` pixels with square ends.
fn stroke(panel: &mut Panel, a: [f64; 2], b: [f64; 2], width: f64, colour: [u8; 3]) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = (dx * dx + dy * dy).sqrt();
    if length > 0. {
        let [u, v] = [dx / length * width / 2., dy / length * width / 2.];
        let corners = [
            [a[0] - u - v, a[1] - v + u],
            [b[0] + u - v, b[1] + v + u],
            [b[0] + u + v, b[1] + v - u],
            [a[0] - u + v, a[1] - v - u],
        ];
        panel.fill(&[corners.to_vec()], linear(colour));
    }
}

/// The labels of a picture, placed.
pub struct Placed {
    size: f64,
    contents: Vec<Content>,
    at: Vec<Option<Rect>>,
    anchors: Vec<[f64; 2]>,
}
impl Placed {
    /// `size` is the text height, `taken` what else stands in the picture and `part` where the part is. `pinned` has the place of a label
    /// that a person put there, as fractions of the picture.
    pub fn new(
        contents: Vec<Content>,
        pinned: &dyn Fn(Uuid) -> Option<(f64, f64)>,
        pen: &Pen,
        view: &ViewState,
        size: f64,
        taken: Vec<Rect>,
        part: Option<Rect>,
    ) -> Result<Self, Error> {
        let (w, h) = (f64::from(view.viewport.width_px), f64::from(view.viewport.height_px));
        // The free area is what lies beside the legend, which stands at the left.
        let left = taken.iter().map(|r| r.x + r.w).filter(|x| *x < w / 1.5).fold(0., f64::max);
        let margin = size * 0.5;
        let free = Rect { x: left + margin, y: margin, w: w - left - 2. * margin, h: h - 2. * margin };
        let mut items = Vec::new();
        for c in &contents {
            let rank = match c.state {
                Some(DisplayState::Nonconforms) => Rank::Nonconforms,
                Some(DisplayState::Indeterminate) => Rank::Indeterminate,
                Some(DisplayState::NotDecidable) => Rank::NotDecidable,
                Some(DisplayState::Conforms) => Rank::Conforms,
                Some(DisplayState::NotEvaluated | DisplayState::Stale) | None => Rank::NoDecision,
            };
            // A point that is not in the picture has no place, and so no label.
            let anchor = project(view, c.anchor_m).unwrap_or([f64::NAN; 2]);
            let pinned = pinned(c.id).map(|(x, y)| [x * w, y * h]);
            items.push(Item { id: c.id, rank, anchor, size: measure(c, pen, size)?, pinned });
        }
        let at = place(&items, &Space { free, taken, part, gap: size });
        Ok(Self { size, contents, at, anchors: items.into_iter().map(|i| i.anchor).collect() })
    }
    /// The labels that found no place, or whose point is not in the picture.
    pub fn hidden(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.contents.iter().zip(&self.at).filter(|(_, at)| at.is_none()).map(|(c, _)| c.id)
    }
    pub fn shown(&self) -> impl Iterator<Item = (&Content, Rect)> {
        self.contents.iter().zip(&self.at).filter_map(|(c, at)| at.map(|at| (c, at)))
    }
    /// Height of the smallest text in pixels.
    pub fn smallest_px(&self) -> f64 {
        self.size * SMALL
    }
    pub fn draw(&self, pen: &Pen, view: &ViewState, entity: Uuid, ids: &mut IdTable) -> Result<Mesh, Error> {
        let size = self.size;
        let mut panel = Panel::new(entity, view, ids).map_err(|_| Error::Ids)?;
        let all =
            || self.contents.iter().zip(&self.at).zip(&self.anchors).filter_map(|((c, r), a)| r.map(|r| (c, r, *a)));
        // Dark lines with a light edge can be seen on every colour. All edges first, so that none cuts a line.
        for (wide, colour) in [(0.26, TEXT), (0.12, PANEL)] {
            for (_, r, a) in all().filter(|(_, _, a)| a[0].is_finite()) {
                stroke(&mut panel, a, r.nearest(a), size * wide, colour);
                let dot = size * (wide + 0.12);
                // A square, twice as wide as `dot`.
                stroke(&mut panel, [a[0] - 0.01, a[1]], [a[0] + 0.01, a[1]], dot * 2., colour);
            }
            panel.raise();
        }
        // Boxes that a person put over each other are drawn whole, one in front of the other, so that no
        // number of one can be read together with one of another.
        let mut groups: Vec<Vec<(&Content, Rect)>> = Vec::new();
        for (content, r, _) in all() {
            let behind = groups.iter().rposition(|g| g.iter().any(|(_, o)| o.overlaps(&r)));
            let own = behind.map_or(0, |g| g + 1);
            match groups.get_mut(own) {
                Some(group) => group.push((content, r)),
                None => groups.push(vec![(content, r)]),
            }
        }
        // A panel has room for this many layers.
        if groups.len() > 20 {
            return Err(Error::Room);
        }
        for group in &groups {
            self.boxes(pen, &mut panel, group)?;
        }
        Ok(panel.into_mesh())
    }
    /// Boxes that do not overlap.
    fn boxes(&self, pen: &Pen, panel: &mut Panel, all: &[(&Content, Rect)]) -> Result<(), Error> {
        let size = self.size;
        panel.raise();
        for (_, r) in all {
            let edge = size * 0.07;
            panel.rect([r.x - edge, r.y - edge, r.w + 2. * edge, r.h + 2. * edge], linear(TEXT));
        }
        panel.raise();
        for (_, r) in all {
            panel.rect([r.x, r.y, r.w, r.h], linear(PANEL));
        }
        panel.raise();
        for (content, r) in all {
            for p in set(content, pen, size)?.0 {
                pen.write(panel, &p.text, [r.x + p.at[0], r.y + p.at[1]], p.size, p.look)?;
            }
            if let Some(state) = content.state {
                let colour = status::status_glyph(state, Theme::Dark).color;
                let (left, top) = (r.x + size * SIDE, r.y + size * (0.35 + STEP * content.lines.len() as f64 + 0.05));
                let scale = size * 1.1 / 15.;
                // The dots of one glyph are strokes without a length.
                let width = if state == DisplayState::NotEvaluated { 2. * scale } else { size * 0.1 };
                for line in strokes(state) {
                    for pair in line.windows(2) {
                        if let [a, b] = pair {
                            let on = |p: &[f64; 2]| [left + p[0] * scale, top + p[1] * scale];
                            stroke(panel, on(a), on(b), width, colour);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
