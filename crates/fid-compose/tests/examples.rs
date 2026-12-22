//! The help of the commands for results, statistics, drawings, balloons and gauges: every parameter is explained,
//! and the example of each command runs as it stands through the real `fid`, on the project of the fifty parts.
//! Only the IDs are placeholders such as `DATASET_ID`; the test puts those of the project in their place.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;
#[path = "common/program.rs"]
mod program;

use common::*;
use fid_canon::CValue::{self, Arr, Obj, Str};
use lab::*;
use program::Computer;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Without an example, because no call of them can succeed yet.
const REFUSED: [&str; 4] =
    ["report.enter_reading", "report.enter_series_reading", "report.set_drawing_balloon", "report.void_reading"];

fn covered(id: &str) -> bool {
    let (domain, name) = id.split_once('.').unwrap();
    match domain {
        "stats" => true,
        "report" => {
            ["_balloon", "_balloons", "_balloon_pack", "_gauge", "_reading"].iter().any(|end| name.ends_with(end))
        }
        "unc" => name.ends_with("_instrument"),
        "import" | "export" => name.starts_with("results_"),
        _ => false,
    }
}

/// The parameter schemas of the commands under test, as the registry has them.
fn schemas() -> BTreeMap<String, CValue> {
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_canon::parse(&fid_registry_build::build_workspace(&catalogue).unwrap().bytes).unwrap();
    let on_the_command_line = |c: &&CValue| list(c, &["exposure"]).contains(&s("cli"));
    list(&manifest, &["commands"])
        .iter()
        .filter(on_the_command_line)
        .map(|c| (text_at(c, &["id"]).unwrap(), at(c, &["params_schema"]).clone()))
        .filter(|(id, _)| covered(id))
        .collect()
}

/// Whether a parameter is explained, itself or by its only alternative to `null`.
fn explained(schema: &CValue) -> bool {
    let Obj(schema) = schema else { return false };
    if matches!(schema.get("description"), Some(Str(t)) if !t.trim().is_empty()) {
        return true;
    }
    let Some(Arr(ways)) = schema.get("anyOf") else { return false };
    let null = obj(&[("type", s("null"))]);
    matches!(ways.iter().filter(|w| **w != null).collect::<Vec<_>>().as_slice(), [only] if explained(only))
}

#[test]
fn every_parameter_is_explained() {
    let schemas = schemas();
    assert!(schemas.len() > 45, "{}", schemas.len());
    let mut open = Vec::new();
    for (id, schema) in &schemas {
        let Obj(params) = at(schema, &["properties"]) else { panic!("{id}") };
        open.extend(params.iter().filter(|(_, p)| !explained(p)).map(|(name, _)| format!("{id}: {name}")));
        let has_example = matches!(schema, Obj(o) if o.contains_key("examples"));
        if has_example == REFUSED.contains(&id.as_str()) {
            open.push(format!("{id}: example"));
        }
    }
    assert!(open.is_empty(), "{open:#?}");
}

struct Run {
    pc: Computer,
    schemas: BTreeMap<String, CValue>,
    /// The ID in the project for each placeholder.
    ids: BTreeMap<String, String>,
    ran: BTreeSet<String>,
}

