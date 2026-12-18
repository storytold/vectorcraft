//! The system clipboard's formats: Copy and Cut publish every flavour the engine makes
//! ([`Session::clipboard_flavours`](vectorcraft_engine::Session::clipboard_flavours): text, SVG,
//! PDF, an EMF where the system clipboard carries one, PNG), and a Paste first turns what another app copied (SVG, PDF, EPS, an EMF, text, a bitmap,
//! or a copied file that is one of them or a DXF, DWG or HP-GL file) into the internal clipboard
//! with the `clipboard.import*` commands. Both go through [`VectorcraftApp::clipboard`]. Where the host can read its clipboard only
//! inside a paste event (the web) Copy publishes SVG text and Paste takes SVG text, and the pictures
//! and files the host reads from a paste itself ([`VectorcraftApp::paste_from_host`]).

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;

// PLAN: crates/ui-egui/Cargo.toml needs craft-platform with its `clipboard` feature (hub-w1).
use craft::platform::clipboard::{Clipboard, ClipboardError, Flavor, RGBA8, Written};
use serde_json::{Value, json};
use vectorcraft_engine::cmd::clipboard::Clipboard as InternalClipboard;
use vectorcraft_engine::cmd::clipboard::{
    AI, BITMAP, DWG, DXF, EMF, EPS, Flavour, HPGL, ImageRead, PASTE_ORDER, PDF, PNG, SVG, TEXT, looks_like_svg, names_a_picture, read_image,
    read_pixels,
};

use crate::VectorcraftApp;
use crate::background::{self, Writer};

/// Notify clipboard bookkeeping when a host publishes an editor copy directly or a label adds
/// its copy at the end of a pass under Home. Consume the notice before applying background writes.
pub fn editor_copy_published(ctx: &egui::Context) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique("clipboard.editor-copy-published"), true));
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

/// What the system clipboard's text was when the formats of a Copy or Cut were about to be written
/// or could not be: a later copy in another app changes it.
type Held = Option<Vec<u8>>;

/// The fingerprints of the formats the latest Copy or Cut wrote to the system clipboard.
type WrittenFormats = Arc<[WrittenFormat]>;

/// One written format: its type, the length of its bytes and a hash of them ([`format_hash`]).
struct WrittenFormat {
    mime: String,
    len: usize,
    hash: u64,
}

/// The [`WrittenFormats`] of a Copy or Cut, with the internal clipboard they were made from.
type WrittenCopy = (WrittenFormats, Box<InternalClipboard>);

/// Whether the internal clipboard is still `source`, the one a Copy or Cut wrote formats from: the
/// source document, node count and first and last node ids are compared first, then the whole clipboard.
fn same_clipboard(source: &InternalClipboard, current: &InternalClipboard) -> bool {
    let signature = |clip: &InternalClipboard| (clip.source_doc, clip.nodes.len(), clip.nodes.first().map(|n| n.id), clip.nodes.last().map(|n| n.id));
    // Engine Copy and Cut can replace the clipboard without publishing, even with the same node IDs.
    signature(source) == signature(current) && source == current
}

/// A hash of a format's bytes, as [`WrittenFormats`] keeps it.
fn format_hash(data: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    data.hash(&mut hasher);
    hasher.finish()
}

/// The vector formats Paste compares with what the app wrote ([`is_written`]).
const FINGERPRINTED: [&str; 4] = [SVG, PDF, EPS, EMF];

/// The [`WrittenFormats`] of `formats`' vector formats.
fn written_formats(formats: &[Flavor]) -> WrittenFormats {
    formats
        .iter()
        .filter(|f| FINGERPRINTED.contains(&&*f.mime))
        .map(|f| WrittenFormat { mime: f.mime.to_string(), len: f.data.len(), hash: format_hash(&f.data) })
        .collect()
}

/// Whether `f` matches a vector format the app wrote, allowing Windows clipboard allocation padding.
fn is_written(written: Option<&WrittenFormats>, f: &Flavor) -> bool {
    written.is_some_and(|written| {
        written.iter().any(|format| {
            format.mime == f.mime.as_ref()
                && f.data.split_at_checked(format.len).is_some_and(|(data, pad)| pad.iter().all(|&b| b == 0) && format_hash(data) == format.hash)
        })
    })
}

/// Reads formats from the same clipboard snapshot on the paste worker.
pub type DeferredClipboardRead = Box<dyn FnMut(&[&str]) -> Result<Option<Flavor>, ClipboardReadError> + Send>;

/// A format read failure or an invalidated clipboard offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardReadError {
    /// A format could not be read.
    Read(ClipboardError),
    /// Another clipboard offer replaced the captured offer.
    OfferChanged,
}

impl ClipboardReadError {
    /// Whether another format attempt must stop.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::OfferChanged | Self::Read(ClipboardError::Busy))
    }

    /// The platform error for callers without a captured-offer interface.
    pub fn into_platform(self) -> ClipboardError {
        match self {
            Self::Read(error) => error,
            Self::OfferChanged => ClipboardError::Other(Self::OfferChanged.to_string()),
        }
    }
}

impl From<ClipboardError> for ClipboardReadError {
    fn from(error: ClipboardError) -> Self {
        Self::Read(error)
    }
}

impl From<String> for ClipboardReadError {
    fn from(message: String) -> Self {
        Self::Read(ClipboardError::Other(message))
    }
}

impl From<&str> for ClipboardReadError {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

impl std::fmt::Display for ClipboardReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read(error) => std::fmt::Display::fmt(error, f),
            Self::OfferChanged => f.write_str(OFFER_CHANGED),
        }
    }
}

/// Takes a snapshot for `mimes`. The sequence of the app's last art copy is supplied when known.
/// Returns `None` if the clipboard holds that copy or has none of the formats.
pub type PrepareClipboardRead = Box<dyn Fn(&[&str], Option<u32>) -> Option<DeferredClipboardRead>>;

#[cfg(any(windows, test))]
type ShortcutOffer = std::sync::Arc<dyn Fn(&[&str], Option<u32>) -> Option<DeferredClipboardRead> + Send + Sync>;

#[cfg(any(windows, test))]
type ShortcutOffers = Vec<(u64, ShortcutOffer)>;

/// Saves a shortcut's clipboard offer under the input time the runtime reports in `Fired::time`.
#[cfg(any(windows, test))]
pub fn remember_shortcut_offer(
    ctx: &egui::Context,
    time: f64,
    offer: impl Fn(&[&str], Option<u32>) -> Option<DeferredClipboardRead> + Send + Sync + 'static,
) {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<ShortcutOffers>(egui::Id::unique("vectorcraft.clipboard.shortcut_offers"))
            .push((time.to_bits(), std::sync::Arc::new(offer)));
    });
}

/// Clears offers after the app has dispatched the runtime's frame output.
#[cfg(any(windows, test))]
pub fn clear_shortcut_offers(ctx: &egui::Context) {
    ctx.data_mut(|data| data.remove::<ShortcutOffers>(egui::Id::unique("vectorcraft.clipboard.shortcut_offers")));
}

/// Returns the captured offer for a paste key.
#[cfg(any(windows, test))]
pub(crate) fn shortcut_offer(ctx: &egui::Context, time: f64) -> Option<PrepareClipboardRead> {
    let offer = ctx.data_mut(|data| {
        let offers = data.get_temp_mut_or_default::<ShortcutOffers>(egui::Id::unique("vectorcraft.clipboard.shortcut_offers"));
        offers.iter().find(|(at, _)| *at == time.to_bits()).map(|(_, offer)| std::sync::Arc::clone(offer))
    })?;
    Some(Box::new(move |mimes, ours| offer(mimes, ours)))
}

/// A Copy or Cut whose formats could not be written ([`VectorcraftApp::unwritten_copy_unchecked`]).
#[cfg(any(windows, test))]
pub(crate) struct UnwrittenCopy<'a> {
    /// The copy's number ([`VectorcraftApp::forget_unwritten_copy`]).
    pub(crate) copied: u64,
    /// The clipboard's text when the write failed.
    pub(crate) held: Option<&'a [u8]>,
    /// The text of the copy's formats, if they have text.
    pub(crate) text: Option<&'a str>,
}

/// Prepares a text-only read from the offer captured for a keyboard paste.
#[cfg(any(windows, test))]
pub(crate) fn shortcut_paste_text(ctx: &egui::Context, arrival: f64) -> Option<Option<DeferredClipboardRead>> {
    shortcut_offer(ctx, arrival).map(|offer| offer(&[TEXT], None))
}

/// Makes a flavor off the UI thread and reports whether the text saved after a failed write changed.
pub(crate) type MakeFlavour = Box<dyn FnOnce() -> (Result<Option<Flavour>, String>, bool) + Send>;

