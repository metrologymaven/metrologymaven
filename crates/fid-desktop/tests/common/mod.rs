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
    /// A temporary folder with nothing in it, removed at the end.
    pub fn empty(name: &str) -> Self {
        let project = Self::new(name);
        std::fs::remove_dir_all(project.0.join("p")).unwrap();
        project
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

/// Writes a block of 60 by 40 by 20 mm as a 3MF file, its surfaces divided into triangles of 2 mm. A scan of it
/// is turned by half a degree and lies 0.6 mm aside, and has a bump of `bump_mm` on its top.
pub fn block(file: &Path, bump_mm: Option<f64>) {
    let (sin, cos) = 0.5_f64.to_radians().sin_cos();
    shaped(file, |[x, y, mut z]| {
        let Some(bump) = bump_mm else { return [x, y, z] };
        if z == 20. {
            z += bump * (-((x - 42.).powi(2) + (y - 26.).powi(2)) / 30.).exp();
        }
        [cos * x - sin * y + 0.6, sin * x + cos * y - 0.4, z + 0.3]
    });
}
/// The block as a scan whose triangles face inwards. Mirrored about its middle it is the same block.
pub fn inverted(file: &Path, bump_mm: f64) {
    shaped(file, |[x, y, z]| {
        let bump = if z == 20. { bump_mm * (-((x - 42.).powi(2) + (y - 26.).powi(2)) / 30.).exp() } else { 0. };
        [60.4 - x, y - 0.3, z + bump + 0.2]
    });
}
/// The same block with steps on its top, so that it fits on itself in one way only; and turned about z by
/// `degrees`, and moved, with a bump of `bump_mm` on its lowest step, or a dent.
pub fn stepped(file: &Path, degrees: f64, shift: [f64; 3], bump_mm: f64) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    shaped(file, |[x, y, z]| {
        let bump = if z == 20. { bump_mm * (-((x - 28.).powi(2) + (y - 14.).powi(2)) / 30.).exp() } else { 0. };
        let high = if x > 40. {
            30.
        } else if y > 26. && x < 20. {
            25.
        } else {
            20.
        };
        [cos * x - sin * y + shift[0], sin * x + cos * y + shift[1], z * high / 20. + bump + shift[2]]
    });
}
/// A block of 60 by 40 by 20 mm in triangles of 2 mm, every corner of them put where `place` has it.
fn shaped(file: &Path, place: impl Fn([f64; 3]) -> [f64; 3]) {
    partial(file, |_, _, _| true, place)
}
/// The same with only those triangles for which `keep` is true: the axis they face, whether up it, their middle.
pub fn partial(file: &Path, keep: impl Fn(usize, bool, [f64; 3]) -> bool, place: impl Fn([f64; 3]) -> [f64; 3]) {
    written(file, "millimeter", keep, place);
}
/// The block with its numbers in another unit, by the name that the format has for it.
pub fn in_unit(file: &Path, unit: &str) {
    written(file, unit, |_, _, _| true, |p| p);
}
const HEAD_MM: &str = r#"<?xml version="1.0"?><model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"><resources><object id="1" type="model"><mesh><vertices>"#;

