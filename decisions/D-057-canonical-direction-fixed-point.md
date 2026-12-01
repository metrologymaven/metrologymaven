---
id: D-057
title: The canonical form of a direction is a fixed point
status: accepted
raised_by: build of KRN.CONS.OPS.OFFS (finding on fid_fit::contract::normalize_direction)
blocks: []
decide_by: 2026-12-01
updated: 2026-12-01
---

# D-057: The canonical form of a direction is a fixed point

**Status: ACCEPTED 2026-12-01, autonomous under D-052.** The change that carries this record
is reviewed by an independent agent reviewer (AGENTS.md rule 8).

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
- Measured on the unchanged Rust function (`crates/fid-fit/tests/canonical_fixed_point.rs`
  run against `primitive.rs` as it was on main, where every test in the file fails): the reported
  vector moved by one unit in the last place in every component on the second pass; of
  20 000 seeded 3D directions 6 631 changed on a second `normalize_direction` (33.2 %), of
  20 000 seeded 2D directions 6 247 (31.2 %); of 1 000 seeded plane normals 349 changed when
  canonicalised a second time, 9 changed again on the third pass and 4 had not settled after
  100 more.
- Some directions never settle. `A = (3fe76419f7b5faa2, 3fd13f28689c45cf, 3fe40ff6249cff8d)`
  (bit patterns) has computed length `1 - 2^-53`; `A / len(A) = B` is `A` with every component
  one unit up and has computed length `1 + 2^-52`; `B / len(B) = A`. In an independent Python
  model of the rule (bit-identical on the reported vector) 0.2 % of 200 000 random directions
  end in such a pair, so "normalise until nothing changes" does not terminate.
- The fit code itself normalised twice: a fit calls `normalize_direction` and
  `FitResult::assemble` canonicalises the result again. The pinned direction of the fixed
  direction (2, 3, 6) in `fixtures/fit/lin-synth-v1` was therefore one unit in the last place
  above the correctly rounded (2/7, 3/7, 6/7) in every component, and the direction a fit
  reported could differ in the last place from the one its residuals were computed with.

Why it matters: `ConstructedElement::feature` canonicalises every construction result, so
a construction that passes a direction through (an offset, a projection, a copy) returned a
direction that differed in the last bit from the canonical element it was given, with a
different output digest. Chains of constructions drifted by one unit in the last place per
generation, and anything that compares digests to decide that an element did not change
(recompute skipping in `CORE.DEP`) saw a change where the geometry is the same.

## Options

| Option | For | Against |
|---|---|---|
| A. Not required; say so in the doc comments and Open questions | No code or pin changes | The digest of an unchanged element changes; chains drift; some vectors never settle; "canonical" does not mean what its name and REQ-KRN.LSQ.TRAIT-007 suggest |
| B. Repeat the division until nothing changes | Keeps the rule's shape | Does not terminate for 0.2 % of directions; needs cycle detection and a tie rule that every port must reproduce; no bound on the work |
| C. Canonical means computed length exactly 1: divide, then step the largest component by units in the last place until `red::norm2` is 1 | Thinnest possible set; exact invariance under scaling by powers of two is kept | A search loop in the kernel and in every bit-exact model of it; a third of all outputs change, not only those of near-unit inputs; no measurable gain at the 1e-16 level |
| D. A direction whose computed length is within a fixed tolerance of 1 is unit length already and is returned unchanged; every other direction is divided once | One comparison; idempotence follows from a forward error bound; outputs for inputs that are not near unit length are bit-identical to the single division of today; a canonical input costs one norm and no division | The canonical set is a shell of half-width `2^-50` around unit length, not "length exactly 1"; a near-unit `d` and `2 d` can canonicalise to different bits |

## Decision

**Option D.** The canonical form is required to be a fixed point.

1. **Rule (pinned, `fid_fit::contract`, function `unit`).** With `len = red::norm2(d)`: a
   non-finite component or an overflowing norm is `FitError::Num`; `len < 2^-1022` is
   `FitError::InvalidDirection`; if `|len - 1| <= UNIT_DIRECTION_TOL` the direction is
   returned unchanged; otherwise every component is divided by `len`. The sign rule and the
   `-0.0` to `+0.0` step follow, unchanged.
2. **`UNIT_DIRECTION_TOL = 2^-50`** (four units in the last place of 1.0), a public constant
   of `fid_fit::contract`.
3. The rule serves `normalize_direction`, `normalize_direction2` and `unit_direction`, and
   through them `FittedFeature::canonical`, `FitResult::assemble`,
   `foot_of_perpendicular` and `ConstructedElement::feature`.
4. **Guarantees.** For every accepted input, `canonical` of a canonical feature returns it
   bit for bit, and every canonical direction `u` has `|red::norm2(u) - 1| <= 2^-50`.
