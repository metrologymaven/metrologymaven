//! Decoder for compare.surface_preview@1. A tessellation is looked up by
//! source digest, so that a retessellated CAD handle cannot reuse stale data.
use crate::{display::GpuDisplay, gpu, Error, PreviewField, Result};
use fid_geo_frame::Transform;
use fid_geo_types::Mesh;
use fid_render::frame::graph::FrameGraph;
use fid_scan_cmd::{Cloud, Element, Project};
use fid_scan_cmp::{DevParams, Method};
use fid_types::Digest;
use fid_uuid::Uuid;
use serde::Deserialize;
use std::collections::BTreeMap;

pub const DEFAULT_MAX_POINTS: u64 = 10_000_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    pub actual: String,
    pub nominal: String,
    pub alignment: String,
    pub method: String,
    pub max_distance: f64,
    pub max_angle: f64,
    pub max_points: Option<u64>,
    pub mode: Option<String>,
}

pub struct Preview<'a> {
    pub project: &'a Project,
    pub frame: Option<&'a FrameGraph>,
    pub tessellations: &'a BTreeMap<Digest, Mesh>,
}

pub(crate) enum Points<'a> {
    Cloud(&'a Cloud),
    Mesh(&'a Mesh),
}
pub(crate) struct Input<'a> {
    pub actual: Points<'a>,
    pub actual_digest: Digest,
    pub nominal: &'a Mesh,
    pub nominal_digest: Digest,
    pub alignment: Transform,
    pub params: DevParams,
    pub total: u64,
    pub count: u32,
}

