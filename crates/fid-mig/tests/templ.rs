//! End-to-end fixtures for customer form migration.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use fid_canon::{to_canonical_bytes, CValue};
use fid_io_reg::{Budget, Principal, Registry, RootAccess, RootId, RootSet};
use fid_io_res::csv::{map::Field, out::ResultRow, xlsx};
use fid_mig::{
    src::reg,
    templ::{
        check::Run,
        fill::Fill,
        map::{Import, Inputs},
        *,
    },
};
use fid_project::Uuid;
use fid_report::bind::{
    resolve::{FieldSource, FieldValue, RowSource},
    FieldId, JournalHead,
};
use fid_report::doc::Untrusted;
use fid_types::Digest;
use std::{collections::BTreeMap, fs, path::PathBuf};
fn id(n: u32) -> Uuid {
    Uuid::parse(&format!("018ee362-73fa-7000-8000-{n:012}")).unwrap()
}
fn req<'a>(form: &'a str, bindings: &'a str) -> Import<'a> {
    Import {
        ids: Observations { template: id(1), page: id(2), block: id(3) },
        form,
        bindings: Some(bindings),
        name: "acme-v1",
    }
}
const FORM: &str = "root://in/acme-form.xlsx";
const MAP: &str = "root://in/bindings.json";
const MACRO: &str = "root://in/acme-form-macro.xlsm";
struct Fields(usize);
fn field(key: &str) -> FieldId {
    FieldId::new(key).unwrap()
}
fn text(t: &str) -> FieldValue {
    FieldValue::Text(Untrusted::text(t).unwrap())
}
impl FieldSource for Fields {
    fn field(&self, id: &FieldId) -> Option<FieldValue> {
        if matches!(id.as_str(), "header13" | "header14") {
            None
        } else {
            Some(text("=1+1 < & >"))
        }
    }
    fn rows(&self, _: &FieldId) -> Vec<RowSource> {
        (1..=self.0)
            .rev()
            .map(|i| {
                BTreeMap::from([
                    (field("characteristic_id"), text(&format!("C{i:02}"))),
                    (
                        field("actual"),
                        text(if self.0 == 1 {
                            "PASS"
                        } else if i == 1 {
                            "0.1234"
                        } else {
                            "2.500"
                        }),
                    ),
                ])
            })
            .collect()
    }
}
fn run(fields: &Fields) -> Run<'_> {
    Run { id: "r1", head: JournalHead::new(Digest::from_bytes([1; 32])), fields, records: BTreeMap::new() }
}
fn fill(name: &str) -> Fill<'_> {
    Fill { form: FORM, root: "out", name, allow_truncate: false, release: true }
}
fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/mig/templ")
}
fn golden(name: &str, actual: &[u8]) {
    let path = fixtures().join(name);
    if std::env::var_os("UPDATE_FORM_GOLDENS").is_some() {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, actual).unwrap()
    }
    assert_eq!(fs::read(path).unwrap(), actual)
}
fn check(v: &CValue, k: &str, n: usize) {
    let CValue::Obj(report) = v else { unreachable!() };
    let CValue::Obj(stats) = &report["summary"] else { unreachable!() };
    assert_eq!(stats[k], CValue::Str(n.to_string()));
}
#[test]
fn forms() {
    let mut reg = Registry::new();
    xlsx::register(&mut reg).unwrap();
    let sources = reg::embedded().unwrap();
    let mut roots = RootSet::new();
    let dir = std::env::temp_dir().join(format!(
        "fid-forms-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    roots.insert(RootId::new("in").unwrap(), RootAccess::Import, fixtures().join("map"));
    roots.insert(RootId::new("out").unwrap(), RootAccess::ImportExport, &dir);
    let io = Inputs { roots: &roots, formats: &reg, register: &sources };
    let mut store = Store::new(id(0));
    let human = Actor::Human { user: "qa-1".into() };
    let agent = Actor::Agent { agent: "agent-1".into(), session: "s1".into() };
    let bindings = fs::read_to_string(fixtures().join("map/bindings.json")).unwrap();
    fs::write(dir.join("bad.json"), bindings.replace("Header", "Sheet3")).unwrap();
    fs::write(dir.join("native.bin"), b"unsupported").unwrap();
    assert_eq!(
        store.import_form(&io, &agent, req(FORM, "root://out/bad.json")).unwrap_err().code,
        "formmap_invalid_binding"
    );
    assert_eq!(
        store.import_form(&io, &agent, req("root://out/native.bin", MAP)).unwrap_err().code,
        "source_not_admitted"
    );
    assert!(store.journal().is_empty());
    let (v, r) = store.import_form(&io, &agent, req(FORM, MAP)).unwrap();
    assert_eq!(r.macros, 0);
    assert_eq!(r.sheets, 2);
    assert!(store.branch(&Branch::Working).is_none());
    let d = *store.draft(&v).unwrap().form().digest();
    let stamp = "2026-12-19T00:00:00Z";
    // An agent and a script may adopt, and the version names them (D-072). Each in a store of its own.
    let script = Actor::Script { user: "uid:7".into() };
    for (by, name, kind) in [(&agent, "agent-1", "agent"), (&script, "uid:7", "script")] {
        let mut own = Store::new(id(0));
        let (v, _) = own.import_form(&io, by, req(FORM, MAP)).unwrap();
        assert!(own.form_map_release_block(&v).unwrap().is_some());
        let first = own.snapshot(&v).unwrap();
        let adopted = own.adopt_form_map(by, &v, &d, stamp).unwrap();
        assert!(own.form_map_release_block(&adopted).unwrap().is_none());
        let second = own.snapshot(&adopted).unwrap();
        let text = |c: &CValue| String::from_utf8(to_canonical_bytes(c).unwrap()).unwrap();
        assert!(text(&first).contains(&format!(r#""{kind}":"{name}""#)), "{}", text(&first));
        assert!(text(&second).contains(&format!(r#""by":"{name}""#)), "{}", text(&second));
        assert!(text(&second).contains(&format!(r#""kind":"{kind}""#)), "{}", text(&second));
        let mut again = Store::new(id(0));
        again.replay_snapshot(&first).unwrap();
        let back = again.replay_snapshot(&second).unwrap();
        assert_eq!(again.snapshot(&back).unwrap(), second);
    }
    assert_eq!(
        store.adopt_form_map(&human, &v, &Digest::from_bytes([0; 32]), stamp).unwrap_err().code,
        "digest_mismatch"
    );
    assert_eq!(
        store.fill_form(&roots, &v, &run(&Fields(38)), fill("release.xlsx")).unwrap_err().code,
        "form_map_not_adopted"
    );
    assert_eq!(store.journal().len(), 1);
    let approved = store.adopt_form_map(&human, &v, &d, stamp).unwrap();
    assert!(store.form_map_release_block(&approved).unwrap().is_none());
    let mut replay = Store::new(id(0));
    let (copy, _) = replay.import_form(&io, &agent, req(FORM, MAP)).unwrap();
    replay.adopt_form_map(&human, &copy, &d, stamp).unwrap();
    assert_eq!(store.journal(), replay.journal());
    let report = store.check_form_map(&approved, &run(&Fields(45))).unwrap();
    check(&report, "UNBOUND_REQUIRED", 2);
    check(&report, "REPETITION_OVERFLOW", 1);
    check(&report, "TYPE_MISMATCH", 0);
    check(&report, "FORMAT_LOSS", 1);
    check(&store.check_form_map(&approved, &run(&Fields(1))).unwrap(), "TYPE_MISMATCH", 1);
    assert_eq!(store.check_form_map(&approved, &run(&Fields(45))).unwrap(), report);
    golden("check/acme/expected/fillreport.json", &to_canonical_bytes(&report).unwrap());
    assert_eq!(store.journal().len(), 2);
    assert_eq!(
        store.fill_form(&roots, &approved, &run(&Fields(45)), fill("overflow.xlsx")).unwrap_err().code,
        "form_overflow"
    );
    assert_eq!(
        store
            .fill_form(&roots, &approved, &run(&Fields(38)), Fill { form: MACRO, ..fill("wrong.xlsx") })
            .unwrap_err()
            .code,
        "form_source_mismatch"
    );
    assert_eq!(
        store.fill_form(&roots, &approved, &run(&Fields(1)), fill("escape.exe")).unwrap_err().code,
        "invalid_target"
    );
    assert!(fill::bus_target("out", "../path.xlsx").is_err());
    assert!(Fill::from_target(FORM, "root:out/file.exe", false, false).is_err());
    let wrong = Fill::from_target(FORM, "root:in/out.xlsx", false, true).unwrap();
    assert!(store.fill_form(&roots, &approved, &run(&Fields(38)), wrong).is_err());
    verify_projection(&dir);
    for name in ["one.xlsx", "two.xlsx"] {
        store.fill_form(&roots, &approved, &run(&Fields(38)), fill(name)).unwrap();
    }
    let data = fs::read(dir.join("one.xlsx")).unwrap();
    assert_eq!(fs::read(dir.join("two.xlsx")).unwrap(), data);
    golden("fill/acme/expected/acme-r1.xlsx", &data);
    let mut budget = Budget::new(Principal::Script, &Default::default()).unwrap();
    let original = fs::read(fixtures().join("map/acme-form.xlsx")).unwrap();
    let before = xlsx::Package::open(&original).unwrap();
    let after = xlsx::Package::open(&data).unwrap();
    for name in before.names().filter(|n| !n.contains("worksheets/")) {
        assert_eq!(before.xml(name, &mut budget), after.xml(name, &mut budget));
    }
    let output = xlsx::read(&data, budget).unwrap();
    assert_eq!(output.sheets[0].cells[&(1, 2)].kind, xlsx::Kind::Str);
    assert_eq!(output.sheets[0].cells[&(1, 2)].value(), Ok("=1+1 < & >"));
    assert_eq!(output.sheets[1].cells[&(2, 2)].value(), Ok("0.1234"));
    assert_eq!(output.sheets[1].cells[&(2, 2)].style, Some(1));
    assert_eq!(output.sheets[1].cells[&(1, 1)].value(), Ok("Characteristic"));
    let truncated = store
        .fill_form(&roots, &approved, &run(&Fields(45)), Fill { allow_truncate: true, ..fill("trunc.xlsx") })
        .unwrap();
    assert!(matches!(truncated,CValue::Obj(o) if o["truncated"]==CValue::Bool(true)));
    fs::write(dir.join("edit.json"), bindings.replace("header1", "other")).unwrap();
    let (edit, _) = store.import_form(&io, &agent, req(FORM, "root://out/edit.json")).unwrap();
    assert_eq!(store.form_map_release_block(&edit).unwrap(), Some((&edit, "proposed")));
    let (draft, _) = store.import_form(&io, &human, req(FORM, MAP)).unwrap();
    assert_eq!(draft.branch, Branch::Working);
    golden("map/expected/formmap.json", &to_canonical_bytes(store.draft(&draft).unwrap().form().value()).unwrap());
    let (_, m) = store.import_form(&io, &human, req(MACRO, MAP)).unwrap();
    assert_eq!((m.macros, m.formulas, m.external_links), (1, 2, 1));
    let mut compatible = Store::new(id(0));
    fs::write(dir.join("label.json"), bindings.replace("\"number\"", "\"text\"")).unwrap();
    let (labelled, _) = compatible.import_form(&io, &human, req(FORM, "root://out/label.json")).unwrap();
    let with_companion =
        bindings.replace(r#""field": "characteristic_id""#, r#""field": "actual", "labels_for": "actual""#);
    fs::write(dir.join("pair.json"), with_companion.replace(r#""labels_for": "actual""#, r#""labels_for": "h1""#))
        .unwrap();
    assert_eq!(
        compatible.import_form(&io, &human, req(FORM, "root://out/pair.json")).unwrap_err().code,
        "formmap_invalid_binding"
    );
    fs::write(dir.join("pair.json"), with_companion).unwrap();
    let (paired, _) = compatible.import_form(&io, &human, req(FORM, "root://out/pair.json")).unwrap();
    let bad_source = InvalidTranscription(
        ResultRow::new(&id(8).to_string())
            .with(Field::RecordStatus, "transcribed")
            .with(Field::SourceSoftware, "Gauge")
            .with(Field::SourceVersion, "1")
            .with(Field::Uec, "UEC-0")
            .with(Field::Unit, "mm")
            .with(Field::Status, "NOT_DECIDABLE")
            .with(Field::DecisionRule, "transcription")
            .with(Field::Actual, "1E-"),
    );
    let invalid = Run { fields: &bad_source, ..run(&Fields(1)) };
    check(&compatible.check_form_map(&paired, &invalid).unwrap(), "TYPE_MISMATCH", 1);
    assert_eq!(
        compatible.fill_form(&roots, &paired, &invalid, fill("incomplete.xlsx")).unwrap_err().code,
        "form_labels_unsupported"
    );
    assert!(!dir.join("incomplete.xlsx").exists());
    exercise_labels(&mut store, &approved, &mut compatible, &labelled, &paired, &roots, &dir);
    fs::remove_dir_all(dir).unwrap();
}

fn verify_projection(dir: &std::path::Path) {
    use fid_bus::policy::fs::{resolve, Roots};
    use fid_bus::principal::{
        Channel, ChannelKind, Identity, OsUser, Principal, PrincipalId, PrincipalKind, PrincipalRef, SessionId,
        SessionKey, SessionTable, UpgradeGrant,
    };
    struct TestChannel {
        kind: ChannelKind,
        identity: Identity,
        session: SessionKey,
    }

    impl Channel for TestChannel {
        fn kind(&self) -> ChannelKind {
            self.kind
        }
        fn authenticated_identity(&self) -> Option<Identity> {
            Some(self.identity.clone())
        }
        fn session(&self) -> &SessionKey {
            &self.session
        }
        fn upgrade_grant(&self) -> Option<&UpgradeGrant> {
            None
        }
    }

    fn principal(kind: PrincipalKind) -> Principal {
        let mut table = SessionTable::new();
        let ch = match kind {
            PrincipalKind::Human => ChannelKind::Gui,
            PrincipalKind::Agent => ChannelKind::Mcp,
            _ => ChannelKind::Cli,
        };
        let mut identity = Identity::new(PrincipalId::new("alice").unwrap());
        identity.os_user = Some(OsUser::new("alice").unwrap());
        if matches!(ch, ChannelKind::ServerSession | ChannelKind::Internal) {
            identity.acting_for = Some(PrincipalRef { kind: PrincipalKind::Human, id: PrincipalId::new("t").unwrap() });
        }
        let session = table.open_session(SessionId::new(&format!("{}-alice", ch.as_str())).unwrap()).unwrap();
        let c = TestChannel { kind: ch, identity, session };
        let p = table.derive_principal(&c).unwrap();
        assert_eq!(p.kind(), kind);
        p
    }

    let role = principal(PrincipalKind::Agent);
    let root = |id: &str, kind: &str, path: &std::path::Path| {
        CValue::Obj(BTreeMap::from([
            ("id".into(), CValue::Str(id.into())),
            ("kind".into(), CValue::Str(kind.into())),
            ("path".into(), CValue::Str(path.canonicalize().unwrap().to_string_lossy().into_owned())),
        ]))
    };
    use fid_store::settings::{FileStore, Scope, Sources};
    let cfg = dir.join("cfg");
    fs::create_dir(&cfg).unwrap();
    let user = FileStore::new(Scope::User, cfg.join("user.json")).unwrap();
    let path = cfg.join("settings.json");
    let machine = FileStore::new(Scope::Machine, path.clone()).unwrap();
    let roots = CValue::Arr(vec![root("out", "export", dir), root("in", "import", &fixtures().join("map"))]);
    let values = CValue::Obj(BTreeMap::from([(fid_bus::policy::fs::ROOTS_KEY.to_string(), roots)]));
    let document = CValue::Obj(BTreeMap::from([
        ("format".into(), CValue::Str("fid-settings/1".into())),
        ("values".into(), values),
    ]));
    fs::write(path, to_canonical_bytes(&document).unwrap()).unwrap();
    let (roots, warnings) = Roots::from_settings(&Sources { project: None, user: &user, machine: &machine }).unwrap();
    assert!(warnings.is_empty());
    let defs = command_defs().unwrap();
    let import = defs.iter().find(|d| d.id == "migrate.import_form").unwrap();
    let export = defs.iter().find(|d| d.id == "migrate.fill_form").unwrap();
    resolve(&role, import, "form", "root:in/acme-form.xlsx", &roots).unwrap();
    resolve(&role, import, "bindings", "root:in/bindings.json", &roots).unwrap();
    assert!(resolve(&role, import, "bindings", "root:in/acme-form.xlsx", &roots).is_err());
    let address = fill::bus_target("out", "new.xlsx").unwrap();
    resolve(&role, export, "target", &address, &roots).unwrap();
    for bad in ["root:out/file.bin", "root:in/file.xlsx", "out"] {
        assert!(resolve(&role, export, "target", bad, &roots).is_err());
    }
}

struct Numeric;
impl FieldSource for Numeric {
    fn field(&self, _: &FieldId) -> Option<FieldValue> {
        None
    }
    fn rows(&self, _: &FieldId) -> Vec<RowSource> {
        vec![BTreeMap::from([(field("characteristic_id"), text("C01")), (field("actual"), FieldValue::Result(id(8)))])]
    }
}

struct InvalidTranscription(ResultRow);
impl FieldSource for InvalidTranscription {
    fn field(&self, _: &FieldId) -> Option<FieldValue> {
        None
    }
    fn rows(&self, table: &FieldId) -> Vec<RowSource> {
        Numeric.rows(table)
    }
    fn transcription(&self, _: &Uuid) -> Option<&ResultRow> {
        Some(&self.0)
    }
}

fn exercise_labels(
    store: &mut Store,
    v: &Version,
    compatible: &mut Store,
    labelled: &Version,
    paired: &Version,
    roots: &RootSet,
    dir: &std::path::Path,
) {
    use fid_kdec::{Catalog as Rules, Decision, EvidenceBasis, Outcome, RuleRef};
    use fid_num::fmt::Unit;
    use fid_report::fmt::{
        Catalog, Characteristic, DefaultDecimals, FmtContext, InterpretationStatus, LocaleRules, SiValue, UnitOverride,
        ValueKind, ValueRecord,
    };
    let data = fs::read(fixtures().join("../../unc/stmt/valid/uec1_lpu.json")).unwrap();
    let st = fid_kunc::UncertaintyStatement::parse_canonical(&data).unwrap();
    let rules = Rules::builtin().unwrap();
    let rule = rules.resolve(&RuleRef::parse("dr:simple-acceptance@1").unwrap()).unwrap();
    let decision = Decision::new(Some(&rule), Outcome::Conforms, Some(EvidenceBasis::of(&st).unwrap())).unwrap();
    let status =
        InterpretationStatus::test_of_record_bytes(br#"{"interpretation":"provisional","schema":"fid.gdt-result/2"}"#);
    let record = ValueRecord {
        id: id(8).to_string(),
        value: SiValue::new(0.001),
        basis: fid_gdt::chars::record::EvaluationBasis::Points,
        decision: (&decision).into(),
        statement: &st,
        acceptance: None,
        transcription: None,
        gauge: None,
        record_digest: status.record_digest(),
        interpretation: status,
    };
    let characteristic = Characteristic {
        id: "C01".into(),
        kind: Some(ValueKind::Length),
        unit: Unit::Mm,
        decimals: Some(3),
        limits: None,
        nominal: None,
    };
    let catalog = Catalog::english();
    let ctx = FmtContext {
        locale: LocaleRules::new("en", "test", '.', Some(','), 3, 3, "-").unwrap(),
        units: UnitOverride::NONE,
        default_decimals: DefaultDecimals::initial(),
        catalog: &catalog,
    };
    let run = Run {
        id: "r1",
        head: JournalHead::new(Digest::from_bytes([1; 32])),
        fields: &Numeric,
        records: BTreeMap::from([(id(8), (&record, &characteristic, &ctx))]),
    };
    let report = store.check_form_map(v, &run).unwrap();
    check(&report, "FORM_LABELS_UNSUPPORTED", 1);
    check(&report, "UNBOUND_REQUIRED", 14);
    let CValue::Obj(report) = report else { unreachable!() };
    let CValue::Arr(findings) = &report["findings"] else { unreachable!() };
    assert!(findings.iter().any(|f| matches!(f,CValue::Obj(e) if e["binding_id"]==CValue::Str("actual[0]".into()) && e["reason"]==CValue::Str("FORM_LABELS_UNSUPPORTED".into()))));
    assert_eq!(store.fill_form(roots, v, &run, fill("unsafe.xlsx")).unwrap_err().code, "form_labels_unsupported");
    assert!(!dir.join("unsafe.xlsx").exists());
    compatible.fill_form(roots, labelled, &run, fill("labelled.xlsx")).unwrap();
    let output = xlsx::read(
        &fs::read(dir.join("labelled.xlsx")).unwrap(),
        Budget::new(Principal::Script, &Default::default()).unwrap(),
    )
    .unwrap();
    let shown = output.sheets[1].cells[&(2, 2)].value().unwrap();
    assert!(shown.contains("interpretation: provisional") && shown.contains("mm"), "{shown}");
    let signed = InterpretationStatus::test_of_record_bytes(br#"{"interpretation":"signed_off","interpretation_rules":[{"status":"signed_off"}],"schema":"fid.gdt-result/2"}"#);
    let ordinary = ValueRecord { interpretation: signed, record_digest: signed.record_digest(), ..record.clone() };
    for (record, name, provisional) in [(&record, "pair.xlsx", true), (&ordinary, "signed.xlsx", false)] {
        let run = Run {
            id: "r1",
            head: JournalHead::new(Digest::from_bytes([1; 32])),
            fields: &Numeric,
            records: BTreeMap::from([(id(8), (record, &characteristic, &ctx))]),
        };
        let check_result = compatible.check_form_map(paired, &run).unwrap();
        check(&check_result, "MAPPED", 3);
        compatible.fill_form(roots, paired, &run, fill(name)).unwrap();
        let book = xlsx::read(
            &fs::read(dir.join(name)).unwrap(),
            Budget::new(Principal::Script, &Default::default()).unwrap(),
        )
        .unwrap();
        let cells = &book.sheets[1].cells;
        assert_eq!(cells[&(2, 2)].kind, xlsx::Kind::Number);
        assert_eq!(cells[&(2, 2)].value().unwrap().parse::<f64>().unwrap(), 1.0);
        assert_eq!(cells[&(2, 1)].kind, xlsx::Kind::Str);
        let text = cells[&(2, 1)].value().unwrap();
        assert_eq!(text.contains("interpretation: provisional"), provisional, "{text}");
        assert!(text.starts_with("mm | "), "{}", text);
        let fmt = fid_report::fmt::fmt_value(record, &characteristic, &ctx).unwrap();
        let shown = fmt.text();
        for message in shown.markers.iter().map(|m| &m.text).chain(shown.labels.iter().map(|l| &l.text)) {
            assert!(text.contains(message.as_str()), "{text}");
        }
    }
}
