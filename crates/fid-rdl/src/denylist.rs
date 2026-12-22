//! The denylist of reference data for the kernel lint (spec node `UNC.RDL.LINT`, algorithm
//! `rdl.lint.denylist@1.0.0`).
//!
//! A kernel that knows the answers of its reference data passes every comparison and proves
//! nothing. So the KNP-1 lint (`KRN.NUM.LINT.DATA`) refuses kernel code that contains a dataset ID,
//! the name of an input file or a reference value. This module lists them; the matching is up to
//! the lint, and so is the schema of the file:
//!
//! - `ids`: the ID of every record. A blind record (tier B) gives its ID and nothing else.
//! - `files`: the names of the input files, which are the hexadecimal digests of their content.
//! - `values`: every reference value, as correctly rounded decimals of [`DIGITS`] significant digits
//!   (`1.2345679e-1`; two that are the same text are listed once) and as the bits of the double.
//!   The sign is kept; the lint compares magnitudes.
//! - `excluded`: the values that any code may have (REQ-002): 0, ±0.5, ±1, ±2 and the powers of ten
//!   from 1e-12 to 1e12, with either sign.
//! - `version` (1) and `digest`, the SHA-256 of the RFC 8785 form of all the rest.
//!
//! Everything is sorted and listed once. The lint compares bits, so a value that is short but not
//! excluded, such as 0.25, makes every `0.25` in the kernel a finding; a dataset should not have
//! such a reference value.
//!
//! **Not for publication as it is**: a record that may only be referred to
//! (`visibility: reference_only`) has its values in the list too.

use crate::record::{obj, RdlDataset, Tier};
use fid_canon::{digest_bytes, to_canonical_bytes, CValue};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

/// The algorithm, with its version.
pub const ALGORITHM: &str = "rdl.lint.denylist@1.0.0";
/// The version of the file.
pub const VERSION: u8 = 1;
/// The significant digits a value is written with.
pub const DIGITS: RangeInclusive<usize> = 8..=17;

/// `record_invalid{id}`: the canonical form of the list could not be written. The records
/// themselves are valid, because [`RdlDataset`] is only built from a valid one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoCanonicalForm;

/// Whether `v` is a value any code may contain (REQ-002).
fn is_common(v: f64) -> bool {
    // The literals are the doubles nearest to the powers of ten, as they are in any other code.
    const COMMON: [f64; 28] = [
        0.0, 0.5, 2.0, 1e-12, 1e-11, 1e-10, 1e-9, 1e-8, 1e-7, 1e-6, 1e-5, 1e-4, 1e-3, 1e-2, 1e-1, 1.0, 1e1, 1e2, 1e3,
        1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12,
    ];
    COMMON.contains(&v.abs())
}

fn list(items: impl IntoIterator<Item = String>) -> CValue {
    CValue::Arr(items.into_iter().map(CValue::Str).collect())
}

/// The bytes of `rdl-denylist.json` for `records`, in RFC 8785 form with a newline at the end. The
/// order of the records does not matter.
pub fn denylist<'a>(records: impl IntoIterator<Item = &'a RdlDataset>) -> Result<Vec<u8>, NoCanonicalForm> {
    let (mut ids, mut files, mut excluded) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut values = BTreeMap::new();
    for r in records {
        ids.insert(r.id().to_owned());
        if r.tier() == Tier::B {
            continue;
        }
        for input in r.inputs() {
            let digest = input.digest.as_str();
            files.insert(digest.strip_prefix("sha256:").unwrap_or(digest).to_owned());
        }
        for output in &r.reference().outputs {
            let v = output.value_hex.value();
            if is_common(v) {
                excluded.insert(format!("{v}"));
            } else {
                let decimals: BTreeSet<String> = DIGITS.map(|n| format!("{v:.*e}", n - 1)).collect();
                values.insert(format!("0x{:016x}", v.to_bits()), decimals);
            }
        }
    }
    let values = values.into_iter().map(|(hex, decimal)| obj([("decimal", list(decimal)), ("hex", CValue::Str(hex))]));
    let mut o = BTreeMap::from([
        ("excluded".to_owned(), list(excluded)),
        ("files".to_owned(), list(files)),
        ("ids".to_owned(), list(ids)),
        ("values".to_owned(), CValue::Arr(values.collect())),
        ("version".to_owned(), CValue::Num(f64::from(VERSION))),
    ]);
    let covered = to_canonical_bytes(&CValue::Obj(o.clone())).map_err(|_| NoCanonicalForm)?;
    let digest = Digest::from_bytes(digest_bytes(&covered).0);
    o.insert("digest".to_owned(), CValue::Str(digest.as_str().to_owned()));
    let mut bytes = to_canonical_bytes(&CValue::Obj(o)).map_err(|_| NoCanonicalForm)?;
    bytes.push(b'\n');
    Ok(bytes)
}
