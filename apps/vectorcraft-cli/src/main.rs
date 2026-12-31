//! `vectorcraft-cli`: VectorCraft from the command line.
//!
//! ```text
//! vectorcraft-cli --safe-mode SUBCOMMAND ...
//! vectorcraft-cli mcp [--headless] [--when-closed launch|headless|error] [--automation-read-root DIR]... [--automation-write-root DIR]...
//! vectorcraft-cli run [--in FILE] [--cmd id [--params '{json}'] | --commands FILE|-]... [--export out.svg]... [--scale 2] [--ppi 300] [--width 1920] [--height 1080] [--background transparent]
//! vectorcraft-cli commands
//! vectorcraft-cli convert IN OUT [--scale 2] [--ppi 300] [--width 1920] [--height 1080] [--background transparent] [--artboard 0 | --range 1-3,5] [--outline-text] [--decimals N] [--replace-lossy] [--editing-data] [--legacy-name-encoding ENC] [--preserve-editing] [--ai-version 16|15|14|7|pdf] [--hidden-objects layer|omit|visible] [--transparent-images flatten|omit]
//! vectorcraft-cli info FILE
//! vectorcraft-cli thumbnail [--size 256] IN OUT
//! vectorcraft-cli bench FILE [--size 2880x1800] [--iters 5]
//! vectorcraft-cli perf [--paths 50000] [--deep]
//! ```
// Denied, not forbidden: the font listers shared with the desktop app allow it for their
// DirectWrite (Windows) and CoreText (macOS) calls, and nothing else may.
#![deny(unsafe_code)]

use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

