//! Read a real three-form draft through the project bus, reopening between calls.
use super::*;
use fid_num::fmt::Unit;
use fid_project::Uuid;
use fid_report::{
    balloon::{
        register::Balloon,
        sheet::{BalloonId, DrawingRevId, SheetId, SheetPoint},
    },
    bind::{JournalHead, ResolvedReport},
    doc::Untrusted,
    fmt::{Catalog, Characteristic, DefaultDecimals, FmtContext, LocaleRules, UnitOverride, ValueKind},
};
use fid_report_forms::{
    hdr::{FaiHeader, FaiId, FaiRecord, PartRevisionId},
    rows::{FaiSnapshot, FaiSource, GenerateFaiParams, Requirement, RowsError, GENERATE_FAI},
};
use std::sync::Arc;

const FAI: &str = "019a9f20-0005-7000-8000-000000000001";
const RUN: &str = "019a9f20-0010-7000-8000-000000000001";

struct Source {
    head: JournalHead,
    seq: u64,
    catalog: Catalog,
}
impl FaiSource for Source {
    fn snapshot(&self, params: &GenerateFaiParams) -> Result<FaiSnapshot<'_>, RowsError> {
        // Even a request without an explicit head must arrive pinned.
        assert_eq!(params.head, Some(self.head));
        let header = FaiHeader::from_value(&obj(&[
            ("fai_type", s("PARTIAL")),
            ("scope", V::Arr(vec![s("C7")])),
            ("fields", obj(&[])),
            ("reason", Untrusted::text("Drawing change").unwrap().to_value()),
        ]))
        .unwrap();
        let part_rev = PartRevisionId::parse("019a9f20-0004-7000-8000-000000000001").unwrap();
        let drawing = DrawingRevId::parse("019a9f20-0002-7000-8000-000000000001").unwrap();
        let characteristic = header.scope[0].clone();
        let balloon = Balloon {
            id: BalloonId::parse("019a9f20-0006-7000-8000-000000000001").unwrap(),
            number: 7,
            drawing_rev: drawing,
            sheet: SheetId::parse("019a9f20-0003-7000-8000-000000000001").unwrap(),
            characteristic: characteristic.clone(),
            anchor: SheetPoint { x: 100, y: 100 },
            label: SheetPoint { x: 100, y: 200 },
            zone: None,
        };
        let requirement = Requirement {
            characteristic: Characteristic {
                id: characteristic.as_str().into(),
                kind: Some(ValueKind::Length),
                unit: Unit::Mm,
                decimals: None,
                limits: None,
                nominal: None,
            },
            callout: Some(Untrusted::text("Bore").unwrap()),
        };
        Ok(FaiSnapshot {
            fai: FaiRecord {
                id: FaiId::parse(FAI).unwrap(),
                part_rev,
                header,
                form1: vec![],
                form2: vec![],
                retired_ids: Default::default(),
            },
            related: Default::default(),
            drawing,
            run: Uuid::parse(RUN).unwrap(),
            run_part: part_rev,
            head: self.head,
            head_seq: self.seq,
            balloons: vec![balloon],
            requirements: [(characteristic, requirement)].into(),
            readings: vec![],
            fmt: FmtContext {
                locale: LocaleRules::new("en", "test-1", '.', Some(','), 3, 3, "-").unwrap(),
                units: UnitOverride::NONE,
                default_decimals: DefaultDecimals::initial(),
                catalog: &self.catalog,
            },
            kernel_version: "0.1.0".into(),
        })
    }
}

#[test]
fn draft_is_head_bound_read_only_and_reproducible() {
    let base = temp_dir("fai");
    let dir = base.join("p");
    let project = Uuid::parse(Store::create(&dir).unwrap().location().uuid()).unwrap();
    let write = |name| {
        let reply = call(&base, Inputs::default(), "project.create_group@1", obj(&[("name", s(name))]));
        assert_eq!(reply.outcome, Outcome::Committed, "{reply:?}");
        reply.journal_entry_hash.unwrap().to_string()
    };
    let first = write("first");
    let head = JournalHead::parse(&first).unwrap();
    let read = |namespace, seq, run, at: Option<&str>| {
        let mut inputs = Inputs::default();
        inputs.fai.insert(namespace, Arc::new(Source { head, seq, catalog: Catalog::english() }));
        let mut args = vec![("fai", s(FAI)), ("run", s(run))];
        if let Some(hash) = at {
            args.push(("head", s(hash)));
        }
        call(&base, inputs, GENERATE_FAI, obj(&args))
    };
    let before = common::journal_headers(&dir);
    let reply = read(project, 1, RUN, None);
    assert_eq!(reply.outcome, Outcome::Computed, "{reply:?}");
    assert!(reply.journal_entry_hash.is_none());
    let bytes = fid_canon::to_canonical_bytes(reply.result.as_ref().unwrap()).unwrap();
    let draft = ResolvedReport::from_canonical_bytes(&bytes).unwrap();
    assert_eq!(draft.provenance.head, head);
    assert_eq!(draft.pages.len(), 3);
    let table = draft.pages[2].blocks.iter().find(|b| b.kind.as_str() == "table").unwrap();
    let V::Obj(payload) = &table.payload else { panic!() };
    let V::Arr(rows) = &payload["form_rows"] else { panic!() };
    assert_eq!(text_at(&rows[0], &["balloon"]).as_deref(), Some("7"));
    assert_eq!(text_at(&rows[0], &["result"]).as_deref(), Some("no result"));
    assert_eq!(common::journal_headers(&dir), before);

    write("second");
    let before = common::journal_headers(&dir);
    assert_eq!(read(project, 1, RUN, Some(&first)).result, reply.result);
    let unknown = fid_types::Digest::from_bytes([42; 32]);
    for (env, expected) in [
        (read(project, 1, RUN, Some(unknown.as_str())), "report.not_found"),
        (read(Uuid::parse(FAI).unwrap(), 1, RUN, Some(&first)), "report.not_found"),
        (read(project, 2, RUN, Some(&first)), "report.store_invalid"),
        (read(project, 1, FAI, Some(&first)), "report.fai_run_invalid"),
    ] {
        assert_eq!(env.outcome, Outcome::Failed);
        assert_eq!(env.error.unwrap().message, expected);
    }
    assert_eq!(common::journal_headers(&dir), before);
    std::fs::remove_dir_all(base).unwrap();
}
