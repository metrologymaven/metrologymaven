//! No public document gives column names, separator or units of this table. Those used here are
//! invented, as a caller could state them.

use crate::{failure, key};
use fid_io_reg::{Budget, IoError, LimitRequest, Principal};
use fid_io_vendor_dim::{
    decode_dimensional_with, CalypsoFeatureLayout, CalypsoFeatureUnits, CalypsoHeaderLayout, CalypsoLayout,
    CalypsoLimits, CalypsoUnits, DecodeOptions, DimDocument, DimError, DimFormat, FeatureRole, LengthUnit, Quantity,
    RecordStatus, TableUnit, TranscribedTable, UncertaintyClaim,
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
    let options = DecodeOptions::with_calypso_layout(layout.clone());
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
    let options = DecodeOptions::with_calypso_layout(layout());
    let error = decode_dimensional_with(bytes, Some("x_chr.txt"), &options, &mut tiny).unwrap_err();
    assert_eq!(error.code(), "limit_exceeded");

    let digest = |text: &str| read(text.as_bytes(), &layout()).unwrap().canonical_digest();
    assert_eq!(digest(CHR).to_string(), "sha256:901ec307b754f7d706c36efe301a8a6b0ed089ce5a91beccd50c5b7dc227b795");
    assert_ne!(digest(CHR), digest(&CHR.replace("deg", "rad")));
    assert_ne!(digest(CHR), digest(&CHR.replace("Machine", "Station")));
}

const FET: &str = concat!(
    "Feature\tKind\tX\tY\tZ\tI\tJ\tK\tNX\tNY\tNZ\tDiam\tUnit\tExtraCol\n",
    "Bore1\tCircle\t10.500\t-20.250\t3.125\t0.000\t2.000\t0.000\t\t\t\t8.750\tmm\tignore1\n",
    "Edge1\tLine\t1.000\t2.000\t3.000\t1.0\t0.0\t0.0\t0.0\t0.0\t1.0\t\tin\tignore2\n",
    "END\n",
);

fn fet_layout() -> CalypsoFeatureLayout {
    CalypsoFeatureLayout {
        separator: b'\t',
        label: "Feature".into(),
        x: "X".into(),
        y: "Y".into(),
        z: "Z".into(),
        units: CalypsoFeatureUnits::Column("Unit".into()),
        role: FeatureRole::Actual,
        kind: Some("Kind".into()),
        direction: Some(["I".into(), "J".into(), "K".into()]),
        normal: Some(["NX".into(), "NY".into(), "NZ".into()]),
        diameter: Some("Diam".into()),
    }
}

fn read_fet(bytes: &[u8], layout: &CalypsoFeatureLayout) -> Result<TranscribedTable, DimError> {
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default()).unwrap();
    let options = DecodeOptions::with_calypso_feature_layout(layout.clone());
    match decode_dimensional_with(bytes, Some("part_fet.txt"), &options, &mut budget)? {
        DimDocument::Transcribed(t) => Ok(t),
        other => panic!("expected a table, got {other:?}"),
    }
}

fn fet_refusal(text: &str, layout: &CalypsoFeatureLayout) -> &'static str {
    match read_fet(text.as_bytes(), layout).unwrap_err() {
        DimError::Io(IoError::Malformed { reason, .. }) => reason,
        DimError::UnsupportedVariant { variant, .. } => variant,
        e => e.code(),
    }
}

