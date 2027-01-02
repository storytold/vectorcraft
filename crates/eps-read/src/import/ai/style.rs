//! Art styles (`%AI9_BeginArtStyles`; not publicly documented): the appearance an object's
//! `1 (style) XW` names, a tree of filters. A compound filter (`/CompoundFilter :`) holds the
//! filters after it until the `;` that closes it; a basic one (`/BasicFilter :`) ends at its
//! `/Part ,`:
//!
//! ```text
//! /KnownStyle :
//! (name) /Name ,
//! /ActiveStyle :
//! /CompoundFilter :
//! (Chain Style Filter) 0 0 /Filter ,      the object: its effects, its stack, its transparency
//! 1 /Visible ,
//! /BasicFilter :
//! (Adobe Deform) 1 0 /Filter ,            an effect on the whole object
//! … /Part ,
//! /CompoundFilter :
//! (Stack Style Filter) 0 0 /Filter ,      its fills and strokes, the top one first
//! … (Stroke Style Filter) … /Part ,       a stroke with no effects of its own
//! /CompoundFilter :
//! (Chain Style Filter) 0 0 /Filter ,      a fill with effects and a transparency of its own
//! … (Adobe Offset Path) … (Fill Style Filter) … (Adobe Transform) … (Blend Style Filter) …
//! ;
//!  /Part ,
//! … (Conduit Filter) …                    the object's contents (type's characters, a group's members)
//! ;
//!  /Part ,
//! (Blend Style Filter) …                  the object's own transparency (written on its look too)
//! ;
//! ```
//!
//! A fill's style paints with a colour (`c m y k r g b Xa`), a pattern (`(name) … [matrix] p`) or a
//! gradient (`Bb` … `flag (name) x y angle length … Bg` … `BB`); `stroke fill Xd` says whether it
//! paints at all. A blend filter's `mode opacity isolate knockout shape Xy` is its transparency.
//!
//! A style with no filters is one paint (`/SimpleStyle :` … `/Paint ;` in place of `/ActiveStyle`):
//! the fill's and stroke's colors and the stroke's style as an object's own paint operators write
//! them, `stroke fill Xd` turning each on, and an `Xy` for its transparency. A gradient is a
//! gradient instance as on an object: `Bb` … `flag (name) x y angle length … Bg` … `Xm` … `Bm` … `BB`.
//!
//! A stroke with a Calligraphic or Art brush is its own basic filter, `(Adobe Calligraphic Brush
//! Tool)` or `(Adobe ArtOnPath Brush Tool)`, with its stroke's style, the brush's settings for the
//! object and an Art brush's width along the path as entries (see [`super::brush`]).
//!
//! A stroke aligned inside or outside its path (Stroke panel › Align Stroke,
//! https://helpx.adobe.com/illustrator/desktop/draw-and-paint/use-strokes/stroke-panel-options.html)
//! is its own basic filter too, `(Adobe Stroke Offset)`, with its stroke's style and
//! `StrokeOffsetInside` (1: inside, 0: outside, as its `DisplayString` names it) as entries.
//! Without that entry, or with it as anything but a `/Bool` 0 or 1, which side it paints isn't
//! known and the style isn't plain (its objects keep their drawn look).
//!
//! A stroke's style paints with a pattern as a fill's does, `(name) … [matrix] P`, and with a
//! gradient in an instance on the stroke, `1 Bb` … `flag (name) x y angle length … Bg` … `BB`.
//!
//! A fill with a freeform gradient is its own basic filter, `(Smooth Shading Style Filter)`, with
//! the gradient's points and lines as an entry (see [`freeform`]).
//!
//! A style is *plain* when every filter in it is one read here: fills and strokes (in a colour, a
//! gradient or a pattern; fills with a freeform gradient too; strokes with a Calligraphic or Art brush or aligned inside or outside too), each with its own
//! transparency and effects, and the effects of
//! [`effect`]. Such objects are read as themselves with an appearance of those fills, strokes and
//! effects (a path's stack of several fills and strokes when its drawn look places each of its
//! gradients, those along or across a stroke aside, which the path places); others keep their drawn
//! look. A gradient on a stroke is read on type, in graphic styles and in a path's stack. Effect › Pathfinder effects (`(Adobe Pathfinder)` in the
//! object's chain) are read on a group with no fills or strokes of its own, which keeps its members.
//! One listed before the chain's stack applies to the members, and one after it to what the stack paints
//! ([`after_paint`]).

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Dash, Effect, Knockout, LineCap, LineJoin, StrokeAlign, StrokeGradientMode, WidthProfile, random_transform};
use vectorcraft_effects::{PATHFINDER_AFTER_PAINT, PATHFINDER_EFFECT_PRECISION, PathfinderEffectOptions, is_pathfinder};

use super::brush::PathBrush;
use super::lex::{Lexer, Tok};
use super::obj::{self, Names, V};
use super::paint;

const GLOW: &str = "Adobe Outer Glow"; // brand-ok: the filter's name in the files
const INNER_GLOW: &str = "Adobe Inner Glow"; // brand-ok: the filter's name in the files
const FEATHER: &str = "Adobe Fuzzy Mask"; // brand-ok: the filter's name in the files
const SHADOW: &str = "Adobe Drop Shadow"; // brand-ok: the filter's name in the files
const ROUND_CORNERS: &str = "Adobe Round Corners"; // brand-ok: the filter's name in the files
const SCRIBBLE: &str = "Adobe Scribble Fill"; // brand-ok: the filter's name in the files
const EXPAND_VERSION: &str = "Adobe Effect Expand Before Version"; // brand-ok: the key's name in the files
const DEFORM: &str = "Adobe Deform"; // brand-ok: the filter's name in the files
const OFFSET: &str = "Adobe Offset Path"; // brand-ok: the filter's name in the files
/// Effect › Path › Outline Object.
const OUTLINE_TYPE: &str = "Adobe Outline Type"; // brand-ok: the filter's name in the files
const OUTLINE_STROKE: &str = "Adobe Outline Stroke"; // brand-ok: the filter's name in the files
const TRANSFORM: &str = "Adobe Transform"; // brand-ok: the filter's name in the files
const FREE_DISTORT: &str = "Adobe Free Distort"; // brand-ok: the filter's name in the files
const PUCKER_BLOAT: &str = "Adobe Punk and Bloat"; // brand-ok: the filter's name in the files
const TWEAK: &str = "Adobe Scribble and Tweak"; // brand-ok: the filter's name in the files
const TWIST: &str = "Adobe Twirl"; // brand-ok: the filter's name in the files
const ZIG_ZAG: &str = "Adobe Zigzag"; // brand-ok: the filter's name in the files
const GAUSSIAN: &str = "Adobe PSL Gaussian Blur"; // brand-ok: the filter's name in the files
const BAS_RELIEF: &str = "PSAdapter_plugin_BsRl";
const SHAPE_EFFECTS: &str = "Adobe Shape Effects"; // brand-ok: the filter's name in the files
const PATHFINDER: &str = "Adobe Pathfinder"; // brand-ok: the filter's name in the files
const CROP_MARKS: &str = "Adobe Trim Marks"; // brand-ok: the filter's name in the files
const RASTERIZE: &str = "Adobe Rasterize"; // brand-ok: the filter's name in the files

/// A stroke aligned inside or outside its path (Stroke panel › Align Stroke).
const STROKE_OFFSET: &str = "Adobe Stroke Offset"; // brand-ok: the filter's name in the files
const CALLIGRAPHIC: &str = "Adobe Calligraphic Brush Tool"; // brand-ok: the filter's and plug-in's name in the files
const ART_BRUSH: &str = "Adobe ArtOnPath Brush Tool"; // brand-ok: the filter's and plug-in's name in the files

const CHAIN: &str = "Chain Style Filter";
const STACK: &str = "Stack Style Filter";
const FILL: &str = "Fill Style Filter";
const STROKE: &str = "Stroke Style Filter";
/// A fill with a freeform gradient ([`freeform`]).
const FREEFORM: &str = "Smooth Shading Style Filter";
const CONDUIT: &str = "Conduit Filter";
const BLEND: &str = "Blend Style Filter";

/// The warp styles by their number in `DeformStyle` (Effect › Warp's list, from 1).
const WARPS: [&str; 15] = [
    "warp.arc",
    "warp.arcLower",
    "warp.arcUpper",
    "warp.arch",
    "warp.bulge",
    "warp.shellLower",
    "warp.shellUpper",
    "warp.flag",
    "warp.wave",
    "warp.fish",
    "warp.rise",
    "warp.fisheye",
    "warp.inflate",
    "warp.squeeze",
    "warp.twist",
];

/// The warp style (`arc`, `arcLower`, …) numbered `n` in `DeformStyle`.
pub(super) fn warp_style(n: i64) -> Option<&'static str> {
    let id = WARPS.get(usize::try_from(n.checked_sub(1)?).ok()?)?;
    id.strip_prefix("warp.")
}

/// The number `DeformStyle` gives warp style `style` (`arc`, `arcLower`, …), from 1.
pub fn warp_number(style: &str) -> Option<i64> {
    let at = WARPS.iter().position(|id| id.strip_prefix("warp.") == Some(style))?;
    i64::try_from(at + 1).ok()
}

/// The Effect › Pathfinder effects by the `Command` number of their filter. `Command` 0 is Add
/// (https://community.adobe.com/questions-652/liveeffect-xml-effect-is-added-under-the-object-795137);
/// the numbers 1 to 11 are VectorCraft's own reader rules, learned from saved files. Trap (12) isn't
/// read.
const PATHFINDER_COMMANDS: [&str; 12] = [
    "pathfinder.add",
    "pathfinder.intersect",
    "pathfinder.exclude",
    "pathfinder.subtract",
    "pathfinder.minusBack",
    "pathfinder.divide",
    "pathfinder.outline",
    "pathfinder.trim",
    "pathfinder.merge",
    "pathfinder.crop",
    "pathfinder.hardMix",
    "pathfinder.softMix",
];

/// The `Command` number of Effect › Pathfinder effect `id` ([`PATHFINDER_COMMANDS`]).
pub fn pathfinder_command(id: &str) -> Option<i64> {
    let at = PATHFINDER_COMMANDS.iter().position(|known| *known == id)?;
    i64::try_from(at).ok()
}

/// The keys of an Effect › Pathfinder filter's dictionary besides `Command` and `DisplayString`,
/// each with its kind and, but for the three Pathfinder Options, the one value read: Soft Mix's mix
/// and the Trap settings. Every operation needs each of them at this value, even where the operation
/// doesn't use it, except that Soft Mix reads a `Mix` from 0.01 to 1 as its Mixing Rate
/// (VectorCraft's own reader rule, learned from saved files: the rate is `Mix` times 100, within the
/// effect's 1 to 100; a saved `Mix` outside that range keeps the drawn look). The options are read
/// by [`pathfinder_options`].
const PATHFINDER_OPTIONS: [(&str, Kind, Option<f64>); 12] = [
    ("ConvertCustom", Kind::Bool, Some(1.0)),
    ("ExtractUnpainted", Kind::Bool, None),
    ("Mix", Kind::Real, Some(0.5)),
    ("Precision", Kind::Real, None),
    ("RemovePoints", Kind::Bool, None),
    ("TrapAspect", Kind::Real, Some(1.0)),
    ("TrapConvertCustom", Kind::Bool, Some(0.0)),
    ("TrapMaxTint", Kind::Real, Some(1.0)),
    ("TrapReverse", Kind::Bool, Some(0.0)),
    ("TrapThickness", Kind::Real, Some(0.25)),
    ("TrapTint", Kind::Real, Some(0.4)),
    ("TrapTintTolerance", Kind::Real, Some(0.05)),
];

/// The `Precision` that stands for the default precision of a Pathfinder effect.
const DEFAULT_PRECISION: f64 = 10.0;

/// The micrometers in a point: the unit of `Precision`.
const MICROMETERS: f64 = 25_400.0 / 72.0;

/// `points` with at most 6 decimals: what the 4 decimals of a written `Precision` keep of a precision.
fn precision_points(points: f64) -> f64 {
    (points * 1e6).round() / 1e6
}

/// The `Precision` of a Pathfinder effect with a precision of `points`: its micrometers, or
/// [`DEFAULT_PRECISION`] for the default precision.
pub fn pathfinder_precision(points: f64) -> f64 {
    let points = precision_points(points);
    if points == PathfinderEffectOptions::default().precision { DEFAULT_PRECISION } else { points * MICROMETERS }
}

/// Does Effect › Pathfinder effect `id` use Divide and Outline Will Remove Unpainted Artwork?
pub fn pathfinder_removes_unpainted(id: &str) -> bool {
    matches!(id, "pathfinder.divide" | "pathfinder.outline")
}

/// A plain style's paint, as the object comes in.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ArtStyle {
    /// Full ink definitions supplied by its paint operators.
    pub named: Vec<paint::Named>,
    /// The style reads as [`Self::items`] and [`Self::effects`]: false for one with Convert to Shape on
    /// a fill or stroke, which only paths and compound paths read ([`Self::path_warp`]).
    pub plain: bool,
    /// It is one fill and one stroke at most, none of them [`Self::uneven`], in solid colours or, for the fill, the object's own gradient, with
    /// no transparency or effects of their own, and only Drop Shadow, Inner Glow, Outer Glow,
    /// Feather, Round Corners, Scribble, Convert to Shape, the Path effects (Offset Path, Outline Object, Outline Stroke),
    /// Bas Relief read from its settings block, Gaussian Blur (but an object other than type whose
    /// style paints a gradient that isn't its own keeps its drawn look: `read::ops`' `styled`; and only
    /// where no effect that reshapes the object is listed after the blur: [`blur_in_order`]), Crop Marks
    /// or Rasterize alone and
    /// some Distort & Transform effects ([`any_object_takes`]) on the object
    /// (and Pathfinder effects when it has no fills or strokes): what any object is read with. Type takes the other plain styles too (its drawn look
    /// can't be retyped), paths and compound paths [`Self::stacked`] and [`Self::path_warp`] ones; other objects keep their drawn look, which is the app's own rendering.
    pub simple: bool,
    /// A Stroke Style filter in it has a variable width written as one centered array
    /// ([`centered_widths`]): an object other than type takes the style with its profile where it
    /// draws as its drawn look, or where that look is empty.
    pub centered: bool,
    /// It would be [`Self::simple`] but for being [`Self::centered`].
    pub uneven: bool,
    /// It is several fills and strokes in solid colours, gradients or patterns (strokes without a
    /// brush or a pattern), or one of them, each with its own visibility, opacity and blend mode, under
    /// only the effects any object takes that don't move the outline, under none that shows and
    /// reshapes it when a stroke has a gradient ([`gradient_strokes_unread`]), and under none when a pattern
    /// paints. A fill or stroke has no effects of its own, or [`RASTER_EFFECTS`] in any order where no
    /// pattern paints and no effect shows on the object. It is what a path or compound path is read with when each gradient and pattern is
    /// placed as its drawn look has it (`read::ops`' `styled`), but a gradient along or across a stroke,
    /// which the path places (`read::ops`' `stroke_gradient`).
    pub stacked: bool,
    /// It has a Warp on the whole object or an effect on a fill or stroke, [`MAX_PATH_WARPS`] of them at
    /// most, over fills and strokes in solid colors or gradients, but no freeform one (strokes without a
    /// brush, a gradient, a pattern or [`Self::centered`] widths). The fills and strokes have only the
    /// effects [`row_takes`] names; the object has only Warps and the effects any object takes that
    /// don't move the outline, a blur only where it draws in the file's order ([`blur_in_order`]). It is
    /// what a path or compound path is read with when these effects draw as its drawn look and each
    /// gradient is placed as that look has it (`read::ops`' `styled`). With Convert to Shape on a fill or
    /// stroke it is not [`Self::plain`], and no other object is read with it.
    pub path_warp: bool,
    /// It is one or several Warps and Transforms (with copies too), in any order, on the whole object,
    /// alone or with [`RASTER_EFFECTS`] in an order VectorCraft draws a blur in ([`blur_in_order`]), over
    /// fills and strokes that paint nothing and have no effects of their own: what an image is read
    /// with when it draws with its Warps and Transforms as its drawn look (`read::ops`' `styled`).
    pub image_shape: bool,
    /// Its fills and strokes, bottom first.
    pub items: Vec<StyleItem>,
    /// Each item's own visibility, transparency and effects, in the order of [`Self::items`], or of
    /// [`Self::one_paint`]'s.
    pub looks: Vec<ItemLook>,
    /// The object's live effects, in the order they apply.
    pub effects: Vec<Effect>,
    /// A visible inner glow with no color in the file.
    pub default_inner_glow: bool,
    /// How many of [`Self::items`] paint below the object's contents (`None`: none do).
    pub contents_index: Option<usize>,
    /// Its contents row is hidden (`0 /Visible`): the object's contents aren't drawn.
    pub contents_hidden: bool,
    /// The object's own opacity, blend mode, isolation and knockout (its blend filter), when the
    /// style has them.
    pub transparency: Option<(f32, BlendMode, bool, Knockout)>,
    /// The knockout shape flag from the same paint or filter as the object's transparency.
    pub transparency_knockout_shape: bool,
    /// [`Self::effects`] holds Effect › Pathfinder effects, which only a group is read with.
    pub pathfinder: bool,
    /// A style that is one paint (`/SimpleStyle :`, its paint's operators, `/Paint ;`), when that
    /// paint is a pattern: its [`StyleItem::Pattern`]. A text document's characters name such
    /// styles for their fills and strokes (`ate`). `None` for any other paint or style.
    pub simple_pattern: Option<StyleItem>,
    /// Its simple fill is a pattern and is not explicitly disabled, even when conversion fails.
    pub simple_pattern_fill: bool,
    /// A stroke it turns on paints with a pattern (`P`), even when that stroke isn't read.
    pub pattern_stroke: bool,
    /// A style that is one paint, when that paint is a colour with a swatch (a spot ink or a
    /// global process colour, `x`, `Xx`, `Xk`; Registration): the paint at its tint, linked to the
    /// swatch, with the named colour that makes the swatch (none for Registration). Only when the
    /// style's fill alone is on (`0 1 Xd`) and it sets no stroke colour or pattern, before or after. A text
    /// document's characters name such styles for their fills and strokes (`ate`), and keep only
    /// the colour's process values themselves. `None` for any other paint or style.
    pub simple_color: Option<(Paint, Option<paint::Named>)>,
    /// A style that is one paint, when that paint is a fill's gradient instance (`Bb` … `BB`) with a
    /// matrix of its own (`Xm` or `Bm`), which places it in art space: the instance. Only when the
    /// style's fill alone is on and it sets no stroke colour or pattern, as for
    /// [`Self::simple_color`]. A text document's characters name such styles for their fills and
    /// strokes (`ate`). `None` for any other paint or style.
    pub simple_gradient: Option<paint::Instance>,
    /// A style that is one paint: its fill and stroke, bottom first, each there when its
    /// `stroke fill Xd` turns it on (none when neither is on). `Err` when it turns on a fill or
    /// stroke whose paint isn't read here (a gradient that names no swatch or isn't in a gradient
    /// instance, a pattern that names none, a color that isn't read) or has
    /// no `Xd`. `None` for a style with filters, whose paint is [`Self::items`].
    pub one_paint: Option<Result<Vec<StyleItem>, ()>>,
    /// One of its fills or strokes overprints (`1 O`, `1 R`), which its items don't say.
    pub overprint: bool,
    /// Its opacity and mask, or those of one of its items, define the knockout shape, which
    /// [`Self::transparency`] and [`Self::looks`] don't say.
    pub knockout_shape: bool,
    /// The style as it reads without the effects on the object that aren't read, when those are all that
    /// keeps it from being [`Self::plain`]: what an object with no drawn look in the file takes
    /// (`read::ops`' `style_without_look`).
    pub without_unread: Option<Box<Self>>,
    /// What can be read of a style that isn't [`Self::plain`], or whose [`Self::one_paint`] isn't read,
    /// which the Graphic Styles panel takes (`read::ops`' `part_of_art_style`). `None` for the others.
    pub partial: Option<Box<PartialStyle>>,
    /// Its fills, strokes and effects, as what makes the style counts them ([`Self::parts`]).
    pub counted: usize,
    /// Its effects on the object have a Transform that makes copies ([`transforms_copies`]).
    pub copied: bool,
}

