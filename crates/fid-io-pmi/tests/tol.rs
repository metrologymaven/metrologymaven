//! Acceptance criteria of `IO.CAD.PMI.TOL`. Expected values are worked out by hand from the text
//! of the files, or are what the independent exporter was asked for (`occt/make_parts.py`).
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_gdt::chars::model::enums::{MaterialModifier, ReferencedComponent};
use fid_gdt::chars::model::fcf::{CompositeSegment, DatumTarget, Patch, PerUnit, ZoneShape};
use fid_gdt::chars::model::{Characteristic, Length, QifKind, Wire};
use fid_io_pmi::dat::{map_datums, DatMapOut};
use fid_io_pmi::dim::{map_dimensions, Ask, Remark};
use fid_io_pmi::texts::texts_left;
use fid_io_pmi::tol::{
    map_tolerances, map_tolerances_with, Answers, DisplacementMeaning, MappedTolerance, TolMapOut, ToleranceError,
    KINDS, MODIFIERS, ZONES,
};
use fid_io_pmi::{read_pmi, PmiBound, PmiError, PmiGraph, PmiKind, PmiOptions};
use fid_io_step::{parse, resolve_header, HeaderOptions};
use fid_types::Digest;
use std::path::Path;

fn file(name: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/pmi");
    std::fs::read_to_string(dir.join(name)).unwrap()
}

fn graph(text: &str) -> PmiGraph {
    let p21 = parse(text.as_bytes()).unwrap();
    let header = resolve_header(&p21, &HeaderOptions::default()).unwrap();
    read_pmi(&p21, &header).unwrap()
}

const DIGEST: Digest = Digest::from_bytes([0xab; 32]);

fn both(text: &str) -> (DatMapOut, TolMapOut) {
    let g = graph(text);
    let datums = map_datums(&g, &DIGEST).unwrap();
    let o = map_tolerances(&g, &datums, &DIGEST).unwrap();
    (datums, o)
}

fn only(text: &str) -> MappedTolerance {
    let (_, mut o) = both(text);
    assert_eq!((o.tolerances.len(), o.unsupported.len()), (1, 0), "{o:?}");
    o.tolerances.remove(0)
}

fn answers() -> Answers {
    let displacement = Some(DisplacementMeaning::Outside);
    Answers { component: Some(ReferencedComponent::Actual), displacement }
}

fn characteristic(text: &str) -> Characteristic {
    let (datums, o) = both(text);
    o.tolerances[0].characteristic(&datums, &answers()).unwrap()
}

/// `text` with every one of `changes` made, each of which must be possible.
fn with(text: &str, changes: &[(&str, &str)]) -> String {
    changes.iter().fold(text.to_string(), |t, (a, b)| {
        assert!(t.contains(a), "{a}");
        t.replacen(a, b, 1)
    })
}

fn segments(c: &Characteristic) -> &[CompositeSegment] {
    &c.parts().fcf.as_ref().unwrap().parts().segments
}

fn q(l: &Length) -> String {
    format!("{} {}", l.quantity().text(), l.quantity().unit().symbol())
}

fn doubts(t: &MappedTolerance) -> Vec<&'static str> {
    t.doubts.iter().map(|d| d.as_str()).collect()
}

fn remarks(r: &[Remark]) -> Vec<(u64, &'static str, String)> {
    r.iter().map(|r| (r.entity, r.what, r.text.as_display().to_string())).collect()
}

/// Entity, reason, the entity that is the reason and the name of everything unsupported.
fn refused(text: &str) -> Vec<(u64, &'static str, u64, String)> {
    let name = |n: &Option<fid_io_reg::UntrustedText>| n.as_ref().map_or(String::new(), |n| n.as_display().to_string());
    both(text).1.unsupported.iter().map(|u| (u.entity, u.cause, u.because, name(&u.name))).collect()
}

/// The labels of the boxes of a segment, a common datum with a hyphen.
fn labels(s: &CompositeSegment) -> String {
    let one = |d: &DatumTarget| match d {
        DatumTarget::Datum(u) => u.label.as_str().to_string() + short(Some(u.material)),
        DatumTarget::Compound(c) => {
            let all = c.members.iter().map(|m| match m {
                fid_gdt::chars::model::fcf::CompoundMember::Datum(u) => {
                    u.label.as_str().to_string() + short(Some(u.material))
                }
                other => panic!("{other:?}"),
            });
            all.collect::<Vec<_>>().join("-")
        }
        other => panic!("{other:?}"),
    };
    s.datums.iter().map(|d| one(&d.datum)).collect::<Vec<_>>().join("|")
}

fn short(m: Option<MaterialModifier>) -> &'static str {
    match m {
        Some(MaterialModifier::Maximum) => "(M)",
        Some(MaterialModifier::Least) => "(L)",
        None | Some(MaterialModifier::None) => "",
        Some(_) => "(?)",
    }
}

/// `dia 0.1 mm (M) A|B|C`: a segment as a drawing has it.
fn drawn(t: &MappedTolerance, c: &Characteristic) -> Vec<String> {
    let d = &c.parts().definition;
    let one = |(m, s): (&fid_io_pmi::tol::MappedSegment, &CompositeSegment)| {
        let mut out = match &s.zone_shape {
            Some(ZoneShape::Diametrical(_)) => "dia ".to_string(),
            Some(ZoneShape::Spherical(_)) => "S dia ".to_string(),
            _ => String::new(),
        };
        out += &format!("{} {}", m.value.quantity.text(), m.value.quantity.unit().symbol());
        match &s.per_unit {
            Some(PerUnit::Length(z)) => out += &format!(" / {}", q(&z.length)),
            Some(PerUnit::Area(z)) => match &z.patch {
                Patch::Circle(l) => out += &format!(" / dia {}", q(l)),
                Patch::Rectangle(r) => out += &format!(" / {} x {}", q(&r.length), q(&r.width)),
            },
            None => {}
            other => panic!("{other:?}"),
        }
        out += short(s.material);
        out += &m.displacement.as_ref().map_or(String::new(), |v| format!(" (U) {}", v.quantity.text()));
        out += &s.projected_zone.as_ref().map_or(String::new(), |l| format!(" (P) {}", q(l)));
        out += if s.tangent_plane == Some(true) { " (T)" } else { "" };
        out += if d.free_state == Some(true) { " (F)" } else { "" };
        out += if d.statistical == Some(true) { " (ST)" } else { "" };
        out += if s.extent.is_some() { " all around" } else { "" };
        let l = labels(s);
        if l.is_empty() {
            out
        } else {
            format!("{out} |{l}")
        }
    };
    t.segments.iter().zip(segments(c)).map(one).collect()
}

#[test]
fn ac1_a_position_at_maximum_material() {
    let text = file("tol/position_mmc_abc.stp");
    let t = only(&text);
    assert_eq!((t.entity, t.kind, t.faces.as_slice(), doubts(&t).len()), (100, QifKind::Position, &[33][..], 0));
    assert_eq!((t.asks.as_slice(), t.remarks.len()), (&[Ask::ReferencedComponent][..], 0));
    let c = characteristic(&text);
    assert_eq!(drawn(&t, &c), ["dia 0.1 mm(M) |A|B|C"]);
    assert_eq!(q(segments(&c)[0].tolerance.as_ref().unwrap()), "0.1 mm");
    let id = format!("step.{}", "ab".repeat(16));
    assert_eq!(c.parts().id.as_str(), format!("{id}.100"));
    assert_eq!(c.parts().item.as_ref().unwrap().features[0].as_str(), format!("{id}.33"));
    // The model takes what was made, and there is none without the answer.
    assert_eq!(Characteristic::from_value(&c.to_value()).unwrap(), c);
    let (datums, _) = both(&text);
    let e = t.characteristic(&datums, &Answers::default()).unwrap_err();
    assert_eq!(e, ToleranceError::Unanswered(Ask::ReferencedComponent));
    let none = map_datums(&PmiGraph::default(), &DIGEST).unwrap();
    assert_eq!(t.characteristic(&none, &answers()).unwrap_err(), ToleranceError::SystemMissing(90));
}

#[test]
fn ac2_an_unequal_profile_asks_what_its_number_means() {
    let text = file("tol/profile_unequal.stp");
    let (datums, _) = both(&text);
    let t = only(&text);
    assert_eq!(t.asks, [Ask::ReferencedComponent, Ask::DisplacementMeaning]);
    let displacement = t.segments[0].displacement.as_ref().unwrap();
    assert_eq!((t.segments[0].value.quantity.text(), displacement.quantity.text()), ("0.4", "0.1"));
    let c = |displacement| t.characteristic(&datums, &Answers { displacement, ..answers() });
    assert_eq!(c(None).unwrap_err(), ToleranceError::Unanswered(Ask::DisplacementMeaning));
    let outside = c(Some(DisplacementMeaning::Outside)).unwrap();
    let s = &segments(&outside)[0];
    assert_eq!((s.outer_disposition.as_ref().map(q), &s.unequal_zone), (Some("0.1 mm".into()), &None));
    let shift = c(Some(DisplacementMeaning::Shift)).unwrap();
    let s = &segments(&shift)[0];
    assert_eq!((s.unequal_zone.as_ref().map(q), &s.outer_disposition), (Some("0.1 mm".into()), &None));
}

