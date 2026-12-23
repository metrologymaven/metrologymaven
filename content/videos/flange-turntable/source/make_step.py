#!/usr/bin/env python3
"""The nominal flange of `make_part.py` as an exact STEP solid (AP242), for video 2.

    python3 make_step.py OUT.step

The outline is turned about z: planes, cylinders, cones and the fillet as a torus, with six bolt holes.
Every surface is exact, nothing is approximated by triangles or splines. The dimensions are those of
`make_part.py`, in millimetres. Prints the exact volume and area, to compare with what a reader finds.
"""
import math
import sys

import make_part as part


class Step:
    def __init__(self):
        self.rows, self.seen = [], {}

    def add(self, text):
        # The same entity once, so that two faces share their edge and not two alike ones.
        if text not in self.seen:
            self.rows.append(text)
            self.seen[text] = f"#{len(self.rows)}"
        return self.seen[text]

    def point(self, p):
        return self.add(f"CARTESIAN_POINT('',({','.join(map(real, p))}))")

    def direction(self, d):
        return self.add(f"DIRECTION('',({','.join(map(real, d))}))")

    def place(self, at, axis, ref=(1, 0, 0)):
        return self.add(f"AXIS2_PLACEMENT_3D('',{self.point(at)},{self.direction(axis)},{self.direction(ref)})")

    def vertex(self, p):
        return self.add(f"VERTEX_POINT('',{self.point(p)})")

    def edge(self, a, b, curve):
        return self.add(f"EDGE_CURVE('',{self.vertex(a)},{self.vertex(b)},{curve},.T.)")

    def circle(self, centre, r):
        """The whole circle about +z, from its point at +x and back."""
        start = (centre[0] + r, centre[1], centre[2])
        return self.edge(start, start, self.add(f"CIRCLE('',{self.place(centre, (0, 0, 1))},{real(r)})"))

    def loop(self, *edges):
        """Edges with True where the loop runs along them."""
        sides = [self.add(f"ORIENTED_EDGE('',*,*,{e},{'.T.' if along else '.F.'})") for e, along in edges]
        return self.add(f"EDGE_LOOP('',({','.join(sides)}))")

    def face(self, surface, same, outer, *inner):
        bounds = [self.add(f"FACE_OUTER_BOUND('',{outer},.T.)")]
        bounds += [self.add(f"FACE_BOUND('',{loop},.T.)") for loop in inner]
        return self.add(f"ADVANCED_FACE('',({','.join(bounds)}),{surface},{'.T.' if same else '.F.'})")


def real(x):
    text = f"{x + 0.0:.15G}"
    return text.replace("E", ".E") if "E" in text and "." not in text else text if "." in text else text + "."


def solid(s):
    rim, thick, hub, top, bore = part.RIM, part.THICK, part.HUB, part.TOP, part.BORE
    f, c = part.FILLET, part.CHAMFER
    # Round the material with it on the left, so outward is on the right of every step.
    outline = [(bore, 0), (rim - c, 0), (rim, c), (rim, thick - c), (rim - c, thick), (hub + f, thick),
               (hub, thick + f), (hub, top - c), (hub - c, top), (bore, top)]
    at = lambda q: (q[0], 0.0, q[1])  # noqa: E731
    ring = lambda q: s.circle((0.0, 0.0, q[1]), q[0])  # noqa: E731
    holes = [(part.PITCH_R * math.cos(2 * math.pi * i / part.HOLES), part.PITCH_R * math.sin(2 * math.pi * i / part.HOLES))
             for i in range(part.HOLES)]
    faces = []
    for a, b in zip(outline, outline[1:] + outline[:1]):
        dr, dz = b[0] - a[0], b[1] - a[1]
        if dz == 0:
            up = dr < 0
            plane = s.add(f"PLANE('',{s.place((0, 0, a[1]), (0, 0, 1 if up else -1))})")
            loops = {a: s.loop((ring(a), True)), b: s.loop((ring(b), False))}
            outer, inner = max(a, b), min(a, b)
            drilled = outer[0] > part.PITCH_R > inner[0]
            more = [s.loop((s.circle((x, y, a[1]), part.HOLE_R), not up)) for x, y in holes] if drilled else []
            faces.append(s.face(plane, True, loops[outer], loops[inner], *more))
            continue
        if (a, b) == ((hub + f, thick), (hub, thick + f)):
            centre = (hub + f, 0.0, thick + f)
            arc = s.add(f"CIRCLE('',{s.place(centre, (0, 1, 0), (0, 0, -1))},{real(f)})")
            seam = s.edge(at(a), at(b), arc)
            surface = s.add(f"TOROIDAL_SURFACE('',{s.place((0, 0, thick + f), (0, 0, 1))},{real(hub + f)},{real(f)})")
            same = False  # The torus points away from the circle in its middle, the solid towards it.
        else:
            length = math.hypot(dr, dz)
            way = s.add(f"VECTOR('',{s.direction((dr / length, 0, dz / length))},1.)")
            seam = s.edge(at(a), at(b), s.add(f"LINE('',{s.point(at(a))},{way})"))
            if dr == 0:
                surface = s.add(f"CYLINDRICAL_SURFACE('',{s.place((0, 0, 0), (0, 0, 1))},{real(a[0])})")
                same = dz > 0
            else:
                # The axis points to where the cone is wider, and the radius is that of the narrow end.
                wide, small = (1, a) if dr * dz > 0 else (-1, max(a, b, key=lambda q: q[1]))
                angle = math.atan2(abs(dr), abs(dz))
                surface = s.add(f"CONICAL_SURFACE('',{s.place((0, 0, small[1]), (0, 0, wide))},{real(small[0])},{real(angle)})")
                same = True
        faces.append(s.face(surface, same, s.loop((ring(a), True), (seam, True), (ring(b), False), (seam, False))))
    for x, y in holes:
        low, high = ((x + part.HOLE_R, y, z) for z in (0.0, thick))
        way = s.add(f"VECTOR('',{s.direction((0, 0, 1))},1.)")
        seam = s.edge(low, high, s.add(f"LINE('',{s.point(low)},{way})"))
        bottom, lid = s.circle((x, y, 0.0), part.HOLE_R), s.circle((x, y, thick), part.HOLE_R)
        surface = s.add(f"CYLINDRICAL_SURFACE('',{s.place((x, y, 0), (0, 0, 1))},{real(part.HOLE_R)})")
        faces.append(s.face(surface, False, s.loop((seam, True), (lid, True), (seam, False), (bottom, False))))
    shell = s.add(f"CLOSED_SHELL('',({','.join(faces)}))")
    return s.add(f"MANIFOLD_SOLID_BREP('flanged hub',{shell})"), len(faces)


