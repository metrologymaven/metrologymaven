//! Gauge citation checks for manual readings (`RPT.BALLOON.GAUGE`).
//!
//! `report.check_gauge@1` (`R0`) answers, for a gauge and a date: is it retired, is its
//! calibration current, how many decimals does its resolution support in a unit, and which
//! uncertainty class do its readings get. `RPT.BALLOON.ENTRY` uses [`check`] directly.
//!
//! The gauges belong to `UNC.INST.LIB.REG`; this module only reads them, through
//! [`GaugeRegister`]. It writes nothing, and it holds no float: decimals are compared with
//! exact integers, and with bounds of π where one angle is in radians and the other is not.

use crate::bind::EvidenceClass;
use crate::doc::model::obj;
use crate::fmt::GaugeId;
use fid_canon::CValue;
use fid_gdt::dmt_flow::roster::Date;
use fid_num::kdec::Decimal;
use fid_registry::{CommandDef, DefError, Factor, QuantityCatalogue};
use fid_types::Digest;
use std::fmt;

/// Command ID (`R0`, not journaled).
pub const CHECK_GAUGE: &str = "report.check_gauge@1";

/// Most decimals a reading can have; a finer resolution is `report.resolution_too_fine`.
pub const MAX_DECIMALS: u8 = 9;

/// Most significant digits of a [`Resolution`].
const MAX_RESOLUTION_DIGITS: u128 = 1_000_000_000;

/// Exponents of a [`Resolution`]. Together with the digits they keep every product below in
/// 128 bits for the units of `GEO.FRAME.UNITS`.
const RESOLUTION_EXPONENTS: std::ops::RangeInclusive<i32> = -12..=3;

/// 3.14159265358 < π < 3.14159265359, times 10^11.
const PI_BELOW: u128 = 314_159_265_358;
const PI_ABOVE: u128 = 314_159_265_359;
const PI_SCALE: u128 = 100_000_000_000;

/// The smallest step a gauge shows: a positive decimal in a unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    value: Decimal,
    unit: String,
}

impl Resolution {
    /// `None` unless `value` is a positive decimal with at most nine significant digits and a
    /// last digit between 10^-12 and 10^3. The unit is looked up when the gauge is checked.
    pub fn new(value: &str, unit: &str) -> Option<Resolution> {
        let value = Decimal::parse(value).ok()?;
        let ok = !value.is_negative()
            && !value.is_zero()
            && value.coeff() < MAX_RESOLUTION_DIGITS
            && RESOLUTION_EXPONENTS.contains(&value.exp10());
        ok.then(|| Resolution { value, unit: unit.to_string() })
    }

    pub fn unit(&self) -> &str {
        &self.unit
    }
}

/// Whether a gauge may be used for new readings (`REQ-005`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GaugeStatus {
    Active,
    Retired,
}

impl GaugeStatus {
    const ALL: [GaugeStatus; 2] = [GaugeStatus::Active, GaugeStatus::Retired];

    pub const fn as_str(self) -> &'static str {
        match self {
            GaugeStatus::Active => "active",
            GaugeStatus::Retired => "retired",
        }
    }
}

/// Calibration status on a date (`REQ-002`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Calibration {
    /// The date is on or before the due date.
    Current,
    /// The date is after the due date.
    Overdue,
    /// The date is before that of the calibration.
    NotYet,
    /// The register holds no due date.
    NoDueDate,
}

impl Calibration {
    const ALL: [Calibration; 4] =
        [Calibration::Current, Calibration::Overdue, Calibration::NotYet, Calibration::NoDueDate];

    pub const fn as_str(self) -> &'static str {
        match self {
            Calibration::Current => "current",
            Calibration::Overdue => "overdue",
            Calibration::NotYet => "not_yet",
            Calibration::NoDueDate => "no_due_date",
        }
    }
}

/// The instrument model a gauge links (`UNC.INST.SCHEMA`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelLink {
    pub model_ref: Digest,
    /// The class UNC assigns to the model's readings; `None` while the model is not accepted.
    pub accepted: Option<EvidenceClass>,
}

/// What this module reads of a gauge record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GaugeRecordView {
    pub status: GaugeStatus,
    pub resolution: Resolution,
    /// The date of the calibration, if the register has it.
    pub calibrated_on: Option<Date>,
    pub calibration_due: Option<Date>,
    pub model: Option<ModelLink>,
    /// Who entered this state: `human`, `agent` or `script`.
    pub entered_by: String,
    /// The digest of this state of the entry.
    pub state: Digest,
}

/// The gauge register of `UNC.INST.LIB.REG`, read-only.
pub trait GaugeRegister {
    /// The state of gauge `id` that was in force on `date`, retired gauges included; `None`
    /// when the register does not know the ID on that date.
    fn get(&self, id: &GaugeId, date: Date) -> Option<GaugeRecordView>;
}

