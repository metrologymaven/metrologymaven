//! Cache-line-aligned 4-wide SoA bounding volume hierarchy ([`Bvh4`]).
//!
//! Built deterministically from a pinned binary [`PrimitiveBvh`] by collapsing two binary levels
//! into each 64-byte-aligned 4-wide [`Bvh4Node`]. Every query uses the exact pinned `GEO.INDEX.BVH`
//! conservative box, sphere, ray and lower-bound arithmetic so every result is bit-identical to
//! [`PrimitiveBvh`] while cutting traversal depth in half and enabling auto-vectorized 4-lane AABB
//! evaluation plus coherent 4-ray packet traversal ([`Bvh4::ray_packet_4`]).
//!
//! Pure Rust, `f64` metres, zero `unsafe`, zero threads; kernel layer, KNP-1 compliant.

use core::ops::ControlFlow;

use fid_geo_types::{Aabb, FrameRef};

use crate::bvh::{
    box_hits, bytes_of, check_point, check_value, dist2, gap, lower_bound, push_grow, ray_hits, ray_hits_bounds,
    reserve, BvhError, NearestBox, PrimitiveBvh, QueryField, Ray, ROUNDOFF_MARGIN, UNDERFLOW_MARGIN,
};

const STACK4: usize = 128;

/// One 4-wide SoA node aligned to a 64-byte cache line.
///
/// Unused lanes (`lane >= len as usize`) hold finite `0.0` bounds so fixed-length 4-lane loops
/// remain branchless and NaN-free for LLVM auto-vectorization.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C, align(64))]
pub struct Bvh4Node {
    /// Minimum X coordinate of each child lane.
    pub lo_x: [f64; 4],
    /// Maximum X coordinate of each child lane.
    pub hi_x: [f64; 4],
    /// Minimum Y coordinate of each child lane.
    pub lo_y: [f64; 4],
    /// Maximum Y coordinate of each child lane.
    pub hi_y: [f64; 4],
    /// Minimum Z coordinate of each child lane.
    pub lo_z: [f64; 4],
    /// Maximum Z coordinate of each child lane.
    pub hi_z: [f64; 4],
    /// Child `Bvh4Node` index (when `count[lane] == 0`) or first `prim_order` index (when leaf).
    pub child: [u32; 4],
    /// Triangle count for leaf lanes (`> 0`), or `0` for internal child / unused lanes.
    pub count: [u16; 4],
    /// Active child lane count (`1..=4`).
    pub len: u8,
}

impl Bvh4Node {
    const EMPTY: Self = Self {
        lo_x: [0.0; 4],
        hi_x: [0.0; 4],
        lo_y: [0.0; 4],
        hi_y: [0.0; 4],
        lo_z: [0.0; 4],
        hi_z: [0.0; 4],
        child: [0; 4],
        count: [0; 4],
        len: 0,
    };

    /// Evaluates the pinned squared distance lower bound for all 4 child lanes in lockstep.
    #[inline]
    fn child_lower_bounds(&self, p: &[f64; 3]) -> [f64; 4] {
        let mut lbs = [0.0_f64; 4];
        let (px, py, pz) = (p[0], p[1], p[2]);
        for k in 0..4 {
            let gx = gap(px, self.lo_x[k], self.hi_x[k]);
            let gy = gap(py, self.lo_y[k], self.hi_y[k]);
            let gz = gap(pz, self.lo_z[k], self.hi_z[k]);
            let d2 = (gx * gx + gy * gy) + gz * gz;
            lbs[k] = lower_bound(d2);
        }
        lbs
    }

    /// Evaluates the exact AABB overlap predicate across all 4 child lanes in lockstep.
    #[inline]
    fn child_box_hits(&self, qmin: &[f64; 3], qmax: &[f64; 3]) -> [bool; 4] {
        let mut hits = [false; 4];
        for k in 0..4 {
            hits[k] = self.lo_x[k] <= qmax[0]
                && qmin[0] <= self.hi_x[k]
                && self.lo_y[k] <= qmax[1]
                && qmin[1] <= self.hi_y[k]
                && self.lo_z[k] <= qmax[2]
                && qmin[2] <= self.hi_z[k];
        }
        hits
    }