/// `println!` / `print!` that end the program quietly when stdout is closed
/// (`vectorcraft-cli commands | head`) instead of panicking with "failed printing to stdout:
/// Broken pipe (os error 32)".
macro_rules! outln {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        if let Err(e) = writeln!(std::io::stdout(), $($arg)*) {
            $crate::stdout_failed(e);
        }
    }};
}
macro_rules! out {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        if let Err(e) = write!(std::io::stdout(), $($arg)*) {
            $crate::stdout_failed(e);
        }
    }};
}
/// `eprintln!` that drops the message when stderr can't be written (its reader has gone, its disk is
/// full) instead of panicking, so the exit status stays the command's own.
macro_rules! errln {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

/// The desktop app's agent settings (Preferences › AI Integrations), shared: plain `mcp` reads the
/// closed-app choice and the agent folders the app saved.
#[path = "../../vectorcraft/src/agent_settings.rs"]
mod agent_settings;
/// The desktop app's limit on glibc's memory arenas, shared: a long MCP session keeps less
/// memory that it has freed.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[path = "../../vectorcraft/src/linux_malloc.rs"]
mod linux_malloc;
/// The desktop app's CoreText font lister, shared: exports and MCP find the same fonts.
#[cfg(target_os = "macos")]
#[path = "../../vectorcraft/src/mac_fonts.rs"]
mod mac_fonts;
mod perf;
/// The desktop app's settings folder, shared: exports and MCP read the same Fonts folder.
#[path = "../../vectorcraft/src/prefs_dir.rs"]
mod prefs_dir;
/// The desktop app's DirectWrite font lister, shared: exports and MCP find the same fonts.
#[cfg(windows)]
#[path = "../../vectorcraft/src/system_fonts.rs"]
mod system_fonts;
/// The desktop app's affinity-mask reader, shared: renders start workers only for usable cores.
#[cfg(windows)]
#[path = "../../vectorcraft/src/windows_cores.rs"]
mod windows_cores;

use craft::automation::agents::WhenAppClosed;
use serde_json::{Value, json};
use vectorcraft_engine::file_access::{self, AutomationRoots};
use vectorcraft_mcp::agents::{LiveBackend, LiveConfig};
use vectorcraft_mcp::{Backend, Headless, Remote, Server};

/// stdout went away. A reader that stopped early (a closed pipe) ends the program quietly, as
/// ripgrep does; any other write error is reported.
fn stdout_failed(e: std::io::Error) -> ! {
    if e.kind() == std::io::ErrorKind::BrokenPipe {
        std::process::exit(0);
    }
    errln!("vectorcraft-cli: can't write to stdout: {e}");
    std::process::exit(1);
}

const USAGE: &str = "\
vectorcraft-cli — VectorCraft automation

USAGE:
  vectorcraft-cli --safe-mode SUBCOMMAND ...
      Run any subcommand without plug-ins: none loads or runs, and plug-in commands report that
      Safe Mode is on. Plug-ins stay installed. `--safe-mode mcp` serves a headless session and
      does not take --connect.

  vectorcraft-cli mcp [--headless] [--when-closed launch|headless|error] [--automation-read-root DIR]... [--automation-write-root DIR]... [--allow-plugin-grants]
      Run the MCP server on stdio. Every tool call goes to the open VectorCraft window while AI
      agents may use it (Preferences › AI Integrations: \"Let AI agents use this window\" and Allow Agent Control on;
      with the suite's AI-MCP flag, ArtCraft Launcher › Settings › AI agents), found
      through the connection file the window publishes in the settings folder: no port or token to
      configure in the MCP client, and an app opened after the session started is found too. Otherwise the call runs in a session without
      a window. While agents may use VectorCraft but it is closed, the saved closed-app choice
      applies (open VectorCraft, the default; a session without a window in the agent folders; or
      an error); --when-closed overrides it. Files of the open window's agent requests stay in the
      saved agent folders (Documents/ArtCraft/Agents/VectorCraft when none is set); the
      agent_folders tool names them. With the suite's AI-MCP flag, Preferences › AI Integrations
      shows both; without it, they keep their saved values. --headless always runs without a window.
      --connect ADDR (deprecated, removed in a later release) drives an app started with
      vectorcraft --control PORT and its VECTORCRAFT_CONTROL_TOKEN.
      --automation-read-root / --automation-write-root confine the files the agent's commands read
      (open, place, relink, library loads…) and write (save, export, package, library saves…) to
      DIR, links followed; each may be given more than once, a path inside any of its folders being
      allowed, and a kind left out grants none of its access. They imply --headless: a running app
      enforces its own (vectorcraft --control PORT --automation-read-root DIR …).
      --allow-plugin-grants lets plugin.install's grant and allowHeavy take effect in this session,
      so whoever sends the commands can give a plug-in the permissions it lists, and a heavy budget,
      with nobody approving them. Without it they are refused, and a plug-in that lists permissions
      installs only when its hash is already recorded in grants.json, by a person's approval in the
      desktop app or by a grant accepted under this flag. A grant accepted under this flag stays
      recorded and counts as approved in later sessions. It implies --headless. It can't be used
      with --automation-read-root or --automation-write-root: a server confined to folders has no
      plug-in store, so it reads no grants.json, and a plug-in that lists permissions or asks for a
      heavy budget does not install there. With VECTORCRAFT_NO_PREFS set there is no store either,
      and a grant accepted under this flag lasts for that session only.

  vectorcraft-cli run [--in FILE] [--cmd ID [--params JSON] | --commands FILE|-]... [--export FILE]... [--scale N] [--ppi N] [--width N] [--height N] [--background V] [--allow-plugin-grants]
      Headless batch: open FILE (any readable format) or start a new document, run commands in
      order, export each FILE in the format its extension picks (see Writable formats; a .ait FILE
      is a template, written as file.saveAsTemplate writes it). Raster exports use the document's
      raster effects resolution unless --scale (pixels per point) or --ppi (pixels per inch, wins
      over --scale) is given. --width or --height sets the size of each raster file in pixels, the
      other side in proportion (--width wins over --height, and both win over --ppi and --scale),
      within 0.01 to 64 pixels per point.
      --background is transparent, none, white, black or a color such as #ff8800. Other formats
      leave these options out. Prints one JSON result per step.
      --commands reads steps from FILE, or from standard input for -, where it stands among the
      --cmd and --export steps: a JSON array of {\"command\": ID, \"params\": {...}} (or \"id\" for
      \"command\"), or one such object per line (JSON Lines), at most 64 MiB and 100000 steps.
      Errors name the step, counting from 0 as \"$N\" references do. An --export FILE that is the
      --in FILE under a name with another format's extension stops the run before anything runs.
      --allow-plugin-grants lets plugin.install's grant and allowHeavy take effect in this run, as
      for mcp.

  vectorcraft-cli commands
      Print the command catalogue as JSON.

  vectorcraft-cli convert IN OUT [--scale N] [--ppi N] [--width N] [--height N] [--background V] [--artboard I | --range R] [--outline-text] [--decimals N] [--replace-lossy] [--editing-data] [--legacy-name-encoding ENC] [--preserve-editing] [--compress] [--ai-version 16|15|14|7|pdf] [--hidden-objects layer|omit|visible] [--transparent-images flatten|omit]
      Open IN (any readable format) and export OUT in the format its extension picks (see Writable
      formats). Raster size: --width, else --height (pixels, the other side in proportion, within
      0.01 to 64 pixels per point), else --ppi, else 72 times --scale, else the document's raster
      effects resolution. --background
      is transparent, none, white, black or a color such as #ff8800. Other formats leave these
      options out. --artboard is 0-based, --range 1-based (\"1-3,5\"); a PDF gets every artboard
      unless one of them is given, EPS the bounds of the art, the other formats the first artboard.
      A .ait OUT is a template of every artboard, written as file.saveAsTemplate writes it (not with
      --artboard or --range).
      Live effects are kept, and hidden layers and objects (written hidden in SVG and PSD), with
      SVG's data-* attributes; --outline-text writes SVG text as paths, --decimals sets SVG's coordinate
      precision (1–7, default 3). OUT may not be IN when reading
      IN left things out (hidden text, art or layers it could not read; the notes say which) unless
      --replace-lossy is given, and never a link to IN whose extension picks another format or an
      IN without an extension.
      --editing-data opens a .ai or an EPS with editing data from its editing copy
      even where that draws differently from its PDF part or page (which can be older), as long as
      it can be read. --legacy-name-encoding reads the names in a .ai's or an EPS's editing data
      that aren't UTF-8 (layers, objects, artboards, colors, gradients, patterns, graphic styles,
      swatches, brushes, symbols, variables and data sets, and data sets' text values and graph labels) in
      windows-1252 (the default), macintosh, windows-949, shift_jis, gbk or big5. A PDF OUT omits the embedded native document unless --preserve-editing is
      given (the app's Save As PDF still defaults to keeping it). With --preserve-editing, when the
      attachment is written the result's warnings say so (it is left out, with its own warning, for
      --artboard or a --range without every artboard).
      --compress writes native .vectorcraft or .drawcraft output as gzip. It reopens normally in
      VectorCraft. Omit the flag to keep the output readable as text.
      The result has the export's warnings, and importWarnings for what reading IN left out.
      --ai-version 7 writes a .ai as the legacy version 7 (layers, groups and type kept; one file
      per artboard, OUT-<artboard>.ai when there are several; default pdf, PDF-compatible), with
      --hidden-objects (default layer: a hidden layer above each layer's hidden objects; omit;
      visible), --transparent-images (default flatten, with the art under them; omit) and
      --outline-text (type as outlines instead of text). --ai-version 14, 15 or 16 writes a
      PDF-compatible .ai whose editing copy for other apps is in the older form of that version.

  vectorcraft-cli info FILE
      Print a JSON summary: the import warnings (what didn't come in as it was, such as an EPS
      read from its preview and why), title, colour mode, units, artboards, object counts by
      kind, fonts.

  vectorcraft-cli thumbnail [--size N] IN OUT
      Open IN (any readable format) and write OUT as a PNG of its first artboard (else the art),
      N pixels on its longer side (1 to 1024, default 256), with a transparent background. A
      VectorCraft document or template saved with the Preview option and a preview at least N
      pixels on its longer side gets that preview scaled down, without opening the document. Linux
      file managers run it for .vectorcraft, .drawcraft and .vctemplate files through
      share/thumbnailers/ai.storyteller.vectorcraft.thumbnailer, and the Windows thumbnail
      handler (vectorcraft_thumbnail_handler.dll) runs it for Explorer. It exits with an error
      and writes nothing when OUT is IN (also through a link), or when IN is larger than 256 MiB,
      can't be opened, shows nothing, or takes longer than 20 seconds.

  vectorcraft-cli bench FILE [--size WxH] [--iters N]
      Render FILE (any readable format) fitted to WxH (default 2880x1800) and print ms per frame
      (warm), multithreaded and single-threaded.

  vectorcraft-cli perf [--paths N] [--deep] [--native-io [--artboards 1..4]]
      Check the performance budgets (render, pan, hit test, save/load, SVG, Pathfinder, handle
      and segment drags) on a synthetic N-path document (default 50000). Exits non-zero if a
      budget is exceeded, unless the report says the machine is busy. --deep also times work with
      no budget yet and prints memory use (the working set on Windows), with the peak so far on
      Windows and Linux.
      --native-io instead measures the application's native save/open commands (one warmup,
      five samples, no disk I/O), including preview, PDF, compression and API base64 costs.
      It reports the default and explicit PDF opt-out, with and without preview/compression;
      --artboards repeats the same artwork
      on 1 to 4 overlapping artboards. This mode allows at most 50000 paths.
";

/// The usage text plus the formats `document.open` reads and `document.export` writes.
fn usage() -> String {
    use vectorcraft_engine::cmd::fileio::{export_extensions, open_exts};
    format!("{USAGE}\nReadable formats: .{}\nWritable formats: .{}\n", open_exts().join(", ."), export_extensions().join(", ."))
}

/// Does a subcommand's `args` ask for the usage? `--help` or `-h` counts where an option goes, not as
/// the value of one of the `valued` options before it, so `run --cmd -h` keeps `-h` for `--cmd`. The
/// subcommands check this before they parse or read anything else.
fn help_requested(args: &[String], valued: &[&str]) -> bool {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--help" | "-h" => return true,
            a if valued.contains(&a) => {
                it.next();
            }
            _ => {}
        }
    }
    false
}

/// The arguments as text, or the error for the first one that is not valid Unicode, named by its
/// position (1 for the first argument after the program name). Its value is not shown: it may be a
/// script parameter or document text. `std::env::args` panics on such an argument.
fn text_args(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Vec<String>, String> {
    args.into_iter().enumerate().map(|(i, a)| a.into_string().map_err(|_| format!("argument {} is not valid Unicode", i + 1))).collect()
}

/// Prints the usage, for `help`, `--help` and `-h`.
fn help() -> Result<(), String> {
    out!("{}", usage());
    Ok(())
}

fn main() -> ExitCode {
    // A copy of this program started with `--dwg-worker` alone converts one DWG drawing and exits.
    if let Some(code) = vectorcraft_engine::dwg::serve_if_asked() {
        std::process::exit(code);
    }
    // DWG drawings open through that copy, so a damaged file can't end this process.
    vectorcraft_engine::dwg::use_own_worker();
    vectorcraft_render::follow_installed_memory();
    // Before any thread starts: glibc's limit on memory arenas.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    linux_malloc::install();
    // Before the first render: the cores the process may run on.
    #[cfg(windows)]
    windows_cores::install();
    // Before any font lookup: the fonts font services load (#579).
    #[cfg(windows)]
    system_fonts::install();
    #[cfg(target_os = "macos")]
    mac_fonts::install();
    prefs_dir::install_fonts();
    prefs_dir::install_saved_font_list("cli");
    // The Language packs installed in the shared font store; `proof.installPack` returns once
    // installed.
    prefs_dir::use_language_packs();
    let mut args = match text_args(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            errln!("vectorcraft-cli: {e}");
            return ExitCode::FAILURE;
        }
    };
    // Before any subcommand attaches the plug-in folder.
    let safe_mode = args.first().is_some_and(|a| a == "--safe-mode");
    if safe_mode {
        args.remove(0);
        vectorcraft_engine::cmd::plugin::start_in_safe_mode();
    }
    let subcommand = args.first().map(String::as_str);
    let r = match subcommand {
        // `commands` and `info` take no options, so `--help` or `-h` anywhere after them prints the
        // usage. The other subcommands check for it themselves.
        Some("commands" | "info") if help_requested(&args[1..], &[]) => help(),
        Some("mcp") => mcp(&args[1..], safe_mode),
        Some("run") => run(&args[1..]),
        Some("commands") => commands(),
        Some("convert") => convert(&args[1..]),
        Some("info") => info(&args[1..]),
        Some("thumbnail") => thumbnail(&args[1..]),
        Some("bench") => bench(&args[1..]),
        Some("perf") => perf::run(&args[1..]),
        Some("-h" | "--help" | "help") | None => help(),
        Some("-V" | "--version") => {
            outln!("vectorcraft-cli {}", env!("VECTORCRAFT_BUILT_VERSION"));
            Ok(())
        }
        Some(other) => Err(format!("unknown subcommand `{other}`\n\n{}", usage())),
    };
    if subcommand != Some("mcp") {
        for warning in vectorcraft_text::font_folder_warnings() {
            errln!("vectorcraft-cli: warning: {warning}");
        }
    }
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            errln!("vectorcraft-cli: {e}");
            ExitCode::FAILURE
        }
    }
}

