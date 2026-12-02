---
id: D-057
title: The canonical form of a direction is a fixed point
status: accepted
raised_by: build of KRN.CONS.OPS.OFFS (finding on fid_fit::contract::normalize_direction)
blocks: []
decide_by: 2026-12-01
updated: 2026-12-02
---

# D-057: The canonical form of a direction is a fixed point

**Status: ACCEPTED 2026-12-01, autonomous under D-052.** Reviewed by an independent agent
reviewer (AGENTS.md rule 8) on 2026-12-02; the review changed the tolerance (see "Review").

## Question

Must `FittedFeature::canonical` be idempotent bit for bit, that is, must normalising a
direction that is already the output of `normalize_direction`, `normalize_direction2` or
`unit_direction` return it unchanged? If so, by which rule?

## Context

The rule on main was `u = d / red::norm2(d)` (one division per component), then the sign
rule. It is deterministic and bit-identical across targets, but it is not a fixed point.

- The computed length of `u` is exactly 1 for only about two thirds of all directions. For
  the rest it is a neighbouring float, mostly `1 - 2^-53`, and dividing by that moves every
  component up by one unit in the last place.
- Measured on the old rule with the tests of `crates/fid-fit/tests/canonical_fixed_point.rs`
  (the pass-through branch of `unit` removed; all eleven tests then fail): the reported vector
  moved by one unit in the last place in every component on the second pass; of 20 000
  seeded 3D directions 6 631 changed on a second `normalize_direction` (33.2 %), of 20 000
  seeded 2D directions 6 247 (31.2 %); of 1 000 seeded plane normals 349 changed when
  canonicalised a second time, 9 changed again on the third pass and 4 had not settled after
  100 more.
- Some directions never settle. `A = (3fe76419f7b5faa2, 3fd13f28689c45cf, 3fe40ff6249cff8d)`
  (bit patterns) has computed length `1 - 2^-53`; `A / len(A) = B` is `A` with every component
  one unit up and has computed length `1 + 2^-52`; `B / len(B) = A`. So "normalise until
  nothing changes" does not terminate.
- How often, in an independent Python model of the rule (bit-identical on the reported
  vector), over one million directions per row:

  | Directions | Fixed at once | One more change | Two or more, then fixed | Never settle |
  |---|---|---|---|---|
  | 3D, independent normal components | 66.68 % | 32.58 % | 0.54 % | 0.20 % |
  | 3D, uniform in the cube | 66.83 % | 32.33 % | 0.53 % | 0.31 % |
  | 2D, independent normal components | 68.22 % | 31.13 % | 0.65 % | none seen |
  | 2D, uniform in the square | 68.87 % | 30.49 % | 0.63 % | none seen |

- The fit code itself normalised twice: a fit calls `normalize_direction` and
  `FitResult::assemble` canonicalises the result again. The pinned direction of the fixed
  direction (2, 3, 6) in `fixtures/fit/lin-synth-v1` was therefore one unit in the last place
  above the correctly rounded (2/7, 3/7, 6/7) in every component, and the direction a fit
  reported could differ in the last place from the one its residuals were computed with.

Why it matters: `ConstructedElement::feature` canonicalises every construction result, so
a construction that passes a direction through (an offset, a projection, a copy) returned,
for about a third of all directions, a direction that differed in the last bit from the
canonical element it was given, with a different output digest. A second pass changed about
one direction in a hundred again, and the alternating ones changed on every pass. The
canonical bytes and the digest are what a journal entry records and what any later
comparison of two elements would use. `CORE.DEP.RECOMP` itself is not affected today: it
skips by element state (REQ-CORE.DEP.RECOMP-008), not by comparing digests, and a recompute
with the same inputs reproduced the same digests under the old rule too.

## Options

