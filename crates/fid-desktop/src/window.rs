//! The OS window and its event loop (REQ-VIZ.SHELL.DOCK.WINDOW-002, -004 .. -006, -008).
use crate::input::{Key, Mods};
use crate::paint::{Fonts, Frame, Target};
use crate::present::{CpuPresenter, GpuPresenter};
use crate::session::{pixels, Drag, Session};
use crate::still;
use crate::view3d::View3d;
use crate::DesktopError;
use accesskit_winit::{Adapter, Event as AxEvent, WindowEvent as AxWindowEvent};
use fid_render::frame::graph::WgpuSource;
use fid_shell::SelectMode;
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
}

/// A pointer that moved less than this between press and release did not drag, in pixels.
const CLICK_SLOP: f64 = 3.;
/// The time between two frames of a moving camera.
const TICK: Duration = Duration::from_millis(16);

enum Output {
    Gpu(Box<GpuPresenter>),
    Cpu(Box<CpuPresenter>),
}

struct Press {
    button: MouseButton,
    at: [f64; 2],
    last: [f64; 2],
    in_view: bool,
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
    /// Counts the paintings, so that the panels are sent to the GPU once each.
    painted: u64,
    /// The panels must be painted again.
    dirty: bool,
    cursor: [f64; 2],
    mods: Mods,
    press: Option<Press>,
    ticked: Instant,
    started: Instant,
    proxy: EventLoopProxy<AxEvent>,
    failed: Option<DesktopError>,
}

/// Opens the window and runs until it is closed.
pub fn run(session: Session, options: Options) -> Result<(), DesktopError> {
    let fault = |e: &dyn std::fmt::Display| DesktopError::Window(e.to_string());
    let events = EventLoop::<AxEvent>::with_user_event().build().map_err(|e| fault(&e))?;
    let source = WgpuSource::new();
    let view = if options.cpu { View3d::cpu() } else { View3d::new(&source) };
    let now = Instant::now();
    let mut app = App {
        session,
        options,
        source,
        view,
        fonts: Fonts::bundled()?,
        shown: None,
        frame: None,
        painted: 0,
        dirty: true,
        cursor: [0.; 2],
        mods: Mods::default(),
        press: None,
        ticked: now,
        started: now,
        proxy: events.create_proxy(),
        failed: None,
    };
    events.run_app(&mut app).map_err(|e| fault(&e))?;
    app.failed.map_or(Ok(()), Err)
}

impl App {
    fn open(&mut self, events: &ActiveEventLoop) -> Result<Shown, DesktopError> {
        let [w, h] = self.options.size;
        let look = Window::default_attributes()
            .with_title("Metrology Maven")
            .with_visible(false)
            .with_inner_size(LogicalSize::new(w, h))
            .with_min_inner_size(LogicalSize::new(480, 320));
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
        Ok(Shown { window, output, adapter })
    }

