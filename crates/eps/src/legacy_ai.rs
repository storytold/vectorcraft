//! Legacy `.ai`, version 7: the PostScript-form Illustrator format, written so that apps that read
//! it get the document's layers, groups, compound paths and clipping groups as editable objects (a
//! PDF-compatible `.ai` without Illustrator's undocumented editing data opens in them as one
//! clipped group per page).
//!
//! The writer follows the published Adobe Illustrator File Format Specification, version 7.0
//! (23 February 1998), listed by PRONOM at
//! https://www.nationalarchives.gov.uk/PRONOM/fmt/423 (its specification link:
//! http://mercator.elte.hu/~saman/hu/okt/AI7FileFormat.pdf). The specification swaps the meanings
//! of `TV` and `Tv` compared with the files. The writer uses the operators as the files do.
//! Section numbers below are from the specification. This writer emits:
//!
//! - Header comments (§2.1): `%%BoundingBox` (the one it requires), `%%CreationDate: (date)
//!   (time)`, custom (spot) colours, `%AI5_FileFormat 3` (version 7.0, Table 2), the artboard as
//!   `%AI5_ArtSize` and an empty `%AI3_TemplateBox` at its centre, which puts the ruler origin at
//!   its bottom-left corner (§2.2), `%AI5_NumLayers`.
//! - Setup (§3): `n Bn`, then each gradient: `%AI5_BeginGradient: (name)`, `(name) type n Bd`,
//!   `[`, its stops (`colorSpec colorStyle midPoint rampPoint %_Bs`), listed from the last for a
//!   linear gradient and listed from the first for a radial one, `BD`, `%AI5_EndGradient`.
//! - Layers (§9): `%AI5_BeginLayer`, `visible preview enabled printing dimmed 0 colorIndex r g b
//!   Lb`, `(name) Ln`, the art, `LB`, `%AI5_EndLayer--`.
//! - Groups `u` … `U`, clipping groups `q` … `Q` with the clipping path painted `h W n` (§5.6),
//!   compound paths `*u` … `*U` (§5.3.5), locked objects `1 A` (§5.1).
//! - Paths (§5.3): `m`, `l`/`L`, `c`/`C` (lower case: the new point is smooth, upper case: a
//!   corner), painted `N n F f S s B b` (lower case closes first); guides `(N) *` before and after
//!   the path (§6); fill rule `XR`; overprint `O`/`R`; stroke `w J j M d`.
//! - Colours (§5.4): `g`/`G` (grey), `k`/`K` (CMYK), `Xa`/`XA` (`r g b`), `x`/`X` (a spot colour
//!   at a tint), `Xx`/`XX` (one that an RGB document writes in RGB, `r g b (name) tint 1`).
//!   Gradient fills (§3.5.3): the path, `Bb`, a radial's highlight `x y angle fraction
//!   Bh` (`0 0 0 0 Bh` at the center, §3.5.5, §3.5.6), `1 (name) x y angle length 1 0 0 1 0 0 Bg`,
//!   `f` (or `F`), and `0 BB`, or `2 BB` (`1 BB` open) to stroke it too.
//! - Images (§8.1, §8.4): `%AI5_File:`, `%AI5_BeginRaster`,
//!   `[ a b c d tx ty ] 0 0 w h w h 8 3 0 0 0 0 XI`, the RGB samples in hex on comment lines of 60
//!   digits, `%AI5_EndRaster`, then a line `F` that §8.4's examples do not show.
//! - Type (§15): point type, area type and type on a path as text objects, `type To`, `a b c d tx
//!   ty startPt Tp` (the text matrix; the frame or path in art space between it and `TP`), each
//!   run's paint style, `Tr` (fill, stroke, both or neither), `/_font size ascent descent Tf`,
//!   `Ts Tz Tt TA Tl Ta Ti` and its characters `(…) Tx` (`\r` ends a paragraph), with manual
//!   kerning as `0 value Tk` after each character that has it and before a paragraph's first
//!   character that has space before it (§15.4.6.1) and soft hyphens as `T+` (§15.4.10.1), `TO`. Standard
//!   Vertical Roman Alignment is written as `0 TV` where it turns on and `1 TV` where it turns off.
//!   A text object with the mark on some characters also writes `1 TV` before characters without it
//!   that come first.
//!   Tate-chu-yoko in horizontal type is written as a Kumi block recorded for later use, `1 TY` …
//!   `0 TY` (§15.3.4). A file whose type has neither mark has neither operator.
//!   A paragraph's Force burasagari (binding punctuation)
//!   and Kurikaeshi Moji Shori (the repeat character) are written as `0` to `3 Tg` (§15.3.4) where
//!   they change, and not for a file whose type has neither. A paragraph's letter spacing (`TC`) and
//!   word spacing (`TW`, §15.4.7.1), Roman Hanging Punctuation (`Tq`, §15.3.2), hyphenation (`Th`) and
//!   tab stops (`Xb`, `Xe`, `XB`, §22.6), and the language of characters (`%_ languageID XL`, §13), are
//!   written where they change too. Only the
//!   revisable form is written: readers lay the type out again (§15.1). Fonts are named by their
//!   PostScript names in `%%DocumentFonts` and `%%IncludeFont` (§3.1) and re-encoded to
//!   Windows-1252 (`TE`, then `%AI3_BeginEncoding: _name name`, `TZ`, §3.3), the 8-bit encoding
//!   strings are in. A run with a character outside Windows-1252 is set in the font's Japanese form,
//!   `name-83pv-RKSJ-H` (§15.4.12), with its strings in that encoding
//!   (<https://github.com/adobe-type-tools/cmap-resources>); a character that encoding lacks and
//!   Windows-1252 has (é, €) is set in the font's Windows-1252 form.
//! - Graphs (§17): a graph whose records VectorCraft's reader reads back as the same graph
//!   (`crate::ai_graph`) as `%_Gs`, its functional records, its group with each series' group
//!   followed by `%_2 column 0 0 Go`, and `%_GS`. The column and marker designs it uses are pattern
//!   definitions in the setup (§3.4), `%AI3_BeginPattern: (name)`, `(name) llx lly urx ury [`,
//!   `(colors) @ (path) &` for each object, `] E`, `%AI3_EndPattern`. When the definitions would take
//!   the file past the objects the reader reads, the graphs with designs are written as their art.
//!
//! The format has one artboard, no transparency, sublayers, object names, hidden objects (only
//! layers hide), live effects, symbols or appearances with several fills and strokes. Callers write
//! one file per artboard and expand appearances first. The writer applies the live geometry effects
//! and color adjustments that are left, in the art of symbols, live objects and pattern tiles too, but
//! not in that of placed documents. The rest is written as the format can hold it, each loss a
//! warning: transparent objects are written opaque, sublayers become groups,
//! live objects and symbols their art, other graphs their art, brushed strokes a group of their
//! brush's art, other strokes a plain line can't draw their outlines, pattern fills their tiles
//! clipped to the shape, freeform gradients their average color, elliptical radial gradients
//! circular (the gradient matrix is relative to a canvas the specification doesn't size),
//! transparent image pixels over white. Hidden objects go to a hidden layer of
//! their own above their layer, are left out or show, as [`HiddenObjects`] says (in a hidden
//! layer they stay where they are). Type that text strings can't hold (characters outside
//! Windows-1252 and the Japanese encoding, Japanese characters in a font without kana or without their glyphs,
//! vertical type, ruby, inline graphics, gradient or pattern fills) is written as its
//! outlines, and so is type with rotated characters (a text object has no character rotation), and
//! all type with [`LegacyAiOptions::outline_text`]. Layer, spot color and gradient
//! names and the title are written in Windows-1252 too, and a character outside it is written as
//! `?`. Two spot colors or two gradients whose names become the same that way are numbered (`? 2`).
//!
//! The prolog is a procedure set of the writer's own ([`PROLOG`]) that gives the operators their
//! meaning in PostScript, so the file also prints and previews as a PostScript program (its
//! gradients flat, without its type, which apps that read the format draw).

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Shape, SubPath, Vec2};
use vectorcraft_color::cms::Cms;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, Paint, Swatch};
use vectorcraft_doc::{
    Appearance, AppearanceItem, AreaOptions, CharAlign, CharPosition, CharStyle, ColorMode, CompositeFont, Document, FillLayer, GlyphForm, ImageBlob,
    LeadingModel, Node, NodeId, NodeKind, ParaDirection, ParaStyle, PathAlign, PathEffect, StrokeLayer, Symbol, SymbolBoxes, SymbolIndex, TextKind,
    TextObject, TextRun,
};
use vectorcraft_effects::stroke;

use crate::ai_editing::walk_placed;
use crate::import::{JAPANESE, japanese_code, with_selectors};
use crate::object_data::{NOT_IN_LEGACY_FILES, keeps_data};
use crate::{ai_ops, latin, ps};

mod encoding;
mod prolog;
mod writer;

pub(crate) use encoding::font_line;
use encoding::{gradient_def, latin_string};
#[cfg(test)]
use encoding::{rotated, writable};
use prolog::{PROLOG, PS_HEADER, fonts};
use vectorcraft_eps_read::legacy_ai::PROCSET;
use writer::Writer;

/// How deep symbols and live objects may nest in one another (deeper art is left out). Groups and
/// layers need no limit of their own: a document is never deeper than
/// [`vectorcraft_doc::MAX_DEPTH`].
const MAX_NEST: u32 = 8;
/// Largest image written (pixels).
const MAX_IMAGE_PIXELS: u64 = 1 << 26;
/// Hex digits on a line of image data (§8.4).
const HEX_LINE: usize = 60;

pub const SUBLAYERS: &str = "sublayers are written as groups in their top-level layer (legacy .ai files have no sublayers)";
pub const TYPE: &str = "type a legacy .ai can't hold as text (characters outside Windows Latin-1 and its Japanese encoding, Japanese characters in a font without kana or without their glyphs, vertical type, ruby, inline graphics, gradient or pattern fills) is written as outlines";
pub const ROTATED_TYPE: &str = "type with rotated characters is written as outlines, which keep the rotation, and is no longer editable text (legacy .ai text can't rotate characters)";
pub const TYPE_ATTRIBUTES: &str = "type attributes legacy .ai files don't have (character fill and stroke opacity, underline, strikethrough, optical kerning, small caps, superscript and subscript, Insert Aki, tsume, Character Alignment, OpenType features, alternate glyphs and East Asian glyph forms, Variable Font settings, optical margin alignment, System Layout, fractional widths off, area type options, type on a path's effect, alignment and spacing, an end bracket short of the path's end, subpaths after the first in an area type frame or a type path, space after paragraphs, tab leaders, decimal tabs aligned on a character other than a period, tab stops at the position of another, listed out of order, outside 0 to 100,000 pt or past 1,024 in a paragraph, a distance between default tab stops other than a half inch, glyph scaling, single word justification, hyphenation options other than the letters before and after a hyphen and the hyphen limit, word spacing, letter spacing and hyphenation values outside the ranges VectorCraft sets, languages other than the format's twelve hyphenation languages, bulleted and numbered lists, top-to-top leading, and in Japanese type Proportional Metrics, mojikumi, kinsoku and Regular burasagari settings) are left out";
pub const STORY_TABS: &str = "a text object whose paragraphs differ has more than 1,048,576 tab stops: the file has them all, but when it is opened, a paragraph whose tab stops would pass that limit has the default tab stops in place of all of its own";
pub const DYNAMIC_TEXT: &str = "Dynamic Text is written as the sizes and word spacing the type is drawn at (legacy .ai files don't have it)";
pub const HIDDEN: &str = "hidden objects are left out (hidden layers are kept, hidden)";
pub const HIDDEN_LAYER: &str = "hidden objects are moved to a hidden layer above their own (legacy .ai files can hide only layers)";
pub const HIDDEN_SHOWN: &str = "hidden objects are written visible (legacy .ai files can hide only layers)";
pub const TRANSPARENCY: &str = "transparency (opacity, blending modes, opacity masks) is written opaque: legacy .ai files have none";
pub const LAYER_NAME: &str = "characters outside Windows Latin-1 in layer names are written as ? (legacy .ai files can't hold them)";
pub const TITLE_AND_COLOR_NAMES: &str =
    "characters outside Windows Latin-1 in the title and in spot color and gradient names are written as ? (legacy .ai files can't hold them)";
pub const NAMES: &str = "object names are left out (legacy .ai files name only layers)";
const PATTERNS: &str = "pattern fills are written as their tiles, clipped to the shape";
const TILES_KNOCK_OUT: &str = "some objects in overprinting pattern tiles knock out, including objects over another color, images, live art and art that can blend with what is below the fill. Overprint settings are kept for the art of tiles of more than 512 fills, strokes and runs of type";
const FREEFORM: &str = "freeform gradients are written as their average colour";
const CONIC: &str = "conic gradients are written as solid wedges clipped to the shape (legacy .ai files have no conic gradient)";
const DIAMOND: &str = "diamond gradients are written as four linear gradients clipped to the shape (legacy .ai files have no diamond gradient)";
const SPREAD: &str = "gradients that repeat or reflect are written with their stops repeated across the shape (legacy .ai gradients only pad)";
const SPREAD_CAPPED: &str = "gradients that repeat or reflect are written with at most 256 stops; they pad past those";
const MIDPOINTS: &str = "Straight midpoints between a spot color and another ink, and those that would take a gradient past 256 stops, are written as midpoints, which legacy .ai files mix along a smooth curve";
const HUE_STOPS: &str = "gradients mixed around the hue wheel are written in process colors, with the colors between their stops as stops of their own (at most 256; legacy .ai gradients mix their stops' colors directly)";
const PERCEPTUAL_STOPS: &str = "Perceptual gradients are written in process colors, with the colors between their stops as stops of their own (at most 256; legacy .ai gradients mix their stops' colors directly)";
const STOP_MIXES: &str = "gradient stops that mix a spot ink with process inks are written in process colors as they look, without their spot ink (a legacy .ai gradient stop holds a spot ink or a process color)";
const MIXES_PAST_LIMIT: &str =
    "gradients omit the stops that show spot inks printed over each other when adding all of them would exceed the 256-stop limit";
/// Wedges a conic gradient is written as: one a degree.
const CONIC_WEDGES: usize = 360;
const STROKES: &str = "strokes a plain line can't draw (inside or outside the path, variable width, complex dash patterns, gradients, brushes, arrowheads, characters of stretched or sheared type) are written as filled outlines";
const TYPE_STROKES: &str = "strokes on the characters of stretched or sheared type that are too complex or too thin to outline are written as thick in every direction, and, where they still can't be outlined, as plain lines of one color, centered on the characters' edges and solid if their dash pattern is too complex";
const IMAGE_ALPHA: &str = "transparent image pixels are written over white";
const IMAGE_INK: &str = "colorized images other than black-and-white masks are written in RGB, without their spot color or overprint";
/// The warning for symbols and live objects written as their art. A caller that puts the art of a
/// symbol in the document before writing it gives the warning itself.
pub const LIVE: &str = "symbols, blends, envelopes, meshes, repeats, placed documents, intertwines and distorted images are written as their art";
const RASTER_FX: &str = "raster effects (shadows, glows, blurs, feathering) that are not written as images, such as those on art in blends, envelopes and repeats, are left out";
const TEMPLATE_BETWEEN: &str = "the effects, fills and strokes of a layer, group or symbol instance are left out where the art of a template layer in it can't be kept apart from its other art";
const DEEP_DISTORTED: &str =
    "images changed by Perspective Distort or Free Distort nested 8 deep in symbols and live objects are written as the nearest parallelogram";
const DEEP_ART: &str = "art more than 8 deep in symbols and live objects is left out";
const GRAPHS: &str = "graphs are written as their art, without their data or settings";
const SERIES_PAINT: &str = "some fills or strokes kept for graph series, gradients and patterns among them, are left out of the graph's records, where the drawn art keeps those it shows";
const SERIES_PATTERNS: &str = "the patterns of graph series print in one color on PostScript devices";
/// The warning for an image left out because it can't be decoded: the note raster exports give
/// (`vectorcraft-engine`'s `rasterfx::undecoded_warning`).
const UNDECODED: &str = "an image couldn't be decoded and is missing from the picture";
const LARGE_IMAGE: &str = "an image that is empty or too large for legacy .ai was left out";
const ELLIPTICAL: &str = "elliptical radial gradients are written circular";

/// What to write in the header, and how to write what the format can't hold.
#[derive(Clone, Debug, Default)]
pub struct LegacyAiOptions {
    /// `%%Title`.
    pub title: String,
    /// `%%CreationDate`, Unix seconds.
    pub created: Option<i64>,
    /// Where hidden objects go (the format hides only layers).
    pub hidden: HiddenObjects,
    /// Type as its glyphs' outlines, not text objects.
    pub outline_text: bool,
}

/// What a legacy `.ai` does with hidden objects, which the format can't mark hidden (only layers).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HiddenObjects {
    /// Each layer's hidden objects in a hidden layer of their own, just above it (they leave
    /// their groups).
    #[default]
    Layer,
    /// Left out.
    Omit,
    /// Written where they are, visible.
    Visible,
}

/// The file and what it couldn't hold.
#[derive(Clone, Debug, Default)]
pub struct LegacyAiOutput {
    pub bytes: Vec<u8>,
    pub warnings: Vec<String>,
    /// Notes on what the options asked for: hidden objects left out or written visible.
    pub setting_notes: Vec<String>,
    /// How the type was written.
    pub written_type: vectorcraft_text::WrittenType,
}

/// Whether image node `n` of `doc` is written as a 1-bit image mask in its colorize color
/// (ImageMask 1, §8.1) that draws as the document does: it is colorized with a solid color and is
/// not opaque ([`Node::colorize_opaque`]), its
/// pixels take the color and are all black or white (or clear), it has no opacity mask turned on,
/// and it has no more pixels than the writer writes. Such an image keeps its clear pixels in the file.
pub fn writes_image_mask(doc: &Document, n: &Node) -> bool {
    let NodeKind::Image(im) = &n.kind else { return false };
    // The size from the file's header, before any pixels are decoded.
    let fits =
        |bytes: &[u8]| vectorcraft_doc::header_size(bytes).is_some_and(|(w, h)| w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MAX_IMAGE_PIXELS);
    matches!(n.extras().colorize.as_deref(), Some(Paint::Solid { .. }))
        && !n.colorize_opaque()
        && !n.extras().mask.as_ref().is_some_and(|m| !m.disabled)
        && doc
            .image_blob(&doc.shown_image(n, im))
            .is_some_and(|b| b.takes_colorize() && fits(&b.bytes) && b.coverage().is_some_and(|(_, _, c)| c.iter().all(|&v| v == 0 || v == 255)))
}