    /// Evaluates the pinned conservative sphere-vs-AABB predicate across all 4 child lanes.
    #[inline]
    fn child_sphere_hits(&self, c: &[f64; 3], thresh: f64) -> [bool; 4] {
        let mut hits = [false; 4];
        let (cx, cy, cz) = (c[0], c[1], c[2]);
        for k in 0..4 {
            let gx = gap(cx, self.lo_x[k], self.hi_x[k]);
            let gy = gap(cy, self.lo_y[k], self.hi_y[k]);
            let gz = gap(cz, self.lo_z[k], self.hi_z[k]);
            hits[k] = ((gx * gx + gy * gy) + gz * gz) <= thresh;
        }
        hits
    }

    #[inline]
    fn lane_bounds(&self, k: usize) -> ([f64; 3], [f64; 3]) {
        ([self.lo_x[k], self.lo_y[k], self.lo_z[k]], [self.hi_x[k], self.hi_y[k], self.hi_z[k]])
    }
}

/// Cache-line-aligned 4-wide SoA BVH derived deterministically from a [`PrimitiveBvh`].
#[derive(Debug, Clone, PartialEq)]
pub struct Bvh4 {
    frame: FrameRef,
    root_bounds: Aabb,
    nodes: Vec<Bvh4Node>,
    prim_order: Vec<u32>,
    prim_ids: Vec<u64>,
    boxes: Vec<Aabb>,
}

impl Bvh4 {
    /// Collapses a binary [`PrimitiveBvh`] into a deterministic 4-wide SoA [`Bvh4`].
    pub fn from_bvh(bvh: &PrimitiveBvh) -> Result<Self, BvhError> {
        let bin_nodes = bvh.nodes();
        let root = bin_nodes.first().ok_or(BvhError::Inconsistent)?;
        let root_bounds = root.aabb();

        let mut prim_order: Vec<u32> = Vec::new();
        reserve(&mut prim_order, bvh.prim_order().len())?;
        prim_order.extend_from_slice(bvh.prim_order());

        let mut prim_ids: Vec<u64> = Vec::new();
        reserve(&mut prim_ids, bvh.prim_ids().len())?;
        prim_ids.extend_from_slice(bvh.prim_ids());

        let mut boxes: Vec<Aabb> = Vec::new();
        reserve(&mut boxes, bvh.triangle_boxes().len())?;
        boxes.extend_from_slice(bvh.triangle_boxes());

        let mut nodes: Vec<Bvh4Node> = Vec::new();
        if root.is_leaf() {
            let mut n4 = Bvh4Node::EMPTY;
            let (lo, hi) = (root_bounds.min(), root_bounds.max());
            n4.lo_x[0] = lo[0];
            n4.hi_x[0] = hi[0];
            n4.lo_y[0] = lo[1];
            n4.hi_y[0] = hi[1];
            n4.lo_z[0] = lo[2];
            n4.hi_z[0] = hi[2];
            n4.child[0] = root.left_or_first();
            n4.count[0] = root.count();
            n4.len = 1;
            reserve(&mut nodes, 1)?;
            nodes.push(n4);
            return Ok(Self { frame: bvh.frame(), root_bounds, nodes, prim_order, prim_ids, boxes });
        }

        // BFS collapse: each entry in `queue` is a binary internal node index that owns a slot
        // in `nodes` at the same index.
        let est_nodes = bin_nodes.len().div_ceil(2);
        let mut queue: Vec<u32> = Vec::new();
        reserve(&mut queue, est_nodes)?;
        reserve(&mut nodes, est_nodes)?;
        queue.push(0);
        nodes.push(Bvh4Node::EMPTY);

        let mut head = 0usize;
        while let Some(&bin_idx) = queue.get(head) {
            let bin_node = bin_nodes.get(bin_idx as usize).ok_or(BvhError::Inconsistent)?;
            let l_idx = bin_node.left_or_first();
            let r_idx = l_idx.wrapping_add(1);

            // Expand binary children one level where internal to collect 2..=4 wide lanes.
            let mut lanes = [0u32; 4];
            let mut lane_count = 0usize;
            for c_idx in [l_idx, r_idx] {
                let child = bin_nodes.get(c_idx as usize).ok_or(BvhError::Inconsistent)?;
                if child.is_leaf() {
                    lanes[lane_count] = c_idx;
                    lane_count += 1;
                } else {
                    let gl = child.left_or_first();
                    let gr = gl.wrapping_add(1);
                    lanes[lane_count] = gl;
                    lanes[lane_count + 1] = gr;
                    lane_count += 2;
                }
            }

            let mut wide = Bvh4Node::EMPTY;
            wide.len = lane_count as u8;
            for (k, &lane_bin_idx) in lanes.iter().take(lane_count).enumerate() {
                let lane_node = bin_nodes.get(lane_bin_idx as usize).ok_or(BvhError::Inconsistent)?;
                let aabb = lane_node.aabb();
                let (lo, hi) = (aabb.min(), aabb.max());
                wide.lo_x[k] = lo[0];
                wide.hi_x[k] = hi[0];
                wide.lo_y[k] = lo[1];
                wide.hi_y[k] = hi[1];
                wide.lo_z[k] = lo[2];
                wide.hi_z[k] = hi[2];
                if lane_node.is_leaf() {
                    wide.child[k] = lane_node.left_or_first();
                    wide.count[k] = lane_node.count();
                } else {
                    let next_slot = u32::try_from(queue.len()).map_err(|_| BvhError::Inconsistent)?;
                    push_grow(&mut queue, lane_bin_idx)?;
                    push_grow(&mut nodes, Bvh4Node::EMPTY)?;
                    wide.child[k] = next_slot;
                    wide.count[k] = 0;
                }
            }
            let slot = nodes.get_mut(head).ok_or(BvhError::Inconsistent)?;
            *slot = wide;
            head += 1;
        }

        Ok(Self { frame: bvh.frame(), root_bounds, nodes, prim_order, prim_ids, boxes })
    }

