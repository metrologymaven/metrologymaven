#!/usr/bin/env python3
"""Build the two RPT.MODEL.BLOCKS.VIEW examples. Python standard library only.

Use VIZ.VIEW.STATE's fixture builder for the saved states. The image source
is a synthetic CPU renderer, independent of GPU rendering and the VIZ store.
The manifest is local test metadata, not a proposed screenshot wire format.
"""

import argparse
import runpy
import struct
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
STATE = runpy.run_path(str(HERE.parents[2] / "viz/viewstate-samples/make_fixtures.py"))
PROJECT = "019a9f00-0003-7000-8000-000000000abc"
WIDTH, HEIGHT = 176, 144

# Solid plates with cylindrical through-holes along the indicated axis.
# Each hole is (u, v, radius) in the other two axes, in axis order.
SCENE = {
    "units": "mm",
    "plates": [
        {"lo": [-42, -26, -24], "hi": [42, 26, -16], "axis": 2, "holes": [[-25, -6, 6], [25, -6, 6]]},
        {"lo": [-42, 18, -16], "hi": [42, 26, 24], "axis": 1, "holes": [[-27, 4, 5], [0, 4, 10], [27, 4, 5]]},
    ],
}
RENDERER = {"adapter": "bracket_views CPU reference", "method": "orthographic solid ray casting", "version": 1}


def pixel(point, eye):
    """Cast a parallel ray from the target plane towards the eye. Keep the nearest face."""
    depth, color = None, (245, 248, 251)
    for plate in SCENE["plates"]:
        lo, hi = plate["lo"], plate["hi"]
        for axis, direction in enumerate(eye):
            if not direction:
                continue
            front, back = (hi, lo) if direction > 0 else (lo, hi)
            t = (front[axis] - point[axis]) / direction
            if depth is not None and t <= depth:
                continue
            a, b = ((1, 2), (0, 2), (0, 1))[axis]
            x, y = point[a] + t * eye[a], point[b] + t * eye[b]
            if not (lo[a] <= x <= hi[a] and lo[b] <= y <= hi[b]):
                continue
            surface = [(43, 76, 105), (85, 138, 173), (162, 201, 223)][axis]
            if axis == plate["axis"]:
                for u, v, r in plate["holes"]:
                    if (x - u) ** 2 + (y - v) ** 2 < r * r:
                        # A ray inside the opening at both ends passes through.
                        dt = (back[axis] - front[axis]) / direction
                        through = (x + dt * eye[a] - u) ** 2 + (y + dt * eye[b] - v) ** 2 < r * r
                        surface = None if through else (28, 53, 76)
                        break
            if surface is not None:
                depth, color = t, surface
    return color


def png(camera):
    """Render the two orthographic cameras with world Z up and a 2x2 sample grid."""
    def unit(vec):
        norm = sum(c * c for c in vec) ** 0.5
        return [c / norm for c in vec]

    eye = unit(camera["eye_m"])
    right = unit([-eye[1], eye[0], 0])
    up = [-eye[2] * right[1], eye[2] * right[0], eye[0] * right[1] - eye[1] * right[0]]
    scale = 1000 * camera["projection"]["height_m"] / HEIGHT
    raw = bytearray()
    for j in range(HEIGHT):
        raw.append(0)  # PNG filter None.
        for i in range(WIDTH):
            colors = []
            for dy in (0.25, 0.75):
                for dx in (0.25, 0.75):
                    u = (i + dx - WIDTH / 2) * scale
                    v = (HEIGHT / 2 - j - dy) * scale
                    colors.append(pixel([u * r + v * t for r, t in zip(right, up)], eye))
            raw.extend(sum(channel) // 4 for channel in zip(*colors))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", WIDTH, HEIGHT, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def fixture(index, name, eye, height):
    view_id = f"019a9f00-0003-7000-8000-00000000010{index}"
    camera = STATE["cam"](eye_m=eye, projection={"kind": "ortho", "height_m": height}, far_m=1)
    state = STATE["base"](camera=camera, viewport={"width_px": WIDTH, "height_px": HEIGHT})
    view = STATE["canon_bytes"](state)
    image = png(camera)
    digest, jcs = STATE["digest"], STATE["jcs"]
    manifest = jcs({
        "project": PROJECT,
        "view": view_id,
        "view_digest": digest(view),
        "image_digest": digest(image),
        "scene_digest": digest(jcs(SCENE).encode()),
        "kernel_manifest_digest": digest(jcs(RENDERER).encode()),
        "adapter": RENDERER["adapter"],
        "tier": "software",
        "width_px": WIDTH,
        "height_px": HEIGHT,
    })
    return jcs({
        "project": PROJECT,
        "name": name,
        "view": view_id,
        "view_json": view.decode(),
        "view_digest": digest(view),
        "png_hex": image.hex(),
        "snapshot": digest(image),
        "manifest_json": manifest,
        "manifest": digest(manifest.encode()),
        "caption": name,
    }).encode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare with the saved fixtures without writing")
    args = parser.parse_args()
    views = [
        ("Bracket, oblique view", [0.12, -0.16, 0.15], 0.108),
        ("Bracket, front elevation", [0, -0.25, 0], 0.09),
    ]
    for index, view in enumerate(views, 1):
        path = HERE / f"V{index}.json"
        data = fixture(index, *view)
        if args.check:
            if path.read_bytes() != data:
                raise SystemExit(f"{path.name} differs from generated fixture")
        else:
            path.write_bytes(data)
        print(path.name, STATE["digest"](data))


if __name__ == "__main__":
    main()
