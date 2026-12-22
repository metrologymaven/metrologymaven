//! Who changed what last (D-105). Everybody reads the same characteristics and datums, so whoever
//! relies on one is told what a program changed since a person last gave it.

use super::{obj, text};
use fid_bus::error::BusError;
use fid_canon::CValue;
use fid_gdt::chars::changes::{self, differences, is_wider};
use fid_gdt::chars::model::Characteristic;
use fid_inbox::EntrySource;
use fid_io_reg::Principal;
use fid_types::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// The field of the row that says that something was created.
const CREATED: &str = "created";

/// The last change of one field.
#[derive(Debug, Clone)]
struct Change {
    by: Principal,
    entry: Digest,
    what: &'static str,
    old: Option<String>,
    new: Option<String>,
    /// What a person gave last, if any did. A person can also have left the field out.
    person: Option<Option<String>>,
    wider: bool,
}

impl Change {
    fn confirmed(&self) -> bool {
        self.by == Principal::Human || self.person.as_ref() == Some(&self.new)
    }

    /// What a person looks at first comes first.
    fn rank(&self) -> (bool, bool, usize) {
        let what = ["tolerance", "datum", "modifier", "rules"].iter().position(|w| *w == self.what);
        (self.confirmed(), !self.wider, what.unwrap_or(4))
    }
}

#[derive(Debug, Clone, Default)]
struct Subject {
    fields: BTreeMap<String, Change>,
    /// The characteristic as a person confirmed it last, or as it was made.
    base: Option<Characteristic>,
}

/// The last change of every field, and what the time of two layers left behind.
#[derive(Debug, Default)]
pub(super) struct History {
    subjects: BTreeMap<String, Subject>,
    /// The changes by programs that persons did not see before D-105.
    pub hidden: usize,
    /// Those of them that cannot count, because a person used the same ID in another plan.
    pub apart: BTreeSet<String>,
}

/// The name of a characteristic.
pub(super) fn char_name(plan: &str, id: &str) -> String {
    format!("{plan}/{id}")
}

/// The name of a datum.
pub(super) fn datum_name(plan: &str, label: &str) -> String {
    format!("{plan}/datum {label}")
}

impl History {
    /// Notes that `old` became `new`. `whole` says that the author gave everything and not only what
    /// is different.
    pub fn note(
        &mut self,
        name: String,
        (by, entry): (Principal, Digest),
        whole: bool,
        old: Option<&CValue>,
        new: &CValue,
    ) {
        let subject = self.subjects.entry(name).or_default();
        let person = by == Principal::Human;
        if whole && person {
            subject.fields.clear();
        }
        let Some(old) = old else {
            if !person {
                let what = "other";
                let made = Change { by, entry, what, old: None, new: None, person: None, wider: false };
                subject.fields.insert(CREATED.to_owned(), made);
            }
            return;
        };
        for d in differences(Some(old), new) {
            let given = match subject.fields.get(&d.field) {
                _ if person => Some(d.new.clone()),
                Some(before) => before.person.clone(),
                // Nobody changed it since the start.
                None if subject.fields.contains_key(CREATED) => None,
                None => Some(d.old.clone()),
            };
            let change = Change { by, entry, what: d.what, old: d.old, new: d.new, person: given, wider: false };
            subject.fields.insert(d.field, change);
        }
    }

    /// Compares the limits of a characteristic, after [`History::note`], with those that a person
    /// confirmed last. Two steps of a program can look harmless one by one.
    pub fn compare(&mut self, name: &str, new: &Characteristic) {
        let Some(subject) = self.subjects.get_mut(name) else { return };
        let open = |c: &Change| !c.confirmed() && ["tolerance", "modifier"].contains(&c.what);
        if subject.base.is_none() || !subject.fields.values().any(open) {
            subject.base = Some(new.clone());
        }
        let wider = subject.base.as_ref().is_some_and(|base| is_wider(base, new));
        for change in subject.fields.values_mut() {
            change.wider = wider && open(change);
        }
    }

    /// The changes of `names`, those that need a person first, and the lines that say so. Reads the
    /// times from the journal.
    pub fn of(&self, names: &[String], entries: &dyn EntrySource) -> Result<(CValue, Vec<String>), BusError> {
        let mut rows: Vec<(&String, &String, &Change)> = Vec::new();
        for name in names {
            let fields = self.subjects.get(name).map(|s| &s.fields);
            rows.extend(fields.into_iter().flatten().map(|(field, change)| (name, field, change)));
        }
        rows.sort_by_key(|(name, field, change)| (change.rank(), *name, *field));
        let times = times(rows.iter().map(|(.., c)| c.entry).collect(), entries)?;
        let optional = |v: Option<&String>| v.map_or(CValue::Null, |v| text(v));
        let mut lines = Vec::new();
        let mut made = 0_usize;
        let rows = rows.into_iter().map(|(name, field, c)| {
            let created = field == CREATED;
            let note = changes::note(c.by, created, c.confirmed(), c.wider);
            if created {
                made += 1;
            } else if !c.confirmed() {
                let shown = |v: &Option<String>| v.clone().unwrap_or_else(|| "none".to_owned());
                lines.push(format!("{name}: {field} was {} and is {}; {note}", shown(&c.old), shown(&c.new)));
            }
            obj([
                ("by", text(c.by.as_str())),
                ("confirmed", CValue::Bool(c.confirmed())),
                ("entry", text(c.entry.as_str())),
                ("field", text(field)),
                ("new", optional(c.new.as_ref())),
                ("note", text(&note)),
                ("old", optional(c.old.as_ref())),
                ("person", optional(c.person.as_ref().and_then(Option::as_ref))),
                ("subject", text(name)),
                ("what", text(c.what)),
                ("when", optional(times.get(&c.entry))),
                ("wider", CValue::Bool(c.wider)),
            ])
        });
        let rows = CValue::Arr(rows.collect());
        if made > 0 {
            let which = if made == 1 { "one of these was".to_owned() } else { format!("{made} of these were") };
            lines.push(format!("{which} created by a program, not confirmed by a person"));
        }
        Ok((rows, lines))
    }

    /// What to say once about a project from the time of two layers.
    pub fn joined(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.hidden > 0 {
            lines.push(format!(
                "{} changes that programs made in an earlier version were not shown to persons then and count now",
                self.hidden
            ));
        }
        if !self.apart.is_empty() {
            let ids: Vec<&str> = self.apart.iter().map(String::as_str).collect();
            lines.push(format!(
                "a program made characteristics with an ID that a person used in another plan; that of the person counts: {}",
                ids.join(", ")
            ));
        }
        lines
    }
}

/// When each of `wanted` was written.
pub(super) fn times(
    mut wanted: BTreeSet<Digest>,
    entries: &dyn EntrySource,
) -> Result<BTreeMap<Digest, String>, BusError> {
    let mut out = BTreeMap::new();
    if !wanted.is_empty() {
        entries.visit(&mut |entry| {
            let hash = Digest::from_bytes(entry.header.hash.0);
            if wanted.remove(&hash) {
                out.insert(hash, entry.header.time.utc.clone());
            }
            Ok(())
        })?;
    }
    Ok(out)
}