    /// The coordinate frame of this hierarchy.
    #[inline]
    pub fn frame(&self) -> FrameRef {
        self.frame
    }

    /// The number of indexed triangles.
    #[inline]
    pub fn triangle_count(&self) -> u64 {
        u64::try_from(self.boxes.len()).unwrap_or(u64::MAX)
    }

    /// The bounding box of all indexed triangles.
    #[inline]
    pub fn bounds(&self) -> Aabb {
        self.root_bounds
    }

    /// The 4-wide SoA nodes in breadth-first order (node 0 is the root).
    #[inline]
    pub fn nodes(&self) -> &[Bvh4Node] {
        &self.nodes
    }

    /// The bounding box of every triangle, indexed by triangle index.
    #[inline]
    pub fn triangle_boxes(&self) -> &[Aabb] {
        &self.boxes
    }

    /// The payload ID of triangle `t`.
    #[inline]
    pub fn payload(&self, t: u64) -> Option<u64> {
        usize::try_from(t).ok().and_then(|i| self.prim_ids.get(i).copied())
    }

    /// Heap and inline memory held by this [`Bvh4`] in bytes.
    pub fn memory_bytes(&self) -> u64 {
        bytes_of::<Self>(1)
            .saturating_add(bytes_of::<Bvh4Node>(self.nodes.capacity()))
            .saturating_add(bytes_of::<u32>(self.prim_order.capacity()))
            .saturating_add(bytes_of::<u64>(self.prim_ids.capacity()))
            .saturating_add(bytes_of::<Aabb>(self.boxes.capacity()))
    }

    /// Visits leaves whose box lower bound `lb <= *bound` using a zero-allocation stack
    /// near-child-first 4-wide DFS (`lb > *bound` strict, so ties are never pruned).
    pub fn nearest_visit<F>(&self, p: [f64; 3], initial_bound_sq: f64, visitor: F) -> Result<(), BvhError>
    where
        F: FnMut(&[u32], &mut f64) -> ControlFlow<()>,
    {
        check_point(&p, QueryField::Point)?;
        if initial_bound_sq.is_nan() {
            return Err(BvhError::NonFiniteQuery { field: QueryField::Radius });
        }
        if initial_bound_sq < 0.0 {
            return Err(BvhError::NegativeRadius);
        }
        self.nearest_visit_unchecked(&p, initial_bound_sq, visitor)
    }

