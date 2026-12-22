//! Acceptance criteria of `IO.CAD.PMI.DAT`. Expected values are worked out by hand from the text
//! of the files, or are what the independent exporter was asked for (`occt/make_parts.py`).
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_gdt::chars::model::enums::{MaterialModifier, PrecedenceRank, ReducedDatum, ReferencedComponent};
use fid_gdt::chars::model::fcf::{CompoundMember, DatumPrecedence, DatumReference, DatumTarget, DatumUse};
use fid_gdt::chars::model::Wire;
use fid_gdt::drf::datum::TargetKind;
use fid_io_pmi::dat::{map_datums, map_datums_with, DatMapOut, DatumModifier, MappedDatum, FORMS, MODIFIERS};
use fid_io_pmi::dim::{map_dimensions, Ask, AuthoredValue, Remark};
use fid_io_pmi::{read_pmi, PmiBound, PmiError, PmiKind, PmiOptions};
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_step::{parse_with, resolve_header, HeaderOptions, ParseOptions};
use fid_types::Digest;
use std::path::Path;

fn file(name: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/pmi");
    std::fs::read_to_string(dir.join(name)).unwrap()
}

fn map_as(bytes: &[u8], digest: Digest, opts: &PmiOptions) -> Result<DatMapOut, PmiError> {
    let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
    let p21 = parse_with(bytes, &mut budget, &ParseOptions::default()).unwrap();
    let header = resolve_header(&p21, &HeaderOptions::default()).unwrap();
    map_datums_with(&read_pmi(&p21, &header).unwrap(), &digest, opts)
}

/// The mapper takes the digest from its caller, so any one will do.
fn map(text: &str) -> DatMapOut {
    map_as(text.as_bytes(), Digest::from_bytes([0xab; 32]), &PmiOptions::default()).unwrap()
}

/// `text` with every one of `changes` made, each of which must be possible.
fn with(text: &str, changes: &[(&str, &str)]) -> String {
    changes.iter().fold(text.to_string(), |t, (a, b)| {
        assert!(t.contains(a), "{a}");
        t.replacen(a, b, 1)
    })
}

fn q(v: &AuthoredValue) -> String {
    format!("{} {}", v.quantity.text(), v.quantity.unit().symbol())
}

fn modifier(m: &DatumModifier) -> String {
    match m {
        DatumModifier::Projected(l) => format!("PROJECTED {}", l.quantity().text()),
        m => MODIFIERS.iter().find(|(_, x)| x == m).unwrap().0.to_string(),
    }
}

/// `A(MAXIMUM_MATERIAL_REQUIREMENT)-B|C` for each system.
fn systems(o: &DatMapOut) -> Vec<String> {
    let member = |m: &fid_io_pmi::dat::BoxMember| {
        let all: Vec<_> = m.modifiers.iter().map(modifier).collect();
        let all = if all.is_empty() { String::new() } else { format!("({})", all.join(",")) };
        format!("{}{all}", m.label.as_str())
    };
    let one = |b: &fid_io_pmi::dat::DatumBox| b.members.iter().map(member).collect::<Vec<_>>().join("-");
    o.systems.iter().map(|s| s.boxes.iter().map(one).collect::<Vec<_>>().join("|")).collect()
}

/// `A 40:[30]` for each datum: its label and its features with their faces.
fn features(d: &MappedDatum) -> String {
    let all: Vec<_> = d.features.iter().map(|f| format!("{}:{:?}", f.entity, f.faces)).collect();
    format!("{} {}", d.label, all.join(" "))
}

/// `A3 rectangle target length 10 mm at 1.5/2/0 on []`.
fn target(t: &fid_io_pmi::dat::MappedTarget) -> String {
    let sizes: String = t.sizes.iter().map(|(n, v)| format!(" {n} {}", q(v))).collect();
    let point = |p: &fid_io_pmi::dat::TargetPlacement| {
        let all: Vec<_> = p.point.iter().map(|v| v.quantity.text().to_string()).collect();
        format!(" at {}", all.join("/"))
    };
    let at = t.placement.as_ref().map_or(String::new(), point);
    format!("{} {}{sizes}{at} on {:?}", t.target.id(), t.form, t.faces)
}

fn doubts(d: &[fid_io_pmi::dat::DatumDoubt]) -> Vec<&'static str> {
    d.iter().map(|d| d.as_str()).collect()
}

fn remarks(r: &[Remark]) -> Vec<(u64, &'static str, String)> {
    r.iter().map(|r| (r.entity, r.what, r.text.as_display().to_string())).collect()
}

/// Entity, reason, the entity that is the reason and the name of everything unsupported.
fn refused(o: &DatMapOut) -> Vec<(u64, &'static str, u64, String)> {
    let name = |n: &Option<fid_io_reg::UntrustedText>| n.as_ref().map_or(String::new(), |n| n.as_display().to_string());
    o.unsupported.iter().map(|u| (u.entity, u.cause, u.because, name(&u.name))).collect()
}

fn references(text: &str) -> Vec<DatumReference> {
    map(text).systems[0].references(ReferencedComponent::Actual)
}

fn single(r: &DatumReference) -> &DatumUse {
    let DatumTarget::Datum(u) = &r.datum else { panic!("{r:?}") };
    u
}

const MMB: &str = "MAXIMUM_MATERIAL_REQUIREMENT";

#[test]
fn ac1_three_datums_and_their_system() {
    let o = map(&file("dat/abc_drf.stp"));
    assert_eq!(o.datums.iter().map(features).collect::<Vec<_>>(), ["A 40:[30]", "B 41:[31]", "C 42:[32]"]);
    assert!(o.datums.iter().all(|d| d.doubts.is_empty() && d.remarks.is_empty() && d.targets.is_empty()));
    assert_eq!(systems(&o), ["A|B|C"]);
    let s = &o.systems[0];
    let ranks: Vec<_> = s.boxes.iter().map(|b| b.rank).collect();
    assert_eq!(ranks, [PrecedenceRank::Primary, PrecedenceRank::Secondary, PrecedenceRank::Tertiary]);
    assert_eq!((s.entity, s.boxes[0].entity, s.boxes[0].members[0].datum), (90, 80, 50));
    assert!(o.unsupported.is_empty() && s.doubts.is_empty());
    assert_eq!((o.state, o.interpretation), ("read_from_file_not_confirmed", "provisional"));
}

