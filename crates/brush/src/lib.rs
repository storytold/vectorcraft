//! VectorCraft brushes: definitions (calligraphic, scatter, art, pattern, bristle), the default
//! library, and the geometry that turns a brushed stroke into filled art.
//!
//! Brush definitions live in the document under `Document::unknown["brushes"]` (a JSON array of
//! [`Brush`]). A document without that key uses the default library ([`defaults`]); the first
//! edit to the library materialises the full list into the document. What this version can't read
//! of the array stays in it when the library changes ([`store`], [`update_entry`]). Strokes refer to
//! brushes by name (`StrokeLayer::brush`).
//!
//! [`stroke_pieces`] is the single source of brush geometry: the renderer paints the pieces it
//! returns (caching them per node) and `object.expandBrush` inserts them as real objects.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod calli;
mod colorize;
mod defaults;
mod entries;
mod ink;
mod reach;
pub mod stored_art;
pub mod track;
mod type_boxes;
mod warp;
pub use entries::{MadeFrom, stored_names, update_entry, update_entry_with_copy};
pub use reach::{
    Room, draws_with_brush, edge_reach, instance_edge_reach, instance_reach, largest_copy, reach, reach_and_effects, reach_inside, reach_within,
    room, room_along,
};
pub use type_boxes::{is_sized_by_type, with_laid_out_type};
pub use warp::{
    art_brush_placeable, closed_pattern_corners, pattern_corner_placeable, pattern_side_placeable, scatter_art_width, scatter_art_width_in,
    strokes_bend,
};

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, Rect};
use serde::{Deserialize, Serialize};
use vectorcraft_color::{BlendMode, Paint};
use vectorcraft_doc::placed_document::brushed_strokes;
use vectorcraft_doc::swatches::walk_with_masks;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, LineCap, Node, NodeId, NodeKind, StrokeLayer, SymbolBoxes};

pub use colorize::{TileColors, art_colors, colorize, instance_art, stain, tint_node};
pub use defaults::defaults;
pub use ink::has_ink;
pub use serde_json;
pub use vectorcraft_doc::live::type_size;

/// Key of the brush library in `Document::unknown`.
pub const DOC_KEY: &str = "brushes";
/// Key of the current brush name (used by the Paintbrush tool) in `Document::unknown`.
pub const CURRENT_KEY: &str = "currentBrush";
/// Key of the aliases that brushes under another name take their random variation from in
/// `Document::unknown`.
pub const SEED_NAMES: &str = "brushSeedNames";
/// The field of a stored scatter or art brush that holds its art.
pub const ART_FIELD: &str = "art";
/// The fields of a stored pattern brush that hold the art of its tiles, in the order of
/// [`Brush::numbered_art`].
pub const TILE_FIELDS: [&str; 5] = ["side", "outer_corner", "inner_corner", "start", "end"];

/// A named brush.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Brush {
    pub name: String,
    #[serde(flatten)]
    pub kind: BrushKind,
}

// Brushes are few and long-lived; boxing the art-carrying variants buys nothing.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum BrushKind {
    Calligraphic(Calligraphic),
    Scatter(Scatter),
    Art(ArtBrush),
    Pattern(PatternBrush),
    Bristle(Bristle),
}

impl BrushKind {
    /// Can a stroke with this brush take its size from its width points
    /// (`StrokeLayer::brush_uses_width_profile`)?
    pub fn takes_width_profile(&self) -> bool {
        matches!(self, Self::Art(_) | Self::Pattern(_) | Self::Calligraphic(_))
    }

    pub fn label(&self) -> &'static str {
        match self {
            BrushKind::Calligraphic(_) => "Calligraphic",
            BrushKind::Scatter(_) => "Scatter",
            BrushKind::Art(_) => "Art",
            BrushKind::Pattern(_) => "Pattern",
            BrushKind::Bristle(_) => "Bristle",
        }
    }
    pub fn type_id(&self) -> &'static str {
        match self {
            BrushKind::Calligraphic(_) => "calligraphic",
            BrushKind::Scatter(_) => "scatter",
            BrushKind::Art(_) => "art",
            BrushKind::Pattern(_) => "pattern",
            BrushKind::Bristle(_) => "bristle",
        }
    }
    /// How the brush's art takes the stroke colour (Calligraphic and Bristle brushes paint with it).
    pub fn colorization(&self) -> Colorization {
        match self {
            BrushKind::Art(a) => a.colorization,
            BrushKind::Scatter(s) => s.colorization,
            BrushKind::Pattern(p) => p.colorization,
            BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => Colorization::None,
        }
    }
}

/// How brush art takes the stroke colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "method")]
pub enum Colorization {
    /// Keep the art's own colours.
    #[default]
    None,
    /// Black becomes the stroke colour, lighter colours become tints of it, white stays white.
    Tints,
    /// Black and white stay; mid tones become the stroke colour, darker ones shades of it.
    TintsAndShades,
    /// The key colour becomes the stroke colour; other colours rotate by the same hue offset.
    HueShift { key: vectorcraft_color::Color },
}

impl Colorization {
    pub const IDS: [&'static str; 4] = ["none", "tints", "tintsAndShades", "hueShift"];
    /// The name brush definitions use (`method`).
    pub fn id(&self) -> &'static str {
        match self {
            Colorization::None => "none",
            Colorization::Tints => "tints",
            Colorization::TintsAndShades => "tintsAndShades",
            Colorization::HueShift { .. } => "hueShift",
        }
    }
    /// The method named `id` (`key`: the key colour of Hue Shift).
    pub fn parse(id: &str, key: vectorcraft_color::Color) -> Option<Self> {
        Some(match id {
            "none" => Colorization::None,
            "tints" => Colorization::Tints,
            "tintsAndShades" => Colorization::TintsAndShades,
            "hueShift" => Colorization::HueShift { key },
            _ => return None,
        })
    }
}

/// Calligraphic brush: an elliptical nib swept along the path. Sizes are at 1 pt stroke weight
/// (the stroke weight scales the brush).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Calligraphic {
    /// Nib angle in degrees, counter-clockwise from horizontal.
    pub angle: f64,
    /// Minor/major axis ratio in percent (1..=100).
    pub roundness: f64,
    /// Nib diameter in points.
    pub size: f64,
    /// How far angle (°), roundness (%) and size (pt) vary each way, as [`Self::modes`] say.
    pub variation: [f64; 3],
    /// How angle, roundness and size vary. `None` (brushes saved before there were modes): Random
    /// where the variation is non-zero, else Fixed — see [`Calligraphic::modes`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modes: Option<[Variation; 3]>,
}

impl Default for Calligraphic {
    fn default() -> Self {
        Self { angle: 0.0, roundness: 100.0, size: 3.0, variation: [0.0; 3], modes: None }
    }
}

impl Calligraphic {
    /// Smallest drawn nib diameter at 1 pt stroke weight.
    pub const MIN_NIB_SIZE: f64 = 0.05;

    /// The ranges of angle (°), roundness (%) and size (pt), and the most each varies.
    pub const RANGES: [(f64, f64); 3] = [(-180.0, 180.0), (0.0, 100.0), (0.0, 1296.0)];
    pub const MAX_VARIATION: [f64; 3] = [180.0, 100.0, 1296.0];

    /// How angle, roundness and size vary.
    pub fn modes(&self) -> [Variation; 3] {
        self.modes.unwrap_or_else(|| self.variation.map(|v| if v != 0.0 { Variation::Random } else { Variation::Fixed }))
    }
    /// Does the pen's pressure change the nib?
    pub fn uses_pressure(&self) -> bool {
        self.modes().contains(&Variation::Pressure)
    }
    /// Does the pen (its pressure, tilt, bearing, rotation or wheel) change the nib?
    pub fn uses_pen(&self) -> bool {
        self.modes().iter().any(|m| m.follows_pen())
    }
    /// Does the pen recording change the drawn nib's size, roundness, or orientation?
    pub fn moved_by_recording(&self, stroke: &StrokeLayer) -> bool {
        let mid = vectorcraft_doc::PressureProfile::MID;
        // Compare the angle offset and the roundness and size after their drawing limits apply.
        let angle = |by: f64| by;
        let roundness = |by: f64| Self::moved(1, self.roundness, by).clamp(1.0, 100.0);
        let size = |by: f64| Self::moved(2, self.size, by).max(Self::MIN_NIB_SIZE);
        let values: [&dyn Fn(f64) -> f64; 3] = [&angle, &roundness, &size];
        let modes = self.modes();
        let changes = |i: usize| {
            let (mode, by, value) = (modes[i], self.variation[i], values[i]);
            // The reach is negative for tilt because a flat pen records 1.
            let (samples, middle, reach) = match mode {
                Variation::Fixed | Variation::Random => return false,
                Variation::Pressure => (stroke.pressure.as_ref().map(|p| &p.points), mid, mid),
                Variation::Tilt => (stroke.tilt.as_ref().map(|p| &p.points), mid, -mid),
                Variation::StylusWheel => (stroke.wheel.as_ref().map(|p| &p.points), mid, mid),
                Variation::Bearing => (stroke.bearing.as_ref().map(|p| &p.points), 0.0, 180.0),
                Variation::Rotation => (stroke.rotation.as_ref().map(|p| &p.points), 0.0, 180.0),
            };
            let turns = matches!(mode, Variation::Bearing | Variation::Rotation);
            let moves = |share: f64| {
                let moved = (value(share * by) - value(0.0)).abs();
                moved > 1e-6 || moved.is_nan()
            };
            let Some(samples) = samples else { return false };
            let normalized = |v: f64| if v.is_finite() { craft_geom::normalize_deg(v) } else { 0.0 };
            let sample_moves = samples.iter().any(|&(_, v)| {
                let v = if turns { normalized(v) } else { v };
                moves((v - middle) / reach)
            });
            // An interval that wraps visits both ends of the variation.
            sample_moves
                || (turns
                    && (moves(1.0) || moves(-1.0))
                    && samples.windows(2).any(|pair| {
                        let (a, b) = (pair[0].1, pair[1].1);
                        let (lo, hi) = (a.min(b), a.max(b));
                        a.is_finite() && b.is_finite() && (hi - lo >= 360.0 || normalized(lo) > normalized(hi))
                    }))
        };
        // A nib that stays circular looks the same at every angle.
        let can_be_elliptical = roundness(0.0) != 100.0 || (modes[1] == Variation::Random && self.variation[1] != 0.0);
        changes(1) || changes(2) || (can_be_elliptical && changes(0))
    }
    /// Value `i` (0 angle, 1 roundness, 2 size) moved by `by`: the angle turns round past ±180°,
    /// roundness and size stay within their [`Self::RANGES`]. A result that is not a number is
    /// `value`, kept within its range.
    pub fn moved(i: usize, value: f64, by: f64) -> f64 {
        let (lo, hi) = Self::RANGES.get(i).copied().unwrap_or((f64::MIN, f64::MAX));
        let x = value + by;
        if !x.is_finite() {
            value.clamp(lo, hi)
        } else if i == 0 {
            craft_geom::normalize_deg(x)
        } else {
            x.clamp(lo, hi)
        }
    }
}

/// How a Calligraphic brush's angle, roundness or size varies (Brush Options). Saved by name: new
/// modes are appended, never renamed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Variation {
    /// Always the value.
    #[default]
    Fixed,
    /// A random value within the variation either side, new for each stroke.
    Random,
    /// From the value less the variation at the lightest pen pressure to the value plus the
    /// variation at the heaviest.
    Pressure,
    /// From the value less the variation with the pen lying flat to the value plus the variation
    /// with it upright.
    Tilt,
    /// The value plus the variation times the pen's bearing over 180°: the bearing is which way the
    /// pen leans, counter-clockwise on the page from leaning to the right (0°) round to ±180°.
    Bearing,
    /// The value plus the variation times the pen barrel's rotation over 180°, counter-clockwise
    /// from where the pen reports 0° round to ±180°.
    Rotation,
    /// From the value less the variation with an airbrush pen's finger wheel at one end of its
    /// travel to the value plus the variation at the other (the value itself half way).
    StylusWheel,
}

impl Variation {
    pub const ALL: [Variation; 7] =
        [Variation::Fixed, Variation::Random, Variation::Pressure, Variation::Tilt, Variation::Bearing, Variation::Rotation, Variation::StylusWheel];
    /// The modes Brush Options offers for a value other than a size (a Calligraphic brush's Angle
    /// and Roundness, a Scatter brush's Spacing, Scatter and Rotation): all but
    /// [`Variation::StylusWheel`], which drives a Calligraphic or Scatter brush's Size and an Art
    /// brush's Width.
    pub const OTHER: [Variation; 6] =
        [Variation::Fixed, Variation::Random, Variation::Pressure, Variation::Tilt, Variation::Bearing, Variation::Rotation];
    /// The modes Brush Options offers for a size (`true`: [`Self::ALL`]) or another value
    /// ([`Self::OTHER`]).
    pub fn offered(size: bool) -> &'static [Variation] {
        if size { &Self::ALL } else { &Self::OTHER }
    }
    /// The name brush definitions use.
    pub fn id(self) -> &'static str {
        match self {
            Variation::Fixed => "fixed",
            Variation::Random => "random",
            Variation::Pressure => "pressure",
            Variation::Tilt => "tilt",
            Variation::Bearing => "bearing",
            Variation::Rotation => "rotation",
            Variation::StylusWheel => "stylusWheel",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Variation::Fixed => "Fixed",
            Variation::Random => "Random",
            Variation::Pressure => "Pressure",
            Variation::Tilt => "Tilt",
            Variation::Bearing => "Bearing",
            Variation::Rotation => "Rotation",
            Variation::StylusWheel => "Stylus Wheel",
        }
    }
    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.id() == id)
    }
    /// Does the value follow something the pen records along a stroke (Pressure, Tilt, Bearing,
    /// Rotation, Stylus Wheel)?
    pub fn follows_pen(self) -> bool {
        matches!(self, Variation::Pressure | Variation::Tilt | Variation::Bearing | Variation::Rotation | Variation::StylusWheel)
    }
}

/// What the pen recorded at one point of a stroke, each as the 0..1 that [`Variation`]'s pen modes
/// read: 0 gives the value less the variation (a Scatter brush's first value), 1 the value plus it
/// (the second value), and ½ the value itself, as a stroke without that recording does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PenAt {
    /// The pressure, lightest 0.
    pressure: f64,
    /// 1 upright, 0 lying flat.
    tilt: f64,
    /// ½ plus the bearing over 360°.
    bearing: f64,
    /// ½ plus the counter-clockwise barrel rotation over 360°.
    rotation: f64,
    /// Where the airbrush finger wheel was set, 0 at one end of its travel to 1 at the other.
    wheel: f64,
}

impl PenAt {
    /// Every input at `c`.
    pub(crate) fn uniform(c: f64) -> Self {
        Self { pressure: c, tilt: c, bearing: c, rotation: c, wheel: c }
    }
    /// What `stroke` recorded at `f` (the fraction of its path's length).
    pub(crate) fn of(stroke: &StrokeLayer, f: f64) -> Self {
        let mid = vectorcraft_doc::PressureProfile::MID;
        let turn = |p: Option<&vectorcraft_doc::AngleProfile>| 0.5 + p.map_or(0.0, |p| p.at(f)) / 360.0;
        Self {
            pressure: stroke.pressure.as_ref().map_or(mid, |p| p.at(f)),
            tilt: 1.0 - stroke.tilt.as_ref().map_or(mid, |p| p.at(f)),
            bearing: turn(stroke.bearing.as_ref()),
            rotation: turn(stroke.rotation.as_ref()),
            wheel: stroke.wheel.as_ref().map_or(mid, |p| p.at(f)),
        }
    }
    /// The 0..1 a value on `mode` takes, or `None` for a mode that doesn't follow the pen.
    pub(crate) fn control(&self, mode: Variation) -> Option<f64> {
        let c = match mode {
            Variation::Fixed | Variation::Random => return None,
            Variation::Pressure => self.pressure,
            Variation::Tilt => self.tilt,
            Variation::Bearing => self.bearing,
            Variation::Rotation => self.rotation,
            Variation::StylusWheel => self.wheel,
        };
        Some(if c.is_finite() { c.clamp(0.0, 1.0) } else { 0.5 })
    }
}

/// Scatter brush: copies of the art along the path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scatter {
    pub art: Node,
    /// Size range in percent of the art.
    pub size: (f64, f64),
    /// Spacing range in percent of the (scaled) art width, its strokes included.
    pub spacing: (f64, f64),
    /// Perpendicular offset range in percent of the (scaled) art height.
    pub scatter: (f64, f64),
    /// Rotation range in degrees.
    pub rotation: (f64, f64),
    /// Rotation relative to the path direction (else to the page).
    pub rotation_relative_to_path: bool,
    pub colorization: Colorization,
    /// Hue jitter in degrees, 0 to 180: each copy turns the hue of the solid colors it draws, after
    /// the colorization, by its own amount between −`hue_jitter` and `hue_jitter`. The stroke's
    /// path and the brush name fix the amounts, so a stroke draws the same colors every time.
    /// 0 (brushes saved before there was hue jitter) leaves the colors as they are.
    #[serde(skip_serializing_if = "is_zero")]
    pub hue_jitter: f64,
    /// Saturation jitter in percent, 0 to 100: each copy moves the saturation of the solid colors it
    /// draws, after the colorization and the hue jitter, by its own amount between
    /// −`saturation_jitter` and `saturation_jitter` percentage points, keeping their hue and
    /// brightness. The stroke's path and the brush name fix the amounts, so a stroke draws the same
    /// colors every time. 0 (brushes saved before there was saturation jitter) leaves the colors as
    /// they are.
    #[serde(skip_serializing_if = "is_zero")]
    pub saturation_jitter: f64,
    /// Brightness jitter in percent, 0 to 100: each copy moves the brightness of the solid colors
    /// it draws, after the colorization and the hue and saturation jitter, by its own amount
    /// between −`brightness_jitter` and `brightness_jitter` percentage points, keeping their hue
    /// and saturation. White, black and grays move too. The stroke's path and the brush name fix
    /// the amounts, so a stroke draws the same colors every time. 0 (brushes saved before there
    /// was brightness jitter) leaves the colors as they are.
    #[serde(skip_serializing_if = "is_zero")]
    pub brightness_jitter: f64,
    /// How size, spacing, scatter and rotation vary between their two values: Fixed takes the
    /// first, Random any value between them, Pressure the first at the lightest pen pressure and
    /// the second at the heaviest, Tilt the first with the pen lying flat and the second upright,
    /// Bearing and Rotation the first at −180° and the second at 180° (half way at 0°), and Stylus
    /// Wheel (the size's only) the first at one end of an airbrush pen's finger wheel and the
    /// second at the other. `None` (brushes saved before there were modes): Random where the two
    /// differ, else Fixed (see [`Scatter::modes`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modes: Option<[Variation; 4]>,
}

impl Default for Scatter {
    fn default() -> Self {
        Self {
            art: defaults::dot_art(),
            size: (100.0, 100.0),
            spacing: (100.0, 100.0),
            scatter: (0.0, 0.0),
            rotation: (0.0, 0.0),
            rotation_relative_to_path: false,
            colorization: Colorization::None,
            hue_jitter: 0.0,
            saturation_jitter: 0.0,
            brightness_jitter: 0.0,
            modes: None,
        }
    }
}

