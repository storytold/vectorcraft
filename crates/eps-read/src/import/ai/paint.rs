//! Colours and gradients of the editing data.
//!
//! - Colours: `g`/`G` grey (1 is white), `k`/`K` CMYK, `x`/`X` a named CMYK colour at a tint
//!   (`c m y k (name) tint`; tint 0 is the full colour), `Xa`/`XA` RGB (`c m y k r g b`, the CMYK
//!   values its equivalent), `Xx`/`XX` a named colour of any model
//!   (`c m y k [r g b | L a b] (name) tint type`, type 0 CMYK, 1 RGB, 2 Lab; for a type 1 colour at a
//!   tint, the CMYK values in files users sent are the tint's own), `Xk`/`XK` a global process
//!   colour (its operands as `Xx`'s: a global swatch that isn't an ink of its own), `Xs`/`XS`
//!   (`c m y k (name) tint`) and `Xz`/`XZ` (`c m y k r g b (name) tint type`) the
//!   Registration colour at a tint, as written in files users sent. Lower case paints fills, upper
//!   case strokes.
//! - Gradient definitions: `(name) type stops Bd`, its stops as `colour style [opacity 6]
//!   midpoint ramp Bs` (style 0 grey, 1 CMYK, 2 RGB with its CMYK, 3 and 4 named colours), `BD`.
//! - A gradient on an object: `[flag] Bb` (1: the stroke), `flag (name) x y angle length a b c d
//!   tx ty Bg`, the focal point `x y angle length Bh`, `flag BB`. Newer files write the gradient's
//!   place as matrices after `Bg` (whose own numbers are then not in art space): `a b c d tx ty Xm`
//!   takes the unit vector (a radial's unit circle) onto the gradient's whole ramp (0 to 100, its
//!   angle and length in it), and `a b c d tx ty Bm` takes it onto the part between two stops next to each other, one
//!   `Bm` for each pair in the order of the ramp (`Bc`, around them, are the caps past the first and
//!   last stops). Without `Xm`, a radial gradient's one `Bm` takes the unit circle onto it.
//!
//! - The name shown for a gradient's or a pattern's name in the file is the part before its first
//!   newline (`\n`), shortened when it is too long ([`ShownNames`]).
//!
//! "AI7 spec": Adobe Illustrator File Format Specification, version 7.0 (1998), listed by PRONOM at
//! https://www.nationalarchives.gov.uk/PRONOM/fmt/423; §3.5 documents the gradient operators and §4
//! the names of global objects.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use kurbo::{Affine, Point, Vec2};
use vectorcraft_color::gradient::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, TintSource};
use vectorcraft_color::{Color, MidpointCurve, Paint};

use super::MAX_PATTERNS;
use super::lex::{Lexer, Tok};
use super::obj::{NameEncoding, Names, ReadAs, V, numbered_name, numbered_stem, paint_shown, paint_shown_whole};

/// Largest number of stops read in one gradient.
pub const MAX_STOPS: usize = 256;

/// The position of a pattern's name and its four tile bounds in the first operands.
pub(super) fn pattern_head(vals: &[V]) -> Option<(usize, [f64; 4])> {
    let at = vals.iter().position(|v| matches!(v, V::Str(_)))?;
    let tile: Vec<_> = vals.get(at + 1..at + 5)?.iter().filter_map(V::num).collect();
    let [x0, y0, x1, y1] = tile.as_slice() else { return None };
    Some((at, [*x0, *y0, *x1, *y1]))
}

/// The least and the greatest midpoint a stop is read with; one past them is moved to the nearer.
pub const STOP_MIDPOINTS: (f64, f64) = (0.13, 0.87);

/// A colour read with the swatch it names (spot and global colours).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Named {
    pub name: String,
    /// The full colour.
    pub color: Color,
    /// The ink's RGB color, where [`Self::color`] is the CMYK one the file gives beside it in a CMYK
    /// document: its tints are this one mixed with white, as the preview images and the CMYK values of
    /// tints in files users sent have them.
    pub rgb: Option<Color>,
    pub tint: f32,
    /// An ink of its own (a spot colour), not a global process colour.
    pub spot: bool,
}

impl Named {
    /// The color at the tint.
    fn tinted(&self) -> Color {
        self.rgb.filter(|_| self.tint < 1.0).unwrap_or(self.color).tinted(self.tint)
    }

    /// Does `tint` of the color show none of it? A tint so low that it rounds to none doesn't either.
    pub(super) fn is_blank_at(&self, tint: f32) -> bool {
        let full = self.rgb.unwrap_or(self.color);
        let blank = full.tinted(0.0);
        tint <= 0.0 || (full != blank && full.tinted(tint) == blank)
    }

    /// [`Self::is_blank_at`] its own tint.
    pub(super) fn is_blank(&self) -> bool {
        self.is_blank_at(self.tint)
    }
}

/// The paint of a colour operator's operands (`op`: its name, lower case or not), with the named
/// colour it uses, its name read by `names`. `None` when the operands don't fit.
pub(super) fn color_op_in(op: &str, vals: &[V], names: &mut Names) -> Option<(Paint, Option<Named>)> {
    let nums: Vec<f32> = vals.iter().filter_map(V::num).map(|v| v as f32).collect();
    let unit = |v: f32| v.clamp(0.0, 1.0);
    let last = |n: usize| nums.get(nums.len().checked_sub(n)?..);
    match op.to_ascii_lowercase().as_str() {
        "g" => Some((Paint::solid(Color::gray(1.0 - unit(*nums.last()?))), None)),
        "k" => {
            let [c, m, y, k] = last(4)? else { return None };
            Some((Paint::solid(Color::cmyk(unit(*c), unit(*m), unit(*y), unit(*k))), None))
        }
        "xa" => {
            let [r, g, b] = last(3)? else { return None };
            Some((Paint::solid(Color::rgb(unit(*r), unit(*g), unit(*b))), None))
        }
        "x" => named(vals, Some(false), Some(true), names),
        "xx" => named(vals, None, Some(true), names),
        "xk" => named(vals, None, Some(false), names),
        "xs" | "xz" => registration(op, vals),
        _ => None,
    }
}

/// `n [c m y k /DeviceCMYK (name) /Separation] XC` (or `[r g b /DeviceRGB …]`) before an image: its
/// samples are one ink's tints. The ink at 100 % as a paint, with the named colour that makes its
/// spot swatch (none for Registration). `None` for a device space (`/DeviceGray XC`), the ink
/// `None`, which paints nothing, or another form. An ink given in RGB takes the CMYK color its name
/// has in a CMYK document ([`super::mesh::ink`]).
pub(super) fn separation_ink(vals: &[V], names: &mut Names) -> Option<(Paint, Option<Named>)> {
    let a = vals.iter().rev().find_map(|v| if let V::Arr(a) = v { Some(a) } else { None })?;
    let [.., name @ V::Str(_), V::Name(kind)] = a.as_slice() else { return None };
    if kind.trim_start_matches('/') != "Separation" {
        return None;
    }
    let color = super::mesh::ink(a, names)?;
    let name = names.swatch(name)?;
    if name == "None" {
        return None;
    }
    if is_registration(&name) {
        let paint = Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), tint: 1.0 };
        return Some((paint, None));
    }
    // A process plate is its CMYK colour, not a spot ink: no swatch of its name.
    if let Some(plate) = ["Cyan", "Magenta", "Yellow", "Black"].iter().position(|p| *p == name) {
        let mut cmyk = [0.0; 4];
        if let Some(v) = cmyk.get_mut(plate) {
            *v = 1.0;
        }
        return Some((Paint::solid(Color::cmyk(cmyk[0], cmyk[1], cmyk[2], cmyk[3])), None));
    }
    let paint = Paint::Solid { color, swatch: Some(name.clone()), tint: 1.0 };
    Some((paint, Some(Named { name, color, rgb: None, tint: 1.0, spot: true })))
}

pub(super) fn is_registration(name: &str) -> bool {
    matches!(name, vectorcraft_color::swatch::REGISTRATION | "Registration" | "/All" | "All" | "/[Registration]")
}