/// Uncertainty of a gauge's readings (`REQ-004`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GaugeUncertainty {
    /// No accepted model: UEC-0.
    Uec0,
    /// An accepted model and the class UNC assigns.
    Model { model_ref: Digest, class: EvidenceClass },
}

/// Result of `report.check_gauge@1` (`REQ-006`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GaugeCheckResult {
    pub gauge: GaugeId,
    pub status: GaugeStatus,
    pub calibration: Calibration,
    /// The date of the calibration. Without one, nothing says from when on the gauge is calibrated.
    pub calibrated_on: Option<Date>,
    /// The last date that the calibration covers.
    pub calibrated_until: Option<Date>,
    /// Who entered what this answer rests on.
    pub entered_by: String,
    /// The digest of the state that this answer rests on. If the register is corrected later, a kept answer
    /// shows it by naming a state that is no longer valid.
    pub state: Digest,
    /// `None` when no unit was asked for.
    pub max_decimals: Option<u8>,
    pub uncertainty: GaugeUncertainty,
}

impl GaugeCheckResult {
    /// Machine form; the integer is a decimal string, as everywhere in `fid-report`.
    pub fn to_value(&self) -> CValue {
        let (class, model_ref) = match self.uncertainty {
            GaugeUncertainty::Uec0 => (EvidenceClass::Uec0, CValue::Null),
            GaugeUncertainty::Model { model_ref, class } => (class, CValue::Str(model_ref.to_string())),
        };
        obj([
            ("calibrated_on", self.calibrated_on.map_or(CValue::Null, |d| text(&d.to_string()))),
            ("calibrated_until", self.calibrated_until.map_or(CValue::Null, |d| text(&d.to_string()))),
            ("calibration", text(self.calibration.as_str())),
            ("entered_by", text(&self.entered_by)),
            ("gauge", text(self.gauge.as_str())),
            ("max_decimals", self.max_decimals.map_or(CValue::Null, |d| CValue::Str(d.to_string()))),
            ("state", CValue::Str(self.state.to_string())),
            ("status", text(self.status.as_str())),
            ("uncertainty", obj([("class", text(class.as_str())), ("model_ref", model_ref)])),
        ])
    }
}

/// Typed errors of the gauge check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GaugeError {
    /// `report.gauge_unknown` (`REQ-001`).
    Unknown(GaugeId),
    /// `report.unit_incompatible`: not a unit of the same kind as the gauge's resolution.
    UnitIncompatible { gauge_unit: String },
    /// `report.resolution_too_fine`: more than [`MAX_DECIMALS`] decimals.
    ResolutionTooFine,
    /// `report.bad_params`.
    BadParams(&'static str),
}

impl GaugeError {
    /// Stable error code (CLI, MCP and tests).
    pub fn code(&self) -> &'static str {
        match self {
            GaugeError::Unknown(_) => "report.gauge_unknown",
            GaugeError::UnitIncompatible { .. } => "report.unit_incompatible",
            GaugeError::ResolutionTooFine => "report.resolution_too_fine",
            GaugeError::BadParams(_) => "report.bad_params",
        }
    }
}

impl fmt::Display for GaugeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        match self {
            GaugeError::Unknown(id) => write!(f, ": {}", id.as_str()),
            GaugeError::UnitIncompatible { gauge_unit } => write!(f, ": the gauge reads in {gauge_unit}"),
            GaugeError::ResolutionTooFine => write!(f, ": more than {MAX_DECIMALS} decimals"),
            GaugeError::BadParams(what) => write!(f, ": {what}"),
        }
    }
}

impl std::error::Error for GaugeError {}

/// Checks gauge `id` for a reading taken on `date` and entered in `unit` (`REQ-001`..`REQ-005`).
/// Reads only.
pub fn check(
    register: &dyn GaugeRegister,
    units: &dyn QuantityCatalogue,
    id: &GaugeId,
    date: Date,
    unit: Option<&str>,
) -> Result<GaugeCheckResult, GaugeError> {
    let gauge = register.get(id, date).ok_or_else(|| GaugeError::Unknown(id.clone()))?;
    Ok(GaugeCheckResult {
        gauge: id.clone(),
        status: gauge.status,
        calibration: match gauge.calibration_due {
            _ if gauge.calibrated_on.is_some_and(|on| date < on) => Calibration::NotYet,
            None => Calibration::NoDueDate,
            Some(due) if date > due => Calibration::Overdue,
            Some(_) => Calibration::Current,
        },
        calibrated_on: gauge.calibrated_on,
        calibrated_until: gauge.calibration_due,
        entered_by: gauge.entered_by,
        state: gauge.state,
        max_decimals: unit.map(|u| max_decimals(&gauge.resolution, u, units)).transpose()?,
        uncertainty: match gauge.model {
            Some(ModelLink { model_ref, accepted: Some(class) }) => GaugeUncertainty::Model { model_ref, class },
            _ => GaugeUncertainty::Uec0,
        },
    })
}

