//! Merging nominal elements that describe one primitive. Spec node `GEO.CAD.NOMINAL.MERGE`.
//!
//! [`propose_merges`] groups the elements of a set (from [`super::direct`] and
//! [`super::recog`], or earlier merges) that describe the same plane, cylinder, cone, sphere,
//! torus, line, circle or point within a length and an angle tolerance, and proposes one merged
//! element per group of two or more. It only proposes: nothing is changed, and the caller decides
//! (the command is `GEO.CAD.NOMINAL.CMD`).
//!
//! # Parameters
//!
//! [`MergeParams`]: `len_tol_m` (default [`MERGE_LEN_TOL_M`] = 1e-7 m [unverified]) and
//! `ang_tol_rad` (default [`MERGE_ANG_TOL_RAD`] = 1e-9 rad [unverified]), each finite and positive,
//! else [`MergeError::BadParameter`], checked first and in that order (both bad names
//! `len_tol_m`). Then an empty input is refused ([`MergeError::EmptyInput`]), then a topology ID
//! that is a source of two input elements (or twice of one), [`MergeError::DuplicateSource`]
//! with the smallest such ID: the order below needs every element's lowest source to be its own.
//!
//! # Applied tolerances (floors at rounding resolution)
//!
//! Let `M` be the largest magnitude of any length in the input: every origin, centre and point
//! coordinate, every radius, and every bound of a `Planar` or `Axial` extent (angles excluded).
//! The decisions use `L = max(len_tol_m, 2^-47 M, 2^-1000)` and `A = max(ang_tol_rad, 2^-47)`:
//! `2^-47 = 64 u` (`u = 2^-53`) is above the rounding of the measures below, and `2^-1000` above
//! anything underflow can lose, so elements equal up to rounding are never kept apart by it. The
//! floor depends on the input set only (REQ-004) and the applied values are reported
//! ([`MergeReport::len_tol_m`], [`MergeReport::ang_tol_rad`]). When `M >= 2^256` every length is
//! first multiplied by the exact power of two `s` that puts `M s` in `[2, 4)`, so no difference or
//! product overflows; the measures are reported divided by `s` again (exact).
//!
//! # Compatibility (REQ-001, REQ-003)
//!
//! Two elements can be merged only when they have the same kind and the same material side.
//! For every kind but the plane that is the same [`NominalElement::material`]. A plane's material
//! side is its out-of-material normal ([`NominalElement::plane_normal_out_of_material`]), which
//! the [`Material`] value states relative to the placement axis: a plane with axis `+Z` and
//! `Outside` and one with axis `-Z` and `Inside` have the same side and are compared by that
//! normal. Planes whose out-of-material normals make an angle of `pi / 2` or more
//! (`n1 . n2 <= 0`) have opposite sides and are never merged, whatever the angle tolerance.
//!
//! Directions are the orthonormalised placement directions (GEO.NURBS.ANALYTIC `Placement`): the
//! axis `Z` (for a line its reference direction `X`, along which it runs); for a plane the unit
//! out-of-material normal `n` (the axis, negated for `Inside`). Angles between unit vectors are
//! `2 atan2(|a - b|, |a + b|)` (accurate near `0` and `pi`); *unsigned* means the smaller of the
//! angles to `b` and to `-b`, for primitives that do not change when the direction is reversed.
//! `dist(P, line)` is `|(P - O) x d|`. Both elements are measured against each other, so the
//! test is symmetric, and it uses placement origins and sizes only, so it is invariant under a
//! rigid motion of the whole input up to rounding. An element pair is compatible when its
//! length measure is at most `L` and its angle measure at most `A`:
//!
//! | kind | angle measure | length measure (largest of) |
//! |---|---|---|
//! | plane | signed angle of `n1`, `n2` | `|(O2 - O1) . n1|`, `|(O1 - O2) . n2|` |
//! | cylinder | unsigned angle of the axes | `dist(O2, axis 1)`, `dist(O1, axis 2)`, `|r1 - r2|` |
//! | cone | signed angle of the axes, and `|a1 - a2|` of the half-angles | `dist(O2, axis 1)`, `dist(O1, axis 2)`, `|r2 + ((O1 - O2) . Z2) tan a2 - r1|` and the same with 1 and 2 swapped |
//! | sphere | none | `|C1 - C2|`, `|r1 - r2|` |
//! | torus | unsigned angle of the axes | `|C1 - C2|`, `|R1 - R2|`, `|r1 - r2|` |
//! | line | unsigned angle of the directions | `dist(O2, line 1)`, `dist(O1, line 2)` |
//! | circle | unsigned angle of the axes | `|C1 - C2|`, `|r1 - r2|` |
//! | point | none | `|P1 - P2|` |
//!
//! A cone's radius is compared at a common height (each cone's radius evaluated at the other's
//! origin), because the radius at the placement origin depends on where the origin sits on the
//! axis; its axis is signed because it points the way the radius grows. The radial difference is
//! larger than the distance between the cone surfaces (by `1 / cos a`), so it is the stricter test.
//!
//! # Grouping (REQ-001, REQ-002, REQ-004)
//!
//! The elements are processed in ascending order of their lowest source ID (unique, see above).
//! Each joins the first group, in creation order, whose representative (its first member, the
//! lowest ID) is compatible with it; otherwise it starts a new group. An element compatible with
//! more than one representative joins the earliest and the others are reported
//! ([`GroupTie`]). The result is a function of the input set: the order of the slice never
//! matters. Members are compared with the representative only, so two members of one group can
//! be up to about `2 L` (or `2 A`) apart.
//!
//! Representatives are pairwise incompatible, so few of them lie close together; they are found
//! through an ordered grid of cells (a `BTreeMap`, no hashing) over a four-number key per kind:
//!
//! | kind | key |
//! |---|---|
//! | plane | the normal's `x`, `y`, `z` and the offset `n . O` |
//! | cylinder | the point of the axis nearest the world origin, and the radius |
//! | cone | the point of the axis nearest the world origin, and the half-angle |
//! | line | the point of the line nearest the world origin, and `0` |
//! | sphere, circle | the centre and the radius |
//! | torus | the centre and the major radius |
//! | point | the point and `0` |
//!
//! Each cell size is larger than the most a compatible pair's key coordinates can differ (`2 A`
//! for a normal component or a half-angle, `2 L + 2 A M s` for the offset, `2 L + 4 A M s` for
//! the axis point, `2 L` for a centre or a radius, against at most about `1.07 A` and `A`,
//! `L + 1.9 A M s` for offset and axis point alike, and `L`, plus rounding), so a compatible
//! representative is always in the 81 cells around the element's key. Every compatibility test is
//! counted ([`MergeReport::tests`]); more than [`MAX_PAIR_TESTS`] is refused with
//! [`MergeError::WorkLimit`] rather than run quadratically. That needs thousands of mutually
//! incompatible representatives crowded into one cell, which the key still allows for lines
//! through one point, coaxial cones of one half-angle at different axial positions, and tori that
//! differ only in the minor radius.
//!
//! # Merged element (REQ-002)
//!
//! A [`MergeProposal`] for each group of two or more, in creation order: the representative's
//! parameters and material, every member's sources in ascending order and `method =`
//! [`Method::Merged`](super::types::Method::Merged). Members that stay alone are listed in [`MergeReport::singles`]. Each other
//! member's measures against the representative are reported ([`MemberCheck`]).
//!
//! `max_deviation_m` is an upper bound on the distance from every source to the merged element's
//! parameters (REQ-002's "maximum of member deviations", extended so that it never understates):
//! the largest of the representative's own deviation and each other member's
//! [`MemberCheck::dev_bound_m`], which is
//!
//! `(own + T + A_m rho + |tan a_m - tan a_r| rho) (1 + 2^-50) + 2^-47 M`
//!
//! - `own`: the member's own `max_deviation_m` (for a recognised member a value at its samples).
//! - `T`: how far the member's placement is from the representative's surface or curve, one-sided:
//!   `|(O_m - O_r) . n_r|` (plane); `dist(O_m, axis r) + |r_m - r_r|` (cylinder);
//!   `dist(O_m, axis r)` plus the radius difference at `O_m`'s height (cone); `dist(O_m, line r)`
//!   (line); `|C_m - C_r| + |r_m - r_r|` (sphere, circle); `|C_m - C_r| + |R_m - R_r| + |r_m - r_r|`
//!   (torus); `|P_m - P_r|` (point).
//! - `A_m rho`: turning the member about its own origin onto the representative's direction moves
//!   each of its points by at most the angle times its distance from that origin; `rho` is the
//!   largest such distance over the member's extent (a box corner, a band's rim, the radius of a
//!   circle, `R + r` of a torus), infinite for an `Unbounded` or recognised (`NotDefined`) plane,
//!   cylinder, cone or line. The term is `0` when the angle is `0`, and the bound is infinite
//!   when the angle is not `0` and `rho` is infinite: no finite bound is known then.
//! - the `tan` term (cones only): the change of the radial difference along the axis.
//! - `(1 + 2^-50)` and `2^-47 M`: the rounding of the measures and of this sum.
//!
//! Translating, turning and resizing a primitive moves each point by at most the sum of these
//! amounts, and the radial difference of two coaxial cones bounds their distance, so the sum is
//! an upper bound; it is not the smallest one.
//!
//! The extent is the smallest one of its shape that contains every member's extent, expressed
//! in the representative's placement (computed and rounded, like every face extent): any member
//! `Unbounded` makes it `Unbounded`; otherwise any member `NotDefined` (sphere, torus, point,
//! recognised elements) makes it `NotDefined`; otherwise
//! - `Planar`: the box of the members' box corners `O_m + x X_m + y Y_m`, in the
//!   representative's `(x, y)`;
//! - `Axial` (cylinder, cone along `Z`, line along `X`): the range of the members' end heights;
//! - `Angular` (circle): each member's arc mapped to the representative's angle
//!   `phi = sigma t + delta` (`sigma` the sign of `Z_m . Z_r`, `delta = atan2(X_m . Y_r, X_m . X_r)`);
//!   if the arcs cover the circle, `[a0, a0 + 2 pi]` with the representative's own `a0` (or its
//!   own arc when that already spans a full turn); otherwise the circle minus its largest
//!   uncovered gap, `a0` in `[0, 2 pi)`. Equally large gaps take the one ending at the smallest
//!   angle and are reported ([`MergeProposal::arc_tie`]).
//!
//! The hull covers any gap between members (for example two coaxial bores of one radius), as a
//! plane face's box already covers its non-rectangular parts. A bound that does not fit in
//! binary64 is refused ([`MergeError::NonFinite`]).
//!
//! # Determinism and bounds (REQ-004, D0, KNP-1)
//!
//! Binary64 `+ - * /` one operation at a time (no FMA), `hypot`, `atan2` and `tan` from
//! `fid_num`, total-order comparisons, no hash containers. Memory is linear in the input (one
//! entry per element and source) plus the tie lists, whose total length is at most the test
//! count; the work is `O(n log n)` (sorting, 27 ordered-map lookups per element) plus the
//! counted tests.

