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

    fn make(&self, command: &str, params: &[(&str, CValue)], name: &str) -> String {
        text_at(&self.0.ok(command, params), &[name]).unwrap()
    }

    /// A run of a new part.
    fn run(&self) -> String {
        let part = self.make("project.create_part@1", &[("label", s("Part"))], "part");
        let revision = self.make("project.create_revision@1", &[("part", s(&part)), ("label", s("A"))], "revision");
        let plan = self.make("project.create_plan@1", &[("revision", s(&revision))], "plan");
        self.make("project.create_run@1", &[("plan", s(&plan)), ("revision", s(&revision))], "run")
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

fn number_at(answer: &CValue, path: &[&str]) -> f64 {
    let CValue::Num(n) = at(answer, path) else { unreachable!("{path:?}: {answer:?}") };
    *n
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
    let answer = h.take(&[]);
    assert_eq!(h.0.entries(), before + 1);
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
    // The project keeps their names, and the statistics their number.
    let left_out = || {
        let set = text_at(&h.0.ok("stats.save_dataset@1", &[("name", s("n")), ("order", s("part-sequence"))]), &["id"]);
        let data = h.0.ok("stats.compute_dataset@1", &[("dataset", s(&set.unwrap()))]);
        match at(&data, &["chars", "0", "files_left_out"]) {
            CValue::Num(n) => n.to_string(),
            other => format!("{other:?}"),
        }
    };
    let links = usize::from(cfg!(unix));
    assert_eq!(left_out(), (2 + links).to_string());
    // The corrected file goes in on the next call; it was never in the project, so it is not "changed".
    h.write("b.csv", &table("P2", &["2"]));
    assert_eq!(files(&h.take(&[("skip_faulty", Bool(true))]), "imported"), ["b.csv"]);
    assert_eq!(left_out(), (1 + links).to_string());
    // Without a good file there is no import that could keep the names, and the answer says so.
    h.write("e.csv", "part;char;value;unit\nP5;Bore;;mm\n");
    let answer = h.take(&[("skip_faulty", Bool(true))]);
    assert_eq!((at(&answer, &["faulty_kept"]), left_out()), (&Bool(false), (1 + links).to_string()));
}

/// A file that was named as unclear is not stored by the command for the others.
#[test]
fn a_remembered_word_takes_in_no_file_that_says_something_else() {
    let h = History::new("history-remembered");
    let command = "stats.import_history@1";
    let own = [("source_software", s("CMM")), ("create_missing", Bool(true))];
    let table =
        |above: &str, part: &str| format!("{above}Characteristic;Part;Actual [mm];LSL;USL\nBore;{part};5.1;1;10\n");
    h.write("../first.csv", &table("", "P0"));
    let first = [&own[..], &[("source", s("root:src/first.csv")), ("limit_unit", s("mm"))]].concat();
    let seen = h.0.ok("import.results_csv@1", &first);
    let reading = text_at(&seen, &["metadata", "reading", "text"]).unwrap();
    h.0.ok("import.results_csv@1", &[&first[..], &[("reading", Str(reading))]].concat());

    h.write("a.csv", &table("", "P1"));
    h.write("b.csv", &table("Limits: um\n", "P2"));
    h.write("c.csv", &table("Units;mm;um;um\n", "P3"));
    let folder = [("folder", s("root:src/history")), own[0].clone(), ("skip_faulty", Bool(true))];
    let seen = h.0.ok(command, &folder);
    assert_eq!(files(&seen, "faulty"), ["b.csv", "c.csv"]);
    let readings = list(&seen, &["readings"]).iter().map(|k| at(k, &["reading"]).clone()).collect();
    let done = h.0.ok(command, &[&folder[..], &[("reading", CValue::Arr(readings))]].concat());
    assert_eq!(files(&done, "imported"), ["a.csv"]);
    assert_eq!(files(&done, "faulty"), ["b.csv", "c.csv"]);

    // Where one file says something else, no command is offered that would answer it with the others.
    let fresh = History::new("history-asked");
    fresh.write("a.csv", &table("", "P1"));
    let why = fresh.0.refused(command, &folder[..2]);
    assert!(why.contains("If that is right: fid stats import-history") && why.contains("--limit-unit row"), "{why}");
    fresh.write("b.csv", &table("Limits: um\n", "P2"));
    let why = fresh.0.refused(command, &folder[..2]);
    assert!(why.contains("line 1 names um") && !why.contains("If that is right"), "{why}");
}

/// More bad files than an entry names count no more when they have come in.
#[test]
fn files_that_were_left_out_come_in_later() {
    let h = History::new("history-many-faulty");
    let bad = |i: usize| format!("part;char;value;unit\nP{i};Bore;;mm\n");
    for i in 0..130 {
        h.write(&format!("{i}.csv"), &if i % 13 == 0 { table(&format!("P{i}"), &["1"]) } else { bad(i) });
    }
    let left_out = || {
        let set = text_at(&h.0.ok("stats.save_dataset@1", &[("name", s("n")), ("order", s("part-sequence"))]), &["id"]);
        let data = h.0.ok("stats.compute_dataset@1", &[("dataset", s(&set.unwrap()))]);
        if let CValue::Num(n) = at(&data, &["chars", "0", "files_left_out"]) {
            *n
        } else {
            -1.0
        }
    };
    let skip = [("skip_faulty", Bool(true))];
    assert_eq!(files(&h.take(&skip), "faulty").len(), 120);
    assert_eq!(left_out(), 120.0);
    for i in (0..130).filter(|i| i % 13 != 0).take(5) {
        h.write(&format!("{i}.csv"), &table(&format!("P{i}"), &["2"]));
    }
    h.take(&skip);
    assert_eq!(left_out(), 115.0);
    for i in (0..130).filter(|i| i % 13 != 0) {
        h.write(&format!("{i}.csv"), &table(&format!("P{i}"), &["2"]));
    }
    h.take(&[]);
    assert_eq!((left_out(), h.parts().len()), (0.0, 130));

    // An inbox that is emptied and filled again: a file that is gone is a lost reading all the same.
    let clear = || {
        for name in std::fs::read_dir(h.0 .0.join("in/history")).unwrap() {
            std::fs::remove_file(name.unwrap().path()).unwrap();
        }
    };
    clear();
    h.write("lost.csv", &bad(200));
    h.write("sub/deep.csv", &bad(201));
    h.write("good.csv", &table("P202", &["1"]));
    h.take(&[("skip_faulty", Bool(true)), ("recursive", Bool(true))]);
    assert_eq!(left_out(), 2.0);
    // The same files once more: nothing new is imported, and their names are there already.
    assert_eq!(at(&h.take(&skip), &["faulty_kept"]), &Bool(true));
    h.write("new.csv", &table("P203", &["1"]));
    std::fs::remove_file(h.0 .0.join("in/history/lost.csv")).unwrap();
    h.take(&skip);
    assert_eq!(left_out(), 2.0);
    h.write("lost.csv", &table("P200", &["1"]));
    h.take(&[]);
    assert_eq!(left_out(), 1.0);
    // Other readings under a name that is in: they are not imported, and not passed over.
    h.write("good.csv", &table("P204", &["2"]));
    h.write("next.csv", &table("P205", &["2"]));
    for _ in 0..2 {
        assert_eq!(files(&h.take(&[]), "changed"), ["good.csv"]);
        assert_eq!(left_out(), 2.0);
    }
    let single =
        [("source", s("root:src/history/good.csv")), ("map", s("root:src/map.json")), ("source_software", s("CMM"))];
    h.0.ok("import.results_csv@1", &[&single[..], &[("create_missing", Bool(true))]].concat());
    assert_eq!(left_out(), 1.0);
    // One file that is changed again and again is one file, and its readings may come in under a new name.
    for n in 0..3 {
        h.write("good.csv", &table(&format!("P50{n}"), &["2"]));
        h.write(&format!("day{n}.csv"), &table(&format!("P60{n}"), &["2"]));
        h.take(&[]);
        assert_eq!(left_out(), 2.0, "{n}");
    }
    h.write("day9.csv", &table("P502", &["2"]));
    h.take(&[]);
    assert_eq!(left_out(), 1.0);
    // An imported file that is damaged and then repaired under its name.
    h.write("day9.csv", &bad(700));
    h.write("day10.csv", &table("P701", &["2"]));
    h.take(&[]);
    assert_eq!(left_out(), 2.0);
    h.write("day9.csv", &table("P700", &["2"]));
    let single = [("source", s("root:src/history/day9.csv")), single[1].clone(), single[2].clone()];
    h.0.ok("import.results_csv@1", &[&single[..], &[("create_missing", Bool(true))]].concat());
    assert_eq!(left_out(), 1.0);
}

/// Bad files beside so many good ones that an entry is full are counted once.
#[test]
fn a_full_entry_has_room_for_what_was_left_out() {
    let h = History::new("history-full-entry");
    let good = |i: usize| table(&format!("P{i}"), &vec!["1"; 1][..]);
    for i in 0..2100 {
        h.write(
            &format!("{i}.csv"),
            &if i % 7 == 0 { "part;char;value;unit\nP;Bore;;mm\n".to_owned() } else { good(i) },
        );
    }
    let skip = [("skip_faulty", Bool(true))];
    let mut calls = 0;
    while at(&h.take(&skip), &["next"]) != &Null {
        calls += 1;
    }
    assert!(calls > 0);
    let set = text_at(&h.0.ok("stats.save_dataset@1", &[("name", s("n")), ("order", s("part-sequence"))]), &["id"]);
    let data = h.0.ok("stats.compute_dataset@1", &[("dataset", s(&set.unwrap()))]);
    assert_eq!(at(&data, &["chars", "0", "files_left_out"]), &CValue::Num(300.0));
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
    let next =
        "fid stats import-history --folder root:src/history --map root:src/map.json --source-software \"CMM 7\" \
                --project root:work/p";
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
    // The headings say what a map would, and a person or a script has to confirm it.
    let done = h.0.store("stats.import_history@1", &no_map);
    assert_eq!((files(&done, "imported"), at(&done, &["results"])), (vec!["a.csv".to_owned()], &s("1")));
}

const HEAD: &str = "part;char;name;value;unit\n";

impl History {
    /// A map with the name of the characteristic too.
    fn named(name: &str) -> History {
        let h = History::new(name);
        let map = MAP.replace(
            r#""header":"char","required":true}"#,
            r#""header":"char","required":false},{"field":"characteristic_name","header":"name","required":false}"#,
        );
        fs::write(h.0 .0.join("in/map.json"), map).unwrap();
        h
    }

    /// The characteristic that each part's value stands under.
    fn characteristics(&self) -> Vec<(String, String)> {
        let options = [("name", s("all")), ("order", s("part-sequence")), ("rows_are", s("pieces"))];
        let set = text_at(&self.0.ok("stats.save_dataset@1", &options), &["id"]).unwrap();
        let data = self.0.ok("stats.compute_dataset@1", &[("dataset", s(&set))]);
        let of = |c: &CValue| {
            let name = text_at(c, &["char"]).unwrap().rsplit('/').next().unwrap().to_owned();
            let piece = |e: &CValue| text_at(e, &["piece"]).unwrap().rsplit(':').next().unwrap().to_owned();
            list(c, &["entries"]).iter().map(|e| (piece(e), name.clone())).collect::<Vec<_>>()
        };
        let mut all: Vec<_> = list(&data, &["chars"]).iter().flat_map(of).collect();
        all.sort();
        all
    }

    fn one_by_one(&self, names: &[&str]) {
        for name in names {
            let single = [
                ("source", s(&format!("root:src/history/{name}"))),
                ("map", s("root:src/map.json")),
                ("source_software", s("CMM")),
                ("create_missing", Bool(true)),
            ];
            self.0.ok("import.results_csv@1", &single);
        }
    }
}

/// A folder gives what its files give one by one, also where names and IDs of characteristics overlap.
#[test]
fn a_folder_gives_what_its_files_give_one_by_one() {
    let files = [
        ("0.csv", "P1;C1;Bore;1;mm\nP2;C2;Bore;2;mm\n"),
        ("1.csv", "P3;C3;Bore;3;mm\n"),
        ("2.csv", "P4;;Bore;4;mm\n"),
        ("3.csv", "P5;C5;Slot;5;mm\nP6;;Slot;6;mm\n"),
        ("4.csv", "P7;;Slot;7;mm\nP8;C8;;8;mm\n"),
        ("5.csv", "P9;C8;Slot;9;mm\n"),
    ];
    let of = |already: usize| {
        let h = History::named(&format!("history-same-{already}"));
        for (name, rows) in files {
            h.write(name, &format!("{HEAD}{rows}"));
        }
        let names = files.map(|(name, _)| name);
        h.one_by_one(&names[..already]);
        if already < names.len() {
            assert_eq!(crate::files(&h.take(&[]), "imported"), names[already..]);
        }
        h.characteristics()
    };
    let alone = of(files.len());
    assert_eq!(alone.iter().find(|(part, _)| part == "P4").unwrap().1, "Bore");
    assert_eq!(of(0), alone);
    assert_eq!(of(1), alone);
}

/// A file that is left out leaves no trace in how the others are linked.
#[test]
fn a_file_left_out_does_not_steer_the_others() {
    let h = History::named("history-steer");
    let rows: String = (0..6000).map(|i| format!("L{i};C1;Bore;1;mm\n")).collect();
    h.write("1.csv", &format!("{HEAD}{rows}"));
    h.write("2.csv", &format!("{HEAD}P2;;Bore;2;mm\n"));
    let answer = h.take(&[("skip_faulty", Bool(true))]);
    assert_eq!((files(&answer, "faulty"), files(&answer, "imported")), (vec!["1.csv".into()], vec!["2.csv".into()]));
    assert_eq!(h.characteristics(), [("P2".to_owned(), "Bore".to_owned())]);
}

/// One file for each part and feature: what one entry cannot hold waits, and nothing is refused.
#[test]
fn thousands_of_small_files_go_in() {
    let h = History::new("history-small");
    for i in 0..2600 {
        h.write(&format!("{i}.csv"), &table(&format!("P{i}"), &["1"]));
    }
    let mut took = 0;
    for _ in 0..5 {
        let answer = h.take(&[]);
        took += files(&answer, "imported").len();
        if at(&answer, &["next"]) == &Null {
            break;
        }
    }
    assert_eq!(took, 2600);
    let parts = h.parts();
    assert_eq!((parts.len(), parts[2599].as_str()), (2600, "P2599"));
}

/// A result file that the program cannot name in a handle is faulty, not only counted.
#[cfg(unix)]
#[test]
fn a_file_with_an_unusable_name_is_named() {
    let h = History::new("history-names");
    h.write("a.csv", &table("P1", &["1"]));
    for name in ["U\u{308}.csv", "a?b.csv", "con.csv", "notes?.txt"] {
        h.write(name, &table("P2", &["2"]));
    }
    let why = h.refused(&[]);
    for part in ["U\\u{308}.csv: ", "a?b.csv: ", "con.csv: ", "rename the file"] {
        assert!(why.contains(part), "{part}: {why}");
    }
    let answer = h.take(&[("skip_faulty", Bool(true))]);
    assert_eq!(files(&answer, "faulty"), ["a?b.csv", "con.csv", "U\\u{308}.csv"]);
    assert_eq!(files(&answer, "ignored"), ["notes?.txt"]);
}

/// How many results got the unit of the caller is said for each file; a folder in which some files state
/// every unit takes the option too.
#[test]
fn the_unit_of_the_caller_is_counted() {
    let h = History::new("history-unit");
    h.write("1.csv", "part;char;value;unit\nP1;Bore;1;in\nP2;Bore;2;in\n");
    h.write("2.csv", "part;char;value;unit\nP3;Bore;3;\nP4;Bore;4;mm\n");
    let answer = h.take(&[("unit", s("mm"))]);
    let filled: Vec<_> = list(&answer, &["imported"]).iter().map(|f| text_at(f, &["units_filled"]).unwrap()).collect();
    assert_eq!((filled, at(&answer, &["units_filled"])), (vec!["0".into(), "1".into()], &s("1")));
    // Without the option nothing was filled, and what has no unit is warned about.
    h.write("3.csv", "part;char;value;unit\nP5;Bore;5;\n");
    let answer = h.take(&[]);
    assert_eq!(at(&answer, &["units_filled"]), &s("0"));
    assert!(format!("{answer:?}").contains("unit_not_stated"), "{answer:?}");
}

/// What only a removed stage holds is not in the project; what another stage holds is said to be there.
#[test]
fn a_duplicate_is_one_of_a_stage_that_is_still_there() {
    let h = History::new("history-stages");
    h.write("a.csv", &table("P1", &["1"]));
    let make = |command: &str, params: &[(&str, CValue)], name: &str| h.make(command, params, name);
    let run = h.run();
    let [_, two] =
        ["One", "Two"].map(|label| make("project.add_stage@1", &[("run", s(&run)), ("label", s(label))], "stage"));
    assert_eq!(files(&h.take(&[("stage", s("Two"))]), "imported"), ["a.csv"]);
    let answer = h.take(&[("stage", s("One"))]);
    assert_eq!(at(&answer, &["duplicates", "0", "stage"]), &s("Two"));
    h.0.ok("project.remove_stage@1", &[("stage", s(&two))]);
    assert_eq!(files(&h.take(&[("stage", s("One"))]), "imported"), ["a.csv"]);
}

/// A file is one file, whichever stage it would go into, and changes no digest, because nobody knows whose it is.
#[test]
fn a_file_that_two_stages_did_not_take_counts_once() {
    let h = History::new("history-two-stages");
    let run = h.run();
    let stages =
        ["One", "Two"].map(|label| h.make("project.add_stage@1", &[("run", s(&run)), ("label", s(label))], "stage"));
    let of_pin = |part: &str| table(part, &["1"]).replace("Bore", "Pin");
    h.write("good.csv", &table("P1", &["1"]));
    h.take(&[("stage", s("One"))]);
    let saved = |stages: &[String]| {
        let mut source = std::collections::BTreeMap::from([("runs".to_owned(), s("all"))]);
        if !stages.is_empty() {
            source.insert("stages".to_owned(), CValue::Arr(stages.iter().map(|id| s(id)).collect()));
        }
        let chars = CValue::Arr(vec![s("Bore")]);
        let def = [("name", s("n")), ("source", CValue::Obj(source)), ("order", s("part-sequence")), ("chars", chars)];
        let def = CValue::Obj(def.map(|(key, value)| (key.to_owned(), value)).into());
        h.make("stats.save_dataset@1", &[("def", def)], "id")
    };
    let set = saved(&[]);
    // Each stage lacks the files that an import into it passed over, also when the next import goes into another one.
    let of_stages = || {
        stages.each_ref().map(|stage| {
            let data = h.0.ok("stats.compute_dataset@1", &[("dataset", s(&saved(std::slice::from_ref(stage))))]);
            number_at(&data, &["chars", "0", "files_left_out"])
        })
    };
    let seen = |count: f64| {
        let data = h.0.ok("stats.compute_dataset@1", &[("dataset", s(&set))]);
        let summary = h.0.ok("stats.compute_summary@1", &[("dataset", s(&set))]);
        assert_eq!(at(&data, &["chars", "0", "files_left_out"]), &CValue::Num(count));
        assert_eq!(at(&summary, &["summaries", "0", "files_left_out"]), &CValue::Num(count));
        assert_eq!(at(&summary, &["summaries", "0", "rows_left_out"]), &CValue::Num(0.0));
        text_at(&data, &["digest"]).unwrap()
    };
    let digest = seen(0.0);
    for (n, stage) in ["One", "Two"].into_iter().enumerate() {
        h.write("good.csv", &table(&format!("P2{n}"), &["2"]));
        h.write("bad.csv", "part;char;value;unit\nP3;Bore;;mm\n");
        h.write(&format!("pin{n}.csv"), &of_pin(&format!("P4{n}")));
        h.take(&[("stage", s(stage)), ("skip_faulty", Bool(true))]);
        assert_eq!(seen(2.0), digest);
        assert_eq!(of_stages(), [2.0, if n == 0 { 0.0 } else { 2.0 }]);
    }
    // The last content of the one, and the other one corrected.
    h.write("good2.csv", &table("P21", &["2"]).replace("Bore", "Pin"));
    h.write("bad.csv", &of_pin("P3"));
    h.take(&[("stage", s("One"))]);
    assert_eq!(seen(1.0), digest);
    std::fs::rename(h.0 .0.join("in/history/good.csv"), h.0 .0.join("in/history/good3.csv")).unwrap();
    h.take(&[("stage", s("One"))]);
    assert_ne!(seen(0.0), digest);
    assert_eq!(of_stages(), [0.0, 0.0]);
    // One that is in and cannot be read any more: the answer is the same with and without a new file beside it.
    #[cfg(unix)]
    {
        let good = h.0 .0.join("in/history/good2.csv");
        std::fs::remove_file(&good).unwrap();
        std::os::unix::fs::symlink("nowhere", &good).unwrap();
        let kept = || at(&h.take(&[("skip_faulty", Bool(true))]), &["faulty_kept"]).clone();
        h.write("pin9.csv", &of_pin("P9"));
        assert_eq!((kept(), kept()), (Bool(false), Bool(false)));
        seen(0.0);
    }
}

#[test]
fn the_folder_can_be_the_whole_import_folder() {
    let h = History::new("history-root");
    fs::write(h.0 .0.join("in/a.csv"), table("P1", &["1"])).unwrap();
    let params = [("folder", s("root:src")), ("map", s("root:src/map.json")), ("source_software", s("CMM"))];
    let why = h.0.refused("stats.import_history@1", &params);
    assert!(why.contains("a folder inside it"), "{why}");
}

/// An import folder around the project opens it for reading only, so the next command does not go through it.
#[test]
fn the_next_command_names_the_project_where_it_can_be_written() {
    let h = History::new("history-next");
    let rows = |file: usize| (0..4000).map(|i| format!("F{file}-{i};Bore;1;mm\n")).collect::<String>();
    for file in 1..=2 {
        h.write(&format!("{file}.csv"), &format!("part;char;value;unit\n{}", rows(file)));
    }
    let base = &h.0 .0;
    let root = |id: &str, kind: &str, dir: &std::path::Path| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
    };
    let roots = CValue::Arr(vec![root("all", "import", base), root("work", "export", base)]);
    let roots = fid_bus::policy::fs::Roots::from_value(&roots).unwrap();
    let mut t = host(plain_host(), fid_bus_api::PortKind::Cli, roots);
    t.open_project(fid_compose::ProjectRef::Handle("root:work/p".into()), fid_store::OpenMode::Write).unwrap();
    let folder =
        [("folder", s("root:all/in/history")), ("map", s("root:all/in/map.json")), ("source_software", s("C"))];
    let answer = send(&mut tracker(t.into_transport()), "stats.import_history@1", obj(&folder));
    let next = text_at(answer.result.as_ref().unwrap(), &["next"]).unwrap();
    assert!(next.ends_with("--project root:work/p"), "{next}");
}

