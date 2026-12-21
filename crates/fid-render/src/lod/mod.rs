//! Presentation-only point hierarchy, streaming and raster paths.
pub mod attr;
pub mod cache;
pub mod raster;
pub mod trav;

use crate::frame::{graph::FrameGraph, tier::PointRasterPath};
use fid_canon::CValue as V;
use fid_view_state::state::ViewState;

/// Read resolved CORE.STO.SET values without taking a storage dependency.
/// For example, pass resolved.iter().map(|s| (s.key.as_str(), &s.value)).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub point_budget: u64,
    pub memory_fraction: f64,
    pub upload_per_frame: u64,
    pub force: Option<PointRasterPath>,
    pub oriented: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            point_budget: trav::DEFAULT_POINT_BUDGET,
            memory_fraction: 0.70,
            upload_per_frame: 64 << 20,
            force: None,
            oriented: false,
        }
    }
}
impl Settings {
    pub fn from_resolved<'a>(values: impl IntoIterator<Item = (&'a str, &'a V)>) -> Result<Self, trav::Error> {
        use trav::Error::InvalidInput;
        let numeric = |v: &V| match v {
            V::Num(n) => Ok(*n),
            V::U64(n) => Ok(*n as f64),
            V::I64(n) => Ok(*n as f64),
            _ => Err(InvalidInput),
        };
        let integer = |v: &V, min: f64| {
            let n = numeric(v)?;
            if n.fract() != 0. || !(min..=f64::from(u32::MAX)).contains(&n) {
                return Err(InvalidInput);
            }
            Ok(n as u64)
        };
        let mut out = Self::default();
        for (key, v) in values {
            match key {
                trav::POINT_BUDGET => out.point_budget = integer(v, 1.)?,
                cache::GPU_MEM_FRACTION => {
                    let f = numeric(v)?;
                    if !(0.001..=1.).contains(&f) {
                        return Err(InvalidInput);
                    }
                    out.memory_fraction = f;
                }
                cache::UPLOAD_PER_FRAME => out.upload_per_frame = integer(v, 12.)?,
                raster::POINT_PATH => {
                    let V::Str(path) = v else {
                        return Err(InvalidInput);
                    };
                    out.force =
                        if path == "auto" { None } else { Some(PointRasterPath::parse(path).ok_or(InvalidInput)?) };
                }
                raster::POINT_SPLAT => {
                    let V::Str(s) = v else {
                        return Err(InvalidInput);
                    };
                    out.oriented = match s.as_str() {
                        "pixel" => false,
                        "hqs_surfel" => true,
                        _ => return Err(InvalidInput),
                    };
                }
                _ => {}
            }
        }
        Ok(out)
    }
    pub fn budget(self, bytes: u64) -> Result<cache::Budget, trav::Error> {
        cache::Budget::new(bytes, self.memory_fraction, self.upload_per_frame)
    }
    pub fn cut(self, hierarchy: &impl trav::ChunkHierarchy, view: &ViewState) -> Result<trav::Cut, trav::Error> {
        trav::traverse(hierarchy, view, self.point_budget)
    }
    pub fn register(
        self,
        mut pass: raster::PointPass,
        graph: &mut FrameGraph,
    ) -> Result<PointRasterPath, raster::Error> {
        pass.style.oriented = self.oriented;
        pass.register(graph, self.force)
    }
}
