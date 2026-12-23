"""LAZ files compressed by LASzip itself (the `laszip` Python package), not by the codec under test.

    pip install laspy==2.7.0 laszip==0.3.0 numpy
    python make_fixtures.py

`expected.txt` holds, for each file, the point count and the SHA-256 of the uncompressed records.
"""
import hashlib
import io
import struct
from pathlib import Path

import laspy
import numpy as np

here = Path(__file__).parent


def made(version, fmt, n):
    """`n` points of a scanned wavy surface, in steps of 0.1 mm, with every field in use."""
    head = laspy.LasHeader(version=version, point_format=fmt)
    head.scales, head.offsets = [1e-4] * 3, [10.0, 20.0, 0.0]
    head.creation_date = None
    head.add_extra_dim(laspy.ExtraBytesParams(name="quality", type=np.uint16))
    las = laspy.LasData(head)
    i = np.arange(n)
    las.X, las.Y = (i % 300) * 25, (i // 300) * 25
    las.Z = np.round(400 * np.sin(i / 97.0)).astype(np.int32)
    las.intensity = (i * 7) % 4096
    las.classification = i % 5
    las.user_data = i % 3
    las.point_source_id = i // 1000
    las["quality"] = (i * i) % 977
    names = list(las.point_format.dimension_names)
    if "gps_time" in names:
        las.gps_time = 1000.0 + i * 1e-5
    if "red" in names:
        las.red, las.green, las.blue = (i * 11) % 65536, (i * 13) % 65536, (i * 17) % 65536
    if "nir" in names:
        las.nir = (i * 19) % 65536
    return las


def file(las, name=None):
    out = io.BytesIO()
    las.write(out, do_compress=name is not None, laz_backend=laspy.LazBackend.Laszip)
    data = bytearray(out.getvalue())
    data[90:94] = bytes(4)  # no creation date, so that a second run gives the same bytes
    if name:
        (here / name).write_bytes(data)
    return data


lines = []
for name, version, fmt, n in [
    ("format1.laz", "1.2", 1, 1000),
    ("format3.laz", "1.2", 3, 1000),
    ("format6.laz", "1.4", 6, 1000),
    ("format8.laz", "1.4", 8, 1000),
    ("chunks2.laz", "1.2", 0, 50_100),
    ("chunks6.laz", "1.4", 6, 50_100),
]:
    las = made(version, fmt, n)
    file(las, name)
    raw = file(las)
    start, record = struct.unpack_from("<I", raw, 96)[0], struct.unpack_from("<H", raw, 105)[0]
    points = raw[start:start + n * record]
    assert len(points) == n * record
    lines.append(f"{name} {n} {hashlib.sha256(points).hexdigest()}\n")
# Three chunks of a plane. The last lost 100 bytes, and the offset of the chunk table knows it.
flat = laspy.LasData(made("1.2", 0, 1).header)
flat.X = np.arange(100_100)
data = file(flat, "bad_chunk_table.laz")
start = struct.unpack_from("<I", data, 96)[0]
table = struct.unpack_from("<q", data, start)[0]
struct.pack_into("<q", data, start, table - 100)
(here / "bad_chunk_table.laz").write_bytes(data[:table - 100] + data[table:])
(here / "expected.txt").write_text("".join(lines))
