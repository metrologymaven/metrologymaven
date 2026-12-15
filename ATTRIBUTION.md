# Third-party assets (CONSTITUTION §8)

Every third-party asset in this repository: code ported from, or test material taken
from, a source the project does not own. Each entry gives the files, the licence (SPDX ID
where one exists) and the notice the licence asks us to keep. Add an entry in the same PR
that adds the asset.

## Code

### Sun fdlibm (via FreeBSD msun and musl)

- **Files:** `crates/fid-num/src/f/vendor/` (`trig.rs`, `rem_pio2.rs`, `inv_trig.rs`,
  `exp_log.rs`, `hypot_cbrt.rs`, `mod.rs`); provenance and changes in
  `crates/fid-num/src/f/vendor/VENDOR.md`.
- **What:** algorithms and coefficient tables of sin, cos, tan, argument reduction, asin,
  acos, atan, atan2, exp, log and cbrt (cbrt via FreeBSD `s_cbrt.c`, optimized by Bruce D.
  Evans), ported by hand to Rust.
- **Licence:** SPDX `SunPro`. Status: accepted by maintainer decision **D-040** (2026-11-18), a recorded clean-room exception limited to this directory.
- **Notice (kept in every file header):**

  > Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
  > Developed at SunPro, a Sun Microsystems, Inc. business.
  > Permission to use, copy, modify, and distribute this software is freely granted,
  > provided that this notice is preserved.

### musl libc

