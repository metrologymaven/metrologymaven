//! The candidate of reference data in `data/rdl/`, which waits for a person to review and freeze it:
//! this program can read all of it, its own fits agree with it where they answer, and nobody has frozen it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{inspection, uncertainty, Composition, InProcessHost};
use fid_rdl::freeze::{is_candidate_name, make_release, FreezeInputs, FrozenReleases};
use fid_rdl::selftest::{open_release, ReleaseFiles};
use fid_surface::Outcome;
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
    let would_be = make_release(&inputs, "rdl-release-0.1.0").unwrap();
    assert_eq!(would_be.release.members_digest(), release.members_digest());
    assert_eq!(make_release(&inputs, NAME).unwrap_err().code(), "candidate_name");
    // Nothing else is in the directory, such as a release somebody has frozen.
    let mut names: Vec<_> =
        std::fs::read_dir(candidate()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["DATASETS.md", "REVIEW.md", "oracle.json", "release", "selection.txt"]);
}

/// The numbers in `REVIEW.md`.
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
    let counts = ["passed", "failed", "not_applicable"].map(|k| summary[k].clone());
    let CValue::Arr(cases) = &record["cases"] else { panic!("{:?}", record.keys()) };
    // Four are refused, as the fits are specified to do with a circle or sphere seen under a small
    // angle (`KRN.MAN.VAL.TRUTH` AC-2). They count as failed, and the record says why.
    let refused: Vec<_> = cases
        .iter()
        .filter(|c| text_at(c, &["verdict"]).as_deref() != Some("passed"))
        .map(|c| (text_at(c, &["id"]).unwrap(), text_at(c, &["detail"]).unwrap()))
        .collect();
    let id = |shape: &str, angle: u8| {
        let id = format!("rdl:G/fit.{shape}.ls/seed20261222-cov{angle}/0001");
        (id, "algorithm_failed: insufficient_coverage".to_owned())
    };
    assert_eq!(refused, [id("circle3", 10), id("circle3", 5), id("sphere", 10), id("sphere", 5)]);
    assert_eq!(counts, [60.0, 4.0, 0.0].map(CValue::Num));
}
