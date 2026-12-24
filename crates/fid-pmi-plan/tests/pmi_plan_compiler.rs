#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_io_pmi::context::Dialect;
use fid_io_reg::{LimitRequest, Limits, Principal};
use fid_pmi_plan::{
    compile_and_export, exact_lexeme_to_xs_decimal, lookup_zone_form, CompileOptions, DimKind, DimTolerance,
    GeomTolKind, InspectionStepKind, MaterialCondition, ZoneShape,
};
use fid_program::StepKind;
use fid_qif::norm::{compare, Equality};
use std::path::PathBuf;

fn pmi_read_fixture(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/pmi/read").join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("read fixture {}: {e}", p.display()))
}

#[test]
fn real_repo_ap242_fixtures_compile_to_valid_qif3_and_fid_program() {
    let opts = CompileOptions::default();

    // 1. flatness_semantic.stp: single flatness 0.05 mm on face #30.
    let flat_bytes = pmi_read_fixture("flatness_semantic.stp");
    let flat = compile_and_export(&flat_bytes, &opts).expect("compile flatness_semantic.stp");
    assert_eq!(flat.plan.geometric_characteristics.len(), 1);
    assert_eq!(flat.plan.dimensional_characteristics.len(), 0);
    assert_eq!(flat.plan.unsupported.len(), 0);
    let g0 = &flat.plan.geometric_characteristics[0];
    assert_eq!(g0.kind, GeomTolKind::Flatness);
    assert_eq!(g0.tolerance_value.lexeme, "0.05");
    assert_eq!(g0.tolerance_value.xml_decimal, "0.05");
    assert_eq!(g0.tolerance_value.unit_str(), "mm");
    assert_eq!(g0.face_entities, vec![30]);
    let flat_xml = String::from_utf8(flat.qif3.xml_bytes.clone()).unwrap();
    assert!(flat_xml.contains("<FlatnessCharacteristicDefinition"));
    assert!(flat_xml.contains("<ToleranceValue linearUnit=\"mm\">0.05</ToleranceValue>"));
    assert!(flat_xml.contains("<OrderedPlanRoot>"));
    assert!(flat_xml.contains("<MeasureEvaluateSpecified>"));

    // 2. datums_dims.stp: rich datums, DRF, position+MMC+cylindrical zone, profile, diameter +/-,
    // basic linear distance, incompatible-unit angularity #137 (0.5 rad rejected instead of 0.5 mm!),
    // unresolved-unit straightness #163 & roundness #166, graphic-only, unsupported & unresolved.
    let rich_bytes = pmi_read_fixture("datums_dims.stp");
    let rich = compile_and_export(&rich_bytes, &opts).expect("compile datums_dims.stp");
    assert!(rich.plan.datums.iter().any(|d| d.label == "A" && d.face_entities == vec![31]));
    assert!(rich.plan.drfs.iter().any(|r| r.display_label == "A"));
    let pos = rich.plan.geometric_characteristics.iter().find(|g| g.entity == 109).expect("position #109 compiled");
    assert_eq!(pos.kind, GeomTolKind::Position);
    assert_eq!(pos.tolerance_value.lexeme, "0.1");
    assert_eq!(pos.material_condition, MaterialCondition::Maximum);
    assert_eq!(pos.zone_shape, ZoneShape::Diametrical);
    assert_eq!(pos.drf_label.as_deref(), Some("A"));

    // B4 verification on repo fixture: #137 ANGULARITY_TOLERANCE with 0.5 rad MUST fail closed
    // (`incompatible_unit_kind`) instead of emitting `<ToleranceValue>0.5</ToleranceValue>` as 0.5 mm!
    assert!(
        rich.plan.unsupported.iter().any(|u| u.entity == 137 && u.cause == "incompatible_unit_kind"),
        "expected #137 angularity incompatible_unit_kind, got: {:?}",
        rich.plan.unsupported
    );
    assert!(!rich.plan.geometric_characteristics.iter().any(|g| g.entity == 137));
    assert!(rich.plan.unsupported.iter().any(|u| u.entity == 163 && u.cause == "unresolved_unit"));
    assert!(rich.plan.unsupported.iter().any(|u| u.entity == 166 && u.cause == "unresolved_unit"));

    let dia = rich.plan.dimensional_characteristics.iter().find(|d| d.entity == 120).expect("diameter #120 compiled");
    assert_eq!(dia.kind, DimKind::Diameter);
    assert_eq!(dia.nominal.as_ref().map(|n| n.lexeme.as_str()), Some("12.5"));
    assert!(matches!(
        &dia.tolerance,
        DimTolerance::PlusMinus { lower, upper } if lower.lexeme == "-0.1" && upper.lexeme == "0.15"
    ));
    assert!(rich.plan.basic_dimensions.iter().any(|b| b.entity == 130 && b.nominal.lexeme == "40"));
    assert!(!rich.plan.dimensional_characteristics.iter().any(|d| d.entity == 130));
    assert!(!rich.plan.graphic_only_entities.is_empty());
    assert_eq!(compare(&rich.qif3.xml_bytes, &rich.qif3.normalised_xml_bytes).unwrap(), Equality::Equal);

    // 3. Remaining 4 repo fixtures compile cleanly to XSD-valid QIF 3.0 + fid-program.
    for name in ["graphic_only.stp", "unknown_complex.stp", "dangling_aspect.stp", "aspect_association.stp"] {
        let bytes = pmi_read_fixture(name);
        let bundle = compile_and_export(&bytes, &opts).unwrap_or_else(|e| panic!("compile {name}: {e}"));
        assert_eq!(compare(&bundle.qif3.xml_bytes, &bundle.qif3.normalised_xml_bytes).unwrap(), Equality::Equal);
    }
}

