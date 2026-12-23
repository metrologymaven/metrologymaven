//! The operators of uncertainty models as algorithms of the kernel table (`KRN.MAN.ASM`), and what is known
//! about them.
//!
//! A value on an edge is one little-endian double, and a port has the values of its edges one after the
//! other ([`crate::prop::mcm::block`]). These operators take one edge for each port. The parameters are the
//! RFC 8785 bytes of the node's `params`; bytes with another spelling are refused, so that two calls that mean
//! the same are the same. None of them takes a seed.

use fid_kci::{AlgorithmFailure, AlgorithmId, CardError, InputArity, KernelAlgorithm, KernelError};

use super::{circle, linear, product, stylus, thermal};
use crate::dist::UnitCode;
use crate::model::OperatorNode;
use crate::prop::lpu::tan::{TanError, TangentTable};

/// Version of [`traits`].
pub const TABLE: &str = "unc-operators@1";

/// An operator that a model can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    /// `unc.op.linear@1.0.0`.
    Linear,
    /// `unc.op.product@1.0.0`.
    Product,
    /// `unc.op.fit_circle@1.0.0`.
    FitCircle,
    /// `unc.contrib.stylus_radius@1.0.0`.
    StylusRadius,
    /// `unc.contrib.thermal@1.0.0`.
    Thermal,
}

/// What a propagation has to know about an operator beyond its value (D-089 rules 1 and 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Traits {
    /// It has the size of a feature as a parameter, so it is made for one size.
    pub holds_size: bool,
    /// It corrects the measured value. A value that has this correction already would be corrected twice.
    pub corrects_value: bool,
}

impl Operator {
    /// All, by ID.
    pub const ALL: [Operator; 5] =
        [Operator::StylusRadius, Operator::Thermal, Operator::FitCircle, Operator::Linear, Operator::Product];

    /// The algorithm ID.
    pub const fn id(self) -> &'static str {
        match self {
            Operator::Linear => linear::ALGORITHM_ID,
            Operator::Product => product::ALGORITHM_ID,
            Operator::FitCircle => circle::ALGORITHM_ID,
            Operator::StylusRadius => stylus::ALGORITHM_ID,
            Operator::Thermal => thermal::ALGORITHM_ID,
        }
    }

    /// The operator with this ID.
    pub fn find(id: &str) -> Option<Operator> {
        Operator::ALL.into_iter().find(|o| o.id() == id)
    }

    /// The parameter that is the size it is made for, if it holds one.
    pub const fn size_parameter(self) -> Option<&'static str> {
        match self {
            Operator::Linear | Operator::Product | Operator::FitCircle | Operator::StylusRadius => None,
            Operator::Thermal => Some("length"),
        }
    }

    /// Its entry in the table [`TABLE`].
    pub const fn traits(self) -> Traits {
        match self {
            // Its factors are part of the model and say nothing about a size or a correction. What it adds to
            // the value are the results of other operators, which have entries of their own, and inputs. An
            // input with a mean that nobody measured corrects the value. That is seen at the value of the
            // whole model and not here (`fid_kunc::Mark::ValueDiffers`).
            Operator::Linear => Traits { holds_size: false, corrects_value: false },
            // Its factor has no unit, so it is no size. A product corrects the value like a sum does, and that
            // is seen at the same place.
            Operator::Product => Traits { holds_size: false, corrects_value: false },
            // Its directions have no size, and it returns a change that is zero without deviations.
            Operator::FitCircle => Traits { holds_size: false, corrects_value: false },
            // The deviation of the tip radius has the expectation zero. It adds uncertainty and no correction.
            Operator::StylusRadius => Traits { holds_size: false, corrects_value: false },
            // The length is a parameter, and away from 20 degrees C the deviation is not zero.
            Operator::Thermal => Traits { holds_size: true, corrects_value: true },
        }
    }
}

/// What is known about the operator with this ID. One that is not in the table counts as holding a size and
/// correcting the value, because nobody has said that it does not.
pub fn traits(id: &str) -> Traits {
    Operator::find(id).map_or(Traits { holds_size: true, corrects_value: true }, Operator::traits)
}