impl Scatter {
    /// The ranges of size (%), spacing (%), scatter (%) and rotation (°).
    pub const RANGES: [(f64, f64); 4] = [(1.0, 10000.0), (1.0, 10000.0), (-1000.0, 1000.0), (-180.0, 180.0)];
    /// The range of [`Scatter::hue_jitter`] (°).
    pub const HUE_JITTER_RANGE: (f64, f64) = (0.0, 180.0);
    /// The range of [`Scatter::saturation_jitter`] (%).
    pub const SATURATION_JITTER_RANGE: (f64, f64) = (0.0, 100.0);
    /// The range of [`Scatter::brightness_jitter`] (%).
    pub const BRIGHTNESS_JITTER_RANGE: (f64, f64) = (0.0, 100.0);

    /// Size, spacing, scatter and rotation, each as its (first, second) values.
    pub fn values(&self) -> [(f64, f64); 4] {
        [self.size, self.spacing, self.scatter, self.rotation]
    }
    /// How size, spacing, scatter and rotation vary.
    pub fn modes(&self) -> [Variation; 4] {
        self.modes.unwrap_or_else(|| self.values().map(|(a, b)| if a != b { Variation::Random } else { Variation::Fixed }))
    }
}

/// Direction the art runs in the brush definition.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    #[default]
    LeftToRight,
    RightToLeft,
    TopToBottom,
    BottomToTop,
}

/// How art brush art is scaled along the path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "mode")]
pub enum ArtScale {
    /// Keep the art's proportions (length follows the path; width scales with it, times the
    /// stroke weight and the brush width).
    Proportional,
    /// Stretch the art to the path length.
    #[default]
    Stretch,
    /// Keep the ends outside the guides at their size and stretch the middle.
    /// `start`/`end` are fractions (0..1) of the art length.
    BetweenGuides { start: f64, end: f64 },
}

/// Art brush: one copy of the art stretched along the whole path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArtBrush {
    pub art: Node,
    pub direction: Direction,
    pub scale: ArtScale,
    /// Width in percent.
    pub width: f64,
    /// How the width varies along a stroke: `None` (Fixed) always `width`; a mode that follows the
    /// pen goes from `width` to [`Self::width_max`] over the ranges [`Variation`] gives: Pressure
    /// from the lightest pressure to the heaviest, Tilt from the pen lying flat to upright, Bearing
    /// and Rotation from −180° to 180° (half way at 0°), Stylus Wheel from one end of an airbrush
    /// pen's finger wheel to the other.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width_mode: Option<Variation>,
    /// The second width (%) of a mode that follows the pen: at the heaviest pressure, upright, at
    /// 180° or at the wheel's far end (`width` without one).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width_max: Option<f64>,
    pub flip_along: bool,
    pub flip_across: bool,
    /// When true, art is placed on each run between sharp corners so folds do not overlap.
    pub overlap: bool,
    pub colorization: Colorization,
}

impl ArtBrush {
    /// The range of the width (%).
    pub const WIDTH_RANGE: (f64, f64) = (1.0, 1000.0);

    /// The widths (%) where the pen reads 0 and 1 for the width's mode (the lightest and the
    /// heaviest pressure, for Pressure): `width` for both unless the width follows the pen.
    pub fn width_range(&self) -> (f64, f64) {
        match self.width_mode {
            Some(m) if m.follows_pen() => (self.width, self.width_max.unwrap_or(self.width)),
            _ => (self.width, self.width),
        }
    }

    /// The base width (%) without pen samples, before applying any active width profile.
    pub fn unrecorded_width(&self, stroke: &StrokeLayer) -> f64 {
        if warp::active_profile(stroke).is_some() {
            return self.width;
        }
        let (light, heavy) = self.width_range();
        (light + heavy) / 2.0
    }

    /// Does the pen recording of `stroke` change the drawn width? A stroke without one is drawn half
    /// way between the two widths, and one that follows its width profile doesn't read the recording.
    pub fn moved_by_recording(&self, stroke: &StrokeLayer) -> bool {
        let (light, heavy) = self.width_range();
        let Some(mode) = self.width_mode.filter(|_| warp::active_profile(stroke).is_none()) else { return false };
        // A round nib as wide as the art moves with the same samples.
        let nib = Calligraphic {
            angle: 0.0,
            roundness: 100.0,
            size: (light + heavy) / 2.0,
            variation: [0.0, 0.0, (heavy - light).abs() / 2.0],
            modes: Some([Variation::Fixed, Variation::Fixed, mode]),
        };
        nib.moved_by_recording(stroke)
    }
}

impl Default for ArtBrush {
    fn default() -> Self {
        Self {
            art: defaults::taper_art(),
            direction: Direction::LeftToRight,
            scale: ArtScale::Stretch,
            width: 100.0,
            width_mode: None,
            width_max: None,
            flip_along: false,
            flip_across: false,
            overlap: false,
            colorization: Colorization::Tints,
        }
    }
}

/// How pattern tiles fit the path length.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PatternFit {
    /// Stretch tiles so a whole number fits.
    #[default]
    Stretch,
    /// Keep tile size and add space between tiles.
    AddSpace,
    /// Keep tile size; the path is approximated (tiles may overrun slightly).
    Approximate,
}

/// What a pattern brush draws at a kind of corner it has no corner art for: no tile, or a tile
/// made from the side tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CornerSource {
    /// No corner tile: the side tiles run up to the corner.
    None,
    /// One side tile stretched around the corner and centered on it.
    AutoCentered,
    /// A side tile on each side reaching into the corner, stretched so the two meet on the
    /// corner's diagonal.
    AutoBetween,
    /// A side tile on each side cut on the corner's diagonal, the two meeting like a mitered frame.
    AutoSliced,
    /// A side tile on each side running past the corner, the two overlapping there.
    AutoOverlap,
}

impl CornerSource {
    pub const ALL: [CornerSource; 5] =
        [CornerSource::None, CornerSource::AutoCentered, CornerSource::AutoBetween, CornerSource::AutoSliced, CornerSource::AutoOverlap];

    /// The id in a brush definition and in `brush.options` params.
    pub fn id(self) -> &'static str {
        match self {
            CornerSource::None => "none",
            CornerSource::AutoCentered => "autoCentered",
            CornerSource::AutoBetween => "autoBetween",
            CornerSource::AutoSliced => "autoSliced",
            CornerSource::AutoOverlap => "autoOverlap",
        }
    }

    pub fn parse(s: &str) -> Option<CornerSource> {
        CornerSource::ALL.into_iter().find(|a| a.id() == s)
    }
}

/// Pattern brush: tiles repeated along the path, with corner and end tiles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PatternBrush {
    pub side: Node,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_frame: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_swatch: Option<String>,
    /// Art for the corners where the path turns towards the side tile's top (`-y`); `inner_corner`
    /// is the art for the corners where it turns the other way. Both are drawn as the corner that
    /// joins a side tile on its right to one below it, and each corner tile is turned so that
    /// those two arms meet the sides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outer_corner: Option<Node>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outer_corner_frame: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outer_corner_swatch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inner_corner: Option<Node>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inner_corner_frame: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inner_corner_swatch: Option<String>,
    /// What the outer corners take when there is no `outer_corner` art. Without art or a source,
    /// they take the `inner_corner` art.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outer_source: Option<CornerSource>,
    /// What the inner corners take when there is no `inner_corner` art. Without art or a source,
    /// they take the `outer_corner` art.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inner_source: Option<CornerSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<Node>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_frame: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_swatch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<Node>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_frame: Option<Rect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_swatch: Option<String>,
    /// Scale in percent.
    pub scale: f64,
    /// How the scale varies along a stroke: `None` (Fixed) always `scale`; a mode that follows the
    /// pen goes from `scale` to [`Self::scale_max`] over the ranges [`Variation`] gives, as an Art
    /// brush's width does ([`ArtBrush::width_mode`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_mode: Option<Variation>,
    /// The second scale (%) of a mode that follows the pen: at the heaviest pressure, upright, at
    /// 180° or at the wheel's far end (`scale` without one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_max: Option<f64>,
    /// Space between tiles in percent of the tile width.
    pub spacing: f64,
    pub fit: PatternFit,
    pub flip_along: bool,
    pub flip_across: bool,
    pub colorization: Colorization,
}

impl PatternBrush {
    /// The ranges of the scale and of the spacing (%).
    pub const SCALE_RANGE: (f64, f64) = (1.0, 10000.0);
    pub const SPACING_RANGE: (f64, f64) = (0.0, 10000.0);

    /// The scales (%) where the pen reads 0 and 1 for the scale's mode (the lightest and the
    /// heaviest pressure, for Pressure): `scale` for both unless the scale follows the pen.
    pub fn scale_range(&self) -> (f64, f64) {
        match self.scale_mode {
            Some(m) if m.follows_pen() => (self.scale, self.scale_max.unwrap_or(self.scale)),
            _ => (self.scale, self.scale),
        }
    }
}

impl Default for PatternBrush {
    fn default() -> Self {
        Self {
            side: defaults::stitch_tile(),
            side_frame: None,
            side_swatch: None,
            outer_corner: None,
            outer_corner_frame: None,
            outer_corner_swatch: None,
            inner_corner: None,
            inner_corner_frame: None,
            inner_corner_swatch: None,
            outer_source: None,
            inner_source: None,
            start: None,
            start_frame: None,
            start_swatch: None,
            end: None,
            end_frame: None,
            end_swatch: None,
            scale: 100.0,
            scale_mode: None,
            scale_max: None,
            spacing: 0.0,
            fit: PatternFit::Stretch,
            flip_along: false,
            flip_across: false,
            colorization: Colorization::Tints,
        }
    }
}

/// Bristle tip shapes (names only affect the strand distribution here).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BristleShape {
    #[default]
    RoundPoint,
    FlatPoint,
    RoundBlunt,
    FlatBlunt,
    RoundCurve,
    FlatCurve,
    RoundAngle,
    FlatAngle,
    RoundFan,
    FlatFan,
}

/// Bristle brush, approximated by several thin, semi-transparent calligraphic strands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bristle {
    pub shape: BristleShape,
    /// Brush size in points.
    pub size: f64,
    /// Bristle length in percent (25..300) — longer bristles start/end more raggedly.
    pub length: f64,
    /// Density in percent (1..100) — number of strands.
    pub density: f64,
    /// Thickness in percent (1..100) — strand width.
    pub thickness: f64,
    /// Paint opacity in percent (1..100).
    pub opacity: f64,
    /// Stiffness in percent (1..100) — how straight strands follow the path.
    pub stiffness: f64,
}

impl Bristle {
    /// The ranges of the size (pt), the bristle length (%) and the other percentages.
    pub const SIZE_RANGE: (f64, f64) = (0.1, 1296.0);
    pub const LENGTH_RANGE: (f64, f64) = (25.0, 300.0);
    pub const PERCENT_RANGE: (f64, f64) = (1.0, 100.0);
    /// The most characters `brush.new` and `brush.options` take for a new bristle brush name.
    pub const MAX_NAME_CHARS: usize = 31;
}

impl Default for Bristle {
    fn default() -> Self {
        Self { shape: BristleShape::RoundPoint, size: 6.0, length: 100.0, density: 50.0, thickness: 40.0, opacity: 75.0, stiffness: 50.0 }
    }
}

// ---------- validation ----------

/// `v` within `(lo, hi)`; `fallback` (kept within too) when it isn't a number.
fn within(v: f64, (lo, hi): (f64, f64), fallback: f64) -> f64 {
    if v.is_finite() { v.clamp(lo, hi) } else { fallback.clamp(lo, hi) }
}

fn within_pair((a, b): (f64, f64), range: (f64, f64), fallback: f64) -> (f64, f64) {
    (within(a, range, fallback), within(b, range, fallback))
}

fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn valid_tile_frame(frame: Rect) -> bool {
    [frame.x0, frame.y0, frame.x1, frame.y1].into_iter().all(f64::is_finite)
        && frame.width().is_finite()
        && frame.height().is_finite()
        && frame.width() > 1e-9
        && frame.height() > 1e-9
}

impl Colorization {
    /// A Hue Shift key colour that isn't a colour (components out of reach) becomes black.
    fn sanitize(&mut self) {
        if let Colorization::HueShift { key } = self
            && !key.to_rgb().iter().all(|c| c.is_finite())
        {
            *key = vectorcraft_color::Color::BLACK;
        }
    }
}

/// The numbers of the corner tiles of a Pattern brush in [`Brush::numbered_art`].
const CORNER_TILES: std::ops::RangeInclusive<usize> = 1..=2;

impl Brush {
    /// Whether drawing this kind of brush uses a seed derived from its name.
    pub fn varies_by_name(&self) -> bool {
        match &self.kind {
            BrushKind::Calligraphic(_) | BrushKind::Scatter(_) | BrushKind::Bristle(_) => true,
            BrushKind::Art(_) | BrushKind::Pattern(_) => false,
        }
    }

    /// The art the brush is made of: a scatter or art brush's art, a pattern brush's tiles.
    pub fn art(&self) -> Vec<&Node> {
        match &self.kind {
            BrushKind::Scatter(s) => vec![&s.art],
            BrushKind::Art(a) => vec![&a.art],
            BrushKind::Pattern(p) => {
                std::iter::once(&p.side).chain([&p.outer_corner, &p.inner_corner, &p.start, &p.end].into_iter().flatten()).collect()
            }
            BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => vec![],
        }
    }

    /// Returns the brush art with the tile numbers used by [`Self::drawn_art`].
    pub fn numbered_art(&self) -> Vec<(usize, &Node)> {
        if let BrushKind::Pattern(p) = &self.kind {
            let tiles = [Some(&p.side), p.outer_corner.as_ref(), p.inner_corner.as_ref(), p.start.as_ref(), p.end.as_ref()];
            tiles.into_iter().enumerate().filter_map(|(i, tile)| Some((i, tile?))).collect()
        } else {
            self.art().into_iter().enumerate().collect()
        }
    }

    /// Returns the numbered brush tiles that `stroke` of `n` can draw. `path` supplies the outline when the
    /// stroke's path is drawn as stored. A path without a length uses no tiles. Of a Pattern brush, closed
    /// paths use no start or end tiles, and paths without corners use no corner tiles. A tile counts even
    /// when the path is too short for it. All tiles count when no path is supplied, the stroke follows a
    /// mounted path, or the object or stroke has visible effects. A brush does not draw the dashes of its
    /// stroke.
    pub fn drawn_art(&self, n: &Node, stroke: &StrokeLayer, path: impl FnOnce() -> Option<BezPath>) -> Vec<(usize, &Node)> {
        let tiles = self.numbered_art();
        if tiles.is_empty() || !follows_own_path(n, stroke) {
            return tiles;
        }
        let Some(path) = path() else { return tiles };
        match &self.kind {
            BrushKind::Pattern(p) => {
                let drawn = warp::drawn_pattern_tiles(p, &path_in_file(stroke, &path));
                tiles.into_iter().filter(|(i, _)| drawn[*i]).collect()
            }
            _ if has_length(&path) => tiles,
            _ => vec![],
        }
    }

    /// Returns what strokes place or bend of `art`, tile `number` of the brush ([`Self::numbered_art`]), as
    /// [`Self::shown_art`] describes it. `None` when nothing of the tile is drawn.
    fn placed_art(&self, number: usize, art: &Node) -> Option<Node> {
        let bent = match &self.kind {
            BrushKind::Scatter(_) => false,
            BrushKind::Pattern(_) => !CORNER_TILES.contains(&number),
            _ => true,
        };
        if bent { warp::tile_art(art) } else { Some(art.clone()) }
    }

    /// Returns `art`, tile `number` of the brush ([`Self::numbered_art`]), as the strokes of `doc` draw it
    /// before placement. The art of a Scatter brush and the corner tiles of a Pattern brush are drawn as they
    /// are. Other tiles are bent along the stroke, which draws their paths with their opacity masks and
    /// leaves out type, images and symbol instances outside those masks. All brushes leave out instances and
    /// pattern paints that draw a brushed stroke ([`draws_brushed`], whose answers for `doc` go to `known`).
    /// They draw the brushed strokes in their art as plain strokes.
    /// Returns `None` when the tile itself is left out: it is at no opacity, none of it is bent along the
    /// stroke, or it is an instance that draws a brushed stroke. A group stays when all its members are such
    /// instances. No tile is drawn when the art of an Art brush or the side tile of a Pattern brush has no
    /// extent along the stroke, or the repeat frame of that side tile has no area. Another tile of a Pattern
    /// brush is left out by itself for the same reasons.
    pub fn shown_art(&self, doc: &Document, (number, art): (usize, &Node), known: &mut Known) -> Option<Node> {
        let placeable = match &self.kind {
            BrushKind::Art(a) => warp::art_brush_placeable(a),
            BrushKind::Pattern(p) => warp::pattern_side_placeable(p) && warp::pattern_tile_placeable(p, number),
            _ => true,
        };
        if !placeable || art.opacity <= 0.0 {
            return None;
        }
        let mut shown = vec![self.placed_art(number, art)?];
        leave_out_brushed(doc, &mut shown, known);
        let mut shown = shown.pop()?;
        colorize::strip_brushes(&mut shown);
        Some(shown)
    }

    /// [`Self::art`], each with the field of the brush's stored entry that holds it.
    pub fn art_fields(&self) -> Vec<(&'static str, &Node)> {
        let pattern = matches!(self.kind, BrushKind::Pattern(_));
        self.numbered_art().into_iter().map(|(tile, art)| (if pattern { TILE_FIELDS[tile] } else { ART_FIELD }, art)).collect()
    }

