//! Deterministic display hierarchy. The full precision input cloud remains
//! owned by GEO. The cut contains no overlapping ancestor/descendant pairs.
use fid_view_state::state::{Projection, ViewState};
use std::{
    cmp::Ordering,
    collections::{BTreeSet, BinaryHeap},
};

pub const POINT_BUDGET: &str = "viz.render.point_budget";
pub const DEFAULT_POINT_BUDGET: u64 = 5_000_000;
pub type Id = u64;
pub type Bounds = [[f64; 3]; 2];

#[derive(Debug, Clone)]
pub struct Node {
    pub bounds: Bounds,
    pub error_m: f64,
    pub points: u64,
    pub children: Vec<Id>,
    pub resident: bool,
}
pub trait ChunkHierarchy {
    fn root(&self) -> Id;
    fn node(&self, id: Id) -> Option<&Node>;
    fn total(&self) -> u64;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidInput,
    MissingRoot,
    BudgetTooSmall,
    InvalidHierarchy,
}

#[derive(Debug)]
pub struct InMemoryHierarchy {
    ids: Vec<Id>,
    nodes: Vec<Node>,
    index_ranges: Vec<(usize, usize)>,
    index_pool: Vec<u32>,
    total: u64,
}
impl ChunkHierarchy for InMemoryHierarchy {
    fn root(&self) -> Id {
        1
    }
    fn node(&self, id: Id) -> Option<&Node> {
        let idx = self.ids.binary_search(&id).ok()?;
        self.nodes.get(idx)
    }
    fn total(&self) -> u64 {
        self.total
    }
}

pub(crate) fn diagonal([a, b]: Bounds) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}
pub(crate) fn child_bounds(mut bounds: Bounds, code: usize) -> Bounds {
    for k in 0..3 {
        let mid = bounds[0][k] * 0.5 + bounds[1][k] * 0.5;
        bounds[1 - ((code >> k) & 1)][k] = mid;
    }
    bounds
}

impl InMemoryHierarchy {
    pub fn build(points: &[[f64; 3]], depth: u8, sample: usize) -> Result<Self, Error> {
        if depth > 20 || sample == 0 || points.is_empty() || points.len() > u32::MAX as usize {
            return Err(Error::InvalidInput);
        }
        let mut bounds = [points[0]; 2];
        for p in points {
            for (i, &x) in p.iter().enumerate() {
                if !x.is_finite() {
                    return Err(Error::InvalidInput);
                }
                bounds[0][i] = bounds[0][i].min(x);
                bounds[1][i] = bounds[1][i].max(x);
            }
        }
        if !diagonal(bounds).is_finite() {
            return Err(Error::InvalidInput);
        }
        let mut raw = Vec::new();
        let mut index_pool = Vec::with_capacity(points.len().saturating_add(points.len() / 4));
        Self::partition(
            &mut raw,
            &mut index_pool,
            1,
            points,
            (0..points.len() as u32).collect(),
            bounds,
            depth,
            sample,
        );
        raw.sort_unstable_by_key(|e| e.0);
        let n = raw.len();
        let mut ids = Vec::with_capacity(n);
        let mut nodes = Vec::with_capacity(n);
        let mut index_ranges = Vec::with_capacity(n);
        for (id, node, range) in raw {
            ids.push(id);
            nodes.push(node);
            index_ranges.push(range);
        }
        Ok(Self { ids, nodes, index_ranges, index_pool, total: points.len() as u64 })
    }
    #[allow(clippy::too_many_arguments)]
    fn partition(
        raw: &mut Vec<(Id, Node, (usize, usize))>,
        index_pool: &mut Vec<u32>,
        id: Id,
        p: &[[f64; 3]],
        ids: Vec<u32>,
        bounds: Bounds,
        depth: u8,
        sample: usize,
    ) {
        let mut node = Node { bounds, error_m: 0., children: vec![], points: ids.len() as u64, resident: true };
        let start = index_pool.len();
        if depth == 0 || ids.len() <= sample {
            index_pool.extend_from_slice(&ids);
            let end = index_pool.len();
            raw.push((id, node, (start, end)));
            return;
        }
        node.error_m = diagonal(bounds);
        node.points = sample as u64;
        // Equal strides in original input order, without replacement.
        index_pool.reserve(sample);
        let len_u64 = ids.len() as u64;
        let sample_u64 = sample as u64;
        for i in 0..sample {
            index_pool.push(ids[((i as u64 * len_u64) / sample_u64) as usize]);
        }
        let end = index_pool.len();
        let mid = [
            bounds[0][0] * 0.5 + bounds[1][0] * 0.5,
            bounds[0][1] * 0.5 + bounds[1][1] * 0.5,
            bounds[0][2] * 0.5 + bounds[1][2] * 0.5,
        ];
        let cap = if ids.len() >= 128 { ids.len() / 8 + 16 } else { 0 };
        let mut groups: [Vec<u32>; 8] = std::array::from_fn(|_| Vec::with_capacity(cap));
        for index in ids {
            let xyz = p[index as usize];
            let code = usize::from(xyz[0] >= mid[0])
                | (usize::from(xyz[1] >= mid[1]) << 1)
                | (usize::from(xyz[2] >= mid[2]) << 2);
            groups[code].push(index);
        }
        for (code, group) in groups.into_iter().enumerate() {
            if group.is_empty() {
                continue;
            }
            let next = (id << 3) | code as u64;
            node.children.push(next);
            Self::partition(raw, index_pool, next, p, group, child_bounds(bounds, code), depth - 1, sample);
        }
        raw.push((id, node, (start, end)));
    }
    pub fn ids(&self) -> impl Iterator<Item = Id> + '_ {
        self.ids.iter().copied()
    }
    pub fn set_resident(&mut self, id: Id, resident: bool) -> Result<(), Error> {
        let idx = self.ids.binary_search(&id).map_err(|_| Error::InvalidHierarchy)?;
        self.nodes[idx].resident = resident;
        Ok(())
    }
    pub fn indices(&self, id: Id) -> Option<&[u32]> {
        let idx = self.ids.binary_search(&id).ok()?;
        let (start, end) = self.index_ranges[idx];
        self.index_pool.get(start..end)
    }
}
#[derive(Clone, Copy)]
struct Candidate<'a> {
    pixels: f64,
    id: Id,
    node: &'a Node,
}
impl PartialEq for Candidate<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Candidate<'_> {}
impl PartialOrd for Candidate<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Candidate<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.pixels.total_cmp(&other.pixels).then_with(|| other.id.cmp(&self.id))
    }
}

