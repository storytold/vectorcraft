//! Legacy `.ai`, version 7: the PostScript-form Illustrator format, written so that apps that read
//! it get the document's layers, groups, compound paths and clipping groups as editable objects (a
//! PDF-compatible `.ai` without Illustrator's undocumented editing data opens in them as one
//! clipped group per page).
//!
//! The format is the one the published specification documents, and only that: Adobe Illustrator
//! File Format Specification, version 7.0 (23 February 1998), listed by PRONOM at
//! https://www.nationalarchives.gov.uk/PRONOM/fmt/423 (its specification link:
//! http://mercator.elte.hu/~saman/hu/okt/AI7FileFormat.pdf). Section numbers below are its. This
//! writer emits:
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
//!   Vertical Roman Alignment is written as `1 Tv` and `0 Tv`, and Tate-chu-yoko in horizontal
//!   type as a Kumi block recorded for later use, `1 TY` … `0 TY` (§15.3.4); neither operator is
//!   written for type that has neither mark. A paragraph's Force burasagari (binding punctuation)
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
//! one file per artboard and expand appearances first; what is left is written as the format can
//! hold it, each loss a warning: transparent objects are written opaque, sublayers become groups,
//! live objects and symbols their art, other graphs their art, strokes a plain line can't draw
//! their outlines, pattern fills their tiles clipped to the shape, freeform gradients their average
//! colour, elliptical
//! radial gradients circular (the gradient matrix is relative to a canvas the specification
//! doesn't size), transparent image pixels over white. Hidden objects go to a hidden layer of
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

use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Shape, SubPath, Vec2};
use vectorcraft_color::cms::Cms;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, Paint, Swatch};
use vectorcraft_doc::{
    AppearanceItem, AreaOptions, CharAlign, CharPosition, CharStyle, ColorMode, CompositeFont, Document, FillLayer, GlyphForm, ImageBlob,
    LeadingModel, Node, NodeKind, ParaDirection, ParaStyle, PathAlign, PathEffect, StrokeLayer, TextKind, TextObject, TextRun,
};
use vectorcraft_effects::stroke;

use crate::import::{JAPANESE, japanese_code, with_selectors};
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
pub const TYPE_ATTRIBUTES: &str = "type attributes legacy .ai files don't have (underline, strikethrough, optical kerning, small caps, superscript and subscript, Insert Aki, tsume, Character Alignment, OpenType features, alternate glyphs and East Asian glyph forms, Variable Font settings, optical margin alignment, System Layout, fractional widths off, area type options, type on a path's effect, alignment and spacing, an end bracket short of the path's end, subpaths after the first in an area type frame or a type path, space after paragraphs, tab leaders, decimal tabs aligned on a character other than a period, tab stops at the position of another, listed out of order, outside 0 to 100,000 pt or past 1,024 in a paragraph, a distance between default tab stops other than a half inch, glyph scaling, single word justification, hyphenation options other than the letters before and after a hyphen and the hyphen limit, word spacing, letter spacing and hyphenation values outside the ranges VectorCraft sets, languages other than the format's twelve hyphenation languages, bulleted and numbered lists, top-to-top leading, and in Japanese type Proportional Metrics, mojikumi, kinsoku and Regular burasagari settings, and a repeated character that Kurikaeshi Moji Shori draws at the start of a threaded frame) are left out";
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
const LIVE: &str = "symbols, blends, envelopes, meshes, repeats, placed documents, intertwines and distorted images are written as their art";
const DEEP_DISTORTED: &str =
    "images changed by Perspective Distort or Free Distort nested 8 deep in symbols and live objects are written as the nearest parallelogram";
const GRAPHS: &str = "graphs are written as their art, without their data or settings";
const SERIES_PAINT: &str = "some fills or strokes kept for graph series are left out";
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
    /// Copy transfers paths, not their object names. A loss other than names disqualifies
    /// the entire alternate format. Leave the other clipboard formats intact.
    pub fn into_clipboard_paths(self) -> Option<Vec<u8>> {
        (self.setting_notes.is_empty() && self.warnings.iter().all(|w| w == NAMES) && self.bytes.is_ascii()).then_some(self.bytes)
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
    Ok(out)
}

/// Write the legacy editing program and its PostScript wrapper, with the graphs drawn with graph designs
/// as their art unless `designs_live`. With it comes a count its objects are never above, 0 when it
/// defines no design.
fn export_legacy_ai_inner(doc: &Document, o: &LegacyAiOptions, designs_live: bool) -> Result<(LegacyAiOutput, usize), String> {
    let board = doc.artboards.first().ok_or("the document has no artboard")?.rect;
    if !(board.is_finite() && board.width() > 0.0 && board.height() > 0.0) {
        return Err("the document has no artboard".into());
    }
    // Type in the document's composite fonts is drawn in them, whether or not an app has the document open.
    let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&doc.composite_fonts);
    let drawn = doc.with_open_fills_hidden();
    // The symbols, patterns and images that the art of placed documents uses.
    let placed = drawn.with_placed_art();
    let doc = placed.as_ref();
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
    let symbols = doc.symbol_boxes();
    let art = doc
        .layers
        .iter()
        .filter(|l| l.visible)
        .filter_map(|l| l.visual_bounds_with(&symbols))
        .map(|b| to_art.transform_rect_bbox(b))
        .filter(|b| b.is_finite())
        .reduce(|a, b| a.union(b))
        .unwrap_or(Rect::new(0.0, below, width, top));
    let title = w.latin_name(&o.title, TITLE_AND_COLOR_NAMES);
    let mut s = String::new();
    s.push_str(PS_HEADER);
    s.push('\n');
    let _ = writeln!(s, "%%Creator: VectorCraft {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(s, "%%Title: {}", latin_string(&title));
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
        let _ = writeln!(s, "{} {}", if i == 0 { "%%DocumentCustomColors:" } else { "%%+" }, latin_string(name));
    }
    for (i, (name, full)) in w.spots.iter().filter(|(_, full)| full.rgb.is_none()).enumerate() {
        s.push_str(if i == 0 { "%%CMYKCustomColor: " } else { "%%+ " });
        ps::push_nums(&mut s, &full.cmyk.map(f64::from));
        let _ = writeln!(s, "{}", latin_string(name));
    }
    for (i, (name, rgb)) in w.spots.iter().filter_map(|(name, full)| Some((name, full.rgb?))).enumerate() {
        s.push_str(if i == 0 { "%%RGBCustomColor: " } else { "%%+ " });
        ps::push_nums(&mut s, &rgb.map(f64::from));
        let _ = writeln!(s, "{}", latin_string(name));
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
    Ok((LegacyAiOutput { bytes: s.into_bytes(), warnings: w.warnings, setting_notes: w.setting_notes }, most))
}

#[cfg(test)]
mod tests;
