//! The spec cards of this crate's algorithms (spec node `KRN.MAN.CARD`), compiled in for the
//! kernel assembly (`KRN.MAN.ASM`).
//!
//! Generated from `cards/`; do not edit. The text is here and not behind an `include_str!`,
//! because implementation digests cover `src/` and nothing that is compiled may lie outside
//! (`KRN.MAN.MANI.IMPL`). After a change of a card run the tests of `fid-kernel` once with
//! `KRN_MAN_ASM_WRITE=1`.

/// Every card, sorted by file name.
pub const CARDS: [&str; 48] = [
    r#"# Spec card (KRN.LSQ.RND). Cite designators and clause numbers only; never paste standards text.
id = "fit.circle2.ls@1.0.0"
title = "Least-squares circle in a projection plane"
method = "Projects the points orthogonally onto the projection plane (default z = 0; in-plane frame as fit.line2.ls) and minimises the sum of squared in-plane distances rho_i - r on centred, scaled data by Levenberg-Marquardt (fid_solv::nlls) with an analytic Jacobian, from the algebraic (Kasa) circle solved by blocked Householder QR. Optional fixed radius. The centre is reported in the plane's coordinates."
applicability = "At least 3 projected points, not collinear, with angular coverage at least thresholds.min_coverage (30 degrees through ls_rnd::default_params [unverified]; the contract's own default is 20 degrees). The condition estimate at the solution must be at most thresholds.cond_max (1e8 [unverified]), else ill_conditioned."
references = [
  "Shakarji, C. M. (1998). Least-squares fitting algorithms of the NIST algorithm testing system. Journal of Research of the National Institute of Standards and Technology 103(6).",
  "Kasa, I. (1976). A circle fitting procedure and its error analysis. IEEE Transactions on Instrumentation and Measurement 25(1). [unverified citation]",
  "More, J. J. (1978). The Levenberg-Marquardt algorithm: implementation and theory. Lecture Notes in Mathematics 630.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Short arcs: centre and radius are strongly correlated and the noise is amplified; below the coverage threshold the fit is refused with insufficient_coverage.",
  "Collinear projections (a plane seen edge on): Collinear; a degenerate algebraic start: IllConditioned.",
  "The Kasa start is biased towards small radii on short noisy arcs; the iteration corrects it, but convergence slows as coverage falls.",
]
validation = "Decimal (60-digit) Gauss-Newton reference of the same least-squares problem: fixtures/fit/rnd-partial-v1 (make_rnd_fixtures.py), checked on x86-64, ARM64 and wasm32. Pending: NIST ATS circle sets through UNC.RDL (D-038)."
"#,
    r#"# Spec card (KRN.ENV.MCC.CVX). Cite designators and clause numbers only; never paste standards text.
id = "fit.circle2.mc@1.0.0"
title = "Minimum circumscribed circle in a plane"
method = "The smallest radius r with every point within r of the centre, a convex second-order cone program. An interior-point solve gives the first contact set (a far pair of points when it ends without a solution, as on an exact ring); an exchange over all points finishes it: the farthest point enters and the smallest ball of at most dim + 2 points is found by enumeration. The radius is recomputed from the contacts, and a duality gap from the contacts' barycentric weights bounds it above the global minimum."
applicability = "At least 3 points that are not collinear, projected into the given plane. Any angular coverage: the problem is well posed on an arc or a cap, where the contacts lie on a diameter. No probe or form correction."
references = [
  "Boyd, S. and Vandenberghe, L. (2004). Convex Optimization, section 8.7 (centering) [unverified section].",
  "ISO 14405-1:2016, Geometrical product specifications (GPS) - Dimensional tolerancing - Part 1: Linear sizes (minimum circumscribed associated size) [unverified].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Too few points, or points of too low a rank: TooFewPoints, Collinear, Coplanar.",
  "The duality gap is above 1e-12 m, as with coordinates so large that rounding exceeds it: NotConverged, reason duality_gap.",
  "A point is outside the recomputed radius by more than 1e-12 m: SideViolation.",
  "An outlier outside the surface is a contact and sets the size: remove it before the fit.",
]
validation = "fixtures/fit/mcc-cvx-v1 (make_mcc_cvx_fixtures.py): circles and spheres of 4 to 100 000 points, full and partial, up to 2.7 km from the origin, with 2, 3 and 4 contacts, against an exact rational oracle, and against the Welzl ball of KRN.ENV.XCHK within 1e-9 m. Output bits pinned on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.ENV.MIC.CIRSPH). Cite designators and clause numbers only; never paste standards text.
id = "fit.circle2.mi@1.0.0"
title = "Maximum inscribed 2D circle in a trust region"
method = "The largest circle in the projection plane containing no point, with its centre held in the trust region of KRN.ENV.MIC.TR (fraction tr_fraction of the least-squares radius, fit.circle2.ls, 32-gon or 26-facet polyhedron). Parameters: centre and radius on centred, scaled data; rows r - |q_i - c| <= 0 and the region's facets; objective -r. Sequential linear programming (fid_solv::seq): each step linearises |q_i - c| about the current centre, which is conservative because the distance is convex, so every step is feasible. Seeded multi-start (fid_solv::mstart, 8 starts in half the region's inradius), each start certified by the active-set certificate pipeline (fid_solv::cert: 3 independent active rows with positive multipliers, a strict local maximum). The radius is recomputed from the contacts. A branch and bound over the region on the 1-Lipschitz empty-ball radius, with candidate lists and rounding margins, then proves that no centre in the region beats the radius by more than 1e-9 relative plus the certificate's value bound (global), finds one (which then joins the starts and the solve is repeated, at most 4 times), or runs out of its limits. When no start is certified (fewer or more contacts than a vertex has), form-scaled linear programs and Newton steps on the optimality conditions find the centre, and it stands on that same branch and bound alone, without a certificate."
applicability = "Points in SI metres, projected onto a plane (default z = 0); the least-squares circle must succeed (count, rank, coverage, conditioning). tr_fraction is required (no default) and boundary_tol must be at least the trust region's rounding floor. An optimum with fewer than 3 contacts (symmetric ovality) or with tied contacts has no certificate; it is returned when the branch and bound proves it. Global optimality is proven only inside the trust region."
references = [
  "Toussaint, G. T. (1983). Computing largest empty circles with location constraints. International Journal of Computer and Information Sciences 12(5), 347-358 [unverified citation details].",
  "Conn, A. R., Gould, N. I. M. and Toint, Ph. L. (2000). Trust-Region Methods. SIAM.",
  "ISO 14405-1:2016, clause 3.6 (maximum inscribed size) [unverified clause number].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Partial coverage (an arc or cap): the empty circle grows away from the data and its centre reaches the trust region's boundary: unbounded_envelope with the boundary distance, never a result.",
  "Fewer than 3 contacts at the optimum (for example a two-lobed oval) or near-tied contacts, and the branch and bound cannot prove the centre within its limits: solver (seq cause cert), fail closed.",
  "Non-convex: starts can certify different local maxima (agreement false). The branch and bound decides global optimality; if it finds a better centre or exhausts its limits (very large or near-degenerate data) the result is local_optimum_only and the Fit trait refuses it (flagged_fit).",
  "A point inside the recomputed envelope by more than 1e-12 m: side_violation.",
  "tr_fraction missing or not positive, boundary_tol below the floor, a method other than mi, weights or constraints other than a projection plane: invalid_params.",
]
validation = "fixtures/fit/mic-cirsph-v1 (make_mic_cirsph_fixtures.py): seeded three-lobed holes of 50 to 100 000 points with outward-only form, whose inscribed circle is fixed by three planted valley points (exact rational circumcentre, separation of every other point checked, centre strictly inside the contacts' triangle): radius within 1e-11 m of the oracle and 1e-8 m of the analytic R - A, centre within 1e-11 m, contacts exact, global cross-check passed. 60-degree arcs: unbounded_envelope, and the Voronoi circle (fit.circle2d.mic_vor) on the same trust polygon reports on_region_boundary. Agreement job against fit.circle2d.mic_vor on every fixture circle up to 5 000 points: centre and radius within 1e-9 m, same boundary status; injected 1e-8 m shifts fail it. Output bits pinned on x86-64, ARM64 and wasm32. Pending: the frozen UNC.RDL.FREEZE reference set."
"#,
    r#"# Spec card (KRN.MZ.RND.CIRC). Cite designators and clause numbers only; never paste standards text.
id = "fit.circle2.mz@1.0.0"
title = "Minimum-zone 2D circle (Chebyshev roundness)"
method = "Projects 3D points into the caller's projection plane (default XY), checks point count, rank and explicit angular coverage, and starts from the orthogonal least-squares 2D circle. In centred power-of-two scaled coordinates, parameterises concentric bounding circles by (cx, cy, r_outer, r_inner) with linear objective r_outer - r_inner and nonlinear radial constraints rho_i <= r_outer and r_inner <= rho_i. Runs sequential LP (KRN.SOLV.SEQ) from deterministic seeded multi-start perturbations (KRN.SOLV.MSTART), certifies a 4-row active-set KKT vertex (KRN.SOLV.CERT, CertKind::Zone), reports the mean circle and recomputed zone width, and, when no start gives a certified vertex (equally spaced points, form of a few micrometres on a large part) or the starts disagree, takes the exact global optimum from the Voronoi diagrams of KRN.MZ.VOR instead; local_optimum_only is set only when that cannot decide either."
applicability = "At least 3 non-collinear points in a plane meeting the explicit angular coverage threshold (at least 4 for non-zero zone certification; 3 points or exact circles yield width 0.0 closed-form). Finite, non-subnormal SI metre coordinates."
references = [
  "ISO 12181-1:2011, Geometrical product specifications (GPS) - Roundness - Part 1: Vocabulary and parameters of roundness.",
  "Roy, U. and Zhang, X. (1992). Establishment of a pair of concentric circles with the minimum radial separation for assessing roundness error. Computer-Aided Design 24(3), 161-168 [unverified citation details].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Angular coverage below thresholds.min_coverage: InsufficientCoverage.",
  "Fewer than 3 points or collinear points: TooFewPoints or Collinear.",
  "No start is certified and the Voronoi diagrams give no optimum either: SeqFailed (fail closed).",
  "Any point falls outside [r_inner, r_outer] beyond SIDE_TOL: SideViolation (fail closed).",
]
validation = "Seeded lobed circles far from origin fixtures/fit/mz-circ-v1 (make_mz_circ_fixtures.py) verified against the exact Voronoi global optimum (KRN.MZ.VOR, fit.circle2d.mz_vor@1.0.0) within 1e-9 m with injected-shift negative test, partial-arc coverage check, 24 seeded rings of small form (1e-9 to 1e-7 m on a radius of 12.5 mm, even and uneven spacing) equal to the Voronoi optimum, and an output-digest pin checked in CI on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.ENV.XCHK). Cite designators and clause numbers only; never paste standards text.
id = "fit.circle2d.mcc_welzl@1.0.0"
title = "Minimum enclosing 2D circle by move-to-front Welzl (cross-check)"
method = "Centres and scales the points (power-of-two scale), checks the numerical rank, then runs Welzl's algorithm in the iterative move-to-front form with an explicit frame stack (no recursion) over a Fisher-Yates shuffle from the fid-num Philox RNG with the caller's seed. Boundary balls of 1 to 3 points come from a Gram-system least-squares solve (fid_num::la::lstsq). A second pass over the contact set in a fixed-seed order makes the support set canonical, so the support and the radius recomputed from it do not depend on the seed; a final check refuses any result that leaves a point outside."
applicability = "At least 3 planar points in SI metres, finite and not subnormal, not all collinear (numerical rank 2 under the contract rank tolerance). Used as the global-optimum cross-check of the conic minimum circumscribed circle (KRN.ENV.MCC); deterministic (D0), solver-free."
references = [
  "Welzl, E. (1991). Smallest enclosing disks (balls and ellipsoids). In New Results and New Trends in Computer Science, LNCS 555, 359-370.",
  "Gaertner, B. (1999). Fast and robust smallest enclosing balls. In Algorithms - ESA'99, LNCS 1643, 325-338 [unverified citation details].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Fewer than 3 points: TooFewPoints.",
  "Numerical rank below 2 (all points on a line): Collinear.",
  "Non-finite or subnormal coordinates: NonFinite or Subnormal; more than MAX_POINTS points: TooLarge.",
  "A result that leaves a point outside by more than 2^-36 relative, or more than 2^36 scan steps: Num (enclosure_violated, step_limit).",
]
validation = "fixtures/fit/xchk-mcc-v1 (make_xchk_fixtures.py): 550 planar sets of 3 to 5000 points with an exact integer brute-force oracle for n <= 30 and an exact incremental oracle above; radius within 1e-12 m, bit-identical across seeds 1, 2 and 3, and a cross-target output-bit pin."
"#,
    r#"# Spec card (KRN.ENV.XCHK). Cite designators and clause numbers only; never paste standards text.
id = "fit.circle2d.mic_vor@1.0.0"
title = "Maximum inscribed 2D circle in a convex region by the Voronoi diagram (cross-check)"
method = "Builds the nearest-point Voronoi diagram (KRN.MZ.VOR, exact-sign predicates) and scores, by the distance to the nearest point, every Voronoi vertex inside the closed convex region, every crossing of a Voronoi edge or ray with a region edge, and every region vertex: the vertices of the Voronoi cells intersected with the region, where the largest empty circle centred in the region must have its centre. The largest radius wins, ties by total order on the centre. The result reports on_region_boundary when the centre is within boundary_tol of the region's boundary."
applicability = "At least 3 distinct planar points in SI metres, not all collinear, and a strictly convex counter-clockwise region polygon (for example the convex hull of the points, intersected with a trust-region polygon). boundary_tol at least the region's rounding floor 16 EPSILON max|coordinate|. Used as the cross-check of the conic maximum inscribed circle (KRN.ENV.MIC); deterministic (D0), solver-free; O(n^2) scoring."
references = [
  "Toussaint, G. T. (1983). Computing largest empty circles with location constraints. International Journal of Computer and Information Sciences 12(5), 347-358 [unverified citation details].",
  "Shewchuk, J. R. (1997). Adaptive precision floating-point arithmetic and fast robust geometric predicates. Discrete & Computational Geometry 18(3), 305-363.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Fewer than 3 distinct points: TooFewPoints; all points collinear: Collinear.",
  "Non-finite or subnormal coordinates: NonFinite or Subnormal; more than MAX_POINTS points: TooLarge.",
  "Region with fewer than 3 vertices, non-finite, not strictly convex or not counter-clockwise: InvalidParams (region); an empty or degenerate intersection: InvalidParams (region_intersection).",
  "boundary_tol not finite or below the floor: InvalidParams (boundary_tol).",
]
validation = "fixtures/fit/xchk-mic-v1 (make_xchk_fixtures.py): 24 seeded lobed hole sections with 360, 180 and 90 degrees of coverage, region the convex hull (3 also clipped by a square), against a branch-and-bound grid-refinement oracle: radius within 1e-9 m, centre within 1e-9 m at full coverage, on_region_boundary as the oracle reports it (set for every 90-degree case); cross-target output-bit pin."
"#,
    r#"# Spec card (KRN.MZ.VOR). Cite designators and clause numbers only; never paste standards text.
id = "fit.circle2d.mz_vor@1.0.0"
title = "Exact Voronoi-based minimum-zone 2D circle"
method = "Builds the nearest-point Voronoi diagram (dual of deterministic incremental Bowyer-Watson Delaunay triangulation after lexicographic total-order sort) and the farthest-point Voronoi diagram of the convex hull (Andrew's monotone chain and farthest-point Delaunay triangulation) using adaptive-precision exact-sign orient2d and incircle predicates without FMA (Shewchuk 1997). Evaluates radial zone width at every nearest-diagram vertex, every farthest-diagram vertex, and every nearest-edge by farthest-edge intersection (Roy and Zhang 1992), returning the global minimum with total-order tie-break on centre coordinates and the critical boundary contacts."
applicability = "At least 4 distinct planar points in SI metres, not all collinear. Coordinates finite and not subnormal; deterministic (D0) with no solver iterations."
references = [
  "Roy, U. and Zhang, X. (1992). Establishment of a pair of concentric circles with the minimum radial separation for assessing roundness error. Computer-Aided Design 24(3), 161-168 [unverified citation details].",
  "Shewchuk, J. R. (1997). Adaptive precision floating-point arithmetic and fast robust geometric predicates. Discrete & Computational Geometry 18(3), 305-363.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Fewer than 4 distinct points: TooFewPoints.",
  "All points collinear (fewer than 3 strict convex-hull vertices): Collinear.",
  "Non-finite or subnormal coordinates: NonFinite or Subnormal.",
]
validation = "Seeded 500-case brute-force oracle suite fixtures/fit/vor-small-v1 (make_vor_fixtures.py) agreeing within 1e-12 m with identical critical sets, 900 sets with points in line, duplicates, close pairs and flat arcs against every crossing of two bisectors, 2000-point latency check (< 200 ms), and equal output bits for repeated runs and permuted points (there is no pinned digest across targets)."
"#,
    r#"# Spec card (KRN.LSQ.RND). Cite designators and clause numbers only; never paste standards text.
id = "fit.circle3.ls@1.0.0"
title = "Least-squares circle in space"
method = "Minimises the sum of squared 3D distances to the circle over centre, normal and radius jointly on centred, scaled data by Levenberg-Marquardt (fid_solv::nlls) with an analytic Jacobian; each point contributes its height over the circle's plane and its in-plane radial deviation, whose squares sum to its squared distance. The normal is two tangent-plane parameters about the start normal, the normal of the least-squares plane (fit.plane.ls); the start circle is the algebraic (Kasa) circle in that plane. Optional fixed radius. Residuals are signed 3D distances, negative inside the radius."
applicability = "At least 3 points, not collinear, with angular coverage at least thresholds.min_coverage (30 degrees through ls_rnd::default_params [unverified]; the contract's own default is 20 degrees). The condition estimate at the solution must be at most thresholds.cond_max (1e8 [unverified]), else ill_conditioned."
references = [
  "Shakarji, C. M. (1998). Least-squares fitting algorithms of the NIST algorithm testing system. Journal of Research of the National Institute of Standards and Technology 103(6).",
  "Forbes, A. B. (1989). Least-squares best-fit geometric elements. NPL Report DITC 140/89. [unverified citation]",
  "More, J. J. (1978). The Levenberg-Marquardt algorithm: implementation and theory. Lecture Notes in Mathematics 630.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Short arcs: the tilt of the plane about the chord, the centre and the radius are weakly determined; below the coverage threshold the fit is refused with insufficient_coverage.",
  "The tangent-plane parameters are singular 90 degrees from the start normal; the plane fit keeps the start close, so this is not reached on valid data.",
  "Collinear points: Collinear; a degenerate start plane or algebraic circle: IllConditioned.",
]
validation = "Decimal (60-digit) Gauss-Newton reference of the same least-squares problem: fixtures/fit/rnd-partial-v1 (make_rnd_fixtures.py), including centres 1 km from the origin, checked on x86-64, ARM64 and wasm32. Pending: PTB TraCIM Gaussian and NIST ATS circle sets through UNC.RDL (D-038)."
"#,
    r#"# Spec card (KRN.LSQ.AXIS.CONE). Cite designators and clause numbers only; never paste standards text.
id = "fit.cone.ls@1.0.0"
title = "Least-squares cone"
method = "Minimises the sum of squared orthogonal distances e_i = (rho_i - r) cos(alpha) - t_i sin(alpha) to the generator line in each point's meridian plane, on centred, scaled data, by Levenberg-Marquardt (fid_solv::nlls) with an analytic Jacobian. Parameters: the axis by two tangent-plane parameters about the current axis, the axis point in the normal plane, the radius r at that point and the half-angle alpha; there is no apex parameter. After each converged solve the cone is put in canonical form (alpha in (0, pi/2), the axis from the apex into the cone), re-anchored at the foot of the perpendicular from the centroid with the radius there, and the solve repeated (at most 8 rounds). Every start of the KRN.LSQ.INIT StartSpec (8 seeded starts) runs through fid_solv::mstart; the lowest objective wins and local_optimum_only is set when the converged starts disagree. Optional fixed half-angle. The apex is computed only for output and reported only within apex_report_limit_m of the reference point."
applicability = "At least 6 points, not coplanar. Ill-posed cones are refused with ill_conditioned (IllPosedCone, with the half-angle and the condition number): a fitted half-angle within near_zero of 0 (near-cylinder) or within near_ninety of 90 degrees (near-plane), 0.1 degree each by default [unverified], or a scaled-Jacobian condition estimate above cond_limit (300 by default [unverified]), which a short axial extent or a narrow radial band produces. The shared thresholds.cond_max applies too, and an ill-conditioned later solve round fails its start. Standard uncertainties sigma * sqrt(diag((J^T J)^-1)) of the axis, point, radius and half-angle are reported; an axis uncertainty above max_axis_u_rad (1 mrad by default [unverified]) sets weak_axis, which the Fit trait refuses with ill_conditioned. A fit whose residual RMS is not below (1 + 1e-9) times the least-squares plane's is refused with implausible_fit; suspect_axis is set above 0.3 times it [unverified]. The Fit trait refuses flagged fits (flagged_fit). Reference for the exclusion of wide-angle cones from testing: ISO 10360-6:2001 [unverified clause]."
references = [
  "Forbes, A. B. (1989). Least-squares best-fit geometric elements. NPL Report DITC 140/89. [unverified citation]",
  "Shakarji, C. M. (1998). Least-squares fitting algorithms of the NIST algorithm testing system. Journal of Research of the National Institute of Standards and Technology 103(6).",
  "More, J. J. (1978). The Levenberg-Marquardt algorithm: implementation and theory. Lecture Notes in Mathematics 630.",
  "ISO 10360-6:2001 (designator only; the exclusion of wide-angle cones from testing) [unverified clause]",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Near-cylinder cones: the apex is far away and poorly determined, and the cone is indistinguishable from a cylinder; refused below near_zero.",
  "Near-plane cones: the axis position is weakly determined; refused above 90 degrees minus near_ninety or by the condition limit.",
  "Short axial extent or a narrow radial band: tilting and shifting the axis become indistinguishable; refused by the condition limit.",
  "Every start converging to the same wrong axis: agreement holds, so the plane-RMS rules refuse or flag it.",
  "Coplanar points (a circle) are Coplanar with the condition number; fewer than 6 points are TooFewPoints.",
]
validation = "Decimal (60-digit) Gauss-Newton reference of the same least-squares problem: fixtures/fit/axis-cone-v1 (make_axis_cone_fixtures.py), half-angles 5 to 70 degrees, partial coverage, a fixed half-angle and axes 1 km from the origin, checked on x86-64, ARM64 and wasm32; hand-labelled ill-posed cases at 0.01 and 89.99 degrees and a short band. Pending: PTB TraCIM Gaussian and NIST ATS cone sets through UNC.RDL (D-038)."
"#,
    r#"# Spec card (KRN.MZ.EXT.CONE). Cite designators and clause numbers only; never paste standards text.
id = "fit.cone.mz@1.0.0"
title = "Minimum-zone cone"
method = "The cone with the least maximum distance from the points along its normal: two coaxial cones of its half-angle, half the zone width inside and outside, have every point between them. Sequential linear programming on the part of the points that is farthest out: each program lowers the largest first-order distance within a step limit, points outside the band join, and the step is taken when the largest distance falls. Parameters: tilt and offset of the axis, the distance of the generator from a point of the axis, and the half-angle unless it is given; there is no apex among them. Starts: the least-squares cone (fit.cone.ls) and seven seeded places about it. Seven contacts, or six for a given half-angle, are certified against every point (KRN.SOLV.CERT) as a strict local minimum."
applicability = "At least 7 points, 6 for a given half-angle, whose least-squares cone is well posed (half-angle clear of 0 and 90 degrees, axis held to 1 mrad), covering min_coverage about the axis, none beyond the apex."
references = [
  "Conn, A. R., Gould, N. I. M. and Toint, Ph. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Another cone can have a narrower zone: nothing rules it out. Starts that end at different widths set local_optimum_only.",
  "Few or symmetric contacts leave the axis free: no certificate, and the cone of that width with the least sum of squares is given.",
  "A narrow sector or a band that is too short: insufficient_coverage, ill_conditioned.",
  "Points at or beyond the apex: ill_conditioned (measure apex).",
]
validation = "Planted zones of fixtures/fit/mz-cone-v1 (make_mz_ext_fixtures.py): seven contacts, six for a given half-angle, whose multipliers are at least 0.02 of their sum in 60-digit Decimal, half-angles 5 to 60 degrees, and lobed cones; width within 2e-15 m, axis and half-angle within 1e-12. Random cones against a random walk with a distance formula of its own. No reference data of a national institute and no published definition of this zone is known [unverified]: reference basis none."
"#,
    r#"# Spec card (KRN.MZ.EXT.CURVE). Cite designators and clause numbers only; never paste standards text.
id = "fit.curve2d.mz@1.0.0"
title = "Minimum zone of a planar profile about its nominal"
method = "The place of a given curve (straight from corner to corner, open or closed) in its plane at which the largest distance of the points from it is least; the zone is the even band about the placed curve that holds every point, twice that distance wide. It is form alone, without datums. Each point belongs to the nearest piece, ties by the lower number. Start: least-squares places, from the curve as it is given, from 24 directions with the centres on each other, and from the hollows of the least sum of squares over 360 turns and, of an open curve, 240 slides along itself; every place whose root mean square is within 4 times the least one is searched, at most 12 (the one as given and the best of the others; the fit is marked when one is left out), because the narrowest zone need not be at the least squares. Sequential linear programming on the part of the points that is farthest out: each program lowers the largest first-order distance within a step limit, points outside the band join, and the step is taken when the largest distance falls. Parameters: shift and turn. Seven more seeded starts about each. Four contacts are certified against every point (KRN.SOLV.CERT) as a strict local minimum. With a fixed place nothing is searched and the zone about the curve as given is measured."
applicability = "At least 4 points near a curve that does not cross itself, covering min_coverage of its length within the given gate. A smooth nominal has to be cut into pieces short enough for the tolerance."
references = [
  "Conn, A. R., Gould, N. I. M. and Toint, Ph. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Another place can have a narrower zone: nothing rules it out. Starts that end at different widths set local_optimum_only.",
  "A symmetric curve has several places that are as good: the one with the least turn from the given place is preferred, and the points do not tell which is the right one.",
  "A curve that can move along itself, such as a line or a circle, also when a circle is given by many corners, has no definite place: the result says that the place is loose. A closed curve that is nearly round and an open one that is nearly straight also set local_optimum_only: another turn or slide can have a narrower zone. A caller that cannot be told so gets ill_conditioned (measure play).",
  "Points on a part of the curve only: insufficient_coverage.",
  "A curve that crosses itself has no sides: it is not looked for, and the signs are wrong there.",
]
validation = "Planted zones of fixtures/fit/mz-curve-v1 (make_mz_ext_fixtures.py): a wing section, a cam and an open arc, shifted by up to 1 m and turned by up to 3 rad, with four contacts whose multipliers are at least 0.02 of their sum in 60-digit Decimal; width within 2e-15 m, shift within 1e-12 m, turn within 2e-11 rad. The distance against every piece looked at alone. Circles against random walks of the centre, and a straight line against every pair of points. No reference data of a national institute and no published definition of this zone is known [unverified]: reference basis none."
"#,
    r#"# Spec card (KRN.LSQ.AXIS.CYL). Cite designators and clause numbers only; never paste standards text.
id = "fit.cylinder.ls@1.0.0"
title = "Least-squares cylinder"
method = "Minimises the sum of squared orthogonal distances r_i = dist(p_i, axis) - R on centred, scaled data by Levenberg-Marquardt (fid_solv::nlls) with an analytic Jacobian. The axis is two tangent-plane parameters about the current axis plus the axis point in the normal plane; after each converged solve the axis is re-anchored at the foot of the perpendicular from the centroid and the solve repeated (at most 8 rounds). Every start of the KRN.LSQ.INIT StartSpec (8 seeded starts in a 15 degree, 10 percent box) runs through fid_solv::mstart; the lowest objective wins and local_optimum_only is set when the converged starts disagree. Unless a direction or a start is given, the three principal axes and 49 fixed directions are then tried with at most 80 of the points, and the starts run again about the best cylinder if it is better on all points. Optional fixed radius (R is not a parameter) and fixed axis direction (a circle fit of the projected points). With at least 512 points each start first takes up to 8 steps on 128 of them, kept only when they lower the sum over all points."
applicability = "At least 5 points, not coplanar. A converged fit whose residual RMS is not below (1 + 1e-9) times that of the best plane its family tends to as the radius grows (the least-squares plane; with a fixed axis direction the best plane containing it; none with a fixed radius) is refused with implausible_fit: it is not the global optimum, or none exists. suspect_axis (axis weakly determined or wrong) is set when the RMS exceeds 0.3 times the least-squares plane's [unverified]; points on two rings have wrong minima below that, which the search is for. The Fit trait refuses flagged fits (flagged_fit); fit_cylinder returns them with their flags. Short noisy arcs can be ambiguous; they are flagged or refused, not returned unflagged through the trait."
references = [
  "Forbes, A. B. (1989). Least-squares best-fit geometric elements. NPL Report DITC 140/89. [unverified citation]",
  "Shakarji, C. M. (1998). Least-squares fitting algorithms of the NIST algorithm testing system. Journal of Research of the National Institute of Standards and Technology 103(6).",
  "More, J. J. (1978). The Levenberg-Marquardt algorithm: implementation and theory. Lecture Notes in Mathematics 630.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Every start converging to the same wrong axis (half cylinders near 1.07 radii long, review of #358): agreement holds, so the plane-RMS rules refuse or flag it.",
  "The search for a better cylinder is no proof: the result can still be a local optimum without a flag. It was for 2 of 17 398 random sets in the measurement of KRN.LSQ.AXIS.CYL, and more often for points on a spiral or on one ring with a few points far from it.",
  "With a fixed radius, suspect_axis mostly measures the mismatch between the fixed and the data's radius.",
  "Short arcs with little curvature against the noise have a flat valley of near-equal cylinders: local_optimum_only.",
  "Coplanar points (a circle) are Coplanar with the condition number; fewer than 5 points are TooFewPoints.",
]
validation = "Decimal (60-digit) Gauss-Newton reference of the same least-squares problem: fixtures/fit/axis-cyl-v1 (make_axis_cyl_fixtures.py), including half cylinders near 1.066 radii and axes 1 km from the origin, checked on x86-64, ARM64 and wasm32. Pending: PTB TraCIM Gaussian and NIST ATS cylinder sets through UNC.RDL (D-038)."
"#,
    r#"# Spec card (KRN.ENV.MCC.CYL). Cite designators and clause numbers only; never paste standards text.
id = "fit.cylinder.mc@1.0.0"
title = "Minimum circumscribed cylinder"
method = "The smallest cylinder containing every point. Parameters: two tangent-plane axis parameters, two axis offsets and the radius about the least-squares cylinder's axis (fit.cylinder.ls, anchored at mid-height). Each step of fid_solv::seq solves the LP of the linearised rows dist(p_i, axis) - R <= 0 with a trust-region bound; every start's final active set is certified by fid_solv::cert (recomputed optimum with proven bounds, proven KKT check). 8 seeded starts in the tilt and offset box the least-squares zone allows run through fid_solv::mstart; local_optimum_only is set when the certified starts disagree, a start converged without a certificate, or the least-squares start was flagged. The radius is recomputed from the contacts and the final axis. With a fixed axis direction the convex 2D problem is solved and its certified optimum is global. Global cross-check of a free-direction fit: a branch and bound over a cap cover of every axis direction (icosahedral faces split into four, best first), with lower bounds over each cap from a farthest projected pair and from support sets (Lipschitz in the direction) and upper bounds from feasible cylinders at cap centres (convex hull, rotating calipers, smallest enclosing circle); a smaller feasible cylinder, or a cap left undecided at the depth or work limit, makes the fit local_optimum_only. When no start is certified (even, oval or exact sections, whose contacts are no vertex) form-scaled linear programs and Newton steps on the optimality conditions find the axis, which has no certificate and is returned only when the cross-check passes; a neighbourhood bound about the contacts helps that check. The check asks for 1e-9 of the radius first and 1 % of the zone about the axis when that cannot be decided; the tolerance that it passed is reported. The fixed direction falls back to the smallest circle with its duality gap."
applicability = "At least 5 points, not coplanar, not a disc (axial thickness at least 0.01 of the half width). The certificate proves a strict local minimum, not a global one (free direction). Fits refused: a certified radius above the feasible least-squares-axis radius (implausible_fit: not the global optimum) and a point outside the recomputed radius by more than 1e-12 m (side_violation). suspect_axis (axis weakly determined or wrong) is set when the zone about the fitted axis exceeds 3 times the zone about the least-squares axis [unverified]. The Fit trait refuses flagged fits and strict local minima whose global cross-check did not pass (flagged_fit). Oval cross-sections (four contacts for a free direction, two for a fixed one) have no certificate and stand on the cross-check. Their axis is determined only to about sqrt(2 r e) for a rounding e of the points, because the envelope is flat across the line of the contacts."
references = [
  "Anthony, G. T. et al. (1996). Reference software for finding Chebyshev best-fit geometric elements. Precision Engineering 19. [unverified citation]",
  "Conn, A. R., Gould, N. I. M. and Toint, Ph. L. (2000). Trust-Region Methods. SIAM.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Non-convex in the axis: different starts can certify different local minima (two near-equal envelope axes): local_optimum_only.",
  "Data that only covers half the circumference or a short arc has an enclosing cylinder unrelated to the measured surface: refused or flagged.",
  "Contacts tied with the active set (more than five points on the envelope): the nonlinear certificate tries the first candidate sets only; it certifies one of them, or the fit stands on the global cross-check alone, or it fails closed.",
  "A short, wide feature (a pilot diameter) can have a certified near-axis local minimum that a tilted or crosswise cylinder beats: the global cross-check finds it and sets local_optimum_only. When the cap cover cannot decide within its limits the fit is also local_optimum_only (fail closed).",
  "Oval or otherwise symmetric cross-sections give a degenerate active set (fewer contacts than parameters): refused (solver), fail closed.",
  "A disc of points has no axial extent to fix the tilt: IllConditioned with width / thickness.",
]
validation = "Planted envelopes with five KKT contacts and positive multipliers, recomputed exactly in 60-digit Decimal on the rounded points: fixtures/fit/mcc-cyl-v1 (make_mcc_cyl_fixtures.py), including an axis 1 km from the origin, 200-degree coverage, 2 000 points, short oval pilot diameters (2.5 and 5 mm long) whose near-axis local minimum is not global, and oval cross-sections; checked on x86-64, ARM64 and wasm32. Pending: open RDL reference cases (UNC.RDL.FREEZE)."
"#,
    r#"# Spec card (KRN.ENV.MCC.CYL). Cite designators and clause numbers only; never paste standards text.
id = "fit.cylinder.mc_held@1.0.0"
title = "Minimum circumscribed cylinder held by other datums"
method = "The smallest radius r with every point at most r from an axis that is held: square to a given direction (and at a given height), along a given direction through a line or at a given distance from a parallel axis, or given wholly. At most three variables are left. A branch and bound over boxes of them, each within a required fraction of the least-squares radius: the distances are bounded by their tangents and a term of the second order, a linear program gives the best weights, and the bound is computed from the weights. It ends when the radius is proven to 1e-9 of itself or at its limits; what is left open is the gap."
applicability = "At least 5 points of rank 3 of a shaft, for an axis square to a direction of a half length of at least 0.05 radii, near the given place or direction."
references = [
  "ISO 5459:2011, Geometrical product specifications (GPS) - Geometrical tolerancing - Datums and datum systems (associated features under constraints) [unverified].",
  "Horst, R. and Tuy, H. (1996). Global Optimization: Deterministic Approaches. Springer [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "The best axis is at the end of the region: UnboundedEnvelope, and no cylinder.",
  "The limits of the search are reached, for example when one point decides and the axis can slide: the result has a larger gap.",
  "Points of one section, or a cross pin without length: Coplanar, IllConditioned (length_over_radius).",
  "A hold that is not about the feature still gives a cylinder: compare radius with seen_radius, the least-squares one.",
  "Directions that are nearly parallel where they must be square: InvalidDirection; a circle of less than 0.01 radii: InvalidParams.",
  "The radius is proven and not the axis: several axes can be as good, which axis_span::held_axis_span tells.",
]
validation = "crates/fid-fit/tests/held_cyl.rs: dense scans of the one free variable, random walks in two and three. No reference data of a national institute exists [unverified]."
"#,
    r#"# Spec card (KRN.ENV.MIC.CYL). Cite designators and clause numbers only; never paste standards text.
id = "fit.cylinder.mi@1.0.0"
title = "Maximum inscribed cylinder"
method = "The largest radius r with every point at least r from an axis that stays, over the whole length of the points, within a trust region about the least-squares axis (a prism of 32 facets, its radius a required fraction of the least-squares radius). Sequential linear programs from seeded starts on the places where the axis crosses the end planes; the vertex of five contacts is recomputed and certified, or where evenly spaced points give no such vertex the axis follows from the contacts and rests on the proof alone. An inequality about the contacts proves the optimum in a neighbourhood, and a branch and bound in the rest of the region. With a fixed direction: the maximum inscribed circle of the projected points."
applicability = "At least 5 points of rank 3 around a bore, of a half length of at least 0.05 radii. The points must surround the axis: on a sector of the bore the envelope is unbounded."
references = [
  "ISO 14405-1:2016, Geometrical product specifications (GPS) - Dimensional tolerancing - Part 1: Linear sizes (maximum inscribed associated size) [unverified].",
  "Conn, A. R., Gould, N. I. M. and Toint, P. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "The axis ends on the boundary of the region: UnboundedEnvelope, and no envelope.",
  "Bores of negligible length: IllConditioned (length_over_radius); too few or coplanar points: TooFewPoints, Coplanar.",
  "The optimum is no vertex of five contacts (even or exact points) and the axis found from the contacts cannot be proven: SeqFailed.",
  "The branch and bound runs out of its limits, or the least-squares start is flagged: local_optimum_only, refused by the Fit trait (flagged_fit).",
  "A single point inside the bore, such as dust, is a contact and sets the size: remove it before the fit.",
]
validation = "fixtures/fit/mic-cyl-v1 (make_mic_cyl_fixtures.py): bores of 60 to 200 000 points with five planted contacts, form, taper, tilted axes and one 700 m from the origin: radius, axis and contacts, each proven global; quarter bores refused. No reference data of a national institute exists [unverified]. Output bits pinned on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.ENV.MIC.CYL). Cite designators and clause numbers only; never paste standards text.
id = "fit.cylinder.mi_held@1.0.0"
title = "Maximum inscribed cylinder held by other datums"
method = "The largest radius r with every point at least r from an axis that is held: square to a given direction (and at a given height), along a given direction through a line or at a given distance from a parallel axis, or given wholly. At most three variables are left. A branch and bound over boxes of them, each within a required fraction of the least-squares radius: the distances are bounded by their tangents and a term of the second order, a linear program gives the best weights, and the bound is computed from the weights. It ends when the radius is proven to 1e-9 of itself or at its limits; what is left open is the gap."
applicability = "At least 5 points of rank 3 around a bore, for an axis square to a direction of a half length of at least 0.05 radii, near the given place or direction."
references = [
  "ISO 5459:2011, Geometrical product specifications (GPS) - Geometrical tolerancing - Datums and datum systems (associated features under constraints) [unverified].",
  "Horst, R. and Tuy, H. (1996). Global Optimization: Deterministic Approaches. Springer [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "The best axis is at the end of the region: UnboundedEnvelope, and no cylinder.",
  "The limits of the search are reached, for example when one point decides and the axis can slide: the result has a larger gap.",
  "Points of one section, or a cross bore without length: Coplanar, IllConditioned (length_over_radius).",
  "A hold that is not about the feature still gives a cylinder: compare radius with seen_radius, the least-squares one.",
  "Directions that are nearly parallel where they must be square: InvalidDirection; a circle of less than 0.01 radii: InvalidParams.",
  "The radius is proven and not the axis: several axes can be as good, which axis_span::held_axis_span tells.",
]
validation = "crates/fid-fit/tests/held_cyl.rs: dense scans of the one free variable, random walks in two and three, and bores with contacts planted square to the given direction, whose free fit agrees. No reference data of a national institute exists [unverified]."
"#,
    r#"# Spec card (KRN.MZ.RND.CYL). Cite designators and clause numbers only; never paste standards text.
id = "fit.cylinder.mz@1.0.0"
title = "Minimum-zone cylinder (Chebyshev cylindricity)"
method = "The two coaxial cylinders closest together that have every point between them; the feature is the cylinder halfway. From the least-squares cylinder's axis (fit.cylinder.ls), sequential linear programming (KRN.SOLV.SEQ) in two tilts, two offsets and the two radii, on a subset of the points that grows by the points furthest outside, gives a local minimum. Six contacts are certified against every point (KRN.SOLV.CERT, CertKind::Zone). Where fewer carry the minimum, as with rings of evenly spaced points, Newton's method on the optimality conditions of those contacts gives the axis and there is no certificate. The width is then measured over every point. A branch and bound over every axis direction (icosahedral faces split into four, smallest bound first), with lower bounds from the exact minimum-zone circle (KRN.MZ.VOR) and the minimum-width strip of the projected points (all that matter, and those of a few short slabs across the part), either finds a narrower zone, from which the fit starts again and the search goes on, or proves a lower bound of the width."
applicability = "At least 6 points of rank 3 that cover thresholds.min_coverage about the axis and reach along it at least 0.01 of the radius. The result brackets the least width between the proven lower bound and the width of the fit; without the flag local_optimum_only the two differ by at most 1 % of the width plus 2e-12 of the size of the part, and by 0.01 % where the search finishes. An axis further than 8192 sizes from the part is not looked for. Finite SI metre coordinates."
references = [
  "ISO 12180-1:2011, Geometrical product specifications (GPS) - Cylindricity - Part 1: Vocabulary and parameters of cylindrical form.",
  "Carr, K. and Ferreira, P. (1995). Verification of form tolerances, Part II: Cylindricity and straightness of a median line. Precision Engineering 17. [unverified citation]",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Angular coverage below thresholds.min_coverage: InsufficientCoverage.",
  "Points that reach along the axis less than 0.01 of the radius: IllConditionedMeasure, measure aspect.",
  "The least-squares cylinder cannot be fitted: its error.",
  "The search ends at its limit with the width not proven to within 1 %: local_optimum_only, and the Fit trait refuses the fit (flagged_fit). This happens for points that are no cylinder (a ball, some boxes), for some narrow sectors with few points or rings, and for a few parts measured in few rings. It can take tens of seconds, and so can even rings with one dent or bump, whose fit is then not marked.",
  "A part that two parallel planes hold more closely than any cylinder found: local_optimum_only.",
  "The local solver fails: SeqFailed.",
]
validation = "Planted zones with six contacts and positive multipliers found in exact rational arithmetic: fixtures/fit/mz-cyl-v1 (make_mz_cyl_fixtures.py), with lobing, taper and bending, full and half circumference, and an axis 1 km from the origin; oval sections whose least width follows from symmetry; an output-digest pin checked on x86-64, ARM64 and wasm32. Pending: open RDL reference cases (UNC.RDL.FREEZE)."
"#,
    r#"# Spec card (KRN.ENV.TAN.CYL). Cite designators and clause numbers only; never paste standards text.
id = "fit.cylinder.tan_l1@1.0.0"
title = "Constrained L1 tangential cylinder"
method = "The cylinder inside a bore or around a shaft that every point leaves on its material side, with the smallest sum of the depths. Linear programs on the places where the axis crosses two planes, inside a box that grows and shrinks, from the least-squares axis and seeded starts near it; a free radius is that of the point that decides it. The radius and the direction can be given. With a fixed direction a branch and bound proves the optimum to a millionth of the objective; with a free one it is the best of the starts and not proven."
applicability = "Points that have a least-squares cylinder, and the side. The axis stays within half the radius of the least-squares one; a result on that limit is refused. The objective is in metres. Which variant a datum needs is a question of the standard and its edition; there is no default."
references = [
  "Shakarji, C. M. and Srinivasan, V. (2012 to 2015). Papers on datum establishment by constrained least squares and L1 fitting [unverified citation].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "A given radius that is proven to be too large for the bore or too small for the shaft: undefined, no_feasible_tangent.",
  "A given radius with room at the optimum: undefined, no_contact.",
  "Without a proof the result is marked local_optimum_only, and the Fit trait refuses it (flagged_fit).",
  "A burr on the material-free side carries the cylinder, as it carries a gauge.",
]
validation = "tests/tan_cyl.rs: three-lobed bores and shafts of 48 to 960 points in a leaning axis, whose optimum follows from their symmetry, in all variants, sides, and with a free and a fixed direction; 160 random clouds that neither 4000 random steps from the result nor, with a fixed direction, a grid over half the radius beat. Output bits pinned on x86-64 and wasm32."
"#,
    r#"# Spec card (KRN.ENV.TAN.CYL). Cite designators and clause numbers only; never paste standards text.
id = "fit.cylinder.tan_l2@1.0.0"
title = "Constrained L2 tangential cylinder"
method = "The cylinder inside a bore or around a shaft that every point leaves on its material side, with the smallest sum of the squared depths. Linear and quadratic programs on the places where the axis crosses two planes, inside a box that grows and shrinks, from the least-squares axis and seeded starts near it; a free radius is that of the point that decides it. The radius and the direction can be given. With a fixed direction a branch and bound proves the optimum to a millionth of the objective; with a free one it is the best of the starts and not proven."
applicability = "Points that have a least-squares cylinder, and the side. The axis stays within half the radius of the least-squares one; a result on that limit is refused. The objective is in square metres. Which variant a datum needs is a question of the standard and its edition; there is no default."
references = [
  "Shakarji, C. M. and Srinivasan, V. (2012 to 2015). Papers on datum establishment by constrained least squares and L1 fitting [unverified citation].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "A given radius that is proven to be too large for the bore or too small for the shaft: undefined, no_feasible_tangent.",
  "A given radius with room at the optimum: undefined, no_contact.",
  "Without a proof the result is marked local_optimum_only, and the Fit trait refuses it (flagged_fit).",
  "A burr on the material-free side carries the cylinder, as it carries a gauge.",
]
validation = "tests/tan_cyl.rs: three-lobed bores and shafts of 48 to 960 points in a leaning axis, whose optimum follows from their symmetry, in all variants, sides, and with a free and a fixed direction; 160 random clouds that neither 4000 random steps from the result nor, with a fixed direction, a grid over half the radius beat. Output bits pinned on x86-64 and wasm32."
"#,
    r#"# Spec card (KRN.ENV.TAN.CYL). Cite designators and clause numbers only; never paste standards text.
id = "fit.cylinder.tan_minimax@1.0.0"
title = "External minimax tangential cylinder"
method = "The cylinder inside a bore or around a shaft that every point leaves on its material side, with the smallest largest depth. Linear programs on the places where the axis crosses two planes, inside a box that grows and shrinks, from the least-squares axis and seeded starts near it; a free radius is that of the point that decides it. The radius and the direction can be given. It is the minimum zone, laid on its inner or outer cylinder, and with a free radius and direction proven as far as that is. With a fixed direction a branch and bound proves it to a millionth. With a given radius and a free direction it is not proven."
applicability = "Points that have a least-squares cylinder, and the side. The axis stays within half the radius of the least-squares one; a result on that limit is refused. The objective is in metres. Which variant a datum needs is a question of the standard and its edition; there is no default."
references = [
  "Shakarji, C. M. and Srinivasan, V. (2012 to 2015). Papers on datum establishment by constrained least squares and L1 fitting [unverified citation].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "A given radius that is proven to be too large for the bore or too small for the shaft: undefined, no_feasible_tangent.",
  "A given radius with room at the optimum: undefined, no_contact.",
  "Without a proof the result is marked local_optimum_only, and the Fit trait refuses it (flagged_fit).",
  "A burr on the material-free side carries the cylinder, as it carries a gauge.",
]
validation = "tests/tan_cyl.rs: three-lobed bores and shafts of 48 to 960 points in a leaning axis, whose optimum follows from their symmetry, in all variants, sides, and with a free and a fixed direction; 160 random clouds that neither 4000 random steps from the result nor, with a fixed direction, a grid over half the radius beat. Output bits pinned on x86-64 and wasm32."
"#,
    r#"# Spec card (KRN.LSQ.PLAN2D.ELL). Cite designators and clause numbers only; never paste standards text.
id = "fit.ellipse.ls@1.0.0"
title = "Least-squares orthogonal-distance ellipse in a plane"
method = "Projects the points orthogonally onto the projection plane (default z = 0; in-plane frame as fit.line2.ls) and minimises the sum of squared orthogonal in-plane distances to the ellipse on centred, scaled data by Levenberg-Marquardt (fid_solv::nlls) over centre, semi-axes and orientation, with an analytic Jacobian. Each distance comes from a foot point found by Newton on the foot-point equation, safeguarded by bisection, at most 50 evaluations, accepted when its tangent residual (with a first-order rounding bound) is at most 1e-12 m [unverified]. The start is the ellipse-specific direct least-squares conic fit, a 3 x 3 generalised eigenproblem reduced through blocked Householder QR, an SVD and a symmetric eigendecomposition (fid_num::la). The result is normalised to a >= b and an orientation in [0, pi)."
applicability = "At least 5 projected points, not collinear. A start or fit whose axis ratio b/a is within ratio_tol of 1 (1e-3 by default [unverified]) is refused with ill_conditioned (measure axis_ratio): the orientation of a near-circle is undefined; fit those with fit.circle2.ls. The condition estimate at the solution must be at most thresholds.cond_max (1e8 [unverified]), else ill_conditioned. Only the projection-plane constraint and uniform weights are accepted."
references = [
  "Fitzgibbon, A., Pilu, M. and Fisher, R. B. (1999). Direct least square fitting of ellipses. IEEE Transactions on Pattern Analysis and Machine Intelligence 21(5). [unverified citation]",
  "Halir, R. and Flusser, J. (1998). Numerically stable direct least squares fitting of ellipses. WSCG 1998. [unverified citation]",
  "Ahn, S. J., Rauh, W. and Warnecke, H.-J. (2001). Least-squares orthogonal distances fitting of circle, sphere, ellipse, hyperbola, and parabola. Pattern Recognition 34(12). [unverified citation]",
  "Eberly, D. Distance from a point to an ellipse, an ellipsoid, or a hyperellipsoid. Geometric Tools. [unverified citation]",
  "More, J. J. (1978). The Levenberg-Marquardt algorithm: implementation and theory. Lecture Notes in Mathematics 630.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Near-circles: the orientation is undefined and the orientation column of the Jacobian vanishes; refused by ratio_tol on the start and on the fit.",
  "Short arcs: centre, semi-axes and orientation are strongly correlated and the noise is amplified; refused by the condition limit when extreme.",
  "Points on one non-elliptic conic (a hyperbola or parabola, to rounding): the algebraic start is not an ellipse, IllConditioned.",
  "Extreme outliers far beyond the ellipse's size: the foot-point tolerance can fall below the rounding floor of the foot-point equation, and the solve stops with a numeric foot_point_not_converged instead of a result.",
  "Collinear projections (a plane seen edge on): Collinear; fewer than 5 points: TooFewPoints.",
]
validation = "Decimal (60-digit) Gauss-Newton reference of the same least-squares problem with Eberly foot points, the propagated noise and the Decimal ellipse-specific start: fixtures/fit/ell-v1 (make_ell_fixtures.py), b/a 0.2 to 0.98, full and half arcs, a tilted plane, a centre 1 km out and a noise-free ellipse, checked on x86-64, ARM64 and wasm32; a hand-labelled near-circle. No NMI reference data exist for ellipses [unverified]."
"#,
    r#"# Spec card (KRN.MZ.EXT.ELL). Cite designators and clause numbers only; never paste standards text.
id = "fit.ellipse.mz@1.0.0"
title = "Minimum-zone ellipse in a plane"
method = "The ellipse in the projection plane with the least maximum orthogonal distance from the points. Sequential linear programming on the part of the points that is farthest out: each program lowers the largest first-order distance within a step limit, points outside the band join, and the step is taken when the largest distance falls. Parameters: centre, direction and semi-axes; the foot of each point as in fit.ellipse.ls. Starts: the least-squares ellipse and seven seeded places about it. Six contacts are certified against every point (KRN.SOLV.CERT) as a strict local minimum, with bounds of the distance from the radius of curvature."
applicability = "At least 5 points around an ellipse whose axis ratio differs from 1 by more than ratio_tol, covering min_coverage about its centre."
references = [
  "Conn, A. R., Gould, N. I. M. and Toint, Ph. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Another ellipse can have a narrower zone: nothing rules it out. Starts that end at different widths set local_optimum_only.",
  "Fewer contacts: no certificate, and the ellipse of that width with the least sum of squares is given.",
  "A short arc: insufficient_coverage. A circle has no axes: ill_conditioned (measure axis_ratio).",
]
validation = "Planted zones of fixtures/fit/mz-ell-v1 (make_mz_ext_fixtures.py): six contacts whose multipliers are at least 0.02 of their sum in 60-digit Decimal, axis ratios 0.3 to 0.95; width within 2e-15 m, centre and semi-axes within 1e-12 m. Random ellipses against a random walk with feet by bisection. No reference data of a national institute and no published definition of this zone is known [unverified]: reference basis none."
"#,
    r#"# Spec card (KRN.LSQ.LIN). Cite designators and clause numbers only; never paste standards text.
id = "fit.line2.ls@1.0.0"
title = "Least-squares 2D line in a projection plane"
method = "Points are projected orthogonally onto a given plane (default z = 0) in a pinned in-plane frame; the line passes through the projected centroid along the eigenvector of the larger eigenvalue of the 2 x 2 centred scatter matrix (cyclic Jacobi of fid_num::la::sym_eig, KRN.NUM.LA.EIG). A fixed direction is projected onto the plane instead. Residuals are signed in-plane distances."
applicability = "At least 2 points not all coincident after projection; the ratio of the smaller to the larger scatter eigenvalue must be at most thresholds.eig_ratio_max. Default 0.9: a perturbation of the scatter matrix of relative size eps turns the direction by at most eps / (1 - ratio) radians (Davis-Kahan bound), so the amplification is at most 10. A fixed direction must not be (nearly) normal to the plane."
references = [
  "Shakarji, C. M. (1998). Least-squares fitting algorithms of the NIST algorithm testing system. Journal of Research of the National Institute of Standards and Technology 103(6).",
  "Golub, G. H. and Van Loan, C. F. (2013). Matrix Computations, 4th ed., section 8.5 (Jacobi methods).",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Points spread evenly in all in-plane directions (a ring) have no unique line direction: IllConditioned.",
  "A projection plane far from the data adds rounding in the projected coordinates (about 1e-13 m at 1 km).",
]
validation = "Bit-exact model and 80-digit exact reference: fixtures/fit/lin-synth-v1 (make_lin_fixtures.py), checked on x86-64, ARM64 and wasm32. Pending: reference sets through UNC.RDL."
"#,
    r#"# Spec card (KRN.MZ.LIN.FLAT). Cite designators and clause numbers only; never paste standards text.
id = "fit.line2.mz@1.0.0"
title = "Minimum-zone 2D line (Chebyshev straightness in a plane)"
method = "Projects 3D points into the caller's projection plane (default XY), centres and power-of-two scales them, fits the orthogonal least-squares 2D line, and computes the global minimum strip width by exact convex hull (adaptive orient2d) and rotating calipers. In the local frame (u along the caliper-optimal hull edge, the least-squares direction only for exactly collinear points; w along the left normal divided by exact power-of-two form scale k), solves for parallel bounding lines w = c + a u and w = e + a u minimising exact orthogonal zone width (c - e) / sqrt(1 + k^2 a^2) subject to linear constraints via sequential LP (KRN.SOLV.SEQ) from slope 0 and two ring slopes, and certifies a 3-row (2-1 or 1-2) KKT active-set vertex (KRN.SOLV.CERT, CertKind::Zone), a strict local minimum. local_optimum_only is false only when the certified width is within GLOBAL_TOL (1e-11 m) of the caliper width (or for the closed-form fixed-direction and zero-width cases); otherwise the smallest certified width is returned flagged. Above 2048 points the sequential LP runs on a subset that takes in the points outside the zone until none is left; the contacts are then certified against every point. Reports the mid-zone line and recomputes the zone width from the critical point set."
applicability = "At least 2 distinct points projected into a plane (at least 1 with a fixed direction). Finite, non-subnormal SI metre coordinates. Exact collinear input yields width 0.0 closed-form."
references = [
  "ISO 12780-1:2011, Geometrical product specifications (GPS) - Straightness - Part 1: Vocabulary and parameters of straightness.",
  "Conn, A. R., Gould, N. I. M. and Toint, P. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Fewer than 2 points (or 1 with fixed direction) or coincident projected points: TooFewPoints or Collinear.",
  "Solver or KKT certification fails across all deterministic starts: SeqFailed (fail closed, never returns an uncertified iterate).",
  "Certified zone leaves a point outside beyond SIDE_TOL: SideViolation (fail closed).",
  "No certified start within GLOBAL_TOL of the caliper width: the smallest certified width is returned with local_optimum_only = true (not proven global).",
]
validation = "Exact rational analytical generator fixtures/fit/mz-flat-v1 (make_mz_flat_fixtures.py) including 1 km offset from origin, independent active-set width recomputation bit-identity check, an acute-triangle case whose least-squares start is a non-global local minimum checked against a brute force over pair directions, and an output-digest pin checked in CI on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.ENV.TAN.LINE). Cite designators and clause numbers only; never paste standards text.
id = "fit.line2.tan_l1@1.0.0"
title = "Constrained L1 tangential line in a plane"
method = "The line in the projection plane (default z = 0) that touches the points from their material-free side with the smallest sum of depths. The sum is the number of points times the distance of their centroid from the line and concave between the normals of the outer edges of the convex hull (monotone chain, exact orientation predicate), so every edge is evaluated and the best is the global optimum over all outward normals. With a fixed direction: the line through the extreme point."
applicability = "At least 2 projected points that are not one place, and an outward direction that is not perpendicular to the plane. The objective is in metres. Which variant a datum needs is a question of the standard and its edition; there is no default."
references = [
  "Shakarji, C. M. and Srinivasan, V. (2012 to 2015). Papers on datum establishment by constrained least squares and L1 fitting [unverified citation].",
  "Shewchuk, J. R. (1997). Adaptive precision floating-point arithmetic and fast robust geometric predicates. Discrete and Computational Geometry 18(3).",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Points seen along the edge: no outward side (ill_conditioned, measure side).",
  "A burr or an outlier on the material-free side carries the line, as it carries a straight edge.",
  "Two optima that are equal within rock_tol: the rocking report names both contact sets.",
]
validation = "fixtures/fit/tan-line-v1 (make_tan_line_fixtures.py): the definition of the objective in 60-digit Decimal over every normal that can hold an optimum, ten profiles of 3 to 40 points, rough, stepped, convex, concave, in a tilted plane and 100 m out: objective, normal and contacts. Edges of up to 20 000 points against turned lines. Output bits pinned on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.ENV.TAN.LINE). Cite designators and clause numbers only; never paste standards text.
id = "fit.line2.tan_l2@1.0.0"
title = "Constrained L2 tangential line in a plane"
method = "The line in the projection plane (default z = 0) that touches the points from their material-free side with the smallest sum of squared depths. It rests on one or two points; they are found by exchange on a strictly convex quadratic program whose data are turned to the unit normal by repeated solution, and a dual bound proves the optimum over all outward normals. With a fixed direction: the line through the extreme point."
applicability = "At least 2 projected points that are not one place, and an outward direction that is not perpendicular to the plane. Points that are as thick as they are long have no proof and are refused (NotCertifiable). The objective is in square metres. Which variant a datum needs is a question of the standard and its edition; there is no default."
references = [
  "Shakarji, C. M. and Srinivasan, V. (2012 to 2015). Papers on datum establishment by constrained least squares and L1 fitting [unverified citation].",
  "Shewchuk, J. R. (1997). Adaptive precision floating-point arithmetic and fast robust geometric predicates. Discrete and Computational Geometry 18(3).",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Points seen along the edge: no outward side (ill_conditioned, measure side).",
  "A burr or an outlier on the material-free side carries the line, as it carries a straight edge.",
  "Two optima that are equal within rock_tol: the rocking report names both contact sets.",
]
validation = "fixtures/fit/tan-line-v1 (make_tan_line_fixtures.py): the definition of the objective in 60-digit Decimal over every normal that can hold an optimum, ten profiles of 3 to 40 points, rough, stepped, convex, concave, in a tilted plane and 100 m out: objective, normal and contacts. Edges of up to 20 000 points against turned lines. Output bits pinned on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.ENV.TAN.LINE). Cite designators and clause numbers only; never paste standards text.
id = "fit.line2.tan_minimax@1.0.0"
title = "External minimax tangential line in a plane"
method = "The line in the projection plane (default z = 0) that touches the points from their material-free side with the smallest largest depth: the outer side of the narrowest strip that holds them. The width across a direction is concave between the normals of the edges of the convex hull (monotone chain, exact orientation predicate), so every edge normal is evaluated and the best is the global optimum over all outward normals. With a fixed direction: the line through the extreme point."
applicability = "At least 2 projected points that are not one place, and an outward direction that is not perpendicular to the plane. The objective is in metres. Which variant a datum needs is a question of the standard and its edition; there is no default."
references = [
  "Shakarji, C. M. and Srinivasan, V. (2012 to 2015). Papers on datum establishment by constrained least squares and L1 fitting [unverified citation].",
  "Shewchuk, J. R. (1997). Adaptive precision floating-point arithmetic and fast robust geometric predicates. Discrete and Computational Geometry 18(3).",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Points seen along the edge: no outward side (ill_conditioned, measure side).",
  "A burr or an outlier on the material-free side carries the line, as it carries a straight edge.",
  "Two optima that are equal within rock_tol: the rocking report names both contact sets.",
]
validation = "fixtures/fit/tan-line-v1 (make_tan_line_fixtures.py): the definition of the objective in 60-digit Decimal over every normal that can hold an optimum, ten profiles of 3 to 40 points, rough, stepped, convex, concave, in a tilted plane and 100 m out: objective, normal and contacts. Edges of up to 20 000 points against turned lines. Output bits pinned on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.LSQ.LIN). Cite designators and clause numbers only; never paste standards text.
id = "fit.line3.ls@1.0.0"
title = "Least-squares 3D line"
method = "The line passes through the centroid along the eigenvector of the largest eigenvalue of the 3 x 3 centred scatter matrix (cyclic Jacobi of fid_num::la::sym_eig, KRN.NUM.LA.EIG, on centred, scaled data). With a fixed direction the line passes through the centroid along it. Residuals are orthogonal distances."
applicability = "At least 2 points not all coincident; the ratio of the second-largest to the largest scatter eigenvalue must be at most thresholds.eig_ratio_max. Default 0.9: a perturbation of the scatter matrix of relative size eps turns the direction by at most eps / (1 - ratio) radians (Davis-Kahan bound), so the amplification is at most 10."
references = [
  "Shakarji, C. M. (1998). Least-squares fitting algorithms of the NIST algorithm testing system. Journal of Research of the National Institute of Standards and Technology 103(6).",
  "Golub, G. H. and Van Loan, C. F. (2013). Matrix Computations, 4th ed., section 8.5 (Jacobi methods).",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Points on a circle (with or without noise), or any set with two nearly equal leading principal moments, have no unique direction: IllConditioned with the eigenvalue ratio.",
  "Orthogonal-distance residuals are unsigned, so their mean is not zero.",
]
validation = "Bit-exact model and 80-digit exact reference: fixtures/fit/lin-synth-v1 (make_lin_fixtures.py), checked on x86-64, ARM64 and wasm32. Pending: PTB TraCIM Gaussian and NIST ATS line sets through UNC.RDL once their terms are settled (D-038)."
"#,
    r#"# Spec card (KRN.MZ.LIN.LINE3). Cite designators and clause numbers only; never paste standards text.
id = "fit.line3.mz@1.0.0"
title = "Minimum-zone 3D line (Chebyshev axis straightness in space)"
method = "Starts from the orthogonal least-squares line. Measures every distance within the slice across the current axis, finds the line whose largest such distance is least (a convex problem in five unknowns, solved by a barrier method and Newton's method on the contacts), and repeats from that line until the radius stops shrinking; but for rounding, no round makes the zone wider. The weights of the contacts give a lower bound of the slice radius, and the largest tilt that a better line can have turns it into a lower bound for every line. Where that is more than 1 % below the radius (short parts), the search over all axis directions of fit.cylinder.mc decides, and a better direction it finds is a new start; a second search with little work looks for a direction that is better by more than 1e-6. Reports the axis, the diameter from the critical points at the final axis, and the lower bound."
applicability = "At least 2 points that do not coincide (1 for a fixed direction). Extent along the axis at least aspect_min times the largest distance from it (default 2.0)."
references = [
  "ISO 12780-1:2011, Geometrical product specifications (GPS) - Straightness - Part 1: Vocabulary and parameters of straightness.",
  "Boyd, S. and Vandenberghe, L. (2004). Convex Optimization. Cambridge University Press (barrier method) [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Extent along the axis below aspect_min times the largest distance from it (disc-like points): IllConditionedMeasure { measure: aspect, value: their ratio }; a near-isotropic disc is already refused by the least-squares line (IllConditioned).",
  "Fewer than 2 points or all coincident: TooFewPoints or Collinear.",
  "Diameter not proven to within 1 % of the least one: returned with local_optimum_only = true.",
  "Short parts, and axes measured only at their two ends: without that flag the diameter can be up to 1 % above the least one. The lower bound says how far; in 1,200 such sets 3 were above the best known, by at most 1.1e-6.",
]
validation = "Exact rational 5-contact twisted-axis fixtures fixtures/fit/mz-line3-v1 (make_mz_line3_fixtures.py) including 1 km from origin, cross-check against fit.cylinder.mc@1.0.0 (KRN.ENV.MCC.CYL) within 1e-9 m, a planar bow and triangles with a known diameter, points on an exact cylinder, a straight line with rounded coordinates, the disc refusal, and an output-digest pin checked in CI on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.LSQ.CURVE.PARAB). Cite designators and clause numbers only; never paste standards text.
id = "fit.paraboloid.ls@1.0.0"
title = "Least-squares paraboloid of revolution"
method = "Minimises the sum of squared distances from the surface on centred, scaled data by Levenberg-Marquardt (fid_solv::nlls) with an analytic Jacobian over two tilts of the axis, the vertex and the curvature. The nearest point of the surface is the one root of a convex cubic in the meridian, by Newton steps from above. Starts: a linear fit of a bowl along 300 directions, the best six hollows of which are solved, and seeded tilts and shifts of the best end."
applicability = "At least 7 points, not coplanar. The relative standard uncertainty of the focal length must be at most focal_cond_limit (0.05 by default [unverified]) and that of the axis at most 5 mrad [unverified] for a result without a mark. The focal length, the direction of the axis, or both can be given."
references = [
  "Forbes, A. B. (1989). Least-squares best-fit geometric elements. NPL Report DITC 140/89. [unverified citation]",
  "More, J. J. (1978). The Levenberg-Marquardt algorithm: implementation and theory. Lecture Notes in Mathematics 630.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "A small or shallow part of the dish: the focal length is noise: ill_conditioned (measure focal_length).",
  "A shallow dish hardly shows its axis: a tilt with a shift of the vertex moves the surface only in the third order; see the uncertainties and weak_axis.",
  "Nothing proves that the least sum is found; the starts that agree are evidence.",
  "Points that are explained no better than by a plane: implausible_fit.",
]
validation = "Decimal (60-digit) Gauss-Newton reference of the same least-squares problem: fixtures/fit/parab-v1 (make_parab_fixtures.py), apertures 0.2 to 5 m, focal length 0.25 to 1.5 apertures, 10 um noise, up to 100 m from the origin; sectors and rings of random dishes, parts far beside the vertex in random directions, and focal lengths of up to 15 apertures (tests/ls_parab.rs)."
"#,
    r#"# Spec card (KRN.LSQ.LIN). Cite designators and clause numbers only; never paste standards text.
id = "fit.plane.ls@1.0.0"
title = "Least-squares plane"
method = "The plane passes through the centroid with the eigenvector of the smallest eigenvalue of the 3 x 3 centred scatter matrix as normal (cyclic Jacobi of fid_num::la::sym_eig, KRN.NUM.LA.EIG, on centred, scaled data). With a fixed normal the plane passes through the centroid with that normal. Residuals are signed distances, positive on the normal side."
applicability = "At least 3 points not collinear; the ratio of the smallest to the middle scatter eigenvalue must be at most thresholds.eig_ratio_max. Default 0.9: a perturbation of the scatter matrix of relative size eps turns the direction by at most eps / (1 - ratio) radians (Davis-Kahan bound), so the amplification is at most 10."
references = [
  "Shakarji, C. M. (1998). Least-squares fitting algorithms of the NIST algorithm testing system. Journal of Research of the National Institute of Standards and Technology 103(6).",
  "Golub, G. H. and Van Loan, C. F. (2013). Matrix Computations, 4th ed., section 8.5 (Jacobi methods).",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Nearly collinear points leave the rotation about their line ill-determined: Collinear or IllConditioned.",
  "A cloud with two similar smallest principal moments (a blob, a cube) has no unique normal: IllConditioned with the eigenvalue ratio.",
]
validation = "Bit-exact model and 80-digit exact reference: fixtures/fit/lin-synth-v1 (make_lin_fixtures.py), checked on x86-64, ARM64 and wasm32. Pending: PTB TraCIM Gaussian and NIST ATS plane sets through UNC.RDL once their terms are settled (D-038)."
"#,
    r#"# Spec card (KRN.MZ.LIN.FLAT). Cite designators and clause numbers only; never paste standards text.
id = "fit.plane.mz@1.0.0"
title = "Minimum-zone 3D plane (Chebyshev flatness)"
method = "Centres and power-of-two scales the point cloud and starts from the orthogonal least-squares plane normal. In the local orthonormal frame (u, v in LS plane, w along LS normal divided by exact power-of-two form scale k), solves for parallel bounding planes w = c + a u + b v and w = e + a u + b v minimising exact orthogonal zone width (c - e) / sqrt(1 + k^2 (a^2 + b^2)) subject to linear constraints via sequential LP (KRN.SOLV.SEQ) from slope 0 and four ring slopes, and certifies a 4-row (3-1, 1-3, or 2-2) KKT active-set vertex (KRN.SOLV.CERT, CertKind::Zone), a strict local minimum. A sufficient global test (the point W0 grad s must lie inside the hull of the active rows' subgradients of the convex vertical zone at distance at least 2 k W0 from its boundary, s being k-Lipschitz) proves the certified zone global to within GLOBAL_TOL (1e-11 m); the first start passing it is returned with local_optimum_only = false, otherwise the smallest certified width over all starts with local_optimum_only = true. Thin, well-supported data pass the test; fat or poorly supported clouds are flagged even when the result is global. Above 2048 points, and where no start certifies on all points at once, each start is solved on a subset that takes in the points outside the zone found until there are none; the contacts are then certified against every point. Reports the mid-zone plane and recomputes the zone width from the critical point set."
applicability = "At least 3 non-collinear points in 3D (at least 1 with a fixed normal). Finite, non-subnormal SI metre coordinates. Exact coplanar input yields width 0.0 closed-form."
references = [
  "ISO 12781-1:2011, Geometrical product specifications (GPS) - Flatness - Part 1: Vocabulary and parameters of flatness.",
  "Conn, A. R., Gould, N. I. M. and Toint, P. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Fewer than 3 points or collinear points (numerical rank < 2): TooFewPoints or Collinear.",
  "Solver or KKT certification fails across all deterministic starts: SeqFailed (fail closed, never returns an uncertified iterate).",
  "Certified zone leaves a point outside beyond SIDE_TOL: SideViolation (fail closed).",
  "No certified start passes the global test (fat or poorly supported clouds): the smallest certified width over all starts is returned with local_optimum_only = true (not proven global).",
]
validation = "Exact rational analytical generator fixtures/fit/mz-flat-v1 (make_mz_flat_fixtures.py) covering 3-1, 1-3, and 2-2 critical sets and 1 km offset from origin, independent active-set width recomputation bit-identity check, a regular-tetrahedron case (least-squares start at a non-global local minimum) that must be flagged local_optimum_only, and an output-digest pin checked in CI on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.ENV.TAN.PLANE). Cite designators and clause numbers only; never paste standards text.
id = "fit.plane.tan_l1@1.0.0"
title = "Constrained L1 tangential plane"
method = "The plane on the material-free side of the points with the smallest sum of depths, every point on the material side. The sum equals N times the distance from the centroid to the plane, so the optimum is the hull facet nearest the centroid. Parameters (a, b, c), rows w_i <= c + a u_i + b v_i (linear), value (N c + a U + b V - W) / sqrt(1 + a^2 + b^2). Sequential linearisation (KRN.SOLV.SEQ) from 1 + 4 ring + seeded random starts; each result certified (KRN.SOLV.CERT) as a KKT vertex of 3 active rows (strict local minimum); every certified candidate goes to the rocking report (KRN.ENV.TAN.ROCK). With a fixed normal the plane passes through the extreme point (exact)."
applicability = "At least 3 points not collinear (free normal), at least 1 (fixed normal); a material side not perpendicular to the least-squares normal. The objective definition follows published work, not standards text; to be confirmed with a GDT maintainer before release."
references = [
  "Shakarji, C. M. and Srinivasan, V. (2012 to 2015). Papers on datum plane establishment by constrained least squares and L1 fitting [unverified citation].",
  "Conn, A. R., Gould, N. I. M. and Toint, P. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "A facet whose foot point from the centroid lies at (or very near) one of its vertices has nearly zero multipliers on the other contacts; the fixed conic tolerances then leave the active set unresolved: SeqFailed (cert), no value.",
  "Several facets within rock_tol of the best: all are listed and the report says rocking.",
]
validation = "Exact rational oracle fixtures/fit/tan-plane-v1 (make_tan_plane_fixtures.py: global optimum by enumeration over hull supports, isqrt rounding), checked on x86-64, ARM64 and wasm32 with an output-bit pin."
"#,
    r#"# Spec card (KRN.ENV.TAN.PLANE). Cite designators and clause numbers only; never paste standards text.
id = "fit.plane.tan_l2@1.0.0"
title = "Constrained L2 tangential plane"
method = "The plane on the material-free side of the points with the smallest sum of squared depths, every point on the material side. With a fixed normal: the plane with that normal through the extreme point. With a free normal it rests on one to three points; they are found by exchange on a strictly convex quadratic program about the least-squares plane, whose data are turned to the unit normal by repeated solution, and a dual bound proves the optimum over every normal on the material-free side."
applicability = "Free normal: at least 3 points that are not collinear, and a form that is small against the extent. Fixed normal: at least 1 point, the normal not perpendicular to the material side. The objective is in square metres."
references = [
  "Shakarji, C. M. and Srinivasan, V. (2012 to 2015). Papers on datum plane establishment by constrained least squares and L1 fitting [unverified citation].",
  "Conn, A. R., Gould, N. I. M. and Toint, P. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Points as thick as they are wide: no proof, NotCertifiable.",
  "A burr or an outlier on the material-free side carries the plane, as it carries a surface plate.",
]
validation = "Fixed normal: exact rational oracle fixtures/fit/tan-plane-v1 (make_tan_plane_fixtures.py). Free normal: fixtures/fit/tan-l2-v1 (make_tan_line_fixtures.py), the definition of the objective in 60-digit Decimal over the normals of every point, pair and triple, eight plates of 4 to 18 points: objective, normal and contacts, and the proven bound. Output bits pinned on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.ENV.TAN.PLANE). Cite designators and clause numbers only; never paste standards text.
id = "fit.plane.tan_minimax@1.0.0"
title = "External minimax tangential plane"
method = "The plane on the material-free side of the points that touches them and has the smallest largest depth (perpendicular distance into the material); its depth range is the width of the points along its normal. Parameters (a, b, c, e) in a frame about the outward least-squares normal: tangent plane w = c + a u + b v above every point, far plane w = e + a u + b v below every point, value (c - e) / sqrt(1 + a^2 + b^2). Every constraint is linear; sequential linearisation (KRN.SOLV.SEQ) from 1 + 4 ring + seeded random starts, each result certified (KRN.SOLV.CERT) as a KKT vertex of 4 active rows, so a strict local minimum. With a fixed normal the plane passes through the extreme point (exact)."
applicability = "At least 3 points not collinear (free normal), at least 1 (fixed normal); a material side (outward direction or per-point normals) not perpendicular to the least-squares normal. Best on plates whose least-squares normal is near the minimum-width direction."
references = [
  "Shakarji, C. M. and Srinivasan, V. (2012 to 2015). Papers on datum plane establishment by constrained least squares and L1 fitting [unverified citation].",
  "Conn, A. R., Gould, N. I. M. and Toint, P. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "A face with many exactly coplanar points on either side gives more candidate bases than KRN.SOLV.CERT.AS lists: SeqFailed (cert), no value.",
  "Every start failing (iteration limit, collapsed step bound, certificate_failed): SeqFailed, never an uncertified iterate.",
]
validation = "Exact rational oracle fixtures/fit/tan-plane-v1 (make_tan_plane_fixtures.py: global optimum by enumeration over hull supports, isqrt rounding), checked on x86-64, ARM64 and wasm32 with an output-bit pin."
"#,
    r#"# Spec card (KRN.LSQ.LIN). Cite designators and clause numbers only; never paste standards text.
id = "fit.point.ls@1.0.0"
title = "Least-squares point (centroid)"
method = "Centroid of the points by fixed-order compensated sums; residuals are the distances to the centroid. Closed form, no iteration."
applicability = "At least 1 point. Coordinates in metres, finite and not subnormal; at most 2^24 points."
references = [
  "Shakarji, C. M. (1998). Least-squares fitting algorithms of the NIST algorithm testing system. Journal of Research of the National Institute of Standards and Technology 103(6).",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "A cluster with a few far outliers moves the centroid; select points first (KRN.OUT).",
  "Residuals are unsigned distances, so their mean is not zero.",
]
validation = "Bit-exact model and 80-digit exact reference: fixtures/fit/lin-synth-v1 (make_lin_fixtures.py), checked on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.LSQ.CURVE.POLY). Cite designators and clause numbers only; never paste standards text.
id = "fit.polyline.ls@1.0.0"
title = "Least-squares polyline with a given number of vertices"
method = "Minimises the sum of squared distances of points in their order along a curve from the nearest segment (ties by the lower number) by Levenberg-Marquardt over the vertices, with block tridiagonal normal equations and a new assignment at every trial step. Starts: the cuts of the points into runs with the least sum about the lines of the runs, exactly for up to 512 points or fewer than 8 for each segment and else between some short runs; runs made by joining neighbours whose common line costs least; and runs of equal length; the vertices are where neighbouring lines meet. An end that is not given is at the foot of the outermost point. The best start is the result."
applicability = "Two to 1024 vertices, at least two points for each, in space or projected onto a plane. The points have to be in order: none may fall behind any one before it by more than order_tol (0.1 mm by default [unverified]). One or both ends can be given."
references = [
  "Metrology Maven spec node KRN.LSQ.CURVE.POLY.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Nothing proves that no other polyline is better. Starts that end elsewhere and nearly as well set local_optimum_only; on a smooth curve that is the rule.",
  "Points in disorder, a closed outline whose last point comes back to the first segment, a curve that crosses itself at a point or folds back beside itself at the distance of the noise, and points closer together than their noise with a small order_tol: not_ordered.",
  "Fewer than two points on a segment: under_sampled with the number of the segment.",
  "A bend that is too slight for the noise does not hold its vertex, which can slide along: ill_conditioned (measure vertex, above a standard uncertainty of a quarter of the shorter segment beside it [unverified]).",
  "The uncertainties are those of independent noise of the points, in space of the same size in every direction: points that lie in one plane give up to 1.4 times too little without a projection plane. On a curve that is no polyline they mean little.",
]
validation = "Zig-zags with 2 to 50 vertices of fixtures/fit/poly-v1 (make_poly_fixtures.py), in space, in a plane and with given ends, with 2 um noise, against least-squares polylines in 60-digit Decimal from differences: vertices within a millionth of their standard uncertainty. Random profiles with segments of 1 to 200 mm and 3 to 1000 points: never worse than the planted polyline (tests/ls_poly.rs). No reference data of a national institute is known [unverified]: reference basis none."
"#,
    r#"# Spec card (KRN.LSQ.PLAN2D.RECT). Cite designators and clause numbers only; never paste standards text.
id = "fit.rectangle.ls@1.0.0"
title = "Least-squares rectangle with sharp or rounded corners in a plane"
method = "Projects the points orthogonally onto the projection plane (default z = 0) and minimises the sum of squared in-plane distances to the nearest of four sides and, unless the corners are sharp, four equal corner arcs by Levenberg-Marquardt (fid_solv::nlls) on centred, scaled data over centre, direction, length, width and, when it is free, the corner radius. The distance is the closed form of a rounded box, which is the distance to the nearest segment for every point at every evaluation, so the points are assigned anew each time. The start is the best of 64 bounding boxes over the range of directions, refined twice. The final assignment and the statistics of each segment are those of fid-fit plan2d_assign. The result has length >= width and the direction of the long side in [0, pi)."
applicability = "At least 5 projected points, not collinear, on every side (2) and every requested corner arc (3, or 2 with a given radius), not counting feet in the first or last hundredth of a segment [unverified]. The corner radius must stay below half the width. Of a square either pair of sides can be the long one; the choice is the same on every machine. Only the projection-plane constraint and uniform weights are accepted."
references = [
  "More, J. J. (1978). The Levenberg-Marquardt algorithm: implementation and theory. Lecture Notes in Mathematics 630.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Points near a corner can count for either segment, so there can be several local minima. Above a root mean square distance of 0.001 of the shorter half side the fit starts again from twelve neighbouring shapes, at most four rounds; that is evidence and no proof of the least sum.",
  "A side or a requested corner arc without enough points: UnderSampled with the number of the segment.",
  "A free corner radius that is not positive or reaches half the width (a slot): ill_conditioned (measure corner_radius).",
  "Rounded corners fitted as sharp ones, or the reverse: large residuals at the corners.",
  "Outliers far beyond the outline shift the bounding boxes of the start and pull the fit, as in every least-squares fit.",
]
validation = "fixtures/fit/rect-v1 (make_plan2d_fixtures.py): Gauss-Newton in 60-digit Decimal over the nearest foot on every segment with a differenced Jacobian; ten cases of 50 to 300 points with 1 um noise, among them a tilted plane, a centre 100 m out and a noise-free one: every parameter within 2e-13 m of the reference (a free corner radius 5e-12 m) and within 3 standard deviations of the planted shape, the points of every segment counted alike; hand-labelled refusals. Planted shapes of up to 50 000 points. Output bits pinned on x86-64, ARM64 and wasm32. No reference data of a national institute exists [unverified]."
"#,
    r#"# Spec card (KRN.MZ.EXT.PLAN). Cite designators and clause numbers only; never paste standards text.
id = "fit.rectangle.mz@1.0.0"
title = "Minimum-zone rectangle in a plane"
method = "The rectangle in the projection plane, with sharp or rounded corners, with the least maximum distance from the points, each from the nearest side or corner arc. For sharp corners a branch and bound over the direction finds the least width and proves it: at each direction no point is farther from the sides of the bounding box than the width. Sequential linear programming on the part of the points that is farthest out: each program lowers the largest first-order distance within a step limit, points outside the band join, and the step is taken when the largest distance falls. Parameters: centre, direction, sides and a free corner radius. Starts: for sharp corners the rectangle of the best direction, otherwise the least-squares rectangle (fit.rectangle.ls) and seven places about it. Where the contacts leave the rectangle free, the one of that width with the least sum of squares is given."
applicability = "A rectangle with enough points on every side and, with rounded corners, on every arc, as for fit.rectangle.ls. In the kernel table the corners are sharp."
references = [
  "Conn, A. R., Gould, N. I. M. and Toint, Ph. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Rounded corners: another rectangle can have a narrower zone, nothing rules it out, and starts that end at different widths set local_optimum_only. Sharp corners with points beyond a corner: the proven bound can be lower than the width; above 1 per cent local_optimum_only is set.",
  "Often one side alone decides the width, and the others have play in the zone: one_segment says when; seldom is there a certificate.",
  "A segment without enough points: under_sampled with its number.",
]
validation = "Planted zones of fixtures/fit/mz-plan-v1 (make_mz_ext_fixtures.py) in 60-digit Decimal: sharp corners, width within 3e-9 of itself; given and free corner radius with six and seven contacts, width within 2e-15 m, the shape within 1e-12 m. The bound over the direction against scans of 4000 directions. Random rectangles against a random walk with a distance formula of its own. No reference data of a national institute and no published definition of this zone is known [unverified]: reference basis none."
"#,
    r#"# Spec card (KRN.LSQ.PLAN2D.SLOT). Cite designators and clause numbers only; never paste standards text.
id = "fit.slot.ls@1.0.0"
title = "Least-squares slot with round ends in a plane"
method = "Projects the points orthogonally onto the projection plane (default z = 0) and minimises the sum of squared in-plane distances to the nearest of two parallel sides and two half circles by Levenberg-Marquardt (fid_solv::nlls) on centred, scaled data over centre, direction, distance of the end centres and width (which can be given). The distance is the closed form of a rounded box, which is the distance to the nearest segment for every point at every evaluation, so the points are assigned anew each time. The start is the best of 64 bounding boxes over the range of directions, refined twice. The final assignment and the statistics of each segment are those of fid-fit plan2d_assign."
applicability = "At least 5 projected points, not collinear, on both sides and both ends: 2 on each side and 3 on each end (2 with a given width), not counting feet in the first or last hundredth of a segment [unverified]. The end centres must be at least min_length_ratio of the width apart (0.05 by default [unverified]). The length of the feature is the distance of the end centres; the overall length is that and the width. Only the projection-plane constraint and uniform weights are accepted."
references = [
  "More, J. J. (1978). The Levenberg-Marquardt algorithm: implementation and theory. Lecture Notes in Mathematics 630.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Points near a corner can count for either segment, so there can be several local minima. Above a root mean square distance of 0.001 of the shorter half side the fit starts again from twelve neighbouring shapes, at most four rounds; that is evidence and no proof of the least sum.",
  "A side or an end without enough points: UnderSampled with the number of the segment.",
  "A nearly round slot, whose direction is undefined: ill_conditioned (measure length_over_width).",
  "Outliers far beyond the outline shift the bounding boxes of the start and pull the fit, as in every least-squares fit.",
  "A given width far from that of the points: the fit has large residuals, or none of the start's boxes is long enough (ill_conditioned).",
]
validation = "fixtures/fit/slot-v1 (make_plan2d_fixtures.py): Gauss-Newton in 60-digit Decimal over the nearest foot on every segment with a differenced Jacobian; ten cases of 50 to 300 points with 1 um noise, among them a tilted plane, a centre 100 m out and a noise-free one: every parameter within 2e-13 m of the reference and within 3 standard deviations of the planted shape, the points of every segment counted alike; hand-labelled refusals. Planted shapes of up to 50 000 points. Output bits pinned on x86-64, ARM64 and wasm32. No reference data of a national institute exists [unverified]."
"#,
    r#"# Spec card (KRN.MZ.EXT.PLAN). Cite designators and clause numbers only; never paste standards text.
id = "fit.slot.mz@1.0.0"
title = "Minimum-zone slot in a plane"
method = "The slot with round ends in the projection plane with the least maximum distance from the points, each from the nearest side or end. Sequential linear programming on the part of the points that is farthest out: each program lowers the largest first-order distance within a step limit, points outside the band join, and the step is taken when the largest distance falls. Parameters: centre, direction, distance of the end centres and the width unless it is given. Starts: the least-squares slot (fit.slot.ls) and seven places about it. Where the contacts leave the slot free, the one of that width with the least sum of squares is given."
applicability = "A slot with enough points on both sides and both ends, not nearly a circle, as for fit.slot.ls."
references = [
  "Conn, A. R., Gould, N. I. M. and Toint, Ph. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Another slot can have a narrower zone: nothing rules it out. Starts that end at different widths set local_optimum_only.",
  "Often one side alone decides the width, and the others have play in the zone: one_segment says when; seldom is there a certificate.",
  "A segment without enough points: under_sampled with its number.",
  "A slot that is nearly a circle: ill_conditioned (measure length_over_width).",
]
validation = "Planted zones of fixtures/fit/mz-plan-v1 (make_mz_ext_fixtures.py): six contacts whose multipliers are at least 0.02 of their sum in 60-digit Decimal; width within 2e-15 m, the shape within 1e-12 m. Random slots against a random walk with a distance formula of its own. No reference data of a national institute and no published definition of this zone is known [unverified]: reference basis none."
"#,
    r#"# Spec card (KRN.LSQ.RND). Cite designators and clause numbers only; never paste standards text.
id = "fit.sphere.ls@1.0.0"
title = "Least-squares sphere"
method = "Minimises the sum of squared distances |q_i - c| - r on centred, scaled data by Levenberg-Marquardt (fid_solv::nlls) with an analytic Jacobian, from the algebraic (Kasa) sphere solved by blocked Householder QR. Optional fixed radius. Residuals are signed distances, positive outside."
applicability = "At least 4 points, not coplanar. Checked on the result: coverage at least thresholds.min_coverage, measured about the fitted centre (not the algebraic start; changed in the review of #417) as twice the spread of the points' polar angles about their mean direction, so a cap of apex angle A has coverage A, a full sphere 360 degrees and a ring about 0 (30 degrees through ls_rnd::default_params [unverified]); the RMS distance of the points from their least-squares plane above thresholds.planarity_ratio_min (10 [unverified]) times the residual RMS, else coplanar; the condition estimate at the solution at most thresholds.cond_max (1e8 [unverified]), else ill_conditioned."
references = [
  "Shakarji, C. M. (1998). Least-squares fitting algorithms of the NIST algorithm testing system. Journal of Research of the National Institute of Standards and Technology 103(6).",
  "Forbes, A. B. (1989). Least-squares best-fit geometric elements. NPL Report DITC 140/89. [unverified citation]",
  "More, J. J. (1978). The Levenberg-Marquardt algorithm: implementation and theory. Lecture Notes in Mathematics 630.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Small caps: the centre along the cap axis and the radius are strongly correlated; below the coverage threshold the fit is refused with insufficient_coverage.",
  "A ring (points on one circle of the sphere) fits a whole family of spheres; before the review of #417 it returned a wrong centre. Its coverage about the fitted centre is about 0, so it is refused with insufficient_coverage; the planarity rule alone does not catch it when the noise is along the sphere's radius.",
  "A fixed radius far below the data's leaves the data no further from a plane than from the sphere: coplanar.",
  "Coplanar points: Coplanar; fewer than 4 points: TooFewPoints; a degenerate algebraic start: IllConditioned.",
]
validation = "Decimal (60-digit) Gauss-Newton reference of the same least-squares problem: fixtures/fit/rnd-partial-v1 (make_rnd_fixtures.py), including centres 1 km from the origin, checked on x86-64, ARM64 and wasm32. Pending: PTB TraCIM Gaussian and NIST ATS sphere sets through UNC.RDL (D-038)."
"#,
    r#"# Spec card (KRN.ENV.MCC.CVX). Cite designators and clause numbers only; never paste standards text.
id = "fit.sphere.mc@1.0.0"
title = "Minimum circumscribed sphere"
method = "The smallest radius r with every point within r of the centre, a convex second-order cone program. An interior-point solve gives the first contact set (a far pair of points when it ends without a solution, as on an exact ring); an exchange over all points finishes it: the farthest point enters and the smallest ball of at most dim + 2 points is found by enumeration. The radius is recomputed from the contacts, and a duality gap from the contacts' barycentric weights bounds it above the global minimum."
applicability = "At least 4 points that are not coplanar. Any angular coverage: the problem is well posed on an arc or a cap, where the contacts lie on a diameter. No probe or form correction."
references = [
  "Boyd, S. and Vandenberghe, L. (2004). Convex Optimization, section 8.7 (centering) [unverified section].",
  "ISO 14405-1:2016, Geometrical product specifications (GPS) - Dimensional tolerancing - Part 1: Linear sizes (minimum circumscribed associated size) [unverified].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Too few points, or points of too low a rank: TooFewPoints, Collinear, Coplanar.",
  "The duality gap is above 1e-12 m, as with coordinates so large that rounding exceeds it: NotConverged, reason duality_gap.",
  "A point is outside the recomputed radius by more than 1e-12 m: SideViolation.",
  "An outlier outside the surface is a contact and sets the size: remove it before the fit.",
]
validation = "fixtures/fit/mcc-cvx-v1 (make_mcc_cvx_fixtures.py): circles and spheres of 4 to 100 000 points, full and partial, up to 2.7 km from the origin, with 2, 3 and 4 contacts, against an exact rational oracle, and against the Welzl ball of KRN.ENV.XCHK within 1e-9 m. Output bits pinned on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.ENV.XCHK). Cite designators and clause numbers only; never paste standards text.
id = "fit.sphere.mcc_welzl@1.0.0"
title = "Minimum enclosing sphere by move-to-front Welzl (cross-check)"
method = "Centres and scales the points (power-of-two scale), checks the numerical rank, then runs Welzl's algorithm in the iterative move-to-front form with an explicit frame stack (no recursion) over a Fisher-Yates shuffle from the fid-num Philox RNG with the caller's seed. Boundary balls of 1 to 4 points come from a Gram-system least-squares solve (fid_num::la::lstsq). A second pass over the contact set in a fixed-seed order makes the support set canonical, so the support and the radius recomputed from it do not depend on the seed; a final check refuses any result that leaves a point outside."
applicability = "At least 4 points in SI metres, finite and not subnormal, not all coplanar (numerical rank 3 under the contract rank tolerance). Used as the global-optimum cross-check of the conic minimum circumscribed sphere (KRN.ENV.MCC); deterministic (D0), solver-free."
references = [
  "Welzl, E. (1991). Smallest enclosing disks (balls and ellipsoids). In New Results and New Trends in Computer Science, LNCS 555, 359-370.",
  "Gaertner, B. (1999). Fast and robust smallest enclosing balls. In Algorithms - ESA'99, LNCS 1643, 325-338 [unverified citation details].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Fewer than 4 points: TooFewPoints.",
  "Numerical rank 2 (all points in a plane): Coplanar; rank below 2: Collinear.",
  "Non-finite or subnormal coordinates: NonFinite or Subnormal; more than MAX_POINTS points: TooLarge.",
  "A result that leaves a point outside by more than 2^-36 relative, or more than 2^36 scan steps: Num (enclosure_violated, step_limit).",
]
validation = "fixtures/fit/xchk-mcc-v1 (make_xchk_fixtures.py): 450 spatial sets of 4 to 5000 points with an exact integer brute-force oracle for n <= 30 and an exact incremental oracle above; radius within 1e-12 m, bit-identical across seeds 1, 2 and 3, and a cross-target output-bit pin."
"#,
    r#"# Spec card (KRN.ENV.MIC.CIRSPH). Cite designators and clause numbers only; never paste standards text.
id = "fit.sphere.mi@1.0.0"
title = "Maximum inscribed sphere in a trust region"
method = "The largest sphere containing no point, with its centre held in the trust region of KRN.ENV.MIC.TR (fraction tr_fraction of the least-squares radius, fit.sphere.ls, 32-gon or 26-facet polyhedron). Parameters: centre and radius on centred, scaled data; rows r - |q_i - c| <= 0 and the region's facets; objective -r. Sequential linear programming (fid_solv::seq): each step linearises |q_i - c| about the current centre, which is conservative because the distance is convex, so every step is feasible. Seeded multi-start (fid_solv::mstart, 8 starts in half the region's inradius), each start certified by the active-set certificate pipeline (fid_solv::cert: 4 independent active rows with positive multipliers, a strict local maximum). The radius is recomputed from the contacts. A branch and bound over the region on the 1-Lipschitz empty-ball radius, with candidate lists and rounding margins, then proves that no centre in the region beats the radius by more than 1e-9 relative plus the certificate's value bound (global), finds one (which then joins the starts and the solve is repeated, at most 4 times), or runs out of its limits. When no start is certified (fewer or more contacts than a vertex has), form-scaled linear programs and Newton steps on the optimality conditions find the centre, and it stands on that same branch and bound alone, without a certificate."
applicability = "Points in SI metres; the least-squares sphere must succeed (count, rank, coverage, conditioning). tr_fraction is required (no default) and boundary_tol must be at least the trust region's rounding floor. An optimum with fewer than 4 contacts (symmetric ovality) or with tied contacts has no certificate; it is returned when the branch and bound proves it. Global optimality is proven only inside the trust region."
references = [
  "Toussaint, G. T. (1983). Computing largest empty circles with location constraints. International Journal of Computer and Information Sciences 12(5), 347-358 [unverified citation details].",
  "Conn, A. R., Gould, N. I. M. and Toint, Ph. L. (2000). Trust-Region Methods. SIAM.",
  "ISO 14405-1:2016, clause 3.6 (maximum inscribed size) [unverified clause number].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Partial coverage (an arc or cap): the empty sphere grows away from the data and its centre reaches the trust region's boundary: unbounded_envelope with the boundary distance, never a result.",
  "Fewer than 4 contacts at the optimum (for example a two-lobed oval) or near-tied contacts, and the branch and bound cannot prove the centre within its limits: solver (seq cause cert), fail closed.",
  "Non-convex: starts can certify different local maxima (agreement false). The branch and bound decides global optimality; if it finds a better centre or exhausts its limits (very large or near-degenerate data) the result is local_optimum_only and the Fit trait refuses it (flagged_fit).",
  "A point inside the recomputed envelope by more than 1e-12 m: side_violation.",
  "tr_fraction missing or not positive, boundary_tol below the floor, a method other than mi, weights or constraints other than none: invalid_params.",
]
validation = "fixtures/fit/mic-cirsph-v1 (make_mic_cirsph_fixtures.py): seeded tetrahedrally lobed sockets of 50 to 20 000 points with outward-only form, whose inscribed sphere is fixed by four planted valley points (exact rational circumsphere, separation of every other point checked, centre strictly inside the contacts' tetrahedron): radius within 1e-11 m of the oracle and 1e-8 m of the analytic R - A, centre within 1e-11 m, contacts exact, global cross-check passed. Output bits pinned on x86-64, ARM64 and wasm32. No independent 3D Voronoi path exists (KRN.ENV.XCHK Open questions); the branch and bound is the global check."
"#,
    r#"# Spec card (KRN.MZ.RND.SPH). Cite designators and clause numbers only; never paste standards text.
id = "fit.sphere.mz@1.0.0"
title = "Minimum-zone sphere"
method = "Two concentric spheres that hold every point between them, with the smallest difference of radii. Sequential linear programs on centre and both radii from the least-squares sphere and seeded starts near it; the vertex of five critical points is recomputed and certified, and every point is checked against it. Clouds above 1024 points are solved on a growing working set. When no start is certified or the starts disagree, form-scaled linear programs and Newton steps on the optimality conditions find the centre. A proof over the centres within a radius of the least-squares one along each axis (a neighbourhood bound about the result and a branch and bound outside it) then shows that no zone is narrower by more than a millionth of the width."
applicability = "At least 4 points that are not coplanar, with an angular coverage of at least thresholds.min_coverage: pi less the half-angle of the largest cap, seen from the least-squares centre, that holds no point."
references = [
  "ISO 1101:2017, Geometrical product specifications (GPS) - Geometrical tolerancing [unverified: no sphericity clause is relied on].",
  "Conn, A. R., Gould, N. I. M. and Toint, P. L. (2000). Trust-Region Methods. SIAM [unverified chapter].",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Too few or coplanar points: TooFewPoints, Collinear, Coplanar.",
  "Coverage below the threshold: InsufficientCoverage.",
  "No start gives a certified vertex (more than five equally critical points) and the centre found without one cannot be proven: SeqFailed.",
  "The certified starts disagree, or a start converged without a certificate, and that proof does not succeed: local_optimum_only, refused by the Fit trait (flagged_fit).",
  "A single outlier is a critical point and sets the width: remove it before the fit.",
]
validation = "fixtures/fit/mz-sph-v1 (make_mz_sph_fixtures.py): full and half spheres of 60 to 100 000 points with five planted critical points, zone, centre and critical points against a 60-digit oracle; a 20 degree cap refused; nine seeded spheres with a form of 1e-9 to 1e-7 m, none beaten by a random descent. The TraCIM Chebyshev sets are not run [unverified]. Output bits pinned on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (KRN.LSQ.CURVE.SPLINE). Cite designators and clause numbers only; never paste standards text.
id = "fit.spline.ls@1.0.0"
title = "Least-squares smoothing spline curve"
method = "A B-spline curve of a given degree through ordered points that lowers the sum of squared distances plus lambda times the integral of the squared second derivative by the parameter, which runs from 0 to 1. The first parameters are the lengths along the points; the knots are even, by averaging these parameters, or given, and stay. The first curve is a banded linear least-squares solution. Each of a given number of passes moves the parameters to the feet of the points and solves again for the distances across the curve, with damping (Levenberg-Marquardt), and is taken only if it lowers the sum. The residuals are the distances from the feet."
applicability = "Degree 1 to 5, up to 1000 knots between the ends, at least degree + 1 points in every span, in order along the curve, in space or projected onto a plane. Degree, knots, lambda and passes have no default. A corner of the contour is rounded off unless knots stand there degree times."
references = [
  "Dierckx, P. (1993). Curve and Surface Fitting with Splines. Oxford University Press [unverified edition].",
  "Piegl, L. and Tiller, W. (1997). The NURBS Book, 2nd ed., section 9.4.1. Springer.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "Nothing proves that no other curve with these knots is better. Where the length along the points is far from the parameter of the best curve, the passes can end in another minimum with larger residuals.",
  "With too few passes the control points are not at rest: last_gain says by what part the last pass still lowered the sum.",
  "Fewer points than degree + 1 in a span: under_sampled with the number of the span.",
  "A point out of its place in the order: not_ordered. The first and the last point are not looked at before the fit.",
  "Along a straight part the distances do not hold the control points in its direction: they stay near where the first curve has them.",
  "With noise as large as the spacing of the points the length along them is too long and uneven.",
]
validation = "Ten curves of degree 2 to 5 of fixtures/fit/spline-v1 (make_spline_fixtures.py), with even, averaged and given knots, in space and in a plane, with 1 um noise and with and without smoothing, against Newton solutions in 60-digit Decimal: control points within 1e-5 of their standard uncertainty. No reference data of a national institute is known [unverified]: reference basis none."
"#,
    r#"# Spec card (KRN.LSQ.AXIS.TORUS). Cite designators and clause numbers only; never paste standards text.
id = "fit.torus.ls@1.0.0"
title = "Least-squares torus"
method = "Minimises the sum of squared distances from the tube: the distance of a point from the circle of tube centres less the minor radius, on centred, scaled data, by Levenberg-Marquardt (fid_solv::nlls) with an analytic Jacobian. Parameters: the axis by two tangent-plane parameters about the current one, the centre, the major and the minor radius; a given radius is left out. The solve is repeated about the axis found until it takes no step, at most 8 rounds. Eight seeded starts of KRN.LSQ.INIT, made from at most 256 points, run through fid_solv::mstart and the lowest objective wins. local_optimum_only is set when a start ends elsewhere with a root mean square of at most twice the least one."
applicability = "At least 7 points, 8 for the uncertainties, not coplanar, that cover min_coverage of the tube's section (20 degrees by default [unverified]). The minor radius must be less than the major one. Standard uncertainties of axis, centre and radii from the noise of the points are given; above 1 mrad for the axis (default [unverified]) the fit is marked weak_axis, which the Fit trait refuses."
references = [
  "Forbes, A. B. (1989). Least-squares best-fit geometric elements. NPL Report DITC 140/89. [unverified citation]",
  "More, J. J. (1978). The Levenberg-Marquardt algorithm: implementation and theory. Lecture Notes in Mathematics 630.",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "A small part of the tube's section: the minor radius and the place of the tube cannot be told apart: insufficient_coverage.",
  "A minor radius that is not less than the major one (horn and spindle tori): ill_conditioned (measure r_over_R).",
  "A short sweep about the axis: the axis is weakly held; see the uncertainties and weak_axis.",
  "Nothing proves that the least sum is found; the starts that agree are evidence.",
  "Points that are explained no better than by a plane: implausible_fit.",
]
validation = "Decimal (60-digit) Gauss-Newton reference of the same least-squares problem: fixtures/fit/axis-torus-v1 (make_axis_torus_fixtures.py), full, half and quarter tubes, major radius 5 to 200 mm, minor radius 0.5 to 20 mm, a centre 100 m out, given radii; parameters within 5e-12 m, uncertainties within 2 per cent. Hand-labelled refusals. No reference data of a national institute exists [unverified]."
"#,
];
