//! Acceptance tests of `RPT.BALLOON.GAUGE` (AC-1..AC-5). Expected results come from the Python
//! oracle `fixtures/rpt/balloon/gauge_register/make_fixture.py`. The register of
//! `UNC.INST.LIB.REG` is not built, so the tests read the fixture's gauges through a stub.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, CValue};
use fid_gdt::dmt_flow::roster::Date;
use fid_registry::{Catalogue, QuantityCatalogue};
use fid_report::balloon::gauge::{
    command_defs, execute, max_decimals, GaugeError, GaugeRecordView, GaugeRegister, GaugeStatus, ModelLink,
    Resolution, CHECK_GAUGE,
};
use fid_report::bind::EvidenceClass;
use fid_report::fmt::GaugeId;
use fid_types::Digest;

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities here")))
    }
    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

fn fixture() -> CValue {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/rpt/balloon/gauge_register/gauge_register.json");
    parse(&std::fs::read(path).unwrap()).unwrap()
}

fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    match v {
        CValue::Obj(m) => m,
        other => panic!("not an object: {other:?}"),
    }
}

fn arr(v: &CValue) -> &[CValue] {
    match v {
        CValue::Arr(a) => a,
        other => panic!("not an array: {other:?}"),
    }
}

fn opt(v: &CValue) -> Option<&str> {
    match v {
        CValue::Null => None,
        CValue::Str(s) => Some(s),
        other => panic!("not a string: {other:?}"),
    }
}

fn st(v: &CValue) -> &str {
    opt(v).expect("a string")
}

/// The fixture's gauges: per ID the states, each in force from its date.
struct Gauges(BTreeMap<String, Vec<(Date, GaugeRecordView)>>);

impl Gauges {
    fn read(fx: &CValue) -> Gauges {
        let state = |s: &CValue| {
            let s = obj(s);
            let resolution = arr(&s["resolution"]);
            let view = GaugeRecordView {
                status: match st(&s["status"]) {
                    "active" => GaugeStatus::Active,
                    "retired" => GaugeStatus::Retired,
                    other => panic!("status {other}"),
                },
                resolution: Resolution::new(st(&resolution[0]), st(&resolution[1])).unwrap(),
                calibrated_on: None,
                calibration_due: opt(&s["calibration_due"]).map(|d| Date::parse(d).unwrap()),
                model: opt(&s["model"]).map(|m| ModelLink {
                    model_ref: Digest::parse(m).unwrap(),
                    accepted: opt(&s["accepted"]).map(|c| EvidenceClass::parse(c).unwrap()),
                }),
                entered_by: "human".into(),
                state: fid_types::Digest::from_bytes([7; 32]),
            };
            (Date::parse(st(&s["since"])).unwrap(), view)
        };
        Gauges(obj(&obj(fx)["gauges"]).iter().map(|(k, v)| (k.clone(), arr(v).iter().map(state).collect())).collect())
    }
}

impl GaugeRegister for Gauges {
    fn get(&self, id: &GaugeId, date: Date) -> Option<GaugeRecordView> {
        self.0.get(id.as_str())?.iter().rev().find(|(since, _)| *since <= date).map(|(_, v)| v.clone())
    }
}

/// AC-1 to AC-4 and more calls, through the JSON form. The call has no way to write: it takes
/// the register by shared reference and returns a value (AC-5).
#[test]
fn ac1_to_ac5_oracle_calls() {
    let fx = fixture();
    let gauges = Gauges::read(&fx);
    let units = Catalogue::geo_frame().unwrap();
    let def = command_defs().unwrap().remove(0);
    let params_schema = Compiled::compile(&def.params_schema).unwrap();
    let result_schema = Compiled::compile(&def.result_schema).unwrap();
    assert_eq!((def.id.as_str(), def.major), ("report.check_gauge", 1));
    assert_eq!(CHECK_GAUGE, "report.check_gauge@1");
    assert_eq!(def.side_effect, fid_registry::SideEffect::R0);
    assert!(def.effects.is_empty() && !def.human_only);

    let checks = arr(&obj(&fx)["checks"]);
    assert_eq!(checks.len(), 20);
    for c in checks {
        let c = obj(c);
        let call = &c["call"];
        assert!(params_schema.evaluate(call, &NoHooks).is_ok(), "{call:?}");
        match (execute(call, &gauges, &units), c.get("result"), c.get("error")) {
            (Ok(mut got), Some(want), None) => {
                assert!(result_schema.evaluate(&got, &NoHooks).is_ok(), "{got:?}");
                let CValue::Obj(all) = &mut got else { panic!("{got:?}") };
                // The oracle has the statuses; the date and the person come straight from the register.
                assert_eq!(all.remove("entered_by"), Some(CValue::Str("human".into())));
                assert!(all.remove("state").is_some());
                assert_eq!(all.remove("calibrated_on"), Some(CValue::Null));
                let until = all.remove("calibrated_until").unwrap();
                assert_eq!(until == CValue::Null, st(&all["calibration"]) == "no_due_date");
                assert_eq!(&got, want, "{call:?}");
            }
            (Err(got), None, Some(want)) => assert_eq!(got.code(), st(want), "{call:?}"),
            (got, ..) => panic!("{call:?}: {got:?}"),
        }
    }
}

