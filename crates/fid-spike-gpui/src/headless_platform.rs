//! Cross-platform headless GPUI platform & window host (`Application::with_platform(...).run_embedded(...)`).
//!
//! Activates AccessKit synchronously inside `PlatformWindow::a11y_init` before Frame 1 draws
//! (zero environment-variable mutation, safe Rust only, full Linux/macOS/Windows CI parity),
//! captures live `accesskit::TreeUpdate` snapshots, exposes exact `scale_factor` control, and
//! rasterizes `Window::render_to_image()` via [`SoftwareSceneRenderer`].

use crate::error::GpuiSpikeError;
use crate::software_renderer::{SoftwareAtlas, SoftwareSceneRenderer};
use crate::text_raster::BitmapTextSystem;
use crate::theme::Rgb8;
use anyhow::Result;
use futures::channel::oneshot;
use gpui::accesskit;
use gpui::{
    point, px, size, A11yCallbacks, Action, ActivityGuard, AnyWindowHandle, App, AppContext as _, Application,
    ApplicationHandle, BackgroundExecutor, Bounds, Capslock, ClipboardItem, CursorStyle, DevicePixels,
    DispatchEventResult, DisplayId, DummyKeyboardMapper, Entity, ForegroundExecutor, GpuSpecs, Keymap, Keystroke, Menu,
    MenuItem, Modifiers, OperatingSystem, PathPromptOptions, Pixels, Platform, PlatformAtlas, PlatformDisplay,
    PlatformInput, PlatformInputHandler, PlatformKeyboardLayout, PlatformKeyboardMapper, PlatformTarget,
    PlatformTextSystem, PlatformWindow, Point, PromptButton, PromptLevel, Render, RequestFrameOptions, Scene, Size,
    Task, TestDispatcher, ThermalState, Window, WindowAppearance, WindowBackgroundAppearance, WindowBounds,
    WindowControlArea, WindowHandle, WindowOptions, WindowParams, WindowVisibility,
};
use image::RgbaImage;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle as RawWindowHandle,
};
use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug, Clone)]
struct SpikeDisplay {
    id: DisplayId,
    uuid: Uuid,
    bounds: Bounds<Pixels>,
}

impl SpikeDisplay {
    fn new(width: f32, height: f32) -> Self {
        Self {
            id: DisplayId::new(1),
            uuid: Uuid::from_u128(0x6d65_7472_6f6c_6f67_795f_6d61_7665_6e31),
            bounds: Bounds::new(point(px(0.0), px(0.0)), size(px(width), px(height))),
        }
    }
}

impl PlatformDisplay for SpikeDisplay {
    fn id(&self) -> DisplayId {
        self.id
    }

    fn uuid(&self) -> Result<Uuid> {
        Ok(self.uuid)
    }

    fn bounds(&self) -> Bounds<Pixels> {
        self.bounds
    }

    fn refresh_interval(&self) -> Option<Duration> {
        Some(Duration::from_secs(1) / 60)
    }
}

struct SpikeKeyboardLayout;

impl PlatformKeyboardLayout for SpikeKeyboardLayout {
    fn id(&self) -> &str {
        "metrologymaven.spike.us"
    }

    fn name(&self) -> &str {
        "Metrology Maven Spike US"
    }
}

type ResizeCallback = Box<dyn FnMut(Size<Pixels>, f32)>;
type RequestFrameCallback = Box<dyn FnMut(RequestFrameOptions)>;
type InputCallback = Box<dyn FnMut(PlatformInput) -> DispatchEventResult>;

struct SpikeWindowState {
    bounds: Bounds<Pixels>,
    scale_factor: f32,
    appearance: WindowAppearance,
    display: Rc<dyn PlatformDisplay>,
    title: String,
    is_fullscreen: bool,
    input_handler: Option<PlatformInputHandler>,
    resize_callback: Option<ResizeCallback>,
    request_frame_callback: Option<RequestFrameCallback>,
    input_callback: Option<InputCallback>,
    a11y_callbacks: Option<A11yCallbacks>,
    last_tree_update: Option<accesskit::TreeUpdate>,
    renderer: SoftwareSceneRenderer,
    atlas: Arc<SoftwareAtlas>,
}

