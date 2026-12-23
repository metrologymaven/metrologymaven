//! Acceptance criteria of `IO.CAD.PMI.DIM`. Expected values are worked out by hand from the text
//! of the files, or are what the independent exporter was asked for (`occt/make_parts.py`).
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_gdt::chars::model::charac::{CharacteristicParts, Target, ToleranceLimits};
use fid_gdt::chars::model::enums::{DimensionDetermination, FitZone, SectionModifier};
use fid_gdt::chars::model::{CharacteristicKind, QifKind};
use fid_geo_frame::units::AuthoredQuantity;
use fid_io_pmi::dim::{
    entity_id, map_dimensions, map_dimensions_with, plain_number, Ask, DimMapOut, Doubt, MappedDimension, Remark,
    LOCATION_KINDS, SIZE_KINDS, WORDS,
};
use fid_io_pmi::{read_pmi, PmiBound, PmiError, PmiOptions};
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::{parse_with, resolve_header, HeaderOptions, ParseOptions};
use fid_types::Digest;
use std::path::Path;

fn file(name: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/pmi");
    std::fs::read_to_string(dir.join(name)).unwrap()
}

/// The mapper takes the digest from its caller, so any one will do.
fn digest(_: &str) -> Digest {
    Digest::from_bytes([0xab; 32])
}

fn map(text: &str) -> DimMapOut {
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    let p21 = parse_with(text.as_bytes(), &mut budget, &ParseOptions::default()).unwrap();
    let header = resolve_header(&p21, &HeaderOptions::default()).unwrap();
    map_dimensions(&read_pmi(&p21, &header).unwrap(), &digest(text)).unwrap()
}

/// How many of each list: characteristics, basics, untoleranced, unsupported.
fn counts(o: &DimMapOut) -> [usize; 4] {
    [o.characteristics.len(), o.basics.len(), o.untoleranced.len(), o.unsupported.len()]
}

fn only(text: &str) -> MappedDimension {
    let mut o = map(text);
    assert_eq!(counts(&o), [1, 0, 0, 0], "{o:?}");
    o.characteristics.remove(0)
}

fn kind(m: &MappedDimension) -> QifKind {
    let CharacteristicKind::Qif(k) = m.characteristic.parts().kind else { panic!() };
    k
}

fn q(q: &AuthoredQuantity) -> String {
    format!("{} {}", q.text(), q.unit().symbol())
}

/// Lower and upper limit, and whether they are limits of size.
fn limits(m: &MappedDimension) -> (Option<String>, Option<String>, bool) {
    match &m.characteristic.parts().dimension.as_ref().unwrap().limits {
        ToleranceLimits::Linear(l) => {
            (l.min.as_ref().map(|v| q(v.quantity())), l.max.as_ref().map(|v| q(v.quantity())), l.as_limits)
        }
        ToleranceLimits::Angular(l) => {
            (l.min.as_ref().map(|v| q(v.quantity())), l.max.as_ref().map(|v| q(v.quantity())), l.as_limits)
        }
        other => panic!("{other:?}"),
    }
}

fn some(s: &str) -> Option<String> {
    Some(s.to_string())
}

fn features(parts: &CharacteristicParts) -> Vec<String> {
    parts.item.as_ref().unwrap().features.iter().map(|f| f.as_str().to_string()).collect()
}

/// The single unsupported dimension: cause, the entity that is the reason, and the name.
fn refused(text: &str) -> (&'static str, u64, String) {
    let o = map(text);
    assert_eq!(counts(&o), [0, 0, 0, 1], "{o:?}");
    let u = &o.unsupported[0];
    assert_eq!(u.entity, 60);
    (u.cause, u.because, u.name.as_ref().map(|n| n.as_display().to_string()).unwrap_or_default())
}

#[test]
fn ac1_a_diameter_with_deviations() {
    let text = file("dim/dia_pm.stp");
    let m = only(&text);
    assert_eq!((m.entity, kind(&m), m.faces.as_slice()), (60, QifKind::Diameter, &[32][..]));
    assert_eq!(limits(&m), (some("-0.05 mm"), some("0.1 mm"), false));
    let parts = m.characteristic.parts();
    let Some(Target::Length(target)) = &parts.nominal.as_ref().unwrap().target else { panic!() };
    assert_eq!(q(target.quantity()), "20 mm");
    assert_eq!(&*m.value.as_ref().unwrap().lexeme, "20.");
    assert_eq!((m.asks.len(), m.doubts.len()), (0, 0));
    // The IDs name the file and the entity.
    assert_eq!(features(parts), [entity_id(&digest(&text), 32)]);
    assert_eq!(parts.id.as_str(), entity_id(&digest(&text), 60));
    assert!(parts.id.as_str().starts_with("step.") && parts.id.as_str().ends_with(".60"));
}

#[test]
fn ac2_a_distance_asks_for_what_the_file_does_not_say() {
    let m = only(&file("dim/distance_between.stp"));
    assert_eq!((kind(&m), m.faces.as_slice()), (QifKind::DistanceBetween, &[30, 31][..]));
    assert_eq!(limits(&m), (some("-0.2 mm"), some("0.2 mm"), false));
    assert!(m.characteristic.parts().nominal.is_none());
    assert_eq!(q(&m.value.unwrap().quantity), "50 mm");
    assert_eq!(m.asks, [Ask::AnalysisMode]);
}

#[test]
fn ac3_a_fit_stays_a_fit() {
    let text = file("dim/fit_h7.stp");
    let m = only(&text);
    let ToleranceLimits::Fit(f) = &m.characteristic.parts().dimension.as_ref().unwrap().limits else { panic!() };
    assert_eq!((f.zone, f.form.as_str(), f.grade.as_str()), (FitZone::Hole, "H", "7"));
    assert_eq!(refused(&text.replace("'hole','7'", "'bore','7'")).0, "fit_zone_unknown");
    assert_eq!(refused(&text.replace("'diameter'", "'radius'")).0, "model_refuses");
}

#[test]
fn ac4_basic_untoleranced_and_reference() {
    let text = file("dim/basic_only.stp");
    let o = map(&text);
    assert_eq!(counts(&o), [0, 1, 0, 0]);
    assert_eq!(
        (q(&o.basics[0].value.as_ref().unwrap().quantity), o.basics[0].faces.as_slice()),
        ("25 mm".into(), &[30, 32][..])
    );
    let o = map(&text.replace("(#61,#64)", "(#61)"));
    assert_eq!((counts(&o), o.untoleranced[0].reference), ([0, 0, 1, 0], false));
    let o = map(&text.replace("'theoretical'", "'auxiliary'"));
    assert_eq!((counts(&o), o.untoleranced[0].reference), ([0, 0, 1, 0], true));
}

#[test]
fn ac5_what_no_table_has_is_named() {
    let text = file("dim/unknown_kind.stp");
    assert_eq!(refused(&text), ("kind_unknown", 60, "toroidal minor radius".into()));
    let dia = file("dim/dia_pm.stp");
    let with = |more: &str, items: &str| dia.replace("#70=", &format!("{more}\n#70=")).replace("(#61),#12", items);
    let word = |w: &str| with(&format!("#64=DESCRIPTIVE_REPRESENTATION_ITEM('','{w}');"), "(#61,#64),#12");
    assert_eq!(refused(&word("as shown")), ("modifier_unknown", 64, "as shown".into()));
    assert_eq!(refused(&word("controlled radius")).0, "modifier_conflict");
    assert_eq!(refused(&word("square")).0, "modifier_conflict");
    assert_eq!(refused(&word("theoretical")).0, "tolerance_conflict");
    let two = with(
        "#64=DESCRIPTIVE_REPRESENTATION_ITEM('','two point size');\n#65=DESCRIPTIVE_REPRESENTATION_ITEM('','volume diameter calculated size');",
        "(#61,#64,#65),#12",
    );
    assert_eq!(refused(&two), ("modifier_conflict", 65, String::new()));
    let other = with("#64=VALUE_REPRESENTATION_ITEM('',COUNT_MEASURE(3.));", "(#61,#64),#12");
    assert_eq!(refused(&other), ("representation_item_unknown", 64, "VALUE_REPRESENTATION_ITEM".into()));
}

#[test]
fn broken_and_contradictory_dimensions_are_refused_one_by_one() {
    let dia = file("dim/dia_pm.stp");
    let cases = [
        ("#72,#60);", "#72,#60);\n#74=PLUS_MINUS_TOLERANCE(#72,#60);", "tolerance_conflict", 74),
        ("LENGTH_MEASURE(0.1),#10", "LENGTH_MEASURE(0.1),#11", "unit_mismatch", 71),
        ("LENGTH_MEASURE(0.1),#10", "LENGTH_MEASURE(0.1),#1", "unit_unresolved", 71),
        ("LENGTH_MEASURE(0.1),#10", "'much',#10", "value_is_no_number", 71),
        ("(-5.E-02)", "(0.2)", "model_refuses", 60),
        ("#52=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#42,#20,#32);\n", "", "no_geometry", 42),
        ("DIMENSIONAL_SIZE(#42,", "DIMENSIONAL_SIZE(#99,", "reference_undefined", 99),
        ("(#61),#12", "(#61,#98),#12", "reference_undefined", 98),
        ("(#61),#12", "(),#12", "no_value", 60),
        ("TOLERANCE_VALUE(#70,#71)", "TOLERANCE_VALUE(#70,$)", "tolerance_incomplete", 72),
        (
            "#60,#62);",
            "#60,#62);\n#65=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#60,#62);",
            "several_representations",
            65,
        ),
        ("#60,#62);", "#60,#62);\n#65=DIMENSIONAL_NOTE_X(#60);", "companion_not_supported", 65),
    ];
    for (from, to, cause, because) in cases {
        assert!(dia.contains(from), "{from}");
        let r = refused(&dia.replacen(from, to, 1));
        assert_eq!((r.0, r.1), (cause, because), "{to}");
    }
}

