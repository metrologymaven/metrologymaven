//! End-to-end checks for OUTR.SITE.PAGES.APP, OUTR.SITE.STATUS.PARITY and
//! OUTR.SITE.STATUS.ROAD. Mutants overlay a known-good fixture before import.
//! Fixtures include the exact expected bodies, independent of the common page frame.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_outreach::qa::a11y::html;
use fid_outreach::site::build::{Renderer, Staged};
use fid_outreach::site::import::{hash_bytes, parse_lock, render_lock, verify_and_stage, VerifyArgs};
use fid_outreach::site::status::parity::Status;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/outr/site").join(path)
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}

struct Site {
    tmp: tempfile::TempDir,
    site: PathBuf,
}

impl Site {
    fn new(fixture_name: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let site = tmp.path().join("site");
        copy(&fixture(fixture_name), &site);
        Self { tmp, site }
    }

    fn change(&self, path: &str, bytes: impl AsRef<[u8]>) {
        fs::write(self.site.join(path), bytes).unwrap();
    }

    fn overlay(&self, path: &str, from: &str) {
        self.change(path, fs::read(fixture(from)).unwrap());
    }

    fn relock(&self) {
        let path = self.site.join("inputs.lock.toml");
        let (mut entries, _) = parse_lock(&fs::read_to_string(&path).unwrap(), "lock").unwrap();
        entries.retain(|e| self.site.join(&e.path).exists());
        for e in &mut entries {
            e.sha256 = hash_bytes(&fs::read(self.site.join(&e.path)).unwrap());
        }
        fs::write(path, render_lock(&entries)).unwrap();
    }

    fn run(&self, output: &str, failure: Option<&str>) -> PathBuf {
        let out = self.tmp.path().join(output);
        let result = Command::new(env!("CARGO_BIN_EXE_fid-outreach"))
            .args(["site", "build", "--site"])
            .arg(&self.site)
            .arg("--out")
            .arg(&out)
            .args(["--revision", "abc123", "--revision-date", "2026-11-17"])
            .output()
            .unwrap();
        let log = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
        assert_eq!(result.status.code(), Some(i32::from(failure.is_some())), "{log}");
        if let Some(expected) = failure {
            assert!(log.contains(expected), "expected {expected}, got {log}");
            assert!(!out.exists());
        }
        out
    }

    fn fails(&self, finding: &str) {
        self.run("failure", Some(finding));
    }

    fn golden(&self, files: &[&str]) {
        let out = self.run("a", None);
        let again = self.run("b", None);
        for file in files {
            let html = fs::read_to_string(out.join(file)).unwrap();
            assert_eq!(html, fs::read_to_string(again.join(file)).unwrap());
            let body = html.split_once("</h1>").unwrap().1.split_once("</main>").unwrap().0;
            assert_eq!(
                body.trim(),
                fs::read_to_string(self.site.join("expected").join(file)).unwrap().trim(),
                "{file}"
            );
        }
    }
}

const APPS: &str = "pages/app/ok";
const STATUS_JSON: &str = "inputs/v0.1.0/status.json";
const PARITY: &str = "status/parity/two-releases";
const ROAD: &str = "status/road/ok";
const INTRO: &str = "pages/roadmap.md";

#[test]
fn app_ac1_ac7_cards_and_status_in_source_order() {
    Site::new(APPS).golden(&[
        "index.html",
        "apps/inspect/index.html",
        "apps/probe/index.html",
        "apps/network/index.html",
        "apps/report/index.html",
    ]);
}

#[test]
fn app_ac2_ac3_one_source_per_app() {
    let site = Site::new(APPS);
    let missing = fs::read_to_string(fixture("pages/app/missing/omit.txt")).unwrap();
    fs::remove_file(site.site.join(missing.trim())).unwrap();
    site.fails("APP-NO-PAGE network");
    let site = Site::new(APPS);
    copy(&fixture("pages/app/stray"), &site.site);
    site.fails("APP-UNKNOWN pages/apps/scanner.md");
}

#[test]
fn app_status_permalinks_require_a_matching_archive() {
    let site = Site::new(APPS);
    fs::remove_file(site.site.join("inputs/v0.1.0/parity.md")).unwrap();
    site.relock();
    site.fails("APP-RELEASE missing v0.1.0/parity.md");
}

