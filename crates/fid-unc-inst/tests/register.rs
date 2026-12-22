//! The instrument and gauge register (`UNC.INST.LIB.REG`).
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_canon::CValue;
use fid_registry::catalogue::Catalogue;
use fid_types::Digest;
use fid_unc_inst::register::*;
use std::collections::BTreeMap;

struct Bench {
    register: InstrumentRegister,
    units: Catalogue,
    journal: Vec<(&'static str, CValue)>,
    by: (&'static str, &'static str),
}

fn json(text: &str) -> CValue {
    fid_canon::parse(text.as_bytes()).unwrap()
}

impl Bench {
    fn new() -> Bench {
        let units = Catalogue::geo_frame().unwrap();
        Bench { register: InstrumentRegister::default(), units, journal: Vec::new(), by: ("human", "ada") }
    }
    fn run(&mut self, command: &'static str, params: &str) -> Result<CValue, RegisterError> {
        let model = Digest::from_bytes([7; 32]);
        let models = |name: &str| (name == "im:acme.arm@1.0.0").then_some(model);
        let env = RegisterEnv { units: &self.units, models: &models, by: self.by };
        let (result, event) = self.register.execute(command, &json(params), &env)?;
        self.journal.extend(event.map(|e| (command, e)));
        Ok(result)
    }
    fn calibration(&self, id: &str, date: &str) -> CalibrationStatus {
        self.register.at(id, date).unwrap().calibration(date)
    }
}

const CAL: &str = r#"{"id":"CAL-001","kind":"hand_gauge","name":"Caliper 3","serial":"S-77","resolution":"0.01mm",
"range":"0mm:150mm","cal_due":"2027-03-01","certificate":"DK-1"}"#;

fn field<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    o.get(key).unwrap_or_else(|| panic!("no {key} in {v:?}"))
}

fn rows<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Arr(a) = field(v, key) else { panic!("{v:?}") };
    a
}

