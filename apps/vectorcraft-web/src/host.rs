//! Host modes: a page that runs VectorCraft (in an `<iframe>`, or in its own document) opens files
//! in it and stores what it saves instead of the browser downloading them. The messages and the
//! two transports are `craft-web-host`'s (storytold/craft-libs#358), the contract every Craft app's
//! web build speaks, with the `vectorcraft:` prefix; this module is VectorCraft's part of it. The
//! protocol for page authors is `docs/web-embed.md`.
//!
//! - `?host=parent` (an `<iframe>`) talks to the same-origin parent over `postMessage`;
//!   `data-host="page"` on the canvas (the page's own document) uses `CustomEvent`s on the canvas.
//!   With no parent, or a parent on another origin, there is no bridge: the normal app, with
//!   downloads.
//! - `vectorcraft:ready` once the app runs: send a file now. VectorCraft reads bytes, so it says
//!   `file: false`.
//! - `vectorcraft:open` (from the host) opens the file as `window.vectorcraft.openFile` does: as the
//!   page's script, so what needs the person (installing a plug-in) still waits for them. One with
//!   no name, over [`MAX_OPEN_BYTES`], or passed as a `File` rather than `bytes` is refused with
//!   `vectorcraft:failed` before it is copied, and so is one the app hasn't the memory to copy
//!   ([`copied`]) or whose bytes it couldn't read.
//! - `vectorcraft:save` (to the host) carries every file VectorCraft would otherwise download
//!   (Save, Save As, exports), each under its own name; a save is done once it is posted. The
//!   shell's downloads and the file service's page saves (`BrowserFiles::page_saves`) both send it
//!   through `web::page_save`, where the page's own `window.vectorcraft.captureDownloads(true)`
//!   still takes them first.
//! - `vectorcraft:dirty` whenever unsaved changes appear or go away; `vectorcraft:failed` when the
//!   app couldn't start or gave up on its graphics, or a message from the host was refused.

/// The app id in the host messages (`vectorcraft:ready`).
#[cfg(target_arch = "wasm32")]
const APP: &str = "vectorcraft";

/// The largest file taken from the host page, refused before it is copied into the app's memory.
pub(crate) const MAX_OPEN_BYTES: u64 = 512 << 20;

/// Why a file the host sent can't be opened ([`refusal`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// No name, or one with nothing left once cleaned: VectorCraft opens a file by its extension.
    NoName,
    /// Sent as a `File` or `Blob`, which VectorCraft doesn't read.
    NotBytes,
    /// Longer than [`MAX_OPEN_BYTES`], or of a length that isn't a number.
    TooLarge,
}

/// Why a file the host sent can't be opened: `None` when it can. `name` is the cleaned name the
/// host sent, if any (VectorCraft opens a file by its name's extension); `size` is the data's own
/// length (a host's `size` field is not trusted), NaN when it couldn't be read; `bytes` is
/// whether it came as bytes rather than as a `File` or `Blob`, which VectorCraft doesn't read.
pub(crate) fn refusal(name: Option<&str>, size: f64, bytes: bool) -> Option<Refusal> {
    if name.is_none() {
        return Some(Refusal::NoName);
    }
    if !bytes {
        return Some(Refusal::NotBytes);
    }
    if !size.is_finite() || size > MAX_OPEN_BYTES as f64 {
        return Some(Refusal::TooLarge);
    }
    None
}

/// Why a host's bytes weren't copied.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CopyFailed {
    /// The app's memory can't hold them.
    NoMemory,
    /// The page's view couldn't be read (`copy` failed).
    Unreadable,
}