#[test]
fn ac6_dimensions_of_an_independent_program() {
    let occt = |n: &str| map(&file(&format!("occt/{n}.stp")));
    let one = |n: &str| only(&file(&format!("occt/{n}.stp")));
    // The faces are those the case names: #459 the first hole, #17 and #452 the ends in x.
    let nominal = |m: &MappedDimension| q(&m.value.as_ref().unwrap().quantity);
    let m = one("dia_pm");
    assert_eq!((kind(&m), limits(&m)), (QifKind::Diameter, (some("-0.05 mm"), some("0.1 mm"), false)));
    assert_eq!((nominal(&m), m.faces.as_slice()), ("10 mm".into(), &[459][..]));
    let m = one("distance");
    assert_eq!((kind(&m), limits(&m)), (QifKind::DistanceBetween, (some("-0.2 mm"), some("0.2 mm"), false)));
    assert_eq!((nominal(&m), m.sides), ("100 mm".into(), Some([vec![17], vec![452]])));
    let m = one("dim_modifiers");
    let d = &m.characteristic.parts().definition;
    assert_eq!((d.statistical, d.free_state), (Some(true), Some(true)));
    let m = one("dim_max");
    assert_eq!(limits(&m), (None, some("10 mm"), true));
    let m = one("square");
    let modifiers = m.characteristic.parts().dimension.as_ref().unwrap().modifiers.clone().unwrap();
    assert_eq!((kind(&m), m.faces.len()), (QifKind::Square, 2));
    assert_eq!(
        (modifiers.determination, modifiers.section),
        (Some(DimensionDetermination::Lp), None::<SectionModifier>)
    );
    let o = occt("basic");
    assert_eq!((counts(&o), o.untoleranced[0].faces.len()), ([0, 0, 1, 0], 2));
    let o = occt("centre_outer");
    assert_eq!((counts(&o), o.unsupported[0].cause), ([0, 0, 0, 1], "kind_unknown"));
    // That exporter writes another grade than it was given; the file is taken by its word.
    let ToleranceLimits::Fit(f) = one("fit_h7").characteristic.into_parts().dimension.unwrap().limits else { panic!() };
    assert_eq!((f.form.as_str(), f.grade.as_str()), ("H", "9"));
    assert_eq!(counts(&occt("position_mmc_abc")), [0; 4]);
}

#[test]
fn ac7_numbers_move_their_digits_only() {
    let cases = [
        ("20.", "20"),
        ("5.E-02", "0.05"),
        ("-5.E-02", "-0.05"),
        ("1.25E1", "12.5"),
        ("0.", "0"),
        ("007.50", "7.50"),
        ("+3.", "3"),
        ("-0.", "0"),
        ("1.E3", "1000"),
        ("12.5E-1", "1.25"),
        ("40", "40"),
        ("0.1E1", "1"),
    ];
    for (from, to) in cases {
        assert_eq!(plain_number(from).as_deref(), Some(to), "{from}");
        let same = |t: &str| t.parse::<f64>().unwrap();
        assert_eq!(same(from), same(to));
    }
    for bad in ["", "-", ".5", "1.2.3", "1.E", "1.E401", "1.E-401", "NaN", "1,5", "é.", "1.E99999999999999999999"] {
        assert_eq!(plain_number(bad), None, "{bad}");
    }
    let dia = file("dim/dia_pm.stp");
    let long = dia.replace("(20.)", &format!("({}.)", "1".repeat(41)));
    assert_eq!(refused(&long).0, "value_beyond_model");
}

#[test]
fn ac8_limits_of_size_and_doubts() {
    let m = only(&file("occt/limits.stp"));
    assert_eq!(limits(&m), (some("9.95 mm"), some("10.05 mm"), true));
    let m = only(&file("occt/angle.stp"));
    assert_eq!((kind(&m), q(&m.value.as_ref().unwrap().quantity)), (QifKind::AngleBetween, "90 rad".into()));
    assert_eq!((m.doubts.as_slice(), m.asks.as_slice()), (&[Doubt::AngleOverHalfTurn][..], &[Ask::AnalysisMode][..]));
    // 0.1 m on a diameter of 20 mm.
    let metre = "#13=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT($,.METRE.));\n#70=";
    let text =
        file("dim/dia_pm.stp").replace("#70=", metre).replace("LENGTH_MEASURE(0.1),#10", "LENGTH_MEASURE(0.1),#13");
    let m = only(&text);
    assert_eq!((limits(&m).1, m.doubts.as_slice()), (some("0.1 m"), &[Doubt::LargeTolerance, Doubt::UnitsDiffer][..]));
}

/// `dia_pm.stp` with one text exchanged.
fn dia(from: &str, to: &str) -> String {
    let text = file("dim/dia_pm.stp");
    assert!(text.contains(from), "{from}");
    text.replace(from, to)
}

/// `dia_pm.stp` without its tolerance and with these words beside the value.
fn plain(words: &[&str]) -> String {
    let mut text = dia("#73=PLUS_MINUS_TOLERANCE(#72,#60);", "");
    let mut items = String::from("(#61");
    for (i, w) in words.iter().enumerate() {
        text = text.replace("#62=", &format!("#{}=DESCRIPTIVE_REPRESENTATION_ITEM('','{w}');\n#62=", 80 + i));
        items += &format!(",#{}", 80 + i);
    }
    text.replace("(#61),#12", &(items + "),#12"))
}

/// Except the names of the features, which every file here has.
fn remarks(r: &[Remark]) -> Vec<(u64, &'static str, String)> {
    r.iter().filter(|r| r.what != "feature_name").map(|r| (r.entity, r.what, r.text.as_display().to_string())).collect()
}

const DIAMETER: &str = "#60=DIMENSIONAL_SIZE(#42,'diameter');";

#[test]
fn ac9_no_dimension_is_missing() {
    for other in [
        "DIMENSIONAL_SIZE_WITH_PATH(#42,'diameter',#40)",
        "DIMENSIONAL_LOCATION_WITH_PATH('linear distance','',#40,#41,#42)",
    ] {
        let r = refused(&dia(DIAMETER, &format!("#60={other};")));
        assert_eq!(r.0, "type_not_supported", "{other}");
        assert!(other.contains(r.2.split('+').next().unwrap()), "{}", r.2);
    }
    let both = "#60=(DIMENSIONAL_LOCATION('linear distance','',#40,#41)DIMENSIONAL_SIZE(#42,'diameter'));";
    assert_eq!(refused(&dia(DIAMETER, both)).0, "kind_unknown");
}

#[test]
fn ac9_both_features_need_a_face() {
    let text = file("dim/distance_between.stp");
    let m = only(&text);
    assert_eq!(m.sides, Some([vec![30], vec![31]]));
    let without = text.replace("#51=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#41,#20,#31);\n", "");
    assert_eq!((refused(&without).0, refused(&without).1), ("no_geometry", 41));
    let derived = without.replace("#41=SHAPE_ASPECT(", "#41=CENTRE_OF_SYMMETRY(");
    assert_eq!((refused(&derived).0, refused(&derived).1), ("type_not_supported", 41));
    assert_eq!(refused(&text.replace("'',#40,#41)", "'',#40,#40)")).0, "one_feature");
    assert_eq!(refused(&dia("#20,#32);", "#20,#1);")).0, "no_geometry");
    // One member of a group without a face.
    let group = "#42=COMPOSITE_SHAPE_ASPECT('hole','',#21,.T.);\n#43=SHAPE_ASPECT_RELATIONSHIP('','',#42,#40);\n\
                 #44=SHAPE_ASPECT_RELATIONSHIP('','',#42,#45);\n#45=SHAPE_ASPECT('','',#21,.T.);";
    let r = refused(&dia("#42=SHAPE_ASPECT('hole','',#21,.T.);", group));
    assert_eq!((r.0, r.1), ("no_geometry", 45));
}

#[test]
fn ac9_values_with_other_names_qualifiers_and_measures() {
    for name in ["Upper Limit", "lower tolerance", "maximum"] {
        let text = plain(&[]).replace("'nominal value'", &format!("'{name}'"));
        assert_eq!(refused(&text), ("value_name_unknown", 61, name.into()));
    }
    let tied = |q: &str| {
        plain(&[])
            .replace("#62=", &format!("#80=TYPE_QUALIFIER('{q}');\n#81=MEASURE_QUALIFICATION('','',#61,(#80));\n#62="))
    };
    assert_eq!(limits(&only(&tied("maximum"))), (None, some("20 mm"), true));
    assert_eq!(limits(&only(&tied("minimum"))), (some("20 mm"), None, true));
    assert_eq!(refused(&tied("average")), ("qualifier_unknown", 80, "average".into()));
    let precision = tied("maximum").replace("TYPE_QUALIFIER('maximum')", "PRECISION_QUALIFIER(2)");
    assert_eq!(refused(&precision), ("qualifier_unknown", 80, "PRECISION_QUALIFIER".into()));
    assert_eq!(refused(&tied("maximum").replace("'nominal value'", "'lower limit'")).0, "tolerance_conflict");
    assert_eq!(
        refused(&dia("#72=", "#80=TYPE_QUALIFIER('average');\n#81=MEASURE_QUALIFICATION('','',#71,(#80));\n#72=")).0,
        "qualifier_unknown"
    );
    for measure in ["PLANE_ANGLE_MEASURE", "RATIO_MEASURE"] {
        let r = refused(&dia("LENGTH_MEASURE(0.1)", &format!("{measure}(0.1)")));
        assert_eq!((r.0, r.2.as_str()), ("measure_mismatch", measure));
    }
    let second = "#64=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(21.),#10)REPRESENTATION_ITEM('nominal value'));\n#70=";
    let two = dia("#70=", second).replace("(#61),#12", "(#61,#64),#12");
    assert_eq!(refused(&two), ("several_values", 64, String::new()));
    // A size limit and deviations at once, and a tolerance whose dimension is in the wrong place.
    assert_eq!(
        refused(
            &two.replace(
                "(21.),#10)REPRESENTATION_ITEM('nominal value')",
                "(21.),#10)REPRESENTATION_ITEM('upper limit')"
            )
        )
        .0,
        "tolerance_conflict"
    );
    assert_eq!(refused(&dia("(#72,#60)", "(#60,#72)")).0, "tolerance_incomplete");
    assert_eq!(refused(&plain(&["theoretical", "auxiliary"])).0, "modifier_conflict");
    assert_eq!(refused(&plain(&["theoretical"]).replace("(#61,#80)", "(#80)")).0, "no_value");
    assert_eq!(refused(&file("dim/fit_h7.stp").replace("(#61),#12", "(),#12")).0, "no_value");
    assert_eq!(refused(&dia("(20.)", "(1.E40)")).0, "value_beyond_model");
}

