use crate::{changed, decode, failure, key, over_budget, table, M, MM};
use fid_io_vendor_dim::{Quantity, RecordStatus, UncertaintyClaim};

const EXPORT: &str = concat!(
    "BORE, 61.500000, 42.250000, -3.125000, 0.000000, 1.000000, 0.000000, 8.750000\n",
    "BORE HITS, 65.875000, 42.250000, -3.125000, 1.000000, 0.000000, 0.000000\n",
    "BORE HITS, 57.125000, 42.250000, -3.125000, -1.000000, 0.000000, 0.000000\n",
    "POS7 AX:X, 61.250000, 0.500000, 0.125000, 61.500000, 0.250000, 0.000000\n",
    "POS7 AX:Y, 42.750000, 0.500000, 0.125000, 42.250000, -0.500000, 0.375000\n",
    "TILT AX:A, 30.000000, 2.000000, 3.000000, 31.500000, 1.500000, 0.000000\n",
);

#[test]
fn dimensions_are_transcribed() {
    let t = table(EXPORT, "report.txt", MM);
    assert_eq!((t.status, t.uncertainty_claim), (RecordStatus::Transcribed, UncertaintyClaim::Uec0));
    let y = &t.characteristics[1];
    assert_eq!((&y.id, &y.kind, y.quantity), (&key("POS7"), &key("Y"), Quantity::Length));
    assert_eq!((y.nominal, y.actual), (Some(0.04275), Some(0.04225)));
    assert_eq!((y.upper_tol, y.lower_tol), (Some(0.0005), Some(-0.000125)));
    assert_eq!((y.deviation, y.out_of_tol), (Some(-0.0005), Some(0.000375)));
    assert_eq!(y.verdict, None);
}

#[test]
fn an_angle_is_not_scaled_as_a_length() {
    let a = &table(EXPORT, "report.txt", MM).characteristics[2];
    assert_eq!((a.quantity, a.actual, a.lower_tol), (Quantity::Unknown, Some(31.5), Some(-3.0)));
}

#[test]
fn features_carry_their_hits() {
    let t = table(EXPORT, "report.txt", MM);
    assert_eq!(t.features.len(), 1);
    let c = &t.features[0];
    assert_eq!((c.position_m, c.diameter_m), ([0.0615, 0.04225, -0.003125], Some(0.00875)));
    assert_eq!(c.hits.len(), 2);
    assert_eq!(c.hits[1].1, [-1.0, 0.0, 0.0]);
}

#[test]
fn a_negative_minus_tolerance_is_refused() {
    // With "Minus Tols Show Negative" it is a lower limit below nominal, without it above.
    let text = EXPORT.replace("0.500000, 0.125000, 61.5", "0.500000, -0.125000, 61.5");
    assert_eq!(failure(&text, "report.txt", MM), "pcdmis_sign_of_minus_tolerance_unclear");
    let zero = EXPORT.replace("0.500000, 0.125000, 61.5", "0.500000, -0.000000, 61.5");
    assert_eq!(table(&zero, "report.txt", MM).characteristics[0].lower_tol, Some(0.0));
}

#[test]
fn the_metadata_says_what_the_export_cannot_show() {
    let t = table(EXPORT, "report.txt", MM);
    let text = |name: &str| t.metadata.get(name).unwrap().as_display().to_string();
    assert!(text("signs").contains("Positive Reporting"));
    assert!(text("minus_tolerance").contains("Minus Tols Show Negative"));
}

#[test]
fn bad_files_fail_and_other_lines_are_counted() {
    assert_eq!(failure(EXPORT, "report.txt", None), "unit_required");
    let line = "POS7 AX:X, 1.0, 0.1, 0.1, 1.0, 0.0, 0.0\n";
    for (more, reason) in [
        ("POS7 AX:Y, 1.0, 0.1\n", "pcdmis_bad_dimension_line"),
        ("POS7 AX:Y, 1.0, 0.1, 0.1, NaN, 0.0, 0.0\n", "pcdmis_bad_real"),
        ("POS7 AX:Y, 1.0, 0.1, 0.1, 1e999, 0.0, 0.0\n", "pcdmis_bad_real"),
        ("C2 HITS, 1, 2, 3, 0, 0, 1\n", "pcdmis_hits_without_feature"),
        ("C1, 1, 2, 3, 0, 0, 1, 5\nC2 HITS, 1, 2, 3, 0, 0, 1\n", "pcdmis_hits_without_feature"),
        ("C1 HITS, 1, 2\n", "pcdmis_bad_hits_line"),
    ] {
        assert_eq!(failure(&format!("{line}{more}"), "report.txt", MM), reason, "{more:?}");
    }
    let t = table(&format!("{line}PLN1, 1, 2, 3, 0, 0, 1\nsome words\n"), "report.txt", MM);
    assert_eq!(t.skipped.get(&key("unread_line")), Some(&2));
}

#[test]
fn hostile_input_and_digest() {
    for n in 0..EXPORT.len() {
        let _ = decode(&EXPORT.as_bytes()[..n], "report.txt", MM);
    }
    changed(EXPORT.as_bytes(), "report.txt", MM);
    over_budget(EXPORT, "report.txt", MM, 3);
    let d = table(EXPORT, "report.txt", MM).canonical_digest();
    assert_eq!(d.to_string(), "sha256:5f0c3bfb2711280743b9a13f474bf3b510bbc17ec5e283fedcc262a2bba52be1");
    assert_ne!(d, table(EXPORT, "report.txt", M).canonical_digest());

    let t = table(EXPORT, "report.txt", MM);
    let y = &t.characteristics[1];
    assert_eq!(y.lexical_values.get("nominal"), Some(&key("42.750000")));
    assert_eq!(y.lexical_values.get("upper_tol"), Some(&key("0.500000")));
    assert_eq!(y.lexical_values.get("lower_tol"), Some(&key("0.125000")));
    assert_eq!(y.lexical_values.get("actual"), Some(&key("42.250000")));
    assert_eq!(y.lexical_values.get("deviation"), Some(&key("-0.500000")));
    assert_eq!(y.lexical_values.get("out_of_tol"), Some(&key("0.375000")));
    let f = &t.features[0];
    assert_eq!(f.lexical_values.get("x"), Some(&key("61.500000")));
    assert_eq!(f.lexical_values.get("diameter"), Some(&key("8.750000")));
}

#[test]
fn blank_line_flood_hits_element_budget() {
    let trailing_flood = format!("POS7 AX:X, 1, 0.1, 0.1, 1, 0, 0\n{}", "\n".repeat(10_000));
    over_budget(&trailing_flood, "report.txt", MM, 50);

    // Leading 10,000 blank lines directly into `parse_generic_export` also hit element budget.
    let leading_flood = format!("{}POS7 AX:X, 1, 0.1, 0.1, 1, 0, 0\n", "\n".repeat(10_000));
    let mut b =
        fid_io_reg::Budget::new(fid_io_reg::Principal::Agent, &fid_io_reg::LimitRequest::default().elements(50))
            .unwrap();
    let opts = fid_io_vendor_dim::DecodeOptions { length_unit: MM, ..Default::default() };
    let err = fid_io_vendor_dim::pcdmis::parse_generic_export(leading_flood.as_bytes(), &opts, &mut b).unwrap_err();
    assert_eq!(err.code(), "limit_exceeded");
}
