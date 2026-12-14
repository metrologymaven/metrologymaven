#!/usr/bin/env python3
"""Independent reference for the GDT.CHAR.MODEL.TYPES fixtures (stdlib only).

Writes the RFC 8785 canonical JSON of synthetic model values, following the wire form that the
leaf's Design describes. Enumeration values and characteristic types are read here from the
pinned QIF 3.0 schema files, not from the Rust code:

- `fcf_all_modifiers.json`: feature control frames. Together they hold every value of every
  enumeration a frame uses, every zone shape, every way to give a tolerance per unit, the least
  frame of every geometric kind, and the longest composite frame of every kind that has one;
- `characteristics.json`: one characteristic for every kind, the remaining enumerations, every
  way to limit a dimension, and an extension;
- `simultaneous_groups.json`: every simultaneous requirement.

Usage: make_fixtures.py [--check]
"""

import json
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

HERE = Path(__file__).resolve().parent
XSD = HERE.parents[2] / "crates" / "fid-qif-gen" / "xsd" / "qif3" / "QIFLibrary"
XS = "{http://www.w3.org/2001/XMLSchema}"

TYPES = {}
for schema in sorted(XSD.glob("*.xsd")):
    for node in ET.parse(schema).getroot():
        if node.tag in (XS + "simpleType", XS + "complexType"):
            TYPES[node.get("name")] = node


def enum(name):
    values = [e.get("value") for e in TYPES[name].iter(XS + "enumeration")]
    assert values, name
    return values


def fixed(name, element):
    return next(e.get("fixed") for e in TYPES[name].iter(XS + "element") if e.get("name") == element)


def bases(name):
    out = []
    while name in TYPES:
        step = next((e for e in TYPES[name].iter() if e.tag in (XS + "extension", XS + "restriction")), None)
        if step is None:
            break
        name = step.get("base").split(":")[-1]
        out.append(name)
    return out


def kinds(base):
    end = "CharacteristicDefinitionType"
    return [
        n[: -len(end)] for n, t in TYPES.items() if base in bases(n) and n.endswith(end) and t.get("abstract") != "true"
    ]


def mm(text):
    return {"text": text, "unit": "mm"}


def deg(text):
    return {"text": text, "unit": "deg"}


def frame(symbol, *segments, **more):
    return {"symbol": symbol, "segments": list(segments), **more}


def segment(kind, **more):
    """The least first segment of a kind, plus `more`."""
    out = {"tolerance": mm("0.050")}
    if kind in ("Angularity", "Perpendicularity", "Parallelism"):
        out.update(material="NONE", zone_shape={"planar": {}})
    elif kind == "Position":
        out.update(material="NONE", zone_shape={"diametrical": {}})
    elif kind in ("Straightness", "Coaxiality", "Concentricity"):
        out.update(zone_shape={"diametrical": {}})
    elif kind == "SurfaceProfileNonUniform":
        out.update(to_point_tolerance=mm("0.10"))
    out.update(more)
    return {k: v for k, v in out.items() if v is not None}


POSITION_LOWER = {"tolerance": mm("0.02"), "material": "MAXIMUM", "zone_shape": {"diametrical": {}}}


def use(label, **more):
    return {"label": label, "material": "NONE", "component": "ACTUAL", **more}


def datum(target, rank="PRIMARY"):
    return {"precedence": {"known": rank}, "datum": target}


def with_datum(**more):
    return frame("Parallelism", segment("Parallelism", datums=[datum({"datum": use("A", **more)})]))


