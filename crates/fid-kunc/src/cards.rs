//! The spec cards of this crate's algorithms (spec node `KRN.MAN.CARD`), compiled in for the
//! kernel assembly (`KRN.MAN.ASM`).
//!
//! Generated from `cards/`; do not edit. The text is here and not behind an `include_str!`,
//! because implementation digests cover `src/` and nothing that is compiled may lie outside
//! (`KRN.MAN.MANI.IMPL`). After a change of a card run the tests of `fid-kernel` once with
//! `KRN_MAN_ASM_WRITE=1`.

/// Every card, sorted by file name.
pub const CARDS: [&str; 15] = [
    r#"# Spec card (UNC.MODEL.CONTRIB.STYLUS). Cite designators and clause numbers only; never paste standards text.
id = "unc.contrib.stylus_radius@1.0.0"
title = "Stylus tip radius uncertainty from a probe qualification"
method = "u_r = sqrt((U_ref / (2 k))^2 + u_fit^2 + (F / (2 sqrt 3))^2) in metres, from the reference sphere diameter expanded uncertainty U_ref with coverage factor k (certificate), the fitted sphere radius standard uncertainty u_fit and the form residual range F (qualification record, taken as rectangular over its range). a = (U_ref * 0.5) / k when U_ref >= 2^-1021, else (U_ref / k) * 0.5; c = F / sqrt(12) with the correctly rounded fid-num square root; u_r = fid-num red.norm2 of (a, u_fit, c). In a sub-graph the operator takes one input port r, the tip radius deviation dr in metres (an input node N(0, u_r) whose spread the expansion checks against u_r of the node's parameters), and returns size = s * dr in metres, where s is the orientation sensitivity carried in the parameters with the qualification values: +2 external diameter, -2 internal diameter, +1 external radius, -1 internal radius. Its derivative with respect to dr is s, exactly. No FMA."
applicability = "Tactile probe tip radius corrections after a qualification on a calibrated reference sphere, for size characteristics whose sensitivity to the tip radius is +2, -2, +1 or -1. The inputs are claimed certificate and qualification values, so the uncertainty is derived, not measured. Combining the three terms in quadrature with a rectangular form term is a project choice pending review by a probing expert [unverified]. Monte Carlo samples dr as normal with standard deviation u_r, so the rectangular form term is not sampled as a rectangle [unverified]."
references = [
  "JCGM 100:2008, clause 4.3.3 (standard uncertainty from an expanded uncertainty and its coverage factor) [unverified: clause numbering]",
  "JCGM 100:2008, clause 4.3.7 (standard deviation of a rectangular distribution) [unverified: clause numbering]",
  "JCGM 100:2008, clause 5.1.2 (combined standard uncertainty of uncorrelated contributions) [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "A NaN or infinite qualification value returns invalid_input{name, not_finite}; U_ref or k not above zero returns invalid_input{name, not_positive}; u_fit or F below zero returns invalid_input{name, negative}.",
  "An orientation parameter other than exactly 2, -2, 1 or -1 returns invalid_input{orientation, not_an_orientation}; a parameter set that is not an object of exactly the five keys, each 16 lowercase hex digits of a finite double other than -0, returns invalid_input{params or key, reason}.",
  "u_r that rounds to zero (U_ref / (2 k) and F / sqrt(12) underflowed or F = 0, and u_fit = 0) returns invalid_input{u_r, underflow}, never a zero uncertainty.",
  "A result above f64::MAX (U_ref / (2 k), u_r or s * dr) returns numeric with the fid-num error; a NaN or infinite dr returns invalid_input{r, not_finite}.",
]
validation = "AC-1 (U_ref = 0.4 um, k = 2, u_fit = 0.1 um, F = 0.6 um) is within 1 ulp of sqrt(0.05) * 1e-6 m. The cases of fixtures/unc/model/contrib/stylus_cases.json reproduce the bit patterns of an independent stdlib Python model of the pinned order and lie within 4.0001 * 2^-53 * u_r + 2^-1072 of the exact value computed with rational arithmetic, subnormal and near-overflow inputs included."
"#,
    r#"# Spec card (UNC.MODEL.CONTRIB.THERM). Cite designators and clause numbers only; never paste standards text.
id = "unc.contrib.thermal@1.0.0"
title = "Length deviation from part and scale temperatures"
method = "dL = L * (alpha_p * (t_p - T0) - alpha_s * (t_s - T0)) in metres, with T0 = 293.15 K (the nearest double), L the length in metres (an operator parameter), alpha_p and t_p the linear expansion coefficient (1/K) and temperature (K) of the part, alpha_s and t_s those of the scale. Positive means the instrument reads too long. Evaluated as d_p = t_p - T0, a = alpha_p * d_p, d_s = t_s - T0, b = alpha_s * d_s, r = a - b, dL = L * r, each operation rounded once. Without a scale the operator takes the two part inputs only and r = a. Partial derivatives: r, L * d_p, L * alpha_p, -(L * d_s), -(L * alpha_s). No FMA."
applicability = "Lengths measured at a temperature other than the reference temperature of 20 degrees C, with a uniform temperature in the part and in the scale. Terms of first order only: L is not distinguished from the length at 20 degrees C, which leaves out at most 1.8e-7 of the length for coefficients up to 30e-6 /K and 10 K. Near 20 degrees C a linear propagation of uncertainty through the derivatives gives too little where u(alpha) is not small beside alpha: the derivative with respect to alpha vanishes there, while L * u(alpha) * u(t) remains. Use propagation of distributions in that case. Temperature gradients, bending and coefficients that change with temperature are not modelled. The inputs are claimed certificate, data sheet and thermometer values, so the result is derived from those claims, not measured."
references = [
  "ISO 1:2022 (standard reference temperature) [unverified: edition]",
  "JCGM 100:2008, clause 5.1.3 (sensitivity coefficients) [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "2..=4"
failure_modes = [
  "A NaN or infinite length, coefficient or temperature returns invalid_input{name, not_finite}; a length below zero returns invalid_input{length, negative}; a temperature at or below 0 K returns invalid_input{name, not_positive}.",
  "Any number of inputs other than two (no scale) or four returns invalid_input{inputs, input_count}; an input in another unit returns invalid_input{name, unit}; a parameter set that is not an object of exactly the key length, 16 lowercase hex digits of a finite double other than -0, returns invalid_input{params or length, reason}.",
  "A deviation or derivative above f64::MAX returns numeric with the fid-num error.",
]
validation = "AC-1 (0.1 m, 11.5e-6 /K, 295.15 K, no scale) is within 1 ulp of 2.3e-6 m. The 50 seeded and 30 boundary cases of fixtures/unc/model/contrib/therm_cases.json reproduce the bit patterns of an independent stdlib Python model of the pinned order; the seeded cases lie within 4.0001 * 2^-53 * L * (|alpha_p * d_p| + |alpha_s * d_s|) of the exact value computed with rational arithmetic, and the partial derivatives within the same factor of theirs. The partial derivatives agree with central differences at a 1e-6 relative step within 1e-8 relative."
"#,
    r#"# Spec card (UNC.INST.PORT.ARM). Cite designators and clause numbers only; never paste standards text.
id = "unc.inst.arm_cov@1.0.0"
title = "Articulated-arm point covariance without joint data"
method = "For a probing point p (arm base at the origin) and an optional probe direction u, returns sigma_lat^2 I + (sigma_ax^2 - sigma_lat^2) u_hat u_hat^T in m^2, with sigma_lat = sigma_p + sigma_d1 ||p||, sigma_ax = axial_factor sigma_lat (axial_factor 1 when absent) and u_hat = u / ||u||; without a direction the result is sigma_lat^2 I, whatever the axial factor (a factor other than 1 is then flagged axial_not_applied). Norms are taken after an exact power-of-two scaling, with the IEEE-754 correctly rounded square root through fid-num f, so they neither overflow nor underflow on the way. sigma_ax^2 - sigma_lat^2 is formed as ((f - 1) sigma_lat)((f + 1) sigma_lat), without cancellation near f = 1. Every product and sum is rounded once in a fixed order (no FMA); only the upper triangle is computed and mirrored, so the result is exactly symmetric; -0 is written as +0. Whether ||u|| is below 10^-12, whether it differs from 1 by more than 10^-9 and whether the axial factor is below 10^-7 or above 10^7 are decided exactly against those decimals (not the doubles nearest them) in fixed-width integer arithmetic on the significands and exponents, multiplied by the power of ten (no rounding, subnormals included); u is always normalised."
applicability = "Articulated-arm probing points when joint angles are not available, under a declared isotropic probing term, a term proportional to the distance from the arm base and an optional axial factor along the probe direction. Pose-dependent (joint-angle) models are not covered. Whether a distance-proportional term is a sound default for arms is unverified. The stated accuracy (relative Frobenius error below 37 * 2^-53, about 4.1e-15, to first order) holds while sigma_lat is zero or at least 2^-480 and the point norm is zero or normal; otherwise the result carries a flag. The exact covariance is positive semi-definite; the rounded one is positive definite (to first order) only when, with a direction, 10^-7 <= axial_factor <= 10^7; for a smaller factor it can have an eigenvalue of order -2^-53 sigma_lat^2 along the probe, and is flagged. The inputs are declared model values, so the covariance is derived, not measured."
references = [
  "JCGM 100:2008, clause 5.1 (combined standard uncertainty, law of propagation) [unverified: clause numbering]",
  "JCGM 102:2011 (covariance matrices of vector quantities) [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "3"
failure_modes = [
  "A NaN or infinite sigma_p, sigma_d1 or axial_factor returns invalid_parameter{name, not_finite}; a negative one returns invalid_parameter{name, negative}.",
  "A NaN or infinite point component returns invalid_observation{p_x | p_y | p_z, not_finite}.",
  "A NaN or infinite direction component returns invalid_direction{u_x | u_y | u_z, not_finite}; ||u|| below 10^-12 (the zero vector, and the double nearest 1e-12, included) returns invalid_direction{u, below_minimum_norm}.",
  "No direction with an axial_factor other than 1 returns sigma_lat^2 I flagged axial_not_applied (not validated): the declared axial term cannot be applied.",
  "A point norm, sigma_lat, sigma_ax or entry that overflows to infinity returns numeric with the fid-num error.",
  "A direction whose norm differs from 1 by more than 10^-9 is normalised and flagged direction_off_unit; with a direction, axial_factor below 10^-7 is flagged axial_near_zero (the rounded covariance may be slightly indefinite along the probe), axial_factor 0 also axial_zero, and axial_factor above 10^7 axial_large; every entry zero is flagged zero_covariance; 0 < sigma_lat < 2^-480 or a subnormal point norm is flagged scale_below_validated, and the accuracy bound is not claimed there. A result with axial_not_applied, axial_near_zero, axial_large, zero_covariance or scale_below_validated is not validated.",
]
validation = "Reproduces the 100 seeded cases of fixtures/unc/inst/port/arm_cases.json (seed 0x41524D) within 1e-14 relative Frobenius norm of the 50-digit decimal reference, the isotropic cases (also with a declared axial factor and no direction) as sigma_lat^2 I with exact +0 off the diagonal, the axial cases (u along z, axial_factor 2) with eigenvalues sigma_lat^2 (1, 1, 4) within 1e-15 relative, the exact labels of 160 directions around the two norm thresholds, and the bit patterns predicted by the independent Python model of the documented order on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (UNC.INST.PORT.OPT). Cite designators and clause numbers only; never paste standards text.
id = "unc.inst.opt_cov@1.0.0"
title = "Scanner point covariance from range and incidence"
method = "For an optical scanner point p seen from the sensor origin o along the beam direction b, on a surface with normal n, returns sigma_l^2 I + (sigma_b^2 - sigma_l^2) b_hat b_hat^T in m^2, with r = ||p - o||, theta the angle between -b and n, sigma_b = (beam_c0 + beam_c1 r + beam_c2 r^2) / cos(theta)^inc_power, sigma_l = lat_c0 + lat_c1 r and b_hat = b / ||b||. The dot and cross products of the power-of-two scaled b and n, the sums of squares of the norms and both polynomials are formed exactly in fixed-width integer arithmetic on the significands and exponents and rounded once (ties to even); norms use the IEEE-754 correctly rounded square root through fid-num f. theta = atan2(||b x n||, -b . n) through fid-num f, and cos(theta) = -(b . n) / (||b|| ||n||), exactly 1 when b is exactly antiparallel to n. The incidence factor is 1, c, c * c or exp(inc_power ln c) through fid-num f for inc_power 0, 1, 2 or otherwise. sigma_b^2 - sigma_l^2 is formed as (sigma_b - sigma_l)(sigma_b + sigma_l); every other product and sum is rounded once in a fixed order (no FMA); only the upper triangle is computed and mirrored, so the result is exactly symmetric; -0 is written as +0."
applicability = "Optical scanner points under a declared along-beam standard uncertainty that is a polynomial in range divided by a power (0 to 2) of the cosine of the incidence, and a lateral term linear in range. The surface normal is supplied by the caller. The polynomial-and-cosine form is a project parameterisation, not taken from a standard; whether it can represent published scanner noise data is unverified. Points beyond the model's incidence limit are refused, never extrapolated. The stated accuracy (relative Frobenius error below 64 * 2^-53, about 7.1e-15, to first order, assuming fid-num log, exp and atan2 within 1 ulp as REQ-KRN.NUM.FN-006 states [unverified]) with a unit roundoff of 2^-53 charged per rounding, holds for incidences up to 1.0 rad, beam_c1 >= 0, sigma_b and sigma_l non-zero, at least 2^-480 and within a factor 10^6 of each other, and a range that is zero or normal; otherwise the result carries a flag. The exact covariance is positive semi-definite; the rounded one can be slightly indefinite when a sigma is zero or far below the other (flagged singular or anisotropy_extreme); without those flags, inside the validated domain, it is positive definite to first order. UNC.INST.PORT.EVAL makes the final check. The inputs are declared model values, so the covariance is derived, not measured."
references = [
  "JCGM 100:2008, clause 5.1 (combined standard uncertainty, law of propagation) [unverified: clause numbering]",
  "JCGM 102:2011 (covariance matrices of vector quantities) [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "5"
failure_modes = [
  "A NaN or infinite parameter returns invalid_parameter{name, not_finite}, before any other parameter refusal.",
  "beam_c0, beam_c2, lat_c0 or lat_c1 below zero returns invalid_parameter{name, negative}; beam_c1 below zero returns invalid_parameter{beam_c1, negative_in_range} unless beam_c2 > 0 and beam_c1^2 <= 4 beam_c0 beam_c2, decided exactly.",
  "inc_power outside [0, 2] returns invalid_parameter{inc_power, out_of_range}; inc_max below zero returns invalid_parameter{inc_max, negative}, and inc_max >= pi/2 (any double above FRAC_PI_2) invalid_parameter{inc_max, out_of_range}.",
  "A NaN or infinite component of p or o returns invalid_observation{p_x .. origin_z, not_finite}.",
  "A NaN or infinite component of b or n returns invalid_direction{b_x .. n_z, not_finite}; an all-zero b or n returns invalid_direction{b | n, below_minimum_norm}.",
  "An incidence of pi/2 or more (decided by the exact sign of b . n) or above inc_max returns out_of_model_range{incidence, inc_max} with the computed incidence and no covariance; near_limit marks a decision within the incidence's rounding tolerance (2^-52 + 2^-51 theta) of inc_max.",
  "An overflow of p - o, the range, a polynomial, sigma_b or an entry, or a cosine or incidence factor that underflows to zero, returns numeric with the fid-num error.",
  "An accepted incidence within the rounding tolerance of inc_max is flagged incidence_near_limit, one above 1.0 rad incidence_outside_validated, beam_c1 < 0 beam_slope_negative, sigma_b = 0 or sigma_l = 0 singular, min(sigma_b, sigma_l) < 10^-6 max(sigma_b, sigma_l) (decided exactly against the decimal) anisotropy_extreme, every entry zero zero_covariance, and 0 < sigma_b or sigma_l < 2^-480 or a subnormal range scale_below_validated; the accuracy bound is not claimed for a flagged result, and it is not validated.",
]
validation = "Reproduces the 150 seeded cases of fixtures/unc/inst/port/opt_cases.json (seed 0x4F5054) within 1e-14 relative Frobenius norm of the 50-digit decimal reference, the theta = 0 cases with sigma_b within 1 ulp of the polynomial, the refusal of theta = 1.25 rad at inc_max = 1.2 rad, the exact labels of 70 points around the incidence limit and of 66 discriminant cases, and the bit patterns predicted by the independent Python model of the documented order on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (UNC.INST.PORT.SPH). Cite designators and clause numbers only; never paste standards text.
id = "unc.inst.sph_cov@1.0.0"
title = "Spherical observation covariance"
method = "For a range r and angles az, el with x = r cos(el) cos(az), y = r cos(el) sin(az), z = r sin(el), returns J C J^T in m^2: J is the closed-form Jacobian of that map, C the declared covariance of (r, az, el) with sigma_r = sigma_r0 + sigma_r1 r and correlations rho_r_az, rho_r_el, rho_az_el. sin and cos through fid-num f; every product and sum rounded once in a fixed order (no FMA); only the upper triangle is computed and mirrored, so the result is exactly symmetric; -0 is written as +0. The three correlations must form a positive semi-definite matrix: the sign of the determinant 1 - a^2 - b^2 - c^2 + 2abc is decided exactly in fixed-width integer arithmetic on the significands and exponents (no rounding, subnormals included); below zero is refused, exactly zero is accepted and reported as singular."
applicability = "Laser trackers and total stations whose observation model declares a range uncertainty with a constant and a range-proportional part, two angle uncertainties and optional correlations, with angles in the elevation convention above (drivers convert zenith angles first). The stated accuracy (1e-14 relative in Frobenius norm) is validated for 0.1 m <= r <= 100 m, |el| <= 1.5 rad and |az| <= 2 pi with the largest entry at least 2^-962; outside, the result carries a domain note. The inputs are declared model values, so the covariance is derived, not measured."
references = [
  "JCGM 100:2008, clause 5.2 (combined standard uncertainty of correlated input quantities, law of propagation) [unverified: clause numbering]",
  "JCGM 102:2011 (extension to any number of output quantities; matrix form of the propagation) [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "4"
failure_modes = [
  "A NaN or infinite sigma or correlation returns invalid_parameter{name, not_finite}; a negative sigma returns invalid_parameter{name, negative}; |rho| > 1 returns invalid_parameter{name, out_of_range}.",
  "Three correlations that cannot hold at once (exact determinant below zero, for example 0.9, 0.9 and -0.9, or -0.5 - 2^-52 three times) return invalid_parameter{correlation, not_positive_semidefinite}.",
  "A NaN or infinite r, az or el returns invalid_observation{name, not_finite}; r < 0 returns invalid_observation{r, negative}.",
  "An entry that overflows to infinity returns numeric with the fid-num error.",
  "Outside the validated domain, or with every entry zero, the covariance is returned with the notes range_outside, elevation_outside, azimuth_outside, zero_covariance or scale_below_validated; the accuracy bound is not claimed there.",
]
validation = "Reproduces the 200 seeded cases of fixtures/unc/inst/port/sph_cases.json (seed 0x535048) within 1e-14 relative Frobenius norm of the 50-digit decimal reference, the axis-aligned case (az = el = 0, r = 10 m) within 2 ulp per diagonal entry with exact +0 off the diagonal, and the bit patterns predicted by the independent Python model of the documented order on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (UNC.INST.WEIGHT). Cite designators and clause numbers only; never paste standards text.
id = "unc.inst.weights@1.0.0"
title = "Observation covariance to weight matrix and whitening factor"
method = "For a symmetric n x n covariance S in m^2 (n = 1, 2 or 3) returns W = S^-1 and the whitening factor L^-1 with S = L L^T. Exact symmetry is required. Eigenvalues come from the fid-num cyclic Jacobi eigendecomposition; positive definiteness is decided exactly (Sylvester's criterion on the leading minors, evaluated in fixed-width integer arithmetic on the significands and exponents, no rounding). A positive-definite S whose smallest eigenvalue is at least 1e-12 times the largest gets W = adj(S) / det(S) and the rows adj(S_k)[k] / sqrt(D_k D_(k-1)) of L^-1 from the exact cofactors and leading minors D_k, each rounded once to 53 bits with an unbounded exponent: every entry of W is within 3.3307e-16 relative of the exact inverse and every entry of L^-1 within 6.6614e-16, unless the output_underflow flag is set. Otherwise the strict policy refuses with ill_conditioned and the pseudo policy returns the eigen pseudo-inverse over the eigenvalues above rank_tol times the largest, flagged pseudo_inverse (and rank_deficient below full rank), with no accuracy bound claimed. Fixed evaluation order, no FMA, -0 written as +0."
applicability = "Per-observation covariances of points, plane and line observations (n <= 3) for network adjustment (LVM) and transform uncertainty (UNC.XFM). The covariance is the caller's, for example derived from a declared instrument model; the weights are derived from it, never measured. The 1e-12 limits are the spec's choice [unverified]; decisions within 16 n u ||S|| of a limit are reported as near_limit (the eigenvalue error of KRN.NUM.LA.EIG, 10 n u ||S||, is measured, not proven)."
references = [
  "JCGM 100:2008, clause 5.2 (combined standard uncertainty of correlated input quantities) [unverified: clause numbering]",
  "JCGM 102:2011 (matrix form of the propagation and covariance matrices) [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "3"
failure_modes = [
  "n = 0 or a data length that is not n * n returns dimension_mismatch; n > 3 returns dimension_unsupported.",
  "A pseudo rank_tol that is not finite, below 1e-12 or not below 1 returns invalid_policy with the reason.",
  "A NaN or infinite entry returns invalid_covariance{not_finite} with the row-major index; S[i][j] != S[j][i] returns invalid_covariance{not_symmetric} with the first pair.",
  "A largest entry magnitude that is non-zero and subnormal returns unsupported_scale.",
  "A covariance that is not exactly positive definite and has an eigenvalue below -1e-12 ||S|| returns invalid_covariance{negative_eigenvalue} with the eigenvalue, the limit and near_limit.",
  "A singular, indefinite or ill-conditioned (cond > 1e12) covariance returns ill_conditioned under the strict policy, with the exact positive-definiteness, the exact sign of det S, the condition estimate and near_limit.",
  "No eigendecomposition convergence within the sweep limit, or an output overflowing binary64, returns numeric with the fid-num error.",
  "A batch that is empty returns empty_batch; a batch result that cannot be reserved returns allocation_failed.",
]
validation = "Reproduces the 50 seeded SPD 3x3 cases of fixtures/unc/weight/spd_cases.json (seed 0x57454947, condition 1 to 1e8) within 1e-12 relative entrywise of the 50-digit exact inverse and with ||W S - I||_max <= 1e-12 cond, the invalid_covariance cases of indefinite.json, the rank-2 case of rank2.json under both policies, and the edge cases of edge_cases.json, with the bit patterns predicted by the independent Python model on x86-64, ARM64 and wasm32. The accuracy bounds are checked against exact rational references by a seeded random search."
"#,
    r#"# Spec card (UNC.MODEL.CONTRIB.CIRC). Cite designators and clause numbers only; never paste standards text.
id = "unc.op.fit_circle@1.0.0"
title = "Change of the diameter or roundness of a fitted circle with the deviations of its points"
method = "The circle to first order: moved by (a, b) and larger by r it is a x + b y + r further out in the direction (x, y), and the residual of a point is e_i = d_i - (a x_i + b y_i + r). ls: least sum of squares, by the normal equations with partial pivoting; the diameter is the sum of 2 w_i d_i by fid-num red::dot. mz: least largest |e_i|; mc: least r with every e_i <= 0; mi: largest r with every e_i >= 0; these three by the dual simplex method on an active set, from points spread around the circle, ending if no point is beyond by more than 2^-44 of the largest deviation. Output 2 r, or the largest e_i less the smallest. No FMA."
applicability = "Budgets for a circle measured with 3 to 64 points whose deviations are small beside the radius; what is left out is about d^2 / R. The deviations count as they are given: errors of points that go together have to be stated by the model. At deviations of zero the operator starts from a perfect circle, so for a part that is not round it does not give the uncertainty of a roundness, nor that of a minimum-zone, circumscribed or inscribed diameter: the form decides which points carry the circle. Only the least-squares diameter does not depend on it."
references = [
  "ISO 12181-1:2011 (reference circles for roundness) [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "3..=64"
failure_modes = [
  "Parameters that are not an object of exactly the keys directions, method and output, an unknown method or output, fewer than 3 or more than 64 directions (4 for mz), a direction that is no unit vector to 1e-9, the roundness with mc or mi, which the first order does not decide, neighbours less than 0.01 rad apart with mz, a gap of half a circle or more with mc or mi, and directions that do not determine the circle return invalid_params with the reason.",
  "Another number of values than of directions returns input_count, a value that is not a finite number not_finite, a search of more than 1000 steps no_convergence, an overflow numeric.",
  "A derivative of anything but the least-squares diameter returns no_derivative.",
]
validation = "The cases of fixtures/unc/model/contrib/circle_cases.json, even and uneven, lie within 1e-12 of the largest deviation of the exact solution in rational arithmetic, where the minima are found by trying every vertex of the linear program. Evenly spread points give 2/n for each derivative of the least-squares diameter."
"#,
    r#"# Spec card (UNC.MODEL.CONTRIB.LIN). Cite designators and clause numbers only; never paste standards text.
id = "unc.op.linear@1.0.0"
title = "Weighted sum of the values of a budget"
method = "y = c_1 * x_1 + ... + c_n * x_n for 1 to 64 terms in the order of the parameters. Every product is rounded once, and the products are added by the fixed compensated rule of fid-num red::dot, without FMA. The parameters give for each term the input port, the unit of x_i and the factor c_i, which carries the unit of y over that unit, and the unit of y. The partial derivatives are the factors."
applicability = "Joins a measured value and the deviations of a budget into the reported quantity. Whether terms go together is said by the correlation groups of the model and not by this operator. A factor is a fixed number: if the size of the part is in it, such as an expansion per kelvin, the model is for that size only, and no mark says so. Where terms cancel, the relative error of y is not bounded; the bound is relative to the sum of the sizes of the terms."
references = [
  "JCGM 100:2008, clause 5.1 (functional relationship, uncorrelated inputs) [unverified: clause numbering]",
  "JCGM 100:2008, clause 5.2 (correlated inputs) [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "1..=64"
failure_modes = [
  "Parameters that are not an object of exactly the keys terms and unit, no term or more than 64, a port name that is empty or there twice, a unit that is not known, and a factor that is zero, not finite or not 16 lowercase hex digits return invalid_params with the reason.",
  "Another number of values than of terms returns input_count: a missing value is never read as zero. A value that is not a finite number returns not_finite; an overflow returns numeric.",
  "A node whose ports have other names, another order, more than one edge or other units than the parameters is refused before anything is evaluated (operator_ports). For the derivatives, a value in another unit returns unit.",
]
validation = "The seeded and boundary cases of fixtures/unc/model/contrib/linear_cases.json lie within 2.001 * 2^-53 * (|c_1 x_1| + ... + |c_n x_n|) of the exact value computed with rational arithmetic in Python. The derivatives agree with central differences."
"#,
    r#"# Spec card (UNC.MODEL.CONTRIB.PROD). Cite designators and clause numbers only; never paste standards text.
id = "unc.op.product@1.0.0"
title = "Product and quotient of the values of a budget"
method = "y = f * x_1^p_1 * ... * x_n^p_n for 1 to 16 terms with whole powers from -4 to 4 other than zero. The values with a positive power are multiplied onto f one after the other in the order of the terms, those with a negative power onto 1, and the first is divided by the second. Every multiplication and the division is rounded once, without FMA. The parameters give the factor f, which has no unit, and for each term the input port, the power and the unit of x_i, and the unit of y. The partial derivatives p_i * f * x_i^(p_i - 1) times the other powers are worked out by the same rules."
applicability = "Products, quotients and whole powers of independent or correlated inputs, for example a length times an expansion coefficient times a temperature difference. A radian counts as the number 1. Roots and broken powers are not covered. Away from small relative uncertainties linear propagation of a product is not good enough; the assessment of the nonlinearity says so and not this operator."
references = [
  "JCGM 100:2008, clause 5.1 (functional relationship, uncorrelated inputs) [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "1..=16"
failure_modes = [
  "Parameters that are not an object of exactly the keys factor, terms and unit, no term or more than 16, a power that is 0 or outside -4 to 4, a port name that is empty or there twice, a unit that is not known, metres or kelvins that do not come out, and a factor that is zero, not finite or not 16 lowercase hex digits return invalid_params with the reason.",
  "Another number of values than of terms returns input_count. A value that is not a finite number returns not_finite. A zero with a negative power returns division_by_zero. A partial product that overflows, or that is zero or subnormal although no value is zero, returns numeric.",
  "A node whose ports have other names, another order, more than one edge or other units than the parameters is refused before anything is evaluated (operator_ports). For the derivatives, a value in another unit returns unit.",
]
validation = "The seeded and boundary cases of fixtures/unc/model/contrib/product_cases.json, values and derivatives, lie within a relative error of 1.01 * 2^-53 for each multiplication and division (their number is the sum of the sizes of the powers, and one more for a derivative) of the exact value computed with rational arithmetic in Python. The derivatives agree with central differences."
"#,
    r#"# Spec card (UNC.PROP.NLIN). Cite designators and clause numbers only; never paste standards text.
id = "unc.prop.assess_nonlinearity@1.0.0"
title = "Assessment of whether linear propagation of uncertainty is good enough (criteria nlin@1)"
method = "The model is evaluated one standard uncertainty up and down for every input, at the four corners for every pair among at most 32 inputs (the ones that change the output most), and at 512 draws of all inputs from their distributions and correlations, each with the one opposite. At each point the straight line through the estimates with the given sensitivities is taken off. Differences of what is left give, per output, the curvature h along inputs and between them and the cubic terms e_i and q_ij beside the first-order contributions w_i. The curvature counts with tr((h R)^2) / 2, where R is the correlation matrix, and the cubic terms with the sum of 6 |w_i e_i| + 15 e_i^2 and of 2 |w_i q_ij| + 3 q_ij^2. The draws give the variance of what is left plus the size of twice its covariance with the line. V2 is the sum of curvature and cubic terms, or the value from the draws if that gives a worse outcome. V1 is the first-order variance. The outcome is linear_adequate up to V2 / V1 = 0.01, second_order_needed up to 0.1, and use_mcm above, or if V1 is zero or below 1e-6 V2, or if a kink is in reach, or if a probe fails. Sensitivities never come from the probes."
applicability = "Any model that linear propagation accepts. The value from the draws is an estimate: for a term of fourth order its relative standard deviation is about two thirds. A step or kink that fewer than about one in a thousand draws reach is not seen. The curvature and the cubic terms take the inputs as normal, and the cubic terms as not correlated. The thresholds have not been reviewed by an uncertainty expert, and the criteria have not been compared with the amendment to the guide. Where it matters, validate with a propagation of distributions (unc.prop.validate_lpu)."
references = [
  "JCGM 100:2008, clause 5.1.2, note on terms of higher order [unverified: clause numbering]",
  "JCGM 100:2008, amendment of 2026 on nonlinearity [unverified: designator and clauses, text not compared]",
  "JCGM 101:2008, clause 8 (validation against a Monte Carlo method) [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "A probe without a finite value gives the outcome use_mcm with the reason probe_failed and the input, not an error.",
  "An estimate that overflows gives use_mcm with the reason not_finite.",
  "A first-order result that counts a kink in reach gives use_mcm with the reason kink_in_reach.",
  "A first-order result of another model returns values; a kernel that is not that of the manifest returns provenance.",
]
validation = "Reproduces fixtures/unc/nlin (second derivatives taken symbolically, exact rational arithmetic) within 1e-12, and the closed-form variance of cubic polynomials in one and two normal inputs. The draws are compared with closed-form variances for terms up to the fourth order, in up to three inputs, with correlations, and for each distribution, within their scatter."
"#,
    r#"# Spec card (UNC.PROP.LPU.COMB). Cite designators and clause numbers only; never paste standards text.
id = "unc.prop.lpu@1.0.0"
title = "Linear propagation of uncertainty through a model graph"
method = "The model is evaluated once, every input at the expectation of its distribution or at the estimate given for it; the uncertainties are those of the stored distributions in both cases, and the result names the estimates if one was given. The sensitivity of each output to each input is chained from the analytic Jacobians of the operators, in the topological order of the graph with ties by node ID. With w_i = c_i * u_i, the variance is the sum of w_i^2 over all inputs and of 2 * rho_ij * w_i * w_j over the pairs of every correlation group, products split exactly and added in a fixed order (fid-num red::sum, no FMA). u_c is its square root and U = k * u_c. k is fixed, or the two-sided quantile of Student's t for the effective degrees of freedom 1 / sum((v_g / v)^2 / nu_g) over the independent parts, where a correlation group is one part with the smallest degrees of freedom of its members and the sum of the sizes of their parts as its share, a lower bound if parts work against each other. A kink of an operator nearer than kink_factor times the standard uncertainty of the value it is in raises the flag lpu_not_applicable."
applicability = "Models that are close to linear over the uncertainty of their inputs. Terms of higher order are left out, and where a sensitivity vanishes at the estimates (a product with a factor of zero) that can be the larger part: validate with a propagation of distributions. A fixed k claims no coverage probability. The degrees of freedom are those the caller declares. Kinks are only known where the derivative of an operator reports them. The Welch-Satterthwaite formula assumes independent parts."
references = [
  "JCGM 100:2008, clause 5 (combined standard uncertainty) [unverified: clause numbering]",
  "JCGM 100:2008, Annex G (effective degrees of freedom, coverage factor) [unverified: annex numbering]",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "A profile field out of range returns invalid_profile{field}.",
  "Degrees of freedom that are not a number of at least 1, for no input, given twice or other than those of a scaled-t input return invalid_dof{input, reason}; with Welch-Satterthwaite a type-A input without any returns dof_missing{input}.",
  "An operator without a registered derivative returns no_derivative; other failures of a derivative keep their codes of UNC.PROP.LPU.TAN. An operator without a finite value at the estimates returns operator_failed.",
  "Estimates for another model return values; a value given for an input whose bounded distribution has an end at exactly zero returns one_sided_distribution_mapped.",
  "A kernel that is not that of the manifest returns provenance; an overflow, or an underflow that would hide an uncertainty, returns numeric; more than 2^24 sensitivities return too_large.",
  "Correlated parts that cancel within what the correlation matrix can tell leave that limit as the variance, with the flag cancelled. Effective degrees of freedom below 1 count as 1, with the flag dof_floor; k may then be too small.",
]
validation = "Reproduces fixtures/unc/lpu/comb (a five-input length model and a network of five operators with two correlation groups) against exact rational arithmetic within 1e-14 for u_c and 1e-12 for the effective degrees of freedom and k. The quantile of Student's t is within 5e-12 of 50-digit quadrature for probabilities from 0.5 to 0.9999 and 1 to 1e9 degrees of freedom. The published examples of JCGM 100:2008, Annex H have not been run."
"#,
    r#"# Spec card (UNC.PROP.MCM.ADAPT, rule mcm-adapt@1). Cite designators and clause numbers only; never paste standards text.
id = "unc.prop.mcm_adapt@1.0.0"
title = "Adaptive Monte Carlo stopping rule and trial cap (mcm-adapt@1)"
method = "Trials run in blocks of M = max(10 000, ceil(100 / (1 - p))) with p read as the decimal it was written as. After each block h >= 2, for each of the block estimate, block standard uncertainty and the two block coverage-interval endpoints, s = standard deviation associated with the average of the h block values (divisor h (h - 1)). The tolerance delta is half a unit of the last of n_dig significant digits of the overall u(y), found by exact integer comparisons (a rounding carry raises the digit position). Stop when 2 s <= delta for all four, compared exactly; otherwise report cap_reached (flag not_converged, with the four s and delta) if one more block would exceed the cap; otherwise continue. Pure function of the block summaries: replays exactly with a counter-addressed RNG."
applicability = "Monte Carlo propagation with a scalar output, 0 < p < 1, 1 <= n_dig <= 17, cap >= 2 M. The caller supplies per-block summaries and the overall u(y) of all trials so far, and chooses the interval kind (probabilistically symmetric or shortest)."
references = [
  "JCGM 101:2008 (GUM Supplement 1), clause 7.9 (adaptive Monte Carlo procedure), clauses 7.9.2 and 7.9.4 [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "2"
failure_modes = [
  "Clause 7.9 gives no coverage-of-truth guarantee; the shortfall below 0.95 is a property of the rule (s with h-1 dof, optional stopping). Simulated runs of the published rule on two closed-form additive models put the stopped endpoints within delta of the analytic values in about 93 to 94 % of runs; about a quarter of runs stop at h = 2.",
  "u(y) near a digit boundary (for example 0.995 at two digits) changes delta by a factor of ten between consecutive blocks.",
  "A run that cannot meet the tolerance within the cap returns cap_reached with flag not_converged; its result must not be reported as converged.",
]
validation = "Decisions, spreads, tolerances and block sizes against an independent stdlib-Python exact-rational oracle (fixtures/unc/mcm/adapt/make_fixtures.py); D0 bit pins checked on x86-64, ARM64 and wasm32. Implementation check (simulated, not measured; run with UNC_MCM_ADAPT_FULL=1, not in CI): over 1000 seeds on the normal-input and rectangular-input additive models, the counts of runs whose estimate, u(y) and endpoints end within delta (999, 1000, 935, 940 and 1000, 1000, 938, 950) all agree at level 0.01, by an exact conditional binomial test, with the rates an independent Python reference simulation of the rule predicts [simulated]; median trial counts equal the asymptotic predictions (50 000 and 40 000)."
"#,
    r#"# Spec card (UNC.PROP.MCM.BLOCK). Cite designators and clause numbers only; never paste standards text.
id = "unc.prop.mcm_block@1.0.0"
title = "Monte Carlo trial block: counter-addressed sampling and per-trial kernel evaluation"
method = "For each global trial index t of the block (block_index * block_size up to the next block), every input is drawn from its UNC.MODEL.DIST distribution at RNG address (seed, input ordinal in ID order, t); a correlation group of normal inputs is drawn as one multivariate normal at the stream of its first input. A draw x of an input with a given estimate v becomes v + (x - m), where m is the expectation of the stored distribution, and the sampling plan then names the estimates of all inputs. Every operator of the validated model is then evaluated once, in Kahn order, through the kernel call interface, with one little-endian double blob per input port. A trial whose sample or output is NaN or infinite, or whose algorithm fails, is recorded by index with its code and excluded; the block continues. The output columns depend only on (model digest, inputs digest, seed, block index, block size)."
applicability = "Validated Uncertainty Models whose operators are in the running kernel's table and whose release manifest is bound to the kernel's compiled-in core digest; scalar values on every edge; correlation groups only of normal inputs. The bound model and the sampling plan are the two data inputs; the block spec is the parameter set."
references = [
  "JCGM 101:2008 (GUM Supplement 1), clauses 7.2 to 7.4 (propagation of distributions by Monte Carlo trials) [unverified: clause numbering]",
]
determinism = "D2"
input_arity = "2"
failure_modes = [
  "A model whose release manifest, kernel core digest or validation manifest disagree is refused before any trial (provenance).",
  "Kernel errors that do not depend on the trial (floating-point environment, lookup, card, arity, parameters) end the block instead of being counted as trial failures.",
  "Correlation groups with a non-normal member are refused: no copula is specified.",
]
validation = "Samples, failed trial indices, output values and the model and inputs digests against an independent stdlib-Python oracle (fixtures/unc/mcm/block/make_fixtures.py); block-order and thread-count independence and per-target bit pins (x86-64, ARM64, wasm32) of the canonical block bytes; Kolmogorov-Smirnov rejection counts of the rectangular-input additive model over 100 seeds within the exact two-sided 99 % binomial band of Binomial(100, 0.01)."
"#,
    r#"# Spec card (UNC.PROP.RANK). Cite designators and clause numbers only; never paste standards text.
id = "unc.prop.rank@1.0.0"
title = "Contributor ranking"
method = "LPU form: for sensitivities c and an exactly symmetric input covariance S, returns per input u_i(y) = |c_i| sqrt(S_ii) and the correlation-aware (Euler) variance share c_i (S c)_i / (c^T S c), with S c and c^T S c by fixed-order dot products (fid-num red::dot, no FMA). The covariance must pass a pairwise Cauchy-Schwarz test and leave only rounding in the remainder of a pivoted Cholesky (fid-num la::chol_pivoted). c^T S c within its rounding tolerance (4 (n + 1) 2^-53 |c|^T |S| |c| + (4 n + 4) 2^-1074) of zero is degenerate: shares absent, nothing divided. Shares whose fixed-order sum is not within 1e-12 of 1 are dropped and the sum reported. Samples form: per input the squared Pearson correlation of its samples with the output samples (two-pass: fixed-order mean, deviations, sum of squares and dot product), labelled approximate_src2. Contributors are sorted by descending u_i(y) or squared correlation in IEEE-754 total order, ties by input ID bytes, and every tie is flagged."
applicability = "An evaluated model with LPU sensitivities and a positive semi-definite input covariance, or Monte Carlo sample columns of every input and the output over the same trials. The squared correlation equals the variance share only for a linear model with independent inputs."
references = [
  "JCGM 100:2008, clause 5 (sensitivity coefficients and the combined standard uncertainty) [unverified: clause numbering]",
  "JCGM 101:2008 (propagation of distributions using a Monte Carlo method) [unverified: no clause defines this ranking]",
]
determinism = "D0"
input_arity = "1"
failure_modes = [
  "No inputs returns no_inputs; ids, cov or an input column of the wrong length returns dimension_mismatch.",
  "An ID that is not a token returns invalid_id; a repeated ID returns duplicate_id.",
  "A non-symmetric covariance returns not_symmetric; a negative variance or c^T S c below minus its rounding tolerance returns negative_variance; a covariance that fails the Cauchy-Schwarz or Cholesky-remainder test returns not_positive_semidefinite{i, j}.",
  "A NaN or infinite input, or an overflow, returns numeric with the fid-num error.",
  "Fewer than 2 samples returns too_few_samples; a constant output is degenerate, and a constant input or a sum of squares below 2^-1022 has no squared correlation, each with its reason.",
]
validation = "Reproduces the order, u_i(y) and shares of fixtures/unc/rank/lpu_3in.json within 1e-15 (with the x1/x2 tie broken by ID) and lpu_corr.json (rho = -0.9) against 50-digit references within 1e-14, ranks X2 first in mcm_samples.json (Y = X1 + 3 X2, 10^5 trials, seed 0x52414E4B) with method approximate_src2, flags the all-zero-sensitivity case degenerate, and produces canonical JSON byte-identical to the independent Python reference on x86-64, ARM64 and wasm32."
"#,
    r#"# Spec card (UNC.PROP.VALID). Cite designators and clause numbers only; never paste standards text.
id = "unc.prop.validate_lpu@1.0.0"
title = "Validation of LPU against Monte Carlo"
method = "Compares an LPU coverage interval [y - U_p, y + U_p] against a Monte Carlo coverage interval [y_low, y_high] at the same coverage probability p following JCGM 101:2008. Expresses the Monte Carlo standard uncertainty u_mcm rounded to n_dig significant decimal digits (default 2) as c * 10^l via exact integer/decimal extraction (prop::mcm::adapt::tolerance, no log10 and no target-dependent power loops), setting delta = 0.5 * 10^l. Computes d_low = |(y - U_p) - y_low| and d_high = |(y + U_p) - y_high| with plain IEEE-754 binary64 subtraction (no FMA) and returns validated = true iff both d_low <= delta and d_high <= delta compared exactly against 0.5 * 10^l. Refuses non-finite inputs, mismatched or out-of-range coverage probabilities, negative u_mcm, invalid n_dig, or empty/reversed intervals with incomparable{reason}."
applicability = "An LPU estimate y and positive expanded uncertainty U_p paired with an MCM coverage interval [y_low, y_high] and non-negative standard uncertainty u_mcm at the same coverage probability p in (0, 1)."
references = [
  "JCGM 101:2008, clause 8 (validation of the GUM uncertainty framework using a Monte Carlo method) [unverified: clause numbering]",
]
determinism = "D0"
input_arity = "8"
failure_modes = [
  "Any non-finite input returns incomparable{non_finite}.",
  "Mismatched coverage probabilities p_lpu != p_mcm return incomparable{coverage_probability_mismatch}.",
  "An empty or reversed LPU or MCM interval returns incomparable{empty_or_reversed_lpu_interval|empty_or_reversed_mcm_interval}.",
  "n_dig outside 1..=17 returns incomparable{invalid_n_dig}.",
]
validation = "Validates fixtures/unc/valid/linear_sum.json (Y = X1 + X2, seed 0xA11CE), rejects fixtures/unc/valid/square_near_zero.json (Y = X^2), reproduces exact delta on every row of fixtures/unc/valid/delta_cases.csv, rejects mismatched coverage probabilities with incomparable, and produces bit-identical canonical JSON digests across x86-64, ARM64 and wasm32."
"#,
];
