//! RPT.FORMS.ROWS AC-1 through AC-7. Keep the legacy three-row template
//! goldens in layout_fai.rs separate from this 12-reading draft.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::disallowed_types)]

#[path = "rows/fixture.rs"]
mod fixture;

use fid_canon::CValue;
use fid_report::bind::{JournalHead, ResolvedReport};
use fid_report::doc::Untrusted;
use fid_report_forms::hdr::{FaiType, PartRevisionId};
use fid_report_forms::rows::{
    execute, generate_fai, FaiSnapshot, FaiSource, GenerateFaiParams, RowsError, GENERATE_FAI, MCP_GENERATE_FAI,
};
use fid_types::Digest;
use fixture::{arr, char_id, field, obj, Case, Fixture};
use std::collections::BTreeMap;

fn table<'a>(draft: &'a ResolvedReport, form: &str) -> &'a CValue {
    let mut tables = draft
        .pages
        .iter()
        .flat_map(|p| &p.blocks)
        .filter(|b| b.kind.as_str() == "table" && field(&b.payload, "form") == form);
    let payload = &tables.next().expect("missing form table").payload;
    assert!(tables.next().is_none(), "unexpected continuation on {form}");
    assert_eq!(field(payload, "schema"), "resolved_table@1");
    assert!(Digest::parse(field(payload, "template_digest")).is_ok());
    // Exporters read a grid, while accountability checks read the keyed rows.
    // Each visible cell must describe exactly the same result in both views.
    let columns = arr(payload, "columns");
    let grid = arr(payload, "rows");
    let keyed = arr(payload, "form_rows");
    assert_eq!(grid.len(), keyed.len());
    assert_eq!(columns.len(), arr(payload, "header").len());
    for (grid_row, row) in grid.iter().zip(keyed) {
        let CValue::Arr(cells) = grid_row else { panic!("missing table grid") };
        assert_eq!(cells.len(), columns.len());
        for (cell, column) in cells.iter().zip(columns) {
            assert_eq!(field(cell, "kind"), "text");
            assert_eq!(field(cell, "text"), field(row, field(column, "key")));
        }
    }
    payload
}

fn form3(draft: &ResolvedReport) -> (&[CValue], &[CValue]) {
    let t = table(draft, "fai_form_3");
    assert_eq!(field(t, "table_id"), "form3_rows");
    let rows = arr(t, "form_rows");
    let evidence = arr(t, "evidence");
    assert_eq!(rows.len(), evidence.len());
    (rows, evidence)
}