/// The decimals `resolution` supports in `unit` (`REQ-003`).
///
/// Where one unit is a whole multiple of the other (mm and m, in and ft, arcmin and deg) and the
/// resolution has at most [`MAX_DECIMALS`] decimals in `unit`, every one of them counts: 0.25 mm
/// supports two, because the gauge can show 1.25 mm, and so does 15 arcmin in degrees.
/// Elsewhere it is the smallest `d` with 10^-d not larger than the resolution. Between radians
/// and other angle units the resolution is compared with its upper bound, so one within 4 parts
/// in 10^12 of 10^-d counts as 10^-d.
pub fn max_decimals(resolution: &Resolution, unit: &str, units: &dyn QuantityCatalogue) -> Result<u8, GaugeError> {
    let incompatible = || GaugeError::UnitIncompatible { gauge_unit: resolution.unit.clone() };
    let (from, to) = factors_of_one_kind(units, &resolution.unit, unit).ok_or_else(incompatible)?;
    let exp = resolution.value.exp10();
    let mut num = vec![resolution.value.coeff(), pow10(exp), from.ratio.num().into(), to.ratio.den().into()];
    let mut den = vec![pow10(-exp), from.ratio.den().into(), to.ratio.num().into()];
    match (from.times_pi, to.times_pi) {
        (true, false) => {
            num.push(PI_ABOVE);
            den.push(PI_SCALE);
        }
        (false, true) => {
            num.push(PI_SCALE);
            den.push(PI_BELOW);
        }
        _ => {}
    }
    // Only a catalogue with much longer factors than GEO.FRAME.UNITS overflows here.
    let product = |v: Vec<u128>| v.into_iter().try_fold(1u128, u128::checked_mul);
    let (num, den) = (product(num).ok_or_else(incompatible)?, product(den).ok_or_else(incompatible)?);

    let whole = from.times_pi == to.times_pi && {
        let up = u128::from(from.ratio.num()) * u128::from(to.ratio.den());
        let down = u128::from(from.ratio.den()) * u128::from(to.ratio.num());
        up != 0 && down != 0 && (up % down == 0 || down % up == 0)
    };
    // An overflow is larger than any denominator.
    let scaled = |d: &u8| num.checked_mul(10u128.pow(u32::from(*d)));
    let exact = (0..=MAX_DECIMALS).find(|d| whole && scaled(d).is_some_and(|n| n % den == 0));
    exact
        .or_else(|| (0..=MAX_DECIMALS).find(|d| scaled(d).is_none_or(|n| n >= den)))
        .ok_or(GaugeError::ResolutionTooFine)
}

/// 10^exp, or 1 for a negative exponent. `exp` is bounded by [`RESOLUTION_EXPONENTS`].
fn pow10(exp: i32) -> u128 {
    10u128.saturating_pow(u32::try_from(exp).unwrap_or(0))
}

/// The factors of two units of the same kind.
fn factors_of_one_kind(units: &dyn QuantityCatalogue, a: &str, b: &str) -> Option<(Factor, Factor)> {
    let names = units.kind_names();
    let kind = names.iter().find(|k| units.accepts(k, a))?;
    if !units.accepts(kind, b) {
        return None;
    }
    Some((units.factor(a)?, units.factor(b)?))
}

/// Wire form of [`check`]: `{gauge, date, unit?}`; unknown keys are `report.bad_params`.
pub fn execute(
    params: &CValue,
    register: &dyn GaugeRegister,
    units: &dyn QuantityCatalogue,
) -> Result<CValue, GaugeError> {
    let CValue::Obj(m) = params else { return Err(GaugeError::BadParams("params must be an object")) };
    if m.keys().any(|k| !["date", "gauge", "unit"].contains(&k.as_str())) {
        return Err(GaugeError::BadParams("unknown parameter"));
    }
    let string = |k: &'static str| match m.get(k) {
        Some(CValue::Str(s)) => Ok(s.as_str()),
        _ => Err(GaugeError::BadParams(k)),
    };
    let gauge = GaugeId::new(string("gauge")?).ok_or(GaugeError::BadParams("gauge"))?;
    let date = Date::parse(string("date")?).ok_or(GaugeError::BadParams("date"))?;
    let unit = match m.get("unit") {
        None | Some(CValue::Null) => None,
        Some(_) => Some(string("unit")?),
    };
    check(register, units, &gauge, date, unit).map(|r| r.to_value())
}

fn text(s: &str) -> CValue {
    CValue::Str(s.to_string())
}

