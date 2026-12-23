---
id: D-098
title: The sense of fitted directions
status: accepted
raised_by: alignment work on datum faces along the axes
blocks: []
decide_by: 2027-01-05
updated: 2026-12-22
---

# D-098: The sense of fitted directions

## Question

A fitted line, plane, circle or cylinder has a direction whose sign means nothing. Which of the two signs is stored?

## Context

REQ-KRN.LSQ.TRAIT-007 ([KRN.LSQ.TRAIT](../spec/krn/lsq/trait/NODE.md)) makes the first component that is not 0 positive. For a face along the axes that component is noise: (1e-9, 1, 0) stays, and (-1e-9, 1, 0) becomes (1e-9, -1, 0). So the stored normal of the commonest face of all turns round between two measurements of one part, and with it the signs of its residuals. Nothing in the result says so.

No rule without a hint can avoid this for every direction. Going continuously from a direction to its opposite, any choice of one of the two has to jump somewhere. A rule can only put the jump where parts seldom have faces. The first-component rule puts it on the plane x = 0, which holds two of the three axes.

## Options

| Option | For | Against |
|---|---|---|
| A: as now | Nothing changes | Jumps for faces along y and z |
| B: the component of largest magnitude is positive, ties to the first | Stable for the axes | Jumps where two components have equal size and opposite sign, so for faces at 45 degrees |
| C: the last component, in the order x, y, z, with a magnitude of at least 7/16 is positive | Stable for the axes and for faces at 30, 45 and 60 degrees between them | Jumps for some faces near 64 degrees from an axis; one constant to explain |
| D: outward from the material, from the points or their probing directions | The sense then means something | Points alone do not say where the material is; not every point set has directions |

A unit vector always has a component of at least 0.577, so rule C always finds one. The direction components that ordinary angles have are 0.5, 0.707, 0.866 and 1 (and 0.383 and 0.924 at 22.5 degrees), and 7/16 = 0.4375 lies clear of all of them. It is a binary fraction, so the comparison is exact.

## Recommendation

Option C for the stored sign, and no meaning for it: a caller that needs a sense names it. That is what the constructions do with `toward` ([KRN.CONS.OPS.CMD](../spec/krn/cons/ops/cmd/NODE.md)) and the tangential fits with `outward`. Option D is for the caller that knows the material side, not for the fit.

Option C lowers how often the sign turns. It does not make it safe to rely on.

## What would change

Measured on 2026-12-22: rule C was put into `sign_normalize` of `crates/fid-fit/src/contract/primitive.rs` in a separate checkout, and the tests of ten crates were run. Nothing of it is on a branch.

**Callers.** `sign_normalize` is reached through `normalize_direction`, `normalize_direction2` and `FittedFeature::canonical`:

- `fid-fit`: `contract` (every fit result, and the checks of degenerate data), `init`, `ls_lin`, `ls_cyl`, `mz_flat`, `mz_line3`, `mcc_cyl`, `tan_line`. `tan_plane` also works out by itself whether the rule turned the normal, and would have to use the same function.
- `fid-construct`: `elem_prim`, `elem_shape`, `ops_intlin`, `ops_intquad`, `ops_mid`, `ops_offs`, `ops_proj`, `ops_table`, `rel`.
- `fid-filter`: `disclose` checks the rule with code of its own.

**Tests that failed**, most of them for a pinned digest, a fixture or an expectation with the old sign:

- `fid-fit`: `contract`, `init`, `ls_cone`, `ls_cyl`, `ls_ell`, `ls_lin`, `ls_plan2d`, `ls_rnd`, `mcc_cyl`, `mic_cyl`, `mic_tr`, `mz_cyl`, `mz_flat`, `tan_line`, `tan_plane`
- `fid-construct`: `contract`, `elem_prim`, `elem_shape`, `ops_intlin`, `ops_intquad`, `ops_mid`, `ops_offs`, `ops_proj`, `ops_table`; `fid-construct-cmd`: `shape_inputs`, `value`
- `fid-filter`: `disclose`; `fid-fit-cmd`: `reject`; `fid-gps`: `form_cyl`, `form_derived_line`; `fid-kernel`: the golden calls

Four failures say more than that, and each needs a look before the change:

