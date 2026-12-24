---
id: TRUST.REPLAY.VALUE
title: The kernel call behind a value of a project
level: 3
parent: TRUST.REPLAY
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-TRUST.REPLAY-001, REQ-TRUST.REPLAY-005]
covers: []
depends_on: [TRUST.REPLAY.SELECT, TRUST.REPLAY.SANDBOX]
uses_artifacts: [KRN.LSQ.CMD, GEO.TYPES.GIVEN, KRN.MAN.KCI]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# TRUST.REPLAY.VALUE: The kernel call behind a value of a project

## Purpose

A project keeps a fitted feature as a value in the event that made it. This module reads from the journal in a package what the kernel was asked, asks it again, and says whether the value is what the kernel calculates from these points. The package says only where a value is, never what was calculated (D-127).

## Scope

**In:**
- `results/values.json`: which values of the project the package is about
- The two events `PointSetCreated` and `FeatureFitted`, from entries whose events fulfil the commitment in the header
- The translation to the kernel's inputs `points@1` and `fit-params@1`
- The comparison of the kernel's output with the value
- Whether the project has another value for the element since, as far as the segment reaches

**Out:**
- Choosing values and writing the package (`TRUST.PKG.CONTENT.SELECT`, `TRUST.PKG.EXPORT`)
- Finding and running the kernel (`TRUST.REPLAY.KART`, `TRUST.REPLAY.SANDBOX`)
- What a ResultRecord says from such values, and the report (`TRUST.REPLAY.RUN`)
- The chain, its checkpoints and signatures (`TRUST.CHAIN`)

## Requirements

- **REQ-TRUST.REPLAY.VALUE-001** For each row of `results/values.json` the module shall say exactly one of: the value was calculated again and is the same, it is another one, the package contradicts itself about it, or it cannot be calculated again and why.
- **REQ-TRUST.REPLAY.VALUE-002** The module shall take the algorithm, the parameters, the seed and the points only from events that fulfil `events_commit` of their entry.
- **REQ-TRUST.REPLAY.VALUE-003** A value shall count as the same only when the SHA-256 of the kernel's output is its `output_digest` and each number of its feature, residuals, statistics, diagnostics and certificate has the bits of the kernel's.
- **REQ-TRUST.REPLAY.VALUE-004** If the row, the event, the point set and the value do not agree with each other, then the module shall say that the package contradicts itself, name what does not agree, and not call the kernel.
- **REQ-TRUST.REPLAY.VALUE-005** If a later event of the segment gives the element another digest in that stage, by setting its slot, by making it again or by opening the stage of a run with it, then the module shall say that the project has another value since, and name the entry.
- **REQ-TRUST.REPLAY.VALUE-006** The module shall give with each answer the last entry up to which it looked for a later value.
- **REQ-TRUST.REPLAY.VALUE-007** If a value has a member or a parameter that this module does not know, or that the kernel does not take in one call, then the module shall not call the kernel and shall say so.
- **REQ-TRUST.REPLAY.VALUE-008** The module shall name each member of the value that the kernel's output does not have, and so was not calculated again.
- **REQ-TRUST.REPLAY.VALUE-011** If the events of an entry after the value are not in the package or are not those of its commitment, then the module shall not call the value the same, and shall name that entry and which of the two it is.
- **REQ-TRUST.REPLAY.VALUE-010** The module shall pass to the kernel the digest of the kernel that the entry names, and shall give with each answer the element's name as the project has it, marked as not checked.
- **REQ-TRUST.REPLAY.VALUE-009** If the rows, an entry or an event have not the published form, then the module shall refuse the package as `pkg.malformed` and judge no value.

## Acceptance criteria

