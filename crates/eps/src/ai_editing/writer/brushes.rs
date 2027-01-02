//! Brushes: the document's brushes as the `.ai` reader reads them ([`crate::import`]'s `.ai` reader,
//! `brush.rs`), and the brush filter of a brushed stroke in an art style (`style.rs`).
//!
//! Each brush is a plug-in object (`%AI8_BeginPluginObject`, the plug-in's name, the brush's name,
//! its parameters as strings that `-` continues and `.` ends, `%AI8_EndPluginObject`), after the
//! brush manager's order of them all, in a non-printing block after the symbols. The art of a
//! Scatter or Art brush is a `%AI8_BeginBrushPattern` section (its name; a group of the art's frame,
//! an unpainted rectangle at the art's geometric bounds, and the art, or the art alone when it has no
//! width or height; its end) in a non-printing block before the symbols. Each brush is checked with
//! the reader's own reading ([`crate::import::read_brush_object`]) before it is written: one the
//! reader would read as another brush is left out.
//!
//! On a large canvas the brushes and their art are written at their own size. The weight of a stroke
//! that keeps its brush multiplies the brush's size, and the layers' strokes are written at the canvas's
//! scale, so such a stroke opens at its size, and one brush serves the layers and the art of symbols.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, SubPath, Vec2};
use vectorcraft_brush::track::seed_of;
use vectorcraft_brush::{ArtBrush, ArtScale, Brush, BrushKind, Calligraphic, Colorization, Direction, Scatter, Variation};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, ChangedMasks, ColorMode, Document, FillLayer, LineCap, Node, NodeId, NodeKind, StrokeLayer};

use super::meshes::SETTLE_SHOWN;
use super::{Writer, Xy};
use crate::ai_ops;
use crate::ps;

pub(in crate::ai_editing) const BRUSH_SEEDS: &str = "Calligraphic brushes with random values that have another name in the document than in the file they come from get other random values when the editing data for other apps is opened";
/// The warning for brushes the Brushes panel of the editing data doesn't hold ([`Writer::brush_set`]).
pub(in crate::ai_editing) const BRUSHES: &str = "Pattern and Bristle brushes, Art brushes that don't run their art from left to right or that overlap, Scatter and Art brushes in Hue Shift with a Lab key color, brushes whose art or its opacity masks' art holds an empty path or group or more than paths, compound paths and groups with one solid fill and one plain stroke each, or opacity masks on a compound path's members or more than seven deep in one another's art, brushes whose names hold a slash or repeat an earlier brush's name, brushes that would open with other settings, and brushes past the number or the amount of art one file's brushes can hold are left out of the Brushes panel in the editing data for other apps";

pub(in crate::ai_editing) const BRUSH_EFFECTS: &str = "brushed paths with Feather or Inner Glow keep their effects in their live styles, but their drawn looks omit these two; reopening the editing data in VectorCraft keeps those looks and loses the paths' brushes and live effects";

/// Most brushes written (the reader's limit).
const MAX_BRUSHES: usize = 4096;

/// Most bytes of a plug-in object's parameters in one of its strings.
const CHUNK: usize = 60;

/// A brush written as a plug-in object.
pub(super) struct BrushOut {
    pub brush: Brush,
    /// The brush the reader makes of it, with its art as the reader reads it.
    pub read: Brush,
    pub plugin: &'static str,
    pub params: String,
    /// The art its parameters name, as the reader reads it.
    pub art: Option<Node>,
    /// Its art section still to write ([`Writer::write_brush_art`] writes it).
    section: Option<SectionArt>,
    /// Its art section as written.
    text: String,
    /// The colors [`Self::art`] draws with, collected once, when the first path is checked
    /// ([`Writer::shades_as_drawn`]).
    colors: OnceCell<ArtColors>,
    /// A path whose art style names it at its own settings is read with the brush on its stroke.
    pub live: bool,
}

/// Most colors of a brush's art checked for each stroke paint ([`ArtColors::shades_kept`]): as many
/// as the reader compares for a brush in Tints and Shades.
const MAX_SHADES: usize = 256;

/// Most answers [`Writer::shades_as_drawn`] keeps; it starts again after as many.
const MAX_AS_DRAWN: usize = 4096;

/// Has path or compound path `n` no length and no height?
fn is_point(n: &Node) -> bool {
    n.geometric_bounds().is_none_or(|b| b.width().max(b.height()) <= 1e-9)
}

/// The colors a brush's art (checked by [`plain_art`]) draws with, each once, without those of hidden
/// members, of fills and strokes that paint nothing ([`super::visible_items`]), and of points that draw
/// nothing (a fill, or a stroke with butt caps).
#[derive(Default)]
struct ArtColors {
    /// The first [`MAX_SHADES`] of them.
    paints: Vec<Paint>,
    /// [`Self::paints`] as the reader reads them back ([`ai_ops::paint_in_mode`]).
    read: Vec<Paint>,
    /// There are more.
    more: bool,
    /// The document's data holds one of them in another color model ([`is_converted`]).
    converted: bool,
}

/// Does the data of `doc` hold solid paint `p` in another color than its own ([`ai_ops::paint_in_mode`])?
fn is_converted(doc: &Document, p: &Paint) -> bool {
    matches!(p, Paint::Solid { color: Color::Rgb { .. } | Color::Lab { .. }, .. }) && ai_ops::paint_in_mode(doc, p.clone()) != *p
}

impl ArtColors {
    fn of(doc: &Document, art: &Node) -> Self {
        fn collect(doc: &Document, n: &Node, seen: &mut HashSet<String>, out: &mut ArtColors) {
            if !n.visible {
                return;
            }
            // The members of a compound path paint nothing.
            if let NodeKind::Group { children, .. } = &n.kind {
                children.iter().for_each(|c| collect(doc, c, seen, out));
                return;
            }
            let point = is_point(n);
            for i in super::visible_items(n) {
                let draws = !point || matches!(i, AppearanceItem::Stroke(s) if s.cap != LineCap::Butt);
                let p = i.paint();
                if !draws || !matches!(p, Paint::Solid { .. }) {
                    continue;
                }
                out.converted = out.converted || is_converted(doc, p);
                if !out.more && seen.insert(format!("{p:?}")) {
                    if out.paints.len() < MAX_SHADES {
                        out.paints.push(p.clone());
                    } else {
                        out.more = true;
                    }
                }
            }
        }
        let mut out = Self::default();
        collect(doc, art, &mut HashSet::new(), &mut out);
        out.read = out.paints.iter().map(|p| ai_ops::paint_in_mode(doc, p.clone())).collect();
        out
    }

