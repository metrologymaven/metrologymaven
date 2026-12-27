use crate::{failure, hostile, key, over_budget, table, MM};
use fid_io_reg::{Budget, LimitRequest, Principal};
use fid_io_vendor_dim::{
    decode_dimensional_with, DecodeOptions, DimDocument, FeatureRole, Quantity, RecordStatus, UncertaintyClaim,
};

const DMO: &str = concat!(
    "FILNAM/'Results, part = 7'\n",
    "$$ a remark = with / signs\n",
    "UNITS/MM,ANGDEC\n",
    "T(BORE)=TOL/DIAM,-0.3,0.4\n",
    "T(XPOS)=TOL/CORTOL,XAXIS,-0.6,0.6\n",
    "T(TPOS)=TOL/POS,2D,0.7,RFS\n",
    "T(REST)=TOL/RAD,-0.8,0.8\n",
    "f(HOLE)=feat/circle,inner,cart,41,52,-3.25,0,1,0,$\n",
    "8.5\n",
    "OUTPUT/FA(HOLE),TA(BORE),TA(XPOS)\n",
    "FA(HOLE)=FEAT/CIRCLE,INNER,CART,41.25,52.5,-3.25,0,1,0,8.75\n",
    "TA(BORE)=TOL/DIAM,0.25,INTOL\n",
    "TA(XPOS)=TOL/CORTOL,XAXIS,0.125,INTOL\n",
    "TA(TILT)=TOL/ANGLB,1.5,OUTOL\n",
    "TA(FIT)=TOL/GTOL,17,OUTOL,MORE,3,4\n",
    "ENDFIL\n",
);

fn with(body: &str) -> String {
    format!("FILNAM/'P'\nUNITS/MM,ANGDEC\n{body}\nENDFIL\n")
}

#[test]
fn features_are_transcribed_with_their_role() {
    let t = table(DMO, "a.dmo", None);
    assert_eq!((t.status, t.uncertainty_claim), (RecordStatus::Transcribed, UncertaintyClaim::Uec0));
    assert_eq!(t.metadata.get("filnam"), Some(&key("'Results, part = 7'")));
    assert!(t.metadata["unverified.actual_parameters"].as_display().to_string().contains("FA()"));
    let nominal_only = table(&with("F(P)=FEAT/POINT,CART,1,2,3,0,0,1"), "a.dmo", None);
    assert!(!nominal_only.metadata.contains_key("unverified.actual_parameters"));
    assert_eq!(t.features.len(), 2);
    let (nominal, actual) = (&t.features[0], &t.features[1]);
    assert_eq!((nominal.role, actual.role), (FeatureRole::Nominal, FeatureRole::Actual));
    assert_eq!((&actual.label, &actual.kind), (&key("HOLE"), &key("CIRCLE,INNER")));
    assert_eq!((nominal.position_m, nominal.diameter_m), ([0.041, 0.052, -0.00325], Some(0.0085)));
    assert_eq!((actual.position_m, actual.diameter_m), ([0.04125, 0.0525, -0.00325], Some(0.00875)));
    assert_eq!(actual.direction, Some([0.0, 1.0, 0.0]));
}

#[test]
fn results_carry_the_files_own_verdict_and_never_an_actual_value() {
    let t = table(DMO, "a.dmo", None);
    let dia = &t.characteristics[0];
    assert_eq!((&dia.id, &dia.kind, dia.quantity), (&key("BORE"), &key("DIAM"), Quantity::Length));
    assert_eq!((dia.reported, dia.lower_tol, dia.upper_tol), (Some(0.00025), Some(-0.0003), Some(0.0004)));
    assert_eq!((dia.verdict.clone(), dia.feature.as_deref()), (Some(key("INTOL")), Some(&key("HOLE"))));
    assert!(t.characteristics.iter().all(|c| c.actual.is_none()));
    // The verdict is the file's word even if the numbers say otherwise.
    let lied = table(&DMO.replace("DIAM,0.25,INTOL", "DIAM,9.25,INTOL"), "a.dmo", None);
    assert_eq!(lied.characteristics[0].verdict, Some(key("INTOL")));
    let x = &t.characteristics[1];
    assert_eq!((x.reported, x.extra.clone()), (Some(0.000125), vec![key("XAXIS")]));
}

#[test]
fn angles_are_radians_and_other_results_stay_as_written() {
    let t = table(DMO, "a.dmo", None);
    let angle = &t.characteristics[2];
    assert_eq!((angle.quantity, angle.reported), (Quantity::Angle, Some(1.5f64.to_radians())));
    assert_eq!((angle.verdict.clone(), angle.feature.as_deref()), (Some(key("OUTOL")), None));
    let gauge = &t.characteristics[3];
    assert_eq!((gauge.quantity, gauge.reported), (Quantity::Unknown, Some(17.0)));
    assert_eq!(gauge.extra, ["MORE", "3", "4"].map(key));
    let sexagesimal = table("FILNAM/'P'\nUNITS/MM,ANGDMS\nTA(A)=TOL/ANGL,1:30:00,INTOL\nENDFIL\n", "a.dmo", None);
    let row = &sexagesimal.characteristics[0];
    assert_eq!((row.quantity, row.reported, row.extra.clone()), (Quantity::Unknown, None, vec![key("1:30:00")]));
}

