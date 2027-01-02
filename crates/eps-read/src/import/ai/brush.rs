//! Brush definitions (not publicly documented): plug-in objects in the setup, as written in files
//! that users own and sent us, brush library files among them (not presets installed with any
//! other app).
//!
//! - Each object is a `%AI8_BeginPluginObject` section of strings: the plug-in's name, the brush's
//!   name, then its parameters, split into strings that `-` continues and `.` ends.
//! - One object, the brush manager's order, has the order of the Brushes panel: its parameters
//!   are the plug-in name and brush name of each brush, each one after a `/` and a space.
//! - A Calligraphic brush's parameters start with 1, then the diameter, roundness and angle as
//!   (low, high) pairs, then how each varies. The last number, 0, may be missing. The codes follow
//!   the order of the Brush Options menu: 0 Fixed, 1 Random, 2 Pressure, 3 Stylus
//!   Wheel, 4 Tilt, 5 Bearing, 6 Rotation. A user's 6D Art Pen brushes (#372) vary the diameter
//!   with 2, the roundness with 5 and the angle with 6, the angle over a whole turn, as the barrel
//!   rotation turns the nib. In a brush definition, an unknown code is read as Random when the
//!   value varies ([`mode`]).
//! - A path with a Calligraphic brush is a stroke in its art style ([`super::style`]): the filter
//!   `(Adobe Calligraphic Brush Tool)`, its stroke's paint and weight (the weight scales the brush:
//!   1 pt draws it at its own size), the brush by name (`/GObjRef : (name) (plug-in)
//!   /PluginObject`), and the brush's settings for this path as entries: `Diameter`, `Roundness`,
//!   `Angle`, their `…Variation` either side and `…DependsOn` codes, and `AngleRelativeTo` (0 the
//!   page). A path with an unknown code keeps its drawn look. Samples of the pen may follow a
//!   path's own lines on `%_` lines (`(hex) Xt n XD`). They aren't read, so such a path keeps its
//!   drawn look when a setting varies with the pen.
//! - A path with an Art brush is a stroke in its art style too: the filter
//!   `(Adobe ArtOnPath Brush Tool)`, its stroke's paint and weight (the weight scales the art across
//!   the path), the brush by name, and its settings for this path as entries: `Scaling`,
//!   `MinScaling` and `MaxScaling` (the width as a factor), `Colorization`, `Proportional`,
//!   `Segmented` with `StartSegmentLength` and `EndSegmentLength`, `UpsideDown`, `Counterclockwise`,
//!   `ScaleYDependsOn`, `Spacing`, `Adjustment` and `FoldAdjustment` (1 is
//!   [`vectorcraft_brush::ArtBrush`]'s `overlap: false`). A width that varies along the path is in
//!   the arrays a stroke's variable width has, in a dictionary of the filter's, with `BSWidthSource`
//!   2: the brush takes its width from them. Files with a brush whose width follows the pen have
//!   `BSWidthSource` 1 there, with `BSScale`, `BSScaleMin` and `BSScaleMax` as `Scaling`, `MinScaling`
//!   and `MaxScaling`. `Scaling` is then half way between the two, which is as wide as a path without
//!   samples of the pen is drawn.
//! - The settings a path gives its brush are the stroke's own where they differ from the brush's
//!   ([`own_settings`]). A path with settings of its own, a width that varies, or a brush that scales its
//!   art proportionately, has strokes in its art, takes its width from the pen or has a `FoldAdjustment`
//!   of 0 opens with its brush where that draws the path's drawn look ([`as_drawn`]), and keeps its drawn
//!   look otherwise.
//! - A Scatter, Art or Pattern brush's parameters are fields split by `/`: a number, the art's
//!   section names (one for Scatter, five for Art and Pattern, empty where there is none, each
//!   after a space for Art and Pattern), more fields, and last 15 numbers. Older files write
//!   brushes with first number 1, one field fewer before the numbers and 8 numbers, which for an
//!   Art brush are the first 8 of the 15 ([`older_art_numbers`]). A Pattern brush needs only its
//!   first 3 numbers (its scale is the third).
//!   - Scatter: the size (2, 3), spacing (5, 6) and scatter (8, 9) as (low, high) factors of the
//!     art, the rotation in degrees (11, 12), how each varies (4, 7, 10, 13) and whether the
//!     rotation follows the path (14), and the colorization (1). Number 15 is 0 in most files, and
//!     what other values set isn't known.
//!   - Art: numbers 2 to 15 are the settings a path's art style holds as entries ([`ArtSettings`]):
//!     the colorization (2), the width as a factor
//!     (3), `Spacing` (4), `Adjustment` (5), flipped along (6) and across (7), Scale Proportionately
//!     (8), the lowest and highest width when the width follows the pen (9, 10, not drawn otherwise),
//!     how the width varies (11, the codes of a Calligraphic brush), Stretch Between Guides (12) and the lengths of the art
//!     before its first guide and after its second (13, 14, in the art's units, measured before
//!     the art is flipped along the path), and `FoldAdjustment` (15).
//!   - Pattern: the colorization (2, read only from 15 numbers) and its scale as a factor (3). Its
//!     sections are, in order, the side tile, the outer corner tile, the inner corner tile, the end
//!     tile and the start tile ([`PatternTiles`]). A tile repeats at its frame ([`tile_frame`]).
//!   - The colorization codes: 0 None, 1 Tints, 2 Tints and Shades and 3 Hue Shift, 2 and 3 by the
//!     order of the Brush Options menu. A path in 2 is read only when its drawn look has the colors
//!     the brush gives ([`drawn_paints`]), and a path in 3 keeps its drawn look.
//!   - The field just before the numbers is the key color of Hue Shift ([`key_color`]), which files
//!     write for the other colorizations too: `0 k` a gray by its amount of black, `1 c m y k` or
//!     `5 r g b`. A brush in Hue Shift with another field there is read as one whose code isn't.
//! - A Bristle brush's parameters start with 8 numbers: two codes (0 and 4), then the stiffness,
//!   bristle thickness, density, paint opacity and bristle length as fractions and the size in
//!   millimeters. The name of a library and the name of the tip's shape in it follow ([`SHAPES`]).
//! - The art is a `%AI8_BeginBrushPattern` section: its name as a string, then the art (read by
//!   [`super::read`]), usually in a group after its frame, an unpainted rectangle around it. A frame
//!   at the art's bounds isn't kept ([`without_frame`]); a wider one is.
//!
//! What isn't read keeps its default: an Art brush's settings that VectorCraft doesn't draw as the
//! file does ([`art_options`]) apart from its colorization, a Pattern brush's options other than its
//! scale and colorization, a Bristle brush's shape with another name, and a colorization whose code
//! isn't read, which is left at None so the art keeps its own colors. A value outside its range is
//! moved into it. Calligraphic angles and Fixed Scatter rotations wrap by whole turns. A varying
//! Scatter rotation wraps as a pair if both angles fit, or its out-of-range ends are clamped
//! ([`turned_into`]). Notes count brushes with clamped or unread settings, including reversed
//! Calligraphic pairs ([`settings_unread`]).

use std::cell::{Cell, OnceCell};
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use kurbo::Affine;
use serde_json::{Map, Value, json};
use vectorcraft_brush::{ART_SCALE, ArtBrush, ArtScale, Bristle, BristleShape, Brush, BrushKind, Calligraphic, Colorization, CornerSource};
use vectorcraft_brush::{PatternBrush, Scatter, Variation, marks_a_point, pattern_corner_placeable, points_alone, strokes_bend, strokes_draw};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, NodeId, NodeKind, Scaling, StrokeLayer};

use super::lex::{Lexer, Tok};
use super::obj::Names;

/// The brush manager's order: the plug-in name of its object.
pub(super) const MANAGER: &str = "Adobe Brush Manager Order"; // brand-ok: the plug-in name the files use

/// The plug-in names of the brush kinds.
const TOOLS: [(&str, Tool); 5] = [
    ("Adobe Calligraphic Brush Tool", Tool::Calligraphic), // brand-ok: the plug-in name the files use
    ("Adobe Scatter Brush Tool", Tool::Scatter),           // brand-ok: the plug-in name the files use
    ("Adobe ArtOnPath Brush Tool", Tool::Art),             // brand-ok: the plug-in name the files use
    ("Adobe PatternOnPath Brush Tool", Tool::Pattern),     // brand-ok: the plug-in name the files use
    ("Adobe dBrush Brush Tool", Tool::Bristle),            // brand-ok: the plug-in name the files use
];

/// Most brushes read from one file.
pub(super) const MAX_BRUSHES: usize = 4096;
/// Most brush art sections read from one file (a pattern brush has up to five).
pub(super) const MAX_BRUSH_ART: usize = 5 * MAX_BRUSHES;
/// Most named colors kept from one brush art section, and brought in from the art of one file's
/// brushes, each name once per section: the rest are left out.
pub(super) const MAX_BRUSH_ART_COLORS: usize = 20_000;
/// Most [`art_weight`] copied into the brushes of one file, each brush counting its own copy.
const MAX_BRUSH_ART_NODES: usize = 250_000;

/// Most colors of an Art brush's art compared with a path's drawn look ([`drawn_paints`]): a path
/// whose brush draws with more and is in Tints and Shades keeps its drawn look.
pub(super) const MAX_LOOK_COLORS: usize = 256;

/// Most work one import does comparing the colors of brushes in Tints and Shades with drawn looks:
/// past it, such paths keep their drawn looks. Counted ([`spend`]): each object visited, in a look
/// or in a brush's art ([`BrushArt::paints`], once per art section); each color of the art compared
/// with those found before it; each of a brush's colors for a path ([`drawn_paints`]); and each of a
/// look's colors compared with each of those. A comparison counts for more with a long swatch name
/// ([`paint_work`]).
#[cfg(not(test))]
pub(super) const MAX_LOOK_COMPARISONS: usize = 1 << 26;
/// The same for tests, which reach it with a small file.
#[cfg(test)]
pub(super) const MAX_LOOK_COMPARISONS: usize = TEST_LOOK_COMPARISONS;
/// The comparisons one import makes in the tests that reach the limit, here and in the writer's crate.
#[cfg(any(test, feature = "work-count"))]
const TEST_LOOK_COMPARISONS: usize = 1 << 18;

#[cfg(any(test, feature = "work-count"))]
thread_local! {
    /// The comparisons one import makes on this thread ([`MAX_LOOK_COMPARISONS`] unless a test lowered
    /// them).
    static LOOK_COMPARISONS: Cell<usize> = const { Cell::new(MAX_LOOK_COMPARISONS) };
}

/// The comparisons one import makes: [`MAX_LOOK_COMPARISONS`].
#[cfg(not(any(test, feature = "work-count")))]
pub(super) const fn max_look_comparisons() -> usize {
    MAX_LOOK_COMPARISONS
}

/// The comparisons one import makes: [`LOOK_COMPARISONS`] of this thread.
#[cfg(any(test, feature = "work-count"))]
pub(super) fn max_look_comparisons() -> usize {
    LOOK_COMPARISONS.get()
}

/// Lower [`max_look_comparisons`] on this thread to the number this crate's tests have, for the
/// writer's tests, which reach it with a small file too.
#[cfg(any(test, feature = "work-count"))]
pub fn use_test_look_comparisons() {
    LOOK_COMPARISONS.set(TEST_LOOK_COMPARISONS);
}

/// How much of [`max_look_comparisons`] a writer counts on for the paths of one file
/// ([`BrushesRead`]): less than all, as it works out what the reader does before the looks are written.
fn written_look_comparisons() -> usize {
    max_look_comparisons() - max_look_comparisons() / 16
}

/// Most bytes of a plug-in object's parameters read (the brush manager's order of [`MAX_BRUSHES`]
/// brushes with long names fits): the rest is left out.
const MAX_PARAMS: usize = 1 << 20;

/// Millimeters → points.
const MM: f64 = 72.0 / 25.4;

/// A brush's kind, as its plug-in name gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tool {
    Calligraphic,
    Scatter,
    Art,
    Pattern,
    Bristle,
}

/// The kind of a brush whose object's plug-in name is `name`.
pub(super) fn tool(name: &str) -> Option<Tool> {
    TOOLS.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

/// A brush as its object gives it: its definition, and the names of the art sections it needs.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct BrushDraft {
    pub name: String,
    pub kind: DraftKind,
    /// Does `kind` have all the settings of the object, within their ranges? [`settings_unread`]
    /// separately reports the unread colorization of a Scatter or Art brush, and an Art brush's
    /// `FoldAdjustment` of 0 and guides that don't fit.
    pub all_read: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum DraftKind {
    Calligraphic(Calligraphic),
    /// The art is the section named `art`.
    Scatter {
        brush: Scatter,
        art: String,
        /// Whether the colorization was read.
        color_read: bool,
    },
    /// The art is the section named `art`. `settings`: the brush's settings when [`art_definition`]
    /// reads them, so [`Self::Art`]'s `brush` draws as the file's brush does (its guides set from
    /// its art's length by [`finish_brushes`]).
    Art {
        brush: ArtBrush,
        art: String,
        settings: Option<ArtSettings>,
        /// Whether the colorization was read.
        color_read: bool,
    },
    /// The five art sections the brush names, in its order ([`PatternTiles`]), its scale (%) and its
    /// colorization.
    Pattern {
        tiles: [Option<String>; 5],
        scale: f64,
        colorization: Colorization,
    },
    Bristle(Bristle),
}

impl DraftKind {
    pub(super) fn tool(&self) -> Tool {
        match self {
            DraftKind::Calligraphic(_) => Tool::Calligraphic,
            DraftKind::Scatter { .. } => Tool::Scatter,
            DraftKind::Art { .. } => Tool::Art,
            DraftKind::Pattern { .. } => Tool::Pattern,
            DraftKind::Bristle(_) => Tool::Bristle,
        }
    }

    /// Name the art section `to` wherever this names `name`.
    pub(super) fn rename_art(&mut self, name: &str, to: &str) {
        let rename = |art: &mut String| {
            if art == name {
                *art = to.to_string();
            }
        };
        match self {
            DraftKind::Scatter { art, .. } | DraftKind::Art { art, .. } => rename(art),
            DraftKind::Pattern { tiles, .. } => tiles.iter_mut().flatten().for_each(rename),
            DraftKind::Calligraphic(_) | DraftKind::Bristle(_) => {}
        }
    }

    /// The section of each copy of art the brush holds; `None` for a Pattern brush without a side tile
    /// ([`PatternTiles::of`]).
    pub(super) fn copies(&self) -> Option<Vec<&str>> {
        match self {
            DraftKind::Calligraphic(_) | DraftKind::Bristle(_) => Some(vec![]),
            DraftKind::Pattern { tiles, .. } => PatternTiles::of(tiles).map(|t| t.copies()),
            DraftKind::Scatter { art, .. } | DraftKind::Art { art, .. } => Some(vec![art.as_str()]),
        }
    }
}

/// Why a brush's object isn't read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BrushError {
    /// Fewer values than the kind has, or one that isn't a finite number.
    Values,
    /// No art section named.
    NoArt,
}