#[test]
fn chr_retains_written_lexical_values_and_neutralizes_control_chars() {
    let t = read(CHR.as_bytes(), &layout()).unwrap();
    let bore = &t.characteristics[0];
    assert_eq!(bore.lexical_values.get("actual"), Some(&key("18.5")));
    assert_eq!(bore.lexical_values.get("nominal"), Some(&key("18.25")));
    assert_eq!(bore.lexical_values.get("upper_tol"), Some(&key("0.375")));
    assert_eq!(bore.lexical_values.get("lower_tol"), Some(&key("-0.125")));
    assert_eq!(bore.lexical_values.get("unit"), Some(&key("mm")));

    // C6: ANSI/control/Bidi sequences inside untrusted unit/id cells are neutralized on display.
    let hostile = "Name\tFound\tScale\n\x1b[31mBore\u{202e}X\t18.500\tmm\x07\nEND\n";
    let t =
        read(hostile.as_bytes(), &CalypsoLayout { units: CalypsoUnits::Column("Scale".into()), ..small() }).unwrap();
    let disp = t.characteristics[0].id.as_display().to_string();
    assert!(!disp.contains('\x1b') && !disp.contains('\u{202e}'), "untrusted control leaked: {disp}");
    let udisp = t.characteristics[0].lexical_values["unit"].as_display().to_string();
    assert!(!udisp.contains('\x07'), "untrusted bell leaked: {udisp}");
}

#[test]
fn feature_table_decodes_caller_stated_layout_as_non_kernel_transcribed() {
    // Missing layout returns exact UnsupportedVariant("calypso_feature_table").
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default()).unwrap();
    let err = decode_dimensional_with(FET.as_bytes(), Some("part_fet.txt"), &DecodeOptions::default(), &mut budget);
    assert_eq!(
        err,
        Err(DimError::UnsupportedVariant { format: DimFormat::ZeissCalypsoTable, variant: "calypso_feature_table" })
    );

    let t = read_fet(FET.as_bytes(), &fet_layout()).unwrap();
    assert_eq!((t.status, t.uncertainty_claim), (RecordStatus::Transcribed, UncertaintyClaim::Uec0));
    assert_eq!(t.metadata.get("layout"), Some(&key("stated by the caller, not by the file")));
    assert_eq!(
        t.metadata.get("geometry_origin"),
        Some(&key("transcribed vendor-fitted feature; not a kernel value of record"))
    );
    assert_eq!(t.skipped.get(&key("ExtraCol")), Some(&1));
    assert!(t.header_entries.is_empty());
    assert_eq!(t.features.len(), 2);

    let bore = &t.features[0];
    assert_eq!((&bore.label, &bore.kind, bore.role), (&key("Bore1"), &key("Circle"), FeatureRole::Actual));
    assert_eq!(bore.position_m, [0.0105, -0.02025, 0.003125]);
    // Direction stored as written (length 2.0, NOT silently normalized).
    assert_eq!(bore.direction, Some([0.0, 2.0, 0.0]));
    assert_eq!(bore.normal, None);
    assert_eq!(bore.diameter_m, Some(0.00875));
    assert_eq!(bore.lexical_values.get("x"), Some(&key("10.500")));
    assert_eq!(bore.lexical_values.get("y"), Some(&key("-20.250")));
    assert_eq!(bore.lexical_values.get("z"), Some(&key("3.125")));
    assert_eq!(bore.lexical_values.get("j"), Some(&key("2.000")));
    assert_eq!(bore.lexical_values.get("diameter"), Some(&key("8.750")));
    assert_eq!(bore.lexical_values.get("unit"), Some(&key("mm")));

    let edge = &t.features[1];
    assert_eq!(edge.position_m, [0.0254, 0.0508, 0.0762]);
    assert_eq!(edge.direction, Some([1.0, 0.0, 0.0]));
    assert_eq!(edge.normal, Some([0.0, 0.0, 1.0]));
    assert_eq!(edge.diameter_m, None);

    // Fixed LengthUnit layout works when unit column is omitted.
    let fixed = CalypsoFeatureLayout {
        units: CalypsoFeatureUnits::Fixed(LengthUnit::Mm),
        role: FeatureRole::Nominal,
        ..fet_layout()
    };
    let tf = read_fet(FET.as_bytes(), &fixed).unwrap();
    assert_eq!(tf.features[0].role, FeatureRole::Nominal);
    assert_eq!(tf.features[1].position_m, [0.001, 0.002, 0.003]);
    assert_eq!(tf.skipped.get(&key("Unit")), Some(&1));

    // Masked 99999 row is skipped and tallied.
    let masked = FET.replace(
        "END\n",
        "M1\tCircle\t99999\t1\t2\t0\t0\t1\t\t\t\t5\tmm\tx\nM2\tCircle\t1\t2\t3\t0\t0\t1\t\t\t\t99999\tdeg\tx\nEND\n",
    );
    let tm = read_fet(masked.as_bytes(), &fet_layout()).unwrap();
    assert_eq!((tm.features.len(), tm.skipped.get(&key("masked_row"))), (2, Some(&2)));

    // Digest is deterministic, independently pinned, and sensitive to feature changes.
    let d1 = t.canonical_digest();
    let d2 = read_fet(FET.as_bytes(), &fet_layout()).unwrap().canonical_digest();
    assert_eq!(d1, d2);
    assert_eq!(d1.to_string(), "sha256:1b36206ae7bc3cfd40f51909a5d9490060345ccf8e046c10a1f6037aeabe1fac");
    assert_ne!(d1, tf.canonical_digest());

    // Hostile prefix truncation & single-byte mutations never panic.
    let bytes = FET.trim_end().as_bytes();
    for n in 0..bytes.len() {
        assert!(read_fet(&bytes[..n], &fet_layout()).is_err(), "FET prefix of {n} bytes accepted");
        for b in [0u8, 0xFF, b'9', b'\n'] {
            let mut copy = bytes.to_vec();
            copy[n] = b;
            let _ = read_fet(&copy, &fet_layout());
        }
    }
}