const HOUSING_AP242: &str = "\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('Mechanical housing with full 3-2-1 DRF, common datum A-B(M)|C, datum modifiers, GD&T, fit H7, basic dim'),'2;1');
FILE_NAME('housing.stp','2026-12-24T00:00:00',('Antigravity'),('Metrology Maven'),'test','ASME Y14.5-2018 CAD','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('origin',(0.,0.,0.));
#2=DIRECTION('z',(0.,0.,1.));
#3=DIRECTION('x',(1.,0.,0.));
#4=AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5=PLANE('datum_a_plane',#4);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#13=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#10,'distance_accuracy_value','test');
#14=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#13))GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11,#12))REPRESENTATION_CONTEXT('ctx','test'));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('housing',(#4),#14);
#30=ADVANCED_FACE('datum_A_face',(),#5,.T.);
#31=ADVANCED_FACE('datum_B_bore',(),#5,.F.);
#32=ADVANCED_FACE('datum_C_slot',(),#5,.T.);
#33=ADVANCED_FACE('mounting_hole',(),#5,.F.);
#34=ADVANCED_FACE('freeform_boss',(),#5,.T.);
#40=PRODUCT_DEFINITION_SHAPE('housing_shape','',$);
#100=DATUM_FEATURE('A','',#40,.T.);
#101=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#100,#20,#30);
#102=DATUM('A','',#40,.F.,'A');
#103=SHAPE_ASPECT_RELATIONSHIP('','',#100,#102);
#104=DATUM_FEATURE('B','',#40,.T.);
#105=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#104,#20,#31);
#106=DATUM('B','',#40,.F.,'B');
#107=SHAPE_ASPECT_RELATIONSHIP('','',#104,#106);
#108=DATUM_FEATURE('C','',#40,.T.);
#109=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#108,#20,#32);
#110=DATUM('C','',#40,.F.,'C');
#111=SHAPE_ASPECT_RELATIONSHIP('','',#108,#110);
#112=DATUM_TARGET('A1','',#40,.T.,'1');
#113=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#112,#20,#30);
#114=SHAPE_ASPECT_RELATIONSHIP('','',#112,#102);
#120=DATUM_REFERENCE_COMPARTMENT('','',#40,.F.,#102,$);
#121=DATUM_REFERENCE_COMPARTMENT('','',#40,.F.,#106,(.TRANSLATION.,.CONTACTING_FEATURE.));
#122=DATUM_REFERENCE_COMPARTMENT('','',#40,.F.,#110,(.MAJOR_DIAMETER.,.ANY_CROSS_SECTION.));
#123=DATUM_SYSTEM('DRF_ABC','',#40,.F.,(#120,#121,#122));
#124=DATUM_REFERENCE_ELEMENT('','',#40,.F.,#102,$);
#125=DATUM_REFERENCE_ELEMENT('','',#40,.F.,#106,$);
#126=DATUM_REFERENCE_COMPARTMENT('','',#40,.F.,(#124,#125),(.MAXIMUM_MATERIAL_BOUNDARY.));
#127=DATUM_SYSTEM('DRF_AB_C','',#40,.F.,(#126,#122));
#130=DATUM_SYSTEM('DRF_A','',#40,.F.,(#120));
#140=SHAPE_ASPECT('mounting_hole','',#40,.T.);
#141=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#140,#20,#33);
#142=SHAPE_ASPECT('boss','',#40,.T.);
#143=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#142,#20,#34);
#150=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.0250),#10);
#151=FLATNESS_TOLERANCE('flat_A','',#150,#100);
#152=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(5.E-02),#10);
#153=(GEOMETRIC_TOLERANCE('perp_B','',#152,#104)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#130))GEOMETRIC_TOLERANCE_WITH_MODIFIERS((.TANGENT_PLANE.))PERPENDICULARITY_TOLERANCE());
#154=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.10),#10);
#155=(GEOMETRIC_TOLERANCE('pos_hole','',#154,#140)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#123))GEOMETRIC_TOLERANCE_WITH_MODIFIERS((.MAXIMUM_MATERIAL_REQUIREMENT.,.FREE_STATE.))POSITION_TOLERANCE());
#156=TOLERANCE_ZONE_FORM('cylindrical');
#157=TOLERANCE_ZONE('','',#40,.F.,(#155),#156);
#158=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.25),#10);
#159=(GEOMETRIC_TOLERANCE('prof_boss','',#158,#142)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#127))SURFACE_PROFILE_TOLERANCE());
#160=DIMENSIONAL_SIZE(#140,'diameter');
#161=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(20.00),#10)REPRESENTATION_ITEM('nominal value'));
#162=SHAPE_DIMENSION_REPRESENTATION('',(#161),#14);
#163=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#160,#162);
#164=LIMITS_AND_FITS('H','7','','');
#165=PLUS_MINUS_TOLERANCE(#164,#160);
#170=DIMENSIONAL_LOCATION('distance','',#100,#142);
#171=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(50.000),#10)REPRESENTATION_ITEM('nominal value'));
#172=SHAPE_DIMENSION_REPRESENTATION('',(#171),#14);
#173=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#170,#172);
#174=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(-0.20),#10);
#175=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.20),#10);
#176=TOLERANCE_VALUE(#174,#175);
#177=PLUS_MINUS_TOLERANCE(#176,#170);
#180=DIMENSIONAL_LOCATION('distance','',#104,#140);
#181=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(25.000),#10)REPRESENTATION_ITEM('nominal value'));
#182=SHAPE_DIMENSION_REPRESENTATION('',(#181),#14);
#183=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#180,#182);
ENDSEC;
END-ISO-10303-21;
";

#[test]
fn housing_compiles_321_compound_drf_modifiers_topological_plan_qif3_and_d0_determinism() {
    let opts = CompileOptions::default();
    let run1 = compile_and_export(HOUSING_AP242.as_bytes(), &opts).expect("compile housing run 1");
    let run2 = compile_and_export(HOUSING_AP242.as_bytes(), &opts).expect("compile housing run 2");

    assert_eq!(run1.plan.canonical_plan_digest().unwrap(), run2.plan.canonical_plan_digest().unwrap());
    assert_eq!(run1.plan.document_qpid, run2.plan.document_qpid);
    assert_eq!(run1.qif3.xml_bytes, run2.qif3.xml_bytes);
    assert_eq!(run1.qif3.canonical_json_bytes, run2.qif3.canonical_json_bytes);
    assert_eq!(run1.qif3.normalised_xml_bytes, run2.qif3.normalised_xml_bytes);
    assert_eq!(run1.program.canonical_bytes, run2.program.canonical_bytes);
    assert_eq!(run1.program.digest, run2.program.digest);

    let p = &run1.plan;
    assert_eq!(p.unsupported.len(), 0, "unexpected unsupported: {:?}", p.unsupported);
    assert_eq!(p.datums.len(), 3);
    assert_eq!(p.datum_targets.len(), 1);
    assert_eq!(p.drfs.len(), 3);

    let drf_abc = p.drfs.iter().find(|r| r.entity == 123).expect("DRF A|B|C");
    assert_eq!(drf_abc.display_label, "A|B|C");
    assert_eq!(drf_abc.compartments.len(), 3);
    assert_eq!(drf_abc.compartments[0].qif_precedence_enum(), Some("PRIMARY"));
    assert_eq!(drf_abc.compartments[1].qif_precedence_enum(), Some("SECONDARY"));
    assert_eq!(drf_abc.compartments[2].qif_precedence_enum(), Some("TERTIARY"));

    let drf_ab_c = p.drfs.iter().find(|r| r.entity == 127).expect("DRF A-B(M)|C");
    assert_eq!(drf_ab_c.display_label, "A(M)-B(M)|C");
    assert!(drf_ab_c.compartments[0].is_compound());
    assert_eq!(drf_ab_c.compartments[0].entries[0].material_condition, MaterialCondition::Maximum);

    // Non-material datum modifiers emitted losslessly in QIF 3.0 XML AND fid-program JSON!
    let xml_str = String::from_utf8(run1.qif3.xml_bytes.clone()).unwrap();
    assert!(xml_str
        .contains("<DatumTranslation><DatumTranslationAllowed>true</DatumTranslationAllowed></DatumTranslation>"));
    assert!(xml_str.contains("<ContactingFeature>true</ContactingFeature>"));
    assert!(xml_str.contains("<DiameterModifier>MD</DiameterModifier>"));
    assert!(xml_str.contains("<SectionModifier>ACS</SectionModifier>"));
    assert!(xml_str.contains("<TangentPlane>true</TangentPlane>"));
    assert!(xml_str.contains("<CompoundDatum n=\"2\">"));
    assert!(xml_str.contains(
        "<LimitsAndFitsSpecification zoneVariance=\"HOLE\"><FormVariance>H</FormVariance><Grade>7</Grade></LimitsAndFitsSpecification>"
    ));
    assert!(xml_str.contains("<FreeState>true</FreeState>"));
    assert!(xml_str.contains("<OrderedPlanRoot><Steps n=\"6\">"));

    let prog_str = String::from_utf8(run1.program.canonical_bytes.clone()).unwrap();
    assert!(prog_str.contains("\"translation\""));
    assert!(prog_str.contains("\"contacting_feature\""));
    assert!(prog_str.contains("\"major_diameter\""));
    assert!(prog_str.contains("\"free_state\""));
    assert!(prog_str.contains("\"tangent_plane\""));

    // Topological ordering + D-031 non-adoption checks.
    for step in &p.steps {
        for &dep in &step.depends_on_steps {
            assert!(dep < step.sequence);
        }
    }
    let last_datum =
        p.steps.iter().filter(|s| s.kind == InspectionStepKind::DefineDatum).map(|s| s.sequence).max().unwrap();
    let first_drf =
        p.steps.iter().filter(|s| s.kind == InspectionStepKind::BuildDrf).map(|s| s.sequence).min().unwrap();
    let last_drf = p.steps.iter().filter(|s| s.kind == InspectionStepKind::BuildDrf).map(|s| s.sequence).max().unwrap();
    let first_loc =
        p.steps.iter().filter(|s| s.kind == InspectionStepKind::EvaluateLocation).map(|s| s.sequence).min().unwrap();
    assert!(last_datum < first_drf && last_drf < first_loc);

    let prop = p.proposed_context.as_ref().expect("ASME Y14.5-2018 proposed context");
    assert_eq!(prop.dialect, Dialect::AsmeY145);
    assert_eq!(prop.edition.as_deref(), Some("2018"));
    assert_eq!(prop.status(), "proposed");
    for step in &run1.program.program.main {
        if let StepKind::Invoke { command, .. } = &step.kind {
            assert_ne!(command, "gdt.set_governing_spec", "compiler MUST NOT auto-adopt governing spec (D-031)");
        }
    }
}

#[test]
fn fail_closed_b1_through_b6_defenses_never_silently_drop_or_corrupt() {
    let hostile = "\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('Comprehensive fail-closed test for B1-B6'),'2;1');
FILE_NAME('hostile_b1_b6.stp','2026-12-24T00:00:00',('Antigravity'),('Metrology Maven'),'test','test','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('origin',(0.,0.,0.));
#2=DIRECTION('z',(0.,0.,1.));
#3=DIRECTION('x',(1.,0.,0.));
#4=AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5=PLANE('p',#4);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#13=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#10,'distance_accuracy_value','test');
#14=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#13))GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11,#12))REPRESENTATION_CONTEXT('ctx','test'));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('p',(#4),#14);
#30=ADVANCED_FACE('f',(),#5,.T.);
#40=PRODUCT_DEFINITION_SHAPE('s','',$);
#100=DATUM_FEATURE('A','',#40,.T.);
#101=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#100,#20,#30);
#102=DATUM('A','',#40,.F.,'A');
#103=SHAPE_ASPECT_RELATIONSHIP('','',#100,#102);
#104=DATUM('bad','',#40,.F.,'INVALID LABEL');
#110=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.1),#10);
#111=PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(0.5),#11);
#112=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.0),#10);
#113=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#999);
#119=DATUM_REFERENCE_COMPARTMENT('','',#40,.F.,#102,$);
#120=DATUM_REFERENCE_COMPARTMENT('','',#40,.F.,#102,(.UNKNOWN_FUTURE_MODIFIER.));
#121=DATUM_SYSTEM('bad_drf_mod','',#40,.F.,(#120));
#122=DATUM_REFERENCE_MODIFIER_WITH_VALUE(.PROJECTED.,#112);
#123=DATUM_REFERENCE_COMPARTMENT('','',#40,.F.,#102,(#122));
#124=DATUM_SYSTEM('bad_drf_valued','',#40,.F.,(#123));
#125=DATUM_SYSTEM('good_drf','',#40,.F.,(#119));
#126=DATUM_SYSTEM('too_many','',#40,.F.,(#119,#119,#119,#119,#119,#119));
#127=DATUM_REFERENCE_ELEMENT('cyc','',#40,.F.,#127,$);
#128=DATUM_SYSTEM('cyclic_drf','',#40,.F.,(#127));
#129=(DATUM_SYSTEM('unsup_complex','',#40,.F.,(#119))UNKNOWN_DRF_SUBTYPE());
#131=(GEOMETRIC_TOLERANCE('pos_bad_drf','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#121))POSITION_TOLERANCE());
#132=(GEOMETRIC_TOLERANCE('pos_dangling_drf','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#998))POSITION_TOLERANCE());
#133=(GEOMETRIC_TOLERANCE('pos_empty_drf','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE(())POSITION_TOLERANCE());
#134=(GEOMETRIC_TOLERANCE('pos_multi_drf','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#125,#121))POSITION_TOLERANCE());
#135=(GEOMETRIC_TOLERANCE('pos_unsup_complex_drf','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#129))POSITION_TOLERANCE());
#136=(FLATNESS_TOLERANCE()GEOMETRIC_TOLERANCE('per_unit','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DEFINED_UNIT(#112));
#137=(GEOMETRIC_TOLERANCE('unemittable_mod','',#110,#100)GEOMETRIC_TOLERANCE_WITH_MODIFIERS((.UNEQUALLY_DISPOSED.))SURFACE_PROFILE_TOLERANCE());
#138=(GEOMETRIC_TOLERANCE('inapplicable_mod','',#110,#100)GEOMETRIC_TOLERANCE_WITH_MODIFIERS((.NOT_CONVEX.))POSITION_TOLERANCE());
#139=(GEOMETRIC_TOLERANCE('contradictory_mc','',#110,#100)GEOMETRIC_TOLERANCE_WITH_MODIFIERS((.MAXIMUM_MATERIAL_REQUIREMENT.,.LEAST_MATERIAL_REQUIREMENT.))POSITION_TOLERANCE());
#140=(GEOMETRIC_TOLERANCE('angle_on_geom','',#111,#100)ANGULARITY_TOLERANCE());
#141=DIMENSIONAL_SIZE(#100,'mystery_unknown_kind');
#142=DIMENSIONAL_SIZE(#100,'length');
#143=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(20.0),#10)REPRESENTATION_ITEM('nominal value'));
#144=SHAPE_DIMENSION_REPRESENTATION('',(#143),#14);
#145=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#142,#144);
#146=LIMITS_AND_FITS('H','7','','');
#147=PLUS_MINUS_TOLERANCE(#146,#142);
#150=DIMENSIONAL_SIZE(#100,'diameter');
#151=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#150,#144);
#152=TOLERANCE_VALUE(#113,#110);
#153=PLUS_MINUS_TOLERANCE(#152,#150);
#155=DIMENSIONAL_LOCATION('angle','',#100,#100);
#156=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#155,#144);
#160=TOLERANCE_ZONE_FORM('non-spherical');
#164=(GEOMETRIC_TOLERANCE('pos_bad_zone_form','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#125))POSITION_TOLERANCE());
#161=TOLERANCE_ZONE('','',#40,.F.,(#164),#160);
#162=TOLERANCE_ZONE_FORM('cylindrical');
#165=(GEOMETRIC_TOLERANCE('pos_bad_proj_zone','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#125))POSITION_TOLERANCE());
#163=(PROJECTED_ZONE_DEFINITION()TOLERANCE_ZONE('','',#40,.F.,(#165),#162));
ENDSEC;
END-ISO-10303-21;
";

    let out = compile_and_export(hostile.as_bytes(), &CompileOptions::default()).expect("compile fail-closed file");
    // Only #125 (good_drf) succeeds; ZERO tolerances and ZERO dimensions succeed, and #150 NEVER demotes to Basic!
    assert_eq!(out.plan.drfs.len(), 1);
    assert_eq!(out.plan.drfs[0].entity, 125);
    assert_eq!(out.plan.characteristic_count(), 0);
    assert_eq!(out.plan.basic_dimensions.len(), 0, "failed PLUS_MINUS_TOLERANCE MUST NOT demote #150 to Basic");

    let has_unsup = |ent: u64, cause: &str| out.plan.unsupported.iter().any(|u| u.entity == ent && u.cause == cause);
    assert!(has_unsup(104, "invalid_datum_label"));
    assert!(has_unsup(121, "unsupported_datum_modifier"));
    assert!(has_unsup(124, "unsupported_valued_modifier"));
    assert!(has_unsup(126, "too_many_compartments"));
    assert!(has_unsup(128, "cyclic_datum_reference"));
    // B1 checks:
    assert!(has_unsup(131, "drf_unsupported"));
    assert!(has_unsup(132, "unresolved_drf"));
    assert!(has_unsup(133, "missing_drf_ref"));
    assert!(has_unsup(134, "multiple_drf_refs"));
    assert!(has_unsup(135, "drf_unsupported"));
    // B2 check:
    assert!(has_unsup(136, "unsupported_per_unit_refinement"));
    // B3 checks:
    assert!(has_unsup(137, "unsupported_tolerance_modifier_for_kind"));
    assert!(has_unsup(138, "unsupported_tolerance_modifier_for_kind"));
    assert!(has_unsup(139, "contradictory_material_condition"));
    // B4 checks:
    assert!(has_unsup(140, "incompatible_unit_kind"));
    assert!(has_unsup(141, "unsupported_dimension_kind"));
    assert!(has_unsup(142, "unsupported_limits_and_fits_kind"));
    assert!(has_unsup(150, "unresolved_unit"));
    assert!(has_unsup(155, "incompatible_unit_kind"));
    // B6 checks: unrecognized `"non-spherical"` and complex `PROJECTED_ZONE_DEFINITION` stay in `unsupported`
    // AND fail closed their target tolerances #164/#165!
    assert_eq!(lookup_zone_form("non-spherical"), None);
    assert!(out.plan.unsupported.iter().any(|u| u.entity == 160));
    assert!(out.plan.unsupported.iter().any(|u| u.entity == 161));
    assert!(out.plan.unsupported.iter().any(|u| u.entity == 163));
    assert!(has_unsup(164, "unsupported_tolerance_zone"));
    assert!(has_unsup(165, "unsupported_tolerance_zone"));

    // Lowered byte limit refuses input upfront.
    let tight = Limits::resolve(Principal::Human, &LimitRequest::default().bytes(128)).unwrap();
    let err = compile_and_export(hostile.as_bytes(), &CompileOptions { io_limits: tight, ..CompileOptions::default() })
        .expect_err("oversized STEP input under tight byte limit must fail closed");
    assert_eq!(err.code(), "pmi_plan.step_parse");
}

#[test]
fn large_64bit_step_entity_numbers_above_2_pow_53_do_not_collide() {
    // B5 regression: 9007199254740992 (2^53) vs 9007199254740993 (2^53 + 1) collapse under f64 cast,
    // but stay lossless via CValue::U64 in canonical JSON AND fid-program!
    let make_step = |ent_id: u64| {
        format!(
            "\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('High 64-bit entity ID test'),'2;1');
FILE_NAME('hi64.stp','2026-12-24T00:00:00',('Antigravity'),('Metrology Maven'),'test','test','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF {{ 1 0 10303 442 1 1 4 }}'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('origin',(0.,0.,0.));
#2=DIRECTION('z',(0.,0.,1.));
#3=DIRECTION('x',(1.,0.,0.));
#4=AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5=PLANE('p',#4);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#13=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#10,'distance_accuracy_value','test');
#14=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#13))GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11,#12))REPRESENTATION_CONTEXT('ctx','test'));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('p',(#4),#14);
#30=ADVANCED_FACE('f',(),#5,.T.);
#40=PRODUCT_DEFINITION_SHAPE('s','',$);
#60=SHAPE_ASPECT('top','',#40,.T.);
#61=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#60,#20,#30);
#62=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#10);
#{ent_id}=FLATNESS_TOLERANCE('flat','',#62,#60);
ENDSEC;
END-ISO-10303-21;
"
        )
    };
    let e_a: u64 = 9_007_199_254_740_992;
    let e_b: u64 = 9_007_199_254_740_993;
    let a = compile_and_export(make_step(e_a).as_bytes(), &CompileOptions::default()).unwrap();
    let b = compile_and_export(make_step(e_b).as_bytes(), &CompileOptions::default()).unwrap();

    let json_a = String::from_utf8(a.plan.to_canonical_json().unwrap()).unwrap();
    let json_b = String::from_utf8(b.plan.to_canonical_json().unwrap()).unwrap();
    assert!(json_a.contains("\"9007199254740992\""), "missing exact 64-bit entity in plan JSON: {json_a}");
    assert!(json_b.contains("\"9007199254740993\""), "missing exact 64-bit entity in plan JSON: {json_b}");
    assert_ne!(a.plan.canonical_plan_digest().unwrap(), b.plan.canonical_plan_digest().unwrap());

    let prog_a = String::from_utf8(a.program.canonical_bytes).unwrap();
    let prog_b = String::from_utf8(b.program.canonical_bytes).unwrap();
    assert!(prog_a.contains("\"9007199254740992\""));
    assert!(prog_b.contains("\"9007199254740993\""));
}

#[test]
fn exact_lexeme_to_xs_decimal_preserves_precision_without_f64() {
    assert_eq!(exact_lexeme_to_xs_decimal("0.0500").as_deref(), Some("0.0500"));
    assert_eq!(exact_lexeme_to_xs_decimal("-0.1").as_deref(), Some("-0.1"));
    assert_eq!(exact_lexeme_to_xs_decimal("+0.15").as_deref(), Some("0.15"));
    assert_eq!(exact_lexeme_to_xs_decimal("-0.0").as_deref(), Some("-0.0"));
    assert_eq!(exact_lexeme_to_xs_decimal("-0.0E+5").as_deref(), Some("-0"));
    assert_eq!(exact_lexeme_to_xs_decimal("0.00E+5").as_deref(), Some("0"));
    assert_eq!(exact_lexeme_to_xs_decimal("10.").as_deref(), Some("10"));
    assert_eq!(exact_lexeme_to_xs_decimal(".25").as_deref(), Some("0.25"));
    assert_eq!(exact_lexeme_to_xs_decimal("5.E-01").as_deref(), Some("0.5"));
    assert_eq!(exact_lexeme_to_xs_decimal("1.E-06").as_deref(), Some("0.000001"));
    assert_eq!(exact_lexeme_to_xs_decimal("2.5E+03").as_deref(), Some("2500"));
    assert_eq!(exact_lexeme_to_xs_decimal("12345.6789E-2").as_deref(), Some("123.456789"));
    assert_eq!(exact_lexeme_to_xs_decimal("000.050E+1").as_deref(), Some("0.50"));
    assert!(exact_lexeme_to_xs_decimal("1E64").is_some());
    assert!(exact_lexeme_to_xs_decimal("1E-64").is_some());
    assert_eq!(exact_lexeme_to_xs_decimal("1E65"), None);
    assert_eq!(exact_lexeme_to_xs_decimal("1E-65"), None);
    assert_eq!(exact_lexeme_to_xs_decimal(&"1".repeat(129)), None);
    assert_eq!(exact_lexeme_to_xs_decimal("NaN"), None);
    assert_eq!(exact_lexeme_to_xs_decimal("1e999"), None);
    assert_eq!(exact_lexeme_to_xs_decimal("1.2.3"), None);
    assert_eq!(exact_lexeme_to_xs_decimal(""), None);
}

#[test]
fn all_15_geometric_tolerances_and_5_dimension_kinds_pass_qif3_xsd_and_roundtrip() {
    let step = "\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('Exhaustive 15 GD&T + 5 dimension QIF 3.0 conformance fixture'),'2;1');
FILE_NAME('all_pmi.stp','2026-12-24T00:00:00',('Antigravity'),('Metrology Maven'),'test','ISO 1101:2017','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('origin',(0.,0.,0.));
#2=DIRECTION('z',(0.,0.,1.));
#3=DIRECTION('x',(1.,0.,0.));
#4=AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5=PLANE('p',#4);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#13=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#10,'distance_accuracy_value','test');
#14=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#13))GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11,#12))REPRESENTATION_CONTEXT('ctx','test'));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('p',(#4),#14);
#30=ADVANCED_FACE('f1',(),#5,.T.);
#31=ADVANCED_FACE('f2',(),#5,.T.);
#40=PRODUCT_DEFINITION_SHAPE('s','',$);
#100=DATUM_FEATURE('A','',#40,.T.);
#101=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#100,#20,#30);
#102=DATUM('A','',#40,.F.,'A');
#103=SHAPE_ASPECT_RELATIONSHIP('','',#100,#102);
#104=DATUM_REFERENCE_COMPARTMENT('','',#40,.F.,#102,$);
#105=DATUM_SYSTEM('DRF_A','',#40,.F.,(#104));
#106=SHAPE_ASPECT('f2','',#40,.T.);
#107=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#106,#20,#31);
#110=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#10);
#111=FLATNESS_TOLERANCE('t1','',#110,#100);
#112=STRAIGHTNESS_TOLERANCE('t2','',#110,#106);
#113=ROUNDNESS_TOLERANCE('t3','',#110,#106);
#114=CYLINDRICITY_TOLERANCE('t4','',#110,#106);
#115=(GEOMETRIC_TOLERANCE('t5','',#110,#106)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))SURFACE_PROFILE_TOLERANCE());
#116=(GEOMETRIC_TOLERANCE('t6','',#110,#106)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))LINE_PROFILE_TOLERANCE());
#117=(GEOMETRIC_TOLERANCE('t7','',#110,#106)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))PERPENDICULARITY_TOLERANCE());
#118=(GEOMETRIC_TOLERANCE('t8','',#110,#106)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))PARALLELISM_TOLERANCE());
#119=(GEOMETRIC_TOLERANCE('t9','',#110,#106)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))ANGULARITY_TOLERANCE());
#120=(GEOMETRIC_TOLERANCE('t10','',#110,#106)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))POSITION_TOLERANCE());
#121=(GEOMETRIC_TOLERANCE('t11','',#110,#106)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))CONCENTRICITY_TOLERANCE());
#122=(GEOMETRIC_TOLERANCE('t12','',#110,#106)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))COAXIALITY_TOLERANCE());
#123=(GEOMETRIC_TOLERANCE('t13','',#110,#106)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))SYMMETRY_TOLERANCE());
#124=(GEOMETRIC_TOLERANCE('t14','',#110,#106)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))CIRCULAR_RUNOUT_TOLERANCE());
#125=(GEOMETRIC_TOLERANCE('t15','',#110,#106)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))TOTAL_RUNOUT_TOLERANCE());
#130=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(-0.05),#10);
#131=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#10);
#132=TOLERANCE_VALUE(#130,#131);
#133=PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(-0.01),#11);
#134=PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(0.01),#11);
#135=TOLERANCE_VALUE(#133,#134);
#140=DIMENSIONAL_SIZE(#106,'diameter');
#141=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(16.0),#10)REPRESENTATION_ITEM('nominal value'));
#142=SHAPE_DIMENSION_REPRESENTATION('',(#141),#14);
#143=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#140,#142);
#144=LIMITS_AND_FITS('g','6','','');
#145=PLUS_MINUS_TOLERANCE(#144,#140);
#150=DIMENSIONAL_SIZE(#106,'radius');
#151=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(8.0),#10)REPRESENTATION_ITEM('nominal value'));
#152=SHAPE_DIMENSION_REPRESENTATION('',(#151),#14);
#153=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#150,#152);
#154=PLUS_MINUS_TOLERANCE(#132,#150);
#160=DIMENSIONAL_SIZE(#106,'length');
#161=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(30.0),#10)REPRESENTATION_ITEM('nominal value'));
#162=SHAPE_DIMENSION_REPRESENTATION('',(#161),#14);
#163=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#160,#162);
#164=PLUS_MINUS_TOLERANCE(#132,#160);
#170=DIMENSIONAL_LOCATION('distance','',#100,#106);
#171=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(45.0),#10)REPRESENTATION_ITEM('nominal value'));
#172=SHAPE_DIMENSION_REPRESENTATION('',(#171),#14);
#173=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#170,#172);
#174=PLUS_MINUS_TOLERANCE(#132,#170);
#180=DIMENSIONAL_LOCATION('angle','',#100,#106);
#181=(PLANE_ANGLE_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(1.5708),#11)REPRESENTATION_ITEM('nominal value'));
#182=SHAPE_DIMENSION_REPRESENTATION('',(#181),#14);
#183=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#180,#182);
#184=PLUS_MINUS_TOLERANCE(#135,#180);
ENDSEC;
END-ISO-10303-21;
";

    let bundle = compile_and_export(step.as_bytes(), &CompileOptions::default())
        .expect("all 15 geometric tolerances + 5 dimension kinds must pass QIF 3.0 XSD + JSON round-trip");
    assert_eq!(bundle.plan.unsupported.len(), 0, "unexpected unsupported: {:?}", bundle.plan.unsupported);
    assert_eq!(bundle.plan.geometric_characteristics.len(), 15);
    assert_eq!(bundle.plan.dimensional_characteristics.len(), 5);
    assert_eq!(bundle.plan.characteristic_count(), 20);
    let xml = String::from_utf8(bundle.qif3.xml_bytes).unwrap();
    assert!(xml.contains("<CoaxialityCharacteristicDefinition"), "Coaxiality must emit native QIF 3.0 element");
    assert!(xml.contains("<ConcentricityCharacteristicDefinition"));
    assert!(xml.contains("<MaterialCondition>NONE</MaterialCondition>"), "unauthored MC must stay NONE in QIF 3.0");
    assert!(xml.contains("zoneVariance=\"SHAFT\""));
    assert!(xml.contains("synthesized_section_vector\" value=\"true\""));
    assert!(xml.contains("<OrderedPlanRoot><Steps n=\"20\">"));
    assert_eq!(bundle.plan.steps.len(), 22);
}

#[test]
fn fail_closed_pass2_b1_through_b7_adversarial_regression() {
    // Adversarial fixture specifically testing every Pass-2 blocking defect against OTHERWISE-VALID
    // tolerances, dimensions, and DRFs so nothing is masked by an unrelated error!
    let adv = "\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('Adversarial B-1 through B-7 fail-closed suite'),'2;1');
FILE_NAME('adv_b1_b7.stp','2026-12-24T00:00:00',('Antigravity'),('Metrology Maven'),'test','neutral_cad','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('origin',(0.,0.,0.));
#2=DIRECTION('z',(0.,0.,1.));
#3=DIRECTION('x',(1.,0.,0.));
#4=AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5=PLANE('p',#4);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#13=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#10,'distance_accuracy_value','test');
#14=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#13))GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11,#12))REPRESENTATION_CONTEXT('ctx','test'));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('p',(#4),#14);
#30=ADVANCED_FACE('f1',(),#5,.T.);
#40=PRODUCT_DEFINITION_SHAPE('s','',$);
#100=DATUM_FEATURE('A','',#40,.T.);
#101=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#100,#20,#30);
#102=DATUM('A','',#40,.F.,'A');
#103=SHAPE_ASPECT_RELATIONSHIP('','',#100,#102);
#104=DATUM_REFERENCE_COMPARTMENT('','',#40,.F.,#102,$);
#105=DATUM_SYSTEM('DRF_A','',#40,.F.,(#104));
#110=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.10),#10);
#111=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(-0.05),#10);
#112=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#10);
#113=TOLERANCE_VALUE(#111,#112);
#114=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(20.0),#10)REPRESENTATION_ITEM('nominal value'));
#115=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(20.5),#10)REPRESENTATION_ITEM('upper limit'));
#116=SHAPE_DIMENSION_REPRESENTATION('',(#114),#14);
#117=SHAPE_DIMENSION_REPRESENTATION('',(#114,#115),#14);

/* B-1.1a: unrecognized TOLERANCE_ZONE_FORM('non-spherical') on otherwise-valid position #200 */
#200=(GEOMETRIC_TOLERANCE('pos_nonsph','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))POSITION_TOLERANCE());
#201=TOLERANCE_ZONE_FORM('non-spherical');
#202=TOLERANCE_ZONE('','',#40,.F.,(#200),#201);

/* B-1.1b: complex PROJECTED_ZONE_DEFINITION+TOLERANCE_ZONE on otherwise-valid position #203 */
#203=(GEOMETRIC_TOLERANCE('pos_proj_complex','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))POSITION_TOLERANCE());
#204=TOLERANCE_ZONE_FORM('cylindrical');
#205=(PROJECTED_ZONE_DEFINITION()TOLERANCE_ZONE('','',#40,.F.,(#203),#204));

/* B-1.2: conflicting TOLERANCE_ZONEs ('cylindrical' vs 'spherical') on otherwise-valid position #206 */
#206=(GEOMETRIC_TOLERANCE('pos_conflict','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))POSITION_TOLERANCE());
#207=TOLERANCE_ZONE_FORM('spherical');
#208=TOLERANCE_ZONE('','',#40,.F.,(#206),#204);
#209=TOLERANCE_ZONE('','',#40,.F.,(#206),#207);

/* B-1.3: standalone PROJECTED_ZONE_DEFINITION(#211, ...) modifying pure TOLERANCE_ZONE #211 on #210 */
#210=(GEOMETRIC_TOLERANCE('pos_proj_standalone','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))POSITION_TOLERANCE());
#211=TOLERANCE_ZONE('','',#40,.F.,(#210),#204);
#212=PROJECTED_ZONE_DEFINITION(#211,(#30),#30,#110);

/* B-2: PmiClass::Unsupported complex PLUS_MINUS_TOLERANCE must NOT demote #220 to Basic */
#220=DIMENSIONAL_SIZE(#100,'diameter');
#221=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#220,#116);
#222=(PLUS_MINUS_TOLERANCE(#113,#220)EXTRA_UNSUPPORTED_SUBTYPE());

/* B-3: PmiClass::Unsupported complex LIMITS_AND_FITS must NOT compile #230 */
#230=DIMENSIONAL_SIZE(#100,'diameter');
#231=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#230,#116);
#232=(LIMITS_AND_FITS('H','hole','7','')UNKNOWN_FIT_MODIFIER());
#233=PLUS_MINUS_TOLERANCE(#232,#230);

/* B-4.1: multiple PLUS_MINUS_TOLERANCE attachments on #240 must fail closed */
#240=DIMENSIONAL_SIZE(#100,'diameter');
#241=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#240,#116);
#242=PLUS_MINUS_TOLERANCE(#113,#240);
#243=PLUS_MINUS_TOLERANCE(#113,#240);

/* B-4.2: direct-limit multi-value SHAPE_DIMENSION_REPRESENTATION must NOT demote #250 to Basic */
#250=DIMENSIONAL_SIZE(#100,'diameter');
#251=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#250,#117);

/* B-5: Form tolerance (Flatness) with GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE must fail closed */
#260=(FLATNESS_TOLERANCE()GEOMETRIC_TOLERANCE('flat_with_drf','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105)));

/* B-6: LIMITS_AND_FITS edge cases: missing grade ('h','hole','',''), contradictory ('H','shaft','7',''), non-alpha ('123','','7','') */
#270=DIMENSIONAL_SIZE(#100,'diameter');
#271=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#270,#116);
#272=LIMITS_AND_FITS('h','hole','','');
#273=PLUS_MINUS_TOLERANCE(#272,#270);

#274=DIMENSIONAL_SIZE(#100,'diameter');
#275=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#274,#116);
#276=LIMITS_AND_FITS('H','shaft','7','');
#277=PLUS_MINUS_TOLERANCE(#276,#274);

#278=DIMENSIONAL_SIZE(#100,'diameter');
#279=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#278,#116);
#280=LIMITS_AND_FITS('123','','7','');
#281=PLUS_MINUS_TOLERANCE(#280,#278);

/* Positive control: valid standard 4-slot LIMITS_AND_FITS('H','hole','7','') compiles cleanly! */
#282=DIMENSIONAL_SIZE(#100,'diameter');
#283=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#282,#116);
#284=LIMITS_AND_FITS('H','hole','7','ISO 286');
#285=PLUS_MINUS_TOLERANCE(#284,#282);

/* B-7: Compound DRF with one valid DATUM_REFERENCE_ELEMENT and one empty DATUM_REFERENCE_ELEMENT must fail closed */
#290=DATUM_REFERENCE_ELEMENT('ok','',#40,.F.,#102,$);
#291=DATUM_REFERENCE_ELEMENT('empty','',#40,.F.,(),$);
#292=DATUM_REFERENCE_COMPARTMENT('','',#40,.F.,(#290,#291),$);
#293=DATUM_SYSTEM('DRF_EMPTY_NESTED','',#40,.F.,(#292));
ENDSEC;
END-ISO-10303-21;
";

    let out = compile_and_export(adv.as_bytes(), &CompileOptions::default()).expect("compile adversarial B1-B7");
    // Only the positive control #282 (H7) compiles; ZERO geometric tolerances, ZERO basic dimensions!
    assert_eq!(out.plan.geometric_characteristics.len(), 0, "no invalid geom tol may survive");
    assert_eq!(out.plan.basic_dimensions.len(), 0, "no toleranced/multi-value dim may demote to Basic");
    assert_eq!(out.plan.dimensional_characteristics.len(), 1);
    assert_eq!(out.plan.dimensional_characteristics[0].entity, 282);
    assert!(matches!(
        &out.plan.dimensional_characteristics[0].tolerance,
        DimTolerance::LimitsAndFits { form_variance, zone_variance, grade, .. }
            if form_variance == "H" && zone_variance == "HOLE" && grade == "7"
    ));
    // Neutral file without ISO/ASME dialect hint emits OtherStandardsOrganization=UNSPECIFIED!
    let xml = String::from_utf8(out.qif3.xml_bytes).unwrap();
    assert!(xml.contains("<OtherStandardsOrganization>UNSPECIFIED</OtherStandardsOrganization>"));

    let has_unsup = |ent: u64, cause: &str| out.plan.unsupported.iter().any(|u| u.entity == ent && u.cause == cause);
    // B-1 checks:
    assert!(has_unsup(200, "unsupported_tolerance_zone"), "B-1.1a failed: {:?}", out.plan.unsupported);
    assert!(has_unsup(203, "unsupported_tolerance_zone"), "B-1.1b failed");
    assert!(has_unsup(206, "unsupported_tolerance_zone"), "B-1.2 failed");
    assert!(out.plan.unsupported.iter().any(|u| u.entity == 208), "conflicting zone #208 must stay unsupported");
    assert!(out.plan.unsupported.iter().any(|u| u.entity == 209), "conflicting zone #209 must stay unsupported");
    assert!(has_unsup(210, "unsupported_tolerance_zone"), "B-1.3 standalone PROJECTED_ZONE_DEFINITION failed");
    assert!(out.plan.unsupported.iter().any(|u| u.entity == 211), "modified zone #211 must stay unsupported");
    // B-2 check:
    assert!(has_unsup(220, "unsupported_plus_minus_tolerance"), "B-2 failed");
    // B-3 check:
    assert!(has_unsup(230, "unsupported_tolerance_range"), "B-3 failed");
    // B-4 checks:
    assert!(has_unsup(240, "multiple_plus_minus_tolerances"), "B-4.1 failed");
    assert!(has_unsup(250, "multi_value_dimension_representation"), "B-4.2 failed");
    // B-5 check:
    assert!(has_unsup(260, "drf_not_allowed_on_form_tolerance"), "B-5 failed");
    // B-6 checks:
    assert!(has_unsup(270, "missing_limits_and_fits_grade"), "B-6 missing grade failed");
    assert!(has_unsup(274, "contradictory_limits_and_fits"), "B-6 contradictory zone failed");
    assert!(has_unsup(278, "invalid_limits_and_fits_form"), "B-6 non-alpha form failed");
    // B-7 check:
    assert!(has_unsup(293, "empty_datum_base"), "B-7 empty nested datum element failed");
    assert_eq!(out.plan.drfs.len(), 1);
    assert_eq!(out.plan.drfs[0].entity, 105);
}

#[test]
fn multi_context_mixed_units_emits_qif3_other_units_and_passes_keyref_validation() {
    // P2-1 regression: primary context #14 is mm/radian while secondary measures use um and degree;
    // QIF 3.0 MUST declare um and degree inside <OtherUnits> so LinearUnitKeyref / AngularUnitKeyref pass!
    let step = "\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('Multi-context mixed units mm + um + radian + degree'),'2;1');
FILE_NAME('mixed_units.stp','2026-12-24T00:00:00',('Antigravity'),('Metrology Maven'),'test','ISO 1101:2017','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('origin',(0.,0.,0.));
#2=DIRECTION('z',(0.,0.,1.));
#3=DIRECTION('x',(1.,0.,0.));
#4=AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5=PLANE('p',#4);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#13=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#10,'distance_accuracy_value','test');
#14=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#13))GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11,#12))REPRESENTATION_CONTEXT('ctx_mm','test'));
#15=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MICRO.,.METRE.));
#16=DIMENSIONAL_EXPONENTS(0.,0.,0.,0.,0.,0.,0.);
#17=PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(0.0174532925199433),#11);
#18=(CONVERSION_BASED_UNIT('DEGREE',#17)NAMED_UNIT(#16)PLANE_ANGLE_UNIT());
#19=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#15,#18,#12))REPRESENTATION_CONTEXT('ctx_um_deg','test'));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('p',(#4),#14);
#30=ADVANCED_FACE('f1',(),#5,.T.);
#40=PRODUCT_DEFINITION_SHAPE('s','',$);
#100=SHAPE_ASPECT('top','',#40,.T.);
#101=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#100,#20,#30);
#110=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.05),#10);
#111=FLATNESS_TOLERANCE('flat_mm','',#110,#100);
#112=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(15.0),#15);
#113=STRAIGHTNESS_TOLERANCE('straight_um','',#112,#100);
#120=DIMENSIONAL_LOCATION('angle','',#100,#100);
#121=(PLANE_ANGLE_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(90.0),#18)REPRESENTATION_ITEM('nominal value'));
#122=SHAPE_DIMENSION_REPRESENTATION('',(#121),#19);
#123=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#120,#122);
#124=PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(-0.5),#18);
#125=PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(0.5),#18);
#126=TOLERANCE_VALUE(#124,#125);
#127=PLUS_MINUS_TOLERANCE(#126,#120);
ENDSEC;
END-ISO-10303-21;
";

    let bundle = compile_and_export(step.as_bytes(), &CompileOptions::default())
        .expect("multi-context mm+um and radian+degree must pass QIF 3.0 XSD keyref validation");
    assert_eq!(bundle.plan.unsupported.len(), 0, "unexpected unsupported: {:?}", bundle.plan.unsupported);
    assert_eq!(bundle.plan.geometric_characteristics.len(), 2);
    assert_eq!(bundle.plan.dimensional_characteristics.len(), 1);
    let xml = String::from_utf8(bundle.qif3.xml_bytes).unwrap();
    assert!(
        xml.contains("<OtherUnits n=\"2\"><AngularUnit><UnitName>degree</UnitName></AngularUnit><LinearUnit><UnitName>um</UnitName></LinearUnit></OtherUnits>"),
        "expected OtherUnits with degree + um in XML: {xml}"
    );
    assert!(xml.contains("linearUnit=\"um\">15.0<"));
    assert!(xml.contains("angularUnit=\"degree\">90.0<"));
}

#[test]
fn fail_closed_pass3_p2_2_and_p2_3_defenses() {
    let step = "\
ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('P2-2 and P2-3 adversarial fail-closed regression'),'2;1');
FILE_NAME('p2_2_p2_3.stp','2026-12-24T00:00:00',('Antigravity'),('Metrology Maven'),'test','test','');
FILE_SCHEMA(('AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('origin',(0.,0.,0.));
#2=DIRECTION('z',(0.,0.,1.));
#3=DIRECTION('x',(1.,0.,0.));
#4=AXIS2_PLACEMENT_3D('',#1,#2,#3);
#5=PLANE('p',#4);
#10=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#11=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));
#12=(NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());
#13=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-06),#10,'distance_accuracy_value','test');
#14=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#13))GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11,#12))REPRESENTATION_CONTEXT('ctx','test'));
#20=ADVANCED_BREP_SHAPE_REPRESENTATION('p',(#4),#14);
#30=ADVANCED_FACE('f1',(),#5,.T.);
#40=PRODUCT_DEFINITION_SHAPE('s','',$);
#100=DATUM_FEATURE('A','',#40,.T.);
#101=GEOMETRIC_ITEM_SPECIFIC_USAGE('','',#100,#20,#30);
#102=DATUM('A','',#40,.F.,'A');
#103=SHAPE_ASPECT_RELATIONSHIP('','',#100,#102);
#104=DATUM_REFERENCE_COMPARTMENT('','',#40,.F.,#102,$);
#105=DATUM_SYSTEM('DRF_A','',#40,.F.,(#104));
#110=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(0.10),#10);
#111=TOLERANCE_ZONE_FORM('cylindrical');

/* P2-2a: DIRECTED_TOLERANCE_ZONE leaf subtype targeting otherwise-valid position #300 */
#300=(GEOMETRIC_TOLERANCE('pos_directed','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))POSITION_TOLERANCE());
#301=DIRECTED_TOLERANCE_ZONE('','',#40,.F.,(#300),#111,#2);

/* P2-2b: truncated 5-param TOLERANCE_ZONE (missing form) targeting otherwise-valid position #302 */
#302=(GEOMETRIC_TOLERANCE('pos_trunc_zone','',#110,#100)GEOMETRIC_TOLERANCE_WITH_DATUM_REFERENCE((#105))POSITION_TOLERANCE());
#303=TOLERANCE_ZONE('','',#40,.F.,(#302));

/* P2-3a: sibling DESCRIPTIVE_REPRESENTATION_ITEM in SHAPE_DIMENSION_REPRESENTATION must NOT demote #310 to Basic */
#310=DIMENSIONAL_SIZE(#100,'diameter');
#311=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(20.0),#10)REPRESENTATION_ITEM('nominal value'));
#312=DESCRIPTIVE_REPRESENTATION_ITEM('envelope','ISO 14405-1 E');
#313=SHAPE_DIMENSION_REPRESENTATION('',(#311,#312),#14);
#314=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#310,#313);

/* P2-3b: unresolved sibling ref #999 in SHAPE_DIMENSION_REPRESENTATION must NOT demote #320 to Basic */
#320=DIMENSIONAL_SIZE(#100,'diameter');
#321=SHAPE_DIMENSION_REPRESENTATION('',(#311,#999),#14);
#322=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#320,#321);

/* P2-3c: QUALIFIED_REPRESENTATION_ITEM must fail closed instead of compiling #330 as plain Basic */
#330=DIMENSIONAL_SIZE(#100,'diameter');
#331=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(20.0),#10)QUALIFIED_REPRESENTATION_ITEM(())REPRESENTATION_ITEM('nominal value'));
#332=SHAPE_DIMENSION_REPRESENTATION('',(#331),#14);
#333=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#330,#332);

/* P2-3d: single-item REPRESENTATION_ITEM('upper limit') must fail closed instead of compiling #340 as Basic */
#340=DIMENSIONAL_SIZE(#100,'diameter');
#341=(LENGTH_MEASURE_WITH_UNIT()MEASURE_REPRESENTATION_ITEM()MEASURE_WITH_UNIT(LENGTH_MEASURE(20.5),#10)REPRESENTATION_ITEM('upper limit'));
#342=SHAPE_DIMENSION_REPRESENTATION('',(#341),#14);
#343=DIMENSIONAL_CHARACTERISTIC_REPRESENTATION(#340,#342);
ENDSEC;
END-ISO-10303-21;
";

    let out = compile_and_export(step.as_bytes(), &CompileOptions::default()).expect("compile P2-2/P2-3 hostile");
    assert_eq!(out.plan.characteristic_count(), 0);
    assert_eq!(out.plan.basic_dimensions.len(), 0, "no P2-3 dimension may demote to Basic");
    let has_unsup = |ent: u64, cause: &str| out.plan.unsupported.iter().any(|u| u.entity == ent && u.cause == cause);
    assert!(has_unsup(300, "unsupported_tolerance_zone"), "P2-2a DIRECTED_TOLERANCE_ZONE failed");
    assert!(has_unsup(302, "unsupported_tolerance_zone"), "P2-2b truncated TOLERANCE_ZONE failed");
    assert!(has_unsup(310, "unsupported_dimension_representation_items"), "P2-3a sibling descriptive item failed");
    assert!(has_unsup(320, "unresolved_dimension_representation"), "P2-3b unresolved item ref failed");
    assert!(has_unsup(330, "qualified_dimension_representation"), "P2-3c QUALIFIED_REPRESENTATION_ITEM failed");
    assert!(has_unsup(340, "non_nominal_dimension_representation"), "P2-3d upper limit item failed");
}
