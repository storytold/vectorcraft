//! PDF colours in their own models: DeviceCMYK and CMYK ICC colours stay CMYK, DeviceGray is
//! Gray, and Separation and DeviceN inks become spot swatches at a tint (for solid paints and
//! shading stops alike). Everything else is RGB, as the interpreter converts it.
//!
//! hayro-interpret keeps a colour's space and components private: their `Debug` form is the only
//! public view, so [`Colors`] reads that (`tests_import_color.rs` pins the format). Ink names
//! aren't in it at all: they come from the file's Separation and DeviceN arrays, found by their
//! tint transform. Where spaces of inks with other names have the same tint transform, the names
//! that the page's walk ([`crate::import_scan`]) finds for each path and run of text pick one.

use std::collections::{HashMap, HashSet};
use std::fmt::{self, Debug, Write as _};
use std::sync::Arc;

use craft::pdf::interpret::Function;
use craft::pdf::interpret::color::ColorSpace;
use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::array::FlexArrayIter;
use craft::pdf::syntax::object::{Array, Dict, MaybeRef, Name, Object, ObjectIdentifier, Stream};
use craft::pdf::syntax::reader::{Reader, ReaderExt};
use smallvec::SmallVec;
use vectorcraft_color::cms::{self, Cms};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, Gradient, GradientStop, Paint, Swatch};
use vectorcraft_doc::inks::map_node_colors;
use vectorcraft_doc::separated::{InkPlate, MAX_NAME, mixes_inks};
use vectorcraft_doc::source_icc::{cmyk_source, watch_inks};
use vectorcraft_doc::swatches::{map_node_paints, node_colors};
use vectorcraft_doc::{ImageBlob, Node, NodeKind};

use crate::import_image::DeviceNSamples;
use crate::import_profile::IccDigest;

/// The longest `Debug` text read: a colour whose space is longer (a big sampled tint transform)
/// imports as RGB.
const DEBUG_LIMIT: usize = 64 * 1024;
/// The deepest nesting searched for colour spaces, and the most ink spaces kept.
const MAX_DEPTH: u32 = 32;
const MAX_SPACES: usize = 4096;
const MAX_RASTER_XREF_ENTRIES: usize = 1024;
const MAX_RASTER_PDF_BYTES: usize = 8 * 1024 * 1024;
const MAX_RASTER_SCAN_BYTES: usize = 2 * 1024 * 1024;
const MAX_RASTER_SCAN_ITEMS: usize = 16 * 1024;
const MAX_RASTER_SPACE_BYTES: usize = 16 * 1024;
type RasterInkSources<'p> = HashMap<String, Option<RasterInkSpace<'p>>>;
type RasterInkSignature<'p> = (Vec<Name<'p>>, ObjectIdentifier);

struct RasterInkSpace<'p> {
    array: Array<'p>,
    signature: Option<RasterInkSignature<'p>>,
}

/// DeviceN (and Separation) colorants that are process plates, in CMYK channel order.
const PROCESS: [&str; 4] = ["Cyan", "Magenta", "Yellow", "Black"];
/// Limits on the tint transform of an image of three or more inks, those of the two-ink proof
/// (`Function::unit_2_to_4_projection`): its program's bytes, its dictionary's bytes, its tokens
/// (operators and numbers alike, as the proof counts them) and its stack.
const MAX_PROJECTION_PROGRAM: usize = 512;
const MAX_PROJECTION_DICT: usize = 4096;
const MAX_PROJECTION_TOKENS: usize = 32;
const MAX_PROJECTION_STACK: usize = 16;
/// Most inks of a mixed raster whose space defines its spot inks: PDF's own limit for DeviceN.
const MAX_RASTER_INKS: usize = 32;
/// Maximum number of distinct pixels a raster check remembers.
const MAX_SHOWN_PIXELS: usize = 1 << 20;
/// Number of pixels between cancellation checks.
pub(crate) const SHOWN_CANCEL_EVERY: usize = 4096;

/// The plates of a mixed-ink raster in source order, before their samples are read.
pub(crate) struct RasterInks {
    pub plates: Vec<InkPlate>,
    /// Each spot ink's name in the file, the swatch name proposed for it (its plate's) and its
    /// color at 100 %, reserved and marked used once the raster is stored.
    pub spots: Vec<(String, String, Color)>,
    /// How to check the alternate against the plates.
    check: RasterCheck,
}

/// How the tint transform of a mixed-ink raster's space is known to show its inks.
enum RasterCheck {
    /// Proven for every pixel: a duotone's projection.
    Proven,
    /// It must copy each ink into CMYK channels of its own: the ink each channel copies.
    Copies(Function, [Option<usize>; 4]),
    /// The space defines its spot inks: it must mix the inks' CMYK equivalents ([`mixes_inks`]).
    Mixes(Function),
}

impl RasterInks {
    /// Does the raster's space define its spot inks itself ([`Colors::defined_raster_inks`])? Its
    /// samples are then read whatever filters and Decode array they have.
    pub fn defined(&self) -> bool {
        matches!(self.check, RasterCheck::Mixes(_))
    }

    /// Does the transform project each ink into its own channels and leave other channels empty?
    /// A duotone's projection is already proven. For other strict rasters, check the interleaved
    /// 8-bit samples and return `false` on cancellation.
    pub fn shows(&self, samples: &[u8]) -> bool {
        let (function, projection) = match &self.check {
            RasterCheck::Proven => return true,
            RasterCheck::Copies(function, projection) => (function, projection),
            RasterCheck::Mixes(_) => return false,
        };
        let n = self.plates.len();
        if !(1..=PROCESS.len()).contains(&n) {
            return false;
        }
        let mut seen = HashSet::new();
        samples.chunks_exact(n).enumerate().all(|(visited, px)| {
            if visited.is_multiple_of(SHOWN_CANCEL_EVERY) && vectorcraft_doc::cancel::is_cancelled() {
                return false;
            }
            let key = px.iter().fold(0u32, |k, &v| (k << 8) | u32::from(v));
            if seen.contains(&key) {
                return true;
            }
            if seen.len() < MAX_SHOWN_PIXELS {
                seen.insert(key);
            }
            let input: SmallVec<[f32; 4]> = px.iter().map(|&v| f32::from(v) / 255.0).collect();
            eval_cmyk(function, &input)
                .is_some_and(|out| out.iter().zip(projection).all(|(&v, input)| Some(v) == input.map_or(Some(0), |i| px.get(i).copied())))
        })
    }

    /// Does the alternate at each decoded pixel agree with its stored plate amounts?
    /// The amounts must come from the same samples. Returns `false` on cancellation.
    pub fn shows_mix(&self, samples: &DeviceNSamples<'_>, amounts: &[u8]) -> bool {
        let RasterCheck::Mixes(function) = &self.check else { return false };
        let equivalents: Vec<[f32; 4]> = self.plates.iter().map(|p| p.cmyk).collect();
        let n = equivalents.len();
        if !(2..=MAX_RASTER_INKS).contains(&n) {
            return false;
        }
        // Equal source samples have equal tints under the same Decode array.
        let mut seen: HashSet<&[u8]> = HashSet::new();
        let mut last = None;
        samples.pixels_with_tints().zip(amounts.chunks_exact(n)).enumerate().all(|(visited, ((px, tints), stored))| {
            if visited.is_multiple_of(SHOWN_CANCEL_EVERY) && vectorcraft_doc::cancel::is_cancelled() {
                return false;
            }
            if last == Some(px) {
                return true;
            }
            last = Some(px);
            if seen.contains(px) {
                return true;
            }
            if seen.len() < MAX_SHOWN_PIXELS {
                seen.insert(px);
            }
            let input: Tints = tints.collect();
            let stored: Tints = stored.iter().map(|&v| f32::from(v) / 255.0).collect();
            alternate_cmyk(function, &input).is_some_and(|shown| mixes_inks(&stored, &equivalents, shown))
        })
    }
}

/// The CMYK a tint transform gives `input`, in 8-bit steps; `None` as for [`alternate_cmyk`].
fn eval_cmyk(function: &Function, input: &[f32]) -> Option<[u8; 4]> {
    alternate_cmyk(function, input).map(|out| out.map(|v| (v * 255.0).round() as u8))
}

/// The CMYK (0..1) a tint transform gives `input`; `None` when it gives other than four components
/// or one that isn't a number.
fn alternate_cmyk(function: &Function, input: &[f32]) -> Option<[f32; 4]> {
    let out = function.eval(input.iter().copied().collect())?;
    let out: [f32; 4] = out.as_slice().try_into().ok()?;
    out.iter().all(|v| v.is_finite()).then(|| out.map(|v| v.clamp(0.0, 1.0)))
}

/// Are the process inks `a` and `b` the same within half an 8-bit step?
fn same_inks(a: [f32; 4], b: [f32; 4]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 0.5 / 255.0)
}

/// Can a mixed raster have a plate named `name`, a colorant of its space? Not `None`, which paints
/// nothing, nor `All`, which prints on every plate.
fn plate_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_NAME && name != "None" && name != "All"
}

/// Does `dict` give `key` as a direct array of exactly `count` intervals `0 1`, as the two-ink
/// proof requires of a tint transform's Domain and Range?
fn unit_intervals(dict: &Dict<'_>, key: &[u8], count: usize) -> bool {
    let Some(MaybeRef::NotRef(array)) = dict.get_raw::<Array<'_>>(key) else { return false };
    let mut expected = [0.0, 1.0].into_iter().cycle();
    let mut n = 0;
    for item in items(&array) {
        n += 1;
        if n > count * 2 || !matches!(item, MaybeRef::NotRef(Object::Number(v)) if Some(v.as_f64()) == expected.next()) {
            return false;
        }
    }
    n == count * 2
}

/// Is `program` a calculator function of `inputs` inputs written only with the operators the
/// two-ink proof reads (`dup`, `exch`, `roll` and whole numbers), within its token and stack
/// limits (numbers count as tokens, as there), leaving four values? Whitespace separates the
/// tokens; comments, nested procedures and any other operator are refused.
fn projection_program(program: &[u8], inputs: usize) -> bool {
    let Ok(text) = std::str::from_utf8(program) else { return false };
    let Some(body) = text.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\0').strip_prefix('{').and_then(|t| t.strip_suffix('}')) else {
        return false;
    };
    let mut depth = inputs;
    let mut ops = 0;
    for token in body.split(|c: char| c.is_ascii_whitespace() || c == '\0').filter(|t| !t.is_empty()) {
        ops += 1;
        let next = match token {
            "dup" => depth.checked_add(1),
            "exch" => depth.checked_sub(2).map(|_| depth),
            "roll" => depth.checked_sub(2),
            literal => {
                // Whole numbers that an f32 holds exactly, as the proof admits.
                let whole = literal.strip_prefix(['-', '+']).unwrap_or(literal);
                let exact = !whole.is_empty()
                    && whole.bytes().all(|b| b.is_ascii_digit())
                    && literal.parse::<i32>().is_ok_and(|v| v.unsigned_abs() <= 1 << 24);
                exact.then_some(depth + 1)
            }
        };
        match next {
            Some(d) if d <= MAX_PROJECTION_STACK && ops <= MAX_PROJECTION_TOKENS => depth = d,
            _ => return false,
        }
    }
    depth == 4
}

