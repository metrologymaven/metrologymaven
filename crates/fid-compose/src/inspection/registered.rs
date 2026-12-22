//! Read-only snapshots of catalog sources. Handles go through the same root
//! resolver and verified-folder open as project.open_project.
use super::{field, text, Event, Uuid, V};
use crate::compose::RECORD_STREAM;
use fid_bus::policy::fs::{resolve_folder, Roots};
use fid_catalog::{
    index::{Change, JournalEntry, JournalView, Sources},
    CatalogEntryRow, CatalogError, CatalogText, DecisionOutcome, EntryStatus, EntryValue, EvaluationBasis,
    EvidenceLabels, Interpretation, RecordStatus, UecClass,
};
use fid_journal::{entry::Field, Journal, VerifiedEntry};
use fid_store::{OpenMode, Store};
use fid_types::Digest;
use std::{path::Path, sync::Arc};

pub(super) struct Approved(pub Arc<Roots>);
struct Snapshot {
    id: Uuid,
    store: Store,
    head: u64,
    hash: Option<Digest>,
    /// The states of the journal and what leads to each, read when the first undo is met.
    states: std::cell::OnceCell<fid_journal::undo::UndoTree>,
}

impl Approved {
    fn open(&self, handle: &str) -> Option<Store> {
        if let Some(relative) = handle.strip_prefix("root://") {
            let def = fid_project_cmd::lifecycle::open_project_def().ok()?;
            let actor = crate::host::resolve_principal(&crate::host::process_os_user().ok()?).ok()?;
            let folder = resolve_folder(&actor, &def, "source", &format!("root:{relative}"), &self.0)
                .ok()?
                .open_project()
                .ok()?;
            Store::open_at(&folder, OpenMode::Read).ok()
        } else {
            // The registration command permits only a confirmed human to
            // record an absolute path. No later query takes a path parameter.
            let path = Path::new(handle);
            if !path.is_absolute() {
                return None;
            }
            Store::open(path, OpenMode::Read).ok()
        }
    }
}
impl Sources for Approved {
    fn open_approved(&self, handle: &str) -> Option<Box<dyn JournalView + '_>> {
        let store = self.open(handle)?;
        let last = crate::compose::last_row(&store, None).ok()?;
        let (head, hash) = match last {
            Some((seq, value)) => (u64::try_from(seq).ok()?, Some(Digest::parse(&value).ok()?)),
            None => (0, None),
        };
        let id = match fid_project_cmd::lifecycle::read_store_identity(&store) {
            Ok(identity) => identity.project(),
            Err(_) => Uuid::parse(store.location().uuid()).ok()?,
        };
        Some(Box::new(Snapshot { id, store, head, hash, states: std::cell::OnceCell::new() }))
    }
}

