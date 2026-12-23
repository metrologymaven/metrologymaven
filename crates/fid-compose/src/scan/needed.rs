//! Which earlier scan commands of a project a call depends on. The others are not computed again: with large
//! scans every one of them takes as long as it did the first time.
use super::*;

/// Every ID in `value`, also inside a text such as `<element>:<first>-<last>,...`.
fn ids(value: &V, out: &mut BTreeSet<Uuid>) {
    match value {
        V::Str(s) => out.extend(s.split([',', ':', ' ', ';']).filter_map(|part| Uuid::parse(part).ok())),
        V::Arr(list) => list.iter().for_each(|v| ids(v, out)),
        V::Obj(map) => map.iter().for_each(|(k, v)| {
            out.extend(Uuid::parse(k).ok());
            ids(v, out);
        }),
        _ => {}
    }
}

/// The places of the scan events that a call with `params` depends on, among `events`, the oldest first: those that
/// made an element it names, and what these were made from.
pub(super) fn events<'a>(events: impl DoubleEndedIterator<Item = &'a V> + ExactSizeIterator, params: &V) -> Vec<bool> {
    let mut wanted = BTreeSet::new();
    ids(params, &mut wanted);
    let mut out: Vec<bool> = events
        .rev()
        .map(|body| {
            let mut made = BTreeSet::new();
            if let Some(V::Arr(rows)) = member(body, "project_outputs") {
                made.extend(rows.iter().filter_map(|row| id(row, "element").ok()));
            }
            // A colour map belongs to its field, not to an element of its own.
            if string(body, "command").ok() == Some(COLORMAP) {
                made.extend(member(body, "params").and_then(|p| id(p, "field").ok()));
            }
            let needed = !made.is_disjoint(&wanted);
            if needed {
                ["params", "bindings"].iter().filter_map(|k| member(body, k)).for_each(|v| ids(v, &mut wanted));
            }
            needed
        })
        .collect();
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_needs_what_its_elements_were_made_from() {
        let name = |k: u128| text(&Uuid::from_u128(k).to_string());
        let event = |command: &str, from: V, made: u128| {
            let row = obj([("element", name(made)), ("digest", text("x"))]);
            let command = ("command", text(command));
            obj([command, ("params", from), ("bindings", obj([])), ("project_outputs", V::Arr(vec![row]))])
        };
        let from = |k: u128| obj([("cloud", name(k))]);
        let excluded = V::Str(format!("{}:3-9,x", Uuid::from_u128(12)));
        let all = [
            event("cloud.a@1", from(1), 11),
            event("cloud.b@1", from(2), 12),
            event("cloud.c@1", from(11), 13),
            event(COLORMAP, obj([("field", name(13))]), 99),
            event("cloud.d@1", from(12), 14),
        ];
        let needed = |params: V| events(all.iter(), &params);
        assert_eq!(needed(from(13)), [true, false, true, true, false]);
        assert_eq!(needed(from(14)), [false, true, false, false, true]);
        assert_eq!(needed(obj([("excluded", excluded)])), [false, true, false, false, false]);
        assert_eq!(needed(from(1)), [false; 5]);
    }
}