/// Shared handle to inspect the headless window's AccessKit updates, scale factor, and clear color.
#[derive(Clone)]
pub struct SpikeWindowController {
    state: Rc<RefCell<SpikeWindowState>>,
}

impl SpikeWindowController {
    /// Returns the most recent `accesskit::TreeUpdate` emitted by GPUI on draw.
    pub fn last_tree_update(&self) -> Option<accesskit::TreeUpdate> {
        self.state.borrow().last_tree_update.clone()
    }

    /// Updates the renderer's clear background color to match the active theme's `sem.surface.base`.
    pub fn set_clear_bg(&self, clear_bg: Rgb8) {
        self.state.borrow_mut().renderer.set_clear_bg(clear_bg);
    }

    /// Updates window size and/or `scale_factor` and notifies GPUI via `on_resize`.
    pub fn set_size_and_scale(&self, width: f32, height: f32, scale_factor: f32) {
        let new_size = size(px(width), px(height));
        let callback = {
            let mut st = self.state.borrow_mut();
            st.bounds.size = new_size;
            st.scale_factor = scale_factor;
            st.resize_callback.take()
        };
        if let Some(mut cb) = callback {
            cb(new_size, scale_factor);
            self.state.borrow_mut().resize_callback = Some(cb);
        }
    }
}

struct SpikeHeadlessWindow {
    state: Rc<RefCell<SpikeWindowState>>,
}

impl HasWindowHandle for SpikeHeadlessWindow {
    fn window_handle(&self) -> std::result::Result<RawWindowHandle<'_>, HandleError> {
        Err(HandleError::NotSupported)
    }
}

impl HasDisplayHandle for SpikeHeadlessWindow {
    fn display_handle(&self) -> std::result::Result<DisplayHandle<'_>, HandleError> {
        Err(HandleError::NotSupported)
    }
}

impl PlatformWindow for SpikeHeadlessWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.state.borrow().bounds
    }

    fn is_maximized(&self) -> bool {
        false
    }

    fn window_bounds(&self) -> WindowBounds {
        WindowBounds::Windowed(self.bounds())
    }

    fn content_size(&self) -> Size<Pixels> {
        self.bounds().size
    }

    fn resize(&mut self, new_size: Size<Pixels>) {
        self.state.borrow_mut().bounds.size = new_size;
    }

    fn scale_factor(&self) -> f32 {
        self.state.borrow().scale_factor
    }

    fn appearance(&self) -> WindowAppearance {
        self.state.borrow().appearance
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.state.borrow().display.clone())
    }

    fn mouse_position(&self) -> Point<Pixels> {
        Point::default()
    }

    fn modifiers(&self) -> Modifiers {
        Modifiers::default()
    }

    fn capslock(&self) -> Capslock {
        Capslock::default()
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        self.state.borrow_mut().input_handler = Some(input_handler);
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        self.state.borrow_mut().input_handler.take()
    }

    fn prompt(
        &self,
        _level: PromptLevel,
        _msg: &str,
        _detail: Option<&str>,
        _answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        None
    }

    fn activate(&self) {}

    fn is_active(&self) -> bool {
        true
    }

    fn visibility(&self) -> WindowVisibility {
        WindowVisibility::Visible
    }

    fn is_hovered(&self) -> bool {
        false
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        WindowBackgroundAppearance::Opaque
    }

    fn set_title(&mut self, title: &str) {
        self.state.borrow_mut().title = title.to_string();
    }

    fn set_background_appearance(&self, _background_appearance: WindowBackgroundAppearance) {}

    fn minimize(&self) {}

    fn zoom(&self) {}

    fn toggle_fullscreen(&self) {
        let mut st = self.state.borrow_mut();
        st.is_fullscreen = !st.is_fullscreen;
    }

    fn is_fullscreen(&self) -> bool {
        self.state.borrow().is_fullscreen
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.state.borrow_mut().request_frame_callback = Some(callback);
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.state.borrow_mut().input_callback = Some(callback);
    }

    fn on_active_status_change(&self, _callback: Box<dyn FnMut(bool)>) {}

    fn on_visibility_change(&self, _callback: Box<dyn FnMut(WindowVisibility)>) {}

    fn on_hover_status_change(&self, _callback: Box<dyn FnMut(bool)>) {}

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.state.borrow_mut().resize_callback = Some(callback);
    }

    fn on_moved(&self, _callback: Box<dyn FnMut()>) {}

    fn on_display_changed(&self, _callback: Box<dyn FnMut()>) {}

    fn on_should_close(&self, _callback: Box<dyn FnMut() -> bool>) {}

    fn on_hit_test_window_control(&self, _callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {}

    fn on_close(&self, _callback: Box<dyn FnOnce()>) {}

    fn on_appearance_changed(&self, _callback: Box<dyn FnMut()>) {}

    fn draw(&self, _scene: &Scene) {}

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.state.borrow().atlas.clone()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        false
    }

    #[cfg(target_os = "windows")]
    fn get_raw_handle(&self) -> windows::Win32::Foundation::HWND {
        windows::Win32::Foundation::HWND::default()
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        None
    }

    fn update_ime_position(&self, _bounds: Bounds<Pixels>) {}

    fn a11y_init(&self, callbacks: A11yCallbacks) {
        // Activate AccessKit synchronously before Frame 1 draws (zero env vars, safe Rust).
        (callbacks.activation)();
        self.state.borrow_mut().a11y_callbacks = Some(callbacks);
    }

    fn a11y_tree_update(&self, tree_update: accesskit::TreeUpdate) {
        self.state.borrow_mut().last_tree_update = Some(tree_update);
    }

    fn render_to_image(&self, scene: &Scene) -> Result<RgbaImage> {
        let st = self.state.borrow();
        let device_size: Size<DevicePixels> = st.bounds.size.to_device_pixels(st.scale_factor);
        st.renderer.render_scene(scene, device_size)
    }
}

