//! VectorCraft desktop app.
//!
//! Usage: `vectorcraft [--control <port> --automation-read-root <dir>... --automation-write-root <dir>...]
//! [--in-window-menus] [--new-instance] [--safe-mode] [--present-mode <mode>] [--frame-latency <frames>] [--] [files…]`,
//! `vectorcraft --version`, `vectorcraft --help` (or `-h`)
//!
//! Any other argument starting with '-' (not `-` alone) is an error; after `--`, every argument is
//! a file.
//!
//! Files given while VectorCraft already runs open in that window, unless `--new-instance` is given
//! (Windows and Linux; `single_instance`).
//!
//! `--in-window-menus` (or `VECTORCRAFT_IN_WINDOW_MENUS=1`) keeps the menus inside the window on
//! macOS instead of the macOS menu bar.
//!
//! `--control <port>` (or `VECTORCRAFT_CONTROL_PORT`; a port from 0 to 65535, 0 picking a free
//! one, or the app doesn't start) starts a localhost JSON-lines control server:
//! `{"id":1,"method":"ui.inspect","params":{}}` → `{"id":1,"ok":true,"result":…}`.
//! `--control-token <token>` (or `VECTORCRAFT_CONTROL_TOKEN`) or `--control-token-file <file>`
//! (or `VECTORCRAFT_CONTROL_TOKEN_FILE`) sets the token each connection sends first.
//! See `vectorcraft_ui_egui::control` for the methods. `--automation-read-root` and
//! `--automation-write-root` (or `VECTORCRAFT_AUTOMATION_READ_ROOT` / `_WRITE_ROOT`) name the
//! folders its requests read and write (`vectorcraft_engine::file_access`). Without both, the app
//! doesn't start with a control port, except without either while “Let agents use files outside
//! their folders” is on (`vectorcraft_engine::session_files`). The person at the keyboard isn't
//! confined.
//!
//! `--present-mode` and `--frame-latency` (or `VECTORCRAFT_PRESENT_MODE` / `_FRAME_LATENCY`) change
//! how the window's frames reach the display (`presentation`).
#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod agent_settings;
mod automation_args;
#[cfg(test)]
mod build_channel;
mod build_flavor;
#[cfg(target_os = "linux")]
mod caps_lock;
mod clipboard;
#[cfg(feature = "wgpu")]
mod compositor_gpu;
mod crash_notice;
mod cursor_theme;
mod display_profile;
#[cfg(feature = "wgpu")]
mod gpu;
mod hang_watch;
mod launch_profile;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod linux_malloc;
#[cfg(not(any(target_os = "macos", windows)))]
mod linux_stylus;
mod logging;
#[cfg(target_os = "macos")]
mod mac_apple_events;
#[cfg(all(target_os = "macos", feature = "wgpu"))]
mod mac_color_space;
#[cfg(target_os = "macos")]
mod mac_drag;
#[cfg(target_os = "macos")]
mod mac_fonts;
#[cfg(all(target_os = "macos", feature = "wgpu"))]
mod mac_frame;
mod mac_tablet;
#[cfg(target_os = "macos")]
mod mac_window;
mod nightly_session;
#[cfg(target_os = "macos")]
mod open_documents;
mod prefs_dir;
mod presentation;
mod printing;
mod process_identity;
mod profile_root;
#[cfg(not(any(target_os = "macos", windows)))]
mod quit_windows;
mod screen_density;
#[cfg(any(not(target_os = "macos"), test))]
mod session_end;
#[cfg(not(target_os = "macos"))]
mod single_instance;
#[cfg(windows)]
mod system_fonts;
mod tablet;
#[cfg(not(any(target_os = "macos", windows)))]
mod unix_session_end;
mod window_frame;
mod windows_alt_codes;
#[cfg(windows)]
mod windows_clipboard;
#[cfg(windows)]
mod windows_cores;
#[cfg(windows)]
mod windows_display_size;
#[cfg(any(windows, test))]
mod windows_explorer_icons;
mod windows_input;
#[cfg(any(windows, test))]
mod windows_session_end;
mod windows_stylus;
mod windows_symbol_chars;
mod windows_tablet;
mod windows_wintab;
mod xwayland;

use std::sync::{Arc, Mutex};

use craft::automation::args::{ControlOptions, EnvNames};
use craft::automation::server::{self, Listening};
use craft::dialogs::service::{FilePanels, FileService};
use craft::host::target::{Backend, ShellInfo};
use craft::host::{AppInfo, Wake};
use craft::settings::SharedSettings;
use craft::ui::InstallSpec;
use craft::ui::runtime::env::SystemReader;
use craft::ui::shell::embed;
use craft::window::Prefix;
use craft::window::policy::decide_for;
use craft::window::restore::Store;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::file_access;
use vectorcraft_engine::session_files::SessionFiles;
use vectorcraft_ui_egui::dialogs::safe_mode;
use vectorcraft_ui_egui::graphics::GraphicsLoss;
use vectorcraft_ui_egui::{AppSettings, Services, VectorcraftApp};

mod app;
mod host_services;
mod prefs;

#[cfg(all(test, feature = "wgpu"))]
use app::bring_window_forward;
use app::open_or_hold;
use app::{NOT_UNICODE, report_not_unicode};
use host_services::{file_service, services, start_pen};
use prefs::{log_dir, open_store, prefs_enabled, start_app};

/// The window's size when no saved placement overrides it, and the smallest it may be, in points.
const DEFAULT_SIZE: [f32; 2] = [1440.0, 900.0];
const MIN_SIZE: [f32; 2] = [800.0, 500.0];

/// Apply the saved main-window placement before the first frame. On a first launch the
/// framework maximizes the window when its default size would not fit the current screen. `monitors` are the ones the
/// window system lists for placement.
fn restore_main_window(
    window: &winit::window::Window,
    monitors: &[craft::behavior::Monitor],
    store: &Store,
    legacy: Option<vectorcraft_ui_egui::state::LegacyWindow>,
    wayland: bool,
) {
    use winit::dpi::LogicalSize;

    let home = home_monitor(window, monitors);
    let plan = restore_plan(window.scale_factor() as f32, monitors, home, store, legacy, wayland, craft::host::target::Os::current());
    if let Some(position) = plan.position {
        window.set_outer_position(position);
    }
    let [width, height] = plan.size;
    let _ = window.request_inner_size(LogicalSize::new(width, height));
    if plan.maximized {
        window.set_maximized(true);
    }
}

/// What [`restore_main_window`] does to the opened window, in this order: move it to `position` when one is known,
/// give it `size` in points, then maximize it when `maximized` is set.
#[derive(Debug)]
struct RestorePlan {
    position: Option<winit::dpi::Position>,
    size: [f32; 2],
    maximized: bool,
}

/// The main window's saved placement, else the one an earlier version saved (`legacy`, read at the window's `scale`),
/// else the defaults, fitted to `monitors` with `home` as the display the window opened on. The position is in the
/// space the window system on `os` moves windows in.
fn restore_plan(
    scale: f32,
    monitors: &[craft::behavior::Monitor],
    home: Option<usize>,
    store: &Store,
    legacy: Option<vectorcraft_ui_egui::state::LegacyWindow>,
    wayland: bool,
    os: craft::host::target::Os,
) -> RestorePlan {
    use craft::behavior::placement::{Defaults, Placement, place};

    let defaults = Defaults::new(DEFAULT_SIZE, MIN_SIZE).with_no_position(wayland);
    let saved = store.get(craft::window::restore::MAIN).or_else(|| {
        let old = legacy?;
        let mut placement = Placement::new(old.size, scale);
        placement.position_px = old.pos;
        placement.maximized = old.maximized;
        placement.repaired()
    });
    let placement = place(saved.as_ref(), monitors, home, &defaults);
    RestorePlan { position: outer_position(&placement, os), size: placement.normal.size, maximized: placement.maximized }
}

/// The saved outer top-left corner of `placement` in the space the window system on `os` moves windows in: desktop
/// points on macOS, desktop pixels elsewhere. `None` when no position is saved, or when the framework gives the
/// position in a space this version does not know, which is logged.
fn outer_position(placement: &craft::behavior::placement::Placement, os: craft::host::target::Os) -> Option<winit::dpi::Position> {
    use craft::behavior::placement::OuterPosition;
    use winit::dpi::{LogicalPosition, PhysicalPosition};

    match placement.outer_position(os)? {
        OuterPosition::Points([x, y]) => Some(LogicalPosition::new(x, y).into()),
        OuterPosition::Pixels([x, y]) => Some(PhysicalPosition::new(x, y).into()),
        other => {
            log::warn!("the saved window position {other:?} is in a space this version cannot move windows in");
            None
        }
    }
}

/// The index in `monitors` of the monitor showing `window`, else of the primary one, matched by its top-left pixel.
/// `None` when neither is listed, or when winit stops on a display that went away while it was read (Windows).
fn home_monitor(window: &winit::window::Window, monitors: &[craft::behavior::Monitor]) -> Option<usize> {
    let corner = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        window.current_monitor().or_else(|| window.primary_monitor()).map(|monitor| monitor.position())
    }));
    let corner = corner.map_err(|_| log::debug!("a display went away while the window's monitor was read")).ok().flatten()?;
    monitors.iter().position(|monitor| monitor.pos_px == [corner.x, corner.y])
}