/// What a fill that isn't read is called in [`PartialStyle::left_out`].
pub(super) const A_FILL: &str = "a fill";
/// What a stroke that isn't read is called in [`PartialStyle::left_out`].
pub(super) const A_STROKE: &str = "a stroke";
/// What an arrowhead that isn't read is called in [`PartialStyle::left_out`].
pub(super) const AN_ARROWHEAD: &str = "an arrowhead";

/// The parts a style goes without, in the order they were found, each once.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PartNames {
    /// Names in insertion order. Use [`Self::add`] to add them.
    pub names: Vec<String>,
    seen: HashSet<String>,
}

impl PartNames {
    /// Adds `name`, unless it is there already.
    pub fn add(&mut self, name: impl Into<String>) {
        let name = name.into();
        if self.seen.insert(name.clone()) {
            self.names.push(name);
        }
    }
}

/// An art style without the fills, strokes and effects that aren't read.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PartialStyle {
    /// The rest of the style, which is [`ArtStyle::plain`]. One with Convert to Shape on a fill or
    /// stroke is plain here too.
    pub style: ArtStyle,
    /// What was left out, each once: an effect by the title the file gives it, or a fill or stroke.
    pub left_out: Vec<String>,
    /// Is a fill or stroke among them?
    pub paint_left_out: bool,
    /// Is one that paints with a pattern?
    pub pattern_left_out: bool,
}

impl ArtStyle {
    /// How many fills, strokes and effects an object that takes it holds, one at least.
    pub fn parts(&self) -> usize {
        self.counted.max(1)
    }

    /// Do its effects move the object's outline (Transform, Twist, Free Distort)?
    pub fn moves_outline(&self) -> bool {
        self.effects.iter().any(moves_outline)
    }

    /// Are its effects ones that an envelope takes: none that moves its outline or is a Pathfinder?
    pub fn reads_on_envelopes(&self) -> bool {
        !self.pathfinder && !self.moves_outline()
    }

    /// Does a fill or stroke of it paint with a pattern?
    pub fn patterned(&self) -> bool {
        self.simple_pattern_fill || self.pattern_stroke || self.items.iter().any(|item| matches!(item, StyleItem::Pattern { .. }))
    }

    /// Does it paint with a pattern under a visible Scribble, on the object or on a fill or stroke?
    /// A graphic style like that isn't read.
    pub fn scribbled_pattern(&self) -> bool {
        self.patterned()
            && self.effects.iter().chain(self.looks.iter().flat_map(|look| &look.effects)).any(|e| e.visible && e.id == "stylize.scribble")
    }

    /// Does it paint a stroke with a gradient whose place its drawn look can't tell? Type isn't read
    /// with such a style. A Free Distort or a Warp, on the object or on one fill or stroke, bends it, so
    /// the look has it where the effect left it. [`super::type_places`] finds the place of one that a
    /// Transform moves or that paints another fill or stroke too. The path places a gradient along or across
    /// a stroke, so another fill or stroke may have that one too.
    pub fn unplaced_gradient_stroke(&self) -> bool {
        let bends = |e: &Effect| e.visible && (e.id == "distort.freeDistort" || e.id.starts_with("warp."));
        self.items.iter().any(gradient_stroke) && self.effects.iter().chain(self.looks.iter().flat_map(|l| &l.effects)).any(bends)
    }
}

/// Does `e` move the object's outline (Transform, Twist, Free Distort)?
pub(super) fn moves_outline(e: &Effect) -> bool {
    matches!(e.id.as_str(), "distort.transform" | "distort.twist" | "distort.freeDistort")
}

// A stroke takes about 300 bytes and the other items about 100; a style holds a few of each.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub(super) enum StyleItem {
    Fill(Paint),
    /// A fill with a freeform gradient, placed by the object's box.
    Freeform(freeform::FreeformFill),
    /// A fill with a gradient: the swatch `name` at `angle` degrees, fitted to the object (the
    /// object's own gradient when it is the style's only one).
    Gradient {
        name: Option<String>,
        angle: f64,
    },
    /// A fill with pattern swatch `name`, its space taken to art space by `matrix`; `controls`, the
    /// numbers before the matrix, apply first when the pattern was defined in the version 7 form.
    Pattern {
        name: String,
        matrix: Option<[f64; 6]>,
        controls: Vec<f64>,
    },
    Stroke {
        paint: Paint,
        width: f64,
        cap: LineCap,
        join: LineJoin,
        miter: f64,
        dash: Option<Dash>,
        profile: Option<WidthProfile>,
        /// Which side of the path it paints (centred, or inside or outside a closed path).
        align: StrokeAlign,
        /// How the gradient it paints with is laid out (`Within` for another paint).
        gradient_mode: StrokeGradientMode,
        /// A brush: its name, and its settings for this object.
        brush: Option<(String, PathBrush)>,
        /// Its arrowheads, as symbols of the file (`None`: it has none).
        arrows: Option<Box<StrokeArrows>>,
        /// The pattern swatch it paints with, as [`Self::Pattern`] names and places it: `paint` is
        /// then that swatch by its name in the file, unplaced, until `read::ops` places it.
        pattern: Option<StylePattern>,
    },
}

/// A pattern a style paints with: the swatch's name, the matrix that takes its space to art space,
/// and the numbers before the matrix ([`StyleItem::Pattern`]).
pub(super) type StylePattern = (String, Option<[f64; 6]>, Vec<f64>);

/// A stroke's arrowheads: each end's symbol (`/GObjRef : (name) /SymbolArt ; (BSArrowBeginSymbol)`
/// or `(BSArrowEndSymbol)` in the stroke's dictionary) by its name in the file, with its scale in
/// percent (`BSArrowBeginScale`, `BSArrowEndScale`; 100 without one). The symbol's art is the head
/// and a sample of the line it ends, which `read::ops` reads into a head once the symbols are read.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct StrokeArrows {
    pub start: Option<(String, f64)>,
    pub end: Option<(String, f64)>,
}

impl StrokeArrows {
    /// The names of the symbols, start first.
    pub fn symbols(&self) -> impl Iterator<Item = &str> {
        [&self.start, &self.end].into_iter().flatten().map(|(name, _)| name.as_str())
    }
}

/// The arrowhead entries of a stroke's dictionary that [`stroke_arrows`] reads. Beside heads, any
/// other entry whose key starts with `BSArrow` isn't read, so the stroke keeps its drawn look.
const ARROW_ENTRIES: [&str; 4] = ["BSArrowBeginSymbol", "BSArrowEndSymbol", "BSArrowBeginScale", "BSArrowEndScale"];

/// The entries of [`ARROW_ENTRIES`] for the head on a stroke's start and the one on its end: its symbol
/// and its scale.
const ARROW_ENDS: [(&str, &str); 2] = [("BSArrowBeginSymbol", "BSArrowBeginScale"), ("BSArrowEndSymbol", "BSArrowEndScale")];

/// The scales an arrowhead takes, in percent.
const ARROW_SCALES: std::ops::RangeInclusive<f64> = 1.0..=1000.0;

/// A fill's or stroke's own state in the stack.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ItemLook {
    pub visible: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    pub effects: Vec<Effect>,
    /// The fill or stroke overprints (`1 O`, `1 R`) in the graphic style and on objects that take the style.
    pub overprint: bool,
}

impl Default for ItemLook {
    fn default() -> Self {
        Self { visible: true, opacity: 1.0, blend: BlendMode::Normal, effects: vec![], overprint: false }
    }
}

/// How a filter's dictionary writes an entry: `value /Int (key) ,`, `/Real`, `/Bool`, a fill's
/// style (`/FillStyle : … /Def ; (key) ,`), or anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Int,
    Real,
    Bool,
    Fill,
    Other,
}

#[derive(Debug)]
struct Filter {
    named: Vec<paint::Named>,
    name: String,
    /// The name its effect or brush has in the menus of the app that wrote it (`(title) /Title ,`).
    title: Option<String>,
    visible: bool,
    /// The compound filter it is in (`None`: the style's first).
    parent: Option<usize>,
    compound: bool,
    params: HashMap<String, f64>,
    /// How each key of its dictionary is written.
    kinds: HashMap<String, Kind>,
    /// A key of its dictionary is written more than once.
    repeated: bool,
    /// Its dictionary's arrays (`/Array : v /Real , … ; (key) ,`), by key.
    arrays: HashMap<String, Vec<f64>>,
    fill: Option<Paint>,
    stroke: Option<Paint>,
    width: f64,
    cap: LineCap,
    join: LineJoin,
    miter: f64,
    dash: Option<Dash>,
    /// `stroke fill Xd`.
    paints: (bool, bool),
    /// The stroke's `R` and the fill's `O`.
    overprint: (bool, bool),
    /// The fifth number of its `Xy`: its opacity and mask define the knockout shape.
    knockout_shape: bool,
    gradient: bool,
    /// The gradient's swatch and angle (`Bg`).
    gradient_of: Option<(Option<String>, f64)>,
    /// Inside a gradient instance on the stroke (`1 Bb` … `BB`).
    in_stroke_instance: bool,
    /// The swatch (`None` when its name isn't read) and angle of a gradient on the stroke, when it is
    /// the stroke's last paint.
    stroke_gradient: Option<(Option<String>, f64)>,
    /// Whether it has a gradient that isn't on the stroke.
    fill_gradient: bool,
    /// `(name) … [matrix] p`, and the numbers between the name and the matrix.
    pattern: Option<StylePattern>,
    /// The same for the stroke, `(name) … [matrix] P`, when it is the stroke's last paint.
    stroke_pattern: Option<StylePattern>,
    /// The stroke's last paint is a pattern whose operands aren't read.
    stroke_pattern_unread: bool,
    /// The fill's last paint is a pattern, even if its operands aren't read.
    fill_pattern_last: bool,
    /// Its last fill paint, which replaces those before it.
    fill_last: LastPaint,
    /// Its freeform gradient (`/SmoothShadingStyle :`), `Err` when it isn't read.
    freeform: Option<Result<freeform::FreeformFill, ()>>,
    /// It says it paints the stroke (`2 /FillOrStroke ,`).
    on_stroke: bool,
    /// The plug-in object it refers to (`/GObjRef : (name) (plug-in) /PluginObject`): its name and
    /// plug-in name.
    plugin_object: Option<(String, String)>,
    /// The symbols its dictionary refers to (`/GObjRef : (name) /SymbolArt ; (key) ,`): each one's
    /// name, by key.
    symbols: HashMap<String, String>,
    /// `mode opacity … Xy`.
    xy: Option<(usize, f32)>,
    /// `… isolate knockout … Xy`.
    xy_group: Option<(bool, Knockout)>,
    /// Its settings block's bytes (`/Binary : /ASCII85Decode ,`), `Err` when it isn't read.
    data: Option<Result<Vec<u8>, ()>>,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            named: Vec::new(),
            name: String::new(),
            title: None,
            visible: true,
            parent: None,
            compound: false,
            params: HashMap::new(),
            kinds: HashMap::new(),
            repeated: false,
            arrays: HashMap::new(),
            fill: None,
            stroke: None,
            width: 1.0,
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            miter: 10.0,
            dash: None,
            paints: (false, false),
            overprint: (false, false),
            knockout_shape: false,
            gradient: false,
            gradient_of: None,
            in_stroke_instance: false,
            stroke_gradient: None,
            fill_gradient: false,
            pattern: None,
            stroke_pattern: None,
            stroke_pattern_unread: false,
            fill_pattern_last: false,
            fill_last: LastPaint::None,
            freeform: None,
            on_stroke: false,
            plugin_object: None,
            symbols: HashMap::new(),
            xy: None,
            xy_group: None,
            data: None,
        }
    }
}

impl Filter {
    /// Has its dictionary an entry `key` already: a value, an array or the settings block?
    fn holds(&self, key: &str) -> bool {
        self.kinds.contains_key(key) || self.arrays.contains_key(key) || (key == "data" && self.data.is_some())
    }

    /// Keeps that its dictionary holds `key` written as `kind`.
    fn hold(&mut self, key: String, kind: Kind) {
        self.repeated |= self.holds(&key);
        self.kinds.insert(key, kind);
    }

    /// Keeps the array `values` that its dictionary holds under `key`.
    fn hold_array(&mut self, key: String, values: Vec<f64>) {
        self.repeated |= self.holds(&key);
        self.arrays.insert(key, values);
    }

    /// Does a fill or stroke it turns on overprint?
    fn overprints(&self) -> bool {
        (self.paints.0 && self.overprint.0) || (self.paints.1 && self.overprint.1)
    }

    /// Does a fill or stroke it turns on paint with a pattern, one whose operands aren't read included?
    fn paints_pattern(&self) -> bool {
        (self.paints.0 && (self.stroke_pattern.is_some() || self.stroke_pattern_unread)) || (self.paints.1 && self.fill_pattern_last)
    }
}

/// Whether the paint item overprints according to its stroke or fill flag.
fn item_overprints(item: &StyleItem, (stroke, fill): (bool, bool)) -> bool {
    if matches!(item, StyleItem::Stroke { .. }) { stroke } else { fill }
}

/// Which paint a filter's paint operators set last.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LastPaint {
    None,
    Color,
    Gradient,
    Pattern,
}

/// Most filters read in one style.
const MAX_FILTERS: usize = 4096;
/// The most Warps on the object and effects on its fills and strokes, counted together, in a style that
/// a path or compound path is read with ([`ArtStyle::path_warp`]): each is worked out when the object
/// is compared with its drawn look.
pub const MAX_PATH_WARPS: usize = 32;

/// Most entries read from a style list.
pub const MAX_LISTED: usize = 4096;
/// The longest style name read from a style list, in bytes.
pub const MAX_LISTED_NAME: usize = 1024;

/// The style list (`%AI9_BeginArtStyleList`, between its markers): one literal string per style,
/// the Graphic Styles panel's order. Each name is its string's bytes, escapes undone; other tokens,
/// a string the data ends inside and names past [`MAX_LISTED_NAME`] are left out.
pub(super) fn art_style_list(data: &[u8]) -> Vec<Vec<u8>> {
    let mut names = vec![];
    let mut lex = Lexer::new(data);
    loop {
        let before = lex.offset();
        if names.len() >= MAX_LISTED {
            break;
        }
        let Some(t) = lex.next_token() else { break };
        // The lexer stops a string at its closing `)` or at the end of the data.
        let closed = lex.offset() < data.len() || data.get(before..).is_some_and(closes);
        if let Tok::Str(s) = t.tok
            && closed
            && s.len() <= MAX_LISTED_NAME
        {
            names.push(s);
        }
    }
    names
}

/// Does the first literal string in `data` end with its own `)` (not an escaped one or one that
/// closes a nested pair)?
fn closes(data: &[u8]) -> bool {
    let Some(start) = data.iter().position(|b| *b == b'(') else { return false };
    let mut depth = 0usize;
    let mut bytes = data.iter().skip(start + 1);
    while let Some(b) = bytes.next() {
        match b {
            b'\\' => {
                bytes.next();
            }
            b'(' => depth += 1,
            b')' if depth == 0 => return true,
            b')' => depth -= 1,
            _ => {}
        }
    }
    false
}

