//! The finished checks of a project, as a report shows them.
//!
//! A check has its measured value also when nobody has evaluated an uncertainty. The report then shows the
//! value, says "not evaluated" for the uncertainty and "not decidable" for the decision, which is what the
//! record says. The catalog has no value in that case (`UNC.UEC.CLASS`), so nothing here comes from it.

use super::data::{natural, Data};
use crate::interop::{bad, fields, get, text};
use fid_bus::error::BusError;
use fid_canon::CValue::{self, Str};
use fid_num::fmt::Unit as Shown;
use fid_num::kdec::Decimal;
use fid_project::Uuid;
use fid_report::bind::{CharacteristicItem, EntityKind, ResultItem};
use fid_report::fmt::{Characteristic, LimitSet, LimitUnit, SiValue, ValueKind};
use std::collections::BTreeMap;

/// Decimals of a nominal and its limits are kept up to here. A value without either has 4.
const DECIMALS: std::ops::RangeInclusive<usize> = 3..=6;

/// Whether a result still counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Active,
    Superseded,
    Voided,
}

/// One finished check as the journal has it, with its characteristic as it was when the check ran.
#[derive(Debug, Clone)]
pub(crate) struct Checked {
    /// The ID of the result.
    pub id: Uuid,
    /// The stage that the measured elements are in.
    pub stage: Uuid,
    /// The characteristic as `<plan>/<ID>`, which is how a person names it in a command.
    pub characteristic: String,
    /// The name that a person gave the characteristic.
    pub label: Option<String>,
    /// The complete `fid.gdt-result/2` record.
    pub record: CValue,
    /// Nominal value and limits in the unit of the record: metres, radians or 1. The upper limit has the
    /// bonus of the material condition in it.
    pub nominal: Option<Decimal>,
    pub lower: Option<Decimal>,
    pub upper: Option<Decimal>,
    pub status: Status,
}

fn kind(unit: &str) -> Result<(ValueKind, Shown), BusError> {
    match unit {
        "si:m" => Ok((ValueKind::Length, Shown::Mm)),
        "si:rad" => Ok((ValueKind::Angle, Shown::Rad)),
        "si:1" => Ok((ValueKind::Scalar, Shown::One)),
        _ => Err(bad(format!("a result in {unit}, which no report can show"))),
    }
}

/// Decimals of `number` as it is shown.
fn decimals(number: &Decimal, unit: Shown) -> Option<usize> {
    let shown = if unit == Shown::Mm { number.shift10(3).ok()? } else { *number };
    let shown = shown.to_string();
    Some(shown.split_once('.').map_or(0, |(_, places)| places.trim_end_matches('0').len()))
}

impl Checked {
    fn name(&self) -> String {
        match &self.label {
            Some(label) if !label.trim().is_empty() => format!("{} ({label})", self.characteristic),
            _ => self.characteristic.clone(),
        }
    }

    /// What the drawing asks for. Checks of one characteristic share a row, unless it was edited between.
    fn asked(&self, unit: &str) -> CValue {
        let number = |d: &Option<Decimal>| d.as_ref().map_or(CValue::Null, |d| Str(d.to_string()));
        super::obj([
            ("kind", Str("report_checked_characteristic".into())),
            ("characteristic", Str(self.characteristic.clone())),
            ("label", self.label.clone().map_or(CValue::Null, Str)),
            ("unit", Str(unit.into())),
            ("nominal", number(&self.nominal)),
            ("lower", number(&self.lower)),
            ("upper", number(&self.upper)),
        ])
    }

    fn shown(&self, kind: ValueKind, unit: Shown) -> Characteristic {
        let limits = (self.lower.is_some() || self.upper.is_some()).then_some(LimitSet {
            lower: self.lower,
            upper: self.upper,
            unit: LimitUnit::Si,
        });
        let of = [&self.nominal, &self.lower, &self.upper].into_iter().flatten().filter_map(|d| decimals(d, unit));
        let places = of.max().map_or(4, |n| n.clamp(*DECIMALS.start(), *DECIMALS.end()));
        Characteristic {
            id: self.characteristic.clone(),
            kind: Some(kind),
            unit,
            decimals: u8::try_from(places).ok(),
            limits,
            nominal: self.nominal.and_then(|n| n.to_f64().ok()).map(SiValue::new),
        }
    }
}

/// Adds the checks that still count to `data`, and returns how many do not.
pub(super) fn add(data: &mut Data, checks: Vec<Checked>) -> Result<usize, BusError> {
    let all = checks.len();
    let mut checks: Vec<Checked> = checks.into_iter().filter(|c| c.status == Status::Active).collect();
    let ended = all - checks.len();
    checks.sort_by_cached_key(|c| natural(&c.characteristic));
    let mut known: BTreeMap<Uuid, ()> = BTreeMap::new();
    for check in checks {
        let record = fields(&check.record)?;
        let unit = text(fields(get(record, "value")?)?, "unit")?;
        let (kind, shown) = kind(unit)?;
        if get(fields(get(record, "uncertainty")?)?, "statement")? != &CValue::Null {
            return Err(bad(format!(
                "the uncertainty of {} is not in the journal, so a report cannot show its statement yet",
                check.characteristic
            )));
        }
        let asked = check.asked(unit);
        let id = data.id(&asked)?;
        if known.insert(id, ()).is_none() {
            data.entity(id, EntityKind::Characteristic, &asked)?;
            data.metadata.characteristics.insert(id, check.shown(kind, shown));
            data.model.characteristics.push(CharacteristicItem {
                id,
                name: check.name(),
                char_type: String::new(),
                balloon: None,
                element: None,
                tags: vec![],
            });
        }
        data.entity(check.id, EntityKind::Result, &check.record)?;
        data.model.results.push(ResultItem { id: check.id, characteristic: id, stage: check.stage });
    }
    Ok(ended)
}