/// The window, Dock, taskbar and app-switcher icon (`assets/app-icon/`, see its README). macOS gets
/// the version with Apple's transparent margin; elsewhere the full-bleed tile. The app ID matches
/// `packaging/linux/ai.storyteller.vectorcraft.desktop` so Wayland docks find the launcher icon.
fn app_icon() -> egui::IconData {
    #[cfg(target_os = "macos")]
    let png: &[u8] = include_bytes!("../../../assets/app-icon/vectorcraft-macos-512.png");
    #[cfg(not(target_os = "macos"))]
    let png: &[u8] = include_bytes!("../../../assets/app-icon/hicolor/256x256/apps/ai.storyteller.vectorcraft.png");
    eframe::icon_data::from_png_bytes(png).unwrap_or_default()
}

/// Windows shows a window's big icon (`ICON_BIG`) in the taskbar and Alt+Tab; eframe sets only the
/// small one (the title bar's), so the taskbar showed a generic icon. Set the big one too.
#[cfg(windows)]
fn set_taskbar_icon(w: &winit::window::Window) {
    use winit::platform::windows::WindowExtWindows as _;
    let icon = app_icon();
    // An icon that can't be made leaves the generic one: nothing else depends on it.
    if let Ok(i) = winit::window::Icon::from_rgba(icon.rgba, icon.width, icon.height) {
        w.set_taskbar_icon(Some(i));
    }
}

/// Tells that the app started again on the OpenGL renderer `gl`, and names it for Help › About.
#[cfg(all(target_os = "macos", feature = "wgpu"))]
fn tell_opengl_start(app: &mut VectorcraftApp, gl: &eframe::glow::Context) {
    use eframe::glow::HasContext as _;
    let version = gl.version();
    let summary = format!("OpenGL {}.{} ({})", version.major, version.minor, version.vendor_info.trim());
    log::info!("rendering with {summary}");
    app.status_first(format!(
        "Metal found no graphics processor that could show the window, so VectorCraft started again with {summary}. Showing it through Metal needs a graphics processor that supports Metal"
    ));
    app.graphics_adapter = Some(summary);
}

/// Tells why the app started on `summary` instead of the graphics it tries first: no graphics processor could show the
/// window (`software`), the ones in `skipped` could not, or the last start ended in `crash`. `chosen_gpu` says whether
/// the user chose the processor.
#[cfg(feature = "wgpu")]
fn tell_graphics_start(app: &mut VectorcraftApp, summary: &str, software: bool, skipped: &[String], chosen_gpu: bool, crash: Option<&gpu::Crash>) {
    let notice = if software {
        // No graphics processor could show the window, so Mesa draws it on the CPU (#2654).
        format!(
            "No graphics processor could show the window, so VectorCraft started again on {summary}, which draws on the CPU and is slower. Showing it on the graphics processor needs a driver with {}",
            gpu::NEEDS
        )
    } else if !skipped.is_empty() {
        // A processor chosen in Settings can be the one that can't show the window.
        if chosen_gpu {
            format!(
                "The graphics processor tried first couldn't show the window, so VectorCraft started again on {summary} (Settings › Performance › Graphics Processor › Automatic uses the one that drives your display)"
            )
        } else {
            format!("The graphics processor tried first couldn't show the window, so VectorCraft started again on {summary}")
        }
    } else {
        match crash {
            Some(gpu::Crash::Adapter { name, .. }) => format!(
                "The last start of VectorCraft ended on {name} before its window appeared, so it started on {summary}. To try that graphics processor again, change Preferences › Performance › Graphics Processor or start with WGPU_BACKEND set"
            ),
            Some(gpu::Crash::Listing) => format!(
                "The last start of VectorCraft ended while it listed the graphics processors, so it started on {summary} with OpenGL alone. To try the other graphics backends again, change Preferences › Performance › Graphics Processor or start with WGPU_BACKEND set"
            ),
            None => return,
        }
    };
    app.status_first(notice);
}

/// "name (backend, kind)" of the adapter the window renders with, for Help › About and bug reports.
#[cfg(feature = "wgpu")]
fn adapter_summary(info: &eframe::wgpu::AdapterInfo) -> String {
    format!("{} ({:?}, {:?})", info.name.trim(), info.backend, info.device_type)
}

/// The window's options: the app draws the title bar when `custom_titlebar`, else the desktop does.
fn native_options(custom_titlebar: bool, windows: bool) -> eframe::NativeOptions {
    eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(vectorcraft_ui_egui::os_window::name())
            .with_inner_size(DEFAULT_SIZE)
            .with_min_inner_size(MIN_SIZE)
            .with_drag_and_drop(true)
            .with_decorations(!custom_titlebar)
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false)
            .with_icon(app_icon())
            .with_app_id(vectorcraft_ui_egui::os_window::app_id()),
        // A nightly keeps its own window state in its private profile; a stable build lets eframe
        // keep it where it always did.
        persistence_path: nightly_window_state(),
        clipboard_shortcuts: !windows,
        ..Default::default()
    }
}

/// Where eframe keeps its own saved state, if its persistence feature is ever on: a folder of its
/// own inside the nightly profile ([`nightly_root`]), never the file craft's window placement is in
/// (`<profile>/window.json`, which eframe would treat as a folder) and never the stable app's.
fn nightly_window_state() -> Option<std::path::PathBuf> {
    nightly_root().map(|root| root.join("eframe"))
}

/// The saved window placement (the framework's `window.json`): beside the preferences
/// ([`prefs::placement_store`]), or inside a nightly's private profile so the two channels never
/// move each other's windows.
fn placement_store() -> Store {
    match nightly_root() {
        Some(root) => Store::at(&root.join(craft::window::restore::FILE_NAME)),
        None => prefs::placement_store(),
    }
}

/// This launch's private Nightly profile, when it is one.
fn nightly_root() -> Option<&'static std::path::Path> {
    launch_profile::current().root()
}

struct App {
    app: Box<VectorcraftApp>,
    /// The window's egui context, for the exit hook, which eframe gives none
    /// ([`prefs::save_at_exit`]).
    ctx: egui::Context,
    /// The crash log entries the launch notice is about, with the log folder, until the status bar
    /// has drawn the notice first in its message. Then they are marked reported (`crash_notice::mark_reported`).
    pending_crash_notice: Option<(std::path::PathBuf, crash_notice::Previous)>,
    /// The preferences, written through [`prefs::save_tick`] and on exit.
    settings: SharedSettings<AppSettings>,
    /// Reports preferences that can't be saved.
    unsaved: prefs::Unsaved,
    /// The file service the host's `Files` is, kept for the folders its picks chose.
    files: Arc<FileService>,
    /// Shows the native dialogs the file service was asked for.
    file_panels: FilePanels,
    /// The interface language the Replace question of [`Self::file_panels`] is worded in.
    replace_lang: Option<vectorcraft_ui_egui::i18n::Lang>,
    /// Keeps the control server running while the app does.
    _control_server: Option<Listening>,
    /// Reported by wgpu when the window's graphics device is lost (a driver reset).
    graphics_loss: GraphicsLoss,
    /// The graphics device was lost and the unsaved changes are kept for Data Recovery.
    graphics_lost: bool,
    /// Frames the UI has run (see [`end_before_teardown`]).
    frames: u64,
    /// Keeps the custom title bar's window borderless (Windows, #1758).
    window_frame: Option<window_frame::WindowFrameFn>,
    /// The main window; used to read and set maximized state the UI layer does not see on Linux (#3635),
    /// and to take the window off screen on quit before the clipboard handles let go (`quit_windows`).
    winit_window: Option<std::sync::Arc<winit::window::Window>>,
    /// The command line's files, held back until the choice about a stopped plug-in is made.
    held_files: Vec<String>,
    /// Reads the profile of the display that shows the main window, for the canvas.
    display_profile: display_profile::Reader,
    /// Measures the density of the display that shows the main window, for Display Print Size at
    /// 100% Zoom.
    screen_density: screen_density::Tracker,
    /// Carries Show App Icon Instead of Artwork in File Explorer to the thumbnail handler.
    #[cfg(windows)]
    explorer_icons: windows_explorer_icons::Mirror,
    /// When this frame's input hook started, for the hang report's frame times (`hang_watch`).
    frame_start: Option<std::time::Instant>,
    /// Times the drawing after a frame with input, for the hang report (`hang_watch`).
    drawing: vectorcraft_ui_egui::hang_beacon::Drawing,
    /// The shortest time between the starts of two frames, while the window presents without vsync
    /// ([`presentation::min_frame_interval`]).
    min_frame: Option<std::time::Duration>,
    /// When the last frame started, after its wait for [`Self::min_frame`].
    last_frame_began: Option<std::time::Instant>,
    /// The pen of a native Wayland main window, whose moves and presses the input hook adds to the
    /// frame ([`tablet::WaylandPen`]); `None` for any other window.
    wayland_pen: Option<tablet::WaylandPen>,
    /// Keeps the canvas told of Caps Lock on native Wayland while the app runs ([`caps_lock::watch`]).
    #[cfg(target_os = "linux")]
    _caps_lock: Option<craft::window::CapsLockWatch>,
    /// wgpu draws the window on Metal layers, which [`mac_color_space::tag`] tags; the OpenGL
    /// renderer of a start with no Metal adapter has none (#11042).
    #[cfg(all(target_os = "macos", feature = "wgpu"))]
    metal_layers: bool,
    /// The main window over the desktop while Window › Application Frame is off.
    #[cfg(all(target_os = "macos", feature = "wgpu"))]
    mac_frame: mac_frame::MacFrame,
}

/// `vectorcraft --help`. Headless work (convert, run, MCP) is `vectorcraft-cli`'s.
const USAGE: &str = "\
Usage: vectorcraft [options] [files…]

Opens the VectorCraft desktop app with the given files.

