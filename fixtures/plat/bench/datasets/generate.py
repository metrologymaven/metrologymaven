"""Project-authored CC-BY-4.0 benchmark inputs. Regenerate from this directory.

Each cloud is a lossless parametric dataset. Its grid, noise law, seed, CAD
plane and full expanded PLY digest travel together. Run with --expand DIR to
also stream both payloads to a scratch directory. Lengths are metres.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
from struct import Struct

BASE = Path(__file__).parent


def save(name, data):
    (BASE / (name + ".json")).write_bytes(
        json.dumps(data, separators=(",", ":"), sort_keys=True).encode() + b"\n"
    )


def rows(width, height, seed):
    yield (
        "ply\nformat binary_little_endian 1.0\n"
        f"element vertex {width * height}\nproperty float x\n"
        "property float y\nproperty float z\nend_header\n"
    ).encode()
    record = Struct("<fff")
    row = bytearray(width * record.size)
    for y in range(height):
        for x in range(width):
            seed = (1664525 * seed + 1013904223) % 2**32
            z = ((seed >> 16) - 32768) / 2**32
            record.pack_into(row, x * record.size, x / 1024, y / 1024, z)
        yield row


def cloud(name, height, out):
    digest = sha256()
    file = (out / (name + ".ply")).open("wb") if out else None
    try:
        for row in rows(1000, height, 41):
            digest.update(row)
            if file:
                file.write(row)
    finally:
        if file:
            file.close()
    save(name, dict(format="fid.grid-lcg32.v1", seed=41, width=1000, height=height,
                    pitch_m=1/1024, nominal_plane=[0, 0, 1, 0],
                    ply_sha256=digest.hexdigest()))


def part():
    rim = [(5,0),(3,4),(0,5),(-3,4),(-5,0),(-3,-4),(0,-5),(3,-4)]
    features = []
    for i in range(1000):
        x, y = i % 40 * 16, i // 40 * 16
        points = [[(x+dx)/1024, (y+dy)/1024, 0] for dx, dy in rim]
        features.append(dict(id=i, kind="circle", samples_m=points))
    save("part-1000", dict(features=features))
    pages = [dict(title=f"Circle diameters, group {p+1}",
                  rows=[dict(feature=i, nominal_m=10/1024, tolerance_m=1/65536,
                             observed_m=(10/1024)+(i%9-4)/131072)
                        for i in range(p*25, p*25+25)]) for p in range(20)]
    save("report-20p", dict(template="dimensional-table", pages=pages))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--expand", type=Path)
    args = parser.parse_args()
    if args.expand:
        args.expand.mkdir(parents=True, exist_ok=True)
    cloud("cloud-10m", 10000, args.expand)
    cloud("scan-1m", 1000, args.expand)
    part()
