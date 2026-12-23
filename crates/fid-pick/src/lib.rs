//! The GPU nominates an entity only. Every returned coordinate comes from
//! GEO's CPU selector operating on the original f64 document-frame geometry.
mod commands;
pub mod lasso;
pub mod readout;
pub mod selset;
pub use commands::*;
use fid_canon::CValue as V;
use fid_geo_frame::Rigid;
use fid_geo_index::PrimitiveBvh;
use fid_geo_sel::{resolve_pick_hit, Camera, Domain, Projection};
use fid_geo_types::{digest, GeometryElement};
use fid_render::{
    headless::OffscreenImage,
    scene::idtab::{IdTable, Identity, Slot},
};
use fid_uuid::Uuid;
use fid_view_state::{
    draw::{cross, dot, sub, unit, Id, Point},
    state::{self, ViewState},
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    UnknownView,
    UnknownEntity,
    InvalidGeometry,
    InvalidCamera,
    InvalidParams,
    UnsupportedSnap,
    StaleFrame,
    SelectionFailed,
    Form,
    NotFeature,
    NoHit,
    IndexOutOfRange,
    UnknownFrame,
}
pub struct Target {
    pub geometry: GeometryElement,
    pub feature: bool,
    bvh: Option<PrimitiveBvh>,
}
impl Target {
    pub fn new(geometry: GeometryElement, feature: bool) -> Result<Self, Error> {
        let bvh = if let GeometryElement::Mesh(mesh) = &geometry {
            let payload: Vec<_> = (0..mesh.triangle_count()).collect();
            Some(PrimitiveBvh::build(mesh, &payload, 1).map_err(|_| Error::InvalidGeometry)?)
        } else if matches!(geometry, GeometryElement::PointSet(_) | GeometryElement::PointCloud(_)) {
            None
        } else {
            return Err(Error::InvalidGeometry);
        };
        Ok(Self { geometry, feature, bvh })
    }
    fn domain(&self) -> Domain {
        if self.bvh.is_some() {
            Domain::Triangles
        } else {
            Domain::Points
        }
    }
}
pub type Targets = BTreeMap<Uuid, Target>;

pub fn camera(view: &ViewState) -> Result<Camera, Error> {
    view.validate().map_err(|_| Error::InvalidCamera)?;
    let c = view.camera;
    let z = unit(sub(c.eye_m, c.target_m));
    let x = unit(cross(c.up, z));
    let rot = [x, cross(z, x), z];
    let tf = Rigid::new(rot, rot.map(|row| -dot(row, c.eye_m))).map_err(|_| Error::InvalidCamera)?;
    let viewport = (view.viewport.width_px, view.viewport.height_px);
    let aspect = f64::from(viewport.0) / f64::from(viewport.1);
    let (near, far) = (c.near_m, c.far_m);
    let proj = match c.projection {
        state::Projection::Perspective { fov_y_rad } => Projection::Perspective { fov_y: fov_y_rad, aspect, near, far },
        state::Projection::Ortho { height_m } => Projection::Ortho { height: height_m, aspect, near, far },
    };
    Ok(Camera { view: tf, proj, viewport })
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PickHit {
    pub entity: Uuid,
    pub sub: u32,
    pub point_m: Point,
    pub uv: Option<[f64; 2]>,
}
impl PickHit {
    pub fn value(self) -> V {
        let mut fields = BTreeMap::from([
            ("entity".into(), V::Str(self.entity.to_string())),
            ("sub".into(), V::Num(self.sub.into())),
            ("point_m".into(), V::Arr(self.point_m.map(V::Num).to_vec())),
        ]);
        if let Some(uv) = self.uv {
            fields.insert("uv".into(), V::Arr(uv.map(V::Num).to_vec()));
        }
        V::Obj(fields)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Neighbourhood {
    One,
    Five,
}
pub struct Frame {
    pub view: ViewState,
    ids: Vec<Id>,
    table: IdTable,
}
impl Frame {
    pub fn capture(view: ViewState, image: OffscreenImage, table: IdTable) -> Result<Self, Error> {
        let m = &image.manifest;
        if view.digest().map_err(|_| Error::InvalidCamera)? != m.view_digest
            || (view.viewport.width_px, view.viewport.height_px) != (m.width, m.height)
            || image.ids.len() as u64 != u64::from(m.width) * u64::from(m.height)
        {
            return Err(Error::StaleFrame);
        }
        Ok(Self { view, ids: image.ids, table })
    }

    pub fn pick_point(&self, targets: &Targets, x: u32, y: u32, area: Neighbourhood) -> Result<Option<PickHit>, Error> {
        let cam = camera(&self.view)?;
        let (w, h) = cam.viewport;
        if x >= w || y >= h {
            return Ok(None);
        }
        let r = if area == Neighbourhood::One { 0 } else { 2 };
        let mut order = vec![];
        for row in y.saturating_sub(r)..=y.saturating_add(r).min(h - 1) {
            for col in x.saturating_sub(r)..=x.saturating_add(r).min(w - 1) {
                order.push((col.abs_diff(x).pow(2) + row.abs_diff(y).pow(2), row, col));
            }
        }
        order.sort_unstable();
        for (_, row, col) in order {
            let Some([rid, _]) = self.ids.get(row as usize * w as usize + col as usize) else { continue };
            // A tombstone or derived glyph is never a geometrical surface.
            let Ok(Some(Slot::Live(Identity::Entity(id)))) = self.table.resolve(*rid) else { continue };
            let Some(t) = targets.get(&id) else { continue };
            let pixel = (f64::from(col) + 0.5, f64::from(row) + 0.5);
            let Ok(Some(hit)) = resolve_pick_hit(&t.geometry, t.bvh.as_ref(), &cam, pixel, 1.0, t.domain()) else {
                continue;
            };
            let (point_m, uv) = match &t.geometry {
                GeometryElement::Mesh(m) => {
                    let (o, d) = fid_geo_sel::resolve::pick_ray(&cam, pixel).map_err(|_| Error::InvalidCamera)?;
                    let p: Point = std::array::from_fn(|k| o[k] + hit.depth * d[k]);
                    let Some(indices) = m.triangle(hit.index) else { continue };
                    let [Some(a), Some(b), Some(c)] = indices.map(|i| m.vertex(i)) else { continue };
                    let n = cross(sub(b, a), sub(c, a));
                    let len = dot(n, n);
                    if len <= 0. || !len.is_finite() {
                        continue;
                    }
                    let u = dot(n, cross(sub(p, a), sub(c, a))) / len;
                    let v = dot(n, cross(sub(b, a), sub(p, a))) / len;
                    if !u.is_finite() || !v.is_finite() || u < -1e-10 || v < -1e-10 || u + v > 1. + 1e-10 {
                        continue;
                    }
                    (p, Some([u, v]))
                }
                GeometryElement::PointCloud(pc) => (pc.point(hit.index).ok_or(Error::InvalidGeometry)?, None),
                GeometryElement::PointSet(ps) => (ps.point(hit.index).ok_or(Error::InvalidGeometry)?, None),
                _ => continue,
            };
            if point_m.iter().any(|p| !p.is_finite())
                || self.view.clips.iter().any(|plane| dot(plane.normal, point_m) < plane.offset_m)
            {
                continue;
            }
            return Ok(Some(PickHit {
                entity: id,
                sub: hit.index.try_into().map_err(|_| Error::InvalidGeometry)?,
                point_m,
                uv,
            }));
        }
        Ok(None)
    }
}