/// A file of `len` bytes from the host, copied into the app's memory by `copy`, which reports a
/// view it couldn't read. Memory that can't be had is refused, not aborted on: an allocation that
/// fails aborts, which would end the host's message handler midway and leave the bridge deaf to
/// every later message. An empty one is never copied: there is nothing to copy, and a view whose
/// `ArrayBuffer` was detached (the page transferred it to a worker) reads as empty.
///
/// Interim: craft-web-host now has this copy for every app's bridge (`FileData::bytes`,
/// storytold/craft-libs#5212); a follow-up replaces this one with it.
pub(crate) fn copied(len: usize, copy: impl FnOnce(&mut [u8]) -> Result<(), ()>) -> Result<Vec<u8>, CopyFailed> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| CopyFailed::NoMemory)?;
    if len > 0 {
        bytes.resize(len, 0);
        copy(&mut bytes).map_err(|()| CopyFailed::Unreadable)?;
    }
    Ok(bytes)
}

#[cfg(target_arch = "wasm32")]
pub(crate) use bridge::Bridge;

#[cfg(target_arch = "wasm32")]
mod bridge {
    use std::cell::RefCell;
    use std::rc::Rc;

    use craft_web_host::Mode;
    use craft_web_host::web::{FileData, Host, Message};
    use vectorcraft_ui_egui::VectorcraftApp;

    use super::{CopyFailed, Refusal};
    use crate::web::Inbox;

    /// The page hosting VectorCraft, kept across graphics restarts.
    #[derive(Clone)]
    pub(crate) struct Bridge {
        /// Made again on the new canvas after a graphics restart, in page mode ([`Self::move_to`]).
        host: Rc<RefCell<Host>>,
        /// Where the host's files go: the page script's inbox.
        inbox: Inbox,
        /// The current runner's context, woken when a file arrives (a restart makes a new one).
        ctx: Rc<RefCell<Option<egui::Context>>>,
    }

    impl Bridge {
        /// The bridge for this page, hearing the host's files into `inbox`, or `None` when
        /// VectorCraft isn't hosted ([`Host::connect`]). Connecting also routes the file service's
        /// saves to the page (`craft_web_host::files::page_save`).
        pub(crate) fn connect(canvas: &web_sys::HtmlCanvasElement, inbox: Inbox) -> Option<Self> {
            let bridge = Self { host: Rc::new(RefCell::new(Host::connect(super::APP, canvas)?)), inbox, ctx: Rc::default() };
            bridge.listen();
            Some(bridge)
        }

        fn host(&self) -> Host {
            self.host.borrow().clone()
        }

        fn listen(&self) {
            let bridge = self.clone();
            self.host().listen(move |message| match message {
                Message::Open { name, data } => bridge.open(name.as_deref(), &data),
                Message::AttachPdf { name, .. } => {
                    bridge.post_failed(&format!("{name}: VectorCraft opens a PDF with vectorcraft:open; it attaches no pages"))
                }
                // `host` (what the host supports) changes nothing; VectorCraft takes no host fonts,
                // and the contract has an app that doesn't ignore `fonts`; and it hands nothing
                // off and sends no save ids, so no `saved` or `handoff-done` answers anything.
                Message::Host { .. } | Message::Fonts { .. } | Message::Saved { .. } | Message::HandoffDone { .. } => {}
            });
        }

        /// After a graphics restart the app runs on a new canvas (the old one's context is gone):
        /// in page mode, where the host's messages are events on the canvas, the bridge moves to it.
        pub(crate) fn move_to(&self, canvas: &web_sys::HtmlCanvasElement) {
            if self.host().mode() != Mode::Page {
                return;
            }
            let Some(host) = Host::connect(super::APP, canvas) else {
                log::warn!("vectorcraft-web: the new canvas isn't hosted (no data-host=\"page\"): the host page no longer hears the app");
                return;
            };
            *self.host.borrow_mut() = host;
            self.listen();
        }

