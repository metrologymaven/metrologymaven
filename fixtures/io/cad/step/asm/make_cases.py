#!/usr/bin/env python3
"""Fixture generator for spec node IO.CAD.STEP.ASM (Metrology Maven).

CC-BY-4.0 project data. Every fixture is an invented assembly written by this script (D-038):
no exporter output, no third-party STEP file or dataset, no standards text. The shapes come
from the generator of IO.CAD.STEP.BREP next door. Lengths are millimetres. The expected paths
and placements are written by hand in crates/fid-io-step/tests/asm.rs.

Run (stdlib only, Python 3.8+):
  python fixtures/io/cad/step/asm/make_cases.py           # rewrite the fixtures
  python fixtures/io/cad/step/asm/make_cases.py --check   # fail if any file is stale
"""

import importlib.util
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("brep_cases", HERE.parent / "brep" / "make_cases.py")
brep = importlib.util.module_from_spec(_spec)
sys.dont_write_bytecode = True
_spec.loader.exec_module(brep)
Step, box_at, solid, refs, num, CONTEXT = brep.Step, brep.box_at, brep.solid, brep.refs, brep.num, brep.CONTEXT

ORIGIN = ((0, 0, 0), (0, 0, 1), (1, 0, 0))


class Assembly:
    def __init__(self, name, note):
        self.s = Step(name, note)
        app = self.s.add("APPLICATION_CONTEXT('invented')")
        self.product_context = self.s.add("PRODUCT_CONTEXT('',#{},'mechanical')".format(app))
        self.definition_context = self.s.add("PRODUCT_DEFINITION_CONTEXT('part definition',#{},'design')".format(app))

    def box(self, o, size, name):
        s = self.s
        s.vertices, s.edges = {}, {}  # every body has its own topology
        return solid(s, name, box_at(s, o, size))

    def part(self, number, name, items):
        """A product whose shape representation holds `items`; returns (definition, representation)."""
        s = self.s
        p = s.add("PRODUCT('{}','{}','',(#{}))".format(number, name, self.product_context))
        f = s.add("PRODUCT_DEFINITION_FORMATION('','',#{})".format(p))
        d = s.add("PRODUCT_DEFINITION('design','',#{},#{})".format(f, self.definition_context))
        shape = s.add("PRODUCT_DEFINITION_SHAPE('','',#{})".format(d))
        rep = s.add("SHAPE_REPRESENTATION('{}',{},#{})".format(name, refs(items), CONTEXT))
        s.add("SHAPE_DEFINITION_REPRESENTATION(#{},#{})".format(shape, rep))
        return d, rep

    def linked(self, rep, bodies):
        """The bodies in a representation of their own, as most exporters write them."""
        s = self.s
        b = s.add("ADVANCED_BREP_SHAPE_REPRESENTATION('',{},#{})".format(refs(bodies), CONTEXT))
        s.add("SHAPE_REPRESENTATION_RELATIONSHIP('','',#{},#{})".format(rep, b))

    def use(self, parent, child, name, op, child_first=True):
        """An occurrence of child in parent; `op` is the transformation entity."""
        s = self.s
        (pd, pr), (cd, cr) = parent, child
        n = s.add("NEXT_ASSEMBLY_USAGE_OCCURRENCE('{0}','{0}','',#{1},#{2},$)".format(name, pd, cd))
        shape = s.add("PRODUCT_DEFINITION_SHAPE('','',#{})".format(n))
        a, b = (cr, pr) if child_first else (pr, cr)
        rel = s.add(
            "(REPRESENTATION_RELATIONSHIP('','',#{},#{})REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION(#{})SHAPE_REPRESENTATION_RELATIONSHIP())".format(a, b, op)
        )
        s.add("CONTEXT_DEPENDENT_SHAPE_REPRESENTATION(#{},#{})".format(rel, shape))
        return n

    def move(self, a, b):
        return self.s.add("ITEM_DEFINED_TRANSFORMATION('','',#{},#{})".format(a, b))


def two_bolts():
    a = Assembly("two_bolts.stp", "AC-1: a plate that holds the same bolt twice, at (10,0,0) and (30,0,0) mm.")
    s = a.s
    home = s.axis2(*ORIGIN)
    at = [s.axis2((x, 0, 0), (0, 0, 1), (1, 0, 0)) for x in (10, 30)]
    plate = a.part("P-1", "plate", [home, a.box((0, -10, -5), (40, 20, 5), "plate")] + at)
    bolt_home = s.axis2(*ORIGIN)
    bolt = a.part("B-1", "bolt", [bolt_home])
    a.linked(bolt[1], [a.box((-2, -2, 0), (4, 4, 8), "bolt")])
    for k, there in enumerate(at):
        a.use(plate, bolt, "bolt {}".format(k + 1), a.move(bolt_home, there))
    return s.text([])


