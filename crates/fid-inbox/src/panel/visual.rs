//! The panel mounts only frames rendered from the exact two reviewed heads.
use super::*;
use crate::diff::visual::{
    review::{Error, Mode, Review},
    VisualDiffDescriptor,
};
use fid_render::headless::{Options, Renderer};
use fid_shell::panel::ViewportImage;

pub(super) struct Visual {
    open: Box<dyn FnMut(VisualDiffDescriptor) -> Result<Review, Error>>,
    review: Option<Review>,
    renderer: Renderer,
    opts: Options,
    size: [u32; 2],
}

impl Visual {
    fn matches(review: &Review, requested: &VisualDiffDescriptor) -> bool {
        let d = &review.descriptor;
        d.target_head == requested.target_head
            && d.source_head == requested.source_head
            && d.added == requested.added
            && d.changed == requested.changed
            && d.removed == requested.removed
    }
    fn review(&mut self, requested: &VisualDiffDescriptor) -> Result<&mut Review, Error> {
        if !self.review.as_ref().is_some_and(|r| Self::matches(r, requested)) {
            self.review = None;
            let review = (self.open)(requested.clone())?;
            if !Self::matches(&review, requested) {
                return Err(Error::Fold);
            }
            self.review = Some(review);
        }
        self.review.as_mut().ok_or(Error::Fold)
    }
    pub(super) fn render(&mut self, requested: &VisualDiffDescriptor) -> Result<(Mode, ViewportImage), Error> {
        self.review(requested)?;
        let review = self.review.as_ref().ok_or(Error::Fold)?;
        let frame = review.render(&mut self.renderer, self.size, self.opts)?;
        let image = ViewportImage::new(self.size, frame.rgba).ok_or(Error::Render)?;
        Ok((review.mode, image))
    }
}

impl InboxPanel {
    /// The document host supplies the replay engine and its scene projection
    /// through Review::open. No live document is passed to the panel.
    pub fn bind_visual(
        &mut self,
        renderer: Renderer,
        size: [u32; 2],
        opts: Options,
        open: impl FnMut(VisualDiffDescriptor) -> Result<Review, Error> + 'static,
    ) {
        self.visual = Some(Visual { open: Box::new(open), review: None, renderer, opts, size });
        if let Some(detail) = &mut self.detail {
            detail.image = None;
        }
    }
    /// The visual toolbar, camera motion and wipe keyboard/drag events all
    /// update the same in-memory review and invalidate its displayed image.
    pub fn update_visual(&mut self, update: impl FnOnce(&mut Review) -> Result<(), Error>) -> Result<(), Error> {
        let detail = self.detail.as_mut().ok_or(Error::View)?;
        let descriptor = &detail.layers.as_ref().ok_or(Error::Fold)?.visual;
        let visual = self.visual.as_mut().ok_or(Error::View)?;
        detail.image = None;
        update(visual.review(descriptor)?)
    }
}
pub(super) fn display(ui: &mut PanelUi, image: Option<&(Mode, ViewportImage)>) {
    let Some((mode, image)) = image else {
        ui.text("unavailable", plain("Visual comparison unavailable"), Style::StatusStale, Style::SurfaceBase);
        return;
    };
    for (choice, title) in [
        (Mode::Before, "Before"),
        (Mode::After, "After"),
        (Mode::Split, "Split"),
        (Mode::Wipe, "Wipe"),
        (Mode::Ghosts, "Ghosts"),
        (Mode::Delta, "Delta"),
    ] {
        ui.button(title, plain(title), None, if choice == *mode { "selected" } else { "enabled" });
    }
    ui.button("fly_to", plain("Fly to changes"), None, "enabled");
    ui.viewport_image("comparison", plain("Proposal comparison"), &format!("{mode:?}"), image.clone());
}
