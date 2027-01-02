//! VectorCraft text: font database, shaping, layout, glyph outlines.
//!
//! API contract used by `vectorcraft-render`, `vectorcraft-tools` and the UI:
//! - [`FontDb::global`]: process-wide database preloaded with the bundled OFL fonts (feature
//!   `bundled-fonts`, on by default; without it the embedder adds fonts with [`FontDb::add_font`]).
//! - [`layout`]: lays out a [`TextObject`] into glyph outlines in *text space* (apply `t.xf` to
//!   get document coordinates), plus line and caret information.
//! - [`caret_position`] / [`hit_byte`]: caret geometry and hit testing for the Type tool.
//!
//! Frames (`TextKind::Area`) and paths (`TextKind::OnPath`) are interpreted in text space.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod bitmap;
mod by_run;
mod colr;
mod composer;
mod context_alternates;
mod coverage;
pub mod craft_fonts;
mod drawn_fonts;
pub mod edit;
pub mod embed;
mod features;
mod file_font;
mod fitted;
#[cfg(not(target_arch = "wasm32"))]
mod font_folder;
mod fontdb;
mod glyph_needs;
mod harakat;
pub mod hyphen;
mod justify;
mod kashida;
mod kept;
mod layout;
pub mod letter_shapes;
mod output_layouts;
pub mod retype;
mod sfnt;
mod shape;
mod shaper_rules;
#[cfg(not(target_arch = "wasm32"))]
mod suitcase;
mod svg_glyph;
mod table_order;
#[cfg(any(test, feature = "test-fonts"))]
pub mod test_fonts;
pub mod thread;

pub use bitmap::GlyphImage;
pub use by_run::ByRun;
pub use colr::ColourContent;
pub use context_alternates::{
    ContextAlternate, ContextAlternates, FeatureChange, alternate_changes, alternates_in_context, glyph_drawn_at, is_alternate_feature,
    shaped_features,
};
#[cfg(target_arch = "wasm32")]
pub use craft_fonts::SERVED_FONTS;
pub use craft_fonts::{
    CRAFT_FONTS, EmbeddedFace, FOLDER_FONTS, INTERFACE_FACES, LANGUAGE_NAME_FACES, PACKED_FONTS, PackedFace, ServedFace, WEB_FONTS, WebFont,
};
/// The shared craft-fonts manifest reader, also used by the web font loader.
pub use craft_fonts_build::parse_manifest as parse_font_manifest;
pub use drawn_fonts::{FontName, WrittenType};
pub use features::{
    EXTRA_FEATURES, FILE_DISCRETIONARY_LIGATURE, FILE_LIGATURE, FILE_NO_LIGATURE, LIGATURE_TRACKING_LIMITS, MAX_FEATURE_VALUE, MAX_STYLE_FEATURES,
    OtFeatures, explicit_ligatures, ligatures_suppressed_by,
};
pub use file_font::{
    FILE_FONT_UPEM, FileFontInfo, FileGlyph, FileLigature, MAX_FILE_GLYPHS, MAX_LIGATURE_CHARS, MAX_MERGED_NAMES, build_file_font,
    build_merged_file_font, can_write_file_advance, can_write_file_glyph, separate_file_font_names,
};
pub use fitted::{FitAt, Side, fit_to_path, side_of};
pub use fontdb::{
    CARRIED_FONTS_NOTE, CARRIED_STYLES_NOTE, CompositeCoverage, CssFace, CssFaceGap, DecorationMetrics, DocumentFont, DocumentFontFile,
    FALLBACK_FAMILY, FaceRequest, FontClass, FontDb, FontFace, FontLikeness, FontMatch, FontTraits, FontWait, FontWaitGuard, GENERIC_FAMILIES,
    GlyphAlternate, GlyphCategory, GlyphCategoryKind, GlyphOrigin, HostIndexError, IcfMargins, InstalledFace, JoiningPosition, LACKING_GLYPHS_NOTE,
    LentCompositeFonts, LigatureText, LookedAt, MAX_FILE_FACES, MISSING_FONTS_NOTE, MISSING_STYLES_NOTE, OTHER_FACES_NOTE, OpenedFont, OutlineFormat,
    PlatformFontFiles, PostscriptCandidates, RECENTLY_ADDED_WITHIN, RecentlyAdded, Refusal, SavedFontDirs, Settled, StylisticSet, Substitution,
    SubstitutionKind, TYPE1_FONTS_NOTE, UnavailableFonts, UnloadedFile, WantedFont, WantedFonts, app_font_dir, css_style_name, for_each_text,
    is_font_file, is_generic_family, is_suitcase, save_user_font_dirs, set_app_font_dir, set_platform_font_files, set_platform_font_files_complete,
    set_saved_font_list_dir, set_user_font_dirs, set_user_font_dirs_confined, style_weight, system_font_dirs, take_back_user_font_dirs,
    user_font_dirs, with_deep_stack,
};
pub use glyph_needs::GlyphNeeds;
pub use hyphen::{
    hyphenation_exceptions, save_hyphenation_exceptions, set_hyphenation_exceptions, set_hyphenation_exceptions_by, take_back_hyphenation_exceptions,
};
pub use justify::{is_format_control, letter_spacing_boundary};
pub use layout::{envelope_ink, layout_inputs, register_envelope_ink, shared_layout_inputs};
use std::sync::Arc;
pub use svg_glyph::{SvgGlyphReader, set_svg_glyph_reader};

pub use kept::{KeptLayoutsFrame, LayoutSharing, LayoutStamp, keep_layout, share_layout, shared_layout, take_kept_layout};
use kurbo::{Affine, BezPath, Point, Rect, Shape, Vec2};
pub use layout::{
    MirroredBytes, decorations, drawn, fit_first_line, fit_lines, fit_source_lines, in_file_fonts, layout, layout_and_ink, layout_for_proof,
    layout_with, scaled, take_source_composer, uses_shaped_frame, wraps_by_box,
};
pub use output_layouts::{OutputLayouts, laid_out};
pub use shape::{
    aki_space, cased_chars, cased_text, drawn_chars, drawn_clusters, has_single_ligature_segment, inseparable, is_cjk, is_east_asian_character,
    is_mark, kinsoku_set_from, line_breaks, line_start_space, repeat_base, shaped_texts, spacing_scale, undrawn_chars, undrawn_in_text,
    upright_spacing_scale,
};
pub use vectorcraft_doc::TextObject;

pub use vectorcraft_doc::{AreaFit, FirstBaseline, TextFlow, VerticalAlign};

/// Paragraph composer; stored per text object in [`vectorcraft_doc::ParaStyle::composer`].
pub use vectorcraft_doc::Composer;

/// The problems found so far with the `fonts` folder that desktop builds read most fonts from: no
/// folder found, an `id.txt` that is missing or holds another build's id, or a listed file that is
/// missing, can't be opened, has the wrong size, or contains an unreadable face. Each one is also
/// logged. Empty before the first font lookup, in builds that compile every face in
/// (`VECTORCRAFT_EMBED_FONTS=1`), and on the web.
pub fn font_folder_warnings() -> Vec<String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        font_folder::warnings()
    }
    #[cfg(target_arch = "wasm32")]
    {
        Vec::new()
    }
}

/// The number of warnings in [`font_folder_warnings`], without allocating or locking. Zero before
/// the first font lookup, in builds that compile every face in (`VECTORCRAFT_EMBED_FONTS=1`), and on
/// the web.
pub fn font_folder_warning_count() -> usize {
    #[cfg(not(target_arch = "wasm32"))]
    {
        font_folder::warning_count()
    }
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
}

/// Layout parameters that the document model doesn't store per object (Area Type Options,
/// composer, OpenType features). [`layout`] takes rows/columns/inset/first baseline from the object.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutOptions {
    /// Area type rows and columns (text fills them in [`LayoutOptions::flow`] order). Layout clamps each
    /// count to 1..=[`vectorcraft_doc::AreaOptions::MAX_ROWS_COLUMNS`].
    pub rows: usize,
    pub columns: usize,
    /// Gutter between rows/columns in points.
    pub gutter: f64,
    /// Gutter between rows in points when it differs from [`LayoutOptions::gutter`], which is then
    /// the gutter between columns.
    pub row_gutter: Option<f64>,
    /// Inset from the frame edges in points.
    pub inset: f64,
    pub first_baseline: FirstBaseline,
    /// Minimum first-baseline offset in points.
    pub first_baseline_min: f64,
    /// Vertical alignment of the lines in each row/column (Area Type Options "Align").
    pub vertical_align: VerticalAlign,
    /// Area Type Options "Text Flow": by columns (down each column, then across) or by rows.
    pub flow: TextFlow,
    /// Area type only: Shrink Text to Fit scales overflowing text down at layout time (see
    /// [`TextLayout::fit_scale`]); the other fits are the engine's business and lay out as `None`.
    pub fit: AreaFit,
    /// Overrides the object's paragraph composer (`None` = use `ParaStyle::composer`).
    pub composer: Option<Composer>,
    pub features: OtFeatures,
    /// Keep foreground ink links in generated color glyphs for separation previews.
    pub color_glyph_ink_links: bool,
}

impl Default for LayoutOptions {
    fn default() -> Self {
        Self {
            rows: 1,
            columns: 1,
            gutter: 18.0,
            row_gutter: None,
            inset: 0.0,
            first_baseline: FirstBaseline::Ascent,
            first_baseline_min: 0.0,
            vertical_align: VerticalAlign::Top,
            flow: TextFlow::Columns,
            fit: AreaFit::None,
            composer: None,
            features: OtFeatures::default(),
            color_glyph_ink_links: false,
        }
    }
}