    /// The fields ([`Self::art_fields`]) where this brush has other art than `was`, or art that `was` doesn't
    /// have.
    pub fn new_art(&self, was: &Brush) -> Vec<&'static str> {
        let had = was.art_fields();
        self.art_fields().into_iter().filter(|art| !had.contains(art)).map(|(field, _)| field).collect()
    }

    /// Does the brush draw art of its own, which a stroke painted with a gradient or a pattern
    /// leaves in its own colors? Calligraphic and Bristle brushes draw with the stroke's paint.
    pub fn has_art(&self) -> bool {
        !self.art().is_empty()
    }

    /// Whether the marks of this brush decide how an overprinting `stroke` of `n` prints whose paint is a white that
    /// Discard White Overprint knocks out (`discards_white`): whether the art that the stroke can draw
    /// ([`Self::drawn_art`], [`drawn_tile`], or its copies as [`Self::copies_have_ink`] tells) has ink in the colors the
    /// stroke gives it ([`has_ink`]). Each paint of the art then overprints or knocks out by itself. A brush that draws in
    /// the paint of the stroke, or only such whites, knocks out with the stroke.
    pub fn marks_overprint(&self, doc: &Document, n: &Node, stroke: &StrokeLayer, discards_white: &mut dyn FnMut(&Paint) -> bool) -> bool {
        if let Some(inked) = self.copies_have_ink(doc, n, stroke, discards_white) {
            return inked;
        }
        let colors = TileColors::of(self, stroke);
        self.drawn_art(n, stroke, || n.stroke_path()).into_iter().filter_map(|(_, tile)| drawn_tile(doc, tile)).any(|mut tile| {
            if let Some(colors) = &colors {
                colors.apply(&mut tile);
            }
            has_ink(doc, [&tile], discards_white)
        })
    }

    /// Whether the copies of its art that this brush draws for `stroke` along the path of `n` have ink ([`has_ink`]), for
    /// art where the size and the angle of a copy can change that: a blend with Specified Distance, also in a symbol, can
    /// have more or fewer steps in a copy than in its tile. Copies of more than 10,000 objects, anchors and bytes of type
    /// count as ink. `None` when the tiles have to tell: where no tile that the stroke can draw ([`Self::drawn_art`]) has
    /// such a blend, and where these copies have no ink but effects or a mounted path can give the stroke others.
    pub fn copies_have_ink(&self, doc: &Document, n: &Node, stroke: &StrokeLayer, discards_white: &mut dyn FnMut(&Paint) -> bool) -> Option<bool> {
        let mut spaced = ink::SpacedBlends::of(doc);
        let any_tile = self.art().into_iter().any(|tile| spaced.are_in(tile));
        if !any_tile || !self.drawn_art(n, stroke, || n.stroke_path()).into_iter().any(|(_, tile)| spaced.are_in(tile)) {
            return None;
        }
        let path = n.stroke_path()?;
        let mut left = ink::MAX_OBJECTS;
        let copies = without_counting_cuts(|| stroke_pieces_within(doc, self, &path, stroke, &mut left));
        let inked = left == 0 || has_ink(doc, &copies, discards_white);
        (inked || follows_own_path(n, stroke)).then_some(inked)
    }

    /// What the brush draws of its own art for `stroke`: its pieces along `path`, taken off `left`
    /// ([`stroke_pieces_within`]), or without a path the art they are made of. `None` for a brush
    /// without art of its own ([`Self::has_art`]).
    pub fn art_along(&self, doc: &Document, path: Option<&BezPath>, stroke: &StrokeLayer, left: &mut usize) -> Option<Vec<Node>> {
        self.has_art().then(|| match path {
            Some(path) => stroke_pieces_within(doc, self, path, stroke, left),
            None => self.art().into_iter().cloned().collect(),
        })
    }

    /// [`Brush::art`], to change (relink the resources it uses).
    pub fn art_mut(&mut self) -> Vec<&mut Node> {
        match &mut self.kind {
            BrushKind::Scatter(s) => vec![&mut s.art],
            BrushKind::Art(a) => vec![&mut a.art],
            BrushKind::Pattern(p) => std::iter::once(&mut p.side)
                .chain([&mut p.outer_corner, &mut p.inner_corner, &mut p.start, &mut p.end].into_iter().flatten())
                .collect(),
            BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => vec![],
        }
    }

    /// Gives the symbol sets in the brush's art ids of their own in `doc`, which is about to store the brush,
    /// with the Symbol Set Densities that `densities` holds under the ids they have
    /// ([`Document::with_own_symbol_sets`]).
    pub fn own_symbol_sets(&mut self, doc: &mut Document, densities: &std::collections::BTreeMap<NodeId, serde_json::Value>) {
        for art in self.art_mut() {
            if let Some(own) = doc.with_own_symbol_sets(art, densities) {
                *art = own;
            }
        }
    }

    /// The brush with an empty group for each piece of its art, and the pieces in the order of
    /// [`Brush::art_mut`], to compare apart.
    pub fn apart(&self) -> (Brush, Vec<Arc<Node>>) {
        let mut brush = self.clone();
        let art = brush.art_mut().into_iter().map(|art| Arc::new(std::mem::replace(art, Node::group(NodeId(0), vec![])))).collect();
        (brush, art)
    }

    /// The brush that `v` holds, its values as they are ([`Brush::from_json`] keeps them within their
    /// ranges). Outside this crate, use this instead of `serde_json::from_value`, for the reason
    /// [`Node::from_value`] gives.
    #[inline(never)]
    pub fn from_value(v: serde_json::Value) -> Result<Brush, serde_json::Error> {
        serde_json::from_value(v)
    }

    /// A brush definition from JSON (a stored library entry or a command's params), its values
    /// kept within their ranges ([`Brush::sanitize`]). A Hue Shift colorization without a `key`
    /// takes the color the art's fills and strokes use most (the first of [`art_colors`]), or
    /// black when they use no solid color. A brush keeps each clipping path first in its clip, so
    /// clipping marks on other members of its art come off ([`Node::tidy_clipping_marks`]).
    pub fn from_json(mut v: serde_json::Value) -> Result<Brush, serde_json::Error> {
        let keyless = v.get("colorization").is_some_and(|c| {
            c.get("method").and_then(serde_json::Value::as_str) == Some("hueShift") && c.get("key").is_none_or(serde_json::Value::is_null)
        });
        if keyless {
            // Read the art with the colorization field left out. The read below counts what the art loses.
            let mut plain = v.clone();
            if let Some(o) = plain.as_object_mut() {
                o.remove("colorization");
            }
            let (b, _) = vectorcraft_doc::lost::counting(|| Brush::from_value(plain));
            let b = b?;
            let key = art_colors(b.art()).first().copied().unwrap_or(vectorcraft_color::Color::BLACK);
            if let Some(c) = v.get_mut("colorization").and_then(serde_json::Value::as_object_mut) {
                c.insert("key".into(), serde_json::to_value(key)?);
            }
        }
        let mut b = Brush::from_value(v)?;
        b.sanitize();
        b.art_mut().into_iter().for_each(Node::tidy_clipping_marks);
        Ok(b)
    }

    /// Keep every value of the definition within its range (definitions come from files and
    /// commands, so they are untrusted): the brush's own numbers are clamped, non-numbers take the
    /// default, and the values of the type and graphs in its art are kept as a document keeps those
    /// of its other art ([`Node::keep_values_in_range`]).
    pub fn sanitize(&mut self) {
        self.keep_settings_in_range();
        for art in self.art_mut() {
            art.keep_values_in_range();
        }
    }

    /// [`Self::sanitize`] without the art, which stays shared with the brush this one was cloned
    /// from.
    fn keep_settings_in_range(&mut self) {
        match &mut self.kind {
            BrushKind::Calligraphic(c) => {
                let d = Calligraphic::default();
                let [angle, roundness, size] = Calligraphic::RANGES;
                c.angle = within(c.angle, angle, d.angle);
                c.roundness = within(c.roundness, roundness, d.roundness);
                c.size = within(c.size, size, d.size);
                for (v, max) in c.variation.iter_mut().zip(Calligraphic::MAX_VARIATION) {
                    *v = within(*v, (0.0, max), 0.0);
                }
            }
            BrushKind::Scatter(s) => {
                let d = Scatter::default();
                let [size, spacing, scatter, rotation] = Scatter::RANGES;
                s.size = within_pair(s.size, size, d.size.0);
                s.spacing = within_pair(s.spacing, spacing, d.spacing.0);
                s.scatter = within_pair(s.scatter, scatter, 0.0);
                s.rotation = within_pair(s.rotation, rotation, 0.0);
                s.hue_jitter = within(s.hue_jitter, Scatter::HUE_JITTER_RANGE, 0.0);
                s.saturation_jitter = within(s.saturation_jitter, Scatter::SATURATION_JITTER_RANGE, 0.0);
                s.brightness_jitter = within(s.brightness_jitter, Scatter::BRIGHTNESS_JITTER_RANGE, 0.0);
                s.colorization.sanitize();
            }
            BrushKind::Art(a) => {
                a.width = within(a.width, ArtBrush::WIDTH_RANGE, 100.0);
                // The width follows the pen (its pressure, tilt, bearing, rotation or wheel) or stays fixed.
                if !a.width_mode.is_some_and(Variation::follows_pen) {
                    a.width_mode = None;
                }
                a.width_max = a.width_max.map(|w| within(w, ArtBrush::WIDTH_RANGE, a.width));
                if let ArtScale::BetweenGuides { start, end } = &mut a.scale {
                    *start = within(*start, (0.0, 1.0), 0.0);
                    *end = within(*end, (0.0, 1.0), 1.0);
                }
                a.colorization.sanitize();
            }
            BrushKind::Pattern(p) => {
                p.scale = within(p.scale, PatternBrush::SCALE_RANGE, 100.0);
                // The scale follows the pen (its pressure, tilt, bearing, rotation or wheel) or stays fixed.
                if !p.scale_mode.is_some_and(Variation::follows_pen) {
                    p.scale_mode = None;
                }
                p.scale_max = p.scale_max.map(|s| within(s, PatternBrush::SCALE_RANGE, p.scale));
                p.spacing = within(p.spacing, PatternBrush::SPACING_RANGE, 0.0);
                for frame in [&mut p.side_frame, &mut p.outer_corner_frame, &mut p.inner_corner_frame, &mut p.start_frame, &mut p.end_frame] {
                    if frame.is_some_and(|f| !valid_tile_frame(f)) {
                        *frame = None;
                    }
                }
                p.colorization.sanitize();
            }
            BrushKind::Bristle(b) => {
                let d = Bristle::default();
                b.size = within(b.size, Bristle::SIZE_RANGE, d.size);
                b.length = within(b.length, Bristle::LENGTH_RANGE, d.length);
                for (v, fallback) in
                    [(&mut b.density, d.density), (&mut b.thickness, d.thickness), (&mut b.opacity, d.opacity), (&mut b.stiffness, d.stiffness)]
                {
                    *v = within(*v, Bristle::PERCENT_RANGE, fallback);
                }
            }
        }
    }
}

// ---------- stroke options ----------

/// The Scatter brush fields a stroke can set for itself ([`BrushKind::stroke_option_keys`]).
#[derive(Serialize, Deserialize)]
struct ScatterOptions {
    size: (f64, f64),
    spacing: (f64, f64),
    scatter: (f64, f64),
    rotation: (f64, f64),
    modes: Option<[Variation; 4]>,
    rotation_relative_to_path: bool,
    colorization: Colorization,
    hue_jitter: f64,
    saturation_jitter: f64,
    brightness_jitter: f64,
}

/// The Art brush fields a stroke can set for itself.
#[derive(Serialize, Deserialize)]
struct ArtOptions {
    width: f64,
    width_mode: Option<Variation>,
    width_max: Option<f64>,
    flip_along: bool,
    flip_across: bool,
    overlap: bool,
    colorization: Colorization,
    /// The field [`ART_SCALE`].
    art_scale: ArtScale,
}

/// The field of [`StrokeLayer::brush_options`] that holds a scale of an Art brush stroke's own, guides
/// included ([`ArtBrush::scale`]): a path of a `.ai` file can have one that isn't its brush's. It isn't
/// among [`BrushKind::stroke_option_keys`]: Options of Selected Object keeps it and doesn't set it. A
/// Pattern brush's `scale` is another field, a percentage.
pub const ART_SCALE: &str = "art_scale";

/// The Pattern brush fields a stroke can set for itself.
#[derive(Serialize, Deserialize)]
struct PatternOptions {
    scale: f64,
    scale_mode: Option<Variation>,
    scale_max: Option<f64>,
    spacing: f64,
    fit: PatternFit,
    flip_along: bool,
    flip_across: bool,
    colorization: Colorization,
}

impl BrushKind {
    /// The definition fields, by their `brush.options` names, that the Brushes panel's Options of
    /// Selected Object sets for one stroke ([`StrokeLayer::brush_options`]). A Bristle brush has none.
    /// A stroke with an Art brush can hold [`ART_SCALE`] too ([`Self::holds_stroke_option`]).
    pub fn stroke_option_keys(&self) -> &'static [&'static str] {
        match self {
            BrushKind::Calligraphic(_) => &["angle", "roundness", "size", "variation", "modes"],
            BrushKind::Scatter(_) => &[
                "size",
                "spacing",
                "scatter",
                "rotation",
                "modes",
                "rotation_relative_to_path",
                "colorization",
                "hue_jitter",
                "saturation_jitter",
                "brightness_jitter",
            ],
            BrushKind::Art(_) => &["width", "width_mode", "width_max", "flip_along", "flip_across", "overlap", "colorization"],
            BrushKind::Pattern(_) => &["scale", "scale_mode", "scale_max", "spacing", "fit", "flip_along", "flip_across", "colorization"],
            BrushKind::Bristle(_) => &[],
        }
    }

    /// Does field `key` of a stroke's own settings replace this brush's value on that stroke: one of
    /// [`Self::stroke_option_keys`], or [`ART_SCALE`] for an Art brush?
    pub fn holds_stroke_option(&self, key: &str) -> bool {
        self.stroke_option_keys().contains(&key) || (key == ART_SCALE && matches!(self, BrushKind::Art(_)))
    }

    /// An error when `options` has a field that isn't one of [`Self::stroke_option_keys`].
    pub fn check_stroke_options_set(&self, options: &serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
        let keys = self.stroke_option_keys();
        options.keys().find(|k| !keys.contains(&k.as_str())).map_or(Ok(()), |k| Err(self.not_a_stroke_option(k)))
    }

    /// The error for field `key`, which a stroke with this brush doesn't set.
    fn not_a_stroke_option(&self, key: &str) -> String {
        let (label, keys) = (self.label().to_lowercase(), self.stroke_option_keys());
        if keys.is_empty() {
            format!("a {label} brush has no options of its own on a stroke")
        } else {
            format!("a {label} brush's stroke options do not include `{key}` (they are {})", keys.join(", "))
        }
    }

    /// The values a stroke can hold for itself ([`Self::holds_stroke_option`]), as a JSON object.
    /// Calligraphic modes left to the values are a `null` `modes`, so a stroke that sets them so keeps
    /// that setting.
    fn option_values(&self) -> serde_json::Value {
        let v = match self {
            BrushKind::Calligraphic(c) => serde_json::to_value(c).map(|mut v| {
                if let Some(o) = v.as_object_mut() {
                    o.entry("modes").or_insert(serde_json::Value::Null);
                }
                v
            }),
            BrushKind::Scatter(s) => serde_json::to_value(ScatterOptions {
                size: s.size,
                spacing: s.spacing,
                scatter: s.scatter,
                rotation: s.rotation,
                modes: s.modes,
                rotation_relative_to_path: s.rotation_relative_to_path,
                colorization: s.colorization,
                hue_jitter: s.hue_jitter,
                saturation_jitter: s.saturation_jitter,
                brightness_jitter: s.brightness_jitter,
            }),
            BrushKind::Art(a) => serde_json::to_value(ArtOptions {
                width: a.width,
                width_mode: a.width_mode,
                width_max: a.width_max,
                flip_along: a.flip_along,
                flip_across: a.flip_across,
                overlap: a.overlap,
                colorization: a.colorization,
                art_scale: a.scale,
            }),
            BrushKind::Pattern(p) => serde_json::to_value(PatternOptions {
                scale: p.scale,
                scale_mode: p.scale_mode,
                scale_max: p.scale_max,
                spacing: p.spacing,
                fit: p.fit,
                flip_along: p.flip_along,
                flip_across: p.flip_across,
                colorization: p.colorization,
            }),
            BrushKind::Bristle(_) => Ok(serde_json::Value::Object(serde_json::Map::new())),
        };
        v.unwrap_or_default()
    }

    /// Set the values from `v` (as [`Self::option_values`] gives them). An error when a value is of
    /// the wrong kind.
    fn set_option_values(&mut self, v: serde_json::Value) -> Result<(), serde_json::Error> {
        match self {
            BrushKind::Calligraphic(c) => *c = serde_json::from_value(v)?,
            BrushKind::Scatter(s) => {
                let o: ScatterOptions = serde_json::from_value(v)?;
                (s.size, s.spacing, s.scatter, s.rotation, s.modes) = (o.size, o.spacing, o.scatter, o.rotation, o.modes);
                (s.rotation_relative_to_path, s.colorization) = (o.rotation_relative_to_path, o.colorization);
                (s.hue_jitter, s.saturation_jitter, s.brightness_jitter) = (o.hue_jitter, o.saturation_jitter, o.brightness_jitter);
            }
            BrushKind::Art(a) => {
                let o: ArtOptions = serde_json::from_value(v)?;
                (a.width, a.width_mode, a.width_max, a.flip_along, a.flip_across) = (o.width, o.width_mode, o.width_max, o.flip_along, o.flip_across);
                (a.overlap, a.colorization, a.scale) = (o.overlap, o.colorization, o.art_scale);
            }
            BrushKind::Pattern(p) => {
                let o: PatternOptions = serde_json::from_value(v)?;
                (p.scale, p.scale_mode, p.scale_max, p.spacing) = (o.scale, o.scale_mode, o.scale_max, o.spacing);
                (p.fit, p.flip_along, p.flip_across, p.colorization) = (o.fit, o.flip_along, o.flip_across, o.colorization);
            }
            BrushKind::Bristle(_) => {}
        }
        Ok(())
    }
}

/// Stroke option value `new` with each `null` item of an array taken from the same place in
/// `current`, an array of the same length: a stroke option that changes some items of a range or a
/// list of modes and keeps the others ([`Brush::with_stroke_options`]). Any other `new` is given as
/// it is.
pub fn keep_items(new: &serde_json::Value, current: &serde_json::Value) -> serde_json::Value {
    match (new, current) {
        (serde_json::Value::Array(n), serde_json::Value::Array(c)) if n.len() == c.len() => {
            serde_json::Value::Array(n.iter().zip(c).map(|(n, c)| if n.is_null() { c.clone() } else { n.clone() }).collect())
        }
        _ => new.clone(),
    }
}

impl Brush {
    /// The brush as a stroke whose own settings are `options` draws it: each field a stroke can hold
    /// ([`BrushKind::holds_stroke_option`]) in `options` replaces the brush's value (a `colorization`
    /// object changes only the fields it gives), and the settings are kept within their ranges, as
    /// [`Brush::sanitize`] keeps them; the art stays as it is. A `null` item of an array keeps the
    /// brush's item there ([`keep_items`]). Other fields are passed over. An error when a value is of
    /// the wrong kind.
    pub fn with_stroke_options(&self, options: &serde_json::Map<String, serde_json::Value>) -> Result<Brush, String> {
        let mut values = self.kind.option_values();
        let Some(o) = values.as_object_mut() else { return Ok(self.clone()) };
        for (k, v) in options {
            if !self.kind.holds_stroke_option(k) {
                continue;
            }
            match (o.get_mut(k).and_then(serde_json::Value::as_object_mut), v.as_object()) {
                (Some(inner), Some(fields)) if k == "colorization" => {
                    for (f, fv) in fields {
                        inner.insert(f.clone(), fv.clone());
                    }
                }
                // Set below, once the values the modes may follow are in.
                _ if k == "modes" => {}
                _ => {
                    let current = o.get(k).cloned().unwrap_or_default();
                    o.insert(k.clone(), keep_items(v, &current));
                }
            }
        }
        // A Hue Shift without a key takes the art's main color, as `Brush::from_json` gives it.
        if let Some(c) = o.get_mut("colorization").and_then(serde_json::Value::as_object_mut)
            && c.get("method").and_then(serde_json::Value::as_str) == Some("hueShift")
            && c.get("key").is_none_or(serde_json::Value::is_null)
        {
            let key = art_colors(self.art()).first().copied().unwrap_or(vectorcraft_color::Color::BLACK);
            c.insert("key".into(), serde_json::to_value(key).map_err(|e| e.to_string())?);
        }
        let mut b = self.clone();
        b.kind.set_option_values(values.clone()).map_err(|e| e.to_string())?;
        if let Some(m) = options.get("modes")
            && self.kind.holds_stroke_option("modes")
        {
            // A null item keeps the mode the brush with the other settings has: modes it leaves to
            // its values follow the stroke's values, as they are kept within their ranges. Modes
            // equal to those are left as the brush has them, so they keep following the values.
            b.keep_settings_in_range();
            let current = match &b.kind {
                BrushKind::Calligraphic(c) => serde_json::to_value(c.modes()).unwrap_or_default(),
                BrushKind::Scatter(s) => serde_json::to_value(s.modes()).unwrap_or_default(),
                _ => serde_json::Value::Null,
            };
            let modes = keep_items(m, &current);
            if modes != current {
                if let Some(o) = values.as_object_mut() {
                    o.insert("modes".into(), modes);
                }
                b = self.clone();
                b.kind.set_option_values(values).map_err(|e| e.to_string())?;
            }
        }
        b.keep_settings_in_range();
        Ok(b)
    }

