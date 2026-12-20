//! Semantic queries, independent of graphics readback. The same camera and
//! closed polygons are passed to GEO for preview, commit and retargeting.
use super::*;
use fid_geo_cmd::{self as geo, FramePrincipal, GeoTx, SelJournalEntry, SelectionRegistry};
use fid_geo_sel::{resolve_lasso, union, Lasso, ResolveMode, SceneDepth, TriangleRule};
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
    occluders: BTreeSet<Uuid>,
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
    /// Bind all visible geometry in the current viewport, including geometry
    /// that may occlude a requested subset of targets. A standalone query
    /// uses its targets as the scene unless a wider scene is supplied.
    pub fn with_occluders(mut self, scene: BTreeSet<Uuid>) -> Result<Self, Error> {
        if matches!(self.mode, ResolveMode::Visible { .. }) {
            if !self.targets.is_subset(&scene) || scene.len() > 100_000 {
                return Err(Error::InvalidParams);
            }
            self.occluders = scene;
        }
        Ok(self)
    }
    /// Encode the exact camera and stamps GEO will journal on commit.
    pub fn value(&self) -> V {
        use fid_geo_cmd::sel_cmds::{encode_camera_value, encode_lasso_value};
        let mut fields = BTreeMap::from([
            ("camera".into(), encode_camera_value(&self.camera)),
            (
                "polygons".into(),
                V::Arr(
                    self.polygons
                        .iter()
                        .map(|poly| {
                            if self.occluders.len() > 1 {
                                geo::sel_cmds::encode_scene_lasso_value(poly, &self.occluders)
                            } else {
                                encode_lasso_value(poly)
                            }
                        })
                        .collect(),
                ),
            ),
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
        if targets.is_empty() || targets.len() > 100_000 || paths.iter().any(|p| !(3..=4096).contains(&p.len())) {
            return Err(Error::InvalidParams);
        }
        let polygons =
            paths.into_iter().map(|p| Lasso::new(p).map_err(|_| Error::InvalidParams)).collect::<Result<_, _>>()?;
        let occluders = if matches!(mode, ResolveMode::Visible { .. }) { targets.clone() } else { BTreeSet::new() };
        Ok(Self { camera: camera(view)?, polygons, mode, targets, occluders })
    }
    fn resolve_one(&self, id: Uuid, target: &Target, depth: Option<&SceneDepth>) -> Result<Selection, Error> {
        let mut selected = None;
        for poly in &self.polygons {
            let set = match (depth, self.mode) {
                (Some(scene), ResolveMode::Visible { depth_tol }) => {
                    scene.resolve_visible(&target.geometry, poly, target.domain(), TriangleRule::Centroid, depth_tol)
                }
                _ => resolve_lasso(
                    &target.geometry,
                    &self.camera,
                    poly,
                    target.domain(),
                    TriangleRule::Centroid,
                    self.mode,
                ),
            }
            .map_err(|_| Error::SelectionFailed)?;
            selected = Some(match selected {
                Some(first) => union(&first, &set).map_err(|_| Error::SelectionFailed)?,
                None => set,
            });
        }
        let set = selected.ok_or(Error::InvalidParams)?;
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
        let keys: Vec<_> = self.targets.iter().copied().collect();
        if keys.is_empty() {
            return Err(Error::InvalidParams);
        }
        let depth = if self.occluders.len() > 1 {
            let scene = self
                .occluders
                .iter()
                .map(|id| targets.get(id).map(|t| &t.geometry).ok_or(Error::UnknownEntity))
                .collect::<Result<Vec<_>, _>>()?;
            Some(SceneDepth::new(&self.camera, scene).map_err(|_| Error::SelectionFailed)?)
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
                    input: if self.occluders.len() > 1 {
                        geo::ResolveInput::SceneLasso { polygon: polygon.clone(), occluders: self.occluders.clone() }
                    } else {
                        geo::ResolveInput::Lasso(polygon.clone())
                    },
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
