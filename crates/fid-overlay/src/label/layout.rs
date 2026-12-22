//! Where the boxes of labels go (spec node `VIZ.OVERLAY.LABEL.LAYOUT`).
//!
//! Greedy: the label that matters most chooses first, among places that depend on nothing but itself. So a
//! label is hidden only when every place it could take is taken by a pinned one or by one that matters at
//! least as much. All arithmetic is plain f64 in a fixed order, so the result is the same on every machine.
use fid_uuid::Uuid;

/// How much a label matters (REQ-VIZ.OVERLAY.LABEL.LAYOUT-002), first to last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rank {
    Nonconforms,
    Indeterminate,
    NotDecidable,
    Conforms,
    NoDecision,
}

/// A rectangle in pixels from the top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
impl Rect {
    pub fn overlaps(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
    pub fn inside(&self, o: &Rect) -> bool {
        self.x >= o.x && self.y >= o.y && self.x + self.w <= o.x + o.w && self.y + self.h <= o.y + o.h
    }
    fn holds(&self, [x, y]: [f64; 2]) -> bool {
        x > self.x && x < self.x + self.w && y > self.y && y < self.y + self.h
    }
    /// With `by` pixels more on every side.
    pub fn grown(&self, by: f64) -> Rect {
        Rect { x: self.x - by, y: self.y - by, w: self.w + 2. * by, h: self.h + 2. * by }
    }
    /// The point of the box that is nearest to `p`, where its leader line ends.
    pub fn nearest(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        [x.max(self.x).min(self.x + self.w), y.max(self.y).min(self.y + self.h)]
    }
}

/// A label that wants a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Item {
    pub id: Uuid,
    pub rank: Rank,
    /// Where its point is in the picture. It has to be in the free area, or the label is hidden.
    pub anchor: [f64; 2],
    pub size: [f64; 2],
    /// Where a person put it. It stays there, whatever it covers.
    pub pinned: Option<[f64; 2]>,
}

/// The picture: the area that boxes may take, and what is in the way already.
#[derive(Debug, Clone, PartialEq)]
pub struct Space {
    pub free: Rect,
    pub taken: Vec<Rect>,
    /// What the picture is about. Boxes stand beside it as long as there is room.
    pub part: Option<Rect>,
    /// Pixels between a point and the nearest box, and the step to those further away.
    pub gap: f64,
}

/// Sixteen directions, from the right round by the top. Constants, so that no sine is computed.
const DIRECTIONS: [[f64; 2]; 16] = {
    const A: f64 = 0.923_879_532_511_286_7;
    const B: f64 = 0.382_683_432_365_089_8;
    const C: f64 = std::f64::consts::FRAC_1_SQRT_2;
    [
        [1., 0.],
        [A, -B],
        [C, -C],
        [B, -A],
        [0., -1.],
        [-B, -A],
        [-C, -C],
        [-A, -B],
        [-1., 0.],
        [-A, B],
        [-C, C],
        [-B, A],
        [0., 1.],
        [B, A],
        [C, C],
        [A, B],
    ]
};
const RINGS: usize = 14;
/// Places above and below the height of the point, in a column beside the part.
const ROWS: i32 = 24;
const COLUMNS: u32 = 3;
/// More labels than this are not sorted out: the picture is full of lines anyway.
const SORTED: usize = 60;

