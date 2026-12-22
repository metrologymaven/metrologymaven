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
    assert!(warnings(&answer, "limits_not_known")[0].starts_with("1 of 1"), "{answer:?}");
    let inside = File::new("dmis-inside", format!("{head}TA(D)=TOL/DIAM,0.04,OUTOL\n").as_bytes());
    assert!(inside.refused(Some("deviations")).contains("is between them"));
    let negative = File::new("dmis-negative", b"UNITS/MM,ANGDEC\nTA(D)=TOL/DIAM,-0.01,OUTOL\n");
    assert!(negative.refused(Some("actuals")).contains("larger than 0"));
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
    let away = "T(D)=TOL/DIAM,9.95,10.05\nTA(D)=TOL/DIAM,0.07,OUTOL\n";
    let (none, answer) = one("dmis-away", away, "deviations");
    assert_eq!(none, ["0.07 m - - 0 NONCONFORMS"]);
    assert_eq!(warnings(&answer, "limits_not_known").len(), 1);

    // The deviations of a large press fit are no limits of a size, although they are as far from 0.
    let press = "T(D)=TOL/DIAM,0.284,0.313\nTA(D)=TOL/DIAM,250.320,OUTOL\nTA(D)=TOL/DIAM,250.300,INTOL\n";
    let (none, answer) = one("dmis-press", press, "actuals");
    assert_eq!(none, ["250.300 m - - - CONFORMS", "250.320 m - - - NONCONFORMS"]);
    assert!(warnings(&answer, "limits_not_known")[0].starts_with("2 of 2"), "{answer:?}");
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
    let columns = [("part_id", "p"), ("characteristic_id", "c"), ("actual", "v"), ("unit", "u"), ("upper_limit", "up")];
    let columns: Vec<_> = columns.iter().chain(&[("nominal", "n")]).map(|(f, h)| field(f, h)).collect();
    let map = format!(
        r#"{{"schema":"colmap@1","id":"t.z","version":"1.0.0","layout":"long","dialect":{{"delimiter":"semicolon",
"decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8"}},"columns":[{}]}}"#,
        columns.join(",")
    );
    fs::write(lab.0.join("in/map.json"), map).unwrap();
    for (file, nominal) in [("a", "0"), ("b", "")] {
        let rows: String = (0..30).map(|i| format!("{file}{i};F;0.0{};mm;0.1;{nominal}\n", 10 + i)).collect();
        fs::write(lab.0.join(format!("in/{file}.csv")), format!("p;c;v;u;up;n\n{rows}")).unwrap();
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
