//! Craft-fonts faces served beside the wasm (`fonts/<sha16>/…`, copied by
//! `cargo xtask web-fonts`) instead of embedded: [`load_startup_fonts`] fetches the `startup`
//! ones before the app starts, [`spawn_background_fonts`] the `background` and
//! `background+interface` ones once it runs, and [`fetch_demand_fonts`] the `demand` ones that the
//! type of a document needs, all into the document font database. The interface's own faces are fetched
//! by the font stack through [`BrowserFetcher`]. Each file is checked against its SHA-256, and one that
//! stops arriving is asked for again from where it stopped (`font_download`). A face that fails is
//! logged; a `demand` face is fetched again later, and the others are skipped. With `WEB_FONTS` empty,
//! the app skips the craft-fonts fetches and still reads the site's own `fonts/manifest.txt`.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use craft::ui::fonts::{FetchDone, FetchWake, FontFetcher};
use vectorcraft_text::{FontDb, SERVED_FONTS, ServedFace, WEB_FONTS, WebFont};
use vectorcraft_ui_egui::i18n;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast as _, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::font_download::{self, Answer, Arrived, Connection, Download, Waiting};
use crate::font_timeout::Limits;
use crate::{font_manifest, font_timeout};

/// Per startup face: the page shows its loading text meanwhile.
const STARTUP_TIMEOUT_MS: i32 = 20_000;
/// Per background face.
const BACKGROUND_TIMEOUT_MS: i32 = font_timeout::MIN_TIMEOUT_MS;
/// Background fetches at once, leaving the connection to the app's own requests.
const BACKGROUND_PARALLEL: usize = 4;
/// The most bytes of one file whose size is not known.
const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;
const MAX_HOST_FONT_TOTAL_BYTES: usize = 256 * 1024 * 1024;

thread_local! {
    /// The background fetch runs once per page, though a graphics restart creates the app again.
    static BACKGROUND_STARTED: Cell<bool> = const { Cell::new(false) };
    /// Who gets the served faces that are being fetched.
    static WAITING: RefCell<Waiting> = RefCell::default();
    /// What arrived of the craft-fonts files whose last fetch failed, by URL.
    static UNFINISHED: RefCell<BTreeMap<&'static str, Download>> = const { RefCell::new(BTreeMap::new()) };
    /// A document font was registered that the app has not taken up yet. It stays set through a
    /// graphics restart, for the app that runs next.
    static DOCUMENT_FONTS_CHANGED: Cell<bool> = const { Cell::new(false) };
}

/// Fetches the interface font stack's served faces with the browser's `fetch`, and keeps its time.
pub struct BrowserFetcher;

impl FontFetcher for BrowserFetcher {
    fn fetch(&self, url: &'static str, integrity: &'static str, done: FetchDone) {
        let context = i18n::face_context();
        let arrived = move |result: Result<Vec<u8>, String>| {
            // The interface stops offering a language while the face it needs fails to load. After a
            // graphics restart the file goes to the old context, which says nothing about the new one.
            if context == i18n::face_context() {
                i18n::note_served_face(url, result.is_ok());
            }
            done(result)
        };
        fetch_served(url, integrity, Box::new(arrived));
    }

    fn now(&self) -> f64 {
        craft::platform::clock::monotonic_ms() / 1000.0
    }

    fn after(&self, seconds: f64, wake: FetchWake) {
        let ms = (seconds * 1000.0).ceil().clamp(0.0, f64::from(i32::MAX)) as i32;
        wasm_bindgen_futures::spawn_local(async move {
            crate::api::sleep(ms).await;
            wake();
        });
    }
}

/// Fetch and register the `startup` faces (one after the other). Returns how many loaded.
pub async fn load_startup_fonts() -> usize {
    let mut loaded = 0;
    for f in WEB_FONTS.iter().filter(|f| f.startup && !f.demand) {
        if load(f, STARTUP_TIMEOUT_MS).await {
            loaded += 1;
        }
    }
    loaded
}