/// The places that `item` can take, best first: in a column beside the part, on the side of its point and at
/// its height, then on the other side, then around the point itself, away from the middle of the picture. They
/// do not depend on other labels.
pub fn candidates(item: &Item, space: &Space) -> impl Iterator<Item = Rect> {
    let ([x, y], [w, h], gap, free) = (item.anchor, item.size, space.gap, space.free);
    let out = [x - (free.x + free.w / 2.), y - (free.y + free.h / 2.)];
    let mut order = DIRECTIONS;
    // Stable, so equal directions keep the order of the table.
    order.sort_by(|a, b| {
        let along = |d: &[f64; 2]| d[0] * out[0] + d[1] * out[1];
        along(b).total_cmp(&along(a))
    });
    let beside = space.part.into_iter().flat_map(move |part| {
        let to_left = x < part.x + part.w / 2.;
        // The column next to the part on both sides, then the ones behind.
        let columns = (0..COLUMNS).flat_map(move |j| {
            let off = gap + f64::from(j) * (w + gap);
            let (left, right) = (part.x - off - w, part.x + part.w + off);
            if to_left {
                [left, right]
            } else {
                [right, left]
            }
        });
        // 0, 1 below, 1 above, 2 below, ...
        let rows = (0..2 * ROWS + 1).map(|i| if i % 2 == 0 { -i / 2 } else { i / 2 + 1 });
        let step = (h + gap) / 2.;
        columns.flat_map(move |x| rows.clone().map(move |k| (x, k))).map(move |(x, k)| Rect {
            x,
            y: y - h / 2. + f64::from(k) * step,
            w,
            h,
        })
    });
    let around = (0..RINGS).flat_map(move |ring| {
        let far = gap * (1. + 1.5 * ring as f64);
        order.map(|[dx, dy]| Rect { x: x + dx * (far + w / 2.) - w / 2., y: y + dy * (far + h / 2.) - h / 2., w, h })
    });
    beside.chain(around)
}

/// Whether the line from `a` to `b` passes through the inside of `r` (Liang and Barsky).
fn passes(a: [f64; 2], b: [f64; 2], r: &Rect) -> bool {
    let (mut from, mut to) = (0f64, 1f64);
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    for (p, q) in [(-dx, a[0] - r.x), (dx, r.x + r.w - a[0]), (-dy, a[1] - r.y), (dy, r.y + r.h - a[1])] {
        if p == 0. {
            if q <= 0. {
                return false;
            }
        } else if p < 0. {
            from = from.max(q / p);
        } else {
            to = to.min(q / p);
        }
    }
    from < to
}
fn cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let side = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    side(a, b, c) * side(a, b, d) < 0. && side(c, d, a) * side(c, d, b) < 0.
}

/// A place for each item, in the order given; `None` is hidden. No two boxes that are not pinned overlap, and
/// none of them overlaps a pinned one or what is taken.
pub fn place(items: &[Item], space: &Space) -> Vec<Option<Rect>> {
    let mut out: Vec<Option<Rect>> =
        items.iter().map(|i| i.pinned.map(|[x, y]| Rect { x, y, w: i.size[0], h: i.size[1] })).collect();
    let mut boxes = space.taken.clone();
    let mut leaders = Vec::new();
    for (item, at) in items.iter().zip(&out) {
        if let Some(at) = at {
            boxes.push(*at);
            leaders.push((item.anchor, at.nearest(item.anchor)));
        }
    }
    let mut order: Vec<usize> =
        (0..items.len()).filter(|i| items.get(*i).is_some_and(|i| i.pinned.is_none())).collect();
    // The place of the point only decides between labels of one ID, so that the order given never does.
    order.sort_by(|i, j| match (items.get(*i), items.get(*j)) {
        (Some(a), Some(b)) => (a.rank, a.id)
            .cmp(&(b.rank, b.id))
            .then(a.anchor[0].total_cmp(&b.anchor[0]))
            .then(a.anchor[1].total_cmp(&b.anchor[1])),
        _ => std::cmp::Ordering::Equal,
    });
    for index in order {
        let Some(item) = items.get(index) else { continue };
        let sound = item.anchor.iter().chain(&item.size).all(|v| v.is_finite()) && item.size.iter().all(|v| *v > 0.);
        if !sound || !space.free.holds(item.anchor) || space.taken.iter().any(|r| r.holds(item.anchor)) {
            continue;
        }
        let mut second = None;
        let mut best = None;
        for at in candidates(item, space) {
            // A hair more than the box, so that two frames do not touch.
            let around = at.grown(space.gap / 4.);
            if !at.inside(&space.free) || boxes.iter().any(|b| b.overlaps(&around)) {
                continue;
            }
            let end = at.nearest(item.anchor);
            let covers = items.iter().any(|o| o.id != item.id && around.holds(o.anchor))
                || boxes.iter().any(|b| passes(item.anchor, end, b))
                || leaders.iter().any(|(a, b)| passes(*a, *b, &at) || cross(item.anchor, end, *a, *b));
            if !covers {
                best = Some(at);
                break;
            }
            // It hides a point or crosses a line, which is better than no label.
            second = second.or(Some(at));
        }
        if let (Some(at), Some(place)) = (best.or(second), out.get_mut(index)) {
            boxes.push(at);
            leaders.push((item.anchor, at.nearest(item.anchor)));
            *place = Some(at);
        }
    }
    if items.len() <= SORTED && out.iter().all(Option::is_some) {
        untangle(items, space, &mut out);
    }
    out
}