        fn open(&self, name: Option<&str>, data: &FileData) {
            let size = byte_length(data);
            if let Some(refused) = super::refusal(name, size, matches!(data, FileData::Bytes(_))) {
                let shown = name.unwrap_or_default();
                let why = match refused {
                    Refusal::NoName => "vectorcraft:open needs the file's `name`: VectorCraft opens a file by its extension".to_string(),
                    Refusal::NotBytes => format!("{shown}: VectorCraft opens a file sent as `bytes`, not as `file`"),
                    Refusal::TooLarge if !size.is_finite() => format!("{shown}: VectorCraft couldn't read the length of its `bytes`"),
                    Refusal::TooLarge => format!("{shown} is {size} bytes, over the {} MiB a host can open", super::MAX_OPEN_BYTES >> 20),
                };
                log::warn!("vectorcraft-web: {why}");
                self.post_failed(&why);
                return;
            }
            let (Some(name), FileData::Bytes(array)) = (name, data) else { return };
            // Copied before the inbox is locked: the lock is never held across a call into the page.
            // Never more than the size check passed (at most MAX_OPEN_BYTES): a view that grew since
            // is copied only up to it.
            let len = size as usize;
            let bytes = match super::copied(len, |into| copy_view(array, into)) {
                Ok(bytes) => bytes,
                Err(failed) => {
                    let why = match failed {
                        CopyFailed::NoMemory => format!("{name}: VectorCraft hasn't the memory for its {size} bytes"),
                        CopyFailed::Unreadable => format!("{name}: VectorCraft couldn't read its `bytes`"),
                    };
                    log::warn!("vectorcraft-web: {why}");
                    self.post_failed(&why);
                    return;
                }
            };
            self.inbox.lock().unwrap_or_else(|e| e.into_inner()).push((name.to_string(), bytes));
            if let Some(ctx) = &*self.ctx.borrow() {
                ctx.request_repaint();
            }
        }

        /// The context to wake for the files that arrive from now on.
        pub(crate) fn set_context(&self, ctx: egui::Context) {
            *self.ctx.borrow_mut() = Some(ctx);
        }

        /// The app runs: the host can send a document.
        pub(crate) fn post_ready(&self) {
            if let Err(e) = self.host().post_ready(env!("CARGO_PKG_VERSION"), false) {
                log::error!("vectorcraft-web: couldn't tell the host the app is ready: {e}");
            }
        }

        /// The app couldn't start or gave up on its graphics, or a message from the host was
        /// refused.
        pub(crate) fn post_failed(&self, error: &str) {
            if let Err(e) = self.host().post_failed(error, None) {
                log::error!("vectorcraft-web: couldn't tell the host about {error}: {e}");
            }
        }

        /// Whether any open document has unsaved changes, as the window's close button asks (the
        /// crate posts only a change).
        pub(crate) fn report_dirty(&self, app: &VectorcraftApp) {
            self.host().post_dirty(vectorcraft_ui_egui::unsaved::any_dirty(app));
        }
    }

    /// The data's length in bytes, read as the page's number by the typed arrays' own getter
    /// ([`view_field`]). `FileData::size` reads a typed array's `length` as a `u32`, which wraps
    /// past 4 GiB: a 4 GiB + 10 byte buffer would read as 10 bytes, pass the size check, and then
    /// fail to copy. Unreadable reads as NaN, which is refused. A `Blob`'s size isn't read: one is
    /// refused whatever its size, and its `size` is the page's object to read, which can throw.
    ///
    /// Interim: craft-web-host now measures and copies a host's bytes this way itself
    /// (storytold/craft-libs#5080, #5212); a follow-up replaces this with `FileData::bytes`.
    fn byte_length(data: &FileData) -> f64 {
        match data {
            FileData::Bytes(array) => view_field(array, "byteLength").and_then(|length| length.as_f64()).unwrap_or(f64::NAN),
            FileData::Blob(_) => f64::NAN,
        }
    }