#[test]
fn ac10_what_the_model_has_no_member_for() {
    let o = map(&plain(&["statistical", "two point size"]));
    assert_eq!(counts(&o), [0, 0, 1, 0]);
    let word = |n, t: &str| (n, "modifier", t.to_string());
    assert_eq!(remarks(&o.untoleranced[0].remarks), [word(80, "statistical"), word(81, "two point size")]);
    let o = map(&plain(&["theoretical", "any cross section"]));
    assert_eq!((counts(&o), remarks(&o.basics[0].remarks)), ([0, 1, 0, 0], vec![word(81, "any cross section")]));
    assert_eq!(refused(&plain(&["controlled radius"])).0, "modifier_conflict");
    let m =
        only(&file("dim/distance_between.stp").replace("'linear distance',''", "'linear distance','after coating'"));
    assert_eq!(remarks(&m.remarks), [(60, "description", "after coating".into())]);
    let m = only(&file("dim/fit_h7.stp").replace("'7',''", "'7','a table'"));
    assert_eq!(remarks(&m.remarks), [(72, "fit_source", "a table".into())]);
    let m = only(&dia("#62=SHAPE_DIMENSION_REPRESENTATION(''", "#62=SHAPE_DIMENSION_REPRESENTATION('note 3'"));
    assert_eq!(remarks(&m.remarks), [(62, "name", "note 3".into())]);
    let o = map(&plain(&["statistical"]).replace("_ITEM('','stat", "_ITEM('not','stat"));
    assert_eq!(remarks(&o.untoleranced[0].remarks), [(80, "name", "not".into()), word(80, "statistical")]);
    let empty = plain(&["x"]).replace("DESCRIPTIVE_REPRESENTATION_ITEM('','x')", "COMPOUND_REPRESENTATION_ITEM('',())");
    assert_eq!(refused(&empty).0, "representation_item_unknown");
}

/// An angular size of 30 degrees with deviations in another unit.
fn angle(selection: &str) -> String {
    let degree = "#13=PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(0.017453292519943295),#11);\n\
                  #14=(CONVERSION_BASED_UNIT('DEGREE',#13)NAMED_UNIT(*)PLANE_ANGLE_UNIT());\n#20=";
    dia(DIAMETER, &format!("#60=ANGULAR_SIZE(#42,'',.{selection}.);"))
        .replace("#20=ADV", &format!("{degree}ADV"))
        .replace("LENGTH_MEASURE(20.),#10", "PLANE_ANGLE_MEASURE(30.),#14")
        .replace("LENGTH_MEASURE(-5.E-02),#10", "PLANE_ANGLE_MEASURE(-5.E-02),#14")
        .replace("LENGTH_MEASURE(0.1),#10", "PLANE_ANGLE_MEASURE(0.1),#11")
}

#[test]
fn units_and_angles_stay_as_they_are() {
    let m = only(&angle("LARGE"));
    assert_eq!((kind(&m), limits(&m)), (QifKind::Angle, (some("-0.05 deg"), some("0.1 rad"), false)));
    assert_eq!(q(&m.value.as_ref().unwrap().quantity), "30 deg");
    assert_eq!(remarks(&m.remarks), [(60, "angle_selection", "LARGE".into())]);
    assert_eq!(remarks(&only(&angle("SMALL")).remarks), [(60, "angle_selection", "SMALL".into())]);
    for (prefix, unit) in [("$", "m"), (".CENTI.", "cm"), (".MICRO.", "um"), (".NANO.", "nm")] {
        let own = format!("#13=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT({prefix},.METRE.));\n#70=");
        let m = only(&dia("#70=", &own).replace("LENGTH_MEASURE(0.1),#10", "LENGTH_MEASURE(0.1),#13"));
        assert_eq!(limits(&m).1, some(&format!("0.1 {unit}")));
    }
    for (name, factor) in [("INCH", "25.4"), ("FOOT", "304.8")] {
        let own = format!(
            "#13=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({factor}),#10);\n\
             #14=(CONVERSION_BASED_UNIT('{name}',#13)LENGTH_UNIT()NAMED_UNIT(*));\n#70="
        );
        let text = dia("#70=", &own).replace("LENGTH_MEASURE(0.1),#10", "LENGTH_MEASURE(0.1),#14");
        assert_eq!(limits(&only(&text)).1, some(if name == "INCH" { "0.1 in" } else { "0.1 ft" }));
        // A unit that contradicts itself is none.
        assert_eq!(refused(&text.replace(factor, "1.0")).0, "unit_unresolved");
    }
}

#[test]
fn every_row_of_the_tables() {
    use fid_gdt::chars::model::enums::SignificantDimension as S;
    for (name, want) in [
        ("curve length", QifKind::CurveLength),
        ("diameter", QifKind::Diameter),
        ("radius", QifKind::Radius),
        ("spherical diameter", QifKind::SphericalDiameter),
        ("spherical radius", QifKind::SphericalRadius),
        ("thickness", QifKind::Thickness),
    ] {
        assert_eq!(kind(&only(&dia("'diameter'", &format!("'{name}'")))), want);
    }
    // The member that each word sets, as its QIF code.
    let toleranced = |w: &str, size: &str| {
        let m = only(
            &plain(&[w])
                .replace("ENDSEC;\nEND-", "#73=PLUS_MINUS_TOLERANCE(#72,#60);\nENDSEC;\nEND-")
                .replace("'diameter'", size),
        );
        m.characteristic.into_parts()
    };
    for (w, code) in [
        ("two point size", "LP"),
        ("local size defined by a sphere", "LS"),
        ("least squares association criteria", "GG"),
        ("maximum inscribed association criteria", "GX"),
        ("minimum circumscribed association criteria", "GN"),
        ("circumference diameter calculated size", "CC"),
        ("area diameter calculated size", "CA"),
        ("volume diameter calculated size", "CV"),
        ("maximum rank order size", "SX"),
        ("minimum rank order size", "SN"),
        ("average rank order size", "SA"),
        ("median rank order size", "SM"),
        ("mid range rank order size", "SD"),
        ("range rank order size", "SR"),
        ("any cross section", "ACS"),
        ("specific fixed cross section", "SCS"),
    ] {
        let m = toleranced(w, "'diameter'").dimension.unwrap().modifiers.unwrap();
        let codes: Vec<&str> =
            [m.determination.map(|v| v.as_str()), m.significance.map(|v: S| v.as_str()), m.section.map(|v| v.as_str())]
                .into_iter()
                .flatten()
                .collect();
        assert_eq!(codes, [code], "{w}");
    }
    let d = |w| toleranced(w, "'diameter'").definition;
    let set = |x: Option<bool>| x == Some(true);
    for (i, w) in ["statistical", "free state condition", "common tolerance", "continuous feature"].iter().enumerate() {
        let d = d(w);
        let all = [d.statistical, d.free_state, d.common_tolerance, d.united_or_continuous_feature].map(set);
        assert_eq!(all, std::array::from_fn(|k| k == i), "{w}");
    }
    assert_eq!(toleranced("controlled radius", "'radius'").dimension.unwrap().controlled_radius, Some(true));
    assert_eq!(WORDS.len(), 24);
}

/// The face #32 is a cylinder of radius 10 mm.
#[test]
fn ac14_a_value_that_is_not_that_of_the_model() {
    let doubts = |t: &str| only(t).doubts.iter().map(|d| d.as_str()).collect::<Vec<_>>();
    let none: [&str; 0] = [];
    assert_eq!(doubts(&file("dim/dia_pm.stp")), none);
    let inch = "#13=(CONVERSION_BASED_UNIT('INCH',#14)LENGTH_UNIT()NAMED_UNIT(#15));\n\
                #14=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#10);\n\
                #15=DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.);\n#61=";
    let small = dia("#2,10.)", "#2,4.)");
    let eight = small.replace("(20.),#10)", "(8.),#10)");
    assert_eq!(doubts(&eight), none);
    let limits = small.replace("(20.),#10)", "(8.),#13)").replace("#61=", inch);
    let limits = limits.replace("(-5.E-02),#10)", "(-0.2),#13)").replace("(0.1),#10)", "(0.2),#13)");
    assert_eq!(doubts(&limits), ["differs_from_model"]);
    // Within the limits the model can be drawn at another size.
    assert_eq!(doubts(&dia("#2,10.)", "#2,10.04)")), none);
    assert_eq!(doubts(&dia("#2,10.)", "#2,10.06)")), ["differs_from_model"]);
    let two = "#33=ADVANCED_FACE('',(),#8,.T.);\n#8=CYLINDRICAL_SURFACE('',#2,3.);\n\
               #53=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#42,#20,#33);\n#60=";
    assert_eq!(doubts(&dia("#60=", two)), ["face_of_other_size"]);
    let radius = dia("'diameter'", "'radius'");
    assert_eq!(doubts(&radius), ["differs_from_model"]);
    assert_eq!(doubts(&radius.replace("(20.)", "(10.)")), none);
    let sphere = dia("'diameter'", "'spherical diameter'").replace("CYLINDRICAL_SURFACE", "SPHERICAL_SURFACE");
    assert_eq!(doubts(&sphere), none);
    assert_eq!(doubts(&sphere.replace("#2,10.)", "#2,9.)")), ["differs_from_model"]);
}

