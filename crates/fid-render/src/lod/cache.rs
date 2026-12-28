//! Bounded GPU residency. The worker owns its GEO store, and can neither
//! touch the graphics device nor install a chunk. Only the frame thread
//! decides what to upload, pin and evict.
use super::{
    attr::{Attributes, Material, Style},
    raster::{self, Chunk, PointPass},
    trav::*,
};
use crate::frame::{graph::*, tier::PointRasterPath};
use fid_view_state::state::ViewState;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc::{self, Receiver, SyncSender, TrySendError},
};
use wgpu::{self as g, util::DeviceExt};

pub const GPU_MEM_FRACTION: &str = "viz.render.gpu_mem_fraction";
pub const UPLOAD_PER_FRAME: &str = "viz.render.upload_per_frame";
#[derive(Clone, Copy)]
pub struct Budget {
    pub bytes: u64,
    pub per_frame: u64,
}
impl Budget {
    pub fn new(device_memory: u64, fraction: f64, per_frame: u64) -> Result<Self, Error> {
        if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction) || per_frame < 12 {
            return Err(Error::InvalidInput);
        }
        let bytes = (device_memory as f64 * fraction).floor() as u64;
        if bytes < 12 {
            return Err(Error::BudgetTooSmall);
        }
        Ok(Self { bytes, per_frame })
    }
    pub fn for_device(bytes: u64) -> Result<Self, Error> {
        Self::new(bytes, 0.70, 64 << 20)
    }
}
pub struct OocHierarchy {
    nodes: BTreeMap<Id, Node>,
    total: u64,
}
impl ChunkHierarchy for OocHierarchy {
    fn root(&self) -> Id {
        0
    }
    fn node(&self, id: Id) -> Option<&Node> {
        self.nodes.get(&id)
    }
    fn total(&self) -> u64 {
        self.total
    }
}
impl OocHierarchy {
    fn resident(&mut self, id: Id, active: bool) {
        if let Some(n) = self.nodes.get_mut(&id) {
            n.resident = active;
        }
    }
}
struct Incoming {
    chunk: Chunk,
    indices: Vec<u64>,
}
impl Incoming {
    fn pack(points: &[[f64; 3]], indices: Vec<u64>) -> Option<Self> {
        if points.len() != indices.len() {
            return None;
        }
        let chunk = Chunk::pack(points, None, &vec![Attributes::default(); points.len()]).ok()?;
        Some(Self { chunk, indices })
    }
    fn size(&self) -> u64 {
        self.indices.len() as u64 * 12
    }
}
pub struct Resident {
    pub buffer: g::Buffer,
    pub original_indices: Vec<u64>,
    chunk: Chunk,
    last: u64,
}
#[derive(Default, Debug)]
pub struct Changes {
    pub uploaded: u64,
    pub evicted: Vec<Id>,
    pub unavailable: Vec<Id>,
}
pub struct Cache {
    pub tree: OocHierarchy,
    budget: Budget,
    resident: BTreeMap<Id, Resident>,
    bytes: u64,
    in_flight: BTreeSet<Id>,
    failed: BTreeSet<Id>,
    requests: SyncSender<Id>,
    loaded: Receiver<(Id, Option<Incoming>)>,
    pending: Option<(Id, Incoming)>,
    frame: u64,
    pass_cache: std::rc::Rc<std::cell::RefCell<raster::gpu::PointPassCache>>,
}
fn bounds(mut region: Bounds, code: Id) -> Result<Bounds, Error> {
    let bit = 63 - code.leading_zeros();
    if !bit.is_multiple_of(3) {
        return Err(Error::InvalidHierarchy);
    }
    for i in (0..bit / 3).rev() {
        region = child_bounds(region, ((code >> (3 * i)) & 7) as usize);
    }
    Ok(region)
}
/// Only a display copy and an original-index map can cross the worker boundary.
pub type DisplaySample = (Vec<[f64; 3]>, Vec<u64>);
impl Cache {
    /// Pass DisplaySource::layout() and its load callback from GEO.OOC.
    /// The renderer has no dependency on the underlying content store.
    pub fn new(
        device: &g::Device,
        region: Bounds,
        total: u64,
        layout: BTreeMap<Id, u64>,
        load: impl Fn(Id) -> Option<DisplaySample> + Send + 'static,
        budget: Budget,
    ) -> Result<Self, Error> {
        let mut nodes: BTreeMap<Id, Node> = BTreeMap::new();
        if !layout.contains_key(&0) {
            return Err(Error::MissingRoot);
        }
        for (&id, &points) in &layout {
            if points == 0 || points > total {
                return Err(Error::InvalidHierarchy);
            }
            let b = if id == 0 {
                region
            } else {
                let mut parent = id >> 3;
                while parent > 0 && !nodes.contains_key(&parent) {
                    parent >>= 3;
                }
                let node = nodes.get_mut(&parent).ok_or(Error::InvalidHierarchy)?;
                node.children.push(id);
                node.error_m = diagonal(node.bounds);
                bounds(region, id)?
            };
            nodes.insert(id, Node { bounds: b, error_m: 0., points, children: vec![], resident: false });
        }
        let read = move |id: Id| {
            let (points, indices) = load(id)?;
            if points.len() as u64 != *layout.get(&id)? || indices.iter().any(|&i| i >= total) {
                return None;
            }
            Incoming::pack(&points, indices)
        };
        let initial = read(0).ok_or(Error::MissingRoot)?;
        if initial.size() > budget.bytes.min(budget.per_frame).min(device.limits().max_buffer_size) {
            return Err(Error::BudgetTooSmall);
        }
        let (requests, rx) = mpsc::sync_channel::<Id>(16);
        let (tx, loaded) = mpsc::sync_channel(4);
        std::thread::Builder::new()
            .name("display-chunks".into())
            .spawn(move || {
                while let Ok(id) = rx.recv() {
                    let result = read(id);
                    if tx.send((id, result)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| Error::InvalidInput)?;
        let mut this = Self {
            tree: OocHierarchy { nodes, total },
            budget,
            resident: BTreeMap::new(),
            bytes: 0,
            in_flight: BTreeSet::new(),
            failed: BTreeSet::new(),
            requests,
            loaded,
            pending: None,
            frame: 0,
            pass_cache: std::rc::Rc::new(std::cell::RefCell::new(raster::gpu::PointPassCache::default())),
        };
        this.upload(device, 0, initial);
        Ok(this)
    }
    fn upload(&mut self, device: &g::Device, id: Id, data: Incoming) {
        let mut usage = g::BufferUsages::VERTEX;
        if device.limits().max_storage_buffers_per_shader_stage > 0 {
            usage |= g::BufferUsages::STORAGE;
        }
        let buffer = device.create_buffer_init(&g::util::BufferInitDescriptor {
            label: Some("resident point chunk"),
            contents: bytemuck::cast_slice(&data.chunk.points),
            usage,
        });
        self.bytes += buffer.size();
        self.resident
            .insert(id, Resident { buffer, original_indices: data.indices, chunk: data.chunk, last: self.frame });
        self.tree.resident(id, true);
    }
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    pub fn get(&self, id: Id) -> Option<&Resident> {
        self.resident.get(&id)
    }
    pub fn update(&mut self, device: &g::Device, draw: &[Id], requested: &[Id]) -> Result<Changes, Error> {
        self.frame = self.frame.saturating_add(1);
        let mut report = Changes::default();
        for id in draw {
            self.resident.get_mut(id).ok_or(Error::InvalidHierarchy)?.last = self.frame;
        }
        // A candidate larger than the space left by the permanently
        // pinned ancestor can never make progress. Do not let it block
        // every smaller pending upload behind it.
        let root_size = self.resident.get(&0).ok_or(Error::MissingRoot)?.buffer.size();
        let usable = self.budget.bytes.saturating_sub(root_size);
        for &id in requested {
            if self.resident.contains_key(&id) || self.failed.contains(&id) || self.in_flight.contains(&id) {
                continue;
            }
            let size = self.tree.node(id).ok_or(Error::InvalidHierarchy)?.points.saturating_mul(12);
            if size > self.budget.per_frame.min(usable).min(device.limits().max_buffer_size) {
                self.failed.insert(id);
                report.unavailable.push(id);
                continue;
            }
            match self.requests.try_send(id) {
                Ok(()) => {
                    self.in_flight.insert(id);
                }
                Err(TrySendError::Full(_)) => break,
                Err(TrySendError::Disconnected(_)) => return Err(Error::InvalidHierarchy),
            }
        }
        loop {
            let (id, data) = if let Some(item) = self.pending.take() {
                item
            } else {
                let Ok((id, value)) = self.loaded.try_recv() else { break };
                let Some(data) = value else {
                    self.in_flight.remove(&id);
                    if self.failed.insert(id) {
                        report.unavailable.push(id);
                    }
                    continue;
                };
                (id, data)
            };
            let size = data.size();
            if size > self.budget.per_frame - report.uploaded {
                self.pending = Some((id, data));
                break;
            }
            while size > self.budget.bytes - self.bytes {
                let victim = self
                    .resident
                    .iter()
                    .filter(|(id, v)| **id != 0 && v.last != self.frame)
                    .min_by_key(|&(id, v)| (v.last, *id))
                    .map(|(&id, _)| id);
                let Some(victim) = victim else { break };
                let old = self.resident.remove(&victim).ok_or(Error::InvalidHierarchy)?;
                self.bytes -= old.buffer.size();
                self.tree.resident(victim, false);
                report.evicted.push(victim);
            }
            if size > self.budget.bytes - self.bytes {
                self.pending = Some((id, data));
                break;
            }
            self.in_flight.remove(&id);
            self.upload(device, id, data);
            report.uploaded += size;
        }
        Ok(report)
    }

    pub fn register(
        &self,
        graph: &mut FrameGraph,
        view: &ViewState,
        cut: &Cut,
        path: PointRasterPath,
        mut render_id: impl FnMut(Id) -> u32,
    ) -> Result<(), Error> {
        let mut passes = Vec::new();
        let mut extra = cut.stats.total.saturating_sub(cut.stats.displayed);
        for &id in &cut.draw {
            let data = self.get(id).ok_or(Error::InvalidHierarchy)?;
            let count = data.chunk.points.len();
            let pass = PointPass {
                view: view.clone(),
                chunk: data.chunk.clone(),
                style: Style::default(),
                material: Material::Stepped(vec![[148, 163, 184, 255]]),
                render_id: render_id(id),
                index_base: 0,
                total: count as u64 + extra,
            };
            extra = 0;
            pass.validate(graph, path).map_err(|_| Error::InvalidInput)?;
            passes.push(raster::gpu::Draw(
                pass,
                path,
                Some(data.buffer.clone()),
                Some(std::rc::Rc::clone(&self.pass_cache)),
            ));
        }
        graph.set_point_raster(path);
        graph
            .register(PassDecl {
                id: PassId("resident-points"),
                order: 10,
                inputs: vec![],
                outputs: FRAME_TARGETS.to_vec(),
                run: Box::new(Batch(passes)),
            })
            .map_err(|_| Error::InvalidInput)
    }
}

struct Batch(Vec<raster::gpu::Draw>);
impl Pass for Batch {
    fn record(&mut self, ctx: &mut PassContext<'_>) -> Result<(), String> {
        for pass in &mut self.0 {
            pass.record(ctx)?;
        }
        Ok(())
    }
}