// Portable backends carry this terminal error through the platform's string error.
const OFFER_CHANGED: &str = "the system clipboard changed. Try pasting again.";

/// The message Paste shows when a clipboard read fails.
pub(crate) const UNREADABLE: &str = "what was copied could not be read";

/// [`UNREADABLE`], with the clipboard's own reason in the log.
fn unreadable(why: impl std::fmt::Display) -> String {
    log::debug!("the clipboard's copy can't be read: {why}");
    UNREADABLE.to_string()
}

/// Preserve the busy and changed-offer messages. Other failures report [`UNREADABLE`].
fn read_failed(e: ClipboardError) -> String {
    match e {
        ClipboardError::Busy => e.to_string(),
        ClipboardError::Other(message) if message == OFFER_CHANGED => message,
        e => unreadable(e),
    }
}

/// [`engine_flavour`] for a read of what another app copied: a raw bitmap that can't be made a PNG
/// can't be read ([`UNREADABLE`]); a type the engine has no name for is nothing to paste.
fn pasted_flavour(f: Flavor) -> Result<Option<Flavour>, String> {
    let raw = f.mime == RGBA8;
    match engine_flavour(f) {
        None if raw => Err(unreadable("the copied bitmap is cut short")),
        f => Ok(f),
    }
}

/// The text on `cb`; nothing when it holds none or can't be read.
fn held_text(cb: &mut Clipboard) -> Held {
    cb.read(&[TEXT]).ok().flatten().map(|f| f.data)
}

/// Evidence collected while reading a picture in place of the text beside it.
enum CopyCheck {
    Unchanged,
    Copied,
    Text(Held),
    Unreadable(ClipboardError),
}

impl CopyCheck {
    fn verify(self, text: &[u8]) -> Result<(), String> {
        match self {
            Self::Unchanged => Ok(()),
            Self::Text(now) if now.as_deref() == Some(text) => Ok(()),
            Self::Unreadable(error) => Err(read_failed(error)),
            Self::Copied | Self::Text(_) => Err(ClipboardReadError::OfferChanged.to_string()),
        }
    }
}

/// The platform clipboard's flavour for an engine one.
fn platform_flavor(f: Flavour) -> Flavor {
    Flavor::new(f.mime, f.data)
}

/// The engine's flavour for one the platform clipboard read. A raw bitmap ([`RGBA8`]) is encoded as
/// PNG, which `clipboard.importImage` reads; a bitmap a backend already encoded keeps its own
/// `image/*` type. A type the engine has no name for is dropped.
pub(crate) fn engine_flavour(f: Flavor) -> Option<Flavour> {
    if f.mime == RGBA8 {
        return rgba8_png(&f.data);
    }
    let own = [TEXT, SVG, PDF, EPS, EMF, AI, DXF, DWG, HPGL, PNG].into_iter().find(|m| *m == f.mime);
    let mime = own.or(match f.mime {
        Cow::Borrowed(m) if m.starts_with("image/") => Some(m),
        _ => None,
    })?;
    Some(Flavour { mime, data: f.data })
}

/// [`engine_flavour`] for a paste whose bitmap is read off the UI thread: a raw bitmap ([`RGBA8`])
/// stays raw, and [`read_bitmap`] reads its pixels as they are instead of encoding and decoding them.
fn deferred_flavour(f: Flavor) -> Option<Flavour> {
    if f.mime == RGBA8 {
        return Some(Flavour { mime: RGBA8, data: f.data });
    }
    engine_flavour(f)
}

/// Do the pixels of a raw bitmap ([`RGBA8`]) fill the size its header gives, as [`rgba8_image`]
/// requires? The pixels are not copied.
fn rgba8_fits(data: &[u8]) -> bool {
    let Some(([w0, w1, w2, w3, h0, h1, h2, h3], pixels)) = data.split_first_chunk::<8>() else { return false };
    let (width, height) = (u32::from_le_bytes([*w0, *w1, *w2, *w3]), u32::from_le_bytes([*h0, *h1, *h2, *h3]));
    rgba8_len(width, height).is_some_and(|n| n <= pixels.len())
}

/// The byte count of `width` × `height` RGBA8 pixels; `None` for an empty size or one that
/// overflows.
fn rgba8_len(width: u32, height: u32) -> Option<usize> {
    if width == 0 || height == 0 {
        return None;
    }
    let n = u64::from(width).checked_mul(u64::from(height))?.checked_mul(4)?;
    usize::try_from(n).ok()
}

/// The bitmap of `f`, a flavour that imports as an image ([`imports_as_image`]), read as
/// `clipboard.importImage` reads it, and the type `clipboard.importImage` is given for it. A raw
/// bitmap ([`RGBA8`]) is read from its pixels ([`read_pixels`]); other types are decoded from their
/// bytes ([`read_image`]).
pub(crate) fn read_bitmap(f: Flavour) -> (&'static str, Result<ImageRead, String>) {
    if f.mime != RGBA8 {
        return (f.mime, read_image(&f.data).map_err(|e| e.to_string()));
    }
    let read = rgba8_image(f.data).ok_or_else(|| "the copied bitmap is cut short".to_string());
    (PNG, read.and_then(|img| read_pixels(img).map_err(|e| e.to_string())))
}

/// A raw bitmap (width and height as little-endian `u32`s, then straight RGBA8 pixels) as an
/// image; `None` when the size is empty or the pixels don't fill it. Bytes past the pixels are
/// dropped.
fn rgba8_image(mut data: Vec<u8>) -> Option<image::RgbaImage> {
    let (header, _) = data.split_first_chunk::<8>()?;
    let [w0, w1, w2, w3, h0, h1, h2, h3] = *header;
    let (width, height) = (u32::from_le_bytes([w0, w1, w2, w3]), u32::from_le_bytes([h0, h1, h2, h3]));
    let len = rgba8_len(width, height)?;
    data.drain(..8);
    data.truncate(len);
    image::RgbaImage::from_raw(width, height, data)
}

/// A raw bitmap (width and height as little-endian `u32`s, then straight RGBA8 pixels) as a PNG flavour.
fn rgba8_png(data: &[u8]) -> Option<Flavour> {
    let img = rgba8_image(data.to_vec())?;
    let mut png = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(Flavour { mime: PNG, data: png })
}

/// Text that only names a picture (its address, or its image markup), or is blank (some hosts put
/// it beside a copied picture), is not the paste: the picture beside it is.
fn stands_in_for_a_picture(text: &str) -> bool {
    text.trim().is_empty() || names_a_picture(text)
}

/// Whether `f` is text that stands in for a picture ([`stands_in_for_a_picture`]).
fn is_picture_stand_in(f: &Flavour) -> bool {
    f.mime == TEXT && stands_in_for_a_picture(&String::from_utf8_lossy(&f.data))
}

fn choose_paste_flavour<E>(first: Option<Flavor>, picture: impl FnOnce(&Flavour) -> Result<Option<Flavour>, E>) -> Result<Option<Flavour>, E> {
    let Some(f) = first.and_then(deferred_flavour) else { return Ok(None) };
    if is_picture_stand_in(&f)
        && let Some(p) = picture(&f)?
    {
        return Ok(Some(p));
    }
    Ok(Some(f))
}

fn deferred_picture(picture: Flavor) -> Option<Flavour> {
    deferred_flavour(picture).filter(|p| p.mime != RGBA8 || rgba8_fits(&p.data))
}