fn round3(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

/// A colour in its own model; an ink links to its spot swatch at a tint.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Native {
    pub color: Color,
    pub link: Option<(String, f32)>,
}

impl Native {
    pub(crate) fn plain(color: Color) -> Self {
        Self { color, link: None }
    }

    pub fn paint(self) -> Paint {
        match self.link {
            Some((name, tint)) => Paint::Solid { color: self.color, swatch: Some(name), tint },
            None => Paint::solid(self.color),
        }
    }
}

/// What a Separation or DeviceN colorant is.
#[derive(Clone, Copy, Debug)]
enum Colorant {
    /// A spot ink (index into `Colors::inks`).
    Ink(usize),
    /// A process plate (CMYK channel).
    Process(usize),
    /// Every plate (Registration).
    All,
    /// Paints nothing.
    None,
    /// An ink whose colour can't be told (its alternate space isn't one we model).
    Unknown,
}

/// What the file has for an RGB color of its art.
#[derive(Clone, Copy, Debug, PartialEq)]
enum FileRgb {
    /// These numbers, which the color came in with: in DeviceRGB, of the inks, and in `ICCBased` RGB
    /// under [`Colors::uncalibrated_rgb`].
    Own([f32; 3]),
    /// These numbers, which went through an ICC profile into sRGB.
    Profiled([f32; 3]),
    /// Numbers that went into sRGB another way.
    Srgb,
}

impl FileRgb {
    /// What tells it from another one.
    fn bits(self) -> (u8, [u32; 3]) {
        match self {
            Self::Own(rgb) => (0, rgb.map(f32::to_bits)),
            Self::Profiled(rgb) => (1, rgb.map(f32::to_bits)),
            Self::Srgb => (2, [0; 3]),
        }
    }
}

/// The most [`f32::EPSILON`]s a number is raised by to tell a color from a different one that comes in
/// with the same numbers ([`Colors::rgb_apart`]).
const MAX_APART: u16 = 64;
/// The most different colors with the same numbers that are told apart ([`moved`]).
const MAX_ALIKE: u16 = 4096;

/// The RGB numbers `rgb`, of three decimals, raised in the `n`th way: as they are for 0, then each of
/// them by up to [`MAX_APART`] steps, in every combination. `None` past the last one and past
/// [`MAX_ALIKE`]. One is never lowered: 0.7, halfway between two 8-bit values, would round to the
/// lower one. A full one stays as it is.
fn moved(rgb: [f32; 3], n: u16) -> Option<[f32; 3]> {
    let (mut moved, mut left) = (rgb, n);
    for v in moved.iter_mut().filter(|v| **v < 1.0) {
        *v += f32::from(left % (MAX_APART + 1)) * f32::EPSILON;
        left /= MAX_APART + 1;
    }
    (left == 0 && n < MAX_ALIKE).then_some(moved)
}

/// The different colors of a file that come in with the same numbers.
#[derive(Clone, Debug, Default, PartialEq)]
struct Alike {
    /// The numbers each of them after the first has ([`FileRgb::bits`]).
    given: HashMap<(u8, [u32; 3]), [f32; 3]>,
    /// Those of them in an ICC profile, by their numbers there, and the ones each has.
    profiled: Vec<([f32; 3], [f32; 3])>,
    /// The first way to raise the numbers ([`moved`]) that isn't used.
    next: u16,
}

impl Alike {
    /// For the colors that come in as `rgb` beside the first one, which the file has as `first` and
    /// which keeps those numbers.
    fn beside(rgb: [f32; 3], first: FileRgb) -> Self {
        let profiled = if let FileRgb::Profiled(own) = first { vec![(own, rgb)] } else { vec![] };
        Self { given: HashMap::new(), profiled, next: 1 }
    }

    /// The numbers of the color whose numbers in an ICC profile are the nearest to `own`.
    fn nearest(&self, own: [f32; 3]) -> Option<[f32; 3]> {
        let off = |of: &[f32; 3]| of.iter().zip(own).map(|(a, b)| (a - b) * (a - b)).sum::<f32>();
        self.profiled.iter().min_by(|(a, _), (b, _)| off(a).total_cmp(&off(b))).map(|(_, rgb)| *rgb)
    }
}

/// The most an opacity of three decimals is off the line between two others when it was rounded from
/// one on it: half a thousandth for each side, and room for the arithmetic.
const OPACITY_SLACK: f32 = 0.0011;

/// `stops`, in order, without those that change nothing: ones of the same color as the stops around
/// them, whose opacity is on the line between those. Every stop dropped since the last one kept is
/// checked against the line to the next, so a curve and a hard change of opacity keep theirs.
fn without_idle_stops(stops: Vec<GradientStop>) -> Vec<GradientStop> {
    let like = |a: &GradientStop, b: &GradientStop| GradientStop { offset: b.offset, opacity: b.opacity, ..a.clone() } == *b;
    let any = (f32::NEG_INFINITY, f32::INFINITY);
    // The slopes a line from the last stop kept may have to pass the stops dropped since.
    let mut slopes = any;
    let mut kept: Vec<GradientStop> = Vec::with_capacity(stops.len());
    for (k, stop) in stops.iter().enumerate() {
        if let (Some(a), Some(b)) = (kept.last(), stops.get(k + 1))
            && like(a, stop)
            && like(stop, b)
        {
            let run = |to: &GradientStop| (to.offset - a.offset).max(1e-9);
            let rise = stop.opacity - a.opacity;
            slopes.0 = slopes.0.max((rise - OPACITY_SLACK) / run(stop));
            slopes.1 = slopes.1.min((rise + OPACITY_SLACK) / run(stop));
            if (slopes.0..=slopes.1).contains(&((b.opacity - a.opacity) / run(b))) {
                continue;
            }
        }
        kept.push(stop.clone());
        slopes = any;
    }
    kept
}

/// The RGB numbers `a` and `b` mixed at `t` as they are, in the space they are in: [`Color::lerp`]
/// takes them for ones in the active profile.
fn mix_numbers(a: &Color, b: &Color, t: f32) -> Color {
    let (Color::Rgb { r, g, b: blue }, Color::Rgb { r: r2, g: g2, b: blue2 }) = (*a, *b) else { return *a };
    let mix = |x: f32, y: f32| x + (y - x) * t;
    Color::rgb(mix(r, r2), mix(g, g2), mix(blue, blue2))
}

/// The numbers a file gives its RGB colors, by those the import gives them. Of two different colors
/// that come in with the same numbers, one is moved by less than any output shows, when the numbers
/// are used ([`Colors::rgb_apart`]). White and black aren't: they are the same in every RGB space.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RgbNumbers {
    file: HashMap<[u32; 3], FileRgb>,
    /// The numbers the moved colors came in with, by those they are moved to.
    moved: HashMap<[u32; 3], [f32; 3]>,
    /// The colors told apart, by the numbers they came in with, while the file is read.
    alike: HashMap<[u32; 3], Alike>,
    /// The one profile of the file's `ICCBased` RGB spaces, when it was looked for.
    profile: Option<IccDigest>,
}

impl RgbNumbers {
    /// The numbers the file gives the RGB color `color` of its art, in a document of the profile
    /// `profile`: those `color` came in with or, for a color in that same profile, its own. `None`:
    /// `color` is in sRGB numbers.
    pub fn of(&self, color: &Color, profile: Option<IccDigest>) -> Option<Color> {
        match self.get(color)? {
            FileRgb::Own([r, g, b]) => Some(Color::rgb(r, g, b)),
            FileRgb::Profiled([r, g, b]) if profile.is_some() && profile == self.profile => Some(Color::rgb(r, g, b)),
            FileRgb::Profiled(_) | FileRgb::Srgb => None,
        }
    }

    /// Whether some color was moved to tell it from another one.
    pub fn any_moved(&self) -> bool {
        !self.moved.is_empty()
    }

    /// `color` with the numbers it came in with, those of another color of the file too when it was
    /// moved.
    pub fn moved_back(&self, color: &Color) -> Color {
        let Color::Rgb { r, g, b } = *color else { return *color };
        self.moved.get(&[r, g, b].map(f32::to_bits)).map_or(*color, |&[r, g, b]| Color::rgb(r, g, b))
    }

    /// [`Self::moved_back`] for the colors of `node` and its subtree, the art of opacity masks
    /// included: art that isn't put in a profile has equal colors where they came in equal, and its
    /// gradients no stop that changes nothing between two others of its color.
    pub fn move_back(&self, node: &mut Node) {
        if self.any_moved() {
            map_node_paints(node, &mut |paint| {
                let Paint::Gradient(g) = paint else { return None };
                let mut stops = g.gradient.stops.clone();
                stops.iter_mut().for_each(|s| s.color = self.moved_back(&s.color));
                if stops == g.gradient.stops {
                    return None;
                }
                let mut g = g.clone();
                g.gradient.stops = without_idle_stops(stops);
                Some(Paint::Gradient(g))
            });
            map_node_colors(node, &mut |color, _| self.moved_back(color));
            self.move_masks_back(node);
        }
    }

    /// [`Self::move_back`] for the art of the opacity masks of `node` and its subtree.
    fn move_masks_back(&self, node: &mut Node) {
        if let Some(mask) = node.extras_if_any().and_then(|e| e.mask.as_mut()) {
            self.move_back(Arc::make_mut(&mut mask.art));
        }
        for child in node.children_mut().into_iter().flatten() {
            self.move_masks_back(Arc::make_mut(child));
        }
    }

    fn get(&self, color: &Color) -> Option<FileRgb> {
        let Color::Rgb { r, g, b } = *color else { return None };
        self.file.get(&[r, g, b].map(f32::to_bits)).copied()
    }

    /// Note that the file has `file` for `color` → the color it comes in as: when a different one
    /// has its numbers and `apart` is set, ones near them ([`Self::told_apart`]). A color left with the
    /// numbers of a different one has the file's own numbers when either does.
    fn note(&mut self, color: Color, file: FileRgb, apart: bool) -> Color {
        let Color::Rgb { r, g, b } = color else { return color };
        let rgb = [r, g, b];
        if apart && rgb != [0.0; 3] {
            let [r, g, b] = self.told_apart(rgb, file);
            return Color::rgb(r, g, b);
        }
        let known = self.file.entry(rgb.map(f32::to_bits)).or_insert(file);
        if matches!(file, FileRgb::Own(_)) {
            *known = file;
        }
        color
    }