    /// The stroke options of `options` that make the brush draw differently: each field a stroke can
    /// hold ([`BrushKind::holds_stroke_option`]) whose value, after [`Self::with_stroke_options`],
    /// differs from the brush's own, with that value (kept within its range). An error for a field
    /// the type does not take and for a value of the wrong kind.
    pub fn stroke_options_that_differ(
        &self,
        options: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        if let Some(k) = options.keys().find(|k| !self.kind.holds_stroke_option(k)) {
            return Err(self.kind.not_a_stroke_option(k));
        }
        let edited = self.with_stroke_options(options)?.kind.option_values();
        let own = self.kind.option_values();
        // Only an Art brush's values have `ART_SCALE`.
        let keys = self.kind.stroke_option_keys().iter().copied().chain([ART_SCALE]);
        Ok(keys
            .filter_map(|k| {
                let v = edited.get(k)?;
                (own.get(k) != Some(v)).then(|| (k.to_string(), v.clone()))
            })
            .collect())
    }
}

// ---------- library ----------

/// The brush library of `doc`: its stored brushes, or the defaults when it has none.
pub fn library(doc: &Document) -> Vec<Brush> {
    stored_library(doc)
}

/// Libraries of linked files, keyed by placement and then by the local or private brush name.
pub fn mounted_libraries(doc: &Document) -> impl Iterator<Item = (&str, std::collections::BTreeMap<String, Brush>)> {
    doc.placed_resource_documents().map(|(key, source)| {
        let mut brushes = std::collections::BTreeMap::new();
        for mut brush in stored_library(source) {
            scope_brush(doc, &mut brush, key);
            brushes.entry(brush.name.clone()).or_insert(brush);
        }
        for (name, original, art) in doc.mounted_brush_art_entries(key) {
            if let Some(mut brush) = brushes.get(original).cloned() {
                replace_brush_art(&mut brush, art);
                brushes.insert(name.to_owned(), brush);
            }
        }
        (key, brushes)
    })
}

fn replace_brush_art(brush: &mut Brush, art: &[Node]) {
    for (node, prepared) in brush.art_mut().into_iter().zip(art) {
        node.clone_from(prepared);
    }
}

/// Name the resources and swatches of `brush`, a brush of the file mounted in `doc` under `key`, as
/// `doc` holds them.
fn scope_brush(doc: &Document, brush: &mut Brush, key: &str) {
    for art in brush.art_mut() {
        vectorcraft_doc::placed_document::rename_with_brushes(art, doc, key);
        doc.relink_mounted_brush_art(key, art);
    }
}

/// Resolves a writer's strokes against its document and only the mounted brushes they name.
#[derive(Default)]
pub struct BrushLookup {
    local: std::cell::OnceCell<Vec<Arc<Brush>>>,
    mounted: std::cell::RefCell<HashMap<Arc<str>, MountedBrushes>>,
}

type MountedBrushes = HashMap<String, Option<(Arc<Brush>, bool)>>;

impl BrushLookup {
    /// The lookup that `symbols` and the boxes made from them share, which reads the brush library of their
    /// document once.
    pub fn of(symbols: &SymbolBoxes) -> std::rc::Rc<Self> {
        symbols.kept("brush lookup", "", Self::default)
    }

    /// Look up a brush in the document's own library.
    pub fn get(&self, doc: &Document, name: &str) -> Option<Arc<Brush>> {
        let local = self.local.get_or_init(|| stored_library(doc).into_iter().map(Arc::new).collect());
        local.iter().find(|brush| brush.name == name).cloned()
    }

    /// Look up the brush the stroke draws with.
    pub fn stroke(&self, doc: &Document, stroke: &StrokeLayer) -> Option<Arc<Brush>> {
        self.resolved_stroke(doc, stroke).map(|(brush, _)| brush)
    }

    /// [`Brush::marks_overprint`] for the brush that `stroke` of `n` draws with. False when it has no known brush.
    pub fn marks_overprint(&self, doc: &Document, n: &Node, stroke: &StrokeLayer, discards_white: &mut dyn FnMut(&Paint) -> bool) -> bool {
        self.resolved_stroke(doc, stroke).is_some_and(|(brush, stroke)| brush.marks_overprint(doc, n, &stroke, discards_white))
    }

    /// [`Brush::art_along`] for the stroke's brush; `None` without one.
    pub fn art_along(&self, doc: &Document, path: Option<&BezPath>, stroke: &StrokeLayer, left: &mut usize) -> Option<Vec<Node>> {
        let (brush, stroke) = self.resolved_stroke(doc, stroke)?;
        brush.art_along(doc, path, &stroke, left)
    }

    /// What [`node_pieces_within`] makes for `stroke` alone, along `path`. `None` when its brush is
    /// unknown or has no art of its own.
    pub fn pieces_along(&self, doc: &Document, path: &BezPath, stroke: &StrokeLayer, left: &mut usize) -> Option<Vec<Node>> {
        let (brush, stroke) = self.resolved_stroke(doc, stroke)?;
        Some(composited(brush.art_along(doc, Some(path), &stroke, left)?, &stroke))
    }

    /// The tiles that the stroke's pattern brush can draw along `path`, each once: a corner tile whole, and
    /// of another tile the art that is bent along a path. Closed paths use no start or end tiles, and paths
    /// without corners use no corner tiles. A pattern brush does not draw the dashes of its stroke, so they
    /// change nothing here. As in the pieces of a brush, the symbols and patterns that draw a brushed stroke
    /// are left out, and the tiles have the opacity and blend of the stroke. `None` for another kind of brush
    /// and without a brush.
    pub fn tiles_along(&self, doc: &Document, path: &BezPath, stroke: &StrokeLayer) -> Option<Vec<Node>> {
        let (brush, stroke) = self.resolved_stroke(doc, stroke)?;
        let brush = with_stroke_settings(&brush, &stroke);
        let BrushKind::Pattern(pattern) = &brush.kind else { return None };
        let drawn = warp::drawn_pattern_tiles(pattern, &path_in_file(&stroke, path));
        let used = brush.numbered_art().into_iter().filter(|(tile, _)| drawn[*tile]);
        let mut tiles: Vec<Node> = used.filter_map(|(tile, art)| brush.placed_art(tile, art)).collect();
        leave_out_brushed(doc, &mut tiles, &mut Known::new());
        for tile in &mut tiles {
            tile.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
        }
        Some(composited(tiles, &stroke))
    }

    /// Whether the stroke's scatter brush takes the size, spacing, scatter or rotation of its copies
    /// from random values. Those follow the coordinates of the path, so the copies along a path that
    /// is moved are not the moved copies.
    pub fn places_at_random(&self, doc: &Document, stroke: &StrokeLayer) -> bool {
        let Some((brush, stroke)) = self.resolved_stroke(doc, stroke) else { return false };
        let brush = with_stroke_settings(&brush, &stroke);
        let BrushKind::Scatter(scatter) = &brush.kind else { return false };
        scatter.values().into_iter().zip(scatter.modes()).any(|((a, b), mode)| a != b && mode == Variation::Random)
    }

    /// Look up the brush the stroke draws with, and the stroke naming where that brush is from
    /// ([`resolve_stroke`]).
    pub fn resolved_stroke<'a>(&self, doc: &Document, stroke: &'a StrokeLayer) -> Option<(Arc<Brush>, std::borrow::Cow<'a, StrokeLayer>)> {
        resolve_stroke(doc, stroke, |key, name| {
            let Some(key) = key else { return self.get(doc, name).map(|brush| (brush, false)) };
            doc.placed_brush_owner(key)?;
            self.mounted
                .borrow_mut()
                .entry(key.clone())
                .or_default()
                .entry(name.to_owned())
                .or_insert_with(|| placed_brush_with_resources(doc, key, name))
                .clone()
        })
    }

    /// The box of what the stroke's brush draws along `path`, in the document `symbols` measures: `None`
    /// when it draws nothing and without a brush. The pieces come off `left` ([`stroke_pieces_within`]).
    pub fn box_along(&self, symbols: &SymbolBoxes, path: &BezPath, stroke: &StrokeLayer, left: &mut usize) -> Option<Rect> {
        let doc = symbols.document();
        let (brush, stroke) = self.resolved_stroke(doc, stroke)?;
        let boxes = stroke_pieces_within(doc, &brush, path, &stroke, left).into_iter().filter_map(|p| p.visual_bounds_with(symbols));
        boxes.reduce(|a, b| a.union(b))
    }

    /// The [`random_reach`] of the stroke's brush along `path`, the same wherever the path lies. The
    /// objects and anchors of the brush's art come off `left` before `art_box` measures it. `None` when
    /// they use it up, when nothing random is drawn and without a brush.
    pub fn random_reach_along(
        &self,
        doc: &Document,
        path: &BezPath,
        stroke: &StrokeLayer,
        left: &mut usize,
        art_box: impl FnOnce(&Node) -> Option<Rect>,
    ) -> Option<f64> {
        let (brush, stroke) = self.resolved_stroke(doc, stroke)?;
        random_reach_measured(&brush, path, &stroke, Some(doc), Some(left), art_box)
    }

    /// The pieces that the stroke's brush draws along `path`: [`Self::pieces_along`], or for a brush
    /// without art of its own the shapes it makes from the path. `None` when the brush is unknown. The
    /// pieces come off `left` ([`stroke_pieces_within`]). Shapes that may take more than `left` are not
    /// made, which sets it to 0.
    pub fn drawn_along(&self, doc: &Document, path: &BezPath, stroke: &StrokeLayer, left: &mut usize) -> Option<Vec<Node>> {
        let (brush, stroke) = self.resolved_stroke(doc, stroke)?;
        if let Some(pieces) = brush.art_along(doc, Some(path), &stroke, left) {
            return Some(composited(pieces, &stroke));
        }
        if !shapes_fit(&brush, path, &stroke, *left) {
            *left = 0;
            return Some(vec![]);
        }
        let shapes = stroke_pieces(doc, &brush, path, &stroke);
        let mut room = warp::Room::Size(left);
        for shape in &shapes {
            room.charge(shape, || warp::anchors_of(shape));
        }
        Some(shapes)
    }
}

/// Whether the shapes that `brush`, a Calligraphic or a Bristle brush, makes along `bp` have at most
/// about `most` anchors, counted before any is made.
fn shapes_fit(brush: &Brush, bp: &BezPath, stroke: &StrokeLayer, most: usize) -> bool {
    use kurbo::{ParamCurve, PathEl};

    let brush = with_stroke_settings(brush, stroke);
    let BrushKind::Bristle(bristle) = &brush.kind else { return draw_count(&brush, bp, stroke, most).is_ok() };
    // Each strand has an anchor on both sides of each point of the flattened path.
    let each = 2 * calli::strands(bristle);
    let mut count = 0usize;
    for segment in bp.segments() {
        craft_geom::flatten([PathEl::MoveTo(segment.start()), segment.as_path_el()], warp::TRACK_TOL, |_| count = count.saturating_add(each));
        if count > most {
            return false;
        }
    }
    true
}

/// [`mounted_brush`], and whether its art uses images, patterns, symbols or placed files.
pub fn placed_brush_with_resources(doc: &Document, key: &str, name: &str) -> Option<(Arc<Brush>, bool)> {
    let brush = mounted_brush(doc, key, name)?;
    let uses_resources = brush.art().into_iter().any(vectorcraft_doc::placed_document::uses_resources);
    Some((Arc::new(brush), uses_resources))
}

/// The brush `stroke` draws with in `doc`, and the stroke to draw. `lookup` gives a brush of the file
/// placed under a key, or of `doc` itself without one, and whether its art uses resources of that
/// file. A stroke whose placed file's brush uses resources that `doc` does not hold
/// ([`Document::holds_placed_resources`]) takes `doc`'s own brush of that name, and the stroke given
/// back then names no placed file.
pub fn resolve_stroke<'a>(
    doc: &Document,
    stroke: &'a StrokeLayer,
    mut lookup: impl FnMut(Option<&Arc<str>>, &str) -> Option<(Arc<Brush>, bool)>,
) -> Option<(Arc<Brush>, std::borrow::Cow<'a, StrokeLayer>)> {
    let name = stroke.brush.as_deref()?;
    let key = stroke.brush_placement.as_ref();
    let (brush, uses_resources) = lookup(key, name)?;
    if let Some(key) = key
        && uses_resources
        && !doc.holds_placed_resources(key)
    {
        let (own, _) = lookup(None, name)?;
        return Some((own, std::borrow::Cow::Owned(StrokeLayer { brush_placement: None, ..stroke.clone() })));
    }
    Some((brush, std::borrow::Cow::Borrowed(stroke)))
}

/// The brush `name` of the file placed in `doc` under `key` ([`Document::placed_brush_owner`]), its
/// resources and swatches named as `doc` holds them once the file is mounted.
pub fn mounted_brush(doc: &Document, key: &str, name: &str) -> Option<Brush> {
    let source = doc.placed_brush_owner(key)?;
    let prepared = doc.mounted_brush_art(key, name);
    let mut brush = as_drawn(&source, stored_brush(&source, prepared.map_or(name, |(original, _)| original))?);
    if let Some((_, art)) = prepared {
        replace_brush_art(&mut brush, art);
    } else {
        scope_brush(doc, &mut brush, key);
    }
    Some(brush)
}

/// Give placed brushes the file's resource namespace and mount the links used by those brushes.
pub fn scope_placed_brushes(doc: &mut Document) {
    doc.scope_placed_brushes(brush_dependencies);
}

/// `doc` as a writer bakes it, so that the strokes in the art of placed files are written with the
/// brushes of those files ([`scope_placed_brushes`]). Borrowed when `doc` holds no placed document
/// and no stored brushes, whose art can hold one.
pub fn with_placed_brushes(doc: &Document) -> std::borrow::Cow<'_, Document> {
    if !doc.has_placed() && !doc.unknown.contains_key(DOC_KEY) {
        return std::borrow::Cow::Borrowed(doc);
    }
    let mut scoped = doc.clone();
    scope_placed_brushes(&mut scoped);
    std::borrow::Cow::Owned(scoped)
}

/// The placed documents in the art of the brushes that visible strokes of `art` draw with, those of
/// the brushes used in that art included.
pub fn brush_dependencies(doc: &Document, art: &[&Node]) -> Vec<vectorcraft_doc::PlacedDocument> {
    dependencies(doc, |f| art.iter().for_each(|n| walk_with_masks(n, &mut |c| f(c))), |n, f| walk_with_masks(n, &mut |c| f(c)), false)
}

/// [`brush_dependencies`] of hidden strokes too, whose brushes an editable copy keeps.
fn all_brush_dependencies(doc: &Document, art: &[&Node]) -> Vec<vectorcraft_doc::PlacedDocument> {
    dependencies(doc, |f| art.iter().for_each(|n| walk_with_masks(n, &mut |c| f(c))), |n, f| walk_with_masks(n, &mut |c| f(c)), true)
}

/// [`brush_dependencies`] of what drawing shows: `drawn` without its hidden objects and template
/// layers, and all the art in `resources`. A brush draws its art whatever the visibility of the
/// art's root, and without the hidden objects in it ([`walk_shown`]); with `hidden_too`, those in
/// the art of the brushes count too.
pub fn drawn_brush_dependencies(doc: &Document, drawn: &[&Node], resources: &[&Node], hidden_too: bool) -> Vec<vectorcraft_doc::PlacedDocument> {
    let art = |f: &mut dyn FnMut(&Node)| {
        drawn.iter().for_each(|n| walk_shown(n, false, &mut |c| f(c)));
        resources.iter().for_each(|n| walk_with_masks(n, &mut |c| f(c)));
    };
    let in_brush =
        |n: &Node, f: &mut dyn FnMut(&Node)| if hidden_too { walk_with_masks(n, &mut |c| f(c)) } else { walk_shown(n, true, &mut |c| f(c)) };
    dependencies(doc, art, in_brush, false)
}

/// Visit `n` and what drawing shows in it, the art of opacity masks that are not disabled included,
/// without hidden objects and template layers. `forced`: `n` is drawn whatever its own visibility, as
/// mask art is. The steps of a blend with two keys or more show its hidden keys and the hidden
/// objects in them.
pub fn walk_shown<'a>(n: &'a Node, forced: bool, f: &mut dyn FnMut(&'a Node)) {
    fn walk<'a>(n: &'a Node, forced: bool, steps: bool, f: &mut dyn FnMut(&'a Node)) {
        if !forced && !steps && (!n.visible || n.is_template()) {
            return;
        }
        f(n);
        if let Some(mask) = n.extras().mask.as_deref().filter(|m| !m.disabled) {
            walk(&mask.art, true, steps, f);
        }
        let steps = steps || matches!(&n.kind, NodeKind::Blend { children, .. } if children.len() > 1);
        for c in n.children().into_iter().flatten() {
            walk(c, false, steps, f);
        }
    }
    walk(n, forced, false, f);
}

/// A brush of a placed file that strokes in the file's art use.
struct FileBrush {
    /// The placement key of the file.
    key: String,
    /// What the names of the file's resources start with in the document that shows it.
    prefix: String,
    /// The name in the file's library.
    name: String,
    /// The name its random variation starts from ([`SEED_NAMES`]).
    seed: String,
    brush: Brush,
}

impl FileBrush {
    /// Whether `brush` draws as this one does, its variation starting from `seed`. A brush whose art
    /// uses resources or brushes of its file is like no other.
    fn is_like(&self, brush: &Brush, seed: &str) -> bool {
        self.seed == seed && self.brush.kind == brush.kind && !self.brush.art().into_iter().any(uses_file)
    }
}

/// Whether brush art `n` uses resources or brushes of the file it is from.
fn uses_file(n: &Node) -> bool {
    let mut brushed = false;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| brushed |= brushed_strokes(n).next().is_some());
    brushed || vectorcraft_doc::placed_document::uses_resources(n)
}

/// The brushes `uses` lists of files placed in `doc`, by placement key, with those that the art of
/// these brushes strokes with, each read once; and the names of the brushes that the files do not
/// have or that can't be read.
fn file_brushes(
    doc: &Document,
    uses: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
) -> (Vec<FileBrush>, std::collections::HashSet<String>) {
    let (mut found, mut missing) = (vec![], std::collections::HashSet::new());
    for (key, mut pending) in uses {
        let Some(source) = doc.placed_brush_owner(&key) else {
            missing.extend(pending);
            continue;
        };
        let prefix = doc.shown_prefix(&key, None);
        let mut seen = pending.clone();
        while let Some(name) = pending.pop_first() {
            let Some(brush) = stored_brush(&source, &name) else {
                missing.insert(name);
                continue;
            };
            let brush = as_drawn(&source, brush);
            for root in brush.art() {
                vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
                    let used = brushed_strokes(n).filter_map(|stroke| stroke.brush.as_ref());
                    pending.extend(used.filter(|name| seen.insert((*name).clone())).cloned());
                });
            }
            found.push(FileBrush { key: key.clone(), prefix: prefix.clone(), seed: seed_name(&source, &name).to_owned(), name, brush });
        }
    }
    (found, missing)
}

/// The brush names that `doc` uses: those of its library, stored entries that can't be read
/// included, and those its graphic styles and strokes name, including strokes in brush art.
/// Strokes that use a placed file's brush reserve no name in the document.
fn names_in_use(doc: &Document, library: &[Brush]) -> std::collections::HashSet<String> {
    let mut names: std::collections::HashSet<String> = library.iter().map(|b| b.name.clone()).collect();
    names.extend(stored_names(doc).map(str::to_owned));
    for root in doc.art_roots().map(Arc::as_ref).chain(library.iter().flat_map(Brush::art)) {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
            names.extend(brushed_strokes(n).filter(|stroke| stroke.brush_placement.is_none()).filter_map(|stroke| stroke.brush.clone()));
        });
    }
    names.extend(doc.graphic_styles.iter().flat_map(|style| &style.appearance.items).filter_map(|item| match item {
        AppearanceItem::Stroke(stroke) => stroke.brush.clone(),
        AppearanceItem::Fill(_) => None,
    }));
    names
}