#[test]
fn ac3_a_value_per_area_or_length() {
    let text = file("tol/flatness_per_area.stp");
    let shown = |t: &str| drawn(&only(t), &characteristic(t));
    assert_eq!(shown(&text), ["0.01 mm / 25 mm x 20 mm"]);
    assert!(segments(&characteristic(&text))[0].tolerance.is_none());
    let area = "(.RECTANGULAR.,#105)";
    assert_eq!(shown(&with(&text, &[(area, "(.CIRCULAR.,$)")])), ["0.01 mm / dia 25 mm"]);
    assert_eq!(shown(&with(&text, &[(area, "(.SQUARE.,$)")])), ["0.01 mm / 25 mm x 25 mm"]);
    for wrong in ["(.CIRCULAR.,#105)", "(.RECTANGULAR.,$)", "(.OVAL.,#105)"] {
        assert_eq!(refused(&with(&text, &[(area, wrong)]))[0].1, "area_unknown", "{wrong}");
    }
    let only_unit = [("GEOMETRIC_TOLERANCE_WITH_DEFINED_AREA_UNIT(.RECTANGULAR.,#105)", "")];
    let unit = with(&text, &only_unit);
    assert_eq!(refused(&unit)[0].1, "unit_not_for_this_tolerance");
    assert_eq!(shown(&with(&unit, &[("FLATNESS", "STRAIGHTNESS")])), ["0.01 mm / 25 mm"]);
}

const MMC: &str = "MAXIMUM_MATERIAL_REQUIREMENT";

#[test]
fn ac4_ac5_what_has_no_row_is_named() {
    let text = file("tol/position_mmc_abc.stp");
    let why = |changes: &[(&str, &str)]| refused(&with(&text, changes)).remove(0);
    let n = |cause, because, name: &str| (100, cause, because, name.to_string());
    assert_eq!(why(&[(MMC, "LINE_ELEMENT")]), n("modifier_unknown", 100, "LINE_ELEMENT"));
    let twice = format!("{MMC}.,.LEAST_MATERIAL_REQUIREMENT");
    assert_eq!(why(&[(MMC, &twice)]), n("modifier_conflict", 100, "LEAST_MATERIAL_REQUIREMENT"));
    let conical = [("cylindrical or circular", "within a cone")];
    assert_eq!(why(&conical), n("zone_form_unknown", 102, "within a cone"));
    let two = [("#103=", "#104=TOLERANCE_ZONE('','',#21,.F.,(#100),#103);\n#103=")];
    assert_eq!(why(&two), n("several_zones", 104, ""));
    let runout = [("#103=", "#104=NON_UNIFORM_ZONE_DEFINITION(#102,());\n#103=")];
    assert_eq!(why(&runout), n("companion_not_supported", 104, "NON_UNIFORM_ZONE_DEFINITION"));
    assert_eq!(why(&[("(#90))GEO", "(#90,#90))GEO")]), n("several_datum_systems", 100, ""));
    assert_eq!(why(&[("(#90))GEO", "(#50))GEO")]), n("datum_system_unknown", 50, "DATUM"));
    assert_eq!(why(&[("(#90))GEO", "(#999))GEO")]), n("reference_undefined", 999, ""));
    assert_eq!(why(&[(".F.,#51,$)", ".F.,#51,(.FREE_STATE.))")]), n("datum_system_unsupported", 90, ""));
    assert_eq!(why(&[("#101,#43)", "#101,#21)")]), n("target_is_no_feature", 21, ""));
    assert_eq!(why(&[("#43,#20,#33", "#44,#20,#33")]), n("no_geometry", 43, ""));
    assert_eq!(why(&[("LENGTH_MEASURE(0.1)", "LENGTH_MEASURE('x')")]), n("value_is_no_number", 101, ""));
    let spherical = [("POSITION", "PERPENDICULARITY"), ("cylindrical or circular", "spherical")];
    assert_eq!(why(&spherical), n("zone_not_for_this_tolerance", 100, ""));
    assert_eq!(why(&[("POSITION_TOLERANCE", "CONICITY_TOLERANCE")]).1, "type_not_supported");
}

#[test]
fn ac6_composite_frames() {
    let text = file("tol/composite.stp");
    assert_eq!(drawn(&only(&text), &characteristic(&text)), ["dia 0.5 mm |A|B|C", "dia 0.2 mm |A"]);
    let t = only(&text);
    assert_eq!(t.segments.iter().map(|s| s.entity).collect::<Vec<_>>(), [100, 110]);
    let third = "#111=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.2),#10);\n#131=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#10);\n\
                 #130=(GEOMETRIC_TOLERANCE('','',#131,#43)POSITION_TOLERANCE());\n\
                 #121=GEOMETRIC_TOLERANCE_RELATIONSHIP('composite','',#110,#130);\n";
    let three = with(
        &text,
        &[("#111=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.2),#10);\n", third), ("(#100,#110)", "(#100,#110,#130)")],
    );
    assert_eq!(drawn(&only(&three), &characteristic(&three)), ["dia 0.5 mm |A|B|C", "dia 0.2 mm |A", "dia 0.05 mm"]);
    let causes = |changes: &[(&str, &str)], from: &str| {
        let r = refused(&with(from, changes));
        r.into_iter().map(|(e, c, b, _)| (e, c, b)).collect::<Vec<_>>()
    };
    // Two below one, and a ring.
    let clash = causes(&[("'',#110,#130)", "'',#100,#130)")], &three);
    assert_eq!(
        clash,
        [(100, "composite_unclear", 100), (110, "composite_unclear", 100), (130, "composite_unclear", 100)]
    );
    let ring = "#120=GEOMETRIC_TOLERANCE_RELATIONSHIP('composite','',#100,#110);\n#122=GEOMETRIC_TOLERANCE_RELATIONSHIP('composite','',#110,#100);";
    let ring = causes(&[("#120=GEOMETRIC_TOLERANCE_RELATIONSHIP('composite','',#100,#110);", ring)], &text);
    assert_eq!(ring, [(100, "composite_unclear", 100), (110, "composite_unclear", 100)]);
    let part = (110, "composite_part_unsupported", 100);
    assert_eq!(causes(&[("#111,#43)", "#111,#44)")], &text), [(100, "composite_unlike", 110), part]);
    let other = causes(&[("((#91))POSITION", "((#91))PERPENDICULARITY")], &text);
    assert_eq!(other.iter().map(|o| o.0).collect::<Vec<_>>(), [100, 110]);
    // A fault of the lower one takes the upper one along.
    let lower = causes(&[("(#91))POS", "(#999))POS")], &text);
    assert_eq!(lower, [(100, "composite_part_unsupported", 110), (110, "reference_undefined", 999)]);
    // Of another name it is two frames, each with a remark.
    let (_, o) = both(&with(&text, &[("'composite'", "'precedence'")]));
    let said = (120, "relationship", "#100 to #110 precedence".to_string());
    assert!(o.tolerances.len() == 2 && o.tolerances.iter().all(|t| remarks(&t.remarks) == [said.clone()]));
    assert!(o.tolerances.iter().all(|t| doubts(t) == ["relationship_unknown"]));
    for name in ["' Composite'", "'composite '", "'COMPOSITE'"] {
        let t = only(&with(&text, &[("'composite'", name)]));
        assert_eq!((t.segments.len(), t.doubts.len(), t.remarks.len()), (2, 0, 0), "{name}");
    }
    let same = with(&text, &[("LENGTH_MEASURE(0.2)", "LENGTH_MEASURE(0.6)")]);
    assert_eq!(doubts(&only(&same)), ["lower_segment_larger"]);
}

