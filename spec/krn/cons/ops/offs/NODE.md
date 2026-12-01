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
updated: 2026-12-01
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

- Build notes (2026-12-01, `fid_construct::ops_offs`), for review:
  - **Offset sense.** A positive distance moves along the kernel's canonical direction (`fid_fit::contract::normalize_direction`: unit length, first non-zero component positive), so the sign of a supplied normal or direction never changes the result, and its length only through the rounding of the normalisation. The Design's "renormalised with `fid_num::f::sqrt`" is met through that one rule (its norm is `fid_num::red::norm2`), not through a second local square root. A caller who means "into the material" chooses the sign of the distance; a side selector would belong to `KRN.CONS.OPS.TABLE`.
  - **REQ-001, "unchanged".** Orientation and sizes of the result are bit-identical to `FittedFeature::canonical` of the input, because the contract canonicalises every result once. That normalisation is not idempotent (a second pass changes the bits of 219 of the fixture's 1 000 plane normals), so the direction of an already canonical element can change in its last bit. This is a `KRN.LSQ.TRAIT` property and is not changed here.
  - **REQ-003, deviation.** `contract::run` refuses a zero or sub-`2^-1022` direction when it binds the inputs, as `InvalidFeature{index, code: invalid_direction}`, before any variant runs; an undefined element has no geometry to supply; a direction element that is neither a 3D line nor a plane is `WrongInputKind`. The variants do map a direction norm below that floor to `IllConditioned` (`Measure::Ratio` stands for the spec's `direction_norm`; the threshold `2^-1022` is a limit of the feature model, so it is not a `ConstructParams` field), but only a unit test can reach that path. Suggested wording: "... then the construction shall return a typed error and no element".
  - **Contract change.** `UndefinedReason::NonPositiveRadius` (`non_positive_radius`) is an additive variant of the `KRN.CONS.DECL` error type; the pinned code list in `crates/fid-construct/tests/contract.rs` is extended by it.
  - **Scope choices.** Lines and circles are the 3D features (`line3`, `circle3`), as in `KRN.CONS.OPS.MID`. A line offset along a direction parallel to itself is returned (only its reference point moves). No variant reads the general thresholds. `distance` is a required `length` parameter in SI metres (absent or of another kind: the contract's `MissingParam`, an error the Design does not list); the authored value is converted once by whoever builds the parameters. No spec cards and no command rows are added here.
  - **Evidence.** `fixtures/cons/offs-v1` holds, beside the closed-form references (exact rational arithmetic), bit pins of the pinned operation sequence and a digest over every harness outcome per variant. The worst deviation of a pin from its closed form is 2.4e-16 relative, so AC-1's 1e-12 holds with a wide margin. AC-4 rests on those pins being asserted on every platform CI runs; at build time the suite ran on x86-64 and, built for wasm32-wasip1, under Node's WASI (not under wasmtime, and not on ARM64). `evaluate` took about 0.1 microseconds (release, x86-64, informal) [unverified as a benchmark].

## Children

_Leaf: none._
