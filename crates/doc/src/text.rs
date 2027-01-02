//! Text objects (model only; layout and glyph outlines live in `vectorcraft-text`).

use craft_geom::{Affine, PathData, Point, Rect, Vec2};
use serde::{Deserialize, Serialize};
use vectorcraft_color::{Color, Paint};

use crate::appearance::{Appearance, AppearanceItem, Dash, FillLayer, LineCap, LineJoin, StrokeAlign, StrokeLayer};

mod area;
mod attr_ranges;
mod char_style;
mod composite;
mod file_fonts;
mod fragment;
mod kinsoku_set;
mod mojikumi_set;
mod object;
mod para_style;
mod runs;
mod source_lines;
mod source_spacing;
mod style_layers;
mod tabs_lists;
mod wrap;

pub use area::{AreaFit, AreaOptions, LineShift, PathAlign, PathEffect, TextFlow, TextWrap, VerticalAlign, WrapShape};
pub use attr_ranges::{
    AttrRangeError, CHAR_MITER_LIMIT, CHAR_ROTATION, CHAR_SCALE, CHAR_SPACING, FONT_SIZE, LEADING, MAX_BASELINE_SHIFT, MAX_PARA_DISTANCE,
};
use char_style::yes;
pub use char_style::{
    CharAlign, CharPosition, CharStyle, Digits, FontHeightReference, GlyphChoice, GlyphForm, MAX_AKI, MAX_DIACRITIC_POSITION, MAX_TSUME,
    MAX_WARICHU_GAP, NewTypeDefaults, ScriptMetrics, WARICHU_BREAK_CHARS, WARICHU_LINES, WARICHU_SCALE, WarichuAlign,
};
pub use composite::{
    COMPOSITE_BASELINE, COMPOSITE_FONTS_MAX, COMPOSITE_NAME_MAX, COMPOSITE_SCALE, COMPOSITE_SIZE, CUSTOM_CHARS_MAX, CUSTOM_SETS_MAX, CharClass,
    CompositeClass, CompositeClasses, CompositeFont, CompositePart, CompositeParts, CustomCharSet,
};
pub use file_fonts::{FILE_FONT_MIME, FileFont, FileFontFace, FileFonts, MAX_FILE_FONTS, text_hash};
pub use fragment::{TypeFragment, round_drawn_length};
pub(crate) use kinsoku_set::read_sets as read_kinsoku_sets;
pub use kinsoku_set::{KINSOKU_BUILT_IN, KINSOKU_CATEGORY_MAX, KINSOKU_NAME_MAX, KINSOKU_SEQUENCE, KINSOKU_SETS_MAX, KinsokuSet};
pub use mojikumi_set::{MojikumiClass, MojikumiSet, MojikumiSpacing};
pub(crate) use object::is_similarity;
pub use para_style::{
    Burasagari, Composer, FirstBaseline, HyphenationOptions, JustificationOptions, Justify, Kashida, Kinsoku, KinsokuShoriType, LeadingModel,
    Mojikumi, ParaDirection, ParaStyle, SingleWordJustify,
};
pub use runs::PATH_LEAD_MAX;
pub(crate) use runs::reverse_from_end;
pub use runs::{
    INLINE_CHAR, INLINE_MAX_SCALE, InlineArt, RubyAlign, RubyPosition, RubySpan, ShownText, TextKind, TextRun, TextStyleDef, TypeAntiAlias,
};
pub use source_lines::SourceLines;
pub use source_spacing::{OpticalSpacing, SourceSpacing};
pub use style_layers::{NORMAL_CHAR, NORMAL_PARA, TypeChanges, TypeStyles, UNSTYLED, font_change, keep_file_font, same_attr, same_attrs};
pub use tabs_lists::{
    Bullet, DEFAULT_TAB_INTERVAL, LIST_HANGING_INDENT, LIST_LEVEL_INDENT, LIST_LEVELS, ListAlign, ListCounts, MAX_LIST_START, NumberStyle, ParaList,
    TabAlign, TabStop,
};
pub(crate) use wrap::outline_units_together;
pub use wrap::{
    MAX_TAKEN_WRAP, MAX_WRAP_WORK, changed_wrap_copy_units, clipping_wrap_members, has_area_type_below, overlap_masks_in, resolve_symbol_wrap,
    resolve_symbol_wrap_with_context, resolve_wrap, resolve_wrap_bounded, same_wrap_inputs, symbol_wrap_copy_units, symbol_wrap_sources,
    wrap_copy_units, wrap_ids_with_any_area_type_below, wrap_ids_with_area_type_below, wrap_members, wrap_outline, wrap_outline_units,
    wrap_source_objects, wrap_sources, wrap_work, wrapped_area_type,
};

