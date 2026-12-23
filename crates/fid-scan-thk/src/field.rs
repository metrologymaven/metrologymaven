//! The thickness field, its digest and its statistics (spec node `SCAN.THK.TFIELD`).
//!
//! One status and one value per point of the source, in point order. Only a `VALID` point has a
//! value: finite, not negative, in metres.
//!
//! # Digest
//!
//! SHA-256 of `"FIDTHK" | 1 | provenance length u64 | provenance canonical JSON | n u64 |
//! n x (status u8, value f64)`, little-endian; a point without a value has `+0.0`. The status bytes
//! are those of a deviation field. A field with marked points continues with `"edge_limited"` and
//! n bytes, 1 for a marked point.
//!
//! # Marked points
//!
//! A `VALID` point is marked when a face beside it limits its ball, not one opposite (D-095). Its value
//! is no wall thickness, so [`stats`] counts it apart.

use crate::ThkError;
use fid_kci::kci::json::{to_canonical, Json};
use fid_kci::kci::Sha256;
use fid_num::{f, red};
use fid_scan_cmp::DevStatus;
use fid_types::Digest;

/// What a method calls thickness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Definition {
    /// `thk.ray.v1`: the distance from the point along its inward normal to the first opposite
    /// surface.
    Ray,
    /// `thk.sphere.v1`: the diameter of the largest ball that touches the surface at the point from
    /// inside the material and holds no other surface point.
    Sphere,
    /// `thk.material.v1`: the negated signed deviation of a measured point from the nominal faces of
    /// the opposite side.
    Material,
}

impl Definition {
    pub fn id(self) -> &'static str {
        match self {
            Definition::Ray => "thk.ray.v1",
            Definition::Sphere => "thk.sphere.v1",
            Definition::Material => "thk.material.v1",
        }
    }
    /// The method ID with its algorithm version.
    pub fn method(self) -> &'static str {
        match self {
            Definition::Ray => "scan.thk.ray@1.0.0",
            Definition::Sphere => "scan.thk.sphere@1.0.0",
            Definition::Material => "scan.thk.material@1.0.0",
        }
    }
}

