//! Topological repair (spec node `SCAN.MESHOP.REPAIR.FIXTOPO`). Self-intersections are removed by
//! [`selfx`], the two together are [`command`], and [`close`] makes a mesh watertight.
//!
//! The passes, in order:
//!
//! 1. duplicates: only the first triangle of a vertex set stays;
//! 2. degenerates: triangles that the detector calls degenerate go;
//! 3. non-manifold edges, ascending: the two triangles whose angle across the edge is nearest to flat
//!    stay (equal angles: the lowest numbers), the others go;
//! 4. non-manifold vertices: the first fan, the one with the lowest triangle, keeps the vertex, and
//!    each further fan gets its own copy;
//! 5. winding: from its lowest triangle every edge-connected component is walked in ascending
//!    triangle order and each new neighbour turned to agree. Of the two ways to agree the one that
//!    turns fewer triangles is taken, so a component that already agrees stays as it is, a void inside
//!    a body included. With equal numbers a closed component gets a positive volume. A component that
//!    cannot agree is reported with the edges where it does not.
use crate::defects::{degenerate, duplicates, half_edges, opening, split_fans};
use crate::edit::{
    add, cross, dot, norm, normal, scale, sub, vertices, Result, Tri, BAD, NO_QUALITY, NO_SCANNER, NO_TIMESTAMP, V,
};
use crate::{MeshOpBuilder, MeshOpError, TriRef, VerifiedMeshView};
use fid_geo_types::{AttributeSet, FrameRef, Mesh, TriangleAttrs};
use std::collections::BTreeMap;

pub mod close;
pub mod command;
pub mod selfx;

/// What the passes did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TopoStats {
    pub duplicates_removed: u64,
    pub degenerates_removed: u64,
    /// Triangles removed at edges with more than two.
    pub fins_removed: u64,
    pub vertices_split: u64,
    pub flipped: u64,
    /// Closed components with a negative volume: voids, or bodies that are inside out.
    pub inward: u64,
    /// Components that cannot be oriented, by their number in the order of their lowest triangle.
    pub non_orientable: Vec<Seam>,
}

/// A component without a consistent orientation.
#[derive(Debug, Clone, PartialEq)]
pub struct Seam {
    pub component: u64,
    /// The edges where the winding still disagrees, as output vertices.
    pub edges: Vec<[u64; 2]>,
    /// The middle of the first of them in metres.
    pub location: V,
}

/// Where a triangle of a repaired mesh comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// An input triangle, turned round or not.
    Input { triangle: usize, turned: bool },
    /// Made to close a hole.
    Created,
}

/// A repaired mesh before it is written.
#[derive(Debug, Clone)]
pub struct Repaired {
    points: Vec<V>,
    /// The input vertex each point is, `None` for one placed by a fill.
    rows: Vec<Option<usize>>,
    triangles: Vec<(Tri, Origin)>,
    pub stats: TopoStats,
}

/// Runs the passes on the triangles of `input`.
pub fn fix_topology(input: &VerifiedMeshView<'_>, degenerate_area: f64) -> Result<Repaired> {
    Repaired::new(input)?.fix_topology(degenerate_area)
}

impl Repaired {
    /// The input as it is.
    pub fn new(input: &VerifiedMeshView<'_>) -> Result<Repaired> {
        let mesh = input.mesh();
        let points = vertices(mesh)?;
        let origin = |triangle| Origin::Input { triangle, turned: false };
        Ok(Repaired {
            rows: (0..points.len()).map(Some).collect(),
            points,
            triangles: mesh.triangles().enumerate().map(|(i, t)| (t, origin(i))).collect(),
            stats: TopoStats::default(),
        })
    }

