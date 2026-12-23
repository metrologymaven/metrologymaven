//! What has to hold before a replay may say `IDENTICAL` (spec node `CORE.RPL.EXEC.REPORT`, "What is
//! proven"): the check of the whole journal, which comes before anything is replayed, and what the
//! report says that it does not show.

use super::*;
use fid_bus::handler::CancelToken;
use fid_journal::replay::{does_not_show, NotShown};
use fid_journal::verify::{verify_store_with, VerifyReport, Walked, AGENT_MAX_ENTRIES, DEFAULT_MAX_BLOBS};
use fid_journal::{
    AiAssistance, CommandDraft, DraftBody, EntryDraft, Field, HeaderBody, PrincipalDraft, VerifiedEntry,
};
use fid_journal_cmd::ReplayQuery;
use fid_project::lifecycle::{Genesis, IdentityReader, JournalEntry, PROJECT_SAVED_AS};
use fid_project_cmd::lifecycle::StoreRecordBlobs;
use fid_replay::run::Span;
use fid_types::{Determinism, SideEffect};

/// What the check of the journal gave.
#[derive(Clone, Default)]
pub(super) enum Chain {
    #[default]
    NotChecked,
    /// It could not be checked to its end.
    Unknown(String),
    Checked(Box<VerifyReport>),
}

/// The check of the whole journal, for the replay of a span.
#[derive(Clone, Default)]
pub(super) struct Proof {
    pub(super) chain: Chain,
    /// What an entry of the span has lost, by its sequence.
    pub(super) lost: BTreeMap<u64, String>,
    /// How many entries of the journal have lost something that the chain cannot tell, and the first.
    others: u64,
    first: Option<(u64, String)>,
    /// What the tables say that no program has written.
    orphan: Option<String>,
    /// The projects that the journal comes from, the oldest first and this one last, with the first
    /// sequence of each. Empty for a project that no command has made.
    projects: Vec<(u64, String)>,
    /// The entries of the span on its branch.
    pub(super) entries: u64,
    /// What to say of the entry of a newer version of the program at which the check ended.
    pub(super) newer: Option<String>,
}

/// Every digest that `value` holds as a text.
fn digests(value: &CValue, out: &mut BTreeSet<[u8; 32]>) {
    // The depth of a payload is bounded where it is read.
    match value {
        CValue::Str(s) => out.extend(fid_types::Digest::parse(s).ok().map(|d| d.to_bytes())),
        CValue::Arr(items) => items.iter().for_each(|v| digests(v, out)),
        CValue::Obj(fields) => fields.values().for_each(|v| digests(v, out)),
        _ => {}
    }
}

/// What an entry that fits its header lacks all the same.
fn lacks(entry: &Walked<'_>) -> Result<(), String> {
    let payload = entry.payload.ok_or("missing: the payload is not in the project")?;
    let mut named = BTreeSet::new();
    if let Some(CValue::Arr(events)) = payload.get("events") {
        let events: Vec<Event> = events
            .iter()
            .map(|e| Event::from_value(e.clone()))
            .collect::<Result<_, _>>()
            .map_err(|e| format!("damaged: an event cannot be read: {e}"))?;
        let refs = fid_bus::pipeline::project_blob_refs(&events).map_err(|e| format!("damaged: {e}"))?;
        named.extend(refs.iter().map(|d| d.0));
    }
    let empty = BTreeMap::new();
    let command = match entry.header.get("command") {
        Some(CValue::Obj(command)) => command,
        _ => &empty,
    };
    let id = match (command.get("id"), command.get("major")) {
        (Some(CValue::Str(id)), Some(CValue::Num(major))) => format!("{id}@{major}"),
        _ => String::new(),
    };
    // The record of a project is named by the output of its entry.
    let outputs = command.get("outputs").unwrap_or(&CValue::Null);
    if makes_a_project(&id) {
        digests(outputs, &mut named);
    }
    if !named.is_subset(entry.refs) {
        return Err("missing: the project does not list a blob that the entry names".to_string());
    }
    if named.len() < entry.refs.len() {
        return Err("damaged: the project lists a blob for the entry that it does not name".to_string());
    }
    Ok(())
}