/// The block in the few triangles that a CAD program gives it: two for each side.
pub fn coarse(file: &Path) {
    let mut model = String::from(HEAD_MM);
    for i in 0..8 {
        let [x, y, z] = [(i & 1) * 60, (i >> 1 & 1) * 40, (i >> 2) * 20];
        model += &format!(r#"<vertex x="{x}" y="{y}" z="{z}"/>"#);
    }
    model += "</vertices><triangles>";
    let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    for [a, b, c, d] in sides {
        model += &format!(r#"<triangle v1="{a}" v2="{b}" v3="{c}"/><triangle v1="{a}" v2="{c}" v3="{d}"/>"#);
    }
    pack(file, model);
}
fn written(
    file: &Path,
    unit: &str,
    keep: impl Fn(usize, bool, [f64; 3]) -> bool,
    place: impl Fn([f64; 3]) -> [f64; 3],
) {
    let size = [60, 40, 20];
    let (mut points, mut index, mut faces) = (Vec::new(), std::collections::BTreeMap::new(), Vec::new());
    let mut at = |p: [i32; 3]| {
        *index.entry(p).or_insert_with(|| {
            points.push(p);
            points.len() - 1
        })
    };
    for k in 0..3 {
        let (u, v) = ((k + 1) % 3, (k + 2) % 3);
        for (side, i, j) in [0, size[k]]
            .into_iter()
            .flat_map(|s| (0..size[u] / 2).flat_map(move |i| (0..size[v] / 2).map(move |j| (s, 2 * i, 2 * j))))
        {
            let mut c = [0.; 3];
            (c[k], c[u], c[v]) = (f64::from(side), f64::from(i + 1), f64::from(j + 1));
            if !keep(k, side > 0, c) {
                continue;
            }
            let mut corner = |a: i32, b: i32| {
                let mut p = [0; 3];
                (p[k], p[u], p[v]) = (side, i + a, j + b);
                at(p)
            };
            let [a, b, c, d] = [corner(0, 0), corner(2, 0), corner(2, 2), corner(0, 2)];
            // Counterclockwise from outside.
            let two = if side > 0 { [[a, b, c], [a, c, d]] } else { [[a, c, b], [a, d, c]] };
            faces.extend(two);
        }
    }
    let mut model = HEAD_MM.replace("millimeter", unit);
    for [x, y, z] in points.iter().map(|p| place(p.map(f64::from))) {
        model += &format!(r#"<vertex x="{x:.6}" y="{y:.6}" z="{z:.6}"/>"#);
    }
    model += "</vertices><triangles>";
    for [a, b, c] in faces {
        model += &format!(r#"<triangle v1="{a}" v2="{b}" v3="{c}"/>"#);
    }
    pack(file, model);
}
fn pack(file: &Path, mut model: String) {
    model += r#"</triangles></mesh></object></resources><build><item objectid="1"/></build></model>"#;
    let opc = "http://schemas.openxmlformats.org/package/2006";
    let types = format!(
        r#"<?xml version="1.0"?><Types xmlns="{opc}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>"#
    );
    let rels = format!(
        r#"<?xml version="1.0"?><Relationships xmlns="{opc}/relationships"><Relationship Target="/3D/3dmodel.model" Id="r0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#
    );
    std::fs::write(
        file,
        stored(&[("[Content_Types].xml", &types), ("_rels/.rels", &rels), ("3D/3dmodel.model", &model)]),
    )
    .unwrap();
}

/// A ZIP archive without compression.
fn stored(parts: &[(&str, &str)]) -> Vec<u8> {
    let crc = |bytes: &[u8]| {
        !bytes.iter().fold(!0_u32, |crc, b| {
            (0..8).fold(crc ^ u32::from(*b), |c, _| if c & 1 == 1 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 })
        })
    };
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for (name, text) in parts {
        let (at, size) = (out.len() as u32, text.len() as u32);
        let mut common = Vec::new();
        for short in [20_u16, 0, 0, 0, 33] {
            common.extend(short.to_le_bytes());
        }
        for long in [crc(text.as_bytes()), size, size] {
            common.extend(long.to_le_bytes());
        }
        for short in [name.len() as u16, 0] {
            common.extend(short.to_le_bytes());
        }
        out.extend(0x0403_4b50_u32.to_le_bytes());
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(text.as_bytes());
        central.extend(0x0201_4b50_u32.to_le_bytes());
        central.extend(20_u16.to_le_bytes());
        central.extend(&common);
        central.extend([0; 10]);
        central.extend(at.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let (at, size, count) = (out.len() as u32, central.len() as u32, parts.len() as u16);
    out.extend(&central);
    out.extend(0x0605_4b50_u32.to_le_bytes());
    out.extend([0; 4]);
    out.extend([count.to_le_bytes(), count.to_le_bytes()].concat());
    out.extend([size.to_le_bytes(), at.to_le_bytes()].concat());
    out.extend([0; 2]);
    out
}

/// Presses a widget as a person does: the pointer goes to its middle, and the button goes down and up there. What is
/// painted over it takes the press.
pub fn click(session: &mut Session, view: &mut View3d, size: [u32; 2], widget: &str) {
    use fid_desktop::pointer::{Button, Pointer};
    let frame = still(session, view, size).frame;
    let at = *frame.bounds.get(widget).unwrap_or_else(|| panic!("{widget} is not on the screen"));
    let at = [at.x + at.w / 2., at.y + at.h / 2.].map(f64::from);
    let mut pointer = Pointer::default();
    pointer.moved(at, Default::default(), session, &frame);
    pointer.pressed(Button::Left, session, &frame);
    pointer.released(Button::Left, Default::default(), session, view, &frame).unwrap();
}
