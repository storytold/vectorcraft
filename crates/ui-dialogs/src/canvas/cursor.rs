//! What the dialogs and panels of this crate use of the app's `canvas::cursor`.

/// How long (seconds) a frame that leaves out a CMYK image, for want of memory for its inks, is
/// shown before the canvas renders it again ([`crate::CanvasCache::no_inks`]).
pub const INKS_RETRY_SECS: f64 = 2.0;
