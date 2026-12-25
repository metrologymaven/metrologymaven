---
id: D-068
title: Universal clean-room vendor format architecture for dimensional, surface, CT and CAD metrology
status: accepted
raised_by: Universal vendor format roadmap (Wave 6)
amends: [D-019, D-033, D-052, D-054]
blocks: []
decide_by: 2026-12-23
updated: 2026-12-25
---

# D-068: Universal clean-room vendor format architecture for dimensional, surface, CT and CAD metrology

## Question

How should Metrology Maven ingest open, industry-specific, and vendor-originated file formats across dimensional metrology, surface texture metrology, industrial X-ray CT, and extended B-rep CAD while preserving memory safety (`CONSTITUTION §8`), `C1`/`C2` determinism and provenance boundaries, `IO.RES` transcription integrity, and public/private licensing boundaries (`D-053`)?

## Context

Metrology Maven already ships bounded, zero-`unsafe` open-core readers for STEP (`fid-io-step`), IGES (`fid-io-iges`), QIF (`fid-qif`), DMIS (`fid-io-dmis`), E57 (`fid-io-e57`), LAS (`fid-io-las`), STL/PLY/OBJ/3MF (`fid-io-mesh`), Q-DAS AQDEF / PiWeb (`fid-io-res`), and 2D drawings (`fid-io-draw`), all unified under the `fid-io-reg` safe-read harness and `fid-io-plugin` sandbox contract.

Prior decisions narrowed core I/O scope:
- [D-019](D-019-native-cad-formats.md) restricted native CAD formats (including Parasolid and JT) to plugins (`REQ-IO.CAD-011`, `IO.CAD.XLATE.DESC`).
- [D-033](D-033-incumbent-format-admission.md) (amended by [D-052](D-052-autonomous-zero-human-bottlenecks.md) item 2) restricted core format support to open standards and dropped proprietary incumbent project readers (`MIG.SRC.REG`).
- [D-054](D-054-dimensional-metrology-scope-and-field-guide.md) item 3 placed Industrial X-ray CT (`GOM.CT.*`) and AFM/SPM/optical interferometry outside the core workspace unless re-admitted by a dedicated decision record addressing `C1`/`C2`, data-model extensions, and CI budgets.

Industrial metrology laboratories and shop floors routinely exchange measurements in additional open standards, publicly documented interchange containers, and vendor-originated formats across four domains:

- **Surface & optical metrology:** Open/ISO standards ISO 25178-71 `.sdf`, ISO 25178-72 `.x3p`, BCR-STM `.bcr`/`.bcrf`, Gwyddion `.gwy`; plus vendor-originated formats Digital Surf MountainsMap `.sur` `[unverified]`, Zygo MetroPro `.dat`/`.datx` `[unverified]`, Keyence `.vk3`/`.vk4`/`.vk6`/`.vk7` `[unverified]`, Alicona `.al3d` `[unverified]`, Sensofar `.plu`/`.plux` `[unverified]`, Bruker/Veeco Wyko `.opd`/`.asc` and NanoScope `.spm` `[unverified]`, Taylor Hobson `.prf` `[unverified]`, ISO 5436-2 softgauge `.smd`, `.s3d` `[unverified]`, Olympus LEXT `.ols`/`.lext` `[unverified]`, Nanofocus `.nms` `[unverified]`, and Park Systems PSIA `.tiff` `[unverified]`.
- **Dimensional CMM, scanner & engineering interchange:** Open/documented text & mesh standards Leica `.pts`/`.ptx`, DMIS Output `.dmo`, VDA-FS `.vda`, AutoCAD DXF `.dxf`, glTF 2.0/GLB/OFF, SpatialAnalyzer `.sa` ASCII `[unverified]`, PolyWorks `.pif` `[unverified]`; plus vendor inspection exports ZEISS CALYPSO (`chr`/`fet`/`hdr`) `[unverified]`, ZEISS GOM/ATOS (`.asc`/`.g3d`) `[unverified]`, Hexagon PC-DMIS (XML/Stats/ASCII) `[unverified]`, Quindos ASCII `[unverified]`, Mitutoyo MCOSMOS/Geopak (`.geo`/`.asc`) `[unverified]`, Nikon/Metris CAMIO (`.nfl`/`.npts`) `[unverified]`, Metrolog X4 (`.x4`) `[unverified]`, OGP Measure-X/Zone3 (`.rtn`) `[unverified]`, Creaform (`.csf`/`.xyz`) `[unverified]`, and FARO (`.xyz`; `.fls` closed binary magic-sniffer only).
- **Industrial X-ray CT:** Open volumetric container formats NRRD (`.nrrd`), MetaImage (`.mhd`/`.mha`), DICONDE / ASTM E2339 (`.dcm`), 16/32-bit TIFF stacks; plus vendor CT header/raw descriptors Volume Graphics (`.vgi` + `.raw`) `[unverified]`, Nikon XT (`.xtekct` + `.raw`) `[unverified]`, and ZEISS Metrotom (`.pcr`/`.vol`) `[unverified]`.
- **Extended B-rep CAD:** ISO 14306 JT container headers/segments, OpenCASCADE `.brep`, OpenNURBS `.3dm`, and publicly documented ASCII transmit structures for Parasolid `.x_t` `[unverified]` and ACIS `.sat` `[unverified]`.