/// A dry run writes nothing and says what would go in. A command whose answer has a new ID has none for it.
#[test]
fn a_dry_run_writes_nothing() {
    let h = History::new("history-dry");
    h.write("a.csv", &table("P1", &["1"]));
    let before = h.0.entries();
    let answer = h.0.dry("stats.import_history@1", &h.params(&[]));
    assert!(answer.error.is_none(), "{answer:?}");
    assert_eq!(h.0.entries(), before);
    let shown = answer.result.unwrap();
    let CValue::Arr(events) = at(&shown, &["events"]) else { panic!("{shown:?}") };
    assert_eq!(events.len(), 1);
    let shown = at(&shown, &["answer"]);
    assert_eq!((files(shown, "imported"), at(shown, &["dry_run"])), (vec!["a.csv".to_owned()], &Bool(true)));
    let single =
        [("source", s("root:src/history/a.csv")), ("map", s("root:src/map.json")), ("source_software", s("C"))];
    let single = [&single[..], &[("create_missing", Bool(true))]].concat();
    let report = h.0.dry("import.results_csv@1", &single).result.unwrap();
    assert_eq!(at(&report, &["answer", "entity_counts", "results.transcribed_result"]), &s("1"));
    assert_eq!(at(&report, &["answer", "dry_run"]), &Bool(true));
    let CValue::Arr(events) = at(&report, &["events"]) else { panic!("{report:?}") };
    assert_eq!(events.len(), 1);
    let part = h.0.dry("project.create_part@1", &[("label", s("P"))]).result.unwrap();
    assert!(matches!(&part, CValue::Obj(o) if o.keys().collect::<Vec<_>>() == ["events"]), "{part:?}");
    assert_eq!(h.0.entries(), before);
}

