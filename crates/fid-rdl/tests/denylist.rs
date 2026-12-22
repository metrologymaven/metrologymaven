//! `UNC.RDL.LINT` AC-1, AC-2 and AC-5 against `fixtures/rdl/lint/`. AC-3 and AC-4, which need the
//! lint, are in `crates/fid-knp1-lint/tests/rdl_canary.rs`.
#![cfg(not(target_family = "wasm"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_rdl::denylist::denylist;
use fid_rdl::RdlDataset;
use std::path::PathBuf;
use std::process::Command;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rdl/lint")
}

fn records() -> Vec<RdlDataset> {
    let mut paths: Vec<_> = std::fs::read_dir(fixtures().join("records")).unwrap().map(|e| e.unwrap().path()).collect();
    paths.sort();
    paths.iter().map(|p| RdlDataset::from_json(&std::fs::read(p).unwrap()).unwrap()).collect()
}

/// AC-1, and AC-5 as far as one machine can show it: the bytes are those an independent script
/// wrote, so every platform has to give them.
#[test]
fn ac1_the_list_is_that_of_the_reference_script() {
    let mut records = records();
    let want = std::fs::read_to_string(fixtures().join("expected_denylist.json")).unwrap();
    assert_eq!(String::from_utf8(denylist(&records).unwrap()).unwrap(), want);
    records.reverse();
    records.extend(records.clone());
    assert_eq!(String::from_utf8(denylist(&records).unwrap()).unwrap(), want);
}

#[test]
fn ac2_common_values_are_left_out_and_others_are_written_in_full() {
    let CValue::Obj(o) = parse(&denylist(&records()).unwrap()).unwrap() else { panic!() };
    let strings = |v: &CValue| -> Vec<String> {
        let CValue::Arr(a) = v else { panic!() };
        a.iter().map(|s| if let CValue::Str(s) = s { s.clone() } else { panic!() }).collect()
    };
    assert_eq!(strings(&o["excluded"]), ["-0.5", "0", "0.001", "1"]);
    let CValue::Arr(values) = &o["values"] else { panic!() };
    let bits = CValue::Str(format!("0x{:016x}", 0.123_456_789_012_f64.to_bits()));
    let CValue::Obj(v) = values.iter().find(|v| matches!(v, CValue::Obj(v) if v["hex"] == bits)).unwrap() else {
        panic!()
    };
    let decimals = strings(&v["decimal"]);
    for want in ["1.2345679e-1", "1.23456789012e-1", "1.2345678901200000e-1"] {
        assert!(decimals.contains(&want.to_owned()), "{want}");
    }
    assert_eq!(decimals.len(), 10);
    // The blind record gives its ID, and neither its file nor its value.
    assert_eq!((strings(&o["ids"]).len(), strings(&o["files"]).len(), values.len()), (3, 2, 4));
}

#[test]
fn the_tool_writes_the_file_or_nothing() {
    let base = std::env::temp_dir().join(format!("fid-rdl-denylist-{}", std::process::id()));
    std::fs::create_dir_all(base.join("bad")).unwrap();
    let out = base.join("rdl-denylist.json");
    let run =
        |folder: PathBuf| Command::new(env!("CARGO_BIN_EXE_rdl-denylist")).arg(folder).arg(&out).output().unwrap();
    assert_eq!(run(base.join("bad")).status.code(), Some(2), "no records");
    std::fs::write(base.join("bad/r.json"), "{}").unwrap();
    let refused = run(base.join("bad"));
    assert_eq!(refused.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refused.stderr).contains("record_invalid"));
    assert!(!out.exists());
    assert!(run(fixtures().join("records")).status.success());
    assert_eq!(std::fs::read(&out).unwrap(), std::fs::read(fixtures().join("expected_denylist.json")).unwrap());
    std::fs::remove_dir_all(base).unwrap();
}
