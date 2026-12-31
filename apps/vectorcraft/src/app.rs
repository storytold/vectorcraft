#[cfg(all(target_os = "macos", feature = "accessibility", feature = "wgpu"))]
use super::gpu;
use super::nightly_session;
use super::prefs::{save_at_exit, save_tick};
#[cfg(not(target_os = "macos"))]
use super::single_instance;
use super::{App, VectorcraftApp, file_access};
#[cfg(target_os = "macos")]
use super::{mac_apple_events, mac_window, open_documents};
use craft::ui::runtime::env::WindowKey;
use craft::ui::shell::{WindowDialogs, embed};
use vectorcraft_text::{FontWait, FontWaitGuard};
use vectorcraft_ui_egui::application_frame::Phase;
use vectorcraft_ui_egui::dialogs::safe_mode;
#[cfg(feature = "wgpu")]
use vectorcraft_ui_egui::graphics::GraphicsLoss;
use vectorcraft_ui_egui::hang_beacon::{self, BEACON, FrameTime, Stage};

/// The window's frames don't wait for the installed fonts' first scan: type shows in the fonts
/// loaded so far and is laid out again when the scan ends
/// ([`vectorcraft_engine::Session::poll_fonts`]). What writes a document out waits.
fn show_fonts_as_they_load() -> FontWaitGuard {
    FontWait::default().not_waiting().enter()
}