#[test]
fn ac7_every_modifier_on_a_kind_that_has_it() {
    let text = file("tol/position_mmc_abc.stp");
    let segment = |changes: &[(&str, &str)]| {
        let c = characteristic(&with(&text, changes));
        (c.parts().definition.clone(), segments(&c)[0].clone())
    };
    let material = |m: &str| segment(&[(MMC, m)]).1.material.unwrap();
    assert_eq!(material("LEAST_MATERIAL_REQUIREMENT"), MaterialModifier::Least);
    assert_eq!(material(&format!("RECIPROCITY_REQUIREMENT.,.{MMC}")), MaterialModifier::MaximumRpr);
    assert_eq!(material("LEAST_MATERIAL_REQUIREMENT.,.RECIPROCITY_REQUIREMENT"), MaterialModifier::LeastRpr);
    assert_eq!(material("FREE_STATE"), MaterialModifier::None);
    let definition = |m: &str| segment(&[(MMC, m)]).0;
    assert_eq!(definition("FREE_STATE").free_state, Some(true));
    assert_eq!(definition("STATISTICAL_TOLERANCE").statistical, Some(true));
    assert_eq!(definition("COMMON_ZONE").common_zone, Some(true));
    let on = |kind: &str, m: &str| segment(&[(MMC, m), ("POSITION", kind)]).1;
    assert_eq!(on("PARALLELISM", "TANGENT_PLANE").tangent_plane, Some(true));
    assert_eq!(on("PERPENDICULARITY", "EACH_RADIAL_ELEMENT").each_radial_element, Some(true));
    let flat = [(MMC, "NOT_CONVEX"), ("POSITION", "FLATNESS"), ("GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#90))", "")];
    assert_eq!(segment(&flat).1.not_convex, Some(true));
    let t = only(&with(&text, &[(MMC, "SEPARATE_REQUIREMENT")]));
    assert_eq!(remarks(&t.remarks), [(100, "modifier", "SEPARATE_REQUIREMENT".to_string())]);
    for (kind, m) in
        [("POSITION", "TANGENT_PLANE"), ("SURFACE_PROFILE", MMC), ("POSITION", "NOT_CONVEX"), ("CIRCULAR_RUNOUT", MMC)]
    {
        let r = refused(&with(&text, &[(MMC, m), ("POSITION", kind)]));
        assert_eq!((r[0].1, r[0].3.as_str()), ("modifier_not_for_this_tolerance", m), "{kind}");
    }
    assert_eq!(refused(&with(&text, &[(MMC, "RECIPROCITY_REQUIREMENT")]))[0].1, "modifier_conflict");
    assert_eq!(MODIFIERS.len(), 10);
    assert!(MODIFIERS.windows(2).all(|w| w[0].0 < w[1].0));
    assert!(ZONES.windows(2).all(|w| w[0].0 < w[1].0) && KINDS.windows(2).all(|w| w[0].0 < w[1].0));
}

/// Every type, with the datum system as the simple and the complex form have it.
#[test]
fn ac1_every_kind_in_both_forms() {
    let text = file("tol/position_mmc_abc.stp");
    let all = text.find("#100=").unwrap()..text.find("#102=").unwrap();
    for (name, kind) in KINDS {
        let form = matches!(name.split('_').next(), Some("CYLINDRICITY" | "FLATNESS" | "ROUNDNESS" | "STRAIGHTNESS"));
        let round = !matches!(kind, QifKind::Position);
        let mut forms =
            vec![if form { format!("{name}('','',#101,#43)") } else { format!("{name}('','',#101,#43,(#90))") }];
        let datums = if form { "" } else { "GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#90))" };
        forms.push(format!("(GEOMETRIC_TOLERANCE('','',#101,#43){datums}{name}())"));
        for f in forms.iter().skip(usize::from(!round)) {
            let text = text.replace(&text[all.clone()], &format!("#100={f};\n"));
            let c = characteristic(&text);
            let t = only(&text);
            assert_eq!((t.kind, t.segments[0].system.is_some(), doubts(&t).len()), (*kind, !form, 0), "{f}");
            assert_eq!(labels(&segments(&c)[0]), if form { "" } else { "A|B|C" }, "{f}");
        }
    }
}

#[test]
fn ac8_ac9_doubts() {
    let text = file("tol/position_mmc_abc.stp");
    let doubt = |changes: &[(&str, &str)]| doubts(&only(&with(&text, changes)));
    let zone =
        "#102=TOLERANCE_ZONE('','',#21,.F.,(#100),#103);\n#103=TOLERANCE_ZONE_FORM('cylindrical or circular');\n";
    let none: [&str; 0] = [];
    assert_eq!(doubt(&[(zone, "")]), ["no_diameter_sign"]);
    assert_eq!(doubt(&[(zone, ""), ("#101,#43)", "#101,#44)")]), none);
    assert_eq!(doubt(&[("cylindrical or circular", "between two parallel planes")]), none);
    let value = "LENGTH_MEASURE(0.1)";
    assert_eq!(doubt(&[(value, "LENGTH_MEASURE(0.)")]), none);
    assert_eq!(doubt(&[(value, "LENGTH_MEASURE(0.)"), (MMC, "FREE_STATE")]), ["zero_tolerance"]);
    assert_eq!(doubt(&[(value, "LENGTH_MEASURE(-0.1)")]), ["negative_tolerance"]);
    let metre = "#101=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#13);\n#13=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT($,.METRE.));\n";
    let changed = with(&text, &[("#101=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.1),#10);\n", metre)]);
    assert_eq!(
        (doubts(&only(&changed)), only(&changed).segments[0].value.quantity.text()),
        (vec!["unit_beyond_part"], "0.05")
    );
    // The dimensions in inches, the tolerance in millimetres with the inch number.
    let inch = "#101=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.01),#10);\n\
                #13=(CONVERSION_BASED_UNIT('INCH',#14)LENGTH_UNIT()NAMED_UNIT(#15));\n\
                #14=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#10);\n#15=DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.);\n\
                #200=DIMENSIONAL_SIZE(#43,'diameter');\n\
                #201=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(0.8),#13)REPRESENTATION_ITEM('nominal value'));\n\
                #202=SHAPE_DIMENSION_REPRESENTATION('',(#201),#12);\n#203=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#200,#202);\n";
    let changed = with(&text, &[("#101=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.1),#10);\n", inch)]);
    assert_eq!(doubts(&only(&changed)), ["unit_not_of_dimensions"]);
    assert_eq!(doubts(&only(&with(&changed, &[("MEASURE(0.01),#10)", "MEASURE(0.01),#13)")]))), none);
    // One more dimension in each unit: the unit of most counts, and with as many of each every one is doubted.
    let more = |unit: &str, n: u32| {
        format!(
            "#{n}0=DIMENSIONAL_SIZE(#43,'diameter');\n\
             #{n}1=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(8.),{unit})REPRESENTATION_ITEM('nominal value'));\n\
             #{n}2=SHAPE_DIMENSION_REPRESENTATION('',(#{n}1),#12);\n#{n}3=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#{n}0,#{n}2);\n"
        )
    };
    let equal = with(&changed, &[("#200=", &(more("#10", 21) + "#200="))]);
    assert_eq!(doubts(&only(&equal)), ["unit_not_of_dimensions"]);
    let most = with(&equal, &[("#200=", &(more("#13", 22) + "#200="))]);
    assert_eq!(doubts(&only(&most)), ["unit_not_of_dimensions"]);
    assert_eq!(doubts(&only(&with(&most, &[("MEASURE(0.01),#10)", "MEASURE(0.01),#13)")]))), none);
    let no_datum = [("GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#90))", "")];
    assert_eq!(doubt(&no_datum), none);
    assert_eq!(doubt(&[no_datum[0], ("POSITION", "PERPENDICULARITY")]), ["datum_missing"]);
    assert_eq!(doubt(&[(".F.,'B')", ".F.,'A')")]), ["datum_system_doubted"]);
    let shop = "#10=(CONVERSION_BASED_UNIT('SHOP UNIT',#14)LENGTH_UNIT()NAMED_UNIT(#15));\n\
                #13=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n\
                #14=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.),#13);\n\
                #15=DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.);";
    assert_eq!(doubt(&[("#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));", shop)]), ["unit_by_factor"]);
}

