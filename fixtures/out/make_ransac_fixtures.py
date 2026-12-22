#!/usr/bin/env python3
"""Independent reference for KRN.OUT.RANSAC and KRN.OUT.RUN fixtures (CC-BY-4.0 project data).

Writes  fixtures/out/ransac-contam-v1/cases.txt   a plane, a line, a circle in space, a circle in a plane
                                                  and a sphere, each with 40 % of its points replaced by
                                                  uniform ones, and the kept points for seeds 7 and 8
        fixtures/out/run-cyl-v1/case.txt          a cylinder of which 3 % of the points are spikes, the
                                                  least-squares cylinder of the others, and the excluded
                                                  set of every round of reject and refit

Nothing here runs the Rust code (stdlib only, no third-party data). It is a second implementation:

- Philox4x32-10 from its publication, with the addressing that KRN.NUM.RNG pins; the partial
  Fisher-Yates shuffle is done on a list of all indices.
- Samples are solved by other formulas than in the crate: the circle by the perpendicular bisectors
  (a 3 by 3 system), the sphere by Cramer's rule in Fractions, exactly.
- The winning round must not be a matter of rounding (checked here): no point lies within a relative
  1e-6 of the threshold of a round with as many agreeing points as the winner less one or more, and rounds
  that tie agree on the same points or differ by a relative 1e-9 in their sums of squares.
- The cylinder by Gauss-Newton on (px, py, dx, dy, r) with the axis through (px, py, 0) along (dx, dy, 1);
  median and MAD as KRN.OUT.STAT pins them; no residual within a relative 1e-6 of a limit.
- The hopes of the specs are checked on the model: at least 99 % of the planted points kept and of the
  others excluded; every spike excluded.

Points use arithmetic and square roots only, so the files are the same on every platform.

Run:  python fixtures/out/make_ransac_fixtures.py          (writes the fixtures)
      python fixtures/out/make_ransac_fixtures.py --check  (fails if they are stale)
"""

import math
import sys
from fractions import Fraction
from pathlib import Path

from make_stat_fixtures import MAD_FACTOR, Rng, bits, cross, median_sorted, normalise, tsort

HERE = Path(__file__).parent
M32 = 2**32 - 1


def fail(msg):
    print(f"make_ransac_fixtures: {msg}", file=sys.stderr)
    sys.exit(1)


def dot(a, b):
    return math.fsum(x * y for x, y in zip(a, b))


def sub(a, b):
    return [x - y for x, y in zip(a, b)]


# ---------------------------------------------------------------- random numbers of the policy


def philox(seed, stream, index):
    c = [index & M32, index >> 32, stream & M32, stream >> 32]
    k = [seed & M32, seed >> 32]
    for _ in range(10):
        a, b = 0xD2511F53 * c[0], 0xCD9E8D57 * c[2]
        c = [(b >> 32) ^ c[1] ^ k[0], b & M32, (a >> 32) ^ c[3] ^ k[1], a & M32]
        k = [(k[0] + 0x9E3779B9) & M32, (k[1] + 0xBB67AE85) & M32]
    return c[1] << 32 | c[0]


def sample(seed, stream, n, m):
    order, index = list(range(n)), 0
    for k in range(m):
        span = n - k
        while True:
            x = philox(seed, stream, index)
            index += 1
            if x >= 2**64 % span:
                break
        j = k + x % span
        order[k], order[j] = order[j], order[k]
    return order[:m]


# ---------------------------------------------------------------- the solutions of a sample


def det3(m):
    return (
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    )


def cramer(m, rhs):
    d = det3(m)
    if d == 0:
        return None
    col = lambda k: [[rhs[i] if j == k else m[i][j] for j in range(3)] for i in range(3)]
    return [det3(col(k)) / d for k in range(3)]


def solve(kind, s):
    """A function from a point to its distance, or None."""
    if kind in ("line2", "line3"):
        a, d = s[0], normalise(sub(s[1], s[0]))
        return lambda x: math.sqrt(dot(*[cross(sub(x, a), d)] * 2))
    f = [[Fraction(x) for x in p] for p in s]
    if kind == "sphere":
        rows = [sub(q, f[0]) for q in f[1:]]
        o = cramer(rows, [sum(x * x for x in r) / 2 for r in rows])
        if o is None:
            return None
        c = [float(x + y) for x, y in zip(f[0], o)]
        r = math.sqrt(float(sum(x * x for x in o)))
        return lambda x: abs(math.sqrt(dot(*[sub(x, c)] * 2)) - r)
    u, v = sub(f[1], f[0]), sub(f[2], f[0])
    w = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
    if not any(w):
        return None
    n = normalise([float(x) for x in w])
    if kind == "plane":
        return lambda x: abs(dot(sub(x, s[0]), n))
    # On both bisecting planes and in the plane of the sample.
    o = cramer([u, v, w], [sum(x * x for x in u) / 2, sum(x * x for x in v) / 2, Fraction(0)])
    c = [float(x + y) for x, y in zip(f[0], o)]
    r = math.sqrt(float(sum(x * x for x in o)))

    def far(x):
        q = sub(x, c)
        h = dot(q, n)
        rho = math.sqrt(dot(*[cross(q, n)] * 2))
        return math.sqrt((rho - r) ** 2 + h * h)

    return far


