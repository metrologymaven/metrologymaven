//! Trimmed-face point classification. Spec node `GEO.CAD.TOPO.TRIM`.
//!
//! [`TrimIndex::build`] turns the trimming curves of one face (from [`derive_pcurves`], spec
//! node GEO.CAD.TOPO.PCURVE) into closed uv polylines in the face's parameter chart;
//! [`classify_uv`] says whether a parameter `(u, v)` is [`TrimClass::Inside`],
//! [`TrimClass::Outside`] or [`TrimClass::OnBoundary`] of the face, with the boundary band
//! `tol_m` given in metres (REQ-001 to REQ-005). The rules below are pinned in
//! `spec/geo/cad/topo/trim/NODE.md` (Design, amended by the review of PR 295).
//!
//! # The boundary of record
//!
//! A chart vertex is a [`ChartPoint`]: binary64 coordinates `x` plus whole periods `k`, the
//! exact real `x + k P` in each periodic direction (`P` the period). Periods are never added
//! in floating point, so lifted and copied curves meet exactly.
//!
//! - **Derived pcurves** are their PCURVE polylines, vertex for vertex.
//! - **Imported line pcurves** `o + t d` are the chord from `pcurve(t0)` to `pcurve(t1)`.
//! - **Imported NURBS pcurves** are flattened by fixed bisection at `tol_m / 4` (REQ-002 and
//!   the spec's Design): the 17 parameters `t0 + ((t1 - t0) k) / 16` (`k = 16`: `t1`), then a
//!   left-to-right stack; a chord `(L, R)` is accepted when the surface image of its uv midpoint
//!   lies within `tol_m / 4` of the surface image of the pcurve at `(t_L + t_R) * 0.5`;
//!   otherwise that parameter is inserted, at most `FLATTEN_DEPTH` = 12 levels deep
//!   ([`Undecidable::Flatten`] beyond). [`TrimIndex::build`] flattens at
//!   [`DEFAULT_FLATTEN_TOL_M`]; [`classify_uv`] re-flattens a face that has NURBS pcurves when
//!   `tol_m / 4` differs. A point classified Inside or Outside is farther than `tol_m` from the
//!   polyline's image, so farther than `3 tol_m / 4` from the pcurve's (as far as the midpoint
//!   test measures it), and cannot change side.
//! - Polylines run in the coedge's direction. In a periodic direction every coedge after the
//!   first of its loop gets `k = -floor((s - e) / P + 0.5)` (`s` its first vertex, `e` the
//!   previous coedge's last vertex, both rounded; after a pole or an apex, where the loop may go on
//!   down the opposite side, a step within `2^-20 P` of `P / 2` goes to the side where the material
//!   lies, not where rounding has it), so a loop of imported pcurves that jumps a
//!   period stays continuous; then the loop's chart offset ([`FaceChart::loop_offsets`]),
//!   `floor(offset / P + 0.5)` periods, is added.
//! - **Sphere poles.** On a sphere a vertex with `|v - (+-pi/2)| <= 2^-40` gets `v = +-pi/2`
//!   exactly (the f64 constants), so nothing of the chart lies beyond a pole.
//! - **Seams.** On a face with a periodic direction, an edge used by exactly two coedges of
//!   the face whose uses lie `k != 0` periods apart (first use's start against second use's
//!   end, `k = floor(d / P + 0.5)`) is a seam: crossed, but not boundary. On a face without a
//!   periodic direction both uses are ordinary boundary (a bridge or slit). If the two uses
//!   coincide (`k = 0`, PCURVE unwraps both to the same place, e.g. a sphere's meridian seam),
//!   and the edge lies on a period line (every vertex within `2^-40 P` of the domain start
//!   plus whole periods; otherwise the two uses are a slit, ordinary boundary on both),
//!   the second use is lifted one period to the side where the material lies: with material
//!   on the left of the first use (on the right for a `Reversed` face), going `+v` puts it at
//!   `-P` in `u`. A coincident use that does not move along the axis, or two uses that run the
//!   same way, are [`Undecidable::SeamCoincident`]. Two uses that run opposite ways must be the same
//!   curve, `k` periods apart from end to end: they are compared at the parameters of all their
//!   vertices, each interpolated linearly between its own. Two derived uses may differ by 4 times
//!   the curve tolerance in space (`|S_i| |d_i|`), a pair with an imported one by
//!   [`SEAM_GAP_M`], and neither by more than a quarter period, except where that is within
//!   the first bound (next to a pole). Any other pair is [`Undecidable::SeamCoincident`]: its
//!   ends may agree although a part of it runs a period beside the other. A slit has the face on
//!   both sides, so its two uses, one walked back on the other, cancel in every crossing count
//!   and are left out of the counted cycle like a seam's (on a doubly periodic face every
//!   coincident pair is a slit: two uses of a seam are kept a period apart by the loop that runs
//!   between them): a ball whose seam is no meridian of its surface has nothing else on its loop
//!   and is the whole sphere. The lift is carried along the loop up to the next coedge that starts at a pole or an apex (`|S_p| <= 2^-40
//!   |S_n|`), where a jump of a whole period is one point of the surface, and the loop's
//!   winding is corrected by it (with one periodic direction the winding is that of these shifts,
//!   closing step included, not PCURVE's, whose half turns may go the other way): a cone side `rim, seam up, seam down`, whose pcurves wind once
//!   ([`PcurveError::SeamWinding`]), becomes a closed rectangle. The lift only shapes
//!   [`TrimIndex::segments`]; no crossing count depends on it.
//! - **Loops far apart.** Where the segments of a face with one periodic direction spread over more than
//!   [`MAX_EXTENT_PERIODS`], every loop is moved by the periods that bring its middle nearest that of the
//!   widest loop.
//! - **Connectors.** Each coedge's last vertex is joined to the next coedge's first vertex
//!   (cyclically) unless they are identical; the closing connector of a loop that winds `w`
//!   periods goes to the first vertex plus `w` periods. A connector next to a seam coedge
//!   (a pole connector) is not boundary either. Zero-length segments are dropped.
//!
//! # Inside and outside
//!
//! - **No periodic direction:** even-odd crossing number of the ray `+u` from `q`, half-open rule
//!   (a segment counts when exactly one end has `v >= q.v` and the crossing lies right of `q`).
//! - **Two periodic directions (e.g. a torus), no loop winds and no seam:** the crossings of the
//!   same ray with the counted cycle (below) are counted over *all* chart copies together: their
//!   parity is that of the number of times the loops go round `q` in any copy, so it does not
//!   depend on which copy each loop was written in. `q` is inside when `far_end XOR (crossings
//!   odd)`; here `far_end` says whether the material is what lies outside every loop. Loops that
//!   enclose it (a patch, less its holes) have a positive signed area in total and loops that
//!   only cut windows into the whole surface a negative one, by the argument below with both
//!   directions capped at their periods.
//! - **Two periodic directions, with a winding loop or a seam** (a tube between two circles, a
//!   fillet that runs all round, a whole torus): no ray leaves such a surface, so `q` is compared
//!   with a *reference* point `r` whose side is known: `q` is inside when `r` is, XOR the
//!   number of crossings of the counted cycle with the path from `q` along `n` to the level of
//!   `r` and then along `p` to `r` is odd. Each leg's crossings are those beyond its start less
//!   those beyond its end, over the same chart copies, by the exact predicates of the column
//!   rule. Two paths differ by closed curves on the surface, and the cycle bounds the material,
//!   so it crosses every closed curve an even number of times: the choice of path does not matter.
//!
//!   *The reference* lies on the line `p = p_r` in the middle of the widest gap between the `p`
//!   coordinates of all vertices of the cycle, so that every segment that crosses it does so
//!   clearly. In cyclic order along `n` its crossings must enter and leave the material by
//!   turns (material on the left of the curve, on the right for a `Reversed` face), each farther
//!   from the next than 4 times what moving both by the curve tolerance `e` can do
//!   (`e / |S_n| + |dn/dp| e / |S_p|` each), and the gap in `p` wider than 8 `e / |S_p|`;
//!   otherwise the face is refused ([`Undecidable::FarEnd`]). `r` is the middle of the widest
//!   gap between two crossings, inside when the first of them enters. If a path's corner falls
//!   on the cycle, two other points of the same gap are tried. A loop that winds in `n` crosses
//!   every line `p = const`, so when neither choice of `p` has a crossing nothing winds, and the
//!   rule above applies. The windings of all loops must add up to zero
//!   ([`Undecidable::Winding`]).
//! - **One periodic direction `p` (cylinder, cone, sphere, NURBS periodic in one direction):**
//!   the ray goes along the other direction `n` (`+v` for analytic surfaces). The crossings of
//!   the *counted cycle* (all chart copies `k` in `p`) above `q` are counted with the half-open
//!   rule in `p`, and `q` is inside when `far_end XOR (crossings odd)`, `far_end` saying whether
//!   the far end of the ray (band top or pole) is material. A query exactly on a connector next
//!   to a seam is inside.
//! - Every decision uses the exact predicates of [`exact`] on `x + k P`; on the boundary
//!   polylines (a vertex, a segment along the ray's cross direction, a collinear straddling
//!   segment) is [`TrimClass::OnBoundary`] exactly.
//!
//! ## The counted cycle and the far end
//!
//! Derived pcurves carry rounding: two that meet at a vertex end a few ulps apart, so near a
//! corner or a seam the polylines touch or cross themselves, and no single vertex or segment
//! says on which side the material lies. Both the counted curves and the far end are therefore
//! taken from properties of the whole boundary.
//!
//! - **The cycle** is every coedge that is not a seam use, with the connectors, before any
//!   lift. The second use of a seam is by definition the first one walked back, whole periods
//!   away: the ends of its own polyline (the same edge derived again) are not used. The two
//!   uses then cancel exactly in every crossing count and are left out, and what remains is
//!   closed modulo `P`: each connector ends where the next begins, exactly. A closed cycle
//!   splits the chart into regions of constant parity whatever its shape, so rounding can only
//!   move the regions' borders, by as much as it moves the curves, never the parity of a point
//!   farther away than that. (A pole or an apex joining the two uses of a seam needs no curve:
//!   the far end covers it.)
//! - **Net winding.** `W = sum (p_end - p_start) / P` over the cycle is a whole number (up to
//!   the rounding of the sum, checked to `2^-10`; [`Undecidable::FarEnd`] beyond). Every column
//!   crosses the cycle `W` times net towards `+p`, and each such crossing has material on its
//!   left (right for a `Reversed` face), so the material at the two ends of the ray differs by
//!   `W`: with `p = u`, `W = 1` means material at the far end and `W = -1` none; mirrored for
//!   `p = v` and for a `Reversed` face; `|W| > 1` is no face ([`Undecidable::FarEnd`]). `W`
//!   cannot be changed by moving vertices less than a quarter period.
//! - **Signed area.** With `W = 0` both ends are alike: either the loops enclose the material (a
//!   patch, a band between two loops: far end not material) or they enclose what is missing (a
//!   window in a whole surface). The area on the left of the cycle, `A = -(sum of
//!   (n_a + n_b) / 2 (p_b - p_a))` for `p = u` and its negative for `p = v`, is positive in the
//!   first case and negative in the second (mirrored for a `Reversed` face), and does not
//!   depend on where the cycle starts or which chart copy a loop lies in.
//! - **Why rounding cannot flip it.** Let `e` be a 3-D bound on how far each curve lies from its
//!   edge: the largest of [`DEFAULT_TOL_M`] and the deviations PCURVE measured (its contract
//!   checks every vertex and chord midpoint; rounding is some `10^7` times smaller). Moving a
//!   segment by `e` moves it by at most `e / |S_p|` along `p` and `e / |S_n|` along `n`, so it
//!   changes `A` by at most the integral of `|dn| e / |S_p| + |dp| e / |S_n|` along it, to first
//!   order (`e / |S_p|` is capped at `P`: two values of `p` are never farther apart modulo `P`,
//!   even at a pole). `|S_p|` falls to nothing along an edge into a pole or an apex, so a segment
//!   is halved, up to [`AREA_DEPTH`] times, until neither length changes by more than a factor of
//!   two between the ends and the middle of a piece, and the smallest of the three stands for the
//!   piece; on a cylinder, a cone and a sphere no point between has a smaller one. The far end is
//!   decided only when `|A|` exceeds 4 times the sum over the cycle, so the sign of `A` is that of
//!   the exact boundary; the factor is for the second-order terms and for tori and NURBS surfaces
//!   [unverified as a proof]. A face thinner than a few times `e` is refused
//!   ([`Undecidable::FarEnd`]).
//! - **Pieces.** With two periodic directions the seams left out leave the cycle in pieces, each in
//!   the copy of its coedges. They are joined into closed curves ([`rejoin`]): a piece is moved by the
//!   whole periods that let it begin where the piece before it ends. Counted in the copies as they
//!   come, the pieces of one curve would cross a ray an odd number of times where the curve
//!   crosses it an even number of times.
//! - **Loops that contradict each other.** On a surface that is closed by itself (a sphere, a torus, a
//!   NURBS surface that ends in points or in itself) only the direction of the loops says which side is the
//!   face. A line of constant `p` through each loop must enter and leave the material by turns, and the
//!   count must say the same of a point between two crossings; otherwise the face is refused
//!   ([`Undecidable::LoopsDisagree`]). Crossings too close together to have an order are not compared.
//! - A face whose loops hold nothing but seams and slits is the whole closed surface, and so is a
//!   sphere face without loops; a NURBS face without loops is its whole surface. Nothing is counted then: the joints of a torus's two seams
//!   are gaps of a few ulps, not curves.
//!
//! # The band (REQ-002)
//!
//! `Q = S(u, v)` at the query as given. For each boundary segment `a -> b` (approximate chart
//! coordinates `x + k P` rounded) the distance from `Q` to the surface image of the segment is
//! bounded by branch and bound over dyadic pieces of `s` in `[0, 1]`, points `a + (b - a) s`
//! (left piece first). With `m` the piece midpoint, `d = |Q - S(m)|`, `h` half the Lipschitz
//! bound of `S` along the piece (`(Lu |du| + Lv |dv|) / 2`, times `1 + 2^-20`) and the guard
//! `G` below: `d + G <= tol` is a witness (OnBoundary); `d - h - G > tol` prunes the piece; a
//! piece with `h <= rho / 2`, `rho = tol * 2^-12`, counts as OnBoundary; otherwise it is halved
//! (at most 64 levels and [`MAX_BAND_PIECES`] pieces below the roots per query, else
//! [`TrimError::Budget`]; each segment's root piece is evaluated once per assembly). Every
//! point within `tol_m` of the boundary image is therefore OnBoundary (never Inside or
//! Outside), and every point the parity decides is farther than `tol_m + D` from it.
//!
//! **The guard `G`** bounds every rounding between the real distance and the computed one:
//!
//! - evaluation of `S` at `Q` and at `m`: `2^-48 M(uv)` each for an analytic surface, with
//!   `M = |O|inf + sum |l_k|` the magnitudes of the local coordinates summed in
//!   `O + l0 X + l1 Y + l2 Z` (plane `|u| + |v|`; cylinder `2r + |v|`; cone
//!   `2|r0 + v tan a| + |v|`; sphere `3r`; torus `2(R + r) + r`). Each world coordinate is
//!   three products and three sums (`gamma_6 < 2^-50` relative to `M`), the local coordinates
//!   carry at most two products and the `sin`/`cos` error (taken as 1 ulp, at most `2^-52`
//!   absolute for a value in `[-1, 1]`: REQ-KRN.NUM.FN-006 and its AC-2 self-test hold every
//!   vendored function within 1 ulp of a 200-bit oracle on the self-test inputs; that the bound
//!   holds for every input is [unverified]), together below `2^-49 M`; `2^-48` doubles it.
//!   For a NURBS surface `2^-40 (p_u + p_v + 2) (w_max / w_min) max|P|inf`: a conservative
//!   enlargement of the stability bound of convex-combination evaluation, not proven for
//!   GEO.NURBS.EVAL's algorithm [unverified].
//! - the distance: `2^-48 (|Q|inf + |S(m)|inf)` (three subtractions and two `hypot`s, each
//!   within 1 ulp by the same KRN.NUM.FN self-test bound [unverified beyond its inputs]).
//! - the uv rounding of `a + (b - a) s` and of `x + k P`: `2^-50 (Lu + Lv)(|a|inf + |b|inf)`.
//! - the period drift `D`: the chart copy `k` of the boundary is `S(x + k P)` while the band
//!   measures the base image; for an analytic surface `P` is the binary64 `TAU`, within `2^-51`
//!   of `2 pi`, and for a NURBS surface the reduction into the domain rounds by at most
//!   `2^-51 |c|`: `D = Lp 2^-51 ((kmax + 1) P + |lo_p| + |hi_p|)`, `kmax` the largest copy
//!   index of the query, `Lp` the Lipschitz bound in `p`. `|k|` is capped at `2^20`
//!   (beyond: [`TrimError::OutsideDomain`]), so `D` stays below `2^-30 Lp P`.
//!
//! **Lipschitz bounds** `Lu >= |Su|`, `Lv >= |Sv|`: plane 1, 1; cylinder `r`, 1; cone
//! `max |r0 + v tan a|` over the piece's end `v`, `hypot(1, tan a)`; sphere
//! `r (pi/2 - min |v| + 2^-50)` over the piece, at most `r` (`cos v <= pi/2 - |v|`; without it the
//! search next to a pole would halve a line that is one point), and `r`; torus
//! `R + r`, `r`; NURBS per direction the largest `p (w_ij |P_ij - P_{i-1,j}| + |w_ij - w_{i-1,j}|
//! D) / (dknot_i w_min)` (`p` the degree, `dknot_i = knot[i + p] - knot[i] > 0`), where `D` is
//! the largest distance of `P_{i-1,j}` from, and `w_min` the least weight of, the control points
//! `i - p .. i + p - 1` by `j - q .. j + q`. For `S_u = p sum_i N_{i,p-1} sum_j M_j (w_ij (P_ij -
//! S) - w_{i-1,j} (P_{i-1,j} - S)) / (dknot_i W)`; the bracket is `w_ij (P_ij - P_{i-1,j}) +
//! (w_ij - w_{i-1,j}) (P_{i-1,j} - S)`; where `N_{i,p-1} M_j` is not zero, `S` lies in the hull of
//! those control points and `W` is at least their least weight; and the sum is a mean of the
//! terms, since `N` and `M` are not negative and add up to one. Its rounding is far below the
//! inflation of the bounds.
//! `S` is evaluated with non-periodic coordinates clamped into the domain (1-Lipschitz).
//!
//! # Order of checks
//!
//! `tol_m` finite and positive ([`TrimError::BadTolerance`]); `u`, `v` finite, a non-periodic
//! coordinate inside the closed domain, a periodic one within `2^20` periods of the chart
//! ([`TrimError::OutsideDomain`]); a face whose boundary is not known
//! ([`TrimError::Undecidable`]: a failed pcurve, an incomplete loop, a flattening that does not
//! converge, windings that do not add up, more than two periods wide); a face with no
//! loops is Inside; then the exact pass, the band, the parity.
//!
//! # Determinism (D0, KNP-1)
//!
//! Binary64 `+ - * /` one operation at a time (no FMA, no `f64::min`/`max`), `floor`,
//! `hypot` from `fid_num`, trigonometry only inside GEO.NURBS; exact integer arithmetic in
//! [`exact`]; vectors and a `BTreeMap` only; every loop bounded. Nothing panics.
//!
//! [`derive_pcurves`]: super::pcurve::derive_pcurves

