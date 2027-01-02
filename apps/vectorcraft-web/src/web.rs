//! The browser shell: web `Services`, drag-and-drop, pasted pictures and files, the eframe web
//! runner, and starting again with new graphics when the page loses them (#369).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use craft::host::target::ShellInfo;
use craft::host::{AppInfo, InlineJobs};
use craft::platform::browser_files::BrowserFiles;
use craft::ui::InstallSpec;
use craft::ui::shell::embed;
use craft::window::system::SystemWindows;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::clipboard::{FILE_HEAD, Flavour, PASTE_ORDER, file_flavour, is_address};
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::cmd::recovery::{self, Hold, RecoveryStore};
use vectorcraft_ui_egui::graphics::GraphicsLoss;
use vectorcraft_ui_egui::i18n;
use vectorcraft_ui_egui::place::{DropTarget, FontDrop, FontInbox, PlaceArrival, PlaceInbox};
use vectorcraft_ui_egui::print::{PrintFailure, PrintJob, PrintService, Printer};
use vectorcraft_ui_egui::sysclip::PasteOrigin;
use vectorcraft_ui_egui::{Services, VectorcraftApp};
use wasm_bindgen::JsCast as _;

use crate::drop_order::DropOrder;
use crate::file_drops::{DragPosition, DropBatch, FileDrops};
use crate::locks::WebLocks;
use crate::pencil::SharedPointers;
use crate::read_budget::{ReadBudget, UnreadFiles};

pub(crate) type Inbox = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

/// The files waiting to open, by where they came from (`Services::inbox`, `page_inbox` and `font_inbox`). The
/// browser's file chooser answers through the host's file service ([`BrowserFiles`]), not here.
#[derive(Clone, Default)]
struct OpenInboxes {
    /// Dropped on the page.
    dropped: Inbox,
    /// Handed over by the page's script (`window.vectorcraft.openFile`).
    page: Inbox,
    /// Dropped on Create Font.
    fonts: FontInbox,
}

/// Where the pointer was over the canvas during the last file drag (CSS px from its top-left) and
/// whether Shift was held: where dropped files land.
type DragPos = Rc<Cell<Option<DragPosition>>>;

/// A picture or file pasted into the page, read and waiting for the next frame with the modifiers
/// held at the paste, and the context to wake for it (the current runner's).
#[derive(Default)]
struct Pasted {
    /// The pasted file, the modifiers held and where the paste went when it came.
    flavour: Option<(Flavour, egui::Modifiers, PasteOrigin)>,
    /// Rejections from completed paste batches waiting for a visible frame ([`crate::read_budget`]).
    unread: UnreadFiles,
    ctx: Option<egui::Context>,
}

const CANVAS_ID: &str = "vectorcraft_canvas";
const LOADING_ID: &str = "vectorcraft_loading";

/// How many times the page starts again with new graphics after losing them before it gives up
/// (a GPU that keeps failing).
const MAX_RESTARTS: u32 = 3;

/// What the page keeps while the app runs, across graphics restarts.
#[derive(Clone)]
struct Host {
    runner: eframe::WebRunner,
    inbox: OpenInboxes,
    place_inbox: PlaceInbox,
    drag: DragPos,
    pasted: Rc<RefCell<Pasted>>,
    /// The bytes that reads of dropped and pasted files hold while they run.
    reads: ReadBudget,
    /// Pen and finger input read from the page's Pointer Events (`crate::pencil`).
    pointers: SharedPointers,
    /// The running app's context, for the page's key listener (`crate::keys`), which is installed
    /// before the first frame; every start after lost graphics fills it again.
    ctx: crate::keys::ContextSlot,
    /// The page's Web Locks for Data Recovery, started once before the first frame: a graphics
    /// restart keeps them, so the tab stays the owner of its recovery area.
    locks: Option<WebLocks>,
    /// Graphics restarts so far.
    restarts: u32,
    /// The page hosting the app, when it is hosted (`crate::host`).
    bridge: Option<crate::host::Bridge>,
}

