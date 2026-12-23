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

impl Project {
    /// Takes the element `id`, which was computed again, back to the form in which an earlier version `recorded` it.
    /// Whether it is that one now; nothing is changed otherwise.
    pub fn as_recorded(&mut self, id: Uuid, recorded: Digest) -> bool {
        let Some(now) = self.elements.get(&id) else { return false };
        if now.digest() == recorded {
            return true;
        }
        let earlier = match now {
            Element::Record(r) if r.kind == "label" => first_label(r),
            Element::Field { actual, field } => {
                field.as_recorded(recorded).map(|f| Element::Field { actual: *actual, field: Box::new(f) })
            }
            _ => None,
        };
        let Some(earlier) = earlier.filter(|e| e.digest() == recorded) else { return false };
        self.elements.insert(id, earlier);
        for (_, digest) in self.journal.iter_mut().flat_map(|e| &mut e.outputs).filter(|o| o.0 == id) {
            *digest = recorded;
        }
        true
    }
}
