---
id: OUTR.CONTENT.VIDEO.REC
title: Recording procedure and edit-list check
level: 4
parent: OUTR.CONTENT.VIDEO
kind: task
status: leaf
phase: P1b
size: S
owners: []
claimed_by:
satisfies: [REQ-OUTR.CONTENT.VIDEO-001]
covers: []
depends_on: []
uses_artifacts: [VIZ.CAPTURE.VIDEO, VIZ.CAPTURE.EXPORT]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# OUTR.CONTENT.VIDEO.REC: Recording procedure and edit-list check

## Purpose

The written procedure for recording a project video with the platform's own capture commands, and the edit list that is the only allowed way to cut a recording: cuts of the platform's own pictures and plain title cards, nothing composited from outside the platform. A cut is taken either from a video segment attached in the recording's journal, or from a file that `tools/video-encode` made of a frame sequence in that journal (D-073). A check confirms this for every source in an edit list, so nobody can put a picture into a published video that the platform did not make.

## Scope

**In:** the recording procedure page; the `edit.toml` edit-list format; the `video-edl` check.
**Out:** the capture commands, segment format and view track (`VIZ.CAPTURE`); captions and transcripts (`OUTR.CONTENT.VIDEO.CAP`); the published package and hosting (`OUTR.CONTENT.VIDEO.PKG`); encoding tools (a pinned encoder chosen by the procedure, used outside the product).

## Requirements

