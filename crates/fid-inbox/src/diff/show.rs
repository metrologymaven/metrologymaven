//! A proposal is a read-only projection at exactly the two reviewed heads.
use crate::{
    diff::{header::ProposalHeader, semres, visual::VisualDiffDescriptor},
    journal_error,
    list::ProposalSummary,
    obj, validation, EntrySource,
};
use fid_agent::handlers::{name_entities, Objects};
use fid_agent::impact::ImpactProject;
use fid_bus::error::BusError;
use fid_canon::{to_canonical_bytes, CValue as V};
use fid_journal::{branch::Branches, verify::StoredEntry, Field, HeaderBody};
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq)]
pub struct ProposalDetail {
    pub summary: V,
    pub header: V,
    pub commands: Vec<V>,
    pub semantic: V,
    pub results: Vec<V>,
    pub visual: VisualDiffDescriptor,
}
impl ProposalDetail {
    pub fn to_value(&self) -> V {
        obj([
            ("summary", self.summary.clone()),
            ("header", self.header.clone()),
            ("commands", V::Arr(self.commands.clone())),
            ("semantic", self.semantic.clone()),
            ("results", V::Arr(self.results.clone())),
            ("visual", self.visual.to_value()),
        ])
    }
}

pub fn show(
    branches: &Branches,
    entries: &dyn EntrySource,
    proposals: &[ProposalSummary],
    id: &str,
) -> Result<ProposalDetail, BusError> {
    let p = proposals.iter().find(|s| s.id == id).ok_or_else(|| validation("UnknownProposal"))?;
    if branches.head(p.branch.as_str()) != Some(p.branch_head)
        || branches.head(p.target.as_str()) != Some(p.target_head)
    {
        return Err(journal_error());
    }
    let mut heads = branches.clone();
    heads.set_head(&p.branch, p.head).map_err(|_| journal_error())?;
    let mut rows = Vec::new();
    let mut commands = Vec::new();
    let mut classes = BTreeMap::new();
    let mut brief = None;
    let mut named = BTreeMap::new();
    entries.visit(&mut |entry| {
        let h = &entry.header();
        name_entities(&entry, &mut named);
        let bytes = to_canonical_bytes(&h.to_value()).map_err(|_| journal_error())?;
        rows.push(StoredEntry {
            seq: i64::try_from(h.seq).map_err(|_| journal_error())?,
            hash: Digest::from_bytes(h.hash.0).to_string(),
            stream: h.stream.clone(),
            branch: h.branch.clone(),
            kind: h.kind().as_str().into(),
            prev_hash: Some(Digest::from_bytes(h.prev.0).to_string()),
            header_len: bytes.len() as u64,
            header: bytes,
            refs: vec![],
        });
        let HeaderBody::Command(c) = &h.body else { return Ok(()) };
        if h.branch != p.branch.as_str() || h.seq > p.last_seq {
            return Ok(());
        }
        classes.insert(format!("{}@{}", c.id, c.major), c.class);
        // Keep the complete prefix for impact verification, then restrict
        // presentation and brief selection to this contiguous proposal span.
        if h.seq < p.first_seq {
            return Ok(());
        }
        let args = entry.payload().values.get(&Field::Args);
        if c.id == "agent.attach_brief" && c.major == 1 {
            brief = args.and_then(|a| crate::field(a, "brief")).cloned().map(|v| (h.seq, v));
        }
        let args = args
            .map_or_else(|| obj([("status", V::Str("payload_removed".into()))]), |v| obj([("untrusted", v.clone())]));
        commands.push(obj([
            ("id", V::Str(c.id.clone())),
            ("major", V::Num(c.major.into())),
            ("class", V::Str(c.class.as_str().into())),
            ("title", V::Str(entries.title(&c.id))),
            ("args", args),
        ]));
        Ok(())
    })?;
    let read = |digest: &Digest, max_len: usize| entries.read_object(digest, max_len);
    let state = |head: Digest| entries.state(head);
    let objects = Objects::new(&read, &state, [p.head, p.target_head], named);
    let project = ImpactProject {
        stream: rows.first().ok_or_else(journal_error)?.stream.as_str(),
        rows: &rows,
        objects: &objects,
        branches: &heads,
        commands: &classes,
    };
    let layers = semres::build(&project, p.branch.as_str(), p.target.as_str())?;
    let visual = VisualDiffDescriptor::from_diff(&layers.semantic, entries)?;
    // A head-indexed show_brief may return a stale brief from a preceding
    // span. Use it only if the same payload was attached in this span.
    let indexed = match brief.as_ref() {
        Some((_, b)) => entries.show_brief(p.head)?.filter(|h| crate::field(h, "brief") == Some(b)),
        None => None,
    };
    let header = if let Some(v) = indexed {
        v
    } else if let Some((seq, value)) = brief {
        let b = fid_agent::propose::ProposalBrief::from_value(&value).map_err(|_| journal_error())?;
        let claimed = b.claimed_characteristics.iter().map(ToString::to_string).collect::<BTreeSet<_>>();
        let changed =
            layers.results.iter().filter_map(|r| crate::text(r, "id")).map(str::to_string).collect::<BTreeSet<_>>();
        let mismatches = claimed
            .symmetric_difference(&changed)
            .map(|s| {
                obj([
                    (
                        "kind",
                        V::Str(if claimed.contains(s) { "claimed_not_changed" } else { "changed_not_claimed" }.into()),
                    ),
                    ("id", V::Str(s.clone())),
                ])
            })
            .collect();
        obj([
            ("brief", value),
            ("verdict", V::Str(if seq == p.last_seq { "complete" } else { "stale" }.into())),
            ("mismatches", V::Arr(mismatches)),
        ])
    } else {
        obj([("brief", V::Null), ("verdict", V::Str("brief_missing".into())), ("mismatches", V::Arr(vec![]))])
    };
    ProposalHeader::from_show_brief(&header).map_err(|_| journal_error())?;
    Ok(ProposalDetail {
        summary: p.to_value(),
        header,
        commands,
        semantic: layers.semantic.to_value(),
        results: layers.results,
        visual,
    })
}