def frames():
    out = [frame(k, segment(k)) for k in kinds("GeometricCharacteristicDefinitionBaseType")]
    up = {"x": "6.1e-17", "y": "-0.5", "z": ".8660"}

    for v in enum("MaterialModifierEnumType"):
        out.append(frame("Position", segment("Position", material=v)))
        out.append(with_datum(material=v))
    for v in enum("ReferencedComponentEnumType"):
        out.append(with_datum(component=v))
    for v in enum("SubstituteFeatureAlgorithmEnumType"):
        out.append(with_datum(algorithm={"known": v}))
    for key, qif in [
        ("diameter", "DiameterModifierEnumType"),
        ("section", "SectionModifierEnumType"),
        ("reduced", "ReducedDatumEnumType"),
    ]:
        out += [with_datum(**{key: v}) for v in enum(qif)]
    out.append(with_datum(degrees_of_freedom=enum("DegreeOfFreedomEnumType")[:6]))
    out.append(with_datum(degrees_of_freedom=enum("DegreeOfFreedomEnumType")[6:] or ["X"]))
    out.append(with_datum(iso_degrees_of_freedom=enum("ISODegreeOfFreedomEnumType")[:6]))
    for flag in (
        "translation",
        "contacting_feature",
        "distance_variable",
        "fixed",
        "constrain_orientation",
        "constrain_subsequent",
    ):
        out += [with_datum(**{flag: v}) for v in (True, False)]
    for size in ({"linear": mm("10.00")}, {"diametrical": mm("8.5")}, {"basic": "BASIC"}):
        out.append(with_datum(simulator_size=size))
    out.append(with_datum(algorithm={"defined": "alg1"}, size_characteristic="size1", projected=mm("12")))
    out.append(with_datum(algorithm={"other": "two-point"}))

    ranks = enum("PrecedenceEnumType")
    out.append(
        frame("Position", segment("Position", datums=[datum({"datum": use(c)}, r) for c, r in zip("ABCDE", ranks)]))
    )
    for r in ranks[5:]:
        out.append(frame("Position", segment("Position", datums=[datum({"datum": use("F")}, r)])))
    targets = [
        {"datum": use("datum-12")},
        {"compound": {"members": [{"datum": use("A")}, {"datum": use("B", material="MAXIMUM")}]}},
        {
            "compound": {
                "members": [
                    {"compound": {"members": [{"datum": use("A")}, {"datum": use("B")}], "reduced": "SL"}},
                    {"datum": use("C")},
                ]
            }
        },
        {"nominal_feature": "feat1"},
        {"measured_feature": {"feature": "feat2", "material": "LEAST", "algorithm": {"known": "LEASTSQUARES"}}},
    ]
    for t in targets:
        out.append(frame("TotalRunout", segment("TotalRunout", datums=[datum(t)])))
    other = {"precedence": {"other": "seventh"}, "datum": {"datum": use("G")}}
    out.append(frame("CircularRunout", segment("CircularRunout", datums=[other])))

    def zones(kind, *shapes):
        return [frame(kind, segment(kind, zone_shape=z)) for z in shapes]

    for d in enum("DimensionCountEnumType"):
        for shape in ("diametrical", "non_diametrical"):
            out += zones("Position", {shape: {"dimensionality": d}})
    out += zones("Position", {"spherical": {"dimensionality": fixed("PositionSphericalZoneType", "Dimensionality")}})
    for v in enum("ZoneOrientationEnumType"):
        out += zones("Position", {"non_diametrical": {"orientation": v}})
    out += zones(
        "Position",
        {"spherical": {}},
        {"non_diametrical": {"boundary": True, "coordinate_system": "cs1", "direction": up}},
        {"diametrical": {"direction": up, "elongated": True}},
    )
    out += zones("Angularity", {"diametrical": {"direction": up}}, {"planar": {"direction": up}})
    out += zones("Straightness", {"non_diametrical": {}}, {"non_diametrical": {"direction": up}})
    out += zones("Coaxiality", {"non_diametrical": {}})
    out += zones("Concentricity", {"spherical": {}}, {"non_diametrical": {}})

    by_length = {"tolerance": mm("0.02"), "length": mm("25")}
    by_angle = {"tolerance": mm("0.02"), "angle": deg("30")}
    rectangle = {"length": mm("25"), "width": mm("10"), "orientation": up}
    units = [
        {"length": by_length},
        {"arc_length": by_length},
        {"angle": by_angle},
        {"area": {"tolerance": mm("0.02"), "patch": {"rectangle": rectangle}}},
        {"area": {"tolerance": mm("0.02"), "patch": {"circle": mm("25")}}},
        {"polar_area": {"tolerance": mm("0.02"), "angle": deg("30"), "length": mm("5")}},
    ]
    for u in units:
        out.append(frame("Cylindricity", segment("Cylindricity", per_unit=u)))
        out.append(frame("Cylindricity", segment("Cylindricity", per_unit=u, tolerance=None)))
    out.append(frame("Straightness", segment("Straightness", per_unit=units[0], tolerance=None)))
    out.append(frame("Flatness", segment("Flatness", per_unit=units[3], not_convex=True)))
    out.append(frame("Circularity", segment("Circularity", per_unit=units[2])))

    for v in enum("ExtentEnumType"):
        out.append(frame("SurfaceProfile", segment("SurfaceProfile", extent={"known": v})))
    out.append(frame("LineProfile", segment("LineProfile", extent={"other": "from J to K"})))
    tilt = dict(tangent_plane=True, max_tolerance=mm("0.2"), projected_zone=mm("30"), size_characteristic="size1")
    out.append(frame("Perpendicularity", segment("Perpendicularity", each_radial_element=True, **tilt)))
    out.append(frame("Perpendicularity", segment("Perpendicularity", each_element=False, **tilt)))
    dual = {"text": "0.0020", "unit": "in"}
    out.append(
        frame(
            "PointProfile",
            segment("PointProfile", tolerance_dual=dual, outer_disposition=mm("0.01"), offset_zone=True),
        )
    )
    out.append(
        frame(
            "SurfaceProfileNonUniform",
            segment(
                "SurfaceProfileNonUniform",
                unequal_zone=mm("0.01"),
                to_point_unequal_zone=mm("0.02"),
                variable_angle=True,
                orientation_only=False,
            ),
        )
    )
    out.append(
        frame("SurfaceProfileNonUniform", segment("SurfaceProfileNonUniform", to_point_outer_disposition=mm("0.02")))
    )
    out.append(
        frame("Position", segment("Position", to_point_tolerance=mm("0.1"), orientation_only=True, max_tolerance=mm("1")))
    )

    plain = {"tolerance": mm("0.02"), "designator": "12.2"}
    for kind, count, lower in [
        ("Position", 4, POSITION_LOWER),
        ("LineProfile", 4, plain),
        ("PointProfile", 4, plain),
        ("SurfaceProfile", 4, {**plain, "outer_disposition": mm("0")}),
        ("SurfaceProfileNonUniform", 4, plain),
        ("Symmetry", 3, plain),
    ]:
        out.append(frame(kind, segment(kind), *[lower] * (count - 1)))
    return out