/// `doc` with the brushes that the art of its placed files strokes with in its own library, for a
/// copy of the document that replaces the files with their art and holds one brush library. Once
/// [`Document::with_placed_art`] mounts the files, the strokes of their art, symbols and patterns
/// name those brushes ([`Document::set_carried_brushes`]). A brush that the document has with the
/// same name and look is used as it is; any other is added, under its own name when nothing in the
/// document uses that, else numbered ("Name 2", "Name 3"…). Its random variation starts from the name
/// it has in its file ([`SEED_NAMES`]) and from the coordinates of the path it draws, so the art of a
/// file that is moved, scaled or rotated gets other random values than the canvas shows. A stroke
/// whose file or brush can't be read keeps its brush name, and draws with the document's own brush of
/// that name when there is one. With `editable`, the brushes are those of the art that editable copies
/// are made from ([`Document::with_editable_placed_art`]). Borrowed when no stroke needs another name
/// or brush.
pub fn carry_placed_brushes(doc: &Document, editable: bool) -> std::borrow::Cow<'_, Document> {
    use std::borrow::Cow;

    let Cow::Owned(mut scoped) = with_placed_brushes(doc) else { return Cow::Borrowed(doc) };
    scoped.scope_placed_brushes(all_brush_dependencies);
    let (found, missing) = {
        // The files are mounted for this search alone.
        let _reads = doc.nest_placed_reads();
        let mounted = if editable { scoped.with_editable_placed_art() } else { scoped.with_placed_art() };
        file_brushes(&mounted, mounted.mounted_brush_uses())
    };
    let mut out = doc.clone();
    let Some(names) = join_brushes(&mut out, &found, missing) else { return Cow::Borrowed(doc) };
    out.set_carried_brushes(names, all_brush_dependencies);
    Cow::Owned(out)
}

/// Put the brushes that strokes of `doc` name with the placed file they are from
/// ([`StrokeLayer::brush_placement`]) in its own library, as [`carry_placed_brushes`] does, and name
/// them there: art made of a placed document that stays in the document has these strokes. A brush
/// that can't be read, or whose art uses images, patterns, symbols or placed files that `doc` does
/// not hold, is not added, and its strokes name the document's own brush of that name.
pub fn join_placed_brushes(doc: &mut Document) {
    let mut uses = std::collections::BTreeMap::<String, std::collections::BTreeSet<String>>::new();
    for root in doc.art_roots() {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| {
            for stroke in brushed_strokes(n) {
                if let (Some(key), Some(name)) = (&stroke.brush_placement, &stroke.brush) {
                    uses.entry(key.to_string()).or_default().insert(name.clone());
                }
            }
        });
    }
    if uses.is_empty() {
        return;
    }
    let (mut found, mut missing) = file_brushes(doc, uses);
    found.retain(|file| {
        let held = doc.holds_placed_resources(&file.key) || !file.brush.art().into_iter().any(vectorcraft_doc::placed_document::uses_resources);
        if !held {
            missing.insert(file.name.clone());
        }
        held
    });
    let names = join_brushes(doc, &found, missing).unwrap_or_default();
    for root in doc.art_roots_mut() {
        vectorcraft_doc::placed_document::name_joined_brushes(root, &names);
    }
}

/// Give the brushes `found` a place in `doc`'s library: a brush that `doc` has with the same name and
/// look, else the brush itself, under its own name when neither `doc` nor `reserved` has that, else
/// numbered. → the names here of those whose names differ from the ones in their files; `None` when
/// none does and no brush was added.
fn join_brushes(
    doc: &mut Document,
    found: &[FileBrush],
    reserved: std::collections::HashSet<String>,
) -> Option<vectorcraft_doc::placed_document::CarriedBrushes> {
    if found.is_empty() {
        return None;
    }
    let own = library(doc);
    let mut taken = reserved;
    taken.extend(names_in_use(doc, &own));
    let own: HashMap<&str, &Brush> = own.iter().map(|b| (b.name.as_str(), b)).collect();
    // The next number to try for each name, and the places in `found` of the brushes added so far, by
    // their names in their files.
    let mut next: HashMap<&str, u64> = HashMap::new();
    let mut alike: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut given: Vec<String> = Vec::with_capacity(found.len());
    let mut added = vec![];
    let mut names = vectorcraft_doc::placed_document::CarriedBrushes::new();
    for (i, file) in found.iter().enumerate() {
        let name = file.name.as_str();
        let held = own.get(name).filter(|b| file.is_like(b, seed_name(doc, name))).map(|_| name.to_owned());
        let held = held.or_else(|| {
            let same = alike.get(name)?.iter().find(|&&j| file.is_like(&found[j].brush, &found[j].seed))?;
            Some(given[*same].clone())
        });
        let name_here = held.unwrap_or_else(|| {
            let from = next.entry(name).or_insert(2);
            let mut free = name.to_owned();
            while !taken.insert(free.clone()) {
                free = format!("{name} {from}");
                *from += 1;
            }
            alike.entry(name).or_default().push(i);
            added.push(i);
            free
        });
        if name_here != name {
            names.entry(file.key.clone()).or_default().insert(file.name.clone(), name_here.clone());
        }
        given.push(name_here);
    }
    if added.is_empty() && names.is_empty() {
        return None;
    }
    let same_names = std::collections::BTreeMap::new();
    let brushes: Vec<Brush> = added
        .iter()
        .map(|&i| {
            let file = &found[i];
            let mut brush = Brush { name: given[i].clone(), kind: file.brush.kind.clone() };
            for art in brush.art_mut() {
                vectorcraft_doc::placed_document::rename_with_carried_brushes(art, &file.prefix, names.get(&file.key).unwrap_or(&same_names));
            }
            brush
        })
        .collect();
    append(doc, &brushes);
    for &i in &added {
        set_seed_name(doc, &given[i], &found[i].seed);
    }
    Some(names)
}

/// The placed documents in the art of the brushes that visible strokes of the objects `art` visits
/// draw with, hidden strokes included with `hidden`. `in_brush` visits the objects of a brush's art to
/// look at.
fn dependencies(
    doc: &Document,
    art: impl Fn(&mut dyn FnMut(&Node)),
    in_brush: impl Fn(&Node, &mut dyn FnMut(&Node)),
    hidden: bool,
) -> Vec<vectorcraft_doc::PlacedDocument> {
    // The built-in brushes carry no placed artwork.
    if !doc.unknown.contains_key(DOC_KEY) {
        return Vec::new();
    }
    let mut seen = std::collections::BTreeSet::new();
    let mut pending = std::collections::BTreeSet::new();
    let mut enqueue = |node: &Node, pending: &mut std::collections::BTreeSet<String>| {
        for stroke in brushed_strokes(node) {
            if (hidden || stroke.visible)
                && stroke.brush_placement.is_none()
                && let Some(name) = &stroke.brush
                && seen.insert(name.clone())
            {
                pending.insert(name.clone());
            }
        }
    };
    art(&mut |node| enqueue(node, &mut pending));
    let mut placements = Vec::new();
    while let Some(name) = pending.pop_first() {
        let Some(brush) = stored_brush(doc, &name) else { continue };
        for root in brush.art() {
            in_brush(root, &mut |node| {
                if let NodeKind::PlacedDocument(placed) = &node.kind {
                    placements.push(placed.as_ref().clone());
                }
                enqueue(node, &mut pending);
            });
        }
    }
    placements
}

/// Returns whether [`Brush::from_json`] can read the stored entry.
pub fn is_brush(entry: &serde_json::Value) -> bool {
    Brush::from_json(entry.clone()).is_ok()
}

fn stored_brush(doc: &Document, name: &str) -> Option<Brush> {
    let Some(raw) = doc.unknown.get(DOC_KEY) else { return defaults().iter().find(|b| b.name == name).cloned() };
    let brush = vectorcraft_doc::find_stored_brush(raw.as_array()?, name, |entry| Brush::from_json(entry.clone()).ok())?;
    Some(Brush { name: name.to_owned(), ..brush })
}

thread_local! {
    static LIBRARY_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times this thread has read the whole brush library of a document. For tests.
#[doc(hidden)]
pub fn library_reads() -> usize {
    LIBRARY_READS.get()
}

fn stored_library(doc: &Document) -> Vec<Brush> {
    LIBRARY_READS.set(LIBRARY_READS.get() + 1);
    let library = match doc.unknown.get(DOC_KEY) {
        Some(v) => parse_library(v),
        None => defaults().to_vec(),
    };
    library.into_iter().map(|brush| as_drawn(doc, brush)).collect()
}

/// `brush` of `doc`'s library as it is drawn: in a document that draws its open paths without their
/// fills ([`Document::hides_open_fills`]), so does the brush's art.
fn as_drawn(doc: &Document, mut brush: Brush) -> Brush {
    if doc.hides_open_fills() {
        for art in brush.art_mut() {
            if let std::borrow::Cow::Owned(drawn) = doc.piece_with_open_fills_hidden(art) {
                *art = drawn;
            }
        }
    }
    brush
}

/// Parse a stored library value (malformed entries are skipped, values kept within their
/// ranges; see [`Brush::from_json`]). A name that repeats is kept by its first brush, and each
/// later brush of that name is numbered ([`number_repeated_names`]).
pub fn parse_library(v: &serde_json::Value) -> Vec<Brush> {
    parse_library_with_slots(v).0
}

/// The parsed brushes and their original array positions.
pub fn parse_library_with_slots(v: &serde_json::Value) -> (Vec<Brush>, Vec<usize>) {
    let (mut lib, slots): (Vec<_>, _) = parse_library_entries(v).unzip();
    number_repeated_names(&mut lib);
    (lib, slots)
}

fn parse_library_entries(v: &serde_json::Value) -> impl Iterator<Item = (Brush, usize)> + '_ {
    v.as_array().into_iter().flatten().enumerate().filter_map(|(slot, raw)| Brush::from_json(raw.clone()).ok().map(|brush| (brush, slot)))
}

/// Renames the second and later brushes of each repeated name in `lib` to the first "Name 2",
/// "Name 3"… that no brush in `lib` has. The first brush of a name keeps it, so a stroke that names
/// it draws the brush [`find`] gave it before. An entry that can't be read as a brush takes no
/// number, since the strokes of stored documents name the brushes by these numbers.
fn number_repeated_names(lib: &mut [Brush]) {
    let mut seen = std::collections::HashSet::new();
    if lib.iter().all(|b| seen.insert(b.name.as_str())) {
        return;
    }
    let mut taken: std::collections::HashSet<String> = lib.iter().map(|b| b.name.clone()).collect();
    let mut kept = std::collections::HashSet::new();
    // The next number to try for each repeated name, so the brushes of one name try each number
    // once between them.
    let mut next: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    for b in lib.iter_mut() {
        if kept.insert(b.name.clone()) {
            continue;
        }
        let from = next.entry(b.name.clone()).or_insert(2);
        // `taken` is finite, so one of the numbers is free.
        if let Some((i, name)) = (*from..).map(|i| (i, format!("{} {i}", b.name))).find(|(_, n)| !taken.contains(n)) {
            *from = i.saturating_add(1);
            taken.insert(name.clone());
            kept.insert(name.clone());
            b.name = name;
        }
    }
}

/// `art`, from an open document, as the JSON a brush definition holds: the clipping path of each clip
/// in it comes first, where [`Brush::from_json`] finds it.
pub fn art_json(mut art: Node) -> serde_json::Value {
    art.put_clipping_paths(vectorcraft_doc::ClippingPathAt::First);
    serde_json::to_value(&art).unwrap_or_default()
}

/// `brush` as a document stores it: with the clipping path of each clip in its art first.
fn stored_form(brush: &Brush) -> serde_json::Value {
    let mut stored = brush.clone();
    for art in stored.art_mut() {
        art.put_clipping_paths(vectorcraft_doc::ClippingPathAt::First);
    }
    serde_json::to_value(&stored).unwrap_or_default()
}

/// Store `lib` as the document's brush library: the brushes of [`library`] after an edit. What this
/// version can't read of the stored entries stays: an entry that can't be read as a brush, in its
/// place among the others, and the fields of an entry that its brush doesn't have
/// ([`update_entry`]). When the art of a brush holds images or placed documents, each object in that
/// art whose id is 0 or repeats another object's is given a new id
/// ([`stored_art::StoredArt::persist_ids`]), so the Links panel lists it by the same id until it
/// changes. A clip's clipping path is stored first among its members, where [`Brush::from_json`]
/// finds it.
pub fn store(doc: &mut Document, lib: &[Brush]) {
    store_from(doc, lib, &[]);
}