#[test]
fn projected_zones_maximum_values_extents_and_remarks() {
    let text = file("tol/position_mmc_abc.stp");
    let more = "#104=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(15.),#10);\n#105=PROJECTED_ZONE_DEFINITION(#102,(),#44,#104);\n#103=";
    let projected = with(&text, &[("#103=", more)]);
    assert_eq!(drawn(&only(&projected), &characteristic(&projected)), ["dia 0.1 mm(M) (P) 15 mm |A|B|C"]);
    assert_eq!(remarks(&only(&projected).remarks), [(105, "projection_end", "#44".to_string())]);
    let r = refused(&with(&projected, &[("POSITION", "COAXIALITY"), (MMC, "FREE_STATE")]));
    assert_eq!((r[0].1, r[0].2), ("modifier_not_for_this_tolerance", 105));
    let max = "GEOMETRIC_TOLERANCE_WITH_MAXIMUM_TOLERANCE(#104)GEOMETRIC_TOLERANCE_WITH_MODIFIERS(";
    let max = with(
        &text,
        &[
            ("GEOMETRIC_TOLERANCE_WITH_MODIFIERS(", max),
            ("#103=", "#104=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.3),#10);\n#103="),
        ],
    );
    assert_eq!(segments(&characteristic(&max))[0].max_tolerance.as_ref().map(q), Some("0.3 mm".into()));
    let profile = file("tol/profile_unequal.stp");
    let around = with(&profile, &[("#44=SHAPE_ASPECT", "#44=ALL_AROUND_SHAPE_ASPECT")]);
    assert_eq!(drawn(&only(&around), &characteristic(&around)), ["0.4 mm (U) 0.1 all around |A|B|C"]);
    let flat = with(
        &file("tol/flatness_per_area.stp"),
        &[("#44=SHAPE_ASPECT", "#44=ALL_AROUND_SHAPE_ASPECT"), ("CE('','',#101", "CE('Flat.1','why',#101")],
    );
    let said = [
        (100, "name", "Flat.1".to_string()),
        (100, "description", "why".into()),
        (44, "all_around", "ALL_AROUND_SHAPE_ASPECT".into()),
    ];
    assert_eq!(remarks(&only(&flat).remarks), said);
    let zoned = with(&profile, &[("#100=", "#102=TOLERANCE_ZONE('','',#21,.F.,(#100),#103);\n#103=TOLERANCE_ZONE_FORM('between two equidistant surfaces');\n#100=")]);
    assert_eq!(remarks(&only(&zoned).remarks), [(102, "zone", "between two equidistant surfaces".to_string())]);
}

#[test]
fn the_direction_of_a_runout_zone_is_a_remark() {
    let text = file("tol/position_mmc_abc.stp");
    let zone = "#104=RUNOUT_ZONE_DEFINITION(#102,(),#105);\n#105=RUNOUT_ZONE_ORIENTATION(#106);\n\
                #106=PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(0.5),#11);\n#103=";
    let t = only(&with(&text, &[("#103=", zone)]));
    assert_eq!(remarks(&t.remarks), [(105, "runout_direction", "0.5 radian".to_string())]);
    let wrong = with(&text, &[("#103=", zone), ("(),#105)", "(),#103)")]);
    assert_eq!(refused(&wrong)[0].1, "companion_not_supported");
}

#[test]
fn unused_companions_are_listed() {
    let text = file("tol/composite.stp");
    let unused = |changes: &[(&str, &str)]| {
        let (_, o) = both(&with(&text, changes));
        o.unused.iter().map(|u| (u.entity, u.cause, u.because)).collect::<Vec<_>>()
    };
    assert_eq!(unused(&[]), []);
    assert_eq!(
        unused(&[("(#100,#110),#103)", "(#999),#103)")]),
        [(102, "reference_undefined", 999), (103, "no_tolerance", 103)]
    );
    assert_eq!(unused(&[("'',#100,#110);", "'',#100,#43);")]), [(120, "no_tolerance", 120)]);
    let lone = "#104=PROJECTED_ZONE_DEFINITION(#103,(),#44,#101);\n#103=";
    assert_eq!(unused(&[("#103=", lone)]), [(104, "no_tolerance", 104)]);
}

#[test]
fn ac10_the_files_of_an_independent_exporter() {
    // The faces by the point and direction of their surfaces in the file. The values are in the
    // wrong unit, metre for millimetre, as occt/README.md says.
    let (z0, hole1, hole2) = (373, 459, 486);
    let cases: [(&str, QifKind, &str, Option<&[u64]>); 8] = [
        ("flatness", QifKind::Flatness, "0.05 m", Some(&[z0])),
        ("position_mmc_abc", QifKind::Position, "dia 0.1 m(M) |A|B|C", Some(&[hole1, hole2])),
        ("position_mmb", QifKind::Position, "dia 0.1 m |A|B(M)", Some(&[hole1])),
        ("common_datum", QifKind::TotalRunout, "0.1 m |A-B", None),
        ("profile_free_state", QifKind::SurfaceProfile, "0.4 m (F) |A", None),
        ("common_mmb", QifKind::Position, "0.1 m |A(M)-B(M)|C", None),
        ("datum_modifiers", QifKind::Position, "dia 0.1 m |A|B|C", Some(&[hole1])),
        ("datum_targets", QifKind::Position, "dia 0.1 m |A|B", Some(&[hole1])),
    ];
    for (name, kind, expected, faces) in cases {
        let text = file(&format!("occt/{name}.stp"));
        let t = only(&text);
        assert_eq!(
            (t.kind, drawn(&t, &characteristic(&text)), doubts(&t)),
            (kind, vec![expected.to_string()], vec!["unit_beyond_part"]),
            "{name}"
        );
        let direction = remarks(&t.remarks).into_iter().find(|r| r.1 == "runout_direction");
        // This exporter writes a runout zone without a direction on every round zone, and the angle loose.
        let round = expected.starts_with("dia");
        assert_eq!(direction.map(|d| d.2), round.then(|| "not given".to_string()), "{name}");
        let unused: Vec<_> = both(&text).1.unused.iter().map(|u| (u.kind, u.cause)).collect();
        assert_eq!(unused, if round { vec![(PmiKind::ToleranceZone, "no_tolerance")] } else { vec![] });
        // The other faces are all the top, z1.
        assert!(
            faces.map_or(t.faces.len() == 1 && ![z0, hole1, hole2].contains(&t.faces[0]), |f| f == t.faces),
            "{name}: {:?}",
            t.faces
        );
    }
}

#[test]
fn ac12_changed_files_neither_panic_nor_lose_an_item() {
    let names = ["position_mmc_abc", "profile_unequal", "flatness_per_area", "composite"];
    let mut seed = 20_261_223_u64;
    let mut next = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(seed >> 33).unwrap() % below
    };
    let mut mapped = 0;
    for round in 0..4000 {
        let text = file(&format!("tol/{}.stp", names[round % names.len()]));
        let (head, data) = text.split_at(text.find("DATA;").unwrap());
        let mut tokens: Vec<&str> = data.split_inclusive([',', '(', ')', ';']).collect();
        for _ in 0..=next(3) {
            let (at, from) = (next(tokens.len()), next(tokens.len()));
            let same = tokens[at].chars().last() == tokens[from].chars().last();
            if same && !tokens[at].contains('=') && !tokens[from].contains('=') {
                tokens[at] = tokens[from];
            }
        }
        let changed = head.to_string() + &tokens.concat();
        let Ok(p21) = parse(changed.as_bytes()) else { continue };
        let Ok(header) = resolve_header(&p21, &HeaderOptions::default()) else { continue };
        let Ok(graph) = read_pmi(&p21, &header) else { continue };
        let datums = map_datums(&graph, &DIGEST).unwrap();
        let o = map_tolerances(&graph, &datums, &DIGEST).unwrap();
        let mut found: Vec<u64> = o.tolerances.iter().flat_map(|t| &t.segments).map(|s| s.entity).collect();
        found.extend(o.unsupported.iter().map(|u| u.entity));
        found.sort_unstable();
        let all: Vec<u64> = graph.items.values().filter(|i| i.kind == PmiKind::Tolerance).map(|i| i.entity).collect();
        assert_eq!(found, all, "{changed}");
        assert!(o.tolerances.iter().all(|t| t.characteristic(&datums, &answers()).is_ok()));
        // Zones and relationships name a tolerance or are listed.
        let is_tolerance = |r: &u64| graph.items.get(r).is_some_and(|i| i.kind == PmiKind::Tolerance);
        for i in graph.items.values() {
            let zone = i.types.iter().any(|t| t.as_str() == "TOLERANCE_ZONE");
            if (zone || i.kind == PmiKind::ToleranceRelation) && !i.refs.iter().any(is_tolerance) {
                assert!(o.unused.iter().any(|u| u.entity == i.entity), "#{} of\n{changed}", i.entity);
            }
        }
        mapped += 1;
    }
    assert!(mapped > 1000, "{mapped}");
}

#[test]
fn ac13_many_tolerances_on_one_large_feature() {
    let mut more = String::new();
    let faces: Vec<String> = (1000..2000).map(|n| format!("#{n}")).collect();
    for f in &faces {
        more += &format!("{f}=ADVANCED_FACE('',(),#3,.T.);\n");
    }
    more += &format!("#700=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#44,#20,({}));\n", faces.join(","));
    for n in 3000..3100 {
        more += &format!("#{n}=FLATNESS_TOLERANCE('','',#101,#44);\n");
    }
    let g = graph(&with(&file("tol/flatness_per_area.stp"), &[("#100=", &(more + "#100="))]));
    let datums = map_datums(&g, &DIGEST).unwrap();
    let small = PmiOptions { max_alloc_bytes: 1 << 20, ..PmiOptions::default() };
    let e = map_tolerances_with(&g, &datums, &DIGEST, &small).unwrap_err();
    assert_eq!(e, PmiError::LimitExceeded { bound: PmiBound::Alloc, value: 1 << 20 });
    assert_eq!(map_tolerances(&g, &datums, &DIGEST).unwrap().tolerances.len(), 101);
}

