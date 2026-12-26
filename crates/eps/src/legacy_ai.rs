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
//!   they change, and not for a file whose type has neither. Only the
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
//! and color adjustments that are left, in the art of symbols and live objects too, but not in that
//! of placed documents and pattern tiles. The rest is written as the format can hold it, each loss a
//! warning: transparent objects are written opaque, sublayers become groups,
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

use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Shape, SubPath, Vec2};
use vectorcraft_color::cms::Cms;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::{
    Appearance, AppearanceItem, AreaOptions, CharAlign, CharPosition, CharStyle, ColorMode, CompositeFont, Document, FillLayer, GlyphForm, ImageBlob,
    Justify, LeadingModel, Node, NodeId, NodeKind, ParaDirection, ParaStyle, PathAlign, PathEffect, StrokeLayer, Symbol, SymbolBoxes, TextKind,
    TextObject, TextRun,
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
pub(crate) use prolog::PROCSET;
use prolog::{PROLOG, PS_HEADER, fonts};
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
pub const TYPE_ATTRIBUTES: &str = "type attributes legacy .ai files don't have (underline, strikethrough, optical kerning, small caps, superscript and subscript, Insert Aki, tsume, Character Alignment, OpenType features, alternate glyphs and East Asian glyph forms, Variable Font settings, optical margin alignment, System Layout, fractional widths off, area type options, type on a path's effect, alignment and spacing, an end bracket short of the path's end, subpaths after the first in an area type frame or a type path, space after paragraphs, tabs, bulleted and numbered lists, top-to-top leading, and in Japanese type Proportional Metrics, mojikumi, kinsoku and Regular burasagari settings, and a repeated character that Kurikaeshi Moji Shori draws at the start of a threaded frame) are left out";
pub const DYNAMIC_TEXT: &str = "Dynamic Text is written as the sizes the type is drawn at (legacy .ai files don't have it)";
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
const HUE_STOPS: &str = "gradients mixed around the hue wheel are written in process colors, with the colors between their stops as stops of their own (at most 256; legacy .ai gradients mix their stops' colors directly)";
const PERCEPTUAL_STOPS: &str = "Perceptual gradients are written in process colors, with the colors between their stops as stops of their own (at most 256; legacy .ai gradients mix their stops' colors directly)";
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
const SERIES_PAINT: &str = "the fill and stroke kept for graph series that are drawn with a graph design are left out";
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

/// `doc` with the live geometry effects and color adjustments in the art that the file holds applied
/// ([`vectorcraft_effects::bake_document_placing_symbols`]), a distorted Repeater's among them, and
/// with the resources of its placed documents' art. `None` when there is nothing to do. Baking leaves
/// template layers as they are, but the file holds their art, so they are baked as other layers.
fn bake_written(doc: &Document, hidden: HiddenObjects) -> Option<Document> {
    // A hidden layer is written with the hidden objects in it, whatever `hidden` says.
    let hidden_objects = hidden != HiddenObjects::Omit || doc.layers.iter().any(|l| !l.visible);
    let written = vectorcraft_effects::WrittenLayers { hidden: true, non_printing: true, hidden_objects };
    let mut prepared = doc.clone();
    // The symbols whose hidden objects are written, and the symbol that each copy among them is of.
    let (in_hidden, copies) = if hidden == HiddenObjects::Omit { split_symbols(doc, &mut prepared) } else { Default::default() };
    let sliced = sliced_symbols(doc);
    let boxes = doc.symbol_boxes().quick();
    for symbol in &mut prepared.symbols {
        // An instance draws its symbol's art also when the root of that art is hidden.
        symbol.art = vectorcraft_doc::symbol_overrides::root_shown(&symbol.art);
        if hidden == HiddenObjects::Omit && !in_hidden.contains(&symbol.name) {
            empty_hidden(&mut symbol.art, sliced.contains(&symbol.name).then_some(&boxes));
        }
    }
    if hidden == HiddenObjects::Omit {
        for layer in prepared.layers.iter_mut().filter(|l| l.visible) {
            empty_hidden(layer, None);
        }
    }
    let sketched = Sketched::split(doc, &mut prepared, &copies);
    let (mut symbols, mut layers) = (std::mem::take(&mut prepared.symbols), std::mem::take(&mut prepared.layers));
    let mut templates = HashSet::new();
    let mut new_id = || prepared.alloc_id();
    for symbol in &mut symbols {
        clear_templates(&mut symbol.art, &sketched, sketched.overridden.contains(&symbol.name), &mut HashSet::new(), &mut new_id);
    }
    for layer in &mut layers {
        clear_templates(layer, &sketched, false, &mut templates, &mut new_id);
    }
    (prepared.symbols, prepared.layers) = (symbols, layers);
    let mut baked = vectorcraft_effects::bake_document_placing_symbols(&prepared, true, written)?;
    // The instances left as they are and those in pattern tiles show the art as it was.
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
    Some(baked)
}

/// Give each symbol of `doc` that both hidden and visible layers show a copy in `prepared`, which is
/// `doc` still, for the hidden layers: only there are the hidden objects in its art written. The names
/// of the symbols that then only hidden layers show, and by the name of each copy that of its symbol.
fn split_symbols(doc: &Document, prepared: &mut Document) -> (HashSet<String>, HashMap<String, String>) {
    let mut in_hidden = symbols_shown(doc, doc.layers.iter().filter(|l| !l.visible).collect());
    let in_visible = symbols_shown(doc, doc.layers.iter().filter(|l| l.visible).collect());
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

/// The names of the symbols of `doc` that the art `left` shows, also in the art of other symbols.
fn symbols_shown<'a>(doc: &'a Document, mut left: Vec<&'a Arc<Node>>) -> HashSet<String> {
    let mut shown = HashSet::new();
    while let Some(art) = left.pop() {
        art.walk(&mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && !shown.contains(symbol)
            {
                shown.insert(symbol.clone());
                left.extend(doc.symbols.iter().filter(|s| s.name == *symbol).map(|s| &s.art));
            }
        });
    }
    shown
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
    let template = matches!(&n.kind, NodeKind::Repeat(r) if r.template_layout());
    for c in n.children_mut().into_iter().flatten() {
        if template
            && let Some(name) = vectorcraft_doc::repeater_template::template_name_in(c, Some(doc)).map(str::to_owned)
            && c.name.as_ref() != Some(&name)
        {
            Arc::make_mut(c).name = Some(name);
        }
        show_symbols(c, names, doc);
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
    let mut sliced = symbols_shown(doc, guided.iter().map(|s| &s.art).collect());
    sliced.extend(guided.iter().map(|s| s.name.clone()));
    sliced
}

/// The symbols with template layers in their art, or in that of the symbols they show.
#[derive(Default)]
struct Sketched {
    names: HashSet<String>,
    /// Those that hold other art too, all of it below or all of it above the template layers
    /// ([`layering`]), by name, with the symbols that hold each on its own.
    parts: HashMap<String, SymbolParts>,
    /// Those that hold no other art.
    only: HashSet<String>,
    /// Those with instances that change the appearance of objects in the art, which they find by
    /// their places in it.
    overridden: HashSet<String>,
}

/// The names of the symbols with the two parts of a symbol's art.
struct SymbolParts {
    /// The art outside the template layers.
    art: String,
    /// The art of the template layers.
    sketch: String,
    /// Is `sketch` above `art`?
    on_top: bool,
}

impl Sketched {
    /// Those of `prepared`, to which the symbols with their parts are added. A symbol whose box 9-slice
    /// guides cut has none, because the parts have other boxes. Neither has one whose instances can
    /// paint a clipping path that the parts share, nor one that shows itself. `copies`: by the name of
    /// each symbol of `prepared` that `doc` does not have, that of the symbol it is a copy of.
    fn split(doc: &Document, prepared: &mut Document, copies: &HashMap<String, String>) -> Self {
        let mut sketched = Self::default();
        while let Some(symbol) = prepared.symbols.iter().find(|s| !sketched.names.contains(&s.name) && holds_template(&s.art, &sketched)) {
            sketched.names.insert(symbol.name.clone());
        }
        if sketched.names.is_empty() {
            return sketched;
        }
        for art in prepared.layers.iter().chain(prepared.symbols.iter().map(|s| &s.art)) {
            vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
                if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                    && !n.extras().symbol_overrides.is_empty()
                {
                    sketched.overridden.insert(symbol.clone());
                }
            });
        }
        let sliced = sliced_symbols(prepared);
        // The symbols in the art of others come first.
        let mut left = sketched.names.clone();
        let shows_left = |art: &Node, left: &HashSet<String>| {
            let mut shows = false;
            art.walk(&mut |n| shows |= matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if left.contains(symbol)));
            shows
        };
        while let Some(symbol) = prepared.symbols.iter().find(|s| left.contains(&s.name) && !shows_left(&s.art, &left)).cloned() {
            left.remove(&symbol.name);
            let mut runs = vec![];
            add_runs(&symbol.art, &sketched, &mut runs);
            if runs == [true] {
                sketched.only.insert(symbol.name.clone());
            }
            if sliced.contains(&symbol.name) || sketched.overridden.contains(&symbol.name) {
                continue;
            }
            let Some(on_top) = layering(&symbol.art, &sketched) else { continue };
            let mut add = |part: &str, sketch: bool| {
                let art = part_of(&symbol.art, &sketched, sketch, &mut || prepared.alloc_id());
                let name = prepared.unique_symbol_name(&format!("{} {part}", symbol.name));
                prepared.copy_symbol_natural_size(doc, copies.get(&symbol.name).unwrap_or(&symbol.name), &name);
                prepared.symbols.push(Symbol { name: name.clone(), art, dynamic: symbol.dynamic });
                name
            };
            let parts = SymbolParts { art: add("without templates", false), sketch: add("templates", true), on_top };
            sketched.parts.insert(symbol.name, parts);
        }
        sketched
    }
}