def nested():
    a = Assembly("nested.stp", "AC-2: three levels; quarter turns, a shifted child frame, and one relation with the parent first.")
    s = a.s
    # machine > arm (twice) > pin (once, by a relation that names the parent first)
    left = s.axis2((100, 0, 0), (0, 0, 1), (1, 0, 0))
    right = s.axis2((0, 200, 0), (0, 0, 1), (0, 1, 0))
    machine = a.part("M", "machine", [left, right])
    arm_home = s.axis2(*ORIGIN)
    arm_pin = s.axis2((0, 0, 50), (1, 0, 0), (0, 1, 0))
    arm = a.part("A", "arm", [arm_home, arm_pin, a.box((0, 0, 0), (10, 10, 50), "arm")])
    # The pin's own frame is not its origin.
    pin_foot = s.axis2((1, 2, 3), (0, 0, 1), (1, 0, 0))
    pin = a.part("P", "pin", [pin_foot, a.box((0, 0, 0), (2, 4, 6), "pin")])
    a.use(machine, arm, "left", a.move(arm_home, left))
    a.use(machine, arm, "right", a.move(arm_home, right))
    a.use(arm, pin, "pin", a.move(arm_pin, pin_foot), child_first=False)
    return s.text([])


def operator(s, o, x, y, z, scale=1):
    d = [s.direction(v) for v in (x, y, z)]
    p = s.point(o)
    return s.add("CARTESIAN_TRANSFORMATION_OPERATOR_3D('','','',#{},#{},#{},{},#{})".format(d[0], d[1], p, num(scale), d[2]))


def mirror():
    a = Assembly("mirror.stp", "AC-3: one part placed four times by operators: a turn, a mirror, a scaling and a shear.")
    s = a.s
    root = a.part("R", "root", [s.axis2(*ORIGIN)])
    part = a.part("H", "hand", [s.axis2(*ORIGIN), a.box((0, 0, 0), (3, 4, 5), "hand")])
    x, y, z = (1, 0, 0), (0, 1, 0), (0, 0, 1)
    a.use(root, part, "turned", operator(s, (7, 0, 0), y, (-1, 0, 0), z))
    a.use(root, part, "mirrored", operator(s, (0, 0, 0), (-1, 0, 0), y, z))
    a.use(root, part, "scaled", operator(s, (0, 0, 0), x, y, z, 2))
    a.use(root, part, "sheared", operator(s, (0, 0, 0), x, (0.6, 0.8, 0), z))
    return s.text([])


def cycle():
    a = Assembly("cycle.stp", "AC-4: three parts that hold each other in a ring.")
    s = a.s
    home = s.axis2(*ORIGIN)
    ring = [a.part(n, n, [home]) for n in ("one", "two", "three")]
    for k in range(3):
        a.use(ring[k], ring[(k + 1) % 3], "u{}".format(k), a.move(home, home))
    return s.text([])


def mapped():
    a = Assembly("mapped.stp", "No products: a representation placed twice by mapped items, next to a body of its own.")
    s = a.s
    foot = s.axis2((5, 0, 0), (0, 0, 1), (1, 0, 0))
    inner = s.add("ADVANCED_BREP_SHAPE_REPRESENTATION('screw',{},#{})".format(refs([foot, a.box((0, 0, 0), (5, 5, 5), "screw")]), CONTEXT))
    m = s.add("REPRESENTATION_MAP(#{},#{})".format(foot, inner))
    items = [a.box((50, 0, 0), (10, 10, 10), "base")]
    for o, z, x in (((10, 0, 0), (0, 0, 1), (1, 0, 0)), ((0, 20, 0), (0, 0, 1), (0, 1, 0))):
        items.append(s.add("MAPPED_ITEM('',#{},#{})".format(m, s.axis2(o, z, x))))
    brep.shape(s, items, "outer")
    return s.text([])


FILES = {"two_bolts.stp": two_bolts, "nested.stp": nested, "mirror.stp": mirror, "cycle.stp": cycle, "mapped.stp": mapped}

if __name__ == "__main__":
    brep.main(HERE, FILES, sys.argv[1:])
