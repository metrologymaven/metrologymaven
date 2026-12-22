//! From a results file to a file of the report with four commands and no ID in any of them, and what the
//! program says when there is no single answer to what a command leaves out.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/program.rs"]
mod program;

use common::{journal_headers, text_at};
use fid_canon::CValue;
use program::Computer;

const TABLE: &str = "characteristic,nominal,lower limit,upper limit,actual,unit\n\
                     Bore,25,24.98,25.02,25.012,mm\nHeight,8,7.975,8.025,8.031,mm\nWidth,60,59.9,60.1,60.04,mm\n";

struct Shop(Computer);

impl Shop {
    /// A project named `label` that has the three results of `TABLE`.
    fn new(name: &str, label: &str) -> Shop {
        let computer = Computer::new(name);
        computer.write("parts.csv", TABLE);
        computer.fid(&["project", "create-project", "--target", "root:work/p", "--label", label]);
        let import = ["import", "results-csv", "--source", "root:src/parts.csv", "--source-software", "Spreadsheet"];
        computer.store(&[&import[..], &["--create-missing"]].concat());
        Shop(computer)
    }
    fn done(&self, args: &[&str]) -> CValue {
        self.0.fid(args)
    }
    fn refused(&self, args: &[&str]) -> String {
        let (code, reply) = self.0.try_fid(args);
        assert_ne!(code, 0, "{args:?}: {reply:?}");
        reply.error.unwrap().message
    }
    fn entries(&self) -> usize {
        journal_headers(&self.0.base.join("work/p")).len()
    }
    /// The files in the export folder, without the project.
    fn files(&self, folder: &str) -> Vec<String> {
        let list = std::fs::read_dir(self.0.base.join(folder)).unwrap();
        let mut names: Vec<_> = list.map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        names.retain(|n| n != "p");
        names.sort();
        names
    }
    /// The approved folders of the computer: ID and kind.
    fn approve(&self, roots: &[(&str, &str)]) {
        let one = |(id, kind): &(&str, &str)| {
            let path = self.0.base.join(id);
            std::fs::create_dir_all(&path).unwrap();
            format!(r#"{{"id":"{id}","kind":"{kind}","path":"{}"}}"#, path.display())
        };
        let roots = roots.iter().map(one).collect::<Vec<_>>().join(",");
        let text = format!(r#"{{"format":"fid-settings/1","values":{{"bus.fs_roots":[{roots}]}}}}"#);
        std::fs::write(self.0.base.join("etc/fiducial/settings.json"), text).unwrap();
    }
}

fn text(v: &CValue, path: &[&str]) -> String {
    text_at(v, path).unwrap_or_else(|| panic!("{path:?}: {v:?}"))
}
fn kinds(shown: &CValue) -> String {
    let CValue::Obj(o) = shown else { panic!("{shown:?}") };
    let CValue::Arr(pages) = &o["pages"] else { panic!("{shown:?}") };
    let text = format!("{pages:?}");
    ["table", "header", "text"].map(|k| format!("{k} {}", text.matches(&format!("Str(\"{k}\")")).count())).join(", ")
}

#[test]
fn a_report_and_its_files_need_no_id() {
    let shop = Shop::new("quick-all", "Gehäuse 7/2");
    let before = shop.entries();
    let made = shop.done(&["report", "create-report", "--template", "char-table"]);
    assert_eq!(shop.entries(), before + 1);
    assert_eq!(text(&made, &["title", "text"]), "Gehäuse 7/2");
    let id = text(&made, &["report_id"]);

    // The same as the longer way.
    let long = shop.done(&["report", "apply-template", "--template", "tmpl:char-table", "--title", "Gehäuse 7/2"]);
    let shown = |id: &str| kinds(&shop.done(&["report", "show-report", "--report", id]));
    assert_eq!(shown(&id), shown(&text(&long, &["report_id"])));
    shop.done(&["journal", "undo"]);

    for (command, names) in [
        ("export-pdf", &["Gehaeuse-7-2.pdf"][..]),
        ("export-html", &["Gehaeuse-7-2.html", "Gehaeuse-7-2.pdf"]),
        ("export-spreadsheet", &["Gehaeuse-7-2.html", "Gehaeuse-7-2.pdf", "Gehaeuse-7-2.xlsx"]),
    ] {
        let wrote = shop.done(&["report", command]);
        assert_eq!(text(&wrote, &["report_id"]), id, "{command}");
        assert_eq!(shop.files("work"), names);
    }
    let wrote = shop.done(&["report", "export-csv"]);
    assert_eq!(text(&wrote, &["report_id"]), id);
    let files = shop.files("work");
    assert!(files.contains(&"Gehaeuse-7-2-meta.json".to_owned()), "{files:?}");
    assert!(std::fs::read(shop.0.base.join("work/Gehaeuse-7-2.pdf")).unwrap().starts_with(b"%PDF"));
    let html = std::fs::read_to_string(shop.0.base.join("work/Gehaeuse-7-2.html")).unwrap();
    assert!(html.contains("Gehäuse 7/2") && !html.contains("Gehäuse 7/2, Gehäuse 7/2"), "the title twice");

    // The file is there: nothing is replaced without a word, and the refusal has both ways on.
    let entries = shop.entries();
    for command in ["export-pdf", "export-html", "export-spreadsheet", "export-csv"] {
        let refusal = shop.refused(&["report", command]);
        for words in ["Gehaeuse-7-2", "root:work", "name", "overwrite"] {
            assert!(refusal.contains(words), "{command} without {words}: {refusal}");
        }
    }
    assert_eq!((shop.entries(), shop.files("work")), (entries, files));
    shop.done(&["report", "export-pdf", "--overwrite"]);
    // A report that an earlier export wrote.
    let digest = text(&wrote, &["report"]);
    shop.done(&["report", "export-pdf", "--resolved", &digest]);
    let named = format!("report-{}.pdf", &digest["sha256:".len()..][..8]);
    assert!(shop.files("work").contains(&named), "{:?}", shop.files("work"));
}

#[test]
fn a_name_gets_its_extension_and_a_wrong_one_is_refused_in_words() {
    let shop = Shop::new("quick-names", "Housing");
    shop.done(&["report", "create-report", "--template", "tmpl:char-table", "--title", "FAI"]);
    shop.done(&["report", "export-pdf", "--name", "first"]);
    shop.done(&["report", "export-pdf", "--name", "v1.2"]);
    shop.done(&["report", "export-pdf", "--name", "third.pdf"]);
    shop.done(&["report", "export-pdf", "--name", "fourth.PDF"]);
    shop.done(&["report", "export-csv", "--base", "fifth.csv"]);
    let files = shop.files("work");
    for name in ["first.pdf", "v1.2.pdf", "third.pdf", "fourth.pdf", "fifth-meta.json"] {
        assert!(files.contains(&name.to_owned()), "{name}: {files:?}");
    }
    let before = shop.entries();
    for (command, flag, name, words) in [
        ("export-pdf", "--name", "a.html", ".pdf"),
        ("export-spreadsheet", "--name", "a.csv", ".xlsx"),
        ("export-csv", "--base", "a.xlsx", ".csv"),
        ("export-pdf", "--name", "Teil 7", "letters"),
        ("export-pdf", "--name", "CON", "letters"),
        ("export-csv", "--base", "Gehäuse", "letters"),
        ("export-pdf", "--name", "", "letters"),
        ("export-csv", "--base", &"a".repeat(125), "at most 128"),
    ] {
        let refusal = shop.refused(&["report", command, flag, name]);
        assert!(refusal.contains("report.export_name_invalid") && refusal.contains(words), "{name}: {refusal}");
    }
    // One of the files of an export is enough for the refusal.
    std::fs::write(shop.0.base.join("work/x-01.csv"), "mine").unwrap();
    let refusal = shop.refused(&["report", "export-csv", "--base", "x"]);
    assert!(refusal.contains("x-01.csv already") && refusal.contains("--base"), "{refusal}");
    std::fs::remove_file(shop.0.base.join("work/x-01.csv")).unwrap();
    for path in ["../a", "sub/a", r"sub\a"] {
        shop.refused(&["report", "export-pdf", "--name", path]);
    }
    assert_eq!((shop.entries(), shop.files("work")), (before, files));
}

#[test]
fn an_export_takes_the_report_changed_last() {
    let shop = Shop::new("quick-last", "P");
    let missing = shop.refused(&["report", "export-pdf"]);
    assert!(missing.contains("report.not_found") && missing.contains("create-report --template"), "{missing}");

    let make = |title: &str| {
        let made = shop.done(&["report", "create-report", "--template", "char-table", "--title", title]);
        text(&made, &["report_id"])
    };
    let (first, second) = (make("One"), make("Two"));
    let wrote = |name: &str| text(&shop.done(&["report", "export-pdf", "--name", name]), &["report_id"]);
    assert_eq!(wrote("a"), second);
    shop.done(&["report", "add-page", "--report", &first]);
    assert_eq!(wrote("b"), first);
    // An export changes nothing in the project, so the undo takes the page back.
    shop.done(&["journal", "undo"]);
    assert_eq!(wrote("c"), second);
    // Its pages are a part of a report too.
    shop.done(&["report", "set-page-layout", "--report", &first, "--size", "A3"]);
    assert_eq!(wrote("d"), first);
    // Keeping the style of a report changes the template and not the report.
    let own = "019a9f00-0009-7000-8000-000000000001";
    shop.done(&["report", "save-template", "--template", own, "--from-report", &first]);
    let third = make("Three");
    shop.done(&["report", "save-style", "--template", own, "--name", "s", "--report", &first]);
    assert_eq!(wrote("e"), third);
}

#[test]
fn an_unknown_template_names_the_known_ones() {
    let shop = Shop::new("quick-unknown", "P");
    let before = shop.entries();
    let long = "x".repeat(200);
    for name in ["char-tabel", "tmpl:nothing", "", "019A9F00-0001-7000-8000-00000000000F", &long] {
        let refusal = shop.refused(&["report", "create-report", "--template", name]);
        for words in ["report.not_found", "char-table", "deviation-summary", "multistage-table"] {
            assert!(refusal.contains(words), "{name} without {words}: {refusal}");
        }
    }
    assert_eq!(shop.entries(), before);

    // A template of the project's own has only an ID.
    let made = shop.done(&["report", "create-report"]);
    assert_eq!(text(&made, &["title", "text"]), "P");
    let own = "019a9f00-0009-7000-8000-000000000001";
    let from = text(&made, &["report_id"]);
    shop.done(&["report", "save-template", "--template", own, "--from-report", &from]);
    shop.done(&["report", "create-report", "--template", own]);
    // The ID of a built-in one.
    shop.done(&["report", "create-report", "--template", "019a9f00-0001-7000-8000-000000000001"]);
}

#[test]
fn an_export_folder_is_only_taken_when_there_is_one() {
    let shop = Shop::new("quick-roots", "P");
    shop.done(&["report", "create-report", "--template", "char-table"]);
    shop.approve(&[("work", "export"), ("out", "export"), ("in", "import")]);
    let before = shop.entries();
    let refusal = shop.refused(&["report", "export-pdf"]);
    for words in ["root_not_found", "root:work", "root:out", "--root"] {
        assert!(refusal.contains(words), "without {words}: {refusal}");
    }
    assert!(!refusal.contains("root:in"), "{refusal}");
    assert_eq!((shop.entries(), shop.files("work").len(), shop.files("out").len()), (before, 0, 0));
    shop.done(&["report", "export-pdf", "--root", "root:out"]);
    assert_eq!(shop.files("out"), ["P.pdf"]);
}