#[test]
fn ac2_ac7_a_common_datum_and_what_has_to_be_asked() {
    let text = file("dat/common_ab_mmb.stp");
    let o = map(&text);
    assert_eq!(systems(&o), [format!("A({MMB})-B({MMB})|C")]);
    assert_eq!(o.systems[0].asks, [Ask::ReferencedComponent]);
    for component in [ReferencedComponent::Nominal, ReferencedComponent::Actual] {
        let r = o.systems[0].references(component);
        assert_eq!(r[1].precedence, DatumPrecedence::Known(PrecedenceRank::Secondary));
        let DatumTarget::Compound(c) = &r[0].datum else { panic!() };
        for (m, label) in c.members.iter().zip(["A", "B"]) {
            let CompoundMember::Datum(u) = m else { panic!() };
            assert_eq!((u.label.as_str(), u.material, u.component), (label, MaterialModifier::Maximum, component));
        }
        let u = single(&r[1]);
        assert_eq!((u.label.as_str(), u.material, u.component), ("C", MaterialModifier::None, component));
        // The model takes what was made.
        assert!(r.iter().all(|r| DatumReference::from_value(&r.to_value()).unwrap() == *r));
    }
}

#[test]
fn ac3_targets_with_sizes_and_positions() {
    let o = map(&file("dat/targets.stp"));
    let [a] = o.datums.as_slice() else { panic!() };
    let targets: Vec<_> = a.targets.iter().map(target).collect();
    let rectangle = "A3 rectangle target length 10 mm target width 5 mm at 50/30/0 on []";
    assert_eq!(targets, ["A1 point at 1.5/2/0 on []", "A2 point at 90/2/0 on []", rectangle]);
    let kinds: Vec<_> = a.targets.iter().map(|t| t.target.kind()).collect();
    assert_eq!(kinds, [TargetKind::Point, TargetKind::Point, TargetKind::Area]);
    let p = a.targets[1].placement.as_ref().unwrap();
    assert_eq!((&*p.point[0].lexeme, p.axis.as_ref().unwrap().join(" ")), ("9.E1", "0. 0. 1.".to_string()));
    assert_eq!(a.targets[2].target.geometry().as_str(), format!("step.{}.120", "ab".repeat(16)));
    assert!(o.unsupported.is_empty());
    assert_eq!(doubts(&a.targets[0].doubts), ["target_without_face"]);
}

const SIMPLE: &str = "SIMPLE_DATUM_REFERENCE_MODIFIER(.NO_SUCH_MODIFIER.)";

/// System A with these modifiers.
fn modified(modifiers: &str) -> String {
    with(&file("dat/unknown_modifier.stp"), &[(SIMPLE, modifiers)])
}

#[test]
fn ac4_an_unknown_modifier() {
    let o = map(&file("dat/unknown_modifier.stp"));
    assert_eq!((o.datums.len(), o.systems.len()), (1, 0));
    let why = |name: &str| (90, "modifier_unknown", 80, name.to_string());
    assert_eq!(refused(&o), [(80, "owner_unsupported", 90, String::new()), why("NO_SUCH_MODIFIER")]);
    // Known to the schema, but the model has no member for it.
    assert_eq!(refused(&map(&modified("SIMPLE_DATUM_REFERENCE_MODIFIER(.FREE_STATE.)")))[1], why("FREE_STATE"));
    assert_eq!(refused(&map(&modified("OTHER(.PLANE.)")))[1], why("OTHER"));
    assert_eq!(refused(&map(&modified("'PLANE'")))[1], why(""));
}

#[test]
fn ac5_the_same_file_the_same_result() {
    let text = file("dat/targets.stp");
    assert_eq!(map(&text), map(&text));
    let other = map_as(text.as_bytes(), Digest::from_bytes([1; 32]), &PmiOptions::default()).unwrap();
    assert_ne!(other.datums[0].targets[0].target, map(&text).datums[0].targets[0].target);
}

/// The members of a datum use that differ from one without modifiers, as the model writes them.
fn members(text: &str) -> Vec<String> {
    let of = |t: &str| {
        let fid_canon::CValue::Obj(o) = single(&references(t)[0]).to_value() else { panic!() };
        o
    };
    let plain =
        of(&with(text, &[]).replace(&text[text.find("#50,(").unwrap()..text.find("#90=").unwrap()], "#50,$);\n"));
    of(text)
        .into_iter()
        .filter(|(k, v)| plain.get(k) != Some(v))
        .map(|(k, v)| format!("{k}={}", String::from_utf8(fid_canon::to_canonical_bytes(&v).unwrap()).unwrap()))
        .collect()
}

