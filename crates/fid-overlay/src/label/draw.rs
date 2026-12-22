//! What a label says and how it looks (spec node `VIZ.OVERLAY.LABEL.DRAW`).
//!
//! A number is the string of the kernel formatter for the stored f64, with more digits where it would read as
//! the limit that it is beyond. A limit is its own decimal, moved to the unit. Nothing else is computed or
//! rounded here. Every number has its own provenance: a nominal is never "measured" because the actual is.
//! What a label was asked for and does not have, it says. The size of a box depends on its content and the
//! text height only, by the advance widths of the bundled fonts.
//!
//! The provenance of a number is written as a word: the design system has no drawings for the badges.
use super::{
    layout::{place, Item, Rank, Rect, Space},
    model::{Field, Template},
};
use crate::{
    legend::{edge, length_beside, linear, Error, Look, Pen, PANEL, PLAIN, QUIET, TEXT},
    status::{self, DisplayState, Evidence, Interpretation, Provenance, Theme},
};
use fid_geo_frame::LengthUnit;
use fid_num::fmt::{FormatterId, Limits};
use fid_render::{glyph::panel::Panel, scene::idtab::IdTable};
use fid_types::Digest;
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{cross, dot, sub, unit, Mesh, Point},
    state::{Projection, ViewState},
};

/// What one source says, as it was read at `digest`. All lengths are in metres.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub id: Uuid,
    pub digest: Digest,
    pub name: Option<String>,
    pub anchor_m: Point,
    pub reading: Reading,
    /// The decision, when there is one.
    pub state: Option<DisplayState>,
    /// On what the values rest (REQ-VIZ.OVERLAY.STATUS-007).
    pub evidence: Evidence,
    /// Of a GD&T result (REQ-VIZ.OVERLAY.STATUS-006), and of nothing else.
    pub interpretation: Option<Interpretation>,
    /// Said below the values, in words.
    pub note: Option<String>,
}
#[derive(Debug, Clone, PartialEq)]
pub enum Reading {
    /// Nothing was found at the place (`NO_MATCH`).
    NoMatch,
    /// The source is no longer in the project.
    Missing,
    Values(Values),
}
/// A number and where it comes from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quantity {
    pub metres: f64,
    pub from: Provenance,
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Values {
    pub nominal: Option<Quantity>,
    pub actual: Option<Quantity>,
    pub deviation: Option<Quantity>,
    pub tolerance: Option<Tolerance>,
    pub uncertainty: Option<Uncertainty>,
}
/// Limits in metres, as they were given; an open side has none.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerance {
    pub limits: Limits,
    pub of: Limited,
    pub from: Provenance,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limited {
    Deviation,
    /// The actual value itself, as a diameter between two sizes.
    Actual,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Uncertainty {
    pub value: Quantity,
    /// The coverage factor as it was given; a standard uncertainty has none.
    pub k: Option<String>,
}

/// One row of a label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub field: Field,
    /// What stands before the numbers, or all there is to say.
    pub words: String,
    pub numbers: Vec<Number>,
    pub unit: Option<&'static str>,
    pub provenance: Option<Provenance>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Number {
    /// As the kernel writes it.
    pub text: String,
    /// Whether a plus is drawn before it: a deviation or its limit above zero.
    pub plus: bool,
    /// `None` for a limit, which is the decimal that was given.
    pub formatter: Option<FormatterId>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    pub id: Uuid,
    pub source_digest: Digest,
    pub anchor_m: Point,
    pub lines: Vec<Line>,
    pub state: Option<DisplayState>,
    /// What has to be said about the decision and the values.
    pub remarks: Vec<String>,
    /// A surface lies before the point in this view. The mark is then a frame and not a dot, because the
    /// colour under it belongs to that surface.
    pub behind: bool,
}

/// Longest name that is written whole.
const NAME: usize = 40;

/// The end of an ID. Its beginning is a time, which elements that were made together share.
pub fn mark(id: &Uuid) -> String {
    let id = id.to_string();
    id.get(id.len().saturating_sub(8)..).unwrap_or_default().to_owned()
}
/// A name in letters that the font has. One that is not written as it is gets the end of `id`, so that
/// two of them can still be told apart.
pub fn written(text: &str, pen: &Pen, id: Uuid) -> String {
    // Several spaces look like one, so they are written as one, with the mark.
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = words.chars().take(NAME).map(|c| if pen.has(c) { c } else { '?' }).collect();
    if words.chars().nth(NAME).is_some() {
        out.truncate(out.char_indices().nth(NAME - 3).map_or(out.len(), |(i, _)| i));
        out.push_str("...");
    }
    if out == text {
        return out;
    }
    format!("{out} [{}]", mark(&id))
}
/// A note in rows. All of it, however long: it says what the value cannot be read without.
fn broken(note: &str, pen: &Pen) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    for word in note.split_whitespace() {
        let letters: Vec<char> = word.chars().map(|c| if pen.has(c) { c } else { '?' }).collect();
        // A word that is longer than a row goes over several.
        for (i, piece) in letters.chunks(NAME).enumerate() {
            let piece: String = piece.iter().collect();
            match rows.last_mut() {
                Some(row) if i == 0 && row.chars().count() + 1 + piece.chars().count() <= NAME => {
                    row.push(' ');
                    row.push_str(&piece);
                }
                _ => rows.push(piece),
            }
        }
    }
    rows
}