/// Can the whole selection go on the Windows clipboard as editable paths? Section 20 of
/// [the v7 specification](https://13thmonkey.org/documentation/fonts/AI7FileFormat.pdf#page=120)
/// calls for a complete ASCII file. Unlike Save, Copy must not
/// rasterize, expand, or drop part of the selection to make this optional format.
pub fn can_copy_legacy_paths(nodes: &[Node], swatches: &[Swatch]) -> bool {
    // Match Writer::ink: only a solid spot's name is written. A process Lab
    // colour would become RGB, and Registration would lose its all-plates meaning.
    fn keeps_ink(paint: &Paint, swatches: &[Swatch]) -> bool {
        let Paint::Solid { color, swatch, .. } = paint else { return false };
        if paint.is_registration() {
            return false;
        }
        if let Some(name) = swatch
            && let Some(sw) = swatches.iter().find(|sw| sw.name == *name)
            && sw.spot
            && sw.paint.color().is_some()
        {
            return name.chars().all(|c| latin::encode(c).is_some());
        }
        !matches!(color, Color::Lab { .. })
    }

    // Bound the extra work before allocating the file. A simple appearance writes
    // each anchor once. Charge for the object's header and style too.
    const MAX_ANCHORS: usize = 1 << 19;
    fn supported(n: &Node, depth: usize, budget: &mut usize, swatches: &[Swatch]) -> bool {
        let Some(left) = budget.checked_sub(4 + n.appearance.items.len()) else { return false };
        *budget = left;
        if depth > vectorcraft_doc::MAX_DEPTH
            || !n.visible
            || n.opacity != 1.0
            || n.blend != BlendMode::Normal
            || n.extras().mask.is_some()
            || n.extras().graph.is_some()
            || n.extras().perspective.is_some()
            || n.extras().mounted_stroke_path.is_some()
            || !n.appearance.effects.is_empty()
        {
            return false;
        }
        let mut pen = None;
        let mut fill = false;
        for item in n.appearance.items.iter().filter(|i| i.visible() && !i.paint().is_none()) {
            if item.opacity() != 1.0 || item.blend() != BlendMode::Normal || !item.effects().is_empty() || !keeps_ink(item.paint(), swatches) {
                return false;
            }
            match item {
                AppearanceItem::Fill(_) if pen.is_none() && !fill => fill = true,
                AppearanceItem::Stroke(s) if pen.is_none() && s.width.is_finite() && s.width > 0.0 && encoding::direct_stroke(s) => pen = Some(s),
                _ => return false,
            }
        }
        let supported_geometry = match &n.kind {
            NodeKind::Path { path, guide: false, .. } => {
                let Some(left) = budget.checked_sub(path.anchor_count()) else { return false };
                *budget = left;
                !path.is_empty()
                    && path
                        .subpaths
                        .iter()
                        .all(|sp| sp.anchors.len() >= 2 && sp.anchors.iter().all(|a| a.p.is_finite() && a.h_in.is_finite() && a.h_out.is_finite()))
            }
            NodeKind::Compound { children, .. } => {
                !children.is_empty() && children.iter().all(|c| matches!(c.kind, NodeKind::Path { .. }) && supported(c, depth + 1, budget, swatches))
            }
            NodeKind::Group { children, clip: false } => {
                !n.is_compound_shape()
                    && !fill
                    && pen.is_none()
                    && !children.is_empty()
                    && children.iter().all(|c| supported(c, depth + 1, budget, swatches))
            }
            _ => false,
        };
        // Check the whole stroke (including a compound path's members) only once
        // its geometry has passed the budget. A plain line cannot encode a trim.
        supported_geometry
            && pen.is_none_or(|s| !stroke::trims_inner_lobes() || n.stroke_path().is_some_and(|path| !stroke::loses_inner_lobe(&path, s)))
    }

    let mut budget = MAX_ANCHORS;
    // One layer encloses all the copied objects.
    !nodes.is_empty() && nodes.iter().all(|n| supported(n, 2, &mut budget, swatches))
}

impl LegacyAiOutput {
    /// Copy transfers paths, not the names and data of their objects. Any other loss disqualifies
    /// the entire alternate format. Leave the other clipboard formats intact.
    pub fn into_clipboard_paths(self) -> Option<Vec<u8>> {
        let only_paths = self.warnings.iter().all(|w| w == NAMES || w == NOT_IN_LEGACY_FILES);
        (self.setting_notes.is_empty() && only_paths && self.bytes.is_ascii()).then_some(self.bytes)
    }
}

/// Write `doc`'s first artboard and every layer (all its art, on the artboard or not) as a
/// legacy `.ai` file of version 7. Art space is y up, its origin at the artboard's left edge and
/// just under its bottom edge: the artboard's top is on a whole point, where readers that place
/// the artboard by rounding the template box out to whole points put it too.
pub fn export_legacy_ai(doc: &Document, o: &LegacyAiOptions) -> Result<LegacyAiOutput, String> {
    export_within(doc, o, crate::import::MAX_EDITING_OBJECTS)
}

/// [`export_legacy_ai`] for a reader that reads at most `max_objects` objects. It counts a graph
/// design's definition among them, and the design it makes of it. When a file with definitions would hold
/// more, the graphs drawn with designs are written as their art, so that the definitions take no room from
/// the art. Reading the file back tells, for files long enough to hold that many.
fn export_within(doc: &Document, o: &LegacyAiOptions, max_objects: usize) -> Result<LegacyAiOutput, String> {
    let _profiles = vectorcraft_render::keep_cmyk_profiles();
    let (out, fallback) = stroke::with_lobe_fallback(|| {
        let (out, most) = export_legacy_ai_inner(doc, o, true)?;
        let fits = || stroke::without_lobe_fallback(|| crate::import::designs_read_within(&out.bytes, max_objects));
        if most <= max_objects || fits() {
            return Ok::<_, String>(out);
        }
        Ok(export_legacy_ai_inner(doc, o, false)?.0)
    });
    let mut out = out?;
    if fallback {
        out.warnings.push(stroke::STROKE_OUTLINE_LOBES.into());
    }
    if writes_object_data(doc, o.hidden) {
        out.warnings.push(NOT_IN_LEGACY_FILES.into());
    }
    Ok(out)
}

/// The art of a document as [`bake_written`] prepares it for the file.
#[derive(Default)]
struct Prepared {
    /// The document to write instead. `None` when there is nothing to apply.
    doc: Option<Document>,
    /// The art that the file holds loses effects, fills or strokes to a template layer
    /// ([`TEMPLATE_BETWEEN`]).
    appearance_lost: bool,
    /// The objects in it that lose their raster effects there, as they were.
    raster_lost: Vec<Arc<Node>>,
    /// It loses hidden objects that the file would hold ([`HIDDEN`]), and hidden objects that it
    /// leaves out, to an effect applied where they can't be kept apart.
    hidden_lost: bool,
    hidden_omitted: bool,
}

impl Prepared {
    /// Note what `art` loses to a template layer. `whole` and `omit` as in [`loses_appearance`].
    fn note_lost<'a>(&mut self, art: impl IntoIterator<Item = &'a Arc<Node>>, sketched: &Sketched, whole: bool, omit: bool) {
        for n in art {
            self.appearance_lost |= loses_appearance(n, sketched, whole, omit, false);
            add_lost_raster(n, sketched, whole, omit, &mut self.raster_lost);
        }
    }
}

/// `doc` with the live geometry effects and color adjustments in the art that the file holds applied
/// ([`vectorcraft_effects::bake_document_placing_symbols_by_layer`]), a distorted Repeater's among them,
/// and with the resources of its placed documents' art. So are those in the tiles of the patterns that the
/// art uses, and the fills and strokes that groups in the tiles have of their own. Baking leaves template
/// layers as they are, but the file holds their art, so they are baked as other layers.
fn bake_written(doc: &Document, hidden: HiddenObjects) -> Prepared {
    // A hidden layer is written with the hidden objects in it, whatever `hidden` says.
    let omits = |layer: &Node| hidden == HiddenObjects::Omit && layer.visible;
    let mut prepared = doc.clone();
    // The symbols whose hidden objects are written, and the symbol that each copy among them is of.
    let (in_hidden, copies) = if hidden == HiddenObjects::Omit { split_symbols(doc, &mut prepared) } else { Default::default() };
    // A tile is one for all layers, so what a hidden layer shows in its tiles keeps its hidden objects. So
    // does what it shows as inline graphics in type.
    let hidden_layers = doc.layers.iter().filter(|l| hidden == HiddenObjects::Omit && !l.visible).map(|l| &**l).collect();
    let Shown { symbols: in_hidden_tiles, patterns: hidden_tiles } = Shown::beyond_objects(doc, hidden_layers);
    // The type is laid out by all of the art of the symbols in it.
    let whole = prepared.clone();
    prepared.keep_inline_sizes_of(&whole);
    let sampled = symbols_sampled(&prepared);
    let unsampled = prepared.symbols.iter_mut().filter(|s| !sampled.contains(&s.name));
    prepared.layers.iter_mut().chain(unsampled.map(|s| &mut s.art)).for_each(empty_masks);
    let (sliced, used) = (sliced_symbols(&prepared), symbols_shown_by(&prepared, uses_members));
    let overridden = overridden_symbols(&prepared);
    let boxes = doc.symbol_boxes().quick();
    let omits_symbol = |name: &str| hidden == HiddenObjects::Omit && !in_hidden.contains(name) && !in_hidden_tiles.contains(name);
    let omits_tile = |name: &str| hidden == HiddenObjects::Omit && !hidden_tiles.contains(name);
    // Hidden objects written for a hidden layer only do not keep an effect off the art that a visible layer
    // shows too.
    let mut in_visible = Shown::by(doc, doc.layers.iter().filter(|l| omits(l)).collect(), true);
    if !in_hidden_tiles.is_empty() || !hidden_tiles.is_empty() {
        let beyond = Shown::beyond_objects(doc, doc.layers.iter().filter(|l| omits(l)).map(|l| &**l).collect());
        in_visible.symbols.extend(beyond.symbols);
        in_visible.patterns.extend(beyond.patterns);
    }
    let splits_symbol = |name: &str| omits_symbol(name) || in_visible.symbols.contains(name);
    let splits_tile = |name: &str| omits_tile(name) || in_visible.patterns.contains(name);
    for symbol in &mut prepared.symbols {
        // An instance draws its symbol's art also when the root of that art is hidden.
        symbol.art = vectorcraft_doc::symbol_overrides::root_shown(&symbol.art);
        if !used.contains(&symbol.name)
            && !overridden.contains(&symbol.name)
            && let Some(left) = unbaked_transparent_area(&symbol.art, true, &boxes).or_else(|| without_unwritten_bakes(&symbol.art, true, &boxes))
        {
            symbol.art = Arc::new(left);
        }
        if omits_symbol(&symbol.name) {
            empty_hidden(&mut symbol.art, sliced.contains(&symbol.name).then_some(&boxes));
        }
    }
    for layer in &mut prepared.layers {
        if layer.opacity <= 0.0 && bakes(layer) {
            if let NodeKind::Layer { children, .. } = &mut Arc::make_mut(layer).kind {
                children.clear();
            }
        } else if let Some(left) = without_unwritten_bakes(layer, false, &boxes) {
            *layer = Arc::new(left);
        }
        if omits(layer) {
            empty_hidden(layer, None);
        }
    }
    empty_unwritten_in_tiles(&mut prepared.patterns, &omits_tile, &boxes);
    let sketched = Sketched::split(doc, &mut prepared, &copies, &splits_symbol);
    let mut out = Prepared::default();
    for omit in [false, true] {
        let layers: Vec<&Arc<Node>> = prepared.layers.iter().filter(|l| omits(l) == omit).collect();
        out.note_lost(layers.iter().copied(), &sketched, false, omit);
        let shown = Shown::by(&prepared, layers, omit);
        for pattern in prepared.patterns.iter().filter(|p| shown.patterns.contains(&p.name)) {
            out.note_lost(&pattern.art, &sketched, false, omit || splits_tile(&pattern.name));
        }
        for symbol in prepared.symbols.iter().filter(|s| shown.symbols.contains(&s.name)) {
            let whole = sketched.overridden.contains(&symbol.name);
            out.note_lost([&symbol.art], &sketched, whole, omit || splits_symbol(&symbol.name));
            if (whole || sliced.contains(&symbol.name)) && loses_hidden(&prepared, &symbol.art, &sketched, whole, omit) {
                *(if omit { &mut out.hidden_omitted } else { &mut out.hidden_lost }) = true;
            }
        }
    }
    out.raster_lost.iter_mut().for_each(|n| show_symbols(n, &copies, doc));
    let named = prepared.clone();
    let boxes = named.symbol_boxes();
    let (mut symbols, mut layers) = (std::mem::take(&mut prepared.symbols), std::mem::take(&mut prepared.layers));
    let mut patterns = std::mem::take(&mut prepared.patterns);
    let mut templates = HashSet::new();
    // The symbols whose art loses hidden objects.
    let mut losing = HashSet::new();
    let mut new_id = || prepared.alloc_id();
    let mut left = vectorcraft_effects::MAX_LOOKED_AT;
    let mut shows = Shows { doc: &named, boxes: &boxes, left: &mut left };
    for symbol in &mut symbols {
        let whole = sketched.overridden.contains(&symbol.name);
        let omit = splits_symbol(&symbol.name) && !sketched.retains_hidden.contains(&symbol.name);
        clear_templates(&mut symbol.art, &sketched, whole, LeftOut::from_file(omit), &mut HashSet::new(), &mut new_id);
        let intact = whole || sliced.contains(&symbol.name);
        if !intact && keep_hidden(&mut shows, &mut symbol.art, &mut HashSet::new(), &mut new_id, Applied::written(&named)) {
            losing.insert(symbol.name.clone());
        }
    }
    for layer in &mut layers {
        clear_templates(layer, &sketched, false, LeftOut::from_file(omits(layer)), &mut templates, &mut new_id);
        if keep_hidden(&mut shows, layer, &mut templates, &mut new_id, Applied::written(&named)) {
            *(if omits(layer) { &mut out.hidden_omitted } else { &mut out.hidden_lost }) = true;
        }
    }
    // The patterns whose art loses hidden objects.
    let losing_tiles = prepare_tiles(&mut shows, &mut patterns, &sketched, &splits_tile, &mut new_id);
    (prepared.symbols, prepared.layers, prepared.patterns) = (symbols, layers, patterns);
    if !prepared.symbols.is_empty() || !losing_tiles.is_empty() {
        let boxes = prepared.symbol_boxes();
        for (omit, report) in [(false, &mut out.hidden_lost), (true, &mut out.hidden_omitted)] {
            let mut roots: Vec<_> = prepared.layers.iter().filter(|l| omits(l) == omit).collect();
            let shown = Shown::by(&prepared, roots.clone(), omit);
            *report |= !losing.is_disjoint(&shown.symbols) || !losing_tiles.is_disjoint(&shown.patterns);
            roots.extend(prepared.symbols.iter().filter(|s| shown.symbols.contains(&s.name)).map(|s| &s.art));
            roots.extend(tiles_of(&prepared, &shown.patterns));
            *report |= loses_hidden_symbol_art(Applied::written(&prepared), &boxes, Some(doc), roots, omit);
        }
    }
    let written = |layer: &Node| {
        let with_hidden = !omits(layer);
        vectorcraft_effects::WrittenLayers { hidden: with_hidden, non_printing: true, hidden_objects: with_hidden, masks: false, tiles: true }
    };
    let tiles = prepared.patterns.iter_mut().flat_map(|p| &mut p.art);
    for art in prepared.layers.iter_mut().chain(prepared.symbols.iter_mut().map(|s| &mut s.art)).chain(tiles) {
        name_template_sources_in(art, &named);
    }
    let baked = vectorcraft_effects::bake_document_placing_symbols_by_layer(&prepared, true, &written);
    let Some(mut baked) = baked.or_else(|| out.appearance_lost.then(|| prepared.clone())) else { return out };
    // The instances left as they are, in pattern tiles too, show the art as it was.
    for (i, symbol) in baked.symbols.iter_mut().enumerate() {
        match doc.symbols.get(i) {
            Some(was) => symbol.art = was.art.clone(),
            None => show_symbols(&mut symbol.art, &copies, doc),
        }
    }
    baked.symbols.retain(|s| !copies.contains_key(&s.name));
    for (layer, was) in baked.layers.iter_mut().zip(&doc.layers) {
        show_symbols(layer, &copies, doc);
        // Some effects of a layer (Crop Marks) make a group of it, which stays in the layer.
        if was.is_layer() && !layer.is_layer() {
            let mut holder = Node::clone(was);
            holder.appearance = Appearance::default().into();
            if let NodeKind::Layer { children, clip, .. } = &mut holder.kind {
                *children = vec![layer.clone()];
                *clip = false;
            }
            *layer = Arc::new(holder);
        }
        restore_templates(layer, &templates);
    }
    out.doc = Some(baked);
    out
}

/// Prepare the art in the tiles of `patterns` for baking as that of the layers ([`clear_templates`],
/// [`keep_hidden`]). `omits`: are the hidden objects in the tiles of the pattern of a name left out of the
/// file? Returns the names of the patterns that lose hidden art.
fn prepare_tiles(
    shows: &mut Shows<'_, '_>,
    patterns: &mut [vectorcraft_doc::PatternDef],
    sketched: &Sketched,
    omits: &dyn Fn(&str) -> bool,
    new_id: &mut dyn FnMut() -> NodeId,
) -> HashSet<String> {
    let mut losing = HashSet::new();
    for pattern in patterns {
        let left_out = LeftOut::from_file(omits(&pattern.name));
        for art in &mut pattern.art {
            clear_templates(art, sketched, false, left_out, &mut HashSet::new(), new_id);
            let applied = Applied::written(shows.doc);
            if keep_hidden(shows, art, &mut HashSet::new(), new_id, applied) {
                losing.insert(pattern.name.clone());
            }
        }
    }
    losing
}