/// REQ-RPT.CATALOG.IMPORT.BATCH-013 to 015: a folder of tables without a map.
#[test]
fn tables_that_nobody_described_are_shown_first() {
    let h = History::new("history-shown");
    let folder = [("folder", s("root:src/history")), ("source_software", s("CMM"))];
    let command = "stats.import_history@1";
    h.write("a1.csv", "Part;Feature;Actual [mm]\nP1;Bore;10,5\nP1;Pin;4\n");
    h.write("a2.csv", "Part;Feature;Actual [mm]\nP2;Bore;10\nP2;Pin;4\n");
    h.write("b.csv", "Merkmal;Istwert;Einheit\nNut;3,5;mm\n");
    let before = h.0.entries();
    let seen = h.0.ok(command, &folder);
    assert_eq!((h.0.entries(), files(&seen, "imported")), (before, vec![]));
    let kinds = list(&seen, &["readings"]);
    let of = |i: usize, key: &str| text_at(&kinds[i], &[key]).unwrap();
    assert_eq!(
        (kinds.len(), of(0, "first"), of(0, "files"), of(0, "results")),
        (2, "a1.csv".into(), "2".into(), "4".into())
    );
    assert!(of(0, "reading").contains("decimal=comma,characteristic=2,part=1,actual=3,all=mm"), "{}", of(0, "reading"));
    let next = text_at(&seen, &["next"]).unwrap();
    assert!(
        next.starts_with("fid stats import-history --folder root:src/history")
            && next.matches("--reading").count() == 2,
        "{next}"
    );

    // Only for these files, and only if every table has its reading.
    let readings: Vec<CValue> = kinds.iter().map(|k| at(k, &["reading"]).clone()).collect();
    let with = |readings: &[CValue]| [&folder[..], &[("reading", CValue::Arr(readings.to_vec()))]].concat();
    let why = h.0.refused(command, &with(&readings[..1]));
    assert!(why.contains("b.csv") && why.contains("reading_headings_missing"), "{why}");
    h.write("c.csv", "Merkmal;Istwert;Einheit\nNut;3,6;mm\n");
    let why = h.0.refused(command, &with(&readings));
    assert!(why.contains("reading_of_another_file"), "{why}");
    fs::remove_file(h.0 .0.join("in/history/c.csv")).unwrap();
    let done = h.0.ok(command, &with(&readings));
    assert_eq!((h.0.entries(), files(&done, "imported").len(), at(&done, &["results"])), (before + 1, 3, &s("5")));

    // The same headings read in two ways are not one kind.
    h.write("d1.csv", "Feature;LSL;USL;Actual\nBore;9.95;10.05;10.01\n");
    h.write("d2.csv", "Feature;LSL;USL;Actual\nBore;-0.05;0.05;10.01\n");
    let why = h.0.refused(command, &folder);
    assert!(why.contains("d2.csv") && why.contains("look like allowed deviations"), "{why}");
}

