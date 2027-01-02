//! The document walk: each visible object is written into the page in paint order, in document
//! space (the page's first operator maps it onto PostScript's y-up space). Mirrors the PDF
//! writer's walk, without transparency.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::ops::RangeInclusive;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Point, Rect, Vec2};
use kurbo::Shape;
use vectorcraft_color::cms::PROCESS_PLATES;
use vectorcraft_color::cms::lab::{D50, Lab, XYZ_TO_SRGB, lab_to_roots, lab_to_srgb, roots_to_lab};
use vectorcraft_color::gradient::{RunColors, cut_stops};
use vectorcraft_color::{BlendMode, Color, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::cmyk::TooLarge;
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::inks::{process_plate, spot_color, stop_inks};
use vectorcraft_doc::overprint::DiscardWhite;
use vectorcraft_doc::pattern::{NESTED_OFF_PLATE_WARNING, NESTED_WARNING};
use vectorcraft_doc::separated::{InkPlate, PlatesStopped, Separated};
use vectorcraft_doc::{
    AppearanceItem, ColorMode, Document, ImageBlob, LineCap, LineJoin, Node, NodeKind, PatternDef, StrokeAlign, StrokeLayer, SymbolBoxes, TextObject,
    TextRun,
};
use vectorcraft_effects::contour::ContourRaster;
use vectorcraft_effects::stroke::{self, WrittenShape};
use vectorcraft_effects::{
    TILES_TOO_DETAILED, TILES_TOO_DETAILED_OFF_PLATE, TileWork, TileWriter, TypePaths, TypeStrokes, type_beside_text, whole_type_outline,
};
use vectorcraft_pdf::CmykImages;
use vectorcraft_text::PositionedGlyph;

use crate::colorants::Colorants;
use crate::print::fonts::{FontJob, UsedGlyphs, font_name};
use crate::ps::{self, clip_op, fill_op, push_nums, push_unpainted};
use crate::{EpsOptions, Level, Overprint};

mod tile_cuts;

use tile_cuts::{CutTiles, KnownCuts, TILES_KNOCK_OUT, TileCuts};

/// How deep symbols and brush art may nest in one another (deeper art is left out).
const MAX_NEST: u32 = 8;
/// Most pixels along a side of a freeform gradient's image (its colour field is smooth).
const MAX_FIELD_PX: f64 = 512.0;
/// Most bands a stepped gradient is drawn with.
const MAX_STEPS: usize = 1024;
/// Thinnest band of a stepped gradient (points).
const MIN_BAND: f64 = vectorcraft_effects::MIN_GRADIENT_BAND;
/// Largest image written (pixels).
const MAX_IMAGE_PIXELS: u64 = 1 << 26;

const TRANSPARENCY: &str =
    "transparency (opacity, blending modes, opacity masks, see-through gradients) is written opaque: EPS has none, flatten it first";
const RASTER_FX: &str = "raster effects (shadows, glows, blurs, feathering) are left out: EPS has no transparency, flatten them first";
const IMAGE_ALPHA_L2: &str = "transparent image pixels are written white at PostScript Level 2 (Level 3 masks them out)";
const IMAGE_PARTLY: &str = "partly transparent image pixels are written over white";
/// The warning for an image left out because it can't be decoded: the note raster exports give
/// (`vectorcraft-engine`'s `rasterfx::undecoded_warning`).
pub(crate) const UNDECODED: &str = "an image couldn't be decoded and is missing from the picture";
const LARGE_IMAGE: &str = "an image that is too large for EPS was left out";
pub(crate) const SPOT_GRADIENTS_RGB: &str = "gradients mixing a spot color with RGB or Lab colors, or with a spot color named for a process ink, are written without the spot ink along or across strokes and in composite print jobs";
const SPOT_GRADIENTS_CMYK: &str = "RGB and Lab colors in gradients with a spot color are written in CMYK, so the spot ink keeps its plate";
const SPOT_GRADIENTS_L2: &str =
    "gradients mixing a spot color with other inks are written in process colors at PostScript Level 2 (Level 3 keeps the spot inks)";
const SPOT_GRADIENTS_SHARED: &str = "gradients whose spot inks can't share a DeviceN color space are written without the spot inks";
const SPOT_GRADIENTS_PERCEPTUAL: &str = "Perceptual gradients of spot colors are written in process colors";
const SPOT_GRADIENTS_HUE: &str = "gradients of spot colors mixed around the hue wheel are written in process colors";
pub(crate) const REGISTRATION_GRADIENT_ALTERNATE: &str = "gradients with a Registration stop beside stops that together print every ink show \
    Registration darker where the file is viewed without its plates; the plates are right";
const REGISTRATION_SPOTS: &str = "gradients with a Registration stop are written without it on one or more spot plates";
const REGISTRATION_MESHES: &str = "gradient meshes that mix Registration with other colors are written without it on the spot plates there";
const SPOT_MESHES: &str = "gradient meshes that mix a spot color with other colors are written without the spot ink there";
const CONIC_WEDGES: &str = "conic gradients are written as solid wedges (EPS has no conic shading)";
const DIAMOND_QUADRANTS: &str = "diamond gradients are written as four linear gradients (EPS has no diamond shading)";
const SPREAD_CAPPED: &str =
    "gradients that repeat or reflect are written with at most 256 runs of their stops (at most 16384 stops); they pad past those";
pub(crate) const SPREAD_STRAIGHTENED: &str =
    "gradients that repeat or reflect with more than 256 Smooth midpoints in all are written with those between a swatch and another color Straight";
pub(crate) const SPREAD_SIMPLIFIED: &str = "gradients that repeat or reflect are written with fewer stops along the curves of their Smooth midpoints when all their runs would need more than 16384";
/// Warns that the spot plates of placed DCS files print in process colors on a page the output device separates.
pub(crate) const DCS_SPOTS: &str = "the spot plates of placed DCS files print in process colors when the output device separates the page";
/// Warns that image spot plates print in process colors on a page that no output device separates.
pub(crate) const IMAGE_SPOTS: &str = "spot plates of images print in process colors: Level 3 PostScript in CMYK keeps those with a spot swatch of their ink's name, at most 28 in an image";
/// Wedges a conic gradient is written as: one a degree.
const CONIC_WEDGE_COUNT: usize = 360;
/// The most colorants a DeviceN color space may have (PostScript's limit).
const MAX_DEVICE_N: usize = 32;
/// The warning for a missing pattern on a separation's plate, where gray is the plate's own ink.
pub(crate) const MISSING_PATTERN_OFF_PLATE: &str = "fills and strokes with a missing pattern are left out of plates";
const MISSING_PATTERN: &str = "missing patterns are written as mid-grey";
pub(crate) const PATTERN_TILES: &str = "pattern fills with more tiles than a fill places are written as one color";
/// The warning for such a fill that is left out of a separation's plate.
const PATTERN_OFF_PLATE: &str =
    "pattern fills with more tiles than a fill places are left out of plates when their art is an image, a symbol, type, a brush or another pattern";
const BRUSH_ART_LEFT_OUT: &str = "some brush stamp artwork was left out because it exceeded the symbol expansion limit";
/// The warning for inline graphics whose art is past a limit, on a page and in older `.ai` files.
pub(crate) const TYPE_GRAPHICS: &str = "the symbols in some type are left out because their art has too many objects or is nested too deep";
/// The warning for symbol instances past [`vectorcraft_doc::MAX_SYMBOL_NODES`], in legacy `.ai` files too.
pub(crate) const SYMBOLS_LEFT_OUT: &str =
    "symbol instances are left out where the art of all the symbol instances written would pass 16,000,000 objects";
/// The warning for symbol instances past [`MAX_NEST`].
pub(crate) const NESTED: &str = "symbols nested more than 8 deep in symbols and brush art are left out";
const TOO_LARGE: &str = "the artwork is too large for EPS: what follows 256 MB of PostScript was left out";
/// The most PostScript the page body may grow to: symbols and patterns that hold one another
/// expand into every instance, so nesting depth alone doesn't bound the output. An image placed
/// more than once counts its data once.
const MAX_BODY: usize = 256 << 20;
/// Most compressed bytes in one string of an image's samples at Level 2 (under PostScript's
/// 65,535-byte string limit).
const IMAGE_CHUNK: usize = 48 << 10;

/// An image as written: what sets up its color, its image dictionary and its compressed samples.
/// Placed once, it is written where it is drawn, its data following the operators that read it.
/// Placed more than once, its samples are written once in the setup as `VCim<i>` (a reusable
/// stream at Level 3, an array of strings at Level 2) and each placement reads them from there.
struct ImageCode {
    /// The color space or ink operators, each line ending in a line break.
    prelude: String,
    /// `<< /ImageType … /ImageMatrix […]` with its mask colors: the dictionary up to its data source.
    dict: String,
    /// The decoding filter of the samples: `/FlateDecode` or `/RunLengthDecode`.
    filter: &'static str,
    /// `image` or `imagemask`.
    op: &'static str,
    /// The compressed samples in ASCII85, as lines with the end marker.
    ascii: String,
    /// The compressed samples, kept at Level 2, where a reused image's samples are written as
    /// strings of at most [`IMAGE_CHUNK`] bytes.
    data: Vec<u8>,
    /// How many placements in the page draw it.
    uses: usize,
    /// The length of [`ImageCode::push_inline`]'s text.
    inline_len: usize,
    /// The length of [`ImageCode::reference`]'s text.
    ref_len: usize,
}

impl ImageCode {
    /// A hash of everything that is written for the image: equal images have equal keys.
    fn content_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&self.prelude, &self.dict, self.filter, self.op, &self.ascii).hash(&mut h);
        h.finish()
    }

    /// Is everything written for `other` the same as for this image?
    fn same_image(&self, other: &ImageCode) -> bool {
        self.prelude == other.prelude && self.dict == other.dict && self.filter == other.filter && self.op == other.op && self.ascii == other.ascii
    }

    /// The image with `Interpolate false` in its dictionary, for one marked pixelated
    /// ([`vectorcraft_doc::NodeExtras::pixelated`]). PostScript prints an image without the entry
    /// the same; the PostScript reader takes a file VectorCraft wrote without it as smoothed.
    fn pixelated(mut self) -> Self {
        const HARD: &str = " /Interpolate false";
        self.dict.push_str(HARD);
        self.inline_len += HARD.len();
        self
    }

    /// The operators and data that draw the image where it is placed.
    fn push_inline(&self, s: &mut String) {
        ps::push_inline_image(s, "VCsrc", &self.prelude, &self.dict, self.filter, self.op, &self.ascii);
    }

    /// The operators that draw the image `VCim<i>` holds, for an image placed more than once.
    fn reference(&self, i: usize, level: Level) -> String {
        let mut s = String::new();
        let name = format!("VCim{i}");
        match level {
            // The stream is read again from its start.
            Level::Three => ps::push_reusable_image_ref(&mut s, &name, &self.prelude, &self.dict, self.filter, self.op),
            // A procedure gives the strings in turn, then an empty string: the end of the data.
            Level::Two => ps::push_image_array_ref(&mut s, "VCi", &name, &self.prelude, &self.dict, self.filter, self.op),
        }
        s
    }

    /// The setup's definition of `VCim<i>`: the image's compressed samples, once.
    fn resource(&self, i: usize, level: Level) -> String {
        let mut s = String::with_capacity(self.ascii.len() + 200);
        match level {
            Level::Three => {
                // The stream reads all of its data when it is made, so the data follows the
                // procedure that makes it.
                let intent = if self.op == "imagemask" { 1 } else { 0 };
                ps::push_reusable_image_resource(&mut s, "VCsrc", &format!("VCim{i}"), intent, &self.ascii);
            }
            Level::Two => {
                let _ = writeln!(s, "/VCim{i} [");
                for chunk in self.data.chunks(IMAGE_CHUNK) {
                    s.push_str("<~");
                    s.push_str(&ps::ascii85(chunk));
                }
                s.push_str("] def\n");
            }
        }
        s
    }
}

/// An image the page draws in its own colors, whatever its document calls it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ImageKey {
    /// A placed image, by its key among the document's images, and whether it shows through the CMYK
    /// profile its file embeds.
    Placed(String, bool),
    /// A font's bitmap glyph, by a hash of its image file.
    Glyph(String),
}

/// The pixels [`Scene::encode_inks`] takes, with their width and height.
type InkSamples = (Vec<u8>, u32, u32);

/// What the walk wrote: definitions for the setup, the page, the spot colours it uses (name and
/// CMYK equivalent) and the warnings.
pub(crate) struct Page {
    pub setup: String,
    pub body: String,
    pub custom: Vec<(String, [f32; 4])>,
    pub warnings: Vec<String>,
    /// The spot inks written under a shortened name, each with it. The file warns of those of all its
    /// pages together ([`crate::colorants::shortened_warnings`]).
    pub shortened: Vec<(String, String)>,
    /// The setup contains Level 2 ASCII85 arrays for reused images.
    pub has_image_arrays: bool,
    /// The glyphs shown through the print job's fonts ([`Scene::with_fonts`]).
    pub fonts: UsedGlyphs,
    /// There wasn't enough memory for the inks of an image, and the art stops before it
    /// ([`Scene::in_rip`]).
    pub no_plate_memory: bool,
}

/// The colour spaces process colours are written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Space {
    Gray,
    Rgb,
    Cmyk,
}

impl Space {
    fn name(self) -> &'static str {
        match self {
            Space::Gray => "/DeviceGray",
            Space::Rgb => "/DeviceRGB",
            Space::Cmyk => "/DeviceCMYK",
        }
    }
    fn n(self) -> usize {
        match self {
            Space::Gray => 1,
            Space::Rgb => 3,
            Space::Cmyk => 4,
        }
    }

    fn paper(self, components: &[f32]) -> bool {
        match self {
            Self::Gray | Self::Rgb => components.iter().all(|v| *v >= 1.0),
            Self::Cmyk => components.iter().all(|v| *v <= 0.0),
        }
    }
}

/// The color space a gradient's stops are written in: a process space, or one defined in the
/// setup (a spot color's Separation space or a DeviceN space of spot and process inks) by name,
/// with its number of components. At Level 2 it can be the tints of spot inks that let this light
/// through at 100%, written in RGB as the inks printed over each other ([`InkLight::overprinted`]).
#[derive(Clone, Debug, PartialEq)]
enum GradientSpace {
    Process(Space),
    Inks(String, usize),
    Overprint(InkLight),
}

/// What spot inks with an RGB alternate let through at 100%, printed over each other in a gradient
/// as the canvas shows them (`vectorcraft_color::Gradient::with_spot_mixes`).
#[derive(Clone, Debug, PartialEq)]
enum InkLight {
    /// The inks' RGB colors.
    Rgb(Vec<[f32; 3]>),
    /// The cube roots of the inks' light ([`lab_to_roots`]), when every one is a Lab color.
    Lab(Vec<[f32; 3]>),
}

impl InkLight {
    /// The light of inks of `colors`, each with the RGB color of its alternate.
    fn of(colors: &[(Color, [f32; 3])]) -> Self {
        let roots = |c: &Color| if let Color::Lab { l, a, b } = *c { Some(lab_to_roots(Lab::new(l, a, b))) } else { None };
        match colors.iter().map(|(c, _)| roots(c)).collect() {
            Some(roots) => InkLight::Lab(roots),
            None => InkLight::Rgb(colors.iter().map(|(_, rgb)| *rgb).collect()),
        }
    }

    fn inks(&self) -> &[[f32; 3]] {
        match self {
            InkLight::Rgb(inks) | InkLight::Lab(inks) => inks,
        }
    }

    /// The RGB color of `tints` of the inks printed over each other: each component is the product
    /// of the light each ink leaves of it, as [`Self::tint_transform`] works it out.
    fn overprinted(&self, tints: &[f32]) -> [f32; 3] {
        let through =
            self.inks().iter().zip(tints).fold([1.0; 3], |left, (ink, tint)| std::array::from_fn(|j| left[j] * (1.0 - tint * (1.0 - ink[j]))));
        match self {
            InkLight::Rgb(_) => through,
            InkLight::Lab(_) => lab_to_srgb(roots_to_lab(through)),
        }
    }

    /// The tint transform of a DeviceN space of the inks with a DeviceRGB alternate.
    fn tint_transform(&self) -> String {
        let mut code = format!("{{{} array astore", self.inks().len());
        for j in 0..3 {
            code.push_str(" 1");
            for (i, light) in self.inks().iter().enumerate().filter(|(_, l)| l[j] != 1.0) {
                let _ = write!(code, " {} index {i} get {} mul 1 exch sub mul", j + 1, ps::num(light_taken(light[j])));
            }
        }
        code.push_str(" 4 -1 roll pop");
        if let InkLight::Lab(_) = self {
            // The cube roots x, y and z of a color within the ranges of L, a and b, as `roots_to_lab`
            // gives it: y - z is b / 200, x - y is a / 500 and y is (L + 16) / 116.
            code.push_str(" 1 index exch sub dup -0.64 lt {pop -0.64} if dup 0.635 gt {pop 0.635} if");
            code.push_str(" 3 1 roll dup 3 1 roll sub dup -0.256 lt {pop -0.256} if dup 0.254 gt {pop 0.254} if");
            code.push_str(" exch dup 0.137931 lt {pop 0.137931} if dup 1 gt {pop 1} if");
            code.push_str(" dup 3 1 roll add 3 1 roll dup 3 -1 roll sub");
            // Each cube root to its share of white's light, through Lab's straight stretch near black.
            code.push_str(" 3 {dup 0.206897 gt {3 exp} {0.137931 sub 0.128419 mul} ifelse 3 1 roll} repeat");
            for (j, row) in XYZ_TO_SRGB.iter().enumerate() {
                for (k, (m, white)) in row.iter().zip(D50).enumerate() {
                    // The sum so far is above the shares from the second one on.
                    let (depth, add) = if k == 0 { (2 + j, "") } else { (3 + j - k, " add") };
                    let _ = write!(code, " {depth} index {} mul{add}", ps::num(f64::from(m * white)));
                }
                code.push_str(" dup 0 lt {pop 0} if dup 1 gt {pop 1} if");
                code.push_str(" dup 0.003131 le {12.92 mul} {0.416667 exp 1.055 mul 0.055 sub} ifelse");
            }
            code.push_str(" 6 3 roll pop pop pop");
        }
        code.push('}');
        code
    }
}

impl GradientSpace {
    fn n(&self) -> usize {
        match self {
            GradientSpace::Process(s) => s.n(),
            GradientSpace::Inks(_, n) => *n,
            GradientSpace::Overprint(light) => light.inks().len(),
        }
    }

    /// Whether components `c` in this space are paper white: no ink, or full light.
    fn paper(&self, c: &[f32]) -> bool {
        match self {
            GradientSpace::Process(space) => space.paper(c),
            GradientSpace::Inks(..) | GradientSpace::Overprint(_) => c.iter().all(|v| *v <= 0.0),
        }
    }
}

/// A gradient's stops as written: offsets from 0 to 1 and the components in its space.
type Stops = Vec<(f64, Vec<f32>)>;
/// A gradient's stops before their offsets are put in order and run from 0 to 1.
type RawStops = Vec<(f32, Vec<f32>)>;
/// The color space and raw stops of a gradient.
type InkStops = (GradientSpace, RawStops);

/// The inks of the slices of a gradient with a spot ink along or across a stroke ([`Scene::slice_inks`]).
struct SliceInks {
    /// The gradient the slices have pieces of.
    gradient: vectorcraft_color::Gradient,
    /// The space and stops of the whole gradient, when one space holds its inks.
    whole: Option<InkStops>,
    /// Without `whole`: the stops around the slice written last, and their space and stops.
    part: Option<(RangeInclusive<usize>, Option<InkStops>)>,
}

/// A colour as written: in a process space (its first [`Space::n`] components) or a tint of a
/// spot colour space defined in the setup.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ink {
    Process(Space, [f32; 4]),
    Spot { space: usize, tint: f32 },
}

/// A spot colour space defined in the setup.
struct SpotInk {
    /// The swatch's name.
    name: String,
    /// The colorant the space names ([`Colorants::name`]).
    colorant: String,
    /// The ink's CMYK equivalent at 100%.
    cmyk: [f32; 4],
    /// The ink's RGB color at 100% when that is its alternate ([`Scene::rgb_alternate`]); `None`
    /// when its alternate is `cmyk`.
    rgb: Option<[f32; 3]>,
}

impl SpotInk {
    /// The alternate color space and the tint transform of the ink's Separation space.
    fn alternate(&self) -> String {
        if let Some(rgb) = self.rgb {
            // The tint takes light away from white.
            let [r, g, b] = rgb.map(|v| ps::num(light_taken(v)));
            return format!("/DeviceRGB {{dup {r} mul 1 exch sub exch dup {g} mul 1 exch sub exch {b} mul 1 exch sub}}");
        }
        let [c, m, y, k] = self.cmyk.map(|v| ps::num(f64::from(v)));
        format!("/DeviceCMYK {{dup {c} mul exch dup {m} mul exch dup {y} mul exch {k} mul}}")
    }
}

/// How the CMYK alternate of a DeviceN space ([`Scene::device_n_space`]) shows its inks together.
#[derive(Clone, Copy, PartialEq)]
enum Alternate {
    /// The amounts of the inks add up.
    Sum,
    /// The inks print over one another, as the composite of an image with spot plates shows them
    /// ([`Separated::composite`]).
    Over,
    /// The space of a gradient with a Registration stop: the tint that all of the inks share is
    /// Registration, which shows as that tint of the process inks alone. The rest of each spot ink's
    /// tint adds up with them.
    Registration,
}

impl Alternate {
    /// The tint transform to CMYK of a space whose component `i` has the CMYK amounts `weights[i]` at
    /// 100%, `process` of them process inks and spot inks after those. It collects the tints in an
    /// array, then makes each component of the alternate.
    fn tint_transform(self, weights: &[[f32; 4]], process: usize) -> String {
        let mut code = format!("{{{} array astore", weights.len());
        let shared = self == Self::Registration;
        if shared {
            // The least tint, above the array.
            code.push_str(" dup 0 get");
            for i in 1..weights.len() {
                let _ = write!(code, " 1 index {i} get 2 copy gt {{exch}} if pop");
            }
        }
        let over = self == Self::Over;
        for j in 0..4 {
            // How deep the array is below the value being made, and the least tint once a tint is above it.
            let depth = if shared { j + 2 } else { j + 1 };
            code.push_str(if over { " 1" } else { " 0" });
            for (i, w) in weights.iter().enumerate().filter(|(_, w)| w[j] > 0.0) {
                let _ = write!(code, " {depth} index {i} get");
                if shared && i >= process {
                    let _ = write!(code, " {depth} index sub");
                }
                let add = if over { "1 exch sub mul" } else { "add" };
                let _ = write!(code, " {} mul {add}", ps::num(f64::from(w[j])));
            }
            if over {
                code.push_str(" 1 exch sub");
            }
        }
        code.push_str(if shared { " 6 -2 roll pop pop}" } else { " 5 -1 roll pop}" });
        code
    }
}

/// How much of the light of an RGB component an ink of component `v` takes away at 100%.
fn light_taken(v: f32) -> f64 {
    1.0 - f64::from(v)
}

/// One drawing of an overprinting solid paint or colorized image: the name of the color space it is
/// drawn in and the amount of each of that space's inks ([`Scene::overprint_passes`]).
struct InkPass {
    space: String,
    values: Vec<f32>,
    process: Vec<usize>,
}

fn unit(v: f32) -> f32 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

/// The stop offset as written, rounded to seven decimals and kept between `last` and 1.
fn written_offset(o: f32, last: f64) -> f64 {
    if o.is_finite() { ((f64::from(o) * 1e7).round() / 1e7).clamp(last, 1.0) } else { last }
}

/// The color of `stops` (offsets in order, from 0 to 1) at 1, which a diamond gradient without a
/// frame is everywhere, as [`vectorcraft_color::Gradient::sample`] gives it: the first stop at
/// 1, the end of the stretch before it when several stops share that offset.
fn frameless_color(stops: &[(f64, Vec<f32>)]) -> Option<&[f32]> {
    stops.iter().find(|(o, _)| *o >= 1.0).or(stops.last()).map(|(_, c)| c.as_slice())
}

/// Can `a` be drawn through (a finite, non-flat map)?
fn invertible(a: Affine) -> bool {
    let det = a.determinant();
    det.is_finite() && det.abs() > 1e-12
}

/// Can glyph `g` be shown through a font: is it an outline that is not bent along a path?
fn fits_a_font(g: &PositionedGlyph) -> bool {
    !g.outline.elements().is_empty() && g.bend.is_none() && g.image.is_none() && g.colour.is_none() && invertible(g.xf)
}

/// Is a stroke in `p` painted over its area, as a pattern's tiles or a gradient's image?
fn paints_area(p: &Paint) -> bool {
    match p {
        Paint::Pattern { .. } => true,
        Paint::Gradient(g) => matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Contour),
        _ => false,
    }
}

/// Append the dash operator of `st`, its lengths with at most `places` decimals.
fn push_dash(s: &mut String, st: &StrokeLayer, places: u32) {
    // Dashes that would all be written as 0 are no dash array: the line is solid.
    let least = 0.5 * 10f64.powi(-(places as i32));
    let dash = st.dash.as_ref().filter(|d| d.is_drawn() && d.pattern.iter().any(|v| *v > least));
    s.push('[');
    if let Some(d) = dash {
        ps::push_nums_places(s, &d.pattern, places);
    }
    s.push_str("] ");
    ps::push_num_places(s, dash.map_or(0.0, |d| d.offset), places);
    s.push_str(" d\n");
}