/// Does the file hold `n`, when what `n` is in is written? `omit`: hidden objects are left out there.
fn is_written(n: &Node, omit: bool) -> bool {
    n.opacity > 0.0 && (n.visible || !omit)
}

/// The objects that contribute no art where the art beside template layers is told apart from them
/// ([`add_runs`]). By default all of them do, as in a clipping path.
#[derive(Clone, Copy, Default)]
struct LeftOut {
    /// Hidden objects.
    hidden: bool,
    /// Objects at 0% opacity.
    clear: bool,
}

impl LeftOut {
    /// What the file leaves out: objects at 0% opacity, and with `omit` hidden ones.
    fn from_file(omit: bool) -> Self {
        Self { hidden: omit, clear: true }
    }

    fn has(self, n: &Node) -> bool {
        (self.hidden && !n.visible) || (self.clear && n.opacity <= 0.0)
    }

    /// These among the members of layer or group `n`. Crop Marks go around all of its members, and a
    /// Pathfinder operation, Trap included, takes in those at 0% opacity.
    fn in_members(self, n: &Node) -> Self {
        Self { hidden: self.hidden && !vectorcraft_effects::has_crop_marks(n), clear: self.clear && !takes_in_clear(n) }
    }
}

/// Does what `n` draws depend on objects in it at 0% opacity, as with Crop Marks and Pathfinder operations?
fn takes_in_clear(n: &Node) -> bool {
    vectorcraft_effects::has_crop_marks(n) || vectorcraft_effects::has_pathfinder(n)
}

/// Give each symbol of `doc` that both hidden and visible layers show a copy in `prepared`, which is
/// `doc` still, for the hidden layers: only there are the hidden objects in its art written. The names
/// of the symbols that then only hidden layers show, and by the name of each copy that of its symbol.
fn split_symbols(doc: &Document, prepared: &mut Document) -> (HashSet<String>, HashMap<String, String>) {
    let mut in_hidden = symbols_shown(doc, doc.layers.iter().filter(|l| !l.visible).collect(), None);
    let in_visible = symbols_shown(doc, doc.layers.iter().filter(|l| l.visible).collect(), None);
    let mut copies = HashMap::new();
    for symbol in &doc.symbols {
        let name = &symbol.name;
        if !in_visible.contains(name) || !in_hidden.remove(name) {
            continue;
        }
        let copy = prepared.unique_symbol_name(&format!("{name} in hidden layers"));
        prepared.set_symbol_nine_slice(&copy, doc.symbol_nine_slice(name));
        prepared.copy_symbol_natural_size(doc, name, &copy);
        prepared.symbols.push(Symbol { name: copy.clone(), ..symbol.clone() });
        copies.insert(name.clone(), copy);
    }
    in_hidden.extend(copies.values().cloned());
    for layer in prepared.layers.iter_mut().filter(|l| !l.visible) {
        show_symbols(layer, &copies, doc);
    }
    for symbol in prepared.symbols.iter_mut().filter(|s| in_hidden.contains(&s.name)) {
        show_symbols(&mut symbol.art, &copies, doc);
    }
    (in_hidden, copies.into_iter().map(|(name, copy)| (copy, name)).collect())
}

/// The names of the symbols that `roots` show, including through other symbols. With `Some(omit)`,
/// count only written objects outside clipping paths, and all of those in the keys of a blend, whose
/// steps can show a key that is not drawn itself.
fn symbols_shown<'a>(doc: &'a Document, roots: Vec<&'a Arc<Node>>, omit: Option<bool>) -> HashSet<String> {
    if roots.is_empty() {
        return HashSet::new();
    }
    let mut by_name: HashMap<&str, Vec<&Arc<Node>>> = HashMap::new();
    for symbol in &doc.symbols {
        by_name.entry(symbol.name.as_str()).or_default().push(&symbol.art);
    }
    symbols_shown_with(roots, omit, true, |name| by_name.get(name).into_iter().flatten().copied())
}

/// Find the symbol names that `roots` show, using `lookup` for the art of each name.
/// Skip template subtrees when `include_templates` is false.
fn symbols_shown_with<'a, 's: 'a, I>(
    roots: Vec<&'a Arc<Node>>,
    omit: Option<bool>,
    include_templates: bool,
    lookup: impl Fn(&str) -> I,
) -> HashSet<String>
where
    I: IntoIterator<Item = &'s Arc<Node>>,
{
    /// Collect instance names, treating a symbol's root as visible.
    fn instances<'a>(n: &'a Node, omit: Option<bool>, include_templates: bool, (root_shown, in_blend): (bool, bool), found: &mut Vec<&'a str>) {
        if !include_templates && n.is_template() {
            return;
        }
        if !in_blend && omit.is_some_and(|omit| n.opacity <= 0.0 || (omit && !root_shown && !n.visible)) {
            return;
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            found.push(symbol);
        }
        let source = omit.and_then(|_| source_child(n));
        // A Repeater takes only the outline of a boundary that is type or an image, and draws no symbol in it.
        let unused = match &n.kind {
            NodeKind::Repeat(r) if omit.is_some() => {
                r.boundary().filter(|b| !matches!(b.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })).map(|b| b.id)
            }
            _ => None,
        };
        let drawn = n.children().into_iter().flatten().enumerate().filter(|(i, c)| Some(*i) != source && unused != Some(c.id));
        let in_blend = in_blend || matches!(n.kind, NodeKind::Blend { .. });
        drawn.for_each(|(_, c)| instances(c, omit, include_templates, (false, in_blend), found));
    }
    let mut shown = HashSet::new();
    let mut left: Vec<(&'a Arc<Node>, bool)> = roots.into_iter().map(|art| (art, false)).collect();
    while let Some((art, root_shown)) = left.pop() {
        let mut found = vec![];
        instances(art, omit, include_templates, (root_shown, false), &mut found);
        for name in found {
            if !shown.contains(name) {
                shown.insert(name.to_owned());
                for art in lookup(name) {
                    left.push((art, true));
                }
            }
        }
    }
    shown
}

/// Add the names of the symbols that `roots` show in `doc` to `symbols`: those of the inline graphics in
/// type too, and those in the art of all of these. The patterns that paint `roots` and the art of the
/// symbols that `symbols` did not have go to `painted`, and the brushes on the strokes there to `brushes`.
/// `omit` as in [`Shown::by`].
fn add_shown(
    doc: &Document,
    roots: Vec<Arc<Node>>,
    omit: bool,
    symbols: &mut HashSet<String>,
    painted: &mut HashSet<String>,
    brushes: &mut HashSet<String>,
) {
    let mut left = roots;
    while !left.is_empty() {
        let mut found = symbols_shown(doc, left.iter().collect(), Some(omit));
        found.retain(|name| !symbols.contains(name));
        let mut graphics = HashSet::new();
        let placed = doc.symbols.iter().filter(|s| found.contains(&s.name)).map(|s| (&*s.art, true));
        for (art, root_shown) in left.iter().map(|art| (&**art, false)).chain(placed) {
            let mut names = HashSet::new();
            add_patterns(art, omit, root_shown, false, &mut names);
            painted.extend(names.into_iter().map(str::to_owned));
            add_placed(art, omit, (root_shown, false), &mut graphics, brushes);
        }
        symbols.extend(found);
        graphics.retain(|name| !symbols.contains(name));
        // Type draws a symbol's art also when the root of that art is hidden.
        let shown = doc.symbols.iter().filter(|s| graphics.contains(&s.name));
        left = shown.map(|s| vectorcraft_doc::symbol_overrides::root_shown(&s.art)).collect();
        symbols.extend(graphics);
    }
}

/// Add the names of the symbols that the type in `n` shows as inline graphics to `graphics`, and those of
/// the brushes that the strokes in it draw with to `brushes`. `omit`, `root_shown` and `in_blend` as in
/// [`add_patterns`].
fn add_placed(n: &Node, omit: bool, (root_shown, in_blend): (bool, bool), graphics: &mut HashSet<String>, brushes: &mut HashSet<String>) {
    if !in_blend && (n.opacity <= 0.0 || (omit && !root_shown && !n.visible)) {
        return;
    }
    graphics.extend(vectorcraft_effects::inline_symbols(n).map(str::to_owned));
    let shown = brushed_strokes(n).filter(|(item, _)| in_blend || (vectorcraft_effects::paints(item) && item.opacity() > 0.0));
    brushes.extend(shown.map(|(_, brush)| brush.to_owned()));
    let in_blend = in_blend || matches!(n.kind, NodeKind::Blend { .. });
    n.children().into_iter().flatten().for_each(|c| add_placed(c, omit, (false, in_blend), graphics, brushes));
}

/// The strokes of `n` that draw with a brush, those of a type path included, with the brushes' names.
fn brushed_strokes(n: &Node) -> impl Iterator<Item = (&AppearanceItem, &str)> {
    let type_path = match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice()),
        _ => &[][..],
    };
    n.appearance.items.iter().chain(type_path).filter_map(|item| match item {
        AppearanceItem::Stroke(StrokeLayer { brush: Some(brush), .. }) => Some((item, brush.as_str())),
        _ => None,
    })
}

/// The names of the symbols and patterns that written art shows, those in pattern tiles included.
struct Shown {
    symbols: HashSet<String>,
    patterns: HashSet<String>,
}

impl Shown {
    /// Those that `roots` show in `doc`, in its type as inline graphics too. `omit`: hidden objects are left
    /// out there. The patterns in the art that the brushes on strokes there draw ([`brush_art`]) count, as
    /// their tiles are baked. The symbols in that art do not: they are drawn as the document has them.
    fn by(doc: &Document, roots: Vec<&Arc<Node>>, omit: bool) -> Self {
        use vectorcraft_doc::pattern::MAX_TILE_DEPTH;
        let (mut symbols, mut patterns) = (HashSet::<String>::new(), HashSet::<String>::new());
        let (mut drawn_with, mut in_brushes) = (HashSet::<String>::new(), HashSet::<String>::new());
        let mut library = None;
        let mut left: Vec<Arc<Node>> = roots.into_iter().cloned().collect();
        for depth in 0..=MAX_TILE_DEPTH {
            if left.is_empty() {
                break;
            }
            let (mut painted, mut brushes) = (HashSet::new(), HashSet::new());
            add_shown(doc, left, omit, &mut symbols, &mut painted, &mut brushes);
            // Tiles nested deeper are written as one color.
            if depth == MAX_TILE_DEPTH {
                break;
            }
            loop {
                brushes.retain(|name: &String| drawn_with.insert(name.clone()));
                if brushes.is_empty() {
                    break;
                }
                let library = library.get_or_insert_with(|| vectorcraft_brush::library(doc));
                let named = library.iter().filter(|b| brushes.contains(&b.name));
                let art = named.flat_map(|b| brush_art(doc, b)).map(Arc::new).collect();
                brushes.clear();
                add_shown(doc, art, omit, &mut in_brushes, &mut painted, &mut brushes);
            }
            painted.retain(|name| !patterns.contains(name));
            left = tiles_of(doc, &painted).cloned().collect();
            patterns.extend(painted);
        }
        Self { symbols, patterns }
    }

    /// The patterns that anything in `layers` of `doc` is painted with, hidden objects, the art of brushes
    /// and the inline graphics in type included, and the symbols in their tiles and in those graphics.
    fn beyond_objects(doc: &Document, layers: Vec<&Node>) -> Self {
        use vectorcraft_doc::swatches::{node_paints, override_paints};
        let (mut graphics, mut patterns) = (HashSet::<String>::new(), HashSet::<String>::new());
        let mut left = layers;
        for _ in 0..vectorcraft_doc::pattern::MAX_TILE_DEPTH {
            if left.is_empty() {
                break;
            }
            let mut painted = HashSet::<String>::new();
            walk_placed(doc, left, true, &mut |n| {
                graphics.extend(vectorcraft_effects::inline_symbols(n).map(str::to_owned));
                painted.extend(node_paints(n).chain(override_paints(n)).filter_map(|p| match p {
                    Paint::Pattern { pattern, .. } => Some(pattern.clone()),
                    _ => None,
                }));
            });
            painted.retain(|name| !patterns.contains(name));
            left = tiles_of(doc, &painted).map(|n| &**n).collect();
            patterns.extend(painted);
        }
        let mut roots: Vec<&Node> = tiles_of(doc, &patterns).map(|n| &**n).collect();
        roots.extend(doc.symbols.iter().filter(|s| graphics.contains(&s.name)).map(|s| &*s.art));
        let mut symbols = graphics;
        if !roots.is_empty() {
            walk_placed(doc, roots, true, &mut |n| {
                symbols.extend(vectorcraft_effects::inline_symbols(n).map(str::to_owned));
                if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                    symbols.insert(symbol.clone());
                }
            });
        }
        Self { symbols, patterns }
    }
}

/// Add the names of the patterns that paint `n` and the objects in it. `omit` as in [`Shown::by`],
/// `root_shown`: `n` is drawn also when it is hidden. `in_blend`: `n` is in a blend, whose steps can show an
/// object, fill or stroke that is not drawn itself ([`written_paints`]).
fn add_patterns<'a>(n: &'a Node, omit: bool, root_shown: bool, in_blend: bool, painted: &mut HashSet<&'a str>) {
    use vectorcraft_doc::swatches::{node_paints, override_paints};
    if !in_blend && (n.opacity <= 0.0 || (omit && !root_shown && !n.visible)) {
        return;
    }
    let mut add = |p: &'a Paint| {
        if let Paint::Pattern { pattern, .. } = p {
            painted.insert(pattern.as_str());
        }
    };
    if in_blend {
        node_paints(n).for_each(&mut add);
    } else {
        written_paints(n).for_each(&mut add);
    }
    override_paints(n).for_each(add);
    let in_blend = in_blend || matches!(n.kind, NodeKind::Blend { .. });
    n.children().into_iter().flatten().for_each(|c| add_patterns(c, omit, false, in_blend, painted));
}

/// The paints of `n` ([`vectorcraft_doc::swatches::node_paints`]) that the file holds: those of a fill or
/// stroke that is turned off or at 0% opacity, and of a stroke without a width, are left out.
fn written_paints(n: &Node) -> impl Iterator<Item = &Paint> {
    let written = |i: &AppearanceItem| vectorcraft_effects::paints(i) && i.opacity() > 0.0;
    let (runs, type_path) = match &n.kind {
        NodeKind::Text(t) => (t.runs.as_slice(), t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice())),
        _ => (&[][..], &[][..]),
    };
    // In the order of `node_paints`: the object's own, those of the characters, those of a type path and the
    // colors of images and repeats.
    let characters = runs.iter().flat_map(|r| [true, r.style.has_stroke()]);
    let kept = n.appearance.items.iter().map(written).chain(characters).chain(type_path.iter().map(written)).chain(std::iter::repeat(true));
    vectorcraft_doc::swatches::node_paints(n).zip(kept).filter_map(|(paint, kept)| kept.then_some(paint))
}

/// The art in the tiles of the patterns `names` of `doc`.
fn tiles_of<'a>(doc: &'a Document, names: &HashSet<String>) -> impl Iterator<Item = &'a Arc<Node>> {
    doc.patterns.iter().filter(move |p| names.contains(&p.name)).flat_map(|p| &p.art)
}

/// Make the instances in `n` of the symbols that `names` has show the symbols it gives for them. The
/// sources of a Template Repeater keep the names by which they find their areas in `doc`.
fn show_symbols(n: &mut Arc<Node>, names: &HashMap<String, String>, doc: &Document) {
    let mut found = false;
    n.walk(&mut |c| found |= matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if names.contains_key(symbol)));
    if !found {
        return;
    }
    let n = Arc::make_mut(n);
    if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind
        && let Some(name) = names.get(symbol.as_str())
    {
        symbol.clone_from(name);
    }
    name_template_sources(n, doc);
    for c in n.children_mut().into_iter().flatten() {
        show_symbols(c, names, doc);
    }
}

/// Give a Template Repeater's unnamed sources the names they match in `doc`.
fn name_template_sources(n: &mut Node, doc: &Document) {
    if let NodeKind::Repeat(r) = &mut n.kind
        && r.template_layout()
    {
        let count = r.repeated().len();
        for source in r.source.iter_mut().take(count) {
            if let Some(name) = vectorcraft_doc::repeater_template::template_name_in(source, Some(doc))
                && source.name.as_deref() != Some(name)
            {
                let name = name.to_owned();
                Arc::make_mut(source).name = Some(name);
            }
        }
    }
}

/// Name Template Repeater sources in this tree, keeping branches without Template Repeaters shared.
fn name_template_sources_in(n: &mut Arc<Node>, doc: &Document) {
    let mut found = false;
    n.walk(&mut |c| found |= matches!(&c.kind, NodeKind::Repeat(r) if r.template_layout()));
    if !found {
        return;
    }
    let n = Arc::make_mut(n);
    name_template_sources(n, doc);
    for c in n.children_mut().into_iter().flatten() {
        name_template_sources_in(c, doc);
    }
}

/// Can `clip` gain an outline when template cleanup removes a Pathfinder operation or compound
/// shape, or when a symbol instance scales its geometry while its effects stay the same size?
/// Template layers can be in a clipping group or layer, including in the symbols it contains.
fn can_gain_outline(clip: &Node, scales: bool) -> bool {
    fn has_scale_sensitive_effects(clip: &Node) -> bool {
        match &clip.kind {
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                clip.appearance.effects.iter().any(|e| e.visible) || children.iter().any(|c| has_scale_sensitive_effects(c))
            }
            NodeKind::SymbolInstance { .. } | NodeKind::RulerGuide { .. } => false,
            _ => vectorcraft_effects::needs_bake(clip),
        }
    }
    if scales && has_scale_sensitive_effects(clip) {
        return true;
    }
    let mut may_hold_template = false;
    if matches!(clip.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
        clip.walk(&mut |c| may_hold_template |= c.is_template() || matches!(c.kind, NodeKind::SymbolInstance { .. }));
    }
    may_hold_template
}

/// Does clipping path `clip` hide the art it clips at its own size? It has no outline, or one without points, as
/// type without characters does.
fn hides_clipped(clip: &Node) -> bool {
    vectorcraft_effects::clip_outline(clip).is_none_or(|(outline, _)| outline.elements().is_empty())
}

