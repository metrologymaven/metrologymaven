//! What changed between two versions of a program outside the content of its steps: what a person
//! must read before adopting a header that somebody else changed (`program.show@1`, decision D-080).
//!
//! One row for each parameter, variant, variable, subroutine signature and `meta` key that was
//! added, removed or changed, with both values, and one for each step that was added, removed or
//! moved; a list whose names are in another order has one row (`order`), under no name. Moved are the steps that a longest common order leaves out, and those that went into
//! another block, so taking one step elsewhere is one row and not one for every step after it.

use crate::fmt::{Opaque, Program, Step, StepKind, Uuid7};
use fid_canon::CValue;
use std::collections::BTreeMap;

/// Most rows; the count says how many there are.
pub const MAX_CHANGES: usize = 500;

/// One difference.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// `parameter`, `variant`, `variable`, `subroutine`, `meta` or `step`.
    pub what: &'static str,
    /// The name, or the step ID.
    pub name: String,
    /// `added`, `removed`, `changed`, `moved` or `order`.
    pub change: &'static str,
    pub before: Option<CValue>,
    pub after: Option<CValue>,
}

impl Change {
    pub fn to_value(&self) -> CValue {
        let value = |v: &Option<CValue>| v.clone().unwrap_or(CValue::Null);
        let text = |s: &str| CValue::Str(s.to_owned());
        crate::interp::call::obj([
            ("after", value(&self.after)),
            ("before", value(&self.before)),
            ("change", text(self.change)),
            ("name", text(&self.name)),
            ("what", text(self.what)),
        ])
    }
}

type Named = BTreeMap<String, CValue>;

fn by_name(list: &[Opaque]) -> Named {
    let (mut out, mut seen) = (Named::new(), BTreeMap::<String, usize>::new());
    for (i, o) in list.iter().enumerate() {
        // The check refuses a second one of a name, but a draft may have it.
        let name = name_of(i, o);
        let n = seen.entry(name.clone()).or_default();
        *n = n.saturating_add(1);
        // A name has no NUL, so no other name can be this one.
        let own = if *n == 1 { name } else { format!("{name}\0({n})") };
        out.insert(own, CValue::Obj(o.clone()));
    }
    out
}

fn name_of(i: usize, o: &Opaque) -> String {
    match o.get("name") {
        Some(CValue::Str(n)) => n.clone(),
        _ => format!("#{i}"),
    }
}

