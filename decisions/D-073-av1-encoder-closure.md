---
id: D-073
title: AV1 encoder dependency closure and its two replaced crates
status: accepted
raised_by: VIZ.CAPTURE.VIDEO.ENCODE
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-073: AV1 encoder dependency closure and its two replaced crates

## Question

[VIZ.CAPTURE.VIDEO.ENCODE](../spec/viz/capture/video/encode/NODE.md) chooses AV1 in WebM with the `rav1e` crate. Does its dependency closure pass this repository's licence and advisory rules, and if not, what changes?

## Context

Checked on 2026-12-22 with `cargo deny --all-features check` (cargo-deny 0.22.3):

- `rav1e` 0.8.1 is BSD-2-Clause, on the allowlist. This was `[unverified]` in the leaf.
- It depends on `paste`, which is unmaintained (RUSTSEC-2024-0436, not a vulnerability). `deny.toml` has no exception for it, and [D-051](D-051-gpu-driven-visibility-buffer-and-rt.md) already treats that advisory as a reason to leave a dependency out.
- For its own fuzzing builds (`cfg(fuzzing)`) it names `libfuzzer-sys`, whose licence includes NCSA, which is not on the allowlist. No build of this workspace compiles it, but the licence check reads every configuration.
- Without its assembly feature it needs no assembler at build time and is slow (measured below).

## Options

| Option | For | Against |
|---|---|---|
| Add an advisory exception and allow NCSA | No code change | Widens two gates; the allowlist changes only in its own PR with a second maintainer |
| Replace the two crates in this workspace | The gates stay as they are; the unmaintained code is not built | Two small crates to keep under `vendor/` |
| Another encoder | May avoid both | Other AV1 encoders are C libraries behind `unsafe` bindings, or young forks with little use |
| Another codec | Faster encoders exist | H.264 and H.265 are excluded by D-001's policy; no maintained permissive Rust VP9 encoder was found [unverified] |

## Decision

Under [D-052](D-052-autonomous-zero-human-bottlenecks.md), use `rav1e` 0.8.1 with default features off and `threading` on, only in `fid-capture-video`, and replace two crates through `[patch.crates-io]`:

- `vendor/paste` exports the three macros of `pastey` (MIT OR Apache-2.0), the maintained fork. No code of `paste` is built.
- `vendor/libfuzzer-sys` is empty. Building this workspace with `--cfg fuzzing` and `fid-capture-video` in the graph would therefore fail, which is intended.

`deny.toml` and the SPDX allowlist do not change. **For the reviewer:** the second replacement satisfies the licence gate by removing a crate that is never compiled, not by a licence decision. If you prefer an explicit exception, take the first option for that crate and delete `vendor/libfuzzer-sys`.

Whether AV1 is royalty-free in practice stays `[unverified]`, as the leaf says.

## Consequences

- Speed on a 4-core cloud machine with half of the cores, unoptimised tests around an optimised encoder: 2.1 frames per second for 1920x1080 in the `realtime` preset. REQ-VIZ.CAPTURE.VIDEO.ENCODE-005 asks for 30 on the reference profile. It is **not met here** and has not been measured on the reference profile. Live capture has to lower its rate (`VIZ.CAPTURE.VIDEO.READBACK`), use the assembly feature (needs `nasm` in the build), or use a hardware encoder.
- Frames that already exist, such as a turntable, are encoded offline and are not affected.
- When `rav1e` drops `paste`, delete `vendor/paste` and its patch line.