/// What the file has of `clip`, a clipping path that hides the art it clips ([`hides_clipped`]): the path, or of
/// a group of a clipping path's pieces those that show ([`pieces_shown`]). With `hidden`, hidden pieces are
/// written too. `None` when the file has nothing of it.
fn written_of_empty_clip(clip: &Arc<Node>, hidden: bool) -> Option<Arc<Node>> {
    if matches!(clip.kind, NodeKind::Group { .. }) && !clip.extras().clip_pieces {
        return None;
    }
    // Without a region, the strokes of a group of pieces do not show ([`Node::strokes_over_clip`]).
    pieces_shown(clip, vectorcraft_effects::clip_outline(clip).is_some(), hidden)
}

/// `n`, a clipping path or a piece of one, when its type frame, its Crop Marks or, with `strokes`, a stroke along
/// its outline shows, without its fills. Stroked type with characters counts also when they are all blank, as it can
/// be written as type. A group keeps only the pieces that count, and is left without any when its own Crop Marks
/// alone show. Hidden pieces count with `hidden`. `None` when nothing of it does.
fn pieces_shown(n: &Arc<Node>, strokes: bool, hidden: bool) -> Option<Arc<Node>> {
    let NodeKind::Group { children, clip: false } = &n.kind else {
        let marked = || n.clip_crop_marks().is_some() && n.visual_bounds().is_some();
        let has_characters = || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| !r.text.is_empty()));
        let stroked = || strokes && n.strokes_as_clip() && (has_characters() || !hides_clipped(n));
        if n.clip_paint().background.is_none() && !marked() && !stroked() {
            return None;
        }
        // The fills paint inside the clip, which shows nothing. The paint of a type path does not.
        let mut shown = n.only_strokes();
        if let (NodeKind::Text(own), NodeKind::Text(t)) = (&n.kind, &mut shown.kind) {
            t.type_path_paint.clone_from(&own.type_path_paint);
        }
        return Some(Arc::new(shown));
    };
    let shown = children.iter().filter(|c| c.visible || hidden);
    let pieces: Vec<_> = shown.filter_map(|c| pieces_shown(c, strokes, hidden)).collect();
    if pieces.is_empty() && !(vectorcraft_effects::has_crop_marks(n) && n.visual_bounds().is_some()) {
        return None;
    }
    let mut group = Node::clone(n);
    *group.children_mut()? = pieces;
    Some(Arc::new(group))
}

/// Can `n` use the outlines of members that clipping or opacity hides? Effects and live objects
/// can use them, as can visible fills and strokes that paint a layer or group.
fn uses_members(n: &Node) -> bool {
    let effects = n.appearance.effects.iter().any(|e| e.visible);
    match &n.kind {
        NodeKind::Layer { .. } | NodeKind::Group { .. } => {
            effects
                || n.appearance.items.iter().any(vectorcraft_effects::paints)
                || n.is_compound_shape()
                || n.extras().shaper.is_some()
                || n.extras().graph.is_some()
        }
        NodeKind::SymbolInstance { .. } => effects,
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => true,
        _ => false,
    }
}

/// The layers of `doc`, the art of its symbols, and that in the tiles of the patterns that anything in the
/// layers is painted with ([`Shown::beyond_objects`]). The file holds no other tiles.
fn stored_art(doc: &Document) -> impl Iterator<Item = &Arc<Node>> {
    let painted = match doc.patterns.is_empty() {
        true => HashSet::new(),
        false => Shown::beyond_objects(doc, doc.layers.iter().map(|l| &**l).collect()).patterns,
    };
    let tiles = doc.patterns.iter().filter(move |p| painted.contains(&p.name)).flat_map(|p| &p.art);
    doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(tiles)
}

/// The names of the symbols of `doc` that an object for which `shows` is true shows.
fn symbols_shown_by(doc: &Document, shows: fn(&Node) -> bool) -> HashSet<String> {
    fn add<'a>(n: &'a Arc<Node>, shows: fn(&Node) -> bool, found: &mut Vec<&'a Arc<Node>>) {
        if shows(n) {
            found.push(n);
        }
        n.children().into_iter().flatten().for_each(|c| add(c, shows, found));
    }
    let mut found = vec![];
    stored_art(doc).for_each(|art| add(art, shows, &mut found));
    symbols_shown(doc, found, None)
}

/// `n` with baking skipped for members that the writer leaves out.
/// Members at 0% opacity keep their bounds and places. A clipping path without an outline
/// supplies all the bounds of its group, so the clipped members can be removed if the path
/// cannot gain an outline. Objects for which [`uses_members`] is true keep their members.
/// `None` if unchanged.
/// With `scales`, the art can be scaled by a symbol instance.
fn without_unwritten_bakes(n: &Node, scales: bool, boxes: &SymbolBoxes) -> Option<Node> {
    let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &n.kind else { return None };
    if uses_members(n) {
        return None;
    }
    let mut changed: Option<Node> = None;
    let clip_at = n.clipping_path_index();
    let clip = n.clipping_path();
    let members = children.iter().enumerate().filter(|(i, _)| Some(*i) != clip_at);
    let hides = |clip: &Node| hides_clipped(clip) && !can_gain_outline(clip, scales);
    if clip.is_some_and(|clip| members.clone().any(|(_, c)| bakes(c)) && hides(clip)) {
        if let Some(children) = changed.get_or_insert_with(|| n.clone()).children_mut() {
            children.swap(0, clip_at.unwrap_or(0));
            children.truncate(1);
        }
        return changed;
    }
    for (i, c) in members {
        let left = unbaked_transparent_area(c, scales, boxes).or_else(|| without_unwritten_bakes(c, scales, boxes));
        if let Some(left) = left
            && let Some(slot) = changed.get_or_insert_with(|| n.clone()).children_mut().and_then(|ch| ch.get_mut(i))
        {
            *slot = Arc::new(left);
        }
    }
    changed
}

/// Replace transparent art that can bake with an unpainted area that preserves its bounds.
fn unbaked_transparent_area(n: &Node, scales: bool, boxes: &SymbolBoxes) -> Option<Node> {
    if !(n.opacity <= 0.0 && bakes(n)) {
        return None;
    }
    let mut area = unpainted_area(n.id, n.geometric_bounds_with(boxes));
    area.visible = n.visible;
    if scales {
        area.extras_mut().slicing_box = boxes.slicing_box(n);
    }
    Some(area)
}

/// Does baking apply effects or potentially place symbol art in `n`?
fn bakes(n: &Node) -> bool {
    let mut shows = false;
    n.walk(&mut |c| shows |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
    shows || vectorcraft_effects::needs_bake(n)
}

/// The names of the symbols of `doc` that a Vector Halftone effect samples, also those that only the
/// opacity masks and pattern tiles of the objects it samples show. The effect applies the mask of its
/// own object to the dots, so that mask does not count.
fn symbols_sampled(doc: &Document) -> HashSet<String> {
    use vectorcraft_doc::{pattern::uses_pattern, swatches::walk_with_masks};
    let mut sampled = HashSet::new();
    let mut tiled = HashSet::new();
    let mut found: Vec<&Node> = vec![];
    for art in stored_art(doc) {
        art.walk(&mut |n| {
            if vectorcraft_effects::addons::halftone::has_halftone(n) {
                found.push(n);
                n.children().into_iter().flatten().for_each(|c| walk_with_masks(c, &mut |c| found.push(c)));
            }
        });
    }
    while let Some(n) = found.pop() {
        let mut arts: Vec<&Arc<Node>> = vec![];
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && sampled.insert(symbol.clone())
        {
            arts.extend(doc.symbols.iter().filter(|s| s.name == *symbol).map(|s| &s.art));
        }
        for def in doc.patterns.iter().filter(|p| uses_pattern(n, Some(&p.name))) {
            if tiled.insert(def.name.as_str()) {
                arts.extend(&def.art);
            }
        }
        arts.into_iter().for_each(|art| walk_with_masks(art, &mut |c| found.push(c)));
    }
    sampled
}

/// Take the art out of the opacity masks in `n`, which the file does not hold, so that it takes nothing
/// from what an export may generate and place. The masks stay, as the writer reports those that are on.
/// Those in an object with a Vector Halftone effect keep their art, as the effect samples it.
fn empty_masks(n: &mut Arc<Node>) {
    let mut found = false;
    n.walk(&mut |c| found |= c.extras().mask.is_some());
    if !found {
        return;
    }
    let n = Arc::make_mut(n);
    if n.extras().mask.is_some()
        && let Some(mask) = &mut n.extras_mut().mask
    {
        mask.art = Arc::new(Node::group(mask.art.id, vec![]));
    }
    if !vectorcraft_effects::addons::halftone::has_halftone(n) {
        n.children_mut().into_iter().flatten().for_each(empty_masks);
    }
}

/// Is `n` or an object in it a template layer, or an instance of one of the symbols `sketched`?
fn holds_template(n: &Node, sketched: &Sketched) -> bool {
    let mut found = false;
    n.walk(&mut |c| found |= c.is_template() || matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if sketched.names.contains(symbol)));
    found
}

/// The symbols whose boxes 9-slice guides cut: those with guides and those that they show.
fn sliced_symbols(doc: &Document) -> HashSet<String> {
    let guided: Vec<&Symbol> = doc.symbols.iter().filter(|s| doc.symbol_nine_slice(&s.name).is_some()).collect();
    let mut sliced = symbols_shown(doc, guided.iter().map(|s| &s.art).collect(), None);
    sliced.extend(guided.iter().map(|s| s.name.clone()));
    sliced
}

/// The names of symbols with overridden instances in layers, symbol art, drawn pattern tiles, or opacity masks.
fn overridden_symbols(doc: &Document) -> HashSet<String> {
    let mut overridden = HashSet::new();
    for art in stored_art(doc) {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && !n.extras().symbol_overrides.is_empty()
            {
                overridden.insert(symbol.clone());
            }
        });
    }
    overridden
}

/// The symbols with template layers in their art, or in that of the symbols they show.
#[derive(Default)]
struct Sketched {
    names: HashSet<String>,
    /// Those that hold other art too, all of it below or all of it above the template layers
    /// ([`layering`]), by name, with the symbols that hold each on its own.
    parts: HashMap<String, SymbolParts>,
    /// Those that hold no other art that the file has, by name, with what they draw ([`add_runs`]).
    only: HashMap<String, Vec<bool>>,
    /// Generated symbols whose hidden objects are written.
    retains_hidden: HashSet<String>,
    /// The symbols, with template layers or not, with instances that change the appearance of objects
    /// in the art, which they find by their places in it.
    overridden: HashSet<String>,
}

/// The names of the symbols with the two parts of a symbol's art.
struct SymbolParts {
    /// The art outside the template layers.
    art: String,
    /// The art of the template layers.
    sketch: String,
    /// What the symbol draws of the two, from the bottom up ([`add_runs`]).
    runs: Vec<bool>,
}

impl Sketched {
    /// Those of `prepared`, to which the symbols with their parts are added. A symbol whose box 9-slice
    /// guides cut has none, because the parts have other boxes. Neither has one whose instances can
    /// paint a clipping path that the parts share, nor one that shows itself. `copies`: by the name of
    /// each symbol of `prepared` that `doc` does not have, that of the symbol it is a copy of. `omits`:
    /// are the hidden objects in the symbol of a name left out of the file?
    fn split(doc: &Document, prepared: &mut Document, copies: &HashMap<String, String>, omits: &dyn Fn(&str) -> bool) -> Self {
        let mut sketched = Self { overridden: overridden_symbols(prepared), ..Self::default() };
        loop {
            let before = sketched.names.len();
            for symbol in &prepared.symbols {
                if !sketched.names.contains(&symbol.name) && holds_template(&symbol.art, &sketched) {
                    sketched.names.insert(symbol.name.clone());
                }
            }
            if sketched.names.len() == before {
                break;
            }
        }
        if sketched.names.is_empty() {
            return sketched;
        }
        let sliced = sliced_symbols(prepared);
        let clear_counts = symbols_shown_by(prepared, takes_in_clear);
        let mut occupied: HashSet<_> = prepared.symbols.iter().map(|s| s.name.clone()).collect();
        let mut left = sketched.names.clone();
        let mut waiting = vec![0; prepared.symbols.len()];
        let mut dependents: HashMap<String, Vec<usize>> = HashMap::new();
        let mut ready = BTreeSet::new();
        for (i, symbol) in prepared.symbols.iter().enumerate().filter(|(_, s)| left.contains(&s.name)) {
            symbol.art.walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                    && left.contains(symbol)
                {
                    waiting[i] += 1;
                    dependents.entry(symbol.clone()).or_default().push(i);
                }
            });
            if waiting[i] == 0 {
                ready.insert(i);
            }
        }
        // The symbols in the art of others come first, and those that show themselves never do.
        while let Some(i) = ready.pop_first() {
            let symbol = prepared.symbols[i].clone();
            if !left.remove(&symbol.name) {
                continue;
            }
            for index in dependents.remove(&symbol.name).into_iter().flatten() {
                waiting[index] -= 1;
                if waiting[index] == 0 {
                    ready.insert(index);
                }
            }
            let omit = omits(&symbol.name);
            // An instance can show an object at 0% opacity by an opacity of its own for it.
            let clear = !sketched.overridden.contains(&symbol.name) && !clear_counts.contains(&symbol.name);
            let left_out = LeftOut { hidden: omit, clear };
            let mut runs = vec![];
            add_runs(&symbol.art, &sketched, left_out, &mut runs);
            if !runs.contains(&false) {
                sketched.only.insert(symbol.name.clone(), runs.clone());
            }
            if sliced.contains(&symbol.name) || sketched.overridden.contains(&symbol.name) {
                continue;
            }
            if layering(&symbol.art, &sketched, left_out).is_none() {
                continue;
            }
            let mut add = |part: &str, sketch: bool| {
                let art = part_of(&symbol.art, &sketched, sketch, &mut || prepared.alloc_id());
                let base = format!("{} {part}", symbol.name);
                let mut name = base.clone();
                for suffix in 2.. {
                    if occupied.insert(name.clone()) {
                        break;
                    }
                    name = format!("{base} {suffix}");
                }
                if !omit {
                    sketched.retains_hidden.insert(name.clone());
                }
                prepared.copy_symbol_natural_size(doc, copies.get(&symbol.name).unwrap_or(&symbol.name), &name);
                prepared.symbols.push(Symbol { name: name.clone(), art, dynamic: symbol.dynamic });
                name
            };
            let parts = SymbolParts { art: add("without templates", false), sketch: add("templates", true), runs };
            sketched.parts.insert(symbol.name, parts);
        }
        sketched
    }
}

/// Are the template layers in `n` all above its other art (`true`) or all below it (`false`)? `None`
/// when there is art on both sides of one, and when `n` holds only one of the two. Then the art can't
/// be drawn apart from those layers in the same order. It can't either when `n` holds a live object with
/// template layers in it, or a symbol with other art too but without parts ([`Sketched::parts`]).
/// Template layers that are `left_out` are on neither side, so the other art comes apart from them, but
/// not from those in a clipping path, which both parts keep ([`part_of`]).
fn layering(n: &Node, sketched: &Sketched, left_out: LeftOut) -> Option<bool> {
    let mut runs = vec![];
    add_runs(n, sketched, left_out, &mut runs);
    match runs.as_slice() {
        [false, true] => Some(true),
        [false] if (left_out.hidden || left_out.clear) && !clips_to_template(n, sketched) => Some(true),
        [true, false] => Some(false),
        _ => None,
    }
}

/// Does a clipping path in `n` hold a template layer?
fn clips_to_template(n: &Node, sketched: &Sketched) -> bool {
    let mut found = false;
    n.walk(&mut |c| {
        found = found || c.clipping_path().is_some_and(|clip| holds_template(clip, sketched));
    });
    found
}

/// The order of the two parts when `n` can be split after clearing its own template flag.
fn comes_apart(n: &Node, sketched: &Sketched, whole: bool, left_out: LeftOut) -> Option<bool> {
    if whole {
        return None;
    }
    if !n.is_template() {
        return layering(n, sketched, left_out);
    }
    let mut open = n.clone();
    if let NodeKind::Layer { template, .. } = &mut open.kind {
        *template = false;
    }
    layering(&open, sketched, left_out)
}

/// Add what `n` draws to `runs`, from the bottom up: `true` for template layers and `false` for other
/// art, each once for as many as follow one another. Objects that are `left_out` contribute no runs.
fn add_runs(n: &Node, sketched: &Sketched, left_out: LeftOut, runs: &mut Vec<bool>) {
    /// Does this subtree hold art that contributes a run? The parts of a live object that are left out, and
    /// such members of a layer or group with an effect, fill or stroke of its own that is on, can shape
    /// what it draws, so they count.
    fn holds_objects(n: &Node, left_out: LeftOut) -> bool {
        let effects = n.appearance.effects.iter().any(|e| e.visible);
        let plain = !effects && !n.appearance.items.iter().any(vectorcraft_effects::paints) && !n.extras().compound_shape;
        let container = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
        let among_members = if plain && container { left_out } else { LeftOut::default() };
        !left_out.has(n) && !n.is_ruler_guide() && n.children().is_none_or(|ch| ch.iter().any(|c| holds_objects(c, among_members)))
    }
    /// Append each run that differs from the last.
    fn add(runs: &mut Vec<bool>, drawn: &[bool]) {
        for &template in drawn {
            if runs.last() != Some(&template) {
                runs.push(template);
            }
        }
    }
    if left_out.has(n) {
        return;
    }
    // For an object that does not come apart: art on both sides of a template layer.
    let whole = [false, true, false];
    if !holds_template(n, sketched) {
        if holds_objects(n, left_out) {
            add(runs, &[false]);
        }
        return;
    }
    match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => {
            let drawn = sketched.parts.get(symbol).map(|p| &p.runs).or_else(|| sketched.only.get(symbol));
            add(runs, drawn.map_or(whole.as_slice(), Vec::as_slice));
        }
        NodeKind::Layer { template: false, .. } | NodeKind::Group { .. } => {
            let clip = n.clipping_path();
            if clip.is_some_and(|clip| without_paint(clip).is_none()) {
                // The clipping path would paint with the template layers too.
                return add(runs, &whole);
            }
            let paints = |items: &[AppearanceItem]| items.iter().any(|i| i.visible() && !i.paint().is_none());
            let (below, above) = n.appearance.split_contents();
            let clip_paint = clip.map(|clip| vectorcraft_effects::shown_clip_paint(clip));
            if paints(below) || clip_paint.as_ref().is_some_and(|p| p.background.is_some() || p.fill.is_some()) {
                add(runs, &[false]);
            }
            let among_members = left_out.in_members(n);
            for c in unclipping_children(n) {
                add_runs(c, sketched, among_members, runs);
            }
            if paints(above) || clip_paint.is_some_and(|p| p.stroke.is_some()) {
                add(runs, &[false]);
            }
        }
        NodeKind::Layer { .. } => add(runs, &[true]),
        _ => add(runs, &whole),
    }
}