#[test]
fn ac6_every_modifier_has_its_member() {
    let expected = [
        ("ANY_CROSS_SECTION", "section=\"ACS\""),
        ("ANY_LONGITUDINAL_SECTION", "section=\"ALS\""),
        ("BASIC", "simulator_size={\"basic\":\"BASIC\"}"),
        ("CONTACTING_FEATURE", "contacting_feature=true"),
        ("DEGREE_OF_FREEDOM_CONSTRAINT_U", "degrees_of_freedom=[\"U\"]"),
        ("DEGREE_OF_FREEDOM_CONSTRAINT_V", "degrees_of_freedom=[\"V\"]"),
        ("DEGREE_OF_FREEDOM_CONSTRAINT_W", "degrees_of_freedom=[\"W\"]"),
        ("DEGREE_OF_FREEDOM_CONSTRAINT_X", "degrees_of_freedom=[\"X\"]"),
        ("DEGREE_OF_FREEDOM_CONSTRAINT_Y", "degrees_of_freedom=[\"Y\"]"),
        ("DEGREE_OF_FREEDOM_CONSTRAINT_Z", "degrees_of_freedom=[\"Z\"]"),
        ("DISTANCE_VARIABLE", "distance_variable=true"),
        ("LEAST_MATERIAL_REQUIREMENT", "material=\"LEAST\""),
        ("LINE", "reduced=\"SL\""),
        ("MAJOR_DIAMETER", "diameter=\"MD\""),
        ("MAXIMUM_MATERIAL_REQUIREMENT", "material=\"MAXIMUM\""),
        ("MINOR_DIAMETER", "diameter=\"LD\""),
        ("ORIENTATION", "constrain_orientation=true"),
        ("PITCH_DIAMETER", "diameter=\"PD\""),
        ("PLANE", "reduced=\"PL\""),
        ("POINT", "reduced=\"PT\""),
        ("TRANSLATION", "translation=true"),
    ];
    assert_eq!(MODIFIERS.iter().map(|m| m.0).collect::<Vec<_>>(), expected.map(|e| e.0));
    for (name, member) in expected {
        // One exporter writes the type of the select, another does not.
        for form in [format!("SIMPLE_DATUM_REFERENCE_MODIFIER(.{name}.)"), format!(".{name}.")] {
            assert_eq!(members(&modified(&form)), [member], "{form}");
        }
    }
    assert_eq!(members(&modified(".PLANE.,.BASIC.")).len(), 2);
    let two = members(&modified(".DEGREE_OF_FREEDOM_CONSTRAINT_X.,.DEGREE_OF_FREEDOM_CONSTRAINT_U."));
    assert_eq!(two, ["degrees_of_freedom=[\"X\",\"U\"]"]);
    for twice in [".PLANE.,.POINT.", ".BASIC.,.BASIC.", ".LEAST_MATERIAL_REQUIREMENT.,.MAXIMUM_MATERIAL_REQUIREMENT."] {
        assert_eq!(refused(&map(&modified(twice)))[1].1, "modifier_conflict", "{twice}");
    }
    assert!(FORMS.windows(2).all(|w| w[0].0 < w[1].0));
}

/// Modifiers with a value are entities of their own.
#[test]
fn ac6_a_projected_datum() {
    let entity = |kind: &str, value: &str| {
        let more = format!(
            "#81=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(12.50),#10);\n\
             #82=DATUM_REFERENCE_MODIFIER_WITH_VALUE(.{kind}.,{value});\n#90="
        );
        with(&modified("#82"), &[("#90=", &more)])
    };
    let r = references(&entity("PROJECTED", "#81"));
    assert_eq!(single(&r[0]).projected.as_ref().unwrap().quantity().text(), "12.50");
    assert!(map(&entity("PROJECTED", "#81")).unsupported.is_empty());
    let why = |kind, value| {
        let o = map(&entity(kind, value));
        assert!(o.systems.is_empty());
        let r = refused(&o).into_iter().find(|r| r.0 == 90).unwrap();
        (r.1, r.2, r.3)
    };
    assert_eq!(why("SPHERICAL", "#81"), ("modifier_unknown", 82, "SPHERICAL".into()));
    assert_eq!(why("PROJECTED", "$"), ("modifier_without_value", 82, String::new()));
    assert_eq!(why("PROJECTED", "#999"), ("reference_undefined", 999, String::new()));
}

#[test]
fn ac6_modifiers_on_a_whole_common_datum() {
    let whole = |m: &str| {
        with(
            &file("dat/common_ab_mmb.stp"),
            &[("COMMON_DATUM_LIST((#83,#84)),$", &format!("COMMON_DATUM_LIST((#83,#84)),({m})"))],
        )
    };
    let DatumTarget::Compound(c) = references(&whole(".PLANE.")).remove(0).datum else { panic!() };
    assert_eq!(c.reduced, Some(ReducedDatum::Pl));
    let o = map(&whole(".MAXIMUM_MATERIAL_REQUIREMENT."));
    assert!(o.systems.is_empty());
    assert_eq!(refused(&o).last().unwrap(), &(90, "modifier_on_common_datum", 80, String::new()));
}