/// What a label shows of its source, all of it from the same digest. `Error::Claimed` when a value is badged
/// as measured that rests on a claim.
pub fn resolve(source: &Source, template: &Template, unit: LengthUnit, pen: &Pen) -> Result<Content, Error> {
    let mut lines = Vec::new();
    let words = |field: Field, words: String| Line { field, words, numbers: vec![], unit: None, provenance: None };
    let name = source.name.as_deref().map(|n| words(Field::Name, written(n, pen, source.id)));
    let mut remarks = Vec::new();
    let mut state = source.state;
    match &source.reading {
        Reading::Values(values) => {
            let all = [values.nominal, values.actual, values.deviation, values.uncertainty.as_ref().map(|u| u.value)];
            let measured = all.iter().flatten().any(|q| q.from == Provenance::Measured);
            if source.evidence.any() && measured {
                return Err(Error::Claimed);
            }
            for &field in template.fields() {
                match field {
                    Field::Name => lines.extend(name.clone()),
                    // The decision has its glyph and its own row.
                    Field::Status => {}
                    _ => lines.push(row(field, values, unit)?),
                }
            }
        }
        gone => {
            lines.extend(name.filter(|_| template.fields().contains(&Field::Name)));
            let why = if *gone == Reading::Missing { "Source missing" } else { "No value" };
            lines.push(words(Field::Deviation, why.to_owned()));
            // Without a value nothing can have been decided. That it is out of date still holds.
            state = state.filter(|s| *s == DisplayState::Stale);
        }
    }
    let e = source.evidence;
    for (holds, text) in [
        (e.claimed, status::CLAIMED_LABEL_TEXT),
        (e.declared_input, status::DECLARED_LABEL_TEXT),
        (e.uncharacterized_input, status::UNCHARACTERIZED_LABEL_TEXT),
        (source.interpretation == Some(Interpretation::Provisional), status::PROVISIONAL_LABEL_TEXT),
    ] {
        remarks.extend(holds.then(|| text.to_owned()));
    }
    remarks.extend(source.note.iter().flat_map(|n| broken(n, pen)));
    Ok(Content {
        id: source.id,
        source_digest: source.digest,
        anchor_m: source.anchor_m,
        lines,
        state,
        remarks,
        behind: false,
    })
}

