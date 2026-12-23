---
id: SCAN.CMP.LABEL
title: Deviation labels
level: 3
parent: SCAN.CMP
kind: feature
status: leaf
phase: P1b
size: S
owners: []
claimed_by:
satisfies: [REQ-SCAN.CMP-010]
covers: [GOM.SRF.03, PW.CMP.06]
depends_on: [SCAN.CMP.DEV, SCAN.CMP.CPT, SCAN.CMP.EXTR]
side_effect: W2
determinism: D0
cli: [fid compare point-add-label, fid compare point-add-labels-extremes]
mcp: [compare_point_add_label, compare_point_add_labels_extremes]
journal: [compare.point_add_label@1, compare.point_add_labels_extremes@1]
updated: 2026-11-16
---

# SCAN.CMP.LABEL: Deviation labels

## Purpose

Deviation labels (annotations) show the value of a deviation field or a comparison point at a location, without tolerances or decisions of their own. This node owns the label as a data element: where it reads, what source it reads, and the kernel value it shows. VIZ.OVERLAY draws it. Labels are derived read-only and update when their source recomputes.

## Scope

**In:**
- Label element: anchor position, source (deviation field or comparison point), snap distance, the value read, and the source digest it was read from
- Manual placement at a position
- Automatic placement at the extremes found by `SCAN.CMP.EXTR`
- Recompute when the source field or comparison point changes, through the CORE dependency graph

**Out** (and which node owns it instead):
- Drawing, leader lines and label layout (owned by `VIZ.OVERLAY`)
- Tolerances and decisions (owned by `SCAN.CMP.CPT` and `UNC`)
- Finding extremes (owned by `SCAN.CMP.EXTR`)

## Requirements

