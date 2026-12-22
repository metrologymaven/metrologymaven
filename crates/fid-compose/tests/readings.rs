//! Hand gauges: their register and its check, and what the program says about readings.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/lab.rs"]
mod lab;

use common::*;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use lab::*;

const CHAR: &str = "0190a1b2-c3d4-7e5f-8a6b-1c2d3e4f5a6b";

fn writes() -> [(&'static str, Vec<(&'static str, CValue)>); 3] {
    let typed = [("char", s(CHAR)), ("run", s("run-1")), ("gauge", s("G-1"))];
    let with = |more: &[(&'static str, CValue)]| [&typed, more].concat();
    [
        ("report.enter_reading@1", with(&[("value", s("12.009 mm"))])),
        ("report.enter_series_reading@1", with(&[("values", CValue::Arr(vec![s("S1=12.009 mm")]))])),
        ("report.void_reading@1", vec![("reading", s(CHAR)), ("reason", s("typing error"))]),
    ]
}

/// The way of a script or an agent ends at the bus, and nothing is written.
/// D-072: nobody is refused because of who asks. What is missing is said to everybody.
#[test]
fn a_script_is_told_the_same_as_a_person() {
    let lab = Lab::new("readings-script");
    for (command, params) in writes() {
        let why = lab.refused(command, &params);
        assert!(why.contains("needs the drawing standard of its plan"), "{command}: {why}");
    }
    assert_eq!(lab.entries(), 0);
}

/// A person is told what it waits for.
#[test]
fn a_person_is_told_why_no_reading_can_be_entered() {
    let base = temp_dir("readings-person");
    new_project(&base);
    let mut h = host(confirming_host(), PortKind::Cli, roots("work", "export", &base));
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let before = journal_headers(&base.join("p")).len();
    for (command, params) in writes() {
        let reply = send(&mut t, command, obj(&params));
        let why = reply.error.unwrap_or_else(|| panic!("{command} was not refused")).message;
        assert!(why.contains("needs the drawing standard of its plan"), "{command}: {why}");
    }
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    let reply = send(&mut t, "unc.add_instrument@1", obj(&caliper()));
    assert!(reply.error.is_none(), "{reply:?}");
    let check = [("gauge", s("CAL-001")), ("date", s("2026-05-01"))];
    let check = send(&mut t, "report.check_gauge@1", obj(&check)).result.unwrap();
    assert_eq!(at(&check, &["entered_by"]), &s("human"));
    std::fs::remove_dir_all(base).unwrap();
}

/// The gauge of the tests, calibrated from March to March.
fn caliper() -> Vec<(&'static str, CValue)> {
    let fields = [
        ("id", "CAL-001"),
        ("kind", "hand_gauge"),
        ("name", "Caliper 3"),
        ("serial", "S-77"),
        ("resolution", "0.01mm"),
        ("range", "0mm:150mm"),
        ("calibrated_on", "2026-03-01"),
        ("cal_due", "2027-03-01"),
        ("certificate", "DK-1"),
    ];
    fields.map(|(k, v)| (k, s(v))).into()
}

/// A gauge is judged by the calibration of the day of the measurement, not of today or of the last one.
#[test]
fn a_gauge_is_checked_on_the_date_of_the_measurement() {
    let lab = Lab::new("gauges");
    let none = lab.ok("report.list_reading@1", &[("run", s("run-1"))]);
    assert!(list(&none, &["readings"]).is_empty());
    lab.refused("report.list_reading@1", &[]);
    lab.ok("unc.add_instrument@1", &caliper());
    let on = |date: &str| [("gauge", s("CAL-001")), ("date", s(date)), ("unit", s("mm"))];
    let check = |date: &str| {
        let all = lab.ok("report.check_gauge@1", &on(date));
        (text_at(&all, &["calibration"]).unwrap(), at(&all, &["calibrated_until"]).clone())
    };
    assert_eq!(check("2027-03-01"), ("current".into(), s("2027-03-01")));
    assert_eq!(check("2027-03-02"), ("overdue".into(), s("2027-03-01")));
    let new = [("id", s("CAL-001")), ("calibrated_on", s("2027-04-10")), ("cal_due", s("2028-04-10"))];
    lab.ok("unc.update_instrument@1", &new);
    assert_eq!(check("2027-04-09"), ("overdue".into(), s("2027-03-01")));
    assert_eq!(check("2027-04-10"), ("current".into(), s("2028-04-10")));
    for (gauge, date) in [("CAL-001", "2026-02-28"), ("G-1", "2026-12-22")] {
        let why = lab.refused("report.check_gauge@1", &[("gauge", s(gauge)), ("date", s(date))]);
        assert!(why.contains("report.gauge_unknown"), "{why}");
    }
    let old = [("id", s("OLD")), ("kind", s("other")), ("resolution", s("1mm")), ("effective", s("2026-01-01"))];
    let old = [&old[..], &[("calibrated_on", s("2026-06-01")), ("cal_due", s("2027-06-01"))]].concat();
    lab.ok("unc.add_instrument@1", &old);
    let early = lab.ok("report.check_gauge@1", &[("gauge", s("OLD")), ("date", s("2026-02-01"))]);
    assert_eq!((at(&early, &["calibration"]), at(&early, &["calibrated_on"])), (&s("not_yet"), &s("2026-06-01")));
    let all = lab.ok("report.check_gauge@1", &on("2027-05-01"));
    assert_eq!((at(&all, &["max_decimals"]), at(&all, &["entered_by"])), (&s("2"), &s("script")));
    assert_eq!(at(&all, &["uncertainty", "class"]), &s("UEC-0"));
    let gone = [("id", s("CAL-001")), ("effective", s("2027-06-01")), ("reason", s("dropped"))];
    lab.ok("unc.retire_instrument@1", &gone);
    assert_eq!(at(&lab.ok("report.check_gauge@1", &on("2027-06-01")), &["status"]), &s("retired"));
    assert_eq!(at(&lab.ok("report.check_gauge@1", &on("2027-05-31")), &["status"]), &s("active"));
    let known = lab.ok("unc.show_instrument@1", &[("id", s("CAL-001"))]);
    assert_eq!(list(&known, &["history"]).len(), 3);
    lab.ok("journal.undo@1", &[]);
    assert_eq!(at(&lab.ok("report.check_gauge@1", &on("2027-06-01")), &["status"]), &s("active"));
    let why = lab.refused("unc.add_instrument@1", &caliper());
    assert!(why.contains("entry_exists"), "{why}");
}

/// A list of gauges is taken over as a whole or not at all, and every entry shows its origin.
#[test]
fn gauges_are_taken_over_from_a_list_with_their_origin() {
    let lab = Lab::new("gauges-list");
    lab.ok("unc.add_instrument@1", &caliper());
    let take = |rows: &str| {
        let text = format!("id;kind;name;resolution;calibrated_on;cal_due;certificate\r\n{rows}");
        std::fs::write(lab.0.join("in/gauges.csv"), text).unwrap();
        let origin = ("origin", s("Gauge list of plant 2"));
        vec![("file", s("root:src/gauges.csv")), origin, ("taken_on", s("2026-12-20"))]
    };
    let m = "M-7;hand_gauge;\"Micrometer; 7\";0.001mm;2026-06-01;2027-06-01;K 9\r\n";
    for (bad, why) in [
        (format!("{m}X;hand_gauge;;0mm;;;\n"), "line 3: invalid_resolution"),
        (format!("{m}{m}"), "line 3: the list has this entry twice"),
        (format!("{m}X;hand_gauge\n"), "line 3: it has another number of columns"),
        (format!("{m}X;lamp;;1mm;;;\n"), "line 3: bad_params: kind"),
    ] {
        let said = lab.refused("unc.import_instrument@1", &take(&bad));
        assert!(said.contains(why), "{said}");
    }
    let entries = lab.entries();
    let list_of = |v: &CValue, key: &str| list(v, &[key]).to_vec();
    let done = lab
        .ok("unc.import_instrument@1", &take(&format!("{m}CAL-001;hand_gauge;Other;0.01mm;2026-03-01;2027-09-01;\n")));
    assert_eq!(lab.entries(), entries + 1);
    assert_eq!((list_of(&done, "added"), list_of(&done, "kept")), (vec![s("M-7")], vec![s("CAL-001")]));
    assert_eq!(list_of(&done, "differs"), [s("CAL-001")]);
    let same = lab.ok("unc.import_instrument@1", &take(m));
    assert_eq!((list_of(&same, "kept"), list_of(&same, "differs")), (vec![s("M-7")], vec![]));
    // Also a row about a gauge that is there already has to make sense.
    let said = lab.refused("unc.import_instrument@1", &take("CAL-001;nonsense;;0.01mm;2026-03-01;;\n"));
    assert!(said.contains("line 2: bad_params: kind"), "{said}");
    std::fs::write(lab.0.join("in/gauges.csv"), "id;kind;resolution;colour\nX;other;1mm;red\n").unwrap();
    let odd = [("file", s("root:src/gauges.csv")), ("origin", s("x")), ("taken_on", s("2026-12-20"))];
    let said = lab.refused("unc.import_instrument@1", &odd);
    assert!(said.contains(r#"no column is called "colour""#), "{said}");
    let state = |id: &str| {
        let all = lab.ok("unc.show_instrument@1", &[("id", s(id))]);
        list(&all, &["history"]).last().unwrap().clone()
    };
    let taken = state("M-7");
    assert_eq!((at(&taken, &["origin"]), at(&taken, &["taken_on"])), (&s("Gauge list of plant 2"), &s("2026-12-20")));
    assert_eq!((at(&taken, &["name"]), at(&taken, &["effective"])), (&s("Micrometer; 7"), &s("2026-06-01")));
    // What the project has already stays, until the list has a newer calibration.
    assert_eq!(at(&state("CAL-001"), &["name"]), &s("Caliper 3"));
    let done = lab.ok("unc.import_instrument@1", &take("CAL-001;hand_gauge;;0.01mm;2027-02-01;2028-02-01;DK-2\n"));
    assert_eq!(list_of(&done, "updated"), [s("CAL-001")]);
    assert_eq!(
        (at(&state("CAL-001"), &["cal_due"]), at(&state("CAL-001"), &["name"])),
        (&s("2028-02-01"), &s("Caliper 3"))
    );
    // A later change for another reason does not stop a newer calibration.
    lab.ok("unc.update_instrument@1", &[("id", s("M-7")), ("make", s("Acme")), ("effective", s("2026-11-01"))]);
    let done = lab.ok("unc.import_instrument@1", &take("M-7;hand_gauge;;0.001mm;2026-10-01;2027-10-01;\n"));
    assert_eq!((list_of(&done, "updated"), at(&state("M-7"), &["effective"])), (vec![s("M-7")], &s("2026-11-01")));
    // A change by hand is no longer that of the list.
    lab.ok("unc.update_instrument@1", &[("id", s("M-7")), ("name", s("M7")), ("effective", s("2026-12-21"))]);
    let CValue::Obj(by_hand) = state("M-7") else { panic!() };
    assert!(!by_hand.contains_key("origin") && !by_hand.contains_key("taken_on"));
}

/// The same list again does not bring back what was corrected in the project, unless it is asked to.
#[test]
fn a_list_does_not_undo_a_correction() {
    let lab = Lab::new("gauges-corrected");
    let list_text = "id;kind;resolution;calibrated_on;cal_due\nM-7;hand_gauge;0.001mm;2026-06-01;2027-06-01\n";
    std::fs::write(lab.0.join("in/gauges.csv"), list_text).unwrap();
    let take = [("file", s("root:src/gauges.csv")), ("origin", s("List")), ("taken_on", s("2026-12-20"))];
    lab.ok("unc.import_instrument@1", &take);
    let last = || {
        let all = lab.ok("unc.show_instrument@1", &[("id", s("M-7"))]);
        list(&all, &["history"]).last().unwrap().clone()
    };
    let wrong = at(&last(), &["digest"]).clone();
    let check =
        || at(&lab.ok("report.check_gauge@1", &[("gauge", s("M-7")), ("date", s("2026-06-15"))]), &["state"]).clone();
    assert_eq!(check(), wrong);
    let right = [
        ("id", s("M-7")),
        ("kind", s("hand_gauge")),
        ("resolution", s("0.001mm")),
        ("calibrated_on", s("2026-05-01")),
        ("cal_due", s("2027-05-01")),
        ("corrects", wrong.clone()),
    ];
    let why = lab.refused("unc.update_instrument@1", &right);
    assert!(why.contains("effective_required") && why.contains("2026-06-01"), "{why}");
    lab.ok("unc.update_instrument@1", &[&right[..], &[("effective", s("2026-05-01"))]].concat());
    assert_ne!(check(), wrong);
    let corrected = check();
    let again = lab.ok("unc.import_instrument@1", &take);
    assert_eq!((list(&again, &["corrected"]), list(&again, &["updated"])), (&[s("M-7")][..], &[][..]));
    assert_eq!(check(), corrected);
    let forced = [&take[..], &[("replace_corrections", CValue::Bool(true))]].concat();
    assert_eq!(list(&lab.ok("unc.import_instrument@1", &forced), &["updated"]), [s("M-7")]);
    assert_eq!(at(&last(), &["calibrated_on"]), &s("2026-06-01"));
    assert_eq!(list(&lab.ok("unc.import_instrument@1", &take), &["corrected"]), []);
    // A really new calibration goes in without being asked.
    std::fs::write(lab.0.join("in/gauges.csv"), list_text.replace("2026-06-01;2027", "2027-06-01;2028")).unwrap();
    assert_eq!(list(&lab.ok("unc.import_instrument@1", &take), &["updated"]), [s("M-7")]);
}

/// A correction holds against the next list too, and an old list does not replace a newer calibration.
#[test]
fn a_corrected_resolution_survives_the_next_list() {
    let lab = Lab::new("gauges-next-list");
    let take = |rows: &str, replace: bool| {
        std::fs::write(lab.0.join("in/g.csv"), format!("id;kind;resolution;calibrated_on;cal_due\n{rows}\n")).unwrap();
        let list = [("file", s("root:src/g.csv")), ("origin", s("List")), ("taken_on", s("2026-12-20"))];
        let all =
            lab.ok("unc.import_instrument@1", &[&list[..], &[("replace_corrections", CValue::Bool(replace))]].concat());
        ["updated", "corrected", "differs"].map(|key| list_len(&all, key))
    };
    fn list_len(all: &CValue, key: &str) -> usize {
        list(all, &[key]).len()
    }
    let state = |key: &str| {
        let all = lab.ok("unc.show_instrument@1", &[("id", s("M"))]);
        at(list(&all, &["history"]).last().unwrap(), &[key]).clone()
    };
    take("M;other;0.1mm;2026-01-01;2026-07-01", false);
    let correct = |resolution: &str, due: &str| {
        let whole = [("id", s("M")), ("kind", s("other")), ("resolution", s(resolution)), ("cal_due", s(due))];
        let more = [("calibrated_on", s("2026-01-01")), ("effective", s("2026-01-01")), ("corrects", state("digest"))];
        lab.ok("unc.update_instrument@1", &[&whole[..], &more].concat());
    };
    correct("0.01mm", "2026-07-01");
    assert_eq!(take("M;other;0.1mm;2026-12-01;2027-12-01", false), [0, 1, 0]);
    assert_eq!(take("M;other;0.10mm;2026-12-01;2027-12-01", false), [0, 1, 0]);
    assert_eq!(state("resolution"), s("0.01mm"));
    assert_eq!(take("M;other;0.01mm;2026-02-01;2026-08-01", false), [1, 0, 0]);
    assert_eq!(take("M;other;0.1mm;2026-12-01;2027-12-01", false), [0, 1, 0]);
    // The old list with the old mistake is older than what is there now, also if corrections may be replaced.
    assert_eq!(take("M;other;0.1mm;2026-01-01;2026-07-01", true), [0, 0, 1]);
    assert_eq!(state("calibrated_on"), s("2026-02-01"));
    assert_eq!(take("M;other;0.1mm;2026-12-01;2027-12-01", true), [1, 0, 0]);
}

/// The newest calibration by date stands. A person corrected the date of one, and an old list says the old date
/// again: it must not become the calibration that counts, also if corrections may be replaced.
#[test]
fn an_older_calibration_never_replaces_a_newer_one() {
    let lab = Lab::new("gauges-older");
    let take = |row: &str| {
        let text = format!("id;kind;resolution;calibrated_on;cal_due\n{row}\n");
        std::fs::write(lab.0.join("in/g.csv"), text).unwrap();
        let list = [("file", s("root:src/g.csv")), ("origin", s("List")), ("taken_on", s("2026-12-20"))];
        lab.ok("unc.import_instrument@1", &[&list[..], &[("replace_corrections", CValue::Bool(true))]].concat())
    };
    take("M;other;0.01mm;2025-01-01;2028-01-01");
    let state = || lab.ok("unc.show_instrument@1", &[("id", s("M"))]);
    let wrong = at(&state(), &["history", "0", "digest"]).clone();
    let right = [
        ("id", s("M")),
        ("kind", s("other")),
        ("resolution", s("0.01mm")),
        ("calibrated_on", s("2026-06-01")),
        ("cal_due", s("2027-06-01")),
        ("effective", s("2026-06-01")),
        ("corrects", wrong),
    ];
    lab.ok("unc.update_instrument@1", &right);
    let before = state();
    let again = take("M;other;0.01mm;2025-01-01;2028-01-01");
    assert_eq!((list(&again, &["updated"]).len(), list(&again, &["differs"])), (0, &[s("M")][..]), "{again:?}");
    assert_eq!(state(), before);
    // A due date alone does not say that it is the old one.
    std::fs::write(lab.0.join("in/g.csv"), "id;kind;resolution;cal_due\nM;other;0.01mm;2028-01-01\n").unwrap();
    let list_of = [("file", s("root:src/g.csv")), ("origin", s("List")), ("taken_on", s("2026-12-20"))];
    lab.ok("unc.import_instrument@1", &[&list_of[..], &[("replace_corrections", CValue::Bool(true))]].concat());
    assert_eq!(state(), before);
    let check = lab.ok("report.check_gauge@1", &[("gauge", s("M")), ("date", s("2027-12-01"))]);
    assert_eq!(at(&check, &["calibration"]), &s("overdue"));
}

/// An entry can name an imported instrument model. That alone gives its readings no uncertainty.
#[test]
fn a_gauge_can_name_an_imported_instrument_model() {
    let lab = Lab::new("gauges-model");
    let mut gauge = caliper();
    gauge.push(("instrument_model", s("im:acme.tracker@1.0.0")));
    let why = lab.refused("unc.add_instrument@1", &gauge);
    assert!(why.contains("profile_not_found"), "{why}");
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unc/inst/tracker_example.json");
    std::fs::copy(file, lab.0.join("in/model.json")).unwrap();
    let model = lab.ok("unc.import_instrument_model@1", &[("file", s("root:src/model.json"))]);
    gauge.last_mut().unwrap().1 = at(&model, &["model"]).clone();
    lab.ok("unc.add_instrument@1", &gauge);
    let shown = lab.ok("unc.show_instrument@1", &[("id", s("CAL-001"))]);
    assert_eq!(at(&shown, &["history", "0", "profile"]), at(&model, &["digest"]));
    let check = lab.ok("report.check_gauge@1", &[("gauge", s("CAL-001")), ("date", s("2026-05-01"))]);
    assert_eq!(at(&check, &["uncertainty", "class"]), &s("UEC-0"));
}

#[cfg(target_os = "linux")]
#[path = "common/program.rs"]
mod program;

#[cfg(target_os = "linux")]
#[test]
fn the_program_keeps_a_gauge_and_refuses_a_reading() {
    let pc = program::Computer::new("readings-program");
    pc.create_project();
    let none = pc.fid(&["report", "list-reading", "--run", "run-1"]);
    assert!(list(&none, &["readings"]).is_empty());
    let check = |date: &str| pc.try_fid(&["report", "check-gauge", "--gauge", "CAL-001", "--date", date]);
    let (code, reply) = check("2026-12-22");
    assert_eq!(code, 4);
    assert!(reply.error.unwrap().message.contains("report.gauge_unknown"));
    let add =
        "unc add-instrument --id CAL-001 --kind hand_gauge --resolution 0.01mm --range 0mm:150mm --cal-due 2027-03-01";
    pc.fid(&add.split(' ').collect::<Vec<_>>());
    let of = |date: &str| check(date).1.result.unwrap();
    assert_eq!(at(&of("2027-03-01"), &["calibration"]), &s("current"));
    assert_eq!(at(&of("2027-03-02"), &["calibration"]), &s("overdue"));
    let all = pc.fid(&["unc", "list-instrument", "--on-date", "2027-03-02", "--status", "active"]);
    assert_eq!(at(&all, &["instruments", "0", "calibration"]), &s("overdue"));
    let enter = ["report", "enter-reading", "--char", CHAR, "--run", "run-1", "--value", "12.009 mm", "--gauge", "G-1"];
    let (code, reply) = pc.try_fid(&enter);
    assert!(code != 0 && reply.error.is_some());
}