/// Cross-platform headless `gpui::Platform` host for `fid-spike-gpui`.
pub struct SpikeHeadlessPlatform {
    background_executor: BackgroundExecutor,
    foreground_executor: ForegroundExecutor,
    text_system: Arc<dyn PlatformTextSystem>,
    display: Rc<SpikeDisplay>,
    scale_factor: f32,
    clear_bg: Rgb8,
    active_window: RefCell<Option<AnyWindowHandle>>,
    last_controller: RefCell<Option<SpikeWindowController>>,
    clipboard: Mutex<Option<ClipboardItem>>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    primary_clipboard: Mutex<Option<ClipboardItem>>,
    #[cfg(target_os = "macos")]
    find_pasteboard: Mutex<Option<ClipboardItem>>,
}

impl SpikeHeadlessPlatform {
    pub fn new(display_width: f32, display_height: f32, scale_factor: f32, clear_bg: Rgb8) -> Rc<Self> {
        let dispatcher = Arc::new(TestDispatcher::new(0));
        let background_executor = BackgroundExecutor::new(dispatcher.clone());
        let foreground_executor = ForegroundExecutor::new(dispatcher);
        Rc::new(Self {
            background_executor,
            foreground_executor,
            text_system: Arc::new(BitmapTextSystem::new()),
            display: Rc::new(SpikeDisplay::new(display_width, display_height)),
            scale_factor,
            clear_bg,
            active_window: RefCell::new(None),
            last_controller: RefCell::new(None),
            clipboard: Mutex::new(None),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            primary_clipboard: Mutex::new(None),
            #[cfg(target_os = "macos")]
            find_pasteboard: Mutex::new(None),
        })
    }

    pub fn last_controller(&self) -> Option<SpikeWindowController> {
        self.last_controller.borrow().clone()
    }
}

fn current_platform_info() -> gpui::PlatformInfo {
    #[cfg(target_os = "macos")]
    let os = OperatingSystem::Mac;
    #[cfg(target_os = "windows")]
    let os = OperatingSystem::Windows;
    #[cfg(target_os = "linux")]
    let os = OperatingSystem::Linux;
    #[cfg(target_os = "freebsd")]
    let os = OperatingSystem::FreeBsd;
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux", target_os = "freebsd")))]
    let os = OperatingSystem::Unknown;

    #[cfg(target_family = "wasm")]
    let target = PlatformTarget::Web;
    #[cfg(not(target_family = "wasm"))]
    let target = PlatformTarget::Native;

    gpui::PlatformInfo { os, target }
}