#[test]
fn feature_table_invalid_layouts_bad_rows_and_budgets_fail_closed() {
    for bad in [
        CalypsoFeatureLayout { separator: b'a', ..fet_layout() },
        CalypsoFeatureLayout { separator: b'.', ..fet_layout() },
        CalypsoFeatureLayout { label: String::new(), ..fet_layout() },
        CalypsoFeatureLayout { x: " X ".into(), ..fet_layout() },
        CalypsoFeatureLayout { y: "X".into(), ..fet_layout() },
        CalypsoFeatureLayout { diameter: Some("Z".into()), ..fet_layout() },
        CalypsoFeatureLayout { direction: Some(["I".into(), "I".into(), "K".into()]), ..fet_layout() },
    ] {
        assert_eq!(fet_refusal(FET, &bad), "calypso_stated_feature_layout_invalid", "{bad:?}");
    }

    let simple = CalypsoFeatureLayout {
        separator: b'\t',
        label: "F".into(),
        x: "X".into(),
        y: "Y".into(),
        z: "Z".into(),
        units: CalypsoFeatureUnits::Column("U".into()),
        role: FeatureRole::Actual,
        kind: None,
        direction: Some(["I".into(), "J".into(), "K".into()]),
        normal: None,
        diameter: None,
    };
    for (text, reason) in [
        ("", "truncated_file"),
        ("F\tX\tY\tZ\tI\tJ\tK\tU\nP1\t1\t2\t3\t0\t0\t1\tmm\n", "truncated_file"),
        ("F\tX\tY\tZ\tI\tJ\tK\tU\nEND\nP1\t1\t2\t3\t0\t0\t1\tmm\n", "calypso_text_after_end"),
        ("F\tX\tY\tZ\tI\tJ\tK\tU\nP1\t1\t2\t3\t0\t0\t1\tmm\textra\nEND\n", "calypso_more_cells_than_columns"),
        ("F\tX\tY\tZ\tI\tJ\tK\tU\nP1\t1\t2\t3\t0\t0\t1\t\nEND\n", "calypso_missing_length_unit"),
        ("F\tX\tY\tZ\tI\tJ\tK\tU\nP1\t1\t2\t3\t0\t0\t1\tdeg\nEND\n", "calypso_non_length_unit"),
        ("F\tX\tY\tZ\tI\tJ\tK\tU\nP1\t1\t2\t3\t0\t0\t1\tfurlong\nEND\n", "calypso_unknown_length_unit"),
        ("F\tX\tY\tZ\tI\tJ\tK\tU\nP1\t1\t2\t\t0\t0\t1\tmm\nEND\n", "calypso_missing_coordinate"),
        ("F\tX\tY\tZ\tI\tJ\tK\tU\nP1\t1\t2\t3\t0\t0\t\tmm\nEND\n", "calypso_incomplete_direction"),
        ("F\tX\tY\tZ\tI\tJ\tK\tU\n\t1\t2\t3\t0\t0\t1\tmm\nEND\n", "calypso_missing_label"),
        ("F\tX\tY\tZ\tI\tJ\tK\tU\nP1\t1,5\t2\t3\t0\t0\t1\tmm\nEND\n", "calypso_bad_coordinate"),
        ("F\tX\tY\tZ\tI\tJ\tK\tU\nP1\tNaN\t2\t3\t0\t0\t1\tmm\nEND\n", "calypso_bad_coordinate"),
    ] {
        assert_eq!(fet_refusal(text, &simple), reason, "{text:?}");
    }

    // Budget limits (bytes, elements, alloc) enforced.
    let opts = DecodeOptions::with_calypso_feature_layout(fet_layout());
    for req in
        [LimitRequest::default().bytes(10), LimitRequest::default().elements(5), LimitRequest::default().alloc(32)]
    {
        let mut b = Budget::new(Principal::Agent, &req).unwrap();
        let err = decode_dimensional_with(FET.as_bytes(), Some("x_fet.txt"), &opts, &mut b).unwrap_err();
        assert_eq!(err.code(), "limit_exceeded");
    }
}