use core::cmp::Ordering;
use core::f64::consts::FRAC_PI_2;
use core::fmt;
use std::collections::BTreeMap;

use fid_geo_nurbs::{AnalyticSurface, NurbsSurface, Surface};

use super::geom::{Curve2, SurfaceDef};
use super::model::{Body, CoedgeIx, FaceIx, LoopIx, Sense};
use super::pcurve::{
    dist3, floor, grid, hypot, larger, pcurve_point, FaceChart, FailReason, PcurveError, Pcurves, Surf, TrimCurve,
    DEFAULT_TOL_M,
};
use super::side::{self, View};

pub mod exact;
mod near;

use exact::Shifted;
use near::{Bound, Tree};

/// Flattening tolerance of imported NURBS pcurves in [`TrimIndex::build`], metres.
pub const DEFAULT_FLATTEN_TOL_M: f64 = DEFAULT_TOL_M / 4.0;
/// Initial chords of a flattened NURBS pcurve.
pub const FLATTEN_INITIAL: usize = 16;
/// Added to `pi/2 - |v|` as a bound of `cos v`: `2^-50`, for the rounding of `v` and of `pi/2`.
const POLE_COS: f64 = 1.0 / 1_125_899_906_842_624.0;
/// Bisection depth of an imported NURBS pcurve below its initial segments.
const FLATTEN_DEPTH: u32 = 12;
/// Largest distance in space between the two uses of a seam or slit when one of them is
/// imported (metres) \[unverified as a survey of CAD writers\].
pub const SEAM_GAP_M: f64 = 1e-5;
/// Band resolution relative to `tol_m` (`2^-12`).
pub const RESOLUTION_REL: f64 = 1.0 / 4096.0;
/// Inflation of every Lipschitz bound (`1 + 2^-20`).
pub const LIPSCHITZ_INFLATE: f64 = 1.0 + 1.0 / 1_048_576.0;
/// Deepest band bisection.
pub const MAX_BAND_DEPTH: u32 = 64;
/// Most band pieces below the roots examined per classification.
pub const MAX_BAND_PIECES: usize = 1 << 16;
/// Widest face in a periodic direction, in periods.
pub const MAX_EXTENT_PERIODS: f64 = 2.0;
/// Largest chart copy index of a query.
pub const MAX_COPY: i64 = 1 << 20;
/// How near to half a period a step at a pole is a half turn, in periods.
const HALF_BAND: f64 = 1.0 / 1_048_576.0;
/// Distance from `+-pi/2` within which a sphere vertex is put on the pole (`2^-40`).
pub const POLE_SNAP: f64 = 1.0 / 1_099_511_627_776.0;

/// Segments that one look at a [`Run`] or [`RunBox`] can rule out.
const RUN: usize = 8;
/// Margin of [`Run::beyond`], far above the rounding of the few sums in it.
const RUN_REL: f64 = 1e-12;
/// Margin of [`clear_of`].
const CLEAR_REL: f64 = 1e-14;
/// `2^-48`: analytic evaluation and distance guards.
const EVAL_REL: f64 = 1.0 / 281_474_976_710_656.0;
/// `2^-40`: NURBS evaluation guard.
const NURBS_EVAL_REL: f64 = 1.0 / 1_099_511_627_776.0;
/// `2^-50`: uv rounding guard.
const UV_REL: f64 = 1.0 / 1_125_899_906_842_624.0;
/// `2^-51`: period drift.
const DRIFT_REL: f64 = 1.0 / 2_251_799_813_685_248.0;

/// A net winding this close to a whole number of periods is that number.
const WIND_SLACK: f64 = 1.0 / 1024.0;
/// Factor on the first-order area error bound of the far-end decision.
const AREA_SAFETY: f64 = 4.0;
/// Halvings of a segment in the area error bound: beyond them a piece is `2^-40` of the segment
/// and counts a whole period.
const AREA_DEPTH: u32 = 40;

const DIM: usize = 2;

// ---------------------------------------------------------------- public types

/// Where a parameter lies relative to a trimmed face (REQ-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimClass {
    Inside,
    Outside,
    OnBoundary,
}

impl TrimClass {
    /// One letter: `I`, `O`, `B`.
    pub fn letter(self) -> char {
        match self {
            TrimClass::Inside => 'I',
            TrimClass::Outside => 'O',
            TrimClass::OnBoundary => 'B',
        }
    }
}

/// Why a face's boundary is not known, so no point of it can be classified.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Undecidable {
    /// The face surface is neither analytic nor NURBS, or has no Lipschitz bound.
    NoSurface,
    /// PCURVE could not give this coedge a trimming curve (REQ-GEO.CAD.TOPO.PCURVE-003).
    PcurveFailed { coedge: CoedgeIx, reason: FailReason },
    /// The pcurve result of this coedge is missing or not a curve.
    NoPcurve { coedge: CoedgeIx },
    /// The imported pcurve could not be evaluated at its edge range.
    ImportedEval { coedge: CoedgeIx },
    /// The imported NURBS pcurve did not flatten within `tol_m / 4`.
    Flatten { coedge: CoedgeIx },
    /// A chart vertex is not finite.
    NonFinite { coedge: CoedgeIx },
    /// PCURVE gave the loop no periods (an incomplete loop).
    IncompleteLoop { r#loop: LoopIx },
    /// A loop winds around a doubly periodic surface (e.g. a torus).
    Winding { r#loop: LoopIx, periods: [i64; 2] },
    /// A seam on a doubly periodic surface.
    DoublyPeriodicSeam { coedge: CoedgeIx },
    /// The two uses of a seam coincide and the first does not move along the ray, both run the
    /// same way, or they do not run the same number of periods apart from end to end.
    SeamCoincident { coedge: CoedgeIx },
    /// The loops wind more than once in total, or enclose an area too small for the accuracy of
    /// their curves, so the far end cannot be decided.
    FarEnd,
    /// The material lies on neither or on both sides of this loop, on a surface that is closed, so
    /// that nothing else says which side is the face.
    LoopsDisagree { r#loop: LoopIx },
    /// The face spans more than [`MAX_EXTENT_PERIODS`] periods.
    ChartExtent,
}

impl Undecidable {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            Undecidable::NoSurface => "NoSurface",
            Undecidable::PcurveFailed { .. } => "PcurveFailed",
            Undecidable::NoPcurve { .. } => "NoPcurve",
            Undecidable::ImportedEval { .. } => "ImportedEval",
            Undecidable::Flatten { .. } => "Flatten",
            Undecidable::NonFinite { .. } => "NonFinite",
            Undecidable::IncompleteLoop { .. } => "IncompleteLoop",
            Undecidable::Winding { .. } => "Winding",
            Undecidable::DoublyPeriodicSeam { .. } => "DoublyPeriodicSeam",
            Undecidable::SeamCoincident { .. } => "SeamCoincident",
            Undecidable::FarEnd => "FarEnd",
            Undecidable::LoopsDisagree { .. } => "LoopsDisagree",
            Undecidable::ChartExtent => "ChartExtent",
        }
    }
}

/// Errors of this leaf.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TrimError {
    /// REQ-003: `tol_m` is not a finite positive number.
    BadTolerance { value: f64 },
    /// REQ-003: the parameter is not finite or lies outside the surface domain.
    OutsideDomain { u: f64, v: f64 },
    /// The face index is not in the body.
    UnknownFace,
    /// The pcurves were not derived from this body.
    Mismatch,
    /// The face's boundary is not known; no answer is guessed.
    Undecidable(Undecidable),
    /// The surface could not be evaluated (or a distance overflowed).
    SurfaceEval,
    /// The band search exceeded [`MAX_BAND_DEPTH`] or [`MAX_BAND_PIECES`].
    Budget,
}

impl TrimError {
    /// Stable variant name.
    pub fn code(&self) -> &'static str {
        match self {
            TrimError::BadTolerance { .. } => "BadTolerance",
            TrimError::OutsideDomain { .. } => "OutsideDomain",
            TrimError::UnknownFace => "UnknownFace",
            TrimError::Mismatch => "Mismatch",
            TrimError::Undecidable(_) => "Undecidable",
            TrimError::SurfaceEval => "SurfaceEval",
            TrimError::Budget => "Budget",
        }
    }
}

