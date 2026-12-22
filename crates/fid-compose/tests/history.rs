//! `stats.import_history@1`: a folder of result files into the open project (RPT.CATALOG.IMPORT.BATCH).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;

use common::*;
use fid_canon::CValue::{self, Bool, Null, Str};
use lab::*;
use std::fs;

const MAP: &str = r#"{"schema":"colmap@1","id":"test.history","version":"1.0.0","layout":"long",
"dialect":{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"},
"columns":[{"field":"part_id","header":"part","required":true},{"field":"characteristic_id","header":"char","required":true},
{"field":"actual","header":"value","required":true},{"field":"unit","header":"unit","required":false}]}"#;
const DFQ: &str = "K0100 1\nK1001 D1\nK1900 source_software=V\nK2001/1 Bore\nK2142/1 mm\nK0001/1 7\n";

struct History(Lab);

impl History {
    fn new(name: &str) -> History {
        let lab = Lab::new(name);
        fs::create_dir(lab.0.join("in/history")).unwrap();
        fs::write(lab.0.join("in/map.json"), MAP).unwrap();
        History(lab)
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0 .0.join("in/history").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn params(&self, more: &[(&'static str, CValue)]) -> Vec<(&'static str, CValue)> {
        let own = [("folder", s("root:in/history")), ("map", s("root:in/map.json")), ("source_software", s("CMM"))];
        let own = own.map(|(k, v)| if let Str(t) = v { (k, Str(t.replace("root:in", "root:src"))) } else { (k, v) });
        [&own, more].concat()
    }

    fn take(&self, more: &[(&'static str, CValue)]) -> CValue {
        self.0.ok("stats.import_history@1", &self.params(more))
    }

    fn refused(&self, more: &[(&'static str, CValue)]) -> String {
        self.0.refused("stats.import_history@1", &self.params(more))
    }

    /// The parts of all results, in the order of the statistics.
    fn parts(&self) -> Vec<String> {
        let options = [("name", s("all")), ("order", s("part-sequence")), ("rows_are", s("pieces"))];
        let set = text_at(&self.0.ok("stats.save_dataset@1", &options), &["id"]).unwrap();
        let data = self.0.ok("stats.compute_dataset@1", &[("dataset", s(&set))]);
        let part = |e: &CValue| text_at(e, &["piece"]).unwrap().rsplit(':').next().unwrap().to_owned();
        list(&data, &["chars"]).iter().flat_map(|c| list(c, &["entries"])).map(part).collect()
    }
}

/// One part and its values of Bore.
fn table(part: &str, values: &[&str]) -> String {
    let rows: String = values.iter().map(|v| format!("{part};Bore;{v};mm\n")).collect();
    format!("part;char;value;unit\n{rows}")
}

fn files(answer: &CValue, key: &str) -> Vec<String> {
    let name = |v: &CValue| if let Str(t) = v { t.clone() } else { text_at(v, &["file"]).unwrap() };
    list(answer, &[key]).iter().map(name).collect()
}

#[test]
fn a_folder_goes_in_by_name_and_only_once() {
    let h = History::new("history-order");
    h.write("part10.csv", &table("P10", &["3"]));
    h.write("part2.csv", &table("P2", &["1"]));
    h.write("Part3.csv", &table("P3", &["2"]));
    h.write("series.dfq", DFQ);
    h.write("notes.txt", "x");
    h.write("~$open.xlsx", "x");
    h.write("2023/old.csv", &table("P0", &["9"]));
    let before = h.0.entries();
    let dry = h.0.call("stats.import_history@1", &h.params(&[]));
    assert!(dry.error.is_none());
    assert_eq!(h.0.entries(), before + 1);
    let answer = dry.result.unwrap();
    let in_order = ["part2.csv", "Part3.csv", "part10.csv", "series.dfq"];
    assert_eq!(files(&answer, "imported"), in_order);
    assert_eq!(files(&answer, "ignored"), ["2023/", "notes.txt", "~$open.xlsx"]);
    assert_eq!((at(&answer, &["results"]), at(&answer, &["left"]), at(&answer, &["next"])), (&s("4"), &s("0"), &Null));
    assert_eq!(h.parts(), ["P2", "P3", "P10", "D1"]);

    // Again, with a copy, a changed file and one that was imported by itself.
    h.write("copy of part2.csv", &table("P2", &["1"]));
    h.write("Part3.csv", &table("P3", &["2.5"]));
    h.write("single.csv", &table("P4", &["4"]));
    let single = [
        ("source", s("root:src/history/single.csv")),
        ("map", s("root:src/map.json")),
        ("source_software", s("CMM")),
        ("create_missing", Bool(true)),
    ];
    h.0.ok("import.results_csv@1", &single);
    let answer = h.take(&[]);
    assert!(files(&answer, "imported").is_empty());
    assert_eq!(files(&answer, "changed"), ["Part3.csv"]);
    let twice = ["copy of part2.csv", "part2.csv", "part10.csv", "series.dfq", "single.csv"];
    assert_eq!(files(&answer, "duplicates"), twice);
    assert_eq!(at(&answer, &["duplicates", "0", "same_as"]), &s("root://src/history/part2.csv"));

    let answer = h.take(&[("recursive", Bool(true))]);
    assert_eq!(files(&answer, "imported"), ["2023/old.csv"]);
    assert_eq!(h.parts(), ["P2", "P3", "P10", "D1", "P4", "P0"]);
    h.0.ok("journal.undo@1", &[]);
    // The undo also took back the data set of the last question.
    h.0.ok("journal.undo@1", &[]);
    assert_eq!(h.parts(), ["P2", "P3", "P10", "D1", "P4"]);
}

#[test]
fn every_faulty_file_is_named_and_can_be_left_out() {
    let h = History::new("history-faulty");
    h.write("a.csv", &table("P1", &["1"]));
    h.write("b.csv", "part;char;value;unit\nP2;Bore;2;mm\nP2;Bore;;mm\n");
    h.write("c.dfq", "K0100 1\nnonsense\n");
    h.write("d.csv", &table("P4", &["4"]));
    #[cfg(unix)]
    std::os::unix::fs::symlink("a.csv", h.0 .0.join("in/history/link.csv")).unwrap();
    let why = h.refused(&[]);
    for part in ["stats.import_faulty", "b.csv: line 3: malformed actual", "c.dfq: line 2: ", "skip_faulty"] {
        assert!(why.contains(part), "{part}: {why}");
    }
    #[cfg(unix)]
    assert!(why.contains("link.csv: it is a symbolic link"), "{why}");
    let answer = h.take(&[("skip_faulty", Bool(true))]);
    assert_eq!(files(&answer, "imported"), ["a.csv", "d.csv"]);
    assert_eq!(files(&answer, "faulty").iter().filter(|f| *f != "link.csv").count(), 2, "{answer:?}");
    // The corrected file goes in on the next call; it was never in the project, so it is not "changed".
    h.write("b.csv", &table("P2", &["2"]));
    assert_eq!(files(&h.take(&[("skip_faulty", Bool(true))]), "imported"), ["b.csv"]);
}

#[test]
fn what_does_not_fit_waits_for_the_next_command() {
    let h = History::new("history-large");
    let parts = |file: usize, n: usize| {
        let row = |i: usize| format!("F{file}-{i};Bore;25.{i:04};mm\n");
        format!("part;char;value;unit\n{}", (0..n).map(row).collect::<String>())
    };
    for file in 1..=4 {
        h.write(&format!("{file}.csv"), &parts(file, 1500));
    }
    // A name that has to be quoted.
    let software = [("source_software", s("CMM 7"))];
    let params: Vec<_> = h.params(&[]).into_iter().filter(|(k, _)| *k != "source_software").chain(software).collect();
    let call = || h.0.ok("stats.import_history@1", &params);
    let first = call();
    let went_in = files(&first, "imported").len();
    assert!((1..4).contains(&went_in), "{first:?}");
    assert_eq!(at(&first, &["left"]), &s(&(4 - went_in).to_string()));
    let next = "fid stats import-history --folder root:src/history --map root:src/map.json --source-software \"CMM 7\"";
    assert_eq!(at(&first, &["next"]), &s(next));
    let mut calls = 1;
    let mut answer = first;
    while at(&answer, &["next"]) != &Null {
        answer = call();
        calls += 1;
        assert!(calls < 5, "{answer:?}");
    }
    assert_eq!(files(&answer, "duplicates").len() + files(&answer, "imported").len(), 4);
    let parts = h.parts();
    assert_eq!((parts.len(), parts[0].as_str(), parts[5999].as_str()), (6000, "F1-0", "F4-1499"));

    // One file that no call can hold.
    h.write("5.csv", &parts_of_one_file());
    let why = h.refused(&[]);
    assert!(why.contains("5.csv: ") && why.contains("the file has 6000 results"), "{why}");
}

fn parts_of_one_file() -> String {
    let row = |i: usize| format!("G{i};Bore;25.{i:04};mm\n");
    format!("part;char;value;unit\n{}", (0..6000).map(row).collect::<String>())
}

#[test]
fn a_folder_outside_the_approved_ones_is_refused() {
    let h = History::new("history-roots");
    h.write("a.csv", &table("P1", &["1"]));
    let with = |folder: &str| {
        let params = [("folder", s(folder)), ("map", s("root:src/map.json")), ("source_software", s("CMM"))];
        h.0.refused("stats.import_history@1", &params)
    };
    for folder in ["/tmp", "root:src/../x", "root:src/nothing", "root:work/p", "root:src/history/a.csv"] {
        println!("{folder}: {}", with(folder));
    }
    let no_map = [("folder", s("root:src/history")), ("source_software", s("CMM"))];
    let why = h.0.refused("stats.import_history@1", &no_map);
    assert!(why.contains("which column holds what"), "{why}");
}