/// One laid-out glyph.
#[derive(Clone, Debug)]
pub struct PositionedGlyph {
    /// Outline in text space. Its contours run the way the font draws them, except in horizontal
    /// type with an underline or strikethrough whose glyphs run both ways (`glyf` and `CFF` fonts
    /// together): there the fewer glyphs are turned round to run as the others do.
    pub outline: BezPath,
    /// Index of the run (`TextObject::runs`) the glyph came from.
    pub run: usize,
    /// Byte offset of the source character (cluster start) in the plain text.
    pub byte: usize,
    /// Pen position on the baseline (leading edge of the glyph).
    pub origin: Point,
    /// Advance along the baseline (includes tracking and justification space).
    pub advance: f64,
    /// Number of source bytes covered by the glyph's cluster.
    pub len: usize,
    /// Baseline direction in radians (0 = horizontal; non-zero for type on a path).
    pub angle: f64,
    /// Index into [`TextLayout::lines`].
    pub line: usize,
    /// [`FontFace::id`] of the face that supplied the glyph.
    pub font_id: u32,
    /// The glyph's id in that face.
    pub gid: u32,
    /// Font units (y down, as [`FontDb::outline`] gives them) → text space: where the glyph is
    /// drawn, also for glyphs without an outline (spaces).
    pub xf: Affine,
    /// True when the logical leading edge is the glyph’s right edge.
    pub rtl: bool,
    /// Vertical type: the glyph stands upright in a cell of its own down the column, which its
    /// Vertical Scale measures, its tracking and kerning included ([`upright_spacing_scale`]).
    /// False for a glyph lying on its side, a tate-chu-yoko glyph, a combining mark in another
    /// glyph's cell and an inline graphic.
    pub upright: bool,
    /// How much wider than its font draws it the glyph is drawn by its paragraph's Glyph Scaling
    /// (Justification…), Desired and justification together: 1 at 100%. Horizontal Scale isn't
    /// included.
    pub scale: f64,
    /// A colour bitmap glyph (emoji), drawn through `xf` instead of an outline: its `outline` is
    /// empty. Also a COLR glyph whose paints documents have no form for, drawn as an image.
    pub image: Option<Arc<GlyphImage>>,
    /// A colour glyph's art (COLR layers, an SVG document's art), drawn through `xf` instead of an
    /// outline: a group in font units (y down). Its `outline` is empty.
    pub colour: Option<Arc<vectorcraft_doc::Node>>,
    /// Type on a curved path in a script whose letters join: the glyph's `outline` is bent along
    /// the path ([`GlyphBend`]) so it meets its neighbours, and `xf` is only the straight glyph
    /// nearest it (for the caret, hit testing and tools). `None`: the glyph is drawn through `xf`.
    pub bend: Option<GlyphBend>,
    /// In font units, `xf * unturned` places the glyph without Character Rotation, centered
    /// in its cell. The identity when the glyph has no rotation.
    pub unturned: Affine,
    /// In font units, `xf * pivot` is the drawn pen before the font's glyph offsets.
    /// A horizontal cluster carries that pen around its cell center when it turns.
    pub pivot: Point,
    /// In font units, how far the font's pair kerning lifts the pen of a character that Character
    /// Rotation turns: `xf * unturned` puts the point this far below [`Self::pivot`] on the baseline.
    /// 0 without rotation, where the pen leaves the lift out.
    pub pair_rise: f64,
    /// Character Rotation center in font units, including the prospective center at zero rotation.
    pub turn_center: Point,
    /// A ligature (one glyph that alone stands for several characters, grapheme clusters, of the
    /// text): the caret stop between each two of them, in logical order, as the byte offset of the
    /// later character and how far the caret stands along the glyph's own width ([`Self::width`])
    /// from its logical leading edge, 0 to 1. The font's ligature carets
    /// ([`FontFace::ligature_carets`], or [`FontFace::vertical_ligature_carets`] for a glyph
    /// standing upright in vertical type) when it lists one for each stop, else the width divided
    /// equally among the characters. Empty for any other glyph.
    pub carets: Vec<(usize, f64)>,
    /// The glyph's own width along its advance in text space: its font advance at its size,
    /// Horizontal Scale and glyph scaling, without the tracking, kerning, justification space and
    /// kashida that [`Self::advance`] includes after it (to its right in horizontal type). For a
    /// glyph standing upright in vertical type ([`Self::upright`]), the length of its cell down the
    /// column with the Proportional Metrics change to it, and for a tate-chu-yoko glyph its advance.
    /// A turned horizontal glyph takes its share of the rotated cell.
    pub width: f64,
    /// How far right of the left end of its advance the glyph's own width ([`Self::width`]) starts,
    /// in text space: the font's placement of the glyph (`GPOS` x placement), less a leading space
    /// taken off, plus the manual kerning of right-to-left text, which moves the glyph right so that
    /// the space it adds lies on the glyph's left. 0 for a glyph standing upright or set across the
    /// column in vertical type, and for an inline graphic. An upright glyph in vertical type on a
    /// path stands with its top toward the path's start, and its cell starts at its top: 0.12 em
    /// before the pen without the font's vertical metrics.
    pub width_start: f64,
    /// A glyph of a warichu block: the byte offset of the block's first character, which names the
    /// block. The block's lines share its line of text, so hit testing takes the block line nearest
    /// the point before the nearest caret stop along it. `None` for any other glyph.
    pub warichu: Option<usize>,
    /// A glyph of a warichu block: the baseline of its block line across the line, from the
    /// line's baseline before Character Alignment moves the glyph (y down). It names the block
    /// line whatever the alignment of each character on it. 0 for any other glyph.
    pub warichu_line: f64,
    /// Type on an open path that starts before the path: the glyph's middle falls before the
    /// path's start, so it draws nothing (its `outline` is empty and it has no image or color
    /// art), hit testing and Touch Type skip it while a glyph is drawn, and exports leave it out.
    /// It stays in the layout for the caret, at the path's start with no advance or width, and its
    /// ligature carets stand there too.
    pub off_path: bool,
    /// Type on a path whose Spacing isn't 0: how far along the path the glyph's advance starts as it
    /// is drawn. Each glyph is centered in the step that it takes along the path, which the spacing
    /// makes longer or shorter than its advance. `None` for other type.
    pub path_at: Option<f64>,
}

/// How a glyph on a path is bent along it: a point of its pen space (x along its advance from its
/// left end, y down from the baseline) goes to `P(s + x · step / advance) + (y + rise) · D`.
/// `P` is the path's point at a distance along it, held within the letter's subpath on a compound path.
/// `D` is the unit vector down the glyph's vertical edges there ([`Self::edges`]). A mark uses its own
/// pen position and its letter's step and advance, or 1 for both if it has no letter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphBend {
    /// Where the glyph's pen is along the path.
    pub s: f64,
    /// How far along the path the glyph runs, or its letter's step for a mark.
    pub step: f64,
    /// The glyph's advance, or its letter's advance for a mark.
    pub advance: f64,
    /// How far down the type moves off the path (Align to Path).
    pub rise: f64,
    /// Where the glyph's vertical edges point.
    pub edges: BendEdges,
}

/// Where the vertical edges of a glyph bent along a path point, at each point of the path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BendEdges {
    /// Across the path (Rainbow).
    Across,
    /// Down the text space's y axis (Skew).
    Upright,
    /// Along the line from this point, the path's center, with the glyph on the same side of the path
    /// as with [`Self::Across`] (Gravity). Across the path where the path runs straight through the
    /// center or nearly so. Where a curve only passes through it, the edges lie along the path.
    Center(Point),
}

impl PositionedGlyph {
    /// The glyph's caret stops in logical order: its first byte, its ligature carets
    /// ([`Self::carets`]) and its end, each with how far along its own width ([`Self::width`]) from
    /// its logical leading edge the caret stands, 0 to 1.
    fn width_stops(&self) -> impl Iterator<Item = (usize, f64)> + '_ {
        std::iter::once((self.byte, 0.0)).chain(self.carets.iter().copied()).chain(std::iter::once((self.byte + self.len, 1.0)))
    }
    /// The glyph's caret stops in logical order, each with its distance in text space from the
    /// logical leading edge of a span `extent` long that holds the glyph (its advance, or its
    /// cluster's): 0 at its first byte and `extent` at its end. A ligature caret stands at its place
    /// in the glyph's own width ([`Self::width`]), which starts [`Self::width_start`] right of the
    /// glyph's left edge; the rest of the space the advance adds lies to the right of that width,
    /// after the last ligature caret left to right, and before the first one right to left.
    /// Negative kerning or tracking makes the advance shorter than the width, or zero or negative,
    /// and a ligature caret then stands past the end of the advance.
    fn stops_along(&self, extent: f64) -> impl Iterator<Item = (usize, f64)> + '_ {
        let (width, start) = if self.width > 0.0 && self.width.is_finite() {
            (self.width, if self.width_start.is_finite() { self.width_start } else { 0.0 })
        } else {
            (extent, 0.0)
        };
        let ends = (self.byte, self.byte + self.len);
        self.width_stops().map(move |(b, f)| {
            if b == ends.0 {
                (b, 0.0)
            } else if b == ends.1 {
                (b, extent)
            } else if self.rtl {
                (b, extent - start - (1.0 - f) * width)
            } else {
                (b, start + f * width)
            }
        })
    }
    /// The distance in text space from the logical leading edge of a span `extent` long that holds
    /// the glyph (its advance, or its cluster's) to the caret for byte `byte`: 0 at its first byte,
    /// `extent` at its end, a ligature caret's place at that caret's byte ([`Self::stops_along`],
    /// which can lie outside 0 to `extent`), and in proportion to the bytes between two stops.
    pub fn caret_offset(&self, byte: usize, extent: f64) -> f64 {
        if byte <= self.byte || self.len == 0 {
            return 0.0;
        }
        let mut from = (self.byte, 0.0);
        for (b, d) in self.stops_along(extent).skip(1) {
            if byte <= b {
                let span = b.saturating_sub(from.0).max(1) as f64;
                return from.1 + (d - from.1) * (byte - from.0) as f64 / span;
            }
            from = (b, d);
        }
        extent
    }
    /// The glyph's colour bitmap, and the transform from its pixels to text space.
    pub fn placed_image(&self) -> Option<(&Arc<GlyphImage>, Affine)> {
        self.image.as_ref().map(|i| (i, self.xf * i.xf))
    }
    /// The glyph's colour bitmap as an image object placed through `to_doc` (text space → where it
    /// goes), holding its pixels ([`vectorcraft_doc::ImageObject::pixels`]), without an id.
    pub fn placed_image_node(&self, to_doc: Affine) -> Option<vectorcraft_doc::Node> {
        let (image, to_text) = self.placed_image()?;
        let im = vectorcraft_doc::ImageObject {
            key: image.blob.content_key(),
            width: image.width,
            height: image.height,
            xf: to_doc * to_text,
            link: None,
            placement: Default::default(),
            pixels: Some(Arc::new(image.blob.clone())),
        };
        Some(vectorcraft_doc::Node::new(vectorcraft_doc::NodeId(u64::MAX), vectorcraft_doc::NodeKind::Image(Box::new(im))))
    }
    /// The glyph's colour art placed through `to_doc` (text space → where they go): a copy of
    /// [`Self::colour`], transformed, its nodes without ids.
    pub fn placed_colour(&self, to_doc: Affine) -> Option<vectorcraft_doc::Node> {
        let mut art = (**self.colour.as_ref()?).clone();
        art.transform(to_doc * self.xf, true);
        Some(art)
    }
}

/// One line of laid-out text.
///
/// For type on a path there is a single line; `x0, baseline` is the start point of the text on the
/// path and `x1` the x of its end point.
#[derive(Clone, Debug)]
pub struct LineInfo {
    /// Automatically detected paragraph base direction.
    pub rtl: bool,
    /// Whether the line's paragraph runs right to left, in vertical type too, where `rtl` is
    /// false: the direction an Auto paragraph of point and area type is aligned by. For type on a
    /// path it is the first paragraph's, and `rtl` aligns the line.
    pub para_rtl: bool,
    pub baseline: f64,
    /// Left edge of the line content (after alignment).
    pub x0: f64,
    /// Right edge of the line content, trailing spaces excluded.
    pub x1: f64,
    /// The tracking after the line's last character (in `x1` and in its glyph's advance) that the
    /// line's alignment leaves out: the line is aligned as if it ended this much before `x1` (a
    /// centred line is centred and a right-aligned one, or the text after the last tab of
    /// right-aligned area type, ends there; a left-aligned line starts where it would anyway).
    /// When spaces typed before a paragraph's end or a forced line break end the line, they count
    /// less the tracking after the last one (in area type, as far as the frame has room), so this
    /// is that tracking less their width: usually negative, the line is aligned as if it ended past
    /// `x1`. 0 when a tab is among those spaces, on a line of only spaces, when a hyphen ends the
    /// line or its last character hangs, in justified lines and lines that push characters in, in
    /// vertical and right-to-left lines, and in type on a path.
    pub trailing: f64,
    pub ascent: f64,
    pub descent: f64,
    /// Area type: how far the line's baseline sits below the top of its frame cell (inside the
    /// inset, with the lines aligned to the top) when the line starts the cell: the metric of the
    /// line that Area Type Options › First Baseline picks (the em box top with top-to-top leading),
    /// at least the First Baseline minimum. When layout moves a line on from the cell before and
    /// the line's first character has smaller metrics than the rest of it, or moves the line down
    /// to where it has room (in a frame that is not a rectangle, or beside wrap objects), the line
    /// can sit elsewhere. It is 0 for type on a path.
    pub first_baseline: f64,
    /// Byte range of the line in the plain text (excludes the paragraph's `\n`).
    pub start: usize,
    pub end: usize,
    /// Range of the line's glyphs in [`TextLayout::glyphs`].
    pub glyph_start: usize,
    pub glyph_end: usize,
    /// Horizontal span available to the line (frame span minus indents; the content extent for
    /// point type). Used for hit testing across columns.
    pub avail: (f64, f64),
    /// Area type: index of the frame cell ([`TextLayout::frames`]) the line sits in (0 otherwise).
    pub region: usize,
}