/// `c m y k (name) tint x` or `c m y k [r g b | L a b] (name) tint type Xx` (type 1: RGB, 2: Lab);
/// `rgb` forces RGB or CMYK, and `spot` tells whether the color is an ink of its own. In a CMYK
/// document ([`Names::cmyk`]) a color defined in RGB takes its CMYK values when the operands have
/// them. A spot ink at a tint takes those its name has at 100%, or stays in RGB when the file has
/// none, and shows the tint of its RGB color ([`Named::rgb`]). A global process color scales its CMYK
/// values. For a gradient stop, `spot` is absent and the swatch kind decides.
fn named(vals: &[V], rgb: Option<bool>, spot: Option<bool>, names: &mut Names) -> Option<(Paint, Option<Named>)> {
    let at = vals.iter().rposition(|v| matches!(v, V::Str(_) | V::Name(_)))?;
    let name = vals.get(at)?;
    let before: Vec<f32> = vals.get(..at)?.iter().filter_map(V::num).map(|v| v as f32).collect();
    let after: Vec<f32> = vals.get(at + 1..)?.iter().filter_map(V::num).map(|v| v as f32).collect();
    let unit = |v: f32| v.clamp(0.0, 1.0);
    let tint = 1.0 - unit(*after.first()?);
    if is_registration(&name.text()?) {
        let full = Color::cmyk(1.0, 1.0, 1.0, 1.0);
        let paint = Paint::Solid { color: full.tinted(tint), swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), tint };
        return Some((paint, None));
    }
    let n = before.len();
    let kind = after.get(1).copied();
    let in_rgb = rgb.unwrap_or(kind == Some(1.0));
    let defined = if in_rgb {
        let [r, g, b] = before.get(n.checked_sub(3)?..)? else { return None };
        Some(Color::rgb(unit(*r), unit(*g), unit(*b)))
    } else {
        None
    };
    let has_cmyk = names.cmyk && n >= 7;
    let shown_name = names.swatch(name)?;
    let spot = spot.unwrap_or_else(|| !names.is_process(&shown_name));
    let own_tints = defined.filter(|_| has_cmyk && spot);
    let color = if let Some(c) = defined.filter(|_| !has_cmyk) {
        c
    } else if let Some(c) = own_tints.filter(|_| tint < 1.0) {
        names.ink(name).unwrap_or(c)
    } else if rgb.is_none() && kind == Some(2.0) {
        // Type 2: a colour defined in Lab, its L a b values after the CMYK equivalent (#1032).
        let [l, a, b] = before.get(n.checked_sub(3)?..)? else { return None };
        Color::lab(l.clamp(0.0, 100.0), a.clamp(-128.0, 127.0), b.clamp(-128.0, 127.0))
    } else {
        // The CMYK values come first (an RGB equivalent may follow them).
        let from = if n >= 7 { n - 7 } else { n.checked_sub(4)? };
        let [c, m, y, k] = before.get(from..from + 4)? else { return None };
        Color::cmyk(unit(*c), unit(*m), unit(*y), unit(*k))
    };
    let named = Named { name: shown_name.clone(), color, rgb: own_tints, tint, spot };
    Some((Paint::Solid { color: named.tinted(), swatch: Some(shown_name), tint }, Some(named)))
}

/// `… (name) tint Xs` / `… (name) tint type Xz`: the built-in Registration swatch at the tint (its
/// own colour, whatever values the operands give).
fn registration(op: &str, vals: &[V]) -> Option<(Paint, Option<Named>)> {
    let at = vals.iter().rposition(|v| matches!(v, V::Str(_) | V::Name(_)));
    let tint = if let Some(i) = at {
        1.0 - vals.get(i + 1).and_then(V::num).unwrap_or(0.0).clamp(0.0, 1.0) as f32
    } else {
        let mut nums = vals.iter().rev().filter_map(V::num);
        let t = if op.eq_ignore_ascii_case("xz") {
            let _type = nums.next();
            nums.next().unwrap_or(0.0)
        } else {
            nums.next().unwrap_or(0.0)
        };
        1.0 - t.clamp(0.0, 1.0) as f32
    };
    let full = Color::cmyk(1.0, 1.0, 1.0, 1.0);
    Some((Paint::Solid { color: full.tinted(tint), swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), tint }, None))
}

/// The colour of a gradient stop's colour values and style.
fn stop_color(style: f64, comps: &[V], names: &mut Names) -> Option<(Color, Option<Named>)> {
    let nums: Vec<f32> = comps.iter().filter_map(V::num).map(|v| v as f32).collect();
    let unit = |v: f32| v.clamp(0.0, 1.0);
    let tail = |n: usize| nums.get(nums.len().checked_sub(n)?..);
    Some(match style as i64 {
        0 => (Color::gray(1.0 - unit(*nums.last()?)), None),
        1 => {
            let [c, m, y, k] = tail(4)? else { return None };
            (Color::cmyk(unit(*c), unit(*m), unit(*y), unit(*k)), None)
        }
        2 => {
            let [r, g, b] = tail(3)? else { return None };
            (Color::rgb(unit(*r), unit(*g), unit(*b)), None)
        }
        _ => {
            let (paint, named) = named(comps, Some(style as i64 == 4), None, names)?;
            (paint.color()?, named)
        }
    })
}

/// A gradient definition being read.
#[derive(Debug)]
pub(super) struct GradientDef {
    pub name: String,
    pub gradient: Gradient,
}

impl GradientDef {
    /// `(name) type stops Bd`, the name read by `names`.
    pub fn begin(vals: &[V], names: &mut Names) -> Option<Self> {
        let name = vals.iter().find(|v| matches!(v, V::Str(_))).and_then(|v| names.paint(v, ReadAs::GRADIENT))?;
        let nums: Vec<f64> = vals.iter().filter_map(V::num).collect();
        let kind = if nums.first().copied() == Some(1.0) { GradientKind::Radial } else { GradientKind::Linear };
        Some(Self { name, gradient: Gradient::new(kind, vec![]) })
    }

    /// A stop (`Bs`), the name of its colour read by `names`.
    pub fn stop(&mut self, vals: &[V], spots: &mut Vec<Named>, names: &mut Names) {
        if self.gradient.stops.len() >= MAX_STOPS {
            return;
        }
        let n = vals.len();
        let num = |i: usize| vals.get(i).and_then(V::num);
        let (Some(ramp), Some(mid)) = (n.checked_sub(1).and_then(num), n.checked_sub(2).and_then(num)) else { return };
        // Newer stops have an opacity and the marker 6 before the midpoint.
        let newer = n >= 5 && n.checked_sub(3).and_then(num) == Some(6.0);
        let (style_at, opacity) = if newer { (n.checked_sub(5), n.checked_sub(4).and_then(num).unwrap_or(1.0)) } else { (n.checked_sub(3), 1.0) };
        let (Some(style_at), Some(style)) = (style_at, style_at.and_then(num)) else { return };
        let Some((color, named)) = stop_color(style, vals.get(..style_at).unwrap_or_default(), names) else { return };
        let mut stop = GradientStop::new((ramp / 100.0).clamp(0.0, 1.0) as f32, color);
        stop.opacity = opacity.clamp(0.0, 1.0) as f32;
        stop.midpoint = (mid / 100.0).clamp(STOP_MIDPOINTS.0, STOP_MIDPOINTS.1) as f32;
        if let Some(n) = named {
            stop.set_color(n.tinted(), Some((n.name.clone(), n.tint)));
            stop.tints = n.rgb.map(|ink| TintSource { shown: stop.color, ink });
            spots.push(n);
        }
        self.gradient.stops.push(stop);
    }

    /// The finished gradient (`BD`): stops in order of their ramp points.
    pub fn finish(mut self) -> Option<(String, Gradient)> {
        if self.gradient.stops.is_empty() {
            return None;
        }
        // Stops are listed along the ramp from either end: listed downwards they're reversed, so
        // stops sharing a ramp point keep their order (and each its midpoint, to the next stop).
        // When every stop shares one ramp point, a linear gradient's are taken as listed from the
        // last, as newer files list a linear gradient's stops.
        let linear = self.gradient.kind == GradientKind::Linear;
        if self
            .gradient
            .stops
            .first()
            .zip(self.gradient.stops.last())
            .is_some_and(|(first, last)| first.offset > last.offset || (linear && self.gradient.stops.len() > 1 && first.offset == last.offset))
        {
            self.gradient.stops.reverse();
        }
        self.gradient.stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
        // The format mixes along a smooth curve through a midpoint.
        if self.gradient.moves_midpoints() {
            self.gradient.midpoints = MidpointCurve::Smooth;
        }
        Some((self.name, self.gradient))
    }
}