#[test]
fn a_coordinate_tolerance_on_an_angle_is_no_length() {
    let t = table(
        &with("T(W)=TOL/CORTOL,ANGLE,-0.5,0.5\nTA(W)=TOL/CORTOL,ANGLE,0.2,INTOL\nTA(R)=TOL/CORTOL,RADIAL,0.2,INTOL"),
        "a.dmo",
        None,
    );
    let angle = &t.characteristics[0];
    assert_eq!((angle.quantity, angle.reported), (Quantity::Unknown, Some(0.2)));
    assert_eq!((angle.lower_tol, angle.upper_tol, angle.extra.clone()), (None, None, vec![key("ANGLE")]));
    assert_eq!(t.skipped.get(&key("T()=TOL/CORTOL")), Some(&1));
    let radial = &t.characteristics[1];
    assert_eq!((radial.quantity, radial.reported), (Quantity::Length, Some(0.0002)));
}

#[test]
fn the_unit_is_the_files_or_the_callers() {
    let bare = "FILNAM/'P'\nFA(P)=FEAT/POINT,CART,1,2,3,0,0,1\nENDFIL\n";
    assert_eq!(failure(bare, "a.dmo", None), "unit_required");
    assert_eq!(table(bare, "a.dmo", MM).features[0].position_m, [0.001, 0.002, 0.003]);
    let inch = bare.replace("FA(P)", "UNITS/INCH,ANGDEC\nFA(P)");
    assert_eq!(table(&inch, "a.dmo", None).features[0].position_m, [0.0254, 0.0508, 0.0762]);
    assert_eq!(failure(&inch, "a.dmo", MM), "unit_conflict");
    assert_eq!(failure(&inch.replace("INCH", "CUBIT"), "a.dmo", None), "dmo_unknown_length_unit");
    assert_eq!(failure(&inch.replace("ANGDEC", "ANGGON"), "a.dmo", None), "dmo_unknown_angle_unit");
}

#[test]
fn documented_feature_layouts() {
    let t = table(
        &with(
            "FA(PL)=FEAT/PLANE,CART,4,5,6,0,1,0\nFA(CY)=FEAT/CYLNDR,OUTER,CART,7,8,9,0,0,1,2.5\n\
             FA(LN)=FEAT/LINE,UNBND,CART,3,2,1,0,1,0,0,0,1",
        ),
        "a.dmo",
        None,
    );
    assert_eq!((t.features[0].diameter_m, t.features[0].normal), (None, None));
    assert_eq!((&t.features[1].kind, t.features[1].diameter_m), (&key("CYLNDR,OUTER"), Some(0.0025)));
    assert_eq!((t.features[2].direction, t.features[2].normal), (Some([0.0, 1.0, 0.0]), Some([0.0, 0.0, 1.0])));
}

#[test]
fn unread_statements_are_counted_by_name() {
    let t = table(
        &with(
            "MODE/MAN\nDATDEF/FA(EDGE),DAT(K-M)\nD(P)=DATSET/DAT(K-M),XDIR\n\
             FA(S)=FEAT/SPHERE,INNER,CART,0,0,0,5\nFA(Q)=FEAT/POINT,POL,0,0,0,0,0,1\n\
             F(C)=FEAT/CIRCLE,INNER,CART,0,0,0,0,0,1\nT(U)=TOL/WIDTH,-1,1\nT(V)=TOL/FLAT,0.1",
        ),
        "a.dmo",
        None,
    );
    let names: Vec<String> = t.skipped.keys().map(|k| k.as_display().to_string()).collect();
    assert_eq!(
        names,
        [
            "DATDEF",
            "DATSET",
            "F()=FEAT/CIRCLE",
            "FA()=FEAT/POINT",
            "FA()=FEAT/SPHERE",
            "MODE",
            "T()=TOL/FLAT",
            "T()=TOL/WIDTH"
        ]
    );
}