/// An inline graphic ([`vectorcraft_doc::TextRun::inline`]) placed by the layout: draw the art of
/// the run's symbol through `xf`. Missing symbols reserve their room but get no entry.
#[derive(Clone, Debug, PartialEq)]
pub struct InlineGlyph {
    /// Index of the run (`TextObject::runs`).
    pub run: usize,
    /// Byte offset of its character in the plain text.
    pub byte: usize,
    /// Index of its (outline-less) glyph in [`TextLayout::glyphs`].
    pub glyph: usize,
    /// The symbol's art at its natural size (`Document::symbol_natural_xf`) → text space.
    pub xf: Affine,
    /// The art's bounds in text space.
    pub bounds: Rect,
}

/// A list marker (Paragraph panel › Bullets) the layout drew before the first line of a list
/// paragraph: glyphs of [`TextLayout::glyphs`] that stand for no characters of the text (`len`
/// 0, at the paragraph's first byte, in the run of its first character).
#[derive(Clone, Debug, PartialEq)]
pub struct ListMarker {
    /// The marker's glyphs, in the order they are drawn: those of its characters and the tab that
    /// takes the text to the next tab stop.
    pub glyphs: std::ops::Range<usize>,
    /// The tab's glyph, which draws nothing: the last of [`Self::glyphs`], or the first in a
    /// right-to-left paragraph. A marker aligned right
    /// ([`vectorcraft_doc::text::ListAlign::Right`]) has it the other way round.
    pub tab: usize,
    /// The marker's characters ("•").
    pub text: String,
}

/// The part of a Ruby reading that is over its base text on one line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RubyReading {
    /// The bytes of the whole reading's base text ([`vectorcraft_doc::RubySpan`]).
    pub base: std::ops::Range<usize>,
    /// The run of the first base glyph on the line, whose font sets this part.
    pub run: usize,
    /// The byte of the base glyph whose style sets this part.
    pub byte: usize,
    /// The characters of this part.
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct TextLayout {
    /// Lines retain inline/block coordinates; glyph geometry is in physical text space.
    pub vertical: bool,
    /// Inline/block (line) space → physical text space: identity for horizontal type, a quarter
    /// turn clockwise for vertical type (point type also centres its first column on the anchor).
    pub line_xf: Affine,
    pub glyphs: Vec<PositionedGlyph>,
    /// Ruby (furigana) glyphs, laid out over their base text: geometry like [`Self::glyphs`], but
    /// they are not characters of the text (their `len` is 0 and their `run` is the base text's
    /// run, for the fill and stroke). Empty when the type has no ruby.
    pub ruby: Vec<PositionedGlyph>,
    /// Nonempty parts of laid out Ruby readings. A line of base text can have none.
    pub ruby_readings: Vec<RubyReading>,
    pub lines: Vec<LineInfo>,
    /// Ink/advance bounds in text space.
    pub bounds: Rect,
    /// Ink bounds per text run when layout completed, excluding decorations. These bounds do
    /// not update when glyph geometry changes; [`Self::ink_bounds`] measures the current geometry.
    pub run_ink_bounds: Vec<Option<Rect>>,
    /// True if area text did not fit its frame (the red overflow "+" marker), or on-path text ran
    /// past the end of the path.
    pub overflow: bool,
    /// True if Ruby annotations were omitted because their layout work exceeded the safety bound.
    /// The base text and stored annotations remain available.
    pub ruby_omitted: bool,
    /// True for type on a path (glyphs have individual `angle`s).
    pub on_path: bool,
    /// Area type: the frame cells text flowed into (one per row/column).
    pub frames: Vec<Rect>,
    /// Shrink Text to Fit and Dynamic Text: the factor the text's sizes, leading and baseline
    /// shifts were scaled by to fit its frame or the span of its path (1.0 when the text is not
    /// scaled). Shrink Text to Fit keeps it at most 1; Dynamic Text may take it above 1.
    pub fit_scale: f64,
    /// Type on a path: the length the arranged glyphs take along the path, and the length of the
    /// span between the brackets with what hangs outside them ([`Self::fit_scale`]'s first guess
    /// for Dynamic Text). `None` for other type and for a path with no length.
    pub path_fill: Option<(f64, f64)>,
    /// Type on a path: how far along its path the first glyph starts, as the line is aligned (a
    /// centred or right-aligned line without the tracking after its last character). `None` for
    /// other type and for a path with no length.
    pub path_start: Option<f64>,
    /// Inline graphics, in text order.
    pub inlines: Vec<InlineGlyph>,
    /// List markers, in text order.
    pub markers: Vec<ListMarker>,
    /// Kurikaeshi Moji Shori: the repeat marks drawn as the character they stand for, as (the
    /// mark's byte offset in the plain text, the character drawn), in text order. Writers that put
    /// characters in place of glyphs (live SVG text) write that character.
    pub repeat_marks: Vec<(usize, char)>,
}

impl Default for TextLayout {
    fn default() -> Self {
        Self {
            vertical: false,
            line_xf: Affine::IDENTITY,
            glyphs: Vec::new(),
            ruby: Vec::new(),
            ruby_readings: Vec::new(),
            lines: Vec::new(),
            bounds: Rect::ZERO,
            run_ink_bounds: Vec::new(),
            overflow: false,
            ruby_omitted: false,
            on_path: false,
            frames: Vec::new(),
            fit_scale: 1.0,
            path_fill: None,
            path_start: None,
            inlines: Vec::new(),
            markers: Vec::new(),
            repeat_marks: Vec::new(),
        }
    }
}

/// The box of glyph `g`'s outline in text space. `None` for a glyph without one.
fn outline_ink(g: &PositionedGlyph) -> Option<Rect> {
    (!g.outline.elements().is_empty()).then(|| {
        #[cfg(any(test, feature = "test-fonts"))]
        test_fonts::count_ink_outline();
        g.outline.bounding_box()
    })
}

/// The boxes in text space of what glyph `g` draws: its outline, its image and its color art, those
/// it has.
fn glyph_ink(g: &PositionedGlyph) -> impl Iterator<Item = Rect> {
    outline_ink(g).into_iter().chain(glyph_art_ink(g))
}

/// The boxes in text space of the image and the color art of glyph `g`, those it has.
pub fn glyph_art_ink(g: &PositionedGlyph) -> impl Iterator<Item = Rect> {
    let image = g.placed_image().map(|(image, xf)| xf.transform_rect_bbox(image.rect()));
    let colour = g.colour.as_ref().and_then(|c| c.geometric_bounds()).map(|b| g.xf.transform_rect_bbox(b));
    [image, colour].into_iter().flatten()
}

