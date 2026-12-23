#!/usr/bin/env python3
"""Makes the bodies of `rounded/` with CadQuery: a plate with a boss, a hole or a pocket, with rounded edges.

    python make_rounded.py FOLDER
"""

import json
import os
import sys


def bodies():
    import cadquery as cq

    plate = cq.Workplane("XY").box(60, 60, 10, centered=(True, True, False))
    boss = plate.faces(">Z").workplane().circle(10).extrude(15)
    at_foot = cq.selectors.BoxSelector((-11, -11, 9.9), (11, 11, 10.1))
    yield "boss_foot", boss.edges(at_foot).fillet(3)
    yield "boss_foot_and_top", boss.edges(at_foot).fillet(3).faces(">Z").edges().fillet(2)
    joined = plate.union(cq.Workplane("XY").circle(10).extrude(25))
    yield "boss_joined_foot", joined.edges(at_foot).fillet(3)
    hole = plate.faces(">Z").workplane().hole(20)
    yield "hole_rounded", hole.edges(at_foot).fillet(3)
    floor = cq.selectors.BoxSelector((-11, -11, 3.9), (11, 11, 4.1))
    yield "pocket_round", plate.faces(">Z").workplane().circle(10).cutBlind(-6).edges(floor).fillet(2)
    pocket = plate.faces(">Z").workplane().rect(30, 20).cutBlind(-6)
    corners = pocket.edges(cq.selectors.BoxSelector((-16, -11, 5), (16, 11, 9))).fillet(5)
    yield "pocket_square", corners.edges(cq.selectors.BoxSelector((-16, -11, 3.9), (16, 11, 4.1))).fillet(2)
    # Across the seam of the rounding, which starts at the x axis of the boss.
    slot = cq.Workplane("XY").box(30, 4, 40, centered=(False, True, False))
    yield "boss_foot_slot", boss.edges(at_foot).fillet(3).cut(slot.translate((5, 0, 5)))


def main():
    import cadquery as cq

    os.makedirs(sys.argv[1], exist_ok=True)
    os.chdir(sys.argv[1])
    sizes = {}
    for name, body in bodies():
        cq.exporters.export(body, f"{name}.stp", exportType="STEP")
        solid = body.val()
        sizes[name] = {
            "valid": solid.isValid(),
            "solids": len(body.solids().vals()),
            "volume_mm3": round(solid.Volume(), 4),
            "area_mm2": round(solid.Area(), 4),
            "torus_mm2": [round(f.Area(), 4) for f in body.faces("%TORUS").vals()],
        }
    print(json.dumps(sizes, indent=1))


if __name__ == "__main__":
    main()