#[test]
fn ac1_cli_and_mcp_resolve_all_forms_without_appending_a_record() {
    let source = Fixture::new(Case::Complete);
    let before = source.journal_state();
    assert_eq!(before.1, 13); // One statement and twelve distinct journalled readings.
    let params = source.params(None);
    let draft = generate_fai(&params, &source).unwrap();
    assert_eq!(draft.provenance.head, before.0);
    assert_eq!(draft.pages.len(), 3);
    assert!(!draft.provenance.formatters.is_empty());
    let t = table(&draft, "fai_form_3");
    assert_eq!(field(t, "run"), params.run.to_string());
    assert_eq!(field(t, "fai_id"), params.fai.to_string());
    assert_eq!(field(t, "drawing_revision_id"), field(&source.data, "drawing"));
    assert_eq!(field(t, "part_revision_id"), field(&source.data, "part"));
    let assemblies = arr(table(&draft, "fai_form_1"), "form_rows");
    assert_eq!(assemblies.len(), 2);
    assert_eq!(field(&assemblies[0], "sub_fai_ref"), "FAI-2026-0011");
    let items = arr(table(&draft, "fai_form_2"), "form_rows");
    assert_eq!(items.len(), 3);
    assert_eq!(field(&items[0], "certificate_ref"), "CERT-AL-4201");

    let (rows, evidence) = form3(&draft);
    let expected = arr(&source.data, "records");
    assert_eq!(rows.len(), 12);
    assert_eq!(expected.len(), 12);
    for (i, (row, proof)) in rows.iter().zip(evidence).enumerate() {
        let number = (i + 1).to_string();
        assert_eq!(field(row, "balloon"), number);
        assert_eq!(field(proof, "balloon"), number);
        assert_eq!(field(proof, "characteristic"), format!("C{number}"));
        assert_eq!(field(proof, "run"), params.run.to_string());
        assert_eq!(field(proof, "journal_seq"), number);
        let spec = arr(&source.data, "balloons").iter().find(|b| field(b, "number") == number).unwrap();
        assert_eq!(field(proof, "balloon_id"), field(spec, "id"));
        assert!(field(row, "requirement").contains(field(spec, "callout")));
        let authored = &obj(proof)["requirement"];
        for key in ["nominal", "lower", "upper"] {
            assert_eq!(field(&obj(authored)[key], "unit"), "mm");
        }
        let reading = &expected[i];
        assert_eq!(field(row, "basis"), field(reading, "evaluation_basis"));
        assert_eq!(field(proof, "basis"), field(row, "basis"));
        assert_eq!(field(&obj(proof)["result"], "canonical"), field(reading, "expected_mm"));
        assert!(field(row, "result").starts_with(&format!("{} mm", field(reading, "expected_mm"))));
        assert!(!field(row, "producing_tool").is_empty());
        assert_eq!(field(row, "producing_tool"), field(proof, "producing_tool"));
        let decision = match field(&obj(reading)["decision"], "outcome") {
            "CONFORMS" => "conforms",
            "NONCONFORMS" => "nonconforms",
            "NOT_DECIDABLE" => "not decidable (taken over from another program and not decided here)",
            other => panic!("unexpected fixture outcome {other}"),
        };
        assert_eq!(field(&obj(proof)["decision"], "text"), decision);
        assert!(field(row, "decision").starts_with(decision));
        assert!(field(row, "decision").contains("interpretation: provisional"));
        assert!(field(row, "result").contains("interpretation: provisional"));
        assert!(Digest::parse(field(proof, "record_digest")).is_ok());
    }
    assert_eq!(
        field(&rows[0], "requirement"),
        "Nominal 25.000 mm | Lower 24.975 mm | Upper 25.025 mm | Callout Pilot bore"
    );
    let wire = CValue::Obj(BTreeMap::from([
        ("fai".into(), CValue::Str(params.fai.to_string())),
        ("run".into(), CValue::Str(params.run.to_string())),
    ]));
    for command in [GENERATE_FAI, MCP_GENERATE_FAI] {
        assert_eq!(execute(command, &wire, &source).unwrap(), draft.to_value());
    }
    assert_eq!(source.journal_state(), before);
}

#[test]
fn ac2_results_from_another_run_do_not_fill_gaps() {
    let source = Fixture::new(Case::Gaps);
    let params = source.params(None);
    let draft = generate_fai(&params, &source).unwrap();
    let (rows, proof) = form3(&draft);
    assert_eq!(rows.len(), 12);
    for (i, row) in rows.iter().enumerate() {
        let n = i + 1;
        assert_eq!(field(row, "balloon"), n.to_string());
        let missing = matches!(n, 3 | 11);
        assert!(!field(row, "requirement").is_empty());
        assert_eq!(field(&proof[i], "run"), params.run.to_string());
        for key in ["result", "decision", "basis", "producing_tool"] {
            assert_eq!(field(row, key) == "no result", missing, "balloon {n}, {key}");
            assert_eq!(obj(&proof[i])[key] == CValue::Null, missing, "evidence {n}, {key}");
        }
        for key in ["record", "record_digest", "journal_seq"] {
            assert_eq!(obj(&proof[i])[key] == CValue::Null, missing);
        }
    }
}

#[test]
fn ac3_position_selects_the_latest_in_run_at_or_before_the_requested_head() {
    let source = Fixture::new(Case::Remeasured);
    let params = source.params(None);
    let current = generate_fai(&params, &source).unwrap();
    let old = generate_fai(&source.params(Some(source.original_head)), &source).unwrap();
    assert_ne!(old.digest, current.digest);
    let (rows, proof) = form3(&current);
    let (was, earlier) = form3(&old);
    assert_eq!((rows.len(), was.len()), (12, 12));
    assert_eq!(field(&proof[3], "run"), params.run.to_string());
    assert_eq!(field(&proof[3], "record"), "019a9f20-0030-7000-8000-000000000013");
    assert_eq!(field(&proof[3], "journal_seq"), "13");
    assert_eq!(field(&earlier[3], "journal_seq"), "4");
    assert_ne!(field(&proof[3], "record_digest"), field(&earlier[3], "record_digest"));
    assert!(field(&rows[3], "result").starts_with("12.014 mm"));
    assert!(field(&rows[3], "decision").starts_with("conforms"));
    assert!(field(&was[3], "result").starts_with("11.972 mm"));
    assert!(field(&was[3], "decision").starts_with("nonconforms"));
    // The reader of the later result sees that an earlier one of the same run failed.
    let note = format!("[run {}, supersedes 1 result]", params.run);
    assert!(field(&rows[3], "result").ends_with(&note), "{}", field(&rows[3], "result"));
    assert!(field(&rows[3], "decision").ends_with("[1 earlier result of this run: nonconforms]"));
    let CValue::Arr(superseded) = &obj(&proof[3])["superseded"] else { panic!("superseded results") };
    let [only] = superseded.as_slice() else { panic!("one superseded result") };
    assert_eq!(field(only, "record"), field(&earlier[3], "record"));
    assert_eq!((field(only, "journal_seq"), field(only, "outcome")), ("4", "NONCONFORMS"));
    let told = |draft: &ResolvedReport| draft.warnings.iter().any(|w| w.code == "report.fai_result_superseded");
    assert!(told(&current) && !told(&old));
    assert!(!obj(&earlier[3]).contains_key("superseded"));
    assert_eq!(rows[..3], was[..3]);
    assert_eq!(rows[4..], was[4..]);
}