impl TextLayout {
    /// Whether a line ending at byte `end` of the plain text breaks a word there with a hyphen
    /// that layout draws: it is not in the text, so its glyph covers no bytes.
    pub fn hyphenated_at(&self, end: usize) -> bool {
        self.lines.iter().any(|l| {
            l.end == end
                && l.start < end
                && self.glyphs.get(l.glyph_start..l.glyph_end).is_some_and(|gs| gs.iter().any(|g| g.len == 0 && g.byte == end))
        })
    }
    /// The list marker that glyph `i` of [`Self::glyphs`] belongs to, if any.
    pub fn marker_of(&self, i: usize) -> Option<&ListMarker> {
        let at = self.markers.partition_point(|m| m.glyphs.end <= i);
        self.markers.get(at).filter(|m| m.glyphs.contains(&i))
    }
    /// The text glyph `i` of [`Self::glyphs`] stands for when it belongs to a list marker: a tab
    /// for its tab, the marker's characters for the first of its other glyphs, nothing for the
    /// rest.
    pub fn marker_text(&self, i: usize) -> Option<&str> {
        let m = self.marker_of(i)?;
        let first = if m.tab == m.glyphs.start { m.glyphs.start + 1 } else { m.glyphs.start };
        Some(if i == m.tab {
            "\t"
        } else if i == first {
            &m.text
        } else {
            ""
        })
    }
    /// Convert physical text coordinates to inline/block coordinates.
    pub fn logical_point(&self, p: Point) -> Point {
        if self.vertical { self.line_xf.inverse() * p } else { p }
    }
    pub fn physical_point(&self, p: Point) -> Point {
        if self.vertical { self.line_xf * p } else { p }
    }
    /// Each line's baseline in text space, start to end (a vertical column's centre line), for
    /// the lines that hold characters; none for type on a path, which its path stands for.
    pub fn baselines(&self) -> Vec<(Point, Point)> {
        if self.on_path {
            return vec![];
        }
        let line = |l: &LineInfo| {
            let y = if self.vertical { l.baseline + (l.descent - l.ascent) / 2.0 } else { l.baseline };
            (self.physical_point(Point::new(l.x0, y)), self.physical_point(Point::new(l.x1, y)))
        };
        self.lines.iter().filter(|l| l.x1 > l.x0).map(line).collect()
    }
    /// The ink of the type in text space: its glyphs (and ruby) as drawn, colour glyphs, images and
    /// inline graphics included, without the lines' em boxes that [`Self::bounds`] also covers.
    /// What Align to Glyph Bounds aligns. `None` when nothing draws (only spaces, or no text).
    pub fn ink_bounds(&self) -> Option<Rect> {
        let mut bounds: Option<Rect> = None;
        self.for_each_ink(|_, ink| bounds = Some(bounds.map_or(ink, |bounds| bounds.union(ink))));
        bounds
    }
    /// The ink of each of the lines' own glyphs in text space, without ruby and inline graphics: what
    /// a format that writes type as text draws of it. [`Self::ink_bounds`] is one box round it all.
    pub fn glyph_inks(&self) -> impl Iterator<Item = Rect> {
        self.glyphs.iter().flat_map(glyph_ink)
    }
    /// The ink that [`Self::ink_bounds`] measures as smaller boxes in text space, between which the
    /// canvas is blank: one for the glyphs of each line, or on a path one for each two glyphs that
    /// follow each other (for a lone glyph, its own), and one for each ruby glyph and inline
    /// graphic. The ink of each glyph is grown first by `paint_reach` of its run, how far the paint of
    /// its characters reaches past it. What a click on letters outside a type area or off a type path
    /// tests.
    pub fn ink_boxes(&self, paint_reach: impl Fn(usize) -> f64) -> Vec<Rect> {
        let painted = |run: usize, ink: Rect| ink.inflate(paint_reach(run), paint_reach(run));
        let mut out: Vec<Rect> = vec![];
        // The line and the box of the last glyph with ink, and whether that box is in `out` alone.
        let mut last: Option<(usize, Rect, bool)> = None;
        for g in &self.glyphs {
            let Some(ink) = glyph_ink(g).reduce(|a, b| a.union(b)).map(|ink| painted(g.run, ink)) else { continue };
            last = Some(match (last, out.last_mut()) {
                (Some((line, before, alone)), Some(open)) if line == g.line => {
                    if alone || !self.on_path {
                        *open = open.union(ink);
                    } else {
                        out.push(before.union(ink));
                    }
                    (g.line, ink, false)
                }
                _ => {
                    out.push(ink);
                    (g.line, ink, true)
                }
            });
        }
        out.extend(self.ruby.iter().filter_map(|g| Some(painted(g.run, outline_ink(g)?))));
        out.extend(self.inlines.iter().map(|i| i.bounds));
        out
    }
    fn for_each_ink(&self, mut add: impl FnMut(usize, Rect)) {
        for g in &self.glyphs {
            for ink in glyph_ink(g) {
                add(g.run, ink);
            }
        }
        // Ruby is covered by its line's ascent, but its ink can overhang sideways past the line.
        for g in &self.ruby {
            if let Some(ink) = outline_ink(g) {
                add(g.run, ink);
            }
        }
        for inline in &self.inlines {
            add(inline.run, inline.bounds);
        }
    }
    /// The box of [`Self::ink_bounds`]' ink with text space mapped by `m`: the glyph and ruby
    /// outlines are mapped point by point, so a rotated or sheared `m` gives the outlines' own
    /// bounds. Images, color glyphs and inline graphics count by their mapped boxes.
    pub fn ink_bounds_in(&self, m: Affine) -> Option<Rect> {
        let outlined = |g: &PositionedGlyph| (!g.outline.elements().is_empty()).then(|| (m * &g.outline).bounding_box());
        let glyphs = self.glyphs.iter().flat_map(|g| {
            let image = g.placed_image().map(|(image, xf)| (m * xf).transform_rect_bbox(image.rect()));
            let colour = g.colour.as_ref().and_then(|c| c.geometric_bounds()).map(|b| (m * g.xf).transform_rect_bbox(b));
            [outlined(g), image, colour]
        });
        let ruby = self.ruby.iter().map(outlined);
        let inlines = self.inlines.iter().map(|i| Some(m.transform_rect_bbox(i.bounds)));
        glyphs.chain(ruby).chain(inlines).flatten().reduce(|a, b| a.union(b))
    }
    /// All glyph outlines combined (e.g. for Create Outlines).
    pub fn to_bezpath(&self) -> BezPath {
        let mut p = BezPath::new();
        for g in self.glyphs.iter().chain(&self.ruby) {
            p.extend(g.outline.iter());
        }
        p
    }
    /// Index of the line containing byte offset `byte`.
    pub fn line_of(&self, byte: usize) -> usize {
        self.lines.iter().rposition(|l| l.start <= byte).unwrap_or(0)
    }
    /// Snap type to the pixel grid (type-optimized anti-aliasing): move each glyph so its pen
    /// position on the baseline lands on a whole device pixel, given `to_device` (text space →
    /// device pixels). Whole baselines and glyph starts keep small type crisp and evenly spaced.
    /// Round each coordinate to the nearest integer, with half pixels rounding toward positive
    /// infinity on both sides of zero.
    /// Only text that is neither rotated nor skewed nor on a path is snapped; returns whether
    /// the layout changed.
    pub fn snap_to_pixels(&mut self, to_device: Affine) -> bool {
        if self.on_path || self.vertical || !keeps_rows(to_device) {
            return false;
        }
        let [a, _, _, d, _, _] = to_device.as_coeffs();
        let mut moved = false;
        let mut shifts = vec![];
        for (gi, g) in self.glyphs.iter_mut().enumerate().filter(|(_, g)| g.angle == 0.0) {
            let p = to_device * g.origin;
            let shift = Vec2::new(((p.x + 0.5).floor() - p.x) / a, ((p.y + 0.5).floor() - p.y) / d);
            if shift == Vec2::ZERO {
                continue;
            }
            g.origin += shift;
            g.outline.apply_affine(Affine::translate(shift));
            g.xf = Affine::translate(shift) * g.xf;
            if !self.inlines.is_empty() {
                shifts.push((gi, shift));
            }
            moved = true;
        }
        // Inline graphics move with their glyphs.
        for i in &mut self.inlines {
            if let Some(&(_, s)) = shifts.iter().find(|(gi, _)| *gi == i.glyph) {
                i.xf = Affine::translate(s) * i.xf;
                i.bounds = i.bounds + s;
            }
        }
        moved
    }
}

/// Can [`TextLayout::snap_to_pixels`] move the glyphs of `t`, given `to_device`? Not on a path, in
/// vertical type, or in type that `to_device` turns or skews.
pub fn snaps_to_pixels(t: &TextObject, to_device: Affine) -> bool {
    !t.vertical && !matches!(t.kind, vectorcraft_doc::TextKind::OnPath { .. }) && keeps_rows(to_device)
}

/// Does `xf` map rows to rows and columns to columns, without a turn or skew?
fn keeps_rows(xf: Affine) -> bool {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    b.abs() <= 1e-9 && c.abs() <= 1e-9 && a.abs() >= 1e-12 && d.abs() >= 1e-12
}

fn dir(angle: f64) -> Vec2 {
    Vec2::new(angle.cos(), angle.sin())
}

/// The left and right x of the cluster of `glyphs[i]` (glyphs of one line of horizontal type
/// that is not on a path): the glyphs next to it with its byte offset and length, and the
/// tatweels of a kashida after it (length 0 and no advance, the same byte offset). A list marker
/// next to it (length 0 and an advance, the same byte offset) is not part of it. None for
/// vertical type and type on a path.
fn cluster_extent(layout: &TextLayout, glyphs: &[PositionedGlyph], i: usize) -> Option<(f64, f64)> {
    let g = glyphs.get(i).filter(|_| !layout.vertical && !layout.on_path)?;
    let same = |o: &PositionedGlyph| o.byte == g.byte && (o.len == g.len || (o.len == 0 && o.advance == 0.0));
    let start = glyphs.get(..i)?.iter().rposition(|o| !(o.byte == g.byte && o.len == g.len)).map_or(0, |p| p + 1);
    let end = glyphs.get(i..)?.iter().position(|o| !same(o)).map_or(glyphs.len(), |p| i + p);
    let span = glyphs.get(start..end)?;
    let left = span.iter().map(|o| o.origin.x).fold(f64::INFINITY, f64::min);
    let right = span.iter().map(|o| o.origin.x + o.advance).fold(f64::NEG_INFINITY, f64::max);
    (left.is_finite() && right.is_finite()).then_some((left, right))
}

/// One end of the cluster of `glyphs[i]` in horizontal type on a path: the point on the glyphs'
/// baseline and its direction there, at the end nearer the path's end when `far`, else at the one
/// nearer its start. Glyphs without an advance (marks) don't measure the cluster while another one
/// does. An end can lie past the path's: a glyph is set by its middle.
fn path_cluster_end(glyphs: &[PositionedGlyph], i: usize, far: bool) -> Option<(Point, f64)> {
    let g = glyphs.get(i)?;
    let same = |o: &&PositionedGlyph| o.byte == g.byte && o.len == g.len;
    let before = glyphs.get(..i)?.iter().rev().take_while(same).count();
    let after = glyphs.get(i..)?.iter().take_while(same).count();
    let mut wide = glyphs.get(i - before..i + after)?.iter().filter(|o| o.advance > 1e-9);
    let end = if far { wide.next_back() } else { wide.next() }.unwrap_or(g);
    Some((end.origin + dir(end.angle) * if far { end.advance } else { 0.0 }, end.angle))
}

/// Caret for byte offset `byte`, as a (top, bottom) segment in text space. In horizontal type, a
/// cluster drawn with several glyphs is measured whole ([`cluster_extent`], [`path_cluster_end`]).
/// Inside a ligature the caret stands at its caret stops ([`PositionedGlyph::carets`]). Next to a character of a warichu
/// block the caret spans the band of its block line, as its highlight does.
pub fn caret_position(layout: &TextLayout, byte: usize) -> (Point, Point) {
    let Some(line) = layout.lines.get(layout.line_of(byte)) else {
        return (Point::ZERO, Point::ZERO);
    };
    let glyphs = &layout.glyphs[line.glyph_start..line.glyph_end];
    // On a path, the leading end of a character's whole cluster.
    let leading = |i: usize| {
        let g = glyphs.get(i).filter(|g| layout.on_path && !layout.vertical && g.byte == byte && g.carets.is_empty())?;
        let (pos, angle) = path_cluster_end(glyphs, i, g.rtl)?;
        Some((pos, angle, Some(g)))
    };
    let at = glyphs.iter().position(|g| g.byte <= byte && g.byte + g.len > byte);
    let (pos, angle, glyph) = if let Some(found) = at.and_then(leading) {
        found
    } else if let Some(i) = at {
        let g = &glyphs[i];
        let (origin, advance) = match cluster_extent(layout, glyphs, i) {
            Some((left, right)) => (Point::new(left, g.origin.y), right - left),
            None => (g.origin, g.advance),
        };
        let off = g.caret_offset(byte, advance);
        (origin + dir(g.angle) * if g.rtl { advance - off } else { off }, g.angle, Some(g))
    } else if let Some(g) = glyphs.iter().max_by_key(|g| g.byte + g.len) {
        (g.origin + dir(g.angle) * if g.rtl { 0.0 } else { g.advance }, g.angle, Some(g))
    } else {
        (layout.physical_point(Point::new(line.x0, line.baseline)), if layout.vertical { std::f64::consts::FRAC_PI_2 } else { 0.0 }, None)
    };
    if let Some((_, top, bottom)) =
        glyph.filter(|g| g.warichu.is_some() && !layout.on_path).and_then(|g| block_band(&warichu_rows(layout, line), line, g))
    {
        let x = layout.logical_point(pos).x;
        return (layout.physical_point(Point::new(x, top)), layout.physical_point(Point::new(x, bottom)));
    }
    // Up vector in y-down space, rotated with the baseline.
    let d = dir(angle);
    let up = Vec2::new(d.y, -d.x);
    (pos + up * line.ascent, pos - up * line.descent)
}

