"""Hand-made AP242 geometric tolerances for IO.CAD.PMI.TOL. CC-BY-4.0, Metrology Maven.

    python3 make_cases.py [--check]

The faces are only named, not described: these files test PMI, not geometry. Expected values stand
in the tests, worked out by hand from the text below.
"""
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
HEAD = """ISO-10303-21;
HEADER;
/* Hand-made file for IO.CAD.PMI.TOL (Metrology Maven), CC-BY-4.0. {note} */
FILE_DESCRIPTION(('hand-made PMI'),'2;1');
FILE_NAME('{name}','2026-12-22T00:00:00',(''),(''),'make_cases.py','Metrology Maven','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF {{ 1 0 10303 442 1 1 4 }}'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('',(0.,0.,0.));
#2=AXIS2_PLACEMENT_3D('',#1,$,$);
#3=PLANE('',#2);
#4=CYLINDRICAL_SURFACE('',#2,10.);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11))REPRESENTATION_CONTEXT('',''));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('',(#2),#12);
#21=PRODUCT_DEFINITION_SHAPE('','',$);
#30=ADVANCED_FACE('A',(),#3,.T.);
#31=ADVANCED_FACE('B',(),#3,.T.);
#32=ADVANCED_FACE('C',(),#3,.T.);
#33=ADVANCED_FACE('hole',(),#4,.T.);
#34=ADVANCED_FACE('top',(),#3,.T.);
#43=SHAPE_ASPECT('','',#21,.T.);
#44=SHAPE_ASPECT('','',#21,.T.);
#73=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#43,#20,#33);
#74=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#44,#20,#34);
"""
TAIL = "ENDSEC;\nEND-ISO-10303-21;\n"


def datum(n, label):
    """Datum #5n with the feature #4n on the face #3n, and the box #8n that names it."""
    return (f"#4{n}=DATUM_FEATURE('','',#21,.T.);\n#7{n}=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#4{n},#20,#3{n});\n"
            f"#5{n}=DATUM('','',#21,.F.,'{label}');\n#6{n}=SHAPE_ASPECT_RELATIONSHIP('','',#4{n},#5{n});\n"
            f"#8{n}=DATUM_REFERENCE_COMPARTMENT('','',#21,.F.,#5{n},$);\n")


def length(n, text):
    return f"#{n}=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({text}),#10);\n"


ABC = datum(0, "A") + datum(1, "B") + datum(2, "C") + "#90=DATUM_SYSTEM('','',#21,.F.,(#80,#81,#82));\n"
ROUND = "#102=TOLERANCE_ZONE('','',#21,.F.,(#100),#103);\n#103=TOLERANCE_ZONE_FORM('cylindrical or circular');\n"
MMC = ("#100=(GEOMETRIC_TOLERANCE('','',#101,#43)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#90))"
       "GEOMETRIC_TOLERANCE_WITH_MODIFIERS((.MAXIMUM_MATERIAL_REQUIREMENT.))POSITION_TOLERANCE());\n")
CASES = {
    "position_mmc_abc.stp": ("Position of diameter 0.1 at maximum material to A|B|C on the hole #33.",
                             ABC + length(101, "0.1") + MMC + ROUND),
    "profile_unequal.stp": ("Surface profile 0.4 with the displacement 0.1 to A|B|C on #34.",
                            ABC + length(101, "0.4") + length(104, "0.1")
                            + "#100=(GEOMETRIC_TOLERANCE('','',#101,#44)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#90))"
                              "SURFACE_PROFILE_TOLERANCE()UNEQUALLY_DISPOSED_GEOMETRIC_TOLERANCE(#104));\n"),
    "flatness_per_area.stp": ("Flatness 0.01 for each 25 x 20 mm on #34.",
                              length(101, "1.E-2") + length(104, "25.") + length(105, "20.")
                              + "#100=(FLATNESS_TOLERANCE()GEOMETRIC_TOLERANCE('','',#101,#44)"
                                "GEOMETRIC_TOLERANCE_WITH_DEFINED_AREA_UNIT(.RECTANGULAR.,#105)"
                                "GEOMETRIC_TOLERANCE_WITH_DEFINED_UNIT(#104));\n"),
    "composite.stp": ("Composite position 0.5 to A|B|C over 0.2 to A on the hole #33.",
                      ABC + "#91=DATUM_SYSTEM('','',#21,.F.,(#80));\n" + length(101, "0.5") + length(111, "0.2")
                      + "#100=(GEOMETRIC_TOLERANCE('','',#101,#43)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#90))"
                        "POSITION_TOLERANCE());\n"
                        "#110=(GEOMETRIC_TOLERANCE('','',#111,#43)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#91))"
                        "POSITION_TOLERANCE());\n" + ROUND.replace("(#100)", "(#100,#110)")
                      + "#120=GEOMETRIC_TOLERANCE_RELATIONSHIP('composite','',#100,#110);\n"),
}


def main():
    stale = []
    for name, (note, body) in CASES.items():
        text = (HEAD.format(note=note, name=name) + body + TAIL).encode("ascii")
        path = HERE / name
        if "--check" not in sys.argv:
            path.write_bytes(text)
        elif not path.exists() or path.read_bytes() != text:
            stale.append(name)
    if stale:
        sys.exit("not as generated: " + ", ".join(stale))


if __name__ == "__main__":
    main()
