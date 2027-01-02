//! The app's own interface install for tests: the runtime, the fonts and the root theme the app
//! gives a real window, so a test lays text out and paints in the app's look; and the frame the
//! hosts run.
//!
//! This crate's tests use it, and so do `vectorcraft-ui-egui-tests-canvas`, `-dialogs` and `-panels`,
//! the crates of the interface tests that need only public items and the [`steps`], which turn on the
//! feature `testing`. A test that needs another private item stays in this crate, beside the code it
//! tests.

// Test support only: a failed setup or assertion must panic, like `assert!`, so the shipped-code
// ban on panicking (AGENTS.md › Robustness) doesn't apply here.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod actions;
pub mod background;
pub mod black_on_screen;
pub mod clipboard;
pub mod control_bar;
pub mod folder;
pub mod labels;
pub mod panel_harness;
pub mod picks;
pub mod steps;
pub mod synthetic;

use craft::ui::runtime::frame::{FrameInput, set_input, take_output};
use craft::ui::shell::embed;
use vectorcraft_engine::script::folder::Clock;

/// Installed plug-ins are process-wide. Tests that install filter plug-ins under a name another
/// test also installs, or that check how plug-ins sharing a name are told apart, hold this lock
/// while their plug-ins are installed, so each sees only its own plug-ins under that name.
pub static SHARED_PLUGIN_NAMES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Formats a decimal fixture with the system region used by the UI.
pub fn regional_text(text: &str) -> String {
    let decimal = craft::i18n::Format::new(&craft::i18n::Region::system(), craft::i18n::Digits::Latin).number_ungrouped(0.1, 1);
    let mark = decimal.strip_prefix('0').unwrap().strip_suffix('1').unwrap();
    text.replace('.', mark)
}

/// Whether this program is the test program of one of the crates `vectorcraft-ui-egui-tests-*`. Cargo
/// turns the feature `testing` on for every program of a build that has one of them, so what the
/// interface does otherwise in a test (it draws and opens on the frame's thread, in English) is asked
/// here while it runs.
#[cfg(not(test))]
pub(crate) fn in_test_crate() -> bool {
    static IN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *IN.get_or_init(|| std::env::current_exe().is_ok_and(|exe| is_test_crate(&exe)))
}

/// Whether `exe` is named as Cargo names the test program of a crate `vectorcraft-ui-egui-tests-*`.
fn is_test_crate(exe: &std::path::Path) -> bool {
    exe.file_stem().and_then(std::ffi::OsStr::to_str).is_some_and(|name| name.starts_with("vectorcraft_ui_egui_tests_"))
}

/// The app and the test programs of other crates run the interface as a person's app does, also when the build turns on
/// the feature `testing` for them.
#[test]
fn only_the_crate_of_the_interface_tests_runs_it_as_a_test() {
    for (exe, is) in [
        ("target/debug/deps/vectorcraft_ui_egui_tests_panels-0a1b2c", true),
        ("target/debug/deps/vectorcraft_ui_egui_tests_canvas-0a1b2c.exe", true),
        ("target/debug/deps/vectorcraft_ui_egui-0a1b2c", false),
        ("target/debug/vectorcraft", false),
        ("vectorcraft_ui_egui_tests_panels-0a1b2c/vectorcraft.exe", false),
    ] {
        assert_eq!(is_test_crate(std::path::Path::new(exe)), is, "{exe}");
    }
}

/// Installs the runtime with a window system that has no OS services, the app's interface fonts
/// ([`crate::ui_fonts`]) and its root values from the default preferences on `ctx`, as the hosts
/// and [`crate::VectorcraftApp::frame_input`] do. A fixture's context has the runtime already and
/// gets the fonts alone.
pub fn install(ctx: &egui::Context) {
    let fonts = crate::ui_fonts();
    crate::VectorcraftApp::install_failed_copy_pastes(ctx);
    if embed::install(ctx, craft::ui::testing::install_spec(), &fonts).is_err() {
        fonts.install(ctx);
    }
    let prefs = vectorcraft_engine::Prefs::default();
    let print = crate::state::print_ppi(prefs.display_print_size, None);
    set_input(ctx, FrameInput::new(crate::app::root_env(&prefs, 1.0, print)));
}