Options:
  --control <port>               Start the localhost JSON-lines control server on <port>
                                 (or VECTORCRAFT_CONTROL_PORT); needs both
                                 --automation-read-root and --automation-write-root,
                                 or neither while Preferences › AI Integrations lets
                                 agents use files outside their folders
  --control-token <token>        The token control connections send first
                                 (or VECTORCRAFT_CONTROL_TOKEN)
  --control-token-file <file>    Read that token from <file>
                                 (or VECTORCRAFT_CONTROL_TOKEN_FILE)
  --automation-read-root <dir>   A folder control requests may open files from
                                 (may be given more than once)
  --automation-write-root <dir>  A folder control requests may save files to
                                 (may be given more than once)
  --in-window-menus              Keep the menus inside the window on macOS
                                 (or VECTORCRAFT_IN_WINDOW_MENUS=1)
  --new-instance                 Open the files in a new window even when VectorCraft
                                 already runs (Windows and Linux)
  --safe-mode                    Start without plug-ins: none loads or runs until
                                 VectorCraft starts normally (Help › Safe Mode); the
                                 files open in a new window, as with --new-instance
  --present-mode <mode>          How frames reach the display: fifo (vsync),
                                 autovsync (the default; relaxed vsync where the
                                 driver offers it) or novsync
                                 (or VECTORCRAFT_PRESENT_MODE)
  --frame-latency <frames>       Frames the display may queue, 1 to 3 (the default
                                 is 1) (or VECTORCRAFT_FRAME_LATENCY); with either
                                 one set, the files open in a new window, as with
                                 --new-instance
  --version                     Print the version and exit
  -h, --help                     Print this help and exit
  --                             Treat every argument after it as a file

Any other argument starting with '-' is an error.

Without a window (converting, scripting, the MCP server), use vectorcraft-cli:
  vectorcraft-cli --help
";

/// The command line's options other than the automation roots and the control port.
struct CommandLine {
    files: Vec<String>,
    in_window_menus: bool,
    new_instance: bool,
    /// `--safe-mode`: no plug-in loads or runs in this launch.
    safe_mode: bool,
    /// Files whose paths are not valid Unicode, as text with U+FFFD in place of what could not be
    /// read. The app cannot open them by that path, so it reports them instead.
    not_unicode: Vec<String>,
}

/// The arguments as text for the option readers. An argument that is not valid Unicode is handed
/// on with U+FFFD in place of the bytes that could not be read, and kept in `not_unicode` until the
/// reader takes it, so the reader can tell it from a name that really contains U+FFFD.
struct TextArgs<I> {
    args: I,
    not_unicode: Option<String>,
}

impl<I: Iterator<Item = std::ffi::OsString>> Iterator for TextArgs<I> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        let arg = self.args.next()?;
        Some(arg.into_string().unwrap_or_else(|arg| {
            let text = arg.to_string_lossy().into_owned();
            self.not_unicode = Some(text.clone());
            text
        }))
    }
}

/// Reads the arguments after the program name. The automation roots, the control port and the
/// presentation overrides (with `VECTORCRAFT_PRESENT_MODE` and `VECTORCRAFT_FRAME_LATENCY` filling
/// what the flags leave unset) go into `roots_args`, `control` and `presentation`. `Err` is the exit code
/// when the process ends here: `--version` and `--help` print and succeed; a bad automation or
/// presentation option, an unknown option, or an option or option value that is not valid Unicode
/// prints an error and fails. A file whose name is not valid Unicode goes to `not_unicode`.
fn read_command_line(
    args: impl Iterator<Item = std::ffi::OsString>,
    control: &mut automation_args::ControlArg,
    roots_args: &mut automation_args::AutomationArgs,
    presentation: &mut presentation::Overrides,
) -> Result<CommandLine, std::process::ExitCode> {
    use std::io::Write as _;

    let mut args = TextArgs { args, not_unicode: None };
    let mut files = Vec::new();
    let mut not_unicode = Vec::new();
    let mut in_window_menus = std::env::var_os("VECTORCRAFT_IN_WINDOW_MENUS").is_some_and(|v| !v.is_empty() && v != "0");
    let mut new_instance = false;
    let mut safe_mode = false;
    let mut unknown = None;
    while let Some(a) = args.next() {
        if args.not_unicode.take().is_some() {
            // A name the app can't hold as text is a file it can't open. One that starts with '-'
            // would be read as an option (`--automation-read-root=<folder>` included).
            if a.starts_with('-') && a != "-" {
                if let Some((option, _)) = a.split_once('=') {
                    // Either part may contain invalid Unicode. Show only the option name because
                    // the value may be a token.
                    let _ = writeln!(std::io::stderr(), "vectorcraft: {option} or its value is not valid Unicode");
                } else {
                    let _ = writeln!(std::io::stderr(), "vectorcraft: {a} is not valid Unicode; put -- before a file whose name starts with '-'");
                }
                return Err(std::process::ExitCode::FAILURE);
            }
            not_unicode.push(a);
            continue;
        }
        // After `--`, every argument is a file, even one whose name starts with '-'.
        if a == "--" {
            while let Some(file) = args.next() {
                if args.not_unicode.take().is_some() { not_unicode.push(file) } else { files.push(file) }
            }
            break;
        }
        let consumed = roots_args
            .consume(&a, &mut args)
            .and_then(|root| if root { Ok(true) } else { control.consume(&a, &mut args) })
            .and_then(|taken| if taken { Ok(true) } else { presentation.consume(&a, &mut args) });
        if args.not_unicode.take().is_some() {
            // Report only the option name because the value may be a token.
            let _ = writeln!(std::io::stderr(), "vectorcraft: the value of {a} is not valid Unicode");
            return Err(std::process::ExitCode::FAILURE);
        }
        match consumed {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => {
                eprintln!("vectorcraft: {e}");
                return Err(std::process::ExitCode::FAILURE);
            }
        }
        match a.as_str() {
            "--in-window-menus" => in_window_menus = true,
            "--new-instance" => new_instance = true,
            "--safe-mode" => safe_mode = true,
            "--version" => {
                // A nightly says what it is, like the early answer; a stable build's line is unchanged.
                let line = match build_flavor::COMPILED {
                    build_flavor::BuildFlavor::Stable => format!("vectorcraft {}\n", vectorcraft_ui_egui::os_window::version()),
                    build_flavor::BuildFlavor::NightlyV1 => {
                        format!("VectorCraft {}\n", build_flavor::version(build_flavor::COMPILED, vectorcraft_ui_egui::os_window::version()))
                    }
                };
                let _ = std::io::Write::write_all(&mut std::io::stdout(), line.as_bytes());
                return Err(std::process::ExitCode::SUCCESS);
            }
            // Before anything starts, like `--version`: from a terminal or an agent's shell the app
            // used to open (or hang without a display) instead (#2110).
            "--help" | "-h" => {
                // Not `print!`, which panics when standard output is closed (`| head -0`):
                // there is nothing left to tell then.
                let _ = std::io::Write::write_all(&mut std::io::stdout(), USAGE.as_bytes());
                return Err(std::process::ExitCode::SUCCESS);
            }
            // The process serial number older macOS versions pass to an app the Finder starts.
            #[cfg(target_os = "macos")]
            _ if a.starts_with("-psn_") => {}
            // An option this version doesn't know (a typo such as `--safe-mod`) is an error, not a
            // file to open. Reported after the loop, so a later `--help` or `--version` still wins.
            _ if a.starts_with('-') && a != "-" => {
                unknown.get_or_insert(a);
            }
            _ => files.push(a),
        }
    }
    if let Some(a) = unknown {
        eprintln!("vectorcraft: unknown option {a}; see vectorcraft --help, or put -- before a file whose name starts with '-'");
        return Err(std::process::ExitCode::FAILURE);
    }
    // After the arguments: the flags, `--version` and `--help` win over a bad environment value.
    match presentation.with_env(std::env::var_os("VECTORCRAFT_PRESENT_MODE"), std::env::var_os("VECTORCRAFT_FRAME_LATENCY")) {
        Ok(overrides) => *presentation = overrides,
        Err(e) => {
            eprintln!("vectorcraft: {e}");
            return Err(std::process::ExitCode::FAILURE);
        }
    }
    for name in &not_unicode {
        let _ = writeln!(std::io::stderr(), "vectorcraft: {name}: {NOT_UNICODE}");
    }
    Ok(CommandLine { files, in_window_menus, new_instance, safe_mode, not_unicode })
}

