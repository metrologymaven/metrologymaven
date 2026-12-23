//! Acceptance criteria of spec node RPT.BALLOON.ENTRY.SERIES. The calls and their events come from the
//! independent Python reference `fixtures/rpt/balloon/entry_five_parts/make_fixtures.py`.

use super::*;
use fid_gdt::chars::cmds::CharEvent;
use fid_gdt::chars::record::fields::MAX_RUN_ID_LEN;
use fid_report::balloon::entry::replay::MAX_EVENT_BYTES;
use fid_report::balloon::entry::{commit_series, execute_series, EnteredSeries, SeriesError, SeriesStamp, MAX_SERIES};

fn project() -> Project {
    let fixture = "rpt/balloon/entry_five_parts/steps.json";
    let mut p = Project::of(fixture);
    let names = |v: &CValue| arr(v).iter().map(|s| st(s).to_string()).collect();
    p.stages = Stages(obj(&obj(&read(fixture))["stages"]).iter().map(|(run, all)| (run.clone(), names(all))).collect());
    p
}

/// `n` new reading IDs.
fn ids(n: usize) -> Vec<ReadingId> {
    (1..=n).map(|i| ReadingId::parse(&format!("01930000-00f0-7000-8000-{i:012x}")).unwrap()).collect()
}

fn set(step: &mut Map, key: &str, value: CValue) {
    let Some(CValue::Obj(params)) = step.get_mut("params") else { panic!("params") };
    params.insert(key.to_string(), value);
}

impl Project {
    fn series(&mut self, who: Principal, step: &Map) -> Result<(EnteredSeries, Vec<Reading>), SeriesError> {
        let ids = arr(&step["ids"]).iter().map(|id| ReadingId::parse(st(id)).unwrap()).collect();
        self.series_with(who, step, ids)
    }

    fn series_with(
        &mut self,
        who: Principal,
        step: &Map,
        ids: Vec<ReadingId>,
    ) -> Result<(EnteredSeries, Vec<Reading>), SeriesError> {
        let dry_run = step["dry_run"] == CValue::Bool(true);
        let stamp = SeriesStamp { ids, operator: self.actor(who), at: Utc::parse(st(&step["at"])).unwrap() };
        let entered = execute_series(&self.readings, &self.results, self.env(), stamp, &step["params"], dry_run)?;
        let Some(event) = entered.event().unwrap() else { return Ok((entered, Vec::new())) };
        let entry = self.journal(event.canonical_bytes().unwrap());
        let stored = commit_series(&mut self.readings, &mut self.results, &entered, entry)?.to_vec();
        Ok((entered, stored))
    }

    /// Runs every step up to the named one, whatever it gives.
    fn up_to(&mut self, name: &str) {
        for step in self.steps.clone() {
            if st(&step["command"]) == "series" {
                let _ = self.series(Principal::Human, &step);
            } else {
                let _ = self.run(Principal::Human, &step);
            }
            if st(&step["name"]) == name {
                return;
            }
        }
        panic!("no step {name}");
    }
}

/// The event of the reference, with the version of this software.
fn with_version(event: &CValue) -> CValue {
    let mut event = event.clone();
    let CValue::Obj(m) = &mut event else { panic!("event") };
    match m.get_mut("readings") {
        Some(CValue::Arr(all)) => {
            for one in all {
                *one = kernel(one.clone());
            }
            event
        }
        _ => kernel(event),
    }
}