    /// The numbers for the color that the file has as `file` and that comes in as `rgb`: those it has
    /// already, or the first ones near `rgb` ([`moved`]) that no different color has. When there are no
    /// more, a color in an ICC profile takes those of the nearest one there. Another color takes `rgb`,
    /// and one in a profile that has them is then read from sRGB, or as the file's own numbers.
    fn told_apart(&mut self, rgb: [f32; 3], file: FileRgb) -> [f32; 3] {
        let key = rgb.map(f32::to_bits);
        let first = *self.file.entry(key).or_insert(file);
        if first == file {
            return rgb;
        }
        let alike = self.alike.entry(key).or_insert_with(|| Alike::beside(rgb, first));
        if let Some(known) = alike.given.get(&file.bits()) {
            return *known;
        }
        while let Some(near) = moved(rgb, alike.next) {
            let bits = near.map(f32::to_bits);
            let free = *self.file.entry(bits).or_insert(file) == file;
            alike.next += 1;
            if free {
                self.moved.insert(bits, rgb);
                if let FileRgb::Profiled(own) = file {
                    alike.profiled.push((own, near));
                }
                alike.given.insert(file.bits(), near);
                return near;
            }
        }
        let taken = match file {
            FileRgb::Profiled(own) => alike.nearest(own).unwrap_or(rgb),
            FileRgb::Own(_) | FileRgb::Srgb => {
                if matches!((first, file), (FileRgb::Profiled(_), _) | (_, FileRgb::Own(_))) {
                    self.file.insert(key, file);
                    // No color in a profile has them any more.
                    alike.profiled.retain(|(_, near)| *near != rgb);
                    alike.given.retain(|_, near| *near != rgb);
                }
                rgb
            }
        };
        alike.given.insert(file.bits(), taken);
        taken
    }
}

/// The tints of a Separation or DeviceN color, one per colorant ([`Colors::ink_tints`]).
pub(crate) type Tints = SmallVec<[f32; 4]>;

/// A Separation or DeviceN colour space of the file.
struct InkSpace {
    /// `Debug` text of its tint transform: how a colour's space is matched to it.
    key: String,
    device_n: bool,
    names: Vec<String>,
    colorants: Vec<Colorant>,
    /// Its alternate space is DeviceRGB.
    device_rgb: bool,
}

impl InkSpace {
    /// Whether its colorants are process plates, with or without ones that paint nothing.
    fn is_process(&self) -> bool {
        self.colorants.iter().any(|c| matches!(c, Colorant::Process(_)))
            && self.colorants.iter().all(|c| matches!(c, Colorant::Process(_) | Colorant::None))
    }
}

struct Ink {
    /// The colorant name in the file.
    source: String,
    /// The swatch name (made unique against the document's swatches and other imported inks).
    name: String,
    /// The colour at 100 %.
    color: Color,
    used: bool,
}

/// How a colour space's components map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Space {
    Gray,
    Rgb,
    /// An `ICCBased` RGB space whose numbers are taken as they are (see `Colors::uncalibrated_rgb`).
    IccRgb,
    Cmyk,
    /// A Separation or DeviceN space (index into `Colors::spaces`).
    Inks(usize),
    /// An `ICCBased` RGB space whose colors go through its profile into sRGB.
    Profiled,
    /// Anything else: RGB through the interpreter.
    Other,
}

/// The alternate space of an ink, for its colour at 100 %.
#[derive(Clone, Copy)]
enum Alt {
    Gray,
    Rgb,
    Cmyk,
    Lab,
}

/// The import's colour mapping, with the inks found and the colour models used.
pub(crate) struct Colors<'p> {
    pdf: &'p Pdf,
    /// Swatch names the document already has.
    taken: Vec<String>,
    scanned: bool,
    /// Spot declarations in files eligible for native mixed rasters, checked on demand.
    raster_ink_sources: Option<Option<RasterInkSources<'p>>>,
    spaces: Vec<InkSpace>,
    /// The colorant names of the spaces that have the kind, colorant count and tint transform of a
    /// space of other inks ([`Colors::tied`]; found once).
    tied: Option<HashSet<Vec<String>>>,
    inks: Vec<Ink>,
    /// Process colours painted in CMYK and in RGB (or anything converted to it).
    cmyk: usize,
    rgb: usize,
    /// A DeviceN colour mixed several inks (imported as RGB).
    pub mixed: bool,
    /// The ink tints of a gradient change between its stops in a way no stop there holds, though
    /// its color doesn't show it, or the tints of a function-based shading change across the
    /// gradient's geometry.
    pub lost_tints: bool,
    /// RGB colours in an `ICCBased` space keep their numbers instead of going through the profile:
    /// on for an editor's own document (`.ai`), so its art keeps the RGB numbers the file has; off
    /// for PDFs, whose profiles stand.
    pub uncalibrated_rgb: bool,
    /// Different RGB colors of the file come in with different numbers, so that each one's own are
    /// known ([`RgbNumbers`]): on for art whose colors can be put in a document's profile. Type in
    /// two such colors comes in as two runs.
    pub rgb_apart: bool,
    /// Some color went through its space into sRGB ([`Colors::interpreted`]).
    srgb: bool,
    /// The numbers the file gives the RGB colors of the art.
    rgb_numbers: RgbNumbers,
    /// Some colour was painted in an `ICCBased` CMYK space (the document may take its profile,
    /// [`crate::import_profile`]).
    pub icc_cmyk: bool,
    /// The 0-based pages that are imported (`None`: all of them), which decide whether the document
    /// takes that profile.
    pub picked: Option<Vec<usize>>,
    /// The art of layers that are off is imported too.
    pub all_layers: bool,
    /// The color settings with that profile ([`crate::import_profile::cmyk_settings`]; read once).
    cmyk_settings: Option<Option<Arc<Cms>>>,
}

/// `v`'s `Debug` text, or `None` past [`DEBUG_LIMIT`] (formatting stops there).
fn debug_text(v: &impl Debug) -> Option<String> {
    struct Capped(String);
    impl fmt::Write for Capped {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            if self.0.len() + s.len() > DEBUG_LIMIT {
                return Err(fmt::Error);
            }
            self.0.push_str(s);
            Ok(())
        }
    }
    let mut w = Capped(String::new());
    write!(w, "{v:?}").ok()?;
    Some(w.0)
}

/// A colour's `Debug` text (`Color { color_space: …, components: [..], opacity: .. }`) split into
/// its space's text and its components.
pub(crate) fn split_color(t: &str) -> Option<(&str, Vec<f32>)> {
    let start = t.find("color_space: ")? + "color_space: ".len();
    let at = t.rfind(", components: [")?;
    let space = t.get(start..at)?;
    let rest = t.get(at + ", components: [".len()..)?;
    let list = rest.get(..rest.find(']')?)?;
    let comps = list.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::parse::<f32>).collect::<Result<Vec<_>, _>>().ok()?;
    comps.iter().all(|c| c.is_finite()).then_some((space, comps))
}

/// The kind of the space a `ColorSpace(…)` `Debug` text names (`ICCBased`), and the rest of its text.
fn space_kind(text: &str) -> (&str, &str) {
    let inner = text.strip_prefix("ColorSpace(").unwrap_or(text);
    (inner.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default(), inner)
}

/// Whether `c` is in an `ICCBased` CMYK space, as [`Colors::space_of`] tells them.
pub(crate) fn paints_icc_cmyk(c: &craft::pdf::interpret::color::Color) -> bool {
    icc_cmyk(c).is_some()
}

/// The components of `c` in an `ICCBased` CMYK space.
fn icc_cmyk(c: &craft::pdf::interpret::color::Color) -> Option<[f32; 4]> {
    let text = debug_text(c)?;
    let (_, comps) = split_color(&text).filter(|(space, _)| space_kind(space).0 == "ICCBased")?;
    comps.try_into().ok()
}

/// The backdrop color `c` of a soft mask, its CMYK as that of the mask's art ([`Colors::native`]):
/// full black ink is black. It isn't a color the page paints with ([`Colors::count`]).
pub(crate) fn backdrop_color(c: &craft::pdf::interpret::color::Color) -> Color {
    let [r, g, b, _] = c.to_rgba().components();
    icc_cmyk(c).map_or_else(
        || Color::rgb(round3(r), round3(g), round3(b)),
        |ink| {
            let [c, m, y, k] = ink.map(|v| round3(v.clamp(0.0, 1.0)));
            Color::cmyk(c, m, y, k)
        },
    )
}

/// Whether `cs` is an `ICCBased` CMYK space.
pub(crate) fn is_icc_cmyk(cs: &ColorSpace) -> bool {
    cs.components() == 4 && debug_text(cs).is_some_and(|t| space_kind(&t).0 == "ICCBased")
}

/// Runs `weigh`, which reads the luminance of the colors of soft mask art, with the color settings
/// `inks` that [`Colors::mask_inks`] gives for the art.
pub(crate) fn weighing<R>(inks: Option<Arc<Cms>>, weigh: impl FnOnce() -> R) -> R {
    match inks {
        // The settings noted for the inks are the ones in force, not these made from them.
        Some(inks) => watch_inks(|| cms::with_active(inks, weigh)).0,
        None => weigh(),
    }
}

impl<'p> Colors<'p> {
    pub fn new(pdf: &'p Pdf, taken: Vec<String>) -> Self {
        Self {
            pdf,
            taken,
            scanned: false,
            raster_ink_sources: None,
            spaces: vec![],
            tied: None,
            inks: vec![],
            cmyk: 0,
            rgb: 0,
            mixed: false,
            lost_tints: false,
            uncalibrated_rgb: false,
            rgb_apart: false,
            srgb: false,
            rgb_numbers: RgbNumbers::default(),
            icc_cmyk: false,
            picked: None,
            all_layers: false,
            cmyk_settings: None,
        }
    }

