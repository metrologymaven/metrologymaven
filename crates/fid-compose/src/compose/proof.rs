//! What has to hold before a replay may say `IDENTICAL` (spec node `CORE.RPL.EXEC.REPORT`, "What is
//! proven"): the check of the whole journal, which comes before anything is replayed, and what the
//! report says that it does not show.

use super::*;
use fid_bus::handler::CancelToken;
use fid_journal::replay::does_not_show;
use fid_journal::verify::{verify_store_with, Walked, AGENT_MAX_ENTRIES, DEFAULT_MAX_BLOBS};
use fid_journal_cmd::ReplayQuery;
use fid_replay::run::Span;

/// What the check of the journal gave.
#[derive(Default)]
pub(super) enum Chain {
    #[default]
    NotChecked,
    /// It could not be checked to its end.
    Unknown(String),
    Checked(VerifyReport),
}

/// The check of the whole journal, for the replay of a span.
#[derive(Default)]
pub(super) struct Proof {
    pub(super) chain: Chain,
    /// What an entry of the span has lost, by its sequence.
    pub(super) lost: BTreeMap<u64, String>,
    /// How many entries of the journal have lost something that the chain cannot tell, and the first.
    others: u64,
    first: Option<(u64, String)>,
    /// A row that names an entry which is not there.
    orphan: Option<String>,
    /// The entries of the span on its branch.
    pub(super) entries: u64,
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
    if !named.is_subset(entry.refs) {
        return Err("missing: the project does not list a blob that the entry names".to_string());
    }
    if named.len() < entry.refs.len() {
        // Some commands name a record of their own at another place of the payload.
        payload.values().for_each(|v| digests(v, &mut named));
        if !entry.refs.is_subset(&named) {
            return Err("damaged: the project lists a blob for the entry that it does not name".to_string());
        }
    }
    Ok(())
}

/// The tables whose rows name an entry.
const NAMING: [&str; 6] = ["entry_blobs", "heads", "snapshots", "checkpoints", "idempotency", "settings_current"];

/// The table with a row that names an entry which is not there. Somebody has removed the entry.
fn orphans(store: &Store) -> Result<Option<&'static str>, BusError> {
    for table in NAMING {
        let sql = format!(
            "SELECT EXISTS (SELECT 1 FROM {table} t WHERE NOT EXISTS (SELECT 1 FROM entries e WHERE e.hash = t.entry_hash))"
        );
        if store.read(|conn| conn.query_row(&sql, [], |r| r.get::<_, bool>(0))).map_err(storage)? {
            return Ok(Some(table));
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
        let mut each = |entry: Walked<'_>| {
            let inside = (span.from_seq..=span.to_seq).contains(&entry.seq);
            if inside && entry.branch == span.branch {
                proof.entries += 1;
            }
            let Err(why) = lacks(&entry) else { return };
            proof.others += 1;
            proof.first.get_or_insert_with(|| (entry.seq, why.clone()));
            if inside {
                proof.lost.insert(entry.seq, why);
            }
        };
        let checked = verify_store_with(store, RECORD_STREAM, &opts, &mut each);
        proof.chain = match checked {
            Ok(report) => {
                if let Some((seq, why)) = report.failure.as_ref().and_then(|f| Some((f.seq?, f.to_string()))) {
                    proof.lost.entry(seq).or_insert_with(|| format!("damaged: {why}"));
                }
                Chain::Checked(report)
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
                Ok(Some(table)) => {
                    proof.orphan = Some(format!("damaged: a row of the table {table} names an entry that is gone"));
                }
                Err(e) => proof.chain = Chain::Unknown(e.to_string()),
            }
        }
        proof
    }

    /// Points 1 and 2 of the list.
    pub(super) fn holds(&self) -> bool {
        self.others == 0 && self.orphan.is_none() && matches!(&self.chain, Chain::Checked(report) if report.ok())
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

    /// What the outcome does not show, in words.
    pub(super) fn limits(&self, query: &ReplayQuery) -> CValue {
        let part = query.from_seq.is_some() || query.to_seq.is_some();
        let after = match &self.chain {
            Chain::Checked(report) => report.checked.after_checkpoint,
            Chain::NotChecked | Chain::Unknown(_) => None,
        };
        CValue::Arr(does_not_show(part, after, query.trusted_head.is_some()).into_iter().map(CValue::Str).collect())
    }
}
