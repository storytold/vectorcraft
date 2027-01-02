//! PDF → Document (hayro-interpret device that builds a VectorCraft node tree).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use craft::pdf::interpret::font::Glyph;
use craft::pdf::interpret::hayro_cmap::BfString;
use craft::pdf::interpret::pattern::{Pattern, TilingPattern};
use craft::pdf::interpret::{
    CacheKey, ClipPath, Context, Device, GlyphDrawMode, Image, ImageData, InterpreterCache, InterpreterSettings, InterpreterWarning, LumaData,
    MaskType, PathDrawMode, SoftMask, StrokeProps, TextShow,
};
use craft::pdf::syntax::page::Page;
use craft_geom::{FillRule, PathData};
use kurbo::{Affine, BezPath, PathEl, Rect, Shape};
use vectorcraft_color::{BlendMode, Color, Paint, Swatch};
use vectorcraft_doc::{
    Appearance, AppearanceItem, Artboard, ColorMode, Dash, Document, FillLayer, ImageBlob, ImageObject, Knockout, LayerColor, LineCap, LineJoin,
    Node, NodeId, NodeKind, OpacityMask, PatternDef, StrokeLayer,
};

use crate::import_color::Colors;
use crate::import_mask::{
    BottomCover, CellBlends, MaskSpec, cell_blend, contains, gray_backdrop, hides_backdrop, holds_blending_cell, is_black_and_white, is_rectangle,
    luminance, mask_spec, white_cover,
};
use crate::import_scan::{FontNames, MAX_NESTING, Ocgs, Scan, TextOverprint, Walked, all_on, reopen_changes_visibility, scan_page, tag_key};
use crate::import_shading::{
    FunctionBudget, FunctionPaint, background_paint, box_clip, clipped, extend_clip, fold_stop_opacity, function_paint, gradient_shape, mesh_shading,
    note_added_stops, outside_band, shading_gradient,
};
use crate::import_text::{Families, LineFacts, Look, Placement, TextLine, TypeStroke, Upright};
use crate::{CropTo, ImportOptions, ImportReport, PdfError, TextAs};

mod actual_text;
mod actual_text_parts;
mod apart;
mod art_size;
mod brackets;
mod builder;
mod cid;
mod cover;
mod device;
mod entry;
mod layer_clips;
mod links;
mod note_kind;
mod overlap;
mod pattern_readings;
mod reshaped;
mod state;
mod stretched;
mod turns;
mod type3_size;

#[cfg(test)]
pub(crate) use apart::TEST_MAX_WORK;
pub(crate) use brackets::{type_pairs, type_unpaired};
#[cfg(test)]
pub(crate) use cid::{CidText, font_chars, identify_glyph, unify_radical};
pub(crate) use cid::{replacement, same_shape};
#[cfg(test)]
pub(crate) use entry::{
    CLIPS_LEFT_OUT, GROUP_BLENDS_APART, GROUP_SHOWS_BELOW, HIDDEN_ART_MOVED, MASK_HIDES_BELOW, MASKS_SHOW_BELOW, SPAN_LETTERS_SHOW_BELOW,
    SPAN_STROKES_OVER_FILLS, SPAN_TEXT_ON_FIRST_LINES, TEST_MAX_OBJECTS, TOO_MANY_OBJECTS, TYPE_STROKES_SHOW_FILLS, VISIBILITY_READS,
    WITHHELD_ART_PRINTS, import_with_reader_options, read,
};
pub use entry::{
    CONFLICTING_GLYPHS_NOTE, INVISIBLE_TEXT_NOTE, MIXED_INKS_NOTE, OFF_ARTBOARD_NOTE, OUTLINED_TEXT_NOTE, OVERLAPPING_GLYPHS_NOTE, PAGE_AGAIN_STEP,
    PAGE_EDGE_TOLERANCE, PAGE_STEP, PAST_PAGE_NOTE, RESHAPED_TEXT_NOTE, STOP_INKS_NOTE, UNMATCHED_GLYPHS_NOTE, UNNAMED_CHARACTERS_NOTE,
    holds_outlines, import, import_opened, import_with_report, is_glyph_line_outlines, is_glyph_outlines, is_inks_note, is_outlines_note, page_step,
    pages_read_again,
};
#[cfg(any(test, feature = "read-count"))]
pub use entry::{form_content_of, function_evaluations_of, imports_of};
pub use links::LinkAreas;
#[cfg(test)]
pub(crate) use links::{LINK_NAME, LINKS_LAYER, LINKS_LEFT_OUT};
pub use note_kind::is_loss;
pub(crate) use state::{OutlinedLines, closed_subpaths, round3};
#[cfg(test)]
pub(crate) use turns::TEST_MAX_COMPARISONS;
pub use turns::is_layer_order_note;
