//! Where the parts of a project stand in a picture: a scan where its last alignment, or the comparison on show, has
//! put it (REQ-VIZ.SHELL.DOCK.WINDOW-026, -032 and -036). The window, captures and films use the same places. Only
//! the picture moves; the project keeps every point where it was measured.
use super::shared::{Facings, Shapes};
use super::*;
use fid_geo_frame::{Rigid, Transform};
use fid_view::draw::{sub, unit, Point};

/// How much of a surface has to be there again before it is left out, and how much of a coloured one may lie in
/// something else.
const ALL: f64 = 0.85;
const MOST: f64 = 0.5;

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
    /// When each element itself was fitted or compared last.
    used: BTreeMap<Uuid, usize>,
    /// The elements that something was fitted to or compared with.
    targets: BTreeSet<Uuid>,
    /// The alignment that put each body where it is.
    by: BTreeMap<Body, Uuid>,
    /// The alignments that the picture cannot show, because the two stand on each other the other way round
    /// already or come from one scan.
    circles: BTreeSet<Uuid>,
    /// The scans that were fitted or compared, by what each began with.
    put: BTreeMap<Uuid, Put>,
}

#[derive(Debug, Clone, PartialEq)]
struct Put {
    /// All that it stands on, one on the other.
    onto: BTreeSet<Uuid>,
    /// When that was done last.
    at: usize,
}

impl Moves {
    /// The places of a frame.
    pub fn of_frame(frame: &DisplayFrame) -> Self {
        Self::of(&frame.fields, &frame.fits, &frame.made)
    }