    /// The color settings that weigh the inks of the soft mask art `art` ([`weighing`]), whose images are
    /// among `images`: those with the profile of the file that the document takes. `None` when the
    /// settings in force weigh them, which are noted ([`watch_inks`]), and when `art` holds no inks.
    pub fn mask_inks(&mut self, art: &Node, images: &HashMap<String, ImageBlob>) -> Option<Arc<Cms>> {
        let mut inks = false;
        node_colors(art, &mut |c, _| inks |= matches!(c, Color::Cmyk { .. }));
        art.walk(&mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                inks = inks || images.get(&im.key).is_some_and(ImageBlob::is_cmyk);
            }
        });
        if !inks {
            return None;
        }
        let (pdf, pages, all_layers, painted) = (self.pdf, self.picked.as_deref(), self.all_layers, self.icc_cmyk);
        let own = self.cmyk_settings.get_or_insert_with(|| crate::import_profile::cmyk_settings(pdf, pages, all_layers, painted)).clone();
        if own.is_none() {
            cmyk_source(None);
        }
        own
    }

    fn swatch_name_taken(&self, name: &str) -> bool {
        self.taken.iter().any(|taken| taken == name) || self.inks.iter().any(|ink| ink.name == name)
    }

    pub fn take_pattern_name(&mut self, start: usize) -> String {
        let name = (start..).map(|i| format!("Pattern {i}")).find(|name| !self.swatch_name_taken(name)).unwrap_or_default();
        self.taken.push(name.clone());
        name
    }

    /// A solid color in its own model, else its RGB. `inks`: the colorant names of the space the
    /// page's walk found it painted in ([`Colors::space_of`]).
    pub fn solid(&mut self, c: &craft::pdf::interpret::color::Color, inks: Option<&[String]>) -> Native {
        let mapped = debug_text(c).and_then(|t| {
            let (space, comps) = split_color(&t)?;
            let space = self.space_of(space, comps.len(), inks);
            Some((space, comps))
        });
        let (space, comps) = mapped.unwrap_or((Space::Other, vec![]));
        self.count(space);
        self.native(space, &comps).unwrap_or_else(|| {
            let [r, g, b, _] = c.to_rgba().components();
            Native::plain(self.interpreted(space, &comps, [r, g, b]))
        })
    }

    /// The color of the RGB numbers `rgb` that the interpreter gives for a color of `space`, noted as
    /// the space's own numbers or as sRGB ones. `comps`: its components, none when they aren't known.
    pub fn interpreted(&mut self, space: Space, comps: &[f32], rgb: [f32; 3]) -> Color {
        let rgb = rgb.map(round3);
        let own = match space {
            Space::Rgb => true,
            Space::Inks(i) => self.spaces.get(i).is_some_and(|s| s.device_rgb),
            Space::Gray | Space::IccRgb | Space::Cmyk | Space::Profiled | Space::Other => false,
        };
        self.srgb |= !own;
        let file = match (space, comps) {
            _ if own => FileRgb::Own(rgb),
            (Space::Profiled, &[r, g, b]) => FileRgb::Profiled([r, g, b].map(|v| round3(v.clamp(0.0, 1.0)))),
            _ => FileRgb::Srgb,
        };
        let [r, g, b] = rgb;
        self.rgb_numbers.note(Color::rgb(r, g, b), file, self.rgb_apart)
    }

    /// The components `comps` of a color of `space` in an ICC profile, when each color keeps its own
    /// ([`Self::rgb_apart`]); empty for another space, and when it doesn't.
    pub fn profiled_numbers(&self, space: Space, comps: &[f32]) -> Tints {
        if !self.rgb_apart || space != Space::Profiled {
            return Tints::new();
        }
        comps.iter().map(|v| v.clamp(0.0, 1.0)).collect()
    }

    /// The RGB color `color` with the file's own numbers, as it comes in; another color as it is.
    fn own_rgb(&mut self, color: Color) -> Color {
        let Color::Rgb { r, g, b } = color else { return color };
        self.rgb_numbers.note(color, FileRgb::Own([r, g, b]), self.rgb_apart)
    }

    /// Note the RGB colors of the stops in `stops` that the gradient `of` doesn't have, mixed from the
    /// colors of its own: their numbers in the file are mixed from those of its stops.
    pub fn note_mixed(&mut self, of: &Gradient, stops: &mut [GradientStop]) {
        let mut file = of.clone();
        let (mut known, mut profiled) = (true, false);
        for stop in &mut file.stops {
            let numbers = self.rgb_numbers.get(&stop.color);
            profiled |= matches!(numbers, Some(FileRgb::Profiled(_)));
            match numbers {
                Some(FileRgb::Own([r, g, b]) | FileRgb::Profiled([r, g, b])) => stop.color = Color::rgb(r, g, b),
                Some(FileRgb::Srgb) | None => known = false,
            }
        }
        for stop in stops {
            let own = of.stops.iter().any(|s| s.offset == stop.offset && s.color == stop.color);
            if own || !matches!(stop.color, Color::Rgb { .. }) {
                continue;
            }
            let mixed = match file.sample_with(stop.offset, mix_numbers).0 {
                Color::Rgb { r, g, b } if known && profiled => FileRgb::Profiled([r, g, b]),
                Color::Rgb { r, g, b } if known => FileRgb::Own([r, g, b]),
                _ => FileRgb::Srgb,
            };
            stop.color = self.rgb_numbers.note(stop.color, mixed, self.rgb_apart);
        }
    }

    /// When some of the art's colors came in as sRGB numbers, those the file gives its RGB colors
    /// ([`crate::ImportReport::srgb_but`]). `profile` finds the one of its `ICCBased` RGB spaces.
    pub fn srgb_but(&mut self, profile: impl FnOnce() -> Option<IccDigest>) -> Option<RgbNumbers> {
        if !self.srgb {
            return None;
        }
        let mut numbers = std::mem::take(&mut self.rgb_numbers);
        numbers.alike.clear();
        if numbers.file.values().any(|file| matches!(file, FileRgb::Profiled(_))) {
            numbers.profile = profile();
        }
        Some(numbers)
    }

    /// The space shading colors are in, for [`Colors::native`]; `n`: its component count. `inks`
    /// as for [`Colors::solid`].
    pub fn shading_space(&mut self, cs: &ColorSpace, n: usize, inks: Option<&[String]>) -> Space {
        let space = self.find_space(cs, n, inks);
        self.count(space);
        space
    }

    /// [`Colors::shading_space`], without noting a color painted in it ([`Colors::count`]).
    pub fn find_space(&mut self, cs: &ColorSpace, n: usize, inks: Option<&[String]>) -> Space {
        debug_text(cs).map_or(Space::Other, |t| self.space_of(&t, n, inks))
    }

    /// Note a colour painted in `space` (the document's colour mode follows the majority). A space of
    /// process plates alone is CMYK; one with any other ink counts as neither.
    pub fn count(&mut self, space: Space) {
        match space {
            Space::Cmyk => self.cmyk += 1,
            Space::Inks(i) if self.spaces.get(i).is_some_and(InkSpace::is_process) => self.cmyk += 1,
            Space::Rgb | Space::IccRgb | Space::Profiled | Space::Other => self.rgb += 1,
            Space::Gray | Space::Inks(_) => {}
        }
    }

    /// The colours noted in CMYK and in RGB so far ([`Colors::count`]), for [`Colors::restore_counts`].
    pub fn counts(&self) -> (usize, usize) {
        (self.cmyk, self.rgb)
    }

    /// Leave out the colours noted since [`Colors::counts`] gave `counts`.
    pub fn restore_counts(&mut self, counts: (usize, usize)) {
        (self.cmyk, self.rgb) = counts;
    }

    /// The document opens in CMYK when more process colours were CMYK than RGB.
    pub fn cmyk_document(&self) -> bool {
        self.cmyk > self.rgb
    }

    /// Spot swatches for the inks used.
    pub fn swatches(&self) -> impl Iterator<Item = Swatch> + '_ {
        self.inks.iter().filter(|i| i.used).map(|i| Swatch { name: i.name.clone(), paint: Paint::solid(i.color), global: true, spot: true })
    }

    /// The space a `ColorSpace(…)` `Debug` text names, with `n` components. `inks`: the colorant
    /// names of the space the page's walk found the color painted in; of the spaces whose tint
    /// transform matches, the one with these names is taken.
    pub(crate) fn space_of(&mut self, text: &str, n: usize, inks: Option<&[String]>) -> Space {
        let (kind, inner) = space_kind(text);
        match (kind, n) {
            ("DeviceGray" | "ICCBased", 1) => Space::Gray,
            ("DeviceRgb", 3) => Space::Rgb,
            ("ICCBased", 3) => {
                if self.uncalibrated_rgb {
                    Space::IccRgb
                } else {
                    Space::Profiled
                }
            }
            // Its palette's colors are DeviceRGB ones.
            ("Indexed", 1) if inner.contains("base: ColorSpace(DeviceRgb") => Space::Rgb,
            ("ICCBased", 4) => {
                self.icc_cmyk = true;
                Space::Cmyk
            }
            ("DeviceCmyk", 4) => Space::Cmyk,
            ("Separation", 1) | ("DeviceN", _) => {
                self.scan();
                let device_n = kind == "DeviceN";
                let like = |s: &InkSpace| s.device_n == device_n && s.colorants.len() == n && inner.contains(&s.key);
                if let Some(i) = inks.and_then(|names| self.spaces.iter().position(|s| like(s) && s.names == names)) {
                    return Space::Inks(i);
                }
                let mut found = self.spaces.iter().enumerate().filter(|(_, s)| like(s));
                match found.next() {
                    // Spaces of other inks with the same alternate and tint transform look the
                    // same here: without names from the walk, which inks this color uses can't be
                    // told.
                    Some((i, first)) if found.all(|(_, s)| s.names == first.names) => Space::Inks(i),
                    // Its RGB is the tint transform's, in the alternate space.
                    _ if inner.contains("alternate_space: ColorSpace(DeviceRgb") => Space::Rgb,
                    _ => Space::Other,
                }
            }
            _ => Space::Other,
        }
    }

    /// The space of colour space array `a` (`[/Separation name alt tint]` or `[/DeviceN …]`, such
    /// as an image's) among the file's: matched by its kind, its colorant names and its tint
    /// transform, not by the page's walk. `None` for another array.
    pub fn array_space(&mut self, a: &Array<'_>) -> Option<Space> {
        self.scan();
        let mut it = a.flex_iter();
        let (device_n, names) = ink_names(&mut it)?;
        it.next::<Object<'_>>()?;
        let key = debug_text(&Function::new(&it.next::<Object<'_>>()?)?)?;
        self.spaces.iter().position(|s| s.device_n == device_n && s.names == names && s.key == key).map(Space::Inks)
    }

    /// Check color overrides and look for conflicting definitions without constructing any tint
    /// functions. Transfer is not reported per draw, so check the whole file once.
    fn scan_raster_ink_sources(&mut self) {
        if self.raster_ink_sources.is_none() {
            self.raster_ink_sources = Some(raster_ink_sources(self.pdf));
        }
    }

    /// The plates of DeviceN space `a` of inks `names` in source order, and the spots to mark used
    /// once the raster is stored: a process plate and a spot ink whose tint transform is proven to
    /// copy each into channels of its own, or three or more inks of which at least one is a spot,
    /// whose transform does the same at every pixel ([`RasterInks::shows`]).
    pub fn mixed_raster_inks(&mut self, a: &Array<'_>, names: &[String]) -> Option<RasterInks> {
        // raw_data borrows the backing bytes only when there is no decryption to do.
        if self.pdf.is_encrypted() || a.data().len() > MAX_RASTER_SPACE_BYTES {
            return None;
        }
        if names.len() > 2 {
            return self.projected_raster_inks(a, names);
        }
        let [first, second] = names else { return None };
        if first == second || !names.iter().all(|n| plate_name(n)) {
            return None;
        }
        let process = [first, second].map(|n| PROCESS.iter().position(|p| *p == n.as_str()));
        let (process_input, channel) = match process {
            [Some(ch), None] => (0, ch),
            [None, Some(ch)] => (1, ch),
            _ => return None,
        };
        let spot_input = 1 - process_input;
        let source = &names[spot_input];
        if !self.raster_ink_agrees(source, a) {
            return None;
        }
        let (tint, program) = raster_tint(a, 2)?;
        let Object::Stream(function) = &tint else { return None };
        let projection = Function::unit_2_to_4_projection(function.dict(), program)?;
        if projection[channel] != Some(process_input)
            || projection.iter().enumerate().any(|(ch, input)| ch != channel && *input == Some(process_input))
            || !projection.contains(&Some(spot_input))
        {
            return None;
        }
        let spot_cmyk = projection.map(|input| if input == Some(spot_input) { 1.0 } else { 0.0 });
        let [c, m, y, k] = spot_cmyk;
        let color = Color::cmyk(c, m, y, k);
        let name = self.raster_spot_name(source, color, &[])?;
        let mut process_cmyk = [0.0; 4];
        process_cmyk[channel] = 1.0;
        let plates = (0..2)
            .map(|i| {
                let (name, cmyk) = if i == spot_input { (name.clone(), spot_cmyk) } else { (names[i].clone(), process_cmyk) };
                InkPlate { name, cmyk, data: Vec::new() }
            })
            .collect();
        Some(RasterInks { plates, spots: vec![(source.clone(), name, color)], check: RasterCheck::Proven })
    }

    /// [`Colors::mixed_raster_inks`] for three or four inks (each needs a process channel of its
    /// own): process plates and spot inks in any order, at least one a spot. The tint transform
    /// (a small Type 4 function into DeviceCMYK) shows no ink as no color and each ink alone, at
    /// 100 %, in channels that no other ink prints in, a process plate in its own channel only;
    /// a spot ink's channels make its color. The image's own pixels are checked later.
    fn projected_raster_inks(&mut self, a: &Array<'_>, names: &[String]) -> Option<RasterInks> {
        let mut unique = HashSet::new();
        if names.len() > PROCESS.len() || !names.iter().all(|n| plate_name(n) && unique.insert(n.as_str())) {
            return None;
        }
        let process: Vec<Option<usize>> = names.iter().map(|n| PROCESS.iter().position(|p| *p == n.as_str())).collect();
        for (source, _) in names.iter().zip(&process).filter(|(_, p)| p.is_none()) {
            if !self.raster_ink_agrees(source, a) {
                return None;
            }
        }
        let (tint, program) = raster_tint(a, names.len())?;
        let Object::Stream(stream) = &tint else { return None };
        let dict = stream.dict();
        if program.len() > MAX_PROJECTION_PROGRAM
            || dict.data().len() > MAX_PROJECTION_DICT
            || !unit_intervals(dict, b"Domain", names.len())
            || !unit_intervals(dict, b"Range", 4)
            || !projection_program(program, names.len())
        {
            return None;
        }
        let function = Function::new(&tint)?;
        if eval_cmyk(&function, &vec![0.0; names.len()])? != [0; 4] {
            return None;
        }
        let mut projection = [None; 4];
        for i in 0..names.len() {
            let mut alone = vec![0.0; names.len()];
            alone[i] = 1.0;
            for (channel, v) in eval_cmyk(&function, &alone)?.into_iter().enumerate() {
                match (v, projection[channel]) {
                    (0, _) => {}
                    (255, None) => projection[channel] = Some(i),
                    _ => return None,
                }
            }
        }
        let mut plates = Vec::with_capacity(names.len());
        let mut spots = Vec::new();
        // Names this raster's plates take: its process plates' and each spot ink's as it is
        // proposed, so that two spot inks never get the same one.
        let mut here: Vec<String> = names.iter().zip(&process).filter(|(_, p)| p.is_some()).map(|(n, _)| n.clone()).collect();
        for (i, (source, process)) in names.iter().zip(&process).enumerate() {
            let cmyk = projection.map(|input| if input == Some(i) { 1.0 } else { 0.0 });
            let name = match process {
                Some(channel) if projection.iter().enumerate().all(|(ch, input)| (*input == Some(i)) == (ch == *channel)) => source.clone(),
                Some(_) => return None,
                None if cmyk.contains(&1.0) => {
                    let [c, m, y, k] = cmyk;
                    let color = Color::cmyk(c, m, y, k);
                    let name = self.raster_spot_name(source, color, &here)?;
                    here.push(name.clone());
                    spots.push((source.clone(), name.clone(), color));
                    name
                }
                None => return None,
            };
            plates.push(InkPlate { name, cmyk, data: Vec::new() });
        }
        Some(RasterInks { plates, spots, check: RasterCheck::Copies(function, projection) })
    }

    /// The plates of DeviceN space `a` of inks `names` in source order, and its spots to mark used
    /// once the raster is stored, when the space's attributes define each spot ink as a Separation
    /// space of its own (`/Colorants`, ISO 32000-1 §8.6.6.5) and its alternate is DeviceCMYK. Each plate
    /// stands for the CMYK the tint transform (of any type, whatever filters it has) gives its ink
    /// alone at 100 %. `None`, too, when the transform shows color for no ink, shows a process ink
    /// as anything but itself, or gives a spot ink another CMYK color than the file defines it as.
    /// The image's own pixels are checked later ([`RasterInks::shows_mix`]).
    pub fn defined_raster_inks(&mut self, a: &Array<'_>, names: &[String]) -> Option<RasterInks> {
        let mut unique = HashSet::new();
        if !(2..=MAX_RASTER_INKS).contains(&names.len())
            || a.data().len() > MAX_RASTER_SPACE_BYTES
            || !names.iter().all(|n| plate_name(n) && unique.insert(n.as_str()))
        {
            return None;
        }
        let mut it = a.flex_iter();
        it.next::<Name<'_>>()?;
        let listed = it.next::<Array<'_>>()?;
        if items(&listed).count() != names.len() || listed.iter::<Name<'_>>().any(|n| std::str::from_utf8(n.as_ref()).is_err()) {
            return None;
        }
        // A separated image has no place for the profile of an ICC-based alternate.
        if it.next::<Name<'_>>()?.as_ref() != b"DeviceCMYK" {
            return None;
        }
        let function = Function::new(&it.next::<Object<'_>>()?)?;
        let defined = it.next::<Dict<'_>>()?.get::<Dict<'_>>(b"Colorants")?;
        let mut alone: Tints = names.iter().map(|_| 0.0).collect();
        if !same_inks(alternate_cmyk(&function, &alone)?, [0.0; 4]) {
            return None;
        }
        self.scan();
        let mut plates = Vec::with_capacity(names.len());
        let mut spots = Vec::new();
        // The names this raster's plates take, so that no two get the same one.
        let mut here: Vec<String> = names.iter().filter(|n| PROCESS.contains(&n.as_str())).cloned().collect();
        for (i, source) in names.iter().enumerate() {
            alone[i] = 1.0;
            let shown = alternate_cmyk(&function, &alone)?.map(round3);
            alone[i] = 0.0;
            if let Some(channel) = PROCESS.iter().position(|p| *p == source.as_str()) {
                let mut own = [0.0; 4];
                own[channel] = 1.0;
                if !same_inks(shown, own) {
                    return None;
                }
                plates.push(InkPlate { name: source.clone(), cmyk: own, data: Vec::new() });
                continue;
            }
            let separation = separation_color(&defined.get::<Array<'_>>(source.as_bytes())?, source)?;
            let ink = self.inks.iter().find(|ink| ink.source == *source);
            let color = ink.map_or(separation, |ink| ink.color);
            // A definition in another model shows the ink its own way; the plates keep the CMYK.
            let agrees = |color: Color| match color {
                Color::Cmyk { c, m, y, k } => same_inks([c, m, y, k], shown),
                _ => true,
            };
            if !agrees(separation) || !agrees(color) {
                return None;
            }
            let name = self.raster_spot_name(source, color, &here)?;
            here.push(name.clone());
            spots.push((source.clone(), name.clone(), color));
            plates.push(InkPlate { name, cmyk: shown, data: Vec::new() });
        }
        (!spots.is_empty()).then_some(RasterInks { plates, spots, check: RasterCheck::Mixes(function) })
    }

    /// Is the file's one definition of spot ink `source` the raster's space `a` (the same array, or
    /// the same colorants, alternate and tint transform object)?
    fn raster_ink_agrees(&mut self, source: &str, a: &Array<'_>) -> bool {
        self.scan_raster_ink_sources();
        let Some(Some(sources)) = self.raster_ink_sources.as_ref() else { return false };
        let Some(Some(definition)) = sources.get(source) else { return false };
        definition.array == *a
            || definition.signature.as_ref().is_some_and(|signature| {
                let actual = raster_ink_signature(a, |value| match value {
                    MaybeRef::NotRef(object) => Some(object.clone()),
                    MaybeRef::Ref(id) => self.pdf.xref().get::<Object<'_>>((*id).into()),
                });
                actual.as_ref() == Some(signature)
            })
    }

    /// The swatch name a raster's spot ink `source` of color `color` would get, proposed without
    /// reserving it (decoding and encoding can still fail), and other than the names `here` the
    /// raster's other plates take; `None` when the ink already has a swatch of another color, or
    /// one of those names.
    fn raster_spot_name(&self, source: &str, color: Color, here: &[String]) -> Option<String> {
        match self.inks.iter().find(|ink| ink.source == *source) {
            Some(ink) if ink.color == color && !here.contains(&ink.name) => Some(ink.name.clone()),
            Some(_) => None,
            None => Some(self.swatch_name_besides(source, here)),
        }
    }

    /// Reserve the swatch name `name` that [`Colors::raster_spot_name`] proposed for spot ink
    /// `source` of color `color`, and mark the ink used, once its raster is stored.
    pub fn mark_raster_ink(&mut self, source: &str, name: &str, color: Color) {
        match self.inks.iter().position(|ink| ink.source == source) {
            Some(i) => self.inks[i].used = true,
            None => self.inks.push(Ink { source: source.to_string(), name: name.to_string(), color, used: true }),
        }
    }

    /// Whether a space of inks `names` has the kind, colorant count and tint transform of a space
    /// of other inks. [`Colors::space_of`] tells such spaces apart only by the names from the
    /// page's walk.
    pub fn tied(&mut self, names: &[String]) -> bool {
        self.scan();
        let spaces = &self.spaces;
        let tied = self.tied.get_or_insert_with(|| {
            let mut first: HashMap<(bool, usize, &str), &Vec<String>> = HashMap::new();
            let mut tied = HashSet::new();
            for s in spaces {
                let f = *first.entry((s.device_n, s.colorants.len(), s.key.as_str())).or_insert(&s.names);
                if *f != s.names {
                    tied.extend([f.clone(), s.names.clone()]);
                }
            }
            tied
        });
        tied.contains(names)
    }

    /// Components `comps` of `space` in their own model; `None`: use their RGB.
    pub fn native(&mut self, space: Space, comps: &[f32]) -> Option<Native> {
        let c = |i: usize| round3(comps.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0));
        match space {
            Space::Gray => Some(Native::plain(Color::gray(round3(1.0 - c(0))))),
            Space::Cmyk => Some(Native::plain(Color::cmyk(c(0), c(1), c(2), c(3)))),
            Space::IccRgb => Some(Native::plain(self.own_rgb(Color::rgb(c(0), c(1), c(2))))),
            Space::Rgb | Space::Profiled | Space::Other => None,
            Space::Inks(i) => {
                let native = self.inks_color(i, comps)?;
                // An ink's color has the numbers of its alternate space, in art that loses its link too.
                Some(Native { color: self.own_rgb(native.color), ..native })
            }
        }
    }

    /// A Separation or DeviceN colour: process plates make a CMYK colour; one ink (or every
    /// plate) at a tint links to its swatch; several inks together can't, and import as RGB.
    fn inks_color(&mut self, space: usize, comps: &[f32]) -> Option<Native> {
        let colorants = &self.spaces.get(space)?.colorants;
        let mut cmyk = [0.0f32; 4];
        let mut ink: Option<(Colorant, f32)> = None;
        let mut first_ink = None;
        let mut several = false;
        for (c, t) in colorants.iter().zip(comps) {
            let t = round3(t.clamp(0.0, 1.0));
            match *c {
                Colorant::Unknown => return None,
                Colorant::None => {}
                Colorant::Process(ch) => {
                    if let Some(v) = cmyk.get_mut(ch) {
                        *v = v.max(t);
                    }
                }
                Colorant::Ink(_) | Colorant::All => {
                    first_ink.get_or_insert(*c);
                    if t > 0.0 {
                        several |= ink.is_some();
                        ink = Some((*c, t));
                    }
                }
            }
        }
        let process = cmyk.iter().any(|v| *v > 0.0);
        let (c, t) = match (ink, first_ink) {
            (Some(_), _) if several || process => {
                // The color can't link to one swatch, but each ink it paints with is still a
                // spot swatch.
                self.mark_inks(Space::Inks(space), comps);
                self.mixed = true;
                return None;
            }
            (Some(it), _) => it,
            // No ink is painting: 0 % of the first one (a tint of paper), unless the plates are
            // all process ones.
            (None, Some(c)) if !process => (c, 0.0),
            _ => return Some(Native::plain(Color::cmyk(cmyk[0], cmyk[1], cmyk[2], cmyk[3]))),
        };
        match c {
            Colorant::Ink(k) => {
                let ink = self.inks.get_mut(k)?;
                ink.used = true;
                Some(Native { color: ink.color.tinted(t), link: Some((ink.name.clone(), t)) })
            }
            _ => Some(Native { color: Color::cmyk(1.0, 1.0, 1.0, 1.0).tinted(t), link: Some((REGISTRATION.to_string(), t)) }),
        }
    }

    /// A gradient stop's colour that paints one spot ink together with process plates (a
    /// DeviceN colour of an ink and process colorants): the ink's swatch (marked used), its tint
    /// and the process plates (C, M, Y, K). `None` for any other colour ([`Colors::native`] takes
    /// it).
    pub fn ink_with_plates(&mut self, space: Space, comps: &[f32]) -> Option<(String, f32, [f32; 4])> {
        let Space::Inks(i) = space else { return None };
        let colorants = &self.spaces.get(i)?.colorants;
        let mut cmyk = [0.0f32; 4];
        let mut ink = None;
        for (c, t) in colorants.iter().zip(comps) {
            let t = round3(t.clamp(0.0, 1.0));
            match *c {
                Colorant::Unknown => return None,
                Colorant::None => {}
                Colorant::Process(ch) => {
                    if let Some(v) = cmyk.get_mut(ch) {
                        *v = v.max(t);
                    }
                }
                // A second ink (or every plate) painting too can't be one stop.
                Colorant::Ink(_) | Colorant::All if t > 0.0 && ink.is_some() => return None,
                Colorant::All if t > 0.0 => return None,
                Colorant::Ink(k) if t > 0.0 => ink = Some((k, t)),
                Colorant::Ink(_) | Colorant::All => {}
            }
        }
        let (k, t) = ink?;
        if cmyk.iter().all(|v| *v <= 0.0) {
            return None;
        }
        let ink = self.inks.get_mut(k)?;
        ink.used = true;
        Some((ink.name.clone(), t, cmyk))
    }

    /// The tint (0..1) of each colorant of `space` in components `comps`, 0 for a colorant that
    /// paints nothing (`None`); empty for a space that is not one of inks, or that has a colorant
    /// that can't be read.
    pub fn ink_tints(&self, space: Space, comps: &[f32]) -> Tints {
        let Space::Inks(i) = space else { return Tints::new() };
        let Some(s) = self.spaces.get(i).filter(|s| !s.colorants.iter().any(|c| matches!(c, Colorant::Unknown))) else { return Tints::new() };
        s.colorants.iter().zip(comps).map(|(c, t)| if matches!(c, Colorant::None) { 0.0 } else { t.clamp(0.0, 1.0) }).collect()
    }

    /// Whether one gradient stop holds `tints` of `space` ([`Colors::ink_tints`]): at most one
    /// spot ink paints, alone or with process plates, or every plate (Registration) alone.
    pub fn fits_one_stop(&self, space: Space, tints: &[f32]) -> bool {
        let Space::Inks(i) = space else { return true };
        let Some(s) = self.spaces.get(i) else { return true };
        let (mut inks, mut all, mut process) = (0, false, false);
        for (c, t) in s.colorants.iter().zip(tints) {
            if round3(*t) > 0.0 {
                match c {
                    Colorant::Ink(_) => inks += 1,
                    Colorant::All => all = true,
                    Colorant::Process(_) => process = true,
                    Colorant::None | Colorant::Unknown => {}
                }
            }
        }
        if all { inks == 0 && !process } else { inks <= 1 }
    }

    /// Mark each ink that components `comps` of `space` paint with (a tint above 0) as used, so it
    /// becomes a spot swatch; nothing for a space with a colorant that can't be read.
    pub fn mark_inks(&mut self, space: Space, comps: &[f32]) {
        let Space::Inks(i) = space else { return };
        let Some(s) = self.spaces.get(i) else { return };
        if s.colorants.iter().any(|c| matches!(c, Colorant::Unknown)) {
            return;
        }
        for (c, t) in s.colorants.iter().zip(comps) {
            if let Colorant::Ink(k) = *c
                && round3(t.clamp(0.0, 1.0)) > 0.0
                && let Some(ink) = self.inks.get_mut(k)
            {
                ink.used = true;
            }
        }
    }

    /// Find the file's Separation and DeviceN colour spaces (once, when a colour first needs them).
    fn scan(&mut self) {
        if self.scanned {
            return;
        }
        self.scanned = true;
        let pdf = self.pdf;
        for o in pdf.objects() {
            self.visit(o, 0);
        }
    }

    fn visit(&mut self, o: Object<'_>, depth: u32) {
        if depth > MAX_DEPTH || self.spaces.len() >= MAX_SPACES {
            return;
        }
        match o {
            Object::Array(a) => {
                self.ink_space(&a);
                for item in items(&a).filter_map(direct) {
                    self.visit(item, depth + 1);
                }
            }
            Object::Dict(d) => {
                for v in values(&d) {
                    if let Some(v) = direct(v) {
                        self.visit(v, depth + 1);
                    }
                }
            }
            Object::Stream(s) => self.visit(Object::Dict(s.dict().clone()), depth + 1),
            _ => {}
        }
    }

    /// Record `a` when it is a `[/Separation name alt tint]` or `[/DeviceN [names] alt tint …]` space.
    fn ink_space(&mut self, a: &Array<'_>) -> Option<()> {
        let mut it = a.flex_iter();
        let (device_n, names) = ink_names(&mut it)?;
        let alternate = it.next::<Object<'_>>()?;
        let alt = alt_model(&alternate);
        let device_rgb = matches!((&alternate, alt), (Object::Name(_), Some(Alt::Rgb)));
        let tint = Function::new(&it.next::<Object<'_>>()?)?;
        let key = debug_text(&tint)?;
        // (PDF's limit is 32 colorants; each gets a vector of that length below.)
        if names.is_empty() || names.len() > MAX_COLORANTS || self.spaces.iter().any(|s| s.key == key && s.device_n == device_n && s.names == names) {
            return None;
        }
        let colorants = names
            .iter()
            .enumerate()
            .map(|(i, name)| match name.as_str() {
                "None" => Colorant::None,
                "All" => Colorant::All,
                n => match PROCESS.iter().position(|p| *p == n) {
                    Some(ch) => Colorant::Process(ch),
                    None => {
                        // The ink alone at 100 %, through the tint transform.
                        let input: SmallVec<[f32; 4]> = (0..names.len()).map(|j| if i == j { 1.0 } else { 0.0 }).collect();
                        match alt.zip(tint.eval(input)).and_then(|(alt, v)| alt_color(alt, &v)) {
                            Some(color) => Colorant::Ink(self.ink(n, color)),
                            None => Colorant::Unknown,
                        }
                    }
                },
            })
            .collect();
        self.spaces.push(InkSpace { key, device_n, names, colorants, device_rgb });
        Some(())
    }

    /// The ink named `source` (the first definition wins), its swatch name unique in the document.
    fn ink(&mut self, source: &str, color: Color) -> usize {
        if let Some(i) = self.inks.iter().position(|k| k.source == source) {
            return i;
        }
        let name = self.swatch_name(source);
        self.inks.push(Ink { source: source.to_string(), name, color, used: false });
        self.inks.len() - 1
    }

    /// Leave room for a numbered suffix so a renamed raster ink still fits its plate.
    fn swatch_name(&self, source: &str) -> String {
        self.swatch_name_besides(source, &[])
    }

    /// [`Colors::swatch_name`], other than the names `also`.
    fn swatch_name_besides(&self, source: &str, also: &[String]) -> String {
        let mut name = source.to_string();
        let mut n = 2;
        while name == REGISTRATION || self.swatch_name_taken(&name) || also.contains(&name) {
            let suffix = format!(" {n}");
            let mut end = source.len().min(MAX_NAME.saturating_sub(suffix.len()));
            while !source.is_char_boundary(end) {
                end -= 1;
            }
            name = format!("{}{suffix}", &source[..end]);
            n += 1;
        }
        name
    }
}

/// Each spot colorant named by a Separation or DeviceN space in the file, with its one space
/// (`None` when two different spaces name it). `None` for files outside the bounded snapshot,
/// a malformed or over-budget object, or a color override (output intents, `DefaultCMYK` or
/// `DefaultGray`, transfer functions) that would change how the inks print.
fn raster_ink_sources(pdf: &Pdf) -> Option<RasterInkSources<'_>> {
    let objects: HashMap<_, _> = pdf.bounded_direct_objects(MAX_RASTER_XREF_ENTRIES, MAX_RASTER_PDF_BYTES, || false)?.into_iter().collect();
    if !matches!(objects.get(&pdf.xref().root_id()), Some(Object::Dict(_))) {
        return None;
    }
    let mut scan = RasterSourceScan {
        objects: &objects,
        sources: HashMap::new(),
        bytes_left: MAX_RASTER_SCAN_BYTES,
        items_left: MAX_RASTER_SCAN_ITEMS,
        colorant_lists: HashSet::new(),
        collecting: true,
    };
    for object in objects.values() {
        scan.object(object, 0, false, RasterDataContext::Normal)?;
    }
    // The first pass identifies indirect lists independently of object iteration order.
    scan.collecting = false;
    scan.sources.clear();
    for (id, object) in &objects {
        if !scan.colorant_lists.contains(id) {
            scan.object(object, 0, false, RasterDataContext::Normal)?;
        }
    }
    Some(scan.sources)
}