/// The names of the named colors in the tokens [`Self::token`] is given: those the color operators
/// (`x`, `Xx`, `Xk` and their stroke forms) and gradient stops (`Bs` between `Bd` and `BD`) use,
/// also in the color and tile strings of patterns in the version 7 form (`(…) @`, `(…) &`). It
/// also keeps the names of the gradients `BD` finishes ([`GradientDef::finish`]). One made with
/// [`Self::inks`] keeps no names but the colors of the named colors, with those of CMYK image
/// separations (`XC`) and the global process colors of meshes (`X#`).
#[derive(Default)]
pub(super) struct ColorNames {
    pub names: HashSet<String>,
    pub gradients: Vec<String>,
    /// Where the tokens given next are.
    pub place: ColorPlace,
    /// The named colors' colors ([`Self::define_ink`]): in a section of brush art, that section's.
    inks: Inks,
    brush: Option<BrushArtInks>,
    /// The colors of each section of brush art, by the art's name, with the section's number.
    brush_art: HashMap<String, (usize, Inks)>,
    brush_sections: usize,
    /// The brushes read so far.
    brushes: Vec<super::brush::BrushDraft>,
    /// The colors are collected, not the names.
    collect_inks: bool,
    /// The head of a pattern or a symbol comes next.
    pattern_head: bool,
    symbol_head: bool,
    vals: Vec<V>,
    /// The operands of a flat array, for an image's separation ink.
    array: Option<Vec<V>>,
    /// The last closed array, until the next operator.
    closed_array: Option<V>,
    def: Option<GradientDef>,
    spots: Vec<Named>,
    /// Reads the names found (the reader reads them again, and keeps the notes on them).
    decoder: Names,
}

/// Where the tokens given to [`ColorNames`] are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ColorPlace {
    /// The art and the definitions of gradients, patterns and symbols.
    #[default]
    Art,
    /// A brush's art.
    BrushArt,
    /// The art styles: the names of the named colors are kept, not their colors.
    Styles,
}

/// The order in which art colors make swatches.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum InkRank {
    ArtColor,
    BrushColor,
    MeshColor,
    ArtStop,
    BrushStop,
    StyleColor,
}

/// A named color that the art defines.
#[derive(Clone, Copy)]
struct ArtInk {
    rank: InkRank,
    spot: bool,
    /// The first color that gives the full ink, with its RGB tint source if present.
    full: Option<(InkRank, Color, Option<Color>)>,
    /// The RGB color of the first tint below 100% that is mixed from one: the tint source of a spot ink
    /// whose full color comes without one.
    tints: Option<(InkRank, Color)>,
}

/// Each named color, by name.
type Inks = HashMap<String, ArtInk>;

/// The section of brush art being read: its name, once read, and the colors found outside brush art.
struct BrushArtInks {
    name: Option<String>,
    page: Inks,
}

/// Keep the first kind, full color and RGB tint of `name` in swatch order.
fn keep_ink(inks: &mut Inks, name: &str, ink: ArtInk) {
    match inks.get_mut(name) {
        Some(kept) => {
            if ink.rank < kept.rank {
                (kept.rank, kept.spot) = (ink.rank, ink.spot);
            }
            if let Some(full) = ink.full
                && kept.full.is_none_or(|old| full.0 < old.0)
            {
                kept.full = Some(full);
            }
            if let Some(tints) = ink.tints
                && kept.tints.is_none_or(|old| tints.0 < old.0)
            {
                kept.tints = Some(tints);
            }
        }
        None => {
            inks.insert(name.to_string(), ink);
        }
    }
}

impl ColorNames {
    /// The names found to be read in `encoding`.
    pub fn new(encoding: NameEncoding) -> Self {
        Self { decoder: Names::new(encoding), ..Self::default() }
    }

    /// Collects the colors of a CMYK document's named colors, not their names.
    pub fn inks(encoding: NameEncoding) -> Self {
        Self { collect_inks: true, ..Self::new(encoding) }
    }

    /// A pattern starts: its head ([`pattern_head`]), then its art.
    pub fn begin_pattern(&mut self) {
        self.pattern_head = true;
    }

    /// A symbol's head is just its name, without tile bounds.
    pub fn begin_symbol(&mut self) {
        self.symbol_head = true;
    }

    /// Clear operands and unfinished gradients at a definition's boundary.
    pub fn end_definition(&mut self) {
        self.pattern_head = false;
        self.symbol_head = false;
        self.vals.clear();
        self.array = None;
        self.closed_array = None;
        self.def = None;
    }

    /// Keep the brush of an object the reader can parse.
    pub fn plugin_object(&mut self, section: &[u8]) {
        use super::brush;
        if !self.decoder.cmyk || self.brushes.len() >= brush::MAX_BRUSHES {
            return;
        }
        let Some((kind, Some(name), params)) = brush::plugin_strings(section, &self.decoder) else { return };
        let Some(tool) = brush::tool(&kind) else { return };
        let Ok(draft) = brush::parse_tool_object(tool, &self.decoder.quiet(&name), &params) else { return };
        self.brushes.push(draft);
    }

    /// The document is CMYK or not (`%AI9_ColorModel`).
    pub fn set_cmyk(&mut self, cmyk: bool) {
        self.decoder.cmyk = cmyk;
    }

    /// The names to read the data with. In a CMYK document they have the colors its named colors
    /// take: a name's swatch in `palette`, else the color found here.
    pub fn into_names(mut self, palette: &super::palette::Palette) -> Names {
        self.end_brush_art();
        // As [`super::brush::kept_brushes`] takes them, the Pattern brushes after the others: not one whose
        // tiles aren't all known, that names art the file doesn't hold or named as one before it.
        let (pattern, others): (Vec<_>, Vec<_>) = self.brushes.iter().partition(|b| matches!(b.kind, super::brush::DraftKind::Pattern { .. }));
        let (mut kept, mut used) = (HashSet::new(), HashSet::new());
        for b in others.into_iter().chain(pattern) {
            if let Some(art) = b.kind.copies().filter(|art| art.iter().all(|name| self.brush_art.contains_key(*name)))
                && kept.insert(b.name.as_str())
            {
                used.extend(art);
            }
        }
        let mut sections: Vec<_> = self.brush_art.into_iter().filter(|(name, _)| used.contains(name.as_str())).map(|(_, art)| art).collect();
        sections.sort_by_key(|(place, _)| *place);
        for (name, ink) in sections.into_iter().flat_map(|(_, inks)| inks) {
            keep_ink(&mut self.inks, &name, ink);
        }
        let mut names = Names::new(self.decoder.encoding);
        names.cmyk = self.decoder.cmyk;
        let mut kinds = HashMap::new();
        for (name, _, spot) in palette.colors() {
            kinds.entry(name).or_insert(spot);
        }
        for (name, ink) in &self.inks {
            if let Entry::Vacant(kind) = kinds.entry(name.clone()) {
                kind.insert(ink.spot);
                if ink.rank == InkRank::MeshColor {
                    names.process_of_mesh.insert(name.clone());
                }
            }
        }
        names.process = Arc::new(kinds.into_iter().filter_map(|(name, spot)| (!spot).then_some(name)).collect());
        names.add_inks(palette.colors().map(|(name, color, _)| (name, color)));
        names.add_inks(self.inks.iter().filter_map(|(name, ink)| Some((name.clone(), ink.full?.1))));
        if names.cmyk {
            // The palette's go before the art's, and each only with the CMYK color that the name has. An ink
            // that the art holds in tints alone can have its full color in the palette.
            let art = self.inks.into_iter().filter_map(|(name, ink)| {
                let of_tints = ink.tints.filter(|_| ink.spot).map(|(_, rgb)| rgb);
                let (color, rgb) = ink.full.map_or_else(|| (names.inks.get(&name).copied(), None), |(_, color, rgb)| (Some(color), rgb));
                Some((name, color?, rgb.or(of_tints)?))
            });
            let art: Vec<_> = art.collect();
            names.add_sources(palette.sources.iter().cloned().chain(art));
        }
        names
    }