/// Checks saved text, reads art or text in paste order, and reads the bitmap if text stands in for it.
/// When a vector format (SVG, PDF, EPS, or EMF) has the same bytes as in `written`, the paste uses
/// the internal clipboard, preserving features such as variable-width strokes and brushes.
fn defer_system_flavour(mut read: DeferredClipboardRead, held: Option<Held>, written: Option<WrittenFormats>) -> MakeFlavour {
    Box::new(move || {
        let mut forget = false;
        let flavour = (|| {
            let mut first_error = None;
            if let Some(held) = &held {
                match read(&[TEXT]) {
                    Ok(now) => {
                        let now = now.map(|f| f.data);
                        if &now == held {
                            return Ok(None);
                        }
                        forget = now.is_some();
                    }
                    Err(error) if error.is_terminal() => return Err(error.to_string()),
                    Err(error) => first_error = Some(error),
                }
            }
            let saved_text = held.as_ref().filter(|_| first_error.is_some());
            let mut check_recovered_text = |f: &Flavor| {
                let Some(saved) = saved_text.filter(|_| f.mime == TEXT) else { return false };
                let matches = saved.as_deref() == Some(f.data.as_slice());
                forget |= !matches;
                matches
            };
            let mut matched_saved_text = false;
            let at_once = non_bitmap_paste_order();
            match read(&at_once) {
                Ok(Some(f)) if check_recovered_text(&f) => matched_saved_text = true,
                Ok(Some(f)) if is_written(written.as_ref(), &f) => return Ok(None),
                Ok(first) => {
                    if let Some(f) = first.and_then(engine_flavour).filter(|f| !is_picture_stand_in(f)) {
                        return Ok(Some(f));
                    }
                }
                Err(error) if error.is_terminal() => return Err(error.to_string()),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
            let mut ours = false;
            let selected = read(&PASTE_ORDER).and_then(|first| {
                if first.as_ref().is_some_and(|f| is_written(written.as_ref(), f)) {
                    ours = true;
                    Ok(None)
                } else if first.as_ref().is_some_and(check_recovered_text) {
                    matched_saved_text = true;
                    read(&[BITMAP]).map(|picture| picture.and_then(deferred_picture))
                } else {
                    choose_paste_flavour(first, |_| match read(&[BITMAP]) {
                        Ok(picture) => Ok(picture.and_then(deferred_picture)),
                        Err(error) if error.is_terminal() => Err(error),
                        Err(_) => Ok(None),
                    })
                }
            });
            match selected {
                Ok(Some(f)) => Ok(Some(f)),
                Err(error) if error.is_terminal() => Err(error.to_string()),
                _ if ours => Ok(None),
                _ if matched_saved_text && !forget => Ok(None),
                result => first_error.map_or_else(|| result.map_err(|error| error.to_string()), |error| Err(error.to_string())),
            }
        })();
        (flavour, forget)
    })
}

fn non_bitmap_paste_order() -> Vec<&'static str> {
    PASTE_ORDER.into_iter().filter(|m| !imports_as_image(m)).collect()
}

#[cfg(test)]
mod deferred_tests {
    use super::{
        BITMAP, ClipboardError, ClipboardReadError, Flavor, Flavour, PASTE_ORDER, PDF, PNG, SVG, TEXT, channel, defer_system_flavour,
        non_bitmap_paste_order,
    };

    fn saved_text_probe(held: Option<&str>, responses: Vec<Result<Option<Flavor>, ClipboardReadError>>) -> (Result<Option<Flavour>, String>, bool) {
        let expected_count = responses.len();
        let mut responses = responses.into_iter().enumerate();
        let (called, calls) = channel();
        let read = Box::new(move |mimes: &[&str]| {
            let (call, response) = responses.next().expect("unexpected clipboard read");
            assert_eq!(mimes, [&[TEXT][..], &non_bitmap_paste_order(), &PASTE_ORDER, &[BITMAP]][call]);
            called.send(()).unwrap();
            response
        });
        let result = defer_system_flavour(read, Some(held.map(|text| text.as_bytes().to_vec())), None)();
        assert_eq!(calls.try_iter().count(), expected_count, "clipboard read count");
        result
    }

    #[test]
    fn saved_text_probe_reports_its_error_when_no_later_format_reads() {
        for later in [[Ok(None), Ok(None)], [Err("SVG read failed".into()), Err("PNG read failed".into())]] {
            let (result, forget) = saved_text_probe(Some("old text"), [Err("TEXT read failed".into())].into_iter().chain(later).collect());
            assert_eq!(result.unwrap_err(), "TEXT read failed");
            assert!(!forget);
        }
    }

    #[test]
    fn saved_text_probe_stops_on_terminal_errors_at_each_stage() {
        for error in [ClipboardReadError::OfferChanged, ClipboardError::Busy.into()] {
            for (earlier, expected_forget) in [
                (vec![], false),
                (vec![Err("TEXT read failed".into())], false),
                (vec![Err("TEXT read failed".into()), Err("SVG read failed".into())], false),
                (vec![Err("TEXT read failed".into()), Ok(None), Ok(Some(Flavor::text("https://example.test/picture.png")))], true),
            ] {
                let (result, forget) = saved_text_probe(Some("old text"), earlier.into_iter().chain([Err(error.clone())]).collect());
                assert_eq!(result.unwrap_err(), error.to_string());
                assert_eq!(forget, expected_forget);
            }
        }
    }

    #[test]
    fn saved_text_probe_matching_the_failed_copy_uses_the_internal_clipboard() {
        let (result, forget) = saved_text_probe(Some("old text"), vec![Ok(Some(Flavor::text("old text")))]);
        assert!(result.unwrap().is_none());
        assert!(!forget);
    }

    #[test]
    fn recovered_saved_text_in_the_non_bitmap_read_uses_the_internal_copy() {
        let held = "old text";
        let (result, forget) = saved_text_probe(Some(held), vec![Err("TEXT read failed".into()), Ok(Some(Flavor::text(held))), Ok(None)]);
        assert!(result.unwrap().is_none());
        assert!(!forget);
    }

    #[test]
    fn recovered_saved_text_in_the_non_bitmap_read_still_allows_a_png() {
        let held = "old text";
        let png = Flavor::new(PNG, crate::tests::sysclip::blue_png());
        let (result, forget) = saved_text_probe(Some(held), vec![Err("TEXT read failed".into()), Ok(Some(Flavor::text(held))), Ok(Some(png))]);
        assert_eq!(result.unwrap().unwrap().mime, PNG);
        assert!(!forget);
    }

    #[test]
    fn recovered_saved_text_in_the_full_read_uses_the_internal_copy() {
        for held in ["old text", "https://example.test/picture.png"] {
            for bitmap in [Ok(None), Err("PNG read failed".into())] {
                let (result, forget) =
                    saved_text_probe(Some(held), vec![Err("TEXT read failed".into()), Ok(None), Ok(Some(Flavor::text(held))), bitmap]);
                assert!(result.unwrap().is_none(), "the saved text must use the internal copy");
                assert!(!forget);
            }
        }
    }

    #[test]
    fn recovered_saved_picture_address_in_the_full_read_still_allows_a_png() {
        let held = "https://example.test/picture.png";
        let png = Flavor::new(PNG, crate::tests::sysclip::blue_png());
        let (result, forget) =
            saved_text_probe(Some(held), vec![Err("TEXT read failed".into()), Ok(None), Ok(Some(Flavor::text(held))), Ok(Some(png))]);
        assert_eq!(result.unwrap().unwrap().mime, PNG);
        assert!(!forget);
    }

    #[test]
    fn a_picture_address_survives_unreadable_bitmap_data_but_not_an_invalid_offer() {
        let address = "https://example.test/picture.png";
        let unreadable = ClipboardError::Undecodable.into();
        for error in [unreadable, ClipboardReadError::OfferChanged, ClipboardError::Busy.into()] {
            let failure = error.clone();
            let read = Box::new(move |mimes: &[&str]| {
                if mimes == PASTE_ORDER {
                    Ok(Some(Flavor::text(address)))
                } else if mimes == [BITMAP] {
                    Err(failure.clone())
                } else {
                    assert_eq!(mimes, non_bitmap_paste_order());
                    Ok(None)
                }
            });
            let (result, forget) = defer_system_flavour(read, None, None)();
            if error.is_terminal() {
                assert_eq!(result.unwrap_err(), error.to_string());
            } else {
                let text = result.unwrap().unwrap();
                assert_eq!((text.mime, text.data.as_slice()), (TEXT, address.as_bytes()));
            }
            assert!(!forget);
        }
    }

    #[test]
    fn recovered_saved_text_preserves_terminal_errors() {
        let held = "https://example.test/picture.png";
        for error in [ClipboardReadError::OfferChanged, ClipboardError::Busy.into()] {
            for earlier in [
                vec![Err("TEXT read failed".into()), Ok(Some(Flavor::text(held)))],
                vec![Err("TEXT read failed".into()), Ok(None), Ok(Some(Flavor::text(held)))],
            ] {
                let (result, forget) = saved_text_probe(Some(held), earlier.into_iter().chain([Err(error.clone())]).collect());
                assert_eq!(result.unwrap_err(), error.to_string());
                assert!(!forget);
            }
        }
    }

    #[test]
    fn recovered_different_text_clears_the_failed_copy_with_or_without_saved_text() {
        let outcomes = [Some("old text"), None].map(|held| {
            let changed = || Ok(Some(Flavor::text("different text")));
            let (non_bitmap, forget_non_bitmap) = saved_text_probe(held, vec![Err("TEXT read failed".into()), changed()]);
            let (full, forget_full) = saved_text_probe(held, vec![Err("TEXT read failed".into()), Ok(None), changed()]);
            for result in [non_bitmap, full] {
                let text = result.unwrap().unwrap();
                assert_eq!(text.mime, TEXT);
                assert_eq!(text.data, b"different text");
            }
            (forget_non_bitmap, forget_full)
        });
        assert_eq!(outcomes, [(true, true); 2], "(non-bitmap, full) with saved text and with no saved text");
    }