/// The unit may be left out, and an ID may be as long as a [`GaugeId`].
#[test]
fn optional_unit_long_id_and_every_class() {
    let units = Catalogue::geo_frame().unwrap();
    let def = command_defs().unwrap().remove(0);
    let params_schema = Compiled::compile(&def.params_schema).unwrap();
    let result_schema = Compiled::compile(&def.result_schema).unwrap();
    for (class, name) in [(EvidenceClass::Uec2, "UEC-2"), (EvidenceClass::Uec3, "UEC-3")] {
        let id = "g".repeat(GaugeId::MAX_BYTES);
        let view = GaugeRecordView {
            status: GaugeStatus::Active,
            resolution: Resolution::new("0.01", "mm").unwrap(),
            calibrated_on: None,
            calibration_due: None,
            model: Some(ModelLink { model_ref: Digest::from_bytes([7; 32]), accepted: Some(class) }),
            entered_by: "human".into(),
            state: fid_types::Digest::from_bytes([7; 32]),
        };
        let gauges = Gauges([(id.clone(), vec![(Date::parse("2026-01-01").unwrap(), view)])].into());
        let call = parse(format!(r#"{{"date":"2026-01-01","gauge":"{id}"}}"#).as_bytes()).unwrap();
        assert!(params_schema.evaluate(&call, &NoHooks).is_ok());
        let got = execute(&call, &gauges, &units).unwrap();
        assert!(result_schema.evaluate(&got, &NoHooks).is_ok());
        assert_eq!(obj(&got)["max_decimals"], CValue::Null);
        assert_eq!(st(&obj(&obj(&got)["uncertainty"])["class"]), name);
    }
}

/// Every unit pair of both kinds for 27 resolutions.
#[test]
fn decimals_match_the_oracle_for_every_unit_pair() {
    let fx = fixture();
    let units = Catalogue::geo_frame().unwrap();
    let by_kind = obj(&obj(&fx)["units"]);
    // The oracle knows the same units as the catalogue.
    assert_eq!(units.kind_names(), by_kind.keys().collect::<Vec<_>>());
    for (kind, symbols) in by_kind {
        let have: Vec<&str> = units.kind(kind).unwrap().units.iter().map(|u| u.symbol.as_str()).collect();
        assert_eq!(have, arr(symbols).iter().map(st).collect::<Vec<_>>());
    }
    let mut pairs = 0;
    for row in arr(&obj(&fx)["decimals"]) {
        let (value, unit, want) = (st(&arr(row)[0]), st(&arr(row)[1]), st(&arr(row)[2]));
        let resolution = Resolution::new(value, unit).unwrap();
        let kind = by_kind.values().find(|s| arr(s).iter().any(|x| st(x) == unit)).unwrap();
        for (to, want) in arr(kind).iter().zip(want.chars()) {
            let got = max_decimals(&resolution, st(to), &units);
            match want.to_digit(10) {
                Some(d) => assert_eq!(got, Ok(u8::try_from(d).unwrap()), "{value} {unit} in {to:?}"),
                None => assert_eq!(got, Err(GaugeError::ResolutionTooFine), "{value} {unit} in {to:?}"),
            }
            pairs += 1;
        }
    }
    assert_eq!(pairs, 27 * (8 * 8 + 5 * 5));
}

#[test]
fn resolution_limits() {
    for ok in ["0.01", "1e-12", "999999999", "999999999e3", "1000", "0.5", "1e3"] {
        assert!(Resolution::new(ok, "mm").is_some(), "{ok}");
    }
    for bad in ["0", "-0.01", "1e-13", "1000000001", "1e4", "", "0,01", "1/64", "nan", "0.01 mm"] {
        assert!(Resolution::new(bad, "mm").is_none(), "{bad}");
    }
    // The extremes of what is accepted stay inside the arithmetic.
    let units = Catalogue::geo_frame().unwrap();
    for value in ["999999999e3", "999999999e-12", "1e-12"] {
        for kind in units.kind_names() {
            let symbols: Vec<&str> = units.kind(kind).unwrap().units.iter().map(|u| u.symbol.as_str()).collect();
            for from in &symbols {
                for to in &symbols {
                    let got = max_decimals(&Resolution::new(value, from).unwrap(), to, &units);
                    assert!(matches!(got, Ok(_) | Err(GaugeError::ResolutionTooFine)), "{value} {from} in {to}");
                }
            }
        }
    }
}

#[test]
fn bad_parameters_are_refused() {
    let fx = fixture();
    let gauges = Gauges::read(&fx);
    let units = Catalogue::geo_frame().unwrap();
    let schema = Compiled::compile(&command_defs().unwrap().remove(0).params_schema).unwrap();
    let long = format!(r#"{{"date":"2026-01-01","gauge":"{}"}}"#, "g".repeat(GaugeId::MAX_BYTES + 1));
    // The schema refuses a wrong form; the reader also refuses a date that is not in the calendar
    // and an ID with a space at an end.
    let form_only = [r#"{"date":"2026-02-29","gauge":"G-01"}"#, r#"{"date":"2026-01-01","gauge":" G-01"}"#];
    for bad in [
        long.as_str(),
        r#"[]"#,
        r#"{}"#,
        r#"{"gauge":"G-01"}"#,
        r#"{"date":"2026-01-01"}"#,
        r#"{"date":"2026-02-29","gauge":"G-01"}"#,
        r#"{"date":"2026-1-1","gauge":"G-01"}"#,
        r#"{"date":"+026-01-01","gauge":"G-01"}"#,
        r#"{"date":"2026-01-01","gauge":""}"#,
        r#"{"date":"2026-01-01","gauge":" G-01"}"#,
        r#"{"date":"2026-01-01","gauge":"G-01","unit":true}"#,
        r#"{"date":"2026-01-01","extra":"x","gauge":"G-01"}"#,
    ] {
        let e = execute(&parse(bad.as_bytes()).unwrap(), &gauges, &units).unwrap_err();
        assert_eq!(e.code(), "report.bad_params", "{bad}");
        let form = schema.evaluate(&parse(bad.as_bytes()).unwrap(), &NoHooks).is_ok();
        assert_eq!(form, form_only.contains(&bad), "{bad}");
    }
}
