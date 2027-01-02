//! Import warnings that report missing content or a change to the page's appearance.

use super::entry::{
    CLIPS_LEFT_OUT, GLYPHS_PARTED, GROUP_BLENDS_APART, GROUP_SHOWS_BELOW, GROUP_TAKEN_APART, HIDDEN_LAYERS_LEFT_OUT, HIDDEN_LAYERS_UNREAD,
    INVISIBLE_TEXT_NOTE, LAYERS_CLIPPED_TOGETHER, MASK_HIDES_BELOW, MASK_SHARED, MASKS_SHOW_BELOW, OFF_ARTBOARD_NOTE, OVERPRINT_UNREAD,
    OVERPRINT_ZERO_MODE, SHAPE_HIDES_BELOW, SPAN_LETTERS_SHOW_BELOW, SPAN_OUTLINES_OVER_LETTERS, SPAN_STROKES_OVER_FILLS, SPAN_TEXT_ON_FIRST_LINES,
    STROKES_KNOCK_OUT, TOO_MANY_OBJECTS, TYPE_STROKES_SHOW_FILLS,
};
use super::links::LINKS_LEFT_OUT;
use super::turns::is_layer_order_note;
use crate::import_forms::LOST_FORMS_NOTE;
use crate::import_image::{EXTERNAL_DATA, INCOMPLETE_INDEXED};
use crate::import_transfer::TRANSFER_NOTE;
use vectorcraft_doc::coarse_images::NEAREST_SIZE;
use vectorcraft_doc::stroke_geometry::stretched::{MEAN_WEIGHTS, MEAN_WEIGHTS_MEMORY};

/// Warning: an image is missing from the document.
pub(crate) const IMAGE_SKIPPED: &str = "an image could not be decoded and was skipped";

/// Warning: the text of a font is missing from the document.
pub(crate) const FONT_SKIPPED: &str = "a font could not be read; its text was skipped";

/// Warning: ActualText exceeded the import limit.
pub(crate) const ACTUAL_TEXT_LIMIT: &str = "ActualText beyond the import size or nesting limit was left to glyph mappings";

/// Warning: art opened without the soft masks around it.
pub(crate) const DEEP_MASKS: &str = "soft masks nested too deeply were left out (content drawn unmasked)";

/// Warning: text opened without its overprint.
pub(crate) const TEXT_OVERPRINT_UNREAD: &str = "some text is set to overprint in a way that can't be read: it knocks out";

/// Warning: art whose layer couldn't be told opened hidden, as it may be of a layer that is hidden or
/// doesn't print.
pub(crate) const UNSORTED_ART_HIDDEN: &str = "some art couldn't be told apart by layer and went to a hidden, non-printing layer of its page";

/// Warning: art whose layer couldn't be told opened on its page's layer, where it shows as in the file.
pub(crate) const UNSORTED_ART_SHOWN: &str = "some art couldn't be told apart by layer and went to its page's layer";

/// The end of each warning for a shading or pattern that opened as one color.
const ONE_COLOR: [&str; 2] = [" are imported as a flat grey", " are imported as their average colour"];

/// Warnings about missing content or altered appearance.
const LOSSES: &[&str] = &[
    OFF_ARTBOARD_NOTE,
    TOO_MANY_OBJECTS,
    CLIPS_LEFT_OUT,
    LAYERS_CLIPPED_TOGETHER,
    MASK_HIDES_BELOW,
    SHAPE_HIDES_BELOW,
    UNSORTED_ART_HIDDEN,
    MEAN_WEIGHTS,
    MEAN_WEIGHTS_MEMORY,
    SPAN_TEXT_ON_FIRST_LINES,
    INVISIBLE_TEXT_NOTE,
    HIDDEN_LAYERS_LEFT_OUT,
    HIDDEN_LAYERS_UNREAD,
    INCOMPLETE_INDEXED,
    EXTERNAL_DATA,
    IMAGE_SKIPPED,
    FONT_SKIPPED,
    LOST_FORMS_NOTE,
    ACTUAL_TEXT_LIMIT,
    DEEP_MASKS,
    OVERPRINT_UNREAD,
    TEXT_OVERPRINT_UNREAD,
    OVERPRINT_ZERO_MODE,
    TRANSFER_NOTE,
    GLYPHS_PARTED,
    STROKES_KNOCK_OUT,
    SPAN_OUTLINES_OVER_LETTERS,
    SPAN_LETTERS_SHOW_BELOW,
    TYPE_STROKES_SHOW_FILLS,
    SPAN_STROKES_OVER_FILLS,
    GROUP_TAKEN_APART,
    GROUP_BLENDS_APART,
    GROUP_SHOWS_BELOW,
    MASKS_SHOW_BELOW,
    MASK_SHARED,
    LINKS_LEFT_OUT,
    NEAREST_SIZE,
];

/// Does `note` report missing content or an import approximation that changes the page's appearance?
/// Outline conversion, ink and profile conversion, font availability and art that shows as in the file
/// on another layer are informational.
pub fn is_loss(note: &str) -> bool {
    LOSSES.contains(&note) || ONE_COLOR.iter().any(|end| note.ends_with(end)) || is_layer_order_note(note)
}

#[cfg(test)]
mod tests {
    use super::super::entry::{HIDDEN_ART_MOVED, MIXED_INKS_NOTE, OUTLINED_TEXT_NOTE, PAST_PAGE_NOTE, STOP_INKS_NOTE, WITHHELD_ART_PRINTS};
    use super::*;
    use crate::import_image::{UNREAD, UNREAD_TINTS};
    use crate::import_profile::MIXED_CMYK_PROFILES;

    /// Missing content and changes to compositing or paint count as losses.
    #[test]
    fn warnings_distinguish_import_losses_from_other_notes() {
        for note in [
            EXTERNAL_DATA,
            IMAGE_SKIPPED,
            INVISIBLE_TEXT_NOTE,
            FONT_SKIPPED,
            LOST_FORMS_NOTE,
            ACTUAL_TEXT_LIMIT,
            "tiling patterns nested too deeply are imported as a flat grey",
            OVERPRINT_ZERO_MODE,
            TRANSFER_NOTE,
            GLYPHS_PARTED,
            STROKES_KNOCK_OUT,
            SPAN_OUTLINES_OVER_LETTERS,
            SPAN_LETTERS_SHOW_BELOW,
            TYPE_STROKES_SHOW_FILLS,
            SPAN_STROKES_OVER_FILLS,
            GROUP_TAKEN_APART,
            GROUP_BLENDS_APART,
            GROUP_SHOWS_BELOW,
            MASKS_SHOW_BELOW,
            MASK_SHARED,
            MASK_HIDES_BELOW,
            SHAPE_HIDES_BELOW,
            UNSORTED_ART_HIDDEN,
            MEAN_WEIGHTS,
            MEAN_WEIGHTS_MEMORY,
            LINKS_LEFT_OUT,
            NEAREST_SIZE,
        ] {
            assert!(is_loss(note), "{note}");
        }
        let missing = format!("{}: Missing Family", vectorcraft_text::MISSING_FONTS_NOTE);
        for note in [
            OUTLINED_TEXT_NOTE,
            MIXED_INKS_NOTE,
            STOP_INKS_NOTE,
            UNREAD,
            UNREAD_TINTS,
            MIXED_CMYK_PROFILES,
            PAST_PAGE_NOTE,
            HIDDEN_ART_MOVED,
            WITHHELD_ART_PRINTS,
            UNSORTED_ART_SHOWN,
            &missing,
        ] {
            assert!(!is_loss(note), "{note}");
        }
    }
}