/// At a bidirectional run boundary in horizontal type, on a path too, the logical insertion offset has two
/// physical positions.
/// Returns the alternate segment at the preceding cluster's trailing edge, and the direction of the
/// primary caret (the following cluster). Ordinary caret hit testing and navigation keep using
/// [`caret_position`]. A wrap, a ligature interior, or two coincident edges has no alternate caret,
/// nor has a boundary next to a letter hidden before the start of its path.
/// On a path the segment is turned along the path at the preceding cluster.
pub fn alternate_caret_position(layout: &TextLayout, byte: usize) -> Option<(Point, Point, bool)> {
    if layout.vertical {
        return None;
    }
    let line = layout.lines.get(layout.line_of(byte))?;
    let glyphs = &layout.glyphs[line.glyph_start..line.glyph_end];
    let after = glyphs.iter().find(|g| g.len > 0 && g.byte == byte)?;
    let before_index = glyphs.iter().position(|g| g.len > 0 && g.byte + g.len == byte)?;
    let before = &glyphs[before_index];
    if after.rtl == before.rtl || after.warichu.is_some() || before.warichu.is_some() {
        return None;
    }
    // A letter hidden before the start of an open path has no edge to stand at.
    let shown = |of: &PositionedGlyph| glyphs.iter().any(|g| g.byte == of.byte && g.len == of.len && !g.off_path);
    if !shown(after) || !shown(before) {
        return None;
    }
    let (pos, angle) = if layout.on_path {
        path_cluster_end(glyphs, before_index, !before.rtl)?
    } else {
        let (left, right) = cluster_extent(layout, glyphs, before_index)?;
        (Point::new(left, before.origin.y) + dir(before.angle) * if before.rtl { 0.0 } else { right - left }, before.angle)
    };
    let d = dir(angle);
    let up = Vec2::new(d.y, -d.x);
    let top = pos + up * line.ascent;
    let bottom = pos - up * line.descent;
    let primary = caret_position(layout, byte);
    // On a path, marks at different angles can share one end only.
    if (primary.0 - top).hypot2() < 1e-12 && (primary.1 - bottom).hypot2() < 1e-12 {
        return None;
    }
    Some((top, bottom, after.rtl))
}

/// Byte offset nearest to the text-space point `p`, without regard to character strokes
/// ([`hit_byte_of`]).
pub fn hit_byte(layout: &TextLayout, p: Point) -> usize {
    hit_byte_with(layout, p, |_| 0.0)
}

/// Byte offset nearest to the text-space point `p` in `t`, laid out as `layout` (for clicking and
/// dragging with the Type tool). Where lines overlap, a letter's stroke, or its fill when that is a
/// gradient reaching past its outline, counts as the letter.
pub fn hit_byte_of(t: &TextObject, layout: &TextLayout, p: Point) -> usize {
    hit_byte_with(layout, p, |run| t.runs.get(run).map_or(0.0, |r| r.style.stroke_outset().max(r.style.fill.contour_outset())))
}

/// [`hit_byte`], with `paint_reach` the distance the paint of a run's characters reaches past them.
fn hit_byte_with(layout: &TextLayout, p: Point, paint_reach: impl Fn(usize) -> f64) -> usize {
    if layout.on_path {
        // The distance from `p` to a glyph's middle, or to one of its inner ligature caret stops
        // when that is nearer (a stop can lie past the glyph's advance).
        let near = |g: &PositionedGlyph| {
            let along = dir(g.angle);
            let mid = (p - (g.origin + along * (g.advance * 0.5))).hypot2();
            (g.stops_along(g.advance).filter(|(b, _)| *b != g.byte && *b != g.byte + g.len))
                .map(|(_, d)| (p - (g.origin + along * if g.rtl { g.advance - d } else { d })).hypot2())
                .fold(mid, f64::min)
        };
        // Glyphs before the start of an open path draw nothing: a click goes to a drawn one when
        // there is one.
        let drawn = layout.glyphs.iter().any(|g| !g.off_path);
        let best = layout.glyphs.iter().enumerate().filter(|(_, g)| !(drawn && g.off_path)).min_by(|(_, a), (_, b)| near(a).total_cmp(&near(b)));
        let Some((i, g)) = best else { return layout.lines.first().map_or(0, |l| l.start) };
        // `first` and `last` are the first and last glyphs of the cluster. A click before the middle of
        // the cluster, measured along the first glyph's direction, goes to the cluster's start. A
        // cluster's glyphs before an open path's start are left out when one of its glyphs is drawn.
        let same = |o: &&PositionedGlyph| o.byte == g.byte && o.len == g.len && !(drawn && o.off_path);
        let first = layout.glyphs[..=i].iter().rev().take_while(same).last().unwrap_or(g);
        let last = layout.glyphs[i..].iter().take_while(same).last().unwrap_or(g);
        let along = dir(first.angle);
        if !g.carets.is_empty() {
            // A ligature: the nearest of its caret stops, measured along it from its logical
            // leading edge in text space, within the span its stops cover.
            let (lo, hi) = g.stops_along(g.advance).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (_, d)| (lo.min(d), hi.max(d)));
            let t = (p - g.origin).dot(along);
            let at = (if g.rtl { g.advance - t } else { t }).max(lo).min(hi);
            return g.stops_along(g.advance).min_by(|a, b| (a.1 - at).abs().total_cmp(&(b.1 - at).abs())).map_or(g.byte, |s| s.0);
        }
        let span = (last.origin + dir(last.angle) * last.advance - first.origin).dot(along);
        return if ((p - first.origin).dot(along) < span * 0.5) != g.rtl { g.byte } else { g.byte + g.len };
    }
    let p = layout.logical_point(p);
    // Nearest line band (vertical distance first, then distance to the line's column).
    let dist = |l: &LineInfo| {
        let dy = if p.y < l.baseline - l.ascent {
            l.baseline - l.ascent - p.y
        } else if p.y > l.baseline + l.descent {
            p.y - l.baseline - l.descent
        } else {
            0.0
        };
        let (a, b) = (l.avail.0.min(l.x0), l.avail.1.max(l.x1));
        let dx = if p.x < a {
            a - p.x
        } else if p.x > b {
            p.x - b
        } else {
            0.0
        };
        // Vertical distance first (to 1/100 pt), then the nearest column.
        ((dy * 100.0).round(), dx)
    };
    // With a tight leading the bands of lines overlap: a click on a letter goes to its line, and one
    // between the letters of a line (on a space) to that line, before the nearest band.
    let lines = layout.lines.iter().enumerate().map(|(li, l)| (li, line_ink_at(layout, li, p, &paint_reach), dist(l)));
    let nearest = lines.min_by(|(_, ink_a, a), (_, ink_b, b)| ink_a.cmp(ink_b).then(a.0.total_cmp(&b.0)).then(a.1.total_cmp(&b.1)));
    nearest.map_or(0, |(li, ..)| byte_near(layout, li, p.x, Some(p.y)))
}

/// What of a line's letters a point is on, nearest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LineInk {
    /// A letter, a ruby letter or an inline graphic.
    Letter,
    /// Between two of these, or on the spaces before the first, at the height of one beside the point.
    Between,
    Outside,
}

/// Where `p` (inline/block coordinates, [`TextLayout::logical_point`]) lies on line `li` of type that
/// is not on a path. A letter counts between the top and the bottom of its ink, and across its ink
/// and its advance, grown by how far the paint of its run reaches past it (`paint_reach`).
fn line_ink_at(layout: &TextLayout, li: usize, p: Point, paint_reach: &impl Fn(usize) -> f64) -> LineInk {
    let Some(line) = layout.lines.get(li) else { return LineInk::Outside };
    let to_logical = |r: Rect| if layout.vertical { layout.line_xf.inverse().transform_rect_bbox(r) } else { r };
    let letter = |g: &PositionedGlyph| {
        let reach = paint_reach(g.run);
        // The box of the outline's points holds the outline: one wholly above or below `p` needs no
        // closer measure.
        let points = (!g.outline.elements().is_empty()).then(|| to_logical(g.outline.control_box()));
        let clear = |b: &Rect| p.y < b.y0 - reach || p.y > b.y1 + reach;
        let plain = g.image.is_none() && g.colour.is_none();
        let ink = match points.filter(clear) {
            Some(b) if plain => b,
            _ => glyph_ink(g).map(to_logical).reduce(|a, b| a.union(b))?,
        };
        let x = layout.logical_point(g.origin).x;
        let (left, right) = (x.min(x + g.advance), x.max(x + g.advance));
        Some(Rect::new(ink.x0.min(left), ink.y0, ink.x1.max(right), ink.y1).inflate(reach, reach))
    };
    if layout.ruby.iter().filter(|g| g.line == li).filter_map(letter).any(|ink| ink.contains(p)) {
        return LineInk::Letter;
    }
    let range = line.glyph_start..line.glyph_end;
    let letters = layout.glyphs[range.clone()].iter().filter_map(letter);
    let inlines = layout.inlines.iter().filter(|i| range.contains(&i.glyph)).map(|i| to_logical(i.bounds));
    // The letters nearest `p` on its left and on its right, and whether one lies above or below it.
    let (mut left, mut right, mut over): (Option<Rect>, Option<Rect>, bool) = (None, None, false);
    for ink in letters.chain(inlines) {
        if ink.contains(p) {
            return LineInk::Letter;
        }
        if ink.x1 <= p.x {
            left = left.filter(|l| l.x1 >= ink.x1).or(Some(ink));
        } else if ink.x0 >= p.x {
            right = right.filter(|r| r.x0 <= ink.x0).or(Some(ink));
        } else {
            over = true;
        }
    }
    let beside = [left, right].into_iter().flatten().any(|ink| (ink.y0..=ink.y1).contains(&p.y));
    if beside && !over && (line.x0..=line.x1).contains(&p.x) { LineInk::Between } else { LineInk::Outside }
}

/// Byte offset nearest to `x` on line `li`.
pub fn byte_in_line(layout: &TextLayout, li: usize, x: f64) -> usize {
    byte_near(layout, li, x, None)
}

/// Byte offset nearest to `x` on line `li`; with `y` (text space, as `x`), a warichu block's caret
/// stops count only on the block line whose baseline is nearest `y`, since the block's lines share
/// one line of text.
fn byte_near(layout: &TextLayout, li: usize, x: f64, y: Option<f64>) -> usize {
    let Some(line) = layout.lines.get(li) else { return 0 };
    let glyphs = &layout.glyphs[line.glyph_start..line.glyph_end];
    // A cluster drawn with several adjacent glyphs (a Devanagari pre-base matra and its consonant,
    // a consonant and its reph) has one caret stop at each end of its glyphs taken together. The
    // tatweels of a kashida have no source length or advance and come after the glyphs of the
    // letter after the kashida in the text; they belong to that letter's cluster. A list marker's
    // glyphs (no source length, an advance) are a cluster of their own. A ligature also has a stop
    // at each of its caret stops.
    let mut clusters: Vec<(f64, f64, &PositionedGlyph)> = Vec::with_capacity(glyphs.len());
    for g in glyphs {
        let left = layout.logical_point(g.origin).x;
        let right = left + g.advance;
        match clusters.last_mut() {
            Some((l, r, c)) if c.byte == g.byte && (c.len == g.len || (g.len == 0 && g.advance == 0.0)) => (*l, *r) = (l.min(left), r.max(right)),
            _ => clusters.push((left, right, g)),
        }
    }
    // Each warichu block's line whose baseline is nearest `y`: the block, the block line
    // ([`PositionedGlyph::warichu_line`]) and its distance, sorted by block.
    let mut rows: Vec<(usize, f64, f64)> = Vec::new();
    if let Some(y) = y {
        for (block, row, baseline) in warichu_rows(layout, line) {
            let d = (baseline - y).abs();
            match rows.last_mut() {
                Some((b, best_row, best)) if *b == block => {
                    if d < *best {
                        (*best_row, *best) = (row, d);
                    }
                }
                _ => rows.push((block, row, d)),
            }
        }
    }
    let on_row = |g: &PositionedGlyph| match (g.warichu, y) {
        (Some(block), Some(_)) => {
            rows.binary_search_by_key(&block, |r| r.0).ok().and_then(|k| rows.get(k)).is_none_or(|(_, row, _)| (g.warichu_line - row).abs() < 1e-9)
        }
        _ => true,
    };
    // A stop of the block line taken wins over a stop of the text around the block at the same
    // place: at the block's start the text before it ends where both of its lines start.
    let nearest = clusters
        .iter()
        .filter(|(_, _, g)| on_row(g))
        .flat_map(|&(left, right, g)| {
            let row = y.is_some() && g.warichu.is_some();
            g.stops_along(right - left).map(move |(b, d)| (if g.rtl { right - d } else { left + d }, b, row))
        })
        .min_by(|a, b| {
            let (da, db) = ((a.0 - x).abs(), (b.0 - x).abs());
            if a.2 != b.2 && (da - db).abs() <= 1e-9 { b.2.cmp(&a.2) } else { da.total_cmp(&db) }
        });
    nearest.map_or(line.start, |(_, byte, _)| byte)
}