/// [`store`] after an edit that renamed or copied brushes or put other art in them, which `made_from`
/// lists. Each gets the fields that can't be read from the entry of the stored brush, except for those of
/// art that was replaced. It is a copy of that brush when it has another name and `lib` still has a brush
/// of the stored name.
pub fn store_from(doc: &mut Document, lib: &[Brush], made_from: &[MadeFrom<'_>]) {
    let entries = entries::rewritten(doc.unknown.get(DOC_KEY), lib, made_from);
    doc.unknown.insert(DOC_KEY.into(), entries.into());
    if lib.iter().any(|b| b.art().into_iter().any(stored_art::holds_files)) {
        stored_art::StoredArt::persist_ids(doc);
    }
}

/// Add `added` at the end of the document's brush library, which starts from the default brushes
/// when `doc` stores none. The stored entries stay as they are, those that can't be read as
/// brushes included. The caller gives the brushes names that no stored entry has ([`stored_names`]).
/// Art in `added` that holds images or placed documents is given ids, and its clipping paths are
/// placed, as [`store`] does it.
pub fn append(doc: &mut Document, added: &[Brush]) {
    if added.is_empty() {
        return;
    }
    let Some(stored) = doc.unknown.get_mut(DOC_KEY).and_then(serde_json::Value::as_array_mut) else {
        let mut lib = library(doc);
        lib.extend_from_slice(added);
        return store(doc, &lib);
    };
    stored.extend(added.iter().map(stored_form));
    if added.iter().any(|b| b.art().into_iter().any(stored_art::holds_files)) {
        stored_art::StoredArt::persist_ids(doc);
    }
}

/// [`Document::reid_drawn`] for `art` that the brushes of `doc` can have drawn. A symbol set in it takes the
/// Symbol Set Density recorded for the set in the art of its brush while its instances are as far apart as
/// there ([`Document::reid`]).
pub fn reid_drawn(doc: &mut Document, art: Node) -> Node {
    // The library is read only for art that holds an id with a density.
    if !doc.mounted_art.is_empty() || !doc.unknown.contains_key(DOC_KEY) || doc.set_densities_of(std::slice::from_ref(&art)).is_empty() {
        return doc.reid_drawn(art);
    }
    let brushes = library(doc);
    doc.mounted_art = brushes.iter().flat_map(Brush::art).map(|n| (Arc::new(n.clone()), serde_json::Value::Null)).collect();
    let copy = doc.reid_drawn(art);
    doc.mounted_art.clear();
    copy
}

/// The name that the random variation of `doc`'s brush `name` starts from: the one [`SEED_NAMES`] has
/// for it, else its own.
pub fn seed_name<'a>(doc: &'a Document, name: &'a str) -> &'a str {
    doc.unknown.get(SEED_NAMES).and_then(|names| names.get(name)).and_then(serde_json::Value::as_str).unwrap_or(name)
}

/// Make the random variation of `doc`'s brush `name` start from `seed` ([`seed_name`]).
pub fn set_seed_name(doc: &mut Document, name: &str, seed: &str) {
    if seed_name(doc, name) == seed {
        return;
    }
    let aliases = doc.unknown.entry(SEED_NAMES).or_insert_with(|| serde_json::json!({}));
    if !aliases.is_object() {
        *aliases = serde_json::json!({});
    }
    aliases[name] = serde_json::Value::String(seed.to_owned());
}

/// Preserve the random stroke placements of brushes copied under private resource names.
pub fn keep_stroke_seed_names(doc: &mut Document, names: &std::collections::BTreeMap<String, String>) {
    if names.is_empty() {
        return;
    }
    let aliases = doc.unknown.entry(SEED_NAMES).or_insert_with(|| serde_json::json!({}));
    if !aliases.is_object() {
        *aliases = serde_json::json!({});
    }
    if let Some(aliases) = aliases.as_object_mut() {
        let added: Vec<_> = names
            .iter()
            .map(|(original, private)| {
                let seed = aliases.get(original).and_then(serde_json::Value::as_str).unwrap_or(original);
                (private.clone(), serde_json::Value::String(seed.to_owned()))
            })
            .collect();
        for (name, seed) in added {
            aliases.entry(name).or_insert(seed);
        }
    }
}

/// Find a brush by name.
pub fn find(doc: &Document, name: &str) -> Option<Brush> {
    BrushLookup::default().get(doc, name).map(Arc::unwrap_or_clone)
}

/// The current brush name (Paintbrush tool, Brushes panel highlight).
pub fn current(doc: &Document) -> Option<String> {
    doc.unknown.get(CURRENT_KEY).and_then(|v| v.as_str()).map(str::to_string)
}

/// Is `name` a Bristle brush of the document's own library ([`find`])? The art of the library's
/// other brushes is not read, so a tool can ask on every frame.
pub fn is_bristle(doc: &Document, name: &str) -> bool {
    // The name of the entry, or for a repeated name the numbered one its later brushes get.
    let numbered = |rest: &str| rest.strip_prefix(' ').is_some_and(|number| number.parse::<u64>().is_ok());
    let named = |entry: &str| name.strip_prefix(entry).is_some_and(|rest| rest.is_empty() || numbered(rest));
    let possible = doc.unknown.get(DOC_KEY).and_then(serde_json::Value::as_array).is_none_or(|entries| {
        entries.iter().any(|entry| {
            let text = |key: &str| entry.get(key).and_then(serde_json::Value::as_str);
            text("type") == Some("bristle") && text("name").is_some_and(named)
        })
    });
    possible && stored_brush(doc, name).is_some_and(|brush| matches!(brush.kind, BrushKind::Bristle(_)))
}

/// Does the document's own library have a brush called `name` ([`find`])? Only the entries of that
/// name are read; one that is no valid brush does not count.
pub fn is_listed(doc: &Document, name: &str) -> bool {
    stored_brush(doc, name).is_some()
}

/// A name based on `base` ("Base", "Base 2", …) for a brush that joins `lib`, the brushes of `doc`'s
/// library: one that neither they nor the stored entries have, those that can't be read included
/// ([`stored_names`]).
pub fn unique_name(doc: &Document, lib: &[Brush], base: &str) -> String {
    // Each candidate is looked up in a set: scanning the library per candidate is quadratic in its size.
    let taken: std::collections::HashSet<&str> = lib.iter().map(|b| b.name.as_str()).chain(stored_names(doc)).collect();
    if !taken.contains(base) {
        return base.to_string();
    }
    // At most `taken.len()` names are taken, so one of the first `taken.len() + 1` candidates is free.
    let last = taken.len() + 2;
    (2..=last).map(|i| format!("{base} {i}")).find(|n| !taken.contains(n.as_str())).unwrap_or_else(|| format!("{base} {last}"))
}

// ---------- geometry ----------

thread_local! {
    static PLACEMENT_SCALE: std::cell::Cell<f64> = const { std::cell::Cell::new(1.0) };
    static STROKES_CUT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The warning for brush art cut at the stroke limit ([`strokes_cut`]).
pub const STROKE_CUT: &str = "a brush stroke is missing art on part of its path because it reached the limit of 2,000,000 anchors or objects";

/// The count on this thread increases each time the stroke limit refuses a piece of brush art.
/// Compare the count before and after drawing to detect a cut ([`STROKE_CUT`]).
/// Art refused at a caller's own limit ([`stroke_pieces_within`]) does not count.
pub fn strokes_cut() -> u64 {
    STROKES_CUT.get()
}

/// Puts [`strokes_cut`] back to an earlier `count`, for art that is only measured.
pub fn restore_strokes_cut(count: u64) {
    STROKES_CUT.set(count);
}

/// The brush counts and scale of a thread, carried to another thread that draws part of an operation's art
/// ([`vectorcraft_doc::depth::with_deep_stack`]): read with [`carried`], put with [`Carried::set`].
#[derive(Clone, Copy)]
pub struct Carried {
    placement_scale: f64,
    strokes_cut: u64,
}

/// The brush counts and scale of this thread.
pub fn carried() -> Carried {
    Carried { placement_scale: PLACEMENT_SCALE.get(), strokes_cut: STROKES_CUT.get() }
}

impl Carried {
    /// Puts these counts and scale on the calling thread.
    pub fn set(&self) {
        PLACEMENT_SCALE.set(self.placement_scale);
        STROKES_CUT.set(self.strokes_cut);
    }
}

/// What `make` returns, with [`strokes_cut`] left as it was: for brush art that is measured or searched
/// and may not be shown. Drawing the art counts its cuts.
pub fn without_counting_cuts<R>(make: impl FnOnce() -> R) -> R {
    struct Restore(u64);
    impl Drop for Restore {
        fn drop(&mut self) {
            restore_strokes_cut(self.0);
        }
    }
    let _restore = Restore(strokes_cut());
    make()
}

/// Records a piece refused at the stroke limit ([`strokes_cut`]).
fn note_cut_stroke() {
    STROKES_CUT.set(STROKES_CUT.get().wrapping_add(1));
}

/// Maximum magnification used to refine brush geometry.
const MAX_PLACEMENT_SCALE: f64 = 256.0;

/// Stretch of a placed stroke, rounded up in sixteenths of an octave for caching.
pub fn placement_scale(transform: craft_geom::Affine) -> f64 {
    let stretch = vectorcraft_doc::image_quad::max_stretch(transform).clamp(1.0, MAX_PLACEMENT_SCALE);
    ((stretch.log2() * 16.0).ceil() / 16.0).exp2().clamp(1.0, MAX_PLACEMENT_SCALE)
}

/// Refine calligraphic and bristle outlines at `scale`, measured from the stroke's space to its output.
pub fn with_placement_scale<R>(scale: f64, generate: impl FnOnce() -> R) -> R {
    struct Restore(f64);
    impl Drop for Restore {
        fn drop(&mut self) {
            PLACEMENT_SCALE.set(self.0);
        }
    }

    let _restore = Restore(PLACEMENT_SCALE.replace(if scale.is_finite() { scale.clamp(1.0, MAX_PLACEMENT_SCALE) } else { 1.0 }));
    generate()
}

/// Flattening tolerance for brush geometry, relative to its size.
fn tolerance(scale: f64) -> f64 {
    (0.02 * scale).clamp(0.01, 0.25)
}

/// Evaluate a stroke and its group blend for drawing on a print plate.
pub fn drawing_pieces(
    doc: &Document,
    brush: &Brush,
    path: &BezPath,
    stroke: &StrokeLayer,
    plate: Option<&vectorcraft_doc::BrushPlate>,
) -> (Vec<Node>, BlendMode) {
    drawing_pieces_at(doc, brush, path, stroke, plate, craft_geom::Vec2::ZERO)
}

/// Evaluate a brush on geometry rebased by a writer, using the offset when computing its seed.
pub fn drawing_pieces_at(
    doc: &Document,
    brush: &Brush,
    path: &BezPath,
    stroke: &StrokeLayer,
    plate: Option<&vectorcraft_doc::BrushPlate>,
    origin: craft_geom::Vec2,
) -> (Vec<Node>, BlendMode) {
    drawing_pieces_with_source(doc, brush, path, stroke, plate, origin, None)
}

/// Evaluate rebased geometry with the source path when the writer retained it.
pub fn drawing_pieces_with_source(
    doc: &Document,
    brush: &Brush,
    path: &BezPath,
    stroke: &StrokeLayer,
    plate: Option<&vectorcraft_doc::BrushPlate>,
    origin: craft_geom::Vec2,
    source_path: Option<&BezPath>,
) -> (Vec<Node>, BlendMode) {
    let mut used = 0;
    let mut budget = BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
    drawing_pieces_with_budget(doc, brush, path, stroke, plate, (origin, source_path), &mut budget)
}

/// The writer's symbol budget for expanding the source art of brush stamps.
pub struct BrushSymbolBudget<'a> {
    pub used: &'a mut u64,
    pub limit: u64,
    pub depth_limit: usize,
    pub left_out: bool,
    /// Applies live effects where the pieces are placed, in their own colors before plate conversion.
    /// Without it the pieces keep their effects live.
    pub effects: Option<&'a dyn Fn(Vec<Node>) -> Vec<Node>>,
}

impl<'a> BrushSymbolBudget<'a> {
    /// Track expanded symbol art against `limit`, starting with the nodes already `used`.
    pub fn new(used: &'a mut u64, limit: u64) -> Self {
        Self { used, limit, depth_limit: vectorcraft_doc::depth::MAX_DRAWN_DEPTH, left_out: false, effects: None }
    }
}

/// Evaluate a brush stroke and charge the writer for any symbol art it expands.
pub fn drawing_pieces_with_budget(
    doc: &Document,
    brush: &Brush,
    path: &BezPath,
    stroke: &StrokeLayer,
    plate: Option<&vectorcraft_doc::BrushPlate>,
    geometry: (craft_geom::Vec2, Option<&BezPath>),
    budget: &mut BrushSymbolBudget<'_>,
) -> (Vec<Node>, BlendMode) {
    let source = plate.and(stroke.plate_source.as_deref()).map(|paint| StrokeLayer { paint: paint.clone(), ..stroke.clone() });
    let (origin, source_path) = geometry;
    stroke_pieces_at(doc, brush, path, source.as_ref().unwrap_or(stroke), plate, (origin, source_path, None), (budget, &mut warp::Room::All))
}

/// The random values that a stroke's brush art takes and the anchors it has so far, carried from one
/// contour of its path to the next ([`contour_pieces`]).
#[derive(Default)]
pub struct ContourValues {
    seed: Option<u64>,
    rng: Option<track::Rng>,
    anchors: usize,
}

/// [`stroke_pieces`] of `contour`, a contour of `path`, where they lie when the brush draws `path`
/// whole: its random values come from the whole path, and the contours share its limit on anchors.
/// Call it for each contour in order with the same `values`. The random colors of a scatter brush's
/// copies are not those of the whole path.
pub fn contour_pieces(
    doc: &Document,
    brush: &Brush,
    path: &BezPath,
    contour: &BezPath,
    stroke: &StrokeLayer,
    values: &mut ContourValues,
) -> Vec<Node> {
    // The brush draws nothing along a path that reaches too far, so nothing along its near contours.
    if track::past_drawing(path) {
        return vec![];
    }
    let mut used = 0;
    let mut budget = BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
    let geometry = (craft_geom::Vec2::ZERO, Some(path), Some(values));
    stroke_pieces_at(doc, brush, contour, stroke, None, geometry, (&mut budget, &mut warp::Room::All)).0
}

/// Filled art for one brushed stroke along `bp`, in `doc`. Pieces are in document space with id
/// 0, and never draw a brushed stroke (so they never recurse): their own strokes carry no brush,
/// and what they draw by name that would draw one is left out ([`leave_out_brushed`]). The clipping
/// path of each clip in them is on top, marked, as in a document.
/// Stroke-level opacity/blend are the caller's job (`StrokeLayer::opacity`). The stroke's own
/// brush settings ([`StrokeLayer::brush_options`]) replace the brush's values
/// ([`Brush::with_stroke_options`]); settings that do not read draw the brush as it is.
pub fn stroke_pieces(doc: &Document, brush: &Brush, bp: &BezPath, stroke: &StrokeLayer) -> Vec<Node> {
    drawing_pieces(doc, brush, bp, stroke, None).0
}

/// [`stroke_pieces`] of a brush with art of its own ([`Brush::has_art`]) for a caller that looks at
/// no more than `left` objects, anchors and bytes of type ([`type_size`]): the pieces come off it as
/// they are made, and none is made once it is 0. The last piece can hold more than was left.
pub fn stroke_pieces_within(doc: &Document, brush: &Brush, bp: &BezPath, stroke: &StrokeLayer, left: &mut usize) -> Vec<Node> {
    pieces_in_room(doc, brush, bp, stroke, warp::Room::Size(left))
}

/// The objects, anchors and bytes of type that `piece` takes off the count in [`stroke_pieces_within`].
pub fn piece_size(piece: &Node) -> usize {
    let mut left = usize::MAX;
    warp::Room::Size(&mut left).charge(piece, || warp::anchors_of(piece));
    usize::MAX - left
}

/// [`stroke_pieces_within`] for a caller that counts the lines placing the gradients of the pieces too
/// ([`vectorcraft_doc::live::paint_lines`]): they come off `left` with the anchors.
pub fn stroke_pieces_within_lines(doc: &Document, brush: &Brush, bp: &BezPath, stroke: &StrokeLayer, left: &mut usize) -> Vec<Node> {
    pieces_in_room(doc, brush, bp, stroke, warp::Room::SizeWithLines(left))
}

/// [`stroke_pieces`] of `brush` as far as there is `room` for them.
fn pieces_in_room(doc: &Document, brush: &Brush, bp: &BezPath, stroke: &StrokeLayer, mut room: warp::Room<'_>) -> Vec<Node> {
    let mut used = 0;
    let mut budget = BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
    stroke_pieces_at(doc, brush, bp, stroke, None, (craft_geom::Vec2::ZERO, None, None), (&mut budget, &mut room)).0
}

/// What [`stroke_pieces_within_objects`] may still make. No piece is made once any of it is 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PieceRoom {
    /// Objects the pieces draw, those of their opacity masks' art included and those left out for
    /// drawing a brushed stroke ([`draws_brushed`]) excluded.
    pub objects: usize,
    /// Objects of the brush's art copied to make the pieces, whether or not a piece keeps them.
    pub copied: usize,
    /// Anchors of the pieces' paths, and the points of the meshes and envelopes, the bytes of type
    /// ([`type_size`]) and the anchors of type paths and blend spines in the art copied. The masks of
    /// instances that a piece leaves out for drawing a brushed stroke count, as they are copied and
    /// moved with the piece before that.
    pub points: usize,
}

impl PieceRoom {
    /// Whether there is no room for another piece.
    pub fn spent(&self) -> bool {
        self.objects == 0 || self.copied == 0 || self.points == 0
    }
}

/// [`stroke_pieces_within`] for a caller that limits the objects drawn apart from the work of making
/// them. The brush's art comes off `left` before each piece is made of it, and what the piece draws
/// after. The last piece can hold more than was left. None is made of a brush whose art is left out
/// whole. `known` holds what [`draws_brushed`] found of `doc` for earlier strokes.
pub fn stroke_pieces_within_objects(
    doc: &Document,
    brush: &Brush,
    bp: &BezPath,
    stroke: &StrokeLayer,
    left: &mut PieceRoom,
    known: &mut Known,
) -> Vec<Node> {
    if brush.has_art() && brush.art().into_iter().all(|art| instance_draws_brushed(doc, art, known)) {
        return vec![];
    }
    let mut used = 0;
    let mut budget = BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
    let mut room = warp::Room::Objects { left, doc, known };
    stroke_pieces_at(doc, brush, bp, stroke, None, (craft_geom::Vec2::ZERO, None, None), (&mut budget, &mut room)).0
}

/// A count of what a stroke takes to draw that ended without a result ([`draw_count`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CountStopped {
    /// The work the counting itself did: the path's subpaths, segments and flattened points it went
    /// through, and for an Art brush the objects, subpaths, segments and flattened points of the art
    /// along each run, and the points counted for outlining its strokes. This is less than the count
    /// where one point stands for many, as each does of a nib sampled along the path.
    pub used: usize,
}

/// At least as many objects and points as drawing `brush` along `bp` for `stroke` works out, counted
/// before any of it is drawn, and at least as many anchors as it then has. The strokes in an Art
/// brush's art are outlined to count the points of their outlines, once a count of their segments and
/// dashes leaves room for it. [`CountStopped`] when it is more than `most`, past which nothing is
/// counted, and for a brush this doesn't count: one other than a Calligraphic or an Art brush, or an
/// Art brush whose art has strokes that may draw ([`strokes_draw`]) and don't bend along `bp`
/// ([`strokes_bend`]), opacity masks or objects other than paths, compound paths and groups.
pub fn draw_count(brush: &Brush, bp: &BezPath, stroke: &StrokeLayer, most: usize) -> Result<usize, CountStopped> {
    use kurbo::PathEl;
    let brush = with_stroke_settings(brush, stroke);
    // What each flattened point adds, what each end of a segment and each subpath add besides, and
    // the tolerance the path is flattened to.
    let (each, joint, subpath, tol) = match &brush.kind {
        BrushKind::Calligraphic(c) => {
            // A nib that changes is sampled along the path.
            let samples = if calli::nib_varies(c, stroke) { calli::MAX_STEPS as usize } else { 0 };
            // One that takes its size from a width profile is sampled at the profile's points too, up to
            // two each and two at a closed path's start, with their copies a turn either way
            // ([`warp::profile_marks`]).
            let marks = warp::active_profile(stroke).map_or(0, |p| 6 * (p.points.len() + 1));
            // Each point, each of up to 19 directions fanned in at a corner and each sample has an
            // anchor on both sides; the caps have 15 each.
            let seed = track::seed_of(bp, &brush.name, craft_geom::Vec2::ZERO);
            (2, 2 * 19, 2 * (samples + marks) + 32, calli::path_tolerance(c, stroke_weight(stroke), stroke, seed))
        }
        // The path itself, with the points of a width profile and their copies a turn either way on
        // each subpath. The art along it is counted below.
        BrushKind::Art(_) => (1, 0, 3 * stroke.profile.as_ref().map_or(0, |p| p.points.len()), warp::TRACK_TOL),
        _ => return Err(CountStopped { used: 0 }),
    };
    let fans = matches!(brush.kind, BrushKind::Calligraphic(_));
    let (mut count, mut used) = (0usize, 0usize);
    let mut from = craft_geom::Point::ZERO;
    let mut start = from;
    for el in bp.iter() {
        let mut points = 1usize;
        // The directions fanned in at the corners a curve has between its ends, where it is flattened to
        // so few points that it turns sharply at them.
        let mut fanned = 0usize;
        let extra = if matches!(el, PathEl::MoveTo(_)) { subpath } else { joint };
        if matches!(el, PathEl::QuadTo(..) | PathEl::CurveTo(..)) {
            points = 0;
            let (mut last, mut along) = (from, None);
            craft_geom::flatten([PathEl::MoveTo(from), el], tol, |to| {
                points += 1;
                if let PathEl::LineTo(p) = to
                    && fans
                    && last.distance(p) >= track::SAME_POINT
                {
                    let next = track::unit(p - last);
                    fanned += along.map_or(0, |along| calli::fanned(along, next));
                    (last, along) = (p, Some(next));
                }
            });
        }
        used = used.saturating_add(points);
        count = count.saturating_add((points + fanned).saturating_mul(each)).saturating_add(extra);
        if count > most {
            return Err(CountStopped { used });
        }
        from = match el {
            PathEl::MoveTo(p) => {
                start = p;
                p
            }
            PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => p,
            PathEl::ClosePath => start,
        };
    }
    match &brush.kind {
        BrushKind::Art(a) => match warp::art_count(a, bp, stroke_weight(stroke), stroke, most - count) {
            Ok(art) => Ok(count + art),
            Err(stopped) => Err(CountStopped { used: used.saturating_add(stopped.used) }),
        },
        _ => Ok(count),
    }
}

/// Whether any track can draw a pattern brush's start or end tile.
pub fn pattern_has_open_tracks(bp: &BezPath) -> bool {
    warp::pattern_has_open_tracks(bp)
}

/// Returns whether any track of `bp` reaches the scatter brush's first copy position, half a step
/// from the start of the track. For size and spacing, Fixed uses the first value, pen modes
/// interpolate between the two values using the pen at the start of the track, and Random uses
/// the smallest value in its range. `art_width` comes from [`scatter_art_width`]. The stroke's
/// own brush settings apply as in [`stroke_pieces`]. Other brush kinds return true.
pub fn scatter_places_copy(brush: &Brush, art_width: f64, bp: &BezPath, stroke: &StrokeLayer) -> bool {
    if let Some((stroke, placed)) = file_stroke(stroke) {
        return scatter_places_copy(brush, art_width, &(placed.inverse() * bp), &stroke);
    }
    let brush = with_stroke_settings(brush, stroke);
    let BrushKind::Scatter(s) = &brush.kind else { return true };
    warp::scatter_can_place(s, art_width, bp, stroke_weight(stroke), stroke)
}

/// The farthest that `brush` can paint past `bp` with any random values: they come from where the
/// path lies, so the same path drawn elsewhere takes others. `art_box` measures the artwork of a
/// scatter brush with its effects, and gives `None` for artwork that paints nothing. The stroke's
/// own brush settings apply as in [`stroke_pieces`]. `None` for a brush without random values and
/// when the brush draws nothing along `bp`.
pub fn random_reach(brush: &Brush, bp: &BezPath, stroke: &StrokeLayer, art_box: impl FnOnce(&Node) -> Option<Rect>) -> Option<f64> {
    random_reach_measured(brush, bp, stroke, None, None, art_box)
}

/// [`random_reach`] with inline graphics in brush art sized by `doc`.
pub fn random_reach_in(
    doc: &Document,
    brush: &Brush,
    bp: &BezPath,
    stroke: &StrokeLayer,
    art_box: impl FnOnce(&Node) -> Option<Rect>,
) -> Option<f64> {
    random_reach_measured(brush, bp, stroke, Some(doc), None, art_box)
}

fn random_reach_measured(
    brush: &Brush,
    bp: &BezPath,
    stroke: &StrokeLayer,
    doc: Option<&Document>,
    left: Option<&mut usize>,
    art_box: impl FnOnce(&Node) -> Option<Rect>,
) -> Option<f64> {
    if let Some((stroke, placed)) = file_stroke(stroke) {
        let reach = random_reach_measured(brush, &(placed.inverse() * bp), &stroke, doc, left, art_box)?;
        return Some(reach * vectorcraft_doc::image_quad::max_stretch(placed));
    }
    let brush = with_stroke_settings(brush, stroke);
    let w = stroke_weight(stroke);
    let drawn = || !track::tracks(bp, tolerance(w)).is_empty();
    match &brush.kind {
        BrushKind::Calligraphic(c) => calli::random_reach(c, w, stroke).filter(|_| drawn()),
        BrushKind::Bristle(b) => drawn().then(|| calli::bristle_reach(b, w, stroke)),
        BrushKind::Scatter(s) => warp::random_reach(s, bp, w, stroke, doc, left, art_box),
        BrushKind::Art(_) | BrushKind::Pattern(_) => None,
    }
}