/// A headless session that remembers what the user keeps between runs: the PDF presets saved, the
/// ICC profiles loaded, the plug-ins installed (#2168, #2174, #2541), the custom dictionary's words (#4936) and the Color Settings (#6335), in the folders
/// and files next to the preferences that the desktop app uses too, and lists the scripts of the Scripts folder there
/// (`script.listInstalled`) and finds its Startup Scripts folder (`script.startup.run`, never run on its own), keeps each
/// script's `Folder.userData` in the Script Data folder there, keeps File Info's
/// metadata templates there and starts new documents from the New Document profiles there. `VECTORCRAFT_NO_PREFS` and
/// `VECTORCRAFT_CONFIG_DIR` apply as they do there. `document.installFont` installs into the font store the Craft apps
/// share.
fn with_stores(mut h: Headless) -> Headless {
    prefs_dir::attach_scripts_dir(&mut h.session);
    prefs_dir::attach_startup_scripts_dir(&mut h.session);
    prefs_dir::attach_script_data(&mut h.session);
    prefs_dir::attach_metadata_templates_dir(&mut h.session);
    prefs_dir::attach_new_doc_profiles(&mut h.session);
    prefs_dir::attach_proof_setups(&mut h.session);
    prefs_dir::attach_profile_store(&mut h.session);
    prefs_dir::attach_color_settings(&mut h.session);
    prefs_dir::attach_plugin_store(&mut h.session);
    prefs_dir::attach_pdf_preset_store(&mut h.session);
    prefs_dir::attach_custom_dictionary(&mut h.session);
    prefs_dir::attach_arrowheads(&mut h.session);
    prefs_dir::attach_bevels(&mut h.session);
    prefs_dir::attach_own_fonts(&mut h.session);
    in_system_region(h)
}

/// `h` with the system's region, whose paper a document never set up prints on.
fn in_system_region(mut h: Headless) -> Headless {
    h.session.use_print_region(&craft::i18n::Region::system());
    h
}

/// A headless session with a new document, confined to the agent folders `roots`: none of the user's stores.
fn confined(roots: std::sync::Arc<AutomationRoots>) -> Headless {
    in_system_region(Headless::with_document()).with_automation_roots(Some(roots))
}

/// The environment variables that a CLI built for the release `channel` asks the launcher to pass on to the app: the one
/// that moves the settings folder, where the app writes its connection file. A Nightly app refuses that variable, so a
/// Nightly CLI names none.
fn launch_variables(channel: Option<&str>) -> &'static [&'static str] {
    if channel == Some("nightly-v1") { &[] } else { &["VECTORCRAFT_CONFIG_DIR"] }
}

/// Plain `mcp`'s window lookup: the agent settings in `dir`, the closed-app choice (`--when-closed`
/// overrides the saved one), the desktop app beside this CLI to start, and headless sessions with
/// the user's stores, or confined to the agent folders without them.
fn live_config(dir: std::path::PathBuf, when_closed: Option<WhenAppClosed>) -> LiveConfig {
    let mut cfg = LiveConfig::new(dir, |dir| agent_settings::read_agents(dir).0);
    cfg.read_agents = Some(agent_settings::read_agents);
    cfg.when_closed = when_closed;
    let passed = launch_variables(option_env!("VECTORCRAFT_BUILD_CHANNEL"));
    cfg.launch =
        std::env::current_exe().ok().and_then(|cli| craft::automation::agents::launcher_with_env(&cli, vectorcraft_mcp::agents::APP_EXE, passed));
    cfg.headless = Box::new(|roots| match roots {
        Some(roots) => confined(roots),
        None => with_stores(Headless::with_document()),
    });
    cfg
}

/// Makes `h`'s `plugin.install` accept `grant` and `allowHeavy` when `allow` (`--allow-plugin-grants`).
fn accepting_grants(mut h: Headless, allow: bool) -> Headless {
    if allow {
        h.session.allow_plugin_grants_from_requests();
    }
    h
}

/// The stderr line `mcp --connect` prints: the flag works for one more release.
const CONNECT_DEPRECATED: &str = "vectorcraft-cli: --connect is deprecated and will be removed in a later release; plain `vectorcraft-cli mcp` finds the open VectorCraft window while agents may use it (Preferences › AI Integrations)";

/// `mcp`: the open VectorCraft window while the person lets agents use it (its own “Let AI agents use this window”, or
/// the ArtCraft Launcher's switch with the `AI-MCP` flag), found through its connection file on every tool call, otherwise a headless session
/// (`vectorcraft_mcp::agents`). `--headless`, the automation roots, `--allow-plugin-grants` and
/// `--safe-mode` (`safe_mode`: a running app loads its own plug-ins) always run headless.
/// `--connect ADDR` drives an app started with `vectorcraft --control PORT` (deprecated).
fn mcp(args: &[String], safe_mode: bool) -> Result<(), String> {
    if help_requested(args, &["--connect", "--when-closed", "--automation-read-root", "--automation-write-root"]) {
        return help();
    }
    let mut connect: Option<String> = None;
    let mut headless = false;
    let mut when_closed: Option<String> = None;
    let mut allow_grants = false;
    let (mut read_roots, mut write_roots): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        // The roots also come as `--flag=DIR`, as the other Craft apps take them.
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--automation-") || f == "--when-closed" => (f, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        match flag {
            "--connect" => connect = Some(it.next().cloned().ok_or("--connect needs an address")?),
            "--headless" => headless = true,
            "--when-closed" => when_closed = Some(inline.or_else(|| it.next().cloned()).ok_or("--when-closed needs launch, headless or error")?),
            "--allow-plugin-grants" => allow_grants = true,
            "--automation-read-root" | "--automation-write-root" => {
                let dir = inline.or_else(|| it.next().cloned()).ok_or_else(|| format!("{flag} needs a folder"))?;
                if flag == "--automation-read-root" { read_roots.push(dir) } else { write_roots.push(dir) }
            }
            other => return Err(format!("unknown mcp option `{other}`")),
        }
    }
    if headless && connect.is_some() {
        return Err("use either --connect or --headless".into());
    }
    if allow_grants && connect.is_some() {
        return Err("--allow-plugin-grants applies to the headless server; in a running app a person approves each plug-in".into());
    }
    if allow_grants && !(read_roots.is_empty() && write_roots.is_empty()) {
        return Err("--allow-plugin-grants can't be used with --automation-read-root or --automation-write-root: a server confined to folders has no plug-in store to record a grant in".into());
    }
    if safe_mode && connect.is_some() {
        return Err("--safe-mode runs a headless session without plug-ins; a running app loads its own: start it with `vectorcraft --safe-mode --control <port>`".into());
    }
    let when_closed = match when_closed.as_deref() {
        None => None,
        Some(choice) => {
            let parsed = WhenAppClosed::parse(choice).ok_or_else(|| format!("--when-closed must be launch, headless or error, not `{choice}`"))?;
            if connect.is_some() || headless || safe_mode || allow_grants || !(read_roots.is_empty() && write_roots.is_empty()) {
                return Err("--when-closed is for the open window of plain `mcp`; --connect, --headless, --safe-mode, --allow-plugin-grants and the automation roots never use it".into());
            }
            Some(parsed)
        }
    };
    let read: Vec<&Path> = read_roots.iter().map(Path::new).collect();
    let write: Vec<&Path> = write_roots.iter().map(Path::new).collect();
    let roots = AutomationRoots::new(&read, &write)?;
    if roots.is_some() && connect.is_some() {
        return Err("--automation-read-root and --automation-write-root confine the headless server; a running app enforces its own roots: start it with `vectorcraft --control <port> --automation-read-root <dir> --automation-write-root <dir>`"
            .into());
    }
    let backend: Box<dyn Backend> = if let Some(roots) = roots {
        // Every thread of this process, not only the server's: nothing reaches past the roots.
        file_access::confine_process(roots.clone());
        errln!("vectorcraft-cli: files confined: {}", roots.describe());
        Box::new(accepting_grants(confined(roots), allow_grants))
    } else if headless || safe_mode || allow_grants {
        Box::new(accepting_grants(with_stores(Headless::with_document()), allow_grants))
    } else if let Some(addr) = connect {
        errln!("{CONNECT_DEPRECATED}");
        // Explicit address: fail loudly if the app isn't there.
        let token = vectorcraft_mcp::control_token()?;
        Box::new(Remote::connect(&addr, &token).map_err(|e| format!("cannot connect to {addr}: {e}"))?)
    } else {
        match prefs_dir::prefs_dir() {
            Some(dir) => Box::new(LiveBackend::new(live_config(dir, when_closed))),
            // No settings folder (no home folder): no window can be found either, so `--when-closed error`
            // refuses rather than answering from a session the agent didn't ask for.
            None if when_closed == Some(WhenAppClosed::Error) => {
                return Err("VectorCraft's settings folder can't be found (no home folder), so its window can't be either: open VectorCraft, or run `mcp` without `--when-closed error`".into());
            }
            None => Box::new(with_stores(Headless::with_document())),
        }
    };
    errln!("vectorcraft-cli: MCP server on stdio ({})", backend.describe());
    // The binary owns the logger, not the library: installing one here keeps an embedder that
    // uses `vectorcraft_mcp` free to bring its own. Silent until a client sends logging/setLevel.
    vectorcraft_mcp::logging::install();
    let stdin = std::io::stdin();
    // The server reads and writes from threads of its own, so it takes the handles, not locks held here.
    Server::new(backend).serve(std::io::BufReader::new(stdin), std::io::stdout()).map_err(|e| e.to_string())
}

