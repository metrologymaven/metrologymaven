//! The fixture is a deterministic script, built and committed by the real journal codec.
use fid_bus::{
    error::BusError,
    handler::{CancelToken, HandlerCtx},
    principal::{Channel, ChannelKind, Identity, PrincipalId, SessionId, SessionKey, SessionTable},
};
use fid_canon::{parse, CValue};
use fid_inbox::{
    list::{snapshot, ProposalSummary},
    EntrySource,
};
use fid_journal::{
    branch::{self, BranchName, Branches, EntryOrigin},
    AiAssistance, CommandDraft, DraftBody, EntryDraft, EntryError, EntryTime, EventSource, Field, Manifests,
    PrincipalDraft, Salt, SaltSource, VerifiedEntry,
};
use fid_journal_cmd::BranchSource;
use fid_types::{Determinism, Digest, PrincipalKind, SideEffect};
use std::sync::{Arc, Mutex};

pub fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
pub fn string(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}
pub fn get<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(m) = v else { panic!("expected object") };
    &m[key]
}
pub fn str_of(v: &CValue) -> &str {
    let CValue::Str(s) = v else { panic!("expected text") };
    s
}
fn canon(d: Digest) -> fid_canon::Digest {
    fid_canon::Digest(d.to_bytes())
}

struct Person(ChannelKind, SessionKey);
impl Channel for Person {
    fn kind(&self) -> ChannelKind {
        self.0
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(Identity::new(PrincipalId::new("reviewer").unwrap()))
    }
    fn session(&self) -> &SessionKey {
        &self.1
    }
}
pub fn ctx(kind: ChannelKind) -> HandlerCtx {
    let mut table = SessionTable::new();
    let key = table.open_session(SessionId::new("inbox-test").unwrap()).unwrap();
    HandlerCtx::derive(&table, &Person(kind, key), 0, CancelToken::never()).unwrap()
}

struct Salts(u8);
impl SaltSource for Salts {
    fn salt(&mut self, _: Field) -> Result<Salt, EntryError> {
        self.0 += 1;
        Ok(Salt([self.0; 16]))
    }
}

pub struct Record {
    pub branches: Branches,
    pub entries: Vec<VerifiedEntry>,
    pub next_outputs: Vec<fid_journal::OutputDigest>,
}
impl Record {
    pub fn new() -> Self {
        Self { branches: Branches::genesis(Digest::from_bytes([23; 32])), entries: vec![], next_outputs: vec![] }
    }
    pub fn main(&self) -> Digest {
        self.branches.head("main").unwrap()
    }

    pub fn append(
        &mut self,
        branch: &str,
        command: &str,
        class: SideEffect,
        model: &str,
        args: CValue,
        events: Vec<CValue>,
    ) -> Digest {
        let agent = branch.starts_with("agent/");
        let seq = self.entries.len() as u64 + 1;
        let parent = canon(self.branches.head(branch).unwrap());
        // The head of an empty journal is no entry, and nothing follows from it.
        let known = self.entries.iter().any(|e| e.header().hash == parent);
        let prev = self.entries.last().map(|e| e.header().hash).unwrap_or(fid_journal::GENESIS_PREV);
        let draft = EntryDraft {
            stream: "record".into(),
            branch: branch.to_string(),
            logical_parent: known.then_some(parent),
            time: EntryTime { utc: format!("2026-12-01T12:00:{seq:02}Z"), mono_ns: seq, sync: "local".into() },
            principal: PrincipalDraft {
                kind: if agent { PrincipalKind::Agent } else { PrincipalKind::Human },
                identity: obj([("declared_model", string(model))]),
                on_behalf_of: None,
            },
            ai_assistance: if agent { AiAssistance::Authored } else { AiAssistance::None },
            manifests: Manifests {
                registry: fid_canon::Digest([1; 32]),
                kernel: fid_journal::NO_KERNEL_MANIFEST,
                kernel_state: None,
            },
            reason: None,
            human_assertion: None,
            agent_coedited: false,
            promoted: None,
            body: DraftBody::Command(CommandDraft {
                id: command.to_owned(),
                major: 1,
                class,
                determinism: Determinism::D0,
                seed: 0,
                args,
                events,
                inputs: vec![],
                consumed_r1: vec![],
                outputs: std::mem::take(&mut self.next_outputs),
                algorithms: vec![],
                event_sources: vec![],
                replay: None,
            }),
        };
        let entry = fid_journal::build(&draft, seq, prev, &mut Salts(0)).unwrap();
        let replay = fid_journal::build(&draft, seq, prev, &mut entry.payload.recorded_salts()).unwrap();
        assert_eq!(entry, replay, "IDENTICAL");
        let head = Digest::from_bytes(entry.header.hash.0);
        self.entries.push(VerifiedEntry::check(entry.header, entry.payload).unwrap());
        self.branches.set_head(&BranchName::parse(branch).unwrap(), head).unwrap();
        head
    }
    pub fn branch(&mut self, client: &str) {
        let name = format!("agent/{client}/1");
        let create = branch::plan_agent_branch(&self.branches, client, 1, self.main(), &|_| false).unwrap();
        let route = EntryOrigin {
            kind: PrincipalKind::Agent,
            command: "project.set_tags".into(),
            major: 1,
            class: SideEffect::W2,
            branch: name,
            source: EventSource::BusRoute,
            human_assertion: None,
        };
        self.branches.apply(&route, &create).unwrap();
    }

    pub fn fixture(count: usize) -> Self {
        let mut journal = Self::new();
        let CValue::Arr(branches) =
            parse(include_bytes!("../../../../fixtures/viz/inbox-3branches/commands.json")).unwrap()
        else {
            panic!()
        };
        for branch in branches.iter().take(count) {
            let client = str_of(get(branch, "client"));
            journal.branch(client);
            let CValue::Arr(commands) = get(branch, "commands") else { panic!() };
            for command in commands {
                let CValue::Arr(pair) = command else { panic!() };
                let class = SideEffect::parse(str_of(&pair[0])).unwrap();
                let args = if pair[1] == CValue::Null { obj([]) } else { obj([("span_id", pair[1].clone())]) };
                journal.append(
                    &format!("agent/{client}/1"),
                    "project.set_tags",
                    class,
                    str_of(get(branch, "model")),
                    args,
                    vec![],
                );
            }
        }
        journal
    }
}

pub struct Source(pub Mutex<Record>);
impl Source {
    pub fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(Record::fixture(3))))
    }
    pub fn rows(&self) -> Vec<ProposalSummary> {
        snapshot(&self.branches().unwrap(), self, "main").unwrap()
    }
}
impl EntrySource for Source {
    fn visit(&self, visitor: &mut dyn FnMut(VerifiedEntry) -> Result<(), BusError>) -> Result<(), BusError> {
        for e in &self.0.lock().unwrap().entries {
            visitor(e.clone())?;
        }
        Ok(())
    }
}
impl BranchSource for Source {
    fn branches(&self) -> Result<Branches, BusError> {
        Ok(self.0.lock().unwrap().branches.clone())
    }
    fn is_head(&self, d: &Digest) -> Result<bool, BusError> {
        Ok(self.branches()?.knows_head(d))
    }
}
