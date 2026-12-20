//! Semantic queries, independent of graphics readback. The same camera and
//! closed polygons are passed to GEO for preview, commit and retargeting.
use super::*;
use fid_geo_cmd::{self as geo, FramePrincipal, GeoTx, SelJournalEntry, SelectionRegistry};
use fid_geo_sel::{project_point, resolve_lasso, union, DepthBuffer, IndexSet, Lasso, ResolveMode, TriangleRule};
use fid_types::Digest;
use std::collections::BTreeSet;
pub type Pixel = (f64, f64);

#[derive(Debug, Clone)]
pub enum Shape {
    Polygon(Vec<Pixel>),
    Rectangle(Pixel, Pixel),
    Brush { centres: Vec<Pixel>, radius: f64 },
}
#[derive(Debug, Clone)]
pub struct LassoQuery {
    pub camera: Camera,
    pub polygons: Vec<Lasso>,
    pub mode: ResolveMode,
    pub targets: BTreeSet<Uuid>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub entity: Uuid,
    pub domain: Domain,
    pub count: u64,
    pub digest: Digest,
    pub indices: Option<Vec<u64>>,
}

impl LassoQuery {
    /// Encode the exact camera and stamps GEO will journal on commit.
    pub fn value(&self) -> V {
        use fid_geo_cmd::sel_cmds::{encode_camera_value, encode_lasso_value};
        let mut fields = BTreeMap::from([
            ("camera".into(), encode_camera_value(&self.camera)),
            ("polygons".into(), V::Arr(self.polygons.iter().map(encode_lasso_value).collect())),
            ("targets".into(), V::Arr(self.targets.iter().map(|id| V::Str(id.to_string())).collect())),
        ]);
        let mode = match self.mode {
            ResolveMode::Through => "through",
            ResolveMode::Visible { depth_tol } => {
                if let Some(tol) = depth_tol {
                    fields.insert("depth_tol".into(), V::Str(format!("0x{:016x}", tol.to_bits())));
                }
                "visible"
            }
        };
        fields.insert("mode".into(), V::Str(mode.into()));
        V::Obj(fields)
    }
    pub fn new(view: &ViewState, shape: Shape, mode: ResolveMode, targets: BTreeSet<Uuid>) -> Result<Self, Error> {
        let paths = match shape {
            Shape::Polygon(p) => vec![p],
            Shape::Rectangle((x, y), (u, v)) => vec![vec![(x, y), (u, y), (u, v), (x, v)]],
            Shape::Brush { centres, radius }
                if (1..=64).contains(&centres.len()) && radius.is_finite() && radius > 0. =>
            {
                centres
                    .into_iter()
                    .map(|(x, y)| {
                        (0..24)
                            .map(|i| {
                                let (s, c) = (f64::from(i) * std::f64::consts::TAU / 24.).sin_cos();
                                (x + radius * c, y + radius * s)
                            })
                            .collect()
                    })
                    .collect()
            }
            _ => return Err(Error::InvalidParams),
        };
        if targets.is_empty() || paths.iter().any(|p| !(3..=4096).contains(&p.len())) {
            return Err(Error::InvalidParams);
        }
        let polygons =
            paths.into_iter().map(|p| Lasso::new(p).map_err(|_| Error::InvalidParams)).collect::<Result<_, _>>()?;
        Ok(Self { camera: camera(view)?, polygons, mode, targets })
    }
    fn resolve_one(&self, id: Uuid, target: &Target, depth: Option<&DepthBuffer>) -> Result<Selection, Error> {
        let mut selected = None;
        for poly in &self.polygons {
            let set =
                resolve_lasso(&target.geometry, &self.camera, poly, target.domain(), TriangleRule::Centroid, self.mode)
                    .map_err(|_| Error::SelectionFailed)?;
            selected = Some(match selected {
                Some(first) => union(&first, &set).map_err(|_| Error::SelectionFailed)?,
                None => set,
            });
        }
        let mut set = selected.ok_or(Error::InvalidParams)?;
        if let Some(depth) = depth {
            let tol = match self.mode {
                ResolveMode::Visible { depth_tol: Some(tol) } => tol,
                _ => self.camera.default_depth_tol().map_err(|_| Error::InvalidCamera)?,
            };
            let mut keep = vec![];
            for idx in set.iter() {
                let p = match &target.geometry {
                    GeometryElement::PointSet(p) => p.point(idx),
                    GeometryElement::PointCloud(p) => p.point(idx),
                    GeometryElement::Mesh(m) => m.triangle(idx).and_then(|t| {
                        let [Some(a), Some(b), Some(c)] = t.map(|i| m.vertex(i)) else { return None };
                        Some(std::array::from_fn(|i| (a[i] + b[i] + c[i]) / 3.))
                    }),
                    _ => None,
                }
                .ok_or(Error::InvalidGeometry)?;
                if let Some(p) = project_point(&self.camera, p).map_err(|_| Error::InvalidCamera)? {
                    if depth.is_visible(p.sx, p.sy, p.depth, tol) {
                        keep.push(idx);
                    }
                }
            }
            let count = fid_geo_sel::domain_count(&target.geometry, target.domain())
                .map_err(|_| Error::InvalidGeometry)?
                .ok_or(Error::InvalidGeometry)?;
            set = IndexSet::from_indices(target.domain(), &keep, count).map_err(|_| Error::SelectionFailed)?;
        }
        let hash = set.digest(digest(&target.geometry));
        let indices = if set.len() <= 1_000_000 { Some(set.iter().collect()) } else { None };
        Ok(Selection {
            entity: id,
            domain: target.domain(),
            count: set.len(),
            digest: Digest::from_bytes(hash.0),
            indices,
        })
    }
    pub fn resolve(&self, targets: &Targets) -> Result<Vec<Selection>, Error> {
        self.resolve_with_visibility(targets, |_| true)
    }
    pub(crate) fn resolve_with_visibility(
        &self,
        targets: &Targets,
        visible: impl Fn(Uuid) -> bool,
    ) -> Result<Vec<Selection>, Error> {
        let keys: Vec<_> = self.targets.iter().copied().collect();
        if keys.is_empty() {
            return Err(Error::InvalidParams);
        }
        let depth = if matches!(self.mode, ResolveMode::Visible { .. }) && targets.len() > 1 {
            Some(shared_depth(&self.camera, targets.iter().filter_map(|(&id, t)| visible(id).then_some(t)))?)
        } else {
            None
        };
        let workers = std::thread::available_parallelism().map_or(1, usize::from).min(8);
        std::thread::scope(|scope| {
            let mut handles = vec![];
            for group in keys.chunks(keys.len().div_ceil(workers)) {
                let depth = depth.as_ref();
                handles.push(
                    std::thread::Builder::new()
                        .spawn_scoped(scope, move || {
                            group
                                .iter()
                                .map(|id| self.resolve_one(*id, targets.get(id).ok_or(Error::UnknownEntity)?, depth))
                                .collect::<Result<Vec<_>, _>>()
                        })
                        .map_err(|_| Error::SelectionFailed)?,
                );
            }
            let mut rows = vec![];
            for h in handles {
                rows.extend(h.join().map_err(|_| Error::SelectionFailed)??);
            }
            Ok(rows)
        })
    }
    /// Apply inside the caller's GEO transaction. Only semantic queries reach
    /// the journal, including individual brush stamps and their union.
    pub fn commit(
        &self,
        registry: &mut SelectionRegistry,
        tx: &mut GeoTx<'_>,
        journal: &mut Vec<SelJournalEntry>,
        principal: &FramePrincipal,
    ) -> Result<Vec<geo::SelectionResult>, Error> {
        let mut rows = vec![];
        for id in &self.targets {
            let mut previous: Option<geo::SelectionResult> = None;
            for polygon in &self.polygons {
                let params = geo::ResolveSelectionParams {
                    target: *id,
                    domain: None,
                    camera: self.camera,
                    input: geo::ResolveInput::Lasso(polygon.clone()),
                    rule: TriangleRule::Centroid,
                    mode: self.mode,
                };
                let hit = geo::resolve_selection(registry, tx, journal, principal, &params)
                    .map_err(|_| Error::SelectionFailed)?;
                previous = Some(if let Some(a) = previous {
                    geo::combine_selection(
                        registry,
                        tx,
                        journal,
                        principal,
                        &geo::CombineSelectionParams { a: a.id, b: Some(hit.id), op: geo::CombineOp::Union },
                    )
                    .map_err(|_| Error::SelectionFailed)?
                } else {
                    hit
                });
            }
            rows.push(previous.ok_or(Error::InvalidParams)?);
        }
        Ok(rows)
    }
}

