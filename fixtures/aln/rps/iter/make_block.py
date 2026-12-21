"""CC0. Synthetic 3-2-1 fixture, metres. Known inverse rotation and shift."""
from math import sin, cos, radians
from pathlib import Path
from random import Random
import json

def generate():
    theta = radians(1.0)
    c, s = cos(theta), sin(theta)
    rng = Random(21)
    faces = [
        ("primary", [0, 0, 1], [(0, 0, .2), (1, 0, .2), (0, .8, .2), (1, .8, .2)]),
        ("secondary", [0, 1, 0], [(0, .8, .1), (1, .8, .1)]),
        ("tertiary", [1, 0, 0], [(1, .3, .1)]),
    ]
    output = []
    for group, direction, points in faces:
        for i, (x, y, z) in enumerate(points):
            h = [c * (x - .002) + s * y, -s * (x - .002) + c * y, z]
            noisy = [v + rng.gauss(0, 5e-6) for v in h]
            output.append(dict(group=group, name=group[0] + str(i + 1),
                               nominal=[x, y, z], direction=direction, measured=h, noisy=noisy))
    return dict(seed=21, noise_sigma_m=5e-6, angle_deg=1, translation_m=[.002, 0, 0], points=output)

if __name__ == "__main__":
    Path(__file__).with_name("block_321.fidproj").write_text(
        json.dumps(generate(), indent=2) + "\n", encoding="utf-8", newline="\n"
    )
