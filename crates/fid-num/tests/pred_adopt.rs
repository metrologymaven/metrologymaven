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

/// AC-4: the callers have no arithmetic of their own for these predicates. A name that such code has had
/// is enough to find it; comments do not count.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn one_implementation() {
    use std::path::{Path, PathBuf};

    fn files(at: &Path, out: &mut Vec<PathBuf>) {
        if at.is_file() {
            out.push(at.to_path_buf());
            return;
        }
        for e in std::fs::read_dir(at).unwrap() {
            files(&e.unwrap().path(), out);
        }
    }
    let root = Path::new(fid_testkit::WORKSPACE_ROOT).join("crates");
    let mut all = Vec::new();
    for place in [
        "fid-fit/src",
        "fid-scan-poly/src",
        "fid-scan-mesh/src",
        "fid-geo-cad/src/tess",
        "fid-geo-cad/src/topo/trim/exact.rs",
    ] {
        files(&root.join(place), &mut all);
    }
    assert!(all.len() > 60, "{}", all.len());
    let names = [
        "two_prod",
        "two_product",
        "expansion_sum",
        "scale_expansion",
        "ORIENT2D_ERRBOUND",
        "CCW_ERRBOUND",
        "CCW_BOUND",
        "INCIRCLE_ERRBOUND",
        "INCIRCLE_BOUND",
        "incircle_filter",
        "134_217_729",
    ];
    for file in all.iter().filter(|f| f.extension().is_some_and(|e| e == "rs")) {
        let text = std::fs::read_to_string(file).unwrap();
        for (k, line) in text.lines().enumerate().filter(|(_, l)| !l.trim_start().starts_with("//")) {
            let found = names.iter().find(|n| line.contains(**n));
            assert!(found.is_none(), "{}:{}: {found:?} belongs to fid_num::pred", file.display(), k + 1);
        }
    }
    let manifest = std::fs::read_to_string(root.join("fid-scan-poly/Cargo.toml")).unwrap();
    assert!(!manifest.contains("fid-fit"));
}
