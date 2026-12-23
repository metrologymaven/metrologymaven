//! The picture that a report has of every scan comparison (`RPT.MODEL.BLOCKS.CMPVIEW`, D-138): the scan as
//! [`super::still`] draws it, seen from the isometric side, with the places of the largest and of the smallest
//! deviation. If the scan hides one of these, there is a second picture from a side where it can be seen.
use super::{
    allowed, around, fitted,
    labels::{Labels, Mark},
    mapped_subject, obj, placed, text, Refusal, Subject,
};
use crate::{inspection::align::Poses, scan::Snapshot};
use fid_bus::handler::{HandlerCtx, HandlerError, StateView};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue as V};
use fid_capture::{
    rec::policy::{MediaKind, RecordingPolicy},
    shot::{self, Format, ShotError},
};
use fid_geo_frame::{LengthUnit, Transform};
use fid_overlay::cmap::{
    shade::MAP_BACKGROUND,
    spec::{Catalogue, ColorMapSpec, Input, Maps, Mode, Palette, Resolution, Style},
};
use fid_project::Uuid;
use fid_render::headless::{HeadlessError, Renderer};
use fid_scan_cmd::Element;
use fid_scan_cmp::{DevStatus, DeviationField};
use fid_types::Digest;
use fid_view::{
    draw::{unit, Point},
    nav::{BoundingSphere, StdView},
};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Over the 170 mm between the margins of an A4 page this is more than 200 pixels for each inch.
const SIZE: [u32; 2] = [1400, 1000];
/// Changes whenever the same comparison gives another picture. Then a report takes no older one.
const FORMAT: &str = "report-picture@1";
/// Bands of the scale that the report chooses, which are as many as the palette has colours.
const EDGES: [i64; 8] = [-7, -5, -3, -1, 1, 3, 5, 7];
/// Smallest step of that scale: 0.1 um, the last digit that a report shows of a deviation.
const LEAST_EXPONENT: i32 = -7;

/// One picture and what a report says of it.
#[derive(Clone)]
pub(crate) struct Picture {
    /// Of everything that it was drawn from.
    pub key: Digest,
    /// Of the file.
    pub digest: Digest,
    pub width: u32,
    pub height: u32,
    /// What it shows, for a reader who cannot see it.
    pub alt: String,
    /// What stands below it.
    pub lines: Vec<String>,
    pub file: Arc<[u8]>,
}

/// The pictures of a comparison.
#[derive(Default)]
pub(crate) struct Pictures {
    pub all: Vec<Picture>,
    /// What the picture calls the places of the highest and of the lowest deviation.
    pub highest: String,
    pub lowest: String,
    /// The labels of the project that can be read in one of them.
    pub labels: BTreeSet<Uuid>,
}

/// The file that an earlier export stored for a key.
pub(crate) type Stored<'a> = &'a dyn Fn(&Digest) -> Option<(Digest, Arc<[u8]>)>;

/// Draws the pictures of the comparisons of one report.
pub(crate) struct Drawer<'a> {
    pub policy: RecordingPolicy,
    pub poses: &'a Poses,
    pub stored: Stored<'a>,
    /// Made when the first picture is drawn, and only then: with all pictures stored, none is needed.
    pub renderer: Option<Renderer>,
}

/// Why there is no picture.
pub(crate) enum Unpictured {
    /// The reason, as the end of a sentence.
    Because(String),
    /// Nobody waits for it any more.
    Cancelled,
}
impl From<Refusal> for Unpictured {
    fn from(refused: Refusal) -> Self {
        Self::Because(refused.0.detail().as_untrusted_str().to_owned())
    }
}
impl From<HandlerError> for Unpictured {
    fn from(e: HandlerError) -> Self {
        match e {
            HandlerError::Refused(e) => Refusal(e).into(),
            HandlerError::Cancelled => Self::Cancelled,
            _ => because("the drawing of it failed"),
        }
    }
}
fn because(why: &str) -> Unpictured {
    Unpictured::Because(why.to_owned())
}

