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
/// made an element it names, and what these were made from. And all elements that it depends on: one of these events
/// can have made others as well. An earlier evaluation of the points that the call evaluates anew, `replaces`, is not
/// needed.
pub(super) fn events<'a>(
    events: impl DoubleEndedIterator<Item = &'a V> + ExactSizeIterator,
    params: &V,
    replaces: &BTreeSet<Uuid>,
) -> (Vec<bool>, BTreeSet<Uuid>) {
    let mut wanted = BTreeSet::new();
    ids(params, &mut wanted);
    // Points of which nothing older asks for the result: a newer evaluation has made it. An evaluation names its
    // points for what they are defined as, everything else for their result.
    let mut evaluated = replaces.clone();
    let mut out: Vec<bool> = events
        .rev()
        .map(|body| {
            // A colour map only shows something: no answer is computed from one.
            if string(body, "command").ok() == Some(COLORMAP) {
                return false;
            }
            let mut made = BTreeSet::new();
            if let Some(V::Arr(rows)) = member(body, "project_outputs") {
                made.extend(rows.iter().filter_map(|row| id(row, "element").ok()));
            }
            let evaluates = string(body, "command").is_ok_and(points::evaluates);
            if evaluates {
                made.retain(|i| !evaluated.contains(i));
            }
            let needed = !made.is_disjoint(&wanted);
            if needed {
                let mut named = BTreeSet::new();
                ["params", "bindings"].iter().filter_map(|k| member(body, k)).for_each(|v| ids(v, &mut named));
                if evaluates {
                    evaluated.append(&mut made);
                } else {
                    evaluated.retain(|i| !named.contains(i));
                }
                wanted.append(&mut named);
            }
            needed
        })
        .collect();
    out.reverse();
    (out, wanted)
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
        let needed = |params: V| events(all.iter(), &params, &BTreeSet::new()).0;
        assert_eq!(needed(from(13)), [true, false, true, false, false]);
        assert_eq!(needed(from(14)), [false, true, false, false, true]);
        assert_eq!(needed(obj([("excluded", excluded)])), [false, true, false, false, false]);
        assert_eq!(needed(from(1)), [false; 5]);

        // Two points are read together; one of them is read again, or gets a label.
        let points = obj([("points", V::Arr(vec![name(21), name(22)]))]);
        let read = event("compare.point_evaluate@1", points, 21);
        let all = [event("compare.point_create@1", from(1), 21), event("compare.point_create@1", from(2), 22), read];
        let one = [Uuid::from_u128(21)];
        let (needed, wanted) = events(all.iter(), &V::Arr(vec![name(21)]), &one.into());
        assert!(needed == [true, false, false] && !wanted.contains(&Uuid::from_u128(22)));
        assert_eq!(events(all.iter(), &V::Arr(vec![name(21)]), &BTreeSet::new()).0, [true; 3]);
    }
}
