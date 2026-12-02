---
id: KRN.CONS.OPS.OFFS
title: Offsets of points, lines, planes and circles
level: 4
parent: KRN.CONS.OPS
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-construct]
satisfies: [REQ-KRN.CONS.OPS-001, REQ-KRN.CONS.OPS-002, REQ-KRN.CONS.OPS-004]
covers: [GOM.CON.16]
depends_on: [KRN.CONS.DECL, KRN.LSQ.TRAIT, KRN.NUM.FN]
side_effect: R1
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-02
---

# KRN.CONS.OPS.OFFS: Offsets of points, lines, planes and circles

## Purpose

Moves an element by a signed distance along a defined direction: a plane along its normal, a point or line along a direction taken from another element, a circle along its axis or radially (a circle offset radially changes its radius). Offsets are how users build a "plane 5 mm below the top face" or a "circle 1 mm inside the hole".

## Scope

**In:** variants `construct.offset.plane_normal@1.0.0`, `point_dir@1.0.0` and `line_dir@1.0.0` (direction from a line or plane normal element), `circle_axial@1.0.0`, `circle_radial@1.0.0`; the signed distance as an authored quantity converted once to SI; the negative-radius case.
**Out:** command and dispatch (`KRN.CONS.OPS.TABLE`); offsets of meshes or CAD surfaces (`SCAN`, `GEO`).

## Requirements

