//! Loss recovery owns only the presentation device. Scene data and project
//! commands remain with the caller, including while the display is unavailable.
use crate::{
    frame::tier::{default_point_raster, default_transparency, CapabilityTier, RenderBudgets, RenderInfo},
    headless::{HeadlessError, OffscreenImage, Options, Renderer},
};
use fid_view_state::{draw::Scene, state::ViewState};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryState {
    Healthy,
    Recovering { attempt: u64 },
    SteppedDown { from: CapabilityTier, to: CapabilityTier },
    DisplayUnavailable,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecoveryCounters {
    pub attempts: u64,
    pub successes: u64,
    pub failures: u64,
    pub last_ms: u128,
}
pub struct Display {
    renderer: Option<Renderer>,
    tier: CapabilityTier,
    counters: RecoveryCounters,
    state: RecoveryState,
    recent: VecDeque<Instant>,
    software: bool,
    #[cfg(test)]
    fail_next: usize,
}
impl Display {
    pub fn new(software: bool) -> Result<Self, HeadlessError> {
        let renderer = Renderer::new(software)?;
        Ok(Self {
            tier: renderer.tier,
            renderer: Some(renderer),
            counters: RecoveryCounters::default(),
            state: RecoveryState::Healthy,
            recent: VecDeque::new(),
            software,
            #[cfg(test)]
            fail_next: 0,
        })
    }
    pub fn state(&self) -> RecoveryState {
        self.state
    }
    pub fn render_info(&self) -> (Option<RenderInfo>, RecoveryCounters) {
        (
            self.renderer.as_ref().map(|r| {
                let mut info = r.graph.render_info();
                info.tier = r.tier;
                info.point_raster = default_point_raster(r.tier);
                info.transparency = default_transparency(r.tier);
                let budget = RenderBudgets::for_tier(r.tier, r.graph.device().limits().max_buffer_size);
                info.frame_budget_ms = budget.frame_budget_ms;
                info.mem_budget_bytes = budget.mem_budget_bytes;
                info
            }),
            self.counters,
        )
    }
    pub fn tier(&self) -> CapabilityTier {
        self.tier
    }
    #[cfg(test)]
    fn inject_device_loss(&self) {
        if let Some(r) = &self.renderer {
            r.graph.inject_device_loss();
        }
    }
    fn recreate(&mut self) -> Result<Renderer, HeadlessError> {
        #[cfg(test)]
        if self.fail_next > 0 {
            self.fail_next -= 1;
            return Err(HeadlessError::NoAdapter);
        }
        let mut r = Renderer::new(self.software)?;
        // Lower capabilities sort later. A new adapter may be less
        // capable than the one which was lost. A more capable replacement
        // must still respect a previous failure-induced downgrade.
        r.tier = r.graph.capability_tier().max(self.tier);
        Ok(r)
    }
    fn failure(&mut self, now: Instant) {
        self.counters.failures = self.counters.failures.saturating_add(1);
        self.recent.retain(|t| now.saturating_duration_since(*t) <= Duration::from_secs(60));
        self.recent.push_back(now);
        if self.recent.len() < 3 {
            return;
        }
        self.recent.clear();
        let from = self.tier;
        self.tier = match from {
            CapabilityTier::T0 => CapabilityTier::T1,
            CapabilityTier::T1 => CapabilityTier::T2,
            CapabilityTier::T2 => {
                self.software = true;
                CapabilityTier::T3
            }
            CapabilityTier::T3 => {
                self.state = RecoveryState::DisplayUnavailable;
                return;
            }
        };
        self.state = RecoveryState::SteppedDown { from, to: self.tier };
    }

    /// A single fresh frame is the success condition, including all uploads from
    /// the retained CPU scene. Never retain old-device buffers across a retry.
    pub fn present(
        &mut self,
        scene: &Scene,
        view: &ViewState,
        size: [u32; 2],
        opts: Options,
    ) -> Result<OffscreenImage, HeadlessError> {
        if self.state == RecoveryState::DisplayUnavailable {
            return Err(HeadlessError::NoAdapter);
        }
        if let Some(renderer) = self.renderer.as_mut() {
            match renderer.render(scene, view, size, opts) {
                Err(HeadlessError::DeviceLost) => self.renderer = None,
                result => return result,
            }
        }
        let start = Instant::now();
        // At most one three-failure window per tier per call. If device
        // creation takes >60s, yield to the app and continue on the next call.
        for _ in 0..12 {
            self.counters.attempts = self.counters.attempts.saturating_add(1);
            self.state = RecoveryState::Recovering { attempt: self.counters.attempts };
            let attempt = self.recreate().and_then(|mut r| {
                let frame = r.render(scene, view, size, opts)?;
                Ok((r, frame))
            });
            self.counters.last_ms = start.elapsed().as_millis();
            match attempt {
                Ok((r, frame)) => {
                    self.tier = r.tier;
                    self.renderer = Some(r);
                    self.counters.successes = self.counters.successes.saturating_add(1);
                    self.state = RecoveryState::Healthy;
                    return Ok(frame);
                }
                Err(e) => {
                    self.failure(Instant::now());
                    if self.state == RecoveryState::DisplayUnavailable || start.elapsed() > Duration::from_secs(60) {
                        return Err(e);
                    }
                }
            }
        }
        Err(HeadlessError::NoAdapter)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use fid_types::Digest;
    use fid_uuid::Uuid;
    use fid_view::{
        named::{self, Context, Store},
        state::{LegendLayoutRef, References},
    };

    struct Doc;
    impl References for Doc {
        fn has_entity(&self, _: &Uuid) -> bool {
            true
        }
        fn has_colormap(&self, _: &Digest) -> bool {
            true
        }
        fn has_label_set(&self, _: &Uuid) -> bool {
            true
        }
        fn has_legend_layout(&self, _: &LegendLayoutRef) -> bool {
            true
        }
    }
    #[test]
    fn recover_and_keep_project_available() {
        let mut display = match Display::new(true) {
            Ok(d) => d,
            Err(HeadlessError::NoAdapter) if !cfg!(windows) => {
                eprintln!("software adapter unavailable");
                return;
            }
            Err(e) => panic!("{e:?}"),
        };
        let (scene, view) = fid_render_oracle::fixtures::fixture("bench-small").unwrap();
        let mut project = Store::default();
        project.viewports.insert("main".into(), view.clone());
        let mut n = 0x01900000000070008000000000000000u128;
        let mut alloc = || {
            n += 1;
            Ok(Uuid::from_u128(n))
        };
        let mut ctx = Context { store: &mut project, refs: &Doc, allocate: &mut alloc };
        let save = |ctx: &mut Context<'_>| {
            named::save_view(ctx, named::Save { viewport: "main".into(), name: "recovery".into() }).unwrap()
        };
        save(&mut ctx);
        let initial = ctx.store.journal().to_vec();
        let input = scene.digest();
        let draw = |d: &mut Display| d.present(&scene, &view, [160, 120], Options::default());
        let before = draw(&mut display).unwrap();
        display.inject_device_loss();
        let start = Instant::now();
        assert_eq!(draw(&mut display).unwrap().rgba, before.rgba);
        eprintln!("software loss to frame {:?}", start.elapsed());
        assert_eq!(ctx.store.journal(), initial);
        assert_eq!(scene.digest(), input);
        assert_eq!(scene.meshes.len(), 1);
        let tier = display.tier();
        let successes = display.counters.successes;
        display.fail_next = 3;
        display.inject_device_loss();
        let after = draw(&mut display).unwrap();
        assert_ne!(after.manifest.tier, tier);
        let info = display.render_info().0.unwrap();
        assert_eq!(info.tier, after.manifest.tier);
        assert_eq!(info.point_raster, default_point_raster(info.tier));
        assert_eq!(info.transparency, default_transparency(info.tier));
        assert!(info.tier >= display.renderer.as_ref().unwrap().graph.capability_tier());
        assert_eq!(display.counters.failures, 3);
        assert_eq!(display.counters.successes - successes, 1);
        display.fail_next = 99;
        display.inject_device_loss();
        assert!(draw(&mut display).is_err());
        assert_eq!(display.state(), RecoveryState::DisplayUnavailable);
        save(&mut ctx);
        assert_eq!(ctx.store.journal().len(), 2);
    }
}