#[test]
fn ac8_what_looks_wrong_is_named_and_kept() {
    let abc = file("dat/abc_drf.stp");
    let o = map(&with(&abc, &[(".F.,'B')", ".F.,'A')")]));
    assert_eq!(o.datums.iter().map(|d| doubts(&d.doubts).len()).collect::<Vec<_>>(), [1, 1, 0]);
    assert_eq!((systems(&o), doubts(&o.systems[0].doubts)), (vec!["A|A|C".into()], vec!["label_of_two_datums"]));
    // A datum without a feature: its feature belongs to B, which then has two.
    // The label is counted also where the other datum is unsupported.
    let o = map(&with(&abc, &[(".F.,'B')", ".F.,'A')"), ("#41=DATUM_FEATURE", "#41=SHAPE_ASPECT")]));
    assert_eq!(doubts(&o.datums[0].doubts), ["label_of_two_datums"]);
    let label = o.unsupported.iter().find(|u| u.entity == 51).unwrap().label.as_ref().unwrap();
    assert_eq!(label.as_display().to_string(), "A");
    let o = map(&with(&abc, &[("#41,#51);", "#40,#51);")]));
    assert_eq!(doubts(&o.datums[0].doubts), ["feature_of_two_datums"]);
    assert_eq!(doubts(&o.datums[1].doubts), ["feature_of_two_datums"]);
    let o = map(&with(&abc, &[("#40,#50);", "#40,#51);")]));
    assert_eq!(o.datums.iter().map(features).collect::<Vec<_>>(), ["A ", "B 40:[30] 41:[31]", "C 42:[32]"]);
    assert_eq!(
        (doubts(&o.datums[0].doubts), doubts(&o.datums[1].doubts)),
        (vec!["no_feature"], vec!["several_features"])
    );
    let o = map(&with(&abc, &[("#70=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#40,#20,#30);\n", "")]));
    assert_eq!((features(&o.datums[0]), doubts(&o.datums[0].doubts)), ("A 40:[]".into(), vec!["feature_without_face"]));
    let o = map(&with(&abc, &[(".F.,#51,$)", ".F.,#50,$)")]));
    assert_eq!((systems(&o), doubts(&o.systems[0].doubts)), (vec!["A|A|C".into()], vec!["datum_twice"]));

    let targets = file("dat/targets.stp");
    let o = map(&with(&targets, &[("'point',#21,.T.,'2')", "'point',#21,.T.,'1')")]));
    assert_eq!((o.datums[0].targets.len(), doubts(&o.datums[0].doubts)), (3, vec!["target_number_twice"]));
    let o = map(&with(&targets, &[("LENGTH_MEASURE(5.)", "LENGTH_MEASURE(0.)")]));
    assert_eq!(doubts(&o.datums[0].targets[2].doubts), ["target_without_face", "size_not_positive"]);
    // On a face, without its representation or with an incomplete one.
    let on = "#200=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#120,#20,#32);\n#5=";
    let o = map(&with(&targets, &[("#5=", on), ("#126=SHAPE_DEFINITION_REPRESENTATION(#125,#124);\n", "")]));
    let t = &o.datums[0].targets[2];
    assert_eq!(
        (target(t), doubts(&t.doubts)),
        ("A3 rectangle on [32]".into(), vec!["target_without_position", "size_missing"])
    );
    // Two aspects under a target, one of them without geometry.
    let two = "#200=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#201,#20,#32);\n#201=SHAPE_ASPECT('','',#21,.T.);\n\
               #202=SHAPE_ASPECT('','',#21,.T.);\n#203=FEATURE_FOR_DATUM_TARGET_RELATIONSHIP('','',#201,#100);\n\
               #204=FEATURE_FOR_DATUM_TARGET_RELATIONSHIP('','',#202,#100);\n#5=";
    let o = map(&with(&targets, &[("#5=", two)]));
    let t = &o.datums[0].targets[0];
    assert_eq!((t.faces.as_slice(), doubts(&t.doubts)), (&[32][..], vec!["target_without_face"]));
    let other = "#200=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11))REPRESENTATION_CONTEXT('other',''));\n#5=";
    let o = map(&with(&targets, &[("#5=", other), ("(#103),#12)", "(#103),#200)")]));
    let t = &o.datums[0].targets[0];
    assert_eq!(t.placement.as_ref().unwrap().context, Some(200));
    assert_eq!(doubts(&t.doubts), ["target_without_face", "position_in_other_context"]);
    let o = map(&with(&targets, &[("'rectangle'", "'circular curve'")]));
    assert_eq!((o.datums[0].targets.len(), doubts(&o.datums[0].doubts)), (2, vec!["target_unsupported"]));
    assert_eq!(refused(&o), [(120, "target_form_unknown", 120, "circular curve".into())]);
}

/// Files of CAD systems tie a face to the datum and leave its feature without one.
#[test]
fn ac1_a_face_of_the_datum_itself() {
    let abc = file("dat/abc_drf.stp");
    let usage = "#70=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#40,#20,#30);";
    let to_datum = usage.replace("#40", "#50");
    let o = map(&with(&abc, &[(usage, &to_datum)]));
    let a = &o.datums[0];
    assert_eq!((features(a), a.faces.as_slice(), doubts(&a.doubts)), ("A 40:[]".into(), &[30][..], vec![]));
    let both = format!("{usage}\n#79=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#50,#20,#32);");
    let o = map(&with(&abc, &[(usage, &both)]));
    let a = &o.datums[0];
    assert_eq!((features(a), a.faces.as_slice()), ("A 40:[30]".into(), &[32][..]));
    assert_eq!(doubts(&a.doubts), ["faces_beside_feature", "face_of_two_datums"]);
}

