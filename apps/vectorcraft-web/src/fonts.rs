//! Craft-fonts faces served beside the wasm (`fonts/<sha16>/…`, copied by
//! `cargo xtask web-fonts`) instead of embedded: [`load_startup_fonts`] fetches the `startup`
//! ones before the app starts. [`spawn_background_fonts`] fetches `background` and
//! `background+interface` faces once it runs. Both register faces in the document font database. The interface's own faces are fetched by the font stack
//! through [`BrowserFetcher`]. The browser checks each file against its SHA-256 (Subresource
//! Integrity). A face that fails is logged and skipped: the app runs without it. With `WEB_FONTS`
//! empty (built without craft-fonts) these do nothing.

use std::cell::Cell;
use std::rc::Rc;

use craft::ui::fonts::{FetchDone, FetchWake, FontFetcher};
use vectorcraft_text::{FontDb, SERVED_FONTS, WEB_FONTS, WebFont};
use vectorcraft_ui_egui::i18n;
use wasm_bindgen::JsCast as _;
use wasm_bindgen::closure::Closure;
use wasm_bindgen_futures::JsFuture;

use crate::{font_manifest, font_timeout};

/// Per startup face: the page shows its loading text meanwhile.
const STARTUP_TIMEOUT_MS: i32 = 20_000;
/// Per background face.
const BACKGROUND_TIMEOUT_MS: i32 = font_timeout::MIN_TIMEOUT_MS;
/// Background fetches at once, leaving the connection to the app's own requests.
const BACKGROUND_PARALLEL: usize = 4;
const MAX_HOST_FONT_BYTES: usize = 64 * 1024 * 1024;
const MAX_HOST_FONT_TOTAL_BYTES: usize = 256 * 1024 * 1024;

thread_local! {
    /// The background fetch runs once per page, though a graphics restart creates the app again.
    static BACKGROUND_STARTED: Cell<bool> = const { Cell::new(false) };
    // Registrations can outlive a graphics runner. The next live runner takes them up together.
    static DOCUMENT_FONTS_CHANGED: Cell<bool> = const { Cell::new(false) };
}

/// Fetches the interface font stack's served faces with the browser's `fetch`, and keeps its time.
pub struct BrowserFetcher;