/// Start the bundled background faces and optional host manifest once per page. When a face
/// registers, wake the current runner so that it lays the open documents out again.
pub fn spawn_background_fonts(ctx: crate::keys::ContextSlot) {
    if BACKGROUND_STARTED.with(|s| s.replace(true)) {
        return;
    }
    wasm_bindgen_futures::spawn_local(load_host_fonts(ctx.clone()));
    let queue: Rc<Vec<&'static WebFont>> = Rc::new(WEB_FONTS.iter().filter(|f| !f.startup && !f.demand).collect());
    let next = Rc::new(Cell::new(0usize));
    for _ in 0..BACKGROUND_PARALLEL.min(queue.len()) {
        let (queue, next, ctx) = (queue.clone(), next.clone(), ctx.clone());
        wasm_bindgen_futures::spawn_local(async move {
            loop {
                let i = next.get();
                next.set(i + 1);
                let Some(f) = queue.get(i) else { break };
                if load(f, BACKGROUND_TIMEOUT_MS).await {
                    note_document_font_ready(&ctx);
                }
            }
        });
    }
}

/// Start to fetch the `demand` faces that type has asked for since the last call. When a face
/// registers, wake the current runner so that it lays the open documents out again.
pub fn fetch_demand_fonts(ctx: &crate::keys::ContextSlot) {
    for face in FontDb::global().take_demand_faces() {
        fetch_for_documents(face, 0, ctx.clone());
    }
}

/// Fetch `face` for the documents after `failures` failed fetches, and when this one fails too, again
/// later, unless the font has been added in another way by then.
fn fetch_for_documents(face: ServedFace, failures: u32, ctx: crate::keys::ContextSlot) {
    let arrived = move |result: Result<Vec<u8>, String>| match result {
        Ok(bytes) => {
            if register(&face.name(), bytes) {
                note_document_font_ready(&ctx);
            }
        }
        Err(e) => {
            log::warn!("web font {}: {e}", face.name());
            wasm_bindgen_futures::spawn_local(async move {
                crate::api::sleep(font_timeout::retry_ms(failures)).await;
                if !FontDb::global().has_font_of(&face) {
                    fetch_for_documents(face, failures.saturating_add(1), ctx);
                }
            });
        }
    };
    fetch_served(face.url, face.integrity, Box::new(arrived));
}

/// Register the pending reflow before waking whichever runner can draw the new font.
fn note_document_font_ready(ctx: &crate::keys::ContextSlot) {
    DOCUMENT_FONTS_CHANGED.with(|changed| changed.set(true));
    if let Some(ctx) = ctx.borrow().as_ref() {
        ctx.request_repaint();
    }
}

/// Takes the pending reflow for the runner's next app tick.
pub(crate) fn take_document_font_refresh() -> bool {
    DOCUMENT_FONTS_CHANGED.with(|changed| changed.replace(false))
}

/// The optional host manifest is fetched after startup. Keep its requests sequential so
/// the existing background queue and the app's own traffic retain their connections.
async fn load_host_fonts(ctx: crate::keys::ContextSlot) {
    let (Ok(bytes), _) = fetch_host("fonts/manifest.txt", "", STARTUP_TIMEOUT_MS, font_manifest::MAX_MANIFEST_BYTES).await else { return };
    let Ok(text) = std::str::from_utf8(&bytes) else { return };
    let mut remaining = MAX_HOST_FONT_TOTAL_BYTES;
    for file in font_manifest::parse(text) {
        if remaining == 0 {
            break;
        }
        let (result, received) = fetch_host(&file.path, &file.integrity, BACKGROUND_TIMEOUT_MS, remaining).await;
        remaining = remaining.saturating_sub(received);
        match result {
            Ok(bytes) => {
                if FontDb::global().add_served_font(bytes) > 0 {
                    note_document_font_ready(&ctx);
                }
            }
            Err(error) => log::warn!("host document font {}: {error}", file.path),
        }
    }
}

/// Fetch one face and add it to the font database. False (and a console warning) on failure.
async fn load(f: &WebFont, timeout_ms: i32) -> bool {
    let name = format!("{} {}", f.family, f.style);
    match fetch(f.url, &mut Download::new(f.integrity, MAX_FONT_BYTES), timeout_ms).await {
        Ok(bytes) => register(&name, bytes),
        Err(e) => {
            log::warn!("web font {name}: {e}");
            false
        }
    }
}