/// Each case: a change, and what is unsupported after it.
#[test]
fn ac8_nothing_is_missing() {
    let abc = file("dat/abc_drf.stp");
    let targets = file("dat/targets.stp");
    let why = |text: &str, changes: &[(&str, &str)]| -> Vec<(u64, &'static str, u64)> {
        let o = map(&with(text, changes));
        refused(&o).into_iter().map(|(a, b, c, _)| (a, b, c)).collect()
    };
    // A system goes with everything in it; its datums stay.
    let gone = |r: (u64, &'static str, u64)| {
        let all = [80, 81, 82].map(|n| (n, "owner_unsupported", 90));
        let mut all: Vec<_> = all.into_iter().filter(|a| a.0 != r.0).collect();
        all.push(r);
        all.sort_unstable();
        all
    };
    let system = "(#80,#81,#82)";
    for (to, cause, because) in [
        ("(#80,#81,#999)", "reference_undefined", 999),
        ("(#80,#81,#30)", "reference_unknown", 30),
        ("()", "system_incomplete", 90),
        ("(#80,#81,#50)", "reference_unknown", 50),
        ("(#80,#81,#82,#80,#81,#82)", "too_many_datums", 90),
    ] {
        let got = why(&abc, &[(system, to)]);
        assert!(got.contains(&(90, cause, because)), "{to}: {got:?}");
    }
    assert_eq!(why(&abc, &[(".F.,#51,$)", ".F.,#41,$)")]), gone((90, "datum_unknown", 41)));
    // An undefined datum: the box says so itself, and the system names what is missing.
    let got = why(&abc, &[(".F.,#51,$)", ".F.,#999,$)")]);
    assert!(got.contains(&(90, "reference_undefined", 999)) && got.contains(&(81, "reference_undefined", 999)));
    // A datum that cannot be taken over takes its feature and its system along.
    let got = why(&abc, &[(".F.,'B')", ".F.,'b')")]);
    let mut all = gone((90, "datum_unsupported", 51));
    all.extend([(41, "owner_unsupported", 51), (51, "label_unknown", 51)]);
    all.sort_unstable();
    assert_eq!(got, all);
    // Parts that belong to nothing.
    assert_eq!(why(&abc, &[(system, "(#80,#81)")]), [(82, "reference_without_system", 82)]);
    let lone = why(&abc, &[("#62=SHAPE_ASPECT_RELATIONSHIP('','',#42,#52);\n", "")]);
    assert_eq!(lone, [(42, "feature_without_datum", 42)]);
    let lone = why(&targets, &[("#101=SHAPE_ASPECT_RELATIONSHIP('','',#100,#50);\n", "")]);
    assert_eq!(lone, [(100, "target_without_datum", 100)]);
    // A box that names a feature where no box has one does not make it a part of the system.
    let stray = [
        ("#62=SHAPE_ASPECT_RELATIONSHIP('','',#42,#52);", "#62=SHAPE_ASPECT_RELATIONSHIP('','',#41,#52);"),
        ("#82=DATUM_REFERENCE_COMPARTMENT('','',#21,", "#82=DATUM_REFERENCE_COMPARTMENT('','',#42,"),
    ];
    assert_eq!(why(&abc, &stray), [(42, "feature_without_datum", 42)]);
    // A target whose number is a reference to a feature that belongs to nothing.
    let lone = "#200=DATUM_FEATURE('','',#21,.T.);\n#5=";
    let got = why(&targets, &[("#5=", lone), ("'point',#21,.T.,'1')", "'point',#21,.T.,#200)")]);
    assert_eq!(got, [(100, "target_number_unknown", 100), (200, "feature_without_datum", 200)]);
    // A size that is a datum feature, of no datum.
    let size = "#91=DIMENSIONAL_SIZE_WITH_DATUM_FEATURE('','',#21,.T.,#91,'diameter');\n#90=";
    assert_eq!(why(&abc, &[("#90=", size)]), [(91, "feature_without_datum", 91)]);
    // What is undefined below a target is the fault of that target alone.
    let missing = "#200=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#100,#20,#999);\n#5=";
    assert_eq!(why(&targets, &[("#5=", missing)]), [(100, "reference_undefined", 999)]);
    // A box without the attribute for its modifiers.
    let got = why(&abc, &[(".F.,#51,$)", ".F.,#51)")]);
    assert!(got.contains(&(90, "attribute_count", 81)), "{got:?}");
    // Types that the reader does not model.
    let got = why(&abc, &[("#90=", "#91=DATUM_REFERENCE(1,#50);\n#92=COMMON_DATUM('','',#21,.F.,'A-B');\n#90=")]);
    assert_eq!(got, [(91, "type_not_supported", 91), (92, "type_not_supported", 92)]);
    assert!(why(&abc, &[("#51=DATUM(", "#51=COMMON_DATUM(")]).contains(&(51, "type_not_supported", 51)));
    // A plain aspect is no datum feature.
    let got = why(&abc, &[("#40=DATUM_FEATURE", "#40=SHAPE_ASPECT")]);
    assert!(got.contains(&(50, "feature_unknown", 40)), "{got:?}");

    // Targets.
    let two = "#200=DATUM('','',#21,.F.,'B');\n#201=SHAPE_ASPECT_RELATIONSHIP('','',#100,#200);\n#100=";
    assert_eq!(why(&targets, &[("#100=", two)]), [(100, "target_of_two_datums", 200)]);
    for (from, to, cause, because) in [
        ("'target width'", "'target depth'", "target_size_unknown", 128),
        (",#127,#128", ",#127", "target_size_missing", 120),
        ("'target width'", "'target length'", "several_values", 128),
        (".T.,'3')", ".T.,'A3')", "target_number_unknown", 120),
        (".T.,'3')", ".T.,'100')", "target_number_unknown", 120),
        ("'rectangle'", "'area'", "target_size_unknown", 127),
        ("(#123,#127,#128)", "(#123,#103,#127,#128)", "several_positions", 103),
        ("('',(50.,30.,0.))", "('',(50.,30.))", "no_geometry", 120),
    ] {
        let got = why(&targets, &[(from, to)]);
        assert!(got.len() == 1 && got[0].1 == cause && got[0].2 == because, "{from}: {got:?}");
    }
}

#[test]
fn ac8_ac9_what_else_the_file_says() {
    let text = with(
        &file("dat/targets.stp"),
        &[
            ("#40=DATUM_FEATURE('','',", "#40=DATUM_FEATURE('Simple Datum.1','A',"),
            ("('','rectangle',", "('Target.3','rectangle',"),
            (",#127,#128", ",#127,#128,#6"),
        ],
    );
    let o = map(&text);
    let a = &o.datums[0];
    assert_eq!(remarks(&a.remarks), [(40, "name", "Simple Datum.1".into())]);
    assert_eq!(
        remarks(&a.targets[2].remarks),
        [(120, "name", "Target.3".into()), (6, "other_geometry", "DIRECTION".into())]
    );
    // A placement of another name is no position; both texts of an entry; a relationship.
    let more = "#200=AXIS2_PLACEMENT_3D('movable direction',#102,$,$);\n\
                #201=DESCRIPTIVE_REPRESENTATION_ITEM('movable','yes');\n\
                #202=SHAPE_ASPECT_RELATIONSHIP('partial','half',#40,#100);\n#5=";
    let text = with(&file("dat/targets.stp"), &[("(#103),", "(#103,#200,#201),"), ("#5=", more)]);
    let o = map(&text);
    let expected = [
        (202, "relationship", "#40 to #100 partial half".to_string()),
        (201, "other_geometry", "movable: yes".into()),
        (200, "placement", "movable direction".into()),
    ];
    assert_eq!(remarks(&o.datums[0].targets[0].remarks), expected);
    assert_eq!(target(&o.datums[0].targets[0]), "A1 point at 1.5/2/0 on []");
    assert_eq!(remarks(&o.datums[0].remarks), expected[..1]);
    // A size that is a datum feature, and every item as a complex instance.
    let text = with(
        &file("dat/abc_drf.stp"),
        &[
            (
                "#40=DATUM_FEATURE('','',#21,.T.);",
                "#40=DIMENSIONAL_SIZE_WITH_DATUM_FEATURE('','',#21,.T.,#40,'diameter');",
            ),
            ("#51=DATUM('','',#21,.F.,'B');", "#51=(DATUM('B')SHAPE_ASPECT('','',#21,.F.));"),
            (
                "#81=DATUM_REFERENCE_COMPARTMENT('','',#21,.F.,#51,$);",
                "#81=(DATUM_REFERENCE_COMPARTMENT()GENERAL_DATUM_REFERENCE(#51,(.PLANE.))SHAPE_ASPECT('','',#21,.F.));",
            ),
            (
                "#90=DATUM_SYSTEM('','',#21,.F.,(#80,#81,#82));",
                "#90=(DATUM_SYSTEM((#80,#81,#82))SHAPE_ASPECT('frame','',#21,.F.));",
            ),
        ],
    );
    let o = map(&text);
    assert_eq!((systems(&o), features(&o.datums[0])), (vec!["A|B(PLANE)|C".into()], "A 40:[30]".into()));
    assert_eq!(remarks(&o.systems[0].remarks), [(90, "name", "frame".into())]);
    assert!(o.unsupported.is_empty(), "{:?}", o.unsupported);
}

