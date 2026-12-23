//! Largest and smallest values of a field, spaced apart (spec node `SCAN.CMP.EXTR`).
//!
//! Candidates are the `VALID` rows inside the optional region. They are taken in order of value
//! (descending for the high side, ascending for the low side; equal values by lowest row), and a
//! candidate counts only if it is at least the separation away from every one taken before it on the
//! same side.
//!
//! In a **signed** field (a deviation) the high side takes only values above zero and the low side
//! only values below it, so a field without a dent reports none. In an unsigned one (a thickness) both
//! sides take any value: the low side is then the thinnest places.

use crate::DevStatus;

/// Most extremes per side.
pub const MAX_COUNT: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtremeError {
    /// The count is outside `1 ..= MAX_COUNT`, or the separation is negative or not finite.
    InvalidParameter(&'static str),
    /// The columns, the region or the positions do not have one row per point.
    InvalidField,
    /// The region has another length than the field.
    Stale,
}

impl ExtremeError {
    pub fn code(&self) -> &'static str {
        match self {
            ExtremeError::InvalidParameter(_) | ExtremeError::InvalidField => "scan.cmp.invalid_parameter",
            ExtremeError::Stale => "geo.selection.stale",
        }
    }
}

/// One extreme: its row, position in metres and value in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Extreme {
    pub index: u64,
    pub position: [f64; 3],
    pub value: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extremes {
    /// Descending by value.
    pub positive: Vec<Extreme>,
    /// Ascending by value.
    pub negative: Vec<Extreme>,
}

/// The rows of a field to search.
#[derive(Clone, Copy)]
pub struct Rows<'a> {
    pub values: &'a [f64],
    pub status: &'a [DevStatus],
    /// The position of a row in metres.
    pub position: &'a dyn Fn(u64) -> Option<[f64; 3]>,
    pub signed: bool,
}

/// Up to `count` extremes per side, at least `separation` metres apart.
pub fn extremes(
    rows: &Rows<'_>,
    region: Option<&[bool]>,
    count: usize,
    separation: f64,
) -> Result<Extremes, ExtremeError> {
    if !(1..=MAX_COUNT).contains(&count) {
        return Err(ExtremeError::InvalidParameter("count"));
    }
    if !(separation.is_finite() && separation >= 0.0) {
        return Err(ExtremeError::InvalidParameter("separation"));
    }
    if rows.values.len() != rows.status.len() {
        return Err(ExtremeError::InvalidField);
    }
    if region.is_some_and(|r| r.len() != rows.values.len()) {
        return Err(ExtremeError::Stale);
    }
    let mut order: Vec<(f64, u64)> = Vec::new();
    for (i, (&v, s)) in rows.values.iter().zip(rows.status).enumerate() {
        if *s != DevStatus::Valid || region.is_some_and(|r| r.get(i) != Some(&true)) {
            continue;
        }
        if !v.is_finite() {
            return Err(ExtremeError::InvalidField);
        }
        order.push((v + 0.0, i as u64));
    }
    let mut out = Extremes::default();
    order.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    out.positive = take(rows, order.iter().take_while(|c| !rows.signed || c.0 > 0.0), count, separation)?;
    order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    out.negative = take(rows, order.iter().take_while(|c| !rows.signed || c.0 < 0.0), count, separation)?;
    Ok(out)
}

fn take<'a>(
    rows: &Rows<'_>,
    candidates: impl Iterator<Item = &'a (f64, u64)>,
    count: usize,
    separation: f64,
) -> Result<Vec<Extreme>, ExtremeError> {
    let mut out: Vec<Extreme> = Vec::new();
    for &(value, index) in candidates {
        if out.len() == count {
            break;
        }
        let position = (rows.position)(index).ok_or(ExtremeError::InvalidField)?;
        let near = |e: &Extreme| {
            let d = [position[0] - e.position[0], position[1] - e.position[1], position[2] - e.position[2]];
            (d[0] * d[0] + d[1] * d[1]) + d[2] * d[2] < separation * separation
        };
        if !out.iter().any(near) {
            out.push(Extreme { index, position, value });
        }
    }
    Ok(out)
}