use core::cmp::Ordering;
use core::f64::consts::TAU;
use core::fmt;
use std::collections::BTreeMap;

use fid_geo_nurbs::Placement;
use fid_num::NumError;

use super::types::{Extent, Material, NominalElement, NominalKind, NominalParams};
use crate::topo::{Frame, TopologyId};

/// Default length tolerance, metres [unverified].
pub const MERGE_LEN_TOL_M: f64 = 1e-7;
/// Default angle tolerance, radians [unverified].
pub const MERGE_ANG_TOL_RAD: f64 = 1e-9;
/// Most compatibility tests one call may make (`2^22`); more is [`MergeError::WorkLimit`].
pub const MAX_PAIR_TESTS: u64 = 1 << 22;
/// Relative floor of both tolerances, `2^-47 = 64 u`.
pub const REL_FLOOR: f64 = 7.105_427_357_601_002e-15;
/// Absolute floor of the length tolerance, `2^-1000` (in scaled units, see the module docs).
pub const ABS_FLOOR: f64 = 9.332_636_185_032_189e-302;
/// `M` from which lengths are scaled down, `2^256`.
const SCALE_FROM: f64 = 1.157_920_892_373_162e77;

/// Merge tolerances.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MergeParams {
    /// Length tolerance, metres: finite and positive.
    pub len_tol_m: f64,
    /// Angle tolerance, radians: finite and positive.
    pub ang_tol_rad: f64,
}

