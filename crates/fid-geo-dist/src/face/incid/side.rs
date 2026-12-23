//! The side of a point whose foot is on an edge or a vertex that may lie off its faces (module docs of `incid`,
//! *Edges off their faces*).

use core::f64::consts::{PI, TAU};

use super::{add3, cross3, dot3, norm3, scale3, sub3, unit3, FaceIx, Incident, DEFAULT_TOL_M, MAP_TOL_M, V3};

/// Two faces meet in an edge or a knife when the sine of the angle between them is less than this.
pub(super) const FLAT: f64 = 1e-3;

/// The sum of the normals at a vertex tells a direction when it is more than this part of what is added up.
const TELLS: f64 = 1e-6;

/// A side read off the tangent cone of a vertex counts only this many gaps away from the cone.
const CLEAR: f64 = 16.0;

/// A corner of a face at the foot: a half plane at an edge, a sector at a vertex.
#[derive(Debug, Clone, Copy)]
pub(super) struct Corner {
    /// Which entry of the list of incident faces.
    pub face: usize,
    /// At an edge the direction into the face; at a vertex the sector's first side, seen from outside.
    pub from: V3,
    /// At a vertex the sector's angle, counter-clockwise from `from` about the outward normal.
    pub angle: Option<f64>,
}

/// An edge at the foot between two entries of the list.
#[derive(Debug, Clone, Copy)]
pub(super) struct Joint {
    pub faces: [usize; 2],
    /// The direction of the edge as the loop of the first face runs along it.
    pub along: V3,
    /// Whether that leads away from the vertex.
    pub leaves: bool,
    /// Set where the two faces are a knife there.
    pub knife: Option<Knife>,
}

/// Two faces that leave their edge in the same direction, so that their normals there cancel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Knife {
    /// The material runs out between them.
    Material,
    /// The space between them does: a slit.
    Slit,
    /// A step away from the edge does not tell which.
    Unsure,
}

/// What lies around a foot.
#[derive(Debug, Clone, Default)]
pub(super) struct Around {
    pub list: Vec<Incident>,
    /// Per entry its face.
    pub faces: Vec<FaceIx>,
    /// Per entry the place on the face where its normal is taken.
    pub on: Vec<V3>,
    pub corners: Vec<Corner>,
    pub joints: Vec<Joint>,
    /// Every edge at the foot is among the joints.
    pub complete: bool,
}

/// Which incident faces tell the side of a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Judge {
    /// All of them together, by the angle-weighted normal.
    All,
    /// This one alone.
    One(usize),
    /// A knife is at the foot. The point is outside or not, and the normals there do not say it.
    Told(bool),
    /// None: the side cannot be told.
    Unclear,
}

/// How the faces meet around the foot.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    /// The material is what lies inside every face.
    Convex,
    /// The material is what lies inside any face.
    Concave,
    Mixed,
    Unknown,
}

impl Around {
    fn normal(&self, i: usize) -> Option<V3> {
        self.list.get(i).map(|x| x.normal)
    }

    pub fn has_knife(&self) -> bool {
        self.joints.iter().any(|j| j.knife.is_some())
    }

    fn shape(&self) -> Shape {
        if !self.complete {
            return Shape::Unknown;
        }
        let (mut convex, mut concave) = (false, false);
        for j in &self.joints {
            match j.knife {
                Some(Knife::Material) => convex = true,
                Some(Knife::Slit) => concave = true,
                Some(Knife::Unsure) => return Shape::Unknown,
                None => {}
            }
            if j.knife.is_some() {
                continue;
            }
            let (Some(a), Some(b), Some(t)) = (self.normal(j.faces[0]), self.normal(j.faces[1]), unit3(j.along)) else {
                return Shape::Unknown;
            };
            // `a x t` leads into the first face; it falls behind the second one where the edge is convex.
            let s = dot3(cross3(a, t), b);
            if s < -FLAT {
                convex = true;
            } else if s > FLAT {
                concave = true;
            } else if s.is_nan() || dot3(a, b) < 0.0 {
                return Shape::Unknown;
            }
        }
        match (convex, concave) {
            (true, false) => Shape::Convex,
            (false, true) => Shape::Concave,
            (true, true) => Shape::Mixed,
            (false, false) => Shape::Unknown,
        }
    }

    fn weighted(&self, v: V3) -> f64 {
        weighted(&self.list, v)
    }