/// `app` shown in a window of its own: its context is the one every frame of the test runs on, so its dialogs open on
/// the window's host, focus and drags last from frame to frame, and the access tree is on for the tests that find a
/// control by its role.
pub fn windowed(app: crate::VectorcraftApp) -> crate::VectorcraftApp {
    windowed_in(app, &window_context())
}

/// The context of a window [`windowed`] shows an app in, with the access tree on. A test that makes a new app for each
/// item can show each one in the same window with [`windowed_in`].
pub fn window_context() -> egui::Context {
    let ctx = ui_context();
    ctx.enable_accesskit();
    ctx
}

/// `app` shown in the window of `ctx`, as [`windowed`] shows it in a window of its own. Its listings of the Scripts and
/// Startup Scripts folders take no time, unless the session already has a fixed clock for them: by the real time, a
/// listing on a busy computer can reach its time limit and leave out the test's scripts. A test that needs the real time
/// sets [`Clock::Wall`] on the app this returns.
pub fn windowed_in(mut app: crate::VectorcraftApp, ctx: &egui::Context) -> crate::VectorcraftApp {
    app.ui_ctx = Some(ctx.clone());
    if app.session.script_listing_clock() == Clock::Wall {
        app.session.set_script_listing_clock(Clock::Fixed(std::time::Duration::ZERO));
    }
    app
}

/// A listing by the real time leaves out scripts on a busy computer, and a test of the time limit sets its own clock.
#[test]
fn a_windowed_apps_script_listings_take_no_time_unless_their_clock_is_fixed() {
    let late = Clock::Fixed(vectorcraft_engine::script::folder::MAX_SCAN * 2);
    for (given, want) in [(Clock::Wall, Clock::Fixed(std::time::Duration::ZERO)), (late, late)] {
        let mut session = vectorcraft_engine::Session::new();
        session.set_script_listing_clock(given);
        let app = windowed(crate::VectorcraftApp::new(session, crate::Services::default()));
        assert_eq!(app.session.script_listing_clock(), want);
    }
}

/// Sets the number region for the window and the host its app supplies on later frames.
#[cfg(test)]
pub(crate) fn set_number_region(app: &mut crate::VectorcraftApp, ctx: &egui::Context, tag: &str) {
    use std::sync::Arc;

    use craft::host::{AppInfo, Host};
    use craft::i18n::{Digits, I18n, Region};

    let (i18n, _) = I18n::from_owned([], &[]);
    i18n.set_region(&Region::from_tag(tag), Digits::Latin);
    app.host = Arc::new(Host::builder(AppInfo { id: "test", name: "Test", version: "0" }).i18n(Arc::new(i18n)).lang(app.ui_language()).build());
    let root = crate::app::root_env(&app.session.prefs, 1.0, None);
    set_input(ctx, FrameInput::new(root).host(Arc::clone(&app.host)));
    ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
}

/// Opens the file at `path` as the desktop app's `open_reader` does, with the real path of the open file.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_file(path: &str) -> Result<crate::OpenedFile, String> {
    std::fs::File::open(path).map(|file| crate::OpenedFile::new(file, path)).map_err(|e| e.to_string())
}

/// Waits until the process's lookup of the installed CJK faces has ended: fontconfig's scan on Linux, which
/// [`crate::ui_fonts`]'s loader starts the first time a CJK character has no glyph. Nothing waits on macOS and Windows.
/// While the scan runs, Japanese, Chinese and Korean text draws without glyphs; the pass after it ends registers the
/// face it found, and the next frame lays the text out again, wider or narrower, moving the controls around it. A test
/// that measures controls in one frame and clicks them in a later one calls this first; then each new context
/// registers its face after its first pass, and the controls hold still from the second frame on.
pub fn wait_for_cjk_fonts() {
    use craft::ui::fonts::{FontCandidates as _, SystemCandidates};
    // `pending` starts the scan when it has not started.
    if !SystemCandidates.pending() {
        return;
    }
    let (ended, wait) = std::sync::mpsc::channel();
    SystemCandidates.wake_when_ready(craft::host::Wake::new(move || {
        let _ = ended.send(());
    }));
    let _ = wait.recv();
}