/// The members `children` of a group or layer as they are written. When they are the pieces of a
/// mesh-warped image, each reaches past its triangle by a set distance on the page
/// ([`vectorcraft_effects::page_warp_piece`]), so that a viewer shows no seams between them.
/// `placed` places them on the page. What is written here is opaque, so a wider overlap does not
/// show.
pub(crate) fn page_pieces(children: &[Arc<Node>], placed: Affine) -> Cow<'_, [Arc<Node>]> {
    if children.is_empty() || !children.iter().all(|c| c.extras().warp_piece) {
        return Cow::Borrowed(children);
    }
    let wide = |c: &Arc<Node>| vectorcraft_effects::page_warp_piece(c, placed, false).map_or_else(|| c.clone(), Arc::new);
    children.iter().map(wide).collect()
}

/// [`page_pieces`] for a file that draws at the size of the page: the clipped pieces of one image that
/// follow each other are in a clip group cut by the outline of all that they show, so the image's outer
/// edge is drawn once however many pieces meet there ([`vectorcraft_render::joined_warp_pieces`]).
pub(crate) fn joined_page_pieces(children: &[Arc<Node>]) -> Cow<'_, [Arc<Node>]> {
    let pieces = page_pieces(children, Affine::IDENTITY);
    if children.is_empty() || !children.iter().all(|c| c.extras().warp_piece && c.extras().mask.is_none()) {
        return pieces;
    }
    let joined = vectorcraft_render::joined_warp_pieces(children, vectorcraft_doc::image_quad::Density::PAGE.overlap);
    // One contour around what the pieces show, not one for each piece.
    let outline = |o: &BezPath| craft_pathops::try_normalize(&PathData::from_bezpath(o), FillRule::NonZero).ok().filter(|o| !o.is_empty());
    let outlines: Vec<Option<PathData>> = joined.outlines.iter().map(outline).collect();
    let mut out: Vec<Arc<Node>> = vec![];
    let mut last = None;
    for (alone, piece) in pieces.iter().zip(joined.pieces) {
        let Some((image, wide, outline)) = piece.and_then(|(image, wide)| Some((image, wide, outlines.get(image)?.as_ref()?))) else {
            last = None;
            out.push(alone.clone());
            continue;
        };
        if last != Some(image) {
            let mut clip = Node::path(alone.id, outline.clone(), Default::default());
            clip.set_clipping_path(true);
            out.push(Arc::new(Node::new(alone.id, NodeKind::Group { children: vec![Arc::new(clip)], clip: true })));
            last = Some(image);
        }
        if let Some(members) = out.last_mut().and_then(|group| Arc::make_mut(group).children_mut()) {
            members.push(Arc::new(wide));
        }
    }
    Cow::Owned(out)
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// The colors of the stops that the runs of gradient `g` get on the curves of its midpoints: the ones
/// between two colors in inks mix their inks, as [`Writer::process_stops`] mixes the others.
fn run_colors(g: &vectorcraft_color::Gradient) -> RunColors {
    if g.has_ink_colors() { RunColors::Inks } else { RunColors::Shown }
}

/// The spot swatch of `doc` that gradient stop `s` is linked to.
fn spot_link<'s>(doc: &Document, s: &'s vectorcraft_color::GradientStop) -> Option<&'s str> {
    s.swatch.as_deref().filter(|n| doc.swatch(n).is_some_and(|w| w.spot))
}

/// Whether a spot stop has a tint above 0 or process plates, empty ones too.
fn spot_stop_has_ink(s: &vectorcraft_color::GradientStop) -> bool {
    s.tint > 0.0 || s.plates.is_some()
}

/// Whether a spot stop prints: its tint or the amount of one of its process plates is above 0.
fn spot_stop_prints(s: &vectorcraft_color::GradientStop) -> bool {
    unit(s.tint) > 0.0 || s.plates.is_some_and(|p| p.into_iter().any(|v| unit(v) > 0.0))
}

/// Whether each stop of `g` with ink is a tint of swatch `name` alone. `inks` holds the ink coverage
/// of each stop.
fn in_one_swatch(g: &vectorcraft_color::Gradient, inks: &[Vec<f32>], name: &str) -> bool {
    let bare = |inks: &[f32]| inks.iter().all(|t| unit(*t) <= 0.0);
    let alone = |s: &vectorcraft_color::GradientStop| s.swatch.as_deref() == Some(name) && s.plates.is_none_or(|p| bare(&p));
    g.stops.iter().zip(inks).all(|(s, v)| alone(s) || bare(v))
}

/// Whether a stop that colors a stretch is linked to a spot swatch with a tint above 0 or process
/// plates, empty ones too.
fn has_spot_link(doc: &Document, g: &vectorcraft_color::Gradient, reached: &[bool]) -> bool {
    g.stops.iter().zip(reached).any(|(s, &r)| r && spot_stop_has_ink(s) && spot_link(doc, s).is_some())
}

/// Whether a stop that colors a stretch is linked to a spot swatch named for a process plate and
/// has a positive tint or process plate amount.
fn has_process_named_ink(doc: &Document, g: &vectorcraft_color::Gradient, reached: &[bool]) -> bool {
    g.stops.iter().zip(reached).any(|(s, &r)| r && spot_stop_prints(s) && spot_link(doc, s).and_then(process_plate).is_some())
}

struct MeshSpotPlates {
    has_spot_swatch: bool,
    has_own_plate: bool,
}

/// How [`Scene::contour_image`] draws a contour gradient, and what its attempts found.
struct ContourImage {
    /// What the image covers when it is large; the whole contour without one.
    region: Option<Rect>,
    /// The most cells along a side.
    max_side: f64,
    /// The finest image that the page had no room for.
    finest: Option<ContourRaster>,
    /// The box of the last image that was sampled.
    bounds: Option<Rect>,
}

pub(crate) struct Scene<'a> {
    doc: &'a Document,
    discard_white: OnceCell<DiscardWhite>,
    /// The art boxes of `doc`'s symbols, which the walk measures symbol instances by when it
    /// leaves out objects outside the region ([`SymbolBoxes::quick`]). The box of an instance whose
    /// art holds brushed strokes grows by as far as their brush art can paint
    /// ([`SymbolBoxes::with_brush_art`]).
    symbols: SymbolBoxes<'a>,
    o: &'a EpsOptions,
    /// The region objects off it are left out by, in the space being drawn in: [`EpsOptions::region`],
    /// or its box in text space while a type object's characters are drawn ([`Self::text`]) and in
    /// pattern space while a pattern's tiles are ([`Self::tiles`]).
    region: Rect,
    /// The placements of the pattern tiles and the type being drawn (the identity outside them):
    /// numbers, outlines, and the images and steps of a gradient are as fine as their size on the
    /// page asks for.
    placed: Affine,
    /// Maps the page to the space the canvas draws the image of the pattern tiles being drawn in
    /// ([`PatternDef::drawn_space`]): the identity outside of tiles.
    drawn_space: Affine,
    /// RGB and Lab colours are written as CMYK.
    cmyk: bool,
    cms: Arc<vectorcraft_color::cms::Cms>,
    body: String,
    setup: String,
    /// Spot colour spaces defined in the setup (`VCsp<i>`).
    spots: Vec<SpotInk>,
    /// The names the spot inks are written under.
    colorants: Colorants<'a>,
    /// DeviceN color spaces defined in the setup (`VCdn<i>`), as their definitions.
    device_n: Vec<String>,
    /// The name of each color space of several inks that [`Self::device_n_space`] defined → its
    /// colorants: process inks (indices into CMYK), then spot inks (indices into `spots`).
    device_n_inks: HashMap<String, (Vec<usize>, Vec<usize>)>,
    warnings: Vec<String>,
    brushes: vectorcraft_brush::BrushLookup,
    /// Applies the live effects in brush art.
    brush_effects: vectorcraft_effects::BrushArtBaker,
    /// Objects left to look at for the raster effects warning.
    look_left: usize,
    /// Images, and whether their placements are marked `pixelated` → the index in `codes` of what
    /// draws them (`None`: left out).
    images: HashMap<(ImageKey, bool), Option<usize>>,
    /// The source key and solid paint together identify a colorized encoding.
    colorized_images: HashMap<(String, String), Option<usize>>,
    /// `images`' keys whose encoding didn't fit under the page limit → how much its first placement
    /// adds to the body. The image is encoded again only once the page has room for that.
    too_large_images: HashMap<(ImageKey, bool), usize>,
    /// The same for colorized encodings, by `colorized_images`' keys.
    too_large_colorized: HashMap<(String, String), usize>,
    /// How many times an image or a colorized image was encoded.
    #[cfg(test)]
    encodes: usize,
    /// Freeform gradients' images by [`ImageCode::content_key`] → their indices in `codes`: a field
    /// encoded the same as one already kept draws from it.
    fields: HashMap<u64, Vec<usize>>,
    /// The encoded images.
    codes: Vec<ImageCode>,
    /// Where in `body` each placement of an encoded image goes (in order) and the index of its code.
    placements: Vec<(usize, usize)>,
    /// What the placements in `placements` add to `body`'s length when the page is finished.
    pending: usize,
    /// What the tiles of the page's pattern fills may still hold.
    tile_work: TileWork,
    /// The cuts of the overprinting pattern fills in pattern tiles ([`Self::tile_cuts`]).
    known_cuts: KnownCuts,
    /// The most the page body may grow to ([`MAX_BODY`]).
    max_body: usize,
    /// How many times something was left out at that limit.
    left_out: usize,
    /// Whether the object being written holds cut tiles with a part left out ([`Self::tiles`]).
    cut_short: bool,
    /// Symbols and brush art being written inside one another.
    nest: u32,
    /// Objects that the symbol instances written held, together ([`Self::symbol_art`]).
    symbol_nodes: u64,
    /// Pattern tiles being written inside one another ([`Self::tiles`]).
    pattern_depth: u32,
    /// How many paths, compound paths, type objects and images the page holds so far, a clipping
    /// path's region not counted.
    painted: usize,
    /// The art being written has the copies of distorted Repeaters in groups
    /// ([`vectorcraft_effects::UndistortedCopies::Groups`]).
    undistorted_groups: bool,
    /// The document is a separation's plate: every color is the gray of one ink's coverage
    /// ([`Self::on_plate`]).
    plate: bool,
    /// The output device separates the page into inks ([`Self::in_rip`]).
    in_rip: bool,
    /// CMYK images are separated again ([`Self::separating_cmyk_images`]).
    separates_cmyk_images: bool,
    /// The ink amounts of the CMYK images ([`Self::cmyk_samples`]), made for the first one.
    cmyk_images: OnceCell<CmykImages>,
    /// The document's spot swatches and plates, checked for the first mesh piece with source inks.
    mesh_spot_plates: OnceCell<MeshSpotPlates>,
    /// Why the plates or the ink amounts of an image weren't read: the job was canceled, or there
    /// wasn't enough memory for them. Nothing more is drawn, and [`crate::print::print`] discards
    /// the page.
    stopped: Option<PlatesStopped>,
    /// The gradient being painted overprints on a plate, or in one ink of a page that the output
    /// device separates: where it is paper white it puts none of the plate's ink down, and the
    /// plate below it is left as it is ([`Self::inked_spans`]).
    keep_below: bool,
    /// The tiles of an overprinting pattern are being drawn on a plate: their art without the
    /// plate's ink, which the separator has marked ([`Self::leaves_ink`]), leaves the plate below
    /// the pattern as it is.
    tiles_keep_below: bool,
    /// While a gradient along or across a stroke or a composite print job is written: a gradient
    /// that mixes a spot ink with colors written in RGB, or with one named for a process ink, is
    /// written in the colors it shows, without the ink ([`Self::ink_stops`]).
    process_rgb_mixes: bool,
    /// The stops in spot inks of the slice of a gradient along or across a stroke that is filled next
    /// ([`Self::gradient_slices`]).
    slice_stops: Option<(GradientSpace, Stops)>,
    /// Overprinting is on in the page's graphics state ([`Self::overprint_on`]).
    overprinting: bool,
    /// The art being drawn inherits overprint from its brush stroke on a composite or In-RIP page
    /// ([`Self::brush_art`]).
    brush_overprints: bool,
    /// How document space is placed on the page, in points ([`Self::placed_by`]). [`Self::placed`]
    /// places the tiles and type in it.
    page_xf: Affine,
    /// The print job's fonts: type in a solid fill is shown through them (`None`: drawn as
    /// outlines).
    fonts: Option<&'a RefCell<FontJob>>,
    /// The glyphs shown through `fonts`.
    used: UsedGlyphs,
    /// The glyphs `used` gained, in the order it gained them: an object left out for the page
    /// limit takes its own back out of `used` ([`Self::forget_glyphs`]).
    used_order: Vec<(usize, u32)>,
}

impl<'a> Scene<'a> {
    pub fn new(doc: &'a Document, o: &'a EpsOptions) -> Self {
        Self {
            doc,
            discard_white: OnceCell::new(),
            symbols: doc.symbol_boxes().quick().with_brush_art(vectorcraft_brush::instance_reach),
            o,
            region: o.region,
            placed: Affine::IDENTITY,
            drawn_space: Affine::IDENTITY,
            cmyk: o.cmyk || doc.color_mode == ColorMode::Cmyk,
            cms: vectorcraft_color::cms::active(),
            body: String::new(),
            setup: String::new(),
            spots: vec![],
            colorants: Colorants::new(doc),
            device_n: vec![],
            device_n_inks: HashMap::new(),
            warnings: vec![],
            brushes: Default::default(),
            brush_effects: Default::default(),
            look_left: vectorcraft_effects::MAX_LOOKED_AT,
            images: HashMap::new(),
            colorized_images: HashMap::new(),
            too_large_images: HashMap::new(),
            too_large_colorized: HashMap::new(),
            #[cfg(test)]
            encodes: 0,
            fields: HashMap::new(),
            codes: vec![],
            placements: vec![],
            pending: 0,
            tile_work: TileWork::default(),
            known_cuts: KnownCuts::default(),
            max_body: MAX_BODY,
            left_out: 0,
            cut_short: false,
            nest: 0,
            symbol_nodes: 0,
            pattern_depth: 0,
            painted: 0,
            undistorted_groups: false,
            page_xf: Affine::IDENTITY,
            plate: false,
            in_rip: false,
            separates_cmyk_images: false,
            cmyk_images: OnceCell::new(),
            mesh_spot_plates: OnceCell::new(),
            stopped: None,
            keep_below: false,
            tiles_keep_below: false,
            process_rgb_mixes: false,
            slice_stops: None,
            overprinting: false,
            brush_overprints: false,
            fonts: None,
            used: UsedGlyphs::new(),
            used_order: vec![],
        }
    }

    /// This scene showing type through the print job's fonts `fonts`.
    pub fn with_fonts(mut self, fonts: Option<&'a RefCell<FontJob>>) -> Self {
        self.fonts = fonts;
        self
    }

    /// This scene drawn on the page through `placed` (document space → the page, in points).
    pub fn placed_by(mut self, placed: Affine) -> Self {
        self.page_xf = placed;
        self
    }

    /// This scene drawing a separation's plate when `plate` is true: an overprinting gradient
    /// paints only where it puts the plate's ink down, as an overprinting solid color that puts
    /// none down is drawn as nothing on it.
    pub fn on_plate(mut self, plate: bool) -> Self {
        self.plate = plate;
        self
    }

    /// This scene with pattern tiles of at most `limit` objects and points.
    #[cfg(test)]
    pub fn with_tile_work(mut self, limit: usize) -> Self {
        self.tile_work = TileWork::with_limit(limit);
        self
    }

    /// This scene with `used` objects of symbol instances written already.
    #[cfg(test)]
    pub fn with_symbol_nodes(mut self, used: u64) -> Self {
        self.symbol_nodes = used;
        self
    }

    /// This scene drawing a sheet of a composite print job when `composite` is true: a gradient that
    /// mixes a spot ink with colors written in RGB, or with one named for a process ink, is in the
    /// colors it shows, as no plate is made of it.
    pub fn on_composite(mut self, composite: bool) -> Self {
        self.process_rgb_mixes = composite;
        self
    }

    /// This scene drawing a page that the output device separates into inks when `in_rip` is true.
    /// Process colors are written in CMYK, gray ones too, so a plate's transfer function reaches
    /// every process ink. An overprinting process color is written in the inks it puts down only:
    /// painting in DeviceCMYK replaces the four process inks, those it has none of included
    /// (PostScript Language Reference, third edition, 4.8.5).
    pub fn in_rip(mut self, in_rip: bool) -> Self {
        self.in_rip = in_rip;
        self.cmyk |= in_rip;
        self
    }

    /// This scene separating CMYK images again when `separate` is true, on a page that the output
    /// device separates ([`crate::print::PrintJob::separate_cmyk_images`]).
    pub fn separating_cmyk_images(mut self, separate: bool) -> Self {
        self.separates_cmyk_images = separate;
        self
    }

    /// This scene with a page body of at most `max` bytes.
    #[cfg(test)]
    pub fn with_max_body(mut self, max: usize) -> Self {
        self.max_body = max;
        self
    }

    /// [`Self::run`], with how many placements draw each encoded image the scene kept, and the
    /// indices in `codes` that its image, colorized-image and field caches name.
    #[cfg(test)]
    pub fn run_with_codes(mut self) -> (Page, Vec<usize>, Vec<usize>) {
        let doc = self.doc;
        for l in &doc.layers {
            self.node(l, false);
        }
        let uses = self.codes.iter().map(|c| c.uses).collect();
        let cached = self.images.values().chain(self.colorized_images.values()).flatten().chain(self.fields.values().flatten()).copied().collect();
        (self.page(), uses, cached)
    }

    /// [`Self::run`], with how many times the scene encoded an image or a colorized image.
    #[cfg(test)]
    pub fn run_counting_encodes(mut self) -> (Page, usize) {
        let doc = self.doc;
        for l in &doc.layers {
            self.node(l, false);
        }
        let encodes = self.encodes;
        (self.page(), encodes)
    }

    /// [`Self::run`], with how many times the scene searched the art of a pattern for cuts.
    #[cfg(test)]
    pub fn run_counting_cut_searches(mut self) -> (Page, usize) {
        let doc = self.doc;
        for l in &doc.layers {
            self.node(l, false);
        }
        let searches = self.known_cuts.searches;
        (self.page(), searches)
    }

    pub fn run(mut self) -> Page {
        let doc = self.doc;
        for l in &doc.layers {
            self.node(l, false);
        }
        self.page()
    }

    /// Write one object (art outside the document: a print job's marks) instead of the layers.
    pub fn run_node(mut self, n: &Node) -> Page {
        self.node(n, false);
        self.page()
    }

    fn page(mut self) -> Page {
        let mut has_image_arrays = false;
        if !self.placements.is_empty() {
            let level = self.o.level;
            let mut body = String::with_capacity(self.body.len().saturating_add(self.pending));
            let mut at = 0;
            for &(offset, i) in &self.placements {
                body.push_str(self.body.get(at..offset).unwrap_or_default());
                at = offset;
                let Some(code) = self.codes.get(i) else { continue };
                if code.uses > 1 {
                    body.push_str(&code.reference(i, level));
                } else {
                    code.push_inline(&mut body);
                }
            }
            body.push_str(self.body.get(at..).unwrap_or_default());
            self.body = body;
            for (i, code) in self.codes.iter().enumerate().filter(|(_, c)| c.uses > 1) {
                self.setup.push_str(&code.resource(i, level));
                has_image_arrays |= level == Level::Two;
            }
        }
        // A page that the output device separates names every ink in its request, which lists them.
        let shortened = if self.in_rip { vec![] } else { self.colorants.shortened_names(self.spots.iter().map(|s| s.name.as_str())) };
        let custom = self.spots.iter().filter(|s| s.name != vectorcraft_color::swatch::REGISTRATION).map(|s| (s.colorant.clone(), s.cmyk)).collect();
        let no_plate_memory = self.stopped == Some(PlatesStopped::TooLarge);
        Page { setup: self.setup, body: self.body, custom, warnings: self.warnings, shortened, has_image_arrays, fonts: self.used, no_plate_memory }
    }

    fn warn(&mut self, w: &str) {
        if w == TOO_LARGE {
            self.left_out += 1;
        }
        if !self.warnings.iter().any(|x| x == w) {
            self.warnings.push(w.to_string());
        }
    }

    fn line(&mut self, s: &str) {
        self.body.push_str(s);
        self.body.push('\n');
    }

    /// Decimals the art drawn here is written with: more in a tile or type that its placement
    /// enlarges.
    fn places(&self) -> u32 {
        ps::places_at(max_stretch(self.placed))
    }

    /// Append path `bp` ([`Self::places`]).
    fn push_path(&mut self, bp: &BezPath) {
        let places = self.places();
        ps::push_path(&mut self.body, bp, places);
    }

    /// Append coordinates or lengths `vs`, each with a space after it ([`Self::places`]).
    fn push_nums(&mut self, vs: &[f64]) {
        let places = self.places();
        ps::push_nums_places(&mut self.body, vs, places);
    }

    /// Append the operator that draws what follows through `a` ([`Self::places`]). A small scale keeps
    /// its digits, on one axis too, and so does any scale in enlarged art.
    fn push_matrix(&mut self, a: Affine) {
        let places = self.places();
        let (det, unit) = (a.determinant(), 10_f64.powi(ps::PLACES as i32));
        // Whether the decimals of art that isn't enlarged change the area by more than a hundredth.
        let rounded = Affine::new(a.as_coeffs().map(|v| (v * unit).round() / unit)).determinant();
        if places > ps::PLACES || det.abs() < 1e-6 || (rounded - det).abs() > det.abs() / 100.0 {
            ps::push_placement(&mut self.body, a, places);
            self.line(" cm");
            return;
        }
        self.body.push('[');
        self.push_nums(&a.as_coeffs());
        self.body.pop();
        self.line("] cm");
    }

    /// Can art be drawn through `a` here? A map too small for that ([`invertible`]) is drawn in a tile
    /// whose placement enlarges it.
    fn draws_through(&self, a: Affine) -> bool {
        invertible(a) || (a.inverse().is_finite() && invertible(self.placed * a))
    }

    // ---------- colour ----------

    /// A process colour in the space it is written in.
    fn process(&self, c: &Color) -> Ink {
        match *c {
            Color::Cmyk { c, m, y, k } => Ink::Process(Space::Cmyk, [c, m, y, k].map(unit)),
            Color::Gray { k } if self.in_rip => Ink::Process(Space::Cmyk, [0.0, 0.0, 0.0, unit(k)]),
            // Grey is ink coverage; PostScript's grey is lightness.
            Color::Gray { k } => Ink::Process(Space::Gray, [unit(1.0 - k), 0.0, 0.0, 0.0]),
            _ if self.cmyk => Ink::Process(Space::Cmyk, self.cms.to_cmyk(c, self.cms.settings().intent).map(unit)),
            Color::Rgb { r, g, b } => Ink::Process(Space::Rgb, [r, g, b, 0.0].map(unit)),
            Color::Lab { .. } => {
                let [r, g, b] = c.to_rgb();
                Ink::Process(Space::Rgb, [r, g, b, 0.0].map(unit))
            }
        }
    }

    /// Process components of a source-model tint, with the original components as a fallback.
    fn process_tint(&self, color: &Color, amount: f32, original: [f32; 4]) -> [f32; 4] {
        match self.process(&color.tinted(amount)) {
            Ink::Process(_, components) => components,
            _ => original,
        }
    }

    /// A solid paint: a tint of its spot colour (or of Registration, every plate) when it is linked
    /// to one, else a process colour.
    fn solid(&mut self, c: &Color, link: Option<&str>, tint: f32) -> Ink {
        match link.and_then(|n| self.spot_space(n)) {
            Some(space) => Ink::Spot { space, tint: unit(tint) },
            None => self.process(c),
        }
    }

    /// The index of the Separation colour space of spot swatch (or Registration) `name`, defined
    /// in the setup the first time; `None` when `name` is neither.
    fn spot_space(&mut self, name: &str) -> Option<usize> {
        if let Some(i) = self.spots.iter().position(|s| s.name == name) {
            return Some(i);
        }
        let i = self.spots.len();
        let spot = if name == vectorcraft_color::swatch::REGISTRATION {
            let _ = writeln!(self.setup, "/VCsp{i} [/Separation /All /DeviceCMYK {{dup dup dup}}] def");
            SpotInk { name: name.to_string(), colorant: "All".to_string(), cmyk: [1.0; 4], rgb: None }
        } else {
            let doc = self.doc;
            let sw = doc.swatch(name).filter(|s| s.spot)?;
            let color = doc.linked_color(sw.paint.color()?, true);
            let cmyk = self.cms.to_cmyk(&color, self.cms.settings().intent).map(unit);
            let colorant = self.colorants.name(name, self.in_rip);
            let rgb = self.rgb_alternate(&color, &colorant);
            let spot = SpotInk { name: name.to_string(), colorant, cmyk, rgb };
            let _ = writeln!(self.setup, "/VCsp{i} [/Separation {} cvn {}] def", ps::string(&spot.colorant), spot.alternate());
            spot
        };
        self.spots.push(spot);
        Some(i)
    }

    /// The RGB alternate of a spot ink of color `c` written as `colorant`: `c` as a plain fill is
    /// written, so the ink's art has the color of a plain fill. `None` when its alternate is CMYK:
    /// a plain fill of `c` isn't written in RGB, or the ink has the name of a process ink, on whose
    /// plate it prints.
    fn rgb_alternate(&self, c: &Color, colorant: &str) -> Option<[f32; 3]> {
        if PROCESS_PLATES.contains(&colorant) {
            return None;
        }
        match self.process(c) {
            Ink::Process(Space::Rgb, [r, g, b, _]) => Some([r, g, b]),
            _ => None,
        }
    }

    /// What the spot swatches `names` let through, without defining their Separation spaces; `None`
    /// when one has no RGB alternate ([`Self::rgb_alternate`]) or isn't a spot swatch.
    fn ink_light(&self, names: &[String]) -> Option<InkLight> {
        let color = |name: &String| {
            if name == vectorcraft_color::swatch::REGISTRATION {
                return None;
            }
            let sw = self.doc.swatch(name).filter(|s| s.spot)?;
            let color = self.doc.linked_color(sw.paint.color()?, true);
            Some((color, self.rgb_alternate(&color, &self.colorants.name(name, self.in_rip))?))
        };
        Some(InkLight::of(&names.iter().map(color).collect::<Option<Vec<_>>>()?))
    }

