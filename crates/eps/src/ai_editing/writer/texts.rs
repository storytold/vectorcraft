//! Type as the text document of the editing data (`%AI11_BeginTextDocument`): the characters of each
//! text object, their character and paragraph attributes and where they sit, as the text document
//! reader reads them ([`crate::import`]'s `ate.rs`), and a text object stub (`/AI11Text`) in the
//! layers naming its story.
//!
//! The document is ASCII85 on comment lines of nested dictionaries with numbers for keys. Its root
//! holds the version (`/98`), the resources (`/0`: fonts, character and paragraph style sheets, the
//! frames, and empty sets of the resources the writer has none of) and the objects (`/1`: the
//! document's text settings, the stories, and the attributes stories start from). A story holds its
//! characters (paragraphs end in `\r`, a forced line break is `\x03`), its paragraph and character
//! runs (each a length in characters and its attributes) and the frames it flows through: point type
//! (a point on the canvas and, when it is turned, a matrix), area type (the frame's cubic segments,
//! rows, columns, gutters, first baseline, vertical alignment) or type on a path (the path's cubic
//! segments, where the type starts and ends on it, and its effect, alignment and spacing). Coordinates
//! are the canvas's (y down, 16383 points a side, its center the center of `%AI3_TemplateBox`). The
//! stories carry no composed lines: the app that opens the file lays them out. How much lower area
//! type's lines go than its options put them is in the header ([`LINE_SHIFT`]), and so is a First
//! Baseline that the text document has no option for ([`FONT_BASELINE`]), whose frame has the distance
//! of its first line as a Fixed one. The document's named character and paragraph styles are sheets of
//! their own, which the runs in them name ([`char_sheets`], [`para_sheets`]).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, ArcPath, PathData, Point};
use kurbo::{ParamCurveArclen, PathSeg};
use vectorcraft_color::{Color, GradientPaint, Paint};
use vectorcraft_doc::text::MAX_AKI;
use vectorcraft_doc::{
    AppearanceItem, AreaOptions, Burasagari, CharPosition, CharStyle, ColorMode, Composer, DocSetup, Document, FirstBaseline, FirstBaselineMeasure,
    HyphenationOptions, JustificationOptions, Justify, Kinsoku, KinsokuShoriType, LineCap, LineJoin, LineShift, Mojikumi, Node, NodeId, NodeKind,
    ParaDirection, ParaStyle, PathAlign, PathEffect, ScriptMetrics, SingleWordJustify, StrokeAlign, StrokeLayer, TabAlign, TabStop, TextKind,
    TextObject, TextRun, VerticalAlign,
};

use super::paints::writable_gradient;
use crate::ai_editing::{FONT_BASELINE, LINE_SHIFT};
use crate::ai_ops::{self, block_spaced};
use crate::gradient_key::gradient_key;
use crate::import::OpenType;
use crate::ps;

mod char_sheets;
mod para_sheets;
mod sheets;

pub(in crate::ai_editing) use char_sheets::{CHARACTER_STYLES, in_styles};
use char_sheets::{CharSheets, MAX_WEIGHT};
pub(in crate::ai_editing) use para_sheets::PARAGRAPH_STYLES;
use para_sheets::ParaSheets;
use sheets::{Sheets, StyleScales, same};

/// What the text document holds of type, and what it leaves out.
pub(in crate::ai_editing) const TYPE_ATTRIBUTES: &str = "attributes of type other than its font, size, leading, tracking, baseline shift, character rotation, kerning, language, horizontal and vertical scale, solid, pattern or gradient fill and its overprint, solid, pattern or gradient stroke and its weight, cap, join, miter limit and overprint, capitals, small capitals at the document's size, superscript and subscript at the document's proportions, Tate-chu-yoko, Standard Vertical Roman Alignment, Insert Aki, underline, strikethrough, ligatures, contextual and stylistic alternates, swashes, titling alternates, ordinals, fractions and figure styles, paragraph alignment, indents, space before and after, hyphenation, justification spacing and auto leading, Single Word Justification, tab stops with their leaders (the first eight characters, without control characters) and decimal characters, right-to-left direction, Kinsoku set, Kinsoku Shori Type, Burasagari and Bunri-Kinshi, Kurikaeshi Moji Shori, Roman Hanging Punctuation, the Single-line or Every-line Composer, built-in Mojikumi set, character and paragraph styles, area type's inset spacing and vertical alignment, type on a path's effect, alignment and its spacing where the path bends one way, and values of these past the limits of the editing data (for example too many tab stops in a paragraph or in the document, too many runs of kerning in a story, the kerning, language, hyphenation, justification, tab stops and Mojikumi set of type in a document too large to hold them, kerning before a line's first character, languages the editing data has no number for, other OpenType features, swatch links of its colors other than to spot colors, global process colors and Registration, lists, optical margin alignment, area type's flow, a minimum first baseline with the Ascent first baseline, the fill and stroke of a type path, type on a path's spacing other than above 0 at Baseline or below 0 at Ascender alignment, with an effect other than Rainbow, in vertical type, where the path is straight or bends both ways, or on a large canvas where a whole number would move it by more than a quarter of a point, and an end bracket at the very end of an open path) are left out of the editing data for other apps";

/// The version of the text document's form (`/98 << /0 n >>`), as the newest files users sent have it.
const STREAM_VERSION: u32 = 14;
/// The font that shows hidden characters, as the files users sent name it, last in the font set.
const HIDDEN_GLYPH_FONT: &str = "AdobeInvisFont";
/// The hidden characters that font shows: each whitespace character and the glyph it shows as.
const HIDDEN_GLYPHS: [(&str, &str); 7] =
    [(" ", "1"), ("\r", "6"), ("\t", "0"), ("\u{2029}", "5"), ("\u{3}", "5"), ("\u{3000}", "1"), ("\u{ad}", "3")];
/// Room kept in the text document for the fonts, sheets and settings ([`TextDoc::fits`]): bytes, and
/// values.
const RESERVE: usize = 1 << 20;
const RESERVE_VALUES: usize = 1 << 16;

/// Does the reader read a text document of `bytes` bytes and `values` values, with that room kept?
/// ASCII85 writes five characters for every four bytes, and the reader takes a quarter of
/// [`crate::import::MAX_TEXT_DOCUMENT`] of them.
fn within_document(bytes: usize, values: usize) -> bool {
    bytes.saturating_add(RESERVE).saturating_mul(5) / 4 <= crate::import::MAX_TEXT_DOCUMENT / 4
        && values.saturating_add(RESERVE_VALUES) <= crate::import::MAX_TEXT_VALUES
}

/// A value of the text document.
enum V {
    Int(i64),
    Real(f64),
    /// A real to ten decimals (the turn and scale of a matrix, which the reader divides by).
    Fine(f64),
    /// A real to eight decimals (the type's lengths and factors, which may be small; a size the reader
    /// multiplies by a matrix's scale comes back within these).
    Small(f64),
    Bool(bool),
    Str(String),
    Name(&'static str),
    List(Vec<V>),
    Dict(Vec<(u32, V)>),
}

impl V {
    /// How many values the reader counts in `self` (each value, list and dictionary one).
    fn count(&self) -> usize {
        match self {
            V::List(l) => 1 + l.iter().map(V::count).sum::<usize>(),
            V::Dict(d) => 1 + d.iter().map(|(_, v)| v.count()).sum::<usize>(),
            _ => 1,
        }
    }

    /// The value at the keys `path` of the dictionaries nested in `self`.
    fn get(&self, path: &[u32]) -> Option<&V> {
        path.iter().try_fold(self, |v, key| match v {
            V::Dict(d) => d.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        })
    }

    /// [`Self::get`], to change it.
    fn at(&mut self, path: &[u32]) -> Option<&mut V> {
        path.iter().try_fold(self, |v, key| match v {
            V::Dict(d) => d.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        })
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            V::Int(n) => out.extend_from_slice(n.to_string().as_bytes()),
            V::Real(r) => {
                let mut s = String::new();
                ps::push_num(&mut s, if r.is_finite() { *r } else { 0.0 });
                let s = s.trim_end();
                out.extend_from_slice(s.as_bytes());
                // A real is written with a point, as the files users sent write them.
                if !s.contains(['.', 'e', 'E']) {
                    out.extend_from_slice(b".0");
                }
            }
            V::Fine(r) => decimals(*r, 10, out),
            V::Small(r) => decimals(*r, 8, out),
            V::Bool(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
            V::Str(s) => ps::push_utf16_string(out, s),
            V::Name(n) => {
                out.push(b'/');
                out.extend_from_slice(n.as_bytes());
            }
            V::List(l) => {
                out.push(b'[');
                for v in l {
                    out.push(b' ');
                    v.write(out);
                }
                out.extend_from_slice(b" ]");
            }
            V::Dict(d) => {
                out.extend_from_slice(b"<<");
                for (k, v) in d {
                    let _ = write!(Bytes(out), " /{k} ");
                    v.write(out);
                }
                out.extend_from_slice(b" >>");
            }
        }
    }
}

/// `r` to `n` decimals (trailing zeros left out, a point always), into `out`.
fn decimals(r: f64, n: i32, out: &mut Vec<u8>) {
    let k = 10f64.powi(n);
    let r = if r.is_finite() && (r * k).is_finite() { (r * k).round() / k } else { 0.0 };
    let s = format!("{:.*}", n as usize, r + 0.0);
    let s = s.trim_end_matches('0');
    out.extend_from_slice(s.as_bytes());
    if s.ends_with('.') {
        out.push(b'0');
    }
}

/// `fmt::Write` into bytes.
struct Bytes<'a>(&'a mut Vec<u8>);

impl std::fmt::Write for Bytes<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

/// A length or a factor of the type's attributes, to eight decimals.
fn real(v: f64) -> V {
    V::Small(v)
}

fn reals(v: &[f64]) -> V {
    V::List(v.iter().map(|x| V::Real(*x)).collect())
}

fn fines(v: &[f64]) -> V {
    V::List(v.iter().map(|x| V::Fine(*x)).collect())
}

fn dict(pairs: Vec<(u32, V)>) -> V {
    V::Dict(pairs)
}

/// The document's Kinsoku sets, in order, each by its name: a paragraph's key 27 is its set's index
/// here (0 Hard, 1 Soft), as the reader's `kinsoku_sets` reads them.
const KINSOKU_SETS: [&str; 2] = ["PhotoshopKinsokuHard", "PhotoshopKinsokuSoft"];

/// The key of a paragraph's Mojikumi set.
const MOJIKUMI: u32 = 28;
/// The document's Mojikumi sets, in order, each with its name: a paragraph's key 28 is its set's index
/// here, as the reader's `mojikumi_sets` reads them. None is `/nil`, and Line-end Punctuation Half
/// Width has no name there.
const MOJIKUMI_SETS: [(Mojikumi, &str); 7] = [
    (Mojikumi::GyomatsuYakumonoHankaku, "GyomatsuYakumonoHankaku"),
    (Mojikumi::YakumonoHankaku, "YakumonoHankaku"),
    (Mojikumi::GyomatsuYakumonoZenkaku, "GyomatsuYakumonoZenkaku"),
    (Mojikumi::YakumonoZenkaku, "YakumonoZenkaku"),
    (Mojikumi::GyomatsuYakumonoZenkakuOrHankaku, "GyomatsuYakumonoZenkakuOrHankaku"),
    (Mojikumi::TsumeGumi, "TsumeGumi"),
    (Mojikumi::BetaGumi, "BetaGumi"),
];

/// The place of Mojikumi set `set` in the document's sets ([`MOJIKUMI_SETS`]), if it is one of them.
fn mojikumi_index(set: Mojikumi) -> Option<i64> {
    MOJIKUMI_SETS.iter().position(|(s, _)| *s == set).and_then(|i| i64::try_from(i).ok())
}

/// The index of the paragraph's Mojikumi set, or of the set its custom set is based on.
fn para_mojikumi(p: &ParaStyle) -> Option<i64> {
    mojikumi_index(p.mojikumi_set.as_ref().map_or(p.mojikumi, |custom| custom.base))
}

/// A resource set: its resources, each `<< /0 resource >>`, and its display list.
fn set(resources: Vec<V>, display: bool) -> V {
    let mut d = vec![(0, V::List(resources.into_iter().map(|r| dict(vec![(0, r)])).collect()))];
    if display {
        d.push((1, V::List(vec![dict(vec![(0, V::Int(0))])])));
    }
    dict(d)
}

/// A paint: kind 0 gray (`[alpha, lightness]`), 1 RGB, 2 CMYK, as the reader's `paint` reads them.
/// RGB values are an RGB color's own (in the working RGB space) and a Lab color's converted into
/// the working RGB space ([`ai_ops::rgb_values`]). With `style`, the art style that links the color
/// to its swatch or paints a pattern or gradient (key 5, [`TextDoc::link`]): the reader takes the
/// style's color, at its tint, its pattern or its gradient in place of these values.
fn paint(c: &Color, style: Option<&str>) -> V {
    let (kind, values) = match *c {
        Color::Gray { k } => (0, vec![1.0 - f64::from(k.clamp(0.0, 1.0))]),
        Color::Cmyk { c, m, y, k } => (2, [c, m, y, k].iter().map(|v| f64::from(v.clamp(0.0, 1.0))).collect()),
        Color::Rgb { .. } | Color::Lab { .. } => (1, ai_ops::rgb_values(*c).iter().map(|v| f64::from(*v)).collect()),
    };
    let values: Vec<f64> = std::iter::once(1.0).chain(values).collect();
    let color = dict(vec![(0, V::Int(kind)), (1, reals(&values))]);
    match style {
        Some(name) => dict(vec![(99, V::Name("CAITextPaint")), (5, V::Str(name.to_owned())), (0, color)]),
        None => dict(vec![(99, V::Name("SimplePaint")), (0, color)]),
    }
}

/// A paint of type that an art style holds ([`TextDoc::links`]).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum LinkKey {
    /// A color linked to a swatch: the swatch's name and the tint's bits.
    Swatch(String, u32),
    /// A pattern: its name and the bits of its placement in the document or a symbol's space.
    Pattern(String, [u64; 6]),
    /// A gradient, placed in the document.
    Gradient(GradientLink),
}

/// A gradient of type as a key: equal to another with the same stops, place and swatch.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct GradientLink(Box<GradientPaint>);

impl Eq for GradientLink {}

impl std::hash::Hash for GradientLink {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // 0 and -0 are equal, so they hash alike.
        let bits = |v: f64| (v + 0.0).to_bits();
        let GradientPaint { gradient, geom, angle, swatch, freeform, contour, shape } = &*self.0;
        (gradient_key(gradient), bits(*angle), swatch).hash(state);
        for geom in [geom, shape] {
            let geom = geom.map(|g| ([g.start.x, g.start.y, g.end.x, g.end.y, g.aspect].map(bits), g.focal.map(|f| [f.x, f.y].map(bits))));
            geom.hash(state);
        }
        contour.map(|c| (bits(c.distance), std::mem::discriminant(&c.direction))).hash(state);
        // Freeform points a linear or radial gradient still has: their places tell them apart.
        let points = freeform.as_ref().map(|f| f.points.iter().map(|p| [p.at.x, p.at.y].map(bits)).collect::<Vec<_>>());
        points.hash(state);
    }
}

/// The art style paint `p` (a pattern or gradient placed in the document) needs, if it needs one.
fn link_key(p: &Paint) -> Option<LinkKey> {
    match p {
        Paint::Solid { swatch: Some(name), tint, .. } => Some(LinkKey::Swatch(name.clone(), tint.to_bits())),
        Paint::Pattern { pattern, xf } => Some(LinkKey::Pattern(pattern.clone(), xf.as_coeffs().map(f64::to_bits))),
        Paint::Gradient(g) => Some(LinkKey::Gradient(GradientLink(g.clone()))),
        _ => None,
    }
}

/// The color the text document holds for paint `p`, when it can hold the paint: a solid color, none,
/// or for a pattern or a gradient the data holds as one ([`writable_gradient`]) black, which the
/// paint's art style replaces ([`TextDoc::link`]).
fn held_color(p: &Paint) -> Option<Option<Color>> {
    match p {
        Paint::Solid { color, .. } => Some(Some(*color)),
        Paint::Pattern { .. } => Some(Some(Color::gray(1.0))),
        Paint::Gradient(g) => writable_gradient(&g.gradient).then_some(Some(Color::gray(1.0))),
        Paint::None => Some(None),
    }
}

/// Is `p` a pattern or a gradient, which an art style has to hold with its place in the document?
fn needs_place(p: &Paint) -> bool {
    matches!(p, Paint::Pattern { .. } | Paint::Gradient(_))
}

/// Takes the place of `p`, a pattern's or a placed gradient's, from the space of type whose matrix
/// is `xf` into the document's.
fn place(p: &mut Paint, xf: Affine) {
    match p {
        Paint::Pattern { xf: own, .. } => *own = ai_ops::keep_flat(*own, xf * *own),
        Paint::Gradient(g) => g.transform(xf),
        _ => {}
    }
}

/// Paint `p` of type whose matrix is `xf`, placed in the document ([`place`]).
fn placed_paint(p: &Paint, xf: Affine) -> Cow<'_, Paint> {
    if !needs_place(p) {
        return Cow::Borrowed(p);
    }
    let mut p = p.clone();
    place(&mut p, xf);
    Cow::Owned(p)
}

/// `run` of type whose matrix is `xf`, with its patterns and gradients placed in the document
/// ([`place`]).
fn placed_run(mut run: TextRun, xf: Affine) -> TextRun {
    for p in [&mut run.style.fill, &mut run.style.stroke] {
        place(p, xf);
    }
    run
}

/// Has type `t` a character, white space included?
pub(super) fn has_characters(t: &TextObject) -> bool {
    t.runs.iter().any(|r| !r.text.is_empty())
}

/// Has type `t` characters other than white space?
fn has_words(t: &TextObject) -> bool {
    t.runs.iter().any(|r| r.text.chars().any(|c| !c.is_whitespace()))
}

/// Has type `t` an underline or a strikethrough on a space or a tab ([`crate::import::takes_line`])?
fn has_lines(t: &TextObject) -> bool {
    t.runs.iter().any(|r| (r.style.underline || r.style.strikethrough) && r.text.chars().any(crate::import::takes_line))
}

/// Has type `t` without words ([`has_words`]) a list marker, or a tab that draws the leader of the stop it
/// reaches? Both are glyphs with art or an outline of their own in its layout.
fn has_markers(t: &TextObject) -> bool {
    let paras = stored_paras(t);
    let listed = || paras.iter().any(|p| p.list.is_some());
    let led = || t.runs.iter().any(|r| r.text.contains('\t')) && paras.iter().any(|p| p.tabs.iter().any(|s| !s.leader.is_empty()));
    has_characters(t)
        && (listed() || led())
        && vectorcraft_text::laid_out(t).glyphs.iter().any(|g| g.image.is_some() || g.colour.is_some() || !g.outline.elements().is_empty())
}

/// Does `n`, type `t`, draw something whatever its fills and strokes are: words, or a line, a tab leader, a
/// list marker or a painted frame on its white space?
pub(super) fn draws(n: &Node, t: &TextObject) -> bool {
    has_words(t) || !crate::import::shows_nothing(n)
}

/// Is type `t` without words ([`has_words`]) written as type: area type, type on a path, or point type
/// with a line on its white space ([`has_lines`]), without a painted frame or path, a tab leader or a
/// list marker? The reader makes the same type of such a story, and leaves other blank point type out.
fn holds_blank(t: &TextObject) -> bool {
    (!matches!(t.kind, TextKind::Point) || has_lines(t)) && !has_markers(t) && t.type_path_appearance().is_none()
}

/// The fills and strokes of the runs of `texts`, one text object or the frames of a thread, patterns
/// and gradients placed in the document ([`placed_paint`]). Runs without characters aren't written,
/// so their patterns and gradients are left out, but for the first run where no text has a
/// character: its style is the story's.
fn run_paints<'t>(texts: &[&'t TextObject]) -> impl Iterator<Item = Cow<'t, Paint>> {
    let characters = texts.iter().any(|t| has_characters(t));
    texts.iter().copied().enumerate().flat_map(move |(k, t)| {
        t.runs.iter().enumerate().flat_map(move |(i, r)| {
            let written = if characters { !r.text.is_empty() } else { (k, i) == (0, 0) };
            [&r.style.fill, &r.style.stroke].into_iter().filter(move |p| written || !needs_place(p)).map(move |p| placed_paint(p, t.xf))
        })
    })
}

/// Has a character of type `t` a fill or stroke that `is` tells, or its first run in type without
/// characters?
fn painted_with(t: &TextObject, is: fn(&Paint) -> bool) -> bool {
    let characters = has_characters(t);
    let written = |i: usize, r: &TextRun| if characters { !r.text.is_empty() } else { i == 0 };
    t.runs.iter().enumerate().any(|(i, r)| written(i, r) && (is(&r.style.fill) || is(&r.style.stroke)))
}

/// Has a character of type `t` a pattern or gradient fill or stroke, or its first run in type
/// without characters?
pub(super) fn placed_paints(t: &TextObject) -> bool {
    painted_with(t, needs_place)
}

/// Has a character of type `t` a gradient fill or stroke, or its first run in type without
/// characters?
pub(super) fn graded(t: &TextObject) -> bool {
    painted_with(t, |p| matches!(p, Paint::Gradient(_)))
}

/// Can the text document hold type `t` of object `n` as it is: type it holds ([`holds_type`]) with
/// no fills, strokes or effects of the object's own? Its opacity mask goes in its dictionary.
pub(in crate::ai_editing) fn holds(n: &Node, t: &TextObject, wrap_held: bool) -> bool {
    plain(n) && holds_type(t, wrap_held)
}

/// Can the text document hold type `t`, whatever the appearance of its object: point type that isn't
/// mirrored, or area type or type on a path that is only moved ([`shape`]); characters other than
/// inline graphics and ruby; solid, pattern or gradient fills and strokes (each pattern and gradient
/// needs an art style too, [`TextDoc::places_held`]); words, or white space written as type
/// ([`holds_blank`])? Area type with wrap shapes only when `wrap_held` ([`wraps_held`]).
pub(in crate::ai_editing) fn holds_type(t: &TextObject, wrap_held: bool) -> bool {
    let xf = t.xf.as_coeffs();
    let shape_ok = match &t.kind {
        TextKind::Point => xf.iter().all(|v| v.is_finite()) && t.xf.determinant() > 1e-12,
        TextKind::Area { .. } => closed_frame(t),
        // An open path whose ends meet would be read back closed.
        TextKind::OnPath { path, .. } => {
            let open = path.subpaths.iter().any(|sp| !sp.anchors.is_empty() && !sp.closed);
            shape(t).as_ref().and_then(segments).is_some_and(|s| !(open && closed(&s)))
        }
    };
    // Area type with wrap shapes: the text document doesn't hold them. The reader works them out
    // again from the art above the type, which wraps it the same only where `wraps_held` says so.
    shape_ok
        && (t.wrap.is_empty() || wrap_held)
        && t.ruby.is_empty()
        && !t.stacks_warichu()
        && (has_words(t) || holds_blank(t))
        && runs_held(t)
        && within_reader(t, story_scale(t))
}

/// Is the frame of area type `t` one closed part? An open frame whose ends meet would be read back
/// closed.
fn closed_frame(t: &TextObject) -> bool {
    shape(t).filter(|p| p.subpaths.iter().all(|sp| sp.anchors.is_empty() || sp.closed)).as_ref().and_then(segments).is_some_and(|s| closed(&s))
}

/// Document points to a unit of the story of type `t`: its scale is put into its lengths.
fn story_scale(t: &TextObject) -> f64 {
    1.0 / t.xf.determinant().abs().sqrt()
}

/// The space of type `t`, whose object is moved by `xf` before it is written → the space of what it
/// is read back as. Point type comes back at the size it is drawn at, its matrix without the scale
/// ([`story_scale`]). Area type and type on a path come back with their frame or path where it lies,
/// and type the text document can't hold ([`holds_type`]) as its outlines there, as type with a
/// gradient is in a symbol's art ([`Writer::held_texts`]).
pub(super) fn read_space(t: &TextObject, xf: Affine) -> Affine {
    let mut placed = t.clone();
    placed.transform(xf);
    let held = matches!(t.kind, TextKind::Point) && !graded(t) && holds_type(&placed, true);
    if held { Affine::scale(1.0 / story_scale(&placed)) } else { placed.xf }
}

/// The least stroke weight, in units of the text document, that counts as held. Its eight decimals hold
/// a smaller one with a single digit, or as 0.
const MIN_WEIGHT: f64 = 1e-7;

/// The reader takes a length of type this long, or longer, as 0.
const MAX_LENGTH: f64 = 1e5;

/// Are the lengths and scales of type `t`, written at `scale`, within what the reader's
/// `Texts::style`, `Texts::para` and `AreaFrame::read` read (it reads others as their defaults)?
fn within_reader(t: &TextObject, scale: f64) -> bool {
    let length = |v: f64| (v / scale).is_finite() && (v / scale).abs() < MAX_LENGTH;
    // Scales are written as fractions to eight decimals.
    let factor = |v: f64| v.is_finite() && v / 100.0 >= 1e-7 && v / 100.0 < 100.0;
    let char_ok = |s: &CharStyle| {
        // Sizes are written to eight decimals.
        length(s.size)
            && s.size / scale >= 1e-7
            && s.leading.is_none_or(|l| length(l) && l / scale >= 1e-7)
            // Tracking is written rounded to a whole number.
            && s.tracking.is_finite()
            && s.tracking.round().abs() < MAX_LENGTH
            && length(s.baseline_shift)
            && factor(s.h_scale)
            && factor(s.v_scale)
            && (s.stroke.is_none() || (s.stroke_width.is_finite() && s.stroke_width >= 0.0 && s.stroke_width / scale < MAX_WEIGHT))
    };
    let para_ok = |p: &ParaStyle| [p.left_indent, p.right_indent, p.first_line_indent, p.space_before, p.space_after].into_iter().all(length);
    let max = vectorcraft_doc::AreaOptions::MAX_ROWS_COLUMNS;
    let area_ok = |o: &AreaOptions| {
        [o.gutter, o.row_gutter.unwrap_or(o.gutter), o.first_baseline_min].iter().all(|g| g.is_finite() && *g >= 0.0 && *g / scale <= 10_000.0)
            && o.rows <= max
            && o.columns <= max
    };
    t.runs.iter().all(|r| char_ok(&r.style)) && stored_paras(t).iter().all(para_ok) && (!matches!(t.kind, TextKind::Area { .. }) || area_ok(&t.area))
}

/// The paragraph styles type `t` stores for its paragraphs, in order: the last one is the style of
/// every paragraph after it too ([`TextObject::para_at`]). One alone when every paragraph is alike.
fn stored_paras(t: &TextObject) -> &[ParaStyle] {
    let n = t.paras.len().min(t.paragraph_count());
    t.paras.get(..n).filter(|p| !p.is_empty()).unwrap_or(std::slice::from_ref(&t.para))
}

/// Type `t` ([`block_spaced`]) without the attributes its story can do without when it has no room
/// for them: manual kerning other than 0, language, hyphenation options, justification options,
/// tab stops and the Mojikumi set. Type with Block on keeps its justification options, whose word
/// spacing its sizes are fitted with.
fn without_options(t: &TextObject) -> TextObject {
    let mut bare = t.clone();
    for r in &mut bare.runs {
        r.style.kerning = r.style.kerning.filter(|k| *k == 0.0 && !r.style.optical_kerning);
        r.style.language = None;
    }
    let block = t.dynamic_text && matches!(t.kind, TextKind::Area { .. });
    for p in bare.para_styles_mut() {
        p.hyphenation = HyphenationOptions::default();
        if !block {
            p.justification = JustificationOptions::default();
        }
        p.tabs.clear();
        if para_mojikumi(p).is_some() {
            p.mojikumi = Mojikumi::None;
            p.mojikumi_set = None;
        }
    }
    bare
}

/// The entries of a dictionary of the text document.
type Entries = Vec<(u32, V)>;