#[test]
fn doubts_of_each_kind() {
    let doubts = |t: &str| only(t).doubts.iter().map(|d| d.as_str()).collect::<Vec<_>>();
    assert_eq!(doubts(&dia("(-5.E-02)", "(0.1)")), ["zero_width"]);
    assert_eq!(doubts(&dia("(20.)", "(-20.)")), ["negative_size", "differs_from_model"]);
    assert_eq!(doubts(&file("occt/limits.stp").replace("(10.05)", "(9.99)")), ["nominal_outside_limits"]);
    assert_eq!(doubts(&file("occt/limits.stp").replace("(10.05)", "(30.)")), ["large_tolerance"]);
    // A deviation above a half turn, on a value of zero; its unit is the degree, that of the value not.
    let turn = angle("SMALL").replace("(30.)", "(0.)").replace("MEASURE(0.1)", "MEASURE(400.)");
    assert_eq!(doubts(&turn), ["angle_over_half_turn", "units_differ"]);
    let fit = file("dim/fit_h7.stp");
    assert_eq!(doubts(&fit.replace("'H','hole'", "'h','hole'")), ["fit_letter_case"]);
    let shaft = fit.replace("'H','hole'", "'h','shaft'");
    assert!(doubts(&shaft).is_empty());
    let ToleranceLimits::Fit(f) = only(&shaft).characteristic.into_parts().dimension.unwrap().limits else { panic!() };
    assert_eq!(f.zone, FitZone::Shaft);
    assert_eq!(refused(&fit.replace("'H','hole'", "'H\\\\','hole'")).0, "fit_code_unknown");
}

#[test]
fn ac11_the_result_is_bounded_before_it_is_made() {
    let mut more = String::new();
    for i in 1000..2000 {
        more += &format!("#{i}=ADVANCED_FACE('',(),#4,.T.);\n");
    }
    for i in 3000..3100 {
        more += &format!("#{i}=DIMENSIONAL_SIZE(#42,'diameter');\n");
    }
    let faces: Vec<String> = (1000..2000).map(|i| format!("#{i}")).collect();
    let text = dia("#20,#32);", &format!("#20,({}));", faces.join(",")))
        .replace("ENDSEC;\nEND-", &format!("{more}ENDSEC;\nEND-"));
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    let p21 = parse_with(text.as_bytes(), &mut budget, &ParseOptions::default()).unwrap();
    let graph = read_pmi(&p21, &resolve_header(&p21, &HeaderOptions::default()).unwrap()).unwrap();
    let whole = map_dimensions(&graph, &digest("")).unwrap();
    assert_eq!((counts(&whole), whole.characteristics[0].faces.len()), ([1, 0, 100, 0], 1000));
    let small = PmiOptions { max_alloc_bytes: 1 << 20, ..PmiOptions::default() };
    let e = map_dimensions_with(&graph, &digest(""), &small).unwrap_err();
    assert_eq!(e, PmiError::LimitExceeded { bound: PmiBound::Alloc, value: 1 << 20 });
}

#[test]
fn a_side_without_a_face_is_never_silent() {
    let text = file("dim/distance_between.stp");
    let usage = "#51=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#41,#20,#31);";
    assert_eq!(refused(&text.replace(usage, &usage.replace("#31", "()"))).1, 41);
    let ring = "#45=COMPOSITE_SHAPE_ASPECT('','',#21,.T.);\n#46=SHAPE_ASPECT_RELATIONSHIP('','',#41,#45);\n\
                #47=SHAPE_ASPECT_RELATIONSHIP('','',#45,#41);";
    let ring = text.replace(usage, ring).replace("#41=SHAPE_ASPECT(", "#41=COMPOSITE_SHAPE_ASPECT(");
    assert_eq!((refused(&ring).0, refused(&ring).1), ("no_geometry", 41));
    // The reader does not model these features, so it cannot say which face is theirs.
    for other in ["CENTRE_OF_SYMMETRY", "PLACED_FEATURE"] {
        let r = refused(&text.replace("#41=SHAPE_ASPECT(", &format!("#41={other}(")));
        assert_eq!((r.0, r.1), ("type_not_supported", 41), "{other}");
    }
    let shared = only(&text.replace("#41,#20,#31", "#41,#20,(#30,#31)"));
    assert_eq!(shared.doubts, [Doubt::FeaturesShareAFace]);
    let external = "#60=EXTERNALLY_DEFINED_DIMENSION_DEFINITION(#42,'diameter',#1,#2);";
    assert_eq!(refused(&dia(DIAMETER, external)).0, "type_not_supported");
}

#[test]
fn texts_and_qualifiers_of_tolerance_values() {
    let tie = |q: &str| dia("#72=", &format!("#81=MEASURE_QUALIFICATION('note','at 20 degrees',#71,({q}));\n#72="));
    assert_eq!((refused(&tie("#99")).0, refused(&tie("#99")).1), ("reference_undefined", 99));
    let said = [(81, "name", "note".to_string()), (81, "description", "at 20 degrees".to_string())];
    assert_eq!(remarks(&only(&tie("")).remarks), said);
    let nominal = dia("#62=", "#81=MEASURE_QUALIFICATION('note','at 20 degrees',#61,());\n#62=");
    assert_eq!(remarks(&only(&nominal).remarks), said);
    let named = "#71=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(0.1),#10)REPRESENTATION_ITEM('3 sigma'));";
    let m = only(&dia("#71=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.1),#10);", named));
    assert_eq!(remarks(&m.remarks), [(71, "name", "3 sigma".into())]);
}

#[test]
fn angles_between_features_and_remaining_doubts() {
    let between =
        angle("SMALL").replace("ANGULAR_SIZE(#42,'',.SMALL.)", "ANGULAR_LOCATION('tilt','why',#40,#42,.LARGE.)");
    let m = only(&between);
    assert_eq!((kind(&m), m.asks.as_slice()), (QifKind::AngleBetween, &[Ask::AnalysisMode][..]));
    let want =
        [(60, "name", "tilt".into()), (60, "angle_selection", "LARGE".into()), (60, "description", "why".into())];
    assert_eq!(remarks(&m.remarks), want);
    let doubts = |t: &str| only(t).doubts;
    let turn = angle("SMALL").replace("(30.)", "(-400.)");
    assert_eq!(doubts(&turn), [Doubt::AngleOverHalfTurn, Doubt::UnitsDiffer, Doubt::NegativeSize]);
    let limits = file("occt/limits.stp");
    assert_eq!(doubts(&limits.replace("(9.95)", "(10.01)")), [Doubt::NominalOutsideLimits]);
    assert_eq!(doubts(&limits.replace("(9.95)", "(-1.)")), [Doubt::LargeTolerance, Doubt::NegativeSize]);
    assert_eq!(
        doubts(&file("dim/fit_h7.stp").replace("(20.)", "(-20.)")),
        [Doubt::NegativeSize, Doubt::DiffersFromModel]
    );
    let o = map(&plain(&["theoretical"]).replace("(20.)", "(-20.)"));
    assert_eq!(o.basics[0].doubts, [Doubt::NegativeSize, Doubt::DiffersFromModel]);
    let o = map(&plain(&[]).replace("(20.)", "(-20.)"));
    assert_eq!(o.untoleranced[0].doubts, [Doubt::NegativeSize, Doubt::DiffersFromModel]);
    let complex = plain(&["x"]).replace(
        "DESCRIPTIVE_REPRESENTATION_ITEM('','x')",
        "(DESCRIPTIVE_REPRESENTATION_ITEM('theoretical')REPRESENTATION_ITEM(''))",
    );
    assert_eq!(counts(&map(&complex)), [0, 1, 0, 0]);
}

#[test]
fn shared_texts_count_for_each_dimension() {
    let mut more = String::new();
    for i in 0..200 {
        more += &format!(
            "#{}=DIMENSIONAL_SIZE(#42,'diameter');\n#{}=PLUS_MINUS_TOLERANCE(#72,#{0});\n",
            1000 + i,
            2000 + i
        );
    }
    let text = file("dim/fit_h7.stp")
        .replace("'7',''", &format!("'7','{}'", "x".repeat(20_000)))
        .replace("ENDSEC;\nEND-", &format!("{more}ENDSEC;\nEND-"));
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    let p21 = parse_with(text.as_bytes(), &mut budget, &ParseOptions::default()).unwrap();
    let graph = read_pmi(&p21, &resolve_header(&p21, &HeaderOptions::default()).unwrap()).unwrap();
    let small = PmiOptions { max_alloc_bytes: 4 << 20, ..PmiOptions::default() };
    assert!(matches!(map_dimensions_with(&graph, &digest(""), &small), Err(PmiError::LimitExceeded { .. })));
    let steps = PmiOptions { max_work: 100, ..PmiOptions::default() };
    let e = map_dimensions_with(&graph, &digest(""), &steps).unwrap_err();
    assert_eq!(e, PmiError::LimitExceeded { bound: PmiBound::Work, value: 100 });
}

#[test]
fn the_tables_have_no_word_twice_and_the_map_is_deterministic() {
    assert!(WORDS.windows(2).all(|w| w[0].0 < w[1].0));
    assert!(SIZE_KINDS.windows(2).all(|w| w[0].0 < w[1].0));
    assert!(LOCATION_KINDS.windows(2).all(|w| w[0].0 < w[1].0));
    let text = file("dim/dia_pm.stp");
    let o = map(&text);
    assert_eq!(o, map(&text));
    assert_eq!((o.file, o.state, o.interpretation), (digest(&text), "read_from_file_not_confirmed", "provisional"));
}

/// What files of CAD systems have (seen in the NIST MBE PMI test cases), in a file of our own.
#[test]
fn ac12_number_formats_and_curves_beside_a_face() {
    let shown = "#80=VALUE_FORMAT_TYPE_QUALIFIER('NR2 2.3');\n#81=MEASURE_QUALIFICATION('','',#61,(#80));\n\
                 #82=MEASURE_QUALIFICATION('','',#71,(#80));\n#72=";
    let m = only(&dia("#72=", shown));
    assert_eq!(limits(&m), (some("-0.05 mm"), some("0.1 mm"), false));
    assert_eq!(remarks(&m.remarks), [(80, "value_format", "NR2 2.3".into()), (80, "value_format", "NR2 2.3".into())]);
    // A thread curve beside the face, and as the only geometry.
    let text =
        dia("#20,#32);", "#20,SET_REPRESENTATION_ITEM((#32,#33)));").replace("#40=", "#33=TRIMMED_CURVE('');\n#40=");
    let m = only(&text);
    assert_eq!((m.faces.as_slice(), remarks(&m.remarks)), (&[32][..], vec![(33, "other_geometry", "#33".into())]));
    assert_eq!(features(m.characteristic.parts()).len(), 1);
    let r = refused(&text.replace("((#32,#33))", "((#33))"));
    assert_eq!((r.0, r.1), ("no_geometry", 33));
    let side = file("dim/distance_between.stp")
        .replace("#20,#31);", "#20,#33);")
        .replace("#40=", "#33=TRIMMED_CURVE('');\n#40=");
    assert_eq!((refused(&side).0, refused(&side).1), ("no_geometry", 41));
    let note = plain(&["theoretical"]).replace("('','theo", "('dimensional note','theo");
    assert!(remarks(&map(&note).basics[0].remarks).is_empty());
}