impl FontFetcher for BrowserFetcher {
    fn fetch(&self, url: &'static str, integrity: &'static str, done: FetchDone) {
        wasm_bindgen_futures::spawn_local(async move {
            let size = SERVED_FONTS.iter().find(|f| f.url == url).map_or(0, |f| f.size);
            let context = i18n::face_context();
            let result = fetch(url, integrity, font_timeout::for_size(size)).await;
            // The interface stops offering a language while the face it needs fails to load. After a
            // graphics restart the file goes to the old context, which says nothing about the new one.
            if context == i18n::face_context() {
                i18n::note_served_face(url, result.is_ok());
            }
            done(result)
        });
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
/// registers, wake the current runner so the font menus and document layouts pick it up.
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
    let received = Cell::new(0);
    let bytes = match fetch_limited("fonts/manifest.txt", "", STARTUP_TIMEOUT_MS, Some((font_manifest::MAX_MANIFEST_BYTES, &received))).await {
        Ok(bytes) => bytes,
        Err(_) => return,
    };
    let Ok(text) = std::str::from_utf8(&bytes) else { return };
    let mut remaining = MAX_HOST_FONT_TOTAL_BYTES;
    for file in font_manifest::parse(text) {
        if remaining == 0 {
            break;
        }
        let limit = remaining.min(MAX_HOST_FONT_BYTES);
        received.set(0);
        let result = fetch_limited(&file.path, &file.integrity, BACKGROUND_TIMEOUT_MS, Some((limit, &received))).await;
        remaining = remaining.saturating_sub(received.get());
        match result {
            Ok(bytes) => {
                if FontDb::global().add_font(bytes) > 0 {
                    note_document_font_ready(&ctx);
                }
            }
            Err(error) => log::warn!("host document font {}: {error}", file.path),
        }
    }
}

/// Fetch one face and add it to the font database. False (and a console warning) on failure.
async fn load(f: &WebFont, timeout_ms: i32) -> bool {
    let bytes = match fetch(f.url, f.integrity, timeout_ms).await {
        Ok(bytes) => bytes,
        Err(e) => {
            log::warn!("web font {} {}: {e}", f.family, f.style);
            return false;
        }
    };
    if FontDb::global().add_font(bytes) == 0 {
        log::warn!("web font {} {}: not a font, or already loaded", f.family, f.style);
        return false;
    }
    true
}

/// GET `url` (relative to the page) with Subresource Integrity `integrity`, aborted after
/// `timeout_ms`.
async fn fetch(url: &str, integrity: &str, timeout_ms: i32) -> Result<Vec<u8>, String> {
    fetch_limited(url, integrity, timeout_ms, None).await
}

/// The host-provided manifest and files stay within the site and within their byte budget.
async fn fetch_limited(url: &str, integrity: &str, timeout_ms: i32, limit: Option<(usize, &Cell<usize>)>) -> Result<Vec<u8>, String> {
    let window = web_sys::window().ok_or("no window")?;
    let host_url;
    let url = if limit.is_some() {
        let location = window.location();
        let resolved = web_sys::Url::new_with_base(url, &location.href().map_err(js)?).map_err(js)?;
        if resolved.origin() != location.origin().map_err(js)? {
            return Err("host font must be served beside the app".into());
        }
        host_url = resolved.href();
        host_url.as_str()
    } else {
        url
    };
    let abort = web_sys::AbortController::new().map_err(js)?;
    let init = web_sys::RequestInit::new();
    init.set_method("GET");
    init.set_signal(Some(&abort.signal()));
    if limit.is_some() {
        init.set_redirect(web_sys::RequestRedirect::Error);
    } else {
        init.set_integrity(integrity);
    }
    let on_timeout = {
        let abort = abort.clone();
        Closure::<dyn FnMut()>::new(move || abort.abort())
    };
    let timer = window.set_timeout_with_callback_and_timeout_and_arguments_0(on_timeout.as_ref().unchecked_ref(), timeout_ms).map_err(js)?;
    let result = async {
        let response: web_sys::Response = JsFuture::from(window.fetch_with_str_and_init(url, &init)).await.map_err(js)?.dyn_into().map_err(js)?;
        if !response.ok() {
            return Err(format!("HTTP {} for {url}", response.status()));
        }
        if let Some((limit, received)) = limit {
            let bytes = read_limited(response, limit, received).await?;
            // Browser fetch-level integrity waits for the complete response, so verify
            // supplied hashes after the bounded stream has been read.
            if !integrity.is_empty() {
                let digest = window.crypto().map_err(js)?.subtle().digest_with_str_and_u8_array("SHA-256", &bytes).map_err(js)?;
                let digest = JsFuture::from(digest).await.map_err(js)?;
                let actual = format!("sha256-{}", vectorcraft_format::base64_encode(&js_sys::Uint8Array::new(&digest).to_vec()));
                if actual != integrity {
                    return Err("host font SHA-256 mismatch".into());
                }
            }
            return Ok(bytes);
        }
        let buffer = JsFuture::from(response.array_buffer().map_err(js)?).await.map_err(js)?;
        Ok(js_sys::Uint8Array::new(&buffer).to_vec())
    }
    .await;
    if limit.is_some() && result.is_err() {
        abort.abort();
    }
    window.clear_timeout_with_handle(timer);
    // Kept alive until the timer can no longer fire.
    drop(on_timeout);
    result
}

/// Account for each browser stream chunk before copying it into wasm memory.
async fn read_limited(response: web_sys::Response, limit: usize, received: &Cell<usize>) -> Result<Vec<u8>, String> {
    let stream = response.body().ok_or("empty font response")?;
    let reader: web_sys::ReadableStreamDefaultReader = stream.get_reader().dyn_into().map_err(|error| js(error.into()))?;
    let result = async {
        let mut bytes = Vec::new();
        loop {
            let item = JsFuture::from(reader.read()).await.map_err(js)?;
            let done = js_sys::Reflect::get(&item, &wasm_bindgen::JsValue::from_str("done")).map_err(js)?;
            if done.as_bool() == Some(true) {
                return Ok(bytes);
            }
            let chunk = js_sys::Reflect::get(&item, &wasm_bindgen::JsValue::from_str("value")).map_err(js)?;
            let chunk: js_sys::Uint8Array = chunk.dyn_into().map_err(js)?;
            let size = chunk.length() as usize;
            received.set(received.get().saturating_add(size));
            if received.get() > limit {
                return Err("file exceeds the host font byte budget".into());
            }
            bytes.extend(chunk.to_vec());
        }
    }
    .await;
    reader.release_lock();
    result
}

fn js(e: wasm_bindgen::JsValue) -> String {
    format!("{e:?}")
}