| Option | For | Against |
|---|---|---|
| A. Not required; say so in the doc comments and Open questions | No code or pin changes | The digest of an unchanged element changes; some vectors never settle; "canonical" does not mean what its name and REQ-KRN.LSQ.TRAIT-007 suggest |
| B. Repeat the division until nothing changes | Keeps the rule's shape | Does not terminate for up to 0.3 % of 3D directions; needs cycle detection and a tie rule that every port must reproduce; no bound on the work |
| C. Canonical means computed length exactly 1: divide, then step the largest component by units in the last place until `red::norm2` is 1 | Thinnest possible set, so every unit-length check elsewhere holds trivially; exact invariance under scaling by powers of two is kept | A search loop in the kernel and in every bit-exact model of it; a third of all outputs change, not only those of near-unit inputs |
| D. A direction whose computed length is within a fixed tolerance of 1 is unit length already and is returned unchanged; every other direction is divided once | One comparison; idempotence follows from a forward error bound; outputs for inputs that are not near unit length are bit-identical to the single division of today; a canonical input costs one norm and no division | The canonical set is a thin shell around unit length, not "length exactly 1", so a direction a fit computes near unit length is no longer rescaled; the tolerance is squeezed between the error bound of a division and the unit-length checks of consumers; a near-unit `d` and `2 d` can canonicalise to different bits |

## Decision

**Option D.** The canonical form is required to be a fixed point.

1. **Rule (pinned, `fid_fit::contract`, function `unit`).** With `len = red::norm2(d)`: a
   non-finite component or an overflowing norm is `FitError::Num`; `len < 2^-1022` is
   `FitError::InvalidDirection`; if `|len - 1| <= UNIT_DIRECTION_TOL` the direction is
   returned unchanged; otherwise every component is divided by `len`. The sign rule and the
   `-0.0` to `+0.0` step follow, unchanged.
2. **`UNIT_DIRECTION_TOL = 3 * 2^-52`** (`6 * 2^-53`, three units in the last place of 1.0),
   a public constant of `fid_fit::contract`. It is bounded on both sides:
   - from below by the computed length of a divided direction, which is within `5 * 2^-53`
     of 1 (next section), so that the result of a division is itself left unchanged;
   - from above by the unit-length checks of the code that consumes canonical features. The
     tightest is `fid_filter::disclose`, which refuses a direction whose `red::sum_sq` differs
     from 1 by more than `UNIT_LENGTH_TOL = 16 * 2^-53`. With this tolerance the sum of
     squares of a canonical direction is within `14 * 2^-53` of 1. Every other check found
     (`fid-gps`, `fid-construct`, `fid-align-solve`, `fid-geo-frame`) allows `1e-12` or more.
3. The rule serves `normalize_direction`, `normalize_direction2` and `unit_direction`, and
   through them `FittedFeature::canonical`, `FitResult::assemble`,
   `foot_of_perpendicular` and `ConstructedElement::feature`.
4. **Guarantees.** For every accepted input, `canonical` of a canonical feature returns it
   bit for bit; every canonical direction `u` has `|red::norm2(u) - 1| <= 6 * 2^-53` and
   `|red::sum_sq(u) - 1| <= 14 * 2^-53`; and `fid_filter::disclose::ImpactDisclosure::new`
   accepts every direction `canonical` returns.
5. **Not promised.** `d` and `c d` need not canonicalise to the same bits (they never did,
   except for powers of two). Two directions that differ in the last place stay different.
   A canonical direction is unit length to within the tolerance, not to within the rounding
   of one division.
6. **Versions.** No algorithm ID is bumped: nothing is released (no kernel manifest has been
   published, the condition D-046 names), and earlier output changes before release were
   handled the same way, by re-recording the bit-pins.

### Why one division is enough

Let `u = 2^-53`. Every operation below is one correctly rounded IEEE-754 binary64 operation
(KNP-1: no FMA; the square root is `fid_num::f::sqrt`).

- `red::norm2` scales by an exact power of two so that the largest component is in `[1, 2)`,
  squares (relative error at most `u` each), sums at most three non-negative terms by the
  Neumaier rule (the two error terms are exact, so the sum has relative error at most
  `u + 2u^2`), takes the square root (which halves the relative error of its argument and
  adds at most `u`) and scales back. So `len = |d| (1 + b)` with `|b| <= 2u + 7u^2`.
- The scaling back is exact whenever the result is a normal number, with one exception: a
  length just below `2^-1022` can round up to exactly `2^-1022` and is then accepted, with
  one more relative error of at most `u`. In that case the division is by a power of two
  and is exact, so the bound below is not exceeded.