    /// Draw with `draw` in solid paint `p`: once in its color, or, for a process color overprinting
    /// on a page that the output device separates, once in each color space of the inks it puts
    /// down ([`Self::overprint_passes`]), not at all when it puts none down. White that Discard
    /// White Overprint knocks out does so in the tiles of an overprinting pattern too.
    fn draw_solid(&mut self, p: &Paint, draw: impl Fn(&mut Self)) {
        let Paint::Solid { color, swatch, tint } = p else { return };
        if self.in_rip && self.overprinting && !self.overprints(true, p) {
            let ink = self.solid(color, swatch.as_deref(), *tint);
            self.knocked_out(|s| {
                s.set_ink(ink);
                draw(s);
            });
            return;
        }
        if let Some(passes) = (self.in_rip && self.overprinting).then(|| self.overprint_passes(p)).flatten() {
            for InkPass { space, values, .. } in passes {
                let n = values.len();
                self.set_comps(&GradientSpace::Inks(space, n), &values);
                draw(self);
            }
            return;
        }
        let ink = self.solid(color, swatch.as_deref(), *tint);
        self.set_ink(ink);
        draw(self);
    }

    fn set_ink(&mut self, ink: Ink) {
        match ink {
            Ink::Process(space, v) => {
                for x in v.iter().take(space.n()) {
                    ps::push_num(&mut self.body, f64::from(*x));
                    self.body.push(' ');
                }
                self.line(match space {
                    Space::Gray => "g",
                    Space::Rgb => "rg",
                    Space::Cmyk => "k",
                });
            }
            Ink::Spot { space, tint } => {
                let _ = writeln!(self.body, "VCsp{space} setcolorspace {} setcolor", ps::num(f64::from(tint)));
            }
        }
    }

    /// Draw with `draw` while overprinting, which is on, is off.
    fn knocked_out(&mut self, draw: impl FnOnce(&mut Self)) {
        self.overprint_off(true);
        draw(self);
        self.line("true op");
        self.overprinting = true;
    }

    /// Whether a fill or stroke of `paint` marked to overprint (`overprint`), or in the brush art of
    /// a stroke that is ([`Self::brush_overprints`]), does: not when it is paper white with Discard
    /// White Overprint in Output (Document Setup); a spot white still overprints
    /// ([`Self::spot_ink`]). On a plate the colors are already the plate's coverage, and the plate's
    /// document has already turned overprinting off for each white the setting knocks out, so white
    /// is not checked there.
    fn overprints(&self, overprint: bool, paint: &Paint) -> bool {
        let discarded = !self.plate && self.doc.setup.discard_white_overprint && vectorcraft_doc::overprint::is_white(paint) && !self.spot_ink(paint);
        (overprint || self.brush_overprints) && !discarded
    }

    /// Whether a fill or stroke of `paint` marked to overprint (`overprint`) is art of an overprinting
    /// pattern's tile that has none of the plate's ink: it is left out, and the art below it in the
    /// tiles is cut to its outline ([`Self::tile_cuts`]).
    fn leaves_ink(&self, overprint: bool, paint: &Paint) -> bool {
        self.tiles_keep_below && overprint && vectorcraft_doc::overprint::is_white(paint)
    }

    /// Whether `paint` is a tint above 0% of a spot swatch with a solid color, which the page writes
    /// as a Separation ink of its own ([`Self::spot_space`]); a link is judged by the first swatch of
    /// its name.
    fn spot_ink(&self, paint: &Paint) -> bool {
        matches!(paint, Paint::Solid { swatch: Some(name), tint, .. } if *tint > 0.0 && self.doc.swatch(name).is_some_and(|s| s.spot && s.paint.color().is_some()))
    }

    /// Whether an image with pixels `blob` and a solid colorize paint is drawn in that paint, not in its
    /// own colors. Separated colorized artwork retains the original coverage samples, which can be RGB.
    /// The encoder derives their darkness in the plate ink.
    fn draws_colorized(&self, blob: Option<&ImageBlob>) -> bool {
        blob.is_none_or(|b| if self.plate { b.takes_colorize() } else { b.gray_source().is_some() })
    }

    /// Whether an image colorized with `paint` knocks out with Discard White Overprint. Off a plate, a white
    /// process color does (a plate's colors come from the separator, which has applied it already); a
    /// spot ink with a white color still overprints, as it is written as that ink.
    fn discards_image_white(&self, paint: &Paint) -> bool {
        !self.plate && vectorcraft_doc::overprint::is_white(paint) && self.discard_white.get_or_init(|| DiscardWhite::of(self.doc)).discards(paint)
    }

    /// Turn overprinting on for one paint (when overprints are preserved); `false` when it stays off
    /// or is already on (a pattern's tiles inside an overprinting pattern fill).
    fn overprint_on(&mut self, overprint: bool) -> bool {
        let on = overprint && self.o.overprint == Overprint::Preserve && !self.overprinting;
        if on {
            self.line("true op");
            self.overprinting = true;
        }
        on
    }

    fn overprint_off(&mut self, on: bool) {
        if on {
            self.line("false op");
            self.overprinting = false;
        }
    }

    // ---------- objects ----------

