---
id: IO.CAD.STEP.CMD
title: STEP import command, source blob and body commit
level: 4
parent: IO.CAD.STEP
kind: feature
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.CAD.STEP-001, REQ-IO.CAD.STEP-002]
covers: [GOM.IMP.05, PCD.CAD.01, PW.IMP.03, SA.CAD.01]
depends_on: [IO.CAD.WORKER.HOST, IO.CAD.WORKER.BIN, IO.REG.ENV, CORE.STO.CAS, GEO.CAD.TOPO, GEO.CAD.ASSY]
uses_artifacts: [IO.CORP.MANIF]
side_effect: W2
determinism: D1
cli: [fid import cad-step]
mcp: [import_cad_step]
journal: [import.cad_step@1]
updated: 2026-12-22
---

# IO.CAD.STEP.CMD: STEP import command

## Purpose

The user-facing `import.cad_step@1` command: it stores the original STEP bytes as a content-addressed blob, runs the STEP reader in the isolated CAD worker, rebuilds and validates the returned bodies, parts and instances in the document process, and commits them in one transaction with a `StepImportReport`. It also offers the entity-number map that `IO.CAD.PMI` uses to link PMI to faces.

## Scope

**In:**
- `import.cad_step@1` (W2) on the `IO.REG.ENV` format-command skeleton: `source`, `unit?`, `stage?`, `dry_run?`
- Storing the source bytes in CORE.STO.CAS and linking every created body to the blob's SHA-256
- Running `CadWorker::load_step`, rebuilding GEO bodies, parts and instances from validated records, deriving UUIDv5 IDs from (blob digest, entity number). Until the worker is there, the same reader runs inside the program under the conditions of [D-121](../../../../../decisions/D-121-step-reader-inside-the-program-first.md)
- How a body stands in the project (Design)
- An answer that a person understands without the format: name of the part, bodies, faces, extent and unit
- `StepImportReport`: schema, units, bodies, faces, edges, instances, approximations, skipped entities, omitted faces, validation defects, sandbox level
- `StepEntityMap` (entity number → created entity ID) kept with the import for PMI
- Registering the STEP format descriptor (signature `ISO-10303-21;`, extensions `.stp .step .p21`)

**Out:**
- Parsing and mapping (`IO.CAD.STEP.P21`, `.HDR`, `.GEOM`, `.BREP`, `.ASM`)
- PMI (`IO.CAD.PMI`), which reuses this command's library entry point
- Tessellation (GEO.CAD.TESS)

## Requirements

- **REQ-IO.CAD.STEP.CMD-001** When a STEP file is imported, the command shall store the original bytes as a content-addressed blob before reading and every created body shall reference that blob's SHA-256.
- **REQ-IO.CAD.STEP.CMD-002** The command shall run the STEP reader only through the isolated CAD worker, so a worker failure fails the import with `reader_crashed` or `limit_exceeded` and leaves the document unchanged.
- **REQ-IO.CAD.STEP.CMD-003** When the import succeeds, bodies, parts, instances and their frames shall be committed in one transaction producing one journal event, whose result digest covers the created entities and the report.
- **REQ-IO.CAD.STEP.CMD-004** Created topology entities shall keep their STEP entity numbers as imported IDs, and the ID of each body (the namespace of its derived IDs) shall be a UUIDv5 value derived from the blob digest and entity number, so that re-importing the same bytes yields the same IDs. The ID of the element that holds the body follows IO.REG.ENV.IMPORT (project, source digest, stage, position).
- **REQ-IO.CAD.STEP.CMD-005** The import report shall list schema, units, per-type counts, approximation errors per face, skipped entities, omitted faces and validation defects, each with its STEP entity number.
- **REQ-IO.CAD.STEP.CMD-006** The command shall keep a `StepEntityMap` for each import, readable by `IO.CAD.PMI`, mapping every imported STEP entity number to its created entity ID.
- **REQ-IO.CAD.STEP.CMD-007** The answer shall name the part as the file names it, the number of bodies and faces, the extent of all bodies in the length unit of the file, that unit, and what was left out, each with a count of zero when there is nothing.
- **REQ-IO.CAD.STEP.CMD-008** If the file places parts in an assembly and the placements are not applied, then the answer shall say so with the number of placements left out.
- **REQ-IO.CAD.STEP.CMD-009** If no body can be created, then the command shall fail with `no_bodies` and say what the file holds instead.
- **REQ-IO.CAD.STEP.CMD-010** The command shall store with each body every reason for which nothing can be compared with it, each with the number of its faces and the first of their entity numbers, and that there is none when there is none.
- **REQ-IO.CAD.STEP.CMD-011** If a body is stored with such a reason, or without word whether there is one, then every command that needs the shape of the body shall refuse it, whatever it does with the shape, and name the reason and the faces.

## Acceptance criteria

