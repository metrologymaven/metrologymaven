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
built_in: [fid-outreach]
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

The written procedure for recording a project video with the platform's own capture commands, and the edit list that is the only allowed way to cut a recording: cuts of the platform's own pictures and plain title cards, nothing composited from outside the platform. A cut is taken either from a video segment attached in the recording's journal, or from a file that `tools/video-encode` made of a frame sequence in that journal (D-073). A check confirms this for every source in an edit list. For a file of `tools/video-encode` it also confirms that the published file is that very file, so no picture gets in that the platform did not make. For cuts of journaled segments that are encoded again, the last step stays with the person who edits and is not checked (see Open questions).

## Scope

**In:** the recording procedure page; the `edit.toml` edit-list format; the `video-edl` check.
**Out:** the capture commands, segment format and view track (`VIZ.CAPTURE`); captions and transcripts (`OUTR.CONTENT.VIDEO.CAP`); the published package and hosting (`OUTR.CONTENT.VIDEO.PKG`); encoding tools (a pinned encoder chosen by the procedure, used outside the product).

## Requirements

- **REQ-OUTR.CONTENT.VIDEO.REC-001** The procedure shall instruct authors to record with `capture.start_recording` and `capture.stop_recording` on a published example project and to export segments, view track and journal with `capture.export_media` into an approved local export root.
- **REQ-OUTR.CONTENT.VIDEO.REC-002** An edit list shall contain only `cut` operations (a segment digest with start and end times in seconds) and `title` operations (plain text and a duration of at most 10 s), in playback order.
- **REQ-OUTR.CONTENT.VIDEO.REC-003** If a `cut` names a digest that is neither attached by a `capture.attach_segment` entry in the package's journal nor the media digest of an encoding record in the package, or whose file is missing or hashes differently, then the check shall report an error naming the operation.
- **REQ-OUTR.CONTENT.VIDEO.REC-006** If a `cut` names the media of an encoding record and the frame manifest of that record is not named by a `capture.render_animation` entry in the package's journal, or the manifest file is missing or hashes differently, then the check shall report an error naming the operation.
- **REQ-OUTR.CONTENT.VIDEO.REC-007** When a `cut` names the media of an encoding record and the frames are given, the check shall have the file decoded again and every decoded picture compared with the frame that the manifest names at that place, within the limits of D-073, and shall report an error naming the operation if a picture is missing, added, repeated, out of order or beyond a limit. The report shall name the SHA-256 of the program that compared them.
- **REQ-OUTR.CONTENT.VIDEO.REC-010** Where the frames are not given and a decoder is, the check shall instead decode the published file and compare the mean brightness, the mean colours and the spreads of brightness and of both colours of every cell of every picture with those of the small picture of its frame in the package, shall report the same error if a cell differs by more than 3 of 255 steps or a picture is missing, added or out of order, and shall say in its report that it is the reduced comparison.
- **REQ-OUTR.CONTENT.VIDEO.REC-008** If neither comparison could be made, because the frames, the comparing program or the decoder are not there, then the check shall report an error naming the operation that differs from the error for a wrong picture.
- **REQ-OUTR.CONTENT.VIDEO.REC-009** If a `cut` names the media of an encoding record, and the edit list holds anything else than this one cut over the whole length, or the published `media.webm` is not that media byte for byte, then the check shall report an error.
- **REQ-OUTR.CONTENT.VIDEO.REC-004** If an edit list contains any other operation kind, or a cut whose end is not after its start, then the check shall report an error naming the operation.
- **REQ-OUTR.CONTENT.VIDEO.REC-005** The check shall exit 0 with no errors, 1 with any error, and 2 on unreadable input.

## Acceptance criteria

