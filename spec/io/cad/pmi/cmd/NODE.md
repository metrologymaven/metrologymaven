---
id: IO.CAD.PMI.CMD
title: PMI import command, import report and NIST model conformance
level: 4
parent: IO.CAD.PMI
kind: feature
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.CAD.PMI-001, REQ-IO.CAD.PMI-003, REQ-IO.CAD.PMI-004, REQ-IO.CAD.PMI-006]
covers: [GOM.IMP.07, PW.IMP.04]
depends_on: [IO.CAD.PMI.DAT, IO.CAD.PMI.TOL, IO.CAD.PMI.DIM, IO.CAD.PMI.CTX, IO.CAD.STEP.CMD, IO.REG.ENV]
uses_artifacts: [IO.CORP.MANIF]
side_effect: W2
determinism: D1
cli: [fid import cad-pmi]
mcp: [import_cad_pmi]
journal: [import.cad_pmi@1]
updated: 2026-12-22
---

# IO.CAD.PMI.CMD: PMI import command and report

## Purpose

The user-facing `import.cad_pmi@1` command. Given a STEP source it imports the geometry (through the library entry of `IO.CAD.STEP.CMD`) and the dimensions, datums and tolerances of the file in one transaction; given an earlier STEP import it reads the stored file again and adds them. What the file says becomes characteristics of `GDT`, each marked as read from the file and not confirmed. What the file does not say is asked for, what looks wrong is said in words, and everything of the file is in the report. It is also what the comparison with the NIST MBE PMI models runs.

## Scope

**In:**
- `import.cad_pmi@1` (W2) with the parameters of the Design
- Reading in the CAD worker, mapping (`.DAT`, `.TOL`, `.DIM`, `.CTX`) in the document process, and one transaction for all of it
- The questions that a file leaves open, asked once for the whole file, and the values that are held back until somebody accepts them
- `PmiImportReport`: a summary in sentences, and every item of the graph with its outcome
- Adding answers later: the same command on the same import