/// Are the template layers in `n` all above its other art (`true`) or all below it (`false`)? `None`
/// when there is art on both sides of one, and when `n` holds only one of the two. Then the art can't
/// be drawn apart from those layers in the same order. It can't either when `n` holds a live object with
/// template layers in it, or a symbol with other art too but without parts ([`Sketched::parts`]).
fn layering(n: &Node, sketched: &Sketched) -> Option<bool> {
    let mut runs = vec![];
    add_runs(n, sketched, &mut runs);
    match runs.as_slice() {
        [false, true] => Some(true),
        [true, false] => Some(false),
        _ => None,
    }
}

/// Add what `n` draws to `runs`, from the bottom up: `true` for template layers and `false` for other
/// art, each once for as many as follow one another. Hidden art counts, as the file can hold it.
fn add_runs(n: &Node, sketched: &Sketched, runs: &mut Vec<bool>) {
    fn holds_objects(n: &Node) -> bool {
        !n.is_ruler_guide() && n.children().is_none_or(|ch| ch.iter().any(|c| holds_objects(c)))
    }
    fn add(runs: &mut Vec<bool>, drawn: &[bool]) {
        for &template in drawn {
            if runs.last() != Some(&template) {
                runs.push(template);
            }
        }
    }
    // For an object that does not come apart: art on both sides of a template layer.
    let whole = [false, true, false];
    if !holds_template(n, sketched) {
        if holds_objects(n) {
            add(runs, &[false]);
        }
        return;
    }
    match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => match sketched.parts.get(symbol) {
            Some(parts) => add(runs, &[!parts.on_top, parts.on_top]),
            None if sketched.only.contains(symbol) => add(runs, &[true]),
            None => add(runs, &whole),
        },
        NodeKind::Layer { children, template: false, .. } | NodeKind::Group { children, .. } => {
            let clip = children.first().filter(|_| n.clips());
            if clip.is_some_and(|clip| without_paint(clip).is_none()) {
                // The clipping path would paint with the template layers too.
                return add(runs, &whole);
            }
            let paints = |items: &[AppearanceItem]| items.iter().any(|i| i.visible() && !i.paint().is_none());
            let (below, above) = n.appearance.split_contents();
            let clip_paint = clip.map(|clip| clip.clip_paint());
            if paints(below) || clip_paint.as_ref().is_some_and(|p| p.background.is_some() || p.fill.is_some()) {
                add(runs, &[false]);
            }
            for c in children.iter().skip(usize::from(clip.is_some())) {
                add_runs(c, sketched, runs);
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
    let paint = bare.clip_paint();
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
    let clip = usize::from(n.clips());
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
            for c in children.iter_mut().skip(clip) {
                *c = part_of(c, sketched, sketch, new_id);
            }
            if sketch
                && let Some(path) = children.first_mut().filter(|_| clip > 0)
                && let Some(bare) = without_paint(path)
            {
                *path = Arc::new(bare);
            }
        }
        _ => {}
    }
    Arc::new(part)
}