def user_unit(**more):
    grit = {"text": "240.", "unit": "grit"}
    return {"value": grit, "max": {**grit, "text": "260"}, "as_limits": True, **more}


# What QIF demands of the nominal of some kinds besides the references.
NOMINAL_MUST = {
    "LinearCoordinate": {"coordinate_direction": {"linear": "XAXIS"}},
    "AngularCoordinate": {"coordinate_direction": {"angular": "POLAR"}},
    "AngleFrom": {"analysis_mode": {"angle": "TWODIMENSIONAL"}},
    "AngleBetween": {"analysis_mode": {"angle": "THREEDIMENSIONAL"}},
    "DistanceFrom": {"analysis_mode": {"distance": "ONEDIMENSIONAL"}},
    "DistanceBetween": {"analysis_mode": {"distance": "TWODIMENSIONAL"}},
    "ConicalTaper": {"distance": mm("100")},
    "FlatTaper": {"distance": mm("100.0")},
    "LineProfile": {"vector": {"x": "0", "y": "0", "z": "1E0"}},
    "UserDefinedUnit": {"user_unit": user_unit()},
}


def characteristics():
    out = []

    def add(kind, **more):
        parts = {"id": f"c{len(out) + 1}", "kind": {"qif": kind}, "definition": {}}
        own = TYPES[kind + "CharacteristicDefinitionType"].iter(XS + "element")
        if any(e.get("name") == "WhatToMeasure" for e in own):
            parts["what_to_measure"] = "Wall at the thinnest place."
        parts.update(more)
        out.append(parts)

    geometric = kinds("GeometricCharacteristicDefinitionBaseType")

    def family(kind):
        own = [kind + "CharacteristicDefinitionType"]
        for name in own + bases(own[0]):
            if name in TYPES:
                for e in TYPES[name].iter(XS + "element"):
                    if e.get("name") == "Tolerance":
                        return e.get("type")
        return ""

    for kind in kinds("CharacteristicDefinitionBaseType"):
        sized = "DimensionalCharacteristicDefinitionBaseType" in bases(kind + "CharacteristicDefinitionType")
        must = NOMINAL_MUST.get(kind, {})
        if kind in geometric:
            add(kind, fcf=frame(kind, segment(kind)), **({"nominal": must} if must else {}))
        elif sized and family(kind) == "LinearToleranceType":
            limits = {"max": mm("0.10"), "min": mm("-0.050"), "as_limits": False}
            add(kind, dimension={"limits": {"linear": limits}}, nominal={"target": {"length": mm("25.400")}, **must})
        elif sized:
            limits = {"max": deg("0.5"), "as_limits": False}
            add(kind, dimension={"limits": {"angular": limits}}, nominal={"target": {"angle": deg("45.0")}, **must})
        else:
            add(kind, **({"nominal": must} if must else {}))

    def flat(**definition):
        add("Flatness", definition=definition, fcf=frame("Flatness", segment("Flatness")))

    def diameter(limits, **more):
        add("Diameter", dimension={"limits": limits, **more})

    for flag in (
        "free_state",
        "statistical",
        "common_zone",
        "common_tolerance",
        "median_feature",
        "envelope_requirement",
        "independency",
        "united_or_continuous_feature",
        "separate_zone",
    ):
        flat(**{flag: True})
        flat(**{flag: False})
    flat(name="FLAT-1", designator="12.1", description="Top face.\nSecond line.")
    for v in enum("AssociatedTolerancedFeatureSpecificationElementEnumType"):
        flat(toleranced_association=v)
    ways = enum("ReferenceFeatureAssociationSpecificationElementEnumType")
    measures = enum("ReferenceFeatureAssociationSpecificationParameterEnumType")
    for i in range(max(len(ways), len(measures))):
        flat(
            reference_element={"association": ways[i % len(ways)], "parameter": measures[i % len(measures)]}
        )
    for v in enum("ModifyingPlaneEnumType"):
        for key in ("direction_feature", "collection_plane", "orientation_plane"):
            flat(**{key: {"relation": v, "datum": "A"}})
    for v in enum("IntersectionPlaneEnumType"):
        flat(intersection_plane={"relation": v, "datum": "B"})

    one = {"linear": {"min": mm("9.98"), "as_limits": True}}
    for v in enum("DimensionModifierEnumType"):
        diameter(one, dimension_type=v)
    for v in enum("DimensionDeterminationEnumType"):
        diameter(one, modifiers={"determination": v})
    for v in enum("SignificantDimensionEnumType"):
        diameter(one, modifiers={"significance": v})
    for v in enum("SectionModifierEnumType"):
        diameter(one, modifiers={"section": v})
    for v in enum("NonToleranceEnumType"):
        diameter({"not_toleranced": v})
    for v, form in zip(enum("LimitsAndFitsZoneVarianceType"), ("H", "h")):
        diameter({"fit": {"zone": v, "form": form, "grade": "7"}})
    add("Radius", dimension={"limits": one, "controlled_radius": True})
    both = {"target": {"length": mm("10.00")}, "target_dual": {"text": "0.3937", "unit": "in"}}
    add("Width", dimension={"limits": one}, nominal=both)
    add("Width", dimension={"limits": one}, nominal={"target_dual": both["target_dual"]})
    for v in enum("LinearCoordinateDirectionEnumType"):
        add("LinearCoordinate", dimension={"limits": one}, nominal={"coordinate_direction": {"linear": v}})
    half = {"angular": {"min": deg("0.5"), "as_limits": False}}
    for v in enum("AngularCoordinateDirectionEnumType"):
        add("AngularCoordinate", dimension={"limits": half}, nominal={"coordinate_direction": {"angular": v}})
    for v in enum("AngleBetweenAnalysisModeEnumType"):
        add("AngleBetween", dimension={"limits": half}, nominal={"analysis_mode": {"angle": v}})
    for v in enum("DistanceBetweenAnalysisModeEnumType"):
        add("DistanceBetween", dimension={"limits": one}, nominal={"analysis_mode": {"distance": v}})
    least = {"text": "-.5", "unit": "grit"}
    add("UserDefinedUnit", nominal={"user_unit": user_unit(min=least, as_limits=False)})
    add(
        "Position",
        fcf=frame("Position", segment("Position"), POSITION_LOWER),
        simultaneous_groups=["sim1", "low1"],
    )
    profile = frame("SurfaceProfile", segment("SurfaceProfile"))
    add("SurfaceProfile", fcf=profile, nominal={"target": {"length": mm("0")}})
    diameter({"defined": {"definition": "tol1", "as_limits": False}})
    inch = {"text": "0.3937", "unit": "in"}
    diameter({"linear": {"max": mm("10.00"), "max_dual": inch, "min": mm("9.9"), "min_dual": inch, "as_limits": True}})

    best = {"known": enum("SubstituteFeatureAlgorithmEnumType")[0]}
    seen = {"features": ["f1", "f2"], "devices": ["cmm1"]}
    for v in enum("CharacteristicStatusEnumType"):
        add("Thread", measurement={"status": {"known": v}})
    add(
        "SurfaceTexture",
        nominal={"id": "41", "features": ["n1"], "algorithm": best},
        item={"id": "42", "name": "Item 1", "designator": "7.1", "algorithm": best, **seen},
        measurement={
            "id": "43",
            "status": {"other": "on hold"},
            "nonconformance": "See report 12.",
            "algorithm": best,
            **seen,
        },
        simultaneous_groups=["sim1"],
        ext_attrs=[{"name": "erp-key", "value": "A-17\nB-2"}, {"name": "erp-key"}],
    )
    payload = {"anything": [1, 2.5, None, {"b": "ä", "a": True}]}
    extension = {"owner": "scan.cmp", "kind": "comparison_point", "schema_version": "1.0.0", "payload": payload}
    out.append({"id": "ext-1", "kind": {"extension": extension}, "definition": {}})
    return out


def groups():
    out = [{"id": f"sim{i}", "requirement": v} for i, v in enumerate(enum("SimultaneousRequirementEnumType"), 1)]
    for i, v in enumerate(enum("CompositeSegmentLowerLevelEnumType"), 1):
        out.append({"id": f"low{i}", "requirement": enum("SimultaneousRequirementEnumType")[0], "level": v})
    return out


def canonical(value):
    # Keys are ASCII and the only numbers are 1 and 2.5, so this equals RFC 8785.
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def main():
    files = {
        "fcf_all_modifiers.json": canonical(frames()),
        "characteristics.json": canonical(characteristics()),
        "simultaneous_groups.json": canonical(groups()),
    }
    bad = []
    for name, text in files.items():
        path = HERE / name
        data = text.encode("utf-8")
        if "--check" in sys.argv[1:]:
            if not path.exists() or path.read_bytes() != data:
                bad.append(name)
        else:
            path.write_bytes(data)
    if bad:
        print("stale: " + ", ".join(bad))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