- Each quotient `d_i / len` has relative error at most `u`, so the true length of the
  quotient vector is `(1 + e) / (1 + b)` with `|e| <= u`.
- Its computed length adds another factor `1 + b'` with `|b'| <= 2u + 7u^2`.

The computed length of `d / len` is therefore within `u + 2 (2u) + O(u^2) < 5.1 * 2^-53` of
1. The floats in that range are `1 - k 2^-53` for `k = 1..5`, 1, `1 + 2^-52` and `1 + 2^-51`,
all inside the tolerance `6 * 2^-53`, so a second call takes the pass-through branch. A
second call could only divide if the computed length reached `1 - 7 * 2^-53` or
`1 + 8 * 2^-53`, which needs `red::norm2` to be a whole unit less accurate than it is.
Squares or quotients that underflow carry an absolute error below `2^-1074` against a sum of
at least 1 and do not change the bound. `red::norm2` depends on the absolute values only, so
the sign rule does not change the computed length.

For the upper bound: `red::norm2(u)` is the rounded square root of `red::sum_sq(u)` for a
near-unit `u` (the scaling inside `norm2` is by an exact power of two), so
`|norm2 - 1| <= 6 * 2^-53` gives a sum of squares between `1 - 12 * 2^-53` and
`1 + 14 * 2^-53`.

Measured on the Python model: over 3 million divided vectors (random, structured and
chosen so that the quotients round badly; 2D and 3D; lengths from `2^-1022` up; components
down to subnormal) the computed length after one division differed from 1 by at most
`3 * 2^-53`, and no vector changed on a second pass. The reviewer's own model and search
(13 thousand million divided vectors) found the same maximum, well inside the tolerance.

## Consequences

- **Code.** `crates/fid-fit/src/contract/primitive.rs` (rule, constant, doc comments of
  `FittedFeature::canonical` and the three functions), a doc line in
  `crates/fid-fit/src/mic_tr.rs` and `crates/fid-construct/src/contract/geom.rs` (doc
  comments of `ConstructedElement`).
