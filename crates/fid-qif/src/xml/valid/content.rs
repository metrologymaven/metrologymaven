//! Deterministic residual content model. A sequence keeps only its remaining suffix,
//! a choice commits at the first matching terminal (XSD unique particle attribution).
use super::*;
#[derive(Clone)]
pub(super) enum State<'a> {
    Empty,
    Terminal(&'a IrParticle),
    Sequence(Vec<State<'a>>),
    Choice(Vec<State<'a>>),
    All(Vec<State<'a>>),
    Repeat(&'a IrParticle, u64, Option<u64>),
}
impl<'a> State<'a> {
    pub fn sequence(p: &'a [IrParticle]) -> Self {
        Self::Sequence(p.iter().rev().map(Self::initial).collect())
    }
    fn initial(p: &'a IrParticle) -> Self {
        use IrParticle::*;
        let occurs = match p {
            Sequence { occurs, .. }
            | Choice { occurs, .. }
            | All { occurs, .. }
            | Element { occurs, .. }
            | ElementRef { occurs, .. }
            | Any { occurs, .. } => occurs,
        };
        Self::Repeat(
            p,
            occurs.min,
            match occurs.max {
                IrMaxOccurs::Unbounded => None,
                IrMaxOccurs::Bounded(n) => Some(n),
            },
        )
    }
    fn body(p: &'a IrParticle) -> Self {
        match p {
            IrParticle::Sequence { items, .. } => Self::sequence(items),
            IrParticle::Choice { items, .. } => Self::Choice(items.iter().map(Self::initial).collect()),
            IrParticle::All { items, .. } => Self::All(items.iter().map(Self::initial).collect()),
            _ => Self::Terminal(p),
        }
    }
    pub fn nullable(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::Terminal(_) => false,
            Self::Sequence(items) | Self::All(items) => items.iter().all(Self::nullable),
            Self::Choice(items) => items.iter().any(Self::nullable),
            Self::Repeat(p, min, _) => *min == 0 || Self::body(p).nullable(),
        }
    }
    /// The terminal consumed or None. Model state stays bounded by the schema.
    pub fn step(&mut self, ir: &'a SchemaIr, name: &IrQName) -> Option<&'a IrParticle> {
        match self {
            Self::Empty => None,
            Self::Terminal(p) => {
                let p = *p;
                let matches = match p {
                    IrParticle::Element { name: n, .. } => n == name,
                    IrParticle::ElementRef { target, .. } => {
                        shape::substitute(ir, target, name)
                            && ir.elements.get(&name.canonical_key()).is_some_and(|e| e.instantiable)
                    }
                    IrParticle::Any { namespace, target_namespace, .. } => {
                        namespace.split_ascii_whitespace().any(|ns| match ns {
                            "##any" => true,
                            "##other" => name.ns.is_some() && name.ns != *target_namespace,
                            "##targetNamespace" => name.ns == *target_namespace,
                            "##local" => name.ns.is_none(),
                            _ => Some(ns) == name.ns.as_deref(),
                        })
                    }
                    _ => false,
                };
                if matches {
                    *self = Self::Empty;
                    Some(p)
                } else {
                    None
                }
            }
            Self::Sequence(items) => {
                while let Some(item) = items.last_mut() {
                    if let Some(p) = item.step(ir, name) {
                        if matches!(item, Self::Empty) {
                            items.pop();
                        }
                        if items.is_empty() {
                            *self = Self::Empty
                        }
                        return Some(p);
                    }
                    if !item.nullable() {
                        return None;
                    }
                    items.pop();
                }
                None
            }
            Self::All(items) => items.iter_mut().find_map(|i| i.step(ir, name)),
            Self::Choice(items) => {
                for item in items {
                    if let Some(p) = item.step(ir, name) {
                        *self = std::mem::replace(item, Self::Empty);
                        return Some(p);
                    }
                }
                None
            }
            Self::Repeat(p, min, max) => {
                if *max == Some(0) {
                    return None;
                }
                let mut first = Self::body(p);
                let terminal = first.step(ir, name)?;
                let next = Self::Repeat(p, min.saturating_sub(1), max.map(|v| v - 1));
                *self = match (matches!(first, Self::Empty), *max == Some(1)) {
                    (true, true) => Self::Empty,
                    (true, false) => next,
                    (false, true) => first,
                    (false, false) => Self::Sequence(vec![next, first]),
                };
                Some(terminal)
            }
        }
    }
}
