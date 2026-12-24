use crate::{failure, hostile, key, over_budget, table, MM};
use fid_io_vendor_dim::{FeatureRole, Quantity, RecordStatus, UncertaintyClaim};

const DMO: &str = concat!(
    "FILNAM/'Results, part = 7',04.0\n",
    "$$ a remark = with / signs\n",
    "UNITS/MM,ANGDEC\n",
    "T(DIA1)=TOL/DIAM,-0.1,0.2\n",
    "T(X1)=TOL/CORTOL,XAXIS,-0.1,0.1\n",
    "T(P1)=TOL/POS,2D,.005,RFS\n",
    "T(LEFT)=TOL/RAD,-0.1,0.1\n",
    "f(CR0)=feat/circle,inner,cart,35,6,-.5,0,0,1,$\n",
    "7\n",
    "OUTPUT/FA(CR0),TA(DIA1),TA(X1)\n",
    "FA(CR0)=FEAT/CIRCLE,INNER,CART,35.01,6.02,-.5,0,0,1,7.05\n",
    "TA(DIA1)=TOL/DIAM,0.05,INTOL\n",
    "TA(X1)=TOL/CORTOL,XAXIS,0.01,INTOL\n",
    "TA(A1)=TOL/ANGLB,1.5,OUTOL\n",
    "TA(G1)=TOL/GTOL,10,OUTOL,TRMATX,1,2\n",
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
    assert_eq!(t.features.len(), 2);
    let (nominal, actual) = (&t.features[0], &t.features[1]);
    assert_eq!((nominal.role, actual.role), (FeatureRole::Nominal, FeatureRole::Actual));
    assert_eq!((&actual.label, &actual.kind), (&key("CR0"), &key("CIRCLE,INNER")));
    assert_eq!((nominal.position_m, nominal.diameter_m), ([0.035, 0.006, -0.0005], Some(0.007)));
    assert_eq!((actual.position_m, actual.diameter_m), ([0.03501, 6.02 / 1000.0, -0.0005], Some(0.00705)));
    assert_eq!(actual.direction, Some([0.0, 0.0, 1.0]));
}

#[test]
fn results_carry_the_files_own_verdict_and_never_an_actual_value() {
    let t = table(DMO, "a.dmo", None);
    let dia = &t.characteristics[0];
    assert_eq!((&dia.id, &dia.kind, dia.quantity), (&key("DIA1"), &key("DIAM"), Quantity::Length));
    assert_eq!((dia.reported, dia.lower_tol, dia.upper_tol), (Some(0.00005), Some(-0.0001), Some(0.0002)));
    assert_eq!((dia.verdict.clone(), dia.feature.clone()), (Some(key("INTOL")), Some(key("CR0"))));
    assert!(t.characteristics.iter().all(|c| c.actual.is_none()));
    // The verdict is the file's word even if the numbers say otherwise.
    let lied = table(&DMO.replace("DIAM,0.05,INTOL", "DIAM,9.05,INTOL"), "a.dmo", None);
    assert_eq!(lied.characteristics[0].verdict, Some(key("INTOL")));
    let x = &t.characteristics[1];
    assert_eq!((x.reported, x.extra.clone()), (Some(0.00001), vec![key("XAXIS")]));
}

#[test]
fn angles_are_radians_and_other_results_stay_as_written() {
    let t = table(DMO, "a.dmo", None);
    let angle = &t.characteristics[2];
    assert_eq!((angle.quantity, angle.reported), (Quantity::Angle, Some(1.5f64.to_radians())));
    assert_eq!((angle.verdict.clone(), angle.feature.clone()), (Some(key("OUTOL")), None));
    let gauge = &t.characteristics[3];
    assert_eq!((gauge.quantity, gauge.reported), (Quantity::Unknown, Some(10.0)));
    assert_eq!(gauge.extra, ["TRMATX", "1", "2"].map(key));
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
            "FA(PL)=FEAT/PLANE,CART,30,10,0,0,0,1\nFA(CY)=FEAT/CYLNDR,OUTER,CART,0,0,0,0,0,1,5.0\n\
             FA(LN)=FEAT/LINE,UNBND,CART,30,0,0,1,0,0,0,-1,0",
        ),
        "a.dmo",
        None,
    );
    assert_eq!((t.features[0].diameter_m, t.features[0].normal), (None, None));
    assert_eq!((&t.features[1].kind, t.features[1].diameter_m), (&key("CYLNDR,OUTER"), Some(0.005)));
    assert_eq!((t.features[2].direction, t.features[2].normal), (Some([1.0, 0.0, 0.0]), Some([0.0, -1.0, 0.0])));
}

#[test]
fn unread_statements_are_counted_by_name() {
    let t = table(
        &with(
            "MODE/AUTO,PROG,MAN\nDATDEF/FA(LN0),DAT(B-C)\nD(P)=DATSET/DAT(A),ZDIR\n\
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
fn hostile_input_and_digest() {
    hostile(DMO, "a.dmo", None);
    over_budget(DMO, "a.dmo", None, 5);
    let deep = with(&format!("CONST/{}", "(".repeat(50_000)));
    assert_eq!(table(&deep, "a.dmo", None).skipped.get(&key("CONST")), Some(&1));
    let d = table(DMO, "a.dmo", None).canonical_digest();
    assert_eq!(d.to_string(), "sha256:1a471d7ec6e306ca6d06c652eb72021e60abc3fde1ea8d901855af8c37bc6621");
    assert_ne!(d, table(&DMO.replace("0.05,INTOL", "0.05,OUTOL"), "a.dmo", None).canonical_digest());
    assert_ne!(d, table(&DMO.replace("UNITS/MM", "UNITS/CM"), "a.dmo", None).canonical_digest());
}