- **Tests.**
  - `crates/fid-fit/tests/canonical_fixed_point.rs`: the reported vector, the alternating
    pair, (2, 3, 6) / 7, both branches at the edge of the tolerance with one and with two
    components, the smallest accepted length and lengths near overflow, the unit-length
    guarantees, seeded 2D and 3D directions, every primitive that carries a direction, and
    the results of line, plane and tangential-plane fits. All eleven fail on the old rule;
    three fail on a tolerance of `2^-50`.
  - `an_element_passed_through_unchanged_keeps_its_digest` in
    `crates/fid-construct/tests/contract.rs`: a pass-through construction over three
    generations.
  - `accepts_what_fid_fit_calls_canonical` in `crates/fid-filter/tests/disclose.rs` (a test
    added to another leaf's file, because it guards the two tolerances against each other):
    the record accepts every direction `canonical` returns.
- **Fixture models.** `fixtures/fit/make_lin_fixtures.py` and
  `fixtures/fit/make_mic_tr_fixtures.py` reproduce the rule bit for bit and were updated.
  `fixtures/fit/lin-synth-v1/cases.txt` was regenerated (three cases: `line3-fixed`,
  `line2-tilted`, `line2-fixed`); `fixtures/fit/mic-tr-v1` did not change.
- **Bit-pins re-recorded** in `crates/fid-fit/tests`: `init.rs`, `ls_cone.rs`, `ls_cyl.rs`,
  `ls_ell.rs`, `ls_rnd.rs`, `mcc_cyl.rs`, `tan_plane.rs`. Each constant names its previous
  value. No pin of another crate moved. The old and the new rule were run side by side on
  every pinned value:
  - The line, plane, ellipse and tangential-plane results move by at most `2e-14` in
    absolute terms (units in the last place of the values concerned; the largest are on
    the line fitted 1 km from the origin).
  - In the iterative fits (circle, sphere, cylinder, cone, the circumscribed cylinder) a
    last-place change in a direction also changes iteration counts (in 21 pinned cases),
    stop reasons (5), condition estimates and other diagnostics, and the selected start
    (21 cases; in each, the objectives of the old and the new winner agree to `1.4e-12`
    relative or better). The fitted features of well-posed cases move by at most
    `1.4e-11`. The deliberately ill-conditioned cases (short arcs, the `hard-*` cones)
    move within their conditioning: up to `4.9e-9` in a short-arc cylinder axis and
    `1.4e-8` in a hard cone.
  - One flag changes: `local_optimum_only` of the cone case `hard-noisy-7` goes from false
    to true. Its five converged starts reach the same objective to 15 digits under both
    rules, and their parameters scatter by about the agreement tolerance, just inside it
    before and just outside it now. No case changes between a result and an error; error
    cases keep their code, and some carry slightly different numbers in their fields.
  - Every test that compares with an independent reference under a tolerance passes
    unchanged.
- **Unit length of fit results.** A direction a fit computes within the tolerance of unit
  length is now returned as computed instead of being divided once more, so fit results
  are unit length to within the guarantee (`14 * 2^-53` in the sum of squares), no longer
  to within the rounding of a division. Measured: on 20 000 least-squares planes and
  20 000 lines the sum of squares of the returned direction was within `4 * 2^-53` of 1
  under the old rule and within `6 * 2^-53` under the new one. Tangential planes reach the
  guarantee: on 11 942 near-flat plates whose form error tilts the tangential plane by
  `3e-9` to `3e-7` rad against the least-squares start, it was within `4 * 2^-53` before;
  now 625 results are further than `6 * 2^-53` from 1 and 88 sit at `1 + 14 * 2^-53`.
- **Spec.** No node is edited: REQ-KRN.LSQ.TRAIT-007 and REQ-KRN.CONS.DECL-005 hold as
  written, and this record is the pinned rule's home besides the code.
- **Follow-up for KRN.CONS.OPS.OFFS** (the leaf that found this, not built on main yet). Its
  Design says the direction is "renormalised with `fid_num::f::sqrt`". A construction that
  divides by a length of its own and stores the quotient can still move a canonical
  direction in the last place, which this rule cannot undo: the quotient is near unit
  length and is kept. To pass a direction through unchanged, an offset should store the
  input direction itself, or use `normalize_direction` / `unit_direction`, which leave a
  canonical direction alone. The same holds for any other code that normalises with its own
  division.
- **Possible simplification, not done here.** `fid_filter::disclose` checks canonical form
  with a tolerance of its own because the exact test was not usable before this decision.
  It could now test `feature.canonical()? == feature` bit for bit and drop
  `UNIT_LENGTH_TOL`; that would remove the upper bound on `UNIT_DIRECTION_TOL`.
- Descriptions of the mathematical map `d / |d|` elsewhere (for example in `fid-kunc`'s
  `prop::mvar::param`) are left as they are: they hold to within the tolerance.
- Amending the rule or the tolerance needs a new decision record that lists `D-057` in
  `amends:`, and re-recorded pins.

## Review

The first version of this record set the tolerance to `2^-50` (`8 * 2^-53`). The independent
review found that this shell is wider than `fid_filter::disclose`'s unit-length check: a
direction with sum of squares `1 + 18 * 2^-53`, for example `(1, 1.5 * 2^-25, 0)` or some
tangential-plane normals of near-flat plates, was canonical and was refused by
`ImpactDisclosure::new` (in the review's sample, 197 of 39 830 such fits). The tolerance was
narrowed to `3 * 2^-52` before merge, the cross-crate test above was added, and no bit-pin
changed between the two values. The review also corrected statements of this record (how
often a direction changes again, what `CORE.DEP.RECOMP` does, the scope of D-046) and asked
for the tests of extreme lengths, of the two-component edge and of fit results.

A second pass by the same reviewer on the narrowed tolerance found no defect in the rule:
by its report, no direction changed on a second pass in 5.8 thousand million vectors, and
`ImpactDisclosure::new` refused none of 210 million canonical features. It corrected two
measured statements above (the 2D row of the table and the unit length of tangential-plane
results) and asked for the test of a length with the largest exponent.