impl Default for MergeParams {
    fn default() -> Self {
        MergeParams { len_tol_m: MERGE_LEN_TOL_M, ang_tol_rad: MERGE_ANG_TOL_RAD }
    }
}

/// Why no proposals were made.
#[derive(Debug, Clone, PartialEq)]
pub enum MergeError {
    /// A tolerance is not finite and positive (`name` is `len_tol_m` or `ang_tol_rad`).
    BadParameter { name: &'static str, value: f64 },
    /// No elements were given.
    EmptyInput,
    /// An element has no source. Elements built by this crate always have one, so this cannot
    /// occur; it is refused rather than assumed.
    NoSources,
    /// This topology ID (the smallest such) is a source of more than one input element, or twice
    /// of one.
    DuplicateSource { source: TopologyId },
    /// More than [`MAX_PAIR_TESTS`] compatibility tests would be needed.
    WorkLimit { limit: u64 },
    /// A value derived from the element whose lowest source is `source` (for a merged extent, the
    /// representative) is not finite: a parameter overflowed, or a merged extent bound does not
    /// fit in binary64.
    NonFinite { source: TopologyId },
}

impl MergeError {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            MergeError::BadParameter { .. } => "BadParameter",
            MergeError::EmptyInput => "EmptyInput",
            MergeError::NoSources => "NoSources",
            MergeError::DuplicateSource { .. } => "DuplicateSource",
            MergeError::WorkLimit { .. } => "WorkLimit",
            MergeError::NonFinite { .. } => "NonFinite",
        }
    }
}

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MergeError::BadParameter { name, value } => write!(f, "{name} = {value} is not finite and positive"),
            MergeError::EmptyInput => f.write_str("no elements to merge"),
            MergeError::NoSources => f.write_str("an element has no source"),
            MergeError::DuplicateSource { source } => write!(f, "{source} is a source of more than one element"),
            MergeError::WorkLimit { limit } => write!(f, "more than {limit} compatibility tests needed"),
            MergeError::NonFinite { source } => write!(f, "a value derived from element {source} is not finite"),
        }
    }
}

impl core::error::Error for MergeError {}

/// A member's measures against its group's representative (each within the applied tolerance).
#[derive(Debug, Clone, PartialEq)]
pub struct MemberCheck {
    member: TopologyId,
    len_dev_m: f64,
    ang_dev_rad: f64,
    dev_bound_m: f64,
}

impl MemberCheck {
    /// The member's lowest source ID.
    pub fn member(&self) -> &TopologyId {
        &self.member
    }

    /// The length measure of the module documentation's table, metres (computed).
    pub fn len_dev_m(&self) -> f64 {
        self.len_dev_m
    }

    /// The angle measure, radians (computed; `0` for spheres and points).
    pub fn ang_dev_rad(&self) -> f64 {
        self.ang_dev_rad
    }

    /// Upper bound on the distance from this member's sources to the representative's parameters,
    /// metres (module documentation, "Merged element"); infinite when no finite bound is known.
    pub fn dev_bound_m(&self) -> f64 {
        self.dev_bound_m
    }
}

/// One proposed merge (REQ-001, REQ-002).
#[derive(Debug, Clone, PartialEq)]
pub struct MergeProposal {
    element: NominalElement,
    members: Vec<TopologyId>,
    checks: Vec<MemberCheck>,
    arc_tie: bool,
}

impl MergeProposal {
    /// The merged element: the representative's parameters, the hull of the extents, every
    /// member's sources ascending, the largest member deviation.
    pub fn element(&self) -> &NominalElement {
        &self.element
    }

    /// The members' lowest source IDs, ascending; the first is the representative.
    pub fn members(&self) -> &[TopologyId] {
        &self.members
    }

    /// One check per member after the representative, in member order.
    pub fn checks(&self) -> &[MemberCheck] {
        &self.checks
    }

    /// A circle's arcs left two or more equally large uncovered gaps; the gap ending at the
    /// smallest angle was taken.
    pub fn arc_tie(&self) -> bool {
        self.arc_tie
    }
}

/// An element compatible with more than one group representative.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupTie {
    element: TopologyId,
    joined: TopologyId,
    also: Vec<TopologyId>,
}

impl GroupTie {
    /// The element's lowest source ID.
    pub fn element(&self) -> &TopologyId {
        &self.element
    }

    /// The representative of the group it joined (the earliest).
    pub fn joined(&self) -> &TopologyId {
        &self.joined
    }

    /// The other compatible representatives, ascending.
    pub fn also(&self) -> &[TopologyId] {
        &self.also
    }
}

/// The result of [`propose_merges`].
#[derive(Debug, Clone, PartialEq)]
pub struct MergeReport {
    proposals: Vec<MergeProposal>,
    singles: Vec<TopologyId>,
    ties: Vec<GroupTie>,
    len_tol_m: f64,
    ang_tol_rad: f64,
    tests: u64,
}

