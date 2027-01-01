//! What the dialogs and panels of this crate use of the app's `caches`.

/// What the artboard thumbnails of a document are kept under ([`crate::export_for_screens::artboards_key`]): its UID and
/// revision, the stroke trimming key, and what pictures show besides the document.
pub type ArtboardsKey = (u64, u64, u64, u64);

/// `CanvasCache::artboard_thumbs`: the thumbnails of the artboards of one document, by [`ArtboardsKey`], each with which
/// making of the picture it is ([`crate::ink_retry::KeptPicture::tries`]).
pub type ArtboardThumbsCache = (ArtboardsKey, Vec<Option<(u64, egui::TextureHandle)>>);
