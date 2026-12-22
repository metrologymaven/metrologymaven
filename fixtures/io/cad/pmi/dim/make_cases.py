"""Hand-made AP242 dimensions for IO.CAD.PMI.DIM. CC-BY-4.0, Metrology Maven.

    python3 make_cases.py [--check]

The faces are only named, not described: these files test PMI, not geometry. Expected values stand
in the tests, worked out by hand from the text below.
"""
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
HEAD = """ISO-10303-21;
HEADER;
/* Hand-made file for IO.CAD.PMI.DIM (Metrology Maven), CC-BY-4.0. {note} */
FILE_DESCRIPTION(('hand-made PMI'),'2;1');
FILE_NAME('{name}','2026-12-22T00:00:00',(''),(''),'make_cases.py','Metrology Maven','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF {{ 1 0 10303 442 1 1 4 }}'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('',(0.,0.,0.));
#2=AXIS2_PLACEMENT_3D('',#1,$,$);
#3=PLANE('',#2);
#4=CYLINDRICAL_SURFACE('',#2,10.);
#5=CARTESIAN_POINT('',(0.,0.,50.));
#6=AXIS2_PLACEMENT_3D('',#5,$,$);
#7=PLANE('',#6);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11))REPRESENTATION_CONTEXT('',''));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('',(#2),#12);
#21=PRODUCT_DEFINITION_SHAPE('','',$);
#30=ADVANCED_FACE('left',(),#3,.T.);
#31=ADVANCED_FACE('right',(),#7,.T.);
#32=ADVANCED_FACE('hole',(),#4,.T.);
#40=SHAPE_ASPECT('left','',#21,.T.);
#41=SHAPE_ASPECT('right','',#21,.T.);
#42=SHAPE_ASPECT('hole','',#21,.T.);
#50=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#40,#20,#30);
#51=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#41,#20,#31);
#52=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#42,#20,#32);
"""
TAIL = "ENDSEC;\nEND-ISO-10303-21;\n"


def value(number, text):
    return (f"#{number}=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()"
            f"MEASURE_WITH_UNIT(LENGTH_MEASURE({text}),#10)REPRESENTATION_ITEM('nominal value'));\n")


def shown(items):
    return (f"#62=SHAPE_DIMENSION_REPRESENTATION('',({items}),#12);\n"
            "#63=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#60,#62);\n")


def plus_minus(lower, upper):
    return (f"#70=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({lower}),#10);\n"
            f"#71=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({upper}),#10);\n"
            "#72=TOLERANCE_VALUE(#70,#71);\n"
            "#73=PLUS_MINUS_TOLERANCE(#72,#60);\n")


HOLE = "#60=DIMENSIONAL_SIZE(#42,'diameter');\n"
CASES = {
    "dia_pm.stp": ("Diameter 20 +0.1 -0.05 mm on face #32.",
                   HOLE + value(61, "20.") + shown("#61") + plus_minus("-5.E-02", "0.1")),
    "distance_between.stp": ("Distance 50 +/-0.2 mm between faces #30 and #31.",
                             "#60=DIMENSIONAL_LOCATION('linear distance','',#40,#41);\n" + value(61, "50.")
                             + shown("#61") + plus_minus("-0.2", "0.2")),
    "fit_h7.stp": ("Diameter 20 H7 on face #32.",
                   HOLE + value(61, "20.") + shown("#61")
                   + "#72=LIMITS_AND_FITS('H','hole','7','');\n#73=PLUS_MINUS_TOLERANCE(#72,#60);\n"),
    "basic_only.stp": ("Theoretically exact distance 25 mm from face #30 to face #32.",
                       "#60=DIMENSIONAL_LOCATION('linear distance','',#40,#42);\n" + value(61, "25.")
                       + "#64=DESCRIPTIVE_REPRESENTATION_ITEM('','theoretical');\n" + shown("#61,#64")),
    "unknown_kind.stp": ("A size whose name is in no table.",
                         "#60=DIMENSIONAL_SIZE(#42,'toroidal minor radius');\n" + value(61, "20.")
                         + shown("#61") + plus_minus("-0.1", "0.1")),
}


def main():
    stale = []
    for name, (note, body) in CASES.items():
        text = (HEAD.format(note=note, name=name) + body + TAIL).encode("ascii")
        path = HERE / name
        if "--check" in sys.argv:
            if not path.exists() or path.read_bytes() != text:
                stale.append(name)
        else:
            path.write_bytes(text)
    if stale:
        sys.exit("not as generated: " + ", ".join(stale))


if __name__ == "__main__":
    main()