/// The tables whose rows name an entry.
const NAMING: [&str; 6] = ["entry_blobs", "heads", "snapshots", "checkpoints", "idempotency", "settings_current"];

/// The type of every column that a replay reads and that the program always fills.
const TYPES: [(&str, &str, &str); 15] = [
    ("entries", "seq", "integer"),
    ("entries", "hash", "text"),
    ("entries", "stream", "text"),
    ("entries", "branch", "text"),
    ("entries", "kind", "text"),
    ("entries", "prev_hash", "text"),
    ("entries", "header", "blob"),
    ("entry_blobs", "entry_hash", "text"),
    ("entry_blobs", "role", "text"),
    ("entry_blobs", "digest", "text"),
    ("checkpoints", "stream", "text"),
    ("checkpoints", "entry_hash", "text"),
    ("checkpoints", "body", "blob"),
    ("heads", "branch", "text"),
    ("heads", "entry_hash", "text"),
];

/// What the tables say that no program has written: a row that names an entry or a checkpoint which is not
/// there, so somebody has removed it, or a value of another type.
fn orphans(store: &Store) -> Result<Option<String>, BusError> {
    for table in NAMING {
        let sql = format!(
            "SELECT EXISTS (SELECT 1 FROM {table} t WHERE NOT EXISTS (SELECT 1 FROM entries e WHERE e.hash = t.entry_hash))"
        );
        if store.read(|conn| conn.query_row(&sql, [], |r| r.get::<_, bool>(0))).map_err(storage)? {
            return Ok(Some(format!("a row of the table {table} names an entry that is gone")));
        }
    }
    let sql = "SELECT EXISTS (SELECT 1 FROM anchors a WHERE NOT EXISTS \
               (SELECT 1 FROM checkpoints c WHERE c.id = a.checkpoint_id))";
    if store.read(|conn| conn.query_row(sql, [], |r| r.get::<_, bool>(0))).map_err(storage)? {
        return Ok(Some("a row of the table anchors names a checkpoint that is gone".to_string()));
    }
    // The chain reads every column whatever its type is, and the replay does not.
    for (table, column, of) in TYPES {
        let sql = format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE typeof({column}) <> '{of}')");
        if store.read(|conn| conn.query_row(&sql, [], |r| r.get::<_, bool>(0))).map_err(storage)? {
            return Ok(Some(format!("the column {column} of the table {table} holds a value of another type")));
        }
    }
    Ok(None)
}

