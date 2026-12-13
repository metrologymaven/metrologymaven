---
id: D-062
title: In-house SHA-256 implementations for digests of non-secret data
status: accepted
raised_by: Review of PR 761 (fid-canon, fid-render, fid-solv SHA-256)
blocks: []
decide_by: 2026-12-13
updated: 2026-12-13
---

# D-062: In-house SHA-256 implementations for digests of non-secret data

**Status: ACCEPTED 2026-12-13, autonomous under founder delegation and D-052.**

## Question

The workspace has four hand-written FIPS 180-4 SHA-256 implementations instead of only the `sha2` crate. Should they stay, and under what rules?

The four are:
- `fid-kci` (`src/kci/sha256.rs`), the kernel layer's digest.
- `fid-canon` (`src/sha256.rs`): a single-stream hasher and a 4-wide batch hasher, added for the P1 vertical-slice timing target (commit 9ff3def23).
- `fid-render` (`FastSha256` in `src/scene/proj.rs`), a streaming hasher for scene digests.
- `fid-solv` (`Sha256Sink` in `src/cert/ct/wire.rs`), a streaming hasher for certificate digests.

Out of scope: two private SHA-1 copies in `fid-geo-cad` and `fid-scan-cloud`, used only to build UUIDv5 identifiers.

## Context

- **They carry security weight.** The in-house hashes digest non-secret data, but those digests also feed signature and integrity checks:
  - **`fid-pkg`:** the package writer hashes members and the manifest with `fid_canon::digest_bytes`. The manifest digest is the subject of the signed statement, and the reader verifies the manifest, `statement.json` and every member with `fid_canon::digest_batch`. `fid-sign-core` binds the DSSE envelope to that fid-canon statement digest.
  - **`fid-journal`:** chain heads and checkpoint digests come from `fid-canon`, and TRUST signs the checkpoint bytes that contain them.
  - **`fid-bus` egress:** only bytes that hash, under `fid-canon`, to the approved digest are sent.

  A wrong digest or a collision in these implementations would weaken those checks. For package manifests and journal chains, the writer and the verifier both use `fid-canon`, so a systematic bug would agree with itself and go unnoticed. The differential tests below are therefore security tests, not just regression tests.
- **No secret-keyed uses.** No in-house hasher is part of a keyed or secret-dependent construction:
  - `fid-ctrl`'s HMAC-SHA256 uses `hmac` with `sha2`.
  - Signing uses `ed25519-dalek` and `p256`.
  - Key fingerprints and the DSSE payload hash use `sha2`.
  - No in-house type implements the `digest` traits, so none can be plugged into `hmac` or `hkdf`.
- **Why not `sha2` everywhere.** For two of the four, layering is the reason: `fid-kci` and `fid-solv` are kernel crates under KNP-1 (`layers.toml`) and keep a short dependency list. `fid-canon` (layer model) and `fid-render` (layer viewer) could use `sha2`; `fid-canon` has its own for speed, the batch hasher in particular.
- **The chain of evidence:**
  - **`fid-kci` is the anchor.** It is tested against:
    - the FIPS 180-4 examples (including one million `a`) and two published NIST CAVP samples (`fixtures/man/sha256-cavp-v1/fips180-examples.txt`);
    - CAVP-format short and long messages whose digests come from Python `hashlib` (`fixtures/man/make_kci_fixtures.py`; these are not NIST's files);
    - `sha2` (test-only), for every length 0..=300 and every split point.
  - **`fid-render` and `fid-solv`** are tested against `fid-kci` across message lengths and streaming chunk sizes.
  - **`fid-canon`** is tested against `sha2`: the single-stream hasher for every length 0..=260 plus large inputs, and the batch hasher across batch sizes and lane positions.
- **An unused dependency.** `fid-canon` listed `sha2` under `[dependencies]` but used it only in `#[cfg(test)]` code.

## Options

| Option | For | Against |
|---|---|---|
| A. Replace all four with `sha2` | One vetted implementation | Breaks the kernel layering rule for `fid-kci` and `fid-solv`; loses `fid-canon`'s batch hasher that meets the P1 target. For `fid-canon` and `fid-render` alone it would be possible. |
| B. **Keep them, under the rules below; move `fid-canon`'s `sha2` to dev-dependencies** (Accepted) | Layering and speed kept; every implementation is tied by a test chain to `sha2` and the published FIPS 180-4 examples | Four copies to maintain, each a security-relevant component |
| C. Keep them with no rules | No work | A fifth copy could appear untested, or a copy could become part of a keyed construction |

## Decision

1. **Never part of a keyed or secret-dependent construction.** An in-house SHA-256 is never a building block of a MAC, a key derivation or a password hash. The in-house types must not implement the `digest` traits. Keyed use is a review-checklist item.
2. **Every implementation is tested against a reference.** Each in-house implementation has a differential test against `fid-kci` or the `sha2` crate. The test covers every message length from 0 to at least 260 bytes (all padding boundaries through four blocks). A streaming hasher is also tested across several chunk sizes, and a batch hasher across batch sizes and every lane position. A copy without such a test is a review blocker.
3. **No fifth copy without a decision.** `tools/tests/test_sha256_copies.py` fails if the SHA-256 round constant appears in any tracked Rust, JavaScript or TypeScript source outside these four files, or if a listed file no longer holds it.
4. **`sha2` in `fid-canon` is test-only.** It moves to `[dev-dependencies]`, so the product graph has no unused dependency.
5. **Consolidation is a follow-up.** `fid-render` could call `fid-canon`, and `fid-solv` could call `fid-kci`, leaving fewer copies. That is a separate change with its own timing check.

A related weak test exists before this decision: `fid-pkg`'s `reader/sha256x4.rs` test `matches_sha2_across_block_boundaries_and_batch_sizes` compares against `fid-canon`'s own single-stream hasher, not `sha2`. That is a follow-up fix.
