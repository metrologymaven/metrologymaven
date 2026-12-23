//! KRN.CONS.DERIV.FORMULA. A bounded, topologically ordered expression program.
//! Slot geometry never enters the program or its parameter digest.
use crate::{compound::Geometry, contract::*};
use fid_geo_frame::units::{to_si, Unit};
use fid_num::{f, red};
use std::fmt::Write as _;
pub const ALGORITHM: &str = "expr.evaluate_formula.ir@1.0.0";
pub const MAX_NODES: usize = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    IrInvalid,
    UnitMismatch,
    InputKindMismatch,
    DomainError,
    NonFinite,
    IrTooLarge,
}
impl Error {
    pub const fn code(self) -> &'static str {
        match self {
            Self::IrInvalid => "ir_invalid",
            Self::UnitMismatch => "unit_mismatch",
            Self::InputKindMismatch => "input_kind_mismatch",
            Self::DomainError => "domain_error",
            Self::NonFinite => "non_finite",
            Self::IrTooLarge => "ir_too_large",
        }
    }

    /// The cause and what to do, for a person.
    pub const fn says(self) -> &'static str {
        match self {
            Self::IrInvalid => "it is not well formed; write it again",
            Self::UnitMismatch => "it joins quantities whose units do not match; check the units of its parts",
            Self::InputKindMismatch => "an input is of another kind than the formula takes; choose other inputs",
            Self::DomainError => {
                "a step is not defined for these values, such as a division by zero or the root of a negative number; check the inputs"
            }
            Self::NonFinite => "a value grows beyond every number; check the inputs",
            Self::IrTooLarge => "it has too many steps; split it",
        }
    }
}
use Error::*;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Dim {
    pub exp: [i8; 7],
    pub angle: i8,
}
impl Dim {
    pub const ONE: Dim = Dim { exp: [0; 7], angle: 0 };
    pub const LENGTH: Dim = Dim { exp: [1, 0, 0, 0, 0, 0, 0], angle: 0 };
    pub const ANGLE: Dim = Dim { exp: [0; 7], angle: 1 };
    fn combine(self, rhs: Self, op: fn(i8, i8) -> Option<i8>) -> Result<Self, Error> {
        let mut out = self;
        for (x, r) in out.exp.iter_mut().zip(rhs.exp) {
            *x = op(*x, r).ok_or(UnitMismatch)?
        }
        out.angle = op(self.angle, rhs.angle).ok_or(UnitMismatch)?;
        Ok(out)
    }
    fn encode(&self, v: &mut String) {
        for e in self.exp.into_iter().chain([self.angle]) {
            let _ = write!(v, "{:02x}", e as u8);
        }
    }
    fn from_kind(k: QuantityKind) -> Self {
        match k {
            QuantityKind::Length => Self::LENGTH,
            QuantityKind::Angle => Self::ANGLE,
            _ => Self::ONE,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quantity {
    pub si: f64,
    pub dim: Dim,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub input: ElementRef,
    pub dim: Dim,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Literal {
    pub decimal: String,
    pub unit: Unit,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arg {
    Slot(u16),
    Literal(u16),
    Node(u32),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Neg,
    Abs,
    Sqrt,
    Powi(i8),
    Min,
    Max,
    Sum,
    Mean,
    Hypot,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Atan2,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub op: Op,
    pub args: Vec<Arg>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormulaIr {
    pub version: u16,
    pub slots: Vec<Slot>,
    pub literals: Vec<Literal>,
    pub nodes: Vec<Node>,
    pub result_dim: Dim,
}
impl Arg {
    fn get<T: Copy>(&self, slots: &[T], lits: &[T], nodes: &[T]) -> Result<T, Error> {
        match *self {
            Self::Slot(i) => slots.get(i as usize),
            Self::Literal(i) => lits.get(i as usize),
            Self::Node(i) => nodes.get(i as usize),
        }
        .copied()
        .ok_or(IrInvalid)
    }
}
impl Op {
    fn name(self) -> &'static str {
        use Op::*;
        match self {
            Add => "add",
            Sub => "sub",
            Mul => "mul",
            Div => "div",
            Neg => "neg",
            Abs => "abs",
            Sqrt => "sqrt",
            Powi(_) => "powi",
            Min => "min",
            Max => "max",
            Sum => "sum",
            Mean => "mean",
            Hypot => "hypot",
            Sin => "sin",
            Cos => "cos",
            Tan => "tan",
            Asin => "asin",
            Acos => "acos",
            Atan => "atan",
            Atan2 => "atan2",
        }
    }
    fn dimension(self, d: &[Dim]) -> Result<Dim, Error> {
        use Op::*;
        match (self, d) {
            (Neg | Abs, [x]) => Ok(*x),
            (Mul, [a, b]) => a.combine(*b, i8::checked_add),
            (Div, [a, b]) => a.combine(*b, i8::checked_sub),
            (Powi(n), [a]) if (-8..=8).contains(&n) => a.combine(Dim { exp: [n; 7], angle: n }, i8::checked_mul),
            (Sqrt, [a]) => a.combine(Dim::ONE, |i, _| (i % 2 == 0).then_some(i / 2)),
            (Sin | Cos | Tan, [x]) => {
                if *x == Dim::ANGLE {
                    Ok(Dim::ONE)
                } else {
                    Err(UnitMismatch)
                }
            }
            (Asin | Acos | Atan, [x]) => {
                if *x == Dim::ONE {
                    Ok(Dim::ANGLE)
                } else {
                    Err(UnitMismatch)
                }
            }
            (Add | Sub | Hypot | Atan2, [a, b]) => {
                if a != b {
                    Err(UnitMismatch)
                } else if self == Atan2 {
                    Ok(Dim::ANGLE)
                } else {
                    Ok(*a)
                }
            }
            (Sum | Mean | Min | Max, [a, tail @ ..]) => {
                if tail.iter().all(|x| x == a) {
                    Ok(*a)
                } else {
                    Err(UnitMismatch)
                }
            }
            _ => Err(IrInvalid),
        }
    }
    fn compute(self, x: &[f64]) -> Result<f64, Error> {
        use Op::*;
        let value = match (self, x) {
            (Add, [a, b]) => a + b,
            (Sub, [a, b]) => a - b,
            (Mul, [a, b]) => a * b,
            (Div, [a, b]) if *b != 0.0 => a / b,
            (Neg, [a]) => -a,
            (Abs, [a]) => a.abs(),
            (Sqrt, [a]) => f::sqrt(*a).map_err(|_| DomainError)?,
            (Powi(n), [a]) => {
                if n < 0 && *a == 0.0 {
                    return Err(DomainError);
                }
                let base = if n < 0 { 1.0 / a } else { *a };
                let mut v = 1.0;
                for _ in 0..n.unsigned_abs() {
                    v *= base
                }
                v
            }
            (Min, [a, tail @ ..]) => tail.iter().try_fold(*a, |s, b| f::total_min(s, *b)).map_err(|_| NonFinite)?,
            (Max, [a, tail @ ..]) => tail.iter().try_fold(*a, |s, b| f::total_max(s, *b)).map_err(|_| NonFinite)?,
            (Sum, _) => red::sum(x).map_err(|_| NonFinite)?,
            (Mean, _) => red::mean(x).map_err(|_| NonFinite)?,
            (Hypot, [a, b]) => f::hypot(*a, *b).map_err(|_| NonFinite)?,
            (Sin, [a]) => f::sin(*a).map_err(|_| DomainError)?,
            (Cos, [a]) => f::cos(*a).map_err(|_| DomainError)?,
            (Tan, [a]) => f::tan(*a).map_err(|_| DomainError)?,
            (Asin, [a]) => f::asin(*a).map_err(|_| DomainError)?,
            (Acos, [a]) => f::acos(*a).map_err(|_| DomainError)?,
            (Atan, [a]) => f::atan(*a).map_err(|_| DomainError)?,
            (Atan2, [a, b]) if *a != 0.0 || *b != 0.0 => f::atan2(*a, *b).map_err(|_| DomainError)?,
            _ => return Err(DomainError),
        };
        if !value.is_finite() {
            return Err(NonFinite);
        }
        Ok(value + 0.0)
    }
}
impl FormulaIr {
    /// Versioned, unambiguous encoding. Only validated decimal text, unit symbols,
    /// UUIDs and ASCII role names enter it. Argument prefixes distinguish namespaces.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, Error> {
        self.validate()?;
        Ok(self.encode())
    }
    fn encode(&self) -> Vec<u8> {
        let mut v = String::from("formula-ir@1;");
        for s in &self.slots {
            let _ = write!(v, "s{}:{}:", s.input.id(), s.input.role().as_str());
            s.dim.encode(&mut v);
            v.push(';')
        }
        for l in &self.literals {
            let _ = write!(v, "l{}:{};", l.decimal, l.unit.symbol());
        }
        for n in &self.nodes {
            v.push_str(n.op.name());
            if let Op::Powi(i) = n.op {
                let _ = write!(v, "({i})");
            }
            for a in &n.args {
                let (k, i) = match *a {
                    Arg::Slot(i) => ('s', u32::from(i)),
                    Arg::Literal(i) => ('l', u32::from(i)),
                    Arg::Node(i) => ('n', i),
                };
                let _ = write!(v, ":{k}{i}");
            }
            v.push(';')
        }
        self.result_dim.encode(&mut v);
        v.into_bytes()
    }
    pub fn validate(&self) -> Result<Vec<f64>, Error> {
        if self.slots.len() > MAX_INPUTS || self.nodes.len() > MAX_NODES || self.literals.len() > MAX_NODES {
            return Err(IrTooLarge);
        }
        if self.version != 1 || self.nodes.is_empty() {
            return Err(IrInvalid);
        }
        let slot_dims: Vec<_> = self.slots.iter().map(|s| s.dim).collect();
        let mut literals = vec![];
        let mut lit_dims = vec![];
        for l in &self.literals {
            let value = to_si(&l.decimal, l.unit).map_err(|_| IrInvalid)?;
            if !value.is_finite() {
                return Err(NonFinite);
            }
            literals.push(value);
            lit_dims.push(match l.unit {
                Unit::Length(_) => Dim::LENGTH,
                Unit::Angle(_) => Dim::ANGLE,
            })
        }
        let mut nodes = vec![];
        let mut edges = 0;
        for n in &self.nodes {
            if n.args.len() > MAX_NODES {
                return Err(IrTooLarge);
            }
            edges += n.args.len();
            if edges > 65_536 {
                return Err(IrTooLarge);
            }
            let d = n.args.iter().map(|a| a.get(&slot_dims, &lit_dims, &nodes)).collect::<Result<Vec<_>, _>>()?;
            nodes.push(n.op.dimension(&d)?);
        }
        if nodes.last() != Some(&self.result_dim) {
            return Err(UnitMismatch);
        }
        Ok(literals)
    }
}
#[derive(Clone)]
pub struct Formula {
    declared: Declared,
    ir: FormulaIr,
    params: ConstructParams,
    literals: Vec<f64>,
}
impl Formula {
    pub fn new(ir: FormulaIr) -> Result<Self, Error> {
        let literals = ir.validate()?;
        let params = ConstructParams::formula(ir.encode());
        let refs: Vec<_> = ir.slots.iter().map(|s| s.input).collect();
        let alg = ConstructAlgorithmId::parse(ALGORITHM).map_err(|_| IrInvalid)?;
        let declared = if let Some(first) = refs.first().filter(|a| refs.iter().all(|r| r.role() == a.role())) {
            Declared::list(alg, first.role(), &refs.iter().map(ElementRef::id).collect::<Vec<_>>())
        } else {
            Declared::new(alg, &refs)
        }
        .map_err(|_| IrInvalid)?;
        Ok(Self { declared, ir, params, literals })
    }
    pub fn params(&self) -> &ConstructParams {
        &self.params
    }
    pub fn literals_si(&self) -> &[f64] {
        &self.literals
    }
    pub fn eval(&self, values: &[Quantity]) -> Result<Quantity, Error> {
        if values.len() != self.ir.slots.len() {
            return Err(InputKindMismatch);
        }
        let mut slots = vec![];
        for (v, s) in values.iter().zip(&self.ir.slots) {
            if v.dim != s.dim {
                return Err(InputKindMismatch);
            }
            if !v.si.is_finite() {
                return Err(NonFinite);
            }
            slots.push(v.si)
        }
        let mut nodes = Vec::with_capacity(self.ir.nodes.len());
        let mut args = Vec::new();
        for node in &self.ir.nodes {
            args.clear();
            for a in &node.args {
                args.push(a.get(&slots, &self.literals, &nodes)?)
            }
            nodes.push(node.op.compute(&args)?)
        }
        Ok(Quantity { dim: self.ir.result_dim, si: *nodes.last().ok_or(IrInvalid)? })
    }
}
impl Construction for Formula {
    fn declare(&self, p: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, p)
    }
    fn evaluate(&self, inputs: &Inputs<'_>, p: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        if p != &self.params {
            return Err(ConstructError::Formula(IrInvalid));
        }
        let mut values = vec![];
        for (_, g) in inputs.iter() {
            let value = match g {
                ElementGeom::Scalar(s) => Quantity { dim: Dim::from_kind(s.kind()), si: s.value() },
                ElementGeom::Compound(v) => match v.as_ref() {
                    Geometry::Quantity(q) => *q,
                    _ => return Err(ConstructError::Formula(InputKindMismatch)),
                },
                _ => return Err(ConstructError::Formula(InputKindMismatch)),
            };
            values.push(value)
        }
        let q = self.eval(&values).map_err(ConstructError::Formula)?;
        match q.dim {
            Dim::ONE => ConstructedElement::value(q.si, QuantityKind::Dimensionless),
            Dim::LENGTH => ConstructedElement::value(q.si, QuantityKind::Length),
            Dim::ANGLE => ConstructedElement::value(q.si, QuantityKind::Angle),
            _ => Ok(ConstructedElement::compound(Geometry::Quantity(q))),
        }
    }
}
