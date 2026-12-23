//! How far the axis of an inscribed or circumscribed cylinder can be from another one that is as good.
//! Requirement `REQ-KRN.ENV.MIC.CYL-006` and `REQ-KRN.ENV.MCC.CYL-006`.
//!
//! The `gap` of [`MicCylinder`] and [`MccCylinder`] is about the radius only. An axis can move much
//! farther than that while the radius changes by less, in a bore with few deciding points or with even
//! wear, and a position or an orientation is taken from the axis. [`mic_axis_span`] and
//! [`mcc_axis_span`] state how far.
//!
//! # What is stated
//!
//! The reported radius `r` is that of the contacts, and another point can be on the wrong side of it by the
//! fit's `max_violation`, `v`. The set `A` holds every axis whose cylinder is within `gap` of the best radius:
//! for an inscribed one no point nearer than `r - v - gap`, for a circumscribed one none farther than `r + v +
//! gap`. The reported axis has the true radius `r - v` or `r + v`, the best one is at least as good, so `A`
//! holds the best axis, the reported one, and every one that differs from the best by `gap` at most.
//!
//! For every axis of `A`:
//!
//! - its distance from the reported axis, in every plane across the reported axis that meets the
//!   points, is at most [`AxisBound::shift_m`];
//! - the same between the feet of two given points (a projected zone) with
//!   [`AxisBound::projected_shift_m`];
//! - its angle to the reported axis is at most [`AxisBound::tilt_rad`].
//!
//! These are bounds from above. They can be too large, more so when `resolved` is false, and not too small.
//!
//! **What they do not cover.** `A` is about the points that were given. The form of the surface between
//! them, the errors of the points, and for an inscribed cylinder every axis outside its trust region are
//! not in it. When `region_limited` is true `A` may go on beyond that region: the bound is then due
//! to `tr_fraction`, not to the points.
//!
//! A fit that is not proven, or a circumscribed one with an axis of `A` in another direction, has **no
//! number**: [`AxisSpan::NotProven`] with the reason.
//!
//! # Procedure
//!
//! 1. A fit with `local_optimum_only` or `suspect_axis` is `NotProven` (`fit_not_proven`). So is a search
//!    that leaves no axis at all (`no_axis_left`): `A` holds the reported one, so something is wrong.
//!    Below, `gap` stands for `gap + v`.
//! 2. **Where to look.** Inscribed: the prism of the trust region, with its facets as walls.
//!    Circumscribed: the cover of all directions of `mcc_cyl::global` shows that no direction more than
//!    the chord [`NEAR`] from the axis has an enclosing cylinder of the radius `r + gap`. (Its lower bound from
//!    a set of points is written down for radii up to `r`, and holds for any: with a point at `rho u + z D` from
//!    an axis along `D`, `|(rho u + z D) x C| <= rho + |z| h`, and `|z|` is at most the point's distance from
//!    the centroid.) If one has, or the limits run out, `NotProven` (`other_direction`, `search_limit`). An axis within `NEAR` with every
//!    point inside passes both ends of the points at less than `2.05 (r + gap)` from the reported one.
//!    Smaller chords are tried while that is quick. A fixed direction leaves the offset only.
//!
//!    The offset at mid-length `z = 0` for a chord whose angle is `a`: every direction has an enclosing
//!    radius of at least `r - gap`, which is what the fit has proven. Seen along the direction of an axis of
//!    `A`, the points lie in a circle of the radius `r + gap` about it, and in one of the radius `r + gap + h sin(a)`
//!    about the middle of the reported axis, `h` half the length. The centre of the smallest circle is within
//!    `sqrt(R^2 - (r - gap)^2)` of the centre of any circle of the radius `R` around the points, so the two
//!    are apart by no more than the sum of these.
//! 3. **Boxes** (`boxes`). Linear inequalities that every axis of `A` in a box obeys, the box around what
//!    they leave, and halves of it when that gains too little, until the inequalities are good to a
//!    tenth of the gap. The largest shift is that of the polytopes, seen in 32 directions.
//! 4. **Planes across the reported axis.** The frame of an inscribed fit is that of the start axis, at an
//!    angle `a` to the reported one. A point of another axis that is at the place `t` along the reported one
//!    is at the height `cos(a) (t - e . D)` in the frame, `e` the shift at that height: the heights
//!    are widened by `sin(a)` times the largest shift in the region, and the distance across the axis is
//!    at most `|e|`.
//!
//! D0, KNP-1.

mod boxes;