/// Add the file of the face `name` to the font database. False (and a console warning) when it adds no
/// face.
fn register(name: &str, bytes: Vec<u8>) -> bool {
    let added = FontDb::global().add_served_font(bytes) > 0;
    if !added {
        log::warn!("web font {name}: not a font, or already loaded");
    }
    added
}

/// What is missing of `file`, the craft-fonts file at `url` (relative to the page), in at most
/// `total_ms`.
async fn fetch(url: &str, file: &mut Download, total_ms: i32) -> Result<Vec<u8>, String> {
    let mut connection = Browser::new(url, web_sys::RequestRedirect::Follow)?;
    font_download::fetch(file, &mut connection, Limits::within(total_ms)).await
}

/// Have `arrived` take the served face at `url`, checked against `integrity`, or the reason why its
/// fetch failed. A face that is already being fetched is not fetched a second time.
fn fetch_served(url: &'static str, integrity: &'static str, arrived: Arrived) {
    if !WAITING.with_borrow_mut(|waiting| waiting.add(url, arrived)) {
        return;
    }
    wasm_bindgen_futures::spawn_local(async move {
        let result = fetch_rest(url, integrity).await;
        let waiting = WAITING.with_borrow_mut(|waiting| waiting.end(url));
        font_download::hand_out(result, waiting);
    });
}

/// The served face at `url`, checked against `integrity`. A face whose fetch failed is asked for again,
/// so what arrived of it is kept, and the next fetch asks for the rest.
async fn fetch_rest(url: &'static str, integrity: &str) -> Result<Vec<u8>, String> {
    let size = SERVED_FONTS.iter().find(|f| f.url == url).map(|f| f.size);
    let kept = UNFINISHED.with_borrow_mut(|files| files.remove(url));
    let mut file = kept.unwrap_or_else(|| {
        let file = Download::new(integrity, MAX_FONT_BYTES);
        match size.and_then(|size| usize::try_from(size).ok()) {
            Some(size) => file.of_size(size),
            None => file,
        }
    });
    let result = fetch(url, &mut file, font_timeout::for_size(size.unwrap_or(0))).await;
    if result.is_err() && file.kept() > 0 {
        UNFINISHED.with_borrow_mut(|files| files.insert(url, file));
    }
    result
}

/// The host-provided manifest or file at `url`, which stays within the site, in at most `total_ms`,
/// with at most `budget` bytes arriving for it; and how many did.
async fn fetch_host(url: &str, integrity: &str, total_ms: i32, budget: usize) -> (Result<Vec<u8>, String>, usize) {
    let mut file = Download::new(integrity, budget.min(MAX_FONT_BYTES)).within(budget);
    let result = match host_url(url).and_then(|url| Browser::new(&url, web_sys::RequestRedirect::Error)) {
        Ok(mut connection) => font_download::fetch(&mut file, &mut connection, Limits::within(total_ms)).await,
        Err(error) => Err(error),
    };
    (result, file.received())
}

/// What is missing of `file`, which a font index of the hosting page puts at `url`, on any origin, in
/// at most `total_ms`. The request says nothing of the page: no referrer, and `fetch` sends cookies to
/// the page's own origin alone (storytold/craft-contrib RFC-0034 section 2.4).
pub(crate) async fn fetch_listed(url: &str, file: &mut Download, total_ms: i32) -> Result<Vec<u8>, String> {
    let mut connection = Browser::new(url, web_sys::RequestRedirect::Follow)?;
    connection.referrer = web_sys::ReferrerPolicy::NoReferrer;
    font_download::fetch(file, &mut connection, Limits::within(total_ms)).await
}

fn host_url(url: &str) -> Result<String, String> {
    let location = web_sys::window().ok_or("no window")?.location();
    let resolved = web_sys::Url::new_with_base(url, &location.href().map_err(js)?).map_err(js)?;
    if resolved.origin() != location.origin().map_err(js)? {
        return Err("host font must be served beside the app".into());
    }
    Ok(resolved.href())
}