#[test]
fn ac9_the_files_of_an_independent_exporter() {
    // The faces of the block by the point and direction of their surfaces in the file.
    let (z0, y0, x0, hole1, hole2) = (373, 137, 17, 459, 486);
    let cases: [(&str, &str, &[u64]); 7] = [
        ("position_mmc_abc", "A|B|C", &[z0, y0, x0]),
        ("position_mmb", "A|B(MAXIMUM_MATERIAL_REQUIREMENT)", &[z0, hole2]),
        ("common_datum", "A-B", &[hole1, hole2]),
        ("profile_free_state", "A", &[z0]),
        (
            "common_mmb",
            "A(MAXIMUM_MATERIAL_REQUIREMENT)-B(MAXIMUM_MATERIAL_REQUIREMENT)|C",
            &[hole1, hole2, z0],
        ),
        (
            "datum_modifiers",
            "A(PLANE,CONTACTING_FEATURE)|B(ANY_CROSS_SECTION,DEGREE_OF_FREEDOM_CONSTRAINT_X,DEGREE_OF_FREEDOM_CONSTRAINT_W)|C",
            &[z0, hole2, x0],
        ),
        ("datum_targets", "A|B", &[z0, y0]),
    ];
    for (name, expected, faces) in cases {
        let o = map(&file(&format!("occt/{name}.stp")));
        assert_eq!((systems(&o), o.datums.len()), (vec![expected.to_string()], faces.len()), "{name}");
        assert!(o.unsupported.is_empty(), "{name}: {:?}", o.unsupported);
        for (d, face) in o.datums.iter().zip(faces) {
            assert!(d.doubts.is_empty(), "{name}: {d:?}");
            let all = d.features.iter().map(|f| &f.faces).chain(d.targets.iter().map(|t| &t.faces));
            assert!(all.clone().count() > 0 && all.clone().all(|f| f.as_slice() == [*face]), "{name}: {d:?}");
        }
    }
    let o = map(&file("occt/datum_targets.stp"));
    let targets: Vec<_> =
        o.datums[0].targets.iter().map(|t| target(t).split(" on ").next().unwrap().to_string()).collect();
    let rectangle = "A2 rectangle target length 10 mm target width 5 mm at 50/30/0";
    assert_eq!(targets, ["A1 point at 10/10/0", rectangle, "A3 circle target diameter 8 mm at 90/50/0"]);
}

#[test]
fn ac10_many_datums_on_one_large_feature() {
    let mut text = file("dat/abc_drf.stp");
    let faces: Vec<String> = (1000..2000).map(|n| format!("#{n}")).collect();
    let mut more: String = faces.iter().map(|f| format!("{f}=ADVANCED_FACE('',(),#3,.T.);\n")).collect();
    more += &format!("#700=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#40,#20,({}));\n", faces.join(","));
    for n in 3000..3100 {
        more += &format!("#{n}=DATUM('','',#21,.F.,'A');\n#{}=SHAPE_ASPECT_RELATIONSHIP('','',#40,#{n});\n", n + 1000);
    }
    text = with(&text, &[("#90=", &(more + "#90="))]);
    let digest = Digest::from_bytes([0; 32]);
    let small = PmiOptions { max_alloc_bytes: 1 << 20, ..PmiOptions::default() };
    let e = map_as(text.as_bytes(), digest, &small).unwrap_err();
    assert_eq!(e, PmiError::LimitExceeded { bound: PmiBound::Alloc, value: 1 << 20 });
    assert_eq!(map_as(text.as_bytes(), digest, &PmiOptions::default()).unwrap().datums.len(), 103);
    // One box with long type names in many systems, which are refused for it.
    let long: String = (0..100).map(|n| format!("X{n}_{}()", "A".repeat(4000))).collect();
    let long = format!("#600=(DATUM_REFERENCE_COMPARTMENT(){long});\n");
    let many: String = (2000..2100).map(|n| format!("#{n}=DATUM_SYSTEM('','',#21,.F.,(#600));\n")).collect();
    let text = with(&file("dat/abc_drf.stp"), &[("#90=", &(long + &many + "#90="))]);
    let half = PmiOptions { max_alloc_bytes: 200 << 20, ..PmiOptions::default() };
    assert!(map_as(text.as_bytes(), digest, &half).is_err());
    // One box with many elements in many systems.
    let elements: Vec<String> = (1000..1500).map(|n| format!("#{n}")).collect();
    let mut more: String =
        elements.iter().map(|e| format!("{e}=DATUM_REFERENCE_ELEMENT('','',#21,.F.,#50,$);\n")).collect();
    more +=
        &format!("#600=DATUM_REFERENCE_COMPARTMENT('','',#21,.F.,COMMON_DATUM_LIST(({})),$);\n", elements.join(","));
    more += &(2000..2100).map(|n| format!("#{n}=DATUM_SYSTEM('','',#21,.F.,(#600));\n")).collect::<String>();
    let text = with(&file("dat/abc_drf.stp"), &[("#90=", &(more + "#90="))]);
    assert!(map_as(text.as_bytes(), digest, &small).is_err());
    assert_eq!(map_as(text.as_bytes(), digest, &PmiOptions::default()).unwrap().systems.len(), 101);
}