/// Caret byte at the end of line `li`: a soft-wrapped line ends before its trailing space so the
/// caret stays on the line.
pub fn line_end(layout: &TextLayout, li: usize) -> usize {
    let Some(line) = layout.lines.get(li) else { return 0 };
    let glyphs = &layout.glyphs[line.glyph_start..line.glyph_end];
    let soft_wrap = layout.lines.get(li + 1).is_some_and(|n| n.start == line.end);
    match glyphs.iter().filter(|g| g.len > 0).max_by_key(|g| g.byte) {
        Some(g) if soft_wrap && g.byte + g.len == line.end => g.byte,
        _ => line.end,
    }
}

/// Caret byte at the start of the line containing `byte` (Home).
pub fn line_home(layout: &TextLayout, byte: usize) -> usize {
    layout.lines.get(layout.line_of(byte)).map_or(0, |l| l.start)
}

/// Caret byte at the end of the line containing `byte` (End).
pub fn line_end_of(layout: &TextLayout, byte: usize) -> usize {
    line_end(layout, layout.line_of(byte))
}

/// Caret x position (text space) of `byte` on line `li`.
fn x_in_line(layout: &TextLayout, li: usize, byte: usize) -> f64 {
    let line = &layout.lines[li];
    let glyphs = &layout.glyphs[line.glyph_start..line.glyph_end];
    if let Some(i) = glyphs.iter().position(|g| g.byte <= byte && g.byte + g.len > byte) {
        let g = &glyphs[i];
        let (left, advance) = cluster_extent(layout, glyphs, i).map_or((layout.logical_point(g.origin).x, g.advance), |(l, r)| (l, r - l));
        let off = g.caret_offset(byte, advance);
        return left + if g.rtl { advance - off } else { off };
    }
    glyphs.iter().max_by_key(|g| g.byte + g.len).map_or(line.x0, |g| layout.logical_point(g.origin).x + if g.rtl { 0.0 } else { g.advance })
}

/// Move the caret `delta` lines up (negative) or down, keeping horizontal position `goal_x`
/// (text space). Moving past the first/last line goes to the start/end of the text.
pub fn caret_vertical(layout: &TextLayout, byte: usize, delta: i32, goal_x: f64) -> usize {
    if layout.lines.is_empty() {
        return byte;
    }
    let li = layout.line_of(byte) as i64 + delta as i64;
    if li < 0 {
        return layout.lines[0].start;
    }
    if li as usize >= layout.lines.len() {
        return layout.lines.last().map_or(byte, |l| l.end);
    }
    byte_in_line(layout, li as usize, goal_x)
}

/// The warichu blocks' lines on line `l`: one entry per block line, as the byte that names its
/// block, its [`PositionedGlyph::warichu_line`] and its baseline across the line in text space,
/// sorted by block and then from the top. Each block's lines are measured from where Character
/// Alignment sets its characters on average, so the characters of a block line share one
/// baseline whatever their own alignment.
fn warichu_rows(layout: &TextLayout, l: &LineInfo) -> Vec<(usize, f64, f64)> {
    let glyphs = layout.glyphs.get(l.glyph_start..l.glyph_end).unwrap_or_default();
    // Where each block is set across the line: its characters' baselines less their block lines,
    // summed, and how many there are.
    let mut sets: Vec<(usize, f64, f64)> =
        glyphs.iter().filter_map(|g| g.warichu.map(|block| (block, layout.logical_point(g.origin).y - g.warichu_line, 1.0))).collect();
    sets.sort_by_key(|s| s.0);
    sets.dedup_by(|next, kept| {
        let same = next.0 == kept.0;
        if same {
            (kept.1, kept.2) = (kept.1 + next.1, kept.2 + next.2);
        }
        same
    });
    let mut rows: Vec<(usize, f64, f64)> = glyphs.iter().filter_map(|g| g.warichu.map(|block| (block, g.warichu_line, 0.0))).collect();
    rows.sort_by(|x, y| x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)));
    rows.dedup_by(|x, y| x.0 == y.0 && (x.1 - y.1).abs() < 1e-9);
    for row in &mut rows {
        let set = sets.binary_search_by_key(&row.0, |s| s.0).ok().and_then(|k| sets.get(k)).map_or(0.0, |s| s.1 / s.2);
        row.2 = set + row.1;
    }
    rows
}

/// The band across line `l` (text space, from the top) of the block line that warichu glyph `g` is
/// on, with that block line's index in its block: out to halfway to the block lines next to it,
/// and to the line's top or bottom past the block's outer lines. `rows` are the line's
/// [`warichu_rows`]. None for a glyph of no block.
fn block_band(rows: &[(usize, f64, f64)], l: &LineInfo, g: &PositionedGlyph) -> Option<(usize, f64, f64)> {
    let block = g.warichu?;
    let lines = rows.get(rows.partition_point(|r| r.0 < block)..rows.partition_point(|r| r.0 <= block)).unwrap_or_default();
    let row = lines.partition_point(|r| r.1 < g.warichu_line - 1e-9);
    let own = lines.get(row).filter(|r| (r.1 - g.warichu_line).abs() < 1e-9)?;
    let top = row.checked_sub(1).and_then(|k| lines.get(k)).map_or(l.baseline - l.ascent, |above| (above.2 + own.2) * 0.5);
    let bottom = lines.get(row + 1).map_or(l.baseline + l.descent, |below| (below.2 + own.2) * 0.5);
    Some((row, top, bottom))
}

/// A glyph of a warichu block line, for [`selection_quads`]: its block and block line, its extent
/// along the line and its band across it (text space), and whether the selection covers it.
struct BlockPiece {
    row: (usize, usize),
    x0: f64,
    x1: f64,
    top: f64,
    bottom: f64,
    selected: bool,
}

/// Highlight quads (text space, clockwise from top-left) covering the selected bytes `a..b`.
pub fn selection_quads(layout: &TextLayout, a: usize, b: usize) -> Vec<[Point; 4]> {
    let (a, b) = (a.min(b), a.max(b));
    let mut out = vec![];
    if a == b {
        return out;
    }
    // The part of glyph `g` that the selection covers, as distances in text space from its left
    // (its start along a path), the smaller first: all of its advance, or the characters of a
    // ligature that are selected. A ligature caret past a shortened advance lies outside it.
    let covered = |g: &PositionedGlyph| {
        if g.len == 0 {
            return (g.advance.min(0.0), g.advance.max(0.0));
        }
        let (fa, fb) = (g.caret_offset(a.max(g.byte), g.advance), g.caret_offset(b.min(g.byte + g.len), g.advance));
        let (f0, f1) = if g.rtl { (g.advance - fb, g.advance - fa) } else { (fa, fb) };
        (f0.min(f1), f0.max(f1))
    };
    // A list marker's glyphs stand for no characters.
    let selected = |i: usize, g: &PositionedGlyph| g.byte < b && g.byte + g.len > a && layout.marker_of(i).is_none();
    let quad = |x0: f64, x1: f64, top: f64, bottom: f64| {
        [Point::new(x0, top), Point::new(x1, top), Point::new(x1, bottom), Point::new(x0, bottom)].map(|q| layout.physical_point(q))
    };
    // The quads over the selected characters of the warichu blocks on line `l`. The block lines
    // share the line of text: each takes the band out to halfway to the block lines next to it,
    // and gets one quad over each run of selected characters drawn side by side on it, over the
    // space a justified block line sets between them too.
    let block_quads = |l: &LineInfo| {
        let rows = warichu_rows(layout, l);
        let mut pieces: Vec<BlockPiece> = Vec::new();
        for (i, g) in layout.glyphs.iter().enumerate().take(l.glyph_end).skip(l.glyph_start) {
            let Some(block) = g.warichu else { continue };
            let Some((row, top, bottom)) = block_band(&rows, l, g) else { continue };
            let x = layout.logical_point(g.origin).x;
            let selected = selected(i, g);
            let (f0, f1) = if selected { covered(g) } else { (0.0, g.advance) };
            pieces.push(BlockPiece { row: (block, row), x0: x + f0, x1: x + f1, top, bottom, selected });
        }
        pieces.sort_by(|p, q| p.row.cmp(&q.row).then(p.x0.total_cmp(&q.x0)));
        let mut quads = Vec::new();
        let mut open: Option<BlockPiece> = None;
        for piece in pieces {
            match &mut open {
                Some(run) if run.row == piece.row && piece.selected => run.x1 = run.x1.max(piece.x1),
                _ => {
                    quads.extend(open.take().map(|run| quad(run.x0, run.x1, run.top, run.bottom)));
                    if piece.selected {
                        open = Some(piece);
                    }
                }
            }
        }
        quads.extend(open.map(|run| quad(run.x0, run.x1, run.top, run.bottom)));
        quads
    };
    if layout.on_path {
        // A list marker's glyphs stand for no characters.
        for g in layout.glyphs.iter().filter(|g| g.byte < b && g.byte + g.len > a && g.len > 0) {
            let li = &layout.lines[0];
            let d = dir(g.angle);
            let up = Vec2::new(d.y, -d.x);
            let (f0, f1) = covered(g);
            let (p0, p1) = (g.origin + d * f0, g.origin + d * f1);
            out.push([p0 + up * li.ascent, p1 + up * li.ascent, p1 - up * li.descent, p0 - up * li.descent]);
        }
        return out;
    }
    if layout.glyphs.iter().any(|g| g.rtl) {
        // The last line whose warichu blocks were highlighted (glyphs come line by line).
        let mut blocks_done = usize::MAX;
        for (_, g) in layout.glyphs.iter().enumerate().filter(|(i, g)| selected(*i, g)) {
            let Some(l) = layout.lines.get(g.line) else { continue };
            if g.warichu.is_some() {
                if blocks_done != g.line {
                    blocks_done = g.line;
                    out.extend(block_quads(l));
                }
                continue;
            }
            let p = layout.logical_point(g.origin);
            let (f0, f1) = covered(g);
            out.push(quad(p.x + f0, p.x + f1, l.baseline - l.ascent, l.baseline + l.descent));
        }
        return out;
    }
    for (li, l) in layout.lines.iter().enumerate() {
        if l.start > b || l.end < a || (l.end == a && l.start < a && layout.lines.get(li + 1).is_some_and(|n| n.start == l.end)) {
            continue;
        }
        // A line with selected characters of a warichu block: each selected glyph outside the
        // blocks is highlighted across the line, and the blocks' characters on their own lines.
        let line_glyphs = || layout.glyphs.iter().enumerate().take(l.glyph_end).skip(l.glyph_start).filter(|(i, g)| selected(*i, g));
        if line_glyphs().any(|(_, g)| g.warichu.is_some()) {
            let (t, bt) = (l.baseline - l.ascent, l.baseline + l.descent);
            for (_, g) in line_glyphs().filter(|(_, g)| g.warichu.is_none()) {
                let p = layout.logical_point(g.origin);
                let (f0, f1) = covered(g);
                out.push(quad(p.x + f0, p.x + f1, t, bt));
            }
            out.extend(block_quads(l));
            if b > l.end {
                // The selection continues past the line: include the line break / trailing space.
                let glyphs = layout.glyphs.get(l.glyph_start..l.glyph_end).unwrap_or_default();
                let last = glyphs.iter().map(|g| layout.logical_point(g.origin).x + g.advance).fold(l.x0, f64::max);
                out.push(quad(last, last.max(l.x1) + (l.ascent + l.descent) * 0.25, t, bt));
            }
            continue;
        }
        // A list marker before the line's first character is not part of the selection.
        let next = layout.markers.partition_point(|m| m.glyphs.start < l.glyph_start);
        let marked = layout.markers.get(next).is_some_and(|m| m.glyphs.start < l.glyph_end);
        let xa = if a <= l.start && !marked { l.x0.min(x_in_line(layout, li, l.start)) } else { x_in_line(layout, li, a.max(l.start)) };
        let mut xb = x_in_line(layout, li, b.min(l.end));
        if b > l.end {
            // The selection continues past the line: include the line break / trailing space.
            let last = layout.glyphs[l.glyph_start..l.glyph_end].last().map_or(l.x1, |g| layout.logical_point(g.origin).x + g.advance);
            xb = last.max(l.x1) + (l.ascent + l.descent) * 0.25;
        }
        // A ligature caret past the ligature's shortened advance stands right of the glyph's end.
        let (xa, xb) = (xa.min(xb), xa.max(xb));
        if xb - xa <= 1e-9 {
            continue;
        }
        let (t, bt) = (l.baseline - l.ascent, l.baseline + l.descent);
        out.push([Point::new(xa, t), Point::new(xb, t), Point::new(xb, bt), Point::new(xa, bt)].map(|p| layout.physical_point(p)));
    }
    out
}