impl Proof {
    /// Checks the journal in `store` to its last entry.
    pub(super) fn of(store: &Store, span: &Span, cancel: &CancelToken) -> Proof {
        let mut proof = Proof::default();
        let flag = cancel.clone();
        let opts = VerifyOptions {
            max_entries: AGENT_MAX_ENTRIES,
            max_blobs: DEFAULT_MAX_BLOBS,
            cancel: Some(Arc::new(move || flag.is_cancelled())),
            ..VerifyOptions::default()
        };
        // The same reading that opening a project uses. It ends with the first entry that does not agree.
        let mut identity = Some(IdentityReader::new(StoreRecordBlobs(store.blobs())));
        let mut geneses: Vec<Genesis> = Vec::new();
        let mut each = |entry: Walked<'_>| {
            let read = identity.as_mut().map(|reader| {
                let promoted_from = match entry.header.get("promoted_from") {
                    Some(CValue::Str(s)) => parse_digest(s),
                    _ => None,
                };
                reader.push(&JournalEntry {
                    header: CValue::Obj(entry.header.clone()),
                    payload: entry.payload.map(|p| CValue::Obj(p.clone())),
                    promoted_from,
                })?;
                if let Some(genesis) = reader.current().filter(|g| geneses.last() != Some(*g)) {
                    geneses.push(*genesis);
                }
                Ok::<(), fid_project::lifecycle::IdentityError>(())
            });
            let identified = read.unwrap_or(Ok(())).map_err(|e| {
                identity = None;
                format!("the identity of the project does not agree: {e}")
            });
            let inside = (span.from_seq..=span.to_seq).contains(&entry.seq);
            if inside && entry.branch == span.branch {
                proof.entries += 1;
            }
            let Err(why) = lacks(&entry).and(identified) else { return };
            proof.others += 1;
            proof.first.get_or_insert_with(|| (entry.seq, why.clone()));
            if inside {
                proof.lost.insert(entry.seq, why);
            }
        };
        let checked = verify_store_with(store, RECORD_STREAM, &opts, &mut each);
        // A copy starts with the header of its session, after everything that it was copied from.
        let starts = |i: usize, g: &Genesis| if i == 0 { 1 } else { g.seq.saturating_sub(1) };
        proof.projects =
            geneses.iter().enumerate().map(|(i, g)| (starts(i, g), g.record.project.to_string())).collect();
        let newer = |report: &VerifyReport| Some(report.failure.as_ref()?.newer()?.to_string());
        proof.chain = match checked {
            Ok(report) if newer(&report).is_some() => {
                proof.newer = newer(&report);
                Chain::Unknown(proof.newer.clone().unwrap_or_default())
            }
            Ok(report) => {
                if let Some((seq, why)) = report.failure.as_ref().and_then(|f| Some((f.seq?, f.to_string()))) {
                    proof.lost.entry(seq).or_insert_with(|| format!("damaged: {why}"));
                }
                Chain::Checked(Box::new(report))
            }
            Err(ReadError::Cancelled) => Chain::Unknown("the replay was cancelled".to_string()),
            Err(ReadError::InputLimit(why)) => Chain::Unknown(format!(
                "resource: the journal has {why}, which is a limit of the replay and no damage in the project"
            )),
            Err(e) => Chain::Unknown(e.to_string()),
        };
        if matches!(&proof.chain, Chain::Checked(report) if report.ok()) {
            match orphans(store) {
                Ok(None) => {}
                Ok(Some(why)) => proof.orphan = Some(format!("damaged: {why}")),
                Err(e) => proof.chain = Chain::Unknown(e.to_string()),
            }
        }
        proof
    }

    /// Points 1 and 2 of the list.
    pub(super) fn holds(&self) -> bool {
        self.others == 0 && self.orphan.is_none() && matches!(&self.chain, Chain::Checked(report) if report.ok())
    }

    /// Something was looked at and does not hold.
    pub(super) fn damaged(&self) -> bool {
        matches!(self.chain, Chain::Checked(_)) && !self.holds()
    }

    /// The first entry from which on the inputs of a replay may be damaged. A checkpoint or a row of the
    /// heads is no input.
    pub(super) fn sound_below(&self) -> u64 {
        let of_chain = match &self.chain {
            Chain::Checked(report) => match &report.failure {
                None => u64::MAX,
                Some(f) => f.seq.unwrap_or(u64::MAX),
            },
            Chain::NotChecked | Chain::Unknown(_) => 0,
        };
        of_chain.min(self.first.as_ref().map_or(u64::MAX, |(seq, _)| *seq))
    }

    /// The member `journal` of the report.
    pub(super) fn to_value(&self) -> CValue {
        let text = |s: &str| CValue::Str(s.to_string());
        let number = |n: u64| CValue::Str(n.to_string());
        let mut out = BTreeMap::new();
        let mut put = |k: &str, v: CValue| {
            out.insert(k.to_string(), v);
        };
        let state = match &self.chain {
            Chain::NotChecked => "not_checked",
            Chain::Unknown(why) => {
                put("reason", text(why));
                "not_checked"
            }
            Chain::Checked(report) => {
                put("entries", number(report.checked.entries));
                for (k, v) in [
                    ("last_checkpoint", report.checked.last_checkpoint),
                    ("after_checkpoint", report.checked.after_checkpoint),
                ] {
                    if let Some(v) = v {
                        put(k, number(v));
                    }
                }
                if self.holds() {
                    "sound"
                } else {
                    "damaged"
                }
            }
        };
        put("state", text(state));
        // The one that comes first in the journal; a failure without an entry comes before all.
        let chain = match &self.chain {
            Chain::Checked(report) => report.failure.as_ref().map(|f| (f.seq, f.to_string())),
            Chain::NotChecked | Chain::Unknown(_) => None,
        };
        let chain = chain.or_else(|| Some((None, self.orphan.clone()?)));
        let own = self.first.as_ref().map(|(seq, why)| (Some(*seq), why.clone()));
        let first = match (chain, own) {
            (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
            (a, b) => a.or(b),
        };
        if let Some((seq, why)) = first {
            put("reason", text(&why));
            if let Some(seq) = seq {
                put("seq", number(seq));
            }
        }
        CValue::Obj(out)
    }

    /// The member `projects` of the report.
    pub(super) fn projects(&self) -> CValue {
        let item = |(from, project): &(u64, String)| {
            CValue::Obj(BTreeMap::from([
                ("from_seq".to_string(), CValue::Str(from.to_string())),
                ("project".to_string(), CValue::Str(project.clone())),
            ]))
        };
        CValue::Arr(self.projects.iter().map(item).collect())
    }

    /// Nothing was checked, because of `why`.
    pub(super) fn none(why: &str) -> Proof {
        Proof { chain: Chain::Unknown(why.to_string()), ..Proof::default() }
    }

    /// The first entry that this project made itself. Those before it were copied from another one, which had another
    /// namespace.
    pub(super) fn own_from(&self) -> u64 {
        self.projects.last().map_or(0, |(from, _)| *from)
    }

    /// What the outcome does not show, in words. `head` is the last entry that was replayed, if it has the
    /// hash that the caller trusts. `from_events` entries had their new IDs taken from their events.
    pub(super) fn limits(&self, query: &ReplayQuery, head: Option<u64>, from_events: usize) -> CValue {
        let checked = match &self.chain {
            Chain::Checked(report) => Some(&report.checked),
            Chain::NotChecked | Chain::Unknown(_) => None,
        };
        let ends = matches!(&self.chain, Chain::Checked(report) if report.ok());
        let shown = NotShown {
            stopped: checked.is_some() && !ends,
            checked: checked.is_some(),
            part: query.from_seq.is_some() || query.to_seq.is_some(),
            after: checked.and_then(|c| c.after_checkpoint),
            // Only the last entry of the journal tells that nothing came after it.
            whole: head.is_some() && head == checked.map(|c| c.entries),
            copied: self.projects.last().filter(|(from, _)| *from > 1).map(|(from, _)| *from),
        };
        let mut not = does_not_show(&shown);
        if from_events > 0 {
            not.push(format!(
                "{from_events} entries have no record of what their command read, and name another version of the program. \
                 Their commands read nothing but new IDs, which were taken from the events (`ids_from_events`). \
                 Everything else was calculated again and compared, with the whole entry. Other entries without such a \
                 record are not replayed."
            ));
        }
        CValue::Arr(not.into_iter().map(CValue::Str).collect())
    }
}