    /// A field of the host's view as the typed array itself holds it: read by the typed arrays'
    /// own getter, so a property the page defined on its object (an own `byteLength`, say) is not
    /// what is read. `None` when the getter throws (not a typed array) or can't be found.
    fn view_field(array: &js_sys::Uint8Array, field: &str) -> Option<wasm_bindgen::JsValue> {
        use wasm_bindgen::JsCast;
        let typed_array = js_sys::Object::get_prototype_of(&js_sys::Uint8Array::new_with_length(0).into());
        let typed_array = js_sys::Object::get_prototype_of(&typed_array.into());
        let descriptor = js_sys::Object::get_own_property_descriptor(&typed_array, &field.into());
        let getter = js_sys::Reflect::get(&descriptor, &"get".into()).ok()?.dyn_into::<js_sys::Function>().ok()?;
        getter.call0(array).ok()
    }

    /// Copies the host's view into `into`, which is no longer than the length the size check
    /// read. The view is built on the view's own buffer and offset, read as [`view_field`] reads
    /// them, by VectorCraft's own `Uint8Array` constructor (not by the host's object: `subarray`
    /// would use its constructor). The construction goes through `Reflect`, so anything that
    /// throws (a constructor the page replaced, a view that no longer fits its buffer) is reported
    /// as [`CopyFailed::Unreadable`], not left to end the handler.
    fn copy_view(array: &js_sys::Uint8Array, into: &mut [u8]) -> Result<(), ()> {
        use wasm_bindgen::JsCast;
        let buffer = view_field(array, "buffer").ok_or(())?;
        let offset = view_field(array, "byteOffset").ok_or(())?;
        let args = js_sys::Array::of3(&buffer, &offset, &(into.len() as f64).into());
        let constructor = js_sys::Uint8Array::new_with_length(0).constructor();
        let view = js_sys::Reflect::construct(&constructor, &args).map_err(|_| ())?.dyn_into::<js_sys::Uint8Array>().map_err(|_| ())?;
        if view.length() as usize != into.len() {
            return Err(());
        }
        view.copy_to(into);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_file_up_to_the_limit_sent_as_bytes_opens() {
        assert_eq!(refusal(Some("logo.svg"), 0.0, true), None);
        assert_eq!(refusal(Some("big.ai"), MAX_OPEN_BYTES as f64, true), None);
    }

    #[test]
    fn a_file_past_the_limit_is_refused() {
        assert_eq!(refusal(Some("big.ai"), MAX_OPEN_BYTES as f64 + 1.0, true), Some(Refusal::TooLarge));
        assert_eq!(refusal(Some("big.ai"), f64::NAN, true), Some(Refusal::TooLarge));
    }

    #[test]
    fn a_file_sent_as_a_blob_is_refused_whatever_its_size() {
        assert_eq!(refusal(Some("logo.svg"), 10.0, false), Some(Refusal::NotBytes));
        assert_eq!(refusal(Some("big.ai"), MAX_OPEN_BYTES as f64 + 1.0, false), Some(Refusal::NotBytes));
    }

    #[test]
    fn a_file_with_no_name_is_refused() {
        assert_eq!(refusal(None, 10.0, true), Some(Refusal::NoName));
        assert_eq!(refusal(None, 10.0, false), Some(Refusal::NoName));
    }

    #[test]
    fn an_empty_file_is_never_copied_from_the_page() {
        // A detached view reads as empty and throws when copied.
        assert_eq!(copied(0, |_| panic!("an empty file was copied")), Ok(Vec::new()));
        assert_eq!(
            copied(3, |into| {
                into.copy_from_slice(b"svg");
                Ok(())
            }),
            Ok(b"svg".to_vec())
        );
    }

    #[test]
    fn a_view_that_cant_be_read_is_refused() {
        assert_eq!(copied(3, |_| Err(())), Err(CopyFailed::Unreadable));
    }

    #[test]
    fn a_file_the_memory_cant_hold_is_refused_before_it_is_copied() {
        assert_eq!(copied(usize::MAX, |_| panic!("a file was copied with no room for it")), Err(CopyFailed::NoMemory));
    }
}