const HDR_A: &str = "PlanId\tPartNb\tOperator\tIgnored\nP-100\tSN-001\tAlice\tX\nEND\n";
const HDR_B: &str = "PlanId\tPartNb\tOperator\tIgnored\nP-100\tSN-002\tAlice\tX\nEND\n";

fn hdr_layout() -> CalypsoHeaderLayout {
    CalypsoHeaderLayout { separator: b'\t', columns: vec!["PlanId".into(), "PartNb".into(), "Operator".into()] }
}

fn read_hdr(bytes: &[u8], layout: &CalypsoHeaderLayout) -> Result<TranscribedTable, DimError> {
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default()).unwrap();
    let options = DecodeOptions::with_calypso_header_layout(layout.clone());
    match decode_dimensional_with(bytes, Some("part_hdr.txt"), &options, &mut budget)? {
        DimDocument::Transcribed(t) => Ok(t),
        other => panic!("expected a table, got {other:?}"),
    }
}

fn hdr_refusal(text: &str, layout: &CalypsoHeaderLayout) -> &'static str {
    match read_hdr(text.as_bytes(), layout).unwrap_err() {
        DimError::Io(IoError::Malformed { reason, .. }) => reason,
        DimError::UnsupportedVariant { variant, .. } => variant,
        e => e.code(),
    }
}

