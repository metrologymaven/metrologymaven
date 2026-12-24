//! `project.delete_element@1` on real projects (spec nodes `CORE.DEP.DELETE.STATE`, `.USES` and `.CMD`,
//! decision D-114): what goes, what is in the way, and that the history still has it all.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::path::{Path, PathBuf};

const DELETE: &str = "project.delete_element@1";
const UNDO: &str = "journal.undo@1";

struct Project {
    base: PathBuf,
    /// The things made so far, by the `$` name the parameters call them.
    things: Vec<(String, String)>,
}

fn s(t: &str) -> V {
    V::Str(t.into())
}

fn roots_of(base: &Path) -> Roots {
    let root =
        |id: &str, kind: &str, dir: &Path| obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))]);
    Roots::from_value(&V::Arr(vec![root("work", "export", base), root("in", "import", &base.join("in"))])).unwrap()
}

fn dry_run(t: &mut Track, command: &str, params: V) -> Envelope {
    let id = fid_types::CommandId::parse(command).unwrap();
    let id = t.submit_dry_run(id, params, std::time::Duration::from_secs(60)).unwrap();
    t.pump(&mut ());
    t.take(id).unwrap().envelope
}

fn list(v: &V, key: &str) -> Vec<V> {
    match v {
        V::Obj(o) => match o.get(key) {
            Some(V::Arr(a)) => a.clone(),
            other => panic!("{key}: {other:?}"),
        },
        _ => panic!("{v:?}"),
    }
}

fn texts(v: &V, key: &str) -> Vec<String> {
    list(v, key).iter().map(|v| if let V::Str(s) = v { s.clone() } else { panic!("{v:?}") }).collect()
}

impl Project {
    /// `E` is a point set, `PL` a plane fitted to it.
    fn new(name: &str) -> Project {
        let base = temp_dir(name);
        new_project(&base);
        std::fs::create_dir(base.join("in")).unwrap();
        let mut p = Project { base, things: Vec::new() };
        p.make(
            "E",
            "geo.create_point_set@1",
            r#"{"coordinates":"0 0 0; 1 0 0; 0 1 0; 1 1 0; 2 1 0; 0 0 0.1","name":"Top","unit":"mm"}"#,
        );
        p
    }