fn corrupt() -> CatalogError {
    CatalogError::Corrupt("invalid catalog journal record".into())
}
fn row(v: &V, project_id: Uuid, journal_seq: u64, journal_entry_hash: Digest) -> Option<CatalogEntryRow> {
    let get = |k| text(v, k).map(CatalogText::new);
    let flag = |k| if let Ok(V::Bool(b)) = field(v, k) { Some(*b) } else { None };
    let value = match field(v, "value").ok()? {
        V::Null => None,
        data => {
            let si = match field(data, "si").ok()? {
                V::Num(s) | V::F64Bits(s) => *s,
                V::Str(bits) => f64::from_bits(u64::from_str_radix(bits.strip_prefix("f64:")?, 16).ok()?),
                _ => return None,
            };
            if !si.is_finite() {
                return None;
            }
            Some(EntryValue {
                literal: CatalogText::new(text(data, "literal")?),
                unit: CatalogText::new(text(data, "unit")?),
                si,
            })
        }
    };
    Some(CatalogEntryRow {
        project_id,
        record_id: get("record_id")?,
        part: get("part")?,
        revision: get("revision"),
        plan: get("plan")?,
        run: get("run")?,
        stage: get("stage")?,
        characteristic: get("characteristic")?,
        timestamp: get("timestamp")?,
        value,
        decision_outcome: DecisionOutcome::parse(text(v, "decision_outcome")?)?,
        rule_id: get("rule_id"),
        evaluation_basis: EvaluationBasis::parse(text(v, "evaluation_basis")?)?,
        uec_class: UecClass::parse(text(v, "uec_class")?)?,
        labels: EvidenceLabels {
            claimed: flag("claimed")?,
            declared_input: flag("declared_input")?,
            uncharacterized_input: flag("uncharacterized_input")?,
        },
        interpretation: Interpretation::parse(text(v, "interpretation")?)?,
        record_status: RecordStatus::Active,
        journal_seq,
        journal_entry_hash,
        entry_status: EntryStatus::Ok,
    })
}
fn decode(id: Uuid, mut entry: VerifiedEntry) -> Result<JournalEntry, CatalogError> {
    use fid_journal::entry::HeaderBody;
    let hash = Digest::from_bytes(entry.header.hash.0);
    let outputs = match &entry.header.body {
        HeaderBody::Command(command) => command.outputs.as_slice(),
        _ => &[],
    };
    let mut changes = Vec::new();
    let mut records = Vec::new();
    if let Some(V::Arr(events)) = entry.payload.values.remove(&Field::Events) {
        for event in events {
            let event = Event::from_value(event).map_err(|_| corrupt())?;
            let v = event.body();
            let next = match event.type_id().as_str() {
                "ResultRecordCommitted" | "ResultCommitted" => {
                    let result = row(v, id, entry.header.seq, hash).ok_or_else(corrupt)?;
                    records.push(result.record_id.clone());
                    changes.push(Change::Commit(Box::new(result)));
                    if let Some(raw) = text(v, "record_digest").or_else(|| text(v, "digest")) {
                        changes.push(Change::Output {
                            record: records.last().ok_or_else(corrupt)?.clone(),
                            digest: Digest::parse(raw).map_err(|_| corrupt())?,
                        });
                    }
                    continue;
                }
                kind @ ("import.results_csv@1" | "import.results_aqdef@1" | "import.results_dmis@1") => {
                    fid_catalog::index::transcription_changes(id, kind, v)?
                }
                "RecordVoided" => Change::Void(CatalogText::new(text(v, "record_id").ok_or_else(corrupt)?)),
                "RecordSuperseded" => {
                    // CORE.JRN.UNDO.SUPER names the old *output digest*.
                    // Only explicit legacy record-id events use an id.
                    if field(v, "old").is_ok() {
                        let supersession = fid_journal::supersede::Supersession::from_body(v).map_err(|_| corrupt())?;
                        Change::SupersedeDigest(supersession.old)
                    } else {
                        Change::Supersede(CatalogText::new(
                            text(v, "record_id").or_else(|| text(v, "target")).ok_or_else(corrupt)?,
                        ))
                    }
                }
                _ => continue,
            };
            changes.push(next);
        }
    }
    // A named release can follow the original measurement. Anonymous
    // outputs are unambiguous only with one output and one result.
    for output in outputs {
        let record = match (&output.entity, outputs.len(), records.as_slice()) {
            (Some(entity), _, _) => CatalogText::new(entity),
            (None, 1, [only]) => only.clone(),
            _ => continue,
        };
        changes.push(Change::Output { record, digest: Digest::from_bytes(output.digest.0) });
    }
    Ok(JournalEntry { hash, change: Change::Batch(changes) })
}
impl Snapshot {
    /// What an undo or redo changes: the commands of its branch that do not lead to the head any more, and
    /// those that do again. Commands of another branch count there as before.
    fn moved(&self, branch: &str, from: Digest, to: Digest) -> Result<Change, CatalogError> {
        let states = match self.states.get() {
            Some(states) => states,
            None => {
                let states =
                    fid_journal::undo::undo_store(&self.store, RECORD_STREAM, |_, _| false).map_err(|_| corrupt())?;
                self.states.get_or_init(|| states)
            }
        };
        let path = |state: Digest| states.entry_path(state).map_err(|_| corrupt());
        let (before, after) = (path(from)?, path(to)?);
        let same = before.iter().zip(&after).take_while(|(a, b)| a == b).count();
        let own = |hash: &Digest| -> Result<Option<u64>, CatalogError> {
            let found = self.store.read(|conn| {
                let mut st = conn.prepare("SELECT seq, branch FROM entries WHERE stream=?1 AND hash=?2")?;
                st.query_row([RECORD_STREAM, hash.as_str()], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
            });
            let (seq, of) = found.map_err(|_| corrupt())?;
            Ok(u64::try_from(seq).ok().filter(|_| of == branch))
        };
        let mut changes = Vec::new();
        for hash in before.iter().skip(same).rev() {
            if own(hash)?.is_some() {
                changes.push(Change::Withdraw(*hash));
            }
        }
        for hash in after.iter().skip(same) {
            if let Some(seq) = own(hash)? {
                let entry = self.read(seq)?;
                changes.push(Change::Again { seq, hash: entry.hash, change: Box::new(entry.change) });
            }
        }
        Ok(Change::Batch(changes))
    }
}
impl JournalView for Snapshot {
    fn project_id(&self) -> Uuid {
        self.id
    }
    fn head(&self) -> u64 {
        self.head
    }
    fn hash_at(&self, position: u64) -> Option<Digest> {
        if position > self.head || position == 0 {
            return None;
        }
        if position == self.head {
            return self.hash;
        }
        let seq = i64::try_from(position).ok()?;
        let hash = self
            .store
            .read(|conn| {
                let mut st = conn.prepare("SELECT hash FROM entries WHERE stream=?1 AND seq=?2")?;
                st.query_row((RECORD_STREAM, seq), |r| r.get::<_, String>(0))
            })
            .ok()?;
        Digest::parse(&hash).ok()
    }
    fn read(&self, position: u64) -> Result<JournalEntry, CatalogError> {
        if position == 0 || position > self.head {
            return Err(corrupt());
        }
        let after = if position == 1 {
            None
        } else {
            let hash = self.hash_at(position - 1).ok_or_else(corrupt)?;
            Some((position - 1, fid_journal::parse_digest(hash.as_str()).ok_or_else(corrupt)?))
        };
        let mut record = None;
        let mut moved = None;
        Journal::visit_verified_range(
            &self.store,
            RECORD_STREAM,
            after,
            i64::try_from(position).map_err(|_| corrupt())?,
            |entry| {
                if let fid_journal::entry::HeaderBody::HeadMove(to) = &entry.header.body {
                    let digest = |d: &fid_canon::Digest| Digest::from_bytes(d.0);
                    moved = Some((entry.header.branch.clone(), digest(&to.from), digest(&to.to)));
                }
                record = Some(decode(self.id, entry)?);
                Ok::<_, CatalogError>(())
            },
        )
        .map_err(|_| corrupt())??;
        let mut record: JournalEntry = record.ok_or_else(corrupt)?;
        if let Some((branch, from, to)) = moved {
            record.change = self.moved(&branch, from, to)?;
        }
        Ok(record)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fid_bus::handler::EventType;
    use fid_journal::{
        build,
        supersede::{Supersession, SUPERSEDE_RECORD},
        AiAssistance, CommandDraft, DraftBody, EntryDraft, EntryTime, Manifests, OsSalts, PrincipalDraft,
        PrincipalKind,
    };
    use fid_types::{Determinism, SideEffect};

    #[test]
    fn official_supersession_body_uses_the_released_output_not_the_chain_head() {
        let parent = fid_canon::Digest([7; 32]);
        let supersession = Supersession {
            head: Digest::from_bytes(parent.0),
            old: Digest::from_bytes([11; 32]),
            new: Digest::from_bytes([12; 32]),
        };
        let event = Event::new(EventType::new(supersession.type_id()).unwrap(), supersession.body());
        let reason = "corrected source reference";
        let draft = EntryDraft {
            stream: RECORD_STREAM.into(),
            branch: "main".into(),
            logical_parent: Some(parent),
            time: EntryTime { utc: "2026-11-20T10:00:00Z".into(), mono_ns: 42, sync: "synced".into() },
            principal: PrincipalDraft {
                kind: PrincipalKind::Human,
                identity: V::Str("operator".into()),
                on_behalf_of: None,
            },
            ai_assistance: AiAssistance::None,
            manifests: Manifests { registry: parent, kernel: parent },
            reason: Some(reason.into()),
            human_assertion: None,
            agent_coedited: false,
            body: DraftBody::Command(CommandDraft {
                id: SUPERSEDE_RECORD.into(),
                major: 1,
                class: SideEffect::W3,
                determinism: Determinism::D0,
                seed: 0,
                args: super::super::obj([
                    ("old", V::Str(supersession.old.to_string())),
                    ("new", V::Str(supersession.new.to_string())),
                    ("reason", V::Str(reason.into())),
                ]),
                events: vec![event.to_value()],
                inputs: vec![],
                consumed_r1: vec![],
                outputs: vec![],
                algorithms: vec![],
                event_sources: vec![],
            }),
        };
        let entry = build(&draft, 2, parent, &mut OsSalts).unwrap();
        let journal = decode(
            Uuid::from_u128(74),
            VerifiedEntry { header: entry.header, payload: entry.payload, decided_at: parent },
        )
        .unwrap();
        assert!(
            matches!(journal.change,Change::Batch(ref changes) if matches!(changes.as_slice(),[Change::SupersedeDigest(old)] if *old==supersession.old))
        );
    }
}