impl eframe::App for App {
    // Each frame runs unconfined: it is the person at the keyboard's. The app confines what the
    // control channel asks for, and the frames carrying input it injected, to the automation roots
    // (`VectorcraftApp::with_automation_roots`), which are in force elsewhere in the process.
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let _timed = BEACON.enter_timed(Stage::Logic);
        let _fonts = show_fonts_as_they_load();
        file_access::unconfined(|| {
            self.logic_frame(ctx, frame);
            embed::logic(ctx, || self.app.close_decision());
        });
        BEACON.enter(Stage::Idle);
    }
    /// Add a native Wayland pen's moves and presses, restore the borderless caption, apply platform
    /// menu and pen input, and hand the frame to the app's raw-input hook while the keyboard user is
    /// unconfined.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Without vsync, a main-window frame starts no sooner than the minimum interval after the
        // last one. eframe runs this hook once per frame, shown or not, before egui reads the input.
        // The frame's time moves on by the wait, and the hang report's frame time starts after it. The
        // time since the last frame, for the same report, ends before it.
        if raw.viewport_id == egui::ViewportId::ROOT {
            if let Some(ms) = self.drawing.started(std::time::Instant::now()) {
                BEACON.drew(ms);
            }
            if let Some(wait) = super::presentation::frame_wait(self.min_frame, self.last_frame_began.map(|t| t.elapsed())) {
                std::thread::sleep(wait);
                raw.time = raw.time.map(|time| time + wait.as_secs_f64());
            }
            self.last_frame_began = Some(std::time::Instant::now());
        }
        let _timed = BEACON.enter_timed(Stage::Input);
        let _fonts = show_fonts_as_they_load();
        self.frame_start = Some(std::time::Instant::now());
        // On native Wayland the compositor moves no pointer for the pen: its moves and presses come
        // from the tablet reader, each move's reading into the pen source before it.
        if let Some(pen) = self.wayland_pen.as_mut() {
            pen.raw_input_hook(ctx, raw);
        }
        // A pen whose tablet driver has Windows Ink turned off moves the mouse cursor: its readings
        // go into the pen source before the frame's moves and presses take them.
        #[cfg(all(windows, not(target_vendor = "win7")))]
        super::windows_tablet::frame(raw);
        // Hidden windows run logic without a UI pass, so track caption focus on the input path too.
        super::window_frame::caption_layout_input(ctx, raw);
        // winit gives the window its caption back when it changes the window's flags (maximize,
        // restore, …): take it off again before the frame is laid out (#1758).
        if let Some(window_frame) = self.window_frame.as_mut() {
            window_frame(super::window_frame::main_window_fullscreen(raw));
        }
        #[cfg(all(target_os = "macos", feature = "wgpu"))]
        self.mac_frame.raw_input(raw);
        #[cfg(not(windows))]
        self.app.raw_input(ctx, raw);
        #[cfg(windows)]
        {
            use super::host_services::CLIPBOARD_KEYS;
            use super::windows_clipboard::{remove_key_receipts, rewrite_text_with_key_receipts};

            let mut receipts = CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.take_native(raw.viewport_id));
            let mut removed = Vec::new();
            super::windows_alt_codes::raw_input_hook(ctx, raw, |index| removed.push(index));
            remove_key_receipts(&mut receipts, &removed);
            rewrite_text_with_key_receipts(raw, &mut receipts, super::windows_symbol_chars::raw_input_hook);
            removed.clear();
            self.app.raw_input_with_removed_keys(ctx, raw, |index| removed.push(index));
            remove_key_receipts(&mut receipts, &removed);
            CLIPBOARD_KEYS.with_borrow_mut(|keys| keys.set_native(raw.viewport_id, receipts));
        }
        file_access::unconfined(|| embed::before_input(ctx, |out| self.app.frame_input(out)));
        #[cfg(windows)]
        {
            vectorcraft_ui_egui::sysclip::clear_shortcut_offers(ctx);
            if let Some(error) = ctx.data_mut(|data| data.remove_temp::<String>(egui::Id::unique("vectorcraft.clipboard.cut_error"))) {
                self.app.status(format!("Couldn't cut to the clipboard: {error}"));
            }
            if let Some(error) = ctx.data_mut(|data| data.remove_temp::<String>(egui::Id::unique("vectorcraft.clipboard.key_error"))) {
                self.app.status(format!("Couldn't paste from the clipboard: {error}"));
            }
        }
        BEACON.enter(Stage::Idle);
    }
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let _timed = BEACON.enter_timed(Stage::Interface);
        let _fonts = show_fonts_as_they_load();
        embed::before_ui(ui.ctx(), frame);
        #[cfg(all(target_os = "macos", feature = "wgpu"))]
        self.mac_frame.before_pass(&mut self.app, ui.ctx(), frame);
        // Without the Application Frame the window has no buttons.
        #[cfg(target_os = "macos")]
        if self.app.frame_phase() != Phase::Off {
            let bar = vectorcraft_ui_egui::chrome::APP_BAR_HEIGHT;
            let inset = mac_window::center_buttons(frame, ui.ctx().zoom_factor(), bar);
            self.app.titlebar_inset = inset.unwrap_or(0.0);
        }
        // macOS converts the frame from sRGB to the display's profile (#2249).
        #[cfg(all(target_os = "macos", feature = "wgpu"))]
        if self.metal_layers {
            super::mac_color_space::tag(ui);
        }
        file_access::unconfined(|| {
            self.app.ui(ui);
            #[cfg(all(target_os = "macos", feature = "wgpu"))]
            self.mac_frame.after_pass(&self.app, ui.ctx());
            if let Some((dir, previous)) = &self.pending_crash_notice {
                let notice = vectorcraft_ui_egui::troubleshooting::earlier_session_error_drawn();
                let drawn = ui.ctx().data_mut(|data| data.remove_temp::<bool>(notice)).unwrap_or(false);
                if drawn && !ui.ctx().will_discard() {
                    super::crash_notice::mark_reported(dir, previous);
                    self.pending_crash_notice = None;
                }
            }
        });
        // Preferences are written when confirmed, not only at exit: a session ended any other way
        // (the system shutting down, the process ended or crashing) used to lose them (#1747).
        let now = std::time::Instant::now();
        if let Some(due) = file_access::unconfined(|| save_tick(&mut self.app, &self.settings, &mut self.unsaved, now)) {
            ui.ctx().request_repaint_after(due.saturating_duration_since(now));
        }
        #[cfg(windows)]
        self.explorer_icons_tick(ui.ctx());
        // The native dialogs the app asked for in this frame show now, over the window, in the
        // interface language.
        let lang = vectorcraft_ui_egui::i18n::current();
        if self.replace_lang != Some(lang) {
            self.replace_lang = Some(lang);
            self.file_panels.set_replace_words(vectorcraft_ui_egui::i18n::replace_words());
        }
        WindowDialogs::of(ui.ctx(), &WindowKey::main()).with(|dialogs| self.file_panels.pump_with(dialogs, Some(&*frame)));
        // The folders the picks chose are saved with the UI state; one the file can't hold (not
        // UTF-8) is left out.
        let mut folders = self.files.last_folders();
        folders.retain(|_, folder| folder.to_str().is_some());
        if folders != self.app.ui.last_folders {
            self.app.ui.last_folders = folders;
        }
        self.end_frame(ui.ctx(), frame);
    }
    /// Nothing while the Application Frame is off, so the desktop shows; else eframe's own color.
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        if self.app.frame_phase() == Phase::Framed {
            egui::Color32::from_rgba_unmultiplied(12, 12, 12, 180).to_normalized_gamma_f32()
        } else {
            [0.0; 4]
        }
    }
    // eframe passes the OpenGL context when its OpenGL renderer is built in (macOS, #11042).
    #[cfg(not(target_os = "macos"))]
    fn on_exit(&mut self) {
        self.exit();
    }
    #[cfg(target_os = "macos")]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.exit();
    }
}