enum Scorer {
    Ortho { height_px: f64, height_m: f64 },
    Perspective { height_px: f64, two_tan_half_fov: f64, eye: [f64; 3], near_m: f64 },
}
impl Scorer {
    fn new(view: &ViewState) -> Self {
        let height_px = f64::from(view.viewport.height_px);
        match view.camera.projection {
            Projection::Ortho { height_m } => Self::Ortho { height_px, height_m },
            Projection::Perspective { fov_y_rad } => Self::Perspective {
                height_px,
                two_tan_half_fov: 2. * (0.5 * fov_y_rad).tan(),
                eye: view.camera.eye_m,
                near_m: view.camera.near_m,
            },
        }
    }
    #[inline]
    fn score(&self, node: &Node) -> f64 {
        match *self {
            Self::Ortho { height_px, height_m } => node.error_m * height_px / height_m,
            Self::Perspective { height_px, two_tan_half_fov, eye, near_m } => {
                let [lo, hi] = node.bounds;
                let dx = (lo[0] - eye[0]).max(eye[0] - hi[0]).max(0.);
                let dy = (lo[1] - eye[1]).max(eye[1] - hi[1]).max(0.);
                let dz = (lo[2] - eye[2]).max(eye[2] - hi[2]).max(0.);
                let distance = (dx * dx + dy * dy + dz * dz).sqrt();
                let scale = two_tan_half_fov * distance.max(near_m);
                node.error_m * height_px / scale
            }
        }
    }
}