    fn scale(&self) -> f32 {
        self.shown.as_ref().map_or(1., |s| s.window.scale_factor() as f32) * self.options.scale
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
                if let Some(rect) = slot {
                    let state = self.session.view_state(pixels(rect));
                    self.view.texture(self.session.scene(), &state, pixels(rect), clear)?;
                }
                if let Some(graph) = self.view.graph() {
                    let targets = self.view.targets().zip(slot);
                    gpu.show((graph.device(), graph.queue()), &frame, self.painted, targets)?;
                }
                self.frame = Some(frame);
            }
            Output::Cpu(cpu) => {
                let still = still::compose(&mut self.session, &mut self.view, &mut self.fonts, size, scale)?;
                cpu.show(&still)?;
                self.frame = Some(still.frame);
            }
        }
        if std::mem::take(&mut self.dirty) {
            if let Some(frame) = &self.frame {
                let tree = self.session.ax_tree(frame)?;
                shown.adapter.update_if_active(|| crate::a11y::tree_update(&tree));
            }
        }
        // The counts of a new 3D pass reach the status bar with the next frame.
        if self.view.metrics().passes != passes || self.session.camera().anim.is_some() {
            shown.window.request_redraw();
        }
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

    /// The pointer in the viewport slot, in its pixels.
    fn in_view(&self) -> Option<[f64; 2]> {
        let slot = self.frame.as_ref()?.viewports.first()?.rect;
        let [x, y] = self.cursor;
        slot.contains(x as f32, y as f32).then(|| [x - f64::from(slot.x), y - f64::from(slot.y)])
    }

    fn moved(&mut self, to: [f64; 2]) {
        self.cursor = to;
        if let Some(press) = &mut self.press {
            if press.in_view {
                let [dx, dy] = [to[0] - press.last[0], to[1] - press.last[1]];
                press.last = to;
                let pan = press.button != MouseButton::Left || self.mods.shift;
                self.session.drag(if pan { Drag::Pan } else { Drag::Orbit }, dx, dy);
                return self.ask();
            }
        }
        let Some(frame) = &self.frame else { return };
        let hit = frame.hit(to[0] as f32, to[1] as f32);
        if let Some(shown) = &self.shown {
            shown.window.set_cursor(if hit.is_some() { CursorIcon::Pointer } else { CursorIcon::Default });
        }
        if self.session.set_hover(hit) {
            self.touch();
        }
    }

    fn button(&mut self, button: MouseButton, state: ElementState) -> Result<(), DesktopError> {
        if state == ElementState::Pressed {
            let at = self.cursor;
            self.press = Some(Press { button, at, last: at, in_view: self.in_view().is_some() });
            return Ok(());
        }
        let Some(press) = self.press.take().filter(|p| p.button == button) else { return Ok(()) };
        let far = (press.at[0] - self.cursor[0]).hypot(press.at[1] - self.cursor[1]) > CLICK_SLOP;
        if far || button != MouseButton::Left {
            return Ok(());
        }
        let extra = match self.mods {
            Mods { command: true, .. } => SelectMode::Toggle,
            Mods { shift: true, .. } => SelectMode::Extend,
            _ => SelectMode::Replace,
        };
        if press.in_view {
            if let Some(at) = self.in_view() {
                self.session.pick(&mut self.view, at, extra)?;
                self.touch();
            }
            return Ok(());
        }
        let hit = self.frame.as_ref().and_then(|f| f.hit(self.cursor[0] as f32, self.cursor[1] as f32)).cloned();
        if let Some(hit) = hit {
            let mode = if matches!(hit.target, Target::Widget { .. }) { extra } else { SelectMode::Replace };
            self.session.press(&hit, mode)?;
            self.touch();
        }
        Ok(())
    }

    fn wheel(&mut self, delta: MouseScrollDelta) {
        let lines = match delta {
            MouseScrollDelta::LineDelta(x, y) => [x, y],
            MouseScrollDelta::PixelDelta(p) => [p.x, p.y].map(|v| v as f32 / (24. * self.scale())),
        };
        if let Some(at) = self.in_view() {
            self.session.zoom(f64::from(lines[1]), Some(at));
            return self.ask();
        }
        let scale = self.scale();
        if let Some(frame) = &self.frame {
            let [x, y] = self.cursor.map(|v| v as f32);
            let lines = if self.mods.shift { [lines[1], 0.] } else { lines.map(|v| v * 3.) };
            self.session.scroll(frame, x, y, lines, scale);
        }
        self.touch();
    }

    fn event(&mut self, events: &ActiveEventLoop, event: WindowEvent) -> Result<(), DesktopError> {
        match event {
            WindowEvent::CloseRequested => events.exit(),
            WindowEvent::RedrawRequested => return self.redraw(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => self.touch(),
            WindowEvent::CursorMoved { position, .. } => self.moved([position.x, position.y]),
            WindowEvent::CursorLeft { .. } => {
                if self.session.set_hover(None) {
                    self.touch();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => return self.button(button, state),
            WindowEvent::MouseWheel { delta, .. } => self.wheel(delta),
            WindowEvent::ModifiersChanged(m) => self.mods = modifiers(&m),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                let mut changed = false;
                for key in keys(&event.logical_key) {
                    changed |= self.session.key(key, self.mods);
                }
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

impl ApplicationHandler<AxEvent> for App {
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

    fn user_event(&mut self, _: &ActiveEventLoop, event: AxEvent) {
        match event.window_event {
            AxWindowEvent::InitialTreeRequested => {}
            AxWindowEvent::ActionRequested(request) => {
                let widget = self.frame.as_ref().and_then(|frame| {
                    let tree = self.session.ax_tree(frame).ok()?;
                    let id = fid_shell::AxNodeId::new(request.target_node.0).ok()?;
                    tree.get_by_accesskit_id(id).map(|n| n.id.as_str().to_string())
                });
                if let (Some(widget), accesskit::Action::Click) = (widget, request.action) {
                    self.session.activate(&widget);
                }
            }
            AxWindowEvent::AccessibilityDeactivated => return,
        }
        self.touch();
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        let moving = self.session.camera().anim.is_some();
        events.set_control_flow(if moving { ControlFlow::WaitUntil(Instant::now() + TICK) } else { ControlFlow::Wait });
    }
}