    fn nearest_visit_unchecked<F>(&self, p: &[f64; 3], mut bound_sq: f64, mut visitor: F) -> Result<(), BvhError>
    where
        F: FnMut(&[u32], &mut f64) -> ControlFlow<()>,
    {
        if lower_bound(dist2(p, &self.root_bounds)) > bound_sq {
            return Ok(());
        }
        if self.nodes.is_empty() {
            return Err(BvhError::Inconsistent);
        }

        // Stack entries encode either an internal `Bvh4Node` (`count == 0`) or a deferred leaf
        // (`count > 0`, `idx` = first offset into `prim_order`).
        let mut stack: [(u32, u16, f64); STACK4] = [(0, 0, 0.0); STACK4];
        let mut sp = 0usize;
        let mut cur_idx = 0u32;
        let mut cur_count = 0u16;

        loop {
            if cur_count > 0 {
                let s = cur_idx as usize;
                let tris = self.prim_order.get(s..s + usize::from(cur_count)).ok_or(BvhError::Inconsistent)?;
                if visitor(tris, &mut bound_sq).is_break() {
                    return Ok(());
                }
            } else {
                let node = self.nodes.get(cur_idx as usize).ok_or(BvhError::Inconsistent)?;
                let lbs = node.child_lower_bounds(p);
                let len = usize::from(node.len);

                // Collect active non-pruned children and sort ascending by lower bound (<= 4 items).
                let mut active: [(u32, u16, f64); 4] = [(0, 0, 0.0); 4];
                let mut n_act = 0usize;
                for k in 0..len {
                    let lb = lbs[k];
                    if lb <= bound_sq {
                        active[n_act] = (node.child[k], node.count[k], lb);
                        n_act += 1;
                    }
                }
                if n_act > 0 {
                    // Insertion sort on <= 4 elements (ascending `lb`).
                    for i in 1..n_act {
                        let key = active[i];
                        let mut j = i;
                        while j > 0 && key.2 < active[j - 1].2 {
                            active[j] = active[j - 1];
                            j -= 1;
                        }
                        active[j] = key;
                    }
                    // Push farther children onto stack (farthest first), descend directly into nearest.
                    for item in active[1..n_act].iter().rev() {
                        let slot = stack.get_mut(sp).ok_or(BvhError::Inconsistent)?;
                        *slot = *item;
                        sp += 1;
                    }
                    cur_idx = active[0].0;
                    cur_count = active[0].1;
                    continue;
                }
            }

            loop {
                if sp == 0 {
                    return Ok(());
                }
                sp -= 1;
                let (idx, cnt, lb) = *stack.get(sp).ok_or(BvhError::Inconsistent)?;
                if lb <= bound_sq {
                    cur_idx = idx;
                    cur_count = cnt;
                    break;
                }
            }
        }
    }

    /// The triangle whose box is nearest to `p` by the pinned squared box distance, ties
    /// broken by the smallest triangle index. Bit-identical to [`PrimitiveBvh::nearest_box`].
    pub fn nearest_box(&self, p: [f64; 3]) -> Result<NearestBox, BvhError> {
        check_point(&p, QueryField::Point)?;
        let mut best: Option<NearestBox> = None;
        let mut fail: Option<BvhError> = None;
        self.nearest_visit_unchecked(&p, f64::INFINITY, |tris, bound| {
            for &t in tris {
                let Some(bx) = self.boxes.get(t as usize) else {
                    fail = Some(BvhError::Inconsistent);
                    return ControlFlow::Break(());
                };
                let d2 = dist2(&p, bx);
                let t64 = u64::from(t);
                let better = match best {
                    None => true,
                    Some(b) => d2 < b.distance_sq || (d2 == b.distance_sq && t64 < b.triangle),
                };
                if better {
                    best = Some(NearestBox { triangle: t64, distance_sq: d2 });
                    if d2 < *bound {
                        *bound = d2;
                    }
                }
            }
            ControlFlow::Continue(())
        })?;
        if let Some(e) = fail {
            return Err(e);
        }
        best.ok_or(BvhError::Inconsistent)
    }