/// What `--skip-faulty` stores is what was shown, whatever else has the same headings.
#[test]
fn a_folder_stores_only_the_tables_that_were_shown() {
    let h = History::new("history-as-shown");
    let folder = [("folder", s("root:src/history")), ("source_software", s("CMM"))];
    let skip = [&folder[..], &[("skip_faulty", Bool(true))]].concat();
    let command = "stats.import_history@1";
    let head = "Feature;Part;Nominal;Lower limit;Upper limit;Actual";
    let file = |unit: &str, row: &str| format!("Units: {unit}\n{head}\n{row}\n");
    h.write("a.csv", &file("mm", "Bore;1;10;9.95;10.05;10.01"));
    h.write("b.csv", &file("inch", "Bore;2;10;9.95;10.05;10.02"));
    h.write("c.csv", &file("mm", "Bore;3;10;-0.05;0.05;10.03"));
    h.write("d.csv", &file("mm", "Bore;4;10;9,95;10,05;10,04"));
    h.write("e.csv", &file("mm", "Bore;5;10;9.95;10.05;10.4"));
    let before = h.0.entries();
    let seen = h.0.ok(command, &skip);
    assert_eq!(h.0.entries(), before);
    let kinds = list(&seen, &["readings"]);
    let rows = format!("{:?}", at(&kinds[0], &["as_it_would_be_stored"]));
    // The row that is farthest off is in a later file.
    assert!(rows.contains("e.csv, ") && rows.contains("10.4"), "{rows}");
    let readings: Vec<CValue> = kinds.iter().map(|k| at(k, &["reading"]).clone()).collect();
    let with = [&skip[..], &[("reading", CValue::Arr(readings))]].concat();

    // One that has changed since is not stored, and nothing else either.
    h.write("a.csv", &file("mm", "Bore;1;10;9.95;10.05;10.02"));
    let why = h.0.refused(command, &with);
    assert!(why.contains("reading_of_another_file"), "{why}");
    assert_eq!(h.0.entries(), before);
    h.write("a.csv", &file("mm", "Bore;1;10;9.95;10.05;10.01"));

    let done = h.0.ok(command, &with);
    let (faulty, shown) = (files(&done, "faulty"), files(&seen, "faulty"));
    assert_eq!(faulty, shown);
    assert!(faulty.contains(&"b.csv".to_owned()) && faulty.contains(&"c.csv".to_owned()), "{faulty:?}");
    let count = text_at(&kinds[0], &["files"]).unwrap();
    assert_eq!(files(&done, "imported").len().to_string(), count, "{done:?}");
    assert_eq!(at(&done, &["results"]), at(&kinds[0], &["results"]));
}

