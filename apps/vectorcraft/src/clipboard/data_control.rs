//! The compositor's clipboard through its data-control protocol with every format of a Copy in one
//! offer, and reads of the formats arboard does not read (SVG, PDF). arboard's data-control backend
//! offers one format, the text or else the PNG.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use wl_clipboard_rs::copy::{self, MimeSource, Options, Source};
use wl_clipboard_rs::paste::{self, ClipboardType, Seat};

/// The type that marks an offer as a Copy made by this process; [`mark`] adds the write's own id.
const MARK: &str = "application/x-vectorcraft-copy";
/// The most types of another app's offer that are kept (untrusted data).
const MAX_TYPES: usize = 256;

/// Copies written by this process, for [`mark`].
static WRITES: AtomicU64 = AtomicU64::new(0);

/// The marker type of the next Copy: [`MARK`] with the process id and a count of its writes.
fn mark() -> String {
    format!("{MARK};id={}-{}", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed))
}

/// The offer of `types` (each type's name with its data, best first) followed by `marker`, which
/// holds no data.
fn sources(types: Vec<(&'static str, Arc<[u8]>)>, marker: &str) -> Vec<MimeSource> {
    let mut out: Vec<MimeSource> = types
        .into_iter()
        .map(|(t, data)| MimeSource { source: Source::Bytes(data.to_vec().into()), mime_type: copy::MimeType::Specific(t.into()) })
        .collect();
    out.push(MimeSource { source: Source::Bytes(Box::default()), mime_type: copy::MimeType::Specific(marker.into()) });
    out
}

/// A Copy this process offered, known by its marker type.
pub(super) struct Copied {
    marker: String,
}

impl Copied {
    /// Whether the clipboard still offers this Copy; `None` when the offer can't be read.
    pub(super) fn holds(&self) -> Option<bool> {
        Some(offered()?.contains(&self.marker))
    }
}

/// Gives the clipboard to one offer of `types` (each type's name with its data, best first). A
/// thread of wl-clipboard-rs sends the data to the apps that paste until another app copies.
pub(super) fn copy(types: Vec<(&'static str, Arc<[u8]>)>) -> Result<Copied, String> {
    if types.is_empty() {
        return Err("nothing to offer".into());
    }
    let marker = mark();
    let mut options = Options::new();
    // The text types are in `types`; wl-clipboard-rs would add them for any type it counts as text,
    // SVG markup included.
    options.omit_additional_text_mime_types(true);
    options.copy_multi(sources(types, &marker)).map_err(|e| e.to_string())?;
    Ok(Copied { marker })
}

/// The types the clipboard offers, in the order offered, [`MAX_TYPES`] at most; empty when nothing
/// is copied, `None` when the compositor can't be asked.
pub(super) fn offered() -> Option<Vec<String>> {
    match paste::get_mime_types_ordered(ClipboardType::Regular, Seat::Unspecified) {
        Ok(mut types) => {
            types.truncate(MAX_TYPES);
            Some(types)
        }
        Err(paste::Error::NoSeats | paste::Error::ClipboardEmpty | paste::Error::NoMimeType) => Some(vec![]),
        Err(_) => None,
    }
}

/// The clipboard's data of type `wire`, at most [`MAX_BYTES`](super::MAX_BYTES); `None` when the app
/// that copied sends nothing for [`LOAD_WAIT`](super::loads::LOAD_WAIT), sends more, or has not sent
/// all of it by `end`.
pub(super) fn read(wire: &str, end: Instant) -> Option<Vec<u8>> {
    let (pipe, _) = paste::get_contents(ClipboardType::Regular, Seat::Unspecified, paste::MimeType::Specific(wire)).ok()?;
    super::wayland::read_capped_until(pipe, super::MAX_BYTES, super::loads::LOAD_WAIT, Some(end)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_copy_is_marked_with_its_own_type_after_its_formats() {
        let (first, second) = (mark(), mark());
        assert!(first.starts_with(MARK) && second.starts_with(MARK));
        assert_ne!(first, second);
        let types: Vec<(&'static str, Arc<[u8]>)> = vec![("image/svg+xml", Arc::from(&b"<svg/>"[..])), ("application/pdf", Arc::from(&b"%PDF"[..]))];
        let offer: Vec<(String, Vec<u8>)> = sources(types, &first)
            .into_iter()
            .map(|s| match (s.mime_type, s.source) {
                (copy::MimeType::Specific(t), Source::Bytes(d)) => (t, d.to_vec()),
                _ => panic!("a source that is not specific bytes"),
            })
            .collect();
        assert_eq!(offer, [("image/svg+xml".to_string(), b"<svg/>".to_vec()), ("application/pdf".to_string(), b"%PDF".to_vec()), (first, vec![])]);
    }
}
