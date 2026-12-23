//! One CPU assignment and canonical weighted summary for any scalar field.
use crate::{number::es_number, DevStatus};
use fid_geo_types::Mesh;
use fid_kci::kci::Sha256;
use fid_types::Digest;
use std::sync::atomic::{AtomicBool, Ordering};
pub const NO_DATA: u16 = u16::MAX;
/// The bin of a point whose value is kept out of the bands (D-095).
pub const EDGE_LIMITED: u16 = NO_DATA - 1;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    BadBandSet,
    InvalidField,
    Cancelled,
    Stale,
}
impl Error {
    pub fn code(self) -> &'static str {
        match self {
            Self::BadBandSet => "scan.cmp.bad_band_set",
            Self::InvalidField => "scan.cmp.invalid_parameter",
            Self::Cancelled => "cancelled",
            Self::Stale => "geo.selection.stale",
        }
    }
}
type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone, PartialEq)]
pub struct BandSet {
    edges: Vec<f64>,
    lower: Option<f64>,
    upper: Option<f64>,
    digest: Digest,
}
fn decimal(x: f64) -> Result<String> {
    es_number(x).ok_or(Error::BadBandSet)
}
fn opt(v: Option<f64>) -> Result<String> {
    v.map(decimal).transpose().map(|s| s.unwrap_or_else(|| "null".into()))
}
impl BandSet {
    pub fn new(edges: Vec<f64>, lower: Option<f64>, upper: Option<f64>) -> Result<Self> {
        if edges.len() >= EDGE_LIMITED as usize
            || edges.iter().any(|x| !x.is_finite())
            || edges.windows(2).any(|x| x[0] >= x[1])
            || lower.zip(upper).is_some_and(|(l, u)| l > u)
        {
            return Err(Error::BadBandSet);
        }
        let mut b = Self { edges, lower, upper, digest: Digest::TOMBSTONE };
        let mut sha = Sha256::new();
        sha.update(&b.canonical_json()?);
        b.digest = Digest::from_bytes(sha.finish());
        Ok(b)
    }
    pub fn canonical_json(&self) -> Result<Vec<u8>> {
        let edges = self.edges.iter().map(|&x| decimal(x)).collect::<Result<Vec<_>>>()?.join(",");
        Ok(format!(
            r#"{{"boundaries":[{edges}],"tolerance_lower":{},"tolerance_upper":{}}}"#,
            opt(self.lower)?,
            opt(self.upper)?
        )
        .into_bytes())
    }
    pub fn digest(&self) -> Digest {
        self.digest
    }
    pub fn boundaries(&self) -> &[f64] {
        &self.edges
    }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub count: u64,
    pub fraction: f64,
    pub lower: Option<f64>,
    pub upper: Option<f64>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Binned {
    pub field_digest: Digest,
    pub band_set_digest: Digest,
    pub bins: Vec<u16>,
    pub summary: Vec<Summary>,
    pub no_data_count: u64,
    /// Points in no band because an edge limits their value; `None` for a field without that mark.
    pub edge_limited_count: Option<u64>,
}
impl Binned {
    pub fn canonical_json(&self) -> Result<Vec<u8>> {
        let rows = self
            .summary
            .iter()
            .enumerate()
            .map(|(i, b)| {
                Ok(format!(
                    r#"{{"bin":{i},"count":{},"fraction":{},"lower":{},"upper":{}}}"#,
                    b.count,
                    decimal(b.fraction)?,
                    opt(b.lower)?,
                    opt(b.upper)?
                ))
            })
            .collect::<Result<Vec<String>>>()?;
        let bins = self.bins.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
        let marked = self.edge_limited_count.map_or(String::new(), |n| format!(r#""edge_limited_count":{n},"#));
        Ok(format!(
            r#"{{"band_set_digest":"{}","bins":[{bins}],{marked}"field_digest":"{}","no_data_count":{},"summary":[{}]}}"#,
            self.band_set_digest.as_str(),
            self.field_digest.as_str(),
            self.no_data_count,
            rows.join(",")
        )
        .into_bytes())
    }
}

/// Binary carry reduction stores only one subtotal at each power of two.
#[derive(Default)]
struct Sum {
    count: u64,
    partials: Vec<f64>,
}
impl Sum {
    fn push(&mut self, mut x: f64) {
        let depth = self.count.trailing_ones() as usize;
        for partial in self.partials.iter_mut().take(depth) {
            x += *partial;
            *partial = 0.;
        }
        if depth == self.partials.len() {
            self.partials.push(x);
        } else {
            self.partials[depth] = x;
        }
        self.count += 1;
    }
    fn value(&self) -> f64 {
        self.partials.iter().sum()
    }
}

pub fn vertex_weights(mesh: &Mesh) -> Result<Vec<f64>> {
    vertex_weights_cancellable(mesh, &|| false)
}
pub fn vertex_weights_cancellable(mesh: &Mesh, cancel: &dyn Fn() -> bool) -> Result<Vec<f64>> {
    let mut weights = vec![0.; mesh.vertex_count() as usize];
    for (row, t) in mesh.triangles().enumerate() {
        if row % 4096 == 0 && cancel() {
            return Err(Error::Cancelled);
        }
        let [a, b, c] = t.map(|i| mesh.vertex(i).ok_or(Error::InvalidField));
        let (a, b, c) = (a?, b?, c?);
        let [x, y, z] = [0, 1, 2].map(|k| b[k] - a[k]);
        let [u, v, w] = [0, 1, 2].map(|k| c[k] - a[k]);
        let [p, q, r] = [y * w - z * v, z * u - x * w, x * v - y * u];
        let third = fid_num::f::sqrt(p * p + q * q + r * r).map_err(|_| Error::InvalidField)? / 6.;
        for i in t {
            weights[i as usize] += third;
        }
    }
    Ok(weights)
}
#[derive(Clone, Copy)]
pub struct ScalarField<'a> {
    pub digest: Digest,
    pub values: &'a [f64],
    pub status: &'a [DevStatus],
    pub weights: Option<&'a [f64]>,
}
pub fn surface_bin(
    f: ScalarField<'_>,
    bands: &BandSet,
    selection: Option<&[bool]>,
    cancel: &AtomicBool,
) -> Result<Binned> {
    surface_bin_cancellable(f, bands, selection, &|| cancel.load(Ordering::Relaxed))
}

/// Poll the scheduler and viewport cancellation sources in one traversal.
pub fn surface_bin_cancellable(
    f: ScalarField<'_>,
    bands: &BandSet,
    selection: Option<&[bool]>,
    cancel: &dyn Fn() -> bool,
) -> Result<Binned> {
    surface_bin_marked(f, None, bands, selection, cancel)
}

/// Like [`surface_bin_cancellable`], with the points in `marked` in the bin [`EDGE_LIMITED`].
pub fn surface_bin_marked(
    f: ScalarField<'_>,
    marked: Option<&[bool]>,
    bands: &BandSet,
    selection: Option<&[bool]>,
    cancel: &dyn Fn() -> bool,
) -> Result<Binned> {
    let n = f.values.len();
    if marked.is_some_and(|m| m.len() != n) || f.status.len() != n || f.weights.is_some_and(|w| w.len() != n) {
        return Err(Error::InvalidField);
    }
    if selection.is_some_and(|s| s.len() != n) {
        return Err(Error::Stale);
    }
    let mut sums = std::iter::repeat_with(Sum::default).take(bands.edges.len() + 1).collect::<Vec<_>>();
    let mut bins = Vec::with_capacity(n);
    let mut total = Sum::default();
    let mut no_data_count = 0;
    let mut edge_limited = 0;
    for (i, &v) in f.values.iter().enumerate() {
        if i % 4096 == 0 && cancel() {
            return Err(Error::Cancelled);
        }
        if f.status[i] != DevStatus::Valid || selection.is_some_and(|s| !s[i]) {
            bins.push(NO_DATA);
            no_data_count += 1;
            continue;
        }
        if marked.is_some_and(|m| m[i]) {
            bins.push(EDGE_LIMITED);
            edge_limited += 1;
            continue;
        }
        let w = f.weights.map_or(1., |weights| weights[i]);
        if !w.is_finite() || w < 0. || !v.is_finite() {
            return Err(Error::InvalidField);
        }
        let j = bands.edges.partition_point(|b| *b < v);
        bins.push(j as u16);
        sums[j].push(w);
        total.push(w);
    }
    let weight = total.value();
    if !weight.is_finite() || (total.count > 0 && weight == 0.) {
        return Err(Error::InvalidField);
    }
    let summary = sums
        .into_iter()
        .enumerate()
        .map(|(i, sum)| Summary {
            count: sum.count,
            fraction: if weight > 0. { sum.value() / weight } else { 0. },
            lower: i.checked_sub(1).and_then(|j| bands.edges.get(j).copied()),
            upper: bands.edges.get(i).copied(),
        })
        .collect();
    Ok(Binned {
        field_digest: f.digest,
        band_set_digest: bands.digest,
        bins,
        summary,
        no_data_count,
        edge_limited_count: marked.map(|_| edge_limited),
    })
}