/// Clipping path `clip` without its fills and strokes. `None` when it still paints then, as type does,
/// or when it paints and has effects, which can take the region it clips to from its strokes.
fn without_paint(clip: &Node) -> Option<Node> {
    let mut bare = clip.clone();
    if bare.appearance.effects.is_empty() && bare.appearance.items.iter().all(|i| i.effects().is_empty()) {
        bare.appearance.items.clear();
    }
    let paint = vectorcraft_effects::shown_clip_paint(&bare);
    (paint.background.is_none() && paint.fill.is_none() && paint.stroke.is_none()).then_some(bare)
}

/// `n` with only the art outside its template layers, or with `sketch` only those layers, which then
/// have no effects, fills and strokes around them. An empty hidden layer takes the place of each object
/// left out, so that the others are still found by their places. The clipping paths stay in both, and
/// the sketch does not paint them.
fn part_of(n: &Arc<Node>, sketched: &Sketched, sketch: bool, new_id: &mut dyn FnMut() -> NodeId) -> Arc<Node> {
    let holds = holds_template(n, sketched);
    let mixed = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => sketched.parts.contains_key(symbol),
        NodeKind::Layer { template: false, .. } | NodeKind::Group { .. } => true,
        _ => false,
    };
    if !holds || !mixed {
        if holds == sketch {
            return n.clone();
        }
        let mut empty = Node::layer(new_id(), "", vectorcraft_doc::LayerColor::Preset(0));
        empty.visible = false;
        return Arc::new(empty);
    }
    let clip = n.clipping_path_index();
    let mut part = Node::clone(n);
    if sketch {
        part.id = new_id();
        match part.kind {
            NodeKind::SymbolInstance { .. } => part.appearance.effects.clear(),
            _ => part.appearance = Appearance::default().into(),
        }
        if part.extras().compound_shape {
            part.extras_mut().compound_shape = false;
        }
    }
    match &mut part.kind {
        NodeKind::SymbolInstance { symbol, .. } => {
            if let Some(parts) = sketched.parts.get(symbol.as_str()) {
                symbol.clone_from(if sketch { &parts.sketch } else { &parts.art });
            }
        }
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
            for (_, c) in children.iter_mut().enumerate().filter(|(i, _)| Some(*i) != clip) {
                *c = part_of(c, sketched, sketch, new_id);
            }
            if sketch
                && let Some(path) = clip.and_then(|clip| children.get_mut(clip))
                && let Some(bare) = without_paint(path)
            {
                *path = Arc::new(bare);
            }
        }
        _ => {}
    }
    Arc::new(part)
}

/// A layer in place of layer `n`, or a group in place of another object, to hold `n` and other art.
/// It takes over how `n` shows, so that `n` does not show that way twice.
fn holder_of(n: &mut Node, new_id: &mut dyn FnMut() -> NodeId) -> Node {
    let mut holder = if n.is_layer() { n.clone() } else { Node::group(n.id, vec![]) };
    holder.id = new_id();
    holder.appearance = Appearance::default().into();
    if let NodeKind::Layer { clip, .. } = &mut holder.kind {
        *clip = false;
    }
    (holder.visible, n.visible) = (n.visible, true);
    (holder.locked, n.locked) = (n.locked, false);
    (holder.opacity, n.opacity) = (n.opacity, 1.0);
    (holder.blend, n.blend) = (n.blend, BlendMode::Normal);
    if n.extras().mask.is_some() {
        let mask = n.extras_mut().mask.take();
        holder.extras_mut().mask = mask;
    }
    holder
}

/// `n`, a layer, group or symbol instance with template layers and other art in it, as a layer or group
/// of its two parts ([`part_of`]): the art, with the effects, fills and strokes of `n`, and the
/// template layers, above that art with `on_top` ([`layering`]) and below it otherwise.
fn parted(mut n: Node, on_top: bool, sketched: &Sketched, new_id: &mut dyn FnMut() -> NodeId) -> Node {
    let mut holder = holder_of(&mut n, new_id);
    let n = Arc::new(n);
    let mut parts = vec![part_of(&n, sketched, false, new_id), part_of(&n, sketched, true, new_id)];
    if !on_top {
        parts.reverse();
    }
    if let Some(children) = holder.children_mut() {
        *children = parts;
    }
    holder
}

/// Does a child of `n`, including its clipping path, hold a template layer?
fn has_template_child(n: &Node, sketched: &Sketched) -> bool {
    n.children().into_iter().flatten().any(|c| holds_template(c, sketched))
}

/// Make the template layers in `n` other layers, and add them to `templates`. The effects, fills and
/// strokes of a layer or group with template layers in it, in the art of the symbols `sketched` too,
/// and the effects of an instance of such a symbol would take in the art of those layers, so they stay
/// on the other art only ([`parted`]). They are left out where the two do not come apart ([`layering`])
/// and with `whole`, for art whose objects are found by their places or ids. The writer draws none of
/// them either, and it writes a compound shape as its members.
fn clear_templates(
    n: &mut Arc<Node>,
    sketched: &Sketched,
    whole: bool,
    left_out: LeftOut,
    templates: &mut HashSet<NodeId>,
    new_id: &mut dyn FnMut() -> NodeId,
) {
    if !holds_template(n, sketched) {
        return;
    }
    let inner = has_template_child(n, sketched);
    let n = Arc::make_mut(n);
    let was_template = n.is_template();
    if let NodeKind::Layer { template, .. } = &mut n.kind {
        *template = false;
    }
    let takes_in = match &n.kind {
        NodeKind::SymbolInstance { .. } => !n.appearance.effects.is_empty(),
        NodeKind::Layer { .. } | NodeKind::Group { .. } => {
            inner && (!n.appearance.items.is_empty() || !n.appearance.effects.is_empty() || n.extras().compound_shape)
        }
        _ => false,
    };
    if takes_in && let Some(on_top) = comes_apart(n, sketched, whole, left_out) {
        *n = parted(n.clone(), on_top, sketched, new_id);
    }
    if was_template {
        templates.insert(n.id);
    }
    match &mut n.kind {
        NodeKind::Layer { .. } => {
            if inner {
                n.appearance = Appearance::default().into();
            }
        }
        NodeKind::Group { .. } => {
            n.appearance = Appearance::default().into();
            if n.extras().compound_shape {
                n.extras_mut().compound_shape = false;
            }
        }
        NodeKind::SymbolInstance { .. } => n.appearance.effects.clear(),
        _ => {}
    }
    // A live object finds some of its objects by their ids.
    let whole = whole || !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
    let clip = n.clipping_path_index();
    for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
        clear_templates(c, sketched, whole, if Some(i) == clip { LeftOut::default() } else { left_out }, templates, new_id);
    }
}

/// Make the layers `templates` in `n` template layers again.
fn restore_templates(n: &mut Arc<Node>, templates: &HashSet<NodeId>) {
    let mut found = false;
    n.walk(&mut |c| found |= c.is_layer() && templates.contains(&c.id));
    if !found {
        return;
    }
    let n = Arc::make_mut(n);
    if let NodeKind::Layer { template, .. } = &mut n.kind {
        *template |= templates.contains(&n.id);
    }
    for c in n.children_mut().into_iter().flatten() {
        restore_templates(c, templates);
    }
}

/// Does [`clear_templates`] leave out effects, fills or strokes that draw, of an object in `n` with other
/// art beside its template layers? With `clipping`, count only changes to the clipping region.
/// `whole` as in [`clear_templates`], `omit` as in [`is_written`].
fn loses_appearance(n: &Node, sketched: &Sketched, whole: bool, omit: bool, clipping: bool) -> bool {
    if (!clipping && !is_written(n, omit)) || !holds_template(n, sketched) {
        return false;
    }
    // An object at 0% opacity clips too, and an instance or a blend can show one (`whole`).
    let left_out = if clipping { LeftOut::default() } else { LeftOut { hidden: omit, clear: !whole } };
    let among_members = left_out.in_members(n);
    let other_art = |c: &Arc<Node>| {
        let mut runs = vec![];
        add_runs(c, sketched, among_members, &mut runs);
        runs.contains(&false)
    };
    let instance = matches!(n.kind, NodeKind::SymbolInstance { .. });
    let effects = n
        .appearance
        .effects
        .iter()
        .any(|e| e.visible && !vectorcraft_effects::is_raster(&e.id) && !(instance && vectorcraft_effects::is_pathfinder(&e.id)));
    let paints = || n.appearance.items.iter().any(|i| i.visible() && vectorcraft_effects::paints_when_shown(i));
    let takes_in = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => !clipping && effects && !sketched.only.contains_key(symbol),
        NodeKind::Layer { .. } | NodeKind::Group { .. } if clipping => {
            (vectorcraft_effects::has_geometry(&n.appearance.effects) || vectorcraft_effects::cuts_members(n))
                && has_template_child(n, sketched)
                && vectorcraft_effects::clip_members(n).any(|(_, c)| !matches!(c.kind, NodeKind::SymbolInstance { .. }) && other_art(c))
        }
        NodeKind::Layer { .. } | NodeKind::Group { .. } => {
            (effects || paints() || n.is_compound_shape()) && draws_beside_templates(n, sketched, left_out)
        }
        _ => false,
    };
    if takes_in && comes_apart(n, sketched, whole, left_out).is_none() {
        return true;
    }
    let whole = whole || !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
    if clipping {
        return vectorcraft_effects::clip_members(n).any(|(_, c)| loses_appearance(c, sketched, whole, omit, true));
    }
    let clip = n.clipping_path_index();
    n.children().into_iter().flatten().enumerate().any(|(i, c)| loses_appearance(c, sketched, whole, omit, Some(i) == clip))
}

/// Does layer or group `n` hold template layers and draw other art too, of its members, of its clipping path
/// or of its own? Members that are `left_out` do not count.
fn draws_beside_templates(n: &Node, sketched: &Sketched, left_out: LeftOut) -> bool {
    let among_members = left_out.in_members(n);
    let other_art = |c: &Arc<Node>| {
        let mut runs = vec![];
        add_runs(c, sketched, among_members, &mut runs);
        runs.contains(&false)
    };
    let clip = n.clipping_path();
    // The fills and strokes of a clipping group draw in the region it clips to, whatever it holds.
    let region_paints = clip.is_some() && n.appearance.items.iter().any(|i| i.visible() && vectorcraft_effects::paints_when_shown(i));
    let clip_paints = || {
        let paint = clip.filter(|clip| clip.opacity > 0.0).map(|clip| vectorcraft_effects::shown_clip_paint(clip));
        paint.is_some_and(|p| p.background.is_some() || p.fill.is_some() || p.stroke.is_some())
    };
    has_template_child(n, sketched) && (region_paints || clip_paints() || unclipping_children(n).any(other_art))
}

/// Add to `lost` the objects in `n` whose raster effects [`clear_templates`] leaves out, where other art
/// beside the template layers has them. `whole` and `omit` as in [`loses_appearance`]. A clipping path
/// draws no such effects.
fn add_lost_raster(n: &Arc<Node>, sketched: &Sketched, whole: bool, omit: bool, lost: &mut Vec<Arc<Node>>) {
    if !is_written(n, omit) || !holds_template(n, sketched) {
        return;
    }
    let left_out = LeftOut { hidden: omit, clear: !whole };
    let takes_in = vectorcraft_effects::has_raster_effects(n)
        && match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => !sketched.only.contains_key(symbol),
            NodeKind::Layer { .. } | NodeKind::Group { .. } => draws_beside_templates(n, sketched, left_out),
            _ => false,
        };
    if takes_in && comes_apart(n, sketched, whole, left_out).is_none() {
        lost.push(n.clone());
    }
    let whole = whole || !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
    unclipping_children(n).for_each(|c| add_lost_raster(c, sketched, whole, omit, lost));
}

/// Does an effect take hidden objects out of symbol art left intact for overrides or 9-slice guides
/// ([`vectorcraft_effects::remakes_members`])? `whole` as in [`clear_templates`], `omit` as in
/// [`is_written`].
fn loses_hidden(doc: &Document, n: &Node, sketched: &Sketched, whole: bool, omit: bool) -> bool {
    let (NodeKind::Layer { .. } | NodeKind::Group { .. }) = &n.kind else {
        return replaces_hidden_members(n, omit, Applied::written(doc), false);
    };
    let mut members = art_children(n);
    if !is_written(n, omit) {
        return false;
    }
    if Applied::written(doc).remakes(n) {
        if !has_template_child(n, sketched) {
            return members.any(|c| has_hidden_art(c));
        }
        // The part without the template layers keeps the effect. The ids of the part do not matter here.
        if comes_apart(n, sketched, whole, LeftOut::from_file(omit)).is_some()
            && members.clone().any(|c| has_hidden_art(&part_of(c, sketched, false, &mut || c.id)))
        {
            return true;
        }
    }
    members.any(|c| loses_hidden(doc, c, sketched, whole, omit))
}

/// Keep the hidden objects in the layers and groups of `doc` that an effect draws other art in place of
/// ([`vectorcraft_effects::remakes_members_expanded`]) as hidden art beside that art, for a caller that
/// expands appearances before [`export_legacy_ai`]. Returns whether some are lost ([`HIDDEN`]) that the
/// file would hold, and whether some are lost that `hidden` leaves out, including in live objects and in
/// symbols expanded as art by an instance's appearance. [`keep_hidden_in`] is for the other symbols.
pub fn keep_hidden_members(doc: &mut Document, hidden: HiddenObjects) -> (bool, bool) {
    let omits = |layer: &Node| hidden == HiddenObjects::Omit && layer.visible;
    let (mut lost, mut omitted) = (false, false);
    let applied = Applied::expanded(doc);
    if !doc.symbols.is_empty() {
        let boxes = doc.symbol_boxes();
        for (omit, report) in [(false, &mut lost), (true, &mut omitted)] {
            let layers = doc.layers.iter().filter(|l| omits(l) == omit).collect();
            *report = loses_hidden_symbol_art(applied, &boxes, None, layers, omit);
        }
    }
    if !doc.layers.iter().any(|layer| applied.endangers_hidden(layer)) {
        return (lost, omitted);
    }
    let source = doc.clone();
    let applied = Applied::expanded(&source);
    let boxes = source.symbol_boxes();
    let mut layers = std::mem::take(&mut doc.layers);
    let mut new_id = || doc.alloc_id();
    let mut templates = HashSet::new();
    let mut left = vectorcraft_effects::MAX_LOOKED_AT;
    let mut shows = Shows { doc: &source, boxes: &boxes, left: &mut left };
    for layer in &mut layers {
        if omits(layer) {
            omitted |= replaces_hidden_members(layer, true, applied, false);
        } else {
            lost |= keep_hidden(&mut shows, layer, &mut templates, &mut new_id, applied);
        }
    }
    doc.layers = layers;
    doc.drop_lookup_cache();
    (lost, omitted)
}

/// [`keep_hidden_members`] in `art`, which takes the place of a symbol instance in a layer of `doc`. With
/// `omit` the file leaves out the hidden objects there, and `art` stays as it is. The objects looked at to
/// find what `art` shows come off `left`, which starts at [`vectorcraft_effects::MAX_LOOKED_AT`] and which
/// the instances of one file share. `index` looks up the symbols of `doc`. Returns whether some hidden
/// objects are lost.
pub fn keep_hidden_in(doc: &mut Document, art: &mut Arc<Node>, omit: bool, left: &mut usize, index: &SymbolIndex) -> bool {
    let applied = Applied::expanded(doc);
    let boxes = doc.symbol_boxes_by(index);
    let lost = loses_hidden_symbol_art(applied, &boxes, None, vec![&*art], omit);
    if omit {
        return lost || replaces_hidden_members(art, true, applied, false);
    }
    if !applied.endangers_hidden(art) {
        return lost;
    }
    // `doc` gives the new ids afterwards, as it is read meanwhile.
    let mut next = doc.peek_next_id();
    let mut new_id = || {
        let id = NodeId(next);
        next = next.saturating_add(1);
        id
    };
    let in_art = keep_hidden(&mut Shows { doc, boxes: &boxes, left }, art, &mut HashSet::new(), &mut new_id, applied);
    drop(boxes);
    doc.raise_next_id(next);
    lost || in_art
}

/// Does drawing an instance in `roots` as other art, or expanding it as the art of its symbol, drop hidden
/// objects in that art? `boxes` finds the symbols by name. For omissions, `source` supplies art emptied before
/// baking. Instances are expanded only where `applied` expands appearances.
fn loses_hidden_symbol_art(applied: Applied<'_>, boxes: &SymbolBoxes<'_>, source: Option<&Document>, roots: Vec<&Arc<Node>>, omit: bool) -> bool {
    use vectorcraft_doc::symbol_overrides::root_shown;

    let (mut cut, mut reshaped) = (vec![], vec![]);
    for root in roots {
        expanding_instances(root, omit, applied, (false, false), &mut cut, &mut reshaped);
    }
    let art_of = |name: &str| boxes.symbol(name).map(|s| &s.art);
    let mut cut = symbols_shown_with(cut, Some(true), false, art_of);
    let reshaped = if applied.expands { symbols_shown_with(reshaped, Some(omit), false, art_of) } else { HashSet::new() };
    if cut.is_empty() && reshaped.is_empty() {
        return false;
    }
    let inside = Applied { reshapes: true, ..applied };
    if !reshaped.is_empty() {
        let arts: Vec<_> = reshaped.iter().filter_map(|name| art_of(name)).map(root_shown).collect();
        let mut cut_inside = vec![];
        for art in &arts {
            expanding_instances(art, omit, inside, (false, true), &mut cut_inside, &mut vec![]);
        }
        cut.extend(symbols_shown_with(cut_inside, Some(true), false, art_of));
    }
    let loses = |boxes: &SymbolBoxes<'_>| {
        cut.iter().chain(reshaped.difference(&cut)).any(|name| {
            let Some(symbol) = boxes.symbol(name) else { return false };
            let art = root_shown(&symbol.art);
            if cut.contains(name) { has_hidden_art(&art) } else { replaces_hidden_members(&art, omit, inside, false) }
        })
    };
    loses(boxes) || (omit && source.is_some_and(|doc| loses(&doc.symbol_boxes())))
}

