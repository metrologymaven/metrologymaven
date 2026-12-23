//! The labels of a screenshot (`VIZ.OVERLAY.LABEL` in `VIZ.CAPTURE.SHOT`): what the project's labels on the
//! shown field say, where they stand in this view, and what the manifest says about them.
use super::{label_set::made_for, obj, text, Refusal};
use fid_canon::CValue as V;
use fid_geo_frame::LengthUnit;
use fid_num::{fmt::Limits, kdec::Decimal};
use fid_overlay::{
    label::{
        draw::{measure, project, resolve, Content, Limited, Placed, Quantity, Reading, Source, Tolerance, Values},
        layout::Rect,
        model::{Field, LabelSet, Template, ViewKey},
    },
    legend::{self, Pen},
    status::{DisplayState, Evidence, Interpretation, Provenance},
};
use fid_project::Uuid;
use fid_scan_cmd::{Judged, Label};
use fid_types::Digest;
use fid_view::{
    draw::{cross, dot, sub, unit, Mesh, Point, Scene, Sprite},
    state::{Projection, ViewState},
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Labels {
    contents: Vec<Content>,
    /// Where labels stand by the journal, and what they show of their values.
    set: LabelSet,
    pen: Pen,
    placed: Option<Placed>,
    /// Whether a point of a cloud hides what lies behind it.
    solid_points: bool,
    /// The labels of the project that each letter of a report stands for, by the place of the letter in `contents`.
    lettered: Vec<Vec<Uuid>>,
    /// Those that stand where a person put them.
    moved: Vec<Uuid>,
    /// What the places are made for.
    basis: Option<Digest>,
}

/// A place of a field that a report names by a letter.
pub(super) struct Mark {
    pub letter: String,
    pub at: Point,
    pub deviation: f64,
}

/// A limit as it was typed: the shortest decimal that is this f64.
fn decimal(metres: f64) -> Option<Decimal> {
    Decimal::parse(&format!("{metres:e}")).ok()
}
/// The decision as the overlay knows it. A word that it does not know is shown as not decidable, never as
/// good or bad.
fn state(decision: &str) -> DisplayState {
    DisplayState::ALL.into_iter().find(|s| s.upper() == decision).unwrap_or(DisplayState::NotDecidable)
}

/// What `label` says. `place` moves a point of the scan to where the picture shows it.
fn source(id: Uuid, label: &Label, place: &dyn Fn(Point) -> Option<Point>) -> Option<Source> {
    let quantity = |metres| Some(Quantity { metres, from: Provenance::Computed });
    let judged = label.judged.as_ref();
    let tolerance = |j: &Judged| Tolerance {
        limits: Limits { lower: decimal(j.lower), upper: decimal(j.upper) },
        of: Limited::Deviation,
        from: Provenance::Entered,
    };
    let reading = match label.value {
        None => Reading::NoMatch,
        Some(v) => {
            let deviation = label.quantity == "deviation";
            Reading::Values(Values {
                deviation: quantity(v).filter(|_| deviation),
                actual: quantity(v).filter(|_| !deviation),
                tolerance: judged.map(tolerance),
                ..Values::default()
            })
        }
    };
    let mut note: Vec<String> = label.note.iter().cloned().collect();
    note.extend(label.edge_limited.then(|| "the wall may be thicker here".to_owned()));
    note.extend(judged.and_then(|j| j.reason.clone()));
    Some(Source {
        id,
        digest: label.source_digest,
        name: judged.map(|j| j.characteristic.clone()),
        anchor_m: place(label.anchor)?,
        reading,
        state: if label.stale { Some(DisplayState::Stale) } else { judged.map(|j| state(&j.decision)) },
        evidence: Evidence::default(),
        interpretation: judged.map(|j| Interpretation::from_requires_label(j.provisional)),
        note: (!note.is_empty()).then(|| note.join("; ")),
    })
}

/// Pixels on both sides of the part that hold a column of labels.
const LEAST_PART: f64 = 0.35;

impl Labels {
    /// Those of `all` that were read from `field`.
    pub fn of(
        field: Uuid,
        all: impl Iterator<Item = (Uuid, Label)>,
        set: LabelSet,
        unit: LengthUnit,
        place: &dyn Fn(Point) -> Option<Point>,
    ) -> Result<Self, Refusal> {
        let pen = Pen::new()?;
        let mut contents = Vec::new();
        for (id, mut label) in all.filter(|(_, l)| l.source == field) {
            // Pictures show no decision before the decisions at comparison points are accepted: the value stays.
            // A label on a comparison has none today, so this only keeps it that way.
            label.judged = None;
            let Some(source) = source(id, &label, place) else { continue };
            let number = if label.quantity == "deviation" { Field::Deviation } else { Field::Actual };
            let own = Template::new(vec![number]).map_err(|_| legend::Error::Stale)?;
            // A label that a layout added has the deviation, which a thickness does not have.
            let chosen = set.of_source(id).map(|l| l.template()).filter(|t| t.fields() != [Field::Deviation]);
            contents.push(resolve(&source, chosen.unwrap_or(&own), unit, &pen)?);
        }
        Ok(Self {
            contents,
            set,
            pen,
            placed: None,
            solid_points: false,
            lettered: Vec::new(),
            moved: Vec::new(),
            basis: None,
        })
    }

    /// The letters of `marks` with the deviation at each, then the labels among `all` that were read from `field`, which
    /// has the digest `digest`. A label at the place of a letter with the same deviation is not drawn beside it: the
    /// letter stands for both.
    pub fn with_marks(
        marks: &[Mark],
        (field, digest): (Uuid, fid_types::Digest),
        all: impl Iterator<Item = (Uuid, Label)>,
        unit: LengthUnit,
        place: &dyn Fn(Point) -> Option<Point>,
    ) -> Result<Self, Refusal> {
        // A label keeps the coordinates of the point that it was read from. This is only for rounding, in metres.
        const SAME: f64 = 1e-9;
        let mut own: Vec<(Uuid, Label)> = all.filter(|(_, l)| l.source == field).collect();
        let pen = Pen::new()?;
        let template = Template::new(vec![Field::Name, Field::Deviation]).map_err(|_| legend::Error::Stale)?;
        let (mut contents, mut lettered) = (Vec::new(), Vec::new());
        for (n, mark) in (0..).zip(marks) {
            let id = Uuid::from_u128(MARK_ID + n);
            let at_mark = |p: Point| p.iter().zip(mark.at).all(|(a, b)| (a - b).abs() <= SAME);
            let here = |l: &Label| {
                !l.stale
                    && l.value == Some(mark.deviation)
                    && l.quantity == "deviation"
                    && place(l.anchor).is_some_and(at_mark)
            };
            let (at_it, others): (Vec<_>, Vec<_>) = own.into_iter().partition(|(_, label)| here(label));
            own = others;
            let notes: BTreeSet<&str> = at_it.iter().filter_map(|(_, label)| label.note.as_deref()).collect();
            let notes = notes.into_iter().collect::<Vec<_>>().join("; ");
            lettered.push(at_it.iter().map(|(id, _)| *id).collect());
            let deviation = Some(Quantity { metres: mark.deviation, from: Provenance::Computed });
            let source = Source {
                id,
                digest,
                name: Some(mark.letter.clone()),
                anchor_m: mark.at,
                reading: Reading::Values(Values { deviation, ..Values::default() }),
                state: None,
                evidence: Evidence::default(),
                interpretation: None,
                note: Some(notes).filter(|notes| !notes.is_empty()),
            };
            contents.push(resolve(&source, &template, unit, &pen)?);
        }
        contents.extend(Self::of(field, own.into_iter(), LabelSet::empty(field), unit, place)?.contents);
        let set = LabelSet::empty(field);
        Ok(Self { contents, set, pen, placed: None, solid_points: true, lettered, moved: Vec::new(), basis: None })
    }

    /// Whether the letter at the place `n` of the list stands for a label of the project too.
    pub fn is_labelled(&self, n: usize) -> bool {
        self.lettered.get(n).is_some_and(|labels| !labels.is_empty())
    }

    /// The labels of the project that can be read in the picture, itself or by the letter that stands for them.
    pub fn readable(&self) -> BTreeSet<Uuid> {
        let Some(placed) = &self.placed else { return BTreeSet::new() };
        let gone: BTreeSet<Uuid> = placed.hidden().chain(placed.covered()).collect();
        let shown = self.contents.iter().enumerate().filter(|(_, c)| !gone.contains(&c.id));
        shown.flat_map(|(n, c)| self.lettered.get(n).cloned().unwrap_or_else(|| vec![c.id])).collect()
    }

    /// Which labels, by their place in the list, have their point behind something in the view that they were placed in.
    pub fn behind(&self) -> Vec<bool> {
        self.contents.iter().map(|c| c.behind).collect()
    }
    fn size(view: &ViewState) -> f64 {
        legend::text_px(view) * 0.8
    }
    /// Pixels that a column of labels takes on each side of the part, when `left` pixels are the legend's.
    /// None when the part would get too small: then the labels stand on it.
    pub fn column(&self, view: &ViewState, left: f64) -> Result<f64, Refusal> {
        let size = Self::size(view);
        let mut widest = 0f64;
        for c in &self.contents {
            widest = widest.max(measure(c, &self.pen, size)?[0]);
        }
        let wide = f64::from(view.viewport.width_px);
        let column = widest + 1.5 * size;
        let fits = !self.contents.is_empty() && wide - left - 2. * column >= wide * LEAST_PART;
        Ok(if fits { column } else { 0. })
    }
    /// Whether a label that is shown has its point behind a surface.
    pub fn any_behind(&self) -> bool {
        self.placed.iter().flat_map(Placed::shown).any(|(c, _)| c.behind)
    }
    /// How many labels have no place in the picture, and how many show no text.
    pub fn counts(&self) -> V {
        let count = |n: usize| V::Num(n as f64);
        let of = |f: fn(&Placed) -> usize| count(self.placed.as_ref().map_or(0, f));
        obj([
            ("all", count(self.contents.len())),
            ("covered", of(|p| p.covered().count())),
            ("hidden", of(|p| p.hidden().count())),
        ])
    }
    /// Finds a place for every label in this view, beside the text that takes `left` pixels. Says what is not
    /// in the picture.
    pub fn place(
        &mut self,
        view: &ViewState,
        key: Option<&ViewKey>,
        scene: &Scene,
        points: &[Point],
        left: f64,
    ) -> Result<Option<String>, Refusal> {
        for c in &mut self.contents {
            c.remarks.retain(|r| r != FAR);
            c.behind =
                behind(c.anchor_m, view, &scene.meshes) || (self.solid_points && covered(c.anchor_m, view, scene));
            if c.behind {
                c.remarks.push(FAR.to_owned());
            }
        }
        let high = f64::from(view.viewport.height_px);
        let seen: Vec<_> = points.iter().filter_map(|p| project(view, *p)).collect();
        let ends =
            |k: usize| seen.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p[k]), b.max(p[k])));
        let ((x0, x1), (y0, y1)) = (ends(0), ends(1));
        let part = (x0 <= x1).then_some(Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 });
        let taken = if left > 0. { vec![Rect { x: 0., y: 0., w: left, h: high }] } else { vec![] };
        let stored = self.stored(view, key, left)?;
        let at = |id: Uuid| stored.get(&id).copied();
        let placed = Placed::new(self.contents.clone(), &at, &self.pen, view, Self::size(view), taken, part)?;
        let (hidden, all) = (placed.hidden().count(), self.contents.len());
        self.placed = Some(placed);
        Ok(match (hidden, all) {
            (_, 0) => Some("no labels on this field".to_owned()),
            (0, _) => None,
            _ => Some(format!("{hidden} of {all} labels not shown")),
        })
    }
    /// The stored places that are made for this very picture: those that a person chose, and those of a layout when
    /// nothing has changed that it depended on. All other labels get their place now, around the ones that a person
    /// chose.
    fn stored(
        &mut self,
        view: &ViewState,
        key: Option<&ViewKey>,
        left: f64,
    ) -> Result<BTreeMap<Uuid, (f64, f64)>, Refusal> {
        let frame = made_for(view, left)?;
        let label = |c: &Content| self.set.of_source(c.id);
        let place = |c: &Content| label(c)?.placement(key?).copied();
        let is_kept = |c: &Content| key.is_some_and(|k| label(c).is_some_and(|l| l.keeps_place_in(k)));
        let mut by_hand = BTreeMap::new();
        let mut basis = vec![text(frame.as_str())];
        for c in &self.contents {
            let hand = place(c).filter(|p| is_kept(c) && p.made_for() == Some(frame));
            let [w, h] = measure(c, &self.pen, Self::size(view))?;
            let mut line = vec![text(&c.id.to_string()), V::Num(w), V::Num(h)];
            line.extend(c.anchor_m.map(V::Num));
            if let Some(p) = hand {
                let (x, y) = p.at();
                // One that was only pinned where the layout had put it changes nothing for the others.
                if p.laid_out().is_none() {
                    line.extend([V::Num(x), V::Num(y)]);
                }
                by_hand.insert(c.id, (x, y));
            }
            basis.push(V::Arr(line));
        }
        let bytes = fid_canon::to_canonical_bytes(&V::Arr(basis)).map_err(|_| legend::Error::Stale)?;
        let basis = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        let laid_out = self.contents.iter().filter_map(|c| {
            let p = place(c).filter(|p| !is_kept(c) && p.laid_out() == Some(basis))?;
            Some((c.id, p.at()))
        });
        let all = laid_out.chain(by_hand.clone()).collect();
        (self.moved, self.basis) = (by_hand.into_keys().collect(), Some(basis));
        Ok(all)
    }
    /// What the places of the last layout depend on.
    pub fn basis(&self) -> Option<Digest> {
        self.basis
    }
    pub fn is_moved(&self, id: Uuid) -> bool {
        self.moved.contains(&id)
    }
    /// How many labels a person put in place under this name of a view, but for another camera or size.
    pub fn moved_elsewhere(&self, key: Option<&ViewKey>) -> usize {
        let Some(key) = key else { return 0 };
        let by_hand =
            |c: &&Content| self.set.of_source(c.id).is_some_and(|l| l.keeps_place_in(key)) && !self.is_moved(c.id);
        self.contents.iter().filter(by_hand).count()
    }
    /// The places as parts of the picture, and the labels that have none.
    pub fn places(&self, view: &ViewState) -> (Vec<(Uuid, [f64; 2])>, impl Iterator<Item = Uuid> + '_) {
        let [w, h] = [view.viewport.width_px, view.viewport.height_px].map(f64::from);
        let shown = self.placed.iter().flat_map(Placed::shown).map(|(c, r)| (c.id, [r.x / w, r.y / h]));
        (shown.collect(), self.placed.iter().flat_map(Placed::hidden))
    }
    /// Height of the smallest text in pixels.
    pub fn smallest_px(&self) -> Option<f64> {
        self.placed.as_ref().filter(|p| p.shown().next().is_some()).map(Placed::smallest_px)
    }
    pub fn draw(&self, view: &ViewState, ids: &mut super::IdTable) -> Result<Option<Mesh>, Refusal> {
        Ok(self.placed.as_ref().map(|p| p.draw(&self.pen, view, LABELS_ID, ids)).transpose()?)
    }
    /// Every label with what it says and whether it is in the picture.
    pub fn record(&self) -> V {
        let hidden: Vec<Uuid> = self.placed.iter().flat_map(Placed::hidden).collect();
        let covered: Vec<Uuid> = self.placed.iter().flat_map(Placed::covered).collect();
        let line = |l: &fid_overlay::label::draw::Line| {
            let numbers = l.numbers.iter().map(|n| if n.plus { format!("+{}", n.text) } else { n.text.clone() });
            obj([
                ("field", text(l.field.as_str())),
                ("words", text(&l.words)),
                ("numbers", V::Arr(numbers.map(|n| text(&n)).collect())),
                ("unit", l.unit.map_or(V::Null, text)),
                ("provenance", l.provenance.map_or(V::Null, |p| text(p.name()))),
            ])
        };
        let one = |c: &Content| {
            let V::Obj(mut one) = obj([
                ("id", text(&c.id.to_string())),
                ("source_digest", text(c.source_digest.as_str())),
                ("anchor_m", V::Arr(c.anchor_m.iter().map(|v| V::Num(v + 0.)).collect())),
                ("lines", V::Arr(c.lines.iter().map(line).collect())),
                ("state", c.state.map_or(V::Null, |s| text(s.name()))),
                ("remarks", V::Arr(c.remarks.iter().map(|r| text(r)).collect())),
                ("shown", V::Bool(!hidden.contains(&c.id) && !covered.contains(&c.id))),
                ("covered", V::Bool(covered.contains(&c.id))),
            ]) else {
                return V::Null;
            };
            if self.is_moved(c.id) {
                one.insert("placed_by".into(), text("person"));
            }
            V::Obj(one)
        };
        V::Arr(self.contents.iter().map(one).collect())
    }
}
/// Of the first mark. It names no project entity. The smallest ID gets its place in the picture first.
const MARK_ID: u128 = 0x0000_0000_0000_8000_8000_0000_0000_0001;
const LABELS_ID: Uuid = Uuid::from_u128(0x4c61_6265_6c73_8000_8000_0000_0000_0001);
const FAR: &str = "behind the surface";
/// The key of the open mark.
pub(super) const OPEN_MARK: &str = "Open mark: point behind the surface";