/// A notice of a later file is not lost behind the first one with the same headings.
#[test]
fn a_later_table_keeps_its_warnings() {
    let h = History::new("history-later");
    h.write("a.csv", "Part;Feature;Actual [mm]\nP1;Bore;10.5\n");
    h.write("b.csv", "Part;Feature;Actual [mm]\nP2;Bore;10.6\nInspector: Ada;;\n");
    let seen = h.0.ok("stats.import_history@1", &[("folder", s("root:src/history")), ("source_software", s("CMM"))]);
    let said = format!("{:?}", at(&list(&seen, &["readings"])[0], &["warnings"]));
    assert!(said.contains("b.csv: ") && said.contains("Inspector: Ada"), "{said}");
}

/// The same with the columns of an earlier import, which the tables alone would not give.
#[test]
fn an_earlier_reading_lets_no_other_table_in() {
    let h = History::new("history-earlier");
    let command = "stats.import_history@1";
    let own = [("source_software", s("CMM")), ("create_missing", Bool(true))];
    let head = "Feature;Actual [mm];Low [mm];High [mm]\n";
    h.write("../first.csv", &format!("{head}Bore;10.02;9.95;10.05\n"));
    let first = [&own[..], &[("source", s("root:src/first.csv"))]].concat();
    let seen = h.0.ok("import.results_csv@1", &first);
    let reading = text_at(&seen, &["metadata", "reading", "text"]).unwrap();
    let reading = reading.replace("actual=2", "lower=3,upper=4,actual=2");
    h.0.ok("import.results_csv@1", &[&first[..], &[("reading", Str(reading))]].concat());

    h.write("a.csv", &format!("{head}Bore;10.01;9.95;10.05\n"));
    h.write("b.csv", &format!("{head}Bore;10.03;-0.05;0.05\n"));
    let folder = [("folder", s("root:src/history")), own[0].clone(), ("skip_faulty", Bool(true))];
    let seen = h.0.ok(command, &folder);
    assert_eq!(files(&seen, "faulty"), ["b.csv"]);
    let readings = list(&seen, &["readings"]).iter().map(|k| at(k, &["reading"]).clone()).collect();
    let done = h.0.ok(command, &[&folder[..], &[("reading", CValue::Arr(readings))]].concat());
    assert_eq!((files(&done, "imported"), files(&done, "faulty")), (vec!["a.csv".into()], vec!["b.csv".into()]));
}

