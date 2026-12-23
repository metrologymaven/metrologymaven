//! Projects that earlier shared versions of the program wrote (`fixtures/projects/older`) stay readable: what they measured
//! is listed, shown in a report and can be worked on (SCAN.CMP.CPT, SCAN.CMP.LABEL).
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use computer::{items, text, Computer};
use fid_canon::CValue as V;
use std::path::{Path, PathBuf};

const PROJECT: Option<&str> = Some("root:work/older");

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        let (from, to) = (entry.path(), to.join(entry.file_name()));
        if from.is_dir() {
            copy(&from, &to);
        } else {
            std::fs::copy(from, to).unwrap();
        }
    }
}

#[test]
fn projects_of_earlier_versions_are_read_and_worked_on() {
    let all = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/projects/older");
    let mut versions: Vec<PathBuf> =
        std::fs::read_dir(&all).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()).collect();
    versions.sort();
    assert!(versions.len() >= 4, "{versions:?}");
    for version in versions {
        let name = version.file_name().unwrap().to_str().unwrap();
        let pc = Computer::new(&format!("older-{name}"));
        let work = pc.base.join("work");
        pc.approve(&[("work", "export", &work)]);
        copy(&version, &work.join("older"));

        // Everything that was measured can be read, also computed again.
        let list = pc.done(PROJECT, &["project", "list-elements", "--check-scan-results", "true"]).1;
        let V::Obj(list) = &list else { panic!() };
        let results = items(&list["scan_results"], "results");
        let of = |command: &str| {
            let made = results.iter().filter(|r| text(r, "made_by") == command).map(|r| text(r, "id"));
            made.collect::<Vec<String>>()
        };
        let lost: Vec<&V> = results.iter().filter(|r| text(r, "readable") != "yes").collect();
        assert!(lost.is_empty(), "{name}: {lost:#?}");
        let field = of("compare.surface_cad@1").remove(0);
        assert_eq!(of("compare.point_add_label@1").len(), 1, "{name}");
        assert!(!of("compare.point_add_labels_extremes@1").is_empty(), "{name}");

        // The report has the comparison with its numbers and nothing that cannot be read.
        let made = ["report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "Older"];
        let report = text(&pc.done(PROJECT, &made).1, "report_id");
        let to = ["--root", "root:work", "--name", "older.html"];
        pc.done(PROJECT, &[&["report", "export-html", "--resolved", &report], &to[..]].concat());
        let page = std::fs::read_to_string(work.join("older.html")).unwrap();
        assert!(page.contains("Points compared") && page.contains("Largest deviation"), "{name}: {page}");
        assert!(!page.contains("cannot be read") && !page.contains("Not shown"), "{name}: {page}");

        // And work goes on.
        let search = ["compare", "extreme-search", "--field", &field, "--count", "1", "--separation", "3mm"];
        let found = text(&items(&pc.done(PROJECT, &search).1, "outputs")[0], "element");
        pc.done(PROJECT, &["compare", "point-add-labels-extremes", "--extremes", &found]);
        let at = ["--at", "5mm", "--at", "5mm", "--at", "0mm"];
        pc.done(PROJECT, &[&["compare", "point-add-label", "--source", &field], &at[..]].concat());
        pc.done(PROJECT, &["journal", "undo", "--steps", "4"]);
        pc.done(PROJECT, &["journal", "redo", "--steps", "4"]);
        // The two imported meshes, compared again with another search distance.
        let V::Obj(rows) = &pc.done(PROJECT, &["project", "list-elements"]).1 else { panic!() };
        let V::Arr(rows) = &rows["elements"] else { panic!() };
        let meshes: Vec<String> =
            rows.iter().filter(|r| text(r, "type") == "geo.mesh").map(|r| text(r, "id")).collect();
        let on = ["--actual", &meshes[1], "--nominal", &meshes[0], "--alignment", "none", "--method", "normal"];
        let how = ["--max-distance", "3mm", "--max-angle", "45deg"];
        pc.done(PROJECT, &[&["compare", "surface-cad"], &on[..], &how].concat());
        let list = pc.done(PROJECT, &["project", "list-elements", "--check-scan-results", "true"]).1;
        let V::Obj(list) = &list else { panic!() };
        let V::Obj(scans) = &list["scan_results"] else { panic!() };
        assert_eq!(scans["cannot_be_read"], V::Num(0.), "{name}: {:?}", scans["results"]);
    }
}
