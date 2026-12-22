//! RPT.STATS.DSET.DEF and the user commands of RPT.STATS.DSET.EXCL.
#![allow(non_snake_case)] // AC names use a double underscore before their criterion number.
use fid_canon::{parse, CValue};
use fid_stats_cmd::dataset::{Candidate, CatalogSnapshot, Column, ExclusionReason, Reading, Snapshot};
use fid_stats_cmd::definition::{
    CharSelection, DataSetDef, DataSetSource, DefError, DefinitionStore, RunSelection, UserExclusion,
};
use fid_stats_cmd::dispatch::{StatsSession, WriteContext};
use fid_types::Digest;

type Test = Result<(), Box<dyn std::error::Error>>;
const A: &str = "01932ce1-0a01-7000-8000-00000000000a";
const B: &str = "01932ce1-0a02-7000-8000-00000000000b";
const C: &str = "01932ce1-0a03-7000-8000-00000000000c";
const MISSING: &str = "00000000-0000-7000-8000-000000000000";
const RUN: &str = include_str!("../../../fixtures/rpt/stats/three_part_run/values.csv");
const REQUEST: &[u8] = br#"{"name":"bore trend","source":{"runs":"all"},"order":"part-sequence"}"#;
const REFERENCE: &str = "sha256:1f24a5ab1d80ec317f9afeb28994ae7bf3945887be44a1832ed9973150e7facc";

fn fixture() -> Result<Snapshot, Box<dyn std::error::Error>> {
    let mut snapshot = Snapshot::default();
    let journal_head = Digest::from_bytes(fid_canon::digest_bytes(RUN.as_bytes()).0);
    snapshot.project.heads.insert("P".into(), journal_head);
    snapshot.stages.insert("inspection".into());
    for line in RUN.lines().skip(1) {
        let fields: Vec<_> = line.split(',').collect();
        let &[record, run, part, characteristic, value, outcome] = fields.as_slice() else {
            return Err("bad three-part fixture".into());
        };
        snapshot.runs.insert(run.into());
        snapshot
            .project
            .columns
            .entry(characteristic.into())
            .or_insert_with(|| Column::new(characteristic, "length", "mm"));
        let reading = Reading::new(record, "P", run, value.parse()?, "length", "mm");
        let mut candidate = Candidate::new(characteristic, reading);
        candidate.part_sequence = Some(part.parse()?);
        candidate.outcome = outcome.into();
        candidate.stage = Some("inspection".into());
        snapshot.project.records.push(candidate);
    }
    snapshot.catalogs.insert("q".into(), CatalogSnapshot { id: "snapshot".into(), source: Default::default() });
    Ok(snapshot)
}

fn requested() -> Result<DataSetDef, Box<dyn std::error::Error>> {
    Ok(DataSetDef::parse(&parse(REQUEST)?)?)
}

fn saved() -> Result<DefinitionStore, Box<dyn std::error::Error>> {
    let mut store = DefinitionStore::default();
    store.save(requested()?, &fixture()?, A, "operator")?;
    Ok(store)
}

#[test]
fn ac_rpt_stats_dset_def__1() -> Test {
    let mut session = StatsSession::default();
    let snapshot = fixture()?;
    let args = ["save-dataset", "--name", "bore trend", "--runs", "all", "--order", "part-sequence", "--json"];
    let result = session.invoke_cli(&snapshot, &args, Some(WriteContext { principal: "operator", new_id: A }))?;
    let taken = r#"[{"option":"chars","value":"all","reason":"every characteristic that has results"},
        {"option":"rows_are","value":null,"reason":"no file leaves open whether its values are of several pieces"}]"#;
    let saved = format!(r#"{{"id":"{A}","def_digest":"{REFERENCE}","defaults":{taken}}}"#);
    assert_eq!(parse(&result)?, parse(saved.as_bytes())?);
    let list = session.invoke_cli(&snapshot, &["list-dataset", "--json"], None)?;
    assert_eq!(list, session.invoke_mcp(&snapshot, "stats_list_dataset", b"{}", None)?);
    let store = session.definitions;
    let def = store.get(A)?;
    assert_eq!(def.id, A);
    assert_eq!(def.digest()?.as_str(), REFERENCE);
    assert_eq!(DataSetDef::parse(&def.to_value())?, *def);
    assert_eq!(parse(&list)?, parse(format!(
        r#"{{"datasets":[{{"id":"{A}","name":"bore trend","source_kind":"project","def_digest":"{REFERENCE}"}}]}}"#
    ).as_bytes())?);
    let [event] = store.journal() else { return Err("expected one save".into()) };
    assert_eq!(event.command(), "stats.save_dataset@1");
    assert_eq!(event.def_digest, def.digest()?);
    Ok(())
}

#[test]
fn ac_rpt_stats_dset_def__2() -> Test {
    let mut store = saved()?;
    let def = store.get(A)?.clone();
    store.save(def.clone(), &fixture()?, B, "operator")?;
    assert_eq!(store.get(A)?, &def);
    assert_eq!(store.get(B), Err(DefError::NotFound));
    store.exclude(A, "rec-1-2", "fixture moved", "operator")?;
    let excluded = store.get(A)?.clone();
    // Editing a stale copy cannot remove a later user exclusion.
    store.save(def, &fixture()?, B, "operator")?;
    assert_eq!(store.get(A)?, &excluded);
    Ok(())
}