/// AC-1 to AC-4 and AC-6, AC-7.
#[test]
fn an_entry_is_judged_by_the_state_of_the_day() {
    use CalibrationStatus::{Ok, Overdue, Unknown};
    let mut b = Bench::new();
    b.run(ADD_INSTRUMENT, CAL).unwrap();
    assert_eq!(b.register.at("CAL-001", "2026-12-22").unwrap().resolution(), Some(("0.01", "mm")));
    assert_eq!(b.register.at("CAL-001", "2026-12-22").unwrap().profile(), None);
    assert_eq!((b.calibration("CAL-001", "2027-03-01"), b.calibration("CAL-001", "2027-03-02")), (Ok, Overdue));
    b.run(UPDATE_INSTRUMENT, r#"{"id":"CAL-001","cal_due":"2028-03-01","effective":"2027-03-05"}"#).unwrap();
    assert_eq!((b.calibration("CAL-001", "2027-03-02"), b.calibration("CAL-001", "2027-03-06")), (Overdue, Ok));

    let arm = r#"{"id":"ARM-01","kind":"arm","resolution":"0.001mm","instrument_model":"im:acme.arm@1.0.0"}"#;
    b.run(ADD_INSTRUMENT, arm).unwrap();
    assert_eq!(b.register.at("ARM-01", "2026-01-01").unwrap().profile(), Some(Digest::from_bytes([7; 32])));
    assert_eq!(b.calibration("ARM-01", "2026-01-01"), Unknown);

    let retire = r#"{"id":"CAL-001","effective":"2027-06-01","reason":"dropped"}"#;
    b.run(RETIRE_INSTRUMENT, retire).unwrap();
    let ids = |b: &mut Bench, params: &str| -> Vec<CValue> {
        rows(&b.run(LIST_INSTRUMENT, params).unwrap(), "instruments").iter().map(|r| field(r, "id").clone()).collect()
    };
    let name = |s: &str| CValue::Str(s.into());
    assert_eq!(ids(&mut b, r#"{"on_date":"2027-06-01","status":"active"}"#), [name("ARM-01")]);
    assert_eq!(ids(&mut b, r#"{"on_date":"2027-05-31","status":"active"}"#), [name("ARM-01"), name("CAL-001")]);
    assert_eq!(ids(&mut b, r#"{"on_date":"2027-06-01","kind":"hand_gauge"}"#), [name("CAL-001")]);
    assert_eq!(rows(&b.run(SHOW_INSTRUMENT, r#"{"id":"CAL-001"}"#).unwrap(), "history").len(), 3);
    assert_eq!(
        b.run(UPDATE_INSTRUMENT, r#"{"id":"CAL-001","cal_due":"2030-01-01","effective":"2028-01-01"}"#)
            .unwrap_err()
            .code(),
        "entry_retired"
    );

    let mut again = InstrumentRegister::default();
    for (command, event) in &b.journal {
        again.restore(command, event).unwrap();
    }
    assert_eq!(again, b.register);
    // A changed event is not taken over.
    let (command, event) = &b.journal[0];
    let bytes = String::from_utf8(fid_canon::to_canonical_bytes(event).unwrap()).unwrap();
    for (from, to) in [("2027-03-01", "2029-03-01"), ("0001-01-01", "2026-01-01"), ("human", "agent"), ("CAL-001", "C")]
    {
        let forged = json(&bytes.replace(from, to));
        assert_eq!(InstrumentRegister::default().restore(command, &forged).unwrap_err().code(), "store_invalid");
    }
}

/// A new calibration never keeps the due date or the certificate of the old one.
#[test]
fn a_new_calibration_replaces_the_old_one() {
    let mut b = Bench::new();
    b.run(ADD_INSTRUMENT, CAL).unwrap();
    b.run(UPDATE_INSTRUMENT, r#"{"id":"CAL-001","calibrated_on":"2026-12-20"}"#).unwrap();
    assert_eq!(b.calibration("CAL-001", "2026-12-20"), CalibrationStatus::Unknown);
    let shown = b.run(SHOW_INSTRUMENT, r#"{"id":"CAL-001"}"#).unwrap();
    let CValue::Obj(last) = rows(&shown, "history").last().unwrap() else { panic!() };
    assert!(!last.contains_key("certificate") && last.contains_key("serial"));
    let early = r#"{"id":"CAL-001","cal_due":"2030-01-01","effective":"2026-12-01"}"#;
    assert_eq!(b.run(UPDATE_INSTRUMENT, early).unwrap_err().code(), "effective_too_early");
    // Before its first calibration, a new gauge is not known.
    let new =
        r#"{"id":"N","kind":"indicator","resolution":"0.001mm","calibrated_on":"2026-05-01","cal_due":"2027-05-01"}"#;
    b.run(ADD_INSTRUMENT, new).unwrap();
    assert!(b.register.at("N", "2026-04-30").is_none() && b.register.at("N", "2026-05-01").is_some());
    let all = b.run(LIST_INSTRUMENT, r#"{"on_date":"2026-04-30","kind":"indicator"}"#).unwrap();
    assert_eq!(field(&rows(&all, "instruments")[0], "known"), &CValue::Bool(false));
    assert_eq!(field(&rows(&all, "instruments")[0], "calibration"), &CValue::Str("unknown".into()));
}

fn digests(b: &mut Bench, id: &str) -> Vec<String> {
    let shown = b.run(SHOW_INSTRUMENT, &format!(r#"{{"id":"{id}"}}"#)).unwrap();
    let text = |r: &CValue| if let CValue::Str(d) = field(r, "digest") { d.clone() } else { panic!("{r:?}") };
    rows(&shown, "history").iter().map(text).collect()
}

/// A correction states the whole entry anew, so that nothing of the mistake stays. The mistake is still to be
/// seen, and was never in force.
#[test]
fn a_mistake_can_be_corrected() {
    let mut b = Bench::new();
    let typed = r#"{"id":"G3","kind":"other","resolution":"1mm","calibrated_on":"2062-06-01","cal_due":"2063-06-01"}"#;
    b.run(ADD_INSTRUMENT, typed).unwrap();
    let update = |more: &str| format!(r#"{{"id":"G3",{more}}}"#);
    let right = r#""calibrated_on":"2026-06-01","cal_due":"2027-06-01""#;
    let whole = r#""kind":"other","resolution":"1mm""#;
    assert_eq!(b.run(UPDATE_INSTRUMENT, &update(right)).unwrap_err().code(), "effective_too_early");
    let wrong = digests(&mut b, "G3").remove(0);
    let corrects = |d: &str| format!(r#""corrects":"{d}""#);
    let part = update(&format!("{right},{}", corrects(&wrong)));
    assert_eq!(b.run(UPDATE_INSTRUMENT, &part).unwrap_err().code(), "bad_params");
    let begin = r#""effective":"2026-06-01""#;
    let right = format!("{right},{begin}");
    b.run(UPDATE_INSTRUMENT, &update(&format!("{whole},{right},{}", corrects(&wrong)))).unwrap();
    assert_eq!(b.calibration("G3", "2026-07-01"), CalibrationStatus::Ok);
    assert_eq!(b.calibration("G3", "2062-06-01"), CalibrationStatus::Overdue);
    let shown = b.run(SHOW_INSTRUMENT, r#"{"id":"G3"}"#).unwrap();
    let marks: Vec<_> = rows(&shown, "history").iter().map(|r| field(r, "corrected").clone()).collect();
    assert_eq!(marks, [CValue::Bool(true), CValue::Bool(false)]);
    // The same mistake cannot be corrected twice, and a correction has to change something.
    let now = digests(&mut b, "G3").remove(1);
    for d in [&wrong, &now] {
        let same = update(&format!("{whole},{right},{}", corrects(d)));
        assert_eq!(b.run(UPDATE_INSTRUMENT, &same).unwrap_err().code(), "bad_params");
    }
    // A calibration of another gauge is taken back.
    b.run(UPDATE_INSTRUMENT, &update(r#""calibrated_on":"2026-09-01","cal_due":"2028-01-01","certificate":"K-77""#))
        .unwrap();
    let foreign = digests(&mut b, "G3").remove(2);
    b.run(
        UPDATE_INSTRUMENT,
        &update(&format!("{whole},{},{}", right.replace(begin, r#""effective":"2026-09-01""#), corrects(&foreign))),
    )
    .unwrap();
    assert_eq!(b.calibration("G3", "2027-07-01"), CalibrationStatus::Overdue);
    // Also a retirement.
    b.run(RETIRE_INSTRUMENT, r#"{"id":"G3","effective":"2026-10-01","reason":"wrong gauge"}"#).unwrap();
    let retired = digests(&mut b, "G3").pop().unwrap();
    let early = update(&format!("{whole},{right},{}", corrects(&retired)));
    assert_eq!(b.run(UPDATE_INSTRUMENT, &early).unwrap_err().code(), "effective_too_early");
    b.run(UPDATE_INSTRUMENT, &update(&format!("{whole},\"effective\":\"2026-10-01\",{}", corrects(&retired)))).unwrap();
    assert!(!b.register.at("G3", "2026-11-01").unwrap().is_retired());
    let mut again = InstrumentRegister::default();
    for (command, event) in &b.journal {
        again.restore(command, event).unwrap();
    }
    assert_eq!(again, b.register);
}

/// A mistake with a later state behind it: the correction takes its place, and names what came later.
#[test]
fn an_old_mistake_can_be_corrected() {
    let mut b = Bench::new();
    let typed = r#"{"id":"O1","kind":"other","resolution":"1mm","calibrated_on":"2016-03-01","cal_due":"2027-03-01"}"#;
    b.run(ADD_INSTRUMENT, typed).unwrap();
    b.run(UPDATE_INSTRUMENT, r#"{"id":"O1","name":"Gauge","effective":"2026-06-01"}"#).unwrap();
    let all = digests(&mut b, "O1");
    let right = |d: &str, on: &str, more: &str| {
        format!(
            r#"{{"id":"O1","kind":"other","resolution":"1mm","calibrated_on":"{on}","cal_due":"2027-03-01","corrects":"{d}"{more}}}"#
        )
    };
    // The day of the mistake is named, and never taken in silence.
    let why = b.run(UPDATE_INSTRUMENT, &right(&all[0], "2026-07-01", "")).unwrap_err();
    assert_eq!(why.code(), "effective_required");
    assert!(why.to_string().contains("counts from 2016-03-01"), "{why}");
    let late = right(&all[0], "2026-07-01", r#","effective":"2026-07-01""#);
    assert_eq!(b.run(UPDATE_INSTRUMENT, &late).unwrap_err().code(), "effective_too_late");
    let done = b.run(UPDATE_INSTRUMENT, &right(&all[0], "2026-03-01", r#","effective":"2026-03-01""#)).unwrap();
    assert_eq!(rows(&done, "later"), [CValue::Str(all[1].clone())]);
    assert!(b.register.at("O1", "2020-06-01").is_none());
    assert_eq!(b.calibration("O1", "2026-04-01"), CalibrationStatus::Ok);
    b.run(UPDATE_INSTRUMENT, &right(&all[1], "2026-03-01", r#","name":"Gauge","effective":"2026-06-01""#)).unwrap();
    assert_eq!(b.register.at("O1", "2026-06-01").unwrap().calibrated_on(), Some("2026-03-01"));
    // A new calibration cannot hide the one before it.
    let hide = r#"{"id":"O1","calibrated_on":"2026-12-10","cal_due":"2027-12-10","effective":"2026-07-01"}"#;
    assert_eq!(b.run(UPDATE_INSTRUMENT, hide).unwrap_err().code(), "bad_params");
}

/// A correction of the state of 1 June does not push away that of 1 March.
#[test]
fn a_correction_leaves_the_state_before_in_force() {
    let mut b = Bench::new();
    let first =
        r#"{"id":"C1","kind":"other","resolution":"0.01mm","calibrated_on":"2026-03-01","cal_due":"2027-03-01"}"#;
    b.run(ADD_INSTRUMENT, first).unwrap();
    b.run(UPDATE_INSTRUMENT, r#"{"id":"C1","resolution":"0.1mm","effective":"2026-06-01"}"#).unwrap();
    let wrong = digests(&mut b, "C1").pop().unwrap();
    let right = |more: &str| {
        format!(
            r#"{{"id":"C1","kind":"other","resolution":"1mm","calibrated_on":"2026-03-01","cal_due":"2027-03-01","corrects":"{wrong}"{more}}}"#
        )
    };
    assert_eq!(b.run(UPDATE_INSTRUMENT, &right("")).unwrap_err().code(), "effective_required");
    b.run(UPDATE_INSTRUMENT, &right(r#","effective":"2026-06-01""#)).unwrap();
    let resolution = |b: &Bench, on: &str| b.register.at("C1", on).unwrap().resolution().unwrap().0.to_owned();
    assert_eq!((resolution(&b, "2026-04-15"), resolution(&b, "2026-06-15")), ("0.01".into(), "1".into()));
}

/// No gauge is calibrated before its calibration.
#[test]
fn a_calibration_covers_nothing_before_its_date() {
    let mut b = Bench::new();
    let early = r#"{"id":"G1","kind":"other","resolution":"1mm","calibrated_on":"2026-06-01","cal_due":"2027-06-01",
"effective":"2026-01-01"}"#;
    b.run(ADD_INSTRUMENT, early).unwrap();
    assert_eq!(b.calibration("G1", "2026-05-31"), CalibrationStatus::NotYet);
    assert_eq!(b.calibration("G1", "2026-06-01"), CalibrationStatus::Ok);
}

#[test]
fn every_state_says_who_entered_it() {
    let mut b = Bench::new();
    b.run(ADD_INSTRUMENT, CAL).unwrap();
    b.by = ("agent", "helper");
    b.run(UPDATE_INSTRUMENT, r#"{"id":"CAL-001","cal_due":"2030-03-01","effective":"2027-01-01"}"#).unwrap();
    assert_eq!(b.register.at("CAL-001", "2026-12-31").unwrap().by(), ("human", "ada"));
    assert_eq!(b.register.at("CAL-001", "2027-01-01").unwrap().by(), ("agent", "helper"));
    let shown = b.run(LIST_INSTRUMENT, r#"{"on_date":"2027-01-01"}"#).unwrap();
    let by = field(field(&rows(&shown, "instruments")[0], "state"), "entered_by");
    assert_eq!(field(by, "kind"), &CValue::Str("agent".into()));
}

/// AC-5, and other input that must change nothing.
#[test]
fn bad_entries_change_nothing() {
    let mut b = Bench::new();
    b.run(ADD_INSTRUMENT, CAL).unwrap();
    let before = b.register.clone();
    let add = |more: &str| format!(r#"{{"id":"X","kind":"other",{more}}}"#);
    let long = format!(r#""resolution":"1mm","name":"{}""#, "n".repeat(4097));
    for (params, code) in [
        (CAL.to_owned(), "entry_exists"),
        (CAL.replace("CAL-001", "cal-001"), "entry_exists"),
        (add(r#""resolution":"0mm""#), "invalid_resolution"),
        (add(r#""resolution":"-1mm""#), "invalid_resolution"),
        (add(r#""resolution":"1""#), "invalid_resolution"),
        (add(r#""resolution":"1furlong""#), "invalid_resolution"),
        (add(r#""resolution":"100000mm""#), "invalid_resolution"),
        (add(r#""resolution":"9999999999mm""#), "invalid_resolution"),
        (add(r#""resolution":"1mm","range":"10mm:5mm""#), "invalid_range"),
        (add(r#""resolution":"1mm","range":"1in:25.4mm""#), "invalid_range"),
        (add(r#""resolution":"1mm","range":"0deg:5deg""#), "invalid_range"),
        (add(r#""resolution":"1mm","range":"5mm""#), "invalid_range"),
        (add(r#""resolution":"1mm","instrument_model":"im:none@1.0.0""#), "profile_not_found"),
        (add(&long), "text_too_long"),
        (add(r#""resolution":"1mm","cal_due":"2027-02-29""#), "bad_params"),
        (add(r#""resolution":"1mm","calibrated_on":"2027-02-02","cal_due":"2027-02-01""#), "bad_params"),
        (add(r#""resolution":"1mm","certificate_digest":"abc""#), "bad_params"),
        (add(r#""resolution":"1mm","status":"retired""#), "bad_params"),
        (r#"{"id":" X","kind":"other","resolution":"1mm"}"#.to_owned(), "bad_params"),
        (r#"{"id":"X\u202e","kind":"other","resolution":"1mm"}"#.to_owned(), "bad_params"),
    ] {
        assert_eq!(b.run(ADD_INSTRUMENT, &params).unwrap_err().code(), code, "{params}");
    }
    for (command, params, code) in [
        (UPDATE_INSTRUMENT, r#"{"id":"NO","cal_due":"2030-01-01","effective":"2029-01-01"}"#, "entry_not_found"),
        (UPDATE_INSTRUMENT, r#"{"id":"CAL-001","cal_due":"2030-01-01"}"#, "bad_params"),
        (UPDATE_INSTRUMENT, r#"{"id":"CAL-001","effective":"2029-01-01"}"#, "bad_params"),
        (RETIRE_INSTRUMENT, r#"{"id":"CAL-001","effective":"2029-01-01","reason":" "}"#, "bad_params"),
        (SHOW_INSTRUMENT, r#"{"id":"NO"}"#, "entry_not_found"),
        (LIST_INSTRUMENT, r#"{"on_date":"today"}"#, "bad_params"),
    ] {
        assert_eq!(b.run(command, params).unwrap_err().code(), code, "{params}");
    }
    assert_eq!((&b.register, b.journal.len()), (&before, 1));
    // The signs and units of a range are compared as quantities.
    b.run(ADD_INSTRUMENT, &add(r#""resolution":"0.001in","range":"-1in:2mm""#)).unwrap();
}

#[test]
fn the_definitions_are_six_and_match_their_commands() {
    let ids: BTreeMap<_, _> =
        command_defs().unwrap().into_iter().map(|d| (format!("{}@{}", d.id, d.major), d.effects.len())).collect();
    let all = [
        (ADD_INSTRUMENT, 1),
        (IMPORT_INSTRUMENT, 2),
        (LIST_INSTRUMENT, 0),
        (RETIRE_INSTRUMENT, 1),
        (SHOW_INSTRUMENT, 0),
        (UPDATE_INSTRUMENT, 1),
    ];
    assert_eq!(ids, all.map(|(id, n)| (id.to_owned(), n)).into());
}