#[cfg(any(test, feature = "work-count"))]
thread_local! {
    /// How many times [`art_styles_at`] has parsed a section on this thread.
    pub static ART_STYLE_PARSES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The raster effects resolution of a file that doesn't say, in pixels per inch: the one
/// `Document::new` starts with.
pub(super) const DEFAULT_PPI: f64 = 72.0;

/// The Gaussian Blur radius, in points, for each unit of a saved `blur` in a file whose raster
/// effects resolution is `ppi`: the file has the blur's standard deviation in pixels at that
/// resolution, and the effect's radius is two standard deviations.
fn blur_radius_per_unit(ppi: f64) -> f64 {
    2.0 * 72.0 / ppi
}

/// [`art_styles_at`] with [`DEFAULT_PPI`] the resolution.
#[cfg(test)]
pub(super) fn art_styles(data: &[u8]) -> HashMap<String, ArtStyle> {
    art_styles_at(data, DEFAULT_PPI)
}

/// [`art_styles_in`], names read in the default encoding.
pub(super) fn art_styles_at(data: &[u8], ppi: f64) -> HashMap<String, ArtStyle> {
    #[cfg(any(test, feature = "work-count"))]
    ART_STYLE_PARSES.set(ART_STYLE_PARSES.get() + 1);
    art_styles_in(data, &mut Names::default(), ppi, StyleWriter::default())
}

/// What [`art_styles_in`] has to know of the program that wrote a section. Another app: the default.
#[derive(Clone, Copy, Default)]
pub(super) struct StyleWriter {
    /// VectorCraft wrote the data ([`after_paint`]).
    pub own: bool,
    /// The section's Scribbles have their angles clockwise ([`crate::ai_editing::SCRIBBLE_ANGLES`]).
    pub clockwise_scribbles: bool,
}

/// The styles of the section `data` (between its markers), by name: the names of the styles and of
/// the colours, gradients and patterns they paint with read by `names`, and the blurs' radii at the
/// raster effects resolution `ppi` (NaN when the file's isn't read: its blurs aren't either).
pub(super) fn art_styles_in(data: &[u8], names: &mut Names, ppi: f64, writer: StyleWriter) -> HashMap<String, ArtStyle> {
    let StyleWriter { own, clockwise_scribbles } = writer;
    let mut styles = HashMap::new();
    let mut name: Option<String> = None;
    let mut filters: Vec<Filter> = vec![];
    let mut operands: Vec<V> = vec![];
    // The compound filters not yet closed, the kind the next `/Filter` is, and whether a basic
    // filter's dictionaries are being read (their `;` close those, not a compound filter).
    let mut open: Vec<usize> = vec![];
    let mut pending: Option<bool> = None;
    let mut in_basic = false;
    // A style that is one paint being read, and its pattern or swatch colour so far.
    let mut simple: Option<SimplePaint> = None;
    // The same style's paint operators so far.
    let mut one_paint: Option<OnePaint> = None;
    let mut finish = |name: Option<String>, filters: &mut Vec<Filter>, simple: SimplePaint, one_paint: Option<OnePaint>| {
        if let Some(name) = name {
            for f in filters.iter_mut().filter(|f| f.name == GAUSSIAN) {
                // A blur that is off draws nothing, so it doesn't need the file's resolution to be read.
                let ppi = if ppi.is_nan() && !f.visible { DEFAULT_PPI } else { ppi };
                if let Some(blur) = f.params.get_mut("blur") {
                    *blur *= blur_radius_per_unit(ppi);
                }
            }
            for f in filters.iter_mut().filter(|f| clockwise_scribbles && f.name == SCRIBBLE) {
                if let Some(angle) = f.params.get_mut("Angle") {
                    *angle = vectorcraft_doc::scribble::turned(*angle);
                }
            }
            // Only a style that is one paint holds a pattern, a gradient or a swatch colour for
            // type: one with filters as well paints with more than that.
            let SimplePaint { pattern, color, gradient, stroke_painted, .. } = if filters.is_empty() { simple } else { SimplePaint::default() };
            // The colour or gradient is the style's one paint: only its fill is on (`0 1 Xd`) and
            // nothing sets a stroke's colour or pattern.
            let filled = one_paint.as_ref().is_some_and(|one| one.xd && one.paint.paints == (false, true));
            let color = color.filter(|_| filled && !stroke_painted);
            let gradient = gradient.filter(|i| filled && !stroke_painted && !i.stroke && i.has_matrix());
            let mut st = ArtStyle { simple_pattern: pattern, simple_color: color, simple_gradient: gradient, ..style(filters, own) };
            if let Some(one) = one_paint.filter(|_| filters.is_empty()) {
                if let Some((mode, opacity)) = one.paint.xy {
                    let (isolate, knockout) = one.paint.xy_group.unwrap_or((false, Knockout::Off));
                    st.transparency = Some((opacity, super::read::blend_mode(mode), isolate, knockout));
                    st.transparency_knockout_shape = one.paint.knockout_shape;
                }
                st.named.extend(one.paint.named.iter().cloned());
                st.simple_pattern_fill = one.fill_pattern.is_some() && (!one.xd || one.paint.paints.1);
                st.pattern_stroke = one.stroke_unread && one.paint.stroke_pattern.is_some() && (!one.xd || one.paint.paints.0);
                (st.overprint, st.knockout_shape) = (one.paint.overprints(), one.paint.knockout_shape);
                let items = one.items();
                st.looks = one.looks(items.as_deref().unwrap_or_default());
                st.one_paint = Some(items);
                st.partial = one.partial(&st).map(Box::new);
            }
            (st.counted, st.copied) = (part_count(&st), transforms_copies(&st.effects));
            styles.insert(name, st);
        }
        filters.clear();
    };
    let mut array: Option<Vec<V>> = None;
    let mut dict_array: Option<Vec<f64>> = None;
    // A paint style being read as a dictionary entry: its key follows its `/Def ;`.
    let mut style_entry: Option<Kind> = None;
    // A name of a basic filter's that may be an entry's type, with the string that follows it.
    let mut other_entry: Option<Option<String>> = None;
    // The last name was `/Binary`.
    let mut binary = false;
    // The fill color the section wrote last, which a freeform gradient's points leave out.
    let mut fill_color: Option<Color> = None;
    let mut lex = Lexer::new(data);
    while let Some(t) = lex.next_token() {
        if array.as_mut().is_some_and(|items| takes_number(items, &t.tok)) {
            continue;
        }
        let after_binary = binary;
        if let Tok::Name(n) = &t.tok {
            binary = *n == b"Binary";
        }
        match t.tok {
            Tok::Num(v) => operands.push(V::Num(v)),
            Tok::Str(s) | Tok::Hex(s) => {
                // The last value before the `,` is the key.
                if let Some(key) = other_entry.as_mut() {
                    *key = Some(String::from_utf8_lossy(&s).into_owned());
                }
                operands.push(V::Str(s));
            }
            // A basic filter's settings block: its bytes are on the comment lines the lexer skips.
            Tok::Name(b"ASCII85Decode") if after_binary && in_basic => {
                keep_block(&mut lex, data.len(), filters.last_mut());
                operands.clear();
            }
            // The key of an entry of another type, whatever the name means elsewhere (`(text) /String
            // /Visible ,`), or of a paint style, right after its `/Def ;`. A `/Part ,` there ends the
            // filter, as when the paint style has no key.
            Tok::Name(n)
                if in_basic
                    && dict_array.is_none()
                    && (other_entry.is_some() || (style_entry.is_some() && operands.is_empty() && n != b"Part"))
                    && ends_entry(&mut lex) =>
            {
                other_entry = Some(Some(obj::text(n)));
            }
            Tok::Name(n) => match n {
                b"KnownStyle" => {
                    finish(name.take(), &mut filters, simple.take().unwrap_or_default(), one_paint.take());
                    operands.clear();
                    open.clear();
                    (pending, in_basic, style_entry, other_entry) = (None, false, None, None);
                }
                b"SimpleStyle" if filters.is_empty() => (simple, one_paint) = (Some(SimplePaint::default()), Some(OnePaint::default())),
                b"SmoothShadingStyle" if in_basic => {
                    keep_freeform(&mut lex, names, &mut fill_color, filters.last_mut());
                    operands.clear();
                    other_entry = Some(None);
                }
                b"FillStyle" => style_entry = Some(Kind::Fill),
                b"FillOrStroke" => keep_side(&operands, filters.last_mut()),
                b"StrokeStyle" | b"BlendStyle" => style_entry = Some(Kind::Other),
                b"Name" if name.is_none() && filters.is_empty() => name = operands.iter().rev().find_map(|v| names.text(v)),
                b"All" | b"[Registration]" | b"Registration" => operands.push(V::Name(obj::text(n))),
                b"CompoundFilter" => pending = Some(true),
                b"BasicFilter" => pending = Some(false),
                b"Part" => in_basic = false,
                b"Filter" => {
                    let compound = pending.take().unwrap_or(false);
                    if filters.len() < MAX_FILTERS {
                        filters.push(Filter {
                            name: operands.iter().rev().find_map(V::text).unwrap_or_default(),
                            parent: open.last().copied(),
                            compound,
                            ..Filter::default()
                        });
                        if compound {
                            open.push(filters.len() - 1);
                        }
                    }
                    in_basic = !compound;
                }
                b"Visible" => {
                    if let Some(f) = filters.last_mut() {
                        f.visible = operands.iter().rev().find_map(V::num) != Some(0.0);
                    }
                }
                b"Array" => dict_array = Some(vec![]),
                // A symbol the dictionary refers to: `/GObjRef : (name) /SymbolArt ; (key) ,`.
                b"SymbolArt" => {
                    symbol_entry(&mut lex, &mut operands, &mut other_entry, names, filters.last_mut().filter(|_| in_basic));
                    continue;
                }
                b"Title" if in_basic => {
                    keep_title(&operands, names, filters.last_mut());
                    other_entry = Some(None);
                }
                b"PluginObject" if in_basic => {
                    keep_plugin_object(&operands, names, filters.last_mut());
                    other_entry = Some(None);
                }
                b"Int" | b"Real" | b"Bool" => {
                    // The number right before the type: an earlier one isn't this value.
                    let value = operands.last().and_then(V::num);
                    operands.clear();
                    if let Some(a) = dict_array.as_mut() {
                        a.extend(value);
                        continue;
                    }
                    let kind = match n {
                        b"Int" => Kind::Int,
                        b"Real" => Kind::Real,
                        _ => Kind::Bool,
                    };
                    // The key follows: `value /Real (key) ,`.
                    keep_number(&mut lex, value, kind, filters.last_mut());
                    continue;
                }
                // Perhaps an entry of another type (`(text) /String (key) ,`): its key, if any, is
                // the string before the `,`.
                _ if in_basic => other_entry = Some(None),
                _ => {}
            },
            Tok::Word(w) => {
                let entry = other_entry.take().flatten();
                let op = std::str::from_utf8(w).unwrap_or_default();
                if op == "[" {
                    array = Some(vec![]);
                    continue;
                }
                if op == "]" {
                    let items = array.take().unwrap_or_default();
                    operands.push(V::Arr(items));
                    continue;
                }
                if op == ";"
                    && let Some(values) = dict_array.take()
                {
                    if let (Some(key), Some(f)) = (entry_key(&mut lex), filters.last_mut()) {
                        f.hold_array(key, values);
                    }
                    operands.clear();
                    continue;
                }
                if op == ";" && !in_basic {
                    open.pop();
                }
                if op == "," {
                    let key = match style_entry.take() {
                        Some(kind) => entry.or_else(|| operands.iter().rev().find_map(V::text)).map(|k| (k, kind)),
                        None => entry.map(|k| (k, Kind::Other)),
                    };
                    if let (Some((key, kind)), Some(f)) = (key, filters.last_mut()) {
                        f.hold(key, kind);
                    }
                }
                keep_open_matrix(op, &mut array, &mut operands);
                fill_color = style_paint_op(&mut filters, &mut simple, &mut one_paint, op, &operands, names).unwrap_or(fill_color);
                if op == "," || op == ";" || op.starts_with('X') || op.starts_with('B') || op.len() <= 2 {
                    operands.clear();
                }
                continue;
            }
            Tok::Comment(_) | Tok::Data(_) | Tok::Preview(_) | Tok::Document(_) => {}
        }
        if operands.len() > 64 {
            operands.clear();
        }
    }
    finish(name, &mut filters, simple.take().unwrap_or_default(), one_paint.take());
    styles
}

/// Whether `tok`, inside an open array of `items`, is a number, which is then its next item. Any other
/// values and words leave one [`V::Mark`] for each run of them, so that a matrix with one isn't six
/// numbers, and are read on as outside an array.
fn takes_number(items: &mut Vec<V>, tok: &Tok) -> bool {
    match tok {
        Tok::Num(v) => {
            items.push(V::Num(*v));
            return true;
        }
        Tok::Word(b"]") | Tok::Comment(_) | Tok::Data(_) | Tok::Preview(_) | Tok::Document(_) => {}
        Tok::Str(_) | Tok::Hex(_) | Tok::Name(_) | Tok::Word(_) => {
            if items.last() != Some(&V::Mark) {
                items.push(V::Mark);
            }
        }
    }
    false
}

/// Ends the array that a pattern operator `op` finds still open, as its last operand. The operator's own
/// [`V::Mark`] is in it ([`takes_number`]), so it is no matrix and the pattern isn't read
/// ([`pattern_operands`]), rather than read as one that gives no matrix.
fn keep_open_matrix(op: &str, array: &mut Option<Vec<V>>, operands: &mut Vec<V>) {
    if matches!(op, "p" | "P") {
        operands.extend(array.take().map(V::Arr));
    }
}

/// Reads the freeform gradient whose `/SmoothShadingStyle` `lex` has just read ([`freeform::read`])
/// into `filter`'s `freeform`; a second one on one filter leaves it `Err`.
fn keep_freeform(lex: &mut Lexer, names: &mut Names, fill_color: &mut Option<Color>, filter: Option<&mut Filter>) {
    let mut named = vec![];
    let read = freeform::read(lex, names, fill_color, &mut named);
    if let Some(f) = filter {
        f.named.extend(named);
        f.freeform = Some(if f.freeform.is_some() { Err(()) } else { read });
    }
}

/// Keeps which side `filter` paints, from its `/FillOrStroke` line's `operands`: 1 the fill, 2 the stroke.
fn keep_side(operands: &[V], filter: Option<&mut Filter>) {
    if let Some(f) = filter {
        f.on_stroke = operands.last().and_then(V::num) == Some(2.0);
    }
}

/// Keeps the plug-in object `filter`'s dictionary refers to, `(name) (plug-in) /PluginObject`, from
/// the values `operands` before its type.
fn keep_plugin_object(operands: &[V], names: &mut Names, filter: Option<&mut Filter>) {
    let mut texts = operands.iter().rev().filter_map(|v| names.text(v));
    if let (Some(plugin), Some(name), Some(f)) = (texts.next(), texts.next(), filter) {
        f.plugin_object = Some((name, plugin));
    }
}

/// The longest title of an effect that a warning shows, in characters.
const MAX_TITLE: usize = 60;

/// Keeps the first title `filter` has, `(title) /Title ,`, from the values `operands` before `/Title`:
/// its first [`MAX_TITLE`] characters in the encoding of `names`, without control characters. A blank
/// one is no title.
fn keep_title(operands: &[V], names: &Names, filter: Option<&mut Filter>) {
    if let Some(f) = filter
        && f.title.is_none()
        && let Some(V::Str(title)) = operands.last()
    {
        let title: String = names.quiet(title).chars().filter(|c| !c.is_control()).take(MAX_TITLE).collect();
        f.title = Some(title.trim().to_string()).filter(|t| !t.is_empty());
    }
}

/// Does a `,` follow what `lex` has just read, comment lines aside? `lex` is left where it is.
fn ends_entry(lex: &mut Lexer) -> bool {
    let at = lex.offset();
    let next = loop {
        match lex.next_token().map(|t| t.tok) {
            Some(Tok::Comment(_)) => {}
            tok => break tok,
        }
    };
    let ends = next == Some(Tok::Word(b","));
    lex.seek(at);
    ends
}

/// The key of a dictionary entry whose value `lex` has just read: a string, in hex or not, or a
/// name. `None` when another token follows, which is passed.
fn entry_key(lex: &mut Lexer) -> Option<String> {
    match lex.next_token()?.tok {
        Tok::Str(key) | Tok::Hex(key) => Some(String::from_utf8_lossy(&key).into_owned()),
        Tok::Name(key) => Some(obj::text(key)),
        _ => None,
    }
}

/// Keeps the number `value` of type `kind` under the key `lex` is at in `filter`'s dictionary; an
/// entry without a number takes away the one the key had.
fn keep_number(lex: &mut Lexer, value: Option<f64>, kind: Kind, filter: Option<&mut Filter>) {
    if let Some(key) = entry_key(lex)
        && let Some(f) = filter
    {
        match value {
            Some(value) => f.params.insert(key.clone(), value),
            None => f.params.remove(&key),
        };
        f.hold(key, kind);
    }
}

/// Reads the settings block that `lex` (over `data_len` bytes) has just reached into `filter`'s
/// `data`; a second block on one filter, or a block that isn't read, leaves it `Err`.
fn keep_block(lex: &mut Lexer, data_len: usize, filter: Option<&mut Filter>) {
    let block = binary_block(lex, data_len).ok_or(());
    if let Some(f) = filter {
        f.repeated |= f.holds("data");
        f.data = Some(if f.data.is_some() { Err(()) } else { block });
    }
}

/// The bytes of the settings block whose `/Binary : /ASCII85Decode` `lex` (over `data_len` bytes)
/// has just read: the rest of that line is its `,`, each line after it holds ASCII85 after a `%`
/// until `~>` (on one line or split across two, [`super::super::lex::ascii85_end`]), and
/// `; (data) ,` follows. `lex` is moved past the `~>` when the lines up to it are
/// the block's and fit in [`adapter::MAX_ENCODED`] bytes, and past `; (data)` when they follow.
/// `None` when the block is malformed or decodes to more than [`adapter::MAX_DECODED`] bytes.
fn binary_block(lex: &mut Lexer, data_len: usize) -> Option<Vec<u8>> {
    let from = lex.offset();
    let text = lex.slice(from, from.saturating_add(adapter::MAX_ENCODED).min(data_len));
    let mut lines = text.split(|b| matches!(b, b'\r' | b'\n'));
    let first = lines.next()?;
    if first.trim_ascii() != b"," {
        return None;
    }
    // Where the line being read starts in `text`.
    let mut at = first.len() + 1;
    let mut encoded = vec![];
    for line in lines {
        let start = at;
        at += line.len() + 1;
        if line.is_empty() {
            continue;
        }
        // A line that isn't the block's ends it unread, the lexer left before it.
        let digits = line.strip_prefix(b"%")?;
        // The `~>` may be split: `~` ends this line and the next starts with `%>`.
        let window = text.get(start..(start + line.len() + 4).min(text.len()))?;
        if let Some(end) = super::super::lex::ascii85_end(window).filter(|e| e.start < line.len()) {
            encoded.extend_from_slice(digits.get(..end.start)?);
            encoded.push(b'>');
            lex.seek(from + start + end.end);
            return block_data(lex, &encoded);
        }
        encoded.extend_from_slice(digits);
    }
    None
}

/// The bytes of a settings block's ASCII85 `encoded`, when `; (data)` follows it in `lex`. When it
/// doesn't, `lex` is left before those tokens, so the next style's `/KnownStyle` is still read.
fn block_data(lex: &mut Lexer, encoded: &[u8]) -> Option<Vec<u8>> {
    let at = lex.offset();
    let data = crate::ps::ascii85_decode_within(std::str::from_utf8(encoded).ok()?, adapter::MAX_DECODED)?;
    let (close, key) = (lex.next_token().map(|t| t.tok), lex.next_token().map(|t| t.tok));
    if close == Some(Tok::Word(b";")) && key == Some(Tok::Str(b"data".to_vec())) {
        return Some(data);
    }
    lex.seek(at);
    None
}

/// Is `op` an operator that sets the fill to a color?
fn is_fill_color(op: &str) -> bool {
    matches!(op, "Xa" | "k" | "g" | "x" | "Xx" | "Xk" | "Xs" | "Xz" | "xa" | "xx" | "xk" | "xs" | "xz")
}

/// A paint operator of a fill's or stroke's style, the names it gives read by `names`. The fill
/// color it leaves in force (`Some(None)` after a pattern, a gradient or a color that isn't read);
/// `None` when it leaves the fill as it was.
fn paint_op(f: &mut Filter, op: &str, vals: &[V], names: &mut Names) -> Option<Option<Color>> {
    let last = vals.iter().rev().find_map(V::num);
    let mut left = matches!(op, "p" | "Bb" | "Bg").then_some(None);
    match op {
        "Xa" | "k" | "g" | "x" | "Xx" | "Xk" | "Xs" | "Xz" | "XA" | "K" | "G" | "X" | "XX" | "XK" | "XS" | "XZ" | "xa" | "xx" | "xk" | "xs"
        | "xz" => {
            let of_fill = is_fill_color(op);
            f.fill_pattern_last &= !of_fill;
            // A color replaces the stroke's paint before it, even one that isn't read.
            if !of_fill {
                (f.stroke, f.stroke_pattern, f.stroke_gradient) = (None, None, None);
                f.stroke_pattern_unread = false;
            }
            let Some((p, named)) = paint::color_op_in(op, vals, names) else { return of_fill.then_some(None) };
            f.named.extend(named);
            if of_fill {
                left = Some(p.color());
                (f.fill, f.fill_last) = (Some(p), LastPaint::Color);
            } else {
                f.stroke = Some(p);
            }
        }
        "O" => f.overprint.1 = last == Some(1.0),
        "R" => f.overprint.0 = last == Some(1.0),
        "w" => f.width = last.filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(f.width),
        "J" => {
            f.cap = match last.map(|v| v as i64) {
                Some(1) => LineCap::Round,
                Some(2) => LineCap::Square,
                _ => LineCap::Butt,
            }
        }
        "j" => {
            f.join = match last.map(|v| v as i64) {
                Some(1) => LineJoin::Round,
                Some(2) => LineJoin::Bevel,
                _ => LineJoin::Miter,
            }
        }
        "M" => f.miter = last.filter(|v| v.is_finite() && *v >= 1.0).unwrap_or(f.miter).min(500.0),
        "d" => {
            let pattern: Vec<f64> = vals
                .iter()
                .rev()
                .find_map(|v| if let V::Arr(a) = v { Some(a.iter().filter_map(V::num).collect()) } else { None })
                .unwrap_or_default();
            f.dash = (!pattern.is_empty() && pattern.len() <= 64 && pattern.iter().all(|v| v.is_finite() && *v >= 0.0)).then(|| Dash {
                pattern,
                offset: last.filter(|v| v.is_finite()).unwrap_or(0.0),
                ..Dash::default()
            });
        }
        "Xd" => {
            let n: Vec<f64> = vals.iter().filter_map(V::num).collect();
            if let [.., stroke, fill] = n.as_slice() {
                f.paints = (*stroke != 0.0, *fill != 0.0);
            }
        }
        "Xy" => {
            let n: Vec<f64> = vals.iter().filter_map(V::num).collect();
            if let [mode, opacity, rest @ ..] = n.as_slice()
                && mode.is_finite()
                && opacity.is_finite()
            {
                f.xy = Some((mode.max(0.0) as usize, opacity.clamp(0.0, 1.0) as f32));
                // As an object's own `Xy` reads them.
                let knockout = match rest.get(1).map(|v| *v as i64) {
                    Some(1) => Knockout::On,
                    Some(2) => Knockout::Neutral,
                    _ => Knockout::Off,
                };
                f.xy_group = Some((rest.first().is_some_and(|v| *v != 0.0), knockout));
                f.knockout_shape = rest.get(2).is_some_and(|v| *v != 0.0);
            }
        }
        // `flag (name) x y angle length a b c d tx ty Bg`.
        "Bg" => {
            (f.gradient, f.fill_last) = (true, LastPaint::Gradient);
            let at = vals.iter().rposition(|v| matches!(v, V::Str(_)));
            let name = at.and_then(|i| vals.get(i)).and_then(|v| names.paint(v, obj::ReadAs::GRADIENT));
            let n: Vec<f64> = at.map_or(&[][..], |i| vals.get(i + 1..).unwrap_or_default()).iter().filter_map(V::num).collect();
            let read = n.get(2).copied().filter(|a| a.is_finite());
            let angle = read.unwrap_or(0.0);
            if f.in_stroke_instance {
                // One without an angle isn't read, as one without a name.
                (f.stroke_gradient, f.stroke_pattern) = (Some((name.clone().filter(|_| read.is_some()), angle)), None);
                f.stroke_pattern_unread = false;
            } else {
                f.fill_gradient = true;
                f.fill_pattern_last = false;
            }
            f.gradient_of = Some((name, angle));
        }
        "Bb" => f.in_stroke_instance = last == Some(1.0),
        "BB" => f.in_stroke_instance = false,
        "p" => (f.pattern, f.fill_last, f.fill_pattern_last) = (pattern_operands(vals, names), LastPaint::Pattern, true),
        // A pattern replaces the stroke's colour, even one whose name isn't read.
        "P" => {
            (f.stroke, f.stroke_pattern, f.stroke_gradient) = (None, pattern_operands(vals, names), None);
            f.stroke_pattern_unread = f.stroke_pattern.is_none();
        }
        _ => {}
    }
    left
}

/// The operands of `(name) … [matrix] p`: the pattern's name read by `names`, its matrix (six
/// finite numbers) and the numbers between the name and the matrix. Returns `None` without a name
/// or with an invalid matrix.
fn pattern_operands(vals: &[V], names: &mut Names) -> Option<StylePattern> {
    let name = vals.iter().find(|v| matches!(v, V::Str(_))).and_then(|v| names.paint(v, obj::ReadAs::PATTERN))?;
    let array = vals.iter().rev().find(|v| matches!(v, V::Arr(_)));
    let matrix = if let Some(V::Arr(a)) = array {
        let [a, b, c, d, e, f] = a.as_slice() else { return None };
        let m = [a.num()?, b.num()?, c.num()?, d.num()?, e.num()?, f.num()?];
        Some(m.iter().all(|v| v.is_finite()).then_some(m)?)
    } else {
        None
    };
    let controls: Vec<f64> =
        vals.iter().skip_while(|v| !matches!(v, V::Str(_))).skip(1).take_while(|v| !matches!(v, V::Arr(_))).filter_map(V::num).collect();
    Some((name, matrix, controls))
}

/// A paint operator in a style being read: one of the last filter's (`filters`), else one of a style
/// that is one paint (`simple` and `one_paint`, while one is read). What it leaves the fill color as
/// is [`paint_op`]'s.
fn style_paint_op(
    filters: &mut [Filter],
    simple: &mut Option<SimplePaint>,
    one_paint: &mut Option<OnePaint>,
    op: &str,
    vals: &[V],
    names: &mut Names,
) -> Option<Option<Color>> {
    if let Some(f) = filters.last_mut() {
        return paint_op(f, op, vals, names);
    }
    if let Some(paint) = simple.as_mut() {
        simple_paint_op(paint, op, vals, names);
    }
    match one_paint.as_mut() {
        Some(one) => one.op(op, vals, names),
        None => is_fill_color(op).then_some(None),
    }
}

/// The paint operators of a style that is one paint (`/SimpleStyle :` … `/Paint ;`), read as a
/// fill's or stroke's style reads them.
#[derive(Default)]
struct OnePaint {
    paint: Filter,
    /// Its `stroke fill Xd` was read.
    xd: bool,
    /// Its last fill paint is a pattern (`p`) or may be a gradient (`Bg`).
    fill_unread: bool,
    /// Its last stroke paint is a pattern (`P`) or may be a gradient (`Bg`).
    stroke_unread: bool,
    /// Inside a gradient instance (`flag Bb` … `BB`): whether it paints the stroke (flag 1).
    instance: Option<bool>,
    /// The gradient swatch's name and angle of its last fill paint, when that is a gradient
    /// instance's `Bg`.
    fill_gradient: Option<(String, f64)>,
    /// The named pattern and its placement when the last fill paint is a pattern.
    fill_pattern: Option<StyleItem>,
    /// The same for its last stroke paint.
    stroke_gradient: Option<(String, f64)>,
}

impl OnePaint {
    /// The fill color it leaves in force is [`paint_op`]'s.
    fn op(&mut self, op: &str, vals: &[V], names: &mut Names) -> Option<Option<Color>> {
        match op {
            "Xd" => self.xd |= vals.iter().filter_map(V::num).count() >= 2,
            "p" => {
                self.fill_unread = true;
                self.fill_pattern = pattern_operands(vals, names).map(|(name, matrix, controls)| StyleItem::Pattern { name, matrix, controls });
            }
            "P" => self.stroke_unread = true,
            // The flag of the instance it is in says which one it paints, as an object's does
            // (`Instance::begin` in `paint.rs`); outside one it is read as either one's.
            "Bb" => self.instance = Some(vals.iter().filter_map(V::num).next_back() == Some(1.0)),
            "BB" => self.instance = None,
            "Bg" => match self.instance {
                Some(true) => (self.stroke_unread, self.paint.stroke_pattern) = (true, None),
                Some(false) => (self.fill_unread, self.fill_pattern) = (true, None),
                None => (self.fill_unread, self.stroke_unread, self.fill_pattern, self.paint.stroke_pattern) = (true, true, None, None),
            },
            // A color replaces what came before it; one that isn't read leaves none.
            "Xa" | "k" | "g" | "x" | "Xx" | "Xk" | "Xs" | "Xz" | "xa" | "xx" | "xk" | "xs" | "xz" => {
                (self.fill_unread, self.paint.fill, self.fill_pattern) = (false, None, None);
            }
            "XA" | "K" | "G" | "X" | "XX" | "XK" | "XS" | "XZ" => {
                (self.stroke_unread, self.paint.stroke, self.paint.stroke_pattern) = (false, None, None)
            }
            _ => {}
        }
        let left = paint_op(&mut self.paint, op, vals, names);
        // A gradient instance's `Bg` names the swatch its fill or stroke paints with; any other
        // paint of that side replaces it. Outside an instance, which side it paints isn't known.
        let named = || match (op, &self.paint.gradient_of) {
            ("Bg", Some((Some(name), angle))) => Some((name.clone(), *angle)),
            _ => None,
        };
        match op {
            "Bg" if self.instance == Some(true) => self.stroke_gradient = named(),
            "Bg" if self.instance == Some(false) => self.fill_gradient = named(),
            "Bg" => (self.fill_gradient, self.stroke_gradient) = (None, None),
            "p" | "Xa" | "k" | "g" | "x" | "Xx" | "Xk" | "Xs" | "Xz" | "xa" | "xx" | "xk" | "xs" | "xz" => self.fill_gradient = None,
            "P" | "XA" | "K" | "G" | "X" | "XX" | "XK" | "XS" | "XZ" => self.stroke_gradient = None,
            _ => {}
        }
        left
    }

    /// Its fill and stroke ([`ArtStyle::one_paint`]). A gradient fill is its [`StyleItem::Gradient`];
    /// a gradient stroke's paint is a gradient that only names its swatch (`swatch`) at its angle,
    /// with default stops: `read::ops`' `appearance_from_art_style` gives it the file's gradient of
    /// that name. A pattern stroke names its swatch as a stroke filter's does ([`stroke_item`]).
    fn items(&self) -> Result<Vec<StyleItem>, ()> {
        if !self.xd {
            return Err(());
        }
        Ok([self.fill()?, self.stroke()?].into_iter().flatten().collect())
    }

    /// Its fill, `Ok(None)` when that is off, and `Err` when it isn't read.
    fn fill(&self) -> Result<Option<StyleItem>, ()> {
        if !self.paint.paints.1 {
            return Ok(None);
        }
        match (&self.paint.fill, &self.fill_gradient) {
            (Some(p), _) if !self.fill_unread => Ok(Some(StyleItem::Fill(p.clone()))),
            (_, Some((name, angle))) if self.fill_unread => Ok(Some(StyleItem::Gradient { name: Some(name.clone()), angle: *angle })),
            _ => self.fill_pattern.clone().map(Some).ok_or(()),
        }
    }

    /// Its stroke, as [`Self::fill`] gives its fill.
    fn stroke(&self) -> Result<Option<StyleItem>, ()> {
        let f = &self.paint;
        if !f.paints.0 {
            return Ok(None);
        }
        let named = self.stroke_gradient.as_ref().filter(|_| self.stroke_unread).map(|(name, angle)| named_gradient_paint(name, *angle));
        let pattern = f.stroke_pattern.clone().filter(|_| self.stroke_unread && named.is_none());
        let patterned = pattern.as_ref().map(|(name, ..)| Paint::Pattern { pattern: name.clone(), xf: kurbo::Affine::IDENTITY });
        let paint = named.or(patterned).or_else(|| f.stroke.clone().filter(|_| !self.stroke_unread)).ok_or(())?;
        Ok(Some(StyleItem::Stroke {
            paint,
            width: f.width,
            cap: f.cap,
            join: f.join,
            miter: f.miter,
            dash: f.dash.clone(),
            profile: None,
            align: StrokeAlign::Center,
            gradient_mode: StrokeGradientMode::Within,
            brush: None,
            arrows: None,
            pattern,
        }))
    }

    /// The looks of `items`, its fill and stroke ([`ArtStyle::looks`]).
    fn looks(&self, items: &[StyleItem]) -> Vec<ItemLook> {
        items.iter().map(|i| ItemLook { overprint: item_overprints(i, self.paint.overprint), ..ItemLook::default() }).collect()
    }

    /// Style `st`, which is this paint, with only the one of its fill and stroke that is read: `None`
    /// when both are, and when nothing says which of them is on.
    fn partial(&self, st: &ArtStyle) -> Option<PartialStyle> {
        let sides = [(self.fill(), A_FILL), (self.stroke(), A_STROKE)];
        if !self.xd || sides.iter().all(|(side, _)| side.is_ok()) {
            return None;
        }
        let left_out = sides.iter().filter(|(side, _)| side.is_err()).map(|(_, name)| (*name).to_string()).collect();
        let items: Vec<StyleItem> = sides.into_iter().filter_map(|(side, _)| side.ok().flatten()).collect();
        Some(PartialStyle {
            style: ArtStyle { looks: self.looks(&items), one_paint: Some(Ok(items)), ..st.clone() },
            left_out,
            paint_left_out: true,
            pattern_left_out: self.paint.paints_pattern(),
        })
    }
}

/// What type takes from a style that is one paint ([`ArtStyle::simple_pattern`],
/// [`ArtStyle::simple_color`], [`ArtStyle::simple_gradient`]): one of them at most.
#[derive(Default)]
struct SimplePaint {
    pattern: Option<StyleItem>,
    color: Option<(Paint, Option<paint::Named>)>,
    gradient: Option<paint::Instance>,
    /// The gradient instance being read (`Bb` … `BB`).
    instance: Option<paint::Instance>,
    /// A stroke's colour or pattern was set, before or after the fill's: the style isn't one
    /// colour or gradient, so it holds neither for type (its pattern is kept as before).
    stroke_painted: bool,
}

/// A paint operator of a style that is one paint: a pattern (`p`) is kept as its
/// [`StyleItem::Pattern`], a fill colour that has a swatch as its paint and named colour, and a
/// gradient instance that names its gradient (`Bb` … `Bg` … `BB`) as itself. Any other paint after
/// one of them (a colour, a stroke's colour or pattern, another gradient) leaves the style without
/// it, and a stroke's colour or pattern anywhere is remembered ([`SimplePaint::stroke_painted`]).
fn simple_paint_op(simple: &mut SimplePaint, op: &str, vals: &[V], names: &mut Names) {
    let stroke_painted = simple.stroke_painted;
    match op {
        "p" => {
            let pattern = pattern_operands(vals, names).map(|(name, matrix, controls)| StyleItem::Pattern { name, matrix, controls });
            *simple = SimplePaint { pattern, stroke_painted, ..SimplePaint::default() };
        }
        "Xa" | "k" | "g" | "x" | "Xx" | "Xk" | "Xs" | "Xz" | "xa" | "xx" | "xk" | "xs" | "xz" => {
            let color = paint::color_op_in(op, vals, names).filter(|(p, _)| matches!(p, Paint::Solid { swatch: Some(_), .. }));
            *simple = SimplePaint { color, stroke_painted, ..SimplePaint::default() };
        }
        "XA" | "K" | "G" | "X" | "XX" | "XK" | "XS" | "XZ" | "P" => *simple = SimplePaint { stroke_painted: true, ..SimplePaint::default() },
        "Bb" => simple.instance = Some(paint::Instance::begin(vals)),
        "Bg" => {
            let mut instance = simple.instance.take();
            if let Some(i) = &mut instance {
                i.bg(vals, names);
            }
            *simple = SimplePaint { instance, stroke_painted, ..SimplePaint::default() };
        }
        "Bh" | "Bm" | "Xm" => {
            if let Some(i) = &mut simple.instance {
                match op {
                    "Bh" => i.bh(vals),
                    "Bm" => i.bm(vals),
                    _ => i.xm(vals),
                }
            }
        }
        // One without a `Bg` paints nothing, so it leaves the paint before it.
        "BB" => {
            if let Some(i) = simple.instance.take().filter(|i| i.name.is_some()) {
                simple.gradient = Some(i);
            }
        }
        _ => {}
    }
}

/// A variable-width stroke's profile: its widths (fractions of the stroke's) at positions along the
/// path, the same both sides unless it gives each side's. `None` for one as wide as the stroke all along.
fn width_profile(arrays: &HashMap<String, Vec<f64>>) -> Option<WidthProfile> {
    let full = |w: f64| (w - 1.0).abs() < 1e-9;
    given_profile(arrays).filter(|p| !p.points.iter().all(|(_, l, r)| full(*l) && full(*r)))
}

/// [`width_profile`], also for one as wide as the stroke all along.
fn given_profile(arrays: &HashMap<String, Vec<f64>>) -> Option<WidthProfile> {
    let at = arrays.get("BSVariableWidthTValuesArray")?;
    let side = |key: &str| arrays.get(key).filter(|w| w.len() == at.len());
    let (left, right) = match (side("BSLeftWidthsArray"), side("BSRightWidthsArray")) {
        (Some(left), Some(right)) => (left, right),
        _ => (side("BSCenteredWidthsArray")?, side("BSCenteredWidthsArray")?),
    };
    if at.len() > 1024 {
        return None;
    }
    // The stroker expects the positions sorted over 0..=1 and no negative widths.
    let mut points: Vec<(f64, f64, f64)> = at
        .iter()
        .zip(left)
        .zip(right)
        .filter(|((t, l), r)| t.is_finite() && l.is_finite() && r.is_finite())
        .map(|((t, l), r)| (t.clamp(0.0, 1.0), l.max(0.0), r.max(0.0)))
        .collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    Some(WidthProfile { points })
}

/// Entry `key` of `f`'s dictionary, written as `kind`: `Ok(None)` when the dictionary doesn't hold
/// it, `Err` when it holds it as another kind or an array, without a finite number, or as an `/Int`
/// that isn't whole or a `/Bool` other than 0 and 1.
fn entry(f: &Filter, key: &str, kind: Kind) -> Result<Option<f64>, ()> {
    let Some(k) = f.kinds.get(key) else { return if f.arrays.contains_key(key) { Err(()) } else { Ok(None) } };
    match f.params.get(key) {
        Some(v)
            if *k == kind
                && v.is_finite()
                && match kind {
                    Kind::Real => true,
                    Kind::Int => v.fract() == 0.0,
                    Kind::Bool => *v == 0.0 || *v == 1.0,
                    Kind::Fill | Kind::Other => false,
                } =>
        {
            Ok(Some(*v))
        }
        _ => Err(()),
    }
}

/// Entry `key` as a switch, 0 or 1 written as `kind`: `Ok(None)` when it is missing.
fn switch(f: &Filter, key: &str, kind: Kind) -> Result<Option<bool>, ()> {
    match entry(f, key, kind)? {
        None => Ok(None),
        Some(0.0) => Ok(Some(false)),
        Some(1.0) => Ok(Some(true)),
        Some(_) => Err(()),
    }
}

/// Real entry `key` within `range`, `missing` when the dictionary doesn't hold it.
fn real(f: &Filter, key: &str, missing: f64, range: std::ops::RangeInclusive<f64>) -> Option<f64> {
    entry(f, key, Kind::Real).ok()?.map_or(Some(missing), |v| range.contains(&v).then_some(v))
}

/// What an effect in a style could change the paint of, for the Transform options whose value,
/// when the dictionary leaves it out, comes from the app's settings rather than the file.
#[derive(Clone, Copy, Debug)]
struct Under {
    /// A stroke, or other effects with distances that Scale Strokes & Effects would scale.
    strokes: bool,
    /// A pattern.
    patterns: bool,
}

/// Anything: an effect on the whole object, whose contents can paint in any way.
const ANYTHING: Under = Under { strokes: true, patterns: true };

/// The Transform effect `f` (the factor and radian entries; the percent and degree ones are what
/// its dialog shows). `None` keeps the drawn look: an entry not read, Random (the file holds no
/// seed), or a missing Scale Strokes & Effects or Transform Patterns that would change `under`.
/// The keys are LiveEffect XML's
/// (https://community.adobe.com/questions-652/how-to-define-values-in-action-menu-command-816878).
fn transform(f: &Filter, under: Under) -> Option<serde_json::Value> {
    for key in ["scaleH_Percent", "scaleV_Percent", "rotate_Degrees"] {
        entry(f, key, Kind::Real).ok()?;
    }
    // The renderer's limits on scales and moves (`vectorcraft_effects`' `MAX_SCALE` and `MAX_MOVE`).
    let scale = |key: &str| real(f, key, 1.0, -1000.0..=1000.0).map(|v| v * 100.0);
    let (h, v) = (scale("scaleH_Factor")?, scale("scaleV_Factor")?);
    let (move_h, move_v) = (real(f, "moveH_Pts", 0.0, -1e7..=1e7)?, real(f, "moveV_Pts", 0.0, -1e7..=1e7)?);
    let rotate = Some(entry(f, "rotate_Radians", Kind::Real).ok()?.unwrap_or(0.0).to_degrees()).filter(|d| d.is_finite())?;
    let copies = entry(f, "numCopies", Kind::Int).ok()?.unwrap_or(0.0);
    let reference = entry(f, "pinPoint", Kind::Int).ok()?.unwrap_or(4.0);
    if !(0.0..=1000.0).contains(&copies) || !(0.0..=8.0).contains(&reference) {
        return None;
    }
    let on = |key: &str| switch(f, key, Kind::Bool);
    let (reflect_x, reflect_y) = (on("reflectX").ok()?.unwrap_or(false), on("reflectY").ok()?.unwrap_or(false));
    let objects = on("transformObjects").ok()?.unwrap_or(true);
    let (strokes, patterns) = (on("scaleLines").ok()?, on("transformPatterns").ok()?);
    if on("randomize").ok()?.unwrap_or(false) {
        return None;
    }
    let moves = h != 100.0 || v != 100.0 || move_h != 0.0 || move_v != 0.0 || rotate != 0.0 || reflect_x || reflect_y;
    let scales = ((h * v).abs().sqrt() - 100.0).abs() > 1e-9;
    if (strokes.is_none() && scales && under.strokes) || (patterns.is_none() && moves && under.patterns) {
        return None;
    }
    // Art space has y up: a move up is a negative `moveV` in the document.
    Some(json!({
        "scaleH": h,
        "scaleV": v,
        "moveH": move_h,
        "moveV": 0.0 - move_v,
        "rotate": rotate,
        "copies": copies as i64,
        "reflectX": reflect_x,
        "reflectY": reflect_y,
        "reference": reference as i64,
        "objects": objects,
        "patterns": patterns.unwrap_or(false),
        "strokes": strokes.unwrap_or(false),
    }))
}

/// Free Distort's corners: the destination corners `dst0h`… measured in the source frame `src0h`…
/// (top left, top right, bottom left, bottom right, y up), as the catalog's unit-box corners (top
/// left, top right, bottom right, bottom left, y down). The source frame is only the unit the
/// corners are measured in: the distorted box is laid over the object's own bounds, as the catalog
/// effect lays it, also when the frame is another size (a unit square, or bounds with the stroke).
/// No corners is no change; some but not all, or a frame that isn't an upright rectangle, isn't read.
/// The file's drawn look moves each anchor and each handle by itself, which is map `version` 1.
/// The keys are LiveEffect XML's (https://community.adobe.com/questions-652/pageitem-applyeffect-liveeffectxml-769450),
/// with the corners in that order
/// (https://raw.githubusercontent.com/mark1bean/live-effect-functions-for-illustrator/master/scripts/LE_Functions.js).
fn free_distort(f: &Filter) -> Option<serde_json::Value> {
    let mut corners = [[[0.0; 2]; 4]; 2];
    let mut held = 0;
    for (which, c) in ["src", "dst"].into_iter().zip(&mut corners) {
        for (i, corner) in c.iter_mut().enumerate() {
            for (axis, v) in ["h", "v"].into_iter().zip(corner.iter_mut()) {
                if let Some(x) = entry(f, &format!("{which}{i}{axis}"), Kind::Real).ok()? {
                    *v = x;
                    held += 1;
                }
            }
        }
    }
    if held == 0 {
        return Some(json!({"corners": [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]], "version": 1}));
    }
    let [[tl, tr, bl, br], dst] = corners;
    let (left, top) = (tl[0], tl[1]);
    let (width, height) = (tr[0] - left, top - bl[1]);
    let tolerance = 1e-5 * width.abs().max(height.abs());
    let upright = (tr[1] - top).abs() <= tolerance
        && (br[1] - bl[1]).abs() <= tolerance
        && (bl[0] - left).abs() <= tolerance
        && (br[0] - tr[0]).abs() <= tolerance;
    let extent = |d: f64| d.is_finite() && d > 0.0;
    if held < 16 || !upright || !extent(width) || !extent(height) {
        return None;
    }
    let mut out = vec![];
    for i in [0, 1, 3, 2] {
        let [h, v] = *dst.get(i)?;
        let (x, y) = ((h - left) / width, (top - v) / height);
        if !(x.is_finite() && y.is_finite() && x.abs() <= 1e4 && y.abs() <= 1e4) {
            return None;
        }
        out.push([x, y]);
    }
    Some(json!({"corners": out, "version": 1}))
}