/// A computer with a project, whose import folder is called `in` as in the documentation.
fn computer(name: &str) -> Computer {
    let pc = Computer::new(name);
    let settings = pc.base.join("etc/fiducial/settings.json");
    let text = std::fs::read_to_string(&settings).unwrap();
    assert!(text.contains(r#""id":"src""#));
    std::fs::write(settings, text.replace(r#""id":"src""#, r#""id":"in""#)).unwrap();
    pc.create_project();
    pc
}

impl Run {
    fn new(name: &str) -> Run {
        Run { pc: computer(name), schemas: schemas(), ids: BTreeMap::new(), ran: BTreeSet::new() }
    }

    /// Every command of these domains has run its example or has none.
    fn finish(&self, domains: &[&str]) {
        let of_these = |id: &&String| domains.contains(&id.split('.').next().unwrap());
        let left = |id: &&String| !self.ran.contains(*id) && !REFUSED.contains(&id.as_str());
        let left: Vec<_> = self.schemas.keys().filter(of_these).filter(left).collect();
        assert!(left.is_empty(), "examples that did not run: {left:?}");
    }

    fn is(&mut self, placeholder: &str, answer: &CValue, path: &[&str]) {
        let Str(id) = at(answer, path) else { panic!("{path:?}: {answer:?}") };
        self.ids.insert(placeholder.to_owned(), id.clone());
    }

    fn real(&self, value: &CValue) -> CValue {
        match value {
            Str(t) => {
                assert!(!t.ends_with("_ID") || self.ids.contains_key(t), "nothing stands for {t}");
                Str(self.ids.get(t).unwrap_or(t).clone())
            }
            Arr(items) => Arr(items.iter().map(|v| self.real(v)).collect()),
            Obj(o) => Obj(o.iter().map(|(k, v)| (k.clone(), self.real(v))).collect()),
            other => other.clone(),
        }
    }

    /// Runs the example of `id`: with flags as a person types them, or as one document if a value is an object.
    fn example(&mut self, id: &str) -> CValue {
        let examples = list(self.schemas.get(id).unwrap_or_else(|| panic!("{id}")), &["examples"]);
        let Obj(example) = self.real(&examples[0]) else { panic!("{id}") };
        let path = id.replace('_', "-");
        let path: Vec<&str> = path.split('.').collect();
        let mut flags = Vec::new();
        for (name, value) in &example {
            let list = if let Arr(items) = value { items.as_slice() } else { std::slice::from_ref(value) };
            for value in list {
                let word = match value {
                    Str(t) => t.clone(),
                    CValue::Bool(b) => b.to_string(),
                    CValue::Num(n) => n.to_string(),
                    _ => continue,
                };
                flags.extend([format!("--{}", name.replace('_', "-")), word]);
            }
        }
        let plain = |v: &CValue| match v {
            Arr(items) => items.iter().all(|i| matches!(i, Str(_))),
            other => !matches!(other, Obj(_)),
        };
        self.ran.insert(id.to_owned());
        self.try_out(&path, &example);
        if !example.values().all(plain) {
            let text = String::from_utf8(fid_canon::to_canonical_bytes(&Obj(example)).unwrap()).unwrap();
            return self.pc.fid_with(&path, &text);
        }
        self.pc.fid(&path.into_iter().chain(flags.iter().map(String::as_str)).collect::<Vec<_>>())
    }

    /// The example of a table shows how it is read. What it gives as the next command stores it.
    fn table(&mut self) {
        let shown = self.example("import.results_csv");
        let reading = text_at(&shown, &["metadata", "reading", "text"]).unwrap();
        assert!(text_at(&shown, &["next"]).unwrap().contains(&reading), "{shown:?}");
        let line = "import results-csv --source root:in/parts.csv --source-software CMM --create-missing --reading";
        self.pc.fid(&line.split(' ').chain([reading.as_str()]).collect::<Vec<_>>());
    }

    /// The same call as a trial, said in its parameters: it can work or be refused, and writes nothing.
    fn try_out(&self, path: &[&str], example: &BTreeMap<String, CValue>) {
        let state = || {
            let work = self.pc.base.join("work");
            let mut files: Vec<_> = std::fs::read_dir(&work).unwrap().map(|e| e.unwrap().file_name()).collect();
            files.sort();
            (journal_headers(&work.join("p")).len(), files)
        };
        let before = state();
        let mut trial = example.clone();
        trial.insert("dry_run".into(), CValue::Bool(true));
        let text = String::from_utf8(fid_canon::to_canonical_bytes(&Obj(trial)).unwrap()).unwrap();
        let (_, reply) = self.pc.try_fid_with(path, &text);
        assert!(!matches!(reply.outcome, fid_surface::Outcome::Committed), "{path:?}: {reply:?}");
        assert_eq!(state(), before, "{path:?} wrote as a trial: {reply:?}");
    }

    fn file(&self, from: PathBuf, name: &str) {
        std::fs::copy(from, self.pc.base.join("in").join(name)).unwrap();
    }
}

/// A DFQ export has one value of each characteristic for a stage, so it is shown with a project of one part.
fn one_part_as_dfq(r: &mut Run) {
    let fifty = std::mem::replace(&mut r.pc, computer("examples-dfq"));
    let parts = std::fs::read_to_string(fifty.base.join("in/parts.csv")).unwrap();
    r.pc.write("parts.csv", &parts.lines().take(3).map(|l| format!("{l}\n")).collect::<String>());
    r.file(fifty.base.join("in/map.json"), "map.json");
    r.table();
    r.example("export.results_aqdef");
    r.example("export.results_piweb");
    let one = std::mem::replace(&mut r.pc, fifty);
    r.file(one.base.join("work/results.dfq"), "results.dfq");
    r.example("import.results_aqdef");
    r.file(fixture("../io/dmis/out/twelve_results.dmo"), "results.dmo");
    r.example("import.results_dmis");
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rpt").join(name)
}

#[test]
fn the_examples_for_results_and_statistics_run() {
    let mut r = Run::new("examples");
    for name in ["parts.csv", "map.json"] {
        r.file(fixture("stats/fifty_parts").join(name), name);
    }
    r.table();

    let set = r.example("stats.save_dataset");
    r.is("DATASET_ID", &set, &["id"]);
    r.example("stats.list_dataset");
    let data = r.example("stats.compute_dataset");
    r.is("RESULT_ID", &data, &["chars", "0", "entries", "0", "record"]);
    for name in [
        "compute_summary",
        "compute_capability",
        "compute_limits",
        "build_chart",
        "build_control_chart",
        "compare_parts",
        "compare_reference",
        "step_dataset",
        "exclude_dataset",
        "reinclude_dataset",
        "freeze_limits",
        "unfreeze_limits",
    ] {
        r.example(&format!("stats.{name}"));
    }
    let dashboard = r.example("stats.save_dashboard");
    r.is("DASHBOARD_ID", &dashboard, &["id"]);
    r.example("stats.list_dashboard");
    let shown = r.example("stats.open_dashboard");
    assert!(!list(&shown, &["tiles", "0", "body", "table"]).is_empty(), "{shown:?}");
    assert!(!list(&shown, &["tiles", "1", "body", "charts"]).is_empty(), "{shown:?}");

    let registered = r.example("stats.register_catalog");
    r.is("PROJECT_ID", &registered, &["project_id"]);
    r.example("stats.reindex_catalog");
    let found = r.example("stats.query_results");
    assert_eq!(list(&found, &["entries"]).len(), 2, "{found:?}");
    r.example("stats.save_query_catalog");
    r.example("stats.unregister_catalog");

    one_part_as_dfq(&mut r);
    std::fs::create_dir(r.pc.base.join("in/history")).unwrap();
    let rows = "part;char;nominal;lower;upper;value;unit;time\nH1;Bore;25.000;24.980;25.020;25.001;mm;\n";
    r.pc.write("history/2024.csv", rows);
    let taken = r.example("stats.import_history");
    assert_eq!(at(&taken, &["results"]), &s("1"), "{taken:?}");

    r.finish(&["export", "import", "stats"]);
}

#[test]
fn the_examples_for_drawings_and_gauges_run() {
    let mut r = Run::new("examples-drawings");
    let part = r.pc.fid(&["project", "create-part", "--label", "Bracket"]);
    let part = text_at(&part, &["part"]).unwrap();
    let revision = r.pc.fid(&["project", "create-revision", "--part", &part, "--label", "A"]);
    r.is("PART_REVISION_ID", &revision, &["revision"]);
    let plan = text_at(&revision, &["revision"]).unwrap();
    let plan = r.pc.fid(&["project", "create-plan", "--revision", &plan]);
    r.is("PLAN_ID", &plan, &["plan"]);
    r.file(fixture("balloon/carry_two_revs/rev_b.pdf"), "drawing.pdf");
    let drawing = r.example("report.add_drawing_balloon");
    r.is("DRAWING_ID", &drawing, &["drawing_rev", "id"]);
    r.is("SHEET_ID", &drawing, &["sheets", "0", "id"]);
    r.example("report.list_drawing_balloon");
    r.example("report.propose_balloons");
    let first = r.example("report.add_char_balloon");
    let second = r.example("report.add_char_balloon");
    // A balloon goes from one characteristic to another, which has lost its own.
    r.is("BALLOON_ID", &second, &["balloon", "id"]);
    r.example("report.remove_balloon");
    r.is("BALLOON_ID", &first, &["balloon", "id"]);
    r.is("CHARACTERISTIC_ID", &second, &["characteristic", "id"]);
    r.example("report.move_balloon");
    r.example("report.renumber_balloon");
    r.example("report.relink_balloon");
    r.is("CHARACTERISTIC_ID", &first, &["characteristic", "id"]);
    r.example("report.add_balloon");
    assert_eq!(list(&r.example("report.list_balloon"), &["balloons"]).len(), 2);
    r.example("report.export_balloon_pack");
    let part_rev = r.ids["PART_REVISION_ID"].clone();
    let add = |r: &Run, file: &str, label: &str| {
        let add = ["report", "add-drawing-balloon", "--drawing-number", "D-100", "--part-rev", &part_rev];
        r.pc.fid(&[&add[..], &["--revision-label", label, "--file", file]].concat())
    };
    r.file(fixture("balloon/carry_two_revs/rev_c.pdf"), "new.pdf");
    let new = add(&r, "root:in/new.pdf", "B");
    r.is("NEW_DRAWING_ID", &new, &["drawing_rev", "id"]);
    r.example("report.carry_drawing_balloon");
    r.file(fixture("balloon/carry_two_revs/scan_nodpi.tif"), "scan.tif");
    let scan = add(&r, "root:in/scan.tif", "C");
    r.is("SHEET_ID", &scan, &["sheets", "0", "id"]);
    r.example("report.set_size_drawing_balloon");

    r.pc.write("gauges.csv", "id,kind,resolution\nCAL-002,hand_gauge,0.01mm\n");
    for id in [
        "unc.add_instrument",
        "unc.list_instrument",
        "unc.show_instrument",
        "unc.update_instrument",
        "report.check_gauge",
        "report.list_reading",
        "unc.import_instrument",
        "unc.retire_instrument",
    ] {
        r.example(id);
    }

    r.finish(&["report", "unc"]);
}