impl MergeReport {
    /// One proposal per group of two or more, by ascending representative.
    pub fn proposals(&self) -> &[MergeProposal] {
        &self.proposals
    }

    /// Lowest source IDs of the elements no other element merges with, ascending.
    pub fn singles(&self) -> &[TopologyId] {
        &self.singles
    }

    /// Elements that were compatible with more than one representative, ascending.
    pub fn ties(&self) -> &[GroupTie] {
        &self.ties
    }

    /// The length tolerance applied, metres (`len_tol_m` or a floor above it).
    pub fn len_tol_m(&self) -> f64 {
        self.len_tol_m
    }

    /// The angle tolerance applied, radians (`ang_tol_rad` or the floor `2^-47`).
    pub fn ang_tol_rad(&self) -> f64 {
        self.ang_tol_rad
    }

    /// Compatibility tests made.
    pub fn tests(&self) -> u64 {
        self.tests
    }
}

// ---------------------------------------------------------------- entry point

/// Proposes merges of the elements that describe one primitive (module documentation).
pub fn propose_merges(elements: &[NominalElement], params: MergeParams) -> Result<MergeReport, MergeError> {
    check_params(params)?;
    if elements.is_empty() {
        return Err(MergeError::EmptyInput);
    }
    let mut lows: Vec<&TopologyId> = Vec::with_capacity(elements.len());
    for e in elements {
        lows.push(e.sources().iter().min().ok_or(MergeError::NoSources)?);
    }
    let mut all: Vec<&TopologyId> = elements.iter().flat_map(|e| e.sources().iter()).collect();
    all.sort_unstable();
    for w in all.windows(2) {
        if w[0] == w[1] {
            return Err(MergeError::DuplicateSource { source: w[0].clone() });
        }
    }
    let mut order: Vec<usize> = (0..elements.len()).collect();
    order.sort_unstable_by(|&a, &b| lows[a].cmp(lows[b]));

    let mut m = 0.0_f64;
    for (e, low) in elements.iter().zip(&lows) {
        m = tmax(m, magnitude(e).ok_or_else(|| non_finite(low))?);
    }
    let s = scale_for(m);
    let ms = m * s;
    let len_s = tmax(tmax(params.len_tol_m * s, REL_FLOOR * ms), ABS_FLOOR);
    let ang = tmax(params.ang_tol_rad, REL_FLOOR);
    let cells = Cells {
        normal: 2.0 * ang,
        offset: 2.0 * len_s + 2.0 * (ang * ms),
        axis: 2.0 * len_s + 4.0 * (ang * ms),
        centre: 2.0 * len_s,
    };

    let mut geos = Vec::with_capacity(elements.len());
    for (e, low) in elements.iter().zip(&lows) {
        geos.push(geo(e, s, &cells).map_err(|_| non_finite(low))?);
    }

    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut checks: Vec<Vec<MemberCheck>> = Vec::new();
    let mut index: BTreeMap<CellKey, Vec<usize>> = BTreeMap::new();
    let mut ties = Vec::new();
    let mut tests: u64 = 0;
    for &i in &order {
        let g = &geos[i];
        let mut best: Option<(usize, Meas)> = None;
        let mut others: Vec<usize> = Vec::new();
        for n in 0..81_i64 {
            let off = [n % 3 - 1, (n / 3) % 3 - 1, (n / 9) % 3 - 1, n / 27 - 1];
            let key: [i64; 4] = core::array::from_fn(|k| g.key[k].saturating_add(off[k]));
            let Some(cell) = index.get(&(g.class, key)) else { continue };
            for &gi in cell {
                tests += 1;
                if tests > MAX_PAIR_TESTS {
                    return Err(MergeError::WorkLimit { limit: MAX_PAIR_TESTS });
                }
                let rep = groups[gi][0];
                let mm = measure(&geos[rep], g).map_err(|_| non_finite(lows[i]))?;
                if mm.len <= len_s && mm.ang <= ang {
                    match best {
                        Some((b, _)) if b < gi => others.push(gi),
                        Some((b, _)) => {
                            others.push(b);
                            best = Some((gi, mm));
                        }
                        None => best = Some((gi, mm)),
                    }
                }
            }
        }
        match best {
            Some((gi, mm)) => {
                let rep = groups[gi][0];
                let bound = dev_bound(&elements[i], &geos[rep], g, mm, s, m).map_err(|_| non_finite(lows[i]))?;
                groups[gi].push(i);
                checks[gi].push(MemberCheck {
                    member: lows[i].clone(),
                    len_dev_m: mm.len / s,
                    ang_dev_rad: mm.ang,
                    dev_bound_m: bound,
                });
                if !others.is_empty() {
                    others.sort_unstable();
                    ties.push(GroupTie {
                        element: lows[i].clone(),
                        joined: lows[groups[gi][0]].clone(),
                        also: others.iter().map(|&o| lows[groups[o][0]].clone()).collect(),
                    });
                }
            }
            None => {
                index.entry((g.class, g.key)).or_default().push(groups.len());
                groups.push(vec![i]);
                checks.push(Vec::new());
            }
        }
    }

    let mut proposals = Vec::new();
    let mut singles = Vec::new();
    for (members, checks) in groups.into_iter().zip(checks) {
        if members.len() == 1 {
            singles.push(lows[members[0]].clone());
            continue;
        }
        let mems: Vec<&NominalElement> = members.iter().map(|&k| &elements[k]).collect();
        let rep_low = lows[members[0]];
        let (extent, arc_tie) = union_extent(&mems, s).map_err(|_| non_finite(rep_low))?;
        let rep = mems[0];
        let mut sources: Vec<TopologyId> = mems.iter().flat_map(|e| e.sources().iter().cloned()).collect();
        sources.sort_unstable();
        let mut dev = rep.max_deviation_m();
        for c in &checks {
            dev = tmax(dev, c.dev_bound_m);
        }
        let element = NominalElement::merged(*rep.params(), extent, rep.material(), sources, dev);
        proposals.push(MergeProposal {
            element,
            members: members.iter().map(|&k| lows[k].clone()).collect(),
            checks,
            arc_tie,
        });
    }
    Ok(MergeReport { proposals, singles, ties, len_tol_m: len_s / s, ang_tol_rad: ang, tests })
}