// ------------------------------------------------------------------ the entries that make a project

/// The commands that append their own entry, some of them in the journal of another project. Nothing runs
/// them again. That their entries agree with the project is what [`Proof`] checks.
pub(super) fn makes_a_project(command: &str) -> bool {
    fid_bus::handler::OWN_ENTRY_COMMANDS.iter().any(|(id, _)| *id == command)
}

/// Why the command of `entry` would have refused its parameters.
pub(super) fn refused_parameters(entry: &VerifiedEntry) -> Option<String> {
    let args = match entry.payload().values.get(&Field::Args) {
        Some(CValue::Obj(args)) => args,
        _ => return Some("the parameters are not in the project".to_string()),
    };
    if let Some(CValue::Str(label)) = args.get("label") {
        if let Err(e) = fid_project_cmd::lifecycle::validate_label(label) {
            return Some(format!("the command refuses the label: {e}"));
        }
    }
    let Some(CValue::Str(target)) = args.get("target") else { return Some("the entry names no target".to_string()) };
    if target.is_empty() {
        return Some("the target is empty".to_string());
    }
    if fid_types::kept_path(target) != *target {
        return Some("the entry holds a whole path; the program that recorded it did not shorten it".to_string());
    }
    if let Some(name) = target.strip_prefix(fid_types::FILE_LABEL) {
        // Of a path, which only a person may give.
        let person = entry.header().principal.kind == fid_types::PrincipalKind::Human;
        let whole = !name.is_empty() && !name.contains(['/', '\\']);
        return (!person || !whole).then(|| "nobody but a person can have given the target as a path".to_string());
    }
    let handle = target.replacen("root://", "root:", 1).replacen("root:", "root://", 1);
    let named = fid_io_reg::RootHandle::parse(&handle).is_ok_and(|h| !h.rel.components().is_empty());
    (!named).then(|| "the target is no handle of a folder below an approved root".to_string())
}

