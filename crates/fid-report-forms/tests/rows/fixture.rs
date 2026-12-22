//! Real BIND reads over synthetic, provisional result projections. The source
//! cannot mutate the journal while generating. The index deliberately exposes
//! other runs, later commits and reverse iteration order to the row selector.

use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_gdt::chars::{dprof::CharId, record::EvaluationBasis};
use fid_io_res::trans::model::{load_rows, transcribe, Transcription};
use fid_kdec::{Catalog as Rules, Decision, EvidenceBasis, Outcome, RuleRef};
use fid_kunc::UncertaintyStatement;
use fid_num::{fmt::Unit, kdec::Decimal};
use fid_project::{IdService, ReplaySource, Uuid};
use fid_report::balloon::{
    register::Balloon,
    sheet::{BalloonId, DrawingRevId, SheetId, SheetPoint},
};
use fid_report::bind::{EntityKind, HeadLookup, JournalHead, JournalReads, Lookup, MemoryJournal, ResultView};
use fid_report::doc::Untrusted;
use fid_report::fmt::{
    Catalog, Characteristic, DefaultDecimals, FmtContext, GaugeId, InterpretationStatus, LimitSet, LimitUnit,
    LocaleRules, RecordDecision, SiValue, UnitOverride, ValueKind, ValueRecord,
};
use fid_report_forms::hdr::{
    FaiForm1Entry, FaiForm2Entry, FaiHeader, FaiId, FaiRecord, FieldId, Form2Kind, ItemId, PartRevisionId,
};
use fid_report_forms::rows::{parse_cli, FaiSnapshot, FaiSource, GenerateFaiParams, Reading, Requirement, RowsError};
use fid_types::Digest;
use std::collections::BTreeMap;

const COMPLETE: &[u8] = include_bytes!("../../../../fixtures/rpt/forms/fai_complete/rows.json");
const GAPS: &[u8] = include_bytes!("../../../../fixtures/rpt/forms/fai_gaps/rows.json");
const REMEASURED: &[u8] = include_bytes!("../../../../fixtures/rpt/forms/fai_remeasured/rows.json");
const HEADER: &[u8] = include_bytes!("../../../../fixtures/rpt/forms/fai_complete/fai_complete.json");
const STATEMENT: &[u8] = include_bytes!("../../../../fixtures/unc/stmt/valid/uec1_declared.json");

pub fn obj(v: &CValue) -> &BTreeMap<String, CValue> {
    let CValue::Obj(m) = v else { panic!("expected object: {v:?}") };
    m
}

pub fn arr<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Arr(items) = &obj(v)[key] else { panic!("expected array: {key}") };
    items
}

pub fn field<'a>(v: &'a CValue, key: &str) -> &'a str {
    let CValue::Str(s) = &obj(v)[key] else { panic!("expected string: {key}") };
    s
}

fn sha(bytes: &[u8]) -> Digest {
    Digest::from_bytes(fid_canon::digest_bytes(bytes).0)
}

fn uuid(v: &CValue, key: &str) -> Uuid {
    Uuid::parse(field(v, key)).unwrap()
}

pub fn char_id(s: &str) -> CharId {
    CharId::parse(s).unwrap()
}

// Use the legacy layout fixture's real header and linked items. Its three
// preformatted form 3 rows and their goldens are deliberately left alone.
fn records(data: &CValue) -> (FaiRecord, BTreeMap<FaiId, FaiRecord>) {
    let layout = parse(HEADER).unwrap();
    let header = &obj(&layout)["header"];
    let mut fai = FaiRecord {
        id: FaiId::parse(field(data, "fai")).unwrap(),
        part_rev: PartRevisionId::parse(field(data, "part")).unwrap(),
        header: FaiHeader::default(),
        form1: vec![],
        form2: vec![],
        retired_ids: Default::default(),
    };
    for (key, value) in obj(header) {
        let key = if key == "organisation_name" { "organisation" } else { key };
        if let (Ok(id), CValue::Str(s)) = (FieldId::parse(key), value) {
            fai.header.fields.insert(id, Untrusted::text(s).unwrap());
        }
    }
    let mut related = BTreeMap::new();
    for (n, entry) in arr(&layout, "form1_assemblies").iter().enumerate() {
        let id = FaiId::parse(&format!("019a9f20-0006-7000-8000-{n:012}")).unwrap();
        let mut child = FaiRecord {
            id,
            part_rev: PartRevisionId::parse(&format!("019a9f20-0007-7000-8000-{n:012}")).unwrap(),
            header: FaiHeader::default(),
            form1: vec![],
            form2: vec![],
            retired_ids: Default::default(),
        };
        for (key, name) in
            [("part_number", "sub_part_number"), ("part_name", "sub_part_name"), ("fai_report_number", "sub_fai_ref")]
        {
            child.header.fields.insert(FieldId::parse(key).unwrap(), Untrusted::text(field(entry, name)).unwrap());
        }
        related.insert(id, child);
        fai.form1.push(FaiForm1Entry {
            id: ItemId::parse(&format!("019a9f20-0008-7000-8000-{n:012}")).unwrap(),
            fai_ref: id,
            note: None,
        });
    }
    for (n, entry) in arr(&layout, "form2_items").iter().enumerate() {
        let kind = match field(entry, "category") {
            "process" => Form2Kind::SpecialProcess,
            key => Form2Kind::parse(key).unwrap(),
        };
        fai.form2.push(FaiForm2Entry {
            id: ItemId::parse(&format!("019a9f20-0009-7000-8000-{n:012}")).unwrap(),
            kind,
            spec_ref: Untrusted::text(field(entry, "specification")).unwrap(),
            supplier: Untrusted::text(field(entry, "supplier")).unwrap(),
            cert_ref: Untrusted::text(field(entry, "certificate_ref")).unwrap(),
            note: Some(Untrusted::text(field(entry, "name")).unwrap()),
        });
    }
    (fai, related)
}