/// Can the instance's own appearance require expanding its symbol as art?
fn instance_expands_as_art(n: &Node) -> bool {
    use vectorcraft_effects as effects;

    effects::has_geometry(&n.appearance.effects)
        || effects::has_item_geometry(n)
        || effects::has_adjustment(n)
        || effects::has_solid(n)
        || effects::has_revolve(n)
        || effects::addons::halftone::has_halftone(n)
        || n.appearance.items.iter().any(effects::paints)
        || !n.extras().symbol_overrides.is_empty()
        || n.extras().repeater_color.is_some()
        || vectorcraft_doc::symbol_overrides::scales_art_strokes(n)
        || (effects::has_instance_row_raster(n)
            && std::iter::once(n.appearance.effects.as_slice())
                .chain(n.appearance.items.iter().filter(|i| effects::draws_effects(n, i)).map(|i| i.effects().as_slice()))
                .flat_map(effects::raster_effects)
                .all(|fx| fx.is_below()))
}

/// Collect in `cut` the instances in `n` that other art is drawn in place of ([`Applied::remakes`]), by
/// their own effects or those of an object around them (`replacing`). `reshaped` gets the others that an
/// expansion of `applied` makes art of, by their own appearance or by the effects of a layer or group
/// around them (`reached`). The effects around a template layer leave it out.
fn expanding_instances<'a>(
    n: &'a Arc<Node>,
    omit: bool,
    applied: Applied<'_>,
    (replacing, reached): (bool, bool),
    cut: &mut Vec<&'a Arc<Node>>,
    reshaped: &mut Vec<&'a Arc<Node>>,
) {
    if !is_written(n, omit) {
        return;
    }
    let template = n.is_template();
    let (reached, applied) = (reached && !template, applied.at_template(template));
    let replacing = (replacing && n.visible && !template) || applied.remakes(n);
    match &n.kind {
        NodeKind::SymbolInstance { .. } if replacing => cut.push(n),
        NodeKind::SymbolInstance { .. } if reached || (applied.expands && instance_expands_as_art(n)) => reshaped.push(n),
        NodeKind::Layer { .. } | NodeKind::Group { .. } => {
            let effects = &n.appearance.effects;
            let reached = reached || vectorcraft_effects::reaches_instances(effects) || vectorcraft_effects::color_map(effects).is_some();
            for child in art_children(n) {
                expanding_instances(child, omit, applied.in_members(n), (replacing, reached), cut, reshaped);
            }
        }
        _ => {
            for source in live_sources(n) {
                expanding_instances(source, omit, applied.in_sources(), (replacing, applied.reshapes), cut, reshaped);
            }
        }
    }
}

/// How the effects of the art that [`keep_hidden`] looks at are applied.
#[derive(Clone, Copy)]
struct Applied<'a> {
    /// The document that the art is in.
    doc: &'a Document,
    /// Its appearances are expanded before the writer gets it ([`keep_hidden_members`]), raster effects
    /// included. [`bake_written`] applies only the others.
    expands: bool,
    /// An effect of a layer or group around it reshapes it, which makes plain art of live objects.
    reshapes: bool,
}

impl<'a> Applied<'a> {
    /// By the writer, to the art of `doc`.
    fn written(doc: &'a Document) -> Self {
        Self { doc, expands: false, reshapes: false }
    }

    /// By expanding the appearances of the layers of `doc`, or of art that takes the place of an instance.
    fn expanded(doc: &'a Document) -> Self {
        Self { expands: true, ..Self::written(doc) }
    }

    /// Does `n` draw other art in place of everything in it, hidden objects included? Its effects leave the
    /// template layers in it out, so what those hold does not keep a 3D effect from taking the other art.
    fn remakes(self, n: &Node) -> bool {
        let remakes = if self.expands { vectorcraft_effects::remakes_members_expanded } else { vectorcraft_effects::remakes_members };
        let sketched = || n.children().into_iter().flatten().any(|c| holds(c, &Node::is_template));
        if !vectorcraft_effects::exports_three_d(n) || !sketched() {
            return remakes(Some(self.doc), n);
        }
        let mut art = [Arc::new(n.clone())];
        Document::empty_template_sublayers(&mut art);
        let [art] = art;
        remakes(Some(self.doc), &art)
    }

    /// This for an object that is a template layer or not. The effects around a template layer leave it out.
    fn at_template(self, template: bool) -> Self {
        Self { reshapes: self.reshapes && !template, ..self }
    }

    /// This for the members of layer or group `n`.
    fn in_members(self, n: &Node) -> Self {
        Self { reshapes: self.reshapes || vectorcraft_effects::has_geometry(&n.appearance.effects), ..self }
    }

    /// This for what a live object makes its art from ([`live_sources`]): the raster effects in it are applied
    /// only where that object becomes plain art.
    fn in_sources(self) -> Self {
        Self { expands: self.expands && self.reshapes, ..self }
    }

    /// Can hidden art in `n` be lost: is an object in it hidden, and does one draw other art in place of what
    /// it holds ([`Self::remakes`])?
    fn endangers_hidden(self, n: &Node) -> bool {
        holds(n, &|c| !c.visible) && holds(n, &|c| self.remakes(c))
    }
}

/// Is `n`, or an object in it, one for which `is` is true?
fn holds(n: &Node, is: &dyn Fn(&Node) -> bool) -> bool {
    let found = n.try_walk(&mut |c| if is(c) { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) });
    found.is_break()
}

/// Is hidden art in `n` lost when an effect replaces its members or an ancestor's members?
/// `replacing` tracks replacement by an ancestor. `omit` is as in [`is_written`].
fn replaces_hidden_members(n: &Node, omit: bool, applied: Applied<'_>, replacing: bool) -> bool {
    let template = n.is_template();
    let replacing = replacing && !template;
    if replacing && is_hidden_art(n) {
        return true;
    }
    if !is_written(n, omit || replacing) {
        return false;
    }
    let applied = applied.at_template(template);
    let replacing = replacing || applied.remakes(n);
    match &n.kind {
        NodeKind::Layer { .. } | NodeKind::Group { .. } => {
            let inside = applied.in_members(n);
            art_children(n).any(|c| replaces_hidden_members(c, omit, inside, replacing))
        }
        _ => {
            let inside = applied.in_sources();
            live_sources(n).iter().any(|c| replaces_hidden_members(c, omit, inside, replacing))
        }
    }
}

/// What [`keep_hidden`] finds the shown art of a layer or group with.
struct Shows<'a, 'd> {
    doc: &'a Document,
    /// The sizes of the symbols in `doc`.
    boxes: &'a SymbolBoxes<'d>,
    /// How many objects can still be looked at to see whether they draw, which starts at
    /// [`vectorcraft_effects::MAX_LOOKED_AT`] for a file.
    left: &'a mut usize,
}

impl Shows<'_, '_> {
    /// Is the shown object `c` in the art that an effect draws in place of the members around it
    /// ([`Applied::remakes`])? Only what gives a shape takes part in a Pathfinder operation (`cuts`), and all
    /// that draws in the others.
    fn takes_in(&mut self, c: &Node, cuts: bool) -> bool {
        if cuts {
            let hook = |member: &Node| vectorcraft_effects::outline_object(Some(self.doc), member);
            return vectorcraft_effects::takes_part(Some(self.doc), c, Some(&hook));
        }
        vectorcraft_effects::art_draws(self.doc, c, false, self.left, &mut |_, _, _| None)
    }

    /// Do `rows`, fills and strokes of layer or group `n`, draw on the shape of a member ([`gives_shape`])?
    fn paints(&mut self, n: &Node, rows: &[AppearanceItem]) -> bool {
        !rows.is_empty()
            && art_children(n).any(|c| gives_shape(c))
            && rows.iter().any(|row| vectorcraft_effects::item_draws(self.doc, n, row, self.left, &mut |_, _, _| None))
    }

    /// Do the effects of layer or group `n` draw a background under what it holds, also where that draws
    /// nothing, as a white Rasterize does? An image has it around hidden objects too, and not around guides.
    /// Measuring looks at all the objects in `n`, and past the limit it counts as drawing one.
    fn draws_background(&mut self, n: &Node) -> bool {
        if !vectorcraft_effects::paints_without_input(&n.appearance.effects) {
            return false;
        }
        let rest = self.left.checked_sub(n.count_with_masks());
        *self.left = rest.unwrap_or(0);
        rest.is_none() || n.without_guides().as_ref().unwrap_or(n).visual_bounds_with(self.boxes).is_some()
    }

    /// Does layer or group `n` draw Crop Marks around what it holds?
    fn draws_marks(&mut self, n: &Node) -> bool {
        vectorcraft_effects::crop_marks_draw(self.doc, n, self.left)
    }
}

/// Keep the hidden objects in each layer or group in `n` that draws other art in place of its members
/// ([`Applied::remakes`]) as hidden art beside it: below it those before the first thing it shows
/// ([`split_hidden`]), and above it the others. Those above it also go above its fills and strokes. They keep
/// their own effects, without those of the objects around them. A hidden unpainted rectangle takes the place
/// of each in the operation, whose effects can be measured by all of its objects. `templates` as in
/// [`clear_templates`]: an object that is one of them has a holder that is one then. Before an expansion of
/// `applied`, a container with another template layer in it keeps its structure, and its template layers are
/// prepared separately.
/// Returns whether hidden art is lost, in live objects included, whose own art stays as it is
/// ([`replaces_hidden_members`]).
fn keep_hidden(
    shows: &mut Shows<'_, '_>,
    n: &mut Arc<Node>,
    templates: &mut HashSet<NodeId>,
    new_id: &mut dyn FnMut() -> NodeId,
    applied: Applied<'_>,
) -> bool {
    if n.opacity <= 0.0 || !applied.endangers_hidden(n) {
        return false;
    }
    let applied = applied.at_template(n.is_template());
    let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &n.kind else {
        return replaces_hidden_members(n, false, applied, false);
    };
    if !applied.remakes(n) {
        let inside = applied.in_members(n);
        let mut lost = false;
        for c in art_children_mut(Arc::make_mut(n)) {
            lost |= keep_hidden(shows, c, templates, new_id, inside);
        }
        return lost;
    }
    if applied.expands {
        let mut protected = false;
        for child in children {
            child.walk(&mut |c| protected |= c.is_template());
        }
        if protected {
            let mut lost = art_children(n).any(|c| has_hidden_art(c));
            visit_outer_templates(n, &mut |c| lost |= keep_hidden(shows, c, templates, new_id, applied));
            return lost;
        }
    }
    let (mut below, mut above) = (vec![], vec![]);
    let cuts = vectorcraft_effects::cuts_members(n);
    let mut lost = split_hidden(shows, n, cuts, &mut false, &mut below, &mut above, new_id);
    if below.is_empty() && above.is_empty() {
        return lost;
    }
    for c in below.iter_mut().chain(&mut above) {
        lost |= keep_hidden(shows, c, templates, new_id, applied);
    }
    let mut art = Node::clone(n);
    let mut holder = holder_of(&mut art, new_id);
    if templates.remove(&art.id) {
        templates.insert(holder.id);
    }
    let was_layer = art.is_layer();
    if art.clips() {
        if let NodeKind::Layer { template, .. } = &mut art.kind {
            *template = false;
        }
        // The clipping path of a layer clips its hidden objects too.
        for members in [&mut below, &mut above] {
            *members = hidden_group_or_loss(&art, std::mem::take(members), new_id, &mut lost).into_iter().collect();
        }
    } else if was_layer {
        let children = art.children_mut().map(std::mem::take).unwrap_or_default();
        art.kind = NodeKind::Group { children, clip: false };
    }
    let regrouped = was_layer && !art.is_layer();
    for c in art_children_mut(&mut art) {
        with_hidden_areas(c, regrouped, shows.boxes, new_id);
    }
    if let Some(children) = holder.children_mut() {
        *children = below.into_iter().chain([Arc::new(art)]).chain(above).collect();
    }
    *n = Arc::new(holder);
    lost
}

/// Visit the outermost template layers among a layer or group's members, skipping clipping paths.
fn visit_outer_templates(n: &mut Arc<Node>, visit: &mut impl FnMut(&mut Arc<Node>)) {
    let clip = n.clipping_path_index();
    if matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
        for (_, c) in Arc::make_mut(n).children_mut().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip) {
            if c.is_template() {
                visit(c);
            } else {
                visit_outer_templates(c, visit);
            }
        }
    }
}

/// Is `n`, which is not a clipping path, a hidden object that the file holds something of when it
/// includes hidden objects?
fn is_hidden_art(n: &Node) -> bool {
    !n.visible && n.opacity > 0.0 && !n.is_ruler_guide() && n.children().is_none_or(|ch| !ch.is_empty())
}

/// The index of the clipping path, Shaper source, or Image Trace source bitmap among the children of `n`.
fn source_child(n: &Node) -> Option<usize> {
    let trace_source = || n.extras().trace.is_some() && n.children().and_then(|c| c.first()).is_some_and(|c| matches!(c.kind, NodeKind::Image(_)));
    n.clipping_path_index().or_else(|| (n.extras().shaper.is_some() || trace_source()).then_some(0))
}

/// The children of `n` other than its [`source_child`].
fn art_children(n: &Node) -> impl Iterator<Item = &Arc<Node>> + Clone {
    let source = source_child(n);
    n.children().into_iter().flatten().enumerate().filter(move |(i, _)| Some(*i) != source).map(|(_, c)| c)
}

/// [`art_children`], to change.
fn art_children_mut(n: &mut Node) -> impl Iterator<Item = &mut Arc<Node>> {
    let source = source_child(n);
    n.children_mut().into_iter().flatten().enumerate().filter(move |(i, _)| Some(*i) != source).map(|(_, c)| c)
}

/// The children of `n` other than its clipping path.
fn unclipping_children(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    let clip = n.clipping_path_index();
    n.children().into_iter().flatten().enumerate().filter(move |(i, _)| Some(*i) != clip).map(|(_, c)| c)
}

/// The objects that live object `n` (a blend, repeat, envelope or Intertwine group) makes its art from. Only
/// the outline of a Repeater's boundary is used, so that is not one. None for any other object.
fn live_sources(n: &Node) -> &[Arc<Node>] {
    match &n.kind {
        NodeKind::Repeat(repeat) => repeat.repeated(),
        NodeKind::Blend { children, .. } | NodeKind::Envelope { content: children, .. } | NodeKind::Intertwine { children } => children,
        _ => &[],
    }
}

/// Is `n` hidden art ([`is_hidden_art`]), or a shown layer, group or live object with some in it? A template
/// layer does not count, as an operation around it does not take in its art.
fn has_hidden_art(n: &Node) -> bool {
    let inside = || match &n.kind {
        NodeKind::Layer { .. } | NodeKind::Group { .. } => art_children(n).any(|c| has_hidden_art(c)),
        _ => live_sources(n).iter().any(|c| has_hidden_art(c)),
    };
    !n.is_template() && (is_hidden_art(n) || (is_written(n, true) && inside()))
}

/// Does `n` give the fills and strokes of its container a shape to paint ([`vectorcraft_effects::member_shapes`])?
/// An object at 0% opacity gives its shape too. Hidden objects, template layers, images and symbol instances give
/// none. A live object counts without a look at its art.
fn gives_shape(n: &Node) -> bool {
    if !n.visible || n.is_template() {
        return false;
    }
    match &n.kind {
        NodeKind::Layer { .. } | NodeKind::Group { .. } if !n.clips() && !n.is_compound_shape() => art_children(n).any(|c| gives_shape(c)),
        _ => vectorcraft_doc::live::is_live(n) || vectorcraft_effects::holds_shapes(n),
    }
}

/// Collect the hidden objects in layer or group `n` in `below` until an object that the art in place of them
/// takes in ([`Shows::takes_in`]) is `shown`, and in `above` after it. A clipping path counts when it paints,
/// as without paint it has no place in the paint order. So do the fills and strokes of a layer or group, which
/// paint the shapes of its members, unpainted ones too, below its contents or above them, and what its effects
/// draw without paint: a background below its contents, and Crop Marks above them. A Pathfinder operation
/// (`cuts`) takes the shapes themselves. Returns whether hidden art is lost. That in live objects always is, as
/// it stays in them.
fn split_hidden(
    shows: &mut Shows<'_, '_>,
    n: &Node,
    cuts: bool,
    shown: &mut bool,
    below: &mut Vec<Arc<Node>>,
    above: &mut Vec<Arc<Node>>,
    new_id: &mut dyn FnMut() -> NodeId,
) -> bool {
    if n.opacity <= 0.0 {
        return false;
    }
    let mut lost = false;
    let clip = n.clipping_path().filter(|c| c.opacity > 0.0).map(|c| vectorcraft_effects::shown_clip_paint(c));
    let (under, over) = n.appearance.split_contents();
    *shown = *shown || (!cuts && shows.draws_background(n));
    *shown = *shown || clip.as_ref().is_some_and(|p| p.background.is_some() || p.fill.is_some()) || (!cuts && shows.paints(n, under));
    for c in art_children(n) {
        if is_hidden_art(c) {
            (if *shown { &mut *above } else { &mut *below }).push(c.clone());
        } else if is_written(c, true) {
            if matches!(c.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
                let (mut lower, mut upper) = (vec![], vec![]);
                lost |= split_hidden(shows, c, cuts, shown, &mut lower, &mut upper, new_id);
                below.extend(hidden_group_or_loss(c, lower, new_id, &mut lost));
                above.extend(hidden_group_or_loss(c, upper, new_id, &mut lost));
            } else {
                lost |= has_hidden_art(c);
                *shown = *shown || shows.takes_in(c, cuts);
            }
        }
    }
    *shown = *shown || clip.is_some_and(|p| p.stroke.is_some()) || (!cuts && (shows.paints(n, over) || shows.draws_marks(n)));
    lost
}