/// A `0` relative, `1` absolute switch (`absoluteness`), `absolute` when it is missing, and the size
/// it picks: `relative_key` in percent or `absolute_key` in points, 0 when missing.
fn sized(f: &Filter, absolute: bool, relative_key: &str, absolute_key: &str) -> Option<(bool, f64)> {
    let absolute = switch(f, "absoluteness", Kind::Real).ok()?.unwrap_or(absolute);
    let relative = real(f, relative_key, 0.0, 0.0..=1e4)?;
    let points = real(f, absolute_key, 0.0, 0.0..=1e4)?;
    Some((absolute, if absolute { points } else { relative }))
}

/// Corner (`roundness` 0, or missing) or Smooth (1).
fn points(f: &Filter) -> Option<&'static str> {
    Some(if switch(f, "roundness", Kind::Real).ok()?.unwrap_or(false) { "smooth" } else { "corner" })
}

/// The Tweak effect `f` (`TWEAK`): relative unless `absoluteness` says otherwise,
/// moving anchors and both handles unless the dictionary turns them off. The keys are LiveEffect
/// XML's: `horz` and `vert` relative, `ahor` and `aver` absolute, and `anch`, `in` and `out`
/// (https://raw.githubusercontent.com/mark1bean/live-effect-functions-for-illustrator/master/scripts/LE_Functions.js).
fn tweak(f: &Filter) -> Option<serde_json::Value> {
    let (absolute, h) = sized(f, false, "horz", "ahor")?;
    let (_, v) = sized(f, false, "vert", "aver")?;
    let on = |key: &str| switch(f, key, Kind::Bool).map(|v| v.unwrap_or(true));
    let (anchors, ins, outs) = (on("anch").ok()?, on("in").ok()?, on("out").ok()?);
    Some(json!({"h": h, "v": v, "relative": !absolute, "anchors": anchors, "in": ins, "out": outs}))
}