pub fn start() {
    eframe::WebLogger::init(log::LevelFilter::Info).ok();
    let Some(canvas) = element(CANVAS_ID).and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok()) else {
        log::error!("missing <canvas id=\"{CANVAS_ID}\">");
        return;
    };
    detect_language();
    wasm_bindgen_futures::spawn_local(async move {
        // Before the first frame, which looks for copies a crash left behind.
        let locks = WebLocks::start(RECOVERY_PREFIX).await;
        // Fallback fonts the first frame needs (Noto Sans Arabic), fetched while the loading text
        // shows; the rest load in the background once the app runs.
        crate::fonts::load_startup_fonts().await;
        let inbox = OpenInboxes::default();
        // Files from the hosting page open as the page script's do (`crate::host`).
        let bridge = crate::host::Bridge::connect(&canvas, inbox.page.clone());
        let host = Host {
            runner: eframe::WebRunner::new(),
            inbox,
            place_inbox: Arc::default(),
            drag: DragPos::default(),
            pasted: Rc::default(),
            reads: ReadBudget::default(),
            pointers: SharedPointers::default(),
            ctx: crate::keys::ContextSlot::default(),
            locks,
            restarts: 0,
            bridge,
        };
        track_paste(&host.pasted, &host.reads);
        crate::keys::keep_app_keys(host.ctx.clone());
        run(host, canvas, None).await;
    });
}

/// An app whose graphics were lost, on its way to new ones.
struct Moving {
    app: Box<VectorcraftApp>,
    /// Its unsaved changes are kept in recovery copies ([`VectorcraftApp::graphics_lost`]).
    kept: bool,
}

/// Run the app on `canvas`: the `moving` one when starting again after losing the graphics, else
/// a new one.
async fn run(host: Host, canvas: web_sys::HtmlCanvasElement, moving: Option<Moving>) {
    track_drag(&canvas, &host.drag);
    if let (Some(bridge), Some(_)) = (&host.bridge, &moving) {
        bridge.move_to(&canvas);
    }
    let kept = moving.as_ref().map(|m| m.kept);
    // The app until the new runner takes it (still here if starting fails before).
    let slot = Rc::new(RefCell::new(moving.map(|m| m.app)));
    let (runner, taken, page) = (host.runner.clone(), slot.clone(), canvas.clone());
    let (pointers, pen_canvas) = (host.pointers.clone(), canvas.clone());
    let bridge = host.bridge.clone();
    let result = runner
        .start(
            canvas,
            web_options(),
            Box::new(move |cc| {
                let ctx = &cc.egui_ctx;
                let loss = GraphicsLoss::default();
                watch_canvas(&page, &loss, ctx);
                if let Some(rs) = &cc.wgpu_render_state {
                    log::info!("vectorcraft-web: wgpu backend {:?}", rs.adapter.get_info().backend);
                    let (loss, ctx) = (loss.clone(), ctx.clone());
                    rs.device.set_device_lost_callback(move |reason, msg| loss.report(&ctx, format!("{reason:?}: {msg}")));
                }
                host.pasted.borrow_mut().ctx = Some(ctx.clone());
                *host.ctx.borrow_mut() = Some(ctx.clone());
                crate::fonts::spawn_background_fonts(host.ctx.clone());
                if let Some(bridge) = &host.bridge {
                    bridge.set_context(ctx.clone());
                }
                // PLAN: assumed `SharedPointers::pen(&self) -> PenSource` (shell-w13's `pencil.rs`), in place of `stylus()`.
                let pen = host.pointers.borrow().pen();
                let mut services = services(host.inbox.clone(), host.place_inbox.clone(), host.locks.clone(), ctx.clone());
                services.host_bridge = host.bridge.is_some();
                if let Some(rs) = &cc.wgpu_render_state {
                    services.invert_triangles = vectorcraft_overlay_gpu::invert_triangles(rs).map(|invert| Arc::new(invert) as _);
                }
                let spec =
                    vectorcraft_ui_egui::stylus::share_pen(InstallSpec::new(ShellInfo::current(), Arc::new(SystemWindows)), &mut services, Some(pen));
                // The interface faces the page serves are fetched by the stack as text needs them.
                let language = taken.borrow().as_ref().map_or_else(i18n::system_lang, |app| app.ui_language());
                let fonts = vectorcraft_ui_egui::configure_ui_fonts(ctx, language, Some(Arc::new(crate::fonts::BrowserFetcher)));
                vectorcraft_ui_egui::panels::properties::install_tool_draft_input(ctx);
                embed::install(ctx, spec, &fonts).map_err(|e| e.to_string())?;
                let files = {
                    let ctx = ctx.clone();
                    let files = BrowserFiles::new(move || ctx.request_repaint());
                    // A hosted app's saves go to the page (`crate::host`), after the page script's
                    // captured downloads ([`page_save`]). Only then: installing page saves is what
                    // makes the service say it saves to a page.
                    if host.bridge.is_some() { files.page_saves(page_save) } else { files }
                };
                // The web saves no preferences: the host keeps its default in-memory sections.
                craft::host::Host::builder(AppInfo { id: "vectorcraft", name: "VectorCraft", version: env!("CARGO_PKG_VERSION") })
                    // PLAN: assumed `vectorcraft_ui_egui::i18n::shared() -> Arc<I18n>`
                    .i18n(i18n::shared())
                    .jobs(Arc::new(InlineJobs))
                    .files(Arc::new(files))
                    .install(ctx);
                let mut app = match taken.borrow_mut().take() {
                    Some(mut app) => {
                        // The old services asked the old context for frames.
                        app.services = services;
                        app.session.can_invert_text_selection = app.services.invert_triangles.is_some();
                        app.status("The graphics were lost and have been restarted");
                        crate::api::connect(None, host.inbox.page.clone(), ctx.clone());
                        app
                    }
                    None => {
                        // `window.vectorcraft`: the page's control channel (crate::api).
                        let (control_tx, control_rx) = std::sync::mpsc::channel();
                        crate::api::connect(Some(control_tx), host.inbox.page.clone(), ctx.clone());
                        if let Err(e) = crate::api::install() {
                            log::error!("vectorcraft-web: couldn't install window.vectorcraft: {}", js_err(e));
                        }
                        let mut session = Session::new();
                        session.use_print_region(&craft::i18n::Region::system());
                        let mut app = VectorcraftApp::boxed(session, services);
                        app.set_control(control_rx);
                        app
                    }
                };
                app.adopt_context(ctx);
                Ok(Box::new(WebShell { app: Some(app), host, canvas: page, loss, dropped: FileDrops::default() }))
            }),
        )
        .await;
    match (result, kept) {
        (Ok(()), _) => {
            // Once, when the app first runs: a graphics restart keeps the document the host sent.
            if let (Some(bridge), None) = (&bridge, kept) {
                bridge.post_ready();
            }
            if let Err(e) = crate::pencil::install(&runner, &pen_canvas, &pointers) {
                log::error!("vectorcraft-web: no pen input: {}", js_err(e));
            }
            if let Some(el) = element(LOADING_ID) {
                el.remove();
            }
        }
        (Err(e), None) => {
            let error = format!("VectorCraft failed to start: {}", js_err(e));
            if let Some(bridge) = &bridge {
                bridge.post_failed(&error);
            }
            notice(&[&error, "A browser with WebGPU or WebGL2 is required."]);
        }
        (Err(e), Some(kept)) => {
            log::error!("vectorcraft-web: couldn't restart the graphics: {}", js_err(e));
            give_up(slot.borrow_mut().take(), kept, bridge.as_ref());
        }
    }
}

