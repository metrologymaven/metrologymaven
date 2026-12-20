"""Independent scanline reference, CC-BY-4.0 project-authored data."""
import hashlib
import json
from pathlib import Path
import struct

root = Path(__file__).parent
polygon = [[120, 400], [300, 120], [670, 185], [870, 505], [750, 767], [358, 870]]
(root / "polygon.json").write_bytes(json.dumps(polygon, separators=(",", ":")).encode())
edges = list(zip(polygon, polygon[1:] + polygon[:1]))
for seed, name in [(31, "through"), (9, "through-v2")]:
    state = seed
    digest = hashlib.sha256()
    for i in range(1_000_000):
        state = (state * 1664525 + 1013904223) & 0xFFFFFFFF
        x = i % 1000 + 0.1 + 0.8 * state / 2**32
        state = (state * 1664525 + 1013904223) & 0xFFFFFFFF
        y = i // 1000 + 0.1 + 0.8 * state / 2**32
        cuts = [a + (y - b) * (c - a) / (d - b)
                for (a,b), (c,d) in edges if min(b,d) <= y < max(b,d)]
        if cuts and min(cuts) <= x <= max(cuts):
            digest.update(struct.pack("<Q", i))
    (root / (name + ".sha256")).write_bytes(("sha256:" + digest.hexdigest() + "\n").encode())
