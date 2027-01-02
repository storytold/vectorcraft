//! Resolves startup title bars and keeps undecorated windows borderless.
//!
//! winit 0.30 gives an undecorated window the `WS_CAPTION | WS_BORDER` styles, and on some systems
//! the desktop compositor still reserves that frame for the window surface: the content is drawn
//! offset by the caption and border while the pointer keeps the un-offset client coordinates
//! (rust-windowing/winit#2419). `craft::window::native::NativeWindow::keep_borderless` takes the two styles
//! off a window drawn through OpenGL. Other windows keep the caption, so the desktop animates their
//! minimize, maximize, restore, open and close (#11286); the app states its renderer with
//! `draws_through_opengl` at startup. The guard also keeps a maximize clear of the taskbar on every
//! edge (#1977, #3242, #3723), one pixel short of an auto-hidden taskbar's edge, and leaves a
//! full-screen window alone. winit puts the styles back whenever it changes the window flags
//! (maximize, restore, …), so [`service`]'s guard runs every frame.
//!
//! Floating panels and dialogs that draw their own title bar (Preferences, a floating Color panel)
//! are undecorated winit windows as well, and on the same systems their content was drawn offset
//! by the caption and border too (#10797). `Hooks` records those windows as eframe makes them and
//! runs the same guard on each one in each of its frames.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use craft::host::target::{Os, Runtime, WindowKind};
use craft::window::policy::{Backend, CaptionFamily, Decision, DesktopKind, Frame, LayoutWatch, TitleBarPref, decide};
use craft::window::{Layout, Prefix};
use serde_json::Value;

/// Resolve the saved main-window preferences. On Linux and the BSDs, the app-drawn frame on
/// desktops that supply their own is an opt-in. The shared policy supplies captions and overrides.
pub(crate) fn startup_titlebar(
    backend: Backend,
    desktop_titlebar_preference: bool,
    engine_pref: impl Fn(&str) -> Option<Value>,
    read_env: impl Fn(&str) -> Option<String>,
    shared_policy: impl FnOnce(TitleBarPref) -> Decision,
) -> (Decision, bool) {
    let enabled = |key| engine_pref(key).and_then(|v| v.as_bool()).unwrap_or(false);
    let pref = if enabled("systemTitleBar") { TitleBarPref::System } else { TitleBarPref::Integrated };
    let mut decision = shared_policy(pref);
    if !desktop_titlebar_preference {
        return (decision, false);
    }

    let desktop_keeps_frame = backend != Backend::Wayland || decision.desktop.ssd != Some(false) || decision.desktop.kind == DesktopKind::Tiling;
    if decision.overridden.is_none() && pref == TitleBarPref::Integrated {
        let app_titlebar = enabled("appTitleBar");
        if !app_titlebar && desktop_keeps_frame {
            decision.frame = Frame::Native;
        } else if app_titlebar && decision.desktop.kind == DesktopKind::Tiling {
            decision.frame = opted_into_tiling_frame(backend, &decision, read_env);
        }
    }
    (decision, desktop_keeps_frame)
}

/// The environment variable that chose the frame of `decision`, if one did. The shared policy falls back to `CRAFT_TITLEBAR` when `VECTORCRAFT_TITLEBAR` is unset or contains invalid Unicode.
/// A readable but unrecognized `VECTORCRAFT_TITLEBAR` value hides `CRAFT_TITLEBAR`.
pub(crate) fn titlebar_variable(decision: &Decision, read_env: impl Fn(&str) -> Option<String>) -> Option<&'static str> {
    decision.overridden?;
    Some(if read_env("VECTORCRAFT_TITLEBAR").is_some() { "VECTORCRAFT_TITLEBAR" } else { "CRAFT_TITLEBAR" })
}

/// The shared policy only integrates the frame on a tiling desktop when forced. Reuse that
/// decision for the saved opt-in while preserving the caption settings the normal launch reads.
fn opted_into_tiling_frame(backend: Backend, decision: &Decision, read_env: impl Fn(&str) -> Option<String>) -> Frame {
    let mut frame = decide(Os::Linux, Runtime::Native, backend, &decision.desktop, WindowKind::Main, TitleBarPref::Integrated, Some("app")).frame;
    if let Frame::Integrated(captions) = &mut frame {
        captions.layout = LayoutWatch::new(decision).layout().clone();
        let app = Prefix::new("VECTORCRAFT");
        let shared = Prefix::default();
        let env = |app: String, shared: String| read_env(&app).or_else(|| read_env(&shared));
        if let Some(family) = env(app.caption_style_var(), shared.caption_style_var()).as_deref().and_then(CaptionFamily::parse) {
            captions.family = family;
        }
        if let Some(layout) = caption_layout(read_env) {
            captions.layout = layout;
        }
    }
    frame
}

