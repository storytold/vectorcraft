//! What the dialogs and panels of this crate use of the app's `dialogs::export_as`.

use crate::VectorcraftApp;

/// An Export As run: what the export remembers once its file is written.
#[derive(Clone, Copy, Debug)]
pub struct Scope {
    /// Whether the export makes a file of each artboard.
    pub use_artboards: bool,
    /// `UiState::svg_options_generation` when the choices were confirmed, kept through every question the export asks:
    /// SVG Options confirmed directly since then stay the default.
    pub svg_generation: u64,
}

impl Scope {
    /// The scope of an export that starts now.
    pub fn new(app: &VectorcraftApp, use_artboards: bool) -> Self {
        Self { use_artboards, svg_generation: *app.svg_options_generation() }
    }
}