/// Whether the first and the last paragraph of a frame of threaded text are in polytonic Greek
/// ([`TextObject::polytonic_ends`]): such a paragraph hyphenates its Greek words by the polytonic
/// patterns, in every frame it runs through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolytonicEnds {
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub first: bool,
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub last: bool,
}

/// A text object. `runs` split into paragraphs at `\n`.
///
/// Paragraph attributes: `para` is paragraph 0's (and, while `paras` is empty, every
/// paragraph's). Invariant (kept by [`TextObject::normalize_paras`]): `paras` is either empty —
/// every paragraph uses `para` — or holds one style per paragraph with `paras[0] == para` and at
/// least two different styles. Readers that only know `para` see the first paragraph's style.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextObject {
    /// Top-to-bottom, right-to-left writing. Defaults to horizontal for old documents.
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub vertical: bool,
    pub kind: TextKind,
    /// Maps text space (origin = first baseline start for point type) to the document.
    pub xf: Affine,
    pub runs: Vec<TextRun>,
    /// Ruby (furigana / phonetic guide) over byte ranges of the plain text; empty = none. Kept on
    /// the object, so the runs (and their styles) stay the text itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ruby: Vec<RubySpan>,
    #[serde(default = "ParaStyle::omitted")]
    pub para: ParaStyle,
    /// Per-paragraph attributes (see the type's docs); empty = every paragraph uses `para`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paras: Vec<ParaStyle>,
    /// Threaded text: the first paragraph continues from the frame before this one in its thread,
    /// so its first line here has no first-line indent and no list marker. The engine sets it for
    /// every frame of a thread when the story flows through them and when a file opens, and clears
    /// it on a frame that leaves its thread and on a copy. A copy in the art of a symbol, a pattern or
    /// an opacity mask keeps it, so the file saves it when it is on.
    #[serde(default, rename = "firstParaContinues", skip_serializing_if = "crate::skip::is_default")]
    pub first_para_continues: bool,
    /// Threaded text whose first paragraph continues ([`TextObject::first_para_continues`]): the
    /// last character of that paragraph in the frames before that a repeat mark could stand for
    /// (Kurikaeshi Moji Shori), or None. The engine sets it with `first_para_continues`; layout
    /// reads it only while `first_para_continues` is on. Saved like that one.
    #[serde(default, rename = "firstParaLead", skip_serializing_if = "Option::is_none")]
    pub first_para_lead: Option<char>,
    /// Threaded text: which of this frame's first and last paragraphs are in polytonic Greek,
    /// counting the parts of them that other frames hold. The engine sets it for every frame of a
    /// thread when the story flows through them and when a file opens. The engine clears it on
    /// document frames outside a thread, including copies. A copy in a symbol's art keeps it, so
    /// the file saves it when either paragraph is marked.
    #[serde(default, rename = "polytonicEnds", skip_serializing_if = "crate::skip::is_default")]
    pub polytonic_ends: PolytonicEnds,
    /// Area Type Options (area type only).
    #[serde(default, skip_serializing_if = "crate::skip::is_default")]
    pub area: AreaOptions,
    /// Type on a Path effect (type on a path only).
    #[serde(default, rename = "pathEffect", skip_serializing_if = "crate::skip::is_default")]
    pub path_effect: PathEffect,
    /// Type on a Path Options › Align to Path (type on a path only).
    #[serde(default, rename = "pathAlign", skip_serializing_if = "crate::skip::is_default")]
    pub path_align: PathAlign,
    /// Type on a Path Options › Spacing in points (type on a path only): glyphs are spaced as if
    /// set this far above the path, which closes them up round the outside of a curve and opens
    /// them up round the inside.
    #[serde(default, rename = "pathSpacing", skip_serializing_if = "crate::skip::is_default")]
    pub path_spacing: f64,
    /// Type › Dynamic Text. On type on a path, the layout scales the text by one factor so it
    /// fills the span between its start and end brackets, and fits it again after each edit; the
    /// stored sizes keep their proportions, and the layout's `fit_scale` is the factor drawn. On
    /// area type it is Block: after each edit the engine sets each line as typed to the frame's
    /// width by its font size and writes the sizes into the characters, with the gaps of
    /// [`AreaOptions::word_gap`] and [`AreaOptions::line_gap`]. Point type does not use it. Off for
    /// new type and for documents from before it, and saved only when on.
    #[serde(default, rename = "dynamicText", skip_serializing_if = "crate::skip::is_default")]
    pub dynamic_text: bool,
    /// Wrap objects above this area type, resolved by the engine after each edit (text space).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wrap: Vec<WrapShape>,
    /// Type › Optical Margin Alignment: in every paragraph, Latin punctuation and the slanted
    /// sides of letters such as A and W at a line's start or end hang outside the margin there
    /// (point and area type, and type on a path at its brackets; see the layout's `optical_hangs`).
    /// Off for new type and for documents from before it, and saved only when on.
    #[serde(default, rename = "opticalMarginAlignment", skip_serializing_if = "crate::skip::is_default")]
    pub optical_margin: bool,
    /// Character panel › Anti-aliasing Method: how the type's edges are drawn as pixels. Each
    /// frame of a thread keeps its own method. Sharp for new type and for documents from before it,
    /// and saved only when it is another method.
    #[serde(default, rename = "antiAlias", skip_serializing_if = "crate::skip::is_default")]
    pub anti_alias: TypeAntiAlias,
    /// Character panel menu › System Layout, copied from the document: when on, each character
    /// that takes space advances by a whole number of points. Off by default, and saved only when
    /// on. The document setting is [`crate::DocSetup::system_layout`].
    #[serde(default, rename = "systemLayout", skip_serializing_if = "crate::skip::is_default")]
    pub system_layout: bool,
    /// Character panel menu › Fractional Widths: spacing between characters uses fractions of a
    /// point. On for new type and for documents from before it, and saved only when off. Off, each
    /// character that takes any space advances by a whole number of points, at least one, so small
    /// type does not run together. The setting is the whole type object, not a range of characters.
    /// <https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/turn-fractional-character-widths-off-or-on.html>
    #[serde(default = "yes", rename = "fractionalWidths", skip_serializing_if = "crate::skip::is_true")]
    pub fractional_widths: bool,
    /// What the whole-point advances of [`Self::system_layout`] and [`Self::fractional_widths`] are
    /// multiples of, in text space: 1 pt, or the scale that Scale Text Attributes took out of the
    /// object along its lines, which keeps the advances it was drawn with. Saved only when not 1.
    /// The layout reads it through [`Self::whole_widths`].
    #[serde(default = "one_point", rename = "wholeWidth", skip_serializing_if = "is_one_point")]
    pub whole_width: f64,
    /// Threaded text: the numbered list paragraphs the story's earlier frames count before this
    /// frame's first paragraph ([`ParaList::next_marker`]), so one count runs through the story.
    /// The engine sets it whenever it re-flows a thread. Type that is not threaded has 0, and the
    /// file saves the count only when it is not 0.
    #[serde(default, rename = "listCount", skip_serializing_if = "crate::skip::is_default")]
    pub list_count: u32,
    /// The fonts the file this type came from carried for fonts that aren't available here,
    /// which draw it until its text is edited ([`FileFonts`]); `None` for other type.
    #[serde(default, rename = "fileFonts", skip_serializing_if = "Option::is_none")]
    pub file_fonts: Option<Box<FileFonts>>,
    /// Composite fonts used by temporary text expanded from a linked file for flattening.
    #[serde(skip)]
    pub placed_composite_fonts: Option<crate::Shared<Vec<CompositeFont>>>,
    /// The lines the file this area type came from laid it out in, which it keeps until what decides
    /// them is edited ([`SourceLines`]); `None` for other type.
    #[serde(default, rename = "sourceLines", skip_serializing_if = "Option::is_none")]
    pub source_lines: Option<Box<SourceLines>>,
    /// Area type in a frame that isn't a rectangle: a horizontal line is as wide as the frame is from
    /// nine tenths of its cap height above its baseline down to the baseline, not across the font's
    /// full ascent and descent. On for area type made in a new frame ([`Self::set_new_frame`]) or
    /// read from an `.ai` file, off for documents from before it, and saved only when on. Editing
    /// the type keeps it. A line beside a wrap object is measured across its full height either way.
    /// Even without `capHeightLines`, lines kept from an `.ai` file (`sourceLines`) are measured by
    /// their cap height until the type is edited.
    #[serde(default, rename = "capHeightLines", skip_serializing_if = "crate::skip::is_default")]
    pub cap_height_lines: bool,
    /// The spacing the file this type came from set its characters with, which it keeps until its
    /// text or what shapes it is edited ([`SourceSpacing`]); `None` for other type.
    #[serde(default, rename = "sourceSpacing", skip_serializing_if = "Option::is_none")]
    pub source_spacing: Option<Box<SourceSpacing>>,
    /// Threaded text: as [`Self::list_count`], the counts the earlier frames carry into this frame
    /// at list levels 2 on, level 2 first ([`ListCounts::from_parts`]). Empty when they are all 0,
    /// and the file saves them only when not empty. A file's longer list opens with the first 8.
    #[serde(default, rename = "listLevelCounts", skip_serializing_if = "Vec::is_empty", deserialize_with = "tabs_lists::read_level_counts")]
    pub list_level_counts: Vec<u32>,
    /// The type path's own fills and strokes (area type's frame, type on a path's path), in
    /// document space like other art: they paint behind the characters. Direct Selection and Group
    /// Selection select the type path ([`crate::Selection::type_paths`]), and the fill and stroke
    /// commands then paint it. Point type has no type path, so it ignores this
    /// ([`Self::type_path_appearance`]). `None` for new type and for documents from before it, and
    /// saved only when set.
    /// <https://help.adobe.com/archive/en_US/illustrator/cs3/illustrator_cs3_help.pdf#page=312>
    #[serde(default, rename = "typePath", skip_serializing_if = "Option::is_none")]
    pub type_path_paint: Option<Box<Appearance>>,
    /// Type › Fit Text to Path (type on a path only): the object whose path the type path runs
    /// along, and how far from it ([`crate::fitted_text`]). The engine puts the type path back along
    /// it after each edit, and clears this when that object leaves the type's group. `None` for
    /// other type, and saved only when set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fitted: Option<Box<crate::fitted_text::FittedPath>>,
    /// Cached layout bounds in text space, filled in by the layout engine (not serialized).
    #[serde(skip)]
    pub cached_bounds: Option<Rect>,
    /// Cached baselines in text space, start to end, one per line that holds characters (a
    /// vertical column's centre line), filled in with `cached_bounds` (not serialized).
    #[serde(skip)]
    pub cached_baselines: Vec<(Point, Point)>,
    /// Cached ink of the glyphs in text space, underline and strikethrough bars included
    /// (`vectorcraft_effects::preview::laid_out_ink`, `None` when nothing draws),
    /// with the `cached_bounds` it was measured with: filled in with `cached_bounds` by the engine's
    /// text edits, and stale once `cached_bounds` differs ([`Self::ink`]). Not serialized.
    #[serde(skip)]
    pub cached_ink: Option<(Rect, Option<Rect>)>,
    /// The factor the layout scaled the characters' sizes by (Dynamic Text on a path, Shrink Text
    /// to Fit), with the `cached_bounds` it was laid out with: filled in by [`Self::cache_fit`],
    /// `None` at the stored sizes, and stale once `cached_bounds` differs ([`Self::fit_scale`]). Not
    /// serialized.
    #[serde(skip)]
    pub cached_fit: Option<(Rect, f64)>,
}

/// Conversion from stored character attributes to document-space type controls.
/// Point size follows the transformed em-height axis; horizontal scale is the ratio of
/// the two transformed em axes. Rotation, reflection and shear remain in the affine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyleScale {
    pub points: f64,
    pub horizontal: f64,
}

fn one_point() -> f64 {
    1.0
}

fn is_one_point(v: &f64) -> bool {
    *v == 1.0
}

#[cfg(test)]
mod tests;