- `line_cone_edge_cases_hit_only_the_real_nappe_and_report_true_distances` (`ops_intquad`) finds a point 5.9 away from the expected one: it seems that the order of two intersections follows the direction of the line. Not looked into.
- `a_seeded_policy_names_its_seed` (`fid-fit-cmd`) and `ac1_fixture_is_a_genuine_plane_fit` (`fid-filter`): the copy of the rule in `disclose` refuses a normal that the new rule makes.
- `fit_trait_summary` (`tan_plane`): its copy of the rule works out the wrong sign of the residuals.
- `points_on_a_plane_have_no_width` (`mz_flat`) expects exactly 0 and gets 4e-32.

The cone has its axis from the apex into the cone, so its own sign does not change; its pinned digest covers more than that and has to be looked at. No test of `fid-gdt`, `fid-align` or `fid-align-solve` failed. That is no proof that they do not depend on the sign, only that no test shows it.

**Records.** The output digest of a fit whose sign changes is another one. By [D-046](D-046-card-input-arity-compatibility.md) an algorithm that no published kernel manifest lists needs no new version, and there is no such manifest yet. After the first one this change would need a new version of nearly every algorithm. If it is wanted, it should come before. An exact replay of a journal written before the change would not be identical.

## Decision

**Option C as recommended**, accepted 2026-12-22 after the review of an independent agent ([D-052](D-052-autonomous-zero-human-bottlenecks.md)). To do: change REQ-KRN.LSQ.TRAIT-007 and the function in one state with the regenerated fixtures, make `tan_plane` and `disclose` use the one function, look into the four failures above, and add a test that turns faces along the axes and at 30, 45 and 60 degrees by noise.

**Done 2026-12-22.** `contract::sign_turns` is the one rule; `tan_plane` and `disclose` use it. The generators of the reference data have the rule in code of their own, and their numbers agree with the kernel's. Of the four failures: the order of the two places where a line cuts a cone follows the direction of the line, and the regenerated reference has the same order; `disclose` and `tan_plane` had copies of the old rule; the width of 4e-32 is the rounding of 0, which the minimum-zone line and plane now take for 0 below 64 machine epsilons of the spread (it was 0 before by the luck of a sign). The test is `crates/fid-fit/tests/sense.rs`.

### What was renewed, and with what

For a branch that has pins or fixtures of its own from before the rule. The first three rows compute the reference data anew; run them before the pins.

| What | Command |
|---|---|
| `fixtures/cons`: `intlin-v1`, `intquad-v1`, `mid-v1`, `offs-v1`, `proj-v1`, `prim-defs-v1`, `shape-defs-v1` | `python3 fixtures/cons/make_<intlin, intquad, mid, offs, proj>_fixtures.py`, `python3 fixtures/cons/prim-defs-v1/make_prim_fixtures.py`, `python3 fixtures/cons/shape-defs-v1/make_shape_fixtures.py` |
| `fixtures/fit`: `axis-cyl-v1`, `ell-v1`, `lin-synth-v1`, `mcc-cyl-v1`, `mic-tr-v1`, `mz-flat-v1`, `rnd-partial-v1`; `slot-v1` and `rect-v1` | `python3 fixtures/fit/make_<axis_cyl, ell, lin, mcc_cyl, mic_tr, mz_flat, rnd, plan2d>_fixtures.py` |
| `fixtures/out/disc-record-v1` | `python3 fixtures/out/make_disc_fixtures.py` |
| `fixtures/man/asm/golden-v1.txt` | `KRN_MAN_ASM_WRITE=1 cargo test -p fid-kernel --test calls golden` |
| Digests in the tests of `fid-fit` (`init`, `ls_cone`, `ls_cyl`, `ls_ell`, `ls_plan2d`, `ls_rnd`, `mcc_cyl`, `mic_cyl`, `mz_cyl`, `mz_flat`, `tan_line`), `fid-construct` (`ops_intlin`, `ops_intquad`, `ops_offs`, `ops_proj`) and `fid-gps` (`form_cyl`, `form_derived_line`: two in one test, so twice) | `cargo test --no-fail-fast -p <crate> > run.txt 2>&1`, then `python3 tools/repin.py run.txt --write` |
| Expectations written by hand | `fid-construct` `contract`, `ops_table`; `fid-construct-cmd` `shape_inputs`, `value`; `fid-filter` `disclose`; `fid-fit` `contract`, `tan_plane`: take them from commit 6e156200 |

A generator that signs directions with code of its own needs the rule there: of the components taken from the last to the first, the first one of at least 0.4375 in magnitude is positive.
