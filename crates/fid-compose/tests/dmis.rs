//! `import.results_dmis@1` (IO.RES.TRANS.DMIS) through the composed host: DMIS output files as results.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;

use common::*;
use fid_canon::CValue::{self, Bool, Null, Obj, Str};
use lab::*;
use std::fs;
use std::path::Path;

const IMPORT: &str = "import.results_dmis@1";

struct File(Lab);

impl File {
    fn new(name: &str, text: &[u8]) -> File {
        let lab = Lab::new(name);
        fs::write(lab.0.join("in/r.dmo"), text).unwrap();
        File(lab)
    }

    fn fixture(name: &str, file: &str) -> File {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/dmis/out");
        File::new(name, &fs::read(folder.join(file)).unwrap())
    }

    fn params(sizes: Option<&str>, more: &[(&'static str, CValue)]) -> Vec<(&'static str, CValue)> {
        let mut all =
            vec![("source", s("root:src/r.dmo")), ("source_software", s("CMM")), ("create_missing", Bool(true))];
        all.extend(sizes.map(|name| ("sizes_are", s(name))));
        all.extend_from_slice(more);
        all
    }

    fn take(&self, sizes: Option<&str>) -> CValue {
        self.0.ok(IMPORT, &File::params(sizes, &[]))
    }

    fn refused(&self, sizes: Option<&str>) -> String {
        self.0.refused(IMPORT, &File::params(sizes, &[]))
    }

    /// Value, unit, limits, nominal and outcome of each result by its characteristic.
    fn results(&self) -> Vec<(String, String)> {
        self.0.ok("stats.register_catalog@1", &[("project", s("root:work/p"))]);
        let all = self.0.ok("stats.query_results@1", &[("sort", CValue::Arr(vec![s("characteristic")]))]);
        let text = |v: &CValue| match v {
            Str(t) => t.clone(),
            Null => "-".to_owned(),
            other => panic!("{other:?}"),
        };
        let of = |e: &CValue| {
            let r = at(e, &["transcription", "result"]);
            let own = |key: &str| match at(r, &["as_reported"]) {
                Obj(o) => o.get(key).map_or("-".to_owned(), text),
                _ => panic!(),
            };
            let line = [
                text(at(r, &["value", "text"])),
                text(at(r, &["value", "unit"])),
                own("lower_limit"),
                own("upper_limit"),
                own("nominal"),
                text(at(r, &["decision", "outcome"])),
            ];
            (text(at(r, &["characteristic"])), line.join(" "))
        };
        list(&all, &["entries"]).iter().map(of).collect()
    }
}

fn warnings(answer: &CValue, code: &str) -> Vec<String> {
    let all = list(answer, &["warnings"]).iter().filter(|w| at(w, &["code"]) == &s(code));
    all.map(|w| text_at(w, &["detail", "text"]).unwrap()).collect()
}

#[test]
fn ac1_twelve_results_go_in_as_deviations() {
    let file = File::fixture("dmis-twelve", "twelve_results.dmo");
    let before = file.0.entries();
    let answer = file.take(Some("deviations"));
    assert_eq!(file.0.entries(), before + 1);
    let results = file.results();
    let of = |label: &str| results.iter().find(|(c, _)| c == label).unwrap().1.as_str();
    assert_eq!(results.len(), 12);
    assert_eq!(results.iter().filter(|(_, r)| r.ends_with("NONCONFORMS")).count(), 2);
    assert_eq!(of("D1"), "0.012 mm -0.05 0.05 0 CONFORMS");
    assert_eq!(of("D2"), "0.062 mm - - 0 NONCONFORMS");
    assert_eq!(of("F1"), "0.0310 mm - 0.02 - NONCONFORMS");
    assert_eq!(of("AB1"), "30.1 deg - - 0 CONFORMS");
    assert!(warnings(&answer, "sizes_read_as")[0].contains("1 ANGLB, 2 DIAM, 1 RAD, 1 WIDTH"), "{answer:?}");
    assert!(warnings(&answer, "limits_not_known")[0].starts_with("10 of 12"), "{answer:?}");
    assert_eq!(warnings(&answer, "header_statement").len(), 2);
}

#[test]
fn ac2_and_ac3_what_the_file_does_not_say_is_asked() {
    let file = File::fixture("dmis-asked", "twelve_results.dmo");
    let unnamed: Vec<_> =
        File::params(Some("deviations"), &[]).into_iter().filter(|(k, _)| *k != "source_software").collect();
    assert!(file.0.refused(IMPORT, &unnamed).contains("source_software_required"));
    let why = file.refused(None);
    for part in ["sizes_unclear", "TA(D1)=TOL/DIAM,0.012,INTOL", "-0.05 to 0.05", "is 0.012, or it differs by 0.012"] {
        assert!(why.contains(part), "{part}: {why}");
    }
    let why = file.refused(Some("actuals"));
    for part in ["sizes_contradicted", "line 11", "TA(D1)", "no larger than its own tolerance"] {
        assert!(why.contains(part), "{part}: {why}");
    }
}

#[test]
fn ac3_deviations_that_the_flags_contradict_are_refused() {
    let head = "UNITS/MM,ANGDEC\nT(D)=TOL/DIAM,-0.05,0.05\n";
    let actual = File::new("dmis-actual", format!("{head}TA(D)=TOL/DIAM,12.012,INTOL\n").as_bytes());
    let why = actual.refused(Some("deviations"));
    assert!(why.contains("sizes_contradicted") && why.contains("not between them"), "{why}");
    let answer = actual.take(Some("actuals"));
    assert_eq!(actual.results(), [("D".to_owned(), "12.012 mm - - - CONFORMS".to_owned())]);
    let why = &warnings(&answer, "limits_not_comparable")[0];
    assert!(why.contains("of 1 of 1 results are read as allowed deviations") && why.contains("-0.05 to 0.05"), "{why}");
    let inside = File::new("dmis-inside", format!("{head}TA(D)=TOL/DIAM,0.04,OUTOL\n").as_bytes());
    assert!(inside.refused(Some("deviations")).contains("is between them"));
    let negative = File::new("dmis-negative", b"UNITS/MM,ANGDEC\nTA(D)=TOL/DIAM,-0.01,OUTOL\n");
    assert!(negative.refused(Some("actuals")).contains("larger than 0"));
}

/// A tolerance whose lower limit is above its upper one is said to be so, and not to be missing.
#[test]
fn reversed_limits_are_named() {
    let text = "UNITS/MM,ANGDEC\nT(D)=TOL/DIAM,0.05,-0.05\nTA(D)=TOL/DIAM,0.01,INTOL\n";
    let file = File::new("dmis-reversed", text.as_bytes());
    let answer = file.take(Some("deviations"));
    let why = &warnings(&answer, "limits_reversed")[0];
    assert!(why.contains("of 1 of 1 results is larger than the upper one") && why.contains("TA(D) in line 3"), "{why}");
    assert!(warnings(&answer, "limits_not_known").is_empty(), "{answer:?}");
    assert_eq!(file.results(), [("D".to_owned(), "0.01 mm - - 0 CONFORMS".to_owned())]);
}

#[test]
fn ac4_and_ac5_zones_need_no_answer() {
    let text = "TA(F)=TOL/FLAT,0.01,INTOL\nUNITS/MM,ANGDEC\nT(F)=TOL/FLAT,0.10\nTA(F)=TOL/FLAT,0.020,INTOL\nUNITS/INCH,ANGDEC\n\
                TA(F)=TOL/FLAT,0.0008,INTOL\nTA(G)=TOL/FLAT,0.01,0.02,INTOL\nT(P)=TOL/POS,3D,0.1,MMC\nTA(P)=TOL/POS,3D,0.12,MMC,INTOL\n";
    let file = File::new("dmis-zones", text.as_bytes());
    let answer = file.take(None);
    let mut results = file.results();
    results.sort();
    let of = |c: &str, r: &str| (c.to_owned(), r.to_owned());
    // The limit of the third one is in the other unit, and the zone of the position may have grown.
    let expected = [
        of("F", "0.0008 in - - - CONFORMS"),
        of("F", "0.01 - - - - CONFORMS"),
        of("F", "0.020 mm - 0.10 - CONFORMS"),
        of("P", "0.12 in - - - CONFORMS"),
    ];
    assert_eq!(results, expected);
    assert!(format!("{answer:?}").contains("TA(G): it has more than one number"), "{answer:?}");
}

#[test]
fn ac7_what_is_not_read_is_named() {
    let file = File::fixture("dmis-unknown", "with_unknown.dmo");
    let answer = file.take(Some("deviations"));
    assert_eq!(warnings(&answer, "form_unknown"), ["line 5: TOL is not in a form that is known"]);
    let kinds = warnings(&answer, "statements_not_read");
    assert!(kinds.iter().any(|k| k == "VENDORX: 1, the first in line 3"), "{kinds:?}");
}

/// What the review of this import found: numbers without a zero, distances and rounded numbers that are no
/// contradiction, limits of the size itself, and a label for several features.
#[test]
fn numbers_limits_and_labels_as_files_have_them() {
    let one = |name: &str, lines: &str, sizes: &str| {
        let file = File::new(name, format!("UNITS/METER,ANGDEC\n{lines}").as_bytes());
        let answer = file.take(Some(sizes));
        let mut results = file.results();
        results.sort();
        (results.into_iter().map(|(_, r)| r).collect::<Vec<_>>(), answer)
    };
    let (short, _) = one(
        "dmis-zero",
        "T(D)=TOL/DIAM,-.05,.05\nTA(D)=TOL/DIAM,.01,INTOL\nT(F)=TOL/FLAT,5.\nTA(F)=TOL/FLAT,-0.5,INTOL\n",
        "deviations",
    );
    assert_eq!(short, ["0.01 m -0.05 0.05 0 CONFORMS", "-0.5 m - 5 - CONFORMS"]);
    let beyond = File::new("dmis-beyond", b"UNITS/MM,ANGDEC\nT(F)=TOL/FLAT,.02\nTA(F)=TOL/FLAT,0.03,INTOL\n");
    beyond.take(None);
    assert_eq!(beyond.results()[0].1, "0.03 mm - 0.02 - NOT_DECIDABLE");
    let wide = File::new("dmis-wide", b"UNITS/MM,ANGDEC\nT(D)=TOL/DIAM,-.05,.05\nTA(D)=TOL/DIAM,12.01,INTOL\n");
    assert!(wide.refused(Some("deviations")).contains("sizes_contradicted"));

    let level = "T(D)=TOL/DISTB,-0.1,0.1\nTA(D)=TOL/DISTB,0.03,INTOL\nTA(E)=TOL/DISTB,-25.01,XAXIS,INTOL\n";
    assert_eq!(one("dmis-level", level, "actuals").0, ["0.03 m - - - CONFORMS", "-25.01 m - - - CONFORMS"]);
    let rounded = "T(D)=TOL/DIAM,-0.05,0.05\nTA(D)=TOL/DIAM,0.050,OUTOL\n";
    assert_eq!(one("dmis-rounded", rounded, "deviations").0, ["0.050 m -0.05 0.05 0 NONCONFORMS"]);
    let fit = "T(D)=TOL/DIAM,0.022,0.035\nTA(D)=TOL/DIAM,0.03,INTOL\n";
    assert_eq!(one("dmis-fit", fit, "deviations").0, ["0.03 m 0.022 0.035 0 CONFORMS"]);

    // Limits of the size itself are those of a measured size, and none of a deviation.
    let sizes = "T(D)=TOL/DIAM,9.95,10.05\nTA(D)=TOL/DIAM,10.01,INTOL\n";
    assert_eq!(one("dmis-sizes", sizes, "actuals").0, ["10.01 m 9.95 10.05 - CONFORMS"]);
    // The deviations of a large press fit are no limits of a size, although they are as far from 0.
    let press = "T(D)=TOL/DIAM,0.284,0.313\nTA(D)=TOL/DIAM,250.320,OUTOL\nTA(D)=TOL/DIAM,250.300,INTOL\n";
    let (none, answer) = one("dmis-press", press, "actuals");
    assert_eq!(none, ["250.300 m - - - CONFORMS", "250.320 m - - - NONCONFORMS"]);
    assert!(warnings(&answer, "limits_not_comparable")[0].contains("2 of 2"), "{answer:?}");
    let wrong = File::new("dmis-press-wrong", format!("UNITS/MM,ANGDEC\n{press}").as_bytes());
    assert!(wrong.refused(Some("deviations")).contains("sizes_contradicted"));
    let press = "T(D)=TOL/DIAM,0.284,0.313\nTA(D)=TOL/DIAM,0.300,INTOL\nTA(D)=TOL/DIAM,0.32,OUTOL\n";
    let expected = ["0.300 m 0.284 0.313 0 CONFORMS", "0.32 m 0.284 0.313 0 NONCONFORMS"];
    assert_eq!(one("dmis-press-dev", press, "deviations").0, expected);

    let several = "FA(H1)=FEAT/POINT,CART,0,0,0\nTA(D)=TOL/CORTOL,XAXIS,10.0,INTOL\nFA(H2)=FEAT/POINT,CART,0,0,0\n\
                   TA(d)=TOL/CORTOL,YAXIS,20.0,INTOL\nTA(E)=TOL/FLAT,1,INTOL\nTA(E)=TOL/FLAT,2,INTOL\n";
    let (both, answer) = one("dmis-labels", several, "actuals");
    assert_eq!(both.len(), 4);
    let named = warnings(&answer, "label_repeated");
    assert!(named.len() == 1 && named[0].contains("CORTOL XAXIS H1; CORTOL YAXIS H2"), "{named:?}");
}

/// A label that the results catalog cannot hold is left out and named, and the results can still be listed.
#[test]
fn a_label_that_is_too_long_is_left_out() {
    let text = format!("UNITS/MM,ANGDEC\nTA({})=TOL/FLAT,0.01,INTOL\nTA(F)=TOL/FLAT,0.02,INTOL\n", "L".repeat(1100));
    let file = File::new("dmis-label", text.as_bytes());
    let answer = file.take(None);
    assert!(format!("{answer:?}").contains("its label is longer than 1024 bytes"), "{answer:?}");
    assert_eq!(file.results().len(), 1);
}

/// Deviations and measured sizes of one characteristic are no statistics.
#[test]
fn deviations_and_sizes_of_one_characteristic_are_not_mixed() {
    let lines = |base: f64| {
        (0..30).map(|i| format!("TA(D)=TOL/DIAM,{:.4},INTOL\n", base + f64::from(i) * 1e-4)).collect::<String>()
    };
    let head = "UNITS/MM,ANGDEC\nT(D)=TOL/DIAM,-0.05,0.05\n";
    let file = File::new("dmis-mixed", format!("{head}{}", lines(0.003)).as_bytes());
    file.take(Some("deviations"));
    let capability = |file: &File| {
        let options = [("name", s("all")), ("order", s("part-sequence")), ("rows_are", s("pieces"))];
        let set = text_at(&file.0.ok("stats.save_dataset@1", &options), &["id"]).unwrap();
        let all = file.0.ok("stats.compute_capability@1", &[("dataset", s(&set))]);
        at(&all, &["indices", "0", "status"]).clone()
    };
    assert_eq!(capability(&file), s("OK"));
    fs::write(file.0 .0.join("in/r.dmo"), format!("{head}{}", lines(12.003))).unwrap();
    file.take(Some("actuals"));
    assert_eq!(capability(&file), s("NOMINALS_DIFFER"));
}

/// A unit that is not understood is neither the old one nor the one of the caller. A comment behind a
/// statement and labels in small letters are no obstacle.
#[test]
fn a_unit_that_is_not_understood_is_none() {
    let text = "UNITS/MM,ANGDEC\nTA(a)=TOL/FLAT,0.02,INTOL $$ note\nUNITS/IN,ANGDEC\nTA(b)=TOL/FLAT,0.001,INTOL\n";
    let file = File::new("dmis-units", text.as_bytes());
    let why = file.0.refused(IMPORT, &File::params(None, &[("unit", s("mm"))]));
    assert!(why.contains("units_not_understood") && why.contains("line 3"), "{why}");
    let answer = file.take(None);
    let of = |c: &str, r: &str| (c.to_owned(), r.to_owned());
    assert_eq!(file.results(), [of("a", "0.02 mm - - - CONFORMS"), of("b", "0.001 - - - - CONFORMS")]);
    assert_eq!(warnings(&answer, "units_not_understood").len(), 1);
}

/// A given unit of length is none for an angle, and a file without a result is refused.
#[test]
fn an_angle_does_not_get_a_unit_of_length() {
    let file = File::new("dmis-angle", b"TA(A)=TOL/ANGLB,0.1,INTOL\nTA(F)=TOL/FLAT,0.01,INTOL\n");
    let answer = file.0.ok(IMPORT, &File::params(Some("deviations"), &[("unit", s("mm"))]));
    assert_eq!(file.results(), [("F".to_owned(), "0.01 mm - - - CONFORMS".to_owned())]);
    assert!(format!("{answer:?}").contains("an angle without a unit"), "{answer:?}");
    let none = File::new("dmis-none", b"UNITS/MM,ANGDEC\n");
    assert!(none.refused(None).contains("no result that can be read"));
}

/// A form value has the nominal 0, and many files leave it out. With the same limit they belong together.
#[test]
fn a_nominal_of_zero_can_be_left_out() {
    let lab = Lab::new("nominal-zero");
    let field = |f: &str, h: &str| format!(r#"{{"field":"{f}","header":"{h}","required":false}}"#);
    let columns =
        [("part_id", "p"), ("characteristic_id", "c"), ("actual", "actual"), ("unit", "u"), ("upper_limit", "usl")];
    let columns: Vec<_> = columns.iter().chain(&[("nominal", "nominal")]).map(|(f, h)| field(f, h)).collect();
    let map = format!(
        r#"{{"schema":"colmap@1","id":"t.z","version":"1.0.0","layout":"long","dialect":{{"delimiter":"semicolon",
"decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"}},"columns":[{}]}}"#,
        columns.join(",")
    );
    fs::write(lab.0.join("in/map.json"), map).unwrap();
    for (file, nominal) in [("a", "0"), ("b", "")] {
        let rows: String = (0..30).map(|i| format!("{file}{i};Flatness;0.0{};mm;0.1;{nominal}\n", 10 + i)).collect();
        fs::write(lab.0.join(format!("in/{file}.csv")), format!("p;c;actual;u;usl;nominal\n{rows}")).unwrap();
        let params = [
            ("source", s(&format!("root:src/{file}.csv"))),
            ("map", s("root:src/map.json")),
            ("source_software", s("G")),
            ("create_missing", Bool(true)),
        ];
        lab.ok("import.results_csv@1", &params);
    }
    let options = [("name", s("all")), ("order", s("part-sequence")), ("rows_are", s("pieces"))];
    let set = text_at(&lab.ok("stats.save_dataset@1", &options), &["id"]).unwrap();
    let all = lab.ok("stats.compute_capability@1", &[("dataset", s(&set))]);
    let row = at(&all, &["indices", "0"]);
    assert_eq!((at(row, &["status"]), number(row, &["n"])), (&s("OK"), 60.0), "{row:?}");
}