/// AC-1 to AC-3 and every other step: events, warnings, failures and stores. A refusal and a dry run
/// change nothing.
#[test]
fn every_step_gives_what_the_reference_says() {
    let mut p = project();
    let defs = command_defs().unwrap();
    let def = defs.iter().find(|d| d.id.as_str() == "report.enter_series_reading").unwrap();
    let params_schema = Compiled::compile(&def.params_schema).unwrap();
    let result_schema = Compiled::compile(&def.result_schema).unwrap();
    assert_eq!(p.steps.len(), 30);
    for step in p.steps.clone() {
        let name = st(&step["name"]).to_string();
        let before = p.state();
        let written = |p: &Project| String::from_utf8(p.journal.last().unwrap().event.clone()).unwrap();
        let wanted =
            step.get("event").map(|e| String::from_utf8(to_canonical_bytes(&with_version(e)).unwrap()).unwrap());
        if st(&step["command"]) != "series" {
            match (p.run(Principal::Human, &step), &wanted) {
                (Ok(_), Some(want)) => assert_eq!(&written(&p), want, "{name}"),
                (Err(e), None) => assert_eq!(e.code(), st(&step["error"]), "{name}"),
                (got, _) => panic!("{name}: {got:?}"),
            }
            continue;
        }
        let fits = params_schema.evaluate(&step["params"], &NoHooks).is_ok();
        let done = p.series(Principal::Human, &step);
        let Some(want) = wanted else {
            let e = done.expect_err(&name);
            assert_eq!(e.code(), st(&step["error"]), "{name}");
            assert!(e.to_string().starts_with(e.code()), "{name}: {e}");
            let failures: Vec<CValue> = e
                .failures()
                .iter()
                .map(|(index, e)| CValue::Arr(vec![CValue::Num(u32::try_from(*index).unwrap().into()), text(e.code())]))
                .collect();
            assert_eq!(failures, step.get("failures").map_or(&[][..], |f| arr(f)), "{name}");
            assert_eq!(p.state(), before, "{name}");
            continue;
        };
        assert!(fits, "{name}");
        let (entered, stored) = done.unwrap_or_else(|e| panic!("{name}: {e}"));
        let shown = if stored.is_empty() { entered.to_value() } else { entered.committed_value(&stored) };
        assert!(result_schema.evaluate(&shown, &NoHooks).is_ok(), "{name}: {shown:?}");
        let warnings: Vec<CValue> = arr(&obj(&shown)["warnings"])
            .iter()
            .map(|w| CValue::Arr(vec![obj(w)["index"].clone(), obj(w)["code"].clone()]))
            .collect();
        assert_eq!(warnings, arr(&step["warnings"]), "{name}");
        assert_eq!(arr(&obj(&shown)["readings"]).len(), arr(&step["ids"]).len());
        if step["dry_run"] == CValue::Bool(true) {
            assert_eq!(p.state(), before, "{name}");
            continue;
        }
        assert_eq!((p.journal.len(), written(&p)), (before.2 + 1, want), "{name}");
        // Each result is in the store of every other result, under its stage.
        assert_eq!(
            (p.readings.readings().len(), p.results.len()),
            (before.0.readings().len() + stored.len(), before.1 + stored.len())
        );
        for r in &stored {
            let (reading, entry) = (r.reading(), p.journal.last().unwrap().journal_entry);
            let found =
                p.results.get_stage(Principal::Agent, &reading.run, &reading.characteristic, reading.stage.as_ref());
            assert_eq!(found.unwrap(), r.record(), "{name}");
            assert_eq!((r.record().journal_entry(), r.record().stage()), (entry, reading.stage.as_ref()));
            assert!(reading.stage.is_some());
        }
    }
}

/// AC-1: one event with five results in the order of the stages, each value as typed.
#[test]
fn ac1_five_parts_give_five_results_in_one_event() {
    let mut p = project();
    let step = p.step("ac1");
    let (_, stored) = p.series(Principal::Human, &step).unwrap();
    assert_eq!(p.journal.len(), 1);
    let got: Vec<(&str, &str, EvaluationBasis)> = stored
        .iter()
        .map(|r| {
            let reading = r.reading();
            (
                reading.stage.as_ref().unwrap().as_str(),
                reading.value.untrusted_value().as_str(),
                r.record().evaluation_basis(),
            )
        })
        .collect();
    let direct = EvaluationBasis::DirectReading;
    let want = [("S1", "12.004mm"), ("S2", "12.006mm"), ("S3", "12.011mm"), ("S4", "12.002mm"), ("S5", "12.019mm")];
    assert_eq!(got, want.map(|(stage, value)| (stage, value, direct)));
}

/// REQ-005: 500 readings are taken, 501 are not. With the run, the stages and the values as long as they
/// may be, the event replays. An event that a replay would not read is not made at all.
#[test]
fn ac3_at_most_500_readings() {
    let mut p = project();
    let mut step = p.step("ac1");
    let long = |n: usize| format!("{n:0>MAX_RUN_ID_LEN$}");
    let run = long(0);
    p.stages.0.insert(run.clone(), (0..=MAX_SERIES).map(long).collect());
    // 64 bytes: the longest value.
    let value = |n: usize| text(&format!("{}=12.009{} mm", long(n), "0".repeat(55)));
    set(&mut step, "run", text(&run));
    set(&mut step, "values", CValue::Arr((0..=MAX_SERIES).map(value).collect()));
    let before = p.state();
    let refused = p.series_with(Principal::Human, &step, ids(MAX_SERIES + 1)).unwrap_err();
    assert_eq!((refused.code(), &refused), ("report.series_too_long", &SeriesError::TooLong(MAX_SERIES + 1)));
    assert_eq!(p.state(), before);

    set(&mut step, "values", CValue::Arr((0..MAX_SERIES).map(value).collect()));
    let (entered, stored) = p.series_with(Principal::Human, &step, ids(MAX_SERIES)).unwrap();
    assert_eq!(stored.len(), MAX_SERIES);
    let mut event = entered.event().unwrap().unwrap();
    let once = event.readings.clone();
    while event.canonical_bytes().is_ok_and(|bytes| bytes.len() <= MAX_EVENT_BYTES) {
        event.readings.extend(once.iter().cloned());
    }
    assert_eq!(event.canonical_bytes(), Err(EntryError::Event("longer than a replay reads")));
    let out = replay(&p.journal, p.env());
    assert_eq!((out.outcome, out.readings), (ReplayOutcome::Identical, p.readings));
}