/// The strings of a plug-in object's section (`section`: what follows `%AI8_BeginPluginObject`):
/// its plug-in name, the bytes of its name and its parameters, joined, read by `names` without
/// notes. The name is `None` with one string, and the whole is `None` with none. A brush's name has
/// its note when the brush is read, and the names of its art when their art is read.
pub(super) fn plugin_strings(section: &[u8], names: &Names) -> Option<(String, Option<Vec<u8>>, String)> {
    let mut lex = Lexer::new(section);
    let mut strings = vec![];
    let mut params = vec![];
    while let Some(t) = lex.next_token() {
        if let Tok::Str(s) | Tok::Hex(s) = t.tok {
            if strings.len() < 2 {
                strings.push(s);
            } else {
                // Joined before they are text: a string may end inside a character.
                let room = MAX_PARAMS.saturating_sub(params.len());
                params.extend_from_slice(s.get(..room.min(s.len())).unwrap_or_default());
            }
        }
    }
    let mut strings = strings.into_iter();
    let kind = names.quiet(&strings.next()?);
    Some((kind, strings.next(), names.quiet(&params)))
}

/// The brush manager's order (`params`: its parameters): the kind and name of each brush. Pairs
/// whose plug-in name isn't a brush kind's are left out; `None` when there are none.
pub(super) fn parse_brush_manager(params: &str) -> Option<Vec<(Tool, String)>> {
    let fields: Vec<&str> = params.split('/').take(2 * MAX_BRUSHES).map(|f| f.strip_prefix(' ').unwrap_or(f)).collect();
    let mut out = vec![];
    for [kind, name] in fields.as_chunks::<2>().0 {
        if let Some(t) = tool(kind)
            && out.len() < MAX_BRUSHES
        {
            out.push((t, (*name).to_string()));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The numbers of `s` (split by white space): `None` when one isn't a finite number.
fn numbers(s: &str) -> Option<Vec<f64>> {
    s.split_whitespace().map(|w| w.parse::<f64>().ok().filter(|v| v.is_finite())).collect()
}

/// How a value varies, by its code: `None` for codes that aren't known.
pub(super) fn variation(code: f64) -> Option<Variation> {
    match code {
        0.0 => Some(Variation::Fixed),
        1.0 => Some(Variation::Random),
        2.0 => Some(Variation::Pressure),
        3.0 => Some(Variation::StylusWheel),
        4.0 => Some(Variation::Tilt),
        5.0 => Some(Variation::Bearing),
        6.0 => Some(Variation::Rotation),
        _ => None,
    }
}

/// [`variation`], or for another code, Random when the value varies and Fixed when it doesn't.
fn mode(code: f64, varies: bool) -> Variation {
    variation(code).unwrap_or(if varies { Variation::Random } else { Variation::Fixed })
}

/// Turn an out-of-range angle by whole turns. Keep both endpoints of the range as given.
fn angle_in_range(angle: f64, (least, most): (f64, f64)) -> f64 {
    if (least..=most).contains(&angle) { angle } else { craft_geom::normalize_deg(angle) }
}

/// The angles from `low` to `high` (degrees), both turned by the same whole turns into the range from
/// `least` to `most`. Angles already in range, too large to turn reliably, or that no whole turns
/// put in range stay as they are.
fn turned_into((least, most): (f64, f64), (low, high): (f64, f64)) -> (f64, f64) {
    if low.abs() > 1e6 || high.abs() > 1e6 {
        return (low, high);
    }
    let inside = |a: f64| (least..=most).contains(&a);
    let turns = 360.0 * ((low + high) / 720.0).round();
    let turned = (low - turns, high - turns);
    if !(inside(low) && inside(high)) && inside(turned.0) && inside(turned.1) { turned } else { (low, high) }
}

/// A Calligraphic brush of angle, roundness and size `values`, each varying `variation` either side
/// as its code in `codes` says.
pub(super) fn calligraphic(values: [f64; 3], variation: [f64; 3], codes: [f64; 3]) -> Calligraphic {
    let [angle, roundness, size] = values;
    let modes = [0, 1, 2].map(|i| mode(codes[i], variation[i] != 0.0));
    Calligraphic { angle, roundness, size, variation, modes: Some(modes) }
}

/// Are all the values of `kind` within their ranges, so that [`Brush::sanitize`] leaves them as they
/// are?
fn in_range(kind: BrushKind) -> bool {
    let mut b = Brush { name: String::new(), kind: kind.clone() };
    b.sanitize();
    b.kind == kind
}

/// The Calligraphic brush of the parameters `params`, and whether they are all read.
fn calligraphic_object(params: &str) -> Result<(DraftKind, bool), BrushError> {
    let n = numbers(params).ok_or(BrushError::Values)?;
    let [first, d0, d1, r0, r1, a0, a1, dm, rm, am, rest @ ..] = n.as_slice() else { return Err(BrushError::Values) };
    let half = |a: f64, b: f64| (b - a).abs() / 2.0;
    let codes = [*am, *rm, *dm];
    let angle = angle_in_range(a0.midpoint(*a1), Calligraphic::RANGES[0]);
    let brush = calligraphic([angle, r0.midpoint(*r1), d0.midpoint(*d1)], [half(*a0, *a1), half(*r0, *r1), half(*d0, *d1)], codes);
    let plain = *first == 1.0 && (rest.is_empty() || *rest == [0.0]);
    let ordered = d0 <= d1 && r0 <= r1 && a0 <= a1;
    let all_read = plain && ordered && codes.iter().all(|c| variation(*c).is_some()) && in_range(BrushKind::Calligraphic(brush.clone()));
    Ok((DraftKind::Calligraphic(brush), all_read))
}

/// The Scatter brush of the art section `art` with the last numbers `n` and the key color `key`, and
/// whether they are all read apart from its colorization.
fn scatter_object(n: &[f64], art: String, key: Option<Color>) -> Result<(DraftKind, bool), BrushError> {
    let [p1, p2, p3, p4, p5, p6, p7, p8, p9, p10, p11, p12, p13, p14, p15] = n else { return Err(BrushError::Values) };
    let pct = |a: f64, b: f64| (a * 100.0, b * 100.0);
    let values = [pct(*p2, *p3), pct(*p5, *p6), pct(*p8, *p9), (*p11, *p12)];
    let codes = [*p4, *p7, *p10, *p13];
    let modes = [0, 1, 2, 3].map(|i| mode(codes[i], values[i].0 != values[i].1));
    let [size, spacing, scatter, (low, high)] = values;
    let range = Scatter::RANGES[3];
    // A Fixed rotation draws at its first angle alone. The others go from one angle to the other.
    let rotation =
        if modes[3] == Variation::Fixed { (angle_in_range(low, range), angle_in_range(high, range)) } else { turned_into(range, (low, high)) };
    let color = brush_colorization(*p1, key);
    let brush = Scatter {
        size,
        spacing,
        scatter,
        rotation,
        rotation_relative_to_path: *p14 == 1.0,
        colorization: color.unwrap_or(Colorization::None),
        modes: Some(modes),
        ..Scatter::default()
    };
    let plain = (*p14 == 0.0 || *p14 == 1.0) && *p15 == 0.0;
    let all_read = plain && codes.iter().all(|c| variation(*c).is_some()) && in_range(BrushKind::Scatter(brush.clone()));
    Ok((DraftKind::Scatter { brush, art, color_read: color.is_some() }, all_read))
}

/// The tip shapes of Bristle brushes, by the names their objects end with.
const SHAPES: [(&str, BristleShape); 10] = [
    ("01_Round_Point", BristleShape::RoundPoint),
    ("02_Round_Blunt", BristleShape::RoundBlunt),
    ("03_Round_Curve", BristleShape::RoundCurve),
    ("04_Round_Angle", BristleShape::RoundAngle),
    ("05_Round_Fan", BristleShape::RoundFan),
    ("06_Flat_Point", BristleShape::FlatPoint),
    ("07_Flat_Blunt", BristleShape::FlatBlunt),
    ("08_Flat_Curve", BristleShape::FlatCurve),
    ("09_Flat_Angle", BristleShape::FlatAngle),
    ("10_Flat_Fan", BristleShape::FlatFan),
];

/// The Bristle brush of the parameters `params`, and whether they are all read.
fn bristle_object(params: &str) -> Result<(DraftKind, bool), BrushError> {
    let words: Vec<&str> = params.split_whitespace().collect();
    let (values, names) = words.split_at_checked(8).ok_or(BrushError::Values)?;
    let n = numbers(&values.join(" ")).ok_or(BrushError::Values)?;
    let [c0, c1, stiffness, thickness, density, opacity, length, size] = n.as_slice() else { return Err(BrushError::Values) };
    let shape = names.last().and_then(|name| SHAPES.iter().find(|(n, _)| n == name)).map(|(_, shape)| *shape);
    let brush = Bristle {
        shape: shape.unwrap_or_default(),
        stiffness: stiffness * 100.0,
        thickness: thickness * 100.0,
        density: density * 100.0,
        opacity: opacity * 100.0,
        length: length * 100.0,
        size: size * MM,
    };
    let all_read = (*c0, *c1) == (0.0, 4.0) && names.len() >= 2 && shape.is_some() && in_range(BrushKind::Bristle(brush.clone()));
    Ok((DraftKind::Bristle(brush), all_read))
}

/// An Art brush's settings: its object's numbers 2 to 15, which a path's art style holds as the
/// entries `Colorization`, `Scaling`, `Spacing`, `Adjustment`, `Counterclockwise`, `UpsideDown`,
/// `Proportional`, `MinScaling`, `MaxScaling`, `ScaleYDependsOn`, `Segmented`,
/// `StartSegmentLength`, `EndSegmentLength` and `FoldAdjustment`, in that order.
pub(super) type ArtSettings = [f64; 14];

/// The settings a path's art style gives its stroke's brush.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum PathBrush {
    Calligraphic {
        settings: Calligraphic,
        /// Whether all variation codes were recognized.
        known_variations: bool,
    },
    Art(ArtSettings),
}

/// Does an Art brush draw `art` as the file does? It bends paths in solid colors: other objects
/// are left out of the pieces, a gradient or pattern stays where it was and takes no color from the
/// stroke, an effect isn't bent with its path, some strokes aren't stretched along it
/// ([`strokes_bend`]), and art with no length along the path draws nothing. A path whose brush has
/// strokes that may draw is also checked against its drawn look ([`drawn_apart`]).
pub(super) fn art_bends(art: &Node) -> bool {
    let mut bends = strokes_bend(art) && art.geometric_bounds().is_some_and(|b| b.width() > 1e-9);
    art.walk(&mut |n| {
        bends &= paints_alone(n)
            && n.appearance.effects.is_empty()
            && n.appearance.items.iter().all(|i| i.effects().is_empty())
            && vectorcraft_doc::swatches::node_paints(n).all(|p| matches!(p, Paint::Solid { .. } | Paint::None));
    });
    bends
}

/// What a Scatter or Art brush needs to know of its art section, worked out once ([`note_art`]).
#[derive(Clone, Debug)]
pub(super) struct BrushArt {
    /// What a copy of the art costs ([`art_weight`]).
    weight: usize,
    /// The art's width, which runs left to right, when an Art brush draws the art as the file does
    /// ([`art_bends`]).
    length: Option<f64>,
    /// The art has a stroke that may draw ([`strokes_draw`]).
    stroked: bool,
    /// [`Self::paints`], once a path in Tints and Shades has asked for them.
    paints: OnceCell<Option<ArtPaints>>,
    /// The most work that was left when that was too little to collect [`Self::paints`].
    short: Cell<usize>,
    /// [`Self::copy`], once a writer has asked for it.
    copy: OnceCell<CopyWork>,
    /// A path opened with a brush that has the art ([`Self::take`]).
    taken: Cell<bool>,
}

/// Solid paints, each once: the first [`Self::shown`] of [`Self::paints`] draw, and the others are
/// only in hidden objects. What draws nowhere, not even in a hidden look, is in neither: guides,
/// points alone, hidden fills and strokes, and those or objects with an opacity of 0.
#[derive(Clone, Debug)]
pub(super) struct ArtPaints {
    pub(super) paints: Vec<Paint>,
    pub(super) shown: usize,
}

/// There was too little work left to collect the colors of a brush's art ([`BrushArt::paints`]).
struct OutOfWork;

/// What comparing the colors of one copy of a brush's art in a drawn look takes, its hidden objects
/// counted too: what [`Self::compared`] works the number out from.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct CopyWork {
    /// The objects visited.
    objects: usize,
    /// The paints the reader compares ([`shown_paints`]), repeats included.
    paints: usize,
    /// The sum of those paints' [`paint_work`].
    paint_work: usize,
}

impl CopyWork {
    /// The work of comparing a copy with `colors` colors, one more for the group the copy is in.
    /// `solid`: the stroke is a solid color, which colors the art in shades that no swatch gives.
    pub(super) fn compared(self, colors: usize, solid: bool) -> usize {
        let each = if solid { self.paints } else { self.paint_work };
        each.saturating_mul(colors).saturating_add(self.objects).saturating_add(1)
    }
}

#[cfg(any(test, feature = "work-count"))]
thread_local! {
    /// How many objects [`walk_painted`] has visited on this thread.
    pub static PAINTED_VISITS: Cell<usize> = const { Cell::new(0) };
}

/// Take `n` off the work `left` ([`MAX_LOOK_COMPARISONS`]): with less than that left, nothing is
/// left, and the answer is no.
pub(super) fn spend(left: &mut usize, n: usize) -> bool {
    let rest = left.checked_sub(n);
    *left = rest.unwrap_or(0);
    rest.is_some()
}

/// The work of copying `p` or comparing it with another paint: 1, and more with a long swatch name.
pub(super) fn paint_work(p: &Paint) -> usize {
    match p {
        Paint::Solid { swatch: Some(s), .. } => 1 + byte_units(s.len()),
        _ => 1,
    }
}

/// Visit `n` and the objects in it that paint until `f` breaks: `f` tells whether to visit what the
/// object it is given holds. A compound path paints with its own paints and not with its members'.
pub(super) fn walk_painted<'a>(n: &'a Node, f: &mut impl FnMut(&'a Node) -> ControlFlow<(), bool>) -> ControlFlow<()> {
    #[cfg(any(test, feature = "work-count"))]
    PAINTED_VISITS.set(PAINTED_VISITS.get() + 1);
    if f(n)? && !matches!(n.kind, NodeKind::Compound { .. }) {
        for c in n.children().into_iter().flatten() {
            walk_painted(c, f)?;
        }
    }
    ControlFlow::Continue(())
}

/// Do the fills and strokes of `n` give every color it draws, apart from what the objects in it draw?
/// Not those of an image, type, a symbol instance and other such objects, nor under an opacity mask
/// or effects that are shown.
pub(super) fn paints_alone(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. })
        && n.extras().mask.is_none()
        && n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(|i| i.effects())).all(|e| !e.visible)
}

