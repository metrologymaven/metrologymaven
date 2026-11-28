# DatumAlignFixture v1: datum-system alignment fixtures

Spec node `ALN.DATUM.SYS.FIXT` (REQ-ALN.DATUM.SYS.FIXT-001 to -004). Synthetic data, CC0-1.0.
Every point here is simulated: no value in this directory was measured on a machine (D-045).

- Generator: `crates/fid-align-solve/tests/datum_fixtures/` (test utilities of `fid-align-solve`),
  run by `crates/fid-align-solve/tests/datum_fixt.rs`. Rewrite the files after a deliberate
  change with `FID_DATUM_FIXT_WRITE=1 cargo test -p fid-align-solve --test datum_fixt`.
- Independent reference: `make_datum_fixtures.py` (stdlib Python). It writes `truths.txt`
  (the known transforms, expected free DoF, point counts and noise-free digests the Rust test
  compares against) and checks every committed file. `--check` fails on any difference.
- Readers: `ALN.DATUM.SYS.BUILD`, `ALN.DATUM.SYS.CMD` and `ALN.DATUM.ISO` tests. The validating
  reader is `datum_fixtures::load_dir` plus `datum_fixtures::validate`.

## Files

| File | Content |
|---|---|
| `corpus.json` | Index (`DatumAlignFixtureCorpus` v1): seed, the cases in order with their core digests, the corpus digest |
| `<case>.json` | One case (`DatumAlignFixture` v1) |
| `<case>.<label>.pts` | The simulated measured points of one datum feature |
| `truths.txt` | Reference values written by `make_datum_fixtures.py` |

Every file uses LF line endings, printable ASCII only, no byte order mark, and ends with one LF.

### JSON files

Canonical JSON: no whitespace, object keys in byte order, no duplicate keys, strings without
escape sequences, integers as JSON numbers (0 to 2^53 - 1), every real number as a string of
16 lowercase hex digits holding its IEEE-754 binary64 bits (so values are exact and the same on
every platform; `3f847ae147ae147b` is 0.01). Units are metres and radians.

`<case>.json` has exactly these keys (anything else is refused):

| Key | Value |
|---|---|
| `format`, `version` | `"DatumAlignFixture"`, `1`. Any other version is refused (`unsupported_version`). |
| `case` | Case name, `[a-z0-9_]{1,64}`; the file is `<case>.json` |
| `generator` | `"aln.datum.sys.fixt@1.0.0"` |
| `seed` | The corpus seed (1 to 2^53 - 1) |
| `data`, `license`, `units` | `"synthetic"`, `"CC0-1.0"`, `"m"` |
| `nominal_datums` | One to three datum features in precedence order (below) |
| `measured` | One entry per nominal datum, same order: `label`, `file` (`<case>.<label>.pts`), `count` (at least 200), `digest` (`sha256:` of the point file), `source` (always `"simulated"`) |
| `true_transform` | `maps` (`"nominal_to_measured"`), `rotation` (9, row-major), `translation_m` (3), `quaternion_wxyz` (4) |
| `expected_free_dof` | DoF the datums leave free, in DRF axes, a subset of `tx, ty, tz, rx, ry, rz` in that order |
| `noise` | `kind` `"none"` (`sigma_m` `0000000000000000`, `seed` 0) or `"gaussian_normal"` (`sigma_m` > 0, `seed` at least 1) |
| `corpus_digest` | The corpus digest (below), the same in every case file and in `corpus.json` |

A nominal datum has `label` (one uppercase letter), `precedence` (`primary`, `secondary`,
`tertiary`, matching its position), `feature_type` and its geometry in the nominal part frame:

- `plane`: `point` (on the plane), `normal` (unit, outward from the material);
- `cylinder`: `point` (on the axis), `axis` (unit), `radius_m`, `side` (`internal` for a bore,
  `external` for a shaft).

**The known transform** moves the nominal part into the measurement frame: a measured point is
`R p + t` for a nominal surface point `p`. The alignment a datum-system build recovers (measured
to nominal) is its inverse, `p = R^T (m - t)`. `R` is built from the unit quaternion `(w, x, y,
z)` with the usual formula (`R00 = 1 - 2 (y y + z z)`, `R01 = 2 (x y - w z)`, and so on).

**Free DoF** use GDT.DRF.BUILD's DRF axes: `z` is the primary datum's normal or axis.

### Point files

```
# DatumAlignFixture v1 simulated points case=<case> label=<label> count=<n>
<x> <y> <z>
...
```

One header line, then `n` records of three 16-hex-digit coordinates separated by one space.
A header naming another version is refused (`unsupported_version`).

### Corpus digest