    /// Every triangle whose box meets `[min, max]`, ascending. Bit-identical to
    /// [`PrimitiveBvh::box_query`].
    pub fn box_query(&self, min: [f64; 3], max: [f64; 3]) -> Result<Vec<u64>, BvhError> {
        check_point(&min, QueryField::BoxMin)?;
        check_point(&max, QueryField::BoxMax)?;
        for axis in 0..3 {
            if min[axis] > max[axis] {
                return Err(BvhError::InvertedQueryBox { axis: axis as u8 });
            }
        }
        if !box_hits(&self.root_bounds, &min, &max) {
            return Ok(Vec::new());
        }
        self.collect_wide(|n| n.child_box_hits(&min, &max), |b| box_hits(b, &min, &max))
    }

    /// [`Bvh4::box_query`] taking a GEO.TYPES [`Aabb`].
    pub fn aabb(&self, b: &Aabb) -> Result<Vec<u64>, BvhError> {
        self.box_query(b.min(), b.max())
    }

    /// Every triangle whose box passes the conservative sphere test, ascending. Bit-identical to
    /// [`PrimitiveBvh::sphere`].
    pub fn sphere(&self, c: [f64; 3], r: f64) -> Result<Vec<u64>, BvhError> {
        check_point(&c, QueryField::Point)?;
        check_value(r, QueryField::Radius)?;
        if r < 0.0 {
            return Err(BvhError::NegativeRadius);
        }
        let thresh = (r * r) * (1.0 + ROUNDOFF_MARGIN) + UNDERFLOW_MARGIN;
        if dist2(&c, &self.root_bounds) > thresh {
            return Ok(Vec::new());
        }
        self.collect_wide(|n| n.child_sphere_hits(&c, thresh), |b| dist2(&c, b) <= thresh)
    }

    /// Every triangle whose box passes the conservative ray test, ascending. Bit-identical to
    /// [`PrimitiveBvh::ray`].
    pub fn ray(&self, o: [f64; 3], d: [f64; 3], t_min: f64, t_max: f64) -> Result<Vec<u64>, BvhError> {
        let ray = validate_ray(o, d, t_min, t_max)?;
        if !ray_hits(&self.root_bounds, &ray) {
            return Ok(Vec::new());
        }
        self.collect_wide(
            |n| {
                let mut hits = [false; 4];
                for (k, hit) in hits.iter_mut().enumerate().take(usize::from(n.len)) {
                    let (lo, hi) = n.lane_bounds(k);
                    *hit = ray_hits_bounds(&lo, &hi, &ray);
                }
                hits
            },
            |b| ray_hits(b, &ray),
        )
    }

