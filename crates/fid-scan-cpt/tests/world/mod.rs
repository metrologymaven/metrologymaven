//! The state that the tests of the comparison points work on, with what the commands read beside it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use super::synth::*;
use fid_canon::CValue as V;
use fid_gdt::chars::cmds::GdtState;
use fid_gdt::chars::dprof::{CharId, KeyVocabulary};
use fid_gdt::chars::interp::RegisterView;
use fid_gdt::chars::qpid::CounterRng;
use fid_gdt::chars::record::{ResultRecord, RunId};
use fid_gdt::chars::spec::{load_project, PlanId};
use fid_gdt::dmt_flow::status::{JournalExtract, JOURNAL_SCHEMA};
use fid_geo_types::{FrameRef, Mesh};
use fid_gps::dmt::DmtTable;
use fid_io_reg::Principal;
use fid_kunc::{EvidenceClass, Expanded, Method, ModelRef, PrincipalKind, StatementParts, UncertaintyStatement};
use fid_replay::ReplayOutcome;
use fid_scan_cmd::Project;
use fid_scan_cpt::{command_defs, Env, Error, State};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};

pub type V3 = [f64; 3];
pub const SCAN_FRAME: FrameRef = FrameRef::from_bytes([2; 16]);

pub fn read(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../fixtures/gdt/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// The state with what the commands read beside it.
pub struct World {
    pub state: State,
    pub first: State,
    pub table: DmtTable,
    pub register: RegisterView,
    pub statements: BTreeMap<CharId, UncertaintyStatement>,
    pub plans: BTreeSet<PlanId>,
    pub ids: CounterRng,
}

/// The synthetic table with its row for `deviation` and the same row for `thickness`.
pub fn table() -> DmtTable {
    let mut base = fid_canon::parse(&read("dmt/synthetic_table_v1.json")).unwrap();
    let extra = String::from_utf8(read("dim/ptdev_table.json")).unwrap();
    let V::Obj(o) = &mut base else { panic!() };
    let Some(V::Arr(rows)) = o.get_mut("rows") else { panic!() };
    for characteristic in ["deviation", "thickness"] {
        let one = fid_canon::parse(extra.replace("deviation", characteristic).as_bytes()).unwrap();
        rows.extend(list(field(&one, "rows")).iter().cloned());
    }
    DmtTable::from_value(&base).unwrap()
}

impl World {
    /// `plan-1` hands a governing spec to its characteristics, `plan-2` has none.
    /// With the size of a defect that could be missed, which is switched off for users.
    pub fn new(mut project: Project) -> World {
        project.sizes = true;
        let v = fid_canon::parse(&read("dprof/vocabulary.json")).unwrap();
        let vocabulary = KeyVocabulary::new(list(field(&v, "keys")).iter().map(string)).unwrap();
        let (specs, dprof) = load_project(&read("spec/plan_asme.fidproj"), &vocabulary).unwrap();
        let state = State::new(project, GdtState::new(specs, dprof));
        let journal = format!(r#"{{"entries":[],"schema":"{JOURNAL_SCHEMA}"}}"#);
        World {
            first: state.clone(),
            state,
            table: table(),
            register: RegisterView::none(&JournalExtract::load(journal.as_bytes()).unwrap()),
            statements: BTreeMap::new(),
            plans: ["plan-1", "plan-2"].iter().map(|p| PlanId::parse(p).unwrap()).collect(),
            ids: CounterRng::new(37, 1_700_000_000_000),
        }
    }
    pub fn run(&mut self, line: &str) -> Result<V, Error> {
        self.run_as(Principal::Human, line)
    }
    pub fn run_as(&mut self, who: Principal, line: &str) -> Result<V, Error> {
        let env = Env {
            table: Some(&self.table),
            register: &self.register,
            statements: &self.statements,
            plans: &self.plans,
            pose_doubts: None,
        };
        let words: Vec<&str> = line.split_whitespace().collect();
        let out = self.state.invoke_cli(&env, &mut self.ids, who, &words)?;
        quantities(&command_defs().unwrap(), &words, &out);
        Ok(out)
    }
    /// The IDs of the points a command creates.
    pub fn create(&mut self, line: &str) -> Vec<String> {
        let out = self.run(line).unwrap();
        list(field(&out, "outputs")).iter().map(|v| string(v).to_owned()).collect()
    }
    pub fn declare(&mut self, point: &str, expanded: f64) {
        let mut p = StatementParts::new(EvidenceClass::Uec1);
        p.method = Some(Method::Declared);
        p.unit = Some("si:m".into());
        p.expanded = Some(Expanded { value: expanded, k: 2. });
        let digest = Digest::from_bytes([7; 32]);
        p.model = Some(ModelRef { id: "um:declared".into(), semver: "1.0.0".into(), digest });
        p.provenance.principal = Some("person:qa".into());
        p.provenance.principal_kind = Some(PrincipalKind::Human);
        self.statements.insert(CharId::parse(point).unwrap(), UncertaintyStatement::new(p).unwrap());
    }
    pub fn record(&self, report: &V, point: &str) -> &ResultRecord {
        let run = RunId::parse(string(field(report, "run"))).unwrap();
        self.state.results.get(Principal::Human, &run, &CharId::parse(point).unwrap()).unwrap()
    }
    /// Every event runs again on the first state with the recorded bytes and records.
    pub fn replays(&self) {
        let env = Env {
            table: Some(&self.table),
            register: &self.register,
            statements: &self.statements,
            plans: &self.plans,
            pose_doubts: None,
        };
        let mut again = self.first.clone();
        for event in &self.state.journal {
            assert_eq!(again.replay(&env, event), ReplayOutcome::Identical);
        }
        assert_eq!(again.journal, self.state.journal);
        assert_eq!(again.results.len(), self.state.results.len());
        // Another tolerance in the parameters than in the characteristic made from them.
        let first = String::from_utf8(self.state.journal[0].clone()).unwrap();
        if let Some(at) = first.rfind("\"upper\":") {
            let edited = format!("{}\"upper\":1{}", &first[..at], &first[at + 8..]);
            assert_eq!(self.first.clone().replay(&env, edited.as_bytes()), ReplayOutcome::Divergent);
        }
    }
}
pub fn row<'a>(report: &'a V, point: &str) -> &'a V {
    list(field(report, "points")).iter().find(|r| string(field(r, "char")) == point).unwrap()
}