#[test]
fn ac4_partial_scope_is_a_filter_and_never_a_renumbering() {
    let mut source = Fixture::new(Case::Complete);
    source.fai.header.fai_type = FaiType::Partial;
    source.fai.header.reason = Some(Untrusted::text("Drawing change ECN 41").unwrap());
    for scope in [["C3", "C7"], ["C7", "C3"]] {
        source.fai.header.scope = scope.map(char_id).to_vec();
        let draft = generate_fai(&source.params(None), &source).unwrap();
        let (rows, proof) = form3(&draft);
        assert_eq!(rows.iter().map(|r| field(r, "balloon")).collect::<Vec<_>>(), ["3", "7"]);
        assert_eq!(proof.iter().map(|r| field(r, "characteristic")).collect::<Vec<_>>(), ["C3", "C7"]);
    }
}

#[test]
fn ac5_tool_labels_preserve_gauge_software_and_algorithm_sources() {
    let source = Fixture::new(Case::Complete);
    let draft = generate_fai(&source.params(None), &source).unwrap();
    let (rows, proof) = form3(&draft);
    assert_eq!(field(&rows[0], "producing_tool"), "gdt.size.distance@1.0.0 | CMM-01 / BRK-C");
    assert_eq!(field(&rows[1], "producing_tool"), "scan.fit.distance@1.0.0 | Scan plan B");
    assert_eq!(field(&rows[2], "basis"), "DIRECT_READING");
    assert_eq!(field(&rows[2], "producing_tool"), "gauge G-17");
    assert_eq!(field(&rows[11], "basis"), "RESULTS_ONLY");
    assert_eq!(field(&rows[11], "producing_tool"), "transcribed: FixtureLab 4.2.1");
    assert!(field(&rows[11], "result").contains("uncertainty not evaluated"));
    assert_eq!(field(&obj(&proof[11])["decision"], "rule"), "dr:as-reported-by-source@1");
}

#[test]
fn ac6_wrong_part_and_unknown_head_fail_without_changing_the_journal() {
    let mut source = Fixture::new(Case::Complete);
    let before = source.journal_state();
    let absent = JournalHead::new(Digest::from_bytes([0xaa; 32]));
    let err = generate_fai(&source.params(Some(absent)), &source).unwrap_err();
    assert_eq!(err.code(), "report.not_found");
    source.run_part = PartRevisionId::parse("019a9f20-0004-7000-8000-000000000099").unwrap();
    let err = generate_fai(&source.params(None), &source).unwrap_err();
    assert_eq!(err.code(), "report.fai_run_invalid");
    assert_eq!(source.journal_state(), before);
}

#[test]
fn gdt_not_decidable_reasons_survive_the_formatter_mapping() {
    let source = Fixture::new(Case::GdtNoDecision);
    let draft = generate_fai(&source.params(None), &source).unwrap();
    let (rows, proof) = form3(&draft);
    for (index, original, mapped) in [(0, "no_rule_bound", "rule_missing"), (9, "unc_no_decision", "unc_no_decision")] {
        assert_eq!(field(&proof[index], "decision_source"), "gdt_not_decidable");
        assert_eq!(field(&proof[index], "decision_reason"), original);
        let wording = format!("not decidable ({})", fid_types::reason_text(mapped).unwrap());
        assert_eq!(field(&obj(&proof[index])["decision"], "text"), wording);
        assert!(field(&rows[index], "decision").starts_with(&wording));
        assert_ne!(field(&rows[index], "result"), "no result");
    }
    assert_eq!(obj(&obj(&proof[0])["decision"])["rule"], CValue::Null);
    assert_eq!(field(&obj(&proof[9])["decision"], "rule"), "dr:simple-acceptance@1");
    assert_eq!(obj(&proof[9])["statement_digest"], CValue::Null);
}