#[test]
#[ignore = "needs the AP242 files of NIST in the folder FID_NIST_PMI (fixtures/io/cad/pmi/nist/README.md)"]
fn ac11_the_files_of_nist() {
    let folder = std::env::var("FID_NIST_PMI").unwrap();
    let mut names: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().path()).collect();
    names.retain(|p| p.file_name().unwrap().to_string_lossy().contains("_ap242-"));
    names.sort();
    assert_eq!(names.len(), 17);
    let mut got = String::from("# Geometric tolerances that this program reads from the files of NIST (README.md).\n");
    for path in names {
        let bytes = std::fs::read(&path).unwrap();
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        let p21 = parse(&bytes).unwrap();
        let header = resolve_header(&p21, &HeaderOptions::default()).unwrap();
        let g = read_pmi(&p21, &header).unwrap();
        let datums = map_datums(&g, &digest).unwrap();
        let o = map_tolerances(&g, &datums, &digest).unwrap();
        got += &format!("== {} {}\n", path.file_name().unwrap().to_string_lossy(), digest.as_str());
        for t in &o.tolerances {
            let c = t.characteristic(&datums, &answers()).unwrap();
            let said: String = t.doubts.iter().map(|d| format!(" ?{}", d.as_str())).collect();
            got += &format!("#{} {:?} {}{said}\n", t.entity, t.kind, drawn(t, &c).join(" over "));
        }
        for u in o.unsupported.iter().chain(&o.unused) {
            got += &format!("#{} {} unsupported {}\n", u.entity, u.kind.as_str(), u.cause);
        }
    }
    // One dimension of ftc_09 put right does not silence the doubt about all tolerances.
    let path = Path::new(&folder).join("nist_ftc_09_asme1_ap242-e1.stp");
    let text = String::from_utf8_lossy(&std::fs::read(path).unwrap()).into_owned();
    let count = |text: &str| {
        let (_, o) = both(text);
        let doubted = o.tolerances.iter().filter(|t| doubts(t).contains(&"unit_not_of_dimensions")).count();
        (o.tolerances.len(), doubted)
    };
    assert_eq!(count(&text), (29, 29));
    assert_eq!(count(&one_in_mm(&text)), (29, 29));
    if let Ok(out) = std::env::var("FID_NIST_PMI_OUT") {
        std::fs::write(out, &got).unwrap();
    }
    let expected = file("nist/expected-tolerances.txt");
    assert!(got == expected, "other tolerances than expected; FID_NIST_PMI_OUT=<file> writes them");
}

#[test]
fn ac14_aspects_that_the_reader_does_not_model() {
    let text = file("tol/profile_unequal.stp");
    for other in [
        "BETWEEN_SHAPE_ASPECT",
        "CONTINUOUS_SHAPE_ASPECT",
        "CENTRE_OF_SYMMETRY",
        "DERIVED_SHAPE_ASPECT",
        "DIMENSIONAL_SIZE_X",
    ] {
        let direct = with(&text, &[("#44=SHAPE_ASPECT(", &format!("#44={other}("))]);
        assert_eq!(refused(&direct), [(100, "type_not_supported", 44, other.to_string())]);
        let member = format!("#45={other}('','',#21,.T.);\n#46=SHAPE_ASPECT_RELATIONSHIP('','',#44,#45);\n#44=COMPOSITE_GROUP_SHAPE_ASPECT(");
        let group = with(&text, &[("#44=SHAPE_ASPECT(", &member)]);
        assert_eq!(refused(&group), [(100, "type_not_supported", 45, other.to_string())]);
    }
    let both = "#44=(BETWEEN_SHAPE_ASPECT()CONTINUOUS_SHAPE_ASPECT()SHAPE_ASPECT('','',#21,.T.));";
    let both = with(&text, &[("#44=SHAPE_ASPECT('','',#21,.T.);", both)]);
    assert_eq!(refused(&both)[0].3, "BETWEEN_SHAPE_ASPECT+CONTINUOUS_SHAPE_ASPECT+SHAPE_ASPECT");
    let more = "=POSITION_TOLERANCE('','',#101,#43,(#90),(.FREE_STATE.));\n#102=";
    let position = file("tol/position_mmc_abc.stp");
    let all = position.find("#100=").unwrap() + 4..position.find("#102=").unwrap() + 5;
    assert_eq!(refused(&position.replace(&position[all], more))[0].1, "attribute_count");
}

#[test]
fn ac14_everything_said_is_a_remark() {
    let position = file("tol/position_mmc_abc.stp");
    let r = |s: &[(&str, &str)]| remarks(&only(&with(&position, s)).remarks);
    let thread = [("#43=SHAPE_ASPECT('',''", "#43=SHAPE_ASPECT('THREAD PITCH DIA','applies to minor dia'")];
    let want = [(43, "feature_name", "THREAD PITCH DIA"), (43, "feature_description", "applies to minor dia")];
    assert_eq!(r(&thread), want.map(|(n, w, t)| (n, w, t.to_string())));
    let zone = [("TOLERANCE_ZONE('',''", "TOLERANCE_ZONE('MOVABLE','zone text'")];
    let want = [(102, "name", "MOVABLE"), (102, "description", "zone text")];
    assert_eq!(r(&zone), want.map(|(n, w, t)| (n, w, t.to_string())));
    let projected = "#104=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(15.),#10);\n#105=PROJECTED_ZONE_DEFINITION(#102,(#44,#40),#44,#104);\n#103=";
    assert_eq!(r(&[("#103=", projected)])[0], (105, "zone_boundary", "#44 #40".to_string()));
    let zero = projected.replace("15.", "0.");
    assert_eq!(doubts(&only(&with(&position, &[("#103=", &zero)]))), ["zero_tolerance"]);
    let around = "#45=ALL_AROUND_SHAPE_ASPECT('','',#21,.T.);\n#46=SHAPE_ASPECT_RELATIONSHIP('','',#44,#45);\n\
                  #47=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#45,#20,#34);\n#44=COMPOSITE_GROUP_SHAPE_ASPECT(";
    let t = only(&with(&file("tol/profile_unequal.stp"), &[("#44=SHAPE_ASPECT(", around)]));
    assert_eq!(remarks(&t.remarks), [(45, "all_around", "ALL_AROUND_SHAPE_ASPECT".to_string())]);
    assert!(t.segments[0].segment.extent.is_none());
    // The same relationship twice is one, and its description is told.
    let tie = "#121=GEOMETRIC_TOLERANCE_RELATIONSHIP('composite','only for lower half',#100,#110);\n#120=";
    let t = only(&with(&file("tol/composite.stp"), &[("#120=", tie)]));
    let said = (121, "relationship", "#100 to #110 composite: only for lower half".to_string());
    assert_eq!((t.segments.len(), remarks(&t.remarks)), (2, vec![said.clone(), said]));
}

#[test]
fn ac15_texts_and_frames_that_nothing_ties() {
    let position = file("tol/position_mmc_abc.stp");
    let text = |on: u64| {
        format!("#140=PROPERTY_DEFINITION('semantic text','',#{on});\n#141=PROPERTY_DEFINITION_REPRESENTATION(#140,#142);\n\
                 #142=REPRESENTATION('',(#143),#12);\n#143=DESCRIPTIVE_REPRESENTATION_ITEM('','L1<#h>L2');\n#103=")
    };
    for on in [43, 100] {
        let t = only(&with(&position, &[("#103=", &text(on))]));
        assert_eq!(
            (remarks(&t.remarks), doubts(&t)),
            (vec![(140, "text", "L1<#h>L2".to_string())], vec!["text_at_feature"])
        );
    }
    assert_eq!(doubts(&only(&with(&position, &[("#103=", &text(40))]))), ["text_at_datum"]);
    let second = |datums: &str| {
        let more = "#110=POSITION_TOLERANCE('','',#101,#43);\n#103=";
        let complex = format!("(GEOMETRIC_TOLERANCE('','',#101,#43)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE(({datums}))POSITION_TOLERANCE())");
        let more = more.replace("POSITION_TOLERANCE('','',#101,#43)", &complex);
        let single = "#91=DATUM_SYSTEM('','',#21,.F.,(#80));\n#103=";
        let (_, o) = both(&with(&position, &[("#103=", &more), ("#103=", single)]));
        o.tolerances.iter().map(doubts).collect::<Vec<_>>()
    };
    assert_eq!(second("#90"), [vec!["second_frame_alike"], vec!["no_diameter_sign", "second_frame_alike"]]);
    assert_eq!(second("#91"), [vec![], vec!["no_diameter_sign"]]);
    let flat = "#110=FLATNESS_TOLERANCE('','',#101,#44);\n#100=";
    let (_, o) = both(&with(&file("tol/flatness_per_area.stp"), &[("#100=", flat)]));
    assert_eq!(o.tolerances.iter().map(|t| doubts(t).len()).collect::<Vec<_>>(), [0, 0]);
}

