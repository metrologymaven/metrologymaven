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
use fid_journal::entry::{Field, HeaderBody};
use fid_journal::promote::{PromoEvent, BRANCH_PROMOTED, PROTECTED_BRANCH_PROMOTED};
use fid_journal::{Journal, VerifiedEntry};
use fid_store::{OpenMode, Store};
use fid_types::Digest;
use std::{collections::BTreeSet, path::Path, sync::Arc};

/// The approved roots, and where to say what is found when a project is opened: nothing shows it afterwards.
pub(super) struct Approved(pub Arc<Roots>, pub crate::lifecycle::Warnings);
struct Snapshot {
    id: Uuid,
    store: Store,
    head: u64,
    hash: Option<Digest>,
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
        self.1.lock_taken(store.location().uuid(), store.lock_warnings());
        let last = crate::compose::last_row(&store, None).ok()?;
        let (head, hash) = match last {
            Some((seq, value)) => (u64::try_from(seq).ok()?, Some(Digest::parse(&value).ok()?)),
            None => (0, None),
        };
        let id = match fid_project_cmd::lifecycle::read_store_identity(&store) {
            Ok(identity) => identity.project(),
            Err(_) => Uuid::parse(store.location().uuid()).ok()?,
        };
        Some(Box::new(Snapshot { id, store, head, hash }))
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
/// The changes in `entry`. With `adopted` it is an entry of another branch that a promotion brought into
/// the working branch, and only its checks and decisions are new to the catalog.
fn decode(id: Uuid, entry: VerifiedEntry, adopted: bool) -> Result<JournalEntry, CatalogError> {
    use fid_journal::entry::HeaderBody;
    let (header, mut payload) = entry.into_parts();
    let hash = Digest::from_bytes(header.hash.0);
    let outputs = match &header.body {
        HeaderBody::Command(command) => command.outputs.as_slice(),
        _ => &[],
    };
    // The checks of an agent stay on its branch until that is promoted, and must not replace a result
    // of the working branch before.
    let counts = adopted || header.branch == crate::WORKING_BRANCH;
    let mut changes = Vec::new();
    let mut records = Vec::new();
    if let Some(V::Arr(events)) = payload.values.remove(&Field::Events) {
        for event in events {
            let event = Event::from_value(event).map_err(|_| corrupt())?;
            let v = event.body();
            let kind = event.type_id().as_str();
            let of_gdt = crate::gdt::is_check(kind) || crate::gdt::is_decision(kind);
            if (of_gdt && !counts) || (adopted && !of_gdt) {
                continue;
            }
            let next = match kind {
                "ResultRecordCommitted" | "ResultCommitted" => {
                    let result = row(v, id, header.seq, hash).ok_or_else(corrupt)?;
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
                kind if crate::gdt::is_check(kind) && !crate::gdt::has_record(v) => continue,
                kind if crate::gdt::is_check(kind) => {
                    let (result, digest) =
                        crate::gdt::catalog_row(id, v, hash, header.seq, &header.time.utc).ok_or_else(corrupt)?;
                    let record = result.record_id.clone();
                    records.push(record.clone());
                    changes.push(Change::Commit(Box::new(result)));
                    changes.push(Change::Output { record: record.clone(), digest });
                    let replaces = |old| Change::Replace { old: CatalogText::new(old), new: record };
                    changes.extend(crate::gdt::replaced(v).map(replaces));
                    continue;
                }
                kind if crate::gdt::is_decision(kind) => {
                    Change::Decided(crate::gdt::decided_on(v, hash).ok_or_else(corrupt)?)
                }
                kind @ ("import.results_csv@1" | "import.results_aqdef@1") => {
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
        let entry = self.entry(position)?;
        let hash = Digest::from_bytes(entry.header().hash.0);
        if let HeaderBody::HeadMove(moved) = &entry.header().body {
            let from = Digest::from_bytes(moved.from.0);
            let change = match entry.header().branch == crate::WORKING_BRANCH {
                true => self.moved(from, hash, position)?,
                false => Change::Other,
            };
            return Ok(JournalEntry { hash, change });
        }
        let mut changes = Vec::new();
        for position in self.adopted(&entry)? {
            changes.push(decode(self.id, self.entry(position)?, true)?.change);
        }
        changes.push(decode(self.id, entry, false)?.change);
        Ok(JournalEntry { hash, change: Change::Batch(changes) })
    }
}
/// Whether the catalog has nothing to do for it.
fn is_nothing(change: &Change) -> bool {
    match change {
        Change::Other => true,
        Change::Batch(all) => all.iter().all(is_nothing),
        _ => false,
    }
}

impl Snapshot {
    /// Undo and redo take the working branch from the state `from` to the one after the entry `to`, which is at
    /// `position`. If the catalog has something of the entries that went away or came back, it starts again with
    /// what the project says now; an undone check would count there for ever otherwise.
    fn moved(&self, from: Digest, to: Digest, position: u64) -> Result<Change, CatalogError> {
        let path = |state| -> Result<BTreeSet<Digest>, CatalogError> {
            Ok(crate::compose::path_to(&self.store, state).map_err(|_| corrupt())?.into_iter().collect())
        };
        let (before, now) = (path(from)?, path(to)?);
        let mut matters = false;
        for hash in before.symmetric_difference(&now) {
            matters |= !is_nothing(&self.read(self.position(hash)?)?.change);
        }
        if !matters {
            return Ok(Change::Other);
        }
        let mut all = vec![Change::Restart];
        for position in 1..position {
            let (header, _) = self.entry(position)?.into_parts();
            let hash = Digest::from_bytes(header.hash.0);
            let is_move = matches!(header.body, HeaderBody::HeadMove(_));
            if is_move || (header.branch == crate::WORKING_BRANCH && !now.contains(&hash)) {
                continue;
            }
            all.push(Change::At { position, hash, change: Box::new(self.read(position)?.change) });
        }
        Ok(Change::Batch(all))
    }

    /// Where in the journal the entry with this hash is.
    fn position(&self, hash: &Digest) -> Result<u64, CatalogError> {
        let position = self.store.read(|conn| {
            let sql = "SELECT seq FROM entries WHERE stream=?1 AND hash=?2";
            conn.query_row(sql, (RECORD_STREAM, hash.as_str()), |r| r.get::<_, i64>(0))
        });
        u64::try_from(position.map_err(|_| corrupt())?).map_err(|_| corrupt())
    }

    fn entry(&self, position: u64) -> Result<VerifiedEntry, CatalogError> {
        let after = if position <= 1 {
            None
        } else {
            let hash = self.hash_at(position - 1).ok_or_else(corrupt)?;
            Some((position - 1, fid_journal::parse_digest(hash.as_str()).ok_or_else(corrupt)?))
        };
        let mut found = None;
        Journal::visit_verified_range(
            &self.store,
            RECORD_STREAM,
            after,
            i64::try_from(position).map_err(|_| corrupt())?,
            |entry| {
                found = Some(entry);
                Ok::<_, CatalogError>(())
            },
        )
        .map_err(|_| corrupt())??;
        found.ok_or_else(corrupt)
    }

    /// The positions of the entries that `entry` brings into the working branch, if that is a promotion.
    /// They are on the branch of their agent, and this is the one place where the catalog takes them.
    fn adopted(&self, entry: &VerifiedEntry) -> Result<Vec<u64>, CatalogError> {
        let Some(V::Arr(events)) = entry.payload().values.get(&Field::Events) else { return Ok(Vec::new()) };
        let mut positions = Vec::new();
        for event in events {
            let event = Event::from_value(event.clone()).map_err(|_| corrupt())?;
            let kind = event.type_id().as_str();
            if ![BRANCH_PROMOTED, PROTECTED_BRANCH_PROMOTED].contains(&kind) {
                continue;
            }
            let PromoEvent::Promoted(promoted) = PromoEvent::from_parts(kind, event.body()).map_err(|_| corrupt())?
            else {
                continue;
            };
            if promoted.binding.target.as_str() != crate::WORKING_BRANCH {
                continue;
            }
            let path = |head| crate::compose::path_to(&self.store, head).map_err(|_| corrupt());
            // What the working branch had is in the catalog already.
            let had = promoted.binding.target_head.map_or(Ok(Vec::new()), path)?;
            let had: BTreeSet<_> = had.into_iter().collect();
            for hash in path(promoted.binding.source_head)?.iter().filter(|h| !had.contains(h)) {
                positions.push(self.position(hash)?);
            }
        }
        Ok(positions)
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
            manifests: Manifests { registry: parent, kernel: parent, kernel_state: None },
            reason: Some(reason.into()),
            human_assertion: None,
            agent_coedited: false,
            promoted: None,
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
                replay: None,
            }),
        };
        let entry = build(&draft, 2, parent, &mut OsSalts).unwrap();
        let journal =
            decode(Uuid::from_u128(74), VerifiedEntry::check(entry.header, entry.payload).unwrap(), false).unwrap();
        assert!(
            matches!(journal.change,Change::Batch(ref changes) if matches!(changes.as_slice(),[Change::SupersedeDigest(old)] if *old==supersession.old))
        );
    }
}