    #[test]
    fn recovered_different_text_clears_the_failed_copy_even_when_a_picture_is_chosen() {
        let address = Flavor::text("https://example.test/picture.png");
        let png = Flavor::new(PNG, crate::tests::sysclip::blue_png());
        let (result, forget) = saved_text_probe(Some("old text"), vec![Err("TEXT read failed".into()), Ok(None), Ok(Some(address)), Ok(Some(png))]);
        assert_eq!(result.unwrap().unwrap().mime, PNG);
        assert!(forget);
    }

    #[test]
    fn preflight_failure_allows_a_readable_bitmap() {
        let mut calls = 0;
        let read = Box::new(move |mimes: &[&str]| {
            calls += 1;
            if calls == 1 {
                assert!(!mimes.contains(&BITMAP));
                return Err("SVG read failed".into());
            }
            assert!(mimes.contains(&BITMAP));
            Ok(Some(Flavor { mime: PNG.into(), data: crate::tests::sysclip::blue_png() }))
        });
        let (result, forget) = defer_system_flavour(read, None, None)();
        assert!(!forget);
        assert_eq!(result.unwrap().unwrap().mime, PNG);
    }

    /// Matching written vector formats use the internal clipboard on either read. Changed vector
    /// bytes and text use the system clipboard.
    #[test]
    fn the_apps_own_written_formats_use_the_internal_clipboard() {
        let ours = br##"<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0L0 9" stroke="#000"/></svg>"##.to_vec();
        let mut changed_svg = ours.clone();
        let endpoint = ours.iter().position(|&byte| byte == b'9').unwrap();
        changed_svg[endpoint] = b'8';
        let pdf = b"%PDF-1.7\n%%EOF\n";
        let padded = [pdf.as_slice(), &[0, 0]].concat();
        let mut changed = padded.clone();
        changed.push(1);
        let caption = "a caption";
        let written = super::written_formats(&[Flavor::new(SVG, ours.clone()), Flavor::new(PDF, pdf.to_vec()), Flavor::text(caption)]);
        for (first_read_fails, on_clipboard, mime, expected) in [
            (false, ours.clone(), SVG, None),
            (true, ours.clone(), SVG, None),
            (false, padded, PDF, None),
            (false, changed, PDF, Some(PDF)),
            (false, pdf[..pdf.len() - 1].to_vec(), PDF, Some(PDF)),
            (false, changed_svg, SVG, Some(SVG)),
            (false, b"<svg/>".to_vec(), SVG, Some(SVG)),
            (true, b"<svg/>".to_vec(), SVG, Some(SVG)),
            (false, ours, TEXT, Some(TEXT)),
            (false, caption.as_bytes().to_vec(), TEXT, Some(TEXT)),
        ] {
            let mut calls = 0;
            let read = Box::new(move |_: &[&str]| {
                calls += 1;
                if first_read_fails && calls == 1 {
                    return Err("SVG read failed".into());
                }
                Ok(Some(Flavor::new(mime, on_clipboard.clone())))
            });
            let (result, forget) = defer_system_flavour(read, None, Some(written.clone()))();
            assert!(!forget);
            assert_eq!(result.unwrap().map(|f| f.mime), expected, "first read fails: {first_read_fails}, {mime}");
        }
    }

    #[test]
    fn preflight_failure_is_reported_when_no_format_reads() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        for full_request_fails in [false, true] {
            let calls = Arc::new(AtomicUsize::new(0));
            let attempts = Arc::clone(&calls);
            let read = Box::new(move |_: &[&str]| {
                if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
                    Err("SVG read failed".into())
                } else if full_request_fails {
                    Err("PNG read failed".into())
                } else {
                    Ok(None)
                }
            });
            assert_eq!(defer_system_flavour(read, None, None)().0.unwrap_err(), "SVG read failed");
            assert!(calls.load(Ordering::Relaxed) > 1);
        }
    }

    #[test]
    fn preflight_busy_and_offer_invalidation_stop_format_attempts() {
        for error in [ClipboardReadError::OfferChanged, ClipboardError::Busy.into()] {
            let expected = error.to_string();
            let mut called = false;
            let read = Box::new(move |_: &[&str]| {
                assert!(!called, "terminal errors must not try another format");
                called = true;
                Err(error.clone())
            });
            assert_eq!(defer_system_flavour(read, None, None)().0.unwrap_err(), expected);
        }
    }
}

/// The Copy or Cut whose formats go to the system clipboard ([`VectorcraftApp::publish_clipboard`]).
#[derive(Default)]
pub(crate) struct Publishing {
    /// The number of the latest Copy or Cut, raised by one when a copy through egui drops the
    /// formats not written yet. Only the formats of the Copy or Cut with this number are made and
    /// written.
    latest: Arc<AtomicU64>,
    /// The latest one's formats wait to be written.
    pending: bool,
    /// The clipboard sequence of the last art copy published by the app.
    written_sequence: Option<u32>,
    /// The formats of the last art copy published by the app, with the internal clipboard they were
    /// made from. While the internal clipboard is still that one, a paste read off the UI thread
    /// that finds one of the vector formats on the system clipboard takes the internal clipboard,
    /// also when the clipboard's sequence has moved on since the write.
    written_formats: Option<WrittenCopy>,
    /// The latest one's formats could not be written: what the system clipboard's text was when the
    /// write failed, and the text of those formats, if they have text.
    unwritten: Option<(Held, Option<String>)>,
    /// The status bar's message when the latest one ran, with [`crate::state::UiState::status_sets`]
    /// then. Its formats' notes replace the message only while the status bar still shows it and
    /// nothing has set the status since.
    status: (String, u64),
    /// The status bar's message the latest Copy or Cut with notes left, with
    /// [`crate::state::UiState::status_sets`] then.
    notes_status: Option<(String, u64)>,
    /// A message that no Copy or Cut's notes replace while the status bar shows it (a recording's
    /// limit, which is named once), with [`crate::state::UiState::status_sets`] then.
    kept: Option<(String, u64)>,
}

impl Publishing {
    /// Whether the latest Copy or Cut still has formats waiting to be written to the system clipboard.
    pub(crate) fn is_pending(&self) -> bool {
        self.pending
    }

    /// The number of the latest Copy or Cut: it changes with each Copy or Cut, and with each copy
    /// through egui that drops the formats not written yet.
    pub(crate) fn latest(&self) -> u64 {
        self.latest.load(Ordering::SeqCst)
    }

    /// `ui`'s status bar message is the one the latest Copy or Cut left, which its formats' notes
    /// may replace.
    pub(crate) fn ran_with_status(&mut self, ui: &crate::state::UiState) {
        ui.status.clone_into(&mut self.status.0);
        self.status.1 = ui.status_sets;
    }

    /// Does `ui`'s status bar still show the message the latest Copy or Cut left, with nothing
    /// setting the status since?
    fn shows_status(&self, ui: &crate::state::UiState) -> bool {
        let kept = self.kept.as_ref().is_some_and(|(s, sets)| ui.status == *s && ui.status_sets == *sets);
        !kept && ui.status == self.status.0 && ui.status_sets == self.status.1
    }

    /// `ui`'s status bar message stays while it shows: no Copy or Cut's notes replace it.
    pub(crate) fn keep_status(&mut self, ui: &crate::state::UiState) {
        self.kept = Some((ui.status.clone(), ui.status_sets));
    }

    /// Does `ui`'s status bar show the notes of a Copy's or Cut's formats ([`show_copy_notes`]),
    /// with nothing setting the status since?
    pub(crate) fn shows_notes(&self, ui: &crate::state::UiState) -> bool {
        self.notes_status.as_ref().is_some_and(|(status, sets)| *status == ui.status && *sets == ui.status_sets)
    }

    /// Is the latest Copy or Cut one whose formats could not be written to `cb`, with nothing
    /// copied since ([`VectorcraftApp::holds_unwritten_copy`])? Different text read from `cb` shows
    /// a later copy: the record of the failed write is then dropped, so the clipboard holding the
    /// older text again later does not bring it back. Text that could not be read keeps the record.
    fn holds_unwritten(&mut self, cb: &mut Clipboard) -> bool {
        let Some((held, _)) = &self.unwritten else { return false };
        let now = held_text(cb);
        if now == *held {
            return true;
        }
        if now.is_some() {
            self.unwritten = None;
        }
        false
    }

    /// Drops the formats of the last art copy and the internal clipboard they were made from: a paste
    /// from another app replaced the internal clipboard.
    pub(crate) fn forget_written_formats(&mut self) {
        self.written_formats = None;
    }

    /// Clears a failed write if the paste that read changed text followed the latest copy.
    pub(crate) fn forget_unwritten(&mut self, copied: u64) {
        if self.latest() == copied {
            self.unwritten = None;
        }
    }
}

