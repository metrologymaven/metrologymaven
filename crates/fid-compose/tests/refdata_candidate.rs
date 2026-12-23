//! The candidate of reference data in `data/rdl/`, which waits for a person to review and freeze it:
//! this program can read all of it, its own fits agree with it where they answer, and nobody has frozen it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{inspection, uncertainty, Composition, InProcessHost};
use fid_fit::contract::{FitParams, PointsView};
use fid_kci::{AlgorithmId, KernelAlgorithm as _};
use fid_kernel::fits::{call, FITS};
use fid_rdl::freeze::{is_candidate_name, make_release, FreezeInputs, FrozenReleases};
use fid_rdl::selftest::{open_release, run, Answer, ReleaseFiles, SelfTestKernel, Verdict, ANSWERED, STATED_REFUSALS};
use fid_surface::Outcome;
use fid_types::Digest;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const NAME: &str = "rdl-release-0.1.0-candidate.1";

fn candidate() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/rdl/candidate-0.1.0")
}

struct Files(PathBuf);

impl ReleaseFiles for Files {
    fn read(&self, path: &str, limit: usize) -> Result<Vec<u8>, String> {
        let bytes = std::fs::read(self.0.join(path)).map_err(|e| e.to_string())?;
        if bytes.len() > limit {
            return Err("too large".into());
        }
        Ok(bytes)
    }
}

/// Every file is there and has its digest, so a person who agrees can freeze it as it is. This
/// computes the release and stores nothing.
#[test]
fn it_is_complete_and_can_be_frozen() {
    let files = Files(candidate().join("release"));
    let release = open_release(NAME, &files).unwrap();
    assert!(is_candidate_name(release.name()));
    let inputs = FreezeInputs {
        files: &files,
        selection: std::fs::read(candidate().join("selection.txt")).unwrap(),
        frozen: &FrozenReleases::default(),
        supplied: Vec::new(),
        cancelled: &|| false,
    };
    let would_be = make_release(&inputs, "rdl-release-0.1.0", release.suite_digest()).unwrap();
    assert_eq!(would_be.release.members_digest(), release.members_digest());
    assert_eq!(make_release(&inputs, NAME, release.suite_digest()).unwrap_err().code(), "candidate_name");
    // The sheet has the digest to give and those that come out.
    let sheet = std::fs::read_to_string(candidate().join("REVIEW.md")).unwrap();
    assert!(sheet.contains(&format!("--source-digest {}", release.suite_digest().as_str())));
    assert!(sheet.contains(&format!("--result-digest {}", would_be.release.suite_digest().as_str())));
    // Nothing else is in the directory, such as a release somebody has frozen.
    let mut names: Vec<_> =
        std::fs::read_dir(candidate()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["DATASETS.md", "REVIEW.md", "oracle.json", "release", "selection.txt"]);
}

