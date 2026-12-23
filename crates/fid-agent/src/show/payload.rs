//! Read the latest committed attachment after compute_impact has verified the journal.
//! AGENT.PROPOSE.SHOW-002: staleness is branch-local and starts at the bound head.

use crate::impact::{ImpactError, ImpactProject, ObjectRead};
use crate::propose::{ATTACH_BRIEF, MAX_BRIEF_BYTES, MAX_BRIEF_DEPTH};
use fid_canon::{digest_bytes, parse_with_limits, to_canonical_bytes, CValue, MAX_DEPTH};
use fid_journal::branch::{BranchEvent, Owner, BRANCH_CREATED};
use fid_journal::diff::DiffError;
use fid_journal::verify::{StoredEntry, MAX_HEADER_BYTES};
use fid_journal::{verify_commitment, EntryHeader, EntryPayload, EventSource, Field, HeaderBody, Salt};
use fid_types::Digest;
use fid_uuid::Uuid;

// A full BriefEntry repeats the brief in the event. Allow room for the other openings.
const MAX_PAYLOAD_BYTES: usize = 2 * MAX_BRIEF_BYTES + 64 * 1024;

fn invariant(reason: &'static str) -> ImpactError {
    ImpactError::Journal(DiffError::Tampered(reason.into()))
}

fn open(project: &ImpactProject<'_>, row: &StoredEntry, header: &EntryHeader) -> Result<EntryPayload, ImpactError> {
    let mut refs = row.refs.iter().filter(|(role, _)| role == "payload");
    let (Some((_, key)), None) = (refs.next(), refs.next()) else {
        return Err(invariant("attach requires exactly one payload reference"));
    };
    let digest = Digest::parse(key).map_err(|_| invariant("invalid attach payload reference"))?;
    let invalid = || ImpactError::RecordInvalid { digest, reason: "invalid attach payload or commitment".into() };
    let bytes = match project.objects.read_object(&digest, MAX_PAYLOAD_BYTES) {
        ObjectRead::Missing => return Err(ImpactError::RecordMissing { digest }),
        ObjectRead::TooLarge => return Err(ImpactError::InputLimit("attach payload")),
        ObjectRead::Corrupt(_) => return Err(invalid()),
        ObjectRead::Unavailable(_) => return Err(ImpactError::Storage("cannot read attach payload".into())),
        ObjectRead::Bytes(bytes) => bytes,
    };
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err(ImpactError::InputLimit("attach payload"));
    }
    if Digest::from_bytes(digest_bytes(&bytes).0) != digest {
        return Err(invalid());
    }
    let value = parse_with_limits(&bytes, MAX_PAYLOAD_BYTES, MAX_BRIEF_DEPTH + 4).map_err(|_| invalid())?;
    if to_canonical_bytes(&value).map_err(|_| invalid())? != bytes {
        return Err(invalid());
    }
    let CValue::Obj(mut values) = value else { return Err(invalid()) };
    let Some(CValue::Obj(mut salts)) = values.remove("salts") else { return Err(invalid()) };
    let mut payload = EntryPayload::default();
    for &field in Field::ALL {
        if header.commitment(field).is_none() {
            continue;
        }
        let Some(CValue::Str(hex)) = salts.remove(field.as_str()) else { return Err(invalid()) };
        let salt = Salt::from_hex(&hex).map_err(|_| invalid())?;
        let value = values.remove(field.as_str()).ok_or_else(invalid)?;
        verify_commitment(header, field, Some(&salt), Some(&value)).map_err(|_| invalid())?;
        payload.salts.insert(field, salt);
        payload.values.insert(field, value);
    }
    if !values.is_empty() || !salts.is_empty() {
        return Err(invalid());
    }
    Ok(payload)
}

// The bus commits Event::to_value() envelopes. Keep the bare event body readable for
// older single-event attachments, but never accept an envelope with a different type.
fn envelope<'a>(event: &'a CValue, expected: &str) -> Option<&'a CValue> {
    let CValue::Obj(fields) = event else { return None };
    if fields.len() != 2 || !matches!(fields.get("type"), Some(CValue::Str(t)) if t == expected) {
        return None;
    }
    fields.get("body")
}

