//! Each call opens a fresh host and writable store. The only state shared
//! between calls is the project journal on disk.
#![allow(clippy::unwrap_used, clippy::panic)]
mod common;

use common::{journal_headers, new_project, obj, plain_host, roots, send, temp_dir, text_at, tracker};
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{inspection::Inputs, Composition, InProcessHost, ProjectRef};
use fid_stats_cmd::dataset::{Candidate, CatalogSnapshot, CatalogStatus, Column, Reading, Snapshot};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::{path::Path, sync::Arc};

fn s(x: &str) -> V {
    V::Str(x.into())
}

fn call(base: &Path, command: &str, params: V, offset: f64) -> Envelope {
    let inputs = Inputs {
        stats: Some(Arc::new(move |project, head, actor| {
            assert!(!actor.id().as_str().is_empty());
            let project = project.to_string();
            let mut source = Snapshot::default();
            source.project.heads.insert(project.clone(), head);
            source.project.columns.insert("width".into(), Column::new("width", "length", "mm"));
            for i in 0..24 {
                let run = format!("run-{i}");
                let row = Reading::new(&format!("record-{i}"), &project, &run, f64::from(i) + offset, "length", "mm");
                let mut candidate = Candidate::new("width", row);
                candidate.run_time = Some(i64::from(i));
                source.project.records.push(candidate);
                source.runs.insert(run);
            }
            let mut catalog = source.project.clone();
            for c in &mut catalog.records {
                c.catalog_status = Some(CatalogStatus::Current);
            }
            source.catalogs.insert("query".into(), CatalogSnapshot { id: "revision-1".into(), source: catalog });
            Ok(source)
        })),
        ..Inputs::default()
    };
    let mut host = InProcessHost::with_host(
        plain_host(),
        PortKind::Cli,
        roots("work", "export", base),
        Composition::workspace().unwrap().with_inspection(inputs),
    )
    .unwrap();
    host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    send(&mut tracker(host.into_transport()), command, params)
}

fn run(base: &Path, command: &str, params: V) -> V {
    let response = call(base, command, params, 0.);
    assert!(matches!(response.outcome, Outcome::Committed | Outcome::Computed), "{command}: {response:?}");
    response.result.unwrap()
}

fn save(base: &Path, source: V) -> V {
    let def = obj(&[("name", s("Shaft")), ("order", s("run-time")), ("source", source)]);
    let result = run(base, "stats.save_dataset@1", obj(&[("def", def)]));
    s(&text_at(&result, &["id"]).unwrap())
}

fn verify_operations(project: &Path, expected_count: usize) {
    use fid_bus::handler::Event;
    use fid_journal::{entry::HeaderBody, Field, Journal};

    let store = fid_store::Store::open(project, OpenMode::Write).unwrap();
    let mut count = 0;
    Journal::on_store(&store, "record")
        .unwrap()
        .for_each_verified_entry::<()>(|entry| {
            let HeaderBody::Command(command) = &entry.header.body else { return Ok(()) };
            if !command.id.starts_with("stats.") {
                return Ok(());
            }
            let Some(V::Arr(events)) = entry.payload.values.get(&Field::Events) else { panic!() };
            let [raw] = events.as_slice() else { panic!() };
            let event = Event::from_value(raw.clone()).unwrap();
            assert_eq!(event.type_id().as_str(), "ProjectOperation");
            assert_eq!(text_at(event.body(), &["command"]), Some(format!("{}@{}", command.id, command.major)));
            assert!(text_at(event.body(), &["operation_digest"]).is_some());
            assert!(text_at(event.body(), &["principal"]).is_some());
            assert!(!command.outputs.is_empty());
            count += 1;
            Ok(())
        })
        .unwrap()
        .unwrap();
    assert_eq!(count, expected_count);
}

#[test]
fn accepted_edits_survive_reopen_and_rejected_writes_and_reads_leave_no_entry() {
    let base = temp_dir("stats");
    let project = new_project(&base);
    let dataset = save(&base, obj(&[("runs", s("all"))]));
    let materialise = || run(&base, "stats.compute_dataset@1", obj(&[("dataset", dataset.clone())]));
    let original = materialise();
    let before = journal_headers(&project).len();
    let exclude =
        |record: &str| obj(&[("dataset", dataset.clone()), ("record", s(record)), ("reason", s("fixture slipped"))]);
    assert_ne!(call(&base, "stats.exclude_dataset@1", exclude("missing"), 0.).outcome, Outcome::Committed);
    assert_eq!(original, materialise());
    assert_eq!(journal_headers(&project).len(), before);
    run(&base, "stats.exclude_dataset@1", exclude("record-3"));
    let V::Obj(set) = materialise() else { panic!() };
    let V::Arr(cols) = &set["chars"] else { panic!() };
    let V::Obj(column) = &cols[0] else { panic!() };
    assert_eq!(column["excluded"], V::Arr(vec![obj(&[("record", s("record-3")), ("reason", s("USER"))])]));
    assert_eq!(journal_headers(&project).len(), before + 1);
    run(&base, "stats.reinclude_dataset@1", obj(&[("dataset", dataset.clone()), ("record", s("record-3"))]));
    assert_eq!(text_at(&materialise(), &["digest"]), text_at(&original, &["digest"]));
    let limits = obj(&[("dataset", dataset), ("char", s("width")), ("chart", s("imr"))]);
    let computed = run(&base, "stats.compute_limits@1", limits.clone());
    let frozen = run(&base, "stats.freeze_limits@1", limits);
    assert_eq!(text_at(&frozen, &["limits_digest"]), Some(fid_canon::digest(&computed).unwrap().to_string()));
    assert_eq!(journal_headers(&project).len(), before + 3);
    // No dependency on current data (or a second copy of the first session).
    let unfreeze = || call(&base, "stats.unfreeze_limits@1", obj(&[("char", s("width")), ("chart", s("imr"))]), 1000.);
    assert_eq!(unfreeze().outcome, Outcome::Committed);
    assert_ne!(unfreeze().outcome, Outcome::Committed);
    assert_eq!(journal_headers(&project).len(), before + 4);
    verify_operations(&project, 5);
    run(&base, "journal.undo@1", obj(&[]));
    assert_eq!(unfreeze().outcome, Outcome::Committed);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn saved_queries_use_the_pinned_catalog_and_carry_provenance() {
    let base = temp_dir("stats-catalog");
    new_project(&base);
    let dataset = save(&base, obj(&[("query", s("query"))]));
    let result = run(&base, "stats.compute_dataset@1", obj(&[("dataset", dataset)]));
    assert_eq!(text_at(&result, &["catalog_snapshot"]).as_deref(), Some("revision-1"));
    std::fs::remove_dir_all(base).unwrap();
}
