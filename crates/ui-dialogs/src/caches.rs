//! What the dialogs and panels of this crate use of the app's `caches`.

/// `CanvasCache::artboard_thumbs`: thumbnails keyed by document UID, revision, and stroke trimming key, each with which
/// making of the picture it is ([`crate::ink_retry::KeptPicture::tries`]).
pub type ArtboardThumbsCache = ((u64, u64, u64), Vec<Option<(u64, egui::TextureHandle)>>);