/// What the fills and strokes of `n` paint with, without those that are hidden, have an opacity of 0
/// or paint nothing. `point`: what [`points_alone`] says of `n`. A point fills nothing and a plain
/// stroke with butt caps draws nothing on it, so those are left out too. Round or square caps may draw
/// a dot, and arrowheads and brushes their art.
pub(super) fn shown_paints(n: &Node, point: bool) -> impl Iterator<Item = &Paint> {
    let draws = move |i: &&AppearanceItem| !point || matches!(i, AppearanceItem::Stroke(s) if marks_a_point(s));
    n.appearance.items.iter().filter(|i| i.visible() && i.opacity() > 0.0).filter(draws).map(AppearanceItem::paint).filter(|p| !p.is_none())
}

/// Does `n` have a stroke that draws with a brush, whose art may have colors other than the stroke's?
pub(super) fn draws_brushed(n: &Node) -> bool {
    n.appearance
        .items
        .iter()
        .any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()) && i.visible() && i.opacity() > 0.0 && !i.paint().is_none())
}

impl BrushArt {
    pub(super) fn of(art: &Node) -> Self {
        let length = art.geometric_bounds().map(|b| b.width()).filter(|_| art_bends(art));
        let mut stroked = false;
        art.walk(&mut |n| stroked |= strokes_draw(n));
        Self {
            weight: art_weight(art),
            length,
            stroked,
            paints: OnceCell::new(),
            short: Cell::new(0),
            copy: OnceCell::new(),
            taken: Cell::new(false),
        }
    }

    /// What a copy of the art `art` (the one this was worked out from) in a drawn look takes to
    /// compare.
    pub(super) fn copy(&self, art: &Node) -> CopyWork {
        *self.copy.get_or_init(|| {
            let mut work = CopyWork::default();
            let _ = walk_painted(art, &mut |n| {
                work.objects += 1;
                for p in shown_paints(n, points_alone(n)) {
                    work.paints += 1;
                    work.paint_work = work.paint_work.saturating_add(paint_work(p));
                }
                ControlFlow::Continue(true)
            });
            work
        })
    }

    /// Note that a path opened with a brush that has the art.
    pub(super) fn take(&self) {
        self.taken.set(true);
    }

    /// Has a path opened with a brush that has the art?
    pub(super) fn taken(&self) -> bool {
        self.taken.get()
    }

    /// The solid paints of the art `art` (the one this was worked out from): `None` for art an Art
    /// brush doesn't draw as the file does, that draws a clipping group (what its clip leaves of a color
    /// isn't worked out; a hidden one is left out), that draws with more than [`MAX_LOOK_COLORS`]
    /// (hidden ones past it are left out), or with more work than `left`, which collecting them the first time
    /// takes its work off. The answer is kept, `None` too. Colors that were too much to collect stay so
    /// until more work is left than at any time before: a writer gives some back
    /// ([`BrushesRead::compare_back`]).
    fn paints(&self, art: &Node, left: &mut usize) -> Option<&ArtPaints> {
        self.length?;
        if let Some(paints) = self.paints.get() {
            return paints.as_ref();
        }
        let had = *left;
        if had <= self.short.get() {
            return None;
        }
        let Ok(paints) = Self::collect_paints(art, left) else {
            self.short.set(had);
            return None;
        };
        self.paints.get_or_init(|| paints).as_ref()
    }

    /// [`Self::paints`] of `art`, without keeping them. An error when it takes more work than `left`.
    fn collect_paints(art: &Node, left: &mut usize) -> Result<Option<ArtPaints>, OutOfWork> {
        let (mut paints, mut shown): (Vec<Paint>, usize) = (vec![], 0);
        let mut short = false;
        // What draws first, then the rest where there is any.
        for rest in [false, true] {
            let mut left_out = false;
            let all = walk_painted(art, &mut |n| {
                if !spend(left, 1) {
                    short = true;
                    return ControlFlow::Break(());
                }
                // A guide, or at an opacity of 0, it draws in no look, not even a hidden one.
                if n.opacity <= 0.0 || n.is_guide() {
                    return ControlFlow::Continue(false);
                }
                // Hidden, it leaves nothing in a look that isn't.
                if !rest && !n.visible {
                    left_out = true;
                    return ControlFlow::Continue(false);
                }
                if matches!(n.kind, NodeKind::Group { clip: true, .. }) {
                    return if rest { ControlFlow::Continue(false) } else { ControlFlow::Break(()) };
                }
                for p in shown_paints(n, points_alone(n)) {
                    if !spend(left, paints.len().saturating_mul(paint_work(p))) {
                        short = true;
                        return ControlFlow::Break(());
                    }
                    if !paints.contains(p) {
                        if paints.len() < MAX_LOOK_COLORS {
                            paints.push(p.clone());
                        } else if !rest {
                            return ControlFlow::Break(());
                        }
                    }
                }
                ControlFlow::Continue(true)
            });
            if all.is_break() {
                return if short { Err(OutOfWork) } else { Ok(None) };
            }
            if !rest {
                shown = paints.len();
            }
            if !left_out {
                break;
            }
        }
        Ok(Some(ArtPaints { paints, shown }))
    }
}

/// Do Art brush settings `s` color the art in Tints and Shades?
pub(super) fn shades(s: &ArtSettings) -> bool {
    colorization(s[0]) == Some(Colorization::TintsAndShades)
}

/// Does the width of Art brush settings `s` follow the pen ([`pen_width`])?
pub(super) fn follows_pen(s: &ArtSettings) -> bool {
    pen_width(s).is_some_and(|(_, low, high)| low != high)
}

/// What the width of Art brush settings `s` follows of the pen, and the width as a factor where the
/// pen reads the least and the most: `None` for a fixed or a random width, and for a code that isn't
/// known.
fn pen_width(s: &ArtSettings) -> Option<(Variation, f64, f64)> {
    variation(s[9]).filter(|m| m.follows_pen()).map(|m| (m, s[7], s[8]))
}

/// Do Art brush settings `s` need a path's drawn look to show that VectorCraft draws them as the file
/// does: art scaled proportionately, whose size at the stroke's weight is VectorCraft's own, a width that
/// follows the pen, or a `FoldAdjustment` of 0, which VectorCraft draws as 1?
fn needs_look(s: &ArtSettings) -> bool {
    proportional(s) || pen_width(s).is_some() || s[13] == 0.0
}

/// What the Art brush `draft` with settings `s` paints its art with on a path stroked in `stroke`:
/// the art's paints as [`vectorcraft_brush::colorize`] colors them. `None` when `s` gives a
/// colorization that isn't read, for art that doesn't bend or that has more than
/// [`MAX_LOOK_COLORS`], or with more work than `left`, which this takes its work off. `sections`: the
/// art sections; `art`: what [`note_art`] worked out about them.
pub(super) fn drawn_paints(
    draft: &BrushDraft,
    s: &ArtSettings,
    stroke: &Paint,
    sections: &HashMap<String, Node>,
    art: &HashMap<String, BrushArt>,
    left: &mut usize,
) -> Option<ArtPaints> {
    let DraftKind::Art { art: name, .. } = &draft.kind else { return None };
    let ArtPaints { paints, shown } = art.get(name)?.paints(sections.get(name)?, left)?;
    // Each comes out with its own swatch name or the stroke's.
    let work = paints.iter().fold(0usize, |sum, p| sum.saturating_add(paint_work(p).max(paint_work(stroke))));
    if !spend(left, work) {
        return None;
    }
    let items = paints.iter().map(|p| AppearanceItem::Fill(FillLayer::new(p.clone()))).collect();
    let mut n = Node::path(NodeId(0), craft_geom::PathData::new(vec![]), Appearance { items, ..Appearance::default() });
    vectorcraft_brush::colorize(&mut n, colorization(s[0])?, stroke);
    Some(ArtPaints { paints: vectorcraft_doc::swatches::node_paints(&n).cloned().collect(), shown: *shown })
}

/// Work out what `drafts`' Scatter and Art brushes need to know of their art `sections` that `art`
/// doesn't have yet: a section already in it isn't looked at again.
pub(super) fn note_art(drafts: &[BrushDraft], sections: &HashMap<String, Node>, art: &mut HashMap<String, BrushArt>) {
    for d in drafts {
        if let DraftKind::Scatter { art: name, .. } | DraftKind::Art { art: name, .. } = &d.kind
            && !art.contains_key(name)
            && let Some(section) = sections.get(name)
        {
            art.insert(name.clone(), BrushArt::of(section));
        }
    }
}

/// The brush settings a path's stroke has of its own ([`vectorcraft_doc::StrokeLayer::brush_options`])
/// when its art style gives the brush `draft` the settings `settings` (Options of Selected Object):
/// those that differ from the brush's, none when it draws with the brush's own. `None` when no stroke
/// draws the brush so: its drawn look stays.
///
/// A Calligraphic stroke's angle must be within one turn and is compared modulo a turn. Its
/// roundness, size and variation must fit the brush's ranges within rounding tolerance, even
/// when they match the brush's settings.
/// An Art stroke has a width, flips, a colorization and a scale with its guides of its own
/// ([`own_scale`]). Its settings must be ones the brush would open with ([`art_options`],
/// [`guides_fit`]), and its `FoldAdjustment` the brush's. The
/// lowest and highest width of a fixed width and the guides' lengths without Stretch Between Guides
/// don't draw, so they may differ. `art`: [`note_art`].
///
/// A path with settings of its own opens with them only where the brush draws its drawn look
/// ([`as_drawn`]), its effects included. In Tints and Shades, a look with vector paint must have the
/// brush's colors too ([`drawn_paints`]), which `read::ops`' `shaded_as_look` checks.
pub(super) fn own_settings(draft: &BrushDraft, settings: &PathBrush, art: &HashMap<String, BrushArt>) -> Option<Map<String, Value>> {
    let mut own = Map::new();
    match (&draft.kind, settings) {
        (DraftKind::Calligraphic(d), PathBrush::Calligraphic { settings: c, .. }) => {
            let angle = Some(c.angle).filter(|a| a.abs() <= 360.0).map(craft_geom::normalize_deg)?;
            let brush_angle = craft_geom::normalize_deg(d.angle);
            let delta = craft_geom::normalize_deg(angle - brush_angle);
            if !close(brush_angle, brush_angle + delta) {
                own.insert("angle".into(), json!(angle));
            }
            let [_, roundness, size] = Calligraphic::RANGES;
            let within_range = |value: f64, low: f64, high: f64| ((low - 1e-6)..=(high + 1e-6)).contains(&value);
            for (key, was, is, (low, high)) in [("roundness", d.roundness, c.roundness, roundness), ("size", d.size, c.size, size)] {
                if !within_range(is, low, high) {
                    return None;
                }
                if !close(was, is) {
                    own.insert(key.into(), json!(is));
                }
            }
            if !c.variation.iter().zip(Calligraphic::MAX_VARIATION).all(|(v, most)| within_range(*v, 0.0, most)) {
                return None;
            }
            if !d.variation.iter().zip(c.variation).all(|(a, b)| close(*a, b)) {
                own.insert("variation".into(), json!(c.variation));
            }
            if d.modes() != c.modes() {
                own.insert("modes".into(), json!(c.modes()));
            }
        }
        (DraftKind::Art { settings: Some(d), art: name, .. }, PathBrush::Art(s)) => {
            let (brush, options) = (art_options(d)?, art_options(s)?);
            let length = art.get(name).and_then(|a| a.length)?;
            // A stroke has no FoldAdjustment of its own.
            if !guides_fit(s, length) || d[13] != s[13] {
                return None;
            }
            if let Some(scale) = own_scale(d, s, options.scale, length) {
                own.insert(ART_SCALE.into(), json!(scale));
            }
            own.extend(own_width(&brush, &options));
            for (key, was, is, value) in
                [("flip_along", d[4], s[4], json!(options.flip_along)), ("flip_across", d[5], s[5], json!(options.flip_across))]
            {
                if was != is {
                    own.insert(key.into(), value);
                }
            }
            if d[0] != s[0] {
                own.insert("colorization".into(), json!(options.colorization));
            }
        }
        _ => return None,
    }
    Some(own)
}

/// The width a stroke with the Art brush settings `is` has of its own where the brush has `was`: none
/// where the two are as wide by the same mode. A width that follows the pen on either side is set with
/// its mode and its second width, which a fixed one has as `null`.
fn own_width(was: &ArtBrush, is: &ArtBrush) -> Map<String, Value> {
    let same = |a: f64, b: f64| {
        let (a, b) = (a / 100.0, b / 100.0);
        if was.width_mode.is_some() && is.width_mode.is_some() {
            // The file stores pen widths as factors rounded to six decimal places.
            (a * 1e6).round() == (b * 1e6).round()
        } else {
            close(a, b)
        }
    };
    let ((low_was, high_was), (low, high)) = (was.width_range(), is.width_range());
    let mut own = Map::new();
    if was.width_mode == is.width_mode && same(low_was, low) && same(high_was, high) {
        return own;
    }
    own.insert("width".into(), json!(is.width));
    if was.width_mode.is_some() || is.width_mode.is_some() {
        own.insert("width_mode".into(), json!(is.width_mode));
        own.insert("width_max".into(), json!(is.width_max));
    }
    own
}

/// Is the setting `b` of a path the brush's `a`, as files round them?
fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-3 * a.abs().max(b.abs()).max(1.0)
}

/// The scale an Art stroke with settings `s` has of its own on art of length `length`: `scale`, which
/// [`art_options`] gives `s`, with its guides ([`guides`]) as the art runs along the path. `None` when
/// the brush's settings `d` have the same scale and guides that fit. When the brush's guides don't
/// fit, the stroke has its own scale so it is checked against its drawn look. Each guide must match
/// as a length and as a fraction of the art's length. The two guides' moves together must be at
/// most 0.1% of the shorter span of art between the guides. If that span is zero or negative, only
/// unchanged guides match, and the brush's guides must still fit.
fn own_scale(d: &ArtSettings, s: &ArtSettings, scale: ArtScale, length: f64) -> Option<ArtScale> {
    let (was, is) = (guide_lengths(d), guide_lengths(s));
    let between = (length - was.0 - was.1).min(length - is.0 - is.1);
    let pairs = [(was.0, is.0), (was.1, is.1)];
    let moved: f64 = pairs.into_iter().map(|(a, b)| (a - b).abs()).sum();
    let guided = pairs.into_iter().all(|(a, b)| close(a, b) && close(a / length, b / length));
    if d[6] == s[6] && d[10] == s[10] && guided && moved <= 1e-3 * between.max(0.0) && guides_fit(d, length) {
        return None;
    }
    match scale {
        ArtScale::BetweenGuides { .. } => guides(s, length).map(|(start, end)| ArtScale::BetweenGuides { start, end }),
        ArtScale::Stretch | ArtScale::Proportional => Some(scale),
    }
}

