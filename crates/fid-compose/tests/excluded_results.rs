//! Results that somebody leaves out of the reports (node `RPT.MODEL.EXCL`), over stages, undo, agents and repeated
//! values. What each format shows is in `first_report.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;

use common::{obj, plain_host, send, text_at, tracker, Track};
use fid_bus::policy::fs::Roots;
use fid_canon::CValue::{self, Arr, Bool, Null, Num};
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::OpenMode;
use lab::*;

const EXCLUDE: &str = "report.exclude_result@1";
const INCLUDE: &str = "report.include_result@1";
const LIST: &str = "report.list_excluded_results@1";
const MAP: &str = r#"{"schema":"colmap@1","id":"m.x","version":"1.0.0","layout":"long","dialect":{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"},"columns":[{"field":"characteristic_name","index":0,"required":true},{"field":"part_id","index":1,"required":false},{"field":"actual","index":2,"required":true},{"field":"unit","index":3,"required":false},{"field":"lower_limit","index":4,"required":false},{"field":"upper_limit","index":5,"required":false}]}"#;

struct Shop(Lab);

impl Shop {
    fn new(name: &str) -> Shop {
        let lab = Lab::new(name);
        std::fs::write(lab.0.join("in/map.json"), MAP).unwrap();
        // The first change of a project cannot be undone.
        lab.ok("project.create_part@1", &[("label", s("Housing"))]);
        Shop(lab)
    }

    /// Two stages of a run, by their IDs.
    fn stages(&self) -> [String; 2] {
        let make = |command: &str, params: &[(&str, CValue)], name: &str| {
            text_at(&self.0.ok(command, params), &[name]).unwrap()
        };
        let part = make("project.create_part@1", &[("label", s("Part"))], "part");
        let revision = make("project.create_revision@1", &[("part", s(&part)), ("label", s("A"))], "revision");
        let plan = make("project.create_plan@1", &[("revision", s(&revision))], "plan");
        let run = make("project.create_run@1", &[("plan", s(&plan)), ("revision", s(&revision))], "run");
        ["One", "Two"].map(|label| make("project.add_stage@1", &[("run", s(&run)), ("label", s(label))], "stage"))
    }

    /// `rows` are name, part, value, limits.
    fn import(&self, file: &str, rows: &[&str], stage: Option<&str>) {
        let text = format!("name;part;value;unit;low;high\n{}\n", rows.join("\n"));
        std::fs::write(self.0 .0.join("in").join(file), text).unwrap();
        let mut params = vec![
            ("source", s(&format!("root:src/{file}"))),
            ("map", s("root:src/map.json")),
            ("source_software", s("CMM")),
            ("create_missing", Bool(true)),
        ];
        params.extend(stage.map(|label| ("stage", s(label))));
        self.0.ok("import.results_csv@1", &params);
    }

    fn exclude(&self, names: &[&str]) -> CValue {
        self.0.ok(EXCLUDE, &[("results", Arr(names.iter().map(|n| s(n)).collect()))])
    }

    /// Name and whether it is gone, of all that is left out.
    fn list(&self) -> Vec<(String, bool)> {
        let one = |v: &CValue| (text_at(v, &["name"]).unwrap(), at(v, &["gone"]) == &Bool(true));
        list(&self.0.ok(LIST, &[]), &["results"]).iter().map(one).collect()
    }

    /// The texts of a report, one in a line.
    fn report(&self, template: &str) -> String {
        let made = self.0.ok("report.create_report@1", &[("template", s(template))]);
        self.html(&text_at(&made, &["report_id"]).unwrap())
    }

    fn html(&self, report: &str) -> String {
        let params =
            [("resolved", s(report)), ("root", s("root:work")), ("name", s("r.html")), ("overwrite", Bool(true))];
        self.0.ok("report.export_html@1", &params);
        let html = std::fs::read_to_string(self.0 .0.join("r.html")).unwrap();
        let body = html.split_once("<body>").unwrap().1;
        let texts = body.split('<').filter_map(|part| part.split_once('>')).map(|(_, text)| text.trim());
        texts.filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")
    }
}