#[test]
fn app_ac4_bad_or_missing_status() {
    let site = Site::new(APPS);
    site.overlay(STATUS_JSON, "pages/app/bad-status/status.json");
    site.relock();
    site.fails("APP-STATUS inspect released");
    site.change(STATUS_JSON, r#"{"apps":[]}"#);
    site.relock();
    site.fails("APP-MISSING-STATUS inspect");
}

#[test]
fn app_label_mapping_and_escaped_gaps() {
    let site = Site::new(APPS);
    site.change(
        STATUS_JSON,
        r#"{"apps":[
        {"id":"report","status":"stable","live":1,"total":1},
        {"id":"inspect","status":"ga","live":0,"total":0},
        {"id":"probe","status":"planned"},
        {"id":"network","status":"beta","live":1,"in_scope":2,
         "not_live":[{"id":"A&B","reason":"<example>"}]}
    ]}"#,
    );
    site.relock();
    let out = site.run("labels", None);
    let home = fs::read_to_string(out.join("index.html")).unwrap();
    assert_eq!(home.matches("<p>stable</p>").count(), 2);
    let page = fs::read_to_string(out.join("apps/network/index.html")).unwrap();
    assert!(page.contains("<dd>beta</dd>") && page.contains("<dd>1/2</dd>"));
    assert!(page.contains("<code>A&amp;B</code> — &lt;example&gt;"));
}

#[test]
fn app_ac5_before_first_release() {
    let site = Site::new(APPS);
    copy(&fixture("pages/app/no-release"), &site.site);
    fs::remove_dir_all(site.site.join("inputs/v0.1.0")).unwrap();
    site.relock();
    let out = site.run("early", None);
    let home = fs::read_to_string(out.join("index.html")).unwrap();
    assert_eq!(home.matches("No release yet").count(), 4);
    assert_eq!(home.matches("pre-alpha").count(), 4);
    for app in ["inspect", "probe", "network", "report"] {
        let page = fs::read_to_string(out.join(format!("apps/{app}/index.html"))).unwrap();
        assert!(page.contains("No release yet") && page.contains("pre-alpha"));
        assert!(!page.contains("Live capabilities"));
    }
}