/// The lengths of the art before and after the guides of Art brush settings `s`, as the art runs along
/// the path (the settings measure it before it is flipped along the path): 0 without Stretch Between
/// Guides.
fn guide_lengths(s: &ArtSettings) -> (f64, f64) {
    match (s[10] == 0.0, s[4] == 1.0) {
        (true, _) => (0.0, 0.0),
        (false, false) => (s[11], s[12]),
        (false, true) => (s[12], s[11]),
    }
}

/// Does stroke `s` draw with a brush at settings of its own ([`own_settings`]), at a width that varies
/// along the path, with an Art brush whose settings need it ([`needs_look`]) or whose art has strokes
/// ([`stroked`]), or under `effects`, the object's, that a stroke of its brush is checked with
/// ([`checks_effects`])? A path with such a stroke opens with it only where the brush draws the path's
/// drawn look ([`as_drawn`]). `brush` gives a brush by its name, and `arts` holds the art of the brushes.
pub(super) fn drawn_apart<'a>(
    s: &StrokeLayer,
    effects: &[Effect],
    brush: impl Fn(&str) -> Option<&'a BrushDraft>,
    arts: &HashMap<String, BrushArt>,
) -> bool {
    let Some(name) = s.brush.as_deref() else { return false };
    let varies = s.brush_uses_width_profile && s.profile.is_some();
    let draft = brush(name);
    let settings = |d: &BrushDraft| matches!(&d.kind, DraftKind::Art { settings: Some(d), .. } if needs_look(d));
    !s.brush_options.is_empty()
        || varies
        || draft.is_some_and(|d| settings(d) || stroked(d, arts))
        || checks_effects(effects, matches!(draft.map(|d| &d.kind), Some(DraftKind::Art { .. })))
}

/// Is `draft` an Art brush whose art, in `arts`, has strokes that may draw? How they stretch along the
/// path is VectorCraft's own.
fn stroked(draft: &BrushDraft, arts: &HashMap<String, BrushArt>) -> bool {
    matches!(&draft.kind, DraftKind::Art { art, .. } if arts.get(art).is_some_and(|a| a.stroked))
}

/// Do `effects`, those of a path, need its brushed stroke checked against its drawn look? Any does
/// for an Art brush, hidden ones included. Its art is drawn along the path the visible effects leave. Another brush is
/// checked with Zig Zag and Pucker & Bloat, hidden or not, as `read::ops`' `styled` leaves the outlines
/// of their looks to this check. A visible Transform that makes copies has every brush checked.
fn checks_effects(effects: &[Effect], art: bool) -> bool {
    let places = |e: &Effect| e.id == "distort.zigZag" || (e.id == "distort.puckerBloat" && e.params["amount"].as_f64() != Some(0.0));
    effects.iter().any(|e| art || places(e)) || super::envelope::copies_by(effects) > 0
}

/// Does a brush comparison refuse the live style before spending its budget?
pub(super) fn refuses_outline_effects(effects: &[Effect], checked: bool) -> bool {
    checked
        && vectorcraft_effects::raster_effects(effects).iter().any(|e| match e {
            vectorcraft_effects::RasterFx::Feather { radius, .. } => *radius > 0.0,
            vectorcraft_effects::RasterFx::InnerGlow { opacity, .. } => *opacity != 0.0,
            _ => false,
        })
}

/// `appearance` with only the effects that reshape a path, as a drawn look without an image shows it:
/// the look then holds no shadow, glow, feather or blur.
pub(super) fn reshaping_only(appearance: &Appearance) -> Appearance {
    let mut out = appearance.clone();
    out.effects.retain(|e| vectorcraft_effects::is_geometry(&e.id));
    out
}

/// Do Art brush settings `s` scale the art proportionately?
fn proportional(s: &ArtSettings) -> bool {
    s[6] == 1.0
}

/// The most paths one import draws with their brushes to check them against their drawn looks
/// ([`drawn_apart`]); more keep their drawn looks.
pub const MAX_BRUSH_CHECKS: usize = 256;

#[cfg(test)]
thread_local! {
    /// How many of [`MAX_BRUSH_CHECKS`]' paths have been checked against their looks on this thread.
    pub(crate) static BRUSH_CHECKS_MADE: Cell<usize> = const { Cell::new(0) };
}

/// What an import may still spend checking paths drawn with their brushes ([`drawn_apart`]).
#[derive(Clone, Copy)]
pub(super) struct ChecksLeft {
    /// How many more paths.
    pub(super) paths: usize,
    /// How much more work drawing them ([`as_drawn`]).
    pub(super) work: usize,
}

impl ChecksLeft {
    /// A whole import's.
    pub(super) fn all() -> Self {
        Self { paths: MAX_BRUSH_CHECKS, work: max_draw_work().import }
    }

    /// What a writer counts on for the paths of one file ([`BrushesRead`]): less work than all, as the
    /// numbers are written rounded, so what the reader draws can take a little more.
    fn written() -> Self {
        let all = Self::all();
        Self { work: all.work - all.work / 16, ..all }
    }

    pub(super) const NONE: Self = Self { paths: 0, work: 0 };
}

/// The most work one import does drawing paths to compare them with their looks ([`as_drawn`]):
/// paths past it keep their drawn looks. It is less than [`MAX_LOOK_COMPARISONS`], as a point bent
/// along a path takes far longer than two colors compared.
#[cfg(not(test))]
pub(super) const MAX_DRAWN_WORK: usize = 1 << 23;
/// The same for tests, which reach it with a small file, but not with [`MAX_BRUSH_CHECKS`] lines whose
/// nib follows the pen.
#[cfg(test)]
pub(super) const MAX_DRAWN_WORK: usize = TEST_DRAW_WORK.import;

/// The most of that work one path takes: what is drawn for it is in memory all at once. A path that
/// needs more keeps its drawn look.
#[cfg(not(test))]
pub(super) const MAX_PATH_WORK: usize = 1 << 21;
/// The same for tests, which reach it with a small file.
#[cfg(test)]
pub(super) const MAX_PATH_WORK: usize = TEST_DRAW_WORK.path;

/// The work drawing paths to compare them with their looks may take.
#[derive(Clone, Copy)]
pub(super) struct DrawWork {
    /// In one import ([`MAX_DRAWN_WORK`]).
    pub(super) import: usize,
    /// For one path ([`MAX_PATH_WORK`]).
    pub(super) path: usize,
}

/// The work in the tests that reach the limits, here and in the writer's crate.
#[cfg(any(test, feature = "work-count"))]
const TEST_DRAW_WORK: DrawWork = DrawWork { import: 5 << 17, path: 1 << 17 };

#[cfg(any(test, feature = "work-count"))]
thread_local! {
    /// The work on this thread ([`MAX_DRAWN_WORK`] and [`MAX_PATH_WORK`] unless a test lowered them).
    static DRAW_WORK: Cell<DrawWork> = const { Cell::new(DrawWork { import: MAX_DRAWN_WORK, path: MAX_PATH_WORK }) };
}

/// The most work drawing paths takes: [`MAX_DRAWN_WORK`] and [`MAX_PATH_WORK`].
#[cfg(not(any(test, feature = "work-count")))]
pub(super) const fn max_draw_work() -> DrawWork {
    DrawWork { import: MAX_DRAWN_WORK, path: MAX_PATH_WORK }
}

/// The most work drawing paths takes: [`DRAW_WORK`] of this thread.
#[cfg(any(test, feature = "work-count"))]
pub(super) fn max_draw_work() -> DrawWork {
    DRAW_WORK.get()
}

/// Lower [`max_draw_work`] on this thread to what this crate's tests have, for the writer's tests,
/// which reach it with a small file too.
#[cfg(any(test, feature = "work-count"))]
pub fn use_test_draw_work() {
    DRAW_WORK.set(TEST_DRAW_WORK);
}

/// A painted group and the flags that identify its brush pieces in child order.
pub(super) struct Drawn {
    pub(super) group: Node,
    brushed: Vec<bool>,
    has_other_paint: bool,
    /// The same drawn with fewer copies, for an object whose Transforms make some and that draws
    /// something.
    pub(super) copies: Option<Box<super::envelope::CopiesDrawn>>,
}

impl Drawn {
    /// Change the group, and those with fewer copies, by `change`.
    pub(super) fn each_group(&mut self, mut change: impl FnMut(&mut Node)) {
        change(&mut self.group);
        if let Some(parts) = &mut self.copies {
            change(&mut parts.fewer);
            change(&mut parts.original);
        }
    }

    /// Weigh the comparison by what the brushes add when there is other paint, or a shadow, glow,
    /// feather or blur, whose pixels aren't the brushes'.
    pub(super) fn weighed(&self) -> Option<super::envelope::WeighedStroke> {
        if !self.has_other_paint && self.group.appearance.effects.is_empty() {
            return None;
        }
        let mut with = self.group.clone();
        if !with.appearance.effects.is_empty() {
            with.appearance.effects.clear();
        }
        let mut without = with.clone();
        let mut brushed = self.brushed.iter().copied();
        without.children_mut()?.retain(|_| brushed.next() != Some(true));
        Some(super::envelope::WeighedStroke { with, without, least: f64::INFINITY })
    }

    /// Can the reader compare this group and see what the brushes add over the other paint?
    fn confirm_comparison(&mut self, visible: bool, layer: NodeId) -> Option<()> {
        super::envelope::compares(&self.group, layer).then_some(())?;
        if self.has_other_paint && !visible {
            super::envelope::show_members(&mut self.group);
        }
        self.weighed().is_none_or(|w| super::envelope::weighed_compares(&w, layer)).then_some(())
    }
}

/// Path or compound path `object` as it draws with `appearance`: a group of the pieces the brush of
/// each brushed stroke draws, and a copy of the object for each other fill and stroke, in their
/// order, without the object's opacity mask, with each brush piece marked for comparison. The effects
/// of `appearance` that reshape the object do so before its fills and strokes are drawn, and its other
/// effects are the group's.
/// A brushed stroke draws opaque and in the Normal mode, as `read::ops`' `styled` reads none with an
/// opacity, blend mode or effects of its own. `brush` gives a brush by its name, `sections` has the
/// brushes' art and `art` is what [`note_art`] worked out about it. Each node has its own ID, from
/// `first` on.
///
/// The estimated reshaping work ([`reshaping_work`]) comes off `left` only if it fits. The remaining
/// budget covers the [`art_weight`] of the reshaped object for each fill and stroke, the weight of
/// the brush's art, and the estimated cost of drawing the stroke ([`vectorcraft_brush::draw_count`]).
/// A Calligraphic brush pays for what it draws, with a minimum of one eighth of the estimate. A count
/// that stops takes the work it did ([`vectorcraft_brush::CountStopped`]).
/// Returns `None` when the budget is insufficient, the object is unsupported, an effect reshapes the
/// lines of a Scribble, or `brush` cannot supply a stroke's brush.
///
/// With Transforms that make copies, the object is drawn twice more from the same budget: without the
/// last copy, and without its Transforms.
pub(super) fn as_drawn<'a>(
    object: &Node,
    appearance: &Appearance,
    brush: impl Fn(&str) -> Option<&'a BrushDraft>,
    sources: (&HashMap<String, Node>, &HashMap<String, BrushArt>),
    first: NodeId,
    left: &mut usize,
) -> Option<Drawn> {
    let mut drawn = drawn_once(object, appearance, &brush, sources, first, left)?;
    let copies = super::envelope::copies(appearance);
    if copies > 0 && !drawn.brushed.is_empty() {
        let mut live = object.clone();
        live.appearance = appearance.clone().into();
        let mut without = |n: &Node| Some(drawn_once(object, &n.appearance, &brush, sources, first, left)?.group);
        let fewer = without(&super::envelope::with_one_copy_fewer(&live)?)?;
        let original = without(&super::envelope::without_transforms(&live))?;
        drawn.copies = Some(Box::new(super::envelope::CopiesDrawn { copies, fewer, original }));
    }
    Some(drawn)
}

/// The brush pieces and the other fills and strokes of an object, as [`as_drawn`] draws them.
#[derive(Default)]
struct Pieces {
    children: Vec<Arc<Node>>,
    /// Which of the children a brush draws.
    brushed: Vec<bool>,
    has_other_paint: bool,
}

/// `n` shown, opaque and in the Normal mode, without an opacity mask.
fn plain(mut n: Node) -> Node {
    (n.visible, n.opacity, n.blend, n.isolate, n.knockout, n.knockout_shape) =
        (true, 1.0, vectorcraft_color::BlendMode::Normal, false, vectorcraft_doc::Knockout::Neutral, false);
    if n.extras().mask.is_some() {
        n.extras_mut().mask = None;
    }
    n
}

/// The paths and compound paths that baked art `n` draws, bottom first, into `found`: `n`, or those in
/// it when it is a group of the copies that Transforms make. `None` when something in such a group
/// draws otherwise than its paths do: with an effect, a mask, a clip or transparency.
fn painting_paths<'n>(n: &'n Node, found: &mut Vec<&'n Node>) -> Option<()> {
    let NodeKind::Group { children, clip } = &n.kind else {
        found.push(n);
        return Some(());
    };
    let as_paths = |c: &Node| {
        c.visible
            && c.opacity == 1.0
            && c.blend == vectorcraft_color::BlendMode::Normal
            && c.extras().mask.is_none()
            && !c.appearance.effects.iter().any(|e| e.visible)
    };
    if *clip || !n.appearance.items.is_empty() || !children.iter().all(|c| as_paths(c)) {
        return None;
    }
    children.iter().try_for_each(|c| painting_paths(c, found))
}

