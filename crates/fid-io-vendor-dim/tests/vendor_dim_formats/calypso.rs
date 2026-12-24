use crate::{failure, hostile, key, over_budget, table, MM};
use fid_io_vendor_dim::{Quantity, RecordStatus, UncertaintyClaim};

const CHR: &str = concat!(
    "planid\tpartnb\tid\ttype\tactual\tnominal\tuppertol\tlowertol\tunit\tu_machine_id\n",
    "P1\t7\tBore A\tdiameter\t25.012\t25.0\t0.025\t-0.025\tmm\tM3\n",
    "P1\t7\tCone\tangle\t45.5\t45.0\t1\t-1\tdeg\tM3\n",
    "P1\t7\tSlope\tother\t3.5\t\t\t\t\tM3\n",
    "END\n",
);

#[test]
fn rows_are_transcribed_in_si_units() {
    let t = table(CHR, "P1_7_chr.txt", None);
    assert_eq!((t.status, t.uncertainty_claim), (RecordStatus::Transcribed, UncertaintyClaim::Uec0));
    assert_eq!(t.characteristics.len(), 3);
    let bore = &t.characteristics[0];
    assert_eq!((&bore.id, &bore.kind, bore.quantity), (&key("Bore A"), &key("diameter"), Quantity::Length));
    assert_eq!((bore.actual, bore.nominal), (Some(0.025012), Some(0.025)));
    assert_eq!((bore.upper_tol, bore.lower_tol), (Some(0.000025), Some(-0.000025)));
    assert_eq!(bore.verdict, None);
}

#[test]
fn an_angle_is_not_a_length_and_a_missing_unit_stays_unknown() {
    let t = table(CHR, "P1_7_chr.txt", None);
    let cone = &t.characteristics[1];
    assert_eq!((cone.quantity, cone.actual), (Quantity::Angle, Some(45.5f64.to_radians())));
    let slope = &t.characteristics[2];
    assert_eq!((slope.quantity, slope.actual, slope.nominal), (Quantity::Unknown, Some(3.5), None));
    let furlong = table(&CHR.replace("mm", "furlong"), "x_chr.txt", None);
    assert_eq!(furlong.characteristics[0].quantity, Quantity::Unknown);
    assert_eq!(furlong.characteristics[0].actual, Some(25.012));
    assert_eq!(furlong.characteristics[0].unit_hint, Some(key("furlong")));
}

#[test]
fn unread_columns_and_masked_rows_are_counted() {
    let masked = CHR.replace("END\n", "99999\t99999\t99999\t99999\t99999\t99999\t99999\t99999\t99999\t99999\nEND\n");
    let t = table(&masked, "x_chr.txt", None);
    assert_eq!(t.characteristics.len(), 3);
    for name in ["planid", "partnb", "u_machine_id", "masked_row"] {
        assert_eq!(t.skipped.get(&key(name)), Some(&1), "{name}");
    }
}

#[test]
fn bad_tables_fail() {
    for (text, reason) in [
        ("", "truncated_file"),
        ("type\tactual\nEND\n", "calypso_missing_id_column"),
        ("id\ttype\nEND\n", "calypso_missing_actual_column"),
        ("id\tid\tactual\nEND\n", "calypso_duplicate_column"),
        ("id\tactual\nB1\tInf\nEND\n", "calypso_bad_actual"),
        ("id\tactual\nB1\tNaN\nEND\n", "calypso_bad_actual"),
        ("id\tactual\nB1\t25,012\nEND\n", "calypso_bad_actual"),
        ("id\tactual\nB1\t1e999\nEND\n", "calypso_bad_actual"),
        ("id\tactual\n\t1.0\nEND\n", "calypso_missing_id"),
        ("id\tactual\nB1\t1.0\t2.0\nEND\n", "calypso_more_cells_than_columns"),
        ("id\tactual\nB1\t1.0\n", "truncated_file"),
        ("id\tactual\nEND\nB1\t1.0\n", "calypso_text_after_end"),
    ] {
        assert_eq!(failure(text, "x_chr.txt", None), reason, "{text:?}");
    }
    assert_eq!(failure(CHR, "x_hdr.txt", None), "unsupported_variant");
    assert_eq!(failure(CHR, "x_fet.txt", None), "unsupported_variant");
}

#[test]
fn hostile_input_and_digest() {
    hostile(CHR, "x_chr.txt", None);
    over_budget(CHR, "x_chr.txt", None, 11);
    let d = table(CHR, "x_chr.txt", None).canonical_digest();
    assert_eq!(d.to_string(), "sha256:1de317107e72c6434bea6356cef430b34d406576913101b3e4852d64da1d282a");
    // The table names its own units, so the caller's changes nothing.
    assert_eq!(d, table(CHR, "x_chr.txt", MM).canonical_digest());
    assert_ne!(d, table(&CHR.replace("deg", "rad"), "x_chr.txt", None).canonical_digest());
    assert_ne!(d, table(&CHR.replace("u_machine_id", "u_machine"), "x_chr.txt", None).canonical_digest());
}