    /// Runs the passes; the counts are added to those of earlier runs.
    pub fn fix_topology(self, degenerate_area: f64) -> Result<Repaired> {
        if !(degenerate_area.is_finite() && degenerate_area > 0.) {
            return Err(BAD);
        }
        let Repaired { mut points, mut rows, triangles: from, mut stats } = self;
        stats.non_orientable.clear();
        stats.inward = 0;
        let all: Vec<Tri> = from.iter().map(|t| t.0).collect();
        let mut alive = vec![true; all.len()];
        for (i, _) in duplicates(&all) {
            alive[i] = false;
            stats.duplicates_removed += 1;
        }
        for (i, t) in all.iter().enumerate() {
            if alive[i] && degenerate(&points, *t, degenerate_area)? {
                alive[i] = false;
                stats.degenerates_removed += 1;
            }
        }
        let mut ids: Vec<usize> = (0..all.len()).filter(|&i| alive[i]).collect();
        let kept: Vec<Tri> = ids.iter().map(|&i| all[i]).collect();
        let mut drop = vec![false; kept.len()];
        for g in half_edges(&kept).chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() > 2) {
            let [a, b] = g[0].0;
            let here: Vec<usize> = g.iter().map(|e| e.1).filter(|&i| !drop[i]).collect();
            if here.len() <= 2 {
                continue;
            }
            let apex =
                |i: usize| kept[i].into_iter().find(|v| *v != a && *v != b).map(|v| points[v as usize]).ok_or(BAD);
            let mut best = (-1., 0, 0);
            for (k, &i) in here.iter().enumerate() {
                for &j in &here[k + 1..] {
                    let angle = opening(points[a as usize], points[b as usize], apex(i)?, apex(j)?)?;
                    if angle > best.0 {
                        best = (angle, i, j);
                    }
                }
            }
            for i in here {
                if i != best.1 && i != best.2 {
                    drop[i] = true;
                    stats.fins_removed += 1;
                }
            }
        }
        ids = ids.into_iter().zip(&drop).filter(|(_, d)| !**d).map(|(i, _)| i).collect();
        let mut triangles: Vec<Tri> = ids.iter().map(|&i| all[i]).collect();
        for (v, fans) in split_fans(&triangles) {
            for fan in &fans[1..] {
                let new = points.len() as u64;
                points.push(points[v as usize]);
                rows.push(rows[v as usize]);
                stats.vertices_split += 1;
                for &i in fan {
                    for w in triangles[i].iter_mut().filter(|w| **w == v) {
                        *w = new;
                    }
                }
            }
        }
        let flips = orient(&points, &mut triangles, &mut stats)?;
        let origins = ids.iter().zip(flips).map(|(&i, flip)| match from[i].1 {
            Origin::Input { triangle, turned } => Origin::Input { triangle, turned: turned != flip },
            Origin::Created => Origin::Created,
        });
        let triangles = triangles.into_iter().zip(origins).collect();
        let (mut out, new) = Repaired { points, rows, triangles, stats }.compact();
        for seam in &mut out.stats.non_orientable {
            for e in &mut seam.edges {
                *e = e.map(|v| new[v as usize]);
            }
        }
        Ok(out)
    }

    /// Drops unused points, keeping the order; also returns the new number of every old point.
    fn compact(self) -> (Repaired, Vec<u64>) {
        let mut new = vec![u64::MAX; self.points.len()];
        self.triangles.iter().flat_map(|t| t.0).for_each(|v| new[v as usize] = 0);
        let (mut points, mut rows) = (Vec::new(), Vec::new());
        for (v, id) in new.iter_mut().enumerate().filter(|(_, id)| **id == 0) {
            *id = points.len() as u64;
            points.push(self.points[v]);
            rows.push(self.rows[v]);
        }
        let triangles = self.triangles.into_iter().map(|(t, o)| (t.map(|v| new[v as usize]), o)).collect();
        (Repaired { points, rows, triangles, stats: self.stats }, new)
    }

    pub fn points(&self) -> &[V] {
        &self.points
    }
    pub fn triangles(&self) -> &[(Tri, Origin)] {
        &self.triangles
    }
    /// The result as a plain mesh, for the detector.
    pub(crate) fn mesh(&self, frame: FrameRef) -> Result<Mesh> {
        let t: Vec<Tri> = self.triangles.iter().map(|t| t.0).collect();
        Mesh::from_points(frame, &self.points, &t).map_err(MeshOpError::Geometry)
    }

    /// Writes the result. An input triangle keeps its flag, turned or not, and a created one is
    /// synthesized. A point placed by a fill has no measured channels and gets the missing-value
    /// markers of [`crate::edit`] and the area-weighted normal of its triangles.
    pub fn write(&self, inputs: &[VerifiedMeshView<'_>], out: &mut MeshOpBuilder<'_, '_>) -> Result<()> {
        let mesh = inputs.first().ok_or(MeshOpError::NoInput)?.mesh();
        // The output number of every input vertex that is copied, not split off.
        let mut copied = vec![u64::MAX; mesh.vertex_count() as usize];
        for (&p, row) in self.points.iter().zip(&self.rows) {
            match row {
                Some(v) if copied.get(*v) == Some(&u64::MAX) => copied[*v] = out.copy_vertex(0, *v as u64)?,
                _ => {
                    let id = out.add_vertex(p)?;
                    if let Some(v) = row {
                        out.stands_for(0, *v as u64, id)?;
                    }
                }
            }
        }
        for &(t, origin) in &self.triangles {
            let Origin::Input { triangle, turned } = origin else {
                out.create_triangle(t)?;
                continue;
            };
            let source = TriRef::new(0, triangle as u64);
            let same = mesh.triangle(source.triangle).ok_or(BAD)?.map(|v| copied[v as usize]) == t;
            if same && !turned {
                out.copy_triangle(source)?;
            } else {
                out.derive_triangle(&[source], t)?;
            }
        }
        out.set_vertex_attrs(self.channels(mesh)?);
        let row = |o: &Origin| if let Origin::Input { triangle, .. } = o { Some(*triangle) } else { None };
        let from: Vec<Option<usize>> = self.triangles.iter().map(|t| row(&t.1)).collect();
        let attrs = mesh.triangle_attrs();
        out.set_triangle_attrs(TriangleAttrs {
            scanner_id: fill_in(&attrs.scanner_id, &from, NO_SCANNER),
            quality: fill_in(&attrs.quality, &from, NO_QUALITY),
        });
        Ok(())
    }

    fn channels(&self, mesh: &Mesh) -> Result<AttributeSet> {
        let source = mesh.vertex_attrs();
        let normal = if source.normal.is_some() {
            let mut sums = vec![[0.; 3]; self.points.len()];
            for (t, _) in &self.triangles {
                let n = normal(&self.points, *t)?;
                t.iter().for_each(|&v| sums[v as usize] = add(sums[v as usize], n));
            }
            let mut columns: [Vec<f64>; 3] = std::array::from_fn(|_| Vec::with_capacity(sums.len()));
            for (sum, row) in sums.into_iter().zip(&self.rows) {
                let n = match row {
                    Some(v) => source.normal_at(*v as u64).ok_or(BAD)?,
                    None => {
                        let len = norm(sum)?;
                        if len > 0. {
                            scale(sum, 1. / len)
                        } else {
                            [0., 0., 1.]
                        }
                    }
                };
                columns.iter_mut().zip(n).for_each(|(c, v)| c.push(v));
            }
            Some(columns)
        } else {
            None
        };
        Ok(AttributeSet {
            normal,
            intensity: fill_in(&source.intensity, &self.rows, 0.),
            colour: fill_in(&source.colour, &self.rows, [0; 3]),
            scanner_id: fill_in(&source.scanner_id, &self.rows, NO_SCANNER),
            timestamp_ns: fill_in(&source.timestamp_ns, &self.rows, NO_TIMESTAMP),
            quality: fill_in(&source.quality, &self.rows, NO_QUALITY),
            scan_origins: source.scan_origins.clone(),
            grid: None,
        })
    }
}