#[test]
fn ac12_directed_locations_datum_sizes_and_designed_values() {
    let text = file("dim/distance_between.stp");
    let m = only(&text.replace("=DIMENSIONAL_LOCATION(", "=DIRECTED_DIMENSIONAL_LOCATION("));
    assert_eq!((kind(&m), m.sides), (QifKind::DistanceBetween, Some([vec![30], vec![31]])));
    assert_eq!(remarks(&m.remarks), [(60, "direction", "from #40 to #41".into())]);
    // The feature is the dimension itself, with a usage of its own.
    let usage = ("#42,#20,#32);", "#60,#20,#32);");
    for form in [
        "DIMENSIONAL_SIZE_WITH_DATUM_FEATURE('','',#21,.T.,#60,'diameter')",
        "(DATUM_FEATURE()DIMENSIONAL_SIZE(#60,'diameter')DIMENSIONAL_SIZE_WITH_DATUM_FEATURE()SHAPE_ASPECT('','',#21,.T.))",
    ] {
        let m = only(&dia(DIAMETER, &format!("#60={form};")).replace(usage.0, usage.1));
        assert_eq!((kind(&m), m.faces.as_slice()), (QifKind::Diameter, &[32][..]), "{form}");
        assert_eq!(limits(&m), (some("-0.05 mm"), some("0.1 mm"), false));
        assert_eq!((m.remarks.len(), m.remarks[0].what), (1, "datum_feature"));
    }
    let tie = "#80=TYPE_QUALIFIER('designed');\n#81=MEASURE_QUALIFICATION('','',#71,(#80));\n#72=";
    let m = only(&dia("#72=", tie));
    assert_eq!((limits(&m).1, remarks(&m.remarks)), (some("0.1 mm"), vec![(80, "designed", "designed".into())]));
}

/// One line per dimension: its list, kind, value and limits, or why it is unsupported.
fn lines(o: &DimMapOut) -> Vec<String> {
    let value = |v: &Option<fid_io_pmi::dim::AuthoredValue>| v.as_ref().map_or("-".into(), |v| q(&v.quantity));
    let said = |d: &[Doubt]| d.iter().map(|d| format!(" ?{}", d.as_str())).collect::<String>();
    let mut out = Vec::new();
    for m in &o.characteristics {
        let l = match &m.characteristic.parts().dimension.as_ref().unwrap().limits {
            ToleranceLimits::Fit(f) => format!("fit {}{}", f.form.as_str(), f.grade.as_str()),
            _ => {
                let (lower, upper, size) = limits(m);
                let [lower, upper] = [lower, upper].map(|l| l.unwrap_or("-".into()));
                format!("{} {lower} .. {upper}", if size { "limits" } else { "deviations" })
            }
        };
        out.push(format!("#{} {:?} {} {l}{}", m.entity, kind(m), value(&m.value), said(&m.doubts)));
    }
    out.extend(
        o.basics.iter().map(|p| format!("#{} {:?} {} basic{}", p.entity, p.kind, value(&p.value), said(&p.doubts))),
    );
    out.extend(
        o.untoleranced
            .iter()
            .map(|p| format!("#{} {:?} {} untoleranced{}", p.entity, p.kind, value(&p.value), said(&p.doubts))),
    );
    out.extend(o.unsupported.iter().map(|u| format!("#{} unsupported {}", u.entity, u.cause)));
    out
}

#[test]
#[ignore = "needs the AP242 files of NIST in the folder FID_NIST_PMI (fixtures/io/cad/pmi/nist/README.md)"]
fn ac13_the_files_of_nist() {
    let folder = std::env::var("FID_NIST_PMI").unwrap();
    let expected = file("nist/expected.txt");
    let mut got: String = expected.split_inclusive('\n').take_while(|l| l.starts_with('#')).collect();
    let mut names: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().path()).collect();
    names.retain(|p| p.file_name().unwrap().to_string_lossy().contains("_ap242-"));
    names.sort();
    assert_eq!(names.len(), 17);
    for path in names {
        let bytes = std::fs::read(&path).unwrap();
        let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
        let p21 = parse_with(&bytes, &mut budget, &ParseOptions::default()).unwrap();
        let header = resolve_header(&p21, &HeaderOptions::default()).unwrap();
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        let o = map_dimensions(&read_pmi(&p21, &header).unwrap(), &digest).unwrap();
        got += &format!("== {} {}\n", path.file_name().unwrap().to_string_lossy(), digest.as_str());
        got.extend(lines(&o).into_iter().map(|l| l + "\n"));
    }
    if let Ok(out) = std::env::var("FID_NIST_PMI_OUT") {
        std::fs::write(out, &got).unwrap();
    }
    assert!(got == expected, "other dimensions than in expected.txt; FID_NIST_PMI_OUT=<file> writes them");
}

fn said(text: &str) -> Vec<&'static str> {
    only(text).doubts.iter().map(|d| d.as_str()).collect()
}

/// The faces #30 and #31 are parallel planes 50 mm apart.
#[test]
fn ac15_planes_that_are_not_as_far_apart_as_the_file_says() {
    let text = file("dim/distance_between.stp");
    let none: [&str; 0] = [];
    assert_eq!(said(&text), none);
    let at = |z: &str| text.replace("(0.,0.,50.)", &format!("(0.,0.,{z})"));
    assert_eq!(said(&at("0.")), ["differs_from_model"]);
    assert_eq!(said(&at("40.")), ["differs_from_model"]);
    assert_eq!(said(&at("-50.1")), none);
    // Planes that meet are no distance to compare with.
    let tilted = at("40.")
        .replace("#6=AXIS2_PLACEMENT_3D('',#5,$,$)", "#8=DIRECTION('',(0.,1.,1.));\n#6=AXIS2_PLACEMENT_3D('',#5,#8,$)");
    assert_eq!(said(&tilted), none);
    // A thickness has both planes in one feature.
    let on = "#53=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#42,#20,#31);\n#60=DIMENSIONAL_SIZE(#42,'thickness');";
    let thick = |value: &str| {
        let t = dia(DIAMETER, on).replace(
            "#52=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#42,#20,#32)",
            "#52=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#42,#20,#30)",
        );
        t.replace("(20.)", value)
    };
    assert_eq!(said(&thick("(50.)")), none);
    assert_eq!(said(&thick("(20.)")), ["differs_from_model"]);
    assert_eq!(said(&thick("(20.)").replace("'thickness'", "'curve length'")), ["curve_length_on_planes"]);
    assert_eq!(said(&thick("(20.)").replace("'thickness'", "'diameter'")), ["plane_in_round_size"]);
}

#[test]
fn ac16_a_tolerance_that_lost_its_dimension() {
    let list = |t: &str| {
        let o = map(t);
        let values = |u: &fid_io_pmi::dim::UnusedValue| {
            u.values.iter().map(|(v, u)| format!("{v} {}", u.as_str())).collect::<Vec<_>>().join(" ")
        };
        let fit =
            |u: &fid_io_pmi::dim::UnusedValue| u.fit.as_ref().map_or(String::new(), |f| f.as_display().to_string());
        let all: Vec<_> = o.unused.iter().map(|u| (u.entity, u.cause, u.because, values(u) + &fit(u))).collect();
        (counts(&o), all)
    };
    let text = file("dim/dia_pm.stp");
    assert_eq!(list(&text), ([1, 0, 0, 0], vec![]));
    let both = "-5.E-02 mm 0.1 mm".to_string();
    let lost = list(&text.replace("(#72,#60)", "(#72,#999)"));
    assert_eq!(lost, ([0, 0, 1, 0], vec![(73, "reference_undefined", 999, both.clone())]));
    let lost = list(&text.replace("(#72,#60)", "(#72,#42)"));
    assert_eq!(lost, ([0, 0, 1, 0], vec![(73, "no_dimension", 73, both.clone())]));
    let lost = list(&text.replace("#73=PLUS_MINUS_TOLERANCE(#72,#60);\n", ""));
    assert_eq!(lost, ([0, 0, 1, 0], vec![(72, "not_named", 72, both)]));
    let lost = list(&text.replace("REPRESENTATION(#60,#62)", "REPRESENTATION(#999,#62)").replace("#73=", "#74="));
    assert_eq!(lost.1, vec![(63, "reference_undefined", 999, "20. mm".into())]);
    let lost = list(&file("dim/fit_h7.stp").replace("(#72,#60)", "(#72,#999)"));
    assert_eq!(lost.1, vec![(73, "reference_undefined", 999, "H7 hole".into())]);
}

#[test]
fn ac17_units_of_the_limits() {
    let metre = "#13=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT($,.METRE.));\n#70=";
    let with = |nominal: &str, limit: &str| {
        let t = dia("#70=", metre)
            .replace("(20.)", &format!("({nominal})"))
            .replace("#2,10.)", &format!("#2,{}.)", if nominal == "20." { 10 } else { 50 }));
        t.replace("(-5.E-02),#10)", &format!("(-{limit}),#13)")).replace("(0.1),#10)", &format!("({limit}),#13)"))
    };
    assert_eq!(said(&with("100.", "0.06")), ["large_tolerance", "units_differ"]);
    assert_eq!(said(&with("20.", "0.02")), ["large_tolerance", "units_differ"]);
    assert_eq!(said(&with("20.", "0.0001")), ["units_differ"]);
    // The unit of the whole file has a name that says nothing.
    let shop = "#10=(CONVERSION_BASED_UNIT('SHOP UNIT',#14)LENGTH_UNIT()NAMED_UNIT(#15));\n\
                #13=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n\
                #14=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.),#13);\n\
                #15=DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.);";
    let text = dia("#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));", shop);
    assert_eq!(said(&text), ["unit_by_factor"]);
    // One entity that is the maximum and a number format at once.
    let both = "#80=(TYPE_QUALIFIER('maximum')VALUE_FORMAT_TYPE_QUALIFIER('NR2 2.3'));\n#81=MEASURE_QUALIFICATION('','',#61,(#80));\n#70=";
    let m = only(&dia("#73=PLUS_MINUS_TOLERANCE(#72,#60);", "").replace("#70=", both));
    assert_eq!(limits(&m), (None, some("20 mm"), true));
}

