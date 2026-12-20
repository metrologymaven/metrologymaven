//! Deterministic display hierarchy. The full precision input cloud remains
//! owned by GEO. The cut contains no overlapping ancestor/descendant pairs.
use fid_view_state::state::{Projection, ViewState};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, BinaryHeap},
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
    nodes: BTreeMap<Id, Node>,
    indices: BTreeMap<Id, Vec<u32>>,
    total: u64,
}
impl ChunkHierarchy for InMemoryHierarchy {
    fn root(&self) -> Id {
        1
    }
    fn node(&self, id: Id) -> Option<&Node> {
        self.nodes.get(&id)
    }
    fn total(&self) -> u64 {
        self.total
    }
}

pub(crate) fn diagonal([a, b]: Bounds) -> f64 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt()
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
        let mut tree = Self { nodes: BTreeMap::new(), indices: BTreeMap::new(), total: points.len() as u64 };
        tree.partition(1, points, (0..points.len() as u32).collect(), bounds, depth, sample);
        Ok(tree)
    }
    fn partition(&mut self, id: Id, p: &[[f64; 3]], ids: Vec<u32>, bounds: Bounds, depth: u8, sample: usize) {
        let mut node = Node { bounds, error_m: 0., children: vec![], points: ids.len() as u64, resident: true };
        if depth == 0 || ids.len() <= sample {
            self.indices.insert(id, ids);
        } else {
            node.error_m = diagonal(bounds);
            node.points = sample as u64;
            // Equal strides in original input order, without replacement.
            let selected = (0..sample).map(|i| ids[((i as u64 * ids.len() as u64) / sample as u64) as usize]).collect();
            self.indices.insert(id, selected);
            let mid = child_bounds(bounds, 0)[1];
            let mut groups: [Vec<u32>; 8] = Default::default();
            for index in ids {
                let xyz = p[index as usize];
                let code = (0..3).fold(0, |code, k| code | (usize::from(xyz[k] >= mid[k]) << k));
                groups[code].push(index);
            }
            for (code, group) in groups.into_iter().enumerate().filter(|(_, g)| !g.is_empty()) {
                let next = (id << 3) | code as u64;
                node.children.push(next);
                self.partition(next, p, group, child_bounds(bounds, code), depth - 1, sample);
            }
        }
        self.nodes.insert(id, node);
    }
    pub fn ids(&self) -> impl Iterator<Item = Id> + '_ {
        self.nodes.keys().copied()
    }
    pub fn set_resident(&mut self, id: Id, resident: bool) -> Result<(), Error> {
        self.nodes.get_mut(&id).ok_or(Error::InvalidHierarchy)?.resident = resident;
        Ok(())
    }
    pub fn indices(&self, id: Id) -> Option<&[u32]> {
        self.indices.get(&id).map(Vec::as_slice)
    }
}
#[derive(Debug, Clone, Copy)]
struct Candidate {
    pixels: f64,
    id: Id,
}
impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Candidate {}
impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> Ordering {
        self.pixels.total_cmp(&other.pixels).then_with(|| other.id.cmp(&self.id))
    }
}
fn score(node: &Node, view: &ViewState) -> f64 {
    let scale = match view.camera.projection {
        Projection::Ortho { height_m } => height_m,
        Projection::Perspective { fov_y_rad } => {
            let [lo, hi] = node.bounds;
            let eye = view.camera.eye_m;
            let distance = (0..3).map(|k| (lo[k] - eye[k]).max(eye[k] - hi[k]).max(0.).powi(2)).sum::<f64>().sqrt();
            2. * (0.5 * fov_y_rad).tan() * distance.max(view.camera.near_m)
        }
    };
    node.error_m * f64::from(view.viewport.height_px) / scale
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
    let mut displayed = node.points;
    let mut draw = BTreeSet::from([root]);
    let mut request = vec![];
    let mut seen = BTreeSet::from([root]);
    let mut heap = BinaryHeap::from([Candidate { pixels: score(node, view), id: root }]);
    while let Some(Candidate { id, pixels }) = heap.pop() {
        if !pixels.is_finite() || pixels < 0. {
            return Err(Error::InvalidHierarchy);
        }
        if pixels <= 1. {
            break;
        }
        let current = tree.node(id).ok_or(Error::InvalidHierarchy)?;
        if current.children.is_empty() {
            continue;
        }
        let mut count = displayed.checked_sub(current.points).ok_or(Error::InvalidHierarchy)?;
        let mut ready = true;
        let mut children = vec![];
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
            continue;
        }
        if !ready {
            request.extend(children.iter().filter(|(_, n)| !n.resident).map(|(id, _)| *id));
            continue;
        }
        if !draw.remove(&id) {
            return Err(Error::InvalidHierarchy);
        }
        displayed = count;
        for (child, n) in children {
            draw.insert(child);
            if !n.children.is_empty() {
                heap.push(Candidate { pixels: score(n, view), id: child });
            }
        }
    }
    Ok(Cut { draw: draw.into_iter().collect(), request, stats: LodStats { displayed, total: tree.total(), budget } })
}