    /// The places for the fields that are shown, the alignments in the order of the project, and what was made.
    pub fn of(fields: &[MappedField], fits: &[Fit], made: &[Made]) -> Self {
        let mut out = Self {
            of: BTreeMap::new(),
            from: beginnings(made),
            coloured: fields.iter().map(|f| f.element).collect(),
            used: BTreeMap::new(),
            targets: BTreeSet::new(),
            by: BTreeMap::new(),
            circles: BTreeSet::new(),
            put: BTreeMap::new(),
        };
        let mut onto = Onto::default();
        // Colours belong to the place in which they were computed. Of two parts that were put onto each other the
        // newer comparison or alignment says which stands still.
        let mut places: Vec<_> = Vec::new();
        // When each scan was put somewhere last.
        let mut when: BTreeMap<Uuid, usize> = BTreeMap::new();
        let mut used: BTreeMap<Uuid, usize> = BTreeMap::new();
        let mut now = |start: Uuid, id: Uuid, at: usize| {
            for last in [when.entry(start).or_insert(at), used.entry(id).or_insert(at)] {
                *last = at.max(*last);
            }
        };
        for field in fields.iter() {
            let made = made.iter().rfind(|m| m.element == field.field);
            let against = made.and_then(|m| m.from.get(1));
            let fit = made.and_then(|m| m.alignment.as_ref()).and_then(|a| Uuid::parse(&a.id).ok());
            let place = against.zip(field.placed).map(|(target, pose)| (out.body(target), pose));
            out.targets.extend(against);
            now(out.start(&field.element), field.element, field.at);
            places.push(((true, field.at), Body::Coloured(field.element), place, fit, false));
            places.push(((false, field.at), Body::From(out.start(&field.element)), place, fit, false));
        }
        for fit in fits.iter().filter(|f| f.is_usable()) {
            if let (Some(measured), Some(target), Some(pose)) = (&fit.measured, &fit.reference, fit.pose) {
                let place = Some((out.body(target), pose));
                out.targets.insert(*target);
                now(out.start(measured), *measured, fit.at);
                places.push(((false, fit.at), Body::From(out.start(measured)), place, Some(fit.id), true));
            }
        }
        // The newest first, and of what is as new the last.
        places.sort_by_key(|(order, ..)| *order);
        for (_, body, place, fit, is_fit) in places.into_iter().rev() {
            let is_new = !onto.0.contains_key(&body);
            if onto.put(body, place) {
                out.circles.extend(fit.filter(|_| is_fit));
            } else if let (true, Some(fit)) = (is_new, fit) {
                out.by.insert(body, fit);
            }
        }
        out.of = onto.places();
        let begin = |body: &Body| match body {
            Body::Coloured(id) => out.start(id),
            Body::From(id) => *id,
        };
        let mut put = BTreeMap::new();
        for (start, at) in when {
            let mut on = BTreeSet::new();
            let mut body = Body::From(start);
            while let Some((next, _)) = onto.0.get(&body).copied().flatten() {
                on.insert(begin(&next));
                body = next;
            }
            put.insert(start, Put { onto: on, at });
        }
        (out.put, out.used) = (put, used);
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

    /// The alignment that put an element where it is drawn; none where nothing moved it, or no alignment is known.
    pub fn placed_by(&self, id: &Uuid) -> Option<&Uuid> {
        self.by.get(&self.body(id))
    }

    /// A place of the picture in the frame of the file of an element; none where the movement has no way back.
    pub fn in_file(&self, id: &Uuid, at: Point) -> Option<Point> {
        self.pose(id).map_or(Some(at), |pose| pose.inverse().ok()?.apply_point(&at).ok())
    }
    /// The other way.
    pub fn in_picture(&self, id: &Uuid, at: Point) -> Point {
        self.pose(id).map_or(at, |pose| place(pose, at))
    }

    /// Whether something was fitted, compared or taken back between the two.
    pub fn differs(&self, before: &Self) -> bool {
        (&self.of, &self.coloured, &self.used) != (&before.of, &before.coloured, &before.used)
    }

    /// Of some elements the one that was worked on last.
    pub fn newest<'a>(&self, ids: impl IntoIterator<Item = &'a Uuid>) -> Option<&'a Uuid> {
        ids.into_iter().max_by_key(|id| self.age(id))
    }
    fn age(&self, id: &Uuid) -> (Option<usize>, Option<usize>, Uuid) {
        (self.put.get(&self.start(id)).map(|p| p.at), self.used.get(id).copied(), *id)
    }

    /// The elements that would lie in another scan of the same place or cover its colours, each with the one it
    /// makes room for: where the surface of a scan is there again in those that were fitted or compared later,
    /// only these are shown. `scene` has all of them in their places, and only what it has counts. Those of
    /// `first` come before all others; `facings` are the normals of the clouds as they were measured.
    /// `inverted` are those of [`Moves::inside_out`].
    pub fn aside(
        &self,
        scene: &Scene,
        facings: &Facings,
        first: &[Uuid],
        inverted: &BTreeSet<Uuid>,
    ) -> BTreeMap<Uuid, Uuid> {
        let shapes = Shapes::of(scene, self.placed_facings(facings), inverted.clone());
        let mut in_turn: Vec<&Uuid> = shapes.ids().collect();
        let place = |id: &Uuid| first.iter().position(|f| f == id).unwrap_or(first.len());
        in_turn.sort_by_key(|id| (place(id), std::cmp::Reverse(self.age(id))));
        let (mut shown, mut out): (Vec<&Uuid>, _) = (Vec::new(), BTreeMap::new());
        for id in in_turn {
            let others: Vec<&Uuid> = shown.iter().copied().filter(|other| self.makes_room(id, other)).collect();
            let all_there = shapes.on(id, &others).filter(|(part, _)| *part >= ALL).map(|(_, other)| other);
            // Colours that cannot be seen are worth less than what would lie in them.
            let covers = || {
                let coloured = others.iter().filter(|other| self.coloured.contains(other));
                let least = if self.coloured.contains(id) { ALL } else { MOST };
                coloured.copied().find(|other| shapes.on(other, &[id]).is_some_and(|(part, _)| part >= least))
            };
            match all_there.or_else(covers) {
                Some(other) => {
                    out.insert(*id, *other);
                }
                None => shown.push(id),
            }
        }
        out
    }

    /// The normals of the clouds in the frame of the picture.
    fn placed_facings(&self, facings: &Facings) -> Facings {
        let turned = |(id, all): (&Uuid, &Vec<Point>)| {
            let to = |n: &Point| self.pose(id).map_or(*n, |pose| turn(pose, [0.; 3], *n));
            (*id, all.iter().map(to).collect())
        };
        facings.iter().map(turned).collect()
    }

    /// The scans of a scene that lie on what they were put onto with the wrong side out, as a file has them whose
    /// triangles are written the other way round.
    pub fn inside_out(&self, scene: &Scene, facings: &Facings) -> BTreeSet<Uuid> {
        let shapes = Shapes::of(scene, self.placed_facings(facings), BTreeSet::new());
        let is_target = |id: &Uuid, target: &Uuid| {
            let onto = self.put.get(&self.start(id)).map(|put| &put.onto);
            self.targets.contains(target) && onto.is_some_and(|all| all.contains(&self.start(target)))
        };
        let is_inverted = |id: &&Uuid| {
            let mut targets = shapes.ids().filter(|target| is_target(id, target));
            targets.any(|target| shapes.is_inside_out(id, target))
        };
        shapes.ids().filter(is_inverted).copied().collect()
    }

    /// Whether one is left out where another one shows the same surface.
    fn makes_room(&self, id: &Uuid, other: &Uuid) -> bool {
        // Nothing is drawn into colours.
        if self.coloured.contains(other) {
            return true;
        }
        let (own, others, has_colours) = (self.start(id), self.start(other), self.coloured.contains(id));
        if own == others {
            return has_colours && self.used.contains_key(other);
        }
        let (Some(old), Some(new)) = (self.put.get(&own), self.put.get(&others)) else { return false };
        // What a scan was put onto is seen with it, unless it has colours that the scan would cover.
        let is_target = new.onto.contains(&own) && self.targets.contains(id) && !has_colours;
        (!old.onto.is_empty() || has_colours) && !new.onto.is_empty() && !is_target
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

/// What makes room for what, kept while nothing has moved: to find it out takes long for many scans.
#[derive(Debug, Default)]
pub struct Rooms {
    /// The question that was answered last, and its answer.
    of: Option<(Moves, Vec<Uuid>, Vec<Shape>)>,
    out: BTreeMap<Uuid, Uuid>,
    /// What the inverted scans were found for, and all that were found: a target can be hidden since.
    seen: Option<(Moves, Vec<Shape>)>,
    inverted: BTreeSet<Uuid>,
}
/// An element of a scene, by what tells one state of it from another.
type Shape = (Uuid, usize, Option<Point>, Option<Point>);

fn shapes(scene: &Scene) -> Vec<Shape> {
    let meshes = scene.meshes.iter().map(|m| {
        let end = |v: Option<&fid_view::draw::Vertex>| v.map(|v| v.position);
        (m.entity, m.triangles.len(), end(m.vertices.first()), end(m.vertices.last()))
    });
    let clouds = scene.points.iter().map(|(id, all)| {
        let end = |p: Option<&Sprite>| p.map(|p| p.position);
        (*id, all.len(), end(all.first()), end(all.last()))
    });
    meshes.chain(clouds).collect()
}

impl Rooms {
    /// Whether a scan was found to be inside out. It stays so: another one is made of it.
    pub fn is_inside_out(&self, id: &Uuid) -> bool {
        self.inverted.contains(id)
    }

    /// Looks for scans that are inside out, in a scene that has their targets too ([`Moves::inside_out`]), and gives
    /// those that were not known before.
    pub fn look_inside(&mut self, moves: &Moves, scene: &Scene, facings: &Facings) -> Vec<Uuid> {
        let shapes = shapes(scene);
        if self.seen.as_ref().is_some_and(|(of, was)| (of, was) == (moves, &shapes)) {
            return Vec::new();
        }
        let found = moves.inside_out(scene, facings);
        self.seen = Some((moves.clone(), shapes));
        let new: Vec<Uuid> = found.difference(&self.inverted).copied().collect();
        if !new.is_empty() {
            self.of = None;
        }
        self.inverted.extend(found);
        new
    }

    /// The same as [`Moves::aside`].
    pub fn aside(&mut self, moves: &Moves, scene: &Scene, facings: &Facings, first: &[Uuid]) -> BTreeMap<Uuid, Uuid> {
        let shapes = shapes(scene);
        let same = |(of, by, was): &(Moves, Vec<Uuid>, Vec<Shape>)| (of, by.as_slice(), was) == (moves, first, &shapes);
        if !self.of.as_ref().is_some_and(same) {
            self.out = moves.aside(scene, facings, first, &self.inverted);
            self.of = Some((moves.clone(), first.into(), shapes));
        }
        self.out.clone()
    }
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