    /// A section of brush art starts: its name, the first string in it, then the art.
    pub fn begin_brush_art(&mut self) {
        if self.brush_sections < super::brush::MAX_BRUSH_ART {
            self.brush_sections += 1;
            if self.decoder.cmyk {
                self.brush = Some(BrushArtInks { name: None, page: std::mem::take(&mut self.inks) });
            }
        }
    }

    /// The section of brush art ends. Its colors take the place of those of an earlier section of the
    /// same name, whose art it replaces.
    pub fn end_brush_art(&mut self) {
        let Some(BrushArtInks { name, page }) = self.brush.take() else { return };
        let inks = std::mem::replace(&mut self.inks, page);
        if let Some(name) = name {
            self.brush_art.insert(name, (self.brush_sections, inks));
        }
    }

    pub fn token(&mut self, tok: Tok<'_>) {
        if std::mem::take(&mut self.symbol_head) && matches!(tok, Tok::Str(_)) {
            return;
        }
        if let (Tok::Str(s) | Tok::Hex(s), Some(brush)) = (&tok, self.brush.as_mut())
            && brush.name.is_none()
        {
            brush.name = Some(self.decoder.quiet(s));
            return;
        }
        self.take(tok, true);
    }

    /// Are the named colors read now kept: not those of brush art outside a section of it?
    fn keeps_inks(&self) -> bool {
        self.collect_inks && !(self.place == ColorPlace::BrushArt && self.brush.is_none())
    }

    /// Keep the kind of the global process color that a mesh's corners are in, `space` its color space
    /// (`[c m y k /DeviceCMYK (name) /Process]`), for the gradient stops that name it. The mesh is read
    /// for its colors later.
    fn mesh_space(&mut self, space: Option<&V>) {
        let Some(V::Arr(a)) = space else { return };
        let [.., name @ V::Str(_), V::Name(kind)] = a.as_slice() else { return };
        if self.keeps_inks()
            && kind.trim_start_matches('/') == "Process"
            && let Some(name) = self.decoder.swatch(name)
        {
            keep_ink(&mut self.inks, &name, ArtInk { rank: InkRank::MeshColor, spot: false, full: None, tints: None });
        }
    }

    /// Keep the kind and full color of `n` in swatch order. An RGB-defined spot's tint
    /// doesn't give the ink's full CMYK color, but the RGB color its tints are mixed from.
    fn define_ink(&mut self, n: &Named, stop: bool) {
        if !self.keeps_inks() {
            return;
        }
        let rank = match (self.place, stop) {
            (ColorPlace::Art, false) => InkRank::ArtColor,
            (ColorPlace::BrushArt, false) => InkRank::BrushColor,
            (ColorPlace::Art, true) => InkRank::ArtStop,
            (ColorPlace::BrushArt, true) => InkRank::BrushStop,
            (ColorPlace::Styles, _) => InkRank::StyleColor,
        };
        let colors = self.decoder.cmyk && self.place != ColorPlace::Styles;
        let tints = n.rgb.filter(|_| colors && n.tint < 1.0).map(|rgb| (rank, rgb));
        let full = (colors && tints.is_none()).then_some((rank, n.color, n.rgb));
        keep_ink(&mut self.inks, &n.name, ArtInk { rank, spot: n.spot, full, tints });
    }

    /// [`Self::token`], with the names in the strings of a version 7 pattern's layer when `outer`.
    fn take(&mut self, tok: Tok<'_>, outer: bool) {
        let w = match tok {
            Tok::Num(n) => {
                if let Some(a) = self.array.as_mut().filter(|a| a.len() < MAX_STOPS) {
                    a.push(V::Num(n));
                }
                if self.vals.len() < MAX_STOPS {
                    self.vals.push(V::Num(n));
                }
                return;
            }
            Tok::Str(s) | Tok::Hex(s) => {
                if let Some(a) = self.array.as_mut().filter(|a| a.len() < MAX_STOPS) {
                    a.push(V::Str(s.clone()));
                }
                if self.vals.len() < MAX_STOPS {
                    self.vals.push(V::Str(s));
                }
                return;
            }
            Tok::Name(n) => {
                if let Some(a) = self.array.as_mut().filter(|a| a.len() < MAX_STOPS) {
                    a.push(V::Name(super::obj::text(n)));
                }
                return;
            }
            Tok::Word(w) => w,
            _ => return,
        };
        let mut vals = std::mem::take(&mut self.vals);
        if std::mem::take(&mut self.pattern_head)
            && let Some((at, _)) = pattern_head(&vals)
        {
            vals.drain(..at + 5);
        }
        let array = self.closed_array.take();
        match w {
            b"[" if self.collect_inks && self.decoder.cmyk => self.array = Some(Vec::new()),
            b"]" => self.closed_array = self.array.take().map(V::Arr),
            b"XC" => {
                if let Some(a) = array
                    && let Some((_, Some(n))) = separation_ink(&[a], &mut self.decoder)
                    && matches!(n.color, Color::Cmyk { .. })
                {
                    self.define_ink(&n, false);
                }
            }
            b"X#" => self.mesh_space(array.as_ref()),
            b"Bd" => self.def = GradientDef::begin(&vals, &mut self.decoder),
            b"BD" => {
                if let Some((name, _)) = self.def.take().and_then(GradientDef::finish)
                    && !self.collect_inks
                {
                    self.gradients.push(name);
                }
            }
            b"Bs" => {
                if let Some(d) = self.def.as_mut() {
                    d.stop(&vals, &mut self.spots, &mut self.decoder);
                }
            }
            b"x" | b"X" | b"Xx" | b"XX" | b"Xk" | b"XK" => {
                if let Some((_, Some(n))) = std::str::from_utf8(w).ok().and_then(|op| color_op_in(op, &vals, &mut self.decoder)) {
                    self.spots.push(n);
                }
            }
            b"@" | b"&" if outer => {
                for v in &vals {
                    if let V::Str(s) = v {
                        let mut inner = ColorNames {
                            decoder: self.decoder.part(),
                            place: self.place,
                            collect_inks: self.collect_inks,
                            inks: std::mem::take(&mut self.inks),
                            ..Self::default()
                        };
                        let mut lex = Lexer::new(s);
                        while let Some(t) = lex.next_token() {
                            inner.take(t.tok, false);
                        }
                        self.names.extend(inner.names);
                        self.inks = inner.inks;
                    }
                }
            }
            _ => {}
        }
        if w != b"[" {
            self.array = None;
        }
        for n in std::mem::take(&mut self.spots) {
            self.define_ink(&n, w == b"Bs");
            if !self.collect_inks {
                self.names.insert(n.name);
            }
        }
    }
}

/// A kind of global object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Global {
    Gradient,
    Pattern,
}

/// The names the gradients and patterns get in the document, by their kind and names in the file.
/// The name shown for a name in the file is the part before its first newline (AI7 spec §4):
/// `(Sky\n1)` is shown as "Sky". Gradients and patterns share their swatches' names. A name with a
/// newline is shown as the part before it unless that name is reserved (a custom color's, or a
/// gradient's or pattern's name without a newline) or an object defined earlier (of either kind)
/// got it; then it is the first free "Sky 2", "Sky 3"… A name shown as nothing (`(\n3)`) is shown
/// as "Gradient" or "Pattern", numbered the same way. A name shortened when it was read
/// ([`Names::paint`]) is numbered the same way too, so it takes no other object's name. Another name
/// without a newline is kept. An object defined again under the same name in the file keeps the name
/// it got.
#[derive(Debug, Default)]
pub(super) struct ShownNames {
    gradients: HashMap<String, String>,
    patterns: HashMap<String, String>,
    taken: HashSet<String>,
    /// The names given for names that were shortened, by the kind of object that got them.
    shortened: HashSet<(Global, String)>,
    /// Names of unread patterns, up to the pattern limit.
    unread: HashSet<String>,
    /// An unread pattern's name was left out of `unread` at the limit.
    unread_left_out: bool,
    /// Shortened references resolved to patterns from the page, by file and display name.
    others: Vec<(String, String)>,
    /// The number to try first for each shown name already taken, by the part of it before a number
    /// ([`numbered_stem`]).
    next: HashMap<String, usize>,
}