/// Fast O(1) bitset for compact IDs (`< 262_144`, at most 32 KiB) with an
/// exact `BTreeSet` overflow for deep octree codes.
struct SeenSet {
    bits: Vec<u64>,
    overflow: BTreeSet<Id>,
}
impl SeenSet {
    const BIT_LIMIT: u64 = 262_144;
    fn new(root: Id) -> Self {
        let mut s = Self { bits: Vec::new(), overflow: BTreeSet::new() };
        let _ = s.insert(root);
        s
    }
    #[inline]
    fn insert(&mut self, id: Id) -> bool {
        if id < Self::BIT_LIMIT {
            let word = (id >> 6) as usize;
            let mask = 1u64 << (id & 63);
            if word >= self.bits.len() {
                self.bits.resize(word + 1, 0);
            }
            let slot = &mut self.bits[word];
            if (*slot & mask) != 0 {
                return false;
            }
            *slot |= mask;
            true
        } else {
            self.overflow.insert(id)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LodStats {
    pub displayed: u64,
    pub total: u64,
    pub budget: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cut {
    pub draw: Vec<Id>,
    pub request: Vec<Id>,
    pub stats: LodStats,
}

/// Refine only when *all* children fit and are resident. Retaining the
/// parent on a miss avoids holes as well as parent/child double drawing.
pub fn traverse(tree: &impl ChunkHierarchy, view: &ViewState, budget: u64) -> Result<Cut, Error> {
    view.validate().map_err(|_| Error::InvalidInput)?;
    let root = tree.root();
    let node = tree.node(root).filter(|n| n.resident).ok_or(Error::MissingRoot)?;
    if node.points > budget {
        return Err(Error::BudgetTooSmall);
    }
    let scorer = Scorer::new(view);
    let mut displayed = node.points;
    let mut draw = Vec::new();
    let mut request = Vec::new();
    let mut seen = SeenSet::new(root);
    let mut heap = BinaryHeap::from([Candidate { pixels: scorer.score(node), id: root, node }]);
    let mut children = Vec::with_capacity(8);
    while let Some(Candidate { id, pixels, node: current }) = heap.pop() {
        if !pixels.is_finite() || pixels < 0. {
            return Err(Error::InvalidHierarchy);
        }
        if pixels <= 1. {
            draw.push(id);
            draw.extend(heap.into_iter().map(|c| c.id));
            break;
        }
        if current.children.is_empty() {
            draw.push(id);
            continue;
        }
        let mut count = displayed.checked_sub(current.points).ok_or(Error::InvalidHierarchy)?;
        let mut ready = true;
        children.clear();
        for &child in &current.children {
            if !seen.insert(child) {
                return Err(Error::InvalidHierarchy);
            }
            let n = tree.node(child).ok_or(Error::InvalidHierarchy)?;
            count = count.checked_add(n.points).ok_or(Error::InvalidHierarchy)?;
            ready &= n.resident;
            children.push((child, n));
        }
        if count > budget {
            draw.push(id);
            continue;
        }
        if !ready {
            request.extend(children.iter().filter(|(_, n)| !n.resident).map(|(cid, _)| *cid));
            draw.push(id);
            continue;
        }
        displayed = count;
        for &(child, n) in &children {
            if n.children.is_empty() {
                draw.push(child);
            } else {
                heap.push(Candidate { pixels: scorer.score(n), id: child, node: n });
            }
        }
    }
    draw.sort_unstable();
    Ok(Cut { draw, request, stats: LodStats { displayed, total: tree.total(), budget } })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use fid_view_state::state::default_view_state;
    use std::collections::BTreeMap;

    struct MapTree {
        root: Id,
        nodes: BTreeMap<Id, Node>,
    }
    impl ChunkHierarchy for MapTree {
        fn root(&self) -> Id {
            self.root
        }
        fn node(&self, id: Id) -> Option<&Node> {
            self.nodes.get(&id)
        }
        fn total(&self) -> u64 {
            100
        }
    }

    #[test]
    fn traverse_rejects_cycles_across_bitset_and_overflow_id_ranges() {
        let view = default_view_state(800, 600);
        for (root, child) in
            [(1u64, 2u64), (1u64, SeenSet::BIT_LIMIT + 7), (SeenSet::BIT_LIMIT + 1, SeenSet::BIT_LIMIT + 9)]
        {
            let mut nodes = BTreeMap::new();
            nodes.insert(
                root,
                Node {
                    bounds: [[0.0; 3], [1.0; 3]],
                    error_m: 1.0,
                    points: 1,
                    children: vec![child, child],
                    resident: true,
                },
            );
            nodes.insert(
                child,
                Node { bounds: [[0.0; 3], [0.5; 3]], error_m: 0.5, points: 1, children: vec![], resident: true },
            );
            let tree = MapTree { root, nodes };
            assert_eq!(traverse(&tree, &view, 100), Err(Error::InvalidHierarchy));
        }
    }
}
