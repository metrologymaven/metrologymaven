//! The desktop window over a temporary demo project: a nominal sheet, a scan of it, their
//! comparison and its colour map. `--headless FILE.png` writes one frame instead.
//!
//! `--part DIR` shows a measured part instead: `DIR/scan.3mf` is imported, aligned to
//! `DIR/nominal.3mf` and compared with it. `--keep DIR` keeps the project in `DIR` and opens it
//! again the next time.
//!
//! For pictures: `--scale PERCENT`, `--select NAME` selects a row of the tree by its label, and
//! `--running` starts a command that takes a while. `--press ID` presses a widget, for example
//! `viz.viewport/key_highest`.
//!
//! `--start DIR` shows the start screen instead, with projects kept in `DIR`. A headless picture has the size in `--size`
//! times the scale.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../tests/common/mod.rs"]
mod common;

use common::*;
use fid_canon::CValue as V;
use fid_desktop::input::{Key, Mods};
use fid_desktop::view3d::View3d;
use fid_desktop::window::{run, Options};
use fid_desktop::{DesktopError, Session};
use fid_render::frame::graph::WgpuSource;
use fid_shell::ThemeId;
use fid_store::OpenMode;
use fid_types::CommandId;
use std::mem::ManuallyDrop;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cpu = args.iter().any(|a| a == "--cpu");
    let size = args.iter().position(|a| a == "--size").and_then(|i| args.get(i + 1)?.split_once('x'));
    let size = size.map_or([1280, 800], |(w, h)| [w, h].map(|v| v.parse().expect("a size")));
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    if let Some(dir) = value("--start") {
        let scale = value("--scale").map_or(1., |p| p.parse::<f32>().expect("a scale") / 100.);
        std::fs::create_dir_all(&dir).unwrap();
        let session = start(dir.into());
        return run(session, Options { size, scale, cpu, until_first: None, fit_screen: false }).unwrap();
    }
    let kept = value("--keep").map(PathBuf::from);
    let made = kept.as_ref().is_some_and(|dir| dir.join("p").exists());
    let project = match &kept {
        Some(dir) => ManuallyDrop::new(Project::at(dir)),
        None => ManuallyDrop::new(Project::new("demo")),
    };
    let _remove = kept.is_none().then(|| Project(project.0.clone()));
    let mut session = match value("--part") {
        Some(dir) => measured(&project, &dir, made),
        None => sheets(&project, made),
    };
    if let Some(theme) = args.iter().position(|a| a == "--theme").and_then(|i| args.get(i + 1)) {
        session.set_theme(ThemeId::parse_any(theme).expect("a theme"));
    }
    if let Some(label) = value("--select") {
        let id = {
            let tree = session.tree();
            let id = tree.shown().find(|id| tree.label(id).as_deref() == Some(&label)).map(str::to_string);
            id.expect("a row with this label")
        };
        session.activate(&format!("viz.tree/{id}"));
    }
    let press = value("--press");
    if let Some(widget) = press.filter(|_| value("--headless").is_none()) {
        session.activate(&widget);
    }
    if args.iter().any(|a| a == "--running") {
        start_long(&mut session);
    }
    let scale = value("--scale").map_or(1., |p| p.parse::<f32>().expect("a scale") / 100.);
    if let Some(path) = value("--headless") {
        let mut view = if cpu { View3d::cpu() } else { View3d::new(&WgpuSource::new()) };
        let size = size.map(|v| (v as f32 * scale).round() as u32);
        let mut frame = scaled(&mut session, &mut view, size, scale);
        if let Some(widget) = value("--press") {
            session.activate(&widget);
            frame = scaled(&mut session, &mut view, size, scale);
        }
        return fid_desktop::still::write_png(path.as_ref(), &frame).unwrap();
    }
    run(session, Options { size, scale, cpu, until_first: None, fit_screen: false }).unwrap();
}