/// `units` times ten to the power of `exponent`, without a rounding.
fn decimal(units: i64, exponent: i32) -> String {
    let digits = units.unsigned_abs().to_string();
    let sign = if units < 0 { "-" } else { "" };
    let Some(places) = usize::try_from(-exponent).ok().filter(|places| *places > 0) else {
        return format!("{sign}{digits}{}", "0".repeat(usize::try_from(exponent).unwrap_or(0)));
    };
    let digits = format!("{digits:0>width$}", width = places + 1);
    let (whole, part) = digits.split_at(digits.len() - places);
    format!("{sign}{whole}.{part}")
}

/// The edges of a scale around zero in metres. Its step is 1, 2 or 5 times a power of ten, and the smallest one of
/// which three and a half hold at least 99 % of the deviations.
fn edges(deviations: impl Iterator<Item = f64>) -> Option<Vec<String>> {
    let mut sizes: Vec<f64> = deviations.map(f64::abs).filter(|v| v.is_finite()).collect();
    sizes.sort_by(f64::total_cmp);
    // So many can be beyond the outer edges.
    let most = *sizes.get(sizes.len().checked_sub(1 + sizes.len() / 100)?)?;
    let steps = (LEAST_EXPONENT..=3).flat_map(|exponent| [1, 2, 5].map(|digit| (digit, exponent)));
    // An edge is an odd number of half steps, and half of 2 needs no digit more.
    let mut scales = steps.map(|(digit, exponent)| match digit {
        2 => EDGES.map(|half| decimal(half, exponent)),
        _ => EDGES.map(|half| decimal(half * digit * 5, exponent - 1)),
    });
    let holds = |scale: &[String; 8]| scale.last().and_then(|e| e.parse::<f64>().ok()).is_some_and(|e| e >= most);
    scales.find(holds).map(Vec::from)
}

/// A map for a comparison that has none that a picture could show.
fn own_map(field: &Uuid, deviations: &DeviationField) -> Option<ColorMapSpec> {
    let input = Input {
        mode: Mode::Stepped,
        edges_m: edges(valid(deviations).map(|(_, v)| v))?,
        display_unit: LengthUnit::Mm,
        palette: Palette { id: "pal.step.cvd".to_owned(), version: 1 },
        out_of_range: Style::ClampHatch,
        uncertainty_bands: None,
    };
    let field = field.to_string();
    let catalogue = Catalogue::shipped(Resolution::Native).ok()?;
    let mut maps = Maps::new(Uuid::from_u128(0), BTreeSet::from([field.clone()]), catalogue);
    maps.set_colormap(&field, input).ok()?;
    maps.get(&field).cloned()
}

/// The samples that have a value, each with its place in the field.
fn valid(field: &DeviationField) -> impl Iterator<Item = (usize, f64)> + '_ {
    let all = field.values().iter().zip(field.statuses()).enumerate();
    all.filter(|(_, (_, status))| **status == DevStatus::Valid).map(|(i, (value, _))| (i, *value))
}

/// The places of the highest and of the lowest deviation.
fn extremes(field: &DeviationField) -> Option<[(usize, f64); 2]> {
    let first = valid(field).next()?;
    Some(valid(field).fold([first; 2], |[high, low], one| {
        [if one.1 > high.1 { one } else { high }, if one.1 < low.1 { one } else { low }]
    }))
}

fn placed_in(
    id: Uuid,
    snapshot: &Snapshot,
    poses: &Poses,
    state: &dyn StateView,
    ctx: &HandlerCtx,
) -> Result<placed::Placed, Unpictured> {
    placed::of(id, snapshot, poses, state, ctx)?
        .ok_or_else(|| because("the alignment that the scan was compared in is not in the project any more"))
}