- **REQ-OUTR.CONTENT.VIDEO.REC-001** The procedure shall instruct authors to record with `capture.start_recording` and `capture.stop_recording` on a published example project and to export segments, view track and journal with `capture.export_media` into an approved local export root.
- **REQ-OUTR.CONTENT.VIDEO.REC-002** An edit list shall contain only `cut` operations (a segment digest with start and end times in seconds) and `title` operations (plain text and a duration of at most 10 s), in playback order.
- **REQ-OUTR.CONTENT.VIDEO.REC-003** If a `cut` names a digest that is neither attached by a `capture.attach_segment` entry in the package's journal nor the media digest of an encoding record in the package, or whose file is missing or hashes differently, then the check shall report an error naming the operation.
- **REQ-OUTR.CONTENT.VIDEO.REC-006** If a `cut` names the media of an encoding record and the frame manifest of that record is not named by a `capture.render_animation` entry in the package's journal, or the manifest file is missing or hashes differently, then the check shall report an error naming the operation.
- **REQ-OUTR.CONTENT.VIDEO.REC-007** When a `cut` names the media of an encoding record, the check shall have the file decoded again and every decoded picture compared with the frame that the manifest names at that place, within the limits of D-073, and shall report an error naming the operation if a picture is missing, added, repeated, out of order or beyond a limit.
- **REQ-OUTR.CONTENT.VIDEO.REC-008** If that comparison was not run, because the frames or the comparing program are not there, then the check shall report an error naming the operation.
- **REQ-OUTR.CONTENT.VIDEO.REC-004** If an edit list contains any other operation kind, or a cut whose end is not after its start, then the check shall report an error naming the operation.
- **REQ-OUTR.CONTENT.VIDEO.REC-005** The check shall exit 0 with no errors, 1 with any error, and 2 on unreadable input.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/outr/video/edl-ok` (a journal export with three attached segment digests, the three segment files and an edit list of two cuts and one title), when `fid-outreach video-edl --package edl-ok --json` runs, then it exits 0.
- **AC-2** Given fixture `fixtures/outr/video/edl-foreign` (a cut naming a digest not in the journal), when the check runs, then it reports `segment_not_journaled`.
- **AC-3** Given fixture `fixtures/outr/video/edl-overlay` (an `overlay` operation), when the check runs, then it reports `operation_not_allowed`.
- **AC-4** Given fixture `fixtures/outr/video/edl-tampered` (a segment file changed after export), when the check runs, then it reports `segment_digest_mismatch`.
- **AC-6** Given fixture `fixtures/outr/video/edl-encoded` (a journal with one frame sequence of small frames, its manifest, the file that `tools/video-encode` made of them, its record, and an edit list of one cut of it), when `fid-outreach video-edl --package edl-encoded --frames <dir> --compare <video-encode> --json` runs, then it exits 0; without `--frames` or without `--compare` it reports `comparison_not_run`.
- **AC-7** Given that package with, in turn, the journal entry of the sequence removed, one byte of the manifest changed, and the record removed, when the check runs, then it reports `sequence_not_journaled`, `sequence_digest_mismatch` and `segment_not_journaled`.
- **AC-8** Given that package with files that the same encoder made, with matching records, from the frames with one left out, one added, one repeated in place of its neighbour, and two exchanged, when the check runs, then each is reported as `picture_mismatch`.
- **AC-5** (determinism) Given AC-1 run twice, then the reports are byte-identical.

## Design

- **Command:** `fid-outreach video-edl --package <dir> [--frames <dir> --compare <program>] [--json]`. Project tooling; nearest class R0.
- **Edit list** (`edit.toml`): `version`, `[[op]]` with `kind = "cut"`, `segment = "sha256:<hex>"`, `start_s`, `end_s`; or `kind = "title"`, `text`, `duration_s`.
- **Journal input:** the exported journal (canonical JSON lines); the check reads only entries whose command ID starts with `capture.attach_segment@` and their segment digest field [unverified field name; fixed by VIZ.CAPTURE.VIDEO].
- **Encoding record:** `encoding.json`, format `video-encoding@2`, as `tools/video-encode` writes it: digest of the media, digest of the frame manifest, frame rate, and what the comparison measured. A record is a statement and never proof: it only says what to compare.
- **Comparison:** the check starts `<program> verify --manifest <file> --frames <dir> --media <file> --record <file>`, with a timeout, and takes exit status 0 as agreement. `fid-outreach` does not link the encoder or a decoder (D-073). The frames are too large for a package, so they are given beside it; the program checks each against the manifest, whose digest the journal has. `fid-outreach video-package` takes the same two options.
- **Procedure page:** `content/videos/PROCEDURE.md`: example project, recording settings (1920x1080, 30 fps), export, edit list, encode with the pinned encoder, then captions and packaging.
- **Errors:** findings `segment_not_journaled`, `sequence_not_journaled`, `sequence_missing`, `sequence_digest_mismatch`, `picture_mismatch`, `comparison_not_run`, `segment_missing`, `segment_digest_mismatch`, `operation_not_allowed`, `bad_times`, `title_too_long`; fatal `InputUnreadable`.
- **Determinism:** D0.
- **Crate:** `fid-outreach`, module `video_edl`.

## Test fixtures

Synthetic exported journals and small byte files standing in for segments under `fixtures/outr/video/`. CC-BY-4.0.

## Build prompt

> (1) Write `content/videos/PROCEDURE.md`, a short procedure for recording a project video: open a published example project; start recording with `capture.start_recording`, stop with `capture.stop_recording`; export segments, view track and journal with `capture.export_media` into an approved local export root; write an `edit.toml` edit list; encode with the pinned encoder named in the procedure; then add captions and package. Only cuts of recorded segments and plain title cards are allowed.
>
> (2) Build `fid-outreach video-edl --package <dir> [--json]` in the Rust outreach tooling crate `fid-outreach`. Parse `edit.toml` (`version`; `[[op]]` of `kind = "cut"` with `segment = "sha256:<hex>"`, `start_s`, `end_s`, or `kind = "title"` with `text` and `duration_s <= 10`). Read the exported journal and collect segment digests from `capture.attach_segment@*` entries. A cut may also name the media digest of the package's `encoding.json` (`video-encoding@2`): then require that a `capture.render_animation@*` entry names the record's manifest digest (`sequence_not_journaled`) and that the manifest file is there with that digest (`sequence_missing`, `sequence_digest_mismatch`), and run `<compare> verify` on media, record, manifest and `--frames` with a timeout (`picture_mismatch`; `comparison_not_run` if an option is not given or the program cannot be started). Report `segment_not_journaled`, `segment_missing`, `segment_digest_mismatch` (streamed SHA-256 of the segment file under `segments/`), `operation_not_allowed`, `bad_times`, `title_too_long`. Exit 0/1/2; RFC 8785 JSON report sorted by operation index.
>
> Acceptance tests under `fixtures/outr/video/` (`edl-ok`, `edl-foreign`, `edl-overlay`, `edl-tampered`, determinism) as listed in the spec.
>
> Constraints: no panics and no `unsafe`; deny `unwrap`, `expect`, `panic`, `todo`, `unimplemented`, `unreachable`; bounded parsing; no network; BTreeMap only; allowlisted dependency licences.

## Open questions

- REC-003 was amended and REC-006 to 008 were added on 2026-12-22 because the product has no video encoder (D-073). The purpose is unchanged: a file without a record, or with a record that the pictures do not bear out, stays an error. `built_in` was taken out, since the check in `fid-outreach` does not do this yet.
- The comparison is as strong as the limits in D-073. A reader of the package cannot repeat it without the frames; the replay of the journal makes them again on the same graphics adapter and driver.
- The encoder is an outside tool used by authors; its licence matters only if the project ships it, which this leaf does not.
- VIZ.CAPTURE.REC turns an agent's start request into a proposal for a human; videos are therefore recorded by people.

## Children

_Leaf: none._
