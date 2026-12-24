//! Deterministic Delaunay triangulations, convex hull, and Voronoi duals (`KRN.MZ.VOR`).
//!
//! All data structures use flat `Vec`s indexed by `u32` (no `HashMap`/`HashSet`), exact-sign
//! predicates from [`super::pred`], `fid_num::f` for square roots/hypot/total order, bounded
//! loops with zero recursion, zero `unsafe`, and zero panics (KNP-1).

use crate::contract::FitError;
use crate::vor::pred::{incircle, orient2d, orient2d_value};
use fid_num::f;

const NONE: u32 = u32::MAX;
/// Symbolic point-at-infinity vertex for `delaunay_nearest` (eliminates finite `2^60`
/// super-triangle cancellation and prevents losing hull triangles at extreme circumradii).
const INF: u32 = u32::MAX - 1;

/// A vertex of a Voronoi diagram (circumcenter of a Delaunay triangle).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoronoiVertex {
    pub x: f64,
    pub y: f64,
    /// Original point indices of the three defining sites.
    pub sites: [usize; 3],
}

/// Geometry of a Voronoi edge (finite segment or unbounded ray).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VoronoiEdgeKind {
    /// Finite segment connecting `vertices[start]` and `vertices[end]`.
    Segment { start: usize, end: usize },
    /// Unbounded ray starting at `vertices[start]` in unit direction `dir`.
    Ray { start: usize, dir: [f64; 2] },
}

/// An edge of a Voronoi diagram bisecting two input sites.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoronoiEdge {
    /// Original point indices of the two sites bisected by this edge.
    pub sites: [usize; 2],
    pub kind: VoronoiEdgeKind,
}

/// Dual Voronoi diagram (nearest-point or farthest-point).
#[derive(Debug, Clone, PartialEq)]
pub struct VoronoiDiagram {
    pub vertices: Vec<VoronoiVertex>,
    pub edges: Vec<VoronoiEdge>,
}

/// One triangle in an indexed adjacency mesh (`adj[k]` lies across edge `(v[k], v[(k+1)%3])`).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Tri {
    pub v: [u32; 3],
    pub adj: [u32; 3],
    pub alive: bool,
}

impl Tri {
    #[inline]
    fn new(a: u32, b: u32, c: u32) -> Self {
        Tri { v: [a, b, c], adj: [NONE, NONE, NONE], alive: true }
    }

    #[inline]
    fn is_inf(&self) -> bool {
        self.v[0] == INF || self.v[1] == INF || self.v[2] == INF
    }
}