/// Clipping path `clip` with its effects and without paint. `None` when it still paints then, or when
/// the region it clips to is another one without its paint.
fn unpainted(clip: &Node) -> Option<Node> {
    if let Some(bare) = without_paint(clip) {
        return Some(bare);
    }
    let mut bare = clip.clone();
    for item in &mut bare.appearance.items {
        *item.paint_mut() = Paint::None;
    }
    if let NodeKind::Text(text) = &mut bare.kind {
        text.type_path_paint = None;
        for run in &mut text.runs {
            run.style.fill = Paint::None;
            run.style.stroke = Paint::None;
        }
    }
    let same = vectorcraft_effects::clip_outline(&bare).is_some_and(|region| Some(region) == vectorcraft_effects::clip_outline(clip));
    (same && without_paint(&bare).is_some()).then_some(bare)
}

/// `members`, hidden objects of layer or group `n`, in a hidden group with the name, locking,
/// transparency and clipping region of `n`. `None` for no members, and when `n` has nothing to clip by.
fn hidden_group(n: &Node, members: Vec<Arc<Node>>, new_id: &mut dyn FnMut() -> NodeId) -> Option<Arc<Node>> {
    if members.is_empty() {
        return None;
    }
    let clip = n.clips();
    let mut children = vec![];
    if clip {
        let path = n.clipping_path()?;
        if !can_gain_outline(path, true) && hides_clipped(path) {
            return None;
        }
        // Its effects stay, as they are not scaled with an instance around it. Where the region depends on
        // the paint, the group has the region that the clipping path has at the size of `n`.
        let mut region = unpainted(path).or_else(|| vectorcraft_effects::clip_region_path(path))?;
        vectorcraft_doc::random_transform::settle_own(&mut region);
        region.id = new_id();
        children.push(Arc::new(region));
    }
    children.extend(members);
    let mut group = Node::new(new_id(), NodeKind::Group { children, clip });
    group.name.clone_from(&n.name);
    (group.visible, group.locked, group.opacity, group.blend) = (false, n.locked, n.opacity, n.blend);
    if n.extras().mask.is_some() {
        group.extras_mut().mask.clone_from(&n.extras().mask);
    }
    Some(Arc::new(group))
}

/// [`hidden_group`] of `members`. Sets `lost` when there are members but no group, though the clipping
/// path of `n` can gain an outline: its paint can't be left out of the copy that the group would have.
fn hidden_group_or_loss(n: &Node, members: Vec<Arc<Node>>, new_id: &mut dyn FnMut() -> NodeId, lost: &mut bool) -> Option<Arc<Node>> {
    let held = !members.is_empty();
    let group = hidden_group(n, members, new_id);
    let clip = n.clipping_path();
    *lost |= held && group.is_none() && clip.is_some_and(|clip| can_gain_outline(clip, true));
    group
}

/// An unpainted object at 0% opacity with the given bounds.
fn unpainted_area(id: NodeId, bounds: Option<Rect>) -> Node {
    let mut area = match bounds {
        Some(bounds) => Node::path(id, craft_geom::shapes::rectangle(bounds), Appearance::default()),
        None => Node::group(id, vec![]),
    };
    area.opacity = 0.0;
    area
}

/// [`unpainted_area`], hidden.
fn hidden_area(id: NodeId, bounds: Option<Rect>) -> Arc<Node> {
    let mut area = unpainted_area(id, bounds);
    area.visible = false;
    Arc::new(area)
}

/// Replace hidden objects with hidden unpainted rectangles of the same size. `regrouped`: `n` is a member of a
/// layer that has become a group. A layer's hidden objects are in its visual bounds, which its Crop Marks go
/// around, and not in its geometric bounds, so the rectangle is in a layer of its own there and as large as the
/// object with its strokes. An object whose strokes reach past it has such a layer elsewhere too, beside the
/// rectangle of its own size. What live objects make their art from stays.
fn with_hidden_areas(n: &mut Arc<Node>, regrouped: bool, boxes: &SymbolBoxes, new_id: &mut dyn FnMut() -> NodeId) {
    if is_hidden_art(n) {
        let (own, with_strokes) = (n.geometric_bounds_with(boxes), n.visual_bounds_with(boxes));
        let mut areas = vec![];
        if !regrouped {
            areas.push(hidden_area(new_id(), own));
        }
        if regrouped || own != with_strokes {
            let mut layer = Node::layer(new_id(), "", vectorcraft_doc::LayerColor::Preset(0));
            (layer.visible, layer.opacity) = (false, 0.0);
            if let Some(members) = layer.children_mut() {
                members.push(hidden_area(new_id(), with_strokes));
            }
            areas.push(Arc::new(layer));
        }
        *n = match <[Arc<Node>; 1]>::try_from(areas) {
            Ok([area]) => area,
            Err(both) => {
                let mut group = Node::group(new_id(), both);
                (group.visible, group.opacity) = (false, 0.0);
                Arc::new(group)
            }
        };
        return;
    }
    if matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) && has_hidden_art(n) {
        for c in art_children_mut(Arc::make_mut(n)) {
            with_hidden_areas(c, false, boxes, new_id);
        }
    }
}

/// Take the art out of the hidden objects in `n` that the file leaves out, so that it takes nothing
/// from what an export may generate and place. They stay as hidden groups, which the writer still
/// reports. Images generate nothing and stay, and so do hidden objects that a clipping path, an effect
/// or a live object can use. `boxes`, for an `n` that is symbol art whose box 9-slice guides cut or the
/// art of a tile, measure the instances in it: each group then holds an unpainted rectangle as large as its object,
/// because that box takes in the hidden objects.
fn empty_hidden(n: &mut Arc<Node>, boxes: Option<&SymbolBoxes>) {
    let mut found = false;
    n.walk(&mut |c| found |= !c.visible);
    let container = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) && !n.is_compound_shape();
    let plain = n.appearance.items.is_empty() && n.appearance.effects.is_empty() && n.extras().shaper.is_none() && n.extras().graph.is_none();
    if !found || !container || !plain {
        return;
    }
    let clip = n.clipping_path_index();
    let Some(children) = Arc::make_mut(n).children_mut() else { return };
    for (_, c) in children.iter_mut().enumerate().filter(|(i, _)| Some(*i) != clip) {
        if c.visible {
            empty_hidden(c, boxes);
        } else if !c.is_ruler_guide() && !matches!(c.kind, NodeKind::Image(_)) && c.children().is_none_or(|ch| !ch.is_empty()) {
            let area = boxes.and_then(|boxes| {
                let mut area = Node::path(c.id, craft_geom::shapes::rectangle(c.geometric_bounds_with(boxes)?), Appearance::default());
                area.extras_mut().slicing_box = boxes.slicing_box(c);
                Some(Arc::new(area))
            });
            let mut emptied = Node::group(c.id, area.into_iter().collect());
            emptied.visible = false;
            emptied.opacity = c.opacity;
            *c = Arc::new(emptied);
        }
    }
}

/// Take the art that is not written out of the tiles of `patterns` ([`without_unwritten_bakes`]), that of the
/// hidden objects in those whose names `omits` is true for included ([`empty_hidden`]). `boxes` measure the
/// instances in it: the box of a tile's art, which takes in the hidden objects, decides how many tiles a fill
/// draws.
fn empty_unwritten_in_tiles(patterns: &mut [vectorcraft_doc::PatternDef], omits: &dyn Fn(&str) -> bool, boxes: &SymbolBoxes) {
    for pattern in patterns {
        let mut art = Arc::new(Node::group(NodeId(0), std::mem::take(&mut pattern.art)));
        if let Some(left) = without_unwritten_bakes(&art, true, boxes) {
            art = Arc::new(left);
        }
        if omits(&pattern.name) {
            empty_hidden(&mut art, Some(boxes));
        }
        pattern.art = Arc::make_mut(&mut art).children_mut().map(std::mem::take).unwrap_or_default();
    }
}

/// Does the file hold the art of a symbol instance or live object of `doc` ([`writes_live_object`])?
fn writes_live_objects(doc: &Document, hidden: HiddenObjects) -> bool {
    [false, true].into_iter().any(|in_hidden| {
        let live = LiveArt::of(doc, hidden, in_hidden);
        doc.layers.iter().any(|layer| layer.visible != in_hidden && writes_live_object(layer, hidden, in_hidden, &live))
    })
}

/// The names of the patterns and brushes of a document whose art holds a symbol instance or live object that
/// the file holds, itself or in the patterns and brushes that paint it.
#[derive(Default)]
struct LiveArt<'a> {
    tiles: HashSet<&'a str>,
    brushes: HashSet<String>,
}

impl<'a> LiveArt<'a> {
    /// Those of `doc`. The other arguments are those of [`writes_live_object`]. Without patterns there are
    /// none: only tiles are baked, and the writer reports the symbols in the art of a brush itself.
    fn of(doc: &'a Document, hidden: HiddenObjects, in_hidden: bool) -> Self {
        let mut live = Self::default();
        if doc.patterns.is_empty() {
            return live;
        }
        let library: Vec<(String, Vec<Node>)> = vectorcraft_brush::library(doc).iter().map(|b| (b.name.clone(), brush_art(doc, b))).collect();
        live.find_brushes(&library, hidden, in_hidden);
        // Tiles nested deeper are written as one color.
        for _ in 0..vectorcraft_doc::pattern::MAX_TILE_DEPTH {
            let holds = |art: &[Arc<Node>]| art.iter().any(|n| writes_live_object(n, hidden, in_hidden, &live));
            let found: Vec<&str> = doc.patterns.iter().filter(|p| holds(&p.art)).map(|p| p.name.as_str()).collect();
            if found.len() == live.tiles.len() {
                break;
            }
            live.tiles = found.into_iter().collect();
            live.find_brushes(&library, hidden, in_hidden);
        }
        live
    }

    /// Find the brushes of `library`, given by name with the art they draw ([`brush_art`]), whose art holds
    /// one, with the tiles known so far.
    fn find_brushes(&mut self, library: &[(String, Vec<Node>)], hidden: HiddenObjects, in_hidden: bool) {
        let holds = |art: &[Node]| art.iter().any(|n| writes_live_object(n, hidden, in_hidden, self));
        let found = library.iter().filter(|(_, art)| holds(art)).map(|(name, _)| name.clone()).collect();
        self.brushes = found;
    }
}

/// The art of `brush` as a stroke of `doc` draws it: with plain strokes in place of brushed ones, and without
/// the symbol instances and pattern paints whose own art has a brushed stroke.
fn brush_art(doc: &Document, brush: &vectorcraft_brush::Brush) -> Vec<Node> {
    let drawn = |art: &Node| {
        let mut art = vectorcraft_brush::drawn_tile(doc, art)?;
        vectorcraft_brush::colorize(&mut art, vectorcraft_brush::Colorization::None, &Paint::None);
        Some(art)
    };
    brush.art().into_iter().filter_map(drawn).collect()
}

/// Does the file hold the art of a symbol instance or live object in `n`, outside other such objects?
/// `in_hidden`: `n` is in a hidden layer, which is written with the hidden objects in it. An object painted
/// with one of the patterns or drawn with one of the brushes of `live` counts too.
fn writes_live_object(n: &Node, hidden: HiddenObjects, in_hidden: bool, live: &LiveArt) -> bool {
    if !is_written(n, hidden == HiddenObjects::Omit && !in_hidden) {
        return false;
    }
    let live_paint = |p: &Paint| matches!(p, Paint::Pattern { pattern, .. } if live.tiles.contains(pattern.as_str()));
    if !live.tiles.is_empty() && written_paints(n).any(live_paint) {
        return true;
    }
    let written = |item: &AppearanceItem| vectorcraft_effects::paints(item) && item.opacity() > 0.0;
    if !live.brushes.is_empty() && brushed_strokes(n).any(|(item, brush)| written(item) && live.brushes.contains(brush)) {
        return true;
    }
    match &n.kind {
        NodeKind::Layer { .. } | NodeKind::Group { .. } => {
            // A clipping path is written as its outline. One without an outline hides the clipped art, and the
            // path that type is in still paints.
            let clip = n.clipping_path();
            let hides = std::cell::LazyCell::new(|| clip.is_some_and(|clip| hides_clipped(clip)));
            let omit = hidden == HiddenObjects::Omit && !in_hidden;
            let painted_clip = || {
                clip.filter(|clip| is_written(clip, omit)).is_some_and(|clip| {
                    // The parts of a group of the path's pieces are groups with paints on their members.
                    let vectorcraft_doc::node::ClipPaint { background, fill, stroke } = clip.clip_paint();
                    let live_part = |part: Option<Node>| part.is_some_and(|part| writes_live_object(&part, hidden, in_hidden, live));
                    live_part(background) || ((live_part(fill) || live_part(stroke)) && !*hides)
                })
            };
            (unclipping_children(n).any(|c| writes_live_object(c, hidden, in_hidden, live)) && !*hides) || painted_clip()
        }
        NodeKind::Image(_) => n.is_distorted_image(),
        NodeKind::SymbolInstance { .. }
        | NodeKind::Blend { .. }
        | NodeKind::Envelope { .. }
        | NodeKind::Mesh(_)
        | NodeKind::Repeat(_)
        | NodeKind::PlacedDocument(_)
        | NodeKind::Intertwine { .. } => true,
        // Type with inline graphics shows symbols too.
        NodeKind::Text(_) => vectorcraft_effects::inline_symbols(n).next().is_some(),
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::RulerGuide { .. } => false,
    }
}

/// Does an object that the file holds keep data that the file is written without ([`keeps_data`])? It is on
/// the layers, or in the art that the objects there show: of a symbol, a pattern's tile, a placed file or a
/// brush. `hidden`: what the file does with hidden objects.
fn writes_object_data(doc: &Document, hidden: HiddenObjects) -> bool {
    // The files are mounted for this search alone, with the brushes of theirs that draw their strokes.
    let _reads = doc.nest_placed_reads();
    let scoped = vectorcraft_brush::with_placed_brushes(doc);
    let mounted = scoped.with_placed_art();
    let omits = hidden == HiddenObjects::Omit;
    let mut art = WrittenObjects {
        // Names stand for the first of the symbols that have them.
        symbols: mounted.symbols.iter().rev().map(|s| (s.name.as_str(), &s.art)).collect(),
        doc: &mounted,
        brushes: Default::default(),
        left: vec![],
        seen: HashSet::new(),
        scales: HashMap::new(),
        strokes: HashSet::new(),
    };
    for layer in &mounted.layers {
        art.left.push((layer.clone(), Around { with_hidden: !omits || !layer.visible, ..Around::default() }, true));
    }
    art.any(keeps_data)
}

/// What the objects around an object mean for how the file holds it.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Around {
    /// Hidden objects are written, as in a hidden layer.
    with_hidden: bool,
    /// The object is the clipping path of a group, or is in it, and paints nothing there. Type gives its
    /// outlines without its inline graphics.
    only_clips: bool,
    /// Paths can be written with other ends and corners than the document has them with: reshaped
    /// ([`reshapes_art`]), blended, reflected or stretched, in the copies of a Repeat, in type as an inline
    /// graphic or along the stroke of a brush.
    redrawn: bool,
    /// Paths can be scaled or turned while their effects stay as they are, which can give a clipping path an
    /// outline ([`can_gain_outline`]).
    placed: bool,
    /// An effect or live object can use the outlines of the objects that clipping hides ([`uses_members`]).
    members_used: bool,
    /// A Pathfinder operation takes in the outlines of objects at 0% opacity.
    clear_used: bool,
    /// Crop Marks go around the objects, those that are hidden or at 0% opacity and images included.
    marked: bool,
    /// The object does not show, as it or one around it is hidden or at 0% opacity, and only its outline is used
    /// ([`Self::clear_used`], [`Self::marked`]).
    clear: bool,
}

/// Art outside the layers that an object shows.
#[derive(Clone, PartialEq, Eq, Hash)]
enum ShownArt {
    Symbol(String),
    /// A symbol as an instance with changes of its own shows it, those changes, and the bits of the scale that
    /// it gives the strokes ([`Node::art_stroke_scale`]).
    Instance(String, String, u64),
    Pattern(String),
    /// The file placed under this key.
    File(String),
}

/// The most stroke scales ([`Node::art_stroke_scale`]) that [`WrittenObjects`] looks at the art of one symbol
/// with.
const MAX_STROKE_SCALES: usize = 64;

/// The objects that a file of `doc` holds, on its layers and in the art that the objects there show.
/// The placed files are mounted in `doc` ([`Document::with_placed_art`]).
struct WrittenObjects<'a> {
    doc: &'a Document,
    symbols: HashMap<&'a str, &'a Arc<Node>>,
    brushes: vectorcraft_brush::BrushLookup,
    /// The objects still to visit. The last value: an object is written also when it is hidden itself, as
    /// the root of a symbol's art is.
    left: Vec<(Arc<Node>, Around, bool)>,
    seen: HashSet<(ShownArt, Around)>,
    /// The bits of the stroke scales, other than 1, that each symbol's art was added with, by its name.
    scales: HashMap<String, HashSet<u64>>,
    /// The brush tiles added: the key of the placed file that the brush is from, if any, its name and the
    /// number of the tile ([`vectorcraft_brush::Brush::drawn_art`]).
    strokes: HashSet<(Option<Arc<str>>, String, usize, Around)>,
}

