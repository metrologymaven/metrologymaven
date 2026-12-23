//! From an imported results file to a report, with nothing but the `fid` program: create a report from a
//! built-in template, look at it, and write it as PDF and HTML into an approved folder. The numbers are
//! then read back from both files and compared with what the file of the import says.
//!
//! The approved folders are a machine setting, which no variable or flag can move. So the program runs in a
//! mount namespace of its own, in which `/etc` is a temporary folder.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{journal_headers, new_project, temp_dir, text_at};
use fid_canon::CValue;
use fid_project::Uuid;
use fid_report::balloon::{auto_text::extract_pdf_page, sheet::SheetId};
use fid_surface::Envelope;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// A computer of its own: `etc`, a home, an import folder and an export folder, both approved.
struct Computer {
    base: PathBuf,
    unshare: &'static [&'static str],
}

/// The options with which this user gets a mount namespace.
fn namespace() -> &'static [&'static str] {
    let options: [&[&str]; 2] = [&["-m"], &["-r", "-m"]];
    let works = |o: &&&[&str]| {
        let mount = ["sh", "-c", "mount --bind /tmp /mnt"];
        let ran = Command::new("unshare").args(**o).args(mount).stderr(Stdio::null()).status();
        ran.is_ok_and(|s| s.success())
    };
    options.iter().find(works).copied().expect("this test needs a mount namespace (`unshare -rm`)")
}