/// Results of a file with one kind of tolerance: what becomes of them, or why they are refused.
fn judged(
    name: &str,
    limits: &str,
    rows: &[&str],
    sizes: &str,
    limits_are: Option<&str>,
) -> Result<Vec<String>, String> {
    let rows: String =
        rows.iter().enumerate().map(|(i, r)| format!("TA(D)=TOL/{r}\n").replace("(D)", &format!("(D{i})"))).collect();
    let word = rows.split(['/', ',']).nth(1).unwrap().to_owned();
    let defined: String = (0..9).map(|i| format!("T(D{i})=TOL/{word},{limits}\n")).collect();
    let file = File::new(name, format!("UNITS/MM,ANGDEC\n{defined}{rows}").as_bytes());
    let said: Vec<_> = limits_are.map(|l| ("limits_are", s(l))).into_iter().collect();
    let params = File::params(Some(sizes), &said);
    let reply = file.0.call(IMPORT, &params);
    match reply.error {
        Some(e) => Err(e.message),
        None => Ok(file.results().into_iter().map(|(_, r)| r).collect()),
    }
}

/// How far a value lies from its limits says nothing about them. The results of a kind decide together.
#[test]
fn a_bad_part_keeps_its_limits() {
    let sizes = "9.95,10.05";
    let bad = judged("dmis-far", sizes, &["DIAM,16.0,OUTOL", "DIAM,10.01,INTOL"], "actuals", None).unwrap();
    assert_eq!(bad, ["16.0 mm 9.95 10.05 - NONCONFORMS", "10.01 mm 9.95 10.05 - CONFORMS"]);
    let all = judged("dmis-far-all", sizes, &["DIAM,16.0,OUTOL", "DIAM,3.0,OUTOL"], "actuals", None).unwrap();
    assert!(all.iter().all(|r| r.contains("9.95 10.05")), "{all:?}");
    let small = ["RAD,0.12,INTOL", "RAD,0.15,INTOL", "RAD,0.46,INTOL", "RAD,0.49,INTOL", "RAD,3,OUTOL"];
    let small = judged("dmis-radius", "0.1,0.5", &small, "actuals", None).unwrap();
    assert!(small.len() == 5 && small.iter().all(|r| r.contains("0.1 0.5")), "{small:?}");
    let press = ["DIAM,0.300,INTOL", "DIAM,0.10,OUTOL", "DIAM,0.0,OUTOL"];
    let press = judged("dmis-press-bad", "0.284,0.313", &press, "deviations", None).unwrap();
    assert!(press.len() == 3 && press.iter().all(|r| r.contains("0.284 0.313 0")), "{press:?}");
}

