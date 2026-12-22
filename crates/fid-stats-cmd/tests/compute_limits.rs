//! RPT.STATS.SPC.LIM: CLI and MCP transport the same D0 command.
//! The data-set reader is a stub, per the leaf's build prompt.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_canon::{digest_bytes, parse, CValue};
use fid_stats::{CharData, DataSet, DataSetReader, Entry, StatsError};
use fid_stats_cmd::invoke::{invoke_cli, invoke_mcp, CommandError, MAX_PARAMS_BYTES};
use fid_stats_cmd::{command_defs, COMPUTE_LIMITS, MCP_COMPUTE_LIMITS};
use fid_types::Digest;

struct Reader;

impl DataSetReader for Reader {
    fn materialise(&self, id: &str) -> Result<DataSet, StatsError> {
        let csv = include_str!("../../../fixtures/rpt/stats/spc_xbar_r_25x5/values.csv");
        let count = match id {
            "full" => 125,
            "short" | "bad" => 23,
            "nineteen" => 95,
            _ => return Err(StatsError::DatasetNotFound),
        };
        let entries = csv
            .lines()
            .flat_map(|r| r.split(','))
            .take(count)
            .enumerate()
            .map(|(i, s)| Entry {
                record: format!("record-{i}"),
                piece: ("project".to_owned(), (i / 5).to_string()),
                value: if id == "bad" && i == 22 { f64::NAN } else { s.parse().unwrap() },
            })
            .collect();
        Ok(DataSet {
            digest: Digest::from_bytes([0x42; 32]),
            chars: vec![CharData { characteristic: "C1".into(), unit: "mm".into(), gaps: vec![], entries }],
        })
    }
}

fn field<'a>(value: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = value else { panic!("expected object for {key}") };
    o.get(key).unwrap()
}

fn cli(dataset: &str, chart: &str) -> Vec<u8> {
    invoke_cli(
        &Reader,
        &["compute-limits", "--dataset", dataset, "--char", "C1", "--chart", chart, "--subgroup", "fixed:5", "--json"],
    )
    .unwrap()
}

fn mcp(body: &str) -> Result<Vec<u8>, CommandError> {
    invoke_mcp(&Reader, MCP_COMPUTE_LIMITS, body.as_bytes())
}

#[test]
fn ac1_ac6_same_canonical_response_and_pinned_result_digest() {
    let bytes = cli("full", "xbar-r");
    let request = r#"{"dataset":"full","char":"C1","chart":"xbar-r","subgroup":"fixed:5"}"#;
    assert_eq!(mcp(request).unwrap(), bytes);
    assert_eq!(cli("full", "xbar-r"), bytes);
    // Independent oracle: sorted compact JSON with the hand-worked lines in the fixture README,
    // the 25 consecutive index groups, the reader digest and the 0.0.1 kernel provenance.
    // Python binary64 100 +/- 0.577 * 4 gives 97.69200000000001 and 102.30799999999999.
    // Rounding either endpoint to three decimals before hashing changes the digest.
    // Version 2 of the algorithm (D-097) changes nothing here but its own name: with the old name the
    // digest is still d7f250f070d45e2727ebd8c3e09c3c02fd31a8a74722f0b17b8405803faddcb7.
    // Check the actual package version separately so a workspace version bump is harmless.
    let CValue::Obj(mut record) = parse(&bytes).unwrap() else { panic!("expected object") };
    assert_eq!(
        record.insert("kernel_version".into(), CValue::Str("0.0.1".into())),
        Some(CValue::Str(env!("CARGO_PKG_VERSION").into()))
    );
    let canonical = fid_canon::to_canonical_bytes(&CValue::Obj(record)).unwrap();
    assert_eq!(
        digest_bytes(&canonical).to_string(),
        "sha256:ed42310bbe0e1bfefb733d27cc72f5c7bdbf90918d36f0be8a4bc173e752fbf1",
        "{}",
        String::from_utf8_lossy(&canonical)
    );
}

