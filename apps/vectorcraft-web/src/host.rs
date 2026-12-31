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
//!   `vectorcraft:failed` before it is copied, and so is one the app hasn't the memory to copy or
//!   whose bytes it couldn't read (`craft_web_host`'s `FileData::bytes`). An `ArrayBuffer` the
//!   page had already transferred away isn't heard at all.
//! - `vectorcraft:fonts` (from the host) gives the font indexes of the fonts the page supplies, its
//!   whole set in place of the last ([`crate::host_fonts`]). A set refused changes nothing and is
//!   answered with `vectorcraft:failed`, its `error` starting `fonts:`.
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
pub(crate) const MAX_OPEN_BYTES: usize = 512 << 20;

/// Why a file the host sent wasn't opened.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Refusal {
    /// Sent as a `File` or `Blob`, which VectorCraft doesn't read.
    NotBytes,
    /// Longer than [`MAX_OPEN_BYTES`]: `size` bytes.
    TooLarge { size: f64 },
    /// The app's memory can't hold its `size` bytes.
    NoMemory { size: usize },
    /// Its bytes couldn't be read: a view whose buffer was transferred away or shrank past it.
    Unreadable,
}

/// What the host is told when `name` wasn't opened. It starts with fixed text: a file name may
/// start `fonts:`, which the host contract keeps for a refused font list.
pub(crate) fn refused_text(name: &str, why: Refusal) -> String {
    let why = match why {
        Refusal::NotBytes => "VectorCraft opens a file sent as `bytes`, not as `file`".to_string(),
        Refusal::TooLarge { size } => format!("its {size} bytes are over the {} MiB a host can open", MAX_OPEN_BYTES >> 20),
        Refusal::NoMemory { size } => format!("VectorCraft hasn't the memory for its {size} bytes"),
        Refusal::Unreadable => "VectorCraft couldn't read its `bytes`".to_string(),
    };
    format!("vectorcraft:open {name}: {why}")
}

#[cfg(target_arch = "wasm32")]
pub(crate) use bridge::Bridge;

#[cfg(target_arch = "wasm32")]
mod bridge {
    use std::cell::RefCell;
    use std::rc::Rc;

    use craft_web_host::Mode;
    use craft_web_host::web::{BytesRefused, FileData, FontIndexView, Host, Message};
    use vectorcraft_ui_egui::VectorcraftApp;

    use super::{MAX_OPEN_BYTES, Refusal, refused_text};
    use crate::host_fonts::HostFonts;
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
        /// The fonts the host supplies.
        fonts: HostFonts,
    }

    impl Bridge {
        /// The bridge for this page, hearing the host's files into `inbox`, or `None` when
        /// VectorCraft isn't hosted ([`Host::connect`]). Connecting also routes the file service's
        /// saves to the page (`craft_web_host::files::page_save`).
        pub(crate) fn connect(canvas: &web_sys::HtmlCanvasElement, inbox: Inbox) -> Option<Self> {
            let bridge =
                Self { host: Rc::new(RefCell::new(Host::connect(super::APP, canvas)?)), inbox, ctx: Rc::default(), fonts: HostFonts::default() };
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
                    bridge.refuse(&format!("vectorcraft:attach-pdf {name}: VectorCraft opens a PDF with vectorcraft:open; it attaches no pages"))
                }
                Message::Fonts { indexes } => {
                    let list = indexes.and_then(|views| views.iter().map(FontIndexView::copy).collect::<Result<Vec<_>, _>>());
                    match list {
                        Ok(list) => bridge.fonts.give(list, bridge.wake()),
                        Err(problem) => bridge.refuse(&problem.to_string()),
                    }
                }
                // `host` (what the host supports) changes nothing. VectorCraft hands nothing off and
                // sends no save ids, so no `saved` or `handoff-done` answers anything.
                Message::Host { .. } | Message::Saved { .. } | Message::HandoffDone { .. } => {}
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
            let Some(name) = name else {
                self.refuse("vectorcraft:open needs the file's `name`: VectorCraft opens a file by its extension");
                return;
            };
            // Copied before the inbox is locked: the lock is never held across a call into the page.
            let bytes = match data.bytes(MAX_OPEN_BYTES) {
                Ok(bytes) => bytes,
                Err(refused) => {
                    let why = match refused {
                        BytesRefused::NotBytes => Refusal::NotBytes,
                        BytesRefused::TooLarge { size } => Refusal::TooLarge { size },
                        BytesRefused::NoMemory { size } => Refusal::NoMemory { size },
                        // Unreadable, and any reason a later craft-web-host adds.
                        _ => Refusal::Unreadable,
                    };
                    self.refuse(&refused_text(name, why));
                    return;
                }
            };
            self.inbox.lock().unwrap_or_else(|e| e.into_inner()).push((name.to_string(), bytes));
            if let Some(ctx) = &*self.ctx.borrow() {
                ctx.request_repaint();
            }
        }

        /// A message from the host that was refused: logged, and the host told.
        fn refuse(&self, why: &str) {
            log::warn!("vectorcraft-web: {why}");
            self.post_failed(why);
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

        /// Before the app's frame: the font set the host gave since, and the faces fetched since,
        /// are handed to the app, which lays its type out again.
        pub(crate) fn take_fonts(&self, app: &mut VectorcraftApp) {
            for why in self.fonts.take(app) {
                self.refuse(&format!("fonts: {why}"));
            }
        }

        /// After type was laid out: fetches the faces it asked for.
        pub(crate) fn fetch_fonts(&self) {
            self.fonts.fetch_requested(self.wake());
        }

        /// Asks whichever runner draws by then for a frame.
        fn wake(&self) -> impl Fn() + Clone + 'static {
            let ctx = self.ctx.clone();
            move || {
                if let Some(ctx) = &*ctx.borrow() {
                    ctx.request_repaint();
                }
            }
        }

        /// Whether any open document has unsaved changes, as the window's close button asks (the
        /// crate posts only a change).
        pub(crate) fn report_dirty(&self, app: &VectorcraftApp) {
            self.host().post_dirty(vectorcraft_ui_egui::unsaved::any_dirty(app));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_open_names_the_file_and_the_reason() {
        let refused = |why| {
            let text = refused_text("a.svg", why);
            assert!(text.starts_with("vectorcraft:open a.svg: "), "{text}");
            text
        };
        let not_bytes = refused(Refusal::NotBytes);
        assert!(not_bytes.contains("`file`"), "{not_bytes}");
        let unreadable = refused(Refusal::Unreadable);
        assert!(unreadable.contains("couldn't read"), "{unreadable}");
        let too_large = refused(Refusal::TooLarge { size: 987_654_321.0 });
        assert!(too_large.contains("987654321") && too_large.contains(&format!("{} MiB", MAX_OPEN_BYTES >> 20)), "{too_large}");
        let no_memory = refused(Refusal::NoMemory { size: 7_654_321 });
        assert!(no_memory.contains("memory") && no_memory.contains("7654321"), "{no_memory}");
    }

    #[test]
    fn a_file_named_like_a_font_refusal_is_not_reported_as_one() {
        assert!(!refused_text("fonts: x.svg", Refusal::Unreadable).starts_with("fonts:"));
    }
}
