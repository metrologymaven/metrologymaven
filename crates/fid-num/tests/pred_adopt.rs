//! AC-1 and AC-4 of spec node KRN.NUM.PRED.ADOPT: the same words on every machine, equal to those of
//! exact rational arithmetic, and no second implementation in the workspace.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_num::pred::{selftest_outputs, PredId, SELFTEST_CASES_PER_PRED};
use fid_testkit::Sha256Hasher;

const FIXTURE: &str = include_str!("../../../fixtures/num/pred-selftest-v1/cases.txt");

#[test]
fn golden_digests() {
    let golden: Vec<&str> = FIXTURE.lines().filter(|l| !l.starts_with('#')).collect();
    let got: Vec<String> = PredId::ALL
        .into_iter()
        .map(|id| {
            let (mut h, mut n) = (Sha256Hasher::new(), 0);
            for w in selftest_outputs(id) {
                h.update(&w.to_le_bytes());
                n += 1;
            }
            assert_eq!(n, SELFTEST_CASES_PER_PRED);
            format!("{} {}", id.name(), h.finish().trim_start_matches("sha256:"))
        })
        .collect();
    assert_eq!(got, golden);
}
