//! A branch is reconstructed from immutable bus data, without a reader.
#![allow(clippy::unwrap_used)]
use fid_canon::{parse, to_canonical_bytes, CValue as V};
use fid_stats::ChartType;
use fid_stats_cmd::{
    dataset::{Candidate, Column, Reading, Snapshot},
    dispatch::{StatsSession, WriteContext},
};
use fid_types::Digest;

const DATASET: &str = "01932ce1-0a01-7000-8000-00000000000a";
const FIRST: &str = "01932ce1-0a02-7000-8000-00000000000b";
const SECOND: &str = "01932ce1-0a03-7000-8000-00000000000c";

fn write(s: &mut StatsSession, source: &Snapshot, cmd: &str, params: &str, id: &str) -> V {
    let ctx = Some(WriteContext { principal: "operator", new_id: id });
    let (_, body) = s.dispatch_project(source, cmd, &parse(params.as_bytes()).unwrap(), ctx).unwrap();
    parse(&to_canonical_bytes(&body.unwrap()).unwrap()).unwrap()
}

#[test]
fn replay_keeps_historical_lines_supersession_and_excluded_tail_and_checks_every_output() {
    let mut source = Snapshot::default();
    source.runs.insert("batch".into());
    source.project.heads.insert("project".into(), Digest::TOMBSTONE);
    source.project.columns.insert("width".into(), Column::new("width", "length", "mm"));
    for n in 0..9 {
        let row = Reading::new(&format!("r{n}"), "project", "batch", f64::from(n), "length", "mm");
        let mut record = Candidate::new("width", row);
        record.run_time = Some(i64::from(n));
        source.project.records.push(record);
    }
    let mut s = StatsSession::default();
    let def = r#"{"def":{"name":"Lot","source":{"runs":["batch"]},"order":"run-time"}}"#;
    let save = write(&mut s, &source, "stats.save_dataset@1", def, DATASET);
    let params =
        format!(r#"{{"dataset":"{DATASET}","char":"width","chart":"xbar-r","subgroup":"fixed:2","min_subgroups":3}}"#);
    let mut first = write(&mut s, &source, "stats.freeze_limits@1", &params, FIRST);
    let initial = s.frozen.clone();
    source.project.records[0].value = Some(75.);
    let second = write(&mut s, &source, "stats.freeze_limits@1", &params, SECOND);
    let active = |s: &StatsSession| s.frozen.active_limits("width", ChartType::XbarR).unwrap().limits_digest;
    let reopened = StatsSession::from_project([&save, &first]).unwrap();
    assert_eq!(reopened.frozen, initial);
    assert_ne!(active(&s), active(&reopened));
    assert_eq!(StatsSession::from_project([&save, &first, &second]).unwrap().frozen, s.frozen);
    assert!(StatsSession::from_project([&save, &second]).is_err());
    if let V::Obj(m) = &mut first {
        m.insert("project_outputs".into(), V::Arr(vec![]));
    }
    assert!(StatsSession::from_project([&save, &first, &second]).is_err());
}

#[test]
fn surface_shorthands_preserve_global_flags_and_expand_to_declared_parameters() {
    use fid_stats_cmd::dispatch::prepare_dataset_args;
    let mut args = [
        "stats",
        "save-dataset",
        "--name",
        "Lot",
        "--project",
        "root:work/p",
        "--runs",
        "all",
        "--order=run-time",
        "--json",
    ]
    .map(String::from)
    .to_vec();
    prepare_dataset_args("stats.save_dataset@1", &mut args).unwrap();
    assert_eq!(&args[..6], ["stats", "save-dataset", "--project", "root:work/p", "--json", "--def"]);
    assert_eq!(args[6], r#"{"name":"Lot","order":"run-time","source":{"runs":"all"}}"#);
    let mut args = ["stats", "compute-dataset", "--dataset", DATASET].map(String::from).to_vec();
    prepare_dataset_args("stats.compute_dataset@1", &mut args).unwrap();
    assert_eq!(parse(args[3].as_bytes()).unwrap(), V::Str(DATASET.into()));
}