/// Where the glyphs of one cluster, `cluster`, start and end along the path as they are drawn
/// ([`PositionedGlyph::path_at`]). Glyphs without an advance (marks) don't measure the cluster while
/// another one does, as in [`path_cluster_end`]. `None` when the glyphs don't tell.
fn drawn_on_path(cluster: &[PositionedGlyph]) -> Option<(f64, f64)> {
    let mut wide = cluster.iter().filter(|g| g.advance > 1e-9);
    let first = wide.next().or_else(|| cluster.first())?;
    let last = wide.next_back().unwrap_or(first);
    Some((first.path_at?, last.path_at? + last.advance))
}

/// How far along the path the caret in front of the last cluster of `glyphs` counts as standing, for type
/// whose Spacing draws the glyphs closer together or further apart. It is where the caret is drawn, and not
/// before the caret in front of an earlier cluster, which a much wider glyph can be drawn back over: so the
/// caret stops at each character. A cluster after a negative advance does stand before the one in front of it,
/// and so does a right-to-left cluster with a negative advance, whose caret is at the end of that advance.
fn front_on_path(glyphs: &[PositionedGlyph]) -> f64 {
    let (mut furthest, mut goes_back) = (f64::NEG_INFINITY, false);
    for cluster in glyphs.chunk_by(|a, b| a.byte == b.byte && a.len == b.len) {
        let Some((start, end)) = drawn_on_path(cluster) else { continue };
        let rtl = cluster.first().is_some_and(|g| g.rtl);
        let (front, backward) = (if rtl { end } else { start }, end < start);
        furthest = if goes_back || (rtl && backward) { front } else { furthest.max(front) };
        goes_back = backward;
    }
    furthest
}

/// How far along the path the caret for byte `byte` stands among `glyphs`, the line of type on a path:
/// where the glyphs are drawn ([`drawn_on_path`], [`front_on_path`]), or else, from the line's start, the
/// advances of the glyphs before it, and its place in its own cluster
/// ([`PositionedGlyph::caret_offset`]). A cluster drawn with several glyphs is measured whole.
fn place_on_path(glyphs: &[PositionedGlyph], byte: usize) -> f64 {
    let covers = |g: &PositionedGlyph| g.byte <= byte && g.byte + g.len > byte;
    let (i, inside) = if let Some(i) = glyphs.iter().position(covers) {
        (i, true)
    } else if let Some((i, _)) = glyphs.iter().enumerate().max_by_key(|(_, g)| g.byte + g.len) {
        (i, false)
    } else {
        return 0.0;
    };
    let Some((g, (before, after))) = glyphs.get(i).zip(glyphs.split_at_checked(i)) else { return 0.0 };
    let same = |o: &&PositionedGlyph| o.byte == g.byte && o.len == g.len;
    let length = |part: &[PositionedGlyph]| part.iter().map(|g| g.advance).sum::<f64>();
    let (from, to) = (i - before.iter().rev().take_while(same).count(), i + after.iter().take_while(same).count());
    let (Some(line), Some(cluster)) = (glyphs.get(..from), glyphs.get(from..to)) else { return 0.0 };
    let drawn = drawn_on_path(cluster);
    let (start, end) = drawn.unwrap_or_else(|| {
        let start = length(line);
        (start, start + length(cluster))
    });
    let along = if inside { g.caret_offset(byte, end - start) } else { end - start };
    let at = if g.rtl { end - along } else { start + along };
    // No caret of a left-to-right cluster counts as standing before the one in front of it.
    if drawn.is_some() && inside && (byte == g.byte || !g.rtl) { at.max(front_on_path(glyphs.get(..to).unwrap_or_default())) } else { at }
}

/// How far along its line the caret for byte `byte` stands, and its place among the stops there (larger is
/// further right): left-to-right glyphs have their stops in byte order, and right-to-left ones in the reverse
/// order. The place is taken from the glyph of `glyphs`, the line's, that [`caret_position`] puts the caret on.
fn caret_stop(layout: &TextLayout, glyphs: &[PositionedGlyph], byte: usize) -> (f64, f64) {
    let covering = glyphs.iter().find(|g| g.byte <= byte && g.byte + g.len > byte);
    let rtl = covering.or_else(|| glyphs.iter().max_by_key(|g| g.byte + g.len)).is_some_and(|g| g.rtl);
    let along = if layout.on_path { place_on_path(glyphs, byte) } else { layout.logical_point(caret_position(layout, byte).0).x };
    (along, if rtl { -(byte as f64) } else { byte as f64 })
}

/// Whether the caret for byte `a` stands to the right of the one for byte `b`, in the order in which
/// [`caret_horizontal`] goes right through them. On a path, that is further along the path. Of two lines that run
/// left to right, the later one is to the right, and of two that run right to left, the earlier one. The arrows have
/// no such order for two lines that run in opposite directions: there, the caret with the larger x is to the right,
/// and at one x the later one.
pub fn caret_right_of(layout: &TextLayout, a: usize, b: usize) -> bool {
    let (line_a, line_b) = (layout.line_of(a), layout.line_of(b));
    let (Some(la), Some(lb)) = (layout.lines.get(line_a), layout.lines.get(line_b)) else { return false };
    if line_a != line_b && la.rtl == lb.rtl {
        return (line_a > line_b) != la.rtl;
    }
    let stop = |line: &LineInfo, byte| caret_stop(layout, layout.glyphs.get(line.glyph_start..line.glyph_end).unwrap_or_default(), byte);
    let ((xa, place_a), (xb, place_b)) = (stop(la, a), stop(lb, b));
    if (xa - xb).abs() > 1e-6 {
        xa > xb
    } else if line_a == line_b {
        place_a > place_b
    } else {
        a > b
    }
}

/// Move horizontally through visual caret stops; source offsets stay in logical order. On a path,
/// right is the way the path runs, also where that is to the left on the page. Stops at
/// one x (both ends of a cluster drawn with no advance) are visited one at a time in byte order.
/// Going right, the caret takes them in increasing order on left-to-right glyphs and in
/// decreasing order on right-to-left glyphs; going left, it takes them in the reverse order.
pub fn caret_horizontal(layout: &TextLayout, byte: usize, right: bool) -> usize {
    caret_horizontal_filtered(layout, byte, right, |_| true)
}

/// Like [`caret_horizontal`], but exclude glyph stops and line edges inside a grapheme of `text`.
pub fn caret_horizontal_cluster(layout: &TextLayout, text: &str, byte: usize, right: bool) -> usize {
    use unicode_segmentation::GraphemeCursor;
    let valid = |b| text.is_char_boundary(b) && GraphemeCursor::new(b, text.len(), true).is_boundary(text, 0).unwrap_or(false);
    let to = caret_horizontal_filtered(layout, byte, right, valid);
    if to == byte || valid(to) {
        return to;
    }
    // Wrapping can split a grapheme; normalize only the fallback in its logical direction.
    let Some(line) = layout.lines.get(layout.line_of(byte)) else { return byte };
    if right != line.rtl { edit::next_cluster(text, to) } else { edit::prev_cluster(text, to) }
}

fn caret_horizontal_filtered(layout: &TextLayout, byte: usize, right: bool, valid: impl Fn(usize) -> bool) -> usize {
    let li = layout.line_of(byte);
    let Some(line) = layout.lines.get(li) else { return byte };
    let glyphs = layout.glyphs.get(line.glyph_start..line.glyph_end).unwrap_or_default();
    let (x, order) = caret_stop(layout, glyphs, byte);
    let mut stops: Vec<_> = glyphs.iter().flat_map(|g| g.width_stops().map(|(b, _)| b)).collect();
    stops.sort_unstable();
    stops.dedup();
    stops
        .into_iter()
        .filter(|&b| valid(b))
        .filter_map(|b| {
            // Both the distance and the place among stops at one x are counted in the step's direction.
            let (bx, bo) = caret_stop(layout, glyphs, b);
            let (d, o) = if right { (bx - x, bo - order) } else { (x - bx, order - bo) };
            // The end of a soft-wrapped line is measured on the next line: it never wins a tie.
            let o = if layout.line_of(b) == li { o } else { f64::INFINITY };
            if d.abs() <= 1e-6 { (o > 0.0 && o.is_finite()).then_some((0.0, o, b)) } else { (d > 1e-6).then_some((d, o, b)) }
        })
        .min_by(|a, b| if (a.0 - b.0).abs() <= 1e-6 { a.1.total_cmp(&b.1) } else { a.0.total_cmp(&b.0) })
        .map_or_else(
            || {
                if right != line.rtl {
                    layout.lines.get(li + 1).map_or(byte, |next| next.start)
                } else {
                    li.checked_sub(1).and_then(|previous| layout.lines.get(previous)).map_or(byte, |previous| previous.end)
                }
            },
            |(_, _, b)| b,
        )
}