/// How a field was made (REQ-SCAN.THK.TFIELD-001).
#[derive(Debug, Clone, PartialEq)]
pub struct ThicknessProvenance {
    pub definition: Definition,
    /// Name and value of every parameter, lengths in metres and angles in radians.
    pub params: Vec<(&'static str, String)>,
    /// Role, element ID and digest of every source.
    pub sources: Vec<(&'static str, String, Digest)>,
    /// The alignment and its digest, when a nominal is used.
    pub alignment: Option<(String, Digest)>,
}

impl ThicknessProvenance {
    /// Canonical JSON; every number is a string.
    pub fn canonical_json(&self) -> Result<Vec<u8>, ThkError> {
        let text = |s: &str| Json::Str(s.to_string());
        let source = |(role, id, digest): &(&str, String, Digest)| {
            Json::Obj(vec![
                ("digest".into(), text(digest.as_str())),
                ("element".into(), text(id)),
                ("role".into(), text(role)),
            ])
        };
        let mut members = vec![
            ("definition".to_string(), text(self.definition.id())),
            ("method".to_string(), text(self.definition.method())),
            ("params".to_string(), Json::Obj(self.params.iter().map(|(k, v)| (k.to_string(), text(v))).collect())),
            ("sources".to_string(), Json::Arr(self.sources.iter().map(source).collect())),
        ];
        if let Some((id, digest)) = &self.alignment {
            let value = Json::Obj(vec![("digest".into(), text(digest.as_str())), ("id".into(), text(id))]);
            members.push(("alignment".to_string(), value));
        }
        to_canonical(&Json::Obj(members)).map_err(|_| ThkError::BadParameter("provenance"))
    }
}

/// A stored thickness analysis. Made only by [`ThicknessFieldBuilder`].
#[derive(Debug, Clone, PartialEq)]
pub struct ThicknessField {
    values: Vec<f64>,
    status: Vec<DevStatus>,
    edge_limited: Vec<bool>,
    provenance: ThicknessProvenance,
    provenance_json: Vec<u8>,
    digest: Digest,
}

impl ThicknessField {
    pub fn len(&self) -> usize {
        self.status.len()
    }
    pub fn is_empty(&self) -> bool {
        self.status.is_empty()
    }
    /// The thickness of point `i` in metres; `None` unless it is `VALID`.
    pub fn value(&self, i: usize) -> Option<f64> {
        match self.status.get(i) {
            Some(DevStatus::Valid) => self.values.get(i).copied(),
            _ => None,
        }
    }
    pub fn status(&self, i: usize) -> Option<DevStatus> {
        self.status.get(i).copied()
    }
    /// Whether point `i` is marked.
    pub fn is_edge_limited(&self, i: usize) -> bool {
        self.edge_limited.get(i) == Some(&true)
    }
    /// One flag per point.
    pub fn edge_limited(&self) -> &[bool] {
        &self.edge_limited
    }
    /// The value column, `+0.0` where a point has none.
    pub fn values(&self) -> &[f64] {
        &self.values
    }
    pub fn statuses(&self) -> &[DevStatus] {
        &self.status
    }
    pub fn provenance(&self) -> &ThicknessProvenance {
        &self.provenance
    }
    pub fn provenance_json(&self) -> &[u8] {
        &self.provenance_json
    }
    pub fn digest(&self) -> Digest {
        self.digest
    }
}

impl ThicknessField {
    /// A field that was computed before, from its stored columns: status bytes, values and marks of the points. It is
    /// made only when its digest, calculated anew over all of it, is the one that was `recorded`.
    pub fn recorded(
        provenance: ThicknessProvenance,
        status: &[u8],
        values: Vec<f64>,
        edge_limited: Vec<bool>,
        recorded: Digest,
    ) -> Option<ThicknessField> {
        if status.len() != values.len() || edge_limited.len() != values.len() {
            return None;
        }
        let of = |b: &u8| DevStatus::ALL.into_iter().find(|s| s.byte() == *b);
        let status: Vec<Option<DevStatus>> = status.iter().map(of).collect();
        let field = ThicknessFieldBuilder { provenance, values, status, edge_limited }.finish().ok()?;
        (field.digest == recorded).then_some(field)
    }
}

/// Collects one result per point. A point that is never set makes the build fail.
#[derive(Debug, Clone)]
pub struct ThicknessFieldBuilder {
    provenance: ThicknessProvenance,
    values: Vec<f64>,
    status: Vec<Option<DevStatus>>,
    edge_limited: Vec<bool>,
}

impl ThicknessFieldBuilder {
    pub fn new(points: usize, provenance: ThicknessProvenance) -> ThicknessFieldBuilder {
        ThicknessFieldBuilder {
            provenance,
            values: vec![0.0; points],
            status: vec![None; points],
            edge_limited: vec![false; points],
        }
    }

    fn set(&mut self, index: usize, status: DevStatus, value: f64) -> Result<(), ThkError> {
        match (self.status.get_mut(index), self.values.get_mut(index)) {
            (Some(s @ None), Some(v)) => {
                *s = Some(status);
                *v = value;
                Ok(())
            }
            _ => Err(ThkError::BadValue { index: index as u64 }),
        }
    }

    /// A thickness in metres (REQ-SCAN.THK.TFIELD-002).
    pub fn valid(&mut self, index: usize, thickness: f64) -> Result<(), ThkError> {
        if !(thickness.is_finite() && thickness >= 0.0) {
            return Err(ThkError::BadValue { index: index as u64 });
        }
        self.set(index, DevStatus::Valid, thickness + 0.0)
    }
    pub fn no_match(&mut self, index: usize) -> Result<(), ThkError> {
        self.set(index, DevStatus::NoMatch, 0.0)
    }
    pub fn excluded(&mut self, index: usize) -> Result<(), ThkError> {
        self.set(index, DevStatus::Excluded, 0.0)
    }

    pub(crate) fn outcome(&mut self, index: usize, outcome: Outcome) -> Result<(), ThkError> {
        match outcome {
            Outcome::Valid(t) => self.valid(index, t),
            Outcome::EdgeLimited(t) => {
                self.valid(index, t)?;
                if let Some(m) = self.edge_limited.get_mut(index) {
                    *m = true;
                }
                Ok(())
            }
            Outcome::NoMatch => self.no_match(index),
            Outcome::Excluded => self.excluded(index),
        }
    }

    pub fn finish(self) -> Result<ThicknessField, ThkError> {
        let status = self
            .status
            .iter()
            .enumerate()
            .map(|(i, s)| s.ok_or(ThkError::BadValue { index: i as u64 }))
            .collect::<Result<Vec<_>, _>>()?;
        let provenance_json = self.provenance.canonical_json()?;
        let mut h = Sha256::new();
        h.update(b"FIDTHK\x01");
        h.update(&(provenance_json.len() as u64).to_le_bytes());
        h.update(&provenance_json);
        h.update(&(status.len() as u64).to_le_bytes());
        for (s, v) in status.iter().zip(&self.values) {
            let mut row = [0; 9];
            row[0] = s.byte();
            row[1..].copy_from_slice(&v.to_bits().to_le_bytes());
            h.update(&row);
        }
        if self.edge_limited.contains(&true) {
            h.update(b"edge_limited");
            h.update(&self.edge_limited.iter().map(|m| u8::from(*m)).collect::<Vec<_>>());
        }
        Ok(ThicknessField {
            values: self.values,
            status,
            edge_limited: self.edge_limited,
            provenance: self.provenance,
            provenance_json,
            digest: Digest::from_bytes(h.finish()),
        })
    }
}

/// The result of a method at one point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Outcome {
    Valid(f64),
    /// A value limited by a face beside the point.
    EdgeLimited(f64),
    NoMatch,
    Excluded,
}

/// Thickness limits in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    min: f64,
    max: f64,
}

