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

Everything below is enough to reimplement the generator; `make_datum_fixtures.py` was written
from it. All arithmetic is IEEE-754 binary64 in the order written (each sum left to right, no
FMA, every product rounded before it is added); the only functions are the correctly rounded
square root and, for the noise only, `ln` and `cos` (in the generator, `fid-num`'s pinned
pure-Rust port).

### Random numbers (KRN.NUM.RNG, Philox4x32-10)

A draw is addressed by `(seed, stream, index)`, all unsigned 64-bit; there is no hidden state.

- **Key** (two 32-bit words): `(seed lo, seed hi)`, that is `(seed & 0xFFFFFFFF, seed >> 32)`.
- **Counter** (four 32-bit words): `(index lo, index hi, stream lo, stream hi)`.
- **Block function**, 10 rounds on counter `(c0, c1, c2, c3)` and key `(k0, k1)`; before every
  round but the first, `k0 += 0x9E3779B9` and `k1 += 0xBB67AE85` (mod 2^32). A round computes the
  64-bit products `p0 = 0xD2511F53 * c0` and `p1 = 0xCD9E8D57 * c2`, splits them into high and low
  32-bit halves, and sets `(c0, c1, c2, c3) = (hi(p1) ^ c1 ^ k0, lo(p1), hi(p0) ^ c3 ^ k1, lo(p0))`.
  The output is the final `(w0, w1, w2, w3)`.
- **u64** of a draw: `w1 << 32 | w0` (`w2`, `w3` are not used).
- **Double** in [0, 1): `(u64 >> 11) * 2^-53`, exact.

A *cursor* on `(seed, stream)` starts at index 0 and moves up by one per draw.

### Streams

Stream `(case << 32) | slot`: slot 0 is the transform, slot `1 + f` the jitter of feature `f`
(0-based, precedence order), slot `16 + f` the noise of feature `f`. The transform and the
jitter use the corpus seed and the case's geometry number; the noise uses the case's noise seed
and the case's own number.