fn caption_layout(read_env: impl Fn(&str) -> Option<String>) -> Option<Layout> {
    read_env(&Prefix::new("VECTORCRAFT").caption_layout_var())
        .or_else(|| read_env(&Prefix::default().caption_layout_var()))
        .as_deref()
        .map(Layout::parse)
        .filter(|l| !l.left.is_empty() || !l.right.is_empty())
}

/// Install after the shared runtime. Keep the app's explicit layout through desktop refreshes,
/// and record focus loss as well as gain so later desktop layout changes still reach the frame.
pub(crate) fn install_caption_layout(ctx: &egui::Context, read_env: impl Fn(&str) -> Option<String>) {
    let host = craft::ui::runtime::windows::WindowHost::of(ctx);
    if let Some(desktop) = host.desktop() {
        let decision = Decision { frame: host.frame(), overridden: None, desktop };
        ctx.add_plugin(CaptionLayout { layouts: LayoutWatch::new(&decision), explicit: caption_layout(read_env), focused: false });
    }
}

/// The host also forwards input when a hidden window runs logic without a UI pass.
pub(crate) fn caption_layout_input(ctx: &egui::Context, raw: &mut egui::RawInput) {
    if let Some(layouts) = ctx.plugin_opt::<CaptionLayout>() {
        egui::Plugin::input_hook(&mut *layouts.lock(), ctx, raw);
    }
}

struct CaptionLayout {
    layouts: LayoutWatch,
    explicit: Option<Layout>,
    focused: bool,
}

impl egui::Plugin for CaptionLayout {
    fn debug_name(&self) -> &'static str {
        "vectorcraft.caption_layout"
    }

    fn input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if raw.viewport_id != egui::ViewportId::ROOT {
            return;
        }
        let focused = raw.viewports.get(&egui::ViewportId::ROOT).and_then(|info| info.focused).unwrap_or(raw.focused);
        let gained = focused && !self.focused;
        // Record loss too, even though only a gain rereads desktop settings.
        self.focused = focused;
        if gained {
            self.layouts.on_focus();
        }
    }

    fn on_end_pass(&mut self, ui: &mut egui::Ui) {
        use craft::ui::runtime::windows::WindowHost;

        let ctx = ui.ctx();
        if ctx.viewport_id() != egui::ViewportId::ROOT {
            return;
        }
        let layout = self.explicit.as_ref().unwrap_or(self.layouts.layout());
        let host = WindowHost::of(ctx);
        if let Frame::Integrated(mut captions) = host.frame()
            && captions.layout != *layout
            && let Some(desktop) = host.desktop()
        {
            captions.layout = layout.clone();
            host.set_root_frame(Decision { frame: Frame::Integrated(captions), overridden: None, desktop });
        }
    }
}

/// Run once per frame with whether the window is in full screen; a no-op once the window is
/// borderless.
pub type WindowFrameFn = Box<dyn FnMut(bool)>;

/// Whether the main window is in full screen, read from a frame's input. eframe runs the input
/// hook for floating panels and dialogs too, and their own viewport's state is not the main
/// window's.
pub fn main_window_fullscreen(raw: &egui::RawInput) -> bool {
    raw.viewports.get(&egui::ViewportId::ROOT).and_then(|v| v.fullscreen).unwrap_or(false)
}

/// What the app tells `keep_borderless` about its renderer, through
/// `craft::window::native::set_draws_through_opengl`: eframe's OpenGL renderer draws through
/// OpenGL and wgpu does not. The guard still treats a window that wgpu draws through its OpenGL
/// backend as an OpenGL window, since it reads the window's pixel format.
#[cfg(feature = "wgpu")]
pub fn draws_through_opengl(renderer: eframe::Renderer) -> Option<bool> {
    Some(renderer != eframe::Renderer::Wgpu)
}

#[cfg(all(windows, feature = "wgpu"))]
pub use platform::Hooks;
pub use platform::service;

#[cfg(all(windows, feature = "wgpu"))]
mod platform {
    use craft::window::native::NativeWindow;

