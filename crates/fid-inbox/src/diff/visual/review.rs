//! The live project is never borrowed mutably. Both document states belong
//! to the review and are dropped with it, including after a failed preview.
use super::VisualDiffDescriptor;
use fid_render::headless::{OffscreenImage, Options, Renderer};
use fid_replay::{fold::Reconstructor, snapshot::DocState};
use fid_view::{
    draw::Scene,
    multi::{Layout, SyncGroup, ViewportLayout},
    nav::{fit_camera, BoundingSphere},
    state::ViewState,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Before,
    After,
    Split,
    Wipe,
    Ghosts,
    Delta,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Fold,
    MissingBounds,
    View,
    Render,
}
pub struct Review {
    pub descriptor: VisualDiffDescriptor,
    pub layout: ViewportLayout,
    pub mode: Mode,
    curtain: f64,
    target: Scene,
    source: Scene,
}
#[derive(Debug)]
pub struct Frame {
    pub rgba: Vec<[u8; 4]>,
    pub labels: Vec<(String, String)>,
}
impl Review {
    pub fn open<S: DocState>(
        mut descriptor: VisualDiffDescriptor,
        view: ViewState,
        fold: &mut impl Reconstructor<S>,
        project: impl Fn(&S) -> Result<Scene, Error>,
    ) -> Result<Self, Error> {
        let before = fold.reconstruct(descriptor.target_head).map_err(|_| Error::Fold)?;
        let after = fold.reconstruct(descriptor.source_head).map_err(|_| Error::Fold)?;
        if before.head != descriptor.target_head || after.head != descriptor.source_head {
            return Err(Error::Fold);
        }
        let target = project(&before.state)?;
        let source = project(&after.state)?;
        let ids = changed(&descriptor);
        for scene in [&target, &source] {
            let mesh = scene
                .meshes
                .iter()
                .filter(|m| ids.contains(&m.entity.to_string()))
                .flat_map(|m| m.vertices.iter().map(|v| v.position));
            let points = scene
                .points
                .iter()
                .filter(|(id, _)| ids.contains(&id.to_string()))
                .flat_map(|(_, p)| p.iter().map(|v| v.position));
            for p in mesh.chain(points) {
                descriptor.extend([p, p]).map_err(|_| Error::MissingBounds)?;
            }
        }
        let layout = ViewportLayout {
            tree: Layout::split("0.5"),
            viewports: BTreeMap::from([("main".into(), view.clone()), ("v2".into(), view)]),
            sync: vec![SyncGroup { rotation_only: false, group: vec!["main".into(), "v2".into()] }],
            bindings: BTreeMap::from([("main".into(), "target".into()), ("v2".into(), "proposal".into())]),
        };
        Ok(Self { descriptor, layout, mode: Mode::Ghosts, curtain: 0.5, target, source })
    }
    pub fn toggle(&mut self) {
        self.mode = if self.mode == Mode::Before { Mode::After } else { Mode::Before };
    }
    pub fn drag(&mut self, x: f64) {
        if x.is_finite() {
            self.mode = Mode::Wipe;
            self.curtain = x.clamp(0., 1.);
        }
    }
    pub fn arrow(&mut self, right: bool) {
        self.drag(self.curtain + if right { 0.01 } else { -0.01 });
    }
    pub fn fly_to(&mut self) -> Result<(), Error> {
        let [lo, hi] = self.descriptor.focus_bounds.ok_or(Error::MissingBounds)?;
        let sphere = BoundingSphere::from_aabb(lo, hi).ok_or(Error::MissingBounds)?;
        let view = self.layout.viewports.get("main").ok_or(Error::View)?;
        let camera = fit_camera(&view.camera, sphere, view.viewport);
        self.layout.set_camera("main", camera).map_err(|_| Error::View)
    }
    // Resolve the actual source pixels after depth testing. Tint and label
    // only visible changed geometry, clipped to the proposal side of a wipe.
    fn style_source(&self, image: &mut OffscreenImage, size: [u32; 2], left: u32, labels: &mut Vec<(String, String)>) {
        let changed = changed(&self.descriptor);
        let mut names = BTreeMap::new();
        for mesh in &self.source.meshes {
            let name = mesh.entity.to_string();
            if changed.contains(&name) {
                for tri in &mesh.triangles {
                    names.entry(tri.id[0]).or_insert_with(|| name.clone());
                }
            }
        }
        for (id, points) in &self.source.points {
            let name = id.to_string();
            if changed.contains(&name) {
                for point in points {
                    names.entry(point.id[0]).or_insert_with(|| name.clone());
                }
            }
        }
        let mut anchors = BTreeMap::new();
        let width = size[0] as usize;
        for (i, (pixel, id)) in image.rgba.iter_mut().zip(&image.ids).enumerate() {
            if i % width < left as usize || id[0] == 0 {
                continue;
            }
            if let Some(name) = names.get(&id[0]) {
                anchors.entry(name).or_insert(i);
                // Amber with a diagonal stipple, so the distinction also
                // survives a monochrome capture.
                let stripe = ((i / width + i % width) / 3).is_multiple_of(2);
                let tint = if stripe { [255, 174, 37] } else { [156, 81, 12] };
                for k in 0..3 {
                    pixel[k] = ((u16::from(pixel[k]) + 2 * tint[k]) / 3) as u8;
                }
            }
        }
        for (name, i) in anchors {
            stamp(&mut image.rgba, size, i, left as usize);
            labels.push((name.clone(), "proposal".into()));
        }
    }

