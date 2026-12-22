//! `UNC.INST.MPE.DERIVE` against `fixtures/unc/inst/mpe/`, an invented table and datasheet. The
//! command with its journal is in `commands.rs`, and on the bus in `crates/fid-compose`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_canon::{parse, CValue};
use fid_kci::kci::sha256_digest;
use fid_unc_inst::model::hex;
use fid_unc_inst::mpe::{derive, lint, MAX_NOTE};
use fid_unc_inst::{
    check_range, Derived, InstrumentModel, ModelKind, MpeError, MpeMap, ObservationContext, RangeVerdict, SiUnit,
};
use std::path::Path;

fn read(name: &str) -> String {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unc/inst/mpe");
    std::fs::read_to_string(dir.join(name)).unwrap()
}

fn map(name: &str) -> MpeMap {
    MpeMap::parse(read(name).as_bytes()).unwrap()
}

fn derived(set: &str) -> Derived {
    derive(&map(&format!("map_{set}.json")), read(&format!("datasheet_{set}.json")).as_bytes()).unwrap()
}

fn at<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    o.get(key).unwrap_or_else(|| panic!("no {key}"))
}

fn text<'a>(v: &'a CValue, key: &str) -> &'a str {
    let CValue::Str(s) = at(v, key) else { panic!("{key}") };
    s
}

fn items<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Arr(a) = at(v, key) else { panic!("{key}") };
    a
}

/// AC-1 without the command: two contributors, kind and evidence cap.
#[test]
fn ac1_the_example_gives_two_contributors() {
    let d = derived("example");
    assert_eq!((d.model.id().as_str(), d.model.kind()), ("im:example-device@1.0.0", ModelKind::SpecDerived));
    let names: Vec<_> = d.model.params().iter().map(|p| (p.name.as_str(), p.dist.is_some())).collect();
    let want = [
        ("err_ex_l", true),
        ("err_ex_p", true),
        ("mpe_ex_l_a", false),
        ("mpe_ex_l_divisor", false),
        ("mpe_ex_p_a", false),
    ];
    assert_eq!(names, want);
    assert_eq!(d.model.param("mpe_ex_l_divisor").unwrap().value, 333_000.0);
    assert!(!d.draft);

    // REQ-001, -002: the record lists every term with what the table and the datasheet say.
    let record = parse(&d.record).unwrap();
    assert_eq!(at(&record, "uec_max"), &CValue::Num(1.0));
    assert_eq!(text(&record, "map_id"), "mpe-map/example@1.0.0");
    let digest = |v: CValue| sha256_digest(&fid_canon::to_canonical_bytes(&v).unwrap()).to_string();
    assert_eq!(text(&record, "map_digest"), digest(parse(read("map_example.json").as_bytes()).unwrap()));
    assert_eq!(text(&record, "values_digest"), digest(parse(read("datasheet_example.json").as_bytes()).unwrap()));
    assert_eq!(text(&record, "model_digest"), d.model.digest().as_str());
    assert_eq!(d.record_digest, sha256_digest(&d.record));
    let terms = items(&record, "terms");
    let told: Vec<_> =
        terms.iter().map(|t| [text(t, "symbol"), text(t, "clause"), text(t, "contributor_id")]).collect();
    assert_eq!(told, [["EX_L", "4.1", "uc:example-length@1.0.0"], ["EX_P", "4.2", "uc:example-probing@1.0.0"]]);
    let mpe = &items(&terms[0], "mpe")[0];
    assert_eq!([text(mpe, "a"), text(mpe, "divisor"), text(mpe, "unit")], [&hex(1.5e-6), &hex(333_000.0), "m"]);
    assert_eq!(text(at(&terms[1], "distribution"), "kind"), "rectangular");
}