/// Calls `f` with each dictionary of the written story `story` that can hold an attribute it can do
/// without ([`without_options`]), and the keys of those attributes there. `block`: its type has Block
/// on, whose justification options are not among them. The keys of an attribute are left out where the
/// run's sheet in `styles` (the character and the paragraph styles written) sets it, and the run
/// writes only the sheet's values and those of type without it: without the keys of these the run
/// would have the sheet's. A key that the sheet of a paragraph the run is in gives its type
/// ([`Sheets::under`]) is left out too.
fn story_options(story: &mut V, block: bool, [chars, paras]: [&Sheets; 2], f: &mut dyn FnMut(&mut Entries, &[u32])) {
    // Manual kerning, in the story's text.
    if let Some(V::Dict(model)) = story.at(&[0]) {
        f(model, &[8]);
    }
    // The hyphenation options, tab stops, Mojikumi set and justification options of a paragraph,
    // and the language of a run.
    let para: [&[u32]; 4] = [&[10, 11, 12, 13, 14, 15], &[30], &[MOJIKUMI], if block { &[] } else { &[7, 17, 18, 19, SINGLE_WORD] }];
    let char: [&[u32]; 1] = [&[38]];
    let (para_unset, char_unset) = (para_sheets::unset(&[]), char_sheets::unset(&[]));
    // The paragraphs the next runs are in, the last first: the characters left of each and the place
    // of its sheet.
    let mut paragraphs = if chars.under.is_empty() { vec![] } else { paragraph_places(story) };
    for (key, attributes, based_on, sheets, unset) in [(5, &para[..], 6, paras, &para_unset), (6, &char[..], 5, chars, &char_unset)] {
        let Some(V::List(runs)) = story.at(&[0, key, 0]) else { continue };
        for run in runs {
            let at = match run.at(&[0, 0, based_on]) {
                Some(V::Int(i)) => usize::try_from(*i).unwrap_or(0),
                _ => 0,
            };
            // Only the sheets of character runs have others under them.
            let under = if sheets.under.is_empty() { HashSet::new() } else { under_run(run, &sheets.under, &mut paragraphs) };
            if let Some(V::Dict(features)) = run.at(&[0, 0, key]) {
                let over_style = |(k, v): &(u32, V)| sheets.sets(at, *k) && unset.iter().any(|(u, d)| u == k && same(d, v));
                let needed = |entry: &(u32, V)| !under.contains(&entry.0) && !over_style(entry) && !sheets.gives(at, entry.0, &entry.1);
                let own = |keys: &&&[u32]| features.iter().any(|entry| keys.contains(&entry.0) && needed(entry));
                let options: Vec<u32> = attributes.iter().filter(own).flat_map(|keys| keys.iter().copied()).collect();
                f(features, &options);
            }
        }
    }
}

/// The whole number at the keys `path` of `v`, 0 where there is none.
fn count_at(v: &mut V, path: &[u32]) -> usize {
    match v.at(path) {
        Some(V::Int(n)) => usize::try_from(*n).unwrap_or(0),
        _ => 0,
    }
}

/// The characters of each paragraph of the written story `story` and the place of its style's sheet,
/// the last paragraph first.
fn paragraph_places(story: &mut V) -> Vec<(usize, usize)> {
    let Some(V::List(runs)) = story.at(&[0, 5, 0]) else { return vec![] };
    runs.iter_mut().rev().map(|run| (count_at(run, &[1]), count_at(run, &[0, 0, 6]))).collect()
}

/// The keys that the paragraphs of the written character run `run` give type, each once, `under` those
/// of each paragraph style's sheet by its place. The run's characters are taken off the end of
/// `paragraphs` ([`paragraph_places`]).
fn under_run(run: &mut V, under: &[Vec<u32>], paragraphs: &mut Vec<(usize, usize)>) -> HashSet<u32> {
    let mut keys = HashSet::new();
    let mut chars = count_at(run, &[1]);
    while chars > 0
        && let Some((left, place)) = paragraphs.last_mut()
    {
        let taken = chars.min(*left);
        keys.extend(under.get(*place).into_iter().flatten().copied());
        (chars, *left) = (chars - taken, *left - taken);
        if *left == 0 {
            paragraphs.pop();
        }
    }
    keys
}

/// Takes the attributes it can do without ([`story_options`]) out of the written story `story`, whose
/// runs then have those of their sheets. Whether it had any.
fn drop_options(story: &mut V, block: bool, styles: [&Sheets; 2]) -> bool {
    let mut had = false;
    story_options(story, block, styles, &mut |entries, options| {
        let before = entries.len();
        entries.retain(|(k, _)| !options.contains(k));
        had |= entries.len() < before;
    });
    had
}

/// Type `t` to ask [`holds`] about before Dynamic Text sets its sizes: `t` itself, or where its sizes,
/// leading or baseline shifts may be past what the reader reads ([`within_reader`]), a copy with ones
/// it reads. Dynamic Text changes no other value that [`holds`] looks at
/// ([`vectorcraft_text::scaled`]), and changes the sizes of area type only with Shrink Text to Fit.
pub(in crate::ai_editing) fn before_fitting(t: &TextObject) -> Cow<'_, TextObject> {
    let scale = story_scale(t);
    let fits = match &t.kind {
        TextKind::Point => false,
        TextKind::Area { .. } => t.area.fit.min_scale().is_some(),
        TextKind::OnPath { .. } => true,
    };
    if !(t.dynamic_text && fits) || within_reader(t, scale) {
        return Cow::Borrowed(t);
    }
    let mut t = t.clone();
    for r in &mut t.runs {
        (r.style.size, r.style.leading, r.style.baseline_shift) = (10.0 * scale, None, 0.0);
    }
    Cow::Owned(t)
}

/// Are the runs of `t` characters (no inline graphics, and none of the characters a story ends its
/// paragraphs and lines with, `\r` and `\x03`) filled and stroked with solid colors, patterns,
/// gradients the data holds or nothing ([`held_color`]), with a fill opacity and a stroke opacity of
/// 1 where they paint?
fn runs_held(t: &TextObject) -> bool {
    t.runs.iter().all(|r| {
        r.inline.is_none()
            && !r.text.contains(['\r', '\u{3}'])
            && held_color(&r.style.fill).is_some()
            && held_color(&r.style.stroke).is_some()
            && (r.style.fill.is_none() || r.style.fill_opacity >= 1.0)
            && (!r.style.has_stroke() || r.style.stroke_opacity >= 1.0)
    })
}

/// The story of a thread whose frames `texts` (in order) each hold a slice of it: their runs one
/// after another, and their paragraphs' attributes, a paragraph split between two frames once (a
/// frame whose text before it doesn't end with a paragraph break continues that paragraph), and
/// whether a paragraph split between two frames has other attributes in the second (left out:
/// the story keeps the first's). A thread without characters is one empty paragraph with the
/// attributes of its first frame, and those of another frame that differ are left out too. Each
/// frame's text has the word spacing its layout sets it in ([`block_spaced`]). Patterns and gradients
/// are placed in the document, each by its own frame's matrix.
fn joined(texts: &[&TextObject]) -> Option<(TextObject, bool)> {
    let spaced: Vec<Cow<TextObject>> = texts.iter().map(|t| block_spaced(t)).collect();
    let texts: &[&TextObject] = &spaced.iter().map(AsRef::as_ref).collect::<Vec<_>>();
    let mut whole = (*texts.first()?).clone();
    whole.dynamic_text = texts.iter().any(|t| t.dynamic_text);
    whole.runs.clear();
    let mut last: Option<&ParaStyle> = None;
    let mut differs = false;
    // Whether the story so far has text, and ends with a paragraph break.
    let (mut started, mut ended) = (false, false);
    for t in texts.iter().filter(|t| has_characters(t)) {
        let continues = started && !ended;
        (started, ended) = (true, t.plain_text().ends_with('\n'));
        let own = stored_paras(t);
        if continues && own.first() != last {
            differs = true;
        }
        last = own.last();
        whole.runs.extend(t.runs.iter().filter(|r| !r.text.is_empty()).map(|r| placed_run(r.clone(), t.xf)));
    }
    if whole.runs.is_empty() {
        let first: &TextObject = texts.first()?;
        let paras = first.paragraph_styles();
        let style = |t: &TextObject| t.runs.first().map(|r| placed_run(r.clone(), t.xf).style);
        differs = texts.iter().any(|t| style(t) != style(first) || t.paragraph_styles() != paras);
        whole.runs = first.runs.iter().map(|r| placed_run(r.clone(), first.xf)).collect();
        whole.set_paragraph_styles(paras);
        return Some((whole, differs));
    }
    whole.set_paragraph_styles(vectorcraft_text::thread::story_paras(texts, &[]));
    Some((whole, differs))
}

/// The frame of area type or the path of type on a path, in document coordinates: when the matrix
/// of type `t` only moves it and scales it by one factor (as a large canvas does), its frame or
/// path through that matrix ([`story_scale`] puts the factor into its lengths). `None` for point
/// type and for type that is turned, mirrored, skewed or scaled by two factors.
fn shape(t: &TextObject) -> Option<PathData> {
    let [a, b, c, d, e, f] = t.xf.as_coeffs();
    let even = a > 0.0 && (a - d).abs() <= a * 1e-9 && b == 0.0 && c == 0.0 && e.is_finite() && f.is_finite();
    match &t.kind {
        TextKind::Area { frame } if even => Some(frame.transformed(t.xf)),
        TextKind::OnPath { path, .. } if even => Some(path.transformed(t.xf)),
        _ => None,
    }
}

/// Has text object `n` no fills, strokes or effects of its own that paint or show?
pub(super) fn plain(n: &Node) -> bool {
    n.appearance.items.iter().all(|i| !i.visible() || (i.paint().is_none() && !i.effects().iter().any(|e| e.visible)))
        && !n.appearance.effects.iter().any(|e| e.visible)
}

/// Has text object `n` a hidden fill or stroke of its own with a paint? The text document doesn't hold
/// it, so without an art style only the type's outlines, with their warning, say that it is lost.
pub(super) fn hides_paint(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| !i.visible() && !i.paint().is_none())
}

/// The area type of `doc` whose wrap shapes the reader of the editing data works out again as they
/// are ([`vectorcraft_doc::text::resolve_wrap`], which the reader runs on what it reads): the
/// shapes are the ones the wrap objects above it give it now, and each of those objects is written
/// as itself and read back with the same outline and options ([`wrap_source_held`]), or is a blend
/// that reads back with the same bounds and options ([`wrap_blend_held`]), in layers
/// and groups written as they are ([`plain_containers`]). `styled`: the objects that may be written
/// with an art style, and `has_style` whether one of them is, asked at most once for each on the
/// layers. Empty when the shapes of the area type on the layers, or those of the type found there as
/// the reader counts them, would hold more anchors than the reader copies into them
/// ([`crate::import::MAX_WRAP_WORK`]). The type in opacity masks and symbols is added by
/// [`stored_wraps_held`].
pub(in crate::ai_editing) fn wraps_held(
    doc: &Document,
    styled: &HashMap<NodeId, Arc<Node>>,
    has_style: &mut dyn FnMut(&Node) -> bool,
) -> HashSet<NodeId> {
    let mut held = HashSet::new();
    if vectorcraft_doc::text::wrap_work(doc) > crate::import::MAX_WRAP_WORK {
        return held;
    }
    let mut plain_in = HashSet::new();
    for layer in &doc.layers {
        plain_containers(layer, true, &mut plain_in);
    }
    let mut checked: HashMap<NodeId, bool> = HashMap::new();
    // What the reader counts for the type in `held` ([`vectorcraft_doc::text::wrap_work`]): a group
    // counts one more for each subpath, also where the writer makes a path one ([`super::one_in_group`]).
    let mut work = 0usize;
    vectorcraft_doc::text::wrap_sources(doc, |n, sources, shapes| {
        let NodeKind::Text(t) = &n.kind else { return };
        if t.wrap.is_empty() || shapes != t.wrap || !plain_in.contains(&n.id) {
            return;
        }
        let mut sure = |s: &Node| {
            *checked.entry(s.id).or_insert_with(|| plain_in.contains(&s.id) && (wrap_source_held(s, styled, has_style) || wrap_blend_held(s, styled)))
        };
        if sources.iter().all(|s| sure(s)) {
            held.insert(n.id);
            for (s, shape) in sources.iter().zip(&shapes) {
                let subpaths = &shape.path.subpaths;
                let grouped = matches!(s.kind, NodeKind::Group { .. }) || super::one_in_group(s);
                let anchors: usize = subpaths.iter().map(|sp| sp.anchors.len()).sum();
                work = work.saturating_add(anchors + 1 + if grouped { subpaths.len() } else { 0 });
            }
        }
    });
    if work > crate::import::MAX_WRAP_WORK {
        held.clear();
    }
    // The reader takes what the layers leave of its limit for the masks' art and the symbols'.
    let left = crate::import::MAX_WRAP_WORK.saturating_sub(vectorcraft_doc::text::wrap_work(doc).max(work));
    stored_wraps_held(doc, left, styled, has_style, &mut held);
    held
}

/// Adds to `held` the area type of [`wraps_held`] in the art of the opacity masks on `doc`'s layers
/// and in that of its symbols, whose art the reader lays out in the same way
/// ([`vectorcraft_doc::text::resolve_symbol_wrap`]). The members of a plain group are the stack. A
/// symbol written at another size than its art's ([`crate::symbol_guides::definition_xf`]) isn't
/// looked at, nor are the masks in a symbol's art, whose type is written as outlines. Art past `left`,
/// with twice its work for the groups the writer can add, and all the art after it hold none.
fn stored_wraps_held(
    doc: &Document,
    mut left: usize,
    styled: &HashMap<NodeId, Arc<Node>>,
    has_style: &mut dyn FnMut(&Node) -> bool,
    held: &mut HashSet<NodeId>,
) {
    let mut masks: Vec<&Arc<Node>> = vec![];
    for layer in &doc.layers {
        vectorcraft_doc::swatches::walk_with_masks(layer, &mut |n| masks.extend(n.extras().mask.as_deref().map(|m| &m.art)));
    }
    let none = HashMap::new();
    let symbols = doc.symbols.iter().map(|s| (&s.art, &none, crate::symbol_guides::definition_xf(doc, &s.name) == Affine::IDENTITY));
    let arts = masks.into_iter().map(|art| (art, styled, true)).chain(symbols);
    // Type that the reader wraps otherwise somewhere: copies of a mask or a symbol share the ids in its art.
    let mut lost = vec![];
    let mut full = false;
    for (art, styled, own_size) in arts {
        let units = vectorcraft_doc::text::symbol_wrap_copy_units(art, true).saturating_mul(2);
        let stack = own_size && matches!(art.kind, NodeKind::Group { clip: false, .. }) && art.extras().wrap.is_none();
        let rest = left.checked_sub(units);
        full |= units > 0 && rest.is_none();
        let Some(rest) = rest.filter(|_| stack && units > 0 && !full) else {
            art.walk(&mut |n| lost.extend(matches!(&n.kind, NodeKind::Text(t) if !t.wrap.is_empty()).then_some(n.id)));
            continue;
        };
        left = rest;
        let mut plain_in = HashSet::new();
        plain_containers(art, false, &mut plain_in);
        let mut checked: HashMap<NodeId, bool> = HashMap::new();
        vectorcraft_doc::text::symbol_wrap_sources(art, true, |n, sources, shapes| {
            let NodeKind::Text(t) = &n.kind else { return };
            if t.wrap.is_empty() {
                return;
            }
            let mut sure = |s: &Node| *checked.entry(s.id).or_insert_with(|| plain_in.contains(&s.id) && wrap_source_held(s, styled, has_style));
            if shapes == t.wrap && plain_in.contains(&n.id) && sources.iter().all(|s| sure(s)) {
                held.insert(n.id);
            } else {
                lost.push(n.id);
            }
        });
    }
    lost.iter().for_each(|id| _ = held.remove(id));
}

/// Adds to `out` the objects with text wrap options and the text objects in `n` (a top-level layer
/// when `top`) that sit only in layers and groups written as they are: layers and sublayers that
/// don't clip and have no effects, and groups that don't clip, have no fills, strokes, effects,
/// graphic style, opacity mask or graph ([`own_plain`]).
fn plain_containers(n: &Node, top: bool, out: &mut HashSet<NodeId>) {
    let plain = match &n.kind {
        NodeKind::Layer { clip, .. } => !clip && n.appearance.effects.is_empty(),
        NodeKind::Group { clip, .. } => !top && !clip && n.appearance.items.is_empty() && own_plain(n),
        _ => false,
    };
    if !plain {
        return;
    }
    for c in n.children().map(Vec::as_slice).unwrap_or_default() {
        if c.extras().wrap.is_some() || matches!(c.kind, NodeKind::Text(_)) {
            out.insert(c.id);
        }
        plain_containers(c, false, out);
    }
}

/// Has object `n` no effects, graphic style, opacity mask or graph, and is it no ruler guide and no
/// compound shape, which is written as the area it draws? A group that is so is written without an
/// art style ([`super::styles::styled_objects`]).
fn own_plain(n: &Node) -> bool {
    !n.is_compound_shape()
        && n.appearance.effects.is_empty()
        && n.appearance.items.iter().all(|i| i.effects().is_empty())
        && n.extras().graphic_style.is_none()
        && n.extras().mask.is_none()
        && n.extras().graph.is_none()
        && !n.is_ruler_guide()
}

/// Is wrap object `n` written as itself and read back with the same outline and text wrap options:
/// an offset the writer and the reader keep as it is (-1000 to 1000 pt) and a plain object
/// ([`plain_wrap_art`])?
fn wrap_source_held(n: &Node, styled: &HashMap<NodeId, Arc<Node>>, has_style: &mut dyn FnMut(&Node) -> bool) -> bool {
    n.extras().wrap.is_some_and(|w| w.offset.is_finite() && w.offset.abs() <= 1000.0) && plain_wrap_art(n, styled, has_style)
}

/// Is wrap object `n` a blend on the layers that area type wraps around by the same bounds after
/// reopening: one without a spine of its own, whose key objects are all shown and plain
/// ([`plain_wrap_art`]) without an art style, with an offset the writer and the reader keep as it is?
/// Written live, it reads back with those key objects, whose bounds are the blend's. Written as its
/// steps, its options are on the rectangle of its bounds ([`Writer::wrap_on_bounds`]).
fn wrap_blend_held(n: &Node, styled: &HashMap<NodeId, Arc<Node>>) -> bool {
    let NodeKind::Blend { children: keys, spec } = &n.kind else { return false };
    let key_held = |k: &Node| k.visible && k.extras().wrap.is_none() && !styled.contains_key(&k.id) && plain_wrap_art(k, styled, &mut |_| false);
    n.extras().wrap.is_some_and(|w| w.offset.is_finite() && w.offset.abs() <= 1000.0)
        && n.appearance.items.is_empty()
        && own_plain(n)
        && spec.spine.is_none()
        && n.geometric_bounds().is_some_and(|b| b.is_finite() && b.width() > 0.0 && b.height() > 0.0)
        && keys.iter().all(|k| key_held(k))
}

/// Does the reader read `n`, written with an art style, as the object with that style whatever else
/// the file holds: are its fills and strokes that paint solid colors, without brushes or dashes
/// fitted to corners? The reader compares objects with such dashes with their drawn look, only so
/// many in a file, and reads a brush where the Brushes panel keeps it.
fn solid_items(n: &Node) -> bool {
    n.appearance.items.iter().filter(|i| !i.paint().is_none()).all(|i| {
        let line = match i {
            AppearanceItem::Fill(_) => true,
            AppearanceItem::Stroke(s) => s.brush.is_none() && !s.dash.as_ref().is_some_and(|d| d.align_corners && d.is_dashed()),
        };
        line && matches!(i.paint(), Paint::Solid { .. })
    })
}

/// Is `n` written as one object of its own kind that the reader reads back with the same outline
/// ([`vectorcraft_doc::text::resolve_wrap`]): a path of one subpath, a compound path of visible
/// paths with two subpaths or more in all, each with an art style of solid fills and strokes
/// ([`solid_items`], `has_style`) or painted with no paint, a solid fill, a plain line of a solid color or both, or a
/// group that doesn't clip of such paths, compound paths and groups (hidden ones too) without text
/// wrap options of their own; each without effects, graphic style, opacity mask or graph
/// ([`own_plain`]). Each subpath has two anchors or more.
fn plain_wrap_art(n: &Node, styled: &HashMap<NodeId, Arc<Node>>, has_style: &mut dyn FnMut(&Node) -> bool) -> bool {
    let solid = |p: &Paint| matches!(p, Paint::Solid { .. });
    let mut painted = || {
        if styled.contains_key(&n.id) {
            if !solid_items(n) {
                return false;
            }
            if has_style(n) {
                return true;
            }
        }
        // Without an art style, `n` is written as its drawn look.
        match super::visible_items(n).as_slice() {
            [] => true,
            [AppearanceItem::Fill(f)] => solid(&f.paint),
            [AppearanceItem::Stroke(s)] => solid(&s.paint) && crate::ai_ops::plain_stroke(s),
            // A fill and a stroke of their own transparency are two objects.
            items @ [AppearanceItem::Fill(f), AppearanceItem::Stroke(s)] => {
                !items.iter().any(|i| super::translucent(i)) && solid(&f.paint) && solid(&s.paint) && crate::ai_ops::plain_stroke(s)
            }
            _ => false,
        }
    };
    let whole = |p: &PathData| p.subpaths.iter().all(|sp| sp.anchors.len() >= 2);
    own_plain(n)
        && match &n.kind {
            NodeKind::Path { path, clipping: false, guide: false, .. } => path.subpaths.len() == 1 && whole(path) && painted(),
            // One subpath in all would be written, and read back, as a path.
            NodeKind::Compound { children, .. } => {
                let subpaths: usize = children.iter().filter_map(|c| c.path_data()).map(|p| p.subpaths.len()).sum();
                let members = children.iter().all(|c| {
                    c.visible
                        && matches!(&c.kind, NodeKind::Path { path, clipping: false, guide: false, .. } if !path.subpaths.is_empty() && whole(path))
                });
                subpaths > 1 && members && painted()
            }
            NodeKind::Group { children, clip: false } => {
                n.appearance.items.is_empty() && children.iter().all(|c| c.extras().wrap.is_none() && plain_wrap_art(c, styled, has_style))
            }
            _ => false,
        }
}

/// Is the end bracket of type on an open path so near the path's end that the reader reads it as
/// no bracket (`Story::node`: within 0.02 of a segment), at its place in the four decimals written?
fn end_read_as_none(t: &TextObject) -> bool {
    let (Some((_, end)), Some(segs)) = (t.kind.path_span(), shape(t).as_ref().and_then(segments)) else { return false };
    !closed(&segs) && end < 1.0 - 1e-9 && place_held(place_on(&segs, end)) >= segs.len() as f64 - 0.02
}

/// The number `v`, a place on a path (a segment's index plus the place in it) or a point's coordinate
/// on the canvas, as the text document holds it: to four decimals.
fn place_held(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}

/// Move the points of `path` to where the text document holds them, to four decimals on the canvas,
/// `placed` taking the path there; or to where the art has them, `placed` taking the path to art space.
pub(super) fn points_as_written(path: &mut PathData, placed: Affine) {
    let back = placed.inverse();
    let held = |p: &mut Point| {
        let at = placed * *p;
        *p = back * Point::new(place_held(at.x), place_held(at.y));
    };
    for a in path.subpaths.iter_mut().flat_map(|sp| sp.anchors.iter_mut()) {
        [&mut a.p, &mut a.h_in, &mut a.h_out].into_iter().for_each(held);
    }
}

/// The places on `segments`, the path of type on a path of kind `kind`, where its start and end
/// brackets are. Round a closed path the end is the start plus the run, past the last segment when
/// the run passes the path's start.
fn brackets(kind: &TextKind, segments: &[[f64; 8]]) -> [f64; 2] {
    let (start, end) = kind.path_span().unwrap_or((0.0, 1.0));
    let s = place_on(segments, start);
    let e = if closed(segments) {
        let run = (end - start).clamp(0.0, 1.0);
        if run >= 1.0 - 1e-9 { s + segments.len() as f64 } else { place_on(segments, end.rem_euclid(1.0)) }
    } else {
        place_on(segments, end)
    };
    [s, e]
}

/// The inset of area type with the options `o` in the units of the text document, `scale` document
/// points each: 0 for none. `None` for one the reader's `AreaFrame` would read as another, there or
/// in the document's points, of which the canvas has `canvas_scale` to one of its own
/// ([`TextDoc::canvas_scale`]).
fn held_inset(o: &AreaOptions, scale: f64, canvas_scale: f64) -> Option<f64> {
    let inset = o.inset / scale;
    let read = 0.0..=crate::import::MAX_AREA_LENGTH;
    (read.contains(&inset) && read.contains(&(inset * canvas_scale))).then_some(inset)
}

/// The First Baseline of area type with the options `o` and its minimum in the units of the text
/// document, `scale` document points each, when the font's metrics measure it
/// ([`FirstBaselineMeasure::Font`]): the text document has no option for it, so the header names it
/// ([`FONT_BASELINE`]). `None` for one the text document holds.
fn font_baseline(o: &AreaOptions, scale: f64) -> Option<(FirstBaseline, f64)> {
    let measured = matches!(o.first_baseline, FirstBaseline::Ascent | FirstBaseline::EmBoxHeight);
    (measured && o.first_baseline_measure == FirstBaselineMeasure::Font).then_some((o.first_baseline, o.first_baseline_min / scale))
}

/// How far below the tops of its rows and columns area type laid out in `lines` has the baselines of
/// their first lines. `None` without lines, or when they aren't all at one distance.
fn first_lines_at(lines: &[vectorcraft_text::LineInfo]) -> Option<f64> {
    let mut firsts = lines.chunk_by(|a, b| a.region == b.region).filter_map(|cell| cell.first()).map(|line| line.first_baseline);
    let at = firsts.next()?;
    firsts.all(|other| (other - at).abs() < 0.01).then_some(at)
}

/// The First Baseline by the letters, and its minimum, that leaves the lines of area type `t`, whose own
/// is by the font's metrics, nearest to where they are: its own Em Box Height, or a Fixed one where its
/// first lines are. Centered lines in a frame that isn't a rectangle have their place by the height of
/// the first line too, so for those it can be a Fixed one at the first line's ascent. `None` without
/// lines, or when the first lines of its rows and columns aren't all at one distance.
fn nearest_by_letters(t: &TextObject) -> Option<(FirstBaseline, f64)> {
    let lines_of = |t: &TextObject| vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).lines;
    let lines = lines_of(t);
    let fixed = (FirstBaseline::Fixed, first_lines_at(&lines)?);
    let own = Some((t.area.first_baseline, t.area.first_baseline_min)).filter(|own| own.0 == FirstBaseline::EmBoxHeight);
    let by_ascent = lines.first().filter(|_| t.area.vertical_align == VerticalAlign::Center).map(|line| (FirstBaseline::Fixed, line.ascent));
    if own.is_none() && by_ascent.is_none() {
        return Some(fixed);
    }
    // How far the line that goes farthest is then from its place.
    let farthest = |(kind, min): (FirstBaseline, f64)| {
        let mut other = t.clone();
        (other.area.first_baseline, other.area.first_baseline_min) = (kind, min);
        other.area.first_baseline_measure = FirstBaselineMeasure::Letters;
        let other = lines_of(&other);
        let alike = other.len() == lines.len() && other.iter().zip(&lines).all(|(a, b)| a.region == b.region);
        if alike { other.iter().zip(&lines).map(|(a, b)| (a.baseline - b.baseline).abs()).fold(0.0, f64::max) } else { f64::INFINITY }
    };
    let (mut nearest, mut least) = (fixed, f64::INFINITY);
    for way in own.into_iter().chain([fixed]).chain(by_ascent) {
        let by = farthest(way);
        if by + 0.01 < least {
            (nearest, least) = (way, by);
        }
        if least < 0.01 {
            break;
        }
    }
    Some(nearest)
}

/// Key 10 of the frame of area type `t`, at `scale` document points to a unit of the text document: the
/// kind of its First Baseline and its minimum. `None` for an Ascent, which files leave out. One that
/// the text document has no option for ([`font_baseline`]) is written as [`nearest_by_letters`] says.
/// Vertical type's is its own kind, as its columns go by the font's metrics with either measure. So is
/// that of type aligned other than to the top with a line shift in use, which leads from the alignment
/// here to where the file the type came from, with the same kind, had the lines.
fn first_baseline_entry(t: &TextObject, scale: f64) -> Option<V> {
    let o = &t.area;
    let shifted = o.vertical_align != VerticalAlign::Top && t.lines_lower() != (0.0, 0.0);
    let other = if t.vertical || shifted { None } else { font_baseline(o, scale).and_then(|_| nearest_by_letters(t)) };
    let (first_baseline, min) = other.unwrap_or((o.first_baseline, o.first_baseline_min));
    let kind = match first_baseline {
        FirstBaseline::Ascent => return None,
        FirstBaseline::Fixed => 0,
        FirstBaseline::CapHeight => 2,
        FirstBaseline::Leading => 3,
        FirstBaseline::XHeight => 4,
        FirstBaseline::EmBoxHeight => 5,
    };
    Some(dict(vec![(0, V::Int(kind)), (1, real(min / scale))]))
}

/// The number that spaces type on a path `t` as it is spaced (its `path_spacing`), at `scale`
/// (document points to a unit of the text document), as the reader's `Story::space_on_path` reads
/// it: a whole number, as files keep it, so the spacing may move by up to a quarter of a point of the
/// document, which has `canvas_scale` points to one of the canvas ([`TextDoc::canvas_scale`]). 0
/// for no spacing. `None` where the text document can't be known to hold the spacing: other than in
/// the horizontal Rainbow type files show the number for, above 0 aligned by the baseline and below
/// 0 aligned by the ascender; where the number would round to 0, move the spacing further (on a large
/// canvas) or pass the largest the reader takes;
/// and where the path is straight or bends both ways between the brackets, as the
/// number would space each bend by another share of it ([`crate::import::spacing_share`]).
fn spacing_number(t: &TextObject, scale: f64, canvas_scale: f64) -> Option<i64> {
    spacing_held(t, scale, canvas_scale).map(|(number, _)| number)
}

