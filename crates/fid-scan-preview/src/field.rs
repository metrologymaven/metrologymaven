//! Untrusted, transient display data. No constructor or conversion to kernel fields.
use fid_scan_cmp::{DevParams, DevStatus, Method};
use fid_types::Digest;
use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};

pub const BADGE: &str = "scan.cmp.preview_badge";
pub const MARKER_MISSING: &str = "scan.cmp.preview_marker_missing";

#[derive(Debug, Clone, PartialEq)]
pub struct PreviewField {
    pub(crate) values: Vec<f32>,
    pub(crate) status: Vec<DevStatus>,
    pub(crate) params: DevParams,
    pub(crate) actual_digest: Digest,
    pub(crate) nominal_digest: Digest,
}
impl PreviewField {
    pub fn preview(&self) -> bool {
        true
    }
    pub fn badge(&self) -> &'static str {
        BADGE
    }
    pub fn values(&self) -> &[f32] {
        &self.values
    }
    pub fn status(&self) -> &[DevStatus] {
        &self.status
    }
    pub fn params(&self) -> DevParams {
        self.params
    }
    pub fn actual_digest(&self) -> Digest {
        self.actual_digest
    }
    pub fn nominal_digest(&self) -> Digest {
        self.nominal_digest
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Wire<V, S, T> {
    #[serde(default)]
    preview: bool,
    badge: T,
    values: V,
    status: S,
    params: Params<T>,
    actual_digest: T,
    nominal_digest: T,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Params<T> {
    method: T,
    max_distance: f64,
    max_angle: f64,
}

impl Serialize for PreviewField {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        Wire {
            preview: true,
            badge: BADGE,
            values: &self.values,
            status: self.status.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
            params: Params {
                method: self.params.method.as_str(),
                max_distance: self.params.max_distance,
                max_angle: self.params.max_angle,
            },
            actual_digest: self.actual_digest.as_str(),
            nominal_digest: self.nominal_digest.as_str(),
        }
        .serialize(s)
    }
}
impl<'de> Deserialize<'de> for PreviewField {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let w = Wire::<Vec<f32>, Vec<String>, String>::deserialize(deserializer)?;
        if !w.preview || w.badge != BADGE {
            return Err(D::Error::custom(MARKER_MISSING));
        }
        let bad = || D::Error::custom("scan.cmp.invalid_parameter");
        if w.status.len() != w.values.len()
            || w.values.iter().any(|x| !x.is_finite())
            || !w.params.max_distance.is_finite()
            || w.params.max_distance <= 0.0
            || !(0.0..=std::f64::consts::PI).contains(&w.params.max_angle)
        {
            return Err(bad());
        }
        let status = w
            .status
            .iter()
            .map(|x| DevStatus::ALL.into_iter().find(|s| s.as_str() == x).ok_or_else(bad))
            .collect::<Result<_, _>>()?;
        let method = Method::ALL.into_iter().find(|m| m.as_str() == w.params.method).ok_or_else(bad)?;
        Ok(Self {
            values: w.values,
            status,
            params: DevParams { method, max_distance: w.params.max_distance, max_angle: w.params.max_angle },
            actual_digest: Digest::parse(&w.actual_digest).map_err(|_| bad())?,
            nominal_digest: Digest::parse(&w.nominal_digest).map_err(|_| bad())?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn marker_is_mandatory() -> Result<(), serde_json::Error> {
        let p = PreviewField {
            values: vec![0.01, 0.0],
            status: vec![DevStatus::Valid, DevStatus::NoMatch],
            params: DevParams { method: Method::Normal, max_distance: 0.02, max_angle: 1.0 },
            actual_digest: Digest::from_bytes([1; 32]),
            nominal_digest: Digest::from_bytes([2; 32]),
        };
        let mut wire = serde_json::to_value(&p)?;
        assert_eq!(wire["preview"], true);
        assert_eq!(wire["badge"], BADGE);
        assert_eq!(serde_json::from_value::<PreviewField>(wire.clone())?, p);
        wire["preview"] = false.into();
        assert!(serde_json::from_value::<PreviewField>(wire.clone()).is_err());
        if let Some(v) = wire.as_object_mut() {
            v.remove("preview");
        }
        assert!(serde_json::from_value::<PreviewField>(wire).is_err_and(|e| e.to_string().contains(MARKER_MISSING)));
        Ok(())
    }
}