/// `n`, a layer, group or symbol instance with template layers and other art in it, as a layer or group
/// of its two parts ([`part_of`]): the art, with the effects, fills and strokes of `n`, and the
/// template layers, above that art with `on_top` ([`layering`]) and below it otherwise.
fn parted(mut n: Node, on_top: bool, sketched: &Sketched, new_id: &mut dyn FnMut() -> NodeId) -> Node {
    let mut holder = if n.is_layer() { n.clone() } else { Node::group(n.id, vec![]) };
    holder.id = new_id();
    holder.appearance = Appearance::default().into();
    if let NodeKind::Layer { clip, .. } = &mut holder.kind {
        *clip = false;
    }
    // How the object shows is on the holder, once.
    (holder.visible, n.visible) = (n.visible, true);
    (holder.locked, n.locked) = (n.locked, false);
    (holder.opacity, n.opacity) = (n.opacity, 1.0);
    (holder.blend, n.blend) = (n.blend, BlendMode::Normal);
    if n.extras().mask.is_some() {
        let mask = n.extras_mut().mask.take();
        holder.extras_mut().mask = mask;
    }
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

/// Make the template layers in `n` other layers, and add them to `templates`. The effects, fills and
/// strokes of a layer or group with template layers in it, in the art of the symbols `sketched` too,
/// and the effects of an instance of such a symbol would take in the art of those layers, so they stay
/// on the other art only ([`parted`]). They are left out where the two do not come apart ([`layering`])
/// and with `whole`, for art whose objects are found by their places or ids. The writer draws none of
/// them either, and it writes a compound shape as its members.
fn clear_templates(n: &mut Arc<Node>, sketched: &Sketched, whole: bool, templates: &mut HashSet<NodeId>, new_id: &mut dyn FnMut() -> NodeId) {
    if !holds_template(n, sketched) {
        return;
    }
    let inner = n.children().into_iter().flatten().any(|c| holds_template(c, sketched));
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
    if takes_in
        && !whole
        && let Some(on_top) = layering(n, sketched)
    {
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
    for c in n.children_mut().into_iter().flatten() {
        clear_templates(c, sketched, whole, templates, new_id);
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

/// Take the art out of the hidden objects in `n` that the file leaves out, so that it takes nothing
/// from what distorted Repeaters may generate. They stay as hidden groups, which the writer still
/// reports. Images generate nothing and stay, and so do hidden objects that a clipping path, an effect
/// or a live object can use. `boxes`, for an `n` that is symbol art whose box 9-slice guides cut,
/// measure the instances in it: each group then holds an unpainted rectangle as large as its object,
/// because that box takes in the hidden objects.
fn empty_hidden(n: &mut Arc<Node>, boxes: Option<&SymbolBoxes>) {
    let mut found = false;
    n.walk(&mut |c| found |= !c.visible);
    let container = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
    let plain = n.appearance.items.is_empty() && n.appearance.effects.is_empty() && n.extras().shaper.is_none() && n.extras().graph.is_none();
    if !found || !container || !plain {
        return;
    }
    let clip = usize::from(n.clips());
    let Some(children) = Arc::make_mut(n).children_mut() else { return };
    for c in children.iter_mut().skip(clip) {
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

/// Does the file hold the art of a symbol instance or live object in `n`, outside other such objects?
/// `in_hidden`: `n` is in a hidden layer, which is written with the hidden objects in it.
fn writes_live_object(n: &Node, hidden: HiddenObjects, in_hidden: bool) -> bool {
    if n.opacity.is_nan() || n.opacity <= 0.0 || (!n.visible && !in_hidden && hidden == HiddenObjects::Omit) {
        return false;
    }
    match &n.kind {
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
            // A clipping path is written as its outline. One without an outline hides the clipped art.
            let clip = children.first().filter(|_| n.clips());
            children.iter().skip(usize::from(clip.is_some())).any(|c| writes_live_object(c, hidden, in_hidden))
                && clip.is_none_or(|clip| vectorcraft_effects::clip_outline(clip).is_some())
        }
        NodeKind::Image(_) => n.is_distorted_image(),
        NodeKind::SymbolInstance { .. }
        | NodeKind::Blend { .. }
        | NodeKind::Envelope { .. }
        | NodeKind::Mesh(_)
        | NodeKind::Repeat(_)
        | NodeKind::PlacedDocument(_)
        | NodeKind::Intertwine { .. } => true,
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::RulerGuide { .. } => false,
    }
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
    // Also adds the symbols, patterns and images that the art of placed documents uses.
    let baked = bake_written(&drawn, o.hidden);
    let doc = baked.as_ref().unwrap_or(&drawn);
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
    if baked.is_some() && !warned && drawn.layers.iter().any(|layer| writes_live_object(layer, o.hidden, !layer.visible)) {
        w.warnings.push(LIVE.into());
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