fn commands() -> Result<(), String> {
    let mut h = Headless::new();
    let v = h.call("engine.commands", json!({}))?;
    outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    Ok(())
}

fn convert(args: &[String]) -> Result<(), String> {
    let valued = [
        "--scale",
        "-s",
        "--ppi",
        "--width",
        "--height",
        "--background",
        "--artboard",
        "-a",
        "--range",
        "-r",
        "--decimals",
        "--ai-version",
        "--hidden-objects",
        "--transparent-images",
        "--legacy-name-encoding",
    ];
    if help_requested(args, &valued) {
        return help();
    }
    let mut files = vec![];
    let (mut artboard, mut range, mut outline_text, mut replace_lossy, mut editing_data, mut preserve_editing) =
        (None::<u64>, None::<String>, false, false, false, false);
    let mut size = RasterSize::default();
    let mut decimals = None::<u64>;
    let mut compress = false;
    // The encoding of a legacy `.ai`'s names that aren't UTF-8, passed on as `document.open`'s
    // `legacyNameEncoding`; the engine checks it.
    let mut legacy_names = None::<String>;
    // Legacy `.ai` options, passed on as the export's own (`aiVersion`, `hiddenObjects`,
    // `transparentImages`); the engine checks their values.
    let mut legacy: Vec<(&str, String)> = vec![];
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--scale" | "-s" => size.scale = Some(it.next().and_then(|v| v.parse().ok()).ok_or("--scale needs a number")?),
            "--ppi" => size.ppi = Some(positive("--ppi", it.next())?),
            "--width" => size.width = Some(positive("--width", it.next())?),
            "--height" => size.height = Some(positive("--height", it.next())?),
            "--background" => size.background = Some(background_flag(it.next())?),
            "--artboard" | "-a" => artboard = Some(it.next().and_then(|v| v.parse().ok()).ok_or("--artboard needs an index")?),
            "--range" | "-r" => range = Some(it.next().cloned().ok_or("--range needs artboards such as 1-3,5")?),
            "--outline-text" => outline_text = true,
            "--decimals" => decimals = Some(it.next().and_then(|v| v.parse::<u64>().ok()).ok_or("--decimals needs a number")?),
            "--replace-lossy" => replace_lossy = true,
            "--editing-data" => editing_data = true,
            "--preserve-editing" => preserve_editing = true,
            "--compress" => compress = true,
            "--legacy-name-encoding" => {
                legacy_names = Some(it.next().cloned().ok_or("--legacy-name-encoding needs an encoding such as windows-949")?);
            }
            "--ai-version" => legacy.push(("aiVersion", it.next().cloned().ok_or("--ai-version needs 16, 15, 14, 7 or pdf")?)),
            "--hidden-objects" => legacy.push(("hiddenObjects", it.next().cloned().ok_or("--hidden-objects needs layer, omit or visible")?)),
            "--transparent-images" => legacy.push(("transparentImages", it.next().cloned().ok_or("--transparent-images needs flatten or omit")?)),
            f => files.push(f.to_string()),
        }
    }
    let [input, output] = <[String; 2]>::try_from(files).map_err(|_| "convert needs IN and OUT")?;
    refuse_input_in_another_format(&input, &output)?;
    let format = vectorcraft_engine::cmd::fileio::format_for_name(&output);
    if compress && !format.is_some_and(|f| f.id == "vectorcraft") {
        return Err("--compress requires native VectorCraft output (.vectorcraft or .drawcraft)".into());
    }
    let template = is_template(&output);
    if template && (artboard.is_some() || range.is_some()) {
        return Err("a .ait template holds every artboard: --artboard and --range don't apply".into());
    }
    let mut h = Headless::new();
    let opened = if editing_data || legacy_names.is_some() {
        let mut params = json!({"path": input});
        if editing_data {
            params["editingData"] = json!("always");
        }
        if let Some(e) = &legacy_names {
            params["legacyNameEncoding"] = json!(e);
        }
        h.call("engine.execute", json!({"command": "document.open", "params": params})).map_err(|e| format!("open {input}: {e}"))?
    } else {
        h.call("app.open", json!({"path": input})).map_err(|e| format!("open {input}: {e}"))?
    };
    let (command, mut params) = if template {
        // Save as Template writes every artboard, with the .ai options.
        ("file.saveAsTemplate", json!({"path": output, "format": "ait", "outlineText": outline_text, "acknowledgeLoss": replace_lossy}))
    } else {
        let params = json!({"path": output, "artboard": artboard, "range": range, "acknowledgeLoss": replace_lossy});
        let mut params = with_pixel_scale(params, &output, &size);
        // An option the format doesn't read comes back in the warnings, so each goes out only
        // when it was asked for: `outlineText` with --outline-text, and `hiddenLayers` to the
        // formats that have it (SVG, PSD), where a conversion keeps hidden layers and objects,
        // written hidden.
        if outline_text {
            params["outlineText"] = json!(true);
        }
        if vectorcraft_engine::cmd::fileio::writable_format(None, Some(&output)).is_ok_and(|f| f.options.iter().any(|o| o.name == "hiddenLayers")) {
            params["hiddenLayers"] = json!(true);
        }
        if let Some(decimals) = decimals {
            params["decimals"] = json!(decimals);
        }
        if compress {
            params["compress"] = json!(true);
        }
        if format.is_some_and(|f| f.id == "pdf") {
            params["preserveEditing"] = json!(preserve_editing);
        }
        ("document.export", params)
    };
    for (key, value) in legacy {
        params[key] = json!(value);
    }
    // OUT can have become a link to IN while IN was read.
    refuse_input_in_another_format(&input, &output)?;
    let mut r = h.call("engine.execute", json!({"command": command, "params": params})).map_err(|e| format!("export {output}: {e}"))?;
    // What reading the input left out (a missing linked file, an unsupported filter…) matters as
    // much as what writing the output did.
    if let (Some(w), Some(out)) = (opened.get("warnings").filter(|w| w.as_array().is_some_and(|a| !a.is_empty())), r.as_object_mut()) {
        out.insert("importWarnings".into(), w.clone());
    }
    if preserve_editing
        && format.is_some_and(|f| f.id == "pdf")
        && let Some(obj) = r.as_object_mut()
    {
        // The export leaves the attachment out (with this warning) for --artboard or a --range
        // without every artboard; otherwise it writes it. Read that from the result, not the file.
        let skipped = vectorcraft_engine::cmd::fileio::pdf::EDITING_NEEDS_EVERY_ARTBOARD;
        let embedded = !obj.get("warnings").and_then(Value::as_array).is_some_and(|w| w.iter().any(|w| w.as_str() == Some(skipped)));
        if embedded {
            let note = "The PDF embeds the native VectorCraft document as an attachment (preserveEditing).";
            if let Some(Value::Array(w)) = obj.get_mut("warnings") {
                if !w.iter().any(|w| w.as_str() == Some(note)) {
                    w.push(json!(note));
                }
            } else {
                obj.insert("warnings".into(), json!([note]));
            }
        }
    }
    outln!("{r}");
    Ok(())
}