/// The registry definition of `report.check_gauge@1`.
pub fn command_defs() -> Result<Vec<CommandDef>, DefError> {
    let num = crate::json_num::num_usize;
    let strs = |items: &[&str]| CValue::Arr(items.iter().map(|s| text(s)).collect());
    let object = |required: &[&str], properties: CValue| {
        obj([
            ("type", text("object")),
            ("additionalProperties", CValue::Bool(false)),
            ("required", strs(required)),
            ("properties", properties),
        ])
    };
    let gauge = || {
        obj([
            ("type", text("string")),
            ("minLength", num(1)),
            ("maxLength", num(GaugeId::MAX_BYTES)),
            (
                "description",
                text("The gauge, by its ID in the register of gauges. `fid unc list-instrument` shows them."),
            ),
        ])
    };
    let one_of = |values: &[&str]| obj([("type", text("string")), ("enum", strs(values))]);
    let classes = [EvidenceClass::Uec0, EvidenceClass::Uec1, EvidenceClass::Uec2, EvidenceClass::Uec3];
    let def = CommandDef::from_value(obj([
        ("id", text("report.check_gauge")),
        ("major", num(1)),
        ("title", text("Check a gauge before entering manual readings")),
        (
            "description",
            text("Reports for a gauge on a date whether it is retired, its calibration status, the decimals its resolution supports in a unit, and the uncertainty class of its readings."),
        ),
        (
            "params_schema",
            object(
                &["date", "gauge"],
                obj([
                    (
                        "date",
                        obj([
                            ("type", text("string")),
                            ("pattern", text("^[0-9]{4}-[0-9]{2}-[0-9]{2}$")),
                            ("description", text("Date of the reading, YYYY-MM-DD; it must be in the calendar.")),
                        ]),
                    ),
                    ("gauge", gauge()),
                    (
                        "unit",
                        obj([
                            ("type", strs(&["string", "null"])),
                            ("default", CValue::Null),
                            ("description", text("Unit the reading will be entered in, for example mm or in.")),
                        ]),
                    ),
                ]),
            ),
        ),
        (
            "result_schema",
            object(
                &["calibrated_on", "calibrated_until", "calibration", "entered_by", "gauge", "max_decimals", "state", "status", "uncertainty"],
                obj([
                    (
                        "calibrated_on",
                        obj([
                            ("type", strs(&["string", "null"])),
                            ("pattern", text("^[0-9]{4}-[0-9]{2}-[0-9]{2}$")),
                            (
                                "description",
                                text("Date of the calibration, or null if the register does not say from when on it covers."),
                            ),
                        ]),
                    ),
                    (
                        "calibrated_until",
                        obj([
                            ("type", strs(&["string", "null"])),
                            ("pattern", text("^[0-9]{4}-[0-9]{2}-[0-9]{2}$")),
                            ("description", text("Last date that the calibration in force on the date covers.")),
                        ]),
                    ),
                    ("entered_by", one_of(&["human", "agent", "script"])),
                    (
                        "state",
                        obj([
                            ("type", text("string")),
                            ("pattern", text("^sha256:[0-9a-f]{64}$")),
                            (
                                "description",
                                text("Digest of the state of the register that this answer rests on, as show-instrument lists it."),
                            ),
                        ]),
                    ),
                    ("calibration", one_of(&Calibration::ALL.map(Calibration::as_str))),
                    ("gauge", gauge()),
                    ("max_decimals", obj([("type", strs(&["string", "null"])), ("pattern", text("^[0-9]$"))])),
                    ("status", one_of(&GaugeStatus::ALL.map(GaugeStatus::as_str))),
                    (
                        "uncertainty",
                        object(
                            &["class", "model_ref"],
                            obj([
                                ("class", one_of(&classes.map(EvidenceClass::as_str))),
                                (
                                    "model_ref",
                                    obj([("type", strs(&["string", "null"])), ("pattern", text(Digest::PATTERN))]),
                                ),
                            ]),
                        ),
                    ),
                ]),
            ),
        ),
        ("side_effect", text("R0")),
        ("mcp_projection", text("exposed")),
        ("determinism", text("D0")),
        ("idempotency", text("natural")),
        ("fs_effect", text("none")),
        ("undo", text("not_undoable")),
        ("preconditions", CValue::Arr(Vec::new())),
        ("effects", CValue::Arr(Vec::new())),
        ("algorithms", CValue::Arr(Vec::new())),
        ("exposure", strs(&["cli", "mcp"])),
        ("lifecycle", obj([("state", text("active")), ("since", text("2026-12-13"))])),
        ("human_only", CValue::Bool(false)),
        ("network", text("none")),
        ("web", text("available")),
        ("cli_bare", CValue::Bool(false)),
    ]))?;
    fid_registry::explain(vec![def], include_bytes!("gauge_help.json"))
}
