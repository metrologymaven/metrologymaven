---
id: D-062
title: In-house SHA-256 implementations for digests of non-secret data
status: accepted
raised_by: Review of PR 761 (fid-canon, fid-render, fid-solv SHA-256)
amends: []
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
- `fid-canon` (`src/sha256.rs`), with a single-stream and a 4-wide batch hasher, added for the P1 vertical-slice timing target.
- `fid-render` (`FastSha256` in `src/scene/proj.rs`), a streaming hasher for scene digests.
- `fid-solv` (`Sha256Sink` in `src/cert/ct/wire.rs`), a streaming hasher for certificate digests.

## Context

- **What they hash:** canonical JSON, journal entries, kernel outputs, scenes and solver certificates. All of this is non-secret data, and the digests identify content.
- **Where secrets are handled:** keyed and secret uses go through vetted crates. `fid-ctrl` uses `hmac` with `sha2` for its HMAC-SHA256 proofs, and signing uses the ed25519 crates.
- **What a bug would do:** SHA-256 over public data has no secret-dependent timing to leak. An implementation bug would give a wrong digest. Every consumer checks digests against values computed elsewhere, and the tests compare implementations, so such a bug shows up as a mismatch rather than going unnoticed.
- **Why the kernel crates have their own:** they follow KNP-1 (`layers.toml`) and keep their dependencies to a short list, so they cannot take `sha2` as a normal dependency.
- **The chain of evidence:**
  - `fid-kci` is tested against the NIST CAVP short- and long-message vectors and the FIPS 180 examples (`crates/fid-kci/tests/kci.rs`), and against `sha2` as a test-only dependency.
  - `fid-render` and `fid-solv` are tested against `fid-kci` across message lengths and chunkings.
  - `fid-canon` is tested against `sha2` across padding lengths and chunkings.
- **An unused dependency:** `fid-canon` listed `sha2` under `[dependencies]` but used it only in `#[cfg(test)]` code.

## Options

| Option | For | Against |
|---|---|---|
| A. Replace all four with `sha2` | One vetted implementation | Breaks the kernel layers' dependency rule; loses `fid-canon`'s batch hasher that meets the P1 target |
| B. **Keep them, under the rules below; move `fid-canon`'s `sha2` to dev-dependencies** (Accepted) | Layering and speed kept; every implementation tied to the NIST vectors by a test chain | Four copies to maintain |
| C. Keep them with no rules | No work | A fifth copy could appear untested, or a copy could be used for a keyed purpose |

## Decision

1. **Allowed only for non-secret data.** An in-house SHA-256 may digest non-secret data only. It is never used for a MAC, a key derivation, password hashing or any input that holds a secret; those use vetted crates (`hmac`, `sha2`, the ed25519 crates).
2. **Every implementation is tested.** Each in-house implementation has a differential test against either `fid-kci`, which is anchored by the NIST CAVP vectors, or the `sha2` crate. The test covers every length across the padding boundaries (at least 0 to 130 bytes) and, for a streaming hasher, several chunkings. A new copy without such a test is a review blocker.
3. **`sha2` in `fid-canon` is test-only.** It moves to `[dev-dependencies]`, so the product graph has no unused dependency.
4. **Consolidation is a follow-up.** `fid-render` and `fid-solv` could call `fid-canon` or `fid-kci` where `layers.toml` allows it, leaving fewer copies. That is a separate change with its own timing check.