/// The runner's options: wgpu (WebGPU where available, else WebGL2; `?webgl` forces WebGL2).
fn web_options() -> eframe::WebOptions {
    let mut options = eframe::WebOptions::default();
    if query().contains("webgl")
        && let eframe::egui_wgpu::WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup
    {
        create.instance_descriptor.backends = eframe::wgpu::Backends::GL;
    }
    options
}

/// Tell the UI the browser's languages (`?lang=es` in the address first, as `VECTORCRAFT_LOCALE`
/// does on the desktop) before the first frame, so the Automatic interface language follows the
/// browser; and show the loading text in that language.
fn detect_language() {
    let mut tags: Vec<String> = query_param("lang").into_iter().collect();
    if let Some(navigator) = web_sys::window().map(|w| w.navigator()) {
        tags.extend(navigator.languages().iter().filter_map(|v| v.as_string()));
        tags.extend(navigator.language());
    }
    i18n::set_system_locales(tags.as_slice());
    if let Some(el) = element(LOADING_ID) {
        el.set_text_content(Some(i18n::message(i18n::system_lang(), "Loading VectorCraft…").as_str()));
    }
}

/// The value of `name=` in the address's query, if given.
fn query_param(name: &str) -> Option<String> {
    let query = query();
    query.trim_start_matches('?').split('&').find_map(|kv| kv.strip_prefix(name)?.strip_prefix('=').map(str::to_string)).filter(|v| !v.is_empty())
}

fn query() -> String {
    web_sys::window().and_then(|w| w.location().search().ok()).unwrap_or_default()
}

fn element(id: &str) -> Option<web_sys::Element> {
    web_sys::window()?.document()?.get_element_by_id(id)
}