fn check_params(p: MergeParams) -> Result<(), MergeError> {
    for (name, value) in [("len_tol_m", p.len_tol_m), ("ang_tol_rad", p.ang_tol_rad)] {
        if !(value.is_finite() && value > 0.0) {
            return Err(MergeError::BadParameter { name, value });
        }
    }
    Ok(())
}

fn non_finite(low: &TopologyId) -> MergeError {
    MergeError::NonFinite { source: low.clone() }
}

// ---------------------------------------------------------------- scale and keys

/// Largest magnitude of the element's lengths (module documentation), `None` if one is not
/// finite.
fn magnitude(e: &NominalElement) -> Option<f64> {
    let mut v: Vec<f64> = Vec::with_capacity(12);
    match *e.params() {
        NominalParams::Plane { frame } | NominalParams::Line { frame } => v.extend(frame.origin),
        NominalParams::Cylinder { frame, radius }
        | NominalParams::Cone { frame, radius, .. }
        | NominalParams::Sphere { frame, radius }
        | NominalParams::Circle { frame, radius } => {
            v.extend(frame.origin);
            v.push(radius);
        }
        NominalParams::Torus { frame, major_radius, minor_radius } => {
            v.extend(frame.origin);
            v.push(major_radius);
            v.push(minor_radius);
        }
        NominalParams::Point { point } => v.extend(point),
    }
    match *e.extent() {
        Extent::Planar { u, v: w } => {
            v.extend(u);
            v.extend(w);
        }
        Extent::Axial { h_min, h_max } => {
            v.push(h_min);
            v.push(h_max);
        }
        Extent::Angular { .. } | Extent::Unbounded | Extent::NotDefined => {}
    }
    let mut m = 0.0_f64;
    for x in v {
        if !x.is_finite() {
            return None;
        }
        m = tmax(m, x.abs());
    }
    Some(m)
}

/// `1`, or for `m >= 2^256` the power of two `2^-k` with `m 2^-k` in `[2, 4)`.
fn scale_for(m: f64) -> f64 {
    if m < SCALE_FROM {
        return 1.0;
    }
    // m is finite and >= 2^256, so its biased exponent e is in 1279..=2046 and k = e - 1024 in
    // 255..=1022: 2^-k is normal, with biased exponent 1023 - k in 1..=768.
    let e = (m.to_bits() >> 52) & 0x7ff;
    f64::from_bits((2047 - e) << 52)
}

/// `(class, cell)`: representatives are looked up within their own kind and side.
type CellKey = ([u8; 2], [i64; 4]);

struct Cells {
    normal: f64,
    offset: f64,
    axis: f64,
    centre: f64,
}

/// An element's directions, scaled lengths and grid key.
struct Geo {
    kind: NominalKind,
    /// `[kind, side]`: the side is the material (0 none, 1 outside, 2 inside); for a plane 1 when
    /// it has a material side (then `d` is the out-of-material normal), else 0.
    class: [u8; 2],
    o: [f64; 3],
    d: [f64; 3],
    a: f64,
    b: f64,
    half: f64,
    tan: f64,
    key: [i64; 4],
}

fn placement(frame: &Frame) -> Result<Placement, ()> {
    Placement::new(frame.origin, frame.axis, frame.ref_dir).map_err(|_| ())
}

fn geo(e: &NominalElement, s: f64, cells: &Cells) -> Result<Geo, ()> {
    let side = match e.material() {
        None => 0,
        Some(Material::Outside) => 1,
        Some(Material::Inside) => 2,
    };
    let kind = e.kind();
    let mut g = Geo {
        kind,
        class: [kind as u8, side],
        o: [0.0; 3],
        d: [0.0; 3],
        a: 0.0,
        b: 0.0,
        half: 0.0,
        tan: 0.0,
        key: [0; 4],
    };
    match *e.params() {
        NominalParams::Plane { frame } => {
            let z = placement(&frame)?.axis();
            g.d = if e.material() == Some(Material::Inside) { neg(z) } else { z };
            g.class[1] = u8::from(e.material().is_some());
            g.o = scale3(frame.origin, s);
            g.key = [
                q(g.d[0], cells.normal),
                q(g.d[1], cells.normal),
                q(g.d[2], cells.normal),
                q(dot(g.d, g.o), cells.offset),
            ];
        }
        NominalParams::Cylinder { frame, radius } => {
            g.d = placement(&frame)?.axis();
            g.o = scale3(frame.origin, s);
            g.a = radius * s;
            g.key = axis_key(g.o, g.d, cells.axis, q(g.a, cells.centre));
        }
        NominalParams::Cone { frame, radius, half_angle } => {
            g.d = placement(&frame)?.axis();
            g.o = scale3(frame.origin, s);
            g.a = radius * s;
            g.half = half_angle;
            g.tan = fid_num::f::tan(half_angle).map_err(|_| ())?;
            g.key = axis_key(g.o, g.d, cells.axis, q(half_angle, cells.normal));
        }
        NominalParams::Sphere { frame, radius } => {
            g.o = scale3(frame.origin, s);
            g.a = radius * s;
            g.key = centre_key(g.o, cells.centre, q(g.a, cells.centre));
        }
        NominalParams::Torus { frame, major_radius, minor_radius } => {
            g.d = placement(&frame)?.axis();
            g.o = scale3(frame.origin, s);
            g.a = major_radius * s;
            g.b = minor_radius * s;
            g.key = centre_key(g.o, cells.centre, q(g.a, cells.centre));
        }
        NominalParams::Line { frame } => {
            g.d = placement(&frame)?.ref_dir();
            g.o = scale3(frame.origin, s);
            g.key = axis_key(g.o, g.d, cells.axis, 0);
        }
        NominalParams::Circle { frame, radius } => {
            g.d = placement(&frame)?.axis();
            g.o = scale3(frame.origin, s);
            g.a = radius * s;
            g.key = centre_key(g.o, cells.centre, q(g.a, cells.centre));
        }
        NominalParams::Point { point } => {
            g.o = scale3(point, s);
            g.key = centre_key(g.o, cells.centre, 0);
        }
    }
    let all = [g.o[0], g.o[1], g.o[2], g.d[0], g.d[1], g.d[2], g.a, g.b, g.tan];
    if all.iter().all(|x| x.is_finite()) {
        Ok(g)
    } else {
        Err(())
    }
}