/// Starts a command that a person can watch and cancel: nothing is committed when it is.
fn start_long(session: &mut Session) {
    let mesh = meshes(session).pop().expect("a mesh, as with --part");
    session.run_in_background(|| {});
    let command = CommandId::parse("mesh.smooth@1").unwrap();
    let params = [("mesh", s(&mesh)), ("max_displacement", V::Num(0.00001)), ("iterations", V::Num(9999.))];
    session.open_form(&command, &params.map(|(k, v)| (k.to_string(), v)).into());
    session.key(Key::Enter, Mods::default());
    std::thread::sleep(std::time::Duration::from_millis(3100));
    session.show_running();
}

fn start(dir: PathBuf) -> Session {
    let host = move || {
        let project = ManuallyDrop::new(Project(dir.clone()));
        let import = dir.to_string_lossy().into_owned();
        project.host_roots(&[("import", "import", &import)]).with_recent_projects(dir.join("user/recent.json")).unwrap()
    };
    let start = host.clone();
    let opener = move |handle: &str, write: bool| {
        let mut host = host().remembering();
        let mode = if write { OpenMode::Write } else { OpenMode::Read };
        let opened = host.open_project(fid_compose::ProjectRef::Handle(handle.into()), mode);
        let failed = |e: fid_compose::HostError| DesktopError::Open { code: e.code().into(), detail: e.to_string() };
        opened.map_err(failed)?;
        Ok(host)
    };
    let home = fid_desktop::start::Home {
        host: std::sync::Arc::new(move || Ok(start())),
        opener: std::sync::Arc::new(opener),
    };
    Session::start_at(home).unwrap()
}

fn sheets(project: &Project, made: bool) -> Session {
    let mut session = project.open(OpenMode::Write);
    if !made {
        let (_, field) = compared(&mut session);
        let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
        commit(&mut session, "view.set_colormap@1", &[("field", s(&field)), ("spec", spec)]);
    }
    session
}

/// The commands of an inspection of a part against its nominal shape.
fn measured(project: &Project, dir: &str, made: bool) -> Session {
    let mut session = project.with_part(dir);
    if made {
        return session;
    }
    let mesh = |file: &str, session: &mut Session| {
        let before: Vec<String> = meshes(session);
        commit(session, "import.mesh_3mf@1", &[("source", s(&format!("root:part/{file}.3mf")))]);
        meshes(session).into_iter().find(|id| !before.contains(id)).expect("the imported mesh")
    };
    let [nominal, scan] = ["nominal", "scan"].map(|file| mesh(file, &mut session));
    let fit = [("measured", s(&scan)), ("reference", s(&nominal)), ("metric", s("point_to_plane"))];
    let alignment = commit(&mut session, "align.run_bestfit@1", &fit);
    let field = commit(
        &mut session,
        "compare.surface_cad@1",
        &[
            ("actual", s(&scan)),
            ("nominal", s(&nominal)),
            ("alignment", s(&alignment)),
            ("method", s("shortest")),
            ("max_distance", V::Num(0.001)),
            ("max_angle", V::Num(std::f64::consts::FRAC_PI_4)),
        ],
    );
    let edges = ["-0.00015", "-0.0001", "-0.00005", "-0.00002", "0.00002", "0.00005", "0.0001", "0.00015"];
    let spec = obj(&[
        ("mode", s("stepped")),
        ("display_unit", s("mm")),
        ("out_of_range", s("clamp_hatch")),
        ("edges_m", V::Arr(edges.map(s).to_vec())),
        ("palette", obj(&[("id", s("pal.step.cvd")), ("version", V::Num(1.))])),
    ]);
    commit(&mut session, "view.set_colormap@1", &[("field", s(&field)), ("spec", spec)]);
    session
}

fn meshes(session: &Session) -> Vec<String> {
    let tree = session.tree();
    tree.shown().filter(|id| tree.row(id).is_some_and(|r| r.kind == "geo.mesh")).map(str::to_string).collect()
}