/// The Zig Zag effect `f`: absolute unless `absoluteness` says otherwise, 4 ridges and Corner points
/// when they are missing. The keys are LiveEffect XML's: `amount` absolute, `relAmount` relative,
/// `ridges` and `roundness` (https://community.adobe.com/questions-652/pageitem-applyeffect-liveeffectxml-769450,
/// https://raw.githubusercontent.com/mark1bean/live-effect-functions-for-illustrator/master/scripts/LE_Functions.js).
fn zig_zag(f: &Filter) -> Option<serde_json::Value> {
    let (absolute, size) = sized(f, true, "relAmount", "amount")?;
    let ridges = real(f, "ridges", 4.0, 0.0..=100.0).filter(|r| r.fract() == 0.0)?;
    Some(json!({"size": size, "relative": !absolute, "ridges": ridges as i64, "points": points(f)?}))
}

/// Whether Tweak params `p` leave the outline as it is: its random outline isn't in the file, so any
/// other keeps the drawn look.
fn still(p: &serde_json::Value) -> bool {
    (p["h"].as_f64() == Some(0.0) && p["v"].as_f64() == Some(0.0)) || ["anchors", "in", "out"].iter().all(|k| p[k] == json!(false))
}

/// A Stylize effect's dictionary, read only as it is written: each setting a key of the kind it
/// names, with a finite value in the effect's range.
struct Settings<'a>(&'a Filter);

impl Settings<'_> {
    /// Every key is one of `known`, or one of `fixed` holding the value it names.
    /// The choices (`blnd`, `csrc`, `gtyp`) are written as `/Int`, the colors as fill styles and
    /// the other settings as `/Real`.
    fn only(&self, known: &[&str], fixed: &[(&str, Kind, f64)]) -> bool {
        let f = self.0;
        let kind_of = |key: &str| match key {
            "blnd" | "csrc" | "gtyp" => Kind::Int,
            "sclr" | "gclr" => Kind::Fill,
            _ => Kind::Real,
        };
        f.arrays.is_empty()
            && f.kinds.iter().all(|(key, kind)| {
                (known.contains(&key.as_str()) && kind_of(key) == *kind)
                    || fixed.iter().any(|(k, want, v)| k == key && want == kind && f.params.get(key.as_str()) == Some(v))
            })
    }

    fn real(&self, key: &str, range: std::ops::RangeInclusive<f64>) -> Option<f64> {
        (self.0.kinds.get(key) == Some(&Kind::Real)).then_some(())?;
        self.0.params.get(key).copied().filter(|v| v.is_finite() && range.contains(v))
    }

    /// A choice numbered from 0 to `max`.
    fn choice(&self, key: &str, max: u8) -> Option<usize> {
        (self.0.kinds.get(key) == Some(&Kind::Int)).then_some(())?;
        let v = self.0.params.get(key).copied().filter(|v| v.is_finite() && v.fract() == 0.0 && (0.0..=f64::from(max)).contains(v))?;
        Some(v as usize)
    }

    /// The blend mode in `blnd`, numbered as transparency's (`Xy`).
    fn mode(&self) -> Option<String> {
        Some(super::read::blend_name(self.choice("blnd", 15)?))
    }

    /// The color of the fill style written as `key`: a solid color, in Normal at full opacity. A color
    /// before a pattern isn't it, also when the pattern can't be read.
    fn color(&self, key: &str) -> Option<vectorcraft_color::Color> {
        let f = self.0;
        let normal = f.xy.is_none_or(|(mode, opacity)| mode == 0 && opacity >= 1.0);
        let solid = !f.gradient && f.pattern.is_none() && f.fill_last == LastPaint::Color;
        (f.kinds.get(key) == Some(&Kind::Fill) && solid && normal).then_some(())?;
        f.fill.as_ref()?.color()
    }

    /// [`Self::color`], `missing` when the dictionary doesn't hold `key`, as in an effect applied with
    /// only some of its settings.
    fn color_or(&self, key: &str, missing: vectorcraft_color::Color) -> Option<vectorcraft_color::Color> {
        if self.0.kinds.contains_key(key) { self.color(key) } else { Some(missing) }
    }
}

/// Drop Shadow, Inner Glow, Outer Glow, Feather, Round Corners and Scribble (`None`: another
/// filter). `Some(None)` is one whose settings aren't all read: an unknown key, a key of another
/// kind, a value out of range or a missing setting other than a color keeps the drawn look. A shadow
/// and an outer glow without a color are black, and an inner glow without one is white, as the files'
/// drawn looks have them. The keys are LiveEffect XML's
/// (https://community.adobe.com/questions-652/pageitem-applyeffect-liveeffectxml-769450).
fn stylize(f: &Filter) -> Option<Option<(&'static str, serde_json::Value)>> {
    let s = Settings(f);
    let opacity = || Some(s.real("opac", 0.0..=1.0)? * 100.0);
    Some(match f.name.as_str() {
        // `horz` and `vert` are the X and Y Offset, right and down
        // (https://helpx.adobe.com/illustrator/desktop/special-effects-styles/apply-filter-effects/create-drop-shadows.html);
        // `csrc` 0 is Color (`sclr`), 1 Darkness (`dark`, a percent). `blur` is half the catalog's.
        SHADOW => (|| {
            let fixed = [("pair", Kind::Bool, 1.0), ("usePSLBlur", Kind::Bool, 1.0), (EXPAND_VERSION, Kind::Int, 16.0)];
            s.only(&["blnd", "opac", "horz", "vert", "blur", "csrc", "dark", "sclr"], &fixed).then_some(())?;
            let mut params = json!({
                "mode": s.mode()?,
                "opacity": opacity()?,
                "blur": 2.0 * s.real("blur", 0.0..=500.0)?,
                "x": s.real("horz", -1e4..=1e4)?,
                "y": s.real("vert", -1e4..=1e4)?,
            });
            if s.choice("csrc", 1)? == 0 {
                params["color"] = json!(s.color_or("sclr", vectorcraft_color::Color::BLACK)?);
            } else {
                params["shade"] = json!("darkness");
                params["darkness"] = json!(s.real("dark", 0.0..=100.0)?);
                if let Some(c) = s.color("sclr") {
                    params["color"] = json!(c);
                }
            }
            Some(("stylize.dropShadow", params))
        })(),
        // `gtyp` 0 is Center, 1 Edge (https://helpx.adobe.com/illustrator/desktop/special-effects-styles/apply-filter-effects/create-an-inner-or-outer-glow.html);
        // `blur` is the catalog's.
        INNER_GLOW => (|| {
            s.only(&["blnd", "opac", "blur", "gtyp", "gclr"], &[]).then_some(())?;
            let source = if s.choice("gtyp", 1)? == 0 { "center" } else { "edge" };
            let params = json!({
                "mode": s.mode()?,
                "opacity": opacity()?,
                "blur": s.real("blur", 0.0..=1000.0)?,
                "color": s.color_or("gclr", vectorcraft_color::Color::WHITE)?,
                "source": source,
            });
            Some(("stylize.innerGlow", params))
        })(),
        // `blur` is half the catalog's.
        GLOW => (|| {
            s.only(&["blnd", "opac", "blur", "sclr"], &[("usePSLBlur", Kind::Bool, 1.0), (EXPAND_VERSION, Kind::Int, 16.0)]).then_some(())?;
            let color = s.color_or("sclr", vectorcraft_color::Color::BLACK)?;
            let params = json!({"mode": s.mode()?, "opacity": opacity()?, "blur": 2.0 * s.real("blur", 0.0..=500.0)?, "color": color});
            Some(("stylize.outerGlow", params))
        })(),
        // https://helpx.adobe.com/illustrator/desktop/special-effects-styles/apply-filter-effects/feather-object-edges.html
        // The drawn looks in the files have the wide fade.
        FEATHER => s
            .only(&["Radius"], &[])
            .then(|| s.real("Radius", 0.0..=1000.0))
            .flatten()
            .map(|r| ("stylize.feather", json!({"radius": r, "wide": true}))),
        ROUND_CORNERS => {
            s.only(&["radius"], &[]).then(|| s.real("radius", 0.0..=1e4)).flatten().map(|r| ("stylize.roundCorners", json!({"radius": r})))
        }
        // `Angle` is in degrees, counterclockwise as the effect counts it (at 30 the drawn look's lines
        // rise to the right), and wraps into the effect's stored range. Widths, spacings, and overlaps
        // are in points. `Scribbliness` (Curviness) and `ScribbleVariation` are fractions. The
        // catalog's Scribble has no color, so a Scribble with `sclr` keeps the drawn look.
        SCRIBBLE => (|| {
            let keys =
                ["Angle", "EdgeOverlap", "EdgeOverlapVariation", "StrokeWidth", "Scribbliness", "ScribbleVariation", "Spacing", "SpacingVariation"];
            s.only(&keys, &[]).then_some(())?;
            let angle = s.real("Angle", -360.0..=360.0)?;
            let params = json!({
                "angle": angle,
                "overlap": s.real("EdgeOverlap", -1000.0..=1000.0)?,
                "overlapVariation": s.real("EdgeOverlapVariation", 0.0..=100.0)?,
                "strokeWidth": s.real("StrokeWidth", 0.01..=1000.0)?,
                "curviness": s.real("Scribbliness", 0.0..=1.0)? * 100.0,
                "curvinessVariation": s.real("ScribbleVariation", 0.0..=1.0)? * 100.0,
                "spacing": s.real("Spacing", 0.1..=1000.0)?,
                "spacingVariation": s.real("SpacingVariation", 0.0..=100.0)?,
            });
            Some(("stylize.scribble", vectorcraft_effects::upgrade_params("stylize.scribble", &params)))
        })(),
        _ => return None,
    })
}

/// The largest size or radius Convert to Shape reads, in points.
const MAX_SHAPE_SIZE: f64 = 1e5;

/// Convert to Shape: Rectangle, Rounded Rectangle or Ellipse, with an absolute size or one relative
/// to the object, and a corner radius
/// (https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/distort-and-transform-effects-in-illustrator.html).
/// The keys are LiveEffect XML's: `Shape` 0 Rectangle, 1 Rounded Rectangle, 2 Ellipse
/// (https://community.adobe.com/questions-652/effect-convert-to-shape-ellipse-in-javascript-761645),
/// `Absolute` 1 for an absolute `AbsWidth` × `AbsHeight`, else `RelWidth` and `RelHeight` added to
/// each side, and `CornerRadius`; a missing size is 18 pt a side or 36 pt, and a missing radius
/// 9 pt. `None`: a key, a kind or a value that isn't read, which keeps the drawn look.
fn shape_effect(f: &Filter) -> Option<Effect> {
    const SIZES: [&str; 5] = ["AbsWidth", "AbsHeight", "RelWidth", "RelHeight", "CornerRadius"];
    let known = f.kinds.iter().all(|(key, kind)| match key.as_str() {
        "DisplayString" => *kind == Kind::Other,
        "Shape" => *kind == Kind::Int,
        key => (key == "Absolute" || SIZES.contains(&key)) && *kind == Kind::Real,
    });
    if !known || !f.arrays.is_empty() || f.fill.is_some() || f.stroke.is_some() || f.stroke_pattern.is_some() || f.gradient || f.pattern.is_some() {
        return None;
    }
    // A written size is a finite number from `min`; a missing one is `default`.
    let size = |key: &str, min: f64, default: f64| match f.kinds.get(key) {
        None => Some(default),
        Some(_) => f.params.get(key).copied().filter(|v| v.is_finite() && (min..=MAX_SHAPE_SIZE).contains(v)),
    };
    let shape = f.params.get("Shape").copied().filter(|_| f.kinds.get("Shape") == Some(&Kind::Int))?;
    let absolute = match f.params.get("Absolute").copied() {
        Some(0.0) => false,
        Some(1.0) => true,
        _ => return None,
    };
    let (rel_w, rel_h) = (size("RelWidth", -MAX_SHAPE_SIZE, 18.0)?, size("RelHeight", -MAX_SHAPE_SIZE, 18.0)?);
    let (abs_w, abs_h, radius) = (size("AbsWidth", 0.0, 36.0)?, size("AbsHeight", 0.0, 36.0)?, size("CornerRadius", 0.0, 9.0)?);
    let id = match shape {
        0.0 => "convertToShape.rectangle",
        1.0 => "convertToShape.roundedRectangle",
        // A relative Ellipse in the file is drawn round the enlarged box, and VectorCraft's inside
        // it: it keeps its drawn look.
        2.0 if absolute => "convertToShape.ellipse",
        _ => return None,
    };
    let mut params = json!({"relative": !absolute, "extraW": 2.0 * rel_w, "extraH": 2.0 * rel_h, "width": abs_w, "height": abs_h});
    if id == "convertToShape.roundedRectangle" {
        params["radius"] = json!(radius);
    }
    Some(Effect { id: id.into(), params, visible: f.visible })
}

/// The largest offset Offset Path reads, in points (the effect's own limit).
const MAX_OFFSET: f64 = 1e5;

/// Effect › Path: Offset Path with its Offset, Joins and Miter Limit
/// (https://helpx.adobe.com/illustrator/desktop/manage-objects/edit-objects/offset-duplicate-objects.html),
/// Outline Object and Outline Stroke, which have no settings. Offset Path's keys are LiveEffect
/// XML's: `ofst` in points, `jntp` 0 round, 1 bevel or 2 miter, and `mlim`
/// (https://community.adobe.com/questions-652/illustrator-javascript-count-area-with-offset-782386).
/// `None`: a missing, unknown or out-of-range setting, or one of another kind, which keeps the
/// drawn look; there is no default to stand in for a missing one.
fn path_effect(f: &Filter) -> Option<Effect> {
    if !f.arrays.is_empty() || f.fill.is_some() || f.stroke.is_some() || f.stroke_pattern.is_some() || f.gradient || f.pattern.is_some() {
        return None;
    }
    let (id, params) = match f.name.as_str() {
        OFFSET => {
            const KEYS: [(&str, Kind); 3] = [("ofst", Kind::Real), ("jntp", Kind::Int), ("mlim", Kind::Real)];
            if f.kinds.len() != KEYS.len() || KEYS.iter().any(|(key, kind)| f.kinds.get(*key) != Some(kind)) {
                return None;
            }
            let value = |key: &str| f.params.get(key).copied().filter(|v| v.is_finite());
            let offset = value("ofst").filter(|v| v.abs() <= MAX_OFFSET)?;
            let miter = value("mlim").filter(|v| (1.0..=500.0).contains(v))?;
            let joins = match value("jntp")? {
                0.0 => "round",
                1.0 => "bevel",
                2.0 => "miter",
                _ => return None,
            };
            ("path.offsetPath", json!({"offset": offset, "joins": joins, "miterLimit": miter}))
        }
        // Outline Stroke without a `width`: the stroke it is on, or the object's, gives it.
        OUTLINE_STROKE if f.kinds.is_empty() => ("path.outlineStroke", json!({})),
        OUTLINE_TYPE if f.kinds.is_empty() => ("path.outlineObject", json!({})),
        _ => return None,
    };
    Some(Effect { id: id.into(), params, visible: f.visible })
}

