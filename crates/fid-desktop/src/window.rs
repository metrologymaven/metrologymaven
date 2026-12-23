//! The OS window and its event loop (REQ-VIZ.SHELL.DOCK.WINDOW-002, -004 .. -006, -008).
use crate::input::{Key, Mods};
use crate::paint::{Fonts, Frame};
use crate::pointer::{Button, Pointer, Redraw, REST_MS};
use crate::present::{CpuPresenter, GpuPresenter};
use crate::session::{pixels, Session};
use crate::still;
use crate::view3d::View3d;
use crate::DesktopError;
use accesskit_winit::{Adapter, Event as AxEvent, WindowEvent as AxWindowEvent};
use fid_render::frame::graph::WgpuSource;
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, Modifiers, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key as WinitKey, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};

/// How the window starts.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Size in logical pixels.
    pub size: [u32; 2],
    /// The user's scale on top of that of the display.
    pub scale: f32,
    /// Draw the 3D view on the CPU.
    pub cpu: bool,
    /// End when the first picture was given to the window system, and say how long that took since
    /// this moment.
    pub until_first: Option<Instant>,
    /// Whether the window may open smaller than `size` on a small screen. A size that was asked for is
    /// kept.
    pub fit_screen: bool,
}

/// What other parts tell the event loop.
#[derive(Debug)]
enum Wake {
    Ax(AxEvent),
    /// A command or a view has answered.
    Answered,
}
impl From<AxEvent> for Wake {
    fn from(e: AxEvent) -> Self {
        Self::Ax(e)
    }
}

/// The time between two looks at a command that runs.
const LOOK: Duration = Duration::from_millis(200);
/// The time between two looks at a project that nothing runs in.
const IDLE: Duration = Duration::from_secs(2);
/// The time between two frames of a moving camera.
const TICK: Duration = Duration::from_millis(16);

/// Frames in a row that may fail before the application gives up.
const MAX_FAULTS: u32 = 5;

/// Tries in a row to give a picture to a window system that is busy.
const MAX_MISSED: u32 = 20;

enum Output {
    Gpu(Box<GpuPresenter>),
    Cpu(Box<CpuPresenter>),
    /// Between two outputs.
    None,
}

struct Shown {
    window: Arc<Window>,
    output: Output,
    adapter: Adapter,
}

struct App {
    session: Session,
    options: Options,
    source: WgpuSource,
    view: View3d,
    fonts: Fonts,
    shown: Option<Shown>,
    frame: Option<Frame>,
    /// A picture was given to the window system.
    presented: bool,
    /// Pictures in a row that it did not take.
    missed: u32,
    /// Counts the paintings, so that the panels are sent to the GPU once each.
    painted: u64,
    /// The panels must be painted again.
    dirty: bool,
    /// The last frame showed the panels over an older picture of the view, so that a press is answered
    /// at once. The next one waits for the picture.
    follows: bool,
    mods: Mods,
    pointer: Pointer,
    /// When the pointer moved last, until what is under it was read.
    moved_at: Option<Instant>,
    /// The realistic look comes when the part stands still.
    look_waits: bool,
    ticked: Instant,
    started: Instant,
    proxy: EventLoopProxy<Wake>,
    failed: Option<DesktopError>,
    /// Frames in a row that could not be shown.
    faults: u32,
}