/// Entity, kind, cause, reason, numbers and texts of everything that no dimension uses.
fn lost(text: &str) -> Vec<(u64, &'static str, &'static str, u64, String)> {
    let one = |u: &fid_io_pmi::dim::UnusedValue| {
        let values = u.values.iter().map(|(v, u)| format!("{v} {}", u.as_str()));
        let texts = u.texts.iter().map(|t| t.as_display().to_string());
        (u.entity, u.kind, u.cause, u.because, values.chain(texts).collect::<Vec<_>>().join("; "))
    };
    map(text).unused.iter().map(one).collect()
}

#[test]
fn ac18_a_limit_whose_link_is_broken_is_not_lost() {
    // At most 20 mm.
    let tie = "#81=MEASURE_QUALIFICATION('','',#61,(#80));";
    let base = file("dim/dia_pm.stp");
    let base = base.replace("#73=PLUS_MINUS_TOLERANCE(#72,#60);", &format!("#80=TYPE_QUALIFIER('maximum');\n{tie}"));
    let base = base
        .replace("#72=TOLERANCE_VALUE(#70,#71);\n", "")
        .replace("REPRESENTATION_ITEM('nominal value')", "REPRESENTATION_ITEM('')");
    assert_eq!(limits(&only(&base)), (None, some("20 mm"), true));
    assert_eq!(lost(&base), []);
    let named = |v: &str| base.replace("'',#61,(#80)", &format!("'',{v},(#80)"));
    let plain = |t: &str| {
        let o = map(t);
        assert_eq!(counts(&o), [0, 0, 1, 0]);
        (o.untoleranced[0].value.is_some(), o.untoleranced[0].doubts.iter().map(|d| d.as_str()).collect::<Vec<_>>())
    };
    let tied = "qualification";
    for (v, cause, n, said) in [
        ("#999", "reference_undefined", 999, "maximum"),
        ("#62", "value_not_used", 62, "maximum"),
        ("#60", "value_not_used", 60, "maximum"),
        ("#70", "value_not_used", 70, "-5.E-02 mm; maximum"),
    ] {
        assert_eq!(lost(&named(v)), [(81, tied, cause, n, said.to_string())], "{v}");
        assert_eq!(plain(&named(v)), (true, vec![]));
    }
    let missing = base.replace(tie, "");
    assert_eq!(lost(&missing), [(80, "qualifier", "not_named", 80, "maximum".into())]);
    let without = |t: &str| assert_eq!(plain(t), (false, vec!["without_value"]));
    // Nothing names the representation, which holds the limit.
    let held = [(62, "shape_dimension_representation", "not_named", 62, "20. mm; maximum".to_string())];
    let no_link = base.replace("#63=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#60,#62);\n", "");
    assert_eq!(lost(&no_link), held);
    without(&no_link);
    assert_eq!(lost(&base.replace("(#60,#62)", "(#60,#32)")), held);
    // The items are not a list there, so the numbers stay out and the file is still read.
    let odd = no_link.replace("'',(#61),#12", "'',#61,#12");
    assert_eq!(lost(&odd).len(), 2, "{:?}", lost(&odd));
}

#[test]
fn ac18_a_limit_that_no_representation_lists() {
    let all = file("occt/limits.stp");
    assert_eq!(lost(&all), []);
    let at = all.find("REPRESENTATION_ITEM('upper limit')").unwrap();
    let start = all[..at].rfind("\n#").unwrap() + 2;
    let n: u64 = all[start..].split(&[' ', '=']).next().unwrap().parse().unwrap();
    let i = all.find("SHAPE_DIMENSION_REPRESENTATION").unwrap();
    let list = &all[i..i + all[i..].find(';').unwrap()];
    let shorter = [format!(",#{n}"), format!("#{n},")].iter().fold(list.to_string(), |l, x| l.replacen(x, "", 1));
    assert_ne!(shorter, list);
    let got = lost(&all.replace(list, &shorter));
    assert_eq!(got.iter().map(|u| (u.0, u.1, u.2)).collect::<Vec<_>>(), [(n, "value", "not_named")]);
}

#[test]
fn ac12_what_the_file_says_about_the_features() {
    let text = "#90=PROPERTY_DEFINITION('semantic text','',#42);\n#91=PROPERTY_DEFINITION_REPRESENTATION(#90,#92);\n\
                #92=REPRESENTATION('',(#93,#94),#12);\n#93=DESCRIPTIVE_REPRESENTATION_ITEM('','2X');\n\
                #94=DESCRIPTIVE_REPRESENTATION_ITEM('','DEEP');\n#60=";
    let m = only(&dia("#60=", text).replace("#42=SHAPE_ASPECT('hole',''", "#42=SHAPE_ASPECT('hole','threaded'"));
    let all: Vec<_> = m.remarks.iter().map(|r| (r.entity, r.what, r.text.as_display().to_string())).collect();
    let want = [(90, "text", "2X DEEP"), (42, "feature_name", "hole"), (42, "feature_description", "threaded")];
    assert_eq!(all, want.map(|(n, w, t)| (n, w, t.to_string())));
    // A member of the group is of a type that the reader does not model.
    let group = "#45=TANGENT('','',#21,.T.);\n#46=SHAPE_ASPECT_RELATIONSHIP('','',#42,#45);\n#60=";
    let r = refused(&dia("#60=", group).replace("#42=SHAPE_ASPECT(", "#42=COMPOSITE_SHAPE_ASPECT("));
    assert_eq!((r.0, r.1, r.2.as_str()), ("type_not_supported", 45, "TANGENT"));
    let more = dia("#73=PLUS_MINUS_TOLERANCE(#72,#60)", "#73=PLUS_MINUS_TOLERANCE(#72,#60,$)");
    assert_eq!((refused(&more).0, refused(&more).1), ("attribute_count", 73));
}

#[test]
fn ac19_right_values_have_no_doubt() {
    let none: [&str; 0] = [];
    // The second feature has both walls of a slot, 45 and 55 mm from the first.
    let slot = file("dim/distance_between.stp")
        .replace("(0.,0.,50.)", "(0.,0.,45.)")
        .replace("#31=ADV", "#8=CARTESIAN_POINT('',(0.,0.,55.));\n#9=AXIS2_PLACEMENT_3D('',#8,$,$);\n#13=PLANE('',#9);\n#33=ADVANCED_FACE('',(),#13,.T.);\n#31=ADV")
        .replace("#41,#20,#31)", "#41,#20,(#31,#33))");
    assert_eq!(said(&slot), none);
    assert_eq!(said(&slot.replace("55.", "57.")), ["differs_from_model"]);
    // Rounded numbers on diameters of 5/32, 1/16, 1/32, 7/16 and 3/16.
    let round = |value: &str, diameter: f64| {
        let limits = dia("(20.)", &format!("({value})")).replace("(-5.E-02)", "(-0.0001)").replace("(0.1)", "(0.0001)");
        said(&limits.replace("#2,10.)", &format!("#2,{:?})", diameter / 2.0)))
    };
    for (value, diameter) in [(".156", 0.15625), (".062", 0.0625), (".031", 0.03125), (".438", 0.4375), (".19", 0.1875)]
    {
        assert_eq!(round(&format!("0{value}"), diameter), none, "{value}");
    }
    assert_eq!(round("0.157", 0.15625), ["differs_from_model"]);
    assert_eq!(round("0.2", 0.1875), ["differs_from_model"]);
    let small = dia("(20.)", "(0.2)").replace("#2,10.)", "#2,0.1)");
    assert_eq!(said(&small), none);
    assert_eq!(said(&small.replace("(0.1)", "(0.11)")), ["large_tolerance"]);
    // A hole of the right size, and one of another size, with a flat bottom.
    let flat = dia("#42,#20,#32)", "#42,#20,(#30,#32))");
    assert_eq!(said(&flat), none);
    assert_eq!(said(&flat.replace("(20.)", "(24.)")), ["differs_from_model", "plane_in_round_size"]);
}

#[test]
fn ac19_angles_and_what_was_not_compared() {
    let none: [&str; 0] = [];
    let degrees = |v: &str| angle("LARGE").replace("(30.)", v).replace("MEASURE(0.1),#11", "MEASURE(0.1),#14");
    assert_eq!(said(&degrees("(270.)")), none);
    assert_eq!(said(&degrees("(361.)")), ["angle_over_half_turn"]);
    let radians = |v: &str, l: &str| {
        let t = degrees(v).replace("#14)", "#11)").replace("(0.1)", l).replace("(-5.E-02)", &l.replace('(', "(-"));
        said(&t)
    };
    assert_eq!(radians("(2.)", "(0.0087266)"), ["short_number_in_radians"]);
    // A nominal value from degrees shows that the unit is right.
    assert_eq!(radians("(1.5707963)", "(0.5)"), none);
    assert_eq!(radians("(1.5707963)", "(0.0087266)"), none);
    // A face that is used the other way round, and a cylinder as a complex instance.
    let small = dia("(20.)", "(3.)");
    let oriented = small.replace("#20,#32);", "#20,#33);").replace("#40=", "#33=ORIENTED_FACE('',*,#32,.F.);\n#40=");
    assert_eq!(said(&oriented), ["differs_from_model"]);
    let complex = "(CYLINDRICAL_SURFACE(10.)ELEMENTARY_SURFACE(#2)GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM('')SURFACE())";
    assert_eq!(said(&small.replace("CYLINDRICAL_SURFACE('',#2,10.)", complex)), ["differs_from_model"]);
    let two = file("dim/distance_between.stp")
        .replace(
            "#41=SHAPE_ASPECT('right','',#21",
            "#22=PRODUCT_DEFINITION_SHAPE('','',#24);\n#24=PRODUCT_DEFINITION('','',$,$);\n#23=PRODUCT_DEFINITION('','',$,$);\n#41=SHAPE_ASPECT('right','',#22",
        )
        .replace("#21=PRODUCT_DEFINITION_SHAPE('','',$)", "#21=PRODUCT_DEFINITION_SHAPE('','',#23)")
        .replace("(0.,0.,50.)", "(0.,0.,7.)");
    assert_eq!(said(&two), ["features_of_two_products"]);
    // Two shapes of one product, and shapes that name none.
    assert_eq!(said(&two.replace("'','',#24)", "'','',#23)")), ["differs_from_model"]);
    assert_eq!(said(&two.replace("'','',#24)", "'','',$)")), ["differs_from_model"]);
}