/// The live effect filter `f` is, when it is one read here; `under` is what it could change the
/// paint of. `None` as well when its dictionary holds a key twice, whichever the key is: which entry
/// counts isn't known, so the drawn look stays.
fn effect(f: &Filter, under: Under) -> Option<Effect> {
    if f.repeated {
        return None;
    }
    if let Some(stylized) = stylize(f) {
        let (id, params) = stylized?;
        return Some(Effect { id: id.into(), params, visible: f.visible });
    }
    let (id, params) = match f.name.as_str() {
        // Effect › Warp: `DeformStyle` numbers the styles from 1 as the dialog lists them, `Rotate`
        // is Vertical, and the bend and distortions are fractions.
        DEFORM => {
            let style = entry(f, "DeformStyle", Kind::Int).ok()?.unwrap_or(1.0);
            let style = (style as i64).checked_sub(1)?;
            let id = WARPS.get(usize::try_from(style).ok()?)?;
            let pct = |key| real(f, key, 0.0, -1.0..=1.0).map(|v| v * 100.0);
            let vertical = switch(f, "Rotate", Kind::Bool).ok()?.unwrap_or(false);
            (
                *id,
                json!({
                    "bend": pct("DeformValue")?,
                    "horizontal": pct("DeformHoriz")?,
                    "vertical": pct("DeformVert")?,
                    "orientation": if vertical { "vertical" } else { "horizontal" },
                    "version": vectorcraft_doc::live::WARP_NET,
                }),
            )
        }
        OFFSET | OUTLINE_TYPE | OUTLINE_STROKE => return path_effect(f),
        TRANSFORM => ("distort.transform", transform(f, under)?),
        FREE_DISTORT => ("distort.freeDistort", free_distort(f)?),
        // Negative puckers (https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/distort-and-transform-effects-in-illustrator.html).
        // Pucker & Bloat's `d_factor` and Twist's `angle` are LiveEffect XML's keys
        // (https://community.adobe.com/questions-652/pageitem-applyeffect-liveeffectxml-769450).
        PUCKER_BLOAT => ("distort.puckerBloat", json!({"amount": real(f, "d_factor", 0.0, -200.0..=200.0)?})),
        TWEAK => ("distort.tweak", tweak(f).filter(still)?),
        // A positive angle turns clockwise in both.
        TWIST => ("distort.twist", json!({"angle": real(f, "angle", 0.0, -3600.0..=3600.0)?})),
        ZIG_ZAG => ("distort.zigZag", zig_zag(f)?),
        // `blur` is in points here (`blur_radius_per_unit`). `PrevDres` repeats the document's
        // resolution, and `style` checks the document scale, `PrevDocScale`. Another setting, one
        // that isn't a number, or a radius that is missing, out of range or of another kind, keeps
        // the drawn look.
        GAUSSIAN => {
            let number = |k: &str, kind: Kind| matches!(kind, Kind::Int | Kind::Real) && f.params.get(k).is_some_and(|v| v.is_finite());
            let known = f.arrays.is_empty()
                && f.data.is_none()
                && f.plugin_object.is_none()
                && f.kinds.iter().all(|(k, kind)| matches!(k.as_str(), "blur" | "PrevDocScale" | "PrevDres") && number(k, *kind));
            known.then_some(())?;
            ("blur.gaussian", json!({"radius": Settings(f).real("blur", 0.0..=1000.0)?}))
        }
        BAS_RELIEF => (
            "sketch.basRelief",
            match &f.data {
                // Without a settings block, the effect's defaults stand in.
                None => json!({"detail": 13.0, "smoothness": 3.0, "lightDirection": "bottom"}),
                Some(data) => adapter::bas_relief(&descriptor(f, data)?)?,
            },
        ),
        SHAPE_EFFECTS => return shape_effect(f),
        PATHFINDER => return pathfinder_effect(f),
        _ => return None,
    };
    Some(Effect { id: id.into(), params, visible: f.visible })
}

/// The live effect filter `f` is on the whole object: [`effect`], or [`whole_only`].
fn whole_effect(f: &Filter) -> Option<Effect> {
    whole_only(f).unwrap_or_else(|| effect(f, ANYTHING))
}

/// Crop Marks (`styl` 0, the marks without the bent corners) or Rasterize (its resolution `dpi.`,
/// Anti-alias `alis`, Create Clipping Mask `mask` and Add Around Object `padd` in points, with a
/// transparent background in the document's color mode, `colr` 4 and `optn` 16), which are read on the
/// whole object alone (`None`: another filter). `Some(None)` is one with a missing or unknown setting,
/// or a value that isn't read, which keeps the drawn look.
fn whole_only(f: &Filter) -> Option<Option<Effect>> {
    let marks: [(&str, Kind); 1] = [("styl", Kind::Int)];
    let raster = [("optn", Kind::Int), ("padd", Kind::Real), ("dpi.", Kind::Int), ("colr", Kind::Int), ("alis", Kind::Bool), ("mask", Kind::Bool)];
    let (id, keys): (_, &[(&str, Kind)]) = match f.name.as_str() {
        CROP_MARKS => (vectorcraft_effects::CROP_MARKS, marks.as_slice()),
        RASTERIZE => (vectorcraft_effects::RASTERIZE, raster.as_slice()),
        _ => return None,
    };
    let read = || {
        let held = f.kinds.len() == keys.len() && f.arrays.is_empty() && !f.repeated && f.fill.is_none();
        held.then_some(())?;
        let value = |key: &str| {
            let (_, kind) = keys.iter().find(|(k, _)| *k == key)?;
            entry(f, key, *kind).ok().flatten()
        };
        let params = if id == vectorcraft_effects::CROP_MARKS {
            (value("styl")? == 0.0).then(|| json!({"style": "roman"}))?
        } else {
            let known = value("optn")? == 16.0 && value("colr")? == 4.0;
            json!({
                "colorModel": known.then_some("document")?,
                "useDocumentResolution": false,
                "resolution": value("dpi.").filter(|v| (1.0..=2400.0).contains(v))?,
                "background": "transparent",
                "antiAlias": if value("alis")? == 1.0 { "art" } else { "none" },
                "clippingMask": value("mask")? == 1.0,
                "addAround": value("padd").filter(|v| (0.0..=1000.0).contains(v))?,
            })
        };
        Some(Effect { id: id.into(), params, visible: f.visible })
    };
    Some(read())
}

/// The fields of filter `f`'s settings block `data`, when it was read and its `dataSize`, written
/// as `/Int`, is its length.
fn descriptor(f: &Filter, data: &Result<Vec<u8>, ()>) -> Option<Vec<(adapter::Key, adapter::Value)>> {
    let data = data.as_ref().ok()?;
    (f.kinds.get("dataSize") == Some(&Kind::Int)).then_some(())?;
    let size = f.params.get("dataSize").copied()?;
    if size != data.len() as f64 {
        return None;
    }
    adapter::decode(data)
}

/// The Effect › Pathfinder effect of [`PATHFINDER_COMMANDS`] that an integer `Command` names, when
/// every key of [`PATHFINDER_OPTIONS`] is there with its kind and value (Soft Mix's `Mix` from 0.01
/// to 1, as its Mixing Rate in percent, and the Pathfinder Options as [`pathfinder_options`] reads
/// them) and the only other key is the `DisplayString` text. `None` for anything else, which
/// keeps the drawn look, as [`effect`] does for a key written twice.
fn pathfinder_effect(f: &Filter) -> Option<Effect> {
    let known = f
        .kinds
        .iter()
        .all(|(key, kind)| (key == "DisplayString" && *kind == Kind::Other) || key == "Command" || PATHFINDER_OPTIONS.iter().any(|(k, ..)| k == key));
    if !known || !f.arrays.is_empty() || f.fill.is_some() || f.stroke.is_some() || f.stroke_pattern.is_some() || f.gradient || f.pattern.is_some() {
        return None;
    }
    if f.kinds.get("Command") != Some(&Kind::Int) {
        return None;
    }
    let command = f.params.get("Command").copied().filter(|c| c.is_finite() && c.fract() == 0.0 && *c >= 0.0)?;
    let id = *PATHFINDER_COMMANDS.get(usize::try_from(command as i64).ok()?)?;
    let soft_mix = id == "pathfinder.softMix";
    let fixed = PATHFINDER_OPTIONS.iter().all(|(key, kind, value)| {
        f.kinds.get(*key) == Some(kind) && (value.is_none() || (soft_mix && *key == "Mix") || f.params.get(*key).copied() == *value)
    });
    if !fixed {
        return None;
    }
    let mut params = pathfinder_options(f, id)?;
    if soft_mix {
        let mix = f.params.get("Mix").copied().filter(|m| (0.01..=1.0).contains(m))?;
        // Rounded to six decimals: a `Mix` of 0.3 is a rate of 30.
        params.insert("mixingRate".into(), json!((mix * 100.0 * 1e6).round() / 1e6));
    }
    Some(Effect { id: id.into(), params: Value::Object(params), visible: f.visible })
}

/// The Pathfinder Options in the dictionary of filter `f`, as the parameters of effect `id` that
/// differ from its defaults: `Precision` in micrometers, within the effect's range in points,
/// `RemovePoints` as Remove Redundant Points, and `ExtractUnpainted` as Divide and Outline Will
/// Remove Unpainted Artwork, which the other operations are read without, as they don't use it.
/// `None` when one of them has another value.
fn pathfinder_options(f: &Filter, id: &str) -> Option<Map<String, Value>> {
    let mut params = Map::new();
    let precision = f.params.get("Precision").copied()?;
    if precision != DEFAULT_PRECISION {
        let points = Some(precision_points(precision / MICROMETERS)).filter(|p| PATHFINDER_EFFECT_PRECISION.contains(p))?;
        params.insert("precision".into(), json!(points));
    }
    if switch(f, "RemovePoints", Kind::Bool).ok()?? {
        params.insert("removeRedundantPoints".into(), json!(true));
    }
    if switch(f, "ExtractUnpainted", Kind::Bool).ok()?? && pathfinder_removes_unpainted(id) {
        params.insert("removeUnpainted".into(), json!(true));
    }
    Some(params)
}

/// The fill or stroke basic filter `f` paints, `Ok(None)` when it paints nothing, `Err` when it
/// paints in a way this doesn't read or its dictionary holds a key twice.
fn paint_item(f: &Filter) -> Result<Option<StyleItem>, ()> {
    match f.name.as_str() {
        FILL if !f.paints.1 => Ok(None),
        FILL if f.repeated || (f.fill_last == LastPaint::Pattern && f.pattern.is_none()) => Err(()),
        FILL => match (&f.pattern, &f.gradient_of, &f.fill) {
            (.., Some(p)) if f.fill_last == LastPaint::Color => Ok(Some(StyleItem::Fill(p.clone()))),
            (_, Some((name, angle)), _) if f.fill_last == LastPaint::Gradient => Ok(Some(StyleItem::Gradient { name: name.clone(), angle: *angle })),
            (Some((name, matrix, controls)), ..) => Ok(Some(StyleItem::Pattern { name: name.clone(), matrix: *matrix, controls: controls.clone() })),
            (None, Some((name, angle)), _) => Ok(Some(StyleItem::Gradient { name: name.clone(), angle: *angle })),
            (None, None, _) if f.gradient => Ok(Some(StyleItem::Gradient { name: None, angle: 0.0 })),
            (None, None, Some(p)) => Ok(Some(StyleItem::Fill(p.clone()))),
            (None, None, None) => Err(()),
        },
        FREEFORM if f.on_stroke || f.repeated => Err(()),
        FREEFORM => f.freeform.clone().unwrap_or(Err(())).map(|fill| Some(StyleItem::Freeform(fill))),
        STROKE => stroke_item(f, StrokeAlign::Center),
        CALLIGRAPHIC => calligraphic_stroke(f).map(Some).ok_or(()),
        STROKE_OFFSET => offset_stroke(f),
        ART_BRUSH => art_stroke(f).map(Some).ok_or(()),
        _ => Err(()),
    }
}

/// The paint of a gradient stroke that names swatch `name` at `angle` degrees: a gradient of default
/// stops with that name and angle, until `read::ops` gives it the file's gradient.
fn named_gradient_paint(name: &str, angle: f64) -> Paint {
    use vectorcraft_color::gradient::{Gradient, GradientPaint};
    Paint::Gradient(Box::new(GradientPaint { angle, swatch: Some(name.to_string()), ..GradientPaint::new(Gradient::default()) }))
}

/// Is `item` a stroke painted with a gradient? Type, graphic styles, and paths and compound paths with
/// a stack ([`gradient_strokes_unread`]) are read with one: the drawn look of another object draws it.
fn gradient_stroke(item: &StyleItem) -> bool {
    stroke_gradient(item).is_some()
}

impl StyleItem {
    /// The name of the gradient that it fills with or that lies within its stroke. The path places one
    /// along or across a stroke, so that has no place to look for.
    pub fn placed_gradient(&self) -> Option<&str> {
        match self {
            StyleItem::Gradient { name, .. } => name.as_deref(),
            StyleItem::Stroke { gradient_mode: StrokeGradientMode::Within, .. } => stroke_gradient(self),
            _ => None,
        }
    }
}

/// Does `st` have a gradient on a stroke under an effect on the object that shows and reshapes its
/// outline? A path or compound path isn't read with it as a stack ([`ArtStyle::stacked`]).
fn gradient_strokes_unread(st: &ArtStyle) -> bool {
    st.items.iter().any(gradient_stroke) && vectorcraft_effects::has_geometry(&st.effects)
}

/// How stroke filter `f` lays out its gradient, the entry `BSGradStrokeType` of the stroke's
/// dictionary (the SDK's
/// [`GradientStrokeApplication`](https://ai-sdk-2020.84.nz/html/_a_i_beautiful_strokes_8h.html)):
/// within the stroke when it is 0 or missing, along it when it is 1 and across it when it is 2. `Err`
/// for another value or kind.
fn gradient_mode(f: &Filter) -> Result<StrokeGradientMode, ()> {
    if f.arrays.contains_key("BSGradStrokeType") {
        return Err(());
    }
    match entry(f, "BSGradStrokeType", Kind::Int)? {
        None | Some(0.0) => Ok(StrokeGradientMode::Within),
        Some(1.0) => Ok(StrokeGradientMode::Along),
        Some(2.0) => Ok(StrokeGradientMode::Across),
        Some(_) => Err(()),
    }
}

/// The name of the gradient that `item` strokes with ([`named_gradient_paint`]).
fn stroke_gradient(item: &StyleItem) -> Option<&str> {
    match item {
        StyleItem::Stroke { paint: Paint::Gradient(g), .. } => g.swatch.as_deref(),
        _ => None,
    }
}

/// A stroke filter `f`'s stroke, painting on side `align` of its path: `Ok(None)` when it paints
/// nothing, `Err` when it paints in a way this doesn't read or its dictionary holds a key twice.
fn stroke_item(f: &Filter, align: StrokeAlign) -> Result<Option<StyleItem>, ()> {
    if !f.paints.0 {
        return Ok(None);
    }
    if f.repeated {
        return Err(());
    }
    // Dashes aligned to corners and path ends (the switch in the stroke's dictionary): the look
    // draws them fitted between solid ends, which the reader checks the stroke against before it
    // takes it.
    let aligned = f.params.get("BSDashAdj").is_some_and(|v| *v != 0.0);
    // A gradient or pattern stroke names its swatch: `read::ops` places it. A color or pattern after a
    // gradient on the stroke replaces it.
    let paint = match (&f.stroke_gradient, &f.stroke_pattern) {
        (Some((name, angle)), _) => name.as_deref().map(|name| named_gradient_paint(name, *angle)),
        (None, Some((name, ..))) => Some(Paint::Pattern { pattern: name.clone(), xf: kurbo::Affine::IDENTITY }),
        (None, None) => f.stroke.clone(),
    };
    match paint {
        Some(paint) if (f.stroke_gradient.is_some() || !f.fill_gradient) && f.pattern.is_none() => Ok(Some(StyleItem::Stroke {
            paint,
            width: f.width,
            cap: f.cap,
            join: f.join,
            miter: f.miter,
            dash: f.dash.clone().map(|d| Dash { align_corners: aligned, ..d }),
            profile: width_profile(&f.arrays),
            align,
            // On a stroke in a color or a pattern the entry changes nothing.
            gradient_mode: if f.stroke_gradient.is_some() { gradient_mode(f)? } else { StrokeGradientMode::Within },
            brush: None,
            arrows: stroke_arrows(f)?,
            pattern: f.stroke_pattern.clone(),
        })),
        _ => Err(()),
    }
}

/// The arrowheads of stroke filter `f` ([`StrokeArrows`]; `None` without any). `Err` for heads
/// beside an arrowhead entry [`ARROW_ENTRIES`] doesn't name, a scale that isn't a number in
/// [`ARROW_SCALES`], or a symbol entry with no symbol's name.
fn stroke_arrows(f: &Filter) -> Result<Option<Box<StrokeArrows>>, ()> {
    let [start, end] = ARROW_ENDS;
    let arrows = StrokeArrows { start: arrow_end(f, start)?, end: arrow_end(f, end)? };
    if arrows.start.is_none() && arrows.end.is_none() {
        return Ok(None);
    }
    // Another arrowhead entry may change how the heads draw.
    if f.kinds.keys().any(|k| k.starts_with("BSArrow") && !ARROW_ENTRIES.contains(&k.as_str())) {
        return Err(());
    }
    Ok(Some(Box::new(arrows)))
}

/// The symbol and scale of the arrowhead that stroke filter `f` has on the end with the entries
/// `symbol` and `scale`; `None` and `Err` as for [`stroke_arrows`].
fn arrow_end(f: &Filter, (symbol, scale): (&str, &str)) -> Result<Option<(String, f64)>, ()> {
    if !f.kinds.contains_key(symbol) {
        return Ok(None);
    }
    let name = f.symbols.get(symbol).ok_or(())?;
    let pct = match f.kinds.get(scale) {
        None => Some(100.0),
        Some(Kind::Real) => entry(f, scale, Kind::Real)?,
        Some(_) => entry(f, scale, Kind::Int)?,
    };
    Ok(Some((name.clone(), pct.filter(|p| ARROW_SCALES.contains(p)).ok_or(())?)))
}

/// Takes out of `f`, a stroke that paints, the arrowhead of each end that isn't read, or both when
/// another entry may change how they draw ([`stroke_arrows`]). Was there one, on a stroke that is read
/// without it?
fn drop_unread_heads(f: &mut Filter) -> bool {
    if !matches!(f.name.as_str(), STROKE | STROKE_OFFSET) || !f.paints.0 || stroke_arrows(f).is_ok() {
        return false;
    }
    for (symbol, scale) in ARROW_ENDS {
        if arrow_end(f, (symbol, scale)).is_err() {
            f.kinds.remove(symbol);
            f.kinds.remove(scale);
        }
    }
    if stroke_arrows(f).is_err() {
        f.kinds.retain(|k, _| !k.starts_with("BSArrow"));
    }
    paint_item(f).is_ok()
}

/// Keeps a readable stroke without its unread brush and returns the brush's label.
fn drop_unread_brush(f: &mut Filter) -> Option<String> {
    if !matches!(f.name.as_str(), CALLIGRAPHIC | ART_BRUSH) || paint_item(f).is_ok() || !matches!(stroke_item(f, StrokeAlign::Center), Ok(Some(_))) {
        return None;
    }
    f.name = STROKE.into();
    Some(match &f.plugin_object {
        Some((name, _)) if !name.is_empty() => format!("brush `{name}`"),
        _ => f.title.clone().unwrap_or_else(|| "a brush".into()),
    })
}

/// A symbol the dictionary of `filter`, the basic filter being read, refers to,
/// `/GObjRef : (name) /SymbolArt ; (key) ,`, whose `/SymbolArt` `lex` has just read (`operands`:
/// the values before it, read by `names`): the symbol's name by its key in [`Filter::symbols`], the
/// key an entry of another kind. Outside a basic filter (`None`) nothing is read.
fn symbol_entry(lex: &mut Lexer, operands: &mut Vec<V>, other_entry: &mut Option<Option<String>>, names: &mut Names, filter: Option<&mut Filter>) {
    let Some(f) = filter else { return };
    let symbol = operands.iter().rev().find_map(|v| names.text(v));
    (*other_entry, *operands) = (None, vec![]);
    let at = lex.offset();
    // A comment line is no part of the entry.
    let mut next = || loop {
        match lex.next_token().map(|t| t.tok) {
            Some(Tok::Comment(_)) => continue,
            tok => return tok,
        }
    };
    let (close, key) = (next(), next());
    // Anything else is read as it comes (a `/KnownStyle` starting the next style, say).
    let key = match (close, key) {
        (Some(Tok::Word(b";")), Some(Tok::Str(key) | Tok::Hex(key))) => String::from_utf8_lossy(&key).into_owned(),
        // A name is the key only right before the entry's `,`.
        (Some(Tok::Word(b";")), Some(Tok::Name(key))) if next() == Some(Tok::Word(b",")) => obj::text(key),
        _ => {
            lex.seek(at);
            return;
        }
    };
    f.hold(key.clone(), Kind::Other);
    if let Some(symbol) = symbol {
        f.symbols.insert(key, symbol);
    }
}