#[test]
fn app_ac6_editorial_status_and_exceptions() {
    let site = Site::new(APPS);
    copy(&fixture("pages/app/status-word"), &site.site);
    site.fails("APP-STATUS-WORD pages/apps/inspect.md:4");
    let path = "pages/apps/inspect.md";
    site.change(
        path,
        "Unstable alphabetical GAUGE.\n\n~~~\nalpha 1.0\n~~~\n\nUse `beta`.\n\nGA <!-- cap: X.A.01 -->\n",
    );
    site.change("inputs/v0.1.0/parity.json", r#"{"release":"v0.1.0","rows":[{"seed_id":"X.A.01","live":true}]}"#);
    site.relock();
    site.run("code", None);
    site.change(path, "Stable.\n");
    site.fails("APP-STATUS-WORD pages/apps/inspect.md:1");
}

#[test]
fn parity_ac1_through_ac5_and_ac8_archive_round_trip() {
    let site = Site::new(PARITY);
    let out = site.run("first", None).join("status");
    let again = site.run("second", None).join("status");
    let index = fs::read_to_string(out.join("index.html")).unwrap();
    assert_eq!(index, fs::read_to_string(again.join("index.html")).unwrap());
    assert!(index.find("v0.2.0").unwrap() < index.find("v0.1.0").unwrap());
    for (tag, files) in
        [("v0.1.0", &["parity.md"][..]), ("v0.2.0", &["parity.md", "status.md", "COVERAGE.md", "INDEX.md"][..])]
    {
        let page = fs::read_to_string(out.join(tag).join("index.html")).unwrap();
        assert_eq!(page, fs::read_to_string(again.join(tag).join("index.html")).unwrap());
        let dom = html::parse(&page).unwrap();
        for file in files {
            let data = fs::read(site.site.join("inputs").join(tag).join(file)).unwrap();
            assert_eq!(data, fs::read(out.join(tag).join(file)).unwrap());
            assert!(page.contains(&format!("href=\"{file}\"")));
            let (id, _) = dom.elements().find(|(_, e)| e.name == "pre" && e.attr("data-file") == Some(*file)).unwrap();
            // This tokenizer keeps the opening LF. check_html5.py runs the same round trip
            // against an HTML5 parser, which strips precisely that one LF.
            let text = dom.text_content(id);
            assert_eq!(text.strip_prefix('\n').unwrap().as_bytes(), data);
        }
        if tag == "v0.2.0" {
            for value in ["Release v0.2.0", "abcd1234", "2026-11-17"] {
                assert_eq!(page.matches(value).count(), files.len());
            }
            for id in ["app-inspect", "app-report"] {
                assert!(dom.elements().any(|(_, e)| e.name == "tr" && e.attr("id") == Some(id)));
            }
        } else {
            assert!(page.contains("source revision not recorded"));
        }
    }
}

#[test]
fn parity_ac6_oversize() {
    let site = Site::new(PARITY);
    let bytes: usize = fs::read_to_string(fixture("status/parity/oversize/bytes.txt")).unwrap().trim().parse().unwrap();
    site.change("inputs/v0.1.0/parity.md", vec![b'x'; bytes]);
    site.relock();
    site.fails("STATUS-SIZE parity.md");
}

#[test]
fn parity_ac7_current_coverage() {
    let site = Site::new("status/parity/none");
    let status = site.run("out", None).join("status");
    let page = fs::read_to_string(status.join("index.html")).unwrap();
    assert!(page.contains("No release has been published yet") && page.contains("href=\"COVERAGE.md\""));
    assert_eq!(fs::read(site.site.join("inputs/COVERAGE.md")).unwrap(), fs::read(status.join("COVERAGE.md")).unwrap());
}

#[test]
fn parity_rejects_unknown_or_untracked_reports() {
    let site = Site::new(PARITY);
    let stage = site.tmp.path().join("stage");
    let args = VerifyArgs { site: &site.site, stage: &stage, revision: "abc123", revision_date: "2026-11-17" };
    assert!(verify_and_stage(&args).unwrap().is_empty());
    let files = stage.join("data/inputs/v0.1.0");
    let inputs = Staged { site: site.site.clone(), stage, config: toml::Value::Table(toml::Table::new()) };
    fs::write(files.join("notes.md"), "notes").unwrap();
    assert_eq!(Status.render(&inputs).unwrap_err(), "STATUS-NAME notes.md");
    fs::remove_file(files.join("notes.md")).unwrap();
    fs::write(files.join("status.md"), "status").unwrap();
    assert_eq!(Status.render(&inputs).unwrap_err(), "STATUS-PROVENANCE status.md");
}

#[test]
fn road_ac1_ac6_phase_counts_milestone_order_and_determinism() {
    Site::new(ROAD).golden(&["roadmap/index.html"]);
}

#[test]
fn road_ac2_bad_tree_line() {
    let site = Site::new(ROAD);
    site.overlay("inputs/INDEX.md", "status/road/bad-line/INDEX.md");
    site.relock();
    site.fails("ROAD-LINE 17");
}

#[test]
fn road_ac3_ac4_stray_and_allowed_dates() {
    let site = Site::new(ROAD);
    site.overlay(INTRO, "status/road/stray-date/roadmap.md");
    site.fails("ROAD-DATE \"Q3 2027\" pages/roadmap.md:3");
    site.overlay(INTRO, "status/road/allowed-date/roadmap.md");
    site.run("allowed", None);
    site.change(INTRO, "March 2027, Mar. 2027, 2027-03, Q1 2027, H1 2027, 2027.\n");
    site.run("periods", None);
    for expr in ["2027-03-30", "2027-04", "April 2027", "Apr 2027", "H2 2027"] {
        site.change(INTRO, expr);
        site.fails(&format!("ROAD-DATE \"{expr}\""));
    }
    site.change(INTRO, "**Q3** 2027\n");
    site.fails("ROAD-DATE \"Q3 2027\" roadmap/index.html");
}

#[test]
fn road_ac5_no_plan() {
    let site = Site::new(ROAD);
    // A loose file that bypassed import must not authorise a launch date.
    site.overlay("milestones.toml", "status/road/ok/inputs/milestones.toml");
    fs::remove_file(site.site.join("inputs/milestones.toml")).unwrap();
    site.relock();
    site.overlay(INTRO, "status/road/no-plan/roadmap.md");
    site.fails("ROAD-DATE \"2027\"");
    site.change(INTRO, "Examples v1.2027.0 and TREE.2027 are identifiers.\n\n~~~\n2027\n~~~\n");
    let page = fs::read_to_string(site.run("out", None).join("roadmap/index.html")).unwrap();
    assert!(!page.contains("<h2>Milestones</h2>"));
}

#[test]
fn road_accepts_real_scope_index_including_built_marks_and_legend() {
    let site = Site::new(ROAD);
    site.change(
        "inputs/INDEX.md",
        fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../generated/INDEX.md")).unwrap(),
    );
    site.relock();
    let page = fs::read_to_string(site.run("out", None).join("roadmap/index.html")).unwrap();
    assert!(page.contains("<code>OUTR.SITE</code>"));
}