/// [`as_drawn`] without the drawings with fewer copies.
fn drawn_once<'a>(
    object: &Node,
    appearance: &Appearance,
    brush: &impl Fn(&str) -> Option<&'a BrushDraft>,
    sources: (&HashMap<String, Node>, &HashMap<String, BrushArt>),
    first: NodeId,
    left: &mut usize,
) -> Option<Drawn> {
    // The pieces supply the art's outline, not the path's outline that Feather and Inner Glow use.
    // This comparison cannot draw those effects as the restored path does.
    if refuses_outline_effects(&appearance.effects, true) {
        return None;
    }
    // Holds nothing the pieces need: only the brush's name seeds its random values.
    let mut doc = Document::new(1.0, 1.0);
    let mut reshaped = None;
    if vectorcraft_effects::has_geometry(&appearance.effects) {
        let work = reshaping_work(art_weight(object), &appearance.effects)?;
        *left = left.checked_sub(work)?;
        let mut live = plain(object.clone());
        live.appearance = appearance.clone().into();
        let bake = |doc: &mut Document| vectorcraft_effects::bake_art(doc, &live);
        let made =
            if appearance.effects.iter().any(|e| e.visible && e.id == SCRIBBLE) { within_work(left, || bake(&mut doc))? } else { bake(&mut doc) };
        reshaped = Some(made?);
    }
    let mut pieces = Pieces::default();
    let effects = match &reshaped {
        Some(made) => {
            let mut paths = vec![];
            painting_paths(made, &mut paths)?;
            for path in paths {
                draw_items(&mut pieces, (path, &*path.appearance), &doc, brush, sources, left)?;
            }
            &made.appearance.effects
        }
        None => {
            draw_items(&mut pieces, (object, appearance), &doc, brush, sources, left)?;
            &appearance.effects
        }
    };
    let Pieces { children, brushed, has_other_paint } = pieces;
    let mut group = Node::group(first, children);
    let effects: Vec<Effect> = effects.iter().filter(|e| e.visible).cloned().collect();
    if !effects.is_empty() {
        group.appearance = Appearance { effects, ..Appearance::default() }.into();
    }
    number(&mut group, &mut { first.0 });
    Some(Drawn { group, brushed, has_other_paint, copies: None })
}

/// Add to `pieces` what each fill and stroke of `appearance` that shows draws on `object`, a path or
/// compound path without effects of its own, spending `left` as [`as_drawn`] does.
fn draw_items<'a>(
    pieces: &mut Pieces,
    (object, appearance): (&Node, &Appearance),
    doc: &Document,
    brush: &impl Fn(&str) -> Option<&'a BrushDraft>,
    (sections, art): (&HashMap<String, Node>, &HashMap<String, BrushArt>),
    left: &mut usize,
) -> Option<()> {
    let Pieces { children, brushed, has_other_paint } = pieces;
    let outline = vectorcraft_brush::node_bezpath(object)?;
    let weight = art_weight(object);
    for item in appearance.items.iter().filter(|i| i.visible() && !i.paint().is_none()) {
        if !spend(left, weight) {
            return None;
        }
        if let AppearanceItem::Stroke(stroke) = item
            && let Some(name) = &stroke.brush
        {
            let draft = brush(name)?;
            if let DraftKind::Art { art: name, .. } = &draft.kind
                && !spend(left, art.get(name)?.weight)
            {
                return None;
            }
            let brush = finished(draft.clone(), sections)?;
            let work = match vectorcraft_brush::draw_count(&brush, &outline, stroke, *left) {
                Ok(work) => work,
                Err(stopped) => {
                    *left = left.saturating_sub(stopped.used);
                    return None;
                }
            };
            let pieces = vectorcraft_brush::stroke_pieces(doc, &brush, &outline, stroke);
            *left -= match &draft.kind {
                // The count allows for a sharp corner at the end of every segment; few have one.
                DraftKind::Calligraphic(..) => pieces.iter().fold(0usize, |sum, p| sum.saturating_add(art_weight(p))).clamp(work / 8, work),
                _ => work,
            };
            children.extend(pieces.into_iter().map(|mut p| {
                without_points(&mut p);
                Arc::new(p)
            }));
            brushed.resize(children.len(), true);
        } else {
            let mut copy = plain(object.clone());
            copy.appearance = Appearance { items: vec![item.clone()], ..Appearance::default() }.into();
            children.push(Arc::new(copy));
            brushed.push(false);
            *has_other_paint |= item.opacity() > 0.0;
        }
    }
    Some(())
}

/// The id of the Scribble effect.
const SCRIBBLE: &str = "stylize.scribble";

/// The steps of [`vectorcraft_effects::geometry_work`] that count as one unit of the work left here:
/// those one point of an outline takes.
const STEPS_PER_UNIT: u64 = 8;

/// What `make` gives with no more geometry work than `left` has, which the steps it takes come off.
/// `None`, with nothing left, when it needs more.
fn within_work<T>(left: &mut usize, make: impl FnOnce() -> T) -> Option<T> {
    let most = u64::try_from(*left).unwrap_or(u64::MAX).saturating_mul(STEPS_PER_UNIT);
    let before = vectorcraft_effects::geometry_work();
    let made = vectorcraft_effects::within_geometry_work(most, make);
    let steps = vectorcraft_effects::geometry_work() - before;
    spend(left, usize::try_from(steps.div_ceil(STEPS_PER_UNIT)).unwrap_or(usize::MAX)).then_some(made)
}

/// Sums the estimated output weights of the visible geometry effects, starting from [`art_weight`]
/// `weight`. Pucker & Bloat, Tweak, and Transform without copies preserve the weight. A Transform with
/// copies grows it by the number of copies plus one, Zig Zag by the ridge count plus two, and other
/// effects use a growth factor of 64. The lines Scribble draws depend on the area and their spacing,
/// so its work is counted as they are made ([`within_work`]). Returns `None` for an effect that
/// reshapes those lines, as their number is not known ahead.
fn reshaping_work(mut weight: usize, effects: &[Effect]) -> Option<usize> {
    let mut work = 0usize;
    let mut scribbled = false;
    for e in effects.iter().filter(|e| e.visible && vectorcraft_effects::is_geometry(&e.id)) {
        if scribbled {
            return None;
        }
        let growth = match e.id.as_str() {
            SCRIBBLE => {
                scribbled = true;
                1
            }
            "distort.puckerBloat" | "distort.tweak" => 1,
            "distort.transform" => super::envelope::copies_by(std::slice::from_ref(e)).saturating_add(1),
            "distort.zigZag" => e.params["ridges"].as_f64().unwrap_or(4.0).clamp(0.0, 100.0) as usize + 2,
            _ => 64,
        };
        weight = weight.saturating_mul(growth);
        work = work.saturating_add(weight);
    }
    Some(work)
}

/// Remove from the groups in `n` the paths and compound paths that are one point and draw nothing
/// there: not one under an effect, which may draw a shape. The visual bounds of a closed one count the
/// width of its stroke, and a comparison is drawn over the bounds. A clipping group keeps its own
/// members, the clipping path among them.
pub(super) fn without_points(n: &mut Node) {
    if let NodeKind::Group { children, clip } = &mut n.kind {
        if !*clip {
            children.retain(|c| !paints_alone(c) || !points_alone(c) || strokes_draw(c));
        }
        for c in children.iter_mut().filter(|c| matches!(c.kind, NodeKind::Group { .. })) {
            without_points(Arc::make_mut(c));
        }
    }
}

/// Give `n` and the objects in it ids of their own, from `next` on.
fn number(n: &mut Node, next: &mut u64) {
    n.id = NodeId(*next);
    *next = next.wrapping_add(1);
    for c in n.children_mut().into_iter().flatten() {
        number(Arc::make_mut(c), next);
    }
}

/// The colorization code of Hue Shift.
const HUE_SHIFT: f64 = 3.0;

/// The colorization a path's or a brush's code gives: `None` for codes that aren't read, and for Hue
/// Shift, which needs the brush's key color ([`brush_colorization`]).
fn colorization(code: f64) -> Option<Colorization> {
    match code {
        0.0 => Some(Colorization::None),
        1.0 => Some(Colorization::Tints),
        2.0 => Some(Colorization::TintsAndShades),
        _ => None,
    }
}

/// The colorization of a brush with the code `code` and the key color `key`: `None` for codes that
/// aren't read and for Hue Shift without a key color that is read.
fn brush_colorization(code: f64, key: Option<Color>) -> Option<Colorization> {
    if code == HUE_SHIFT { key.map(|key| Colorization::HueShift { key }) } else { colorization(code) }
}

/// The key color of a Scatter, Art or Pattern brush of `slots` art sections whose parameters are
/// `fields`, from the field just before the numbers: `None` for a color of another kind, for one with
/// values outside 0 to 1, and for more fields than those files have. Only Art and Pattern brushes
/// have a field, in the newer form, between the sections and the key color.
fn key_color(fields: &[&str], slots: usize) -> Option<Color> {
    let most = if slots == 1 { slots + 3 } else { slots + 4 };
    if !(slots + 3..=most).contains(&fields.len()) {
        return None;
    }
    let values = numbers(fields.get(fields.len() - 2)?)?;
    let (kind, values) = values.split_first()?;
    if !values.iter().all(|v| (0.0..=1.0).contains(v)) {
        return None;
    }
    match (*kind, values) {
        (0.0, [k]) => Some(Color::gray(*k as f32)),
        (1.0, [c, m, y, k]) => Some(Color::cmyk(*c as f32, *m as f32, *y as f32, *k as f32)),
        (5.0, [r, g, b]) => Some(Color::rgb(*r as f32, *g as f32, *b as f32)),
        _ => None,
    }
}

/// The newer form's 15 numbers for an Art brush with the older form's 8, `n`, which are the first 8: a
/// width that doesn't follow the pen, no guides and a `FoldAdjustment` of 1, as an art style without
/// those entries has them. `None` for another count.
fn older_art_numbers(n: &[f64]) -> Option<[f64; 15]> {
    let [first, color, width, spacing, adjustment, along, across, proportional] = *<&[f64; 8]>::try_from(n).ok()?;
    Some([first, color, width, spacing, adjustment, along, across, proportional, width, width, 0.0, 0.0, 0.0, 0.0, 1.0])
}

/// Builds an Art brush with its resolved colorization if [`art_options`] reads the other settings.
fn art_definition(s: &ArtSettings, colorization: Colorization) -> Option<ArtBrush> {
    let mut uncolored = *s;
    uncolored[0] = 0.0;
    Some(ArtBrush { colorization, ..art_options(&uncolored)? })
}

/// What an Art brush's settings give VectorCraft's Art brush, its guides apart ([`guides`]): `None`
/// when VectorCraft doesn't draw them as the file does: a [`colorization`] or a width ([`art_width`])
/// that isn't read, both Scale Proportionately and Stretch Between Guides, a flip, scale or
/// `FoldAdjustment` that isn't 0 or 1, or a `Spacing` or `Adjustment` other than 0 and 1 (what other
/// values change isn't known). A `FoldAdjustment` of 0 is drawn as 1 ([`needs_look`]).
fn art_options(s: &ArtSettings) -> Option<ArtBrush> {
    let [color, _, spacing, adjustment, along, across, proportional, _, _, _, segmented, _, _, fold] = *s;
    let switch = |v: f64| match v {
        0.0 => Some(false),
        1.0 => Some(true),
        _ => None,
    };
    let colorization = colorization(color)?;
    let (width, pen) = art_width(s)?;
    switch(fold)?;
    if spacing != 0.0 || adjustment != 1.0 {
        return None;
    }
    let scale = match (switch(proportional)?, switch(segmented)?) {
        (false, false) => ArtScale::Stretch,
        (true, false) => ArtScale::Proportional,
        (false, true) => ArtScale::BetweenGuides { start: 0.0, end: 1.0 },
        (true, true) => return None,
    };
    Some(ArtBrush {
        scale,
        width,
        width_mode: pen.map(|(mode, _)| mode),
        width_max: pen.map(|(_, most)| most),
        flip_along: switch(along)?,
        flip_across: switch(across)?,
        colorization,
        ..ArtBrush::default()
    })
}

/// The width (%) of Art brush settings `s`, and for one that follows the pen ([`pen_width`]) its mode and
/// its second width (%): the first is then the width where the pen reads the least. `None` for a width
/// outside [`ArtBrush::WIDTH_RANGE`], a random one, a code that isn't known, and a `Scaling` that isn't
/// half way between the two widths of the pen, as VectorCraft draws a path without samples of it.
fn art_width(s: &ArtSettings) -> Option<(f64, Option<(Variation, f64)>)> {
    let (least, most) = ArtBrush::WIDTH_RANGE;
    let percent = |factor: f64| Some(factor * 100.0).filter(|w| (least..=most).contains(w));
    if s[9] == 0.0 {
        return Some((percent(s[1])?, None));
    }
    let (mode, low, high) = pen_width(s)?;
    let (low_width, high_width) = (percent(low)?, percent(high)?);
    ((s[1] - (low + high) / 2.0).abs() <= 1e-5).then_some((low_width, Some((mode, high_width))))
}

/// The guides of Art brush settings `s` (with Stretch Between Guides) for art of length `length`, as
/// [`ArtScale::BetweenGuides`] fractions of the art as it runs along the path: `None` when they leave
/// no art between them. The settings measure the art before it is flipped along the path.
fn guides(s: &ArtSettings, length: f64) -> Option<(f64, f64)> {
    let (before, after) = (s[11], s[12]);
    if !(before >= 0.0 && after >= 0.0 && before + after < length) {
        return None;
    }
    let (before, after) = if s[4] == 1.0 { (after, before) } else { (before, after) };
    Some((before / length, 1.0 - after / length))
}

/// Do Art brush settings `s` draw art of length `length`: no Stretch Between Guides, or guides with
/// art between them? A path with other guides keeps its drawn look.
fn guides_fit(s: &ArtSettings, length: f64) -> bool {
    s[10] == 0.0 || guides(s, length).is_some()
}

/// For writers: the work of the reader comparing the colors of a path with settings `s` and the art
/// section `name` with its drawn look, which is taken off the work `left`; `None` when it doesn't
/// compare them within `left`, or the art has more than [`MAX_LOOK_COLORS`]. The work is worked out
/// from the art, before the look is written: a copy of the art on each of the path's `parts`
/// subpaths, in the color `stroke`, and its `fills`. A path with too much for what is left takes nothing off it but the collecting of the
/// art's colors, once per section ([`BrushArt::paints`]): it is written without its brush, and the
/// reader compares nothing for it. The art is looked at once per section, however many paths are
/// asked about, and again only when more work is left than when its colors were too much to collect. Settings other than Tints and Shades compare nothing.
fn shades_compare(
    s: &ArtSettings,
    name: &str,
    sections: &HashMap<String, Node>,
    art: &HashMap<String, BrushArt>,
    (parts, stroke, fills): (usize, &Paint, &[&Paint]),
    left: &mut usize,
) -> Option<usize> {
    if !shades(s) {
        return Some(0);
    }
    let (section, a) = sections.get(name).zip(art.get(name))?;
    let before = *left;
    let Some(ArtPaints { paints, .. }) = a.paints(section, left) else {
        *left = before;
        return None;
    };
    let colors = paints.len() + fills.len();
    let drawn = paints.iter().fold(0usize, |sum, p| sum.saturating_add(paint_work(p).max(paint_work(stroke))));
    let copy = a.copy(section).compared(colors, stroke.color().is_some());
    let filled = fills.iter().fold(1usize, |sum, p| sum.saturating_add(1).saturating_add(paint_work(p).saturating_mul(colors)));
    let all = copy.saturating_mul(parts.max(1)).saturating_add(filled).saturating_add(drawn);
    (all <= *left && spend(left, all)).then_some(all)
}