/// [`spacing_number`], with the share of it that the reader spaces the type by.
fn spacing_held(t: &TextObject, scale: f64, canvas_scale: f64) -> Option<(i64, f64)> {
    /// The furthest a whole number may move the spacing, in document points: the most rounding moves
    /// it off a large canvas, where it opens the glyphs up.
    const MAX_MOVE: f64 = 0.25;
    let spacing = t.path_spacing / scale;
    // Below what makes a whole number (an imported file's spacing is measured to a few hundredths),
    // and what the layout takes as none.
    if !spacing.is_finite() || (spacing * canvas_scale / crate::import::spacing_share(true)).abs() < 0.5 {
        return Some((0, 0.0));
    }
    let shown = match t.path_align {
        PathAlign::Baseline => spacing > 0.0,
        PathAlign::Ascender => spacing < 0.0,
        PathAlign::Descender | PathAlign::Center => false,
    };
    if t.path_effect != PathEffect::Rainbow || !shown || t.vertical {
        return None;
    }
    let (path, span) = (shape(t)?, t.kind.path_span()?);
    let turn = crate::import::turn_under(&path.to_bezpath(), span.0, span.1);
    if turn.abs() <= crate::import::STRAIGHT_TURN || bends_both_ways(&path, span) {
        return None;
    }
    let closes = turn * spacing > 0.0;
    let share = crate::import::spacing_share(closes);
    let number = (spacing / share).round();
    if (number * share - spacing).abs() * canvas_scale > MAX_MOVE + 1e-9 {
        return None;
    }
    (1.0..=crate::import::MAX_SPACING_NUMBER).contains(&number.abs()).then_some((number as i64, share))
}

/// The share of `number` that the reader's `Story::space_on_path` spaces type `t` by, between the
/// brackets it has: none where its path doesn't turn there.
fn share_read(t: &TextObject, number: i64) -> f64 {
    let (Some(path), Some((from, to))) = (shape(t), t.kind.path_span()) else { return 0.0 };
    let turn = crate::import::turn_under(&path.to_bezpath(), from, to);
    if turn.abs() <= crate::import::STRAIGHT_TURN { 0.0 } else { crate::import::spacing_share(turn * number as f64 > 0.0) }
}

/// Does `path` bend both ways between `from` and `to` (as [`TextKind::path_span`] gives them): one
/// way by more than a twentieth of the other? A corner at either end doesn't count, as in
/// [`crate::import::turn_under`], except once round a whole closed path.
fn bends_both_ways(path: &PathData, (from, to): (f64, f64)) -> bool {
    /// How many steps the stretch is measured in.
    const STEPS: u32 = 256;
    let path = ArcPath::new(path);
    let (from, to) = (from * path.len(), to * path.len());
    // The first and last directions are those just inside the ends (`near`: what two measures of
    // the path's length may differ by, a hair of a point), so a corner on an end lies outside. A
    // whole lap ends just past its start, so it counts a corner there once.
    let near = (2e-4 + path.len() * 1e-12).min((to - from) * 0.25);
    let whole = path.is_closed() && to - from >= path.len() * (1.0 - 1e-12);
    let (from, to) = (from + near, if whole { to + near } else { to - near });
    let direction = |i: u32| path.at(from + (to - from) * f64::from(i) / f64::from(STEPS)).1;
    let (mut away, mut towards) = (0.0, 0.0);
    let mut last = direction(0);
    for i in 1..=STEPS {
        let next = direction(i);
        let turn = last.cross(next).atan2(last.dot(next));
        if turn > 0.0 {
            away += turn
        } else {
            towards -= turn
        }
        last = next;
    }
    f64::min(away, towards) > f64::max(away, towards) / 20.0
}

/// The Type on a Path Options of `t` (key 11 of its frame) at `scale` and `canvas_scale`, as the reader's
/// `PathFrame::read` reads them, each default left out: the effect (key 1), Align to Path (key 2)
/// and the spacing number ([`spacing_number`], keys 4 and 18). `None` when every option is at its
/// default. Flip needs no key: flipped type keeps its path running the other way.
fn path_options(t: &TextObject, scale: f64, canvas_scale: f64) -> Option<V> {
    let effect = match t.path_effect {
        PathEffect::Rainbow => None,
        PathEffect::Skew => Some(1),
        PathEffect::Ribbon3d => Some(2),
        PathEffect::StairStep => Some(3),
        PathEffect::Gravity => Some(4),
    };
    let align = match t.path_align {
        PathAlign::Ascender => Some(0),
        PathAlign::Descender => Some(1),
        PathAlign::Center => Some(2),
        PathAlign::Baseline => None,
    };
    let mut d: Vec<(u32, V)> = [(1, effect), (2, align)].into_iter().filter_map(|(k, code)| Some((k, V::Int(code?)))).collect();
    if let Some(number) = spacing_number(t, scale, canvas_scale).filter(|n| *n != 0) {
        d.extend([(4, V::Int(number)), (18, V::Real(number as f64))]);
    }
    if d.is_empty() {
        return None;
    }
    // Key 6 is false wherever files keep options; with it true the reader takes none of them.
    d.push((6, V::Bool(false)));
    Some(dict(d))
}

/// Insert Aki Left or Right `v` as the text document holds it: 0 to [`MAX_AKI`] in 1/1000 em, and 0
/// for a value that is not a number.
fn held_aki(v: f64) -> f64 {
    if v.is_nan() { 0.0 } else { v.clamp(0.0, MAX_AKI) }
}

/// Character Rotation `v` as the reader reads key 10 back: its remainder after whole turns
/// (exact), written to eight decimals; one that reaches a whole turn there comes back as 0 (360°
/// is upright), and below that the rounding is within the tolerance of the other lengths. 0 for
/// a value that is not finite.
fn held_turn(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let turn = v % 360.0;
    if eight_decimals(turn).abs() >= 360.0 { 0.0 } else { turn }
}

/// `v` as [`V::Small`] writes it, to eight decimals.
fn eight_decimals(v: f64) -> f64 {
    (v * 1e8).round() / 1e8
}

/// Has `text` characters that automatic kerning sets on their proportional widths?
fn has_east_asian(text: &str) -> bool {
    text.chars().any(vectorcraft_text::is_cjk)
}

/// Does key 11 of a run of `text` in style `st` hold its Proportional Metrics? Only automatic
/// kerning by the font's own pairs sets East Asian characters on their proportional widths, and
/// other characters have none to keep.
fn holds_proportional_metrics(st: &CharStyle, text: &str) -> bool {
    st.proportional_metrics && !st.optical_kerning && st.kerning != Some(0.0) && has_east_asian(text)
}

/// The manual kerning of characters in style `st` that key 8 of their story's text holds, as the
/// reader's `manual_kerning` reads it, in thousandths of an em. `None` for automatic kerning, for a
/// value the reader doesn't read, and for a 0 without optical kerning, which key 11 of the run holds
/// as no automatic kerning.
fn held_kerning(st: &CharStyle) -> Option<f64> {
    st.kerning.filter(|k| *k != 0.0 || st.optical_kerning).map(eight_decimals).filter(|k| k.abs() < 1e5)
}

/// The manual kerning of `runs` ([`held_kerning`]) as key 8 of their story's text holds it: runs of
/// characters, each its length and its value, neighbors of one value together. Empty when no
/// character has any.
fn kern_runs(runs: &[TextRun]) -> Vec<(usize, Option<f64>)> {
    let mut out: Vec<(usize, Option<f64>)> = vec![];
    for r in runs.iter().filter(|r| !r.text.is_empty()) {
        let (n, kerning) = (r.text.chars().count(), held_kerning(&r.style));
        match out.last_mut() {
            Some((count, last)) if *last == kerning => *count += n,
            _ => out.push((n, kerning)),
        }
    }
    if out.iter().all(|(_, k)| k.is_none()) {
        out.clear();
    }
    out
}

/// Have the characters `runs` of a story more runs of manual kerning than the reader reads?
fn kerning_past_reader(runs: &[TextRun]) -> bool {
    kern_runs(runs).len() > crate::import::MAX_KERN_RUNS
}

/// Most tab stops the paragraphs of a text document write in all, so stops take at most a small part of
/// the bytes and values the reader reads ([`TextDoc::fits`]). A paragraph with the stops of its style
/// writes none. A story past it is written without its stops.
pub(in crate::ai_editing) const MAX_DOC_TABS: usize = 1 << 17;

/// Hyphenation options `h` as the reader's `Texts::para` reads keys 10 to 15 back, at `scale`
/// (document points to a unit of the text document): an option out of the range it reads at its
/// default.
fn held_hyphenation(h: &HyphenationOptions, scale: f64) -> HyphenationOptions {
    let d = HyphenationOptions::default();
    let within = |v: u32, lo: u32, hi: u32, default: u32| if (lo..=hi).contains(&v) { v } else { default };
    HyphenationOptions {
        words_longer_than: within(h.words_longer_than, 1, 25, d.words_longer_than),
        after_first: within(h.after_first, 1, 15, d.after_first),
        before_last: within(h.before_last, 1, 15, d.before_last),
        hyphen_limit: within(h.hyphen_limit, 0, 25, d.hyphen_limit),
        zone: if (0.0..=1296.0).contains(&eight_decimals(h.zone / scale)) { h.zone } else { d.zone },
        capitalized: h.capitalized,
    }
}

/// Justification options `j` as the reader's `para_style` reads keys 7 and 17 to 20 back: percent
/// to four decimals, in the ranges of the options, and an Auto Leading of 0 as the default.
fn held_justification(j: &JustificationOptions) -> JustificationOptions {
    let d = JustificationOptions::default();
    let percent = |v: f64| crate::import::justification_percent(v / 100.0);
    let mut held = JustificationOptions {
        word_spacing: j.word_spacing.map(percent),
        letter_spacing: j.letter_spacing.map(percent),
        glyph_scaling: j.glyph_scaling.map(percent),
        auto_leading: Some(percent(j.auto_leading)).filter(|v| *v > 0.0).unwrap_or(d.auto_leading),
        single_word: j.single_word,
    };
    held.keep_in_range();
    held
}

/// Are justification options `j` held but for the rounding of their percentages to four decimals
/// ([`held_justification`])?
fn justification_held(j: &JustificationOptions) -> bool {
    let held = held_justification(j);
    let percents = |j: &JustificationOptions| [j.word_spacing, j.letter_spacing, j.glyph_scaling, [j.auto_leading; 3]].concat();
    percents(&held).iter().zip(percents(j)).all(|(a, b)| (a - b).abs() <= 1e-4)
}

/// Tab stops `tabs` as the reader's `Texts::para` reads key 30 back, at `scale` (document points to a
/// unit of the text document): those at a position it reads, sorted, one at a place (by their
/// positions as written, which the reader compares), with the leaders it reads
/// ([`crate::import::held_leader`]), at most [`crate::import::MAX_TABS`].
fn held_tabs(tabs: &[TabStop], scale: f64) -> Vec<TabStop> {
    #[cfg(test)]
    TAB_LISTS.set(TAB_LISTS.get() + 1);
    let written = |t: &TabStop| eight_decimals(t.position / scale);
    let mut held: Vec<TabStop> = tabs
        .iter()
        .filter(|t| (0.0..=crate::import::MAX_TAB_POSITION).contains(&written(t)))
        .map(|t| TabStop {
            position: t.position,
            align: t.align,
            leader: crate::import::held_leader(&t.leader),
            // The reader takes a control character as a period.
            align_on: if t.align_on.is_control() { '.' } else { t.align_on },
        })
        .collect();
    held.sort_by(|a, b| a.position.total_cmp(&b.position));
    held.dedup_by(|a, b| (written(a) - written(b)).abs() < 1e-6);
    held.truncate(crate::import::MAX_TABS);
    held
}

/// The key of Single Word Justification.
const SINGLE_WORD: u32 = 20;

/// Justification options `j` ([`held_justification`]) as the text document's keys 7 and 17 to 20.
/// `rtl`: they are a right-to-left paragraph's, whose left and right alignments of a single word are
/// each other's.
fn justification_entries(j: &JustificationOptions, rtl: bool) -> [(u32, V); 5] {
    let spacing = |s: [f64; 3]| V::List(s.iter().map(|v| real(v / 100.0)).collect());
    let single_word = match j.single_word {
        SingleWordJustify::AlignLeft if rtl => 1,
        SingleWordJustify::AlignRight if rtl => 0,
        SingleWordJustify::AlignLeft => 0,
        SingleWordJustify::AlignRight => 1,
        SingleWordJustify::AlignCenter => 2,
        SingleWordJustify::FullJustify => 6,
    };
    [
        (7, real(j.auto_leading / 100.0)),
        (17, spacing(j.word_spacing)),
        (18, spacing(j.letter_spacing)),
        (19, spacing(j.glyph_scaling)),
        (SINGLE_WORD, V::Int(single_word)),
    ]
}

/// Hyphenation options `h` ([`held_hyphenation`]) at `scale` as the text document's keys 10 to 15.
fn hyphenation_entries(h: &HyphenationOptions, scale: f64) -> [(u32, V); 6] {
    [
        (10, V::Int(i64::from(h.words_longer_than))),
        (11, V::Int(i64::from(h.after_first))),
        (12, V::Int(i64::from(h.before_last))),
        (13, V::Int(i64::from(h.hyphen_limit))),
        (14, real(h.zone / scale)),
        (15, V::Bool(h.capitalized)),
    ]
}

/// Tab stops `tabs` ([`held_tabs`]) at `scale` as the text document's key 30, each its position,
/// alignment, leader and the character a decimal stop aligns on, the last two where they aren't none
/// and a period. An empty list is no stops of the paragraph's own.
fn tab_entry(tabs: &[TabStop], scale: f64) -> (u32, V) {
    let stop = |t: &TabStop| {
        let align = match t.align {
            TabAlign::Left => 0,
            TabAlign::Center => 1,
            TabAlign::Right => 2,
            TabAlign::Decimal => 3,
        };
        let mut d = vec![(0, real(t.position / scale)), (1, V::Int(align))];
        if !t.leader.is_empty() {
            d.push((2, V::Str(t.leader.clone())));
        }
        if t.align_on != '.' {
            d.push((3, V::Str(t.align_on.to_string())));
        }
        dict(d)
    };
    (30, dict(vec![(0, V::List(tabs.iter().map(stop).collect()))]))
}

/// The tab stops of a stored paragraph style as [`ParaSheets::run`] takes them: `None` where its sheet
/// gives them ([`ParaSheets::writes_tabs`]).
type RunTabs = Option<Vec<TabStop>>;

/// Returns the tab stops for each stored paragraph style, the number of stops the paragraphs
/// write, and whether the total including inherited stops exceeds [`crate::import::MAX_STORY_TABS`].
/// Returns `None` if the stops the paragraphs write exceed `room`.
fn story_tabs(t: &TextObject, sheets: &ParaSheets, scale: f64, room: usize) -> Option<(Vec<RunTabs>, usize, bool)> {
    let stored = stored_paras(t);
    // The paragraphs in the last style stored.
    let last = t.paragraph_count() - (stored.len() - 1);
    let (mut written, mut read) = (0usize, 0usize);
    let mut held = vec![];
    for (i, p) in stored.iter().enumerate() {
        let tabs = held_tabs(&p.tabs, scale);
        let paragraphs = if i + 1 == stored.len() { last } else { 1 };
        let stops = tabs.len().saturating_mul(paragraphs);
        read = read.saturating_add(stops);
        let writes = sheets.writes_tabs(p, &tabs, scale);
        if writes {
            written = written.saturating_add(stops);
        }
        if written > room {
            return None;
        }
        // A paragraph without stops still clears those of its sheet.
        held.push((writes || tabs.is_empty()).then_some(tabs));
    }
    Some((held, written, read > crate::import::MAX_STORY_TABS))
}

/// Paragraph attributes `p` as the text document holds them at `scale`, in the paragraph style
/// `style_name`: every other attribute at its default. `hangul`: they are for type with Hangul in it.
fn held_para(p: &ParaStyle, hangul: bool, style_name: Option<String>, scale: f64) -> ParaStyle {
    ParaStyle {
        justify: p.justify,
        left_indent: p.left_indent,
        right_indent: p.right_indent,
        first_line_indent: p.first_line_indent,
        space_before: p.space_before,
        space_after: p.space_after,
        hyphenate: p.hyphenate,
        hyphenation: held_hyphenation(&p.hyphenation, scale),
        justification: if justification_held(&p.justification) { p.justification.clone() } else { held_justification(&p.justification) },
        tabs: held_tabs(&p.tabs, scale),
        style_name,
        direction: p.direction.filter(|d| *d == ParaDirection::RightToLeft),
        // The Mojikumi set new type gets (Line-end Punctuation Half Width) isn't reported, though it
        // reads back as None: it changes no other script's lines. A custom set isn't held: its
        // paragraphs have the set it is based on.
        mojikumi: p.mojikumi,
        kinsoku: p.kinsoku,
        kinsoku_type: p.kinsoku_type,
        burasagari: p.burasagari,
        bunri_kinshi: p.bunri_kinshi,
        roman_hanging: p.roman_hanging,
        kurikaeshi_moji_shori: p.kurikaeshi_moji_shori,
        // Whether it breaks one line at a time is held, not the Standard or Balanced form.
        composer: if p.composer.is_single_line() { Composer::SingleLine } else { Composer::EveryLine },
        // The text document has no Korean Line Break Anywhere: it reads back off, which
        // changes only the lines of a paragraph with Hangul in it.
        korean_line_break_anywhere: p.korean_line_break_anywhere && !hangul,
        ..ParaStyle::default()
    }
}

/// Character attributes `s` as the sheet of a character style holds them, painted `fill` and `stroke`
/// and in the character style `style_name`: every other attribute at its default. A run holds all its
/// kerning besides ([`loses`]). `scripts` are the proportions the text settings hold.
fn held_char(s: &CharStyle, [fill, stroke]: [Paint; 2], style_name: Option<String>, scripts: Scripts) -> CharStyle {
    CharStyle {
        font_family: s.font_family.clone(),
        font_style: s.font_style.clone(),
        // The font record's version (`/5`) names the face; whether it comes back is `font_kept`'s.
        font_version: s.font_version.clone(),
        // A kept PostScript name is the font record's name, which the reader keeps again.
        font_postscript: s.font_postscript.clone(),
        style_name,
        size: s.size,
        leading: s.leading,
        tracking: s.tracking.round(),
        baseline_shift: s.baseline_shift,
        rotation: held_turn(s.rotation),
        // Manual kerning is left out, except 0, which key 11 holds as no automatic kerning, in
        // place of the optical kerning.
        kerning: s.kerning.filter(|k| *k == 0.0),
        optical_kerning: s.optical_kerning && s.kerning.is_none(),
        h_scale: s.h_scale,
        v_scale: s.v_scale,
        fill,
        overprint_fill: s.overprint_fill,
        stroke,
        stroke_width: s.stroke_width,
        stroke_cap: s.stroke_cap,
        stroke_join: s.stroke_join,
        stroke_miter_limit: miter_limit(s.stroke_miter_limit),
        overprint_stroke: s.overprint_stroke,
        all_caps: s.all_caps,
        // Small capitals and a position are read back at the text settings' proportions.
        small_caps: s.small_caps.filter(|v| *v == scripts.small_caps),
        position: match s.position {
            p @ CharPosition::Superscript(m) if m == scripts.superscript => p,
            p @ CharPosition::Subscript(m) if m == scripts.subscript => p,
            _ => CharPosition::Normal,
        },
        tate_chu_yoko: s.tate_chu_yoko,
        // Key 35 holds one of the two: a Tate-chu-yoko run is read back without the other.
        standard_vertical_roman: s.standard_vertical_roman && !s.tate_chu_yoko,
        language: s.language.clone().filter(|l| crate::import::dictionary_language_code(l).is_some()),
        aki_left: held_aki(s.aki_left),
        aki_right: held_aki(s.aki_right),
        underline: s.underline,
        strikethrough: s.strikethrough,
        features: crate::import::held_features(&s.features),
        ..CharStyle::default()
    }
}

/// `doc` with the type that is written as a story of its own, and that holds what a frame of a thread has from the
/// frames before it ([`vectorcraft_text::thread::holds_frame_state`]), as type that shows the same without them
/// ([`vectorcraft_text::thread::alone`]). This includes type in symbols and pattern tiles regardless of its
/// id, and type elsewhere that no thread lists, such as an opacity mask made from a frame. It returns
/// `None` when there is no such type.
pub(in crate::ai_editing) fn with_frames_apart(doc: &Document) -> Option<Document> {
    use vectorcraft_doc::{edit_branches_where, swatches::walk_with_masks};
    use vectorcraft_text::thread::{alone, holds_frame_state};

    let threaded: HashSet<NodeId> = doc.text_threads.iter().flatten().copied().collect();
    let frame = |n: &Node| matches!(&n.kind, NodeKind::Text(t) if holds_frame_state(t));
    let unlisted = |n: &Node| frame(n) && !threaded.contains(&n.id);
    let mut any = doc.any_node(unlisted);
    for art in doc.symbols.iter().map(|s| &s.art).chain(doc.patterns.iter().flat_map(|p| &p.art)) {
        walk_with_masks(art, &mut |n| any |= frame(n));
    }
    if !any {
        return None;
    }
    let mut apart = |n: &mut Node| {
        if let NodeKind::Text(t) = &mut n.kind
            && let Some(own) = alone(vectorcraft_text::FontDb::global(), t)
        {
            **t = own;
        }
    };
    let mut out = doc.clone();
    for art in out.symbols.iter_mut().map(|s| &mut s.art).chain(out.patterns.iter_mut().flat_map(|p| &mut p.art)) {
        edit_branches_where(art, &frame, &mut apart);
    }
    out.edit_nodes_where(unlisted, apart);
    Some(out)
}

/// `doc` with the stroke that the characters of a type object in one run have inside or outside their outlines
/// as a stroke of the object's own ([`with_own_stroke`]): an art style holds its side, and the text
/// document has no place for it. That is type on the layers, in their groups too, outside threads and
/// where [`own_strokes_in`] doesn't look. The ids of that type come with it. `None` when there is none.
/// The type in the art of symbols, of instances written as their art and in envelopes gets such a stroke
/// when that art is written ([`super::Writer::own_symbol_strokes`], [`super::Writer::placed_type`],
/// [`own_contents_strokes`]).
pub(in crate::ai_editing) fn with_own_strokes(doc: &Document) -> Option<(Document, HashSet<NodeId>)> {
    let threaded: HashSet<NodeId> = doc.text_threads.iter().flatten().copied().collect();
    let (layers, ids) = own_strokes_in(&doc.layers, &mut |n| if threaded.contains(&n.id) { None } else { with_own_stroke(n) })?;
    let mut out = doc.clone();
    out.layers = layers;
    Some((out, ids))
}

/// `content`, an envelope's contents, with the stroke beside the characters of type as a stroke of the
/// object's own, and the ids of that type ([`own_strokes_in`]). Type whose id another object of the
/// contents has is left as it is.
pub(super) fn own_contents_strokes(content: &[Arc<Node>]) -> Option<(Vec<Arc<Node>>, HashSet<NodeId>)> {
    if !content.iter().any(|c| super::styles::holds_type(c)) {
        return None;
    }
    let times = super::styles::id_counts_with_masks(content);
    own_strokes_in(content, &mut |n| if times.get(&n.id) == Some(&1) { with_own_stroke(n) } else { None })
}

/// `art` with what `own` gives for the type in it, and the ids of what it gives: type in groups and layers
/// too, outside graphs, Objects on Path groups (which take no type with an art style), groups whose effects
/// change their members' outlines, live objects and clipping paths. `None` when it gives nothing.
pub(super) fn own_strokes_in(art: &[Arc<Node>], own: &mut dyn FnMut(&Node) -> Option<Node>) -> Option<(Vec<Arc<Node>>, HashSet<NodeId>)> {
    fn walk(n: &Arc<Node>, own: &mut dyn FnMut(&Node) -> Option<Node>, ids: &mut Vec<NodeId>) -> Option<Arc<Node>> {
        if super::styles::is_type(n) {
            let made = own(n).map(Arc::new);
            ids.extend(made.as_ref().map(|made| made.id));
            return made;
        }
        let members = super::styles::members(n)?;
        if n.extras().graph.is_some() || n.extras().objects_on_path.is_some() {
            return None;
        }
        let (clip, before) = (n.clipping_path_index(), ids.len());
        let mut member = |(i, c): (usize, &Arc<Node>)| if clip == Some(i) { None } else { walk(c, own, ids) };
        let made: Vec<Option<Arc<Node>>> = members.iter().enumerate().map(&mut member).collect();
        if made.iter().all(Option::is_none) {
            return None;
        }
        if super::styles::bakes_members(n) {
            ids.truncate(before);
            return None;
        }
        let mut out = (**n).clone();
        for (c, made) in out.children_mut()?.iter_mut().zip(made) {
            if let Some(made) = made {
                *c = made;
            }
        }
        Some(Arc::new(out))
    }
    let mut ids = vec![];
    let made: Vec<Arc<Node>> = art.iter().map(|n| walk(n, own, &mut ids).unwrap_or_else(|| n.clone())).collect();
    (!ids.is_empty()).then(|| (made, ids.into_iter().collect()))
}

/// Do the characters of type `t` have a stroke inside or outside their outlines?
pub(super) fn strokes_beside(t: &TextObject) -> bool {
    t.runs.iter().any(|r| !r.text.is_empty() && r.style.has_stroke() && r.style.stroke_align != StrokeAlign::Center)
}

/// Type `n` with the stroke of its characters as a stroke of the object's own, right above its
/// characters and at the weight they draw it in the document. `None` for type with characters in
/// several runs, which paint one after the other, each over the strokes before it; for type without a
/// stroke of a solid color inside or outside its outlines, for a stroke that an art
/// style doesn't hold (one that overprints) or that is compared with the drawn look first (dashes aligned
/// to corners), and for type that the text document doesn't hold ([`holds_type`]), that has Dynamic Text
/// or inline graphics, defines the knockout shape by its opacity, is drawn unevenly scaled or in
/// perspective, has a visible Pathfinder or other stroke-reading effect on the object or one of
/// its fills or strokes, or has a scaled stroke outside the reader's ranges.
pub(super) fn with_own_stroke(n: &Node) -> Option<Node> {
    let NodeKind::Text(t) = &n.kind else { return None };
    let mut styles = t.runs.iter().filter(|r| !r.text.is_empty()).map(|r| &r.style);
    let one = styles.next().filter(|s| s.has_stroke() && s.stroke_align != StrokeAlign::Center)?;
    let mut stroke = one.stroke_layer();
    let corners = stroke.dash.as_ref().is_some_and(|d| d.align_corners && d.is_dashed());
    if styles.next().is_some() || !matches!(stroke.paint, Paint::Solid { .. }) || stroke.overprint || corners {
        return None;
    }
    let own_look = n.knockout_shape || n.projection().is_some() || super::styles::inline_type(n);
    if t.dynamic_text || own_look || !holds_type(t, true) {
        return None;
    }
    let ap = &n.appearance;
    let mut effects = ap.effects.iter().chain(ap.items.iter().flat_map(AppearanceItem::effects));
    if effects.any(|e| vectorcraft_effects::reads_strokes(e) || (e.visible && vectorcraft_effects::is_pathfinder(&e.id))) {
        return None;
    }
    scale_stroke(&mut stroke, even_scale(t.xf)?);
    let mut held = stroke.clone();
    held.keep_in_range();
    if held != stroke {
        return None;
    }
    let mut out = n.clone();
    let NodeKind::Text(t) = &mut out.kind else { return None };
    for r in &mut t.runs {
        r.style.set_stroke_layer(&StrokeLayer::new(Paint::None, 0.0));
        r.style.overprint_stroke = false;
    }
    let at = ap.contents_at();
    out.appearance.contents_index = ap.contents_index.map(|_| at);
    out.appearance.items.insert(at, AppearanceItem::Stroke(stroke));
    Some(out)
}

/// Type `n`, made by [`with_own_stroke`] (the document's scale may have changed since), with that
/// stroke on its characters again, as the text document holds it: for type whose art style can't be
/// written. `None` when it has no such stroke.
pub(super) fn with_character_stroke(n: &Node) -> Option<Node> {
    let mut out = n.clone();
    let NodeKind::Text(t) = &mut out.kind else { return None };
    let at = n.appearance.contents_at();
    let AppearanceItem::Stroke(stroke) = n.appearance.items.get(at)? else { return None };
    let mut stroke = stroke.clone();
    scale_stroke(&mut stroke, 1.0 / even_scale(t.xf)?);
    for r in &mut t.runs {
        r.style.set_stroke_layer(&stroke);
    }
    out.appearance.items.remove(at);
    Some(out)
}

/// `stroke` with its weight and dashes `scale` times as large.
fn scale_stroke(stroke: &mut StrokeLayer, scale: f64) {
    stroke.width *= scale;
    if let Some(d) = &mut stroke.dash {
        d.scale(scale);
    }
}

