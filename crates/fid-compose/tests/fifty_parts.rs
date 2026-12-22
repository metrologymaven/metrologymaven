//! The whole way of a user through the `fid` program: a CSV file of fifty parts, a data set in the order of
//! the measuring times, summary, capability indices and control chart. The expected numbers come from
//! `fixtures/rpt/stats/fifty_parts/make.py`, which computes them from the definitions and uses no code of ours.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;
#[path = "common/program.rs"]
mod program;

use common::*;
use fid_canon::CValue::{self, Null, Str};
use lab::*;
use program::Computer;
use std::path::Path;

fn fixture(name: &str) -> String {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/stats/fifty_parts");
    std::fs::read_to_string(folder.join(name)).unwrap()
}

/// The same number to twelve digits. The values have three decimals, and a spread is a small part of them, so
/// some of the sixteen digits of binary64 are gone.
fn close(what: &str, found: &CValue, expected: &CValue) {
    let found = match found {
        CValue::Num(n) => *n,
        CValue::Str(bits) => f64::from_bits(u64::from_str_radix(bits.strip_prefix("0x").unwrap(), 16).unwrap()),
        other => panic!("{what}: {other:?}"),
    };
    let Str(expected) = expected else { panic!("{what}: {expected:?}") };
    let expected: f64 = expected.parse().unwrap();
    println!("{what}: {found} | {expected}");
    assert!((found - expected).abs() <= 1e-12 * expected.abs().max(1.0), "{what}: {found} is not {expected}");
}

fn line<'a>(chart: &'a CValue, panel: &str, kind: &str) -> &'a CValue {
    let of = |l: &&CValue| at(l, &["kind"]) == &s(kind);
    at(list(chart, &[panel, "ref_lines"]).iter().find(of).unwrap(), &["value"])
}

#[test]
fn fifty_parts_from_a_file_to_a_control_chart() {
    let pc = Computer::new("fifty-parts");
    pc.create_project();
    pc.write("parts.csv", &fixture("parts.csv"));
    pc.write("map.json", &fixture("map.json"));
    let expected = fid_canon::parse(fixture("expected.json").as_bytes()).unwrap();
    let import =
        "import results-csv --source root:src/parts.csv --map root:src/map.json --source-software CMM --create-missing true";
    pc.fid(&import.split(' ').collect::<Vec<_>>());
    let def = r#"{"name":"Fifty parts","source":{"runs":"all"},"order":"run-time"}"#;
    let set = text_at(&pc.fid(&["stats", "save-dataset", "--def", def]), &["id"]).unwrap();
    let summary = pc.fid(&["stats", "compute-summary", "--dataset", &set]);
    let capability = ["stats", "compute-capability", "--dataset", &set, "--subgroup", "individuals", "--estimator"];
    let capability = pc.fid(&[&capability[..], &["mrbar_d2@1"]].concat());
    for name in ["Bore", "Flatness"] {
        let want = at(&expected, &[name]);
        let of = |all: &CValue, key: &str| {
            let of = |r: &&CValue| text_at(r, &["char"]).unwrap().ends_with(&format!("/{name}"));
            list(all, &[key]).iter().find(of).unwrap().clone()
        };
        let row = of(&summary, "summaries");
        assert_eq!(at(&row, &["n"]), at(want, &["n"]));
        for key in ["mean", "min", "max", "std_dev"] {
            close(&format!("{name} {key}"), at(&row, &[key]), at(want, &[key]));
        }
        let row = of(&capability, "indices");
        for key in ["pp", "ppk", "cp", "cpk"] {
            if at(want, &[key]) == &Null {
                assert_eq!(at(&row, &[key]), &s("NOT_APPLICABLE"));
            } else {
                close(&format!("{name} {key}"), at(&row, &[key]), at(want, &[key]));
            }
        }
        assert_eq!((at(&row, &["status"]), at(&row, &["uncertainty"])), (&s("OK"), &s("NOT_EVALUATED")));
        assert_eq!(number(&row, &["pieces"]), 50.0);
        let chart = pc.fid(&["stats", "build-control-chart", "--dataset", &set, "--char", name, "--chart", "imr"]);
        assert_eq!(at(&chart, &["order"]), &s("in the order of the times that the source states"));
        for (panel, kind, key) in [
            ("location", "CENTRE", "mean"),
            ("location", "LCL", "lcl"),
            ("location", "UCL", "ucl"),
            ("dispersion", "CENTRE", "mr_mean"),
            ("dispersion", "UCL", "mr_ucl"),
        ] {
            close(&format!("{name} {panel} {kind}"), line(&chart, panel, kind), at(want, &[key]));
        }
        assert_eq!(
            (list(&chart, &["location", "points"]).len(), list(&chart, &["dispersion", "points"]).len()),
            (50, 49)
        );
        let beyond = |panel: &str| -> Vec<f64> {
            let points = list(&chart, &[panel, "points"]).iter();
            points.filter(|p| !list(p, &["markers"]).is_empty()).map(|p| number(p, &["x"])).collect()
        };
        let want = |key: &str| -> Vec<f64> {
            list(want, &[key]).iter().map(|v| if let CValue::Num(n) = v { *n } else { panic!("{v:?}") }).collect()
        };
        assert_eq!((beyond("location"), beyond("dispersion")), (want("beyond"), want("beyond_mr")));
        let signals = beyond("location").len() + beyond("dispersion").len();
        let stable = at(&row, &["stability", "status"]);
        assert_eq!(stable, &s(if signals == 0 { "NO_SIGNAL" } else { "SIGNALS" }));
    }
}
