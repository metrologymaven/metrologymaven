//! Static registration only. Render order is independent of declaration order.
use super::{
    build::Renderer,
    dl::Download,
    pages::{app::Apps, blog::Blog},
    status::{parity::Status, road::Roadmap},
};

pub fn all() -> Vec<Box<dyn Renderer>> {
    let mut renderers: Vec<Box<dyn Renderer>> =
        vec![Box::new(Apps), Box::new(Blog), Box::new(Download), Box::new(Status), Box::new(Roadmap)];
    renderers.sort_by_key(|r| r.name());
    renderers
}