    /// The largest distance of the foot from one of the faces.
    pub fn gap(&self) -> f64 {
        self.list.iter().fold(0.0, |g, i| if i.gap_m > g { i.gap_m } else { g })
    }

    /// How far `p` is beyond each face itself.
    fn beyond(&self, p: V3) -> Vec<f64> {
        self.list.iter().zip(&self.on).map(|(i, on)| dot3(sub3(p, *on), i.normal)).collect()
    }

    /// Whether `p` lies outside of the faces around `foot`.
    pub fn outside(&self, p: V3, foot: V3) -> Option<bool> {
        let beyond = self.beyond(p);
        match (beyond.iter().any(|s| *s > 0.0), beyond.iter().any(|s| *s < 0.0)) {
            (true, false) => Some(true),
            (false, true) => Some(false),
            (false, false) => None,
            (true, true) => match self.shape() {
                Shape::Convex => Some(true),
                Shape::Concave => Some(false),
                Shape::Mixed => self.of_the_cone(sub3(p, foot), self.gap()),
                Shape::Unknown => None,
            },
        }
    }

    /// Whether a wall cuts the others off where a place on them lies behind it, on its outer side if `outside`.
    pub fn cuts(&self, outside: bool) -> Option<bool> {
        match self.shape() {
            Shape::Convex => Some(outside),
            Shape::Concave => Some(!outside),
            Shape::Mixed | Shape::Unknown => None,
        }
    }

    /// The entry that tells most clearly that `v` leads outside (or inside).
    pub fn clearest(&self, v: V3, outside: bool) -> Option<usize> {
        let mut best: Option<(f64, usize)> = None;
        for (k, i) in self.list.iter().enumerate() {
            let s = if outside { dot3(v, i.normal) } else { 0.0 - dot3(v, i.normal) };
            if s > 0.0 && best.is_none_or(|b| s > b.0) {
                best = Some((s, k));
            }
        }
        best.map(|b| b.1)
    }

    fn nearest(&self, p: V3, foot: V3, outside: bool, over: bool) -> Option<usize> {
        let v = sub3(p, foot);
        let agrees = |s: f64| if outside { s > 0.0 } else { s < 0.0 };
        let mut best: Option<(f64, usize)> = None;
        for (k, (i, b)) in self.list.iter().zip(self.beyond(p)).enumerate() {
            let s = dot3(v, i.normal);
            let fits = agrees(s) && agrees(b) && (!over || self.is_over(k, v));
            // Over a face the nearest one counts, otherwise the one that tells the side most clearly.
            if fits && best.is_none_or(|(d, _)| if over { s.abs() < d } else { s.abs() > d }) {
                best = Some((s.abs(), k));
            }
        }
        best.map(|(_, k)| k)
    }

    /// Which faces tell the side of `p`, whose foot is `foot`.
    pub fn judge(&self, p: V3, foot: V3) -> Judge {
        let v = sub3(p, foot);
        if v == [0.0; 3] || self.list.len() < 2 {
            return Judge::All;
        }
        if self.has_knife() {
            return self.past_a_knife(v);
        }
        let gap = self.gap();
        // Edges on their faces to rounding: the foot is the nearest point, and all normals together are right.
        let unclear = if gap > DEFAULT_TOL_M { Judge::Unclear } else { Judge::All };
        let Some(outside) = self.outside(p, foot) else { return unclear };
        let w = self.weighted(v);
        let all = if outside { w > 0.0 } else { w < 0.0 };
        if all && gap <= DEFAULT_TOL_M {
            return Judge::All;
        }
        if let Some(k) = self.nearest(p, foot, outside, true) {
            return Judge::One(k);
        }
        if all {
            return Judge::All;
        }
        self.nearest(p, foot, outside, false).map_or(unclear, Judge::One)
    }

    /// The side where a knife is at the foot. Material that runs out there is thinner than any distance, so its
    /// edge is the nearest place of outer points only, and a slit's edge of inner points.
    fn past_a_knife(&self, v: V3) -> Judge {
        let gap = self.gap();
        if norm3(v).is_none_or(|d| d <= CLEAR * gap + DEFAULT_TOL_M) {
            return Judge::Unclear;
        }
        match self.shape() {
            Shape::Convex => Judge::Told(true),
            Shape::Concave => Judge::Told(false),
            Shape::Mixed => self.of_the_cone(v, gap).map_or(Judge::Unclear, Judge::Told),
            Shape::Unknown => Judge::Unclear,
        }
    }

