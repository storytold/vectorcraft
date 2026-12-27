//! The font compiler of Create Font: it turns glyph outlines and the font settings of a drawing into font files.
//!
//! - [`design`]: the glyphs of a font, kerning pairs, and the TrueType and OpenType tables
//! - [`opentype`]: the font settings and the OpenType features, axes and color layers they make
//! - [`components`]: composed glyphs and mark anchors
//! - [`gradients`]: the gradients of color layers
//! - [`formats`]: the file formats
//! - [`feature_io`]: feature files
//! - [`kerning`]: kerning between classes of glyphs
//! - [`metadata`]: the names and links in a font
//! - [`spacing`]: automatic margins and kerning suggestions
//! - [`vertical`]: the metrics of vertical lines
//!
//! `vectorcraft-engine` collects the outlines from the artboards of a drawing and has the commands.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod components;
pub mod design;
pub mod feature_io;
pub mod formats;
pub mod gradients;
pub mod kerning;
pub mod metadata;
pub mod opentype;
pub mod spacing;
mod svg_glyphs;
pub mod vertical;

/// The largest TTC or OTC file `document.exportFontCollection` writes.
pub const MAX_FONT_COLLECTION_BYTES: usize = 128 * 1024 * 1024;