def exact():
    """Volume and area in closed form, from Pappus for the outline, less the bolt holes."""
    rim, thick, hub, top, bore = part.RIM, part.THICK, part.HUB, part.TOP, part.BORE
    f, c, pi = part.FILLET, part.CHAMFER, math.pi

    def chamfer(r):
        # The ring that a 45 degree chamfer takes off a cylinder of radius r: a triangle about the axis.
        return 2 * pi * (r - c / 3) * c * c / 2
    # The fillet adds a square less a quarter circle; the middle of that quarter is 4 f / 3 pi from its centre.
    square, quarter = f * f * (hub + f / 2), pi * f * f / 4 * (hub + f - 4 * f / (3 * pi))
    volume = (pi * (rim**2 - bore**2) * thick + pi * (hub**2 - bore**2) * (top - thick) - 2 * chamfer(rim)
              - chamfer(hub) + 2 * pi * (square - quarter) - part.HOLES * pi * part.HOLE_R**2 * thick)
    slope = c * math.sqrt(2)
    flat = pi * ((rim - c)**2 - bore**2) + pi * ((rim - c)**2 - (hub + f)**2) - 2 * part.HOLES * pi * part.HOLE_R**2
    walls = (2 * pi * rim * (thick - 2 * c) + 2 * pi * hub * (top - c - thick - f) + 2 * pi * bore * top
             + part.HOLES * 2 * pi * part.HOLE_R * thick)
    cones = 2 * pi * slope * (2 * (rim - c / 2) + (hub - c / 2))
    torus = 2 * pi * (pi / 2 * f) * (hub + f - 2 * f / pi)
    return volume, flat + pi * ((hub - c)**2 - bore**2) + walls + cones + torus


def main(out):
    s = Step()
    body, faces = solid(s)
    mm = s.add("(LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.))")
    rad = s.add("(NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.))")
    sr = s.add("(NAMED_UNIT(*) SI_UNIT($,.STERADIAN.) SOLID_ANGLE_UNIT())")
    fine = s.add(f"UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),{mm},'distance_accuracy_value','')")
    context = s.add(f"(GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT(({fine})) "
                    f"GLOBAL_UNIT_ASSIGNED_CONTEXT(({mm},{rad},{sr})) REPRESENTATION_CONTEXT('',''))")
    shape = s.add(f"ADVANCED_BREP_SHAPE_REPRESENTATION('',({s.place((0, 0, 0), (0, 0, 1))},{body}),{context})")
    app = s.add("APPLICATION_CONTEXT('managed model based 3d engineering')")
    s.add(f"APPLICATION_PROTOCOL_DEFINITION('international standard','ap242_managed_model_based_3d_engineering',2014,{app})")
    field = s.add(f"PRODUCT_CONTEXT('',{app},'')")
    product = s.add(f"PRODUCT('flanged hub','flanged hub','',({field}))")
    s.add(f"PRODUCT_RELATED_PRODUCT_CATEGORY('part','',({product}))")
    version = s.add(f"PRODUCT_DEFINITION_FORMATION('','',{product})")
    stage = s.add(f"PRODUCT_DEFINITION_CONTEXT('part definition',{app},'design')")
    definition = s.add(f"PRODUCT_DEFINITION('design','',{version},{stage})")
    whole = s.add(f"PRODUCT_DEFINITION_SHAPE('','',{definition})")
    s.add(f"SHAPE_DEFINITION_REPRESENTATION({whole},{shape})")
    data = "\n".join(f"#{i}={row};" for i, row in enumerate(s.rows, 1))
    head = ("ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('A made-up part for a video of Metrology Maven'),'2;1');\n"
            "FILE_NAME('flange.step','2026-12-22T00:00:00',(''),(''),'','','');\n"
            "FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));\nENDSEC;\nDATA;\n")
    with open(out, "w", encoding="ascii", newline="\n") as file:
        file.write(f"{head}{data}\nENDSEC;\nEND-ISO-10303-21;\n")
    volume, area = exact()
    print(f"{faces} faces, {volume:.6f} mm3, {area:.6f} mm2")


if __name__ == "__main__":
    main(*sys.argv[1:])
