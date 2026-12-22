//! Read the IMPACT project format used by propose_impact.rs. All SHOW fixtures have
//! a single agent branch, created by the bus on the first flatness evaluation.
use fid_agent::{ImpactProject, MemoryObjects};
use fid_canon::{parse, CValue};
use fid_journal::branch::{BranchEvent, BranchName, Branches, EntryOrigin, EventSource};
use fid_journal::verify::StoredEntry;
use fid_journal::PrincipalKind;
use fid_types::{Digest, SideEffect};
use std::collections::BTreeMap;
use std::path::Path;

pub const BRANCH: &str = "agent/s1";
pub const C1: &str = "01900000-0000-7000-8000-0000000000c1";
pub const C3: &str = "01900000-0000-7000-8000-0000000000c3";

pub fn obj(value: &CValue) -> &BTreeMap<String, CValue> {
    let CValue::Obj(o) = value else { panic!("expected object, got {value:?}") };
    o
}

pub fn arr(value: &CValue) -> &[CValue] {
    let CValue::Arr(a) = value else { panic!("expected array, got {value:?}") };
    a
}

fn text(value: &CValue) -> &str {
    let CValue::Str(s) = value else { panic!("expected string, got {value:?}") };
    s
}

fn row(value: &CValue) -> StoredEntry {
    let e = obj(value);
    let header = text(&e["header"]).as_bytes().to_vec();
    let refs = arr(&e["refs"])
        .iter()
        .map(|r| {
            let [tag, digest] = arr(r) else { panic!("expected a tag and digest") };
            (text(tag).to_string(), text(digest).to_string())
        })
        .collect();
    let CValue::Num(seq) = e["seq"] else { panic!("expected a numeric sequence") };
    StoredEntry {
        seq: seq as i64,
        hash: text(&e["hash"]).into(),
        stream: text(&e["stream"]).into(),
        branch: text(&e["branch"]).into(),
        kind: text(&e["kind"]).into(),
        prev_hash: Some(text(&e["prev_hash"]).into()),
        header_len: header.len() as u64,
        header,
        refs,
    }
}

pub struct Project {
    stream: String,
    pub rows: Vec<StoredEntry>,
    pub branches: Branches,
    pub objects: MemoryObjects,
    commands: BTreeMap<String, SideEffect>,
}

impl Project {
    pub fn view(&self) -> ImpactProject<'_> {
        ImpactProject {
            stream: &self.stream,
            rows: &self.rows,
            branches: &self.branches,
            objects: &self.objects,
            commands: &self.commands,
        }
    }
}

pub fn fixture(name: &str) -> Project {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/agent/propose");
    let data = parse(&std::fs::read(dir.join(format!("show-{name}.json"))).unwrap()).unwrap();
    let f = obj(&data);
    let rows: Vec<_> = arr(&f["entries"]).iter().map(row).collect();
    let mut branches = Branches::genesis(Digest::parse(&rows[0].hash).unwrap());
    let branch = obj(&arr(&f["branches"])[1]);
    let name = BranchName::parse(text(&branch["name"])).unwrap();
    assert_eq!(name.as_str(), BRANCH);
    let from = Digest::parse(text(&branch["created_from"])).unwrap();
    let origin = EntryOrigin {
        kind: PrincipalKind::Agent,
        command: "gdt.eval_flatness".into(),
        major: 1,
        class: SideEffect::W2,
        branch: BRANCH.into(),
        source: EventSource::BusRoute,
        human_assertion: None,
    };
    branches.apply(&origin, &BranchEvent::Created { name, from }).unwrap();
    let mut objects = MemoryObjects::new();
    for (id, bytes) in obj(&f["objects"]) {
        assert_eq!(objects.put(text(bytes).as_bytes().to_vec()), Digest::parse(id).unwrap());
    }
    let commands = obj(&f["commands"]).iter().map(|(k, v)| (k.clone(), SideEffect::parse(text(v)).unwrap())).collect();
    Project { stream: text(&f["stream"]).into(), rows, branches, objects, commands }
}