impl App {
    /// The window is closing ([`eframe::App::on_exit`]).
    fn exit(&mut self) {
        #[cfg(target_os = "linux")]
        super::linux_stylus::app_closed();
        // The window is closing: saving and teardown are not timed for the hang report, and a report
        // of a stall the interface came back from is removed.
        let log_dir = super::prefs::log_dir().filter(|_| super::prefs::prefs_enabled());
        super::hang_watch::closing(log_dir.as_deref(), &super::hang_watch::CLOSING, &BEACON);
        // A graphics failure in the first frames ends the window here and starts the app again.
        #[cfg(feature = "wgpu")]
        let started_up = self.frames >= super::gpu::STARTUP_FRAMES;
        #[cfg(not(feature = "wgpu"))]
        let started_up = true;
        file_access::unconfined(|| save_at_exit(&self.ctx, started_up, &self.app, &self.settings, &mut self.unsaved));
        // A ready update installs once the process has exited. The macOS exit below skips
        // dropping the app, so the helper is started here.
        self.app.start_pending_update();
        // Every quit reaches this hook, including a macOS Cmd+Q, which ends the process inside
        // AppKit's terminate before `run_native` returns: the nightly session record is finished
        // here, and the return path after the event loop is then a no-op.
        nightly_session::finish_once();
        #[cfg(all(windows, not(target_vendor = "win7")))]
        super::windows_tablet::stop();
        // Dropping the app can wait for the clipboard handles to let go: the windows leave the
        // screen first (`quit_windows`).
        #[cfg(not(any(target_os = "macos", windows)))]
        super::quit_windows::before_teardown(self.winit_window.as_deref());
        // Plug-ins still loading end before the launch marker does (the macOS exit below skips
        // dropping the app).
        self.app.session.cancel_plugin_loads();
        end_before_teardown(self.frames);
    }
}

