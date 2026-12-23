//! Where the parts of a project stand in a picture: a scan where its last alignment, or the comparison on show, has
//! put it (REQ-VIZ.SHELL.DOCK.WINDOW-026, -032 and -036). The window, captures and films use the same places. Only
//! the picture moves; the project keeps every point where it was measured.
use super::*;
use fid_geo_frame::{Rigid, Transform};
use fid_view::draw::{sub, unit, Point};

/// The element that each made element began with.
pub fn beginnings(made: &[Made]) -> BTreeMap<Uuid, Uuid> {
    let mut out = BTreeMap::new();
    for m in made.iter().filter(|m| m.kind != "scan.field" && m.kind != "scan.alignment") {
        if let Some(from) = m.from.first() {
            let start = out.get(from).copied().unwrap_or(*from);
            out.insert(m.element, start);
        }
    }
    out
}

/// What stands in one place: a coloured element for itself, because its colours belong to the place in which they
/// were computed, or everything else that was made from one element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Body {
    Coloured(Uuid),
    From(Uuid),
}

/// What each body was put onto and how; none for one whose place is not known any more.
#[derive(Default)]
struct Onto(BTreeMap<Body, Option<(Body, Transform)>>);

impl Onto {
    /// Puts a body somewhere, unless it has a place already. Returns whether it would stand on itself in the end;
    /// then it is not put there.
    fn put(&mut self, body: Body, place: Option<(Body, Transform)>) -> bool {
        let mut at = place.map(|(target, _)| target);
        while let Some(target) = at {
            if target == body {
                return true;
            }
            at = self.0.get(&target).copied().flatten().map(|(next, _)| next);
        }
        self.0.entry(body).or_insert(place);
        false
    }

    /// Where each stands in the end, in the frame of the one that all others stand on.
    fn places(&self) -> BTreeMap<Body, Transform> {
        let still = Transform::Rigid(Rigid::IDENTITY);
        let mut out = BTreeMap::new();
        for body in self.0.keys() {
            let (mut at, mut whole) = (*body, still);
            while let Some((target, pose)) = self.0.get(&at).copied().flatten() {
                let Ok(next) = pose.compose(&whole) else { break };
                (at, whole) = (target, next);
            }
            if whole != still {
                out.insert(*body, whole);
            }
        }
        out
    }
}

/// Where each scan is moved to: a coloured one as it was compared, any other by its newest usable alignment.
/// Each stands where it was put on what it was put onto, wherever that stands itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Moves {
    of: BTreeMap<Body, Transform>,
    from: BTreeMap<Uuid, Uuid>,
    coloured: BTreeSet<Uuid>,
    /// The alignments that the picture cannot show, because the two stand on each other the other way round
    /// already or come from one scan.
    circles: BTreeSet<Uuid>,
    /// The scans that were put somewhere: what each began with, what it stands on in the end, what it was put onto
    /// on the way, and when. The newest of each only.
    put: Vec<Put>,
}

#[derive(Debug, Clone, PartialEq)]
struct Put {
    start: Uuid,
    root: Uuid,
    onto: BTreeSet<Uuid>,
    at: (usize, usize),
}

impl Moves {
    /// The places of a frame.
    pub fn of_frame(frame: &DisplayFrame) -> Self {
        Self::of(&frame.fields, &frame.fits, &frame.made)
    }