/// The decimal mark of a later file is named, and a workbook with other numbers is read as it was shown.
#[test]
fn a_later_table_shows_its_decimal_mark() {
    let h = History::new("history-mark");
    let folder = [("folder", s("root:src/history")), ("source_software", s("CMM"))];
    h.write("a.csv", "Feature;Actual [mm]\nA;10\n");
    h.write("b.csv", "Feature;Actual [mm]\nB;1,234\n");
    let seen = h.0.ok("stats.import_history@1", &folder);
    let kinds = list(&seen, &["readings"]);
    let said = format!("{:?}", at(&kinds[0], &["warnings"]));
    assert!(kinds.len() == 1 && said.contains("b.csv: ") && said.contains("not a number of thousands"), "{said}");
}

/// Without `file=` a reading is for every table with its headings, also for one that says too little alone.
#[test]
fn a_reading_without_a_file_needs_no_recognition() {
    let h = History::new("history-by-hand");
    let source = [("source", s("root:src/t.csv")), ("source_software", s("CMM")), ("create_missing", Bool(true))];
    h.write("../t.csv", "Feature;Value;Reading\nA;1.5;2.5\n");
    h.write("a.csv", "Feature;Value;Reading\nA;1.5;2.5\n");
    let why = h.0.refused("import.results_csv@1", &source);
    assert!(why.contains("headings_unclear"), "{why}");
    let mark = fid_io_res::csv::reading::headings_of(&["Feature", "Value", "Reading"]);
    let reading = format!("headings={mark},separator=semicolon,decimal=point,characteristic=1,actual=2,all=mm");
    let folder = [("folder", s("root:src/history")), ("source_software", s("CMM"))];
    let all = [&folder[..], &[("reading", CValue::Arr(vec![Str(reading)]))]].concat();
    assert_eq!(files(&h.0.ok("stats.import_history@1", &all), "imported"), ["a.csv"]);
}