- **Files:** the same `crates/fid-num/src/f/vendor/` files (musl's versions of the
  functions above; `hypot` is musl's own algorithm).
- **Upstream:** <https://git.musl-libc.org/cgit/musl/tree/src/math>
- **Licence:** SPDX `MIT`. Status: accepted by maintainer decision **D-040** (2026-11-18), a recorded clean-room exception limited to this directory.
- **Notice:** "Copyright © 2005-2020 Rich Felker, et al." with the full MIT permission
  text, kept in every file header and in `VENDOR.md`.

### Clarabel.rs (interior-point conic solver)

- **Files:** `vendor/fid-clarabel/upstream/` (the pristine crates.io package clarabel 0.11.1,
  commit `25540f559592068d0c8a80e46ded1b21760212a1`), `vendor/fid-clarabel/patches/` and the
  patched crate `vendor/fid-clarabel/crate/` (fid-clarabel); audit record
  `vendor/fid-clarabel/AUDIT.toml` (KRN.SOLV.CONIC.VEND, KRN.SOLV.CONIC.PATCH).
- **Upstream:** <https://github.com/oxfordcontrol/Clarabel.rs>, by Paul Goulart and Yuwen Chen
  (University of Oxford).
- **Licence:** SPDX `Apache-2.0` (crates.io metadata, and the licence text in
  `vendor/fid-clarabel/upstream/LICENSE.md`, kept unchanged as `crate/LICENSE.md`). The patch
  files record every change file by file, and (Apache-2.0 section 4(b)) every modified or
  new file of `crate/` starts with the notice "Modified from Clarabel 0.11.1 by Metrology
  Maven; see vendor/fid-clarabel/patches/" and `crate/README.md` starts with a fork notice
  (patch 0009).
- **Notice:** upstream ships no NOTICE file; its `LICENSE.md` and `CITATION.bib` are kept in
  both trees.

### DMSC QIF 3.0 schema files

- **Files:** `crates/fid-qif-gen/xsd/qif3/QIFApplications/` and `QIFLibrary/` (22 XSD files,
  unchanged); origin, commit and renaming in `crates/fid-qif-gen/xsd/qif3/README.md`.
- **Upstream:** <https://github.com/QualityInformationFramework/qif-community>, by the Digital
  Metrology Standards Consortium (DMSC).
- **Licence:** SPDX `BSL-1.0`; text kept in `crates/fid-qif-gen/xsd/qif3/LICENSE.txt`.
- **Copyright:** the archive's `README` states that the copyright to all code files belongs to the
  Digital Metrology Standards Consortium.
- **Notice (kept in every file):** the file is part of QIF 3.0, an open standard, and must not be
  used to claim proprietary rights.

### Adobe Glyph List and Core 14 font metrics

- **Files:** `crates/fid-report/src/balloon/auto_text/glyphs.txt` (585 entries: glyph names, codes and
  widths, no outlines), written by `fixtures/rpt/balloon/auto/make_glyphs.py`.
- **Upstream:** <https://github.com/adobe-type-tools/agl-aglfn> (names) and the Adobe Core 14 AFM
  files (widths).
- **Licence of the names:** SPDX `BSD-3-Clause`:

  > Copyright 2002-2019 Adobe (http://www.adobe.com/).
  >
  > Redistribution and use in source and binary forms, with or without modification, are permitted
  > provided that the following conditions are met:
  >
  > Redistributions of source code must retain the above copyright notice, this list of conditions
  > and the following disclaimer.
  >
  > Redistributions in binary form must reproduce the above copyright notice, this list of
  > conditions and the following disclaimer in the documentation and/or other materials provided
  > with the distribution.
  >
  > Neither the name of Adobe nor the names of its contributors may be used to endorse or promote
  > products derived from this software without specific prior written permission.
  >
  > THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR
  > IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND
  > FITNESS FOR A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR
  > CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
  > DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
  > DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER
  > IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT
  > OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

- **Notice of the metrics** (the years of the seven files used, taken together):

  > Copyright (c) 1985, 1987, 1989, 1990, 1993, 1997 Adobe Systems Incorporated. All Rights
  > Reserved.
  >
  > This file and the 14 PostScript(R) AFM files it accompanies may be used, copied, and distributed
  > for any purpose and without charge, with or without modification, provided that all copyright
  > notices are retained; that the AFM files are not distributed without this file; that all
  > modifications to this file or any of the AFM files are prominently noted in the modified file(s);
  > and that this paragraph is not modified. Adobe Systems has no responsibility or obligation to
  > support the use of the AFM files.

  Changed here: the widths of seven of the files were put into one table, for these characters only.

## Test material

- **Statistical Reference Datasets (StRD), univariate summary statistics.**
  The numerical observations and certified values in
  `fixtures/rpt/stats/strd_univariate/` are from the US National Institute
  of Standards and Technology (NIST). The fixture includes source links.
  See [NIST reuse terms](https://www.nist.gov/copyrights-disclaimers).

- **Random123 Philox4x32-10 known-answer vectors** (D. E. Shaw Research): the first three
  rows of `fixtures/num/rng-philox-kat-v1.txt`, also in `fixtures/num/make_rng_fixtures.py`.
  Licence of the `kat_vectors` file: [unverified], pending D-038.
- **RFC 8785 (JSON Canonicalization Scheme) sample** in
  `fixtures/core/jrn/canon/vectors.json`. Terms of IETF document text and code
  components: [unverified], pending D-038.

- **Font subsets inside test PDFs** in `fixtures/rpt/balloon/auto/producers/`: characters of DejaVu
  Sans (Bitstream Vera licence, text in `LICENSE-DejaVu.txt` there) in all but two files, and of
  Computer Modern (American Mathematical Society, SPDX `OFL-1.1`, which leaves documents free) in
  `pdftex.pdf`.

## Fonts

The report fonts bundled in `crates/fid-report-pdf/assets/fonts/` (spec node
`RPT.OUTPUT.PDF.TEXT`, REQ-005) are **not** third-party: their outlines are original work
of the project, generated from the stroke skeletons in
`crates/fid-report-pdf/fontgen/make_fonts.py` with the Python standard library. They are
listed here because the spec requires every bundled font to appear in this file with its
licence. No third-party font, font tool or outline was used.

| File | Family | SPDX licence |
|---|---|---|
| `MavenReportSans-Regular.ttf` | Maven Report Sans, weight 400 | `MIT OR Apache-2.0` |
| `MavenReportSans-Bold.ttf` | Maven Report Sans, weight 700 | `MIT OR Apache-2.0` |
| `MavenReportMono-Regular.ttf` | Maven Report Mono, weight 400 | `MIT OR Apache-2.0` |
| `MavenReportMono-Bold.ttf` | Maven Report Mono, weight 700 | `MIT OR Apache-2.0` |

`fixtures/slice/sample-drawing.pdf` holds a copy of `MavenReportSans-Regular.ttf`, under the same licence.

The test fonts `fixtures/rpt/output/text/script-test.ttf` and `composite-test.ttf` come
from the same script and carry the same licence.

## Recording indicator

The disc icon and 5 by 7 glyphs in `crates/fid-capture/src/rec/indic.rs` are
original artwork for this project, licensed MIT OR Apache-2.0. The synthetic
capture layout and golden fixture are licensed CC-BY-4.0.