/// The optional proof reads dictionary and array bytes in order. The usual tolerant iterators
/// can drop unreadable values or hide duplicate keys. Charge repeated visits to nested bytes
/// and comparisons as well as individual items. References only consult the bounded snapshot.
struct RasterSourceScan<'a, 'p> {
    objects: &'a HashMap<ObjectIdentifier, Object<'p>>,
    sources: RasterInkSources<'p>,
    bytes_left: usize,
    items_left: usize,
    colorant_lists: HashSet<ObjectIdentifier>,
    collecting: bool,
}

/// The dictionary path that gives an application's /Private entry its data meaning.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RasterDataContext {
    Normal,
    PieceInfo,
    Application,
    Data,
}

impl<'p> RasterSourceScan<'_, 'p> {
    fn object(&mut self, object: &Object<'p>, depth: u32, space_use: bool, context: RasterDataContext) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        match object {
            Object::Array(array) => {
                let context = if context == RasterDataContext::Data { context } else { RasterDataContext::Normal };
                self.bytes_left = self.bytes_left.checked_sub(array.data().len())?;
                let mut reader = Reader::new(array.data());
                reader.skip_white_spaces_and_comments();
                if reader.at_end() {
                    return Some(());
                }
                let first = self.read_value(&mut reader, depth, true, false, context)?;
                let kind = match self.resolve(&first)? {
                    Object::Name(name) => match name.as_ref() {
                        b"DeviceN" => Some(true),
                        b"Separation" => Some(false),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some(device_n) = kind.filter(|_| context != RasterDataContext::Data) {
                    // Discovery tolerates standalone name lists. The validation pass exempts
                    // only objects actually reached in a DeviceN colorant-list position.
                    if self.collecting && !space_use && self.only_names(array)? {
                        return Some(());
                    }
                    let second = self.read_value(&mut reader, depth, false, false, RasterDataContext::Normal)?;
                    match (device_n, self.resolve(&second)?.clone()) {
                        (true, Object::Array(names)) => {
                            if let MaybeRef::Ref(id) = second {
                                self.colorant_lists.insert(id.into());
                            }
                            self.bytes_left = self.bytes_left.checked_sub(names.data().len())?;
                            let mut names = Reader::new(names.data());
                            let mut count = 0;
                            loop {
                                names.skip_white_spaces_and_comments();
                                if names.at_end() {
                                    break;
                                }
                                count += 1;
                                if count > MAX_COLORANTS {
                                    return None;
                                }
                                self.items_left = self.items_left.checked_sub(1)?;
                                self.record(&names.read_without_context::<Name<'_>>()?, array)?;
                            }
                            if count == 0 {
                                return None;
                            }
                        }
                        (false, Object::Name(name)) => self.record(&name, array)?,
                        _ => return None,
                    }
                    self.read_value(&mut reader, depth, true, true, RasterDataContext::Normal)?; // Alternate space.
                    self.value(&mut reader, depth)?; // Tint transform.
                    reader.skip_white_spaces_and_comments();
                    if device_n && !reader.at_end() {
                        let attributes = self.value(&mut reader, depth)?;
                        if !matches!(self.resolve(&attributes)?, Object::Dict(_)) {
                            return None;
                        }
                        reader.skip_white_spaces_and_comments();
                    }
                    return reader.at_end().then_some(());
                }
                // Pattern and Indexed put their base space immediately after the family name.
                let mut base_space =
                    space_use && matches!(self.resolve(&first)?, Object::Name(n) if matches!(n.as_ref(), b"Pattern" | b"Indexed" | b"I"));
                loop {
                    reader.skip_white_spaces_and_comments();
                    if reader.at_end() {
                        break;
                    }
                    self.read_value(&mut reader, depth, true, base_space, context)?;
                    base_space = false;
                }
            }
            Object::Dict(dict) => self.dictionary(dict, depth, false, context)?,
            Object::Stream(stream) if depth == 0 => self.dictionary(stream.dict(), depth, false, context)?,
            Object::Stream(_) => return None,
            _ => {}
        }
        Some(())
    }

    /// Recognize name-list data without hiding nested spaces, references, or malformed values.
    fn only_names(&mut self, array: &Array<'p>) -> Option<bool> {
        self.bytes_left = self.bytes_left.checked_sub(array.data().len())?;
        let mut reader = Reader::new(array.data());
        for _ in 0..MAX_COLORANTS {
            reader.skip_white_spaces_and_comments();
            if reader.at_end() {
                return Some(true);
            }
            self.items_left = self.items_left.checked_sub(1)?;
            if reader.read_without_context::<Name<'_>>().is_none() {
                return Some(false);
            }
        }
        reader.skip_white_spaces_and_comments();
        Some(reader.at_end())
    }

    fn dictionary(&mut self, dict: &Dict<'p>, depth: u32, color_spaces: bool, context: RasterDataContext) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        let data = dict.data().strip_prefix(b"<<")?.strip_suffix(b">>")?;
        self.bytes_left = self.bytes_left.checked_sub(data.len())?;
        let mut reader = Reader::new(data);
        let mut keys = HashSet::new();
        loop {
            reader.skip_white_spaces_and_comments();
            if reader.at_end() {
                return Some(());
            }
            let key = reader.read_without_context::<Name<'_>>()?;
            if (context != RasterDataContext::Data && matches!(key.as_ref(), b"OutputIntents" | b"DefaultCMYK" | b"DefaultGray" | b"TR" | b"TR2"))
                || !keys.insert(key.clone())
            {
                return None;
            }
            // Only /PieceInfo application entries give /Private its data meaning. A
            // resource named /Private must still expose transfers and color-space uses.
            let next_context = match (context, color_spaces, key.as_ref()) {
                (RasterDataContext::Data, _, _) => RasterDataContext::Data,
                (RasterDataContext::PieceInfo, false, _) => RasterDataContext::Application,
                (RasterDataContext::Application, false, b"Private") => RasterDataContext::Data,
                (RasterDataContext::Normal, false, b"PieceInfo") => RasterDataContext::PieceInfo,
                _ => RasterDataContext::Normal,
            };
            let space_use = next_context != RasterDataContext::Data && (color_spaces || matches!(key.as_ref(), b"ColorSpace" | b"Colorants"));
            self.read_value(&mut reader, depth, true, space_use, next_context)?;
        }
    }

    fn value(&mut self, reader: &mut Reader<'p>, depth: u32) -> Option<MaybeRef<Object<'p>>> {
        self.read_value(reader, depth, true, false, RasterDataContext::Normal)
    }

    /// The caller checks colorant lists as names. Other direct objects are scanned recursively,
    /// and references are followed only in color-space positions.
    fn read_value(
        &mut self,
        reader: &mut Reader<'p>,
        depth: u32,
        scan: bool,
        space_use: bool,
        context: RasterDataContext,
    ) -> Option<MaybeRef<Object<'p>>> {
        self.items_left = self.items_left.checked_sub(1)?;
        reader.skip_white_spaces_and_comments();
        let is_null = reader.peek_tag(b"null").is_some();
        let value = reader.read_without_context::<MaybeRef<Object<'p>>>()?;
        if matches!(&value, MaybeRef::Ref(_) | MaybeRef::NotRef(Object::Null(_) | Object::Number(_) | Object::Boolean(_)))
            && reader.peek_byte().is_some_and(|b| !b"\0\t\n\x0c\r ()<>[]{}/%".contains(&b))
        {
            return None;
        }
        match &value {
            MaybeRef::NotRef(Object::Null(_)) if !is_null => return None,
            MaybeRef::NotRef(Object::Dict(dict)) if scan && space_use => self.dictionary(dict, depth + 1, true, context)?,
            MaybeRef::NotRef(object) if scan => self.object(object, depth + 1, space_use, context)?,
            MaybeRef::NotRef(_) => {}
            MaybeRef::Ref(id) if !self.objects.contains_key(&(*id).into()) => return None,
            MaybeRef::Ref(id) if scan && space_use => {
                // Resource maps may be indirect too. Private references elsewhere remain data.
                let object = self.objects.get(&(*id).into())?.clone();
                match object {
                    Object::Dict(dict) => self.dictionary(&dict, depth + 1, true, context)?,
                    _ => self.object(&object, depth + 1, true, context)?,
                }
            }
            MaybeRef::Ref(_) => {}
        }
        Some(value)
    }

    fn resolve<'a>(&'a self, value: &'a MaybeRef<Object<'p>>) -> Option<&'a Object<'p>> {
        match value {
            MaybeRef::NotRef(object) => Some(object),
            MaybeRef::Ref(id) => self.objects.get(&(*id).into()),
        }
    }

    fn record(&mut self, name: &Name<'_>, array: &Array<'p>) -> Option<()> {
        let name = std::str::from_utf8(name.as_ref()).ok()?;
        if name.is_empty() || name.len() > MAX_NAME {
            return None;
        }
        if !PROCESS.contains(&name) && !matches!(name, "None" | "All") {
            self.bytes_left = self.bytes_left.checked_sub(array.data().len())?;
            let signature = raster_ink_signature(array, |value| self.resolve(value).cloned());
            let entry =
                self.sources.entry(name.to_string()).or_insert_with(|| Some(RasterInkSpace { array: array.clone(), signature: signature.clone() }));
            if entry.as_ref().is_some_and(|first| first.array != *array && (signature.is_none() || first.signature != signature)) {
                *entry = None;
            }
            if self.sources.len() > MAX_SPACES {
                return None;
            }
        }
        Some(())
    }
}