/// Where the highest and the lowest deviation of the comparison `id` are, in metres, in the coordinates of the
/// reference. `None` if none of its points was compared.
pub(crate) fn places(
    id: Uuid,
    snapshot: &Snapshot,
    poses: &Poses,
    state: &dyn StateView,
    ctx: &HandlerCtx,
) -> Result<Option<[Point; 2]>, Unpictured> {
    let Some(Element::Field { actual, field }) = snapshot.project.elements.get(&id) else { return Ok(None) };
    let Some(both) = extremes(field) else { return Ok(None) };
    if snapshot.project.elements.get(actual).map(Element::digest) != Some(field.provenance().actual_digest) {
        return Err(because("the active stage has other points of this scan than those that were compared"));
    }
    let pose = Transform::Rigid(placed_in(id, snapshot, poses, state, ctx)?.pose);
    let shape = super::shape::Shape::read(&snapshot.project, *actual, Ok)?;
    let at = |(i, _): (usize, f64)| shape.points.get(i).and_then(|p| pose.apply_point(p).ok());
    match both.map(at) {
        [Some(high), Some(low)] => Ok(Some([high, low])),
        _ => Err(because("a point of the scan is not in the project")),
    }
}

/// A direction of view, the one that is up in it, and where the viewer stands.
struct Side {
    dir: Point,
    up: Point,
    from: String,
}
impl Side {
    fn along(dir: Point, up: Point) -> Self {
        let axis = |(value, name): (f64, &str)| match value {
            v if v < 0. => Some(format!("+{name}")),
            v if v > 0. => Some(format!("-{name}")),
            _ => None,
        };
        let mut axes: Vec<String> = dir.into_iter().zip(["x", "y", "z"]).filter_map(axis).collect();
        let last = axes.pop().unwrap_or_default();
        let from = if axes.is_empty() { last } else { format!("{} and {last}", axes.join(", ")) };
        Self { dir, up, from }
    }

    /// The other sides to look from, the opposite one first, then the other corners and the faces.
    fn others() -> Vec<Self> {
        const UP: Point = [0., 0., 1.];
        let (first, _) = StdView::Isometric.local_dir_and_up();
        let corner = |n: u32| unit([0, 1, 2].map(|k| if n >> k & 1 == 1 { 1. } else { -1. }));
        let opposite = first.map(|d| -d);
        // In this list the last corner is the opposite of the isometric side, which is the first.
        let corners = (1..7).map(|n| Self::along(corner(n), UP));
        let faces = StdView::ALL.into_iter().filter(|v| *v != StdView::Isometric).map(StdView::local_dir_and_up);
        let faces = faces.map(|(dir, up)| Self::along(dir, up));
        std::iter::once(Self::along(opposite, UP)).chain(corners).chain(faces).collect()
    }
}

/// `A`, `A and B`.
fn listed(letters: &[&str]) -> String {
    letters.join(" and ")
}

/// Everything that is the same in all pictures of a comparison.
struct Comparison<'a> {
    id: Uuid,
    /// The name of the scan.
    name: &'a str,
    field: &'a DeviationField,
    map: &'a ColorMapSpec,
    /// Whether the report chose the map.
    own: bool,
    marks: &'a [Mark],
    snapshot: &'a Snapshot,
}