impl ShownNames {
    fn by_file(&self, kind: Global) -> &HashMap<String, String> {
        match kind {
            Global::Gradient => &self.gradients,
            Global::Pattern => &self.patterns,
        }
    }

    /// The name the object of `kind` defined as `name` in the file got ([`Self::define`]), or
    /// `name` for one not defined.
    pub fn get<'n>(&'n self, kind: Global, name: &'n str) -> &'n str {
        self.defined(kind, name).unwrap_or(name)
    }

    /// The name the object of `kind` defined as `name` in the file got, `None` for one not defined.
    pub fn defined(&self, kind: Global, name: &str) -> Option<&str> {
        self.by_file(kind).get(name).map(String::as_str)
    }

    /// The document names assigned to patterns defined in the file.
    pub fn pattern_names(&self) -> impl Iterator<Item = &str> {
        self.patterns.values().map(String::as_str)
    }

    /// Record an unread pattern while there is room.
    pub fn pattern_unread(&mut self, name: String) {
        if self.unread.len() < MAX_PATTERNS {
            self.unread.insert(name);
        } else if !self.unread.contains(&name) {
            self.unread_left_out = true;
        }
    }

    /// Block page fallback for unread patterns, or for any name once one didn't fit in the set.
    pub fn pattern_is_unread(&self, name: &str) -> bool {
        self.unread_left_out || self.unread.contains(name)
    }

    /// Record a pattern reference resolved to `shown` in the page's patterns.
    pub fn show(&mut self, name: String, shown: String) {
        if paint_shown(&name).1 {
            self.shortened.insert((Global::Pattern, shown.clone()));
        }
        self.others.push((name, shown));
    }

    /// Return the original keys for display names that `used` accepts for their kind and that differ
    /// from their keys, with their kinds. Encoding notes are recorded under the original keys.
    pub fn read_as(&self, used: impl Fn(Global, &str) -> bool) -> Vec<(ReadAs, &str)> {
        let others = self.others.iter().map(|(name, shown)| (name, shown));
        let gradients = self.gradients.iter().map(|names| (Global::Gradient, names));
        let shown = gradients.chain(self.patterns.iter().chain(others).map(|names| (Global::Pattern, names)));
        let differ = shown.filter(|(kind, (name, shown))| name != shown && used(*kind, shown));
        differ.map(|(kind, (name, _))| (ReadAs::of(kind), name.as_str())).collect()
    }

    /// Does `used` accept, for its kind, a name given for one that was shortened?
    pub fn shortened(&self, used: impl Fn(Global, &str) -> bool) -> bool {
        self.shortened.iter().any(|(kind, shown)| used(*kind, shown))
    }

    /// Keep `name` from the objects defined after.
    pub fn reserve(&mut self, name: &str) {
        self.taken.insert(name.to_string());
    }

    /// The name the object of `kind` defined as `name` in the file gets.
    pub fn define(&mut self, kind: Global, name: &str) -> String {
        if let Some(shown) = self.by_file(kind).get(name) {
            return shown.clone();
        }
        let (base, shortened) = paint_shown(name);
        let shown = if paint_shown_whole(name) {
            name.to_string()
        } else {
            let base = match (base.is_empty(), kind) {
                (false, _) => base,
                (true, Global::Gradient) => "Gradient",
                (true, Global::Pattern) => "Pattern",
            };
            if self.taken.contains(base) {
                // The first free number from the one after the last number this base got. Of
                // the numbers `from..=tries`, at least one is free.
                let stem = numbered_stem(base);
                let from = self.next.get(stem).copied().unwrap_or(2);
                let tries = from.saturating_add(self.taken.len());
                let i = (from..tries).find(|i| !self.taken.contains(&numbered_name(base, *i))).unwrap_or(tries);
                self.next.insert(stem.to_string(), i.saturating_add(1));
                numbered_name(base, i)
            } else {
                base.to_string()
            }
        };
        if shortened {
            self.shortened.insert((kind, shown.clone()));
        }
        self.taken.insert(shown.clone());
        let by_file = match kind {
            Global::Gradient => &mut self.gradients,
            Global::Pattern => &mut self.patterns,
        };
        by_file.insert(name.to_string(), shown.clone());
        shown
    }
}

/// A gradient instance on an object, between `Bb` and `BB`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Instance {
    pub stroke: bool,
    pub name: Option<String>,
    origin: Point,
    angle: f64,
    length: f64,
    /// `Bg`'s own matrix.
    bg: Affine,
    /// `Xm`: "the overall matrix applied to the gradient" (AI7 spec §3.5.4), when there is one.
    xm: Option<Affine>,
    /// The first and the last gradient matrix (`Bm`), when there are any. After `Xm` they are
    /// imaging bands (AI7 spec §3.5.6), not the gradient's matrix.
    bm: Option<(Affine, Affine)>,
    /// The focal point's offset from the origin (`Bh`).
    hilight: Vec2,
}

pub(super) fn affine(n: &[f64]) -> Option<Affine> {
    let [a, b, c, d, e, f] = n else { return None };
    let m = Affine::new([*a, *b, *c, *d, *e, *f]);
    (m.as_coeffs().iter().all(|v| v.is_finite())).then_some(m)
}

impl Instance {
    pub fn begin(vals: &[V]) -> Self {
        let stroke = vals.iter().filter_map(V::num).next_back() == Some(1.0);
        Self { stroke, length: 1.0, ..Self::default() }
    }

    /// `flag (name) x y angle length a b c d tx ty Bg`, the name read by `names`.
    pub fn bg(&mut self, vals: &[V], names: &mut Names) {
        let Some(at) = vals.iter().rposition(|v| matches!(v, V::Str(_))) else { return };
        self.name = vals.get(at).and_then(|v| names.paint(v, ReadAs::GRADIENT));
        let n: Vec<f64> = vals.get(at + 1..).unwrap_or_default().iter().filter_map(V::num).collect();
        if let [x, y, angle, length, m @ ..] = n.as_slice() {
            self.origin = Point::new(*x, *y);
            self.angle = *angle;
            self.length = *length;
            self.bg = affine(m).unwrap_or(Affine::IDENTITY);
        }
    }

    /// The matrix of `a b c d tx ty Bm` or `Xm`, when it can be inverted.
    fn matrix(vals: &[V]) -> Option<Affine> {
        let n: Vec<f64> = vals.iter().filter_map(V::num).collect();
        n.get(n.len().saturating_sub(6)..).and_then(affine).filter(|m| m.determinant().abs() > 1e-12)
    }

    /// `a b c d tx ty Bm`: one for each pair of stops next to each other.
    pub fn bm(&mut self, vals: &[V]) {
        if let Some(m) = Self::matrix(vals) {
            self.bm = Some((self.bm.map_or(m, |(first, _)| first), m));
        }
    }

    /// `a b c d tx ty Xm`: "the overall matrix applied to the gradient" (AI7 spec §3.5.4).
    pub fn xm(&mut self, vals: &[V]) {
        self.xm = Self::matrix(vals);
    }

    /// `x y angle length Bh`. The point is `--` (undefined) when the gradient has no highlight.
    pub fn bh(&mut self, vals: &[V]) {
        let n: Vec<f64> = vals.iter().filter_map(V::num).collect();
        if let [x, y, ..] = n.as_slice()
            && x.is_finite()
            && y.is_finite()
        {
            self.hilight = Vec2::new(*x, *y);
        }
    }

    /// Does it carry a matrix of its own (`Xm` or `Bm`) rather than only `Bg`'s numbers?
    pub fn has_matrix(&self) -> bool {
        self.xm.is_some() || self.bm.is_some()
    }

