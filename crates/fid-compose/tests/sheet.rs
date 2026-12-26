//! Real W1 file placement and journal receipts on the project bus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue::{self, Bool, Str};
use fid_compose::{inspection::Inputs, sheet::Snapshot, Composition, InProcessHost, ProjectRef};
use fid_io_reg::RootId;
use fid_report::bind::{MemoryScratch, ResolvedReport, ScratchStore};
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::{fs, path::Path, sync::Arc};

fn project(base: &Path, source: Option<fid_compose::sheet::Source>) -> Track {
    let inputs = Inputs { sheets: source, ..Default::default() };
    let composition = Composition::workspace().unwrap().with_inspection(inputs);
    let mut host =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", base), composition).unwrap();
    host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(host.into_transport())
}

fn text(s: &str) -> CValue {
    Str(s.to_owned())
}

#[test]
fn sheet_exports_commit_once_and_previews_and_failures_publish_nothing() {
    let base = temp_dir("sheet-bus");
    let path = new_project(&base);
    let report = ResolvedReport::from_canonical_bytes(include_bytes!(
        "../../../fixtures/rpt/model/golden/bracket_3stage.resolved.json"
    ))
    .unwrap();
    let mut store = MemoryScratch::new();
    store.put(&report).unwrap();
    let reports = Arc::new(store);
    let source: fid_compose::sheet::Source = Arc::new(move |_, _, _| {
        Ok(Snapshot { reports: reports.clone(), local: [RootId::new("work").unwrap()].into() })
    });
    let csv = "report.export_csv@1";
    let params = |preview| {
        obj(&[
            ("resolved", text(report.digest.as_str())),
            ("root", text("root://work")),
            ("base", text("bracket")),
            ("preview", Bool(preview)),
        ])
    };

    assert!(send(&mut project(&base, None), csv, params(false)).error.is_some());
    let open = || project(&base, Some(source.clone()));
    let checked = send(&mut open(), csv, params(true));
    assert_eq!(checked.outcome, Outcome::DryRun, "{checked:?}");
    assert!(!base.join("bracket-01.csv").exists());
    assert!(journal_headers(&path).is_empty());

    fs::write(base.join("bracket-02.csv"), b"existing").unwrap();
    assert!(send(&mut open(), csv, params(false)).error.is_some());
    assert!(!base.join("bracket-01.csv").exists());
    assert_eq!(fs::read(base.join("bracket-02.csv")).unwrap(), b"existing");
    assert!(journal_headers(&path).is_empty());
    fs::remove_file(base.join("bracket-02.csv")).unwrap();

    let saved = send(&mut open(), csv, params(false));
    assert_eq!(saved.outcome, Outcome::Committed, "{saved:?}");
    assert_eq!(journal_headers(&path).len(), 1);
    let workbook = obj(&[
        ("resolved", text(report.digest.as_str())),
        ("root", text("root://work")),
        ("name", text("bracket.xlsx")),
    ]);
    let saved = send(&mut open(), "report.export_spreadsheet@1", workbook);
    assert_eq!(saved.outcome, Outcome::Committed, "{saved:?}");
    assert_eq!(journal_headers(&path).len(), 2);
    for name in ["bracket-01.csv", "bracket-02.csv", "bracket-meta.json", "bracket.xlsx"] {
        let expected = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt/output/sheet").join(name);
        assert_eq!(fs::read(base.join(name)).unwrap(), fs::read(expected).unwrap(), "{name}");
    }
    fs::remove_dir_all(base).unwrap();
}