/// The status bar's line after a Copy (or with `cut`, a Cut) whose formats have `n` notes, the
/// first of them `first`.
pub(crate) fn copied_with_notes(cut: bool, n: usize, first: &str) -> String {
    let (one, other) = if cut {
        ("Cut with {n} note: {first}", "Cut with {n} notes: {first}")
    } else {
        ("Copied with {n} note: {first}", "Copied with {n} notes: {first}")
    };
    crate::i18n::msg_n(n as u64, one, other, &[("first", first)])
}

/// Show a Copy's (or with `cut`, a Cut's) formats' `notes` in the status bar: the first of them
/// and how many there are, with the rest for the message's hover. Without notes, the message an
/// earlier Copy's or Cut's notes left is cleared while nothing has set the status since, and any
/// other message stays.
pub(crate) fn show_copy_notes(app: &mut VectorcraftApp, cut: bool, notes: Vec<String>) {
    let left = app.clipboard_publishing.notes_status.take();
    let Some(first) = notes.first() else {
        crate::io::clear_notes_left(app, left);
        return;
    };
    let status = copied_with_notes(cut, notes.len(), first);
    crate::io::show_with_notes(app, status, notes);
    app.clipboard_publishing.notes_status = Some((app.ui.status.clone(), app.ui.status_sets));
}

/// Does a flavour of type `mime` load with `clipboard.importImage` ([`import_command`])?
pub(crate) fn imports_as_image(mime: &str) -> bool {
    ![TEXT, SVG, PDF, AI, EPS, EMF, DXF, DWG, HPGL].contains(&mime)
}

/// What a read of the system clipboard gave, for a read whose other failures read as nothing. A
/// busy clipboard (another app holds it open) is the paste's error instead: what another app
/// copied may be newer than the internal clipboard.
fn unless_busy<T>(read: Result<Option<T>, ClipboardError>) -> Result<Option<T>, String> {
    match read {
        Err(e @ ClipboardError::Busy) => Err(e.to_string()),
        read => Ok(read.ok().flatten()),
    }
}

/// The command (and its params) that loads `f` into the internal clipboard, centred on `center`.
pub(crate) fn import_command(f: &Flavour, center: Option<[f64; 2]>) -> (&'static str, Value) {
    let b64 = || vectorcraft_format::base64_encode(&f.data);
    match f.mime {
        TEXT => {
            let text = String::from_utf8_lossy(&f.data);
            if looks_like_svg(&text) {
                ("clipboard.importSvg", json!({ "svg": text, "center": center }))
            } else {
                ("clipboard.importText", json!({ "text": text, "center": center }))
            }
        }
        SVG => ("clipboard.importSvg", json!({ "dataBase64": b64(), "center": center })),
        PDF => ("clipboard.importPdf", json!({ "dataBase64": b64(), "center": center })),
        AI => ("clipboard.importPdf", json!({ "dataBase64": b64(), "editingData": true, "center": center })),
        EPS => ("clipboard.importEps", json!({ "dataBase64": b64(), "center": center })),
        EMF => ("clipboard.importEmf", json!({ "dataBase64": b64(), "center": center })),
        DXF => ("clipboard.importCad", json!({ "dataBase64": b64(), "format": "dxf", "center": center })),
        DWG => ("clipboard.importCad", json!({ "dataBase64": b64(), "format": "dwg", "center": center })),
        HPGL => ("clipboard.importCad", json!({ "dataBase64": b64(), "format": "hpgl", "center": center })),
        mime => ("clipboard.importImage", json!({ "dataBase64": b64(), "mime": mime, "center": center })),
    }
}

impl VectorcraftApp {
    /// A Type paste may reuse its saved styled runs only while our copy still owns the clipboard.
    /// Pending formats also belong to that copy; a host that reads its clipboard only inside a paste
    /// event has no way to tell, so its copy is taken as ours.
    pub(crate) fn type_paste_has_our_clipboard(&mut self) -> bool {
        self.clipboard_publishing.pending
            || self.unwritten_clipboard_text().is_some()
            || !self.clipboard.readable_any_time()
            || self.clipboard.holds_ours()
    }

    /// Is the latest Copy or Cut one whose formats could not be written to the system clipboard,
    /// with nothing copied since? Paste then takes the internal clipboard, and a paste into type or
    /// a text field takes that copy's text (nothing when its formats have no text), until another
    /// app copies something. A copy is noticed only when it changes the clipboard's text, so the
    /// copy is kept only when the clipboard held text when the write failed. When it held only a
    /// picture, or nothing that could be read, Paste takes what the clipboard holds.
    fn holds_unwritten_copy(&mut self) -> bool {
        self.clipboard_publishing.holds_unwritten(&mut self.clipboard)
    }

    /// The text of the latest Copy or Cut whose formats could not be written to the system
    /// clipboard, while nothing has been copied since that Copy or Cut
    /// ([`Self::holds_unwritten_copy`]).
    pub(crate) fn unwritten_clipboard_text(&mut self) -> Option<String> {
        self.clipboard_publishing.unwritten.as_ref()?.1.as_ref()?;
        self.unwritten_copy().flatten()
    }

