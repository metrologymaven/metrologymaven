//! No public document gives column names, separator or units of this table. Those used here are
//! invented, as a caller could state them.

use crate::{failure, key};
use fid_io_reg::{Budget, IoError, LimitRequest, Principal};
use fid_io_vendor_dim::{
    decode_dimensional_with, CalypsoLayout, CalypsoLimits, CalypsoUnits, DecodeOptions, DimDocument, DimError,
    DimFormat, LengthUnit, Quantity, RecordStatus, TableUnit, TranscribedTable, UncertaintyClaim,
};

const CHR: &str = concat!(
    "Part\tName\tSort\tFound\tWanted\tAbove\tBelow\tScale\tMachine\n",
    "P1\tBore A\tdiameter\t18.5\t18.25\t0.375\t-0.125\tmm\tM3\n",
    "P1\tCone\ttaper\t31.5\t30.0\t2\t-3\tdeg\tM3\n",
    "P1\tSlope\tother\t3.5\t\t\t\t\tM3\n",
    "END\n",
);

fn layout() -> CalypsoLayout {
    CalypsoLayout {
        separator: b'\t',
        id: "Name".into(),
        actual: "Found".into(),
        kind: Some("Sort".into()),
        nominal: Some("Wanted".into()),
        limits: CalypsoLimits::SignedDeviations { upper: "Above".into(), lower: "Below".into() },
        units: CalypsoUnits::Column("Scale".into()),
    }
}

/// Name and value only, for short tables.
fn small() -> CalypsoLayout {
    CalypsoLayout {
        kind: None,
        nominal: None,
        limits: CalypsoLimits::NotRead,
        units: CalypsoUnits::NotStated,
        ..layout()
    }
}

fn read(bytes: &[u8], layout: &CalypsoLayout) -> Result<TranscribedTable, DimError> {
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default()).unwrap();
    let options = DecodeOptions { length_unit: None, calypso_layout: Some(layout.clone()) };
    match decode_dimensional_with(bytes, Some("x_chr.txt"), &options, &mut budget)? {
        DimDocument::Transcribed(t) => Ok(t),
        other => panic!("expected a table, got {other:?}"),
    }
}

fn refusal(text: &str, layout: &CalypsoLayout) -> &'static str {
    match read(text.as_bytes(), layout).unwrap_err() {
        DimError::Io(IoError::Malformed { reason, .. }) => reason,
        DimError::UnsupportedVariant { variant, .. } => variant,
        e => e.code(),
    }
}

#[test]
fn a_table_without_a_stated_layout_is_refused_with_the_reason() {
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default()).unwrap();
    // Not even names that look self-evident are assumed.
    for text in [CHR, "id\ttype\tactual\tnominal\tuppertol\tlowertol\tunit\nEND\n"] {
        let error =
            decode_dimensional_with(text.as_bytes(), Some("P_7_chr.txt"), &DecodeOptions::default(), &mut budget);
        let variant = "calypso_layout_not_stated";
        assert_eq!(error, Err(DimError::UnsupportedVariant { format: DimFormat::ZeissCalypsoTable, variant }));
    }
    assert_eq!(failure(CHR, "x_hdr.txt", None), "unsupported_variant");
    assert_eq!(failure(CHR, "x_fet.txt", None), "unsupported_variant");
}

#[test]
fn rows_are_transcribed_in_si_units() {
    let t = read(CHR.as_bytes(), &layout()).unwrap();
    assert_eq!((t.status, t.uncertainty_claim), (RecordStatus::Transcribed, UncertaintyClaim::Uec0));
    assert_eq!(t.metadata.get("layout"), Some(&key("stated by the caller, not by the file")));
    assert_eq!(t.characteristics.len(), 3);
    let bore = &t.characteristics[0];
    assert_eq!((&bore.id, &bore.kind, bore.quantity), (&key("Bore A"), &key("diameter"), Quantity::Length));
    assert_eq!((bore.actual, bore.nominal), (Some(0.0185), Some(0.01825)));
    assert_eq!((bore.upper_tol, bore.lower_tol), (Some(0.000375), Some(-0.000125)));
    assert_eq!(bore.verdict, None);
}

#[test]
fn an_angle_is_not_a_length_and_a_missing_unit_stays_unknown() {
    let t = read(CHR.as_bytes(), &layout()).unwrap();
    let cone = &t.characteristics[1];
    assert_eq!((cone.quantity, cone.actual), (Quantity::Angle, Some(31.5f64.to_radians())));
    let slope = &t.characteristics[2];
    assert_eq!((slope.quantity, slope.actual, slope.nominal), (Quantity::Unknown, Some(3.5), None));
    let furlong = &read(CHR.replace("mm", "furlong").as_bytes(), &layout()).unwrap().characteristics[0];
    assert_eq!((furlong.quantity, furlong.actual), (Quantity::Unknown, Some(18.5)));
    assert_eq!(furlong.unit_hint, Some(key("furlong")));
}