`corpus_digest` is `sha256:` of the text `DatumAlignFixture v1 corpus\n` followed, for every case
in corpus order, by `<case> <core digest>\n`, where the core digest is `sha256:` of the case's
canonical JSON without the `corpus_digest` member. The core covers the point-file digests, so
the corpus digest covers every byte of the corpus.

## Cases (seed 1)

| Case | Datums (precedence order) | Points | Free DoF | Noise |
|---|---|---|---|---|
| `block_abc` | A plane z = 0 (normal -z), B plane y = 0 (normal -y), C plane x = 0 (normal -x) | 256, 256, 256 | none | none |
| `plate_bore` | A plane z = 0 (normal -z), B bore: axis +z through (0.05, 0.05, 0), r = 10 mm | 292, 256 | `rz` | none |
| `shaft_face` | A shaft: axis +z through the origin, r = 10 mm; B end face z = 0.05 (normal +z) | 256, 316 | `rz` | none |
| `block_abc_noisy` | as `block_abc`, same points and transform | 256, 256, 256 | none | Gaussian, sigma 2 um, seed 17 |

The expected free DoF are hand-labelled: three mutually perpendicular planes constrain all six;
a primary plane and a perpendicular axis leave the rotation about that axis; a primary axis and a
perpendicular end face leave the rotation about the axis. The noise seed 17 is the one
`ALN.DATUM.SYS.BUILD` AC-4 names.

## How the data are generated

All arithmetic is IEEE-754 binary64 with the operation order written here (no FMA); the only
functions are the correctly rounded square root and, for the noise only, `ln` and `cos` from
`fid-num` (its pinned pure-Rust port). Random numbers are KRN.NUM.RNG draws (Philox4x32-10, key
= seed, a double in [0, 1) per draw).

**Streams.** Stream `(case << 32) | slot`: slot 0 is the transform, slot `1 + f` the jitter of
feature `f`, slot `16 + f` the noise of feature `f`. The transform and jitter use the corpus seed
and the case's geometry number (`block_abc` 1, `plate_bore` 2, `shaft_face` 3,
`block_abc_noisy` 1, so it shares `block_abc`'s points); the noise uses the noise seed and the
case's own number (4).

**Transform.** Six draws `u0..u5` of slot 0: `x, y, z = 0.046 (u_i - 0.5)`, `w = sqrt(1 - ((x x
+ y y) + z z))`, `t_i = 0.0114 (u_{3+i} - 0.5)`. So `|(x, y, z)| < 0.04` (rotation below
2 asin(0.04) = 4.6 degrees) and `|t| < 9.9 mm`.

**Planes.** An `na` x `nb` grid over `[a0, a1] x [b0, b1]` with cell sizes `da = (a1 - a0) / na`,
`db`; rows `j` outer, columns `i` inner. A cell whose centre `(a0 + (i + 0.5) da, b0 + (j + 0.5)
db)` fails the mask is skipped (`plate_bore` A drops centres within 15 mm of the bore axis,
`shaft_face` B keeps centres within 9 mm of the axis). Each kept cell draws `ju, jv` and its point
is `o + a eu + b ev` with `a = a0 + ((i + 0.5) + 0.8 (ju - 0.5)) da` and `b` alike (jitter within
+-0.4 cell). `eu`, `ev` and the normal are signed frame axes.

**Cylinders.** An `nh` x `nk` grid (8 x 32), height rows outer. Each cell draws `js, jh`;
`s = ((k + 0.5) + 0.8 (js - 0.5)) (8 / nk)` is a position on the perimeter of the square
`[-1, 1]^2` (side `floor(s / 2)`, offset `f = s - (2 side + 1)`, points `(1, f)`, `(-f, 1)`,
`(-1, -f)`, `(f, -1)`), projected radially onto the unit circle (`u = q / sqrt(q0 q0 + q1 q1)`).
The point is `((c + (r u0) e1) + (r u1) e2) + h axis` with `h = h0 + ((j + 0.5) + 0.8 (jh - 0.5))
dh`. No trigonometric function is used, so the noise-free points are reproducible bit for bit.

**Noise.** For point `i` of feature `f`, Box-Muller from draws `2i` and `2i + 1`: `u1 = 1 - U`,
`u2 = U`, `d = sigma sqrt(0 - 2 ln u1) cos(2 pi u2)`, added along the outward normal before the
transform.

**Accuracy (AC-2).** Noise-free points lie on the transformed nominal surfaces within about
1e-17 m (rounding only); `make_datum_fixtures.py` proves the 1e-12 m bound for every point in exact rational
arithmetic (distance of `R^-1 (m - t)` to the nominal surface).
