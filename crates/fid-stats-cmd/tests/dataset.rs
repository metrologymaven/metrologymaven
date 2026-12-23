//! RPT.STATS: exercise the project/caller boundary on both wire formats.
#![allow(clippy::unwrap_used, clippy::panic)]
use fid_canon::{parse, CValue};
use fid_stats_cmd::{
    dataset::{
        auto_exclusion, Candidate, CatalogSnapshot, CatalogStatus, Column, DataError, ExclusionReason, Reading,
        Snapshot,
    },
    definition::{DataSetDef, DefinitionStore},
    dispatch::{StatsSession, WriteContext, MAX_REQUEST},
};
use fid_types::Digest;

const ID: &str = "019b0000-0000-7000-8000-000000000001";
const WRITER: Option<WriteContext<'static>> = Some(WriteContext { principal: "operator", new_id: ID });
const VALUES: &str = include_str!("../../../fixtures/rpt/stats/three_part_run/values.csv");
const GOLD: &str = include_str!("../../../fixtures/rpt/stats/three_part_run.dsdigest");

fn attr<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("not an object for {key}") };
    o.get(key).unwrap()
}
fn rows<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Arr(items) = attr(v, key) else { panic!("not an array: {key}") };
    items
}
fn text(s: &str) -> CValue {
    CValue::Str(s.into())
}

fn sample() -> Snapshot {
    let mut s = Snapshot::default();
    s.project.heads.insert("P".into(), Digest::from_bytes([7; 32]));
    for row in VALUES.lines().skip(1) {
        let fields: Vec<_> = row.split(',').collect();
        let &[rid, run, seq, id, value, outcome] = fields.as_slice() else { panic!("bad sample") };
        s.runs.insert(run.into());
        s.project.columns.insert(id.into(), Column::new(id, "length", "mm"));
        let mut c = Candidate::new(id, Reading::new(rid, "P", run, value.parse().unwrap(), "length", "mm"));
        c.part_sequence = Some(seq.parse().unwrap());
        c.run_time = c.part_sequence.map(|i| 1000 - i);
        c.stage = Some("S".into());
        c.stage_position = Some(1);
        c.outcome = outcome.into();
        s.project.records.push(c);
    }
    s.stages.insert("S".into());
    s
}

fn saved(s: &Snapshot) -> StatsSession {
    let mut session = StatsSession::default();
    let result = session
        .invoke_cli(
            s,
            &["save-dataset", "--name", "bore trend", "--runs", "all", "--order", "part-sequence", "--json"],
            WRITER,
        )
        .unwrap();
    assert_eq!(attr(&parse(&result).unwrap(), "id"), &text(ID));
    session
}

fn inline(s: &str) -> DataSetDef {
    DataSetDef::parse(&parse(s.as_bytes()).unwrap()).unwrap()
}

#[test]
fn exclusion_fixture_covers_every_reason_and_precedence() {
    let CValue::Arr(cases) = parse(include_bytes!("../../../fixtures/rpt/stats/exclusion_cases.json")).unwrap() else {
        panic!("cases")
    };
    for case in cases {
        let CValue::Arr(parts) = case else { panic!("case") };
        let [name, CValue::Arr(flags), expected] = parts.as_slice() else { panic!("fixture shape") };
        let mut c = Candidate::new("c", Reading::new("rid", "p", "r", 1., "length", "mm"));
        for flag in flags {
            let CValue::Str(f) = flag else { panic!("flag") };
            match f.as_str() {
                "UNAVAILABLE" => c.catalog_status = Some(CatalogStatus::Unavailable),
                "STALE" => c.catalog_status = Some(CatalogStatus::Stale),
                "VOIDED" => c.voided = true,
                "NO_VALUE" => c.value = None,
                "UNIT_MISMATCH" => c.unit = "inch".into(),
                "LIMITS_NOT_COMPARABLE" => c.not_comparable = true,
                "NOT_DECIDABLE" => c.outcome = f.clone(),
                "MISSING_ORDER_KEY" => c.order_key = None,
                _ => panic!("unknown fixture flag"),
            }
        }
        assert_eq!(auto_exclusion(&c).map_or(CValue::Null, |r| text(r.as_str())), *expected, "{name:?}");
    }
}