/// AC-1 and REQ-006: the standard uncertainty against 60-digit references, within 1 ulp.
#[test]
fn ac1_the_standard_uncertainty_is_right_to_one_ulp() {
    let expected = parse(read("expected.json").as_bytes()).unwrap();
    let cases = items(&expected, "standard_uncertainty");
    assert_eq!(cases.len(), 14);
    let mut exact = 0;
    for c in cases {
        let d = derived(text(c, "set"));
        let term = d.terms.iter().find(|t| t.term.symbol == text(c, "symbol")).unwrap();
        let u = term.standard_uncertainty(text(c, "length_m").parse().unwrap()).unwrap();
        let want = u64::from_str_radix(&text(c, "u_hex")[2..], 16).unwrap();
        let off = u.to_bits().abs_diff(want);
        assert!(off <= 1, "{c:?}: {u:e} is {off} ulp away");
        exact += u32::from(off == 0);
    }
    // Two doubles leave little to round.
    assert!(exact >= 10, "{exact}");
}

#[test]
fn no_value_is_given_beyond_the_length_of_the_term() {
    let d = derived("wide");
    let term = |s: &str| d.terms.iter().find(|t| t.term.symbol == s).unwrap();
    // The table allows EX_M up to 10 m and the datasheet ends at 1.5 m.
    assert!(term("EX_M").standard_uncertainty(1.5).is_some());
    for l in [1.500_000_1, -0.001, f64::NAN, f64::INFINITY] {
        assert_eq!(term("EX_M").standard_uncertainty(l), None, "{l}");
    }
    let verdict = |l: f64| {
        let ctx = ObservationContext::new().with("length", l, SiUnit::Metre).unwrap();
        check_range(&d.model, &ctx)
    };
    assert_eq!(verdict(1.5), RangeVerdict::InRange);
    assert_ne!(verdict(1.6), RangeVerdict::InRange);
    let names: Vec<_> = d.model.params().iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["err_ex_a", "err_ex_m", "mpe_ex_a_a", "mpe_ex_m_1_a", "mpe_ex_m_1_divisor", "mpe_ex_m_2_a"]);
    assert_eq!(d.model.param("mpe_ex_a_a").unwrap().unit, SiUnit::Radian);
}

#[test]
fn ac2_a_missing_term_is_named() {
    let e = derive(&map("map_example.json"), read("datasheet_missing.json").as_bytes()).unwrap_err();
    assert_eq!(e, MpeError::TermMissing { symbol: "EX_P".into() });
}

#[test]
fn ac3_a_draft_is_told_apart() {
    let table = map("map_draft.json");
    assert!(!table.reviewed);
    assert!(derive(&table, read("datasheet_example.json").as_bytes()).unwrap().draft);
}

#[test]
fn ac4_the_lint_finds_prose() {
    assert_eq!(lint(read("map_example.json").as_bytes()), []);
    assert_eq!(lint(read("map_wide.json").as_bytes()), []);
    let want = [
        MpeError::TextTooLong { field: "/terms/0/note".into() },
        MpeError::TextNotAllowed { field: "/terms/1/symbol".into() },
    ];
    assert_eq!(lint(read("map_prose.json").as_bytes()), want);
    let long = |n: usize| read("map_example.json").replace("An invented length term.", &"x".repeat(n));
    let rest = " It stands for no term of a real standard.".len();
    assert_eq!(lint(long(MAX_NOTE - rest).as_bytes()), []);
    assert_eq!(lint(long(MAX_NOTE - rest + 1).as_bytes()).len(), 1);
}