/// Follow file drags over `canvas` into `pos`: drag events carry the pointer position, which egui
/// doesn't get during a drag.
fn track_drag(canvas: &web_sys::HtmlCanvasElement, pos: &DragPos) {
    let p = pos.clone();
    let on_drag = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::DragEvent)>::new(move |e: web_sys::DragEvent| {
        p.set(Some((e.offset_x() as f32, e.offset_y() as f32, e.shift_key())));
    });
    for kind in ["dragover", "drop"] {
        if let Err(e) = canvas.add_event_listener_with_callback(kind, on_drag.as_ref().unchecked_ref()) {
            log::error!("couldn't follow {kind} events: {e:?}");
        }
    }
    // The listener lives as long as the canvas.
    on_drag.forget();
}

/// Take pictures and files pasted into the page (egui reads a paste's text only): a paste without
/// text hands the first of its files that is art (a bitmap, SVG, PDF, a metafile) to the next
/// frame. Text, SVG markup among it, is left to egui. A file is read only when its size fits under
/// `reads`; rejected files are named together on the status line when the batch finishes.
fn track_paste(pasted: &Rc<RefCell<Pasted>>, reads: &ReadBudget) {
    let Some(window) = web_sys::window() else { return };
    let (pasted, reads) = (pasted.clone(), reads.clone());
    let on_paste = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::ClipboardEvent)>::new(move |e: web_sys::ClipboardEvent| {
        let Some(data) = e.clipboard_data() else { return };
        let Some(files) = data.files().filter(|f| f.length() > 0) else { return };
        // Text is egui's, but for the address a browser's Copy Image puts next to the picture.
        // Blank text is not a caption. A picture pasted with it is still the picture.
        if data.get_data("text").is_ok_and(|t| !t.trim().is_empty() && !is_address(&t)) {
            return;
        }
        e.prevent_default();
        let (held, origin) = pasted.borrow().ctx.as_ref().map(|c| (c.input(|i| i.modifiers), VectorcraftApp::paste_origin(c))).unwrap_or_default();
        let files: Vec<web_sys::File> = (0..files.length()).filter_map(|i| files.get(i)).collect();
        let (pasted, reads) = (pasted.clone(), reads.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let mut unread = UnreadFiles::default();
            for file in files {
                let reserved = match reads.reserve(file.size()) {
                    Ok(reserved) => reserved,
                    Err(why) => {
                        unread.push(&file.name(), why);
                        continue;
                    }
                };
                let bytes = match wasm_bindgen_futures::JsFuture::from(file.array_buffer()).await {
                    Ok(buf) => js_sys::Uint8Array::new(&buf).to_vec(),
                    Err(e) => {
                        log::error!("couldn't read the pasted file {}: {}", file.name(), js_err(e));
                        continue;
                    }
                };
                drop(reserved);
                if let Some(mime) = file_flavour(&file.name(), bytes.get(..FILE_HEAD).unwrap_or(&bytes), &PASTE_ORDER) {
                    let mut p = pasted.borrow_mut();
                    p.flavour = Some((Flavour { mime, data: bytes }, held, origin));
                    break;
                }
            }
            let mut p = pasted.borrow_mut();
            p.unread.append(unread);
            if let Some(ctx) = &p.ctx {
                ctx.request_repaint();
            }
        });
    });
    // Captured before eframe's own listener, which stops the event.
    if let Err(e) = window.add_event_listener_with_callback_and_bool("paste", on_paste.as_ref().unchecked_ref(), true) {
        log::error!("couldn't follow paste events: {e:?}");
    }
    // The listener lives as long as the page.
    on_paste.forget();
}

/// Report the loss of `canvas`'s WebGL context to `loss` (WebGPU devices report theirs through
/// wgpu).
fn watch_canvas(canvas: &web_sys::HtmlCanvasElement, loss: &GraphicsLoss, ctx: &egui::Context) {
    let (loss, ctx) = (loss.clone(), ctx.clone());
    let on_lost = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::new(move |_: web_sys::Event| {
        loss.report(&ctx, "the WebGL context was lost");
    });
    if let Err(e) = canvas.add_event_listener_with_callback("webglcontextlost", on_lost.as_ref().unchecked_ref()) {
        log::error!("couldn't watch for a lost WebGL context: {e:?}");
    }
    // The listener lives as long as the canvas.
    on_lost.forget();
}