#[test]
fn materialisation_matches_independent_digest_and_reversible_journal() {
    let mut s = sample();
    let mut session = saved(&s);
    let original = session.read(&s, ID).unwrap();
    let head = s.project.heads.clone();
    let before = s.project.records.clone();
    let result = session
        .invoke_cli(
            &s,
            &["exclude-dataset", "--dataset", ID, "--record", "rec-1-2", "--reason", "fixture moved", "--json"],
            WRITER,
        )
        .unwrap();
    let command = &["compute-dataset", "--dataset", ID, "--json"];
    let wire = session.invoke_cli(&s, command, None).unwrap();
    let params = format!(r#"{{"dataset":"{ID}"}}"#);
    assert_eq!(wire, session.invoke_mcp(&s, "stats_compute_dataset", params.as_bytes(), None).unwrap());
    let computed = parse(&wire).unwrap();
    assert_eq!(attr(&computed, "def_digest"), attr(&parse(&result).unwrap(), "def_digest"));
    assert_eq!(attr(&computed, "digest"), &text(GOLD.trim()));
    let cols = rows(&computed, "chars");
    assert_eq!(cols.len(), 5);
    for col in cols {
        let used = rows(col, "entries");
        assert_eq!(used.len() + rows(col, "excluded").len(), 3);
        assert!(used.windows(2).all(|pair| {
            let (CValue::Str(a), CValue::Str(b)) = (attr(&pair[0], "record"), attr(&pair[1], "record")) else {
                return false;
            };
            a < b
        }));
    }
    for (idx, reason) in [(1, "USER"), (4, "NOT_DECIDABLE")] {
        assert_eq!(attr(&rows(&cols[idx], "excluded")[0], "reason"), &text(reason));
    }
    assert_eq!(s.project.heads, head);
    assert_eq!(s.project.records, before);
    s.project.records.reverse();
    assert_eq!(session.invoke_cli(&s, command, None).unwrap(), wire);
    let i = s.project.records.iter().position(|c| c.record == "rec-1-2").unwrap();
    s.project.records[i].voided = true;
    let reinclude = &["reinclude-dataset", "--dataset", ID, "--record", "rec-1-2"];
    assert_eq!(session.read(&s, ID).unwrap().chars[1].excluded, vec![("rec-1-2".into(), ExclusionReason::Voided)]);
    assert_eq!(session.invoke_cli(&s, reinclude, WRITER).unwrap_err().code, "stats.auto_excluded");
    assert_eq!(session.definitions.journal().len(), 2);
    s.project.records[i].voided = false;
    session.invoke_cli(&s, reinclude, WRITER).unwrap();
    assert_eq!(session.read(&s, ID).unwrap(), original);
    assert_eq!(session.definitions.journal().len(), 3);
    assert_eq!(DefinitionStore::replay(session.definitions.journal(), &s).unwrap(), session.definitions);
}

#[test]
fn stage_order_then_time_and_record_id_break_ties() {
    let mut s = sample();
    s.project.records.clear();
    for line in include_str!("../../../fixtures/rpt/stats/order_ties/records.csv").lines().skip(1) {
        let fields: Vec<_> = line.split(',').collect();
        let mut c = Candidate::new("C1", Reading::new(fields[2], "P", fields[0], 1., "length", "mm"));
        s.runs.insert(fields[0].into());
        c.run_time = Some(fields[1].parse().unwrap());
        c.stage = Some("S".into());
        c.stage_position = Some(if fields[0] == "r1" { 1 } else { 2 });
        s.project.records.push(c);
    }
    let timed = inline(r#"{"name":"ties","source":{"runs":"all"},"chars":["C1"],"order":"run-time"}"#);
    let set = s.materialise(&timed, 4).unwrap();
    assert_eq!(set.chars[0].entries.iter().map(|r| r.piece.1.as_str()).collect::<Vec<_>>(), ["r4", "r2", "r3", "r1"]);
    let staged =
        inline(r#"{"name":"two","source":{"runs":["r1","r4"],"stages":["S"]},"chars":["C1"],"order":"stage"}"#);
    assert_eq!(s.materialise(&staged, 2).unwrap().chars[0].entries[0].piece.1, "r1");
    s.project.records[0].run_time = None;
    assert_eq!(s.materialise(&staged, 2).unwrap().chars[0].excluded[0].1, ExclusionReason::MissingOrderKey);
}

#[test]
fn catalog_records_both_heads_and_snapshot_even_when_stale() {
    let mut s = Snapshot::default();
    let mut catalog = CatalogSnapshot { id: "snapshot-8".into(), source: Default::default() };
    catalog.source.columns.insert("C1".into(), Column::new("C1", "length", "mm"));
    for (i, row) in
        include_str!("../../../fixtures/rpt/stats/catalog_two_projects/records.csv").lines().skip(1).enumerate()
    {
        let r: Vec<_> = row.split(',').collect();
        catalog.source.heads.entry(r[0].into()).or_insert(Digest::from_bytes([i as u8; 32]));
        let mut c = Candidate::new("C1", Reading::new(r[2], r[0], r[1], i as f64, "length", "mm"));
        c.catalog_status = Some(if r[3] == "STALE" { CatalogStatus::Stale } else { CatalogStatus::Current });
        c.run_time = Some(i as i64);
        catalog.source.records.push(c);
    }
    s.catalogs.insert("saved".into(), catalog);
    let query = r#"{"name":"cross","source":{"query":"saved"},"chars":["C1"],"order":"run-time"}"#;
    let set = s.materialise(&inline(query), 3).unwrap();
    assert_eq!(set.sources.len(), 2);
    assert_eq!(set.catalog_snapshot.as_deref(), Some("snapshot-8"));
    assert_eq!(set.chars[0].excluded, vec![("second".into(), ExclusionReason::Stale)]);
    let wire = StatsSession::default()
        .invoke_mcp(&s, "stats_compute_dataset", format!(r#"{{"def":{query}}}"#).as_bytes(), None)
        .unwrap();
    assert_eq!(attr(&parse(&wire).unwrap(), "digest"), &text(set.digest.as_str()));
    s.catalogs.get_mut("saved").unwrap().source.records[0].catalog_status = None;
    assert!(matches!(s.materialise(&inline(query), 3), Err(DataError::InvalidSource("catalog_status"))));
}

#[test]
fn mixed_dimensions_and_invalid_decisions_fail_before_summary() {
    let mut s = sample();
    let mut session = saved(&s);
    s.project.records.clear();
    for row in include_str!("../../../fixtures/rpt/stats/mixed_units/values.csv").lines().skip(1) {
        let f: Vec<_> = row.split(',').collect();
        let mut c = Candidate::new("C1", Reading::new(f[0], "P", f[1], f[4].parse().unwrap(), f[2], f[3]));
        c.part_sequence = Some(1);
        s.project.records.push(c);
    }
    let cmd = &["compute-summary", "--dataset", ID];
    let err = session.invoke_cli(&s, cmd, None).unwrap_err();
    assert_eq!(err.code, "stats.mixed_units");
    assert!(err.detail.contains("C1"));
    s.project.records[1].voided = true;
    session.invoke_cli(&s, cmd, None).unwrap();
    s.project.records[0].outcome = "UNKNOWN".into();
    assert_eq!(session.invoke_cli(&s, cmd, None).unwrap_err().code, "stats.dataset_invalid");
    assert_eq!(session.definitions.journal().len(), 1);
}

#[test]
fn reference_checks_the_run_index_even_when_a_run_has_no_records() {
    let mut s = sample();
    let mut session = saved(&s);
    s.runs.insert("empty".into());
    let mut compare = |reference: &str| {
        session.invoke_cli(
            &s,
            &["compare-reference", "--dataset", ID, "--piece", "P/r1", "--reference", reference],
            None,
        )
    };
    assert_eq!(compare("P/r2").unwrap(), compare("r2").unwrap());
    let result = parse(&compare("P/empty").unwrap()).unwrap();
    assert!(rows(&result, "rows").iter().all(|row| attr(row, "status") == &text("MISSING_IN_B")));
    for id in ["other/r2", "missing", "P/r2/extra"] {
        assert_eq!(compare(id).unwrap_err().code, "stats.run_not_found");
    }
}

#[test]
fn materialisation_limits_and_validation_fail_closed() {
    let mut s = sample();
    let session = saved(&s);
    let def = session.definitions.get(ID).unwrap();
    assert!(matches!(s.materialise(def, 10), Err(DataError::TooLarge)));
    s.project.records[0].value = Some(f64::NAN);
    let e = session.read(&s, ID).unwrap_err();
    assert_eq!(e.code, "stats.non_finite");
    assert!(e.detail.contains("rec-3-1"));
    s.project.records[0].value = Some(31.);
    s.project.records[0].kind = "angle".into();
    let e = session.read(&s, ID).unwrap_err();
    assert_eq!(e.code, "stats.mixed_units");
    assert!(e.detail.contains("C1"));
    s.project.records[0].kind = "length".into();
    s.project.records[0].record = "019b0000-0000-7000-8000-00000000000B".into();
    assert_eq!(session.read(&s, ID).unwrap_err().code, "stats.dataset_invalid");
    s.project.records[0].record = "rec-3-1".into();
    let same = s.project.records[0].clone();
    s.project.records.push(same);
    assert_eq!(session.read(&s, ID).unwrap_err().code, "stats.dataset_invalid");
}

#[test]
fn all_reads_share_a_single_definition_and_never_append_an_event() {
    let s = sample();
    let mut session = saved(&s);
    let list = parse(&session.invoke_cli(&s, &["list-dataset", "--json"], None).unwrap()).unwrap();
    assert_eq!(attr(&rows(&list, "datasets")[0], "id"), &text(ID));
    let summary = parse(&session.invoke_cli(&s, &["compute-summary", "--dataset", ID], None).unwrap()).unwrap();
    let summaries = rows(&summary, "summaries");
    assert_eq!(summaries.len(), 5);
    assert_eq!(attr(&summaries[0], "n"), &CValue::Num(3.));
    assert_eq!(attr(&summaries[4], "n"), &CValue::Num(2.));
    assert_eq!(attr(&summaries[4], "mean"), &CValue::Num(52.));
    let indices = parse(&session.invoke_cli(&s, &["compute-capability", "--dataset", ID], None).unwrap()).unwrap();
    assert_eq!(attr(&rows(&indices, "indices")[0], "status"), &text("NO_TOLERANCE"));
    let step = parse(
        &session
            .invoke_cli(&s, &["step-dataset", "--dataset", ID, "--current", "P/r1", "--move", "next"], None)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(attr(&step, "piece"), &text("P/r2"));
    let pairs = parse(
        &session.invoke_cli(&s, &["compare-parts", "--dataset", ID, "--a", "P/r1", "--b", "P/r2"], None).unwrap(),
    )
    .unwrap();
    assert_eq!(attr(&rows(&pairs, "rows")[4], "status"), &text("MISSING_IN_B"));
    let other = parse(
        &session
            .invoke_cli(&s, &["compare-reference", "--dataset", ID, "--piece", "P/r1", "--reference", "r2"], None)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(rows(&pairs, "rows"), rows(&other, "rows"));
    assert_eq!(session.definitions.journal().len(), 1);
    assert!(session.frozen.journal().is_empty());
}

#[test]
fn control_limits_can_be_frozen_against_exactly_the_previewed_dataset() {
    let s = sample();
    let mut session = saved(&s);
    let request = format!(r#"{{"dataset":"{ID}","char":"C1","chart":"imr","min_subgroups":3}}"#);
    let preview = session.invoke_mcp(&s, "stats_compute_limits", request.as_bytes(), None).unwrap();
    let expected = fid_canon::digest_bytes(&preview).to_string();
    let ctx = Some(WriteContext { principal: "operator", new_id: "019b0000-0000-7000-8000-000000000002" });
    let args = &[
        "freeze-limits",
        "--dataset",
        ID,
        "--char",
        "C1",
        "--chart",
        "imr",
        "--min-subgroups",
        "3",
        "--expect",
        &expected,
        "--json",
    ];
    let mut changed = s.clone();
    changed.project.records[0].value = Some(14.);
    assert_eq!(session.invoke_cli(&changed, args, ctx).unwrap_err().code, "stats.limits_changed");
    assert!(session.frozen.journal().is_empty());
    let frozen = parse(&session.invoke_cli(&s, args, ctx).unwrap()).unwrap();
    assert_eq!(attr(&frozen, "limits_digest"), &text(&expected));
    session.invoke_mcp(&s, "stats_unfreeze_limits", br#"{"char":"C1","chart":"imr"}"#, ctx).unwrap();
    assert_eq!(session.frozen.journal().len(), 2);
    let materialised = session.read(&s, ID).unwrap();
    let replay =
        fid_stats_cmd::freeze::FrozenStore::replay_exact(&materialised.reader(ID), session.frozen.journal()).unwrap();
    assert_eq!(replay.journal(), session.frozen.journal());
}

#[test]
fn no_untrusted_parameter_can_create_a_write_context() {
    let s = sample();
    let mut session = saved(&s);
    let before = session.definitions.clone();
    let cmd = &["exclude-dataset", "--dataset", ID, "--record", "rec-1-1", "--reason", "why"];
    assert_eq!(session.invoke_cli(&s, cmd, None).unwrap_err().code, "stats.write_context_required");
    for body in [r#"{"principal":"other"}"#, r#"{"dataset":1,"dataset":2}"#, r#"{"random":null}"#] {
        assert!(session.invoke_mcp(&s, "stats_exclude_dataset", body.as_bytes(), WRITER).is_err());
    }
    assert!(session.invoke_mcp(&s, "stats_list_dataset", &vec![b' '; MAX_REQUEST + 1], None).is_err());
    assert_eq!(
        session
            .invoke_cli(&s, &["exclude-dataset", "--dataset", ID, "--record", "rec-1-1", "--reason", " "], WRITER)
            .unwrap_err()
            .code,
        "stats.exclusion_reason_required"
    );
    assert_eq!(
        session
            .invoke_cli(&s, &["exclude-dataset", "--dataset", ID, "--record", "unknown", "--reason", "lost"], WRITER)
            .unwrap_err()
            .code,
        "stats.record_not_in_dataset"
    );
    assert_eq!(session.definitions, before);
}

#[test]
fn records_that_no_selection_reaches_are_refused_or_listed() {
    let mut s = sample();
    let staged =
        inline(r#"{"name":"staged","source":{"runs":"all","stages":["S"]},"chars":["C1"],"order":"run-time"}"#);
    let all = s.materialise(&staged, 100).unwrap();
    assert!(all.without_stage.is_empty());
    assert!(!format!("{:?}", all.to_json()).contains("without_stage"));
    for c in &mut s.project.records {
        if c.record == "rec-2-1" || c.record == "rec-2-2" {
            c.stage = None;
        }
    }
    // rec-2-2 is of C2, which the definition does not select.
    let set = s.materialise(&staged, 100).unwrap();
    assert_eq!(set.without_stage, ["rec-2-1"]);
    assert_eq!(set.chars[0].entries.len() + set.chars[0].excluded.len() + 1, all.chars[0].entries.len());
    assert_eq!(rows(&set.to_json(), "without_stage"), [text("rec-2-1")]);

    s.project.columns.remove("C5");
    let error = s.materialise(&staged, 100).unwrap_err();
    assert_eq!(error.code(), "stats.dataset_invalid");
    assert!(error.to_string().contains("-5"), "{error}");
}