    /// The latest Copy or Cut whose formats could not be written, without reading the clipboard: that copy's number
    /// ([`Self::forget_unwritten_copy`]), the clipboard's text when the write failed and that copy's text. A paste whose
    /// read ran on a worker compares the text it read with the clipboard's, as [`Self::holds_unwritten_copy`] does,
    /// and takes the copy's text when they match.
    #[cfg(any(windows, test))]
    pub(crate) fn unwritten_copy_unchecked(&self) -> Option<UnwrittenCopy<'_>> {
        let (held, text) = self.clipboard_publishing.unwritten.as_ref()?;
        Some(UnwrittenCopy { copied: self.clipboard_publishing.latest(), held: held.as_deref(), text: text.as_deref() })
    }

    /// Drops the failed Copy or Cut numbered `copied` ([`Self::unwritten_copy_unchecked`]) when a worker's read found
    /// other text on the clipboard, unless a later Copy or Cut has replaced it.
    #[cfg(any(windows, test))]
    pub(crate) fn forget_unwritten_copy(&mut self, copied: u64) {
        self.clipboard_publishing.forget_unwritten(copied);
    }

    /// While [`Self::holds_unwritten_copy`]: the text of that copy's formats, `None` inside when
    /// they have no text.
    fn unwritten_copy(&mut self) -> Option<Option<String>> {
        if !self.holds_unwritten_copy() {
            return None;
        }
        self.clipboard_publishing.unwritten.as_ref().map(|(_, text)| text.clone())
    }

    /// After Copy or Cut: offer the copied objects to other apps. The background worker makes the
    /// formats from a copy of the clipboard ([`background::run`]) and they are written when they are
    /// ready. While the worker has a save, an export, a print or a recovery copy to finish, they are
    /// made and written at once instead. A later Copy or Cut, or a copy through egui
    /// ([`Self::drop_formats_after_egui_copy`]), drops the formats not written yet. While the
    /// latest Copy or Cut's formats wait to be written, Paste takes the internal clipboard, and
    /// while a text field or type has the keyboard the app waits for them
    /// ([`Self::write_formats_before_text_input`]). Once they are written, while the status bar
    /// still shows the message the Copy or Cut (`cut`) left ([`Publishing::ran_with_status`]), it
    /// shows the first of the PNG's and PDF's notes and how many there are; hovering the message
    /// lists them ([`crate::io::show_with_notes`]).
    pub(crate) fn publish_clipboard(&mut self, cut: bool) {
        // An SVG that would name a linked image's file outside the read roots of the automation
        // that asked for the Copy is left out (decided now: the formats are made later).
        let svg_refused = self.session.clipboard_svg_refused();
        self.publish_clipboard_with(cut, svg_refused);
    }

    /// [`Self::publish_clipboard`] after a script's Copy or Cut: `svg_refused` is what the run
    /// decided when the Copy or Cut ran, in the read roots the run came in (`copySvgRefused` in its
    /// report), since the run has ended and they are no longer in force.
    pub(crate) fn publish_script_copy(&mut self, svg_refused: bool) {
        self.publish_clipboard_with(false, svg_refused);
    }

    /// [`Self::publish_clipboard`], with the SVG left out when `svg_refused`.
    fn publish_clipboard_with(&mut self, cut: bool, svg_refused: bool) {
        // Ruler guides copied alone stay in VectorCraft, but the Copy still replaces what the
        // system clipboard held: it is emptied, so the next Paste takes the guides rather than
        // what another app copied before, and what another app copies after still wins (#3226).
        if !self.session.clipboard.has_art() {
            self.clear_system_clipboard();
            // Guides have no formats, so this Copy or Cut has no notes.
            show_copy_notes(self, cut, vec![]);
            return;
        }
        if !self.clipboard.readable_any_time() {
            if self.session.prefs.copy_as_svg
                && !svg_refused
                && let Some(svg) = self.session.clipboard.svg()
            {
                // A failed or fenced write leaves the clipboard as it was, and there is no worker to tell.
                let _ = self.clipboard.write_text(&svg);
            }
            return;
        }
        let svg = self.session.prefs.copy_as_svg && !svg_refused;
        let (clip, pdf, emf) = (self.session.clipboard.clone(), self.session.prefs.copy_as_pdf, self.session.clipboard_metafile);
        let latest = self.clipboard_publishing.latest.clone();
        let n = latest.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        self.clipboard_publishing.pending = true;
        self.clipboard_publishing.unwritten = None;
        self.clipboard_publishing.ran_with_status(&self.ui);
        // What the clipboard holds at the Copy or Cut: a copy made elsewhere before the write is newer.
        let before = held_text(&mut self.clipboard);
        // Only a paste read off the UI thread compares what it reads with the written formats.
        let fingerprint = self.services.clipboard_read_later.is_some();
        let (tx, made) = channel();
        let work = move |_: Writer| {
            // These formats are not made when a later Copy or Cut, or a copy through egui, dropped them.
            if latest.load(Ordering::SeqCst) == n {
                let (formats, warnings) = clip.flavours_with_warnings(svg, pdf, emf);
                let formats = formats.into_iter().map(platform_flavor).collect::<Vec<_>>();
                let written = if fingerprint {
                    let fingerprints = written_formats(&formats);
                    (!fingerprints.is_empty()).then(|| (fingerprints, Box::new(clip)))
                } else {
                    None
                };
                // The receiver is gone only when the job was dropped unapplied.
                let _ = tx.send((formats, warnings, written));
            }
            Ok(Value::Null)
        };
        let then = move |app: &mut VectorcraftApp, r: Result<Value, String>| {
            if app.clipboard_publishing.latest.load(Ordering::SeqCst) != n {
                return Ok(Value::Null);
            }
            app.clipboard_publishing.pending = false;
            let written = r
                .and_then(|_| made.try_recv().map_err(|e| e.to_string()))
                .and_then(|(formats, warnings, written)| app.write_formats(&formats, &before, written).map(|w| (w, warnings)));
            match written {
                Err(e) => app.ui.status = format!("Couldn't copy to the system clipboard: {e}"),
                // Input injected by automation never replaces what the user copied: nothing was copied.
                Ok((Written::Fenced, _)) => {}
                // The PNG's, PDF's and EMF's notes (an image that couldn't be decoded, type in the
                // fallback font or as outlines), unless another message has replaced the Copy or Cut's since.
                Ok((Written::Written, warnings)) => {
                    if app.clipboard_publishing.shows_status(&app.ui) {
                        show_copy_notes(app, cut, warnings);
                    }
                }
            }
            Ok(Value::Null)
        };
        // Only the formats of other copies (jobs without a label) may be ahead of these on the worker.
        let free = self.background.jobs.iter().all(|j| j.label.is_empty());
        // No label: the status bar doesn't show the job, and only a failure or a warning changes
        // the status.
        if let Err(e) = background::run(self, free, String::new(), None, work, then) {
            self.ui.status = e;
        }
    }

    /// Writes `formats` to the system clipboard; `before` is the clipboard's text at the Copy or Cut.
    /// When that fails, another app may hold the clipboard open: it keeps what it held (or what the
    /// failed write left). Until something else is copied, Paste takes this copy, and a paste into
    /// text takes its text ([`Self::holds_unwritten_copy`]). `fingerprints` are the formats' fingerprints
    /// with the internal clipboard they were made from, kept once the formats are written.
    fn write_formats(&mut self, formats: &[Flavor], before: &Held, fingerprints: Option<WrittenCopy>) -> Result<Written, String> {
        let cb = &mut self.clipboard;
        let before_write = held_text(cb);
        // Nothing copied elsewhere since the Copy or Cut.
        let current = *before == before_write;
        let e = match cb.write(formats) {
            Ok(written) => {
                if written == Written::Written {
                    self.clipboard_publishing.written_sequence = self.services.clipboard_written_sequence.and_then(|sequence| sequence());
                    self.clipboard_publishing.written_formats = fingerprints;
                }
                return Ok(written);
            }
            Err(e) => e,
        };
        let held = held_text(cb);
        let text = formats.iter().find(|t| t.mime == TEXT).map(|t| String::from_utf8_lossy(&t.data).into_owned());
        // A change during the write is the failed write emptying the clipboard and writing some of
        // the formats, or another app's copy: the clipboard then holds nothing to paste, this copy's
        // text, or no text and one of this copy's formats only after the former.
        let left_by_write = held == before_write
            || match cb.read(&[TEXT]).ok().flatten() {
                Some(now) => text.as_deref().is_some_and(|ours| now.data == ours.as_bytes()),
                None => {
                    !cb.has(&PASTE_ORDER)
                        || formats.iter().any(|ours| cb.read(&[&*ours.mime]).ok().flatten().is_some_and(|now| now.data == ours.data))
                }
            };
        // A clipboard with no text can't show a later copy of a picture, or tell an empty clipboard
        // from one that couldn't be read: unless it held text the write emptied, and it reads.
        let trackable = held.is_some() || (before_write.is_some() && cb.read(&[TEXT]).is_ok());
        self.clipboard_publishing.unwritten = (current && left_by_write && trackable).then_some((held, text));
        Err(e.to_string())
    }

    /// A Copy with nothing for other apps (ruler guides alone): the formats of an earlier Copy or
    /// Cut not written yet are dropped and the system clipboard is emptied. Where the host reads its
    /// clipboard only inside a paste event, empty text goes out when Copy As SVG is on, in place of
    /// the SVG objects would put there.
    fn clear_system_clipboard(&mut self) {
        let publishing = &mut self.clipboard_publishing;
        publishing.latest.fetch_add(1, Ordering::SeqCst);
        publishing.pending = false;
        publishing.unwritten = None;
        if self.clipboard.readable_any_time() {
            match self.clipboard.write(&[]) {
                Ok(Written::Written) => (publishing.written_sequence, publishing.written_formats) = (None, None),
                Ok(_) => {}
                Err(e) => self.ui.status = format!("Couldn't copy to the system clipboard: {e}"),
            }
        } else {
            (publishing.written_sequence, publishing.written_formats) = (None, None);
            if self.session.prefs.copy_as_svg {
                // As for a Copy of art: there is nothing to tell if this fails.
                let _ = self.clipboard.write_text("");
            }
        }
    }

    /// Hand a queued text copy to the system clipboard. Called after `tick`, after the UI phase's
    /// input and at the end of the pass; the later calls are what an input- or menu-driven fallback
    /// Copy needs, and `take` keeps it single-shot. A Copy or Cut that labels left to the next pass
    /// hands its text over as soon as it runs ([`crate::shortcuts::run_left_by_labels`]).
    pub(crate) fn flush_clipboard_out(&mut self) {
        if let Some(text) = self.clipboard_out.take() {
            // Something else is being copied: the formats of an earlier Copy not written yet would replace it.
            self.drop_unwritten_formats();
            // A fenced or failed write loses the text: nothing else carries it.
            if let Ok(Written::Written) = self.clipboard.write_text(&text) {
                // Text copied here is not the art in the internal clipboard: a paste takes it as another app's copy.
                self.clipboard.forget_ours();
                self.clipboard_publishing.written_sequence = None;
                self.clipboard_publishing.written_formats = None;
            }
        }
        // Without a host clipboard, what was copied goes out through egui.
        if let Some(text) = self.fallback_copy.lock().ok().and_then(|mut slot| slot.take())
            && let Some(ctx) = &self.ui_ctx
        {
            ctx.copy_text(text);
        }
    }

    /// End of a frame: when something copied text or a picture through egui this frame (a text
    /// field, the Type tool), the formats of an earlier Copy or Cut that are not written yet are
    /// dropped, and the system clipboard keeps that copy.
    pub(crate) fn drop_formats_after_egui_copy(&mut self, ctx: &egui::Context) {
        let copied = ctx.output(|o| o.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(_) | egui::OutputCommand::CopyImage(_))));
        self.drop_formats_after_direct_editor_copy(ctx);
        if copied {
            self.drop_unwritten_formats();
        }
    }

    /// Consume clipboard publications reported by the host or an end-of-pass label before
    /// background results or a subsequent paste can use an earlier copy.
    pub(crate) fn drop_formats_after_direct_editor_copy(&mut self, ctx: &egui::Context) {
        if ctx.data_mut(|data| data.remove_temp::<bool>(egui::Id::unique("clipboard.editor-copy-published"))).unwrap_or(false) {
            self.drop_unwritten_formats();
        }
    }

    /// Drop the formats of an earlier Copy or Cut that are not written yet: something else is
    /// being copied (text through egui, the text selected in a label).
    pub(crate) fn drop_unwritten_formats(&mut self) {
        let publishing = &mut self.clipboard_publishing;
        publishing.unwritten = None;
        if publishing.pending {
            publishing.latest.fetch_add(1, Ordering::SeqCst);
            publishing.pending = false;
        }
    }

    /// Start of a frame, before the background results that arrived are applied: while a text
    /// field or type has the keyboard (egui's or the Type tool's), the formats a Copy or Cut is making
    /// are written first ([`Self::written_clipboard_text`]). A paste whose text the host read before
    /// that pastes their text instead, or nothing when they have none. A paste the host found no
    /// text for pastes their text, while the system clipboard still holds them. On the canvas the app does not wait
    /// for them: Paste takes the internal clipboard ([`Self::adopt_system_clipboard`]).
    pub(crate) fn write_formats_before_text_input(&mut self, ctx: &egui::Context) {
        self.drop_formats_after_direct_editor_copy(ctx);
        if !self.pastes_into_text(ctx) {
            return;
        }
        // A paste with no text: the clipboard held none when the chord came.
        let textless = craft::ui::runtime::keys::textless_paste(ctx);
        // Formats that waited when this host iteration began still own a paste event read while
        // they were pending, even if the worker wrote them during this iteration's tick.
        let waited = ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("clipboard.pending-at-tick"))).unwrap_or(false);
        ctx.data_mut(|d| d.remove::<bool>(egui::Id::unique("clipboard.pending-at-tick")));
        if !(self.clipboard_publishing.pending || waited) {
            // A copy whose formats could not be written: a paste takes its text, or nothing when
            // they have none, not the text the clipboard kept ([`Self::unwritten_copy`]).
            let pasting = textless || ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))));
            if pasting && let Some(text) = self.unwritten_copy() {
                ctx.input_mut(|i| {
                    i.events.retain_mut(|e| match (e, &text) {
                        (egui::Event::Paste(t), Some(text)) => {
                            t.clone_from(text);
                            true
                        }
                        (egui::Event::Paste(_), None) => false,
                        _ => true,
                    });
                    if textless && let Some(text) = text {
                        i.events.insert(0, egui::Event::Paste(text));
                    }
                });
                return;
            }
            // The formats the clipboard still holds were written after the chord's key went down.
            if textless
                && self.clipboard.holds_ours()
                && let Some(text) = self.system_clipboard_text()
            {
                ctx.input_mut(|i| i.events.insert(0, egui::Event::Paste(text)));
            }
            return;
        }
        let text = self.written_clipboard_text();
        ctx.input_mut(|i| {
            i.events.retain_mut(|e| match (e, &text) {
                (egui::Event::Paste(t), Some(text)) => {
                    t.clone_from(text);
                    true
                }
                (egui::Event::Paste(_), None) => false,
                _ => true,
            });
            if textless && let Some(text) = text {
                i.events.insert(0, egui::Event::Paste(text));
            }
        });
    }

    /// Whether a paste goes into text: a text field or the Type tool has the keyboard. Keyboard focus on the canvas or on
    /// a label's selected text (which takes Copy but no paste) is not text input.
    fn pastes_into_text(&self, ctx: &egui::Context) -> bool {
        self.session.tool_wants_text()
            || (ctx.egui_wants_keyboard_input()
                && craft::ui::runtime::focus::focused_rec(ctx).is_none_or(|rec| rec.stop.keys.edits.contains(craft::behavior::EditCommand::Paste)))
    }

    /// Whether a drawing tool's open value box had the keyboard after the window's last pass, for a host that reads a
    /// paste between passes ([`Self::paste_from_host`]).
    pub fn value_box_has_keys(ctx: &egui::Context) -> bool {
        crate::canvas::value_box::had_keys(ctx)
    }

    /// Paste `f`, which the host read from the system clipboard itself (a web page's paste carries
    /// pictures and files, egui's Paste event text only), as the paste chord `held` pastes:
    /// unless a field or the Type tool has the keyboard, as with the paste keys. While the Home screen covers the
    /// document, nothing is pasted, as with the paste keys ([`crate::menus::hidden_by_home`]). When a drawing tool's open
    /// value box had the keyboard as the paste came (`value_box`, from [`Self::value_box_has_keys`] then) or has it now,
    /// Paste and Paste Without Formatting take no art, as with their keys, even if the box closed while the host read the
    /// paste; Paste in Place still pastes.
    pub fn paste_from_host(&mut self, ctx: &egui::Context, f: Flavour, held: egui::Modifiers, value_box: bool) {
        if self.pastes_into_text(ctx) {
            return;
        }
        // The paste command the V chord held belongs to (Paste in Place for Cmd+Shift+V by default), else Paste.
        let command = crate::keymap::chord_of_press(egui::Key::V, held, crate::keymap::platform())
            .and_then(|chord| craft::ui::runtime::commands::holder(ctx, &chord))
            .map(|c| c.id)
            .filter(|id| id.starts_with("edit.paste"))
            .unwrap_or_else(|| "edit.paste".to_string());
        if crate::menus::hidden_by_home(self, &command) {
            return;
        }
        // The box may also have taken the keys since the paste came, from input before it.
        if crate::canvas::value_box::takes_paste(&command) && (value_box || crate::canvas::value_box::has_keys(self, ctx)) {
            self.status(crate::canvas::value_box::NO_TEXT);
            return;
        }
        self.clipboard_in = Some(f);
        crate::menus::invoke(self, &command, json!({}));
    }

    /// Before a paste: what another app put on the system clipboard replaces the internal
    /// clipboard (centred in the view). What we published ourselves keeps the lossless internal
    /// copy, and so does what we are still making the formats of. An error means nothing should be
    /// pasted.
    pub(crate) fn adopt_system_clipboard(&mut self) -> Result<(), String> {
        self.adopt_system_clipboard_or_defer(false).map(drop)
    }

    /// [`Self::adopt_system_clipboard`]. With `defer`, a Windows clipboard read runs on the paste
    /// worker. Other hosts can read art and text here and leave bitmap decoding to the worker
    /// ([`Clipboard::try_read_later`]). If a system read fails, Paste reports the error and inserts nothing.
    pub(crate) fn adopt_system_clipboard_or_defer(&mut self, defer: bool) -> Result<Option<MakeFlavour>, String> {
        let pasted = self.clipboard_in.take();
        let center = self.view().map(|v| [v.center.x, v.center.y]);
        let (cmd, params) = match pasted {
            Some(f) if defer && imports_as_image(f.mime) => return Ok(Some(Box::new(move || (Ok(Some(f)), false)))),
            // A picture or file the host read from the paste.
            Some(f) if f.mime != TEXT => import_command(&f, center),
            _ if self.clipboard.readable_any_time() => {
                // After a Copy or Cut whose formats could not be written, with nothing copied
                // since, what the clipboard still holds is older than the internal clipboard.
                let publishing = &mut self.clipboard_publishing;
                if publishing.pending {
                    return Ok(None);
                }
                if defer && let Some(prepare) = &self.services.clipboard_read_later {
                    let Some(read) = prepare(&PASTE_ORDER, publishing.written_sequence) else { return Ok(None) };
                    let held = publishing.unwritten.as_ref().map(|(held, _)| held.clone());
                    if publishing.written_formats.as_ref().is_some_and(|(_, source)| !same_clipboard(source, &self.session.clipboard)) {
                        publishing.forget_written_formats();
                    }
                    let written = publishing.written_formats.as_ref().map(|(formats, _)| formats.clone());
                    return Ok(Some(defer_system_flavour(read, held, written)));
                }
                if publishing.holds_unwritten(&mut self.clipboard) || self.clipboard.holds_ours() {
                    return Ok(None);
                }
                // Art and text load at once, so a paste that waits behind another takes them as it was given; only a
                // picture is read off the UI thread.
                let read = if defer {
                    let at_once = non_bitmap_paste_order();
                    let now = unless_busy(self.clipboard.read(&at_once)).map_err(|e| format!("Couldn't paste from the clipboard: {e}"))?;
                    now.and_then(engine_flavour).filter(|f| !is_picture_stand_in(f))
                } else {
                    self.read_system_flavour().map_err(|e| format!("Couldn't paste from the clipboard: {e}"))?
                };
                let Some(f) = read else {
                    return if defer {
                        self.read_system_flavour_later().map_err(|e| format!("Couldn't paste from the clipboard: {e}"))
                    } else {
                        Ok(None)
                    };
                };
                import_command(&f, center)
            }
            // The host's text only: SVG markup is art, other text is left alone.
            pasted => {
                let text = match pasted {
                    Some(f) => Some(String::from_utf8_lossy(&f.data).into_owned()),
                    None => self.system_clipboard_text(),
                };
                let Some(text) = text.filter(|t| looks_like_svg(t)) else { return Ok(None) };
                // Our own copy comes back as the lossless internal clipboard.
                if self.clipboard.holds_ours() {
                    return Ok(None);
                }
                ("clipboard.importSvg", json!({ "svg": text, "center": center }))
            }
        };
        self.session.execute(cmd, &params).map_err(|e| format!("Couldn't paste from the clipboard: {e}"))?;
        self.clipboard_publishing.forget_written_formats();
        Ok(None)
    }

    /// Reads the first paste format, using a picture in place of text that only names it.
    fn read_system_flavour(&mut self) -> Result<Option<Flavour>, String> {
        let before = self.clipboard_change_count();
        let Some(f) = self.clipboard.read(&PASTE_ORDER).map_err(read_failed)? else { return Ok(None) };
        let Some(f) = pasted_flavour(f)? else { return Ok(None) };
        if !is_picture_stand_in(&f) {
            return Ok(Some(f));
        }
        let asking = self.clipboard_change_count();
        let Some(picture) = unless_busy(self.clipboard.read(&[BITMAP]))?.and_then(engine_flavour) else { return Ok(Some(f)) };
        self.copy_check(before, asking).verify(&f.data)?;
        Ok(Some(picture))
    }

    fn clipboard_change_count(&self) -> Option<u64> {
        self.services.clipboard_changes.as_ref().and_then(|count| count())
    }

    /// A counter advance before the picture request is another copy. An advance during the
    /// request may be delayed rendering, so check the text in that case or without a counter.
    fn copy_check(&mut self, before: Option<u64>, asking: Option<u64>) -> CopyCheck {
        let after = self.clipboard_change_count();
        if let (Some(before), Some(asking)) = (before, asking) {
            if before != asking {
                return CopyCheck::Copied;
            }
            if Some(asking) == after {
                return CopyCheck::Unchanged;
            }
        }
        match self.clipboard.read(&[TEXT]) {
            Ok(text) => CopyCheck::Text(text.map(|f| f.data)),
            Err(_) if matches!((asking, after), (Some(asking), Some(after)) if asking != after) => CopyCheck::Copied,
            Err(error) => CopyCheck::Unreadable(error),
        }
    }

    /// Prepares a paste on the UI thread and waits for its remaining reads on the paste worker.
    fn read_system_flavour_later(&mut self) -> Result<Option<MakeFlavour>, String> {
        let before = self.clipboard_change_count();
        let Some(first) = self.clipboard.try_read_later(&PASTE_ORDER).map_err(read_failed)? else { return Ok(None) };

        // A busy text read may still finish with text that names a picture.
        let text = self.clipboard.read(&[TEXT]);
        let asked = match &text {
            Ok(Some(f)) => stands_in_for_a_picture(&String::from_utf8_lossy(&f.data)),
            Err(ClipboardError::Busy) => true,
            _ => false,
        };
        let asking = self.clipboard_change_count();
        let picture = if asked { self.clipboard.try_read_later_with_text(&[BITMAP]) } else { Ok(None) };
        // Hosts with a counter capture the bitmap bytes during the request. Other hosts can
        // return both the bitmap and the text observed after its transfer from the worker.
        // Only a bitmap request that returned work reads the check.
        let returned = matches!(picture, Ok(Some(_)));
        let eager = self.services.clipboard_changes.is_some() || !returned;
        let check = if asked && eager && returned {
            self.copy_check(before, asking)
        } else {
            match text {
                Ok(text) => CopyCheck::Text(text.map(|f| f.data)),
                Err(_) if !eager => CopyCheck::Unchanged,
                Err(error) => CopyCheck::Unreadable(error),
            }
        };
        Ok(Some(Box::new(move || {
            let result = first().map_err(read_failed).and_then(|first| {
                if first.is_none() && matches!(picture, Err(ClipboardError::Busy)) {
                    return Err(ClipboardError::Busy.to_string());
                }
                choose_paste_flavour(first, |text| {
                    let Some(read) = unless_busy(picture)? else { return Ok(None) };
                    let picture = match read() {
                        Err(ClipboardError::Other(message)) if message == OFFER_CHANGED => return Err(message),
                        result => unless_busy(result)?,
                    };
                    let Some(picture) = picture else { return Ok(None) };
                    let Some(flavour) = deferred_picture(picture.flavor) else { return Ok(None) };
                    check.verify(&text.data)?;
                    if let Some(now) = picture.text {
                        CopyCheck::Text(Some(now)).verify(&text.data)?;
                    } else if !eager {
                        return Err(unreadable("the bitmap read did not verify its accompanying text"));
                    }
                    Ok(Some(flavour))
                })
            });
            (result, false)
        })))
    }

    /// Before a paste whose flavour was made off the UI thread ([`crate::placing::adopt_for_paste`]):
    /// `f` replaces the internal clipboard, centered on `center`, as
    /// [`Self::adopt_system_clipboard`] loads it. An error means nothing should be pasted.
    pub(crate) fn adopt_flavour(&mut self, f: &Flavour, center: Option<[f64; 2]>) -> Result<(), String> {
        let (cmd, params) = import_command(f, center);
        self.session.execute(cmd, &params).map(drop).map_err(|e| format!("Couldn't paste from the clipboard: {e}"))
    }

    /// [`Self::adopt_flavour`] for a bitmap of type `mime` decoded off the UI thread: the image `read`
    /// replaces the internal clipboard, centered on `center`.
    pub(crate) fn adopt_image_read(&mut self, mime: &str, center: Option<[f64; 2]>, read: Result<ImageRead, String>) -> Result<(), String> {
        let params = json!({ "mime": mime, "center": center });
        read.and_then(|read| self.session.import_image_read(read, &params).map(drop).map_err(|e| e.to_string()))
            .map_err(|e| format!("Couldn't paste from the clipboard: {e}"))
    }

    /// The text on the system clipboard once the formats a Copy or Cut is making are written, for a
    /// paste into a text field or type. When they could not be written, their text, or `None` when
    /// they have none ([`Self::unwritten_copy`]).
    pub(crate) fn written_clipboard_text(&mut self) -> Option<String> {
        // Only other copies' formats are ahead of them on the worker ([`Self::publish_clipboard`]).
        background::wait_until(self, |app| !app.clipboard_publishing.pending);
        self.unwritten_copy().unwrap_or_else(|| self.system_clipboard_text())
    }

    /// The text a paste from the Edit menu gives a focused text field ([`Self::written_clipboard_text`]):
    /// empty when the formats of a Copy or Cut could not be written and have no text, so the field
    /// takes nothing and the art is not pasted onto the canvas. `None` when the system clipboard
    /// holds no text.
    pub(crate) fn field_paste_text(&mut self) -> Option<String> {
        background::wait_until(self, |app| !app.clipboard_publishing.pending);
        match self.unwritten_copy() {
            Some(text) => Some(text.unwrap_or_default()),
            None => self.system_clipboard_text(),
        }
    }

    /// The text a paste event gives a drawing tool's open value box, as [`Self::write_formats_before_text_input`] gives
    /// a text field: while a Copy or Cut is writing its formats, or was when this frame's tick began, the clipboard's
    /// text once they are written. After a Copy or Cut whose formats could not be written, when `delivered`, the text
    /// the event brought, is the text the clipboard held when the write failed, that copy's text, empty when it has
    /// none; other text drops that copy, as [`Self::holds_unwritten_copy`] does. Otherwise `delivered`.
    pub(crate) fn event_paste_text(&mut self, ctx: &egui::Context, delivered: Option<String>) -> Option<String> {
        let waited = ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("clipboard.pending-at-tick"))).unwrap_or(false);
        if self.clipboard_publishing.pending || waited {
            return self.field_paste_text();
        }
        let publishing = &mut self.clipboard_publishing;
        let Some((held, text)) = &publishing.unwritten else { return delivered };
        if delivered.as_deref().map(str::as_bytes) == held.as_deref() {
            return Some(text.clone().unwrap_or_default());
        }
        // Only other text shows another app's copy.
        if delivered.is_some() {
            publishing.unwritten = None;
        }
        delivered
    }

    /// The text on the system clipboard, if any.
    pub(crate) fn system_clipboard_text(&mut self) -> Option<String> {
        self.clipboard.read(&[TEXT]).ok().flatten().map(|f| String::from_utf8_lossy(&f.data).into_owned())
    }

    /// Does the system clipboard hold something Paste can take (with nothing copied in the app)?
    /// Where the host reads its clipboard only inside a paste event, only SVG text is something to take.
    pub(crate) fn system_clipboard_pasteable(&mut self) -> bool {
        if self.clipboard.readable_any_time() {
            self.clipboard.has(&PASTE_ORDER)
        } else {
            self.system_clipboard_text().is_some_and(|t| looks_like_svg(&t))
        }
    }
}
