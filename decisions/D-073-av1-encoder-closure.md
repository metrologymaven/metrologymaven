---
id: D-073
title: Which AV1 encoder may be linked and by which route
status: accepted
raised_by: VIZ.CAPTURE.VIDEO.ENCODE
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-073: Which AV1 encoder may be linked and by which route

## Question

[VIZ.CAPTURE.VIDEO.ENCODE](../spec/viz/capture/video/encode/NODE.md) chooses AV1 in WebM with the `rav1e` crate. That crate does not pass this repository's advisory and licence gates as they are. Which encoder is used, and by which route? Every route either changes a gate, leaves something outside it, or trusts a young dependency.

## Context

Checked on 2026-12-22. An implementation with `rav1e` 0.8.1 exists in commit 66e560c50 and encoded the draft of video 1. It made the gates pass by replacing two crates through `[patch.crates-io]`. The review rejected that: the vendoring check allows no such crates, and the replacements answered the gates without the decision that the gates ask for. The encoder has been taken out. `fid-capture-video` keeps the interface (`SegmentEncoder`), and a host hands an encoder in with `Composition::with_video_encoder`. Without one, `--video-fps` is refused.

- `rav1e` 0.8.1 (June 2025, BSD-2-Clause) is the newest release. It needs `paste`, a procedural macro that is unmaintained ([RUSTSEC-2024-0436](https://rustsec.org/advisories/RUSTSEC-2024-0436.html), not a vulnerability). It runs while the encoder is compiled and is not in the finished program. Correction to earlier versions of this record: `cargo deny` with this repository's `deny.toml` does not reject it, because an unmaintained crate counts only as a direct dependency there. It is rejected with `unmaintained = "all"`.
- For its own fuzzing builds only (`cfg(fuzzing)`) it names `libfuzzer-sys`, whose licence expression includes NCSA, which is not on the allowlist. The licence check reads every configuration and rejects it. It is not compiled: `cargo tree -e normal,build -i libfuzzer-sys` prints nothing for the build of the tool, it appears only with `--target all`, and no file of it is in the build folder (checked on 2026-12-22, Linux x86-64).
- The unreleased main branch of `rav1e` uses the maintained fork `pastey` instead of `paste`. A backport to the 0.8 releases is proposed upstream (pull request 3481, open). Both still name `libfuzzer-sys`.

## Options

| Option | For | Against |
|---|---|---|
| A. The encoder as a separate tool workspace that is never shipped | The product's dependency graph stays clean | `cargo deny`, the workspace lints and tests, the layer rules and the lock-file review run on the root workspace only, so none of them looks at it unless CI is extended. Recording inside the product stays impossible. A way to attach a segment from outside to the journal has to be designed |
| B. An explicit exception with an expiry date in `deny.toml`, in its own PR: NCSA for `libfuzzer-sys` | Honest and visible; the encoder is the established one; the code exists | Loosens a gate; the licence allowlist needs a second maintainer |
| C1. Wait for a `rav1e` release with `pastey` | Removes the unmaintained crate | No date. The licence exception for `libfuzzer-sys` is still needed |
| C2. `rav1r` 0.1.1 (BSD-2-Clause) | A fork of `rav1e` whose published dependencies name neither crate | First published in November 2026, two versions, about 560 downloads. Not built or measured here |
| C3. `heifer-av1-enc` 1.9.0 (MIT OR Apache-2.0) | One dependency, its own decoder; names neither crate | Described by its author as an encoder for AVIF images and image sequences, so its use for video is uncertain.  First published in December 2026, twelve versions in two weeks. Not built or measured here |
| D. No encoder: frames are exported and FFmpeg encodes them, as `content/videos/PROCEDURE.md` already does for playback files | Nothing new to link | The published file is then not a journaled segment. The site gate would have to check it frame by frame instead of by digest |

Not eligible: `zenrav1e` and `zenav1-svt` (AGPL-3.0 or commercial). SVT-AV1 and libaom are C libraries; their bindings need a C toolchain and `unsafe` code.

## Decision

Accepted on 2026-12-22 under [D-052](D-052-autonomous-zero-human-bottlenecks.md), by the coordinating session: option A, after the model of D-075. No gate and no line of `deny.toml` changes.

1. **Role.** `tools/video-encode` makes the project's own videos from frames that the product rendered and exported. It is a package with its own `[workspace]` table and its own `Cargo.lock`. It is in no package that we ship, and no crate of the root workspace may depend on it or on `rav1e`.
2. **The product encodes no video.** `fid capture render-animation --video-fps` keeps answering `NoVideoEncoder`, and recordings of viewport video have no encoder. That waits for an encoder that passes the gates without an exception. Candidates to watch: `rav1r` and `heifer-av1-enc` (options C2 and C3), and a `rav1e` release without both crates.
3. **Pin.** `rav1e` is required as `=0.8.1` without default features, so without assembly code, and the lock file is committed. A new version is a new review.
4. **Proof instead of trust.** The tool checks the digest of every frame before it encodes, decodes the finished file with `dav1d`, and compares every picture with its frame. At least 40 dB in every picture, and in no small block a mean difference above 12 of 255 steps of brightness (8 by 8 pixels), 20 steps of brightness (4 by 4 pixels) or 8 steps of either colour (8 by 8 pixels). The first block and every other key frame must begin with exactly the sequence header that the encoder writes for these settings, and a block is marked as a key frame exactly when it holds one, with a key frame behind it: a player takes the colours from it, and the decoder in this check does not say what it claims. Every block of the file must hold one shown picture and nothing else, and the rest of the file must be the bytes that the tool writes. It writes no file that fails. The first version had only the 40 dB and the first block limit; an independent review got exchanged legend colours and a frozen video past it, and both are tests now. A second review changed the colour description in the header of the first block; that is a test as well. A third hid another header behind a size that a decoder reads in another way than the check did, which showed other colours in a browser, and a broken picture that is not shown, at which a browser stops. Sizes now have one form, tiles are taken only behind their frame, any complaint of the decoder refuses the file, and a frame header that names another size to be shown in does too. No limit was ever raised: when a real video did not meet one, the quality was. The 300 frames of video 1 at 1920x1080 now measure 56.7 dB at worst and worst blocks of 5.0, 10.8 and 4.4, in a file of 4.6 MB, made in five to twelve minutes on a four-core machine.
5. **Two levels.** The comparison above needs the frames, so it runs where the video is recorded, and its result goes into `encoding.json` with the digests of the frames, the file and the build of the tool. The tool also writes `reference.png`, a small picture of every frame. CI decodes the published file and compares it with those: the mean colour and the contrast of small squares, 10 by 10 pixels in a video of 1920 by 1080, each to 3 of 255 steps (REQ-OUTR.CONTENT.VIDEO.REC-010). It uses `dav1d` from the distribution and never builds the encoder. The site build itself starts this comparison for every video it is about to publish and stops without it, so an invented record cannot take the place of the comparison with the small pictures. The numbers in the record stay a statement: nobody can measure them again without the frames.
6. **Said in public.** The page of such a video says that every frame comes from Metrology Maven, that the file was compressed with `rav1e`, a separate tool, that the comparison with the whole frames is a statement of its record, and what the reduced one finds.

**Known limit: what does not look at this tool.** The root workspace, its `Cargo.lock` and its CI jobs do not see this package. So nothing automatic does any of the following for it: licence and advisory checks (`cargo deny`), notice of a new advisory for one of its dependencies, clippy, tests, formatting, the layer rules, and the review of lock-file changes. Whoever changes the tool runs them by hand:

```sh
cargo deny --config deny.toml --manifest-path tools/video-encode/Cargo.toml check
cargo clippy --locked --manifest-path tools/video-encode/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path tools/video-encode/Cargo.toml
```

On 2026-12-22 the first command reported advisories, bans and sources as ok, and one licence error: NCSA for `libfuzzer-sys`, as described above. It is not waived anywhere; it is the reason why the tool stands outside. The licences of what is compiled are all on the allowlist.

**What is compiled.** Counted on 2026-12-22 for Linux x86-64 from `cargo tree -e normal,build` and the sources of the locked versions: 59 third-party crates. 33 of them have `unsafe` code outside comments, tests, benches and examples; `rav1e` itself has about 320 places. 14 have a build script, which runs while the tool is built, and 9 are procedural macros, which run then as well. No C is compiled: `rav1e` and `av-scenechange` name a C compiler and NASM as optional build dependencies and carry assembly files, but the features that use them are off, and neither program is in the dependency tree. None of this code was read line by line. It runs on the machine of whoever makes a video, with that person's rights, on frames of our own; the finished file is judged by the check above and not by trust in this code.

**How to drop it.** Delete `tools/video-encode` and mark this record superseded. Reasons to do so include an encoder inside the product, or an advisory for `rav1e` or one of its dependencies.

## Consequences

- **Publishing.** `fid-outreach video-package` accepts a cut either of a segment that `capture.attach_segment` put into the journal, or of a file from this tool whose frame sequence is in the journal, after it had this tool compare them (REQ-OUTR.CONTENT.VIDEO.REC-006 to 010).
- A crate of the root workspace cannot depend on the tool by mistake: Cargo refuses the whole workspace with "multiple workspace roots found" (tried on 2026-12-22), and every CI job with it. A direct dependency on `rav1e` would be stopped by the licence check.
- Speed: without assembly code `rav1e` encoded 1920x1080 at 3.1 frames per second in its fastest preset on a four-core cloud machine. `VIZ.CAPTURE.VIDEO` asks for 30 for live capture, so this tool is no answer to that.
- Whether AV1 is royalty-free in practice stays `[unverified]`, as the leaf says.