/// 100 planes on each side, 1 mm apart, and `n` distances between them.
#[test]
fn ac20_many_distances_between_many_planes() {
    let mut more = String::new();
    let mut sides = [String::new(), String::new()];
    for i in 0..200u32 {
        let n = 1000 + 10 * i;
        more += &format!("#{n}=CARTESIAN_POINT('',(0.,0.,{i}.));\n#{}=AXIS2_PLACEMENT_3D('',#{n},$,$);\n", n + 1);
        more += &format!("#{}=PLANE('',#{});\n#{}=ADVANCED_FACE('',(),#{},.T.);\n", n + 2, n + 1, n + 3, n + 2);
        sides[usize::from(i >= 100)] += &format!(",#{}", n + 3);
    }
    for i in 0..1000 {
        more += &format!("#{}=DIMENSIONAL_LOCATION('linear distance','',#40,#41);\n", 10_000 + i);
    }
    let text = file("dim/distance_between.stp")
        .replace("#20,#30);", &format!("#20,(#30{}));", sides[0]))
        .replace("#20,#31);", &format!("#20,(#31{}));", sides[1]))
        .replace("#40=", &(more + "#40="));
    // One plane more on each side than can be compared.
    let o = map(&text);
    assert_eq!(counts(&o), [1, 0, 1000, 0]);
    assert!(o.characteristics[0].doubts.contains(&Doubt::ModelNotCompared));
}

#[test]
fn ac18_a_roughness_is_no_lost_limit() {
    let more = "#80=TYPE_QUALIFIER('maximum');\n#81=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(3.2),#10)QUALIFIED_REPRESENTATION_ITEM((#80))REPRESENTATION_ITEM('Ra'));\n#82=SURFACE_TEXTURE_REPRESENTATION('',(#81),#12);\n#73=";
    let text = dia("#73=", more);
    assert_eq!(lost(&text), []);
    // Alone it is listed once, with its qualifier.
    let alone = text.replace("#82=SURFACE_TEXTURE_REPRESENTATION('',(#81),#12);\n", "");
    assert_eq!(lost(&alone), [(81, "value", "not_named", 81, "3.2 mm; maximum".to_string())]);
}

/// The dimension of a fixture with the text of a callout about it: its doubts, and whether the
/// text is a remark.
fn with_callout(fixture: &str, text: &str) -> (Vec<&'static str>, bool) {
    let one = |c: char| if c.is_ascii() { c.to_string() } else { format!("\\X2\\{:04X}\\X0\\", u32::from(c)) };
    let coded: String = text.replace('\\', "\\\\").chars().map(one).collect();
    let more = format!(
        "#150=PROPERTY_DEFINITION('pmi validation property','',#60);\n\
         #151=PROPERTY_DEFINITION_REPRESENTATION(#150,#152);\n#152=REPRESENTATION('',(#153),#12);\n\
         #153=DESCRIPTIVE_REPRESENTATION_ITEM('equivalent unicode string','{coded}');\n#60="
    );
    let o = map(&file(fixture).replacen("#60=", &more, 1));
    let (remarks, doubts) = match (o.characteristics.first(), o.basics.first().or(o.untoleranced.first())) {
        (Some(m), _) => (&m.remarks, &m.doubts),
        (_, Some(p)) => (&p.remarks, &p.doubts),
        _ => panic!("{o:?}"),
    };
    assert_eq!(o.callouts, if doubts.is_empty() { vec![150] } else { vec![] }, "{text}");
    (doubts.iter().map(|d| d.as_str()).collect(), remarks.iter().any(|r| r.what == "callout"))
}

#[test]
fn a_callout_is_compared_with_the_dimension() {
    let (differs, more) = ("differs_from_callout", "callout_says_more");
    let pm = "dim/dia_pm.stp";
    let cases: &[(&str, &str, &[&str])] = &[
        (pm, "DIM\\w⌀20. \\u+.1\\n-.05\\u", &[]),
        (pm, "DIM\\w4X ⌀20.00 +0.10 -0.05", &[]),
        (pm, "DIM\\w20 +0.1/-0.05", &[]),
        (pm, "DIM\\w⌀20,0 +0,1/-0,05", &[]),
        (pm, "DIM\\wΦ20 mm +0.1 -0.05 mm", &[]),
        (pm, "DIM\\w4×⌀20mm +0.1 -0.05", &[]),
        (pm, "DIM\\w⌀20.1\\n19.95", &[]),
        (pm, "DIM\\w⌀19.95-20.1", &[]),
        (pm, "DIM\\w⌀20 +0.1 -0.05 [.787 +.004 -.002]", &[]),
        (pm, "DIM\\w⌀20 ±0.1", &[differs]),
        (pm, "DIM\\w⌀20 +0.1 -0", &[differs]),
        (pm, "DIM\\w⌀20 -0.1 +0.05", &[differs]),
        (pm, "DIM\\w⌀20", &[differs]),
        (pm, "DIM\\w⌀25 +0.1 -0.05", &[differs]),
        (pm, "DIM\\wR20 +0.1 -0.05", &[differs]),
        (pm, "DIM\\w↧20 +0.1 -0.05", &[differs]),
        (pm, "DIM\\w⌀20 in +0.1 -0.05", &[differs]),
        (pm, "DIM\\w[⌀20] +0.1 -0.05", &[differs]),
        (pm, "DIM\\w(⌀20 +0.1 -0.05)", &[differs]),
        (pm, "DIM\\w⌀20 +0.1 -0.05 THRU", &[more]),
        (pm, "DIM\\w⌀20 +0.1 -0.05 ↧35 ±1", &[more]),
        (pm, "DIM\\w2X \\u↧\\n⌀ \\u35\\n20\\u±1\\n+0.1 -0.05", &[more]),
        (pm, "DIM\\w⌀35 +0.1 -0.05 ↧20 ±1", &[differs, more]),
        (pm, "DIM\\w⌀99 M6x1", &[differs, more]),
        (pm, "DIM\\w2 XM20 x 0.5-6g", &[more]),
        (pm, "DIM\\wM20", &[more]),
        (pm, "DIM\\w1/4-20 UNC", &[more]),
        (pm, "TXT\\wBOTH ENDS", &[more]),
        ("dim/fit_h7.stp", "DIM\\w⌀20 H7", &[]),
        ("dim/fit_h7.stp", "DIM\\w⌀20H7", &[]),
        ("dim/fit_h7.stp", "DIM\\w⌀20 H8", &[differs]),
        ("dim/fit_h7.stp", "DIM\\w⌀20", &[differs]),
        ("dim/basic_only.stp", "DIM\\w[25.]", &[]),
        ("dim/basic_only.stp", "DIM\\w25", &[]),
        (pm, "DIM\\w⌀20.1\\u⌀19.95", &[]),
        (pm, "DIM\\w⌀20 [.787] +0.1 -0.05", &[]),
        (pm, "DIM\\w↧THRU ⌴⌀20 +0.1 -0.05", &[more]),
        (pm, "DIM\\w⌀20 +0.1 -0.05 VIEW A1", &[more]),
        (pm, "DIM\\w20x15 +0.1 -0.05", &[differs, more]),
        (pm, "DIM\\w20 +0.1 -0.05x10 ±0.1", &[more]),
        (pm, "DIM\\w2X ⌀20 +0.1 -0.05 M6", &[more]),
        (pm, "DIM\\w2X M6 ⌀20 +0.1 -0.05", &[more]),
        ("dim/fit_h7.stp", "DIM\\w⌀20 mm H7", &[]),
        ("dim/fit_h7.stp", "DIM\\w⌀20 H7/g6", &[]),
        ("dim/fit_h7.stp", "DIM\\w⌀20H7/g6", &[]),
        // The data has lost the tolerance.
        ("dim/basic_only.stp", "DIM\\w25 ±0.2", &[differs]),
    ];
    for (fixture, text, want) in cases {
        assert_eq!(with_callout(fixture, text), (want.to_vec(), !want.is_empty()), "{fixture} {text}");
    }
}