pub fn comma(v: &[f64]) -> String {
    v.iter().map(f64::to_string).collect::<Vec<_>>().join(",")
}

pub fn place(at: V3, direction: V3) -> String {
    place_on(id(1), at, direction)
}

pub fn place_on(nominal: Uuid, at: V3, direction: V3) -> String {
    format!(
        "compare point-create --plan plan-1 --nominal {nominal} --position {} --direction {}",
        comma(&at),
        comma(&direction)
    )
}

pub const TOLERANCE: &str = "--upper 0.10mm --lower -0.10mm --search-radius 2mm";

pub fn same(q: V3) -> V3 {
    q
}

pub const EVALUATE: &str = "compare point-evaluate --points";

/// The codes of what speaks against relying on a place, without what holds for all of these tests.
pub fn against(row: &V) -> Vec<String> {
    let one = |v: &V| {
        assert!(string(field(v, "means")).contains(' '), "{v:?}");
        string(field(v, "reason")).to_owned()
    };
    list(field(row, "speaks_against")).iter().map(one).filter(|c| c != "no_uncertainty").collect()
}
/// Whether the value is within its limits (`IN`, `OUT` or `NONE` without a value), and the first code against it.
pub fn verdict(report: &V, point: &str) -> (String, Option<String>) {
    let r = row(report, point);
    let place = match field(field(r, "comparison"), "inside") {
        V::Bool(true) => "IN",
        V::Bool(false) => "OUT",
        _ => "NONE",
    };
    (place.to_owned(), against(r).into_iter().next())
}

pub fn said(outcome: &str, reason: &str) -> (String, Option<String>) {
    (outcome.into(), Some(reason.into()))
}
/// Whether the value is within the limits and `code` speaks against it.
pub fn says(report: &V, point: &str, code: &str) -> bool {
    verdict(report, point).0 == "IN" && against(row(report, point)).contains(&code.to_owned())
}
/// Nothing speaks against a value within the limits.
pub fn clean() -> (String, Option<String>) {
    ("IN".into(), None)
}
/// The size of a defect that could be missed there, in millimetres.
pub fn could_miss(row: &V) -> f64 {
    if let V::Num(size) = field(field(row, "statement"), "could_miss") {
        size * 1e3
    } else {
        f64::INFINITY
    }
}

/// A flat 20 mm plate of 0.25 mm cells, `out(x, y)` above its nominal.
pub fn flat(put: fn(V3) -> V3, out: impl Fn(f64, f64) -> f64) -> Mesh {
    plate(80, put, out)
}

/// The same with `n` cells along a side.
pub fn plate(n: u64, put: fn(V3) -> V3, out: impl Fn(f64, f64) -> f64) -> Mesh {
    let at = |i: u64| i as f64 * (0.02 / n as f64) - 0.01;
    let points: Vec<V3> = (0..(n + 1) * (n + 1))
        .map(|k| (at(k % (n + 1)), at(k / (n + 1))))
        .map(|(x, y)| put([x, y, out(x, y)]))
        .collect();
    let cell = |k: u64| {
        let a = k / n * (n + 1) + k % n;
        [[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]
    };
    Mesh::from_points(FRAME, &points, &(0..n * n).flat_map(cell).collect::<Vec<_>>()).unwrap()
}

pub fn unit(v: V3) -> V3 {
    let len = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    v.map(|x| x / len)
}