fn handler_body<'a>(
    events: &'a [CValue],
    sources: &[EventSource],
    branch: &str,
    first_fork: Option<Digest>,
) -> Option<&'a CValue> {
    match (events, sources) {
        ([event @ CValue::Obj(fields)], [EventSource::Handler]) => {
            if fields.contains_key("type") || fields.contains_key("body") {
                envelope(event, ATTACH_BRIEF)
            } else {
                Some(event)
            }
        }
        ([created, event], [EventSource::BusRoute, EventSource::Handler]) => {
            let body = envelope(created, BRANCH_CREATED)?;
            let BranchEvent::Created { name, from } = BranchEvent::from_parts(BRANCH_CREATED, body).ok()? else {
                return None;
            };
            if name.owner() != Owner::Agent || name.as_str() != branch || Some(from) != first_fork {
                return None;
            }
            envelope(event, ATTACH_BRIEF)
        }
        _ => None,
    }
}

fn matches_attachment(body: &CValue, branch: &str, head: Digest, brief: &CValue) -> bool {
    let CValue::Obj(fields) = body else { return false };
    let Some(CValue::Str(id)) = fields.get("entry_id") else { return false };
    let Ok(uuid) = Uuid::parse(id) else { return false };
    if uuid == Uuid::NIL || uuid == Uuid::MAX || uuid.to_string() != *id {
        return false;
    }
    if !matches!(fields.get("bound_head"), Some(CValue::Str(h)) if h == head.as_str()) {
        return false;
    }
    if fields.len() == 2 {
        return true;
    }
    // Full BriefEntry. Replay requires today's ProposalBrief schema, but SHOW must
    // authenticate the original bytes even when the schema has since changed.
    if fields.len() != 7
        || !matches!(fields.get("command"), Some(CValue::Str(cmd)) if cmd == ATTACH_BRIEF)
        || !matches!(fields.get("branch"), Some(CValue::Str(b)) if b == branch)
        || fields.get("brief") != Some(brief)
    {
        return false;
    }
    let Some(CValue::Str(seq)) = fields.get("seq") else { return false };
    if !seq.parse::<u64>().is_ok_and(|n| n > 0 && n.to_string() == *seq) {
        return false;
    }
    let mut preimage = fields.clone();
    let Some(CValue::Str(expected)) = preimage.remove("entry_digest") else { return false };
    fid_canon::digest(&CValue::Obj(preimage)).is_ok_and(|digest| digest.to_string() == expected)
}

fn brief_of(
    header: &EntryHeader,
    mut payload: EntryPayload,
    head: Digest,
    first_fork: Option<Digest>,
) -> Result<CValue, ImpactError> {
    let invalid = || invariant("attach arguments or event disagree with the branch binding");
    let Some(CValue::Obj(mut args)) = payload.values.remove(&Field::Args) else { return Err(invalid()) };
    if args.len() != 2 || !matches!(args.get("branch"), Some(CValue::Str(b)) if b == &header.branch) {
        return Err(invalid());
    }
    // Keep the raw value for fields_missing, including historical briefs that fail today's schema.
    let brief = args.remove("brief").ok_or_else(invalid)?;
    if to_canonical_bytes(&brief).map_err(|_| invalid())?.len() > MAX_BRIEF_BYTES {
        return Err(ImpactError::InputLimit("brief"));
    }
    let Some(CValue::Arr(events)) = payload.values.get(&Field::Events) else { return Err(invalid()) };
    if events.len() > 2 {
        return Err(invalid());
    }
    let sources = header.event_sources(events.len()).map_err(|_| invalid())?;
    let body = handler_body(events, &sources, &header.branch, first_fork).ok_or_else(invalid)?;
    if !matches_attachment(body, &header.branch, head, &brief) {
        return Err(invalid());
    }
    Ok(brief)
}

