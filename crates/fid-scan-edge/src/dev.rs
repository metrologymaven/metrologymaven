//! Trim and normal deviation of an actual edge at the stations of a nominal one (spec node
//! `SCAN.EDGE.EDEV`).
//!
//! At a station `p` with frame `(t, n, b)` and actual edge point `a`: trim is `(a - p) . b`, positive
//! where the part is longer than nominal, and normal is `(a - p) . n`, positive on the outer side. The
//! two are never combined. A station without an actual point has no value and is only counted.
use crate::extract::EdgeHit;
use crate::nominal::Station;
use fid_num::{f, red, NumError};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeDeviation {
    pub trim: f64,
    pub normal: f64,
}

/// Statistics over the stations with a value, metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeStats {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub rms: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EdgeDeviations {
    /// One entry per station, `None` for `NO_MATCH`.
    pub stations: Vec<Option<EdgeDeviation>>,
    /// `None` when no station has a value.
    pub trim: Option<EdgeStats>,
    pub normal: Option<EdgeStats>,
    pub no_match: u64,
}

fn stats(v: &[f64]) -> Result<Option<EdgeStats>, NumError> {
    let Some(&first) = v.first() else { return Ok(None) };
    let (mut min, mut max) = (first, first);
    for x in v {
        min = f::total_min(min, *x)?;
        max = f::total_max(max, *x)?;
    }
    let rms = f::sqrt(red::sum_sq(v)? / v.len() as f64)?;
    Ok(Some(EdgeStats { min, max, mean: red::mean(v)?, rms }))
}

/// The deviations of `hits`, which are one per station in station order.
pub fn deviations(stations: &[Station], hits: &[EdgeHit]) -> Result<EdgeDeviations, NumError> {
    let mut out = Vec::with_capacity(stations.len());
    for (s, hit) in stations.iter().zip(hits) {
        out.push(hit.point().map(|a| {
            let p = s.point();
            let d = [a[0] - p[0], a[1] - p[1], a[2] - p[2]];
            let along = |u: [f64; 3]| (d[0] * u[0] + d[1] * u[1]) + d[2] * u[2];
            EdgeDeviation { trim: along(s.b()), normal: along(s.n()) }
        }));
    }
    let column = |get: fn(&EdgeDeviation) -> f64| out.iter().flatten().map(get).collect::<Vec<f64>>();
    let (trim, normal) = (column(|d| d.trim), column(|d| d.normal));
    Ok(EdgeDeviations {
        trim: stats(&trim)?,
        normal: stats(&normal)?,
        no_match: out.iter().filter(|d| d.is_none()).count() as u64,
        stations: out,
    })
}