/// A Stroke Offset filter `f`: a stroke whose own style is in its dictionary, aligned inside its
/// path when `StrokeOffsetInside` is 1 and outside when it is 0 (its `DisplayString` says which).
/// `Err` when that switch is missing or not a switch, or for a stroke [`paint_item`] doesn't read.
fn offset_stroke(f: &Filter) -> Result<Option<StyleItem>, ()> {
    let inside = switch(f, "StrokeOffsetInside", Kind::Bool)?.ok_or(())?;
    stroke_item(f, if inside { StrokeAlign::Inside } else { StrokeAlign::Outside })
}

/// The entries a Calligraphic brush's filter may hold, with the settings [`calligraphic_stroke`]
/// reads. Any other entry keeps the drawn look.
const CALLIGRAPHIC_ENTRIES: [&str; 14] = [
    "StrokeStyle",
    "DisplayString",
    "Brush",
    "Diameter",
    "DiameterVariation",
    "DiameterDependsOn",
    "Roundness",
    "RoundnessVariation",
    "RoundnessDependsOn",
    "Angle",
    "AngleVariation",
    "AngleDependsOn",
    "AngleRelativeTo",
    "Adobe Effect Expand Before Version", // brand-ok: the entry's name in the files
];

/// A Calligraphic brush's filter `f` as the stroke it paints: `None` when it isn't a stroke in a
/// color, names no Calligraphic brush, holds an entry or a width that isn't read, or its settings
/// aren't all there as numbers. Unknown variation codes and angles relative to the path keep the
/// drawn look.
fn calligraphic_stroke(f: &Filter) -> Option<StyleItem> {
    let real = |key: &str| entry(f, key, Kind::Real).ok().flatten();
    let code = |key: &str| entry(f, key, Kind::Int).ok().flatten();
    if !f.paints.0
        || f.gradient
        || f.pattern.is_some()
        || f.repeated
        || !f.arrays.is_empty()
        || !f.kinds.keys().all(|k| CALLIGRAPHIC_ENTRIES.contains(&k.as_str()))
    {
        return None;
    }
    if entry(f, "AngleRelativeTo", Kind::Int).ok()?.unwrap_or(0.0) != 0.0 {
        return None;
    }
    let (name, plugin) = f.plugin_object.as_ref()?;
    if plugin != CALLIGRAPHIC {
        return None;
    }
    let values = [real("Angle")?, real("Roundness")?, real("Diameter")?];
    let variation = [real("AngleVariation")?, real("RoundnessVariation")?, real("DiameterVariation")?].map(f64::abs);
    let codes = [code("AngleDependsOn")?, code("RoundnessDependsOn")?, code("DiameterDependsOn")?];
    if codes.into_iter().any(|code| super::brush::variation(code).is_none()) {
        return None;
    }
    Some(StyleItem::Stroke {
        paint: f.stroke.clone()?,
        width: f.width,
        cap: f.cap,
        join: f.join,
        miter: f.miter,
        dash: None,
        profile: None,
        align: StrokeAlign::Center,
        gradient_mode: StrokeGradientMode::Within,
        brush: Some((
            name.clone(),
            PathBrush::Calligraphic {
                settings: super::brush::calligraphic(values, variation, codes),
                known_variations: codes.into_iter().all(|code| super::brush::variation(code).is_some()),
            },
        )),
        pattern: None,
        arrows: None,
    })
}

/// The entries an Art brush's filter may hold, with the settings [`art_stroke`] reads and those of a
/// width that varies along the path or follows the pen ([`brush_profile`]). Any other entry keeps the
/// drawn look.
const ART_ENTRIES: [&str; 25] = [
    "StrokeStyle",
    "DisplayString",
    "Brush",
    "Proportional",
    "Segmented",
    "UpsideDown",
    "Counterclockwise",
    "ScaleYDependsOn",
    "Spacing",
    "StartSegmentLength",
    "EndSegmentLength",
    "Adjustment",
    "FoldAdjustment",
    "Scaling",
    "MinScaling",
    "MaxScaling",
    "Colorization",
    "Adobe Effect Expand Before Version", // brand-ok: the entry's name in the files
    "kAIBeautifulStrokesParamsDictKey",
    "BSWidthSource",
    "BSAdvStrokeDictionaryVersion",
    "BSScale",
    "BSScaleMin",
    "BSScaleMax",
    "BSTabletDataSource",
];

/// The width that varies along the path in an Art brush's filter `f`, which the brush follows in
/// place of its own: `Ok(None)` without one, or with one as wide as the stroke all along on a brush of a
/// fixed width (one whose width follows the pen draws at another width without it). `Err` for one this doesn't read: a `BSWidthSource` other than 2, another version of the dictionary, an array
/// that isn't one of the profile's, both the one width of the two sides and a width for each, or
/// arrays that aren't as long as each other, from 2 to 1024 positions in order from 0 to 1 and widths
/// of 0 or more. A `BSWidthSource` of 1 is no such width where [`pen_scale`] says so,
/// and the entries it comes with aren't read with another source or none.
fn brush_profile(f: &Filter) -> Result<Option<WidthProfile>, ()> {
    const AT: &str = "BSVariableWidthTValuesArray";
    const SIDES: [&str; 3] = ["BSCenteredWidthsArray", "BSLeftWidthsArray", "BSRightWidthsArray"];
    let (source, version) = (entry(f, "BSWidthSource", Kind::Int)?, entry(f, "BSAdvStrokeDictionaryVersion", Kind::Int)?);
    let pen_entries = ["BSScale", "BSScaleMin", "BSScaleMax", "BSTabletDataSource"].iter().any(|key| f.kinds.contains_key(*key));
    if pen_entries && source != Some(1.0) {
        return Err(());
    }
    if f.arrays.is_empty() && source.is_none() && version.is_none() {
        return Ok(None);
    }
    if version.is_some_and(|v| v != 1.0) {
        return Err(());
    }
    if source == Some(1.0) && f.arrays.is_empty() {
        return if pen_scale(f)? { Ok(None) } else { Err(()) };
    }
    if source != Some(2.0) {
        return Err(());
    }
    let at = f.arrays.get(AT).filter(|at| (2..=1024).contains(&at.len())).ok_or(())?;
    let placed = at.iter().all(|t| (0.0..=1.0).contains(t)) && at.is_sorted();
    let widths = |key: &&str| f.arrays.get(*key).is_none_or(|w| w.len() == at.len() && w.iter().all(|w| w.is_finite() && *w >= 0.0));
    let sides = SIDES.map(|key| f.arrays.contains_key(key));
    if !placed
        || !SIDES.iter().all(widths)
        || !matches!(sides, [true, false, false] | [false, true, true])
        || !f.arrays.keys().all(|k| k == AT || SIDES.contains(&k.as_str()))
    {
        return Err(());
    }
    let fixed = entry(f, "ScaleYDependsOn", Kind::Int)?.is_none_or(|v| v == 0.0);
    Ok(if fixed { width_profile(&f.arrays) } else { given_profile(&f.arrays) })
}

/// Check that the dictionary's pen scales match the Art brush filter's settings.
/// Return `Err` for an invalid entry. If present, `BSTabletDataSource` can be any `/Int`.
fn pen_scale(f: &Filter) -> Result<bool, ()> {
    let _ = entry(f, "BSTabletDataSource", Kind::Int)?;
    let mut agrees = entry(f, "ScaleYDependsOn", Kind::Int)?.is_some_and(|v| v != 0.0);
    for (key, own) in [("BSScale", "Scaling"), ("BSScaleMin", "MinScaling"), ("BSScaleMax", "MaxScaling")] {
        let (scale, own) = (entry(f, key, Kind::Real)?, entry(f, own, Kind::Real)?);
        agrees &= scale.is_none_or(|v| own.is_some_and(|own| (v - own).abs() <= 1e-6));
    }
    Ok(agrees)
}

/// The entries of an Art brush's filter that hold its settings, in the order of
/// [`super::brush::ArtSettings`], with how each is written and its value when the filter leaves it
/// out (`None`: the filter must hold it).
const ART_SETTINGS: [(&str, Kind, Option<f64>); 14] = [
    ("Colorization", Kind::Int, None),
    ("Scaling", Kind::Real, None),
    ("Spacing", Kind::Real, Some(0.0)),
    ("Adjustment", Kind::Int, Some(1.0)),
    ("Counterclockwise", Kind::Int, Some(0.0)),
    ("UpsideDown", Kind::Int, Some(0.0)),
    ("Proportional", Kind::Bool, Some(0.0)),
    ("MinScaling", Kind::Real, Some(1.0)),
    ("MaxScaling", Kind::Real, Some(1.0)),
    ("ScaleYDependsOn", Kind::Int, Some(0.0)),
    ("Segmented", Kind::Bool, Some(0.0)),
    ("StartSegmentLength", Kind::Real, Some(0.0)),
    ("EndSegmentLength", Kind::Real, Some(0.0)),
    ("FoldAdjustment", Kind::Bool, Some(1.0)),
];

/// An Art brush's filter `f` as the stroke it paints, with its settings: `None` when it isn't a
/// stroke in a color, names no Art brush, or holds an entry or a width that isn't read
/// ([`brush_profile`]) or a setting that isn't a number of its kind: its drawn look stays. Whether a
/// stroke draws the brush at these settings is [`super::brush::own_settings`]'s to say.
fn art_stroke(f: &Filter) -> Option<StyleItem> {
    if !f.paints.0 || f.gradient || f.pattern.is_some() || f.repeated || !f.kinds.keys().all(|k| ART_ENTRIES.contains(&k.as_str())) {
        return None;
    }
    let (name, plugin) = f.plugin_object.as_ref()?;
    if plugin != ART_BRUSH {
        return None;
    }
    let mut settings = [0.0; 14];
    for (slot, (key, kind, missing)) in settings.iter_mut().zip(ART_SETTINGS) {
        *slot = entry(f, key, kind).ok()?.or(missing)?;
    }
    // Under Tints, a stroke color linked to a swatch tints the art in that swatch (a spot color's
    // tints stay on its plate: `vectorcraft_brush::colorize`).
    let paint = f.stroke.clone()?;
    Some(StyleItem::Stroke {
        paint,
        width: f.width,
        cap: f.cap,
        join: f.join,
        miter: f.miter,
        dash: None,
        profile: brush_profile(f).ok()?,
        align: StrokeAlign::Center,
        gradient_mode: StrokeGradientMode::Within,
        brush: Some((name.clone(), PathBrush::Art(settings))),
        arrows: None,
        pattern: None,
    })
}

/// Builds an [`ArtStyle`] from a style's filter tree.
struct Builder<'a> {
    filters: &'a [Filter],
    plain: bool,
    /// A fill or stroke has Convert to Shape, which only a path or compound path is read with
    /// ([`path_row_takes`]).
    shaped: bool,
    /// The filters to pass over, by index, with those in them.
    skip: &'a HashSet<usize>,
}

impl Builder<'_> {
    fn children(&self, parent: usize) -> Vec<usize> {
        self.filters.iter().enumerate().filter(|(i, f)| f.parent == Some(parent) && !self.skip.contains(i)).map(|(i, _)| i).collect()
    }

    /// The filters in `root`, or the standalone filter, excluding skipped filters.
    fn top(&self, root: usize) -> Vec<usize> {
        if self.skip.contains(&root) {
            Vec::new()
        } else if self.filters[root].compound {
            self.children(root)
        } else {
            vec![root]
        }
    }

    /// What the effects among `kids`, the filters of one fill or stroke, could change: its own paint,
    /// and its other effects' distances.
    fn under(&self, kids: &[usize]) -> Under {
        let mut under = Under { strokes: false, patterns: false };
        let mut effects = 0;
        for c in kids.iter().map(|&k| &self.filters[k]).filter(|c| !c.compound) {
            match c.name.as_str() {
                BLEND => {}
                name if is_paint(name) => match paint_item(c) {
                    Ok(Some(StyleItem::Stroke { pattern, .. })) => {
                        under.strokes = true;
                        under.patterns |= pattern.is_some();
                    }
                    Ok(Some(StyleItem::Pattern { .. })) => under.patterns = true,
                    _ => {}
                },
                _ => effects += 1,
            }
        }
        under.strokes |= effects > 1;
        under
    }

    /// The fill or stroke a stack holds as `id`: a basic one, or a chain of one with its effects
    /// and transparency.
    fn item(&mut self, id: usize) -> Option<(StyleItem, ItemLook)> {
        let filters = self.filters;
        let f = &filters[id];
        if !f.compound {
            return match paint_item(f) {
                Ok(item) => item.map(|i| {
                    let overprint = item_overprints(&i, f.overprint);
                    (i, ItemLook { visible: f.visible, overprint, ..ItemLook::default() })
                }),
                Err(()) => {
                    self.plain = false;
                    None
                }
            };
        }
        if f.name != CHAIN {
            self.plain = false;
            return None;
        }
        let mut look = ItemLook { visible: f.visible, ..ItemLook::default() };
        let mut painted: Option<StyleItem> = None;
        let mut paints = 0;
        let kids = self.children(id);
        let under = self.under(&kids);
        for k in kids {
            let c = &filters[k];
            match c.name.as_str() {
                _ if c.compound => self.plain = false,
                name if is_paint(name) => {
                    paints += 1;
                    look.visible &= c.visible;
                    match paint_item(c) {
                        Ok(item) => {
                            look.overprint = item.as_ref().is_some_and(|i| item_overprints(i, c.overprint));
                            painted = item;
                        }
                        Err(()) => self.plain = false,
                    }
                }
                BLEND => {
                    if let Some((mode, opacity)) = c.xy {
                        (look.blend, look.opacity) = (super::read::blend_mode(mode), opacity);
                    }
                }
                // A fill's or stroke's own Pathfinder effect isn't read: what it draws there is the
                // drawn look's. So is what Convert to Shape draws there on anything but a path or
                // compound path.
                _ => match effect(c, under) {
                    Some(e) if !is_pathfinder(&e.id) => {
                        self.shaped |= e.id.starts_with("convertToShape.");
                        look.effects.push(e);
                    }
                    _ => self.plain = false,
                },
            }
        }
        if paints != 1 {
            self.plain = false;
        }
        painted.map(|p| (p, look))
    }

    /// A stack's fills and strokes, bottom first, and how many of them paint below its contents.
    fn stack(&mut self, id: usize, st: &mut ArtStyle) {
        // Listed top first.
        let mut top_first = vec![];
        let mut contents_at = None;
        for k in self.children(id) {
            if self.filters[k].name == CONDUIT {
                contents_at = Some(top_first.len());
                st.contents_hidden |= !self.filters[k].visible;
                continue;
            }
            if let Some(item) = self.item(k) {
                top_first.push(item);
            }
        }
        let below = contents_at.map(|at| top_first.len() - at);
        for (item, look) in top_first.into_iter().rev() {
            st.items.push(item);
            st.looks.push(look);
        }
        st.contents_index = below.filter(|n| *n > 0);
    }
}

/// Is `e`, on the whole object, an effect any object is read with? Of the Distort & Transform
/// effects: Transform (Random is never read; with copies, on objects other than type only where it
/// draws as the drawn look: `read::ops`' `style_marker`), Twist, a Tweak that moves nothing, Free
/// Distort, and Pucker & Bloat and Zig Zag (on objects other than type only where they draw their
/// drawn look's outlines, Pucker & Bloat at 0 aside: `read::ops`' `styled`). Gaussian Blur blurs what
/// the object paints, a group's members together (`styled` keeps the drawn look of an object whose
/// style gradient it can't place). Which objects Transform, Twist and Free Distort are read on is
/// `read::ops`' `moves_with`.
fn any_object_takes(e: &Effect) -> bool {
    match e.id.as_str() {
        "stylize.dropShadow"
        | "stylize.innerGlow"
        | "stylize.outerGlow"
        | "stylize.feather"
        | "stylize.roundCorners"
        | "stylize.scribble"
        | "convertToShape.rectangle"
        | "convertToShape.roundedRectangle"
        | "convertToShape.ellipse"
        | "path.offsetPath"
        | "path.outlineObject"
        | "path.outlineStroke"
        | "distort.freeDistort"
        | "distort.puckerBloat"
        | "distort.transform"
        | "distort.twist"
        | "distort.tweak"
        | "distort.zigZag"
        | "blur.gaussian"
        | vectorcraft_effects::CROP_MARKS
        | vectorcraft_effects::RASTERIZE => true,
        id => is_pathfinder(id),
    }
}

/// Is effect `id` with parameters `params`, on one fill or stroke, one a path or compound path is read
/// with beside any other such effect ([`ArtStyle::path_warp`])? A Warp, Round Corners, Convert to
/// Shape, Offset Path, Outline Object, Outline Stroke, Pucker & Bloat, Twist and Zig Zag are, but no
/// Ellipse sized from the object ([`shape_effect`]) and no Outline Stroke with a width of its own,
/// which the file doesn't hold. So are Scribble at seed 0 (the file holds no seed), Transform without
/// copies or Random, and Free Distort when its corners make a parallelogram. The object still has to
/// draw as its drawn look (`read::ops`' `styled`).
pub fn path_row_takes(id: &str, params: &serde_json::Value) -> bool {
    match id {
        "stylize.roundCorners"
        | "convertToShape.rectangle"
        | "convertToShape.roundedRectangle"
        | "path.offsetPath"
        | "path.outlineObject"
        | "distort.puckerBloat"
        | "distort.twist"
        | "distort.zigZag" => true,
        "convertToShape.ellipse" => !random_transform::flag(params, "relative", true),
        "path.outlineStroke" => params["width"].is_null(),
        "stylize.scribble" => random_transform::num(params, "seed", 0.0) == 0.0,
        "distort.transform" => random_transform::number(params, "copies") == Some(0.0) && !random_transform::flag(params, "random", false),
        "distort.freeDistort" => affine(params),
        id => id.starts_with("warp."),
    }
}

/// Are `effects`, those of one fill or stroke, ones a path or compound path is read with
/// ([`ArtStyle::path_warp`]): each one that [`path_row_takes`], or Offset Path and Transforms alone,
/// which may then make copies? Another effect beside the copies would reshape or bend each of them.
fn row_takes(effects: &[Effect]) -> bool {
    let copied = |e: &Effect| e.id == "path.offsetPath" || (e.id == "distort.transform" && !random_transform::flag(&e.params, "random", false));
    effects.iter().all(|e| path_row_takes(&e.id, &e.params)) || effects.iter().all(copied)
}

/// The effects that leave an image's pixels and place as they are: an image with only these is read
/// with them whatever its drawn look, which is drawn without them.
pub const RASTER_EFFECTS: [&str; 5] = ["stylize.dropShadow", "stylize.innerGlow", "stylize.outerGlow", "stylize.feather", "blur.gaussian"];

/// Are `effects` one or several Warps and Transforms, in any order, with any number of
/// [`RASTER_EFFECTS`]?
fn reshapes_images(effects: &[Effect]) -> bool {
    let mut shapes = effects.iter().filter(|e| !RASTER_EFFECTS.contains(&e.id.as_str())).peekable();
    shapes.peek().is_some() && shapes.all(|e| e.id.starts_with("warp.") || e.id == "distort.transform")
}

/// Does a Gaussian Blur among `effects`, on the whole object, draw in VectorCraft in the order they
/// are listed in? VectorCraft bends and reshapes an object before it blurs it, so a blur listed before
/// an effect that reshapes would draw otherwise than the file has it. A Transform is no such effect on
/// an image (`image`): the blur moves, turns and scales with the art, and each copy carries it, so a
/// blur may be listed before one that [`scales_evenly`] (`image_look`'s `blurs_follow` checks what
/// depends on the image).
fn blur_in_order(effects: &[Effect], image: bool) -> bool {
    let shown = effects.iter().filter(|e| e.visible);
    shown.skip_while(|e| e.id != "blur.gaussian").all(|e| match e.id.as_str() {
        "distort.transform" => image && scales_evenly(e),
        id => !vectorcraft_effects::is_geometry(id),
    })
}