fn shared_depth<'a>(cam: &Camera, targets: impl Iterator<Item = &'a Target>) -> Result<DepthBuffer, Error> {
    let mut depth = DepthBuffer::new(cam.viewport.0, cam.viewport.1).map_err(|_| Error::InvalidCamera)?;
    let project = |p| project_point(cam, p).map_err(|_| Error::InvalidCamera);
    for t in targets {
        match &t.geometry {
            GeometryElement::Mesh(mesh) => {
                for tri in mesh.triangles() {
                    let [Some(a), Some(b), Some(c)] = tri.map(|i| mesh.vertex(i)) else {
                        return Err(Error::InvalidGeometry);
                    };
                    if let [Some(a), Some(b), Some(c)] = [project(a)?, project(b)?, project(c)?] {
                        depth.rasterise_screen_triangle(
                            [a.sx, a.sy, a.depth],
                            [b.sx, b.sy, b.depth],
                            [c.sx, c.sy, c.depth],
                            matches!(cam.proj, Projection::Perspective { .. }),
                        );
                    }
                }
            }
            v => {
                let points = match v {
                    GeometryElement::PointSet(p) => p.buffer(),
                    GeometryElement::PointCloud(p) => p.buffer(),
                    _ => return Err(Error::InvalidGeometry),
                };
                for i in 0..points.len() {
                    if let Some(p) = project(points.point(i).ok_or(Error::InvalidGeometry)?)? {
                        depth.splat_point(p.sx, p.sy, p.depth);
                    }
                }
            }
        }
    }
    Ok(depth)
}