impl fmt::Display for TrimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TrimError::BadTolerance { value } => write!(f, "tolerance {value} is not finite and positive"),
            TrimError::OutsideDomain { u, v } => write!(f, "parameter ({u}, {v}) is outside the surface domain"),
            TrimError::UnknownFace => f.write_str("face is not in the body"),
            TrimError::Mismatch => f.write_str("pcurves were not derived from this body"),
            TrimError::Undecidable(r) => write!(f, "face boundary is not known: {r:?}"),
            TrimError::SurfaceEval => f.write_str("surface evaluation failed"),
            TrimError::Budget => f.write_str("boundary band search exceeded its budget"),
        }
    }
}

impl core::error::Error for TrimError {}

/// A chart vertex: the exact real `x[i] + k[i] P_i` per direction (`k` is zero in a
/// non-periodic direction).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartPoint {
    pub x: [f64; DIM],
    pub k: [i64; DIM],
}

impl ChartPoint {
    fn same(&self, o: &ChartPoint) -> bool {
        self.k == o.k && self.x[0].to_bits() == o.x[0].to_bits() && self.x[1].to_bits() == o.x[1].to_bits()
    }

    fn exact(&self, periods: &[Option<f64>; DIM]) -> [Shifted; DIM] {
        core::array::from_fn(|i| Shifted { x: self.x[i], k: self.k[i], p: periods[i].unwrap_or(0.0) })
    }

    fn approx(&self, periods: &[Option<f64>; DIM]) -> [f64; DIM] {
        core::array::from_fn(|i| match periods[i] {
            Some(p) if self.k[i] != 0 => self.x[i] + self.k[i] as f64 * p,
            _ => self.x[i],
        })
    }
}

/// One segment of a trimming polyline in the face chart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrimSeg {
    /// Exact ends.
    pub pa: ChartPoint,
    pub pb: ChartPoint,
    /// Rounded ends `x + k P` (band evaluation and bounding boxes).
    pub a: [f64; DIM],
    pub b: [f64; DIM],
    /// Position of the loop in the face's loop list.
    pub loop_ix: usize,
    /// The coedge the segment belongs to.
    pub coedge_ix: CoedgeIx,
    /// A seam or pole connector: crossed, not boundary.
    pub seam: bool,
    /// `[lo, hi]` of the rounded ends.
    pub bbox: [[f64; DIM]; 2],
}

/// How inside and outside are decided.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Rule {
    /// Even-odd with the ray `+u` (no or two periodic directions). `far_end`: what no loop
    /// encloses is material (only on a doubly periodic face, whose loops are all windows).
    EvenOdd { far_end: bool },
    /// The ray along `n`, periodic direction `p`, far end material or not.
    Column { p: usize, n: usize, far_end: bool },
    /// The path along `n`, then along `p`, to one of the points `at`, which are all material or
    /// all not (a doubly periodic face with a seam or a winding loop).
    Reference { p: usize, n: usize, at: [[f64; DIM]; 3], inside: bool },
}

#[derive(Debug, Clone, PartialEq)]
enum Src {
    /// Vertices and their edge parameters.
    Poly(Vec<[f64; DIM]>, Vec<f64>),
    Nurbs {
        curve: Curve2,
        range: [f64; 2],
        reversed: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
struct CoSrc {
    cx: CoedgeIx,
    edge: usize,
    sense: Sense,
    /// Largest 3-D distance of the curve from its edge that PCURVE measured (0 when imported).
    dev: f64,
    imported: bool,
    src: Src,
}

#[derive(Debug, Clone, PartialEq)]
struct LoopSrc {
    offset_k: [i64; DIM],
    wind: [i64; DIM],
    coedges: Vec<CoSrc>,
}

/// The surface image of a piece's midpoint, its `Lu` and half its Lipschitz bound.
type Piece = ([f64; 3], f64, f64);

/// Every [`RUN`] consecutive segments, with a bound on what is asked of each.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Run {
    /// No segment is farther than `reach` from `centre`, its own share of the guard `G` added
    /// (infinite when a segment has no root piece).
    centre: [f64; 3],
    reach: f64,
}

/// The same for the chart: the box of the rounded ends, and the largest `sa + sb` of [`clear_of`].
#[derive(Debug, Clone, Copy, PartialEq)]
struct RunBox {
    lo: [f64; DIM],
    hi: [f64; DIM],
    size: [f64; DIM],
}

/// See [`TrimIndex::reached`].
type Reach = (usize, [bool; DIM], i64);

/// The assembled boundary at one flattening tolerance.
#[derive(Debug, Clone, PartialEq)]
struct Asm {
    segments: Vec<TrimSeg>,
    /// On a periodic face: the curves whose crossings are counted (module docs), else empty.
    cycle: Vec<TrimSeg>,
    /// Periods each loop of `segments` winds.
    winds: Vec<[i64; DIM]>,
    /// Periods each coedge of `segments` was moved from its own pcurve, by loop and place in the
    /// loop; without the loop's chart offset.
    shifts: Vec<Vec<i64>>,
    roots: Vec<Option<Piece>>,
    /// The runs of `segments` in space, and of the counted curves ([`Asm::counted`]) in the chart.
    runs: Vec<Run>,
    boxes: Vec<RunBox>,
    /// Parts of either that are left out as a whole.
    run_tree: Tree<Run>,
    box_tree: Tree<RunBox>,
    lo: [f64; DIM],
    hi: [f64; DIM],
    rule: Rule,
}

impl Asm {
    /// The curves whose crossings decide the side. On a periodic face seams and slits are left
    /// out of the cycle; without a period the cycle is empty.
    fn counted(&self, per: &[Option<f64>; DIM]) -> &[TrimSeg] {
        if per == &[None, None] {
            &self.segments
        } else {
            &self.cycle
        }
    }

    /// Those of them that are not in a run of which [`clear_of`] is certain.
    fn beside<'a>(
        &'a self,
        q: &'a [Shifted; DIM],
        per: &'a [Option<f64>; DIM],
        p: usize,
        n: usize,
    ) -> impl Iterator<Item = &'a TrimSeg> {
        let clear = move |b: &RunBox| b.clear_of(q, per, p, n);
        let segs = self.counted(per);
        self.box_tree
            .left(clear, self.boxes.len())
            .filter(move |&k| self.boxes.get(k).is_some_and(|b| !clear(b)))
            .flat_map(move |k| run_of(segs, k))
    }
}

/// The items of run `k`.
fn run_of<T>(items: &[T], k: usize) -> &[T] {
    items.chunks(RUN).nth(k).unwrap_or(&[])
}

impl RunBox {
    fn of(segs: &[TrimSeg], per: &[Option<f64>; DIM]) -> RunBox {
        let mut out = RunBox { lo: [f64::INFINITY; DIM], hi: [-f64::INFINITY; DIM], size: [0.0; DIM] };
        for seg in segs {
            for i in 0..DIM {
                let ((a, sa), (b, sb)) = (rounded(&seg.pa, i, per), rounded(&seg.pb, i, per));
                out.lo[i] = -larger(larger(-out.lo[i], -a), -b);
                out.hi[i] = larger(larger(out.hi[i], a), b);
                out.size[i] = larger(out.size[i], sa + sb);
            }
        }
        out
    }

    /// [`clear_of`] holds for every segment of the run: its margin is at least that of each.
    fn clear_of(&self, q: &[Shifted; DIM], per: &[Option<f64>; DIM], p: usize, n: usize) -> bool {
        let away = |i: usize, both: bool| {
            let turn = q[i].k as f64 * per[i].unwrap_or(0.0);
            let (x, sx) = (q[i].x + turn, abs(q[i].x) + abs(turn));
            let margin = CLEAR_REL * (self.size[i] + sx);
            self.hi[i] < x - margin || (both && self.lo[i] > x + margin)
        };
        away(p, true) || away(n, false)
    }
}

impl Run {
    fn of(index: &TrimIndex, segs: &[TrimSeg], roots: &[Option<Piece>]) -> Run {
        let mut out = Run { centre: [0.0; 3], reach: 0.0 };
        let Some(centre) = roots.get(roots.len() / 2).copied().flatten().map(|r| r.0) else {
            return Run { reach: f64::INFINITY, ..out };
        };
        out.centre = centre;
        for (seg, root) in segs.iter().zip(roots) {
            if seg.seam {
                continue;
            }
            let far = root.and_then(|(sm, lu, half)| {
                Some((dist3(sm, centre)? + half) + index.root_guard(seg, sm, lu)).filter(|x| x.is_finite())
            });
            out.reach = larger(out.reach, far.unwrap_or(f64::INFINITY));
        }
        out
    }

    /// The band prunes the root of every segment of the run: with `guard` the query's share of `G`,
    /// `d >= |Q - centre| - |centre - S(m)|`, less the rounding of both distances (far below the
    /// margin).
    fn beyond(&self, big_q: [f64; 3], guard: f64, tol: f64) -> bool {
        let Some(d) = dist3(big_q, self.centre) else { return false };
        let margin = RUN_REL * ((ninf3(big_q) + ninf3(self.centre)) + (d + self.reach));
        margin.is_finite() && ((d - self.reach) - guard) - margin > tol
    }
}

/// Evaluation-error model of the surface (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq)]
enum ErrModel {
    Plane { o: f64 },
    Cylinder { o: f64, r: f64 },
    Cone { o: f64, r0: f64, ta: f64 },
    Sphere { o: f64, r: f64 },
    Torus { o: f64, big: f64, small: f64 },
    Nurbs { e: f64 },
}

/// The trimming polylines of one face in its chart, ready for [`classify_uv`].
#[derive(Debug, Clone, PartialEq)]
pub struct TrimIndex {
    face: FaceIx,
    surface: SurfaceDef,
    chart: FaceChart,
    reversed: bool,
    has_loops: bool,
    has_nurbs: bool,
    sphere: bool,
    periods: [Option<f64>; DIM],
    domain: [(f64, f64); DIM],
    lip: [f64; DIM],
    /// `(r0, tan a)` of a cone, whose `Lu` depends on `v`.
    cone: Option<(f64, f64)>,
    err: ErrModel,
    loops: Vec<LoopSrc>,
    /// The loops of the face, as in `loops`.
    loop_ids: Vec<LoopIx>,
    flat_tol: f64,
    asm: Result<Asm, Undecidable>,
}

// ---------------------------------------------------------------- helpers

fn abs(x: f64) -> f64 {
    x.abs()
}

fn ninf3(p: [f64; 3]) -> f64 {
    larger(larger(abs(p[0]), abs(p[1])), abs(p[2]))
}

fn ninf2(p: [f64; DIM]) -> f64 {
    larger(abs(p[0]), abs(p[1]))
}

fn domain_of(s: Surf<'_>) -> [(f64, f64); DIM] {
    let (du, dv) = match s {
        Surf::A(a) => a.domain(),
        Surf::N(n) => n.domain(),
    };
    [du, dv]
}

/// `S(uv)` with non-periodic coordinates clamped into the domain.
fn eval_clamped(
    s: Surf<'_>,
    periods: &[Option<f64>; DIM],
    domain: &[(f64, f64); DIM],
    uv: [f64; DIM],
) -> Result<[f64; 3], TrimError> {
    s.point(clamped(periods, domain, uv)).map_err(|_| TrimError::SurfaceEval)
}

fn clamped(periods: &[Option<f64>; DIM], domain: &[(f64, f64); DIM], uv: [f64; DIM]) -> [f64; DIM] {
    let mut c = uv;
    for (i, ci) in c.iter_mut().enumerate() {
        if periods[i].is_none() {
            let (lo, hi) = domain[i];
            if *ci < lo {
                *ci = lo;
            } else if *ci > hi {
                *ci = hi;
            }
        }
    }
    c
}

/// The Lipschitz bound of a NURBS surface in one parameter (module docs). `at` gives the control
/// point and weight at (index in this direction, index in the other); `n` and `p` are the counts and
/// degrees in that order.
fn nurbs_rate(
    knots: &[f64],
    n: [usize; DIM],
    p: [usize; DIM],
    at: &dyn Fn(usize, usize) -> Option<([f64; 3], f64)>,
) -> Option<f64> {
    let mut rate = 0.0;
    for i in 1..n[0] {
        let step = knots.get(i + p[0])? - knots.get(i)?;
        if step.is_nan() || step <= 0.0 {
            continue;
        }
        for j in 0..n[1] {
            let ((a, wa), (b, wb)) = (at(i - 1, j)?, at(i, j)?);
            let (turn, least) = if wa == wb { (0.0, wa) } else { (abs(wb - wa), wa) };
            let (mut reach, mut least) = (0.0, least);
            // The points that `S` can depend on where this difference counts.
            for k in i.saturating_sub(p[0])..n[0] {
                if k >= i + p[0] {
                    break;
                }
                for l in j.saturating_sub(p[1])..n[1] {
                    if l > j + p[1] {
                        break;
                    }
                    let (c, w) = at(k, l)?;
                    if w < least {
                        least = w;
                    }
                    if turn > 0.0 {
                        reach = larger(reach, dist3(c, a)?);
                    }
                }
            }
            rate = larger(rate, (p[0] as f64 * (wb * dist3(b, a)? + turn * reach)) / (step * least));
        }
    }
    rate.is_finite().then_some(rate)
}

fn nurbs_lip(n: &NurbsSurface) -> Option<([f64; DIM], f64)> {
    let (ctrl, weights) = (n.ctrl(), n.weights());
    let big = ctrl.iter().fold(0.0, |m, p| larger(m, ninf3(*p)));
    let ratio = match weights {
        None => 1.0,
        Some(w) => {
            let w0 = *w.first()?;
            let (mut wmin, mut wmax) = (w0, w0);
            for &x in w {
                if x.is_nan() || x <= 0.0 {
                    return None;
                }
                if x < wmin {
                    wmin = x;
                }
                if x > wmax {
                    wmax = x;
                }
            }
            wmax / wmin
        }
    };
    let ((nu, nv), pu, pv) = (n.shape(), n.degree_u(), n.degree_v());
    let of = |i: usize, j: usize| {
        let k = i * nv + j;
        Some((*ctrl.get(k)?, weights.map_or(Some(1.0), |w| w.get(k).copied())?))
    };
    let lip = [
        nurbs_rate(n.knots_u().as_slice(), [nu, nv], [pu, pv], &of)?,
        nurbs_rate(n.knots_v().as_slice(), [nv, nu], [pv, pu], &|j, i| of(i, j))?,
    ];
    let e = NURBS_EVAL_REL * ((pu + pv + 2) as f64 * ratio) * big;
    e.is_finite().then_some((lip, e))
}

