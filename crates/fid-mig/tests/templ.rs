//! End-to-end fixtures for customer form migration.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use fid_canon::{to_canonical_bytes, CValue};
use fid_io_reg::{Budget, Principal, Registry, RootAccess, RootId, RootSet};
use fid_io_res::csv::xlsx;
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
    assert_eq!(store.adopt_form_map(&agent, &v, &d, stamp).unwrap_err().code, "adopter_not_human");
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
    fs::remove_dir_all(dir).unwrap();
}