/// The row of a field that has numbers, or says that it has none.
fn row(field: Field, values: &Values, unit: LengthUnit) -> Result<Line, Error> {
    let mut line = Line { field, words: String::new(), numbers: vec![], unit: None, provenance: None };
    let tolerance = values.tolerance;
    let beside = |of: Limited| tolerance.filter(|t| t.of == of).map(|t| t.limits);
    let (before, quantity, limits) = match field {
        Field::Nominal => ("Nominal".to_owned(), values.nominal, None),
        Field::Actual => ("Actual".to_owned(), values.actual, beside(Limited::Actual)),
        Field::Uncertainty => {
            let before = match values.uncertainty.as_ref().map(|u| &u.k) {
                Some(None) => "Standard uncertainty".to_owned(),
                Some(Some(k)) => format!("Uncertainty (k = {k})"),
                None => "Uncertainty".to_owned(),
            };
            (before, values.uncertainty.as_ref().map(|u| u.value), None)
        }
        Field::Tolerance => return limits_row(line, tolerance, unit),
        Field::Name | Field::Status | Field::Deviation => {
            let before = if values.deviation.is_some() { "" } else { "Deviation" };
            (before.to_owned(), values.deviation, beside(Limited::Deviation))
        }
    };
    line.words = before;
    match quantity {
        None => line.words.push_str(": no value"),
        Some(q) if !q.metres.is_finite() => line.words = format!("{field}: not a number"),
        Some(q) => {
            let (text, shown) = length_beside(q.metres, unit, limits)?;
            line.unit = Some(shown.symbol());
            line.provenance = Some(q.from);
            let above = !text.starts_with('-') && text.contains(|c| ('1'..='9').contains(&c));
            let plus = field == Field::Deviation && above;
            line.numbers.push(Number { text, plus, formatter: Some(FormatterId::LENGTH_V1) });
        }
    }
    Ok(line)
}
fn limits_row(mut line: Line, tolerance: Option<Tolerance>, unit: LengthUnit) -> Result<Line, Error> {
    let Some(Tolerance { limits, of, from }) = tolerance else {
        line.words = "Limits: none given".to_owned();
        return Ok(line);
    };
    line.words = match (limits.lower, limits.upper) {
        (Some(a), Some(b)) if a.to_f64().ok() > b.to_f64().ok() => {
            line.words = "Limits: lower is above upper".to_owned();
            return Ok(line);
        }
        (Some(_), Some(_)) => "Limits",
        (Some(_), None) => "At least",
        (None, Some(_)) => "At most",
        (None, None) => "Limits: none given",
    }
    .to_owned();
    // As `length` shows centimetres and feet.
    let unit = if matches!(unit, LengthUnit::Cm | LengthUnit::Ft) { LengthUnit::Mm } else { unit };
    for limit in [limits.lower, limits.upper].into_iter().flatten() {
        let text = edge(&limit.to_string(), unit)?;
        // Other units only move the decimals that were given; inches are rounded by the kernel.
        let formatter = matches!(unit, LengthUnit::In).then_some(FormatterId::LENGTH_V1);
        let bare = text.trim_start_matches('+').to_owned();
        let above = !bare.starts_with('-') && bare.contains(|c| ('1'..='9').contains(&c));
        line.numbers.push(Number { text: bare, plus: of == Limited::Deviation && above, formatter });
        line.unit = Some(unit.symbol());
        line.provenance = Some(from);
    }
    Ok(line)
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
        let words = match state {
            // As the window says it.
            DisplayState::Stale => "Out of date".to_owned(),
            state => status::status_glyph(state, Theme::Dark).text.to_owned(),
        };
        row(vec![(words, size, PLAIN)], size * 1.4, rows)?;
        rows += 1;
    }
    for remark in &content.remarks {
        row(vec![(remark.clone(), size * SMALL, quiet)], 0., rows)?;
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
    /// Boxes that a person put under another one or over the edge of the picture. Their text is left out: half
    /// a number is a wrong number.
    covered: Vec<bool>,
}
impl Placed {
    /// `size` is the text height, `taken` what else stands in the picture and `part` where the part is.
    /// `pinned` has the place of a label that a person put there, as fractions of the picture.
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
        let mut at = place(&items, &Space { free, taken, part, gap: size });
        // A pinned box can lie outside the picture, or its point can: then it is not shown.
        let picture = Rect { x: 0., y: 0., w, h };
        for (at, item) in at.iter_mut().zip(&items) {
            let [x, y] = item.anchor;
            let seen = x >= 0. && y >= 0. && x <= w && y <= h;
            if !seen || at.is_some_and(|r| !r.overlaps(&picture)) {
                *at = None;
            }
        }
        let later = |i: usize| at.iter().skip(i + 1).flatten();
        let covered = at
            .iter()
            .enumerate()
            .map(|(i, r)| r.is_some_and(|r| !r.inside(&picture) || later(i).any(|o| o.overlaps(&r))));
        let covered = covered.collect();
        Ok(Self { size, contents, at, anchors: items.into_iter().map(|i| i.anchor).collect(), covered })
    }
    /// The labels that a person put under others or over the edge, so that they show no text.
    pub fn covered(&self) -> impl Iterator<Item = Uuid> + '_ {
        self.contents.iter().zip(&self.covered).filter(|(_, c)| **c).map(|(c, _)| c.id)
    }
    /// The labels that found no place, or that are not in the picture.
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
            for (c, r, a) in all().filter(|(_, _, a)| a[0].is_finite()) {
                let dot = size * (wide + 0.12);
                let end = r.nearest(a);
                if !c.behind {
                    stroke(&mut panel, a, end, size * wide, colour);
                    // A square, twice as wide as `dot`.
                    stroke(&mut panel, [a[0] - 0.01, a[1]], [a[0] + 0.01, a[1]], dot * 2., colour);
                    continue;
                }
                // The line ends at the frame.
                let half = size * 0.42;
                let (dx, dy) = (end[0] - a[0], end[1] - a[1]);
                let long = dx.abs().max(dy.abs());
                if long > half {
                    let from = [a[0] + dx / long * half, a[1] + dy / long * half];
                    stroke(&mut panel, from, end, size * wide, colour);
                }
                let at = |x: f64, y: f64| [a[0] + x * half, a[1] + y * half];
                let corners = [at(-1., -1.), at(1., -1.), at(1., 1.), at(-1., 1.), at(-1., -1.)];
                for pair in corners.windows(2) {
                    if let [p, q] = pair {
                        stroke(&mut panel, *p, *q, size * wide, colour);
                    }
                }
            }
            panel.raise();
        }
        // Boxes that a person put over each other are drawn one in front of the other.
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
        for (content, r) in all.iter().filter(|(c, _)| !self.covered().any(|id| id == c.id)) {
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