- **REQ-SCAN.CMP.LABEL-001** When `compare.point_add_label@1` runs with a deviation field and a position, the system shall create a label element whose value is the field value at the nearest field point within the snap distance, or status `NO_MATCH` when none is within it.
- **REQ-SCAN.CMP.LABEL-002** When a label's source is a comparison point, the label's value shall equal that comparison point's latest evaluated value bit for bit.
- **REQ-SCAN.CMP.LABEL-003** A label shall record the source element ID and digest it was read from and shall never hold a value that was not read from that source.
- **REQ-SCAN.CMP.LABEL-004** When the source recomputes, the label shall be recomputed by the dependency graph and shall show the new value and digest.
- **REQ-SCAN.CMP.LABEL-005** When `compare.point_add_labels_extremes@1` runs on an extremes element, the system shall create one label per reported extreme, anchored at its position.
- **REQ-SCAN.CMP.LABEL-006** Label evaluation shall be determinism class D0, with nearest-point ties broken by lowest point index.
- **REQ-SCAN.CMP.LABEL-007** When a label holds a value read from a field, the label shall be anchored at the field point that the value was read from and shall record the position that was asked for and its distance from that point.
- **REQ-SCAN.CMP.LABEL-008** A label that an earlier version recorded shall be read as it was recorded; what it did not record then (the typed place and its distance, before 2026-12-22) is not made up. It shall never make other results of the project unreadable.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/scan/field_ramp` and a position at the ramp point with value +0.25 mm, when `fid compare point-add-label --field f --at x,y,z --snap 0.0005 --json` runs, then the label value is exactly the field value at that point and the label records the field digest.
- **AC-2** Given a position 5 mm from any field point with snap 0.5 mm, the label status is `NO_MATCH` and it holds no value.
- **AC-3** Given a label on a field from `compare.surface_cad@1`, when the actual mesh is replaced and the project recomputes, then the label shows the new field's value and digest.
- **AC-4** Given an extremes element with 3 + 3 extremes, `fid compare point-add-labels-extremes` creates 6 labels at the extreme positions with their values.
- **AC-6** Given a position 0.2 mm from a field point and snap 0.5 mm, the label's anchor equals the field point bit for bit and the label records the position asked for and the distance.
- **AC-5** (replay) Exact replay of AC-1 and AC-4 yields `IDENTICAL`.
- **AC-7** Given the projects that earlier shared versions wrote (`fixtures/projects/older`), every result of a scan command can be read, a report shows the comparison, and new labels and searches work (`crates/fid-compose/tests/older_projects.rs`).
- **AC-8** Given one of these projects, each of its scan commands run once and twice more exactly as recorded gives the same elements with the digests that are recorded, and every result stays readable, also after undo and redo; so does a project in which every command was recorded twice, and one that holds a comparison and a label both in their older and in their present form (`crates/fid-compose/tests/older_projects.rs`).

## Design

- **Registry commands** (W2, D0): `compare.point_add_label@1` (`source` field or comparison point, `at?` [x,y,z] m for fields, `snap` m default 0.001, `name?`); `compare.point_add_labels_extremes@1` (`extremes` element). Removal and editing of labels use the generic CORE element commands.
- **Data:** `DeviationLabel { anchor, source: ElementRef, source_digest, value: Option<f64>, status }`, registered in CORE.DEP with the source as input.
- **Algorithm:** GEO.INDEX k=1 query within snap; value copied, never interpolated.
- **Errors:** `scan.cmp.field_not_found`, `scan.cmp.invalid_parameter`.
- **Determinism:** D0.
- **Crate:** `fid-scan-cmp`.

## Test fixtures

- `fixtures/scan/field_ramp` (shared with SCAN.CMP.BAND); `fixtures/scan/cpt_box_offset` (shared with SCAN.CMP.CPT) for the recompute test.

## Build prompt

> In the Rust crate `fid-scan-cmp`, implement two W2, D0 registry commands. `compare.point_add_label@1` (CLI `fid compare point-add-label`, MCP `compare_point_add_label`): create a `DeviationLabel` element reading a deviation field at the nearest field point within a snap distance (GEO.INDEX k=1, ties lowest index; value copied exactly, never interpolated; NO_MATCH if none), or reading a comparison point's latest value; record source ID and digest; register the source as a CORE dependency so the label recomputes. `compare.point_add_labels_extremes@1` (CLI `fid compare point-add-labels-extremes`, MCP `compare_point_add_labels_extremes`): one label per extreme in an extremes element. Labels hold no tolerance or decision. Drawing is the viewer's job.
>
> Constraints: CPU only, KNP-1, no panic/unwrap/unsafe. Tests: exact value read, NO_MATCH outside snap, recompute after source change, extremes labelling, exact replay IDENTICAL.

## Open questions

- VIZ.OVERLAY also lists `view.add_label`; proposed boundary: VIZ's label command places and styles the visual label for any element, and for deviation labels it references this element rather than reading values itself. Confirm when VIZ.OVERLAY is expanded.
- As built: a label holds its anchor with the frame, the value in metres, `quantity` (`deviation` or `thickness`), the source with its digest, `edge_limited`, and what must be shown with the value, such as that points were left out. A drawing or a report reads it with `Project::label` and `Project::labels` (`fid-scan-cmd`, type `Label`) and never from a field. For a comparison point `Label::judged` gives the limits, whether the value lies within them, what was measured around the place and what speaks against the value (`Told`, whose words must be shown with the comparison, SCAN.CMP.CPT REQ-023), the digest of the result record, the class of the uncertainty and whether the reading of the rules is provisional. The label element holds none of these: they are read from the result that its value came from. When the source is gone or has another digest, `Label::stale` is true and there is no decision; a drawing shows both `stale` and the note with the value. Creating and reopening over the project bus is tested in `crates/fid-compose/tests/scan_cad.rs`.
- As built: the result of `compare.point_add_labels_extremes@1` lists place and value of each label in `placed`, in the order of the outputs.
- Partly built (2026-12-22, `fid-scan-cmd` module `label`): labels on fields and extremes, AC-1 to AC-5. REQ-002 (a label on a comparison point) is tested in `fid-scan-cpt`, whose commands are not composed yet, and a recompute (AC-3) runs only in the library, so the leaf is not marked built.

## Children

_Leaf: none._