/// Whether `stroke` of `n` is drawn along the path of `n` as it is stored: it follows no mounted path, and neither the
/// object nor the stroke has visible effects, which can change the path.
fn follows_own_path(n: &Node, stroke: &StrokeLayer) -> bool {
    let reshapes = |effects: &[Effect]| effects.iter().any(|e| e.visible);
    !reshapes(&n.appearance.effects) && !reshapes(&stroke.effects) && n.extras().mounted_stroke_path.is_none()
}

/// The brush a stroke draws with: the stroke's own brush settings replace the brush's values,
/// and settings that do not read leave the brush as it is.
fn with_stroke_settings<'a>(brush: &'a Brush, stroke: &StrokeLayer) -> std::borrow::Cow<'a, Brush> {
    if stroke.brush_options.is_empty() {
        return std::borrow::Cow::Borrowed(brush);
    }
    brush.with_stroke_options(&stroke.brush_options).map_or(std::borrow::Cow::Borrowed(brush), std::borrow::Cow::Owned)
}

fn stroke_weight(stroke: &StrokeLayer) -> f64 {
    if stroke.width > 0.0 { stroke.width } else { 1.0 }
}

/// Stroke `stroke` of the art of a placed file as that file has it, and the transform that places it:
/// the canvas makes the file's brush art in the file's own coordinates and then transforms it, so a
/// nib turns with the file and random values stay. `None` for a stroke that lies in the coordinates
/// of its path ([`StrokeLayer::brush_space`]).
pub(crate) fn file_stroke(stroke: &StrokeLayer) -> Option<(StrokeLayer, Affine)> {
    stroke.brush_placement.as_ref()?;
    let placed = *stroke.brush_space.as_deref()?;
    let back = placed.inverse();
    if placed == Affine::IDENTITY || !placed.is_finite() || !back.is_finite() {
        return None;
    }
    let own = StrokeLayer { brush_space: None, ..stroke.clone() };
    let look = Appearance { items: vec![AppearanceItem::Stroke(own)], ..Appearance::default() };
    let mut holder = Node::path(NodeId(0), craft_geom::PathData::default(), look);
    vectorcraft_doc::placed_document::place_file_art(&mut holder, back);
    match holder.appearance.items.first() {
        Some(AppearanceItem::Stroke(own)) => Some((own.clone(), placed)),
        _ => None,
    }
}

/// Whether `path` has a segment with a length, which the art of a brush follows.
fn has_length(path: &BezPath) -> bool {
    path.segments().any(|segment| {
        let curve = segment.to_cubic();
        [curve.p1, curve.p2, curve.p3].iter().any(|p| p.distance(curve.p0) > 1e-9)
    })
}

/// `path` as `stroke` has it in the coordinates its art is made in ([`file_stroke`]).
fn path_in_file<'a>(stroke: &StrokeLayer, path: &'a BezPath) -> std::borrow::Cow<'a, BezPath> {
    file_stroke(stroke).map_or(std::borrow::Cow::Borrowed(path), |(_, placed)| std::borrow::Cow::Owned(placed.inverse() * path))
}

/// `path`, transformed back into its file, without the rounding of the transforms: each coordinate at
/// the nearest multiple of 2⁻³² pt. The random values start from the coordinates in steps of 1/64 pt,
/// and a coordinate halfway between two steps takes the same one as in the file.
fn settled(path: &BezPath) -> BezPath {
    const STEPS: f64 = 4_294_967_296.0;
    let at = |p: craft_geom::Point| craft_geom::Point::new((p.x * STEPS).round() / STEPS, (p.y * STEPS).round() / STEPS);
    let settle = |el: &kurbo::PathEl| match *el {
        kurbo::PathEl::MoveTo(p) => kurbo::PathEl::MoveTo(at(p)),
        kurbo::PathEl::LineTo(p) => kurbo::PathEl::LineTo(at(p)),
        kurbo::PathEl::QuadTo(a, p) => kurbo::PathEl::QuadTo(at(a), at(p)),
        kurbo::PathEl::CurveTo(a, b, p) => kurbo::PathEl::CurveTo(at(a), at(b), at(p)),
        kurbo::PathEl::ClosePath => kurbo::PathEl::ClosePath,
    };
    path.elements().iter().map(settle).collect()
}

/// [`pieces_along`] of a stroke as its placed file has it, transformed to where the file is placed
/// ([`file_stroke`]). A source path is in the coordinates that `origin` moves the path from.
fn stroke_pieces_at(
    doc: &Document,
    brush: &Brush,
    bp: &BezPath,
    stroke: &StrokeLayer,
    plate: Option<&vectorcraft_doc::BrushPlate>,
    (origin, source_path, values): (craft_geom::Vec2, Option<&BezPath>, Option<&mut ContourValues>),
    work: (&mut BrushSymbolBudget<'_>, &mut warp::Room<'_>),
) -> (Vec<Node>, BlendMode) {
    use vectorcraft_doc::placed_document::place_file_art;

    let Some((stroke, placed)) = file_stroke(stroke) else {
        return pieces_along(doc, brush, bp, stroke, plate, (origin, source_path, values), work);
    };
    let back = placed.inverse();
    let own = back * bp;
    let source = source_path.map_or_else(|| own.clone(), |source| back * Affine::translate(-origin) * source);
    let source = settled(&source);
    let geometry = (craft_geom::Vec2::ZERO, Some(&source), values);
    let (budget, room) = work;
    // Effects use the placed size. Ink conversion still happens in file coordinates.
    let effects = budget.effects.map(|effects| {
        move |pieces: Vec<Node>| {
            let mut shown = pieces.clone();
            for piece in &mut shown {
                place_file_art(piece, placed);
            }
            let mut baked = effects(shown.clone());
            if baked == shown {
                return pieces;
            }
            for piece in &mut baked {
                place_file_art(piece, back);
            }
            baked
        }
    });
    let mut file_budget = BrushSymbolBudget {
        used: budget.used,
        limit: budget.limit,
        depth_limit: budget.depth_limit,
        left_out: budget.left_out,
        effects: effects.as_ref().map(|effects| effects as &dyn Fn(Vec<Node>) -> Vec<Node>),
    };
    let (mut pieces, blend) = pieces_along(doc, brush, &own, &stroke, plate, geometry, (&mut file_budget, room));
    budget.left_out = file_budget.left_out;
    for piece in &mut pieces {
        place_file_art(piece, placed);
    }
    (pieces, blend)
}

fn pieces_along(
    doc: &Document,
    brush: &Brush,
    bp: &BezPath,
    stroke: &StrokeLayer,
    plate: Option<&vectorcraft_doc::BrushPlate>,
    (origin, source_path, values): (craft_geom::Vec2, Option<&BezPath>, Option<&mut ContourValues>),
    (budget, room): (&mut BrushSymbolBudget<'_>, &mut warp::Room<'_>),
) -> (Vec<Node>, BlendMode) {
    let w = stroke_weight(stroke);
    let owner = stroke.brush_placement.as_deref().and_then(|key| doc.placed_brush_owner(key));
    let owner = owner.as_deref().unwrap_or(doc);
    let brush = with_stroke_settings(brush, stroke);
    // No layout for a brush whose art there is no room for.
    let brush = if room.takes_none(&brush.art()) { brush } else { with_laid_out_type(doc, brush) };
    let brush = brush.as_ref();
    let name = brush.name.as_str();
    let salt = seed_name(owner, name);
    let mut own = ContourValues::default();
    let ContourValues { seed, rng, anchors } = values.unwrap_or(&mut own);
    let mut stroke_seed = || {
        *seed.get_or_insert_with(|| match source_path {
            Some(source) => track::seed_of(source, salt, craft_geom::Vec2::ZERO),
            None => track::seed_of(bp, salt, origin),
        })
    };
    let mut out = match &brush.kind {
        BrushKind::Calligraphic(c) => calli::calligraphic(c, bp, w, stroke, stroke_seed(), PLACEMENT_SCALE.get(), anchors),
        BrushKind::Bristle(b) => {
            let rng = rng.get_or_insert_with(|| track::Rng::new(stroke_seed()));
            calli::bristle(b, bp, w, stroke, rng, PLACEMENT_SCALE.get(), anchors)
        }
        BrushKind::Art(a) => warp::art(a, bp, w, stroke, origin, anchors, room),
        BrushKind::Scatter(s) => warp::scatter(s, bp, w, stroke, rng.get_or_insert_with(|| track::Rng::new(stroke_seed())), anchors, room),
        BrushKind::Pattern(p) => warp::pattern(p, bp, w, stroke, origin, anchors, room),
    };
    let colorization = brush.kind.colorization();
    // Attribution follows only solid paints that colorization changes. Gradient and pattern
    // paints keep their own inks, and omitted pieces are never reported by the exporter.
    fn attribute(n: &mut Node, sources: &vectorcraft_doc::PaintSources, mode: Colorization) {
        let used = |paint: &Paint| paint.color().is_some_and(|c| colorize::uses_stroke(&c, mode)).then(|| sources.clone()).flatten();
        for item in &mut n.appearance.items {
            if matches!(item.paint(), Paint::Solid { .. }) {
                match item {
                    AppearanceItem::Fill(f) => f.source_inks = used(&f.paint),
                    AppearanceItem::Stroke(s) => s.source_inks = used(&s.paint),
                }
            }
        }
        if let NodeKind::Text(t) = &mut n.kind {
            for run in &mut t.runs {
                if matches!(run.style.fill, Paint::Solid { .. }) {
                    run.style.fill_source_inks = used(&run.style.fill);
                }
                if matches!(run.style.stroke, Paint::Solid { .. }) {
                    run.style.stroke_source_inks = used(&run.style.stroke);
                }
            }
        }
        for child in n.children_mut().into_iter().flatten() {
            attribute(Arc::make_mut(child), sources, mode);
        }
    }
    let uses_color = matches!(stroke.paint, Paint::Solid { .. })
        && (colorization != Colorization::None || matches!(brush.kind, BrushKind::Calligraphic(_) | BrushKind::Bristle(_)));
    let sources = vectorcraft_doc::symbol_overrides::paint_sources(&stroke.paint, &stroke.source_inks);
    for n in &mut out {
        if uses_color {
            attribute(n, &sources, colorization);
        }
        colorize(n, colorization, &stroke.paint);
    }
    // One piece per copy, in the order the copies run along the path.
    if let BrushKind::Scatter(s) = &brush.kind {
        if s.hue_jitter > 0.0 {
            colorize::jitter_hues(&mut out, s.hue_jitter, stroke_seed());
        }
        if s.saturation_jitter > 0.0 {
            colorize::jitter_saturations(&mut out, s.saturation_jitter, stroke_seed());
        }
        if s.brightness_jitter > 0.0 {
            colorize::jitter_brightnesses(&mut out, s.brightness_jitter, stroke_seed());
        }
    }
    match room {
        warp::Room::Objects { known, .. } => leave_out_brushed(doc, &mut out, known),
        warp::Room::All | warp::Room::Size(_) | warp::Room::SizeWithLines(_) => leave_out_brushed(doc, &mut out, &mut Known::new()),
    }
    // As art in a document: each clip's clipping path on top, marked, wherever the brush keeps it.
    for n in out.iter_mut().filter(|n| n.children().is_some() || n.extras().mask.is_some()) {
        n.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    }
    let overprints = stroke.overprint && stroke.blend == BlendMode::Normal;
    if let Some(plate) = plate.filter(|plate| (overprints || plate.replaces_ink()) && plate.has_source_symbols()) {
        vectorcraft_doc::live::with_generation_budget(vectorcraft_doc::live::MAX_GENERATED, || {
            for piece in &mut out {
                materialize_brush_symbols(piece, doc, plate, budget, overprints, 0);
            }
        });
    }
    // Stored brush art still has source-space patterns and unlinked masks. Calligraphic and
    // bristle pieces copy the stroke paint, whose pattern has already been rebased.
    if origin != craft_geom::Vec2::ZERO && !matches!(brush.kind, BrushKind::Calligraphic(_) | BrushKind::Bristle(_)) {
        for piece in &mut out {
            vectorcraft_doc::placed_document::rebase_materialized_art(piece, origin);
        }
    }
    if let Some(effects) = budget.effects {
        out = effects(out);
    }
    let mut blend = stroke.blend;
    if let Some(plate) = plate {
        // Before the overprints: a paint whose mode becomes Normal overprints as any other.
        if plate.is_spot_ink() {
            for piece in &mut out {
                vectorcraft_doc::inks::tree_blends_on_spot_ink(piece);
            }
        }
        if overprints && plate.replaces_ink() {
            for piece in &mut out {
                mark_brush_overprints(piece);
                use_overprinting_files(piece, plate);
            }
        } else if overprints {
            // Classify the generated paints while they still carry their source inks. Once
            // separated, a color with no ink on this plate also looks like paper white.
            let discards_white = |paint: &Paint| plate.discards_white(paint);
            if out.iter().any(|piece| brush_has_knockout(piece, &discards_white)) {
                for piece in &mut out {
                    darken_brush_paints(piece, &discards_white);
                }
            } else {
                blend = BlendMode::Darken;
            }
        }
        for piece in &mut out {
            plate.convert(piece);
        }
        // Brush art can overprint by itself, also where its stroke doesn't.
        if plate.is_drawn() {
            for piece in out.iter_mut().filter(|piece| vectorcraft_doc::overprint::any_overprints(piece)) {
                let mut art = Arc::new(piece.clone());
                vectorcraft_doc::overprint::darken_uneven_overprints(&mut art, &doc.images, &|_| false);
                *piece = Arc::unwrap_or_clone(art);
            }
        }
    }
    (out, blend)
}

fn materialize_brush_symbols(
    n: &mut Node,
    doc: &Document,
    plate: &vectorcraft_doc::BrushPlate,
    budget: &mut BrushSymbolBudget<'_>,
    all: bool,
    depth: usize,
) {
    if !n.visible || n.opacity <= 0.0 {
        return;
    }
    if let NodeKind::SymbolInstance { symbol, xf } = &n.kind
        // Pattern overrides inherit the overprint of the paint they replace.
        && (all || plate.repaints_with_pattern(n))
        && let Some(source) = plate.source_symbol_art(symbol)
    {
        let map = doc.symbol_slice_map(symbol, *xf);
        let generated = map.map_or_else(|| source.count_with_masks() as u64, |map| map.most_placed(source, doc));
        let most = if map.is_some() { generated } else { source.count() as u64 };
        if depth >= budget.depth_limit
            || budget.used.saturating_add(most) > budget.limit
            || generated > vectorcraft_doc::MAX_SYMBOL_NODES
            || !vectorcraft_doc::live::charge_generated(generated as usize)
        {
            n.visible = false;
            budget.left_out = true;
            return;
        }
        if let Some(mut art) = vectorcraft_doc::charge_symbol_art(budget.used, most, || {
            let art = vectorcraft_doc::symbol_overrides::instance_art(source, n);
            let art = match map {
                Some(map) => map.place(&art, doc),
                None => {
                    let mut art = art;
                    art.transform(*xf, false);
                    art
                }
            };
            let count = if map.is_some() { art.count_with_masks() } else { art.count() } as u64;
            (art, count)
        }) {
            // Ordinary symbol drawing forces the placed definition root. The new group
            // must draw that root as a child while respecting its descendants' visibility.
            art.visible = true;
            materialize_brush_symbols(&mut art, doc, plate, budget, all, depth + 1);
            n.appearance.effects = vectorcraft_doc::symbol_overrides::art_effects(n);
            n.kind = NodeKind::Group { children: vec![Arc::new(art)], clip: false };
        } else {
            n.visible = false;
            budget.left_out = true;
        }
        return;
    }
    for child in n.children_mut().into_iter().flatten() {
        materialize_brush_symbols(Arc::make_mut(child), doc, plate, budget, all, depth);
    }
}

fn frame_paint_items(n: &Node) -> impl Iterator<Item = &AppearanceItem> {
    let frame = match &n.kind {
        NodeKind::Text(text) if n.extras().perspective.is_none() => text.type_path_appearance(),
        _ => None,
    };
    frame.into_iter().flat_map(|appearance| &appearance.items)
}

fn brush_paint_items(n: &mut Node) -> impl Iterator<Item = &mut AppearanceItem> {
    let frame = match &mut n.kind {
        NodeKind::Text(text) => text.type_path_paint.as_deref_mut(),
        _ => None,
    };
    n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|appearance| &mut appearance.items))
}

/// Make the art `n` of a stroke's brush ([`stroke_pieces`]) overprint as an overprinting stroke does:
/// its fills and strokes in Normal mode, colorized images and type. The art of a placed file is not in
/// `n`: a plate has a copy of the file for it ([`vectorcraft_doc::BrushPlate::overprinting_file`]).
pub fn mark_brush_overprints(n: &mut Node) {
    mark_own_overprints(n);
    for child in n.children_mut().into_iter().flatten() {
        mark_brush_overprints(Arc::make_mut(child));
    }
}

/// Place the copies whose art overprints ([`vectorcraft_doc::BrushPlate::overprinting_file`]) of the files
/// placed in `n`, the art of an overprinting stroke's brush.
fn use_overprinting_files(n: &mut Node, plate: &vectorcraft_doc::BrushPlate) {
    if let NodeKind::PlacedDocument(placed) = &mut n.kind
        && let Some(copy) = plate.overprinting_file(&placed.key)
    {
        placed.key = copy.to_owned();
    }
    for child in n.children_mut().into_iter().flatten() {
        use_overprinting_files(Arc::make_mut(child), plate);
    }
}

/// [`mark_brush_overprints`] for `n` alone, without the objects in it.
pub fn mark_own_overprints(n: &mut Node) {
    for item in brush_paint_items(n) {
        if item.blend() == BlendMode::Normal {
            *item.overprint_mut() = true;
        }
    }
    if matches!(n.kind, NodeKind::Image(_)) && n.extras().colorize.as_deref().is_some_and(|paint| !paint.is_none()) {
        n.extras_mut().colorize_overprint = true;
    }
    if let NodeKind::Text(text) = &mut n.kind {
        for run in &mut text.runs {
            run.style.overprint_fill = true;
            run.style.overprint_stroke = true;
        }
    }
}

/// Whether the brush draws any paper-white paint that must knock out, those in objects with a blend mode
/// of their own included.
fn brush_has_knockout(n: &Node, discards_white: &dyn Fn(&Paint) -> bool) -> bool {
    has_knockout(n, discards_white, true, false)
}

/// In preview, the piece root draws regardless of visibility, and whites in blended objects do not knock out.
fn has_knockout(n: &Node, discards_white: &dyn Fn(&Paint) -> bool, on_plate: bool, forced: bool) -> bool {
    if !(forced || n.visible) || n.opacity <= 0.0 || !on_plate && n.blend != BlendMode::Normal {
        return false;
    }
    match &n.kind {
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
            return vectorcraft_doc::split_clipping_path(children).is_some_and(|(clip, rest)| {
                let paint = clip.clip_paint();
                paint
                    .background
                    .iter()
                    .chain(&paint.fill)
                    .chain(&paint.stroke)
                    .chain(rest.map(Arc::as_ref))
                    .any(|n| has_knockout(n, discards_white, on_plate, false))
            });
        }
        NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } => {
            return children.iter().any(|c| has_knockout(c, discards_white, on_plate, false));
        }
        NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. } | NodeKind::Text(_) => {}
        _ => return false,
    }
    n.appearance.items.iter().chain(frame_paint_items(n)).any(|item| item_knocks_out(item, discards_white))
        || matches!(&n.kind, NodeKind::Text(t) if text_knocks_out(t, discards_white, on_plate))
}

