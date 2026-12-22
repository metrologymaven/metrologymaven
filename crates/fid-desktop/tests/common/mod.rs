//! Projects made through the bus, and the application over them.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_bus::{policy::fs::Roots, port::SessionHost};
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{process_os_user, Composition, InProcessHost, ProjectRef, SystemUpgradeClock};
use fid_desktop::paint::Fonts;
use fid_desktop::still::{compose, write_png, Still};
use fid_desktop::view3d::View3d;
use fid_desktop::{DesktopError, Session};
use fid_store::{OpenMode, Store};
use fid_surface::Outcome;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A temporary folder with an empty project `p` in it, removed at the end.
pub struct Project(pub PathBuf);
impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
impl Project {
    pub fn new(name: &str) -> Self {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let base = std::env::temp_dir().join(format!("fid-desktop-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        drop(Store::create(&base.join("p")).unwrap());
        Self(base)
    }
    /// A project `p` that stays in `dir`, made when it is not there.
    pub fn at(dir: &Path) -> Self {
        if !dir.join("p").exists() {
            std::fs::create_dir_all(dir).unwrap();
            drop(Store::create(&dir.join("p")).unwrap());
        }
        Self(dir.to_path_buf())
    }
    pub fn host(&self) -> InProcessHost {
        self.host_with(None)
    }
    /// A session that may import from `dir`, as `root:part`.
    pub fn with_part(&self, dir: &str) -> Session {
        let mut host = self.host_with(Some(dir));
        host.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        Session::over(host).unwrap()
    }
    fn host_with(&self, part: Option<&str>) -> InProcessHost {
        self.host_roots(&part.map(|dir| ("part", "import", dir)).into_iter().collect::<Vec<_>>())
    }
    /// A host with more approved folders: name, kind and place.
    pub fn host_roots(&self, more: &[(&str, &str, &str)]) -> InProcessHost {
        let root = |id: &str, kind: &str, path: &str| obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(path))]);
        let mut roots = vec![root("work", "export", &self.0.to_string_lossy())];
        roots.extend(more.iter().map(|(id, kind, dir)| root(id, kind, dir)));
        let user = process_os_user().unwrap();
        let sessions = Arc::new(SessionHost::new(user, None, Box::new(SystemUpgradeClock)).unwrap());
        let roots = Roots::from_value(&V::Arr(roots)).unwrap();
        InProcessHost::with_host(sessions, PortKind::Cli, roots, Composition::workspace().unwrap()).unwrap()
    }
    pub fn try_open(&self, handle: &str, mode: OpenMode) -> Result<Session, DesktopError> {
        let mut host = self.host();
        host.open_project(ProjectRef::Handle(handle.into()), mode)
            .map_err(|e| DesktopError::Open { code: e.reason().into(), detail: e.to_string() })?;
        Session::over(host)
    }
    pub fn open(&self, mode: OpenMode) -> Session {
        self.try_open("root:work/p", mode).unwrap()
    }
    /// The number of entries in the project's journal.
    pub fn entries(&self) -> usize {
        let store = Store::open(&self.0.join("p"), OpenMode::Read).unwrap();
        fid_journal::list_store(&store, "record", &fid_journal::ListQuery::default()).unwrap().headers.len()
    }
}