    /// Does the brush color this art by `mode` on a stroke of paint `stroke` as it does in the CMYK
    /// document `doc`, once the file is read back, each color within [`SETTLE_SHOWN`] a channel? The
    /// drawn look holds the colors mixed in the document, each converted to CMYK; the reader mixes the
    /// brush's from the converted stroke and art ([`ai_ops::paint_in_mode`]). The tints and shades of
    /// an RGB color mix in RGB, and those of its CMYK equivalent in CMYK, which can show other colors.
    /// No for art of more than [`MAX_SHADES`] colors, unless none of its colors or the stroke's is
    /// converted.
    fn shades_kept(&self, doc: &Document, mode: Colorization, stroke: &Paint) -> bool {
        if mode == Colorization::None || !(self.converted || is_converted(doc, stroke)) {
            return true;
        }
        if self.more {
            return false;
        }
        let colored = |paints: &[Paint], stroke: &Paint| -> Vec<Paint> {
            let items = paints.iter().map(|p| AppearanceItem::Fill(FillLayer::new(p.clone()))).collect();
            let mut n = Node::path(NodeId(0), PathData::new(vec![]), Appearance { items, ..Appearance::default() });
            vectorcraft_brush::colorize(&mut n, mode, stroke);
            n.appearance.items.iter().map(|i| i.paint().clone()).collect()
        };
        let written = |p: &Paint| ai_ops::paint_in_mode(doc, p.clone());
        let drawn = colored(&self.paints, stroke);
        let read = colored(&self.read, &written(stroke));
        drawn.iter().zip(read).all(|(drawn, read)| match (written(drawn).color(), read.color()) {
            (Some(a), Some(b)) => a.to_rgb().iter().zip(b.to_rgb()).all(|(a, b)| (a - b).abs() <= SETTLE_SHOWN),
            _ => true,
        })
    }
}

/// A brush's art section to write: its name, the art and the space it is written in
/// ([`Writer::brush_art_section`]).
type SectionArt = (String, Node, Affine);

/// The brushes written and their art.
#[derive(Default)]
pub(super) struct Brushes {
    /// The document's brushes have been worked out.
    done: bool,
    pub written: Vec<BrushOut>,
    /// The art sections named so far.
    sections: usize,
    /// A brush of the document was left out.
    left_out: bool,
    /// The art of one of them held more objects than there was room for.
    pub lacked_objects: bool,
    /// Objects whose live styles keep effects omitted from their drawn looks.
    pub outline_effects: HashSet<NodeId>,
    /// The brushes written as the reader reads them, for checking art styles; made once, when
    /// the first style is checked ([`Writer::brushed_style_reads`]).
    read: Option<crate::import::BrushesRead>,
    /// Whether a brush, by name, colors its art on a stroke of a paint as it is drawn once both are
    /// read back ([`Writer::shades_as_drawn`]), by the brush's name, and the stroke's own colorization
    /// and the paint.
    as_drawn: HashMap<(String, String), bool>,
}

impl Brushes {
    /// What the reader spends on the paths checked so far ([`crate::import::BrushesRead::compared`]).
    pub fn compared(&self) -> crate::import::BrushWork {
        self.read.as_ref().map(crate::import::BrushesRead::compared).unwrap_or_default()
    }

    /// Give back that work past `compared` ([`crate::import::BrushesRead::compare_back`]).
    pub fn compare_back(&mut self, compared: crate::import::BrushWork) {
        if let Some(read) = &mut self.read {
            read.compare_back(compared);
        }
    }
}

/// A number with at most six decimals, as brush parameters hold factors.
fn num6(s: &mut String, v: f64) {
    let v = if v.is_finite() { (v * 1e6).round() / 1e6 } else { 0.0 };
    if v == v.trunc() && v.abs() < 1e15 {
        let _ = write!(s, "{}", v as i64);
        return;
    }
    let start = s.len();
    let _ = write!(s, "{v:.6}");
    let keep = s[start..].trim_end_matches('0').trim_end_matches('.').len();
    s.truncate(start + keep);
}

/// `vs` as [`num6`] numbers separated by spaces.
fn nums6(vs: &[f64]) -> String {
    let mut s = String::new();
    for (i, v) in vs.iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        num6(&mut s, *v);
    }
    s
}

/// The code a brush's parameters give how a value varies, in the order of the Brush Options menu.
fn code(v: Variation) -> f64 {
    match v {
        Variation::Fixed => 0.0,
        Variation::Random => 1.0,
        Variation::Pressure => 2.0,
        Variation::StylusWheel => 3.0,
        Variation::Tilt => 4.0,
        Variation::Bearing => 5.0,
        Variation::Rotation => 6.0,
    }
}

/// The colorization code of Scatter and Art brushes' parameters.
fn colorization_code(c: Colorization) -> f64 {
    match c {
        Colorization::None => 0.0,
        Colorization::Tints => 1.0,
        Colorization::TintsAndShades => 2.0,
        Colorization::HueShift { .. } => 3.0,
    }
}

/// The key color field of Scatter and Art brushes' parameters: the kind of color and its values, the
/// key of Hue Shift, or black for the other colorizations. `None` for a Lab key, which the reader
/// doesn't read.
fn key_field(c: Colorization) -> Option<String> {
    let values = match c {
        Colorization::HueShift { key: Color::Gray { k } } => vec![0.0, k],
        Colorization::HueShift { key: Color::Cmyk { c, m, y, k } } => vec![1.0, c, m, y, k],
        Colorization::HueShift { key: Color::Rgb { r, g, b } } => vec![5.0, r, g, b],
        Colorization::HueShift { key: Color::Lab { .. } } => return None,
        Colorization::None | Colorization::Tints | Colorization::TintsAndShades => vec![5.0, 0.0, 0.0, 0.0],
    };
    // Every digit: the hue of a color near gray turns on the last ones.
    Some(values.iter().map(f32::to_string).collect::<Vec<_>>().join(" "))
}