/// The browser's `fetch` for one file, read as its bytes arrive. The browser gives out a file that it
/// checks against an integrity value only once all of it is there, so the [`Download`] checks it.
struct Browser {
    window: web_sys::Window,
    url: String,
    redirect: web_sys::RequestRedirect,
    referrer: web_sys::ReferrerPolicy,
    /// The request made last.
    abort: Option<web_sys::AbortController>,
    body: Option<web_sys::ReadableStreamDefaultReader>,
    chunk: Option<js_sys::Uint8Array>,
}

impl Browser {
    fn new(url: &str, redirect: web_sys::RequestRedirect) -> Result<Self, String> {
        let window = web_sys::window().ok_or("no window")?;
        let referrer = web_sys::ReferrerPolicy::None;
        Ok(Self { window, url: url.into(), redirect, referrer, abort: None, body: None, chunk: None })
    }

    /// End the request made last, if it has not ended.
    fn end(&mut self) {
        self.chunk = None;
        if let Some(body) = self.body.take() {
            body.release_lock();
        }
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
    }

    /// What `wait` gives, with the request made last aborted after `wait_ms`, which ends the wait.
    async fn within(&self, wait_ms: i32, wait: JsFuture) -> Result<JsValue, String> {
        let abort = self.abort.clone().ok_or("no request was made")?;
        let on_timeout = Closure::<dyn FnMut()>::new(move || abort.abort());
        let callback = on_timeout.as_ref().unchecked_ref();
        let timer = self.window.set_timeout_with_callback_and_timeout_and_arguments_0(callback, wait_ms).map_err(js)?;
        let result = wait.await;
        self.window.clear_timeout_with_handle(timer);
        // Kept alive until the timer can no longer fire.
        drop(on_timeout);
        result.map_err(js)
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.end();
    }
}

impl Connection for Browser {
    async fn ask(&mut self, range: Option<&str>, wait_ms: i32) -> Result<Answer, String> {
        self.end();
        let abort = web_sys::AbortController::new().map_err(js)?;
        let init = web_sys::RequestInit::new();
        init.set_method("GET");
        init.set_signal(Some(&abort.signal()));
        init.set_redirect(self.redirect);
        init.set_referrer_policy(self.referrer);
        if let Some(range) = range {
            let headers = js_sys::Object::new();
            js_sys::Reflect::set(&headers, &JsValue::from_str("Range"), &JsValue::from_str(range)).map_err(js)?;
            init.set_headers(&headers);
        }
        self.abort = Some(abort);
        let answer = JsFuture::from(self.window.fetch_with_str_and_init(&self.url, &init));
        let response: web_sys::Response = self.within(wait_ms, answer).await?.dyn_into().map_err(js)?;
        if response.ok() {
            let stream = response.body().ok_or("empty font response")?;
            self.body = Some(stream.get_reader().dyn_into().map_err(|error| js(error.into()))?);
        }
        let headers = response.headers();
        let content_range = headers.get("Content-Range").map_err(js)?;
        let encoding = headers.get("Content-Encoding").map_err(js)?;
        let encoded = encoding.is_some_and(|encoding| !encoding.trim().eq_ignore_ascii_case("identity"));
        Ok(Answer { status: response.status(), content_range, encoded })
    }

    async fn next(&mut self, wait_ms: i32) -> Result<Option<usize>, String> {
        let part = JsFuture::from(self.body.as_ref().ok_or("no request was made")?.read());
        let part = self.within(wait_ms, part).await?;
        if js_sys::Reflect::get(&part, &JsValue::from_str("done")).map_err(js)?.as_bool() == Some(true) {
            return Ok(None);
        }
        let chunk: js_sys::Uint8Array = js_sys::Reflect::get(&part, &JsValue::from_str("value")).map_err(js)?.dyn_into().map_err(js)?;
        let len = chunk.length() as usize;
        self.chunk = Some(chunk);
        Ok(Some(len))
    }

    fn take(&mut self) -> Vec<u8> {
        self.chunk.take().map(|chunk| chunk.to_vec()).unwrap_or_default()
    }

    fn now_ms(&self) -> f64 {
        craft::platform::clock::monotonic_ms()
    }
}

fn js(e: JsValue) -> String {
    e.dyn_ref::<js_sys::Error>().map_or_else(|| format!("{e:?}"), |e| String::from(e.message()))
}
