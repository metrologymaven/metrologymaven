//! KRN.MAN.ASM through the shim: the reference build answers the golden calls of every
//! registered algorithm, stdout and exit code to the byte.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg(not(feature = "test-algorithms"))]

use fid_kernel_wasm::shim::{reference_table, respond};

#[test]
fn golden_calls_through_the_shim() {
    let table = reference_table().unwrap();
    assert_eq!(table.ids(), fid_kernel::table().unwrap().ids());
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/man/asm/golden-v1.txt");
    let text = std::fs::read_to_string(path).unwrap();
    let mut asked = Vec::new();
    for row in text.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = row.split('\t').collect();
        let (code, out) = respond(Some(&table), f[2].as_bytes());
        assert_eq!((code.to_string().as_str(), String::from_utf8(out).unwrap().as_str()), (f[3], f[4]), "{}", f[0]);
        asked.push(f[2].to_owned());
    }
    for id in table.ids() {
        assert!(asked.iter().any(|c| c.contains(&format!("\"{id}\""))), "no golden call of {id}");
    }
}