impl App {
    /// The frame's times for the hang report, and its last stage ([`hang_beacon::after_frame`]): a
    /// focused, shown window whose windows had input waits for the renderer and the next frame,
    /// which the input asks for at once; any other frame leaves the interface thread idle
    /// (`hang_watch`).
    fn end_frame(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        // A pass egui discards and runs again is not the frame's end: the pass after it is.
        if ctx.will_discard() {
            return;
        }
        if let Some(start) = self.frame_start.take() {
            let work_ms = start.elapsed().as_secs_f32() * 1000.0;
            let previous_total_ms = frame.info().cpu_usage.map(|s| s * 1000.0);
            BEACON.frame(FrameTime { work_ms, previous_total_ms }, self.app.session.documents().len());
            BEACON.read_accessibility(ctx);
        }
        // Hide on macOS hides the window at once, before the window reports losing focus.
        let main_shown = ctx.input(|i| i.focused && i.viewport().minimized != Some(true))
            && self.winit_window.as_ref().is_none_or(|w| w.is_visible() != Some(false));
        // A floating panel or document window with the focus counts as well, with the commands it
        // was sent after its pass, and those its pass sent (`hang_beacon::watch_input`).
        let shown = ctx.input(|i| hang_beacon::shown_window(main_shown, &i.raw.viewports));
        let handed_off = BEACON.take_handed_off();
        let input = BEACON.take_input();
        let stage = match shown {
            Some(id) => ctx.viewport_for(id, |vp| hang_beacon::after_frame(input && !handed_off.contains(&id), true, &vp.commands)),
            None => hang_beacon::after_frame(input, false, &[]),
        };
        self.drawing.ended(stage, shown, std::time::Instant::now());
        BEACON.enter(stage);
    }

