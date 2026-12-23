//! Faces: trimmed and bounded surfaces, surfaces that stand alone, and the shells of solids.

use std::collections::{BTreeMap, BTreeSet};

use super::geom::{dist, Mat, Piece, P3, SAME_M};
use super::read::{chain, out, Args, Read, Reader, Stop, Why, CLOSED_ARC_M};
use super::surf::{Natural, Srf, Surf};

/// Ends of neighbours in a loop may be this far apart.
pub(super) const LOOP_GAP_M: f64 = 1e-5;
/// An edge of a solid whose vertices are no further apart is one point of its loops.
const POINT_M: f64 = 1.5e-9;
/// Matrices, faces and shells a solid may have are limited by the budget; loops per list too.
const EDGE_BYTES: u64 = 256;

/// A face with its boundary. An edge is named by its place in [`Faces::edges`].
#[derive(Debug, Clone)]
pub(super) struct Face {
    pub de: u32,
    pub surf: Surf,
    pub loops: Vec<Vec<Use>>,
    /// All loops are holes in a surface that is closed by itself.
    pub holes_only: bool,
    /// Whether the face lies against the normal of the surface as [`Srf`] has it.
    pub turned: bool,
    pub blanked: bool,
    /// Entities it was read from.
    pub entities: BTreeSet<u32>,
}

/// An edge in a loop; `forward` when it runs as its piece does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Use {
    pub edge: usize,
    pub forward: bool,
}

/// An edge with the names of its ends in [`Faces::vertices`].
#[derive(Debug, Clone)]
pub(super) struct Edge {
    pub piece: Piece,
    pub ends: [usize; 2],
}

/// Faces of a file with their edges and vertices.
#[derive(Debug, Default)]
pub(super) struct Faces {
    pub edges: Vec<Edge>,
    pub vertices: Vec<P3>,
}

/// A solid of the file.
#[derive(Debug, Clone)]
pub(super) struct Solid {
    pub de: u32,
    /// The outer shell and the voids, each as places of faces with their turn.
    pub shells: Vec<Vec<Face>>,
    pub blanked: bool,
    pub entities: BTreeSet<u32>,
    /// Faces that could not be read.
    pub lost: Vec<(u32, Why)>,
    /// A shell or a face that no solid holds.
    pub free: bool,
}

impl Faces {
    fn vertex(&mut self, p: P3) -> usize {
        self.vertices.push(p);
        self.vertices.len() - 1
    }

    /// Pieces that follow each other as a loop with vertices of its own.
    fn closed(&mut self, pieces: Vec<Piece>, de: u32) -> Read<Vec<Use>> {
        let (Some(first), Some(last)) = (pieces.first(), pieces.last()) else {
            return out("malformed", "empty_loop", de);
        };
        let gap = dist(first.start(), last.end());
        if !gap.is_finite() || gap > LOOP_GAP_M {
            return out("loop_open", "", de);
        }
        let start = self.vertex(first.start());
        let n = pieces.len();
        let mut at = start;
        let mut uses = Vec::with_capacity(n);
        for (i, piece) in pieces.into_iter().enumerate() {
            let end = if i + 1 == n { start } else { self.vertex(piece.end()) };
            self.edges.push(Edge { piece, ends: [at, end] });
            uses.push(Use { edge: self.edges.len() - 1, forward: true });
            at = end;
        }
        Ok(uses)
    }
}