/// Lipschitz bounds `[Lu, Lv]`, the cone parameters and the error model.
type SurfModel = ([f64; DIM], Option<(f64, f64)>, ErrModel);

fn surface_model(s: Surf<'_>) -> Option<SurfModel> {
    let o = |pl: &fid_geo_nurbs::Placement| ninf3(pl.origin());
    match s {
        Surf::A(a) => match a {
            AnalyticSurface::Plane(p) => Some(([1.0, 1.0], None, ErrModel::Plane { o: o(p.placement()) })),
            AnalyticSurface::Cylinder(c) => {
                Some(([c.radius(), 1.0], None, ErrModel::Cylinder { o: o(c.placement()), r: c.radius() }))
            }
            AnalyticSurface::Cone(c) => {
                let ta = fid_num::f::tan(c.half_angle()).ok()?;
                let err = ErrModel::Cone { o: o(c.placement()), r0: c.radius(), ta };
                Some(([0.0, hypot(1.0, ta)?], Some((c.radius(), ta)), err))
            }
            AnalyticSurface::Sphere(sp) => {
                Some(([sp.radius(), sp.radius()], None, ErrModel::Sphere { o: o(sp.placement()), r: sp.radius() }))
            }
            AnalyticSurface::Torus(t) => {
                let (big, small) = t.radii();
                Some(([big + small, small], None, ErrModel::Torus { o: o(t.placement()), big, small }))
            }
        },
        Surf::N(n) => nurbs_lip(n).map(|(l, e)| (l, None, ErrModel::Nurbs { e })),
    }
}

impl ErrModel {
    /// Bound on the evaluation error of `S(uv)`, metres.
    fn at(&self, uv: [f64; DIM]) -> f64 {
        let m = match *self {
            ErrModel::Plane { o } => o + (abs(uv[0]) + abs(uv[1])),
            ErrModel::Cylinder { o, r } => o + (2.0 * r + abs(uv[1])),
            ErrModel::Cone { o, r0, ta } => o + (2.0 * abs(r0 + uv[1] * ta) + abs(uv[1])),
            ErrModel::Sphere { o, r } => o + 3.0 * r,
            ErrModel::Torus { o, big, small } => o + (2.0 * (big + small) + small),
            ErrModel::Nurbs { e } => return e,
        };
        EVAL_REL * m
    }
}

// ---------------------------------------------------------------- sources and assembly

/// Flattens one imported NURBS pcurve in its coedge's direction at `flat` metres.
#[allow(clippy::too_many_arguments)]
fn flatten(
    s: Surf<'_>,
    periods: &[Option<f64>; DIM],
    domain: &[(f64, f64); DIM],
    p: &Curve2,
    range: [f64; 2],
    reversed: bool,
    coedge: CoedgeIx,
    flat: f64,
) -> Result<(Vec<[f64; DIM]>, Vec<f64>), Undecidable> {
    let at = |t: f64| pcurve_point(p, t).map_err(|_| Undecidable::ImportedEval { coedge });
    let fail = Undecidable::Flatten { coedge };
    let n = FLATTEN_INITIAL;
    let mut stack: Vec<(f64, [f64; DIM], u32)> = Vec::with_capacity(n + 2 * FLATTEN_DEPTH as usize + 1);
    // Push right to left so the left-most chord is processed first.
    for k in 0..n {
        let j = if reversed { k } else { n - k };
        let t = grid(range[0], range[1], j, n);
        stack.push((t, at(t)?, 0));
    }
    let j0 = if reversed { n } else { 0 };
    let t0 = grid(range[0], range[1], j0, n);
    let mut left = (t0, at(t0)?);
    let (mut out, mut ts) = (vec![left.1], vec![left.0]);
    while let Some((tr, uvr, depth)) = stack.pop() {
        let tm = (left.0 + tr) * 0.5;
        let mid = [(left.1[0] + uvr[0]) * 0.5, (left.1[1] + uvr[1]) * 0.5];
        let on = eval_clamped(s, periods, domain, at(tm)?).map_err(|_| fail)?;
        let chord = eval_clamped(s, periods, domain, mid).map_err(|_| fail)?;
        let d = dist3(on, chord).ok_or(fail)?;
        if d <= flat {
            out.push(uvr);
            ts.push(tr);
            left = (tr, uvr);
            continue;
        }
        if depth >= FLATTEN_DEPTH || tm == left.0 || tm == tr {
            return Err(fail);
        }
        stack.push((tr, uvr, depth + 1));
        stack.push((tm, at(tm)?, depth + 1));
    }
    Ok((out, ts))
}

/// One coedge's trimming source.
fn coedge_source(body: &Body, pcurves: &Pcurves, cx: CoedgeIx) -> Result<CoSrc, Undecidable> {
    let missing = Undecidable::NoPcurve { coedge: cx };
    let ce = body.coedge(cx).ok_or(missing)?;
    let edge = body.edge(ce.edge()).ok_or(missing)?;
    let reversed = ce.sense() == Sense::Reversed;
    let mut dev = 0.0;
    let src = match pcurves.curves.get(cx.index()).ok_or(missing)? {
        Ok(TrimCurve::Derived { uv, t, max_dev_m }) => {
            dev = *max_dev_m;
            Src::Poly(uv.clone(), t.clone())
        }
        Ok(TrimCurve::Imported(p)) => {
            let range = edge.param_range();
            if p.as_line().is_some() {
                let at = |t: f64| pcurve_point(p, t).map_err(|_| Undecidable::ImportedEval { coedge: cx });
                let (a, b) = (at(range[0])?, at(range[1])?);
                if reversed {
                    Src::Poly(vec![b, a], vec![range[1], range[0]])
                } else {
                    Src::Poly(vec![a, b], range.to_vec())
                }
            } else {
                Src::Nurbs { curve: p.clone(), range, reversed }
            }
        }
        Err(PcurveError::PcurveFailed { reason, .. }) => {
            return Err(Undecidable::PcurveFailed { coedge: cx, reason: *reason })
        }
        Err(_) => return Err(missing),
    };
    let imported = matches!(pcurves.curves.get(cx.index()), Some(Ok(TrimCurve::Imported(_))));
    Ok(CoSrc { cx, edge: ce.edge().index(), sense: ce.sense(), dev, imported, src })
}

/// A coedge's chart vertices with its coedge, edge and seam flag.
struct Part {
    pts: Vec<ChartPoint>,
    /// Edge parameters of `pts`.
    ts: Vec<f64>,
    imported: bool,
    cx: CoedgeIx,
    edge: usize,
    sense: Sense,
    seam: bool,
    /// A use of a slit: boundary, but not counted.
    slit: bool,
    /// Second use of a seam or slit: the ends of the first use, walked back, for the counted cycle.
    from: Option<ChartPoint>,
    to: Option<ChartPoint>,
}

impl Part {
    /// The chart point at edge parameter `t`, linear between the vertices.
    fn at(&self, t: f64, per: &[Option<f64>; DIM]) -> Option<[f64; DIM]> {
        let up = self.ts.first()? <= self.ts.last()?;
        // The last segment that starts at or before `t` in the direction of travel.
        let k = self.ts.partition_point(|&x| if up { x <= t } else { x >= t });
        let j = k.clamp(1, self.ts.len().checked_sub(1)?.max(1));
        let (a, b) = (self.pts.get(j - 1)?.approx(per), self.pts.get(j)?.approx(per));
        let (ta, tb) = (*self.ts.get(j - 1)?, *self.ts.get(j)?);
        if tb == ta {
            return Some(b);
        }
        let w = (t - ta) / (tb - ta);
        Some(core::array::from_fn(|i| a[i] + (b[i] - a[i]) * w))
    }
}

/// Whether every vertex lies on a period line `lo + j P` (within `2^-40 P`) in each periodic
/// direction, `lo` the domain start.
fn on_period_line(
    pts: &[ChartPoint],
    per: &[Option<f64>; DIM],
    domain: &[(f64, f64); DIM],
    periodic: &[usize],
) -> bool {
    pts.iter().all(|q| {
        let a = q.approx(per);
        periodic.iter().all(|&i| match per[i] {
            Some(p) => {
                let r = (a[i] - domain[i].0) / p;
                abs(r - floor(r + 0.5)) <= POLE_SNAP
            }
            None => true,
        })
    })
}

/// Moves whole loops by periods, so that the middle of each lies within half a period of that of the
/// widest one. Without it the loops of a sound face can be spread over more than
/// [`MAX_EXTENT_PERIODS`].
fn gather(parts: &mut [Vec<Part>], p: usize, period: f64) -> Result<(), Undecidable> {
    let reach = |row: &Vec<Part>| {
        row.iter().flat_map(|part| &part.pts).fold(None, |r: Option<(f64, f64)>, q| {
            let x = q.x[p] + q.k[p] as f64 * period;
            Some(r.map_or((x, x), |(lo, hi)| (if x < lo { x } else { lo }, larger(hi, x))))
        })
    };
    let all: Vec<_> = parts.iter().map(reach).collect();
    let (Some(lo), Some(hi)) = (
        all.iter().flatten().map(|r| r.0).reduce(|a, b| if b < a { b } else { a }),
        all.iter().flatten().map(|r| r.1).reduce(larger),
    ) else {
        return Ok(());
    };
    if hi - lo <= MAX_EXTENT_PERIODS * period {
        return Ok(());
    }
    let wide = |r: &(f64, f64)| r.1 - r.0;
    let widest = all.iter().flatten().fold(None, |w: Option<(f64, f64)>, r| match w {
        Some(b) if wide(&b) >= wide(r) => Some(b),
        _ => Some(*r),
    });
    let Some((a, b)) = widest else { return Ok(()) };
    for (row, r) in parts.iter_mut().zip(&all) {
        let Some((c, d)) = r else { continue };
        let by = round_k((((a + b) - (c + d)) * 0.5) / period).ok_or(Undecidable::ChartExtent)?;
        for q in row.iter_mut().flat_map(|part| part.pts.iter_mut()) {
            q.k[p] += by;
        }
    }
    Ok(())
}

/// Collects segments and their bounding box.
struct Emit {
    segs: Vec<TrimSeg>,
    lo: [f64; DIM],
    hi: [f64; DIM],
    per: [Option<f64>; DIM],
}

impl Emit {
    fn new(per: [Option<f64>; DIM]) -> Emit {
        Emit { segs: Vec::new(), lo: [0.0; DIM], hi: [0.0; DIM], per }
    }

    /// Lays loop `j`, its connectors included and its seam and slit uses left out when `counted`.
    fn lay(&mut self, row: &[Part], j: usize, wind: [i64; DIM], counted: bool) {
        let n = row.len();
        for (k, part) in row.iter().enumerate() {
            if !(counted && (part.seam || part.slit)) {
                for w in part.pts.windows(2) {
                    if let [a, b] = w {
                        self.push(*a, *b, j, part.cx, part.seam);
                    }
                }
            }
            let Some(nx) = row.get((k + 1) % n) else { continue };
            let (mut end, mut target) = (part.pts.last().copied(), nx.pts.first().copied());
            if counted {
                (end, target) = (part.to.or(end), nx.from.or(target));
            }
            let (Some(end), Some(mut target)) = (end, target) else { continue };
            if k + 1 == n {
                for (t, w) in target.k.iter_mut().zip(wind) {
                    *t += w;
                }
            }
            self.push(end, target, j, nx.cx, part.seam || nx.seam);
        }
    }

    fn push(&mut self, pa: ChartPoint, pb: ChartPoint, j: usize, cx: CoedgeIx, seam: bool) {
        if pa.same(&pb) {
            return;
        }
        let (a, b) = (pa.approx(&self.per), pb.approx(&self.per));
        let mut bbox = [a, a];
        let first = self.segs.is_empty();
        for i in 0..DIM {
            if b[i] < bbox[0][i] {
                bbox[0][i] = b[i];
            }
            if b[i] > bbox[1][i] {
                bbox[1][i] = b[i];
            }
            if first || bbox[0][i] < self.lo[i] {
                self.lo[i] = bbox[0][i];
            }
            if first || bbox[1][i] > self.hi[i] {
                self.hi[i] = bbox[1][i];
            }
        }
        self.segs.push(TrimSeg { pa, pb, a, b, loop_ix: j, coedge_ix: cx, seam, bbox });
    }
}

/// The way of a step by half a period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Half {
    Up,
    Down,
}

/// Whole periods in a step `d` of the azimuth: the rest is the shorter way round. At a pole or an
/// apex a step within [`HALF_BAND`] periods of half a period goes the way `half` says, not the way
/// rounding has it.
fn steps(d: f64, period: f64, half: Option<Half>) -> Option<i64> {
    let x = d / period;
    let below = floor(x);
    match half {
        Some(way) if abs((x - below) - 0.5) <= HALF_BAND => {
            // Up leaves the rest at + 1/2, down at - 1/2.
            round_k(if way == Half::Up { below } else { below + 1.0 })
        }
        _ => round_k(x),
    }
}

/// `floor(x + 0.5)` as an integer, `None` when out of range.
fn round_k(x: f64) -> Option<i64> {
    let k = floor(x + 0.5);
    (k.is_finite() && abs(k) <= 4.0 * MAX_COPY as f64).then_some(k as i64)
}

