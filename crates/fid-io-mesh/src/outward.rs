//! Which way the triangles of an imported mesh face. A deviation is positive outside of the nominal, and outside
//! is where its triangles face to: a mesh that is inside out turns the sign of every deviation. A closed mesh can
//! be asked, because it encloses something; one with a border cannot.
use fid_geo_types::Mesh;
use fid_io_reg::report::{Code, ReportBuilder};
use fid_io_reg::UntrustedText;

type V3 = [f64; 3];

/// What was found and done.
pub(crate) struct Outward {
    /// The mesh with its triangles facing outward, if some did not.
    pub(crate) turned: Option<Mesh>,
    /// Bodies that were turned, and closed shells within another body that face inwards, as hollows do.
    pub(crate) bodies: u64,
    pub(crate) hollows: u64,
    /// Edges that two triangles run along in the same direction, so that one of the two is the wrong way round.
    pub(crate) against: u64,
    /// Whether every part of the mesh is closed.
    pub(crate) closed: bool,
    /// More than two triangles meet at some edges, and which of them belong together cannot be told: bodies that
    /// touch with a whole side, for example. They are left as they are.
    pub(crate) unclear: bool,
}

/// The first vertex at the place of each, so that triangles that share no vertex by number are joined.
fn joined(mesh: &Mesh) -> Option<Vec<u32>> {
    let n = u32::try_from(mesh.vertex_count()).ok().filter(|n| *n < u32::MAX / 4)?;
    let size = (n as usize * 2).next_power_of_two().max(16);
    let mut slots = vec![u32::MAX; size];
    let mut first = Vec::with_capacity(n as usize);
    for i in 0..n {
        let bits = mesh.vertex(u64::from(i))?.map(|x| (x + 0.).to_bits());
        let mixed = bits.iter().fold(0u64, |h, b| (h ^ b).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29));
        let mut at = (mixed ^ (mixed >> 32)) as usize & (size - 1);
        first.push(loop {
            let slot = slots.get_mut(at)?;
            if *slot == u32::MAX {
                *slot = i;
                break i;
            }
            if mesh.vertex(u64::from(*slot))?.map(|x| (x + 0.).to_bits()) == bits {
                break *slot;
            }
            at = (at + 1) & (size - 1);
        });
    }
    Some(first)
}

fn root(parent: &mut [u32], mut i: u32) -> u32 {
    while let Some(&up) = parent.get(i as usize).filter(|up| **up != i) {
        let next = parent.get(up as usize).copied().unwrap_or(up);
        if let Some(p) = parent.get_mut(i as usize) {
            *p = next;
        }
        i = next;
    }
    i
}

/// One connected part of the mesh.
struct Part {
    closed: bool,
    /// Six times the enclosed volume, below zero when it is inside out.
    volume: f64,
    low: V3,
    high: V3,
}
impl Part {
    fn holds(&self, other: &Part) -> bool {
        (0..3).all(|k| self.low[k] < other.low[k] && other.high[k] < self.high[k])
    }
}
/// More parts than this are not compared with each other for lying in one another.
const MOST_PARTS: usize = 4096;

/// An edge of a triangle, kept with its lower end: its higher end, and the triangle twice, plus one when the
/// triangle runs along it from the higher end to the lower one.
type Edge = (u32, u32);

/// The edges of all triangles, in one group for each lower end and sorted within it. Gives where each group ends.
fn edges<I: Iterator<Item = (u32, [u32; 3])>>(first: &[u32], corners: impl Fn() -> I) -> Option<(Vec<Edge>, Vec<u32>)> {
    let of = |[a, b, c]: [u32; 3]| [(a, b), (b, c), (c, a)];
    // How many begin at each vertex, then where the next one of each goes.
    let mut place = vec![0u32; first.len()];
    for (x, y) in corners().flat_map(|(_, c)| of(c)) {
        *place.get_mut(x.min(y) as usize)? += 1;
    }
    let mut sum = 0u32;
    for p in &mut place {
        sum = sum.checked_add(std::mem::replace(p, sum))?;
    }
    let mut edges = vec![(0, 0); sum as usize];
    for (t, c) in corners() {
        for (x, y) in of(c) {
            let at = place.get_mut(x.min(y) as usize)?;
            *edges.get_mut(*at as usize)? = (x.max(y), 2 * t + u32::from(x > y));
            *at += 1;
        }
    }
    let mut start = 0;
    for end in &place {
        edges.get_mut(start..*end as usize)?.sort_unstable();
        start = *end as usize;
    }
    Some((edges, place))
}
/// The triangles around each edge.
fn around<'a>(edges: &'a [Edge], ends: &'a [u32]) -> impl Iterator<Item = &'a [Edge]> {
    let mut start = 0;
    ends.iter().flat_map(move |end| {
        let group = edges.get(start..*end as usize).unwrap_or_default();
        start = *end as usize;
        group.chunk_by(|x, y| x.0 == y.0)
    })
}