/// How many times as large `xf` draws lengths in every direction. `None` where it draws them
/// unevenly or flat.
fn even_scale(xf: Affine) -> Option<f64> {
    let [a, b, c, d, ..] = xf.as_coeffs();
    let (x, y) = (a.hypot(b), c.hypot(d));
    let even = (x - y).abs() <= 1e-9 * x.max(y) && (a * c + b * d).abs() <= 1e-9 * x * y;
    (even && x > 0.0 && x.is_finite()).then_some(x)
}

/// Character attributes `s` as type draws them: without a drawn stroke, its cap, join, miter limit,
/// dashes, alignment, opacity and overprint are at their defaults. Only a stroke without paint has its
/// weight reset. Without a fill, the fill's opacity is at its default.
fn drawn(mut s: CharStyle) -> CharStyle {
    if s.fill.is_none() {
        s.fill_opacity = 1.0;
    }
    if s.has_stroke() {
        return s;
    }
    let unstroked = CharStyle::default();
    CharStyle {
        stroke_width: if s.stroke.is_none() { unstroked.stroke_width } else { s.stroke_width },
        stroke_cap: unstroked.stroke_cap,
        stroke_join: unstroked.stroke_join,
        stroke_miter_limit: unstroked.stroke_miter_limit,
        stroke_dash: unstroked.stroke_dash,
        stroke_align: unstroked.stroke_align,
        stroke_opacity: unstroked.stroke_opacity,
        overprint_stroke: unstroked.overprint_stroke,
        ..s
    }
}

/// Has type `t` attributes the text document leaves out ([`TYPE_ATTRIBUTES`])? `fonts` holds the
/// fonts already resolved; `scripts` are the proportions the text settings hold;
/// `char_styles` and `para_styles` the styles written; `canvas_scale` is [`TextDoc::canvas_scale`].
fn loses(
    t: &TextObject,
    fonts: &mut ResolvedFonts,
    links: &HashMap<LinkKey, Option<String>>,
    scripts: Scripts,
    [char_styles, para_styles]: [&Sheets; 2],
    canvas_scale: f64,
) -> bool {
    let t = &*block_spaced(t);
    // Is paint `p` held with its swatch link, by an art style ([`TextDoc::link`])?
    let linked = |p: &Paint| link_key(p).is_some_and(|k| matches!(links.get(&k), Some(Some(_))));
    // A color is held without its swatch link, unless an art style holds the link.
    let unlinked = |p: &Paint| match p {
        Paint::Solid { color, .. } if !linked(p) => Paint::solid(*color),
        other => other.clone(),
    };
    let run_lost = |r: &TextRun| {
        // What draws nothing isn't lost.
        let s = drawn(r.style.clone());
        let style_name = s.style_name.clone().filter(|name| char_styles.holds(name));
        // A Lab color is written as RGB, unless an art style holds it with its link.
        let lab = |p: &Paint| matches!(p, Paint::Solid { color: Color::Lab { .. }, .. }) && !linked(p);
        let held = CharStyle {
            // Key 11 holds a kerning of 0 without optical kerning, key 8 of the story the others.
            kerning: s.kerning.filter(|k| *k == 0.0 || held_kerning(&s).is_some()),
            optical_kerning: s.optical_kerning,
            proportional_metrics: holds_proportional_metrics(&s, &r.text),
            // Not part of the look, so losing it isn't reported.
            new_type: s.new_type,
            ..held_char(&s, [unlinked(&s.fill), unlinked(&s.stroke)], style_name, scripts)
        };
        s != held || lab(&s.fill) || lab(&s.stroke) || !fonts.kept(&s)
    };
    let scale = story_scale(t);
    // What a paragraph loses by its text: aligned to the start of its direction (Auto) without a
    // direction of its own, it comes back aligned left, which differs when its first strong letter
    // is right-to-left. The text document has no Korean Line Break Anywhere: it reads back off,
    // which changes only the lines of a paragraph with Hangul in it.
    let text_lost = |(i, text): (usize, &str)| {
        let p = t.para_at(i);
        let hangul = |c| matches!(c, '\u{1100}'..='\u{11FF}' | '\u{3130}'..='\u{318F}' | '\u{A960}'..='\u{A97F}' | '\u{AC00}'..='\u{D7FF}' | '\u{FFA0}'..='\u{FFDC}');
        (p.justify == Justify::Auto && p.direction.is_none() && text.chars().find_map(strong_direction) == Some(true))
            || (p.korean_line_break_anywhere && text.chars().any(hangul))
    };
    // Does paragraph style `p`, whatever its text, differ from what the text document holds of it?
    let para_lost = |p: &ParaStyle| {
        let style_name = p.style_name.clone().filter(|name| para_styles.holds(name));
        // Korean Line Break Anywhere is lost only by a paragraph with Hangul in it (`text_lost`).
        *p != held_para(p, false, style_name, scale)
    };
    let area = AreaOptions::default();
    let text = t.plain_text();
    t.runs.iter().any(run_lost)
        || kerning_past_reader(&t.runs)
        || stored_paras(t).iter().any(para_lost)
        || text.split('\n').enumerate().any(text_lost)
        || t.optical_margin
        || t.system_layout
        || !t.fractional_widths
        || t.type_path_appearance().is_some()
        || (matches!(t.kind, TextKind::Area { .. })
            && (held_inset(&t.area, scale, canvas_scale).is_none()
                || t.area.flow != area.flow
                || t.area.fit != area.fit
                // The text document holds the Ascent first baseline by leaving it out, without a minimum.
                // One that is written as a fixed first baseline has the minimum in it.
                || (t.area.first_baseline == FirstBaseline::Ascent
                    && t.area.first_baseline_min != 0.0
                    && first_baseline_entry(t, scale).is_none())))
        || (matches!(t.kind, TextKind::OnPath { .. })
            && (spacing_number(t, story_scale(t), canvas_scale).is_none()
                || end_read_as_none(t)
                // The writer writes type that starts before its open path starting at the
                // path's start.
                || t.kind.starts_before_path()))
}

/// The OpenType settings `o` as the text document's keys 18 to 30, all of them.
fn open_type_entries(o: OpenType) -> Vec<(u32, V)> {
    let (figure_key, figures) = o.figures();
    o.switches().map(|(key, on)| (key, V::Bool(on))).chain([(figure_key, V::Int(figures))]).collect()
}

/// Key 35 of a run in style `st`, as the reader's `Texts::style` reads it: 3 for Tate-chu-yoko, 1
/// (Standard) for Standard Vertical Roman Alignment, else 2 (rotated).
fn baseline_direction(st: &CharStyle) -> i64 {
    if st.tate_chu_yoko {
        3
    } else if st.standard_vertical_roman {
        1
    } else {
        2
    }
}

/// A font of the font set, as its `CoolTypeFont` record names it.
#[derive(Clone, Debug, PartialEq)]
struct FontRecord {
    /// The PostScript name (`/0`).
    name: String,
    /// Whether its outlines are TrueType (`/2`).
    truetype: bool,
    /// For a variable font, where in its design space the type is set (`/4`): each `fvar` axis in
    /// the font's order, in the axis's own units. Empty for a static font, which has none: without
    /// it, an app that opens the file takes a variable font's default instance (#6388). A static
    /// face whose PostScript name an installed variable font's named instance also has is written
    /// as that instance, with its design vector, unless the run selects the static version (#6756).
    design: Vec<f32>,
    /// Its version string (`/5`, name ID 5): for a variable font (including the variable instance
    /// a static face is written as, #6756), and for a static font whose PostScript name alone gives
    /// the reader another installed copy (two copies of one font, see the reader's
    /// `document_font`); else empty.
    version: String,
}

impl FontRecord {
    /// The bytes it takes in the font set: its name and version in UTF-16 with their escapes
    /// ([`V::write`]), its design vector's numbers and the dictionary round them.
    fn bytes(&self) -> usize {
        let text = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).map(|b| if matches!(b, b'(' | b')' | b'\\') { 2 } else { 1 }).sum::<usize>();
        text(&self.name) + 64 + self.design.len() * 12 + text(&self.version)
    }
}

/// The font the font set names for style `st`: the PostScript name the style keeps
/// ([`CharStyle::font_postscript`]), when it keeps one and has no Variable Font settings; else an installed face's PostScript name, its version
/// for a variable font or when the name alone gives the reader another installed copy, and for a
/// variable font the setting of each of its axes (the named instance's, or the style's own Variable
/// Font setting, clamped to the axis as layout clamps it); else its family and style as
/// `family-style` (the family alone for Regular), the form the reader's `family_style` splits.
/// A static face whose PostScript name an installed variable font's named instance also has is
/// written as that instance, with its design vector and the variable font's version, unless the run
/// selects the static version, which keeps the static face's own record (#6756).
/// A family named by another of its names (a localized family name, a full name or a PostScript
/// name) is the installed face that name gives, as [`FontDb::canonical`] finds it. When another of
/// a family's names asks for a style the family has no face in, the record keeps the name and
/// style the style gives.
///
/// [`FontDb::canonical`]: vectorcraft_text::FontDb::canonical
fn font_name(st: &CharStyle) -> FontRecord {
    let record = |name: String| FontRecord { name, truetype: false, design: vec![], version: String::new() };
    // Type that keeps the name an opened file gave a font that isn't installed names that font,
    // unless it has Variable Font settings: those are written with the face it is drawn in.
    if let Some(name) = st.font_postscript.as_ref().filter(|_| st.font_axes.is_empty()) {
        return record(name.clone());
    }
    let db = vectorcraft_text::FontDb::global();
    let (family, style) = db.canonical(&st.font_family, &st.font_style);
    // The face of that family and style (the font database gives a fallback face for others).
    match db.face_version(&family, &style, st.font_version.as_deref()).filter(|f| f.family == family && f.style == style) {
        Some(face) => {
            // A static face whose PostScript name is also an installed variable font's named
            // instance's: an app that opens the file takes the name for that instance and, without
            // its design vector, sets the variable font's default instance (#6756). So the record
            // names the instance, at its own setting, unless the run selects that static version.
            // VectorCraft's own reader takes that record for the variable face, so `font_kept`
            // reports the change. Only a family whose traits are variable has its installed files
            // loaded for the search; before the font catalog scan has run, only loaded faces count.
            let instance =
                if st.font_version.as_deref() != Some(face.version.as_str()) && face.axes().is_empty() && db.family_traits(&face.family).variable {
                    let name = face.postscript_name();
                    db.versions(&face).into_iter().find(|f| !f.axes().is_empty() && f.postscript_name().eq_ignore_ascii_case(&name))
                } else {
                    None
                };
            let own_face = instance.is_none();
            let face = instance.unwrap_or(face);
            let axes = face.axes();
            let design: Vec<f32> = axes
                .iter()
                .map(|a| {
                    let own = face.axis_value(a.tag).unwrap_or(a.default);
                    let set = st.font_axes.get(String::from_utf8_lossy(&a.tag).as_ref()).copied().filter(|v| own_face && v.is_finite());
                    set.map_or(own, |v| (v as f32).clamp(a.min.min(a.max), a.max.max(a.min)))
                })
                .collect();
            let name = face.postscript_name();
            // The reader takes the face of a name alone as `postscript_face` finds it.
            let by_name = crate::import::postscript_face(&name, None, None).is_some_and(|f| f.id() == face.id());
            let version = if design.is_empty() && by_name { String::new() } else { face.version.clone() };
            FontRecord { name, truetype: face.is_truetype(), design, version }
        }
        None if st.font_style.is_empty() || st.font_style == "Regular" => record(st.font_family.clone()),
        None => record(format!("{}-{}", st.font_family, st.font_style.replace(' ', ""))),
    }
}

/// The text document's number for a stroke's cap (key 61), as PostScript numbers them: 0 butt, 1
/// round, 2 projecting.
fn cap_code(cap: LineCap) -> i64 {
    match cap {
        LineCap::Butt => 0,
        LineCap::Round => 1,
        LineCap::Square => 2,
    }
}

/// The text document's number for a stroke's join (key 62), as PostScript numbers them: 0 miter, 1
/// round, 2 bevel.
fn join_code(join: LineJoin) -> i64 {
    match join {
        LineJoin::Miter => 0,
        LineJoin::Round => 1,
        LineJoin::Bevel => 2,
    }
}

/// A stroke's miter limit (key 64) as the reader takes it back: at least 1 and at most 500, 10 when
/// it isn't a number at least 1.
fn miter_limit(v: f64) -> f64 {
    if v.is_finite() && v >= 1.0 { v.min(500.0) } else { 10.0 }
}

/// `v` as the 16.16 fixed-point number a design vector holds (`wght` 700 is 45875200).
fn fixed(v: f32) -> i64 {
    if v.is_finite() { (f64::from(v) * 65536.0).round() as i64 } else { 0 }
}

/// Does the font of style `st` come back as itself: are the family and style the reader makes of
/// the record it is written as (its name, and its version as the reader takes it, as its
/// `char_style` does) the style's own, and the face they and the version read back resolve to the
/// face of the style? A version that isn't installed draws in the face the font resolves to anyway.
/// A static face whose record names a variable instance (#6756) reads back as that variable face,
/// so it isn't kept. A family named by another of its names may come back under the family's own
/// name ([`FontDb::canonical`]), which counts as itself. A style that keeps a PostScript name
/// ([`CharStyle::font_postscript`]) comes back as itself only when the reader keeps that name too.
///
/// [`FontDb::canonical`]: vectorcraft_text::FontDb::canonical
fn font_kept(st: &CharStyle) -> bool {
    let record = font_name(st);
    let version = crate::import::record_version(&record.version);
    let (family, style, read, kept) = crate::import::document_font_kept(&record.name, version, None);
    let db = vectorcraft_text::FontDb::global();
    let face = |family: &str, style: &str, version: Option<&str>| db.face_version(family, style, version).map(|f| f.id());
    let named = |f: &str, s: &str| family == f && style == s;
    let (own_family, own_style) = db.canonical(&st.font_family, &st.font_style);
    (named(&st.font_family, &st.font_style) || named(&own_family, &own_style))
        && face(&family, &style, read.as_deref()) == face(&st.font_family, &st.font_style, st.font_version.as_deref())
        && (st.font_postscript.is_none() || kept == st.font_postscript)
}

/// The font fields of a style, as [`ResolvedFonts`] keeps what they resolve to: the family, style
/// version and kept PostScript name, and each Variable Font setting as the bits of its value, so two settings that
/// differ are two keys even where they are written as one number.
#[derive(PartialEq, Eq, Hash)]
struct FontKey {
    family: String,
    style: String,
    version: Option<String>,
    postscript: Option<String>,
    axes: Vec<(String, u64)>,
}

impl FontKey {
    fn of(st: &CharStyle) -> Self {
        FontKey {
            family: st.font_family.clone(),
            style: st.font_style.clone(),
            version: st.font_version.clone(),
            postscript: st.font_postscript.clone(),
            axes: st.font_axes.iter().map(|(tag, v)| (tag.clone(), v.to_bits())).collect(),
        }
    }
}

/// What one style's font fields resolved to, each with the font database's generation
/// ([`vectorcraft_text::FontDb::generation`]) when it was resolved.
#[derive(Default)]
struct Resolved {
    /// Its font record ([`font_name`]).
    record: Option<(u64, FontRecord)>,
    /// Whether its font comes back as itself ([`font_kept`]).
    kept: Option<(u64, bool)>,
}

/// The fonts of the styles written so far, each resolved once for the whole save. A value is used
/// again only while the font database's generation is the one it was resolved in: fonts added or
/// loaded since then resolve it again.
#[derive(Default)]
struct ResolvedFonts(HashMap<FontKey, Resolved>);

#[cfg(test)]
thread_local! {
    /// While set on this thread, [`ResolvedFonts`] keeps nothing: every run's font is resolved again.
    pub(in crate::ai_editing) static RESOLVE_EACH_RUN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How many times [`ResolvedFonts`] has resolved a font record or checked a font on this thread.
    pub(in crate::ai_editing) static FONT_RESOLVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many lists of tab stops [`held_tabs`] has gone through on this thread.
    static TAB_LISTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl ResolvedFonts {
    /// The value `slot` holds for the font of style `st` when it was resolved in the font
    /// database's current generation, else `resolve(st)`, kept for later runs.
    fn get<T>(&mut self, st: &CharStyle, slot: fn(&mut Resolved) -> &mut Option<(u64, T)>, resolve: fn(&CharStyle) -> T) -> &T {
        let now = vectorcraft_text::FontDb::global().generation();
        let held = slot(self.0.entry(FontKey::of(st)).or_default());
        #[cfg(test)]
        if RESOLVE_EACH_RUN.get() {
            *held = None;
        }
        if held.as_ref().is_some_and(|(generation, _)| *generation != now) {
            *held = None;
        }
        let (_, value) = held.get_or_insert_with(|| {
            #[cfg(test)]
            FONT_RESOLVES.set(FONT_RESOLVES.get() + 1);
            (now, resolve(st))
        });
        value
    }

    /// The font record of style `st` ([`font_name`]).
    fn record(&mut self, st: &CharStyle) -> &FontRecord {
        self.get(st, |r| &mut r.record, font_name)
    }

    /// Whether the font of style `st` comes back as itself ([`font_kept`]).
    fn kept(&mut self, st: &CharStyle) -> bool {
        *self.get(st, |r| &mut r.kept, font_kept)
    }
}

/// Whether `c` is a strong right-to-left letter (`Some(true)`: Hebrew, Arabic, Syriac, Thaana, NKo
/// and their presentation forms) or a strong left-to-right one (`Some(false)`: any other letter).
fn strong_direction(c: char) -> Option<bool> {
    let rtl = matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}');
    if rtl {
        Some(true)
    } else if c.is_alphabetic() {
        Some(false)
    } else {
        None
    }
}

/// The cubic segments of `path`, eight numbers each (start, two handles, end) in document
/// coordinates; `None` unless it has one subpath with points and no other (a frame of the text
/// document is one path), of no more segments than the reader reads.
fn segments(path: &PathData) -> Option<Vec<[f64; 8]>> {
    let mut drawn = path.subpaths.iter().filter(|sp| !sp.anchors.is_empty());
    let sp = drawn.next().filter(|sp| sp.anchors.len() > 1 && sp.segment_count() <= crate::import::MAX_SEGMENTS)?;
    if drawn.next().is_some() {
        return None;
    }
    let bp = PathData::new(vec![sp.clone()]).to_bezpath();
    let out: Vec<[f64; 8]> = bp
        .segments()
        .map(|s| {
            let c = match s {
                PathSeg::Line(l) => kurbo::CubicBez::new(l.p0, l.p0, l.p1, l.p1),
                PathSeg::Quad(q) => q.raise(),
                PathSeg::Cubic(c) => c,
            };
            [c.p0.x, c.p0.y, c.p1.x, c.p1.y, c.p2.x, c.p2.y, c.p3.x, c.p3.y]
        })
        .collect();
    (!out.is_empty() && out.len() <= crate::import::MAX_SEGMENTS && out.iter().flatten().all(|v| v.is_finite())).then_some(out)
}

/// Do `segments` end where they start?
fn closed(segments: &[[f64; 8]]) -> bool {
    matches!((segments.first(), segments.last()), (Some(f), Some(l)) if (f[0] - l[6]).abs() < 1e-3 && (f[1] - l[7]).abs() < 1e-3)
}

/// Where the fraction `f` of the length of `segments` lies, as the reader's `length_fraction`
/// reads it back: a segment's index plus the place in that segment.
fn place_on(segments: &[[f64; 8]], f: f64) -> f64 {
    const ACCURACY: f64 = 1e-4;
    let cubic = |s: &[f64; 8]| kurbo::CubicBez::new((s[0], s[1]), (s[2], s[3]), (s[4], s[5]), (s[6], s[7]));
    let lengths: Vec<f64> = segments.iter().map(|s| cubic(s).arclen(ACCURACY)).collect();
    let total: f64 = lengths.iter().sum();
    if !(total.is_finite() && total > 0.0) {
        return 0.0;
    }
    let mut left = f.clamp(0.0, 1.0) * total;
    for (i, (s, len)) in segments.iter().zip(&lengths).enumerate() {
        if left <= *len || i + 1 == segments.len() {
            let t = if *len > 0.0 { cubic(s).inv_arclen(left.min(*len), ACCURACY) } else { 0.0 };
            return i as f64 + t.clamp(0.0, 1.0);
        }
        left -= len;
    }
    segments.len() as f64
}

/// Where the text document ended at some point ([`TextDoc::written`]).
#[derive(Clone, Copy)]
pub(in crate::ai_editing) struct TextMark {
    at: (usize, usize, usize, usize, usize, usize),
    values: usize,
    lost: bool,
    lost_unpainted_weight: bool,
    /// How many threads had a story ([`TextDoc::plans`]).
    planned: usize,
    /// How many threads were looked at ([`TextDoc::looked`]).
    looked: usize,
    options: (usize, usize),
    options_dropped: bool,
    kept_tabs: usize,
    paint_bytes: usize,
}

/// The text document being written.
#[derive(Default)]
pub(in crate::ai_editing) struct TextDoc {
    /// The fonts the runs name, each once: two settings of one variable font are two fonts.
    fonts: Vec<FontRecord>,
    frames: Vec<V>,
    /// The line shifts of the frames of area type that have one, by their index.
    line_shifts: BTreeMap<usize, LineShift>,
    /// The First Baselines of the frames of area type that the document has no option for, with their
    /// minimums ([`font_baseline`]), by their index.
    font_baselines: BTreeMap<usize, (FirstBaseline, f64)>,
    stories: Vec<V>,
    /// The story and frame each text object of a thread is written as.
    threaded: HashMap<NodeId, (usize, usize)>,
    /// The frames of those threads, in the order their stories were written.
    plans: Vec<Vec<NodeId>>,
    /// Whether each thread looked at (by its first frame) is written as one story
    /// ([`super::Writer::plan_thread`]), one answer for all its frames: without one, every frame is
    /// written as its outlines.
    threads_held: HashMap<NodeId, bool>,
    /// The first frames of those threads, in the order looked at.
    looked: Vec<NodeId>,
    /// How many times the story of each thread (by its first frame) was taken out again, as the frame
    /// it was written for was left out ([`Self::thread_back`]).
    threads_cut: HashMap<NodeId, u32>,
    /// The bytes that the paints of the type looked at take of those the reader reads
    /// ([`crate::import::type_paint_limit`]), each run's counted: type taken out again gives its own
    /// back ([`Self::take_back`]).
    pub(super) paint_bytes: usize,
    /// Since the last [`Self::take_lost`], the writer omitted frame attributes ([`loses`]), story
    /// tab stops ([`MAX_DOC_TABS`]), or story options ([`without_options`]), or wrote a story with
    /// more tab stops than the reader keeps ([`crate::import::MAX_STORY_TABS`]).
    lost: bool,
    /// A written story has type without a stroke whose weight exceeds the text format's limit.
    lost_unpainted_weight: bool,
    /// The tab stops of the stories written.
    tab_stops: usize,
    /// The bytes of the stories written, each counted once for each text object that names it.
    text_bytes: usize,
    /// The bytes of the frames and stories as written in the text document, and the values the
    /// reader counts in them.
    doc_bytes: usize,
    doc_values: usize,
    /// The bytes of the fonts that the styles added to the font set ([`Self::style_room`]).
    style_fonts: usize,
    /// The bytes and values of those that are attributes the stories can do without
    /// ([`story_options`]).
    options: (usize, usize),
    /// Whether the stories lose those attributes to make room for another ([`Self::fits`]): they are
    /// left out when the section is written ([`Self::written_story`]), and the bytes, values and tab
    /// stops counted are those without them. The stories after it are made without them.
    options_dropped: bool,
    /// The stories that keep those attributes whatever room another needs ([`Self::keep_options`]):
    /// [`Self::options`] doesn't count theirs. `kept_tabs`: their tab stops.
    kept: HashSet<usize>,
    kept_tabs: usize,
    /// The stories of area type with Dynamic Text (Block) on.
    block: HashSet<usize>,
    /// The fonts of the styles written so far, as they resolve.
    resolved: ResolvedFonts,
    /// The swatch links of type's colors, by swatch and tint, and type's patterns and gradients, by
    /// name or stops and placement in the document, looked at so far: the art style that holds each
    /// (a style of one paint, the color with its swatch, the pattern or the gradient, which key 5 of
    /// a run's paint names), `None` for a color whose link and a gradient the editing data can't hold
    /// ([`super::Writer::link_type_paints`]). Each symbol's art has its own while it is written, its
    /// patterns' placements in the symbol's space ([`super::Writer::define_symbol`]).
    pub(super) links: HashMap<LinkKey, Option<String>>,
    /// The document's color mode, whose color model type's colors are written in
    /// ([`ai_ops::in_mode`]).
    color_mode: ColorMode,
    /// The Superscript, Subscript and Small Caps proportions the text settings hold (keys 3 to 7),
    /// which type is read back at.
    scripts: Scripts,
    /// The paragraph styles type is written in ([`Self::set_para_styles`]).
    para_sheets: ParaSheets,
    /// The character styles type is written in ([`Self::set_char_styles`]).
    char_sheets: CharSheets,
    /// Points of the document to a point of the space type is written in: 10 on a large canvas, else
    /// 1, as in a symbol's art ([`super::Writer::define_symbol`]).
    pub(super) canvas_scale: f64,
}

/// Document Setup's Superscript, Subscript and Small Caps proportions, in percent of the font size.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Scripts {
    superscript: ScriptMetrics,
    subscript: ScriptMetrics,
    small_caps: f64,
}

impl Scripts {
    fn of(setup: &DocSetup) -> Self {
        Scripts { superscript: setup.superscript, subscript: setup.subscript, small_caps: setup.small_caps_size }
    }
}

impl Default for Scripts {
    fn default() -> Self {
        Self::of(&DocSetup::default())
    }
}

impl TextDoc {
    /// The text document of `doc`, on a canvas of its own size.
    pub(in crate::ai_editing) fn for_document(doc: &Document) -> Self {
        TextDoc { color_mode: doc.color_mode, scripts: Scripts::of(&doc.setup), canvas_scale: 1.0, ..TextDoc::default() }
    }

    /// Write type in the paragraph styles of `doc`, on a canvas where a point is `canvas_scale`
    /// points of the document. Their lengths are put in the units of the canvas ([`StyleScales`]),
    /// which the reader scales with the art's. Called before any type is written.
    pub(in crate::ai_editing) fn set_para_styles(&mut self, doc: &Document, canvas_scale: f64) {
        self.canvas_scale = canvas_scale;
        let scales = StyleScales::of(doc, canvas_scale, false);
        let fonts = self.fonts.len();
        self.para_sheets = ParaSheets::of(&doc.para_styles, |name| scales.scale(name), |sheet| self.style_room(sheet, fonts));
    }

    /// Whether the text document has room for the sheet `sheet` of a style and the fonts from
    /// `fonts` on, which the style added: the styles take no more than half of what the reader reads
    /// ([`within_document`]), and type has the rest. The sheet is counted into the size of the text
    /// document, or its fonts are taken out again.
    fn style_room(&mut self, sheet: &V, fonts: usize) -> bool {
        let mut out = vec![];
        sheet.write(&mut out);
        let (bytes, values) = (self.doc_bytes + out.len() + 1, self.doc_values + sheet.count());
        let font_bytes = self.style_fonts + self.fonts.iter().skip(fonts).map(FontRecord::bytes).sum::<usize>();
        if !within_document(bytes.saturating_add(font_bytes).saturating_mul(2), values.saturating_mul(2)) {
            self.fonts.truncate(fonts);
            return false;
        }
        (self.doc_bytes, self.doc_values, self.style_fonts) = (bytes, values, font_bytes);
        true
    }

    /// Whether the document's paragraph styles have something the text document leaves out
    /// ([`PARAGRAPH_STYLES`]).
    pub(in crate::ai_editing) fn loses_para_styles(&self) -> bool {
        self.para_sheets.0.lost
    }

    /// Has the text document nothing to hold: no type, and no character or paragraph styles of the
    /// document's own?
    pub(in crate::ai_editing) fn is_empty(&self) -> bool {
        self.stories.is_empty() && !self.para_sheets.any() && !self.char_sheets.any()
    }