/// Is `path` a `.ait` template? `file.saveAsTemplate` writes it; exports don't.
fn is_template(path: &str) -> bool {
    vectorcraft_engine::cmd::fileio::format_for_name(path).is_some_and(|f| f.id == "ait")
}

/// The raster size and background options of `convert` and `run`: `--scale`, `--ppi`, `--width`,
/// `--height` and `--background`. The engine checks the background and applies the precedence
/// (width, then height, then ppi, then scale).
#[derive(Default)]
struct RasterSize {
    scale: Option<f64>,
    ppi: Option<f64>,
    width: Option<f64>,
    height: Option<f64>,
    background: Option<String>,
}

/// A pixel size or resolution flag's value: a positive finite number.
fn positive(flag: &str, raw: Option<&String>) -> Result<f64, String> {
    raw.and_then(|v| v.parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n > 0.0)
        .ok_or_else(|| format!("{flag} needs a positive finite number{}", raw.map(|r| format!(", not {r}")).unwrap_or_default()))
}

/// A `--background` value, checked when the flag is read so that a bad or missing value is refused
/// for every output format: transparent, none, white, black or a color the engine reads.
fn background_flag(raw: Option<&String>) -> Result<String, String> {
    let ok = raw.filter(|v| {
        ["transparent", "none", "white", "black"].iter().any(|k| v.eq_ignore_ascii_case(k))
            || vectorcraft_engine::cmd::color_value(&json!(v)).is_some()
    });
    ok.cloned().ok_or_else(|| {
        let got = raw.map(|r| format!(", not {r}")).unwrap_or_default();
        format!("--background needs transparent, none, white, black or a color such as #ff8800{got}")
    })
}

/// The export `params` for `path`, with explicit raster size options only for raster formats.
/// DXF has a `scale` of its own (drawing units per unit), which would resize the drawing and leave
/// its units unset.
fn with_pixel_scale(mut params: Value, path: &str, size: &RasterSize) -> Value {
    if vectorcraft_engine::cmd::fileio::writable_format(None, Some(path)).is_ok_and(|f| f.raster) {
        if let Some(scale) = size.scale {
            params["scale"] = json!(scale);
        }
        if let Some(ppi) = size.ppi {
            params["ppi"] = json!(ppi);
        }
        if let Some(width) = size.width {
            params["width"] = json!(width);
        }
        if let Some(height) = size.height {
            params["height"] = json!(height);
        }
        if let Some(background) = &size.background {
            params["background"] = json!(background);
        }
    }
    params
}

fn info(args: &[String]) -> Result<(), String> {
    let file = args.first().ok_or("info needs a FILE")?;
    let mut h = Headless::new();
    let opened = h.call("app.open", json!({"path": file})).map_err(|e| format!("open {file}: {e}"))?;
    let base = h.call("engine.execute", json!({"command": "file.info", "params": {}}))?;
    let doc = h.session.doc().map_err(|e| e.to_string())?.doc.clone();
    let mut kinds: std::collections::BTreeMap<&'static str, usize> = Default::default();
    // Ruler guides are not counted among the objects.
    doc.walk(|n| {
        if !n.is_ruler_guide() {
            *kinds.entry(n.kind_label()).or_default() += 1;
        }
    });
    let fonts = h.call("engine.execute", json!({"command": "text.fonts", "params": {}})).unwrap_or(Value::Null);
    let artboards: Vec<Value> =
        doc.artboards.iter().map(|a| json!({"name": a.name, "rect": [a.rect.x0, a.rect.y0, a.rect.width(), a.rect.height()]})).collect();
    // What didn't come in as it was (an EPS read from its preview says why).
    let v = json!({"file": file, "warnings": opened["warnings"], "info": base, "artboards": artboards, "kinds": kinds, "fonts": fonts});
    outln!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
    Ok(())
}

/// Largest file `thumbnail` opens, in bytes on disk.
const THUMBNAIL_MAX_FILE: u64 = 256 << 20;
/// Largest `--size` of `thumbnail`: the thumbnail standard's largest size, xx-large.
const THUMBNAIL_MAX_SIZE: u32 = 1024;
/// `--size` when it isn't given: the thumbnail standard's large size.
const THUMBNAIL_DEFAULT_SIZE: u32 = 256;
/// Longest `thumbnail` runs before it exits without writing OUT.
const THUMBNAIL_TIME: std::time::Duration = std::time::Duration::from_secs(20);

/// `thumbnail`: the PNG a Linux file manager shows for a document, run through the
/// `.thumbnailer` entry in `packaging/linux`
/// (<https://specifications.freedesktop.org/thumbnail-spec/latest/creation.html>), and the
/// picture the Windows thumbnail handler (`apps/vectorcraft-thumbnail-handler`) gives Explorer.
fn thumbnail(args: &[String]) -> Result<(), String> {
    if help_requested(args, &["--size", "-s"]) {
        return help();
    }
    let mut files = vec![];
    let mut size = THUMBNAIL_DEFAULT_SIZE;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--size" | "-s" => {
                size = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|n| (1..=THUMBNAIL_MAX_SIZE).contains(n))
                    .ok_or_else(|| format!("--size needs a number of pixels from 1 to {THUMBNAIL_MAX_SIZE}"))?;
            }
            other if other.starts_with('-') => return Err(format!("unknown thumbnail option `{other}`")),
            f => files.push(f),
        }
    }
    let [input, output] = <[&str; 2]>::try_from(files).map_err(|_| "thumbnail needs IN and OUT")?;
    vectorcraft_engine::file_access::check_name(output)?;
    // A DWG worker ends by then too, so the exit below leaves no conversion running.
    vectorcraft_engine::dwg::use_own_worker_for(THUMBNAIL_TIME);
    limit_thumbnail_time(std::thread::Builder::new())?;
    refuse_input_as_thumbnail(input, output)?;
    let len = std::fs::metadata(input).map_err(|e| format!("{input}: {e}"))?.len();
    if len > THUMBNAIL_MAX_FILE {
        return Err(format!("{input}: larger than {} MiB", THUMBNAIL_MAX_FILE >> 20));
    }
    if let Some(png) = embedded_thumbnail(input, size) {
        return write_thumbnail(input, output, &png);
    }
    // Opened as the app opens it: the fonts it carries, its type measured, its linked files read.
    let mut h = Headless::new();
    h.call("app.open", json!({"path": input})).map_err(|e| format!("{input}: {e}"))?;
    let doc = &h.session.doc().map_err(|e| e.to_string())?.doc;
    let left_out = vectorcraft_render::made_art_left_out();
    let img = vectorcraft_render::encode::first_artboard(doc, size);
    if vectorcraft_render::made_art_left_out() != left_out {
        errln!("{input}: the thumbnail leaves out some of the art that blends and effects make");
    }
    // A picture without a visible pixel is an error, and the file manager keeps the file's icon.
    let img =
        img.filter(|img| img.pixels.as_chunks::<4>().0.iter().any(|px| px[3] != 0)).ok_or_else(|| format!("{input}: the document shows nothing"))?;
    let png = img.to_png().map_err(|e| format!("{input}: {e}"))?;
    write_thumbnail(input, output, &png)
}

/// Writes the PNG `png` to `output`. `output` is compared with `input` once more right before it is
/// replaced: it can have become another name of the drawing since `thumbnail` started.
fn write_thumbnail(input: &str, output: &str, png: &[u8]) -> Result<(), String> {
    let checked_replace = |tmp: &Path, out: &Path| {
        refuse_input_as_thumbnail(input, output).map_err(std::io::Error::other)?;
        replace(tmp, out)
    };
    write_whole(Path::new(output), png, checked_replace, &mut std::io::stderr()).map_err(|e| format!("{output}: {e}"))
}