/// One table does not take the limits of another, and one that is not clear does not push out the clear ones.
#[test]
fn the_clearest_table_speaks_for_its_headings() {
    let command = "stats.import_history@1";
    let head = "Feature;LSL [mm];USL [mm];Actual [mm]\n";
    let folder = [("folder", s("root:src/history")), ("source_software", s("CMM")), ("skip_faulty", Bool(true))];
    let run = |h: &History, imported: &[&str], faulty: &[&str]| {
        let seen = h.0.ok(command, &folder);
        assert_eq!(files(&seen, "faulty"), faulty, "{seen:?}");
        let readings = list(&seen, &["readings"]).iter().map(|k| at(k, &["reading"]).clone()).collect();
        let done = h.0.ok(command, &[&folder[..], &[("reading", CValue::Arr(readings))]].concat());
        assert_eq!(
            (files(&done, "imported"), files(&done, "faulty")),
            (
                imported.iter().map(|n| (*n).into()).collect(),
                faulty.iter().map(|n| (*n).into()).collect::<Vec<String>>()
            )
        );
        format!("{seen:?}")
    };
    // Allowed deviations first, then limits.
    let h = History::new("history-clearest");
    h.write("a.csv", &format!("{head}Bore;-0.05;0.05;10.03\n"));
    h.write("b.csv", &format!("{head}Bore;9.95;10.05;10.09\n"));
    let seen = run(&h, &["b.csv"], &["a.csv"]);
    assert!(seen.contains("limits 9.95 to 10.05"), "{seen}");

    // Both in one table, then two clear ones.
    let h = History::new("history-clear-ones");
    h.write("a.csv", &format!("{head}Bore;-0.05;0.05;10.03\nPin;9.95;10.05;10.01\n"));
    h.write("b.csv", &format!("{head}Bore;-0.05;0.05;10.02\n"));
    h.write("c.csv", &format!("{head}Bore;-0.05;0.05;10.01\n"));
    run(&h, &["b.csv", "c.csv"], &["a.csv"]);
}

