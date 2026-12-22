//! The points and triangles of a measured element, read out of the project once per drawing. Making a
//! view of a mesh costs a pass over all of it, so whoever draws takes what is here and never asks the
//! project again: a drawing that did so for every point took minutes.
use super::{missing, Refusal};
use fid_geo_types::{FrameRef, GeometryElement, Mesh, PointCloud};
use fid_project::Uuid;
use fid_scan_cmd::{Element, Project};
use fid_view::draw::Point;

pub(super) struct Shape {
    /// Placed for the picture.
    pub points: Vec<Point>,
    /// `None` for a cloud.
    pub triangles: Option<Vec<[u64; 3]>>,
    frame: FrameRef,
}

#[cfg(test)]
thread_local!(pub(super) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

impl Shape {
    pub(super) fn read(
        project: &Project,
        id: Uuid,
        place: impl Fn(Point) -> Result<Point, Refusal>,
    ) -> Result<Self, Refusal> {
        #[cfg(test)]
        READS.set(READS.get() + 1);
        let bad = |why: &str| Refusal(missing(why));
        let at = |p: Option<Point>| place(p.ok_or_else(|| bad("InvalidGeometry"))?);
        let view;
        let mesh = match project.elements.get(&id) {
            Some(Element::Cloud(c)) => {
                let points = (0..c.data.len()).map(|i| at(c.data.point(i))).collect::<Result<_, _>>()?;
                return Ok(Self { points, triangles: None, frame: c.data.frame() });
            }
            _ => {
                view = project.mesh(id).map_err(|e| bad(e.code))?;
                view.mesh()
            }
        };
        Ok(Self {
            points: (0..mesh.vertex_count()).map(|i| at(mesh.vertex(i))).collect::<Result<_, _>>()?,
            triangles: Some(mesh.triangles().collect()),
            frame: mesh.frame(),
        })
    }

    /// An element of these points, for whoever draws elements.
    pub(super) fn element(&self) -> Result<GeometryElement, Refusal> {
        let bad = || Refusal(missing("InvalidGeometry"));
        Ok(match &self.triangles {
            Some(t) => GeometryElement::Mesh(Mesh::from_points(self.frame, &self.points, t).map_err(|_| bad())?),
            None => GeometryElement::PointCloud(PointCloud::from_points(self.frame, &self.points).map_err(|_| bad())?),
        })
    }
}