fn transcription(data: &CValue) -> Transcription {
    let input = &obj(data)["transcription"];
    assert_eq!(field(&obj(input)["source"], "file_sha256"), sha(field(data, "source_csv").as_bytes()).as_str());
    let (source, rows) = load_rows(&to_canonical_bytes(input).unwrap()).unwrap();
    let mut replay = ReplaySource::new(Vec::new());
    let existing = Vec::<Uuid>::new();
    let ids = IdService::new(uuid(data, "project"), &mut replay, &existing);
    transcribe(&rows, &source, &ids).unwrap()
}

fn requirement(b: &CValue) -> Requirement {
    let bits = u64::from_str_radix(field(b, "nominal_bits").strip_prefix("0x").unwrap(), 16).unwrap();
    Requirement {
        characteristic: Characteristic {
            id: field(b, "characteristic").to_owned(),
            kind: Some(ValueKind::Length),
            unit: Unit::Mm,
            decimals: Some(3),
            limits: Some(LimitSet {
                lower: Some(Decimal::parse(field(b, "lower_si")).unwrap()),
                upper: Some(Decimal::parse(field(b, "upper_si")).unwrap()),
                unit: LimitUnit::Si,
            }),
            nominal: Some(SiValue::from_bits(bits)),
        },
        callout: Some(Untrusted::text(field(b, "callout")).unwrap()),
    }
}

pub enum Case {
    Complete,
    Gaps,
    Remeasured,
    GdtNoDecision,
}

struct Stored {
    entry: CValue,
    view: ResultView,
    seq: u64,
    decision: Decision,
    statement: UncertaintyStatement,
}

pub struct Fixture {
    pub data: CValue,
    pub fai: FaiRecord,
    pub run_part: PartRevisionId,
    pub original_head: JournalHead,
    related: BTreeMap<FaiId, FaiRecord>,
    journal: MemoryJournal,
    index: Vec<Stored>,
    source: Transcription,
    catalog: Catalog,
}