/// Looks at the mesh. `None` when it is too large to be looked at.
pub(crate) fn look(mesh: &Mesh) -> Option<Outward> {
    let first = joined(mesh)?;
    let count = u32::try_from(mesh.triangle_count()).ok().filter(|n| *n < u32::MAX / 6)?;
    let corner = |t: [u64; 3]| {
        let [a, b, c] = t.map(|v| first.get(v as usize).copied());
        Some([a?, b?, c?]).filter(|[a, b, c]| a != b && b != c && c != a)
    };
    let corners = || (0..count).zip(mesh.triangles()).filter_map(|(i, t)| Some((i, corner(t)?)));
    let (edges, ends) = edges(&first, corners)?;
    // Triangles belong together across an edge that only the two of them have. Bodies that touch along an edge
    // or a side stay apart.
    let mut parent: Vec<u32> = (0..count).collect();
    let mut against = 0;
    for pair in around(&edges, &ends) {
        let [(_, x), (_, y)] = pair else { continue };
        against += u64::from(x & 1 == y & 1);
        let (x, y) = (root(&mut parent, x / 2), root(&mut parent, y / 2));
        if let Some(p) = parent.get_mut(x.max(y) as usize) {
            *p = x.min(y);
        }
    }
    // The parts by the number of their first triangle.
    let mut number = vec![u32::MAX; count as usize];
    let mut parts: Vec<Part> = Vec::new();
    let origin = mesh.vertex(0).unwrap_or_default();
    for (t, i) in mesh.triangles().zip(0..count) {
        let Some(corners) = corner(t) else { continue };
        let of = number.get_mut(root(&mut parent, i) as usize)?;
        if *of == u32::MAX {
            *of = u32::try_from(parts.len()).ok()?;
            parts.push(Part { closed: true, volume: 0., low: [f64::INFINITY; 3], high: [f64::NEG_INFINITY; 3] });
        }
        let part = parts.get_mut(*of as usize)?;
        let [p, q, r] = corners.map(|v| mesh.vertex(u64::from(v)));
        let from = |p: V3| -> V3 { std::array::from_fn(|k| p[k] - origin[k]) };
        let (p, q, r) = (from(p?), from(q?), from(r?));
        part.volume += p[0] * (q[1] * r[2] - q[2] * r[1])
            + p[1] * (q[2] * r[0] - q[0] * r[2])
            + p[2] * (q[0] * r[1] - q[1] * r[0]);
        for v in [p, q, r] {
            part.low = std::array::from_fn(|k| part.low[k].min(v[k]));
            part.high = std::array::from_fn(|k| part.high[k].max(v[k]));
        }
    }
    // A part is closed when its triangles run along each edge as often one way as the other.
    let mut ways: Vec<(u32, i64)> = Vec::new();
    let mut unclear = false;
    for group in around(&edges, &ends) {
        ways.clear();
        for (_, x) in group {
            let of = *number.get(root(&mut parent, x / 2) as usize)?;
            ways.push((of, if x & 1 == 0 { 1 } else { -1 }));
        }
        // Thousands of triangles can lie on top of each other, so nothing is searched for.
        ways.sort_unstable();
        for own in ways.chunk_by(|x, y| x.0 == y.0) {
            if own.iter().map(|w| w.1).sum::<i64>() != 0 {
                unclear |= group.len() > 2;
                parts.get_mut(own.first()?.0 as usize)?.closed = false;
            }
        }
    }
    let closed = parts.iter().all(|p| p.closed);
    let around_others = if parts.len() <= MOST_PARTS { parts.as_slice() } else { &[] };
    let (mut bodies, mut hollows) = (0, 0);
    let turn: Vec<bool> = parts
        .iter()
        .map(|p| {
            // What lies within another body belongs to it: a hollow faces the other way.
            let outer = around_others.iter().filter(|o| o.closed && o.holds(p));
            let outer = outer.max_by(|a, b| a.volume.abs().total_cmp(&b.volume.abs()));
            let turn = p.closed && outer.unwrap_or(p).volume < 0.;
            bodies += u64::from(turn && outer.is_none());
            hollows += u64::from(p.closed && outer.is_some_and(|o| (o.volume < 0.) != (p.volume < 0.)));
            turn
        })
        .collect();
    let mut turned = None;
    if turn.contains(&true) {
        let mut faces = Vec::with_capacity(mesh.triangle_count() as usize);
        for (t, i) in mesh.triangles().zip(0..count) {
            let of = number.get(root(&mut parent, i) as usize)?;
            let [a, b, c] = t;
            faces.push(if turn.get(*of as usize) == Some(&true) { [a, c, b] } else { t });
        }
        turned = Some(Mesh::new(mesh.frame(), mesh.vertices().clone(), mesh.vertex_attrs().clone(), faces).ok()?);
    }
    Some(Outward { turned, bodies, hollows, against, closed, unclear })
}