/// Whether the window opens through XWayland, for Linux Display Server `pref` (`main`).
#[cfg(target_os = "linux")]
fn opens_through_xwayland(pref: Option<&str>) -> bool {
    use xwayland::Choice;
    let choice = xwayland::choose(pref, |name| std::env::var_os(name), xwayland::pen_attached);
    // On native Wayland a pen reaches the window only through the compositor's tablet protocol,
    // when a pen is attached and the compositor offers it (`tablet::wayland_reader_wanted`), so the
    // log says why the window stays there. The tablet reader logs whether it started.
    match &choice {
        Choice::NotWayland | Choice::Chosen | Choice::Pen(_) => {}
        Choice::NoXDisplay { x11: true } => {
            log::warn!("Linux Display Server is X11, but there is no X display (DISPLAY is unset): opening the window on Wayland")
        }
        Choice::NoXDisplay { x11: false } => log::info!(
            "opening the window on Wayland, where an attached pen is read through the compositor's tablet protocol if the compositor offers it: there is no X display (DISPLAY is unset) to open it through XWayland"
        ),
        Choice::NativeWayland => log::info!(
            "VECTORCRAFT_NATIVE_WAYLAND is set: opening the window on Wayland, where an attached pen is read through the compositor's tablet protocol if the compositor offers it"
        ),
        Choice::NoPen => log::info!("no pen in /proc/bus/input/devices: opening the window on Wayland"),
        Choice::NoDeviceList(e) => log::warn!("can't look for a pen ({e}): opening the window on Wayland, where a pen does not reach it"),
    }
    if !choice.xwayland() {
        return false;
    }
    if !xwayland::x11_libraries_found() {
        if let Choice::Pen(name) = &choice {
            log::warn!(
                "pen found ({name}), but the X11 libraries aren't all installed: opening the window on Wayland, where the pen is read through the compositor's tablet protocol if the compositor offers it"
            );
        } else {
            log::warn!("Linux Display Server is X11, but the X11 libraries aren't all installed: opening the window on Wayland");
        }
        return false;
    }
    if let Choice::Pen(name) = &choice {
        log::info!("pen found ({name}): opening the window through XWayland, where the pen works (VECTORCRAFT_NATIVE_WAYLAND=1 keeps Wayland)");
    } else {
        log::info!("opening the window through XWayland (Preferences › User Interface › Linux Display Server)");
    }
    true
}

/// The docking runtime needs the backend the desktop window is opened on.
fn desktop_shell_info(detected: Backend, forced_to_x11: bool) -> ShellInfo {
    let backend = if forced_to_x11 { Backend::X11 } else { detected };
    ShellInfo::current().backend(backend)
}

/// The UI runtime's install spec for the main window: the app's id, and every `http`, `https` or `mailto` link the
/// app asks to open (Help menu, About, credits, the updater, an object's URL) handed to `open_link`, which is
/// [`host_services::open_link`] in the app.
///
/// The interface follows `system` for reduced motion, the text caret's blink and, with Contrast: System, contrast.
fn main_window_spec(
    shell_info: ShellInfo,
    windows: Arc<dyn craft::window::system::WindowSystem>,
    system: SystemReader,
    open_link: impl Fn(&str) -> Result<(), String> + Send + Sync + 'static,
) -> InstallSpec {
    InstallSpec::new(shell_info, windows).system(system).app_id(vectorcraft_ui_egui::os_window::app_id()).open_links(open_link)
}

/// The nightly channel this build is, as a string for the log.
fn channel_name() -> &'static str {
    match build_flavor::COMPILED {
        build_flavor::BuildFlavor::Stable => "stable",
        build_flavor::BuildFlavor::NightlyV1 => launch_profile::VERSION,
    }
}

/// Says why a nightly launch was refused, then exits 2. A window could not have shown it yet: this
/// app has no message box of its own before eframe starts (its dialogs are egui windows), so the
/// text goes to standard error, which a Launcher launch records.
fn report_launch_profile_error(error: &str) {
    eprintln!("VectorCraft launch profile: {error}");
}

fn write_nightly_version() {
    use std::io::Write as _;
    let line = format!("VectorCraft {}\n", build_flavor::version(build_flavor::COMPILED, env!("VECTORCRAFT_BUILT_VERSION")));
    let _ = std::io::stdout().write_all(line.as_bytes());
}

/// Selects the immutable launch profile before any startup service or side effect, and returns the
/// arguments the rest of `main` reads. `None` means the process ends here (`--version` answered).
fn prepare_launch() -> Option<Vec<std::ffi::OsString>> {
    // The launch profile is decided before the logger, updates, fonts or any saved state.
    let argv: Vec<_> = std::env::args_os().skip(1).collect();
    // A plain nightly version query does not even need the OS home/data root to resolve.
    if build_flavor::COMPILED == build_flavor::BuildFlavor::NightlyV1 && build_flavor::version_query(&argv) {
        write_nightly_version();
        return None;
    }
    let early = launch_profile::prepare_launch(build_flavor::COMPILED, argv).unwrap_or_else(|error| {
        report_launch_profile_error(&error.to_string());
        std::process::exit(2)
    });
    // A launcher version query also exits before process identity, IPC or any window.
    // `craft_nightly::prepare_launch` skips root preparation for version queries.
    // A stable build leaves the answer to `read_command_line`, exactly as before.
    if build_flavor::COMPILED == build_flavor::BuildFlavor::NightlyV1 && early.is_version_query() {
        write_nightly_version();
        return None;
    }
    let nightly = early.profile.is_nightly();
    let identity =
        if nightly { vectorcraft_ui_egui::os_window::LaunchIdentity::NightlyV1 } else { vectorcraft_ui_egui::os_window::LaunchIdentity::Stable };
    // Every data path follows the selected profile from here on: settings, logs, recovery, the
    // user's libraries, plug-ins, caches and the single-instance record.
    let install = launch_profile::current()
        .root()
        .map_or(Ok(()), |root| prefs_dir::profile::install_data_root(root.to_path_buf()))
        .and_then(|()| vectorcraft_ui_egui::os_window::select_identity(identity));
    if let Err(error) = install {
        report_launch_profile_error(&error);
        std::process::exit(2);
    }
    if let Err(error) = vectorcraft_ui_egui::os_window::set_version(env!("VECTORCRAFT_BUILT_VERSION")) {
        report_launch_profile_error(&error);
        std::process::exit(2);
    }
    // A nightly's taskbar identity, before the first window: otherwise Windows groups it with the
    // stable app and the Launcher's own entry.
    if let Err(error) =
        process_identity::initialize(nightly, vectorcraft_ui_egui::os_window::id_for(vectorcraft_ui_egui::os_window::LaunchIdentity::NightlyV1))
    {
        report_launch_profile_error(&error.to_string());
        // The window's identity, not the profile, failed: main's own failure status (1).
        std::process::exit(1);
    }
    Some(early.passthrough_args)
}

/// Agents in the open window (`vectorcraft_ui_egui::agents`): while the person lets agents use
/// VectorCraft (“Let AI agents use this window”, or with the `AI-MCP` flag the ArtCraft Launcher's switch), the window serves agents on loopback and publishes the connection in its
/// settings folder, where `vectorcraft-cli mcp` finds it. A connection file a crashed run left is
/// removed first. With `--control` (`control_port`, served by `launched`) that channel serves the
/// whole run and the link stays off. A nightly and a run without preferences have no link.
fn agents_link(ctx: &egui::Context, control_port: Option<u16>, launched: Option<&Listening>) -> Option<vectorcraft_ui_egui::agents::Agents> {
    use craft::automation::agents::{AgentSwitch, remove_stale_connection};
    use vectorcraft_ui_egui::agents::{Agents, LAUNCHER_APP_ID, ReloadFn, SaveFn, SaveOutsideFn};
    let dir = prefs_dir::prefs_dir()?;
    remove_stale_connection(&dir);
    let switch = AgentSwitch::watch(LAUNCHER_APP_ID, {
        let ctx = ctx.clone();
        move || ctx.request_repaint()
    });
    let save_dir = dir.clone();
    let save: SaveFn = Box::new(move |settings, connect_agents| {
        agent_settings::write_settings(&save_dir, settings, connect_agents)
            .map_err(|e| format!("couldn't save the agent settings in {}: {e}", save_dir.display()))
    });
    let version = format!("VectorCraft {}", env!("VECTORCRAFT_BUILT_VERSION"));
    // Settings and consent from one read of the file, read again whenever another window saves, so
    // a revoke there stops this window's link too.
    let ((settings, connect_agents), reload) = agent_settings::read_and_follow(&dir);
    let reload: ReloadFn = Box::new(reload);
    let outside = std::rc::Rc::new(agent_settings::Follow::new(&dir, agent_settings::FILE_ACCESS_FILE, agent_settings::files_outside_folders));
    let (save_dir, saved) = (dir.clone(), std::rc::Rc::clone(&outside));
    let save_outside: SaveOutsideFn = Box::new(move |on| {
        agent_settings::write_files_outside_folders(&save_dir, on)
            .map(|()| saved.read_again())
            .map_err(|e| format!("couldn't save the agent settings in {}: {e}", save_dir.display()))
    });
    let saved_dir = dir.clone();
    let agents = Agents::new(Some(dir), version, switch, settings, save)
        .with_connect_agents(connect_agents)
        .with_reload(reload)
        .with_files_outside_folders(outside.last(), save_outside, Box::new(move || outside.changed()), move || {
            agent_settings::files_outside_folders(&saved_dir)
        });
    // The port it listens on (the one the system picked for `--control 0`), none when it couldn't.
    Some(if control_port.is_some() { agents.launched_with_control(launched.map(|l| l.addr.port())) } else { agents })
}

/// The control channel's port, and the token's notice with the token itself.
type ControlChannel = (Option<u16>, Option<(String, String)>);

/// Port and token of the control channel, and the files its requests may use when it has a port, or the message to print.
/// A nightly is started by the Launcher, never by an agent, so the channel and its inherited environment stay off: no
/// token file is read and nothing listens.
fn control_channel(
    control: &automation_args::ControlArg,
    roots: &automation_args::AutomationArgs,
    nightly: bool,
) -> Result<(ControlChannel, Option<SessionFiles>), String> {
    if nightly {
        if control.options().port.is_some() || std::env::var_os("VECTORCRAFT_CONTROL_PORT").is_some() {
            eprintln!("vectorcraft: the control channel is off in a nightly build");
        }
        return Ok(((None, None), None));
    }
    let options = ControlOptions::resolve(control.options(), &EnvNames::for_app("VECTORCRAFT")).map_err(|e| e.to_string())?;
    // Before the token: a start that is refused creates no token file.
    let files = options.port.map(|port| roots.files(port, agent_settings::any_file_is_on)).transpose()?;
    Ok((token_of(&options)?, files))
}