| Case | Own number | Geometry number | Noise |
|---|---|---|---|
| `block_abc` | 1 | 1 | none |
| `plate_bore` | 2 | 2 | none |
| `shaft_face` | 3 | 3 | none |
| `block_abc_noisy` | 4 | 1 (`block_abc`'s points and transform) | sigma = the double nearest 2e-6 m, seed 17 |

### Transform

Six draws `u0..u5` of a cursor on slot 0: `x = 0.046 (u0 - 0.5)`, `y = 0.046 (u1 - 0.5)`,
`z = 0.046 (u2 - 0.5)`, `t_i = 0.0114 (u_{3+i} - 0.5)`, `w = sqrt(1 - ((x x + y y) + z z))`, and

```
R = [ 1 - 2 (y y + z z),   2 (x y - w z),       2 (x z + w y)     ]
    [ 2 (x y + w z),       1 - 2 (x x + z z),   2 (y z - w x)     ]
    [ 2 (x z - w y),       2 (y z + w x),       1 - 2 (x x + y y) ]
```

(each parenthesised sum or difference of two products rounded once, then doubled, then
subtracted from 1 where shown). A point moves as `m_k = ((R_k0 p0 + R_k1 p1) + R_k2 p2) + t_k`.
So `|(x, y, z)| < 0.04` (rotation below 2 asin(0.04) = 4.6 degrees) and `|t| < 9.9 mm`.

### Datum features (nominal part frame, metres)

| Case | Datum | Type | Geometry | Grid |
|---|---|---|---|---|
| `block_abc` | A | plane | `o = (0, 0, 0)`, normal `-z`, `eu = +x` over `[0.01, 0.09]`, `ev = +y` over `[0.01, 0.07]` | 16 x 16 |
| `block_abc` | B | plane | `o = (0, 0, 0)`, normal `-y`, `eu = +x` over `[0.01, 0.09]`, `ev = +z` over `[0.005, 0.045]` | 16 x 16 |
| `block_abc` | C | plane | `o = (0, 0, 0)`, normal `-x`, `eu = +y` over `[0.01, 0.07]`, `ev = +z` over `[0.005, 0.045]` | 16 x 16 |
| `plate_bore` | A | plane | `o = (0, 0, 0)`, normal `-z`, `eu = +x` and `ev = +y` over `[0.005, 0.095]`; drop cells with `(ac - 0.05)^2 + (bc - 0.05)^2 < 0.015^2` | 18 x 18 |
| `plate_bore` | B | cylinder, internal | `c = (0.05, 0.05, 0)`, axis `+z`, `e1 = +x`, `e2 = +y`, `r = 0.01`, `h` over `[0.001, 0.009]` | 8 x 32 |
| `shaft_face` | A | cylinder, external | `c = (0, 0, 0)`, axis `+z`, `e1 = +x`, `e2 = +y`, `r = 0.01`, `h` over `[0.005, 0.045]` | 8 x 32 |
| `shaft_face` | B | plane | `o = (0, 0, 0.05)`, normal `+z`, `eu = +x` and `ev = +y` over `[-0.009, 0.009]`; keep only cells with `ac^2 + bc^2 < 0.009^2` | 20 x 20 |

A plane grid is `na` x `nb` (columns along `eu` x rows along `ev`), a cylinder grid `nh` x `nk`
(height rows x cells around). Each mask is evaluated as `(ac - ca) (ac - ca) + (bc - cb) (bc - cb)`
compared with `rho rho`.

### Planes

`da = (a1 - a0) / na`, `db = (b1 - b0) / nb`. For `j` in `0..nb` (outer) and `i` in `0..na`
(inner): the cell centre is `ac = a0 + (i + 0.5) da`, `bc = b0 + (j + 0.5) db`; a cell the mask
drops makes no draws. A kept cell draws `ju` then `jv` from the jitter cursor and gives
`a = a0 + ((i + 0.5) + 0.8 (ju - 0.5)) da`, `b = b0 + ((j + 0.5) + 0.8 (jv - 0.5)) db` (within
+-0.4 cell) and the point `p_k = (o_k + a eu_k) + b ev_k` with the plane's normal as its outward
normal.

### Cylinders

`dh = (h1 - h0) / nh`, `ds = 8 / nk`. For `j` in `0..nh` (outer) and `k` in `0..nk` (inner): draw
`js` then `jh`; `s = ((k + 0.5) + 0.8 (js - 0.5)) ds` lies in (0, 8) and is a position on the
perimeter of the square `[-1, 1]^2`: side `0` if `s < 2`, `1` if `s < 4`, `2` if `s < 6`, else
`3`; `f = s - (2 side + 1)`; `q = (1, f)`, `(-f, 1)`, `(-1, -f)`, `(f, -1)` for sides 0 to 3.
With `m = sqrt(q0 q0 + q1 q1)`, `u0 = q0 / m`, `u1 = q1 / m` and
`h = h0 + ((j + 0.5) + 0.8 (jh - 0.5)) dh`, the point is
`p_k = ((c_k + (r u0) e1_k) + (r u1) e2_k) + h axis_k` and the outward normal
`n_k = sign (u0 e1_k + u1 e2_k)`, `sign` +1 for external and -1 for internal. No trigonometric
function is used, so the noise-free points are reproducible bit for bit.

### Noise

For the `i`-th point (0-based, sampling order) of feature `f`: from a cursor on the noise stream
at index `2i`, `u1 = 1 - U` and `u2 = U` (the next draw), `d = sigma (sqrt(0 - 2 ln u1)
cos(2 pi u2))` (Box-Muller, `2 pi` the double nearest tau), then `p_k = p_k + d n_k` before the
transform.

### Accuracy (AC-2)

Noise-free points lie on the transformed nominal surfaces within about 1e-17 m (rounding
only); `make_datum_fixtures.py` proves the 1e-12 m bound for every point in exact rational
arithmetic (distance of `R^-1 (m - t)` to the nominal surface).
