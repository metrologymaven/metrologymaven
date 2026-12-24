//! The picture that a report has of every scan comparison (`RPT.MODEL.BLOCKS.CMPVIEW`, D-138): the scan as
//! [`super::still`] draws it, with the places of the highest and of the lowest deviation. Of the eight isometric sides it
//! is the one that shows most of the scan from outside of the material: seen from behind, a bump would look like a hollow.
//! If the scan hides one of the two places there, there is a second picture from a side where it can be seen.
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
use fid_render::{
    headless::{HeadlessError, Renderer},
    shade::real::Look,
};
use fid_scan_cmd::Element;
use fid_scan_cmp::{band, DevStatus, DeviationField};
use fid_types::Digest;
use fid_view::{
    draw::{dot, unit, Point},
    nav::{BoundingSphere, StdView},
};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Over the 170 mm between the margins of an A4 page this is more than 200 pixels for each inch.
const SIZE: [u32; 2] = [1400, 950];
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

/// The points of the scan of a comparison in the coordinates of the reference, and which of them have the highest and
/// the lowest deviation.
struct Located {
    points: Vec<Point>,
    extremes: [(usize, f64); 2],
}

fn located(
    id: Uuid,
    snapshot: &Snapshot,
    poses: &Poses,
    state: &dyn StateView,
    ctx: &HandlerCtx,
) -> Result<Option<Located>, Unpictured> {
    let Some(Element::Field { actual, field }) = snapshot.project.elements.get(&id) else { return Ok(None) };
    let Some(extremes) = extremes(field) else { return Ok(None) };
    if snapshot.project.elements.get(actual).map(Element::digest) != Some(field.provenance().actual_digest) {
        return Err(because("the active stage has other points of this scan than those that were compared"));
    }
    let pose = Transform::Rigid(placed_in(id, snapshot, poses, state, ctx)?.pose);
    let placed = |p: Point| pose.apply_point(&p).map_err(|_| Refusal(super::missing("InvalidGeometry")));
    let points = super::shape::Shape::read(&snapshot.project, *actual, placed)?.points;
    Ok(Some(Located { points, extremes }))
}

impl Located {
    /// Where the highest and the lowest deviation are.
    fn places(&self) -> Result<[Point; 2], Unpictured> {
        match self.extremes.map(|(i, _)| self.points.get(i).copied()) {
            [Some(high), Some(low)] => Ok([high, low]),
            _ => Err(because("a point of the scan is not in the project")),
        }
    }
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
    located(id, snapshot, poses, state, ctx)?.map(|located| located.places()).transpose()
}

/// Which way the scan faces.
struct Facing {
    /// Out of the material at each mark, where it is known.
    marks: Vec<Option<Point>>,
    /// The same at points all over the scan, each with the area that it stands for.
    scan: Vec<(Point, f64)>,
}
impl Facing {
    /// So many points are enough to tell the sides apart.
    const SAMPLE: usize = 2000;
    /// The least cosine between a normal and the way to the viewer. With less a surface is seen from its edge.
    const EDGE_ON: f64 = 0.1;

    fn of(field: &DeviationField, actual: Uuid, located: &Located, marks: usize, snapshot: &Snapshot) -> Self {
        let place = |i: usize| located.points.get(i).map(|p| (i, *p));
        let count = valid(field).count();
        let all = valid(field).step_by(count.div_ceil(Self::SAMPLE).max(1)).map(|(i, _)| i);
        let marked = located.extremes.iter().take(marks).map(|(i, _)| *i);
        let asked: Vec<(usize, Point)> = marked.chain(all).filter_map(place).collect();
        let mut normals = snapshot.project.outward(field, &asked);
        normals.resize(asked.len(), None);
        // The points of a cloud count alike.
        let weights = snapshot.project.mesh(actual).ok().and_then(|m| band::vertex_weights(m.mesh()).ok());
        let weight = |i: usize| weights.as_ref().map_or(1., |all| all.get(i).copied().unwrap_or(0.));
        let scan = asked.iter().zip(&normals).skip(marks);
        let scan = scan.filter_map(|((i, _), normal)| Some(((*normal)?, weight(*i)))).collect();
        normals.truncate(marks);
        Self { marks: normals, scan }
    }

    /// Whether the mark `n` is not known to be seen from behind or from its edge.
    fn shows(&self, n: usize, side: &Side) -> bool {
        self.marks.get(n).copied().flatten().is_none_or(|normal| -dot(normal, side.dir) > Self::EDGE_ON)
    }