/// An error when `output` is the file `input`, under any name: a thumbnail would replace the drawing.
fn refuse_input_as_thumbnail(input: &str, output: &str) -> Result<(), String> {
    if vectorcraft_engine::cmd::fileio::same_file(input, output) {
        return Err(format!("{input} and {output} are the same file: the thumbnail would replace the drawing, so OUT needs another name"));
    }
    Ok(())
}

/// An error when `output` is the file `input` and its name doesn't have the extension of the format
/// `input` is named for (a link to it, or a drawing without an extension, which an export would
/// write as PNG): the export would replace the drawing with another format. In its own format, a
/// drawing may be written in place.
fn refuse_input_in_another_format(input: &str, output: &str) -> Result<(), String> {
    use vectorcraft_engine::cmd::fileio::{format_for_name, same_file};
    let id = |path: &str| format_for_name(path).map(|f| f.id);
    // OUT without an extension is written as PNG.
    let written = id(output).or_else(|| Path::new(output).extension().is_none().then_some("png"));
    let in_its_format = id(input).is_some() && id(input) == written;
    if !in_its_format && same_file(input, output) {
        return Err(format!(
            "{input} and {output} are the same file: the export would replace the drawing with another format, so OUT needs another name"
        ));
    }
    Ok(())
}

/// Puts `tmp` in place of `out`. On Windows `out` keeps its access control list, attributes and streams.
fn replace(tmp: &Path, out: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    return vectorcraft_format::replace_keeping_permissions(tmp, out);
    #[cfg(not(windows))]
    std::fs::rename(tmp, out)
}

/// Ends the process once [`THUMBNAIL_TIME`] is up, wherever the work is: OUT is written whole or not
/// at all. The error says that the system did not start the thread, made by `timer`, that waits for
/// the time.
fn limit_thumbnail_time(timer: std::thread::Builder) -> Result<(), String> {
    let started = timer.spawn(|| {
        std::thread::sleep(THUMBNAIL_TIME);
        errln!("vectorcraft-cli: thumbnail: took longer than {} seconds", THUMBNAIL_TIME.as_secs());
        std::process::exit(1);
    });
    started.map(drop).map_err(|e| format!("thumbnail: the time limit could not start: {e}"))
}

/// The PNG `thumbnail` writes for a native document or template at `input` from the preview it
/// embeds (saved with the Preview option), scaled down to `size` pixels on its longer side without
/// opening the document. `None` when the file isn't one of those, has no preview, has one smaller
/// than `size` or without a visible pixel, or can't be read: `thumbnail` then opens the document.
fn embedded_thumbnail(input: &str, size: u32) -> Option<Vec<u8>> {
    let ext = Path::new(input).extension().and_then(|e| e.to_str())?;
    if !vectorcraft_format::is_native_or_template_ext(ext) {
        return None;
    }
    let bytes = vectorcraft_quicklook::read_file(Path::new(input), THUMBNAIL_MAX_FILE).ok()?;
    let picture = vectorcraft_quicklook::thumbnail_down_to(&bytes, size).ok()??;
    if !picture.rgba.as_chunks::<4>().0.iter().any(|px| px[3] != 0) {
        return None;
    }
    picture.to_png().ok()
}

/// Writes `bytes` to a temporary file beside `out` and moves it over `out` with `rename`. When the
/// temporary file can't be written or `rename` fails, this returns the error, removes the temporary
/// file and leaves `out` unchanged; it never copies into `out`. When the temporary file can't be
/// removed, a message on `log` (stderr) names it, and the error returned is still the first one. An
/// error of `rename` that names the file with the new content removes nothing.
fn write_whole(out: &Path, bytes: &[u8], rename: impl FnOnce(&Path, &Path) -> std::io::Result<()>, log: &mut impl Write) -> std::io::Result<()> {
    let name = out.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a file name"))?;
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(".{}.tmp", std::process::id()));
    let tmp = out.with_file_name(tmp_name);
    // A file already at `tmp` is not this run's: the error leaves it in place.
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let written = f.write_all(bytes).and_then(|()| vectorcraft_format::sync_file(&f));
    drop(f);
    let written = written.and_then(|()| rename(&tmp, out));
    if written.as_ref().is_err_and(|e| !vectorcraft_format::names_kept_content(e)) {
        // Best effort: the temporary file is all there is to clean up.
        if let Err(e) = std::fs::remove_file(&tmp) {
            let _ = writeln!(log, "vectorcraft-cli: can't remove {}: {e}", tmp.display());
        }
    }
    written
}

enum Step {
    Cmd(String, Value),
    Export(String),
}

/// Most bytes `run --commands` reads from a file or standard input: the steps are untrusted input.
const MAX_COMMANDS_BYTES: u64 = 64 * 1024 * 1024;
/// Most steps one `run --commands` takes.
const MAX_COMMANDS_STEPS: usize = 100_000;

/// The text of `--commands source`: the file `source`, or standard input for `-`, refused past
/// [`MAX_COMMANDS_BYTES`].
fn read_commands(source: &str) -> Result<String, String> {
    use std::io::Read;
    let mut bytes = vec![];
    let read = if source == "-" {
        std::io::stdin().lock().take(MAX_COMMANDS_BYTES + 1).read_to_end(&mut bytes)
    } else {
        std::fs::File::open(source).and_then(|f| f.take(MAX_COMMANDS_BYTES + 1).read_to_end(&mut bytes))
    };
    read.map_err(|e| format!("--commands {source}: {e}"))?;
    if bytes.len() as u64 > MAX_COMMANDS_BYTES {
        return Err(format!("--commands {source}: more than {} MiB of steps", MAX_COMMANDS_BYTES / (1024 * 1024)));
    }
    String::from_utf8(bytes).map_err(|_| format!("--commands {source}: not UTF-8 text"))
}

/// The steps of `--commands source` from its `text`: a JSON array of `{"command": ID, "params":
/// {…}}` objects (`"id"` may stand for `"command"`, as in MCP's `command_batch`), or one such object
/// per line (JSON Lines, blank lines skipped). `first` is the run's index of the first of them
/// (the `N` of `"$N"`), which an error names with the entry's place in the text.
fn parse_commands(source: &str, text: &str, first: usize) -> Result<Vec<Step>, String> {
    // Notepad on Windows starts UTF-8 files with a byte order mark.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let too_many = || format!("--commands {source}: more than {MAX_COMMANDS_STEPS} steps");
    // Each entry with where it is in the text: its line for JSON Lines.
    let mut entries: Vec<(Option<usize>, Value)> = vec![];
    if text.trim_start().starts_with('[') {
        let v: Value = serde_json::from_str(text).map_err(|e| format!("--commands {source}: {e}"))?;
        let Value::Array(items) = v else { return Err(format!("--commands {source}: not a JSON array")) };
        if items.len() > MAX_COMMANDS_STEPS {
            return Err(too_many());
        }
        entries.extend(items.into_iter().map(|v| (None, v)));
    } else {
        for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
            if entries.len() == MAX_COMMANDS_STEPS {
                return Err(too_many());
            }
            let v = serde_json::from_str(line).map_err(|e| format!("--commands {source}: step {} (line {}): {e}", first + entries.len(), n + 1))?;
            entries.push((Some(n + 1), v));
        }
    }
    entries
        .into_iter()
        .enumerate()
        .map(|(k, (line, v))| {
            command_step(v).map_err(|e| {
                let place = line.map_or_else(|| format!("entry {}", k + 1), |l| format!("line {l}"));
                format!("--commands {source}: step {} ({place}): {e}", first + k)
            })
        })
        .collect()
}