**Out:**
- Geometry import itself (`IO.CAD.STEP.CMD`)
- Publishing match rates (`IO.CORP.GATE` and `IO.CORP.SCORE`, which read this command's report)

## Requirements

- **REQ-IO.CAD.PMI.CMD-001** When `import.cad_pmi@1` runs with `source`, the command shall import the geometry and the PMI in one transaction producing one journal event, or commit nothing.
- **REQ-IO.CAD.PMI.CMD-002** When it runs with `cad_import`, the command shall read PMI from the stored blob of that import and link it to the existing bodies, and if the blob or its entity map is missing, then it shall fail with `cad_import_not_found`.
- **REQ-IO.CAD.PMI.CMD-003** The `PmiImportReport` shall list every PMI item of the graph exactly once with one of the outcomes of the Design, so that the sum of the outcomes equals the item count of the graph.
- **REQ-IO.CAD.PMI.CMD-004** Items classified `graphic_only` shall create no characteristic.
- **REQ-IO.CAD.PMI.CMD-005** For each NIST MBE PMI test model, the created characteristics shall be comparable entry by entry with a list that the project wrote, and the import shall not fail on any of them [unverified: whether files of NIST may be in the repository, D-038].
- **REQ-IO.CAD.PMI.CMD-006** If a tolerance value is larger than the part, or smaller than one millionth of its extent, then the report shall warn with the value, its unit and the extent of the part, and the value shall stay as the file has it.
- **REQ-IO.CAD.PMI.CMD-007** Where the caller states a unit for the values of geometric tolerances, the command shall use it instead of the unit in the file, keep the digits, and record both units and that the caller stated it.
- **REQ-IO.CAD.PMI.CMD-008** Where a dimension or a tolerance has a doubt of the held list (Design), the command shall create no characteristic from it, unless the caller accepts it by its entity number or accepts every held doubt that it has by name for the whole file; the event shall record what was accepted and the true actor, a person, a script or an agent (D-072).
- **REQ-IO.CAD.PMI.CMD-017** When the caller accepts held items by number or by doubt, it shall state the SHA-256 of the file from the report it goes by, and if that is not the file of the import, then the command shall fail with `other_file` and change nothing, because the numbers of another file, also of a later version, mean other items.
- **REQ-IO.CAD.PMI.CMD-018** When a number is accepted whose item is not held or is there already, the command shall go on and list its outcome, so that the same call succeeds twice; if no dimension or tolerance of the file has the number, then it shall fail with `unknown_entity` and change nothing.
- **REQ-IO.CAD.PMI.CMD-019** Where `tolerance_unit` is given, the command shall work out the doubts and warnings again with the stated unit before anything is held, and shall list each changed value with its entity number, its digits, the unit of the file and the stated one.
- **REQ-IO.CAD.PMI.CMD-009** If one dimension or tolerance is linked to several callouts, or a callout is linked to nothing, then the report shall say so with the names of the callouts, since what they show may not be in the file as data.
- **REQ-IO.CAD.PMI.CMD-010** If a tolerance needs an answer that the caller has not given, then the command shall create everything else, list the tolerance as `unanswered`, and ask each question once for the whole file with its possible answers and what each of them means; it shall never choose one.
- **REQ-IO.CAD.PMI.CMD-011** The summary shall begin with what may be lost or wrong (`unused` of the dimensions, then held, unanswered and unsupported items, then the texts of REQ-015), and shall say each doubt, question and reason as a sentence with the values it means, their unit and the entity number.
- **REQ-IO.CAD.PMI.CMD-012** When more than five items have the same reason, the summary shall say it once with their number and the first five of them; the texts of REQ-015 have no reason in this sense and are all there.
- **REQ-IO.CAD.PMI.CMD-013** When the command runs again on the same import, characteristics that are there already shall stay as they are, also if somebody has changed them, and be listed as `already_there`.
- **REQ-IO.CAD.PMI.CMD-014** Every created characteristic shall carry the state `read_from_file_not_confirmed`, the SHA-256 of the file, its entity number, its doubts and its remarks, and no text shall say that somebody confirmed it unless the record names who did.
- **REQ-IO.CAD.PMI.CMD-015** Every text that `texts_left` lists (`IO.CAD.PMI.TOL`, REQ-014), such as the general notes of a drawing, shall be in the summary as text of the file, each one and not a sample, because it can hold a requirement that is not data, such as a largest radius or a general profile; a text of more than 300 characters may be cut there with a mark, and the full report shall have all of it.
- **REQ-IO.CAD.PMI.CMD-016** When it runs with `dry_run`, the command shall return the same report and change nothing.

## Acceptance criteria

- **AC-1** Given `fixtures/io/cad/pmi/tol/position_mmc_abc.stp` and the answer `measured` for the datums, when `fid import cad-pmi --source <handle> --json` runs, then the body, one position with diameter 0.1 mm at maximum material to A, B, C, and the datums A, B, C are there after one journal event, and the outcomes add up to the item count of the graph.
- **AC-2** Given a prior `fid import cad-step` of the same file, when `fid import cad-pmi --cad-import <digest>` runs, then the same characteristics are created, tied to the faces of that import.
- **AC-3** (error path) Given `--cad-import` with an unknown digest, then `cad_import_not_found` and nothing is journaled; given both `source` and `cad_import`, or neither, then `invalid_params`.
- **AC-4** Given `fixtures/io/cad/pmi/read/graphic_only.stp`, then one `graphic_only` item and no characteristic.
- **AC-5** Given the 17 AP242 files of the NIST MBE PMI project in a local folder (not in the repository, D-038), then each import succeeds and its outcomes add up to its item count.
- **AC-6** (replay) Given the journal of AC-1, when replayed exactly, then `IDENTICAL`.
- **AC-7** Given the file of AC-1 without an answer, then the tolerance is `unanswered`, the report has one question with two answers, and a second run with `cad_import` and the answer creates it and lists the rest as `already_there`.
- **AC-8** Given a diameter of 8 inch on a hole of 8 mm, then it is `held` with a sentence that has both sizes; given its number in `accept`, then the characteristic is there, with the doubt, and the event names the caller; the same call by an agent and by a person differs only in the name of the actor.
- **AC-9** Given tolerances in millimetres with inch numbers in a file with dimensions in inches, then they are `held`; given `tolerance_unit` inch, then they are created with the digits of the file in inches and both units in the record, `unit_not_of_dimensions` is gone, and the report lists every changed value; a dimension and the angle of a runout zone are unchanged.
- **AC-16** Given an item with two held doubts, then accepting one by name leaves it `held` and the sentence names the other; accepting both, or its number, creates it.
- **AC-17** (error path) Given a number accepted with the SHA-256 of another file or without one, then `other_file` or `invalid_params`, and nothing changed; given the call of AC-8 a second time, then success with `already_there`; given a number that the file does not have, then `unknown_entity`.
- **AC-18** Given a dimension of 100 mm with limits of 0.06 m, then it is `held`; given one with `large_tolerance` alone, then it is `created` with the doubt.
- **AC-10** Given a limit whose qualification names nothing, then the first sentence of the summary names the number and the word `maximum`.
- **AC-11** Given thirty dimensions with one doubt, then one sentence with the number 30 and five examples.
- **AC-12** Given a characteristic of an earlier run that was changed since, when the command runs again, then the change is still there.
- **AC-13** Given every doubt, question and cause that the mappers can return, then each has a sentence of its own (a test over the closed lists, which fails for a new member without one).
- **AC-14** Given `dry_run`, then the report of AC-1, a project that is byte-identical to before, and no journal event.
- **AC-15** Given a file with a general note tied to the product, then the note is in the summary, without `detail`, as text of the file; given a text that reads like an instruction, then it is shown as text and changes nothing.

## Design

- **Registry command:** `import.cad_pmi@1` (W2; CLI `fid import cad-pmi`, MCP `import_cad_pmi`). It returns a `PmiImportReport`, and with `source` a `StepImportReport` too. Its tool text says that it reads a file of somebody else and creates characteristics nobody has confirmed.

| Parameter | Meaning |
|---|---|
| `source` or `cad_import` | A new file, or the digest of an earlier import; exactly one of them |
| `datums_from?` | `measured` or `model`: the answer to `referenced_component` |
| `unequal_zone_is?` | `outside` or `shift`: the answer to `displacement_meaning` |
| `tolerance_unit?` | The unit of the values of geometric tolerances, against the file |
| `accept?` | Entity numbers of held items, or names of held doubts; a name that is none is `invalid_params`, one that no item has changes nothing |
| `accept_from?` | The SHA-256 of the file, from the report that named them; needed with `accept` |
| `detail?` | `summary` (default) or `full`: with the list of all items |
| `stage?`, `unit?`, `dry_run?`, `limits?` | As in `IO.CAD.STEP.CMD` |

- **Questions** (closed list): `referenced_component`, `displacement_meaning`. `analysis_mode` of a distance is not asked here, because the characteristic exists without it; it is listed with the item. The standard that applies is a proposal of `.CTX` and is not taken over.
- **Held doubts** (closed list): those that mean another size than the drawn one. Dimensions: `differs_from_model`, `differs_from_callout`, `angle_over_half_turn`, `short_number_in_radians`, and `large_tolerance` together with `units_differ` (either alone is not held; the two count as one doubt, with the name `large_tolerance+units_differ`, so that `units_differ` names that of tolerances only). Tolerances: `unit_not_of_dimensions`, `unit_beyond_part`, `units_differ`, `differs_from_callout`, `negative_tolerance`, `maximum_below_tolerance`. All other doubts are said with the created characteristic.
- **`tolerance_unit`** changes the unit of every length of a geometric tolerance that has another one in the file: the value, the maximum, the displacement, the projected length and the size of a unit. The digits stay. The caller has answered `unit_not_of_dimensions` with it, so no value in the stated unit gets that doubt, also where two units are equally frequent among the dimensions. Dimensions, datum targets, the length of a projected datum and all angles keep the unit of the file.
- **Outcomes** (one per item): `created` with the ID; `already_there`; `part_of` with the number of the item it belongs to (a zone, a representation, a reference, a feature); `recorded` (a basic or an untoleranced dimension, which is no characteristic); `held`; `unanswered`; `graphic_only`; `unsupported`; `unused`. A presentation that is linked to an item is `part_of` it.
- **Sentences:** one table from each stable name to a sentence with places for the values. A sentence says what the file has, what speaks against it and what the reader can do. Examples: "Diameter 8 inch (#9251): the hole it belongs to has a diameter of 8 mm in the model. It was not taken over; accept #9251 to do so." "29 tolerances are in millimetres, while most dimensions of the file are in inches, for example 0.010 mm (#9702). If the numbers are inches, run again with the tolerance unit inch." "Maximum 20 mm (#81) belongs to no dimension of the file, so a limit may be missing somewhere." Names, notes and labels stand in quotation marks as text of the file (C6).
- **Report:** `PmiImportReport { file, summary: Vec<Sentence>, questions, totals, texts: Vec<{ entity, on, text }>, changed_units: Vec<{ entity, digits, file_unit, stated_unit }>, notes, proposed_context, items? }`, `Sentence { name, text, entities, count }`. The full report is an object of the project's store that the event names, also when only the summary was asked for.
- **Algorithm:** (source) library entry of the STEP import, then the worker returns geometry and `PmiGraph`; (cad_import) stored file and `StepEntityMap`, then the worker reads the PMI alone. Map datums, tolerances, dimensions and context; replace the unit where the caller stated one; sort into outcomes; make the characteristics; one transaction. The entity numbers of faces become face IDs through the `StepEntityMap`; a face that the import left out makes the item `unsupported` with `face_not_imported`.
- **Errors:** `cad_import_not_found`, `invalid_params`, `other_file` (REQ-017), `unknown_entity` (REQ-018), `reader_crashed`, `limit_exceeded`, plus STEP and envelope errors.
- **Determinism:** D1 (the wall-time cap of the worker is the only `N` outcome).
- **Performance budget:** NIST MBE PMI models each in < 10 s [unverified until measured].
- **Crate:** `fid-io-cad`; sorting into outcomes and the table of sentences are pure functions in `fid-io-pmi`, module `report`, and can be built before the command.

## Test fixtures

Fixtures of the sibling leaves under `fixtures/io/cad/pmi/`; for AC-8 to AC-11 changed copies made in the tests. The lists of the NIST files that the project wrote are under `fixtures/io/cad/pmi/nist/`; the files themselves are not (D-038).

## Build prompt

> In crate `fid-io-pmi`, module `report`, implement the sorting of a `PmiGraph` and the results of `dim`, `dat` and `tol` into outcomes, questions and sentences as the Design says, as pure functions with a test over all closed lists (AC-13). In crate `fid-io-cad`, implement `import.cad_pmi@1` (W2; CLI `fid import cad-pmi`; MCP `import_cad_pmi`) on it: with `source` the library entry of the STEP import and PMI reading in the CAD worker, with `cad_import` the stored file and its `StepEntityMap` (else `cad_import_not_found`); one transaction with one journal event, or nothing. Never choose an answer, never overwrite a characteristic, name the true actor. CONSTITUTION section 8: no panic, no unwrap; C6: text of the file is data. Tests AC-1..AC-18.

## Open questions

- 2026-12-22: written before the two branches this leaf stands on were in the base. To be fixed then: how characteristics and datums stand in a project and which command or library entry makes them (`GDT`), whether that entry keeps doubts and remarks beside a characteristic (REQ-014) and how it marks one that was changed (REQ-013); the library entry and the `StepEntityMap` of the STEP import; `depends_on` for the node of `GDT` that offers the entry.
- While the STEP import has no `StepEntityMap`, the `cad_import` form cannot be built. While the reader runs inside the program (D-121 of the STEP import), this command does the same.
- REQ-006 and REQ-007 answer an exporter that writes 0.05 mm as 0.05 m (`fixtures/io/cad/pmi/occt/README.md`) and a NIST file whose tolerances are 25 times too small. The lower bound of REQ-006 is a choice [unverified].
- The list of held doubts is a choice. To hold is no question of who calls (D-072): it keeps a value of another size out until somebody, also an agent, names it. A caller that wants everything names the doubts in `accept`.
- `second_frame_alike` and `text_at_feature` are not held, although each case seen in the NIST files is a drawing that says more than its data. The value itself is right, but one file writes the maximum of a tolerance as a second tolerance. If more such files turn up, `second_frame_alike` belongs to the held ones.

- Of the 44 texts that the NIST files have beside their data, several are requirements: largest radii (`ftc_10`, `stc_10`), a general profile (`stc_06`), a state of restraint (`ftc_11`, `stc_08`) and a taper (`ftc_06`). None of them becomes a characteristic; whoever reads the summary has to add them. A form for that belongs to the plan, not to this import.

## Children

_Leaf: none._