/// A new canvas in place of `old`, whose graphics were lost (a canvas whose WebGL context is lost
/// can't get another).
fn fresh_canvas(old: &web_sys::HtmlCanvasElement) -> Result<web_sys::HtmlCanvasElement, String> {
    let new: web_sys::HtmlCanvasElement = old.clone_node().map_err(js_err)?.dyn_into().map_err(|_| "not a canvas")?;
    old.replace_with_with_node_1(&new).map_err(js_err)?;
    Ok(new)
}

/// The graphics are lost for good: the dead canvas goes (it would show a stale picture), the app
/// (if still here) lets go of its recovery copies so the reloaded page offers them at once, and
/// the page says what to do.
fn give_up(app: Option<Box<VectorcraftApp>>, kept: bool, bridge: Option<&crate::host::Bridge>) {
    // Recovery is let go first, so a host that reloads on hearing `failed` finds the copies free.
    if let Some(mut app) = app {
        recovery::leave(&mut app.session);
    }
    if let Some(bridge) = bridge {
        // The host hears what the page says: whether a reload gets the unsaved changes back.
        bridge.post_failed(if kept {
            "The graphics were lost and couldn't be restarted. Any unsaved changes are kept in this browser: reloading the page gets them back."
        } else {
            "The graphics were lost and couldn't be restarted. Changes not saved yet may be lost."
        });
    }
    if let Some(canvas) = element(CANVAS_ID) {
        canvas.remove();
    }
    notice(&[
        "The graphics were lost and couldn't be restarted.",
        if kept {
            "Your unsaved changes are kept in this browser: reload the page to get them back."
        } else {
            "Reload the page to go on (changes not saved yet may be lost)."
        },
    ]);
}

/// Show `lines` in the middle of the page (where the loading message was).
fn notice(lines: &[&str]) {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else { return };
    let el = match document.get_element_by_id(LOADING_ID) {
        Some(el) => el,
        None => {
            let Ok(el) = document.create_element("div") else { return };
            el.set_id(LOADING_ID);
            let Some(body) = document.body() else { return };
            if let Err(e) = body.append_child(&el) {
                log::error!("couldn't show a message: {e:?}");
            }
            el
        }
    };
    el.set_text_content(None);
    for line in lines {
        let text = i18n::message(i18n::system_lang(), line);
        match document.create_element("p") {
            Ok(p) => {
                p.set_text_content(Some(text.as_str()));
                if let Err(e) = el.append_child(&p) {
                    log::error!("couldn't show a message line ({text}): {e:?}");
                }
            }
            Err(e) => log::error!("couldn't create a paragraph for a message line ({text}): {e:?}"),
        }
    }
}

/// Wraps the app to read dropped files asynchronously (browsers can't read them synchronously)
/// and feed them through the inboxes: placed where they were dropped on the canvas, else opened
/// (libraries, presets, plug-ins and shortcut sets open wherever they are dropped).
/// When the graphics are lost it hands the app to a new runner on a new canvas.
struct WebShell {
    /// `None` once handed on.
    app: Option<Box<VectorcraftApp>>,
    host: Host,
    canvas: web_sys::HtmlCanvasElement,
    loss: GraphicsLoss,
    dropped: FileDrops,
}

impl WebShell {
    /// The graphics were lost (`why`): keep recovery copies, then start again on a new canvas
    /// with the same app once this frame is over (the runner is busy with it until then).
    fn restart(&mut self, why: &str) {
        let Some(mut app) = self.app.take() else { return };
        let kept = app.graphics_lost(why);
        let mut host = self.host.clone();
        host.restarts += 1;
        let canvas =
            if host.restarts > MAX_RESTARTS { Err(format!("the graphics were lost {MAX_RESTARTS} times")) } else { fresh_canvas(&self.canvas) };
        match canvas {
            Ok(canvas) => wasm_bindgen_futures::spawn_local(run(host, canvas, Some(Moving { app, kept }))),
            Err(e) => {
                log::error!("vectorcraft-web: giving up on the graphics: {e}");
                let runner = host.runner;
                wasm_bindgen_futures::spawn_local(async move { runner.destroy() });
                give_up(Some(app), kept, host.bridge.as_ref());
            }
        }
    }
}