/// Whether something that is drawn hides the point at `p` in this view.
pub(super) fn hidden(p: Point, view: &ViewState, scene: &Scene) -> bool {
    behind(p, view, &scene.meshes) || covered(p, view, scene)
}

/// Whether points of a cloud stand before the one at `p`. A cloud has no surface: what lies nearer to the viewer by more
/// than a fiftieth of the depth of all points belongs to another side. It hides `p` if it is drawn at the same place, or
/// if `p` is as close to its line of sight as the points of the cloud are to each other: a wall is no window because its
/// points are far apart.
fn covered(p: Point, view: &ViewState, scene: &Scene) -> bool {
    let c = &view.camera;
    let ahead = unit(sub(c.target_m, c.eye_m));
    let depth = |p: Point| dot(sub(p, c.eye_m), ahead);
    let Some([x, y]) = project(view, p) else { return false };
    let all = || scene.points.iter().flat_map(|(_, sprites)| sprites);
    let (near, far) = all()
        .map(|s| depth(s.position))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(near, far), d| (near.min(d), far.max(d)));
    let apart = spacing(p, || all().map(|s| s.position));
    let nearer = |s: &&Sprite| depth(p) - depth(s.position);
    // The surface of `p` itself comes nearer beside it, the more the flatter it is seen.
    const FLATTEST: f64 = 4.;
    let between = |s: &&Sprite| {
        let off = sub(s.position, p);
        let along = dot(off, ahead);
        dot(off, off) - along * along <= apart * apart && nearer(s) > apart * FLATTEST
    };
    all().filter(|s| nearer(s) > (far - near) / 50.).any(|s| {
        let half = f64::from(s.size_px) / 2.;
        between(&s) || project(view, s.position).is_some_and(|[u, v]| (u - x).abs() <= half && (v - y).abs() <= half)
    })
}