/// AC-5: a name of several results tells them apart, and does nothing.
#[test]
fn a_name_of_several_results_is_refused_with_what_tells_them_apart() {
    let shop = Shop::new("excluded-names");
    shop.stages();
    for (file, stage, from) in [("a.csv", "One", 0), ("b.csv", "Two", 6)] {
        for n in from..from + 6 {
            let row = format!("Bore;7;{n}.5;mm;1;10");
            shop.import(&format!("{n}{file}"), &[&row], Some(stage));
        }
    }
    let why = shop.0.refused(EXCLUDE, &[("results", Arr(vec![s("Bore, part 7")]))]);
    assert!(why.starts_with("report.result_ambiguous: 12 results have the name \"Bore, part 7\""), "{why}");
    assert!(why.contains("0.5 mm, part 7, One") && why.ends_with(" and 2 more"), "{why}");
    let id = why.split("you mean: ").nth(1).unwrap().split(' ').next().unwrap();
    shop.exclude(&[id]);
    assert_eq!(shop.list(), [("Bore, part 7".to_owned(), false)]);
}

/// AC-9 and AC-6: a stage that goes takes its results along, and one with a value left out does not say that it has
/// none.
#[test]
fn a_result_is_left_out_as_long_as_it_is_there() {
    let shop = Shop::new("excluded-stages");
    let [_, two] = shop.stages();
    shop.import("one.csv", &["Bore;;5.1;mm;1;10", "Pin;;4.1;mm;1;10"], Some("One"));
    shop.import("two.csv", &["Bore;;50.2;mm;1;10"], Some("Two"));
    // The refusal of a name that is not clear says which ID is that of stage Two.
    let why = shop.0.refused(EXCLUDE, &[("results", Arr(vec![s("Bore")]))]);
    let id = why.split(" (50.2 mm, Two)").next().unwrap().rsplit(' ').next().unwrap().to_owned();
    shop.exclude(&[&id]);
    let shown = shop.report("multistage-table");
    let before = &shown[..shown.find("Left out of this report").unwrap()];
    assert!(before.contains("left out of this report") && !before.contains("50.2"), "{shown}");
    // Pin has no result in stage Two, and that stays said.
    assert_eq!((before.matches("\nno result").count() > 0, shown.contains("\nTwo\n")), (true, true), "{shown}");
    assert!(shown.contains("1 result of this project is not in this report. It is outside its limits."), "{shown}");

    shop.0.ok("project.remove_stage@1", &[("stage", s(&two))]);
    assert_eq!(shop.list(), [("Bore".to_owned(), true)]);
    let shown = shop.report("char-table");
    assert!(!shown.contains("not in this report") && shown.contains("All 2 values are inside"), "{shown}");
    shop.0.ok("journal.undo@1", &[]);
    shop.0.ok("journal.undo@1", &[]);
    assert_eq!(shop.list(), [("Bore".to_owned(), false)]);
    // One that is gone comes off the list by its ID.
    shop.0.ok("project.remove_stage@1", &[("stage", s(&two))]);
    let back = shop.0.ok(INCLUDE, &[("results", Arr(vec![s(&id)]))]);
    assert_eq!((at(&back, &["total"]), shop.list()), (&Num(0.0), vec![]));
}

/// AC-10: the steps come back one by one.
#[test]
fn undo_and_redo_take_the_steps_in_their_order() {
    let shop = Shop::new("excluded-undo");
    shop.import("a.csv", &["Bore;;5.1;mm;1;10"], None);
    shop.exclude(&["Bore"]);
    shop.0.ok("journal.undo@1", &[]);
    shop.0.ok("journal.undo@1", &[]);
    assert_eq!(shop.list(), []);
    shop.0.ok("journal.redo@1", &[]);
    assert_eq!(shop.list(), []);
    assert!(shop.0.refused(INCLUDE, &[("results", Arr(vec![s("Bore")]))]).contains("report.not_excluded"));
    shop.0.ok("journal.redo@1", &[]);
    assert_eq!(shop.list(), [("Bore".to_owned(), false)]);
}

/// AC-12: the others keep the names by which the report told them apart.
#[test]
fn the_names_and_numbers_of_the_others_stay() {
    let shop = Shop::new("excluded-names-stay");
    for n in 1..4 {
        shop.import(&format!("{n}.csv"), &[&format!("Bore;;5.{n};mm;1;10")], None);
    }
    let all = shop.report("char-table");
    assert!(all.contains("Bore, value 2") && all.contains("Bore, value 3"), "{all}");
    let elements = shop.0.ok("project.list_elements@1", &[]);
    let of = |e: &&CValue| at(e, &["name", "text"]) == &s("Bore");
    let first = text_at(list(&elements, &["elements"]).iter().find(of).unwrap(), &["id"]).unwrap();
    shop.exclude(&[&first]);
    let shown = shop.report("char-table");
    let table = shown.split("As the source files state it").next().unwrap();
    assert!(table.contains("Bore, value 2") && table.contains("Bore, value 3"), "{shown}");
    assert!(!table.lines().any(|line| line == "Bore"), "{shown}");
}

