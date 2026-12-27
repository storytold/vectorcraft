//! What the dialogs and panels of this crate use of the app's `canvas`.

pub mod artboards;
pub mod cursor;
pub mod raster;
pub mod rulers;

pub use crate::canvas::artboards::shows_transparency_grid;
pub use crate::canvas::cursor::INKS_RETRY_SECS;
pub use crate::canvas::raster::color_image_owned;
pub use crate::canvas::rulers::general_lengths;

use crate::doc_windows::Win;

/// The id `Canvas::new("Document")` gets for a body of `win`.
pub fn canvas_id(win: Win) -> egui::Id {
    egui::Id::unique("Document").with(win)
}