impl WrittenObjects<'_> {
    /// Does `wants` hold for one of the objects?
    fn any(&mut self, wants: impl Fn(&Node) -> bool) -> bool {
        while let Some((n, around, root)) = self.left.pop() {
            // Ruler guides are kept in the document's native copy only.
            // A Pathfinder operation takes in no hidden objects and no images. Crop Marks go around all of them.
            let taken_in = around.marked || ((n.visible || root) && !matches!(n.kind, NodeKind::Image(_)));
            let clear_used = around.clear_used && taken_in;
            let hidden = !n.visible && !root && !around.with_hidden;
            let left_out = LeftOut { hidden: hidden && !around.marked, clear: !clear_used && !around.marked };
            if n.is_ruler_guide() || left_out.has(&n) || (around.clear && !clear_used && !around.marked) {
                continue;
            }
            if wants(&n) || lends_outline(&n, &wants) {
                return true;
            }
            let redrawn = around.redrawn || reshapes_art(&n) || matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_));
            let around = Around {
                redrawn,
                members_used: around.members_used || uses_members(&n),
                clear_used: clear_used || vectorcraft_effects::has_pathfinder(&n),
                marked: around.marked || vectorcraft_effects::has_crop_marks(&n),
                clear: around.clear || hidden || n.opacity <= 0.0,
                ..around
            };
            // The members of a compound path give it their outlines and are not painted themselves.
            let hides = |clip: &Arc<Node>| !around.members_used && !can_gain_outline(clip, around.placed) && hides_clipped(clip);
            if let Some(clip) = n.clipping_path().filter(|clip| hides(clip)) {
                // Nothing to clip by hides the clipped art. The path that the type is in still paints, and so do the
                // strokes and Crop Marks over the clipped art.
                let shown = written_of_empty_clip(clip, around.with_hidden);
                self.left.extend(shown.map(|clip| (clip, Around { only_clips: true, ..around }, false)));
            } else if !matches!(n.kind, NodeKind::Compound { .. }) {
                let (clip, frame) = (n.unpainted_clip_index(), n.clipping_path());
                let children = n.children().into_iter().flatten().enumerate();
                self.left.extend(children.map(|(i, c)| {
                    let only_clips = around.only_clips || Some(i) == clip;
                    // Crop Marks go around the clipping path, not around the art that it clips.
                    let marked = around.marked && frame.is_none_or(|frame| Arc::ptr_eq(frame, c));
                    (c.clone(), Around { only_clips, marked, ..around }, false)
                }));
            }
            self.add_shown_by(&n, around);
        }
        false
    }

    /// Adds the art that `n` itself shows. A brush with art takes the place of its stroke's paint. An object of
    /// which only the outline is used ([`Around::clear`]) shows no pattern or brush.
    fn add_shown_by(&mut self, n: &Node, around: Around) {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => {
                let around = Around { redrawn: around.redrawn || !keeps_corners(*xf), placed: around.placed || !only_moves(*xf), ..around };
                self.add_instance(n, symbol, around);
            }
            NodeKind::PlacedDocument(p) => self.add(ShownArt::File(p.key.clone()), Around { placed: true, ..around }),
            // Type with inline graphics is written as its outlines and the art of the graphics, which the type can
            // turn and stretch. Those that don't fit in the type's frame are not written.
            NodeKind::Text(t) if !around.only_clips && vectorcraft_effects::inline_symbols(n).next().is_some() => {
                let t = self.doc.inline_resolved(t);
                for graphic in &vectorcraft_text::laid_out(&t).inlines {
                    if let Some(art) = t.runs.get(graphic.run).and_then(|r| r.inline.as_ref()) {
                        self.add(ShownArt::Symbol(art.symbol.clone()), Around { redrawn: true, placed: true, ..around });
                    }
                }
            }
            _ => {}
        }
        if around.clear {
            return;
        }
        for row in own_rows(n) {
            if !self.add_brush(n, row, around) {
                self.add_pattern(row.paint(), around);
            }
        }
        for paint in character_paints(n) {
            self.add_pattern(paint, around);
        }
    }

    /// Adds the art of `symbol` as its instance `n` shows it. Symbols nested in one another can have many
    /// stroke scales. Past [`MAX_STROKE_SCALES`] of one symbol, its art is taken at the scale of the symbol, and
    /// what its clipping paths hide counts too.
    fn add_instance(&mut self, n: &Node, symbol: &str, around: Around) {
        let Some(&art) = self.symbols.get(symbol) else { return };
        let (mut n, mut around) = (Cow::Borrowed(n), around);
        if vectorcraft_doc::symbol_overrides::scales_art_strokes(&n) {
            let scales = self.scales.entry(symbol.to_string()).or_default();
            let scale = n.art_stroke_scale().to_bits();
            if !scales.contains(&scale) && scales.len() >= MAX_STROKE_SCALES {
                n.to_mut().extras_mut().art_stroke_scale = None;
                around.members_used = true;
            } else {
                scales.insert(scale);
            }
        }
        let (changes, scale) = (&n.extras().symbol_overrides, n.art_stroke_scale());
        if changes.is_empty() && scale == 1.0 {
            self.add(ShownArt::Symbol(symbol.to_string()), around);
        } else if self.seen.insert((ShownArt::Instance(symbol.to_string(), format!("{changes:?}"), scale.to_bits()), around)) {
            self.left.push((Arc::new(vectorcraft_doc::symbol_overrides::dynamic_art(art, &n)), around, true));
        }
    }

    /// Adds the art of the pattern that `paint` is of.
    fn add_pattern(&mut self, paint: &Paint, around: Around) {
        if let Paint::Pattern { pattern, .. } = paint {
            self.add(ShownArt::Pattern(pattern.clone()), Around { placed: true, clear_used: false, marked: false, ..around });
        }
    }

    /// Adds the art of `shown`, once for each way that the objects around it are written.
    fn add(&mut self, shown: ShownArt, around: Around) {
        if !self.seen.insert((shown.clone(), around)) {
            return;
        }
        let art: Vec<Arc<Node>> = match &shown {
            ShownArt::Symbol(name) | ShownArt::Instance(name, ..) => self.symbols.get(name.as_str()).map(|art| (*art).clone()).into_iter().collect(),
            ShownArt::Pattern(name) => self.doc.pattern(name).map_or_else(Vec::new, |def| def.art.clone()),
            ShownArt::File(key) => self.doc.placed_file_art(key).map(Arc::new).into_iter().collect(),
        };
        let root = !matches!(shown, ShownArt::Pattern(_));
        self.left.extend(art.into_iter().map(|art| (art, around, root)));
    }

    /// Adds the art of the brush that `row`, a fill or stroke of `n`, is drawn with: of a Pattern brush the tiles
    /// that it can draw along the path, and all of them where the path is `redrawn`. A brush draws the root of its
    /// art also when that is hidden, without the hidden objects in it. `false` when `row` is drawn with its paint:
    /// a fill, or a stroke without a brush, with one that has no art, or with one that isn't there.
    fn add_brush(&mut self, n: &Node, row: &AppearanceItem, around: Around) -> bool {
        let AppearanceItem::Stroke(s) = row else { return false };
        let Some(name) = &s.brush else { return false };
        let Some((brush, stroke)) = self.brushes.resolved_stroke(self.doc, s).filter(|(brush, _)| brush.has_art()) else { return false };
        if s.opacity > 0.0 {
            let path = || if around.redrawn { None } else { n.stroke_path() };
            let inside = Around { with_hidden: false, redrawn: true, placed: true, clear_used: false, marked: false, ..around };
            for (tile, art) in brush.drawn_art(n, &stroke, path) {
                if self.strokes.insert((s.brush_placement.clone(), name.clone(), tile, inside)) {
                    self.left.push((Arc::new(art.clone()), inside, true));
                }
            }
        }
        true
    }
}

/// Does `wants` hold for an object whose outline the file of `n` has whether or not that object shows: a path
/// of the compound path `n`, or an object that shapes the region that `n` clips to?
fn lends_outline(n: &Node, wants: &impl Fn(&Node) -> bool) -> bool {
    (matches!(n.kind, NodeKind::Compound { .. }) && members_shape_region(n, wants))
        || n.clipping_path().is_some_and(|clip| shapes_region(clip, wants) && !hides_clipped(clip))
}

/// Does `wants` hold for `n`, a clipping path or an object in one, or for an object in it, that adds to the
/// region clipped to? Guides and symbol instances add nothing.
fn shapes_region(n: &Node, wants: &impl Fn(&Node) -> bool) -> bool {
    (wants(n) && !hides_clipped(n)) || members_shape_region(n, wants)
}

/// [`shapes_region`] of the members of `n`: all paths of a compound path, the clipping path of a clip group, and
/// the visible members of another group, a layer or a live object ([`vectorcraft_effects::clip_members`]).
fn members_shape_region(n: &Node, wants: &impl Fn(&Node) -> bool) -> bool {
    match &n.kind {
        NodeKind::Compound { children, .. } => children.iter().any(|c| c.path_data().is_some_and(|p| !p.is_empty()) && wants(c)),
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => {
            n.children().into_iter().flatten().any(|c| c.visible && shapes_region(c, wants))
        }
        _ => vectorcraft_effects::clip_members(n).any(|(_, c)| shapes_region(c, wants)),
    }
}

/// Do paths placed by `xf` keep their corners, each turning the same way: moved, turned or scaled alike in every
/// direction, and not reflected?
fn keeps_corners(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let size = a.abs().max(b.abs());
    size > 0.0 && (a - d).abs().max((b + c).abs()) <= 1e-9 * size
}

/// Does `xf` move paths without scaling or turning them?
fn only_moves(xf: Affine) -> bool {
    let [a, b, c, d, ..] = xf.as_coeffs();
    [a - 1.0, b, c, d - 1.0].iter().all(|v| v.abs() <= 1e-9)
}

/// Can `n` and the objects in it be written as other paths than they have: under an effect that reshapes or
/// recolors art, in perspective, or in an envelope?
fn reshapes_art(n: &Node) -> bool {
    let reshapes = |id: &str| !vectorcraft_effects::is_raster(id) && id != vectorcraft_effects::CROP_MARKS;
    matches!(n.kind, NodeKind::Envelope { .. })
        || n.is_compound_shape()
        || n.projection().is_some()
        || n.appearance.effects.iter().any(|e| e.visible && reshapes(&e.id))
}

/// The fills and strokes of `n` itself and of its type path that paint.
fn own_rows(n: &Node) -> impl Iterator<Item = &AppearanceItem> {
    let type_path = if let NodeKind::Text(t) = &n.kind { t.type_path_appearance() } else { None };
    let rows = std::iter::once(&*n.appearance).chain(type_path).flat_map(|a| &a.items);
    rows.filter(|item| vectorcraft_effects::paints(item))
}

/// The paints of the characters of `n`.
fn character_paints(n: &Node) -> impl Iterator<Item = &Paint> {
    let runs = if let NodeKind::Text(t) = &n.kind { t.runs.as_slice() } else { &[] };
    let characters = runs.iter().filter(|r| !r.text.is_empty()).map(|r| &r.style);
    characters.flat_map(|style| [Some(&style.fill), style.has_stroke().then_some(&style.stroke)]).flatten()
}

/// `doc` with the type that starts before its path at the path's start, where it is written, for the box
/// of the art.
fn with_type_on_its_path(doc: &Document) -> Cow<'_, Document> {
    let leads = |n: &Node| matches!(&n.kind, NodeKind::Text(t) if t.kind.starts_before_path());
    if !doc.any_node(leads) {
        return Cow::Borrowed(doc);
    }
    let mut placed = doc.clone();
    placed.edit_nodes_where(leads, |n| {
        if let NodeKind::Text(t) = &mut n.kind
            && let vectorcraft_doc::TextKind::OnPath { start, .. } = &mut t.kind
        {
            *start = 0.0;
        }
    });
    Cow::Owned(placed)
}

/// Write the legacy editing program and its PostScript wrapper, with the graphs drawn with graph designs
/// or series patterns as their art unless `designs_live`. With it comes a count its objects are never above, 0 when it
/// defines no design or pattern.
fn export_legacy_ai_inner(doc: &Document, o: &LegacyAiOptions, designs_live: bool) -> Result<(LegacyAiOutput, usize), String> {
    let board = doc.artboards.first().ok_or("the document has no artboard")?.rect;
    if !(board.is_finite() && board.width() > 0.0 && board.height() > 0.0) {
        return Err("the document has no artboard".into());
    }
    // Type in the document's composite fonts is drawn in them, whether or not an app has the document open.
    let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&doc.composite_fonts);
    let drawn = doc.with_open_fills_hidden();
    // Also adds the symbols, patterns and images that the art of placed documents uses, and the files
    // whose brushes draw its strokes.
    let scoped = vectorcraft_brush::with_placed_brushes(&drawn);
    let prepared = bake_written(&scoped, o.hidden);
    let doc = prepared.doc.as_ref().unwrap_or(&scoped);
    // The document is y down; art space y up from the artboard's left edge, its top on a whole point.
    let (width, height) = (board.width(), board.height());
    let top = if (height - height.round()).abs() < 1e-6 { height.round() } else { height.ceil() };
    let below = top - height;
    let to_art = Affine::new([1.0, 0.0, 0.0, -1.0, -board.x0, board.y1 + below]);
    let mut w = Writer::new(doc, to_art, o);
    w.designs_live = designs_live;
    let mut layers = 0usize;
    for layer in &doc.layers {
        if w.layer(layer) {
            layers += 1;
        }
        if w.hidden_layer(layer) {
            layers += 1;
        }
    }
    // The writer finds no symbol instance or live object where baking left plain art of one.
    let warned = w.warnings.iter().any(|warning| warning == LIVE);
    if prepared.doc.is_some() && !warned && writes_live_objects(&drawn, o.hidden) {
        w.warnings.push(LIVE.into());
    }
    prepared.raster_lost.iter().for_each(|n| w.note_raster_effects(n));
    if prepared.appearance_lost {
        w.warnings.push(TEMPLATE_BETWEEN.into());
    }
    if prepared.hidden_lost && !w.warnings.iter().any(|warning| warning == HIDDEN) {
        w.warnings.push(HIDDEN.into());
    }
    if prepared.hidden_omitted && !w.setting_notes.iter().any(|note| note == HIDDEN) {
        w.setting_notes.push(HIDDEN.into());
    }
    let placed = with_type_on_its_path(doc);
    let doc = &*placed;
    let symbols = doc.symbol_boxes();
    let art = doc
        .layers
        .iter()
        .filter(|l| l.visible)
        .filter_map(|l| l.visual_bounds_with(&symbols))
        .chain(stroke::without_lobe_fallback(|| vectorcraft_render::encode::output_bounds_as_held(doc)))
        .map(|b| to_art.transform_rect_bbox(b))
        .filter(|b| b.is_finite())
        .reduce(|a, b| a.union(b))
        .unwrap_or(Rect::new(0.0, below, width, top));
    let title = w.latin_name(&o.title, TITLE_AND_COLOR_NAMES);
    let mut s = String::new();
    s.push_str(PS_HEADER);
    s.push('\n');
    let _ = writeln!(s, "%%Creator: VectorCraft {}", env!("CARGO_PKG_VERSION"));
    ps::push_comment(&mut s, "%%Title: ", &latin_string(&title));
    if let Some(t) = o.created {
        let [y, mo, d, h, mi, _] = vectorcraft_doc::metadata::civil(t);
        let _ = writeln!(s, "%%CreationDate: ({mo}/{d}/{y:04}) ({h:02}:{mi:02})");
    }
    let _ = writeln!(s, "%%BoundingBox: {} {} {} {}", art.x0.floor() as i64, art.y0.floor() as i64, art.x1.ceil() as i64, art.y1.ceil() as i64);
    s.push_str("%%HiResBoundingBox: ");
    ps::push_nums(&mut s, &[art.x0, art.y0, art.x1, art.y1]);
    s.pop();
    s.push('\n');
    s.push_str("%%DocumentProcessColors: Cyan Magenta Yellow Black\n");
    for (i, (name, _)) in w.spots.iter().enumerate() {
        ps::push_comment(&mut s, if i == 0 { "%%DocumentCustomColors: " } else { ps::MORE }, &latin_string(name));
    }
    let color = |values: &[f32], name: &str| {
        let mut color = String::new();
        for v in values {
            ps::push_nums(&mut color, &[f64::from(*v)]);
        }
        color + &latin_string(name)
    };
    for (i, (name, full)) in w.spots.iter().filter(|(_, full)| full.rgb.is_none()).enumerate() {
        ps::push_comment(&mut s, if i == 0 { "%%CMYKCustomColor: " } else { ps::MORE }, &color(&full.cmyk, name));
    }
    for (i, (name, rgb)) in w.spots.iter().filter_map(|(name, full)| Some((name, full.rgb?))).enumerate() {
        ps::push_comment(&mut s, if i == 0 { "%%RGBCustomColor: " } else { ps::MORE }, &color(&rgb, name));
    }
    for (i, writer::Font { name, .. }) in w.fonts.iter().enumerate() {
        let _ = writeln!(s, "{} {name}", if i == 0 { "%%DocumentFonts:" } else { "%%+" });
    }
    s.push_str("%AI5_FileFormat 3\n%AI3_ColorUsage: Color\n");
    // An empty template box at the artboard's centre sets the ruler origin (§2.2).
    let (cx, cy) = (ps::num(width / 2.0), ps::num(below + height / 2.0));
    let _ = writeln!(s, "%AI3_TemplateBox: {cx} {cy} {cx} {cy}");
    let _ = writeln!(s, "%AI3_TileBox: 0 {} {} {}", ps::num(below), ps::num(width), ps::num(top));
    s.push_str("%AI3_DocumentPreview: None\n");
    let _ = writeln!(s, "%AI5_ArtSize: {} {}", ps::num(width), ps::num(height));
    s.push_str("%AI5_RulerUnits: 2\n");
    let _ = writeln!(s, "%AI5_NumLayers: {layers}");
    let _ = writeln!(s, "%%DocumentSuppliedResources: procset {PROCSET}");
    s.push_str("%%EndComments\n%%BeginProlog\n");
    s.push_str(PROLOG);
    s.push_str("%%EndProlog\n%%BeginSetup\n");
    s.push_str("VCLegacy begin\n");
    fonts(&mut s, &w.fonts);
    if !w.gradients.is_empty() {
        let _ = writeln!(s, "{} Bn", w.gradients.len());
        for (name, g) in &w.gradients {
            gradient_def(&mut s, &w, name, g);
        }
    }
    for text in w.design_definitions.values() {
        s.push_str(text);
    }
    s.push_str("%%EndSetup\n");
    s.push_str(&w.body);
    // The page trailer as the specification's script has it (§3); the document trailer takes the
    // prolog's dictionary off the dictionary stack (its procedure set termination, §3).
    s.push_str("%%PageTrailer\ngsave annotatepage grestore showpage\n%%Trailer\nend\n%%EOF\n");
    // Every object takes a line or more of the body besides comments and image data (`%`), and the reader
    // may count a fill it takes apart from its lines again with its points. An object of a definition,
    // counted twice, takes many bytes.
    let most = match w.design_definitions.values().map(String::len).sum::<usize>() {
        0 => 0,
        definitions => w.body.lines().filter(|l| !l.starts_with('%')).count().saturating_mul(2).saturating_add(definitions),
    };
    let out = LegacyAiOutput { bytes: s.into_bytes(), warnings: w.warnings, setting_notes: w.setting_notes, written_type: w.written_type };
    Ok((out, most))
}

#[cfg(test)]
mod tests;
