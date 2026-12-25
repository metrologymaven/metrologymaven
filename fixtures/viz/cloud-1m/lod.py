"""Independent octree-cut expectations for VIZ.RENDER.LOD.TRAV, seed 31."""
from collections import Counter
from heapq import heappop, heappush
import json
import math
from pathlib import Path


def histogram():
    # Quantize to four bits without doing an octree walk. 512/1023 and
    # dyadic boundaries agree except at 1, where the last cell owns the point.
    codes = [sum(((x >> k) & 1) << (k * 3) for k in range(4)) for x in range(16)]
    counts = Counter()
    for index in range(1000000):
        n = (index * 0x9E3779B1 + 31) & 0x3FFFFFFF
        leaf = 4096 | codes[n >> 6 & 15] | codes[n >> 16 & 15] << 1 | codes[n >> 26] << 2
        counts[leaf] += 1
    assert len(counts) == 4096 and min(counts.values()) > 128
    return counts


def cut(eye, counts):
    def score(chunk):
        low = [0, 0, 0]
        edge = 1
        while chunk > 1:
            low = [(low[i] + (chunk >> i & 1)) / 2 for i in range(3)]
            edge /= 2
            chunk >>= 3
        d = math.sqrt(sum(max(l - x, x - (l + edge), 0) ** 2 for l, x in zip(low, eye)))
        return math.sqrt(3) * edge * 720 / (2 * math.tan(0.5) * max(0.01, d))

    selected = {1}
    displayed = 128
    queue = [(-score(1), 1)]
    while queue:
        neg, node = heappop(queue)
        children = range(node * 8, node * 8 + 8)
        cost = sum(counts.get(k, 128) for k in children) - 128
        if displayed + cost > 100000 or -neg <= 1:
            continue
        selected.remove(node)
        selected.update(children)
        displayed += cost
        for child in children:
            if child < 4096:
                heappush(queue, (-score(child), child))
    return {"eye": eye, "displayed": displayed, "draw": sorted(selected)}


if __name__ == "__main__":
    counts = histogram()
    cameras = [[(i * 17 % 43 - 21) / 16, (i * 7 % 29 - 12) / 16, 1.5 + i / 16] for i in range(20)]
    frames = [cut(eye, counts) for eye in cameras]
    Path(__file__).with_name("lod.json").write_bytes(json.dumps(frames, separators=(",", ":")).encode("ascii"))