#[test]
fn causes_say_what_is_wrong() {
    let position = file("tol/position_mmc_abc.stp");
    let old = "REFERENCE((#201,#202))";
    let older = "#201=DATUM_REFERENCE(1,#50);\n#202=DATUM_REFERENCE(2,#51);\n#103=";
    let r = refused(&with(&position, &[("REFERENCE((#90))", old), ("#103=", older)]));
    assert_eq!(r, [(100, "datum_system_unknown", 201, "DATUM_REFERENCE".to_string())]);
    let ring = [("cylindrical or circular", "between two concentric circles")];
    assert_eq!(refused(&with(&position, &ring))[0].1, "zone_not_for_this_tolerance");
    let whole = position.find("#100=").unwrap()..position.find("#102=").unwrap();
    let round = position.replace(&position[whole], "#100=ROUNDNESS_TOLERANCE('','',#101,#43);\n");
    let t = only(&with(&round, &ring));
    assert_eq!((t.kind, remarks(&t.remarks).len()), (QifKind::Circularity, 1));
    let straight =
        round.replace("ROUNDNESS", "STRAIGHTNESS").replace("#102=TOLERANCE_ZONE('','',#21,.F.,(#100),#103);\n", "");
    assert_eq!(doubts(&only(&straight)), ["no_diameter_sign"]);
    // Datums of another file are refused, even if the numbers fit.
    let g = graph(&position);
    let other = map_datums(&g, &Digest::from_bytes([1; 32])).unwrap();
    assert_eq!(only(&position).characteristic(&other, &answers()), Err(ToleranceError::OtherFile));
}

#[test]
fn ac16_one_zone_with_many_projections() {
    let n = 1500;
    let mut more = String::new();
    let mut names = Vec::new();
    for i in 0..n {
        more += &format!("#{}=POSITION_TOLERANCE('','',#101,#44);\n", 1000 + i);
        more += &format!("#{}=PROJECTED_ZONE_DEFINITION(#102,(),#44,#101);\n", 100_000 + i);
        names.push(format!("#{}", 1000 + i));
    }
    let text = with(
        &file("tol/position_mmc_abc.stp"),
        &[("(#100),#103", &format!("({}),#103", names.join(","))), ("#103=", &(more + "#103="))],
    );
    let g = graph(&text);
    let datums = map_datums(&g, &DIGEST).unwrap();
    // Each pair of a tolerance and a projection counts, so the bound on the work ends it.
    let few = PmiOptions { max_work: 1_000_000, ..PmiOptions::default() };
    let e = map_tolerances_with(&g, &datums, &DIGEST, &few).unwrap_err();
    assert_eq!(e, PmiError::LimitExceeded { bound: PmiBound::Work, value: 1_000_000 });
}

/// A property with a text on entity `on`, before `#103`.
fn text_on(on: u64, text: &str) -> String {
    format!(
        "#140=PROPERTY_DEFINITION('semantic text','',#{on});\n#141=PROPERTY_DEFINITION_REPRESENTATION(#140,#142);\n\
         #142=REPRESENTATION('',(#143),#12);\n#143=DESCRIPTIVE_REPRESENTATION_ITEM('','{text}');\n#103="
    )
}

#[test]
fn ac14_ac15_a_tolerance_on_a_dimension_or_a_datum() {
    let text = file("tol/position_mmc_abc.stp");
    let size = with(&text, &[("#101,#43)", "#101,#210)"), ("#103=", "#210=DIMENSIONAL_SIZE(#43,'diameter');\n#103=")]);
    assert_eq!(remarks(&only(&size).remarks), [(210, "dimension", "DIMENSIONAL_SIZE".to_string())]);
    let between = with(&size, &[("#43=SHAPE_ASPECT(", "#43=BETWEEN_SHAPE_ASPECT(")]);
    assert_eq!(refused(&between), [(100, "type_not_supported", 43, "BETWEEN_SHAPE_ASPECT".to_string())]);
    let t = only(&with(&size, &[("#103=", &text_on(43, "L1 TO L2"))]));
    assert_eq!(
        (remarks(&t.remarks)[0].clone(), doubts(&t)),
        ((140, "text", "L1 TO L2".into()), vec!["text_at_feature"])
    );
    let t = only(&with(&size, &[("#43=SHAPE_ASPECT('',", "#43=ALL_AROUND_SHAPE_ASPECT('THREAD',")]));
    let said: Vec<_> = remarks(&t.remarks).into_iter().map(|r| (r.0, r.1)).collect();
    assert_eq!(said, [(43, "feature_name"), (210, "dimension"), (43, "all_around")]);
    let datum = with(&text, &[("#101,#43)", "#101,#50)")]);
    let between = with(
        &datum,
        &[
            ("#40=DATUM_FEATURE(", "#40=(BETWEEN_SHAPE_ASPECT()DATUM_FEATURE()SHAPE_ASPECT("),
            (
                "#40=(BETWEEN_SHAPE_ASPECT()DATUM_FEATURE()SHAPE_ASPECT('','',#21,.T.)",
                "#40=(BETWEEN_SHAPE_ASPECT()DATUM_FEATURE()SHAPE_ASPECT('','',#21,.T.))",
            ),
        ],
    );
    assert_eq!(refused(&between)[0].3, "BETWEEN_SHAPE_ASPECT+DATUM_FEATURE+SHAPE_ASPECT");
    assert!(doubts(&only(&with(&datum, &[("#103=", &text_on(40, "2X"))]))).contains(&"text_at_feature"));
}

#[test]
fn ac15_no_text_is_left_untold() {
    let text = file("tol/position_mmc_abc.stp");
    let left = |t: &str| {
        let g = graph(t);
        let dims = map_dimensions(&g, &DIGEST).unwrap();
        let datums = map_datums(&g, &DIGEST).unwrap();
        let tolerances = map_tolerances(&g, &datums, &DIGEST).unwrap();
        let text = |t: &Option<fid_io_reg::UntrustedText>| t.as_ref().map(|t| t.as_display().to_string());
        texts_left(&g, &dims, &datums, &tolerances).iter().map(|l| (l.entity, l.on, text(&l.text))).collect::<Vec<_>>()
    };
    for on in [21, 33, 50, 90, 102, 103, 999] {
        let t = with(&text, &[("#103=", &text_on(on, "ALL SURFACES"))]);
        // Datums and systems have remarks of their own.
        let told = matches!(on, 50 | 90);
        assert_eq!(left(&t), if told { vec![] } else { vec![(140, on, Some("ALL SURFACES".into()))] }, "{on}");
        assert_eq!(doubts(&only(&t)), if told { vec!["text_at_datum"] } else { vec![] }, "{on}");
    }
    // Another aspect with the same face, and one with a face more.
    let other = |faces: &str, said: &str| {
        let aspect =
            format!("#45=SHAPE_ASPECT('','',#21,.T.);\n#75=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#45,#20,{faces});\n");
        with(&text, &[("#103=", &(aspect + &text_on(45, said)))])
    };
    let t = only(&other("#33", "INSIDE POCKET"));
    let said = vec![(140, "text_on_these_faces", "INSIDE POCKET".to_string())];
    assert_eq!((remarks(&t.remarks), doubts(&t)), (said, vec!["text_at_feature"]));
    assert_eq!(left(&other("#33", "INSIDE POCKET")), []);
    assert_eq!(left(&other("(#33,#34)", "INSIDE POCKET")).len(), 1);
    assert_eq!(doubts(&only(&other("(#33,#34)", "INSIDE POCKET"))).len(), 0);
    // The label of a datum says nothing about the tolerance.
    assert_eq!(doubts(&only(&other("#33", "A"))).len(), 0);
    // A text that cannot be read, and one in a compound item.
    let lone = with(&text, &[("#103=", "#140=PROPERTY_DEFINITION('semantic text','',#43);\n#103=")]);
    let t = only(&lone);
    assert_eq!(
        (remarks(&t.remarks), doubts(&t)),
        (vec![(140, "text", "not read".to_string())], vec!["text_at_feature"])
    );
    let part = with(&lone, &[(",#43);\n#103=", ",#21);\n#103=")]);
    assert_eq!(left(&part), [(140, 21, None)]);
    let compound = text_on(43, "L1")
        .replace("(#143),#12", "(#144),#12")
        .replace("#143=", "#144=COMPOUND_REPRESENTATION_ITEM('',LIST_REPRESENTATION_ITEM((#143,#144)));\n#143=");
    assert_eq!(remarks(&only(&with(&text, &[("#103=", &compound)])).remarks), [(140, "text", "L1".to_string())]);
}

