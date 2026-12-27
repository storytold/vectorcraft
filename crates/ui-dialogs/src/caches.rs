//! What the dialogs and panels of this crate use of the app's `caches`.

/// [`CanvasCache::artboard_thumbs`]: thumbnails keyed by document UID, revision, and stroke trimming key.
pub type ArtboardThumbsCache = ((u64, u64, u64), Vec<Option<egui::TextureHandle>>);