    fn logic_frame(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frames = ctx.cumulative_frame_nr();
        #[cfg(target_os = "linux")]
        {
            // Preferences › User Interface › Use Desktop Global Menu Bar (off by default); the command-line
            // option and VECTORCRAFT_IN_WINDOW_MENUS win over it. The in-window bar stays until a host confirms.
            let want_global = !self.in_window_menus && self.app.session.prefs.linux_global_menu;
            if !want_global {
                if self.app.services.native_menu.take().is_some() {
                    ctx.request_repaint();
                }
                self.linux_global_menu_attempted = false;
            } else if self.app.services.native_menu.is_none() && !self.linux_global_menu_attempted {
                self.linux_global_menu_attempted = true;
                let initial = vectorcraft_ui_egui::menus::native::initial_linux_bar(ctx, &mut self.app);
                self.app.services.native_menu = craft::menu::linux::install(ctx, self.winit_window.as_ref(), &initial);
                ctx.request_repaint();
            }
        }
        if let Some(why) = self.graphics_loss.take() {
            // eframe can't give a window a new device: the user saves and starts again.
            self.graphics_lost = self.app.graphics_lost(&why);
            self.app.status(if self.graphics_lost {
                "The graphics device was lost: unsaved changes are kept for Data Recovery. Save your documents and restart VectorCraft"
            } else {
                "The graphics device was lost: save your documents and restart VectorCraft"
            });
        }
        if self.graphics_lost && ctx.input(|i| i.viewport().close_requested()) {
            // The window can't show the Save Changes question: it closes once the files being
            // written are done, and the next launch offers the changes back.
            self.app.close_without_questions();
            return;
        }
        // An app that stays in Safe Mode leaves later launches to start their own app with plug-ins.
        #[cfg(not(target_os = "macos"))]
        if safe_mode::staying_on(&self.app) {
            single_instance::resign();
        }
        // Files from the Finder and the Dock (macOS) or from later launches (#4892) wait while a file
        // dialog is open: what asked for it runs again on its document when it answers. They also
        // wait for the choice about a stopped plug-in, so they open after the plug-ins it loads, as
        // do the command line's files held back for it. Files later launches handed over before the
        // choice ended in Safe Mode open in a new app with plug-ins. They wait while plug-ins load
        // as well, since a plug-in may be what reads them.
        if !self.app.file_dialog_open() && !safe_mode::choosing(&self.app) && !self.app.session.plugins_loading() {
            let held = std::mem::take(&mut self.held_files);
            #[cfg(target_os = "macos")]
            let files = open_documents::take();
            #[cfg(not(target_os = "macos"))]
            let request = single_instance::take_for_frame(safe_mode::staying_on(&self.app), single_instance::launch_with_plug_ins);
            #[cfg(not(target_os = "macos"))]
            let files = request.files;
            #[cfg(target_os = "macos")]
            let bring_forward = !files.is_empty();
            #[cfg(not(target_os = "macos"))]
            let bring_forward = !files.is_empty() || !request.rejected_names.is_empty();
            if bring_forward {
                bring_window_forward(ctx);
            }
            open_files(&mut self.app, held);
            open_files(&mut self.app, files);
            #[cfg(not(target_os = "macos"))]
            report_not_unicode(&mut self.app, &request.rejected_names);
            vectorcraft_ui_egui::start_notices::files_asked(&mut self.app);
        }
        let now = ctx.input(|i| i.time);
        if let Some(w) = &self.winit_window {
            self.display_profile.tick(w, now, self.app.session.prefs.monitor_profile_display, &self.app.display_profile, ctx);
            if let Some(read) = self.screen_density.tick(w, self.app.session.prefs.display_print_size, ctx) {
                self.app.services.screens = read.screens;
                self.app.set_screen_reading(read.main);
                ctx.request_repaint();
            }
        }
        self.app.tick(ctx);
        #[cfg(target_os = "macos")]
        mac_apple_events::answer();
        // A hidden window runs the control channel's commands here, without a UI pass.
        #[cfg(windows)]
        self.explorer_icons_tick(ctx);
        if self.app.quits() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Carries a change of Show App Icon Instead of Artwork in File Explorer to the thumbnail
    /// handler. A run without preferences leaves the user's setting as it is.
    #[cfg(windows)]
    fn explorer_icons_tick(&mut self, ctx: &egui::Context) {
        if !super::prefs::prefs_enabled() {
            return;
        }
        let mut explorer = super::windows_explorer_icons::Registry::default();
        let (on, now) = (self.app.session.prefs.explorer_app_icon, std::time::Instant::now());
        let carried = self.explorer_icons.tick(on, now, &mut explorer);
        if let Some(wait) = self.explorer_icons.retry_in(now) {
            ctx.request_repaint_after(wait);
        }
        if let Err(e) = carried {
            let message = format!("Couldn't change the icons File Explorer shows: {e}");
            log::warn!("{message}");
            // File › Exit's "quit" stays: the status carries it to the window.
            if self.app.ui.status != "quit" {
                self.app.status(message);
            }
        }
    }
}

/// On macOS with accessibility, end the process once the app has saved what it keeps on quitting,
/// before eframe tears the window down (#661). AccessKit then gives the window's content view back
/// its own class, which AppKit's Touch Bar support was observing it under, and AppKit aborts the
/// app as it quits on Macs with a Touch Bar. On a normal quit, only the launch marker is needed
/// after the window, so it is ended here as `main` ends it after the window on other platforms.
/// Not while the window is still starting up (`frames` below [`gpu::STARTUP_FRAMES`]): a graphics
/// failure then starts the app again on another adapter (#651).
#[allow(unused_variables)]
fn end_before_teardown(frames: u64) {
    #[cfg(all(target_os = "macos", feature = "accessibility", feature = "wgpu"))]
    if frames >= gpu::STARTUP_FRAMES {
        safe_mode::end_launch();
        log::info!("quitting");
        log::logger().flush();
        std::process::exit(0);
    }
}

/// Report a loss of the window's graphics device to `loss`. The callback goes through `rs`, so
/// egui-wgpu also knows of the loss and keeps the lost device's surfaces when the window closes,
/// where releasing them panics in wgpu's Vulkan backend (gfx-rs/wgpu#9277, #6374). It marks the loss
/// for the hang report itself, which may be written while the interface thread is stuck.
#[cfg(feature = "wgpu")]
pub(crate) fn watch_device_loss(rs: &eframe::egui_wgpu::RenderState, loss: GraphicsLoss, ctx: egui::Context) {
    rs.set_device_lost_callback(move |reason, msg| {
        BEACON.lose_graphics();
        loss.report(&ctx, format!("{reason:?}: {msg}"));
    });
}

#[cfg(all(test, feature = "wgpu"))]
mod tests {
    use eframe::egui_wgpu::{RenderState, RendererOptions, WgpuConfiguration, WgpuSetupCreateNew};
    use eframe::wgpu;