/// A context with the runtime, the app's interface fonts and its root theme installed.
pub fn ui_context() -> egui::Context {
    let ctx = egui::Context::default();
    install(&ctx);
    ctx
}

/// What `run` gives in a run during which no placed file was read: tests run in parallel, and a read by another one makes
/// the document be hit-tested again ([`vectorcraft_doc::placed_document::reads_revision`]), which a count must not include.
pub fn without_placed_reads<T>(mut run: impl FnMut() -> T) -> T {
    loop {
        let before = vectorcraft_doc::placed_document::reads_revision();
        let out = run();
        if vectorcraft_doc::placed_document::reads_revision() == before {
            return out;
        }
    }
}

/// Held by a test that counts which memoized views of the window run: while it is, only this thread changes the
/// installed plug-ins and the fonts. Both are the whole process's, and tests run in parallel. A plug-in another test
/// installs or removes moves the generation of the menus' catalog, a new keymap is built from it, and every view that
/// read a shortcut runs once more, as the tool rail does for its tooltips. The control bar's and the docked columns'
/// versions hold the plug-ins' revision and the fonts' generation as well. It waits for the first scan of the installed
/// fonts, which the app starts and which changes that generation when it ends.
pub fn steady_inputs() -> SteadyInputs {
    (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins())
}

/// What [`steady_inputs`] holds.
pub type SteadyInputs = (vectorcraft_text::test_fonts::SteadyFonts, vectorcraft_plugins::steady::SteadyPlugins);

/// One frame of the whole app on `ctx` as the hosts run it (kb.C26): the app has the window's context, as the hosts
/// hand it when they create the app, gives the input of the frame
/// (`embed::before_input`, once, as the hosts call it), the window draws with `raw`, and the app takes what the runtime
/// gathered in it, running the commands it fired, as the host's next frame begins ([`run_fired`]). The frame's texture
/// uploads are handled.
pub fn app_frame(app: &mut crate::VectorcraftApp, ctx: &egui::Context, raw: egui::RawInput) -> egui::FullOutput {
    part_frame(app, ctx, raw, |app, ui| {
        app.tick(ui.ctx());
        app.ui(ui);
    })
}

/// [`app_frame`] with `draw` showing part of the window in place of the whole app.
pub fn part_frame(
    app: &mut crate::VectorcraftApp,
    ctx: &egui::Context,
    raw: egui::RawInput,
    draw: impl FnMut(&mut crate::VectorcraftApp, &mut egui::Ui),
) -> egui::FullOutput {
    let mut out = part_frame_uploads(app, ctx, raw, draw);
    out.textures_delta.clear();
    out
}

/// [`part_frame`] with the frame's texture uploads kept in the output, for a test that reads them. The test clears
/// `textures_delta` once it has read it.
pub fn part_frame_uploads(
    app: &mut crate::VectorcraftApp,
    ctx: &egui::Context,
    mut raw: egui::RawInput,
    mut draw: impl FnMut(&mut crate::VectorcraftApp, &mut egui::Ui),
) -> egui::FullOutput {
    app.adopt_context(ctx);
    app.raw_input(ctx, &mut raw);
    embed::before_input(ctx, |out| app.frame_input(out));
    let out = ctx.run_ui(raw, |ui| draw(app, ui));
    run_fired(app, ctx);
    out
}