5. **Not promised.** `d` and `c d` need not canonicalise to the same bits (they never did,
   except for powers of two). Two directions that differ in the last place stay different.
6. **Versions.** No algorithm ID is bumped: no kernel release manifest has been published
   (D-046 rule 2 applies to released algorithms). The bit-pins are re-recorded instead.

### Why one division is enough

Let `u = 2^-53`. Every operation below is one correctly rounded IEEE-754 binary64 operation
(KNP-1: no FMA; the square root is `fid_num::f::sqrt`).

- `red::norm2` scales by an exact power of two so that the largest component is in `[1, 2)`,
  squares (relative error at most `u` each), sums at most three non-negative terms by the
  Neumaier rule (the two error terms are exact, so the sum has relative error at most
  `u + 2u^2`), takes the square root (which halves the relative error of its argument and
  adds at most `u`) and scales back exactly. So `len = |d| (1 + b)` with `|b| <= 2u + 7u^2`.
- Each quotient `d_i / len` has relative error at most `u`, so the true length of the
  quotient vector is `(1 + e) / (1 + b)` with `|e| <= u`.
- Its computed length adds another factor `1 + b'` with `|b'| <= 2u + 7u^2`.

The computed length of `d / len` is therefore within `u + 2 (2u) + O(u^2) < 5.1 * 2^-53` of
1. The floats in that range are `1 - k 2^-53` for `k = 1..5`, 1, `1 + 2^-52` and `1 + 2^-51`,
all inside the tolerance `8 * 2^-53`, so a second call takes the pass-through branch.
Squares or quotients that underflow carry an absolute error below `2^-1074` against a sum of
at least 1 and do not change the bound. `red::norm2` depends on the absolute values only, so
the sign rule does not change the computed length. The margin of `3 * 2^-53` is deliberate:
the bound stays true if `red::norm2` were up to 1.5 units less accurate.

Measured on the Python model: over 3 million divided vectors (random, structured and
chosen so that the quotients round badly; 2D and 3D; lengths from `2^-1022` up; components
down to subnormal) the computed length after one division differed from 1 by at most
`3 * 2^-53`, and no vector changed on a second pass.

## Consequences

- **Code.** `crates/fid-fit/src/contract/primitive.rs` (rule, constant, doc comments of
  `FittedFeature::canonical` and the three functions) and
  `crates/fid-construct/src/contract/geom.rs` (doc comments of `ConstructedElement`).
- **Tests.** `crates/fid-fit/tests/canonical_fixed_point.rs` (the reported vector, the
  alternating pair, (2, 3, 6) / 7, both branches at the edge of the tolerance, the
  unit-length guarantee, seeded 2D and 3D directions, every primitive that carries a
  direction) and `an_element_passed_through_unchanged_keeps_its_digest` in
  `crates/fid-construct/tests/contract.rs` (a pass-through construction over three
  generations).
- **Fixture models.** `fixtures/fit/make_lin_fixtures.py` and
  `fixtures/fit/make_mic_tr_fixtures.py` reproduce the rule bit for bit and were updated.
  `fixtures/fit/lin-synth-v1/cases.txt` was regenerated (three cases: `line3-fixed`,
  `line2-tilted`, `line2-fixed`); `fixtures/fit/mic-tr-v1` did not change.
- **Bit-pins re-recorded** in `crates/fid-fit/tests`: `init.rs`, `ls_cone.rs`, `ls_cyl.rs`,
  `ls_ell.rs`, `ls_rnd.rs`, `mcc_cyl.rs`, `tan_plane.rs`. Each constant names its previous
  value. The old and the new rule were run side by side on every pinned value: the line,
  plane, ellipse and tangential-plane results move by at most `2e-14` in absolute terms
  (units in the last place of the values concerned; the largest are on the line fitted
  1 km from the origin). In the iterative fits (circle, sphere, cylinder, cone, their initial
  estimates and the circumscribed cylinder) a last-place change in a direction also changes
  iteration counts, stop reasons, condition estimates and the winner among multistart
  results that tie to rounding, and the deliberately ill-conditioned cases (short arcs, the
  `hard-*` cones) move within their conditioning. Every test that compares with an
  independent reference under a tolerance passes unchanged.
- **Spec.** No node is edited: REQ-KRN.LSQ.TRAIT-007 and REQ-KRN.CONS.DECL-005 hold as
  written, and this record is the pinned rule's home besides the code.
- **Other normalisations.** Code that divides by a length of its own (not through these three
  functions) is not covered and can still change a canonical direction in the last place.
  A construction that must pass a direction through unchanged should copy it or use these
  functions.
- Amending the rule or the tolerance needs a new decision record that lists `D-057` in
  `amends:`, and re-recorded pins.
