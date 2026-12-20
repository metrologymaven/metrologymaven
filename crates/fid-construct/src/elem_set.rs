//! KRN.CONS.ELEM.SET. No sorting of the declared or returned order.
use crate::{
    compound::{bad, Geometry},
    contract::*,
};
use fid_fit::contract::Primitive;
pub const ALGORITHM: &str = "construct.make_set.ordered@1.0.0";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
    Mixed,
    Homogeneous(Primitive),
}
#[derive(Clone, Debug)]
pub struct Set {
    declared: Declared,
    policy: Policy,
}
impl Set {
    pub fn new(ids: &[ElementId], policy: Policy) -> Result<Self, ConstructError> {
        if ids.is_empty() || ids.len() > u16::MAX as usize {
            return Err(bad("members"));
        }
        let mut copy: Vec<_> = ids.iter().copied().enumerate().map(|(i, v)| (v, i)).collect();
        copy.sort_unstable();
        if let Some(index) = copy.windows(2).filter(|w| w[0].0 == w[1].0).map(|w| w[1].1).min() {
            return Err(ConstructError::DuplicateMember { index });
        }
        Ok(Self {
            declared: Declared::list(ConstructAlgorithmId::parse(ALGORITHM)?, Role::new("member")?, ids)?,
            policy,
        })
    }
    pub fn params(&self) -> Result<ConstructParams, ConstructError> {
        let key = match self.policy {
            Policy::Mixed => "mixed",
            Policy::Homogeneous(k) => k.slug(),
        };
        ConstructParams::new(0.0, 0.0)?.with(key, QuantityKind::Count, 1.0)
    }
}
impl Construction for Set {
    fn declare(&self, p: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, p)
    }
    fn evaluate(&self, input: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        if params != &self.params()? {
            return Err(bad("kind"));
        }
        let mut ids = Vec::with_capacity(input.len());
        for (index, (member, geom)) in input.iter().enumerate() {
            if let Policy::Homogeneous(kind) = self.policy {
                let expected = InputKind::Feature(kind);
                let got = geom.kind();
                if !expected.accepts(got) {
                    return Err(ConstructError::WrongInputKind { index, expected, got });
                }
            }
            ids.push(member.id());
        }
        Ok(ConstructedElement::compound(Geometry::Members(ids)))
    }
}