/// A Calligraphic brush's parameters: 1, the diameter, roundness and angle as (low, high) pairs,
/// the codes of how the diameter, roundness and angle vary, and 0.
fn calligraphic_params(c: &Calligraphic) -> String {
    let [angle, roundness, size] = [c.angle, c.roundness, c.size];
    let [av, rv, dv] = c.variation;
    let [am, rm, dm] = c.modes().map(code);
    nums6(&[1.0, size - dv, size + dv, roundness - rv, roundness + rv, angle - av, angle + av, dm, rm, am, 0.0])
}

/// A Scatter brush's parameters, its art the section `art`: `None` for a key color the reader
/// doesn't read ([`key_field`]).
fn scatter_params(s: &Scatter, art: &str) -> Option<String> {
    let f = |v: f64| v / 100.0;
    let m = s.modes().map(code);
    let numbers = [
        colorization_code(s.colorization),
        f(s.size.0),
        f(s.size.1),
        m[0],
        f(s.spacing.0),
        f(s.spacing.1),
        m[1],
        f(s.scatter.0),
        f(s.scatter.1),
        m[2],
        s.rotation.0,
        s.rotation.1,
        m[3],
        f64::from(u8::from(s.rotation_relative_to_path)),
        0.0,
    ];
    Some(format!("2 /{art}/ {} / {}", key_field(s.colorization)?, nums6(&numbers)))
}

/// An Art brush's settings as its parameters' numbers 2 to 15 give them and a brushed stroke's filter
/// holds them ([`ART_SETTINGS`]): `None` for options the reader doesn't read (it reads an Art brush
/// that runs its art from left to right without overlap, at a fixed width or one that follows the pen).
/// `Scaling` is half way between the two widths of
/// one that follows the pen, as such files have it. The guides of Stretch Between Guides are the lengths of the art
/// before the first and after the second, measured before the art is flipped along the path.
fn art_settings(a: &ArtBrush) -> Option<[f64; 14]> {
    if a.direction != Direction::LeftToRight || a.width_mode.is_some_and(|m| !m.follows_pen()) || a.overlap {
        return None;
    }
    let length = a.art.geometric_bounds().map_or(0.0, |b| b.width());
    let (proportional, segmented, before, after) = match a.scale {
        ArtScale::Stretch => (0.0, 0.0, 0.0, 0.0),
        ArtScale::Proportional => (1.0, 0.0, 0.0, 0.0),
        ArtScale::BetweenGuides { start, end } if start < end => {
            let (before, after) = (start * length, (1.0 - end) * length);
            let (before, after) = if a.flip_along { (after, before) } else { (before, after) };
            (0.0, 1.0, before, after)
        }
        ArtScale::BetweenGuides { .. } => return None,
    };
    let (least, most) = a.width_range();
    let flip = |on: bool| f64::from(u8::from(on));
    Some([
        colorization_code(a.colorization),
        (least + most) / 200.0,
        0.0,
        1.0,
        flip(a.flip_along),
        flip(a.flip_across),
        proportional,
        least / 100.0,
        most / 100.0,
        a.width_mode.map_or(0.0, code),
        segmented,
        before,
        after,
        1.0,
    ])
}

/// The entries of a brushed stroke's filter that hold an Art brush's settings, in the order of
/// [`art_settings`], with how each is written.
const ART_SETTINGS: [(&str, &str); 14] = [
    ("Colorization", "Int"),
    ("Scaling", "Real"),
    ("Spacing", "Real"),
    ("Adjustment", "Int"),
    ("Counterclockwise", "Int"),
    ("UpsideDown", "Int"),
    ("Proportional", "Bool"),
    ("MinScaling", "Real"),
    ("MaxScaling", "Real"),
    ("ScaleYDependsOn", "Int"),
    ("Segmented", "Bool"),
    ("StartSegmentLength", "Real"),
    ("EndSegmentLength", "Real"),
    ("FoldAdjustment", "Bool"),
];

fn pressure_width_dictionary(d: &mut String, settings: &[f64; 14]) {
    d.push_str("/Dictionary : /NotRecorded ,\n1 /Int (BSWidthSource) ,\n");
    for (key, value) in [("BSScale", settings[1]), ("BSScaleMin", settings[7]), ("BSScaleMax", settings[8])] {
        let _ = writeln!(d, "{} /Real ({key}) ,", nums6(&[value]));
    }
    d.push_str("1 /Int (BSAdvStrokeDictionaryVersion) ,\n0 /Int (BSTabletDataSource) ,\n; (kAIBeautifulStrokesParamsDictKey) ,\n");
}

/// An Art brush's parameters, its art the section `art`: `None` for options the reader doesn't read
/// ([`art_settings`], [`key_field`]). The `newest` files have a field, `0 0`, that older versions' don't.
fn art_params(a: &ArtBrush, art: &str, newest: bool) -> Option<String> {
    let settings = art_settings(a)?;
    let mut numbers = vec![1.0];
    numbers.extend(settings);
    let field = if newest { " 0 0/" } else { "" };
    Some(format!("2 / {art}/ / / / /{field} {} /  {}", key_field(a.colorization)?, nums6(&numbers)))
}

/// Most opacity masks in one another's art in a brush's art: a brush's art section writes its art
/// one level inside, and masks at [`super::MAX_NEST`] levels are left out ([`super::DEEP_MASKS`]).
const MAX_MASK_NEST: u32 = super::MAX_NEST - 1;

/// Is `art` written as the reader reads it back, within a brush: paths and compound paths with
/// points and groups with members (not clipping, without paint of their own), each opaque in the
/// normal blending mode, without effects, with at most one fill and one plain stroke (no brush,
/// width profile, arrowheads, alignment off the path or dashes fitted to corners) over it, each in a
/// color or none, and opacity masks whose art is such art too, at most [`MAX_MASK_NEST`] deep and
/// none on a compound path's members? A path without points isn't written
/// ([`Writer::plain_object`]).
fn plain_art(art: &Node) -> bool {
    plain_within(art, MAX_MASK_NEST, &mut HashSet::new())
}

/// Does no object of `art` have an opacity mask?
fn unmasked(art: &Node) -> bool {
    let mut unmasked = true;
    art.walk(&mut |n| unmasked &= n.extras().mask.is_none());
    unmasked
}