impl Drawer<'_> {
    /// The pictures of the comparison `id`; `None` if none of its points was compared. `name` is that of the scan.
    pub(crate) fn of(
        &mut self,
        id: Uuid,
        name: &str,
        snapshot: &Snapshot,
        state: &dyn StateView,
        ctx: &HandlerCtx,
    ) -> Result<Option<Pictures>, Unpictured> {
        let Some(Element::Field { field, .. }) = snapshot.project.elements.get(&id) else { return Ok(None) };
        let Some([high, low]) = extremes(field) else { return Ok(None) };
        allowed(&self.policy, MediaKind::Screenshot)
            .map_err(|_| because("the settings of this computer do not allow pictures"))?;
        let placed = || placed_in(id, snapshot, self.poses, state, ctx);
        let Some([at_high, at_low]) = places(id, snapshot, self.poses, state, ctx)? else { return Ok(None) };
        let mark = |letter: &str, at, (_, deviation): (usize, f64)| Mark { letter: letter.to_owned(), at, deviation };
        let marks = match high.0 == low.0 {
            true => vec![mark("A", at_high, high)],
            false => vec![mark("A", at_high, high), mark("B", at_low, low)],
        };
        let own = match snapshot.color_maps.get(&id).filter(|map| map.input().mode == Mode::Stepped) {
            Some(_) => None,
            None => Some(own_map(&id, field).ok_or_else(|| because("no scale holds its deviations"))?),
        };
        let map = own.as_ref().or_else(|| snapshot.color_maps.get(&id)).ok_or_else(|| because("it has no colours"))?;
        let what = Comparison { id, name, field, map, own: own.is_some(), marks: &marks, snapshot };

        let (dir, up) = StdView::Isometric.local_dir_and_up();
        let mut subject = self.subject(&what, placed()?, ctx)?;
        // Before anything else stands in the scene.
        let mut wanted = None;
        let labelled: Vec<bool> =
            (0..marks.len()).map(|n| subject.labels.as_ref().is_some_and(|l| l.is_labelled(n))).collect();
        let mut labels = BTreeSet::new();
        let first = {
            let side = Side::along(dir, up);
            let view = fitted((side.dir, side.up), std::slice::from_ref(&subject), SIZE, false).map_err(Refusal)?;
            subject.place_labels(&view)?;
            labels.extend(subject.labels.iter().flat_map(Labels::readable));
            let behind = subject.labels.as_ref().map(Labels::behind).unwrap_or_default();
            let hidden: Vec<&Mark> = marks.iter().zip(behind).filter(|(_, behind)| *behind).map(|(m, _)| m).collect();
            if !hidden.is_empty() {
                wanted = Some((look_for(&hidden, &subject), hidden));
            }
            let hidden: Vec<&str> = wanted.iter().flat_map(|(_, h)| h.iter().map(|m| m.letter.as_str())).collect();
            let mut lines = vec![format!("Isometric view, seen from {}. {}", side.from, what.letters())];
            if snapshot.project.labels().any(|(_, label)| label.source == id) {
                lines.push(
                    "The labels that the project has on this comparison are in the picture too, as far as there is room."
                        .to_owned(),
                );
            }
            lines.push(what.colours().to_owned());
            if what.has_both_signs() {
                lines.push("Printed in black and white, the colours above and below zero can look alike.".to_owned());
            }
            if !hidden.is_empty() {
                let more = match wanted.as_ref().is_some_and(|(side, _)| side.is_some()) {
                    true => "the next picture shows it from another side",
                    false => "none of the sides that this report tried shows it",
                };
                lines.push(format!("{} lies on a side that is hidden here; {more}.", listed(&hidden)));
            }
            self.draw(&what, subject, &side, view, lines, ctx)?
        };
        let mut all = vec![first];
        if let Some((Some(side), hidden)) = wanted {
            let letters: Vec<&str> = hidden.iter().map(|m| m.letter.as_str()).collect();
            let mut subject = self.subject(&what, placed()?, ctx)?;
            let view = fitted((side.dir, side.up), std::slice::from_ref(&subject), SIZE, false).map_err(Refusal)?;
            subject.place_labels(&view)?;
            labels.extend(subject.labels.iter().flat_map(Labels::readable));
            let behind = subject.labels.as_ref().map(Labels::behind).unwrap_or_default();
            let still: Vec<&str> =
                marks.iter().zip(behind).filter(|(_, behind)| *behind).map(|(m, _)| m.letter.as_str()).collect();
            let mut lines = vec![format!("The same seen from {}, to show {}.", side.from, listed(&letters))];
            if !still.is_empty() {
                lines.push(format!("{} lies on a side that is hidden here.", listed(&still)));
            }
            all.push(self.draw(&what, subject, &side, view, lines, ctx)?);
        }
        // The same letter for both if there is one place.
        let named = |at: usize| {
            let at = at.min(marks.len().saturating_sub(1));
            let letter = if at == 0 { "A" } else { "B" };
            match labelled.get(at) {
                Some(true) => format!("{letter} in the picture, where the project has a label"),
                _ => format!("{letter} in the picture"),
            }
        };
        Ok(Some(Pictures { all, highest: named(0), lowest: named(1), labels }))
    }

    fn subject(&self, what: &Comparison<'_>, placed: placed::Placed, ctx: &HandlerCtx) -> Result<Subject, Unpictured> {
        let pose = Transform::Rigid(placed.pose);
        let cancelled = || ctx.cancel().is_cancelled();
        let mut subject = mapped_subject(what.id, what.map, true, false, what.snapshot, placed, &cancelled)
            .map_err(|e| if cancelled() { Unpictured::Cancelled } else { e.into() })?;
        if let (Some((legend, _)), true) = (&mut subject.legend, what.own) {
            // A picture can be taken out of the report.
            legend.remarks.push("Scale chosen by the report, no tolerance".to_owned());
        }
        let own = what.snapshot.project.labels();
        let unit = what.map.input().display_unit;
        let place = |p| pose.apply_point(&p).ok();
        let field = (what.id, what.field.digest());
        subject.labels = Some(Labels::with_marks(what.marks, field, own, unit, &place)?);
        Ok(subject)
    }

    /// The picture of `subject` in `view`, from the store if it has it.
    fn draw(
        &mut self,
        what: &Comparison<'_>,
        mut subject: Subject,
        side: &Side,
        mut view: fid_view::state::ViewState,
        lines: Vec<String>,
        ctx: &HandlerCtx,
    ) -> Result<Picture, Unpictured> {
        subject.bind(&mut view).map_err(Refusal)?;
        let supersample = subject.supersample(&view)?;
        // Not the view: its camera is computed with functions that computers round differently.
        let about = obj([
            ("format", text(FORMAT)),
            ("program", text(env!("CARGO_PKG_VERSION"))),
            ("side", text(&side.from)),
            ("size", text(&format!("{} x {}", SIZE[0], SIZE[1]))),
            ("supersample", text(&supersample.to_string())),
            ("shows", V::Obj(std::mem::take(&mut subject.about))),
        ]);
        let key = to_canonical_bytes(&about).map_err(|_| because("InvalidView"))?;
        let key = Digest::from_bytes(digest_bytes(&key).0);
        let (digest, file) = match (self.stored)(&key) {
            Some(found) => found,
            None => {
                subject.enlarge_points(supersample);
                subject.draw_legend(&view)?;
                let [width, height] = SIZE;
                let format = Format { width, height, background: shot::Background::Solid(MAP_BACKGROUND), supersample };
                let renderer = match &mut self.renderer {
                    Some(renderer) => renderer,
                    none => none.insert(Renderer::new(false).map_err(failed)?),
                };
                let still = shot::still(renderer, &subject.scene, &view, format).map_err(|e| match e {
                    ShotError::Render(e) => failed(e),
                    e => Refusal::from(e).into(),
                })?;
                let file = shot::opaque_png(&still).map_err(Refusal::from)?;
                (Digest::from_bytes(digest_bytes(&file).0), file.into())
            }
        };
        if ctx.cancel().is_cancelled() {
            return Err(Unpictured::Cancelled);
        }
        let alt = format!(
            "The scan {} in the colours of its deviations, seen from {}, with the key of the colours. {}",
            what.name,
            side.from,
            what.letters()
        );
        Ok(Picture { key, digest, width: SIZE[0], height: SIZE[1], alt, lines, file })
    }
}