/// Does paragraph `text` run right to left: its `direction`, else (None) from its first strong
/// character (numbers and punctuation don't count)?
pub fn paragraph_is_rtl(text: &str, direction: Option<vectorcraft_doc::ParaDirection>) -> bool {
    layout::is_rtl(layout::para_bidi(text, direction).as_ref(), direction)
}

/// Is the character at byte `at` of paragraph `text` set right to left: its bidi level is odd, with
/// the paragraph's `direction` (None: from its first strong character)?
pub fn char_is_rtl(text: &str, direction: Option<vectorcraft_doc::ParaDirection>, at: usize) -> bool {
    layout::para_bidi(text, direction).is_some_and(|info| info.levels.get(at).is_some_and(|level| level.is_rtl()))
}

/// Text stored in visual order (as PDF content draws it, each glyph where it is drawn), back in
/// logical order: the order of its characters (indices into `visual.chars()`) and whether its
/// paragraph runs right to left; laid out that way, it reads as drawn. `None` when nothing in it is
/// right to left (the order stands).
pub fn logical_order(visual: &str) -> Option<(Vec<usize>, bool)> {
    let bidi = layout::para_bidi(visual, None)?;
    let para = bidi.paragraphs.first()?;
    // Reordering is its own inverse for runs of one direction (the usual case): the visual order
    // of the visual text is its logical order.
    let levels = bidi.reordered_levels_per_char(para, para.range.clone());
    Some((unicode_bidi::BidiInfo::reorder_visual(&levels), para.level.is_rtl()))
}

/// The order the characters of paragraph `text` are drawn in from left to right on one line (indices into
/// `text.chars()`), with the paragraph's `direction` (None: from its first strong character).
pub fn drawn_order(text: &str, direction: Option<vectorcraft_doc::ParaDirection>) -> Vec<usize> {
    let bidi = layout::para_bidi(text, direction);
    let Some((bidi, para)) = bidi.as_ref().and_then(|bidi| Some((bidi, bidi.paragraphs.first()?))) else {
        return (0..text.chars().count()).collect();
    };
    unicode_bidi::BidiInfo::reorder_visual(&bidi.reordered_levels_per_char(para, para.range.clone()))
}

/// The character that Unicode pairs with `c` as its mirror image, such as `)` with `(`: the shaper draws
/// `c` with that one's glyph where it is set right to left and the font has it. `None` for a character
/// without such a pair.
pub fn mirrored_char(c: char) -> Option<char> {
    // `get_mirrored` finds the first character of every pair, and of some pairs, such as `≤` and `≥`, not the
    // second one. Each pair is kept both ways here. They are all in the Basic Multilingual Plane.
    static MIRRORED: std::sync::LazyLock<std::collections::HashMap<char, char>> = std::sync::LazyLock::new(|| {
        let pairs = ('\0'..='\u{FFFF}').filter_map(|c| Some((c, unicode_bidi_mirroring::get_mirrored(c)?)));
        pairs.flat_map(|(c, mirror)| [(c, mirror), (mirror, c)]).collect()
    });
    MIRRORED.get(&c).copied()
}

/// Whether layout treats this character as a space it can leave out at the end of a line.
pub fn is_line_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{3000}' | '\u{2002}'..='\u{200B}')
}

/// Which characters of paragraph `text` are set right to left, with the paragraph's `direction` (None: from
/// its first strong character). A bracket set right to left is drawn as its mirror. Returns an empty vector
/// when nothing in the text needs right-to-left handling. Otherwise returns one value per character, which
/// can all be false.
pub fn set_right_to_left(text: &str, direction: Option<vectorcraft_doc::ParaDirection>) -> Vec<bool> {
    let Some(bidi) = layout::para_bidi(text, direction) else { return vec![] };
    let Some(para) = bidi.paragraphs.first() else { return vec![] };
    bidi.reordered_levels_per_char(para, para.range.clone()).iter().map(|level| level.is_rtl()).collect()
}

/// A line stored in visual order, put in logical order ([`reading_order`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadingOrder {
    /// The order of its units: indices into those of the visual line.
    pub order: Vec<usize>,
    /// Its paragraph runs right to left.
    pub right_to_left: bool,
    /// For each unit of the visual line, whether it is set right to left.
    pub turned: Vec<bool>,
}

/// [`logical_order`] for a whole line of `units`, from the left: characters, or texts that are in logical
/// order already and move whole. Its paragraph runs in the direction that draws the units in the order they
/// came in. Where both do, or neither, that is the direction of its first strong character, except that a line
/// both draw, with left-to-right text on the left and right-to-left text on the right, runs right to left when
/// it has more right-to-left letters than others. `None` when no unit is right to left.
pub fn reading_order<S: AsRef<str>>(units: &[S]) -> Option<ReadingOrder> {
    use vectorcraft_doc::ParaDirection::{LeftToRight, RightToLeft};
    // An empty unit orders like a space.
    let chars: Vec<char> = units.iter().map(|unit| direction_char(unit.as_ref()).unwrap_or(' ')).collect();
    let visual: String = chars.iter().collect();
    // Next to letters, digits and the space at the end of a unit may go another way in a paragraph of the
    // other direction. A bracket set right to left is typed as its mirror, and pairs with others as that one.
    let typed = |unit: &str, turned: bool| {
        let mut chars = unit.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if turned => mirrored_char(c).unwrap_or(c).to_string(),
            _ => unit.to_string(),
        }
    };
    let draws = |read: &ReadingOrder| {
        let mut text = String::new();
        let mut placed: Vec<Vec<usize>> = vec![vec![]; units.len()];
        let mut start = 0;
        for &i in &read.order {
            let (Some(unit), Some(placed)) = (units.get(i), placed.get_mut(i)) else { return false };
            *placed = drawn_order(unit.as_ref(), None).into_iter().map(|at| start + at).collect();
            start += unit.as_ref().chars().count();
            text.push_str(&typed(unit.as_ref(), read.turned.get(i) == Some(&true)));
        }
        drawn_order(&text, Some(if read.right_to_left { RightToLeft } else { LeftToRight })) == placed.concat()
    };
    let first = reading_order_in(&visual, None)?;
    let turn = (starts_left_and_ends_right(&visual) && mostly_right_to_left(units)) || !draws(&first);
    let other = if first.right_to_left { LeftToRight } else { RightToLeft };
    let turned = if turn { reading_order_in(&visual, Some(other)).filter(draws) } else { None };
    Some(turned.unwrap_or(first))
}

/// Is the first strong character of `visual` left to right and its last right to left?
fn starts_left_and_ends_right(visual: &str) -> bool {
    use unicode_bidi::BidiClass::{AL, L, R};
    let mut strong = visual.chars().map(unicode_bidi::bidi_class).filter(|class| matches!(class, L | R | AL));
    strong.next() == Some(L) && matches!(strong.next_back(), Some(R | AL))
}

/// Do `units` have more right-to-left letters than left-to-right ones?
fn mostly_right_to_left<S: AsRef<str>>(units: &[S]) -> bool {
    use unicode_bidi::BidiClass::{AL, L, R};
    let (mut left, mut right) = (0usize, 0usize);
    for class in units.iter().flat_map(|unit| unit.as_ref().chars()).map(unicode_bidi::bidi_class) {
        match class {
            L => left += 1,
            R | AL => right += 1,
            _ => {}
        }
    }
    right > left
}

/// [`reading_order`] in a paragraph of `direction` (None: from its first strong character).
fn reading_order_in(visual: &str, direction: Option<vectorcraft_doc::ParaDirection>) -> Option<ReadingOrder> {
    let bidi = layout::para_bidi(visual, direction)?;
    let para = bidi.paragraphs.first()?;
    let levels = bidi.reordered_levels_per_char(para, para.range.clone());
    Some(ReadingOrder {
        order: unicode_bidi::BidiInfo::reorder_visual(&levels),
        right_to_left: para.level.is_rtl(),
        turned: levels.iter().map(|level| level.is_rtl()).collect(),
    })
}

/// The character that tells how `text`, set as one unit, orders with the text around it: its first
/// strong character, else its first digit, else its first character. A line break counts as a space.
fn direction_char(text: &str) -> Option<char> {
    use unicode_bidi::{BidiClass, bidi_class};
    let of = |wanted: &[BidiClass]| text.chars().find(|c| wanted.contains(&bidi_class(*c)));
    of(&[BidiClass::L, BidiClass::R, BidiClass::AL])
        .or_else(|| of(&[BidiClass::EN, BidiClass::AN]))
        .or_else(|| text.chars().next())
        .map(|c| if bidi_class(c) == BidiClass::B { ' ' } else { c })
}

/// Is `c` of a script whose letters join, so that a font has several forms of it?
pub fn joins_letters(c: char) -> bool {
    use unicode_script::UnicodeScript;
    shape::joins(c.script())
}

/// Can type with `c` in it look another way in a Standard composer than in the Middle Eastern & South
/// Asian one that breaks lines as it does? It can with a character of a script that the Standard
/// composers leave unshaped, and with one that starts right-to-left order.
pub fn standard_composer_differs(c: char) -> bool {
    use unicode_script::UnicodeScript;
    shape::is_complex_script(c.script()) || layout::starts_bidi(c)
}

/// The glyphs `face` draws `c` with. In a script whose letters join, these are the ones it has alone and
/// joined to a letter before it, after it or on both sides, each part of a letter that the font draws in
/// parts included. The face must be from the global font database. Empty when the face lacks the character.
pub fn letter_forms(face: &FontFace, c: char) -> Vec<u32> {
    let nominal = face.glyph_for(c);
    if nominal == 0 {
        return vec![];
    }
    let mut forms = vec![nominal];
    if !joins_letters(c) {
        return forms;
    }
    let style = vectorcraft_doc::CharStyle {
        font_family: face.family.clone(),
        font_style: face.style.clone(),
        font_version: Some(face.version.clone()),
        ..Default::default()
    };
    let mut seen = std::collections::HashSet::from([nominal]);
    for (before, after) in [("", ""), ("", "\u{200D}"), ("\u{200D}", "\u{200D}"), ("\u{200D}", "")] {
        let laid = layout(FontDb::global(), &TextObject::point(Point::ORIGIN, &format!("{before}{c}{after}"), style.clone()));
        // A font without the joiner draws it as an empty glyph.
        let drawn = |glyph: &PositionedGlyph| glyph.font_id == face.id() && glyph.gid != 0 && !glyph.outline.elements().is_empty();
        for glyph in laid.glyphs.iter().filter(|glyph| drawn(glyph)) {
            if seen.insert(glyph.gid) {
                forms.push(glyph.gid);
            }
        }
    }
    forms
}

/// Line metrics of the font at `index` of `data`, at its default axis settings, in font units:
/// (units per em, ascent, descent (negative below the baseline), line gap). egui builds its text
/// rows from these values. `None` if the font can't be read.
pub fn line_metrics(data: &[u8], index: u32) -> Option<(f32, f32, f32, f32)> {
    use skrifa::MetadataProvider;
    let f = skrifa::FontRef::from_index(data, index).ok()?;
    let m = f.metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default());
    Some((f32::from(m.units_per_em.max(1)), m.ascent, m.descent, m.leading))
}

#[cfg(test)]
#[path = "../build/language_names.rs"]
mod language_names_build;
#[cfg(test)]
mod tests;
#[cfg(test)]
#[path = "../build/web_fonts.rs"]
mod web_fonts_build;