/// The head that the entry of a save-as in its source names. The check of the journal has compared it with
/// what is before the entry: between the two is at most the header of the session (D-077, 6).
pub(super) fn copied_at(entry: &VerifiedEntry) -> Option<Digest> {
    let Some(CValue::Arr(events)) = entry.payload().values.get(&Field::Events) else { return None };
    let [CValue::Obj(event)] = events.as_slice() else { return None };
    let (Some(CValue::Str(kind)), Some(CValue::Obj(body))) = (event.get("type"), event.get("body")) else {
        return None;
    };
    match body.get("head") {
        Some(CValue::Str(head)) if kind == PROJECT_SAVED_AS => parse_digest(head),
        _ => None,
    }
}

/// The members of the header of `entry` that its command does not write so. [`Proof`] has compared the
/// parameters, the event, the output and the record; here the whole entry is built again from them.
/// `before` is the last entry of its branch before it, or for the entry of a save-as in its source the last
/// one up to the head that [`copied_at`] names.
pub(super) fn not_as_written(entry: &VerifiedEntry, before: Digest) -> Result<Vec<String>, String> {
    let header = entry.header();
    let HeaderBody::Command(recorded) = &header.body else { return Err("the entry holds no command".to_string()) };
    let value = |field: Field| entry.payload().values.get(&field).cloned();
    let (Some(args), Some(CValue::Arr(events)), Some(identity)) =
        (value(Field::Args), value(Field::Events), value(Field::Identity))
    else {
        return Err("the payload is not complete".to_string());
    };
    let create = recorded.id == fid_project::lifecycle::CREATE_PROJECT;
    let draft = EntryDraft {
        stream: RECORD_STREAM.to_string(),
        branch: WORKING_BRANCH.to_string(),
        logical_parent: (!create).then_some(before),
        time: header.time.clone(),
        principal: PrincipalDraft { kind: header.principal.kind, identity, on_behalf_of: value(Field::OnBehalfOf) },
        ai_assistance: AiAssistance::None,
        manifests: header.manifests,
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: recorded.id.clone(),
            major: recorded.major,
            class: if create { SideEffect::W2 } else { SideEffect::W1 },
            determinism: Determinism::D0,
            seed: 0,
            args,
            events,
            inputs: Vec::new(),
            consumed_r1: Vec::new(),
            outputs: recorded.outputs.clone(),
            algorithms: Vec::new(),
            event_sources: Vec::new(),
            replay: None,
        }),
    };
    super::replay::fields_that_differ(draft, entry)
}