fn failed(e: HeadlessError) -> Unpictured {
    match e {
        HeadlessError::NoAdapter => because("this computer has nothing that can draw it, not even in software"),
        e => Refusal::from(ShotError::Render(e)).into(),
    }
}

/// The first other side from which all of `hidden` can be seen, or else the first of them.
fn look_for(hidden: &[&Mark], subject: &Subject) -> Option<Side> {
    let sphere = BoundingSphere::from_points(&subject.points())?;
    let seen = |side: &Side| {
        let view = around((side.dir, side.up), sphere, SIZE);
        hidden.iter().map(|m| !super::labels::hidden(m.at, &view, &subject.scene)).collect::<Vec<_>>()
    };
    let mut one = None;
    for side in Side::others() {
        let seen = seen(&side);
        if seen.iter().all(|s| *s) {
            return Some(side);
        }
        // With two hidden places on different sides, the highest deviation goes first.
        let place = seen.iter().position(|s| *s);
        if let Some(place) = place.filter(|p| one.as_ref().is_none_or(|(best, _)| p < best)) {
            one = Some((place, side));
        }
    }
    one.map(|(_, side)| side)
}

impl Comparison<'_> {
    /// What the letters stand for.
    fn letters(&self) -> &'static str {
        match self.marks.len() {
            1 => "A is the highest and also the lowest deviation.",
            _ => "A is the highest deviation, B the lowest one.",
        }
    }

    /// Whether there are colours for deviations on both sides of the band around zero. A scale with two sides is as dark
    /// on the one as on the other.
    fn has_both_signs(&self) -> bool {
        let input = self.map.input();
        let edges: Vec<f64> = input.edges_m.iter().filter_map(|edge| edge.parse().ok()).collect();
        let above = edges.iter().copied().filter(|edge| *edge >= 0.).min_by(f64::total_cmp);
        let below = edges.iter().copied().filter(|edge| *edge <= 0.).max_by(f64::total_cmp);
        let any = |outside: &dyn Fn(f64) -> bool| self.marks.iter().any(|mark| outside(mark.deviation));
        input.palette.id.starts_with("pal.step.")
            && above.is_some_and(|edge| any(&|v| v > edge))
            && below.is_some_and(|edge| any(&|v| v < edge))
    }

    fn colours(&self) -> &'static str {
        match self.own {
            true => {
                "This report chose the scale of the colours from the deviations. It is no tolerance: no colour says \
                 whether the part is good."
            }
            false => "The colours are those of the colour map that the project has for this comparison.",
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_decimal_is_written_without_rounding() {
        for (units, exponent, shown) in [
            (35, -5, "0.00035"),
            (-5, -8, "-0.00000005"),
            (175, -2, "1.75"),
            (-70, 0, "-70"),
            (7, 2, "700"),
            (125, -3, "0.125"),
        ] {
            assert_eq!(decimal(units, exponent), shown);
        }
    }

    /// AC-2: a step of 1, 2 or 5 that holds 99 % of the points, whatever a stray one does.
    #[test]
    fn a_stray_point_does_not_widen_the_scale() {
        let outer = |all: &[f64]| edges(all.iter().copied()).unwrap().last().unwrap().clone();
        // 0.06 mm: three and a half steps of 0.02 mm.
        let mut all: Vec<f64> = (0..1000).map(|i| f64::from(i - 500) * 0.06e-3 / 500.).collect();
        let scale = edges(all.iter().copied()).unwrap();
        let shown = ["-0.00007", "-0.00005", "-0.00003", "-0.00001", "0.00001", "0.00003", "0.00005", "0.00007"];
        assert_eq!(scale, shown);
        assert!(all.iter().all(|v| v.abs() <= 0.00007));
        all.push(5e-3);
        assert_eq!(outer(&all), scale[7]);
        // Nothing deviates, one point, and no point.
        assert_eq!(outer(&[0.; 5]), "0.00000035");
        assert_eq!(outer(&[-0.0035]), "0.0035");
        assert_eq!(edges([].into_iter()), None);
        assert_eq!(edges([f64::NAN].into_iter()), None);
        assert_eq!(edges([1e9].into_iter()), None);
    }

    #[test]
    fn every_side_is_looked_from_once_and_the_opposite_one_first() {
        let sides = Side::others();
        assert_eq!(sides.len(), 13);
        assert_eq!(sides[0].from, "-x, -y and -z");
        let named: BTreeSet<&str> = sides.iter().map(|s| s.from.as_str()).collect();
        assert_eq!(named.len(), 13, "{named:?}");
        let (dir, up) = StdView::Isometric.local_dir_and_up();
        let first = Side::along(dir, up).from;
        assert_eq!(first, "+x, +y and +z");
        assert!(!named.contains(first.as_str()));
        assert!(named.contains("+z") && named.contains("-y"));
    }
}
