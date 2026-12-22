//! `VIZ.SHELL.DOCK.WINDOW` AC-22: a person's whole way in the real window on a virtual display, with mouse and
//! keyboard only: a new project, a target and a scan from files, the fit, the comparison with its colours and its
//! key, the highest place, saving, closing and opening again. The test sees nothing but the screen and, at the
//! end, the project on the disk. A picture of each step is kept in `target/tmp/walk`.
//! It fails where `Xvfb` is missing: a test that did not run is not a pass.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::{block, still, Project};
use fid_desktop::view3d::View3d;
use fid_store::OpenMode;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, ImageFormat};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

const SIZE: [u16; 2] = [1440, 900];
/// Where the 3D view is, without its tools: x, y, width and height.
const VIEW: [usize; 4] = [385, 125, 1050, 475];

struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The hands and the eyes: a mouse, a keyboard and what is on the screen.
struct Person {
    x: RustConnection,
    root: u32,
    /// The keycode of a character, and whether it needs shift.
    keys: Vec<(u32, u8, bool)>,
    pictures: PathBuf,
    step: usize,
}

const RETURN: u32 = 0xff0d;
const TAB: u32 = 0xff09;
const DOWN: u32 = 0xff54;
const CONTROL: u32 = 0xffe3;
const SHIFT: u32 = 0xffe1;