impl eframe::App for WebShell {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(why) = self.loss.take() {
            self.restart(&why);
        }
        let Some(app) = &mut self.app else { return };
        if crate::fonts::take_document_font_refresh() {
            app.note_document_fonts_changed();
        }
        if let Some(bridge) = &self.host.bridge {
            bridge.take_fonts(app);
        }
        app.tick(ctx);
        // A hidden tab lays type out here only.
        crate::fonts::fetch_demand_fonts(&self.host.ctx);
        embed::logic(ctx, || app.close_decision());
        // A hidden tab runs no UI pass, but its control requests and the host's files still
        // change the documents here.
        if let Some(bridge) = &self.host.bridge {
            bridge.fetch_fonts();
            bridge.report_dirty(app);
        }
    }

    /// Gather browser drops and forward host pointer events before egui runs.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.dropped.capture(raw);
        raw.events.extend(self.host.pointers.borrow_mut().take());
        if let Some(app) = &mut self.app {
            app.raw_input(ctx, raw);
            embed::before_input(ctx, |out| app.frame_input(out));
        }
    }

    /// Read host paste and drop input once in the UI phase, hand files to the app's drop targets, run
    /// the app UI, then poll control replies.
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(app) = &mut self.app {
            // Deliver host input in a visible UI pass. Hidden tabs only run `logic`.
            let (pasted, mut unread) = {
                let mut p = self.host.pasted.borrow_mut();
                (p.flavour.take(), std::mem::take(&mut p.unread))
            };
            if let Some((f, held, origin)) = pasted {
                app.paste_from_host(&ctx, f, held, origin);
            }
            if let Some(DropBatch { files, pos, shift }) = self.dropped.take(&ctx, &self.host.drag) {
                let order = Rc::new(RefCell::new(DropOrder::default()));
                for f in files {
                    let name = f.path().file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "dropped".into());
                    // The size the browser reports is checked before any byte is read; the files of a drop and the
                    // reads still running share one cap.
                    let size = f.web_file().map_or(f64::NAN, |file| file.size());
                    let font = match app.font_drop(&name, size) {
                        FontDrop::Refused => continue,
                        FontDrop::Reads(row) => Some(row),
                        FontDrop::Other => None,
                    };
                    let reserved = match self.host.reads.reserve(size) {
                        Ok(reserved) => reserved,
                        Err(why) => {
                            unread.push(&name, why);
                            if let Some(row) = font {
                                app.font_unread(row);
                            }
                            continue;
                        }
                    };
                    let target = app.drop_target(&name, app.drop_spot(pos), shift);
                    let (inbox, place_inbox, repaint) = (self.host.inbox.clone(), self.host.place_inbox.clone(), ctx.clone());
                    // Each file is read on its own. A font has its row in the list, so it waits for no other
                    // file; the others reach their inbox, to place or to open, in the order of the drop.
                    let order = order.clone();
                    let turn = font.is_none().then(|| order.borrow_mut().turn());
                    wasm_bindgen_futures::spawn_local(async move {
                        let read = f.bytes_async().await;
                        let bytes = read.inspect_err(|e| log::error!("couldn't read dropped file {name}: {e}")).ok();
                        if let Some(row) = font {
                            drop(reserved);
                            inbox.fonts.lock().unwrap_or_else(|e| e.into_inner()).push((row, bytes));
                            repaint.request_repaint();
                            return;
                        }
                        let Some(turn) = turn else { return };
                        // A file that waits for an earlier one keeps its bytes reserved.
                        let ready = order.borrow_mut().finish(turn, bytes.map(|bytes| (name, bytes, target, reserved)));
                        for (name, bytes, target, _reserved) in ready {
                            match target {
                                DropTarget::Place(d) => {
                                    place_inbox.lock().unwrap_or_else(|e| e.into_inner()).push(PlaceArrival { name, bytes, drop: d })
                                }
                                DropTarget::Open => inbox.dropped.lock().unwrap_or_else(|e| e.into_inner()).push((name, bytes)),
                            }
                            repaint.request_repaint();
                        }
                    });
                }
            }
            if let Some(text) = unread.take_text() {
                app.status(text);
            }
            app.ui(ui);
            crate::fonts::fetch_demand_fonts(&self.host.ctx);
            // The hosting page hears when unsaved changes appear or go away.
            if let Some(bridge) = &self.host.bridge {
                bridge.fetch_fonts();
                bridge.report_dirty(app);
            }
        }
    }
}