/// Cell index `trunc(x / h)` (`h > 0`, possibly infinite; `x` finite, so never NaN).
fn q(x: f64, h: f64) -> i64 {
    (x / h) as i64
}

/// The point of the line nearest the world origin, `O - (O . d) d`, quantised, then `last`.
fn axis_key(o: [f64; 3], d: [f64; 3], h: f64, last: i64) -> [i64; 4] {
    let t = dot(o, d);
    let p = [o[0] - t * d[0], o[1] - t * d[1], o[2] - t * d[2]];
    [q(p[0], h), q(p[1], h), q(p[2], h), last]
}

fn centre_key(c: [f64; 3], h: f64, last: i64) -> [i64; 4] {
    [q(c[0], h), q(c[1], h), q(c[2], h), last]
}

// ---------------------------------------------------------------- measures

/// The measures of a representative `p` and an element `e`, scaled units.
#[derive(Clone, Copy)]
struct Meas {
    /// The length measure of the module documentation's table.
    len: f64,
    /// The angle measure.
    ang: f64,
    /// `T` of the deviation bound: how far `e`'s placement is from `p`'s surface or curve.
    trans: f64,
}

fn measure(p: &Geo, e: &Geo) -> Result<Meas, NumError> {
    let (len, ang, trans) = match p.kind {
        NominalKind::Plane => {
            let to_p = dot(sub(e.o, p.o), p.d).abs();
            let len = tmax(to_p, dot(sub(p.o, e.o), e.d).abs());
            // Opposite material sides whatever the angle tolerance (REQ-003).
            let ang = if dot(p.d, e.d) > 0.0 { signed_angle(p.d, e.d)? } else { f64::INFINITY };
            (len, ang, to_p)
        }
        NominalKind::Cylinder => {
            let (de, dr) = (line_dist(e.o, p)?, (p.a - e.a).abs());
            (tmax(tmax(de, line_dist(p.o, e)?), dr), unsigned_angle(p.d, e.d)?, de + dr)
        }
        NominalKind::Cone => {
            let r_e = e.a + dot(sub(p.o, e.o), e.d) * e.tan;
            let r_p = p.a + dot(sub(e.o, p.o), p.d) * p.tan;
            let de = line_dist(e.o, p)?;
            let len = tmax(tmax(de, line_dist(p.o, e)?), tmax((r_e - p.a).abs(), (r_p - e.a).abs()));
            (len, tmax(signed_angle(p.d, e.d)?, (p.half - e.half).abs()), de + (r_p - e.a).abs())
        }
        NominalKind::Sphere => {
            let (dc, dr) = (norm(sub(p.o, e.o))?, (p.a - e.a).abs());
            (tmax(dc, dr), 0.0, dc + dr)
        }
        NominalKind::Torus => {
            let (dc, da, db) = (norm(sub(p.o, e.o))?, (p.a - e.a).abs(), (p.b - e.b).abs());
            (tmax(tmax(dc, da), db), unsigned_angle(p.d, e.d)?, (dc + da) + db)
        }
        NominalKind::Line => {
            let de = line_dist(e.o, p)?;
            (tmax(de, line_dist(p.o, e)?), unsigned_angle(p.d, e.d)?, de)
        }
        NominalKind::Circle => {
            let (dc, dr) = (norm(sub(p.o, e.o))?, (p.a - e.a).abs());
            (tmax(dc, dr), unsigned_angle(p.d, e.d)?, dc + dr)
        }
        NominalKind::Point => {
            let d = norm(sub(p.o, e.o))?;
            (d, 0.0, d)
        }
    };
    Ok(Meas { len, ang, trans })
}

/// `1 + 2^-50`.
const BOUND_UP: f64 = 1.0 + 1.0 / 1_125_899_906_842_624.0;

/// [`MemberCheck::dev_bound_m`] of member `e` (geometry `g`) against representative `p`, metres.
fn dev_bound(e: &NominalElement, p: &Geo, g: &Geo, mm: Meas, s: f64, m: f64) -> Result<f64, NumError> {
    let rho = reach(e)?;
    let mut sum = e.max_deviation_m() + mm.trans / s;
    if mm.ang > 0.0 {
        sum += mm.ang * rho;
    }
    let dtan = (g.tan - p.tan).abs();
    if dtan > 0.0 {
        sum += dtan * rho;
    }
    Ok(sum * BOUND_UP + REL_FLOOR * m)
}

