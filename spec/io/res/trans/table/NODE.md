---
id: IO.RES.TRANS.TABLE
title: Results of one file as one table
level: 4
parent: IO.RES.TRANS
kind: task
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-IO.RES.TRANS-001, REQ-IO.RES.TRANS-002]
covers: []
depends_on: [IO.RES.TRANS.MODEL, IO.REG.ENV.IMPORT, CORE.PRJ.CONT.ID, CORE.JRN.CANON]
side_effect: R1
determinism: D0
built_in: [fid-io-res]
updated: 2026-12-22
---

# IO.RES.TRANS.TABLE: Results of one file as one table

## Purpose

Stores the transcribed results of one imported file as one table instead of one element for each result. What is the same in every result is written once. The table gives back every single result, with its ID and byte for byte as `IO.RES.TRANS.MODEL` defines it. The reason is speed: today a result takes about 1.9 kB in the journal although some 25 bytes differ from row to row, and everything that opens a project reads all of it.

## Scope

**In:**
- The value `transcribed-table@1` and its canonical form
- Writing it from a `Transcription`; reading one row, all rows, the ID and the digest of a row
- Bounds against hostile tables

**Out:**
- What a result is and how a row of a file becomes one (`IO.RES.TRANS.MODEL`)
- Reading the files (`IO.RES.CSV`, `IO.RES.AQDEF`, `IO.RES.TRANS.DMIS`)
- The element in the project, undo, and every reader of results (`IO.RES.TRANS.USE`)

## Requirements

- **REQ-IO.RES.TRANS.TABLE-001** For every transcription, the table written from it shall give back the same results in the same order, each with the same canonical bytes as before.
- **REQ-IO.RES.TRANS.TABLE-002** The ID of a result shall not be stored but derived from the namespace of the project, the digest of the file, the characteristic, the part and the occurrence, with the same inputs as `IO.RES.TRANS.MODEL`, so that it is the ID that the import gave.
- **REQ-IO.RES.TRANS.TABLE-003** The table shall write a member once if it is the same in all rows, by its first value if it counts up by one from row to row within 64 bits, and each different text of a member once if that is shorter.
- **REQ-IO.RES.TRANS.TABLE-004** Numbers of the source shall stay as written, never as binary numbers.
- **REQ-IO.RES.TRANS.TABLE-005** When a table is read, the reader shall refuse it if a column has another length than the table has rows, an index points at no text, a text is not used, a member is unknown or missing, two rows have the same characteristic, part and occurrence, the rows are not in the order of the file, an outcome does not fit its reason, side or status as in every transcription, the record is not that of the file in this project, or a column does not have the form that the writer gives it.
- **REQ-IO.RES.TRANS.TABLE-006** If a table has more than 1 048 576 rows, or its rows together would have more than 64 MiB of text of the source, or its uncertainty statement has more than 1 KiB, then the reader shall refuse it before it makes a row, and the writer shall not write it.
- **REQ-IO.RES.TRANS.TABLE-009** The uncertainty statement of the results shall stand in the table as it was written at the import, and the outcome, its reason and the side of the limits shall be stored and not computed again, so that a later version of the program gives back the same bytes.
- **REQ-IO.RES.TRANS.TABLE-007** Reading one row shall not need the others to be built.
- **REQ-IO.RES.TRANS.TABLE-008** The table of 100 000 results with a characteristic, a part, a value of six digits, a unit and a line, over 8 characteristics and 12 500 parts, shall have at most 4 MiB in canonical form.
- **REQ-IO.RES.TRANS.TABLE-010** Where a result has deviations of its source or a statement of what its limits are, the table shall have a member for each of these, and otherwise none.

## Acceptance criteria

- **AC-1** Given each fixture of the CSV, DFQ and DMIS imports, when its transcription is written as a table and read back, then every result has the canonical bytes, the digest and the ID that `IO.RES.TRANS.MODEL` gives.
- **AC-2** Given 100 000 generated results as in REQ-008, then the table has at most 4 MiB, and an independent script that knows only this node reads the same IDs, values and lines from it.
- **AC-3** (error path) Given a table with one changed length, index, text or member, or with a repeated row, then it is refused with its reason; no input makes the reader panic.
- **AC-4** (error path) Given a table of 20 kB whose rows would have more than 64 MiB of text, then it is refused without building them.
- **AC-5** Given a table and the number of a row, then the row is the same as in the list of all rows.

## Design

- **Registry commands:** none (library).
- **Data structures:** `transcribed-table@1`: `{ schema, file_sha256, record: { id, digest }, uncertainty, rows, columns: { <member>: Column } }`. A column is `{ all: <Text or null> }` for one value in all rows (null if there are none), `{ from: <Text> }` if it counts up by one (two rows or more, whole numbers below 2^64 without leading zeros), `{ texts: [Text or null], of: [index] }` with the texts in the order of their first use, or `{ each: [Text or null] }`. Numbers of rows and lines and yes or no are texts too. The members are those of `transcribed-result@1`, nested ones by their path (`as_reported.value`). Members that follow from others or from the file (ID, the value and unit as reported, the claims, the empty members) are not stored and are listed in the module documentation.
- **Which form a column has** is no choice of the writer: `all` if all values are equal, else `from` if it applies, else `texts` with `of` if it is shorter in canonical bytes, else `each`. So a table has one form only.
- **What counts as text of the source:** every member but the numbers of rows, lines and occurrences and the words of this program (outcome, reason, side, basis, yes or no). So the most rows that a file may have fit, with 64 bytes of text each on average.
- **Algorithm:** one pass over the results collects the texts in the order of their first use, one pass writes the columns.
- **Errors:** `table_malformed` with the member and what is wrong, `table_too_large`.
- **Determinism:** D0.
- **Performance budget:** writing 100 000 rows in < 1 s and reading and checking them in < 0.5 s. Measured on 2026-12-22 with the release build: 0.5 to 0.8 s and 0.15 to 0.22 s.
- **Crate:** `fid-io-res` (module `trans::table`).

## Test fixtures

The fixtures of the three imports; generated tables in the tests; `fixtures/io/res/trans/table/` with one small table written by hand from this node (CC-BY-4.0).

## Build prompt

> In crate `fid-io-res`, add module `trans::table` with the value `transcribed-table@1`: write it from a `Transcription`, read it strictly, and give single rows, all rows, and the ID and digest of a row without storing them. The rows must have the exact canonical bytes of `trans::model`. Follow the column forms and bounds of this node; refuse everything that is not the canonical form of its rows. CONSTITUTION §8: no panic, no unwrap, BTreeMap only. Tests AC-1 to AC-5, with the independent reader of AC-2 as a script under `tools/` or the tests of the crate.

## Open questions

- **What the size rests on.** A trial script wrote the results of the project of the measurement of 2026-12-22 in the column forms of this node: 100 005 results of 202 files took 190.7 MB of payloads and would take 2.3 MB as tables, 23 bytes for a result. Its values repeat more often than real ones, so REQ-008 asks for 4 MiB with six different digits [unverified]. If that cannot be met without a form that is harder to read, the number is to be changed, not the readability.
- A binary column form (as in the store of point clouds) would be smaller and faster still, but nobody could read a journal without this program. Not proposed.

## Children

_Leaf: none._