    /// The places for the fields that are shown, the alignments in the order of the project, and what was made.
    pub fn of(fields: &[MappedField], fits: &[Fit], made: &[Made]) -> Self {
        let coloured = fields.iter().map(|f| f.element).collect();
        let mut out =
            Self { of: BTreeMap::new(), from: beginnings(made), coloured, circles: BTreeSet::new(), put: Vec::new() };
        let mut onto = Onto::default();
        // Colours belong to the place in which they were computed. Of two parts that were put onto each other the
        // newer comparison or alignment says which stands still.
        let mut places: Vec<_> = Vec::new();
        // The scans by the time in which each was put somewhere.
        let mut when: Vec<(Uuid, usize)> = Vec::new();
        for field in fields.iter() {
            let against = made.iter().rfind(|m| m.element == field.field).and_then(|m| m.from.get(1));
            let place = against.zip(field.placed).map(|(target, pose)| (out.body(target), pose));
            when.push((out.start(&field.element), field.at));
            places.push(((true, field.at), Body::Coloured(field.element), place, None));
            places.push(((false, field.at), Body::From(out.start(&field.element)), place, None));
        }
        for fit in fits.iter().filter(|f| f.is_usable()) {
            if let (Some(measured), Some(target), Some(pose)) = (&fit.measured, &fit.reference, fit.pose) {
                let place = Some((out.body(target), pose));
                when.push((out.start(measured), fit.at));
                places.push(((false, fit.at), Body::From(out.start(measured)), place, Some(fit.id)));
            }
        }
        when.sort_by_key(|(_, at)| *at);
        // The newest first, and of what is as new the last.
        places.sort_by_key(|(order, ..)| *order);
        for (_, body, place, fit) in places.into_iter().rev() {
            if onto.put(body, place) {
                out.circles.extend(fit);
            }
        }
        out.of = onto.places();
        let begin = |body: &Body| match body {
            Body::Coloured(id) => out.start(id),
            Body::From(id) => *id,
        };
        let mut put: Vec<Put> = Vec::new();
        for (order, (start, at)) in when.into_iter().enumerate() {
            let mut on = BTreeSet::new();
            let mut body = Body::From(start);
            while let Some((next, _)) = onto.0.get(&body).copied().flatten() {
                on.insert(begin(&next));
                body = next;
            }
            put.retain(|p: &Put| p.start != start);
            if !on.is_empty() {
                put.push(Put { start, root: begin(&body), onto: on, at: (at, order) });
            }
        }
        out.put = put;
        out
    }

    /// Whether an alignment cannot be shown, because the two stand on each other the other way round already, or
    /// come from one scan.
    pub fn is_circle(&self, fit: &Uuid) -> bool {
        self.circles.contains(fit)
    }
    /// The same for all of them.
    pub fn circles(&self) -> &BTreeSet<Uuid> {
        &self.circles
    }

    fn start(&self, id: &Uuid) -> Uuid {
        self.from.get(id).copied().unwrap_or(*id)
    }
    fn body(&self, id: &Uuid) -> Body {
        if self.coloured.contains(id) {
            Body::Coloured(*id)
        } else {
            Body::From(self.start(id))
        }
    }
    /// The movement that puts an element into its place; none for one that stands where it was measured.
    pub fn pose(&self, id: &Uuid) -> Option<&Transform> {
        self.of.get(&self.body(id))
    }

    /// The elements that would lie in another scan of the same part, or cover its colours: of the scans that stand on one target and take
    /// the same room there, only the one that was fitted or compared last is shown. `scene` has them in their places.
    pub fn aside(&self, scene: &Scene) -> BTreeSet<Uuid> {
        type Box = [Point; 2];
        let mut boxes: BTreeMap<Uuid, (Uuid, Box)> = BTreeMap::new();
        let mut add = |id: &Uuid, at: &mut dyn Iterator<Item = Point>| {
            let none = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
            let b = at.fold(none, |[lo, hi], p| {
                [std::array::from_fn(|k| lo[k].min(p[k])), std::array::from_fn(|k| hi[k].max(p[k]))]
            });
            boxes.insert(*id, (self.start(id), b));
        };
        scene.meshes.iter().for_each(|m| add(&m.entity, &mut m.vertices.iter().map(|v| v.position)));
        scene.points.iter().for_each(|(id, all)| add(id, &mut all.iter().map(|p| p.position)));
        // Two views of one side share little; two scans of the whole part nearly all.
        let same_room = |a: &Box, b: &Box| {
            (0..3).all(|k| {
                let shared = a[1][k].min(b[1][k]) - a[0][k].max(b[0][k]);
                let least = (a[1][k] - a[0][k]).min(b[1][k] - b[0][k]);
                shared >= 0.5 * least
            })
        };
        let mut out = BTreeSet::new();
        for newest in &self.put {
            let last = |p: &Put| p.root == newest.root && p.at > newest.at;
            if self.put.iter().any(last) {
                continue;
            }
            let own: Vec<&Box> = boxes.values().filter(|(start, _)| *start == newest.start).map(|(_, b)| b).collect();
            for old in self.put.iter().filter(|p| p.root == newest.root && p.start != newest.start) {
                if newest.onto.contains(&old.start) {
                    continue;
                }
                let covered = |b: &Box| own.iter().any(|a| same_room(a, b));
                let of = boxes.iter().filter(|(_, (start, b))| *start == old.start && covered(b));
                out.extend(of.map(|(id, _)| *id));
            }
            // Beside colours nothing is drawn into them that was not even put there.
            let is_coloured = |id: &Uuid| self.coloured.contains(id);
            if boxes.iter().any(|(id, (start, _))| *start == newest.start && is_coloured(id)) {
                let other = |(id, (start, b)): &(&Uuid, &(Uuid, Box))| {
                    let known = self.put.iter().any(|p| p.start == *start) || newest.onto.contains(start);
                    *start != newest.start && !known && !is_coloured(id) && own.iter().any(|a| same_room(a, b))
                };
                out.extend(boxes.iter().filter(other).map(|(id, _)| *id));
            }
        }
        out
    }