/// The roots of control requests that may use `files` in `app`: for any file, those that end with `app`'s setting.
fn control_roots(app: &VectorcraftApp, files: &SessionFiles) -> Arc<file_access::AutomationRoots> {
    match files {
        SessionFiles::Folders(roots) => Arc::clone(roots),
        SessionFiles::Any => app.any_file_roots(),
    }
}

/// Keeps what the control channel does in `app` to `files`; `None`: nothing listens.
fn confine_control(app: &mut VectorcraftApp, files: Option<&SessionFiles>) {
    let Some(roots) = files.map(|files| control_roots(app, files)) else { return };
    // Everywhere the app doesn't say whose work it is (worker threads), the roots hold: unconfined is
    // only what the person at the keyboard does.
    file_access::confine_process(Arc::clone(&roots));
    log::info!("control channel confined to the automation roots: {}", roots.describe());
    app.set_automation_roots(Some(roots));
}

/// The port of `options` and, with a port, the token that every connection sends first: the one given or a new one.
fn token_of(options: &ControlOptions) -> Result<ControlChannel, String> {
    let port = options.port;
    // Read before the window opens: a token file that can't be read keeps the app from starting
    // rather than leaving the channel open without one.
    let token = port.map(|_| options.server_token()).transpose().map_err(|e| e.to_string())?;
    Ok((port, token.map(|token| (options.token_notice(&token), token))))
}

/// The library folders next to the preferences, each named by `folder`, and the library panels that show them.
fn attach_libraries(app: &mut VectorcraftApp, folder: &impl Fn(&str) -> Option<String>) {
    // User Defined swatch, graphic style, symbol and brush libraries live next to the preferences.
    app.session.swatch_libraries.set_user_dir(folder("Swatches"));
    app.session.style_libraries.set_user_dir(folder("Graphic Styles"));
    app.session.symbol_libraries.set_user_dir(folder("Symbols"));
    app.session.brush_libraries.set_user_dir(folder("Brushes"));
    app.session.material_library_dir = folder("Materials");
    // With the User Defined libraries listed, the persistent library panels reopen.
    vectorcraft_ui_egui::panels::library_panel::restore(app);
    // So do the Libraries panel's libraries; runs without preferences (agents' test
    // runs) keep theirs for the session only, never touching the user's.
    if prefs_enabled() {
        app.session.libraries.set_dir(folder("Libraries"));
    }
}

/// A nightly's own session record: whether the previous session did not finish normally, to be
/// reported once the window is up. This session is cleared only on a controlled return (`on_exit`,
/// or the code after the event loop). Stable keeps no record.
fn previous_nightly_session_was_unclean(nightly: bool) -> bool {
    if !nightly {
        return false;
    }
    match nightly_session::begin(nightly_root(), vectorcraft_ui_egui::os_window::version(), None) {
        Ok(unclean) => unclean,
        Err(e) => {
            log::warn!("Nightly session health is unavailable: {e}");
            false
        }
    }
}

/// The first log lines: the version and channel, then a nightly's profile root.
fn log_startup(nightly: bool) {
    log::info!("VectorCraft {} ({})", vectorcraft_ui_egui::os_window::version(), channel_name());
    if nightly {
        log::info!("nightly profile: {}", nightly_root().map(|root| root.display().to_string()).unwrap_or_default());
    }
}

/// Windows: the update helper is a copy of this program started with `--finish-update`. Nightly is
/// updated by the Launcher, so it never starts one (`build_flavor` keeps its updater off).
#[cfg(windows)]
fn finish_pending_update(nightly: bool) {
    if !nightly
        && let Some(result) = craft::update::self_update::finish(&vectorcraft_ui_egui::UPDATE_APP, &std::env::args_os().skip(1).collect::<Vec<_>>())
    {
        std::process::exit(i32::from(result.is_err()));
    }
}

/// macOS: queues the files an earlier start was asked to open before it started this one on
/// another renderer. Returns the error when that start could not pass them on or they could not be
/// read, for the window to report.
#[cfg(all(target_os = "macos", feature = "wgpu"))]
fn queue_open_handoff() -> Option<String> {
    match gpu::take_open_handoff() {
        Ok(paths) => {
            open_documents::queue(paths);
            gpu::open_handoff_error()
        }
        Err(e) => {
            log::warn!("the files the earlier start was asked to open could not be read ({e}): they won't open");
            Some(e)
        }
    }
}

/// Tells that the files Finder or the Dock asked the earlier start to open were lost on the way
/// ([`queue_open_handoff`]).
#[cfg(any(all(target_os = "macos", feature = "wgpu"), test))]
fn tell_lost_files(app: &mut VectorcraftApp, error: Option<&str>) {
    if let Some(e) = error {
        app.status_first(format!("VectorCraft started again, but the files it was asked to open were lost ({e}). Open them again"));
    }
}