/// The invariants of the fuzz target, on the fixtures with one to three places changed.
#[test]
fn ac12_changed_files_neither_panic_nor_lose_an_item() {
    let names = ["dat/targets", "dat/common_ab_mmb", "read/datum_targets", "read/datums_dims", "dim/dia_pm"];
    let mut seed = 20_261_222_u64;
    let mut next = |below: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        usize::try_from(seed >> 33).unwrap() % below
    };
    let mut mapped = 0;
    for round in 0..4000 {
        let text = file(&format!("{}.stp", names[round % names.len()]));
        let (head, data) = text.split_at(text.find("DATA;").unwrap());
        let mut tokens: Vec<&str> = data.split_inclusive([',', '(', ')', ';']).collect();
        for _ in 0..=next(3) {
            let (at, from) = (next(tokens.len()), next(tokens.len()));
            // The file stays readable: the same delimiter, and no entity number goes.
            let same = tokens[at].chars().last() == tokens[from].chars().last();
            if same && !tokens[at].contains('=') && !tokens[from].contains('=') {
                tokens[at] = tokens[from];
            }
        }
        let changed = head.to_string() + &tokens.concat();
        let Ok(p21) = fid_io_step::parse(changed.as_bytes()) else { continue };
        let Ok(header) = resolve_header(&p21, &HeaderOptions::default()) else { continue };
        let Ok(graph) = read_pmi(&p21, &header) else { continue };
        let digest = Digest::from_bytes([1; 32]);
        let (dims, dats) = (map_dimensions(&graph, &digest).unwrap(), map_datums(&graph, &digest).unwrap());
        let mut found: Vec<u64> = dims.characteristics.iter().map(|d| d.entity).collect();
        found.extend(dims.basics.iter().chain(&dims.untoleranced).map(|d| d.entity));
        found.extend(dims.unsupported.iter().map(|d| d.entity));
        found.extend(dats.unsupported.iter().map(|u| u.entity));
        for d in &dats.datums {
            found.push(d.entity);
            found.extend(d.features.iter().map(|f| f.entity).chain(d.targets.iter().map(|t| t.entity)));
        }
        for s in &dats.systems {
            found.push(s.entity);
            found.extend(s.boxes.iter().flat_map(|b| b.members.iter().map(|m| m.entity).chain([b.entity])));
        }
        for i in graph.items.values() {
            let modifier = i.types.iter().any(|t| t.as_str() == "DATUM_REFERENCE_MODIFIER_WITH_VALUE");
            let kinds = [
                PmiKind::Dimension,
                PmiKind::Datum,
                PmiKind::DatumFeature,
                PmiKind::DatumTarget,
                PmiKind::DatumSystem,
                PmiKind::DatumReference,
            ];
            assert!(modifier || !kinds.contains(&i.kind) || found.contains(&i.entity), "#{} of\n{changed}", i.entity);
        }
        mapped += 1;
    }
    assert!(mapped > 1000, "{mapped}");
}

fn lines(o: &DatMapOut) -> Vec<String> {
    let said = |d: &[fid_io_pmi::dat::DatumDoubt]| d.iter().map(|d| format!(" ?{}", d.as_str())).collect::<String>();
    let mut out = Vec::new();
    for d in &o.datums {
        let own = if d.faces.is_empty() { String::new() } else { format!(" itself:{:?}", d.faces) };
        out.push(format!("#{} datum {}{own}{}", d.entity, features(d).trim_end(), said(&d.doubts)));
        out.extend(d.targets.iter().map(|t| format!("#{} target {}{}", t.entity, target(t), said(&t.doubts))));
    }
    out.extend(o.systems.iter().zip(systems(o)).map(|(s, t)| format!("#{} system {t}{}", s.entity, said(&s.doubts))));
    let kind = |k: PmiKind| k.as_str();
    out.extend(o.unsupported.iter().map(|u| format!("#{} {} unsupported {}", u.entity, kind(u.kind), u.cause)));
    out
}

#[test]
#[ignore = "needs the AP242 files of NIST in the folder FID_NIST_PMI (fixtures/io/cad/pmi/nist/README.md)"]
fn ac11_the_files_of_nist() {
    let folder = std::env::var("FID_NIST_PMI").unwrap();
    let mut names: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().path()).collect();
    names.retain(|p| p.file_name().unwrap().to_string_lossy().contains("_ap242-"));
    names.sort();
    assert_eq!(names.len(), 17);
    let mut got = String::from(
        "# Datums, targets and datum systems that this program reads from the files of NIST (README.md).\n",
    );
    for path in names {
        let bytes = std::fs::read(&path).unwrap();
        let digest = Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        let mut budget = Budget::new(Principal::Script, &LimitRequest::default()).unwrap();
        let p21 = parse_with(&bytes, &mut budget, &ParseOptions::default()).unwrap();
        let header = resolve_header(&p21, &HeaderOptions::default()).unwrap();
        let o = map_datums(&read_pmi(&p21, &header).unwrap(), &digest).unwrap();
        got += &format!("== {} {}\n", path.file_name().unwrap().to_string_lossy(), digest.as_str());
        got.extend(lines(&o).into_iter().map(|l| l + "\n"));
    }
    if let Ok(out) = std::env::var("FID_NIST_PMI_OUT") {
        std::fs::write(out, &got).unwrap();
    }
    assert!(got == file("nist/expected-datums.txt"), "other datums than expected; FID_NIST_PMI_OUT=<file> writes them");
}

