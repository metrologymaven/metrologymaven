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
use fid_ors::run::{replay, run, RunError, RunRecord, SuiteHost, WithBudget, RUN_SUITE};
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

    let bytes = fid_canon::to_canonical_bytes(&record).unwrap();
    assert_eq!(replay(&bytes, &with_sim(), &mini()), ReplayOutcome::Identical);
    // Without the command every case is an error, which is another record.
    let own = BusSuites::new(Composition::workspace().unwrap()).unwrap();
    assert_eq!(replay(&bytes, &own, &mini()), ReplayOutcome::Divergent);
    // The project opens again with the record, and one suite can be run alone.
    let mut t = open(&base, mini(), Some(Arc::new(with_sim())));
    let one = CValue::Arr(vec![CValue::Str("ors-mini-c@1.0.0".into())]);
    let one = send(&mut t, RUN_SUITE, obj(&[("suites", one)])).result.unwrap();
    assert_eq!(arr(get(&one, "cases")).len(), 2);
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
        assert_eq!(RunRecord::merge(&shards).unwrap().to_canonical_bytes(), whole.to_canonical_bytes());
        assert_eq!(RunRecord::merge(&shards[..shards.len() - 1]).unwrap_err().code(), "shards_differ");
    }
    let CValue::Obj(rule) = get(&expected(), "shard_of_3").clone() else { panic!() };
    for (case, shard) in rule {
        assert_eq!(CValue::Num(f64::from(fid_ors::run::shard_of(&case, 3))), shard, "{case}");
    }
    assert_eq!(run(&host, &store, None, Some((3, 3))).unwrap_err(), RunError::BadShard);
    assert!(RunRecord::merge(&[whole]).is_err());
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
    assert!(detail("ors-aln").contains("input_not_supported") && detail("ors-mini-c").contains("command_unknown"));

    let mut merge = vec!["merge".to_owned(), "--record".to_owned(), file("merged.json")];
    for i in 0..2 {
        let (name, shard) = (file(&format!("{i}.json")), format!("{i}/2"));
        ci(&["run", "--suite", aln, "--suite", mini_c, "--shard", &shard, "--record", &name]);
        merge.push(name);
    }
    assert_eq!(ci(&merge.iter().map(String::as_str).collect::<Vec<_>>()).0, 1);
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
        assert_eq!(call(command), "needs_a_project", "{command}");
    }
    // One that runs, and gives no such output.
    assert_eq!(call("rdl.list_suite@1"), "output_missing");
    assert_eq!(call("no.such@1"), "command_unknown");
}