/// The largest distance of a point of `e`'s extent from its own placement origin (centre),
/// metres; infinite when the extent does not bound it.
fn reach(e: &NominalElement) -> Result<f64, NumError> {
    let far = |a: f64, b: f64| tmax(a.abs(), b.abs());
    Ok(match (*e.params(), *e.extent()) {
        (_, Extent::Unbounded) => f64::INFINITY,
        (NominalParams::Plane { .. }, Extent::Planar { u, v }) => fid_num::f::hypot(far(u[0], u[1]), far(v[0], v[1]))?,
        (NominalParams::Cylinder { radius, .. }, Extent::Axial { h_min, h_max }) => {
            fid_num::f::hypot(far(h_min, h_max), radius)?
        }
        (NominalParams::Cone { radius, half_angle, .. }, Extent::Axial { h_min, h_max }) => {
            // |q - O|^2 = z^2 + (r0 + z tan a)^2 is convex in z: largest at an end.
            let t = fid_num::f::tan(half_angle)?;
            tmax(fid_num::f::hypot(h_min, radius + h_min * t)?, fid_num::f::hypot(h_max, radius + h_max * t)?)
        }
        (NominalParams::Line { .. }, Extent::Axial { h_min, h_max }) => far(h_min, h_max),
        (NominalParams::Circle { radius, .. } | NominalParams::Sphere { radius, .. }, _) => radius,
        (NominalParams::Torus { major_radius, minor_radius, .. }, _) => major_radius + minor_radius,
        (NominalParams::Point { .. }, _) => 0.0,
        _ => f64::INFINITY,
    })
}

/// Distance from `x` to the line through `l.o` along the unit `l.d`.
fn line_dist(x: [f64; 3], l: &Geo) -> Result<f64, NumError> {
    norm(cross(sub(x, l.o), l.d))
}

/// `2 atan2(|a - b|, |a + b|)` for unit `a`, `b`.
fn signed_angle(a: [f64; 3], b: [f64; 3]) -> Result<f64, NumError> {
    let d = norm(sub(a, b))?;
    let s = norm(add(a, b))?;
    Ok(2.0 * fid_num::f::atan2(d, s)?)
}

/// The smaller of the angles of `a` to `b` and to `-b`.
fn unsigned_angle(a: [f64; 3], b: [f64; 3]) -> Result<f64, NumError> {
    let d = norm(sub(a, b))?;
    let s = norm(add(a, b))?;
    let (lo, hi) = if d <= s { (d, s) } else { (s, d) };
    Ok(2.0 * fid_num::f::atan2(lo, hi)?)
}

// ---------------------------------------------------------------- merged extent

/// The hull of the members' extents in the representative's placement (`members[0]`), and
/// whether a circle's largest gap was tied.
fn union_extent(members: &[&NominalElement], s: f64) -> Result<(Extent, bool), ()> {
    let rep = members[0];
    if members.iter().any(|e| matches!(e.extent(), Extent::Unbounded)) {
        return Ok((Extent::Unbounded, false));
    }
    if members.iter().any(|e| matches!(e.extent(), Extent::NotDefined)) {
        return Ok((Extent::NotDefined, false));
    }
    let Some(rf) = rep.params().frame() else { return Ok((Extent::NotDefined, false)) };
    let rp = placement(rf)?;
    let ro = scale3(rf.origin, s);
    match *rep.extent() {
        Extent::Planar { u, v } => {
            let (mut u0, mut u1, mut v0, mut v1) = (u[0] * s, u[1] * s, v[0] * s, v[1] * s);
            for m in &members[1..] {
                let (Extent::Planar { u: mu, v: mv }, Some(mf)) = (*m.extent(), m.params().frame()) else {
                    return Ok((Extent::NotDefined, false));
                };
                let mp = placement(mf)?;
                let d = sub(scale3(mf.origin, s), ro);
                let (cx, cy) = (dot(d, rp.ref_dir()), dot(d, rp.y_dir()));
                let (xx, yx) = (dot(mp.ref_dir(), rp.ref_dir()), dot(mp.y_dir(), rp.ref_dir()));
                let (xy, yy) = (dot(mp.ref_dir(), rp.y_dir()), dot(mp.y_dir(), rp.y_dir()));
                for x in mu {
                    for y in mv {
                        let (xs, ys) = (x * s, y * s);
                        let px = (cx + xs * xx) + ys * yx;
                        let py = (cy + xs * xy) + ys * yy;
                        u0 = tmin(u0, px);
                        u1 = tmax(u1, px);
                        v0 = tmin(v0, py);
                        v1 = tmax(v1, py);
                    }
                }
            }
            let b = [u0 / s, u1 / s, v0 / s, v1 / s];
            finite(&b)?;
            Ok((Extent::Planar { u: [b[0], b[1]], v: [b[2], b[3]] }, false))
        }
        Extent::Axial { h_min, h_max } => {
            // Lines run along X; cylinders and cones along Z.
            let along = |p: &Placement| if rep.kind() == NominalKind::Line { p.ref_dir() } else { p.axis() };
            let ra = along(&rp);
            let (mut lo, mut hi) = (h_min * s, h_max * s);
            for m in &members[1..] {
                let (Extent::Axial { h_min: a, h_max: b }, Some(mf)) = (*m.extent(), m.params().frame()) else {
                    return Ok((Extent::NotDefined, false));
                };
                let mp = placement(mf)?;
                let c = dot(sub(scale3(mf.origin, s), ro), ra);
                let k = dot(along(&mp), ra);
                for h in [a, b] {
                    let z = c + (h * s) * k;
                    lo = tmin(lo, z);
                    hi = tmax(hi, z);
                }
            }
            let b = [lo / s, hi / s];
            finite(&b)?;
            Ok((Extent::Axial { h_min: b[0], h_max: b[1] }, false))
        }
        Extent::Angular { a0, a1 } => {
            let mut arcs = vec![(a0, a1 - a0)];
            for m in &members[1..] {
                let (Extent::Angular { a0: b0, a1: b1 }, Some(mf)) = (*m.extent(), m.params().frame()) else {
                    return Ok((Extent::NotDefined, false));
                };
                let mp = placement(mf)?;
                let delta = fid_num::f::atan2(dot(mp.ref_dir(), rp.y_dir()), dot(mp.ref_dir(), rp.ref_dir()))
                    .map_err(|_| ())?;
                let start = if dot(mp.axis(), rp.axis()) >= 0.0 { delta + b0 } else { delta - b1 };
                arcs.push((start, b1 - b0));
            }
            let (arc, tie) = cover_arc(a0, a1, &arcs)?;
            Ok((arc, tie))
        }
        Extent::Unbounded | Extent::NotDefined => Ok((Extent::NotDefined, false)),
    }
}