fn mesh(e: &Element) -> Result<&Mesh> {
    match e {
        Element::Mesh(m) => Ok(m),
        Element::DerivedMesh(m) => Ok(m.mesh()),
        _ => Err(Error::InvalidInput),
    }
}
impl Preview<'_> {
    fn resolve(&self, q: &Query) -> Result<Input<'_>> {
        let get = |key: &str| {
            self.project.elements.get(&Uuid::parse(key).map_err(|_| Error::InvalidInput)?).ok_or(Error::InvalidInput)
        };
        let source = get(&q.actual)?;
        let target = get(&q.nominal)?;
        let Element::Alignment { from, to, pose } = get(&q.alignment)? else { return Err(Error::InvalidInput) };
        let (actual, total, frame) = match source {
            Element::Cloud(c) => (Points::Cloud(c), c.data.len(), c.data.frame()),
            e => {
                let m = mesh(e)?;
                (Points::Mesh(m), m.vertex_count(), m.frame())
            }
        };
        let nominal_digest = target.digest();
        let nominal = match target {
            Element::Cad { frame, .. } => {
                if frame != to {
                    return Err(Error::FrameMismatch);
                }
                self.tessellations.get(&nominal_digest).ok_or(Error::InvalidInput)?
            }
            e => mesh(e)?,
        };
        if *from != frame || *to != nominal.frame() {
            return Err(Error::FrameMismatch);
        }
        let method = Method::ALL.into_iter().find(|x| x.as_str() == q.method).ok_or(Error::InvalidInput)?;
        let params = DevParams { method, max_distance: q.max_distance, max_angle: q.max_angle };
        let cap = q.max_points.unwrap_or(DEFAULT_MAX_POINTS);
        if !(1..=DEFAULT_MAX_POINTS).contains(&cap)
            || total == 0
            || !(0.0..=std::f64::consts::PI).contains(&params.max_angle)
            || !(1e-18..=1e18).contains(&params.max_distance)
        {
            return Err(Error::InvalidInput);
        }
        Ok(Input {
            actual,
            actual_digest: source.digest(),
            nominal,
            nominal_digest,
            params,
            alignment: Transform::Rigid(*pose),
            total,
            count: total.min(cap) as u32,
        })
    }

    /// Validate the selection and its requested subsampling bound before
    /// committing any GPU work or reserving a transport result.
    pub fn sample_count(&self, q: &Query) -> Result<u32> {
        Ok(self.resolve(q)?.count)
    }

    /// Default orthographic camera in the nominal XY plane. The exact
    /// deterministic sample indexes must match the compute upload.
    pub fn fit_xy(&self, q: &Query, size: [u32; 2]) -> Result<Vec<[f32; 2]>> {
        let input = self.resolve(q)?;
        if size.contains(&0) {
            return Err(Error::InvalidInput);
        }
        let sample = |k: u32| -> Result<[f64; 3]> {
            let i = (u128::from(k) * u128::from(input.total) / u128::from(input.count)) as u64;
            let p = match input.actual {
                Points::Cloud(c) => c.data.point(i),
                Points::Mesh(m) => m.vertex(i),
            }
            .ok_or(Error::InvalidInput)?;
            input.alignment.apply_point(&p).map_err(|_| Error::InvalidInput)
        };
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for k in 0..input.count {
            let p = sample(k)?;
            for (i, (lower, upper)) in lo.iter_mut().zip(&mut hi).enumerate() {
                *lower = lower.min(p[i]);
                *upper = upper.max(p[i]);
            }
        }
        let scale = ((hi[0] - lo[0]) / size[0] as f64).max((hi[1] - lo[1]) / size[1] as f64).max(f64::MIN_POSITIVE);
        (0..input.count)
            .map(|k| {
                let p = sample(k)?;
                Ok(std::array::from_fn(|axis| {
                    let mid = lo[axis] * 0.5 + hi[axis] * 0.5;
                    (1.9 * (p[axis] - mid) / scale / size[axis] as f64) as f32
                }))
            })
            .collect()
    }

    /// Explicit readback. There is no journal or mutable project reference.
    pub fn readback_field(&self, q: &Query) -> Result<PreviewField> {
        if q.mode.as_deref().is_some_and(|mode| mode != "readback_field") {
            return Err(Error::InvalidInput);
        }
        let graph = self.frame.ok_or(Error::NO_ADAPTER)?;
        let input = self.resolve(q)?;
        gpu::readback(graph, &input)
    }
    /// Interactive operation. This path has no staging copies or mapped buffers.
    pub fn gpu_display(&self, q: &Query) -> Result<GpuDisplay> {
        if q.mode.as_deref().is_some_and(|mode| mode != "gpu_display") {
            return Err(Error::InvalidInput);
        }
        let graph = self.frame.ok_or(Error::NO_ADAPTER)?;
        let input = self.resolve(q)?;
        gpu::display(graph, &input)
    }
    pub fn invoke_mcp(&self, tool: &str, params: &[u8]) -> Result<PreviewField> {
        if tool != "compare_surface_preview" {
            return Err(Error::InvalidInput);
        }
        self.readback_field(&serde_json::from_slice(params).map_err(|_| Error::InvalidInput)?)
    }
    pub fn invoke_cli(&self, group: &str, command: &str, args: &[&str]) -> Result<PreviewField> {
        if (group, command) != ("compare", "surface-preview") {
            return Err(Error::InvalidInput);
        }
        let mut it = args.iter().copied();
        let mut map = BTreeMap::new();
        while let Some(flag) = it.next() {
            if flag == "--json" {
                continue;
            }
            if map.insert(flag, it.next().ok_or(Error::InvalidInput)?).is_some() {
                return Err(Error::InvalidInput);
            }
        }
        let mut take = |key: &str| map.remove(key).ok_or(Error::InvalidInput);
        let mut q = Query {
            actual: take("--actual")?.into(),
            nominal: take("--nominal")?.into(),
            alignment: take("--alignment")?.into(),
            method: take("--method")?.into(),
            max_distance: fid_scan_cmd::cli_quantity("max_distance", take("--max-distance")?)
                .map_err(|_| Error::InvalidInput)?,
            max_angle: fid_scan_cmd::cli_quantity("max_angle", take("--max-angle")?)
                .map_err(|_| Error::InvalidInput)?,
            max_points: None,
            mode: None,
        };
        q.max_points = map.remove("--max-points").map(str::parse).transpose().map_err(|_| Error::InvalidInput)?;
        if !map.is_empty() {
            return Err(Error::InvalidInput);
        }
        self.readback_field(&q)
    }
}