    /// A guard that keeps the window borderless each frame, or `None` with the system title bar
    /// (the window is decorated) or when its handle can't be found.
    pub fn service(cc: &eframe::CreationContext<'_>, custom_titlebar: bool) -> Option<super::WindowFrameFn> {
        if !custom_titlebar {
            return None;
        }
        let window = NativeWindow::of_handle(cc)?;
        window.keep_borderless(false);
        Some(Box::new(move |fullscreen| {
            window.keep_borderless(fullscreen);
        }))
    }

    /// The undecorated windows of floating panels and dialogs, which [`Hooks`] records.
    static SECONDARY: std::sync::LazyLock<super::Viewports<NativeWindow>> = std::sync::LazyLock::new(super::Viewports::default);

    /// Keeps the undecorated windows of floating panels and dialogs borderless, as [`service`]
    /// keeps the main window: the guard runs when eframe makes such a window and before each of its
    /// frames. Set as [`eframe::NativeOptions::viewport_hooks`].
    pub struct Hooks;

    impl eframe::ViewportHooks for Hooks {
        fn window_created(&self, viewport: egui::ViewportId, window: &winit::window::Window) {
            SECONDARY.created(viewport, window.is_decorated(), NativeWindow::of_handle(window));
            let fullscreen = window.fullscreen().is_some();
            SECONDARY.with(viewport, |w| {
                w.keep_borderless(fullscreen);
            });
        }

        fn window_destroyed(&self, viewport: egui::ViewportId) {
            SECONDARY.destroyed(viewport);
        }

        fn raw_input(&self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
            let fullscreen = raw_input.viewports.get(&raw_input.viewport_id).and_then(|v| v.fullscreen).unwrap_or(false);
            SECONDARY.with(raw_input.viewport_id, |w| {
                w.keep_borderless(fullscreen);
            });
        }
    }
}

#[cfg(not(all(windows, feature = "wgpu")))]
mod platform {
    pub fn service(_cc: &eframe::CreationContext<'_>, _custom_titlebar: bool) -> Option<super::WindowFrameFn> {
        None
    }
}

/// The windows of the undecorated floating panels and dialogs, by viewport, while eframe holds
/// them. A record holds `None` while [`Viewports::with`] has its window out. Platform-neutral so
/// it is tested everywhere.
#[cfg_attr(not(all(windows, feature = "wgpu")), allow(dead_code))]
struct Viewports<H>(Mutex<HashMap<egui::ViewportId, Option<H>>>);

impl<H> Default for Viewports<H> {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

#[cfg_attr(not(all(windows, feature = "wgpu")), allow(dead_code))]
impl<H> Viewports<H> {
    /// eframe made `viewport`'s window, with `handle`. It is recorded when it is an undecorated
    /// window other than the main one, which [`service`] keeps; otherwise any earlier record of the
    /// viewport is removed, so a window made again with the system title bar is left alone.
    fn created(&self, viewport: egui::ViewportId, decorated: bool, handle: Option<H>) {
        let mut windows = self.lock();
        match handle {
            Some(handle) if viewport != egui::ViewportId::ROOT && !decorated => windows.insert(viewport, Some(handle)),
            _ => windows.remove(&viewport),
        };
    }

    /// eframe dropped `viewport`'s window.
    fn destroyed(&self, viewport: egui::ViewportId) {
        self.lock().remove(&viewport);
    }