#[test]
fn header_table_decodes_verbatim_entries_and_distinct_files_never_collide() {
    // Missing layout returns exact UnsupportedVariant("calypso_header_table").
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default()).unwrap();
    let err = decode_dimensional_with(HDR_A.as_bytes(), Some("part_hdr.txt"), &DecodeOptions::default(), &mut budget);
    assert_eq!(
        err,
        Err(DimError::UnsupportedVariant { format: DimFormat::ZeissCalypsoTable, variant: "calypso_header_table" })
    );

    let ta = read_hdr(HDR_A.as_bytes(), &hdr_layout()).unwrap();
    let tb = read_hdr(HDR_B.as_bytes(), &hdr_layout()).unwrap();
    assert_eq!((ta.status, ta.uncertainty_claim), (RecordStatus::Transcribed, UncertaintyClaim::Uec0));
    assert_eq!(ta.metadata.get("layout"), Some(&key("stated by the caller, not by the file")));
    assert_eq!(ta.skipped.get(&key("Ignored")), Some(&1));
    assert_eq!(
        ta.header_entries,
        vec![(key("PlanId"), key("P-100")), (key("PartNb"), key("SN-001")), (key("Operator"), key("Alice"))]
    );

    // Distinct *_hdr.txt files NEVER collide, match pinned D0 digests, and NEVER collide with empty *_chr.txt!
    assert_eq!(
        ta.canonical_digest().to_string(),
        "sha256:dc2ccd8fcf2269885ffc0227fc4d119646d51bde50b998fcb1b4ba7c07a423a8"
    );
    assert_eq!(
        tb.canonical_digest().to_string(),
        "sha256:da3e74fd063182f9af1e5745f3fc37e106f2f6e6a467f522d482ace01b130601"
    );
    assert_ne!(ta.canonical_digest(), tb.canonical_digest());
    let empty_chr = read(b"Name\tFound\nEND\n", &small()).unwrap();
    assert!(empty_chr.header_entries.is_empty());
    assert_ne!(ta.canonical_digest(), empty_chr.canonical_digest());

    // Hostile prefix truncation & single-byte mutations never panic.
    let bytes = HDR_A.trim_end().as_bytes();
    for n in 0..bytes.len() {
        assert!(read_hdr(&bytes[..n], &hdr_layout()).is_err(), "HDR prefix of {n} bytes accepted");
        for b in [0u8, 0xFF, b'9', b'\n'] {
            let mut copy = bytes.to_vec();
            copy[n] = b;
            let _ = read_hdr(&copy, &hdr_layout());
        }
    }

    // Multi-row *_hdr.txt preserves all rows in file order without overwriting.
    let multi = "PlanId\tPartNb\tOperator\nP-100\tSN-001\tAlice\nP-100\tSN-002\tBob\nEND\n";
    let tm = read_hdr(multi.as_bytes(), &hdr_layout()).unwrap();
    assert_eq!(tm.header_entries.len(), 6);
    assert_eq!(tm.header_entries[4], (key("PartNb"), key("SN-002")));
    assert_ne!(tm.canonical_digest(), ta.canonical_digest());

    // C6: ANSI/Bidi sequences inside header values are neutralized on display.
    let evil_hdr = "PlanId\tPartNb\tOperator\nP-1\t\x1b[31m99999\u{202e}\t=HYPERLINK(\"x\")\nEND\n";
    let te = read_hdr(evil_hdr.as_bytes(), &hdr_layout()).unwrap();
    let val_disp = te.header_entries[1].1.as_display().to_string();
    assert!(!val_disp.contains('\x1b') && !val_disp.contains('\u{202e}'));
    assert!(val_disp.contains("99999"), "99999 in header cell is preserved verbatim");
}