#[test]
fn results_that_fit_no_reading_are_refused() {
    let sizes = "9.95,10.05";
    for value in ["4.9", "0.01", "12"] {
        let row = format!("DIAM,{value},INTOL");
        let why = judged("dmis-no-fit", sizes, &["DIAM,10.0,INTOL", &row], "actuals", None).unwrap_err();
        for part in ["sizes_contradicted", &row, "line 12", "9.95 to 10.05", "not between them"] {
            assert!(why.contains(part), "{part}: {why}");
        }
    }
    // Each fits a reading, and they are not the same.
    let both = ["DIAM,10.0,INTOL", "DIAM,250.3,INTOL"];
    let why = judged("dmis-two", sizes, &both, "actuals", None).unwrap_err();
    assert!(why.contains("line 11") && why.contains("line 12") && why.contains("one meaning"), "{why}");
    let why = judged("dmis-two-dev", "0.284,0.313", &["DIAM,250.3,INTOL"], "deviations", None).unwrap_err();
    assert!(why.contains("sizes_contradicted"), "{why}");
}

#[test]
fn limits_that_no_result_explains_are_asked_for() {
    let far = ["DIAM,250.32,OUTOL"];
    let why = judged("dmis-ask", "0.284,0.313", &far, "actuals", None).unwrap_err();
    assert!(why.contains("limits_unclear") && why.contains("limits_are") && why.contains("0.284 to 0.313"), "{why}");
    let of = |said: &str| judged("dmis-said", "0.284,0.313", &far, "actuals", Some(said)).unwrap();
    assert_eq!(of("deviations"), ["250.32 mm - - - NONCONFORMS"]);
    assert_eq!(of("sizes"), ["250.32 mm 0.284 0.313 - NONCONFORMS"]);
    let near = ["DIAM,0.07,OUTOL"];
    let of = |said| judged("dmis-near", "9.95,10.05", &near, "deviations", said);
    assert!(of(None).unwrap_err().contains("limits_unclear"));
    assert_eq!(of(Some("sizes")).unwrap(), ["0.07 mm - - 0 NONCONFORMS"]);
    assert_eq!(of(Some("deviations")).unwrap(), ["0.07 mm 9.95 10.05 0 NONCONFORMS"]);
    // What the caller says is checked too.
    let why = judged("dmis-said-wrong", "9.95,10.05", &["DIAM,10,INTOL"], "actuals", Some("deviations")).unwrap_err();
    assert!(why.contains("sizes_contradicted"), "{why}");
    // Another kind of tolerance in the file shows it.
    let text = "UNITS/MM,ANGDEC\nT(A)=TOL/RAD,0.1,0.12\nTA(A)=TOL/RAD,50.11,INTOL\nT(D)=TOL/DIAM,0.284,0.313\n\
                TA(D)=TOL/DIAM,250.32,OUTOL\n";
    let file = File::new("dmis-other-kind", text.as_bytes());
    file.take(Some("actuals"));
    assert_eq!(file.results()[1].1, "250.32 mm - - - NONCONFORMS");
}