def consensus(kind, pts, threshold, rounds, seed, m):
    # Fits in a plane see the points in z = 0, the projection plane of these cases.
    seen = [[p[0], p[1], 0.0] for p in pts] if kind.endswith("2") else pts
    tried = []
    for i in range(rounds):
        far = solve(kind, [seen[k] for k in sample(seed, i, len(pts), m)])
        if far is None:
            continue
        d = [far(x) for x in seen]
        kept = [k for k, x in enumerate(d) if x <= threshold]
        near = sum(1 for x in d if abs(x - threshold) <= 1e-6 * threshold)
        tried.append((len(kept), -math.fsum(d[k] ** 2 for k in kept), -i, kept, near))
    best = max(tried)
    for t in tried:
        if t[0] + t[4] >= best[0] and t[4]:
            fail(f"{kind}: a point on the threshold decides")
        if t[0] == best[0] and t[3] != best[3] and abs(t[1] - best[1]) <= 1e-9 * abs(best[1]):
            fail(f"{kind}: a tie by rounding")
    return best[3], -best[2]


# ---------------------------------------------------------------- the contaminated cases


def on_circle(rng):
    t = rng.uniform() * 2.0 - 1.0
    c, s = (1.0 - t * t) / (1.0 + t * t), 2.0 * t / (1.0 + t * t)
    return (-c, -s) if rng.next() & 1 else (c, s)


C0 = [0.0125, -0.04, 0.3]
N0 = normalise([0.1, -0.2, 1.0])
E1 = normalise(cross(N0, [1.0, 0.0, 0.0]))
E2 = cross(N0, E1)
SIGMA = 3e-6


def at(a, b, h):
    return [C0[j] + a * E1[j] + b * E2[j] + h * N0[j] for j in range(3)]


def good(kind, rng):
    g, h = rng.gauss() * SIGMA, rng.gauss() * SIGMA
    if kind == "plane":
        return at((rng.uniform() - 0.5) * 0.1, (rng.uniform() - 0.5) * 0.1, h)
    if kind == "line3":
        return at((rng.uniform() - 0.5) * 0.1, g, h)
    c, s = on_circle(rng)
    if kind == "circle3":
        return at((0.04 + g) * c, (0.04 + g) * s, h)
    if kind == "circle2":
        return [C0[0] + (0.04 + g) * c, C0[1] + (0.04 + g) * s, h]
    z = rng.uniform() * 2.0 - 1.0
    e = math.sqrt(1.0 - z * z)
    return at((0.04 + g) * e * c, (0.04 + g) * e * s, (0.04 + g) * z)


CASES = [("plane", 3), ("line3", 2), ("circle3", 3), ("circle2", 3), ("sphere", 4)]
COUNT, ROUNDS, THRESHOLD = 300, 500, 3e-5