    /// The paint, through `to_doc` (art space → the document), when the gradient is defined, linked
    /// to the gradient's swatch by the name `shown` gave it.
    pub fn paint(&self, defs: &HashMap<String, Gradient>, shown: &ShownNames, to_doc: Affine) -> Option<Paint> {
        let name = self.name.as_ref()?;
        let gradient = defs.get(name)?.clone();
        let radial = gradient.kind == GradientKind::Radial;
        // `Xm` maps the unit circle (or vector) to the art, `Bg`'s origin, angle and length already
        // in it, and so does a radial's `Bm`: files whose PDF part draws the radial draw it through
        // that `Bm` alone, whatever `Bg` holds. The highlight is an offset from the centre in art space.
        let unit = self.xm.or(self.bm.filter(|_| radial).map(|(first, _)| first));
        // A skewed matrix leaves `along` and `across` oblique: a linear ramp runs along the normal to
        // its isolines (`across`), and a radial's ellipse is set by the matrix's principal axes.
        let through = |m: Affine, origin: Point, dir: Vec2| {
            let start = m * origin;
            let along = m * (origin + dir) - start;
            let across = m * (origin + Vec2::new(-dir.y, dir.x)) - start;
            if radial {
                let (major, minor) = principal_axes(along, across);
                (start, start + major, minor.hypot() / major.hypot())
            } else {
                let normal = Vec2::new(-across.y, across.x).normalize();
                (start, start + normal * along.dot(normal), 1.0)
            }
        };
        let (start, end, aspect, focal) = match (unit, self.bm) {
            (Some(unit), _) => {
                let (start, end, aspect) = through(to_doc * unit, Point::ORIGIN, Vec2::new(1.0, 0.0));
                (start, end, aspect, to_doc * (unit * Point::ORIGIN + self.hilight))
            }
            // A linear gradient's `Bm`s alone: they run from its first stop to its last.
            (None, Some((first, last))) => {
                let (a, b) = (to_doc * first * Point::ORIGIN, to_doc * last * Point::new(1.0, 0.0));
                let from = gradient.stops.first().map_or(0.0, |s| f64::from(s.offset));
                let to = gradient.stops.last().map_or(1.0, |s| f64::from(s.offset));
                let whole = (b - a) / (to - from).max(1e-6);
                let start = a - whole * from;
                (start, start + whole, 1.0, start)
            }
            // `Bg`'s own numbers, in art space through its matrix.
            (None, None) => {
                let m = to_doc * self.bg;
                let a = self.angle.to_radians();
                let (start, end, aspect) = through(m, self.origin, Vec2::new(a.cos(), a.sin()) * self.length);
                (start, end, aspect, m * (self.origin + self.hilight))
            }
        };
        if !(start.is_finite() && end.is_finite()) || start.distance(end) < 1e-9 {
            return None;
        }
        // A narrow ellipse keeps its shape. One flattened to a line, which nothing could be drawn on, is
        // given a hundredth of its length across: rounding can leave it up to about 1e-8 of its length.
        let aspect = if aspect > 1e-6 { aspect } else { 0.01 };
        let focal = (self.hilight.hypot() > 1e-9).then_some(focal).filter(|p| p.is_finite());
        let geom = GradientGeom { start, end, aspect, focal: if radial { focal } else { None } };
        let angle = -(end - start).atan2().to_degrees();
        let swatch = Some(shown.get(Global::Gradient, name).to_string());
        Some(Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), angle, swatch, ..GradientPaint::new(gradient) })))
    }
}