impl Person {
    fn at(display: &str, pictures: &Path) -> Self {
        let start = Instant::now();
        let (x, screen) = loop {
            match x11rb::connect(Some(display)) {
                Ok(x) => break x,
                Err(e) => assert!(start.elapsed() < Duration::from_secs(20), "no screen: {e}"),
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let setup = x.setup();
        let (root, min, max) = (setup.roots[screen].root, setup.min_keycode, setup.max_keycode);
        let map = x.get_keyboard_mapping(min, max - min + 1).unwrap().reply().unwrap();
        let per = usize::from(map.keysyms_per_keycode);
        let keys = map
            .keysyms
            .chunks(per)
            .enumerate()
            .flat_map(|(i, syms)| {
                let code = min + i as u8;
                syms.iter().take(2).enumerate().map(move |(n, s)| (*s, code, n == 1)).collect::<Vec<_>>()
            })
            .filter(|(sym, _, _)| *sym != 0)
            .collect();
        Self { x, root, keys, pictures: pictures.into(), step: 0 }
    }

    fn event(&self, kind: u8, detail: u8, at: [i16; 2]) {
        self.x.xtest_fake_input(kind, detail, 0, self.root, at[0], at[1], 0).unwrap().check().unwrap();
        std::thread::sleep(Duration::from_millis(12));
    }
    fn click(&self, x: i16, y: i16) {
        self.event(xproto::MOTION_NOTIFY_EVENT, 0, [x, y]);
        self.event(xproto::BUTTON_PRESS_EVENT, 1, [0, 0]);
        self.event(xproto::BUTTON_RELEASE_EVENT, 1, [0, 0]);
        self.settle();
    }
    fn code(&self, sym: u32) -> (u8, bool) {
        let key = self.keys.iter().find(|(s, _, _)| *s == sym).unwrap_or_else(|| panic!("no key for {sym:#x}"));
        (key.1, key.2)
    }
    fn hold(&self, with: Option<u32>, sym: u32) {
        let (code, shift) = self.code(sym);
        let with = with.or(shift.then_some(SHIFT)).map(|w| self.code(w).0);
        with.iter().for_each(|w| self.event(xproto::KEY_PRESS_EVENT, *w, [0, 0]));
        self.event(xproto::KEY_PRESS_EVENT, code, [0, 0]);
        self.event(xproto::KEY_RELEASE_EVENT, code, [0, 0]);
        with.iter().for_each(|w| self.event(xproto::KEY_RELEASE_EVENT, *w, [0, 0]));
    }
    fn press(&self, sym: u32) {
        self.hold(None, sym);
        self.settle();
    }
    fn write(&self, text: &str) {
        text.chars().for_each(|c| self.hold(None, u32::from(c)));
        self.settle();
    }

    fn look(&self) -> Vec<[u8; 3]> {
        let [w, h] = SIZE;
        let image = self.x.get_image(ImageFormat::Z_PIXMAP, self.root, 0, 0, w, h, !0).unwrap().reply().unwrap();
        image.data.chunks_exact(4).map(|p| [p[2], p[1], p[0]]).collect()
    }
    /// Waits until the screen stands still.
    fn settle(&self) -> Vec<[u8; 3]> {
        let (start, mut before) = (Instant::now(), self.look());
        loop {
            std::thread::sleep(Duration::from_millis(250));
            let now = self.look();
            if now == before || start.elapsed() > Duration::from_secs(20) {
                return now;
            }
            before = now;
        }
    }
    /// Waits until the person sees what is expected, and keeps the picture.
    fn see(&mut self, what: &str, is_there: impl Fn(&[[u8; 3]]) -> bool) -> Vec<[u8; 3]> {
        self.step += 1;
        let file = self.pictures.join(format!("{:02}-{}.png", self.step, what.replace(' ', "-")));
        let start = Instant::now();
        loop {
            let now = self.settle();
            let done = is_there(&now);
            if done || start.elapsed() > Duration::from_secs(150) {
                let out = std::io::BufWriter::new(std::fs::File::create(&file).unwrap());
                let mut png = png::Encoder::new(out, SIZE[0].into(), SIZE[1].into());
                png.set_color(png::ColorType::Rgb);
                png.write_header().unwrap().write_image_data(&now.concat()).unwrap();
                assert!(done, "a person does not see: {what}. See {}", file.display());
                return now;
            }
        }
    }

    /// The windows that can be closed, with the message for that.
    fn windows(&self) -> Vec<(u32, u32, u32)> {
        let atom = |name: &str| self.x.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom;
        let (protocols, delete) = (atom("WM_PROTOCOLS"), atom("WM_DELETE_WINDOW"));
        let can_close = |window: &u32| {
            let all = self.x.get_property(false, *window, protocols, AtomEnum::ATOM, 0, 8).unwrap().reply();
            all.is_ok_and(|p| p.value32().is_some_and(|mut all| all.any(|a| a == delete)))
        };
        let all = self.x.query_tree(self.root).unwrap().reply().unwrap().children;
        all.into_iter().filter(can_close).map(|w| (w, protocols, delete)).collect()
    }
    /// Gives the window the keys, as a window manager does with a new one. There is none on this display.
    fn take_window(&self) {
        let start = Instant::now();
        loop {
            if let [(window, _, _)] = self.windows()[..] {
                let given = self.x.set_input_focus(xproto::InputFocus::PARENT, window, x11rb::CURRENT_TIME).unwrap();
                if given.check().is_ok() {
                    return;
                }
            }
            assert!(start.elapsed() < Duration::from_secs(60), "no window came");
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    /// Closes the window as its close button does.
    fn close(&self) {
        for (window, protocols, delete) in self.windows() {
            let event = xproto::ClientMessageEvent::new(32, window, protocols, [delete, 0, 0, 0, 0]);
            self.x.send_event(false, window, xproto::EventMask::NO_EVENT, event).unwrap().check().unwrap();
        }
    }
}

/// The part of the screen in a box.
fn part(screen: &[[u8; 3]], [x, y, w, h]: [usize; 4]) -> Vec<[u8; 3]> {
    let width = usize::from(SIZE[0]);
    (y..y + h).flat_map(|row| screen[row * width + x..row * width + x + w].to_vec()).collect()
}
/// How many places of the 3D view have about this colour.
fn count(screen: &[[u8; 3]], colour: [u8; 3]) -> usize {
    part(screen, VIEW).iter().filter(|p| p.iter().zip(colour).all(|(a, b)| a.abs_diff(b) <= 3)).count()
}
/// The colour of the highest band, that of the middle one, and the ground of a picture with colours.
const HIGHEST: [u8; 3] = [0x87, 0x3d, 0x02];
const GROUND: [u8; 3] = [0xc8; 3];

fn shows_body(s: &[[u8; 3]]) -> bool {
    let blue = |p: &&[u8; 3]| p[2] > 180 && p[2] > p[0].saturating_add(40);
    part(s, VIEW).iter().filter(blue).count() > 20_000
}
fn shows_colours(s: &[[u8; 3]]) -> bool {
    count(s, GROUND) > 20_000 && count(s, HIGHEST) > 150
}
/// The sample of the highest band in the key, at the left of the view: a full square of its colour.
fn shows_key(s: &[[u8; 3]]) -> bool {
    let left = [VIEW[0], VIEW[1], 40, VIEW[3]];
    part(s, left).iter().filter(|p| p.iter().zip(HIGHEST).all(|(a, b)| a.abs_diff(b) <= 3)).count() > 80
}

#[test]
fn ac22_from_an_empty_project_to_colours_and_back_again() {
    let host = Path::new(env!("CARGO_BIN_EXE_fid-desktop")).with_file_name("examples").join("demo");
    assert!(host.exists(), "build the example first: cargo build -p fid-desktop --example demo");
    assert!(Command::new("Xvfb").arg("-help").output().is_ok(), "AC-22 needs a virtual display: install Xvfb");
    let pictures = Path::new(env!("CARGO_TARGET_TMPDIR")).join("walk");
    let _ = std::fs::remove_dir_all(&pictures);
    std::fs::create_dir_all(&pictures).unwrap();
    // A folder that is approved for imports and for projects, with two files and nothing else.
    let folder = Project::empty("walk");
    block(&folder.0.join("block.3mf"), None);
    block(&folder.0.join("scan.3mf"), Some(0.2));
    let display = format!(":{}", 5300 + std::process::id() % 4000);
    let mut server = Command::new("Xvfb");
    server.args([&display, "-noreset", "-screen", "0", &format!("{}x{}x24", SIZE[0], SIZE[1])]);
    let _server = Running(server.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let mut person = Person::at(&display, &pictures);
    let open = || {
        let mut app = Command::new(&host);
        app.arg("--start").arg(&folder.0).args(["--size", &format!("{}x{}", SIZE[0], SIZE[1])]);
        app.env("DISPLAY", &display).env_remove("WAYLAND_DISPLAY").stderr(Stdio::inherit());
        Running(app.spawn().unwrap())
    };
    let mut app = open();

    // A new project. The keys are in the field for its name.
    let light = |s: &[[u8; 3]]| s.iter().filter(|p| p.iter().all(|c| *c > 240)).count() > 1_000_000;
    person.take_window();
    person.see("start", light);
    person.write("Block 7");
    person.see("name", light);
    person.press(RETURN);
    // The bar with the steps of the work is there: the first button has a border.
    let has_bar = |s: &[[u8; 3]]| part(s, [84, 8, 72, 24]).iter().filter(|p| p[0] < 160).count() > 100;
    person.see("new project", has_bar);

    // The target and then the scan, each with the first step of the work.
    for (file, what) in [("block", "target"), ("scan", "scan")] {
        person.click(114, 20);
        person.press(RETURN);
        person.write(&format!("root:import/{file}.3mf"));
        person.see(&format!("{what} file"), has_bar);
        person.press(RETURN);
        person.see(&format!("{what} imported"), shows_body);
    }

    // The fit: which of the two is the scan is chosen from a list of the file names.
    person.click(415, 20);
    person.press(u32::from(' '));
    person.press(DOWN);
    person.see("scan chosen", has_bar);
    person.press(RETURN);
    person.press(TAB);
    person.press(u32::from(' '));
    person.press(RETURN);
    let before = person.see("fit ready", has_bar);
    person.press(RETURN);
    // The step of the bar changes to done, and the message lies over the tools of the view.
    let step = [440, 8, 70, 24];
    person.see("fitted", |s| part(s, step) != part(&before, step) && shows_body(s));

    // The comparison needs no entry any more, and has its colours and its key at once.
    person.click(582, 20);
    person.see("comparison ready", has_bar);
    person.press(RETURN);
    let compared = person.see("colours and key", |s| shows_colours(s) && shows_key(s));

    // The highest place, by its button in the key: the view turns to it, and it has a ring.
    let (x, y) = highest_button(&compared);
    person.click(x, y);
    let middle = [VIEW[0] + VIEW[2] / 2 - 40, VIEW[1] + VIEW[3] / 2 - 40, 80, 80];
    let near = |s: &[[u8; 3]]| {
        part(s, middle).iter().filter(|p| p.iter().zip(HIGHEST).all(|(a, b)| a.abs_diff(b) <= 3)).count()
    };
    person.see("highest place", |s| near(s) > 1500 && part(s, middle).iter().filter(|p| **p == [0; 3]).count() > 40);
    // And back to the whole part.
    person.click(532, 102);
    let whole = person.see("whole part", |s| shows_colours(s) && shows_key(s));

    // Whoever asks for it to be saved is told that it is.
    person.hold(Some(CONTROL), u32::from('s'));
    person.see("saved", |s| s != whole.as_slice());
    person.close();
    ends(&mut app);

    // Opened again, from the list of the recent projects.
    let mut app = open();
    person.take_window();
    person.see("start again", light);
    person.click(500, 330);
    person.see("opened again", |s| shows_colours(s) && shows_key(s));
    person.click(532, 102);
    let again = person.see("whole part again", |s| shows_colours(s) && shows_key(s));
    let differ = part(&whole, VIEW).iter().zip(part(&again, VIEW)).filter(|(a, b)| **a != *b).count();
    assert!(differ * 200 < VIEW[2] * VIEW[3], "{differ} places of the view are not what they were");
    person.close();
    ends(&mut app);
    is_the_part(&folder, &again);
    eprintln!("the pictures are in {}", pictures.display());
}

/// The window has closed by itself, without a fault.
fn ends(app: &mut Running) {
    let start = Instant::now();
    loop {
        if let Some(status) = app.0.try_wait().unwrap() {
            return assert!(status.success(), "{status}");
        }
        assert!(start.elapsed() < Duration::from_secs(60), "the window does not close");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// What the person has seen is true of the part. Its shape is known from the files: a bump of 0.2 mm on the top of
/// the block, highest at (42, 26, 20). The project on the disk has it there, and the numbers in the key on the
/// screen are those of the project.
fn is_the_part(folder: &Project, screen: &[[u8; 3]]) {
    let mut session = folder.try_open("root:work/Block 7", OpenMode::Read).unwrap();
    // Two files, one fit and one comparison, and none of them twice.
    let labels: Vec<String> = {
        let tree = session.tree();
        tree.rows().map(|r| tree.label(&r.entity_id).unwrap()).collect()
    };
    assert_eq!(labels, ["block.3mf", "scan.3mf", "Deviation from block.3mf", "Fitted to block.3mf"]);
    let shown = still(&mut session, &mut View3d::cpu(), SIZE.map(u32::from));
    let ax = session.ax_tree(&shown.frame).unwrap();
    let number = |name: &str| -> f64 {
        let line = ax.get_str(&format!("viz.viewport/key_{name}")).unwrap().name.clone();
        line.split([' ', ':']).nth(1).unwrap().parse().unwrap_or_else(|_| panic!("{line}"))
    };
    // The bump pulls the fit up by a little less than its mean height over the top, 0.01 mm.
    let (highest, lowest) = (number("highest"), number("lowest"));
    assert!((0.185..=0.2).contains(&highest), "{highest}");
    assert!((-0.015..=0.).contains(&lowest), "{lowest}");
    // No point is without a value.
    assert_eq!(ax.get_str("viz.viewport/key_no_data").unwrap().name, "No value: 0 points");
    // The view turns to the highest place, which stands where the bump is on the target.
    session.activate("viz.viewport/key_highest");
    session.settle();
    let place = session.camera().live.target_m.map(|m| m * 1e3);
    let off = place.iter().zip([42., 26., 20.2]).map(|(a, b): (&f64, f64)| (a - b).powi(2)).sum::<f64>().sqrt();
    assert!(off < 0.1, "{place:?}");

    // The key on the screen is the key with these numbers.
    let key = shown.frame.bounds["viz.viewport/key"];
    let at = [key.x, key.y, key.w, key.h].map(|v| v as usize);
    let width = usize::from(SIZE[0]);
    let row = |y: usize| (at[0]..at[0] + at[2]).map(move |x| (y * width + x) * 4);
    let drawn: Vec<[u8; 3]> =
        (at[1]..at[1] + at[3]).flat_map(row).map(|i| [shown.rgba[i], shown.rgba[i + 1], shown.rgba[i + 2]]).collect();
    let other =
        part(screen, at).iter().zip(&drawn).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 4)).count();
    assert_eq!(other, 0, "the key on the screen says something else than the project");
}

/// The middle of the button for the highest place: the first of the two boxes below the bands of the key.
fn highest_button(s: &[[u8; 3]]) -> (i16, i16) {
    let width = usize::from(SIZE[0]);
    let x = VIEW[0] + 20;
    // A border is darker than what is around it, all along a line.
    let edge = |y: &usize| (x..x + 150).all(|x| s[y * width + x][0] < 170);
    let edges: Vec<usize> = (VIEW[1] + 100..VIEW[1] + VIEW[3]).filter(edge).collect();
    let [.., top, _, _, _] = edges[..] else { panic!("no buttons in the key: {edges:?}") };
    (x as i16 + 60, top as i16 + 12)
}
