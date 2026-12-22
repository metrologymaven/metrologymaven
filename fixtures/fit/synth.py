"""Shared parts of the synthetic fixtures of the envelope and minimum-zone fits. CC-BY-4.0.

Stdlib only, no code shared with crates/fid-fit. `crates/fid-fit/tests/common/synth.rs` makes the
same points from the same lines and checks their digest.

# Point generator (pinned)

SplitMix64 (Steele, Lea and Flood 2014) with the case's seed; `uniform() = (next_u64() >> 11) *
2^-53`. Every operation is one binary64 operation in the order written, never fused, and `sqrt` is
correctly rounded, so the bytes are the same in every language.

- `direction(dim)`: `x_j = 2 * uniform() - 1`, `n2 = (x_0 x_0 + x_1 x_1) (+ x_2 x_2)`, again unless
  `1/16 <= n2 <= 1`; `u_j = x_j / sqrt(n2)`; for `dim` 2 `u_2 = 0`.
- `ball n seed dim c[3] base amp m[3] cut`: draw a direction until `(u_0 m_0 + u_1 m_1) + u_2 m_2 >=
  cut`, then `rho = base + amp * uniform()`; the point is `c_j + rho * u_j`.
- `axial n seed c[3] a[3] e1[3] e2[3] len base slope amp m[2] cut`: a direction in the plane until
  `u_0 m_0 + u_1 m_1 >= cut`; `z = len * (uniform() - 0.5)`; `rho = (base + slope * z) + amp *
  uniform()`; `x = rho * u_0`, `y = rho * u_1`; the point is `c_j + ((x * e1_j + y * e2_j) + z *
  a_j)`.
- `plant i x y z`: point `i` is this one, and nothing is drawn for it.

`digest` is the SHA-256 of the coordinates' binary64 bits, little endian, in point order.
"""

import hashlib
import math
import struct
import sys

MASK = 0xFFFFFFFFFFFFFFFF


class SplitMix64:
    def __init__(self, seed):
        self.state = seed & MASK

    def next_u64(self):
        self.state = (self.state + 0x9E3779B97F4A7C15) & MASK
        z = self.state
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK
        return (z ^ (z >> 31)) & MASK

    def uniform(self):
        return (self.next_u64() >> 11) * (1.0 / (1 << 53))


def hx(x):
    return struct.pack(">d", x + 0.0).hex()


def hexes(xs):
    return " ".join(hx(x) for x in xs)


def direction(rng, dim):
    while True:
        x = [2.0 * rng.uniform() - 1.0 for _ in range(dim)]
        n2 = x[0] * x[0] + x[1] * x[1]
        if dim == 3:
            n2 = n2 + x[2] * x[2]
        if 0.0625 <= n2 <= 1.0:
            s = math.sqrt(n2)
            return [xj / s for xj in x] + [0.0] * (3 - dim)


def spread(k, n, m):
    """The index of planted point k of m among n."""
    return ((2 * k + 1) * n) // (2 * m)


def ball(n, seed, dim, c, base, amp, m, cut, plants):
    """The points and the lines of a ball case; `plants` is a dict index -> point."""
    rng = SplitMix64(seed)
    pts = []
    for i in range(n):
        if i in plants:
            pts.append(plants[i])
            continue
        while True:
            u = direction(rng, dim)
            if (u[0] * m[0] + u[1] * m[1]) + u[2] * m[2] >= cut:
                break
        rho = base + amp * rng.uniform()
        pts.append([c[j] + rho * u[j] for j in range(3)])
    head = f"ball {n} {seed} {dim} {hexes([*c, base, amp, *m, cut])}"
    return pts, [head] + tail(pts, plants)


def axial(n, seed, c, frame, length, base, slope, amp, m, cut, plants):
    a, e1, e2 = frame
    rng = SplitMix64(seed)
    pts = []
    for i in range(n):
        if i in plants:
            pts.append(plants[i])
            continue
        while True:
            u = direction(rng, 2)
            if u[0] * m[0] + u[1] * m[1] >= cut:
                break
        z = length * (rng.uniform() - 0.5)
        rho = (base + slope * z) + amp * rng.uniform()
        pts.append(on_axis(c, frame, rho * u[0], rho * u[1], z))
    head = f"axial {n} {seed} {hexes([*c, *a, *e1, *e2, length, base, slope, amp, *m, cut])}"
    return pts, [head] + tail(pts, plants)


def on_axis(c, frame, x, y, z):
    a, e1, e2 = frame
    return [c[j] + ((x * e1[j] + y * e2[j]) + z * a[j]) for j in range(3)]


def tail(pts, plants):
    h = hashlib.sha256()
    for p in pts:
        for x in p:
            h.update(struct.pack("<d", x))
    return [f"plant {i} {hexes(p)}" for i, p in sorted(plants.items())] + [f"digest {h.hexdigest()}"]


def solve(m, b):
    """Gaussian elimination, exact on Fractions."""
    n = len(b)
    a = [row[:] + [b[i]] for i, row in enumerate(m)]
    for col in range(n):
        piv = max(range(col, n), key=lambda r: abs(a[r][col]))
        if a[piv][col] == 0:
            raise ValueError("singular")
        a[col], a[piv] = a[piv], a[col]
        for r in range(n):
            if r != col and a[r][col] != 0:
                f = a[r][col] / a[col][col]
                a[r] = [x - f * y if k != col else x * 0 for k, (x, y) in enumerate(zip(a[r], a[col]))]
    return [a[i][n] / a[i][i] for i in range(n)]


def main(out, text):
    """Writes `out`, or compares it with `--check`."""
    data = text().encode("ascii")
    if "--check" in sys.argv[1:]:
        if not out.exists() or out.read_bytes() != data:
            print(f"stale: {out}")
            sys.exit(1)
        print(f"ok: {out}")
        return
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(data)
    print(f"wrote {out}")
