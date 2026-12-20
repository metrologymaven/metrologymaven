//! Compile the XSD selector subset once per validation. All pinned fields are the
//! selected value, an attribute or a direct child. Keyrefs resolve at scope close.
use super::*;
struct Selector<'a> {
    index: usize,
    descendant: bool,
    steps: Vec<&'a str>,
}
pub(super) struct Index<'a> {
    owners: BTreeMap<String, BTreeMap<&'a str, Vec<Selector<'a>>>>,
}
fn local(s: &str) -> &str {
    s.trim().rsplit(':').next().unwrap_or("").trim()
}
impl<'a> Index<'a> {
    pub fn new(ir: &'a SchemaIr) -> Self {
        let mut index = Self { owners: BTreeMap::new() };
        for (i, t) in ir.identity.iter().enumerate() {
            let entries = index.owners.entry(t.owner_element.clone()).or_default();
            for selector in t.selector.split('|').map(str::trim) {
                let steps = selector
                    .trim_start_matches(".//")
                    .trim_start_matches("./")
                    .split('/')
                    .map(local)
                    .collect::<Vec<_>>();
                let last = steps.last().copied().unwrap_or("");
                entries.entry(last).or_default().push(Selector {
                    index: i,
                    descendant: selector.starts_with(".//"),
                    steps,
                });
            }
        }
        index
    }
    pub fn open(&self, name: &IrQName, parent: Option<&IrQName>, depth: usize) -> Option<Scope> {
        let direct = name.canonical_key();
        let nested = parent.map(|p| format!("{}/{}", p.canonical_key(), direct));
        let owner = nested.filter(|k| self.owners.contains_key(k)).unwrap_or(direct);
        self.owners.contains_key(&owner).then(|| Scope { owner, depth, keys: BTreeSet::new(), refs: vec![] })
    }
    pub fn select(&self, scope: &Scope, path: &[String]) -> BTreeSet<usize> {
        let mut set = BTreeSet::new();
        let Some(options) = self.owners.get(&scope.owner) else { return set };
        let path = path.get(scope.depth..).unwrap_or_default();
        let last = path.last().map(String::as_str).unwrap_or(".");
        for selector in options.get(last).into_iter().flatten().chain(options.get("*").into_iter().flatten()) {
            let n = selector.steps.len();
            if n > path.len() || (!selector.descendant && path.len() != n) {
                continue;
            }
            if selector.steps.iter().rev().zip(path.iter().rev()).all(|(a, b)| *a == "*" || *a == b) {
                set.insert(selector.index);
            }
        }
        set
    }
}
pub(super) struct Scope {
    pub owner: String,
    pub depth: usize,
    keys: BTreeSet<(String, Vec<String>)>,
    refs: Vec<(usize, Vec<String>, Position)>,
}
impl Scope {
    pub fn capture(
        &mut self,
        ir: &SchemaIr,
        selected: &BTreeSet<usize>,
        f: &Frame<'_>,
        budget: &mut Budget,
        out: &mut Report,
    ) -> Result<(), IoError> {
        for &i in selected {
            let Some(t) = ir.identity.get(i) else { continue };
            let mut tuple = vec![];
            for field in &t.fields {
                let raw = if let Some(k) = field.strip_prefix('@') {
                    f.attrs.get(local(k)).map(String::as_str)
                } else if field == "." {
                    Some(f.text.as_str())
                } else {
                    f.child_text.get(local(field)).map(String::as_str)
                };
                if let Some(raw) = raw {
                    budget.charge_alloc(raw.len() as u64 + 64, f.at)?;
                    tuple.push(raw.trim().to_string())
                }
            }
            if tuple.len() != t.fields.len() {
                if t.kind == IrIdentityKind::Key {
                    out.push(f.at, "xsd:key", &t.name.local)
                }
                continue;
            }
            budget.charge_alloc(128 + t.name.local.len() as u64, f.at)?;
            if t.kind == IrIdentityKind::Keyref {
                self.refs.push((i, tuple, f.at));
            } else if !self.keys.insert((t.name.canonical_key(), tuple)) {
                out.push(f.at, if t.kind == IrIdentityKind::Key { "xsd:key" } else { "xsd:unique" }, &t.name.local)
            }
        }
        Ok(())
    }
    pub fn finish(self, ir: &SchemaIr, out: &mut Report) {
        for (i, values, at) in self.refs {
            let Some(t) = ir.identity.get(i) else { continue };
            if !t.refer.as_ref().is_some_and(|r| self.keys.contains(&(r.canonical_key(), values))) {
                out.push(at, "xsd:keyref", &t.name.local)
            }
        }
    }
}