pub use boxes::{LOOSE, MAX_PROGRAMS, MAX_WORK};

use fid_num::f::{total_max, total_min};
use fid_num::{red, NumError};

use crate::axis_map::Map;
use crate::contract::{
    check_points, Constraint, FitError, FitParams, FittedFeature, Method, Normalisation, PointsView, Primitive, V3,
};
use crate::held_cyl::{self, HeldCylinder};
use crate::init;
use crate::ls_lin::projection_frame;
use crate::mcc_cyl::{global, CrossOutcome, MccCylinder};
use crate::mic_cyl::MicCylinder;
use crate::mic_tr::DIRS2;
use crate::radial::{AxisFrame, Cloud};
use boxes::{bounds, Set, SLACK};

/// Chord of the directions about the axis of a circumscribed cylinder in which its set is looked for.
pub const NEAR: f64 = 0.3;
/// A little above the largest ratio of the tangent of an angle to its chord, up to `NEAR`, and above the largest
/// `1 / cos`.
const TAN: f64 = 1.04;
const SEC: f64 = 1.05;
/// Limits of the searches for a smaller chord.
const MAX_NARROW: usize = 12;
const NARROW_CAPS: u32 = 1 << 13;
const NARROW_WORK: usize = 1 << 21;

const OP: &str = "fit.axis_span";

/// The bounds, metres and radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisBound {
    /// Largest distance between the axes over the length of the points.
    pub shift_m: f64,
    /// The same over the projected zone.
    pub projected_shift_m: Option<f64>,
    pub tilt_rad: f64,
    /// The gap in the radius that the bounds are for.
    pub gap_m: f64,
    /// The set may reach the boundary of the trust region, and go on beyond it.
    pub region_limited: bool,
    /// False when the limits ended the search: the bounds hold but are wider than they need be.
    pub resolved: bool,
    pub boxes: u32,
    pub programs: u32,
}

/// The answer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AxisSpan {
    Proven(AxisBound),
    /// No bound: `fit_not_proven`, `other_direction`, `search_limit`, `tilt` or `no_axis_left`.
    NotProven(&'static str),
}

impl AxisSpan {
    pub fn bound(&self) -> Option<&AxisBound> {
        match self {
            AxisSpan::Proven(b) => Some(b),
            AxisSpan::NotProven(_) => None,
        }
    }
}

fn num(detail: &'static str) -> FitError {
    FitError::Num(NumError::Domain { op: OP, detail })
}

/// The largest coordinate, for the rounding of the distances. The place of the reported axis has the rounding
/// of its coordinates in metres, which is more on a part far from the origin.
fn size(c: &Cloud, map: &Normalisation) -> Result<f64, FitError> {
    let mut s = total_max(c.h, map.forward_length(red::norm2(&map.centroid())?)? / 32.0)?;
    for x in &c.l {
        s = total_max(s, x.abs())?;
    }
    Ok(s)
}

/// Places along the reported axis (`p`, unit `d`): from the first to the last of `at`.
fn stations<'a>(at: impl Iterator<Item = &'a [f64]>, p: V3, d: V3) -> Result<[f64; 2], FitError> {
    let mut s = [f64::INFINITY, f64::NEG_INFINITY];
    for x in at {
        let [a, b, c] = x else { return Err(num("point")) };
        let t = red::dot(&[a - p[0], b - p[1], c - p[2]], &d)?;
        s = [total_min(s[0], t)?, total_max(s[1], t)?];
    }
    Ok(s)
}

fn answer(set: &Set<'_>, gap_m: f64, map: &Normalisation) -> Result<AxisSpan, FitError> {
    let b = bounds(set)?;
    if !b.any {
        return Ok(AxisSpan::NotProven("no_axis_left"));
    }
    let shift = |k: usize| b.shift.get(k).map(|s| map.inverse_length(*s)).transpose();
    Ok(AxisSpan::Proven(AxisBound {
        shift_m: shift(0)?.ok_or(num("target"))?,
        projected_shift_m: shift(1)?,
        // The slope against the frame bounds the angle, which is a quarter turn at most.
        tilt_rad: total_min(b.turn / (2.0 * set.cloud.h), core::f64::consts::FRAC_PI_2)?,
        gap_m,
        // The walls of a circumscribed one are proven: nothing is beyond them.
        region_limited: (set.inner || set.edge) && b.at_wall,
        resolved: b.resolved,
        boxes: b.boxes,
        programs: b.programs,
    }))
}