/// One change of the example each, with the refusal it has to give.
#[test]
fn a_table_that_is_not_one_is_refused() {
    let good = read("map_example.json");
    for (from, to, code, field) in [
        ("\"EXAMPLE_1\"", "\"A sentence about it\"", "text_not_allowed", "/standard/designator"),
        ("\"4.1\"", "\"see 4.1 (b)\"", "text_not_allowed", "/terms/0/clause"),
        ("\"4.1\"", "\"\"", "text_not_allowed", "/terms/0/clause"),
        ("\"EX_L\"", "\"EX_LLLLLLLLLLLLLLLLLLLLLLL\"", "text_not_allowed", "/terms/0/symbol"),
        ("\"clause\": \"4.1\"", "\"clause\": \"4.1\", \"why it is so\": 1", "text_not_allowed", "/terms/0/*"),
        ("\"clause\": \"4.1\"", "\"clause\": \"4.1\", \"extra\": 1", "schema_invalid", "/terms/0/extra"),
        ("\"EX_P\"", "\"ex.l\"", "schema_invalid", "/terms/1/symbol"),
        ("uc:example-length@1.0.0", "a contributor", "schema_invalid", "/terms/0/contributor_id"),
        ("mpe-map/example@1.0.0", "mpe-map/example", "schema_invalid", "/map_id"),
        ("mpe-map/v1", "mpe-map/v2", "schema_invalid", "/schema"),
        ("\"length_unit\": \"mm\"", "\"length_unit\": \"mrad\"", "schema_invalid", "/terms/0/formula/length_unit"),
        ("\"kind\": \"rectangular\"", "\"kind\": \"triangular\"", "schema_invalid", "/terms/0/distribution/kind"),
        (
            "\"kind\": \"rectangular\"",
            "\"kind\": \"normal_k\", \"k\": \"0.5\"",
            "schema_invalid",
            "/terms/0/distribution/k",
        ),
        ("example_reviewer", "example_author", "schema_invalid", "/review/reviewers"),
        ("\"reviewed\"", "\"approved\"", "schema_invalid", "/review/status"),
    ] {
        assert!(good.contains(from), "{from}");
        let e = MpeMap::parse(good.replacen(from, to, 1).as_bytes()).unwrap_err();
        assert_eq!(e.code(), code, "{to}: {e}");
        assert!(e.to_string().ends_with(&format!("{field:?}")), "{to}: {e}");
    }
    for bytes in ["", "[]", "{}", "null"] {
        assert_eq!(MpeMap::parse(bytes.as_bytes()).unwrap_err().code(), "schema_invalid");
    }
}

#[test]
fn values_that_do_not_fit_the_table_are_refused() {
    let good = read("datasheet_example.json");
    for (from, to, code) in [
        ("\"unit\": \"um\"", "\"unit\": \"urad\"", "unit_mismatch"),
        ("\"length_unit\": \"mm\"", "\"length_unit\": \"mK\"", "unit_mismatch"),
        ("\"length_unit\": \"mm\"", "\"length_unit\": \"inch\"", "schema_invalid"),
        ("\"divisor\": \"333\"", "\"divisor\": \"0\"", "schema_invalid"),
        ("\"1.5\"", "\"-1.5\"", "schema_invalid"),
        ("\"1.5\"", "1.5", "schema_invalid"),
        ("\"EX_P\"", "\"EX_Q\"", "term_missing"),
        ("\"EX_P\": {", "\"EX_Q\": {\"a\": \"1\", \"unit\": \"um\"}, \"EX_P\": {", "schema_invalid"),
        ("\"cmm\"", "\"A CMM\"", "schema_invalid"),
        ("im:example-device@1.0.0", "example-device", "schema_invalid"),
        ("Invented datasheet of an invented device, for tests", "", "missing_source"),
    ] {
        assert!(good.contains(from), "{from}");
        let e = derive(&map("map_example.json"), good.replacen(from, to, 1).as_bytes()).unwrap_err();
        assert_eq!(e.code(), code, "{to}: {e}");
    }
}

/// The model is an ordinary one: it reads back from its own bytes, and a respelled datasheet gives
/// the same numbers.
#[test]
fn the_model_is_an_instrument_model() {
    let d = derived("example");
    assert_eq!(InstrumentModel::parse(d.model.canonical_json()).unwrap(), d.model);
    let other = read("datasheet_example.json").replace("\"1.5\"", "\"1500\"").replacen(
        "\"unit\": \"um\"",
        "\"unit\": \"nm\"",
        1,
    );
    let other = other.replace("\"333\"", "\"0.333\"");
    let e = derive(&map("map_example.json"), other.as_bytes()).unwrap();
    // 0.333 mm for each nm is the same slope as 333 mm for each um.
    assert_eq!(e.model.digest(), d.model.digest());
    assert_ne!(e.record_digest, d.record_digest);
}