fn agent(shop: &Shop) -> Track {
    let root = |dir: &std::path::Path, id: &str, kind: &str| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
    };
    let base = &shop.0 .0;
    let roots = Arr(vec![root(base, "work", "export"), root(&base.join("in"), "src", "import")]);
    let roots = Roots::from_value(&roots).unwrap();
    let composition = Composition::workspace().unwrap();
    let mut h = InProcessHost::with_agent(plain_host(), "Helper", roots, composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

/// AC-8 and AC-13: an assistant may do it, is named, and does it on its own branch.
#[test]
fn an_assistant_is_named_as_one() {
    let shop = Shop::new("excluded-agent");
    shop.import("a.csv", &["Bore;;5.1;mm;1;10", "Pin;;4.1;mm;1;10"], None);
    {
        let mut open = agent(&shop);
        let done = send(&mut open, EXCLUDE, obj(&[("results", Arr(vec![s("Bore")]))]));
        assert!(done.error.is_none(), "{done:?}");
        let listed = send(&mut open, LIST, obj(&[])).result.unwrap();
        let by = text_at(at(&listed, &["results", "0"]), &["by"]).unwrap();
        assert!(by.starts_with("the assistant Helper, for uid:"), "{by}");
        assert_eq!(at(&listed, &["results", "0", "reason"]), &Null);
        let made = send(&mut open, "report.create_report@1", obj(&[("template", s("char-table"))])).result.unwrap();
        let report = text_at(&made, &["report_id"]).unwrap();
        let params = [("resolved", s(&report)), ("root", s("root:work")), ("name", s("agent.html"))];
        let done = send(&mut open, "report.export_html@1", obj(&params));
        assert!(done.error.is_none(), "{done:?}");
    }
    let html = std::fs::read_to_string(shop.0 .0.join("agent.html")).unwrap();
    assert!(html.contains(">the assistant Helper, for uid:") && html.contains("no reason given"), "{html}");
    // The working branch has not seen it.
    assert_eq!(shop.list(), []);
}

/// AC-15: a file for another program has every result, and its answer says which of them a customer has not seen.
#[test]
fn an_export_for_another_program_says_what_the_reports_leave_out() {
    let shop = Shop::new("excluded-export");
    shop.import("a.csv", &["Bore;;5.1;mm;1;10", "Pin;;4.1;mm;1;10", "Slot;;30;mm;1;10"], None);
    let export = |name: &str| {
        let params = [("stages", s("active")), ("target", s(&format!("root:work/{name}")))];
        let done = shop.0.ok("export.results_aqdef@1", &params);
        (format!("{done:?}"), std::fs::read(shop.0 .0.join(name)).unwrap())
    };
    let (said, before) = export("before.dfq");
    assert!(!said.contains("left out of the reports"), "{said}");
    shop.exclude(&["Slot", "Pin"]);
    let (said, after) = export("after.dfq");
    assert!(said.contains("results_left_out_of_reports"), "{said}");
    assert!(said.contains("contains 2 results that are left out of the reports"), "{said}");
    assert_eq!(before, after);
}

/// AC-16: a long list comes in pages.
#[test]
fn a_long_list_comes_in_pages() {
    let shop = Shop::new("excluded-pages");
    let rows: Vec<String> = (0..1001).map(|n| format!("C{n};;5.1;mm;1;10")).collect();
    shop.import("a.csv", &rows.iter().map(String::as_str).collect::<Vec<_>>(), None);
    let names: Vec<String> = (0..1001).map(|n| format!("C{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    shop.exclude(&names[1..]);
    shop.exclude(&names[..1]);
    let first = shop.0.ok(LIST, &[]);
    assert_eq!((list(&first, &["results"]).len(), at(&first, &["total"])), (1000, &Num(1001.0)));
    assert_eq!(at(&first, &["results", "0", "name"]), &s("C1"));
    let next = at(&first, &["next"]).clone();
    let rest = shop.0.ok(LIST, &[("after", next)]);
    assert_eq!((list(&rest, &["results"]).len(), at(&rest, &["next"])), (1, &Null));
    assert_eq!(at(&rest, &["results", "0", "name"]), &s("C0"));
    assert!(shop.report("char-table").contains("All 1001 results of this project are left out of this report"));
}