/// What a validation property says about entity `on`, before `#103`.
fn callout(on: u64, text: &str) -> String {
    format!(
        "#150=PROPERTY_DEFINITION('pmi validation property','',#{on});\n\
         #151=PROPERTY_DEFINITION_REPRESENTATION(#150,#152);\n#152=REPRESENTATION('',(#153,#154),#12);\n\
         #153=DESCRIPTIVE_REPRESENTATION_ITEM('equivalent unicode string','{text}');\n\
         #154=INTEGER_REPRESENTATION_ITEM('number of annotations',1);\n#103="
    )
}

/// The non-ASCII characters as a STEP file has them.
fn coded(text: &str) -> String {
    let one = |c: char| if c.is_ascii() { c.to_string() } else { format!("\\X2\\{:04X}\\X0\\", u32::from(c)) };
    text.replace('\\', "\\\\").chars().map(one).collect()
}

const MORE: &str = "callout_says_more";
const DIFFERS: &str = "differs_from_callout";

#[test]
fn ac19_a_callout_is_compared_and_never_taken_over() {
    let text = file("tol/position_mmc_abc.stp");
    let t = |on: u64, said: &str| only(&with(&text, &[("#103=", &callout(on, &coded(said)))]));
    let good = "FCF\\w⌖\\w⌀0.1Ⓜ\\wA\\wB\\wC";
    assert_eq!((doubts(&t(100, good)), t(100, good).remarks), (vec![], vec![]));
    let same = ["FCF\\w\\w⌀.10Ⓜ\\wA\\wB\\wC", "FCF\\w⌖\\w⌀ 0.100 Ⓜ\\wA\\wB\\wC"];
    let differs = [
        "FCF\\w⌓\\w⌀0.1Ⓜ\\wA\\wB\\wC",
        "FCF\\w⌖\\w⌀0.12Ⓜ\\wA\\wB\\wC",
        "FCF\\w⌖\\w0.1Ⓜ\\wA\\wB\\wC",
        "FCF\\w⌖\\wS⌀0.1Ⓜ\\wA\\wB\\wC",
        "FCF\\w⌖\\w⌀0.1\\wA\\wB\\wC",
        "FCF\\w⌖\\w⌀0.1Ⓛ\\wA\\wB\\wC",
        "FCF\\w⌖\\w⌀0.1ⓂⓅ5\\wA\\wB\\wC",
        "FCF\\w⌖\\w⌀0.1ⓂⒻ\\wA\\wB\\wC",
        "FCF\\w⌖\\w⌀0.1Ⓜ\\wA\\wC\\wB",
        "FCF\\w⌖\\w⌀0.1Ⓜ\\wA\\wB",
        "FCF\\w⌖\\w⌀0.1Ⓜ\\wA-B\\wC",
        "FCF\\w⌖\\w⌀0.1Ⓜ\\wA\\wBⓂ\\wC",
        "FCF\\w⌖\\w⌀0.1Ⓜ/25\\wA\\wB\\wC",
        "FCF\\w⌖\\w⌀0.1Ⓜ CZ\\wA\\wB\\wC",
        "FCF\\w⌖\\w⌀0.1ⓂⓇ\\wA\\wB\\wC",
        "FCF\\w⌖\\w⌀0.1Ⓜ 0.3 MAX\\wA\\wB\\wC",
        "FCF\\w⌖\\w⌀0,2Ⓜ\\wA\\wB\\wC",
        "⌖\\w⌀0.9Ⓜ\\wA\\wB\\wC",
    ];
    let more = [
        "FCF\\w⌖\\w⌀0.1Ⓜ\\wA\\wB\\wC\\n⌀0.05Ⓜ\\wA",
        "FCF\\w⌖\\w⌀0.1Ⓜ\\wA\\wB\\wC\\xTXT\\w2X INDIVIDUALLY",
        "FCF\\w⌖\\w⌀0.1Ⓜ MAX\\wA\\wB\\wC",
        "FCF\\w⌗\\w⌀0.1Ⓜ\\wA\\wB\\wC",
        "FCF\\w⌖\\w⌀0.1Ⓜ\\wA[x]\\wB\\wC",
        "AAS\\w\\x\\nFCF\\w⌖\\w⌀0.1Ⓜ\\wA\\wB\\wC",
        "BOTH SIDES",
    ];
    let all = [(&same[..], vec![]), (&differs[..], vec![DIFFERS]), (&more[..], vec![MORE])];
    for (said, want) in all {
        for s in said {
            let t = t(100, s);
            assert_eq!(doubts(&t), want, "{s}");
            assert_eq!(t.remarks.iter().filter(|r| r.what == "callout").count(), want.len(), "{s}");
            assert_eq!(t.segments[0].value.quantity.text(), "0.1");
        }
    }
    // Something unknown does not hide a wrong value.
    assert_eq!(doubts(&t(100, "FCF\\w⌖\\w⌀0.7Ⓜ ⓧ\\wA\\wB\\wC")), [DIFFERS, MORE]);
    // What the callout lacks.
    let data = |changes: &[(&str, &str)]| {
        let more = callout(100, &coded(good));
        doubts(&only(&with(&with(&text, &[("#103=", &more)]), changes)))
    };
    assert_eq!(data(&[(MMC, &format!("{MMC}.,.RECIPROCITY_REQUIREMENT"))]), [DIFFERS]);
    assert_eq!(data(&[(MMC, &format!("{MMC}.,.COMMON_ZONE"))]), [DIFFERS]);
    assert_eq!(data(&[(",#51,$)", ",#51,(SIMPLE_DATUM_REFERENCE_MODIFIER(.TRANSLATION.)))")]), [DIFFERS]);
    // A long text is told and not compared.
    assert_eq!(doubts(&t(100, &format!("{good}{}", " ".repeat(5000)))), [MORE]);
    // Beside a text that the result has already it says nothing new.
    let known =
        callout(100, &coded(&format!("{good}\\xTXT\\wEACH\\nLINE"))).replace("#103=", &text_on(43, "Each /n line"));
    let known = only(&with(&text, &[("#103=", &known)]));
    assert_eq!(doubts(&known), ["text_at_feature"]);
    assert_eq!(remarks(&known.remarks), [(140, "text", "Each\\u{a}line".to_string())]);
}