impl TrimIndex {
    /// Builds the index of `face` from the pcurves [`derive_pcurves`] gave for `body`.
    /// A face whose boundary is not known still builds; [`classify_uv`] then returns
    /// [`TrimError::Undecidable`].
    ///
    /// [`derive_pcurves`]: super::pcurve::derive_pcurves
    pub fn build(body: &Body, pcurves: &Pcurves, face: FaceIx) -> Result<TrimIndex, TrimError> {
        let f = body.face(face).ok_or(TrimError::UnknownFace)?;
        if pcurves.curves.len() != body.coedges().len() || pcurves.charts.len() != body.faces().len() {
            return Err(TrimError::Mismatch);
        }
        let chart = pcurves.charts.get(face.index()).ok_or(TrimError::Mismatch)?.clone();
        let nloops = f.loops().len();
        if chart.loop_offsets.len() != nloops || chart.loop_periods.len() != nloops {
            return Err(TrimError::Mismatch);
        }
        let mut idx = TrimIndex {
            face,
            surface: f.surface().clone(),
            chart,
            reversed: f.sense() == Sense::Reversed,
            has_loops: nloops > 0,
            has_nurbs: false,
            sphere: matches!(f.surface().as_analytic(), Some(AnalyticSurface::Sphere(_))),
            periods: [None, None],
            domain: [(0.0, 0.0); DIM],
            lip: [0.0; DIM],
            cone: None,
            err: ErrModel::Nurbs { e: 0.0 },
            loops: Vec::new(),
            loop_ids: f.loops().to_vec(),
            flat_tol: DEFAULT_FLATTEN_TOL_M,
            asm: Err(Undecidable::NoSurface),
        };
        let Some(s) = Surf::of(f.surface()) else {
            return Ok(idx);
        };
        let Some((lip, cone, err)) = surface_model(s) else {
            return Ok(idx);
        };
        idx.periods = s.periods();
        idx.domain = domain_of(s);
        idx.lip = lip;
        idx.cone = cone;
        idx.err = err;
        match idx.sources(body, pcurves) {
            Ok(loops) => {
                idx.has_nurbs = loops.iter().any(|l| l.coedges.iter().any(|c| matches!(c.src, Src::Nurbs { .. })));
                idx.loops = loops;
                idx.asm = idx.assemble(s, DEFAULT_FLATTEN_TOL_M, None);
            }
            Err(u) => idx.asm = Err(u),
        }
        Ok(idx)
    }

    /// The same index without the shortcut over runs of segments: slower, with the same answers. Only for
    /// tests that compare the two.
    #[doc(hidden)]
    pub fn without_runs(mut self) -> TrimIndex {
        if let Ok(asm) = &mut self.asm {
            for run in &mut asm.runs {
                *run = Bound::everything();
            }
            for b in &mut asm.boxes {
                *b = Bound::everything();
            }
            asm.run_tree.open();
            asm.box_tree.open();
        }
        self
    }