    /// Runs `f` on `viewport`'s recorded window, if any. The window is taken out of its record
    /// while `f` runs, so window messages that `f` sends and that reach the hooks again do not wait
    /// on the lock. It goes back only if the record is still there and empty: a window dropped or
    /// made again for the viewport in the meantime wins.
    fn with(&self, viewport: egui::ViewportId, f: impl FnOnce(&H)) {
        let Some(handle) = self.lock().get_mut(&viewport).and_then(Option::take) else {
            return;
        };
        f(&handle);
        if let Some(slot @ None) = self.lock().get_mut(&viewport) {
            *slot = Some(handle);
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<egui::ViewportId, Option<H>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::Viewports;

    #[test]
    fn caption_layout_without_an_installed_desktop_keeps_the_embedded_frame() {
        use craft::host::target::{Os, ShellInfo, WindowChrome, WindowInfo, WindowKind};
        use craft::ui::runtime::windows::WindowHost;

        let ctx = egui::Context::default();
        let shell = ShellInfo::default().os(Os::Linux).window(WindowInfo::new(WindowKind::Main).chrome(WindowChrome::Integrated));
        craft::ui::install(&ctx, craft::ui::InstallSpec::new(shell, std::sync::Arc::new(craft::window::system::NoWindows))).unwrap();
        let host = WindowHost::of(&ctx);
        let before = host.frame();
        assert!(matches!(before, super::Frame::Integrated(_)));
        super::install_caption_layout(&ctx, |key| (key == "VECTORCRAFT_CAPTION_LAYOUT").then(|| "close:".into()));
        let mut raw = egui::RawInput { focused: false, ..Default::default() };
        super::caption_layout_input(&ctx, &mut raw);
        let _ = ctx.run_logic(&raw, |_| {});
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        output.textures_delta.clear();
        assert_eq!(host.desktop(), None);
        assert_eq!(host.frame(), before, "an embedded frame has no desktop decision to replace");
    }

    /// A window drawn by wgpu is stated as not drawn through OpenGL, so the guard keeps its caption
    /// and the desktop animates it (#11286). Stating nothing would strip the caption.
    #[cfg(feature = "wgpu")]
    #[test]
    fn wgpu_windows_are_stated_as_not_drawn_through_opengl() {
        assert_eq!(super::draws_through_opengl(eframe::Renderer::Wgpu), Some(false));
        #[cfg(target_os = "macos")]
        assert_eq!(super::draws_through_opengl(eframe::Renderer::Glow), Some(true));
    }

    fn viewport(name: &str) -> egui::ViewportId {
        egui::ViewportId::from_hash_of(name)
    }

    /// The windows `with` reaches for each viewport, in order.
    fn reached(windows: &Viewports<u32>, viewports: &[egui::ViewportId]) -> Vec<Option<u32>> {
        viewports
            .iter()
            .map(|&id| {
                let mut seen = None;
                windows.with(id, |&h| seen = Some(h));
                seen
            })
            .collect()
    }

    /// Floating panels and dialogs with their own title bar are kept borderless (#10797); the main
    /// window, which `service` keeps, and windows with the system title bar are not recorded.
    #[test]
    fn undecorated_floating_windows_are_recorded_until_dropped() {
        let windows = Viewports::default();
        let (prefs, color, hang) = (viewport("Preferences"), viewport("Color"), viewport("Not responding"));
        windows.created(egui::ViewportId::ROOT, false, Some(1));
        windows.created(prefs, false, Some(7));
        windows.created(color, false, Some(9));
        windows.created(hang, true, Some(11));
        assert_eq!(reached(&windows, &[egui::ViewportId::ROOT, prefs, color, hang]), [None, Some(7), Some(9), None]);
        // Each frame reaches the window again.
        assert_eq!(reached(&windows, &[prefs]), [Some(7)]);
        windows.destroyed(prefs);
        assert_eq!(reached(&windows, &[prefs, color]), [None, Some(9)]);
        // A window made again with the system title bar, or without a handle, is left alone.
        windows.created(color, true, Some(13));
        assert_eq!(reached(&windows, &[color]), [None]);
        windows.created(color, false, Some(15));
        windows.created(color, false, None);
        assert_eq!(reached(&windows, &[color]), [None]);
    }

    /// A window dropped or made again while the guard runs on the old one is not brought back.
    #[test]
    fn a_window_dropped_or_made_again_during_the_guard_wins() {
        let windows = Viewports::default();
        let prefs = viewport("Preferences");
        windows.created(prefs, false, Some(7));
        windows.with(prefs, |_| windows.destroyed(prefs));
        assert_eq!(reached(&windows, &[prefs]), [None]);
        windows.created(prefs, false, Some(7));
        windows.with(prefs, |_| windows.created(prefs, false, Some(8)));
        assert_eq!(reached(&windows, &[prefs]), [Some(8)]);
        // The guard can reach the hooks again for the same viewport without waiting on itself.
        let mut inner = None;
        windows.with(prefs, |_| windows.with(prefs, |&h| inner = Some(h)));
        assert_eq!(inner, None);
        assert_eq!(reached(&windows, &[prefs]), [Some(8)]);
    }

    /// A floating panel's frame reports the main window's full-screen state, not its own.
    #[test]
    fn a_floating_panel_frame_reads_the_main_window_full_screen() {
        let prefs = viewport("Preferences");
        let mut raw = egui::RawInput { viewport_id: prefs, ..Default::default() };
        raw.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { fullscreen: Some(true), ..Default::default() });
        raw.viewports.insert(prefs, egui::ViewportInfo { fullscreen: Some(false), ..Default::default() });
        assert!(super::main_window_fullscreen(&raw), "the main window is in full screen");
        raw.viewport_id = egui::ViewportId::ROOT;
        assert!(super::main_window_fullscreen(&raw));
        raw.viewports.clear();
        assert!(!super::main_window_fullscreen(&raw), "no state: not full screen");
    }
}