fn main() -> std::process::ExitCode {
    // A copy of this program started with `--dwg-worker` alone converts one DWG drawing and exits,
    // before the launch profile, the logger or any window.
    if let Some(code) = vectorcraft_engine::dwg::serve_if_asked() {
        std::process::exit(code);
    }
    // The launch profile first: a nightly build self-isolates or uses the Launcher's profile here,
    // before the update helper, the logger, fonts or any saved state, and `--version` is answered
    // here too.
    let Some(arguments) = prepare_launch() else { return std::process::ExitCode::SUCCESS };
    // DWG drawings open through that copy, so a damaged file can't end this process.
    vectorcraft_engine::dwg::use_own_worker();
    vectorcraft_render::follow_installed_memory();
    // Before any thread starts: glibc's limit on memory arenas.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    linux_malloc::install();
    let nightly = launch_profile::current().is_nightly();
    #[cfg(windows)]
    finish_pending_update(nightly);
    // Before any thread starts: the pointer must find a cursor theme on Wayland (#2450).
    #[cfg(target_os = "linux")]
    cursor_theme::apply();
    // Validate roots before logging, font scans, preferences or the window: a missing value
    // must not clear an environment root and start the control channel without confinement.
    let mut control = automation_args::ControlArg::default();
    let root_env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let mut roots_args =
        automation_args::AutomationArgs::new(root_env("VECTORCRAFT_AUTOMATION_READ_ROOT"), root_env("VECTORCRAFT_AUTOMATION_WRITE_ROOT"));
    let mut presentation = presentation::Overrides::default();
    // A nightly's profile tokens were consumed by `prepare_launch`; a stable launch's arguments
    // come back unchanged. Read as `OsString`: `std::env::args` panics on a name that is not
    // valid Unicode.
    let CommandLine { files: command_line_files, in_window_menus, new_instance, safe_mode: safe_mode_flag, not_unicode } =
        match read_command_line(arguments.into_iter(), &mut control, &mut roots_args, &mut presentation) {
            Ok(command_line) => command_line,
            Err(code) => return code,
        };
    // After the arguments: the flags and `--version` win over a bad environment value.
    let ((control_port, control_token), control_files) = control_channel(&control, &roots_args, nightly).unwrap_or_else(|message| {
        eprintln!("vectorcraft: {message}");
        std::process::exit(1)
    });
    // Before desktop services, so every start-up warning is recorded (`logging`).
    let logger = logging::install();
    log_startup(nightly);
    // Files opened from the file manager while VectorCraft runs open in its window (#4892). Before
    // the log file is attached: a launch that hands its files over leaves the running app's log be.
    #[cfg(not(target_os = "macos"))]
    // A launch that sets the presentation runs as its own app: a running app keeps its own surface.
    match single_instance::start(control_port.is_some(), new_instance || presentation.is_set(), safe_mode_flag, &command_line_files, &not_unicode) {
        single_instance::Start::Forwarded => return std::process::ExitCode::SUCCESS,
        single_instance::Start::Running(primary) => single_instance::hold(primary),
    }
    #[cfg(target_os = "macos")]
    let _ = new_instance;
    // Before any clipboard: every system clipboard of the process names VectorCraft's own copy alike.
    vectorcraft_ui_egui::sysclip::register_formats();
    // Before the first render: the cores the process may run on.
    #[cfg(windows)]
    windows_cores::install();
    // Before the first font scan (the app's start): the fonts font services load (#579).
    #[cfg(windows)]
    system_fonts::install();
    #[cfg(target_os = "macos")]
    mac_fonts::install();
    // VectorCraft's own Fonts folder, which text.addFontFiles copies fonts into.
    prefs_dir::install_fonts();
    prefs_dir::install_saved_font_list("app");
    // Language packs: installs and index fetches run on their own threads, so the window keeps
    // working while a pack downloads.
    prefs_dir::use_language_packs();
    vectorcraft_engine::packs::run_in_background(true);
    // Missing Fonts offers downloads into the font store the Craft apps share.
    vectorcraft_ui_egui::font_downloads::use_font_store();
    // The font menu lists the collections, tags and favorites of the user's font library. A run without preferences
    // reads none, so it shows the same menu on every computer.
    if prefs_enabled() {
        vectorcraft_ui_egui::font_library::use_font_library();
    }
    // The log file lives in the settings directory, next to the preferences; opened after the
    // arguments, so `--version` leaves no file behind. Records logged until now are written to it
    // first. Runs without preferences (agents' test runs) log to standard error only, so they
    // don't rotate away the user's own logs.
    if let Some(logger) = logger {
        match log_dir().filter(|_| prefs_enabled()) {
            Some(dir) => match logging::attach(logger, &dir) {
                Ok(path) => log::info!("VectorCraft {}, log file {}", vectorcraft_ui_egui::os_window::version(), path.display()),
                // Standard error only by now (`attach_dir` gave up on the file); unlike `eprintln!`, never panics.
                Err(e) => log::warn!("no log file: {e}"),
            },
            None => logger.stderr_only(),
        }
    }
    let previous_nightly_unclean = previous_nightly_session_was_unclean(nightly);
    // The report a session left when it was closed while it did not answer (`hang_watch`).
    let previous_hang = log_dir().filter(|_| prefs_enabled()).and_then(|dir| hang_watch::take_previous(&dir));
    if let Some(report) = &previous_hang {
        log::warn!("the last session was closed while it did not answer; its report:\n{}", report.trim_end());
    }
    // Crash log entries that no earlier launch reported (`crash_notice`).
    let previous_crashes = crash_notice::at_launch(log_dir().filter(|_| prefs_enabled()).as_deref(), std::time::SystemTime::now());
    if control_port.is_none() && !(roots_args.read_roots.is_empty() && roots_args.write_roots.is_empty()) {
        log::warn!("--automation-read-root and --automation-write-root confine the control channel: ignored without --control");
    }
    let (settings, settings_report, original_settings) = open_store();
    if settings_report.has_problems() {
        log::warn!("the preferences were not read as saved: {}", prefs::load_problems(&settings_report));
    }
    let unsaved = prefs::Unsaved::at_start(&settings_report, original_settings.as_deref());
    // An engine preference the window's start reads before the app exists.
    let engine_pref = |key: &str| settings.lock().get().ui.engine_prefs.get(key).cloned();
    #[cfg(feature = "wgpu")]
    let gpu_pref_value = engine_pref("gpuPreference");
    #[cfg(feature = "wgpu")]
    let gpu_pref = gpu_pref_value.as_ref().and_then(serde_json::Value::as_str);
    // Preferences › Performance › Low-Latency Drawing; anything but `true` in the file is off.
    #[cfg(feature = "wgpu")]
    let low_latency_drawing = engine_pref("lowLatencyDrawing").and_then(|v| v.as_bool()).unwrap_or(false);
    #[cfg(feature = "wgpu")]
    let power_env = eframe::wgpu::PowerPreference::from_env();
    #[cfg(feature = "wgpu")]
    let power = gpu::power_preference(gpu_pref, power_env);
    // Automatic draws on the GPU that drives the (primary) display: a GPU without a monitor reset
    // its driver and took every monitor down (pdfcraft#378). Logged first: the first question in
    // every black-window report.
    #[cfg(feature = "wgpu")]
    let displays = gpu::preferred_displays(gpu_pref, power_env);
    // Under Wayland, the GPU the compositor draws with comes even before those (src/compositor_gpu.rs).
    #[cfg(feature = "wgpu")]
    let compositor = gpu::preferred_compositor(gpu_pref, power_env);
    #[cfg(feature = "wgpu")]
    let chosen_gpu = !gpu::automatic(gpu_pref, power_env);
    #[cfg(feature = "wgpu")]
    if !chosen_gpu {
        let listed: Vec<String> = displays.iter().map(ToString::to_string).collect();
        log::info!("display GPUs (PCI vendor:device): {}", if listed.is_empty() { "unknown".to_string() } else { listed.join(", ") });
    } else {
        log::info!("graphics processor chosen by the user ({power:?}): which GPU drives the display isn't considered");
    }
    #[cfg(feature = "wgpu")]
    let startup = std::sync::Arc::new(gpu::Startup::default());
    // A driver that crashes the process while the window starts leaves this start recorded in the
    // log folder; the next start leaves that adapter out (#2243). Runs without preferences, which
    // write no log file, don't record their starts.
    #[cfg(feature = "wgpu")]
    let left_out = match log_dir().filter(|_| prefs_enabled()) {
        Some(dir) => startup.track(&dir, gpu_pref, gpu::explicit_choice()),
        None => gpu::LeftOut::default(),
    };
    #[cfg(feature = "wgpu")]
    let crash = left_out.crash.clone();
    // winit picks Wayland whenever `WAYLAND_DISPLAY` is set; Preferences › User Interface › Linux
    // Display Server › X11 opens the window through XWayland instead, where file drops work (#1151),
    // and the other choices do so when a pen is attached, where the pen draws (#2028, #4967).
    #[cfg(target_os = "linux")]
    let forced_to_x11 = opens_through_xwayland(engine_pref("linuxDisplayServer").as_ref().and_then(serde_json::Value::as_str));
    #[cfg(not(target_os = "linux"))]
    let forced_to_x11 = false;
    // A window forced onto XWayland runs on X11. Resolve the frame for that backend, the saved
    // title bar options and `VECTORCRAFT_TITLEBAR` before creating the window.
    let shell_info = desktop_shell_info(Backend::from_env(), forced_to_x11);
    // On Wayland with no cursor theme and no cursor-shape protocol, the system pointer stays and no
    // tool cursor is painted beside it (#2450, #5311, #11557).
    let wayland = shell_info.backend == Backend::Wayland;
    let caps = cursor_theme::shell_caps(shell_info.caps, wayland, cursor_theme::theme_missing, cursor_theme::compositor_draws_shapes);
    let shell_info = shell_info.caps(caps);
    let (decision, desktop_keeps_frame) = window_frame::startup_titlebar(
        shell_info.backend,
        cfg!(any(target_os = "linux", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly")),
        engine_pref,
        |key| std::env::var(key).ok(),
        |pref| decide_for(Prefix::new("VECTORCRAFT"), shell_info.backend, pref),
    );
    let titlebar_from_env = window_frame::titlebar_variable(&decision, |key| std::env::var(key).ok());
    let custom_titlebar = matches!(decision.frame, craft::window::policy::Frame::Integrated(_));
    let options = native_options(custom_titlebar, cfg!(windows));
    #[cfg(target_os = "linux")]
    let options = {
        let mut options = options;
        if forced_to_x11 {
            use winit::platform::x11::EventLoopBuilderExtX11 as _;
            options.event_loop_builder = Some(Box::new(|builder| {
                builder.with_x11();
            }));
        }
        options
    };
    // With Windows Ink, winit reports a pen as a touch and drops its barrel button and which end
    // is down; the message hook notes each pointer contact and whether it starts with the barrel
    // button held, and writes the pen's end into the pen feed (`windows_stylus`). It also notes the
    // keypad digits of Alt + keypad codes and symbol-font characters for the window they are typed in
    // (`windows_input`), whose frame the viewport hooks hand them to (`windows_clipboard`).
    #[cfg(windows)]
    let options = {
        use winit::platform::windows::EventLoopBuilderExtWindows as _;
        let mut options = options;
        let hooks = windows_clipboard::Hooks::default();
        let input_windows = hooks.input_windows();
        options.event_loop_builder = Some(Box::new(move |builder| {
            builder.with_msg_hook(move |msg| {
                // Neither hook consumes a message.
                windows_input::msg_hook(&input_windows, msg);
                windows_stylus::msg_hook(msg)
            });
        }));
        options.viewport_hooks = Some(std::sync::Arc::new(hooks));
        options
    };
    // Quitting takes the X11 windows of floating panels and documents off screen with the main
    // window, so eframe's windows are recorded as it makes and drops them (`quit_windows`).
    #[cfg(target_os = "linux")]
    let options = eframe::NativeOptions { viewport_hooks: Some(std::sync::Arc::new(quit_windows::Hooks)), ..options };
    #[cfg(feature = "wgpu")]
    let options = {
        let mut options = options;
        // wgpu, except on macOS when Metal listed no adapter that could show the window and the
        // app started again on the OpenGL renderer (#11042).
        options.renderer = gpu::start_renderer();
        if options.renderer != eframe::Renderer::Wgpu {
            log::warn!("Metal listed no graphics adapter that could show the window: drawing with OpenGL");
        }
        // On Windows, undecorated windows that wgpu draws through Direct3D or Vulkan keep their
        // caption styles, so the desktop animates minimize, maximize, restore, open and close with
        // the custom title bar (#11286).
        craft::window::native::set_draws_through_opengl(window_frame::draws_through_opengl(options.renderer));
        // One frame queued, not two: the canvas is rasterized on the CPU and the GPU only
        // composites it, so the window answers the pointer a frame sooner (#444).
        // `--present-mode` and `--frame-latency` change it for a launch, and Low-Latency Drawing
        // asks for no vsync when neither sets the mode (`presentation`).
        options.wgpu_options.surface = presentation.apply(eframe::egui_wgpu::SurfaceConfig::LOW_LATENCY, low_latency_drawing);
        // The OpenGL renderer has no present mode: the mode turns its vsync on or off.
        #[cfg(target_os = "macos")]
        {
            options.glow_options.vsync = presentation::opengl_vsync(&options.wgpu_options.surface);
        }
        // What the app asks for: the driver picks novsync's mode and may clamp the latency.
        log::info!("requested window surface: {}", presentation::describe(&options.wgpu_options.surface, &presentation, low_latency_drawing));
        // Only adapters that can show the window, in the order `gpu` gives (#306, #502).
        if let eframe::egui_wgpu::WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup {
            create.native_adapter_selector = Some(gpu::selector(power, displays, compositor, left_out.adapters.clone(), startup.clone()));
            // Nothing draws or dispatches indirectly, so wgpu's check of indirect arguments only
            // costs a compute shader at start-up, one some drivers can't compile (OCLP-patched
            // Metal on an Iris Pro, #651). `WGPU_VALIDATION_INDIRECT_CALL=1` turns it back on.
            create.instance_descriptor.flags =
                (eframe::wgpu::InstanceFlags::from_build_config() - eframe::wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL).with_env();
            let env_set = std::env::var_os("WGPU_BACKEND").is_some();
            let opengl = cfg!(windows) && !env_set && gpu::windows_opengl(&left_out);
            create.instance_descriptor.backends = left_out.backends(gpu::backends(create.instance_descriptor.backends, env_set, opengl));
            // DX12 shaders compile with FXC, part of Windows: wgpu's default loads whichever
            // dxcompiler.dll the search path finds, and one without its dxil.dll fails every shader,
            // losing the device before the first frame (#1194). `WGPU_DX12_COMPILER` picks another.
            create.instance_descriptor.backend_options.dx12.shader_compiler =
                eframe::wgpu::Dx12Compiler::from_env().unwrap_or(eframe::wgpu::Dx12Compiler::Fxc);
            // The device asks for no more than the adapter offers, so a GPU short of one of
            // eframe's limits still gets a device (#2105). The window's surface may be as large as
            // the adapter allows, not eframe's fixed 8192 px: a window stretched over several
            // monitors, or grown by a display scale change, otherwise fails to configure its
            // surface and the app closes (#1459).
            let device = create.device_descriptor.clone();
            create.device_descriptor = std::sync::Arc::new(move |adapter: &eframe::wgpu::Adapter| {
                let mut descriptor = device(adapter);
                descriptor.required_limits = gpu::device_limits(descriptor.required_limits, &adapter.limits());
                descriptor
            });
        }
        options
    };
    #[cfg(not(feature = "wgpu"))]
    if presentation != presentation::Overrides::default() {
        log::warn!("--present-mode and --frame-latency set the wgpu renderer's window surface: ignored without it");
    }
    #[cfg(feature = "wgpu")]
    gpu::watch_panics();
    #[cfg(feature = "wgpu")]
    gpu::watch_first_frame(startup.clone());
    // Files opened from Finder and the Dock arrive as events, not arguments.
    #[cfg(target_os = "macos")]
    open_documents::install();
    // So do the commands of AppleScript.
    #[cfg(target_os = "macos")]
    mac_apple_events::install();
    // Those an earlier start was asked to open before it started this one on another renderer.
    #[cfg(all(target_os = "macos", feature = "wgpu"))]
    let handoff_error = queue_open_handoff();
    #[cfg(feature = "wgpu")]
    let created = startup.clone();
    // For the hang report (`hang_watch`).
    #[cfg(feature = "wgpu")]
    let requested_surface = options.wgpu_options.surface;
    // Without vsync, frames start at most 240 times a second (`presentation`).
    #[cfg(feature = "wgpu")]
    let min_frame = presentation::min_frame_interval(&requested_surface);
    #[cfg(not(feature = "wgpu"))]
    let min_frame = None;
    // A panic that ends the window (egui-wgpu's own, #502) is caught here: never a crash.
    let run = |options: eframe::NativeOptions, app_creator: eframe::AppCreator<'_>| {
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            linux_stylus::run_native(vectorcraft_ui_egui::os_window::name(), options, app_creator)
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            eframe::run_native(vectorcraft_ui_egui::os_window::name(), options, app_creator)
        }
    };
    let outcome = vectorcraft_engine::guard::catch_panic(|| {
        run(
            options,
            Box::new(move |cc| {
                let ctx = &cc.egui_ctx;
                let winit_window = cc.winit_window().cloned();
                let placement = placement_store();
                // The monitors, listed again when a display changes, with the taskbar's work area on Windows.
                let windows = embed::listed_monitors(cc);
                if let Some(window) = &winit_window {
                    restore_main_window(window, &windows.monitors(), &placement, settings.lock().get().ui.legacy_window, wayland);
                }
                // Installing the runtime waits up to a second for the reader's first answer, so the first frame has it.
                let system = {
                    let ctx = ctx.clone();
                    SystemReader::start(move || ctx.request_repaint())
                };
                let spec = main_window_spec(shell_info, windows, system, host_services::open_link)
                    .placement(Arc::new(Mutex::new(placement)))
                    .frame(decision);
                let mut services = services(winit_window.clone());
                let (pen, wayland_reader) = start_pen(&winit_window);
                #[cfg(all(windows, not(target_vendor = "win7")))]
                windows_tablet::start(&winit_window, ctx);
                #[cfg(target_os = "linux")]
                let caps_lock = caps_lock::watch(winit_window.as_ref());
                let spec = vectorcraft_ui_egui::stylus::share_pen(spec, &mut services, pen);
                let folders = settings.lock().get().ui.last_folders.clone();
                let wake = {
                    let ctx = ctx.clone();
                    Wake::new(move || ctx.request_repaint())
                };
                let (files, file_panels) = file_service(wake, folders);
                let files = Arc::new(files);
                let host = craft::host::Host::builder(AppInfo {
                    id: vectorcraft_ui_egui::os_window::SETTINGS_APP_ID,
                    name: vectorcraft_ui_egui::os_window::name(),
                    version: vectorcraft_ui_egui::os_window::version(),
                })
                .i18n(vectorcraft_ui_egui::i18n::shared())
                .settings(Arc::new(settings.clone()))
                .files(files.clone())
                .build();
                let mut session = Session::new();
                // Copy offers other apps an EMF where the system clipboard carries one.
                session.clipboard_metafile = clipboard::CARRIES_METAFILES;
                session.use_print_region(&craft::i18n::Region::system());
                // The profiles loaded before come back before the preferences name any of them.
                prefs_dir::attach_profile_store(&mut session);
                // Then Edit › Color Settings, which may name one of those profiles.
                prefs_dir::attach_color_settings(&mut session);
                // Before any plug-in loads: this launch's marker in the Launch folder next to the
                // preferences (none for runs without preferences), and Safe Mode.
                let launch_dir = prefs_dir::prefs_dir().filter(|_| prefs_enabled()).map(|d| d.join("Launch"));
                let folder = |name: &str| prefs_dir::prefs_dir().map(|d| d.join(name).to_string_lossy().to_string());
                let stopped = safe_mode::begin_launch(launch_dir.as_deref(), safe_mode_flag);
                // The launch's loads of the stored plug-ins and the plug-ins folder go on on worker
                // threads while the window shows; the frames install them as they finish.
                session.load_plugins_in_background(true);
                prefs_dir::attach_plugin_store(&mut session);
                // File › Scripts lists the scripts of the Scripts folder next to the preferences.
                prefs_dir::attach_scripts_dir(&mut session);
                // The startup scripts are in the Startup Scripts folder next to the preferences.
                prefs_dir::attach_startup_scripts_dir(&mut session);
                // File Info's metadata templates live in their own folder next to the preferences.
                prefs_dir::attach_metadata_templates_dir(&mut session);
                prefs_dir::attach_new_doc_profiles(&mut session);
                prefs_dir::attach_proof_setups(&mut session);
                prefs_dir::attach_script_data(&mut session);
                // Create Font installs fonts into the font store the Craft apps share.
                prefs_dir::attach_own_fonts(&mut session);
                let mut app = start_app(session, services, prefs_enabled().then_some(&settings));
                app.titlebar_from_env = titlebar_from_env;
                app.desktop_keeps_frame = desktop_keeps_frame;
                // The OpenGL renderer's window has no transparent background.
                #[cfg(all(target_os = "macos", feature = "wgpu"))]
                if cc.wgpu_render_state.is_some() {
                    app.support_frame_off();
                }
                let fonts = vectorcraft_ui_egui::configure_ui_fonts(ctx, app.ui_language(), None);
                #[cfg(windows)]
                ctx.add_plugin(host_services::WindowsClipboardRouting::default());
                VectorcraftApp::install_failed_copy_pastes(ctx);
                vectorcraft_ui_egui::panels::properties::install_tool_draft_input(ctx);
                embed::install(ctx, spec, &fonts).map_err(|e| e.to_string())?;
                #[cfg(windows)]
                host_services::install_clipboard_focus(ctx);
                window_frame::install_caption_layout(ctx, |key| std::env::var(key).ok());
                host.clone().install(ctx);
                // After the runtime's plugins, so the reader reads the cursor they set for each frame.
                let wayland_pen = wayland_reader.map(|reader| reader.start(ctx));
                app.host = Arc::new(host);
                app.adopt_context(&cc.egui_ctx);
                #[cfg(not(any(target_os = "macos", windows)))]
                unix_session_end::watch(session_end::note(), {
                    let ctx = cc.egui_ctx.clone();
                    move || ctx.request_repaint()
                });
                // A nightly is updated by the Launcher: it never checks for a stable release, which
                // would install this program's own updater over the nightly build.
                app.set_startup_update_check(!nightly);
                safe_mode::after_start(&mut app, stopped);
                // Loads started later (a preference change, the end of Safe Mode) are waited for,
                // after the launch's own.
                app.session.load_plugins_in_background(false);
                // The saved PDF presets live in their own folder (also read by vectorcraft-cli),
                // which takes over from the copy the preferences file used to hold.
                prefs_dir::attach_pdf_preset_store(&mut app.session);
                // The custom dictionary's words, kept in their own file next to the preferences.
                prefs_dir::attach_custom_dictionary(&mut app.session);
                // The custom arrowheads, kept in their own file next to the preferences.
                prefs_dir::attach_arrowheads(&mut app.session);
                // The custom bevels, kept in their own file next to the preferences.
                prefs_dir::attach_bevels(&mut app.session);
                // The window's placement comes back through the framework's placement store.
                #[cfg(windows)]
                if let Some(w) = &winit_window {
                    set_taskbar_icon(w);
                }
                attach_libraries(&mut app, &folder);
                // Data Recovery copies live next to the preferences too (none for runs without
                // preferences, such as agents' test runs, unless the recoveryFolder preference is set).
                if std::env::var_os("VECTORCRAFT_NO_PREFS").is_none() {
                    app.session.recovery.set_default_folder(folder(prefs_dir::profile::RECOVERY_DIR));
                }
                // The frames hand the removal of copies to other threads. When the app closes it waits for a folder
                // that does not answer for two seconds.
                app.session.recovery.work_apart(std::time::Duration::from_secs(2));
                let graphics_loss = GraphicsLoss::default();
                #[cfg(feature = "wgpu")]
                if let Some(rs) = &cc.wgpu_render_state {
                    let summary = adapter_summary(&rs.adapter.get_info());
                    log::info!("rendering with {summary} (power preference {power:?})");
                    created.created(&cc.egui_ctx);
                    // On macOS wgpu draws a fallback start only when `WGPU_BACKEND` or
                    // `WGPU_ADAPTER_NAME` names the graphics, and then it draws on the GPU (#11042).
                    let software = gpu::software_start() && !cfg!(target_os = "macos");
                    tell_graphics_start(&mut app, &summary, software, &gpu::skipped(), chosen_gpu, crash.as_ref());
                    app.graphics_adapter = Some(summary);
                    app.services.invert_triangles = vectorcraft_overlay_gpu::invert_triangles(rs).map(|invert| Arc::new(invert) as _);
                    app::watch_device_loss(rs, graphics_loss.clone(), cc.egui_ctx.clone());
                }
                // Metal listed no adapter that could show the window, so the app started again on
                // the OpenGL renderer (#11042).
                #[cfg(all(target_os = "macos", feature = "wgpu"))]
                if let Some(gl) = &cc.gl {
                    created.created(&cc.egui_ctx);
                    tell_opengl_start(&mut app, gl);
                }
                // The hang report and Help › Copy Troubleshooting Info (`hang_watch`).
                // The surface settings the options asked for; the driver resolves the present mode.
                #[cfg(feature = "wgpu")]
                let surface = cc
                    .wgpu_render_state
                    .as_ref()
                    .map(|_| (format!("{:?}", requested_surface.present_mode), requested_surface.desired_maximum_frame_latency));
                #[cfg(not(feature = "wgpu"))]
                let surface = None;
                let facts = hang_watch::Facts::new(
                    |name| std::env::var(name).ok(),
                    std::path::Path::new("/.flatpak-info").exists(),
                    hang_watch::window_system(winit_window.as_deref()),
                    app.graphics_adapter.clone(),
                    hang_watch::surface(surface),
                );
                #[cfg(feature = "wgpu")]
                let facts = if let Some(rs) = &cc.wgpu_render_state {
                    let info = rs.adapter.get_info();
                    facts.with_graphics_driver(&info.driver, &info.driver_info)
                } else {
                    facts
                };
                let hang = std::sync::Arc::new(hang_watch::Shared {
                    facts,
                    started: std::time::Instant::now(),
                    last: std::sync::Mutex::new(None),
                    previous: previous_hang.clone(),
                });
                vectorcraft_ui_egui::hang_beacon::watch_input(&vectorcraft_ui_egui::hang_beacon::BEACON, &cc.egui_ctx);
                hang_watch::start(log_dir().filter(|_| prefs_enabled()), hang.clone());
                let crash_dir = log_dir().filter(|_| prefs_enabled());
                let (copy_dir, crash_since) = (crash_dir.clone(), previous_crashes.since);
                app.services.troubleshooting = Some(Box::new(move || {
                    let mut text = hang_watch::troubleshooting(&hang, &vectorcraft_ui_egui::hang_beacon::BEACON, std::time::SystemTime::now());
                    text.push_str(&crash_notice::troubleshooting(copy_dir.as_deref(), crash_since));
                    text
                }));
                // A message about the graphics processor, or a stopped plug-in, comes first.
                if previous_hang.is_some() && app.ui.status.is_empty() {
                    vectorcraft_ui_egui::troubleshooting::last_session_stopped(&mut app);
                }
                // A hang report's message comes before the crash log's. The entries are marked
                // reported once the status bar has drawn the notice; behind another message, or when
                // a later message replaces it first, they wait for the next launch.
                let pending_crash_notice = if previous_crashes.text.is_none() {
                    if let Some(dir) = &crash_dir {
                        crash_notice::mark_reported(dir, &previous_crashes);
                    }
                    None
                } else if app.ui.status.is_empty() {
                    vectorcraft_ui_egui::troubleshooting::earlier_session_error(&mut app);
                    crash_dir.map(|dir| (dir, previous_crashes))
                } else {
                    None
                };
                // The previous nightly session did not finish normally: say so once, in the window
                // that is now up, and only then let a clean exit clear the record.
                if previous_nightly_unclean && nightly_session::show_notice(&mut app) {
                    nightly_session::mark_notice_shown();
                }
                let mut control_server = None;
                if let (Some(port), Some((notice, token))) = (control_port, control_token) {
                    match server::listen(port, token, craft::ui::runtime::windows::WindowHost::of(&cc.egui_ctx)) {
                        Ok((rx, listening)) => {
                            eprintln!("{notice}");
                            log::info!("control channel: {listening:?}");
                            control_server = Some(listening);
                            app.set_control(rx);
                        }
                        Err(e) => {
                            log::error!("no control channel on port {port}: {e}");
                            eprintln!("vectorcraft: can't listen on port {port}: {e}");
                        }
                    }
                }
                if !nightly
                    && prefs_enabled()
                    && let Some(agents) = agents_link(&cc.egui_ctx, control_port, control_server.as_ref())
                {
                    app.set_agents(agents);
                }
                // After the agents: they hold the setting that allows any file.
                confine_control(&mut app, control_server.as_ref().and(control_files.as_ref()));
                #[cfg(target_os = "macos")]
                {
                    open_documents::set_ui(&cc.egui_ctx);
                    app.set_apple_events(mac_apple_events::requests(&cc.egui_ctx));
                    // The macOS menu bar, installed now so winit's default menu doesn't stay up.
                    if !in_window_menus {
                        app.services.native_menu = vectorcraft_ui_egui::menus::native::install(&cc.egui_ctx, &mut app);
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let _ = in_window_menus;
                    single_instance::set_ui(&cc.egui_ctx);
                }
                // After the notices about an earlier session, which show only in an empty status bar.
                prefs::tell_reset(&mut app, &settings_report, original_settings.as_deref());
                #[cfg(all(target_os = "macos", feature = "wgpu"))]
                tell_lost_files(&mut app, handoff_error.as_deref());
                // The files and the scripts below write their own messages: the notices so far stay
                // before them.
                vectorcraft_ui_egui::start_notices::keep(&mut app);
                let held_files = file_access::unconfined(|| open_or_hold(&mut app, command_line_files));
                report_not_unicode(&mut app, &not_unicode);
                // With General › Run Startup Scripts on and Safe Mode off, the startup scripts run
                // now, as the person's own; in Safe Mode they wait for the choice that ends it.
                file_access::unconfined(|| vectorcraft_ui_egui::script_runs::run_at_launch(&mut app));
                // The first frame is due from now (`gpu::watch_first_frame`).
                #[cfg(feature = "wgpu")]
                created.ready();
                // The content and the pointer stay aligned on Windows (#1758).
                let window_frame = window_frame::service(cc, custom_titlebar);
                Ok(Box::new(App {
                    app,
                    ctx: cc.egui_ctx.clone(),
                    pending_crash_notice,
                    settings,
                    unsaved,
                    files,
                    file_panels,
                    replace_lang: None,
                    _control_server: control_server,
                    graphics_loss,
                    graphics_lost: false,
                    frames: 0,
                    window_frame,
                    winit_window,
                    held_files,
                    display_profile: Default::default(),
                    screen_density: Default::default(),
                    #[cfg(windows)]
                    explorer_icons: Default::default(),
                    frame_start: None,
                    drawing: Default::default(),
                    min_frame,
                    last_frame_began: None,
                    wayland_pen,
                    #[cfg(target_os = "linux")]
                    _caps_lock: caps_lock,
                    #[cfg(all(target_os = "macos", feature = "wgpu"))]
                    metal_layers: cc.wgpu_render_state.is_some(),
                    #[cfg(all(target_os = "macos", feature = "wgpu"))]
                    mac_frame: Default::default(),
                }))
            }),
        )
    });
    // The window is gone: later launches start their own app, including the one a graphics
    // failure starts again below. A nightly's session record is finished here, by the controlled
    // return, before a successor can take the profile; on macOS the window's own `on_exit` already
    // did it (a Dock quit ends the process inside AppKit), so this is then a no-op. A run that
    // reports a startup error has still returned in a controlled way (that error is logged and
    // exits FAILURE below), so only a caught panic keeps the record for the next launch to report;
    // it then also frees the lease for the successor this run may still start.
    nightly_session::finish_after(outcome.is_ok());
    #[cfg(not(target_os = "macos"))]
    single_instance::resign();
    // The process ends normally from here: this launch didn't stop while a plug-in was loading.
    safe_mode::end_launch();
    #[cfg(feature = "wgpu")]
    let outcome = gpu::finish(outcome, &startup);
    #[cfg(not(feature = "wgpu"))]
    let outcome = outcome.and_then(|r| r.map_err(|e| e.to_string()));
    match outcome {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            log::error!("VectorCraft stopped: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(all(test, feature = "wgpu"))]
mod tests;