## Options

| Option | For | Against |
|---|---|---|
| Link vendor C/C++ SDKs or DLLs via FFI | Fast initial coverage for a single OS | Violates CONSTITUTION §8 (`unsafe_code = "forbid"`), breaks cross-platform determinism and WASM, and introduces proprietary licence/NDA contamination |
| Keep all additional formats strictly external to core | Zero new core crates | Blocks universal clean-room lab interchange for ISO 25178 surface maps, volumetric CT, and common CMM/scanner exports |
| Admit four domain-scoped pure-Rust `services`-layer crates (`fid-io-surface`, `fid-io-vendor-dim`, `fid-io-ct`, `fid-io-cad-ext`) with strict clean-room, `C1`, `IO.RES`, and plugin boundaries | Zero `unsafe`, bounded memory/time via `fid-io-reg`, deterministic `D0` ingest digests, clean separation from kernel values of record, and explicit `fid-io-plugin` routing for closed/NDA binaries | Requires amending `D-019`, `D-033`, `D-052`, and `D-054`, maintaining hostile-input test suites, and follow-up spec updates |

## Decision

Under [D-052](D-052-autonomous-zero-human-bottlenecks.md), adopt the third option on 2026-12-23, amending `D-019`, `D-033`, `D-052` (item 2), and `D-054` (item 3) with the following binding rules:

1. **Four `services`-layer pure-Rust I/O crates.** Place universal clean-room readers in four workspace members assigned to `"services"` in `layers.toml`, each inheriting `[lints] workspace = true` (`unsafe_code = "forbid"`, zero `unwrap`/`expect`/`panic` in non-test code, `BTreeMap`/`BTreeSet` only):
   - `fid-io-surface`: clean-room decoders for areal height maps (`z(x, y)` in SI metres + spacing/invalid masks) and 2D stylus/optical profiles, plus surface format detection.
   - `fid-io-vendor-dim`: clean-room decoders for third-party CMM/optical inspection tables, gridded & registered scan clouds, and engineering geometry interchange.
   - `fid-io-ct`: clean-room volumetric X-ray CT header and raw/stack readers emitting canonical bounded voxel grids with SI voxel pitch.
   - `fid-io-cad-ext`: clean-room readers for open/documented B-rep & container formats (`.brep`, `.3dm`, ISO 14306 JT segment TOCs, and public ASCII `.x_t`/`.sat` subsets), while closed binary native CAD SDK formats remain plugin-only.
2. **Re-admission criteria satisfying `D-054` item 3 (`C1`/`C2`, data model, CI budgets):**
   - **`C1` / `C2` boundary:** All four crates live strictly in `"services"` and perform **I/O decoding and provenance capture only** — never values of record. Under `CONSTITUTION §1 C1`, any official ISO 25178-2 (`Sa`, `Sq`, `Sp`, `Sv`, `Sz`, `Ssk`, `Sku`), ISO 4287/21920 (`Ra`, `Rq`, `Rz`), GD&T, or CT wall-thickness/surface value of record MUST be evaluated in KNP-1 `kernel` crates (`fid-fit` and `fid-kernel` today; the surface crate `fid-surf` is only planned in `SURF`, and a kernel crate for CT has neither a node nor a name yet). Any quick summary statistics computed inside a `services` I/O crate are explicitly labelled non-record ingest previews (`interpretation: provisional` where unreviewed per `D-045`).
   - **`IO.RES` transcription integrity:** Third-party dimensional inspection result tables decoded by `fid-io-vendor-dim` (such as CALYPSO `chr`/`fet`/`hdr`, PC-DMIS stats/XML, DMIS Output `.dmo`) MUST carry `IO.RES` transcription semantics (`record_status: transcribed`, `UEC-0`) and MUST NEVER be represented as kernel-evaluated values of record (`REQ-IO.RES-001..005`). A decoder supplies only the values, units and verdict words of the file. The transcription record itself (source software, file digest, import time, `evaluation_basis`, mapped outcome, `dr:as-reported-by-source@1`) is built by `IO.RES.TRANS` when a result is imported; no decoder output enters a project without it. That record needs each value as the file wrote it (`IO.RES.TRANS.MODEL`), so a decoder must also keep the written text of a value before an import command may use it.
   - **Data-model extensions:** Readers normalize units to SI metres, leave the provenance record (`fid-io-reg::prov`) to the import command, which knows the source file, and map decoded payloads into clean canonical structs (areal height grids, 1D profiles, point/registered clouds, transcribed inspection records, bounded 3D voxel volumes, and B-rep/tessellation intermediates) compatible with downstream `fid-geo-types`, `fid-qif`, and kernel crates.
   - **CI & fixture budgets:** Every format test uses deterministic, clean-room synthetic byte buffers generated in-test or tiny fixtures (`<= 64 KiB` per format), keeping unit+hostile test execution under 2 seconds per crate and adding zero large binary blobs or external vendor files to git.