#[test]
fn units_can_be_stated_for_each_type_or_not_at_all() {
    let inches =
        [("diameter".to_string(), TableUnit::Length(LengthUnit::In)), ("taper".to_string(), TableUnit::Degree)];
    let by_kind = CalypsoLayout { units: CalypsoUnits::ByKind(inches.into()), ..layout() };
    let t = read(CHR.as_bytes(), &by_kind).unwrap();
    let quantities: Vec<_> = t.characteristics.iter().map(|c| c.quantity).collect();
    assert_eq!(quantities, [Quantity::Length, Quantity::Angle, Quantity::Unknown]);
    assert_eq!(t.characteristics[0].actual, Some(0.4699));
    // The unit column is no longer read, so it is counted.
    assert_eq!(t.skipped.get(&key("Scale")), Some(&1));
    let t = read(CHR.as_bytes(), &CalypsoLayout { units: CalypsoUnits::NotStated, ..layout() }).unwrap();
    assert!(t.characteristics.iter().all(|c| c.quantity == Quantity::Unknown));
    assert_eq!(t.characteristics[0].actual, Some(18.5));
}

#[test]
fn limits_are_read_only_if_the_caller_says_what_they_are() {
    let t = read(CHR.as_bytes(), &CalypsoLayout { limits: CalypsoLimits::NotRead, ..layout() }).unwrap();
    assert_eq!((t.characteristics[0].upper_tol, t.characteristics[0].lower_tol), (None, None));
    for name in ["Above", "Below", "Part", "Machine"] {
        assert_eq!(t.skipped.get(&key(name)), Some(&1), "{name}");
    }
}

#[test]
fn a_masked_value_is_not_measured_whatever_the_row_keeps() {
    for row in [
        "P1\tBore\tdiameter\t99999\t18.25\t0.375\t-0.125\tmm\tM3\n",
        "P1\tBore\tdiameter\t18.5\t99999\t0.375\t-0.125\tmm\tM3\n",
        "99999\t99999\t99999\t99999\t99999\t99999\t99999\t99999\t99999\n",
    ] {
        let t = read(CHR.replace("END\n", &format!("{row}END\n")).as_bytes(), &layout()).unwrap();
        assert_eq!((t.characteristics.len(), t.skipped.get(&key("masked_row"))), (3, Some(&1)), "{row:?}");
    }
}

#[test]
fn a_layout_that_contradicts_itself_is_refused() {
    for bad in [
        CalypsoLayout { separator: b'.', ..layout() },
        CalypsoLayout { separator: b'7', ..layout() },
        CalypsoLayout { separator: b'\n', ..layout() },
        CalypsoLayout { nominal: Some("Found".into()), ..layout() },
        CalypsoLayout { id: String::new(), ..layout() },
        CalypsoLayout { kind: None, units: CalypsoUnits::ByKind([].into()), ..layout() },
    ] {
        assert_eq!(refusal(CHR, &bad), "calypso_stated_layout_invalid", "{bad:?}");
    }
    let semicolon = CalypsoLayout { separator: b';', ..layout() };
    assert_eq!(read(CHR.replace('\t', ";").as_bytes(), &semicolon).unwrap(), read(CHR.as_bytes(), &layout()).unwrap());
    assert_eq!(refusal(CHR, &semicolon), "calypso_stated_column_missing");
}

#[test]
fn bad_tables_fail() {
    for (text, reason) in [
        ("", "truncated_file"),
        ("Sort\tFound\nEND\n", "calypso_stated_column_missing"),
        ("name\tFound\nEND\n", "calypso_stated_column_missing"),
        ("Name\tName\tFound\nEND\n", "calypso_duplicate_column"),
        ("Name\tFound\nB1\tInf\nEND\n", "calypso_bad_actual"),
        ("Name\tFound\nB1\tNaN\nEND\n", "calypso_bad_actual"),
        ("Name\tFound\nB1\t18,5\nEND\n", "calypso_bad_actual"),
        ("Name\tFound\nB1\t1e999\nEND\n", "calypso_bad_actual"),
        ("Name\tFound\n\t1.0\nEND\n", "calypso_missing_id"),
        ("Name\tFound\nB1\t1.0\t2.0\nEND\n", "calypso_more_cells_than_columns"),
        ("Name\tFound\nB1\t1.0\n", "truncated_file"),
        ("Name\tFound\nEND\nB1\t1.0\n", "calypso_text_after_end"),
    ] {
        assert_eq!(refusal(text, &small()), reason, "{text:?}");
    }
}

#[test]
fn hostile_input_and_digest() {
    let bytes = CHR.trim_end().as_bytes();
    for n in 0..bytes.len() {
        assert!(read(&bytes[..n], &layout()).is_err(), "prefix of {n} bytes was accepted");
        for b in [0u8, 0xFF, b'9', b'\n'] {
            let mut copy = bytes.to_vec();
            copy[n] = b;
            let _ = read(&copy, &layout());
        }
    }
    let mut tiny = Budget::new(Principal::Agent, &LimitRequest::default().elements(11)).unwrap();
    let options = DecodeOptions { length_unit: None, calypso_layout: Some(layout()) };
    let error = decode_dimensional_with(bytes, Some("x_chr.txt"), &options, &mut tiny).unwrap_err();
    assert_eq!(error.code(), "limit_exceeded");

    let digest = |text: &str| read(text.as_bytes(), &layout()).unwrap().canonical_digest();
    assert_eq!(digest(CHR).to_string(), "sha256:901ec307b754f7d706c36efe301a8a6b0ed089ce5a91beccd50c5b7dc227b795");
    assert_ne!(digest(CHR), digest(&CHR.replace("deg", "rad")));
    assert_ne!(digest(CHR), digest(&CHR.replace("Machine", "Station")));
}
