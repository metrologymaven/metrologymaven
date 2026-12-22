---
id: D-073
title: Which AV1 encoder may be linked and by which route
status: open
raised_by: VIZ.CAPTURE.VIDEO.ENCODE
blocks: [VIZ.CAPTURE.VIDEO.ENCODE, VIZ.CAPTURE.VIDEO.PIPE]
decide_by: 2027-01-31
updated: 2026-12-22
---

# D-073: Which AV1 encoder may be linked and by which route

## Question

[VIZ.CAPTURE.VIDEO.ENCODE](../spec/viz/capture/video/encode/NODE.md) chooses AV1 in WebM with the `rav1e` crate. That crate does not pass this repository's advisory and licence gates as they are. Which encoder is used, and by which route? The answer needs the owner, because every route either changes a gate, leaves something outside it, or trusts a young dependency.

## Context

Checked on 2026-12-22. An implementation with `rav1e` 0.8.1 exists in commit 66e560c50 and encoded the draft of video 1. It made the gates pass by replacing two crates through `[patch.crates-io]`. The review rejected that: the vendoring check allows no such crates, and the replacements answered the gates without the decision that the gates ask for. The encoder has been taken out. `fid-capture-video` keeps the interface (`SegmentEncoder`), and a host hands an encoder in with `Composition::with_video_encoder`. Without one, `--video-fps` is refused.

- `rav1e` 0.8.1 (June 2025, BSD-2-Clause) is the newest release. It needs `paste`, which is unmaintained ([RUSTSEC-2024-0436](https://rustsec.org/advisories/RUSTSEC-2024-0436.html), not a vulnerability).
- For its own fuzzing builds only (`cfg(fuzzing)`) it names `libfuzzer-sys`, whose licence expression includes NCSA, which is not on the allowlist. Nothing here compiles it, but the licence check reads every configuration.
- The unreleased main branch of `rav1e` uses the maintained fork `pastey` instead of `paste`. A backport to the 0.8 releases is proposed upstream (pull request 3481, open). Both still name `libfuzzer-sys`.

## Options

| Option | For | Against |
|---|---|---|
| A. The encoder as a separate tool workspace that is never shipped | The product's dependency graph stays clean | `cargo deny`, the workspace lints and tests, the layer rules and the lock-file review run on the root workspace only, so none of them looks at it unless CI is extended. Recording inside the product stays impossible. A way to attach a segment from outside to the journal has to be designed |
| B. Two explicit exceptions with an expiry date in `deny.toml`, in their own PR: RUSTSEC-2024-0436 for `paste`, and NCSA for `libfuzzer-sys` | Honest and visible; the encoder is the established one; the code exists | Loosens two gates; the licence allowlist needs a second maintainer |
| C1. Wait for a `rav1e` release with `pastey` | Removes the advisory without an exception | No date. The licence exception for `libfuzzer-sys` is still needed |
| C2. `rav1r` 0.1.1 (BSD-2-Clause) | A fork of `rav1e` whose published dependencies name neither crate | First published in November 2026, two versions, about 560 downloads. Not built or measured here |
| C3. `heifer-av1-enc` 1.9.0 (MIT OR Apache-2.0) | One dependency, its own decoder; names neither crate | Described by its author as an encoder for AVIF images and image sequences, so its use for video is uncertain.  First published in December 2026, twelve versions in two weeks. Not built or measured here |
| D. No encoder: frames are exported and FFmpeg encodes them, as `content/videos/PROCEDURE.md` already does for playback files | Nothing new to link | The published file is then not a journaled segment. The site gate would have to check it frame by frame instead of by digest |

Not eligible: `zenrav1e` and `zenav1-svt` (AGPL-3.0 or commercial). SVT-AV1 and libaom are C libraries; their bindings need a C toolchain and `unsafe` code.

## Recommendation

B, limited to this one crate and dated, because `rav1e` is the established encoder and its upstream already works on the first of the two exceptions. C2 avoids both exceptions, but trades two known and harmless findings for trust in a six-week-old fork with few users; it is worth a trial only if somebody reviews its difference from `rav1e` and it passes the tests of commit 66e560c50 (300 frames, decoded by `dav1d`, at least 35 dB). Not the replaced crates.

## Decision

Open.

## Consequences

- Until this is decided no build can encode video. Frames, screenshots, export, recordings and verification do not need it.
- Speed is a separate problem. `rav1e` without assembly code encoded 1920x1080 at 3.1 frames per second on a four-core cloud machine; `VIZ.CAPTURE.VIDEO` asks for 30 for live capture.
- Whether AV1 is royalty-free in practice stays `[unverified]`, as the leaf says.