impl Computer {
    fn new(name: &str) -> Computer {
        let base = temp_dir(name);
        for folder in ["etc/fiducial", "home", "in", "out", "work"] {
            std::fs::create_dir_all(base.join(folder)).unwrap();
        }
        let root =
            |id: &str, kind: &str| format!(r#"{{"id":"{id}","kind":"{kind}","path":"{}"}}"#, base.join(id).display());
        let roots = [root("in", "import"), root("out", "export"), root("work", "export")].join(",");
        let settings = format!(r#"{{"format":"fid-settings/1","values":{{"bus.fs_roots":[{roots}]}}}}"#);
        std::fs::write(base.join("etc/fiducial/settings.json"), settings).unwrap();
        new_project(&base.join("work"));
        Computer { base, unshare: namespace() }
    }

    fn fid(&self, args: &[&str]) -> (i32, Envelope) {
        let out = Command::new("unshare")
            .args(self.unshare)
            .args(["sh", "-c", r#"mount --bind "$0" /etc && exec "$@""#])
            .arg(self.base.join("etc"))
            .arg(env!("CARGO_BIN_EXE_fid"))
            .args(args)
            .arg("--json")
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", self.base.join("home"))
            .env("FID_PROJECT", "root:work/p")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let envelope = Envelope::decode(text.trim_end().as_bytes())
            .unwrap_or_else(|e| panic!("{args:?}: {e:?}\n{text}\n{}", String::from_utf8_lossy(&out.stderr)));
        (out.status.code().unwrap(), envelope)
    }

    fn done(&self, args: &[&str]) -> CValue {
        let (code, envelope) = self.fid(args);
        assert_eq!(code, 0, "{args:?}: {:?}", envelope.error);
        envelope.result.unwrap_or(CValue::Null)
    }

    fn refused(&self, args: &[&str]) -> String {
        let (code, envelope) = self.fid(args);
        assert_ne!(code, 0, "{args:?}");
        envelope.error.unwrap().message
    }

    fn entries(&self) -> usize {
        journal_headers(&self.base.join("work/p")).len()
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn text(v: &CValue, path: &[&str]) -> String {
    match at(v, path) {
        CValue::Str(text) => text.clone(),
        other => panic!("{path:?}: {other:?}"),
    }
}

/// The lines of each page as a reader sees them, joined by blanks: a table may break a long text.
fn pdf_pages(bytes: &[u8]) -> Vec<String> {
    let sheet = SheetId::new(Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001)).unwrap();
    let mut pages = Vec::new();
    for page in 0.. {
        let Ok(read) = extract_pdf_page(sheet, bytes, page, false) else { break };
        let words: Vec<_> = read.map.runs.iter().map(|r| r.text.untrusted_value().as_str().to_owned()).collect();
        pages.push(words.join(" ").split_whitespace().collect::<Vec<_>>().join(" "));
    }
    pages
}

fn pdf_words(bytes: &[u8]) -> String {
    pdf_pages(bytes).join(" ")
}

/// The text of the cells and paragraphs of an HTML file, in order.
fn html_texts(html: &str) -> Vec<String> {
    let body = html.split_once("<body>").unwrap().1;
    let texts = body.split('<').filter_map(|part| part.split_once('>')).map(|(_, text)| text);
    let plain = |t: &str| t.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&");
    texts.map(plain).filter(|t| !t.trim().is_empty()).collect()
}

/// 1/1000 mm of a decimal with three places.
fn micrometres(text: &str) -> i64 {
    let (whole, places) = text.split_once('.').unwrap();
    assert_eq!(places.len(), 3, "{text}");
    format!("{whole}{places}").parse().unwrap()
}

/// `n` thousandths of a millimetre as the reports write them.
fn millimetres(n: i64) -> String {
    format!("{}{}.{:03}", if n < 0 { "-" } else { "" }, n.abs() / 1000, n.abs() % 1000)
}

const HEADER: &str = "characteristic_id,nominal,actual,lower_limit,upper_limit,unit,status";
/// Name, nominal, actual, lower limit, upper limit, status of the file. C10 is outside its limits.
const ROWS: [[&str; 6]; 3] = [
    ["C1", "25.000", "25.012", "24.980", "25.020", "OK"],
    ["C2", "10.000", "9.988", "9.980", "10.020", "OK"],
    ["C10", "8.000", "8.031", "7.975", "8.025", "NOK"],
];
/// The columns of `HEADER`, all of which the file has.
const COLUMNS: [&str; 7] = ["characteristic_id", "nominal", "actual", "lower_limit", "upper_limit", "unit", "status"];

/// The file `in/<name>.csv` with `rows`, whose columns are those of `HEADER`, and the map that reads it.
fn write_file(pc: &Computer, name: &str, rows: &[String]) {
    let columns: Vec<String> =
        COLUMNS.iter().map(|c| format!(r#"{{"field":"{c}","header":"{c}","required":{}}}"#, *c == "actual")).collect();
    let map = format!(
        r#"{{"schema":"colmap@1","id":"shop.results","version":"1.0.0","layout":"long","dialect":{{"delimiter":"comma","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"}},"columns":[{}]}}"#,
        columns.join(",")
    );
    std::fs::write(pc.base.join("in/map.json"), map).unwrap();
    std::fs::write(pc.base.join(format!("in/{name}.csv")), format!("{HEADER}\n{}\n", rows.join("\n"))).unwrap();
}

fn results_file(pc: &Computer) {
    let rows = ROWS.map(|[name, nominal, actual, lower, upper, status]| {
        format!("{name},{nominal},{actual},{lower},{upper},mm,{status}")
    });
    write_file(pc, "results", &rows);
}

fn import(pc: &Computer, name: &str, more: &[&str]) {
    let source = format!("root:in/{name}.csv");
    let import = ["import", "results-csv", "--source", &source, "--map", "root:in/map.json"];
    let from = ["--source-software", "Shop CMM", "--source-version", "4.2", "--create-missing", "true"];
    pc.done(&[&import[..], &from, more].concat());
}

/// The table of characteristics with the title "Housing".
fn new_report(pc: &Computer) -> String {
    let made = pc.done(&["report", "apply-template", "--template", "tmpl:char-table", "--title", "Housing"]);
    text(&made, &["report_id"])
}

/// The PDF, the HTML and the tables of the report `id` as a reader sees them, written as `name`.
fn all_formats(pc: &Computer, id: &str, name: &str) -> [(&'static str, String); 4] {
    let export = |command: &str, option: &str, file: &str| {
        pc.done(&["report", command, "--resolved", id, "--root", "root:out", option, file]);
    };
    export("export-pdf", "--name", &format!("{name}.pdf"));
    export("export-html", "--name", &format!("{name}.html"));
    export("export-csv", "--base", name);
    export("export-spreadsheet", "--name", &format!("{name}.xlsx"));
    let out = pc.base.join("out");
    let mut tables: Vec<PathBuf> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().path()).collect();
    tables.retain(|p| {
        let file = p.file_name().unwrap().to_str().unwrap();
        file.starts_with(&format!("{name}-")) && file.ends_with(".csv")
    });
    tables.sort();
    let book = std::fs::read(out.join(format!("{name}.xlsx"))).unwrap();
    let budget = fid_io_reg::Budget::new(fid_io_reg::Principal::Script, &Default::default()).unwrap();
    let book = fid_io_res::csv::xlsx::read(&book, budget).unwrap();
    let rows = book.sheets.iter().flat_map(|sheet| sheet.table().into_values());
    let cells: Vec<String> = rows
        .map(|row| row.values().map(|cell| cell.value().unwrap_or("").to_owned()).collect::<Vec<_>>().join(" "))
        .collect();
    let html = std::fs::read_to_string(out.join(format!("{name}.html"))).unwrap();
    [
        ("PDF", pdf_words(&std::fs::read(out.join(format!("{name}.pdf"))).unwrap())),
        ("HTML", html_texts(&html).join(" ")),
        ("CSV", tables.iter().map(|p| std::fs::read_to_string(p).unwrap()).collect::<Vec<_>>().join("\n")),
        ("XLSX", cells.join("\n")),
    ]
}

/// The file of the CSV export `base` whose first row or title has `mark`.
fn csv_with(pc: &Computer, base: &str, mark: &str) -> String {
    let files = (1..).map_while(|n| std::fs::read_to_string(pc.base.join(format!("out/{base}-{n:02}.csv"))).ok());
    files.into_iter().find(|t| t.lines().take(2).any(|line| line.contains(mark))).unwrap_or_else(|| panic!("{mark}"))
}

/// The numbers with a decimal point in `shown`.
fn decimals(shown: &str) -> Vec<&str> {
    let words = shown.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'));
    words
        .filter(|w| w.split_once('.').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('.')))
        .collect()
}

/// A value on a limit is shown with the digits of the file in every format, in millimetres and in inches.
#[test]
fn values_on_a_limit_keep_the_digits_of_the_file() {
    let pc = Computer::new("limit-report");
    let mut rows = Vec::new();
    let mut numbers = std::collections::BTreeSet::from(["0.000".to_owned(), "0.0000".to_owned()]);
    for n in 0..40_i64 {
        let (low, high, inch) = (12_460 + n, 25_010 + n, 9_840 + n);
        let [low, high] = [low, high].map(millimetres);
        let inch = format!("0.{inch:04}");
        rows.push(format!("L{n},{low},{low},{low},,mm,OK"));
        rows.push(format!("U{n},{high},{high},,{high},mm,OK"));
        rows.push(format!("I{n},{inch},{inch},,{inch},in,OK"));
        numbers.extend([low, high, inch]);
    }
    write_file(&pc, "limits", &rows);
    import(&pc, "limits", &[]);
    for (format, shown) in all_formats(&pc, &new_report(&pc), "limits") {
        assert!(!shown.contains("maximum precision"), "{format}: {shown}");
        let found: std::collections::BTreeSet<&str> = decimals(&shown).into_iter().collect();
        for number in &numbers {
            assert!(found.contains(number.as_str()), "{format}: {number} is missing");
        }
        // Versions and hashes aside, no number has other digits than the file.
        let long: Vec<_> = found.iter().filter(|n| n.split_once('.').unwrap().1.len() > 4).collect();
        assert!(long.is_empty(), "{format}: {long:?}");
    }
}

/// A row that the import left out is named near the top of every format, with what the file says in it.
#[test]
fn rows_that_were_not_imported_are_named() {
    let pc = Computer::new("skipped-report");
    let rows = [
        "C1,25.000,25.012,24.980,25.020,mm,OK",
        "C2,8.000,--fail--,7.975,8.025,mm,NOK",
        "C3,5.000,,4.9,5.1,mm,",
        ",5.000,5.001,4.9,5.1,mm,OK",
    ];
    write_file(&pc, "skip", &rows.map(str::to_owned));
    import(&pc, "skip", &["--skip-bad-rows", "true"]);
    for (format, shown) in all_formats(&pc, &new_report(&pc), "skip") {
        for fact in ["C2", "--fail--", "NOK", "C3", "no name in the file"] {
            assert!(shown.contains(fact), "{format}: {fact}: {shown}");
        }
        let results = shown.find("25.012").unwrap();
        assert!(shown.find("--fail--").unwrap() < results, "{format}: {shown}");
        if ["PDF", "HTML"].contains(&format) {
            assert!(
                shown.contains(
                    "3 rows were not imported and are missing here: C2 (file says NOK), C3, no name in the file"
                ),
                "{format}: {shown}"
            );
            // The limits have no unit of their own, so the report says where it is from.
            assert!(
                shown.contains(
                    "The limits and nominals of 1 source file are read in the unit of their row, from the column of units"
                ),
                "{format}: {shown}"
            );
        }
    }
}

/// An export changes nothing in the project, so one undo takes back what was done before it.
#[test]
fn undo_passes_over_an_export() {
    let pc = Computer::new("undo-report");
    let report = new_report(&pc);
    results_file(&pc);
    write_file(&pc, "wrong", &["C1,25.000,99.999,24.980,25.020,mm,NOK".to_owned()]);
    import(&pc, "wrong", &[]);
    for (format, shown) in all_formats(&pc, &report, "wrong") {
        assert!(shown.contains("99.999"), "{format}: {shown}");
    }
    pc.done(&["journal", "undo"]);
    for (format, shown) in all_formats(&pc, &report, "none") {
        assert!(!shown.contains("99.999"), "{format}: {shown}");
    }
    results_file(&pc);
    import(&pc, "results", &[]);
    for (format, shown) in all_formats(&pc, &report, "right") {
        assert!(shown.contains("25.012") && !shown.contains("99.999"), "{format}: {shown}");
    }
    // The files stay where they are.
    assert!(pc.base.join("out/wrong.pdf").exists());
}

/// An export after an undo changes nothing in the project, so the undone work can still be redone.
#[test]
fn redo_works_after_an_export() {
    let pc = Computer::new("redo-report");
    let report = new_report(&pc);
    results_file(&pc);
    import(&pc, "results", &[]);
    let export = |name: &str| {
        pc.done(&["report", "export-html", "--resolved", &report, "--root", "root:out", "--name", name]);
        std::fs::read_to_string(pc.base.join("out").join(name)).unwrap()
    };
    pc.done(&["journal", "undo"]);
    assert!(!export("undone.html").contains("25.012"));
    pc.done(&["journal", "redo"]);
    assert!(export("redone.html").contains("25.012"));
}

#[test]
fn imported_results_become_a_pdf_and_an_html_report() {
    let pc = Computer::new("first-report");
    results_file(&pc);
    import(&pc, "results", &[]);
    let report = new_report(&pc);
    let before = pc.entries();
    let preview = pc.done(&["report", "generate-report", "--report", &report]);
    assert_eq!(text(&preview, &["digest"]).len(), "sha256:".len() + 64);

    // A preview of an export writes no file and leaves the project as it is.
    let export = |command: &str, resolved: &str, name: &str, more: &[&str]| {
        let args = ["report", command, "--resolved", resolved, "--root", "root:out", "--name", name];
        [&args[..], more].concat().into_iter().map(str::to_owned).collect::<Vec<_>>()
    };
    let run = |args: Vec<String>| pc.done(&args.iter().map(String::as_str).collect::<Vec<_>>());
    let preview = ["--preview", "true"];
    let would = run(export("export-pdf", &report, "housing.pdf", &preview));
    run(export("export-html", &report, "housing.html", &preview));
    run(export("export-spreadsheet", &report, "housing.xlsx", &preview));
    pc.done(
        &[&["report", "export-csv", "--resolved", &report, "--root", "root:out", "--base", "x"], &preview[..]].concat(),
    );
    assert_eq!(pc.entries(), before);
    assert_eq!(std::fs::read_dir(pc.base.join("out")).unwrap().count(), 0);

    // The digest that the first export names stands for the same report afterwards.
    let pdf = run(export("export-pdf", &report, "housing.pdf", &[]));
    let digest = text(&pdf, &["report"]);
    assert_eq!(text(&would, &["report"]), digest);
    assert_eq!(text(&would, &["file", "sha256"]), text(&pdf, &["file", "sha256"]));
    let html = run(export("export-html", &digest, "housing.html", &[]));
    assert_eq!(text(&html, &["report"]), digest);
    assert_eq!(pc.entries(), before + 2);

    let file = |name: &str, result: &CValue| {
        let bytes = std::fs::read(pc.base.join("out").join(name)).unwrap();
        let digest = fid_types::Digest::from_bytes(fid_canon::digest_bytes(&bytes).0);
        assert_eq!(text(result, &["file", "sha256"]), digest.as_str());
        bytes
    };
    let pdf = pdf_words(&file("housing.pdf", &pdf));
    let html = String::from_utf8(file("housing.html", &html)).unwrap();
    let cells = html_texts(&html);

    // Every number of the file, and the deviation as the difference of two of them.
    let mut last = 0;
    for [name, nominal, actual, lower, upper, status] in ROWS {
        let deviation = millimetres(micrometres(actual) - micrometres(nominal));
        for number in [nominal, actual, lower, upper, &deviation] {
            assert!(pdf.contains(number), "{name}: {number} is not in the PDF\n{pdf}");
            assert!(cells.iter().any(|c| c.contains(number)), "{name}: {number} is not in the HTML\n{cells:?}");
        }
        // The row of the table of results: name first, then its numbers, in the order of the names.
        let at = last + cells[last..].iter().position(|c| c == name).unwrap_or_else(|| panic!("{name}: {cells:?}"));
        let row = cells[at..].iter().take(8).cloned().collect::<Vec<_>>().join(" | ");
        for number in [nominal, actual, &deviation] {
            assert!(row.contains(number), "{number}: {row}");
        }
        last = at + 1;
        // What the file claims stands in the table of the file only.
        assert!(cells.iter().any(|c| c == status), "{status}");
    }

    // Nothing is decided, and the report says so. The status words of a decision do not occur.
    for shown in [&pdf, &cells.join(" ")] {
        assert!(shown.contains("not evaluated"), "{shown}");
        assert!(shown.contains("does not decide whether a value conforms"), "{shown}");
        assert!(shown.contains("above the upper limit"), "{shown}");
        for decided in ["CONFORMS", "NONCONFORMS", "conforming", "Pass", "PASS", "Fail", "FAIL"] {
            assert!(!shown.contains(decided), "{decided}: {shown}");
        }
        // What it is, and where it comes from.
        assert!(shown.contains("Housing"), "{shown}");
        assert!(shown.contains(&report), "{shown}");
        assert!(shown.contains("Shop CMM 4.2"), "{shown}");
        assert!(shown.contains(env!("CARGO_PKG_VERSION")), "{shown}");
        assert!(shown.contains("Nobody has signed this project"), "{shown}");
        assert!(shown.contains("Alignment"), "{shown}");
        assert!(shown.contains("Journal head"), "{shown}");
    }

    // The same numbers in the tables for a spreadsheet program.
    run(vec!["report", "export-csv", "--resolved", &digest, "--root", "root:out", "--base", "housing"]
        .into_iter()
        .map(str::to_owned)
        .collect());
    let csv = csv_with(&pc, "housing", "Stage 1 Deviation");
    for ([name, nominal, actual, lower, upper, _], line) in ROWS.into_iter().zip(csv.lines().skip(1)) {
        let deviation = millimetres(micrometres(actual) - micrometres(nominal));
        let numbers = format!(",{name},{nominal},{lower},{upper},");
        assert!(line.contains(&numbers), "{line}");
        assert!(line.contains(&format!(",{actual},{deviation},not evaluated,not decidable (taken over from another program and not decided here),")), "{line}");
    }
    let sheet = run(export("export-spreadsheet", &digest, "housing.xlsx", &[]));
    assert_eq!(text(&sheet, &["report"]), digest);
    let bytes = std::fs::read(pc.base.join("out/housing.xlsx")).unwrap();
    assert!(bytes.starts_with(b"PK"), "a workbook is a ZIP file");

    // No file is replaced unless asked for, and none is written outside the approved folder.
    let again = export("export-pdf", &digest, "housing.pdf", &[]);
    let message = pc.refused(&again.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(message.contains("exist") || message.contains("overwrite"), "{message}");
    run(export("export-pdf", &digest, "housing.pdf", &["--overwrite", "true"]));
    for root in ["root:in", "root:elsewhere"] {
        let mut args = export("export-pdf", &digest, "other.pdf", &[]);
        args[5] = root.to_owned();
        pc.refused(&args.iter().map(String::as_str).collect::<Vec<_>>());
    }
    let names: Vec<_> = std::fs::read_dir(pc.base.join("out")).unwrap().map(|e| e.unwrap().file_name()).collect();
    // PDF, HTML, five tables (what stands out, results, source, files, about) with their description, and the
    // workbook.
    assert_eq!(names.len(), 9, "{names:?}");
}

/// Page 1 says how many values are outside, which ones, and what the report is about. Every page has its
/// number, and what holds for all values is said once.
#[test]
fn the_first_page_says_what_stands_out() {
    let pc = Computer::new("first-page");
    let mut rows: Vec<String> = (0..60).map(|n| format!("A{n},5.000,5.001,4.990,5.010,mm,OK")).collect();
    rows.push("Z9,8.000,8.031,7.975,8.025,mm,NOK".to_owned());
    // The file says that it is in order, and it is not.
    rows.push("Z10,8.000,8.032,7.975,8.025,mm,OK".to_owned());
    write_file(&pc, "many", &rows);
    import(&pc, "many", &[]);
    let id = new_report(&pc);
    pc.done(&["report", "export-pdf", "--resolved", &id, "--root", "root:out", "--name", "a.pdf"]);
    pc.done(&["report", "export-html", "--resolved", &id, "--root", "root:out", "--name", "a.html"]);
    let pages = pdf_pages(&std::fs::read(pc.base.join("out/a.pdf")).unwrap());
    assert!(pages.len() > 1);
    let first = &pages[0];
    for fact in [
        "Housing",
        "Project: ",
        "Part: not named in the source file",
        "Measured: the source file does not say when",
        "Imported: 20",
        "State of the project: 20",
        "2 of 62 values are outside their limits: Z9, Z10 (file says OK).",
        "60 values are inside their limits.",
        "Z9 8.031 mm 8.000 mm 0.031 mm min 7.975 mm, max 8.025 mm above the upper limit NOK",
        "Z10 8.032 mm 8.000 mm 0.032 mm min 7.975 mm, max 8.025 mm above the upper limit OK",
    ] {
        assert!(first.contains(fact), "{fact}: {first}");
    }
    // The heading of the template stands over its table, after what stands out.
    let order = ["Housing", "Project: ", "Outside the limits", "Characteristic Table", "Nominal and limits"];
    let at = order.map(|text| first.find(text).unwrap_or_else(|| panic!("{text}: {first}")));
    assert!(at.is_sorted(), "{at:?}: {first}");
    for (n, page) in pages.iter().enumerate() {
        assert!(page.contains(&format!("Page {} of {}", n + 1, pages.len())), "{page}");
    }
    let html = std::fs::read_to_string(pc.base.join("out/a.html")).unwrap();
    let cells = html_texts(&html);
    for shown in [&pages.join(" "), &cells.join(" ")] {
        assert!(shown.contains("8.031 mm, above max"), "{shown}");
        assert!(shown.contains("Default stage"), "{shown}");
        assert!(!shown.contains("Stage 1"), "{shown}");
    }
    // The facts about the report have no titles, and no empty row in their place.
    assert!(!html.contains("<th scope=\"col\"></th>"), "{html}");
    // Neither line of a characteristic repeats what holds for all of them.
    let once = |text: &str| cells.iter().filter(|c| c.contains(text)).count();
    assert_eq!(
        (once("Uncertainty of every value: not evaluated."), once("Decision of every value: not decidable (")),
        (1, 1),
        "{cells:?}"
    );
    assert!(html.contains(r#"<td class="w t s">8.031 mm, above max [a]</td>"#), "{html}");
    assert!(!html.contains("Page 1 of 1"));
}

/// Limits that contradict each other are shown as such, and the other rows of the file are there.
#[test]
fn a_row_with_contradicting_limits_does_not_stop_the_report() {
    let pc = Computer::new("contradiction");
    // The import of a table refuses such a row, that of a DFQ file takes what the file says.
    let rows = ["C1,25.000,25.012,24.980,25.020,mm,OK", "C2,8.000,8.001,8.025,7.975,mm,OK"];
    write_file(&pc, "wrong", &rows.map(str::to_owned));
    let table = ["import", "results-csv", "--source", "root:in/wrong.csv", "--map", "root:in/map.json"];
    let why = pc.refused(&[&table[..], &["--source-software", "Shop CMM", "--create-missing", "true"]].concat());
    assert!(why.contains("limits_reversed") && why.contains("line 3"), "{why}");
    let mut dfq = "K0100 2\r\nK1001 P\r\n".to_owned();
    for (i, [name, value, low, high]) in
        [["C1", "25.012", "24.980", "25.020"], ["C2", "8.001", "8.025", "7.975"]].iter().enumerate()
    {
        let n = i + 1;
        dfq.push_str(&format!(
            "K2001/{n} {name}\r\nK2142/{n} mm\r\nK2110/{n} {low}\r\nK2111/{n} {high}\r\nK0001/{n} {value}\r\n"
        ));
    }
    std::fs::write(pc.base.join("in/wrong.dfq"), dfq).unwrap();
    pc.done(&[
        "import",
        "results-aqdef",
        "--source",
        "root:in/wrong.dfq",
        "--source-software",
        "Shop CMM",
        "--create-missing",
        "true",
    ]);
    for (format, shown) in all_formats(&pc, &new_report(&pc), "wrong") {
        assert!(shown.contains("limits contradict each other"), "{format}: {shown}");
        assert!(shown.contains("8.001") && shown.contains("25.012"), "{format}: {shown}");
        if matches!(format, "PDF" | "HTML") {
            let why = "1 of 2 values has limits that contradict each other, so it is only in the tables of the source file and not counted as an outcome: C2, part P, reading 1.";
            assert!(shown.contains(why), "{format}: {shown}");
        }
    }
}

/// A size beside allowed deviations is neither inside nor outside in any format, and the page says what to do.
#[test]
fn a_size_beside_deviations_is_not_judged() {
    let pc = Computer::new("other-kind");
    let rows = [
        "Bad,300,299.5,-0.01,,mm,OK",
        "Good,300,300.001,-0.01,0.01,mm,OK",
        "Delta,300,0.5,,300.01,mm,OK",
        "Fine,300,300.002,299.99,300.01,mm,OK",
    ];
    write_file(&pc, "kinds", &rows.map(str::to_owned));
    import(&pc, "kinds", &[]);
    for (format, shown) in all_formats(&pc, &new_report(&pc), "kinds") {
        assert!(shown.contains("not comparable, the limits look"), "{format}: {shown}");
        assert!(shown.contains("not comparable, the value looks"), "{format}: {shown}");
        assert!(!shown.contains("above") && !shown.contains("below"), "{format}: {shown}");
        if matches!(format, "PDF" | "HTML") {
            for fact in [
                "3 of 4 values cannot be compared with their limits, because one is a size and the other a deviation \
                 from the nominal, or nothing shows which it is: Bad, Delta, Good.",
                "import the file again with its columns as lower_deviation, upper_deviation or deviation, or with limits_are=sizes.",
                "1 value is inside its limits.",
            ] {
                assert!(shown.contains(fact), "{format}: {fact}: {shown}");
            }
        }
    }
    // Read as what they are, they are judged.
    let headings = fid_io_res::csv::reading::headings_of(&COLUMNS);
    let reading = format!(
        "headings={headings},separator=comma,decimal=point,id=1,nominal=2,actual=3,lower_deviation=4,upper_deviation=5,\
         unit=6,status=7"
    );
    write_file(&pc, "again", &rows[..2].iter().map(|r| (*r).to_owned()).collect::<Vec<_>>());
    let source = ["import", "results-csv", "--source", "root:in/again.csv", "--reading", &reading];
    pc.done(&[&source[..], &["--source-software", "Shop CMM", "--create-missing", "true"]].concat());
    for (format, shown) in all_formats(&pc, &new_report(&pc), "again") {
        assert!(shown.contains("below the lower limit") && shown.contains("299.99"), "{format}: {shown}");
        if matches!(format, "PDF" | "HTML") {
            assert!(shown.contains("The limits of 2 values are calculated"), "{format}: {shown}");
        }
    }
}

/// A part that its file calls bad never reads as fine, also where there are no limits to compare with.
#[test]
fn a_bad_part_without_limits_does_not_read_as_fine() {
    let pc = Computer::new("claims");
    let rows = ["Bore,8.0,8.4,,,mm,n.i.O", "Slot,7.000,6.9,,,mm,Fehler", "Pin,25.000,25.012,24.980,25.020,mm,OK"];
    write_file(&pc, "claims", &rows.map(str::to_owned));
    import(&pc, "claims", &[]);
    for (format, shown) in all_formats(&pc, &new_report(&pc), "claims") {
        // Both stand above the results, with nominal and deviation.
        let results = shown.find("25.012").unwrap();
        for word in ["n.i.O", "Fehler", "-0.100"] {
            assert!(shown.find(word).unwrap() < results, "{format}: {word}: {shown}");
        }
        if matches!(format, "PDF" | "HTML") {
            for fact in [
                "2 of 3 values have no limits, and the source file gives them another status than OK: Bore (n.i.O), Slot (Fehler).",
                "1 value is inside its limits.",
                "Bore 8.4 mm 8.0 mm 0.4 mm none no limits in the file n.i.O",
            ] {
                assert!(shown.contains(fact), "{format}: {fact}: {shown}");
            }
            assert!(!shown.contains("None of"), "{format}: {shown}");
        }
    }
}

/// A plain number has no unit behind it, which would read as one more digit. A value in a unit that reports do
/// not know keeps its nominal and its deviation.
#[test]
fn numbers_of_the_file_are_shown_whole() {
    let pc = Computer::new("numbers");
    let rows = ["Bore,25.0,25.0,24,26,mm,OK", "Ratio,0.7000,0.6999,0.6,0.8,1,OK", "Hardness,60.0,58.5,58,62,HRC,OK"];
    write_file(&pc, "numbers", &rows.map(str::to_owned));
    import(&pc, "numbers", &[]);
    let made = pc.done(&["report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "Housing"]);
    for (format, shown) in all_formats(&pc, &text(&made, &["report_id"]), "numbers") {
        let ends = |number: &str| {
            let more =
                shown.split(number).skip(1).find(|after| after.starts_with(" 1") || after.starts_with(['1', '.']));
            assert!(shown.contains(number) && more.is_none(), "{format}: {number}: {shown}");
        };
        for number in ["0.6999", "0.7000", "-0.0001", "min 0.6", "max 0.8"] {
            ends(number);
        }
        for number in ["58.5 HRC", "60.0 HRC", "-1.5 HRC"] {
            assert!(shown.contains(number), "{format}: {number}: {shown}");
        }
    }
}

/// Exports in between change nothing, so the same report is the same file. A new value makes another one.
#[test]
fn a_report_stays_the_same_until_the_project_changes() {
    let pc = Computer::new("same-report");
    results_file(&pc);
    import(&pc, "results", &[]);
    let id = new_report(&pc);
    let export = |name: &str| {
        let made = pc.done(&["report", "export-pdf", "--resolved", &id, "--root", "root:out", "--name", name]);
        (text(&made, &["report"]), text(&made, &["file", "sha256"]))
    };
    let first = export("1.pdf");
    all_formats(&pc, &id, "between");
    assert_eq!(export("2.pdf"), first);
    write_file(&pc, "more", &["C1,25.000,25.013,24.980,25.020,mm,OK".to_owned()]);
    import(&pc, "more", &[]);
    assert_ne!(export("3.pdf").0, first.0);
}

/// A person sees on the page that a character has no glyph, and that a page was left empty.
#[test]
fn what_the_pdf_cannot_show_is_said_on_the_page() {
    let pc = Computer::new("glyphs");
    write_file(&pc, "names", &["\u{5b54}\u{5f84},25.000,25.012,24.980,25.020,mm,OK".to_owned()]);
    import(&pc, "names", &[]);
    let id = new_report(&pc);
    pc.done(&["report", "add-page", "--report", &id]);
    pc.done(&["report", "export-pdf", "--resolved", &id, "--root", "root:out", "--name", "g.pdf"]);
    let pages = pdf_pages(&std::fs::read(pc.base.join("out/g.pdf")).unwrap());
    assert!(pages[0].contains("a box stands for each of them: U+5B54, U+5F84."), "{}", pages[0]);
    assert!(pages.iter().any(|p| p.contains("This page of the report is empty.")), "{pages:?}");
}

/// A deviation summary has nothing to sum up while nothing is decided. It says so in one sentence, and what the
/// file states is still there.
#[test]
fn a_deviation_summary_without_a_decision_is_one_sentence() {
    let pc = Computer::new("summary-report");
    results_file(&pc);
    import(&pc, "results", &[]);
    let made = pc.done(&["report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "Housing"]);
    for (format, shown) in all_formats(&pc, &text(&made, &["report_id"]), "s") {
        for section in ["Deviation Summary", "Outcome Counts", "Nonconforming Characteristics", "indeterminate"] {
            assert!(!shown.contains(section), "{format}: {section}: {shown}");
        }
        for [name, nominal, actual, .., status] in ROWS {
            let deviation = millimetres(micrometres(actual) - micrometres(nominal));
            for fact in [name, nominal, actual, &deviation, status] {
                assert!(shown.contains(fact), "{format}: {fact}: {shown}");
            }
        }
        if matches!(format, "PDF" | "HTML") {
            assert_eq!(
                shown
                    .matches(
                        "Nothing was decided in this project, so this report cannot say which characteristics conform"
                    )
                    .count(),
                1,
                "{format}: {shown}"
            );
            assert!(shown.contains("Uncertainty was not evaluated, so this report"), "{format}: {shown}");
            assert!(!shown.contains("This page of the report is empty"), "{format}: {shown}");
        }
    }
}

/// The deviations of three points from a flat scan are their heights over it.
#[test]
fn a_scan_comparison_is_in_the_report() {
    let pc = Computer::new("scan-report");
    let points = |name: &str, coordinates: &str| {
        let made = pc.done(&["geo", "create-point-set", "--name", name, "--unit", "mm", "--coordinates", coordinates]);
        text(&made, &["element"])
    };
    let first = |made: CValue| {
        let CValue::Obj(o) = made else { panic!("an object") };
        let CValue::Arr(outputs) = &o["outputs"] else { panic!("an array") };
        text(&outputs[0], &["element"])
    };
    let flat: Vec<String> = (0..36).map(|i| format!("{} {} 0", i % 6, i / 6)).collect();
    let flat = points("reference", &flat.join("; "));
    let scan = points("scan", "1.2 1.3 0.015; 2.4 2.1 -0.010; 3.3 3.6 0.004");
    let normals = first(pc.done(&["cloud", "estimate-normals", "--cloud", &flat, "--k", "8"]));
    let normals =
        first(pc.done(&["cloud", "orient-normals", "--cloud", &normals, "--mode", "propagate", "--axis", "z"]));
    let compare = ["compare", "surface-actual", "--actual", &scan, "--reference", &normals, "--method", "normal"];
    let compared = first(pc.done(&[&compare[..], &["--max-distance", "0.001"]].concat()));

    let made = pc.done(&["report", "apply-template", "--template", "tmpl:char-table", "--title", "Cover"]);
    let report = text(&made, &["report_id"]);
    for (command, name) in [("export-pdf", "cover.pdf"), ("export-html", "cover.html")] {
        pc.done(&["report", command, "--resolved", &report, "--root", "root:out", "--name", name]);
    }
    let file = |name: &str| std::fs::read(pc.base.join("out").join(name)).unwrap();
    let html = html_texts(&String::from_utf8(file("cover.html")).unwrap()).join(" ");
    for shown in [pdf_words(&file("cover.pdf")), html] {
        for fact in [
            "Cover",
            "Scan scan",
            "Reference points calculated in this project (",
            "Points compared 3",
            "Points without a match 0",
            "Smallest deviation -0.0100 mm",
            "Largest deviation 0.0150 mm",
            "Mean deviation 0.0030 mm",
            "Uncertainty not evaluated",
            "Alignment None. The scan was compared in the coordinates that it came in.",
            "so this report does not decide whether a part conforms.",
            "Nobody has signed this project",
        ] {
            assert!(shown.contains(fact), "{fact}: {shown}");
        }
        for id in [&compared, &scan] {
            assert!(!shown.contains(id.as_str()), "{id}: {shown}");
        }
        for decided in ["CONFORMS", "Pass", "PASS", "Fail", "FAIL"] {
            assert!(!shown.contains(decided), "{decided}: {shown}");
        }
    }
}

/// A typed length in millimetres, as a picked point has three of them.
fn picked(p: [f64; 3]) -> String {
    let [x, y, z] = p.map(|v| format!(r#"{{"value":"{v:.3}","unit":"mm"}}"#));
    format!("[{x},{y},{z}]")
}

/// The report says in words which alignment a comparison was made in, that nobody has adopted it, and first of
/// all when it has changed since.
#[test]
fn a_comparison_in_an_outdated_alignment_is_named_first() {
    let pc = Computer::new("aligned-report");
    let points = |name: &str, coordinates: &str| {
        let made = pc.done(&["geo", "create-point-set", "--name", name, "--unit", "mm", "--coordinates", coordinates]);
        text(&made, &["element"])
    };
    let first = |made: CValue| {
        let CValue::Obj(o) = made else { panic!("an object") };
        let CValue::Arr(outputs) = &o["outputs"] else { panic!("an array") };
        text(&outputs[0], &["element"])
    };
    let flat: Vec<String> = (0..36).map(|i| format!("{} {} 0", i % 6, i / 6)).collect();
    let flat = points("reference", &flat.join("; "));
    let scan = points("scan", "1.2 1.3 0.015; 2.4 2.1 -0.010; 3.3 3.6 0.004");
    let normals = first(pc.done(&["cloud", "estimate-normals", "--cloud", &flat, "--k", "8"]));
    let normals =
        first(pc.done(&["cloud", "orient-normals", "--cloud", &normals, "--mode", "propagate", "--axis", "z"]));

    // An alignment that moves nothing, below another one that moves nothing.
    let identity = "1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1";
    let argv = ["align", "set-matrix", "--form", "matrix4", "--order", "row_major", "--length-unit", "mm"];
    let known = pc.done(&[&argv[..], &["--direction", "data_to_reference", "--matrix", identity]].concat());
    let parent = text(&known, &["alignment"]);
    let pairs = [[0., 0., 0.], [100., 0., 0.], [0., 100., 0.], [0., 0., 100.]].map(picked);
    let pairs = pairs.map(|p| format!(r#"{{"measured":{p},"reference":{p}}}"#));
    let mut argv = vec!["align", "run-pick-pairs", "--parent", &parent];
    for pair in &pairs {
        argv.extend(["--pairs", pair]);
    }
    let on = text(&pc.done(&argv), &["alignment"]);
    let compare = ["compare", "surface-actual", "--actual", &scan, "--reference", &normals, "--method", "normal"];
    pc.done(&[&compare[..], &["--max-distance", "0.001", "--alignment", &on]].concat());

    let made = pc.done(&["report", "apply-template", "--template", "tmpl:char-table", "--title", "Cover"]);
    let report = text(&made, &["report_id"]);
    let shown = |name: &str| {
        let name = format!("{name}.html");
        pc.done(&["report", "export-html", "--resolved", &report, "--root", "root:out", "--name", &name]);
        html_texts(&std::fs::read_to_string(pc.base.join("out").join(name)).unwrap()).join(" ")
    };
    let told =
        format!("Alignment by picked point pairs ({on}). Only proposed: an agent or a script made or changed it");
    let now = shown("now");
    for fact in [&told, "It was made from numbers only", "Largest deviation 0.0150 mm"] {
        assert!(now.contains(fact), "{fact}: {now}");
    }
    assert!(!now.contains("utdated") && !now.contains("OUTDATED"), "{now}");
    // Nothing has changed, but nobody has adopted what an agent aligned: that stands at the start too.
    let proposed = "The alignment of scan comparison 1 is only proposed: an agent or a script made or changed it, and \
                    nobody has adopted it.";
    let at = now.find(proposed);
    assert!(at.is_some() && at < now.find("Uncertainty was not evaluated"), "{now}");
    assert!(at < now.find("Scan comparison 1 of 1"), "{now}");

    pc.done(&["align", "set-parent", "--alignment", &on, "--parent", "root"]);
    let later = shown("later");
    let outdated = later.find("Scan comparison 1 is outdated: its alignment, or what went into it, has changed");
    let table = later.find("Scan comparison 1 of 1");
    assert!(outdated.is_some() && outdated < table, "{later}");
    assert!(outdated < later.find("Uncertainty was not evaluated"), "{later}");
    let told = format!("Alignment OUTDATED: it, or what went into it, has changed since this comparison. {told}");
    assert!(later.contains(&told), "{later}");
    assert!(outdated < later.find(proposed) && later.find(proposed) < table, "{later}");

    pc.done(&["align", "delete-alignment", "--alignment", &on, "--mode", "re_parent"]);
    let last = shown("last");
    let deleted = last.find("The alignment of scan comparison 1 was deleted. Do not use the deviations");
    assert!(deleted.is_some() && deleted < last.find("Scan comparison 1 of 1"), "{last}");
    assert!(last.contains("Alignment DELETED: it is not in the project any more."), "{last}");
    assert!(!last.contains("utdated") && !last.contains("OUTDATED"), "{last}");
}

/// Imported values are in no alignment of the project, also when it has a best fit.
#[test]
fn imported_values_do_not_use_the_best_fit_of_the_project() {
    let pc = Computer::new("bestfit-report");
    results_file(&pc);
    import(&pc, "results", &[]);
    let wedge = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/aln/bfit/icp/wedge.3mf");
    std::fs::copy(wedge, pc.base.join("in/wedge.3mf")).unwrap();
    pc.done(&["import", "mesh-3mf", "--source", "root:in/wedge.3mf"]);
    // Points inside of eight triangles of the wedge, in millimetres.
    let corners = [[0., 0., 0.], [120., 0., 0.], [120., 70., 0.], [0., 70., 0.], [0., 0., 30.], [120., 0., 45.]];
    let more: [[f64; 3]; 2] = [[110., 65., 60.], [5., 70., 38.]];
    let corner = |i: usize| -> [f64; 3] { corners.iter().chain(&more).copied().nth(i).unwrap() };
    let faces = [[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [1, 2, 6], [2, 3, 7], [3, 0, 4]];
    let mut on = vec![];
    for [a, b, c] in faces.map(|f| f.map(corner)) {
        for (u, v) in [(0.2, 0.2), (0.2, 0.6), (0.6, 0.2), (0.33, 0.33)] {
            let [x, y, z]: [f64; 3] = std::array::from_fn(|k| a[k] + u * (b[k] - a[k]) + v * (c[k] - a[k]));
            on.push(format!("{x:.9} {y:.9} {z:.9}"));
        }
    }
    pc.done(&["geo", "create-point-set", "--name", "scan", "--unit", "mm", "--coordinates", &on.join("; ")]);
    let fit = ["align", "run-bestfit", "--measured", "scan", "--reference", "3mf-1-0", "--metric", "point_to_plane"];
    pc.done(&fit);
    for (format, shown) in all_formats(&pc, &new_report(&pc), "bestfit") {
        if matches!(format, "PDF" | "HTML") {
            assert!(shown.contains("The project has 1 alignment, which these values do not use."), "{format}: {shown}");
        }
    }
}

/// The commands of a guide as they stand in it, each split as a shell does: by blanks, but not in single quotes.
fn typed_in(guide: &str) -> Vec<Vec<String>> {
    let blocks = guide.split("```sh\n").skip(1).filter_map(|rest| rest.split("```").next());
    let words = |line: &str| {
        let parts = line.split('\'').enumerate();
        parts
            .flat_map(|(i, part)| match i % 2 {
                0 => part.split_whitespace().map(str::to_owned).collect(),
                _ => vec![part.to_owned()],
            })
            .collect::<Vec<_>>()
    };
    blocks.flat_map(str::lines).filter(|line| line.starts_with("fid ")).map(words).collect()
}

/// docs/cli/first-program.md, every command typed as it is written there, with the IDs that the answers before
/// gave. What the guide says needs a confirmed person is refused with the reason that it names, and nothing else
/// is refused but what needs the released program.
#[test]
fn the_guide_to_the_first_program_works_as_written() {
    let pc = Computer::new("first-program");
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    std::fs::copy(fixtures.join("io/res/csv/in/user_map.json"), pc.base.join("in/map.json")).unwrap();
    for (part, value) in [("part1", "0,0123"), ("part2", "0,0345")] {
        let rows = format!("characteristic_id;actual;unit\nC01;{value};mm\n");
        std::fs::write(pc.base.join(format!("in/{part}.csv")), rows).unwrap();
    }
    std::fs::write(pc.base.join("in/batch.csv"), "{serial},input_1\nSN-3,root:in/part2.csv\n").unwrap();
    let guide = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/cli/first-program.md");
    let commands = typed_in(&std::fs::read_to_string(guide).unwrap());
    assert_eq!(commands.len(), 17, "{commands:#?}");
    let mut known = std::collections::BTreeMap::from([("run_id", "0190d000-0000-7000-8000-000000000001".to_owned())]);
    let (mut worked, mut refused) = (0, 0);
    for words in commands {
        let fill = |word: &String| {
            let word =
                known.iter().fold(word.replace("root:parts", "root:in"), |w, (k, v)| w.replace(&format!("<{k}>"), v));
            assert!(!word.contains('<'), "nobody gave {word}");
            word
        };
        let words: Vec<String> = words.iter().skip(1).map(fill).collect();
        let args: Vec<&str> = words.iter().map(String::as_str).collect();
        let (code, envelope) = pc.fid(&args);
        let said = envelope.error.as_ref().map(|e| e.message.clone()).unwrap_or_default();
        if args.contains(&"--confirm-human") {
            assert!(code != 0 && format!("{envelope:?}").contains("no_presence_provider"), "{args:?}: {envelope:?}");
            refused += 1;
        } else if ["run", "run-batch", "show-results", "show-batch"].contains(&args[1]) {
            assert!(
                code != 0 && ["not_found", "no_batch", "unknown"].iter().any(|c| said.contains(c)),
                "{args:?}: {said}"
            );
            refused += 1;
        } else {
            assert_eq!(code, 0, "{args:?}: {envelope:?}");
            worked += 1;
            for key in ["draft_digest", "program_id", "report_id"] {
                known.extend(envelope.result.as_ref().and_then(|r| text_at(r, &[key])).map(|v| (key, v)));
            }
            if args[1] == "check" {
                assert_eq!(
                    envelope.result.as_ref().map(|r| format!("{r:?}").contains("\"passed\": Bool(true)")),
                    Some(true)
                );
            }
        }
    }
    assert_eq!((worked, refused), (9, 8));
    assert!(pc.base.join("work/bracket.pdf").exists() && pc.base.join("work/part1.dfq").exists());
}

fn at<'a>(v: &'a CValue, path: &[&str]) -> &'a CValue {
    path.iter().fold(v, |v, key| match (v, key.parse::<usize>()) {
        (CValue::Arr(all), Ok(i)) => &all[i],
        (CValue::Obj(all), _) => all.get(*key).unwrap_or_else(|| panic!("{key}: {all:?}")),
        _ => panic!("{key}: {v:?}"),
    })
}

/// The ID of the result `name`.
fn result_id(pc: &Computer, name: &str) -> String {
    let all = pc.done(&["project", "list-elements"]);
    let is = |e: &&CValue| text(e, &["name", "text"]) == name && text(e, &["id"]).len() == 36;
    let CValue::Arr(all) = at(&all, &["elements"]) else { panic!("{all:?}") };
    text(all.iter().find(is).unwrap_or_else(|| panic!("{name}: {all:?}")), &["id"])
}

/// Five results: one above its upper limit, one without limits, three inside.
fn five_results(pc: &Computer) -> String {
    let rows = [
        "C1,25.000,25.012,24.980,25.020,mm,OK",
        "C2,10.000,9.988,9.980,10.020,mm,OK",
        "C3,5.000,5.007,4.990,5.010,mm,OK",
        "C4,3.000,3.456,,,mm,OK",
        "C10,8.000,8.031,7.975,8.025,mm,NOK",
    ];
    write_file(pc, "five", &rows.map(str::to_owned));
    import(pc, "five", &[]);
    new_report(pc)
}

/// RPT.MODEL.EXCL, AC-1 to AC-3 and AC-14: what is left out is nowhere among the results of any format, and every
/// format says so.
#[test]
fn a_result_that_is_left_out_is_named_and_counts_nowhere() {
    let pc = Computer::new("excluded-report");
    let report = five_results(&pc);
    let before =
        pc.done(&["report", "export-pdf", "--resolved", &report, "--root", "root:out", "--name", "before.pdf"]);
    let id = result_id(&pc, "C10");
    let out = pc.done(&["report", "exclude-result", "--results", &id, "--results", "C4", "--reason", "clamped badly"]);
    assert_eq!(at(&out, &["total"]), &CValue::Num(2.0));
    assert_eq!(text(&out, &["excluded", "0", "outcome"]), "above the upper limit");
    for (format, shown) in all_formats(&pc, &report, "two") {
        for number in ["8.031", "3.456"] {
            assert_eq!(shown.matches(number).count(), 1, "{format}: {number}: {shown}");
        }
        let table = shown.find("clamped badly").unwrap();
        assert!(table > shown.find("25.012").unwrap() && shown[..table].contains("8.031"), "{format}: {shown}");
        assert!(shown.contains("Results left out of this report"), "{format}: {shown}");
        assert!(!shown.contains("All ") && !shown.contains("The only value"), "{format}: {shown}");
        if ["PDF", "HTML"].contains(&format) {
            for line in [
                "2 results of this project are not in this report, 1 of them outside its limits and 1 of them not \
                 compared with limits. They are named at the end.",
                "3 values in this report are inside their limits.",
            ] {
                assert!(shown.contains(line), "{format}: {line}: {shown}");
            }
            assert!(shown.find("2 results of this").unwrap() < shown.find("25.012").unwrap(), "{format}: {shown}");
        }
    }
    // Back again, and one step undone.
    pc.done(&["report", "include-result", "--results", &id]);
    let [_, (_, shown), ..] = all_formats(&pc, &report, "one");
    assert!(
        shown.contains("1 result of this project is not in this report. It is not compared with limits."),
        "{shown}"
    );
    assert!(shown.contains("1 of the 4 values in this report is outside its limits"), "{shown}");
    pc.done(&["journal", "undo"]);
    let list = pc.done(&["report", "list-excluded-results"]);
    assert_eq!(at(&list, &["total"]), &CValue::Num(2.0));
    assert_eq!(
        (text(&list, &["results", "0", "name"]), text(&list, &["results", "1", "name"])),
        ("C10".into(), "C4".into())
    );
    assert_eq!(text(&list, &["results", "0", "reason"]), "clamped badly");
    assert!(text(&list, &["results", "0", "at"]).starts_with("20"), "{list:?}");
    // The report of before is the file of before.
    let digest = text(&before, &["report"]);
    pc.done(&["report", "export-pdf", "--resolved", &digest, "--root", "root:out", "--name", "again.pdf"]);
    let read = |name: &str| std::fs::read(pc.base.join("out").join(name)).unwrap();
    assert_eq!(pdf_words(&read("before.pdf")), pdf_words(&read("again.pdf")));
}

/// AC-7: a report without any result says why.
#[test]
fn a_report_of_which_everything_is_left_out_says_so() {
    let pc = Computer::new("excluded-all");
    let report = five_results(&pc);
    let all = ["C1", "C2", "C3", "C4", "C10"].map(|name| ["--results", name]).concat();
    pc.done(&[&["report", "exclude-result"], &all[..]].concat());
    for (format, shown) in all_formats(&pc, &report, "none") {
        for wrong in ["No value was imported", "no results", "not named in the source file"] {
            assert!(!shown.contains(wrong), "{format}: {wrong}: {shown}");
        }
        assert_eq!(shown.matches("no reason given").count(), 5, "{format}: {shown}");
        if ["PDF", "HTML"].contains(&format) {
            let line = "All 5 results of this project are left out of this report, 1 of them outside its limits and 1 \
                        of them not compared with limits.";
            assert!(shown.contains(line), "{format}: {shown}");
        }
    }
}

/// AC-4: a call with one bad name does nothing, and says which one it is.
#[test]
fn a_choice_that_cannot_be_right_is_refused() {
    let pc = Computer::new("excluded-refused");
    five_results(&pc);
    let exclude = |more: &[&str]| pc.refused(&[&["report", "exclude-result", "--results", "C1"], more].concat());
    pc.done(&["report", "exclude-result", "--results", "C2", "--results", "C2"]);
    let entries = pc.entries();
    let file = result_id(&pc, "five.csv");
    let (long, other) = ("x".repeat(501), "018ee362-73fa-7000-8000-000000000001");
    for (more, code, names) in [
        (["--results", "C77"], "report.result_unknown", "\"C77\""),
        (["--results", other], "report.result_unknown", other),
        (["--results", &file], "report.result_unknown", &file),
        (["--results", "C2"], "report.already_excluded", "\"C2\""),
        (["--reason", &long], "report.reason_invalid", "500"),
        (["--reason", "a\nb"], "report.reason_invalid", "control character"),
    ] {
        let why = exclude(&more);
        assert!(why.contains(code) && why.contains(names), "{more:?}: {why}");
    }
    let why = pc.refused(&["report", "include-result", "--results", "C2", "--results", "C1"]);
    assert!(why.contains("report.not_excluded") && why.contains("\"C1\""), "{why}");
    let many: Vec<String> = (0..1001).map(|n| format!("X{n}")).collect();
    let many: Vec<&str> = many.iter().flat_map(|name| ["--results", name.as_str()]).collect();
    let why = pc.refused(&[&["report", "exclude-result"], &many[..]].concat());
    assert!(why.contains("report.too_many_results"), "{why}");
    assert_eq!(pc.entries(), entries);
}