#[test]
fn ac_rpt_stats_dset_def__3() -> Test {
    let mut store = saved()?;
    store.exclude(A, "rec-3-1", "part removed", "inspector")?;
    store.exclude(A, "rec-1-2", "fixture moved", "operator")?;
    let mut def = store.get(A)?.clone();
    let expected = "sha256:bab18e73d5e4b779c8384a397c767cf6333f96206e424ff470ceb89696bd5bbc";
    assert_eq!(def.digest()?.as_str(), expected);
    def.user_exclusions.reverse();
    assert_eq!(def.digest()?.as_str(), expected);
    def.chars = CharSelection::List(vec!["C2".into(), "C3".into()]);
    let digest = def.digest()?;
    def.chars = CharSelection::List(vec!["C3".into(), "C2".into()]);
    assert_ne!(def.digest()?, digest);
    Ok(())
}

#[test]
fn ac_rpt_stats_dset_def__4() -> Test {
    let mut store = DefinitionStore::default();
    for field in ["source.runs", "source.stages", "source.query", "chars"] {
        let mut def = requested()?;
        let missing = vec![MISSING.into()];
        match field {
            "source.runs" => def.source = DataSetSource::Project { runs: RunSelection::List(missing), stages: None },
            "source.stages" => def.source = DataSetSource::Project { runs: RunSelection::All, stages: Some(missing) },
            "source.query" => def.source = DataSetSource::Catalog { query: MISSING.into() },
            _ => def.chars = CharSelection::List(missing),
        }
        let error = DefError::Invalid { field, id: MISSING.into() };
        assert_eq!(error.code(), "stats.dataset_invalid");
        assert_eq!(store.save(def, &fixture()?, A, "operator"), Err(error));
        assert_eq!(store, DefinitionStore::default());
    }
    Ok(())
}

#[test]
fn ac_rpt_stats_dset_def__5() -> Test {
    let store = saved()?;
    assert_eq!(DefinitionStore::replay(store.journal(), &fixture()?)?, store);
    Ok(())
}

#[test]
fn ac_rpt_stats_dset_excl__2() -> Test {
    let mut store = saved()?;
    let snapshot = fixture()?;
    let before = snapshot.materialise(store.get(A)?, 15)?;
    assert_eq!(snapshot.record_reason(store.get(A)?, "rec-1-2")?, None);
    store.exclude(A, "rec-1-2", "fixture moved", "operator")?;
    let [_, event] = store.journal() else { return Err("expected one exclusion".into()) };
    assert_eq!(event.command(), "stats.exclude_dataset@1");
    let expected = UserExclusion { record: "rec-1-2".into(), reason: "fixture moved".into(), by: "operator".into() };
    assert_eq!(store.get(A)?.user_exclusions, [expected]);
    assert_eq!(event.def_digest, store.get(A)?.digest()?);
    let after = snapshot.materialise(store.get(A)?, 15)?;
    assert_ne!(before.digest, after.digest);
    assert_eq!(before.sources, after.sources);
    let column = after.chars.iter().find(|c| c.characteristic == "C2").ok_or("missing C2")?;
    assert_eq!(column.excluded, [("rec-1-2".to_string(), ExclusionReason::User)]);
    assert_eq!(snapshot.materialise(&requested()?, 15)?.chars, before.chars);
    Ok(())
}

#[test]
fn ac_rpt_stats_dset_excl__3() -> Test {
    let mut store = saved()?;
    store.exclude(A, "rec-1-2", "fixture moved", "operator")?;
    store.reinclude(A, "rec-1-2", None, "operator")?;
    assert!(store.get(A)?.user_exclusions.is_empty());
    assert_eq!(store.get(A)?.digest()?.as_str(), REFERENCE);
    let previous = store.clone();
    assert_eq!(store.reinclude(A, "rec-1-2", None, "operator"), Err(DefError::NotExcluded));
    assert_eq!(store, previous);
    Ok(())
}

#[test]
fn ac_rpt_stats_dset_excl__4() -> Test {
    let mut store = saved()?;
    let previous = store.clone();
    for reason in ["", "   ", "\u{2003}", "\u{202e}bidi", &"π".repeat(501)] {
        assert_eq!(store.exclude(A, "rec-1-2", reason, "operator"), Err(DefError::ReasonRequired));
        assert_eq!(store, previous);
    }
    store.exclude(A, "rec-1-2", &"π".repeat(500), "operator")?;
    Ok(())
}

#[test]
fn ac_rpt_stats_dset_excl__5() -> Test {
    let mut store = saved()?;
    for also_user in [false, true] {
        if also_user {
            store.exclude(A, "rec-1-2", "fixture moved", "operator")?;
        }
        let previous = store.clone();
        let err = DefError::AutoExcluded(ExclusionReason::Voided);
        assert!(err.to_string().contains("VOIDED"));
        assert_eq!(store.reinclude(A, "rec-1-2", Some(ExclusionReason::Voided), "operator"), Err(err));
        assert_eq!(store, previous);
    }
    Ok(())
}

