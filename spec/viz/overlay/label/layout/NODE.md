---
id: VIZ.OVERLAY.LABEL.LAYOUT
title: Deterministic automatic label layout
level: 4
parent: VIZ.OVERLAY.LABEL
kind: feature
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
satisfies: [REQ-VIZ.OVERLAY.LABEL-002, REQ-VIZ.OVERLAY.LABEL-003, REQ-VIZ.OVERLAY.LABEL-004, REQ-VIZ.OVERLAY.LABEL-005, REQ-VIZ.OVERLAY.LABEL-006]
covers: []
depends_on: [VIZ.OVERLAY.LABEL.MODEL, VIZ.OVERLAY.LABEL.DRAW, VIZ.VIEW.STATE]
uses_artifacts: []
side_effect: W2
determinism: D0
cli: [fid view layout-labels]
mcp: [view_layout_labels]
journal: [view.layout_labels@1]
updated: 2026-11-17
---

# VIZ.OVERLAY.LABEL.LAYOUT: Deterministic automatic label layout

## Purpose

`view.layout_labels@1` places every unpinned label of a LabelSet for one view and viewport size so that no two label boxes overlap and no box leaves the viewport. Labels are placed greedily in priority order (NONCONFORMS, then INDETERMINATE, NOT_DECIDABLE, CONFORMS, then labels without a decision; ties by label ID), each at the first free candidate position around its projected anchor. Pinned labels are obstacles and never move. The result is stored as placements in the LabelSet, each with the digest of what it was made for, so the same layout restores with the view and never appears in another one.

## Scope

**In:** `view.layout_labels@1` (W2); anchor projection with the view's f64 camera; candidate generation (8 directions at 4 radii); collision test on a uniform grid; priority order; labels that cannot be placed are marked `hidden` (listed in the result) rather than overlapped; placements written to the LabelSet.
**Out:** box sizes (`VIZ.OVERLAY.LABEL.DRAW`); label commands and pinning (`VIZ.OVERLAY.LABEL.MODEL`); camera (`VIZ.VIEW.STATE`).

## Requirements

- **REQ-VIZ.OVERLAY.LABEL.LAYOUT-001** For a view with up to 500 labels, `view.layout_labels@1` shall produce placements in which no two visible label boxes overlap and every visible box lies inside the viewport, within 200 ms on the reference profile [unverified].
- **REQ-VIZ.OVERLAY.LABEL.LAYOUT-002** Labels shall be placed in the order NONCONFORMS, INDETERMINATE, NOT_DECIDABLE, CONFORMS, no decision, ties broken by label ID, so a higher-priority label is never hidden while a lower-priority label is shown in a position it could have used.
- **REQ-VIZ.OVERLAY.LABEL.LAYOUT-003** Pinned placements shall be kept unchanged and treated as obstacles.
- **REQ-VIZ.OVERLAY.LABEL.LAYOUT-004** Running the command twice on the same LabelSet, view state and viewport size shall produce identical placements and the same LabelSet digest.
- **REQ-VIZ.OVERLAY.LABEL.LAYOUT-005** The command shall journal one entry with the view key, viewport size and the new LabelSet digest.
- **REQ-VIZ.OVERLAY.LABEL.LAYOUT-006** Every placement shall be stored with the digest of what it was made for: the camera, the size of the picture and the room that text takes in it, and for a placement of the layout also the labels, their box sizes and the places that a person chose. Where any of that differs, a picture shall not use the placement. A label that is pinned where a layout put it keeps that place for that picture.
- **REQ-VIZ.OVERLAY.LABEL.LAYOUT-007** Labels of the comparison that the LabelSet does not have yet shall be added to it by the same entry.
- **REQ-VIZ.OVERLAY.LABEL.LAYOUT-009** A label that is pinned as a whole and has no place in a view shall get its first one there from the layout. The result shall name the labels that keep a place for another camera or size.
- **REQ-VIZ.OVERLAY.LABEL.LAYOUT-008** Where a person placed labels under the key of a view for another camera or size than that of the picture, the answer of a picture command shall say how many.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/viz/labels/dense500` (500 labels on one part, mixed decisions, 1920x1080), when `fid view layout-labels --view main --json` runs, then no two visible boxes overlap, all lie in the viewport, and the timing is reported (nightly; informative until measured).
- **AC-2** Given the AC-1 result, then every hidden label has priority lower than or equal to every shown label competing for its candidates (checker in the test).
- **AC-3** Given three pinned labels, then their placements are unchanged after layout.
- **AC-4** Given two runs, then placements and digests are byte-identical; (replay) exact replay is `IDENTICAL`; and the digest of the places of `dense500` is the same on every platform.
- **AC-5** Given a comparison with labels and one that a person moved in a picture of 640 by 480, then every later layout leaves it there and places the others around it, a picture of that size shows it there and its manifest says that a person placed it, and a layout or a picture of another size or view does not use the place; and given one that was pinned where the layout put it, then it stays there and no other label moves.

## Design

- **Registry command(s):** `view.layout_labels@1`, W2, D0; params `{ field: ElementRef, view: ViewKey, width, height, set?: LabelSetId }`; result `{ set, label_set_digest, added: [LabelId], placed, moved, elsewhere: [LabelId], hidden: [LabelId] }`. The view is a viewport, a saved view or `fit:<standard view>`, as for `capture.take_screenshot@1`, and the places are those that a screenshot gives.
- **Algorithm:** project anchors (f64, fixed operation order, no FMA); sort by (priority, ID); for each label try candidates in fixed order, testing against occupied cells of a grid with cell size = median box height; record placement in view-relative units.
- **Errors:** `UnknownView`, `UnknownSet`.
- **Determinism:** D0.
- **Performance budget:** REQ-001 [unverified].
- **Crate:** `fid-overlay` (module `label::layout`).

## Test fixtures

`fixtures/viz/labels/dense500`: generated by a seeded script (seed 5); CC-BY-4.0.

## Build prompt

> In crate `fid-overlay`, add module `label::layout` with `view.layout_labels@1` (W2; CLI `fid view layout-labels`, MCP `view_layout_labels`). Project label anchors with the view's f64 camera (fixed operation order), size boxes with `label::draw::measure`, sort by priority (NONCONFORMS, INDETERMINATE, NOT_DECIDABLE, CONFORMS, none) then label ID, place each unpinned label at the first free candidate (8 directions × 4 radii) using a uniform grid, keep pinned labels fixed as obstacles, hide labels with no free candidate, write placements to the LabelSet and journal its digest. Deterministic. Tests AC-1..AC-4. Rules: no panics or `unsafe`; deny unwrap/expect/panic/todo/unimplemented/unreachable.

## Open questions

- As built (2026-12-23), a project has one LabelSet. The command places the labels of one comparison (`SCAN.CMP.LABEL`), because no other source of labels is drawn yet, so AC-1 and AC-2 are shown on the fixture for the algorithm and not through the command line, and the exact replay of AC-4 is shown for the set and not for a journal. The leaf is not marked built.
- The camera of a `fit:` view leaves room for the widest label. When a label with a wider text is added, that camera changes, and a place that a person chose for it no longer counts. A saved view has a camera of its own and keeps it.

## Children

_Leaf: none._