- **AC-1** Given `fixtures/io/cad/step/brep/cube_ap242.stp` in an approved import root, when `fid import cad-step --source <handle> --json` runs, then one body with 6 faces is created, it references the blob SHA-256 of the file, and one `import.cad_step@1` event is journaled.
- **AC-2** Given the same file imported into two fresh projects, then all created document IDs are equal.
- **AC-3** Given `fixtures/io/cad/step/asm/two_bolts.stp`, then 3 instances with frames are created and the report lists 3 instances and 2 part definitions.
- **AC-4** (error path) Given a worker test hook forcing a crash, then the command fails `reader_crashed`, the document is byte-identical to before, and nothing is journaled.
- **AC-5** (error path) Given `fixtures/io/cad/step/hdr/ap209.stp`, then the command fails `step_schema_unsupported` and nothing is journaled.
- **AC-6** Given `--dry-run`, then the report is returned and no blob is referenced from the document and nothing is journaled.
- **AC-7** Given every `accept` entry of `corpus/step.toml`, then the import succeeds and counts match the manifest; given every `reject` entry, the expected error code is returned.
- **AC-8** (replay) Given the journal of AC-1, when replayed exactly, then `IDENTICAL`.
- **AC-9** Given an imported body, then `geo.describe_body@1`, `geo.validate_body@1`, `geo.extract_nominal@1` and `compare.surface_cad@1` accept its element ID in the same session and after the project was closed and opened again; after `journal.undo` the body is gone.
- **AC-10** (error path) Given a file with curves and no body, then `no_bodies`; given a file cut off in the middle, then `truncated_file` or `malformed`; in both cases the project is byte-identical to before.
- **AC-11** Given a cancellation while the file is read, then the outcome is `cancelled` and nothing is journaled.
- **AC-12** Given one STEP file for each reason the import knows (a face missing, turned, unsure, with an undecided boundary, with a crease inside, without a closest point, replaced by a surface more than 2e-6 m off), when it is imported and the body is taken as the nominal of `compare.surface_cad@1`, a section, comparison points and an alignment, then each is refused with that reason and the entity number of the face, in the same session and after the project was opened again, and nothing is journaled.
- **AC-13** Given a body stored by a version that did not keep the reasons, then the same commands refuse it and say to import the file again.

## Design

- **Registry commands:** `import.cad_step@1` (W2; params `source: RootHandle`, `unit?: LengthUnit`, `stage?: StageId`, `dry_run?: bool`, `limits?: Limits` (lower only for agents and scripts); result `StepImportReport`). CLI `fid import cad-step`, MCP `import_cad_step`.
- **Library entries:** `import_step_bytes(blob, opts)` (used by `IO.CAD.PMI.CMD` and `IO.CAD.XLATE.BRIDGE`) and `rebuild_records(records)` (used by `IO.CAD.XLATE.DIRECT`), so every path shares one rebuild and validation.
- **Data structures:** `StepImportReport`; `StepEntityMap { blob: Sha256, map: BTreeMap<u64, EntityId> }` stored as a derived blob linked from the import's provenance.
- **How a body stands in the project:** one element of type `geo.cad_body` per body, named as in the file. Its slot holds `body_digest`, the SHA-256 of the canonical encoding v1. The encoding and the bytes of the file are objects of the project's store, and the event holds their addresses. At each head the geometry of the project (`fid_geo_cmd::geometry::bus::GeometryState`) has the `CadBodyRef` under the same element ID, in the world frame, in metres. A CAD body is nominal by its type: no command takes one as measured data.
- **Algorithm:** resolve handle → read bytes under limits → put blob → `CadWorker::load_step` → rebuild GEO bodies (re-validate topology on the host) → create parts and instances (GEO.CAD.ASSY) → stage → one bus transaction via the `IO.REG.ENV` skeleton.
- **Errors:** `reader_crashed`, `limit_exceeded`, `step_schema_unsupported`, `unit_required`, `malformed`, `cancelled`, plus envelope errors (`raw_path_forbidden`, `path_outside_root`, `stage_not_found`).
- **Determinism:** D1: entity creation is deterministic per platform; the worker's wall-time cap is the only `N` outcome.
- **Performance budget:** 50 MB STEP file imported in < 60 s on reference hardware [unverified until measured].
- **Crate:** `fid-io-cad`.

## Test fixtures

Fixtures from sibling leaves under `fixtures/io/cad/step/`; STEP corpus manifest `corpus/step.toml` (`IO.CORP.MANIF`), including CAx-IF and NIST MBE models where licences allow [unverified].

## Build prompt

> In crate `fid-io-cad`, implement `import.cad_step@1` (W2; CLI `fid import cad-step`; MCP `import_cad_step`) on the `fid-io-reg` format-command skeleton. Register the STEP descriptor (signature `ISO-10303-21;`, extensions `.stp .step .p21`). Read the source through the approved-root handle under limits; store the bytes in the CORE.STO content-addressed blob store; run `fid-cad-host` `CadWorker::load_step` (never parse STEP in-process); rebuild bodies with `fid-geo-cad`, re-validate, create parts and instances with frames (never bake placements); derive UUIDv5 IDs from (blob SHA-256, entity number) and keep entity numbers as imported IDs; return `StepImportReport` (schema, units, counts, approximation errors, skipped, omitted, defects, sandbox level); save a `StepEntityMap` blob linked from provenance for PMI; commit in one transaction (one journal event) or nothing. Errors: `reader_crashed`, `limit_exceeded`, `step_schema_unsupported`, `unit_required`, `malformed`, `cancelled`. CONSTITUTION §8: no panic, no unwrap; C6 untrusted names. Tests AC-1..AC-8.