3. **Narrowing `D-019` and `D-033`/`D-052` (clean-room vs. plugin-only boundary).**
   - Publicly documented open standards, ASCII interchange dialects, and documented non-encrypted binary container formats may be parsed clean-room in these four core crates.
   - Closed, encrypted, obfuscated, or NDA-restricted vendor binary formats (such as FARO `.fls` and closed binary native CAD kernels) MUST NOT be reverse-engineered from NDA materials or parsed via FFI in core; core crates may perform magic-byte detection only and MUST route decoding to the sandboxed `fid-io-plugin` extension interface (`IO.REG.PLUGIN`).
   - A layout marked `[unverified]` above, and any other layout without a public document, is only detected. It is read once a document that anyone can check gives the layout. A published standard, manual, report or reference page is such a document; the reader names it.
   - What the document leaves open (a unit, the pitch, the order of rows, a sign) is stated by the caller, or marked `unverified` in the result, or the file is refused. It is never filled in silently. A table whose whole layout the caller states may be read without a document.
   - A forum post, a mail or a blog is a secondary description. A reader may rest on one only if every value, scale or direction that rests on it alone is named `unverified` in the metadata of the result, and if the file is refused when it states the same quantity twice and the two do not agree. Source code of another reader is never a source.
4. **Bounded safe-read contract (`fid-io-reg`, C6) & `D0` canonical ingest digest (`D-062`).**
   - Every reader enforces explicit byte, element, dimension, nesting, and allocation limits via `fid-io-reg::Limits`/`Budget`, wraps all file-derived strings in `fid-io-reg::UntrustedText`, returns typed positional errors (`IoError` or domain error carrying `Position`), and never panics on arbitrary hostile bytes.
   - Canonical ingest digests use `fid-kci::kci::Sha256` (one of the implementations that `D-062` keeps; `fid-canon` would do as well and adds no external crate either. `layers.toml` permits it, since `kernel < services`) over domain-separated canonical SI values (`-0.0` normalized to `+0.0`, `BTreeMap` key ordering).
5. **Mandatory per-format verification gate.** Every implemented format must ship with: (a) a deterministic test on synthetic bytes, written by hand or by a generator in the test, that verifies the decoded geometry or values and pins the canonical digest (a round trip is asked for only where a crate has a writer), and (b) a hostile-input suite covering truncation, overflowing dimensions, NaN/Inf payloads, invalid magic headers, and `Budget` limit enforcement.
6. **Formats that a node already owns stay with that node.**
   - DMIS output: `IO.DMIS.OUT` (crate `fid-io-dmis`) and the import command `IO.RES.TRANS.DMIS`. PTX: `IO.CLOUD.PTX` (planned crate `fid-io-cloud`). These nodes win: only their commands bring such a file into a project. The `.dmo` and `.ptx` decoders in `fid-io-vendor-dim` are for detection and a look at a file outside a project. When the owning leaf is built, they call its reader or are removed, so that main never keeps two readers of record for one format.
   - X3P and SDF: `SURF.IO` owns the import into `HeightMap@1` and `Profile@1`. It has no reader of its own yet; `fid-io-surface` is the reader that it calls.
   - Native CAD: `REQ-IO.CAD.XLATE-001` allows no native-format reader in the core distribution. Until a spec PR amends it, `fid-io-cad-ext` may only detect `.brep`, `.3dm`, JT, `.x_t` and `.sat`.
7. **Open and private parts (`D-053`).** All four crates belong to the public repository. None of the formats above is on the list of `D-053`, and no reader that the open apps need moves behind a paid service.
8. **What stays of `D-052` item 2.** That item chose open standards only, permanently, so that no licence or EULA question can arise. The maintainer asked for these readers on 2026-12-24; this record therefore widens the item to the vendor formats that rule 3 admits and keeps its aim: no vendor software or SDK is used, and no sample file or document whose licence or NDA forbids it. A format that needs one is left to a plugin.

## Consequences

- Follow-up spec PRs should update `IO.CAD.XLATE` (`REQ-IO.CAD.XLATE-001`, `REQ-IO.CAD-011`, `IO.CAD.XLATE.DESC`), `MIG.SRC.REG`, `SURF.IO` (which still leaves vendor formats to plugins), `IO.DMIS.OUT` and `IO.CLOUD.PTX` to reflect the narrowed clean-room vs. plugin-only partition established here.
- Each of the four crates (`fid-io-surface`, `fid-io-vendor-dim`, `fid-io-ct`, `fid-io-cad-ext`) is added incrementally in its own implementation PR with its corresponding `"services"` entry in `layers.toml`, independent of kernel performance optimization PRs.
- No copyrighted standards text is included in code, docs, or tests; standard designators and clause numbers are cited only.
