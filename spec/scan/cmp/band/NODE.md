---
id: SCAN.CMP.BAND
title: Tolerance bands and kernel colour binning
level: 3
parent: SCAN.CMP
kind: feature
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
built_in: [fid-scan-cmp, fid-scan-cmd]
built_pr: 931
satisfies: [REQ-SCAN.CMP-007]
covers: [GOM.SRF.10]
depends_on: [SCAN.CMP.DEV]
side_effect: W2
determinism: D0
cli: [fid compare surface-bin, fid compare set-limits, fid compare remove-limits, fid compare show-limits]
mcp: [compare_surface_bin, compare_set_limits, compare_remove_limits, compare_show_limits]
journal: [compare.surface_bin@1, compare.set_limits@1, compare.remove_limits@1, compare.show_limits@1]
updated: 2026-12-23
---

# SCAN.CMP.BAND: Tolerance bands and kernel colour binning

## Purpose

Assigns every value of a deviation field (or thickness field) to a band from a stated band set and returns per-band counts and area fractions. This is the kernel side of every colour map and tolerance-banded legend: VIZ.OVERLAY draws the bin index this node returns and never computes a bin itself, so what the user sees equals what the kernel decided.

## Scope

**In:**
- `BandSet` type: ordered band boundaries in metres, boundary inclusion rule, below-range and above-range bins, tolerance markers
- Per-value bin index for every `VALID` value; a fixed bin for `NO_MATCH` and `EXCLUDED`
- Per-band count and area fraction (mesh: vertex area weights; cloud: point-count weights)
- Canonical bin output keyed by field digest and band-set digest
- Optional restriction to a selection

**Out** (and which node owns it instead):
- ColorMapSpec, palettes, legend layout and drawing (owned by `VIZ.OVERLAY`)
- Producing the field (owned by `SCAN.CMP.DEV`, `SCAN.CMP.ACT`, `SCAN.THK`)
- Conformance decisions (owned by `UNC`; bands are display and summary, not decisions)

## Requirements