/// Whether the ports of a node are those that its operator reads. A node with an operator that is not known here
/// is not looked at.
pub fn ports_fit(op: &OperatorNode) -> bool {
    let Some(known) = op.algorithm().and_then(|id| Operator::find(&id.to_string())) else { return true };
    let named = |ports: &[(&str, UnitCode)], out: &str| {
        op.ports_in.len() == ports.len()
            && op.ports_in.iter().zip(ports).all(|(p, (n, u))| p.name == *n && p.unit == *u && p.arity == 1)
            && matches!(op.ports_out.as_slice(), [o] if o.name == out && o.unit == UnitCode::Metre)
    };
    match known {
        Operator::Linear => linear::LinearParams::from_json(&op.params).is_ok_and(|p| p.check_ports(op)),
        Operator::Product => product::ProductParams::from_json(&op.params).is_ok_and(|p| p.check_ports(op)),
        Operator::FitCircle => circle::CircleParams::from_json(&op.params).is_ok_and(|p| p.check_ports(op)),
        Operator::StylusRadius => named(&[(stylus::INPUT_PORT, UnitCode::Metre)], stylus::OUTPUT_PORT),
        Operator::Thermal => {
            let ports = thermal::INPUT_PORTS;
            named(&ports, thermal::OUTPUT_PORT)
                || ports.get(..thermal::PART_PORTS).is_some_and(|part| named(part, thermal::OUTPUT_PORT))
        }
    }
}

/// The derivatives of all of them, for linear propagation.
pub fn tangents() -> Result<TangentTable, TanError> {
    let bad = |_: CardError| TanError::BadCall { operator: TABLE.to_owned(), reason: "algorithm_id" };
    let mut table = TangentTable::new();
    table.register(Box::new(stylus::StylusTangent::new().map_err(bad)?))?;
    table.register(Box::new(thermal::ThermalTangent::new().map_err(bad)?))?;
    table.register(Box::new(circle::CircleTangent::new().map_err(bad)?))?;
    table.register(Box::new(linear::LinearTangent::new().map_err(bad)?))?;
    table.register(Box::new(product::ProductTangent::new().map_err(bad)?))?;
    Ok(table)
}

/// An operator for the kernel table.
#[derive(Debug, Clone)]
pub struct OperatorAlgorithm {
    operator: Operator,
    id: AlgorithmId,
}

impl OperatorAlgorithm {
    /// The algorithm of `operator`.
    pub fn new(operator: Operator) -> Result<OperatorAlgorithm, CardError> {
        Ok(OperatorAlgorithm { operator, id: AlgorithmId::parse(operator.id())? })
    }

    fn compute(&self, params: &[u8], x: &[f64]) -> Result<f64, KernelError> {
        let failed = |code| KernelError::Algorithm(AlgorithmFailure { code });
        match self.operator {
            Operator::Linear => linear::value(&self.linear(params)?, x).map_err(|e| failed(e.code())),
            Operator::Product => product::value(&self.product(params)?, x).map_err(|e| failed(e.code())),
            Operator::FitCircle => circle::value(&self.circle(params)?, x).map_err(|e| failed(e.code())),
            Operator::StylusRadius => {
                let [dr] = x else { return Err(failed("input_count")) };
                stylus::size_deviation(&self.stylus(params)?, *dr).map_err(|e| failed(stylus_code(&e)))
            }
            Operator::Thermal => {
                let q = self.thermal(params)?.with_inputs(x).map_err(|e| failed(thermal_code(&e)))?;
                thermal::length_deviation(&q).map_err(|e| failed(thermal_code(&e)))
            }
        }
    }

    fn linear(&self, params: &[u8]) -> Result<linear::LinearParams, KernelError> {
        let p = linear::LinearParams::from_canonical(params)
            .map_err(|e| KernelError::InvalidParams { reason: e.code() })?;
        same(params, p.canonical_bytes().ok())?;
        Ok(p)
    }

    fn product(&self, params: &[u8]) -> Result<product::ProductParams, KernelError> {
        let p = product::ProductParams::from_canonical(params)
            .map_err(|e| KernelError::InvalidParams { reason: e.code() })?;
        same(params, p.canonical_bytes().ok())?;
        Ok(p)
    }

