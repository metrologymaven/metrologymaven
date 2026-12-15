//! Whether `statement.json` is the statement of the manifest beside it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_pkg::manifest::Statement;
use fid_pkg::reader::PackageReader;
use std::fs::File;

const CAP: u64 = 1 << 20;

fn open(rel: &str) -> PackageReader<File> {
    PackageReader::open(File::open(format!("{}/../../fixtures/{rel}", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap()
}

/// The statement of every golden package, which the Python reference writes, is the one of its
/// manifest; no other package's is, and neither is one with any byte changed, left out or added.
#[test]
fn only_the_statement_of_the_manifest_is_accepted() {
    let names = ["features", "points", "results", "two-signatures", "uec0", "minimal"];
    let mut statements = Vec::new();
    for name in names {
        let mut r = open(&format!("pkg/golden/{name}.zip"));
        assert_eq!(r.statement_is_for_manifest().unwrap(), Some(true), "{name}");
        statements.push(r.read_member("statement.json", CAP).unwrap().unwrap());
    }
    for (i, name) in names.iter().enumerate() {
        let r = open(&format!("pkg/golden/{name}.zip"));
        let ours = |b: &[u8]| Statement::is_for_manifest(b, r.manifest(), r.manifest_bytes());
        for (k, other) in statements.iter().enumerate() {
            // two-signatures.zip is points.zip with signatures.
            assert_eq!(ours(other), statements[i] == statements[k], "{name} {}", names[k]);
        }
        let good = &statements[i];
        // The result count, one digit here, may differ: the manifest does not hold it.
        let key = b"\"result_count\":\"";
        let count = good.windows(key.len()).position(|w| w == key).unwrap() + key.len();
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert_eq!(ours(&bad), at == count, "{name} byte {at}");
            bad.remove(at);
            assert!(!ours(&bad), "{name} without byte {at}");
        }
        for (before, ok) in [("1", true), ("0", false), (" ", false), ("99999999999999999999", false)] {
            let mut b = good.clone();
            b.splice(count..count, before.bytes());
            assert_eq!(ours(&b), ok, "{name}: {before:?} before the count");
        }
        // The largest count the writer can give, and one more.
        for (digits, ok) in [(u64::MAX.to_string(), true), ("18446744073709551616".to_string(), false)] {
            let mut b = good.clone();
            b.splice(count..=count, digits.bytes());
            assert_eq!(ours(&b), ok, "{name}: count {digits}");
        }
        assert!(!ours(&[good.as_slice(), b"\n"].concat()) && !ours(b"") && !ours(&good[..count]));
    }
}

#[test]
fn a_package_without_a_statement_or_with_a_foreign_one() {
    assert_eq!(open("troot/packages/no-statement.zip").statement_is_for_manifest().unwrap(), None);
    for name in ["swapped", "statement-short", "statement-newline", "statement-padded"] {
        let mut r = open(&format!("troot/packages/{name}.zip"));
        assert_eq!(r.statement_is_for_manifest().unwrap(), Some(false), "{name}");
    }
    assert_eq!(open("troot/packages/two-signatures.zip").statement_is_for_manifest().unwrap(), Some(true));
}