/// Is the first field of a Scatter, Art or Pattern brush's parameters `fields` a number that files
/// have there (1 or 2)?
fn first_known(fields: &[&str]) -> bool {
    fields.first().and_then(|f| numbers(f)).is_some_and(|f| f == [1.0] || f == [2.0])
}

/// Do the parameters `fields` of an Art or Pattern brush of `slots` art sections have a first field
/// that is known ([`first_known`]) and nothing unread between the sections and the numbers? The newer
/// form's field after the sections isn't known; a plain one is `0 0`. Fields past that form's aren't
/// known either.
fn fields_plain(fields: &[&str], slots: usize) -> bool {
    let plain = |f: &&str| numbers(f).is_some_and(|f| f == [0.0, 0.0]);
    first_known(fields) && (fields.len() < slots + 4 || (fields.len() == slots + 4 && fields.get(slots + 1).is_some_and(plain)))
}

/// Checks that only the first art slot is used and the other fields are plain.
fn art_fields_read(fields: &[&str], slots: usize, tiles: &[Option<String>]) -> bool {
    fields_plain(fields, slots) && tiles.iter().skip(1).all(Option::is_none)
}

/// The brush named `name` of kind `kind` from its parameters `params`.
pub(super) fn parse_tool_object(kind: Tool, name: &str, params: &str) -> Result<BrushDraft, BrushError> {
    let (kind, all_read) = match kind {
        Tool::Calligraphic => calligraphic_object(params)?,
        Tool::Scatter | Tool::Art | Tool::Pattern => {
            let fields: Vec<&str> = params.split('/').collect();
            let slots = if kind == Tool::Scatter { 1 } else { 5 };
            if fields.len() < slots + 2 {
                return Err(BrushError::Values);
            }
            let tiles: Vec<Option<String>> = fields
                .iter()
                .skip(1)
                .take(slots)
                .map(|f| {
                    let f = f.strip_prefix(' ').unwrap_or(f);
                    (!f.is_empty()).then(|| f.to_string())
                })
                .collect();
            let n = fields.last().and_then(|f| numbers(f)).ok_or(BrushError::Values)?;
            let art = || tiles.first().cloned().flatten().ok_or(BrushError::NoArt);
            let key = key_color(&fields, slots);
            match kind {
                Tool::Scatter => {
                    let (kind, all_read) = scatter_object(&n, art()?, key)?;
                    // Its fields are a number, the art, the key color and the numbers.
                    (kind, all_read && first_known(&fields) && fields.len() <= slots + 3)
                }
                Tool::Art => {
                    // The count tells the form: 15 numbers, or the older form's 8. Any other count isn't a
                    // form this reads. Settings that aren't read keep the defaults but the
                    // colorization, and their paths their drawn look.
                    let numbers = <[f64; 15]>::try_from(n.as_slice()).ok().or_else(|| older_art_numbers(&n));
                    let [first, settings @ ..] = numbers.ok_or(BrushError::Values)?;
                    let color = brush_colorization(settings[0], key);
                    let colorization = color.unwrap_or(Colorization::None);
                    let (brush, settings) = match art_definition(&settings, colorization).filter(|_| first == 1.0) {
                        Some(brush) => (brush, Some(settings)),
                        None => (ArtBrush { colorization, ..ArtBrush::default() }, None),
                    };
                    let all_read = settings.is_some() && art_fields_read(&fields, slots, &tiles);
                    (DraftKind::Art { brush, art: art()?, settings, color_read: color.is_some() }, all_read)
                }
                _ => {
                    let [_, p2, p3, ..] = n.as_slice() else { return Err(BrushError::Values) };
                    let tiles: [Option<String>; 5] = tiles.try_into().map_err(|_| BrushError::Values)?;
                    // Of the older form's 8 numbers only the scale is known.
                    let color = if n.len() == 15 { brush_colorization(*p2, key) } else { colorization(*p2).filter(|c| *c == Colorization::None) };
                    let all_read = color.is_some() && fields_plain(&fields, slots) && all_settings_read(&n);
                    (DraftKind::Pattern { tiles, scale: p3 * 100.0, colorization: color.unwrap_or(Colorization::None) }, all_read)
                }
            }
        }
        Tool::Bristle => bristle_object(params)?,
    };
    Ok(BrushDraft { name: name.to_string(), kind, all_read })
}

/// Turn `art` over (y for -y) with its pattern fills' tiles and the art of all its opacity masks,
/// those that don't move with their objects too: the art changes the space it is in, and no object
/// moves over its tiles or its mask.
pub fn turn_over(art: &mut Node) {
    art.transform(Affine::scale_non_uniform(1.0, -1.0), Scaling { patterns: true, ..Scaling::default() });
    turn_unlinked_masks(art);
}

/// Turn over the art of the opacity masks in `n` that a transform of `n` leaves in place (the masks
/// that don't move with their objects), in members and in other masks' art too.
fn turn_unlinked_masks(n: &mut Node) {
    if let Some(m) = n.extras_if_any().and_then(|e| e.mask.as_mut()) {
        let linked = m.linked;
        let art = Arc::make_mut(&mut m.art);
        if linked {
            turn_unlinked_masks(art);
        } else {
            turn_over(art);
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        turn_unlinked_masks(Arc::make_mut(c));
    }
}

/// The brushes of `drafts`, their art from the sections `art` (by name), in the brush manager's
/// `order` (brushes it doesn't list after those it does, in the order of their objects), each
/// kept within its ranges → the brushes and how many were left out: those whose art isn't read,
/// Pattern brushes without a side tile ([`PatternTiles::of`]), a second brush of the same
/// name, and brushes whose copies of art go past [`MAX_BRUSH_ART_NODES`]. `taken`: which of `drafts`
/// objects opened with, which are kept before the others ([`kept_weighed`]).
pub(super) fn finish_brushes(
    drafts: Vec<BrushDraft>,
    taken: &[Cell<bool>],
    art: &HashMap<String, Node>,
    order: Option<&[(Tool, String)]>,
) -> (Vec<Brush>, usize) {
    finish_brushes_within(drafts, taken, art, order, MAX_BRUSH_ART_NODES)
}

/// What copying `art` costs: its nodes, the art of their opacity masks, and what each node holds that
/// a copy clones in full ([`held`]).
pub(crate) fn art_weight(art: &Node) -> usize {
    let mut weight = 0usize;
    art.walk(&mut |n| {
        weight = weight.saturating_add(1).saturating_add(held(n));
        if let Some(m) = &n.extras().mask {
            weight = weight.saturating_add(art_weight(&m.art));
        }
    });
    weight
}

/// Bytes of text that cost as much as one anchor (an anchor is about that size) in [`held`].
const BYTES_PER_UNIT: usize = 64;

/// `bytes` in [`BYTES_PER_UNIT`]s, rounded up.
fn byte_units(bytes: usize) -> usize {
    bytes.div_ceil(BYTES_PER_UNIT)
}

/// What a copy of `n` clones in full, beyond the node itself, in anchors or their like. Counted:
/// a path's anchors; type's runs, text, font names and frame or path anchors; a gradient mesh's
/// points; an envelope's grid points and handles, or its outline's anchors; a blend's spine
/// anchors, key anchors and starts; object names, notes and tags; and a graph's cells, series
/// and categories. Strings count in [`BYTES_PER_UNIT`]s. Copies share an image's pixels and
/// appearances; bounded symbol names and overrides, swatch names, warp or repeat parameters,
/// and placed document links do not count. Children and masks' art are nodes of their own.
pub(super) fn held(n: &Node) -> usize {
    let kind = match &n.kind {
        NodeKind::Path { path, .. } => path.anchor_count(),
        NodeKind::Text(t) => {
            let shape = match &t.kind {
                vectorcraft_doc::TextKind::Point => 0,
                vectorcraft_doc::TextKind::Area { frame } => frame.anchor_count(),
                vectorcraft_doc::TextKind::OnPath { path, .. } => path.anchor_count(),
            };
            let bytes = t.runs.iter().fold(0usize, |bytes, run| {
                let style = &run.style;
                let names = [&style.font_version, &style.font_postscript].into_iter().flatten();
                names
                    .chain([&style.font_family, &style.font_style])
                    .fold(bytes.saturating_add(run.text.len()), |bytes, name| bytes.saturating_add(name.len()))
            });
            t.runs.len().saturating_add(byte_units(bytes)).saturating_add(shape)
        }
        NodeKind::Mesh(m) => m.points.len(),
        NodeKind::Envelope { kind, .. } => match kind.as_ref() {
            vectorcraft_doc::EnvelopeKind::Mesh { points, handles, .. } => points.len().saturating_add(handles.len()),
            vectorcraft_doc::EnvelopeKind::TopObject { path, .. } => path.anchor_count(),
            vectorcraft_doc::EnvelopeKind::Warp { .. } => 0,
        },
        NodeKind::Blend { spec, .. } => {
            spec.spine.as_ref().map_or(0, |p| p.anchor_count()).saturating_add(spec.key_anchors.len()).saturating_add(spec.starts.len())
        }
        NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Compound { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. } => 0,
        NodeKind::Image(_) | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_) | NodeKind::RulerGuide { .. } => 0,
    };
    kind.saturating_add(held_extras(n))
}

/// The part of [`held`] outside `n`'s kind: its name, note, object tags and graph.
pub(super) fn held_extras(n: &Node) -> usize {
    let extras = n.extras();
    let name = n.name.as_deref().map_or(0, str::len);
    let metadata = extras.attrs.as_deref().map_or(name, |a| {
        let pairs = a.data.iter().chain(&a.events).fold(0usize, |b, (k, v)| b.saturating_add(k.len()).saturating_add(v.len()));
        let bytes = name.saturating_add(a.note.len()).saturating_add(a.url.len()).saturating_add(pairs);
        a.classes.iter().fold(bytes, |b, c| b.saturating_add(c.len()))
    });
    let graph = extras
        .graph
        .as_deref()
        .map_or(0, |g| g.rows.iter().fold(g.series.len().saturating_add(g.categories.len()), |c, r| c.saturating_add(r.len())));
    byte_units(metadata).saturating_add(graph)
}

/// Which of `drafts` [`finish_brushes`] makes into brushes, with [`MAX_BRUSH_ART_NODES`] of art, before
/// an object opens with one.
pub(super) fn kept(drafts: &[BrushDraft], art: &HashMap<String, Node>) -> Vec<bool> {
    kept_brushes(drafts, &[], art, MAX_BRUSH_ART_NODES)
}

/// [`kept`] for all but Pattern brushes, from what [`note_art`] worked out about the art sections, once
/// objects have opened with the brushes `taken` ([`kept_weighed`]): it doesn't note the tiles of
/// Pattern brushes, whose paths keep their drawn look and which take nothing from the others.
pub(super) fn kept_noted(drafts: &[BrushDraft], taken: &[Cell<bool>], art: &HashMap<String, BrushArt>) -> Vec<bool> {
    kept_weighed(drafts, taken, |name| art.get(name).map(|a| a.weight), MAX_BRUSH_ART_NODES)
}

/// Which of `drafts` become brushes, with at most `budget` of [`art_weight`] copied into them.
/// `taken`: as [`kept_weighed`] takes it.
pub(super) fn kept_brushes(drafts: &[BrushDraft], taken: &[Cell<bool>], art: &HashMap<String, Node>, budget: usize) -> Vec<bool> {
    let mut weights: HashMap<&str, usize> = HashMap::new();
    let weigh = |name: &str| art.get_key_value(name).map(|(key, a)| *weights.entry(key.as_str()).or_insert_with(|| art_weight(a)));
    kept_weighed(drafts, taken, weigh, budget)
}

/// Which of `drafts` become brushes, with at most `budget` of the weights `weigh` gives art sections
/// by name (`None` for art that isn't read) copied into them: not a Pattern brush without a side
/// tile ([`PatternTiles::of`]), a brush with art that isn't read, a brush whose art would go past
/// `budget`, or a brush named as one kept before it. The brushes `taken` (by index, none past its end),
/// which objects opened with, come first, then the others in their order: art read later for a brush
/// before a taken one takes neither its name nor its room. The Pattern brushes come after all the
/// others: their paths keep their drawn look, so they don't take the name or the budget of a brush
/// whose paths come in brushed.
fn kept_weighed(drafts: &[BrushDraft], taken: &[Cell<bool>], mut weigh: impl FnMut(&str) -> Option<usize>, budget: usize) -> Vec<bool> {
    let mut copied = 0usize;
    let mut names: HashSet<&str> = HashSet::new();
    let mut order: Vec<(usize, &BrushDraft)> = drafts.iter().enumerate().collect();
    // The sort is stable, so those of one rank stay in their order.
    order.sort_by_key(|(i, d)| match d.kind {
        _ if taken.get(*i).is_some_and(Cell::get) => 0,
        DraftKind::Pattern { .. } => 2,
        _ => 1,
    });
    let mut kept = vec![false; drafts.len()];
    for (i, d) in order {
        let copies = if names.contains(d.name.as_str()) { None } else { d.kind.copies() };
        let total = copies
            .and_then(|copies| copies.into_iter().try_fold(copied, |sum, name| Some(sum.saturating_add(weigh(name)?)).filter(|sum| *sum <= budget)));
        if let (Some(total), Some(kept)) = (total, kept.get_mut(i)) {
            (copied, *kept) = (total, true);
            names.insert(&d.name);
        }
    }
    kept
}