#[test]
fn ac8_an_attribute_too_many_or_too_few_is_no_datum_system() {
    let abc = file("dat/abc_drf.stp");
    assert_eq!(refused(&map(&abc)), []);
    let why = |from: &str, to: &str| -> Vec<(u64, &'static str, u64)> {
        let o = map(&with(&abc, &[(from, to)]));
        assert!(o.systems.is_empty(), "{to}");
        refused(&o).into_iter().map(|(n, cause, because, _)| (n, cause, because)).collect()
    };
    let has = |got: &[(u64, &'static str, u64)], n: u64, because: u64| {
        assert!(got.contains(&(n, "attribute_count", because)), "{got:?}");
    };
    // The modifier that no attribute has room for would be lost.
    let more = why("'',#21,.F.,#51,$)", "'',#21,.F.,#51,(.MAXIMUM_MATERIAL_REQUIREMENT.),(.FREE_STATE.))");
    has(&more, 90, 81);
    let start = abc.find("DATUM_SYSTEM(").unwrap();
    let whole = &abc[start..start + abc[start..].find(';').unwrap()];
    assert_eq!(whole, "DATUM_SYSTEM('','',#21,.F.,(#80,#81,#82))");
    has(&why(whole, "DATUM_SYSTEM('','',#21,.F.,(#80,#81),(#82))"), 90, 90);
    has(&why(whole, "DATUM_SYSTEM('',#21,.F.,(#80,#81,#82))"), 90, 90);
    has(&why(whole, "(DATUM_SYSTEM((#80,#81),(#82))SHAPE_ASPECT('','',#21,.F.))"), 90, 90);
    has(&why(whole, "(DATUM_SYSTEM((#80,#81,#82))SHAPE_ASPECT('','',#21,.F.,$))"), 90, 90);
    // Written with the same attributes as a complex instance, it is the same system.
    let complex = with(&abc, &[(whole, "(DATUM_SYSTEM((#80,#81,#82))SHAPE_ASPECT('','',#21,.F.))")]);
    assert_eq!(systems(&map(&complex)), systems(&map(&abc)));
    has(&why("#51=DATUM('','',#21,.F.,'B')", "#51=DATUM('','',#21,.F.,'B','C')"), 51, 51);
}

#[test]
fn ac13_shared_faces_products_and_projected_lengths() {
    let abc = file("dat/abc_drf.stp");
    let of = |changes: &[(&str, &str)]| {
        let o = map(&with(&abc, changes));
        (o.datums.iter().map(|d| doubts(&d.doubts)).collect::<Vec<_>>(), doubts(&o.systems[0].doubts))
    };
    assert_eq!(of(&[]), (vec![vec![]; 3], vec![]));
    let shared = vec!["face_of_two_datums"];
    assert_eq!(of(&[("#41,#20,#31)", "#41,#20,(#30,#31))")]), (vec![shared.clone(), shared, vec![]], vec![]));
    let other = "#22=PRODUCT_DEFINITION_SHAPE('','',#24);\n#23=PRODUCT_DEFINITION('','',$,$);\n#24=PRODUCT_DEFINITION('','',$,$);\n#40=DATUM_FEATURE(";
    let abc = with(&abc, &[("#21=PRODUCT_DEFINITION_SHAPE('','',$)", "#21=PRODUCT_DEFINITION_SHAPE('','',#23)")]);
    let of = |changes: &[(&str, &str)]| {
        let o = map(&with(&abc, changes));
        (o.datums.iter().map(|d| doubts(&d.doubts)).collect::<Vec<_>>(), doubts(&o.systems[0].doubts))
    };
    let feature = [("#40=DATUM_FEATURE(", other), ("#41=DATUM_FEATURE('','',#21", "#41=DATUM_FEATURE('','',#22")];
    assert_eq!(of(&feature), (vec![vec![], vec!["other_product"], vec![]], vec![]));
    let system = [("#40=DATUM_FEATURE(", other), ("#90=DATUM_SYSTEM('','',#21", "#90=DATUM_SYSTEM('','',#22")];
    assert_eq!(of(&system), (vec![vec![]; 3], vec!["other_product"]));
    let length = |v: &str| {
        let projected = format!("#95=DATUM_REFERENCE_MODIFIER_WITH_VALUE(.PROJECTED.,#96);\n#96=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE({v}),#10);\n#90=");
        of(&[(".F.,#51,$)", ".F.,#51,(#95))"), ("#90=", &projected)]).1
    };
    assert_eq!(
        (length("12.5"), length("-12.5"), length("0.")),
        (vec![], vec!["size_not_positive"], vec!["size_not_positive"])
    );
    let shop = "#10=(CONVERSION_BASED_UNIT('SHOP UNIT',#14)LENGTH_UNIT()NAMED_UNIT(#15));\n\
                #13=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n#14=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.),#13);\n\
                #15=DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.);";
    let more = "#95=DATUM_REFERENCE_MODIFIER_WITH_VALUE(.PROJECTED.,#96);\n#96=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(5.),#10);\n#90=";
    let unit = [
        ("#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));", shop),
        (".F.,#51,$)", ".F.,#51,(#95))"),
        ("#90=", more),
    ];
    assert_eq!(of(&unit).1, ["unit_by_factor"]);
}

#[test]
fn a_label_in_a_callout_is_compared() {
    let made = |on: u64, label: &str| {
        let more = format!(
            "#150=PROPERTY_DEFINITION('pmi validation property','',#{on});\n\
             #151=PROPERTY_DEFINITION_REPRESENTATION(#150,#152);\n#152=REPRESENTATION('',(#153),#12);\n\
             #153=DESCRIPTIVE_REPRESENTATION_ITEM('equivalent unicode string','DTM\\\\w{label}');\n#50="
        );
        map(&with(&file("dat/abc_drf.stp"), &[("#50=", &more)]))
    };
    for on in [40, 50] {
        let o = made(on, "A");
        assert!(o.datums.iter().all(|d| d.doubts.is_empty() && d.remarks.is_empty()) && o.callouts == [150]);
        let o = made(on, "B");
        assert_eq!(
            (doubts(&o.datums[0].doubts), o.datums[0].remarks[0].what),
            (vec!["differs_from_callout"], "callout")
        );
        assert!(o.callouts.is_empty() && o.datums[1].doubts.is_empty());
    }
}