    fn node(&mut self, n: &Node, force: bool) {
        if self.stopped.is_some() || (!force && !n.visible) {
            return;
        }
        // An object at opacity 0 draws nothing; EPS has no opacity, so writing it would paint it.
        if n.opacity.is_nan() || n.opacity <= 0.0 {
            return;
        }
        if let NodeKind::Layer { template: true, .. } = n.kind {
            return;
        }
        if self.size() >= self.max_body {
            self.warn(TOO_LARGE);
            return;
        }
        // Off the region, an object is still written when brush art painted along its brushed
        // strokes, or those of the objects in it, can reach the region, or when its type or the art
        // of a file placed in it can paint past its box onto the region. Brush art along glyphs
        // starts where they end, so the two add up. So does what live effects in the art add.
        let off = |b: Rect, reach: f64| !overlaps(b.inflate(1.0 + reach, 1.0 + reach), self.region);
        let reach = || {
            vectorcraft_brush::reach_within(&self.symbols, n)
                + vectorcraft_effects::type_reach_within(&self.symbols, n)
                + self.brush_effects.reach(&self.symbols, &self.brushes, n)
        };
        match n.visual_bounds_with(&self.symbols) {
            Some(b) if !force && off(b, 0.0) && off(b, reach()) => return,
            None if !n.is_container() => return,
            _ => {}
        }
        self.note_losses(n);
        let (was, placed, codes, glyphs) = (self.body.len(), self.placements.len(), self.codes.len(), self.used_order.len());
        let (size, painted, warnings) = (self.size(), self.painted, self.warnings.len());
        let outer_short = std::mem::take(&mut self.cut_short);
        match &n.kind {
            NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } => {
                page_pieces(children, self.page_xf * self.placed).iter().for_each(|c| self.node(c, false));
            }
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => self.clip_group(children),
            NodeKind::Path { path, rule, guide, .. } => {
                if !*guide {
                    self.shape(n, &path.to_bezpath(), *rule);
                }
            }
            NodeKind::Compound { children, rule } => {
                let mut bp = BezPath::new();
                for p in children.iter().filter_map(|c| c.path_data()) {
                    bp.extend(p.to_bezpath());
                }
                self.shape(n, &bp, *rule);
            }
            NodeKind::Text(t) => self.text(n, t),
            NodeKind::Image(im) if !n.is_distorted_image() => {
                let shown = self.doc.shown_image(n, im);
                let im = &*shown;
                let blob = self.doc.image_blob(im);
                match n.extras().colorize.as_deref() {
                    // On a plate, an overprinting image whose color puts none of the plate's ink
                    // down is drawn as nothing, as such a solid color is ([`Self::on_plate`]).
                    Some(p)
                        if self.plate
                            && self.o.overprint == Overprint::Preserve
                            && n.colorize_overprints()
                            && vectorcraft_doc::overprint::is_white(p) => {}
                    Some(p @ Paint::Solid { .. }) if self.draws_colorized(blob) => {
                        let discarded = self.discards_image_white(p);
                        let pixelated = n.extras().pixelated;
                        if self.in_rip && self.overprinting && discarded {
                            self.knocked_out(|s| s.colorized_image(im, blob, p, false, n.colorize_opaque(), pixelated));
                        } else {
                            let on = self.overprint_on((n.colorize_overprints() || self.brush_overprints) && !discarded);
                            // Inside an overprinting pattern fill the image overprints with its tiles.
                            let overprinting = self.overprinting;
                            self.colorized_image(im, blob, p, overprinting, n.colorize_opaque(), pixelated);
                            self.overprint_off(on);
                        }
                    }
                    _ => {
                        // The profile matters only where a CMYK image is written in RGB.
                        let embedded = !self.cmyk && vectorcraft_render::shows_embedded_profile(self.doc, n);
                        let key = ImageKey::Placed(im.key.clone(), embedded);
                        self.image(key, blob, (im.width, im.height), im.xf, n.extras().pixelated);
                    }
                }
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                if let Some(art) = self.symbol_art(n, symbol, *xf) {
                    self.nest += 1;
                    self.node(&art, true);
                    self.nest -= 1;
                }
            }
            // Live blends, envelopes, meshes and repeats (and distorted images) are written as
            // their evaluated art.
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. }
            | NodeKind::Image(_) => {
                let written = vectorcraft_effects::WrittenArt { clear: false, masks: false, ..Default::default() };
                // The pieces of a mesh keep the inks of their patch, for `warn_mesh_ink_loss`.
                let (g, copies) = vectorcraft_doc::symbol_overrides::with_source_inks(|| self.live_art(n, written));
                let groups = std::mem::replace(&mut self.undistorted_groups, copies == vectorcraft_effects::UndistortedCopies::Groups);
                for c in g.children().into_iter().flatten() {
                    self.node(c, false);
                }
                self.undistorted_groups = groups;
                if copies == vectorcraft_effects::UndistortedCopies::All {
                    self.warn_undistorted(painted);
                }
            }
            // Ruler guides draw on screen only.
            NodeKind::RulerGuide { .. } => {}
        }
        match n.kind {
            NodeKind::Group { .. } if self.undistorted_groups && vectorcraft_effects::is_undistorted_group(n) => self.warn_undistorted(painted),
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Image(_) if self.size() > size => {
                self.painted = painted + 1;
            }
            _ => {}
        }
        if self.does_not_fit(outer_short) {
            self.painted = painted;
            self.body.truncate(was);
            self.unplace(placed);
            self.forget_codes(codes);
            self.forget_glyphs(glyphs);
            self.forget_paint_warnings(warnings);
            self.warn(TOO_LARGE);
        }
    }

    /// The art of `n`, an instance of `symbol` placed by `xf`, within the objects that the symbol
    /// instances of the page may hold together ([`vectorcraft_doc::MAX_SYMBOL_NODES`]). `None`, with a
    /// warning, past that and past [`MAX_NEST`]. An instance that does not fit takes nothing from what
    /// the later ones have left. One whose PostScript is taken back at the page limit stays counted:
    /// the count also bounds how many instances are tried. The symbols in cut tiles
    /// ([`Self::tile_cuts`]) are bounded by the search for the cuts and by [`Self::tile_work`].
    fn symbol_art(&mut self, n: &Node, symbol: &str, xf: Affine) -> Option<Node> {
        let doc = self.doc;
        if self.symbol_nodes >= vectorcraft_doc::MAX_SYMBOL_NODES {
            self.warn(SYMBOLS_LEFT_OUT);
            return None;
        }
        let sym = doc.symbols.iter().find(|s| s.name == symbol)?;
        if self.nest >= MAX_NEST {
            self.warn(NESTED);
            return None;
        }
        let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
        let most = doc.symbol_slice_map(symbol, xf).map_or_else(|| art.count_with_masks() as u64, |m| m.most_placed(&art, doc));
        let placed = vectorcraft_doc::charge_symbol_art(&mut self.symbol_nodes, most, || {
            let placed = doc.place_symbol_art(symbol, &art, xf);
            let count = placed.as_ref().map_or(0, |a| a.count_with_masks() as u64);
            (placed, count)
        });
        if placed.is_none() {
            self.warn(SYMBOLS_LEFT_OUT);
        }
        placed.flatten()
    }

    /// The art that live object or distorted image `n` is written as, with the fills and strokes of
    /// the groups in it as paths ([`vectorcraft_effects::expand_painted`]), and where it has the copies
    /// of distorted Repeaters.
    fn live_art(&mut self, n: &Node, written: vectorcraft_effects::WrittenArt) -> (Node, vectorcraft_effects::UndistortedCopies) {
        let mut copies = vectorcraft_effects::UndistortedCopies::None;
        let (art, painted) = vectorcraft_effects::expand_painted(self.doc, || {
            let (art, found) = vectorcraft_effects::expand_with_undistorted_copies(self.doc, n, written, self.placed);
            copies = found;
            art
        });
        if !painted {
            self.warn(vectorcraft_effects::GROUP_PAINT_LEFT_OUT);
        }
        (art, copies)
    }

    /// Whether the object just written goes past the page limit, or holds cut tiles that do. `outer_short`
    /// is [`Self::cut_short`] of the object around it.
    fn does_not_fit(&mut self, outer_short: bool) -> bool {
        std::mem::replace(&mut self.cut_short, outer_short) || self.size() > self.max_body
    }

    /// Report a Repeater written without its distortion when the page holds some of its copies, which
    /// were written after the first `painted` objects ([`Self::painted`]). [`Self::node`] takes the
    /// report back together with the copies.
    fn warn_undistorted(&mut self, painted: usize) {
        if self.painted > painted {
            self.warn(vectorcraft_effects::REPEATER_UNDISTORTED);
        }
    }

    /// Remove warnings added by discarded paint about Repeater distortion, lost mesh inks or a contour
    /// gradient drawn at a lower resolution.
    fn forget_paint_warnings(&mut self, first: usize) {
        let of_art = [vectorcraft_effects::REPEATER_UNDISTORTED, REGISTRATION_MESHES, SPOT_MESHES, ContourRaster::REDUCED_WARNING];
        let mut index = 0;
        self.warnings.retain(|w| {
            let keep = index < first || !of_art.contains(&w.as_str());
            index += 1;
            keep
        });
    }

    /// Take the glyphs `used` gained after its first `n` back out of it.
    fn forget_glyphs(&mut self, n: usize) {
        for (face, gid) in self.used_order.drain(n.min(self.used_order.len())..) {
            if let Some(gids) = self.used.get_mut(&face) {
                gids.remove(&gid);
                if gids.is_empty() {
                    self.used.remove(&face);
                }
            }
        }
    }

    /// How long the page body will be: what is written and what its image placements add.
    fn size(&self) -> usize {
        self.body.len().saturating_add(self.pending)
    }

    /// Take back the image placements after the first `n`, last first.
    fn unplace(&mut self, n: usize) {
        while self.placements.len() > n {
            let Some((_, i)) = self.placements.pop() else { break };
            let Some(code) = self.codes.get_mut(i) else { continue };
            code.uses = code.uses.saturating_sub(1);
            let cost = if code.uses == 0 { code.inline_len } else { code.ref_len };
            self.pending = self.pending.saturating_sub(cost);
        }
    }

    /// A clipping group: the art inside its clipping path's outline. The clipping path's fills
    /// paint behind the art (clipped) and its strokes over it (not clipped).
    fn clip_group(&mut self, children: &[Arc<Node>]) {
        let Some((clip, rest)) = vectorcraft_doc::split_clipping_path(children) else { return };
        let paint = clip.clip_paint();
        if let Some(background) = &paint.background {
            self.node(background, false);
        }
        // Nothing to clip by hides the clipped art.
        let Some((outline, rule)) = vectorcraft_effects::clip_outline(clip) else { return };
        self.line("q");
        self.push_path(&outline);
        self.body.push_str(clip_op(rule));
        if let Some(fill) = &paint.fill {
            self.node(fill, false);
        }
        rest.for_each(|c| self.node(c, false));
        self.line("Q");
        if let Some(stroke) = &paint.stroke {
            self.node(stroke, false);
        }
    }

    /// Warn about what EPS can't hold in `n`'s look.
    fn note_losses(&mut self, n: &Node) {
        if n.opacity < 1.0 || n.blend != BlendMode::Normal || n.extras().mask.as_ref().is_some_and(|m| !m.disabled) {
            self.warn(TRANSPARENCY);
        }
        // Asked until the first warning: it can take the art of brushes.
        if !self.warnings.iter().any(|w| w == RASTER_FX)
            && vectorcraft_effects::raster_effects_draw(self.doc, n, true, &mut self.look_left, &mut |path, st, left| {
                self.brushes.art_along(self.doc, path, st, left)
            })
        {
            self.warn(RASTER_FX);
        }
    }

    /// Warn when a fill's or stroke's own opacity or blending mode can't be written.
    fn note_item(&mut self, opacity: f32, blend: BlendMode) {
        if opacity < 1.0 || blend != BlendMode::Normal {
            self.warn(TRANSPARENCY);
        }
    }

    /// A path's fills and strokes, in paint order; those at opacity 0 draw nothing and are left out.
    fn shape(&mut self, n: &Node, bp: &BezPath, rule: FillRule) {
        if bp.elements().is_empty() {
            return;
        }
        if n.appearance.keeps_outline() {
            let places = self.places();
            push_unpainted(&mut self.body, bp, rule, places);
        }
        let bounds = bp.bounding_box();
        for item in n.appearance.items.iter().filter(|i| i.opacity() > 0.0) {
            match item {
                AppearanceItem::Fill(fl) if fl.visible && !fl.paint.is_none() => {
                    self.note_item(fl.opacity, fl.blend);
                    let overprint = self.overprints(fl.overprint, &fl.paint);
                    self.fill(bp, rule, &fl.paint, bounds, overprint);
                    self.warn_mesh_ink_loss(n);
                }
                AppearanceItem::Stroke(st) if st.visible && !st.paint.is_none() && st.width > 0.0 && st.width.is_finite() => {
                    self.stroke(bp, rule, st, bounds);
                }
                _ => {}
            }
        }
    }

    /// Fill `bp` (by `rule`) with paint `p`; `bounds` places unplaced gradients and patterns.
    fn fill(&mut self, bp: &BezPath, rule: FillRule, p: &Paint, bounds: Rect, overprint: bool) {
        if p.is_none() || self.leaves_ink(overprint, p) {
            return;
        }
        if let Paint::Gradient(g) = p
            && g.contour().is_some()
        {
            self.contour_fill(g, bp, rule, overprint || self.tiles_keep_below);
            return;
        }
        let on = self.overprint_on(overprint);
        match p {
            Paint::None => {}
            Paint::Solid { .. } => self.draw_solid(p, |s| {
                s.push_path(bp);
                s.body.push_str(fill_op(rule));
            }),
            _ => {
                self.line("q");
                self.push_path(bp);
                self.body.push_str(clip_op(rule));
                self.paint_overprinting(overprint, p, bounds, bp.bounding_box());
                self.line("Q");
            }
        }
        self.overprint_off(on);
    }

    /// Fill `bp` with contour gradient `g`: with an image of what the page shows of it, else with an
    /// image of the whole contour in larger cells, else with coarser images of what the page shows.
    /// One color stands in for an image that the page has no room for.
    fn contour_fill(&mut self, g: &GradientPaint, bp: &BezPath, rule: FillRule, overprint: bool) {
        let (body, warnings) = (self.body.len(), self.warnings.len());
        let (placed, codes, left_out) = (self.placements.len(), self.codes.len(), self.left_out);
        let whole = g.contour().map(|contour| contour.bounds(bp.bounding_box()));
        // A cell takes at most five bytes of the page (four inks in ASCII85), and one image takes at
        // most a quarter of the page. The limit is the same for every image, so equal gradients
        // encode the same and share one image.
        let limit = ((self.max_body / (4 * 5)) as f64).sqrt().clamp(ContourRaster::MIN_SIDE_LIMIT, ContourRaster::MAX_SIDE);
        let mut on_page = ContourImage { region: Some(self.region), max_side: limit, finest: None, bounds: None };
        let mut tried_whole = false;
        loop {
            let Err(coarser) = self.contour_image(g, bp, rule, overprint, &mut on_page) else { return };
            self.take_back_contour([body, warnings, placed, codes, left_out]);
            if !tried_whole && on_page.bounds.is_some_and(|bounds| whole != Some(bounds)) {
                tried_whole = true;
                let mut image = ContourImage { region: None, max_side: limit, finest: on_page.finest.take(), bounds: on_page.bounds };
                if self.contour_image(g, bp, rule, overprint, &mut image).is_ok() {
                    return;
                }
                self.take_back_contour([body, warnings, placed, codes, left_out]);
                on_page.finest = image.finest;
            }
            // A page that is nearly full takes a coarser image, as long as it shows each part.
            let Some(side) = coarser else { break };
            on_page.max_side = side;
        }
        self.contour_fallback(g, bp, rule, overprint);
    }

    /// Take back an image of a contour gradient that was not drawn: what was added since the body, the
    /// warnings, the placements, the codes and the count of images left out had these sizes.
    fn take_back_contour(&mut self, [body, warnings, placed, codes, left_out]: [usize; 5]) {
        self.body.truncate(body);
        self.warnings.truncate(warnings);
        self.unplace(placed);
        self.forget_codes(codes);
        self.left_out = left_out;
    }

    fn contour_fallback(&mut self, g: &GradientPaint, bp: &BezPath, rule: FillRule, overprint: bool) {
        let Some(stop) = g.gradient.stops.first().filter(|stop| stop.opacity > 0.0) else {
            self.warn("a contour gradient could not be rasterized and was left out");
            return;
        };
        if stop.plates.is_some() {
            self.warn("a contour gradient's first-stop fallback cannot preserve mixed inks");
        }
        let (body, setup, spots, device_n) = (self.body.len(), self.setup.len(), self.spots.len(), self.device_n.len());
        let ink = self.solid(&stop.color, stop.swatch.as_deref(), stop.tint);
        if self.plate && overprint && matches!(ink, Ink::Process(space, values) if space.paper(&values[..space.n()])) {
            self.warn("a contour gradient could not be rasterized and its first stop puts no ink on the plate");
            return;
        }
        let paint = Paint::Solid { color: stop.color, swatch: stop.swatch.clone(), tint: stop.tint };
        let on = self.overprint_on(self.overprints(overprint, &paint));
        self.draw_solid(&paint, |s| {
            s.push_path(bp);
            s.body.push_str(fill_op(rule));
        });
        self.overprint_off(on);
        if self.size() > self.max_body {
            // Keep the other rows and discard any ink definition introduced by this fallback.
            self.body.truncate(body);
            self.setup.truncate(setup);
            self.spots.truncate(spots);
            self.device_n.truncate(device_n);
            self.warn("a contour gradient was left out because its first-stop fallback exceeds the EPS page size limit");
            return;
        }
        self.warn("a contour gradient could not be rasterized and uses its first color stop");
        if stop.opacity < 1.0 {
            self.warn(TRANSPARENCY);
        }
    }

    /// [`Self::paint_area`] for a fill or stroke that overprints when `overprint` is true.
    fn paint_overprinting(&mut self, overprint: bool, p: &Paint, bounds: Rect, area: Rect) {
        let outer = (self.keep_below, self.tiles_keep_below);
        self.keep_below = self.plate && (overprint || self.tiles_keep_below);
        self.tiles_keep_below = self.keep_below && matches!(p, Paint::Pattern { .. });
        self.paint_area(p, bounds, area);
        (self.keep_below, self.tiles_keep_below) = outer;
    }

    /// Paint all of `area` (inside the current clip) with gradient or pattern `p`, placed on
    /// `bounds`.
    fn paint_area(&mut self, p: &Paint, bounds: Rect, area: Rect) {
        let doc = self.doc;
        match p {
            Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform => self.field_image(g, bounds, area),
            Paint::Gradient(g) => self.gradient(g, bounds, area),
            Paint::Pattern { pattern, xf } => match doc.pattern(pattern) {
                Some(def) if def.nests_too_deep(*xf, self.pattern_depth) => {
                    self.one_paint_pattern(def, bounds, area, [NESTED_WARNING, NESTED_OFF_PLATE_WARNING]);
                }
                Some(def) => {
                    let offsets = def.offsets_placed(*xf, area);
                    if offsets.is_empty() && def.exceeds_tile_limit(*xf, area) {
                        self.one_paint_pattern(def, bounds, area, [PATTERN_TILES, PATTERN_OFF_PLATE]);
                    } else if self.tiles_fit(def, *xf, offsets.len()) {
                        self.tiles(def, *xf, &offsets, area);
                    } else {
                        // The tiles that reach the page can fit where all of them don't.
                        let shown = area.intersect(self.region);
                        let on_page = def.offsets_placed(*xf, shown);
                        if on_page.len() < offsets.len() && self.tiles_fit(def, *xf, on_page.len()) {
                            self.tiles(def, *xf, &on_page, shown);
                        } else {
                            self.one_paint_pattern(def, bounds, area, [TILES_TOO_DETAILED, TILES_TOO_DETAILED_OFF_PLATE]);
                        }
                    }
                }
                None if self.plate => self.warn(MISSING_PATTERN_OFF_PLATE),
                None => {
                    self.warn(MISSING_PATTERN);
                    self.draw_solid(&Paint::solid(Color::Gray { k: 0.5 }), |s| s.rect_fill(area));
                }
            },
            Paint::Solid { .. } => self.draw_solid(p, |s| s.rect_fill(area)),
            Paint::None => {}
        }
    }

    /// Whether the page has room for `count` tiles of `def`, placed by `paint_xf`
    /// ([`TileWork::reserve_typed`]). Type that a print job's fonts show counts by its text, with the
    /// outlines that are drawn beside it ([`type_beside_text`]). Where gradients are stepped fills, each
    /// of their bands counts ([`Self::bands`]). On a page that the output device separates, overprinting
    /// art counts once for each ink it is drawn in alone ([`Self::gradient`], [`Self::overprint_passes`]),
    /// and all of a tile's art overprints where the fill does.
    fn tiles_fit(&mut self, def: &PatternDef, paint_xf: Affine, count: usize) -> bool {
        let doc = self.doc;
        let by_ink = self.in_rip && self.o.overprint == Overprint::Preserve;
        let writer = TileWriter {
            type_outlines: self.fonts.is_none(),
            type_strokes: TypeStrokes::InType,
            trimmed_outlines: true,
            clipped_strokes: true,
            conic_wedges: CONIC_WEDGE_COUNT,
            diamond_quadrants: true,
            gradient_bands: if self.smooth_gradients() { 0 } else { MAX_STEPS },
            gradients_by_ink: by_ink,
            solids_by_ink: by_ink && self.o.level != Level::Three,
            overprinting: by_ink && self.overprinting,
            inline_depth: vectorcraft_doc::MAX_INLINE_DEPTH,
            ..TileWriter::default()
        }
        .drawn_under(self.placed * paint_xf);
        let (brushes, effects) = (&self.brushes, &self.brush_effects);
        let mut art = |path: Option<&BezPath>, st: &StrokeLayer, left: &mut usize| {
            let (brush, path) = (brushes.stroke(doc, st)?, path?);
            let pieces = vectorcraft_brush::stroke_pieces_within(doc, &brush, path, st, left);
            // Pieces that already hold too much are measured as they are.
            Some(if *left == 0 { pieces } else { effects.measure(doc, pieces) })
        };
        let fonts = self.fonts;
        let mut type_art = |n: &Node, t: &TextObject| {
            let fonts = fonts?.borrow();
            let layout = vectorcraft_text::laid_out(t);
            let mut shown = |run: &TextRun, _, g: &PositionedGlyph| {
                matches!(run.style.fill, Paint::Solid { .. }) && fits_a_font(g) && fonts.shows(g.font_id, g.gid, g.outline.elements().len())
            };
            Some(type_beside_text(n, t, &layout, &n.appearance.items, &mut shown))
        };
        self.tile_work.reserve_typed(doc, def, count, writer, &mut art, &mut type_art)
    }

    /// Draw the tiles of `def`, placed by `paint_xf`, at `offsets`
    /// ([`PatternDef::offsets_covering`]), inside the current clip and `area`. Each is drawn in the space its
    /// art is stored in, under the tile's placement, as the canvas draws it: its strokes, dashes,
    /// brush art and symbols take the pattern's scale with it.
    /// The tiles of an overprinting fill overprint what is below it, and their objects cover each other
    /// ([`Self::tile_cuts`]). When part of tiles cut that way is left out at the page limit, [`Self::node`]
    /// leaves out the object they fill.
    fn tiles(&mut self, def: &PatternDef, paint_xf: Affine, offsets: &[Vec2], area: Rect) {
        match self.tile_cuts(def, paint_xf, offsets, area) {
            TileCuts::Apart => self.draw_tiles(def, paint_xf, offsets, None),
            TileCuts::Cut(cuts) => {
                let left_out = self.left_out;
                self.draw_tiles(def, paint_xf, offsets, Some(cuts.as_ref()));
                // What is left out at the page limit may have covered an object that was cut for it.
                self.cut_short |= self.left_out > left_out;
            }
            TileCuts::Mixed => {
                self.warn(TILES_KNOCK_OUT);
                let outer = std::mem::replace(&mut self.tiles_keep_below, false);
                self.knocked_out(|s| s.draw_tiles(def, paint_xf, offsets, None));
                self.tiles_keep_below = outer;
            }
        }
    }

    /// [`Self::tiles`] in the current overprint state, with their objects cut out of one another as
    /// `cuts` says.
    fn draw_tiles(&mut self, def: &PatternDef, paint_xf: Affine, offsets: &[Vec2], cuts: Option<&CutTiles>) {
        let (region, placed, drawn) = (self.region, self.placed, self.drawn_space);
        self.drawn_space = def.drawn_space(placed * paint_xf, drawn);
        self.pattern_depth += 1;
        for (i, &o) in offsets.iter().enumerate() {
            if self.size() >= self.max_body {
                self.warn(TOO_LARGE);
                break;
            }
            let m = paint_xf * def.instance_xf(o);
            let was = self.body.len();
            self.line("q");
            // In the space around it, which another tile can have enlarged.
            ps::push_placement(&mut self.body, m, ps::places_at(max_stretch(placed)));
            self.line(" cm");
            self.region = m.inverse().transform_rect_bbox(region);
            self.placed = placed * m;
            let empty = self.size();
            if let Some(cuts) = cuts {
                self.cut_tile(cuts, i);
            } else {
                // Hidden art stays hidden, as on the canvas.
                for n in def.art.iter().filter(|n| n.visible) {
                    self.node(n, true);
                }
            }
            if self.size() == empty {
                self.body.truncate(was);
            } else {
                self.line("Q");
            }
        }
        self.pattern_depth -= 1;
        (self.region, self.placed, self.drawn_space) = (region, placed, drawn);
    }

    /// Fill `area` with one paint for pattern `def`, whose tiles aren't written: it is nested too
    /// deep, needs more tiles than a fill places, or its tiles hold too much. The first of the warnings
    /// is for the paint, and the second for a fill left out of a plate.
    fn one_paint_pattern(&mut self, def: &PatternDef, bounds: Rect, area: Rect, [written, left_out]: [&str; 2]) {
        let doc = self.doc;
        match def.stand_in_paint(self.plate, &|st| self.brushes.stroke(doc, st).is_some()) {
            Some(found) if found.paint.is_none() => {}
            // Gray on a plate is the plate's own ink, which the art may not use.
            None if self.plate => self.warn(left_out),
            found => {
                self.warn(written);
                let vectorcraft_doc::StandIn { paint: p, overprint, blend, opacity, .. } =
                    found.unwrap_or_else(|| vectorcraft_doc::StandIn::plain(Paint::solid(Color::gray(0.5))));
                // Overprinting paper white puts no ink on the plate.
                if self.plate && (overprint || self.keep_below) && vectorcraft_doc::overprint::is_white(&p) {
                    return;
                }
                self.note_item(opacity, blend);
                let on = self.overprint_on(self.overprints(overprint, &p));
                self.paint_area(&p, bounds, area);
                self.overprint_off(on);
            }
        }
    }

    /// Fill rectangle `r` (a little larger, so its edges fall outside any clip it fills).
    fn rect_fill(&mut self, r: Rect) {
        let r = r.abs().inflate(1.0, 1.0);
        self.push_nums(&[r.x0, r.y0, r.width(), r.height()]);
        self.line("rectfill");
    }

    /// Paint stroke `st` of the shape `bp` (filled by `rule`; geometric bounds `bounds`).
    fn stroke(&mut self, bp: &BezPath, rule: FillRule, st: &StrokeLayer, bounds: Rect) {
        if !stroke::is_plain(st) && self.brush_art(bp, st) {
            return;
        }
        if matches!(&st.paint, Paint::Gradient(g) if g.contour().is_some() && g.has_only_transparent_stops()) {
            return;
        }
        self.note_item(st.opacity, st.blend);
        let overprint = self.overprints(st.overprint, &st.paint);
        if self.leaves_ink(overprint, &st.paint) {
            return;
        }
        let paint_bounds = st.paint_bounds(bounds);
        if paints_area(&st.paint) {
            // The area the stroke paints, as Outline Stroke makes it, painted with the pattern's
            // tiles or the gradient's image.
            let path = PathData::from_bezpath(bp);
            let region = if matches!(&st.paint, Paint::Gradient(g) if g.contour().is_some()) {
                match stroke::contour_region_placed(&path, rule, st, self.placed) {
                    Ok(region) => region,
                    Err(_) => {
                        self.warn("a contour stroke outline could not be written and was left out");
                        return;
                    }
                }
            } else {
                stroke::outline_region_placed(&path, rule, st, self.placed)
            };
            self.fill(&region.to_bezpath(), FillRule::NonZero, &st.paint.stroke_as_fill(), paint_bounds, overprint);
            return;
        }
        let w = stroke::for_writer_placed(bp, rule, st, self.placed);
        // Type's bounds leave out an underline under trailing spaces.
        let reach = w.reach(st, bounds.union(bp.bounding_box()));
        let sided = match w.side {
            Some(StrokeAlign::Inside) => {
                self.line("q");
                self.push_path(bp);
                self.body.push_str(clip_op(rule));
                true
            }
            Some(StrokeAlign::Outside) => {
                // Everything outside the path, in a frame around all the stroke reaches.
                let (outside, exact) = stroke::outside_clip(bp, rule, reach.inflate(1.0, 1.0), max_stretch(self.placed));
                if !exact {
                    self.warn(stroke::OUTSIDE_CLIP_INEXACT);
                }
                self.line("q");
                self.push_path(&outside);
                self.body.push_str(clip_op(FillRule::EvenOdd));
                true
            }
            _ => false,
        };
        let w = w.with_dots(bp, st, false);
        match &w.shape {
            WrittenShape::Stroke { width } => {
                let on = self.overprint_on(overprint);
                self.line_style(st, *width);
                match &st.paint {
                    p @ Paint::Solid { .. } => self.draw_solid(p, |s| {
                        s.push_path(bp);
                        s.line("S");
                    }),
                    p => {
                        // A gradient within the stroke: the stroke's outline as a clip.
                        self.line("q");
                        self.push_path(bp);
                        self.line("strokepath W");
                        self.paint_overprinting(overprint, p, paint_bounds, reach);
                        self.line("Q");
                    }
                }
                self.overprint_off(on);
            }
            WrittenShape::Fill(outlines) if st.path_gradient().is_some() => {
                // A gradient along or across the stroke: slices clipped to its outlines.
                if let Some(ws) = stroke::written_slices_placed(bp, rule, st, outlines, self.placed) {
                    if ws.straightened {
                        self.warn(SPREAD_STRAIGHTENED);
                    }
                    if ws.simplified {
                        self.warn(SPREAD_SIMPLIFIED);
                    }
                    self.line("q");
                    self.push_path(&ws.clip);
                    self.body.push_str(clip_op(FillRule::NonZero));
                    if let Some(g) = st.path_gradient() {
                        self.gradient_slices(&g.gradient, &ws, overprint);
                    }
                    self.line("Q");
                }
            }
            WrittenShape::Fill(outlines) => {
                for o in outlines {
                    self.fill(o, FillRule::NonZero, &st.paint, paint_bounds, overprint);
                }
            }
        }
        if sided {
            self.line("Q");
        }
    }

    /// Paint character stroke `st` of the glyphs `bp` in text space, which [`Self::placed`] places.
    /// A stroke written as its outline is drawn in a space enlarged to about the size it is shown at
    /// ([`stroke::enlarged_for_writer`]). Other strokes are drawn in text space. The inner lobes
    /// trimmed are those the stroke loses at its own size, as on the canvas.
    fn char_stroke(&mut self, bp: &BezPath, st: &StrokeLayer, bounds: Rect) {
        let clear = matches!(&st.paint, Paint::Gradient(g) if g.contour().is_some() && g.has_only_transparent_stops());
        let enlarged = if clear { None } else { stroke::enlarged_for_writer(bp, FillRule::NonZero, st, self.placed, paints_area(&st.paint)) };
        let Some((enlarged, area)) = enlarged else {
            let stretch = max_stretch(self.placed).max(1.0);
            if matches!(st.paint, Paint::Pattern { .. }) {
                // The strokes in the pattern's tiles are trimmed at the size they are placed at.
                let (path, placed) = (PathData::from_bezpath(bp), self.placed);
                let area = stroke::with_enlarged_lobe_cutoff(stretch, || stroke::outline_region_placed(&path, FillRule::NonZero, st, placed));
                self.note_item(st.opacity, st.blend);
                let overprint = self.overprints(st.overprint, &st.paint);
                self.fill(&area.to_bezpath(), FillRule::NonZero, &st.paint, st.paint_bounds(bounds), overprint);
            } else {
                stroke::with_enlarged_lobe_cutoff(stretch, || self.stroke(bp, FillRule::NonZero, st, bounds));
            }
            return;
        };
        let st = &enlarged.stroke;
        let larger = Affine::scale(enlarged.scale);
        let bounds = larger.transform_rect_bbox(bounds);
        self.line("q");
        let _ = writeln!(self.body, "1 {} div dup scale", ps::num(enlarged.scale));
        let (region, placed) = (self.region, self.placed);
        self.region = larger.transform_rect_bbox(region);
        self.placed = placed * larger.inverse();
        match area {
            Some(area) => {
                self.note_item(st.opacity, st.blend);
                let overprint = self.overprints(st.overprint, &st.paint);
                self.fill(&area.to_bezpath(), FillRule::NonZero, &st.paint.stroke_as_fill(), st.paint_bounds(bounds), overprint);
            }
            None => {
                // A path enlarged by less than it is shown at is outlined larger by the rest.
                let scale = enlarged.scale * max_stretch(self.placed).max(1.0);
                stroke::with_enlarged_lobe_cutoff(scale, || self.stroke(&enlarged.path, FillRule::NonZero, st, bounds));
            }
        }
        (self.region, self.placed) = (region, placed);
        self.line("Q");
    }

    /// The line width, cap, join, miter limit and dashes of `st` at `width`.
    fn line_style(&mut self, st: &StrokeLayer, width: f64) {
        let cap = match st.cap {
            LineCap::Butt => 0,
            LineCap::Round => 1,
            LineCap::Square => 2,
        };
        let join = match st.join {
            LineJoin::Miter => 0,
            LineJoin::Round => 1,
            LineJoin::Bevel => 2,
        };
        let places = self.places();
        let s = &mut self.body;
        ps::push_num_places(s, width, places);
        let _ = write!(s, " w {cap} J {join} j ");
        ps::push_num(s, if st.miter_limit.is_finite() { st.miter_limit.max(1.0) } else { 10.0 });
        s.push_str(" M ");
        push_dash(s, st, places);
    }

    /// Paint stroke `st` of `bp` with its brush art. False when it has no known brush.
    fn brush_art(&mut self, bp: &BezPath, st: &StrokeLayer) -> bool {
        if self.nest >= MAX_NEST {
            return false;
        }
        let doc = self.doc;
        let Some(b) = self.brushes.stroke(doc, st) else { return false };
        // The separator leaves out the art without the plate's ink of a stroke that overprints.
        let kept = self.tiles_keep_below.then(|| StrokeLayer { overprint: true, ..st.clone() });
        let st = kept.as_ref().unwrap_or(st);
        let plate = doc.brush_plate.as_ref().filter(|plate| self.plate && plate.is_postscript());
        let mut used = 0;
        let mut budget = vectorcraft_brush::BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
        budget.depth_limit = (MAX_NEST - self.nest - 1) as usize;
        let effects = |pieces| self.brush_effects.bake(doc, pieces);
        budget.effects = Some(&effects);
        // On a page that the output device separates, brush colors separate as the art's do, once,
        // from the paint the stroke was given.
        let convert = doc.brush_plate.as_ref().filter(|_| self.in_rip);
        let given = convert.and(st.plate_source.as_deref()).map(|p| StrokeLayer { paint: p.clone(), ..st.clone() });
        let source = given.as_ref().unwrap_or(st);
        let (art, _) = vectorcraft_brush::drawing_pieces_with_budget(doc, &b, bp, source, plate, Default::default(), &mut budget);
        if budget.left_out {
            self.warn(BRUSH_ART_LEFT_OUT);
        }
        self.note_item(st.opacity, st.blend);
        self.nest += 1;
        let overprints = self.brush_overprints;
        self.brush_overprints |= !self.plate && st.overprint;
        for mut piece in art {
            if let Some(convert) = convert {
                convert.convert(&mut piece);
            }
            self.node(&piece, false);
        }
        self.brush_overprints = overprints;
        self.nest -= 1;
        true
    }

    // ---------- type ----------

    /// Type as glyph outlines with their underline and strikethrough bars: the object's own fills
    /// and strokes below and above the characters, each run's fill and stroke in text space, and the
    /// inline graphics over the characters ([`Self::inline_graphics`]).
    fn text(&mut self, n: &Node, t: &TextObject) {
        if !self.draws_through(t.xf) {
            return;
        }
        let resolved = self.doc.inline_resolved(t);
        let t = &*resolved;
        // The type path's own fills and strokes paint behind the characters.
        if let Some(shape) = n.type_path_shape()
            && let NodeKind::Path { path, rule, .. } = &shape.kind
        {
            self.note_losses(&shape);
            self.shape(&shape, &path.to_bezpath(), *rule);
        }
        let layout = vectorcraft_text::laid_out(t);
        if layout.ruby_omitted {
            self.warn("Ruby readings were omitted to keep text layout bounded");
        }
        let tb = t.xf.transform_rect_bbox(layout.bounds);
        let bars = vectorcraft_text::decorations(&layout, vectorcraft_text::FontDb::global(), t);
        let (below, above) = n.appearance.split_contents();
        let all = (!n.appearance.items.is_empty()).then(|| {
            let mut all = whole_type_outline(&layout, &bars, &n.appearance.items);
            all.apply_affine(t.xf);
            all
        });
        if let Some(all) = &all {
            self.text_items(below, all, tb);
        }
        self.line("q");
        let places = self.places();
        ps::push_placement(&mut self.body, t.xf, places);
        self.line(" cm");
        // Color glyphs' art and the tiles of character patterns are placed in text space.
        let (region, placed) = (self.region, self.placed);
        self.region = t.xf.inverse().transform_rect_bbox(region);
        self.placed = placed * t.xf;
        let glyphs = vectorcraft_text::ByRun::new(&layout.glyphs, t.runs.len(), |g| g.run);
        let ruby = vectorcraft_text::ByRun::new(&layout.ruby, t.runs.len(), |g| g.run);
        let bars = vectorcraft_text::ByRun::new(&bars, t.runs.len(), |(run, _)| *run);
        for (i, run) in t.runs.iter().enumerate() {
            let stroked = run.style.has_stroke();
            let mut outlined = TypePaths::default();
            // With the job's fonts, a run in a solid fill shows its glyphs through them; `art`
            // holds the outlines of those it draws as art.
            let fonts = if matches!(run.style.fill, Paint::Solid { .. }) { self.fonts } else { None };
            let mut shown = vec![];
            let mut art = BezPath::new();
            for (_, g) in glyphs.of(i) {
                outlined.push(&g.outline, stroked);
                match fonts.and_then(|f| self.font_of(f, g)) {
                    Some((face, upem)) => shown.push((face, upem, g)),
                    None if fonts.is_some() => art.extend(g.outline.iter()),
                    None => {}
                }
                // Colour bitmap glyphs (emoji): their images, which the run's paint doesn't paint.
                if let Some((image, to_text)) = g.placed_image() {
                    let key = ImageKey::Glyph(image.blob.content_key());
                    self.image(key, Some(&image.blob), (image.width, image.height), to_text, false);
                }
                // COLR glyphs: their layers, as art (in text space, as the images).
                if let Some(art) = g.placed_colour(Affine::IDENTITY) {
                    self.node(&art, true);
                }
            }
            // Ruby (furigana) glyphs in their base text's run's paint, and the run's underline and
            // strikethrough bars, as the canvas draws them.
            for outline in ruby.of(i).map(|(_, g)| &g.outline).chain(bars.of(i).map(|(_, (_, bar))| bar)) {
                outlined.push(outline, stroked);
                if fonts.is_some() {
                    art.extend(outline.iter());
                }
            }
            if outlined.is_empty() {
                continue;
            }
            // A fill or stroke at opacity 0 draws nothing and is left out.
            if run.style.fill_opacity > 0.0 && !run.style.fill.is_none() {
                self.note_item(run.style.fill_opacity, BlendMode::Normal);
                let overprint = self.overprints(run.style.overprint_fill, &run.style.fill);
                if fonts.is_none() {
                    self.fill(outlined.fill_with_stroke(), FillRule::NonZero, &run.style.fill, layout.bounds, overprint);
                } else {
                    self.show(&shown, &run.style.fill, overprint);
                    if !art.elements().is_empty() {
                        self.fill(&art, FillRule::NonZero, &run.style.fill, layout.bounds, overprint);
                    }
                }
            }
            if run.style.stroke_opacity > 0.0 && run.style.has_stroke() {
                // Character strokes are drawn in text space, with their cap, join and dashes.
                self.char_stroke(outlined.stroke(), &run.style.stroke_layer(), layout.bounds);
            }
        }
        (self.region, self.placed) = (region, placed);
        self.line("Q");
        self.inline_graphics(n);
        if let Some(all) = &all {
            self.text_items(above, all, tb);
        }
    }

    /// The art of the symbols that type `n` shows as inline graphics, where the type places it
    /// ([`vectorcraft_effects::inline_graphics_art`]). When a limit leaves some of it out, none of the
    /// graphics of `n` are written, with a warning. The fills and strokes of the groups in them, such as
    /// the steps of a blend, are written as paths ([`vectorcraft_effects::expand_painted`]).
    fn inline_graphics(&mut self, n: &Node) {
        if vectorcraft_effects::inline_symbols(n).next().is_none() {
            return;
        }
        let doc = self.doc;
        let art = vectorcraft_doc::symbol_overrides::with_source_inks(|| vectorcraft_effects::inline_graphics_art(doc, n));
        let Some(graphics) = art else {
            self.warn(TYPE_GRAPHICS);
            return;
        };
        for graphic in graphics {
            let (graphic, painted) = vectorcraft_effects::expand_painted(doc, || graphic);
            if !painted {
                self.warn(vectorcraft_effects::GROUP_PAINT_LEFT_OUT);
            }
            self.node(&graphic, false);
        }
    }

    /// Some of a type object's own fills and strokes on its glyph outlines `all` (bounds `tb`);
    /// those at opacity 0 draw nothing and are left out.
    fn text_items(&mut self, items: &[AppearanceItem], all: &TypePaths, tb: Rect) {
        if items.is_empty() {
            return;
        }
        let filled = std::cell::LazyCell::new(|| all.fill_with_stroke());
        for item in items.iter().filter(|i| i.opacity() > 0.0) {
            match item {
                AppearanceItem::Fill(fl) if fl.visible && !fl.paint.is_none() => {
                    self.note_item(fl.opacity, fl.blend);
                    let overprint = self.overprints(fl.overprint, &fl.paint);
                    self.fill(*filled, FillRule::NonZero, &fl.paint, tb, overprint);
                }
                AppearanceItem::Stroke(st) if st.visible && !st.paint.is_none() && st.width > 0.0 && st.width.is_finite() => {
                    self.stroke(all.stroke(), FillRule::NonZero, st, tb);
                }
                _ => {}
            }
        }
    }

    /// The job's index of the face of glyph `g` and its units per em when `g` is shown through
    /// the job's fonts `fonts` (recorded in `used`); `None` when it is drawn as an outline: a glyph
    /// with no outline, a color glyph, one bent along a path, or one its face's fonts don't show.
    fn font_of(&mut self, fonts: &RefCell<FontJob>, g: &vectorcraft_text::PositionedGlyph) -> Option<(usize, f64)> {
        if !fits_a_font(g) {
            return None;
        }
        let (face, upem) = fonts.borrow_mut().glyph(g.font_id, g.gid, g.outline.elements().len())?;
        if self.used.entry(face).or_default().insert(g.gid) {
            self.used_order.push((face, g.gid));
        }
        Some((face, upem))
    }

    /// Show `glyphs` (the job's index of each one's face, its units per em, the glyph) through the
    /// job's fonts in solid paint `p`: each glyph at its own place, through a font made for its
    /// size and slant.
    fn show(&mut self, glyphs: &[(usize, f64, &vectorcraft_text::PositionedGlyph)], p: &Paint, overprint: bool) {
        if glyphs.is_empty() || self.leaves_ink(overprint, p) {
            return;
        }
        let on = self.overprint_on(overprint);
        self.draw_solid(p, |s| s.show_glyphs(glyphs));
        self.overprint_off(on);
    }

    /// The operators that show `glyphs` ([`Self::show`]) in the current color.
    fn show_glyphs(&mut self, glyphs: &[(usize, f64, &vectorcraft_text::PositionedGlyph)]) {
        let mut current: Option<(String, [f64; 4])> = None;
        for (face, upem, g) in glyphs {
            // Font units (y up) → text space: the glyph's own map after the flip to y down.
            let [a, b, c, d, e, f] = (g.xf * Affine::scale_non_uniform(*upem, -*upem)).as_coeffs();
            let name = font_name(*face, g.gid >> 8);
            let key = (name, [a, b, c, d]);
            if current.as_ref() != Some(&key) {
                let _ = write!(self.body, "/{} findfont [", key.0);
                let places = self.places().max(6);
                ps::push_nums_places(&mut self.body, &[a, b, c, d], places);
                self.line("0 0] makefont setfont");
                current = Some(key);
            }
            self.push_nums(&[e, f]);
            let _ = writeln!(self.body, "moveto <{:02x}> show", g.gid & 0xff);
        }
    }

    // ---------- gradients ----------

    /// The colour space a gradient's stops are written in, and its stops in it from offset 0 to 1
    /// (midpoints as stops of their own). Offsets are rounded to the seven decimals a shading's
    /// bounds are written with, so two stops written at one offset leave no part between them.
    fn gradient_stops(&mut self, g: &vectorcraft_color::Gradient) -> (GradientSpace, Stops) {
        if g.stops.iter().any(|s| s.opacity < 1.0) {
            self.warn(TRANSPARENCY);
        }
        let (space, raw) = match self.ink_stops(g) {
            Some(inks) => inks,
            None => {
                self.warn_registration(g);
                let (space, raw) = self.process_stops(g);
                (GradientSpace::Process(space), raw)
            }
        };
        let stops = Self::written_stops(&space, raw);
        (space, stops)
    }

    /// The stops `raw` in `space` as [`Self::gradient_stops`] gives them.
    fn written_stops(space: &GradientSpace, raw: RawStops) -> Stops {
        let mut out: Stops = vec![];
        let mut last = 0.0f64;
        for (o, c) in raw {
            let o = written_offset(o, last);
            last = o;
            out.push((o, c));
        }
        match (out.first().cloned(), out.last().cloned()) {
            (Some(first), Some(end)) => {
                if first.0 > 0.0 {
                    out.insert(0, (0.0, first.1));
                }
                if end.0 < 1.0 {
                    out.push((1.0, end.1));
                }
            }
            _ => out = vec![(0.0, vec![0.0; space.n()]), (1.0, vec![0.0; space.n()])],
        }
        out
    }

    /// Fill the slices `ws` of gradient `g`, which runs along or across a stroke, each in the spot inks of
    /// the whole gradient ([`Self::slice_inks`]) or else in the colors of its own piece.
    fn gradient_slices(&mut self, g: &vectorcraft_color::Gradient, ws: &stroke::WrittenSlices, overprint: bool) {
        // The slices that no space holds meet at colors that are no ink's.
        let outer = std::mem::replace(&mut self.process_rgb_mixes, true);
        let mut inks = self.slice_inks(g);
        self.process_rgb_mixes = outer;
        // Otherwise only a slice that ends at a stop has that stop's swatch.
        if !(self.in_rip && inks.as_ref().is_some_and(|inks| inks.whole.is_some())) {
            self.warn_registration(g);
        }
        self.process_rgb_mixes = true;
        for ((shape, paint), span) in ws.slices.iter().zip(&ws.spans) {
            self.slice_stops = inks.as_mut().and_then(|inks| self.stops_of_slice(inks, *span));
            let see_through = matches!(paint, Paint::Gradient(piece) if piece.gradient.stops.iter().any(|s| s.opacity < 1.0));
            if see_through && self.slice_stops.is_some() {
                self.warn(TRANSPARENCY);
            }
            self.fill(shape, FillRule::NonZero, paint, shape.bounding_box(), overprint);
        }
        self.slice_stops = None;
        self.process_rgb_mixes = outer;
    }

    /// The inks of the slices of gradient `g`, which runs along or across a stroke. `None` when it names no
    /// spot ink or mixes by a method that spot inks are not kept in.
    fn slice_inks(&mut self, g: &vectorcraft_color::Gradient) -> Option<SliceInks> {
        let (names, plate_named) = self.gradient_spots(g, &g.reached_stops());
        if !g.method.is_classic() || (names.is_empty() && !plate_named.contains(&true)) {
            return None;
        }
        let (unrolled, _) = g.unrolled_simplified(run_colors(g));
        let gradient = unrolled.into_owned().into_parts()?;
        // The RGB colors of several spot inks at Level 2 are for the slices between two of them alone.
        let warnings = self.warnings.len();
        let whole = match self.kept_ink_stops(&gradient) {
            Some((GradientSpace::Overprint(_), _)) => {
                self.warnings.truncate(warnings);
                None
            }
            whole => whole,
        };
        Some(SliceInks { gradient, whole, part: None })
    }

    /// [`Self::ink_stops`] of all or a part of a gradient along or across a stroke. Without them, the
    /// warnings are left to the slices written in process colors.
    fn kept_ink_stops(&mut self, g: &vectorcraft_color::Gradient) -> Option<InkStops> {
        let warnings = self.warnings.len();
        let inks = self.ink_stops(g);
        if inks.is_none() {
            self.warnings.truncate(warnings);
        }
        inks
    }

    /// The stops of the slice whose piece of the gradient runs from `from` to `to`, in the space of the whole
    /// gradient, or else in one of the stops around that piece alone. `None` when neither keeps the spot inks.
    fn stops_of_slice(&mut self, inks: &mut SliceInks, (from, to): (f64, f64)) -> Option<(GradientSpace, Stops)> {
        let (from, to) = (from as f32, to as f32);
        let (space, stops) = match &inks.whole {
            Some(whole) => whole,
            None => {
                let around = inks.gradient.stops_around(from, to)?;
                if inks.part.as_ref().is_none_or(|(part, _)| *part != around) {
                    let part = inks.gradient.part(around.clone());
                    inks.part = Some((around, self.kept_ink_stops(&part)));
                }
                inks.part.as_ref()?.1.as_ref()?
            }
        };
        let mix = |a: &Vec<f32>, b: &Vec<f32>, v: f32| -> Vec<f32> { a.iter().zip(b).map(|(a, b)| a + (b - a) * v).collect() };
        Some((space.clone(), Self::written_stops(space, cut_stops(stops, from, to, mix))))
    }

    /// Does stop `s` print its tint in every ink of the gradient's space: is it linked to
    /// Registration, where the page has plates? The slices of a stroke and a composite print job
    /// ([`Self::process_rgb_mixes`]) are in process colors instead, except on a page that the output
    /// device separates.
    fn fills_every_plate(&self, s: &vectorcraft_color::GradientStop) -> bool {
        (self.in_rip || !self.process_rgb_mixes) && s.swatch.as_deref() == Some(vectorcraft_color::swatch::REGISTRATION)
    }

    /// The document's spot inks with a plate of their own, which a Registration stop of `g` prints
    /// as well ([`Self::fills_every_plate`]). A spot ink named like a process ink prints on that
    /// ink's plate. Empty when no such stop above a tint of 0 colors a stretch.
    fn registration_spots(&self, g: &vectorcraft_color::Gradient) -> Vec<String> {
        if !self.prints_registration(g) {
            return vec![];
        }
        self.doc.spot_ink_names().into_iter().filter(|n| !PROCESS_PLATES.contains(&n.as_str())).collect()
    }

    /// Does a Registration stop of `g` above a tint of 0 color a stretch, on a page with plates
    /// ([`Self::fills_every_plate`])?
    fn prints_registration(&self, g: &vectorcraft_color::Gradient) -> bool {
        let prints = |s: &vectorcraft_color::GradientStop| self.fills_every_plate(s) && unit(s.tint) > 0.0;
        g.stops.iter().any(prints) && g.stops.iter().zip(g.reached_stops()).any(|(s, r)| r && prints(s))
    }

    /// How the CMYK alternate shows a gradient that prints Registration. In each written stretch, the
    /// stops other than Registration must leave out a common ink for the shared tint to come from
    /// Registration alone. Each end stop must also be Registration or leave out an ink because
    /// stepped fills use those colors beyond the gradient ends. If any check fails, the alternate
    /// adds the inks throughout.
    fn gradient_alternate(&self, g: &vectorcraft_color::Gradient, inks: &[Vec<f32>]) -> Alternate {
        let ends = [g.stops.first().zip(inks.first()), g.stops.last().zip(inks.last())];
        if !ends.into_iter().flatten().all(|(s, amounts)| self.fills_every_plate(s) || amounts.iter().any(|t| *t <= 0.0)) {
            return Alternate::Sum;
        }
        let mut last = g.stops.first().map_or(0.0, |s| written_offset(s.offset, 0.0));
        let fits = g.stops.windows(2).zip(inks.windows(2)).all(|(stops, amounts)| {
            let end = written_offset(stops[1].offset, last);
            if end == last {
                return true;
            }
            last = end;
            let first_registration = self.fills_every_plate(&stops[0]);
            let second_registration = self.fills_every_plate(&stops[1]);
            amounts[0].iter().zip(&amounts[1]).any(|(&a, &b)| (first_registration || a <= 0.0) && (second_registration || b <= 0.0))
        });
        if fits { Alternate::Registration } else { Alternate::Sum }
    }

    /// Warn when a Registration stop of `g`, written in process colors, would print on spot plates.
    fn warn_registration(&mut self, g: &vectorcraft_color::Gradient) {
        if !self.registration_spots(g).is_empty() {
            self.warn(REGISTRATION_SPOTS);
        }
    }

    /// Warn when `n` is a piece of a gradient mesh written in process colors because its patch mixes
    /// a spot ink, or Registration in a document with spot plates, with another color. A plate has
    /// its ink's amounts already, and no plate is made of a composite print job.
    fn warn_mesh_ink_loss(&mut self, n: &Node) {
        let Some(sources) = n.extras().mesh_ink_sources.as_deref() else { return };
        if self.plate || (self.process_rgb_mixes && !self.in_rip) {
            return;
        }
        let spot_plates = self.mesh_spot_plates.get_or_init(|| {
            let has_spot_swatch = self.doc.swatches_iter().any(|s| s.spot);
            let has_own_plate = has_spot_swatch && self.doc.spot_ink_names().iter().any(|n| !PROCESS_PLATES.contains(&n.as_str()));
            MeshSpotPlates { has_spot_swatch, has_own_plate }
        });
        if !spot_plates.has_spot_swatch {
            return;
        }
        let new = |w: &str| !self.warnings.iter().any(|x| x == w);
        let registration = |name: &String| name == vectorcraft_color::swatch::REGISTRATION;
        let mut names = sources.iter().filter_map(|(_, name)| name.as_ref());
        let plates = spot_plates.has_own_plate && new(REGISTRATION_MESHES) && names.clone().any(registration);
        let spots = new(SPOT_MESHES) && names.any(|name| !registration(name) && self.doc.swatch(name).is_some_and(|w| w.spot));
        if plates {
            self.warn(REGISTRATION_MESHES);
        }
        if spots {
            self.warn(SPOT_MESHES);
        }
    }

    /// The stops of a gradient linked to spot swatches as tints of its inks: a Separation space
    /// when every stop is a tint of one spot ink or paper white, or (at Level 3) a DeviceN space for other
    /// mixes with spot plates. DeviceN lists process inks in CMYK order, then spot inks in the order
    /// the stops name them. A Registration stop prints in every ink, the document's other spot inks
    /// included ([`Self::registration_spots`]), with a warning when those are too many for the space.
    /// Paper white adds no ink, a gray stop is black ink, and a spot stop's
    /// process plates print with its ink. A spot ink named for a process plate is that process ink in a gradient
    /// with other inks, its tint layered over the stop's amount of it
    /// ([`vectorcraft_doc::inks::stop_inks`]); a mix of it with process inks alone is in CMYK at
    /// both levels. A stop whose color is otherwise written in RGB is separated into the
    /// process inks, with a warning, when needed to keep spot inks. When
    /// [`Self::process_rgb_mixes`] applies, the stored colors are used, with a warning for mixes
    /// that use spot inks. An off-center midpoint adds stops with the inks mixed between
    /// its two stops ([`vectorcraft_color::MidpointCurve::stops_between`]). Stop opacity is left out. The stops that color a stretch
    /// ([`vectorcraft_color::Gradient::reached_stops`]) name the spot inks above a tint of 0 or with
    /// process plates that print ([`spot_stop_prints`]); the other stops are written with no ink. A gradient
    /// with zero coverage and spot links with process plates yields zero CMYK stops. `None` keeps stored colors when no
    /// spot links apply or CMYK conversion would preserve no spot ink. It also keeps them, with a warning,
    /// when spot inks can't be kept or when the gradient mixes by the Perceptual method or around the hue wheel. At Level 2,
    /// also with a warning, spot inks that would share an RGB alternate at Level 3 give their tints
    /// to be written in RGB ([`GradientSpace::Overprint`]), so both levels have the same colors.
    fn ink_stops(&mut self, g: &vectorcraft_color::Gradient) -> Option<InkStops> {
        let reached = g.reached_stops();
        let (mut names, plate_named) = self.gradient_spots(g, &reached);
        let named = !names.is_empty();
        self.add_registration_spots(g, &mut names);
        // A stop with empty process plates names no ink, but is written with none.
        if names.is_empty() && !has_spot_link(self.doc, g, &reached) {
            return None;
        }
        let process_named_ink = has_process_named_ink(self.doc, g, &reached);
        if !g.method.is_classic() {
            // One whose only link is Registration has the warning of `warn_registration`.
            if named || process_named_ink {
                self.warn(if g.method.is_hue() { SPOT_GRADIENTS_HUE } else { SPOT_GRADIENTS_PERCEPTUAL });
            }
            return None;
        }
        // Without a solid color, a swatch named for a process plate is no ink.
        let no_ink = |(name, linked): (&&str, bool)| linked && self.doc.swatch(name).is_none_or(|w| w.paint.color().is_none());
        if names.len() > MAX_DEVICE_N || PROCESS_PLATES.iter().zip(plate_named).any(no_ink) {
            self.warn(SPOT_GRADIENTS_SHARED);
            return None;
        }
        let (inks, separated) = self.stop_coverage(g, &reached, &names)?;
        let mut process: Vec<usize> = (0..4).filter(|&i| inks.iter().any(|v| v[i] > 0.0)).collect();
        if names.is_empty() {
            if process.is_empty() {
                // Tints of 0% alone print no ink, whatever colors the stops store.
                return Some((GradientSpace::Process(Space::Cmyk), g.stops.iter().map(|s| (s.offset, vec![0.0; 4])).collect()));
            }
            if separated && !process_named_ink {
                return None;
            }
        }
        // The one spot ink of a gradient that prints nothing else.
        let one = match (names.as_slice(), process.as_slice()) {
            ([], &[i]) if plate_named[i] && in_one_swatch(g, &inks, PROCESS_PLATES[i]) => Some(PROCESS_PLATES[i]),
            ([name], []) => Some(name.as_str()),
            _ => None,
        };
        if one.is_none() && self.process_rgb_mixes && process_named_ink {
            self.warn(SPOT_GRADIENTS_RGB);
            return None;
        }
        let space = self.gradient_ink_space(g, one, &process, &names, &inks)?;
        if separated {
            self.warn(SPOT_GRADIENTS_CMYK);
        }
        if let GradientSpace::Process(_) = space {
            process = vec![0, 1, 2, 3];
        }
        let pick = |v: &[f32]| -> Vec<f32> { process.iter().map(|&i| v[i]).chain(v[4..].iter().copied()).collect() };
        let curve = g.painted_midpoints();
        let mut out = vec![];
        for (i, s) in g.stops.iter().enumerate() {
            out.push((s.offset, pick(&inks[i])));
            let (Some(n), Some(next)) = (g.stops.get(i + 1), inks.get(i + 1)) else { continue };
            for (t, v) in curve.stops_between(s, n) {
                let mixed: Vec<f32> = inks[i].iter().zip(next).map(|(a, b)| a + (b - a) * v).collect();
                out.push((t, pick(&mixed)));
            }
        }
        Some((space, out))
    }

    /// The spot inks with a plate of their own that the stops of `g` use, in the order the stops
    /// name them, up to one more than a DeviceN space can hold, and for each process ink whether a
    /// stop is in a spot ink of its name. `reached` tells which stops color a stretch.
    fn gradient_spots(&self, g: &vectorcraft_color::Gradient, reached: &[bool]) -> (Vec<String>, [bool; 4]) {
        let doc = self.doc;
        let mut seen: HashSet<&str> = HashSet::new();
        let mut names: Vec<String> = vec![];
        let mut plate_named = [false; 4];
        for (s, _) in g.stops.iter().zip(reached).filter(|(s, r)| **r && spot_stop_has_ink(s)) {
            let Some(n) = spot_link(doc, s) else { continue };
            if let Some(i) = process_plate(n) {
                plate_named[i] = true;
            } else if spot_stop_prints(s) && seen.insert(n) {
                names.push(n.to_string());
                if names.len() > MAX_DEVICE_N {
                    break;
                }
            }
        }
        (names, plate_named)
    }

    /// Add the document's other spot inks to `names`, the ones the stops of `g` name, when a stop in
    /// Registration prints on every plate ([`Self::registration_spots`]). With a warning, none is
    /// added when they are too many for one space.
    fn add_registration_spots(&mut self, g: &vectorcraft_color::Gradient, names: &mut Vec<String>) {
        let mut others = self.registration_spots(g);
        others.retain(|n| !names.contains(n) && spot_color(self.doc, n).is_some());
        if PROCESS_PLATES.len() + names.len() + others.len() <= MAX_DEVICE_N {
            names.extend(others);
        } else if !others.is_empty() {
            self.warn(REGISTRATION_SPOTS);
        }
    }

    /// The ink coverage of each stop of `g`: the four process inks, then a tint of each spot ink in
    /// `names`. `reached` tells which stops color a stretch; the others have no ink. The flag tells
    /// whether a color otherwise written in RGB was separated into the process inks. `None` for a
    /// gradient with such a color where the colors shown are kept ([`Self::process_rgb_mixes`]), with
    /// a warning if the gradient uses spot plates or has ink from a process-named spot stop.
    fn stop_coverage(&mut self, g: &vectorcraft_color::Gradient, reached: &[bool], names: &[String]) -> Option<(Vec<Vec<f32>>, bool)> {
        let doc = self.doc;
        let intent = self.cms.settings().intent;
        // Paper white exactly: any ink at all, however little, is kept.
        let paper = |c: &Color| match *c {
            Color::Gray { k } => k <= 0.0,
            Color::Cmyk { c, m, y, k } => [c, m, y, k].iter().all(|&v| v <= 0.0),
            Color::Rgb { r, g, b } => [r, g, b].iter().all(|&v| v >= 1.0),
            Color::Lab { l, a, b } => l >= 100.0 && a == 0.0 && b == 0.0,
        };
        let mut separated = false;
        let mut inks: Vec<Vec<f32>> = Vec::with_capacity(g.stops.len());
        for (s, &r) in g.stops.iter().zip(reached) {
            let mut v = vec![0.0; 4 + names.len()];
            match spot_link(doc, s) {
                _ if !r => {}
                _ if self.fills_every_plate(s) => v.fill(unit(s.tint)),
                Some(_) if !spot_stop_has_ink(s) => {}
                Some(n) if process_plate(n).is_some() => {
                    v[..4].copy_from_slice(&stop_inks(doc, &self.cms, &s.color, Some((n, s.tint)), s.plates, intent).cmyk);
                }
                Some(n) => {
                    if let Some(i) = names.iter().position(|m| *m == n) {
                        v[4 + i] = unit(s.tint);
                    }
                    // Process plates printed with the spot ink (a DeviceN mix from a file).
                    if let Some(p) = s.plates {
                        v[..4].copy_from_slice(&p.map(unit));
                    }
                }
                None if paper(&s.color) => {}
                None => match self.process(&s.color) {
                    Ink::Process(Space::Cmyk, c) => v[..4].copy_from_slice(&c),
                    Ink::Process(Space::Gray, [lightness, ..]) => v[3] = unit(1.0 - lightness),
                    _ if self.process_rgb_mixes => {
                        if !names.is_empty() || has_process_named_ink(doc, g, reached) {
                            self.warn(SPOT_GRADIENTS_RGB);
                        }
                        return None;
                    }
                    _ => {
                        separated = true;
                        v[..4].copy_from_slice(&self.cms.to_cmyk(&s.color, intent).map(unit));
                    }
                },
            }
            inks.push(v);
        }
        Some((inks, separated))
    }

    /// Choose the gradient's ink space and warn where the DeviceN alternate adds Registration to
    /// every ink and the output device does not separate the page.
    fn gradient_ink_space(
        &mut self,
        g: &vectorcraft_color::Gradient,
        one: Option<&str>,
        process: &[usize],
        names: &[String],
        inks: &[Vec<f32>],
    ) -> Option<GradientSpace> {
        let registration = one.is_none() && !names.is_empty() && self.o.level == Level::Three && self.prints_registration(g);
        let alternate = if registration { self.gradient_alternate(g, inks) } else { Alternate::Sum };
        let space = self.mix_space(one, process, names, alternate)?;
        if registration && alternate == Alternate::Sum && !self.in_rip {
            self.warn(REGISTRATION_GRADIENT_ALTERNATE);
        }
        Some(space)
    }

    /// The space of a gradient's inks: the Separation space of `one` when the gradient is in that
    /// spot ink alone, or CMYK for process inks alone at both levels. Other mixes use a DeviceN
    /// space of process inks `process` (indices into CMYK) and spot inks `names` at Level 3.
    /// At Level 2, mixes of spot inks alone use their RGB colors ([`GradientSpace::Overprint`]).
    /// `alternate` is how a CMYK alternate shows the inks. `None`, with a warning, when no space holds
    /// the inks.
    fn mix_space(&mut self, one: Option<&str>, process: &[usize], names: &[String], alternate: Alternate) -> Option<GradientSpace> {
        let space = if let Some(name) = one {
            self.spot_space(name).map(|i| GradientSpace::Inks(format!("VCsp{i}"), 1))
        } else if names.is_empty() {
            Some(GradientSpace::Process(Space::Cmyk))
        } else if self.o.level == Level::Three {
            self.device_n_space(process, names, alternate)
        } else {
            self.warn(SPOT_GRADIENTS_L2);
            if !process.is_empty() {
                return None;
            }
            return self.ink_light(names).map(GradientSpace::Overprint);
        };
        if space.is_none() {
            self.warn(SPOT_GRADIENTS_SHARED);
        }
        space
    }

    /// A DeviceN color space of process inks `process` (indices into CMYK) and spot inks `names`,
    /// defined in the setup the first time, each spot ink under the colorant name its Separation
    /// space has. The space has one alternate for all of its inks: RGB when each one is a spot ink
    /// whose Separation space has an RGB alternate, else CMYK, with each spot ink's CMYK
    /// equivalent. `None` when a spot ink has no Separation space, two colorants share a name, a
    /// spot ink's colorant has the name of a process ink, `All` or `None`, or there are more than
    /// [`MAX_DEVICE_N`] colorants. `alternate` is how the CMYK alternate shows the inks together.
    fn device_n_space(&mut self, process: &[usize], names: &[String], alternate: Alternate) -> Option<GradientSpace> {
        if process.len() + names.len() > MAX_DEVICE_N {
            return None;
        }
        let mut colorants: Vec<String> = process.iter().map(|&i| PROCESS_PLATES[i].to_string()).collect();
        let mut weights: Vec<[f32; 4]> = process.iter().map(|&i| [0, 1, 2, 3].map(|j| if i == j { 1.0 } else { 0.0 })).collect();
        let spots: Vec<String> = names.iter().map(|n| self.colorants.name(n, self.in_rip)).collect();
        for (i, name) in spots.iter().enumerate() {
            if PROCESS_PLATES.contains(&name.as_str()) || name == "All" || name == "None" || spots[..i].contains(name) {
                return None;
            }
        }
        let mut spot_inks = vec![];
        for name in names {
            let i = self.spot_space(name)?;
            spot_inks.push(i);
            let spot = self.spots.get(i)?;
            colorants.push(spot.colorant.clone());
            weights.push(spot.cmyk);
        }
        let mut def = String::from("[/DeviceN [");
        for (i, c) in colorants.iter().enumerate() {
            if i < process.len() {
                let _ = write!(def, "/{c} ");
            } else {
                let _ = write!(def, "{} cvn ", ps::string(c));
            }
        }
        let n = weights.len();
        if let Some(light) = self.ink_light(names).filter(|_| process.is_empty()) {
            let _ = write!(def, "] /DeviceRGB {}]", light.tint_transform());
        } else {
            let _ = write!(def, "] /DeviceCMYK {}]", alternate.tint_transform(&weights, process.len()));
        }
        let i = match self.device_n.iter().position(|d| *d == def) {
            Some(i) => i,
            None => {
                let i = self.device_n.len();
                let _ = writeln!(self.setup, "/VCdn{i} {def} def");
                self.device_n.push(def);
                i
            }
        };
        let space = format!("VCdn{i}");
        // A name can be defined again: `contour_fallback` drops the definitions of art left out.
        self.device_n_inks.insert(space.clone(), (process.to_vec(), spot_inks));
        Some(GradientSpace::Inks(space, n))
    }

    /// The color space of component `i` of `space` alone, when `space` holds several inks.
    fn ink_space(&mut self, space: &GradientSpace, i: usize) -> Option<GradientSpace> {
        let name = match space {
            GradientSpace::Process(Space::Cmyk) => self.process_separation(i),
            // Spot inks written in RGB: a page that the output device separates is in CMYK.
            GradientSpace::Process(_) | GradientSpace::Overprint(_) => return None,
            GradientSpace::Inks(name, _) => {
                let (process, spots) = self.device_n_inks.get(name)?;
                match process.get(i).copied() {
                    Some(ink) => self.process_separation(ink),
                    None => format!("VCsp{}", spots.get(i - process.len())?),
                }
            }
        };
        Some(GradientSpace::Inks(name, 1))
    }

    /// The process color space a gradient's stops are written in, and its stops in it (midpoints
    /// as stops of their own, in inks between two colors in inks). Two spot inks side by side
    /// are printed over each other, as the canvas shows them
    /// ([`vectorcraft_doc::inks::shown_gradient`]), in at most
    /// [`vectorcraft_color::gradient::MAX_SPREAD_STOPS`] stops.
    fn process_stops(&mut self, g: &vectorcraft_color::Gradient) -> (Space, RawStops) {
        // These are the stops of one run, whatever the spread. `fitted` would repeat them.
        let shown = vectorcraft_doc::inks::shown_gradient(self.doc, g)
            .map(|shown| vectorcraft_color::Gradient { spread: vectorcraft_color::GradientSpread::Pad, ..shown });
        let fitted = shown.as_ref().map(|shown| shown.fitted(vectorcraft_color::gradient::MAX_SPREAD_STOPS));
        let g = fitted.as_deref().unwrap_or(g);
        let black = g.with_ink_midpoints();
        let stops = black.as_ref().unwrap_or(g).expanded_stops();
        let space = if self.cmyk || stops.iter().any(|(_, c, _)| matches!(c, Color::Cmyk { .. })) {
            Space::Cmyk
        } else if stops.iter().all(|(_, c, _)| matches!(c, Color::Gray { .. })) {
            Space::Gray
        } else {
            Space::Rgb
        };
        let comps = |c: &Color| -> [f32; 4] {
            match (space, *c) {
                (Space::Cmyk, _) => self.cms.to_cmyk(c, self.cms.settings().intent).map(unit),
                (Space::Gray, Color::Gray { k }) => [unit(1.0 - k), 0.0, 0.0, 0.0],
                (_, Color::Rgb { r, g, b }) => [r, g, b, 0.0].map(unit),
                _ => {
                    let [r, g, b] = c.to_rgb();
                    [r, g, b, 0.0].map(unit)
                }
            }
        };
        let out = stops.iter().map(|(o, c, _)| (*o, comps(c)[..space.n()].to_vec())).collect();
        (space, out)
    }

    /// Paint all of `area` (inside the current clip) with linear, radial, conic or diamond gradient
    /// `g`, placed on `bounds`: a smooth shading at Level 3, else stepped fills (a conic: wedges at
    /// both levels; a diamond: four linear gradients, [`Self::diamond_quadrants`]). Overprinting
    /// on a plate, it is clipped to the levels where it puts ink down ([`Self::inked_spans`]).
    fn gradient(&mut self, g: &GradientPaint, bounds: Rect, area: Rect) {
        if let Some((space, stops)) = self.slice_stops.take() {
            return self.gradient_in_inks(g, &g.resolve(bounds), area, &space, &stops);
        }
        // Smooth PostScript shadings need a nonzero interval for the color that they pad.
        let padded = if self.smooth_gradients() { g.with_hard_padding(bounds, 1e-5) } else { None };
        let g = padded.as_ref().unwrap_or(g);
        let geom = g.resolve(bounds);
        // One mixed around the hue wheel that reflects is repeated from its curve's stops, which
        // keep no swatch links: the warning [`Self::ink_stops`] gives the others.
        if g.gradient.method.is_hue() && g.gradient.is_spread() && g.gradient.spread == vectorcraft_color::GradientSpread::Reflect {
            let doc = self.doc;
            if g.gradient.stops.iter().zip(g.gradient.reached_stops()).any(|(s, r)| r && spot_stop_prints(s) && spot_link(doc, s).is_some()) {
                self.warn(SPOT_GRADIENTS_HUE);
            }
            self.warn_registration(&g.gradient);
        }
        // A linear, radial or diamond gradient that repeats or reflects: PostScript's shadings
        // pad past their ends, so its stops are repeated as many times as the area needs.
        if let Some(padded) = self.repeated(&g.gradient, &geom, area) {
            if padded.capped {
                self.warn(SPREAD_CAPPED);
            }
            if padded.gradient.straightens(&g.gradient) {
                self.warn(SPREAD_STRAIGHTENED);
            }
            if padded.simplified {
                self.warn(SPREAD_SIMPLIFIED);
            }
            let geom = padded.geom;
            let paint = GradientPaint { gradient: padded.gradient, geom: Some(geom), angle: geom.angle_deg(), ..g.clone() };
            return self.gradient(&paint, bounds, area);
        }
        // One whose levels over the area are not finite (a vector of no length): its stops
        // repeated along the vector, padding past it.
        if g.gradient.is_spread() && g.gradient.kind != GradientKind::Conic {
            self.warn(SPREAD_CAPPED);
            let (unrolled, simplified) = g.gradient.unrolled_simplified(run_colors(&g.gradient));
            let paint = GradientPaint { gradient: unrolled.into_owned(), ..g.clone() };
            if paint.gradient.straightens(&g.gradient) {
                self.warn(SPREAD_STRAIGHTENED);
            }
            if simplified {
                self.warn(SPREAD_SIMPLIFIED);
            }
            return self.gradient(&paint, bounds, area);
        }
        let (space, stops) = self.gradient_stops(&g.gradient);
        self.gradient_in_inks(g, &geom, area, &space, &stops);
    }

    /// [`Self::gradient_in`], one ink at a time where it overprints on a page that the output device
    /// separates.
    fn gradient_in_inks(
        &mut self,
        g: &GradientPaint,
        geom: &vectorcraft_color::GradientGeom,
        area: Rect,
        space: &GradientSpace,
        stops: &[(f64, Vec<f32>)],
    ) {
        if !(self.in_rip && self.overprinting) {
            return self.gradient_in(g, geom, area, space, stops);
        }
        // Overprinting on a page that the output device separates, it leaves the ink below where
        // it puts none down, as on a plate.
        let keep = std::mem::replace(&mut self.keep_below, true);
        if space.n() == 1 {
            self.gradient_in(g, geom, area, space, stops);
        }
        // In each ink it puts down alone: DeviceCMYK replaces all four process inks, and a DeviceN
        // space all of its own.
        for i in (0..space.n()).filter(|&i| space.n() > 1 && stops.iter().any(|(_, c)| c.get(i).is_some_and(|v| *v > 0.0))) {
            let Some(ink) = self.ink_space(space, i) else { continue };
            let amounts: Stops = stops.iter().map(|(o, c)| (*o, vec![c.get(i).copied().unwrap_or(0.0)])).collect();
            self.gradient_in(g, geom, area, &ink, &amounts);
        }
        self.keep_below = keep;
    }

    /// Gradient `g`, placed at `geom`, with its stops repeated over `area`, or over what the region
    /// shows of an area that needs too many of them
    /// ([`vectorcraft_color::Gradient::padded_on_page`]). The stops on the curves of its midpoints keep
    /// the amounts of ink of its CMYK and gray stops
    /// ([`run_colors`]). Where its spot inks can't be kept, the stops
    /// the canvas shows between two of them ([`vectorcraft_doc::inks::shown_gradient`]) are added
    /// before that, so they are worked out once and count toward the limit on repeated stops. The
    /// result then has colors without swatch links. If the added stops change the place or number of
    /// the runs, [`Self::process_stops`] adds them after the repetition.
    fn repeated(
        &mut self,
        g: &vectorcraft_color::Gradient,
        geom: &vectorcraft_color::GradientGeom,
        area: Rect,
    ) -> Option<vectorcraft_color::gradient::Padded> {
        let page = self.region;
        let (own, _) = g.runs_on_page(geom, area, page, run_colors(g))?;
        if g.mixes_inks()
            && self.ink_stops(&own.gradient).is_none()
            && let Some(mut shown) =
                vectorcraft_doc::inks::shown_gradient(self.doc, g).and_then(|mix| g.runs_as(&mix, geom, area, page, run_colors(&mix)))
        {
            self.warn_registration(g);
            for stop in &mut shown.gradient.stops {
                stop.swatch = None;
                stop.tint = 1.0;
                stop.plates = None;
            }
            return Some(shown);
        }
        Some(own)
    }

    /// Whether linear, radial and diamond gradients are written as smooth shadings, else as stepped fills.
    fn smooth_gradients(&self) -> bool {
        self.o.level == Level::Three && !self.o.compatible_gradients
    }

    /// [`Self::gradient`] placed as `geom`, with its stops `stops` in `space`.
    fn gradient_in(
        &mut self,
        g: &GradientPaint,
        geom: &vectorcraft_color::GradientGeom,
        area: Rect,
        space: &GradientSpace,
        stops: &[(f64, Vec<f32>)],
    ) {
        if !stops.windows(2).any(|w| w[1].0 > w[0].0) {
            if let Some((_, c)) = stops.first().filter(|(_, c)| !(self.keep_below && space.paper(c))) {
                self.set_comps(space, c);
                self.rect_fill(area);
            }
            return;
        }
        let smooth = self.smooth_gradients();
        let spans = if g.gradient.kind == GradientKind::Conic { None } else { self.inked_spans(space, stops, smooth) };
        match g.gradient.kind {
            GradientKind::Conic => self.conic_steps(geom, area, space, stops, &g.gradient),
            GradientKind::Diamond => {
                // Its levels are diamonds about the center, the square's edge at 1.
                let Some(frame) = geom.diamond_frame() else {
                    // Without a frame it is its color at 1 everywhere; overprinting on a plate,
                    // paper white there leaves the ink below.
                    if !(self.keep_below && frameless_color(stops).is_some_and(|c| space.paper(c))) {
                        self.diamond_quadrants(geom, area, space, stops, smooth);
                    }
                    return;
                };
                if let Some(spans) = &spans {
                    let level = |t: f64| (t > 0.0).then(|| frame * BezPath::from_vec(diamond(t)));
                    self.line("q");
                    let clipped = self.clip_rings(spans, area.inflate(1.0, 1.0), level);
                    if clipped {
                        self.diamond_quadrants(geom, area, space, stops, smooth);
                    }
                    self.line("Q");
                    return;
                }
                self.diamond_quadrants(geom, area, space, stops, smooth);
            }
            GradientKind::Radial => {
                let r = geom.length().max(1e-6);
                let squash = geom.radial_squash();
                let inv = squash.inverse();
                let (f, c) = (inv * geom.focal_point(), geom.start);
                let local = inv.transform_rect_bbox(area);
                self.line("q");
                self.push_matrix(squash);
                // Its levels are circles from the focal point, at 1 the circle of radius `r`.
                let stretch = max_stretch(self.placed);
                let level = |t: f64| (t > 0.0).then(|| circle(f + (c - f) * t, r * t, stretch));
                if spans.as_ref().is_none_or(|spans| self.clip_rings(spans, local.inflate(1.0, 1.0), level)) {
                    if smooth {
                        self.shading(3, space, &[f.x, f.y, 0.0, c.x, c.y, r], stops);
                    } else {
                        self.radial_steps(f, c, r, local, space, stops);
                    }
                }
                self.line("Q");
            }
            _ => {
                let (s, mut e) = (geom.start, geom.end);
                // The canvas gives a shorter one this length too, in the tile's own space.
                if s.distance(e) < 1e-9 {
                    e = s + Vec2::new(1.0, 0.0);
                }
                if let Some(spans) = &spans {
                    self.line("q");
                    if self.clip_strips(spans, s, e, area) {
                        self.linear(s, e, area, space, stops, smooth);
                    }
                    self.line("Q");
                } else {
                    self.linear(s, e, area, space, stops, smooth);
                }
            }
        }
    }

    /// A linear gradient from `s` to `e` over `area`: a smooth shading, else stepped fills.
    fn linear(&mut self, s: Point, e: Point, area: Rect, space: &GradientSpace, stops: &[(f64, Vec<f32>)], smooth: bool) {
        if smooth {
            self.shading(2, space, &[s.x, s.y, e.x, e.y], stops);
        } else {
            self.linear_steps(s, e, area, space, stops);
        }
    }

    /// Where an overprinting gradient with `stops` in `space` puts ink on a plate
    /// ([`Self::keep_below`]): the spans of its levels outside every stretch between two stops of
    /// paper white and outside the padding past an end painted paper white, in order, an end
    /// padding with ink unbounded. The padding takes the end stop's color when stepped and the
    /// end stretch's color when `smooth` ([`Self::shading`]); the two differ when two stops share
    /// the end's offset. `None` when the gradient puts ink everywhere or does not overprint on a
    /// plate; empty when it puts none down.
    fn inked_spans(&self, space: &GradientSpace, stops: &[(f64, Vec<f32>)], smooth: bool) -> Option<Vec<(f64, f64)>> {
        if !self.keep_below {
            return None;
        }
        let stretches: Vec<_> = stops.windows(2).filter(|w| w[1].0 > w[0].0).collect();
        let (first, last) = (stretches.first()?, stretches.last()?);
        let (start, end) = if smooth { (&first[0].1, &last[1].1) } else { (&stops.first()?.1, &stops.last()?.1) };
        let (before, after) = (space.paper(start), space.paper(end));
        let mut blank: Vec<(f64, f64)> = vec![];
        let mut add = |a: f64, b: f64| match blank.last_mut() {
            Some(l) if l.1 >= a => l.1 = l.1.max(b),
            _ => blank.push((a, b)),
        };
        if before {
            add(f64::NEG_INFINITY, first[0].0);
        }
        for w in &stretches {
            if space.paper(&w[0].1) && space.paper(&w[1].1) {
                add(w[0].0, w[1].0);
            }
        }
        if after {
            add(last[1].0, f64::INFINITY);
        }
        if blank.is_empty() {
            return None;
        }
        let mut inked = vec![];
        let mut from = f64::NEG_INFINITY;
        for (a, b) in blank {
            if a > from {
                inked.push((from, a));
            }
            from = b;
        }
        if from < f64::INFINITY {
            inked.push((from, f64::INFINITY));
        }
        Some(inked)
    }

    /// Clip to the parts of `area` where a linear gradient from `s` to `e` has a level in `spans`:
    /// a strip across the gradient for each. False, with nothing written, when no span reaches
    /// into `area`.
    fn clip_strips(&mut self, spans: &[(f64, f64)], s: Point, e: Point, area: Rect) -> bool {
        let d = e - s;
        let len = d.hypot();
        // Gradient space: x along the gradient (0 to 1), y across it in points.
        let frame = Affine::new([d.x, d.y, -d.y / len, d.x / len, s.x, s.y]);
        let local = frame.inverse().transform_rect_bbox(area.inflate(1.0, 1.0));
        let mut bp = BezPath::new();
        for &(a, b) in spans {
            let (a, b) = (a.max(local.x0), b.min(local.x1));
            if a < b {
                bp.extend((frame * Rect::new(a, local.y0, b, local.y1).to_path(0.1)).iter());
            }
        }
        self.clip_path(&bp, FillRule::NonZero)
    }

    /// Clip to the levels in `spans` of a gradient whose level `t` is bounded by `level(t)` (a
    /// closed path holding every lower level; `None` for a level without area): for each span
    /// the ring between its levels, an unbounded end at `outer`, even-odd. False, with nothing
    /// written, when no span has area.
    fn clip_rings(&mut self, spans: &[(f64, f64)], outer: Rect, level: impl Fn(f64) -> Option<BezPath>) -> bool {
        let mut bp = BezPath::new();
        for &(a, b) in spans {
            let edge = if b.is_finite() { level(b) } else { Some(outer.to_path(0.1)) };
            let Some(edge) = edge else { continue };
            bp.extend(edge.iter());
            if let Some(inner) = level(a).filter(|_| a.is_finite()) {
                bp.extend(inner.iter());
            }
        }
        self.clip_path(&bp, FillRule::EvenOdd)
    }

    /// Clip to `bp` by `rule`. False, with nothing written, when `bp` is empty.
    fn clip_path(&mut self, bp: &BezPath, rule: FillRule) -> bool {
        if bp.elements().is_empty() {
            return false;
        }
        self.push_path(bp);
        self.body.push_str(clip_op(rule));
        true
    }

    /// A conic gradient as [`CONIC_WEDGE_COUNT`] solid wedges about its center covering `area`
    /// (PostScript has no conic shading), each running on to the seam under the next, so no
    /// hairline shows between neighbors ([`vectorcraft_color::GradientGeom::conic_wedges`]).
    /// Stops of `g` that repeat or reflect get that many wedges for each time they run around.
    fn conic_steps(
        &mut self,
        geom: &vectorcraft_color::GradientGeom,
        area: Rect,
        space: &GradientSpace,
        stops: &[(f64, Vec<f32>)],
        g: &vectorcraft_color::Gradient,
    ) {
        self.warn(CONIC_WEDGES);
        let spread = g.spreader();
        let at = |t: f64| match stops.windows(2).find(|w| t <= w[1].0) {
            Some(w) if w[1].0 > w[0].0 => mix(&w[0].1, &w[1].1, ((t - w[0].0) / (w[1].0 - w[0].0)).clamp(0.0, 1.0) as f32),
            Some(w) => w[1].1.clone(),
            None => stops.last().map_or_else(Vec::new, |s| s.1.clone()),
        };
        let count = g.conic_wedge_count(CONIC_WEDGE_COUNT);
        // Overprinting on a plate: clipped to the wedges that put ink down, each up to the next.
        let clipped = self.keep_below && {
            let wedges = geom.conic_wedges(area, count, false);
            let inked: Vec<_> = wedges.iter().filter(|(_, t)| !space.paper(&at(spread(*t)))).collect();
            if inked.is_empty() {
                return;
            }
            inked.len() < wedges.len() && {
                let mut bp = BezPath::new();
                for (pts, _) in inked {
                    bp.extend(BezPath::from_vec(polygon(pts)).iter());
                }
                self.line("q");
                self.clip_path(&bp, FillRule::NonZero)
            }
        };
        for (pts, t) in geom.conic_wedges(area, count, true) {
            self.set_comps(space, &at(spread(t)));
            for (i, p) in pts.iter().enumerate() {
                self.push_nums(&[p.x, p.y]);
                self.line(if i == 0 { "newpath moveto" } else { "lineto" });
            }
            self.line("closepath fill");
        }
        if clipped {
            self.line("Q");
        }
    }

    /// A diamond gradient over `area` as four linear gradients, each clipped to a quadrant of its
    /// frame and equal to the diamond there (PostScript has no diamond shading;
    /// [`vectorcraft_color::GradientGeom::diamond_quadrants`]): smooth axial shadings, else
    /// stepped fills. Each quadrant but the last runs on under the next (stops are opaque here),
    /// so no hairline shows between them. A diamond without an extent is its color at 1
    /// ([`frameless_color`]).
    fn diamond_quadrants(
        &mut self,
        geom: &vectorcraft_color::GradientGeom,
        area: Rect,
        space: &GradientSpace,
        stops: &[(f64, Vec<f32>)],
        smooth: bool,
    ) {
        let Some(quadrants) = geom.diamond_quadrants(area) else {
            if let Some(c) = frameless_color(stops) {
                self.set_comps(space, c);
                self.rect_fill(area);
            }
            return;
        };
        self.warn(DIAMOND_QUADRANTS);
        for (pts, q) in quadrants {
            self.line("q");
            for (i, p) in pts.iter().enumerate() {
                self.push_nums(&[p.x, p.y]);
                self.line(if i == 0 { "newpath moveto" } else { "lineto" });
            }
            self.line("closepath clip newpath");
            if smooth {
                self.shading(2, space, &[q.start.x, q.start.y, q.end.x, q.end.y], stops);
            } else {
                self.linear_steps(q.start, q.end, area, space, stops);
            }
            self.line("Q");
        }
    }

    /// A Level 3 smooth shading of `kind` (2 axial, 3 radial) at `coords`, extended both ways.
    fn shading(&mut self, kind: u8, space: &GradientSpace, coords: &[f64], stops: &[(f64, Vec<f32>)]) {
        let kind = if kind == 3 { ps::ShadingKind::Radial } else { ps::ShadingKind::Axial };
        let name = match space {
            GradientSpace::Process(s) => s.name(),
            GradientSpace::Inks(name, _) => name,
            // Level 2 only, which has no smooth shadings.
            GradientSpace::Overprint(_) => return,
        };
        let places = self.places();
        if places == ps::PLACES {
            return ps::push_shading(&mut self.body, kind, name, coords, space.n(), stops);
        }
        // Its coordinates have four decimals: they are written enlarged, in a space as much smaller.
        let k = 10_f64.powi((places - ps::PLACES) as i32);
        let coords: Vec<f64> = coords.iter().map(|v| v * k).collect();
        self.line("q");
        self.push_matrix(Affine::scale(k.recip()));
        ps::push_shading(&mut self.body, kind, name, &coords, space.n(), stops);
        self.line("Q");
    }

    /// The bands of each stretch between stops: how many, for colours `a` to `b` over `length`
    /// points (one per colour level, none thinner than [`MIN_BAND`]).
    fn bands(a: &[f32], b: &[f32], length: f64, segments: usize) -> usize {
        let delta = a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max);
        let by_color = (f64::from(delta) * 255.0).ceil().max(1.0) as usize;
        let by_size = (length / MIN_BAND).ceil().max(1.0) as usize;
        by_color.min(by_size).min(MAX_STEPS / segments.max(1)).max(1)
    }

    fn set_comps(&mut self, space: &GradientSpace, c: &[f32]) {
        match space {
            GradientSpace::Process(s) => {
                let mut v = [0.0; 4];
                for (x, y) in v.iter_mut().zip(c) {
                    *x = *y;
                }
                self.set_ink(Ink::Process(*s, v));
            }
            GradientSpace::Inks(name, _) => {
                let _ = write!(self.body, "{name} setcolorspace ");
                push_nums(&mut self.body, &c.iter().map(|v| f64::from(*v)).collect::<Vec<_>>());
                self.line("setcolor");
            }
            GradientSpace::Overprint(light) => {
                let [r, g, b] = light.overprinted(c);
                self.set_ink(Ink::Process(Space::Rgb, [r, g, b, 0.0].map(unit)));
            }
        }
    }

    /// A linear gradient from `s` to `e` as bands across it, covering `area`: each band painted
    /// from where it starts to the far end, so the next one leaves no seam.
    fn linear_steps(&mut self, s: Point, e: Point, area: Rect, space: &GradientSpace, stops: &[(f64, Vec<f32>)]) {
        let d = e - s;
        let len = d.hypot();
        // Gradient space: x along the gradient (0 to 1), y across it in points.
        let frame = Affine::new([d.x, d.y, -d.y / len, d.x / len, s.x, s.y]);
        let local = frame.inverse().transform_rect_bbox(area.inflate(1.0, 1.0));
        let (t0, t1) = (local.x0.min(0.0), local.x1.max(1.0));
        self.line("q");
        self.push_matrix(frame);
        let band = |sc: &mut Self, from: f64| {
            sc.push_nums(&[from, local.y0, t1 - from, local.height()]);
            sc.line("rectfill");
        };
        if let Some((_, c)) = stops.first() {
            self.set_comps(space, c);
            band(self, t0);
        }
        let segments: Vec<_> = stops.windows(2).filter(|w| w[1].0 > w[0].0).collect();
        for w in &segments {
            let ((oa, ca), (ob, cb)) = (&w[0], &w[1]);
            let n = Self::bands(ca, cb, (ob - oa) * len * max_stretch(self.placed), segments.len());
            for k in 0..n {
                let at = oa + (ob - oa) * k as f64 / n as f64;
                self.set_comps(space, &mix(ca, cb, (k as f32 + 0.5) / n as f32));
                band(self, at);
            }
        }
        if let Some((_, c)) = stops.last() {
            self.set_comps(space, c);
            band(self, 1.0);
        }
        self.line("Q");
    }

    /// A radial gradient from focal point `f` to the circle of radius `r` around `c` as discs,
    /// largest first, over the last colour across `area` (all in the gradient's own space).
    fn radial_steps(&mut self, f: Point, c: Point, r: f64, area: Rect, space: &GradientSpace, stops: &[(f64, Vec<f32>)]) {
        if let Some((_, last)) = stops.last() {
            self.set_comps(space, last);
            self.rect_fill(area);
        }
        let segments: Vec<_> = stops.windows(2).filter(|w| w[1].0 > w[0].0).collect();
        for w in segments.iter().rev() {
            let ((oa, ca), (ob, cb)) = (&w[0], &w[1]);
            let n = Self::bands(ca, cb, (ob - oa) * r * max_stretch(self.placed), segments.len());
            for k in (0..n).rev() {
                let t = oa + (ob - oa) * (k + 1) as f64 / n as f64;
                self.set_comps(space, &mix(ca, cb, (k as f32 + 0.5) / n as f32));
                let at = f + (c - f) * t;
                self.push_nums(&[at.x, at.y, r * t]);
                self.line("0 360 newpath arc fill");
            }
        }
    }

    // ---------- images ----------

    /// Draw contour gradient `g` on `path` as an image of at most [`ContourImage::max_side`] cells a
    /// side. When it is not drawn, the caller takes back what was written. The error then holds the most
    /// cells a side that a coarser image may have, or `None` when no image can be drawn. The first
    /// attempt draws an image without the limit on its cells when that limit loses a part of the paint,
    /// and leaves its finest image in [`ContourImage::finest`]: a later attempt that loses a part of it
    /// is not drawn.
    fn contour_image(
        &mut self,
        g: &GradientPaint,
        path: &BezPath,
        rule: FillRule,
        overprint: bool,
        image: &mut ContourImage,
    ) -> Result<(), Option<f64>> {
        let ContourImage { region, max_side, finest, bounds } = image;
        let (region, max_side) = (*region, *max_side);
        if g.has_only_transparent_stops() {
            return Ok(());
        }
        let scale = self.doc.raster_effects_ppi / 72.0 * max_stretch(self.placed);
        let shown = vectorcraft_doc::inks::shown_gradient_paint(self.doc, g);
        // The value of a channel without ink: a page that the output device separates samples inks, and
        // other pages sample colors, or a plate's complemented coverage.
        let paper = if self.in_rip { 0.0 } else { 1.0 };
        let sampled = |side: f64, channels: &dyn Fn(&Color) -> [f32; 3]| {
            let (even_odd, shows) = (rule == FillRule::EvenOdd, (side, region));
            ContourRaster::of_inks(&shown, path, even_odd, scale, shows, paper, channels).map_err(|_| None::<f64>)
        };
        // On a page that the output device separates, the samples are inks: cyan, magenta and
        // yellow here, black in a raster of its own.
        let (cms, intent) = (self.cms.clone(), self.cms.settings().intent);
        let inks = |c: &Color| cms.to_cmyk(c, intent).map(unit);
        let cmy = |c: &Color| {
            let [c, m, y, _] = inks(c);
            [c, m, y]
        };
        let (in_rip, inked_only) = (self.in_rip, self.plate && overprint);
        // The cells without ink are clear before images are compared, so ink that falls between
        // larger cells counts as lost.
        let picture = |side: f64| {
            let mut raster = sampled(side, if in_rip { &cmy } else { &Color::to_rgb })?;
            if let Some(raster) = raster.as_mut().filter(|_| inked_only) {
                for [r, g, b, a] in raster.rgba.as_chunks_mut::<4>().0 {
                    let alpha = u16::from(*a);
                    let clear = |v| (255 - u16::from(v)) * alpha < 128;
                    if clear(*r) && clear(*g) && clear(*b) {
                        *a = 0;
                    }
                }
            }
            Ok::<_, Option<f64>>(raster)
        };
        let is_clear = |raster: &ContourRaster| raster.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
        let mut side = max_side;
        let Some(mut raster) = picture(side)? else {
            return Ok(());
        };
        if region.is_none() && *bounds == Some(raster.bounds) {
            // The page showed all of the contour, so this is the image that did not fit.
            return Err(None);
        }
        *bounds = Some(raster.bounds);
        if let Some(finest) = finest.as_ref() {
            if !raster.keeps_parts_of(finest, 1) {
                return Err(None);
            }
        } else if raster.is_reduced && side < ContourRaster::MAX_SIDE {
            // The page's limit can make the cells of the first image larger. When they step over a
            // part of the paint, or over all of it, the image without that limit is drawn.
            let cells = |raster: &ContourRaster| u32::from(raster.width) * u32::from(raster.height);
            match picture(ContourRaster::MAX_SIDE) {
                Ok(Some(full)) if cells(&full) > cells(&raster) => {
                    if is_clear(&raster) || !raster.keeps_parts_of(&full, 1) {
                        (raster, side) = (full, ContourRaster::MAX_SIDE);
                    } else {
                        *finest = Some(full);
                    }
                }
                // Nothing tells whether the clear image missed the paint.
                Err(error) if is_clear(&raster) => return Err(error),
                _ => {}
            }
        }
        if raster.is_reduced {
            self.warn(ContourRaster::REDUCED_WARNING);
        }
        let coarser = raster.coarser_side();
        // A fully clear image is a successful render with no placement.
        if is_clear(&raster) {
            return Ok(());
        }
        let b = raster.bounds;
        let place = Affine::translate(b.origin().to_vec2()) * Affine::scale_non_uniform(b.width(), b.height());
        if !self.draws_through(place) {
            return Err(None);
        }
        let (width, height) = (raster.width.into(), raster.height.into());
        let samples: Option<Vec<u8>> = if self.in_rip {
            let black = sampled(side, &|c| [inks(c)[3]; 3])?.ok_or(None::<f64>)?;
            let cells = raster.rgba.as_chunks::<4>().0.iter().zip(black.rgba.as_chunks::<4>().0);
            Some(cells.flat_map(|([c, m, y, a], [k, ..])| [*c, *m, *y, *k, *a]).collect())
        } else {
            None
        };
        let overprints = self.overprinting || (overprint && self.o.overprint == Overprint::Preserve);
        let placed = if let Some(samples) = samples.as_deref().filter(|_| overprints) {
            let on = self.overprint_on(overprint);
            let placed = self.place_inks_apart(samples, (width, height), place);
            self.overprint_off(on);
            placed
        } else {
            let image = match &samples {
                Some(samples) => self.encode_inks(samples, width, height),
                None => self.encode_image(&raster.rgba, width, height),
            };
            let image = image.ok_or(None::<f64>)?;
            // Level 2 has no transparent image color. Clip out completely clear cells so a contour's
            // rectangular image never puts down paper in the corners or through a hole.
            let mask = if self.o.level == Level::Two {
                let mask = raster.coverage_path(1, self.clip_room(&image));
                if mask.is_none() {
                    finest.get_or_insert(raster);
                    return Err(coarser);
                }
                mask
            } else {
                None
            };
            let on = self.overprint_on(overprint);
            if let Some(mask) = &mask {
                self.line("q");
                self.clip_path(mask, FillRule::NonZero);
            }
            let placed = self.place_field(image, place);
            if mask.is_some() {
                self.line("Q");
            }
            self.overprint_off(on);
            placed
        };
        if !placed || self.size() > self.max_body {
            finest.get_or_insert(raster);
            return Err(coarser);
        }
        self.warn("contour gradients are exported as raster images");
        if g.gradient.stops.iter().any(|s| s.swatch.as_deref().and_then(|name| self.doc.swatch(name)).is_some_and(|w| w.spot)) {
            self.warn("contour gradients are exported without their spot inks");
        }
        self.warn_registration(&g.gradient);
        Ok(())
    }

    /// Paint all of `area` with an image of freeform gradient `g` placed on `bounds`, sampled at
    /// the document's raster effects resolution (at most [`MAX_FIELD_PX`] a side). Its colors at the
    /// edge of `bounds` run on past it, as on the canvas. Where that limit would make the image
    /// coarser, it covers only what the region shows of `area`
    /// ([`vectorcraft_color::gradient::image_area`]).
    fn field_image(&mut self, g: &GradientPaint, bounds: Rect, area: Rect) {
        use vectorcraft_color::cms::Model;
        use vectorcraft_color::freeform::{painted_box, spread_scale};
        let Some(b) = painted_box(bounds) else { return };
        let area = area.abs();
        let long = area.width().max(area.height());
        if !(long > 1e-9 && long.is_finite()) {
            return;
        }
        // As fine across and down as the size a tile's placement draws the image at asks for.
        let [xx, xy, yx, yy, ..] = self.placed.as_coeffs();
        let (across, down) = (xx.hypot(xy), yx.hypot(yy));
        let density = self.doc.raster_effects_ppi / 72.0;
        let Some(area) = vectorcraft_color::gradient::image_area(area, self.region, [across, down], density, MAX_FIELD_PX) else { return };
        let place = Affine::translate(area.origin().to_vec2()) * Affine::scale_non_uniform(area.width(), area.height());
        if !self.draws_through(place) {
            return;
        }
        if self.size().saturating_add(64) > self.max_body {
            self.warn(TOO_LARGE);
            return;
        }
        let (width, height) = (area.width() * across, area.height() * down);
        let k = density.min(MAX_FIELD_PX / width.max(height));
        let along = |len: f64| (len * k).ceil().clamp(1.0, MAX_FIELD_PX) as u16;
        let (cols, rows) = (along(width), along(height));
        let points = g.freeform_on(b);
        let scale = (self.drawn_space * self.placed).determinant().abs().sqrt();
        let cells = points.page_grid(b, scale, self.doc.color_mode == ColorMode::Cmyk);
        let field = points.model_field(spread_scale(b)).padded(b, cells);
        let q = |v: f32| (unit(v) * 255.0).round() as u8;
        let (w, h) = (u32::from(cols), u32::from(rows));
        let in_inks = field.model() == Some(Model::Cmyk) || (self.cmyk && field.model() == Some(Model::Gray));
        // Each cell's samples: its inks or its RGB, then its alpha.
        let (mut samples, paper): (Vec<u8>, u8) = if in_inks {
            let inks = field.grid(area, cols, rows).flat_map(|(color, a)| {
                let [c, m, y, k] = color.to_cmyk();
                [q(c), q(m), q(y), q(k), q(a)]
            });
            (inks.collect(), 0)
        } else {
            (field.display_grid(area, cols, rows).flat_map(|(c, a)| [q(c[0]), q(c[1]), q(c[2]), q(a)]).collect(), 255)
        };
        if self.in_rip && self.overprinting {
            if !in_inks {
                samples = self.rgba_inks(&samples);
            }
            let (was, placed, codes) = (self.body.len(), self.placements.len(), self.codes.len());
            if !self.place_inks_apart(&samples, (w, h), place) {
                // Never written with only some of its inks.
                self.body.truncate(was);
                self.unplace(placed);
                self.forget_codes(codes);
            } else if !g.has_freeform_points() {
                self.warn_registration(&g.gradient);
            }
            return;
        }
        let n = if in_inks { 5 } else { 4 };
        // Overprinting on a plate: the cells whose samples put none of the ink down once their
        // opacity is applied, as `encode_inks` and `encode_image` write them (RGB converted to
        // CMYK in CMYK output), are left out, as clear pixels at Level 3 and outside a clip of the
        // other cells at Level 2.
        let written = |v: u8, a: u8| {
            let (v, a) = (u32::from(v), u32::from(a));
            ((v * a + u32::from(paper) * (255 - a) + 127) / 255) as u8
        };
        let (cms, to_cmyk) = (self.cms.clone(), !in_inks && self.cmyk);
        let intent = cms.settings().intent;
        let mut converted: HashMap<[u8; 3], bool> = HashMap::new();
        let blank: Option<Vec<bool>> = self.keep_below.then(|| {
            samples
                .chunks(n)
                .map(|s| {
                    let a = s.last().copied().unwrap_or(0);
                    if a == 0 || in_inks {
                        return s.iter().take(n - 1).all(|&v| written(v, a) == paper);
                    }
                    let rgb = [0, 1, 2].map(|i| s.get(i).map_or(paper, |&v| written(v, a)));
                    if !to_cmyk {
                        return rgb == [paper; 3];
                    }
                    *converted.entry(rgb).or_insert_with(|| {
                        let inks = cms.srgb_to_cmyk(rgb.map(|x| f32::from(x) / 255.0), intent);
                        inks.iter().all(|&x| (unit(x) * 255.0).round() as u8 == 0)
                    })
                })
                .collect()
        });
        let blank = blank.filter(|b| b.contains(&true));
        if blank.as_ref().is_some_and(|b| !b.contains(&false)) {
            return;
        }
        let keyed = self.o.level == Level::Three;
        if let Some(b) = blank.as_ref().filter(|_| keyed) {
            for (s, _) in samples.chunks_mut(n).zip(b).filter(|(_, blank)| **blank) {
                if let Some(a) = s.last_mut() {
                    *a = 0;
                }
            }
        }
        let image = if in_inks { self.encode_inks(&samples, w, h) } else { self.encode_image(&samples, w, h) };
        let Some(image) = image else { return };
        let blank = blank.filter(|_| !keyed);
        // Points of its own have no swatches; the automatic ones have the colors of its stops.
        if self.place_field_within(image, place, blank.as_deref().map(|b| (b, usize::from(cols)))) && !g.has_freeform_points() {
            self.warn_registration(&g.gradient);
        }
    }

    /// The most elements that a clip around `image` can have on the page, at about 12 bytes for each. The
    /// image is a reference when one encoded the same is already drawn.
    fn clip_room(&self, image: &ImageCode) -> usize {
        self.max_body.saturating_sub(self.size()).saturating_sub(self.field_cost(image)) / 12
    }

    /// [`Self::place_field`] without the cells that `blank` marks, if any: a grid of so many cells a
    /// row over the image, rows from the top. `place` doesn't turn the image.
    fn place_field_within(&mut self, image: ImageCode, place: Affine, blank: Option<(&[bool], usize)>) -> bool {
        let Some((blank, cols)) = blank else { return self.place_field(image, place) };
        let area = place.transform_rect_bbox(Rect::new(0.0, 0.0, 1.0, 1.0));
        let Some(cells) = cell_runs(blank, cols, area, self.clip_room(&image)) else {
            self.warn(TOO_LARGE);
            return false;
        };
        self.line("q");
        self.clip_path(&cells, FillRule::NonZero);
        let placed = self.place_field(image, place);
        self.line("Q");
        placed
    }

    /// Draw straight CMYK pixels with opacity (`w` × `h`, as [`Self::encode_inks`] takes them) on the
    /// unit square mapped by `place`, which doesn't turn it, on a page that the output device separates:
    /// one image in the Separation space of each process ink they put down. An image in DeviceCMYK
    /// replaces all four process inks below it (PostScript Language Reference, third edition, 4.8.5).
    /// The pixels without an ink are left out of its image, as clear pixels at Level 3 and outside a clip
    /// of the others at Level 2. False when an image has no room on the page; the ones before it are
    /// then placed already.
    fn place_inks_apart(&mut self, cmyka: &[u8], (w, h): (u32, u32), place: Affine) -> bool {
        const CLEAR: &[u8] = &[0];
        let px = cmyka.as_chunks::<5>().0;
        if px.iter().any(|p| !matches!(p[4], 0 | 255)) {
            self.warn(IMAGE_PARTLY);
        }
        for i in 0..4 {
            let data: Vec<u8> = px.iter().map(|p| ((u32::from(p[i]) * u32::from(p[4]) + 127) / 255) as u8).collect();
            if data.iter().all(|&v| v == 0) {
                continue;
            }
            let bare = data.contains(&0);
            let key = (bare && self.o.level == Level::Three).then_some(CLEAR);
            let blank: Option<Vec<bool>> = (bare && key.is_none()).then(|| data.iter().map(|&v| v == 0).collect());
            let space = self.process_separation(i);
            let image = self.samples_code(&space, 1, (w, h), &data, key);
            if !self.place_field_within(image, place, blank.as_deref().map(|b| (b, w as usize))) {
                return false;
            }
        }
        true
    }

    /// The ink amounts that [`Self::encode_image`] writes in CMYK for straight RGBA pixels `rgba`, each
    /// pixel ending in its opacity: 0 for a clear pixel, and 255 for the others, which are over white.
    fn rgba_inks(&mut self, rgba: &[u8]) -> Vec<u8> {
        let px = rgba.as_chunks::<4>().0;
        if px.iter().any(|p| !matches!(p[3], 0 | 255)) {
            self.warn(IMAGE_PARTLY);
        }
        let cms = self.cms.clone();
        let intent = cms.settings().intent;
        let mut cache: HashMap<[u8; 3], [u8; 4]> = HashMap::new();
        let inks = |p: &[u8; 4]| {
            let al = u32::from(p[3]);
            if al == 0 {
                return [0; 5];
            }
            let rgb = [0, 1, 2].map(|i| ((u32::from(p[i]) * al + 255 * (255 - al) + 127) / 255) as u8);
            let [c, m, y, k] = *cache
                .entry(rgb)
                .or_insert_with(|| cms.srgb_to_cmyk(rgb.map(|x| f32::from(x) / 255.0), intent).map(|x| (unit(x) * 255.0).round() as u8));
            [c, m, y, k, 255]
        };
        px.iter().flat_map(inks).collect()
    }

    /// Bytes needed to emit a field image, using a reference when it is already placed.
    fn field_cost(&self, image: &ImageCode) -> usize {
        self.kept_field(image).and_then(|i| self.codes.get(i)).map_or(image.inline_len, |c| if c.uses == 0 { c.inline_len } else { c.ref_len })
    }

    /// Place gradient image `image` on the unit square mapped by `place`, drawn from an
    /// image already kept when one is encoded the same.
    fn place_field(&mut self, image: ImageCode, place: Affine) -> bool {
        let key = image.content_key();
        let i = match self.kept_field(&image) {
            Some(i) => i,
            None => {
                // A field that can't be placed isn't kept.
                if self.size().saturating_add(image.inline_len).saturating_add(64) > self.max_body {
                    self.warn(TOO_LARGE);
                    return false;
                }
                let i = self.add_code(image);
                self.fields.entry(key).or_default().push(i);
                i
            }
        };
        self.place_image(i, place)
    }

    /// The index in `codes` of a kept gradient image encoded the same as `image`.
    fn kept_field(&self, image: &ImageCode) -> Option<usize> {
        let bucket = self.fields.get(&image.content_key())?;
        bucket.iter().copied().find(|&i| self.codes.get(i).is_some_and(|c| c.same_image(image)))
    }

    /// Forget the encoded images after the first `n` codes that no placement draws any longer, and
    /// the cache entries that name them: placed images, colorized images and fields. A code that a
    /// placement still draws keeps itself and every code before it.
    fn forget_codes(&mut self, n: usize) {
        let keep = self.codes.iter().rposition(|c| c.uses > 0).map_or(n, |last| n.max(last + 1));
        if keep >= self.codes.len() {
            return;
        }
        self.codes.truncate(keep);
        self.images.retain(|_, e| e.is_none_or(|i| i < keep));
        self.colorized_images.retain(|_, e| e.is_none_or(|i| i < keep));
        self.fields.retain(|_, bucket| {
            bucket.retain(|&i| i < keep);
            !bucket.is_empty()
        });
    }

    /// A placed image (`blob`, cached under `key`): its pixel grid of `width` × `height` placed
    /// by `xf` (each image file encoded once, or once more for its placements marked `pixelated`).
    fn image(&mut self, key: ImageKey, blob: Option<&ImageBlob>, (width, height): (u32, u32), xf: Affine, pixelated: bool) {
        let place = xf * Affine::scale_non_uniform(f64::from(width.max(1)), f64::from(height.max(1)));
        if !self.draws_through(place) {
            return;
        }
        let cache = (key, pixelated);
        let encoded = match self.images.get(&cache) {
            Some(e) => *e,
            None => {
                // An image turned away at the page limit is encoded again only once it fits.
                if let Some(&len) = self.too_large_images.get(&cache) {
                    if self.size().saturating_add(len).saturating_add(64) > self.max_body {
                        self.warn(TOO_LARGE);
                        return;
                    }
                    self.too_large_images.remove(&cache);
                }
                #[cfg(test)]
                {
                    self.encodes += 1;
                }
                let spotted = blob.is_some_and(|b| self.has_spot_ink(b));
                // A plain page writes the plates apart only where it can keep a spot ink.
                let apart = |_: &&ImageBlob| self.in_rip || (self.cmyk && self.o.level == Level::Three && spotted);
                let plates = match blob.filter(apart).map_or(Ok(None), ImageBlob::separated_cancellable) {
                    Ok(plates) => plates,
                    // A plain page draws the image's composite instead, and says so below.
                    Err(PlatesStopped::TooLarge) if !self.in_rip => None,
                    Err(stopped) => {
                        self.stopped = Some(stopped);
                        return;
                    }
                };
                let spot_code = plates.as_ref().and_then(|p| self.encode_spot_plates(p));
                let lost_spots = match &plates {
                    Some(plates) => spot_code.is_none() && plates.spots().any(|p| self.prints_spot(p)),
                    None => spotted,
                };
                let plates = plates.filter(|_| self.in_rip && spot_code.is_none());
                let own_inks = blob.filter(|_| plates.is_none() && spot_code.is_none());
                let inks = match own_inks.map_or(Ok(None), |b| self.cmyk_samples(b)) {
                    Ok(inks) => inks,
                    // Only a page that the output device separates needs the amounts:
                    // [`Self::decode_image`] reads the image on others, or reports it.
                    Err(TooLarge) if !self.in_rip => None,
                    Err(TooLarge) => {
                        self.stopped = Some(PlatesStopped::TooLarge);
                        return;
                    }
                };
                let code = match (plates, inks) {
                    _ if spot_code.is_some() => spot_code,
                    (Some(plates), _) => self.encode_plates(&plates),
                    (None, Some((samples, w, h))) => self.encode_inks(&samples, w, h),
                    (None, None) => self.encode_blob(blob, matches!(cache.0, ImageKey::Placed(_, true))),
                };
                let code = if pixelated { code.map(ImageCode::pixelated) } else { code };
                // An image that can't be placed isn't kept.
                if let Some(c) = &code
                    && self.size().saturating_add(c.inline_len).saturating_add(64) > self.max_body
                {
                    self.too_large_images.insert(cache, c.inline_len);
                    self.warn(TOO_LARGE);
                    return;
                }
                let e = code.map(|c| self.add_code(c));
                // An image that is left out has a warning of its own.
                if lost_spots && e.is_some() {
                    self.warn(if self.in_rip { DCS_SPOTS } else { IMAGE_SPOTS });
                }
                self.images.insert(cache, e);
                e
            }
        };
        if let Some(i) = encoded {
            self.place_image(i, place);
        }
    }

    /// CMYK image `blob` in CMYK output, as the pixels of [`Self::encode_inks`] with their width and
    /// height: as screen colors, its inks would be separated again, black into all four. `None` in
    /// RGB output, and for images that hold no ink amounts or are too large, which
    /// [`Self::decode_image`] reads or reports; an error when there isn't enough memory for the
    /// amounts.
    fn cmyk_samples(&mut self, blob: &ImageBlob) -> Result<Option<InkSamples>, TooLarge> {
        let Some((w, h)) = self.cmyk.then(|| blob.header_size()).flatten() else { return Ok(None) };
        if u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS {
            return Ok(None);
        }
        let images = self.cmyk_images.get_or_init(|| CmykImages::new(self.cms.clone(), self.cms.settings().intent, self.separates_cmyk_images));
        let Some((inks, warning)) = images.read(blob)? else { return Ok(None) };
        if let Some(w) = warning {
            self.warn(w);
        }
        let samples = inks.data.as_chunks::<4>().0.iter().flat_map(|[c, m, y, k]| [*c, *m, *y, *k, 255]).collect();
        Ok(Some((samples, inks.width, inks.height)))
    }

    /// Whether image `blob` lists a plate for a spot swatch of the document. When its plates can't be
    /// read, its composite prints that ink in process colors.
    fn has_spot_ink(&self, blob: &ImageBlob) -> bool {
        blob.spot_plates().iter().any(|(name, _)| vectorcraft_doc::inks::spot_color(self.doc, name).is_some())
    }

    /// Whether spot plate `plate` of an image has ink, of a spot swatch of the document.
    fn prints_spot(&self, plate: &InkPlate) -> bool {
        vectorcraft_doc::inks::spot_color(self.doc, &plate.name).is_some() && plate.data.iter().any(|v| *v > 0)
    }

    /// The plates of a separated image, such as a placed DCS file, as one image: its process plates
    /// as they are, and each spot plate with ink of a spot swatch of the document on that ink, in a
    /// DeviceN space of the four process inks and those spot inks. The other spot plates (the job
    /// converts the ink, or the document has no spot swatch of it) are laid over the process plates
    /// in process colors. `None` without such a plate, when there is no such space
    /// ([`Self::plates_space`]) and when the page has no room for that many samples; all the spot
    /// plates are then in process colors.
    fn encode_spot_plates(&mut self, plates: &Separated) -> Option<ImageCode> {
        let spots: Vec<&InkPlate> = plates.spots().filter(|p| self.prints_spot(p)).collect();
        let GradientSpace::Inks(space, n) = self.plates_space(plates, &spots)? else { return None };
        let process = self.process_plates(plates, &|name| spots.iter().any(|p| p.name == name));
        // The inks of a pixel together, in the order the space names them.
        let mut samples = vec![0; process[0].len() * n];
        for (i, ink) in process.iter().chain(spots.iter().map(|p| &p.data)).enumerate() {
            samples.iter_mut().skip(i).step_by(n).zip(ink).for_each(|(sample, v)| *sample = *v);
        }
        let code = self.samples_code(&space, n, (plates.width, plates.height), &samples, None);
        // With room for what a placement writes around it ([`Self::image`]).
        (self.size().saturating_add(code.inline_len).saturating_add(128) <= self.max_body).then_some(code)
    }

    /// The plates of a separated image as one CMYK image: its process plates as they are, over them
    /// its spot plates in process colors, the document's swatch of the ink's name when it has one.
    fn encode_plates(&mut self, plates: &Separated) -> Option<ImageCode> {
        if too_large(plates) {
            self.warn(LARGE_IMAGE);
            return None;
        }
        let [c, m, y, k] = self.process_plates(plates, &|_| false);
        let samples: Vec<u8> = c.iter().zip(&m).zip(y.iter().zip(&k)).flat_map(|((c, m), (y, k))| [*c, *m, *y, *k, 255]).collect();
        self.encode_inks(&samples, plates.width, plates.height)
    }

    /// The DeviceN space of the process inks and the inks of `spots`, spot plates of `plates`, each
    /// the ink of a spot swatch. `None` without any, in RGB, at Level 2, which has no DeviceN spaces,
    /// when the inks can't share one ([`Self::device_n_space`]), when a swatch has Registration's
    /// name, whose colorant `All` no such space may name, for an image that is too large, and when
    /// they hold more samples than an image of plates may ([`Separated::fits`]).
    fn plates_space(&mut self, plates: &Separated, spots: &[&InkPlate]) -> Option<GradientSpace> {
        if spots.is_empty() || !self.cmyk || self.o.level == Level::Two || too_large(plates) {
            return None;
        }
        if !Separated::fits(plates.width, plates.height, PROCESS_PLATES.len() + spots.len()) {
            return None;
        }
        if spots.iter().any(|p| p.name == vectorcraft_color::swatch::REGISTRATION) {
            return None;
        }
        let names: Vec<String> = spots.iter().map(|p| p.name.clone()).collect();
        self.device_n_space(&[0, 1, 2, 3], &names, Alternate::Over)
    }

    /// The four process plates of `plates`, with the spot plates that `own` leaves out in them.
    fn process_plates(&self, plates: &Separated, own: &dyn Fn(&str) -> bool) -> [Vec<u8>; 4] {
        PROCESS_PLATES.map(|plate| plates.coverage_as(plate, own, &|p| self.doc.plate_equivalent(p, &self.cms)))
    }

    /// Keep `code` for the placements that draw it: its index in `codes`.
    fn add_code(&mut self, mut code: ImageCode) -> usize {
        let i = self.codes.len();
        if self.o.level == Level::Three {
            code.data = vec![];
        }
        code.ref_len = code.reference(i, self.o.level).len();
        self.codes.push(code);
        i
    }

    /// Image `im` (its pixels `blob`) as gray coverage in the selected process or Separation ink.
    /// Binary coverage is a stencil; continuous coverage leaves zero pixels untouched at Level 3
    /// and writes them as paper at Level 2. With `overprint` a CMYK or gray color is written in only the
    /// process inks it puts down ([`Self::overprint_passes`]), since a zero sample in an image
    /// replaces the ink below it. With `opaque` ([`vectorcraft_doc::NodeExtras::colorize_opaque`])
    /// its white pixels are written as paper, so the image knocks out where its own alpha does not
    /// make it clear. `pixelated` as for [`Self::image`].
    fn colorized_image(
        &mut self,
        im: &vectorcraft_doc::ImageObject,
        blob: Option<&ImageBlob>,
        paint: &Paint,
        overprint: bool,
        opaque: bool,
        pixelated: bool,
    ) {
        let place = im.xf * Affine::scale_non_uniform(f64::from(im.width.max(1)), f64::from(im.height.max(1)));
        if !self.draws_through(place) {
            return;
        }
        match overprint.then(|| self.overprint_passes(paint)).flatten() {
            Some(passes) => {
                // A pass turned away (at the page limit) takes back the passes before it, so the
                // image is never written with some of its inks.
                let (was, placed, codes) = (self.body.len(), self.placements.len(), self.codes.len());
                for pass in &passes {
                    let before = self.placements.len();
                    self.colorized_pass(&im.key, blob, place, paint, Some(pass), (opaque, pixelated));
                    if self.placements.len() == before {
                        self.body.truncate(was);
                        self.unplace(placed);
                        self.forget_codes(codes);
                        return;
                    }
                }
            }
            None => self.colorized_pass(&im.key, blob, place, paint, None, (opaque, pixelated)),
        }
    }

    /// The color spaces an overprinting colorized image of `paint`, or art in that solid paint on a
    /// page that the output device separates, is drawn in, each with the amounts of its inks, when
    /// `paint` is a CMYK or gray process color (gray is black ink): at Level 3 one DeviceN space of
    /// the process inks it puts down, at Level 2 a Separation space for each of them. No pass when
    /// it puts no ink down. `None` for another paint, which is drawn as it is without overprinting.
    fn overprint_passes(&mut self, paint: &Paint) -> Option<Vec<InkPass>> {
        let Paint::Solid { color, swatch, tint } = paint else { return None };
        let c = match self.solid(color, swatch.as_deref(), *tint) {
            Ink::Process(Space::Cmyk, c) => c,
            // PostScript's gray is lightness.
            Ink::Process(Space::Gray, [lightness, ..]) => [0.0, 0.0, 0.0, unit(1.0 - lightness)],
            _ => return None,
        };
        let process: Vec<usize> = (0..4).filter(|&i| c[i] > 0.0).collect();
        if process.is_empty() {
            return Some(vec![]);
        }
        if self.o.level == Level::Three {
            let GradientSpace::Inks(space, _) = self.device_n_space(&process, &[], Alternate::Sum)? else { return None };
            return Some(vec![InkPass { space, values: process.iter().map(|&i| c[i]).collect(), process }]);
        }
        Some(process.iter().map(|&i| InkPass { space: self.process_separation(i), values: vec![c[i]], process: vec![i] }).collect())
    }

    /// The name of a Separation color space of process ink `i` (an index into CMYK) alone,
    /// defined in the setup the first time.
    fn process_separation(&mut self, i: usize) -> String {
        const SEPARATIONS: [&str; 4] = [
            "/Cyan /DeviceCMYK {0 0 0}",
            "/Magenta /DeviceCMYK {0 exch 0 0}",
            "/Yellow /DeviceCMYK {0 0 3 -1 roll 0}",
            "/Black /DeviceCMYK {0 0 0 4 -1 roll}",
        ];
        let def = format!("[/Separation {}]", SEPARATIONS[i.min(3)]);
        let i = match self.device_n.iter().position(|d| *d == def) {
            Some(i) => i,
            None => {
                let i = self.device_n.len();
                let _ = writeln!(self.setup, "/VCdn{i} {def} def");
                self.device_n.push(def);
                i
            }
        };
        format!("VCdn{i}")
    }

    /// One drawing of a colorized image on the unit square mapped by `place`: in `paint`, or with
    /// `pass` in that pass's inks alone ([`Self::overprint_passes`]); opaque with `opaque`, and
    /// `pixelated` as for [`Self::image`].
    fn colorized_pass(
        &mut self,
        key: &str,
        blob: Option<&ImageBlob>,
        place: Affine,
        paint: &Paint,
        pass: Option<&InkPass>,
        (opaque, pixelated): (bool, bool),
    ) {
        let mut look = format!("{paint:?}");
        if let Some(pass) = pass {
            let _ = write!(look, "\u{0}{} {:?}", pass.space, pass.values);
        }
        if opaque {
            look.push_str("\u{0}opaque");
        }
        if pixelated {
            look.push_str("\u{0}pixelated");
        }
        let cache = (key.to_string(), look);
        let encoded = match self.colorized_images.get(&cache) {
            Some(e) => *e,
            None => {
                // An image turned away at the page limit is encoded again only once it fits.
                if let Some(&len) = self.too_large_colorized.get(&cache) {
                    if self.size().saturating_add(len).saturating_add(64) > self.max_body {
                        self.warn(TOO_LARGE);
                        return;
                    }
                    self.too_large_colorized.remove(&cache);
                }
                #[cfg(test)]
                {
                    self.encodes += 1;
                }
                let code = self.encode_colorized(blob, paint, pass, opaque);
                let code = if pixelated { code.map(ImageCode::pixelated) } else { code };
                // An image that can't be placed isn't kept.
                if let Some(c) = &code
                    && self.size().saturating_add(c.inline_len).saturating_add(64) > self.max_body
                {
                    self.too_large_colorized.insert(cache, c.inline_len);
                    self.warn(TOO_LARGE);
                    return;
                }
                let e = code.map(|c| self.add_code(c));
                self.colorized_images.insert(cache, e);
                e
            }
        };
        if let Some(i) = encoded {
            self.place_image(i, place);
        }
    }

    /// The operators and data of a colorized image of `paint`, or with `pass` of that pass's inks.
    /// With `opaque` the samples are the pixels' darkness, never a stencil, and a white pixel is
    /// paper; only the pixels its own alpha makes clear are clear.
    fn encode_colorized(&mut self, blob: Option<&ImageBlob>, paint: &Paint, pass: Option<&InkPass>, opaque: bool) -> Option<ImageCode> {
        let Some((w, h, coverage, alpha)) = blob.and_then(|b| colorized_coverage(b, opaque)) else {
            self.warn(UNDECODED);
            return None;
        };
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS {
            self.warn(LARGE_IMAGE);
            return None;
        }
        let Paint::Solid { color, swatch, tint } = paint else { return None };
        let ink = self.solid(color, swatch.as_deref(), *tint);
        // How opaque each pixel is: its coverage, or for an opaque image its own alpha (`None`:
        // every pixel is opaque).
        let shown = if opaque { alpha.as_deref() } else { Some(coverage.as_slice()) };
        let is_clear = |i: usize| shown.is_some_and(|a| a.get(i) == Some(&0));
        let (binary, clear, partly) = pixel_kinds(&coverage, shown, opaque);
        if partly {
            self.warn(IMAGE_PARTLY);
        }
        let keyed = !binary && clear && self.o.level == Level::Three;
        if !binary && clear && !keyed {
            self.warn(IMAGE_ALPHA_L2);
        }
        // Zero tint is uncommon for covered spot pixels (and those of a pass's inks); process
        // uses the same rare key as ordinary images. Nudge a covered collision so only clear
        // pixels match the mask.
        let key = match ink {
            _ if pass.is_some() => [0, 0, 0, 0],
            Ink::Spot { .. } => [0, 0, 0, 0],
            Ink::Process(Space::Gray, ..) => [0, 0, 0, 0],
            Ink::Process(..) => [255, 0, 255, 0],
        };
        let n = match (pass, ink) {
            (Some(pass), _) => pass.values.len(),
            (None, Ink::Spot { .. }) => 1,
            (None, Ink::Process(space, ..)) => space.n(),
        };
        let data = if binary {
            stencil_bits(&coverage, w, h)
        } else {
            let mut data = Vec::new();
            let mut tints = [None; 256];
            for (i, &v) in coverage.iter().enumerate() {
                if keyed && is_clear(i) {
                    data.extend(key.iter().take(n));
                    continue;
                }
                let a = f32::from(v) / 255.0;
                let opacity = alpha.as_ref().and_then(|a| a.get(i)).map_or(1.0, |&a| f32::from(a) / 255.0);
                if let Some(pass) = pass {
                    let converted =
                        opaque.then(|| *tints[usize::from(v)].get_or_insert_with(|| self.cms.to_cmyk(&color.tinted(a), self.cms.settings().intent)));
                    let mut samples: Vec<u8> = pass
                        .values
                        .iter()
                        .zip(&pass.process)
                        .map(|(&value, &channel)| {
                            let value = converted.map_or(value * a, |tinted| tinted[channel] * opacity);
                            (255.0 * value).round() as u8
                        })
                        .collect();
                    if keyed
                        && samples.iter().all(|&s| s == 0)
                        && let Some(first) = samples.first_mut()
                    {
                        *first = 1;
                    }
                    data.extend(samples);
                    continue;
                }
                match ink {
                    Ink::Spot { tint, .. } => {
                        let mut sample = (255.0 * tint * a * opacity).round() as u8;
                        if keyed && sample == key[0] {
                            sample = 1;
                        }
                        data.push(sample);
                    }
                    Ink::Process(space, components) => {
                        let paper = if space == Space::Cmyk { 0.0 } else { 1.0 };
                        let n = space.n();
                        let mut samples = [0; 4];
                        if opaque {
                            // Tint in the source model before converting to the output space.
                            let tinted = tints[usize::from(v)].get_or_insert_with(|| self.process_tint(color, a, components));
                            samples = (*tinted).map(|component| (255.0 * (paper + (component - paper) * opacity)).round() as u8);
                        } else {
                            for (sample, &component) in samples.iter_mut().zip(components.iter()).take(n) {
                                *sample = (255.0 * (paper + (component - paper) * a)).round() as u8;
                            }
                        }
                        if keyed && samples.iter().take(n).eq(key.iter().take(n)) {
                            samples[if n > 1 { 1 } else { 0 }] = 1;
                        }
                        data.extend(samples.iter().take(n));
                    }
                }
            }
            data
        };
        let (filter, encoded) = match self.o.level {
            Level::Three => ("/FlateDecode", ps::deflate(&data)),
            Level::Two => {
                let mut rl = Vec::new();
                ps::packbits(&data, &mut rl);
                rl.push(128);
                ("/RunLengthDecode", rl)
            }
        };
        let mut prelude = String::new();
        if let Some(pass) = pass {
            let _ = write!(prelude, "{} setcolorspace", pass.space);
            if binary {
                // imagemask takes its current ink from the graphics state.
                for v in &pass.values {
                    let _ = write!(prelude, " {}", ps::num(f64::from(*v)));
                }
                prelude.push_str(" setcolor");
            }
            prelude.push('\n');
        } else if binary {
            // imagemask takes its current ink from the graphics state.
            prelude.push_str(&self.ink_code(ink));
        } else {
            match ink {
                Ink::Spot { space, .. } => {
                    let _ = writeln!(prelude, "VCsp{space} setcolorspace");
                }
                Ink::Process(space, ..) => {
                    let _ = writeln!(prelude, "{} setcolorspace", space.name());
                }
            }
        }
        let decode = if binary { "1 0".to_string() } else { "0 1 ".repeat(n).trim_end().to_string() };
        let mut dict = format!(
            "<< /ImageType {} /Width {w} /Height {h} /BitsPerComponent {} /Decode [{decode}] /ImageMatrix [{w} 0 0 {h} 0 0]",
            if keyed { 4 } else { 1 },
            if binary { 1 } else { 8 },
        );
        if keyed {
            let mask: Vec<String> = key.iter().take(n).map(|v| format!("{v} {v}")).collect();
            let _ = write!(dict, " /MaskColor [{}]", mask.join(" "));
        }
        Some(image_code(prelude, dict, filter, if binary { "imagemask" } else { "image" }, encoded))
    }

    /// Ink-setting operators in the cached stencil body, built with the same path as solid fills.
    fn ink_code(&mut self, ink: Ink) -> String {
        let body = std::mem::take(&mut self.body);
        self.set_ink(ink);
        std::mem::replace(&mut self.body, body)
    }

    /// Image `blob` as the operators and data that draw it. A CMYK image keeps its inks where the
    /// file's colors are CMYK, as PDF export keeps them; elsewhere it has the colors the canvas
    /// shows, through the profile it embeds with `embedded`. The ink amounts of a page that the
    /// output device separates come from [`Self::cmyk_samples`], and a plate's images are separated.
    fn encode_blob(&mut self, blob: Option<&ImageBlob>, embedded: bool) -> Option<ImageCode> {
        let fits = |b: &&ImageBlob| b.header_size().is_some_and(|(w, h)| u64::from(w) * u64::from(h) <= MAX_IMAGE_PIXELS);
        if self.cmyk
            && !self.in_rip
            && !self.plate
            && let Some((inks, alpha)) = blob.filter(fits).filter(|b| b.is_cmyk()).and_then(inks_and_alpha)
        {
            let opacity = |i: usize| alpha.as_ref().and_then(|a| a.get(i).copied()).unwrap_or(255);
            let samples: Vec<u8> = inks.data.as_chunks::<4>().0.iter().enumerate().flat_map(|(i, &[c, m, y, k])| [c, m, y, k, opacity(i)]).collect();
            return self.encode_inks(&samples, inks.width, inks.height);
        }
        let img = self.decode_image(blob, embedded)?;
        self.encode_image(img.as_raw(), img.width(), img.height())
    }

    /// Image `blob` as RGBA pixels in sRGB, converted from the RGB or gray profile it embeds. On an
    /// RGB page a CMYK image's are as the canvas shows them, through the CMYK profile it embeds with
    /// `embedded`. `None` (with a warning) when it can't be written.
    fn decode_image(&mut self, blob: Option<&ImageBlob>, embedded: bool) -> Option<image::RgbaImage> {
        let too_large = |w: u32, h: u32| w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_IMAGE_PIXELS;
        if blob.is_some_and(|b| vectorcraft_doc::header_size(&b.bytes).is_some_and(|(w, h)| too_large(w, h))) {
            self.warn(LARGE_IMAGE);
            return None;
        }
        if let Some(b) = blob.filter(|_| !self.cmyk && !self.plate) {
            let Ok(shown) = vectorcraft_render::cmyk_rgba(b, embedded) else {
                self.warn(LARGE_IMAGE);
                return None;
            };
            if let Some(shown) = shown.and_then(|(w, h, rgba)| image::RgbaImage::from_raw(w, h, rgba)) {
                return Some(shown);
            }
        }
        let Some(img) = blob.and_then(|blob| {
            let (img, icc) = vectorcraft_doc::decode::decode_within(&blob.bytes, MAX_IMAGE_PIXELS.saturating_mul(8)).ok()??;
            Some(vectorcraft_doc::source_icc::in_srgb(img, icc.as_deref()))
        }) else {
            self.warn(UNDECODED);
            return None;
        };
        if too_large(img.width(), img.height()) {
            self.warn(LARGE_IMAGE);
            return None;
        }
        Some(img.into_rgba8())
    }

    /// Draw the image of `codes[i]` on the unit square mapped by `place`. Its operators go in when
    /// the page is finished ([`Self::page`]), once it is known how many placements draw it.
    fn place_image(&mut self, i: usize, place: Affine) -> bool {
        if !self.draws_through(place) {
            return false;
        }
        let Some(code) = self.codes.get(i) else { return false };
        let cost = if code.uses == 0 { code.inline_len } else { code.ref_len };
        if self.size().saturating_add(cost).saturating_add(64) > self.max_body {
            self.warn(TOO_LARGE);
            return false;
        }
        self.line("q");
        self.push_matrix(place);
        self.placements.push((self.body.len(), i));
        self.pending = self.pending.saturating_add(cost);
        if let Some(code) = self.codes.get_mut(i) {
            code.uses += 1;
        }
        self.line("Q");
        true
    }

    /// Straight RGBA pixels (`w` × `h`, rows from the top) as the operators and data that draw
    /// them on the unit square: in the process colour space, transparent pixels masked out at
    /// Level 3 (a key colour no opaque pixel has), white at Level 2; partly transparent ones over
    /// white. `None` for an empty image.
    fn encode_image(&mut self, rgba: &[u8], w: u32, h: u32) -> Option<ImageCode> {
        let space = if self.cmyk { Space::Cmyk } else { Space::Rgb };
        let mut cache: HashMap<[u8; 3], [u8; 4]> = HashMap::new();
        let cms = self.cms.clone();
        let intent = cms.settings().intent;
        self.encode_samples(rgba.as_chunks::<4>().0, w, h, space, |p: &[u8; 4], al| {
            let rgb = [0, 1, 2].map(|i| ((u32::from(p[i]) * al + 255 * (255 - al) + 127) / 255) as u8);
            match space {
                Space::Cmyk => *cache
                    .entry(rgb)
                    .or_insert_with(|| cms.srgb_to_cmyk(rgb.map(|x| f32::from(x) / 255.0), intent).map(|x| (unit(x) * 255.0).round() as u8)),
                _ => [rgb[0], rgb[1], rgb[2], 0],
            }
        })
    }

    /// Straight CMYK pixels with opacity (five bytes a pixel, `w` × `h`, rows from the top), drawn
    /// as [`Self::encode_image`] draws its pixels and keeping their ink amounts: partly
    /// transparent pixels lay down that share of each ink.
    fn encode_inks(&mut self, cmyka: &[u8], w: u32, h: u32) -> Option<ImageCode> {
        self.encode_samples(cmyka.as_chunks::<5>().0, w, h, Space::Cmyk, |p: &[u8; 5], al| {
            [0, 1, 2, 3].map(|i| ((u32::from(p[i]) * al + 127) / 255) as u8)
        })
    }

    /// Pixels (`w` × `h`, rows from the top, each ending in its opacity) as the operators and data
    /// that draw them in `space` on the unit square. `sample` gives the samples of a pixel that
    /// isn't clear, from the pixel and its opacity.
    fn encode_samples<const N: usize>(
        &mut self,
        px: &[[u8; N]],
        w: u32,
        h: u32,
        space: Space,
        mut sample: impl FnMut(&[u8; N], u32) -> [u8; 4],
    ) -> Option<ImageCode> {
        if w == 0 || h == 0 {
            return None;
        }
        let opacity = |p: &[u8; N]| p[N - 1];
        let clear = px.iter().any(|p| opacity(p) == 0);
        if px.iter().any(|p| opacity(p) > 0 && opacity(p) < 255) {
            self.warn(IMAGE_PARTLY);
        }
        let keyed = clear && self.o.level == Level::Three;
        if clear && !keyed {
            self.warn(IMAGE_ALPHA_L2);
        }
        let n = space.n();
        // The key colour, which opaque pixels that happen to have it are nudged off.
        let key: [u8; 4] = [255, 0, 255, 0];
        // White: no ink, or full light.
        let white: [u8; 4] = if space == Space::Cmyk { [0; 4] } else { [255; 4] };
        let mut data = Vec::with_capacity(px.len() * n);
        for p in px {
            if opacity(p) == 0 {
                data.extend(if keyed { &key } else { &white }.iter().take(n));
                continue;
            }
            let mut v = sample(p, u32::from(opacity(p)));
            if keyed && v.iter().take(n).eq(key.iter().take(n)) {
                v[1] = 1;
            }
            data.extend(v.iter().take(n));
        }
        let mask = if keyed { key.get(..n) } else { None };
        Some(self.samples_code(space.name(), n, (w, h), &data, mask))
    }

    /// Samples `data`, `n` components a pixel of color space `space` (`w` × `h`, rows from the
    /// top), as the operators and data that draw them on the unit square, leaving out the pixels of
    /// color `key` when it is given.
    fn samples_code(&self, space: &str, n: usize, (w, h): (u32, u32), data: &[u8], key: Option<&[u8]>) -> ImageCode {
        let (filter, encoded) = match self.o.level {
            Level::Three => ("/FlateDecode", ps::deflate(data)),
            Level::Two => {
                let mut rl = Vec::with_capacity(data.len() / 2);
                ps::packbits(data, &mut rl);
                // End of data.
                rl.push(128);
                ("/RunLengthDecode", rl)
            }
        };
        let prelude = format!("{space} setcolorspace\n");
        let decode = "0 1 ".repeat(n);
        let mut dict = format!(
            "<< /ImageType {} /Width {w} /Height {h} /BitsPerComponent 8 /Decode [{}] /ImageMatrix [{w} 0 0 {h} 0 0]",
            if key.is_some() { 4 } else { 1 },
            decode.trim_end()
        );
        if let Some(key) = key {
            let mask: Vec<String> = key.iter().map(|v| format!("{v} {v}")).collect();
            let _ = write!(dict, " /MaskColor [{}]", mask.join(" "));
        }
        image_code(prelude, dict, filter, "image", encoded)
    }
}