impl Reader<'_> {
    /// A shell (514) or a face (510) that no solid holds, as a shell of its own.
    pub fn shell(&mut self, de: u32, all: &mut Faces) -> Read<Solid> {
        self.trace.clear();
        let (d, _) = self.get(de, de)?;
        let mut keys = Shared::default();
        let faces = if d.entity_type == 510 {
            vec![self.solid_face(de, de, &Mat::ONE, &mut keys, all)?]
        } else {
            self.shell_faces(de, de, &Mat::ONE, false, &mut keys, all)?
        };
        let mut entities: BTreeSet<u32> = BTreeSet::from([de]);
        faces.iter().for_each(|f| entities.extend(&f.entities));
        Ok(Solid { de, shells: vec![faces], blanked: d.status.blank == 1, entities, lost: keys.lost, free: true })
    }

    /// The faces of a shell (514): N, then faces with their flags.
    fn shell_faces(
        &mut self,
        shell: u32,
        from: u32,
        m: &Mat,
        turned: bool,
        keys: &mut Shared,
        all: &mut Faces,
    ) -> Read<Vec<Face>> {
        let (s, p) = self.get(shell, from)?;
        if s.entity_type != 514 {
            return out("malformed", "shell", shell);
        }
        let own = self.matrix(shell)?;
        let m = m.after(&own);
        let count = p.count(0, 2)?;
        self.short_edges(shell, &m, keys)?;
        let mut faces = Vec::with_capacity(count);
        let mut named = BTreeSet::new();
        for f in 0..count {
            let with = p.int(2 + 2 * f)? != 0;
            let de = p.must(1 + 2 * f)?;
            if !named.insert(de) {
                return out("malformed", "repeated", shell);
            }
            let mut face = match self.solid_face(de, shell, &m, keys, all) {
                Ok(f) => f,
                Err(Stop::Out(why)) => {
                    keys.lost.push((de, why));
                    continue;
                }
                Err(e) => return Err(e),
            };
            if turned == with {
                turn(&mut face);
            }
            face.entities.insert(shell);
            faces.push(face);
        }
        if faces.is_empty() {
            // The reason is with its faces, where it had any.
            return match keys.lost.last() {
                Some((_, why)) => Err(Stop::Out(*why)),
                None => out("malformed", "empty_shell", shell),
            };
        }
        Ok(faces)
    }

    /// Looks for edges of a shell whose two vertices lie together, before any is read. Where the
    /// curve goes round, the two are one vertex. Where it is as short as that, and no longer than
    /// what the digits of a file leave, the edge is a point of its loops.
    fn short_edges(&mut self, shell: u32, m: &Mat, keys: &mut Shared) -> Read<()> {
        let file = self.file;
        let args = |de: u32, t: i32| {
            let d = file.directory.get(&de).filter(|d| d.entity_type == t)?;
            Some((d, Args { de, p: file.params.get(&de)? }))
        };
        if !keys.looked.insert(shell) {
            return Ok(());
        }
        let Some((_, shell)) = args(shell, 514) else { return Ok(()) };
        let mut faces: BTreeSet<u32> = BTreeSet::new();
        let mut loops: BTreeSet<u32> = BTreeSet::new();
        for f in 0..shell.count(0, 2).unwrap_or(0) {
            let Ok(face) = shell.must(1 + 2 * f) else { continue };
            let Some((_, a)) = args(face, 510).filter(|_| faces.insert(face)) else { continue };
            loops.extend((0..a.count(1, 1).unwrap_or(0)).filter_map(|i| a.must(3 + i).ok()));
        }
        // Each edge, and what its loops say. It is a ring where it is the only edge or stands
        // between the two uses of a seam; it is none where its neighbours do not run there and
        // back; and between two edges that lie together nobody can tell.
        let mut edges: BTreeMap<(u32, i64), [bool; 2]> = BTreeMap::new();
        let ends = |(list, place): (u32, i64), forward: bool| {
            let (_, a) = args(list, 504)?;
            let at = 1 + 5 * usize::try_from(place).ok()?.checked_sub(1)?;
            let point = |i: usize| {
                let (_, v) = args(a.must(i).ok()?, 502)?;
                v.point(1 + 3 * usize::try_from(a.int(i + 1).ok()?).ok()?.checked_sub(1)?).ok()
            };
            let (p, q) = (point(at + 1)?, point(at + 3)?);
            Some(if forward { (p, q) } else { (q, p) })
        };
        let k = self.k;
        let back = |a: ((u32, i64), bool), b: ((u32, i64), bool)| match (ends(a.0, a.1), ends(b.0, b.1)) {
            (Some(a), Some(b)) => dist(a.0, b.1).max(dist(a.1, b.0)) * k <= 2.0 * CLOSED_ARC_M,
            _ => true,
        };
        for l in loops {
            self.step(0).map_err(Stop::Fatal)?;
            let Some((_, a)) = args(l, 508) else { continue };
            let mut uses: Vec<((u32, i64), bool)> = Vec::new();
            let mut at = 1;
            for _ in 0..a.count(0, 5).unwrap_or(0) {
                let (Ok(kind), Ok(list), Ok(place)) = (a.int(at), a.must(at + 1), a.int(at + 2)) else { break };
                if kind == 0 {
                    uses.push(((list, place), a.int(at + 3).unwrap_or(0) != 0));
                }
                at += 5 + 2 * a.count(at + 4, 2).unwrap_or(0);
            }
            let n = uses.len();
            for (i, (edge, _)) in uses.iter().enumerate() {
                let (Some(&before), Some(&after)) = (uses.get((i + n - 1) % n), uses.get((i + 1) % n)) else {
                    continue;
                };
                let said = edges.entry(*edge).or_default();
                if n == 1 || (before.0 == after.0 && before.1 != after.1) {
                    said[0] = true;
                } else if n == 2 || !back(before, after) {
                    said[1] = true;
                }
            }
        }
        for ((list, place), [is_ring, is_none]) in edges {
            let ring = is_ring || !is_none;
            let Some((_, a)) = args(list, 504) else { continue };
            let Some(at) = usize::try_from(place).ok().and_then(|i| i.checked_sub(1)).map(|i| 1 + 5 * i) else {
                continue;
            };
            let vertex = |i: usize| {
                let (l, p) = (a.must(i).ok()?, a.int(i + 1).ok()?);
                let (d, v) = args(l, 502)?;
                let k = usize::try_from(p).ok()?.checked_sub(1)?;
                Some(((l, p), d.transform, v.point(1 + 3 * k).ok()?))
            };
            let (Some((from, t, p)), Some((to, w, q))) = (vertex(at + 1), vertex(at + 3)) else { continue };
            // Matrices of two lists may bring points together; those are left as they are.
            let gap = dist(p, q) * self.k;
            if t != w || gap.is_nan() || gap > CLOSED_ARC_M || (from == to && ring) {
                continue;
            }
            let Ok(curve) = a.must(at) else { continue };
            let before = std::mem::take(&mut self.trace);
            self.link = true;
            let made = self.curve(curve, list, m, false, 0);
            self.link = false;
            self.trace = before;
            let pieces = match made {
                Ok(p) => p,
                Err(Stop::Out(_)) => continue,
                Err(e) => return Err(e),
            };
            let far = |c: &Piece| (1..8).map(|i| dist(c.start(), c.part(f64::from(i) / 8.0))).fold(0.0, f64::max);
            let (round, short) = match pieces.as_slice() {
                // An arc whose ends lie together may be short or go round: its loops say which. A
                // short one between vertices that were made one has no place.
                [c] => match self.gap_of_arc(c) {
                    Some(own) => (ring, gap <= POINT_M.max(0.5 * own)),
                    None => (far(c) > 2.0 * gap + SAME_M, gap <= POINT_M),
                },
                [] => (false, gap <= POINT_M),
                _ => continue,
            };
            if round {
                keys.join(to, from);
            } else if short {
                keys.join(to, from);
                keys.points.insert((list, place));
            }
        }
        Ok(())
    }

    /// The face of entity `de`: 143, 144, or a surface that no other entity uses.
    pub fn face(&mut self, de: u32, all: &mut Faces) -> Read<Face> {
        self.trace.clear();
        let (d, a) = self.get(de, de)?;
        let blanked = d.status.blank == 1;
        let (surf, loops, holes_only) = match d.entity_type {
            144 => {
                let m = self.matrix(de)?;
                let mut surf = self.surface(a.must(0)?, de, &m, 0)?;
                let mut loops = Vec::new();
                let mut whole = false;
                if a.int(1)? == 0 {
                    match surf.natural.clone() {
                        Natural::Loop(l) => loops.push(all.closed(l, de)?),
                        Natural::Whole(_) => whole = true,
                        Natural::Unbounded => return out("no_boundary", "", de),
                    }
                } else {
                    let l = self.boundary(a.must(3)?, de, &surf, &m)?;
                    loops.push(all.closed(l, de)?);
                }
                for i in 0..a.count(2, 1)? {
                    let l = self.boundary(a.must(4 + i)?, de, &surf, &m)?;
                    loops.push(all.closed(l, de)?);
                }
                if whole && !loops.is_empty() {
                    let piece = |u: &Use| all.edges.get(u.edge).map(|e| e.piece.clone());
                    let holes: Vec<Vec<Piece>> =
                        loops.iter().map(|l: &Vec<Use>| l.iter().filter_map(piece).collect()).collect();
                    let Some(seam) = surf.seam(&holes, de) else {
                        return out("no_boundary", "closed_without_seam", de);
                    };
                    loops.insert(0, all.closed(seam, de)?);
                    whole = false;
                }
                (surf, loops, whole)
            }
            143 => {
                let m = self.matrix(de)?;
                let surf = self.surface(a.must(1)?, de, &m, 0)?;
                let n = a.count(2, 1)?;
                if n == 0 {
                    return out("no_boundary", "", de);
                }
                let mut loops = Vec::new();
                for i in 0..n {
                    let l = self.boundary(a.must(3 + i)?, de, &surf, &m)?;
                    loops.push(all.closed(l, de)?);
                }
                (surf, loops, false)
            }
            _ => {
                let surf = self.surface(de, de, &Mat::ONE, 0)?;
                match surf.natural.clone() {
                    Natural::Loop(l) => {
                        let l = all.closed(l, de)?;
                        (surf, vec![l], false)
                    }
                    Natural::Whole(_) => (surf, Vec::new(), true),
                    Natural::Unbounded => return out("no_boundary", "", de),
                }
            }
        };
        let mut surf = surf;
        let edges: Vec<Piece> =
            loops.iter().flatten().filter_map(|u| all.edges.get(u.edge)).map(|e| e.piece.clone()).collect();
        surf.side_of_edges(&edges);
        self.step(EDGE_BYTES * loops.iter().map(Vec::len).sum::<usize>() as u64).map_err(Stop::Fatal)?;
        Ok(Face { de, surf, loops, holes_only, turned: false, blanked, entities: std::mem::take(&mut self.trace) })
    }

    /// The curves of a boundary entity (141 or 142) in space, one after another.
    fn boundary(&mut self, de: u32, from: u32, surf: &Surf, m: &Mat) -> Read<Vec<Piece>> {
        let (d, a) = self.get(de, from)?;
        let own = self.matrix(de)?;
        let m = m.after(&own);
        let mut all = match d.entity_type {
            142 => self.space_or_plane(a.pointer(3)?, a.pointer(2)?, &a, surf, &m)?,
            141 => {
                let n = a.count(3, 3)?;
                let mut all: Vec<Piece> = Vec::new();
                let mut at = 4;
                for _ in 0..n {
                    let turned = a.int(at + 1)? == 2;
                    let k = a.count(at + 2, 1)?;
                    let plane = if k > 0 { a.pointer(at + 3)? } else { None };
                    let mut part = self.space_or_plane(a.pointer(at)?, plane, &a, surf, &m)?;
                    if turned {
                        part = part.iter().rev().map(Piece::reversed).collect();
                    }
                    all.extend(part);
                    at += 3 + k;
                }
                all
            }
            // A closed curve in place of a boundary entity is not in the rules, but clear.
            100 | 102 | 104 | 106 | 112 | 126 => self.curve(de, from, &m, true, 0)?,
            _ => return out("malformed", "boundary", de),
        };
        all.retain(|p| !p.is_point(SAME_M));
        if all.is_empty() {
            return out("malformed", "empty_loop", de);
        }
        if chain(&mut all, LOOP_GAP_M) {
            Ok(all)
        } else {
            out("loop_open", "", de)
        }
    }

    /// The curve in space where there is one, else that in the parameter plane on the surface.
    fn space_or_plane(
        &mut self,
        space: Option<u32>,
        plane: Option<u32>,
        a: &Args<'_>,
        surf: &Surf,
        m: &Mat,
    ) -> Read<Vec<Piece>> {
        if let Some(p) = plane {
            // It belongs to the face, whether it is used or not.
            self.touch(p, a.de)?;
        }
        if let Some(c) = space {
            return self.curve(c, a.de, m, true, 0);
        }
        match (plane, &surf.srf, surf.own_parameters) {
            (Some(p), Srf::Nurbs(n), true) => self.on_surface(p, a.de, n, 1e-7),
            _ => out("no_curve_in_space", "", a.de),
        }
    }

    /// Marks a curve and what a composite one holds as touched.
    fn touch(&mut self, de: u32, from: u32) -> Read<()> {
        let mut stack = vec![(de, from)];
        while let Some((n, from)) = stack.pop() {
            if self.trace.contains(&n) || !self.file.directory.contains_key(&n) {
                continue;
            }
            let (d, a) = self.get(n, from)?;
            if d.entity_type == 102 {
                for i in 1..=a.count(0, 1)? {
                    if let Some(c) = a.pointer(i)? {
                        stack.push((c, n));
                    }
                }
            }
            if let Ok(t) = u32::try_from(d.transform) {
                if t != 0 {
                    self.touched(t);
                }
            }
        }
        Ok(())
    }

    /// 186: SHELL, its flag, N, then shells and flags of the voids.
    pub fn solid(&mut self, de: u32, all: &mut Faces) -> Read<Solid> {
        self.trace.clear();
        let (d, a) = self.get(de, de)?;
        let m = self.matrix(de)?;
        let mut keys = Shared::default();
        let mut entities: BTreeSet<u32> = std::mem::take(&mut self.trace);
        let n = a.count(2, 2)?;
        let mut shells = Vec::with_capacity(n + 1);
        let place = |i: usize| if i == 0 { (0, 1) } else { (1 + 2 * i, 2 + 2 * i) };
        let mut named = BTreeSet::new();
        for i in 0..=n {
            let shell = a.must(place(i).0)?;
            if !named.insert(shell) {
                return out("malformed", "repeated", de);
            }
        }
        // Edges that two shells share are read once, so all are looked at first.
        for &shell in &named {
            self.short_edges(shell, &m, &mut keys)?;
        }
        for i in 0..=n {
            let (at, flag) = place(i);
            let turned = a.int(flag)? == 0;
            let shell = a.must(at)?;
            let faces = self.shell_faces(shell, de, &m, turned, &mut keys, all)?;
            faces.iter().for_each(|f| entities.extend(&f.entities));
            shells.push(faces);
        }
        Ok(Solid { de, shells, blanked: d.status.blank == 1, entities, lost: keys.lost, free: false })
    }

    /// 510: surface, number of loops, whether the first is the outer one, the loops.
    fn solid_face(&mut self, de: u32, from: u32, m: &Mat, keys: &mut Shared, all: &mut Faces) -> Read<Face> {
        self.trace.clear();
        let (d, a) = self.get(de, from)?;
        if d.entity_type != 510 {
            return out("malformed", "face", de);
        }
        let own = self.matrix(de)?;
        let m = m.after(&own);
        let mut surf = self.surface(a.must(0)?, de, &m, 0)?;
        let mut loops = Vec::new();
        let mut named = BTreeSet::new();
        for i in 0..a.count(1, 1)? {
            let l = a.must(3 + i)?;
            if !named.insert(l) {
                return out("malformed", "repeated", de);
            }
            let l = self.solid_loop(l, de, &m, keys, all)?;
            if !l.is_empty() {
                loops.push(l);
            }
        }
        // A seam alone goes round nothing.
        let seam = |l: &Vec<Use>| l.iter().all(|u| l.iter().any(|v| v.edge == u.edge && v.forward != u.forward));
        if !matches!(surf.natural, Natural::Whole(_)) && loops.iter().all(seam) {
            return out("no_boundary", if loops.is_empty() { "" } else { "only_a_seam" }, de);
        }
        // The loops of a mirrored face run round it the other way.
        if m.mirrors() {
            loops.iter_mut().for_each(|l| back(l));
        }
        let edges: Vec<Piece> =
            loops.iter().flatten().filter_map(|u| all.edges.get(u.edge)).map(|e| e.piece.clone()).collect();
        surf.side_of_edges(&edges);
        let mut face = Face {
            de,
            turned: !surf.agrees,
            surf,
            holes_only: loops.is_empty(),
            loops,
            blanked: d.status.blank == 1,
            entities: BTreeSet::new(),
        };
        face.settle_seams(all);
        // `turned` speaks of the surface alone here; the loops are those of the entity's normal.
        face.entities = std::mem::take(&mut self.trace);
        Ok(face)
    }

    /// 508: N, then for each: vertex or edge, the list, its place in it, the sense, and curves
    /// in the parameter plane.
    fn solid_loop(&mut self, de: u32, from: u32, m: &Mat, keys: &mut Shared, all: &mut Faces) -> Read<Vec<Use>> {
        let (d, a) = self.get(de, from)?;
        if d.entity_type != 508 {
            return out("malformed", "loop", de);
        }
        let n = a.count(0, 5)?;
        let mut uses = Vec::with_capacity(n);
        let mut at = 1;
        for _ in 0..n {
            let (kind, list, place) = (a.int(at)?, a.must(at + 1)?, a.int(at + 2)?);
            let forward = a.int(at + 3)? != 0;
            let curves = a.count(at + 4, 2)?;
            for c in 0..curves {
                if let Some(p) = a.pointer(at + 6 + 2 * c)? {
                    self.touch(p, de)?;
                }
            }
            at += 5 + 2 * curves;
            if kind == 1 {
                // A pole: the loop goes through a point of the surface.
                self.touched(list);
                continue;
            }
            if let Some(edge) = self.solid_edge(list, place, de, m, keys, all)? {
                uses.push(Use { edge, forward });
            }
        }
        Ok(uses)
    }

    /// Edge `place` of an edge list (504): curve, start list and place, end list and place.
    fn solid_edge(
        &mut self,
        list: u32,
        place: i64,
        from: u32,
        m: &Mat,
        keys: &mut Shared,
        all: &mut Faces,
    ) -> Read<Option<usize>> {
        let (d, a) = self.get(list, from)?;
        let n = a.count(0, 5)?;
        let i = match usize::try_from(place) {
            Ok(i) if d.entity_type == 504 && i >= 1 && i <= n => i - 1,
            _ => return out("malformed", "edge", from),
        };
        let at = 1 + 5 * i;
        let ends = [(a.must(at + 1)?, a.int(at + 2)?), (a.must(at + 3)?, a.int(at + 4)?)];
        for (l, _) in ends {
            self.touched(l);
        }
        let ends = ends.map(|e| keys.one(e));
        let curve = a.must(at)?;
        if let Some((e, touched)) = keys.edges.get(&(list, place)) {
            self.trace.extend(touched);
            return Ok(*e);
        }
        let before = std::mem::take(&mut self.trace);
        self.link = true;
        let made = self.curve(curve, list, m, false, 0);
        self.link = false;
        let mut pieces = made?;
        let mut v = [0usize; 2];
        for (slot, (l, p)) in v.iter_mut().zip(ends) {
            *slot = match keys.vertices.get(&(l, p)) {
                Some(&v) => v,
                None => {
                    let q = self.list_vertex(l, p, list, m)?;
                    let v = all.vertex(q);
                    keys.vertices.insert((l, p), v);
                    v
                }
            };
        }
        let touched = std::mem::replace(&mut self.trace, before);
        self.trace.extend(&touched);
        let edge = match (pieces.pop(), pieces.is_empty()) {
            _ if keys.points.contains(&(list, place)) => None,
            (Some(mut piece), true) => {
                let p = |i: usize| all.vertices.get(i).copied().filter(|_| v[0] != v[1]);
                self.settle_arc(&mut piece, p(v[0]).zip(p(v[1])));
                all.edges.push(Edge { piece: ranged(piece, v, &all.vertices), ends: v });
                Some(all.edges.len() - 1)
            }
            // An edge without length is only a point of the loop.
            (None, _) => None,
            _ => return out("unsupported", "composite_edge", curve),
        };
        keys.edges.insert((list, place), (edge, touched));
        Ok(edge)
    }

    /// Vertex `place` of a vertex list (502).
    fn list_vertex(&mut self, list: u32, place: i64, from: u32, m: &Mat) -> Read<P3> {
        let (d, a) = self.get(list, from)?;
        let n = a.count(0, 3)?;
        let own = self.matrix(list)?;
        match usize::try_from(place) {
            Ok(i) if d.entity_type == 502 && i >= 1 && i <= n => self.place(&a, 1 + 3 * (i - 1), &m.after(&own)),
            _ => out("malformed", "vertex", from),
        }
    }
}