/// Does `st` have effects of its own on a fill or stroke that a path or compound path isn't read with
/// ([`ArtStyle::stacked`])?
fn row_effects_unread(st: &ArtStyle) -> bool {
    if st.looks.iter().all(|l| l.effects.is_empty()) {
        return false;
    }
    let patterned = st.items.iter().any(|i| matches!(i, StyleItem::Pattern { .. }));
    let unread = |l: &ItemLook| l.effects.iter().any(|e| !RASTER_EFFECTS.contains(&e.id.as_str()));
    patterned || st.effects.iter().any(|e| e.visible) || st.looks.iter().any(unread)
}

/// Does Transform `e` scale the object by the same factor in every direction, mirrored or not, or not
/// at all with Transform Objects off? VectorCraft scales a blur's radius by one factor, and what the
/// blur painted scaled more one way than the other isn't such a blur.
fn scales_evenly(e: &Effect) -> bool {
    let size = |key: &str| random_transform::num(&e.params, key, 100.0).abs();
    let (h, v) = (size("scaleH"), size("scaleV"));
    !random_transform::flag(&e.params, "objects", true) || (h - v).abs() <= 1e-6 * h.max(v)
}

/// Does every Bas Relief filter in `filters` have a settings block, so that it reads from its
/// settings and not from its defaults standing in?
fn bas_relief_read(filters: &[Filter]) -> bool {
    filters.iter().all(|f| f.name != BAS_RELIEF || f.data.is_some())
}

/// Is `e` read on the whole object: Bas Relief when `bas_relief` says its settings were read, and
/// otherwise what [`any_object_takes`] says?
fn object_takes(e: &Effect, bas_relief: bool) -> bool {
    if e.id == "sketch.basRelief" {
        return bas_relief;
    }
    any_object_takes(e)
}

/// Do Free Distort params `p`'s corners (top left, top right, bottom right, bottom left) make a
/// parallelogram, so that the bilinear map is affine and every map `version` draws the same?
pub fn affine(p: &serde_json::Value) -> bool {
    let Some(c) = p["corners"].as_array() else { return false };
    let at = |i: usize, axis: usize| c.get(i).and_then(|c| c.get(axis)).and_then(serde_json::Value::as_f64);
    (0..2).all(|axis| match (at(0, axis), at(1, axis), at(2, axis), at(3, axis)) {
        (Some(tl), Some(tr), Some(br), Some(bl)) => {
            // The corners are fractions of the object's box, divided out of the file's rounded
            // decimals; the tolerance is relative to how far apart they lie, not where.
            let (lo, hi) = [tl, tr, br, bl].iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
            ((tl + br) - (tr + bl)).abs() <= 1e-5 * (hi - lo).max(1.0)
        }
        _ => false,
    })
}

/// Effect `e` of filter `f`, listed after the stack of the object's chain. A Pathfinder effect there
/// applies after the object's fills and strokes, which changes what some operations draw
/// ([`vectorcraft_effects::after_paint_matters`]). Earlier versions of VectorCraft listed every
/// Pathfinder effect there, without the `DisplayString` it now writes for one that applies after the
/// paint, so in its `own` data one without that text applies to the members.
fn after_paint(mut e: Effect, f: &Filter, own: bool) -> Effect {
    if vectorcraft_effects::after_paint_matters(&e.id)
        && (!own || f.kinds.contains_key("DisplayString"))
        && let Value::Object(params) = &mut e.params
    {
        params.insert(PATHFINDER_AFTER_PAINT.into(), json!(true));
    }
    e
}

/// Is `name` that of a filter that paints a fill or a stroke ([`paint_item`])?
fn is_paint(name: &str) -> bool {
    matches!(name, FILL | FREEFORM | STROKE | STROKE_OFFSET | CALLIGRAPHIC | ART_BRUSH)
}

/// Is `e` read only as the one effect of a style: Crop Marks or Rasterize?
fn read_alone(e: &Effect) -> bool {
    [vectorcraft_effects::CROP_MARKS, vectorcraft_effects::RASTERIZE].contains(&e.id.as_str())
}

/// How many effects `st` has, on the object and on its fills and strokes.
fn effect_count(st: &ArtStyle) -> usize {
    st.effects.len() + st.looks.iter().map(|l| l.effects.len()).sum::<usize>()
}

/// Do `effects` have a visible Transform that makes copies?
pub(super) fn transforms_copies(effects: &[Effect]) -> bool {
    effects.iter().any(|e| e.visible && e.id == "distort.transform" && e.params["copies"].as_f64().is_some_and(|n| n >= 1.0))
}

/// How many fills, strokes and effects `st` has.
fn part_count(st: &ArtStyle) -> usize {
    let one_paint = st.one_paint.as_ref().and_then(|items| items.as_ref().ok()).map_or(0, Vec::len);
    st.items.len() + one_paint + effect_count(st)
}

/// Does `st` have a stroke with a paint?
fn paints_a_stroke(st: &ArtStyle) -> bool {
    st.items.iter().any(|i| matches!(i, StyleItem::Stroke { paint, .. } if !paint.is_none()))
}

/// Is `f` a visible Inner Glow with no color in the file ([`ArtStyle::default_inner_glow`])?
fn glows_without_color(f: &Filter) -> bool {
    f.name == INNER_GLOW && f.visible && !f.kinds.contains_key("gclr")
}

/// The style of `filters`, with [`ArtStyle::without_unread`] where only effects on the object aren't read
/// and [`ArtStyle::partial`] where it isn't plain. `own`: VectorCraft wrote them ([`after_paint`]).
fn style(filters: &mut [Filter], own: bool) -> ArtStyle {
    let skip = HashSet::new();
    let (mut st, unread, _) = style_of(filters, own, false, &skip);
    if unread {
        st.without_unread = Some(style_of(filters, own, true, &skip).0).filter(|rest| rest.plain).map(Box::new);
    }
    if !st.plain {
        st.partial = partial_style(filters, own).map(Box::new);
    }
    st
}

/// The style of `filters` without unread parts, including brushes and arrowheads.
fn partial_style(filters: &mut [Filter], own: bool) -> Option<PartialStyle> {
    let headless = filters.iter_mut().map(drop_unread_heads).filter(|dropped| *dropped).count() > 0;
    let brushes: Vec<_> = filters.iter_mut().enumerate().filter_map(|(i, f)| drop_unread_brush(f).map(|name| (i, name))).collect();
    let mut left = LeftOut::unread(filters);
    if headless {
        left.parts.add(AN_ARROWHEAD);
    }
    let (mut style, _, mut read) = style_of(filters, own, false, &left.skip);
    if !read && left.drop_default_glows(filters, &style) {
        (style, _, read) = style_of(filters, own, false, &left.skip);
    }
    if !read {
        left.clashing(filters, &style);
        (style, _, read) = style_of(filters, own, false, &left.skip);
    }
    read.then(|| {
        style.plain = true;
        for (i, name) in brushes {
            if !left.skip.contains(&i) {
                left.parts.add(name);
            }
        }
        let pattern_left_out = left.skip.iter().any(|i| filters[*i].paints_pattern());
        PartialStyle { style, left_out: left.parts.names, paint_left_out: left.paint, pattern_left_out }
    })
}

/// The filters of a style that aren't read, for [`partial_style`].
#[derive(Default)]
struct LeftOut {
    /// Their indexes, with those of the filters in them.
    skip: HashSet<usize>,
    /// What each is ([`PartialStyle::left_out`]).
    parts: PartNames,
    /// Is one of them a fill or stroke ([`PartialStyle::paint_left_out`])?
    paint: bool,
}

impl LeftOut {
    /// The effects, fills and strokes of `filters` that aren't read, each on its own.
    fn unread(filters: &[Filter]) -> Self {
        let mut left = Self::default();
        let Some(root) = filters.iter().position(|f| f.parent.is_none()) else { return left };
        let chained = filters[root].compound && filters[root].name == CHAIN;
        let none = HashSet::new();
        let b = Builder { filters, plain: true, shaped: false, skip: &none };
        for id in b.top(root) {
            let f = &filters[id];
            match f.name.as_str() {
                STACK if f.compound => b.children(id).into_iter().filter(|k| filters[*k].name != CONDUIT).for_each(|k| left.row(&b, k)),
                CONDUIT | BLEND => {}
                name if is_paint(name) || name == CHAIN => left.row(&b, id),
                _ if whole_effect(f).is_some_and(|e| chained || !is_pathfinder(&e.id)) => {}
                _ => left.leave(id, f),
            }
        }
        // A filter comes after the one it is in.
        for (i, f) in filters.iter().enumerate() {
            if f.parent.is_some_and(|p| left.skip.contains(&p)) {
                left.skip.insert(i);
            }
        }
        left
    }

    /// What isn't read of the fill or stroke `id` of a stack ([`Builder::item`]): its effects, or all of
    /// it when its paint isn't read.
    fn row(&mut self, b: &Builder<'_>, id: usize) {
        let f = &b.filters[id];
        if !f.compound {
            if paint_item(f).is_err() {
                self.leave_paint(id, f);
            }
            return;
        }
        let kids = b.children(id);
        let paints: Vec<&Filter> = kids.iter().map(|&k| &b.filters[k]).filter(|c| !c.compound && is_paint(&c.name)).collect();
        if let Some(unread) = paints.iter().find(|c| paint_item(c).is_err()) {
            return self.leave_paint(id, unread);
        }
        if f.name != CHAIN || paints.len() != 1 {
            return self.leave_paint(id, f);
        }
        // First the effects that aren't read whatever is beside them. How the others are read depends on
        // the effects that are left.
        let on_its_own: Vec<usize> = kids.iter().copied().filter(|&k| is_paint(&b.filters[k].name)).collect();
        let read = |k: usize, under: Under| {
            let c = &b.filters[k];
            !c.compound && (c.name == BLEND || is_paint(&c.name) || effect(c, under).is_some_and(|e| !is_pathfinder(&e.id)))
        };
        let alone = b.under(&on_its_own);
        let left: Vec<usize> = kids.iter().copied().filter(|&k| read(k, alone)).collect();
        let under = b.under(&left);
        for k in kids {
            if !read(k, alone) || !read(k, under) {
                self.leave(k, &b.filters[k]);
            }
        }
    }

    /// Drops Inner Glow without a color over a stroke, before counting the remaining effects.
    fn drop_default_glows(&mut self, filters: &[Filter], st: &ArtStyle) -> bool {
        if !st.default_inner_glow || !paints_a_stroke(st) {
            return false;
        }
        let before = self.skip.len();
        for (i, f) in filters.iter().enumerate() {
            if glows_without_color(f) && !self.skip.contains(&i) {
                self.leave(i, f);
            }
        }
        self.skip.len() != before
    }

    /// Drops Pathfinder after another effect, and Crop Marks or Rasterize beside other effects.
    fn clashing(&mut self, filters: &[Filter], st: &ArtStyle) {
        let Some(root) = filters.iter().position(|f| f.parent.is_none()) else { return };
        let top = Builder { filters, plain: true, shaped: false, skip: &self.skip }.top(root);
        let several = effect_count(st) > 1;
        let mut reshaped = false;
        for id in top {
            let f = &filters[id];
            if f.compound || is_paint(&f.name) {
                continue;
            }
            let Some(e) = whole_effect(f) else { continue };
            if (several && read_alone(&e)) || (reshaped && is_pathfinder(&e.id)) {
                self.leave(id, f);
            } else {
                reshaped |= !is_pathfinder(&e.id);
            }
        }
    }

    /// [`Self::leave`] for a fill or stroke of a stack.
    fn leave_paint(&mut self, id: usize, f: &Filter) {
        self.paint = true;
        self.leave(id, f);
    }

    /// Leave out filter `id`, named after `f`: itself, or the paint in it that isn't read.
    fn leave(&mut self, id: usize, f: &Filter) {
        self.skip.insert(id);
        let name = match f.name.as_str() {
            _ if f.compound => "a fill or stroke",
            FILL | FREEFORM => A_FILL,
            name if is_paint(name) => A_STROKE,
            _ => f.title.as_deref().unwrap_or("an effect"),
        };
        self.parts.add(name);
    }
}

/// The style of `filters`, and whether it has effects on the object that aren't read: with
/// `leave_out` it is read as if it didn't have them, and otherwise it isn't plain. `own` as in [`style`].
/// The filters `skip` are passed over. The last value is whether everything else is read: so is a style
/// that is not plain only because of Convert to Shape on a fill or stroke.
fn style_of(filters: &[Filter], own: bool, leave_out: bool, skip: &HashSet<usize>) -> (ArtStyle, bool, bool) {
    let mut unread = false;
    let mut st = ArtStyle {
        named: filters.iter().flat_map(|f| f.named.iter().cloned()).collect(),
        plain: true,
        overprint: filters.iter().any(Filter::overprints),
        knockout_shape: filters.iter().any(|f| f.knockout_shape),
        ..ArtStyle::default()
    };
    let Some(root) = filters.iter().position(|f| f.parent.is_none()) else { return (st, false, true) };
    let mut b = Builder { filters, plain: true, shaped: false, skip };
    let chained = filters[root].compound && filters[root].name == CHAIN;
    let mut past_stack = false;
    for id in b.top(root) {
        let f = &filters[id];
        match f.name.as_str() {
            STACK if f.compound => {
                b.stack(id, &mut st);
                past_stack = true;
            }
            name if is_paint(name) || name == CHAIN => {
                if let Some((item, look)) = b.item(id) {
                    st.items.push(item);
                    st.looks.push(look);
                }
            }
            CONDUIT => st.contents_hidden |= !f.visible,
            // The object's own transparency, which its look carries too.
            BLEND => {
                if let Some((mode, opacity)) = f.xy {
                    let (isolate, knockout) = f.xy_group.unwrap_or((false, Knockout::Off));
                    st.transparency = Some((opacity, super::read::blend_mode(mode), isolate, knockout));
                    st.transparency_knockout_shape = f.knockout_shape;
                }
            }
            // The object's Pathfinder effects are read only in its own chain.
            _ => match whole_effect(f) {
                Some(e) if chained || !is_pathfinder(&e.id) => st.effects.push(if past_stack { after_paint(e, f, own) } else { e }),
                _ => unread = true,
            },
        }
    }
    b.plain &= leave_out || !unread;
    st.pattern_stroke = filters.iter().any(|f| f.paints.0 && f.stroke_pattern.is_some());
    st.pathfinder = st.effects.iter().any(|e| is_pathfinder(&e.id));
    // A group's Pathfinder effects are drawn before its other effects: one listed after another
    // effect keeps the drawn look.
    if st.effects.iter().skip_while(|e| is_pathfinder(&e.id)).any(|e| is_pathfinder(&e.id)) {
        b.plain = false;
    }
    // Crop Marks and Rasterize are read as the object's only effect: how VectorCraft orders them among
    // others, those of its fills and strokes included, hasn't been compared with a file.
    if effect_count(&st) > 1 && st.effects.iter().any(read_alone) {
        b.plain = false;
    }
    // The file's inner glow covers the object's strokes too, and VectorCraft's stays inside its outline.
    st.default_inner_glow = filters.iter().enumerate().any(|(i, f)| glows_without_color(f) && !skip.contains(&i));
    if st.default_inner_glow && paints_a_stroke(&st) {
        b.plain = false;
    }
    st.plain = b.plain && !b.shaped;
    let bas_relief = bas_relief_read(filters);
    let count = |stroke: bool| st.items.iter().filter(|i| matches!(i, StyleItem::Stroke { .. }) == stroke).count();
    // What a blur's pixels measure in a document at another scale than 1 isn't known. A blur that is
    // off draws nothing.
    let blur_unscaled = filters.iter().filter(|f| f.name == GAUSSIAN && f.visible).all(|f| f.params.get("PrevDocScale").is_none_or(|v| *v == 1.0));
    let blur_as_drawn = blur_unscaled && blur_in_order(&st.effects, false);
    let simple = st.plain
        && blur_as_drawn
        && count(true) <= 1
        && count(false) <= 1
        && st.items.iter().all(|i| matches!(i, StyleItem::Fill(_) | StyleItem::Freeform(_) | StyleItem::Stroke { pattern: None, .. } | StyleItem::Gradient { .. }))
        && !st.items.iter().any(gradient_stroke)
        && st.looks.iter().all(|l| l.visible && l.opacity >= 1.0 && l.blend == BlendMode::Normal && l.effects.is_empty())
        && st.effects.iter().all(|e| object_takes(e, bas_relief))
        // An effect that moves the outline is drawn on its own: with others, their order and what
        // scales with it aren't kept.
        && (!st.moves_outline() || st.effects.len() == 1)
        // Pathfinder effects on a group with no fills or strokes of its own (`styled` checks the group).
        && (!st.pathfinder || st.items.is_empty());
    // A stroke with one centered width array is checked against the drawn look, which holds the outline as the file draws it.
    st.centered = filters.iter().any(centered_widths);
    (st.simple, st.uneven) = (simple && !st.centered, simple && st.centered);
    st.stacked = !st.uneven
        && st.plain
        && blur_as_drawn
        && !st.pathfinder
        && !st.moves_outline()
        && st.items.iter().all(|i| {
            matches!(i, StyleItem::Fill(_) | StyleItem::Freeform(_) | StyleItem::Gradient { .. } | StyleItem::Pattern { .. } | StyleItem::Stroke { brush: None, pattern: None, .. })
        })
        && !gradient_strokes_unread(&st)
        && !row_effects_unread(&st)
        && st.effects.iter().all(any_object_takes)
        // A pattern fill under the object's effects keeps the drawn look, a conservative rule: in
        // one file a Scribble over a pattern fill drew unlike its look, its tiles placed as the
        // look's are (why isn't established).
        && (st.effects.is_empty() || !st.items.iter().any(|i| matches!(i, StyleItem::Pattern { .. })));
    st.image_shape = st.plain
        && blur_unscaled
        && blur_in_order(&st.effects, true)
        && reshapes_images(&st.effects)
        && st.items.iter().all(|i| matches!(i, StyleItem::Fill(p) | StyleItem::Stroke { paint: p, .. } if p.is_none()))
        && st.looks.iter().all(|l| l.effects.is_empty());
    let warp = |e: &&Effect| e.id.starts_with("warp.");
    let counted = st.effects.iter().filter(warp).count() + st.looks.iter().map(|l| l.effects.len()).sum::<usize>();
    st.path_warp = b.plain
        && blur_as_drawn
        && (1..=MAX_PATH_WARPS).contains(&counted)
        && !st.centered
        && !st.pathfinder
        && !st.moves_outline()
        && st
            .items
            .iter()
            .all(|i| matches!(i, StyleItem::Fill(_) | StyleItem::Gradient { .. } | StyleItem::Stroke { brush: None, pattern: None, .. }))
        && !st.items.iter().any(gradient_stroke)
        && !st.items.iter().all(|i| matches!(i, StyleItem::Fill(p) | StyleItem::Stroke { paint: p, .. } if p.is_none()))
        && st.looks.iter().all(|l| row_takes(&l.effects))
        && st.effects.iter().all(|e| warp(&e) || any_object_takes(e));
    (st, unread, b.plain)
}

/// Whether `f` is a painted Stroke Style filter with a variable width written as one centered array,
/// `BSCenteredWidthsArray`. A Stroke Offset filter's profile and one written as each side's widths
/// (`BSLeftWidthsArray` and `BSRightWidthsArray`, as VectorCraft saves it) are not.
fn centered_widths(f: &Filter) -> bool {
    let each_side = f
        .arrays
        .get("BSVariableWidthTValuesArray")
        .is_some_and(|at| ["BSLeftWidthsArray", "BSRightWidthsArray"].iter().all(|key| f.arrays.get(*key).is_some_and(|w| w.len() == at.len())));
    f.name == STROKE && f.paints.0 && !each_side && width_profile(&f.arrays).is_some()
}

mod adapter;
pub(super) mod freeform;
#[cfg(test)]
mod tests;