/// The projected zone between the feet of two points on the axis.
fn zone(p: Option<&[V3; 2]>) -> Result<(), FitError> {
    if p.is_some_and(|p| !p.iter().flatten().all(|x| x.is_finite())) {
        return Err(FitError::InvalidParams { field: "projected" });
    }
    Ok(())
}

/// The crossings of the reported axis, through `p` along the unit vector `d`, and the places between which the
/// targets lie, for step 4: over the points `q`, and over the zone. `radius` is the farthest that a crossing
/// goes from the frame axis. `None` when the axis leans too much.
#[allow(clippy::type_complexity)]
fn against(
    fr: &AxisFrame,
    cloud: &Cloud,
    q: &[f64],
    (p, d): (V3, V3),
    radius: f64,
    zone: Option<&[V3; 2]>,
) -> Result<Option<([f64; 4], Vec<[f64; 2]>)>, FitError> {
    // The reported axis in the frame, in its sense.
    let w = [p[0] - fr.mid[0], p[1] - fr.mid[1], p[2] - fr.mid[2]];
    let (pl, dl) = (
        [red::dot(&w, &fr.e1)?, red::dot(&w, &fr.e2)?, red::dot(&w, &fr.a)?],
        [red::dot(&d, &fr.e1)?, red::dot(&d, &fr.e2)?, red::dot(&d, &fr.a)?],
    );
    let (sense, cos) = (if dl[2] < 0.0 { -1.0 } else { 1.0 }, dl[2].abs());
    let sin = red::norm2(&[dl[0], dl[1]])?;
    let cross = |z: f64| [pl[0] + ((z - pl[2]) / dl[2]) * dl[0], pl[1] + ((z - pl[2]) / dl[2]) * dl[1]];
    if cos <= 0.5 {
        return Ok(None);
    }
    let (x1, x2) = (cross(-cloud.h), cross(cloud.h));
    let d = d.map(|d| sense * d);
    let mut targets = Vec::with_capacity(2);
    let mut at = vec![stations(q.chunks_exact(3), p, d)?];
    if let Some(z) = zone {
        at.push(stations(z.iter().map(|z| z.as_slice()), p, d)?);
    }
    for t in at {
        // The largest shift at a height within `far`: at most `E`, with `E <= 2 radius (1 + (far + sin E) / h)`.
        let far = total_max((pl[2] + cos * t[0]).abs(), (pl[2] + cos * t[1]).abs())?;
        let lever = 1.0 - 2.0 * radius * sin / cloud.h;
        if lever < 0.1 {
            return Ok(None);
        }
        let wide = sin * (2.0 * radius * (1.0 + far / cloud.h) / lever);
        let s = |z: f64| (z + cloud.h) / (2.0 * cloud.h);
        targets.push([s(pl[2] + cos * t[0] - wide), s(pl[2] + cos * t[1] + wide)]);
    }
    Ok(Some(([x1[0], x1[1], x2[0], x2[1]], targets)))
}