- **AC-1** Given fixture `fixtures/outr/video/edl-ok` (a journal export with three attached segment digests, the three segment files and an edit list of two cuts and one title), when `fid-outreach video-edl --package edl-ok --json` runs, then it exits 0.
- **AC-2** Given fixture `fixtures/outr/video/edl-foreign` (a cut naming a digest not in the journal), when the check runs, then it reports `segment_not_journaled`.
- **AC-3** Given fixture `fixtures/outr/video/edl-overlay` (an `overlay` operation), when the check runs, then it reports `operation_not_allowed`.
- **AC-4** Given fixture `fixtures/outr/video/edl-tampered` (a segment file changed after export), when the check runs, then it reports `segment_digest_mismatch`.
- **AC-6** Given fixture `fixtures/outr/video/edl-encoded` (a journal with one frame sequence, its manifest, a media file with its record, an edit list of one cut of it) and a stub program that ends with status 0, when `fid-outreach video-edl --package edl-encoded --frames <dir> --compare <stub> --json` runs, then it exits 0 and the report has the digest of the stub; without `--frames` or without `--compare`, or with a stub that ends with status 2 or runs past the timeout, it reports `comparison_not_run`; with a stub that ends with status 1 it reports `picture_mismatch`.
- **AC-7** Given that package with, in turn, the journal entry of the sequence removed, one byte of the manifest changed, the record removed, a second operation in the edit list, and another `media.webm`, when the check runs, then it reports `sequence_not_journaled`, `sequence_digest_mismatch`, `segment_not_journaled`, `encoding_not_whole` and `media_not_compared`.
- **AC-8** (by hand, with the real program and `dav1d`, because CI does not build `tools/video-encode`; see D-073) Given 24 frames, and files that the same encoder made of them with one left out, one added, one repeated in place of its neighbour, and two exchanged, each with a record edited to name the manifest of the 24 frames, when the check runs, then each is reported as `picture_mismatch`, and the file made of the right frames passes. `fixtures/outr/video/make_encoded.py check` does it all, for AC-10 too, with another colour in one region as a sixth case.
- **AC-9** Given `edl-encoded` and a stub decoder that writes, in turn, the pictures of the right frames, one left out, one added, one repeated, two exchanged, and one with another colour in one region, when the check runs with `--decoder <stub>`, then the first passes with `compared` = `reduced` and each other is reported as `picture_mismatch` without `compared`; a decoder that fails without a wrong picture, or runs past the timeout, gives `comparison_not_run`; one that complains although it ends well gives `picture_mismatch`; an edit list without a cut, or with a cut of a journaled segment beside an encoding record, gives `encoding_not_whole`; a changed or missing `reference.png` gives `reference_digest_mismatch` or `reference_missing`.
- **AC-10** (with the real `dav1d`) Given the files of AC-8, when the check runs with `--decoder <dav1d>`, then it reports the same as the full comparison.
- **AC-5** (determinism) Given AC-1 run twice, then the reports are byte-identical.

## Design

- **Command:** `fid-outreach video-edl --package <dir> [--frames <dir> --compare <program> | --decoder <dav1d>] [--timeout <s>] [--json]`. Project tooling; nearest class R0.
- **Edit list** (`edit.toml`): `version`, `[[op]]` with `kind = "cut"`, `segment = "sha256:<hex>"`, `start_s`, `end_s`; or `kind = "title"`, `text`, `duration_s`.
- **Journal input:** the exported journal (canonical JSON lines); the check reads only entries whose command ID starts with `capture.attach_segment@` and their segment digest field [unverified field name; fixed by VIZ.CAPTURE.VIDEO].
- **Files of a package with an encoding:** `media.webm` (the compared file, no `segments/`), `encoding.json`, `reference.png`, and the frame manifest as `viewtrack/animation.json`, as `site/videos.py` already expects.
- **Encoding record:** `encoding.json`, format `video-encoding@3`, as `tools/video-encode` writes it: digest of the media, digest of the frame manifest, digest of the reference, frame rate, digest of the encoder's build, and what the comparison measured. A record is a statement and never proof: it only says what to compare.
- **Comparison:** the check starts `<program> verify --manifest <file> --frames <dir> --media <file> --record <file>`, with a timeout (`--timeout`, default 3600 s). Exit status 0 is agreement, 1 a wrong file, and anything else a comparison that was not made. The option can name any program, so the check proves nothing to somebody who does not trust the person who ran it. The digest in the report says which program it was, and D-073 says how to build it. `fid-outreach` does not link the encoder or a decoder (D-073). The frames are too large for a package, so they are given beside it; the program checks each against the manifest, whose digest the journal has. `fid-outreach video-package` takes the same two options.
- **Reduced comparison:** `reference.png` has the small pictures of all frames, one below the other, made from the frames in the same run as the video. A picture is divided into 192 columns and as many rows as keep the cells square, 108 for 16:9, but no cell is smaller than 8 by 8 pixels. On the left of the small picture a cell has the mean colour of its pixels, on the right, in place of red, green and blue, the mean distances of their brightness and of both colours from their means. Each value of a decoded picture may differ by 3 of 255 steps. Each picture must also be nearer to its own small picture than to those beside it. In a video of 1920 by 1080 a cell has 10 by 10 pixels. Found are, for example, 5 steps of grey over a whole cell, 30 steps in one pixel of sixteen, a fine pattern of 20 steps up and down, and fine stripes of two colours instead of their mean. In one frame of video 1 every exchange of the last digit of a count in the legend for another digit was found. A change that keeps mean and spread of every cell passes. Before that the file is taken apart as strictly as the tool does it (`fid-capture-video`, module `file`). `tools/video-encode` applies the same limits before it writes a file, so it writes none that this comparison refuses.
- **Which one where:** the full comparison runs on the machine that records. CI has neither the frames nor the encoder and runs the reduced one. `reference.png` comes from the same person and run as the video, so the reduced comparison shows that file and reference belong together, not that the reference shows the journaled frames: a wrong video with a reference made from the same wrong pictures passes. That stays a statement of the record, and the page and the output of the check say so.
- **Procedure page:** `content/videos/PROCEDURE.md`: example project, recording settings (1920x1080, 30 fps), export, edit list, encode with the pinned encoder, then captions and packaging.
- **Errors:** findings `segment_not_journaled`, `sequence_not_journaled`, `sequence_missing`, `sequence_digest_mismatch`, `picture_mismatch`, `reference_missing`, `reference_digest_mismatch`, `reference_mismatch`, `comparison_not_run`, `encoding_not_whole`, `media_not_compared`, `segment_missing`, `segment_digest_mismatch`, `operation_not_allowed`, `bad_times`, `title_too_long`; fatal `InputUnreadable`.
- **Determinism:** D0.
- **Crate:** `fid-outreach`, module `video_edl`.