/// The numbers of `REVIEW.md` on the fits: 59 and 5, 5e-13 m and 5e-12 rad.
#[test]
fn the_kernel_of_this_program_against_it() {
    let files: Arc<dyn ReleaseFiles + Send + Sync> = Arc::new(Files(candidate().join("release")));
    let given = uncertainty::Inputs { releases: vec![(NAME.into(), files)], ..Default::default() };
    let given = inspection::Inputs { uncertainty: given, ..Default::default() };
    let composition = Composition::workspace().unwrap().with_inspection(given);
    let h = InProcessHost::with_host(plain_host(), PortKind::Cli, Roots::default(), composition).unwrap();
    let mut t = tracker(h.into_transport());
    let command = fid_types::CommandId::parse("rdl.run_selftest@1").unwrap();
    let params = obj(&[("release", CValue::Str(NAME.into()))]);
    let id = t.submit_dry_run(command, params, std::time::Duration::from_secs(600)).unwrap();
    t.pump(&mut ());
    let e = t.take(id).unwrap().envelope;
    assert_eq!(e.outcome, Outcome::DryRun, "{e:?}");
    // A dry run answers with the events a real run would commit.
    let CValue::Obj(events) = e.result.unwrap() else { panic!() };
    let CValue::Arr(events) = &events["events"] else { panic!() };
    let [CValue::Obj(event)] = events.as_slice() else { panic!() };
    let CValue::Obj(record) = &event["body"] else { panic!() };
    let CValue::Obj(summary) = &record["summary"] else { panic!() };
    let counts = ["passed", "failed", "not_applicable", "refused_as_stated"].map(|k| summary[k].clone());
    let CValue::Arr(cases) = &record["cases"] else { panic!("{:?}", record.keys()) };
    // Five are refused, as the fits are specified to do with a circle, a sphere or a cylinder seen under a
    // small angle (`KRN.MAN.VAL.TRUTH` AC-2, `KRN.ENV.MCC.CYL`). They are neither passed nor failed, and the record says why.
    let refused: Vec<_> = cases
        .iter()
        .filter(|c| text_at(c, &["verdict"]).as_deref() != Some("passed"))
        .map(|c| (text_at(c, &["id"]).unwrap(), text_at(c, &["detail"]).unwrap()))
        .collect();
    let id = |shape: &str, angle: u8| {
        let id = format!("rdl:G/fit.{shape}.ls/seed20261222-cov{angle}/0001");
        let why = if shape == "cylinder" { "axis_ambiguous" } else { "insufficient_coverage" };
        (id, format!("algorithm_failed: {why}"))
    };
    assert_eq!(refused, [id("circle3", 10), id("circle3", 5), id("cylinder", 5), id("sphere", 10), id("sphere", 5)]);
    assert_eq!(counts, [59.0, 0.0, 0.0, 5.0].map(CValue::Num));
    assert_eq!(record["outcome"], CValue::Str("passed_except_stated_refusals".into()));
    assert_eq!(record["passed"], CValue::Bool(false));
    let mut most = [0.0_f64; 2];
    for case in cases {
        let CValue::Obj(case) = case else { panic!() };
        let CValue::Arr(outputs) = &case["outputs"] else { panic!() };
        for output in outputs {
            let bits = text_at(output, &["abs_d_plus_ud_hex"]).unwrap();
            let total = f64::from_bits(u64::from_str_radix(&bits[2..], 16).unwrap());
            let angle = ["dir", "normal", "half_angle"].contains(&text_at(output, &["name"]).unwrap().as_str());
            most[usize::from(angle)] = most[usize::from(angle)].max(total);
        }
    }
    assert!(most[0] < 5e-13 && most[1] < 5e-12, "{most:?}");
}

/// The fits of this program with their check of the coverage switched off.
struct Unchecked(&'static str);

impl SelfTestKernel for Unchecked {
    fn manifest_digest(&self) -> Option<Digest> {
        None
    }

    fn artifact_digest(&self) -> Option<Digest> {
        None
    }

    fn version(&self, _: &str) -> String {
        self.0.into()
    }

    fn evaluate(&self, aim: &str, points: &[[f64; 3]]) -> Result<Answer, String> {
        let algorithm = AlgorithmId::parse(&format!("{aim}@1.0.0")).unwrap();
        let Some(fit) = FITS.iter().find(|f| f.id() == algorithm) else { return Ok(Answer::NotProvided) };
        let xyz: Vec<f64> = points.iter().flatten().copied().collect();
        let mut params = FitParams::new(fit.method());
        params.thresholds.min_coverage = 0.0;
        let view = PointsView::new(&xyz, None).unwrap();
        let call = call(&algorithm, &view, &params, fit.seeded().then_some(1)).unwrap();
        match fid_kci::evaluate(&fid_kernel::table().unwrap(), &call) {
            Ok(result) => Ok(Answer::Output(fid_canon::parse(result.output()).unwrap())),
            Err(e) => Ok(Answer::Refused(e.code().into())),
        }
    }
}

/// `UNC.RDL.AST` AC-7: a fit that has lost its check answers the four cases, and well. The self-test does not
/// take that for a success.
#[test]
fn a_fit_without_its_coverage_check_fails() {
    let files = Files(candidate().join("release"));
    let uncovered = STATED_REFUSALS.iter().filter(|s| s.reason == "insufficient_coverage");
    let stated: Vec<&str> = uncovered.map(|s| s.id).collect();
    let verdicts = |version| {
        let record = run(&Unchecked(version), NAME, &files, None).unwrap();
        let four: Vec<Verdict> =
            record.cases.iter().filter(|c| stated.contains(&c.id.as_str())).map(|c| c.verdict.clone()).collect();
        (record.outcome(), four)
    };
    assert_eq!(verdicts("1.0.0"), ("failed", vec![Verdict::Error(ANSWERED.into()); 4]));
    // Nothing is stated for another version. There the answers are compared, and they are within the limits,
    // so a comparison would not have noticed.
    assert_eq!(verdicts("9.9.9").1, vec![Verdict::Passed; 4]);
}