/// The step of one `--commands` entry, `{"command": ID, "params": {…}}`.
fn command_step(v: Value) -> Result<Step, String> {
    let Value::Object(mut o) = v else { return Err("a step must be an object such as {\"command\": \"select.all\", \"params\": {}}".into()) };
    let id = match (o.remove("command"), o.remove("id")) {
        (Some(Value::String(id)), None) | (None, Some(Value::String(id))) => id,
        (Some(_), Some(_)) => return Err("give `command` or `id`, not both".into()),
        (None, None) => return Err("no `command`".into()),
        _ => return Err("`command` must be a string, a command id".into()),
    };
    let params = match o.remove("params") {
        None | Some(Value::Null) => json!({}),
        Some(p @ Value::Object(_)) => p,
        Some(_) => return Err(format!("`params` of {id} must be a JSON object")),
    };
    if let Some(key) = o.keys().next() {
        return Err(format!("unknown key `{key}`: a step has `command` (or `id`) and `params`"));
    }
    Ok(Step::Cmd(id, params))
}

/// Run [`refuse_input_in_another_format`] for each export before any step runs, reporting errors
/// with the export's zero-based step index.
fn refuse_exports_over_input(input: &str, steps: &[Step]) -> Result<(), String> {
    steps.iter().enumerate().try_for_each(|(n, step)| match step {
        Step::Export(output) => refuse_input_in_another_format(input, output).map_err(|e| format!("step {n}: export {output}: {e}")),
        Step::Cmd(..) => Ok(()),
    })
}

/// Runs one `--export path` of `run`. `path` is compared with the drawing `input` once more: it can
/// have become a link to it since the run started.
fn export_step(h: &mut Headless, input: Option<&str>, path: &str, size: &RasterSize) -> Result<Value, String> {
    if let Some(input) = input {
        refuse_input_in_another_format(input, path)?;
    }
    if is_template(path) {
        h.call("engine.execute", json!({"command": "file.saveAsTemplate", "params": {"path": path, "format": "ait"}}))
    } else {
        h.call("app.export", with_pixel_scale(json!({"path": path}), path, size))
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let valued = [
        "--in",
        "-i",
        "--cmd",
        "-c",
        "--params",
        "-p",
        "--commands",
        "--export",
        "-o",
        "--scale",
        "-s",
        "--ppi",
        "--width",
        "--height",
        "--background",
    ];
    if help_requested(args, &valued) {
        return help();
    }
    let mut input: Option<String> = None;
    let mut steps: Vec<Step> = vec![];
    // The step of the `--cmd` just given, which a `--params` sets.
    let mut params_for: Option<usize> = None;
    let mut stdin_read = false;
    let mut size = RasterSize::default();
    let mut allow_grants = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |what: &str| it.next().cloned().ok_or_else(|| format!("{a} needs {what}"));
        match a.as_str() {
            "--in" | "-i" => input = Some(val("a file")?),
            "--cmd" | "-c" => {
                steps.push(Step::Cmd(val("a command id")?, json!({})));
                params_for = Some(steps.len() - 1);
            }
            "--params" | "-p" => {
                let raw = val("JSON")?;
                let p: Value = serde_json::from_str(&raw).map_err(|e| format!("--params {raw}: {e}"))?;
                if !p.is_object() {
                    return Err(format!("--params must be a JSON object, got {raw}"));
                }
                match params_for.and_then(|i| steps.get_mut(i)) {
                    Some(Step::Cmd(_, params)) => *params = p,
                    _ => return Err("--params must follow a --cmd".into()),
                }
            }
            "--commands" => {
                let source = val("a file, or - for standard input")?;
                if source == "-" && std::mem::replace(&mut stdin_read, true) {
                    return Err("--commands - is given twice: standard input is read once".into());
                }
                let text = read_commands(&source)?;
                let read = parse_commands(&source, &text, steps.len())?;
                steps.extend(read);
                params_for = None;
            }
            "--export" | "-o" => {
                steps.push(Step::Export(val("a file")?));
                params_for = None;
            }
            "--allow-plugin-grants" => allow_grants = true,
            "--scale" | "-s" => {
                let raw = val("a number")?;
                size.scale = Some(raw.parse::<f64>().map_err(|_| format!("--scale {raw}: not a number"))?);
            }
            "--ppi" | "--width" | "--height" => {
                let raw = val("a number")?;
                let n = raw
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite() && *n > 0.0)
                    .ok_or_else(|| format!("{a} {raw}: needs a positive finite number"))?;
                match a.as_str() {
                    "--ppi" => size.ppi = Some(n),
                    "--width" => size.width = Some(n),
                    _ => size.height = Some(n),
                }
            }
            "--background" => size.background = Some(background_flag(Some(&val("a background")?))?),
            other => return Err(format!("unknown run option `{other}`")),
        }
    }

    if let Some(input) = &input {
        refuse_exports_over_input(input, &steps)?;
    }
    let mut h = accepting_grants(with_stores(Headless::new()), allow_grants);
    let mut out = std::io::stdout().lock();
    // A reader that stopped early (a closed pipe) isn't an error, and the batch goes on: its later
    // steps (an export…) still run, unprinted.
    let mut closed = false;
    let mut emit = |v: Value| {
        if closed {
            return Ok(());
        }
        match writeln!(out, "{v}") {
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
                closed = true;
                Ok(())
            }
            r => r.map_err(|e| e.to_string()),
        }
    };
    if let Some(path) = &input {
        let r = h.call("app.open", json!({"path": path})).map_err(|e| format!("open {path}: {e}"))?;
        emit(json!({"step": "open", "path": path, "result": r}))?;
    } else if !matches!(steps.first(), Some(Step::Cmd(id, _)) if id == "file.new") {
        h.ensure_document();
    }
    // Each step's result, for later steps to refer to (`"$1.id"`, see `vectorcraft_engine::steps`).
    let mut results = vec![];
    for step in steps {
        // The step's index, as `"$N"` names its result.
        let n = results.len();
        let r = match step {
            Step::Cmd(id, params) => {
                let params = vectorcraft_engine::steps::resolve(&params, &results).map_err(|e| format!("step {n} ({id}): {e}"))?;
                let r = h.call("engine.execute", json!({"command": id, "params": params})).map_err(|e| format!("step {n} ({id}): {e}"))?;
                emit(json!({"step": "cmd", "command": id, "result": r}))?;
                r
            }
            Step::Export(path) => {
                let r = export_step(&mut h, input.as_deref(), &path, &size).map_err(|e| format!("step {n}: export {path}: {e}"))?;
                emit(json!({"step": "export", "result": r}))?;
                r
            }
        };
        results.push(r);
    }
    Ok(())
}

fn bench(args: &[String]) -> Result<(), String> {
    if help_requested(args, &["--size", "--iters"]) {
        return help();
    }
    let mut file = None;
    let (mut w, mut h, mut iters) = (2880u32, 1800u32, 5u32);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--size" => {
                let v = it.next().ok_or("--size needs WxH")?;
                let (a, b) = v.split_once('x').ok_or("--size needs WxH")?;
                w = a.parse().map_err(|_| "bad width")?;
                h = b.parse().map_err(|_| "bad height")?;
            }
            "--iters" => iters = it.next().and_then(|v| v.parse().ok()).ok_or("--iters needs a number")?,
            f if file.is_none() => file = Some(f.to_string()),
            other => return Err(format!("unknown bench option `{other}`")),
        }
    }
    let file = file.ok_or("bench needs a FILE")?;
    let mut hl = Headless::new();
    hl.call("app.open", json!({ "path": file })).map_err(|e| format!("open {file}: {e}"))?;
    let doc = hl.session.doc().map_err(|e| e.to_string())?.doc.clone();
    let b = doc.artboards.first().map(|a| a.rect).ok_or("document has no artboard")?;
    let z = (w as f64 / b.width()).min(h as f64 / b.height()) * 0.95;
    let view = craft_geom::Affine::translate((w as f64 / 2.0, h as f64 / 2.0))
        * craft_geom::Affine::scale(z)
        * craft_geom::Affine::translate(-b.center().to_vec2());
    let opts = vectorcraft_render::RenderOptions::default();
    outln!("{file}: {} nodes, {w}x{h}", doc.layers.iter().map(|l| l.count()).sum::<usize>());
    for threads in [vectorcraft_render::default_threads(), 0] {
        let mut r = vectorcraft_render::Renderer::new();
        r.threads = threads;
        r.render(&doc, w, h, view, &opts);
        let t = std::time::Instant::now();
        for _ in 0..iters {
            r.render(&doc, w, h, view, &opts);
        }
        outln!(
            "  threads {threads}: {:.1} ms/frame (drawn {}, culled {})",
            t.elapsed().as_secs_f64() * 1000.0 / iters as f64,
            r.stats.drawn,
            r.stats.culled
        );
    }
    Ok(())
}

