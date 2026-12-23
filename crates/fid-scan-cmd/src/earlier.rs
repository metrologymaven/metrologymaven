//! Results of earlier versions of the program that are computed again. Where this version writes them in another way, or
//! under the ID of a newer method, they are taken back to the recorded form, and the recorded digest proves that every
//! number is the same.
use super::*;

/// A label as it was until 2026-12-22: it stood at the place that was typed, and did not say how far that is from the
/// point that was read.
fn first_label(r: &Record) -> Option<Element> {
    let mut value = r.value.clone();
    let CValue::Obj(o) = &mut value else { return None };
    let asked = o.remove("asked_at_m")?;
    o.remove("asked_distance_m");
    if let at @ CValue::Arr(_) = asked {
        o.insert("anchor".into(), at);
    }
    Record::element("label", r.source, value).ok()
}

impl Element {
    /// This element, which was computed now, in the form in which an earlier version `recorded` it; `None` where it is
    /// not that one.
    pub(super) fn as_recorded(&self, recorded: Digest) -> Option<Element> {
        let earlier = match self {
            Element::Record(r) if r.kind == "label" => first_label(r),
            Element::Field { actual, field } => {
                field.as_recorded(recorded).map(|f| Element::Field { actual: *actual, field: Box::new(f) })
            }
            _ => None,
        };
        earlier.filter(|e| e.digest() == recorded)
    }
}

impl Project {
    /// Takes the element `id`, which was computed again, back to the form in which an earlier version `recorded` it.
    /// Whether it is that one now; nothing is changed otherwise.
    pub fn as_recorded(&mut self, id: Uuid, recorded: Digest) -> bool {
        let Some(now) = self.elements.get(&id) else { return false };
        if now.digest() == recorded {
            return true;
        }
        let Some(earlier) = now.as_recorded(recorded) else { return false };
        self.elements.insert(id, earlier);
        for (_, digest) in self.journal.iter_mut().flat_map(|e| &mut e.outputs).filter(|o| o.0 == id) {
            *digest = recorded;
        }
        true
    }

    /// Makes room for the element `id`, which is computed again under its ID and will be `recorded` as another version
    /// wrote it than the one that is here. Nothing
    /// happens where it is that one already.
    pub fn replaced_by(&mut self, id: Uuid, recorded: Digest) {
        let other = |now: &Element| {
            // Only of these there are earlier forms.
            let kind = matches!(now, Element::Field { .. }) || matches!(now, Element::Record(r) if r.kind == "label");
            kind && now.digest() != recorded
        };
        if self.elements.get(&id).is_some_and(other) {
            self.elements.remove(&id);
            self.effects.remove(&id);
            self.journal.retain(|e| e.outputs.iter().all(|o| o.0 != id));
        }
    }

    /// Whether `entry` with its new `outputs` repeats a derivation whose elements are all here, possibly as an earlier
    /// version recorded them. Then that derivation, which stands: what was made from its elements names them by their
    /// digests. Nothing names an element that was deleted, so that one may come back as this version makes it.
    pub(super) fn repeated(
        &self,
        prior: &JournalEntry,
        entry: &JournalEntry,
        outputs: &[Element],
    ) -> Option<JournalEntry> {
        let same = |((id, now), output): ((&Uuid, Digest), &Element)| {
            let Some(old) = self.elements.get(id) else {
                return self.forgotten.contains(id).then_some((*id, now));
            };
            let digest = old.digest();
            let earlier = if digest == now { None } else { Some(output.as_recorded(digest)?) };
            old.same_output(earlier.as_ref().unwrap_or(output), digest).then_some((*id, digest))
        };
        let stands = entry.outputs.iter().map(|(id, d)| (id, *d)).zip(outputs).map(same).collect::<Option<Vec<_>>>()?;
        let stands = JournalEntry { outputs: stands, ..entry.clone() };
        let mut prior = prior.clone();
        for (old, new) in prior.outputs.iter_mut().zip(&stands.outputs) {
            if old.0 == new.0 && self.forgotten.contains(&new.0) {
                old.1 = new.1;
            }
        }
        (prior == stands).then_some(stands)
    }
}