pub(super) fn current(project: &ImpactProject<'_>, branch: &str) -> Result<Option<(CValue, bool)>, ImpactError> {
    let fork = project
        .branches
        .get(branch)
        .and_then(|b| b.created_from)
        .ok_or_else(|| invariant("agent branch lacks a fork point"))?;
    // An agent that starts in an empty project forks before the first entry, from the zero digest.
    let origin = match project.rows.iter().find(|r| r.hash == fork.as_str()) {
        Some(row) => row.seq,
        None if fork.to_bytes() == [0; 32] => 0,
        None => return Err(invariant("unknown fork point")),
    };
    let mut rows = project.rows.iter().rev().take_while(|r| r.seq > origin).filter(|r| r.branch == branch);
    let mut stale = false;
    while let Some(row) = rows.next() {
        if row.kind != "command" {
            stale = true;
            continue;
        }
        let value = parse_with_limits(&row.header, MAX_HEADER_BYTES, MAX_DEPTH)
            .map_err(|_| invariant("invalid verified command header"))?;
        let header = EntryHeader::from_value(&value).map_err(|_| invariant("invalid verified command header"))?;
        let HeaderBody::Command(c) = &header.body else { return Err(invariant("expected a command header")) };
        if format!("{}@{}", c.id, c.major) != ATTACH_BRIEF {
            stale = true;
            continue;
        }
        // The bus binds to Journal::head (any entry kind), or to the exact fork
        // digest on the first write. Only the impact diff folds logical states.
        let prior = rows.next();
        let head = header.logical_parent.map(|d| Digest::from_bytes(d.0)).ok_or_else(|| invariant("unbound attach"))?;
        if head.as_str() != prior.map_or(fork.as_str(), |r| r.hash.as_str()) {
            return Err(invariant("attach logical parent is not the prior branch head"));
        }
        let brief = brief_of(&header, open(project, row, &header)?, head, prior.is_none().then_some(fork))?;
        return Ok(Some((brief, stale)));
    }
    Ok(None)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::impact::{obj, text};
    use crate::propose::{BriefEntry, BriefError};
    use fid_bus::{Event, EventType};

    const BRANCH: &str = "agent/s1/1";
    const ID: &str = "01900000-0000-7000-8000-00000000a005";

    fn wrapped(kind: &str, body: CValue) -> CValue {
        Event::new(EventType::new(kind).unwrap(), body).to_value()
    }

    #[test]
    fn handler_envelope_can_follow_a_verified_creation_on_first_write_only() {
        let head = Digest::from_bytes([7; 32]);
        let body = obj([("entry_id", text(ID)), ("bound_head", text(head.as_str()))]);
        let event = wrapped(ATTACH_BRIEF, body.clone());
        let handler = [EventSource::Handler];
        assert_eq!(handler_body(std::slice::from_ref(&event), &handler, BRANCH, None), Some(&body));
        assert!(handler_body(&[wrapped("other@1", body.clone())], &handler, BRANCH, None).is_none());
        let extra = obj([("type", text(ATTACH_BRIEF)), ("body", body.clone()), ("extra", CValue::Null)]);
        assert!(handler_body(&[extra], &handler, BRANCH, None).is_none());
        let creation = wrapped(BRANCH_CREATED, obj([("name", text(BRANCH)), ("from", text(head.as_str()))]));
        let events = [creation, event];
        let sources = [EventSource::BusRoute, EventSource::Handler];
        assert_eq!(handler_body(&events, &sources, BRANCH, Some(head)), Some(&body));
        assert!(handler_body(&events, &sources, BRANCH, None).is_none());
        assert!(handler_body(&events, &sources, BRANCH, Some(Digest::from_bytes([8; 32]))).is_none());
        assert!(handler_body(&events, &sources, "agent/s1/2", Some(head)).is_none());
        assert!(handler_body(&events, &[EventSource::Handler; 2], BRANCH, Some(head)).is_none());
    }

    #[test]
    fn historical_brief_requires_a_valid_full_event_digest_but_fails_current_replay_schema() {
        let head = Digest::from_bytes([5; 32]);
        let brief = obj([("goal", text("Historical goal"))]);
        let full = |seq: &str, command: &str, corrupt: bool| {
            let mut event = obj([
                ("entry_id", text(ID)),
                ("bound_head", text(head.as_str())),
                ("branch", text(BRANCH)),
                ("brief", brief.clone()),
                ("command", text(command)),
                ("seq", text(seq)),
            ]);
            let digest = fid_canon::digest(&event).unwrap().to_string();
            if let CValue::Obj(fields) = &mut event {
                fields.insert("entry_digest".into(), text(if corrupt { head.as_str() } else { &digest }));
            }
            event
        };
        let events = [wrapped(ATTACH_BRIEF, full("1", ATTACH_BRIEF, false))];
        let body = handler_body(&events, &[EventSource::Handler], BRANCH, None).unwrap();
        assert!(matches_attachment(body, BRANCH, head, &brief));
        assert!(matches!(BriefEntry::from_value(body), Err(BriefError::InvalidBrief { .. })));
        assert!(!matches_attachment(body, BRANCH, head, &CValue::Null));
        assert!(!matches_attachment(&full("1", ATTACH_BRIEF, true), BRANCH, head, &brief));
        assert!(!matches_attachment(&full("01", ATTACH_BRIEF, false), BRANCH, head, &brief));
        assert!(!matches_attachment(&full("1", "other@1", false), BRANCH, head, &brief));
    }
}