    fn sources(&self, body: &Body, pcurves: &Pcurves) -> Result<Vec<LoopSrc>, Undecidable> {
        let f = body.face(self.face).ok_or(Undecidable::NoSurface)?;
        let mut out = Vec::with_capacity(f.loops().len());
        for (j, &lx) in f.loops().iter().enumerate() {
            let lp = body.r#loop(lx).ok_or(Undecidable::IncompleteLoop { r#loop: lx })?;
            let mut coedges = Vec::with_capacity(lp.coedges().len());
            for &cx in lp.coedges() {
                coedges.push(coedge_source(body, pcurves, cx)?);
            }
            let wind =
                self.chart.loop_periods.get(j).copied().flatten().ok_or(Undecidable::IncompleteLoop { r#loop: lx })?;
            let off = self.chart.loop_offsets.get(j).copied().unwrap_or([0.0; DIM]);
            let mut offset_k = [0i64; DIM];
            for i in 0..DIM {
                if let Some(p) = self.periods[i] {
                    offset_k[i] = round_k(off[i] / p).ok_or(Undecidable::ChartExtent)?;
                }
            }
            out.push(LoopSrc { offset_k, wind, coedges });
        }
        Ok(out)
    }

    /// Assembles the boundary of record with NURBS pcurves flattened at `flat` metres. `far` is
    /// the far end of the column rule when it is known already (it does not depend on `flat`).
    fn assemble(&self, s: Surf<'_>, flat: f64, known: Option<Rule>) -> Result<Asm, Undecidable> {
        let per = self.periods;
        let periodic: Vec<usize> = (0..DIM).filter(|&i| per[i].is_some()).collect();
        // 1. Chart vertices per coedge.
        let mut parts: Vec<Vec<Part>> = Vec::with_capacity(self.loops.len());
        let mut winds: Vec<[i64; DIM]> = Vec::with_capacity(self.loops.len());
        for lp in &self.loops {
            let mut row: Vec<Part> = Vec::with_capacity(lp.coedges.len());
            let mut prev_end: Option<[f64; DIM]> = None;
            let mut halves: Option<Half> = None;
            for c in &lp.coedges {
                let (mut base, ts) = match &c.src {
                    Src::Poly(v, t) => (v.clone(), t.clone()),
                    Src::Nurbs { curve, range, reversed } => {
                        flatten(s, &per, &self.domain, curve, *range, *reversed, c.cx, flat)?
                    }
                };
                if self.sphere {
                    for q in base.iter_mut() {
                        for pole in [FRAC_PI_2, -FRAC_PI_2] {
                            if abs(q[1] - pole) <= POLE_SNAP {
                                q[1] = pole;
                            }
                        }
                    }
                }
                let mut kc = [0i64; DIM];
                if let (Some(e), Some(st)) = (prev_end, base.first()) {
                    for &i in &periodic {
                        if let Some(p) = per[i] {
                            kc[i] = 0 - steps(st[i] - e[i], p, halves).ok_or(Undecidable::ChartExtent)?;
                        }
                    }
                }
                let mut pts = Vec::with_capacity(base.len());
                for q in &base {
                    if !(q[0].is_finite() && q[1].is_finite()) {
                        return Err(Undecidable::NonFinite { coedge: c.cx });
                    }
                    pts.push(ChartPoint { x: *q, k: [kc[0] + lp.offset_k[0], kc[1] + lp.offset_k[1]] });
                }
                // The continuity reference excludes the loop offset, like the shift itself.
                prev_end = pts.last().map(|p| ChartPoint { x: p.x, k: kc }.approx(&per));
                halves = self.half_turn(s, &base, &periodic);
                let (seam, slit, from, to) = (false, false, None, None);
                let imported = c.imported;
                row.push(Part { pts, ts, imported, cx: c.cx, edge: c.edge, sense: c.sense, seam, slit, from, to });
            }
            // With one period the winding is that of this very chain: PCURVE's own may have taken a
            // half turn at a pole the other way.
            let mut wind = lp.wind;
            if let ([p], Some(e)) = (periodic.as_slice(), prev_end) {
                if let (Some(per), Some(first)) = (per[*p], row.first().and_then(|a| a.pts.first())) {
                    wind[*p] = 0 - steps(first.x[*p] - e[*p], per, halves).ok_or(Undecidable::ChartExtent)?;
                }
            }
            winds.push(wind);
            parts.push(row);
        }
        // 2. Seams.
        let mut lifts: Vec<Vec<i64>> = parts.iter().map(|r| vec![0; r.len()]).collect();
        if !periodic.is_empty() {
            let mut uses: BTreeMap<usize, Vec<(usize, usize)>> = BTreeMap::new();
            for (j, row) in parts.iter().enumerate() {
                for (k, part) in row.iter().enumerate() {
                    uses.entry(part.edge).or_default().push((j, k));
                }
            }
            for list in uses.values() {
                let [(ja, ka), (jb, kb)] = list.as_slice() else { continue };
                let (Some(pa), Some(pb)) =
                    (parts.get(*ja).and_then(|r| r.get(*ka)), parts.get(*jb).and_then(|r| r.get(*kb)))
                else {
                    continue;
                };
                let (Some(a0), Some(a1), Some(b1)) = (pa.pts.first(), pa.pts.last(), pb.pts.last()) else { continue };
                let (a0, a1, b1) = (a0.approx(&per), a1.approx(&per), b1.approx(&per));
                let mut away = [0i64; DIM];
                for &i in &periodic {
                    if let Some(p) = per[i] {
                        away[i] = round_k((b1[i] - a0[i]) / p).ok_or(Undecidable::ChartExtent)?;
                    }
                }
                let apart = away != [0, 0];
                if pa.sense != pb.sense
                    && !(self.beside(s, pa, pb, away) && self.beside(s, pb, pa, away.map(|k| 0 - k)))
                {
                    return Err(Undecidable::SeamCoincident { coedge: pb.cx });
                }
                // Coincident uses (k = 0) are a seam only when the edge lies on a period line
                // (every vertex of the first use within 2^-40 P of the domain start plus whole
                // periods) and the loop goes round a pole between them: otherwise they are a slit,
                // ordinary boundary on both uses.
                let slit = !apart
                    && (periodic.len() == 2
                        || !on_period_line(&pa.pts, &per, &self.domain, &periodic)
                        || (ja == jb && self.between(s, parts.get(*ja), [*ka, *kb], winds.get(*ja))?));
                if slit && pa.sense == pb.sense {
                    continue;
                }
                let lift = if apart || slit {
                    0
                } else {
                    let [pi] = periodic.as_slice() else {
                        return Err(Undecidable::DoublyPeriodicSeam { coedge: pb.cx });
                    };
                    let n = 1 - *pi;
                    let dn = a1[n] - a0[n];
                    if dn == 0.0 {
                        return Err(Undecidable::SeamCoincident { coedge: pb.cx });
                    }
                    // Material on the left of the first use: towards -u when it runs +v (p = u),
                    // towards +v when it runs +u (p = v); mirrored on a reversed face.
                    let towards_plus = if *pi == 0 { dn < 0.0 } else { dn > 0.0 };
                    if towards_plus != self.reversed {
                        1
                    } else {
                        -1
                    }
                };
                if pa.sense == pb.sense {
                    return Err(Undecidable::SeamCoincident { coedge: pb.cx });
                }
                // The second use is the first one walked back, whole periods away.
                let back =
                    |q: Option<&ChartPoint>| q.map(|q| ChartPoint { x: q.x, k: [q.k[0] + away[0], q.k[1] + away[1]] });
                let ends = (back(pa.pts.last()), back(pa.pts.first()));
                if let Some(part) = parts.get_mut(*jb).and_then(|r| r.get_mut(*kb)) {
                    (part.seam, part.slit) = (!slit, slit);
                    (part.from, part.to) = ends;
                }
                if let Some(part) = parts.get_mut(*ja).and_then(|r| r.get_mut(*ka)) {
                    (part.seam, part.slit) = (!slit, slit);
                }
                if let Some(l) = lifts.get_mut(*jb).and_then(|r| r.get_mut(*kb)) {
                    *l = lift;
                }
            }
        }
        // 3. The counted cycle (before any lift), then the segments.
        let mut cycle: Vec<TrimSeg> = Vec::new();
        let (mut span, mut winding) = (None, false);
        // Of seams and slits alone nothing is counted, their joints included.
        if !periodic.is_empty() && parts.iter().flatten().any(|part| !(part.seam || part.slit)) {
            let mut em = Emit::new(per);
            for (j, row) in parts.iter().enumerate() {
                em.lay(row, j, winds.get(j).copied().unwrap_or([0, 0]), true);
            }
            span = (!em.segs.is_empty()).then_some((em.lo, em.hi));
            cycle = em.segs;
            if periodic.len() == 2 && parts.iter().flatten().any(|part| part.seam || part.slit) {
                (winding, span) = rejoin(&mut cycle, &per)?;
            }
        }
        if let [pi] = periodic.as_slice() {
            for ((row, lift), wind) in parts.iter_mut().zip(lifts.iter_mut()).zip(winds.iter_mut()) {
                if row.iter().any(|part| part.seam) {
                    self.carry(s, row, lift, wind, *pi)?;
                }
            }
            if let Some(period) = per[*pi] {
                gather(&mut parts, *pi, period)?;
            }
            for ((row, lift), lp) in parts.iter().zip(lifts.iter_mut()).zip(&self.loops) {
                for (part, l) in row.iter().zip(lift.iter_mut()) {
                    *l = part.pts.first().map_or(0, |q| q.k[*pi] - lp.offset_k[*pi]);
                }
            }
        }
        let mut em = Emit::new(per);
        for (j, (row, wind)) in parts.iter().zip(&winds).enumerate() {
            em.lay(row, j, *wind, false);
        }
        let Emit { segs, mut lo, mut hi, .. } = em;
        for &i in &periodic {
            if let Some(p) = per[i] {
                if !segs.is_empty() && hi[i] - lo[i] > MAX_EXTENT_PERIODS * p {
                    return Err(Undecidable::ChartExtent);
                }
            }
        }
        if let Some((l, h)) = span {
            for i in 0..DIM {
                if l[i] < lo[i] {
                    lo[i] = l[i];
                }
                hi[i] = larger(hi[i], h[i]);
            }
        }
        // 4. The rule.
        let rule = match (known, periodic.as_slice()) {
            (Some(rule), _) => rule,
            (None, [p]) => {
                let (p, n) = (*p, 1 - *p);
                Rule::Column { p, n, far_end: far_end(&cycle, s, self, p, n)? }
            }
            // Seams and slits only: the whole closed surface.
            (None, [_, _]) if cycle.is_empty() => Rule::EvenOdd { far_end: self.has_loops },
            (None, [_, _]) => {
                let winds = |i: usize| self.loops.iter().map(|l| l.wind[i]).sum::<i64>() != 0;
                if winds(0) || winds(1) {
                    return Err(self.winding());
                }
                let seam = parts.iter().flatten().any(|part| part.seam || part.slit);
                let plain = !seam && self.loops.iter().all(|l| l.wind == [0, 0]);
                let found = if plain { None } else { reference(&cycle, s, self)? };
                match found {
                    Some(rule) => rule,
                    None if winding => return Err(Undecidable::FarEnd),
                    None => Rule::EvenOdd { far_end: !encloses(&cycle, s, self, 0, 1)? },
                }
            }
            _ => Rule::EvenOdd { far_end: false },
        };
        let roots: Vec<_> = segs.iter().map(|g| piece(self, s, g, 0.0, 1.0).ok()).collect();
        let runs: Vec<_> = segs.chunks(RUN).zip(roots.chunks(RUN)).map(|(g, r)| Run::of(self, g, r)).collect();
        let run_tree = Tree::of(&runs);
        let mut asm = Asm {
            segments: segs,
            cycle,
            winds,
            shifts: lifts,
            roots,
            runs,
            boxes: Vec::new(),
            run_tree,
            box_tree: Tree::of(&[]),
            lo,
            hi,
            rule,
        };
        asm.boxes = asm.counted(&per).chunks(RUN).map(|g| RunBox::of(g, &per)).collect();
        asm.box_tree = Tree::of(&asm.boxes);
        if known.is_none() {
            self.sided(s, &asm)?;
        }
        Ok(asm)
    }

    /// What a segment's root piece with midpoint image `sm` adds to the guard `G` whatever the query.
    fn root_guard(&self, seg: &TrimSeg, sm: [f64; 3], lu: f64) -> f64 {
        let coord = ninf2(seg.a) + ninf2(seg.b);
        (self.err.at(at(seg, 0.5)) + EVAL_REL * ninf3(sm)) + UV_REL * ((lu + self.lip[1]) * coord)
    }

    /// Refuses loops that contradict each other on a surface that is closed by itself (module docs).
    fn sided(&self, s: Surf<'_>, asm: &Asm) -> Result<(), Undecidable> {
        if asm.cycle.is_empty() {
            return Ok(());
        }
        let closed = self
            .reached(&asm.cycle, asm.rule)?
            .map_or(true, |(p, ..)| side::ends(&self.look(s, &asm.cycle), p, true).iter().all(Option::is_some));
        if !closed {
            // The material has an end, so the count alone decides.
            return Ok(());
        }
        match self.agree(s, asm) {
            Err(side::Fault::Disagree(j)) => {
                Err(self.loop_ids.get(j).map_or(Undecidable::FarEnd, |&l| Undecidable::LoopsDisagree { r#loop: l }))
            }
            _ => Ok(()),
        }
    }

    /// Whether the material is on its side of each loop, along a line through the loop and by the count.
    fn agree(&self, s: Surf<'_>, asm: &Asm) -> Result<(), side::Fault> {
        for b in side::loops_agree(&self.look(s, &asm.cycle))? {
            let same = match (asm.rule, b.top) {
                (Rule::Column { far_end, .. }, Some(top)) => far_end == top,
                _ => {
                    let c = count(self, asm, b.uv).map_err(|_| side::Fault::Unclear)?.ok_or(side::Fault::Unclear)?;
                    decide(self, asm, b.uv, &c).map_err(|_| side::Fault::Unclear)? == b.inside
                }
            };
            if !same {
                return Err(side::Fault::Disagree(b.place));
            }
        }
        Ok(())
    }

    /// With one period, its direction, whether the material reaches the lower and the upper end of the
    /// surface, and the net winding.
    fn reached(&self, cycle: &[TrimSeg], rule: Rule) -> Result<Option<Reach>, Undecidable> {
        let Rule::Column { p, far_end, .. } = rule else { return Ok(None) };
        let turns = net_turns(cycle, self.periods[p], p)?;
        Ok(Some((p, [far_end != (turns % 2 != 0), far_end], turns)))
    }

    fn look<'a>(&'a self, s: Surf<'a>, cycle: &'a [TrimSeg]) -> View<'a> {
        View { s, cycle, reversed: self.reversed, periods: self.periods, domain: self.domain, tol: self.curve_tol() }
    }

    /// Whether `b` runs `away` periods beside `a` at every vertex of `a` (module docs, seams).
    fn beside(&self, s: Surf<'_>, a: &Part, b: &Part, away: [i64; DIM]) -> bool {
        let near = 4.0 * self.curve_tol();
        let gap = if a.imported || b.imported { larger(near, SEAM_GAP_M) } else { near };
        if a.pts.len() != a.ts.len() || b.pts.len() != b.ts.len() {
            return false;
        }
        a.pts.iter().zip(&a.ts).all(|(p, &t)| {
            let x = p.approx(&self.periods);
            let Some(y) = b.at(t, &self.periods) else { return false };
            let Some(speed) = s.speeds(clamped(&self.periods, &self.domain, x)) else { return false };
            (0..DIM).all(|i| {
                let period = self.periods[i];
                let d = abs((y[i] - x[i]) - period.map_or(0.0, |p| away[i] as f64 * p));
                let far = speed[i] * d;
                far <= near || (far <= gap && period.is_none_or(|p| d <= 0.25 * p))
            })
        })
    }

    /// Whether the loop comes back from the first of two coincident uses to the second, or on from
    /// there to the first, without passing a pole and without winding: the edge is a slit.
    fn between(
        &self,
        s: Surf<'_>,
        row: Option<&Vec<Part>>,
        [a, b]: [usize; 2],
        wind: Option<&[i64; DIM]>,
    ) -> Result<bool, Undecidable> {
        let Some(row) = row else { return Ok(false) };
        let poles = self.poles(s, row)?;
        let free = |i: usize| poles.get(i) == Some(&false);
        Ok((a..b).all(free) || (wind == Some(&[0, 0]) && (b..row.len()).chain(0..a).all(free)))
    }

    /// Whether each coedge of a loop ends where all of a parameter line is one point (a pole or an
    /// apex), on a face with one periodic direction.
    fn poles(&self, s: Surf<'_>, row: &[Part]) -> Result<Vec<bool>, Undecidable> {
        let Some(p) = (0..DIM).find(|&i| self.periods[i].is_some()) else { return Ok(vec![false; row.len()]) };
        row.iter()
            .map(|part| {
                let end = part.pts.last().ok_or(Undecidable::NoPcurve { coedge: part.cx })?.approx(&self.periods);
                let speed = s.speeds(clamped(&self.periods, &self.domain, end)).ok_or(Undecidable::NoSurface)?;
                Ok(speed[p] <= POLE_SNAP * speed[1 - p])
            })
            .collect()
    }

    /// Carries the seam lifts of one loop along it, so that the loop only jumps a period where
    /// all of a parameter line is one point (a pole or an apex), and sets its winding.
    fn carry(
        &self,
        s: Surf<'_>,
        row: &mut [Part],
        lift: &mut [i64],
        wind: &mut [i64; DIM],
        p: usize,
    ) -> Result<(), Undecidable> {
        let poles = self.poles(s, row)?;
        let mut carried = 0;
        let mut before: Option<(i64, bool)> = None;
        for ((part, l), &pole) in row.iter_mut().zip(lift.iter_mut()).zip(&poles) {
            let own = *l;
            carried += match before {
                None => own,
                Some((last, true)) => own - last,
                Some((_, false)) => 0,
            };
            before = Some((own, pole));
            *l = carried;
            for q in part.pts.iter_mut() {
                q.k[p] += carried;
            }
        }
        if poles.last() == Some(&true) {
            wind[p] = 0;
        } else {
            wind[p] += carried - lift.first().copied().unwrap_or(0);
        }
        Ok(())
    }

    /// The first loop that winds, as the reason for a refusal.
    fn winding(&self) -> Undecidable {
        for (l, w) in self.loop_ids.iter().zip(&self.loops) {
            if w.wind != [0, 0] {
                return Undecidable::Winding { r#loop: *l, periods: w.wind };
            }
        }
        Undecidable::FarEnd
    }

    /// The way a half turn goes after a coedge with the vertices `pts` that ends at a pole or an
    /// apex: to the side where the material lies. `None` elsewhere.
    fn half_turn(&self, s: Surf<'_>, pts: &[[f64; DIM]], periodic: &[usize]) -> Option<Half> {
        let &[p] = periodic else { return None };
        let n = 1 - p;
        let (end, before) = (pts.last()?, pts.iter().rev().nth(1)?);
        let speed = s.speeds(clamped(&self.periods, &self.domain, *end))?;
        if speed[p] > POLE_SNAP * speed[n] || before[n] == end[n] {
            return None;
        }
        // Material on the left: towards -u after a way up (p = u), towards +v after +u (p = v).
        let up = before[n] < end[n];
        Some(if (up == (p == 0)) != self.reversed { Half::Down } else { Half::Up })
    }

    /// How far a 3-D shift of `tol` moves the points of `g` in each parameter, averaged along `g`:
    /// `tol / |S_i|`, at most a period (module docs).
    fn reach(&self, s: Surf<'_>, g: &TrimSeg, tol: f64) -> Option<[f64; DIM]> {
        let speeds = |t: f64| {
            let uv = [g.a[0] + (g.b[0] - g.a[0]) * t, g.a[1] + (g.b[1] - g.a[1]) * t];
            s.speeds(clamped(&self.periods, &self.domain, uv))
        };
        let mut out = [0.0; DIM];
        let mut stack = vec![(0.0, 1.0, speeds(0.0)?, speeds(1.0)?, 0)];
        while let Some((t0, t1, v0, v1, depth)) = stack.pop() {
            let mid = (t0 + t1) * 0.5;
            let vm = speeds(mid)?;
            let range = |i: usize| {
                let least = |a: f64, b: f64| if b < a { b } else { a };
                (least(least(v0[i], v1[i]), vm[i]), larger(larger(v0[i], v1[i]), vm[i]))
            };
            if depth < AREA_DEPTH && (0..DIM).any(|i| range(i).1 > 2.0 * range(i).0) {
                stack.push((mid, t1, vm, v1, depth + 1));
                stack.push((t0, mid, v0, vm, depth + 1));
                continue;
            }
            for (i, o) in out.iter_mut().enumerate() {
                let by = tol / range(i).0;
                *o += (t1 - t0) * self.periods[i].filter(|&p| by.is_nan() || by > p).unwrap_or(by);
            }
        }
        Some(out)
    }

    /// Bound on how far the trimming curves lie from their edges in 3-D, metres.
    fn curve_tol(&self) -> f64 {
        self.loops.iter().flat_map(|l| &l.coedges).fold(DEFAULT_TOL_M, |t, c| larger(t, c.dev))
    }

    /// The face this index belongs to.
    pub fn face(&self) -> FaceIx {
        self.face
    }

    /// The trimming segments in the chart, loop by loop (as built, at
    /// [`DEFAULT_FLATTEN_TOL_M`]); empty when the face is undecidable.
    pub fn segments(&self) -> &[TrimSeg] {
        match &self.asm {
            Ok(a) => &a.segments,
            Err(_) => &[],
        }
    }

    /// How many parts, runs and segments one [`classify_uv`] looks at, about: the segments of a few runs,
    /// the way down the tree of runs, and the loops that a line through a face full of them meets. (Counted
    /// on plates with 256 to 4,096 holes: at most this.)
    pub(crate) fn effort(&self) -> u64 {
        let n = self.segments().len();
        n.min(4 * RUN + 8 * (n.max(1).ilog2() as usize + self.loops.len().isqrt())) as u64
    }

    /// Periods that loop `j` of [`TrimIndex::segments`] winds.
    pub(crate) fn turns(&self, j: usize) -> [i64; DIM] {
        self.asm.as_ref().ok().and_then(|a| a.winds.get(j)).copied().unwrap_or([0, 0])
    }

    /// Whole periods that coedge `k` of loop `j` lies away from its own pcurve, on a face with one
    /// periodic direction.
    pub(crate) fn shift(&self, j: usize, k: usize) -> i64 {
        self.asm.as_ref().ok().and_then(|a| a.shifts.get(j)?.get(k)).copied().unwrap_or(0)
    }

    /// The inside/outside rule of the face, when it is decidable.
    pub fn rule(&self) -> Option<Rule> {
        self.asm.as_ref().ok().map(|a| a.rule)
    }

    /// The face chart from PCURVE.
    pub fn chart(&self) -> &FaceChart {
        &self.chart
    }

    /// Why the face cannot be classified, if it cannot.
    pub fn undecidable(&self) -> Option<Undecidable> {
        self.asm.as_ref().err().copied()
    }
}

/// Whether the far end of the ray (greatest `n`) is material (see the module docs).
fn far_end(cycle: &[TrimSeg], s: Surf<'_>, index: &TrimIndex, p: usize, n: usize) -> Result<bool, Undecidable> {
    if cycle.is_empty() {
        // Seams and slits only, or a sphere or a NURBS surface without loops: the face is the whole surface.
        let whole = index.has_loops || index.sphere || index.surface.as_nurbs().is_some();
        return if whole { Ok(true) } else { Err(Undecidable::FarEnd) };
    }
    let wind = net_turns(cycle, index.periods[p], p)?;
    // Left of a curve running +p is +n when p = u (n = v), -n when p = v (n = u).
    let up = (p == 0) != index.reversed;
    match wind {
        1 => return Ok(up),
        -1 => return Ok(!up),
        0 => {}
        _ => return Err(Undecidable::FarEnd),
    }
    // No net winding: both ends of the ray are alike, and the signed area tells which.
    encloses(cycle, s, index, p, n).map(|patch| !patch)
}

/// The box of the curves.
type Span = Option<([f64; DIM], [f64; DIM])>;

/// Joins the pieces that the counted cycle falls into where seams are left out: each piece is moved by
/// the periods that let it begin where the piece before it ends, so that the crossings of a ray
/// with all copies are those of closed curves. Says whether one of the curves winds, and gives their box.
fn rejoin(cycle: &mut [TrimSeg], per: &[Option<f64>; DIM]) -> Result<(bool, Span), Undecidable> {
    let key = |q: &ChartPoint| q.x.map(f64::to_bits);
    let mut starts: BTreeMap<[u64; DIM], Vec<usize>> = BTreeMap::new();
    for (i, g) in cycle.iter().enumerate().rev() {
        starts.entry(key(&g.pa)).or_default().push(i);
    }
    let mut done = vec![false; cycle.len()];
    let (mut winding, mut span): (bool, Span) = (false, None);
    for first in 0..cycle.len() {
        if done.get(first) != Some(&false) {
            continue;
        }
        let Some(origin) = cycle.get(first).map(|g| g.pa) else { continue };
        let (mut at, mut i) = (origin, first);
        loop {
            let (Some(g), Some(flag)) = (cycle.get_mut(i), done.get_mut(i)) else { return Err(Undecidable::FarEnd) };
            *flag = true;
            for d in 0..DIM {
                let by = at.k[d] - g.pa.k[d];
                g.pa.k[d] += by;
                g.pb.k[d] += by;
            }
            (g.a, g.b) = (g.pa.approx(per), g.pb.approx(per));
            g.bbox = [g.a, g.a];
            let (lo, hi) = span.get_or_insert((g.a, g.a));
            for d in 0..DIM {
                if g.b[d] < g.bbox[0][d] {
                    g.bbox[0][d] = g.b[d];
                }
                g.bbox[1][d] = larger(g.bbox[1][d], g.b[d]);
                if g.bbox[0][d] < lo[d] {
                    lo[d] = g.bbox[0][d];
                }
                hi[d] = larger(hi[d], g.bbox[1][d]);
            }
            at = g.pb;
            if key(&at) == key(&origin) {
                winding |= at.k != origin.k;
                break;
            }
            // The next segment where it goes on, else the first that begins here.
            let here = starts.get(&key(&at)).ok_or(Undecidable::FarEnd)?;
            let free = |j: &usize| done.get(*j) == Some(&false);
            i = *here
                .iter()
                .find(|&&j| j == i + 1 && free(&j))
                .or_else(|| here.iter().rev().find(|j| free(j)))
                .ok_or(Undecidable::FarEnd)?;
        }
    }
    Ok((winding, span))
}

/// The net winding of the cycle along `p`.
fn net_turns(cycle: &[TrimSeg], period: Option<f64>, p: usize) -> Result<i64, Undecidable> {
    let period = period.ok_or(Undecidable::FarEnd)?;
    let (mut turns, mut rest) = (0i64, 0.0);
    for g in cycle {
        turns += g.pb.k[p] - g.pa.k[p];
        rest += g.pb.x[p] - g.pa.x[p];
    }
    let turn = turns as f64 + rest / period;
    let wind = round_k(turn).ok_or(Undecidable::FarEnd)?;
    if abs(turn - wind as f64) > WIND_SLACK {
        return Err(Undecidable::FarEnd);
    }
    Ok(wind)
}

/// The reference rule of a doubly periodic face (module docs); `None` when no segment of the
/// cycle crosses the line tried in either direction, so that no loop winds.
fn reference(cycle: &[TrimSeg], s: Surf<'_>, index: &TrimIndex) -> Result<Option<Rule>, Undecidable> {
    let tol = index.curve_tol();
    for p in 0..DIM {
        let n = 1 - p;
        let (Some(pp), Some(pn)) = (index.periods[p], index.periods[n]) else { return Err(Undecidable::FarEnd) };
        let within = |x: f64, period: f64| x - floor(x / period) * period;
        let Some((pr, width)) = widest(cycle.iter().map(|g| within(g.a[p], pp)).collect(), pp) else { continue };
        // The crossings: place along `n`, whether it enters the material, how far it can move.
        let mut hits: Vec<(f64, bool, f64)> = Vec::new();
        let mut narrow = false;
        for g in cycle {
            let dp = g.b[p] - g.a[p];
            let (lo, hi) = if dp < 0.0 { (g.b[p], g.a[p]) } else { (g.a[p], g.b[p]) };
            let first = floor((lo - pr) / pp) as i64;
            for k in first..=first + (MAX_EXTENT_PERIODS as i64 + 1) {
                let line = pr + k as f64 * pp;
                if !(lo < line && line < hi) {
                    continue;
                }
                let slope = (g.b[n] - g.a[n]) / dp;
                let place = g.a[n] + (line - g.a[p]) * slope;
                let mut uv = [line; DIM];
                uv[n] = place;
                let speed = s.speeds(clamped(&index.periods, &index.domain, uv)).ok_or(Undecidable::FarEnd)?;
                let wide = width > (8.0 * tol) / speed[p];
                narrow |= !wide;
                hits.push((
                    within(place, pn),
                    ((dp > 0.0) == (p == 0)) != index.reversed,
                    tol / speed[n] + abs(slope) * (tol / speed[p]),
                ));
            }
        }
        if hits.is_empty() {
            continue;
        }
        if narrow {
            return Err(Undecidable::FarEnd);
        }
        hits.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best: Option<(f64, f64, bool)> = None;
        for (i, a) in hits.iter().enumerate() {
            let (b, turn) = match hits.get(i + 1) {
                Some(b) => (b, 0.0),
                None => (hits.first().ok_or(Undecidable::FarEnd)?, pn),
            };
            let gap = (b.0 + turn) - a.0;
            let clear = gap > AREA_SAFETY * (a.2 + b.2);
            if a.1 == b.1 || !clear {
                return Err(Undecidable::FarEnd);
            }
            if best.map_or(true, |w| gap > w.1) {
                best = Some((a.0, gap, a.1));
            }
        }
        let (from, gap, inside) = best.ok_or(Undecidable::FarEnd)?;
        let at = [0.5, 0.375, 0.625].map(|t| {
            let mut r = [pr; DIM];
            r[n] = from + gap * t;
            r
        });
        return Ok(Some(Rule::Reference { p, n, at, inside }));
    }
    Ok(None)
}

/// The middle and the width of the widest gap between `xs` on a circle of length `period`.
fn widest(mut xs: Vec<f64>, period: f64) -> Option<(f64, f64)> {
    xs.sort_by(f64::total_cmp);
    let first = *xs.first()?;
    let mut best: Option<(f64, f64)> = None;
    for (i, a) in xs.iter().enumerate() {
        let gap = xs.get(i + 1).copied().unwrap_or(first + period) - a;
        if best.map_or(true, |w| gap > w.1) {
            best = Some((a + gap * 0.5, gap));
        }
    }
    best
}

/// Whether the path from `q` to the reference crosses the cycle an odd number of times; `None`
/// when a corner of it lies on the cycle.
fn crosses_odd(
    index: &TrimIndex,
    asm: &Asm,
    q: [f64; DIM],
    r: [f64; DIM],
    p: usize,
    n: usize,
) -> Result<Option<bool>, TrimError> {
    // The copy of `r` nearest to `q`: `r + kr P`.
    let mut kr = [0i64; DIM];
    let mut near = r;
    for i in 0..DIM {
        if let Some(per) = index.periods[i] {
            kr[i] = round_k((q[i] - r[i]) / per).ok_or(TrimError::SurfaceEval)?;
            near[i] = r[i] + kr[i] as f64 * per;
        }
    }
    // Ends of the legs, with the periods added to each coordinate.
    let corner = |to: usize, i: usize| if i == to { (r[i], kr[i]) } else { (q[i], 0) };
    let legs = [
        ([(q[0], 0), (q[1], 0)], n),
        ([corner(n, 0), corner(n, 1)], n),
        ([corner(n, 0), corner(n, 1)], p),
        ([(r[0], kr[0]), (r[1], kr[1])], p),
    ];
    // The copies that can lie between the ends of a leg, the same for both ends.
    let mut ranges = [(0i64, 0i64); DIM];
    for i in 0..DIM {
        if let Some(per) = index.periods[i] {
            let (lo, hi) = if near[i] < q[i] { (near[i], q[i]) } else { (q[i], near[i]) };
            ranges[i] = (floor((lo - asm.hi[i]) / per) as i64 - 1, floor((hi - asm.lo[i]) / per) as i64 + 1);
        }
    }
    let mut odd = false;
    for ku in ranges[0].0..=ranges[0].1 {
        for kv in ranges[1].0..=ranges[1].1 {
            let k = [ku, kv];
            for (x, along) in legs {
                let copy = core::array::from_fn(|i| Shifted {
                    x: x[i].0,
                    k: x[i].1 - k[i],
                    p: index.periods[i].unwrap_or(0.0),
                });
                match column(index, asm, copy, 1 - along, along)? {
                    Pass::Count(_, (c, false)) => odd ^= c % 2 == 1,
                    // `q` itself was found off the boundary before.
                    _ => return Ok(None),
                }
            }
        }
    }
    Ok(Some(odd))
}

/// Whether the closed curves of `cycle`, which wind round nothing, enclose the material rather
/// than what is missing (the sign of their area, module docs).
fn encloses(cycle: &[TrimSeg], s: Surf<'_>, index: &TrimIndex, p: usize, n: usize) -> Result<bool, Undecidable> {
    let first = cycle.first().ok_or(Undecidable::FarEnd)?;
    let period = index.periods[p].ok_or(Undecidable::FarEnd)?;
    let tol = index.curve_tol();
    let reference = first.a[n];
    let (mut area, mut bound) = (0.0, 0.0);
    for g in cycle {
        let dp = (g.pb.x[p] - g.pa.x[p]) + (g.pb.k[p] - g.pa.k[p]) as f64 * period;
        let dn = g.b[n] - g.a[n];
        area += ((g.a[n] - reference) + (g.b[n] - reference)) * 0.5 * dp;
        let by = index.reach(s, g, tol).ok_or(Undecidable::FarEnd)?;
        bound += abs(dn) * by[p];
        if dp != 0.0 {
            bound += abs(dp) * by[n];
        }
    }
    // `area` is the integral of n dp: minus the area on the left when p = u, plus it when p = v.
    if !(area.is_finite() && bound.is_finite()) || abs(area) <= bound * AREA_SAFETY {
        return Err(Undecidable::FarEnd);
    }
    let left_inside = (area < 0.0) == (p == 0);
    Ok(left_inside != index.reversed)
}

// ---------------------------------------------------------------- classification

/// Classifies `(u, v)` against the trimmed face of `index` with boundary band `tol_m` metres
/// (REQ-001 to REQ-005). See the module documentation for the pinned rules.
pub fn classify_uv(index: &TrimIndex, u: f64, v: f64, tol_m: f64) -> Result<TrimClass, TrimError> {
    if !(tol_m.is_finite() && tol_m > 0.0) {
        return Err(TrimError::BadTolerance { value: tol_m });
    }
    let q = [u, v];
    let outside = TrimError::OutsideDomain { u, v };
    let base = index.asm.as_ref().ok();
    for i in 0..DIM {
        if !q[i].is_finite() {
            return Err(outside);
        }
        match index.periods[i] {
            None => {
                let (lo, hi) = index.domain[i];
                if !(lo..=hi).contains(&q[i]) {
                    return Err(outside);
                }
            }
            Some(p) => {
                let lo = base.map(|a| a.lo[i]).unwrap_or(0.0);
                let k = (q[i] - lo) / p;
                if !(k.is_finite() && abs(k) <= MAX_COPY as f64) {
                    return Err(outside);
                }
            }
        }
    }
    if let Err(r) = &index.asm {
        return Err(TrimError::Undecidable(*r));
    }
    if !index.has_loops {
        return Ok(TrimClass::Inside);
    }
    let Some(s) = Surf::of(&index.surface) else {
        return Err(TrimError::Undecidable(Undecidable::NoSurface));
    };
    let flat = tol_m * 0.25;
    let tmp;
    let asm = match &index.asm {
        Ok(a) if !index.has_nurbs || flat == index.flat_tol => a,
        _ => {
            tmp = index.assemble(s, flat, index.rule()).map_err(TrimError::Undecidable)?;
            &tmp
        }
    };

    let Some(counts) = count(index, asm, q)? else { return Ok(TrimClass::OnBoundary) };

    // The band.
    let big_q = eval_clamped(s, &index.periods, &index.domain, q)?;
    let drift = drift(index, asm, q, counts.kmax);
    let mut pieces = 0usize;
    let guard = (index.err.at(q) + EVAL_REL * ninf3(big_q)) + drift;
    let beyond = |run: &Run| run.beyond(big_q, guard, tol_m);
    for k in asm.run_tree.left(beyond, asm.runs.len()) {
        if asm.runs.get(k).is_none_or(beyond) {
            continue;
        }
        for (seg, root) in run_of(&asm.segments, k).iter().zip(run_of(&asm.roots, k)) {
            if !seg.seam && band(index, s, big_q, q, seg, *root, tol_m, drift, &mut pieces)? {
                return Ok(TrimClass::OnBoundary);
            }
        }
    }
    let inside = decide(index, asm, q, &counts)?;
    Ok(if inside { TrimClass::Inside } else { TrimClass::Outside })
}

/// What the exact pass counts.
struct Counts {
    parity: bool,
    crossings: u64,
    on_seam: bool,
    /// The largest chart copy looked at.
    kmax: i64,
}

/// The exact pass over the chart copies; `None` on the boundary.
fn count(index: &TrimIndex, asm: &Asm, q: [f64; DIM]) -> Result<Option<Counts>, TrimError> {
    let mut ranges = [(0i64, 0i64); DIM];
    let mut out = Counts { parity: false, crossings: 0, on_seam: false, kmax: 0 };
    for i in 0..DIM {
        if let Some(p) = index.periods[i] {
            let lo = floor((q[i] - asm.hi[i]) / p) as i64 - 1;
            let hi = floor((q[i] - asm.lo[i]) / p) as i64 + 1;
            ranges[i] = (lo, hi);
            out.kmax = out.kmax.max(lo.abs()).max(hi.abs());
        }
    }
    for ku in ranges[0].0..=ranges[0].1 {
        for kv in ranges[1].0..=ranges[1].1 {
            let qs = [
                Shifted { x: q[0], k: 0 - ku, p: index.periods[0].unwrap_or(0.0) },
                Shifted { x: q[1], k: 0 - kv, p: index.periods[1].unwrap_or(0.0) },
            ];
            match asm.rule {
                Rule::EvenOdd { .. } => match even_odd(index, asm, qs)? {
                    Pass::OnBoundary => return Ok(None),
                    Pass::Count(odd, _) => out.parity ^= odd,
                },
                Rule::Column { p, n, .. } | Rule::Reference { p, n, .. } => match column(index, asm, qs, p, n)? {
                    Pass::OnBoundary => return Ok(None),
                    Pass::Count(_, c) => {
                        out.crossings += c.0;
                        out.on_seam |= c.1;
                    }
                },
            }
        }
    }
    Ok(Some(out))
}

/// Inside or outside, off the boundary.
fn decide(index: &TrimIndex, asm: &Asm, q: [f64; DIM], c: &Counts) -> Result<bool, TrimError> {
    Ok(match asm.rule {
        Rule::EvenOdd { far_end } => far_end != c.parity,
        Rule::Column { far_end, .. } => c.on_seam || (far_end != (c.crossings % 2 == 1)),
        Rule::Reference { .. } if c.on_seam => true,
        Rule::Reference { p, n, at, inside } => {
            let mut odd = None;
            for r in at {
                odd = crosses_odd(index, asm, q, r, p, n)?;
                if odd.is_some() {
                    break;
                }
            }
            inside != odd.ok_or(TrimError::Undecidable(Undecidable::FarEnd))?
        }
    })
}

/// The period drift `D` (module docs).
fn drift(index: &TrimIndex, asm: &Asm, q: [f64; DIM], kmax: i64) -> f64 {
    let mut d = 0.0;
    for i in 0..DIM {
        if let Some(p) = index.periods[i] {
            let lp = match (i, index.cone) {
                (0, Some((r0, ta))) => {
                    let n = 1;
                    let a = larger(abs(r0 + asm.lo[n] * ta), abs(r0 + asm.hi[n] * ta));
                    larger(a, abs(r0 + q[n] * ta))
                }
                _ => index.lip[i],
            };
            d += (lp * LIPSCHITZ_INFLATE) * DRIFT_REL * (((kmax + 1) as f64 * p + abs(asm.lo[i])) + abs(asm.hi[i]));
        }
    }
    d
}

enum Pass {
    OnBoundary,
    /// Even-odd parity, or (crossings above, on a seam) for the column rule.
    Count(bool, (u64, bool)),
}

fn ord(a: Shifted, b: Shifted) -> Result<Ordering, TrimError> {
    exact::cmp(a, b).ok_or(TrimError::SurfaceEval)
}

fn is_at(p: [Shifted; DIM], q: [Shifted; DIM]) -> Result<bool, TrimError> {
    Ok(ord(p[0], q[0])? == Ordering::Equal && ord(p[1], q[1])? == Ordering::Equal)
}

/// On a segment that is constant in `c` (`a[c] == b[c] == q[c]`) between its ends in `1 - c`?
fn on_aligned(a: [Shifted; DIM], b: [Shifted; DIM], q: [Shifted; DIM], c: usize) -> Result<bool, TrimError> {
    let o = 1 - c;
    if ord(a[c], b[c])? != Ordering::Equal || ord(a[c], q[c])? != Ordering::Equal {
        return Ok(false);
    }
    let lo_ok = ord(a[o], q[o])? != Ordering::Greater || ord(b[o], q[o])? != Ordering::Greater;
    let hi_ok = ord(a[o], q[o])? != Ordering::Less || ord(b[o], q[o])? != Ordering::Less;
    Ok(lo_ok && hi_ok)
}

/// The rounded coordinate `i` of a chart vertex and the size of what was added.
fn rounded(q: &ChartPoint, i: usize, per: &[Option<f64>; DIM]) -> (f64, f64) {
    let turn = q.k[i] as f64 * per[i].unwrap_or(0.0);
    (q.x[i] + turn, abs(q.x[i]) + abs(turn))
}

/// Whether the segment is certainly on neither side of `q` in coordinate `p`, or below it in
/// coordinate `n`, so that it neither holds `q` nor crosses the ray from it along `n`. Rounded
/// coordinates with a margin far above their rounding: a segment that is not clearly away goes on
/// to the exact tests.
fn clear_of(seg: &TrimSeg, q: [Shifted; DIM], per: &[Option<f64>; DIM], p: usize, n: usize) -> bool {
    let away = |i: usize, both: bool| -> bool {
        let ((a, sa), (b, sb)) = (rounded(&seg.pa, i, per), rounded(&seg.pb, i, per));
        let turn = q[i].k as f64 * per[i].unwrap_or(0.0);
        let (x, sx) = (q[i].x + turn, abs(q[i].x) + abs(turn));
        let margin = CLEAR_REL * (sa + sb + sx);
        (a < x - margin && b < x - margin) || (both && a > x + margin && b > x + margin)
    };
    away(p, true) || away(n, false)
}

/// Even-odd with the ray `+u` for one chart copy.
fn even_odd(index: &TrimIndex, asm: &Asm, q: [Shifted; DIM]) -> Result<Pass, TrimError> {
    let per = &index.periods;
    let mut odd = false;
    let plain_q = q[0].k == 0 && q[1].k == 0;
    for seg in asm.beside(&q, per, 1, 0) {
        // Quick rejection: with no period shifts the box is exact.
        if plain_q && seg.pa.k == [0, 0] && seg.pb.k == [0, 0] {
            let (vq, uq) = (q[1].x, q[0].x);
            if vq < seg.bbox[0][1] || vq > seg.bbox[1][1] || uq > seg.bbox[1][0] {
                continue;
            }
        }
        if clear_of(seg, q, per, 1, 0) {
            continue;
        }
        let (a, b) = (seg.pa.exact(per), seg.pb.exact(per));
        let ga = ord(a[1], q[1])? != Ordering::Less;
        let gb = ord(b[1], q[1])? != Ordering::Less;
        if !seg.seam && (is_at(a, q)? || is_at(b, q)? || on_aligned(a, b, q, 1)?) {
            return Ok(Pass::OnBoundary);
        }
        if ga == gb {
            continue;
        }
        let o = exact::orient(a, b, q).ok_or(TrimError::SurfaceEval)?;
        if o == Ordering::Equal {
            if !seg.seam {
                return Ok(Pass::OnBoundary);
            }
            odd = !odd;
            continue;
        }
        if (gb && o == Ordering::Greater) || (!gb && o == Ordering::Less) {
            odd = !odd;
        }
    }
    Ok(Pass::Count(odd, (0, false)))
}

/// The column rule for one chart copy: crossings above `q` along `n`.
fn column(index: &TrimIndex, asm: &Asm, q: [Shifted; DIM], p: usize, n: usize) -> Result<Pass, TrimError> {
    let per = &index.periods;
    let mut count = 0u64;
    let mut on_seam = false;
    let plain_q = q[0].k == 0 && q[1].k == 0;
    for seg in asm.beside(&q, per, p, n) {
        // Quick rejection: with no period shifts the box is exact.
        if plain_q && seg.pa.k == [0, 0] && seg.pb.k == [0, 0] {
            let (pq, nq) = (q[p].x, q[n].x);
            if pq < seg.bbox[0][p] || pq > seg.bbox[1][p] || nq > seg.bbox[1][n] {
                continue;
            }
        }
        if clear_of(seg, q, per, p, n) {
            continue;
        }
        let (a, b) = (seg.pa.exact(per), seg.pb.exact(per));
        let ga = ord(a[p], q[p])? != Ordering::Less;
        let gb = ord(b[p], q[p])? != Ordering::Less;
        let touch = is_at(a, q)? || is_at(b, q)? || on_aligned(a, b, q, p)?;
        if touch {
            if seg.seam {
                on_seam = true;
            } else {
                return Ok(Pass::OnBoundary);
            }
        }
        if ga == gb {
            continue;
        }
        let o = exact::orient(a, b, q).ok_or(TrimError::SurfaceEval)?;
        if o == Ordering::Equal {
            if seg.seam {
                on_seam = true;
                continue;
            }
            return Ok(Pass::OnBoundary);
        }
        // gb: the segment runs +p. With p = u, n = v, the crossing is above q when q lies right
        // of a +u segment (o < 0) or left of a -u one; with p = v, n = u, the mirror.
        let plus = gb;
        let above = if p == 0 { (o == Ordering::Less) == plus } else { (o == Ordering::Greater) == plus };
        if above {
            count += 1;
        }
    }
    Ok(Pass::Count(false, (count, on_seam)))
}

fn at(seg: &TrimSeg, s: f64) -> [f64; DIM] {
    [seg.a[0] + (seg.b[0] - seg.a[0]) * s, seg.a[1] + (seg.b[1] - seg.a[1]) * s]
}

fn piece(index: &TrimIndex, s: Surf<'_>, seg: &TrimSeg, s0: f64, s1: f64) -> Result<Piece, TrimError> {
    let du = abs(seg.b[0] - seg.a[0]);
    let dv = abs(seg.b[1] - seg.a[1]);
    let w = s1 - s0;
    let lu = match index.cone {
        Some((r0, ta)) => {
            let (v0, v1) = (at(seg, s0)[1], at(seg, s1)[1]);
            larger(abs(r0 + v0 * ta), abs(r0 + v1 * ta))
        }
        None if index.sphere => {
            let (v0, v1) = (at(seg, s0)[1], at(seg, s1)[1]);
            let nearest = if (v0 < 0.0) != (v1 < 0.0) { 0.0 } else { 0.0 - larger(0.0 - abs(v0), 0.0 - abs(v1)) };
            let cos = (FRAC_PI_2 - nearest) + POLE_COS;
            if cos < 1.0 {
                index.lip[0] * cos
            } else {
                index.lip[0]
            }
        }
        None => index.lip[0],
    };
    let lv = index.lip[1];
    let half = (((lu * du) * w + (lv * dv) * w) * 0.5) * LIPSCHITZ_INFLATE;
    let sm = eval_clamped(s, &index.periods, &index.domain, at(seg, (s0 + s1) * 0.5))?;
    Ok((sm, lu, half))
}

/// Is some point of the segment's surface image within `tol` of `big_q`? `root` is the
/// cached [`piece`] of `[0, 1]`.
#[allow(clippy::too_many_arguments)]
fn band(
    index: &TrimIndex,
    s: Surf<'_>,
    big_q: [f64; 3],
    q: [f64; DIM],
    seg: &TrimSeg,
    root: Option<Piece>,
    tol: f64,
    drift: f64,
    pieces: &mut usize,
) -> Result<bool, TrimError> {
    let rho = tol * RESOLUTION_REL;
    let lv = index.lip[1];
    let coord = ninf2(seg.a) + ninf2(seg.b);
    let eq = index.err.at(q);
    // Most segments end with the first piece, without a list.
    let mut stack: Vec<(f64, f64, u32)> = Vec::new();
    let mut next = Some((0.0, 1.0, 0));
    while let Some((s0, s1, depth)) = next.take().or_else(|| stack.pop()) {
        let (sm, lu, half) = match (depth, root) {
            (0, Some(r)) => r,
            _ => piece(index, s, seg, s0, s1)?,
        };
        let d = dist3(big_q, sm).ok_or(TrimError::SurfaceEval)?;
        let m = at(seg, (s0 + s1) * 0.5);
        let guard =
            (((eq + index.err.at(m)) + EVAL_REL * (ninf3(big_q) + ninf3(sm))) + UV_REL * ((lu + lv) * coord)) + drift;
        if !(half.is_finite() && guard.is_finite()) {
            return Err(TrimError::SurfaceEval);
        }
        if d + guard <= tol {
            return Ok(true);
        }
        if (d - half) - guard > tol {
            continue;
        }
        if half <= rho * 0.5 {
            return Ok(true);
        }
        if depth >= MAX_BAND_DEPTH {
            return Err(TrimError::Budget);
        }
        *pieces += 2;
        if *pieces > MAX_BAND_PIECES {
            return Err(TrimError::Budget);
        }
        let mid = (s0 + s1) * 0.5;
        stack.push((mid, s1, depth + 1));
        stack.push((s0, mid, depth + 1));
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn constants() {
        assert_eq!(DEFAULT_FLATTEN_TOL_M, 2.5e-9);
        assert_eq!(RESOLUTION_REL, 2f64.powi(-12));
        assert_eq!(LIPSCHITZ_INFLATE, 1.0 + 2f64.powi(-20));
        assert_eq!(POLE_SNAP, 2f64.powi(-40));
        assert_eq!(EVAL_REL, 2f64.powi(-48));
        assert_eq!(NURBS_EVAL_REL, 2f64.powi(-40));
        assert_eq!(UV_REL, 2f64.powi(-50));
        assert_eq!(DRIFT_REL, 2f64.powi(-51));
        // binary64 TAU is within 2^-51 of 2 pi (TAU - 2 pi = -2.449e-16): checked at compile time.
        const _: () = assert!(2.449_293_598_294_706_4e-16 < DRIFT_REL);
    }

    #[test]
    fn loops_far_apart_are_gathered() {
        let row = |at: &[i64]| {
            let pts = at.iter().map(|&k| ChartPoint { x: [0.5, 1.0], k: [k, 0] }).collect();
            let (ts, cx) = (vec![0.0; at.len()], CoedgeIx::at(0));
            let (seam, slit, from, to) = (false, false, None, None);
            vec![Part { pts, ts, imported: false, cx, edge: 0, sense: Sense::Same, seam, slit, from, to }]
        };
        let turns = |rows: &[Vec<Part>]| rows.iter().map(|r| r[0].pts.iter().map(|q| q.k[0]).collect()).collect();
        let mut rows = vec![row(&[-1, -1]), row(&[1, 2]), row(&[]), row(&[4])];
        gather(&mut rows, 0, 6.0).unwrap();
        let got: Vec<Vec<i64>> = turns(&rows);
        assert_eq!((got[1].clone(), got[2].len()), (vec![1, 2], 0));
        assert!((1..=2).contains(&got[0][0]) && (1..=2).contains(&got[3][0]), "{got:?}");
        // Two periods wide at most: nothing moves.
        let mut rows = vec![row(&[0]), row(&[2])];
        gather(&mut rows, 0, 6.0).unwrap();
        let got: Vec<Vec<i64>> = turns(&rows);
        assert_eq!(got, vec![vec![0], vec![2]]);
    }

    #[test]
    fn letters() {
        assert_eq!(TrimClass::Inside.letter(), 'I');
        assert_eq!(TrimClass::Outside.letter(), 'O');
        assert_eq!(TrimClass::OnBoundary.letter(), 'B');
    }
}
