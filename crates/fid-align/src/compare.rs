//! `align.compare_alignments@1` (R1, D0; spec node `ALN.QA.CMP`): how far two alignments are apart. Both are
//! composed to the root first, so they may hang anywhere in the hierarchy. The mathematics is in
//! [`fid_align_solve::cmp`]. The command journals nothing.

use crate::{
    element::{id_value, obj},
    rps_run::Sources,
    workspace::{field, id, invalid, missing, text, vector, EditError, Fields, Workspace, R},
    AlignmentStatus, Transform,
};
use fid_canon::CValue as V;

/// Registry command ID of the comparison.
pub const COMPARE_ALIGNMENTS: &str = "align.compare_alignments@1";

/// The mean of the points of an element, or the centre of a feature.
fn centroid(sources: &Sources, key: &fid_uuid::Uuid) -> R<[f64; 3]> {
    if let Some(cloud) = sources.points.get(key).filter(|c| !c.points.is_empty()) {
        let n = cloud.points.len();
        let mut out = [0.0; 3];
        for (k, x) in out.iter_mut().enumerate() {
            let column: Vec<f64> = (0..n).filter_map(|i| cloud.points.point(i)).map(|p| p[k]).collect();
            *x = fid_num::red::sum(&column).map_err(|_| EditError::new("nan_input"))? / n as f64;
        }
        return Ok(out);
    }
    let known = || EditError::with("element_unsupported", id_value(key));
    let missing = || EditError::with("element_not_found", id_value(key));
    match sources.nominal_point(key) {
        Some((_, point)) => point.ok_or_else(known),
        None if crate::ElementLookup::digest_of(sources, key).is_some() => Err(known()),
        None => Err(missing()),
    }
}

impl Workspace {
    /// The comparison `params` asks for. `sources` holds the element of `at_element`.
    pub fn compare(&self, params: &V, sources: &Sources) -> R<V> {
        let V::Obj(p) = params else { return Err(invalid()) };
        if p.keys().any(|k| !matches!(k.as_str(), "a" | "b" | "at" | "at_element")) {
            return Err(invalid());
        }
        let side = |p: &Fields, k: &str| -> R<Transform> {
            let key = id(field(p, k)?)?;
            if self.model.get(&key).ok_or_else(missing)?.status() == AlignmentStatus::Failed {
                return Err(EditError::with("alignment_failed", id_value(&key)));
            }
            crate::compose_to_root(&self.model, key).map_err(|e| EditError::new(e.code()))
        };
        let (a, b) = (side(p, "a")?, side(p, "b")?);
        let at = match (p.get("at"), p.get("at_element")) {
            (None, None) => [0.0; 3],
            (Some(v), None) => vector(v)?,
            (None, Some(v)) => centroid(sources, &id(v)?)?,
            _ => return Err(EditError::with("invalid_params", text("at and at_element"))),
        };
        let c = fid_align_solve::compare(&a, &b, at).map_err(|e| EditError::new(e.code()))?;
        let point = |v: [f64; 3]| V::Arr(v.into_iter().map(V::Num).collect());
        Ok(obj([
            ("at", point(at)),
            ("translation", point(c.translation_m)),
            ("translation_length", V::Num(c.translation_length_m)),
            ("rotation_angle", V::Num(c.rotation_angle_rad)),
            ("rotation_axis", c.rotation_axis.map_or(V::Null, point)),
            ("scale_ratio", c.scale_ratio.map_or(V::Null, V::Num)),
        ]))
    }
}