/// The brush of draft `d`, a copy of its art from the sections `art` (by name), kept within its
/// ranges: `None` for a Pattern brush without a side tile ([`PatternTiles::of`]) and for a
/// brush whose art isn't read.
fn finished(d: BrushDraft, art: &HashMap<String, Node>) -> Option<Brush> {
    let copy = |name: &str| art.get(name).cloned();
    let kind = match d.kind {
        DraftKind::Calligraphic(c) => BrushKind::Calligraphic(c),
        DraftKind::Scatter { brush, art: name, .. } => {
            let mut a = copy(&name)?;
            // Each copy is the section turned over: its side with y up draws down the page before the
            // copy's rotation, and a brush draws art's y (down here) down the page.
            turn_over(&mut a);
            BrushKind::Scatter(Scatter { art: a, ..brush })
        }
        DraftKind::Art { mut brush, art: name, settings, .. } => {
            let mut a = copy(&name)?;
            // The side of the section with y up draws on the right of the path, and a brush draws
            // art's y (down here) on the left of the path.
            turn_over(&mut a);
            if let ArtScale::BetweenGuides { start, end } = &mut brush.scale {
                // Guides that leave no art between them stretch the whole art.
                let length = a.geometric_bounds().map_or(0.0, |b| b.width());
                (*start, *end) = settings.and_then(|s| guides(&s, length)).unwrap_or((0.0, 1.0));
            }
            BrushKind::Art(ArtBrush { art: a, ..brush })
        }
        DraftKind::Pattern { tiles, scale, colorization, .. } => BrushKind::Pattern(pattern_brush(&tiles, scale, colorization, art)?),
        DraftKind::Bristle(b) => BrushKind::Bristle(b),
    };
    let mut b = Brush { name: d.name, kind };
    b.sanitize();
    if let BrushKind::Pattern(p) = &mut b.kind {
        set_corner_sources(p);
    }
    Some(b)
}

/// The notes for the brushes [`finish_brushes`] makes of `drafts` that lose settings of the file:
/// one for each kind of brush with settings that aren't read or are replaced
/// ([`BrushDraft::all_read`]), Art brushes whose guides leave no art between them included, one for Art
/// brushes whose `FoldAdjustment` of 0 comes in as 1, and one for Scatter and Art brushes whose
/// colorization isn't read. `taken`: as [`finish_brushes`] takes it.
pub(super) fn settings_unread(drafts: &[BrushDraft], taken: &[Cell<bool>], art: &HashMap<String, Node>) -> Vec<String> {
    let kept = kept_brushes(drafts, taken, art, MAX_BRUSH_ART_NODES);
    let (mut patterns, mut arts, mut folds, mut colors) = (0, 0, 0, 0);
    let (mut calligraphic, mut scatters, mut bristles) = (0, 0, 0);
    for (d, _) in drafts.iter().zip(kept).filter(|(_, kept)| *kept) {
        let unread = usize::from(!d.all_read);
        match &d.kind {
            DraftKind::Calligraphic(_) => calligraphic += unread,
            DraftKind::Bristle(_) => bristles += unread,
            DraftKind::Pattern { .. } => patterns += unread,
            DraftKind::Art { settings, color_read, art: name, .. } => {
                let unfit = settings.as_ref().is_some_and(|s| guides_dropped(s, art.get(name)));
                arts += usize::from(!d.all_read || unfit);
                folds += usize::from(settings.as_ref().is_some_and(|s| s[13] == 0.0));
                colors += usize::from(!color_read);
            }
            DraftKind::Scatter { color_read, .. } => {
                scatters += unread;
                colors += usize::from(!color_read);
            }
        }
    }
    let notes = [
        (calligraphic, calligraphic_settings_unread_note(calligraphic)),
        (scatters, scatter_settings_unread_note(scatters)),
        (bristles, bristle_settings_unread_note(bristles)),
        (patterns, settings_unread_note(patterns)),
        (arts, art_settings_unread_note(arts)),
        (folds, folds_unread_note(folds)),
        (colors, colors_unread_note(colors)),
    ];
    notes.into_iter().filter(|(n, _)| *n > 0).map(|(_, note)| note).collect()
}

/// Does [`finished`] stretch the whole of `art` because the guides of settings `s` leave none of it
/// between them ([`guides_fit`])?
fn guides_dropped(s: &ArtSettings, art: Option<&Node>) -> bool {
    s[10] != 0.0 && art.is_some_and(|a| !guides_fit(s, a.geometric_bounds().map_or(0.0, |b| b.width())))
}

/// The note for the Art brushes [`settings_unread`] counts for settings without a note of their own:
/// all but a `FoldAdjustment` of 0 beside settings that are read, and a colorization of the newer form.
pub(super) fn art_settings_unread_note(n: usize) -> String {
    format!("Art brushes came in without the settings VectorCraft can't read yet ({n})")
}

/// The note for the Scatter and Art brushes [`settings_unread`] counts for their colorization.
pub(super) fn colors_unread_note(n: usize) -> String {
    format!("Scatter and Art brushes came in without their colorization, which VectorCraft can't read yet ({n})")
}

/// The note for the Art brushes [`settings_unread`] counts for a `FoldAdjustment` of 0.
pub(super) fn folds_unread_note(n: usize) -> String {
    format!("Art brushes came in without their setting for corners and folds, which VectorCraft can't read yet ({n})")
}

/// The note for the Calligraphic brushes [`settings_unread`] counts.
pub(super) fn calligraphic_settings_unread_note(n: usize) -> String {
    format!("Calligraphic brushes came in without the settings VectorCraft can't read yet ({n})")
}

/// The note for the Scatter brushes [`settings_unread`] counts for settings other than their
/// colorization.
pub(super) fn scatter_settings_unread_note(n: usize) -> String {
    format!("Scatter brushes came in without the settings VectorCraft can't read yet ({n})")
}

/// The note for the Bristle brushes [`settings_unread`] counts.
pub(super) fn bristle_settings_unread_note(n: usize) -> String {
    format!("Bristle brushes came in without the settings VectorCraft can't read yet ({n})")
}

/// The note for the Pattern brushes [`settings_unread`] counts.
pub(super) fn settings_unread_note(n: usize) -> String {
    format!("Pattern brushes came in without the settings VectorCraft can't read yet ({n})")
}

/// Checks that the scale is in range and the other numeric settings use their defaults.
/// The caller checks the colorization. Numbers past the 15th are unread.
fn all_settings_read(n: &[f64]) -> bool {
    let [first, _, scale, rest @ ..] = n else { return false };
    let plain = [0.0, 1.0, 0.0, 0.0, 0.0, *scale, *scale, 0.0, 0.0, 0.0, 0.0, 0.0];
    let (least, most) = PatternBrush::SCALE_RANGE;
    *first == 1.0 && (least..=most).contains(&(scale * 100.0)) && plain.starts_with(rest)
}

/// The art sections of a Pattern brush's tiles.
struct PatternTiles<'a> {
    side: &'a str,
    /// The tile where the path turns towards the side tile's top ([`PatternBrush::outer_corner`]).
    outer: Option<&'a str>,
    /// The tile where the path turns the other way ([`PatternBrush::inner_corner`]).
    inner: Option<&'a str>,
    start: Option<&'a str>,
    end: Option<&'a str>,
}

impl<'a> PatternTiles<'a> {
    /// The tiles of a brush whose object names the sections `slots`, in its order: the side, outer
    /// corner, inner corner, end and start tiles. `None` for a brush without a side tile.
    fn of(slots: &'a [Option<String>; 5]) -> Option<Self> {
        let [side, outer, inner, end, start] = slots.each_ref().map(|s| s.as_deref());
        Some(Self { side: side?, outer, inner, start, end })
    }

    /// The section of each copy of art [`pattern_brush`] makes.
    fn copies(&self) -> Vec<&'a str> {
        [Some(self.side), self.outer, self.inner, self.start, self.end].into_iter().flatten().collect()
    }
}

/// Builds a Pattern brush from the named art sections at `scale` percent.
/// Returns `None` if the side slot is empty or any named tile is missing.
fn pattern_brush(slots: &[Option<String>; 5], scale: f64, colorization: Colorization, art: &HashMap<String, Node>) -> Option<PatternBrush> {
    let tiles = PatternTiles::of(slots)?;
    // The tile's art without its frame, and the frame.
    let tile = |name: &str| {
        let mut a = art.get(name)?.clone();
        // Found before the art is turned over, which leaves a setting on each path.
        let frame = tile_frame(&a);
        if frame.is_some() {
            // The reader finds the sections the brushes use by their art's ids.
            let id = a.id;
            a = without_first(a);
            a.id = id;
        }
        // The side of the section with y up draws on the right of the path, as an Art brush's does.
        // Turned over, a corner tile meets the side tiles on its right and below it, as
        // [`PatternBrush::outer_corner`] takes it.
        turn_over(&mut a);
        Some((a, frame.map(|f| kurbo::Rect::new(f.x0, -f.y1, f.x1, -f.y0))))
    };
    // No tile when the slot names none, and no brush when the tile it names isn't read.
    let named = |name: Option<&str>| match name {
        Some(name) => tile(name).map(|(a, frame)| (Some(a), frame)),
        None => Some((None, None)),
    };
    let (side, side_frame) = tile(tiles.side)?;
    let (outer_corner, outer_corner_frame) = named(tiles.outer)?;
    let (inner_corner, inner_corner_frame) = named(tiles.inner)?;
    let (start, start_frame) = named(tiles.start)?;
    let (end, end_frame) = named(tiles.end)?;
    Some(PatternBrush {
        side_frame,
        outer_corner_frame,
        inner_corner_frame,
        start_frame,
        end_frame,
        side,
        outer_corner,
        inner_corner,
        start,
        end,
        scale,
        colorization,
        ..PatternBrush::default()
    })
}

/// Sets corner sources after sanitizing the tiles.
/// An empty corner stays bare if the other slot has art.
/// An unplaceable corner stays bare if the other corner can be placed.
fn set_corner_sources(brush: &mut PatternBrush) {
    match (&brush.outer_corner, &brush.inner_corner) {
        (None, Some(_)) => brush.outer_source = Some(CornerSource::None),
        (Some(_), None) => brush.inner_source = Some(CornerSource::None),
        (Some(_), Some(_)) => match [true, false].map(|outer| pattern_corner_placeable(brush, outer)) {
            [false, true] => brush.outer_source = Some(CornerSource::None),
            [true, false] => brush.inner_source = Some(CornerSource::None),
            _ => {}
        },
        (None, None) => {}
    }
}

/// The box a tile repeats at, that its frame gives: the unpainted rectangle behind the tile's art.
/// Art can reach past it. `None` for a tile without a frame, or with one at its art's bounds
/// ([`without_frame`]), which repeats at those bounds.
fn tile_frame(tile: &Node) -> Option<kurbo::Rect> {
    let NodeKind::Group { children, clip: false } = &tile.kind else { return None };
    let [first, _, ..] = children.as_slice() else { return None };
    first.geometric_bounds().filter(|_| unpainted_rectangle(first))
}

/// The object that a Pattern brush takes for the tile `tile`, a group, when that is all it holds past
/// its frame: the tile's id goes in place of the object's there ([`pattern_brush`]).
pub(super) fn tile_object(tile: &Node) -> Option<NodeId> {
    tile_frame(tile)?;
    Some(without_first(tile.clone()).id).filter(|id| *id != tile.id)
}

/// [`finish_brushes`] with at most `budget` of [`art_weight`] copied into the brushes (each brush
/// that uses a section holds its own copy): a brush whose art would go past it is left out.
pub(super) fn finish_brushes_within(
    drafts: Vec<BrushDraft>,
    taken: &[Cell<bool>],
    art: &HashMap<String, Node>,
    order: Option<&[(Tool, String)]>,
    budget: usize,
) -> (Vec<Brush>, usize) {
    let kept = kept_brushes(&drafts, taken, art, budget);
    let mut left_out = 0;
    let mut made: Vec<Option<(Tool, Brush)>> = vec![];
    for (d, kept) in drafts.into_iter().zip(kept) {
        let tool = d.kind.tool();
        match kept.then(|| finished(d, art)).flatten() {
            Some(b) => made.push(Some((tool, b))),
            None => left_out += 1,
        }
    }
    let mut out = Vec::with_capacity(made.len());
    for (tool, name) in order.unwrap_or_default() {
        if let Some(slot) = made.iter_mut().find(|m| m.as_ref().is_some_and(|(t, b)| t == tool && &b.name == name))
            && let Some((_, b)) = slot.take()
        {
            out.push(b);
        }
    }
    out.extend(made.into_iter().flatten().map(|(_, b)| b));
    (out, left_out)
}

/// The note for brushes [`finish_brushes`] left out.
pub(super) fn left_out_note(n: usize) -> String {
    format!("brushes VectorCraft can't read yet were left out of the Brushes panel ({n})")
}

/// The notes that count brushes left out ([`left_out_note`]) or without some of their settings
/// ([`settings_unread`]).
const BRUSH_NOTES: &[fn(usize) -> String] = &[
    left_out_note,
    calligraphic_settings_unread_note,
    scatter_settings_unread_note,
    bristle_settings_unread_note,
    settings_unread_note,
    art_settings_unread_note,
    folds_unread_note,
    colors_unread_note,
];

/// Is `note` one of [`BRUSH_NOTES`]? One about a placed EPS file isn't: the document keeps that
/// file's bytes, its brushes among them, or, for one that an image variable binds, none of the file
/// but its preview, which has a note of its own.
pub(crate) fn is_brush_loss(note: &str) -> bool {
    let count = note.strip_suffix(')').and_then(|n| n.rsplit_once('(')).and_then(|(_, n)| n.parse::<usize>().ok());
    count.is_some_and(|n| BRUSH_NOTES.iter().any(|text| note == text(n)))
}

/// Is `n` a frame: an unnamed, unpainted rectangle with nothing of its own (shown, unlocked, at full
/// opacity in Normal, with no effects, note, mask or other settings), a path of one subpath whose
/// anchors, without handles, are its four corners in order around it: closed, with the first again
/// at the end or not, or open with the first again at the end?
fn unpainted_rectangle(n: &Node) -> bool {
    let NodeKind::Path { path, guide: false, clipping: false, .. } = &n.kind else { return false };
    let ([sp], Some(b)) = (path.subpaths.as_slice(), n.geometric_bounds()) else { return false };
    let corner = |p: kurbo::Point| (p.x == b.x0 || p.x == b.x1) && (p.y == b.y0 || p.y == b.y1);
    let mut corners: Vec<kurbo::Point> = vec![];
    for a in &sp.anchors {
        if !corners.contains(&a.p) {
            corners.push(a.p);
        }
    }
    let last_repeats = sp.anchors.len() == 5 && sp.anchors.first().map(|a| a.p) == sp.anchors.last().map(|a| a.p);
    // Each corner to the next goes along a side, not across: one coordinate stays.
    let sides = corners.len() == 4
        && (0..4).all(|i| match (corners.get(i), corners.get((i + 1) % 4)) {
            (Some(a), Some(b)) => (a.x == b.x) != (a.y == b.y),
            _ => false,
        });
    n.name.is_none()
        && n.extras().only_ports()
        && n.visible
        && !n.locked
        && n.opacity >= 1.0
        && n.blend == vectorcraft_color::BlendMode::Normal
        && !n.isolate
        && n.knockout == vectorcraft_doc::Knockout::Neutral
        && !n.knockout_shape
        && n.appearance.effects.is_empty()
        && n.appearance.items.iter().all(|i| i.paint().is_none())
        && ((sp.closed && sp.anchors.len() == 4) || last_repeats)
        && sides
        && b.width() > 0.0
        && b.height() > 0.0
        && sp.anchors.iter().all(|a| a.h_in == a.p && a.h_out == a.p && corner(a.p))
}