// Store the fields BIND reads, preserving the supplied decision and SI bits.
// No evaluator, signed-off test hook, or status copied from a different record.
fn store_result(
    journal: &mut MemoryJournal,
    project: Uuid,
    entry: CValue,
    source: &Transcription,
    declared: &UncertaintyStatement,
    rules: &Rules,
) -> Stored {
    let mut projection = obj(&entry).clone();
    projection.remove("expected_mm");
    let basis = EvaluationBasis::from_wire(field(&entry, "evaluation_basis")).unwrap();
    let unevaluated;
    let (id, statement, digest) = if basis == EvaluationBasis::ResultsOnly {
        let imported = &source.results()[0];
        assert_eq!(imported.characteristic().escaped(), field(&entry, "characteristic"));
        assert_eq!(imported.value().escaped(), field(&entry, "expected_mm"));
        assert_eq!(imported.decision_rule(), field(&obj(&entry)["decision"], "rule"));
        projection.insert("source_digest".into(), CValue::Str(imported.record_digest().as_str().to_owned()));
        (imported.id(), imported.uncertainty(), CValue::Null)
    } else if matches!(&obj(&obj(&entry)["decision"])["reason"], CValue::Str(s) if s == "unc_no_decision") {
        unevaluated = UncertaintyStatement::parse_canonical(include_bytes!(
            "../../../../fixtures/unc/stmt/valid/uec0_u_missing.json"
        ))
        .unwrap();
        (uuid(&entry, "id"), &unevaluated, CValue::Null)
    } else {
        (uuid(&entry, "id"), declared, CValue::Str(declared.digest().as_str().to_owned()))
    };
    projection.insert(
        "uncertainty".into(),
        CValue::Obj(BTreeMap::from([
            ("class".into(), CValue::Str(statement.class().wire().into())),
            ("method".into(), statement.method().map_or(CValue::Null, |m| CValue::Str(m.wire().into()))),
            ("statement".into(), digest),
            ("claimed".into(), CValue::Bool(statement.is_claimed())),
            ("declared_input".into(), CValue::Bool(statement.rests_on_declared_input())),
            ("uncharacterized_input".into(), CValue::Bool(statement.rests_on_uncharacterized_input())),
        ])),
    );
    if basis == EvaluationBasis::DirectReading {
        projection.insert("schema".into(), CValue::Str("fid.gdt-result/3".into()));
        projection.insert("interpretation".into(), CValue::Str("provisional".into()));
        projection.insert("interpretation_register".into(), CValue::Str("none".into()));
        projection.insert("interpretation_rules".into(), CValue::Arr(vec![]));
        for key in ["dmt_digest", "dmt_row", "operator_chain_digest"] {
            projection.insert(key.into(), CValue::Null);
        }
    } else {
        projection.insert("schema".into(), CValue::Str("fid.gdt-result/1".into()));
    }
    let bytes = to_canonical_bytes(&CValue::Obj(projection)).unwrap();
    // Make the synthetic head depend on the full ordered history. In
    // particular, gaps in earlier readings must change the head even
    // when the final transcription is identical across two runs.
    let previous = journal.current_head().unwrap().digest();
    let head = JournalHead::new(sha(&[previous.as_str().as_bytes(), &bytes].concat()));
    journal.append(head, project, EntityKind::Result, Some(id), bytes).unwrap();
    let view = HeadLookup::new(journal, project, &head).unwrap().result(&id).unwrap();
    let evidence = view.evidence();
    assert!(evidence.is_provisional());
    let rule = evidence.rule().map(|id| rules.resolve(&RuleRef::parse(id).unwrap()).unwrap());
    // The FMT input uses kernel reason codes. BIND must retain the GDT source codes too.
    let reason = match evidence.reason() {
        Some("no_rule_bound") => Some("rule_missing"),
        // Read back as its own code in `reading`.
        Some("unc_no_decision") => Some("u_missing"),
        reason => reason,
    };
    let outcome = Outcome::from_wire(evidence.outcome().as_str(), reason).unwrap();
    let decision = Decision::new(rule.as_ref(), outcome, Some(EvidenceBasis::of(statement).unwrap())).unwrap();
    Stored { entry, view, seq: journal.head_seq(&head).unwrap(), decision, statement: statement.clone() }
}

impl Fixture {
    pub fn new(case: Case) -> Self {
        let data = parse(COMPLETE).unwrap();
        let (fai, related) = records(&data);
        let project = uuid(&data, "project");
        let source = transcription(&data);
        let declared = UncertaintyStatement::parse_canonical(STATEMENT).unwrap();
        let mut journal = MemoryJournal::new();
        journal
            .append(JournalHead::new(sha(STATEMENT)), project, EntityKind::Statement, None, STATEMENT.to_vec())
            .unwrap();
        let mut entries = arr(&data, "records").to_vec();
        if matches!(case, Case::GdtNoDecision) {
            // A separate synthetic history. Write both observations with their own
            // GDT reason before commitment so each gets its own evidence digest.
            for (index, reason) in [(0, "no_rule_bound"), (9, "unc_no_decision")] {
                let CValue::Obj(row) = &mut entries[index] else { panic!("fixture entry") };
                let Some(CValue::Obj(d)) = row.get_mut("decision") else { panic!("missing decision") };
                d.insert("source".into(), CValue::Str("gdt_not_decidable".into()));
                d.insert("outcome".into(), CValue::Str("NOT_DECIDABLE".into()));
                d.insert("reason".into(), CValue::Str(reason.into()));
                if reason == "no_rule_bound" {
                    d.insert("rule".into(), CValue::Null);
                }
            }
        }
        if matches!(case, Case::Gaps) {
            let gaps = parse(GAPS).unwrap();
            for entry in &mut entries {
                let CValue::Obj(row) = entry else { panic!("fixture entry") };
                if arr(&gaps, "move_to_other_run").contains(&row["characteristic"]) {
                    row.insert("run".into(), obj(&gaps)["other_run"].clone());
                }
            }
        }
        let rules = Rules::builtin().unwrap();
        let mut index: Vec<_> =
            entries.into_iter().map(|e| store_result(&mut journal, project, e, &source, &declared, &rules)).collect();
        let original_head = journal.current_head().unwrap();
        if matches!(case, Case::Remeasured) {
            let more = parse(REMEASURED).unwrap();
            for e in arr(&more, "append") {
                index.push(store_result(&mut journal, project, e.clone(), &source, &declared, &rules));
            }
        }
        index.reverse();
        Self {
            data,
            run_part: fai.part_rev,
            fai,
            related,
            journal,
            index,
            source,
            original_head,
            catalog: Catalog::english(),
        }
    }

