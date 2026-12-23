//! The elements of a project as the evaluators take them: points, and features fitted or built.

use super::{refuse, text_of};
use fid_bus::error::BusError;
use fid_bus::handler::{EntityId, StateView};
use fid_canon::CValue;
use fid_fit::contract::FittedFeature;
use fid_fit_cmd::shape::feature_of;
use fid_geo_cmd::given::{points_of, POINT_SET_TYPE};
use fid_geo_cmd::valued::current_value;
use fid_project::Uuid;
use fid_types::Digest;

/// Points in metres, in the world frame.
pub(super) type Points = Vec<[f64; 3]>;

/// One element of the project in one stage.
#[derive(Debug, Clone)]
pub(super) struct Element {
    /// The digest of its value.
    pub digest: Digest,
    pub shape: Shape,
}

#[derive(Debug, Clone)]
pub(super) enum Shape {
    Points(Points),
    Feature {
        feature: FittedFeature,
        /// The algorithm that made it.
        algorithm: String,
        /// The points it was fitted to. A feature that was built has none.
        points: Option<Points>,
    },
}

fn member<'a>(v: &'a CValue, k: &str) -> Option<&'a CValue> {
    if let CValue::Obj(o) = v {
        o.get(k)
    } else {
        None
    }
}

impl Element {
    /// The element with this ID, or `None` when the project has no such element.
    pub fn find(view: &dyn StateView, stage: &Uuid, id: &str) -> Result<Option<Element>, BusError> {
        let Ok(uuid) = Uuid::parse(id) else { return Ok(None) };
        let Some(entity) = view.entity(&EntityId::new(&uuid.to_string())?) else { return Ok(None) };
        let kind = entity.kind.to_owned();
        let broken = |e: &dyn std::fmt::Display| refuse("element_unreadable", &format!("{id}: {e}"));
        if kind == POINT_SET_TYPE {
            let (digest, value) = current_value(view, &uuid, &kind, stage)?;
            let points = points_of(value).map_err(|e| broken(&e))?;
            return Ok(Some(Element { digest, shape: Shape::Points(points) }));
        }
        if !kind.starts_with("feature.") {
            return Ok(None);
        }
        let (digest, value) = current_value(view, &uuid, &kind, stage)?;
        let feature = feature_of(member(value, "feature")).map_err(|e| broken(&e))?;
        // The points as they were when the feature was fitted, whatever became of the point set.
        let source = member(value, "input").and_then(|i| text_of(i, "digest"));
        let points = match source {
            None => None,
            Some(d) => match view.entity(&EntityId::new(d)?) {
                Some(e) => points_of(e.body).ok(),
                None => None,
            },
        };
        let algorithm = text_of(value, "algorithm").unwrap_or_default().to_owned();
        Ok(Some(Element { digest, shape: Shape::Feature { feature, algorithm, points } }))
    }

    /// As [`Element::find`], but the element has to be there.
    pub fn get(view: &dyn StateView, stage: &Uuid, id: &str) -> Result<Element, BusError> {
        Element::find(view, stage, id)?
            .ok_or_else(|| refuse("element_unknown", &format!("{id} is not a point set or a feature of this project")))
    }

    /// The measured points: of a point set, or those a feature was fitted to.
    pub fn points(&self) -> Option<&Points> {
        match &self.shape {
            Shape::Points(p) => Some(p),
            Shape::Feature { points, .. } => points.as_ref(),
        }
    }

    /// The feature, if it is one.
    pub fn feature(&self) -> Option<&FittedFeature> {
        match &self.shape {
            Shape::Points(_) => None,
            Shape::Feature { feature, .. } => Some(feature),
        }
    }
}

/// Points as one list of coordinates.
pub(super) fn flat(points: &[[f64; 3]]) -> Vec<f64> {
    points.iter().flatten().copied().collect()
}