    /// Moves what a scene shows. A point that cannot be moved stays where it is.
    pub fn apply(&self, scene: &mut Scene) {
        if self.of.is_empty() {
            return;
        }
        for mesh in &mut scene.meshes {
            if let Some(pose) = self.pose(&mesh.entity) {
                for v in &mut mesh.vertices {
                    let normal = turn(pose, v.position, v.normal);
                    (v.position, v.normal) = (place(pose, v.position), normal);
                }
            }
        }
        for (id, points) in &mut scene.points {
            if let Some(pose) = self.pose(id) {
                points.iter_mut().for_each(|p| p.position = place(pose, p.position));
            }
        }
        for lines in &mut scene.lines {
            if let Some(pose) = self.pose(&lines.entity) {
                for line in &mut lines.segments {
                    line.normal = turn(pose, line.ends[0], line.normal);
                    line.ends = line.ends.map(|p| place(pose, p));
                }
            }
        }
    }

    /// The places of a field's extremes in the same picture.
    pub fn apply_to(&self, field: &mut MappedField) {
        let Some(pose) = self.pose(&field.element) else { return };
        for e in &mut field.extremes {
            e.facing = e.facing.map(|f| turn(pose, e.at, f));
            e.at = place(pose, e.at);
        }
    }
}

fn place(pose: &Transform, p: Point) -> Point {
    pose.apply_point(&p).unwrap_or(p)
}
fn turn(pose: &Transform, at: Point, normal: Point) -> Point {
    let tip = std::array::from_fn(|k| at[k] + normal[k]);
    unit(sub(place(pose, tip), place(pose, at)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A quarter turn about one axis and a shift.
    fn turned(axis: usize, shift: Point) -> Transform {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        let mut r = [[0.; 3]; 3];
        (r[axis][axis], r[u][v], r[v][u]) = (1., -1., 1.);
        Transform::Rigid(Rigid::new(r, shift).unwrap())
    }

    #[test]
    fn what_stands_on_what_stands_on_something_follows_it() {
        let [a, b, c, d] = [1, 2, 3, 4].map(|n| Body::From(Uuid::from_u128(n)));
        let (first, second) = (turned(2, [1., 2., 3.]), turned(0, [10., 0., 0.]));
        let mut onto = Onto::default();
        onto.put(b, Some((a, first)));
        onto.put(c, Some((b, second)));
        // An older place is not taken, and nothing stands on itself.
        onto.put(b, Some((d, second)));
        onto.put(a, Some((c, second)));
        onto.put(d, None);
        let places = onto.places();
        assert_eq!(places.keys().collect::<Vec<_>>(), [&b, &c]);
        let p = [5., 6., 7.];
        let on_b = place(&second, p);
        assert_eq!(on_b, [15., -7., 6.]);
        assert_eq!(place(&places[&c], p), place(&first, on_b));
        assert_ne!(place(&places[&c], p), place(&second, place(&first, p)));
    }
}