    pub fn params(&self, head: Option<JournalHead>) -> GenerateFaiParams {
        let mut args = [
            "fid",
            "report",
            "generate-fai",
            "--fai",
            field(&self.data, "fai"),
            "--run",
            field(&self.data, "run"),
            "--json",
        ]
        .map(str::to_owned)
        .to_vec();
        if let Some(h) = head {
            args.extend(["--head".to_owned(), h.digest().as_str().to_owned()]);
        }
        parse_cli(&args).unwrap()
    }

    pub fn journal_state(&self) -> (JournalHead, u64) {
        let head = self.journal.current_head().unwrap();
        (head, self.journal.head_seq(&head).unwrap() + 1)
    }

    fn reading<'a>(&'a self, stored: &'a Stored) -> Reading<'a> {
        let row = &stored.entry;
        let basis = stored.view.evidence().basis();
        let transcribed = basis == EvaluationBasis::ResultsOnly;
        let value = ValueRecord {
            id: stored.view.id().to_string(),
            value: stored.view.value_field("/value").unwrap().quantity().value(),
            basis,
            decision: match stored.view.evidence().reason() {
                Some(code @ "unc_no_decision") => {
                    RecordDecision::Undecided { code, rule: stored.view.evidence().rule().and(stored.decision.rule()) }
                }
                _ => (&stored.decision).into(),
            },
            statement: &stored.statement,
            acceptance: None,
            transcription: transcribed.then_some(self.source.record()),
            gauge: obj(row).contains_key("gauge").then(|| GaugeId::new(field(row, "gauge")).unwrap()),
            record_digest: stored.view.digest(),
            interpretation: InterpretationStatus::of_result(&stored.view),
        };
        Reading {
            view: &stored.view,
            run: uuid(row, "run"),
            characteristic: char_id(field(row, "characteristic")),
            seq: stored.seq,
            value,
            algorithm: field(row, "algorithm").to_owned(),
            program_or_plan: obj(row)
                .contains_key("program_or_plan")
                .then(|| Untrusted::text(field(row, "program_or_plan")).unwrap()),
        }
    }
}

impl FaiSource for Fixture {
    fn snapshot(&self, params: &GenerateFaiParams) -> Result<FaiSnapshot<'_>, RowsError> {
        let head = params.head.unwrap_or_else(|| self.journal.current_head().unwrap());
        let head_seq =
            self.journal.head_seq(&head).ok_or_else(|| RowsError::NotFound(head.digest().as_str().to_owned()))?;
        let drawing = DrawingRevId::parse(field(&self.data, "drawing")).unwrap();
        let sheet = SheetId::parse(field(&self.data, "sheet")).unwrap();
        let mut requirements = BTreeMap::new();
        let mut balloons = Vec::new();
        for item in arr(&self.data, "balloons") {
            let characteristic = char_id(field(item, "characteristic"));
            let number: u32 = field(item, "number").parse().unwrap();
            let x = i64::from(number) * 1000;
            requirements.insert(characteristic.clone(), requirement(item));
            balloons.push(Balloon {
                id: BalloonId::parse(field(item, "id")).unwrap(),
                number,
                drawing_rev: drawing,
                sheet,
                characteristic,
                anchor: SheetPoint { x, y: 1000 },
                label: SheetPoint { x, y: 2000 },
                zone: None,
            });
        }
        Ok(FaiSnapshot {
            fai: self.fai.clone(),
            related: self.related.clone(),
            drawing,
            run: uuid(&self.data, "run"),
            run_part: self.run_part,
            head,
            head_seq,
            balloons,
            requirements,
            readings: self.index.iter().map(|stored| self.reading(stored)).collect(),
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