/// The tint transform of a raster's DeviceN space `a` of `n` colorants, and its program: the space
/// has no attributes, readable names and a DeviceCMYK alternate, and the transform is an
/// unfiltered Type 4 function whose bytes are borrowed from the file.
fn raster_tint<'a>(a: &Array<'a>, n: usize) -> Option<(Object<'a>, &'a [u8])> {
    if items(a).count() != 4 {
        return None;
    }
    let mut it = a.flex_iter();
    it.next::<Name<'_>>()?;
    let names_array = it.next::<Array<'_>>()?;
    if items(&names_array).count() != n || names_array.iter::<Name<'_>>().any(|n| std::str::from_utf8(n.as_ref()).is_err()) {
        return None;
    }
    if it.next::<Name<'_>>()?.as_ref() != b"DeviceCMYK" {
        return None;
    }
    let tint = it.next::<Object<'a>>()?;
    let Object::Stream(function) = &tint else { return None };
    let dict = function.dict();
    if !matches!(dict.get_raw::<u8>(b"FunctionType"), Some(MaybeRef::NotRef(4))) || dict.contains_key(b"Filter") || dict.contains_key(b"F") {
        return None;
    }
    let std::borrow::Cow::Borrowed(program) = function.raw_data() else { return None };
    Some((tint, program))
}