/// The smallest arc containing every `(start, length)` arc; `(a0, a1)` the representative's own.
fn cover_arc(a0: f64, a1: f64, arcs: &[(f64, f64)]) -> Result<(Extent, bool), ()> {
    if a1 - a0 >= TAU {
        return Ok((Extent::Angular { a0, a1 }, false));
    }
    let full = Extent::Angular { a0, a1: a0 + TAU };
    let mut pieces: Vec<(f64, f64)> = Vec::with_capacity(2 * arcs.len());
    for &(start, len) in arcs {
        if !(start.is_finite() && len.is_finite()) {
            return Err(());
        }
        if len >= TAU {
            return Ok((full, false));
        }
        let s0 = wrap(start);
        let e0 = s0 + len;
        if e0 <= TAU {
            pieces.push((s0, e0));
        } else {
            pieces.push((s0, TAU));
            pieces.push((0.0, e0 - TAU));
        }
    }
    pieces.sort_unstable_by(|x, y| x.0.total_cmp(&y.0).then(x.1.total_cmp(&y.1)));
    // Merged blocks on [0, 2 pi), then the gaps between them and the gap across 0.
    let mut blocks: Vec<(f64, f64)> = Vec::with_capacity(pieces.len());
    for (ps, pe) in pieces {
        match blocks.last_mut() {
            Some(last) if ps <= last.1 => last.1 = tmax(last.1, pe),
            _ => blocks.push((ps, pe)),
        }
    }
    // (gap length, angle where the gap ends).
    let mut gaps: Vec<(f64, f64)> = Vec::with_capacity(blocks.len());
    for w in blocks.windows(2) {
        gaps.push((w[1].0 - w[0].1, w[1].0));
    }
    if let (Some(first), Some(last)) = (blocks.first(), blocks.last()) {
        let across = (TAU - last.1) + first.0;
        if across > 0.0 {
            gaps.push((across, first.0));
        }
    }
    let mut best: Option<(f64, f64)> = None;
    let mut tie = false;
    for (len, end) in gaps {
        if len <= 0.0 {
            continue;
        }
        match best {
            None => best = Some((len, end)),
            Some((bl, be)) => match len.total_cmp(&bl) {
                Ordering::Greater => {
                    best = Some((len, end));
                    tie = false;
                }
                Ordering::Equal => {
                    tie = true;
                    if end < be {
                        best = Some((len, end));
                    }
                }
                Ordering::Less => {}
            },
        }
    }
    match best {
        None => Ok((full, false)),
        Some((gap, end)) => Ok((Extent::Angular { a0: end, a1: end + (TAU - gap) }, tie)),
    }
}

/// `x` reduced to `[0, 2 pi)`.
fn wrap(x: f64) -> f64 {
    let r = x - TAU * (x / TAU).floor();
    if (0.0..TAU).contains(&r) {
        r
    } else {
        0.0
    }
}

fn finite(v: &[f64]) -> Result<(), ()> {
    if v.iter().all(|x| x.is_finite()) {
        Ok(())
    } else {
        Err(())
    }
}

// ---------------------------------------------------------------- vectors

fn tmax(a: f64, b: f64) -> f64 {
    if a.total_cmp(&b) == Ordering::Less {
        b
    } else {
        a
    }
}

fn tmin(a: f64, b: f64) -> f64 {
    if a.total_cmp(&b) == Ordering::Greater {
        b
    } else {
        a
    }
}

fn scale3(v: [f64; 3], s: f64) -> [f64; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

fn neg(v: [f64; 3]) -> [f64; 3] {
    [0.0 - v[0], 0.0 - v[1], 0.0 - v[2]]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

/// `(a0 b0 + a1 b1) + a2 b2`.
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(v: [f64; 3]) -> Result<f64, NumError> {
    fid_num::f::hypot(fid_num::f::hypot(v[0], v[1])?, v[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floors_and_scale_are_exact_powers_of_two() {
        assert_eq!(REL_FLOOR.to_bits(), (1023_u64 - 47) << 52);
        assert_eq!(ABS_FLOOR.to_bits(), (1023_u64 - 1000) << 52);
        assert_eq!(SCALE_FROM.to_bits(), (1023_u64 + 256) << 52);
        assert_eq!(scale_for(f64::from_bits(SCALE_FROM.to_bits() - 1)), 1.0);
        // m = 2^256: k = 255, m 2^-255 = 2.
        assert_eq!(scale_for(SCALE_FROM) * SCALE_FROM, 2.0);
        // m = f64::MAX (exponent 1023): k = 1022, m 2^-1022 just below 4.
        let s = scale_for(f64::MAX);
        assert_eq!(s, f64::MIN_POSITIVE);
        let ms = f64::MAX * s;
        assert!((2.0..4.0).contains(&ms));
    }

    #[test]
    fn wrap_stays_in_range() {
        assert_eq!(wrap(0.0), 0.0);
        assert_eq!(wrap(TAU), 0.0);
        assert_eq!(wrap(-TAU), 0.0);
        let r = wrap(-1e-300);
        assert!((0.0..TAU).contains(&r));
        let r = wrap(1e10);
        assert!((0.0..TAU).contains(&r));
    }
}