/// Lets two boxes change places as long as that makes their lines shorter in total. Two lines that cross are
/// always longer than the ones that do not. Every hidden point, and every line that runs under the box of
/// another label and so seems to belong to it, counts as much more than any length. The sum over the whole
/// picture gets smaller with every step, so this ends.
fn untangle(items: &[Item], space: &Space, at: &mut [Option<Rect>]) {
    let much = 10. * (space.free.w + space.free.h);
    // All that depends on the boxes of `i` and `j`.
    let cost = |at: &[Option<Rect>], [(i, a), (j, b)]: [(usize, &Rect); 2]| {
        let mut sum = 0.;
        for (k, (item, at_k)) in items.iter().zip(at).enumerate() {
            let own = if k == i {
                Some(*a)
            } else if k == j {
                Some(*b)
            } else {
                *at_k
            };
            let Some(own) = own else { continue };
            let end = own.nearest(item.anchor);
            // Under or hidden by the two boxes, whoever it belongs to.
            for (n, r) in [(i, a), (j, b)] {
                if n != k {
                    let wrong = usize::from(r.holds(item.anchor)) + usize::from(passes(item.anchor, end, r));
                    sum += much * wrong as f64;
                }
            }
            if k == i || k == j {
                let [dx, dy] = [end[0] - item.anchor[0], end[1] - item.anchor[1]];
                sum += (dx * dx + dy * dy).sqrt();
                // Its own line under all the other boxes.
                let others = at.iter().enumerate().filter(|(n, _)| *n != i && *n != j).filter_map(|(_, r)| *r);
                sum += much * others.filter(|r| passes(item.anchor, end, r)).count() as f64;
            }
        }
        sum
    };
    // The place of `r` for a box of another size: the edge that looks to the part stays.
    let fitted = |r: &Rect, [w, h]: [f64; 2]| {
        let left = space.part.is_some_and(|p| r.x + r.w / 2. < p.x + p.w / 2.);
        Rect { x: if left { r.x + r.w - w } else { r.x }, y: r.y + (r.h - h) / 2., w, h }
    };
    let mut order: Vec<usize> =
        (0..items.len()).filter(|i| items.get(*i).is_some_and(|i| i.pinned.is_none())).collect();
    order.sort_by_key(|i| items.get(*i).map(|i| i.id));
    for _ in 0..SORTED {
        let mut changed = false;
        for (n, &i) in order.iter().enumerate() {
            for &j in order.iter().skip(n + 1) {
                let (Some(a), Some(b)) = (items.get(i), items.get(j)) else { continue };
                let (Some(Some(at_a)), Some(Some(at_b))) = (at.get(i).copied(), at.get(j).copied()) else { continue };
                let (new_a, new_b) = (fitted(&at_b, a.size), fitted(&at_a, b.size));
                if cost(at, [(i, &new_a), (j, &new_b)]) >= cost(at, [(i, &at_a), (j, &at_b)]) - 1e-6 {
                    continue;
                }
                let room = |r: &Rect| {
                    let around = r.grown(space.gap / 4.);
                    let others = at.iter().enumerate().filter(|(k, _)| *k != i && *k != j).filter_map(|(_, r)| *r);
                    r.inside(&space.free) && !others.chain(space.taken.iter().copied()).any(|o| o.overlaps(&around))
                };
                if room(&new_a) && room(&new_b) && !new_a.grown(space.gap / 4.).overlaps(&new_b) {
                    if let Some(place) = at.get_mut(i) {
                        *place = Some(new_a);
                    }
                    if let Some(place) = at.get_mut(j) {
                        *place = Some(new_b);
                    }
                    changed = true;
                }
            }
        }
        if !changed {
            return;
        }
    }
}