    fn circle(&self, params: &[u8]) -> Result<circle::CircleParams, KernelError> {
        let p = circle::CircleParams::from_canonical(params)
            .map_err(|e| KernelError::InvalidParams { reason: e.code() })?;
        same(params, p.canonical_bytes().ok())?;
        Ok(p)
    }

    fn stylus(&self, params: &[u8]) -> Result<stylus::StylusParams, KernelError> {
        let p = stylus::StylusParams::from_canonical(params)
            .map_err(|e| KernelError::InvalidParams { reason: stylus_code(&e) })?;
        same(params, p.canonical_bytes().ok())?;
        // The parameters are looked at as a whole, whatever the input is.
        stylus::size_slope(&p).map_err(|e| KernelError::InvalidParams { reason: stylus_code(&e) })?;
        Ok(p)
    }

    fn thermal(&self, params: &[u8]) -> Result<thermal::ThermalParams, KernelError> {
        let p = thermal::ThermalParams::from_canonical(params)
            .map_err(|e| KernelError::InvalidParams { reason: thermal_code(&e) })?;
        same(params, p.canonical_bytes().ok())?;
        if p.length < 0.0 {
            return Err(KernelError::InvalidParams { reason: "negative" });
        }
        Ok(p)
    }
}

fn same(given: &[u8], written: Option<Vec<u8>>) -> Result<(), KernelError> {
    if written.as_deref() == Some(given) {
        Ok(())
    } else {
        Err(KernelError::InvalidParams { reason: "not_canonical" })
    }
}

fn stylus_code(e: &stylus::StylusError) -> &'static str {
    match e {
        stylus::StylusError::InvalidInput { reason, .. } => reason.code(),
        e => e.code(),
    }
}

fn thermal_code(e: &thermal::ThermalError) -> &'static str {
    match e {
        thermal::ThermalError::InvalidInput { reason, .. } => reason.code(),
        e => e.code(),
    }
}

impl KernelAlgorithm for OperatorAlgorithm {
    fn id(&self) -> AlgorithmId {
        self.id.clone()
    }

    fn input_arity(&self) -> InputArity {
        match self.operator {
            // `between` refuses only an empty range. An arity that the card does not have is refused by the table.
            Operator::Linear => InputArity::between(1, linear::MAX_TERMS as u32).unwrap_or(InputArity::exactly(1)),
            Operator::Product => InputArity::between(1, product::MAX_TERMS as u32).unwrap_or(InputArity::exactly(1)),
            Operator::FitCircle => InputArity::between(3, circle::MAX_POINTS as u32).unwrap_or(InputArity::exactly(3)),
            Operator::StylusRadius => InputArity::exactly(1),
            Operator::Thermal => InputArity::between(2, 4).unwrap_or(InputArity::exactly(2)),
        }
    }

    fn validate(&self, params: &[u8]) -> Result<(), KernelError> {
        match self.operator {
            Operator::Linear => self.linear(params).map(drop),
            Operator::Product => self.product(params).map(drop),
            Operator::FitCircle => self.circle(params).map(drop),
            Operator::StylusRadius => self.stylus(params).map(drop),
            Operator::Thermal => self.thermal(params).map(drop),
        }
    }

    fn run(&self, params: &[u8], seed: Option<u64>, inputs: &[&[u8]]) -> Result<Vec<u8>, KernelError> {
        if seed.is_some() {
            return Err(KernelError::InvalidParams { reason: "seed_not_accepted" });
        }
        let mut x = Vec::with_capacity(inputs.len());
        for blob in inputs {
            // One value for each port: none is not read as zero, and of two none is chosen.
            let bytes = <[u8; 8]>::try_from(*blob);
            let bytes = bytes.map_err(|_| KernelError::Algorithm(AlgorithmFailure { code: "input_count" }))?;
            x.push(f64::from_le_bytes(bytes));
        }
        self.compute(params, &x).map(|y| y.to_le_bytes().to_vec())
    }
}
