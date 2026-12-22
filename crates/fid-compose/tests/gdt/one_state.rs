//! One state for everybody who reads a branch (D-105): a program and a person see the same
//! tolerance, and whoever sees one that a program changed is told so.

use super::*;

/// The part, its plan and run, a surface that is twisted by 10 um, and a characteristic of a person
/// that allows 12 um.
#[derive(Clone)]
pub(super) struct Case {
    pub base: std::path::PathBuf,
    pub plan: String,
    pub run: String,
    pub top: String,
    pub char: String,
}

const CHECK: &str = "check.eval_flatness@1";

pub(super) fn case(name: &str) -> Case {
    let base = temp_dir(name);
    new_project(&base);
    let mut t = open(&base, true);
    let Part { plan, run, .. } = part(&mut t);
    adopt(&mut t, &plan);
    let top = given(&mut t, "top", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0 + 0.005 * (u - 1.0) * (v - 1.0)]));
    let char = characteristic(&mut t, &plan, "flatness", FLATNESS);
    Case { base, plan, run, top, char }
}

impl Case {
    pub fn check(&self, t: &mut Track) -> CValue {
        ok(t, CHECK, &self.params(&self.top))
    }

    fn params(&self, points: &str) -> [(&'static str, CValue); 5] {
        let of = [("char", s(&self.char)), ("run", s(&self.run)), ("points", s(points))];
        let [char, run, points] = of;
        [char, run, points, sizes(&[("points", &[100.0, 60.0])]), one_setup()]
    }

    /// Lists the characteristic: its tolerance, its changes and the notice of the list.
    fn listed(&self, t: &mut Track) -> (String, Vec<CValue>, Vec<String>) {
        let all = ok(t, "gdt.list_characteristics@1", &[("char", s(&self.char))]);
        let [one] = array(&all, "characteristics").try_into().unwrap();
        assert_eq!(id(&one, "name"), format!("{}/{}", self.plan, self.char));
        let segments = array(&member(&one, &["characteristic", "fcf"]), "segments");
        let tolerance = id(&member(&segments[0], &["tolerance"]), "text");
        (tolerance, array(&one, "changes"), notice(&all))
    }
}

pub(super) fn array(v: &CValue, k: &str) -> Vec<CValue> {
    let CValue::Arr(a) = member(v, &[k]) else { panic!("no list {k} in {v:?}") };
    a
}

fn notice(v: &CValue) -> Vec<String> {
    let line = |l| if let CValue::Str(l) = l { l } else { panic!("{l:?}") };
    array(v, "notice").into_iter().map(line).collect()
}

pub(super) fn edit(t: &mut Track, char: &str, tolerance: &str) {
    let value = json(&format!(r#"{{"text":"{tolerance}","unit":"mm"}}"#));
    let set = CValue::Arr(vec![obj(&[("path", s("fcf/segments/0/tolerance")), ("value", value)])]);
    ok(t, "gdt.edit_characteristic@1", &[("char", s(char)), ("set", set)]);
}

/// With an uncertainty that is small against the twist.
pub(super) fn deciding(char: &str, run: &str) -> Vec<(&'static str, CValue)> {
    vec![
        ("char", s(char)),
        ("run", s(run)),
        ("rule", s("dr:simple-acceptance@1")),
        ("expanded_uncertainty", obj(&[("mm", CValue::Num(0.0002))])),
        ("coverage_factor", CValue::Num(2.0)),
        ("basis", s("certificate of the machine")),
        ("uncertainty_of", s("this_value")),
        ("point_error", obj(&[("mm", CValue::Num(0.0001))])),
        ("point_error_basis", s("test certificate of the machine, 20.1 degC")),
    ]
}

fn decided(t: &mut Track, char: &str, run: &str) -> CValue {
    ok(t, "check.decide_result@1", &deciding(char, run))
}

pub(super) fn flag(v: &CValue, k: &str) -> bool {
    member(v, &[k]) == CValue::Bool(true)
}

/// A program widens the tolerance. The person reads the new value and what happened to it, with the
/// list, the check and the decision.
#[test]
fn a_person_sees_what_a_program_changed() {
    let c = case("gdt-one-script");
    let mut t = open(&c.base, true);
    assert_eq!(c.listed(&mut t), ("0.012".to_owned(), vec![], vec![]));
    drop(t);
    let mut t = open(&c.base, false);
    edit(&mut t, &c.char, "0.050");
    let by_program = c.listed(&mut t);
    drop(t);

    let mut t = open(&c.base, true);
    let shown = c.listed(&mut t);
    assert_eq!(shown, by_program);
    let (tolerance, changes, lines) = shown;
    assert_eq!(tolerance, "0.050");
    let [change] = &changes[..] else { panic!("{changes:?}") };
    let of = |k: &str| id(change, k);
    assert_eq!((of("old"), of("new"), of("person")), ("0.012 mm".into(), "0.050 mm".into(), "0.012 mm".into()));
    assert_eq!((of("by"), of("what")), ("script".into(), "tolerance".into()));
    assert_eq!(of("note"), "the tolerance is wider than before: changed by a script");
    assert_eq!(of("who"), "a script");
    assert!(flag(change, "wider") && !flag(change, "confirmed"));
    assert!(of("when").ends_with('Z') && of("entry").starts_with("sha256:"));
    assert!(lines[0].contains("was 0.012 mm and is 0.050 mm"), "{lines:?}");

    let result = c.check(&mut t);
    assert_eq!((array(&result, "changes"), notice(&result)), (changes.clone(), lines.clone()));
    let d = decided(&mut t, &c.char, &c.run);
    assert_eq!((array(&d, "changes"), notice(&d)), (changes, lines));
}

/// The other way round: a program reads what a person changed.
#[test]
fn a_program_sees_what_a_person_changed() {
    let c = case("gdt-one-person");
    let mut t = open(&c.base, true);
    edit(&mut t, &c.char, "0.050");
    drop(t);
    let mut t = open(&c.base, false);
    let (tolerance, changes, lines) = c.listed(&mut t);
    assert_eq!((tolerance.as_str(), changes.len(), lines.len()), ("0.050", 1, 0));
    assert!(flag(&changes[0], "confirmed") && !flag(&changes[0], "wider"));
    assert_eq!((id(&changes[0], "by"), id(&changes[0], "note")), ("human".into(), "changed by a person".into()));
}

/// Two steps of a program: the second one alone looks harmless, and together they let more pass than
/// the person did. Back at the value of the person there is nothing left to confirm.
#[test]
fn a_wider_tolerance_does_not_hide_behind_a_second_edit() {
    let c = case("gdt-one-two");
    let mut t = open(&c.base, false);
    edit(&mut t, &c.char, "0.050");
    edit(&mut t, &c.char, "0.040");
    let (_, changes, lines) = c.listed(&mut t);
    let [change] = &changes[..] else { panic!("{changes:?}") };
    assert_eq!((id(change, "old"), id(change, "person")), ("0.050 mm".into(), "0.012 mm".into()));
    assert!(flag(change, "wider"), "{change:?}");
    assert_eq!(lines.len(), 1);

    edit(&mut t, &c.char, "0.012");
    let (tolerance, changes, lines) = c.listed(&mut t);
    assert_eq!((tolerance.as_str(), lines), ("0.012", vec![]));
    assert_eq!(id(&changes[0], "note"), "changed by a script, back to what a person gave");
    assert!(flag(&changes[0], "confirmed") && !flag(&changes[0], "wider"));
}

/// An undone edit is no edit.
#[test]
fn an_undone_edit_is_gone() {
    let c = case("gdt-one-undo");
    let mut t = open(&c.base, false);
    edit(&mut t, &c.char, "0.050");
    assert_eq!(send(&mut t, "journal.undo@1", obj(&[])).outcome, Outcome::Committed);
    assert_eq!(c.listed(&mut t), ("0.012".to_owned(), vec![], vec![]));
}

/// An assistant does all of it by itself, on a branch of its own: it changes the tolerance, checks and
/// decides. Nobody else sees that before the branch is promoted. After that everybody does, the catalog
/// too, and each entry names the assistant.
#[test]
fn an_assistant_works_on_its_branch_and_is_named() {
    let c = case("gdt-one-agent");
    let roots = || roots("work", "export", &c.base);
    let mut h = InProcessHost::with_agent(plain_host(), "Claude", roots(), Composition::workspace().unwrap()).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    edit(&mut t, &c.char, "0.050");
    c.check(&mut t);
    let stored = ok(&mut t, "check.record_decision@1", &deciding(&c.char, &c.run));
    assert_eq!(id(&stored, "outcome"), "CONFORMS", "{stored:?}");
    let results = |t: &mut Track| array(&ok(t, "gdt.list_results@1", &[]), "results");
    let [own] = results(&mut t).try_into().unwrap();
    assert_eq!((id(&own, "decision"), id(&own, "rules_accepted_by")), ("CONFORMS".into(), "a person".into()));
    assert!(array(&own, "marks").contains(&s("one_setup_by_agent")), "{own:?}");
    assert!(format!("{own:?}").contains("the assistant claude"), "{own:?}");
    drop(t);

    let catalog = || {
        let host = host(plain_host(), PortKind::Cli, roots()).with_catalog_settings(c.base.join("settings"));
        tracker(host.into_transport())
    };
    let registered = send(&mut catalog(), "stats.register_catalog@1", obj(&[("project", s("root://work/p"))]));
    assert_eq!(registered.outcome, Outcome::Committed, "{registered:?}");
    let catalogued = || {
        assert_eq!(send(&mut catalog(), "stats.reindex_catalog@1", obj(&[])).outcome, Outcome::Committed);
        array(&done(send(&mut catalog(), "stats.query_results@1", obj(&[]))), "entries")
    };
    for person in [true, false] {
        let mut t = open(&c.base, person);
        assert_eq!(c.listed(&mut t), ("0.012".to_owned(), vec![], vec![]), "person: {person}");
        assert_eq!(results(&mut t), vec![]);
    }
    assert_eq!(catalogued(), vec![]);

    let mut t = open(&c.base, true);
    let branch = "agent/claude/1";
    let diff = ok(&mut t, "journal.diff_branch@1", &[("source", s(branch)), ("target", s("main"))]);
    let binding = [
        ("source", s(branch)),
        ("target", s("main")),
        ("source_head", member(&diff, &["source", "head"])),
        ("target_head", member(&diff, &["target", "head"])),
        ("diff", s(&fid_canon::digest(&diff).unwrap().to_string())),
    ];
    ok(&mut t, "journal.promote_branch@1", &binding);
    let (tolerance, changes, _) = c.listed(&mut t);
    assert_eq!((tolerance.as_str(), id(&changes[0], "who")), ("0.050", "the assistant claude".to_owned()));
    assert_eq!(id(&changes[0], "note"), "the tolerance is wider than before: changed by the assistant claude");
    assert_eq!(results(&mut t), std::slice::from_ref(&own));
    // Another check on the working branch replaces that of the assistant, in the catalog too.
    edit(&mut t, &c.char, "0.040");
    c.check(&mut t);
    drop(t);
    let entries = catalogued();
    let status: Vec<_> =
        entries.iter().map(|e| (id(e, "record_id") == id(&own, "id"), id(e, "record_status"))).collect();
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert!(status.contains(&(true, "superseded".into())) && status.contains(&(false, "active".into())), "{status:?}");
}

/// The surface is twisted by 10 um. It is decided with 12 um, and after a program made it 8 um the
/// same measurement is not in order any more. The check before and the check after are two results,
/// and the second one replaces the first.
#[test]
fn a_check_after_a_change_replaces_the_one_before() {
    let c = case("gdt-one-replace");
    let mut t = open(&c.base, true);
    let first = c.check(&mut t);
    assert_eq!((member(&first, &["existing"]), member(&first, &["supersedes"])), (CValue::Null, CValue::Null));
    let record = |t: &mut Track| ok(t, "gdt.get_result@1", &[("char", s(&c.char)), ("run", s(&c.run))]);
    let one = record(&mut t);
    assert_eq!(id(&decided(&mut t, &c.char, &c.run), "outcome"), "CONFORMS");
    drop(t);

    let mut t = open(&c.base, false);
    edit(&mut t, &c.char, "0.008");
    drop(t);
    let mut t = open(&c.base, true);
    // The old result is still there, and the decision says that the tolerance is another.
    assert_eq!(record(&mut t), one);
    let d = decided(&mut t, &c.char, &c.run);
    assert_eq!(id(&d, "outcome"), "NONCONFORMS");
    assert!(notice(&d).iter().any(|l| l.contains("changed after the check")), "{d:?}");

    let second = c.check(&mut t);
    assert_eq!(member(&second, &["existing"]), CValue::Null);
    assert!(id(&second, "supersedes").starts_with("sha256:"));
    assert_ne!(record(&mut t), one);
    let d = decided(&mut t, &c.char, &c.run);
    assert!(!notice(&d).iter().any(|l| l.contains("changed after the check")), "{d:?}");
}

/// The same check again gives the result that is there and adds none, whoever asks.
#[test]
fn a_check_of_the_same_inputs_adds_no_result() {
    let c = case("gdt-one-again");
    let mut t = open(&c.base, false);
    // Without a size or a setup that somebody states.
    let bare = |t: &mut Track| ok(t, CHECK, &c.params(&c.top)[..3]);
    let first = bare(&mut t);
    let read = [("char", s(&c.char)), ("run", s(&c.run))];
    let record = ok(&mut t, "gdt.get_result@1", &read);
    drop(t);
    let mut t = open(&c.base, true);
    let again = bare(&mut t);
    let existing = member(&again, &["existing"]);
    assert_eq!(id(&existing, "by"), "script");
    assert!(id(&existing, "when").ends_with('Z'));
    assert_eq!(member(&again, &["supersedes"]), CValue::Null);
    assert_eq!(member(&again, &["measured"]), member(&first, &["measured"]));
    // The record names the entry of the first check.
    assert_eq!(ok(&mut t, "gdt.get_result@1", &read), record);
    // Other points are another input.
    let other = given(&mut t, "top", &grid(|u, v| [50.0 * u, 30.0 * v, 20.0]));
    let new = ok(&mut t, CHECK, &c.params(&other));
    assert_eq!(member(&new, &["supersedes"]), member(&existing, &["entry"]));
}

/// What a person states is a new input when only a script had stated it.
#[test]
fn a_statement_of_a_person_is_not_answered_with_that_of_a_script() {
    let c = case("gdt-one-who");
    let mut t = open(&c.base, false);
    let first = c.check(&mut t);
    assert_eq!(id(&first, "one_setup_stated_by"), "script");
    assert_ne!(member(&c.check(&mut t), &["existing"]), CValue::Null);
    drop(t);
    let mut t = open(&c.base, true);
    let second = c.check(&mut t);
    assert_eq!((id(&second, "one_setup_stated_by").as_str(), member(&second, &["existing"])), ("person", CValue::Null));
}

/// A datum that a program turned over since the check: the value was made in another frame.
#[test]
fn a_result_in_another_frame_is_not_decided() {
    let c = case("gdt-one-datum");
    let mut t = open(&c.base, true);
    define_faces(&mut t, &c.plan);
    let char = characteristic(&mut t, &c.plan, "parallel", &located("Parallelism", "0.020", "planar", "A", None));
    let params = Case { char: char.clone(), ..c.clone() }.params(&c.top);
    let mut params = params.to_vec();
    params[3] = sizes(&[("points", &[100.0, 60.0]), ("A", &[100.0, 60.0])]);
    ok(&mut t, "check.eval_parallelism@1", &params);
    assert_eq!(id(&decided(&mut t, &char, &c.run), "outcome"), "CONFORMS");
    drop(t);

    let mut t = open(&c.base, false);
    let tilted = given(&mut t, "bottom", &grid(|u, v| [50.0 * u, 30.0 * v, 0.040 * v]));
    let datum = [
        ("label", s("A")),
        ("feature", s(&tilted)),
        ("feature_type", s("plane")),
        ("direction", json("[0,0,-1]")),
        ("replace", CValue::Bool(true)),
    ];
    ok(&mut t, "gdt.define_datum@1", &datum);
    refused(&mut t, "check.decide_result@1", &deciding(&char, &c.run), "characteristic_changed");
    let new = ok(&mut t, "check.eval_parallelism@1", &params);
    assert!(id(&new, "supersedes").starts_with("sha256:"));
    let line = notice(&new).into_iter().find(|l| l.contains("datum A")).unwrap();
    assert!(line.contains(&tilted) && line.ends_with("changed by a script"), "{line}");
}
