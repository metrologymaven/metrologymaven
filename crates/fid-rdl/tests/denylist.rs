//! `UNC.RDL.LINT` AC-1, AC-2 and AC-5 against `fixtures/rdl/lint/`. AC-3 and AC-4, which need the
//! lint, are in `crates/fid-knp1-lint/tests/rdl_canary.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_rdl::denylist::denylist;
use fid_rdl::RdlDataset;

// Compiled in, so that the comparison runs on wasm32 as well.
const RECORDS: [&[u8]; 3] = [
    include_bytes!("../../../fixtures/rdl/lint/records/b_plane.json"),
    include_bytes!("../../../fixtures/rdl/lint/records/g_circle.json"),
    include_bytes!("../../../fixtures/rdl/lint/records/o_sphere.json"),
];
const EXPECTED: &str = include_str!("../../../fixtures/rdl/lint/expected_denylist.json");

fn records() -> Vec<RdlDataset> {
    RECORDS.iter().map(|b| RdlDataset::from_json(b).unwrap()).collect()
}

/// AC-1, and AC-5 on each platform this runs on: the bytes are those an independent script wrote.
#[test]
fn ac1_ac5_the_list_is_that_of_the_reference_script() {
    let mut records = records();
    assert_eq!(String::from_utf8(denylist(&records).unwrap()).unwrap(), EXPECTED);
    records.reverse();
    records.extend(records.clone());
    assert_eq!(String::from_utf8(denylist(&records).unwrap()).unwrap(), EXPECTED);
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

#[cfg(not(target_family = "wasm"))]
#[test]
fn the_tool_writes_the_file_or_nothing() {
    use std::{path::PathBuf, process::Command};
    let fixtures = || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rdl/lint");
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

/// The release the program carries, beside the three invented records: every case and every reference
/// value that is not a common number.
#[test]
fn the_shipped_release_can_be_listed() {
    use fid_rdl::selftest::{open_member, open_release, Builtin, BUILTIN_RELEASE};
    let files = Builtin::open().unwrap();
    let release = open_release(BUILTIN_RELEASE, &files).unwrap();
    let records: Vec<_> = release.members().map(|(id, d)| open_member(&release, &files, id, d).unwrap()).collect();
    let text = String::from_utf8(denylist(&records).unwrap()).unwrap();
    let CValue::Obj(o) = parse(text.trim_end().as_bytes()).unwrap() else { panic!() };
    let length = |k: &str| if let CValue::Arr(a) = &o[k] { a.len() } else { panic!() };
    assert_eq!((records.len(), length("ids")), (12, 12));
    let mut listed = 0;
    for r in &records {
        assert!(text.contains(&format!("\"{}\"", r.id())));
        for output in &r.reference().outputs {
            let bits = format!("\"0x{:016x}\"", output.value_hex.bits());
            listed += usize::from(text.contains(&bits));
        }
    }
    let all: usize = records.iter().map(|r| r.reference().outputs.len()).sum();
    // The rest are zeros and other common numbers, which are in `excluded`.
    assert!(
        listed > 0 && length("values") <= listed && listed + 12 * length("excluded").max(1) >= all,
        "{listed} of {all}"
    );
}
