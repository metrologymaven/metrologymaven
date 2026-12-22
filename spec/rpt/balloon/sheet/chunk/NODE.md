---
id: RPT.BALLOON.SHEET.CHUNK
title: Large drawings stored in chunks
level: 4
parent: RPT.BALLOON.SHEET
kind: feature
status: leaf
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-RPT.BALLOON.SHEET-005]
covers: []
depends_on: [RPT.BALLOON.SHEET.IMPORT, CORE.STO.CAS]
side_effect: W2
determinism: D0
cli: [fid report add-drawing-balloon]
mcp: [report_add_drawing_balloon]
journal: [report.add_drawing_balloon@1]
updated: 2026-12-22
---

# RPT.BALLOON.SHEET.CHUNK: Large drawings stored in chunks

## Purpose

The import of a drawing keeps the file as text inside its journal event. A journal payload has at most 8 MiB, so a drawing of more than 6 MB is refused. Scanned A0 drawings are often larger. This leaf keeps the bytes of a drawing as chunks in the content-addressed store of the project, as the scan imports do, and leaves only their digests in the event.

## Scope

**In:**
- Storage of the source bytes of a drawing in chunks, and their return when a command needs the file
- Reading events of the form that has the file inside

**Out:**
- Decoding of drawings and its limits (`IO.REG.PLUGIN.DRAW`)
- What an import makes of a file (`RPT.BALLOON.SHEET.IMPORT`)

## Requirements

- **REQ-RPT.BALLOON.SHEET.CHUNK-001** When a drawing within the limits of the reader is imported, the system shall store its bytes as chunks by SHA-256 digest and journal the ordered chunk digests, the size and the digest of the whole file.
- **REQ-RPT.BALLOON.SHEET.CHUNK-002** If a chunk is missing or has another digest when the file is needed, then the command that needs it shall fail with `report.store_invalid` naming the drawing revision, and commands that do not need the file shall still work.
- **REQ-RPT.BALLOON.SHEET.CHUNK-003** When a project has drawings that were stored inside their event, the system shall read them without a change to the project.
- **REQ-RPT.BALLOON.SHEET.CHUNK-004** If the import is refused or cancelled, then the system shall journal nothing.

## Acceptance criteria

- **AC-1** Given a generated PDF of 40 MB with one sheet, when `fid report add-drawing-balloon` runs, then the import succeeds, no journal payload is larger than 64 KiB, and `fid report export-balloon-pack` gives a PDF that contains the original bytes.
- **AC-2** (error path) Given AC-1 with one byte of one chunk changed on disk, when the pack is exported, then the command fails with `report.store_invalid`, and `fid report list-balloon` still answers.
- **AC-3** Given a project of the form with the file inside the event, when `list-drawing-balloon` and `export-balloon-pack` run, then both answer as before.
- **AC-4** (replay) Given the journal from AC-1, when it is replayed in exact mode, then the outcome is `IDENTICAL`.
- **AC-5** Given a project with ten drawings of 40 MB, when `list-balloon` runs, then it reads no chunk.

## Design

- **Registry command(s):** none new. `report.add_drawing_balloon@1` keeps its parameters and result.
- **Data structures:** the event holds `chunks: [digest]` and `size` in place of `source`. Chunks have 4 MiB.
- **Algorithm:** hash and store the chunks before the commit, as the scan imports do. Bytes without an event are unreachable and are collected later. Read them only for propose and export.
- **Errors:** those of `RPT.BALLOON.SHEET.IMPORT`, and `report.store_invalid`.
- **Determinism:** D0. The chunks follow from the bytes and the chunk size alone.
- **Performance budget:** the import of a 100 MB PDF under 5 s [unverified until measured].
- **Crate:** `fid-compose` (module `balloons`).

## Test fixtures

PDFs made by a generator in the test, with one sheet and a filler stream. Nothing large is committed.

## Build prompt

> In `crates/fid-compose/src/balloons.rs`, replace the base64 member `source` in the event of `report.add_drawing_balloon@1` by the digests of 4 MiB chunks in the content-addressed store of the project. Use the store that the scan imports use (`crates/fid-compose/src/scan.rs`), do not build a second one. Keep reading events with `source`. Load the bytes only for `report.propose_balloons@1` and `report.export_balloon_pack@1`, and check the digest of every chunk and of the whole. Remove the limit of 6 MB and keep those of the reader. No panics. Tests AC-1 to AC-5.

## Open questions

- Whether undo of an import should free its chunks at once or leave them to the next collection.

## Children

_Leaf: none._