/// The semi-axes of the ellipse the unit circle maps to under the linear map with columns `u` and `v`,
/// the major one first.
pub(crate) fn principal_axes(u: Vec2, v: Vec2) -> (Vec2, Vec2) {
    let (xx, yy, xy) = (u.x * u.x + v.x * v.x, u.y * u.y + v.y * v.y, u.x * u.y + v.x * v.y);
    let angle = 0.5 * (2.0 * xy).atan2(xx - yy);
    let spread = (0.25 * (xx - yy).powi(2) + xy * xy).sqrt();
    let (major, minor) = ((0.5 * (xx + yy) + spread).sqrt(), (0.5 * (xx + yy) - spread).max(0.0).sqrt());
    let axis = Vec2::new(angle.cos(), angle.sin());
    (axis * major, Vec2::new(-axis.y, axis.x) * minor)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nums(v: &[f64]) -> Vec<V> {
        v.iter().map(|n| V::Num(*n)).collect()
    }

    fn color_op(op: &str, vals: &[V]) -> Option<(Paint, Option<Named>)> {
        color_op_in(op, vals, &mut Names::default())
    }

    /// A named colour, a gradient and its stop's colour, and the gradient an object names, read in
    /// the encoding picked, so that names written alike match.
    #[test]
    fn colour_and_gradient_names_read_in_the_encoding() {
        let mut names = Names::new(super::super::obj::NameEncoding::Korean);
        let mut v = nums(&[0.0, 0.5, 1.0, 0.0]);
        v.extend([V::Str(b"\xbb\xa1\xb0\xad".to_vec()), V::Num(0.0)]);
        let (_, named) = color_op_in("x", &v, &mut names).unwrap();
        assert_eq!(named.unwrap().name, "빨강");
        let mut d = GradientDef::begin(&[V::Str(b"\xb1\xd7\xb6\xf3".to_vec()), V::Num(0.0)], &mut names).unwrap();
        let mut stop = nums(&[0.0, 0.5, 1.0, 0.0]);
        stop.extend([V::Str(b"\xbb\xa1\xb0\xad".to_vec()), V::Num(0.0), V::Num(3.0), V::Num(50.0), V::Num(0.0)]);
        let mut spots = vec![];
        d.stop(&stop, &mut spots, &mut names);
        assert_eq!(spots.first().map(|s| s.name.as_str()), Some("빨강"));
        let (name, g) = d.finish().unwrap();
        assert_eq!(name, "그라");
        let mut i = Instance::begin(&[]);
        let mut bg = vec![V::Num(1.0), V::Str(b"\xb1\xd7\xb6\xf3".to_vec())];
        bg.extend(nums(&[0.0, 0.0, 0.0, 10.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
        i.bg(&bg, &mut names);
        assert!(i.paint(&HashMap::from([(name, g)]), &ShownNames::default(), Affine::IDENTITY).is_some());
        assert_eq!(names.notes().len(), 2);
    }

    #[test]
    fn registration_paints_with_the_registration_swatch_at_its_tint() {
        let mut v = nums(&[0.75, 0.68, 0.67, 0.9, 0.0, 0.0, 0.0]);
        v.extend([V::Str(b"[Registration]".to_vec()), V::Num(0.1), V::Num(1.0)]);
        let (p, named) = color_op("XZ", &v).unwrap();
        assert!(named.is_none());
        let Paint::Solid { swatch, tint, color } = p else { panic!() };
        assert_eq!((swatch.as_deref(), color), (Some("[Registration]"), Color::cmyk(1.0, 1.0, 1.0, 1.0).tinted(0.9)));
        assert!((tint - 0.9).abs() < 1e-6);
        let mut v = nums(&[1.0, 1.0, 1.0, 1.0]);
        v.extend([V::Str(b"[Registration]".to_vec()), V::Num(0.0)]);
        assert!(matches!(color_op("Xs", &v), Some((Paint::Solid { tint, .. }, None)) if tint == 1.0));
        let mut v = nums(&[1.0, 1.0, 1.0, 1.0]);
        v.extend([V::Str(b"[Registration]".to_vec()), V::Num(1.0)]);
        assert!(
            matches!(color_op("Xs", &v), Some((Paint::Solid { tint, color, .. }, None)) if tint == 0.0 && color == Color::cmyk(1.0, 1.0, 1.0, 1.0).tinted(0.0))
        );
        let mut v = nums(&[1.0, 1.0, 1.0, 1.0]);
        v.extend([V::Name("All".into()), V::Num(1.0)]);
        assert!(matches!(color_op("Xs", &v), Some((Paint::Solid { tint, .. }, None)) if tint == 0.0));
        let mut v = nums(&[1.0, 1.0, 1.0, 1.0]);
        v.extend([V::Str(b"[Registration]".to_vec()), V::Num(0.2), V::Num(0.0)]);
        let (p, named) = color_op("Xx", &v).unwrap();
        assert!(named.is_none());
        assert!(matches!(p, Paint::Solid { swatch: Some(s), tint, .. } if s == "[Registration]" && (tint - 0.8).abs() < 1e-6));
        let mut v = nums(&[1.0, 1.0, 1.0, 1.0]);
        v.extend([V::Name("All".into()), V::Num(0.5), V::Num(0.0)]);
        let (p, named) = color_op("Xx", &v).unwrap();
        assert!(named.is_none());
        assert!(matches!(p, Paint::Solid { swatch: Some(s), tint, .. } if s == "[Registration]" && (tint - 0.5).abs() < 1e-6));
        // Name-free Xs and Xz operands
        let v = nums(&[1.0, 1.0, 1.0, 1.0, 0.3]);
        assert!(matches!(color_op("Xs", &v), Some((Paint::Solid { tint, .. }, None)) if (tint - 0.7).abs() < 1e-6));
        let v = nums(&[1.0, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.2, 1.0]);
        assert!(matches!(color_op("Xz", &v), Some((Paint::Solid { tint, .. }, None)) if (tint - 0.8).abs() < 1e-6));
    }

    #[test]
    fn colours() {
        let (p, _) = color_op("g", &nums(&[0.7])).unwrap();
        assert!(matches!(p.color(), Some(Color::Gray { k }) if (k - 0.3).abs() < 1e-6));
        let (p, _) = color_op("XA", &nums(&[0.0, 0.99, 1.0, 0.0, 1.0, 0.0, 0.0])).unwrap();
        assert_eq!(p.color(), Some(Color::rgb(1.0, 0.0, 0.0)));
        let mut v = nums(&[0.0, 0.5, 1.0, 0.0]);
        v.push(V::Str(b"MySpot".to_vec()));
        v.push(V::Num(0.4));
        let (p, named) = color_op("x", &v).unwrap();
        let named = named.unwrap();
        assert_eq!(named.name, "MySpot");
        assert!((named.tint - 0.6).abs() < 1e-6);
        assert!(matches!(p, Paint::Solid { swatch: Some(_), .. }));
        let mut v_name = nums(&[0.0, 0.5, 1.0, 0.0]);
        v_name.push(V::Name("MySpot".into()));
        v_name.push(V::Num(0.4));
        let (p, named) = color_op("x", &v_name).unwrap();
        let named = named.unwrap();
        assert_eq!(named.name, "MySpot");
        assert!((named.tint - 0.6).abs() < 1e-6);
        assert!(matches!(p, Paint::Solid { swatch: Some(_), .. }));
        assert!(color_op("k", &nums(&[1.0])).is_none());
        // A global process colour: CMYK (type 0) or RGB (type 1), not an ink.
        let mut v = nums(&[0.0, 0.0, 0.0, 1.0]);
        v.extend([V::Str(b"K100".to_vec()), V::Num(0.4), V::Num(0.0)]);
        let (p, named) = color_op("XK", &v).unwrap();
        let named = named.unwrap();
        assert_eq!((named.name.as_str(), named.color, named.spot), ("K100", Color::cmyk(0.0, 0.0, 0.0, 1.0), false));
        assert!((named.tint - 0.6).abs() < 1e-6);
        assert!(
            matches!(p, Paint::Solid { swatch: Some(s), tint, color: Color::Cmyk { k, .. } } if s == "K100" && (tint - 0.6).abs() < 1e-6 && (k - 0.6).abs() < 1e-6)
        );
        let mut v = nums(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.5, 0.0]);
        v.extend([V::Str(b"Orange".to_vec()), V::Num(0.0), V::Num(1.0)]);
        let (p, _) = color_op("Xk", &v).unwrap();
        assert_eq!(p.color(), Some(Color::rgb(1.0, 0.5, 0.0)));
        // A spot colour defined in Lab (type 2): its L a b values, not its CMYK equivalent (#1032).
        let mut v = nums(&[0.52, 0.98, 0.28, 0.1, 32.9412, 45.0, -18.0]);
        v.extend([V::Str(b"Plum Ink".to_vec()), V::Num(0.0), V::Num(2.0)]);
        let (p, named) = color_op("Xx", &v).unwrap();
        let named = named.unwrap();
        assert_eq!((named.color, named.spot, named.tint), (Color::lab(32.9412, 45.0, -18.0), true, 1.0));
        assert_eq!(p.color(), Some(Color::lab(32.9412, 45.0, -18.0)));
        v[8] = V::Num(0.25);
        let (_, named) = color_op("XX", &v).unwrap();
        assert_eq!(named.map(|n| (n.color, n.tint)), Some((Color::lab(32.9412, 45.0, -18.0), 0.75)));
    }

    #[test]
    fn gradient_definition_and_instance() {
        let names = &mut Names::default();
        let mut d = GradientDef::begin(&[V::Str(b"G".to_vec()), V::Num(1.0), V::Num(2.0)], names).unwrap();
        let mut spots = vec![];
        d.stop(&nums(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 2.0, 0.5, 6.0, 30.0, 100.0]), &mut spots, names);
        d.stop(&nums(&[0.81, 0.0, 1.0, 6.0, 50.0, 0.0]), &mut spots, names);
        let (name, g) = d.finish().unwrap();
        assert_eq!(name, "G");
        assert_eq!(g.kind, GradientKind::Radial);
        assert_eq!(g.stops.len(), 2);
        assert_eq!(g.stops[1].opacity, 0.5);
        assert!(matches!(g.stops[0].color, Color::Gray { k } if (k - 0.19).abs() < 1e-6));
        let defs = HashMap::from([(name, g)]);
        let mut i = Instance::begin(&[]);
        let mut bg = vec![V::Num(1.0), V::Str(b"G".to_vec())];
        bg.extend(nums(&[100.0, 100.0, 0.0, 50.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0]));
        i.bg(&bg, names);
        i.bm(&nums(&[50.0, 0.0, 0.0, -50.0, 100.0, 100.0]));
        let shown = ShownNames::default();
        let Some(Paint::Gradient(gp)) = i.paint(&defs, &shown, Affine::IDENTITY) else { panic!() };
        assert_eq!(gp.swatch.as_deref(), Some("G"));
        let geom = gp.geom.unwrap();
        assert_eq!(geom.start, Point::new(100.0, 100.0));
        assert_eq!(geom.end, Point::new(150.0, 100.0));
        assert!((geom.aspect - 1.0).abs() < 1e-9);
        assert!(i.paint(&HashMap::new(), &shown, Affine::IDENTITY).is_none());
        // Newer files give the matrix with `Xm`; the `Bm`s after it are bands of a cached ramp.
        let mut i = Instance::begin(&[]);
        i.bg(&bg, names);
        i.xm(&nums(&[40.0, 0.0, 0.0, -40.0, 10.0, 10.0]));
        i.bm(&nums(&[5.0, 0.0, 0.0, -40.0, 30.0, 10.0]));
        let Some(Paint::Gradient(gp)) = i.paint(&defs, &shown, Affine::IDENTITY) else { panic!() };
        let geom = gp.geom.unwrap();
        assert_eq!((geom.start, geom.end), (Point::new(10.0, 10.0), Point::new(50.0, 10.0)));
    }

    /// A name is shown up to its first newline, numbered when a reserved name or an earlier object
    /// of either kind has it; a name defined again keeps the name it got, and a blank one gets its
    /// kind's stand-in. A name without a newline is kept.
    #[test]
    fn global_names_are_shown_up_to_their_newline() {
        let mut shown = ShownNames::default();
        // A color's name, and the names without a newline the file defines.
        for name in ["Ink", "Sky", "Sky 2", "Sea"] {
            shown.reserve(name);
        }
        let got: Vec<String> = [
            (Global::Gradient, "Sky\n1"),
            (Global::Gradient, "Sky\n2"),
            (Global::Gradient, "Sky"),
            (Global::Gradient, "Sky\n1"),
            (Global::Pattern, "Sky\n1"),
            (Global::Gradient, "Sea\nA\nB"),
            (Global::Gradient, "\n3"),
            (Global::Pattern, "\n4"),
            (Global::Gradient, "Sky 2"),
            (Global::Pattern, "Ink\n1"),
            (Global::Gradient, "Ink"),
            (Global::Pattern, "Sea"),
            (Global::Pattern, "Tide\n1"),
            (Global::Pattern, ""),
        ]
        .iter()
        .map(|(kind, n)| shown.define(*kind, n))
        .collect();
        assert_eq!(got, ["Sky 3", "Sky 4", "Sky", "Sky 3", "Sky 5", "Sea 2", "Gradient", "Pattern", "Sky 2", "Ink 2", "Ink", "Sea", "Tide", ""]);
        assert_eq!(shown.get(Global::Gradient, "Sky\n2"), "Sky 4");
        assert_eq!(shown.get(Global::Pattern, "Sky\n1"), "Sky 5");
        assert_eq!(shown.get(Global::Pattern, "Sky\n2"), "Sky\n2", "not a pattern's name");
    }

    #[test]
    fn unread_pattern_names_block_page_fallback_at_the_limit() {
        let mut shown = ShownNames::default();
        for i in 0..MAX_PATTERNS - 1 {
            shown.pattern_unread(i.to_string());
        }
        assert!(shown.pattern_is_unread("0"));
        assert!(!shown.pattern_is_unread("Page pattern"));

        // A full set still has every name, also when one of them comes again.
        shown.pattern_unread("Last unread pattern".into());
        shown.pattern_unread("0".into());
        assert_eq!(shown.unread.len(), MAX_PATTERNS);
        assert!(shown.pattern_is_unread("Last unread pattern"));
        assert!(!shown.pattern_is_unread("Page pattern"));

        shown.pattern_unread("Another unread pattern".into());
        assert_eq!(shown.unread.len(), MAX_PATTERNS);
        assert!(shown.pattern_is_unread("Another unread pattern"));
        assert!(shown.pattern_is_unread("Page pattern"));
    }

    /// Long names that start alike take their numbers from one count, so each finds a free one at the
    /// first try.
    #[test]
    fn long_names_that_start_alike_share_their_numbers() {
        let mut shown = ShownNames::default();
        let start = "x".repeat(1003);
        for (n, end) in ["a", "b", "c"].into_iter().enumerate() {
            let base = format!("{start}{end}");
            assert_eq!(shown.define(Global::Gradient, &format!("{base}\n1")), base);
            assert_eq!(shown.define(Global::Gradient, &format!("{base}\n2")), format!("{start} {}", n + 2));
            assert_eq!(shown.next, HashMap::from([(start.clone(), n + 3)]));
        }
    }

    /// A shortened name is numbered when another object of the file has it, reserved or defined before,
    /// and only the names given for shortened ones count as shortened.
    #[test]
    fn a_shortened_name_takes_no_other_objects_name() {
        use super::super::obj::{MAX_SWATCH_NAME, short_swatch_name};
        let long = "x".repeat(MAX_SWATCH_NAME + 1);
        let short = short_swatch_name(&long).unwrap();
        let numbered = |n: usize| format!("{} {n}", &short[..1003]);
        let mut names = Names::default();
        let mut read = |name: &str| names.paint_bytes(name.as_bytes(), ReadAs::GRADIENT);
        let mut shown = ShownNames::default();
        shown.reserve(&short);
        assert_eq!(shown.define(Global::Gradient, &read(&long)), numbered(2));
        assert_eq!(shown.define(Global::Gradient, &read(&short)), short);
        assert_eq!(shown.define(Global::Gradient, &read(&format!("{long}\n1"))), numbered(3));
        assert_eq!(shown.define(Global::Gradient, &read(&long)), numbered(2), "defined again");
        assert_eq!(shown.get(Global::Gradient, &read(&long)), numbered(2));
        assert_eq!(shown.get(Global::Gradient, &read(&short)), short);
        for (name, shortened) in [(&short, false), (&numbered(2), true), (&numbered(3), true), (&numbered(4), false)] {
            assert_eq!(shown.shortened(|kind, n| kind == Global::Gradient && n == *name), shortened, "{name}");
        }
        // Without another of its name, it keeps it.
        let mut shown = ShownNames::default();
        assert_eq!(shown.define(Global::Pattern, &read(&long)), short);
        assert!(shown.shortened(|kind, n| kind == Global::Pattern && n == short));
        assert!(!shown.shortened(|kind, _| kind == Global::Gradient));
    }

    #[test]
    fn gradient_stops_beyond_the_cap_are_ignored() {
        let names = &mut Names::default();
        let mut d = GradientDef::begin(&[V::Str(b"H".to_vec()), V::Num(0.0)], names).unwrap();
        let mut spots = vec![];
        for i in 0..257 {
            let ramp = i as f64 / 256.0 * 100.0;
            d.stop(&nums(&[0.2, 0.4, 0.6, 0.0, 1.0, 1.0, 6.0, 50.0, ramp]), &mut spots, names);
        }
        let (_, g) = d.finish().unwrap();
        assert_eq!(g.stops.len(), MAX_STOPS);
    }

    /// A hard edge: every stop at one ramp point. A linear gradient's are listed from the last, a
    /// radial one's from the first.
    #[test]
    fn stops_at_one_ramp_point_keep_their_sides() {
        for (kind, listed) in [(0.0, [0.75, 0.25]), (1.0, [0.25, 0.75])] {
            let names = &mut Names::default();
            let mut d = GradientDef::begin(&[V::Str(b"E".to_vec()), V::Num(kind), V::Num(2.0)], names).unwrap();
            for (gray, mid) in listed.into_iter().zip([40.0, 70.0]) {
                d.stop(&nums(&[gray, 0.0, 1.0, 6.0, mid, 30.0]), &mut vec![], names);
            }
            let (_, g) = d.finish().unwrap();
            let lightness: Vec<f32> = g.stops.iter().map(|s| (s.color.to_rgb()[0] * 100.0).round() / 100.0).collect();
            let first_mid = if kind == 0.0 { 0.7 } else { 0.4 };
            assert_eq!(lightness, vec![0.25, 0.75], "kind {kind}");
            assert!((g.stops[0].midpoint - first_mid).abs() < 1e-6, "kind {kind}: {:?}", g.stops);
            assert!(g.stops.iter().all(|s| (s.offset - 0.3).abs() < 1e-6));
        }
    }

    /// A linear gradient of three stops as newer files place it: `Bg` with numbers that aren't in
    /// art space, `Xm` for the whole ramp and a `Bm` for each pair of stops.
    #[test]
    fn a_linear_gradient_runs_its_whole_ramp_not_its_last_part() {
        let names = &mut Names::default();
        let mut d = GradientDef::begin(&[V::Str(b"L".to_vec()), V::Num(0.0), V::Num(3.0)], names).unwrap();
        for ramp in [100.0, 60.0, 20.0] {
            d.stop(&nums(&[0.2, 0.4, 0.6, 0.0, 1.0, 1.0, 6.0, 50.0, ramp]), &mut vec![], names);
        }
        let defs = HashMap::from([d.finish().unwrap()]);
        let instance = |xm: bool| {
            let mut i = Instance::begin(&[]);
            let mut bg = vec![V::Num(1.0), V::Str(b"L".to_vec())];
            bg.extend(nums(&[0.3, -0.2, -90.0, 0.5, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]));
            i.bg(&bg, &mut Names::default());
            if xm {
                i.xm(&nums(&[0.0, -200.0, -30.0, 0.0, 10.0, 300.0]));
            }
            // From the stop at 20 to the one at 60, then on to the one at 100.
            i.bm(&nums(&[0.0, -80.0, -30.0, 0.0, 10.0, 260.0]));
            i.bm(&nums(&[0.0, -80.0, -30.0, 0.0, 10.0, 180.0]));
            let Some(Paint::Gradient(gp)) = i.paint(&defs, &ShownNames::default(), Affine::IDENTITY) else { panic!() };
            gp.geom.unwrap()
        };
        for xm in [true, false] {
            let geom = instance(xm);
            // (The stops' offsets are `f32`.)
            assert!(geom.start.distance(Point::new(10.0, 300.0)) < 1e-5 && geom.end.distance(Point::new(10.0, 100.0)) < 1e-5, "{xm}: {geom:?}");
            assert_eq!((geom.aspect, geom.focal), (1.0, None));
        }
    }
}