/// The color at 100 % of the ink `name` in its Separation space `a`; `None` for another space, one
/// of another ink, and one whose color can't be told.
fn separation_color(a: &Array<'_>, name: &str) -> Option<Color> {
    let mut it = a.flex_iter();
    let (device_n, names) = ink_names(&mut it)?;
    if device_n || names != [name] {
        return None;
    }
    let alt = alt_model(&it.next::<Object<'_>>()?)?;
    let full = Function::new(&it.next::<Object<'_>>()?)?.eval([1.0].into_iter().collect())?;
    alt_color(alt, &full)
}

/// The ordered colorants and tint function of a DeviceN definition of two or more colorants with
/// a DeviceCMYK alternate. The proof scanner resolves references through its bounded snapshot.
fn raster_ink_signature<'a>(space: &Array<'a>, resolve: impl Fn(&MaybeRef<Object<'a>>) -> Option<Object<'a>>) -> Option<RasterInkSignature<'a>> {
    if space.data().len() > MAX_RASTER_SPACE_BYTES {
        return None;
    }
    let fields: Vec<_> = items(space).take(5).collect();
    let [MaybeRef::NotRef(Object::Name(family)), names, alternate, MaybeRef::Ref(tint)] = fields.as_slice() else { return None };
    if family.as_ref() != b"DeviceN" || !matches!(resolve(alternate)?, Object::Name(name) if name.as_ref() == b"DeviceCMYK") {
        return None;
    }
    let Object::Array(names) = resolve(names)? else { return None };
    if names.data().len() > MAX_RASTER_SPACE_BYTES {
        return None;
    }
    let colors = items(&names)
        .take(MAX_COLORANTS + 1)
        .map(|item| match item {
            MaybeRef::NotRef(Object::Name(name)) => Some(name),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    (2..=MAX_COLORANTS).contains(&colors.len()).then(|| (colors, (*tint).into()))
}

/// The colorant names of a `[/Separation name …]` or `[/DeviceN [names] …]` color space, read from
/// `it` (the items of its array), and whether it is a DeviceN one; `None` for other spaces.
pub(crate) fn ink_names(it: &mut FlexArrayIter<'_>) -> Option<(bool, Vec<String>)> {
    let device_n = match it.next::<Name<'_>>()?.as_str() {
        "Separation" => false,
        "DeviceN" => true,
        _ => return None,
    };
    let names = if device_n {
        it.next::<Array<'_>>()?.iter::<Name<'_>>().map(|n| n.as_str().to_string()).collect()
    } else {
        vec![it.next::<Name<'_>>()?.as_str().to_string()]
    };
    Some((device_n, names))
}

/// An object written in place (references are visited as objects of their own).
/// Can every item of `a` be read? Not in a damaged file, and hayro's own iterator over the items
/// unwraps each read and panics there.
///
/// The items are read without the array's context. That reading fails wherever the array's own
/// would (a string it can't decrypt is kept as it is either way; a stream whose `/Length` it can't
/// follow falls back to finding `endstream`, as the array's reading does when its length is wrong).
pub(crate) fn readable(a: &Array<'_>) -> bool {
    let mut r = Reader::new(a.data());
    std::iter::from_fn(|| {
        r.skip_white_spaces_and_comments();
        (!r.at_end()).then(|| r.read_without_context::<MaybeRef<Object<'_>>>().is_some())
    })
    .all(|read| read)
}

/// The items of `a`, or none when one of them can't be read ([`readable`]). A file with such an
/// array is refused before it is imported ([`crate::pages`]), so that none never hides what the
/// interpreter would still read of it (its leading items).
pub(crate) fn items<'a>(a: &Array<'a>) -> impl Iterator<Item = MaybeRef<Object<'a>>> + use<'a> {
    readable(a).then(|| a.raw_iter()).into_iter().flatten()
}

pub(crate) fn direct(m: MaybeRef<Object<'_>>) -> Option<Object<'_>> {
    match m {
        MaybeRef::NotRef(o) => Some(o),
        MaybeRef::Ref(_) => None,
    }
}

/// The values of `d` that the reader can parse, sorted by key as `Dict::entries` sorts them.
pub(crate) fn values<'a>(d: &Dict<'a>) -> impl Iterator<Item = MaybeRef<Object<'a>>> {
    let mut keys: Vec<Name<'a>> = d.keys().collect();
    keys.sort_by(|a, b| a.as_ref().cmp(b.as_ref()));
    keys.into_iter().filter_map(|k| d.get_raw::<Object<'a>>(k.as_ref()))
}

fn alt_model(o: &Object<'_>) -> Option<Alt> {
    match o {
        Object::Name(n) => match n.as_str() {
            "DeviceGray" | "G" => Some(Alt::Gray),
            "DeviceRGB" | "RGB" => Some(Alt::Rgb),
            "DeviceCMYK" | "CMYK" => Some(Alt::Cmyk),
            _ => None,
        },
        Object::Array(a) => {
            let mut it = a.flex_iter();
            match it.next::<Name<'_>>()?.as_str() {
                "ICCBased" => {
                    let profile = it.next::<Stream<'_>>()?;
                    match profile.dict().get::<u8>(b"N")? {
                        1 => Some(Alt::Gray),
                        3 if lab_profile(&profile) => Some(Alt::Lab),
                        3 => Some(Alt::Rgb),
                        4 => Some(Alt::Cmyk),
                        _ => None,
                    }
                }
                "Lab" => Some(Alt::Lab),
                "CalRGB" => Some(Alt::Rgb),
                "CalGray" => Some(Alt::Gray),
                "CalCMYK" => Some(Alt::Cmyk),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Is the ICC profile of an `ICCBased` space a Lab one (its alternate space `Lab`, else its header's
/// data colour space `Lab `)? Spot colours defined in Lab come with such a profile as their
/// alternate space (#1032), and their tint transforms give Lab values.
fn lab_profile(profile: &Stream<'_>) -> bool {
    use std::io::Read;
    if let Some(Object::Array(a)) = profile.dict().get::<Object<'_>>(b"Alternate") {
        return a.flex_iter().next::<Name<'_>>().is_some_and(|n| n.as_str() == "Lab");
    }
    // The header's first 20 bytes, without decoding the rest of the profile.
    let raw = profile.raw_data();
    let mut head = vec![];
    match profile.filters().as_slice() {
        [] => head.extend(raw.iter().take(20)),
        [craft::pdf::syntax::Filter::FlateDecode] => {
            let _ = flate2::read::ZlibDecoder::new(&*raw).take(20).read_to_end(&mut head); // a damaged profile reads as not Lab
        }
        _ => return false,
    }
    head.get(16..20) == Some(b"Lab ")
}

/// An alternate-space colour (the tint transform's output) as a VectorCraft colour.
fn alt_color(alt: Alt, v: &[f32]) -> Option<Color> {
    let c = |i: usize| v.get(i).copied().filter(|x| x.is_finite());
    let u = |i: usize| c(i).map(|x| round3(x.clamp(0.0, 1.0)));
    Some(match alt {
        Alt::Gray => Color::gray(round3(1.0 - u(0)?)),
        Alt::Rgb => Color::rgb(u(0)?, u(1)?, u(2)?),
        Alt::Cmyk => Color::cmyk(u(0)?, u(1)?, u(2)?, u(3)?),
        Alt::Lab => Color::lab(round3(c(0)?.clamp(0.0, 100.0)), round3(c(1)?.clamp(-128.0, 127.0)), round3(c(2)?.clamp(-128.0, 127.0))),
    })
}

/// The most colorants of a DeviceN space read.
const MAX_COLORANTS: usize = 64;

#[cfg(test)]
mod name_tests {
    use super::*;

    /// Suffixing long ink names preserves UTF-8, the plate limit and both namespaces.
    #[test]
    fn imported_ink_suffixes_fit_plates_and_skip_shortened_collisions() {
        let bytes = vectorcraft_testkit::pdf::pdf(&[vectorcraft_testkit::pdf::PdfPage::new(10.0, 10.0, "")], None);
        let pdf = Pdf::new(bytes).unwrap();
        for source in ["S".repeat(MAX_NAME), "é".repeat(MAX_NAME / 2), "界".repeat(MAX_NAME / 3), "Short".into()] {
            let suffix = |n| {
                let tail = format!(" {n}");
                let mut base = source.clone();
                while base.len() + tail.len() > MAX_NAME {
                    base.pop();
                }
                format!("{base}{tail}")
            };
            let mut colors = Colors::new(&pdf, vec![source.clone(), suffix(2)]);
            let first = colors.ink(&source, Color::gray(0.5));
            let name = colors.inks[first].name.clone();
            assert!(name.len() <= MAX_NAME);
            assert_ne!(name, source);
            assert_ne!(name, suffix(2));
            assert_eq!(colors.ink(&source, Color::gray(0.1)), first, "a repeated source keeps its mapping");
            let sibling = colors.ink(&name, Color::gray(0.2));
            assert_ne!(colors.inks[sibling].name, name, "assigned names are reserved too");
            assert!(colors.inks[sibling].name.len() <= MAX_NAME);
            let plain = colors.ink("Unused", Color::gray(0.3));
            assert_eq!(colors.inks[plain].name, "Unused");
        }
    }
}