impl Limits {
    pub fn new(min: f64, max: f64) -> Result<Limits, ThkError> {
        if min.is_finite() && max.is_finite() && min <= max {
            Ok(Limits { min, max })
        } else {
            Err(ThkError::BadLimits)
        }
    }
    pub fn min(&self) -> f64 {
        self.min
    }
    pub fn max(&self) -> f64 {
        self.max
    }
}

/// Counts and statistics of one region. A value on a limit is within. Marked points are in none of the
/// three classes and not in `min`, `max` and `mean`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RegionStats {
    pub below: u64,
    pub within: u64,
    pub above: u64,
    pub no_match: u64,
    pub excluded: u64,
    /// The marked points, and the smallest value when they are counted too.
    pub edge_limited: u64,
    pub min_with_edges: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub mean: Option<f64>,
}

/// Classifies and summarises the points of `region`, or of the whole field
/// (REQ-SCAN.THK.TFIELD-003).
pub fn stats(field: &ThicknessField, limits: &Limits, region: Option<&[bool]>) -> Result<RegionStats, ThkError> {
    if region.is_some_and(|r| r.len() != field.len()) {
        return Err(ThkError::BadRegion);
    }
    let mut out = RegionStats::default();
    let mut values = Vec::new();
    let mut lowest: Option<f64> = None;
    let bad = |_| ThkError::BadValue { index: 0 };
    for (i, (s, &v)) in field.status.iter().zip(&field.values).enumerate() {
        if region.is_some_and(|r| r.get(i) != Some(&true)) {
            continue;
        }
        match s {
            DevStatus::NoMatch => out.no_match += 1,
            DevStatus::Excluded => out.excluded += 1,
            DevStatus::Valid if field.is_edge_limited(i) => {
                out.edge_limited += 1;
                lowest = Some(lowest.map_or(Ok(v), |l| f::total_min(l, v)).map_err(bad)?);
            }
            DevStatus::Valid => {
                if v < limits.min {
                    out.below += 1;
                } else if v > limits.max {
                    out.above += 1;
                } else {
                    out.within += 1;
                }
                values.push(v);
            }
        }
    }
    if let Some((&first, rest)) = values.split_first() {
        let (mut lo, mut hi) = (first, first);
        for &v in rest {
            lo = f::total_min(lo, v).map_err(bad)?;
            hi = f::total_max(hi, v).map_err(bad)?;
        }
        out.min = Some(lo);
        out.max = Some(hi);
        out.mean = Some(red::mean(&values).map_err(bad)?);
    }
    out.min_with_edges = match (out.min, lowest) {
        (Some(a), Some(b)) => Some(f::total_min(a, b).map_err(bad)?),
        (a, b) => a.or(b),
    };
    Ok(out)
}
