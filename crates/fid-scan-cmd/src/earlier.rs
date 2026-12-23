//! Results of earlier versions of the program that are computed again. Where this version writes them in another way, or
//! under the ID of a newer method, they are taken back to the recorded form, and the recorded digest proves that every
//! number is the same.
use super::*;

/// The members that a value has only since a later version, each group left out alone and all of them together: until
/// 2026-12-23 neither a label nor a search for extremes said that a point had no answer.
fn forms(r: &Record) -> Vec<CValue> {
    let CValue::Obj(now) = &r.value else { return Vec::new() };
    let unanswered: &[&str] = match r.kind {
        "label" => &["not_judged"],
        "extremes" => &["not_judged", "attention"],
        _ => return Vec::new(),
    };
    let mut silent = now.clone();
    unanswered.iter().for_each(|k| drop(silent.remove(*k)));
    let mut out = vec![CValue::Obj(silent.clone())];
    // Until 2026-12-22 a label stood at the place that was typed, and did not say how far that is from the point that
    // was read.
    if let Some(asked) = silent.remove("asked_at_m") {
        silent.remove("asked_distance_m");
        if let at @ CValue::Arr(_) = asked {
            silent.insert("anchor".into(), at);
        }
        out.push(CValue::Obj(silent));
    }
    out
}

impl Element {
    /// This element, which was computed now, in the form in which an earlier version `recorded` it; `None` where it is
    /// not that one.
    pub(super) fn as_recorded(&self, recorded: Digest) -> Option<Element> {
        let earlier = match self {
            Element::Record(r) => {
                let form = |value| Record::element(r.kind, r.source, value).ok().filter(|e| e.digest() == recorded);
                forms(r).into_iter().find_map(form)
            }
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
            let kind =
                matches!(now, Element::Field { .. }) || matches!(now, Element::Record(r) if !forms(r).is_empty());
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    /// Every form that a shared version has written is found by its digest, and nothing else is.
    #[test]
    fn a_result_is_known_in_every_form_it_had() {
        let at = |x: f64| CValue::Arr(vec![CValue::Num(x), CValue::Num(0.), CValue::Num(0.)]);
        let object = |rows: Vec<(&str, CValue)>| CValue::Obj(rows.into_iter().map(|(k, v)| (k.into(), v)).collect());
        let element = |kind, value: &CValue| Record::element(kind, Uuid::NIL, value.clone()).unwrap();
        let base = vec![("anchor", at(1.)), ("asked_at_m", at(2.)), ("asked_distance_m", CValue::Num(1.))];
        let silent = object(base.clone());
        let label = object([base, vec![("not_judged", text("why"))]].concat());
        let first = obj([("anchor", at(2.))]);
        for older in [&silent, &first] {
            let digest = element("label", older).digest();
            for now in [&label, &silent] {
                let found = element("label", now);
                let found = if found.digest() == digest { Some(found) } else { found.as_recorded(digest) };
                assert_eq!(found.unwrap().digest(), digest);
            }
        }
        let other = element("label", &obj([("anchor", at(3.))])).digest();
        assert!(element("label", &label).as_recorded(other).is_none());
        let edge = vec![("edge_limited", CValue::Num(0.))];
        let lost = vec![("attention", CValue::Arr(vec![text("x")])), ("not_judged", CValue::Num(2.))];
        let now = element("extremes", &object([edge.clone(), lost].concat()));
        let older = element("extremes", &object(edge));
        assert_eq!(now.as_recorded(older.digest()).unwrap().digest(), older.digest());
    }
}