    /// The list where [`Judge::Told`] is the side. At a vertex the normals together can still tell a direction;
    /// where they cancel it is that in which they do so more and more as the angle becomes 0: ahead of the knife.
    pub fn at_the_knife(&self) -> Vec<Incident> {
        if !cancel(&self.list, TELLS) {
            return self.list.clone();
        }
        let ahead = self.joints.iter().filter_map(|j| {
            let into = cross3(self.normal(j.faces[0])?, unit3(j.along)?);
            match j.knife? {
                Knife::Material => Some(scale3(into, -1.0)),
                Knife::Slit => Some(into),
                Knife::Unsure => None,
            }
        });
        match unit3(ahead.fold([0.0; 3], add3)) {
            Some(normal) => vec![Incident { normal, angle: PI, fallback: false, gap_m: self.gap() }],
            None => self.list.clone(),
        }
    }

    /// Whether `v` from the foot leads to a place over the face of entry `k`, not beside it.
    fn is_over(&self, k: usize, v: V3) -> bool {
        let Some(n) = self.normal(k) else { return false };
        let flat = sub3(v, scale3(n, dot3(v, n)));
        self.corners.iter().filter(|c| c.face == k).any(|c| match c.angle {
            None => unit3(c.from).is_some_and(|d| dot3(flat, d) > MAP_TOL_M),
            Some(angle) => norm3(flat).is_some_and(|r| r > MAP_TOL_M) && in_sector(n, c.from, angle, flat),
        })
    }

    /// Whether `v` leads out of the tangent cone of the vertex: the side at its nearest place on the cone's faces
    /// and edges. `None` nearer to the cone than [`CLEAR`] times `gap`.
    fn of_the_cone(&self, v: V3, gap: f64) -> Option<bool> {
        let (r, w) = (norm3(v)?, self.weighted(v));
        let mut best = (r, if self.has_knife() && w.abs() <= TELLS * r { 0.0 } else { w });
        for c in &self.corners {
            let (n, angle) = (self.normal(c.face)?, c.angle?);
            let s = dot3(v, n);
            if s.abs() < best.0 && in_sector(n, c.from, angle, sub3(v, scale3(n, s))) {
                best = (s.abs(), s);
            }
        }
        for j in &self.joints {
            let t = unit3(j.along)?;
            let ray = if j.leaves { t } else { scale3(t, -1.0) };
            let m = dot3(v, ray);
            let d = norm3(sub3(v, scale3(ray, m)))?;
            if m > 0.0 && d < best.0 {
                let side = match j.knife {
                    None => dot3(v, self.normal(j.faces[0])?) + dot3(v, self.normal(j.faces[1])?),
                    Some(Knife::Material) => d,
                    Some(Knife::Slit) => 0.0 - d,
                    Some(Knife::Unsure) => 0.0,
                };
                best = (d, side);
            }
        }
        (best.0 > CLEAR * gap && best.1 != 0.0).then_some(best.1 > 0.0)
    }
}

/// Whether two faces with the outward normals `a` and `b` at their edge are a knife there.
pub(super) fn opposed(a: V3, b: V3) -> bool {
    dot3(a, b) < 0.0 && norm3(cross3(a, b)).is_some_and(|s| s <= FLAT)
}

/// Whether the angle-weighted normals add up to no more than the part `rel` of their sizes.
pub(super) fn cancel(list: &[Incident], rel: f64) -> bool {
    let sum = list.iter().fold([0.0; 3], |s, i| add3(s, scale3(i.normal, i.angle)));
    let all = list.iter().fold(0.0, |s, i| s + i.angle);
    norm3(sum).is_none_or(|x| x <= rel * all)
}

/// Above zero where the angle-weighted normal of `list` says that `v` leads outside.
pub(super) fn weighted(list: &[Incident], v: V3) -> f64 {
    list.iter().fold(0.0, |s, i| s + i.angle * dot3(i.normal, v))
}

/// Whether `w`, in the plane of `n`, lies within `angle` counter-clockwise from `from`.
fn in_sector(n: V3, from: V3, angle: f64, w: V3) -> bool {
    let a = sub3(from, scale3(n, dot3(from, n)));
    let Ok(t) = fid_num::f::atan2(dot3(n, cross3(a, w)), dot3(a, w)) else { return false };
    let t = if t < 0.0 { t + TAU } else { t };
    t <= angle
}