#[test]
fn replacing_the_projected_value_keeps_its_digest_but_breaks_the_record_binding() {
    struct Swapped(Fixture);
    impl FaiSource for Swapped {
        fn snapshot(&self, params: &GenerateFaiParams) -> Result<FaiSnapshot<'_>, RowsError> {
            let mut snapshot = self.0.snapshot(params)?;
            let other = snapshot.readings[1].value.value;
            assert_ne!(snapshot.readings[0].value.value, other);
            snapshot.readings[0].value.value = other;
            Ok(snapshot)
        }
    }
    let source = Swapped(Fixture::new(Case::Complete));
    let err = generate_fai(&source.0.params(None), &source).unwrap_err();
    assert_eq!(err.code(), "report.store_invalid");
}

#[test]
fn ac7_canonical_draft_and_all_three_form_digests_match_the_twelve_row_goldens() {
    let source = Fixture::new(Case::Complete);
    let params = source.params(Some(source.original_head));
    let a = generate_fai(&params, &source).unwrap();
    let b = generate_fai(&params, &source).unwrap();
    assert_eq!(a.digest, b.digest);
    assert_eq!(a.to_canonical_bytes().unwrap(), b.to_canonical_bytes().unwrap());
    let read_back = ResolvedReport::from_cas_bytes(&a.to_content_canonical_bytes().unwrap()).unwrap();
    assert_eq!(a.digest, read_back.digest);
    let digests = [
        a.digest.as_str(),
        field(table(&a, "fai_form_1"), "form_digest"),
        field(table(&a, "fai_form_2"), "form_digest"),
        field(table(&a, "fai_form_3"), "form_digest"),
    ]
    .map(|s| CValue::Str(s.to_owned()));
    assert_eq!(digests.as_slice(), arr(&source.data, "expected_digests"), "draft and locked forms 1, 2, 3");
}

#[test]
fn a_scope_that_the_register_does_not_have_is_refused_by_name() {
    let mut source = Fixture::new(Case::Complete);
    source.fai.header.fai_type = FaiType::Partial;
    source.fai.header.reason = Some(Untrusted::text("Drawing change ECN 41").unwrap());
    source.fai.header.scope = ["C3", "C98", "C99"].map(char_id).to_vec();
    let err = generate_fai(&source.params(None), &source).unwrap_err();
    assert_eq!(err.to_string(), "report.not_found (no balloon for C98, C99)");
}

#[test]
fn a_field_without_a_value_says_so_and_warns() {
    let details = |source: &Fixture| -> Vec<String> {
        let draft = generate_fai(&source.params(None), source).unwrap();
        let blocks: Vec<_> = draft.pages.iter().flat_map(|p| p.blocks.iter().map(|b| b.id)).collect();
        let found = draft.warnings.iter().filter(|w| w.code == "report.fai_not_provided");
        found
            .map(|w| {
                assert!(blocks.contains(&w.block_id), "{w:?}");
                w.detail.clone().unwrap()
            })
            .collect()
    };
    let mut source = Fixture::new(Case::Complete);
    let complete = details(&source);
    // The header of this fixture has no signatures, and nothing supplies the names of form 2.
    let unsigned = ["detail_or_assembly", "prepared_by", "reviewed_by"].map(String::from);
    let names = (0..3).map(|i| format!("form2_items[{i}].name"));
    assert_eq!(complete, unsigned.into_iter().chain(names).collect::<Vec<_>>());
    // An empty text is no answer either.
    let (_, name) = source.fai.header.fields.iter_mut().find(|(id, _)| id.as_str() == "part_name").unwrap();
    *name = Untrusted::text("  ").unwrap();
    source.fai.header.fai_type = FaiType::Partial;
    source.fai.header.scope = vec![char_id("C3")];
    source.fai.header.reason = None;
    let less = details(&source);
    let new: Vec<_> = less.iter().filter(|d| !complete.contains(d)).collect();
    assert_eq!(new, ["part_name", "partial_reason"]);
    let draft = generate_fai(&source.params(None), &source).unwrap();
    let shown = format!("{:?}", draft.to_value());
    assert!(shown.contains("not provided"));
}