/// [`plain_art`] with at most `masks` opacity masks in one another's art. `seen`: the art of the masks looked
/// at in this check, by its address and the `masks` there. What was found in it is in the result already.
fn plain_within(art: &Node, masks: u32, seen: &mut HashSet<(*const Node, u32)>) -> bool {
    let mut plain = true;
    art.walk(&mut |n| {
        let kind = match &n.kind {
            NodeKind::Path { path, guide: false, clipping: false, .. } => path.subpaths.iter().any(|sp| !sp.anchors.is_empty()),
            // A compound path is written as one path of its members' subpaths, without their masks.
            NodeKind::Compound { children, .. } => {
                children.iter().all(|c| unmasked(c)) && super::compound_path(n).subpaths.iter().any(|sp| !sp.anchors.is_empty())
            }
            NodeKind::Group { children, clip: false } => !children.is_empty(),
            _ => false,
        };
        let items = &n.appearance.items;
        let fills = items.iter().filter(|i| matches!(i, AppearanceItem::Fill(_))).count();
        let strokes = items.iter().filter(|i| matches!(i, AppearanceItem::Stroke(_))).count();
        let order = !matches!(items.as_slice(), [AppearanceItem::Stroke(_), AppearanceItem::Fill(_)]);
        let quiet = items.iter().all(|i| {
            i.effects().is_empty()
                && i.opacity() >= 1.0
                && i.blend() == BlendMode::Normal
                && matches!(i.paint(), Paint::Solid { .. } | Paint::None)
                && !matches!(i, AppearanceItem::Stroke(s) if !crate::ai_ops::plain_stroke(s))
        });
        // A group's own fills and strokes aren't written.
        let group_paint = matches!(n.kind, NodeKind::Group { .. }) && items.iter().any(|i| !i.paint().is_none());
        plain &= kind
            && !group_paint
            && fills <= 1
            && strokes <= 1
            && order
            && quiet
            && n.appearance.effects.is_empty()
            && n.extras()
                .mask
                .as_deref()
                .is_none_or(|m| masks > 0 && (!seen.insert((Arc::as_ptr(&m.art), masks)) || plain_within(&m.art, masks - 1, seen)))
            && n.opacity >= 1.0
            && n.blend == BlendMode::Normal;
    });
    plain
}

/// `art` (checked by [`plain_art`]) with its structure as the reader reads it back. A path, or a
/// compound path with the subpaths of all its members as one path ([`super::compound_path`]), is
/// written as one path when it has one subpath with points and as a compound path when it has more
/// ([`Writer::plain_object`]); the reader reads that compound path as one path for each subpath,
/// each with the object's paint. An opacity mask's art is written shown ([`Writer::mask`]). `masks`: those
/// of the brush's art, which the objects that share one go on sharing.
fn as_read(art: &mut Node, masks: &mut ChangedMasks) {
    if let Some(m) = art.extras_if_any().and_then(|e| e.mask.as_mut())
        && let Some(read) = masks.changed(&m.art, |mask_art, masks| {
            let mut mask_art = Node::clone(mask_art);
            mask_art.visible = true;
            as_read(&mut mask_art, masks);
            Some(Arc::new(mask_art))
        })
    {
        m.art = read;
    }
    let (subpaths, rule) = match &art.kind {
        NodeKind::Path { path, rule, .. } => (path.subpaths.clone(), *rule),
        NodeKind::Compound { rule, .. } => (super::compound_path(art).subpaths, *rule),
        _ => {
            if let Some(children) = art.children_mut() {
                for c in children.iter_mut() {
                    as_read(Arc::make_mut(c), masks);
                }
            }
            return;
        }
    };
    let mut subpaths: Vec<SubPath> = subpaths.into_iter().filter(|sp| !sp.anchors.is_empty()).collect();
    let path = |sp: SubPath| {
        let mut p = Node::path(art.id, PathData::single(sp), Appearance::default());
        p.appearance = art.appearance.clone();
        p
    };
    match subpaths.len() {
        0 => {}
        1 => {
            let Some(sp) = subpaths.pop() else { return };
            art.kind = path(sp).kind;
            if let NodeKind::Path { rule: r, .. } = &mut art.kind {
                *r = rule;
            }
        }
        _ => {
            let children = subpaths.into_iter().map(|sp| Arc::new(path(sp))).collect();
            art.kind = NodeKind::Compound { children, rule };
        }
    }
}

/// Do brushes `a` and `b` have the same settings, within the written numbers' precision, whatever
/// their art and however their modes are given?
fn same_settings(a: &Brush, b: &Brush) -> bool {
    let norm = |b: &Brush| -> serde_json::Value {
        let mut b = b.clone();
        let none = || Node::group(NodeId(0), vec![]);
        match &mut b.kind {
            BrushKind::Calligraphic(c) => c.modes = Some(c.modes()),
            BrushKind::Scatter(s) => {
                s.modes = Some(s.modes());
                s.art = none();
            }
            BrushKind::Art(a) => {
                a.art = none();
                // A fixed width leaves the second one out of what is drawn.
                a.width_max = a.width_mode.map(|_| a.width_range().1);
            }
            BrushKind::Pattern(_) | BrushKind::Bristle(_) => {}
        }
        serde_json::to_value(&b).unwrap_or(serde_json::Value::Null)
    };
    super::styles::near(&norm(a), &norm(b))
}

/// A plug-in object: its plug-in's name, its name, and `params` in strings of at most [`CHUNK`] bytes.
fn plugin_object(plugin: &str, name: &str, params: &str) -> String {
    let mut s = format!("%AI8_BeginPluginObject\n{}\n{}\n", ps::bytes(plugin.as_bytes()), ps::bytes(name.as_bytes()));
    let chunks: Vec<&[u8]> = params.as_bytes().chunks(CHUNK).collect();
    if chunks.is_empty() {
        s.push_str("() .\n");
    }
    for (i, c) in chunks.iter().enumerate() {
        let _ = writeln!(s, "{} {}", ps::bytes(c), if i + 1 == chunks.len() { "." } else { "-" });
    }
    s.push_str("%AI8_EndPluginObject\n");
    s
}

/// Does a brushed stroke of weight `width` open within a hundredth of its brush's size? The weight, which
/// multiplies the size, is written with the decimals of [`ps::written`].
fn weight_fits(width: f64) -> bool {
    (ps::written(width) - width).abs() <= width.abs() * 0.01
}