/// Says in the report what was found. Gives the mesh with what was inside out turned round, if anything was, and
/// whether the mesh is closed.
pub(crate) fn outward(mesh: &Mesh, report: &mut ReportBuilder) -> (Option<Mesh>, bool) {
    let mut say = |code: &str, words: String| {
        if let Ok(code) = Code::new(code) {
            report.warn(&code, None, &UntrustedText::new(&words));
        }
    };
    let Some(found) = look(mesh) else {
        say("facing_not_checked", "the mesh is too large to see whether its triangles face outward".into());
        return (None, true);
    };
    if found.turned.is_some() {
        say(
            "mesh_turned",
            format!(
                "{} closed bodies of the file were inside out: their triangles face into the material. They were \
                 turned round, so that a deviation has the right sign. Look at the sign of the first comparison",
                found.bodies
            ),
        );
    }
    if found.hollows > 0 {
        say(
            "hollows_in_mesh",
            format!(
                "{} closed shells lie within the box around a larger body and face the other way: they count as \
                 hollows in it. If one is a part of its own, it is inside out",
                found.hollows
            ),
        );
    }
    if found.against > 0 {
        say(
            "triangles_against_each_other",
            format!(
                "at {} edges the two triangles face opposite ways, so nobody can say which side is outside. A \
                 comparison with this mesh as the nominal can find no value at all. Repair it in the program that \
                 made it; `mesh check-defects` names the places",
                found.against
            ),
        );
    }
    if found.unclear {
        say(
            "facing_not_checked",
            "more than two triangles meet at some edges, as where bodies touch with a whole side. Whether those \
             bodies face outward was not checked. Look at the sign of the first comparison"
                .into(),
        );
    }
    (found.turned, found.closed)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use fid_geo_types::FrameRef;

    /// A cube from `low` to `high` whose triangles share no vertex by number, as in an STL file.
    fn cube(low: f64, high: f64, inside_out: bool) -> Vec<[V3; 3]> {
        let at = |k: usize| [k & 1, k >> 1 & 1, k >> 2].map(|bit| if bit == 1 { high } else { low });
        let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [1, 3, 7, 5], [3, 2, 6, 7], [2, 0, 4, 6]];
        let faces = sides.iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]);
        faces.map(|[a, b, c]| if inside_out { [a, c, b] } else { [a, b, c] }.map(at)).collect()
    }
    fn mesh(all: &[Vec<[V3; 3]>]) -> Mesh {
        let points: Vec<V3> = all.iter().flatten().flatten().copied().collect();
        let faces: Vec<[u64; 3]> = (0..points.len() as u64 / 3).map(|t| [3 * t, 3 * t + 1, 3 * t + 2]).collect();
        Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &faces).unwrap()
    }
    /// Bodies turned, hollows, edges against each other, closed; and the same again of what was made of it.
    fn of(all: &[Vec<[V3; 3]>]) -> ([u64; 3], bool) {
        let m = mesh(all);
        let found = look(&m).unwrap();
        if let Some(turned) = &found.turned {
            let again = look(turned).unwrap();
            assert!(!found.unclear && again.turned.is_none() && again.hollows == found.hollows && again.closed);
        }
        ([found.bodies, found.hollows, found.against], found.closed)
    }

    #[test]
    fn a_body_that_is_inside_out_is_turned_and_a_hollow_is_not() {
        assert_eq!(of(&[cube(0., 1., false)]), ([0, 0, 0], true));
        assert_eq!(of(&[cube(0., 1., true)]), ([1, 0, 0], true));
        // Two bodies that touch along an edge or at a corner: each for itself.
        let beside = |x: [f64; 3], inside_out| -> Vec<[V3; 3]> {
            let moved = |p: V3| std::array::from_fn(|k| p[k] + x[k]);
            cube(0., 1., inside_out).into_iter().map(|t| t.map(moved)).collect()
        };
        for x in [[1., 1., 0.], [1., 1., 1.]] {
            assert_eq!(of(&[cube(0., 1., false), beside(x, false)]), ([0, 0, 0], true), "{x:?}");
            assert_eq!(of(&[cube(0., 1., false), beside(x, true)]), ([1, 0, 0], true), "{x:?}");
            assert_eq!(of(&[cube(0., 1., true), beside(x, true)]), ([2, 0, 0], true), "{x:?}");
        }
        // With a whole side it cannot be told, and it is said.
        for inside_out in [false, true] {
            let found = look(&mesh(&[cube(0., 1., false), beside([1., 0., 0.], inside_out)])).unwrap();
            assert!(found.unclear && found.turned.is_none());
        }
        // One of two bodies.
        assert_eq!(of(&[cube(0., 1., false), cube(2., 3., true)]), ([1, 0, 0], true));
        // A hollow, and the same body inside out as a whole.
        assert_eq!(of(&[cube(0., 3., false), cube(1., 2., true)]), ([0, 1, 0], true));
        assert_eq!(of(&[cube(0., 3., true), cube(1., 2., false)]), ([1, 1, 0], true));
    }

    #[test]
    fn what_is_open_or_contradicts_itself_is_left_as_it_is() {
        let mut open = cube(0., 1., true);
        open.truncate(10);
        assert_eq!(of(&[open]), ([0, 0, 0], false));
        let mut one = cube(0., 1., false);
        one[3].swap(1, 2);
        assert_eq!(of(&[one]), ([0, 0, 3], false));
    }

    #[test]
    fn one_triangle_very_often_takes_no_time() {
        let one = [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.]];
        let start = std::time::Instant::now();
        let found = look(&mesh(&[vec![one; 300_000]])).unwrap();
        assert!(found.unclear && !found.closed && found.turned.is_none());
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    /// Seconds for a large closed mesh whose triangles share no vertex by number.
    #[test]
    #[ignore = "a measurement"]
    fn how_long_a_large_mesh_takes() {
        let n = 2240;
        let at = |i: usize, j: usize| {
            let (u, v) =
                (i as f64 / n as f64 * std::f64::consts::TAU, (j % n) as f64 / n as f64 * std::f64::consts::TAU);
            let (u, r) = (if i == n { 0. } else { u }, 3. + v.cos());
            [r * u.cos(), r * u.sin(), v.sin()]
        };
        let cells = (0..n).flat_map(|i| (0..n).map(move |j| (i, j)));
        let ring: Vec<[V3; 3]> = cells
            .flat_map(|(i, j)| {
                let [a, b, c, d] = [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)];
                [[a, c, b], [a, d, c]]
            })
            .collect();
        let m = mesh(&[ring]);
        let start = std::time::Instant::now();
        let found = look(&m).unwrap();
        println!("{} triangles, {:?}, turned {}", m.triangle_count(), start.elapsed(), found.bodies);
        assert!(found.closed && found.bodies == 1);
    }
}