- **REQ-KRN.CONS.OPS.OFFS-001** Each variant shall implement the `Construction` trait and translate the element by the signed distance along the defined direction, keeping orientation and other parameters unchanged.
- **REQ-KRN.CONS.OPS.OFFS-002** `circle_radial` shall change the radius by the signed distance, and if the resulting radius is not positive, then it shall return `Undefined{reason: non_positive_radius}`.
- **REQ-KRN.CONS.OPS.OFFS-003** If the direction element has zero length or is undefined, then the variant shall return `IllConditioned{measure: "direction_norm"}`.
- **REQ-KRN.CONS.OPS.OFFS-004** Each variant shall pass the `KRN.CONS.DECL` recompute-equivalence harness on fixture `fixtures/cons/offs-v1`, with the distance in the parameter digest.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/cons/offs-v1` (1 000 seeded cases per variant), when each variant runs, then results agree with closed-form references within 1e-12 relative [unverified tolerance].
- **AC-2** Given a 5 mm circle and `circle_radial` of -6 mm, then the variant returns `Undefined{reason: non_positive_radius}`.
- **AC-3** Given the same offset with distances 1 mm and 2 mm, then the parameter digests differ.
- **AC-4** Given the harness, then repeat and replace-then-evaluate are bit-identical on x86-64, ARM64 and wasm32.

## Design

- **Registry command(s):** none; dispatched by `construct.offset_element@1` in `KRN.CONS.OPS.TABLE`.
- **Algorithm:** translation by d times the unit direction (direction renormalised with `fid_num::f::sqrt`).
- **Errors:** `Undefined`, `IllConditioned`, `WrongInputKind`, `Num`.
- **Determinism:** D0.
- **Performance budget:** < 0.5 microseconds per offset [unverified until measured].
- **Crate:** `fid-construct` (module `ops_offs`).

## Test fixtures

`fixtures/cons/offs-v1`: seeded generator with closed-form references, CC-BY-4.0.

## Build prompt

> In crate `fid-construct` (pure Rust, f64, no I/O, no `unsafe`; depends on `fid-num` and `fid-fit` only), add module `ops_offs` implementing the `Construction` trait for `construct.offset.plane_normal@1.0.0`, `point_dir@1.0.0`, `line_dir@1.0.0`, `circle_axial@1.0.0` and `circle_radial@1.0.0`: translate by the signed distance along the unit direction (or change the radius), returning `Undefined{reason: non_positive_radius}` and `IllConditioned{measure: "direction_norm"}` where applicable; the distance is part of the parameter digest. No command rows here. Tests: `fixtures/cons/offs-v1`, negative-radius case, digest change with distance, `KRN.CONS.DECL` harness on x86-64/ARM64/wasm32. KNP-1: no FMA, transcendentals via `fid_num::f`, no `f64::min`/`max`; deny `unwrap`/`expect`/`panic`. Acceptance: AC-1..AC-4 of spec node KRN.CONS.OPS.OFFS.

## Open questions

- Build notes (2026-12-01, `fid_construct::ops_offs`; revised 2026-12-02 after an independent review), for review:
  - **Offset sense, open: needs a decision.** A positive distance moves along the kernel's canonical direction (`fid_fit::contract::normalize_direction`: unit length, first non-zero component positive), so the sign of a supplied normal or direction never changes the result, and its length only through the rounding of the normalisation. The Design's "renormalised with `fid_num::f::sqrt`" is met through that one rule (its norm is `fid_num::red::norm2`), not through a second local square root. For every element the kernel holds (canonical by REQ-KRN.LSQ.TRAIT-007) this is the Design formula. The side is therefore not continuous in the direction: two elements that differ only in the sign of the first non-zero direction component, however small it is, are offset to opposite sides by the same distance. A plane at z = 20 mm offset by -5 mm lies at z = 15 mm for the normal (1e-9, 0, 1) and at z = 25 mm for (-1e-9, 0, 1); test `req1_directions_a_hair_apart_are_offset_to_opposite_sides` pins this for the four variants that move along a direction. For a measured plane, line or circle whose direction lies near the yz-plane (a top face with its normal near Z, a side face with its normal near Y) that sign is measurement noise, so the Purpose's "plane 5 mm below the top face" is not met reliably for measured inputs. The signed distance is a parameter value in the declaration's parameter digest and is applied unchanged when the element is evaluated again on a replaced input: the harness of REQ-KRN.CONS.DECL-005 does exactly that, and after an input is replaced (REQ-CORE.DEP-007) `CORE.DEP.RECOMP` recomputes each dependent by running its recorded command again with its recorded arguments (`fid_dep::recompute::RecordedCommand`). So a sign the caller chose holds only for the geometry the caller looked at. The earlier note placed a side selector in `KRN.CONS.OPS.TABLE`, whose Design lists only `distance`; a selector resolved once into the sign of the distance would be frozen in the same way, so whatever names the side has to be read on every evaluation. No rule over the element and a signed distance alone has a stable side, because every direction the kernel holds is sign-normalised: it takes an orientation reference (a direction or a point that names the side). The choice is non-local (AGENTS.md hard rule 7) and no decision records it yet: it is also the rule of the merged `construct.build_point.along_axis@1.0.0` (`fid_construct::elem_prim`), and `construct.offset.*@1.0.0` fixes it in pins and digests. A decision should confirm or change the 1.0.0 sense and say where an orientation reference lives before `KRN.CONS.OPS.TABLE` exposes `construct.offset_element@1`: a command parameter resolved again on every run (the parameter digest of the kernel declaration then changes when the side flips), or an input or parameter read inside `evaluate` under new variants or a new algorithm version. None of that is built here: it would add a parameter, an input role and an error path that this leaf does not specify.
  - **REQ-001, "unchanged".** Orientation and sizes of the result are bit-identical to `FittedFeature::canonical` of the input, because the contract canonicalises every result once. That canonical form is not idempotent, so for an input that is already canonical (what a fit or an earlier construction hands over) "orientation unchanged" does not hold bit for bit: a component of the direction can move by one or two binary64 steps. Over the fixture's 1 000 cases per variant, the direction of a canonical input moves in 219 (`plane_normal`), 235 (`line_dir`), 239 (`circle_axial`) and 224 (`circle_radial`) cases, never by more than 2 steps in a component. The generator counts this with its own model of the rule (the `recanonical` keys of `pins.txt`), and test `req1_a_canonical_element_keeps_its_orientation_within_two_binary64_steps` must find the same counts. Sizes are unchanged bit for bit, and so is the location for a zero distance, except that a `-0.0` coordinate is returned as `+0.0` (every result coordinate is `(p + d * u) + 0.0`, and `circle_radial` returns the centre as `c + 0.0`). The non-idempotence is a `KRN.LSQ.TRAIT` property (REQ-KRN.LSQ.TRAIT-007 does not ask for idempotence) and is not changed here. Whether the canonical form should be idempotent is a question for that node, by a decision; the pinned counts then become 0. The final gate review (2026-12-02) adds, from its own model of the rule and a temporary test through `contract::run` (the figures are the gate's and are not repeated by a committed test): applying the rule again does not always converge. Of 300 000 random directions, 200 566 are fixed at once, 96 947 after one more application, 1 567 after two to four, and 920 (0.31 %) never; those alternate between two values (period 2), with at most 2 steps per application and at most 3 steps of drift from the first canonical form. In a chain of offsets the orientation of such an element never settles, so "apply the rule until it is stable" is not a way to make the canonical form idempotent. Example for the `KRN.LSQ.TRAIT` decision: the canonical plane whose normal is built from v = (0x1.8f09434590bacp-2, -0x1.9d86dd2055578p-1, 0x1.fe7107d87f690p-1), offset by a zero distance eight times in a chain, alternates between the normals 3fd2994a83ef91d9 bfe3463164dac1e8 3fe7ca93c4508774 and 3fd2994a83ef91da bfe3463164dac1e9 3fe7ca93c4508775 (binary64 bit patterns).
  - **REQ-003, not met as worded: needs an erratum.** `contract::run` refuses a direction with a norm below `2^-1022`, zero included, when it binds the inputs, as `InvalidFeature{index, code: invalid_direction}`, before any variant runs (a direction that is not finite, or whose norm overflows, is `InvalidFeature{index, code: numeric}`); an undefined element has no geometry to supply; a direction element that is neither a 3D line nor a plane is `WrongInputKind`. `Inputs` can be built only by `Inputs::bind`, which normalises the same vector with the same function as the variants, so no caller can make a variant see such a direction, and no variant returns `IllConditioned`. The requirement cannot be met inside this leaf, only by changing the `KRN.CONS.DECL` binding or by rewording it. The variants' own normalisation maps a failure to the binding's error (index and code), which only a unit test can observe. The first build mapped it to `IllConditioned` with `Measure::Ratio` against a module constant; that contradicted the `KRN.CONS.DECL` error model (an exact condition is not ill-conditioning, and a threshold is a `ConstructParams` field by REQ-KRN.CONS.DECL-004) and was removed together with the constant. Erratum for the spec lane, not made in this build: reword REQ-003 to the contract's behaviour (for example "If the direction of the offset element or of the direction element has a norm below 2^-1022, then the construction shall return `InvalidFeature{index, code: invalid_direction}` and no element"), give a direction element of the wrong kind its own requirement (`WrongInputKind` with index 1), and align the Design's Errors line (no `IllConditioned`; add `InvalidFeature` and `MissingParam`) and the Build prompt's `IllConditioned{measure: "direction_norm"}`. AC-1 to AC-4 do not depend on REQ-003.
  - **Contract change.** `UndefinedReason::NonPositiveRadius` (`non_positive_radius`) is an additive variant of the `KRN.CONS.DECL` error type; the pinned code list in `crates/fid-construct/tests/contract.rs` is extended by it.
  - **Scope choices.** Lines and circles are the 3D features (`line3`, `circle3`), as in `KRN.CONS.OPS.MID`. A line offset along a direction parallel to itself is returned (only its reference point moves). No variant reads the general thresholds. `distance` is a required `length` parameter in SI metres (absent or of another kind: the contract's `MissingParam`, an error the Design does not list, reported before a wrong input kind); the authored value is converted once by whoever builds the parameters. A direction element that is neither a 3D line nor a plane is `WrongInputKind` with index 1 and one expected kind, although two are accepted (`InputKind` cannot name both): `line3` for a feature of another kind, any feature for a scalar or a point set. With both inputs of the wrong kind, the offset element (index 0) is the one reported. The module calls `fid_num::check_finite` (`KRN.NUM.ERR`) and reaches `KRN.NUM.FN` only through the direction rule of `KRN.LSQ.TRAIT` (whose norm is `KRN.NUM.RED`), while `depends_on` lists `KRN.NUM.FN` and not `KRN.NUM.ERR`; `depends_on` is spec content, outside an implementation's lane, and is left as it is. No spec cards and no command rows are added here.
  - **Evidence.** `fixtures/cons/offs-v1` holds, beside the closed-form references (exact rational arithmetic), bit pins of the pinned operation sequence, a digest over every harness outcome per variant and the counts for canonical inputs. The worst deviation of a pin from its closed form is 2.4e-16 relative, so AC-1's 1e-12 holds with a wide margin. AC-4 is demonstrated on two of its three platforms. The tests read the fixture with `include_str!` and assert the committed pins, so a pass on a platform means that platform produces the pinned bits; the suite passed on x86-64 and, built for `wasm32-wasip1`, under Node's WASI. It has not run on ARM64, and not under wasmtime (the runner CI uses): neither was available where the leaf was built and reviewed. Both are jobs of the pull request's CI (`fid-construct` is in `ci/wasm32-crates.txt`; the macOS job, whose runner is ARM64 [unverified]) and must pass before the leaf merges as built; this note should then say what ran. `built_pr` is not set because no pull request exists yet. `evaluate` took about 0.1 microseconds (release, x86-64, informal) [unverified as a benchmark].

## Children

_Leaf: none._