/// The part of a curve between two vertices, where the curve goes on beyond them.
fn ranged(p: Piece, v: [usize; 2], vertices: &[P3]) -> Piece {
    let (Some(&a), Some(&b)) = (vertices.get(v[0]), vertices.get(v[1])) else { return p };
    if v[0] == v[1] || (dist(p.start(), a) <= LOOP_GAP_M && dist(p.end(), b) <= LOOP_GAP_M) {
        return p;
    }
    let (Some((t0, d0)), Some((t1, d1))) = (p.project(a), p.project(b)) else { return p };
    if d0 > LOOP_GAP_M || d1 > LOOP_GAP_M {
        return p;
    }
    if t0 < t1 { p.cut(t0, t1) } else { p.cut(t1, t0).map(|q| q.reversed()) }.unwrap_or(p)
}

impl Face {
    /// Settles the seams once shared edges are one: their place, or that there are only seams.
    pub fn settle_seams(&mut self, all: &Faces) {
        self.drop_seams();
        let seam = self
            .loops
            .iter()
            .find_map(|l| l.iter().find(|u| l.iter().any(|v| v.edge == u.edge && v.forward != u.forward)));
        if let Some(e) = seam.and_then(|u| all.edges.get(u.edge)) {
            self.surf.srf.start_at(&e.piece);
        }
    }