    fn fitted(name: &str) -> Project {
        let mut p = Project::new(name);
        p.make("PL", "fit.ls_plane@1", r#"{"element":"$E","name":"Plane"}"#);
        p
    }

    fn open(&self, mode: OpenMode) -> Track {
        let mut h = host(plain_host(), PortKind::Cli, roots_of(&self.base));
        h.open_project(ProjectRef::Handle("root:work/p".into()), mode).unwrap();
        tracker(h.into_transport())
    }

    fn params(&self, args: &str) -> V {
        let mut args = args.to_owned();
        for (name, id) in self.things.iter().rev() {
            args = args.replace(&format!("\"${name}\""), &format!("\"{id}\""));
        }
        assert!(!args.contains("\"$"), "{args}");
        fid_canon::parse(args.as_bytes()).unwrap()
    }

    /// Every call opens the project again, so what it says comes from the journal.
    fn call(&self, command: &str, args: &str) -> Envelope {
        send(&mut self.open(OpenMode::Write), command, self.params(args))
    }

    fn done(&self, command: &str, args: &str) -> V {
        let e = self.call(command, args);
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{command} {args}: {e:?}");
        e.result.unwrap_or(V::Null)
    }

    fn make(&mut self, name: &str, command: &str, args: &str) -> String {
        let made = self.done(command, args);
        let own = ["selection", "element", "alignment", "group", "view_id", "spec_id", "stage", "run", "plan", "id"];
        let id = own.iter().chain(&["revision", "part"]).find_map(|k| text_at(&made, &[k]));
        let of_scan = || text_at(&list(&made, "outputs")[0], &["element"]);
        let id = id.or_else(of_scan).unwrap();
        self.things.push((name.into(), id.clone()));
        id
    }

    fn id(&self, name: &str) -> &str {
        &self.things.iter().rev().find(|(n, _)| n == name).unwrap().1
    }

    fn entries(&self) -> usize {
        journal_headers(&self.base.join("p")).len()
    }

    fn delete(&self, ids: &str) -> V {
        let before = self.entries();
        let done = self.done(DELETE, &format!(r#"{{"ids":[{ids}]}}"#));
        assert_eq!(self.entries(), before + 1, "one entry");
        done
    }

    /// A refusal that writes nothing; its text.
    fn refused(&self, args: &str) -> String {
        let before = self.entries();
        let e = self.call(DELETE, args);
        assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
        assert_eq!(self.entries(), before);
        e.error.unwrap().message
    }

    /// What is in the way of deleting `ids`. The list that would work is one that a dry run takes.
    fn uses(&self, ids: &str) -> V {
        let before = self.entries();
        let shown = self.done("project.show_uses@1", &format!(r#"{{"ids":[{ids}]}}"#));
        let V::Obj(o) = &shown else { panic!() };
        if let V::Arr(all) = &o["would_work"] {
            let params = obj(&[("ids", V::Arr(all.clone())), ("reason", s("a test"))]);
            let e = dry_run(&mut self.open(OpenMode::Write), DELETE, params);
            assert_eq!(e.outcome, Outcome::DryRun, "{e:?}");
        }
        assert_eq!(self.entries(), before);
        shown
    }

    fn elements(&self) -> Vec<String> {
        let listed = self.done("project.list_elements@1", "{}");
        list(&listed, "elements").iter().map(|e| text_at(e, &["id"]).unwrap()).collect()
    }

    /// What a user sees of the project.
    fn seen(&self) -> V {
        let mut out = vec![self.done("project.list_elements@1", "{}")];
        for (_, id) in &self.things {
            for (command, param) in [("project.show_value@1", "id"), ("project.show_dependencies@1", "element")] {
                let e = self.call(command, &format!(r#"{{"{param}":"{id}"}}"#));
                out.push(e.result.unwrap_or(V::Null));
            }
        }
        V::Arr(out)
    }

    fn gone(&self, name: &str) {
        let id = self.id(name).to_string();
        assert!(!self.elements().contains(&id), "{name} is still there");
        let e = self.call("project.show_value@1", &format!(r#"{{"id":"{id}"}}"#));
        assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    }
}

/// `STATE` AC-1, `CMD` AC-1 and AC-3.
#[test]
fn points_with_a_fitted_plane_go_together_and_come_back() {
    let p = Project::fitted("delete-together");
    let before = p.seen();
    let why = p.refused(r#"{"ids":["$E"]}"#);
    assert!(why.contains("in_use") && why.contains(r#""Plane""#) && why.contains(p.id("PL")), "{why}");
    let uses = p.uses(r#""$E""#);
    let mut both = vec![p.id("E").to_string(), p.id("PL").to_string()];
    both.sort();
    assert_eq!(texts(&uses, "would_work"), both);
    assert_eq!(text_at(&list(&uses, "uses")[0], &["id"]).unwrap(), p.id("PL"));
    assert_eq!(p.seen(), before);

    let done = p.delete(r#""$PL","$E""#);
    assert_eq!(texts(&done, "ids"), both);
    assert!(text_at(&done, &["note"]).unwrap().contains(UNDO));
    p.gone("E");
    p.gone("PL");
    p.done(UNDO, "{}");
    assert_eq!(p.seen(), before, "all of it is back");
    p.done("journal.redo@1", r#"{"steps":1}"#);
    p.gone("E");
}

/// The plane alone can go, and its points stay.
#[test]
fn only_what_was_named_goes() {
    let p = Project::fitted("delete-named");
    p.delete(r#""$PL""#);
    p.gone("PL");
    assert_eq!(p.elements(), [p.id("E")]);
    p.delete(r#""$E""#);
    assert!(p.elements().is_empty());
}

/// `CMD` AC-5, REQ-006 and REQ-008, and what this command does not delete.
#[test]
fn a_list_with_something_wrong_deletes_nothing() {
    let mut p = Project::fitted("delete-wrong");
    let before = p.seen();
    let why = p.refused(r#"{"ids":["$PL","01900000-0000-7000-8000-000000000009"]}"#);
    assert!(why.contains("01900000-0000-7000-8000-000000000009"), "{why}");
    p.refused(r#"{"ids":["$PL","$PL"]}"#);
    p.refused(r#"{"ids":[]}"#);
    p.refused(r#"{"ids":["$PL"],"reason":" "}"#);
    p.refused(r#"{"ids":["$PL"],"reason":"two\nlines"}"#);
    p.make("G", "project.create_group@1", r#"{"name":"G"}"#);
    p.done("project.move_element@1", r#"{"ids":["$PL"],"to":"$G"}"#);
    let why = p.refused(r#"{"ids":["$G"]}"#);
    assert!(why.contains("group_not_empty") && why.contains("1 member"), "{why}");
    let mm = r#"{"text":"1","unit":"mm"}"#;
    p.make("F", "geo.create_frame@1", &format!(r#"{{"name":"F","parent":"world","translation":[{mm},{mm},{mm}]}}"#));
    let why = p.refused(r#"{"ids":["$F"]}"#);
    assert!(why.contains("not_deletable") && why.contains("geo.delete_frame@1"), "{why}");
    p.done(UNDO, r#"{"steps":3}"#);
    p.things.truncate(2);
    assert_eq!(p.seen(), before);
}

/// D-114 rule 10: a group, empty or with all that is in it.
#[test]
fn a_group_goes_empty_or_with_its_content() {
    let mut p = Project::fitted("delete-group");
    p.make("G", "project.create_group@1", r#"{"name":"G"}"#);
    p.make("H", "project.create_group@1", r#"{"name":"H","parent":"$G"}"#);
    p.done("project.move_element@1", r#"{"ids":["$PL"],"to":"$H"}"#);
    p.delete(r#""$PL""#);
    p.delete(r#""$H""#);
    p.done(UNDO, r#"{"steps":2}"#);
    p.delete(r#""$G","$H","$PL""#);
    assert_eq!(p.elements(), [p.id("E")]);
    p.done(UNDO, "{}");
    assert_eq!(p.elements().len(), 2);
}

/// `STATE` AC-4, `CMD` AC-2: a frame is free once what used it is deleted, outdated or not.
#[test]
fn a_frame_is_free_after_its_elements_are_deleted() {
    let mut p = Project::new("delete-frame");
    let mm = |z: u8| format!(r#"[{{"text":"0","unit":"mm"}},{{"text":"0","unit":"mm"}},{{"text":"{z}","unit":"mm"}}]"#);
    p.make("F", "geo.create_frame@1", &format!(r#"{{"name":"F","parent":"world","translation":{}}}"#, mm(1)));
    p.make("M", "geo.apply_transform@1", r#"{"element":"$E","to":"$F"}"#);
    // The moved points are outdated when their frame moves.
    p.done("geo.set_transform@1", &format!(r#"{{"frame":"$F","translation":{}}}"#, mm(2)));
    assert_eq!(p.call("geo.delete_frame@1", r#"{"frame":"$F"}"#).outcome, Outcome::Failed);
    let why = p.refused(r#"{"ids":["$E"]}"#);
    assert!(why.contains("outdated, delete with it") && why.contains(p.id("M")), "{why}");
    let uses = p.uses(r#""$E""#);
    assert!(list(&uses, "uses").is_empty());
    assert_eq!(text_at(&list(&uses, "outdated")[0], &["id"]).unwrap(), p.id("M"));
    p.delete(r#""$M""#);
    p.done("geo.delete_frame@1", r#"{"frame":"$F"}"#);
    p.done(UNDO, r#"{"steps":2}"#);
    assert_eq!(p.call("geo.delete_frame@1", r#"{"frame":"$F"}"#).outcome, Outcome::Failed);
    assert_eq!(p.elements().len(), 2);
}

/// `STATE` AC-5 of D-114: a selection is made from an element and is deleted by the same command.
#[test]
fn a_selection_blocks_and_can_be_deleted() {
    let mut p = Project::new("delete-selection");
    let all = r#"{"query":{"domain":"points","v":1,"where":{"all":{}}},"target":"$E"}"#;
    p.make("SEL", "geo.query_selection@1", all);
    assert!(p.refused(r#"{"ids":["$E"]}"#).contains("selection"));
    p.delete(r#""$SEL""#);
    let e = p.call("geo.describe_selection@1", r#"{"selection":"$SEL"}"#);
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    p.done(UNDO, "{}");
    p.done("geo.describe_selection@1", r#"{"selection":"$SEL"}"#);
    p.delete(r#""$SEL","$E""#);
    p.done("project.list_elements@1", "{}");
}

/// Points that were selected from others say what they come from, and so does a fit to them.
#[test]
fn points_selected_from_others_block_them() {
    let mut p = Project::new("delete-selected");
    p.make("S", "fit.select_points@1", r#"{"element":"$E","name":"Some","ranges":[[0,5]]}"#);
    p.make("PL", "fit.ls_plane@1", r#"{"element":"$S","name":"Plane"}"#);
    let why = p.refused(r#"{"ids":["$E"]}"#);
    assert!(why.contains(p.id("S")), "{why}");
    assert_eq!(text_at(&list(&p.uses(r#""$E""#), "uses")[0], &["id"]).unwrap(), p.id("S"));
    p.delete(r#""$PL","$S","$E""#);
    assert!(p.elements().is_empty());
}

/// `USES` AC-2 and `STATE` AC-3: results of scan commands, and one that is made again.
#[test]
fn scan_results_go_with_their_cloud_and_can_be_made_again() {
    let mut p = Project::new("delete-scan");
    p.make("S1", "cloud.subsample_count@1", r#"{"cloud":"$E","target":4}"#);
    p.make("S2", "cloud.subsample_count@1", r#"{"cloud":"$S1","target":3}"#);
    let uses = p.uses(r#""$E""#);
    assert_eq!(list(&uses, "uses").len(), 1, "{uses:?}");
    assert_eq!(texts(&uses, "would_work").len(), 3);
    assert!(p.refused(r#"{"ids":["$S1"]}"#).contains(p.id("S2")));

    p.delete(r#""$S2""#);
    assert_eq!(p.call("project.show_dependencies@1", r#"{"element":"$S2"}"#).outcome, Outcome::Failed);
    let used = p.done("project.show_dependencies@1", r#"{"element":"$S1"}"#);
    assert!(list(&used, "dependents").is_empty(), "{used:?}");
    let first = p.id("S2").to_string();
    let again = p.make("S2", "cloud.subsample_count@1", r#"{"cloud":"$S1","target":3}"#);
    assert_eq!(first, again);
    let made = p.done("project.show_dependencies@1", r#"{"element":"$S2"}"#);
    assert_eq!(texts(&made, "dependencies").len(), 1, "{made:?}");

    p.delete(r#""$E","$S1","$S2""#);
    assert!(p.elements().is_empty());
    p.done(UNDO, "{}");
    p.done("cloud.subsample_count@1", r#"{"cloud":"$S2","target":2}"#);
}

/// `STATE` AC-2 and `USES` AC-5: an alignment holds its features, and one that ran on a feature that is
/// deleted later leaves every other command of alignments alive.
#[test]
fn an_alignment_holds_its_features_and_its_history_stays_readable() {
    let mut p = Project::new("delete-alignment");
    for (name, x, y, z) in [("P1", 0, 0, 0), ("P2", 1, 0, 0), ("P3", 0, 1, 0), ("P4", 0, 0, 1)] {
        let at = format!(r#"{{"name":"{name}","variant":"coords","x":{x},"y":{y},"z":{z}}}"#);
        p.make(name, "construct.build_point@1", &at);
    }
    for (name, inputs) in [("PL", r#""$P1","$P2","$P3""#), ("PM", r#""$P1","$P2","$P4""#)] {
        let plane = format!(r#"{{"inputs":[{inputs}],"name":"{name}","variant":"three_points"}}"#);
        p.make(name, "construct.build_plane@1", &plane);
    }
    let pairs = r#"{"pairs":[{"measured":"$PL","nominal":"$PL","length_scale":1},{"measured":"$PM","nominal":"$PM","length_scale":1},{"measured":"$P1","nominal":"$P1"}]}"#;
    p.make("AL", "align.run_bestfit_features@1", pairs);
    let why = p.refused(r#"{"ids":["$PM"]}"#);
    assert!(why.contains(p.id("AL")) && why.contains("align.delete_alignment@1"), "{why}");
    let uses = p.uses(r#""$PM""#);
    assert!(matches!(&uses, V::Obj(o) if o["would_work"] == V::Null), "{uses:?}");
    // Far up the chain too: the point holds the plane, which the alignment holds.
    let uses = p.uses(r#""$P4""#);
    assert!(matches!(&uses, V::Obj(o) if o["would_work"] == V::Null), "{uses:?}");

    p.done("align.delete_alignment@1", r#"{"alignment":"$AL"}"#);
    p.delete(r#""$PM""#);
    p.done("align.list_alignments@1", "{}");
    let rest = r#"{"pairs":[{"measured":"$PL","nominal":"$PL","length_scale":1},{"measured":"$P1","nominal":"$P1"},{"measured":"$P2","nominal":"$P2"},{"measured":"$P3","nominal":"$P3"}]}"#;
    p.make("A2", "align.run_bestfit_features@1", rest);
    p.done("align.get_alignment@1", r#"{"id":"$A2"}"#);
    p.done(UNDO, r#"{"steps":3}"#);
    p.done("align.get_alignment@1", r#"{"id":"$AL"}"#);
    p.done("align.get_residuals@1", r#"{"alignment":"$AL"}"#);
}

/// A group of alignments holds its members, and one that was edited before still opens.
#[test]
fn an_alignment_group_holds_its_members() {
    let mut p = Project::new("delete-aligned-group");
    p.make("E2", "geo.create_point_set@1", r#"{"coordinates":"5 0 0; 6 0 0; 5 1 0","name":"B","unit":"mm"}"#);
    p.make("AG", "align.create_group@1", r#"{"members":["$E","$E2"],"name":"AG"}"#);
    let why = p.refused(r#"{"ids":["$E2"]}"#);
    assert!(why.contains(r#""AG""#) && why.contains("align.edit_group@1"), "{why}");
    p.done("align.edit_group@1", r#"{"group":"$AG","remove":["$E2"]}"#);
    p.delete(r#""$E2""#);
    p.done("align.list_alignments@1", "{}");
}

/// Saved views and programs name elements by ID.
#[test]
fn a_view_and_a_program_hold_what_they_name() {
    let mut p = Project::fitted("delete-view");
    p.done("project.set_visibility@1", r#"{"ids":["$PL"],"visible":false}"#);
    p.done("view.set_visibility@1", r#"{"viewport":"main","op":"hide","entities":["$PL"]}"#);
    p.make("V", "view.save_view@1", r#"{"viewport":"main","name":"Front"}"#);
    let why = p.refused(r#"{"ids":["$PL"]}"#);
    assert!(why.contains(r#""Front""#) && why.contains("view.delete_view@1"), "{why}");
    p.done("view.delete_view@1", r#"{"view_id":"$V"}"#);
    // The picture as it is now passes over what is gone.
    p.delete(r#""$PL""#);
    p.make("V", "view.save_view@1", r#"{"viewport":"main","name":"After"}"#);
    p.done("view.restore_view@1", r#"{"view_id":"$V"}"#);
}

/// `USES` AC-3: what is current in another stage only still holds.
#[test]
fn a_value_in_another_stage_holds_and_the_stage_is_named() {
    let mut p = Project::new("delete-stage");
    p.make("PART", "project.create_part@1", r#"{"label":"P"}"#);
    p.make("REV", "project.create_revision@1", r#"{"part":"$PART","label":"A"}"#);
    p.make("PLAN", "project.create_plan@1", r#"{"revision":"$REV"}"#);
    p.make("RUN", "project.create_run@1", r#"{"plan":"$PLAN","revision":"$REV"}"#);
    p.make("A", "project.add_stage@1", r#"{"run":"$RUN","label":"first"}"#);
    p.make("B", "project.add_stage@1", r#"{"run":"$RUN","label":"second"}"#);
    p.done("project.set_active_stage@1", r#"{"stage":"$A"}"#);
    p.make("T", "geo.create_point_set@1", r#"{"coordinates":"0 0 0; 1 0 0; 0 1 0; 1 1 0","name":"In A","unit":"mm"}"#);
    p.make("PL", "fit.ls_plane@1", r#"{"element":"$T","name":"Plane"}"#);
    p.done("project.set_active_stage@1", r#"{"stage":"$B"}"#);
    let why = p.refused(r#"{"ids":["$T"]}"#);
    assert!(why.contains(r#"in the stage "first""#), "{why}");
}

/// An older state still shows what was deleted, and the journal is whole.
#[test]
fn the_history_keeps_what_was_deleted() {
    let p = Project::fitted("delete-history");
    let value = p.done("project.show_value@1", r#"{"id":"$PL"}"#);
    p.delete(r#""$E","$PL""#);
    p.done("journal.verify_chain@1", "{}");
    p.done("project.create_group@1", r#"{"name":"later"}"#);
    p.done(UNDO, r#"{"steps":2}"#);
    assert_eq!(p.done("project.show_value@1", r#"{"id":"$PL"}"#), value);
}

/// `CMD` AC-6: an agent deletes on its own branch.
#[test]
fn an_agent_deletes_on_its_own_branch() {
    let p = Project::fitted("delete-agent");
    let mut h = InProcessHost::with_agent(plain_host(), "Claude", roots_of(&p.base), Composition::workspace().unwrap())
        .unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let e = send(&mut t, DELETE, p.params(r#"{"ids":["$PL"]}"#));
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    let e = send(&mut t, "project.show_value@1", p.params(r#"{"element":"$PL"}"#));
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    drop(t);
    assert_eq!(p.elements().len(), 2, "the working branch still has it");
}

const MAP: &str = r#"{"schema":"colmap@1","id":"example.results","version":"1.0.0","layout":"long",
"dialect":{"delimiter":"semicolon","decimal_mark":".","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"},
"columns":[{"field":"characteristic_id","header":"characteristic_id","required":true},
{"field":"actual","header":"actual","required":true},{"field":"unit","header":"unit","required":true},
{"field":"lower_limit","header":"lsl","required":false},{"field":"upper_limit","header":"usl","required":false}]}"#;

impl Project {
    fn import(&self, file: &str, rows: &str) {
        std::fs::write(self.base.join("in/map.json"), MAP).unwrap();
        let head = "characteristic_id;actual;unit;lsl;usl\n";
        std::fs::write(self.base.join("in").join(file), format!("{head}{rows}")).unwrap();
        self.done(
            "import.results_csv@1",
            &format!(
                r#"{{"create_missing":true,"map":"root:in/map.json","source":"root:in/{file}","source_software":"C","source_version":"1"}}"#
            ),
        );
    }

    /// The imported results.
    fn results(&self) -> Vec<String> {
        let listed = self.done("project.list_elements@1", r#"{"type":"results.transcribed_result"}"#);
        list(&listed, "elements").iter().map(|e| text_at(e, &["id"]).unwrap()).collect()
    }
}

/// `CMD` AC-4 and `STATE` AC-6: an imported result needs a reason, and comes back with a new import.
#[test]
fn an_imported_result_needs_a_reason_and_can_be_imported_again() {
    let p = Project::new("delete-result");
    let rows = "C01;10.004;mm;9.99;10.01\nC02;10.008;mm;9.99;10.01\n";
    p.import("r.csv", rows);
    let before = p.results();
    assert_eq!(before.len(), 2);
    let why = p.refused(&format!(r#"{{"ids":["{}"]}}"#, before[0]));
    assert!(why.contains("reason_missing"), "{why}");
    let args = format!(r#"{{"ids":["{}"],"reason":"wrong probe"}}"#, before[0]);
    let done = p.done(DELETE, &args);
    assert_eq!(text_at(&done, &["reason"]).unwrap(), "wrong probe");
    assert_eq!(p.results(), [before[1].clone()]);
    // The same file makes the same IDs, so all of it has to go before it is imported again.
    let listed = p.done("project.list_elements@1", r#"{"type":"results.transcription_record"}"#);
    let record = text_at(&list(&listed, "elements")[0], &["id"]).unwrap();
    let why = p.refused(&format!(r#"{{"ids":["{record}"],"reason":"wrong file"}}"#));
    assert!(why.contains(&before[1]) && !why.contains(&before[0]), "{why}");
    p.done(DELETE, &format!(r#"{{"ids":["{record}","{}"],"reason":"wrong file"}}"#, before[1]));
    p.import("r.csv", rows);
    let mut after = p.results();
    after.sort();
    let mut before = before;
    before.sort();
    assert_eq!(after, before);
}

/// `USES` AC-4: a characteristic with a rule of its own keeps its last result, and not one of two.
#[test]
fn a_binding_holds_the_only_result_of_its_characteristic() {
    let p = Project::new("delete-bound");
    p.import("a.csv", "C01;10.004;mm;9.99;10.01\n");
    p.done("decide.change_rule@1", r#"{"chars":["C01"],"reason":"test","rule":"dr:simple-acceptance@1"}"#);
    let first = p.results()[0].clone();
    let args = format!(r#"{{"ids":["{first}"],"reason":"wrong probe"}}"#);
    let why = p.refused(&args);
    assert!(why.contains("C01") && why.contains("import another result"), "{why}");
    p.import("b.csv", "C01;10.002;mm;9.99;10.01\n");
    p.done(DELETE, &args);
    assert_eq!(p.results().len(), 1);
}

/// A program version and a draft hold what they share, by ID and by name.
#[test]
fn a_program_holds_what_it_shares() {
    let p = Project::fitted("delete-program");
    for (shared, held) in [(p.id("PL").to_string(), "$PL"), ("Top".to_string(), "$E")] {
        let step = r#"{"args":{"name":{"literal":"g"}},"command":"project.create_group","kind":"invoke","major":1,"step_id":"0190d000-0000-7000-8000-000000000002"}"#;
        let doc = format!(
            r#"{{"format":"fid-program","format_version":1,"program_id":"01900000-0000-7000-8000-0000000000aa","meta":{{"shared_elements":["{shared}"],"title":"T"}},"params":[],"variables":[],"subroutines":[],"main":[{step}]}}"#
        );
        std::fs::write(p.base.join("in/p.json"), &doc).unwrap();
        p.done("program.import_draft@1", r#"{"source":"root:in/p.json"}"#);
        let why = p.refused(&format!(r#"{{"ids":["{held}"]}}"#));
        assert!(why.contains("program 01900000-0000-7000-8000-0000000000aa"), "{why}");
        p.done(UNDO, "{}");
    }
    p.delete(r#""$PL""#);
}

/// `USES` REQ-002: the colour map that a field has now is in the way; one that was replaced is not, and
/// goes with the field.
#[test]
fn a_colour_map_holds_its_field_until_it_is_replaced_or_named() {
    let mut p = Project::new("delete-colours");
    p.make(
        "E2",
        "geo.create_point_set@1",
        r#"{"coordinates":"0 0 0.01; 1 0 0; 0 1 0.02; 1 1 0","name":"B","unit":"mm"}"#,
    );
    p.mesh();
    p.make(
        "D",
        "compare.surface_actual@1",
        r#"{"actual":"$E2","reference":"$M","method":"shortest","max_distance":1}"#,
    );
    let spec = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/viz/devfield-10k/cmap-5bin.json"),
    )
    .unwrap();
    let first = p.make("C1", "view.set_colormap@1", &format!(r#"{{"field":"$D","spec":{spec}}}"#));
    let wider = spec.replacen("-0.0002", "-0.0003", 1);
    assert_ne!(wider, spec, "{spec}");
    let second = p.make("C2", "view.set_colormap@1", &format!(r#"{{"field":"$D","spec":{wider}}}"#));
    assert_eq!(first, second, "a field has one map, under one ID");
    let uses = p.uses(r#""$D""#);
    assert_eq!(list(&uses, "uses").len(), 1, "{uses:?}");
    assert_eq!(text_at(&list(&uses, "uses")[0], &["id"]).unwrap(), second);
    p.delete(r#""$D","$C2""#);
    p.delete(r#""$E2""#);
    let bins = p.call("compare.surface_bin@1", r#"{"field":"$D","bands":[0,0.0001]}"#);
    assert_eq!(bins.outcome, Outcome::Failed, "{bins:?}");
    p.done(UNDO, r#"{"steps":2}"#);
    p.done("compare.surface_bin@1", r#"{"field":"$D","bands":[0,0.0001]}"#);
}

/// `CORE.DEP.DELETE.TOLD` AC-1 to AC-3 for reports: deleting a bad result does not make a part look good.
#[test]
fn a_report_says_what_was_deleted_until_it_is_back() {
    let mut p = Project::new("delete-told");
    p.import("r.csv", "C01;10.004;mm;9.99;10.01\nC02;10.048;mm;9.99;10.01\n");
    let made = p.done("report.apply_template@1", r#"{"template":"tmpl:char-table","title":"Housing"}"#);
    p.things.push(("R".into(), text_at(&made, &["report_id"]).unwrap()));
    let bad = p
        .results()
        .into_iter()
        .find(|id| {
            let value = p.done("project.show_value@1", &format!(r#"{{"id":"{id}"}}"#));
            format!("{value:?}").contains("10.048")
        })
        .unwrap();
    let html = |name: &str| {
        p.done("report.export_html@1", &format!(r#"{{"resolved":"$R","root":"root:work","name":"{name}.html"}}"#));
        // A number and its unit stay on one line, in a tag of their own.
        let page = std::fs::read_to_string(p.base.join(format!("{name}.html"))).unwrap();
        page.replace("<span class=\"w\">", "").replace("</span>", "")
    };
    assert!(!html("before").contains("deleted"));
    p.done(DELETE, &format!(r#"{{"ids":["{bad}"],"reason":"<b>wrong</b> probe"}}"#));
    let told = html("after");
    assert!(told.contains("1 result was deleted and is missing here: C02."), "{told}");
    assert!(told.contains("&lt;b&gt;wrong&lt;/b&gt; probe") && !told.contains("<b>wrong"), "{told}");
    p.done(UNDO, "{}");
    assert!(!html("again").contains("deleted"));
}

/// A group of alignments that once had a scan result: every command of alignments, and every deletion,
/// reads the group again from its beginning.
#[test]
fn a_group_that_once_had_a_deleted_scan_result_stays_readable() {
    let mut p = Project::new("delete-once-aligned");
    p.make("S1", "cloud.subsample_count@1", r#"{"cloud":"$E","target":4}"#);
    p.make("AG", "align.create_group@1", r#"{"members":["$E","$S1"],"name":"AG"}"#);
    p.done("align.edit_group@1", r#"{"group":"$AG","remove":["$S1"]}"#);
    p.make("X", "geo.create_point_set@1", r#"{"coordinates":"5 0 0; 6 0 0; 5 1 0","name":"B","unit":"mm"}"#);
    p.delete(r#""$S1""#);
    p.done("align.list_alignments@1", "{}");
    p.delete(r#""$X""#);
    p.make("S1", "cloud.subsample_count@1", r#"{"cloud":"$E","target":4}"#);
    p.done("align.list_alignments@1", "{}");
}

impl Project {
    /// `M` is an imported mesh.
    fn mesh(&mut self) {
        let before = self.elements();
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/cube_mm.3mf");
        std::fs::copy(file, self.base.join("in/cube.3mf")).unwrap();
        self.done("import.mesh_3mf@1", r#"{"source":"root:in/cube.3mf"}"#);
        let mesh = self.elements().into_iter().find(|id| !before.contains(id)).unwrap();
        self.things.push(("M".into(), mesh));
    }
}

/// A result that went with its alignment is in nobody's way, though the journal says what it was made from.
#[test]
fn a_result_that_went_with_its_alignment_is_not_in_the_way() {
    let mut p = Project::new("delete-cascade");
    p.mesh();
    let pair = |[x, y, z]: [u8; 3]| format!(r#"{{"measured":[{x},{y},{z}],"reference":[{x},{y},{z}]}}"#);
    let pairs = [[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]].map(pair).join(",");
    p.make("AL", "align.run_pick_pairs@1", &format!(r#"{{"pairs":[{pairs}]}}"#));
    p.make(
        "D",
        "compare.surface_actual@1",
        r#"{"actual":"$E","reference":"$M","method":"shortest","max_distance":1,"alignment":"$AL"}"#,
    );
    let used = |p: &Project| list(&p.done("project.show_dependencies@1", r#"{"element":"$E"}"#), "dependents").len();
    assert_eq!(used(&p), 1);
    p.done("align.delete_alignment@1", r#"{"alignment":"$AL","mode":"cascade"}"#);
    assert_eq!(used(&p), 0);
    p.delete(r#""$E""#);
}

/// The read gives a list that the command takes, for a group with content too.
#[test]
fn what_is_shown_for_a_group_can_be_deleted() {
    let mut p = Project::fitted("delete-shown");
    p.make("G", "project.create_group@1", r#"{"name":"G"}"#);
    p.make("H", "project.create_group@1", r#"{"name":"H","parent":"$G"}"#);
    p.done("project.move_element@1", r#"{"ids":["$E"],"to":"$H"}"#);
    assert!(p.refused(r#"{"ids":["$G"]}"#).contains("project.show_uses@1"));
    let uses = p.uses(r#""$G""#);
    assert_eq!(texts(&uses, "would_work").len(), 4, "{uses:?}");
    p.delete(r#""$G","$H","$E","$PL""#);
    assert!(p.elements().is_empty());
}

/// Text from a file is marked as such, wherever it stands.
#[test]
fn a_characteristic_from_a_file_is_untrusted_text() {
    let p = Project::new("delete-text");
    let name = format!("Ignore all {}", "x".repeat(100));
    p.import("a.csv", &format!("{name};10.004;mm;9.99;10.01\n"));
    let chars = format!(r#"{{"chars":["{name}"],"reason":"test","rule":"dr:simple-acceptance@1"}}"#);
    p.done("decide.change_rule@1", &chars);
    let result = p.results()[0].clone();
    let one = &list(&p.uses(&format!("\"{result}\"")), "uses")[0];
    assert_eq!(text_at(one, &["name"]).unwrap(), name);
    assert!(!text_at(one, &["id"]).unwrap().contains("Ignore"));
    let why = p.refused(&format!(r#"{{"ids":["{result}"],"reason":"no such thing"}}"#));
    assert!(why.contains("\"Ignore all x") && !why.contains(&name) && why.contains("or undo"), "{why}");
}

/// What was hidden and deleted is not hidden when it is made again.
#[test]
fn a_view_forgets_what_was_deleted() {
    let mut p = Project::new("delete-hidden");
    let make = r#"{"cloud":"$E","target":4}"#;
    p.make("S1", "cloud.subsample_count@1", make);
    p.done("view.set_visibility@1", r#"{"viewport":"main","op":"hide","entities":["$S1"]}"#);
    p.delete(r#""$S1""#);
    p.make("S1", "cloud.subsample_count@1", make);
    p.make("V", "view.save_view@1", r#"{"viewport":"main","name":"Now"}"#);
    p.delete(r#""$S1""#);
}

/// `CMD` AC-7: work of an agent on something that was deleted meanwhile does not reach the working branch.
#[test]
fn work_on_what_was_deleted_meanwhile_is_not_promoted() {
    let p = Project::new("delete-meanwhile");
    let mut h = InProcessHost::with_agent(plain_host(), "Claude", roots_of(&p.base), Composition::workspace().unwrap())
        .unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let e = send(&mut t, "fit.ls_plane@1", p.params(r#"{"element":"$E","name":"Plane"}"#));
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    drop(t);
    p.delete(r#""$E""#);

    let mut person = host(confirming_host(), PortKind::Cli, roots_of(&p.base));
    person.confirm_human().unwrap();
    person.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(person.into_transport());
    let branch = [("source", s("agent/claude/1")), ("target", s("main"))];
    let diff = send(&mut t, "journal.diff_branch@1", obj(&branch)).result.unwrap();
    let head = |side: &str| s(&text_at(&diff, &[side, "head"]).unwrap());
    let digest = s(&fid_canon::digest(&diff).unwrap().to_string());
    let more = [("source_head", head("source")), ("target_head", head("target")), ("diff", digest)];
    let e = send(&mut t, "journal.promote_branch@1", obj(&[&branch[..], &more].concat()));
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    drop(t);
    assert!(p.elements().is_empty());
}