- **REQ-SCAN.CMP.BAND-001** When `compare.surface_bin@1` runs with a field and a band set of boundaries b₀ < b₁ < … < bₙ in metres, the system shall assign each `VALID` value v to bin i where bᵢ₋₁ < v ≤ bᵢ, to the below-range bin when v ≤ b₀, and to the above-range bin when v > bₙ.
- **REQ-SCAN.CMP.BAND-002** Values with status `NO_MATCH` or `EXCLUDED` shall be assigned to a dedicated no-data bin and shall be excluded from the area-fraction denominator.
- **REQ-SCAN.CMP.BAND-003** The result shall report, per bin, the count and the weighted fraction, where a mesh vertex weight is one third of the total area of its incident triangles and a cloud point weight is 1, and the fractions of all data bins shall sum to 1 within 1e-12.
- **REQ-SCAN.CMP.BAND-004** If band boundaries are not strictly increasing or contain a non-finite value, then the command shall fail with a typed error.
- **REQ-SCAN.CMP.BAND-005** The bin array and summary shall be determinism class D0, and their canonical serialisation shall be byte-identical for the same field digest and band-set digest.
- **REQ-SCAN.CMP.BAND-006** Binning a 10⁸-value field shall complete within 5 s on reference hardware [unverified].
- **REQ-SCAN.CMP.BAND-007** When `compare.set_limits@1` runs with a comparison and a lower limit, an upper limit or both, each with its unit, the system shall keep them with the comparison in place of earlier ones, and shall say which earlier limit is gone.
- **REQ-SCAN.CMP.BAND-008** The answer of `compare.set_limits@1` and `compare.show_limits@1` shall give the limits and the number of compared points above, below, outside and within them and without a deviation, and of these how many had no answer; a value on a limit is within, and a point without a deviation never is.
- **REQ-SCAN.CMP.BAND-009** Where `compare.surface_cad@1` or `compare.surface_actual@1` is given limits, the system shall record the same comparison as without them and the limits beside it in one journal entry, so that one undo takes both back.
- **REQ-SCAN.CMP.BAND-010** If no limit is given, or the lower one is above the upper one, then the command shall be refused before anything is measured.
- **REQ-SCAN.CMP.BAND-011** The sentences about limits shall speak of points and shall not judge the part (D-130); where fewer than half of the compared points have a deviation they shall say that first.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/scan/field_ramp` (a field of 10 001 values from −0.5 mm to +0.5 mm in 0.1 µm steps on a cloud), when `fid compare surface-bin --field f --bands -0.0003,-0.0001,0.0001,0.0003 --json` runs, then each boundary value falls in the lower bin (for example −0.0001 m goes to the bin ending at −0.0001), and counts equal the analytic counts exactly.
- **AC-2** Given fixture `fixtures/scan/field_mesh_two_area` (a mesh where half the area has +0.2 mm and half −0.2 mm, but with 3× the vertices on one half), when binning with bands at 0, then each data bin's weighted fraction is 0.5 ± 1e-12 while counts differ.
- **AC-3** Given a field with 100 `NO_MATCH` values, they appear in the no-data bin and data fractions still sum to 1.
- **AC-4** Given bands `0.1,0.1`, the command fails with `scan.cmp.bad_band_set`.
- **AC-5** Given the same field and band set run twice on different thread counts, the canonical outputs are byte-identical, and VIZ.OVERLAY's legend test can compare against them (REQ-VIZ.OVERLAY-002).
- **AC-6** Given eleven points of known height over a flat nominal, as drawn and turned, of which three are out of reach, the counts for −0.12 to +0.12 mm are 2 above, 1 below, 5 within and 3 without a deviation, and the element and its digest are the same with and without the limits (`crates/fid-scan-cmd/tests/limits.rs`).
- **AC-7** Given a comparison made with limits over the bus, one undo takes both back, one redo brings both, the limits stay when the comparison is run again and when the project is opened again (`crates/fid-compose/tests/scan_cad.rs`).
- **AC-8** Given a project of `468a48c95`, `--lower -0.1mm` and `--lower "-0.1 mm"` set the same limits, a bare number is refused, and the report names the limits and the points outside (`crates/fid-compose/tests/older_projects.rs`).
- **AC-9** Given a program whose step compares and whose next steps set, remove and set limits, a run sets them on its own comparison (`crates/fid-compose/tests/programs.rs`).

## Design

- **Registry command:** `compare.surface_bin@1`, R1 (pure compute, scratch result, cached by (field digest, band-set digest)), D0. Parameters: `field` (any field element with values and statuses: deviation or thickness), `bands` (`BandSet`), `selection?`. Result: `{ bins: compact u8/u16 array, summary: [ { bin, lower, upper, count, fraction } ], no_data_count, band_set_digest }`.
- **Limits:** `compare.set_limits@1` and `compare.remove_limits@1`, W2, D0; `compare.show_limits@1`, R1. Kept by the ID of the comparison; the counts are made from the stored values whenever they are asked for, by `scan.cmp_limits.count@1.0.0`. The texts are in millimetres, because a project has no unit of its own.
- **Data:** `BandSet { boundaries: [f64], tolerance_lower?, tolerance_upper? }` with canonical digest; VIZ.OVERLAY maps its ColorMapSpec onto a `BandSet` and requests re-binning through this command.
- **Algorithm:** binary search per value over the boundaries; weights accumulated in fixed index order with pairwise summation (KNP-1).
- **Errors:** `scan.cmp.bad_band_set`, `scan.cmp.field_not_found`, `geo.selection.stale`.
- **Determinism:** D0.
- **Performance budget:** REQ-006 [unverified].
- **Crate:** `fid-scan-cmp`.

## Test fixtures

- `fixtures/scan/field_ramp`, `fixtures/scan/field_mesh_two_area`: generated, CC-BY-4.0.

## Build prompt

> In the Rust crate `fid-scan-cmp`, implement the R1, D0 registry command `compare.surface_bin@1` (CLI `fid compare surface-bin --field <h> --bands b0,b1,... [--selection <h>] [--json]`, MCP `compare_surface_bin`). Define `BandSet` (strictly increasing finite boundaries in metres, optional tolerance markers, canonical digest). For each VALID value v assign bin i with b(i−1) < v ≤ b(i); below-range when v ≤ b0; above-range when v > bn; NO_MATCH and EXCLUDED go to a no-data bin excluded from fractions. Report per-bin count and weighted fraction (mesh vertex weight = one third of incident triangle area; cloud point weight = 1); data-bin fractions sum to 1 within 1e-12. Fail with `scan.cmp.bad_band_set` on non-increasing or non-finite boundaries. Works on any field element with values and statuses (deviation and thickness).
>
> Constraints: CPU only, KNP-1 (pairwise fixed-order summation, total-order comparisons, no FMA, no std HashMap/HashSet), no panic/unwrap/unsafe, canonical (RFC 8785) serialisation of the summary. The viewer must use these bins verbatim, so outputs must be byte-stable. Tests: ramp boundary semantics, area-weighted fractions, no-data handling, bad band set, cross-thread byte equality.

## Open questions

- VIZ.OVERLAY owns ColorMapSpec; this node assumes the mapping ColorMapSpec → `BandSet` lives in VIZ and that VIZ requests binning through this command (VIZ.OVERLAY open question on who owns kernel-side binning is answered here: SCAN for fields).
- As built: `summary_only` (default true) leaves `bins` out of the result: people and reports need only the shares, and a real scan has millions of points. `summary_only` false adds `bins` for a field of up to 1 000 000 points and is refused with `scan.cmp.too_many_points` above, because a result on the bus holds about a million values. The viewer gets the bins of any field through the typed call and not as a result document. The summary is the same with and without them.
- GD&T zone colouring at characteristic level stays with GDT.
- Open (2026-12-23): the limits (REQ-007 to 011) are built and tested on `claude/mm-scan` (43dca1a91), read by nobody yet, and not in a shared version. Where elements are deleted at their place in the history (39c5442c1), `Project::forget` has to drop their limits too; that line and its test are in 3f815bff2.
- Open: a replay does not run the commands of the domain compare yet, so IDENTICAL is not shown for a comparison with limits. The colour map does not take the limits, and the first page does not name the points outside.
- Open: a warning when scan and nominal differ in size by about 25.4 or 1000 is not built. It must say "may", and nothing for a small scan that fits.

## Children

_Leaf: none._