/// In preview, white space and zero-width format controls knock out only where they draw a decoration.
fn text_knocks_out(t: &vectorcraft_doc::TextObject, discards_white: &dyn Fn(&Paint) -> bool, on_plate: bool) -> bool {
    // A soft hyphen shows where a line breaks after it.
    let blank = |c: char| c.is_whitespace() || c != '\u{AD}' && vectorcraft_text::is_format_control(c);
    let mut bars = None;
    t.runs.iter().enumerate().any(|(i, r)| {
        r.inline.is_none()
            && (r.style.fill_opacity > 0.0 && discards_white(&r.style.fill)
                || r.style.stroke_width > 0.0 && r.style.stroke_opacity > 0.0 && discards_white(&r.style.stroke))
            && (on_plate
                || !r.text.chars().all(blank)
                || (r.style.underline || r.style.strikethrough)
                    && bars
                        .get_or_insert_with(|| {
                            let db = vectorcraft_text::FontDb::global();
                            vectorcraft_text::decorations(&vectorcraft_text::layout(db, t), db, t)
                        })
                        .iter()
                        .any(|(run, _)| *run == i))
    })
}

/// Whether `item` paints in the Normal blend mode with a white that must knock out.
fn item_knocks_out(item: &AppearanceItem, discards_white: &dyn Fn(&Paint) -> bool) -> bool {
    item.visible()
        && item.opacity() > 0.0
        && item.blend() == BlendMode::Normal
        && !matches!(item, AppearanceItem::Stroke(s) if s.width <= 0.0)
        && discards_white(item.paint())
}

/// Give the fills and strokes of `n` in the Normal blend mode Darken, but for a white that must knock out.
fn darken_items(n: &mut Node, discards_white: &dyn Fn(&Paint) -> bool) {
    for item in brush_paint_items(n) {
        if item.paint().is_none() || discards_white(item.paint()) || item.blend() != BlendMode::Normal {
            continue;
        }
        match item {
            AppearanceItem::Fill(f) => f.blend = BlendMode::Darken,
            AppearanceItem::Stroke(s) => s.blend = BlendMode::Darken,
        }
    }
}

/// Where a brush has a knockout, composite its other paints individually in drawing order.
fn darken_brush_paints(n: &mut Node, discards_white: &dyn Fn(&Paint) -> bool) {
    if !n.visible || n.opacity <= 0.0 {
        return;
    }
    match &mut n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            for child in children {
                darken_brush_paints(Arc::make_mut(child), discards_white);
            }
        }
        _ => darken_brush_leaf(n, discards_white),
    }
}

/// Darken the paints of a brush leaf, or the whole object when it paints as one.
fn darken_brush_leaf(n: &mut Node, discards_white: &dyn Fn(&Paint) -> bool) {
    if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_)) {
        if n.blend == BlendMode::Normal {
            n.blend = BlendMode::Darken;
        }
        return;
    }
    darken_items(n, discards_white);
    if let NodeKind::Text(t) = &mut n.kind {
        for run in &mut t.runs {
            run.style.overprint_fill = !run.style.fill.is_none() && !discards_white(&run.style.fill);
            run.style.overprint_stroke = run.style.has_stroke() && !discards_white(&run.style.stroke);
        }
    }
}

/// Give the paints of `pieces`, the art of a brush on an overprinting stroke, the Darken blend mode that shows
/// them overprinting, each on its own: a paint without an ink leaves the art of the brush below it too. A white
/// that Discard White Overprint knocks out (`discards_white`) keeps its mode and covers what is below. In a
/// brush without such a white, an isolated or knockout group darkens as one picture. With one anywhere in the brush,
/// also in an object with a blend mode of its own or on white space, only the paints in the group darken, as in the
/// separations to PDF: in an isolated group they don't reach the art below, which the group covers. An object whose
/// effects make pixels or a solid of it (`remakes`), which are drawn over nothing, darkens as one picture unless it
/// holds such a white, and so does type, with its inline graphics and color glyphs: groups around it see the mode of
/// an object, not the overprint of its characters. An object with a blend mode of its own blends as one picture in
/// that mode. The root of a piece draws regardless of visibility.
pub fn darken_overprinting_art(pieces: &mut [Node], discards_white: &dyn Fn(&Paint) -> bool, remakes: &dyn Fn(&[Effect]) -> bool) {
    let whole_groups = !pieces.iter().any(|piece| brush_has_knockout(piece, discards_white));
    for piece in pieces {
        darken_art(piece, discards_white, remakes, whole_groups);
    }
}

/// [`darken_overprinting_art`] for `n`. With `whole_groups`, an isolated or knockout group darkens as one picture.
fn darken_art(n: &mut Node, discards_white: &dyn Fn(&Paint) -> bool, remakes: &dyn Fn(&[Effect]) -> bool, whole_groups: bool) {
    if n.opacity <= 0.0 || n.blend != BlendMode::Normal {
        return;
    }
    let one_picture = whole_groups && (n.isolate || n.knocks_out(false)) || remakes(&n.appearance.effects) || matches!(n.kind, NodeKind::Text(_));
    if one_picture && !art_knocks_out(n, discards_white) {
        n.blend = BlendMode::Darken;
        return;
    }
    match &mut n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
            for child in children {
                if child.visible {
                    darken_art(Arc::make_mut(child), discards_white, remakes, whole_groups);
                }
            }
            // The group's own fills and strokes.
            darken_items(n, discards_white);
        }
        _ => {
            darken_brush_leaf(n, discards_white);
            // An effect that changes shapes, or a perspective, draws the outlines of the characters. With one that
            // makes pixels or a solid of them too, the object covers what is below.
            let covers = remakes(&n.appearance.effects);
            if let NodeKind::Text(t) = &mut n.kind
                && !covers
            {
                t.runs.iter_mut().for_each(|run| run.style.outlines_darken = true);
            }
        }
    }
}

/// Whether a white that Discard White Overprint knocks out (`discards_white`) in `n`, art of a brush on an
/// overprinting stroke, covers what is below: one of its objects', or of a group's own fills and strokes. An
/// object with a blend mode of its own blends as one picture in that mode, so no white in it does.
pub fn art_knocks_out(n: &Node, discards_white: &dyn Fn(&Paint) -> bool) -> bool {
    fn group_paints(n: &Node, discards_white: &dyn Fn(&Paint) -> bool, forced: bool) -> bool {
        (forced || n.visible)
            && n.opacity > 0.0
            && n.blend == BlendMode::Normal
            && match &n.kind {
                NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                    n.appearance.items.iter().any(|item| item_knocks_out(item, discards_white))
                        || children.iter().any(|c| group_paints(c, discards_white, false))
                }
                _ => false,
            }
    }
    has_knockout(n, discards_white, false, true) || group_paints(n, discards_white, true)
}

/// A symbol (`false`) or pattern (`true`) of a document, by name: what art draws by name.
type Named<'a> = (bool, &'a str);

/// What [`draws_brushed`] found of each symbol and pattern of the same document so far.
pub type Known = HashMap<(bool, String), bool>;

/// The symbol an instance draws and the patterns that paint `n` (not its children).
fn named(n: &Node) -> impl Iterator<Item = Named<'_>> {
    let symbol = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => Some((false, symbol.as_str())),
        _ => None,
    };
    let patterns = vectorcraft_doc::swatches::node_paints(n).filter_map(|p| match p {
        Paint::Pattern { pattern, .. } => Some((true, pattern.as_str())),
        _ => None,
    });
    symbol.into_iter().chain(patterns)
}

/// Whether drawing the named symbol (`false`) or pattern (`true`) of `doc` draws a brushed stroke
/// in its art or in the art it draws by name. Brush expansion omits such instances and paints.
/// Reuse `known` for queries of the same document.
pub fn draws_brushed(doc: &Document, def: (bool, &str), known: &mut Known) -> bool {
    let key = (def.0, def.1.to_string());
    if let Some(&answer) = known.get(&key) {
        return answer;
    }
    let art = |(pattern, name): Named<'_>| -> Vec<&Node> {
        match pattern {
            false => doc.symbols.iter().filter(|s| s.name == name).take(1).map(|s| &*s.art).collect(),
            true => doc.pattern(name).map(|p| p.art.iter().map(|n| &**n).collect()).unwrap_or_default(),
        }
    };
    // Without recursion, each one looked at once: they may use one another without end.
    let (mut seen, mut stack) = (std::collections::HashSet::from([key.clone()]), art(def));
    // A brush name the library lacks draws a plain stroke ([`node_pieces`]), which runs no brush.
    let brushes = BrushLookup::default();
    let resolves = |n: &Node| {
        n.appearance
            .items
            .iter()
            .chain(frame_paint_items(n).filter(|i| !i.paint().is_none()))
            .any(|i| matches!(i, AppearanceItem::Stroke(s) if s.visible && brushes.stroke(doc, s).is_some()))
    };
    let mut answer = false;
    while let Some(n) = stack.pop() {
        if resolves(n) {
            answer = true;
            break;
        }
        stack.extend(n.children().into_iter().flatten().chain(n.extras().mask.as_ref().map(|m| &m.art)).map(|c| &**c));
        for other in named(n) {
            if seen.insert((other.0, other.1.to_string())) {
                stack.extend(art(other));
            }
        }
    }
    known.insert(key, answer);
    answer
}

/// Whether `n` is an instance that [`leave_out_brushed`] leaves out.
fn instance_draws_brushed(doc: &Document, n: &Node, known: &mut Known) -> bool {
    matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if draws_brushed(doc, (false, symbol.as_str()), known))
}

/// How many objects [`leave_out_brushed`] keeps of the piece `n`, counted as
/// [`Node::count_with_masks`] counts them.
fn kept_objects(doc: &Document, n: &Node, known: &mut Known) -> usize {
    if instance_draws_brushed(doc, n, known) {
        return 0;
    }
    let own = usize::from(!n.is_ruler_guide());
    let mask = n.extras().mask.as_ref().map(|m| &m.art);
    n.children().into_iter().flatten().chain(mask).fold(own, |count, c| count.saturating_add(kept_objects(doc, c, known)))
}

/// Leave out of brush pieces `nodes` what they draw by name that draws a brushed stroke
/// ([`draws_brushed`]): such an instance goes, such a pattern paint becomes no paint. A symbol or
/// pattern holding art stroked with the brush itself would draw the brush again, without end.
fn leave_out_brushed(doc: &Document, nodes: &mut Vec<Node>, known: &mut Known) {
    fn walk(doc: &Document, n: &mut Node, known: &mut Known) {
        for paint in vectorcraft_doc::swatches::node_paints_mut(n) {
            if let Paint::Pattern { pattern, .. } = paint
                && draws_brushed(doc, (true, pattern.as_str()), known)
            {
                *paint = Paint::None;
            }
        }
        if let Some(children) = n.children_mut() {
            children.retain(|c| !matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if draws_brushed(doc, (false, symbol.as_str()), known)));
            for c in children.iter_mut() {
                walk(doc, Arc::make_mut(c), known);
            }
        }
        // A mask's art is drawn too. Its root is filtered like any other node: a symbol instance
        // there that draws a brushed stroke would run the brush again from inside the mask, so the
        // mask goes, as such an instance goes from the pieces and their children.
        let rejected_root = matches!(
            n.extras().mask.as_ref().map(|m| &m.art.kind),
            Some(NodeKind::SymbolInstance { symbol, .. }) if draws_brushed(doc, (false, symbol.as_str()), known)
        );
        if rejected_root {
            n.extras_mut().mask = None;
        } else if n.extras().mask.is_some()
            && let Some(mask) = n.extras_mut().mask.as_mut()
        {
            walk(doc, Arc::make_mut(&mut mask.art), known);
        }
    }
    nodes.retain(|n| !matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if draws_brushed(doc, (false, symbol.as_str()), known)));
    for n in nodes.iter_mut() {
        walk(doc, n, known);
    }
}

/// `art`, a tile of a brush that a stroke of `doc` draws with, without what the stroke's pieces leave
/// out: the instances and pattern paints that draw a brushed stroke ([`draws_brushed`]). `None` when
/// that is all of it, or when the tile is at no opacity.
pub fn drawn_tile(doc: &Document, art: &Node) -> Option<Node> {
    if art.opacity <= 0.0 {
        return None;
    }
    let mut nodes = vec![art.clone()];
    leave_out_brushed(doc, &mut nodes, &mut Known::new());
    nodes.pop()
}

/// Pieces for every brushed stroke of `n` (a path or compound path), in appearance order.
/// A stroke's pieces share one isolated group when its opacity is below 1 or its blend is not Normal,
/// preserving each piece's own transparency. `None` if nothing is brushed.
pub fn node_pieces(doc: &Document, n: &Node) -> Option<Vec<Node>> {
    node_pieces_made(&BrushLookup::default(), doc, n, None)
}

/// [`node_pieces`] with the brushes of `doc` that `brushes` has already looked up, for a caller that
/// asks for the pieces of many objects and looks at no more than `left` of what brushes with art of
/// their own make ([`stroke_pieces_within`]).
pub fn node_pieces_within(brushes: &BrushLookup, doc: &Document, n: &Node, left: &mut usize) -> Option<Vec<Node>> {
    node_pieces_made(brushes, doc, n, Some(left))
}

fn node_pieces_made(brushes: &BrushLookup, doc: &Document, n: &Node, mut left: Option<&mut usize>) -> Option<Vec<Node>> {
    // The library is parsed for a stroke that names a brush, not for every path.
    if !n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some())) {
        return None;
    }
    let bp = node_bezpath(n)?;
    let mut out = vec![];
    let mut any = false;
    for item in &n.appearance.items {
        let AppearanceItem::Stroke(st) = item else { continue };
        let Some((b, st)) = brushes.resolved_stroke(doc, st) else { continue };
        if !st.visible || st.paint.is_none() {
            any = true;
            continue;
        }
        any = true;
        let pieces = match left.as_deref_mut() {
            Some(left) if b.has_art() => stroke_pieces_within(doc, &b, &bp, &st, left),
            _ => stroke_pieces(doc, &b, &bp, &st),
        };
        out.extend(composited(pieces, &st));
    }
    any.then_some(out)
}

/// `pieces`, what the brush of `st` draws, in one isolated group when the opacity of `st` is below 1
/// or its blend is not Normal.
fn composited(pieces: Vec<Node>, st: &StrokeLayer) -> Vec<Node> {
    if st.opacity >= 1.0 && st.blend == BlendMode::Normal {
        return pieces;
    }
    let mut row = Node::group(NodeId(0), pieces.into_iter().map(Arc::new).collect());
    row.opacity = st.opacity;
    row.blend = st.blend;
    row.isolate = true;
    vec![row]
}

/// The outline of a path or compound path as one BezPath.
pub fn node_bezpath(n: &Node) -> Option<BezPath> {
    match &n.kind {
        NodeKind::Path { path, .. } => Some(path.to_bezpath()),
        NodeKind::Compound { children, .. } => {
            let mut bp = BezPath::new();
            for c in children {
                if let Some(p) = c.path_data() {
                    bp.extend(p.to_bezpath());
                }
            }
            Some(bp)
        }
        _ => None,
    }
}

/// May stroke `s` draw something on a path that is one point: a cap, an arrowhead or a brush's art?
pub fn marks_a_point(s: &StrokeLayer) -> bool {
    s.cap != LineCap::Butt || s.start_arrow.is_some() || s.end_arrow.is_some() || s.brush.is_some()
}

/// Is `n` an object other than a group, such as a path or a compound path, with no length and no
/// height, which fills nothing?
pub fn points_alone(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Group { .. }) && n.geometric_bounds().is_none_or(|b| b.width().max(b.height()) <= 1e-9)
}

/// May a stroke of `n` draw something: one with a paint, unless it is plain on a path that is one
/// point ([`marks_a_point`], [`points_alone`])? A stroke that is hidden in `n` counts too.
pub fn strokes_draw(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if !s.paint.is_none() && (marks_a_point(s) || !points_alone(n))))
}

/// Does `n` have a stroke with a brush?
pub fn has_brush(n: &Node) -> bool {
    n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() && s.visible))
}

/// Whether the stroke draws with a brush that cannot take width profiles.
pub fn keeps_brush_size(lib: &[Brush], stroke: &StrokeLayer) -> bool {
    stroke.brush.as_deref().is_some_and(|name| lib.iter().any(|b| b.name == name && !b.kind.takes_width_profile()))
}

/// Expand a brushed path: a group of [the path with its fills and unbrushed strokes (if any
/// paint remains), the brush art…]. Ids are 0 (the caller re-ids). `None` if not brushed.
pub fn expand(doc: &Document, n: &Node) -> Option<Node> {
    expand_along(doc, n, [n])
}

/// [`expand`] of `n` with brush art made from the brushed paths it draws, in paint order.
pub fn expand_along<'a>(doc: &Document, n: &Node, drawn: impl IntoIterator<Item = &'a Node>) -> Option<Node> {
    let mut strokes = drawn.into_iter().filter_map(|path| node_pieces(doc, path));
    let mut pieces = strokes.next()?;
    pieces.extend(strokes.flatten());
    let mut children: Vec<Arc<Node>> = vec![];
    let mut base = n.clone();
    let brushes = BrushLookup::default();
    base.appearance.items.retain(|i| !matches!(i, AppearanceItem::Stroke(s) if brushes.stroke(doc, s).is_some()));
    // Visibility belongs to the replacement so showing it later also shows the editable base.
    base.visible = true;
    // Hidden paint still belongs to the editable base, even though it does not affect paint order.
    // So does a stroke of no weight whose effects draw, such as a Rasterize on white.
    let draws = |s: &StrokeLayer| s.width > 0.0 || AppearanceItem::Stroke(StrokeLayer { visible: true, ..s.clone() }).paints_without_input();
    let has_paint = base.appearance.items.iter().any(|i| match i {
        AppearanceItem::Fill(f) => !f.paint.is_none(),
        AppearanceItem::Stroke(s) => !s.paint.is_none() && draws(s),
    });
    if has_paint {
        base.id = NodeId(0);
        // Object transparency composites the whole replacement, including paint shown later.
        base.opacity = 1.0;
        base.blend = vectorcraft_color::BlendMode::Normal;
        base.isolate = false;
        base.knockout = Default::default();
        base.knockout_shape = false;
        base.extras_mut().mask = None;
        children.push(Arc::new(base));
    }
    children.extend(pieces.into_iter().map(Arc::new));
    let mut g = Node::group(NodeId(0), children);
    g.visible = n.visible;
    g.opacity = n.opacity;
    g.blend = n.blend;
    g.isolate = n.isolate;
    g.knockout = n.knockout;
    g.knockout_shape = n.knockout_shape;
    g.extras_mut().mask = n.extras().mask.clone();
    // The art of a graph's copy of a design is still that copy, so its mask follows the graph.
    if n.extras().graph_design_art {
        g.extras_mut().graph_design_art = true;
    }
    g.name = n.name.clone();
    Some(g)
}

/// A filled path node painted with `paint` (brush output).
pub(crate) fn filled(path: craft_geom::PathData, paint: &Paint) -> Node {
    Node::path(NodeId(0), path, Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(paint.clone()))], ..Default::default() })
}

/// A sample stroke for previews (a gentle S-curve in a `w`×`h` box).
pub fn preview_path(w: f64, h: f64) -> BezPath {
    let mut bp = BezPath::new();
    let (x0, x1) = (h * 0.5, w - h * 0.5);
    bp.move_to((x0, h * 0.5));
    bp.curve_to((x0 + (x1 - x0) * 0.35, h * 0.05), (x0 + (x1 - x0) * 0.65, h * 0.95), (x1, h * 0.5));
    bp
}

/// Union of the geometric bounds of `nodes`.
pub fn pieces_bounds(nodes: &[Node]) -> Option<Rect> {
    nodes.iter().fold(None, |acc, n| craft_geom::union_opt(acc, n.visual_bounds()))
}

#[cfg(test)]
mod tests;