/// The bounds for the maximum inscribed cylinder `m` that `fit_mic_cylinder` gave for these points and
/// parameters. `projected` are two points on the ends of a projected zone.
///
/// # Errors
///
/// `InvalidParams` (`method`, `projected`), those of the checks of the points, and `Num`.
pub fn mic_axis_span(
    pts: &PointsView<'_>,
    params: &FitParams,
    m: &MicCylinder,
    projected: Option<[V3; 2]>,
) -> Result<AxisSpan, FitError> {
    zone(projected.as_ref())?;
    if params.method != Method::MaximumInscribed {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if m.local_optimum_only {
        return Ok(AxisSpan::NotProven("fit_not_proven"));
    }
    let FittedFeature::Cylinder { p, d, r } = m.feature else { return Err(num("feature")) };
    let (c, _) = check_points(Primitive::Cylinder, pts, &params.thresholds)?;
    let map = *c.map();
    let gap = map.forward_length(m.gap + m.max_violation)?;
    let (p, r) = (map.forward(p)?, map.forward_length(r)?);
    let zone = projected.map(|z| Ok::<_, FitError>([map.forward(z[0])?, map.forward(z[1])?])).transpose()?;
    let tr = &m.trust_region;
    let (radius, inradius) = (map.forward_length(tr.radius_m())?, map.forward_length(tr.inradius_m())?);

    if let Some(dir) = params.fixed_axis_direction() {
        // The region is a polygon in the plane through the centroid, in the frame of the projection.
        let centroid = map.centroid();
        let mut q = params.clone();
        q.constraints = vec![Constraint::ProjectionPlane { p: centroid, n: dir }];
        let (_, e1, e2) = projection_frame(&q)?;
        let (_, mut cloud) = Cloud::about(c.xyz(), (p, d), (e1, e2), pts.stop())?;
        cloud.h = total_max(cloud.h, r)?;
        let uv = tr.centre();
        let at = [map.forward_length(uv[0])?, map.forward_length(uv[1])?];
        let start = [at[0] - red::dot(&p, &e1)?, at[1] - red::dot(&p, &e2)?, 0.0, 0.0];
        let walls = DIRS2
            .iter()
            .map(|a| Ok(([a[0], a[1], 0.0, 0.0], inradius + red::dot(a, &[start[0], start[1]])?)))
            .collect::<Result<Vec<_>, FitError>>()?;
        let size = size(&cloud, &map)? + radius;
        let set = Set {
            cloud: &cloud,
            inner: true,
            level: r - gap,
            gap,
            map: Map::parallel([0.0; 4]),
            from: [0.0; 4],
            walls,
            edge: false,
            start,
            reach: radius,
            targets: vec![[0.0, 1.0]; 1 + usize::from(zone.is_some())],
            size,
        };
        return answer(&set, m.gap, &map);
    }

    let a = tr.axis().ok_or(num("region_axis"))?;
    let rows = tr.rows()?;
    let (Some(&e1), Some(&e2)) = (rows.a.first(), rows.a.get(8)) else { return Err(num("region_rows")) };
    let (frame, cloud) = Cloud::about(c.xyz(), (map.forward(tr.centre())?, a), (e1, e2), pts.stop())?;
    if cloud.h <= 0.0 {
        return Err(num("length"));
    }
    let Some((from, targets)) = against(&frame, &cloud, c.xyz(), (p, d), radius, zone.as_ref())? else {
        return Ok(AxisSpan::NotProven("tilt"));
    };
    let walls =
        DIRS2.iter().flat_map(|a| [([a[0], a[1], 0.0, 0.0], inradius), ([0.0, 0.0, a[0], a[1]], inradius)]).collect();
    let set = Set {
        cloud: &cloud,
        inner: true,
        level: r - gap,
        gap,
        map: Map::free(),
        from,
        walls,
        edge: false,
        start: [0.0; 4],
        reach: radius,
        targets,
        size: size(&cloud, &map)? + radius,
    };
    answer(&set, m.gap, &map)
}

/// The bounds for the minimum circumscribed cylinder `m` that `fit_mcc_cylinder` gave for these points and
/// parameters, as [`mic_axis_span`].
///
/// # Errors
///
/// As [`mic_axis_span`].
pub fn mcc_axis_span(
    pts: &PointsView<'_>,
    params: &FitParams,
    m: &MccCylinder,
    projected: Option<[V3; 2]>,
) -> Result<AxisSpan, FitError> {
    zone(projected.as_ref())?;
    if params.method != Method::MinimumCircumscribed {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if m.local_optimum_only || m.suspect_axis || !m.cross_check_passed {
        return Ok(AxisSpan::NotProven("fit_not_proven"));
    }
    let FittedFeature::Cylinder { p, d, r } = m.feature else { return Err(num("feature")) };
    let (c, _) = check_points(Primitive::Cylinder, pts, &params.thresholds)?;
    let map = *c.map();
    let gap = map.forward_length(m.gap + m.max_violation)?;
    let (p, r) = (map.forward(p)?, map.forward_length(r)?);
    let zone = projected.map(|z| Ok::<_, FitError>([map.forward(z[0])?, map.forward(z[1])?])).transpose()?;
    let (e1, e2) = init::basis(d)?;
    let (frame, mut cloud) = Cloud::about(c.xyz(), (p, d), (e1, e2), pts.stop())?;
    let parallel = params.fixed_axis_direction().is_some();
    let level = r + gap;
    let mut near = NEAR;
    if parallel {
        cloud.h = total_max(cloud.h, r)?;
    } else {
        if cloud.h <= 0.0 {
            return Err(num("length"));
        }
        let s = global::search_about((c.xyz(), pts.stop()), &m.contacts, r, -gap, (d, NEAR), global::MAX_CAPS)?;
        match s.outcome {
            CrossOutcome::Passed => {}
            CrossOutcome::Better => return Ok(AxisSpan::NotProven("other_direction")),
            CrossOutcome::Inconclusive => return Ok(AxisSpan::NotProven("search_limit")),
        }
        // Closer, as long as that is quick.
        let full = (NARROW_WORK / pts.len().max(1)).clamp(16, 1024) as u32;
        for _ in 0..MAX_NARROW {
            let s = global::search_limited(
                (c.xyz(), pts.stop()),
                &m.contacts,
                r,
                -gap,
                (NARROW_CAPS, full),
                (d, 0.3 * near),
            )?;
            if s.outcome != CrossOutcome::Passed {
                break;
            }
            near *= 0.3;
        }
    }
    let mut targets = vec![[0.0, 1.0]];
    if let Some(z) = &zone {
        let t = stations(z.iter().map(|z| z.as_slice()), frame.mid, d)?;
        targets.push(t.map(|t| (t + cloud.h) / (2.0 * cloud.h)));
    }
    // Step 2: the offset in the plane at mid-length, and the largest change from end to end.
    let (walls, reach) = if parallel {
        (Vec::new(), 2.05 * level)
    } else {
        let tan = TAN * near;
        let (about, least) = (level + cloud.h * tan, r - gap);
        let half = |x: f64| fid_num::f::sqrt(total_max(x * x - least * least, 0.0)?);
        let offset = SEC * (half(about)? + half(level + SLACK * r)?);
        let steep = 2.0 * cloud.h * tan;
        let walls = DIRS2
            .iter()
            .flat_map(|a| {
                let (x, y) = (0.5 * a[0], 0.5 * a[1]);
                [([-a[0], -a[1], a[0], a[1]], steep), ([x, y, x, y], offset)]
            })
            .collect();
        (walls, total_min(offset + 0.5 * steep, 2.05 * level)?)
    };
    let set = Set {
        cloud: &cloud,
        inner: false,
        level,
        gap,
        map: if parallel { Map::parallel([0.0; 4]) } else { Map::free() },
        from: [0.0; 4],
        walls,
        edge: false,
        start: [0.0; 4],
        reach,
        targets,
        size: size(&cloud, &map)? + reach,
    };
    answer(&set, m.gap, &map)
}

/// The bounds for the held cylinder `m` that `fit_held_cylinder` gave for these points: against every axis that its
/// hold allows in its region. With nothing free they are 0.
///
/// # Errors
///
/// `InvalidParams` (`projected`; `fit` when `m` is not a cylinder of these points or not where its hold puts it),
/// those of the checks of the points, and `Num`.
pub fn held_axis_span(
    pts: &PointsView<'_>,
    m: &HeldCylinder,
    projected: Option<[V3; 2]>,
) -> Result<AxisSpan, FitError> {
    zone(projected.as_ref())?;
    let (c, fr, cloud, map, _, limit) = held_cyl::place(pts, &m.hold, m.reach)?;
    let norm = *c.map();
    let zone = projected.map(|z| Ok::<_, FitError>([norm.forward(z[0])?, norm.forward(z[1])?])).transpose()?;
    let (p, radius, gap) = (norm.forward(m.point)?, norm.forward_length(m.radius)?, norm.forward_length(m.gap)?);
    // Two variables move a crossing.
    let farthest = core::f64::consts::SQRT_2 * limit;
    let Some((from, targets)) = against(&fr, &cloud, c.xyz(), (p, m.direction), farthest, zone.as_ref())? else {
        return Ok(AxisSpan::NotProven("tilt"));
    };
    let inner = m.side == held_cyl::Side::Inscribed;
    let size = size(&cloud, &norm)? + limit;
    let near = 1e-9 * size;
    let mut most = if inner { f64::INFINITY } else { 0.0 };
    for i in 0..cloud.n() {
        let rho = cloud.foot(i, &from).map_or(0.0, |ft| ft.rho);
        most = if inner { total_min(most, rho)? } else { total_max(most, rho)? };
    }
    if map.off(&from)? > near || (most - radius).abs() > near {
        return Err(FitError::InvalidParams { field: "fit" });
    }
    if map.vars() == 0 {
        return Ok(AxisSpan::Proven(AxisBound {
            shift_m: 0.0,
            projected_shift_m: zone.map(|_| 0.0),
            tilt_rad: 0.0,
            gap_m: m.gap,
            region_limited: false,
            resolved: true,
            boxes: 0,
            programs: 0,
        }));
    }
    let set = Set {
        cloud: &cloud,
        inner,
        level: if inner { radius - gap } else { radius + gap },
        gap,
        map,
        from,
        walls: Vec::new(),
        edge: true,
        start: [0.0; 4],
        reach: limit,
        targets,
        size,
    };
    answer(&set, m.gap, &norm)
}

const _: () = assert!(SLACK > 0.0);