fn services(inbox: OpenInboxes, place_inbox: PlaceInbox, locks: Option<WebLocks>, ctx: egui::Context) -> Services {
    Services {
        // Plug-ins are checked and filters run in workers of their own, off the page.
        plugin_workers: vectorcraft_ui_egui::plugin_runs::workers(Box::new(crate::plugin_workers::PageWorkers { ctx })),
        // A download that couldn't be started, or a save the hosting page couldn't be sent, fails
        // the save or export it is for (#1693).
        download: Some(Box::new(|name: &str, bytes: &[u8]| download(name, bytes).inspect_err(|e| log::error!("couldn't save {name}: {e}")))),
        inbox: Some(inbox.dropped),
        page_inbox: Some(inbox.page),
        font_inbox: Some(inbox.fonts),
        // Files dropped on the canvas to place.
        place_inbox: Some(place_inbox),
        recovery_store: Some(Arc::new(BrowserStore { locks })),
        kept_fonts: Some(Rc::new(crate::font_store::BrowserFonts)),
        // File → Print: the browser's print dialog.
        print: Some(Box::new(BrowserPrint)),
        ..Default::default()
    }
}

/// Data Recovery's store on the web: the browser's local storage (kept across visits and shared by
/// the site's tabs), each entry as base64 under [`RECOVERY_PREFIX`]`<area>/<name>`. It has no
/// locks: each tab holds its area with a heartbeat, judged by the browser's clock, and with a Web
/// Lock named after it where the browser has them (`locks`), which a tab whose timers are paused
/// in the background keeps.
struct BrowserStore {
    locks: Option<WebLocks>,
}

const RECOVERY_PREFIX: &str = "vectorcraft-recovery/";

fn js_err(e: wasm_bindgen::JsValue) -> String {
    format!("{e:?}")
}

fn local_storage() -> Result<web_sys::Storage, String> {
    web_sys::window().ok_or("no window")?.local_storage().map_err(js_err)?.ok_or_else(|| "browser storage is turned off".into())
}

impl RecoveryStore for BrowserStore {
    fn list(&self) -> Result<Vec<String>, String> {
        let s = local_storage()?;
        let n = s.length().map_err(js_err)?;
        Ok((0..n).filter_map(|i| s.key(i).ok().flatten()).filter_map(|k| k.strip_prefix(RECOVERY_PREFIX).map(str::to_string)).collect())
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        let text = local_storage()?.get_item(&format!("{RECOVERY_PREFIX}{name}")).map_err(js_err)?;
        text.and_then(|t| vectorcraft_format::base64_decode(&t)).ok_or_else(|| format!("{name}: no such recovery entry"))
    }
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        local_storage()?
            .set_item(&format!("{RECOVERY_PREFIX}{name}"), &vectorcraft_format::base64_encode(bytes))
            .map_err(|e| format!("browser storage is full or turned off: {}", js_err(e)))
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        local_storage()?.remove_item(&format!("{RECOVERY_PREFIX}{name}")).map_err(js_err)
    }
    fn location(&self) -> String {
        "browser storage".into()
    }
    fn now(&self) -> Option<i64> {
        Some((js_sys::Date::now() / 1000.0) as i64)
    }
    fn announce(&self, area: &str) -> Option<Hold> {
        self.locks.as_ref()?.hold(area)
    }
    fn announced(&self, area: &str) -> Option<bool> {
        self.locks.as_ref().map(|l| l.held(area))
    }
}

/// A file the app would download, kept in the page instead: by the page's script when it captures
/// downloads (`crate::api`), else by the page hosting the app (`crate::host`); `None` when neither
/// takes it. Both the shell's downloads ([`download`]) and the file service's saves
/// ([`BrowserFiles::page_saves`], installed when hosted) come here, so the page's script takes
/// either first.
fn page_save(path: &str, bytes: &[u8], save_as: bool) -> Option<Result<(), String>> {
    crate::api::capture(path, bytes).or_else(|| craft_web_host::files::page_save(path, bytes, save_as))
}

/// Save `bytes` as the file named by the last component of `path`: kept by the page first
/// ([`page_save`]: the page script's captured downloads, else the page hosting the app), and
/// downloaded by the browser only when no page takes it.
fn download(path: &str, bytes: &[u8]) -> Result<(), String> {
    if let Some(saved) = page_save(path, bytes, false) {
        return saved;
    }
    let js = |e: wasm_bindgen::JsValue| format!("{e:?}");
    let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "vectorcraft".into());
    let window = web_sys::window().ok_or("no window")?;
    let document = window.document().ok_or("no document")?;
    let url = blob_url(bytes, fileio::format_for_name(&name).map_or("application/octet-stream", |f| f.mime))?;
    let a: web_sys::HtmlAnchorElement = document.create_element("a").map_err(js)?.dyn_into().map_err(|_| "not an anchor")?;
    a.set_href(&url);
    a.set_download(&name);
    a.style().set_property("display", "none").map_err(js)?;
    let body = document.body().ok_or("no body")?;
    body.append_child(&a).map_err(js)?;
    a.click();
    a.remove();
    // Revoke after the click has been dispatched; the download keeps its own reference.
    let revoke = wasm_bindgen::closure::Closure::once_into_js(move || {
        web_sys::Url::revoke_object_url(&url).ok();
    });
    // The download has started: a timer that can't be set leaves the URL allocated, no more.
    let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(revoke.unchecked_ref(), 10_000);
    Ok(())
}