thread_local! {
    /// The panics the app caught in the running [`expect_caught_panics`], `None` outside one.
    static EXPECTED: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

/// Runs `run`, in which the app may catch panics: what it gives, and the messages of the panics the app caught.
pub fn expect_caught_panics<T>(run: impl FnOnce() -> T) -> (T, Vec<String>) {
    /// Ends the expectation, also when `run` panics.
    struct Scope;
    impl Drop for Scope {
        fn drop(&mut self) {
            EXPECTED.set(None);
        }
    }
    let _scope = Scope;
    EXPECTED.set(Some(Vec::new()));
    let out = run();
    (out, EXPECTED.take().unwrap_or_default())
}

/// Fails the test in which [`crate::VectorcraftApp::tick`] or [`crate::VectorcraftApp::ui`] caught the panic `msg`,
/// unless it expects one ([`expect_caught_panics`]).
/// The app shows the panic in the status bar and goes on, so without this a test passes over it, the replay audit's
/// report of a difference (`craft::ui::testing::audit_replays`) included.
#[track_caller]
pub fn note_caught_panic(msg: &str) {
    let expected = EXPECTED.with_borrow_mut(|caught| caught.as_mut().map(|caught| caught.push(msg.to_owned())).is_some());
    assert!(expected, "the app caught a panic: {msg}");
}

/// The app takes what the runtime gathered on `ctx` since the last frame began and runs the commands it fired, as the
/// host's next `embed::before_input` does, without giving the runtime its input: the next frame gives it. A second
/// input in one frame makes every command state the next frame publishes look changed, and the frame asks for a rerun.
pub fn run_fired(app: &mut crate::VectorcraftApp, ctx: &egui::Context) {
    let _ = app.frame_input(take_output(ctx));
}

/// The reply to `req`, which [`crate::control::handle`] answered with `reply` just before, as the app sends it on
/// `answer` ([`crate::VectorcraftApp::settle_control`]): at once, or for a confirm that filed a dialog's held OK, after
/// the frame whose dialog pump accepted or refused that OK. For that frame the app answers a control channel that
/// holds the reply.
pub fn settled_reply(
    app: &mut crate::VectorcraftApp,
    ctx: &egui::Context,
    req: craft::automation::ControlRequest,
    answer: &std::sync::mpsc::Receiver<serde_json::Value>,
    reply: craft::automation::Reply,
) -> serde_json::Value {
    let (_requests, rx) = std::sync::mpsc::channel();
    let previous = app.channel.replace(craft::automation::ControlChannel::new(rx));
    let now = app.instant();
    app.settle_control(req, reply, None, 0.0, now);
    let sent = answer.try_recv().or_else(|_| {
        app_frame(app, ctx, egui::RawInput::default());
        answer.try_recv()
    });
    app.channel = previous;
    app.held_confirms.clear();
    sent.unwrap_or_else(|_| serde_json::json!({"ok": false, "error": "no reply after the frame that pumps the dialogs"}))
}

/// The reply to control request `method` with `params`, as the control channel answers it: at once, or for a confirm
/// that filed a dialog's held OK, once the app answered it ([`settled_reply`]) and the next pass closed the dialog
/// whose OK it accepted. The dialogs' pump runs after it.
pub fn control_reply(app: &mut crate::VectorcraftApp, method: &str, params: serde_json::Value) -> serde_json::Value {
    let ctx = app.ui_ctx.clone().expect("an app with a window");
    let (req, answer) = craft::automation::ControlRequest::new(method, params.clone());
    let reply = match crate::control::handle(app, &ctx, &req) {
        craft::automation::Reply::Done(reply) => reply,
        held @ craft::automation::Reply::AfterHeldOk { .. } => {
            let reply = settled_reply(app, &ctx, req, &answer, held);
            app_frame(app, &ctx, egui::RawInput::default());
            reply
        }
        _ => panic!("{method} {params} is answered at once or after the app's answer to a held OK"),
    };
    crate::dialogs::host::pump(app, &ctx);
    reply
}

/// Panics unless `doc` (the text of the file `name`, with runs of whitespace read as one space) contains each of
/// `texts`: the requests a test sends as the docs give them.
pub fn assert_documented(name: &str, doc: &str, texts: &[&str]) {
    let doc = doc.split_whitespace().collect::<Vec<_>>().join(" ");
    for &text in texts {
        assert!(doc.contains(text), "{name}: missing {text}; the test's requests must be updated with the docs");
    }
}

/// Held by a test that changes the custom dictionary, which the whole process shares, or that needs it to hold still:
/// every change moves the dictionary's generation, and a Check Spelling walk that sees it move checks its scope again
/// from the start.
pub fn custom_dictionary() -> std::sync::MutexGuard<'static, ()> {
    static HELD: std::sync::Mutex<()> = std::sync::Mutex::new(());
    HELD.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The built-in CMYK profile's file renamed `name`, padded with spaces that profile names drop.
pub fn named_cmyk_profile(name: &str) -> Vec<u8> {
    use vectorcraft_color::cms;
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    let mut bytes = cms::icc_bytes(cms::DEVICE_CMYK).unwrap().to_vec();
    let (from, to) = (utf16(cms::DEVICE_CMYK), utf16(&format!("{name:<width$}", width = cms::DEVICE_CMYK.len())));
    let at = bytes.windows(from.len()).position(|w| w == from).unwrap();
    bytes[at..at + to.len()].copy_from_slice(&to);
    bytes
}

/// Runs the test `name` (its path in the crate, such as `canvas::tests::a_test`) alone in a child test process, for a
/// test that loads or removes a color profile. The loaded profiles are the whole process's, and the canvas's frame key
/// holds their generation ([`vectorcraft_color::cms::profiles_generation`]), so a profile loaded in this process while
/// another test renders changes that test's keys. A test that assigns a profile to its front document, or changes
/// Color Settings, also runs here: the active color settings ([`vectorcraft_color::cms::active`]) are the whole
/// process's too, and another test converting a color while they are changed gets that profile's values. In the child
/// it returns `true`, and the test goes on. Here it waits for the child, fails when the child's test fails, and returns
/// `false`.
pub fn in_own_process(name: &str) -> bool {
    in_own_process_without_env(name, &[])
}

/// Runs [`in_own_process`] with the given environment variables removed from the child.
pub fn in_own_process_without_env(name: &str, variables: &[&str]) -> bool {
    const CHILD: &str = "VECTORCRAFT_TEST_OWN_PROCESS";
    if std::env::var_os(CHILD).is_some_and(|v| v == name) {
        return true;
    }
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", name, "--nocapture"]).env(CHILD, name);
    for variable in variables {
        command.env_remove(variable);
    }
    let output = command.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("test result: ok. 1 passed; 0 failed;"),
        "{name} failed in its own process:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    false
}

/// Adds a line of type at (`x`, `y`) to the active document → its id. Its bounds are those of a font that stands in for
/// its own, as type has until the first scan of the installed fonts ends. [`lay_type_out_again`] measures it.
pub fn add_stand_in_type(app: &mut crate::VectorcraftApp, x: f64, y: f64) -> vectorcraft_doc::NodeId {
    let made = app.run("text.create", serde_json::json!({"x": x, "y": y, "text": "Type"})).unwrap();
    let id = vectorcraft_doc::NodeId(made["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
    let Some(vectorcraft_doc::NodeKind::Text(text)) = doc.node_mut(id).map(|node| &mut node.kind) else { panic!("no type was made: {made}") };
    let own = text.cached_bounds.unwrap();
    text.cached_bounds = Some(craft_geom::Rect::new(own.x0, own.y0, own.center().x, own.y1));
    id
}

/// Lays out the type of the open documents again, as the app does after the first scan of the installed fonts. Each
/// document with type has a new revision then, and the active one has to be among them.
pub fn lay_type_out_again(app: &mut crate::VectorcraftApp) {
    let revision = app.session.doc().unwrap().revision;
    for st in app.session.documents() {
        st.doc.type_measured.set(u64::MAX);
    }
    assert!(!app.session.poll_fonts(), "an edit under way keeps the type as it is");
    assert!(app.session.doc().unwrap().revision > revision, "the active document has no type");
}

/// Writes forty fonts, "Menu Face 00" to "Menu Face 39", to a folder of their own and has the font scan read it, so that
/// a font menu has more rows than it shows. Each has the letter H alone, 500 thousandths of an em wide and ten more for
/// each family after the first. The folder lasts as long as what this returns. The scanned folders are the whole
/// process's: a caller runs in a process of its own ([`in_own_process`]).
pub fn add_menu_faces() -> tempfile::TempDir {
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};
    let dir = tempfile::tempdir().expect("a temporary folder");
    for n in 0..40 {
        let mut glyph = FileGlyph { ch: 'H', outline: Default::default(), advance: 500.0 + 10.0 * f64::from(n) };
        glyph.outline.move_to((50.0, 0.0));
        glyph.outline.line_to((50.0, 700.0));
        glyph.outline.line_to((450.0, 700.0));
        glyph.outline.line_to((450.0, 0.0));
        glyph.outline.close_path();
        let info =
            FileFontInfo { family: format!("Menu Face {n:02}"), style: "Regular".into(), ascent: 800.0, descent: -200.0, ..Default::default() };
        let font = build_file_font(&info, &[glyph]).expect("the test font builds");
        std::fs::write(dir.path().join(format!("{n:02}.ttf")), font).expect("the test font is written");
    }
    vectorcraft_text::set_user_font_dirs(vec![dir.path().to_path_buf()]);
    let listed = FontDb::global().catalog().listed_families();
    assert_eq!(listed.iter().filter(|family| family.starts_with("Menu Face ")).count(), 40, "the font scan lists the test fonts");
    dir
}

/// The default proof view, held: View › Proof Colors, Overprint Preview and Separations Preview are the whole process's
/// and the canvas draws through them, so a test that sets them, or that compares the canvas's renders, holds this. It
/// leaves the default view when it is dropped.
pub struct DefaultProofView {
    _held: std::sync::MutexGuard<'static, ()>,
}

impl DefaultProofView {
    #[allow(clippy::new_without_default, reason = "`new` waits for the test that holds the view")]
    pub fn new() -> Self {
        static HELD: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let held = HELD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        vectorcraft_render::proof::set_view(Default::default());
        DefaultProofView { _held: held }
    }
}

impl Drop for DefaultProofView {
    fn drop(&mut self) {
        vectorcraft_render::proof::set_view(Default::default());
    }
}

/// Gives `fixture` the app's input for its next frame as the hosts give it (`embed::before_input`): the commands the
/// frames since the last call fired run first.
pub fn fixture_input(app: &mut crate::VectorcraftApp, fixture: &mut craft::ui::testing::Fixture) {
    let input = app.frame_input(craft::ui::runtime::frame::take_output(fixture.ctx()));
    fixture.root(input.root).commands(input.commands);
    if let Some(host) = input.host {
        fixture.host(host);
    }
}

/// A 100 × 100 pt document with two stacks of colorized images on one pixel grid each, covering
/// the page over a gray band: red and blue images 400 pixels square, and over them yellow and cyan
/// ones 200 pixels square, each black on alternate pixels of a checkerboard, so each stack's two
/// images share every pixel. Drawn shrunk with both stacks made, the page is half yellow, half cyan.
pub fn two_stacks() -> vectorcraft_doc::Document {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, ImageBlob, ImageObject, Node, NodeKind};
    let mut d = Document::new(100.0, 100.0);
    let layer = Some(d.layers[0].id);
    let band = Node::path(
        d.alloc_id(),
        craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.5, 0.5, 0.5)), Paint::None, 0.0),
    );
    d.insert(layer, 0, band).unwrap();
    let images = [
        (400, Color::rgb(0.9, 0.1, 0.2), 0),
        (400, Color::rgb(0.1, 0.2, 0.9), 1),
        (200, Color::rgb(1.0, 1.0, 0.0), 0),
        (200, Color::rgb(0.0, 1.0, 1.0), 1),
    ];
    for (i, (size, color, parity)) in images.into_iter().enumerate() {
        let gray = image::GrayImage::from_fn(size, size, |x, y| image::Luma([if (x + y) % 2 == parity { 0 } else { 255 }]));
        let mut png = std::io::Cursor::new(Vec::new());
        gray.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let key = format!("stacked{i}");
        d.images.insert(key.clone(), ImageBlob::new("image/png", png.into_inner()));
        let im = ImageObject {
            key,
            width: size,
            height: size,
            xf: craft_geom::Affine::scale(100.0 / f64::from(size)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        n.extras_mut().colorize = Some(Box::new(Paint::solid(color)));
        d.insert(layer, i + 1, n).unwrap();
    }
    d
}

/// A 100 × 100 pt document whose one layer has a red fill of its own and holds a sublayer, a template
/// layer when `template` is true, with a blue square.
pub fn filled_layer_with_sublayer(template: bool) -> vectorcraft_doc::Document {
    use std::sync::Arc;

    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, LayerColor, Node, NodeKind};
    let mut d = Document::new(100.0, 100.0);
    let square = Node::path(
        d.alloc_id(),
        craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 80.0, 80.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0),
    );
    let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
    if let NodeKind::Layer { children, template: is_template, .. } = &mut notes.kind {
        *is_template = template;
        children.push(Arc::new(square));
    }
    let mut art = Node::layer(d.alloc_id(), "Art", LayerColor::Preset(0));
    art.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    art.children_mut().unwrap().push(Arc::new(notes));
    d.layers = vec![Arc::new(art)];
    d
}