#[cfg(test)]
mod live_config_tests {
    use super::*;

    #[test]
    fn the_app_gets_the_settings_folder_variable_except_a_nightly() {
        for channel in [None, Some("stable")] {
            assert_eq!(launch_variables(channel), ["VECTORCRAFT_CONFIG_DIR"], "{channel:?}");
        }
        assert_eq!(launch_variables(Some("nightly-v1")), <[&str; 0]>::default());
    }

    // Without the suite's AI-MCP flag, “Let AI agents use this window” saved in agents.json lets
    // agents in: while the app is closed, plain `mcp` follows the saved closed-app choice instead of
    // running a headless session.
    #[test]
    fn the_saved_consent_applies_the_closed_app_choice() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let saved = r#"{"connectAgents": true, "whenAppClosed": "error"}"#;
        std::fs::write(dir.path().join(agent_settings::SETTINGS_FILE), saved).unwrap_or_else(|e| panic!("{e}"));
        let mut cfg = live_config(dir.path().to_path_buf(), None);
        cfg.allowed = |connect_agents| craft::automation::agents::agents_allowed(false, false, connect_agents);
        let e = LiveBackend::new(cfg).call("document.inspect", json!({})).unwrap_err();
        assert!(e.contains("isn't running"), "{e}");
    }
}

#[cfg(all(test, any(unix, windows)))]
mod text_args_tests {
    use std::ffi::OsString;

    use super::text_args;

    /// `a` + a byte (Unix) or an unpaired surrogate (Windows) that is not valid Unicode + `.svg`.
    fn not_unicode() -> OsString {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt as _;
            OsString::from_vec(b"a\xff.svg".to_vec())
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt as _;
            OsString::from_wide(&[u16::from(b'a'), 0xD800, u16::from(b'.'), u16::from(b's'), u16::from(b'v'), u16::from(b'g')])
        }
    }

    #[test]
    fn an_argument_that_is_not_unicode_is_an_error_not_a_panic() {
        let e = text_args([OsString::from("convert"), not_unicode(), OsString::from("out.png")]).unwrap_err();
        assert_eq!(e, "argument 2 is not valid Unicode");
    }

    #[test]
    fn unicode_arguments_pass_unchanged() {
        let args = text_args(["info", "画像 é.svg"].map(OsString::from)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(args, ["info", "画像 é.svg"]);
    }
}

#[cfg(all(test, target_pointer_width = "64"))]
mod thumbnail_time_tests {
    use super::limit_thumbnail_time;

    #[test]
    fn a_time_limit_that_cannot_start_is_an_error_not_a_panic() {
        // (No system has room for a stack this large.)
        let refused = std::thread::Builder::new().stack_size(1 << 62);
        let e = limit_thumbnail_time(refused).unwrap_err();
        assert!(e.contains("time limit could not start"), "{e}");
    }
}

#[cfg(test)]
mod write_whole_tests {
    use super::{replace, write_whole};

    #[test]
    fn a_temporary_file_that_the_error_names_is_kept() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let out = dir.path().join("out.png");
        let mut kept = None;
        let refuse = |tmp: &std::path::Path, _: &std::path::Path| {
            kept = Some(tmp.to_path_buf());
            Err(std::io::Error::other(vectorcraft_format::OverwriteError(format!("the new content is kept in {}", tmp.display()))))
        };
        assert!(write_whole(&out, b"new picture", refuse, &mut std::io::sink()).is_err());
        let kept = kept.unwrap_or_else(|| panic!("nothing was put in place"));
        assert_eq!(std::fs::read(kept).unwrap_or_else(|e| panic!("{e}")), b"new picture");
    }

    #[test]
    fn a_failed_rename_leaves_out_unchanged_and_no_temporary_file() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let out = dir.path().join("out.png");
        std::fs::write(&out, b"old").unwrap_or_else(|e| panic!("{e}"));
        let mut log = vec![];
        let refused = write_whole(&out, b"new picture", |_, _| Err(std::io::Error::other("refused")), &mut log);
        assert!(refused.is_err());
        assert!(log.is_empty(), "{}", String::from_utf8_lossy(&log));
        assert_eq!(std::fs::read(&out).unwrap_or_else(|e| panic!("{e}")), b"old");
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap_or_else(|e| panic!("{e}")).flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["out.png"]);
    }

    /// A temporary file that can't be removed is named in a message. The error returned stays the
    /// rename's, also when the message can't be written.
    #[test]
    fn a_temporary_file_that_cannot_be_removed_is_reported() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let out = dir.path().join("out.png");
        // Removing a folder as a file fails on every system.
        let replace_with_a_folder = |tmp: &std::path::Path, _: &std::path::Path| {
            std::fs::remove_file(tmp)?;
            std::fs::create_dir(tmp)?;
            Err(std::io::Error::other("refused"))
        };
        let mut log = vec![];
        let refused = write_whole(&out, b"new picture", replace_with_a_folder, &mut log);
        assert_eq!(refused.map_err(|e| e.to_string()), Err("refused".to_string()));
        let tmp = dir.path().join(format!(".out.png.{}.tmp", std::process::id()));
        let log = String::from_utf8_lossy(&log);
        assert!(log.starts_with(&format!("vectorcraft-cli: can't remove {}: ", tmp.display())), "{log}");

        std::fs::remove_dir(&tmp).unwrap_or_else(|e| panic!("{e}"));
        // An empty slice takes no bytes: every write to it fails.
        let mut full: &mut [u8] = &mut [];
        let refused = write_whole(&out, b"new picture", replace_with_a_folder, &mut full);
        assert_eq!(refused.map_err(|e| e.to_string()), Err("refused".to_string()));
    }

    #[test]
    fn a_file_already_at_the_temporary_name_is_kept() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let out = dir.path().join("out.png");
        let tmp = dir.path().join(format!(".out.png.{}.tmp", std::process::id()));
        std::fs::write(&tmp, b"someone else's").unwrap_or_else(|e| panic!("{e}"));
        let mut log = vec![];
        assert!(write_whole(&out, b"new picture", |tmp, out| std::fs::rename(tmp, out), &mut log).is_err());
        // Nothing of this run's is there to remove, so there is no message.
        assert!(log.is_empty(), "{}", String::from_utf8_lossy(&log));
        assert_eq!(std::fs::read(&tmp).unwrap_or_else(|e| panic!("{e}")), b"someone else's");
        assert!(!out.exists());
    }

    /// OUT that became a link to IN after `thumbnail` started is not replaced, and no temporary
    /// file stays.
    #[test]
    fn a_thumbnail_is_not_moved_over_its_input() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let (input, output) = (dir.path().join("drawing.svg"), dir.path().join("out.png"));
        std::fs::write(&input, b"drawing").unwrap_or_else(|e| panic!("{e}"));
        std::fs::hard_link(&input, &output).unwrap_or_else(|e| panic!("{e}"));
        for out in [&input, &output] {
            let refused = super::write_thumbnail(&input.to_string_lossy(), &out.to_string_lossy(), b"new picture");
            assert!(refused.is_err_and(|e| e.contains("same file")), "{out:?}");
            assert_eq!(std::fs::read(out).unwrap_or_else(|e| panic!("{e}")), b"drawing", "{out:?}");
        }
        // An `--export` step compares them again too.
        let mut h = super::Headless::new();
        h.ensure_document();
        let refused = super::export_step(&mut h, Some(&input.to_string_lossy()), &output.to_string_lossy(), &super::RasterSize::default());
        assert!(refused.is_err_and(|e| e.contains("same file")));
        assert_eq!(std::fs::read(&input).unwrap_or_else(|e| panic!("{e}")), b"drawing");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap_or_else(|e| panic!("{e}")).count(), 2);
    }

    #[test]
    fn a_rename_replaces_out() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let out = dir.path().join("out.png");
        std::fs::write(&out, b"old").unwrap_or_else(|e| panic!("{e}"));
        write_whole(&out, b"new picture", replace, &mut std::io::sink()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(std::fs::read(&out).unwrap_or_else(|e| panic!("{e}")), b"new picture");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap_or_else(|e| panic!("{e}")).count(), 1);
    }
}