#[test]
fn a_callout_of_two_sizes_and_an_angle() {
    // A depth of 8 beside the diameter of 20, with one callout about both.
    let made = |text: &str| {
        let coded = text.replace('⌀', "\\X2\\2300\\X0\\").replace('↧', "\\X2\\21A7\\X0\\").replace('±', "\\X\\B1");
        let more = format!(
            "#170=DIMENSIONAL_LOCATION('linear distance','',#40,#41);\n\
             #171=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(50.),#10)REPRESENTATION_ITEM('nominal value'));\n\
             #172=SHAPE_DIMENSION_REPRESENTATION('',(#171),#12);\n#173=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#170,#172);\n\
             #174=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(-0.2),#10);\n#175=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.2),#10);\n\
             #176=TOLERANCE_VALUE(#174,#175);\n#177=PLUS_MINUS_TOLERANCE(#176,#170);\n\
             #150=PROPERTY_DEFINITION('pmi validation property','',#158);\n\
             #151=PROPERTY_DEFINITION_REPRESENTATION(#150,#152);\n#152=REPRESENTATION('',(#153),#12);\n\
             #153=DESCRIPTIVE_REPRESENTATION_ITEM('equivalent unicode string','{coded}');\n\
             #158=CHARACTERIZED_ITEM_WITHIN_REPRESENTATION('','',#159,$);\n#159=DRAUGHTING_CALLOUT('',());\n\
             #160=DRAUGHTING_MODEL_ITEM_ASSOCIATION('','',#60,$,#159);\n\
             #161=DRAUGHTING_MODEL_ITEM_ASSOCIATION('','',#170,$,#159);\n#60="
        );
        let o = map(&file("dim/dia_pm.stp").replacen("#60=", &more, 1));
        assert_eq!(o.characteristics.len(), 2);
        let doubts = |i: usize| o.characteristics[i].doubts.iter().map(|d| d.as_str()).collect::<Vec<_>>();
        (doubts(0), doubts(1))
    };
    let (differs, none) = (vec!["differs_from_callout"], vec![]);
    assert_eq!(made("⌀20 +0.1 -0.05 ↧50 ±0.2"), (none.clone(), none.clone()));
    assert_eq!(made("⌀ ↧ 20 50 +0.1 -0.05 ±0.2"), (none.clone(), none.clone()));
    // Tolerances exchanged, sizes exchanged, one of them wrong.
    assert_eq!(made("⌀20 ±0.2 ↧50 +0.1 -0.05"), (differs.clone(), differs.clone()));
    assert_eq!(made("⌀50 ±0.2 ↧20 +0.1 -0.05"), (differs.clone(), differs.clone()));
    assert_eq!(made("⌀20 +0.1 -0.05 ↧50 ±0.3"), (none, differs));
}

/// A dimension excuses one code, the one right behind its own size. Any other is a thread or the
/// fit of something that the data have lost.
#[test]
fn a_code_belongs_to_one_size() {
    let (none, more): (Vec<&str>, Vec<&str>) = (vec![], vec!["callout_says_more"]);
    // The hole of 20 H7 alone, and as M6, which reads like a thread.
    let alone = |fit: &str, text: &str| {
        let coded = text.replace('⌀', "\\X2\\2300\\X0\\").replace('|', "\\\\n");
        let more = format!(
            "#150=PROPERTY_DEFINITION('pmi validation property','',#60);\n\
             #151=PROPERTY_DEFINITION_REPRESENTATION(#150,#152);\n#152=REPRESENTATION('',(#153),#12);\n\
             #153=DESCRIPTIVE_REPRESENTATION_ITEM('equivalent unicode string','DIM\\\\w{coded}');\n#60="
        );
        let (form, grade) = fit.split_at(1);
        let base = file("dim/fit_h7.stp").replace("'H','hole','7'", &format!("'{form}','hole','{grade}'"));
        assert!(base.contains(&format!("'{form}','hole','{grade}'")), "{base}");
        said(&base.replacen("#60=", &more, 1))
    };
    for (fit, text) in [("H7", "⌀20 H7"), ("H7", "2X 20H7"), ("H7", "2X ⌀20 H7"), ("M6", "⌀20 M6")] {
        assert_eq!(alone(fit, text), none, "{fit} {text}");
    }
    for (fit, text) in [("M6", "⌀20 M6|4X M6"), ("H7", "⌀20 H7|4X M6"), ("H7", "⌀20 H7 H7")] {
        assert_eq!(alone(fit, text), more, "{fit} {text}");
    }
    // The thread alone is no size, but it is not in the data either.
    assert!(alone("M6", "2X M6").contains(&"callout_says_more"));

    // 20 H7 and a second hole of 8 with deviations, whose callout has a fit as well.
    let second = "#170=DIMENSIONAL_SIZE(#42,'diameter');\n\
         #171=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(8.),#10)REPRESENTATION_ITEM('nominal value'));\n\
         #172=SHAPE_DIMENSION_REPRESENTATION('',(#171),#12);\n#173=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#170,#172);\n\
         #174=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(-0.05),#10);\n#175=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.1),#10);\n\
         #176=TOLERANCE_VALUE(#174,#175);\n#177=PLUS_MINUS_TOLERANCE(#176,#170);\n\
         #150=PROPERTY_DEFINITION('pmi validation property','',#158);\n\
         #151=PROPERTY_DEFINITION_REPRESENTATION(#150,#152);\n#152=REPRESENTATION('',(#153),#12);\n\
         #158=CHARACTERIZED_ITEM_WITHIN_REPRESENTATION('','',#159,$);\n#159=DRAUGHTING_CALLOUT('',());\n\
         #160=DRAUGHTING_MODEL_ITEM_ASSOCIATION('','',#60,$,#159);\n\
         #161=DRAUGHTING_MODEL_ITEM_ASSOCIATION('','',#170,$,#159);\n";
    let both = |text: &str| {
        let coded = text.replace('⌀', "\\X2\\2300\\X0\\").replace('⌴', "\\X2\\2334\\X0\\").replace('|', "\\\\n");
        let item =
            format!("#153=DESCRIPTIVE_REPRESENTATION_ITEM('equivalent unicode string','DIM\\\\w{coded}');\n#60=");
        let o = map(&file("dim/fit_h7.stp").replacen("#60=", &(second.to_string() + &item), 1));
        // Both sizes are at one face, which has only one of them.
        let of = |m: &MappedDimension| {
            m.doubts.iter().map(|d| d.as_str()).filter(|d| d.contains("callout")).collect::<Vec<_>>()
        };
        let all: Vec<_> = o.characteristics.iter().map(of).collect();
        assert_eq!(all.len(), 2, "{o:?}");
        all
    };
    assert_eq!(both("⌀20 H7 ⌀8 +0.1 -0.05"), [none.clone(), none.clone()]);
    for text in ["⌀20 H7 ⌀8 +0.1 -0.05 H7", "4X ⌀8 +0.1 -0.05 H7|⌴ ⌀20 H7"] {
        assert!(both(text).iter().any(|d| !d.is_empty()), "{text}");
    }
}

#[test]
fn deviations_that_are_not_plus_and_minus() {
    let base = file("dim/dia_pm.stp");
    let doubts = |low: &str, up: &str, text: &str| {
        let coded = text.replace('⌀', "\\X2\\2300\\X0\\").replace('|', "\\\\u");
        let more = format!(
            "#150=PROPERTY_DEFINITION('pmi validation property','',#60);\n\
             #151=PROPERTY_DEFINITION_REPRESENTATION(#150,#152);\n#152=REPRESENTATION('',(#153),#12);\n\
             #153=DESCRIPTIVE_REPRESENTATION_ITEM('equivalent unicode string','DIM\\\\w{coded}');\n#60="
        );
        let changed = base
            .replace("LENGTH_MEASURE(0.1)", &format!("LENGTH_MEASURE({up})"))
            .replace("LENGTH_MEASURE(-5.E-02)", &format!("LENGTH_MEASURE({low})"))
            .replacen("#60=", &more, 1);
        said(&changed)
    };
    let right = [
        ("-0.1", "0.", ["⌀20 0|-0.1", "⌀20 0/-0.1", "⌀20 0 -0.1", "⌀20 -0.1"]),
        ("0.", "0.1", ["⌀20 0|+0.1", "⌀20 +0.1|0", "⌀20 +0.1/-0", "⌀20 +0.1"]),
        ("-0.2", "-0.1", ["⌀20 -0.1|-0.2", "⌀20 -0.2/-0.1", "⌀20-0.1-0.2", "⌀19.8|19.9"]),
        ("0.1", "0.2", ["⌀20 +0.2|+0.1", "⌀20 +0.1/+0.2", "⌀20+0.2+0.1", "⌀20.1-20.2"]),
    ];
    for (low, up, texts) in right {
        for text in texts {
            assert_eq!(doubts(low, up, text), [""; 0], "{low} {up} {text}");
        }
    }
    for text in ["⌀20 0|-0.2", "⌀20 0|+0.1", "⌀20 -0.1|-0.2", "⌀20 0"] {
        assert!(doubts("-0.1", "0.", text).contains(&"differs_from_callout"), "{text}");
    }
}

#[test]
fn two_equal_sizes_share_a_callout() {
    let base = file("dim/dia_pm.stp");
    let second = "#170=DIMENSIONAL_SIZE(#42,'diameter');\n#173=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#170,#62);\n\
                  #177=PLUS_MINUS_TOLERANCE(#72,#170);\n\
                  #150=PROPERTY_DEFINITION('pmi validation property','',#158);\n\
                  #151=PROPERTY_DEFINITION_REPRESENTATION(#150,#152);\n#152=REPRESENTATION('',(#153),#12);\n\
                  #158=CHARACTERIZED_ITEM_WITHIN_REPRESENTATION('','',#159,$);\n#159=DRAUGHTING_CALLOUT('',());\n\
                  #160=DRAUGHTING_MODEL_ITEM_ASSOCIATION('','',#60,$,#159);\n\
                  #161=DRAUGHTING_MODEL_ITEM_ASSOCIATION('','',#170,$,#159);\n";
    let made = |text: &str| {
        let coded =
            text.replace('⌀', "\\X2\\2300\\X0\\").replace('↧', "\\X2\\21A7\\X0\\").replace('⌴', "\\X2\\2334\\X0\\");
        let item = format!("#153=DESCRIPTIVE_REPRESENTATION_ITEM('equivalent unicode string','{coded}');\n#60=");
        let o = map(&base.replacen("#60=", &(second.to_string() + &item), 1));
        assert_eq!(o.characteristics.len(), 2, "{o:?}");
        let said = |m: &MappedDimension| m.doubts.iter().map(|d| d.as_str()).collect::<Vec<_>>();
        (said(&o.characteristics[0]), said(&o.characteristics[1]))
    };
    let (none, more, differs) = (vec![], vec!["callout_says_more"], vec!["differs_from_callout"]);
    assert_eq!(made("2X ⌀20 +0.1 -0.05"), (none.clone(), none.clone()));
    for text in ["2X ⌀20 +0.1 -0.05 ↧8", "2X ⌀20 +0.1 -0.05 ⌴⌀30", "⌀20 +0.1 -0.05 ↧8", "⌀20 +0.1 -0.05 ⌴⌀30"]
    {
        assert_eq!(made(text), (more.clone(), more.clone()), "{text}");
    }
    assert_eq!(made("⌀20 +0.1 -0.05 x ⌀8 +0.1 -0.05"), (none, differs));
}
