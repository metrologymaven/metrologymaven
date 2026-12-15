"""Rebuild the CC-BY-4.0 synthetic capability fixture and independent oracle.

RPT.STATS.CAP.CMD. Philox4x32-10, fid-num addressing, seed 5, streams 1–3.
The 50 runs use dyadic values with exactly representable group and grand
means. C1 has limits [9.7, 10.2], C2 has upper limit 10.25, C3 has none.
The pinned digest is over the six numeric indices in characteristic order,
little-endian binary64, Pp, Ppk, Cp, Cpk, omitting typed statuses.
"""

import hashlib
import math
import struct
from pathlib import Path
from statistics import mean, variance


def draw(stream, index):
    """The low 64 bits of one block (Salmon et al., 2011)."""
    mask = (1 << 32) - 1
    a, b, c, d = index, 0, stream, 0
    for step in range(10):
        k0 = (5 + step * 0x9E3779B9) & mask
        k1 = (step * 0xBB67AE85) & mask
        p, q = a * 0xD2511F53, c * 0xCD9E8D57
        a, b, c, d = (q >> 32) ^ b ^ k0, q & mask, (p >> 32) ^ d ^ k1, p & mask
    return a | b << 32


def observation(stream, i):
    u = draw(stream, i)
    assert u >= (1 << 64) % 201  # below(201) accepted every first draw
    return 10 + (u % 201 - 100) * 50 / 65536


def indices(values, lower, upper):
    centre = mean(values)
    groups = [values[i:i + 5] for i in range(0, len(values), 5)]
    ranges = [max(group) - min(group) for group in groups]
    within = mean(ranges) / 2.326  # spc.constants.normal@1.0.0, n=5, UNVERIFIED
    # Round the variance before taking the square root, as the binary64
    # two-pass algorithm specifies. statistics.stdev rounds only once.
    for sigma in (math.sqrt(variance(values)), within):
        if lower is not None:
            yield (upper - lower) / (6 * sigma)
        distance = upper - centre
        if lower is not None:
            distance = min(distance, centre - lower)
        yield distance / (3 * sigma)


def main():
    directory = Path(__file__).parent
    rows = [tuple(observation(stream, i) for stream in (1, 2, 3)) for i in range(50)]
    csv = "run,C1,C2,C3\n" + "".join(f"r{i + 1},{a},{b},{c}\n" for i, (a, b, c) in enumerate(rows))
    (directory / "values.csv").write_text(csv, encoding="ascii", newline="\n")
    c1, c2, _ = zip(*rows)
    result = [*indices(c1, 9.7, 10.2), *indices(c2, None, 10.25)]
    assert all(math.isfinite(n) for n in result)
    digest = hashlib.sha256(struct.pack("<6d", *result)).hexdigest()
    print("C1 (Pp, Ppk, Cp, Cpk), C2 (Ppk, Cpk)", result)
    print("sha256:" + digest)


if __name__ == "__main__":
    main()