    /// Checks whether a stroke a dynamic symbol instance gives type `t` keeps its width after export
    /// and import. The definition places the type with `xf`. On the canvas the change uses the run's
    /// weight, or 1 pt if it has none. On import it uses 1 pt in the space of [`read_space`] wherever
    /// the run has no weight or loses its weight, including where it turns off an inherited stroke.
    pub(super) fn keeps_given_stroke(&self, t: &TextObject, xf: Affine) -> bool {
        let [a, b, c, d, ..] = read_space(t, xf).as_coeffs();
        let (x, y) = (a.hypot(b), c.hypot(d));
        // Whether run `r` keeps the width whatever its styles set.
        let kept = |r: &TextRun| {
            let s = &r.style;
            let width = if s.stroke_width == 0.0 { 1.0 } else { s.stroke_width };
            let keeps_default = (width * x - 1.0).abs() < 1e-9 && (width * y - 1.0).abs() < 1e-9;
            r.text.is_empty() || keeps_default || (s.stroke_width != 0.0 && !s.stroke.is_none())
        };
        if t.runs.iter().all(kept) {
            return true;
        }
        let mut placed = t.clone();
        placed.transform(xf);
        let (scale, held) = (story_scale(&placed), !placed_paints(t) && holds_type(&placed, false));
        // The paragraphs are looked for only where their styles can turn a stroke on.
        let by_paragraph = self.char_sheets.under_paragraphs();
        let mut para = 0;
        let last = t.runs.iter().rposition(|r| !r.text.is_empty());
        t.runs.iter().enumerate().all(|(at, r)| {
            if kept(r) {
                if by_paragraph {
                    para += r.text.matches(['\r', '\n']).count();
                }
                return true;
            }
            if !held || !(MIN_WEIGHT..MAX_WEIGHT).contains(&(r.style.stroke_width / scale)) {
                return false;
            }
            let place = self.char_sheets.sheets.place(r.style.style_name.as_deref());
            if !by_paragraph {
                return !self.char_sheets.inherits_stroke(place, 0);
            }
            // The story writes a final paragraph terminator in the last nonempty run.
            let tail = (last == Some(at) && r.text.ends_with(['\r', '\n'])).then_some("\r");
            r.text.split_inclusive(['\r', '\n']).chain(tail).all(|line| {
                let sheet = self.para_sheets.place(t.para_at(para));
                para += usize::from(line.ends_with(['\r', '\n']));
                !self.char_sheets.inherits_stroke(place, sheet)
            })
        })
    }

    /// Has type `t`, a story of its own, attributes the text document leaves out ([`loses`]), or
    /// manual kerning and no character for key 8 of its text to hold it on?
    pub(in crate::ai_editing) fn loses(&mut self, t: &TextObject) -> bool {
        let kerned = |r: &TextRun| held_kerning(&r.style).is_some();
        (!has_characters(t) && t.runs.first().is_some_and(kerned)) || self.loses_in_story(t)
    }

    /// Has type `t`, one of the frames of a story, attributes the text document leaves out
    /// ([`loses`])?
    pub(in crate::ai_editing) fn loses_in_story(&mut self, t: &TextObject) -> bool {
        let styles = [&self.char_sheets.sheets, &self.para_sheets.0];
        loses(t, &mut self.resolved, &self.links, self.scripts, styles, self.canvas_scale)
    }

    /// Type `t` as the reader places and spaces it on its path: the path with its points as written
    /// on the canvas, to four decimals, `canvas` taking the document there, its brackets at the
    /// places written ([`place_held`]), and spaced by the whole number the text document holds for
    /// its spacing ([`spacing_number`]). Area type has its frame's points as written. Point type, and
    /// brackets or spacing that aren't held, are as they are.
    pub(in crate::ai_editing) fn spaced_as_read(&self, t: &TextObject, canvas: Affine) -> TextObject {
        let mut read = t.clone();
        let placed = shape(t).as_ref().and_then(segments);
        if let (Some(_), TextKind::Area { frame: path } | TextKind::OnPath { path, .. }) = (&placed, &mut read.kind) {
            points_as_written(path, canvas * t.xf);
        }
        let segs = shape(&read).as_ref().and_then(segments);
        if let TextKind::OnPath { start, end, .. } = &mut read.kind {
            if let (Some(placed), Some(segs)) = (placed, segs) {
                // Round a closed path a place past the last segment is one on the first turn.
                let turn = |v: f64| if closed(&segs) { v.rem_euclid(segs.len() as f64) } else { v };
                let at = |v| crate::import::length_fraction(&segs, turn(place_held(v)), (0.0, 0.0), Affine::IDENTITY);
                let [from, to] = brackets(&t.kind, &placed).map(at);
                *start = from;
                *end = end.map(|_| to);
            }
            let scale = story_scale(t);
            if let Some((number, _)) = spacing_held(t, scale, self.canvas_scale) {
                read.path_spacing = number as f64 * share_read(&read, number) * scale;
            }
        }
        read
    }

    /// The character and the paragraph styles written.
    fn styles(&self) -> [&Sheets; 2] {
        [&self.char_sheets.sheets, &self.para_sheets.0]
    }

    /// The paints of type whose art styles are still to be looked at: the fills and strokes of
    /// `texts`' runs that are linked to a swatch or are patterns or gradients ([`run_paints`]) and
    /// not in [`Self::links`] yet, each once.
    pub(in crate::ai_editing) fn unlooked_links<'t>(&self, texts: &[&'t TextObject]) -> Vec<Cow<'t, Paint>> {
        let mut seen = HashSet::new();
        run_paints(texts).filter(|p| link_key(p).is_some_and(|k| !self.links.contains_key(&k) && seen.insert(k))).collect()
    }

    /// Has every pattern and gradient of `texts`' characters an art style that holds it
    /// ([`Self::links`])?
    pub(in crate::ai_editing) fn places_held(&self, texts: &[&TextObject]) -> bool {
        run_paints(texts).all(|p| !needs_place(&p) || self.link(&p).is_some())
    }

    /// Record the art style `style` that holds the swatch link of colors linked as `p` is, or the
    /// pattern or gradient `p` as placed, or `None` when none does ([`Self::links`]). A pattern
    /// without a style is looked at again for the next type: whether it can be defined depends on how
    /// deep the type is and on the room left for its tile's objects.
    pub(in crate::ai_editing) fn set_link(&mut self, p: &Paint, style: Option<String>) {
        if let Some(k) = link_key(p).filter(|k| style.is_some() || !matches!(k, LinkKey::Pattern(..))) {
            self.links.insert(k, style);
        }
    }

    /// Whether `thread` (its frames in order) is written as one story, when
    /// [`Self::set_thread_held`] recorded it.
    pub(in crate::ai_editing) fn thread_held(&self, thread: &[NodeId]) -> Option<bool> {
        self.threads_held.get(thread.first()?).copied()
    }

    /// Record whether `thread` is written as one story: all its frames are written as type or all as
    /// outlines.
    pub(in crate::ai_editing) fn set_thread_held(&mut self, thread: &[NodeId], held: bool) {
        if let Some(first) = thread.first()
            && self.threads_held.insert(*first, held).is_none()
        {
            self.looked.push(*first);
        }
    }

    /// The art written since `m` is taken out again: the threads in it are looked at again when one of
    /// their frames is next written, as there may be room for their patterns then
    /// ([`Self::set_link`]).
    pub(in crate::ai_editing) fn look_again(&mut self, m: TextMark) {
        for first in self.looked.drain(m.looked.min(self.looked.len())..) {
            self.threads_held.remove(&first);
        }
    }

    /// Take the story of `thread`, written since `m` for a frame that was left out, out again
    /// ([`Self::take_back`]): `thread`, first looked at since `m`, is looked at again for its next
    /// frame.
    pub(in crate::ai_editing) fn thread_back(&mut self, thread: &[NodeId], m: TextMark) {
        if let Some(first) = thread.first() {
            *self.threads_cut.entry(*first).or_default() += 1;
        }
        self.look_again(m);
        self.take_back(m);
    }

    /// How many times the story of `thread` was taken out again ([`Self::thread_back`]).
    pub(in crate::ai_editing) fn times_cut(&self, thread: &[NodeId]) -> u32 {
        thread.first().and_then(|first| self.threads_cut.get(first)).copied().unwrap_or_default()
    }

    /// The art styles the stories and style sheets written name for their paints (key 5 of a paint).
    pub(in crate::ai_editing) fn named_styles(&self) -> HashSet<&str> {
        fn walk<'v>(v: &'v V, out: &mut HashSet<&'v str>) {
            match v {
                V::Dict(d) => {
                    if d.iter().any(|(k, v)| *k == 99 && matches!(v, V::Name("CAITextPaint"))) {
                        out.extend(d.iter().filter_map(|(k, v)| match (k, v) {
                            (5, V::Str(s)) => Some(s.as_str()),
                            _ => None,
                        }));
                    }
                    d.iter().for_each(|(_, v)| walk(v, out));
                }
                V::List(l) => l.iter().for_each(|v| walk(v, out)),
                _ => {}
            }
        }
        let mut out = HashSet::new();
        let sheets = self.styles().into_iter().flat_map(Sheets::values);
        self.stories.iter().chain(sheets).for_each(|v| walk(v, &mut out));
        out
    }

    /// The art style that holds the swatch link of `p`, or the pattern or gradient `p` as placed in
    /// the document, if one does.
    fn link(&self, p: &Paint) -> Option<&str> {
        self.links.get(&link_key(p)?)?.as_deref()
    }

    /// The index of the font of `st` in the font set.
    fn font(&mut self, st: &CharStyle) -> i64 {
        let font = self.resolved.record(st);
        // Two installed versions of one font are two fonts, so each keeps its own `/5`.
        let same = |f: &FontRecord| {
            f.name == font.name && f.version == font.version && f.design.iter().map(|v| fixed(*v)).eq(font.design.iter().map(|v| fixed(*v)))
        };
        let i = match self.fonts.iter().position(same) {
            Some(i) => i,
            None => {
                self.fonts.push(font.clone());
                self.fonts.len() - 1
            }
        };
        i as i64
    }

    /// The character attributes of a run in style `st` (its patterns placed in the
    /// document, [`placed_run`]), at `scale` (document points to a unit of the text document), as the
    /// reader's `Texts::style` reads them. `east_asian` says whether the run contains East Asian text.
    fn char_features(&mut self, st: &CharStyle, east_asian: bool, scale: f64) -> V {
        let font = self.font(st);
        let num = |v: f64, d: f64| if v.is_finite() { v } else { d };
        // Sizes to eight decimals: the reader reads a size of 0 as none.
        let mut d = vec![(0, V::Int(font)), (1, V::Small(num(st.size, 12.0) / scale))];
        match st.leading {
            Some(l) if l.is_finite() && l > 0.0 => d.extend([(4, V::Bool(false)), (5, V::Small(l / scale))]),
            _ => d.push((4, V::Bool(true))),
        }
        d.extend([
            (6, V::Small(num(st.h_scale, 100.0) / 100.0)),
            (7, V::Small(num(st.v_scale, 100.0) / 100.0)),
            // Tracking is a whole number of thousandths of an em.
            (8, V::Int(num(st.tracking, 0.0).round() as i64)),
            (9, real(num(st.baseline_shift, 0.0) / scale)),
        ]);
        // Character Rotation in degrees, counter-clockwise, as the reader reads key 10. No key is
        // upright, except where the run's style sets one ([`char_sheets::unset`]).
        let turn = held_turn(st.rotation);
        if turn != 0.0 {
            d.push((10, real(turn)));
        }
        // The automatic kerning, as the reader reads key 11: 0 none, 2 optical, 3 the font's own with
        // East Asian characters on their full widths. No key is the font's own with those characters
        // on their proportional widths, except where the run's style sets one
        // ([`char_sheets::unset`]). Manual kerning is in key 8 of the story's text ([`kern_runs`]).
        match st.kerning {
            _ if st.optical_kerning => d.push((11, V::Int(2))),
            Some(0.0) => d.push((11, V::Int(0))),
            _ if !st.proportional_metrics && east_asian => d.push((11, V::Int(3))),
            _ => {}
        }
        let caps = if st.all_caps {
            2
        } else if st.small_caps.is_some() {
            1
        } else {
            0
        };
        d.push((12, V::Int(caps)));
        // The position at the document's proportions, which the text settings' keys 3 to 6 hold.
        let position = match st.position {
            CharPosition::Normal => 0,
            CharPosition::Superscript(_) => 1,
            CharPosition::Subscript(_) => 2,
        };
        d.push((13, V::Int(position)));
        // Strikethrough and Underline, and the OpenType settings that aren't at their defaults. No
        // key is off or the default, except where the run's style sets one ([`char_sheets::unset`]).
        for (key, on) in [(15, st.strikethrough), (16, st.underline)] {
            if on {
                d.push((key, V::Int(1)));
            }
        }
        let default = open_type_entries(OpenType::default());
        let own = open_type_entries(OpenType::of_tags(&st.features));
        d.extend(own.into_iter().zip(&default).filter(|((_, own), (_, default))| !same(own, default)).map(|(own, _)| own));
        d.push((35, V::Int(baseline_direction(st))));
        // The dictionary language, as the reader's `dictionary_language` numbers them. No key is
        // type without a language of its own, except where the run's style sets one
        // ([`char_sheets::unset`]).
        if let Some(code) = st.language.as_deref().and_then(crate::import::dictionary_language_code) {
            d.push((38, V::Int(i64::from(code))));
        }
        // Insert Aki Left and Right in 1/1000 em, as the reader reads keys 49 and 50. No key is no
        // space added, except where the run's style sets one ([`char_sheets::unset`]).
        for (key, v) in [(49, st.aki_left), (50, st.aki_right)] {
            let v = held_aki(v);
            if v > 0.0 {
                d.push((key, real(v)));
            }
        }
        let fill = held_color(&st.fill).flatten();
        // A stroke of no width keeps its paint.
        let stroke = held_color(&st.stroke).flatten();
        // A color linked to a swatch, a pattern and a gradient name the art style that holds them,
        // the fill's for a stroke too (the reader's `Texts::with_paints`).
        if let Some(c) = &fill {
            d.push((53, paint(&ai_ops::in_mode(*c, self.color_mode), self.link(&st.fill))));
        }
        if let Some(c) = &stroke {
            d.push((54, paint(&ai_ops::in_mode(*c, self.color_mode), self.link(&st.stroke))));
        }
        d.extend([(56, V::Bool(fill.is_some())), (57, V::Bool(stroke.is_some()))]);
        // Overprint Fill, as the reader reads key 59. No key is off, except where the run's style sets
        // one ([`char_sheets::unset`]).
        if st.overprint_fill {
            d.push((59, V::Bool(true)));
        }
        // Overprint Stroke, as the reader reads key 60. No key is off, except where the run's style
        // sets one ([`char_sheets::unset`]). Type without a stroke writes those that differ from what
        // it has without them ([`char_sheets::CharSheets::run`]).
        if st.overprint_stroke {
            d.push((60, V::Bool(true)));
        }
        d.extend([
            (61, V::Int(cap_code(st.stroke_cap))),
            (62, V::Int(join_code(st.stroke_join))),
            (63, V::Small(st.stroke_width / scale)),
            (64, real(miter_limit(st.stroke_miter_limit))),
        ]);
        dict(d)
    }

    /// The paragraph attributes of `p` at `scale`, with the tab stops `tabs` ([`held_tabs`]), as the
    /// reader's `Texts::para` reads them.
    fn para_features(p: &ParaStyle, tabs: &[TabStop], scale: f64) -> V {
        let rtl = p.direction == Some(ParaDirection::RightToLeft);
        // A right-to-left paragraph's left and right alignments are each other's.
        let justify = match p.justify {
            // Auto: the start of the paragraph's direction.
            Justify::Auto => 0,
            Justify::Left if rtl => 1,
            Justify::Right if rtl => 0,
            Justify::Left => 0,
            Justify::Right => 1,
            Justify::Center => 2,
            Justify::JustifyLeft if rtl => 4,
            Justify::JustifyRight if rtl => 3,
            Justify::JustifyLeft => 3,
            Justify::JustifyRight => 4,
            Justify::JustifyCenter => 5,
            Justify::JustifyAll => 6,
        };
        let len = |v: f64| real(if v.is_finite() { v / scale } else { 0.0 });
        let mut d = vec![
            (0, V::Int(justify)),
            (1, len(p.first_line_indent)),
            (2, len(p.left_indent)),
            (3, len(p.right_indent)),
            (4, len(p.space_before)),
            (5, len(p.space_after)),
        ];
        // The justification options as shares (1.0 is 100%): Auto Leading, then Word Spacing, Letter
        // Spacing and Glyph Scaling, each `[min, desired, max]`, and Single Word Justification. No keys
        // are the defaults, except where the paragraph's style sets others ([`para_sheets::unset`]),
        // and so are no hyphenation options and no tab stops.
        let j = held_justification(&p.justification);
        if j != JustificationOptions::default() {
            d.extend(justification_entries(&j, rtl));
        }
        // The hyphenation options, for a paragraph with any of its own.
        let h = held_hyphenation(&p.hyphenation, scale);
        if h != HyphenationOptions::default() {
            d.extend(hyphenation_entries(&h, scale));
        }
        d.extend([
            (9, V::Bool(p.hyphenate)),
            (21, V::Bool(p.roman_hanging)),
            (23, V::Bool(p.bunri_kinshi)),
            (26, V::Bool(p.kurikaeshi_moji_shori)),
            // The Every-line Composer, and the Balanced ones with it.
            (29, V::Bool(!p.composer.is_single_line())),
            (
                24,
                V::Int(match p.burasagari {
                    Burasagari::None => 0,
                    Burasagari::Standard => 1,
                    Burasagari::Forced => 2,
                }),
            ),
            (
                25,
                V::Int(match p.kinsoku_type {
                    KinsokuShoriType::PushInFirst => 0,
                    KinsokuShoriType::PushOutFirst => 1,
                    KinsokuShoriType::PushOutOnly => 2,
                }),
            ),
            // The Kinsoku set: `/nil` for None, else its index in the document's sets ([`KINSOKU_SETS`]).
            (
                27,
                match p.kinsoku {
                    Kinsoku::None => V::Name("nil"),
                    Kinsoku::Hard => V::Int(0),
                    Kinsoku::Soft => V::Int(1),
                },
            ),
        ]);
        // Without a Mojikumi key the paragraph uses None or the set from its style ([`para_sheets::unset`]).
        d.extend(para_mojikumi(p).map(|i| (MOJIKUMI, V::Int(i))));
        if !tabs.is_empty() {
            d.push(tab_entry(tabs, scale));
        }
        if rtl {
            d.push((33, V::Int(1)));
        }
        d.sort_by_key(|(k, _)| *k);
        dict(d)
    }

    /// The characters of `piece`, a run of type `t` as the story has it, as stretches in paragraphs
    /// of one paragraph style's sheet: how many each has and the place of the sheet. `para` is the
    /// paragraph the piece starts in and is moved to the one it ends in. Where no paragraph style
    /// gives type character attributes, the piece is one stretch.
    fn paragraph_stretches(&self, t: &TextObject, piece: &str, para: &mut usize) -> Vec<(usize, usize)> {
        if piece.is_empty() {
            return vec![];
        }
        if !self.char_sheets.under_paragraphs() {
            return vec![(piece.chars().count(), 0)];
        }
        let mut stretches: Vec<(usize, usize)> = vec![];
        for line in piece.split_inclusive('\r') {
            let (n, sheet) = (line.chars().count(), self.para_sheets.place(t.para_at(*para)));
            match stretches.last_mut() {
                Some((chars, last)) if *last == sheet => *chars += n,
                _ => stretches.push((n, sheet)),
            }
            *para += usize::from(line.ends_with('\r'));
        }
        stretches
    }

    /// The story of type `t`, its patterns placed in the document ([`placed_run`]): its characters,
    /// runs and the frames `frames` (indices into the frame set). `scale`: document points to a unit
    /// of the text document. `bare`: without the attributes it can do without ([`drop_options`]), which
    /// is a loss when it has any.
    fn story(&mut self, t: &TextObject, frames: &[usize], scale: f64, bare: bool) -> usize {
        let mut text = String::new();
        // Each run's attributes with the place of its sheet, and its characters.
        let mut char_runs: Vec<((V, usize), usize)> = vec![];
        // The paragraph the next characters are in.
        let mut para = 0;
        let last = t.runs.iter().rposition(|r| !r.text.is_empty());
        for (at, r) in t.runs.iter().enumerate() {
            let mut piece: String = r
                .text
                .chars()
                .map(|c| match c {
                    '\n' => '\r',
                    '\u{2028}' => '\u{3}',
                    c => c,
                })
                .collect();
            // Every paragraph ends in `\r`, the last one too. The last run takes it, in the last
            // paragraph, which is empty where the run ends in a line's end.
            if last == Some(at) {
                piece.push('\r');
            }
            text.push_str(&piece);
            let east_asian = has_east_asian(&r.text);
            for (i, (n, sheet)) in self.paragraph_stretches(t, &piece, &mut para).into_iter().enumerate() {
                self.lost_unpainted_weight |= r.style.stroke.is_none() && r.style.stroke_width / scale >= MAX_WEIGHT;
                let features = self.char_features(&r.style, east_asian, scale);
                let run = self.char_sheets.run(r.style.style_name.as_deref(), features, sheet);
                match char_runs.last_mut() {
                    // One run where it keeps the same attributes in both paragraphs.
                    Some((last, chars)) if i > 0 && last.1 == run.1 && same(&last.0, &run.0) => *chars += n,
                    _ => char_runs.push((run, n)),
                }
            }
        }
        // Type without characters has that `\r` alone, in the style of the first run, which the reader
        // gives the empty type. The reader takes manual kerning only from characters.
        if last.is_none() {
            text.push('\r');
            let style = t.runs.first().map(|r| r.style.clone()).unwrap_or_default();
            self.lost |= held_kerning(&style).is_some();
            self.lost_unpainted_weight |= style.stroke.is_none() && style.stroke_width / scale >= MAX_WEIGHT;
            let features = self.char_features(&style, false, scale);
            let sheet = self.para_sheets.place(t.para_at(0));
            char_runs.push((self.char_sheets.run(style.style_name.as_deref(), features, sheet), 1));
        }
        // Omit paragraph tab stops if they exceed the remaining document budget. Report stops past
        // the reader's story limit even when they fit in the document. Bare stories omit and count
        // no paragraph tab stops.
        let counted = if bare { 0 } else { self.tab_stops };
        let tabs = story_tabs(t, &self.para_sheets, scale, MAX_DOC_TABS.saturating_sub(counted)).map(|(tabs, stops, past_reader)| {
            self.tab_stops += if bare { 0 } else { stops };
            self.lost |= past_reader;
            tabs
        });
        self.lost |= tabs.is_none();
        // Each run and paragraph names its style's sheet and keeps what differs from it
        // ([`CharSheets::run`], [`ParaSheets::run`]).
        let run = |features: (u32, V), based_on: (u32, usize), n: usize| {
            let mut sheet = vec![(0, V::Str(String::new())), features, (based_on.0, V::Int(based_on.1 as i64))];
            sheet.sort_by_key(|(k, _)| *k);
            dict(vec![(0, dict(vec![(0, dict(sheet))])), (1, V::Int(n as i64))])
        };
        let para_run = |(i, p): (usize, &str)| {
            let tabs = tabs.as_ref().and_then(|tabs| tabs.get(i).or(tabs.last())?.as_deref());
            let (features, sheet) = self.para_sheets.run(t.para_at(i), tabs, scale);
            run((5, features), (6, sheet), p.chars().count())
        };
        let para_runs: Vec<V> = text.split_inclusive('\r').enumerate().map(para_run).collect();
        let char_runs: Vec<V> = char_runs.into_iter().map(|((f, sheet), n)| run((6, f), (5, sheet), n)).collect();
        let mut model = vec![(0, V::Str(text)), (5, dict(vec![(0, V::List(para_runs))])), (6, dict(vec![(0, V::List(char_runs))]))];
        // The manual kerning, as the reader's `manual_kerning` reads key 8: runs over the whole
        // story, each its value (none where the characters' automatic kerning applies) and its
        // characters, the last one taking the story's last `\r`. No key without any.
        let mut kerns = kern_runs(&t.runs);
        if let Some(last) = kerns.last_mut() {
            last.0 += 1;
        }
        if !kerns.is_empty() {
            let value = |k: f64| if k.fract() == 0.0 { V::Int(k as i64) } else { real(k) };
            let kern = |(n, k): (usize, Option<f64>)| {
                let kerning = k.map(|k| (0, value(k))).into_iter().collect();
                dict(vec![(0, dict(kerning)), (1, V::Int(n as i64))])
            };
            model.push((8, dict(vec![(0, V::List(kerns.into_iter().map(kern).collect()))])));
        }
        model.push((10, dict(vec![(0, V::Int(4)), (2, V::Bool(true))])));
        let model = dict(model);
        let view = dict(vec![(0, V::List(frames.iter().map(|f| dict(vec![(0, V::Int(*f as i64))])).collect()))]);
        let story = self.stories.len();
        let block = t.dynamic_text && matches!(t.kind, TextKind::Area { .. });
        let mut written = dict(vec![(0, model), (1, view)]);
        self.lost |= bare && drop_options(&mut written, block, self.styles());
        self.stories.push(written);
        // The index may be that of a story taken out.
        if block {
            self.block.insert(story);
        } else {
            self.block.remove(&story);
        }
        story
    }

    /// The frame of type `t`, `canvas` taking the document onto the canvas (y down) and `scale`
    /// being document points to a unit there. Point type's frame is its point and, unless it is
    /// neither turned nor scaled, the matrix of its type round that point (scale taken out).
    fn frame(&mut self, t: &TextObject, canvas: Affine, scale: f64) -> usize {
        let mut data = vec![];
        let mut f = vec![];
        let vertical = t.vertical.then_some((1, V::Int(2)));
        let segs = |path: &PathData| -> Vec<f64> {
            segments(path)
                .unwrap_or_default()
                .iter()
                .flat_map(|s| {
                    let p = |x: f64, y: f64| canvas * Point::new(x, y);
                    let (a, b, c, d) = (p(s[0], s[1]), p(s[2], s[3]), p(s[4], s[5]), p(s[6], s[7]));
                    [a.x, a.y, b.x, b.y, c.x, c.y, d.x, d.y]
                })
                .collect()
        };
        match &t.kind {
            TextKind::Point => {
                let at = canvas * Point::new(t.xf.as_coeffs()[4], t.xf.as_coeffs()[5]);
                f.push((0, reals(&[at.x, at.y])));
                data.extend(vertical);
                let [a, b, c, d, ..] = t.xf.as_coeffs();
                let s = (a * d - b * c).abs().sqrt();
                let (a, b, c, d) = (a / s, b / s, c / s, d / s);
                if [a - 1.0, b, c, d - 1.0].iter().any(|v| v.abs() > 1e-9) {
                    // Round the point: it stays where it is.
                    let (e, g) = (at.x - (a * at.x + c * at.y), at.y - (b * at.x + d * at.y));
                    let mut m = fines(&[a, b, c, d]);
                    if let V::List(l) = &mut m {
                        l.extend([V::Real(e), V::Real(g)]);
                    }
                    data.push((2, m));
                }
            }
            TextKind::Area { .. } => {
                f.push((1, dict(vec![(0, reals(&shape(t).map(|p| segs(&p)).unwrap_or_default()))])));
                data.push((0, V::Int(1)));
                data.extend(vertical);
                let o = &t.area;
                data.extend([(3, V::Int(o.rows.max(1) as i64)), (4, V::Int(o.columns.max(1) as i64))]);
                data.extend([(7, real(o.row_gutter.unwrap_or(o.gutter) / scale)), (8, real(o.gutter / scale))]);
                // Files leave out an inset of 0.
                data.extend(held_inset(o, scale, self.canvas_scale).filter(|v| *v > 0.0).map(|v| (9, real(v))));
                data.extend(first_baseline_entry(t, scale).map(|v| (10, v)));
                let align = match o.vertical_align {
                    VerticalAlign::Top => None,
                    VerticalAlign::Center => Some(1),
                    VerticalAlign::Bottom => Some(2),
                    VerticalAlign::Justify => Some(3),
                };
                data.extend(align.map(|k| (13, V::Int(k))));
                let index = self.frames.len();
                self.line_shifts.extend(o.line_shift.map(|shift| (index, shift)));
                self.font_baselines.extend(font_baseline(o, scale).map(|baseline| (index, baseline)));
            }
            TextKind::OnPath { .. } => {
                let path = shape(t).unwrap_or_else(|| PathData::new(vec![]));
                let doc_segs = segments(&path).unwrap_or_default();
                f.push((1, dict(vec![(0, reals(&segs(&path)))])));
                data.push((0, V::Int(2)));
                data.extend(vertical);
                data.push((6, reals(&brackets(&t.kind, &doc_segs))));
                data.extend(path_options(t, scale, self.canvas_scale).map(|o| (11, o)));
            }
        }
        f.push((2, dict(data)));
        self.frames.push(dict(f));
        self.frames.len() - 1
    }

    /// Take out the frames written after the first `count`.
    fn keep_frames(&mut self, count: usize) {
        self.frames.truncate(count);
        drop(self.line_shifts.split_off(&count));
        drop(self.font_baselines.split_off(&count));
    }

    /// The header's [`LINE_SHIFT`] and [`FONT_BASELINE`] comments for the frames written, each on a line
    /// of its own that is at most [`ps::MAX_LINE`] characters long.
    pub(in crate::ai_editing) fn frame_comments(&self) -> String {
        let shifts = self.line_shifts.iter().map(|(frame, shift)| (LINE_SHIFT, serde_json::to_string(shift), *frame));
        let baselines = self.font_baselines.iter().map(|(frame, baseline)| (FONT_BASELINE, serde_json::to_string(baseline), *frame));
        let mut frames_with: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (mark, json, frame) in shifts.chain(baselines) {
            let Ok(json) = json else { continue };
            frames_with.entry(format!("%{mark} {json}")).or_default().push(frame);
        }
        let mut out = String::new();
        for (start, frames) in &frames_with {
            let mut line = start.clone();
            for frame in frames {
                let next = format!(" {frame}");
                if line.len() + next.len() > ps::MAX_LINE {
                    let _ = writeln!(out, "{line}");
                    line.clone_from(start);
                }
                line.push_str(&next);
            }
            let _ = writeln!(out, "{line}");
        }
        out
    }

    /// Whether there is room for a story of type `t` named by one text object ([`Self::room`]), without
    /// taking it.
    pub(in crate::ai_editing) fn has_room(&self, t: &TextObject) -> bool {
        self.bytes_with(t, &[t]).is_some()
    }

    /// Room for a story of type `t` named by the text objects `frames` ([`Self::bytes_with`]): taken
    /// when there is.
    fn room(&mut self, t: &TextObject, frames: &[&TextObject]) -> bool {
        let total = self.bytes_with(t, frames);
        self.text_bytes = total.unwrap_or(self.text_bytes);
        total.is_some()
    }

    /// The bytes of the text objects' stories with one more of type `t` named by the text objects
    /// `frames`, when the reader reads that much of a story and of all of them together. The reader
    /// counts the path segments of all the story's frames with its text, once for each text object, and
    /// in opacity masks and symbols the elements of the text object's path, which are counted
    /// wherever it is.
    fn bytes_with(&self, t: &TextObject, frames: &[&TextObject]) -> Option<usize> {
        // The story as written: `\x03` (one byte) for a forced line break, and its last `\r`.
        let len: usize = t.runs.iter().flat_map(|r| r.text.chars()).map(|c| if c == '\u{2028}' { 1 } else { c.len_utf8() }).sum::<usize>() + 1;
        let (mut path_segments, mut elements) = (0usize, 0usize);
        for path in frames.iter().filter_map(|t| shape(t)) {
            path_segments = path_segments.saturating_add(segments(&path).map_or(0, |s| s.len()));
            // Each subpath starts with a move and may end with a close.
            let of_path = path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).map(|sp| sp.segment_count() + 2);
            elements = of_path.fold(elements, usize::saturating_add);
        }
        let stories = len.saturating_add(path_segments).saturating_mul(frames.len());
        let total = self.text_bytes.saturating_add(stories).saturating_add(elements);
        let fits = len <= crate::import::MAX_STORY && frames.len() <= crate::import::MAX_FRAMES && total <= crate::import::MAX_TEXT;
        fits.then_some(total)
    }

    /// Type `t` as a story of one frame, `canvas` taking the document onto the canvas; its story
    /// index, `None` past what the reader reads ([`Self::room`]). Lengths are written in document
    /// points: a large canvas document is written at its scale already, and the reader scales the
    /// text document's lengths with the art. Type that is scaled has its scale taken out of its
    /// frame's matrix, or put into its frame or path, and put into its lengths.
    pub(in crate::ai_editing) fn add(&mut self, t: &TextObject, canvas: Affine) -> Option<usize> {
        let mut whole = block_spaced(t);
        if placed_paints(t) {
            whole.to_mut().runs = t.runs.iter().map(|r| placed_run(r.clone(), t.xf)).collect();
        }
        self.place(&whole, &[t], canvas, story_scale(t))
    }

    /// [`Self::add`] for the type of an opacity mask, where a lost attribute would change what the mask
    /// shows: with every attribute of `t`, which it keeps when the other stories lose theirs
    /// ([`Self::keep_options`]). `None`, with nothing added, when the text document can't hold them all.
    pub(in crate::ai_editing) fn add_whole(&mut self, t: &TextObject, canvas: Affine) -> Option<usize> {
        if self.loses(t) {
            return None;
        }
        let before = self.written();
        let story = self.add(t, canvas)?;
        if self.take_lost() {
            self.take_back(before);
            return None;
        }
        self.keep_options(story, before);
        Some(story)
    }

    /// The story of `whole`, whose lengths are at `scale`, with the frames of `texts` it flows
    /// through; its index. A story the text document has no room for is written without the
    /// attributes it can do without ([`without_options`]), which [`Self::take_lost`] reports, and when
    /// that leaves too little room, the stories before it lose theirs too ([`Self::options_dropped`]).
    /// `None` when there is no room for that either.
    fn place(&mut self, whole: &TextObject, texts: &[&TextObject], canvas: Affine, scale: f64) -> Option<usize> {
        if !self.options_dropped
            && let Some(story) = self.place_as(whole, texts, canvas, scale, false)
        {
            return Some(story);
        }
        // The same story again fits only where the others have attributes to lose.
        if !self.options_dropped && self.options == (0, 0) && without_options(whole) == *whole {
            return None;
        }
        self.place_as(whole, texts, canvas, scale, true)
    }

    /// [`Self::place`] with every attribute of `whole` the text document holds, or `None`. `drop`: it is
    /// without the attributes it can do without, and the other stories may lose theirs for it
    /// ([`Self::fits`]).
    fn place_as(&mut self, whole: &TextObject, texts: &[&TextObject], canvas: Affine, scale: f64, drop: bool) -> Option<usize> {
        let mark = self.mark();
        if !self.room(whole, texts) {
            return None;
        }
        let frames: Vec<usize> = texts.iter().map(|t| self.frame(t, canvas, scale)).collect();
        let lost_unpainted_weight = self.lost_unpainted_weight;
        let story = self.story(whole, &frames, scale, drop);
        if self.fits(mark, drop) {
            Some(story)
        } else {
            self.lost_unpainted_weight = lost_unpainted_weight;
            None
        }
    }

    /// Where the frames, stories and fonts written so far end, the bytes of the document they make
    /// and their tab stops.
    fn mark(&self) -> (usize, usize, usize, usize, usize, usize) {
        (self.frames.len(), self.stories.len(), self.doc_bytes, self.text_bytes, self.fonts.len(), self.tab_stops)
    }

    /// Whether the frames and stories written since `mark` keep the text document within what the
    /// reader reads of it (its ASCII85, a quarter of the bytes it decodes, with room for the
    /// resources and settings); when they don't, they are taken out again. With `drop`, the stories
    /// before `mark` lose the attributes they can do without ([`Self::options_dropped`]) when that makes
    /// the room.
    fn fits(&mut self, (frames, stories, bytes, text, fonts_before, tab_stops): (usize, usize, usize, usize, usize, usize), drop: bool) -> bool {
        let (mut added, mut values) = (0, 0);
        for v in self.frames.iter().skip(frames).chain(self.stories.iter().skip(stories)) {
            let mut out = vec![];
            v.write(&mut out);
            added += out.len() + 1;
            values += v.count();
        }
        let total = bytes.saturating_add(added);
        let total_values = self.doc_values.saturating_add(values);
        let fonts: usize = self.fonts.iter().map(FontRecord::bytes).sum();
        let within = |bytes: usize, values: usize| within_document(bytes.saturating_add(fonts), values);
        // What the attributes the stories can do without take, in the stories before and in the new.
        let before = self.options;
        let mut new = (0, 0);
        for (i, story) in self.stories.iter_mut().enumerate().skip(stories) {
            story_options(story, self.block.contains(&i), [&self.char_sheets.sheets, &self.para_sheets.0], &mut |entries, options| {
                for (k, v) in entries.iter().filter(|(k, _)| options.contains(k)) {
                    let mut out = vec![];
                    let _ = write!(Bytes(&mut out), " /{k} ");
                    v.write(&mut out);
                    new = (new.0 + out.len(), new.1 + v.count());
                }
            });
        }
        if within(total, total_values) {
            (self.doc_bytes, self.doc_values) = (total, total_values);
            self.options = (before.0 + new.0, before.1 + new.1);
            return true;
        }
        let (least, least_values) = (total.saturating_sub(before.0), total_values.saturating_sub(before.1));
        if drop && before != (0, 0) && within(least, least_values) {
            (self.doc_bytes, self.doc_values, self.options) = (least, least_values, (0, 0));
            (self.tab_stops, self.options_dropped) = (self.kept_tabs, true);
            return true;
        }
        self.keep_frames(frames);
        self.stories.truncate(stories);
        // The fonts only the stories taken out named.
        self.fonts.truncate(fonts_before);
        (self.text_bytes, self.tab_stops, self.lost) = (text, tab_stops, false);
        false
    }

    /// The story and frame text object `id` of a thread is written as ([`Self::thread`]).
    pub(in crate::ai_editing) fn threaded(&self, id: NodeId) -> Option<(usize, usize)> {
        self.threaded.get(&id).copied()
    }

    /// Write the story of `thread` (its frames in order: `members`, `None` when the document lacks
    /// one), each frame its own frame of that one story ([`Self::threaded`]). False, writing
    /// nothing, when the thread can't be written as one story of area type: every frame must be type
    /// the document holds, without fills, strokes or effects of its own, hidden paint too, unless an
    /// art style holds them (`styled`, the style of each such frame); `writable` says which frames are written where
    /// type can be text (every frame of the thread must be), and `wraps_held` which frames with wrap
    /// shapes the reader wraps the same ([`wraps_held`]; every frame with wrap shapes must be one).
    /// Every frame of a thread of only white space must be one that is written as type ([`holds_blank`]).
    /// With a frame that has fills, strokes or effects of its own that show, whose drawn look the
    /// reader replaces with the type, a paragraph split between two frames must have the same
    /// attributes in both, and the text document must have room for the story's attributes, which
    /// it keeps ([`Self::keep_options`]).
    pub(in crate::ai_editing) fn thread<S>(
        &mut self,
        thread: &[NodeId],
        members: Option<Vec<&Node>>,
        styled: &HashMap<NodeId, S>,
        canvas: Affine,
        writable: &dyn Fn(NodeId) -> bool,
        wraps_held: &HashSet<NodeId>,
    ) -> bool {
        // Its story stayed when a group written with an art style, which held it, was taken out again.
        if styled.is_empty() && thread.iter().all(|id| self.threaded.contains_key(id)) {
            return true;
        }
        let Some(members) = members else { return false };
        // The first frame holds the story; the others hold no text of their own.
        // The frames of a story share one orientation (the reader reads no other).
        let vertical = members.first().is_some_and(|n| matches!(&n.kind, NodeKind::Text(t) if t.vertical));
        // The story has one scale for its lengths, so its frames share it.
        let scale = match members.first().map(|n| &n.kind) {
            Some(NodeKind::Text(t)) => story_scale(t),
            _ => 1.0,
        };
        let area = |n: &&Node| match &n.kind {
            NodeKind::Text(t) => {
                matches!(t.kind, TextKind::Area { .. })
                    && t.vertical == vertical
                    && writable(n.id)
                    // The text document doesn't hold wrap shapes (see `holds`).
                    && (t.wrap.is_empty() || wraps_held.contains(&n.id))
                    && ((plain(n) && !hides_paint(n)) || styled.contains_key(&n.id))
                    && t.ruby.is_empty()
                    && !t.stacks_warichu()
                    && runs_held(t)
                    && (story_scale(t) / scale - 1.0).abs() <= 1e-9
                    && within_reader(t, scale)
                    && closed_frame(t)
            }
            _ => false,
        };
        if members.len() < 2 || !members.iter().all(area) {
            return false;
        }
        let texts: Vec<&TextObject> = members.iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.as_ref()) } else { None }).collect();
        let Some((whole, split_differs)) = joined(&texts) else { return false };
        let own = !members.iter().all(|n| plain(n));
        // The attributes lost by joining the frames' text.
        let joining = split_differs || kerning_past_reader(&whole.runs);
        let blank = || texts.iter().all(|t| holds_blank(t));
        if (own && joining) || !(has_words(&whole) || blank()) {
            return false;
        }
        let before = self.written();
        let Some(story) = self.place(&whole, &texts, canvas, scale) else { return false };
        if own {
            // The drawn look shows the attributes that the text document has no room for, and those
            // that the story would lose to a later one.
            if self.take_lost() {
                self.take_back(before);
                return false;
            }
            self.keep_options(story, before);
        }
        let lost = joining || texts.iter().any(|t| self.loses_in_story(t));
        self.lost |= lost;
        for (k, i) in thread.iter().enumerate() {
            self.threaded.insert(*i, (story, k));
        }
        self.plans.push(thread.to_vec());
        true
    }

    /// Where the text document written so far ends, for [`Self::take_back`].
    pub(in crate::ai_editing) fn written(&self) -> TextMark {
        TextMark {
            at: self.mark(),
            values: self.doc_values,
            lost: self.lost,
            lost_unpainted_weight: self.lost_unpainted_weight,
            planned: self.plans.len(),
            looked: self.looked.len(),
            options: self.options,
            options_dropped: self.options_dropped,
            kept_tabs: self.kept_tabs,
            paint_bytes: self.paint_bytes,
        }
    }

    /// Whether a frame or a story has been added since `m`.
    pub(in crate::ai_editing) fn added_since(&self, m: TextMark) -> bool {
        (self.frames.len(), self.stories.len()) != (m.at.0, m.at.1)
    }

    /// Story `story`, the one added since `m`, keeps the attributes it can do without
    /// ([`story_options`]) when the stories lose theirs to make room for another: type written with an
    /// art style, whose drawn look shows them.
    pub(in crate::ai_editing) fn keep_options(&mut self, story: usize, m: TextMark) {
        self.kept.insert(story);
        // A story added once the stories have lost theirs has none.
        if !self.options_dropped {
            self.options = m.options;
            self.kept_tabs += self.tab_stops - m.at.5;
        }
    }

    /// Take the frames, stories and fonts added since `m` out again, with what they counted. The
    /// text objects written since are taken out too, so the frames of a thread written since have no
    /// story until it is written again.
    pub(in crate::ai_editing) fn take_back(&mut self, m: TextMark) {
        for id in self.plans.drain(m.planned.min(self.plans.len())..).flatten() {
            self.threaded.remove(&id);
        }
        let (frames, stories, bytes, text, fonts, tab_stops) = m.at;
        self.tab_stops = tab_stops;
        self.keep_frames(frames);
        self.stories.truncate(stories);
        self.fonts.truncate(fonts);
        (self.doc_bytes, self.text_bytes, self.doc_values, self.lost) = (bytes, text, m.values, m.lost);
        self.lost_unpainted_weight = m.lost_unpainted_weight;
        // Stories that lost their options for one taken out have them again.
        (self.options, self.options_dropped) = (m.options, m.options_dropped);
        self.kept.retain(|i| *i < stories);
        self.kept_tabs = m.kept_tabs;
        self.paint_bytes = m.paint_bytes;
    }

    /// Whether the stories lose the attributes they can do without to make room for another.
    pub(in crate::ai_editing) fn options_dropped(&self) -> bool {
        self.options_dropped
    }

    /// Returns whether a written story omits a weight past the limit on type without a stroke.
    pub(super) fn lost_unpainted_weight(&self) -> bool {
        self.lost_unpainted_weight
    }

    /// Story `i` as the section holds it: without the attributes it can do without when the stories
    /// lose them ([`Self::options_dropped`]), unless it keeps them ([`Self::keep_options`]).
    fn written_story(&self, i: usize, story: &V) -> V {
        let mut story = clone_v(story);
        if self.options_dropped && !self.kept.contains(&i) {
            drop_options(&mut story, self.block.contains(&i), self.styles());
        }
        story
    }

    /// Whether a thread written since the last call has attributes the text document leaves out, or a
    /// story its tab stops or its options.
    pub(in crate::ai_editing) fn take_lost(&mut self) -> bool {
        std::mem::take(&mut self.lost)
    }

    /// The text document as its section of the program: `%AI11_BeginTextDocument`, the ASCII85 of
    /// the document on comment lines, `%AI11_EndTextDocument`. `doc` gives the text settings.
    pub(in crate::ai_editing) fn section(&self, doc: &Document) -> String {
        let mut bytes = vec![];
        let stories: Vec<V> = self.stories.iter().enumerate().map(|(i, story)| self.written_story(i, story)).collect();
        let root: Vec<(u32, V)> =
            vec![(98, dict(vec![(0, V::Int(i64::from(STREAM_VERSION)))])), (0, self.resources(&stories)), (1, self.objects(doc, stories))];
        for (i, (k, v)) in root.iter().enumerate() {
            if i > 0 {
                bytes.push(b' ');
            }
            let _ = write!(Bytes(&mut bytes), "/{k} ");
            v.write(&mut bytes);
        }
        let mut s = String::from("%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n");
        ps::push_ascii85_comments(&mut s, &bytes);
        s.push_str(";\n%AI11_EndTextDocument\n");
        s
    }

    /// The fonts of the font set before the hidden characters' font: those type is set in, or the
    /// font new type starts in when there is no type, which the character attributes stories start
    /// from ([`Self::normal_char`]) name.
    fn font_set(&self) -> Cow<'_, [FontRecord]> {
        if self.fonts.is_empty() { Cow::Owned(vec![font_name(&CharStyle::default())]) } else { Cow::Borrowed(&self.fonts) }
    }

    /// Whether a paragraph in the finalized stories or a paragraph style names one of the
    /// document's Mojikumi sets ([`MOJIKUMI_SETS`]).
    fn names_mojikumi_set(&self, stories: &[V]) -> bool {
        let runs = |story: &V| match story.get(&[0, 5, 0]) {
            Some(V::List(runs)) => runs.iter().any(|run| matches!(run.get(&[0, 0, 5, MOJIKUMI]), Some(V::Int(_)))),
            _ => false,
        };
        self.para_sheets.0.written(MOJIKUMI).any(|v| matches!(v, V::Int(_))) || stories.iter().any(runs)
    }

    fn resources(&self, stories: &[V]) -> V {
        let mut fonts: Vec<V> = self
            .font_set()
            .iter()
            .map(|f| {
                let mut font = vec![(0, V::Str(f.name.clone())), (2, V::Int(i64::from(f.truetype)))];
                // A variable font's place in its design space (#6388), and the version of a
                // variable font or of a static one its name alone doesn't give back.
                if !f.design.is_empty() {
                    font.push((4, V::List(f.design.iter().map(|v| V::Int(fixed(*v))).collect())));
                }
                if !f.version.is_empty() {
                    font.push((5, V::Str(f.version.clone())));
                }
                dict(vec![(99, V::Name("CoolTypeFont")), (0, dict(font))])
            })
            .collect();
        fonts.push(dict(vec![(99, V::Name("CoolTypeFont")), (0, dict(vec![(0, V::Str(HIDDEN_GLYPH_FONT.into())), (2, V::Int(0))]))]));
        let empty = || set(vec![], false);
        let named = |name: &str| dict(vec![(0, V::Str(name.into()))]);
        // The Mojikumi sets, all of them once one is named: an index doesn't depend on which others are.
        let mojikumi = if self.names_mojikumi_set(stories) { MOJIKUMI_SETS.iter().map(|(_, name)| named(name)).collect() } else { vec![] };
        dict(vec![
            (1, set(fonts, true)),
            (2, empty()),
            (3, set(mojikumi, false)),
            (4, set(KINSOKU_SETS.iter().map(|name| named(name)).collect(), false)),
            (5, set(self.char_sheets.resources(), true)),
            (6, set(self.para_sheets.resources(), true)),
            (8, set(self.frames.iter().map(clone_v).collect(), false)),
            (9, empty()),
        ])
    }

    /// The character attributes stories start from.
    fn normal_char() -> V {
        dict(vec![
            (0, V::Int(0)),
            (1, real(12.0)),
            (4, V::Bool(true)),
            (6, real(1.0)),
            (7, real(1.0)),
            // As a run writes it: attributes are the same when they are written the same.
            (8, V::Int(0)),
            (9, real(0.0)),
            (12, V::Int(0)),
            // Every run writes its own key 35, so this only sets where new type starts: Standard (1).
            (35, V::Int(1)),
            (53, paint(&Color::gray(1.0), None)),
            (56, V::Bool(true)),
            (57, V::Bool(false)),
            (63, real(1.0)),
        ])
    }

    /// The paragraph attributes stories start from.
    fn normal_para() -> V {
        Self::para_features(&ParaStyle::default(), &[], 1.0)
    }

    fn objects(&self, doc: &Document, stories: Vec<V>) -> V {
        let s = &doc.setup;
        let hidden = self.font_set().len() as i64;
        let mapping = V::List(HIDDEN_GLYPHS.iter().map(|(c, g)| dict(vec![(0, V::Str((*c).into())), (1, V::Str((*g).into()))])).collect());
        let q = &s.quotes;
        let quotes = dict(vec![
            (0, V::Int(0)),
            (1, V::Str(q.double[0].to_string())),
            (2, V::Str(q.double[1].to_string())),
            (3, V::Str(q.single[0].to_string())),
            (4, V::Str(q.single[1].to_string())),
        ]);
        let pct = |v: f64| real(if v.is_finite() { v / 100.0 } else { 0.0 });
        let settings = dict(vec![
            (0, dict(vec![(0, V::Int(hidden)), (1, mapping)])),
            (1, V::Int(0)),
            (2, V::Int(0)),
            (3, pct(s.superscript.size)),
            (4, pct(s.superscript.position)),
            (5, pct(s.subscript.size)),
            (6, pct(s.subscript.position)),
            (7, pct(s.small_caps_size)),
            (8, V::Bool(s.typographers_quotes)),
            (9, V::List(vec![quotes])),
            (11, V::Int(6)),
            (16, V::Bool(true)),
            (17, V::Int(0)),
        ]);
        dict(vec![(0, settings), (1, V::List(stories)), (2, Self::normal_char()), (3, Self::normal_para())])
    }
}