#[test]
fn header_table_invalid_layouts_empty_rows_and_budgets_fail_closed() {
    for bad in [
        CalypsoHeaderLayout { separator: b'9', columns: vec!["PlanId".into()] },
        CalypsoHeaderLayout { separator: b'\t', columns: vec![] },
        CalypsoHeaderLayout { separator: b'\t', columns: vec![String::new()] },
        CalypsoHeaderLayout { separator: b'\t', columns: vec![" PlanId ".into()] },
        CalypsoHeaderLayout { separator: b'\t', columns: vec!["PlanId".into(), "PlanId".into()] },
    ] {
        assert_eq!(hdr_refusal(HDR_A, &bad), "calypso_stated_header_layout_invalid", "{bad:?}");
    }

    for (text, reason) in [
        ("", "truncated_file"),
        // 0 data rows MUST fail closed with TruncatedFile so empty *_hdr.txt never collides!
        ("PlanId\tPartNb\tOperator\nEND\n", "truncated_file"),
        ("PlanId\tPartNb\tOperator\nP-1\tS-1\tOp\n", "truncated_file"),
        ("PlanId\tPartNb\tOperator\nP-1\tS-1\tOp\nEND\nextra\n", "calypso_text_after_end"),
        ("PlanId\tPartNb\tOperator\nP-1\tS-1\tOp\ttoo_many\nEND\n", "calypso_more_cells_than_columns"),
        ("PlanId\tPartNb\nP-1\tS-1\nEND\n", "calypso_stated_column_missing"),
        ("PlanId\tPlanId\tPartNb\tOperator\nP-1\tP-1\tS-1\tOp\nEND\n", "calypso_duplicate_column"),
    ] {
        assert_eq!(hdr_refusal(text, &hdr_layout()), reason, "{text:?}");
    }

    let opts = DecodeOptions::with_calypso_header_layout(hdr_layout());
    for req in
        [LimitRequest::default().bytes(8), LimitRequest::default().elements(4), LimitRequest::default().alloc(32)]
    {
        let mut b = Budget::new(Principal::Agent, &req).unwrap();
        let err = decode_dimensional_with(HDR_A.as_bytes(), Some("x_hdr.txt"), &opts, &mut b).unwrap_err();
        assert_eq!(err.code(), "limit_exceeded");
    }
}

#[test]
fn huge_invalid_unit_cell_and_tally_respect_tight_alloc_budget() {
    // Regression: `units::unit_word` must NOT allocate uncharged heap memory on huge unit cells,
    // and `text::tally` must charge alloc before allocating `UntrustedText`.
    let huge_unit = "x".repeat(4096);
    let table_with_huge_unit = format!("Name\tFound\tScale\nB1\t1.0\t{huge_unit}\nEND\n");
    let layout = CalypsoLayout { units: CalypsoUnits::Column("Scale".into()), ..small() };
    let opts = DecodeOptions::with_calypso_layout(layout);
    let mut tight = Budget::new(Principal::Agent, &LimitRequest::default().alloc(256)).unwrap();
    let err =
        decode_dimensional_with(table_with_huge_unit.as_bytes(), Some("x_chr.txt"), &opts, &mut tight).unwrap_err();
    assert_eq!(err.code(), "limit_exceeded");

    // Tight alloc budget fails inside `tally` on an unstated column before allocation.
    let unstated = "Name\tFound\tLongUnstatedColumnNameForTallyBudgetTest\nB1\t1.0\tx\nEND\n";
    let opts_small = DecodeOptions::with_calypso_layout(small());
    let mut tiny = Budget::new(Principal::Agent, &LimitRequest::default().alloc(32)).unwrap();
    let err = decode_dimensional_with(unstated.as_bytes(), Some("x_chr.txt"), &opts_small, &mut tiny).unwrap_err();
    assert_eq!(err.code(), "limit_exceeded");
}

