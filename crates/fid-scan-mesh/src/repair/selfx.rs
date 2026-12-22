//! Removing self-intersections (spec node `SCAN.MESHOP.REPAIR.FIXSELF`).
//!
//! Every round removes the triangles of all intersecting pairs with `rings` rings of edge neighbours,
//! and fills the holes this made with the flat loop triangulation. The next round takes one ring
//! more. Where the removal leaves a vertex with several fans, the other triangles of that vertex go
//! too, so that every hole has one simple rim.
//!
//! A loop that runs along an edge that was open before is not filled: it belongs to a hole or to the
//! outline that the mesh already had.
//!
//! A round that would leave nothing, or a hole that cannot be triangulated, changes nothing, and the
//! next one tries with a larger region. After [`MAX_ROUNDS`] rounds the remaining pairs are returned.
use super::{Origin, Repaired};
use crate::defects::{detect_defects_asking, half_edges, split_fans, DefectOptions, Found};
use crate::edit::{edge, Result, Tri};
use crate::holes::flat::{boundary, loops, triangulate_loop};
use fid_geo_types::FrameRef;
use std::collections::BTreeSet;

pub const MAX_ROUNDS: usize = 5;

/// Triangles removed and created in one round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Round {
    pub rings: u64,
    pub removed: u64,
    pub created: u64,
}

/// The rounds that ran, and the pairs left, if any.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SelfStats {
    pub rounds: Vec<Round>,
    pub remaining: Found,
}

/// Removes the self-intersections of `mesh` (module documentation); `cancelled` says when to stop.
pub fn fix_self_intersections(
    mut mesh: Repaired,
    frame: FrameRef,
    rings: u64,
    degenerate_area: f64,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(Repaired, SelfStats)> {
    let options = DefectOptions { max_locations: usize::MAX, degenerate_area, ..Default::default() };
    let mut stats = SelfStats::default();
    for round in 0..=MAX_ROUNDS {
        let found = detect_defects_asking(&mesh.mesh(frame)?, &options, cancelled)?.self_intersections;
        if found.count == 0 || round == MAX_ROUNDS {
            stats.remaining = found;
            break;
        }
        let rings = rings + round as u64;
        let pairs: BTreeSet<usize> = found.locations.iter().flat_map(|l| &l.ids).map(|&i| i as usize).collect();
        match cut_and_fill(&mesh, frame, pairs, rings) {
            Some((next, removed, created)) => {
                stats.rounds.push(Round { rings, removed, created });
                mesh = next;
            }
            None => stats.rounds.push(Round { rings, removed: 0, created: 0 }),
        }
    }
    Ok((mesh, stats))
}

/// One round; `None` when it cannot be carried out.
fn cut_and_fill(
    mesh: &Repaired,
    frame: FrameRef,
    mut gone: BTreeSet<usize>,
    rings: u64,
) -> Option<(Repaired, u64, u64)> {
    let triangles: Vec<Tri> = mesh.triangles.iter().map(|t| t.0).collect();
    let table = half_edges(&triangles);
    let mut around = vec![Vec::new(); triangles.len()];
    let mut open = BTreeSet::new();
    for g in table.chunk_by(|a, b| a.0 == b.0) {
        if g.len() == 1 {
            open.insert(g[0].0);
        }
        for a in g {
            around[a.1].extend(g.iter().map(|b| b.1).filter(|&b| b != a.1));
        }
    }
    let mut front: Vec<usize> = gone.iter().copied().collect();
    for _ in 0..rings {
        front = front.iter().flat_map(|&i| &around[i]).copied().filter(|&j| gone.insert(j)).collect();
    }
    let before: BTreeSet<u64> = split_fans(&triangles).into_iter().map(|(v, _)| v).collect();
    let rest = loop {
        let rest: Vec<usize> = (0..triangles.len()).filter(|i| !gone.contains(i)).collect();
        let kept: Vec<Tri> = rest.iter().map(|&i| triangles[i]).collect();
        let torn: Vec<usize> = split_fans(&kept)
            .into_iter()
            .filter(|(v, _)| !before.contains(v))
            .flat_map(|(_, fans)| fans.into_iter().flatten())
            .map(|i| rest[i])
            .collect();
        if torn.is_empty() {
            break rest;
        }
        gone.extend(torn);
    };
    if rest.is_empty() {
        return None;
    }
    let mut next = Repaired {
        points: mesh.points.clone(),
        rows: mesh.rows.clone(),
        triangles: rest.iter().map(|&i| mesh.triangles[i]).collect(),
        stats: mesh.stats.clone(),
    };
    let cut = next.mesh(frame).ok()?;
    let mut created = 0;
    for ring in loops(&cut).ok()? {
        if boundary(&ring).any(|(a, b)| open.contains(&edge(a, b))) {
            continue;
        }
        let patch = triangulate_loop(&ring, &cut).ok()?;
        created += patch.len() as u64;
        next.triangles.extend(patch.into_iter().map(|t| (t, Origin::Created)));
    }
    Some((next.compact().0, gone.len() as u64, created))
}
