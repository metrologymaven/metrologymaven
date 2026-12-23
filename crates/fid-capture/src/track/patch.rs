//! Differences between two JSON documents as `add`, `remove` and `replace` operations with JSON
//! Pointer paths (after RFC 6902). Both the walk and the result follow the canonical key order.
use fid_canon::CValue as V;
use std::collections::BTreeMap;

/// Deeper documents are replaced as a whole below this depth, and paths longer are not followed.
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Add(String, V),
    Remove(String),
    Replace(String, V),
}

/// The operations that turn `from` into `to`, to be applied in order. Empty when they are equal.
pub fn diff(from: &V, to: &V) -> Vec<Op> {
    let mut out = vec![];
    walk(from, to, &mut String::new(), 0, &mut out);
    out
}

fn walk(from: &V, to: &V, path: &mut String, depth: usize, out: &mut Vec<Op>) {
    if from == to {
        return;
    }
    let end = path.len();
    match (from, to) {
        (V::Obj(a), V::Obj(b)) if depth < MAX_DEPTH => {
            let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
            keys.sort_unstable();
            keys.dedup();
            for k in keys {
                path.push('/');
                path.push_str(&k.replace('~', "~0").replace('/', "~1"));
                match (a.get(k), b.get(k)) {
                    (Some(x), Some(y)) => walk(x, y, path, depth + 1, out),
                    (None, Some(y)) => out.push(Op::Add(path.clone(), y.clone())),
                    (Some(_), None) => out.push(Op::Remove(path.clone())),
                    (None, None) => {}
                }
                path.truncate(end);
            }
        }
        // Element by element only when none was put in or taken out: otherwise every element
        // behind the change would count as changed, one operation each.
        (V::Arr(a), V::Arr(b)) if a.len() == b.len() && depth < MAX_DEPTH => {
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                path.push('/');
                path.push_str(&i.to_string());
                walk(x, y, path, depth + 1, out);
                path.truncate(end);
            }
        }
        _ => out.push(Op::Replace(path.clone(), to.clone())),
    }
}

/// Applies the operations in order. `None` when one does not fit the document.
pub fn apply(doc: &V, ops: &[Op]) -> Option<V> {
    let mut doc = doc.clone();
    for op in ops {
        let (Op::Add(path, _) | Op::Remove(path) | Op::Replace(path, _)) = op;
        if path.is_empty() {
            let Op::Replace(_, v) = op else { return None };
            doc = v.clone();
            continue;
        }
        let (parent, key) = path.rsplit_once('/')?;
        let mut at = &mut doc;
        for step in parent.split('/').skip(1) {
            at = child(at, step)?;
        }
        match (op, at) {
            (Op::Add(_, v), V::Obj(o)) => {
                if o.insert(unescape(key), v.clone()).is_some() {
                    return None;
                }
            }
            (Op::Remove(_), V::Obj(o)) => {
                o.remove(&unescape(key))?;
            }
            (Op::Replace(_, v), at) => *child(at, key)? = v.clone(),
            _ => return None,
        }
    }
    Some(doc)
}

fn unescape(key: &str) -> String {
    key.replace("~1", "/").replace("~0", "~")
}
fn child<'a>(at: &'a mut V, step: &str) -> Option<&'a mut V> {
    match at {
        V::Obj(o) => o.get_mut(&unescape(step)),
        V::Arr(a) => a.get_mut(step.parse::<usize>().ok()?),
        _ => None,
    }
}

impl Op {
    pub fn to_value(&self) -> V {
        let (op, path, value) = match self {
            Self::Add(p, v) => ("add", p, Some(v)),
            Self::Remove(p) => ("remove", p, None),
            Self::Replace(p, v) => ("replace", p, Some(v)),
        };
        let mut o = BTreeMap::from([("op".to_owned(), V::Str(op.into())), ("path".to_owned(), V::Str(path.clone()))]);
        if let Some(v) = value {
            o.insert("value".into(), v.clone());
        }
        V::Obj(o)
    }

    pub fn from_value(v: &V) -> Option<Self> {
        let V::Obj(o) = v else { return None };
        let (Some(V::Str(op)), Some(V::Str(path))) = (o.get("op"), o.get("path")) else { return None };
        let path = path.clone();
        match (op.as_str(), o.get("value"), o.len()) {
            ("add", Some(v), 3) => Some(Self::Add(path, v.clone())),
            ("replace", Some(v), 3) => Some(Self::Replace(path, v.clone())),
            ("remove", None, 2) => Some(Self::Remove(path)),
            _ => None,
        }
    }
}
