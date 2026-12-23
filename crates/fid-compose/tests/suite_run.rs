//! `UNC.ORS.RUN` on the bus. The cases of `fixtures/ors/run/mini` are for a command that only this
//! test has, registered in a composition like any other; the expected outcomes were worked out
//! without `fid-ors`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::error::{BusError, Detail, PreconditionReason};
use fid_bus::handler::{Event, Handler, HandlerCtx, HandlerError, HandlerSet, StateView, ValidParams};
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::suites::{load_dir, BusSuites};
use fid_compose::{
    inspection, uncertainty, unwired_list, workspace_defs, Composition, HandlerSource, InProcessHost, ProjectRef,
    HANDLER_SOURCES,
};
use fid_ors::run::{replay, run, RunError, RunRecord, SuiteHost, Verdict, WithBudget, RUN_SUITE};
use fid_ors::SuiteStore;
use fid_registry::CommandDef;
use fid_replay::ReplayOutcome;
use fid_store::OpenMode;
use fid_surface::{ErrorCode, Outcome};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

fn fixtures(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ors").join(rel)
}

fn sim_def(side_effect: &str) -> CommandDef {
    let json = format!(
        r#"{{"id":"sim.give_answer","major":1,"title":"Give an answer","description":"For tests.",
"params_schema":{{"type":"object","additionalProperties":false,"properties":{{"answer":{{"type":"object"}},"refuse":{{"type":"boolean"}}}}}},
"result_schema":{{"type":"object"}},"side_effect":"{side_effect}","mcp_projection":"exposed","determinism":"D0",
"idempotency":"none","fs_effect":"none","undo":"not_undoable","preconditions":[],"effects":[],
"algorithms":[],"exposure":["cli","gui","mcp"],"human_only":false,"network":"none","cli_bare":false,
"lifecycle":{{"state":"active","since":"2026-12-22"}},"web":"available"}}"#
    );
    CommandDef::from_value(fid_canon::parse(json.as_bytes()).unwrap()).unwrap()
}

struct Sim;

impl Handler for Sim {
    fn run(&self, _: &dyn StateView, _: &ValidParams, _: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Ok(Vec::new())
    }

    fn run_with_result(
        &self,
        _: &dyn StateView,
        params: &ValidParams,
        _: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<CValue>), HandlerError> {
        match params.value() {
            CValue::Obj(o) if o.contains_key("refuse") => {
                Err(BusError::Precondition(PreconditionReason::False, Detail::new("no")).into())
            }
            v => Ok((Vec::new(), Some(v.clone()))),
        }
    }
}

fn free(set: &mut HandlerSet) -> Result<(), BusError> {
    set.register(sim_def("R1"), Box::new(Sim))
}

/// The commands of the program and the one of the cases.
fn with_sim() -> BusSuites {
    let mut defs = workspace_defs().unwrap();
    defs.push(sim_def("R1"));
    let mut sources = HANDLER_SOURCES.to_vec();
    sources.push(HandlerSource { krate: "sim", project: |s, _| free(s), free: Some(|s, _| free(s)) });
    let catalogue = fid_registry_build::workspace_catalogue().unwrap();
    BusSuites::new(Composition::new(defs, catalogue, sources, unwired_list()).unwrap()).unwrap()
}

fn mini() -> SuiteStore {
    let mut store = SuiteStore::new();
    let table = std::fs::read(fixtures("trace/dmt_stub.json")).unwrap();
    store.load_dmt(&table).unwrap();
    for name in ["mini-a", "mini-b", "mini-c"] {
        load_dir(&mut store, &fixtures("run/mini").join(name)).unwrap();
    }
    store
}

fn expected() -> CValue {
    fid_canon::parse(&std::fs::read(fixtures("run/expected_outcomes.json")).unwrap()).unwrap()
}

fn get<'a>(v: &'a CValue, k: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    &o[k]
}

fn arr(v: &CValue) -> &[CValue] {
    let CValue::Arr(a) = v else { panic!("{v:?}") };
    a
}

/// The cases of a record in the form of the expected ones.
fn outcomes(record: &CValue) -> Vec<CValue> {
    let mut cases = arr(get(record, "cases")).to_vec();
    for case in &mut cases {
        let CValue::Obj(o) = case else { panic!() };
        o.remove("worst_hex").unwrap();
    }
    cases
}