    use super::*;

    /// A render state on wgpu's noop backend, which needs no graphics hardware.
    fn noop_render_state() -> Result<RenderState, String> {
        let instance_descriptor = wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions { noop: wgpu::NoopBackendOptions::enabled(), ..Default::default() },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        };
        let config = WgpuConfiguration {
            wgpu_setup: WgpuSetupCreateNew { instance_descriptor, ..WgpuSetupCreateNew::without_display_handle() }.into(),
            ..Default::default()
        };
        let instance = pollster::block_on(config.wgpu_setup.new_instance());
        pollster::block_on(RenderState::create(&config, &instance, None, RendererOptions::default())).map_err(|e| e.to_string())
    }

    /// A lost device reaches the app's report and egui-wgpu's own flag, which keeps the window's
    /// surfaces from being released as it closes.
    #[test]
    fn a_lost_graphics_device_is_known_to_the_app_and_the_painter() {
        let (rs, loss) = (noop_render_state().unwrap(), GraphicsLoss::default());
        watch_device_loss(&rs, loss.clone(), egui::Context::default());
        assert!(!rs.is_device_lost() && loss.take().is_none(), "nothing lost yet");
        rs.device.destroy();
        let _ = rs.device.poll(wgpu::PollType::Poll);
        assert!(loss.take().is_some(), "the app hears of the loss");
        assert!(rs.is_device_lost(), "egui-wgpu hears of the loss");
        assert!(BEACON.graphics_lost(), "the hang report hears of the loss before a frame runs");
    }
}

/// Show the window when files are opened from the Finder or the Dock, or handed over by a later
/// launch (#4892): a minimized window comes back and the app takes focus, as a document-based app
/// does (#3769).
pub(crate) fn bring_window_forward(ctx: &egui::Context) {
    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
}

/// Open the command line's `files` now, or, while the choice about a stopped plug-in is up
/// ([`safe_mode::choosing`]) or plug-ins are still loading (a plug-in may be what reads one),
/// return them to open once it is made and they have loaded.
pub(crate) fn open_or_hold(app: &mut VectorcraftApp, files: Vec<String>) -> Vec<String> {
    if safe_mode::choosing(app) || app.session.plugins_loading() {
        return files;
    }
    open_files(app, files);
    Vec::new()
}

/// Open files handed to the app (command line, macOS Finder and Dock, later launches) as documents. A file that
/// can't be opened is reported to the user and on stderr; the others still open.
pub(crate) fn open_files(app: &mut VectorcraftApp, files: Vec<String>) {
    for f in files {
        if let Err(e) = vectorcraft_ui_egui::io::open_reporting(app, &f) {
            eprintln!("vectorcraft: {f}: {e}");
        }
    }
}

/// Why command-line files whose paths are not valid Unicode did not open.
pub(crate) const NOT_UNICODE: &str =
    "a path that is not valid Unicode can't be opened. Rename the file or folder shown with \u{FFFD} and open it again";

/// Report the command-line files whose paths are not valid Unicode (`names`, with U+FFFD in place
/// of what could not be read) as one failed open, so a long list fits one dialog. Each whole path
/// is shown: the part that is not valid Unicode may be a folder's name. An empty list reports
/// nothing.
pub(crate) fn report_not_unicode(app: &mut VectorcraftApp, names: &[String]) {
    if !names.is_empty() {
        vectorcraft_ui_egui::io::report_open_error(app, &names.join(", "), NOT_UNICODE);
    }
}