/// Whether the image of `plates` has more pixels than one written may ([`MAX_IMAGE_PIXELS`]).
fn too_large(plates: &Separated) -> bool {
    u64::from(plates.width) * u64::from(plates.height) > MAX_IMAGE_PIXELS
}

/// The inks of CMYK image `blob`, and its alpha when it has one; `None` when they can't be read.
fn inks_and_alpha(blob: &ImageBlob) -> Option<(vectorcraft_doc::cmyk::Inks, Option<Vec<u8>>)> {
    match vectorcraft_doc::cmyk::extra_samples_tiff_inks(&blob.bytes).ok()? {
        Some((inks, alpha)) => Some((inks, Some(alpha))),
        None => Some((blob.cmyk()?, None)),
    }
}

/// How much of its color each pixel of colorized image `blob` shows, with the width and the
/// height, and with `opaque` the pixels' own alpha (`None` when every pixel is opaque). An opaque
/// image keeps darkness separate from alpha so conversion precedes flattening over paper.
/// Another image's coverage is also its alpha, so it has none of its own.
pub(crate) fn colorized_coverage(blob: &ImageBlob, opaque: bool) -> Option<vectorcraft_doc::DarknessAndAlpha> {
    if !opaque {
        return blob.coverage().map(|(w, h, coverage)| (w, h, coverage, None));
    }
    blob.darkness_and_alpha()
}