fn open(base: &Path, store: SuiteStore, host: Option<Arc<dyn SuiteHost + Send + Sync>>) -> Track {
    let given = uncertainty::Inputs { suites: store, suite_host: host, ..Default::default() };
    let given = inspection::Inputs { uncertainty: given, ..Default::default() };
    let composition = Composition::workspace().unwrap().with_inspection(given);
    let roots = roots("work", "export", base);
    let mut h = InProcessHost::with_host(plain_host(), PortKind::Cli, roots, composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

/// The body of the only run in the journal of a project.
fn journaled(dir: &Path) -> CValue {
    use fid_journal::{Field, Journal};
    let store = fid_store::Store::open(dir, OpenMode::Write).unwrap();
    let mut bodies = Vec::new();
    let read = Journal::on_store(&store, "record").unwrap().for_each_verified_entry::<()>(|entry| {
        let Some(CValue::Arr(events)) = entry.payload().values.get(&Field::Events) else { return Ok(()) };
        for event in events {
            let event = Event::from_value(event.clone()).unwrap();
            assert_eq!(event.type_id().as_str(), RUN_SUITE);
            bodies.push(event.body().clone());
        }
        Ok(())
    });
    read.unwrap().unwrap();
    assert_eq!(bodies.len(), 1);
    bodies.remove(0)
}

/// AC-1, AC-2, AC-3 and AC-6: eight outcomes as worked out by hand, one event, and the record in the
/// journal replays to the byte.
#[test]
fn ac1_ac2_ac3_ac6_the_mini_suites() {
    let base = temp_dir("ors-run");
    let dir = new_project(&base);
    let mut t = open(&base, mini(), Some(Arc::new(with_sim())));
    let done = send(&mut t, RUN_SUITE, obj(&[]));
    assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
    let record = done.result.unwrap();
    assert_eq!(outcomes(&record), arr(get(&expected(), "outcomes")));
    assert_eq!(get(&record, "passed"), &CValue::Bool(false));
    let rows: Vec<[f64; 5]> = arr(get(&record, "stats"))
        .iter()
        .map(|s| {
            ["cases", "passed", "failed", "errors", "not_applicable"].map(|k| {
                let CValue::Num(n) = get(s, k) else { panic!() };
                *n
            })
        })
        .collect();
    assert_eq!(rows, [[3., 2., 1., 0., 0.], [3., 1., 1., 0., 1.], [2., 1., 0., 1., 0.]]);
    drop(t);
    let headers = journal_headers(&dir);
    assert_eq!(headers.len(), 1);
    assert_eq!(text_at(&headers[0], &["command", "id"]).as_deref(), Some("rdl.run_suite"));

    // What the journal holds is the record, and that replays.
    let bytes = fid_canon::to_canonical_bytes(&journaled(&dir)).unwrap();
    assert_eq!(bytes, fid_canon::to_canonical_bytes(&record).unwrap());
    assert_eq!(replay(&bytes, &with_sim(), &mini()), ReplayOutcome::Identical);
    // Without the command every case is an error, which is another record.
    let own = BusSuites::new(Composition::workspace().unwrap()).unwrap();
    assert_eq!(replay(&bytes, &own, &mini()), ReplayOutcome::Divergent);
    // The project opens again with the record, and one suite can be run alone.
    let mut t = open(&base, mini(), Some(Arc::new(with_sim())));
    let one = CValue::Arr(vec![CValue::Str("ors-mini-c@1.0.0".into())]);
    let one = send(&mut t, RUN_SUITE, obj(&[("suites", one)])).result.unwrap();
    assert_eq!(arr(get(&one, "cases")).len(), 2);
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// AC-4: one, three and seven shards give the same record, and the shard of a case is that of its ID.
#[test]
fn ac4_shards_do_not_change_the_record() {
    let (host, store) = (with_sim(), mini());
    let whole = run(&host, &store, None, None).unwrap();
    for count in [1, 3, 7] {
        let mut shards: Vec<RunRecord> =
            (0..count).map(|i| run(&host, &store, None, Some((i, count))).unwrap()).collect();
        // Each goes through its file, in any order.
        shards.reverse();
        let read = |r: &RunRecord| RunRecord::from_canonical_bytes(&r.to_canonical_bytes().unwrap()).unwrap();
        let shards: Vec<RunRecord> = shards.iter().map(read).collect();
        assert_eq!(RunRecord::merge_of_one_build(&shards).unwrap().to_canonical_bytes(), whole.to_canonical_bytes());
        assert_eq!(RunRecord::merge_of_one_build(&shards[..shards.len() - 1]).unwrap_err().code(), "shards_differ");
    }
    // Two builds could have made them, unless each names its kernel.
    let mut shards: Vec<RunRecord> = (0..2).map(|i| run(&host, &store, None, Some((i, 2))).unwrap()).collect();
    for name in [None, Some(0), Some(1)] {
        shards
            .iter_mut()
            .enumerate()
            .for_each(|(i, s)| s.kernel_manifest_digest = (name == Some(i)).then(|| digest("a")));
        assert!(RunRecord::merge(&shards).unwrap_err().to_string().contains("names no kernel"));
    }
    shards.iter_mut().for_each(|s| s.kernel_manifest_digest = Some(digest("a")));
    let named = RunRecord { kernel_manifest_digest: Some(digest("a")), ..whole.clone() };
    assert_eq!(RunRecord::merge(&shards).unwrap(), named);
    let CValue::Obj(rule) = get(&expected(), "shard_of_3").clone() else { panic!() };
    for (case, shard) in rule {
        assert_eq!(CValue::Num(f64::from(fid_ors::run::shard_of(&case, 3))), shard, "{case}");
    }
    assert_eq!(run(&host, &store, None, Some((3, 3))).unwrap_err(), RunError::BadShard);
    assert!(RunRecord::merge_of_one_build(&[whole]).is_err());
}

/// AC-5: a run that takes longer than its budget has no record.
#[test]
fn ac5_the_budget() {
    let (host, store) = (with_sim(), mini());
    let asked = std::cell::Cell::new(0);
    // Every look at the clock is a third of a second later.
    let elapsed = || {
        asked.set(asked.get() + 1);
        Duration::from_millis(333 * asked.get())
    };
    let slow = WithBudget { host: &host, elapsed: &elapsed, budget: Duration::from_secs(2) };
    assert_eq!(run(&slow, &store, None, None).unwrap_err(), RunError::BudgetExceeded);
    asked.set(0);
    let budget = Duration::from_secs(60);
    assert!(run(&WithBudget { host: &host, elapsed: &elapsed, budget }, &store, None, None).is_ok());
}

/// The program for CI, with the commands that the shipped program has: a case for a command that is
/// not there, or an alignment, which needs a project, is an error and not passed over.
#[test]
fn the_ci_program_fails_what_it_cannot_run() {
    let base = temp_dir("ors-ci");
    let ci = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_ors-ci")).args(args).output().unwrap();
        let text = |b: Vec<u8>| String::from_utf8(b).unwrap();
        (out.status.code().unwrap(), text(out.stdout), text(out.stderr))
    };
    let file = |n: &str| base.join(n).to_str().unwrap().to_owned();
    let (aln, mini_c) = (fixtures("aln/exact/suite"), fixtures("run/mini/mini-c"));
    let (aln, mini_c) = (aln.to_str().unwrap(), mini_c.to_str().unwrap());
    let (code, out, err) = ci(&["run", "--suite", aln, "--suite", mini_c, "--record", &file("all.json")]);
    assert_eq!(code, 1, "{err}");
    assert!(out.contains("ors-aln@0.1.0: 19 cases, 0 passed, 0 failed, 19 errors"), "{out}");
    let all = std::fs::read(file("all.json")).unwrap();
    let record = RunRecord::from_canonical_bytes(&all).unwrap();
    let detail = |suite: &str| {
        let v = record.cases.iter().find(|c| c.suite.starts_with(suite)).unwrap().verdict.clone();
        format!("{v:?}")
    };
    // Two inputs of the published best fits are too large for the repository, and nobody has to guess that.
    let best = fixtures("aln/best/suite");
    let (_, out, _) = ci(&["run", "--suite", best.to_str().unwrap(), "--record", &file("best.json")]);
    let named: Vec<&str> = out.lines().filter(|l| l.contains("ors-gen aln-best suite")).collect();
    assert!(named.len() == 2 && named.iter().all(|l| l.contains(".large:")), "{out}");
    assert!(detail("ors-aln").contains("input_not_supported") && detail("ors-mini-c").contains("command_unknown"));

    let mut merge = vec!["merge".to_owned(), "--record".to_owned(), file("merged.json")];
    for i in 0..2 {
        let (name, shard) = (file(&format!("{i}.json")), format!("{i}/2"));
        ci(&["run", "--suite", aln, "--suite", mini_c, "--shard", &shard, "--record", &name]);
        merge.push(name);
    }
    let (code, _, err) = ci(&merge.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!((code, err.contains("names no kernel")), (1, true), "{err}");
    assert!(!Path::new(&file("merged.json")).exists());
    merge.push("--one-build".to_owned());
    assert_eq!(ci(&merge.iter().map(String::as_str).collect::<Vec<_>>()).0, 1, "no case passes");
    assert_eq!(std::fs::read(file("merged.json")).unwrap(), all);

    let (code, _, err) = ci(&["run", "--suite", aln, "--budget-seconds", "0", "--record", &file("late.json")]);
    assert_eq!((code, err.contains("budget_exceeded")), (1, true), "{err}");
    assert!(!Path::new(&file("late.json")).exists());
    for wrong in [&["run", "--record", "x"][..], &["merge"], &["walk"], &["run", "--shard", "1", "--record", "x"]] {
        assert_eq!(ci(wrong).0, 2, "{wrong:?}");
    }
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn what_stops_a_run() {
    let base = temp_dir("ors-run-refused");
    new_project(&base);
    let refused = |store: SuiteStore, params: &[(&str, CValue)]| {
        let mut t = open(&base, store, Some(Arc::new(with_sim())));
        let e = send(&mut t, RUN_SUITE, obj(params)).error.unwrap();
        (e.code, e.message)
    };
    assert!(refused(SuiteStore::new(), &[]).1.contains("no_suites"));
    let other = CValue::Arr(vec![CValue::Str("ors-other@1.0.0".into())]);
    assert_eq!(refused(mini(), &[("suites", other)]).0, ErrorCode::NotFound);
    let one = CValue::Num(1.0);
    assert!(refused(mini(), &[("shard_index", one.clone())]).1.contains("bad_shard"));
    assert!(refused(mini(), &[("shard_index", one.clone()), ("shard_count", one)]).1.contains("bad_shard"));
    // Without the decision table the rows of the cases cannot be found, so the suite is not in order.
    let mut store = SuiteStore::new();
    load_dir(&mut store, &fixtures("run/mini/mini-b")).unwrap();
    assert!(refused(store, &[]).1.contains("suite_not_in_order"));
    assert!(journal_headers(&base.join("p")).is_empty());
    std::fs::remove_dir_all(base).unwrap();
}

/// A case can neither write nor reach a project.
#[test]
fn only_reads_without_a_project_are_called() {
    let host = BusSuites::new(Composition::workspace().unwrap()).unwrap();
    let call = |command: &str| {
        let doc =
            format!(r#"{{"command":"{command}","params":{{}},"read":{{"outcome":["x"]}},"schema":"ors-call/v1"}}"#);
        host.evaluate(&fid_canon::parse(doc.as_bytes()).unwrap()).unwrap_err()
    };
    for command in ["rdl.run_suite@1", "rdl.run_selftest@1", "project.create_part@1", "align.run_321_iterative@1"] {
        assert_eq!(call(command), "not_a_read", "{command}");
    }
    assert_eq!(call("unc.explain_result@1"), "needs_a_project");
    // One that runs, and gives no such output.
    assert_eq!(call("rdl.list_suite@1"), "output_missing");
    assert_eq!(call("no.such@1"), "command_unknown");
}

fn digest(hex: &str) -> fid_types::Digest {
    fid_types::Digest::parse(&format!("sha256:{}", hex.repeat(64))).unwrap()
}

/// Records that no run can give are refused when they are read, and shards that do not fit together or
/// are without a case are not merged. The statistics and `passed` are right in every one of them.
#[test]
fn a_changed_record_is_refused() {
    let whole = run(&with_sim(), &mini(), None, None).unwrap();
    let read = |r: &RunRecord| RunRecord::from_canonical_bytes(&r.to_canonical_bytes().unwrap());
    assert_eq!(read(&whole).unwrap(), whole);
    let changed = |change: &dyn Fn(&mut RunRecord)| {
        let mut r = whole.clone();
        change(&mut r);
        read(&r).unwrap_err().to_string()
    };
    for (why, change) in [
        ("no such shard", &(|r: &mut RunRecord| r.shard = Some((5, 3))) as &dyn Fn(&mut RunRecord)),
        ("no such shard", &|r| r.shard = Some((0, 0))),
        ("wrong shard", &|r| r.shard = Some((0, 3))),
        ("not in order", &|r| r.cases.push(r.cases[0].clone())),
        ("not in order", &|r| r.cases.insert(0, r.cases[0].clone())),
        ("suites are not in order", &|r| r.suites.swap(0, 1)),
        ("not listed", &|r| drop(r.suites.remove(0))),
        ("not all cases", &|r| drop(r.cases.remove(1))),
        ("not all cases", &|r| r.cases[0].case = "ors:mini-a/length.000".into()),
        ("its numbers", &|r| r.cases[0].worst = Some(5.0)),
        ("its numbers", &|r| r.cases[0].worst = Some(-1.0)),
        ("its numbers", &|r| r.cases[0].command = None),
        ("its numbers", &|r| r.cases[0].command = Some("no command".into())),
        // The failed case called a pass, and a pass called a failure.
        ("its numbers", &|r| r.cases[1].verdict = Verdict::Passed),
        ("its numbers", &|r| r.cases[1].verdict = Verdict::NotApplicable),
        ("its numbers", &|r| r.cases[0].verdict = Verdict::Failed),
        // A failed outcome has no ratio, but its command shows that it was compared.
        ("its numbers", &|r| {
            let failed = r.cases.iter_mut().find(|c| c.verdict == Verdict::Failed && c.worst.is_none());
            failed.unwrap().verdict = Verdict::NotApplicable;
        }),
        ("without a code", &|r| {
            let error = r.cases.iter_mut().find(|c| matches!(c.verdict, Verdict::Error(_)));
            error.unwrap().verdict = Verdict::Error(String::new());
        }),
        ("not the handle", &|r| r.suites[0].handle = "a".into()),
        ("without cases", &|r| r.suites[0].cases_digest = fid_ors::run::case_list_digest([]).unwrap()),
    ] {
        let e = changed(change);
        assert!(e.contains(why), "{why}: {e}");
    }
    let mut value = whole.to_value();
    let CValue::Obj(o) = &mut value else { panic!() };
    o.insert("passed".into(), CValue::Bool(true));
    let bytes = fid_canon::to_canonical_bytes(&value).unwrap();
    assert!(RunRecord::from_canonical_bytes(&bytes).unwrap_err().to_string().contains("not the form"));

    // A record says in words that no release was tested, or names the kernel, and nobody can swap the two.
    let note = |v: &CValue| match v {
        CValue::Obj(o) => o.get("kernel_note").cloned(),
        _ => panic!(),
    };
    let said = Some(CValue::Str("no released version was tested: this record names no kernel manifest".into()));
    assert_eq!((note(&whole.to_value()), note(&whole.stats_document().unwrap())), (said.clone(), said));
    let mut named = whole.clone();
    named.kernel_manifest_digest = Some(digest("a"));
    assert_eq!((note(&named.to_value()), note(&named.stats_document().unwrap())), (None, None));
    assert_eq!(read(&named).unwrap(), named);
    let mut value = whole.to_value();
    let CValue::Obj(o) = &mut value else { panic!() };
    o.remove("kernel_note");
    let bytes = fid_canon::to_canonical_bytes(&value).unwrap();
    assert!(RunRecord::from_canonical_bytes(&bytes).unwrap_err().to_string().contains("not the form"));

    let shards: Vec<RunRecord> = (0..3).map(|i| run(&with_sim(), &mini(), None, Some((i, 3))).unwrap()).collect();
    let merged = |change: &dyn Fn(&mut RunRecord, usize)| {
        let mut all = shards.clone();
        all.iter_mut().enumerate().for_each(|(i, s)| change(s, i));
        RunRecord::merge_of_one_build(&all).map_err(|e| e.to_string())
    };
    assert_eq!(merged(&|_, _| ()).unwrap(), whole);
    // Without the failed cases each shard is a record that can be read, but the list is not complete.
    let without = |s: &mut RunRecord, _| s.cases.retain(|c| c.verdict != Verdict::Failed);
    assert!(merged(&without).unwrap_err().contains("not all cases"));
    let kernel = |s: &mut RunRecord, i| s.kernel_manifest_digest = (i == 1).then(|| digest("a"));
    assert!(merged(&kernel).unwrap_err().contains("another kernel"));
    let suite = |s: &mut RunRecord, i| {
        if i == 2 {
            s.suites[0].digest = digest("b");
        }
    };
    assert!(merged(&suite).unwrap_err().contains("other suites"));
    assert!(merged(&|s, i| s.shard = Some(((i as u32 + 1) % 3, 3))).unwrap_err().contains("wrong shard"));
}

/// The text of a file of a mini suite after `change`, and a store with only that suite. The digest of a
/// changed input is entered in its case.
fn edited(suite: &str, case: &str, input: &dyn Fn(String) -> String, doc: &dyn Fn(String) -> String) -> SuiteStore {
    let dir = fixtures("run/mini").join(suite);
    let mut store = SuiteStore::new();
    store.load_dmt(&std::fs::read(fixtures("trace/dmt_stub.json")).unwrap()).unwrap();
    let mut cases = Vec::new();
    for entry in std::fs::read_dir(dir.join("cases")).unwrap() {
        let path = entry.unwrap().path();
        let mut text = std::fs::read_to_string(&path).unwrap();
        let at = text.find("\"inputs\":[{\"digest\":\"sha256:").unwrap() + 28;
        let old = text[at..at + 64].to_owned();
        let mut blob = std::fs::read_to_string(dir.join("inputs").join(&old)).unwrap();
        if path.file_stem().unwrap() == case {
            blob = input(blob);
            text =
                doc(text
                    .replace(&old, fid_canon::digest_bytes(blob.as_bytes()).to_string().trim_start_matches("sha256:")));
        }
        store.add_input(blob.into_bytes());
        cases.push(text);
    }
    let cases: Vec<&[u8]> = cases.iter().map(String::as_bytes).collect();
    let manifest = std::fs::read(dir.join("suite.json")).unwrap();
    store.install(fid_ors::Suite::from_json(&manifest, &cases).unwrap()).unwrap();
    store
}

fn first_case(store: &SuiteStore, name: &str) -> (Verdict, Option<f64>) {
    let record = run(&with_sim(), store, None, None).unwrap();
    let case = record.cases.iter().find(|c| c.case.ends_with(name)).unwrap();
    (case.verdict.clone(), case.worst)
}

fn once(from: &'static str, to: &'static str) -> impl Fn(String) -> String {
    move |s| {
        assert_eq!(s.matches(from).count(), 1, "{from} in {s}");
        s.replace(from, to)
    }
}

fn same(s: String) -> String {
    s
}

/// The command has to be the one that the aim names, and the uncertainty of the reference of the kind of
/// the number.
#[test]
fn a_case_for_another_command_or_kind_is_an_error() {
    let error = |e: &str| (Verdict::Error(e.into()), None);
    let code = |doc: &dyn Fn(String) -> String| first_case(&edited("mini-c", "angle.001", &same, doc), "angle.001");
    assert_eq!(code(&same).0, Verdict::Passed);
    let aim = |to: &'static str| move |s: String| s.replace("sim.give_answer.mini", to);
    assert_eq!(code(&aim("sim.give_answers.mini")), error("command_is_not_the_aim"));
    assert_eq!(code(&aim("sim.give.answer")), error("command_is_not_the_aim"));
    // `ors-call/v1` can name any read; the aim says which one is tested.
    let other = once("sim.give_answer@1", "registry.describe_command@1");
    let store = edited("mini-c", "angle.001", &other, &same);
    assert_eq!(first_case(&store, "angle.001"), error("command_is_not_the_aim"));
    let record = run(&with_sim(), &store, None, None).unwrap();
    assert_eq!(record.cases[0].command.as_deref(), Some("registry.describe_command@1"));
    assert_eq!(code(&once("\"kind\":\"angle\"", "\"kind\":\"length\"")), error("case_not_comparable"));
}

/// Answers in every unit that `read` can name, against numbers that were worked out by hand.
#[test]
fn units_of_an_answer() {
    let host = with_sim();
    let input = |unit: &str| {
        let doc = format!(
            r#"{{"command":"sim.give_answer@1","params":{{"answer":{{"x":90}}}},"read":{{"values":{{"x":{{"path":["answer","x"],"unit":"{unit}"}}}}}},"schema":"ors-call/v1"}}"#
        );
        host.evaluate(&fid_canon::parse(doc.as_bytes()).unwrap())
    };
    for (unit, si) in
        [("m", 90.0), ("mm", 0.09), ("\u{b5}m", 9e-5), ("rad", 90.0), ("deg", std::f64::consts::FRAC_PI_2), ("1", 90.0)]
    {
        let Ok(fid_ors::run::Answer::Values(v)) = input(unit) else { panic!("{unit}") };
        assert!((v["x"] - si).abs() <= 1e-15 * si, "{unit}: {}", v["x"]);
    }
    assert_eq!(input("inch"), Err("input_invalid".into()));
}

/// Every number of a case counts, the ratio is the largest one, and a sum at the limit is rounded up.
#[test]
fn every_component_counts() {
    let pose = |from, to| first_case(&edited("mini-a", "pose.001", &once(from, to), &same), "pose.001");
    let (verdict, worst) = pose("\"r_z\":0.5", "\"r_z\":0.500000002");
    assert_eq!(verdict, Verdict::Failed);
    assert!((worst.unwrap() - 2.0).abs() < 1e-6);
    let (verdict, worst) = pose("\"t_x\":0.25", "\"t_x\":0.25000000025");
    assert_eq!(verdict, Verdict::Passed);
    assert!((worst.unwrap() - 0.25).abs() < 1e-6);
    let (verdict, worst) = pose("\"t_x\":0.25", "\"t_x\":0.250000003");
    assert_eq!(verdict, Verdict::Failed);
    assert!((worst.unwrap() - 3.0).abs() < 1e-6);
    // Deviation and uncertainty are half a tolerance each: with rounding up that is too much.
    let edge = edited("mini-c", "angle.001", &once("\"value\":0.5", "\"value\":0.75"), &|s| {
        let tiny = format!("0x{:016x}", 1e-12_f64.to_bits());
        let millionth = format!("0x{:016x}", 1e-6_f64.to_bits());
        assert!(s.contains(&tiny) && s.contains(&millionth));
        s.replace(&tiny, "0x3fd0000000000000").replace(&millionth, "0x3fe0000000000000")
    });
    let (verdict, worst) = first_case(&edge, "angle.001");
    assert_eq!((verdict, worst), (Verdict::Failed, Some(1.0_f64.next_up())));
}

/// A run that is cancelled leaves nothing.
#[test]
fn a_cancelled_run_has_no_record() {
    struct Stops(BusSuites, std::cell::Cell<u32>);
    impl SuiteHost for Stops {
        fn evaluate(&self, input: &CValue) -> Result<fid_ors::run::Answer, String> {
            self.0.evaluate(input)
        }
        fn kernel_manifest_digest(&self) -> Option<fid_types::Digest> {
            None
        }
        fn stopped(&self) -> Option<RunError> {
            self.1.set(self.1.get() + 1);
            (self.1.get() > 3).then_some(RunError::Cancelled)
        }
    }
    let host = Stops(with_sim(), std::cell::Cell::new(0));
    assert_eq!(run(&host, &mini(), None, None).unwrap_err(), RunError::Cancelled);
    assert_eq!(host.1.get(), 4);
}

/// What the program for CI writes and how it ends.
#[test]
fn the_ci_program_and_its_files() {
    let base = temp_dir("ors-ci-files");
    let ci = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_ors-ci")).args(args).output().unwrap();
        (out.status.code().unwrap(), String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap())
    };
    let file = |n: &str| base.join(n).to_str().unwrap().to_owned();
    let suite = |n: &str| fixtures("run/mini").join(n).to_str().unwrap().to_owned();
    let table = fixtures("trace/dmt_stub.json").to_str().unwrap().to_owned();
    let (record, stats) = (file("r.json"), file("s.json"));
    // An older record does not survive a run that gives none.
    std::fs::write(&record, "old").unwrap();
    let (code, _) = ci(&["run", "--suite", &suite("mini-c"), "--budget-seconds", "0", "--record", &record]);
    assert_eq!((code, Path::new(&record).exists()), (1, false));

    let kernel = digest("c");
    let kernel = kernel.as_str();
    let named = ["--kernel-manifest-digest", kernel, "--stats", &stats, "--record", &record];
    let (code, out) = ci(&[&["run", "--suite", &suite("mini-c")][..], &named].concat());
    assert_eq!((code, out.contains("names no kernel")), (1, false), "{out}");
    let bytes = std::fs::read(&record).unwrap();
    let doc = fid_canon::parse(&std::fs::read(&stats).unwrap()).unwrap();
    assert_eq!(text_at(&doc, &["schema"]).as_deref(), Some("ors-stats/v1"));
    assert_eq!(text_at(&doc, &["kernel_manifest_digest"]).as_deref(), Some(kernel));
    assert_eq!(
        text_at(&doc, &["record_digest"]).unwrap(),
        fid_types::Digest::from_bytes(fid_canon::digest_bytes(&bytes).0).as_str()
    );
    assert_eq!(get(&arr(get(&doc, "suites"))[0], "errors"), &CValue::Num(2.0));

    // A shard with only the case that is not applicable has none that failed. The suite alone has.
    let b = suite("mini-b");
    let of = |n: u32, count| fid_ors::run::shard_of(&format!("ors:mini-b/flatness.00{n}"), count);
    let count = (2..50).find(|c| of(3, *c) != of(1, *c) && of(3, *c) != of(2, *c)).unwrap();
    let alone = format!("{}/{count}", of(3, count));
    let (code, out) = ci(&["run", "--suite", &b, "--dmt", &table, "--shard", &alone, "--record", &file("one.json")]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("1 cases, 0 passed, 0 failed, 0 errors, 1 not applicable") && out.contains("names no kernel"));
    assert_eq!(ci(&["merge", "--record", &record, &record]).0, 2);
    // Nor are a table or a suite, and the statistics do not overwrite the record.
    std::fs::copy(&table, file("t.json")).unwrap();
    std::fs::create_dir(base.join("sb")).unwrap();
    std::fs::write(base.join("sb/suite.json"), "{}").unwrap();
    let new = base.join(".").join("new.json").to_str().unwrap().to_owned();
    for (suite, table, record, stats) in [
        (b.clone(), file("t.json"), file("t.json"), file("x.json")),
        (file("sb"), table.clone(), file("sb/suite.json"), file("x.json")),
        (b.clone(), table.clone(), file("new.json"), new),
    ] {
        let args = ["run", "--suite", &suite, "--dmt", &table, "--record", &record, "--stats", &stats];
        assert_eq!(ci(&args).0, 2, "{args:?}");
    }
    assert!(base.join("t.json").exists() && base.join("sb/suite.json").exists() && !base.join("new.json").exists());
    // A shard is not removed under another name either, nor by a step that does not exist.
    let other_name = base.join(".").join("r.json").to_str().unwrap().to_owned();
    assert_eq!(ci(&["merge", "--record", &other_name, &record]).0, 2);
    assert_eq!(ci(&["merge", "--record", &file("m.json"), "--stats", &record, &record]).0, 2);
    assert_eq!(ci(&["mrege", "--record", &record]).0, 2);
    assert!(Path::new(&record).exists());
    std::fs::remove_dir_all(base).unwrap();
}