/// Andrew's monotone chain strict convex hull on points already sorted lexicographically by
/// `(x, y)` using exact `orient2d`. Returns CCW indices into `pts`.
pub(crate) fn monotone_hull(pts: &[[f64; 2]]) -> Result<Vec<u32>, FitError> {
    let n = pts.len();
    if n < 3 {
        return Err(FitError::TooFewPoints { n, need: 3 });
    }
    let mut lower: Vec<u32> = Vec::with_capacity(n);
    for (i, &p) in pts.iter().enumerate() {
        while lower.len() >= 2 {
            let a = pts[lower[lower.len() - 2] as usize];
            let b = pts[lower[lower.len() - 1] as usize];
            if orient2d(a, b, p) <= 0 {
                lower.pop();
            } else {
                break;
            }
        }
        lower.push(i as u32);
    }
    let mut upper: Vec<u32> = Vec::with_capacity(n);
    for (i, &p) in pts.iter().enumerate().rev() {
        while upper.len() >= 2 {
            let a = pts[upper[upper.len() - 2] as usize];
            let b = pts[upper[upper.len() - 1] as usize];
            if orient2d(a, b, p) <= 0 {
                upper.pop();
            } else {
                break;
            }
        }
        upper.push(i as u32);
    }
    lower.pop();
    upper.pop();
    lower.extend_from_slice(&upper);
    if lower.len() < 3 {
        return Err(FitError::Collinear { n, rank: 1, cond: f64::INFINITY });
    }
    Ok(lower)
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[inline]
fn dilate16(v: u16) -> u32 {
    let mut x = v as u32;
    x = (x | (x << 8)) & 0x00FF_00FF;
    x = (x | (x << 4)) & 0x0F0F_0F0F;
    x = (x | (x << 2)) & 0x3333_3333;
    (x | (x << 1)) & 0x5555_5555
}

#[inline]
fn quantize16(v: f64, lo: f64, inv_span: f64) -> u16 {
    let t = (v - lo) * inv_span;
    if t.is_nan() || t <= 0.0 {
        0
    } else if t >= 65535.0 {
        65535
    } else {
        t as u16
    }
}

/// Exact zero-rounding check whether distinct collinear point `p` lies strictly on open segment `(a, b)`.
#[inline]
fn strictly_between(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> bool {
    if a[0] != b[0] {
        (a[0] < p[0] && p[0] < b[0]) || (b[0] < p[0] && p[0] < a[0])
    } else {
        (a[1] < p[1] && p[1] < b[1]) || (b[1] < p[1] && p[1] < a[1])
    }
}

/// Exact Bowyer-Watson conflict test on the closed 2-sphere (finite + symbolic `INF` triangles).
#[inline]
fn tri_in_cavity(t: &Tri, pts: &[[f64; 2]], p: [f64; 2]) -> bool {
    let [v0, v1, v2] = t.v;
    if v0 != INF && v1 != INF && v2 != INF {
        return incircle(pts[v0 as usize], pts[v1 as usize], pts[v2 as usize], p) > 0;
    }
    let (u, v) = if v0 == INF {
        (v1, v2)
    } else if v1 == INF {
        (v2, v0)
    } else {
        (v0, v1)
    };
    let pu = pts[u as usize];
    let pv = pts[v as usize];
    let o = orient2d(pu, pv, p);
    if o > 0 {
        true
    } else if o < 0 {
        false
    } else {
        strictly_between(pu, pv, p)
    }
}

/// Deterministic incremental Bowyer-Watson Delaunay triangulation on deduplicated,
/// lexicographically sorted points `pts` scaled near `[-2, 2]^2`, using symbolic point-at-infinity
/// (`INF`), deterministic BRIO (Biased Randomized Insertion Order) with Morton Z-order spatial
/// locality, O(|cavity|) zero-alloc boundary ring walk, and cavity-slot reuse.
pub(crate) fn delaunay_nearest(pts: &[[f64; 2]]) -> Result<Vec<Tri>, FitError> {
    let n = pts.len();
    if n < 3 {
        return Err(FitError::TooFewPoints { n, need: 3 });
    }

    // 1. Pick strictly non-collinear seed triangle (i0, i1, i2) deterministically.
    // `pts` is lex-sorted by (x, y), so 0 and n-1 are maximally separated extreme vertices.
    let mut i0: u32 = 0;
    let mut i1: u32 = (n - 1) as u32;
    let p0 = pts[i0 as usize];
    let p1 = pts[i1 as usize];
    let mut best_i2: Option<u32> = None;
    let mut best_area = -1.0_f64;
    for (i, &pi) in pts.iter().enumerate().take(n - 1).skip(1) {
        let a = orient2d_value(p0, p1, pi).abs();
        if a > best_area && orient2d(p0, p1, pi) != 0 {
            best_area = a;
            best_i2 = Some(i as u32);
        }
    }
    let Some(i2) = best_i2 else {
        return Err(FitError::Collinear { n, rank: 1, cond: f64::INFINITY });
    };
    if orient2d(pts[i0 as usize], pts[i1 as usize], pts[i2 as usize]) < 0 {
        core::mem::swap(&mut i0, &mut i1);
    }

    // 2. Build deterministic BRIO insertion order (Morton-sorted within each doubling round).
    let mut x_lo = pts[0][0];
    let mut x_hi = pts[0][0];
    let mut y_lo = pts[0][1];
    let mut y_hi = pts[0][1];
    for &[x, y] in pts.iter().skip(1) {
        if x < x_lo {
            x_lo = x;
        }
        if x > x_hi {
            x_hi = x;
        }
        if y < y_lo {
            y_lo = y;
        }
        if y > y_hi {
            y_hi = y;
        }
    }
    let span_x = x_hi - x_lo;
    let span_y = y_hi - y_lo;
    let inv_x = if span_x > 0.0 && span_x.is_finite() { 65535.0 / span_x } else { 0.0 };
    let inv_y = if span_y > 0.0 && span_y.is_finite() { 65535.0 / span_y } else { 0.0 };
    let rounds = (usize::BITS - n.leading_zeros()).saturating_sub(4);

    let mut order: Vec<(u64, u32)> = Vec::with_capacity(n - 3);
    for (idx, &[x, y]) in pts.iter().enumerate() {
        let u = idx as u32;
        if u == i0 || u == i1 || u == i2 {
            continue;
        }
        let round = if rounds == 0 {
            0u32
        } else {
            let tz = splitmix64(idx as u64 ^ 0x517C_C1B7_2722_0A95).trailing_zeros();
            rounds.saturating_sub(tz)
        };
        let qx = quantize16(x, x_lo, inv_x);
        let qy = quantize16(y, y_lo, inv_y);
        let morton = dilate16(qx) | (dilate16(qy) << 1);
        let key = ((round as u64) << 32) | (morton as u64);
        order.push((key, u));
    }
    order.sort_unstable_by_key(|&(k, u)| (k, u));

    // 3. Initialize closed 4-triangle sphere on (i0, i1, i2, INF).
    // Every triangle edge has an exact live opposite neighbor (no NONE boundaries).
    let cap = 2 * n + 4;
    let mut tris: Vec<Tri> = Vec::with_capacity(cap);
    tris.push(Tri { v: [i0, i1, i2], adj: [1, 2, 3], alive: true });
    tris.push(Tri { v: [i1, i0, INF], adj: [0, 3, 2], alive: true });
    tris.push(Tri { v: [i2, i1, INF], adj: [0, 1, 3], alive: true });
    tris.push(Tri { v: [i0, i2, INF], adj: [0, 2, 1], alive: true });

    let mut stamp: Vec<u32> = vec![0; cap];
    let mut cur_stamp: u32 = 0;
    let mut cavity: Vec<u32> = Vec::with_capacity(32);
    let mut queue: Vec<u32> = Vec::with_capacity(32);
    let mut ring: Vec<(u32, u32, u32)> = Vec::with_capacity(32);
    let mut new_ids: Vec<u32> = Vec::with_capacity(32);

    let mut last_finite_tri: u32 = 0;

    for &(_, p_idx) in &order {
        let p = pts[p_idx as usize];
        let (start, on_edge_mask) = locate_triangle_inf(&tris, pts, last_finite_tri, p)?;

        cur_stamp = cur_stamp.wrapping_add(1);
        if cur_stamp == 0 {
            stamp.fill(0);
            cur_stamp = 1;
        }
        if stamp.len() < tris.len() {
            stamp.resize(tris.len(), 0);
        }

        cavity.clear();
        queue.clear();

        stamp[start as usize] = cur_stamp;
        queue.push(start);

        // If `p` landed on an edge of a finite triangle (reported via `on_edge_mask`),
        // also seed the adjacent triangle (finite or infinite) across that edge.
        if on_edge_mask != 0 {
            let st = tris[start as usize];
            for (k, &nb) in st.adj.iter().enumerate() {
                if (on_edge_mask & (1u8 << k)) != 0 && stamp[nb as usize] != cur_stamp {
                    stamp[nb as usize] = cur_stamp;
                    queue.push(nb);
                }
            }
        }

        let mut head = 0usize;
        while head < queue.len() {
            let t_id = queue[head];
            head += 1;
            cavity.push(t_id);
            let t = tris[t_id as usize];
            for &nb in &t.adj {
                let nb_idx = nb as usize;
                if stamp[nb_idx] == cur_stamp {
                    continue;
                }
                if tri_in_cavity(&tris[nb_idx], pts, p) {
                    stamp[nb_idx] = cur_stamp;
                    queue.push(nb);
                }
            }
        }

        // Trace the CCW cavity boundary directly in O(|cavity|) with zero allocations.
        let mut start_t = NONE;
        let mut start_k = 0usize;
        'find_start: for &t_id in &cavity {
            let t = tris[t_id as usize];
            for k in 0..3 {
                if stamp[t.adj[k] as usize] != cur_stamp {
                    start_t = t_id;
                    start_k = k;
                    break 'find_start;
                }
            }
        }
        if start_t == NONE {
            return Err(FitError::Collinear { n, rank: 1, cond: f64::INFINITY });
        }

        ring.clear();
        let mut cur_t = start_t;
        let mut cur_k = start_k;
        let max_steps = cavity.len() * 3 + 1;
        for _ in 0..max_steps {
            let t = tris[cur_t as usize];
            let u = t.v[cur_k];
            let v = t.v[(cur_k + 1) % 3];
            let out_nb = t.adj[cur_k];
            ring.push((u, v, out_nb));

            let mut t_walk = cur_t;
            let mut e_walk = (cur_k + 1) % 3;
            for _ in 0..max_steps {
                let nb = tris[t_walk as usize].adj[e_walk];
                if stamp[nb as usize] != cur_stamp {
                    cur_t = t_walk;
                    cur_k = e_walk;
                    break;
                }
                let w = tris[t_walk as usize].v[(e_walk + 1) % 3];
                let nt = tris[nb as usize];
                let e_in = if nt.v[0] == w && nt.v[1] == v {
                    0
                } else if nt.v[1] == w && nt.v[2] == v {
                    1
                } else {
                    2
                };
                t_walk = nb;
                e_walk = (e_in + 1) % 3;
            }
            if cur_t == start_t && cur_k == start_k {
                break;
            }
        }

        // Fan-triangulate the cavity around `p_idx`, reusing every deleted cavity slot in-place.
        let k_ring = ring.len();
        new_ids.clear();
        for (i, &(u, v, out_nb)) in ring.iter().enumerate() {
            let tid = if i < cavity.len() {
                cavity[i]
            } else {
                let id = tris.len() as u32;
                tris.push(Tri::new(u, v, p_idx));
                id
            };
            tris[tid as usize] = Tri { v: [u, v, p_idx], adj: [out_nb, NONE, NONE], alive: true };
            new_ids.push(tid);
            if u != INF && v != INF {
                last_finite_tri = tid;
            }
        }
        // Mark any leftover cavity slots dead (normally k_ring == cavity.len() + 2, so none).
        for &dead in cavity.iter().skip(k_ring) {
            tris[dead as usize].alive = false;
        }
        if stamp.len() < tris.len() {
            stamp.resize(tris.len(), 0);
        }

        for i in 0..k_ring {
            let tid = new_ids[i];
            let next_tid = new_ids[(i + 1) % k_ring];
            let prev_tid = new_ids[(i + k_ring - 1) % k_ring];
            tris[tid as usize].adj[1] = next_tid;
            tris[tid as usize].adj[2] = prev_tid;

            let (u, v, out_nb) = ring[i];
            replace_neighbor(&mut tris[out_nb as usize], v, u, tid);
        }
    }

    // Strip infinite triangles, clear boundary links, and compact into dense finite mesh.
    for t in &mut tris {
        if t.alive && t.is_inf() {
            t.alive = false;
        }
    }
    let alive_flags: Vec<bool> = tris.iter().map(|t| t.alive).collect();
    for t in &mut tris {
        if !t.alive {
            continue;
        }
        for nb in &mut t.adj {
            if *nb != NONE && !alive_flags[*nb as usize] {
                *nb = NONE;
            }
        }
    }

    Ok(compact_mesh(&tris))
}

fn locate_triangle_inf(tris: &[Tri], pts: &[[f64; 2]], start: u32, p: [f64; 2]) -> Result<(u32, u8), FitError> {
    let mut cur = start;
    if cur as usize >= tris.len() || !tris[cur as usize].alive || tris[cur as usize].is_inf() {
        cur = tris.iter().position(|t| t.alive && !t.is_inf()).map_or(0, |i| i as u32);
    }

    let max_steps = tris.len().saturating_add(1);
    for _ in 0..max_steps {
        let t = tris[cur as usize];
        let a = pts[t.v[0] as usize];
        let b = pts[t.v[1] as usize];
        let o0 = orient2d(a, b, p);
        if o0 < 0 {
            let nb = t.adj[0];
            if tris[nb as usize].is_inf() {
                return Ok((nb, 0));
            }
            cur = nb;
            continue;
        }
        let c = pts[t.v[2] as usize];
        let o1 = orient2d(b, c, p);
        if o1 < 0 {
            let nb = t.adj[1];
            if tris[nb as usize].is_inf() {
                return Ok((nb, 0));
            }
            cur = nb;
            continue;
        }
        let o2 = orient2d(c, a, p);
        if o2 < 0 {
            let nb = t.adj[2];
            if tris[nb as usize].is_inf() {
                return Ok((nb, 0));
            }
            cur = nb;
            continue;
        }
        let mask = ((o0 == 0) as u8) | (((o1 == 0) as u8) << 1) | (((o2 == 0) as u8) << 2);
        return Ok((cur, mask));
    }

    // Deterministic fallback scan over finite triangles, then infinite hull triangles.
    for (idx, t) in tris.iter().enumerate() {
        if !t.alive || t.is_inf() {
            continue;
        }
        let a = pts[t.v[0] as usize];
        let b = pts[t.v[1] as usize];
        let c = pts[t.v[2] as usize];
        let o0 = orient2d(a, b, p);
        if o0 < 0 {
            continue;
        }
        let o1 = orient2d(b, c, p);
        if o1 < 0 {
            continue;
        }
        let o2 = orient2d(c, a, p);
        if o2 >= 0 {
            let mask = ((o0 == 0) as u8) | (((o1 == 0) as u8) << 1) | (((o2 == 0) as u8) << 2);
            return Ok((idx as u32, mask));
        }
    }
    for (idx, t) in tris.iter().enumerate() {
        if t.alive && t.is_inf() && tri_in_cavity(t, pts, p) {
            return Ok((idx as u32, 0));
        }
    }
    Err(FitError::Collinear { n: pts.len(), rank: 1, cond: f64::INFINITY })
}

/// Farthest-point Delaunay triangulation of a strictly convex CCW polygon `hull[0..h]`.
///
/// Uses Chew's (1989) deterministic reverse-deletion / forward re-insertion algorithm in expected
/// `O(h)` time with O(1) ear lookup, O(|cavity|) boundary tracing, and zero Lawson flip passes.
pub(crate) fn delaunay_farthest(pts: &[[f64; 2]], hull: &[u32]) -> Result<Vec<Tri>, FitError> {
    let h = hull.len();
    if h < 3 {
        return Err(FitError::Collinear { n: pts.len(), rank: 1, cond: f64::INFINITY });
    }
    if h == 3 {
        return Ok(vec![Tri::new(hull[0], hull[1], hull[2])]);
    }

    // Deterministic Fisher-Yates permutation of polygon indices 0..h (D0).
    let mut perm: Vec<u32> = (0..h as u32).collect();
    let mut rng = 0x243F_6A88_85A3_08D3_u64 ^ (h as u64);
    for i in (1..h).rev() {
        rng = splitmix64(rng);
        let j = (rng % ((i + 1) as u64)) as usize;
        perm.swap(i, j);
    }

    // Phase 1: reverse deletion on circular doubly-linked convex polygon, recording (l, r) ears.
    let mut prev: Vec<u32> = (0..h as u32).map(|i| if i == 0 { (h - 1) as u32 } else { i - 1 }).collect();
    let mut next: Vec<u32> = (0..h as u32).map(|i| if i + 1 == h as u32 { 0 } else { i + 1 }).collect();
    let mut ears: Vec<(u32, u32)> = vec![(0, 0); h];
    for &u in perm[3..h].iter().rev() {
        let l = prev[u as usize];
        let r = next[u as usize];
        ears[u as usize] = (l, r);
        next[l as usize] = r;
        prev[r as usize] = l;
    }

    // Phase 2: base CCW triangle on the 3 surviving polygon vertices.
    let a0 = perm[0];
    let b0 = next[a0 as usize];
    let c0 = next[b0 as usize];
    let mut tris: Vec<Tri> = Vec::with_capacity(h - 2);
    tris.push(Tri::new(a0, b0, c0));
    let mut edge_tri: Vec<u32> = vec![NONE; h];
    edge_tri[a0 as usize] = 0;
    edge_tri[b0 as usize] = 0;
    edge_tri[c0 as usize] = 0;

    let mut stamp: Vec<u32> = vec![0; h - 2];
    let mut cur_stamp: u32 = 0;
    let mut cavity: Vec<u32> = Vec::with_capacity(16);
    let mut queue: Vec<u32> = Vec::with_capacity(16);
    let mut ring: Vec<(u32, u32, u32)> = Vec::with_capacity(16);
    let mut new_ids: Vec<u32> = Vec::with_capacity(16);

    // Phase 3: forward re-insertion in O(1) expected cavity size per vertex.
    for &u in &perm[3..h] {
        let (l, r) = ears[u as usize];
        let start_t = edge_tri[l as usize];
        let pu = pts[hull[u as usize] as usize];

        let st = tris[start_t as usize];
        let st_illegal = incircle(
            pts[hull[st.v[0] as usize] as usize],
            pts[hull[st.v[1] as usize] as usize],
            pts[hull[st.v[2] as usize] as usize],
            pu,
        ) < 0;

        if !st_illegal {
            // Fast ear attachment: 0 cavity triangles deleted!
            let tid = tris.len() as u32;
            tris.push(Tri { v: [l, u, r], adj: [NONE, NONE, start_t], alive: true });
            replace_neighbor(&mut tris[start_t as usize], l, r, tid);
            edge_tri[l as usize] = tid;
            edge_tri[u as usize] = tid;
            continue;
        }

        cur_stamp = cur_stamp.wrapping_add(1);
        if cur_stamp == 0 {
            stamp.fill(0);
            cur_stamp = 1;
        }
        cavity.clear();
        queue.clear();
        stamp[start_t as usize] = cur_stamp;
        queue.push(start_t);

        let mut head = 0usize;
        while head < queue.len() {
            let t_id = queue[head];
            head += 1;
            cavity.push(t_id);
            let t = tris[t_id as usize];
            for &nb in &t.adj {
                if nb == NONE {
                    continue;
                }
                let nb_idx = nb as usize;
                if stamp[nb_idx] == cur_stamp {
                    continue;
                }
                let nt = tris[nb_idx];
                if incircle(
                    pts[hull[nt.v[0] as usize] as usize],
                    pts[hull[nt.v[1] as usize] as usize],
                    pts[hull[nt.v[2] as usize] as usize],
                    pu,
                ) < 0
                {
                    stamp[nb_idx] = cur_stamp;
                    queue.push(nb);
                }
            }
        }

        // Trace the CCW cavity boundary starting at polygon boundary edge (l, r) of `start_t`.
        let Some(start_k) = find_edge(&tris[start_t as usize], l, r) else {
            return Err(FitError::Collinear { n: pts.len(), rank: 1, cond: f64::INFINITY });
        };
        ring.clear();
        let mut cur_t = start_t;
        let mut cur_k = start_k;
        let max_steps = cavity.len() * 3 + 1;
        for _ in 0..max_steps {
            let t = tris[cur_t as usize];
            let a = t.v[cur_k];
            let b = t.v[(cur_k + 1) % 3];
            let out_nb = t.adj[cur_k];
            ring.push((a, b, out_nb));

            let mut t_walk = cur_t;
            let mut e_walk = (cur_k + 1) % 3;
            for _ in 0..max_steps {
                let nb = tris[t_walk as usize].adj[e_walk];
                if nb == NONE || stamp[nb as usize] != cur_stamp {
                    cur_t = t_walk;
                    cur_k = e_walk;
                    break;
                }
                let w = tris[t_walk as usize].v[(e_walk + 1) % 3];
                let nt = tris[nb as usize];
                let e_in = if nt.v[0] == w && nt.v[1] == b {
                    0
                } else if nt.v[1] == w && nt.v[2] == b {
                    1
                } else {
                    2
                };
                t_walk = nb;
                e_walk = (e_in + 1) % 3;
            }
            if cur_t == start_t && cur_k == start_k {
                break;
            }
        }

        // ring[0] is removed boundary edge (l, r, NONE); fan-triangulate ring[1..] around u.
        let m = ring.len().saturating_sub(1);
        new_ids.clear();
        for i in 0..m {
            let (a, b, out_nb) = ring[i + 1];
            let tid = if i < cavity.len() {
                cavity[i]
            } else {
                let id = tris.len() as u32;
                tris.push(Tri::new(a, b, u));
                id
            };
            tris[tid as usize] = Tri { v: [a, b, u], adj: [out_nb, NONE, NONE], alive: true };
            new_ids.push(tid);
        }

        for i in 0..m {
            let tid = new_ids[i];
            let (a, b, out_nb) = ring[i + 1];
            if out_nb != NONE {
                replace_neighbor(&mut tris[out_nb as usize], b, a, tid);
            } else {
                edge_tri[a as usize] = tid;
            }
            if i + 1 < m {
                tris[tid as usize].adj[1] = new_ids[i + 1];
            } else {
                // Last triangle edge (b == l, u) is new polygon boundary edge (l -> u).
                edge_tri[l as usize] = tid;
            }
            if i > 0 {
                tris[tid as usize].adj[2] = new_ids[i - 1];
            } else {
                // First triangle edge (u, a == r) is new polygon boundary edge (u -> r).
                edge_tri[u as usize] = tid;
            }
        }
    }

    // Remap polygon vertex indices 0..h back to `pts` indices via `hull`.
    for t in &mut tris {
        t.v[0] = hull[t.v[0] as usize];
        t.v[1] = hull[t.v[1] as usize];
        t.v[2] = hull[t.v[2] as usize];
    }

    Ok(tris)
}

#[inline]
fn find_edge(t: &Tri, u: u32, v: u32) -> Option<usize> {
    if t.v[0] == u && t.v[1] == v {
        Some(0)
    } else if t.v[1] == u && t.v[2] == v {
        Some(1)
    } else if t.v[2] == u && t.v[0] == v {
        Some(2)
    } else {
        None
    }
}

#[inline]
fn replace_neighbor(t: &mut Tri, u: u32, v: u32, new_nb: u32) {
    if let Some(k) = find_edge(t, u, v) {
        t.adj[k] = new_nb;
    }
}

/// Compacts alive triangles into a dense vector `0..k`, remapping `adj` indices.
fn compact_mesh(tris: &[Tri]) -> Vec<Tri> {
    let mut remap = vec![NONE; tris.len()];
    let mut out = Vec::with_capacity(tris.len());
    for (i, t) in tris.iter().enumerate() {
        if t.alive {
            remap[i] = out.len() as u32;
            out.push(*t);
        }
    }
    for t in &mut out {
        for nb in &mut t.adj {
            if *nb != NONE {
                *nb = remap[*nb as usize];
            }
        }
    }
    out
}

/// Computes the circumcenter of a non-collinear triangle `(a, b, c)`. The area has its exact sign, so
/// the center of a triangle that is almost a line is never on the wrong side of it.
#[inline]
pub(crate) fn circumcenter(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Option<[f64; 2]> {
    let bx = b[0] - a[0];
    let by = b[1] - a[1];
    let cx = c[0] - a[0];
    let cy = c[1] - a[1];
    let d = 2.0 * orient2d_value(a, b, c);
    if d == 0.0 || !d.is_finite() {
        return None;
    }
    let b2 = bx * bx + by * by;
    let c2 = cx * cx + cy * cy;
    let ux = (cy * b2 - by * c2) / d;
    let uy = (bx * c2 - cx * b2) / d;
    let x = a[0] + ux;
    let y = a[1] + uy;
    if x.is_finite() && y.is_finite() {
        Some([x, y])
    } else {
        None
    }
}

/// Builds the dual Voronoi diagram from a compacted Delaunay mesh (`nearest` controls ray direction:
/// outward normal for nearest-point Voronoi, inward normal for farthest-point Voronoi).
pub(crate) fn build_voronoi_dual(
    tris: &[Tri],
    pts: &[[f64; 2]],
    orig_indices: &[usize],
    nearest: bool,
) -> Result<VoronoiDiagram, FitError> {
    let mut vertices: Vec<VoronoiVertex> = Vec::with_capacity(tris.len());
    let mut tri_to_vtx: Vec<usize> = vec![usize::MAX; tris.len()];

    for (ti, t) in tris.iter().enumerate() {
        let a = pts[t.v[0] as usize];
        let b = pts[t.v[1] as usize];
        let c = pts[t.v[2] as usize];
        if let Some([x, y]) = circumcenter(a, b, c) {
            tri_to_vtx[ti] = vertices.len();
            vertices.push(VoronoiVertex {
                x,
                y,
                sites: [orig_indices[t.v[0] as usize], orig_indices[t.v[1] as usize], orig_indices[t.v[2] as usize]],
            });
        }
    }

    let mut edges: Vec<VoronoiEdge> = Vec::with_capacity(tris.len().saturating_mul(2));
    for (ti, t) in tris.iter().enumerate() {
        let v_start = tri_to_vtx[ti];
        if v_start == usize::MAX {
            continue;
        }
        for k in 0..3 {
            let u = t.v[k] as usize;
            let v = t.v[(k + 1) % 3] as usize;
            let sites = [orig_indices[u], orig_indices[v]];
            let nb = t.adj[k];
            if nb != NONE {
                let nb_idx = nb as usize;
                if ti < nb_idx {
                    let v_end = tri_to_vtx[nb_idx];
                    if v_end != usize::MAX {
                        edges
                            .push(VoronoiEdge { sites, kind: VoronoiEdgeKind::Segment { start: v_start, end: v_end } });
                    }
                }
            } else {
                // Boundary hull edge (u -> v, CCW):
                // Nearest Voronoi ray points along outward normal (dy, -dx).
                // Farthest Voronoi ray points along inward normal (-dy, dx).
                let dx = pts[v][0] - pts[u][0];
                let dy = pts[v][1] - pts[u][1];
                let (nx, ny) = if nearest { (dy, -dx) } else { (-dy, dx) };
                let len = f::hypot(nx, ny).map_err(FitError::Num)?;
                if len > 0.0 && len.is_finite() {
                    edges.push(VoronoiEdge {
                        sites,
                        kind: VoronoiEdgeKind::Ray { start: v_start, dir: [nx / len, ny / len] },
                    });
                }
            }
        }
    }

    Ok(VoronoiDiagram { vertices, edges })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tri_legality_tests {
    use super::*;

    fn assert_delaunay_legal(tris: &[Tri], pts: &[[f64; 2]], nearest: bool, label: &str) {
        assert!(!tris.is_empty(), "{label}: empty triangulation");
        for (ti, t) in tris.iter().enumerate() {
            assert!(t.alive, "{label}: dead tri {ti}");
            let a = pts[t.v[0] as usize];
            let b = pts[t.v[1] as usize];
            let c = pts[t.v[2] as usize];
            assert!(orient2d(a, b, c) > 0, "{label}: tri {ti} not strictly CCW");
            for k in 0..3 {
                let nb = t.adj[k];
                if nb == NONE {
                    continue;
                }
                let nt = tris[nb as usize];
                let u = t.v[k];
                let v = t.v[(k + 1) % 3];
                let e2 = find_edge(&nt, v, u).expect("reciprocal adjacency edge");
                assert_eq!(nt.adj[e2], ti as u32, "{label}: asymmetric adjacency");
                let d = pts[nt.v[(e2 + 2) % 3] as usize];
                let ic = incircle(a, b, c, d);
                if nearest {
                    assert!(ic <= 0, "{label}: nearest edge ({ti},{k}) violates Delaunay (ic={ic})");
                } else {
                    assert!(ic >= 0, "{label}: farthest edge ({ti},{k}) violates Delaunay (ic={ic})");
                }
            }
        }
    }

    #[test]
    fn nearest_and_farthest_delaunay_satisfy_exact_empty_and_full_circle_invariants() {
        // 1. 7x7 integer grid (collinear edges + cocircular squares!)
        let mut grid = Vec::new();
        for x in -3..=3 {
            for y in -3..=3 {
                grid.push([f64::from(x) * 0.25, f64::from(y) * 0.25]);
            }
        }
        let hull_g = monotone_hull(&grid).unwrap();
        let near_g = delaunay_nearest(&grid).unwrap();
        let far_g = delaunay_farthest(&grid, &hull_g).unwrap();
        assert_delaunay_legal(&near_g, &grid, true, "grid_7x7_near");
        assert_delaunay_legal(&far_g, &grid, false, "grid_7x7_far");

        // 2. 128-point noisy circle (high hull count + nearly cocircular chords)
        let mut pts = Vec::with_capacity(128);
        let mut s = 0xCAFE_BABE_1234_5678_u64;
        for i in 0..128 {
            s = splitmix64(s);
            let jitter = ((s >> 11) as f64 / ((1u64 << 53) as f64) - 0.5) * 0.01;
            let ang = (i as f64) * core::f64::consts::TAU / 128.0;
            let r = 1.0 + jitter;
            pts.push([r * f::cos(ang).unwrap(), r * f::sin(ang).unwrap()]);
        }
        pts.sort_unstable_by(|a, b| {
            let cx = f::total_cmp(a[0], b[0]).unwrap();
            if cx != core::cmp::Ordering::Equal {
                cx
            } else {
                f::total_cmp(a[1], b[1]).unwrap()
            }
        });
        let hull_c = monotone_hull(&pts).unwrap();
        let near_c = delaunay_nearest(&pts).unwrap();
        let far_c = delaunay_farthest(&pts, &hull_c).unwrap();
        assert_delaunay_legal(&near_c, &pts, true, "circle_128_near");
        assert_delaunay_legal(&far_c, &pts, false, "circle_128_far");
    }
}