/// Text of a file, `sizes_are`, `limits_are`, and what has to come out.
type Case = (String, &'static str, Option<&'static str>, Result<&'static [&'static str], &'static str>);

/// Limits by label, results with their labels, what the caller says, and what comes out: the limits of each
/// result in the order of the labels, or a part of the refusal.
#[test]
fn kinds_of_tolerance_decide_for_themselves() {
    let of_size = "T(A)=TOL/DIAM,9.95,10.05\nTA(A)=TOL/DIAM,10.01,INTOL\n";
    let x = "T(B)=TOL/CORTOL,XAXIS,-0.1,0.1\nTA(B)=TOL/CORTOL,XAXIS,";
    let cases: Vec<Case> = vec![
        // A small part with wide limits is possible, and the caller can say so.
        (
            "T(A)=TOL/RAD,-0.4,0.4\nTA(A)=TOL/RAD,0.35,INTOL\n".into(),
            "actuals",
            None,
            Err("say limits_are: deviations"),
        ),
        ("T(A)=TOL/RAD,-0.4,0.4\nTA(A)=TOL/RAD,0.35,INTOL\n".into(), "actuals", Some("deviations"), Ok(&["- -"])),
        // Nominal 1 and 0.7 in tolerance.
        ("T(A)=TOL/WIDTH,0.5,1.5\nTA(A)=TOL/WIDTH,-0.3,INTOL\n".into(), "deviations", None, Ok(&["- -"])),
        ("T(A)=TOL/WIDTH,0.5,1.5\nTA(A)=TOL/WIDTH,-1.2,INTOL\n".into(), "deviations", None, Err("sizes_contradicted")),
        // A coordinate at 0 beside others that state the limits of the place itself.
        (
            format!("{x}0.02,INTOL\nT(C)=TOL/CORTOL,XAXIS,24.9,25.1\nTA(C)=TOL/CORTOL,XAXIS,0.03,INTOL\n"),
            "deviations",
            None,
            Ok(&["- -", "- -"]),
        ),
        // Sizes state their limits, coordinates the deviations, and a bad radius keeps its limits.
        (
            format!("{of_size}{x}25.03,INTOL\nT(C)=TOL/RAD,3.0,3.1\nTA(C)=TOL/RAD,8.0,OUTOL\n"),
            "actuals",
            None,
            Ok(&["9.95 10.05", "- -", "3.0 3.1"]),
        ),
        // The answer of the caller is for the kinds that it fits.
        (
            format!("{of_size}{x}25.03,INTOL\nT(C)=TOL/RAD,0.3,0.31\nTA(C)=TOL/RAD,80,OUTOL\n"),
            "actuals",
            Some("sizes"),
            Ok(&["9.95 10.05", "- -", "0.3 0.31"]),
        ),
        // Nominal 0.5 and measured 0.75, or a deviation of 0.25 that has to be 0.4 at least?
        ("T(A)=TOL/WIDTH,0.4,0.6\nTA(A)=TOL/WIDTH,0.25,OUTOL\n".into(), "deviations", None, Err("limits_unclear")),
        // The sizes show that this file states limits as they are, also around 0.
        (format!("{of_size}{x}0.03,INTOL\n"), "actuals", None, Ok(&["9.95 10.05", "-0.1 0.1"])),
        (
            "T(A)=TOL/DIAM,-0.05,0.05\nTA(A)=TOL/DIAM,12.01,INTOL\n".into(),
            "actuals",
            Some("sizes"),
            Err("limits_are is sizes"),
        ),
        // One result alone can contradict too.
        ("T(A)=TOL/DIAM,9.95,10.05\nTA(A)=TOL/DIAM,10.01,OUTOL\n".into(), "actuals", None, Err("is between them")),
        (format!("{x}0.15,INTOL\n"), "deviations", None, Err("not between them")),
        (format!("{x}0.05,OUTOL\n"), "deviations", None, Err("is between them")),
        ("T(A)=TOL/DIAM,0.284,0.313\nTA(A)=TOL/DIAM,0.300,OUTOL\n".into(), "deviations", None, Err("is between them")),
        // Measured sizes that are said to be deviations.
        ("T(A)=TOL/DIAM,9.9,10.1\nTA(A)=TOL/DIAM,10.0,INTOL\n".into(), "deviations", None, Err("sizes_are: actuals")),
        (
            "T(A)=TOL/DIAM,9.9,10.1\nTA(A)=TOL/DIAM,10.0,INTOL\n".into(),
            "deviations",
            Some("deviations"),
            Ok(&["9.9 10.1"]),
        ),
        ("T(A)=TOL/DIAM,-0.03,-0.01\nTA(A)=TOL/DIAM,0.2,OUTOL\n".into(), "actuals", None, Ok(&["- -"])),
        // A maximum alone has 0 as its lower limit.
        (
            "T(A)=TOL/RAD,0,0.5\nTA(A)=TOL/RAD,0.3,INTOL\nT(B)=TOL/RAD,2.8,3.2\nTA(B)=TOL/RAD,3.0,INTOL\n".into(),
            "actuals",
            None,
            Ok(&["0 0.5", "2.8 3.2"]),
        ),
        (
            "T(A)=TOL/RAD,0,0.5\nTA(A)=TOL/RAD,0.1,INTOL\nT(B)=TOL/RAD,2.8,3.2\nTA(B)=TOL/RAD,0.1,INTOL\n".into(),
            "deviations",
            None,
            Ok(&["- -", "- -"]),
        ),
        ("T(A)=TOL/DIAM,0,0.021\nTA(A)=TOL/DIAM,12.010,INTOL\n".into(), "actuals", None, Ok(&["- -"])),
        ("T(A)=TOL/DIAM,0,0.021\nTA(A)=TOL/DIAM,0.010,INTOL\n".into(), "deviations", None, Ok(&["0 0.021"])),
        // What the caller says of the radius takes nothing from the others.
        (
            "T(A)=TOL/RAD,-0.4,0.4\nTA(A)=TOL/RAD,0.35,INTOL\nT(B)=TOL/CORTOL,XAXIS,24.9,25.1\n\
             TA(B)=TOL/CORTOL,XAXIS,25.03,INTOL\nT(C)=TOL/DIAM,9.95,10.05\nTA(C)=TOL/DIAM,10.06,OUTOL\n"
                .into(),
            "actuals",
            Some("deviations"),
            Ok(&["- -", "24.9 25.1", "9.95 10.05"]),
        ),
        (
            "T(A)=TOL/DIAM,9.95,10.05\nTA(A)=TOL/DIAM,25.0,INTOL\nTA(A)=TOL/DIAM,16.0,OUTOL\n".into(),
            "actuals",
            None,
            Err("not between them"),
        ),
    ];
    for (n, (text, sizes, said, expected)) in cases.into_iter().enumerate() {
        let file = File::new(&format!("dmis-kinds-{n}"), format!("UNITS/MM,ANGDEC\n{text}").as_bytes());
        let said: Vec<_> = said.map(|l| ("limits_are", s(l))).into_iter().collect();
        let reply = file.0.call(IMPORT, &File::params(Some(sizes), &said));
        match (reply.error, expected) {
            (Some(e), Err(part)) => assert!(e.message.contains(part), "{text}{}", e.message),
            (None, Ok(limits)) => {
                let found = file.results();
                let found: Vec<_> =
                    found.iter().map(|(_, r)| r.split(' ').collect::<Vec<_>>()[2..4].join(" ")).collect();
                assert_eq!(found, limits, "{text}");
                assert!(!warnings(&reply.result.unwrap(), "limits_read_as").is_empty(), "{text}");
            }
            (e, expected) => panic!("{text}{e:?} {expected:?}"),
        }
    }
}