## Open questions

- `import.cad_step@1` has no `pmi` flag: PMI import is `import.cad_pmi@1` (`IO.CAD.PMI.CMD`), which can import geometry and PMI in one command. This reverses the IO.CAD.PMI Interfaces note ("run as part of `import.cad_step@1` when `pmi=true`") to avoid a dependency cycle; recorded in IO.CAD.PMI.

- **Built, not finished (no `built_in`).** `import.cad_step@1` is in crate `fid-io-cad` and in the composed bus, and an imported body is a nominal of `compare.surface_cad@1`. Three things are missing:
  - **REQ-002 is not met.** `IO.CAD.WORKER.HOST` and `IO.CAD.WORKER.BIN` are not built, and the reader runs inside the program under the conditions of [D-121](../../../../../decisions/D-121-step-reader-inside-the-program-first.md): limits first, a thread of its own with 16 MiB of stack, a panic is caught (`reader_crashed`, which is what AC-4 can test today), and the reader looks between entities and faces whether it was cancelled. The report and the provenance say `isolation: in_process` and `sandbox: none`. One face is one step of work: a large B-spline face can take seconds in which a cancellation waits. `StepReader::read` is the one place to change.
  - **AC-7 is not run:** there is no `corpus/step.toml`.
  - **AC-2 and AC-6 hold in part.** The IDs of a body and in it come from (blob digest, entity number) and are the same in every project; the element that holds it gets its ID from `IO.REG.ENV`, which uses the project's namespace. `--dry-run` journals nothing, but the bus answers a dry run with its events and drops the report of the handler.
- As built: a file with curves and no body fails with `step_no_body` and says what it holds instead; a file that is cut off fails with `malformed` or `truncated_file`. The project is unchanged after both. When the file holds the part only as facets, the refusal says so and names the two ways on: an export with exact surfaces, or the facets as STL, OBJ or 3MF.
- As built: the reasons of REQ-010 are one list that is made once per body (`unfit`), from which come the mark `comparable: false` and the stored document of the body, now of version `fid-cad@2`. A program of before does not read that version, so it cannot compare with such a body either. A document of version 1 says only how many faces are missing or turned; it is read, and without such a number it is refused as not known. The reasons are `faces_missing`, `faces_turned`, `faces_unsure`, `boundary_undecided`, `surface_unsupported`, `no_closest_point`, `not_evaluated` and `approximated_too_far`; a word that a later version adds is refused as well. There is one place at which commands get a stored body (`Assets::load` of `fid-compose`), and the check is there.
- As built: a comparison refuses a body with a face that takes no projection. The import asks every face beforehand, warns `face_inside_undecided` (it is not known which part of the surface belongs to the body) or `face_not_comparable` (the surface has a crease inside, or no closest point was found) with the faces, marks the element `comparable: false`, and offers no comparison as the next step. The body gets no size when such a face could reach further than all that is known.
- As built: a body whose file contradicts itself about the side the material is on is imported with the warning `faces_turned`, and every command that needs its shape refuses it (`cad_body_faces_turned`). One that is inside out as a whole is turned round, with the warning `shell_turned`, which asks for a look at the sign.
- As built: a warning is one sentence for all entities of a body to which it applies, with their number, the first eight and what it means for a result.
- As built: a body with a face that could not be read is imported with the warning `body_incomplete`, and every command that needs its shape refuses it (`cad_body_incomplete`): a distance to the rest of the body would be wrong without a sign of it. Results on such a body from development builds before that check stay as they are in their projects; there is no migration, because no release had them.
- As built: one element for each place of a body, all sharing the stored body of the part. The placement is kept beside the body and applied when a command reads it, so nothing is baked in. `GEO.CAD.ASSY` instances as elements of their own are not in the project tree.

- **Open (2026-12-23), REQ-011.** 0aa70d050 refuses an unfit body in every command tried (486 pairs of command and parameter by a reader, many of which stopped earlier at a parameter). Not to be used on existing projects yet: a body of version 1 is refused with "import its STEP file again", and that import fails with `id_collision` as long as the file and the stage are the same. Comparisons and sections on sound bodies of version 1 become unreadable as well. Either the import has to replace such an element, or the program has to judge a stored body anew.
- **Open: one bad face refuses the whole body.** Better: the rest stays usable, and every point for which that face could be the nearest gets no answer, with the face named, never the neighbour in its place. A lower bound of the distance to the face can come from its bounding box or its control net. It needs GEO.DIST.FACE too. No proposal is written yet.
- **Open: `comparable` and still refused.** A thin tube, a cross drill and slots with edges 1 um aside are called comparable, and the comparison fails with `not_judged` (seen by a reader, not looked into).

## Children

_Leaf: none._