#[test]
fn ac2_ac3_select_other_panels_and_default_to_individuals_only_for_imr() {
    let xbar = parse(&cli("full", "xbar-s")).unwrap();
    let dispersion = field(field(&xbar, "values"), "dispersion");
    assert_eq!(field(dispersion, "ucl"), &CValue::Num(4.178));
    let result = mcp(r#"{"dataset":"full","char":"C1","chart":"imr"}"#).unwrap();
    let imr = parse(&result).unwrap();
    assert_eq!(field(&imr, "n"), &CValue::Num(1.));
    assert_eq!(field(field(field(&imr, "values"), "dispersion"), "lcl"), &CValue::Num(0.));
    assert_eq!(
        mcp(r#"{"dataset":"full","char":"C1","chart":"imr","subgroup":"fixed:5"}"#).unwrap_err().code(),
        "stats.chart_needs_individuals"
    );
}

#[test]
fn ac4_ac5_insufficient_output_includes_tail_and_no_numeric_lines() {
    for id in ["nineteen", "short"] {
        let record = parse(&cli(id, "xbar-r")).unwrap();
        assert_eq!(field(&record, "values"), &CValue::Null);
        assert_eq!(field(&record, "status"), &CValue::Str("INSUFFICIENT_DATA".into()));
        if id == "short" {
            assert_eq!(
                field(&record, "subgroups_excluded"),
                &parse(br#"[{"indices":[20,21,22],"reason":"INCOMPLETE_SUBGROUP"}]"#).unwrap()
            );
        }
    }
    let adjusted =
        mcp(r#"{"dataset":"short","char":"C1","chart":"xbar-r","subgroup":"piece:5","min_subgroups":4}"#).unwrap();
    assert_eq!(field(&parse(&adjusted).unwrap(), "status"), &CValue::Str("OK".into()));
    assert_eq!(
        adjusted,
        invoke_cli(
            &Reader,
            &[
                "compute-limits",
                "--dataset",
                "short",
                "--char",
                "C1",
                "--chart",
                "xbar-r",
                "--subgroup",
                "piece:5",
                "--min-subgroups",
                "4"
            ]
        )
        .unwrap()
    );
}

#[test]
fn nonfinite_observation_names_the_record_even_in_a_short_tail() {
    let error = mcp(r#"{"dataset":"bad","char":"C1","chart":"xbar-s","subgroup":"fixed:5"}"#).unwrap_err();
    assert_eq!(error.code(), "stats.non_finite");
    assert!(error.to_string().contains("record-22"));
}

#[test]
fn wrong_names_duplicates_invalid_sizes_and_unbounded_parameters_are_refused() {
    let defs = command_defs().unwrap();
    assert_eq!(defs.iter().filter(|d| d.id == "stats.compute_limits" && d.major == 1).count(), 1);
    assert_eq!(COMPUTE_LIMITS, "stats.compute_limits@1");
    assert_eq!(invoke_mcp(&Reader, "other", b"{}"), Err(CommandError::UnknownCommand));
    assert_eq!(mcp(&" ".repeat(MAX_PARAMS_BYTES + 1)), Err(CommandError::InputLimit));
    for bad in [
        r#"{"dataset":"full","char":"C1","chart":"imr","chart":"imr"}"#,
        r#"{"dataset":"full","char":"C1","chart":"imr","extra":1}"#,
        r#"{"dataset":"full","char":"C1","chart":"imr","min_subgroups":1.5}"#,
        r#"{"dataset":"full","char":"C1","chart":"imr","min_subgroups":4294967296}"#,
        r#"{"dataset":"full","char":"C1","chart":"imr","min_subgroups":0}"#,
        r#"{"dataset":"full","char":"C1","chart":"xbar-r","subgroup":"piece:03"}"#,
        r#"{"dataset":"full","char":"C1","chart":"unknown"}"#,
        r#"{"dataset":"full","char":"C1","chart":"xbar-r"}"#,
    ] {
        assert!(mcp(bad).is_err(), "{bad}");
    }
    assert!(invoke_cli(&Reader, &["compute-limits", "--char", "C1", "--char", "C1"]).is_err());
    assert!(invoke_cli(&Reader, &["compute-limits", "--dataset", "--json"]).is_err());
    assert!(invoke_cli(&Reader, &["compute-limits", "--json", "--json"]).is_err());
    assert_eq!(
        mcp(r#"{"dataset":"full","char":"C1","chart":"xbar-r","subgroup":"fixed:26"}"#).unwrap_err().code(),
        "stats.subgroup_size_unsupported"
    );
}
