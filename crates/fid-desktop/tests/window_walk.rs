//! `VIZ.SHELL.DOCK.WINDOW` AC-22: a person's whole way in the real window on a virtual display, with mouse and
//! keyboard only: a new project, a target and a scan from files, the fit, the comparison with its colours and its
//! key, the highest place, saving, closing and opening again. The test sees nothing but the screen and, at the
//! end, the project on the disk. A picture of each step is kept in `target/tmp/walk`.
//! It fails where `Xvfb` is missing: a test that did not run is not a pass.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::{block, stepped, still, Project};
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
const DOWN: u32 = 0xff54;
const TAB: u32 = 0xff09;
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
    /// Lets the pointer rest somewhere.
    fn point(&self, x: i16, y: i16) {
        self.event(xproto::MOTION_NOTIFY_EVENT, 0, [x, y]);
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
    // One that is selected, as after its import, is yellow.
    let blue = |p: &[u8; 3]| p[2] > 180 && p[2] > p[0].saturating_add(40);
    let yellow = |p: &[u8; 3]| p[0] > 180 && p[1] > 140 && p[2] < 100;
    part(s, VIEW).iter().filter(|p| blue(p) || yellow(p)).count() > 20_000
}
fn shows_colours(s: &[[u8; 3]]) -> bool {
    count(s, GROUND) > 20_000 && count(s, HIGHEST) > 150
}
/// The sample of the highest band in the key, at the left of the view: a full square of its colour.
fn shows_key(s: &[[u8; 3]]) -> bool {
    let left = [VIEW[0], VIEW[1], 40, VIEW[3]];
    part(s, left).iter().filter(|p| p.iter().zip(HIGHEST).all(|(a, b)| a.abs_diff(b) <= 3)).count() > 80
}

/// A folder with files, a screen, and a person before it.
struct Stage {
    folder: Project,
    display: String,
    person: Person,
    _server: Running,
}
impl Stage {
    /// `name` is unlike that of the other tests, which run at the same time; so is the number of the screen.
    fn new(name: &str, screen: u32) -> Self {
        assert!(Command::new("Xvfb").arg("-help").output().is_ok(), "AC-22 needs a virtual display: install Xvfb");
        let pictures = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&pictures);
        std::fs::create_dir_all(&pictures).unwrap();
        // A folder that is approved for imports and for projects, with the files and nothing else.
        let folder = Project::empty(name);
        let display = format!(":{}", screen + std::process::id() % 4000);
        let mut server = Command::new("Xvfb");
        server.args([&display, "-noreset", "-screen", "0", &format!("{}x{}x24", SIZE[0], SIZE[1])]);
        let _server = Running(server.stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
        let person = Person::at(&display, &pictures);
        Self { folder, display, person, _server }
    }
    fn open(&self) -> Running {
        let host = Path::new(env!("CARGO_BIN_EXE_fid-desktop")).with_file_name("examples").join("demo");
        assert!(host.exists(), "build the example first: cargo build -p fid-desktop --example demo");
        let mut app = Command::new(&host);
        app.arg("--start").arg(&self.folder.0).args(["--size", &format!("{}x{}", SIZE[0], SIZE[1])]);
        app.env("DISPLAY", &self.display).env_remove("WAYLAND_DISPLAY").stderr(Stdio::inherit());
        Running(app.spawn().unwrap())
    }
}
/// The start screen: nearly all of it is light.
fn light(s: &[[u8; 3]]) -> bool {
    s.iter().filter(|p| p.iter().all(|c| *c > 240)).count() > 1_000_000
}
/// The bar with the steps of the work is there: the first button has a border.
fn has_bar(s: &[[u8; 3]]) -> bool {
    part(s, [84, 8, 72, 24]).iter().filter(|p| p[0] < 160).count() > 100
}