    /// How much of the scan is seen from outside of the material, and how large it would be if it faced the viewer.
    fn area(&self, side: &Side) -> [f64; 2] {
        let seen = |(normal, area): &(Point, f64)| area * (-dot(*normal, side.dir)).max(0.);
        [self.scan.iter().map(seen).sum(), self.scan.iter().map(|(_, area)| area).sum()]
    }

    /// The isometric side for the first picture. Best is one that shows both marks, then one that shows the mark
    /// `farther`, then any with a mark. Among these it is the one that shows most of the scan, and the first of the
    /// list if others show about as much.
    fn best(&self, farther: usize, shown: &dyn Fn(usize, &Side) -> bool) -> Side {
        /// Parts of the scan that make a difference.
        const STEPS: f64 = 20.;
        let sides = Side::corners();
        let areas: Vec<[f64; 2]> = sides.iter().map(|side| self.area(side)).collect();
        let most = areas.iter().map(|[seen, _]| *seen).fold(0., f64::max);
        let less = |[seen, all]: &[f64; 2]| if *all > 0. { ((most - seen) / all * STEPS) as u32 } else { 0 };
        let rank = |side: &Side| {
            let shown: Vec<bool> = (0..self.marks.len()).map(|n| shown(n, side)).collect();
            match (shown.iter().all(|s| *s), shown.get(farther), shown.contains(&true)) {
                (true, ..) => 0,
                (_, Some(true), _) => 1,
                (.., true) => 2,
                _ => 3,
            }
        };
        let order = |(side, area): &(Side, &[f64; 2])| (rank(side), less(area));
        let best = sides.into_iter().zip(&areas).min_by_key(order);
        best.map_or_else(Side::isometric, |(side, _)| side)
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

    fn isometric() -> Self {
        let (dir, up) = StdView::Isometric.local_dir_and_up();
        Self::along(dir, up)
    }

    /// The eight isometric sides. The first is the one that a viewer calls so, and the next one is the same from below.
    fn corners() -> Vec<Self> {
        let first = Self::isometric();
        let corner = |n: u32| unit([1, 2, 0].map(|k| if n >> k & 1 == 1 { 1. } else { -1. }));
        let others = (1..8).map(|n| Self::along(corner(n), first.up)).collect::<Vec<_>>();
        std::iter::once(first).chain(others).collect()
    }

    fn opposite(&self) -> Self {
        Self::along(self.dir.map(|d| -d), self.up)
    }

    /// The other sides to look from, the opposite one first, then the other corners and the faces.
    fn others(&self) -> Vec<Self> {
        let opposite = self.opposite();
        let known = [self.from.clone(), opposite.from.clone()];
        let faces = StdView::ALL.into_iter().filter(|v| *v != StdView::Isometric).map(StdView::local_dir_and_up);
        let faces = faces.map(|(dir, up)| Self::along(dir, up));
        let others = Self::corners().into_iter().chain(faces).filter(|side| !known.contains(&side.from));
        std::iter::once(opposite).chain(others).collect()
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
        let Some(Element::Field { actual, field }) = snapshot.project.elements.get(&id) else { return Ok(None) };
        if extremes(field).is_none() {
            return Ok(None);
        }
        allowed(&self.policy, MediaKind::Screenshot)
            .map_err(|_| because("the settings of this computer do not allow pictures"))?;
        let placed = || placed_in(id, snapshot, self.poses, state, ctx);
        let Some(located) = located(id, snapshot, self.poses, state, ctx)? else { return Ok(None) };
        let ([high, low], [at_high, at_low]) = (located.extremes, located.places()?);
        let mark = |letter: &str, at, (_, deviation): (usize, f64)| Mark { letter: letter.to_owned(), at, deviation };
        let marks = match high.0 == low.0 {
            true => vec![mark("A", at_high, high)],
            false => vec![mark("A", at_high, high), mark("B", at_low, low)],
        };
        // The usual scale of the project is a choice of the program, which the report then makes and says itself.
        let is_set = |map: &&ColorMapSpec| !snapshot.usual_maps.contains(&id) && map.input().mode == Mode::Stepped;
        let own = match snapshot.color_maps.get(&id).filter(is_set) {
            Some(_) => None,
            None => Some(own_map(&id, field).ok_or_else(|| because("no scale holds its deviations"))?),
        };
        let map = own.as_ref().or_else(|| snapshot.color_maps.get(&id)).ok_or_else(|| because("it has no colours"))?;
        let what = Comparison { id, name, field, map, own: own.is_some(), marks: &marks, snapshot };

        let facing = Facing::of(field, *actual, &located, marks.len(), snapshot);
        let mut subject = self.subject(&what, placed()?, ctx)?;
        // Before anything else stands in the scene.
        let labelled: Vec<bool> =
            (0..marks.len()).map(|n| subject.labels.as_ref().is_some_and(|l| l.is_labelled(n))).collect();
        let mut labels = BTreeSet::new();
        let sphere = BoundingSphere::from_points(&subject.points()).ok_or_else(|| because("nothing to show"))?;
        let farther = usize::from(high.1.abs() < low.1.abs());
        let shown = |n: usize, side: &Side| facing.shows(n, side) && in_sight(marks.get(n), side, sphere, &subject);
        let side = facing.best(farther, &shown);
        let view = fitted((side.dir, side.up), std::slice::from_ref(&subject), SIZE, false).map_err(Refusal)?;
        subject.place_labels(&view, None)?;
        let shown = |n: usize, side: &Side| facing.shows(n, side) && in_sight(marks.get(n), side, sphere, &subject);
        labels.extend(subject.labels.iter().flat_map(Labels::readable));
        let hidden = hidden_in(&marks, &subject, &facing, &side);
        let here = unseen(&marks, &hidden, &subject, &side, &shown);
        // What the second picture shows is known when its labels are placed, and the words of the first one say it.
        let mut second = None;
        if let Some(side) = look_for(&hidden, farther, &side, &shown) {
            let mut subject = self.subject(&what, placed()?, ctx)?;
            let view = fitted((side.dir, side.up), std::slice::from_ref(&subject), SIZE, false).map_err(Refusal)?;
            subject.place_labels(&view, None)?;
            let still = hidden_in(&marks, &subject, &facing, &side);
            let (never, found): (Vec<usize>, Vec<usize>) = hidden.iter().partition(|n| still.contains(n));
            if !found.is_empty() {
                labels.extend(subject.labels.iter().flat_map(Labels::readable));
                let mut lines =
                    vec![format!("The same seen from {}, to show {}.", side.from, listed(&letters(&marks, &found)))];
                if !still.is_empty() {
                    let why = unseen(&marks, &still, &subject, &side, &shown);
                    let never = match never.is_empty() {
                        true => String::new(),
                        false => format!("; no picture shows {}", listed(&letters(&marks, &never))),
                    };
                    lines.push(format!("{why}{never}."));
                }
                second = Some((subject, side, view, lines, found, never));
            }
        }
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
            let it = if hidden.len() == 1 { "it" } else { "them" };
            let more = match &second {
                None => format!("none of the sides that this report tried shows {it}"),
                Some((.., never)) if never.is_empty() => format!("the next picture shows {it} from another side"),
                Some((.., found, never)) => {
                    let [found, never] = [found, never].map(|of| listed(&letters(&marks, of)));
                    format!("the next picture shows {found} from another side, and no picture shows {never}")
                }
            };
            lines.push(format!("{here}; {more}."));
        }
        let mut all = vec![self.draw(&what, subject, &side, view, lines, ctx)?];
        if let Some((subject, side, view, lines, ..)) = second {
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
        let mut subject = mapped_subject(what.id, what.map, true, None, what.snapshot, placed, &cancelled)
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
        let supersample = subject.supersample(&view, Look::Measuring)?;
        // Not the view: its camera is computed with functions that computers round differently.
        let about = obj([
            ("format", text(FORMAT)),
            ("program", text(&crate::observe::program_version(env!("CARGO_PKG_VERSION")))),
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
                let over = subject.scene.meshes.len();
                subject.draw_legend(&view)?;
                let [width, height] = SIZE;
                let format = Format {
                    width,
                    height,
                    background: shot::Background::Solid(MAP_BACKGROUND),
                    supersample,
                    look: Look::Measuring,
                    hollows: &[],
                    contact_shadow: false,
                };
                let renderer = match &mut self.renderer {
                    Some(renderer) => renderer,
                    none => none.insert(Renderer::new(false).map_err(failed)?),
                };
                let still = shot::still(renderer, &subject.scene, over, &view, format).map_err(|e| match e {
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

/// Whether nothing that is drawn stands before `mark`, seen from `side`.
fn in_sight(mark: Option<&Mark>, side: &Side, sphere: BoundingSphere, subject: &Subject) -> bool {
    let view = around((side.dir, side.up), sphere, SIZE);
    mark.is_some_and(|mark| !super::labels::hidden(mark.at, &view, &subject.scene))
}

/// Which of `marks` nobody sees from `side`, the one that `subject` was placed for: something is before them, or their
/// surface is seen from behind.
fn hidden_in(marks: &[Mark], subject: &Subject, facing: &Facing, side: &Side) -> Vec<usize> {
    let behind = subject.labels.as_ref().map(Labels::behind).unwrap_or_default();
    (0..marks.len()).filter(|n| behind.get(*n) == Some(&true) || !facing.shows(*n, side)).collect()
}

/// Why nobody sees the marks `hidden` from `side`, the one that `subject` was placed for. A place is on the far side if
/// it is `shown` from there.
fn unseen(
    marks: &[Mark],
    hidden: &[usize],
    subject: &Subject,
    side: &Side,
    shown: &dyn Fn(usize, &Side) -> bool,
) -> String {
    let covered = subject.labels.as_ref().map(Labels::behind).unwrap_or_default();
    let opposite = side.opposite();
    let why = |n: usize| match (shown(n, &opposite), covered.get(n)) {
        (true, _) => 0,
        (_, Some(true)) => 1,
        _ => 2,
    };
    let said = ["on the far side", "hidden by another part of the scan", "not seen from the front"];
    let said = said.into_iter().enumerate().filter_map(|(reason, said)| {
        let of: Vec<usize> = hidden.iter().copied().filter(|n| why(*n) == reason).collect();
        let are = if of.len() == 1 { "is" } else { "are" };
        (!of.is_empty()).then(|| format!("{} {are} {said}", listed(&letters(marks, &of))))
    });
    said.collect::<Vec<_>>().join(", and ")
}

fn letters<'a>(marks: &'a [Mark], of: &[usize]) -> Vec<&'a str> {
    of.iter().filter_map(|n| marks.get(*n)).map(|m| m.letter.as_str()).collect()
}

/// The first other side than `from` from which all of `hidden` can be seen. If there is none, one that shows the mark
/// `farther`, or else one that shows any of them.
fn look_for(hidden: &[usize], farther: usize, from: &Side, shown: &dyn Fn(usize, &Side) -> bool) -> Option<Side> {
    let rank = |side: &Side| {
        let seen: Vec<usize> = hidden.iter().copied().filter(|n| shown(*n, side)).collect();
        match (seen.len(), seen.contains(&farther)) {
            (0, _) => None,
            (all, _) if all == hidden.len() => Some(0),
            (_, true) => Some(1),
            _ => Some(2),
        }
    };
    let sides = from.others().into_iter().filter_map(|side| rank(&side).map(|rank| (rank, side)));
    sides.min_by_key(|(rank, _)| *rank).map(|(_, side)| side)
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
    fn a_side_that_shows_the_larger_deviation_goes_first() {
        // One mark is seen from +z only and the other one from +x only.
        let shown = |n: usize, side: &Side| side.from == ["+z", "+x"][n];
        let from = |hidden: &[usize], farther| look_for(hidden, farther, &Side::isometric(), &shown).map(|s| s.from);
        for (farther, side) in [(0, "+z"), (1, "+x")] {
            assert_eq!(from(&[0, 1], farther).as_deref(), Some(side));
            assert_eq!(from(&[1 - farther], farther).as_deref(), Some(["+z", "+x"][1 - farther]));
        }
        let never = |_: usize, _: &Side| false;
        assert!(look_for(&[0, 1], 0, &Side::isometric(), &never).is_none());
        // A side that shows both is better than an earlier one that shows the larger.
        let both = |n: usize, side: &Side| side.from == "+z" || (n == 0 && side.from == "-x, -y and -z");
        assert_eq!(look_for(&[0, 1], 0, &Side::isometric(), &both).unwrap().from, "+z");
    }

    /// A plate of points 3 mm apart, 90 mm wide, with a wall of such points on it. In a picture of the plate there are
    /// 18 pixels from one to the next, and a point is drawn 5 pixels wide.
    #[test]
    fn a_wall_of_points_hides_what_is_behind_it() {
        use fid_view::draw::{Scene, Sprite};
        let sprite = |position| Sprite { id: [1, 0], position, colour: [0.; 3], size_px: 5 };
        let grid = || (0..31 * 31).map(|i| [f64::from(i % 31) * 3e-3, f64::from(i / 31) * 3e-3]);
        let plate = || grid().map(|[x, y]| [x, y, 0.]);
        let wall = || grid().filter(|[_, z]| *z > 0.).map(|[y, z]| [0.0601, y, z]);
        let sides = Side::corners();
        let seen = |p: Point, points: Vec<Point>| -> Vec<&str> {
            let sphere = BoundingSphere::from_points(&points).unwrap();
            let scene =
                Scene { points: vec![(Uuid::NIL, points.into_iter().map(sprite).collect())], ..Scene::default() };
            let shown = |side: &&Side| {
                side.from.ends_with("+z")
                    && !super::super::labels::hidden(p, &around((side.dir, side.up), sphere, SIZE), &scene)
            };
            sides.iter().filter(shown).map(|side| side.from.as_str()).collect()
        };
        let above = ["+x, +y and +z", "-x, +y and +z", "+x, -y and +z", "-x, -y and +z"];
        // A place on the plate, and a stray point over it. Nothing but the wall hides them, and only from its other side.
        for (place, stray) in [([0.036, 0.045, 0.], None), ([0.036, 0.045, 0.004], Some([0.036, 0.045, 0.004]))] {
            let mut open = seen(place, plate().chain(stray).collect());
            open.sort_unstable();
            let mut all = above;
            all.sort_unstable();
            assert_eq!(open, all);
            let mut open = seen(place, plate().chain(wall()).chain(stray).collect());
            open.sort_unstable();
            assert_eq!(open, ["-x, +y and +z", "-x, -y and +z"], "{place:?}");
        }
    }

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
        let sides = Side::isometric().others();
        assert_eq!(sides.len(), 13);
        assert_eq!(sides[0].from, "-x, -y and -z");
        let named: BTreeSet<&str> = sides.iter().map(|s| s.from.as_str()).collect();
        assert_eq!(named.len(), 13, "{named:?}");
        assert!(!named.contains("+x, +y and +z") && named.contains("+z") && named.contains("-y"));
        let corners = Side::corners();
        assert_eq!((corners.len(), corners[0].from.as_str()), (8, "+x, +y and +z"));
        assert_eq!(corners[1].from, "+x, +y and -z");
        for side in &corners {
            let from: BTreeSet<String> = side.others().into_iter().map(|s| s.from).chain([side.from.clone()]).collect();
            assert_eq!(from.len(), 14, "{from:?}");
        }
    }

    /// REQ-002: a surface is shown from outside of the material, then from where most of it is seen.
    #[test]
    fn the_scan_is_seen_from_its_front() {
        let [up, down, back]: [Point; 3] = [[0., 0., 1.], [0., 0., -1.], [0., -1., 0.]];
        let best = |marks: &[Option<Point>], scan: &[(Point, f64)], farther: usize, hidden: &[(usize, &str)]| {
            let facing = Facing { marks: marks.to_vec(), scan: scan.to_vec() };
            let shown = |n: usize, side: &Side| facing.shows(n, side) && !hidden.contains(&(n, side.from.as_str()));
            facing.best(farther, &shown).from
        };
        let (top, under) = ("+x, +y and +z", "+x, +y and -z");
        assert_eq!(best(&[Some(up); 2], &[(up, 1.)], 0, &[]), top);
        assert_eq!(best(&[Some(down); 2], &[(down, 1.)], 0, &[]), under);
        // The underside is larger, and the marks are on both. A few points more on one side say nothing.
        assert_eq!(best(&[None; 2], &[(up, 1.), (down, 2.)], 0, &[]), under);
        assert_eq!(best(&[None; 2], &[(up, 1.), (down, 1.05)], 0, &[]), top);
        // On two sides that can be seen at once, and on opposite ones: then the one farther from zero.
        assert_eq!(best(&[Some(up), Some(back)], &[(up, 1.)], 0, &[]), "+x, -y and +z");
        assert_eq!(best(&[Some(up), Some(down)], &[(up, 9.), (down, 1.)], 1, &[]), under);
        assert_eq!(best(&[Some(up), Some(down)], &[(up, 1.), (down, 9.)], 0, &[]), top);
        // Something stands before a mark.
        assert_eq!(best(&[Some(up); 2], &[(up, 1.)], 0, &[(1, top)]), "-x, +y and +z");
        // Nothing is known.
        assert_eq!(best(&[None; 2], &[], 0, &[]), top);
    }
}