/// What the last of many files says is there, or that something was left out.
#[test]
fn notices_of_many_files_are_not_lost() {
    let h = History::new("history-notices");
    for i in 0..120 {
        h.write(&format!("a{i}.csv"), &format!("Feature;Actual [mm]\nA;{i}\n"));
    }
    h.write("z.csv", "Feature;Actual [mm]\nZ;1.234\nInspector: Ada\n");
    let folder = [("folder", s("root:src/history")), ("source_software", s("CMM"))];
    let seen = h.0.ok("stats.import_history@1", &folder);
    let said = format!("{:?}", at(&list(&seen, &["readings"])[0], &["warnings"]));
    assert!(said.contains("not a number of thousands") && said.contains("Inspector: Ada"), "{said}");
}

/// The unit of a table is its own, also where another table with these headings has more columns.
#[test]
fn a_table_in_inch_does_not_become_one_in_mm() {
    let command = "stats.import_history@1";
    let folder = [("folder", s("root:src/history")), ("source_software", s("CMM")), ("skip_faulty", Bool(true))];
    let tables =
        [("a", "inch", "A;0.394;"), ("b", "mm", "B;10.01;OK"), ("c", "inch", "C;0.395;"), ("d", "mm", "D;9.99;OK")];
    for order in [[0, 1, 2, 3], [1, 0, 3, 2]] {
        let h = History::new(&format!("history-inch-{}", order[0]));
        for (i, table) in order.iter().enumerate() {
            let (_, unit, row) = tables[*table];
            h.write(&format!("{i}.csv"), &format!("Units: {unit}\nFeature;Actual;Result\n{row}\n"));
        }
        let seen = h.0.ok(command, &folder);
        assert_eq!(files(&seen, "faulty").len(), 2, "{seen:?}");
        let readings = list(&seen, &["readings"]).iter().map(|k| at(k, &["reading"]).clone()).collect();
        h.0.ok(command, &[&folder[..], &[("reading", CValue::Arr(readings))]].concat());
        let options = [("name", s("all")), ("order", s("part-sequence")), ("rows_are", s("pieces"))];
        let set = text_at(&h.0.ok("stats.save_dataset@1", &options), &["id"]).unwrap();
        let data = h.0.ok("stats.compute_dataset@1", &[("dataset", s(&set))]);
        let stored = |c: &CValue| {
            let name = text_at(c, &["char"]).unwrap().rsplit('/').next().unwrap().to_owned();
            (name, text_at(c, &["unit"]).unwrap())
        };
        let stored: Vec<_> = list(&data, &["chars"]).iter().map(stored).collect();
        assert_eq!(stored, [("B".into(), "mm".into()), ("D".into(), "mm".into())]);
    }
}

/// The table that gives the reading can be left out itself. Its decimal mark is not that of the others then.
#[test]
fn a_shown_folder_can_be_stored_whatever_its_decimal_marks() {
    let command = "stats.import_history@1";
    let folder = [("folder", s("root:src/history")), ("source_software", s("CMM")), ("skip_faulty", Bool(true))];
    for (i, [b, e]) in [["10,01", "10.02"], ["10.01", "10,02"]].into_iter().enumerate() {
        let h = History::new(&format!("history-marks-{i}"));
        for (name, row) in [("a", "A;5;".to_owned()), ("b", format!("B;{b};OK")), ("e", format!("D;{e};"))] {
            h.write(&format!("{name}.csv"), &format!("Units: mm\nFeature;Actual;Result\n{row}\n"));
        }
        let seen = h.0.ok(command, &folder);
        let readings = list(&seen, &["readings"]).iter().map(|k| at(k, &["reading"]).clone()).collect();
        let done = h.0.ok(command, &[&folder[..], &[("reading", CValue::Arr(readings))]].concat());
        assert_eq!(files(&done, "faulty"), files(&seen, "faulty"));
        assert_eq!(files(&done, "imported"), ["a.csv", "e.csv"], "{seen:?}");
    }
}

/// The decimal comma of a second file and the units of all files stand in the answer.
#[test]
fn the_marks_and_units_of_later_tables_are_shown() {
    let h = History::new("history-units");
    h.write("a.csv", "Feature;Actual;Unit\nA;10;mm\n");
    h.write("b.csv", "Feature;Actual;Unit\nB;1,5;mm\n");
    h.write("c.csv", "Feature;Actual;Unit\nC;0,4;in\n");
    let folder = [("folder", s("root:src/history")), ("source_software", s("CMM"))];
    let seen = h.0.ok("stats.import_history@1", &folder);
    let kind = &list(&seen, &["readings"])[0];
    let said = format!("{:?}", at(kind, &["warnings"]));
    assert!(said.contains("b.csv: ") && said.contains("decimal comma, so 1,5 is 1.5"), "{said}");
    assert!(said.contains("units: mm 2, in 1"), "{said}");
    let rows = format!("{:?}", at(kind, &["as_it_would_be_stored"]));
    assert!(rows.contains("c.csv, line 2: C: measured 0.4 in"), "{rows}");
}
