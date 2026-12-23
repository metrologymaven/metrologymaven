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

/// Whether `v` names `key` under one of `roles`.
fn names(v: &V, roles: &[&str], key: &str) -> bool {
    match v {
        V::Obj(o) => o.iter().any(|(k, v)| match v {
            V::Str(s) => roles.contains(&k.as_str()) && s == key,
            // A side of a pair may be {"element": ..}.
            V::Obj(side) if roles.contains(&k.as_str()) => side.get("element") == Some(&V::Str(key.into())),
            v => names(v, roles, key),
        }),
        V::Arr(items) => items.iter().any(|v| names(v, roles, key)),
        _ => false,
    }
}

impl Workspace {
    /// Whether `key` lies in the root frame, as the references of the two alignments do, or among the data that
    /// they place. `None` when neither uses it, or when they use it in both ways.
    fn lies_in_root(&self, key: fid_uuid::Uuid, sides: [fid_uuid::Uuid; 2]) -> Option<bool> {
        let key = key.to_string();
        let any = |roles: &[&str]| {
            let runs = sides.iter().filter_map(|k| self.runs.get(k));
            runs.into_iter().any(|(_, p, _)| names(&V::Obj(p.clone()), roles, &key))
        };
        let reference = any(&["nominal", "reference"]);
        let data = any(&["measured", "primary", "secondary", "tertiary", "point"]);
        (reference != data).then_some(reference)
    }

    /// The comparison `params` asks for. `sources` holds the element of `at_element`.
    pub fn compare(&self, params: &V, sources: &Sources) -> R<V> {
        let V::Obj(p) = params else { return Err(invalid()) };
        if p.keys().any(|k| !matches!(k.as_str(), "a" | "b" | "at" | "at_element" | "at_element_in")) {
            return Err(invalid());
        }
        if p.contains_key("at_element_in") && !p.contains_key("at_element") {
            return Err(EditError::with("invalid_params", text("at_element_in needs at_element")));
        }
        let (ka, kb) = (id(field(p, "a")?)?, id(field(p, "b")?)?);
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
            (None, Some(v)) => {
                let key = id(v)?;
                let centre = centroid(sources, &key)?;
                let said = p.get("at_element_in").map(crate::workspace::string).transpose()?;
                let in_root = match said {
                    Some("root") => Some(true),
                    Some("data") => Some(false),
                    Some(_) => return Err(EditError::with("invalid_params", text("at_element_in is data or root"))),
                    None => self.lies_in_root(key, [ka, kb]),
                };
                match in_root {
                    Some(true) => centre,
                    Some(false) => a.apply_point(&centre).map_err(|_| EditError::new("nan_input"))?,
                    None => {
                        let why = "neither alignment uses this element; say at_element_in data or root";
                        return Err(EditError::with("element_frame_unknown", text(why)));
                    }
                }
            }
            _ => return Err(EditError::with("invalid_params", text("at and at_element"))),
        };
        let c = fid_align_solve::compare(&a, &b, at).map_err(|e| EditError::new(e.code()))?;
        let status = |k| self.model.get(&k).map_or(V::Null, |a| text(a.status().as_str()));
        let marks = [
            (crate::runs::COARSE_WARNING, self.is_coarse(ka) || self.is_coarse(kb)),
            (crate::runs::POOR_FIT, self.is_poor_fit(ka) || self.is_poor_fit(kb)),
            (crate::FITS_ANOTHER_WAY, self.fits_another_way(ka) || self.fits_another_way(kb)),
            (crate::OLD_321_ORIGIN, self.has_old_origin(ka) || self.has_old_origin(kb)),
        ]
        .into_iter()
        .chain(
            crate::doubts::CARRIED
                .into_iter()
                .filter(|c| crate::doubts::goes_first(c))
                .map(|c| (c, self.has_doubt(ka, c) || self.has_doubt(kb, c))),
        );
        let warnings = marks.filter(|m| m.1).map(|m| text(m.0)).collect();
        let point = |v: [f64; 3]| V::Arr(v.into_iter().map(V::Num).collect());
        Ok(obj([
            ("at", point(at)),
            ("translation", point(c.translation_m)),
            ("translation_length", V::Num(c.translation_length_m)),
            ("rotation_angle", V::Num(c.rotation_angle_rad)),
            ("rotation_axis", c.rotation_axis.map_or(V::Null, point)),
            ("status_a", status(ka)),
            ("status_b", status(kb)),
            ("warnings", V::Arr(warnings)),
            ("scale_ratio", c.scale_ratio.map_or(V::Null, V::Num)),
        ]))
    }
}