#[test]
fn ac22_from_an_empty_project_to_colours_and_back_again() {
    let mut stage = Stage::new("walk", 5300);
    block(&stage.folder.0.join("block.3mf"), None);
    block(&stage.folder.0.join("scan.3mf"), Some(0.2));
    let mut app = stage.open();
    let person = &mut stage.person;

    // A new project. The keys are in the field for its name.
    person.take_window();
    person.see("start", light);
    person.write("Block 7");
    person.see("name", light);
    person.press(RETURN);
    person.see("new project", has_bar);

    // The target and then the scan, each with the first step of the work, from the list of the files in the folder.
    for (row, what) in [(351, "target"), (389, "scan")] {
        person.click(114, 20);
        person.see(&format!("{what} file"), has_bar);
        person.click(545, row);
        person.see(&format!("{what} imported"), shows_body);
    }

    // The fit asks which of the two is the scan, with the list of the file names open. The other one is the target.
    person.click(499, 20);
    person.see("scan asked", has_bar);
    person.press(DOWN);
    person.press(DOWN);
    person.see("scan chosen", has_bar);
    person.press(RETURN);
    let before = person.see("fit ready", has_bar);
    person.press(RETURN);
    // The step of the bar changes to done, and the message lies over the tools of the view.
    let step = [531, 8, 106, 24];
    person.see("fitted", |s| part(s, step) != part(&before, step) && shows_body(s));

    // The comparison needs no entry any more, and has its colours and its key at once.
    person.click(690, 20);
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
    person.click(690, 102);
    let whole = person.see("whole part", |s| shows_colours(s) && shows_key(s));

    // Resting on the part is enough to read a value there.
    person.point(middle[0] as i16 + 40, middle[1] as i16 + 40);
    person.see("value under the pointer", |s| part(s, VIEW) != part(&whole, VIEW));
    person.point(700, 20);
    person.see("no value any more", |s| part(s, VIEW) == part(&whole, VIEW));

    // Whoever asks for it to be saved is told that it is.
    person.hold(Some(CONTROL), u32::from('s'));
    let saved = person.see("saved", |s| s != whole.as_slice());

    // The report: its title is there, then the form that saves it, and three keys are all it takes.
    person.click(894, 20);
    let title = person.see("report title", |s| has_bar(s) && s != saved.as_slice());
    person.press(RETURN);
    let form = person.see("report made", |s| has_bar(s) && part(s, VIEW) != part(&title, VIEW) && idle(s));
    person.press(RETURN);
    person.see("report saved", |s| idle(s) && shows_key(s) && part(s, VIEW) != part(&form, VIEW));
    let report = std::fs::read(stage.folder.0.join("Block-7.pdf")).unwrap();
    assert!(report.starts_with(b"%PDF"));
    person.close();
    ends(&mut app);

    // Opened again, from the list of the recent projects.
    let mut app = stage.open();
    let person = &mut stage.person;
    person.take_window();
    person.see("start again", light);
    person.click(500, 360);
    person.see("opened again", |s| shows_colours(s) && shows_key(s));
    person.click(690, 102);
    let again = person.see("whole part again", |s| shows_colours(s) && shows_key(s));
    let differ = part(&whole, VIEW).iter().zip(part(&again, VIEW)).filter(|(a, b)| **a != *b).count();
    assert!(differ * 200 < VIEW[2] * VIEW[3], "{differ} places of the view are not what they were");
    person.close();
    ends(&mut app);
    is_the_part(&stage.folder, &again);
    eprintln!("the pictures are in {}", stage.person.pictures.display());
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
    assert_eq!(labels, ["block", "scan", "Deviation from block", "Report: Block 7", "Fitted to block"]);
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

/// Nothing runs: what does is named beside the tools of the view, for so many seconds.
fn idle(s: &[[u8; 3]]) -> bool {
    part(s, [1245, 85, 100, 18]).iter().all(|p| p.iter().all(|c| *c > 200))
}

/// What the message after a fit that failed advises: the rough move, by the button in it, and then the fit again. The
/// parts are known, so there is nothing to choose.
fn follow_the_advice(person: &mut Person, button: Option<(i16, i16)>, red: impl Fn(&[[u8; 3]]) -> bool) {
    let before = person.look();
    // The button in the message, by the mouse or by the keys.
    match button {
        Some((x, y)) => person.click(x, y),
        None => {
            person.press(TAB);
            person.press(RETURN);
        }
    }
    person.see("roughly ready", has_bar);
    person.press(RETURN);
    // The step stays failed: a rough move is no fit.
    let rough =
        person.see("moved roughly", |s| idle(s) && red(s) && shows_body(s) && part(s, VIEW) != part(&before, VIEW));
    person.click(499, 20);
    person.see("fit again ready", has_bar);
    person.press(RETURN);
    person.see("fitted", |s| idle(s) && !red(s) && shows_body(s) && part(s, VIEW) != part(&rough, VIEW));
}

/// AC-29: a scan that lies the other way round and far off, and then a second scan of the same part. The person
/// follows what the window says after a fit that fails, and never opens the technical settings.
#[test]
fn ac29_a_turned_scan_and_a_second_one_end_in_the_right_place() {
    let mut stage = Stage::new("walk-two", 9400);
    stepped(&stage.folder.0.join("nominal.3mf"), 0., [0.; 3], 0.);
    stepped(&stage.folder.0.join("turned.3mf"), 180., [150., 60., 8.], 0.2);
    stepped(&stage.folder.0.join("second.3mf"), 0.5, [0.6, -0.4, 0.3], 0.35);
    let mut app = stage.open();
    let person = &mut stage.person;
    person.take_window();
    person.see("start", light);
    person.write("Steps");
    person.press(RETURN);
    person.see("new project", has_bar);
    // The files are listed by their names: nominal, second, turned.
    for (k, (file, line)) in [("nominal", 351), ("turned", 427), ("second", 389)].into_iter().enumerate() {
        person.click(114, 20);
        person.see(&format!("{file} listed"), has_bar);
        person.click(550, line);
        // The new part is in the list, with its button: the body on show can be the one before it.
        let row = [312, 120 + 32 * k, 48, 24];
        let is_listed = |s: &[[u8; 3]]| part(s, row).iter().filter(|p| p.iter().all(|c| *c < 120)).count() > 40;
        person.see(&format!("{file} imported"), |s| shows_body(s) && is_listed(s));
    }
    // The form asks for the scan and then for its target, with a list of the parts each time. The target is the
    // first row and the scan that is meant the `nth` after it.
    let choose = |person: &Person, nth: usize| {
        (0..=nth).for_each(|_| person.press(DOWN));
        person.press(RETURN);
        person.press(DOWN);
        person.press(RETURN);
    };
    // The fit alone may end nowhere, and then its step says so.
    person.click(499, 20);
    choose(person, 1);
    let ready = person.see("fit ready", has_bar);
    let step = [531, 8, 106, 24];
    let red = |s: &[[u8; 3]]| part(s, step).iter().filter(|p| p[0] > 120 && p[1] < 60 && p[2] < 90).count() > 40;
    person.press(RETURN);
    let seen =
        person.see("first fitted", |s| idle(s) && shows_body(s) && (red(s) || part(s, step) != part(&ready, step)));
    if red(&seen) {
        follow_the_advice(person, Some((640, 247)), red);
    }
    person.click(690, 20);
    person.see("comparison ready", has_bar);
    person.press(RETURN);
    person.see("first compared", |s| shows_colours(s) && shows_key(s));

    // The second scan, which was imported last: its fit and its comparison need no entry.
    person.click(499, 20);
    person.see("second fit ready", has_bar);
    person.press(RETURN);
    let alone = |s: &[[u8; 3]]| !red(s) && !shows_colours(s) && shows_body(s);
    let seen = person.see("second fitted", |s| idle(s) && (alone(s) || red(s)));
    // Some parts do not settle from where they lie, and there the same advice holds.
    if red(&seen) {
        follow_the_advice(person, None, red);
        person.see("second fitted at last", alone);
    }
    person.click(690, 20);
    person.see("second comparison ready", has_bar);
    person.press(RETURN);
    person.see("second compared", |s| shows_colours(s) && shows_key(s));
    person.close();
    ends(&mut app);

    // On the disk each scan has its own fit and its own numbers: a bump of 0.2 mm, and one of 0.35 mm.
    let mut session = stage.folder.try_open("root:work/Steps", OpenMode::Read).unwrap();
    let mut keys = |name: &str| {
        let shown = still(&mut session, &mut View3d::cpu(), SIZE.map(u32::from));
        let ax = session.ax_tree(&shown.frame).unwrap();
        let line = |id: &str| ax.get_str(&format!("viz.viewport/{id}")).map(|n| n.name.clone());
        let number = |id: &str| line(id).and_then(|l| l.split([' ', ':']).nth(1)?.parse::<f64>().ok());
        let one = |k: &str| Some((line(k)?, number(&format!("{k}_highest"))?, number(&format!("{k}_lowest"))?));
        let all: Vec<_> = ["key", "key_2"].into_iter().filter_map(one).collect();
        let row = {
            let tree = session.tree();
            let row = tree.rows().find(|r| tree.label(&r.entity_id).as_deref() == Some(name)).cloned();
            row
        };
        if let Some(row) = row {
            session.activate(&format!("viz.tree/{}/visibility", row.entity_id));
        }
        all
    };
    let one = keys("turned");
    assert!(one.len() == 1 && one[0].0.starts_with("second: Deviation from nominal"), "{one:?}");
    assert!((0.32..=0.36).contains(&one[0].1) && one[0].2.abs() < 0.03, "{one:?}");
    let two = keys("");
    // They lie in one place, so the first is shown instead of the second (REQ-036).
    assert!(two.len() == 1 && two[0].0.starts_with("turned: Deviation from nominal"), "{two:?}");
    let first = &two[0];
    assert!((0.17..=0.21).contains(&first.1) && first.2.abs() < 0.03, "{two:?}");
    eprintln!("the pictures are in {}", stage.person.pictures.display());
}