/// An object URL of a blob of `bytes` with media type `mime` (revoke it when done).
fn blob_url(bytes: &[u8], mime: &str) -> Result<String, String> {
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type(mime);
    let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts).map_err(js_err)?;
    web_sys::Url::create_object_url_with_blob(&blob).map_err(js_err)
}

/// File → Print in the browser: the job's PDF in a hidden frame, printed through the browser's
/// print dialog (which picks the printer).
struct BrowserPrint;

/// The frame holding the last print job (the next job replaces it).
const PRINT_FRAME_ID: &str = "vectorcraft-print-frame";

impl PrintService for BrowserPrint {
    fn printers(&mut self) -> Vec<Printer> {
        // Browsers don't tell pages about printers: their print dialog lists them.
        vec![]
    }

    fn print(&mut self, job: &PrintJob) -> Result<String, String> {
        print_pdf(job.pdf, job.title)?;
        Ok(format!("Printing “{}”: pick the printer in the browser's print dialog", job.title))
    }

    fn opens_dialog(&self) -> bool {
        true
    }

    fn take_failures(&mut self) -> Vec<PrintFailure> {
        PRINT_FAILURES.with(RefCell::take)
    }
}

thread_local! {
    /// The jobs whose print dialog the browser did not open. They outlive the services, which a graphics restart replaces.
    static PRINT_FAILURES: RefCell<Vec<PrintFailure>> = const { RefCell::new(Vec::new()) };
    /// The title of the job whose frame is still loading, so its print dialog has not been asked for.
    static PRINT_LOADING: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Take the job that is still loading, if any, and report it as failed when `result` is an error.
fn settle_print(result: Result<(), String>) {
    let title = PRINT_LOADING.with(RefCell::take);
    if let (Some(title), Err(error)) = (title, result) {
        log::error!("printing failed: {error}");
        PRINT_FAILURES.with(|failures| failures.borrow_mut().push(PrintFailure { title, error }));
        crate::api::repaint();
    }
}

/// Ask for the browser's print dialog for the PDF in `frame`.
fn open_print_dialog(frame: &web_sys::HtmlIFrameElement) -> Result<(), String> {
    let window = frame.content_window().ok_or("the browser did not load the print job")?;
    window.focus().ok();
    window.print().map_err(js_err)
}

/// Load `pdf` in a hidden frame, which asks for the print dialog once it has loaded. A failure then, or a later
/// job that takes the frame's place first, goes to [`PRINT_FAILURES`] under `title`.
fn print_pdf(pdf: &[u8], title: &str) -> Result<(), String> {
    let document = web_sys::window().and_then(|w| w.document()).ok_or("no document")?;
    // The previous job's frame and its blob go first.
    if let Some(old) = document.get_element_by_id(PRINT_FRAME_ID) {
        if let Some(url) = old.get_attribute("src") {
            web_sys::Url::revoke_object_url(&url).ok();
        }
        old.remove();
        settle_print(Err("another print job replaced it before the print dialog opened".into()));
    }
    let url = blob_url(pdf, "application/pdf")?;
    let frame: web_sys::HtmlIFrameElement = document.create_element("iframe").map_err(js_err)?.dyn_into().map_err(|_| "not a frame")?;
    frame.set_id(PRINT_FRAME_ID);
    // Out of sight but laid out: browsers don't print a frame that isn't.
    let style = frame.style();
    for (k, v) in [("position", "fixed"), ("right", "0"), ("bottom", "0"), ("width", "0"), ("height", "0"), ("border", "0")] {
        style.set_property(k, v).map_err(js_err)?;
    }
    let loaded = frame.clone();
    let onload = wasm_bindgen::closure::Closure::once_into_js(move || settle_print(open_print_dialog(&loaded)));
    frame.set_onload(Some(onload.unchecked_ref()));
    frame.set_src(&url);
    document.body().ok_or("no body")?.append_child(&frame).map_err(js_err)?;
    // The frame loads later, so its handler finds the title.
    PRINT_LOADING.with(|loading| loading.replace(Some(title.to_string())));
    Ok(())
}