#[test]
fn bad_files_fail() {
    for (text, reason) in [
        ("", "truncated_file"),
        ("FILNAM/'P'\n", "truncated_file"),
        ("FILNAM/'P'$\n", "truncated_file"),
        ("UNITS/MM,ANGDEC\nENDFIL\n", "dmo_bad_header"),
        ("FILNAM/'P'\nENDFIL\nFILNAM/'Q'\nENDFIL\n", "dmo_text_after_endfil"),
    ] {
        assert_eq!(failure(text, "a.dmo", None), reason, "{text:?}");
    }
    for body in [
        "FA(P)=FEAT/POINT,CART,NaN,2,3,0,0,1",
        "FA(P)=FEAT/POINT,CART,1e999,2,3,0,0,1",
        "TA(P)=TOL/DIAM,1.2.3,INTOL",
        "TA(P)=TOL/DIAM,NaN,INTOL",
        "TA(P)=TOL/DIAM,inf,OUTOL",
        "TA(P)=TOL/DIAM,1e999,OUTOL",
    ] {
        assert_eq!(failure(&with(body), "a.dmo", None), "dmo_bad_real", "{body:?}");
    }
}

#[test]
fn the_zone_kind_of_a_position_result_is_not_its_number() {
    let t = table(&with("TA(P)=TOL/POS,2D,0.3,INTOL\nTA(Q)=tol/pos,3d,0.4,OUTOL"), "a.dmo", None);
    let (flat, space) = (&t.characteristics[0], &t.characteristics[1]);
    assert_eq!((flat.quantity, flat.reported), (Quantity::Length, Some(0.0003)));
    assert_eq!((flat.extra.clone(), flat.verdict.clone()), (vec![key("2D")], Some(key("INTOL"))));
    assert_eq!((space.reported, space.extra.clone()), (Some(0.0004), vec![key("3d")]));
    // Only a position tolerance has a zone kind.
    assert_eq!(failure(&with("TA(P)=TOL/DIAM,2D,0.3,INTOL"), "a.dmo", None), "dmo_bad_real");
}

#[test]
fn limits_hold_for_every_result_with_their_label() {
    let t = table(
        &with("T(B)=TOL/DIAM,-0.3,0.4\nTA(B)=TOL/DIAM,0.1,INTOL\nTA(B)=TOL/DIAM,0.2,INTOL\nT(B)=TOL/DIAM,-0.5,0.5\nTA(B)=TOL/DIAM,0.2,INTOL"),
        "a.dmo",
        None,
    );
    let limits: Vec<_> = t.characteristics.iter().map(|c| (c.lower_tol, c.upper_tol)).collect();
    let first = (Some(-0.0003), Some(0.0004));
    assert_eq!(limits, [first, first, (Some(-0.0005), Some(0.0005))]);
    assert!(t.skipped.is_empty());
    // A definition replaced before any result used it is still counted.
    let replaced = table(&with("T(B)=TOL/DIAM,-1,1\nT(B)=TOL/DIAM,-2,2\nTA(B)=TOL/DIAM,0.2,INTOL"), "a.dmo", None);
    assert_eq!(replaced.skipped.get(&key("T()=TOL/DIAM")), Some(&1));
}

#[test]
fn limits_belong_to_a_length_of_the_same_coordinate() {
    let t = table(
        &with("T(W)=TOL/CORTOL,XAXIS,-1,1\nTA(W)=TOL/CORTOL,ANGLE,5,INTOL\nTA(W)=TOL/CORTOL,YAXIS,0.5,INTOL\nTA(W)=TOL/CORTOL,XAXIS,0.5,INTOL"),
        "a.dmo",
        None,
    );
    let got: Vec<_> = t.characteristics.iter().map(|c| (c.quantity, c.reported, c.upper_tol)).collect();
    assert_eq!(
        got,
        [
            (Quantity::Unknown, Some(5.0), None),
            (Quantity::Length, Some(0.0005), None),
            (Quantity::Length, Some(0.0005), Some(0.001)),
        ]
    );
    assert_eq!(t.skipped.get(&key("T()=TOL/ of another type or coordinate")), Some(&2));
    // Both spellings of the radial coordinate are one.
    let t = table(&with("T(W)=TOL/CORTOL,RADIUS,-1,1\nTA(W)=TOL/CORTOL,RADIAL,0.5,INTOL"), "a.dmo", None);
    assert_eq!(t.characteristics[0].upper_tol, Some(0.001));
}

#[test]
fn an_overlong_label_is_refused_and_a_long_one_is_shared() {
    let file =
        |label: &str| with(&format!("OUTPUT/FA({label}),TA(R)\n{}", "TA(R)=TOL/FLAT,0.1,INTOL\n".repeat(20_000)));
    for body in ["OUTPUT/FA(#),TA(R)", "OUTPUT/FA(P),TA(#)", "T(#)=TOL/DIAM,-1,1", "TA(#)=TOL/DIAM,1,INTOL"] {
        let text = with(&body.replace('#', &"L".repeat(257)));
        assert_eq!(failure(&text, "a.dmo", None), "dmo_label_too_long", "{body}");
    }
    let label = "L".repeat(256);
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default()).unwrap();
    let options = DecodeOptions::default();
    let doc = decode_dimensional_with(file(&label).as_bytes(), Some("a.dmo"), &options, &mut budget).unwrap();
    let DimDocument::Transcribed(t) = doc else { panic!() };
    assert_eq!(t.characteristics.len(), 20_000);
    let shared = t.characteristics[0].feature.as_ref().unwrap();
    assert_eq!(shared.as_ref(), &key(&label));
    assert!(t.characteristics.iter().all(|c| std::sync::Arc::ptr_eq(c.feature.as_ref().unwrap(), shared)));
}