fn fill_in<T: Copy>(channel: &Option<Vec<T>>, rows: &[Option<usize>], missing: T) -> Option<Vec<T>> {
    let source = channel.as_ref()?;
    rows.iter().map(|r| r.map_or(Some(missing), |i| source.get(i).copied())).collect()
}

/// Makes the winding agree; returns which triangles were turned.
fn orient(points: &[V], triangles: &mut [Tri], stats: &mut TopoStats) -> Result<Vec<bool>> {
    let table = half_edges(triangles);
    let mut around: Vec<Vec<(usize, bool)>> = vec![Vec::new(); triangles.len()];
    let mut open = vec![false; triangles.len()];
    let mut pairs: BTreeMap<[u64; 2], (usize, usize, bool)> = BTreeMap::new();
    for g in table.chunk_by(|a, b| a.0 == b.0) {
        match g {
            [(e, i, f), (_, j, h)] => {
                // They agree when they run through the edge in opposite directions.
                around[*i].push((*j, f == h));
                around[*j].push((*i, f == h));
                pairs.insert(*e, (*i, *j, f == h));
            }
            [(_, i, _)] => open[*i] = true,
            _ => return Err(BAD),
        }
    }
    around.iter_mut().for_each(|a| a.sort_unstable());
    let mut component = vec![u64::MAX; triangles.len()];
    let mut flip = vec![false; triangles.len()];
    let mut count = 0;
    for start in 0..triangles.len() {
        if component[start] != u64::MAX {
            continue;
        }
        component[start] = count;
        let mut members = vec![start];
        let mut level = vec![start];
        while !level.is_empty() {
            let mut next = Vec::new();
            for &i in &level {
                for &(j, clash) in &around[i] {
                    if component[j] == u64::MAX {
                        component[j] = count;
                        flip[j] = flip[i] != clash;
                        next.push(j);
                    }
                }
            }
            next.sort_unstable();
            members.extend_from_slice(&next);
            level = next;
        }
        count += 1;
        let turned = members.iter().filter(|&&i| flip[i]).count();
        let mut other_way = 2 * turned > members.len();
        if members.iter().any(|&i| open[i]) {
            if other_way {
                members.iter().for_each(|&i| flip[i] = !flip[i]);
            }
            continue;
        }
        // Six times the volume, seen from a corner of the component.
        members.sort_unstable();
        let origin = points[triangles[start][0] as usize];
        let parts: Vec<f64> = members
            .iter()
            .map(|&i| {
                let [a, b, c] = triangles[i].map(|v| sub(points[v as usize], origin));
                let part = dot(a, cross(b, c));
                if flip[i] {
                    0. - part
                } else {
                    part
                }
            })
            .collect();
        let volume = fid_num::red::sum(&parts).map_err(|_| MeshOpError::NonFinite)?;
        other_way |= 2 * turned == members.len() && volume < 0.;
        if other_way {
            members.iter().for_each(|&i| flip[i] = !flip[i]);
        }
        if (volume < 0. && !other_way) || (volume > 0. && other_way) {
            stats.inward += 1;
        }
    }
    let mut seams: BTreeMap<u64, Vec<[u64; 2]>> = BTreeMap::new();
    for (e, (i, j, clash)) in pairs {
        if (flip[i] != flip[j]) != clash {
            seams.entry(component[i]).or_default().push(e);
        }
    }
    for (component, edges) in seams {
        let Some([a, b]) = edges.first().copied() else { continue };
        let (p, q) = (points[a as usize], points[b as usize]);
        let location = std::array::from_fn(|k| (p[k] + q[k]) * 0.5);
        stats.non_orientable.push(Seam { component, edges, location });
    }
    for (t, _) in triangles.iter_mut().zip(&flip).filter(|(_, f)| **f) {
        t.swap(1, 2);
        stats.flipped += 1;
    }
    Ok(flip)
}