/// Coverage `coverage` of a `w` by `h` image as `imagemask` samples: one bit a pixel, set where the
/// pixel is covered, each row padded to a whole byte.
fn stencil_bits(coverage: &[u8], w: u32, h: u32) -> Vec<u8> {
    let stride = (w as usize).div_ceil(8);
    let mut data = vec![0; stride.saturating_mul(h as usize)];
    for (i, &v) in coverage.iter().enumerate() {
        if v == 255
            && let Some(byte) = data.get_mut((i / w as usize) * stride + (i % w as usize) / 8)
        {
            *byte |= 0x80 >> (i % w as usize % 8);
        }
    }
    data
}

/// Whether colorized image coverage `coverage` is a stencil (all covered or not, never for an
/// `opaque` image), and whether `shown`, how opaque its pixels are, has clear pixels and partly
/// clear ones.
fn pixel_kinds(coverage: &[u8], shown: Option<&[u8]>, opaque: bool) -> (bool, bool, bool) {
    let binary = !opaque && coverage.iter().all(|&v| v == 0 || v == 255);
    let clear = shown.is_some_and(|a| a.contains(&0));
    let partly = shown.is_some_and(|a| a.iter().any(|&v| v > 0 && v < 255));
    (binary, clear, partly)
}

/// An image of `prelude`, `dict`, `filter` and `op` (see [`ImageCode`]) with compressed samples
/// `data`, not yet placed.
fn image_code(prelude: String, dict: String, filter: &'static str, op: &'static str, data: Vec<u8>) -> ImageCode {
    let mut code = ImageCode { prelude, dict, filter, op, ascii: ps::ascii85(&data), data, uses: 0, inline_len: 0, ref_len: 0 };
    let mut inline = String::new();
    ps::push_inline_image(&mut inline, "VCsrc", &code.prelude, &code.dict, code.filter, code.op, "");
    code.inline_len = inline.len() + code.ascii.len();
    code
}