    /// Coherent 4-ray packet traversal sharing one 4-wide tree descent across an active ray
    /// bitmask. Each output vector `out[r]` is bit-identical to
    /// `self.ray(origins[r], dirs[r], t_min[r], t_max[r])`.
    pub fn ray_packet_4(
        &self,
        origins: [[f64; 3]; 4],
        dirs: [[f64; 3]; 4],
        t_min: [f64; 4],
        t_max: [f64; 4],
    ) -> Result<[Vec<u64>; 4], BvhError> {
        let rays = [
            validate_ray(origins[0], dirs[0], t_min[0], t_max[0])?,
            validate_ray(origins[1], dirs[1], t_min[1], t_max[1])?,
            validate_ray(origins[2], dirs[2], t_min[2], t_max[2])?,
            validate_ray(origins[3], dirs[3], t_min[3], t_max[3])?,
        ];
        let mut out: [Vec<u64>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        let mut root_mask = 0u8;
        for (r, ray) in rays.iter().enumerate() {
            if ray_hits(&self.root_bounds, ray) {
                root_mask |= 1u8 << r;
            }
        }
        if root_mask == 0 {
            return Ok(out);
        }
        if self.nodes.is_empty() {
            return Err(BvhError::Inconsistent);
        }

        let mut stack: [(u32, u8); STACK4] = [(0, 0); STACK4];
        let mut sp = 0usize;
        let mut cur = 0u32;
        let mut cur_mask = root_mask;

        loop {
            let node = self.nodes.get(cur as usize).ok_or(BvhError::Inconsistent)?;
            let len = usize::from(node.len);
            let mut next_internal: [(u32, u8); 4] = [(0, 0); 4];
            let mut n_int = 0usize;

            for k in 0..len {
                let (lo, hi) = node.lane_bounds(k);
                let mut child_mask = 0u8;
                let mut m = cur_mask;
                while m != 0 {
                    let r = m.trailing_zeros() as usize;
                    m &= m - 1;
                    if ray_hits_bounds(&lo, &hi, &rays[r]) {
                        child_mask |= 1u8 << r;
                    }
                }
                if child_mask == 0 {
                    continue;
                }
                let cnt = node.count[k];
                if cnt > 0 {
                    let s = node.child[k] as usize;
                    let tris = self.prim_order.get(s..s + usize::from(cnt)).ok_or(BvhError::Inconsistent)?;
                    for &t in tris {
                        let b = self.boxes.get(t as usize).ok_or(BvhError::Inconsistent)?;
                        let mut lm = child_mask;
                        while lm != 0 {
                            let r = lm.trailing_zeros() as usize;
                            lm &= lm - 1;
                            if ray_hits(b, &rays[r]) {
                                push_grow(&mut out[r], u64::from(t))?;
                            }
                        }
                    }
                } else {
                    next_internal[n_int] = (node.child[k], child_mask);
                    n_int += 1;
                }
            }

            if n_int > 0 {
                for item in next_internal[1..n_int].iter().rev() {
                    let slot = stack.get_mut(sp).ok_or(BvhError::Inconsistent)?;
                    *slot = *item;
                    sp += 1;
                }
                cur = next_internal[0].0;
                cur_mask = next_internal[0].1;
                continue;
            }
            if sp == 0 {
                break;
            }
            sp -= 1;
            let popped = *stack.get(sp).ok_or(BvhError::Inconsistent)?;
            cur = popped.0;
            cur_mask = popped.1;
        }

        for v in &mut out {
            v.sort_unstable();
        }
        Ok(out)
    }

    fn collect_wide(
        &self,
        test_node: impl Fn(&Bvh4Node) -> [bool; 4],
        test_tri: impl Fn(&Aabb) -> bool,
    ) -> Result<Vec<u64>, BvhError> {
        if self.nodes.is_empty() {
            return Err(BvhError::Inconsistent);
        }
        let mut out: Vec<u64> = Vec::new();
        let mut stack = [0u32; STACK4];
        let mut sp = 0usize;
        let mut cur = 0u32;

        loop {
            let node = self.nodes.get(cur as usize).ok_or(BvhError::Inconsistent)?;
            let hits = test_node(node);
            let len = usize::from(node.len);
            let mut next_internal = [0u32; 4];
            let mut n_int = 0usize;

            for (k, &hit) in hits.iter().enumerate().take(len) {
                if !hit {
                    continue;
                }
                let cnt = node.count[k];
                if cnt > 0 {
                    let s = node.child[k] as usize;
                    let tris = self.prim_order.get(s..s + usize::from(cnt)).ok_or(BvhError::Inconsistent)?;
                    for &t in tris {
                        let b = self.boxes.get(t as usize).ok_or(BvhError::Inconsistent)?;
                        if test_tri(b) {
                            push_grow(&mut out, u64::from(t))?;
                        }
                    }
                } else {
                    next_internal[n_int] = node.child[k];
                    n_int += 1;
                }
            }

            if n_int > 0 {
                for &child in next_internal[1..n_int].iter().rev() {
                    let slot = stack.get_mut(sp).ok_or(BvhError::Inconsistent)?;
                    *slot = child;
                    sp += 1;
                }
                cur = next_internal[0];
                continue;
            }
            if sp == 0 {
                break;
            }
            sp -= 1;
            cur = *stack.get(sp).ok_or(BvhError::Inconsistent)?;
        }

        out.sort_unstable();
        Ok(out)
    }
}

fn validate_ray(o: [f64; 3], d: [f64; 3], t_min: f64, t_max: f64) -> Result<Ray, BvhError> {
    check_point(&o, QueryField::Origin)?;
    check_point(&d, QueryField::Direction)?;
    check_value(t_min, QueryField::TMin)?;
    check_value(t_max, QueryField::TMax)?;
    if d[0] == 0.0 && d[1] == 0.0 && d[2] == 0.0 {
        return Err(BvhError::ZeroDirection);
    }
    if t_min > t_max {
        return Err(BvhError::InvertedRange);
    }
    Ok(Ray { o, d, t_min, t_max })
}
