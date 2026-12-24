use crate::{changed, decode, failure, key, over_budget, table, M, MM};
use fid_io_vendor_dim::{Quantity, RecordStatus, UncertaintyClaim};

const EXPORT: &str = concat!(
    "CIR1, 93.486348, 19.488589, -1.269350, 0.000000, 0.000000, 1.000000, 14.997670\n",
    "CIR1 HITS, 85.984616, 19.473057, -1.279984, 0.999998, 0.002070, 0.000000\n",
    "CIR1 HITS, 93.479917, 11.992677, -1.287909, 0.000858, 1.000000, 0.000000\n",
    "LOC1 AX:X, 93.485000, 0.010000, 0.010000, 93.486348, 0.001348, 0.000000\n",
    "LOC1 AX:Y, 19.500000, 0.010000, 0.010000, 19.488589, -0.011411, 0.001411\n",
    "LOC2 AX:A, 45.000000, 1.000000, 2.000000, 45.100000, 0.100000, 0.000000\n",
);

#[test]
fn dimensions_are_transcribed() {
    let t = table(EXPORT, "report.txt", MM);
    assert_eq!((t.status, t.uncertainty_claim), (RecordStatus::Transcribed, UncertaintyClaim::Uec0));
    let y = &t.characteristics[1];
    assert_eq!((&y.id, &y.kind, y.quantity), (&key("LOC1"), &key("Y"), Quantity::Length));
    assert_eq!((y.nominal, y.actual), (Some(0.0195), Some(0.019488589)));
    assert_eq!((y.upper_tol, y.lower_tol), (Some(0.00001), Some(-0.00001)));
    assert_eq!((y.deviation, y.out_of_tol), (Some(-0.000011411), Some(0.000001411)));
    assert_eq!(y.verdict, None);
}

#[test]
fn an_angle_is_not_scaled_as_a_length() {
    let a = &table(EXPORT, "report.txt", MM).characteristics[2];
    assert_eq!((a.quantity, a.actual, a.lower_tol), (Quantity::Unknown, Some(45.1), Some(-2.0)));
}

#[test]
fn features_carry_their_hits() {
    let t = table(EXPORT, "report.txt", MM);
    assert_eq!(t.features.len(), 1);
    let c = &t.features[0];
    assert_eq!((c.position_m, c.diameter_m), ([93.486348 / 1000.0, 0.019488589, -0.00126935], Some(0.01499767)));
    assert_eq!(c.hits.len(), 2);
    assert_eq!(c.hits[1].1, [0.000858, 1.0, 0.0]);
}

#[test]
fn bad_files_fail_and_other_lines_are_counted() {
    assert_eq!(failure(EXPORT, "report.txt", None), "unit_required");
    let line = "LOC1 AX:X, 1.0, 0.1, 0.1, 1.0, 0.0, 0.0\n";
    for (more, reason) in [
        ("LOC1 AX:Y, 1.0, 0.1\n", "pcdmis_bad_dimension_line"),
        ("LOC1 AX:Y, 1.0, 0.1, 0.1, NaN, 0.0, 0.0\n", "pcdmis_bad_real"),
        ("LOC1 AX:Y, 1.0, 0.1, 0.1, 1e999, 0.0, 0.0\n", "pcdmis_bad_real"),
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
    assert_eq!(d.to_string(), "sha256:7a932aae65f4146a166bde710138411164aa3f1df4f35bbcffa28766df37bb53");
    assert_ne!(d, table(EXPORT, "report.txt", M).canonical_digest());
}
