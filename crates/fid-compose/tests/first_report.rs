//! From an imported results file to a report, with nothing but the `fid` program: create a report from a
//! built-in template, look at it, and write it as PDF and HTML into an approved folder. The numbers are
//! then read back from both files and compared with what the file of the import says.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;
#[path = "first_report/gdt.rs"]
mod gdt;

use common::{journal_headers, new_project, text_at};
use fid_canon::CValue;
use fid_project::Uuid;
use fid_report::balloon::{auto_text::extract_pdf_page, sheet::SheetId};
use fid_surface::Envelope;
use std::path::PathBuf;

/// A computer with an import folder, an export folder and the project `root:work/p`.
struct Computer(computer::Computer);

impl Computer {
    fn new(name: &str) -> Computer {
        let pc = computer::Computer::new(name);
        let [inbox, out, work] = ["in", "out", "work"].map(|folder| pc.base.join(folder));
        std::fs::create_dir(&out).unwrap();
        pc.approve(&[("in", "import", &inbox), ("out", "export", &out), ("work", "export", &work)]);
        new_project(&work);
        Computer(pc)
    }

    fn fid(&self, args: &[&str]) -> (i32, Envelope) {
        self.fid_with(args, &[])
    }

    fn fid_with(&self, args: &[&str], more: &[(&str, &str)]) -> (i32, Envelope) {
        let mut program = self.0.program(args);
        program.arg("--json").env("FID_PROJECT", "root:work/p").envs(more.iter().copied());
        let out = program.stdin(std::process::Stdio::null()).output().unwrap();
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

impl std::ops::Deref for Computer {
    type Target = computer::Computer;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

fn text(v: &CValue, path: &[&str]) -> String {
    text_at(v, path).unwrap_or_else(|| panic!("{path:?}: {v:?}"))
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
    // What keeps a number on one line is within a text, and no end of it.
    let marks = ["<span class=\"w\">", "<span class=\"b\">", "</span>", "<wbr>"];
    let body = marks.iter().fold(body.to_owned(), |body, mark| body.replace(mark, ""));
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
        assert!(shown.contains("This project and this report have no signature"), "{shown}");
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
        assert!(
            line.contains(&format!(
                ",{actual},{deviation},not evaluated,no verdict here: taken over from another program,"
            )),
            "{line}"
        );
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
        "Z9 8.031 mm 8.000 mm 0.031 mm min 7.975 mm, max 8.025 mm 0.006 mm above the upper limit NOK",
        "Z10 8.032 mm 8.000 mm 0.032 mm min 7.975 mm, max 8.025 mm 0.007 mm above the upper limit OK",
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
        (
            once("Uncertainty of every value: not evaluated."),
            once("Decision of every value: no verdict here: taken over from another program")
        ),
        (1, 1),
        "{cells:?}"
    );
    assert!(
        html.contains(r#"<td class="t s"><span class="w">8.031 mm,</span> above max <span class="w">[a]</span></td>"#),
        "{html}"
    );
    assert!(!html.contains("Page 1 of 1"));
}

/// Limits that contradict each other are shown as such, and the other rows of the file are there.
#[test]
fn a_row_with_contradicting_limits_does_not_stop_the_report() {
    let pc = Computer::new("contradiction");
    let rows = ["C1,25.000,25.012,24.980,25.020,mm,OK", "C2,8.000,8.001,8.025,7.975,mm,OK"];
    write_file(&pc, "wrong", &rows.map(str::to_owned));
    import(&pc, "wrong", &[]);
    for (format, shown) in all_formats(&pc, &new_report(&pc), "wrong") {
        assert!(shown.contains("limits contradict each other"), "{format}: {shown}");
        assert!(shown.contains("8.001") && shown.contains("25.012"), "{format}: {shown}");
        if matches!(format, "PDF" | "HTML") {
            let why = "1 of 2 values has limits that contradict each other, so it is only in the tables of the source file and not counted as an outcome: C2.";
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
                "write the limits themselves and the measured values into the file, with the nominals, undo the import, or use another stage, and import it again.",
                "1 value is inside its limits.",
            ] {
                assert!(shown.contains(fact), "{format}: {fact}: {shown}");
            }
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

/// A person sees on the page that a character has no glyph. A page that nobody put anything on is not printed.
#[test]
fn what_the_pdf_cannot_show_is_said_on_the_page() {
    let pc = Computer::new("glyphs");
    write_file(&pc, "names", &["\u{5b54}\u{5f84},25.000,25.012,24.980,25.020,mm,OK".to_owned()]);
    import(&pc, "names", &[]);
    let id = new_report(&pc);
    pc.done(&["report", "add-page", "--report", &id]);
    pc.done(&["report", "add-page", "--report", &id]);
    pc.done(&["report", "export-pdf", "--resolved", &id, "--root", "root:out", "--name", "g.pdf"]);
    let pages = pdf_pages(&std::fs::read(pc.base.join("out/g.pdf")).unwrap());
    assert!(pages[0].contains("a box stands for each of them: U+5B54, U+5F84."), "{}", pages[0]);
    for page in &pages {
        assert!(!page.contains("empty") && page.split_whitespace().count() > 20, "{pages:?}");
    }
    // A browser shows all pages below each other, so the word would stand above what the next one has.
    for (format, shown) in all_formats(&pc, &id, "pages") {
        assert!(!shown.contains("is empty"), "{format}: {shown}");
    }
}

/// The payload of an image that the project does not have, which no PDF can show.
fn unknown_image() -> String {
    format!(
        r#"{{"caption":null,"digest":"sha256:{}","height_px":"10","mime":"image/png","schema":"image_block@1","width_px":"10"}}"#,
        "0".repeat(64)
    )
}

/// What a person wrote above or below a page is not left out because nothing else is on it. A refusal calls a page by the
/// number that `show-report` gives it, also when a page before it is left out.
#[test]
fn a_page_with_only_a_header_or_a_footer_stays() {
    let pc = Computer::new("headers");
    results_file(&pc);
    import(&pc, "results", &[]);
    let add = |id: &str, blocks: &[(&str, &str)]| {
        let page = text(&pc.done(&["report", "add-page", "--report", id]), &["page_id"]);
        for (kind, payload) in blocks {
            pc.done(&["report", "add-block", "--report", id, "--page", &page, "--kind", kind, "--payload", payload]);
        }
    };
    let id = new_report(&pc);
    let runs = |kind: &str, text: &str| {
        let run = format!(r#"{{"kind":"literal","text":{{"text":"{text}","untrusted":true}}}}"#);
        format!(r#"{{"runs":[{run}],"schema":"{kind}_block@1"}}"#)
    };
    let (header, footer) = (&*runs("header", "Customer ACME, order 4711"), &*runs("footer", "Checked by: ____"));
    add(&id, &[("header", header)]);
    add(&id, &[]);
    add(&id, &[("footer", footer)]);
    add(&id, &[("header", header), ("footer", footer)]);
    add(&id, &[]);
    for (format, shown) in all_formats(&pc, &id, "written").into_iter().take(2) {
        assert_eq!(shown.matches("Customer ACME, order 4711").count(), 2, "{format}: {shown}");
        assert_eq!(shown.matches("Checked by: ____").count(), 2, "{format}: {shown}");
    }
    // The first page and these three, but not the two that nobody put anything on.
    let pages = pdf_pages(&std::fs::read(pc.base.join("out/written.pdf")).unwrap());
    assert_eq!(pages.len(), 4, "{pages:?}");

    let id = new_report(&pc);
    let image = unknown_image();
    add(&id, &[]);
    add(&id, &[]);
    add(&id, &[("image", &image)]);
    let refusal = pc.refused(&["report", "export-pdf", "--resolved", &id, "--root", "root:out", "--name", "i.pdf"]);
    assert!(refusal.contains("on page 4 of the report cannot be written"), "{refusal}");
}

/// Reports from one saved template have the same page IDs. A refusal counts the pages of the report that is exported. A
/// digest does not say which report that is, so there it names no page if the reports count differently.
#[test]
fn a_refusal_counts_the_pages_of_its_own_report() {
    let pc = Computer::new("twins");
    let source = text(&pc.done(&["report", "create-report", "--title", "Source"]), &["report_id"]);
    let [second, third] = [(); 2].map(|()| text(&pc.done(&["report", "add-page", "--report", &source]), &["page_id"]));
    let template = "01900000-0000-7000-8000-000000000001";
    pc.done(&["report", "save-template", "--template", template, "--from-report", &source]);
    let [one, other] = ["One", "Other"].map(|title| {
        text(&pc.done(&["report", "apply-template", "--template", template, "--title", title]), &["report_id"])
    });
    let image = unknown_image();
    let add = ["report", "add-block", "--report", &one, "--page", &third, "--kind", "image", "--payload", &image];
    pc.done(&add);
    let export = |of: &str, name: &str| {
        pc.refused(&["report", "export-pdf", "--resolved", of, "--root", "root:out", "--name", name])
    };
    // A workbook has the tables only.
    let book = ["report", "export-spreadsheet", "--resolved", &one, "--root", "root:out", "--name", "one.xlsx"];
    let digest = text(&pc.done(&book), &["report"]);
    for of in [&one, &digest] {
        let refusal = export(of, "before.pdf");
        assert!(refusal.contains("on page 3 of the report cannot be written"), "{refusal}");
    }
    pc.done(&["report", "remove-page", "--report", &other, "--page", &second]);
    let refusal = export(&one, "after.pdf");
    assert!(refusal.contains("on page 3 of the report cannot be written"), "{refusal}");
    let refusal = export(&digest, "digest.pdf");
    assert!(refusal.contains("image") && !refusal.contains("on page"), "{refusal}");
}

/// A report of a project without anything to show says what to do.
#[test]
fn a_report_of_nothing_says_what_to_do() {
    let pc = Computer::new("no-blocks");
    let id = text(&pc.done(&["report", "create-report", "--title", "Scan"]), &["report_id"]);
    pc.done(&["report", "export-pdf", "--resolved", &id, "--root", "root:out", "--name", "none.pdf"]);
    let shown = pdf_words(&std::fs::read(pc.base.join("out/none.pdf")).unwrap());
    assert!(shown.contains("Nothing has been measured in this project yet. Import a file"), "{shown}");
    assert!(!shown.contains("This page of the report is empty"), "{shown}");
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
    let compared = first(pc.done(&[&compare[..], &["--max-distance", "0.001m"]].concat()));

    // A report without a template has nothing but the comparison, and is not called empty for that.
    let bare = text(&pc.done(&["report", "create-report", "--title", "Scan"]), &["report_id"]);
    pc.done(&["report", "export-pdf", "--resolved", &bare, "--root", "root:out", "--name", "bare.pdf"]);
    let shown = pdf_words(&std::fs::read(pc.base.join("out/bare.pdf")).unwrap());
    assert!(shown.contains("Scan comparison 1 of 1"), "{shown}");
    assert!(!shown.contains("This page of the report is empty") && !shown.contains("Nothing has been"), "{shown}");
    // Nor is the page of a template that is for something else.
    let made = pc.done(&["report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "Scan"]);
    for (format, shown) in all_formats(&pc, &text(&made, &["report_id"]), "summary") {
        assert!(shown.contains("Scan comparison 1 of 1") || matches!(format, "CSV" | "XLSX"), "{format}: {shown}");
        assert!(!shown.contains("is empty") && !shown.contains("Nothing has been"), "{format}: {shown}");
    }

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
            "Lowest deviation (B in the picture) -0.0100 mm",
            "Highest deviation (A in the picture) +0.0150 mm",
            "Mean deviation +0.0030 mm",
            "Uncertainty not evaluated",
            "Alignment None. The scan was compared in the coordinates that it came in.",
            "so this report does not decide whether a part conforms.",
            "This project and this report have no signature",
        ] {
            assert!(shown.contains(fact), "{fact}: {shown}");
        }
        for id in [&compared, &scan] {
            assert!(!shown.contains(id.as_str()), "{id}: {shown}");
        }
        // Which scan, the largest deviations with their places, the picture, and then the rest. The template has no rows.
        let order = [
            "Scan: scan",
            "Reference: points calculated in this project (",
            "The scan was not aligned: its deviations are in the coordinates that it came in.",
            "Highest deviation +0.0150 mm at x 1.2000 mm, y 1.3000 mm, z 0.0150 mm (A in the picture), lowest -0.0100 mm",
            "Scan comparison 1 of 1",
            "Isometric view, seen from",
            "Points compared 3",
            "About this report",
        ];
        let at = order.map(|part| shown.find(part).unwrap_or_else(|| panic!("{part}: {shown}")));
        assert!(at.is_sorted(), "{at:?}: {shown}");
        assert!(!shown.contains("Characteristic Table"), "{shown}");
        for decided in ["CONFORMS", "Pass", "PASS", "Fail", "FAIL"] {
            assert!(!shown.contains(decided), "{decided}: {shown}");
        }
    }
}

/// The first picture is taken from outside of the material: from behind, a bump would look like a hollow. A deviation
/// has the sign of its label, and the tables for a program have it without a plus.
#[test]
fn a_picture_shows_the_front_of_the_scan() {
    let pc = Computer::new("front");
    let other = wedge(&pc);
    let mesh = elements(&pc).into_iter().find(|id| *id != other).unwrap();
    // On the lower face of the wedge, which faces down, a bump at (40, 20) and a dent at (80, 40).
    let under = |x: f64, y: f64| match (x, y) {
        (40., 20.) => -0.2,
        (80., 40.) => 0.3,
        _ => 0.,
    };
    // The same on a triangle of the upper face, which leans to -x and -y.
    let over = |x: f64, y: f64| 30. + x / 8. + (60. - 30. - 110. / 8.) / 65. * y - under(x, y);
    let grid = |z: &dyn Fn(f64, f64) -> f64| {
        let at = |i: usize| (f64::from(i as u32 % 11) * 10. + 10., f64::from(i as u32 / 11) * 10. + 10.);
        let inside = (0..55).map(at).filter(|(x, y)| *x <= 90. && y / x < 0.55);
        inside.map(|(x, y)| format!("{x} {y} {:.9}", z(x, y))).collect::<Vec<_>>().join("; ")
    };
    for (name, points, from) in [("under", grid(&under), "+x, +y and -z"), ("over", grid(&over), "-x, -y and +z")] {
        let scan = element(&pc, &["geo", "create-point-set", "--name", name, "--unit", "mm", "--coordinates", &points]);
        let compare = ["compare", "surface-actual", "--actual", &scan, "--reference", &mesh, "--method", "normal"];
        let CValue::Obj(made) = pc.done(&[&compare[..], &["--max-distance", "1 mm"]].concat()) else { panic!() };
        let CValue::Arr(made) = &made["outputs"] else { panic!() };
        let field = text(&made[0], &["element"]);
        let id = new_report(&pc);
        for (format, shown) in all_formats(&pc, &id, name) {
            match format {
                "PDF" | "HTML" => {
                    let said =
                        format!("Isometric view, seen from {from}. A is the highest deviation, B the lowest one.");
                    assert!(shown.contains(&said), "{format}: {shown}");
                    assert!(!shown.contains("the next picture shows"), "{format}: {shown}");
                    assert!(shown.contains("Highest deviation (A in the picture) +0."), "{format}: {shown}");
                }
                // A program finds the number without a plus and without a sign for a text in front of it.
                "XLSX" => assert!(shown.contains("Highest deviation (A in the picture) 0."), "{shown}"),
                _ => assert!(shown.contains("Highest deviation (A in the picture),0."), "{shown}"),
            }
        }
        pc.done(&["report", "exclude-result", "--result", &field, "--reason", "seen"]);
    }
}

/// A report that is called as its project says the name once in its head and once in its footer.
#[test]
fn a_name_of_the_project_and_the_report_is_said_once() {
    let pc = Computer::new("name");
    let exported = |title: &str, name: &str| {
        let made = pc.done(&["report", "apply-template", "--template", "tmpl:char-table", "--title", title]);
        let id = text(&made, &["report_id"]);
        let file = |command: &str, end: &str| {
            let name = format!("{name}.{end}");
            pc.done(&["report", command, "--resolved", &id, "--root", "root:out", "--name", &name]);
            std::fs::read(pc.base.join("out").join(name)).unwrap()
        };
        let html = html_texts(&String::from_utf8(file("export-html", "html")).unwrap());
        // What the first page says, the HTML in lines, since a name can have blanks.
        (html.join("\n"), pdf_pages(&file("export-pdf", "pdf")).remove(0))
    };
    let (html, page) = exported("Housing", "other");
    let label = html.lines().find_map(|line| line.strip_prefix("Project: ")).unwrap().to_owned();
    assert!(page.contains(&format!("Housing, {label} · Page 1 of")), "{page}");
    let (html, page) = exported(&label, "same");
    assert_eq!(html.matches(&label).count(), 1, "{html}");
    // Once in the head and once in the footer.
    assert_eq!(page.matches(&label).count(), 2, "{page}");
    assert!(page.contains(&format!("{label} · Page 1 of")), "{page}");
}

/// Without anything that can draw, the report says so in the place of the picture and is written all the same.
#[test]
fn a_computer_that_cannot_draw_still_gets_its_report() {
    let pc = Computer::new("undrawn-report");
    let scan = wedge(&pc);
    let mesh = elements(&pc).into_iter().find(|id| *id != scan).unwrap();
    pc.done(&[
        "compare",
        "surface-actual",
        "--actual",
        &scan,
        "--reference",
        &mesh,
        "--method",
        "normal",
        "--max-distance",
        "1 mm",
    ]);
    let id = new_report(&pc);
    let none = [("VK_DRIVER_FILES", "/nowhere.json"), ("VK_ICD_FILENAMES", "/nowhere.json")];
    let export = ["report", "export-html", "--resolved", &id, "--root", "root:out", "--name", "a.html"];
    let (code, envelope) = pc.fid_with(&export, &none);
    assert_eq!(code, 0, "{:?}", envelope.error);
    let shown = html_texts(&std::fs::read_to_string(pc.base.join("out/a.html")).unwrap()).join(" ");
    let why = "No picture of this comparison: this computer has nothing that can draw it, not even in software.";
    assert!(shown.contains(why) && shown.contains("Highest deviation"), "{shown}");
}

/// A typed length in millimetres, as a picked point has three of them.
fn picked(p: [f64; 3]) -> String {
    let [x, y, z] = p.map(|v| format!(r#"{{"value":"{v:.3}","unit":"mm"}}"#));
    format!("[{x},{y},{z}]")
}

/// The report says in words which alignment a comparison was made in and who made it, and first of all when it has
/// changed since. That an agent made it counts at once and is no doubt (D-072).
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
    pc.done(&[&compare[..], &["--max-distance", "0.001m", "--alignment", &on]].concat());

    let made = pc.done(&["report", "apply-template", "--template", "tmpl:char-table", "--title", "Cover"]);
    let report = text(&made, &["report_id"]);
    let shown = |name: &str| {
        let name = format!("{name}.html");
        pc.done(&["report", "export-html", "--resolved", &report, "--root", "root:out", "--name", &name]);
        html_texts(&std::fs::read_to_string(pc.base.join("out").join(name)).unwrap()).join(" ")
    };
    let told = format!("Alignment by picked point pairs ({on}). Made by \"");
    let now = shown("now");
    for fact in [
        &told,
        "\", an agent or a script.",
        "It was made from numbers only",
        "Highest deviation (A in the picture) +0.0150 mm",
    ] {
        assert!(now.contains(fact), "{fact}: {now}");
    }
    assert!(!now.contains("utdated") && !now.contains("OUTDATED"), "{now}");
    assert!(!now.contains("proposed") && !now.contains("adopted"), "{now}");

    pc.done(&["align", "set-parent", "--alignment", &on, "--parent", "root"]);
    let later = shown("later");
    let outdated = later.find("Scan comparison 1 is outdated: its alignment, or what went into it, has changed");
    let table = later.find("Scan comparison 1 of 1");
    assert!(outdated.is_some() && outdated < table, "{later}");
    assert!(outdated < later.find("Uncertainty was not evaluated"), "{later}");
    let told = format!("Alignment OUTDATED: it, or what went into it, has changed since this comparison. {told}");
    assert!(later.contains(&told), "{later}");

    pc.done(&["align", "delete-alignment", "--alignment", &on, "--mode", "re_parent"]);
    let last = shown("last");
    let deleted = last.find("The alignment of scan comparison 1 was deleted. Do not use the deviations");
    assert!(deleted.is_some() && deleted < last.find("Scan comparison 1 of 1"), "{last}");
    assert!(last.contains("Alignment DELETED: it is not in the project any more."), "{last}");
    assert!(!last.contains("utdated") && !last.contains("OUTDATED"), "{last}");
}

/// The mesh `wedge`, named after its file, and the points `scan` on it. Gives the ID of the points.
fn wedge(pc: &Computer) -> String {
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
    element(pc, &["geo", "create-point-set", "--name", "scan", "--unit", "mm", "--coordinates", &on.join("; ")])
}

/// The IDs of all elements.
fn elements(pc: &Computer) -> Vec<String> {
    let CValue::Obj(list) = pc.done(&["project", "list-elements"]) else { panic!() };
    let CValue::Arr(all) = &list["elements"] else { panic!() };
    all.iter().map(|e| text(e, &["id"])).collect()
}

/// A program calls the first part of every file the same. The report names a scan by its file, also if it is the only
/// one. It names no folder, which can hold the name of a customer, also if two files have one name.
#[test]
fn scans_are_named_by_their_files() {
    let pc = Computer::new("same-name");
    let scan = wedge(&pc);
    let mesh = elements(&pc).into_iter().find(|id| *id != scan).unwrap();
    pc.done(&[
        "compare",
        "surface-actual",
        "--actual",
        &scan,
        "--reference",
        &mesh,
        "--method",
        "normal",
        "--max-distance",
        "1 mm",
    ]);
    let id = new_report(&pc);
    let import = |to: &str| {
        let to = pc.base.join("in").join(to);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        // The project refuses the same file twice, and a comment in the archive makes it another one.
        let mut bytes = std::fs::read(pc.base.join("in/wedge.3mf")).unwrap();
        let n = u8::try_from(to.as_os_str().len()).unwrap();
        let at = bytes.len() - 2;
        assert_eq!(&bytes[at..], [0, 0], "an archive without a comment");
        bytes[at] = n;
        bytes.extend(vec![b'x'; usize::from(n)]);
        std::fs::write(&to, bytes).unwrap();
        let known = elements(&pc);
        pc.done(&[
            "import",
            "mesh-3mf",
            "--source",
            &format!("root:in/{}", to.strip_prefix(pc.base.join("in")).unwrap().display()),
        ]);
        elements(&pc).into_iter().find(|id| !known.contains(id)).unwrap()
    };
    for (format, shown) in all_formats(&pc, &id, "alone") {
        assert!(shown.contains("wedge.3mf") && !shown.contains("3mf-1-0"), "{format}: {shown}");
    }
    let second = import("second wedge.3mf");
    let missing = |pc: &Computer| left_out(&pc.done(&["report", "generate-report", "--report", &id])).join(" ");
    assert!(missing(&pc).contains("1 mesh is not in this report: second wedge.3mf."), "{}", missing(&pc));
    let third = import("tuesday/second wedge.3mf");
    let said = missing(&pc);
    // By the time of the import, or by the ID if both came in the same second.
    let told: Vec<&str> = said.split("second wedge.3mf (").skip(1).filter_map(|s| s.split(')').next()).collect();
    assert_eq!(told.len(), 2, "{said}");
    assert_ne!(told[0], told[1], "{said}");
    assert!(told.iter().all(|t| t.starts_with("imported 20") || t.starts_with("ID ending ")), "{said}");
    pc.done(&[
        "compare",
        "surface-actual",
        "--actual",
        &third,
        "--reference",
        &mesh,
        "--method",
        "normal",
        "--max-distance",
        "1 mm",
    ]);
    for (format, shown) in all_formats(&pc, &id, "third") {
        assert!(shown.contains("second wedge.3mf ("), "{format}: {shown}");
        assert!(!shown.contains("tuesday") && !shown.contains("root:"), "{format}: {shown}");
    }
    // What a person called it is its name.
    pc.done(&["project", "rename-element", "--id", &second, "--name", "Left half"]);
    let said = missing(&pc);
    assert!(said.contains("Left half") && !said.contains("wedge.3mf"), "{said}");
    for (format, shown) in all_formats(&pc, &id, "renamed") {
        assert!(shown.contains("second wedge.3mf") && !shown.contains("second wedge.3mf ("), "{format}: {shown}");
    }
}

const FIT: [&str; 8] =
    ["align", "run-bestfit", "--measured", "scan", "--reference", "wedge", "--metric", "point_to_plane"];

/// Imported values are in no alignment of the project, also when it has a best fit.
#[test]
fn imported_values_do_not_use_the_best_fit_of_the_project() {
    let pc = Computer::new("bestfit-report");
    results_file(&pc);
    import(&pc, "results", &[]);
    wedge(&pc);
    pc.done(&FIT);
    for (format, shown) in all_formats(&pc, &new_report(&pc), "bestfit") {
        if matches!(format, "PDF" | "HTML") {
            assert!(shown.contains("The project has 1 alignment, which these values do not use."), "{format}: {shown}");
        }
    }
}

/// The answer's sentences about what the report does not show.
fn left_out(result: &CValue) -> Vec<String> {
    let CValue::Obj(result) = result else { panic!("{result:?}") };
    let Some(CValue::Arr(lines)) = result.get("left_out") else { panic!("{result:?}") };
    lines.iter().map(|l| if let CValue::Str(l) = l { l.clone() } else { panic!("{l:?}") }).collect()
}

fn element(pc: &Computer, args: &[&str]) -> String {
    text(&pc.done(args), &["element"])
}

/// The points and planes of the example page `docs/cli/first-report.md`. Gives the IDs of the two planes.
fn block(pc: &Computer) -> [String; 2] {
    let points = |name: &str, xyz: &str| {
        element(pc, &["geo", "create-point-set", "--name", name, "--unit", "mm", "--coordinates", xyz])
    };
    let top = points("Top points", "5 5 20.01; 55 5 20.02; 5 35 20.00; 55 35 20.01");
    let bottom = points("Bottom points", "5 5 0; 55 5 0; 5 35 0; 55 35 0");
    let hole = points("Hole points", "35.01 20 10; 30 25.02 10; 25 20 10; 30 15 10");
    let fit = |what: &str, from: &str, name: &str| element(pc, &["fit", what, "--element", from, "--name", name]);
    fit("ls-circle3", &hole, "Hole");
    [fit("ls-plane", &top, "Top"), fit("ls-plane", &bottom, "Bottom")]
}

fn distance(pc: &Computer, name: &str, [top, bottom]: &[String; 2], more: &[&str]) {
    let relate = ["construct", "relate-elements", "--name", name, "--variant", "plane_plane_distance"];
    let between = ["--inputs", top, "--inputs", bottom, "--angular-threshold", "0.1 deg"];
    pc.done(&[&relate[..], &between, more].concat());
}

const LIMITS: [&str; 6] = ["--nominal", "20 mm", "--lower-deviation", "-0.05 mm", "--upper-deviation", "0.05 mm"];

/// The example page from the first point to the finished report: the height that `fid` measured itself is in one
/// table with what was imported, with its limits and where it comes from, and the answers name what is missing.
#[test]
fn what_was_measured_here_is_in_the_report() {
    let pc = Computer::new("measured-report");
    let planes = block(&pc);
    distance(&pc, "Height", &planes, &LIMITS);
    let left = [
        "The positions, directions and sizes of 3 features are not in this report: Hole, Top, Bottom.",
        "3 point sets are not in this report: Top points, Bottom points, Hole points.",
    ];

    // Without any file.
    let report = new_report(&pc);
    assert_eq!(left_out(&pc.done(&["report", "generate-report", "--report", &report])), left);
    for (format, shown) in all_formats(&pc, &report, "alone") {
        for fact in ["Height", "20.010", "19.95", "20.05", "0.010", "measured in this project (distance"] {
            assert!(shown.contains(fact), "{format}: {fact}: {shown}");
        }
        for other in ["source file", "no results", "This report has no"] {
            assert!(!shown.contains(other), "{format}: {other}: {shown}");
        }
    }

    // With the file of the page, in which the width is too large.
    std::fs::write(
        pc.base.join("in/map.json"),
        r#"{"schema":"colmap@1","id":"example.block","version":"1.0.0","layout":"long","dialect":{"delimiter":"comma","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"},"columns":[{"field":"characteristic_id","header":"id","required":true},{"field":"characteristic_name","header":"name","required":false},{"field":"nominal","header":"nominal","required":false},{"field":"lower_limit","header":"lower","required":false},{"field":"upper_limit","header":"upper","required":false},{"field":"actual","header":"actual","required":true},{"field":"unit","header":"unit","required":true}]}"#,
    )
    .unwrap();
    std::fs::write(
        pc.base.join("in/results.csv"),
        "id,name,nominal,lower,upper,actual,unit\n1,Height,20,19.95,20.05,20.01,mm\n2,Hole diameter,10,10,10.1,10.015,mm\n3,Width,60,59.9,60.1,60.14,mm\n",
    )
    .unwrap();
    import(&pc, "results", &[]);
    for (format, shown) in all_formats(&pc, &report, "block") {
        for fact in [
            "Height, measured in this project",
            "min 19.95 mm, max 20.05 mm",
            "measured in this project (distance, plane to plane: Top and Bottom)",
            "60.14",
            "file 1 (Shop CMM 4.2)",
        ] {
            assert!(shown.contains(fact), "{format}: {fact}: {shown}");
        }
        // A table has the unit in the title of the column, and the number is one.
        let height = if ["PDF", "HTML"].contains(&format) { "20.010 mm" } else { "20.010" };
        assert!(shown.contains(height), "{format}: {shown}");
        assert_eq!(shown.contains("Value [mm]"), height == "20.010", "{format}: {shown}");
        if ["PDF", "HTML"].contains(&format) {
            assert!(shown.contains("1 of 4 values is outside its limits: "), "{format}: {shown}");
            assert!(shown.contains("does not decide whether a value conforms"), "{format}: {shown}");
            assert!(left.iter().all(|line| shown.contains(line)), "{format}: {shown}");
        }
    }
    // Both tables have the values in one order: what was measured here, then the file.
    let values = csv_with(&pc, "block", "Height,20.010,");
    let results = csv_with(&pc, "block", "Characteristic ID,");
    for (table, names) in [
        (values, ["Height", "1 Height", "2 Hole diameter", "3 Width"]),
        (results, ["Height, measured in this project", "1 Height", "2 Hole diameter", "3 Width"]),
    ] {
        let at: Vec<_> = names.iter().map(|name| table.lines().position(|line| line.contains(name))).collect();
        assert!(at.iter().all(Option::is_some) && at.is_sorted(), "{at:?}: {table}");
    }
    let export = |command: &str, option: &str, name: &str| {
        let args =
            ["report", command, "--resolved", &report, "--root", "root:out", option, name, "--overwrite", "true"];
        left_out(&pc.done(&args))
    };
    assert_eq!(export("export-pdf", "--name", "block.pdf"), left);
    assert_eq!(export("export-html", "--name", "block.html"), left);
    assert_eq!(export("export-csv", "--base", "block"), left);
    assert_eq!(export("export-spreadsheet", "--name", "block.xlsx"), left);
}

/// A value without limits is not called inside of them, and one beyond a limit never looks like one on it.
#[test]
fn a_measured_value_is_compared_only_with_limits_that_it_has() {
    let pc = Computer::new("measured-limits");
    let planes = block(&pc);
    distance(&pc, "Free", &planes, &[]);
    distance(&pc, "Tight", &planes, &["--nominal", "20 mm", "--upper-deviation", "9.9999 um"]);
    for (format, shown) in all_formats(&pc, &new_report(&pc), "limits") {
        for fact in ["Free", "no limits", "Tight", "above the upper limit", "20.0099999"] {
            assert!(shown.contains(fact), "{format}: {fact}: {shown}");
        }
        for decided in ["CONFORMS", "conforming", "Pass", "PASS", "Fail", "FAIL"] {
            assert!(!shown.contains(decided), "{format}: {decided}: {shown}");
        }
    }
}

/// What a scan command made: the element that its answer names first.
fn made(pc: &Computer, args: &[&str]) -> String {
    let CValue::Obj(answer) = pc.done(args) else { panic!("an object") };
    let CValue::Arr(outputs) = &answer["outputs"] else { panic!("an array") };
    text(&outputs[0], &["element"])
}

/// Only scans, meshes and models can be compared. The largest deviations of a comparison, a label, a section, a slice, a
/// wall thickness and a comparison point are named as what they are, and a selection and a group are no results.
#[test]
fn what_was_made_from_a_scan_is_named_by_its_kind() {
    let pc = Computer::new("scan-kinds");
    let scan = wedge(&pc);
    let mesh = elements(&pc).into_iter().find(|id| *id != scan).unwrap();
    let compare = ["compare", "surface-actual", "--actual", &scan, "--reference", &mesh, "--method", "normal"];
    let fields = ["1 mm", "2 mm"].map(|d| made(&pc, &[&compare[..], &["--max-distance", d]].concat()));
    let missing = |pc: &Computer| left_out(&pc.done(&["report", "generate-report", "--report", &new_report(pc)]));
    // The scan and the mesh are both in the comparisons, and nothing else is in the project.
    assert_eq!(missing(&pc), Vec::<String>::new());
    for field in &fields {
        let search = ["compare", "extreme-search", "--field", field, "--count", "1", "--separation", "5mm"];
        let extremes = made(&pc, &search);
        pc.done(&["compare", "point-add-labels-extremes", "--extremes", &extremes]);
    }
    // Each search finds the largest and the smallest deviation, and each of them gets a label. The pictures have
    // these: A and B stand for them.
    let details = "2 things made from scans are not in this report: largest deviations (2 of \
                   this kind).";
    assert_eq!(missing(&pc), [details]);
    for (format, shown) in all_formats(&pc, &new_report(&pc), "kinds") {
        assert!(!shown.contains("scans or models") && !shown.contains("scan or model"), "{format}: {shown}");
        assert!(shown.contains(details), "{format}: {shown}");
    }

    let section = ["compare", "section-create", "--actual", &mesh, "--nominal", &mesh, "--alignment", "none"];
    let section = made(&pc, &[&section[..], &["--definition", "single:y=10mm"]].concat());
    pc.done(&["compare", "section-compare", "--section", &section, "--spacing", "1mm", "--max-distance", "2mm"]);
    let slice = ["--cloud", &scan, "--definition", "single:y=20mm", "--thickness", "30mm"];
    pc.done(&[&["compare", "section-slice-cloud"], &slice[..]].concat());
    let wall = made(&pc, &["compare", "thickness-wall", "--source", &mesh, "--max-thickness", "80mm"]);
    pc.done(&["compare", "thickness-stats", "--field", &wall, "--min", "10mm", "--max", "20mm"]);
    pc.done(&["mesh", "select-patch", "--mesh", &mesh, "--seed-triangle", "0", "--max-dihedral", "20deg"]);
    pc.done(&["cloud", "group-clouds", "--clouds", &scan, "--name", "raw"]);
    // A second scan that nobody compared, and a smaller one of the first: only this is a scan without a comparison.
    pc.done(&["geo", "create-point-set", "--name", "spare", "--unit", "mm", "--coordinates", "0 0 0; 1 0 0; 0 1 0"]);
    made(&pc, &["cloud", "subsample-grid", "--cloud", &scan, "--spacing", "0.1mm"]);
    let missing = missing(&pc);
    let expected = [
        "3 other scan results are not in this report: section comparison, statistics of a wall thickness, wall thickness.",
        "1 point set is not in this report: spare.",
        "1 scan or model is not in this report because no scan comparison used it: points calculated in this project (",
        "4 things made from scans are not in this report: largest deviations (2 of this kind), section, slice.",
    ];
    assert_eq!(missing.len(), expected.len(), "{missing:#?}");
    assert!(missing.iter().zip(expected).all(|(line, start)| line.starts_with(start)), "{missing:#?}");
    assert!(missing[2].ends_with(")."), "{missing:#?}");
}

/// A report does not show the statistics of a wall thickness, but its first page says how much of the wall is not between
/// the limits.
#[test]
fn a_wall_outside_its_limits_is_on_the_first_page() {
    let pc = Computer::new("thin-wall");
    let scan = wedge(&pc);
    let CValue::Obj(list) = pc.done(&["project", "list-elements"]) else { panic!() };
    let CValue::Arr(all) = &list["elements"] else { panic!() };
    let mesh = all.iter().map(|e| text(e, &["id"])).find(|id| *id != scan).unwrap();
    let fine = made(&pc, &["mesh", "refine", "--mesh", &mesh, "--max-edge", "10mm"]);
    let wall = made(&pc, &["compare", "thickness-wall", "--source", &fine, "--max-thickness", "200mm"]);
    let stats = |min: &str, max: &str| {
        let CValue::Obj(told) = pc.done(&["compare", "thickness-stats", "--field", &wall, "--min", min, "--max", max])
        else {
            panic!()
        };
        let of = |v: &CValue| if let CValue::Obj(o) = v { o.clone() } else { panic!("{v:?}") };
        let told = told.get("report").map_or(told.clone(), of);
        let CValue::Arr(regions) = &told["regions"] else { panic!() };
        ["below", "above"].map(|side| if let CValue::Num(n) = of(&regions[0])[side] { n } else { panic!() })
    };
    let id = new_report(&pc);
    let first = |name: &str| {
        let file = format!("{name}.pdf");
        pc.done(&["report", "export-pdf", "--resolved", &id, "--root", "root:out", "--name", &file]);
        pdf_pages(&std::fs::read(pc.base.join("out").join(file)).unwrap()).swap_remove(0)
    };
    // Every point is within these limits.
    assert_eq!(stats("0.1mm", "200mm"), [0., 0.]);
    let shown = first("good");
    assert!(shown.contains("statistics of a wall thickness") && !shown.contains("outside its limits"), "{shown}");
    let [below, above] = stats("40mm", "60mm");
    assert!(below > 1. && above > 1., "{below} {above}");
    let told = format!(
        "statistics of a wall thickness (2 of this kind, outside its limits: {below} points are below 40.0000 mm and \
         {above} points are above 60.0000 mm)"
    );
    let shown = first("bad");
    let at = shown.find(&told);
    assert!(at.is_some(), "{told}: {shown}");
}

/// A place of `nominal` that lies 0.1 mm below its limits on the mesh `actual`. Gives its ID.
fn low_place(pc: &Computer, name: &str, [nominal, actual]: [&str; 2]) -> String {
    let at = ["--position", "60mm", "--position", "35mm", "--position", "0mm"];
    let out = ["--direction", "0", "--direction", "0", "--direction", "-1"];
    let limits = ["--search-radius", "2mm", "--lower", "0.1mm", "--upper", "0.2mm", "--name", name];
    let CValue::Obj(done) =
        pc.done(&[&["compare", "point-create", "--nominal", nominal], &at[..], &out, &limits].concat())
    else {
        panic!()
    };
    let CValue::Arr(outputs) = &done["outputs"] else { panic!("{done:?}") };
    let CValue::Str(id) = &outputs[0] else { panic!("{done:?}") };
    pc.done(&["compare", "point-evaluate", "--points", id, "--actual", actual, "--alignment", "none"]);
    id.clone()
}

/// A place on a scan is a value of the report: the first page says that it is outside its limits, also when the stage
/// of its scan was removed. Neither its scan nor its nominal is named as unused.
#[test]
fn a_place_outside_its_limits_is_on_the_first_page() {
    let pc = Computer::new("place-stages");
    let id = |field: &str, argv: &[&str]| text(&pc.done(argv), &[field]);
    let part = id("part", &["project", "create-part", "--label", "Wedge"]);
    let revision = id("revision", &["project", "create-revision", "--part", &part, "--label", "A"]);
    let plan = id("plan", &["project", "create-plan", "--revision", &revision]);
    let run = id("run", &["project", "create-run", "--plan", &plan, "--revision", &revision]);
    let stages =
        ["Op 10", "Op 20"].map(|label| id("stage", &["project", "add-stage", "--run", &run, "--label", label]));
    pc.done(&["project", "set-active-stage", "--stage", &stages[0]]);
    let scan = wedge(&pc);
    let mesh = elements(&pc).into_iter().find(|id| *id != scan).unwrap();
    low_place(&pc, "Foot", [&mesh, &mesh]);
    let report = new_report(&pc);
    let shown = |name: &str| {
        let file = format!("{name}.pdf");
        pc.done(&["report", "export-pdf", "--resolved", &report, "--root", "root:out", "--name", &file]);
        pdf_pages(&std::fs::read(pc.base.join("out").join(file)).unwrap())
    };
    let pages = shown("there");
    assert!(
        pages[0].contains("1 of 1 place on a scan is outside its limits: Foot at 60.000, 35.000, 0.000 mm."),
        "{}",
        pages[0]
    );
    let all = pages.join(" ");
    assert!(all.contains("Foot at 60.000, 35.000, 0.000 mm") && all.contains("below the lower limit"), "{all}");
    // The points of the wedge were used for nothing.
    assert!(all.contains("1 point set is not in this report: scan."), "{all}");
    assert!(!all.contains("comparison point"), "{all}");

    // The stage in use cannot be removed.
    pc.done(&["project", "set-active-stage", "--stage", &stages[1]]);
    pc.done(&["project", "remove-stage", "--stage", &stages[0]]);
    let pages = shown("gone");
    let gone = "1 value is not in this report because its stage was removed: Foot (outside its limits in Op 10).";
    assert!(pages[0].contains(gone), "{}", pages[0]);
    let all = pages.join(" ");
    assert!(!all.contains("Places on scans") && !all.contains("comparison point"), "{all}");
}

/// Whoever compared with the wrong file leaves the result out of the report. It is in none of its tables, the first page
/// says who left out what and why, and it can come back.
#[test]
fn a_result_that_was_left_out_is_named_and_can_come_back() {
    let pc = Computer::new("omitted");
    let scan = wedge(&pc);
    let mesh = elements(&pc).into_iter().find(|id| *id != scan).unwrap();
    let compare = |more: &[&str]| {
        let args = ["compare", "surface-actual", "--actual", &scan, "--reference", &mesh, "--method", "normal"];
        let CValue::Obj(made) = pc.done(&[&args[..], more].concat()) else { panic!() };
        let CValue::Arr(outputs) = &made["outputs"] else { panic!() };
        text(&outputs[0], &["element"])
    };
    let [first, second] = [&["--max-distance", "0.7"][..], &["--max-distance", "0.3"]].map(compare);
    let foot = low_place(&pc, "Foot", [&mesh, &mesh]);
    let planes = block(&pc);
    let limits = ["--nominal", "19 mm", "--lower-deviation", "-0.05 mm", "--upper-deviation", "0.05 mm"];
    distance(&pc, "Height", &planes, &limits);
    results_file(&pc);
    import(&pc, "results", &[]);
    let report = new_report(&pc);
    let whole = all_formats(&pc, &report, "whole");
    for (format, shown) in &whole {
        for what in ["700", "300", "Foot", "20.010", "25.012"] {
            assert!(shown.contains(what), "{format}: {what}: {shown}");
        }
    }

    // Nothing is guessed, and what is refused leaves no trace.
    let entries = pc.entries();
    let refused = |command: &str, name: &str| pc.refused(&["report", command, "--result", name]);
    let said = refused("exclude-result", "scan");
    assert!(said.contains("report.result_ambiguous") && said.contains(&first) && said.contains(&second), "{said}");
    let said = refused("exclude-result", "No such thing");
    assert!(said.contains("report.result_not_found"), "{said}");
    let said = refused("include-result", "Foot");
    assert!(said.contains("report.result_state") && said.contains("is not left out"), "{said}");
    assert_eq!(pc.entries(), entries);

    let done = pc.done(&["report", "exclude-result", "--result", &second, "--reason", "wrong file"]);
    assert_eq!(text(&done, &["name"]), "deviations of scan from wedge.3mf");
    assert!(refused("exclude-result", &second).contains("is left out already"));
    for name in ["Foot", "Height", "C1"] {
        pc.done(&["report", "exclude-result", "--result", name]);
    }
    let sentences = [
        "4 results were left out of this report by a script (",
        "C1 (no reason given)",
        "Foot (outside its limits; no reason given)",
        "Height (outside its limits; no reason given)",
        "deviations of scan from wedge.3mf (wrong file).",
    ];
    for (format, shown) in all_formats(&pc, &report, "part") {
        for what in ["Foot at", "20.010", "25.012", "Scan comparison 2", "300.0000"] {
            assert!(!shown.contains(what), "{format}: {what}: {shown}");
        }
        assert!(shown.contains("700"), "{format}: {shown}");
        for said in sentences {
            assert!(shown.contains(said), "{format}: {said}: {shown}");
        }
        assert!(!shown.contains("a person ("), "{format}: {shown}");
    }
    let pages = pdf_pages(&std::fs::read(pc.base.join("out/part.pdf")).unwrap());
    assert!(sentences.iter().all(|said| pages[0].contains(said)), "{}", pages[0]);
    // The scan and its nominal are still those of a result.
    let missing = left_out(&pc.done(&["report", "generate-report", "--report", &report]));
    assert!(!missing.iter().any(|line| line.contains("no scan comparison used it")), "{missing:?}");

    // Undo and redo work on it like on any other change.
    let height = |name: &str| {
        let file = format!("{name}.html");
        pc.done(&["report", "export-html", "--resolved", &report, "--root", "root:out", "--name", &file]);
        std::fs::read_to_string(pc.base.join("out").join(file)).unwrap().contains("25.012")
    };
    pc.done(&["journal", "undo"]);
    assert!(height("undone"));
    pc.done(&["journal", "redo"]);
    assert!(!height("redone"));

    for name in [&second, "Height", "C1"] {
        pc.done(&["report", "include-result", "--result", name]);
    }
    let done = pc.done(&["report", "include-result", "--result", &foot]);
    assert_eq!(text(&done, &["name"]), "Foot");
    let CValue::Obj(done) = done else { panic!() };
    assert_eq!(done["excluded"], CValue::Arr(vec![]));
    let tables = |name: &str| {
        let files = (1..).map_while(|n| std::fs::read_to_string(pc.base.join(format!("out/{name}-{n:02}.csv"))).ok());
        files.filter(|table| !table.contains("Journal head")).collect::<Vec<_>>()
    };
    all_formats(&pc, &report, "back");
    assert_eq!(tables("back"), tables("whole"));
    assert!(tables("whole").len() > 2);
}

/// The first page has what a customer looks for first, and says what nobody stated.
#[test]
fn the_first_page_says_which_part_who_measured_and_with_what() {
    let pc = Computer::new("stated");
    let planes = block(&pc);
    distance(&pc, "Height", &planes, &LIMITS);
    let report = new_report(&pc);
    let first = |name: &str| {
        let file = format!("{name}.pdf");
        pc.done(&["report", "export-pdf", "--resolved", &report, "--root", "root:out", "--name", &file]);
        pdf_pages(&std::fs::read(pc.base.join("out").join(file)).unwrap()).remove(0)
    };
    let page = first("nothing");
    let missing = "Not stated: the part, the drawing, the serial number, who measured and the measuring device.";
    assert!(page.contains(missing), "{page}");

    let set = |json: &str| pc.done(&["project", "set-metadata", "--target", "project", "--set", json]);
    set(r#"{"part_number":"4711","drawing_number":"D-12","drawing_revision":"C","serial_number":"SN 8"}"#);
    let done = set(r#"{"measured_by":"M. Weber","customer":"ACME"}"#);
    assert_eq!(text(&done, &["metadata", "customer", "text"]), "ACME");
    let page = first("some");
    for line in ["Part: 4711", "Drawing: D-12, revision C", "Serial number: SN 8", "Measured by: M. Weber"] {
        assert!(page.contains(line), "{line}: {page}");
    }
    assert!(page.contains("Not stated: the measuring device.") && !page.contains("ACME"), "{page}");

    set(r#"{"device":"CMM 3, probe 2 mm","part_number":null}"#);
    pc.done(&["journal", "undo"]);
    assert!(first("undone").contains("Not stated: the measuring device."));
    pc.done(&["journal", "redo"]);
    let page = first("redone");
    assert!(page.contains("Measured with: CMM 3, probe 2 mm") && page.contains("Not stated: the part."), "{page}");
}

/// A place on a wall thickness is a value like the others: the table has its stage, neither the thickness nor its scan is
/// called unused, and it leaves the report with the stage in which its scan was measured. Places without a name have
/// numbers.
#[test]
fn a_place_on_a_wall_goes_with_the_stage_of_its_scan() {
    let pc = Computer::new("wall-places");
    let id = |field: &str, argv: &[&str]| text(&pc.done(argv), &[field]);
    let part = id("part", &["project", "create-part", "--label", "Wedge"]);
    let revision = id("revision", &["project", "create-revision", "--part", &part, "--label", "A"]);
    let plan = id("plan", &["project", "create-plan", "--revision", &revision]);
    let run = id("run", &["project", "create-run", "--plan", &plan, "--revision", &revision]);
    let stages =
        ["Op 10", "Op 20"].map(|label| id("stage", &["project", "add-stage", "--run", &run, "--label", label]));
    pc.done(&["project", "set-active-stage", "--stage", &stages[0]]);
    let scan = wedge(&pc);
    let mesh = elements(&pc).into_iter().find(|id| *id != scan).unwrap();
    let fine = made(&pc, &["mesh", "refine", "--mesh", &mesh, "--max-edge", "10mm"]);
    let wall = made(&pc, &["compare", "thickness-wall", "--source", &fine, "--max-thickness", "200mm"]);
    let on = ["compare", "thickness-create-points", "--field", &wall, "--snap", "10mm"];
    // Two places on the lower face. A place in a corner has no value.
    let at = ["60mm", "35mm", "0mm", "90mm", "35mm", "0mm"].map(|at| ["--at", at]).concat();
    let limits = ["--lower", "1000mm", "--upper", "1001mm"];
    let CValue::Obj(done) = pc.done(&[&on[..], &at, &limits].concat()) else { panic!() };
    let CValue::Arr(outputs) = &done["outputs"] else { panic!("{done:?}") };
    let [CValue::Str(first), CValue::Str(second)] = outputs.as_slice() else { panic!("{done:?}") };
    // The numbers are those of the places that were made, whether they have a value yet or not.
    pc.done(&["compare", "point-evaluate", "--points", second]);
    let report = new_report(&pc);
    pc.done(&["report", "export-html", "--resolved", &report, "--root", "root:out", "--name", "second.html"]);
    let shown = html_texts(&std::fs::read_to_string(pc.base.join("out/second.html")).unwrap()).join(" ");
    assert!(shown.contains("place 2 at ") && !shown.contains("place 1"), "{shown}");
    pc.done(&["compare", "point-evaluate", "--points", first]);
    let places = "2 of 2 places on a scan are outside their limits: place 1 at 60.000, 35.000, 0.000 mm; place 2 at \
                  90.000, 35.000, 0.000 mm.";
    for (format, shown) in all_formats(&pc, &report, "there") {
        assert!(shown.contains("place 1 at ") && shown.contains("place 2 at "), "{format}: {shown}");
        assert!(shown.contains("below the lower limit") && shown.contains("Op 10"), "{format}: {shown}");
        assert!(!shown.contains("other scan result") && !shown.contains("scan comparison used"), "{format}: {shown}");
        if ["PDF", "HTML"].contains(&format) {
            assert!(shown.contains(places), "{format}: {shown}");
        }
    }
    let table = csv_with(&pc, "there", "What was measured there");
    assert!(table.contains("Place,Stage,") && table.contains(",Op 10,"), "{table}");

    pc.done(&["project", "set-active-stage", "--stage", &stages[1]]);
    pc.done(&["project", "remove-stage", "--stage", &stages[0]]);
    let gone = "2 values are not in this report because their stages were removed: place 1 (outside its limits in \
                Op 10), place 2 (outside its limits in Op 10).";
    for (format, shown) in all_formats(&pc, &report, "gone") {
        assert!(!shown.contains("place 1 at ") && !shown.contains("Places on scans"), "{format}: {shown}");
        assert!(shown.contains(gone), "{format}: {shown}");
    }
}

/// Another stage in use changes no result, and what was measured in a removed stage is named and not shown.
#[test]
fn a_comparison_belongs_to_the_stage_of_its_scan() {
    let pc = Computer::new("scan-stages");
    let id = |field: &str, argv: &[&str]| text(&pc.done(argv), &[field]);
    let part = id("part", &["project", "create-part", "--label", "Wedge"]);
    let revision = id("revision", &["project", "create-revision", "--part", &part, "--label", "A"]);
    let plan = id("plan", &["project", "create-plan", "--revision", &revision]);
    let run = id("run", &["project", "create-run", "--plan", &plan, "--revision", &revision]);
    let stages =
        ["Op 10", "Op 20"].map(|label| id("stage", &["project", "add-stage", "--run", &run, "--label", label]));
    pc.done(&["project", "set-active-stage", "--stage", &stages[0]]);
    let scan = wedge(&pc);
    let mesh = elements(&pc).into_iter().find(|id| *id != scan).unwrap();
    let fit = text(&pc.done(&FIT), &["alignment"]);
    let compare = ["compare", "surface-actual", "--actual", &scan, "--reference", &mesh, "--method", "normal"];
    let compared = pc.done(&[&compare[..], &["--max-distance", "1 mm", "--alignment", &fit]].concat());
    drop(compared);
    let report = new_report(&pc);
    for (at, stage) in [(0, &stages[0]), (1, &stages[1])] {
        pc.done(&["project", "set-active-stage", "--stage", stage]);
        for (format, shown) in all_formats(&pc, &report, &format!("stage{at}")) {
            assert!(shown.contains("Highest deviation"), "{format}: {shown}");
            assert!(!shown.contains("utdated") && !shown.contains("OUTDATED"), "{format}: {shown}");
        }
    }
    pc.done(&["project", "remove-stage", "--stage", &stages[0]]);
    let gone = "1 scan comparison is not in this report because its stage was removed: scan (Op 10).";
    let missing = left_out(&pc.done(&["report", "generate-report", "--report", &report]));
    assert!(missing.contains(&gone.to_owned()), "{missing:?}");
    for (format, shown) in all_formats(&pc, &report, "gone") {
        assert!(shown.contains(gone) && !shown.contains("Highest deviation"), "{format}: {shown}");
    }
}

/// Every element has an empty place in every stage. A relation that was measured in one stage is not missing in the
/// others, one that has no value at all is, and what was measured in a removed stage is named.
#[test]
fn a_stage_in_which_nothing_was_measured_misses_nothing() {
    let pc = Computer::new("stages-report");
    let id = |field: &str, argv: &[&str]| text(&pc.done(argv), &[field]);
    let part = id("part", &["project", "create-part", "--label", "Block"]);
    let revision = id("revision", &["project", "create-revision", "--part", &part, "--label", "A"]);
    let plan = id("plan", &["project", "create-plan", "--revision", &revision]);
    let run = id("run", &["project", "create-run", "--plan", &plan, "--revision", &revision]);
    let stages = ["Op 10", "Op 20", "Op 30"];
    let missing = |report: &str| -> Vec<String> {
        let all = left_out(&pc.done(&["report", "generate-report", "--report", report]));
        all.into_iter().filter(|line| line.contains("distance") || line.contains("value")).collect()
    };
    let mut report = String::new();
    let mut of = vec![];
    for (n, label) in stages.iter().enumerate() {
        let stage = id("stage", &["project", "add-stage", "--run", &run, "--label", label]);
        pc.done(&["project", "set-active-stage", "--stage", &stage]);
        of.push(stage);
        if n > 0 {
            // A stage in which nothing was measured yet.
            assert_eq!(missing(&new_report(&pc)), Vec::<String>::new(), "{label}");
        }
        let points = |what: &str, z: &str| {
            let xyz = format!("5 5 {z}; 55 5 {z}; 5 35 {z}; 55 35 {z}");
            let set = ["geo", "create-point-set", "--name", what, "--unit", "mm", "--coordinates", &xyz];
            let set = element(&pc, &set);
            element(&pc, &["fit", "ls-plane", "--element", &set, "--name", &format!("{what} plane {label}")])
        };
        let planes = [points("Top", ["20.010", "20.060", "20.020"][n]), points("Bottom", "0")];
        distance(&pc, "Height", &planes, &LIMITS);
        report = new_report(&pc);
        assert_eq!(missing(&report), Vec::<String>::new(), "{label}");
    }
    for (format, shown) in all_formats(&pc, &report, "stages") {
        for fact in ["20.010", "20.060", "20.020", "above the upper limit", "Op 10", "Op 20", "Op 30"] {
            assert!(shown.contains(fact), "{format}: {fact}: {shown}");
        }
        assert!(!shown.contains("no value"), "{format}: {shown}");
        // What is missing travels with each file.
        assert!(shown.contains("Not in this report"), "{format}: {shown}");
        assert!(shown.contains("6 features are not in this report"), "{format}: {shown}");
    }
    pc.done(&["project", "remove-stage", "--stage", &of[1]]);
    let left = ["1 value is not in this report because its stage was removed: Height (outside its limits in Op 20)."];
    assert_eq!(missing(&report), left);
    for (format, shown) in all_formats(&pc, &new_report(&pc), "removed") {
        assert!(shown.contains(left[0]) && !shown.contains("20.060"), "{format}: {shown}");
    }
}

/// Two stages with the same name stay apart, also where the values of a file have a table of their own.
#[test]
fn stages_with_the_same_name_have_the_end_of_their_id() {
    let pc = Computer::new("same-stages");
    let id = |field: &str, argv: &[&str]| text(&pc.done(argv), &[field]);
    let part = id("part", &["project", "create-part", "--label", "Housing"]);
    let revision = id("revision", &["project", "create-revision", "--part", &part, "--label", "A"]);
    let plan = id("plan", &["project", "create-plan", "--revision", &revision]);
    let run = id("run", &["project", "create-run", "--plan", &plan, "--revision", &revision]);
    let stages = [0, 1].map(|_| id("stage", &["project", "add-stage", "--run", &run, "--label", "Finished"]));
    for (stage, name) in stages.iter().zip(["C1", "C2"]) {
        pc.done(&["project", "set-active-stage", "--stage", stage]);
        write_file(&pc, "one", &[format!("{name},25,25.1,24.9,25.2,mm,OK")]);
        import(&pc, "one", &["--stage", stage]);
    }
    let whole = |s: &str| s.split_whitespace().collect::<String>();
    for (format, shown) in all_formats(&pc, &new_report(&pc), "same") {
        for stage in &stages {
            // Stages that were made one after the other can end alike, so there may be more than 4 digits.
            let shown = whole(&shown);
            let ends = (4..36).map(|n| format!("Finished(\u{2026}{})", &stage[36 - n..]));
            let name =
                ends.into_iter().find(|name| shown.contains(name)).unwrap_or_else(|| panic!("{format}: {shown}"));
            assert!(shown.contains(&whole(&format!("ID of {name}"))), "{format}: {shown}");
            // Nobody has to compare whole IDs to see which stage a value is of.
            assert!(!shown.contains(&format!("Finished{stage}")), "{format}: {shown}");
        }
    }
}

/// An export over an earlier one that had more files says which of those are still there.
#[test]
fn a_file_of_an_earlier_csv_export_is_not_left_without_a_word() {
    let pc = Computer::new("leftovers");
    results_file(&pc);
    import(&pc, "results", &[]);
    // The digest of an export stands for the report as it was then.
    let args = ["report", "export-csv", "--resolved", &new_report(&pc), "--root", "root:out", "--base", "first"];
    let clean = text(&pc.done(&args), &["report"]);
    let export = |report: &str, more: &[&str]| -> Vec<String> {
        let args = ["report", "export-csv", "--resolved", report, "--root", "root:out", "--base", "same"];
        let CValue::Obj(result) = pc.done(&[&args[..], more].concat()) else { panic!() };
        let CValue::Arr(names) = &result["leftovers"] else { panic!("{result:?}") };
        names.iter().map(|n| if let CValue::Str(n) = n { n.clone() } else { panic!("{n:?}") }).collect()
    };
    block(&pc);
    let missing = new_report(&pc);
    let list = pc.base.join("out/same-not-in-report.csv");
    assert_eq!(export(&missing, &[]), Vec::<String>::new());
    // The list says of which report it is, as the record of the export does.
    let meta = std::fs::read_to_string(pc.base.join("out/same-meta.json")).unwrap();
    let said = std::fs::read_to_string(&list).unwrap();
    let digest = format!("sha256:{}", said.lines().nth(1).unwrap().split_once("sha256:").unwrap().1.split_at(64).0);
    assert!(meta.contains(&format!("\"report_digest\":\"{digest}\"")), "{meta}: {said}");
    // The measurements of a person, under a name that an export could have given.
    let own = pc.base.join("out/same-12.csv");
    std::fs::write(&own, "part,length\r\n12,20.03\r\n").unwrap();
    let over = ["--overwrite", "true"];
    assert_eq!(export(&clean, &[&over[..], &["--preview", "true"]].concat()), ["same-not-in-report.csv"]);
    // `--dry-run` answers with what it would journal, and changes nothing.
    let entries = pc.entries();
    let dry = ["report", "export-csv", "--resolved", &clean, "--root", "root:out", "--base", "same", "--dry-run"];
    let planned = format!("{:?}", pc.done(&[&dry[..], &over].concat()));
    let named = planned.split_once("\"leftovers\"").unwrap_or_else(|| panic!("{planned}")).1;
    assert!(named.split(']').next().unwrap().contains("same-not-in-report.csv"), "{planned}");
    assert_eq!(pc.entries(), entries);
    // It is named each time, not only by the first export after it.
    for _ in 0..2 {
        assert_eq!(export(&clean, &over), ["same-not-in-report.csv"]);
        assert!(list.is_file());
    }
    // Without the record of the export before, the project knows it still.
    std::fs::remove_file(pc.base.join("out/same-meta.json")).unwrap();
    assert_eq!(export(&clean, &over), ["same-not-in-report.csv"]);
    // One changed by somebody is not a file of the export any more.
    std::fs::write(&list, "mine").unwrap();
    assert_eq!(export(&clean, &over), Vec::<String>::new());

    // A refusal names the file in the way, whichever it is, and says what to do.
    std::fs::write(pc.base.join("out/solo-01.csv"), "mine").unwrap();
    let args =
        |base: &'static str| ["report", "export-csv", "--resolved", &clean, "--root", "root:out", "--base", base];
    for (base, file) in [("solo", "solo-01.csv"), ("same", "same-meta.json")] {
        let why = pc.refused(&args(base));
        let says = format!("has a file {file} already. Take another name, or set overwrite to true to replace it.");
        assert!(why.contains(&says), "{why}");
    }
    assert_eq!(std::fs::read_to_string(pc.base.join("out/solo-01.csv")).unwrap(), "mine");

    // For a spreadsheet that is set to decimal commas, and the help says which files such a one misreads.
    let german = ["report", "export-csv", "--resolved", &clean, "--root", "root:out", "--base", "de"];
    pc.done(&[&german[..], &["--decimal-mark", "comma"]].concat());
    let table = csv_with(&pc, "de", "Characteristic;");
    assert!(table.contains(";8,031;8,000;0,031;"), "{table}");
}

/// A file has the name that a person gives it, in any language, and a name that no file can have is refused with the
/// reason.
#[test]
fn a_report_has_the_file_name_that_was_asked_for() {
    let pc = Computer::new("names");
    results_file(&pc);
    import(&pc, "results", &[]);
    let report = new_report(&pc);
    let export = |command: &str, option: &str, name: &str| {
        pc.fid(&["report", command, "--resolved", &report, "--root", "root:out", option, name])
    };
    let formats = [
        ("export-pdf", "--name", ".pdf", ".pdf"),
        ("export-html", "--name", ".html", ".html"),
        ("export-csv", "--base", "", "-01.csv"),
        ("export-spreadsheet", "--name", ".xlsx", ".xlsx"),
    ];
    for (command, option, ending, written) in formats {
        for name in ["Pr\u{fc}f block", "\u{691c}\u{67fb}\u{6210}\u{7e3e}\u{66f8} 1"] {
            let (code, said) = export(command, option, &format!("{name}{ending}"));
            assert_eq!(code, 0, "{command} {name}: {said:?}");
            assert!(pc.base.join(format!("out/{name}{written}")).is_file(), "{command} {name}");
        }
        for (name, why) in [
            ("a:b", "the character :"),
            (" a", "cannot start with a blank"),
            ("CON", "the name CON"),
            ("a\u{ff1a}b", "the character \u{ff1a} (U+FF1A)"),
            ("REPORT~1", "a ~ with a digit"),
        ] {
            let (code, said) = export(command, option, &format!("{name}{ending}"));
            let said = said.error.map(|e| e.message).unwrap_or_default();
            assert!(code != 0 && said.contains(why), "{command} {name}: {said}");
        }
    }
    let (code, said) = export("export-pdf", "--name", "Block");
    assert!(code != 0 && format!("{said:?}").contains("has to end with .pdf"), "{said:?}");
    // The same letters, composed in another way: the file is there already.
    let (code, said) = export("export-pdf", "--name", "Pru\u{308}f block.pdf");
    assert!(code != 0 && format!("{said:?}").contains("has a file Pr\u{fc}f block.pdf already"), "{said:?}");
}

/// A report says of which of its values the project has an uncertainty, and calls no other one evaluated. All formats
/// say it.
#[test]
fn an_uncertainty_of_the_project_is_neither_denied_nor_given_to_others() {
    let pc = Computer::new("declared");
    write_file(&pc, "two", &["C1,25,25.1,24.9,25.2,mm,OK".to_owned(), "C2,10,10.1,9.9,10.2,mm,OK".to_owned()]);
    import(&pc, "two", &[]);
    let none = "Uncertainty was not evaluated, so";
    let one =
        "The project has an uncertainty for 1 of 2 values that this report does not use yet: C1. The other one was \
               not evaluated.";
    let whole = |s: &str| s.split_whitespace().collect::<String>();
    let shown = |name: &str| all_formats(&pc, &new_report(&pc), name).map(|(format, shown)| (format, whole(&shown)));
    let contains = |shown: &str, said: &str| shown.contains(&whole(said));
    for (format, shown) in shown("before") {
        assert!(contains(&shown, "Not evaluated.") && !contains(&shown, "has an uncertainty"), "{format}: {shown}");
    }
    pc.done(&["unc", "declare-uncertainty", "--char", "C1", "--U", "0.004", "--unit", "mm", "--source", "Gauge study"]);
    for (format, shown) in shown("after") {
        assert!(contains(&shown, one) && !contains(&shown, none), "{format}: {shown}");
        // The table of results tells them apart too, and says of neither what is not so.
        assert!(!contains(&shown, "Uncertainty of every value"), "{format}: {shown}");
        assert!(contains(&shown, "not used here") && contains(&shown, "not evaluated"), "{format}: {shown}");
    }
    // A height that was measured here has none, and page 1 and the note under the table agree on that.
    distance(&pc, "Height", &block(&pc), &LIMITS);
    let [(_, pdf), (_, html), (_, csv), ..] = shown("measured");
    // Each row has the word that belongs to its own value.
    for (name, own, other) in [
        (",C1,25.0,", ",notusedhere,", ",notevaluated,"),
        (",C2,10.0,", ",notevaluated,", ",notusedhere,"),
        (",\"Height,measuredinthisproject\",", ",notevaluated,", ",notusedhere,"),
    ] {
        let row = csv.split_once(name).unwrap_or_else(|| panic!("{name}: {csv}")).1;
        let first = |word: &str| row.find(word).unwrap_or(usize::MAX);
        assert!(first(own) < first(other), "{name}: {row}");
    }
    for shown in [pdf, html] {
        assert!(
            contains(&shown, "for 1 of 3 values that this report does not use yet: C1. The others were"),
            "{shown}"
        );
        assert!(
            contains(&shown, "The uncertainty of the values measured in this project was not evaluated."),
            "{shown}"
        );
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
/// gave: a program is recorded, released and run for other parts with the shipped `fid` alone.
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
    let mut known = std::collections::BTreeMap::<&str, String>::new();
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
        assert_eq!(code, 0, "{args:?}: {envelope:?}");
        let result = envelope.result.unwrap_or(CValue::Null);
        for key in ["draft_digest", "program_id", "report_id", "run_id"] {
            known.extend(text_at(&result, &[key]).map(|v| (key, v)));
        }
        let shown = format!("{result:?}");
        match args[1] {
            "check" => assert!(shown.contains("\"passed\": Bool(true)"), "{shown}"),
            "run" => assert_eq!(text_at(&result, &["outcome"]).as_deref(), Some("succeeded"), "{shown}"),
            "run-batch" => assert!(shown.contains("Str(\"succeeded\")") && !shown.contains("failed"), "{shown}"),
            "show-results" => assert!(shown.contains("0.0345") || shown.contains("34.5"), "{shown}"),
            _ => {}
        }
    }
    assert!(pc.base.join("work/bracket.pdf").exists() && pc.base.join("work/part1.dfq").exists());
}

/// A comparison of a project that an earlier version made (commit 98f8ef799): its 3-2-1 has the origin where the faces
/// were probed, 24 and 20 mm from the corner, and nothing in the record of that time says so. Read today, it does.
#[test]
fn a_comparison_in_an_old_321_says_that_its_origin_can_be_wrong() {
    fn copy(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
            let to = to.join(entry.file_name());
            match entry.file_type().unwrap().is_dir() {
                true => copy(&entry.path(), &to),
                false => drop(std::fs::copy(entry.path(), to).unwrap()),
            }
        }
    }
    let pc = Computer::new("old-321");
    let recorded = "../../fixtures/aln/model/recorded/project-98f8ef799";
    std::fs::remove_dir_all(pc.base.join("work/p")).unwrap();
    copy(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(recorded), &pc.base.join("work/p"));
    let old = "01a2a126-58c0-72e3-bf87-86220631be6d";
    let field = "88efeedf-f31b-5920-8ceb-af2d81d0b0b6";
    // The project opens, and its one comparison can be read: made again, it is the same as the recorded one.
    let results = || {
        let made = pc.done(&["project", "list-elements", "--check-scan-results"]);
        let CValue::Obj(all) = &made else { panic!("an object") };
        let CValue::Obj(all) = &all["scan_results"] else { panic!("{made:?}") };
        let CValue::Arr(rows) = &all["results"] else { panic!("{made:?}") };
        let unread = rows.iter().filter(|r| text(r, &["readable"]) != "yes").map(|r| text(r, &["id"]));
        (all["cannot_be_read"].clone(), unread.collect::<Vec<_>>())
    };
    assert_eq!(results(), (CValue::Num(0.0), vec![]));
    // Its alignment is there, and the comparison can be made again.
    let CValue::Arr(alignments) = pc.done(&["align", "list-alignments"]) else { panic!("a list") };
    assert!(alignments.len() == 1 && format!("{alignments:?}").contains(old), "{alignments:?}");
    let compare = ["--method", "normal", "--max-distance", "0.5m", "--alignment", old];
    let pair =
        ["--actual", "01a2a125-ec3f-725b-9ff9-8e65c6f7a7ad", "--reference", "ad240f6f-befb-5e71-a212-e98b242d4e6d"];
    let made = pc.done(&[&["compare", "surface-actual"], &pair[..], &compare].concat());
    // The same one as the program of that time gave, under the same ID.
    let digest = "sha256:32234c5ac924cf3d61f00d11e36978a4d1536c3d933a44467f98235ef9fdb40a";
    assert!(format!("{made:?}").contains(field) && format!("{made:?}").contains(digest), "{made:?}");
    assert_eq!(results(), (CValue::Num(0.0), vec![]));
    let bins = || {
        let bins = ["compare", "surface-bin", "--field", field, "--bands", "0,1m"];
        let CValue::Obj(made) = pc.done(&bins) else { panic!("an object") };
        made.get("alignment_warnings").cloned()
    };
    let said = Some(CValue::Arr(vec![CValue::Str("old_321_origin".into())]));
    assert_eq!(bins(), said);
    let shown = |name: &str| {
        let made = pc.done(&["report", "apply-template", "--template", "tmpl:char-table", "--title", "Old"]);
        let name = format!("{name}.html");
        let report = text(&made, &["report_id"]);
        pc.done(&["report", "export-html", "--resolved", &report, "--root", "root:out", "--name", &name]);
        html_texts(&std::fs::read_to_string(pc.base.join("out").join(name)).unwrap()).join(" ")
    };
    let first = "The origin of the alignment of scan comparison 1 can be wrong by centimetres";
    let now = shown("now");
    let at = now.find(first);
    assert!(at.is_some() && at < now.find("Scan comparison 1 of 1"), "{now}");
    assert!(now.contains("3-2-1 alignment of version 1.0.0"), "{now}");
    // Also when the alignment itself is gone.
    let gone = ["--alignment", old, "--mode", "re_parent"];
    pc.done(&[&["align", "delete-alignment"], &gone[..]].concat());
    assert_eq!(bins(), said);
    let gone = shown("gone");
    assert!(gone.contains("was deleted") && gone.contains(first), "{gone}");
}

/// The worst place of a part can be too far away for a comparison to judge it. The first page says so.
#[test]
fn points_beyond_the_search_distance_are_on_the_first_page() {
    let pc = Computer::new("too-far");
    let scan = wedge(&pc);
    let mesh = elements(&pc).into_iter().find(|id| *id != scan).unwrap();
    // No distance is known beyond a kilometre.
    let clouds = [("known", "60 37 -5"), ("some", "60 37 -5; 60 39 -2000000"), ("unknown", "60 39 -2000000")];
    for (name, far) in clouds {
        let points = format!("60 35 0; 62 35 0.01; 62 37 -3; {far}");
        let below =
            element(&pc, &["geo", "create-point-set", "--name", name, "--unit", "mm", "--coordinates", &points]);
        let compare = ["compare", "surface-actual", "--actual", &below, "--reference", &mesh, "--method", "normal"];
        pc.done(&[&compare[..], &["--max-distance", if name == "unknown" { "4 mm" } else { "1 mm" }]].concat());
    }
    let id = new_report(&pc);
    pc.done(&["report", "export-pdf", "--resolved", &id, "--root", "root:out", "--name", "a.pdf"]);
    let shown = pdf_pages(&std::fs::read(pc.base.join("out/a.pdf")).unwrap()).swap_remove(0);
    let why = "not judged, because the reference is more than";
    for said in [
        format!("were {why} 1.0000 mm away: the farthest is 5.0000 mm away. The deviations"),
        format!("were {why} 1.0000 mm away: the farthest is at least 5.0000 mm away. The deviations"),
        format!("was {why} 4.0000 mm away. The deviations"),
    ] {
        assert_eq!(shown.matches(&said).count(), 1, "{said}: {shown}");
    }
}