/// How far the points of a cloud are from each other near `p`: the distance of the fourth nearest one, or that of the
/// neighbour of `p`, if `p` is a stray point. Zero for a cloud of less than five points.
fn spacing<I: Iterator<Item = Point>>(p: Point, all: impl Fn() -> I) -> f64 {
    let nearest = |to: Point| {
        let mut four = [(f64::INFINITY, to); 4];
        for q in all() {
            let off = sub(q, to);
            let mut found = (dot(off, off), q);
            if found.0 > 0. {
                for kept in &mut four {
                    if found.0 < kept.0 {
                        std::mem::swap(kept, &mut found);
                    }
                }
            }
        }
        four
    };
    let [(_, neighbour), .., (own, _)] = nearest(p);
    let [.., (others, _)] = nearest(neighbour);
    Some(own.min(others).sqrt()).filter(|apart| apart.is_finite()).unwrap_or(0.)
}

/// Whether a surface that is drawn lies between the sample at `p` and the viewer (Möller and Trumbore). The
/// triangles that touch the sample are its own surface: their plane meets the line of sight only there, so they
/// can hide nothing. Every other one counts, however thin the wall is.
pub(super) fn behind(p: Point, view: &ViewState, meshes: &[Mesh]) -> bool {
    let c = &view.camera;
    let to_eye = sub(c.eye_m, p);
    let way = match c.projection {
        Projection::Perspective { .. } => to_eye,
        // All lines of sight are parallel.
        Projection::Ortho { .. } => {
            let back = unit(sub(c.eye_m, c.target_m));
            back.map(|v| v * dot(to_eye, back))
        }
    };
    // Rounding, in parts of a triangle: a line of sight between two triangles does not slip through.
    const EDGE: f64 = 1e-9;
    let hides = |[a, b, c]: [Point; 3]| {
        let (ab, ac) = (sub(b, a), sub(c, a));
        let n = cross(way, ac);
        let det = dot(ab, n);
        if det == 0. {
            return false;
        }
        let from = sub(p, a);
        let u = dot(from, n) / det;
        let q = cross(from, ab);
        let v = dot(way, q) / det;
        let t = dot(ac, q) / det;
        if !(u >= -EDGE && v >= -EDGE && u + v <= 1. + EDGE && t > 0. && t < 1.) {
            return false;
        }
        let hit: Point = std::array::from_fn(|k| p[k] + way[k] * t);
        // What a clipping plane takes away hides nothing.
        view.clips.iter().all(|c| dot(c.normal, hit) >= c.offset_m) && !touches(p, [a, b, c])
    };
    meshes.iter().flat_map(|m| m.triangles.iter().filter_map(|t| m.triangle(t))).any(|t| hides(t.map(|v| v.position)))
}
/// Whether `p` is on the triangle, but for rounding: a hundred-millionth of its longest side.
fn touches(p: Point, t: [Point; 3]) -> bool {
    let length = |v: Point| dot(v, v).sqrt();
    let sides = [0, 1, 2].map(|i| (t[i], sub(t[(i + 1) % 3], t[i])));
    let near = sides.iter().map(|(_, s)| length(*s)).fold(0., f64::max) * 1e-8;
    let on_side = |(a, s): &(Point, Point)| {
        let v = sub(p, *a);
        let along = (dot(v, *s) / dot(*s, *s)).clamp(0., 1.);
        // A side without a length is a point.
        length(std::array::from_fn(|k| v[k] - if along.is_nan() { 0. } else { s[k] * along })) <= near
    };
    let n = unit(cross(sides[0].1, sides[1].1));
    let inside = sides.iter().all(|(a, s)| dot(cross(*s, sub(p, *a)), n) >= 0.);
    sides.iter().any(on_side) || (inside && dot(sub(p, t[0]), n).abs() <= near)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use fid_types::Digest;

    fn label() -> Label {
        Label {
            anchor: [0.; 3],
            frame: fid_geo_types::FrameRef::from_bytes([1; 16]),
            value: Some(0.00010004),
            quantity: "deviation".into(),
            source: Uuid::from_u128(1),
            source_digest: Digest::from_bytes([2; 32]),
            edge_limited: false,
            note: Some("after 1 of 200 points were left out by a person".into()),
            stale: false,
            judged: Some(Judged {
                characteristic: "Flatness 1".into(),
                lower: -0.0001,
                upper: 0.0001,
                inside: Some(false),
                decision: "NONCONFORMS".into(),
                told: Default::default(),
                reason: None,
                record: None,
                evaluation_basis: None,
                uncertainty: None,
                provisional: true,
            }),
        }
    }
    fn says(l: &Label) -> Content {
        let fields = vec![Field::Name, Field::Deviation, Field::Tolerance, Field::Status];
        let s = source(Uuid::from_u128(3), l, &Some).unwrap();
        resolve(&s, &Template::new(fields).unwrap(), LengthUnit::Mm, &Pen::new().unwrap()).unwrap()
    }

    #[test]
    fn a_decision_is_shown_with_its_limits_and_that_it_is_provisional() {
        let c = says(&label());
        assert_eq!(c.state, Some(DisplayState::Nonconforms));
        let numbers = |i: usize| c.lines[i].numbers.iter().map(|n| n.text.as_str()).collect::<Vec<_>>();
        // The value does not read as the limit that it is beyond.
        assert_eq!(
            (c.lines[0].words.as_str(), numbers(1), numbers(2)),
            ("Flatness 1", vec!["0.10004"], vec!["-0.1", "0.1"])
        );
        assert_eq!(c.remarks.join(" "), "interpretation: provisional after 1 of 200 points were left out by a person");
        assert!(c.remarks.iter().all(|r| r.len() <= 40));
    }

    /// A closed plate of `across` metres with walls of `wall`, a grid of 20 by 20 on both faces.
    fn plate(across: f64, wall: f64) -> Mesh {
        let at = |i: usize, j: usize, z: f64| [across * i as f64 / 20., across * j as f64 / 20., z];
        let mut faces = vec![];
        for z in [0., wall] {
            for i in 0..20 {
                for j in 0..20 {
                    let [a, b, c, d] = [at(i, j, z), at(i + 1, j, z), at(i + 1, j + 1, z), at(i, j + 1, z)];
                    faces.extend([[a, b, c], [a, c, d]]);
                }
            }
        }
        let corners = [[0, 0], [20, 0], [20, 20], [0, 20]];
        for k in 0..4 {
            let ([i, j], [m, n]) = (corners[k], corners[(k + 1) % 4]);
            let [a, b, c, d] = [at(i, j, 0.), at(m, n, 0.), at(m, n, wall), at(i, j, wall)];
            faces.extend([[a, b, c], [a, c, d]]);
        }
        let points: Vec<Point> = faces.iter().flatten().copied().collect();
        let list: Vec<[u64; 3]> = (0..faces.len() as u64).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
        let mesh = fid_geo_types::Mesh::from_points(fid_geo_types::FrameRef::from_bytes([0; 16]), &points, &list);
        let target = fid_pick::Target::new(fid_geo_types::GeometryElement::Mesh(mesh.unwrap()), false).unwrap();
        let targets = std::collections::BTreeMap::from([(Uuid::from_u128(5), target)]);
        crate::views::interactive::scene(&targets, &Default::default()).unwrap().0.meshes.remove(0)
    }

    /// What is on the far side of a thin wall is behind it, on large and on tiny parts and in both projections.
    #[test]
    fn a_point_behind_a_thin_wall_is_behind_the_surface() {
        for (across, walls) in [(1., [0.0005, 0.001, 0.003]), (1e-4, [5e-8, 1e-6, 1e-5])] {
            for wall in walls {
                let mesh = [plate(across, wall)];
                let mut view = fid_view::state::default_view_state(800, 600);
                for ortho in [false, true] {
                    if ortho {
                        view.camera.projection = Projection::Ortho { height_m: across };
                    }
                    for (x, y) in [(0.8, 0.3), (0.5, 0.5), (0.05, 0.95)] {
                        let place = |z| [across * x, across * y, z];
                        view.camera.target_m = [across / 2., across / 2., 0.];
                        // From above, exactly and at a slant, then from below.
                        for (dx, up) in [(0., true), (1., true), (0., false), (1., false)] {
                            let z = if up { 2. } else { -2. } * across;
                            view.camera.eye_m = [across * (0.5 + dx), across / 2., z];
                            let seen = [behind(place(wall), &view, &mesh), behind(place(0.), &view, &mesh)];
                            assert_eq!(seen, [!up, up], "{across} {wall} ortho {ortho} {x} {y} {dx} {up}");
                        }
                    }
                }
            }
        }
    }

    /// The upper face is cut away, so nothing hides the lower one.
    #[test]
    fn what_is_cut_away_hides_nothing() {
        let mesh = [plate(1., 0.001)];
        let mut view = fid_view::state::default_view_state(800, 600);
        (view.camera.eye_m, view.camera.target_m) = ([0.5, 0.5, 2.], [0.5, 0.5, 0.]);
        assert!(behind([0.8, 0.3, 0.], &view, &mesh));
        view.clips = vec![fid_view::state::ClipPlane { id: 1, normal: [0., 0., -1.], offset_m: -0.0005 }];
        assert!(!behind([0.8, 0.3, 0.], &view, &mesh));
    }

    /// Whatever a label says about a decision, a picture shows its value and nothing else.
    #[test]
    fn no_decision_reaches_a_picture() {
        let all = [(Uuid::from_u128(3), label()), (Uuid::from_u128(4), Label { stale: true, ..label() })];
        let other = Uuid::from_u128(7);
        assert!(Labels::of(other, all.clone().into_iter(), LabelSet::empty(other), LengthUnit::Mm, &Some)
            .unwrap()
            .contents
            .is_empty());
        let labels =
            Labels::of(Uuid::from_u128(1), all.into_iter(), LabelSet::empty(other), LengthUnit::Mm, &Some).unwrap();
        let states: Vec<_> = labels.contents.iter().map(|c| c.state).collect();
        assert_eq!(states, [None, Some(DisplayState::Stale)]);
        let said = format!("{:?}", labels.record());
        for word in ["CONFORM", "Conform", "conform", "Flatness", "0.1\"", "provisional"] {
            assert!(!said.contains(word), "{word}: {said}");
        }
        assert!(said.contains("0.1000"), "{said}");
    }

    #[test]
    fn no_word_becomes_a_verdict_by_mistake() {
        let mut l = label();
        for (decision, state) in [
            ("CONFORMS", DisplayState::Conforms),
            ("NOT_DECIDABLE", DisplayState::NotDecidable),
            ("INDETERMINATE", DisplayState::Indeterminate),
            ("conforms, perhaps", DisplayState::NotDecidable),
        ] {
            l.judged.as_mut().unwrap().decision = decision.into();
            assert_eq!(says(&l).state, Some(state), "{decision}");
        }
        l.judged = None;
        assert_eq!(says(&l).state, None, "nobody decided");
        l.stale = true;
        assert_eq!(says(&l).state, Some(DisplayState::Stale));
        l.value = None;
        let c = says(&l);
        assert_eq!(c.state, Some(DisplayState::Stale), "out of date holds without a value too");
        assert!(c.lines.iter().all(|l| l.numbers.is_empty()) && c.lines.iter().any(|l| l.words == "No value"), "{c:?}");
    }
}