/// The cells of a grid `cols` wide on `area` that `blank` (rows from the top) doesn't mark: a rectangle
/// for each run of them in a row. `None` when that takes more than `max_elements` path elements.
fn cell_runs(blank: &[bool], cols: usize, area: Rect, max_elements: usize) -> Option<BezPath> {
    let cols = cols.max(1);
    // Counted first, so that a path without room is not built. A rectangle has five elements.
    let runs: usize = blank.chunks(cols).map(|line| line.chunk_by(|a, b| a == b).filter(|run| run.first() == Some(&false)).count()).sum();
    if runs.saturating_mul(5) > max_elements {
        return None;
    }
    let (cw, ch) = (area.width() / cols as f64, area.height() / blank.len().div_ceil(cols).max(1) as f64);
    let mut bp = BezPath::new();
    for (row, line) in blank.chunks(cols).enumerate() {
        let (y0, y1) = (area.y0 + row as f64 * ch, area.y0 + (row + 1) as f64 * ch);
        let mut col = 0;
        for run in line.chunk_by(|a, b| a == b) {
            let start = col;
            col += run.len();
            if run.first() == Some(&false) {
                bp.extend(Rect::new(area.x0 + start as f64 * cw, y0, area.x0 + col as f64 * cw, y1).to_path(0.1).iter());
            }
        }
    }
    Some(bp)
}