- **AC-1** Given a journal that the application wrote for `geo.create_point_set` and `fit.ls_cylinder`, when the value is calculated again with the native kernel, then it is the same; the same holds for each fit of the kernel's table that a command offers, with and without its constraints.
- **AC-2** Given the bytes that `fid_kernel` writes for the same points and parameters, then the module's `points@1` and `fit-params@1` are equal to them, byte for byte, also for `-0.0`, the smallest and the largest numbers.
- **AC-3** (adversary) Given one changed number in the feature, in a residual or in a parameter, with every digest and commitment made anew, then the value is another one, and the first member that differs is named.
- **AC-4** (adversary) Given a row that names another element, stage, entry or digest than the event, or a value that names another point set or a point set of a later entry, then the package contradicts itself, and no kernel is called.
- **AC-5** (adversary) Given an event whose payload was changed without a new commitment, then it cannot be calculated again, and no kernel is called.
- **AC-6** Given a later entry that sets the slot to another digest, then the project has another value since; given one that renames the element, then the value stays the same. The same for an event that makes the element again, for one that opens a stage with it, and for a second event in the entry of the value.
- **AC-9** (adversary) Given a later value whose payload was taken out of its entry, or whose salt was changed, with the headers as they were, then the value cannot be calculated again, and the entry is named.
- **AC-7** Given a value with an outlier policy, an axis bound, options of an outline or a trust region, then it cannot be calculated again because it comes from more than one call of the kernel. Given an unknown member, then because the value was written by a newer version.
- **AC-8** Given a refusal or an error of the kernel for a value that the project has, then the value cannot be calculated again and the kernel's reason is named.

## Design

- **`results/values.json`:** canonical JSON, a list of rows `{"digest", "element", "entry", "stage"}`: the digest of the value, the UUID of the element, the hash of the entry and the UUID of the stage. Sorted by element, stage and entry, no row twice, at most 100,000.
- **Kernel:** a trait with one method that takes the algorithm ID, the parameters, the seed and one input and gives the output or a reason. TRUST.REPLAY.RUN implements it with the sandbox, a test with the native kernel.
- **Parameters:** `constraints.direction`, `.radius` and `.plane {normal, point}` become `fixed_axis_direction`, `fixed_radius` and `projection_plane {n, p}`; numbers become bit patterns and `max_iter` a decimal text; `method` is left out, as the algorithm ID has it.
- **Seed:** the value's; null means that the call has none.
- **Errors:** `pkg.malformed`, `pkg.limit`.
- **Determinism:** D0.
- **Performance budget:** one value of 10,000 points without the kernel in under 100 ms [unverified until measured].
- **Crate:** `fid-vreplay`, module `value`. It links no KRN or CORE crate; the tests do.

## Test fixtures

- Journals written by the application's own handlers in the tests, and changed there.

## Build prompt

> In crate `fid-vreplay`, add module `value`. Read `results/values.json` and `journal/segment.jsonl` of a package. For each row find the entry, check its events against `events_commit` (SHA-256 of the 16-byte salt and the canonical events), take the `FeatureFitted` event of that element and stage, the earlier `PointSetCreated` event of the element in `input`, and build the kernel's inputs `points@1` and `fit-params@1` from them. Ask the injected kernel, compare the SHA-256 of its output with `output_digest` and every number with the value by its bits. Look for a later `ElementSlotSet` of the same element and stage. Refuse to guess: an unknown member means a newer version. Tests: AC-1 to AC-8, with the real handlers and the native kernel as dev-dependencies. Constraints: CONSTITUTION §8, no KRN or CORE crate in the library's links, bounded input, no std HashMap.

## Open questions

- **AC-1 and AC-7 contradict each other for the inscribed fits.** Since KRN.MAN.ASM has `fit-settings@1`, the 12 inscribed and tangential fits are calls of the kernel. AC-1 asks for each fit of the kernel's table that a command offers, AC-7 says that a value with a trust region comes from more than one call. The module does not translate `fit-settings@1`, so it says of these values that this version cannot calculate them again (the code stays `MORE_THAN_A_CALL`), and the test `ac1_every_value_is_calculated_again` fails. Proposed: the module translates `fit-settings@1` too, compared with the bytes of `fid_kernel` as in AC-2, and AC-7 loses the trust region. Someone who did not write it reads it.
- **Undo and branches.** A value that was undone stands in the segment without a later `ElementSlotSet`. The application keeps heads per branch as moves of the head. Until the module follows these, it looks at the entries of the stream in their order, and the report has to say so.
- **Points from meshes and scans** are blobs in `points/`, not events. They come second.
- **Frame of the points.** The value's coordinates are in the frame that the point set names, which is always the world frame today. The module does not judge it.

## Children

_Leaf: none._