/// Opens the window and runs until it is closed.
pub fn run(session: Session, options: Options) -> Result<(), DesktopError> {
    let fault = |e: &dyn std::fmt::Display| DesktopError::Window(e.to_string());
    let screen = crate::system::ready()?;
    let mut builder = EventLoop::<Wake>::with_user_event();
    #[cfg(target_os = "linux")]
    if screen == crate::system::Screen::X11 {
        // By itself it takes Wayland when a setting names one, also one that has ended.
        winit::platform::x11::EventLoopBuilderExtX11::with_x11(&mut builder);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = screen;
    let events = builder.build();
    // The library puts places of its own source before the cause.
    let cause = |e: &dyn std::fmt::Display| e.to_string().rsplit(": ").next().unwrap_or_default().to_string();
    let events = events.map_err(|e| crate::system::no_screen(&cause(&e)))?;
    let source = WgpuSource::new();
    let view = if options.cpu { View3d::cpu() } else { View3d::new(&source) };
    let now = Instant::now();
    let mut session = session;
    let proxy = events.create_proxy();
    // The window may be gone when the last reply comes.
    session.run_in_background(move || drop(proxy.send_event(Wake::Answered)));
    let mut app = App {
        session,
        options,
        source,
        view,
        fonts: Fonts::bundled()?,
        shown: None,
        frame: None,
        presented: false,
        missed: 0,
        painted: 0,
        dirty: true,
        follows: false,
        mods: Mods::default(),
        pointer: Pointer::default(),
        moved_at: None,
        look_waits: false,
        ticked: now,
        started: now,
        proxy: events.create_proxy(),
        failed: None,
        faults: 0,
    };
    events.run_app(&mut app).map_err(|e| fault(&e))?;
    app.failed.map_or(Ok(()), Err)
}

/// The size of the window when it opens and, on a screen that is too small for it, its corner. The system
/// does not say what its own bars take, so some room is left for them and for the frame of the window.
fn first_place(wanted: [u32; 2], screen: Option<([f64; 2], [f64; 2])>) -> ([f64; 2], Option<[f64; 2]>) {
    const BARS: [f64; 2] = [24., 110.];
    let wanted = wanted.map(f64::from);
    // Some systems do not know their screen and give it no size.
    let Some((screen, at)) = screen.filter(|(s, _)| s[0] >= 480. && s[1] >= 320.) else { return (wanted, None) };
    let room = [0, 1].map(|k: usize| screen[k] - BARS[k]);
    if wanted[0] <= room[0] && wanted[1] <= room[1] {
        return (wanted, None);
    }
    let size = [0, 1].map(|k: usize| wanted[k].min(room[k]).max([480., 320.][k]));
    (size, Some([at[0] + (screen[0] - size[0]) / 2., at[1] + 10.]))
}

impl App {
    fn open(&mut self, events: &ActiveEventLoop) -> Result<Shown, DesktopError> {
        let screen = events.primary_monitor().or_else(|| events.available_monitors().next());
        let screen = screen.map(|m| {
            let (size, at) =
                (m.size().to_logical::<f64>(m.scale_factor()), m.position().to_logical::<f64>(m.scale_factor()));
            ([size.width, size.height], [at.x, at.y])
        });
        let (size, corner) = first_place(self.options.size, screen.filter(|_| self.options.fit_screen));
        let [w, h] = size;
        let look = Window::default_attributes()
            .with_title(self.session.title())
            .with_visible(false)
            .with_inner_size(LogicalSize::new(w, h))
            .with_min_inner_size(LogicalSize::new(480, 320));
        let look = match corner {
            Some([x, y]) => look.with_position(winit::dpi::LogicalPosition::new(x, y)),
            None => look,
        };
        let window = events.create_window(look).map_err(|e| DesktopError::Window(e.to_string()))?;
        // The adapter must exist before the window is first shown.
        let adapter = Adapter::with_event_loop_proxy(events, &window, self.proxy.clone());
        let window = Arc::new(window);
        let output = match GpuPresenter::new(&self.source, &self.view, Arc::clone(&window))? {
            Some(gpu) => Output::Gpu(Box::new(gpu)),
            None => {
                self.view = View3d::cpu();
                Output::Cpu(Box::new(CpuPresenter::new(Arc::clone(&window))?))
            }
        };
        window.set_visible(true);
        self.session.set_chooser(crate::chooser::of_system(&window));
        Ok(Shown { window, output, adapter })
    }

    fn scale(&self) -> f32 {
        self.shown.as_ref().map_or(1., |s| s.window.scale_factor() as f32) * self.options.scale
    }

    /// Puts the project that was chosen on the start screen into this window.
    fn take_chosen(&mut self) {
        if let Some(next) = self.session.next_session() {
            self.session = next;
            (self.frame, self.pointer) = (None, Pointer::default());
            if let Some(shown) = &self.shown {
                shown.window.set_title(&self.session.title());
            }
            self.touch();
        } else if self.session.start_news() {
            // The press that asked for it was painted before this.
            self.touch();
        }
    }

    fn redraw(&mut self) -> Result<(), DesktopError> {
        let Some(shown) = &self.shown else { return Ok(()) };
        let size = shown.window.inner_size();
        let size = [size.width, size.height];
        if size.contains(&0) {
            return Ok(());
        }
        let now = Instant::now();
        self.session.step(now.duration_since(self.ticked).as_secs_f64() * 1e3);
        self.ticked = now;
        let millis = u64::try_from(now.duration_since(self.started).as_millis()).unwrap_or(u64::MAX);
        self.dirty |= self.session.set_renderer(&self.view, millis);
        let (scale, passes) = (self.scale(), self.view.metrics().passes);
        let waits = self.session.choose_look(&mut self.view);
        // The key speaks of the picture that is drawn, so both change together.
        let other_look = std::mem::replace(&mut self.look_waits, waits) != waits;
        self.dirty |= other_look;
        let mut drawing = now;
        let soon = self.dirty && !self.follows && !other_look;
        self.follows = false;
        let Some(shown) = &mut self.shown else { return Ok(()) };
        match &mut shown.output {
            Output::Gpu(gpu) => {
                let frame = match self.frame.take() {
                    Some(f) if !self.dirty && [f.canvas.width(), f.canvas.height()] == size => f,
                    _ => {
                        self.painted += 1;
                        self.session.paint(&mut self.fonts, size, scale)?
                    }
                };
                gpu.resize(&self.view, size);
                let clear = self.session.backdrop()?;
                let slot = frame.viewports.first().map(|v| v.rect);
                drawing = Instant::now();
                if let Some(rect) = slot {
                    let state = self.session.view_state(pixels(rect));
                    self.follows = soon && self.view.can_follow(&self.session, &state, pixels(rect), clear);
                    let drawn = if self.follows {
                        Ok(())
                    } else {
                        let drawn = self.view.texture(self.session.scene(), &state, pixels(rect), clear).map(|_| ());
                        if drawn.is_ok() {
                            self.view.shows(self.session.content());
                        }
                        drawn
                    };
                    match drawn {
                        Ok(()) => self.dirty |= self.session.view_failed(None),
                        Err(DesktopError::Scene(why)) => self.dirty |= self.session.view_failed(Some(why)),
                        // The device failed, not the scene: go on without it.
                        Err(e) => return self.leave_gpu(&e),
                    }
                }
                if let Some(graph) = self.view.graph() {
                    let targets = self.view.targets().zip(slot);
                    // A ring over an older picture would mark another place of the part.
                    let in_place = |s: &crate::paint::Rect| self.view.is_seen_by(&self.session.view_state(pixels(*s)));
                    let over = slot.filter(in_place).map(|s| self.session.over_view(s, scale)).unwrap_or_default();
                    match gpu.show((graph.device(), graph.queue()), &frame, self.painted, targets, over) {
                        Ok(true) => (self.presented, self.missed) = (true, 0),
                        // The window system was busy: the picture comes with the next try. A window that is
                        // covered stays so for long, and gets it with the next event.
                        Ok(false) => {
                            self.missed += 1;
                            if self.missed < MAX_MISSED {
                                shown.window.request_redraw();
                            } else if self.options.until_first.is_some() {
                                return Err(DesktopError::Window("the window system took no picture".into()));
                            }
                        }
                        Err(e) => return self.leave_gpu(&e),
                    }
                }
                self.frame = Some(frame);
            }
            Output::Cpu(cpu) => {
                let (session, view, fonts) = (&mut self.session, &mut self.view, &mut self.fonts);
                let (still, follows) = still::compose_with(session, view, fonts, size, scale, soon)?;
                self.follows = follows;
                cpu.show(&still)?;
                self.presented = true;
                self.frame = Some(still.frame);
            }
            Output::None => {}
        }
        self.session.presented();
        if std::mem::take(&mut self.dirty) {
            if let Some(frame) = &self.frame {
                // Without it the window can still be used, so a fault is shown and not fatal.
                match self.session.ax_tree(frame) {
                    Ok(tree) => shown.adapter.update_if_active(|| crate::a11y::tree_update(&tree)),
                    Err(e) => self.session.report(e.code(), &e.to_string()),
                }
            }
        }
        // The counts of a new 3D pass reach the status bar with the next frame.
        let drawn = self.view.metrics().passes != passes;
        if drawn && !self.view.is_cpu() {
            self.view.note(drawing.elapsed());
        }
        if drawn || self.view.is_refining() || self.follows || self.session.camera().anim.is_some() {
            shown.window.request_redraw();
        }
        Ok(())
    }

    /// Ends the application. The thread of the project can need a moment to end the step it is in,
    /// and a window that no longer answers must not stand there meanwhile.
    fn leave(&self, events: &ActiveEventLoop) {
        if let Some(shown) = &self.shown {
            shown.window.set_visible(false);
        }
        events.exit();
    }

    /// Goes on with the CPU after a fault of the graphics device or of its surface. What was typed
    /// and selected stays. Without a CPU surface nothing can be shown, and the window ends.
    fn leave_gpu(&mut self, why: &DesktopError) -> Result<(), DesktopError> {
        self.session.report(why.code(), &why.to_string());
        self.view = View3d::cpu();
        if let Some(shown) = &mut self.shown {
            // The surface of the GPU must be gone before the window gets another one.
            shown.output = Output::None;
            // Without a surface no later frame can be shown either, so this fault is the last.
            self.faults = MAX_FAULTS;
            shown.output = Output::Cpu(Box::new(CpuPresenter::new(Arc::clone(&shown.window))?));
            self.faults = 0;
        }
        self.touch();
        Ok(())
    }

    /// The panels changed: paint them again.
    fn touch(&mut self) {
        self.dirty = true;
        self.ask();
    }
    /// Only the 3D view changed.
    fn ask(&mut self) {
        if self.session.camera().anim.is_none() {
            self.ticked = Instant::now();
        }
        if let Some(shown) = &self.shown {
            shown.window.request_redraw();
        }
    }

    /// Draws again what an input changed.
    fn follow(&mut self, what: Redraw) {
        match what {
            Redraw::Nothing => {}
            Redraw::View => self.ask(),
            Redraw::All => self.touch(),
        }
    }

    fn moved(&mut self, to: [f64; 2]) {
        let Some(frame) = &self.frame else { return };
        let what = self.pointer.moved(to, self.mods, &mut self.session, frame);
        self.moved_at = Some(Instant::now());
        if let Some(shown) = &self.shown {
            let icon = if self.pointer.over_widget(frame) { CursorIcon::Pointer } else { CursorIcon::Default };
            shown.window.set_cursor(icon);
        }
        self.follow(what);
    }

    /// Reads what is under a pointer that stands still. Returns how long it has to stand still yet.
    fn rest(&mut self) -> Option<Duration> {
        let since = self.moved_at?;
        let left = Duration::from_millis(REST_MS).saturating_sub(since.elapsed());
        if !left.is_zero() {
            return Some(left);
        }
        // A picture that is not drawn yet is not what the person points at.
        if self.dirty || self.follows || self.session.camera().anim.is_some() {
            return Some(TICK);
        }
        self.moved_at = None;
        let frame = self.frame.as_ref()?;
        match self.pointer.rested(&mut self.session, &mut self.view, frame) {
            Ok(what) => self.follow(what),
            Err(e) => self.session.fail(e.code(), &e.to_string()),
        }
        None
    }

    fn button(&mut self, button: MouseButton, state: ElementState) -> Result<(), DesktopError> {
        let Some(frame) = &self.frame else { return Ok(()) };
        let button = if button == MouseButton::Left { Button::Left } else { Button::Other };
        if state == ElementState::Pressed {
            self.pointer.pressed(button, &self.session, frame);
            return Ok(());
        }
        let what = self.pointer.released(button, self.mods, &mut self.session, &mut self.view, frame)?;
        // What the press has said stands where the hint would.
        self.moved_at = None;
        self.follow(what);
        Ok(())
    }

    fn wheel(&mut self, delta: MouseScrollDelta) {
        let scale = self.scale();
        let lines = match delta {
            MouseScrollDelta::LineDelta(x, y) => [x, y],
            MouseScrollDelta::PixelDelta(p) => [p.x, p.y].map(|v| v as f32 / (24. * scale)),
        };
        let Some(frame) = &self.frame else { return };
        let what = self.pointer.wheel(lines, self.mods, scale, &mut self.session, frame);
        self.follow(what);
    }

    fn event(&mut self, events: &ActiveEventLoop, event: WindowEvent) -> Result<(), DesktopError> {
        match event {
            WindowEvent::CloseRequested => {
                // A command that still runs is asked to stop. Until it has, the window stays and says
                // so; closing it once more leaves without waiting for the message.
                if self.session.is_closing() || self.session.begin_close() {
                    self.leave(events);
                } else {
                    self.touch();
                }
            }
            WindowEvent::RedrawRequested => {
                // One frame that cannot be painted or shown is no reason to lose what was typed.
                let done = self.redraw();
                self.faults = if done.is_ok() { 0 } else { self.faults + 1 };
                if let Err(e) = done {
                    if self.faults >= MAX_FAULTS {
                        return Err(e);
                    }
                    self.session.report(e.code(), &e.to_string());
                    self.touch();
                } else if let Some(since) = self.options.until_first.filter(|_| self.presented) {
                    // The system can ask for one more picture before it ends.
                    self.options.until_first = None;
                    // Who starts it so may not read what it says.
                    let said = format!("first frame after {} ms", since.elapsed().as_millis());
                    let _ = std::io::Write::write_all(&mut std::io::stdout(), format!("{said}\n").as_bytes());
                    self.leave(events);
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.touch(),
            WindowEvent::CursorMoved { position, .. } => self.moved([position.x, position.y]),
            WindowEvent::CursorLeft { .. } => {
                self.moved_at = None;
                if self.session.end_rest() | self.session.set_hover(None) {
                    self.touch();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                // A fault of one action is shown and the application goes on.
                if let Err(e) = self.button(button, state) {
                    self.session.fail(e.code(), &e.to_string());
                    self.touch();
                }
            }
            WindowEvent::MouseWheel { delta, .. } => self.wheel(delta),
            WindowEvent::ModifiersChanged(m) => self.mods = modifiers(&m),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let mut changed = false;
                for key in keys(&event.logical_key) {
                    // A key that is held down moves and writes, but it presses nothing twice, and it
                    // undoes one step.
                    let presses = key == Key::Enter || (key == Key::Char(' ') && !self.session.is_typing());
                    if event.repeat && (presses || self.mods.command) {
                        continue;
                    }
                    changed |= self.session.key(key, self.mods);
                }
                changed |= self.session.read_aimed(&mut self.view)?;
                if changed {
                    self.touch();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn check(&mut self, events: &ActiveEventLoop, done: Result<(), DesktopError>) {
        if let Err(e) = done {
            self.failed = Some(e);
            events.exit();
        }
    }
}

fn modifiers(m: &Modifiers) -> Mods {
    let s = m.state();
    let command = if cfg!(target_os = "macos") { s.super_key() } else { s.control_key() };
    Mods { shift: s.shift_key(), command }
}

fn keys(key: &WinitKey) -> Vec<Key> {
    let named = match key {
        WinitKey::Character(text) => return text.chars().map(Key::Char).collect(),
        WinitKey::Named(named) => named,
        _ => return Vec::new(),
    };
    let key = match named {
        NamedKey::Space => Key::Char(' '),
        NamedKey::Enter => Key::Enter,
        NamedKey::Escape => Key::Escape,
        NamedKey::Backspace => Key::Backspace,
        NamedKey::Delete => Key::Delete,
        NamedKey::Tab => Key::Tab,
        NamedKey::ArrowUp => Key::Up,
        NamedKey::ArrowDown => Key::Down,
        NamedKey::ArrowLeft => Key::Left,
        NamedKey::ArrowRight => Key::Right,
        NamedKey::Home => Key::Home,
        NamedKey::End => Key::End,
        NamedKey::PageUp => Key::PageUp,
        NamedKey::PageDown => Key::PageDown,
        NamedKey::F2 => Key::F2,
        _ => return Vec::new(),
    };
    vec![key]
}

impl ApplicationHandler<Wake> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        events.set_control_flow(ControlFlow::Wait);
        if self.shown.is_some() {
            return;
        }
        let opened = self.open(events).map(|shown| self.shown = Some(shown));
        self.check(events, opened);
        self.touch();
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if let Some(shown) = &mut self.shown {
            shown.adapter.process_event(&shown.window, &event);
        }
        let done = self.event(events, event);
        self.check(events, done);
    }

    fn user_event(&mut self, events: &ActiveEventLoop, event: Wake) {
        let event = match event {
            Wake::Ax(event) => event,
            Wake::Answered => {
                // An answer can turn the view, and that begins now and not when the window last moved.
                if self.session.camera().anim.is_none() {
                    self.ticked = Instant::now();
                }
                if self.session.poll() {
                    self.touch();
                }
                if self.session.is_closing() && self.session.begin_close() {
                    self.leave(events);
                }
                return;
            }
        };
        match event.window_event {
            AxWindowEvent::InitialTreeRequested => {}
            AxWindowEvent::ActionRequested(request) => {
                let widget = self.frame.as_ref().and_then(|frame| {
                    let tree = self.session.ax_tree(frame).ok()?;
                    let id = fid_shell::AxNodeId::new(request.target_node.0).ok()?;
                    tree.get_by_accesskit_id(id).map(|n| n.id.as_str().to_string())
                });
                if let Some(widget) = widget {
                    let value = match &request.data {
                        Some(accesskit::ActionData::Value(text)) => Some(text.as_ref()),
                        _ => None,
                    };
                    self.session.accessible_action(&widget, request.action, value);
                    if let Err(e) = self.session.read_aimed(&mut self.view) {
                        self.session.fail(e.code(), &e.to_string());
                    }
                }
            }
            AxWindowEvent::AccessibilityDeactivated => return,
        }
        self.touch();
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        self.take_chosen();
        let moving = self.session.camera().anim.is_some();
        self.session.look_for_changes();
        let waiting = self.session.is_waiting();
        if waiting && self.session.show_running() {
            self.touch();
        }
        // Now and then the window looks for changes that others make.
        let next = match (moving, waiting) {
            (true, _) => TICK,
            (_, true) => LOOK,
            _ => IDLE,
        };
        if self.look_waits && self.session.stands_still() {
            self.ask();
        }
        let next = if self.look_waits { next.min(TICK) } else { next };
        let next = self.rest().map_or(next, |left| next.min(left));
        events.set_control_flow(ControlFlow::WaitUntil(Instant::now() + next));
    }
}

#[cfg(test)]
mod tests {
    use super::first_place;

    #[test]
    fn the_first_window_fits_the_screen() {
        let screen = |w, h, x| Some(([w, h], [x, 0.]));
        for (screen, size, corner) in [
            (None, [1440., 900.], None),
            (screen(0., 0., 0.), [1440., 900.], None),
            (screen(1920., 1080., 0.), [1440., 900.], None),
            (screen(1024., 768., 0.), [1000., 658.], Some([12., 10.])),
            // A second screen to the right, wide enough and not high enough.
            (screen(1600., 900., 1920.), [1440., 790.], Some([2000., 10.])),
        ] {
            assert_eq!(first_place([1440, 900], screen), (size, corner));
        }
    }
}
