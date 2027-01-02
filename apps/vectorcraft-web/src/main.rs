//! VectorCraft in the browser.
//!
//! Runs the same [`vectorcraft_ui_egui::VectorcraftApp`] as the desktop app through eframe's web
//! runner (wgpu: WebGPU where available, WebGL2 otherwise). Build with `trunk build --release`
//! from this directory; see `docs/development.md` ("Web build").
//!
//! Differences from the desktop app:
//! - no TCP control server (browsers can't listen on sockets);
//! - File → Open uses the browser file picker, through the host's file service (`BrowserFiles`);
//! - Save / Export trigger a browser download, or go to the page hosting the app (`host`);
//! - plug-ins are checked when installed, and filters run, in Web Workers of their own
//!   (`plugin_workers`, the `vectorcraft-plugin-worker` build), so a plug-in never runs on the page;
//! - dropped files are read asynchronously by `web::WebShell` and delivered through the inboxes, the
//!   files to place and the files to open each in the order they were dropped (`drop_order`); a
//!   dropped or pasted file is read only when its size fits under the bytes `read_budget` allows;
//! - pen and finger input is read from Pointer Events by `pencil` (Apple Pencil pressure and
//!   hover, palm rejection, fingers navigate once a pen has been seen, the pen's eraser end
//!   selects the Eraser tool);
//! - a Cmd or Ctrl chord the keymap binds runs its command, not the browser's own action as well
//!   (`Cmd+=` zooms the canvas, not the page; `Cmd+Z` undoes in the document) (`keys`);
//! - the fonts of Type → Add Font Files are kept in the browser's IndexedDB (`font_store`).
//!
//! URL query flags: `?webgl` forces the WebGL2 backend instead of WebGPU; `?lang=es` (any
//! language code) stands in for the browser's languages when the interface language is Automatic;
//! `?host=parent` (in an `<iframe>`), or `data-host="page"` on the canvas, lets the page hosting
//! the app open files in it and store what it saves (`host`; protocol: `docs/web-embed.md`).

#[cfg(target_arch = "wasm32")]
mod api;
#[cfg(any(target_arch = "wasm32", test))]
mod drop_order;
#[cfg(any(target_arch = "wasm32", test))]
mod file_drops;
#[cfg(any(target_arch = "wasm32", test))]
mod font_download;
#[cfg(any(target_arch = "wasm32", test))]
mod font_manifest;
#[cfg(any(target_arch = "wasm32", test))]
mod font_records;
#[cfg(target_arch = "wasm32")]
mod font_store;
#[cfg(any(target_arch = "wasm32", test))]
mod font_timeout;
#[cfg(target_arch = "wasm32")]
mod fonts;
#[cfg(any(target_arch = "wasm32", test))]
mod host;
#[cfg(any(target_arch = "wasm32", test))]
mod host_fonts;
#[cfg(any(target_arch = "wasm32", test))]
mod keys;
#[cfg(any(target_arch = "wasm32", test))]
mod locks;
#[cfg(any(target_arch = "wasm32", test))]
mod pencil;
#[cfg(target_arch = "wasm32")]
mod plugin_workers;
#[cfg(any(target_arch = "wasm32", test))]
mod read_budget;
#[cfg(any(target_arch = "wasm32", test))]
mod saved_files;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_arch = "wasm32")]
fn main() {
    web::start();
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("vectorcraft-web only runs in the browser: build it with `trunk build --release` in apps/vectorcraft-web");
}