#[test]
fn header_table_wide_header_short_rows_is_linear_and_exact() {
    // FIX-1 regression: 20,000 header columns x 20,000 short rows must NOT execute O(rows * cols)
    // iterations (previously ~12s); must decode in linear time with exact entries and budgets.
    let mut wide = String::with_capacity(96 * 1024);
    wide.push_str("PlanId");
    for _ in 0..19_998 {
        wide.push('\t');
    }
    wide.push_str("\tOperator\n");
    for _ in 0..20_000 {
        wide.push_str("P-1\n");
    }
    wide.push_str("P-2");
    for _ in 0..19_999 {
        wide.push('\t');
    }
    wide.push_str("Alice\nEND\n");

    let layout = CalypsoHeaderLayout { separator: b'\t', columns: vec!["PlanId".into(), "Operator".into()] };
    let opts = DecodeOptions::with_calypso_header_layout(layout);
    let mut budget = Budget::new(Principal::Human, &LimitRequest::default()).unwrap();
    let start = std::time::Instant::now();
    let doc = decode_dimensional_with(wide.as_bytes(), Some("wide_hdr.txt"), &opts, &mut budget).unwrap();
    let elapsed = start.elapsed();
    let DimDocument::Transcribed(t) = doc else { panic!("expected TranscribedTable") };

    assert!(elapsed < std::time::Duration::from_secs(2), "wide *_hdr.txt took too long: {elapsed:?}");
    assert_eq!(t.header_entries.len(), 20_001 * 2);
    assert_eq!(t.header_entries[0], (key("PlanId"), key("P-1")));
    assert_eq!(t.header_entries[1], (key("Operator"), key("")));
    assert_eq!(t.header_entries[40_000], (key("PlanId"), key("P-2")));
    assert_eq!(t.header_entries[40_001], (key("Operator"), key("Alice")));
    // Header line (1) + 20,000 header cols + 20,001 data lines + END (1) + 40,002 entries = 80,005 elements.
    assert_eq!(budget.elements_used(), 80_005);

    // Non-contiguous stated columns preserve header column order and fill short rows with "".
    let sparse_hdr = "A\tB\tC\tD\tE\n1\t2\t3\t4\t5\n10\t20\nEND\n";
    let sparse_layout = CalypsoHeaderLayout { separator: b'\t', columns: vec!["E".into(), "B".into()] };
    let ts = read_hdr(sparse_hdr.as_bytes(), &sparse_layout).unwrap();
    assert_eq!(
        ts.header_entries,
        vec![(key("B"), key("2")), (key("E"), key("5")), (key("B"), key("20")), (key("E"), key(""))]
    );
}

#[test]
fn blank_line_flood_hits_element_budget_across_chr_fet_and_hdr() {
    let blanks = "\n".repeat(10_000);

    // chr: blank lines between header and data
    let chr_flood = format!("Name\tFound\n{blanks}B1\t1.0\nEND\n");
    let mut b = Budget::new(Principal::Agent, &LimitRequest::default().elements(50)).unwrap();
    let err = decode_dimensional_with(
        chr_flood.as_bytes(),
        Some("x_chr.txt"),
        &DecodeOptions::with_calypso_layout(small()),
        &mut b,
    )
    .unwrap_err();
    assert_eq!(err.code(), "limit_exceeded");

    // fet: blank lines between header and data
    let fet_flood = format!(
        "Feature\tKind\tX\tY\tZ\tI\tJ\tK\tNX\tNY\tNZ\tDiam\tUnit\tExtraCol\n\
         {blanks}Bore1\tCircle\t1\t2\t3\t0\t0\t1\t\t\t\t5\tmm\tx\nEND\n"
    );
    let mut b = Budget::new(Principal::Agent, &LimitRequest::default().elements(50)).unwrap();
    let err = decode_dimensional_with(
        fet_flood.as_bytes(),
        Some("x_fet.txt"),
        &DecodeOptions::with_calypso_feature_layout(fet_layout()),
        &mut b,
    )
    .unwrap_err();
    assert_eq!(err.code(), "limit_exceeded");

    // hdr: blank lines between header and data, plus trailing blanks after END
    for hdr_flood in [
        format!("PlanId\tPartNb\tOperator\n{blanks}P-1\tS-1\tOp\nEND\n"),
        format!("PlanId\tPartNb\tOperator\nP-1\tS-1\tOp\nEND\n{blanks}"),
    ] {
        let mut b = Budget::new(Principal::Agent, &LimitRequest::default().elements(50)).unwrap();
        let err = decode_dimensional_with(
            hdr_flood.as_bytes(),
            Some("x_hdr.txt"),
            &DecodeOptions::with_calypso_header_layout(hdr_layout()),
            &mut b,
        )
        .unwrap_err();
        assert_eq!(err.code(), "limit_exceeded");
    }
}