pub fn s(t: &str) -> V {
    V::Str(t.into())
}
pub fn obj(pairs: &[(&str, V)]) -> V {
    V::Obj(pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect())
}
fn at<'a>(v: &'a V, key: &str) -> &'a V {
    let V::Obj(o) = v else { panic!("{v:?}") };
    &o[key]
}
/// Commits a command and gives the ID of the element it made.
pub fn commit(session: &mut Session, command: &str, params: &[(&str, V)]) -> String {
    let reply = session.submit(command, obj(params)).unwrap();
    assert_eq!(reply.outcome, Outcome::Committed, "{command}: {reply:?}");
    let result = reply.result.unwrap_or(V::Null);
    let V::Obj(o) = &result else { return String::new() };
    let made = match (o.get("outputs"), o.get("element")) {
        (Some(V::Arr(rows)), _) => at(&rows[0], "element"),
        (_, Some(id)) => id,
        _ if o.contains_key("alignment") => &o["alignment"],
        _ => return String::new(),
    };
    let V::Str(id) = made else { panic!("{result:?}") };
    id.clone()
}
pub fn points(session: &mut Session, name: &str, at: impl Iterator<Item = [f64; 3]>) -> String {
    let list = at.map(|[x, y, z]| format!("{x} {y} {z}")).collect::<Vec<_>>().join(";");
    commit(session, "geo.create_point_set@1", &[("name", s(name)), ("coordinates", s(&list)), ("unit", s("mm"))])
}
/// A sheet of `n` by `n` points, 1 mm apart.
pub fn sheet(n: i32, z: impl Fn(f64, f64) -> f64) -> impl Iterator<Item = [f64; 3]> {
    (0..n * n).map(move |i| {
        let (x, y) = (f64::from(i % n), f64::from(i / n));
        [x, y, z(x, y)]
    })
}

pub fn still(session: &mut Session, view: &mut View3d, size: [u32; 2]) -> Still {
    scaled(session, view, size, 1.)
}
pub fn scaled(session: &mut Session, view: &mut View3d, size: [u32; 2], scale: f32) -> Still {
    session.set_renderer(view, 0);
    let mut fonts = Fonts::bundled().unwrap();
    compose(session, view, &mut fonts, size, scale).unwrap();
    session.settle();
    session.set_renderer(view, 1000);
    compose(session, view, &mut fonts, size, scale).unwrap()
}
/// A view on the graphics adapter, or a line in the output of the test run that `what` was not
/// checked.
pub fn gpu(what: &str) -> Option<View3d> {
    let view = View3d::new(&fid_render::frame::graph::WgpuSource::new());
    if !view.is_cpu() {
        // A software Vulkan driver such as llvmpipe is no graphics card, so the name is said.
        let line = format!("checked through {}: {what}\n", view.adapter());
        std::io::Write::write_all(&mut std::io::stderr(), line.as_bytes()).unwrap();
        return Some(view);
    }
    fid_render_oracle::gate::unchecked(what).unwrap();
    None
}
/// Keeps an image when `FID_DESKTOP_SHOTS` names a folder.
pub fn keep(name: &str, still: &Still) {
    if let Some(dir) = std::env::var_os("FID_DESKTOP_SHOTS") {
        write_png(&Path::new(&dir).join(format!("{name}.png")), still).unwrap();
    }
}

/// A nominal sheet, the surface of a scan with a bump, and their comparison. Gives the surface
/// and the field.
pub fn compared(session: &mut Session) -> (String, String) {
    let nominal = points(session, "Nominal", sheet(24, |_, _| 0.));
    let bump = |x: f64, y: f64| {
        let r = (x - 12.).hypot(y - 9.);
        0.9 * (-r * r / 30.).exp() - 0.25
    };
    let scan = points(session, "Scan", sheet(24, bump));
    let [nominal, scan] = [nominal, scan].map(|cloud| {
        let normals = commit(session, "cloud.estimate_normals@1", &[("cloud", s(&cloud)), ("k", V::Num(8.))]);
        let toward = [("cloud", s(&normals)), ("mode", s("propagate")), ("axis", s("z"))];
        commit(session, "cloud.orient_normals@1", &toward)
    });
    let surface = commit(
        session,
        "mesh.polygonize_cloud@1",
        &[("cloud", s(&scan)), ("resolution", V::Num(0.001)), ("max_gap", V::Num(0.003))],
    );
    let field = commit(
        session,
        "compare.surface_actual@1",
        &[
            ("actual", s(&surface)),
            ("reference", s(&nominal)),
            ("method", s("normal")),
            ("max_distance", V::Num(0.002)),
        ],
    );
    (surface, field)
}