#[test]
fn ac19_callouts_of_presentations_and_composite_frames() {
    let shown = |on: &[u64], text: &str| {
        let links: String =
            on.iter().map(|n| format!("#16{n}=DRAUGHTING_MODEL_ITEM_ASSOCIATION('','',#{n},$,#159);\n")).collect();
        "#158=CHARACTERIZED_ITEM_WITHIN_REPRESENTATION('','',#159,$);\n#159=DRAUGHTING_CALLOUT('',());\n".to_string()
            + &links
            + &callout(158, &coded(text))
                .replace("'pmi validation property'", "' PMI Validation Property '")
                .replace("'equivalent unicode string'", "'Equivalent Unicode String '")
    };
    let text = file("tol/composite.stp");
    let made = |on: &[u64], said: &str| {
        let part = shown(on, said);
        let part = part.strip_suffix("#103=").unwrap();
        with(&text, &[("#100=", &format!("{part}#100="))])
    };
    let t = |on: &[u64], said: &str| doubts(&only(&made(on, said)));
    let both_rows = "FCF\\w⌖\\w⌀0.5\\wA\\wB\\wC\\n⌀0.2\\wA";
    let none: [&str; 0] = [];
    assert_eq!(t(&[100, 110], both_rows), none);
    // Tied to the first segment or to the second only.
    assert_eq!(t(&[100], both_rows), none);
    assert_eq!(t(&[110], both_rows), none);
    assert_eq!(t(&[100, 110], "FCF\\w⌖\\w⌀0.5\\wA\\wB\\wC\\n⌀0.25\\wA"), [DIFFERS]);
    assert_eq!(t(&[100, 110], &format!("{both_rows}\\n⌀0.1\\wA")), [MORE]);
    // In another order, and with a row less than the data has.
    assert_eq!(t(&[100, 110], "FCF\\w⌖\\w⌀0.2\\wA\\n⌀0.5\\wA\\wB\\wC"), [DIFFERS]);
    assert_eq!(t(&[100], "FCF\\w⌖\\w⌀0.5\\wA\\wB\\wC"), [DIFFERS]);
    // Each segment in a callout of its own, whichever segment that is tied to.
    let rows = ["FCF\\w⌖\\w⌀0.5\\wA\\wB\\wC", "FCF\\w⌖\\w⌀0.2\\wA", "FCF\\w⌖\\w⌀0.2\\wA\\n⌀0.05\\wA"];
    let two = |on: [u64; 2], second: &str| {
        let one = callout(on[0], &coded(rows[0]));
        let other = callout(on[1], &coded(second)).replace("#15", "#17");
        let both = one.replace("#103=", &other).replace("#103=", "#100=");
        doubts(&only(&with(&text, &[("#100=", &both)])))
    };
    for on in [[100, 110], [110, 100], [100, 100], [110, 110]] {
        assert_eq!(two(on, rows[1]), none, "{on:?}");
        assert_eq!(two(on, rows[2]), [MORE], "{on:?}");
        assert_eq!(two(on, rows[0]), [DIFFERS], "{on:?}");
    }
    let left = |text: &str| {
        let g = graph(text);
        let (dims, datums) = (map_dimensions(&g, &DIGEST).unwrap(), map_datums(&g, &DIGEST).unwrap());
        let tolerances = map_tolerances(&g, &datums, &DIGEST).unwrap();
        texts_left(&g, &dims, &datums, &tolerances).len()
    };
    assert_eq!(left(&made(&[100, 110], both_rows)), 0);
    assert_eq!(left(&made(&[100, 110], "BOTH SIDES")), 0);
    // About nothing, and about a tolerance that is not taken over.
    assert_eq!(left(&made(&[], both_rows)), 1);
    let refused = with(&made(&[100, 110], both_rows), &[("(#91))POS", "(#999))POS")]);
    assert_eq!(left(&refused), 1);
    // Words on an aspect alone are a text of the aspect.
    assert_eq!(t(&[43], "TXT\\nBOTH SIDES"), ["text_at_feature"]);
    assert_eq!(t(&[43], "TXT\\nA"), none);
    // The list of datums.
    let list = |said: &str| {
        let part = callout(110, said).replace("equivalent unicode string", "datum references");
        doubts(&only(&with(&text, &[("#100=", &format!("{}#100=", part.strip_suffix("#103=").unwrap()))])))
    };
    assert_eq!(list("A"), none);
    for wrong in ["none", "B", "A,B", "A-B", ""] {
        assert_eq!(list(wrong), [DIFFERS], "{wrong}");
    }
}

#[test]
fn ac18_texts_at_datums_and_contradictions() {
    let text = file("tol/position_mmc_abc.stp");
    let at_c = with(&text, &[("#103=", &text_on(42, "4X INDIVIDUALLY"))]);
    assert_eq!(doubts(&only(&at_c)), ["text_at_datum"]);
    let without_c = with(&at_c, &[("#81,#82)", "#81)")]);
    assert_eq!(doubts(&only(&without_c)), [""; 0]);
    let unequal = file("tol/profile_unequal.stp");
    let of = |t: &str, changes: &[(&str, &str)]| doubts(&only(&with(t, changes)));
    let shift = "LENGTH_MEASURE(0.1)";
    assert_eq!(of(&unequal, &[(shift, "LENGTH_MEASURE(0.4)")]), [""; 0]);
    assert_eq!(of(&unequal, &[(shift, "LENGTH_MEASURE(0.41)")]), ["displacement_beyond_zone"]);
    let max = |value: &str, unit: &str| {
        let part = format!(
            "#130=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({value}),#{unit});\n\
             #131=(CONVERSION_BASED_UNIT('INCH',#132)LENGTH_UNIT()NAMED_UNIT(#133));\n\
             #132=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#10);\n\
             #133=DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.);\n#103="
        );
        let name = format!("GEOMETRIC_TOLERANCE_WITH_MODIFIERS((.{MMC}.))");
        let with_max = format!("GEOMETRIC_TOLERANCE_WITH_MAXIMUM_TOLERANCE(#130){name}");
        of(&text, &[("#103=", &part), (&name, &with_max)])
    };
    assert_eq!(max("0.2", "10"), [""; 0]);
    assert_eq!(max("0.05", "10"), ["maximum_below_tolerance"]);
    assert_eq!(max("0.2", "131"), ["units_differ"]);
}

/// The file with one dimension of 8 inch (#9252) put right to 8 mm.
fn one_in_mm(text: &str) -> String {
    let (before, after) = text.split_once("#9252=").unwrap();
    format!("{before}#9252={}", with(after, &[("#8506", "#12")]))
}

#[test]
fn ac20_callouts_and_texts_do_not_run_away() {
    let position = file("tol/position_mmc_abc.stp");
    let prop = |i: usize, on: u64, name: [&str; 2], text: &str| {
        format!(
            "#{i}0=PROPERTY_DEFINITION('{}','',#{on});\n#{i}1=PROPERTY_DEFINITION_REPRESENTATION(#{i}0,#{i}2);\n\
             #{i}2=REPRESENTATION('',(#{i}3),#12);\n#{i}3=DESCRIPTIVE_REPRESENTATION_ITEM('{}','{text}');\n",
            name[0], name[1]
        )
    };
    let callout = ["pmi validation property", "equivalent unicode string"];
    let long = "y ".repeat(2000);
    // Many texts on one aspect, and many words beside many texts.
    let aspect: String =
        (0..1500).map(|i| prop(1000 + i, 44, callout, &format!("NOTE\\\\w{i} {}", "z ".repeat(400)))).collect();
    let texts: String = (0..100).map(|i| prop(1000 + i, 43, ["semantic text", ""], &long)).collect();
    let words: String = (0..16).map(|i| prop(2000 + i, 100, callout, &"NOTE\\\\wy\\\\x".repeat(400))).collect();
    let start = std::time::Instant::now();
    for more in [aspect, texts + &words] {
        let g = graph(&with(&position, &[("#103=", &(more + "#103="))]));
        let datums = map_datums(&g, &DIGEST).unwrap();
        match map_tolerances(&g, &datums, &DIGEST) {
            Ok(_) | Err(PmiError::LimitExceeded { .. }) => {}
            Err(e) => panic!("{e:?}"),
        }
    }
    // Generous for a debug build: before the fix it was minutes.
    assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
}

#[test]
fn ac19_a_missing_mark_of_all_around_is_found_from_any_segment() {
    let text = file("tol/composite.stp").replace("POSITION_TOLERANCE", "SURFACE_PROFILE_TOLERANCE");
    let text = with(&text, &[("#43=SHAPE_ASPECT(", "#43=ALL_AROUND_SHAPE_ASPECT(")]);
    // A profile has no diameter sign, so its zones go.
    let text: String = text.lines().filter(|l| !l.contains("TOLERANCE_ZONE")).map(|l| l.to_string() + "\n").collect();
    let rows = "FCF\\w⌓\\w0.5\\wA\\wB\\wC\\n0.2\\wA";
    for on in [100, 110] {
        let said = |callout_text: &str| {
            let part = callout(on, &coded(callout_text)).replace("#103=", "#100=");
            doubts(&only(&with(&text, &[("#100=", &part)])))
        };
        assert_eq!(said(rows), [DIFFERS], "{on}");
        assert_eq!(said(&format!("AAS\\w\\x\\n{rows}")), [""; 0], "{on}");
        assert_eq!(said(&format!("{rows}\\x\\nTXT\\wALL AROUND")), [""; 0], "{on}");
    }
}

/// A callout at the box of datum A that says `B`: the file has a datum B, but the text is told all
/// the same, because it contradicts its own box.
#[test]
fn the_label_of_another_datum_is_told() {
    let base = file("tol/position_mmc_abc.stp");
    for (on, said, left) in [(50, "A", 0), (50, "B", 1), (40, "A", 0), (40, "B", 1), (43, "B", 0)] {
        let g = graph(&with(&base, &[("#103=", &callout(on, said))]));
        let dims = map_dimensions(&g, &DIGEST).unwrap();
        let datums = map_datums(&g, &DIGEST).unwrap();
        let tolerances = map_tolerances(&g, &datums, &DIGEST).unwrap();
        let found = texts_left(&g, &dims, &datums, &tolerances);
        assert_eq!(found.len(), left, "{on} {said} {found:?}");
    }
    // A label that no datum has is a remark on the datum itself.
    let g = graph(&with(&base, &[("#103=", &callout(50, "D"))]));
    let datums = map_datums(&g, &DIGEST).unwrap();
    let a = datums.datums.iter().find(|d| d.label.as_str() == "A").unwrap();
    assert!(a.remarks.iter().any(|r| r.text.as_display().to_string() == "D"), "{a:?}");
}