#[test]
fn hostile_input_and_digest() {
    hostile(DMO, "a.dmo", None);
    over_budget(DMO, "a.dmo", None, 5);
    let deep = with(&format!("CONST/{}", "(".repeat(50_000)));
    assert_eq!(table(&deep, "a.dmo", None).skipped.get(&key("CONST")), Some(&1));
    let d = table(DMO, "a.dmo", None).canonical_digest();
    assert_eq!(d.to_string(), "sha256:4b31b8fb097e49c8bb00f08332299f20eace04b115d3b088e8024f84008e62db");
    assert_ne!(d, table(&DMO.replace("0.25,INTOL", "0.25,OUTOL"), "a.dmo", None).canonical_digest());
    assert_ne!(d, table(&DMO.replace("UNITS/MM", "UNITS/CM"), "a.dmo", None).canonical_digest());
}

#[test]
fn label_containing_equals_and_continuations_and_lexical_values_and_tight_alloc() {
    // Regression for dmo.rs:245: '=' inside a label like FA(A=B)=FEAT/... must split on the OUTER '='.
    let eq_label = with(
        "T(X=1)=TOL/DIAM,-0.25,0.50\n\
         FA(A=B)=FEAT/POINT,CART,10.00,20.50,-3.25,0,0,1\n\
         TA(X=1)=TOL/DIAM,0.125,INTOL",
    );
    let t = table(&eq_label, "a.dmo", None);
    assert_eq!(t.features.len(), 1);
    assert_eq!(t.features[0].label, key("A=B"));
    assert_eq!(t.features[0].position_m, [0.01, 0.0205, -0.00325]);
    assert_eq!(t.features[0].lexical_values.get("x"), Some(&key("10.00")));
    assert_eq!(t.features[0].lexical_values.get("y"), Some(&key("20.50")));
    assert_eq!(t.features[0].lexical_values.get("z"), Some(&key("-3.25")));
    assert_eq!(t.characteristics.len(), 1);
    assert_eq!(t.characteristics[0].id, key("X=1"));
    assert_eq!(t.characteristics[0].reported, Some(0.000125));
    assert_eq!(t.characteristics[0].lexical_values.get("reported"), Some(&key("0.125")));
    assert_eq!(t.characteristics[0].lexical_values.get("lower_tol"), Some(&key("-0.25")));
    assert_eq!(t.characteristics[0].lexical_values.get("upper_tol"), Some(&key("0.50")));

    // '$$' comment line after a '$' continuation is ignored (not spliced as '$' into the statement).
    let with_comment = with("FA(P)=FEAT/POINT,CART,1,2,3,$\n$$\n$$ comment\n0,0,1");
    let tc = table(&with_comment, "a.dmo", None);
    assert_eq!(tc.features.len(), 1);
    assert_eq!(tc.features[0].direction, Some([0.0, 0.0, 1.0]));

    // Empty '$' continuation lines charge elements so a flood hits element budget.
    let dollar_flood = format!("FILNAM/'P'$\n{}'Q'\nENDFIL\n", "$\n".repeat(100));
    over_budget(&dollar_flood, "a.dmo", None, 20);

    // Tight alloc budget fails without uncharged .to_ascii_uppercase() allocation on long statements.
    let long_major = format!("FILNAM/'P'\n{}\nENDFIL\n", "A".repeat(4096));
    let mut tight = Budget::new(Principal::Agent, &LimitRequest::default().alloc(64)).unwrap();
    let err = decode_dimensional_with(long_major.as_bytes(), Some("a.dmo"), &DecodeOptions::default(), &mut tight)
        .unwrap_err();
    assert_eq!(err.code(), "limit_exceeded");
}

#[test]
fn top_level_blank_and_comment_floods_hit_element_budget() {
    let blank_flood = format!("FILNAM/'P'\n{}ENDFIL\n", "\n".repeat(10_000));
    over_budget(&blank_flood, "a.dmo", None, 50);

    let comment_flood = format!("FILNAM/'P'\n{}ENDFIL\n", "$$ comment\n".repeat(10_000));
    over_budget(&comment_flood, "a.dmo", None, 50);

    let trailing_blank_flood = format!("FILNAM/'P'\nENDFIL\n{}", "\n".repeat(10_000));
    over_budget(&trailing_blank_flood, "a.dmo", None, 50);
}
