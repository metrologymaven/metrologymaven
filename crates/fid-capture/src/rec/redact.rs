//! VIZ.CAPTURE.REC.REDACT. Only a masked frame can cross the encoder boundary.
use fid_canon::CValue;
use fid_shell::{
    dock::host::WindowId,
    panel::{PanelId, PanelMeta},
};
use fid_store::settings::{Resolved, Scope, SettingWarning};
pub use fid_view_defs::redaction_settings;
use std::collections::BTreeSet;
pub const KEY: &str = "capture.redacted_panels";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redactions(BTreeSet<PanelId>);

impl Redactions {
    /// None means the user policy could not be loaded. Do not expose any pixels.
    pub fn from_settings(values: &[Resolved], warnings: &[SettingWarning]) -> Option<Self> {
        if warnings.iter().any(|w| w.scope == Scope::User && w.key.as_deref().is_none_or(|k| k == KEY)) {
            return None;
        }
        let mut entries = values.iter().filter(|v| v.key == KEY);
        let entry = entries.next()?;
        if entries.next().is_some() {
            return None;
        }
        let CValue::Arr(ids) = &entry.value else { return None };
        let mut result = BTreeSet::new();
        for id in ids {
            let CValue::Str(raw) = id else { return None };
            result.insert(PanelId::parse(raw).ok()?);
        }
        Some(Self(result))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}
impl PixelRect {
    fn clip(self, w: u32, h: u32) -> Option<Self> {
        let x = self.x.max(0);
        let y = self.y.max(0);
        let right = (i64::from(self.x) + i64::from(self.w)).min(i64::from(w));
        let bottom = (i64::from(self.y) + i64::from(self.h)).min(i64::from(h));
        if right <= i64::from(x) || bottom <= i64::from(y) {
            return None;
        }
        Some(Self { x, y, w: (right - i64::from(x)) as u32, h: (bottom - i64::from(y)) as u32 })
    }
}
pub struct LayoutSnapshot<'a> {
    pub window_id: WindowId,
    pub mono_ns: u64,
    pub width: u32,
    pub height: u32,
    pub panels: &'a [(PanelMeta, PixelRect)],
    pub settings: &'a Redactions,
}
pub fn mask_for(snapshot: &LayoutSnapshot<'_>) -> Vec<PixelRect> {
    snapshot
        .panels
        .iter()
        .filter(|(p, _)| p.redact_in_capture || snapshot.settings.0.contains(&p.id))
        .filter_map(|(_, r)| r.clip(snapshot.width, snapshot.height))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub struct Frame {
    window_id: WindowId,
    mono_ns: u64,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    redacted_rectangles: usize,
}
impl Frame {
    pub fn new(window_id: WindowId, mono_ns: u64, width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let len = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if width == 0 || height == 0 || len != rgba.len() {
            return None;
        }
        Some(Self { window_id, mono_ns, width, height, rgba, redacted_rectangles: 0 })
    }
    /// Consume the unmasked buffer. A stale or mismatched layout is as unsafe as a missing one.
    pub fn prepare(mut self, snapshot: Option<&LayoutSnapshot<'_>>) -> MaskedFrame {
        let layout = snapshot.filter(|s| {
            s.window_id == self.window_id
                && s.mono_ns == self.mono_ns
                && s.width == self.width
                && s.height == self.height
        });
        let mask =
            layout.map(mask_for).unwrap_or_else(|| vec![PixelRect { x: 0, y: 0, w: self.width, h: self.height }]);
        apply_mask(&mut self, &mask);
        MaskedFrame(self)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct MaskedFrame(Frame);
impl MaskedFrame {
    pub fn pixels(&self) -> &[u8] {
        &self.0.rgba
    }
    pub fn redacted_rectangles(&self) -> usize {
        self.0.redacted_rectangles
    }
    pub fn mono_ns(&self) -> u64 {
        self.0.mono_ns
    }
    pub fn dimensions(&self) -> (u32, u32) {
        (self.0.width, self.0.height)
    }
}

pub fn apply_mask(frame: &mut Frame, rects: &[PixelRect]) {
    let stride = frame.width as usize * 4;
    for r in rects.iter().filter_map(|r| r.clip(frame.width, frame.height)) {
        let x = r.x as usize;
        let y = r.y as usize;
        for row in y..y + r.h as usize {
            // Frame::new verified the complete stride and buffer length.
            let from = row * stride + x * 4;
            let end = from + r.w as usize * 4;
            for (i, pixel) in frame.rgba[from..end].as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let v = if (x + i + row) % 8 < 2 { 88 } else { 40 };
                pixel.copy_from_slice(&[v, v, v, 255]);
            }
        }
        frame.redacted_rectangles = frame.redacted_rectangles.saturating_add(1);
    }
}