/// The closed polygon through `pts`.
fn polygon(pts: &[Point]) -> Vec<kurbo::PathEl> {
    let mut els: Vec<kurbo::PathEl> =
        pts.iter().enumerate().map(|(i, p)| if i == 0 { kurbo::PathEl::MoveTo(*p) } else { kurbo::PathEl::LineTo(*p) }).collect();
    els.push(kurbo::PathEl::ClosePath);
    els
}

/// The circle of radius `r` about `center`, within 0.01 pt of round once its placement enlarges it
/// `stretch` times. The arcs get no finer than a billionth of the radius needs, so that an extreme
/// placement does not split it into arcs without end.
pub(crate) fn circle(center: Point, r: f64, stretch: f64) -> BezPath {
    kurbo::Circle::new(center, r).to_path((0.01 / stretch.max(1.0)).max(r * 1e-9))
}

/// The square with corners (±`t`, 0) and (0, ±`t`).
fn diamond(t: f64) -> Vec<kurbo::PathEl> {
    polygon(&[Point::new(t, 0.0), Point::new(0.0, t), Point::new(-t, 0.0), Point::new(0.0, -t)])
}

/// `a` to `b` at `t`.
fn mix(a: &[f32], b: &[f32], t: f32) -> Vec<f32> {
    a.iter().zip(b).map(|(x, y)| x + (y - x) * t).collect()
}