impl Platform for SpikeHeadlessPlatform {
    fn platform_info(&self) -> gpui::PlatformInfo {
        current_platform_info()
    }

    fn background_executor(&self) -> BackgroundExecutor {
        self.background_executor.clone()
    }

    fn foreground_executor(&self) -> ForegroundExecutor {
        self.foreground_executor.clone()
    }

    fn text_system(&self) -> Arc<dyn PlatformTextSystem> {
        self.text_system.clone()
    }

    fn run(&self, on_finish_launching: Box<dyn 'static + FnOnce()>) {
        // Embedded mode: invoke launch callback synchronously and return control to caller.
        on_finish_launching();
    }

    fn quit(&self) {}

    fn restart(&self, _binary_path: Option<PathBuf>, _arguments: Vec<OsString>) {}

    fn activate(&self, _ignoring_other_apps: bool) {}

    fn hide(&self) {}

    fn hide_other_apps(&self) {}

    fn unhide_other_apps(&self) {}

    fn displays(&self) -> Vec<Rc<dyn PlatformDisplay>> {
        vec![self.display.clone() as Rc<dyn PlatformDisplay>]
    }

    fn primary_display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        Some(self.display.clone() as Rc<dyn PlatformDisplay>)
    }

    fn on_displays_changed(&self, _callback: Box<dyn FnMut()>) {}

    fn active_window(&self) -> Option<AnyWindowHandle> {
        *self.active_window.borrow()
    }

    fn open_window(&self, handle: AnyWindowHandle, options: WindowParams) -> Result<Box<dyn PlatformWindow>> {
        let atlas = Arc::new(SoftwareAtlas::new());
        let renderer = SoftwareSceneRenderer::new((*atlas).clone(), self.clear_bg);
        let state = Rc::new(RefCell::new(SpikeWindowState {
            bounds: options.bounds,
            scale_factor: self.scale_factor,
            appearance: WindowAppearance::Light,
            display: self.display.clone(),
            title: String::from("fid-spike-gpui"),
            is_fullscreen: false,
            input_handler: None,
            resize_callback: None,
            request_frame_callback: None,
            input_callback: None,
            a11y_callbacks: None,
            last_tree_update: None,
            renderer,
            atlas,
        }));
        *self.active_window.borrow_mut() = Some(handle);
        *self.last_controller.borrow_mut() = Some(SpikeWindowController { state: state.clone() });
        Ok(Box::new(SpikeHeadlessWindow { state }))
    }

    fn window_appearance(&self) -> WindowAppearance {
        WindowAppearance::Light
    }

    fn open_url(&self, _url: &str) {}

    fn on_open_urls(&self, _callback: Box<dyn FnMut(Vec<String>)>) {}

    fn register_url_scheme(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }

    fn prompt_for_paths(&self, _options: PathPromptOptions) -> oneshot::Receiver<Result<Option<Vec<PathBuf>>>> {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Ok(None));
        rx
    }

    fn prompt_for_new_path(
        &self,
        _directory: &Path,
        _suggested_name: Option<&str>,
    ) -> oneshot::Receiver<Result<Option<PathBuf>>> {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Ok(None));
        rx
    }

    fn can_select_mixed_files_and_dirs(&self) -> bool {
        true
    }

    fn reveal_path(&self, _path: &Path) {}

    fn open_with_system(&self, _path: &Path) {}

    fn on_quit(&self, _callback: Box<dyn FnMut() -> bool>) {}

    fn on_reopen(&self, _callback: Box<dyn FnMut()>) {}

    fn on_system_sleep(&self, _callback: Box<dyn FnMut()>) {}

    fn on_system_wake(&self, _callback: Box<dyn FnMut()>) {}

    fn set_menus(&self, _menus: Vec<Menu>, _keymap: &Keymap) {}

    fn set_dock_menu(&self, _menu: Vec<MenuItem>, _keymap: &Keymap) {}

    fn on_app_menu_action(&self, _callback: Box<dyn FnMut(&dyn Action)>) {}

    fn on_will_open_app_menu(&self, _callback: Box<dyn FnMut()>) {}

    fn on_validate_app_menu_command(&self, _callback: Box<dyn FnMut(&dyn Action) -> bool>) {}

    fn thermal_state(&self) -> ThermalState {
        ThermalState::Nominal
    }

    fn on_thermal_state_change(&self, _callback: Box<dyn FnMut()>) {}

    fn prevent_idle_sleep(&self, _reason: &str) -> Task<Result<ActivityGuard>> {
        Task::ready(Ok(ActivityGuard::noop()))
    }

    fn app_path(&self) -> Result<PathBuf> {
        Ok(PathBuf::from("fid-spike-gpui"))
    }

    fn path_for_auxiliary_executable(&self, name: &str) -> Result<PathBuf> {
        Ok(PathBuf::from(name))
    }

    fn set_cursor_style(&self, _style: CursorStyle) {}

    fn hide_cursor_until_mouse_moves(&self) {}

    fn is_cursor_visible(&self) -> bool {
        true
    }

    fn should_auto_hide_scrollbars(&self) -> bool {
        false
    }

    fn read_from_clipboard(&self) -> Option<ClipboardItem> {
        self.clipboard.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn write_to_clipboard(&self, item: ClipboardItem) {
        *self.clipboard.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(item);
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn read_from_primary(&self) -> Option<ClipboardItem> {
        self.primary_clipboard.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn write_to_primary(&self, item: ClipboardItem) {
        *self.primary_clipboard.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(item);
    }

    #[cfg(target_os = "macos")]
    fn read_from_find_pasteboard(&self) -> Option<ClipboardItem> {
        self.find_pasteboard.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    #[cfg(target_os = "macos")]
    fn write_to_find_pasteboard(&self, item: ClipboardItem) {
        *self.find_pasteboard.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(item);
    }

    fn write_credentials(&self, _url: &str, _username: &str, _password: &[u8]) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }

    fn read_credentials(&self, _url: &str) -> Task<Result<Option<(String, Vec<u8>)>>> {
        Task::ready(Ok(None))
    }

    fn delete_credentials(&self, _url: &str) -> Task<Result<()>> {
        Task::ready(Ok(()))
    }

    fn keyboard_layout(&self) -> Box<dyn PlatformKeyboardLayout> {
        Box::new(SpikeKeyboardLayout)
    }

    fn keyboard_mapper(&self) -> Rc<dyn PlatformKeyboardMapper> {
        Rc::new(DummyKeyboardMapper)
    }

    fn on_keyboard_layout_change(&self, _callback: Box<dyn FnMut()>) {}
}

/// High-level headless GPUI test/export driver over a single mounted root view `V`.
pub struct SpikeHarness<V: 'static + Render> {
    app: ApplicationHandle,
    window: WindowHandle<V>,
    controller: SpikeWindowController,
}

impl<V: 'static + Render> SpikeHarness<V> {
    /// Launches an embedded GPUI app on [`SpikeHeadlessPlatform`], opens a window of size
    /// `(width, height)` at `scale_factor`, activates AccessKit before Frame 1, and draws Frame 1.
    pub fn open(
        width: f32,
        height: f32,
        scale_factor: f32,
        clear_bg: Rgb8,
        build_view: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
    ) -> Result<Self, GpuiSpikeError> {
        let platform = SpikeHeadlessPlatform::new(width.max(2560.0), height.max(1600.0), scale_factor, clear_bg);
        let app = Application::with_platform(platform.clone() as Rc<dyn Platform>).run_embedded(|_| {});
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.0), px(0.0)),
                size(px(width), px(height)),
            ))),
            focus: true,
            show: true,
            ..WindowOptions::default()
        };
        let window = app
            .update(|cx| cx.open_window(options, build_view))
            .map_err(|e| GpuiSpikeError::SurfaceMismatch(format!("open_window failed: {e}")))?;
        let controller = platform
            .last_controller()
            .ok_or_else(|| GpuiSpikeError::SurfaceMismatch("headless window controller not captured".into()))?;
        Ok(Self { app, window, controller })
    }

    /// Runs a closure with mutable access to the root view, `Window`, and `Context<V>`.
    pub fn update_view<R>(
        &mut self,
        f: impl FnOnce(&mut V, &mut Window, &mut gpui::Context<V>) -> R,
    ) -> Result<R, GpuiSpikeError> {
        let handle = self.window;
        self.app
            .update(|cx| handle.update(cx, f))
            .map_err(|e| GpuiSpikeError::SurfaceMismatch(format!("window update failed: {e}")))
    }

    /// Forces a full GPUI layout + prepaint + paint + AccessKit update pass.
    pub fn draw_frame(&mut self) -> Result<(), GpuiSpikeError> {
        let any_handle: AnyWindowHandle = self.window.into();
        self.app
            .update(|cx| {
                cx.update_window(any_handle, |_view, window, cx| {
                    window.refresh();
                    let clear = window.draw(cx);
                    clear.clear(cx);
                })
            })
            .map_err(|e| GpuiSpikeError::SurfaceMismatch(format!("window draw failed: {e}")))
    }

    /// Sets the window's `rem` size (e.g. `16.0 * scale`).
    pub fn set_rem_size(&mut self, rem_px: f32) -> Result<(), GpuiSpikeError> {
        let any_handle: AnyWindowHandle = self.window.into();
        self.app
            .update(|cx| {
                cx.update_window(any_handle, |_view, window, _cx| {
                    window.set_rem_size(px(rem_px));
                })
            })
            .map_err(|e| GpuiSpikeError::SurfaceMismatch(format!("set_rem_size failed: {e}")))
    }

    /// Updates window dimensions and/or `scale_factor` and notifies GPUI via `on_resize`.
    pub fn set_size_and_scale(&mut self, width: f32, height: f32, scale_factor: f32) {
        self.controller.set_size_and_scale(width, height, scale_factor);
    }

    /// Updates software renderer background clear color.
    pub fn set_clear_bg(&mut self, clear_bg: Rgb8) {
        self.controller.set_clear_bg(clear_bg);
    }

    /// Dispatches a real GPUI `Keystroke` to the focused view inside `Window`.
    pub fn dispatch_keystroke(&mut self, keystroke: Keystroke) -> Result<bool, GpuiSpikeError> {
        let any_handle: AnyWindowHandle = self.window.into();
        self.app
            .update(|cx| cx.update_window(any_handle, |_view, window, cx| window.dispatch_keystroke(keystroke, cx)))
            .map_err(|e| GpuiSpikeError::SurfaceMismatch(format!("dispatch_keystroke failed: {e}")))
    }

    /// Renders the live GPUI `Scene` through `Window::render_to_image()` -> [`SoftwareSceneRenderer`].
    pub fn render_to_image(&mut self) -> Result<RgbaImage, GpuiSpikeError> {
        let any_handle: AnyWindowHandle = self.window.into();
        self.app
            .update(|cx| cx.update_window(any_handle, |_view, window, _cx| window.render_to_image()))
            .map_err(|e| GpuiSpikeError::SurfaceMismatch(format!("window update failed: {e}")))?
            .map_err(|e| GpuiSpikeError::SurfaceMismatch(format!("render_to_image failed: {e}")))
    }

    /// Returns GPUI's verbatim `window.debug_a11y_tree_json()` output for the last drawn frame.
    pub fn debug_a11y_tree_json(&mut self) -> Result<String, GpuiSpikeError> {
        let any_handle: AnyWindowHandle = self.window.into();
        let maybe_json = self
            .app
            .update(|cx| cx.update_window(any_handle, |_view, window, _cx| window.debug_a11y_tree_json()))
            .map_err(|e| GpuiSpikeError::A11yMissingRole(format!("window update failed: {e}")))?;
        maybe_json.ok_or_else(|| {
            GpuiSpikeError::A11yMissingRole("window.debug_a11y_tree_json() returned None (a11y inactive)".into())
        })
    }

    /// Returns the most recent `accesskit::TreeUpdate` pushed to `PlatformWindow::a11y_tree_update`.
    pub fn last_tree_update(&self) -> Option<accesskit::TreeUpdate> {
        self.controller.last_tree_update()
    }
}
