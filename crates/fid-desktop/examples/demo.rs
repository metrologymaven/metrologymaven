//! The desktop window over a temporary demo project: a nominal sheet, a scan of it, their
//! comparison and its colour map. `--headless FILE.png` writes one frame instead.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../tests/common/mod.rs"]
mod common;

use common::*;
use fid_desktop::view3d::View3d;
use fid_desktop::window::{run, Options};
use fid_render::frame::graph::WgpuSource;
use fid_shell::ThemeId;
use fid_store::OpenMode;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cpu = args.iter().any(|a| a == "--cpu");
    let size = args.iter().position(|a| a == "--size").and_then(|i| args.get(i + 1)?.split_once('x'));
    let size = size.map_or([1280, 800], |(w, h)| [w, h].map(|v| v.parse().expect("a size")));
    let project = Project::new("demo");
    let mut session = project.open(OpenMode::Write);
    let (_, field) = compared(&mut session);
    let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
    commit(&mut session, "view.set_colormap@1", &[("field", s(&field)), ("spec", spec)]);
    if let Some(theme) = args.iter().position(|a| a == "--theme").and_then(|i| args.get(i + 1)) {
        session.set_theme(ThemeId::parse_any(theme).expect("a theme"));
    }
    if let Some(path) = args.iter().position(|a| a == "--headless").and_then(|i| args.get(i + 1)) {
        let mut view = if cpu { View3d::cpu() } else { View3d::new(&WgpuSource::new()) };
        let frame = still(&mut session, &mut view, size);
        return fid_desktop::still::write_png(path.as_ref(), &frame).unwrap();
    }
    run(session, Options { size, scale: 1., cpu }).unwrap();
}
