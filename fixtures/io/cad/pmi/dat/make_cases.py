"""Hand-made AP242 datums for IO.CAD.PMI.DAT. CC-BY-4.0, Metrology Maven.

    python3 make_cases.py [--check]

The faces are only named, not described: these files test PMI, not geometry. Expected values stand
in the tests, worked out by hand from the text below.
"""
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
HEAD = """ISO-10303-21;
HEADER;
/* Hand-made file for IO.CAD.PMI.DAT (Metrology Maven), CC-BY-4.0. {note} */
FILE_DESCRIPTION(('hand-made PMI'),'2;1');
FILE_NAME('{name}','2026-12-22T00:00:00',(''),(''),'make_cases.py','Metrology Maven','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF {{ 1 0 10303 442 1 1 4 }}'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('',(0.,0.,0.));
#2=AXIS2_PLACEMENT_3D('',#1,$,$);
#3=PLANE('',#2);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11))REPRESENTATION_CONTEXT('',''));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('',(#2),#12);
#21=PRODUCT_DEFINITION_SHAPE('','',$);
#30=ADVANCED_FACE('',(),#3,.T.);
#31=ADVANCED_FACE('',(),#3,.T.);
#32=ADVANCED_FACE('',(),#3,.T.);
"""
TAIL = "ENDSEC;\nEND-ISO-10303-21;\n"


def datum(n, label):
    """Datum #5n with the feature #4n on the face #3n."""
    return (f"#4{n}=DATUM_FEATURE('','',#21,.T.);\n#7{n}=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#4{n},#20,#3{n});\n"
            f"#5{n}=DATUM('','',#21,.F.,'{label}');\n#6{n}=SHAPE_ASPECT_RELATIONSHIP('','',#4{n},#5{n});\n")


def box(number, base, modifiers="$", kind="COMPARTMENT"):
    return f"#{number}=DATUM_REFERENCE_{kind}('','',#21,.F.,{base},{modifiers});\n"


def system(boxes):
    return f"#90=DATUM_SYSTEM('','',#21,.F.,({boxes}));\n"


def simple(name):
    return f"(SIMPLE_DATUM_REFERENCE_MODIFIER(.{name}.))"


def target(number, no, form, point, sizes=""):
    """Datum target `no` of datum #50 as #number, its shape with the sizes given."""
    n = number
    return (f"#{n}=PLACED_DATUM_TARGET_FEATURE('','{form}',#21,.T.,'{no}');\n"
            f"#{n + 1}=SHAPE_ASPECT_RELATIONSHIP('','',#{n},#50);\n"
            f"#{n + 2}=CARTESIAN_POINT('',({point}));\n#{n + 3}=AXIS2_PLACEMENT_3D('orientation',#{n + 2},#5,#6);\n"
            f"#{n + 4}=SHAPE_REPRESENTATION_WITH_PARAMETERS('',(#{n + 3}{sizes}),#12);\n"
            f"#{n + 5}=PROPERTY_DEFINITION('','',#{n});\n"
            f"#{n + 6}=SHAPE_DEFINITION_REPRESENTATION(#{n + 5},#{n + 4});\n")


def size(number, name, text):
    return (f"#{number}=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()"
            f"MEASURE_WITH_UNIT(LENGTH_MEASURE({text}),#10)REPRESENTATION_ITEM('{name}'));\n")


ABC = datum(0, "A") + datum(1, "B") + datum(2, "C")
MMB = simple("MAXIMUM_MATERIAL_REQUIREMENT")
CASES = {
    "abc_drf.stp": ("Datums A, B, C on the faces #30, #31, #32; system A|B|C.",
                    ABC + box(80, "#50") + box(81, "#51") + box(82, "#52") + system("#80,#81,#82")),
    "common_ab_mmb.stp": ("System A-B|C, with the maximum material modifier on A and on B.",
                          ABC + box(83, "#50", MMB, "ELEMENT") + box(84, "#51", MMB, "ELEMENT")
                          + box(80, "COMMON_DATUM_LIST((#83,#84))") + box(81, "#52") + system("#80,#81")),
    "targets.stp": ("Datum A on face #30 with the point targets A1, A2 and the rectangle A3, 10 x 5 mm.",
                    datum(0, "A") + "#5=DIRECTION('',(0.,0.,1.));\n#6=DIRECTION('',(1.,0.,0.));\n"
                    + target(100, 1, "point", "1.5,2.,0.") + target(110, 2, "point", "9.E1,2.,0.")
                    + size(127, "target length", "10.") + size(128, "target width", "5.")
                    + target(120, 3, "rectangle", "50.,30.,0.", ",#127,#128")),
    "unknown_modifier.stp": ("System A with a modifier that no schema has.",
                             datum(0, "A") + box(80, "#50", simple("NO_SUCH_MODIFIER")) + system("#80")),
}


def main():
    wrong = []
    for name, (note, body) in CASES.items():
        text = HEAD.format(name=name, note=note) + body + TAIL
        path = HERE / name
        if "--check" not in sys.argv:
            path.write_text(text, newline="\n")
        elif not path.exists() or path.read_bytes() != text.encode():
            wrong.append(name)
    if wrong:
        sys.exit(f"other than the script makes them: {', '.join(wrong)}")
    print(f"IO.CAD.PMI.DAT fixtures: {len(CASES)} files")


if __name__ == "__main__":
    main()