    /// Leaves out the loops where they are only the seams of a surface that is closed by itself:
    /// every edge of them is run both ways.
    fn drop_seams(&mut self) {
        let seam = |l: &Vec<Use>| l.iter().all(|u| l.iter().any(|v| v.edge == u.edge && v.forward != u.forward));
        if matches!(self.surf.natural, Natural::Whole(_)) && self.loops.iter().all(seam) {
            self.loops.clear();
            self.holes_only = true;
        }
    }
}

/// Runs a loop the other way.
pub(super) fn back(l: &mut [Use]) {
    l.reverse();
    l.iter_mut().for_each(|u| u.forward = !u.forward);
}

/// Turns a face with its loops.
pub(super) fn turn(f: &mut Face) {
    f.turned = !f.turned;
    f.loops.iter_mut().for_each(|l| back(l));
}

/// Edges and vertices of the lists of one solid that were already read.
#[derive(Default)]
struct Shared {
    edges: BTreeMap<(u32, i64), (Option<usize>, BTreeSet<u32>)>,
    vertices: BTreeMap<(u32, i64), usize>,
    /// Vertices that are the same as another.
    same: BTreeMap<(u32, i64), (u32, i64)>,
    /// Shells whose edges were looked at.
    looked: BTreeSet<u32>,
    /// Edges that are only a point.
    points: BTreeSet<(u32, i64)>,
    lost: Vec<(u32, Why)>,
}

impl Shared {
    /// The vertex that stands for `v`.
    fn one(&mut self, mut v: (u32, i64)) -> (u32, i64) {
        while let Some(&w) = self.same.get(&v) {
            // Every second step is made shorter, so that long chains are climbed once.
            if let Some(&over) = self.same.get(&w) {
                self.same.insert(v, over);
            }
            v = w;
        }
        v
    }

    fn join(&mut self, a: (u32, i64), b: (u32, i64)) {
        let (a, b) = (self.one(a), self.one(b));
        if a != b {
            self.same.insert(a, b);
        }
    }
}