/// A copy of `v`.
fn clone_v(v: &V) -> V {
    match v {
        V::Int(n) => V::Int(*n),
        V::Real(r) => V::Real(*r),
        V::Fine(r) => V::Fine(*r),
        V::Small(r) => V::Small(*r),
        V::Bool(b) => V::Bool(*b),
        V::Str(s) => V::Str(s.clone()),
        V::Name(n) => V::Name(n),
        V::List(l) => V::List(l.iter().map(clone_v).collect()),
        V::Dict(d) => V::Dict(d.iter().map(|(k, v)| (*k, clone_v(v))).collect()),
    }
}

/// The objects the reader reads of [`stub`] for `t`: the text object, and a path for each subpath
/// of its frame's path.
pub(in crate::ai_editing) fn stub_objects(t: &TextObject) -> usize {
    1 + shape(t).map_or(0, |p| p.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count())
}

/// The anchors of the path [`stub`] writes for `t`.
pub(in crate::ai_editing) fn stub_anchors(t: &TextObject) -> usize {
    shape(t).map_or(0, |p| super::copies::anchor_count(&p.subpaths))
}

/// The text object stub of story `story`, frame `frame`: `/AI11Text :`, `/FreeUndo`, `/FrameIndex`,
/// `/StoryIndex`, for area type and type on a path the frame's path (`/Art :`, `X=`, the path in
/// art space through `to_art`, `X+`, `; /ConfiningPath ,`), with `antialiasing`
/// `/TextAntialiasing`, `;`.
pub(in crate::ai_editing) fn stub(s: &mut String, story: usize, frame: usize, t: &TextObject, to_art: Affine, antialiasing: bool) {
    let _ = writeln!(s, "/AI11Text :\n0 /FreeUndo ,\n{frame} /FrameIndex ,\n{story} /StoryIndex ,");
    let area = matches!(t.kind, TextKind::Area { .. });
    if let Some(path) = shape(t) {
        s.push_str("/Art :\nX=\n");
        for sp in path.subpaths.iter().filter(|sp| !sp.anchors.is_empty()) {
            crate::ai_ops::subpath(s, to_art, sp);
            s.push_str(if sp.closed || area { "n\n" } else { "N\n" });
        }
        s.push_str("X+\n; /ConfiningPath ,\n");
    }
    s.push_str(if antialiasing { "2 /TextAntialiasing ,\n;\n" } else { ";\n" });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The header's comments name every frame written with its line shift and with its First Baseline by the
    /// font's metrics, on lines no longer than they may be, and no frame that was taken out again.
    #[test]
    fn the_header_s_comments_name_the_frames_written() {
        let shift = |frame: usize| LineShift { first: if frame.is_multiple_of(2) { 0.25 } else { -0.5 }, ..LineShift::default() };
        let shifts = |frames: std::ops::Range<usize>| frames.map(|frame| (frame, shift(frame))).collect::<BTreeMap<_, _>>();
        let baseline = |frame: usize| if frame.is_multiple_of(3) { (FirstBaseline::Ascent, 0.0) } else { (FirstBaseline::EmBoxHeight, 2.5) };
        let baselines = |frames: std::ops::Range<usize>| frames.map(|frame| (frame, baseline(frame))).collect::<BTreeMap<_, _>>();
        let mut doc = TextDoc { line_shifts: shifts(0..200), font_baselines: baselines(50..200), ..TextDoc::default() };
        doc.keep_frames(150);
        let comments = doc.frame_comments();
        assert!(comments.lines().count() > 4, "{comments}");
        let (mut shifted, mut by_font) = (BTreeMap::new(), BTreeMap::new());
        for line in comments.lines() {
            assert!(line.len() <= ps::MAX_LINE, "{line}");
            let (mark, said) = line.split_once(' ').unwrap();
            let (json, frames) = said.split_once(' ').unwrap();
            let frames = frames.split(' ').map(|frame| frame.parse::<usize>().unwrap());
            match mark {
                "%%VectorCraftLineShift:" => {
                    let shift: LineShift = serde_json::from_str(json).unwrap();
                    shifted.extend(frames.map(|frame| (frame, shift)));
                }
                "%%VectorCraftFontBaseline:" => {
                    let baseline: (FirstBaseline, f64) = serde_json::from_str(json).unwrap();
                    by_font.extend(frames.map(|frame| (frame, baseline)));
                }
                _ => panic!("{line}"),
            }
        }
        assert_eq!((shifted, by_font), (shifts(0..150), baselines(50..150)));
        assert_eq!(TextDoc::default().frame_comments(), "");
    }

    /// A swatch link that no style holds is looked at once; a pattern without a style is looked at
    /// again for the next type, and its style is kept once it has one.
    #[test]
    fn a_pattern_without_a_style_is_looked_at_again() {
        let dots = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        let brand = Paint::Solid { color: Color::BLACK, swatch: Some("Brand".into()), tint: 1.0 };
        let style = CharStyle { fill: dots.clone(), stroke: brand.clone(), ..CharStyle::default() };
        let t = TextObject::point(craft_geom::Point::ZERO, "Dots", style);
        let unlooked = |doc: &TextDoc| doc.unlooked_links(&[&t]).iter().filter_map(|p| link_key(p)).collect::<Vec<_>>();
        let mut doc = TextDoc::default();
        assert_eq!(unlooked(&doc), [link_key(&dots).unwrap(), link_key(&brand).unwrap()]);
        doc.set_link(&dots, None);
        doc.set_link(&brand, None);
        assert_eq!(unlooked(&doc), [link_key(&dots).unwrap()]);
        assert!(!doc.places_held(&[&t]));
        doc.set_link(&dots, Some("Style".into()));
        assert!(unlooked(&doc).is_empty());
        assert!(doc.places_held(&[&t]));
    }

    /// Gradients that differ in one setting only hash apart, so many of them are found without
    /// comparing each with the rest, and equal ones hash alike, a zero of either sign included.
    #[test]
    fn gradients_that_differ_in_one_setting_hash_apart() {
        use std::hash::BuildHasher;
        use vectorcraft_color::gradient::GradientGeom;
        use vectorcraft_color::{ContourDirection, ContourGradient, Freeform, FreeformPoint, Gradient, GradientKind, GradientStop};
        let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)];
        let geom = GradientGeom { start: Point::ZERO, end: Point::new(10.0, 0.0), aspect: 1.0, focal: None };
        let plain = GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Radial, stops)) };
        let points = |x: f64| Freeform { points: vec![FreeformPoint::new(Point::new(x, 0.0), Color::BLACK)], ..Freeform::default() };
        let contour = |direction| Some(ContourGradient { distance: 12.0, direction, ..Default::default() });
        let at = |g: GradientGeom| GradientPaint { geom: Some(g), ..plain.clone() };
        let paints = [
            plain.clone(),
            GradientPaint { geom: None, ..plain.clone() },
            at(GradientGeom { start: Point::new(1.0, 0.0), ..geom }),
            at(GradientGeom { end: Point::new(20.0, 0.0), ..geom }),
            at(GradientGeom { aspect: 0.5, ..geom }),
            at(GradientGeom { focal: Some(Point::ZERO), ..geom }),
            at(GradientGeom { focal: Some(Point::new(2.0, 0.0)), ..geom }),
            GradientPaint { angle: 45.0, ..plain.clone() },
            GradientPaint { swatch: Some("Dawn".into()), ..plain.clone() },
            GradientPaint { freeform: Some(points(1.0)), ..plain.clone() },
            GradientPaint { freeform: Some(points(2.0)), ..plain.clone() },
            GradientPaint { contour: contour(ContourDirection::Inward), ..plain.clone() },
            GradientPaint { contour: contour(ContourDirection::Outward), ..plain.clone() },
        ];
        let hasher = std::hash::BuildHasherDefault::<std::hash::DefaultHasher>::default();
        let hash = |p: &GradientPaint| hasher.hash_one(GradientLink(Box::new(p.clone())));
        let hashes: HashSet<u64> = paints.iter().map(hash).collect();
        assert_eq!(hashes.len(), paints.len());
        let zero = GradientPaint { geom: Some(GradientGeom { focal: Some(Point::ZERO), ..geom }), ..plain.clone() };
        let minus = Point::new(-0.0, -0.0);
        let negative = GradientPaint { geom: Some(GradientGeom { start: minus, focal: Some(minus), ..geom }), angle: -0.0, ..plain };
        assert_eq!(zero, negative);
        assert_eq!(hash(&zero), hash(&negative));
    }

    /// Runs with the same gradient in the same place name one style, one with the gradient in
    /// another place or with another stop another, and an empty run's gradient isn't looked at.
    #[test]
    fn a_gradients_style_is_found_by_its_stops_and_place() {
        use vectorcraft_color::gradient::GradientGeom;
        use vectorcraft_color::{Gradient, GradientKind, GradientStop};
        let paint = |end: f64, color: Color| {
            let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, color)];
            let geom = GradientGeom { start: Point::ZERO, end: Point::new(end, 0.0), aspect: 1.0, focal: None };
            Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..GradientPaint::new(Gradient::new(GradientKind::Linear, stops)) }))
        };
        let run = |text: &str, fill: Paint| TextRun::new(text, CharStyle { fill, ..CharStyle::default() });
        let mut t = TextObject::point(Point::new(5.0, 0.0), "", CharStyle::default());
        t.runs = vec![
            run("a", paint(10.0, Color::BLACK)),
            run("b", paint(10.0, Color::BLACK)),
            run("c", paint(20.0, Color::BLACK)),
            run("d", paint(10.0, Color::gray(0.5))),
            run("", paint(30.0, Color::BLACK)),
        ];
        let mut doc = TextDoc::default();
        let unlooked: Vec<Paint> = doc.unlooked_links(&[&t]).into_iter().map(Cow::into_owned).collect();
        // Placed in the document: the type is 5 to the right.
        let in_document = |end: f64, color: Color| placed_paint(&paint(end, color), Affine::translate((5.0, 0.0))).into_owned();
        assert_eq!(unlooked, [in_document(10.0, Color::BLACK), in_document(20.0, Color::BLACK), in_document(10.0, Color::gray(0.5))]);
        doc.set_link(&unlooked[0], Some("One".into()));
        doc.set_link(&unlooked[1], None);
        assert_eq!(doc.link(&unlooked[0]), Some("One"));
        // A gradient that no style holds is looked at once.
        assert_eq!(doc.unlooked_links(&[&t]).len(), 1);
        assert!(!doc.places_held(&[&t]));
    }

    /// [`TextDoc::spaced_as_read`] puts type on a path between its brackets at the places written: here
    /// a fraction of the path is its place on the one even segment, held to four decimals.
    #[test]
    fn type_on_a_path_is_compared_between_the_brackets_written() {
        let line = kurbo::PathEl::CurveTo((60.0, 50.0).into(), (100.0, 50.0).into(), (140.0, 50.0).into());
        let path = PathData::from_bezpath(&kurbo::BezPath::from_vec(vec![kurbo::PathEl::MoveTo((20.0, 50.0).into()), line]));
        let mut t = TextObject::point(Point::ZERO, "Level", CharStyle::default());
        t.kind = TextKind::OnPath { path, start: 0.100_04, end: Some(0.500_06) };
        t.xf = Affine::IDENTITY;
        let held = TextDoc::for_document(&Document::new(300.0, 200.0)).spaced_as_read(&t, Affine::IDENTITY);
        let TextKind::OnPath { start, end: Some(end), .. } = held.kind else { panic!("{:?}", held.kind) };
        assert!((start - 0.1).abs() < 1e-5 && (end - 0.500_1).abs() < 1e-5, "{start} {end}");
        // The path has its points as written on the canvas, here turned up and a tenth of the size.
        let mut off = t.clone();
        off.xf = Affine::translate((0.000_4, 0.0));
        let held = TextDoc::for_document(&Document::new(300.0, 200.0)).spaced_as_read(&off, Affine::scale_non_uniform(0.1, -0.1));
        let TextKind::OnPath { path, .. } = held.kind else { panic!("{:?}", held.kind) };
        let first = off.xf * path.subpaths[0].anchors[0].p;
        assert!((first.x - 20.0).abs() < 1e-9 && (first.y - 50.0).abs() < 1e-9, "{first:?}");
        // Between brackets, the number is read by the way the path turns there.
        let bent = |far: f64| {
            let mut t = t.clone();
            let curve = kurbo::PathEl::CurveTo((20.0, far).into(), (140.0, far).into(), (140.0, 50.0).into());
            let path = PathData::from_bezpath(&kurbo::BezPath::from_vec(vec![kurbo::PathEl::MoveTo((20.0, 50.0).into()), curve]));
            t.kind = TextKind::OnPath { path, start: 0.1, end: Some(0.9) };
            share_read(&t, 10)
        };
        let (over, under, level) = (bent(10.0), bent(90.0), bent(50.0));
        assert!((over - under).abs() > 0.1 && over > 0.0 && under > 0.0 && level == 0.0, "{over} {under} {level}");
        // A full turn round a closed path, its end bracket at its start, stays one.
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 120.0, 120.0));
        t.kind = TextKind::OnPath { path: square, start: 0.999_95, end: Some(0.999_95) };
        let held = TextDoc::for_document(&Document::new(300.0, 200.0)).spaced_as_read(&t, Affine::IDENTITY);
        let (from, to) = held.kind.path_span().unwrap();
        assert!((from - 0.999_95).abs() < 1e-3 && to - from > 0.999, "{from} {to}");
    }

    /// [`TextDoc::spaced_as_read`] spaces type on a path as the reader does once the file holds its
    /// spacing as a whole number, at the type's own scale. With dashes aligned to corners, the writer
    /// compares the type at that spacing: it is written as its outlines, with a warning, where that
    /// moves its letters off its look (the tight curve they open up inside), and without the warning it
    /// opens as one text object that has the stroke, with no look beside it. Type spaced by a whole
    /// number already opens so on every curve.
    #[test]
    fn type_on_a_path_is_compared_at_the_spacing_it_is_read_with() {
        use vectorcraft_doc::{Appearance, Dash};
        // A curve from left to right: over its ends, the letters outside it, or under them (`inside`),
        // the letters inside it.
        let curve = |radius: f64, inside: bool| {
            let (left, right, far) = (150.0 - radius, 150.0 + radius, if inside { 150.0 + radius } else { 150.0 - radius });
            PathData::from_bezpath(&kurbo::BezPath::from_vec(vec![
                kurbo::PathEl::MoveTo((left, 150.0).into()),
                kurbo::PathEl::CurveTo((left, far).into(), (right, far).into(), (right, 150.0).into()),
            ]))
        };
        // The objects read back, and whether the save warned that type is written as its outlines.
        let saved = |t: &TextObject, appearance: Appearance| {
            let mut doc = Document::new(300.0, 200.0);
            let mut n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t.clone())));
            n.appearance = appearance.into();
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), usize::MAX, n).unwrap();
            let out = crate::ai_editing::export_ai_editing(&doc, &Default::default()).unwrap();
            let back = crate::ai_alone(&out.program).unwrap().0;
            (back.layers[0].children().unwrap().to_vec(), out.warnings.iter().any(|w| w == super::super::TYPE))
        };
        // Is `read` one text object whose one stroke has dashes aligned to corners?
        let live = |read: &[std::sync::Arc<Node>]| {
            let [n] = read else { return false };
            let [AppearanceItem::Stroke(s)] = n.appearance.items.as_slice() else { return false };
            matches!(n.kind, NodeKind::Text(_)) && s.dash.as_ref().is_some_and(|d| d.align_corners)
        };
        let dash = Some(Dash { pattern: vec![3.0, 2.0], offset: 0.0, align_corners: true });
        let stroke = StrokeLayer { dash, ..StrokeLayer::new(Paint::solid(Color::rgb(0.9, 0.2, 0.1)), 1.5) };
        let dashed = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Appearance::default() };
        for (radius, inside, spacing, scale) in
            [(100.0, false, 5.25, 1.0), (100.0, false, 5.3, 1.0), (45.0, false, 5.3, 1.0), (100.0, false, 5.25, 0.5), (48.0, true, 20.25, 1.0)]
        {
            let what = format!("{spacing} on a curve of {radius} at {scale}, inside it: {inside}");
            let mut t = TextObject::point(Point::ZERO, "Round", CharStyle { size: 12.0, ..CharStyle::default() });
            t.kind = TextKind::OnPath { path: curve(radius, inside), start: 0.1, end: Some(0.9) };
            (t.path_spacing, t.xf) = (spacing, Affine::scale(scale));
            let held = TextDoc::for_document(&Document::new(300.0, 200.0)).spaced_as_read(&t, Affine::IDENTITY);
            assert!((held.path_spacing - spacing).abs() > 0.01, "{what}: a whole number moves it: {}", held.path_spacing);
            let (read, _) = saved(&t, Appearance::default());
            let [NodeKind::Text(read)] = read.iter().map(|n| &n.kind).collect::<Vec<_>>()[..] else { panic!("{what}: type: {read:?}") };
            let read = read.path_spacing * read.xf.determinant().abs().sqrt();
            assert!((read - held.path_spacing * scale).abs() < 1e-3, "{what}: {read} for {}", held.path_spacing);
            let (read, outlined) = saved(&t, dashed.clone());
            assert_eq!(live(&read), !outlined, "{what}: {read:?}");
            assert_eq!(read.iter().any(|n| matches!(n.kind, NodeKind::Text(_))), !outlined, "{what}: {read:?}");
            // Inside the tight curve, the letters after the first are read about half a point further
            // along it, a third of the stroke's width.
            assert!(outlined || !inside, "{what}: compared at the spacing it is read with");
            let (read, outlined) = saved(&held, dashed.clone());
            assert!(live(&read) && !outlined, "{what}, at the spacing it is read with: {read:?}");
        }
    }

    /// The path segments of area type's frame count towards the text limit with its text, and so do the
    /// elements of its text object's path; point type counts its text alone.
    #[test]
    fn the_frame_of_area_type_counts_towards_the_text_limit() {
        let point = TextObject::point(craft_geom::Point::ZERO, "Hi", CharStyle::default());
        let mut area = point.clone();
        let frame = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 40.0, 20.0));
        (area.kind, area.xf) = (TextKind::Area { frame }, Affine::IDENTITY);
        // "Hi" and its last `\r`; the frame's four segments, and its text object's path: a move, four
        // segments and a close.
        for (what, t, size) in [("point type", &point, 3), ("area type", &area, 3 + 4 + 6)] {
            for (left, held) in [(size - 1, false), (size, true)] {
                let mut doc = TextDoc { text_bytes: crate::import::MAX_TEXT - left, ..TextDoc::default() };
                assert_eq!(doc.add(t, Affine::IDENTITY).is_some(), held, "{what}, room for {left}");
                assert_eq!(doc.stories.len(), usize::from(held), "{what}, room for {left}");
            }
        }
    }

    /// A style's font resolved through [`ResolvedFonts`], the first time and again, is the font
    /// record and the check [`font_name`] and [`font_kept`] give for it: static and variable fonts,
    /// a version of their own, Variable Font settings within and outside the axis's range, not a
    /// number, +0 and -0, an axis the font doesn't have, and a family that isn't installed. A font
    /// resolved before the font database last changed is resolved again.
    #[test]
    fn resolved_fonts_are_the_fonts_resolved_for_each_run() {
        use vectorcraft_text::test_fonts::{VARIABLE_FAMILY, variable_font};
        vectorcraft_text::FontDb::global().add_font(variable_font().unwrap());
        let font = |family: &str, style: &str, version: Option<&str>, axes: &[(&str, f64)]| CharStyle {
            font_family: family.into(),
            font_style: style.into(),
            font_version: version.map(str::to_owned),
            font_axes: axes.iter().map(|(t, v)| (t.to_string(), *v)).collect(),
            ..CharStyle::default()
        };
        let styles = [
            CharStyle::default(),
            font("Source Sans 3", "Bold", None, &[]),
            font("Inter", "Medium", None, &[]),
            font(VARIABLE_FAMILY, "Regular", None, &[]),
            font(VARIABLE_FAMILY, "Bold", Some("Version 1.000"), &[]),
            font(VARIABLE_FAMILY, "Bold", None, &[("wght", 650.0)]),
            font(VARIABLE_FAMILY, "Bold", None, &[("wght", 900.0)]),
            font(VARIABLE_FAMILY, "Bold", None, &[("wght", f64::NAN)]),
            font(VARIABLE_FAMILY, "Bold", None, &[("wght", 0.0)]),
            font(VARIABLE_FAMILY, "Bold", None, &[("wght", -0.0)]),
            font(VARIABLE_FAMILY, "Bold", None, &[("wdth", 80.0), ("wght", 500.0)]),
            font("No Such Family", "Bold", None, &[]),
            font("No Such Family", "", Some("2.0"), &[]),
        ];
        let mut fonts = ResolvedFonts::default();
        for round in ["first", "again"] {
            for st in &styles {
                assert_eq!(fonts.record(st), &font_name(st), "{round}: {st:?}");
                assert_eq!(fonts.kept(st), font_kept(st), "{round}: {st:?}");
            }
        }
        assert_eq!(fonts.0.len(), styles.len(), "each style's font fields are a key of their own");
        // What was resolved before the font database last changed is resolved again.
        let stale = vectorcraft_text::FontDb::global().generation().wrapping_sub(1);
        let wrong = FontRecord { name: "Wrong".into(), truetype: false, design: vec![], version: String::new() };
        for st in &styles {
            let held = fonts.0.entry(FontKey::of(st)).or_default();
            (held.record, held.kept) = (Some((stale, wrong.clone())), Some((stale, !font_kept(st))));
            assert_eq!(fonts.record(st), &font_name(st), "{st:?}");
            assert_eq!(fonts.kept(st), font_kept(st), "{st:?}");
        }
    }

    /// Area type in a frame of its own, for the frames of a thread.
    fn area(x: f64, runs: Vec<TextRun>, para: ParaStyle) -> TextObject {
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 90.0, 90.0)) };
        t.runs = runs;
        t.set_all_paras(para);
        t
    }

    /// The document of `frames` threaded in order, and the thread.
    fn threaded(frames: Vec<TextObject>) -> (Document, Vec<NodeId>) {
        let mut doc = Document::new(400.0, 200.0);
        let layer = doc.layers[0].id;
        let mut ids = vec![];
        for t in frames {
            let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
            ids.push(n.id);
            doc.insert(Some(layer), usize::MAX, n).unwrap();
        }
        doc.text_threads.push(ids.clone());
        (doc, ids)
    }

    /// Whether the thread `ids` of `doc`, whose frames have no appearance of their own, is written.
    fn add_thread(w: &mut TextDoc, doc: &Document, ids: &[NodeId]) -> bool {
        let members = ids.iter().map(|id| doc.node(*id)).collect();
        w.thread(ids, members, &HashMap::<NodeId, ()>::new(), Affine::IDENTITY, &|_| true, &HashSet::new())
    }

    /// Writes the thread `ids` of `doc`, and whether it is reported to lose attributes of its type.
    fn write_thread(w: &mut TextDoc, doc: &Document, ids: &[NodeId]) -> bool {
        assert!(add_thread(w, doc, ids), "written as a story");
        assert_eq!(w.threaded(ids[0]), Some((0, 0)), "the first story, its first frame");
        w.take_lost()
    }

    /// Writes the thread `ids` of `doc`, its frames in `styled` with an art style; the story and frame
    /// of its first frame, `None` when it isn't written as one story.
    fn place_thread(w: &mut TextDoc, doc: &Document, ids: &[NodeId], styled: &HashMap<NodeId, String>) -> Option<(usize, usize)> {
        let members = ids.iter().map(|id| doc.node(*id)).collect();
        let written = w.thread(ids, members, styled, Affine::IDENTITY, &|_| true, &HashSet::new());
        assert_eq!(w.threaded(ids[0]).is_some(), written);
        w.threaded(ids[0])
    }

    /// A thread with a frame that has a stroke of its own is written only with all the attributes of
    /// its story, which the frame's drawn look shows, and keeps them when a later story takes the
    /// room; without room for them nothing of it is left behind.
    #[test]
    fn a_thread_with_a_styled_frame_keeps_its_options_or_isnt_written() {
        let run = |text: &str| vec![TextRun::new(text, CharStyle { kerning: Some(-40.0), ..CharStyle::default() })];
        let (mut doc, ids) = threaded(vec![area(0.0, run("One "), ParaStyle::default()), area(100.0, run("two"), ParaStyle::default())]);
        let stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        doc.node_mut(ids[1]).unwrap().appearance.items = vec![vectorcraft_doc::AppearanceItem::Stroke(stroke)];
        let styled = HashMap::from([(ids[1], "Style".to_owned())]);
        assert_eq!(place_thread(&mut TextDoc::default(), &doc, &ids, &HashMap::new()), None, "no style holds the stroke");

        let mut whole = TextDoc::default();
        assert_eq!(place_thread(&mut whole, &doc, &ids, &styled), Some((0, 0)));
        assert!(!whole.take_lost());
        assert!(story_text(&whole, 0).contains(" /8 <<"));
        // The room its options take isn't there for a story after it.
        assert_eq!(whole.options, (0, 0));
        assert!(whole.kept.contains(&0));

        let room = crate::import::MAX_TEXT_VALUES - RESERVE_VALUES - whole.doc_values;
        let mut full = TextDoc { doc_values: room + 1, ..TextDoc::default() };
        assert_eq!(place_thread(&mut full, &doc, &ids, &styled), None, "no room for its kerning");
        assert_eq!((full.doc_values, full.stories.len(), full.frames.len(), full.text_bytes, full.take_lost()), (room + 1, 0, 0, 0, false));
        let mut exact = TextDoc { doc_values: room, ..TextDoc::default() };
        assert_eq!(place_thread(&mut exact, &doc, &ids, &styled), Some((0, 0)));
    }

    /// Type with more runs of manual kerning than the reader reads of a story is written as a story
    /// and reported, in one object and in a thread each of whose frames has fewer; type at the limit
    /// isn't reported. The runs have no fill, which keeps the story within the bytes the reader reads.
    /// Kerning that isn't a number is reported.
    #[test]
    fn kerning_past_the_runs_the_reader_reads_is_reported() {
        use crate::import::MAX_KERN_RUNS;
        // Runs `range` of a story, no two neighbors kerned alike.
        let kerned = |range: std::ops::Range<usize>| -> Vec<TextRun> {
            let k = |i: usize| if i.is_multiple_of(2) { 1.0 } else { 2.0 };
            range.map(|i| TextRun::new("a", CharStyle { fill: Paint::None, kerning: Some(k(i)), ..CharStyle::default() })).collect()
        };
        for (n, past) in [(MAX_KERN_RUNS, false), (MAX_KERN_RUNS + 1, true)] {
            let mut one = TextObject::point(Point::ZERO, "", CharStyle::default());
            one.runs = kerned(0..n);
            let mut w = TextDoc::default();
            assert_eq!(w.add(&one, Affine::IDENTITY), Some(0), "{n} runs are written as a story");
            assert_eq!((w.take_lost(), w.loses(&one)), (false, past), "{n} runs");
            let half = MAX_KERN_RUNS / 2;
            let frames = [area(0.0, kerned(0..half), ParaStyle::default()), area(100.0, kerned(half..n), ParaStyle::default())];
            assert_eq!([w.loses(&frames[0]), w.loses(&frames[1])], [false; 2], "{n} runs: each frame alone");
            let (doc, ids) = threaded(frames.into());
            assert_eq!(write_thread(&mut TextDoc::default(), &doc, &ids), past, "{n} runs in a thread");
        }
        let unreadable = CharStyle { kerning: Some(f64::NAN), ..CharStyle::default() };
        assert_eq!(held_kerning(&unreadable), None);
        assert!(TextDoc::default().loses(&TextObject::point(Point::ZERO, "a", unreadable)));
    }

    /// The tab stops of a story count toward the document's most ([`MAX_DOC_TABS`]) only while the
    /// story is in it: one that doesn't fit, or is taken back, gives its stops back. A thread that
    /// would pass the most is written without its stops and reported, and one that just reaches it
    /// keeps them.
    #[test]
    fn the_documents_tab_stops_are_those_of_the_stories_in_it() {
        let stop = |position: f64| TabStop { position, align: TabAlign::Left, leader: String::new(), align_on: '.' };
        let tabbed = ParaStyle { tabs: vec![stop(10.0), stop(20.0)], ..ParaStyle::default() };
        let mut t = TextObject::point(Point::ZERO, "a\tb", CharStyle::default());
        t.set_all_paras(tabbed.clone());
        let mut w = TextDoc::default();
        assert_eq!(w.add(&t, Affine::IDENTITY), Some(0));
        let mark = w.written();
        assert_eq!((w.add(&t, Affine::IDENTITY), w.tab_stops), (Some(1), 4));
        w.take_back(mark);
        assert_eq!((w.stories.len(), w.tab_stops), (1, 2), "taken back");
        // A document with no bytes left, and one with no room for the stops either.
        for stops in [2, MAX_DOC_TABS] {
            let mut full = TextDoc { doc_bytes: crate::import::MAX_TEXT_DOCUMENT, tab_stops: stops, ..TextDoc::default() };
            assert_eq!((full.add(&t, Affine::IDENTITY), full.tab_stops, full.take_lost()), (None, stops, false), "not written");
        }
        let run = |text: &str| vec![TextRun::new(text, CharStyle::default())];
        let (doc, ids) = threaded(vec![area(0.0, run("a\tb "), tabbed.clone()), area(100.0, run("c"), tabbed)]);
        for (before, stops, lost) in [(MAX_DOC_TABS - 2, MAX_DOC_TABS, false), (MAX_DOC_TABS - 1, MAX_DOC_TABS - 1, true)] {
            let mut w = TextDoc { tab_stops: before, ..TextDoc::default() };
            assert_eq!((write_thread(&mut w, &doc, &ids), w.tab_stops), (lost, stops), "{before} stops before the thread");
            let mut story = vec![];
            w.stories[0].write(&mut story);
            assert_eq!(String::from_utf8_lossy(&story).contains(" /30 "), !lost, "{before} stops before the thread");
        }
    }

    /// Story `i` of `w` as the text document holds it.
    fn story_text(w: &TextDoc, i: usize) -> String {
        let mut out = vec![];
        w.written_story(i, &w.stories[i]).write(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    /// The stops of a paragraph style are looked at once for all the paragraphs that share it, and
    /// not at all past the paragraph that passes the most a document holds ([`MAX_DOC_TABS`]).
    #[test]
    fn tab_stops_are_looked_at_once_a_style_and_only_up_to_the_documents_most() {
        use crate::import::MAX_TABS;
        let stops = |n: usize| (0..n).map(|i| TabStop { position: i as f64, align: TabAlign::Left, leader: String::new(), align_on: '.' }).collect();
        let lines = |n: usize| TextObject::point(Point::ZERO, &vec!["a"; n].join("\n"), CharStyle::default());
        // Whether the story loses its stops, the stops the document then has, and the lists looked at.
        let written = |t: &TextObject| {
            let mut w = TextDoc::default();
            TAB_LISTS.set(0);
            assert_eq!(w.add(t, Affine::IDENTITY), Some(0));
            let looked_at = TAB_LISTS.get();
            let lost = w.take_lost();
            assert_eq!(story_text(&w, 0).contains(" /30 "), !lost);
            (lost, w.tab_stops, looked_at)
        };
        let mut shared = lines(1000);
        shared.set_all_paras(ParaStyle { tabs: stops(3), ..ParaStyle::default() });
        assert_eq!(written(&shared), (false, 3000, 1));
        TAB_LISTS.set(0);
        assert_eq!((TextDoc::default().loses(&shared), TAB_LISTS.get()), (false, 1));
        shared.set_all_paras(ParaStyle { tabs: stops(MAX_TABS), ..ParaStyle::default() });
        assert_eq!(written(&shared), (true, 0, 1));
        // Each paragraph in a style of its own.
        let mut own = lines(MAX_DOC_TABS / MAX_TABS + 50);
        let styles = (0..own.paragraph_count()).map(|i| ParaStyle { tabs: stops(MAX_TABS), space_after: i as f64, ..ParaStyle::default() });
        own.set_paragraph_styles(styles.collect());
        assert_eq!(written(&own), (true, 0, MAX_DOC_TABS / MAX_TABS + 1));
    }

    /// Inherited stops count toward the reader's story limit. The first paragraph's own stops are
    /// written and counted toward the document budget even when the story exceeds the reader's limit.
    #[test]
    fn stops_of_a_paragraph_style_count_only_toward_what_the_reader_takes_of_a_story() {
        use vectorcraft_doc::TextStyleDef;
        let stops = |n: usize| -> Vec<TabStop> {
            (0..n).map(|i| TabStop { position: i as f64 + 1.0, align: TabAlign::Left, leader: String::new(), align_on: '.' }).collect()
        };
        let styled = |n: usize| ParaStyle { style_name: Some("Body".into()), tabs: stops(n), ..ParaStyle::default() };
        let (in_style, own) = (100, 3);
        let mut doc = Document::new(400.0, 200.0);
        let attrs = serde_json::json!({"tabs": stops(in_style)});
        doc.para_styles = vec![TextStyleDef::new("Body", attrs.as_object().unwrap().clone())].into();
        // Whether any stops are lost and how many stops count toward the document budget.
        let written = |paragraphs: usize| {
            let mut t = TextObject::point(Point::ZERO, &vec!["a"; paragraphs].join("\n"), CharStyle::default());
            let mut paras = vec![styled(in_style); paragraphs];
            paras[0] = styled(own);
            t.set_paragraph_styles(paras);
            let mut w = TextDoc::for_document(&doc);
            w.set_para_styles(&doc, 1.0);
            w.set_char_styles(&doc);
            assert_eq!(w.add(&t, Affine::IDENTITY), Some(0), "{paragraphs}");
            assert_eq!(story_text(&w, 0).matches(" /30 ").count(), 1, "{paragraphs}");
            (w.take_lost(), w.tab_stops)
        };
        let past_document = MAX_DOC_TABS / in_style + 2;
        assert_eq!(written(past_document), (false, own));
        let past_reader = crate::import::MAX_STORY_TABS / in_style + 2;
        assert_eq!(written(past_reader), (true, own));
        assert_eq!(written(past_reader - 2), (false, own));
    }

    /// A story the text document has no room for with its kerning, language, tab stops, hyphenation
    /// options, justification options and Mojikumi set is written without them and reported, in one
    /// object and in a thread. One that just fits keeps them, and one that doesn't fit without them
    /// isn't written.
    #[test]
    fn a_story_without_room_for_its_options_is_written_without_them() {
        let para = ParaStyle {
            tabs: vec![TabStop { position: 30.0, align: TabAlign::Right, leader: String::new(), align_on: '.' }],
            hyphenation: HyphenationOptions { hyphen_limit: 2, ..HyphenationOptions::default() },
            justification: JustificationOptions { auto_leading: 150.0, ..JustificationOptions::default() },
            mojikumi: Mojikumi::BetaGumi,
            ..ParaStyle::default()
        };
        let kerned = CharStyle { kerning: Some(-40.0), language: Some("fr".into()), ..CharStyle::default() };
        let runs = vec![TextRun::new("AV\tb", kerned), TextRun::new("c", CharStyle { kerning: Some(0.0), ..CharStyle::default() })];
        let with_room = |room: usize| TextDoc { doc_values: crate::import::MAX_TEXT_VALUES - RESERVE_VALUES - room, ..TextDoc::default() };
        let frames = [area(0.0, runs.clone(), para.clone()), area(100.0, runs, para)];
        let bare = frames.each_ref().map(without_options);
        assert!(!TextDoc::default().loses(&frames[0]), "the text document holds the options");
        for thread in [false, true] {
            let label = if thread { "a thread" } else { "one object" };
            // Whether the first of `frames`, or the thread of both, is written.
            let write = |w: &mut TextDoc, frames: &[TextObject; 2]| {
                if !thread {
                    return w.add(&frames[0], Affine::IDENTITY).is_some();
                }
                let (doc, ids) = threaded(frames.to_vec());
                add_thread(w, &doc, &ids)
            };
            let alone = |frames: &[TextObject; 2]| {
                let mut w = TextDoc::default();
                assert!(write(&mut w, frames), "{label}");
                (w.doc_values, story_text(&w, 0))
            };
            let ((full, whole_story), (least, bare_story)) = (alone(&frames), alone(&bare));
            assert!(least < full, "{label}: {least} {full}");
            let keys = [
                (" /8 <<", true),
                (" /38 ", true),
                (" /13 2", true),
                (" /17 [", true),
                (" /20 6", true),
                (" /28 ", true),
                (" /30 ", true),
                (" /11 0", false),
            ];
            for (key, held) in keys {
                assert!(whole_story.contains(key), "{label}: {key} {whole_story}");
                assert_eq!(bare_story.contains(key), !held, "{label}: {key} {bare_story}");
            }
            for (room, lost, story) in [(full, false, &whole_story), (full - 1, true, &bare_story), (least, true, &bare_story)] {
                let mut w = with_room(room);
                assert!(write(&mut w, &frames), "{label}: room for {room}");
                assert_eq!((w.take_lost(), &story_text(&w, 0)), (lost, story), "{label}: room for {room}");
                assert_eq!((w.stories.len(), w.tab_stops > 0), (1, !lost), "{label}: room for {room}");
            }
            let mut w = with_room(least - 1);
            assert!(!write(&mut w, &frames), "{label}: no room");
            assert_eq!((w.take_lost(), w.stories.len(), w.frames.len(), w.tab_stops, w.text_bytes), (false, 0, 0, 0, 0), "{label}: no room");
        }
    }

    /// The document lists the Mojikumi sets when a story it holds names one, not when the only story
    /// with a set has lost it to make room for another.
    #[test]
    fn mojikumi_sets_are_listed_only_where_a_written_story_names_one() {
        let set = ParaStyle { mojikumi: Mojikumi::BetaGumi, ..ParaStyle::default() };
        let mut w = TextDoc::default();
        assert_eq!(w.add(&area(0.0, vec![TextRun::new("a", CharStyle::default())], set), Affine::IDENTITY), Some(0));
        let listed = |w: &TextDoc| {
            let stories: Vec<V> = w.stories.iter().enumerate().map(|(i, story)| w.written_story(i, story)).collect();
            match w.resources(&stories).get(&[3, 0]) {
                Some(V::List(sets)) => sets.len(),
                _ => panic!("the resources have a list of Mojikumi sets"),
            }
        };
        assert_eq!((listed(&w), story_text(&w, 0).contains(" /28 6 ")), (7, true));
        w.options_dropped = true;
        assert_eq!((listed(&w), story_text(&w, 0).contains(" /28 ")), (0, false));
        w.kept.insert(0);
        assert_eq!((listed(&w), story_text(&w, 0).contains(" /28 6 ")), (7, true));
    }

    /// The frames of a thread with Dynamic Text (Block) on are written with their word gaps as the
    /// word spacing of their paragraphs. A paragraph split between two frames of different gaps keeps
    /// the first's, which is reported.
    #[test]
    fn a_threads_block_frames_are_written_with_their_word_gaps() {
        let block = |x: f64, text: &str, word_gap: f64| {
            let mut t = area(x, vec![TextRun::new(text, CharStyle::default())], ParaStyle::default());
            (t.dynamic_text, t.area.word_gap) = (true, word_gap);
            t
        };
        for (first, lost, spacings) in [("One two\n", false, ["[ 0.8 2.0 2.0 ]", "[ 0.8 3.0 3.0 ]"]), ("One two ", true, ["[ 0.8 2.0 2.0 ]"; 2])] {
            let (doc, ids) = threaded(vec![block(0.0, first, 200.0), block(100.0, "three four", 300.0)]);
            let mut w = TextDoc::default();
            assert_eq!(write_thread(&mut w, &doc, &ids), lost, "{first:?}");
            let story = story_text(&w, 0);
            let written: Vec<&str> = story.split(" /17 ").skip(1).filter_map(|s| s.split_inclusive(']').next()).collect();
            let want = if lost { &spacings[..1] } else { &spacings[..] };
            assert_eq!(written, want, "{first:?}: {story}");
        }
    }

    /// Type that the text document has no room for, even without options of its own, is written when
    /// the stories before it can lose theirs for it: they are then as they are written without them,
    /// and so are the bytes and values counted. Type after it is written without its options. When that
    /// type is taken back, or the room wouldn't do either, the stories keep theirs.
    #[test]
    fn stories_lose_their_options_to_make_room_for_another() {
        let para = ParaStyle {
            tabs: vec![TabStop { position: 30.0, align: TabAlign::Right, leader: String::new(), align_on: '.' }],
            hyphenation: HyphenationOptions { hyphen_limit: 2, ..HyphenationOptions::default() },
            justification: JustificationOptions { auto_leading: 150.0, ..JustificationOptions::default() },
            mojikumi: Mojikumi::BetaGumi,
            ..ParaStyle::default()
        };
        let kerned = CharStyle { kerning: Some(-40.0), language: Some("fr".into()), ..CharStyle::default() };
        let first = area(0.0, vec![TextRun::new("AV\tb\nc", kerned)], para);
        // Block's word gap is not an option: it stays.
        let mut block = first.clone();
        (block.dynamic_text, block.area.word_gap) = (true, 50.0);
        // Runs enough to take more room than the options of the story before.
        let mut plain = TextObject::point(Point::ZERO, "", CharStyle::default());
        plain.runs = (0..20).map(|i| TextRun::new("d", CharStyle { size: 10.0 + f64::from(i), ..CharStyle::default() })).collect();
        // A document with the type `texts` alone.
        let alone = |texts: &[&TextObject]| {
            let mut w = TextDoc::default();
            for (i, t) in texts.iter().enumerate() {
                assert_eq!(w.add(t, Affine::IDENTITY), Some(i));
            }
            w
        };
        let stories = |w: &TextDoc| (0..w.stories.len()).map(|i| story_text(w, i)).collect::<Vec<_>>();
        for first in [first, block] {
            let bare = without_options(&block_spaced(&first));
            let (whole, least) = (alone(&[&first, &plain]), alone(&[&bare, &plain]));
            assert!(least.doc_values < whole.doc_values, "{} {}", least.doc_values, whole.doc_values);
            let with_room = |room: usize| TextDoc { doc_values: crate::import::MAX_TEXT_VALUES - RESERVE_VALUES - room, ..TextDoc::default() };
            let own = alone(&[&first]);
            assert!(own.doc_values < least.doc_values, "the first story alone fits with its options");
            let mut w = with_room(least.doc_values - 1);
            assert_eq!((w.add(&first, Affine::IDENTITY), w.add(&plain, Affine::IDENTITY)), (Some(0), None));
            assert_eq!((w.take_lost(), w.options_dropped(), stories(&w)), (false, false, stories(&own)));
            for room in [whole.doc_values - 1, least.doc_values] {
                let mut w = with_room(room);
                let before = w.doc_values;
                assert_eq!((w.add(&first, Affine::IDENTITY), w.take_lost(), w.tab_stops), (Some(0), false, 2));
                let mark = w.written();
                assert_eq!((w.add(&plain, Affine::IDENTITY), w.options_dropped(), w.tab_stops), (Some(1), true, 0));
                assert_eq!(stories(&w), stories(&least));
                assert_eq!((w.doc_bytes, w.doc_values - before), (least.doc_bytes, least.doc_values));
                w.doc_values = 0;
                assert_eq!((w.add(&first, Affine::IDENTITY), w.take_lost(), w.tab_stops), (Some(2), true, 0), "type after it");
                w.take_back(mark);
                assert_eq!((w.options_dropped(), stories(&w)), (false, stories(&own)));
                assert_eq!((w.doc_bytes, w.doc_values - before, w.tab_stops), (own.doc_bytes, own.doc_values, own.tab_stops));
            }
        }
    }

    /// A story that keeps its options (type written with an art style) has them when the story beside it
    /// loses its own to make room for another, and doesn't make room itself. Taken back, it is
    /// forgotten: the story that takes its place loses its options.
    #[test]
    fn a_story_that_keeps_its_options_has_them_when_another_loses_its_own() {
        let tabs = vec![TabStop { position: 30.0, align: TabAlign::Right, leader: String::new(), align_on: '.' }];
        let kerned = CharStyle { kerning: Some(-40.0), language: Some("fr".into()), ..CharStyle::default() };
        let first = area(0.0, vec![TextRun::new("AV\tb", kerned)], ParaStyle { tabs, ..ParaStyle::default() });
        let bare = without_options(&first);
        // Runs enough to take more room than the options of the stories before.
        let mut plain = TextObject::point(Point::ZERO, "", CharStyle::default());
        plain.runs = (0..40).map(|i| TextRun::new("d", CharStyle { size: 10.0 + f64::from(i), ..CharStyle::default() })).collect();
        // `texts` written in a document with room for `room` values, `kept` of them keeping their options.
        let write = |room: usize, kept: usize, texts: &[&TextObject]| {
            let mut w = TextDoc { doc_values: crate::import::MAX_TEXT_VALUES - RESERVE_VALUES - room, ..TextDoc::default() };
            let mut added = vec![];
            for (i, t) in texts.iter().enumerate() {
                let mark = w.written();
                added.push(w.add(t, Affine::IDENTITY));
                if i < kept {
                    w.keep_options(i, mark);
                }
            }
            (w, added)
        };
        let values = |texts: &[&TextObject]| {
            let mut w = TextDoc::default();
            for t in texts {
                assert!(w.add(t, Affine::IDENTITY).is_some());
            }
            w.doc_values
        };
        let least = values(&[&first, &bare, &plain]);
        assert!(least < values(&[&first, &first, &plain]));
        let whole = story_text(&write(least, 0, &[&first]).0, 0);
        let (w, added) = write(least, 1, &[&first, &first, &plain]);
        assert_eq!((added, w.options_dropped(), w.tab_stops), (vec![Some(0), Some(1), Some(2)], true, 1));
        assert_eq!(story_text(&w, 0), whole);
        assert!(!story_text(&w, 1).contains(" /30 ") && !story_text(&w, 1).contains(" /8 <<"), "{}", story_text(&w, 1));
        assert_eq!(w.doc_values, crate::import::MAX_TEXT_VALUES - RESERVE_VALUES);
        // Without options to lose, there is no room for the last.
        let (w, added) = write(least, 2, &[&first, &first, &plain]);
        assert_eq!((added, w.options_dropped(), w.tab_stops), (vec![Some(0), Some(1), None], false, 2));

        let mut w = write(values(&[&bare, &plain]), 0, &[]).0;
        let mark = w.written();
        assert_eq!(w.add(&first, Affine::IDENTITY), Some(0));
        w.keep_options(0, mark);
        w.take_back(mark);
        assert_eq!((w.add(&first, Affine::IDENTITY), w.add(&plain, Affine::IDENTITY)), (Some(0), Some(1)));
        assert_eq!((w.options_dropped(), w.tab_stops), (true, 0));
        assert!(!story_text(&w, 0).contains(" /30 "), "{}", story_text(&w, 0));

        // The type of an opacity mask is added with its options, which it keeps, or not at all.
        let mut w = write(least, 0, &[]).0;
        assert_eq!((w.add_whole(&first, Affine::IDENTITY), w.add(&first, Affine::IDENTITY)), (Some(0), Some(1)));
        assert_eq!((w.add(&plain, Affine::IDENTITY), w.options_dropped(), w.tab_stops), (Some(2), true, 1));
        assert_eq!(story_text(&w, 0), whole);
        let mut w = write(values(&[&first]) - 1, 0, &[]).0;
        let empty = (w.doc_bytes, w.doc_values, w.tab_stops);
        assert_eq!((w.add_whole(&first, Affine::IDENTITY), w.take_lost(), w.stories.len()), (None, false, 0));
        assert_eq!((w.doc_bytes, w.doc_values, w.tab_stops), empty);
        assert_eq!((w.add(&first, Affine::IDENTITY), w.take_lost()), (Some(0), true), "it fits without them");
    }

    /// Type in styles with a language, justification and hyphenation options and tab stops loses its own
    /// to the room of the text document, not the default values it has over its styles': without those
    /// it would have the styles'. A paragraph and a run with their styles' write none either way.
    #[test]
    fn type_without_room_for_its_options_keeps_the_defaults_over_its_styles() {
        use serde_json::json;
        use vectorcraft_doc::TextStyleDef;
        let stop = |position: f64| TabStop { position, align: TabAlign::Right, leader: String::new(), align_on: '.' };
        let set = ParaStyle {
            style_name: Some("Body".into()),
            tabs: vec![stop(30.0)],
            hyphenation: HyphenationOptions { words_longer_than: 8, after_first: 2, ..HyphenationOptions::default() },
            justification: JustificationOptions { auto_leading: 150.0, ..JustificationOptions::default() },
            ..ParaStyle::default()
        };
        let own = ParaStyle {
            tabs: vec![stop(40.0)],
            hyphenation: HyphenationOptions { words_longer_than: 9, ..HyphenationOptions::default() },
            justification: JustificationOptions { auto_leading: 175.0, ..JustificationOptions::default() },
            ..set.clone()
        };
        let plain = ParaStyle { style_name: set.style_name.clone(), ..ParaStyle::default() };
        let def = |attrs: serde_json::Value| vec![TextStyleDef::new("Body", attrs.as_object().unwrap().clone())];
        let mut doc = Document::new(400.0, 200.0);
        doc.char_styles = def(json!({"language": "de"})).into();
        doc.para_styles = def(json!({"tabs": set.tabs, "hyphenation": set.hyphenation, "justification": set.justification})).into();
        let styled = || {
            let mut w = TextDoc::for_document(&doc);
            w.set_para_styles(&doc, 1.0);
            w.set_char_styles(&doc);
            w
        };
        let run = |text: &str, language: Option<&str>| {
            TextRun::new(text, CharStyle { style_name: Some("Body".into()), language: language.map(Into::into), ..CharStyle::default() })
        };
        let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
        t.runs = vec![run("a\n", Some("de")), run("b\n", None), run("c", Some("fr"))];
        t.set_paragraph_styles(vec![set.clone(), plain, own]);
        // The story, whether it is reported and the values it takes, with room for `room` values.
        let write = |room: Option<usize>| {
            let mut w = styled();
            if let Some(room) = room {
                w.doc_values = crate::import::MAX_TEXT_VALUES - RESERVE_VALUES - room;
            }
            let before = w.doc_values;
            assert_eq!(w.add(&t, Affine::IDENTITY), Some(0), "{room:?}");
            (story_text(&w, 0), w.take_lost(), w.doc_values - before)
        };
        // The defaults of the second paragraph and run, then what the third ones have of their own.
        let defaults = ["/38 0 ", "/7 1.2 ", "/10 5 ", "/30 << /0 [ ] >>"];
        let others = ["/38 2 ", "/7 1.75 ", "/10 9 ", "/0 40.0 "];
        let counts = |story: &str| (defaults.map(|k| story.matches(k).count()), others.map(|k| story.matches(k).count()));
        let (whole, lost, full) = write(None);
        assert_eq!((counts(&whole), lost), (([1; 4], [1; 4]), false), "{whole}");
        let (bare, lost, least) = write(Some(full - 1));
        assert!(least < full, "{least} {full}");
        assert_eq!((counts(&bare), lost), (([1; 4], [0; 4]), true), "{bare}");
        // The third paragraph has all of its style's hyphenation options, not the default it had for one.
        assert_eq!([&whole, &bare].map(|story| story.matches("/11 3 ").count()), [2, 1], "{bare}");
        // The same when it loses them to later type. Type with its styles' options has none to lose.
        let mut w = styled();
        assert_eq!(w.add(&t, Affine::IDENTITY), Some(0));
        w.options_dropped = true;
        assert_eq!(story_text(&w, 0), bare);
        let mut linked = TextObject::point(Point::ZERO, "", CharStyle::default());
        linked.runs = vec![run("a", Some("de"))];
        linked.set_all_paras(set);
        assert_eq!((w.add(&linked, Affine::IDENTITY), w.take_lost()), (Some(1), false));
        assert_eq!((w.add(&t, Affine::IDENTITY), w.take_lost()), (Some(2), true));
    }

    /// A paragraph style without tab stops of its own counts with all of Normal's, as the reader counts
    /// it, and loses nothing of them, also where their positions are past those read at the style's
    /// scale: on a large canvas a style can be at the document's size and Normal at the canvas's.
    #[test]
    fn styles_with_normals_tab_stops_count_them_at_another_scale() {
        use crate::import::{MAX_PARA_STYLE_TABS, MAX_TAB_POSITION, MAX_TABS, NORMAL_PARA_STYLE};
        use serde_json::json;
        use vectorcraft_doc::TextStyleDef;
        let def = |name: &str, attrs: serde_json::Value| TextStyleDef::new(name, attrs.as_object().unwrap().clone());
        let stop = |i: usize| TabStop { position: 2.0 * MAX_TAB_POSITION + i as f64, align: TabAlign::Left, leader: String::new(), align_on: '.' };
        let stops: Vec<TabStop> = (0..MAX_TABS).map(stop).collect();
        assert_eq!([10.0, 1.0].map(|scale| held_tabs(&stops, scale).len()), [MAX_TABS, 0]);
        // Normal's stops and those of the named styles but the last fill the reader's number.
        let names: Vec<String> = (0..MAX_PARA_STYLE_TABS / MAX_TABS).map(|i| format!("S{i}")).collect();
        let hyphenation = HyphenationOptions { zone: 2000.0, ..HyphenationOptions::default() };
        let mut defs = vec![def(NORMAL_PARA_STYLE, json!({"tabs": stops, "hyphenation": hyphenation}))];
        defs.extend(names.iter().map(|name| def(name, json!({"left_indent": 5.0}))));
        defs.push(def("No tabs", json!({"tabs": []})));
        let of = |defs: &[TextStyleDef]| ParaSheets::of(defs, |name| if name == NORMAL_PARA_STYLE { 10.0 } else { 1.0 }, |_| true).0;
        // Within the number nothing is lost: what a style doesn't set is Normal's, held at its scale.
        let within = of(&defs[..names.len()]);
        assert_eq!((within.holds(&names[names.len() - 2]), within.lost), (true, false));
        let own = of(&[def(NORMAL_PARA_STYLE, json!({})), def("Zone", json!({"hyphenation": hyphenation}))]);
        assert_eq!((own.holds("Zone"), own.lost), (true, true), "a zone past those read at the style's own scale");
        let sheets = of(&defs);
        let left_out: Vec<&str> = defs[1..].iter().map(|d| d.name.as_str()).filter(|name| !sheets.holds(name)).collect();
        assert_eq!((left_out, sheets.lost), (vec![names[names.len() - 1].as_str()], true));
    }

    /// Type in no style keeps the values it shares with the Normal styles, and the defaults it has over
    /// theirs, without a loss, where the stories are written without their options.
    #[test]
    fn unstyled_type_without_its_options_keeps_what_the_normal_styles_give() {
        use serde_json::json;
        use vectorcraft_doc::TextStyleDef;
        let def = |name: &str, attrs: serde_json::Value| vec![TextStyleDef::new(name, attrs.as_object().unwrap().clone())];
        let normal = HyphenationOptions { words_longer_than: 8, after_first: 2, ..HyphenationOptions::default() };
        let mut doc = Document::new(400.0, 200.0);
        doc.char_styles = def(crate::import::NORMAL_CHAR_STYLE, json!({"language": "de"})).into();
        doc.para_styles = def(crate::import::NORMAL_PARA_STYLE, json!({"hyphenation": normal})).into();
        let german = CharStyle { language: Some("de".into()), ..CharStyle::default() };
        for (words, lost) in [(8, false), (9, true)] {
            let mut w = TextDoc::for_document(&doc);
            w.set_para_styles(&doc, 1.0);
            w.set_char_styles(&doc);
            w.options_dropped = true;
            let mut t = TextObject::point(Point::ZERO, "a", german.clone());
            let hyphenation = HyphenationOptions { words_longer_than: words, ..HyphenationOptions::default() };
            t.set_all_paras(ParaStyle { hyphenation, ..ParaStyle::default() });
            assert_eq!((w.add(&t, Affine::IDENTITY), w.take_lost()), (Some(0), lost), "{words}");
            let story = story_text(&w, 0);
            assert_eq!(["/38 4 ", "/11 3 "].map(|key| story.contains(key)), [true, !lost], "{words}: {story}");
        }
    }

    /// Type keeps a language of its own where its paragraph style gives another, also where the stories
    /// are written without their options: without the key it would have the paragraph style's.
    #[test]
    fn type_without_its_options_keeps_its_language_over_its_paragraph_style() {
        use vectorcraft_doc::TextStyleDef;
        let mut def = TextStyleDef::new("Body", serde_json::Map::new());
        def.char_attrs.insert("language".into(), "de".into());
        let mut doc = Document::new(400.0, 200.0);
        doc.para_styles = vec![def].into();
        for (language, written) in [("fr", [1, 0]), ("de", [0, 0])] {
            let mut w = TextDoc::for_document(&doc);
            w.set_para_styles(&doc, 1.0);
            w.set_char_styles(&doc);
            assert!(!w.set_para_characters(&doc), "nothing is lost");
            w.options_dropped = true;
            let mut t = TextObject::point(Point::ZERO, "a", CharStyle { language: Some(language.into()), ..CharStyle::default() });
            t.set_all_paras(ParaStyle { style_name: Some("Body".into()), ..ParaStyle::default() });
            assert_eq!((w.add(&t, Affine::IDENTITY), w.take_lost()), (Some(0), false), "{language}");
            let story = story_text(&w, 0);
            assert_eq!(["/38 2 ", "/38 4 "].map(|key| story.matches(key).count()), written, "{language}: {story}");
            // In a paragraph whose style gives no language, it is an option like others.
            t.set_all_paras(ParaStyle::default());
            assert_eq!((w.add(&t, Affine::IDENTITY), w.take_lost()), (Some(1), true), "{language}");
            assert!(!story_text(&w, 1).contains("/38 "), "{language}: {}", story_text(&w, 1));
        }
    }

    /// Type is taken back past a thread that can't be written as a story, so the story before it has
    /// its options and tab stops again. A thread that is written is taken back with its story, which it
    /// gets again when its frames are next written.
    #[test]
    fn type_is_taken_back_past_a_thread_that_is_not_written() {
        let tabs = vec![TabStop { position: 30.0, align: TabAlign::Right, leader: String::new(), align_on: '.' }];
        let kerned = CharStyle { kerning: Some(-40.0), ..CharStyle::default() };
        let first = area(0.0, vec![TextRun::new("AV\tb", kerned)], ParaStyle { tabs, ..ParaStyle::default() });
        let mut plain = TextObject::point(Point::ZERO, "", CharStyle::default());
        plain.runs = (0..20).map(|i| TextRun::new("d", CharStyle { size: 10.0 + f64::from(i), ..CharStyle::default() })).collect();
        let frames = |texts: [&str; 2]| {
            let frame = |x: f64, text: &str| area(x, vec![TextRun::new(text, CharStyle::default())], ParaStyle::default());
            threaded(vec![frame(0.0, texts[0]), frame(100.0, texts[1])])
        };
        // `first` and `plain` don't fit together with the options of `first`.
        let mut both = TextDoc::default();
        assert_eq!((both.add(&first, Affine::IDENTITY), both.add(&plain, Affine::IDENTITY)), (Some(0), Some(1)));
        let doc_values = crate::import::MAX_TEXT_VALUES - RESERVE_VALUES - both.doc_values + 1;
        let mut w = TextDoc { doc_values, ..TextDoc::default() };
        assert_eq!(w.add(&first, Affine::IDENTITY), Some(0));
        let (mark, own, counted) = (w.written(), story_text(&w, 0), (w.doc_bytes, w.doc_values, w.tab_stops));
        assert_eq!((w.add(&plain, Affine::IDENTITY), w.options_dropped(), w.tab_stops), (Some(1), true, 0));
        // White space with a tab leader isn't written as a story.
        let (mut doc, led) = frames(["\t", "\n"]);
        let NodeKind::Text(t) = &mut doc.node_mut(led[0]).unwrap().kind else { panic!("the first frame") };
        let leader = TabStop { position: 30.0, align: TabAlign::Right, leader: ".".into(), align_on: '.' };
        t.set_all_paras(ParaStyle { tabs: vec![leader], ..ParaStyle::default() });
        assert!(!add_thread(&mut w, &doc, &led));
        assert_eq!(w.threaded(led[0]), None);
        w.take_back(mark);
        assert_eq!((w.options_dropped(), w.stories.len(), story_text(&w, 0)), (false, 1, own));
        assert_eq!((w.doc_bytes, w.doc_values, w.tab_stops), counted);

        let (doc, ids) = frames(["One ", "two"]);
        let mut w = TextDoc::default();
        let mark = w.written();
        write_thread(&mut w, &doc, &ids);
        w.take_back(mark);
        assert_eq!((w.stories.len(), w.frames.len()), (0, 0));
        write_thread(&mut w, &doc, &ids);
        assert_eq!((w.stories.len(), w.frames.len()), (1, 2));
    }

    /// Whether a thread's patterns are held is forgotten with the art it was found for, so they are
    /// looked at again when the thread is next written; that of a thread looked at before stays.
    #[test]
    fn a_threads_patterns_are_looked_at_again_once_its_art_is_taken_out() {
        // GUARDS: a thread whose patterns had no room beside its drawn look stayed outlines without it.
        let mut w = TextDoc::default();
        let [before, since] = [[NodeId(1), NodeId(2)], [NodeId(3), NodeId(4)]];
        w.set_thread_held(&before, false);
        let mark = w.written();
        w.set_thread_held(&since, false);
        w.set_thread_held(&before, false);
        assert_eq!((w.thread_held(&before), w.thread_held(&since)), (Some(false), Some(false)));
        w.look_again(mark);
        assert_eq!((w.thread_held(&before), w.thread_held(&since)), (Some(false), None));
        w.set_thread_held(&since, true);
        assert_eq!(w.thread_held(&since), Some(true));
        w.look_again(mark);
        assert_eq!(w.thread_held(&since), None);
    }

    /// A thread without characters has the size, paint and paragraph settings of its first frame, and
    /// a frame that differs in them, or the first frame's manual kerning, is reported.
    #[test]
    fn a_thread_without_characters_has_the_settings_of_its_first_frame() {
        let frame = |x: f64, size: f64, kerning: Option<f64>, space_after: f64| {
            let style = CharStyle { size, kerning, ..CharStyle::default() };
            area(x, vec![TextRun::new("", style)], ParaStyle { space_after, ..ParaStyle::default() })
        };
        for (what, second, reported) in [
            ("alike", frame(100.0, 41.25, None, 61.5), false),
            ("another size", frame(100.0, 52.75, None, 61.5), true),
            ("another space after", frame(100.0, 41.25, None, 88.25), true),
        ] {
            let (doc, ids) = threaded(vec![frame(0.0, 41.25, None, 61.5), second]);
            let mut w = TextDoc::default();
            assert_eq!(write_thread(&mut w, &doc, &ids), reported, "{what}");
            let text = story_text(&w, 0);
            let written = ["41.25", "61.5", "52.75", "88.25"].map(|v| text.contains(v));
            assert_eq!(written, [true, true, false, false], "{what}: {text}");
        }
        let (doc, ids) = threaded(vec![frame(0.0, 41.25, Some(-40.0), 61.5), frame(100.0, 41.25, Some(-40.0), 61.5)]);
        assert!(write_thread(&mut TextDoc::default(), &doc, &ids), "manual kerning is on characters");
    }

    /// Type without characters is written with its first run's pattern, placed in the document.
    #[test]
    fn an_empty_frame_counts_the_pattern_of_its_first_run() {
        let pattern = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        let filled = |text: &str, fill: &Paint| TextRun::new(text, CharStyle { fill: fill.clone(), ..CharStyle::default() });
        let plain = Paint::solid(Color::BLACK);
        for (what, runs, counted) in [
            ("empty", vec![filled("", &pattern)], true),
            ("empty before characters", vec![filled("", &pattern), filled(" ", &plain)], false),
            ("the second of two empty runs", vec![filled("", &plain), filled("", &pattern)], false),
        ] {
            let t = area(0.0, runs, ParaStyle::default());
            assert_eq!(placed_paints(&t), counted, "{what}");
            assert_eq!(TextDoc::default().places_held(&[&t]), !counted, "{what}: no style holds the pattern yet");
        }
    }

    /// Area type with Dynamic Text (Block) on that the text document has no room for with its
    /// kerning keeps its word gap, which its sizes are fitted with; when there is no room for the gap
    /// either, it isn't written.
    #[test]
    fn block_type_without_room_for_its_options_keeps_its_word_gap() {
        let mut t = area(0.0, vec![TextRun::new("One two", CharStyle { kerning: Some(-40.0), ..CharStyle::default() })], ParaStyle::default());
        (t.dynamic_text, t.area.word_gap) = (true, 50.0);
        let values = |t: &TextObject| {
            let mut w = TextDoc::default();
            assert_eq!(w.add(t, Affine::IDENTITY), Some(0));
            w.doc_values
        };
        let mut plain = t.clone();
        plain.runs[0].style.kerning = None;
        let (full, least) = (values(&t), values(&plain));
        let with_room = |room: usize| TextDoc { doc_values: crate::import::MAX_TEXT_VALUES - RESERVE_VALUES - room, ..TextDoc::default() };
        let mut w = with_room(full - 1);
        assert_eq!((w.add(&t, Affine::IDENTITY), w.take_lost()), (Some(0), true));
        let story = story_text(&w, 0);
        assert!(story.contains(" /17 [ 0.5 0.5 1.33 ]") && !story.contains(" /8 <<"), "{story}");
        assert_eq!(with_room(least - 1).add(&t, Affine::IDENTITY), None);
        assert_eq!(with_room(least - 1).add(&plain, Affine::IDENTITY), None);
    }
}