/// [`filled_layer_with_sublayer`] with an artboard of 10 × 10 pt, which the square lies past.
pub fn filled_layer_past_the_artboard(template: bool) -> vectorcraft_doc::Document {
    let mut d = filled_layer_with_sublayer(template);
    d.artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0);
    d
}

/// A 100 × 100 pt document with a black square on the artboard and squares far below and to the right
/// of it, one on a sublayer of the same layer and one on a layer above it: template layers when
/// `template` is true.
pub fn art_with_far_layers(template: bool) -> vectorcraft_doc::Document {
    use std::sync::Arc;

    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, LayerColor, Node, NodeKind};
    let mut d = Document::new(100.0, 100.0);
    let mut layer = |name: &str, templates: bool, at: f64| {
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(at, at, at + 60.0, at + 60.0));
        let square = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let mut layer = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
        if let NodeKind::Layer { children, template, .. } = &mut layer.kind {
            *template = templates;
            children.push(Arc::new(square));
        }
        layer
    };
    let (mut art, notes, sketch) = (layer("Art", false, 20.0), layer("Notes", template, 500.0), layer("Sketch", template, 900.0));
    art.children_mut().unwrap().push(Arc::new(notes));
    d.layers = vec![Arc::new(art), Arc::new(sketch)];
    d
}