/// Brush art `art` without its frame: a group whose first object is an unpainted rectangle around
/// the rest, exactly (within 1/1000 pt), loses that rectangle, and a group without a look or state
/// of its own (hidden, locked, isolation, knockout, opacity, blend mode, name, appearance, or a mask,
/// note or other setting) that is left with one object is that object. A frame wider than the art
/// is kept.
pub(super) fn without_frame(art: Node) -> Node {
    let NodeKind::Group { children, clip: false } = &art.kind else { return art };
    let Some((first, rest)) = children.split_first() else { return art };
    let around = rest.iter().filter_map(|n| n.geometric_bounds()).reduce(|a, b| a.union(b));
    let exact = match (around, first.geometric_bounds()) {
        (Some(a), Some(f)) => [a.x0 - f.x0, a.y0 - f.y0, a.x1 - f.x1, a.y1 - f.y1].iter().all(|d| d.abs() <= 1e-3),
        _ => false,
    };
    if !exact || !unpainted_rectangle(first) {
        return art;
    }
    without_first(art)
}

/// The group `art` without its first object, or the one object left in it when the group has no look
/// or state of its own ([`without_frame`]).
fn without_first(art: Node) -> Node {
    let NodeKind::Group { children, .. } = &art.kind else { return art };
    let Some((_, rest)) = children.split_first() else { return art };
    let plain = art.opacity >= 1.0
        && art.visible
        && !art.locked
        && !art.isolate
        && art.knockout == vectorcraft_doc::Knockout::Neutral
        && !art.knockout_shape
        && art.blend == vectorcraft_color::BlendMode::Normal
        && art.name.is_none()
        && *art.extras() == vectorcraft_doc::NodeExtras::default()
        && art.appearance.effects.is_empty()
        && art.appearance.items.is_empty();
    if let ([only], true) = (rest, plain) {
        return Node::clone(only);
    }
    let mut out = art.clone();
    if let Some(c) = out.children_mut() {
        c.remove(0);
    }
    out
}

/// The plug-in name the objects of brushes of kind `kind` have, for writers.
pub fn plugin_name(kind: &BrushKind) -> &'static str {
    let tool = match kind {
        BrushKind::Calligraphic(_) => Tool::Calligraphic,
        BrushKind::Scatter(_) => Tool::Scatter,
        BrushKind::Art(_) => Tool::Art,
        BrushKind::Pattern(_) => Tool::Pattern,
        BrushKind::Bristle(_) => Tool::Bristle,
    };
    TOOLS.iter().find(|(_, t)| *t == tool).map_or("", |(n, _)| *n)
}

/// The plug-in name of the brush manager's order, for writers.
pub const MANAGER_NAME: &str = MANAGER;

/// A brush object as the reader reads it, for writers that check a brush before they write it.
#[derive(Clone, Debug)]
pub struct BrushRead {
    /// The brush the Brushes panel gets.
    pub brush: Brush,
    /// A path whose art style names the brush, at the brush's own settings, can open with the brush on
    /// its stroke: a Calligraphic brush, or an Art brush whose art an Art brush draws as the file
    /// does ([`art_bends`]) and whose settings VectorCraft draws as the file does ([`art_options`],
    /// with guides that leave art between them: [`guides_fit`]). For a brush in Tints and Shades or one
    /// whose settings need the look ([`needs_look`]) or that has strokes in it, [`BrushesRead::style_reads`] also counts
    /// what each path written with it takes to compare; nothing is collected here for a brush no path has.
    pub live: bool,
}

/// The brush named `name` whose object has the plug-in name `plugin` and the parameters `params`,
/// with `art` as the art its parameters name (as the reader reads that art), as the reader reads
/// it: `None` when the reader doesn't make a brush of it.
pub fn read_brush_object(plugin: &str, name: &str, params: &str, art: Option<&Node>) -> Option<BrushRead> {
    let draft = parse_tool_object(tool(plugin)?, name, params).ok()?;
    let mut sections = HashMap::new();
    if let (DraftKind::Scatter { art: section, .. } | DraftKind::Art { art: section, .. }, Some(a)) = (&draft.kind, art) {
        sections.insert(section.clone(), a.clone());
    }
    let drafts = [draft];
    let mut art = HashMap::new();
    note_art(&drafts, &sections, &mut art);
    let live = kept_noted(&drafts, &[], &art).first().copied().unwrap_or(false)
        && match &drafts[0].kind {
            DraftKind::Calligraphic(_) => true,
            DraftKind::Art { settings: Some(s), art: name, .. } => {
                art_options(s).is_some() && art.get(name).and_then(|a| a.length).is_some_and(|length| guides_fit(s, length))
            }
            _ => false,
        };
    let [draft] = drafts;
    let (mut brushes, _) = finish_brushes(vec![draft], &[], &sections, None);
    Some(BrushRead { brush: brushes.pop()?, live })
}

/// Which of the brush objects `brushes` (plug-in name, name, parameters, the art each names as the
/// reader reads it) the reader makes into brushes when one file holds them all: not one it can't read,
/// nor one past the art the reader copies into one file's brushes ([`kept`]).
pub fn brushes_kept(brushes: &[(&str, &str, &str, Option<&Node>)]) -> Vec<bool> {
    let mut drafts = vec![];
    let mut at = vec![];
    let mut sections = HashMap::new();
    for (i, (plugin, name, params, art)) in brushes.iter().enumerate() {
        let Some(d) = tool(plugin).and_then(|t| parse_tool_object(t, name, params).ok()) else { continue };
        if let (DraftKind::Scatter { art: s, .. } | DraftKind::Art { art: s, .. }, Some(a)) = (&d.kind, art) {
            sections.insert(s.clone(), (*a).clone());
        }
        drafts.push(d);
        at.push(i);
    }
    let mut out = vec![false; brushes.len()];
    for (i, k) in at.into_iter().zip(kept(&drafts, &sections)) {
        if let Some(slot) = out.get_mut(i) {
            *slot = k;
        }
    }
    out
}

/// What the reader spends on paths written with their brushes ([`BrushesRead::compared`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BrushWork {
    /// The work of comparing their colors, without that of collecting their art's.
    colors: usize,
    /// How many of them are checked against their looks, and the work of drawing those
    /// ([`ChecksLeft`]).
    paths: usize,
    drawn: usize,
}

impl BrushWork {
    /// This and `other`.
    pub fn plus(self, other: Self) -> Self {
        Self { colors: self.colors + other.colors, paths: self.paths + other.paths, drawn: self.drawn + other.drawn }
    }

    /// What this has past `other`.
    pub fn less(self, other: Self) -> Self {
        Self {
            colors: self.colors.saturating_sub(other.colors),
            paths: self.paths.saturating_sub(other.paths),
            drawn: self.drawn.saturating_sub(other.drawn),
        }
    }
}

/// Brush objects a writer writes, as the reader reads them together from one file, for checking
/// the art styles that name them ([`Self::style_reads`]).
pub struct BrushesRead {
    drafts: Vec<BrushDraft>,
    /// The brush a stroke that names a brush is drawn with, by name: the first one kept
    /// ([`kept`]), as an index in [`Self::drafts`].
    by_name: HashMap<String, usize>,
    /// The brushes' art, by section name.
    sections: HashMap<String, Node>,
    /// What [`note_art`] works out about [`Self::sections`].
    art: HashMap<String, BrushArt>,
    /// How much more work the reader may do comparing the colors of the paths written after those
    /// checked ([`written_look_comparisons`]).
    look_comparisons: usize,
    /// What the reader spends on the paths checked ([`Self::compare_back`]).
    compared: BrushWork,
    /// What the reader may still spend checking the paths written after those asked about.
    checks: ChecksLeft,
    /// How much more work may go into drawing paths to see what their checks take ([`as_drawn`]),
    /// counting the paths that turn out to take too much.
    drawing: usize,
    /// How many more of those paths may be drawn in pixels to see whether their checks can hold
    /// ([`super::envelope::compares`]).
    pixel_checks: usize,
}

impl BrushesRead {
    /// `brushes`: the brush objects written (plug-in name, name, parameters) and the art each names,
    /// as the reader reads it.
    pub fn new(brushes: &[(&str, &str, &str, Option<&Node>)]) -> Self {
        let mut drafts = vec![];
        let mut sections = HashMap::new();
        for (plugin, name, params, art) in brushes {
            let Some(d) = tool(plugin).and_then(|t| parse_tool_object(t, name, params).ok()) else { continue };
            if let (DraftKind::Scatter { art: s, .. } | DraftKind::Art { art: s, .. }, Some(a)) = (&d.kind, art) {
                sections.insert(s.clone(), (*a).clone());
            }
            drafts.push(d);
        }
        let mut art = HashMap::new();
        note_art(&drafts, &sections, &mut art);
        let mut by_name = HashMap::new();
        for (i, (d, k)) in drafts.iter().zip(kept_noted(&drafts, &[], &art)).enumerate() {
            if k {
                by_name.entry(d.name.clone()).or_insert(i);
            }
        }
        Self {
            drafts,
            by_name,
            sections,
            art,
            look_comparisons: written_look_comparisons(),
            compared: BrushWork::default(),
            checks: ChecksLeft::written(),
            drawing: 4 * max_draw_work().import,
            pixel_checks: 4 * MAX_BRUSH_CHECKS,
        }
    }

    /// What the reader spends on the paths checked so far.
    pub fn compared(&self) -> BrushWork {
        self.compared
    }

    /// Of the paths checked, those written take the work `compared` ([`Self::compared`]): the rest is
    /// left for others. The colors of a brush's art are collected once, so that work stays taken. So
    /// does the work of drawing the paths here ([`Self::drawing`], [`Self::pixel_checks`]).
    pub fn compare_back(&mut self, compared: BrushWork) {
        let back = self.compared.less(compared);
        self.look_comparisons += back.colors;
        self.checks.paths += back.paths;
        self.checks.work += back.drawn;
        self.compared = self.compared.less(back);
    }

    /// Check whether the reader gives each brushed stroke of art style `parsed` its brush and
    /// settings on `object`, a path or compound path of `parts` subpaths with the style's fills and
    /// strokes. `accepts` sees the settings the reader gives the strokes ([`own_settings`]), in
    /// style order, and can refuse them before any budget is spent. Returns `None` if `accepts`
    /// refuses, a Transform copies a brushed stroke, the style can't be read, or a brush is missing.
    /// A stroke in Tints and Shades needs comparison budget ([`shades_compare`]). A stroke that needs
    /// a check, on its own ([`drawn_apart`]) or for the style's effects ([`checks_effects`]), also
    /// fails if the check budget is spent ([`ChecksLeft`]), its settings are random, it is too thin to
    /// compare ([`super::envelope::compares`]), or its brush pieces change no comparison pixels when
    /// there is other paint. Asked once for each path written, and again for one taken out and written
    /// once more ([`Self::compare_back`]). The result says whether the reader refuses the live style
    /// for its outline-dependent effects without a check.
    pub fn style_reads(
        &mut self,
        parsed: &crate::import::ParsedStyle,
        parts: usize,
        object: &Node,
        accepts: impl FnOnce(&[Map<String, Value>]) -> bool,
    ) -> Option<bool> {
        use super::style::StyleItem;
        let st = &parsed.style;
        if !st.plain {
            return None;
        }
        let mut read = vec![];
        let (mut checked, mut random) = (false, false);
        for item in &st.items {
            let StyleItem::Stroke { brush: Some((name, settings)), profile, .. } = item else { continue };
            let draft = self.draft(name)?;
            let own = own_settings(draft, settings, &self.art)?;
            let shown = matches!(settings, PathBrush::Art(s) if needs_look(s));
            let apart = !own.is_empty() || profile.is_some() || shown || stroked(draft, &self.art);
            checked |= apart || checks_effects(&st.effects, matches!(settings, PathBrush::Art(_)));
            if let PathBrush::Calligraphic { settings: c, .. } = settings {
                random |= c.modes().iter().zip(c.variation).any(|(m, by)| *m == Variation::Random && by != 0.0);
            }
            read.push(own);
        }
        // The copies that a Transform makes of a brushed stroke aren't written live.
        if !accepts(&read) || (!read.is_empty() && super::envelope::copies_by(&st.effects) > 0) {
            return None;
        }
        // The random values follow from where the path is, and the reader moves the art to its first
        // artboard's corner: it would check the path at other values than its look has.
        let refused = refuses_outline_effects(&st.effects, checked);
        if checked && random {
            return None;
        }
        // What the reader spends on the path. It checks none that is written without its brushes, so
        // this comes off what it has only once the path is known to be written with them.
        let mut checks = self.checks;
        if checked && !refused {
            checks.paths = checks.paths.checked_sub(1)?;
            let most = max_draw_work().path;
            let room = checks.work.min(self.drawing).min(most - most / 16);
            let mut rest = room;
            // The look is written without the object's shadows, glows, feathers and blurs.
            let shown = reshaping_only(&object.appearance);
            let drawn = as_drawn(object, &shown, |name| self.draft(name), (&self.sections, &self.art), NodeId(2), &mut rest);
            self.drawing -= room - rest;
            checks.work -= room - rest;
            let mut drawn = drawn?;
            self.pixel_checks = self.pixel_checks.checked_sub(1)?;
            drawn.confirm_comparison(object.visible, NodeId(1))?;
        }
        let fills: Vec<&Paint> = st.items.iter().filter_map(|i| if let StyleItem::Fill(p) = i { Some(p) } else { None }).collect();
        let (mut left, mut compared) = (self.look_comparisons, 0usize);
        let shaded = st.items.iter().all(|item| {
            let StyleItem::Stroke { paint, brush: Some((name, PathBrush::Art(s))), .. } = item else { return true };
            let Some(DraftKind::Art { art, .. }) = self.draft(name).map(|d| &d.kind) else { return true };
            shades_compare(s, art, &self.sections, &self.art, (parts, paint, &fills), &mut left).inspect(|work| compared += work).is_some()
        });
        // The art's colors, collected once per section, are paid for whether the path is written so.
        self.look_comparisons = left;
        if !shaded {
            // It is written without its brushes, so the reader compares nothing for it.
            self.look_comparisons += compared;
            return None;
        }
        let spent = BrushWork { colors: compared, paths: self.checks.paths - checks.paths, drawn: self.checks.work - checks.work };
        self.compared = self.compared.plus(spent);
        self.checks = checks;
        Some(refused)
    }

    /// The brush a stroke that names `name` is drawn with.
    fn draft(&self, name: &str) -> Option<&BrushDraft> {
        self.by_name.get(name).and_then(|i| self.drafts.get(*i))
    }
}