    pub fn render(&self, gpu: &mut Renderer, size: [u32; 2], opts: Options) -> Result<Frame, Error> {
        let [w, h] = size;
        if w < 2 || h == 0 {
            return Err(Error::View);
        }
        let render = |gpu: &mut Renderer, s: &Scene, v: &ViewState, size| {
            gpu.render(s, v, size, Options { read_ids: true, ..opts }).map_err(|_| Error::Render)
        };
        let a = self.layout.viewports.get("main").ok_or(Error::View)?;
        let b = self.layout.viewports.get("v2").ok_or(Error::View)?;
        let mut labels = vec![];
        let rgba = match self.mode {
            Mode::Before => render(gpu, &self.target, a, size)?.rgba,
            Mode::After => {
                let mut image = render(gpu, &self.source, b, size)?;
                self.style_source(&mut image, size, 0, &mut labels);
                image.rgba
            }
            Mode::Split | Mode::Wipe => {
                let split = self.mode == Mode::Split;
                let n = if split { w / 2 } else { (self.curtain * f64::from(w)).round() as u32 };
                let wa = if split { n } else { w };
                let wb = if split { w - n } else { w };
                let left = render(gpu, &self.target, a, [wa, h])?;
                let mut right = render(gpu, &self.source, b, [wb, h])?;
                self.style_source(&mut right, [wb, h], wb - (w - n), &mut labels);
                let mut out = Vec::new();
                for (lhs, rhs) in left.rgba.chunks(wa as usize).zip(right.rgba.chunks(wb as usize)) {
                    out.extend_from_slice(&lhs[..n as usize]);
                    out.extend_from_slice(&rhs[(wb - (w - n)) as usize..]);
                }
                out
            }
            Mode::Delta | Mode::Ghosts => {
                let ids = changed(&self.descriptor);
                let mut layer = self.source.clone();
                layer.meshes.retain(|m| ids.contains(&m.entity.to_string()));
                layer.points.retain(|(id, _)| ids.contains(&id.to_string()));
                let removed: BTreeSet<_> = self.descriptor.removed.iter().collect();
                layer
                    .meshes
                    .extend(self.target.meshes.iter().filter(|m| removed.contains(&m.entity.to_string())).cloned());
                layer
                    .points
                    .extend(self.target.points.iter().filter(|(id, _)| removed.contains(&id.to_string())).cloned());
                let mut names = BTreeMap::new();
                let mut view = b.clone();
                let mut include = |id: u32, name: String| {
                    names.insert(id, name.clone());
                    if removed.contains(&name) {
                        [0.9, 0.12, 0.03]
                    } else if self.descriptor.added.contains(&name) {
                        [0.08, 0.8, 0.23]
                    } else {
                        [1., 0.55, 0.03]
                    }
                };
                for m in &mut layer.meshes {
                    for t in &mut m.triangles {
                        t.colour = include(t.id[0], m.entity.to_string());
                    }
                }
                for (id, sprites) in &mut layer.points {
                    for p in sprites {
                        p.colour = include(p.id[0], id.to_string());
                    }
                }
                view.transparency.retain(|t| !ids.contains(&t.entity.to_string()));
                // Render the proposal independently. A target face coincident
                // with or in front of it must not hide the review annotation.
                let preview = render(gpu, &layer, &view, size)?;
                let mut rgb = preview.rgba;
                if self.mode == Mode::Ghosts {
                    let background = render(gpu, &self.target, a, size)?;
                    for ((pixel, bg), id) in rgb.iter_mut().zip(background.rgba).zip(&preview.ids) {
                        if id[0] == 0 {
                            *pixel = bg;
                        } else {
                            for k in 0..3 {
                                pixel[k] = ((u16::from(pixel[k]) * 2 + u16::from(bg[k])) / 3) as u8;
                            }
                        }
                    }
                }
                let mut anchors = BTreeMap::new();
                for (i, id) in preview.ids.iter().enumerate() {
                    if let Some(name) = names.get(&id[0]) {
                        anchors.entry(name).or_insert(i);
                    }
                }
                for (name, i) in anchors {
                    stamp(&mut rgb, size, i, 0);
                    labels.push((name.clone(), "proposal".into()));
                }
                rgb
            }
        };
        Ok(Frame { rgba, labels })
    }
}
fn changed(d: &VisualDiffDescriptor) -> BTreeSet<String> {
    d.added.iter().chain(&d.changed).chain(&d.removed).cloned().collect()
}

/// Fixed 5x7 bitmap of the literal "proposal". Agent content is never parsed
/// as a glyph stream, executable markup, or a format string.
fn stamp(pixels: &mut [[u8; 4]], size: [u32; 2], i: usize, left: usize) {
    const LETTERS: [[u8; 7]; 8] = [
        [0, 30, 17, 17, 30, 16, 16],
        [0, 0, 22, 25, 16, 16, 16],
        [0, 0, 14, 17, 17, 17, 14],
        [0, 30, 17, 17, 30, 16, 16],
        [0, 0, 14, 17, 17, 17, 14],
        [0, 0, 15, 16, 14, 1, 30],
        [0, 0, 14, 1, 15, 17, 15],
        [12, 4, 4, 4, 4, 4, 14],
    ];
    let [w, h] = size.map(|n| n as usize);
    let x = (i % w).min(w.saturating_sub(49)).max(left);
    let y = (i / w).min(h.saturating_sub(9));
    for row in 0..9.min(h) {
        for col in 0..49.min(w.saturating_sub(x)) {
            let on = (1..8).contains(&row)
                && col > 0
                && (col - 1) % 6 < 5
                && LETTERS[(col - 1) / 6][row - 1] & (16 >> ((col - 1) % 6)) != 0;
            if let Some(px) = pixels.get_mut((y + row) * w + x + col) {
                *px = if on { [255, 255, 255, 255] } else { [33, 22, 11, 255] };
            }
        }
    }
}