/// The node `id` showing a CMYK image, 4 × 4 pixels of one `ink`, as a 20 pt square at the top left of `doc`, which gets
/// the image's data. Decoded images are shared, so a test that leaves no memory for the inks needs an ink of its own.
pub fn cmyk_photo(doc: &mut vectorcraft_doc::Document, id: vectorcraft_doc::NodeId, ink: [u8; 4]) -> vectorcraft_doc::Node {
    use vectorcraft_doc::cmyk::Inks;
    use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeKind};
    let blob = ImageBlob::cmyk_tiff(&Inks::new(4, 4, ink.repeat(16)).unwrap()).unwrap();
    let key = blob.content_key();
    doc.images.insert(key.clone(), blob);
    let xf = craft_geom::Affine::scale(5.0);
    Node::new(id, NodeKind::Image(Box::new(ImageObject { key, width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None })))
}

/// Puts the [`cmyk_photo`] of one `ink` at the back of the first layer of the open document.
pub fn add_cmyk_photo(app: &mut crate::VectorcraftApp, ink: [u8; 4]) {
    let st = app.session.active_mut().unwrap();
    let doc = std::sync::Arc::make_mut(&mut st.doc);
    let (id, layer) = (doc.alloc_id(), doc.layers[0].id);
    let photo = cmyk_photo(doc, id, ink);
    doc.insert(Some(layer), 0, photo).unwrap();
    st.revision += 1;
}

/// The desktop exclusive writer for filesystem-backed export fixtures.
#[cfg(not(target_arch = "wasm32"))]
pub fn new_file_writer() -> crate::services::WriteNewFn {
    std::sync::Arc::new(|path, bytes| {
        use std::io::Write;
        match vectorcraft_engine::cmd::fileio::write_new_file_with(path, |file| file.write_all(bytes)) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error.to_string()),
        }
    })
}