impl Writer<'_> {
    /// Work out, once, which of the document's brushes are written: each one the reader reads back
    /// with its settings. Their art is written with the brushes ([`Self::brush_blocks`]).
    pub(super) fn brush_set(&mut self) {
        if self.brush_set.done {
            return;
        }
        self.brush_set.done = true;
        let doc = self.doc;
        let lib = self.brushes.get_or_insert_with(|| vectorcraft_brush::library(doc)).clone();
        // A name is taken by a brush written, as the reader takes it by a brush it keeps. A brush after
        // another of its name isn't the one a path of that name is drawn with, so no path is written
        // with it on its stroke.
        let mut names: HashSet<String> = HashSet::new();
        let mut seen: HashSet<String> = HashSet::new();
        for b in lib {
            let fits = !b.name.contains('/') && !names.contains(&b.name) && self.brush_set.written.len() < MAX_BRUSHES;
            let first = seen.insert(b.name.clone());
            match fits.then(|| self.brush_out(&b)).flatten() {
                Some(mut out) => {
                    names.insert(b.name.clone());
                    out.live &= first;
                    self.brush_set.written.push(out);
                }
                None => self.brush_set.left_out = true,
            }
        }
        // Read together, as one file's: the reader copies only so much art into one file's brushes.
        let objects: Vec<(&str, &str, &str, Option<&Node>)> =
            self.brush_set.written.iter().map(|b| (b.plugin, b.brush.name.as_str(), b.params.as_str(), b.art.as_ref())).collect();
        let kept = crate::import::brushes_kept(&objects);
        if kept.iter().any(|k| !k) {
            self.brush_set.left_out = true;
            let mut keep = kept.into_iter();
            self.brush_set.written.retain(|_| keep.next().unwrap_or(false));
        }
    }

    /// Brush `b` as it is written, with its art section's name, art and placement
    /// ([`Self::brush_art_section`] writes it): `None` when the reader wouldn't read it back, and for
    /// an Art brush in version 14 data, whose older form holds fewer settings.
    fn brush_out(&mut self, b: &Brush) -> Option<BrushOut> {
        let plugin = crate::import::brush_plugin_name(&b.kind);
        let section = format!("Brush Art {}", self.brush_set.sections + 1);
        // The art as the reader reads it: a section is read with y down, and a Scatter or Art
        // brush's art is turned over after that (its section's y up is down the page in each
        // Scatter copy and the right of the path in Art).
        let (params, art) = match &b.kind {
            BrushKind::Calligraphic(c) => (calligraphic_params(c), None),
            BrushKind::Scatter(s) => (scatter_params(s, &section)?, Some((s.art.clone(), Affine::IDENTITY))),
            BrushKind::Art(_) if !self.version.holds(15) => return None,
            BrushKind::Art(a) => (art_params(a, &section, self.version.number().is_none())?, Some((a.art.clone(), Affine::IDENTITY))),
            BrushKind::Pattern(_) | BrushKind::Bristle(_) => return None,
        };
        let read_art = match &art {
            Some((a, to_section)) => {
                if !plain_art(a) {
                    return None;
                }
                let mut read = a.clone();
                if *to_section == Affine::IDENTITY {
                    crate::import::turn_brush_art_over(&mut read);
                }
                as_read(&mut read, &mut ChangedMasks::default());
                Some(read)
            }
            None => None,
        };
        let read = crate::import::read_brush_object(plugin, &b.name, &params, read_art.as_ref())?;
        if !same_settings(&read.brush, b) {
            return None;
        }
        if art.is_some() {
            self.brush_set.sections += 1;
        }
        let section = art.map(|(a, to_section)| (section, a, to_section));
        let (text, colors) = (String::new(), OnceCell::new());
        Some(BrushOut { brush: b.clone(), read: read.brush, plugin, params, art: read_art, section, text, colors, live: read.live })
    }

    /// A brush's art section `name`: `art` written with `to_section` taking the document's space to
    /// the section's (y up), from the state a definition starts in. Its objects are counted as the
    /// reader counts them ([`Self::take_objects`]: the group, the frame and the art). `None` when
    /// writing it warns: what it took is given back, and when it didn't fit within the object limit,
    /// the limit's warning is kept.
    fn brush_art_section(&mut self, name: &str, art: &Node, to_section: Affine) -> Option<String> {
        let before = self.charges();
        // The art's own warnings, apart from those the document already has (a warning is kept once).
        let warnings = std::mem::take(&mut self.warnings);
        let saved = (
            std::mem::take(&mut self.body),
            (self.to_art, self.grad_space, self.canvas),
            self.state.take(),
            self.gs.replace(Xy::OPAQUE),
            (self.clip.take(), std::mem::take(&mut self.shown)),
            (self.block_start, self.block_end),
            // The art is the brush's own: not on `%_` lines, in a drawn look, in a symbol or in a
            // pattern's tile that first uses the brush.
            (std::mem::take(&mut self.hidden), std::mem::take(&mut self.in_look), std::mem::take(&mut self.in_symbol), self.tile_level.take()),
            // The brush's art may reuse ids of objects with art styles, hidden-member warnings or
            // strokes moved from their characters.
            (std::mem::take(&mut self.styled), std::mem::take(&mut self.hidden_moved), std::mem::take(&mut self.own_strokes)),
            (std::mem::take(&mut self.applied_groups), std::mem::take(&mut self.defined_groups)),
            // Nor are the gradients in it those of the art being written, or its overprints those of a
            // stroke of another brush.
            (self.gradients_flat, self.gradients_limited, std::mem::take(&mut self.brush_marks)),
        );
        (self.to_art, self.grad_space, self.canvas, self.block_end) = (to_section, to_section, to_section, usize::MAX);
        self.state(false, false);
        // The art in a group after its frame, an unpainted rectangle around it. Art without width or
        // height (a straight line) is written alone: the reader keeps a frame of no area as art.
        let frame = art
            .geometric_bounds()
            .filter(|b| b.width() > 0.0 && b.height() > 0.0)
            .and_then(|b| craft_geom::shapes::rectangle(b).subpaths.first().cloned());
        // The section is read back on its own, not inside the object that uses the brush.
        let depth = std::mem::replace(&mut self.depth, usize::from(frame.is_some()));
        match frame {
            Some(frame) if self.take_objects(2) => {
                self.line("u\n0 XR");
                ai_ops::subpath(&mut self.body, to_section, &frame);
                self.line("n");
                self.nest += 1;
                self.node(art);
                self.nest -= 1;
                self.line("U");
            }
            Some(_) => {}
            None => {
                self.nest += 1;
                self.node(art);
                self.nest -= 1;
            }
        }
        self.depth = depth;
        let body;
        (
            body,
            (self.to_art, self.grad_space, self.canvas),
            self.state,
            self.gs,
            (self.clip, self.shown),
            (self.block_start, self.block_end),
            (self.hidden, self.in_look, self.in_symbol, self.tile_level),
            (self.styled, self.hidden_moved, self.own_strokes),
            (self.applied_groups, self.defined_groups),
            (self.gradients_flat, self.gradients_limited, self.brush_marks),
        ) = saved;
        let text = std::mem::replace(&mut self.body, body);
        if !std::mem::replace(&mut self.warnings, warnings).is_empty() {
            self.give_back(before, &text);
            self.replaced_since(before);
            self.brush_set.lacked_objects |= self.left_out_objects() > before.left_out - before.left_out_anchors;
            if self.left_out_since(before) {
                self.warn_of_limit();
            }
            return None;
        }
        self.keep_since(before);
        Some(format!("%AI8_BeginBrushPattern\n{}\n{text}%AI8_EndBrushPattern\n", ps::bytes(name.as_bytes())))
    }

    /// Writes the art section of the written brush at `i`, when it has one that isn't written yet.
    /// False when the art doesn't fit: the brush is then left out, and no longer written.
    fn write_brush_art(&mut self, i: usize) -> bool {
        let Some((name, art, to_section)) = self.brush_set.written[i].section.take() else { return true };
        let text = self.brush_art_section(&name, &art, to_section);
        let held = text.is_some();
        match text {
            Some(text) => self.brush_set.written[i].text = text,
            None => {
                self.brush_set.written.remove(i);
                self.brush_set.left_out = true;
            }
        }
        held
    }

    /// The Art brushes on the strokes of `n` that have a paint, hidden ones too, by name.
    pub(super) fn art_brushes(&self, n: &Node) -> Vec<String> {
        let named = |i: &AppearanceItem| match i {
            AppearanceItem::Stroke(s) if !s.paint.is_none() => s.brush.clone().filter(|name| self.art_brush(name)),
            _ => None,
        };
        n.appearance.items.iter().filter_map(named).collect()
    }

    /// Is the art of all the Art brushes on type `n` ([`Self::art_brushes`]) in the file? What isn't
    /// written yet is written here, before the type: type whose brush [`Self::brush_blocks`] left out
    /// would open without it. A brush whose art doesn't fit is left out now, which is no art of the
    /// document left out: the type's outlines hold it.
    pub(super) fn brush_art_held(&mut self, n: &Node) -> bool {
        self.art_brushes(n).iter().all(|name| {
            let Some(i) = self.brush_set.written.iter().position(|b| b.live && b.brush.name == *name) else { return false };
            let counted = (self.left_out, self.replaced);
            let held = self.write_brush_art(i);
            (self.left_out, self.replaced) = counted;
            held
        })
    }

    /// The written brush named `name` that a path or type can be written with live.
    pub(super) fn live_brush(&self, name: &str) -> Option<&BrushOut> {
        self.brush_set.written.iter().find(|b| b.live && b.brush.name == name)
    }

    /// Do the path points written at the large canvas's scale preserve each random nib's seed? A nib is
    /// random with the stroke's own settings in place of the brush's.
    pub(super) fn brush_seeds_fit(&self, n: &Node) -> bool {
        let scale = self.mask_canvas_scale;
        if !self.writes_reduced_art() {
            return true;
        }
        let mut random = n.appearance.items.iter().filter_map(|item| {
            let AppearanceItem::Stroke(st) = item else { return None };
            let name = st.brush.as_deref()?;
            let BrushKind::Calligraphic(c) = self.live_brush(name)?.brush.with_stroke_options(&st.brush_options).ok()?.kind else { return None };
            c.modes().into_iter().zip(c.variation).any(|(mode, amount)| mode == Variation::Random && amount != 0.0).then_some(name)
        });
        let Some(first) = random.next() else { return true };
        let path = match &n.kind {
            NodeKind::Path { path, .. } => std::borrow::Cow::Borrowed(path),
            NodeKind::Compound { .. } => std::borrow::Cow::Owned(super::compound_path(n)),
            _ => return true,
        };
        let mut source = path.to_bezpath();
        source.apply_affine(Affine::scale(scale));
        let mut reopened = path.into_owned();
        // The first artboard starts at zero in art space. The reader flips y and scales up the written points.
        let read = |p: Point| {
            let p = self.to_art * p;
            Point::new(ps::written(p.x) * scale, -ps::written(p.y) * scale)
        };
        for a in reopened.subpaths.iter_mut().flat_map(|sp| &mut sp.anchors) {
            (a.p, a.h_in, a.h_out) = (read(a.p), read(a.h_in), read(a.h_out));
        }
        let reopened = reopened.to_bezpath();
        std::iter::once(first).chain(random).all(|name| seed_of(&source, name, Vec2::ZERO) == seed_of(&reopened, name, Vec2::ZERO))
    }

    /// The basic filter of stroke `st` with the brush it names: the brush's plug-in as the filter,
    /// its settings for the object (the stroke's own in place of the brush's), an Art brush's width
    /// along the path where the stroke's width profile gives it, the stroke's style and the brush by
    /// name. `closed`: as [`super::styles::path_profile`] takes it. `None` when the brush isn't
    /// written live, for settings or a profile that aren't written, for a Calligraphic stroke that
    /// follows its width points or a stroke that what the pen recorded changes
    /// ([`Calligraphic::moved_by_recording`], [`ArtBrush::moved_by_recording`]), and for a weight too
    /// thin for the written decimals ([`weight_fits`]).
    pub(super) fn brush_filter(&mut self, s: &mut String, st: &StrokeLayer, visible: bool, closed: Option<bool>) -> Option<()> {
        let name = st.brush.as_deref()?;
        self.brush_set();
        let written = self.live_brush(name)?;
        let (plugin, kind) = (written.plugin, written.brush.with_stroke_options(&st.brush_options).ok()?.kind);
        if !matches!(st.paint, Paint::Solid { .. }) || st.overprint || !ai_ops::dash_fits(st) || !weight_fits(st.width) {
            return None;
        }
        let ops = self.color_ops(&st.paint, true);
        let mut d = String::new();
        let filter = super::styles::plugin_filter(plugin, visible)?;
        match &kind {
            // The reader gives a Calligraphic stroke no width points, so one that follows them is
            // written as it is drawn.
            BrushKind::Calligraphic(_) if st.brush_uses_width_profile && st.profile.is_some() => return None,
            // The file holds no pen recording: the reader draws the brush as without one.
            BrushKind::Calligraphic(c) if c.moved_by_recording(st) => return None,
            BrushKind::Art(a) if a.moved_by_recording(st) => return None,
            // The reader keeps the drawn look of a path in Hue Shift.
            BrushKind::Art(ArtBrush { colorization: Colorization::HueShift { .. }, .. }) => return None,
            BrushKind::Calligraphic(c) => {
                let modes = c.modes().map(code);
                for (key, value, variation, mode) in [
                    ("Diameter", c.size, c.variation[2], modes[2]),
                    ("Roundness", c.roundness, c.variation[1], modes[1]),
                    ("Angle", c.angle, c.variation[0], modes[0]),
                ] {
                    let _ = writeln!(d, "{} /Real ({key}) ,", ps::num(value));
                    let _ = writeln!(d, "{} /Real ({key}Variation) ,", ps::num(variation));
                    let _ = writeln!(d, "{} /Int ({key}DependsOn) ,", mode as i64);
                }
                d.push_str("0 /Int (AngleRelativeTo) ,\n");
            }
            BrushKind::Art(a) => {
                d.push_str("15 /Int (Adobe Effect Expand Before Version) ,\n"); // brand-ok: the entry's name in the files
                let settings = art_settings(a)?;
                for ((key, kind), value) in ART_SETTINGS.iter().zip(settings) {
                    let _ = writeln!(d, "{} /{kind} ({key}) ,", nums6(&[value]));
                }
                // Without its profile, a stroke whose width follows the pen is drawn at another width.
                let follows_pen = a.width_mode.is_some_and(Variation::follows_pen);
                let profile = if follows_pen { st.profile.as_ref() } else { super::styles::varying_profile(st) };
                if let Some(p) = profile.filter(|_| st.brush_uses_width_profile) {
                    // Constant widths on each side draw the same at any start on mixed subpaths.
                    let profile = if closed.is_none() && p.is_even() { Cow::Borrowed(p) } else { super::styles::path_profile(st, p, closed)? };
                    let points = &profile.points;
                    d.push_str("/Dictionary : /NotRecorded ,\n2 /Int (BSWidthSource) ,\n1 /Int (BSAdvStrokeDictionaryVersion) ,\n");
                    super::styles::real_array(&mut d, "BSVariableWidthTValuesArray", points.iter().map(|q| q.0));
                    if points.iter().all(|(_, left, right)| left == right) {
                        super::styles::real_array(&mut d, "BSCenteredWidthsArray", points.iter().map(|q| q.1));
                    } else {
                        super::styles::real_array(&mut d, "BSLeftWidthsArray", points.iter().map(|q| q.1));
                        super::styles::real_array(&mut d, "BSRightWidthsArray", points.iter().map(|q| q.2));
                    }
                    d.push_str("; (kAIBeautifulStrokesParamsDictKey) ,\n");
                } else if a.width_mode == Some(Variation::Pressure) {
                    // Other pen inputs use only the filter settings because their tablet source codes are unknown.
                    pressure_width_dictionary(&mut d, &settings);
                }
            }
            _ => return None,
        }
        s.push_str(&filter);
        s.push_str("2 /FillOrStroke ,\n/Dictionary : /NotRecorded ,\n");
        s.push_str(&d);
        s.push_str("/StrokeStyle : 0 R\n");
        s.push_str(&ops);
        s.push_str("0 1 0 0 0 Xy\n");
        ai_ops::line_style(s, st);
        s.push_str("0 XR\n1 0 Xd\n/Def ; \n (StrokeStyle) ,\n");
        let quoted = ps::bytes(name.as_bytes());
        let _ =
            write!(s, "/GObjRef : {quoted} {} /PluginObject ; (Brush) ,\n{quoted} /UnicodeString (DisplayString) ,\n", ps::bytes(plugin.as_bytes()));
        s.push_str(super::styles::END_BASIC);
        if let BrushKind::Calligraphic(c) = &kind
            && c.modes().iter().zip(c.variation).any(|(mode, by)| *mode == Variation::Random && by != 0.0)
            && vectorcraft_brush::seed_name(self.doc, name) != name
        {
            self.warn(BRUSH_SEEDS);
        }
        Some(())
    }

    /// Does the reader read the brushed strokes of style text `text` with their brushes on them, at
    /// the strokes' settings, on object `n` of `parts` subpaths
    /// ([`crate::import::BrushesRead::style_reads`])? Settings that differ take none of the
    /// reader's budget.
    pub(super) fn brushed_style_reads(&mut self, text: &str, parts: usize, n: &Node) -> bool {
        self.brush_set();
        let Some(parsed) = self.styles.parsed.get(text) else { return false };
        let written = &self.brush_set.written;
        let read = self.brush_set.read.get_or_insert_with(|| {
            let brushes: Vec<(&str, &str, &str, Option<&Node>)> =
                written.iter().map(|b| (b.plugin, b.brush.name.as_str(), b.params.as_str(), b.art.as_ref())).collect();
            crate::import::BrushesRead::new(&brushes)
        });
        let strokes: Vec<&StrokeLayer> = n
            .appearance
            .items
            .iter()
            .filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s) } else { None })
            .filter(|s| s.brush.is_some() && !s.paint.is_none())
            .collect();
        let reads = read.style_reads(parsed, parts, n, |own| {
            // A style lists the top stroke first, and the reader its strokes from the bottom up.
            own.len() == strokes.len()
                && own.iter().zip(&strokes).all(|(own, st)| {
                    if own.is_empty() && st.brush_options.is_empty() {
                        return true;
                    }
                    let Some(b) = written.iter().find(|b| Some(b.brush.name.as_str()) == st.brush.as_deref()) else { return false };
                    match (b.brush.with_stroke_options(own), b.brush.with_stroke_options(&st.brush_options)) {
                        (Ok(read), Ok(drawn)) => same_settings(&read, &drawn),
                        _ => false,
                    }
                })
        });
        if reads == Some(true) {
            self.brush_set.outline_effects.insert(n.id);
        }
        reads.is_some()
    }

    /// Do the live brushes on the strokes of `n` color their art, once the file is read back, as they
    /// are drawn in the document ([`ArtColors::shades_kept`]), by the stroke's own colorization where it
    /// has one? Worked out once for each brush, colorization and paint, while there are at most
    /// [`MAX_AS_DRAWN`] of them. A path that is one point shows none of a brush's art.
    pub(super) fn shades_as_drawn(&mut self, n: &Node) -> bool {
        if self.doc.color_mode != ColorMode::Cmyk || is_point(n) {
            return true;
        }
        self.brush_set();
        super::visible_items(n).into_iter().all(|i| {
            let AppearanceItem::Stroke(StrokeLayer { brush: Some(name), brush_options, paint, .. }) = i else { return true };
            let own = brush_options.get("colorization");
            let key = (name.clone(), format!("{own:?} {paint:?}"));
            if let Some(&kept) = self.brush_set.as_drawn.get(&key) {
                return kept;
            }
            let kept = self.live_brush(name).is_none_or(|b| {
                let (BrushKind::Art(a), Some(art)) = (&b.brush.kind, &b.art) else { return true };
                let stroked = own.and_then(|_| b.brush.with_stroke_options(brush_options).ok());
                let mode = match stroked.as_ref().map(|b| &b.kind) {
                    Some(BrushKind::Art(own)) => own.colorization,
                    _ => a.colorization,
                };
                b.colors.get_or_init(|| ArtColors::of(self.doc, art)).shades_kept(self.doc, mode, paint)
            });
            if self.brush_set.as_drawn.len() >= MAX_AS_DRAWN {
                self.brush_set.as_drawn.clear();
            }
            self.brush_set.as_drawn.insert(key, kept);
            kept
        })
    }

    /// The brushes' art in a non-printing block, then the brush manager's order and the brushes in
    /// two more, when the document has brushes of its own or an object is written with a brush on
    /// its stroke (a file without brushes opens with a new document's). Warns when a brush is left
    /// out.
    pub(in crate::ai_editing) fn brush_blocks(&mut self) -> (String, String) {
        let stored = self.doc.unknown.contains_key(vectorcraft_brush::DOC_KEY);
        if !stored && !self.styles.brush_used() {
            return (String::new(), String::new());
        }
        self.brush_set();
        // The art is written now that the file holds it, after the layers' objects, but for that of the
        // brushes on type ([`Self::brush_art_held`]). A brush whose art doesn't fit is left out; a path
        // written with it on its stroke opens as its drawn look.
        let mut i = 0;
        while i < self.brush_set.written.len() {
            i += usize::from(self.write_brush_art(i));
        }
        let sections: String = self.brush_set.written.iter().map(|b| b.text.as_str()).collect();
        if self.brush_set.left_out {
            self.warn(BRUSHES);
        }
        let art = if sections.is_empty() { String::new() } else { format!("%AI5_Begin_NonPrinting\nNp\n{sections}%AI5_End_NonPrinting--\n") };
        let manager = crate::import::BRUSH_MANAGER;
        let order: String = self.brush_set.written.iter().map(|b| format!(" {}/ {}/", b.plugin, b.brush.name)).collect();
        let mut objects = format!("%AI5_Begin_NonPrinting\nNp\n{}%AI5_End_NonPrinting--\n", plugin_object(manager, manager, &order));
        if !self.brush_set.written.is_empty() {
            objects.push_str("%AI5_Begin_NonPrinting\nNp\n");
            for b in &self.brush_set.written {
                objects.push_str(&plugin_object(b.plugin, &b.brush.name, &b.params));
            }
            objects.push_str("%AI5_End_NonPrinting--\n");
        }
        (art, objects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::{CharStyle, StrokeAlign, TextObject};

    /// A hidden path with a subpath that has no points: the reader gives it back without that subpath, and shown
    /// where it is the art of an opacity mask. The objects that share a mask share the changed one.
    #[test]
    fn brush_art_in_shared_masks_is_changed_to_what_the_reader_gives() {
        use craft_geom::{Rect, shapes};
        use vectorcraft_doc::shared_mask_art::{read_each, rows, shared_levels};

        let mut path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        path.subpaths.insert(0, SubPath::polyline(&[], false));
        let mut doc = Document::new(100.0, 100.0);
        let mut hidden = Node::path(doc.alloc_id(), path, Appearance::default());
        hidden.visible = false;
        for row in rows(&mut doc, &hidden) {
            let mut art = row.art;
            as_read(&mut art, &mut ChangedMasks::default());
            let masked = row.shared > 0 || row.copies > 1;
            let paths = read_each(&art, |n| n.path_data().map(|p| (p.subpaths.len(), n.visible)));
            assert_eq!(paths, vec![(1, masked); row.copies], "{}", row.name);
            assert_eq!(shared_levels(&art), row.shared, "{}", row.name);
        }
    }

    /// The brush section treats a real object stroke as its own art even when its type shares an
    /// id with type whose character stroke moved to the object on the layers.
    #[test]
    fn brush_art_keeps_its_object_stroke_when_layer_type_shares_its_id() {
        let mut doc = Document::new(200.0, 100.0);
        let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 2.0, stroke_align: StrokeAlign::Inside, ..CharStyle::default() };
        let text = TextObject::point(Point::new(20.0, 60.0), "Type", style);
        let id = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), usize::MAX, Node::new(id, NodeKind::Text(Box::new(text)))).unwrap();
        let (promoted, ids) = super::super::with_own_strokes(&doc).unwrap();

        let text = TextObject::point(Point::new(20.0, 60.0), "Brush", CharStyle::default());
        let mut art = Node::new(id, NodeKind::Text(Box::new(text)));
        art.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(Paint::solid(Color::BLACK), 2.0)));
        let brush = Scatter { art, ..Scatter::default() };
        let mut writer = Writer::new(&promoted, Affine::IDENTITY, (0.0, 0.0));
        writer.own_strokes.clone_from(&ids);

        // Brush definitions reject type before this step. At the section boundary, the real object
        // stroke requires outlines and a warning, so the section is rejected. Moving the stroke
        // to the characters would silently let the section through.
        let before = super::super::TYPE_OUTLINED.get();
        assert!(writer.brush_art_section("Brush Art 1", &brush.art, Affine::IDENTITY).is_none());
        assert_eq!(super::super::TYPE_OUTLINED.get(), before + 1);
        assert_eq!(writer.own_strokes, ids);
    }
}