## Test fixtures

Synthetic exported journals and small byte files standing in for segments under `fixtures/outr/video/`. CC-BY-4.0.

## Build prompt

> (1) Write `content/videos/PROCEDURE.md`, a short procedure for recording a project video: open a published example project; start recording with `capture.start_recording`, stop with `capture.stop_recording`; export segments, view track and journal with `capture.export_media` into an approved local export root; write an `edit.toml` edit list; encode with the pinned encoder named in the procedure; then add captions and package. Only cuts of recorded segments and plain title cards are allowed.
>
> (2) Build `fid-outreach video-edl --package <dir> [--frames <dir> --compare <program> | --decoder <dav1d>] [--timeout <s>] [--json]` in the Rust outreach tooling crate `fid-outreach`. Parse `edit.toml` (`version`; `[[op]]` of `kind = "cut"` with `segment = "sha256:<hex>"`, `start_s`, `end_s`, or `kind = "title"` with `text` and `duration_s <= 10`). Read the exported journal and collect segment digests from `capture.attach_segment@*` entries. A cut may also name the media digest of the package's `encoding.json` (`video-encoding@3`): then require that a `capture.render_animation@*` entry names the record's manifest digest (`sequence_not_journaled`) and that the manifest file is there with that digest (`sequence_missing`, `sequence_digest_mismatch`), and run `<compare> verify` on media, record, manifest and `--frames` with a timeout (status 1: `picture_mismatch`; an option not given, the program not started, another status or a timeout: `comparison_not_run`). With `--decoder` and no frames, run the reduced comparison of the Design with `reference.png` instead. Such a cut must be the only operation and cover the whole length (`encoding_not_whole`), and `media.webm` must be that file (`media_not_compared`). Only when every picture passed, report `compared` (`full` or `reduced`) and the SHA-256 of the program as `compared_by`. Report `segment_not_journaled`, `segment_missing`, `segment_digest_mismatch` (streamed SHA-256 of the segment file under `segments/`), `operation_not_allowed`, `bad_times`, `title_too_long`. Exit 0/1/2; RFC 8785 JSON report sorted by operation index.
>
> Acceptance tests under `fixtures/outr/video/` (`edl-ok`, `edl-foreign`, `edl-overlay`, `edl-tampered`, `edl-encoded` with stub programs for AC-6, AC-7 and AC-9, determinism) as listed in the spec.
>
> Constraints: no panics and no `unsafe`; deny `unwrap`, `expect`, `panic`, `todo`, `unimplemented`, `unreachable`; bounded parsing; no network; BTreeMap only; allowlisted dependency licences.

## Open questions

- REC-003 was amended and REC-006 to 010 were added on 2026-12-22 because the product has no video encoder (D-073). The purpose is unchanged: a file without a record, or with a record that the pictures do not bear out, stays an error. The check in `fid-outreach` was built after them.
- The comparison is as strong as the limits in D-073. A reader of the package cannot repeat it without the frames; the replay of the journal makes them again on the same graphics adapter and driver.
- `fid-outreach` reads which segment or sequence a journal entry names and does not check the hashes of the journal. A journal that somebody has rebuilt or typed, with the right digests in it, passes this check. `site/videos.py` recomputes the chain and the commitments, but a rebuilt journal can have those right too. Only the replay on a release (`OUTR.CONTENT.REPRO.RUN`) shows that the commands give these frames, and only a signature that this person recorded them.
- When cuts of journaled segments are joined and encoded with an outside program, as `content/videos/PROCEDURE.md` describes, no check compares `media.webm` with the segments. `site/videos.py` accepts only one whole segment, byte for byte, so such a video cannot be published on the site today.
- The encoder is an outside tool used by authors; its licence matters only if the project ships it, which this leaf does not.
- VIZ.CAPTURE.REC turns an agent's start request into a proposal for a human; videos are therefore recorded by people.

## Children

_Leaf: none._