/// The parts of the header by kind.
fn parts(p: &Program) -> [(&'static str, Named); 5] {
    let text = |s: &str| CValue::Str(s.to_owned());
    let signature = |s: &crate::fmt::Subroutine| {
        let params = s.params.iter().map(|v| text(&format!("{}: {}", v.name, v.ty))).collect();
        let returns = s.returns.as_deref().map_or(CValue::Null, text);
        (s.name.clone(), crate::interp::call::obj([("params", CValue::Arr(params)), ("returns", returns)]))
    };
    [
        ("meta", p.meta.clone()),
        ("parameter", by_name(&p.params)),
        ("subroutine", p.subroutines.iter().map(signature).collect()),
        ("variable", p.variables.iter().map(|v| (v.name.clone(), text(&v.ty))).collect()),
        ("variant", by_name(p.variants.as_deref().unwrap_or_default())),
    ]
}

/// The names of each list of the header in its order. `meta` is an object and has none.
fn orders(p: &Program) -> [(&'static str, Vec<String>); 4] {
    let names = |list: &[Opaque]| list.iter().enumerate().map(|(i, o)| name_of(i, o)).collect();
    [
        ("parameter", names(&p.params)),
        ("subroutine", p.subroutines.iter().map(|s| s.name.clone()).collect()),
        ("variable", p.variables.iter().map(|v| v.name.clone()).collect()),
        ("variant", names(p.variants.as_deref().unwrap_or_default())),
    ]
}

/// Every step in document order with the block it is in.
fn placed(p: &Program) -> Vec<(Uuid7, String)> {
    let mut out = Vec::new();
    let bodies = std::iter::once(("main".to_owned(), &p.main));
    let subs = p.subroutines.iter().map(|s| (format!("sub:{}", s.name), &s.body));
    let mut stack: Vec<(String, std::slice::Iter<'_, Step>)> = Vec::new();
    for (block, body) in bodies.chain(subs) {
        stack.push((block, body.iter()));
        while let Some((block, steps)) = stack.last_mut() {
            let Some(s) = steps.next() else {
                stack.pop();
                continue;
            };
            out.push((s.step_id, block.clone()));
            match &s.kind {
                StepKind::If { branches, else_body } => {
                    stack.push((format!("{}/else", s.step_id), else_body.iter()));
                    let branches = branches.iter().enumerate().rev();
                    stack.extend(branches.map(|(i, b)| (format!("{}/{i}", s.step_id), b.body.iter())));
                }
                StepKind::Loop { body, .. } => stack.push((s.step_id.to_string(), body.iter())),
                _ => {}
            }
        }
    }
    out
}

/// Whether each item of `order` is in one longest ascending subsequence of it.
fn in_order(order: &[usize]) -> Vec<bool> {
    // `ends[k]` is the item that ends the best subsequence of length k + 1.
    let (mut ends, mut before): (Vec<usize>, Vec<Option<usize>>) = (Vec::new(), Vec::new());
    for (i, v) in order.iter().enumerate() {
        let k = ends.partition_point(|e| order.get(*e).is_some_and(|x| x < v));
        before.push(k.checked_sub(1).and_then(|k| ends.get(k).copied()));
        match ends.get_mut(k) {
            Some(e) => *e = i,
            None => ends.push(i),
        }
    }
    let mut kept = vec![false; order.len()];
    let mut at = ends.last().copied();
    while let Some(i) = at {
        if let Some(k) = kept.get_mut(i) {
            *k = true;
        }
        at = before.get(i).copied().flatten();
    }
    kept
}

/// Every difference of `after` from `before`; without `before`, all that `after` has but its steps.
pub fn changes(before: Option<&Program>, after: &Program) -> Vec<Change> {
    let mut out = Vec::new();
    let new = parts(after);
    let old = before.map(parts);
    for (i, (what, now)) in new.into_iter().enumerate() {
        let was = old.as_ref().and_then(|o| o.get(i)).map(|o| o.1.clone()).unwrap_or_default();
        for (name, v) in &now {
            let (change, b) = match was.get(name) {
                Some(b) if b == v => continue,
                Some(b) => ("changed", Some(b.clone())),
                None => ("added", None),
            };
            out.push(Change { what, name: name.replace('\0', " "), change, before: b, after: Some(v.clone()) });
        }
        for (name, v) in was.iter().filter(|(n, _)| !now.contains_key(*n)) {
            out.push(Change {
                what,
                name: name.replace('\0', " "),
                change: "removed",
                before: Some(v.clone()),
                after: None,
            });
        }
    }
    let Some(before) = before else { return out };
    for ((what, was), (_, now)) in orders(before).into_iter().zip(orders(after)) {
        let kept = |list: &[String], other: &[String]| -> Vec<String> {
            let other: std::collections::BTreeSet<&String> = other.iter().collect();
            list.iter().filter(|n| other.contains(n)).cloned().collect()
        };
        if kept(&was, &now) != kept(&now, &was) {
            let list = |v: Vec<String>| Some(CValue::Arr(v.into_iter().map(CValue::Str).collect()));
            out.push(Change { what, name: String::new(), change: "order", before: list(was), after: list(now) });
        }
    }
    let (was, now) = (placed(before), placed(after));
    let place: BTreeMap<Uuid7, (usize, &String)> = was.iter().enumerate().map(|(i, (s, b))| (*s, (i, b))).collect();
    let common: Vec<_> = now.iter().filter_map(|(s, b)| place.get(s).map(|(i, old)| (*s, b, *i, *old))).collect();
    let kept = in_order(&common.iter().map(|c| c.2).collect::<Vec<_>>());
    let step = |id: Uuid7, change, before: Option<&String>, after: Option<&String>| {
        let block = |b: Option<&String>| b.map(|b| CValue::Str(b.clone()));
        Change { what: "step", name: id.to_string(), change, before: block(before), after: block(after) }
    };
    let there: std::collections::BTreeSet<Uuid7> = now.iter().map(|n| n.0).collect();
    out.extend(now.iter().filter(|(s, _)| !place.contains_key(s)).map(|(s, b)| step(*s, "added", None, Some(b))));
    out.extend(was.iter().filter(|(s, _)| !there.contains(s)).map(|(s, b)| step(*s, "removed", Some(b), None)));
    let moved = common.iter().zip(kept).filter(|((_, b, _, old), kept)| !kept || b != old);
    out.extend(moved.map(|((s, b, _, old), _)| step(*s, "moved", Some(old), Some(b))));
    out
}