#[test]
fn ac_rpt_stats_dset_excl__6() -> Test {
    let mut store = saved()?;
    store.exclude(A, "rec-1-2", "fixture moved", "operator")?;
    store.save(store.get(A)?.clone(), &fixture()?, B, "inspector")?;
    store.reinclude(A, "rec-1-2", None, "inspector")?;
    assert_eq!(DefinitionStore::replay(store.journal(), &fixture()?)?, store);
    let mut events = store.journal().to_vec();
    let [_, exclude, _, reinclude] = events.as_mut_slice() else { return Err("wrong journal size".into()) };
    assert_eq!(reinclude.command(), "stats.reinclude_dataset@1");
    exclude.def_digest = Digest::TOMBSTONE;
    assert_eq!(DefinitionStore::replay(&events, &fixture()?), Err(DefError::ReplayMismatch));
    Ok(())
}

#[test]
fn sorted_by_name_then_id_and_catalog_source() -> Test {
    let mut store = DefinitionStore::default();
    let mut catalog = requested()?;
    catalog.name = "all bores".into();
    catalog.source = DataSetSource::Catalog { query: "q".into() };
    store.save(requested()?, &fixture()?, B, "operator")?;
    store.save(requested()?, &fixture()?, A, "operator")?;
    store.save(catalog, &fixture()?, C, "operator")?;
    let CValue::Obj(result) = store.list()? else { return Err("object".into()) };
    let Some(CValue::Arr(rows)) = result.get("datasets") else { return Err("array".into()) };
    assert_eq!(rows.len(), 3);
    for (row, (id, kind)) in rows.iter().zip([(C, "catalog"), (A, "project"), (B, "project")]) {
        let CValue::Obj(o) = row else { return Err("summary".into()) };
        assert_eq!(o.get("id"), Some(&CValue::Str(id.into())));
        assert_eq!(o.get("source_kind"), Some(&CValue::Str(kind.into())));
    }
    Ok(())
}

#[test]
fn references_use_the_selected_source_and_save_cannot_forge_a_principal() -> Test {
    let snapshot = fixture()?;
    let raw =
        br#"{"name":"X","source":{"runs":["r1","r2"],"stages":["inspection"]},"chars":["C1"],"order":"run-time"}"#;
    let mut def = DataSetDef::parse(&parse(raw)?)?;
    def.validate(&snapshot)?;
    assert_eq!(DataSetDef::parse(&def.to_value())?, def);
    // C1 exists in the project but not in q.
    def.source = DataSetSource::Catalog { query: "q".into() };
    assert_eq!(def.validate(&snapshot), Err(DefError::Invalid { field: "chars", id: "C1".into() }));
    let mut store = saved()?;
    let mut forged = store.get(A)?.clone();
    forged.user_exclusions.push(UserExclusion {
        record: "rec-1-2".into(),
        reason: "missing".into(),
        by: "inspector".into(),
    });
    store.save(forged.clone(), &snapshot, B, "operator")?;
    assert!(store.get(A)?.user_exclusions.is_empty());
    forged.id.clear();
    let previous = store.clone();
    assert!(store.save(forged, &snapshot, B, "operator").is_err());
    assert_eq!(store, previous);
    Ok(())
}

#[test]
fn closed_schema_duplicate_checks_and_input_bounds() -> Test {
    for extra in [
        r#""schema":2"#,
        r#""value":5"#,
        r#""chars":["C1","C1"]"#,
        r#""chars":[]"#,
        r#""user_exclusions":[{"record":"R1","reason":"ok","by":"p"},{"record":"R1","reason":"ok","by":"p"}]"#,
    ] {
        let raw = format!(r#"{{"name":"x","source":{{"runs":"all"}},"order":"stage",{extra}}}"#);
        assert!(DataSetDef::parse(&parse(raw.as_bytes())?).is_err());
    }
    for src in [r#"{"runs":"all","query":"q"}"#, r#"{"runs":["r1","r1"]}"#, r#"{"runs":"all","stages":"all"}"#] {
        let raw = format!(r#"{{"name":"x","source":{src},"order":"stage"}}"#);
        assert!(DataSetDef::parse(&parse(raw.as_bytes())?).is_err());
    }
    let mut store = DefinitionStore::default();
    let mut def = requested()?;
    assert!(def.id.is_empty());
    def.name = "π".repeat(201).into();
    assert!(store.save(def.clone(), &fixture()?, A, "operator").is_err());
    def.name = "π".repeat(200).into();
    for bad in ["", "not-a-uuid", "01932ce1-0a01-4000-8000-00000000000a", "01932ce1-0a01-7000-0000-00000000000a"] {
        assert!(store.save(def.clone(), &fixture()?, bad, "operator").is_err());
    }
    assert!(store.journal().is_empty());
    store.save(def.clone(), &fixture()?, A, "operator")?;
    let previous = store.clone();
    assert!(store.save(def, &fixture()?, A, "operator").is_err());
    assert_eq!(store, previous);
    Ok(())
}
