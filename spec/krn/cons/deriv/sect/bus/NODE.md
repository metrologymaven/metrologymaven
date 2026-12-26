---
id: KRN.CONS.DERIV.SECT.BUS
title: The section as a command of the project
level: 5
parent: KRN.CONS.DERIV.SECT
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-KRN.CONS.DERIV.SECT-005]
covers: []
depends_on: [KRN.CONS.DERIV.SECT.CMD, KRN.CONS.OPS.CMD]
uses_artifacts: []
side_effect: W2
determinism: D0
cli: [fid construct cut-section]
mcp: [construct_cut_section]
journal: [construct.cut_section@1]
updated: 2026-12-25
---

# KRN.CONS.DERIV.SECT.BUS: The section as a command of the project

## Purpose

Makes `construct.cut_section@1` a command that a project can run: it finds the mesh or the CAD body and the plane, calls the pure entry points of `KRN.CONS.DERIV.SECT.CMD`, and puts the section into the project with one journal event.

## Scope

**In:**
- Handler and definition of `construct.cut_section@1` in the engine crate `fid-construct-cmd`, with a dry run
- The section as an element of the project, of type `section.polyline`, and the check of its form when a project is opened
- Folding the event in `fid-compose`

**Out:**
- The curves, the `CommandRow`, the event payload and the spec cards (`KRN.CONS.DERIV.SECT.CMD`)
- Computing the section again when an input changes (`CORE.DEP`)
- Drawing the section (`VIZ`) and comparing a measured one with it (`SCAN.SECT.CUT`, `SCAN.SECT.WHISK`)

## Requirements

- **REQ-KRN.CONS.DERIV.SECT.BUS-001** When `construct.cut_section@1` is committed, the system shall journal exactly one `construct.cut_section@1` event with the algorithm ID, the input element IDs, the parameter digest and the output digest of the section.
- **REQ-KRN.CONS.DERIV.SECT.BUS-002** When the command is run dry or is refused, the system shall leave the document and the journal unchanged.
- **REQ-KRN.CONS.DERIV.SECT.BUS-003** If an input is not in the project, or is not a surface of the chosen variant followed by a plane, then the command shall be refused with an error that names the input.
- **REQ-KRN.CONS.DERIV.SECT.BUS-004** When a project with a section is opened, the system shall refuse the project if the stored section does not have the form that the command gives.

## Acceptance criteria

- **AC-1** Given a project with a mesh and a plane, when `fid construct cut-section --variant mesh` runs, then the stored section has the bytes and the digest of a direct call of `run_cut_mesh`, and the journal has one more event.
- **AC-2** Given the same project, when the command is run dry, then document and journal have the same digests as before.
- **AC-3** (error path) Given a plane that misses the mesh, two planes, or an element that does not exist, when the command runs, then it is refused with `plane_misses_surface` or with the name of the input, and the journal stays as it is.
- **AC-4** Given a project with a section, when it is closed and opened again, then the section is the same bit for bit; and given an event whose branch sizes do not add up to the number of its points, then the project is refused.

## Design

- **Registry command(s):** `construct.cut_section@1` (W2, dry-run R1, D0; CLI `fid construct cut-section`; MCP `construct_cut_section`; journal `construct.cut_section@1`). IDs, classes, parameters and result fields come from `fid_construct::deriv_sect::command_rows()`.
- **Pattern:** as `KRN.CONS.REL.CMD`: definition, handler and check of the form in the engine crate, with the same lookup of the inputs.
- **Errors:** those of `run_cut_cad` and `run_cut_mesh` with their codes, and the refusals of the lookup.
- **Determinism:** D0; the section is that of the kernel, stored as it was given.
- **Crate:** `fid-construct-cmd` (module `section`), with the fold in `fid-compose`.

## Test fixtures

`fixtures/cons/sect-cmd-v1` of `KRN.CONS.DERIV.SECT.CMD`; the projects are made in the tests.

## Build prompt

> In crate `fid-construct-cmd`, module `section`, add the handler and definition of `construct.cut_section@1` (W2, dry-run R1, D0; CLI `fid construct cut-section`, MCP `construct_cut_section`) after the pattern of `construct.relate_elements@1`: read the row from `fid_construct::deriv_sect::command_rows()`, find the surface and the plane in the project, fill in the defaults of the row before the parameters are hashed, call `run_cut_mesh` or `run_cut_cad`, store the section as an element of type `section.polyline`, and let the bus journal the one event. Register it in `fid-compose`, fold the event on open, and check the form of the stored section. No panics, no `unsafe`. Verify `cargo test -p fid-construct-cmd -p fid-compose`, clippy with `-D warnings`, `cargo fmt --check` and `python3 tools/scope.py check`. Acceptance: AC-1..AC-4 of spec node KRN.CONS.DERIV.SECT.BUS.

## Open questions

- Whether a project can hold a CAD body by the time this leaf is built is not known [unverified]. If it cannot, the variant `cad` is refused with an error that says so, and the leaf is not marked built.

## Children

_Leaf: none._
