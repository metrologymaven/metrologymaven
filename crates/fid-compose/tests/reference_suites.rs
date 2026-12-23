//! The reference suites of the repository in this program (`UNC.ORS`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{inspection, uncertainty, Composition, InProcessHost};
use fid_ors::suite::Suite;
use fid_surface::Outcome;
use std::path::{Path, PathBuf};

fn suite(dir: PathBuf) -> Suite {
    let cases: Vec<Vec<u8>> =
        std::fs::read_dir(dir.join("cases")).unwrap().map(|e| std::fs::read(e.unwrap().path()).unwrap()).collect();
    let cases: Vec<&[u8]> = cases.iter().map(Vec::as_slice).collect();
    Suite::from_json(&std::fs::read(dir.join("suite.json")).unwrap(), &cases).unwrap()
}

/// `UNC.ORS.ALN.EXACT` AC-1: `rdl.check_suite@1` has nothing to say about the exact alignments, as a
/// candidate and as an installed suite.
#[test]
fn the_exact_alignments_have_no_findings() {
    let aln = suite(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ors/aln/exact/suite"));
    for staged in [true, false] {
        let mut suites = fid_ors::SuiteStore::new();
        if staged {
            suites.stage(aln.clone()).unwrap();
        } else {
            suites.install(aln.clone()).unwrap();
        }
        let given = uncertainty::Inputs { suites, ..Default::default() };
        let given = inspection::Inputs { uncertainty: given, ..Default::default() };
        let composition = Composition::workspace().unwrap().with_inspection(given);
        let h = InProcessHost::with_host(plain_host(), PortKind::Cli, Roots::default(), composition).unwrap();
        let params = obj(&[("suite", CValue::Str(aln.handle())), ("staged", CValue::Bool(staged))]);
        let e = send(&mut tracker(h.into_transport()), "rdl.check_suite@1", params);
        assert_eq!(e.outcome, Outcome::Computed, "{e:?}");
        let CValue::Obj(report) = e.result.unwrap() else { panic!() };
        assert_eq!((&report["passed"], &report["cases"]), (&CValue::Bool(true), &CValue::Num(19.0)));
        assert_eq!(report["findings"], CValue::Arr(Vec::new()));
    }
}