def build_ransac():
    out = [
        "# KRN.OUT.RANSAC AC-1 to AC-3. Generated by fixtures/out/make_ransac_fixtures.py (CC-BY-4.0).",
        "# f64 values are bit patterns in hex. 'case <primitive> <threshold> <rounds>', 'p x y z',",
        "# 'planted <indices>' the points on the feature, 'kept <seed> <round> <indices>'.",
    ]
    for k, (kind, m) in enumerate(CASES):
        rng = Rng(0x7261_6E73_6163_0000 + k)
        order = list(range(COUNT))
        for i in range(COUNT - 1, 0, -1):
            j = rng.next() % (i + 1)
            order[i], order[j] = order[j], order[i]
        planted = sorted(order[: COUNT * 6 // 10])
        chosen = set(planted)
        pts = [
            good(kind, rng) if i in chosen else at(*[(rng.uniform() - 0.5) * 0.1 for _ in range(3)])
            for i in range(COUNT)
        ]
        out.append(f"case {kind} {bits(THRESHOLD)} {ROUNDS}")
        out += ["p " + " ".join(bits(x) for x in p) for p in pts]
        out.append("planted " + " ".join(map(str, planted)))
        for seed in (7, 8):
            kept, won = consensus(kind, pts, THRESHOLD, ROUNDS, seed, m)
            right = len(chosen & set(kept))
            if right < 0.99 * len(chosen) or len(kept) - right > 0.01 * (COUNT - len(chosen)):
                fail(f"{kind} seed {seed}: {right} of {len(chosen)} kept, {len(kept) - right} others")
            out.append(f"kept {seed} {won} " + " ".join(map(str, kept)))
    return "\n".join(out) + "\n"


# ---------------------------------------------------------------- the cylinder with spikes


def gauss_solve(a, b):
    n = len(b)
    a = [r[:] + [x] for r, x in zip(a, b)]
    for c in range(n):
        p = max(range(c, n), key=lambda r: abs(a[r][c]))
        a[c], a[p] = a[p], a[c]
        for r in range(c + 1, n):
            f = a[r][c] / a[c][c]
            a[r] = [x - f * y for x, y in zip(a[r], a[c])]
    x = [0.0] * n
    for r in reversed(range(n)):
        x[r] = (a[r][n] - math.fsum(a[r][k] * x[k] for k in range(r + 1, n))) / a[r][r]
    return x


def radial(q, x):
    """Distance from the axis and its derivatives, for q = (px, py, dx, dy, r)."""
    px, py, dx, dy, _ = q
    w = [x[0] - px, x[1] - py, x[2]]
    dd = dx * dx + dy * dy + 1.0
    t = (w[0] * dx + w[1] * dy + w[2]) / dd
    e = [w[0] - t * dx, w[1] - t * dy, w[2] - t]
    rho = math.sqrt(dot(e, e))
    # The foot moves along the axis, across which e stands, so only the axis itself counts.
    return rho, [-e[0] / rho, -e[1] / rho, -t * e[0] / rho, -t * e[1] / rho, -1.0]


def cylinder(pts, start):
    q = list(start)
    for _ in range(60):
        rows = [radial(q, x) for x in pts]
        res = [rho - q[4] for rho, _ in rows]
        jtj = [[math.fsum(j[a] * j[b] for _, j in rows) for b in range(5)] for a in range(5)]
        jtr = [-math.fsum(j[a] * r for (_, j), r in zip(rows, res)) for a in range(5)]
        step = gauss_solve(jtj, jtr)
        q = [a + b for a, b in zip(q, step)]
        if max(map(abs, step)) < 1e-15:
            return q
    fail("the cylinder does not converge")


def build_run():
    rng = Rng(0x7275_6E63_796C_0001)
    n, k, r0, sigma = 600, 3.0, 0.0125, 2e-6
    spikes = set()
    while len(spikes) < n * 3 // 100:
        spikes.add(rng.next() % n)
    truth = [0.02, -0.01, 0.03, -0.02, r0]
    d = normalise([truth[2], truth[3], 1.0])
    e1 = normalise(cross(d, [1.0, 0.0, 0.0]))
    e2 = cross(d, e1)
    pts = []
    for i in range(n):
        c, s = on_circle(rng)
        # The spikes stand on one side, all outwards, so that they pull the first cylinder
        # with them, and some are so small that only a better one shows them.
        while i in spikes and c < 0.7:
            c, s = on_circle(rng)
        h = rng.uniform() * 0.06
        g = rng.gauss() * sigma
        r = r0 + (2e-5 + 1e-3 * rng.uniform() ** 2 if i in spikes else g)
        pts.append([(truth[0], truth[1], 0.0)[j] + h * d[j] + r * (c * e1[j] + s * e2[j]) for j in range(3)])
    clean = cylinder([p for i, p in enumerate(pts) if i not in spikes], truth)
    rounds, lacks = [], []
    while True:
        q = cylinder([p for i, p in enumerate(pts) if i not in set(lacks)], truth)
        res = [radial(q, p)[0] - q[4] for p in pts]
        m = median_sorted(tsort(res))
        limit = k * MAD_FACTOR * median_sorted(tsort([abs(x - m) for x in res]))
        if any(abs(abs(x - m) - limit) <= 1e-6 * limit for x in res):
            fail("a residual on the limit")
        out = [i for i, x in enumerate(res) if abs(x - m) > limit]
        rounds.append(out)
        if out == lacks:
            break
        lacks = out
        if len(rounds) > 9:
            fail("no fixed point")
    if not spikes <= set(lacks):
        fail("a spike is kept")
    if len(rounds) < 3:
        fail("the case is too easy: one refit suffices")
    text = [
        "# KRN.OUT.RUN AC-1, AC-3. Generated by fixtures/out/make_ransac_fixtures.py (CC-BY-4.0).",
        "# f64 values are bit patterns in hex. 'k', 'p x y z', 'spikes <indices>', 'clean <radius>' and 'final",
        "# <radius>' of the least-squares cylinders, 'round <excluded indices>' for every iteration.",
        f"k {bits(k)}",
    ]
    text += ["p " + " ".join(bits(x) for x in p) for p in pts]
    text.append("spikes " + " ".join(map(str, sorted(spikes))))
    text.append(f"clean {bits(clean[4])}")
    text.append(f"final {bits(q[4])}")
    text += ["round " + " ".join(map(str, r)) for r in rounds]
    return "\n".join(text) + "\n"


def main():
    files = {
        HERE / "ransac-contam-v1" / "cases.txt": build_ransac(),
        HERE / "run-cyl-v1" / "case.txt": build_run(),
    }
    for path, text in files.items():
        if "--check" in sys.argv[1:]:
            if not path.is_file() or path.read_text(encoding="ascii") != text:
                fail(f"{path} is stale")
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="ascii", newline="\n")
            print(f"wrote {path} ({len(text)} bytes)")


if __name__ == "__main__":
    main()