/// AC-4: an agent and a script enter a series too, and every reading says who did.
#[test]
fn ac4_everybody_enters_a_series_and_it_says_who() {
    for (who, name) in [(Principal::Agent, "agent:Assistant 1"), (Principal::Script, "script:nightly")] {
        let mut p = project();
        let (_, readings) = p.series(who, &p.step("ac1")).unwrap();
        assert_eq!(readings.len(), 5);
        for r in &readings {
            assert_eq!(r.reading().operator.to_string(), name);
            assert_eq!(
                p.results
                    .get_stage(
                        Principal::Human,
                        &r.reading().run,
                        &r.reading().characteristic,
                        r.reading().stage.as_ref()
                    )
                    .unwrap(),
                r.record()
            );
        }
    }
}

/// A gauge cannot read a thread. That is said once for the series and not for each value.
#[test]
fn a_characteristic_that_no_gauge_reads_is_refused_once() {
    let mut p = project();
    let mut step = p.step("ac1");
    let id = st(&obj(&step["params"])["char"]).to_string();
    let created = read("rpt/balloon/char/steps.json");
    let created = arr(&obj(&created)["steps"]).iter().map(obj).find(|s| st(&s["name"]) == "diameter").unwrap();
    let mut event = String::from_utf8(to_canonical_bytes(&obj(&created["event"])["characteristic"]).unwrap()).unwrap();
    let thread = "019b15f5-f800-7cb5-88b4-5a89e2a09001";
    event = event.replace(&id, thread);
    let CValue::Obj(mut event) = parse(event.as_bytes()).unwrap() else { panic!("event") };
    let plain = format!(r#"{{"definition":{{}},"id":"{thread}","kind":{{"qif":"Thread"}}}}"#);
    event.insert("characteristic".into(), parse(plain.as_bytes()).unwrap());
    p.gdt.apply(&CharEvent::from_value(&CValue::Obj(event)).unwrap(), false).unwrap();
    set(&mut step, "char", text(thread));
    let refused = p.series(Principal::Human, &step).unwrap_err();
    assert_eq!(refused, SeriesError::Entry(EntryError::CharTypeUnsupported { kind: "Thread".to_string() }));
}

/// Each reading of a series needs an ID of its own.
#[test]
fn every_reading_has_a_new_id() {
    let mut p = project();
    let step = p.step("ac1");
    let before = p.state();
    let repeated = vec![ids(1)[0]; 5];
    for wrong in [ids(4), ids(6), repeated] {
        let refused = p.series_with(Principal::Human, &step, wrong).unwrap_err();
        assert_eq!(refused.code(), "report.store_invalid");
    }
    assert_eq!(p.state(), before);
}

/// All or nothing also when the stores have changed since the series was planned.
#[test]
fn a_series_is_committed_whole_or_not_at_all() {
    let p = project();
    let step = p.step("ac1");
    let stamp = |first: usize| SeriesStamp {
        ids: ids(first + 5).split_off(first),
        operator: p.operator.clone(),
        at: Utc::parse(st(&step["at"])).unwrap(),
    };
    let plan = |params: &CValue, first: usize, dry_run: bool| {
        execute_series(&p.readings, &p.results, p.env(), stamp(first), params, dry_run).unwrap()
    };
    let (late, dry) = (plan(&step["params"], 0, false), plan(&step["params"], 0, true));
    let mut last = step.clone();
    set(&mut last, "values", CValue::Arr(vec![text("S5=12.019mm")]));
    let last = {
        let mut stamp = stamp(5);
        stamp.ids.truncate(1);
        execute_series(&p.readings, &p.results, p.env(), stamp, &last["params"], false).unwrap()
    };
    let (mut readings, mut results) = (ReadingStore::new(), ResultStore::new());
    let refused = commit_series(&mut readings, &mut results, &dry, Digest::TOMBSTONE).map(<[Reading]>::len);
    assert_eq!(refused, Err(EntryError::BadParams("a dry run")));

    // S5 is there by now.
    commit_series(&mut readings, &mut results, &last, Digest::TOMBSTONE).unwrap();
    let before = (readings.clone(), results.len());
    assert!(commit_series(&mut readings, &mut results, &late, Digest::TOMBSTONE).is_err());
    assert_eq!((readings.clone(), results.len()), before);
    // Nor with the ID of a reading that is there.
    let mut no_results = ResultStore::new();
    assert!(commit_series(&mut readings, &mut no_results, &last, Digest::TOMBSTONE).is_err());
    assert_eq!((&readings, no_results.len()), (&before.0, 0));
}

/// Voiding takes back one part only, and the list has all readings with their stage.
#[test]
fn one_part_can_be_measured_again() {
    let mut p = project();
    p.up_to("s3_again");
    let of_s3: Vec<&Reading> = p
        .readings
        .readings()
        .iter()
        .filter(|r| r.reading().stage.as_ref().is_some_and(|s| s.as_str() == "S3"))
        .collect();
    assert_eq!(of_s3.iter().map(|r| r.void().is_some()).collect::<Vec<_>>(), [true, false]);
    let listed = execute_list(&p.readings, &params(&[("run", "r1")])).unwrap();
    let schema = Compiled::compile(&command_defs().unwrap()[2].result_schema).unwrap();
    assert!(schema.evaluate(&listed, &NoHooks).is_ok());
    let stage = |r: &CValue| obj(r).get("stage").map(|s| st(s).to_string());
    let stages: Vec<Option<String>> = arr(&obj(&listed)["readings"]).iter().map(stage).collect();
    let name = |s: &str| Some(s.to_string());
    // By characteristic, of which the profile has two, and then as entered.
    let diameter = ["S1", "S2", "S3", "S4", "S5", "S3"].map(name);
    assert_eq!(stages.len(), 8);
    assert!(stages.windows(6).any(|w| w == diameter), "{stages:?}");
}

/// The text of the error names the first five failures and counts the rest.
#[test]
fn the_error_names_what_to_correct() {
    let mut p = project();
    let step = p.step("every_fault");
    let refused = p.series(Principal::Human, &step).unwrap_err();
    assert_eq!(refused.failures().len(), 8);
    let shown = refused.to_string();
    assert!(shown.starts_with("report.series_invalid: [0] report.reading_invalid"), "{shown}");
    assert!(shown.contains("; [1] report.stage_not_in_run; [3] report.stage_repeated; [4] "), "{shown}");
    assert!(shown.ends_with("; and 3 more"), "{shown}");
}

/// AC-5: the journal runs again to the same events, records and stores; a changed one does not.
#[test]
fn ac5_the_journal_replays() {
    let mut p = project();
    p.up_to("s3_once_more");
    assert_eq!(p.journal.len(), 7);
    let out = replay(&p.journal, p.env());
    assert_eq!((out.outcome, out.steps.len()), (ReplayOutcome::Identical, 7));
    assert_eq!(out.readings, p.readings);
    for r in p.readings.readings() {
        let (run, ch, stage) = (&r.reading().run, &r.reading().characteristic, r.reading().stage.as_ref());
        let get = |s: &ResultStore| s.get_stage(Principal::Human, run, ch, stage).cloned();
        assert_eq!(get(&out.results), get(&p.results));
    }

    let first = String::from_utf8(p.journal[0].event.clone()).unwrap();
    let cut = |from: &str, to: &str| {
        assert!(first.contains(from), "{from}");
        first.replacen(from, to, 1)
    };
    let CValue::Obj(whole) = parse(first.as_bytes()).unwrap() else { panic!("event") };
    let with = |readings: Vec<CValue>| {
        let mut m = whole.clone();
        m.insert("readings".into(), CValue::Arr(readings));
        String::from_utf8(to_canonical_bytes(&CValue::Obj(m)).unwrap()).unwrap()
    };
    let mut turned = arr(&whole["readings"]).to_vec();
    turned.reverse();
    for changed in [
        cut("12.006mm", "12.007mm"),
        cut("\"stage\":\"S2\"", "\"stage\":\"S1\""),
        cut("\"stage\":\"S2\"", "\"stage\":\"S7\""),
        cut("\"stage\":\"S2\",", ""),
        cut("\"run\":\"r1\"", "\"run\":\"r2\""),
        cut("human:inspector-7", "human:inspector-8"),
        cut("\"note\":null", "\"note\":{\"text\":\"x\",\"untrusted\":true}"),
        cut("\"kind\":\"report.enter_series_reading@1\"", "\"kind\":\"report.enter_reading@1\""),
        cut("\"readings\":[", "\"more\":null,\"readings\":["),
        with(Vec::new()),
    ] {
        let mut journal = p.journal.clone();
        journal[0].event = changed.clone().into_bytes();
        let out = replay(&journal, p.env());
        assert_eq!(out.steps, [ReplayOutcome::Divergent], "{changed}");
    }
    // Another order is another event, which replays as itself.
    let mut journal = p.journal.clone();
    journal.truncate(1);
    journal[0].event = with(turned).into_bytes();
    assert_eq!(replay(&journal, p.env()).outcome, ReplayOutcome::Identical);
}
