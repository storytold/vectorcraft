//! Blending in CMYK documents.
//!
//! In a CMYK document blend modes and opacity composite inks, not screen colours: Multiply of cyan
//! over magenta prints both inks (blue, C100 M100 through the CMYK profile), where screen RGB would
//! give the product of the two display colours. The renderer composites additive values, so a CMYK
//! document is drawn twice, once per ink plane
//! ([`vectorcraft_color::blend::cmyk_planes`]): every colour painted as its complemented C, M and
//! Y ([`Ink::Cmy`]), then as its complemented K, a grey ([`Ink::K`]). Blend modes, opacity,
//! groups, knockouts and effects composite the planes exactly as they composite RGB, which is CMYK
//! blending. [`compose`] reads each pixel's inks back and shows them through the working CMYK
//! profile (a cached 4-D lookup table). Opacity masks keep taking their luminance from screen
//! colours; RGB colours and placed images are separated into the working CMYK space first. An effect
//! that chooses its pixels by the art's tone (a transparent Bitmap, most Sketch filters) reads the
//! composed screen colours, and its finished pixels are separated.
//! Rich Black adds a coverage pass for eligible vector black. Image pixels paint no eligibility,
//! so identical inks from a placed image keep their profile color, including under transparency.
//!
//! A CMYK document is drawn by ink planes whether or not it shows transparency, so unrelated art
//! cannot switch a color between screen rendering and ink composition. RGB documents, and CMYK documents
//! in Outline view or Separations Preview, draw screen colours ([`Ink::Display`]). A proof that
//! preserves the colors' numbers draws each screen colour as the proof shows it ([`Ink::Proofed`]);
//! a CMYK document keeps its ink planes, and [`compose`] shows their inks through the proof.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use vectorcraft_color::blend::{cmyk_planes, planes_cmyk};
use vectorcraft_color::cms::{self, Cms, CmykLut, ProofLut, lab};
use vectorcraft_color::gradient::SpotMix;
use vectorcraft_color::{Color, Freeform, Gradient};
use vectorcraft_doc::cmyk::{Inks, TooLarge};
use vectorcraft_doc::{ColorMode, Document, ImageBlob};
use vello_cpu::Pixmap;
use vello_cpu::color::PremulRgba8;
use vello_cpu::peniko;

use crate::images::{self, ImageKey};
use crate::{RenderOptions, Renderer};

/// What a frame paints for colours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum Ink {
    /// Screen colours.
    #[default]
    Display,
    /// The complemented C, M and Y inks.
    Cmy,
    /// The complemented K ink, as a grey.
    K,
    /// Screen colours, with pure CMYK black as RGB black ([`RenderOptions::rich_black`]).
    RichBlack,
    /// Complemented coverage of eligible vector black; images paint white with their alpha.
    BlackCoverage,
    /// Source-color adjustment before the display/ink conversion. Float bits keep cache keys exact.
    Darkened(InkSpace, u32, bool),
    /// Screen colours as a proof that preserves the colors' numbers shows them
    /// ([`crate::proof::preserves`], [`Cms::proof_color`]): the proof [`proofed_ink`] registered
    /// under this number, so the caches keep what each proof draws apart.
    Proofed(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum InkSpace {
    Display,
    Cmy,
    K,
    RichBlack,
    /// Complemented coverage of eligible vector black; images paint white with their alpha.
    BlackCoverage,
    Proofed(u32),
}

/// What [`Ink::Proofed`] paints with: its number, the color settings and the proof setup.
type Proof = (u32, Arc<Cms>, vectorcraft_color::cms::ProofSetup, u64);

/// The proofs [`proofed_ink`] registered last, the newest last: a few, for renderers drawing with
/// different ones.
static PROOFS: Mutex<Vec<Arc<Proof>>> = Mutex::new(Vec::new());
/// The last number [`proofed_ink`] gave out.
static PROOF_NUMBER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

thread_local! {
    /// The proof [`Ink::rgb`] used last on this thread, so a frame does not look it up for each
    /// color it paints.
    static LAST_PROOF: RefCell<Option<Arc<Proof>>> = const { RefCell::new(None) };
}

/// Keeps the proof [`proofed_ink`] registered for a frame while the frame is drawn: a proof that
/// something holds stays registered.
pub(crate) struct ProofHold(#[allow(dead_code)] Arc<Proof>);

/// The ink a frame drawn with a proof that preserves the colors' numbers paints screen colours
/// with: the same [`Ink::Proofed`] number for the same proof setup, active color settings and
/// loaded profiles ([`cms::profiles_generation`]), and a new one when any of them changes. The
/// proof stays registered while the hold returned with it is kept.
pub(crate) fn proofed_ink(proof: &vectorcraft_color::cms::ProofSetup) -> (Ink, ProofHold) {
    let (c, profiles) = (cms::active(), cms::profiles_generation());
    let mut proofs = PROOFS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = proofs.iter().find(|p| Arc::ptr_eq(&p.1, &c) && p.2 == *proof && p.3 == profiles) {
        return (Ink::Proofed(p.0), ProofHold(p.clone()));
    }
    let number = PROOF_NUMBER.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    // Past a few, the oldest proof nothing holds (no frame, no thread's last proof) goes.
    if proofs.len() >= 8
        && let Some(i) = proofs.iter().position(|p| Arc::strong_count(p) == 1)
    {
        proofs.remove(i);
    }
    let p = Arc::new((number, c, proof.clone(), profiles));
    proofs.push(p.clone());
    (Ink::Proofed(number), ProofHold(p))
}

/// The proof setup `ink` proofs with ([`Ink::Proofed`], darkened or not), while it is registered.
pub(crate) fn proof_of(ink: Ink) -> Option<vectorcraft_color::cms::ProofSetup> {
    let Ink::Proofed(number) = ink.base() else { return None };
    PROOFS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|p| p.0 == number).map(|p| p.2.clone())
}

/// Display sRGB of `c` as the proof [`proofed_ink`] registered under `number` shows it; a proof
/// no longer registered shows the colour as it is.
fn proofed_rgb(number: u32, c: &Color) -> [f32; 3] {
    let proof = LAST_PROOF.with(|l| l.borrow().clone().filter(|p| p.0 == number)).or_else(|| {
        let p = PROOFS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|p| p.0 == number).cloned();
        LAST_PROOF.with(|l| l.borrow_mut().clone_from(&p));
        p
    });
    match proof {
        Some(p) => p.1.proof_color(c, &p.2),
        None => c.to_rgb(),
    }
}

impl Ink {
    pub(crate) fn base(self) -> Self {
        match self {
            Self::Darkened(InkSpace::Display, _, _) => Self::Display,
            Self::Darkened(InkSpace::Cmy, _, _) => Self::Cmy,
            Self::Darkened(InkSpace::K, _, _) => Self::K,
            Self::Darkened(InkSpace::RichBlack, _, _) => Self::RichBlack,
            Self::Darkened(InkSpace::BlackCoverage, _, _) => Self::BlackCoverage,
            Self::Darkened(InkSpace::Proofed(n), _, _) => Self::Proofed(n),
            other => other,
        }
    }

    pub(crate) fn index(self) -> usize {
        match self.base() {
            Self::Cmy => 1,
            Self::K => 2,
            Self::RichBlack => 3,
            Self::BlackCoverage => 4,
            _ => 0,
        }
    }

    /// Whether this ink adjusts the source colors first ([`Ink::Darkened`]).
    pub(crate) fn is_darkened(self) -> bool {
        matches!(self, Self::Darkened(..))
    }

    /// How much this ink darkens the source colors, if it does.
    pub(crate) fn darkness(self) -> Option<f32> {
        match self {
            Self::Darkened(_, bits, _) => Some(f32::from_bits(bits)),
            _ => None,
        }
    }

    fn black_endpoint(self) -> bool {
        matches!(self, Self::Darkened(_, _, true))
    }

    pub(crate) fn darkened(self, amount: f32) -> Self {
        let amount = if amount.is_finite() { amount.clamp(0.0, 1.0) } else { 0.0 };
        let black = self.black_endpoint() || amount >= 0.9999;
        let amount = (self.darkness().unwrap_or(0.0) + amount).min(1.0);
        if amount == 0.0 {
            return self.base();
        }
        let space = match self.base() {
            Self::Cmy => InkSpace::Cmy,
            Self::K => InkSpace::K,
            Self::RichBlack => InkSpace::RichBlack,
            Self::BlackCoverage => InkSpace::BlackCoverage,
            Self::Proofed(n) => InkSpace::Proofed(n),
            _ => InkSpace::Display,
        };
        Self::Darkened(space, amount.to_bits(), black)
    }

    /// Fixed changes use the stored color's model, before profile conversion or interpolation.
    fn darkened_color(c: &Color, amount: f32, black: bool) -> Color {
        if black {
            return Color::gray(1.0);
        }
        match *c {
            Color::Cmyk { c, m, y, k } => Color::cmyk(c, m, y, (k + amount).min(1.0)),
            Color::Gray { k } => Color::gray((k + amount).min(1.0)),
            _ => Color::from_display_rgb(c.to_rgb().map(|v| (v - amount).max(0.0))),
        }
    }

    /// Transform original stops before a gradient expands its midpoint/perceptual colors.
    pub(crate) fn gradient(self, g: &Gradient) -> Option<Gradient> {
        let amount = self.darkness()?;
        let mut g = g.clone();
        for stop in &mut g.stops {
            stop.color = Self::darkened_color(&stop.color, amount, self.black_endpoint());
        }
        Some(g)
    }

    /// Transform original freeform points before their colors mix, as [`Self::gradient`] does for
    /// stops.
    pub(crate) fn freeform(self, f: &Freeform) -> Option<Freeform> {
        let amount = self.darkness()?;
        let mut f = f.clone();
        for point in &mut f.points {
            point.color = Self::darkened_color(&point.color, amount, self.black_endpoint());
        }
        Some(f)
    }

    /// Whether this ink paints a point of `f` as RGB black: Appearance of Black's Rich setting and
    /// a point of pure CMYK black.
    pub(crate) fn blacks_a_point(self, f: &Freeform) -> bool {
        self.base() == Ink::RichBlack && f.points.iter().any(|p| matches!(p.color, Color::Cmyk { c, m, y, k } if is_pure_black([c, m, y, k])))
    }

    /// The three values painted for colour `c`.
    pub(crate) fn rgb(self, c: &Color) -> [f32; 3] {
        if let Some(amount) = self.darkness() {
            return self.base().rgb(&Self::darkened_color(c, amount, self.black_endpoint()));
        }
        match (self, *c) {
            (Ink::RichBlack, Color::Cmyk { c, m, y, k }) if is_pure_black([c, m, y, k]) => [0.0; 3],
            (Ink::BlackCoverage, _) => {
                if is_pure_black(inks(c)) {
                    [0.0; 3]
                } else {
                    [1.0; 3]
                }
            }
            (Ink::Display | Ink::RichBlack, _) => c.to_rgb(),
            (Ink::Proofed(n), _) => proofed_rgb(n, c),
            _ => self.plane(inks(c)),
        }
    }

    /// [`Self::rgb`] for colors sampled densely (a freeform gradient's grid): on an ink plane, RGB
    /// colors go through the separation tables placed images use.
    pub(crate) fn rgb_sampled(self, c: &Color) -> [f32; 3] {
        match (self, c) {
            (Ink::Cmy | Ink::K, Color::Rgb { .. }) => separation().0[(self == Ink::K) as usize].apply(c.to_rgb()),
            _ => self.rgb(c),
        }
    }

    /// [`Self::rgb`] as a paint, at `alpha`.
    pub(crate) fn color(self, c: &Color, alpha: f32) -> peniko::Color {
        let [r, g, b] = self.rgb(c);
        peniko::Color::from_rgba8(q(r), q(g), q(b), q(alpha))
    }

    /// A fixed screen colour (pasteboard, guides, tile edges) as a paint.
    pub(crate) fn fixed(self, rgba: [u8; 4]) -> peniko::Color {
        let [r, g, b, a] = self.fixed8(rgba);
        peniko::Color::from_rgba8(r, g, b, a)
    }

    pub(crate) fn fixed8(self, [r, g, b, a]: [u8; 4]) -> [u8; 4] {
        match self.base() {
            Ink::BlackCoverage => [255, 255, 255, a],
            Ink::Display | Ink::RichBlack | Ink::Proofed(_) => [r, g, b, a],
            _ => {
                let lab = lab::srgb_to_lab([r, g, b].map(|v| v as f32 / 255.0));
                let [r, g, b] = self.plane(inks(&Color::Lab { l: lab.l, a: lab.a, b: lab.b })).map(q);
                [r, g, b, a]
            }
        }
    }

    /// Whether this paints one of the ink planes.
    pub(crate) fn is_plane(self) -> bool {
        matches!(self.base(), Ink::Cmy | Ink::K)
    }

    /// The screen colors this plane's are separated from, adjusted the same way.
    pub(crate) fn screen(self) -> Self {
        match self {
            Self::Darkened(_, amount, black) => Self::Darkened(InkSpace::Display, amount, black),
            _ => Self::Display,
        }
    }

    /// The two ink planes with the same source-color adjustment.
    pub(crate) fn planes(self) -> [Self; 2] {
        match self {
            Self::Darkened(_, amount, black) => [Self::Darkened(InkSpace::Cmy, amount, black), Self::Darkened(InkSpace::K, amount, black)],
            _ => [Self::Cmy, Self::K],
        }
    }

    /// Separate premultiplied screen RGBA8 into this ink plane, or paint white with each pixel's
    /// alpha for black coverage, as placed images do.
    pub(crate) fn separate(self, pixels: &mut [u8]) {
        if self.base() == Self::BlackCoverage {
            for px in pixels.as_chunks_mut::<4>().0 {
                *px = [px[3]; 4];
            }
            return;
        }
        let (luts, _) = separation();
        let lut = &luts[(self.base() == Ink::K) as usize];
        // Runs of one color convert once.
        let mut last = ([0; 4], [0; 4]);
        for px in pixels.as_chunks_mut::<4>().0 {
            if *px != last.0 {
                let [.., a] = *px;
                let un = |v: u8| if a == 0 { 0.0 } else { (f32::from(v) / f32::from(a)).min(1.0) };
                let [r, g, b] = lut.apply([un(px[0]), un(px[1]), un(px[2])]).map(|v| (v.clamp(0.0, 1.0) * f32::from(a)).round() as u8);
                last = (*px, [r, g, b, a]);
            }
            *px = last.1;
        }
    }

    fn plane(self, inks: [f32; 4]) -> [f32; 3] {
        cmyk_planes(inks)[(self.base() == Ink::K) as usize]
    }
}

fn q(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Black ink alone at 100%: what Appearance of Black calls pure CMYK black.
fn is_pure_black([c, m, y, k]: [f32; 4]) -> bool {
    c <= 0.0 && m <= 0.0 && y <= 0.0 && k >= 1.0
}

impl crate::Frame<'_> {
    /// The gradient this frame samples for `g`, painted with this frame's ink's [`Ink::base`]: its
    /// two spot inks side by side printed over each other ([`Self::spot_mixes`]), then its stops
    /// darkened ([`Ink::gradient`]), so darkness changes the overprint's color as it changes a
    /// stop's. On an ink plane, a moved midpoint between two colors in inks mixes their inks
    /// ([`Gradient::with_ink_midpoints`]). `None` when it samples `g` as it is.
    pub(crate) fn gradient(&self, g: &Gradient) -> Option<Gradient> {
        let mixed = self.spot_mixes(g);
        let drawn = self.ink.gradient(mixed.as_ref().unwrap_or(g)).or(mixed);
        if !self.ink.is_plane() {
            return drawn;
        }
        drawn.as_ref().unwrap_or(g).with_ink_midpoints().or(drawn)
    }

    /// `g` with the stops that show two spot inks printed over each other
    /// ([`Gradient::with_spot_mixes`]), overlapped in CMYK on an ink plane. `None` when nothing is
    /// added, and for black coverage, which only its stops give. Separations Preview draws the
    /// visible plates' share of each stop, process plates as the proof shows them: on one plate a
    /// tint runs straight, and plates that are hidden take no part.
    pub(crate) fn spot_mixes(&self, g: &Gradient) -> Option<Gradient> {
        if self.ink.base() == Ink::BlackCoverage || !g.mixes_inks() {
            return None;
        }
        let spot_ink = |name: &str| vectorcraft_doc::inks::spot_color(self.doc, name);
        let separations = self.opts.proof.as_ref().and_then(|p| Some((p, p.separations.as_deref()?)));
        match separations {
            None => g.with_spot_mixes(spot_ink, if self.ink.is_plane() { SpotMix::Inks(&inks) } else { SpotMix::Color }),
            Some((_, [_])) => None,
            Some((proof, visible)) => {
                let mut g = g.clone();
                for plates in g.stops.iter_mut().filter_map(|s| s.plates.as_mut()) {
                    for (amount, name) in plates.iter_mut().zip(cms::PROCESS_PLATES) {
                        if !visible.iter().any(|v| v == name) {
                            *amount = 0.0;
                        }
                    }
                }
                let shown = |name: &str| spot_ink(name).map(|c| if visible.iter().any(|v| v == name) { c } else { Color::WHITE });
                let cms = cms::active();
                g.with_spot_mixes(shown, SpotMix::Proof(&|plates| cms.proof_cmyk_to_srgb(plates, proof)))
            }
        }
    }
}

impl Renderer {
    /// Whether `doc` is drawn by ink planes: a CMYK document, with or without transparency, unless
    /// drawn in Outline view or Separations Preview (which paints plates).
    pub(crate) fn blends_in_cmyk(doc: &Document, opts: &RenderOptions) -> bool {
        doc.color_mode == ColorMode::Cmyk && !opts.outline && opts.proof.as_ref().is_none_or(|p| p.separations.is_none())
    }
}

/// The inks of `c` in the working CMYK space: CMYK as it is, grey as black ink, RGB and Lab
/// separated with the colour settings' intent (cached: separating searches the profile).
fn inks(c: &Color) -> [f32; 4] {
    match *c {
        Color::Cmyk { c, m, y, k } => return [c, m, y, k],
        Color::Gray { k } => return [0.0, 0.0, 0.0, k],
        Color::Rgb { .. } | Color::Lab { .. } => {}
    }
    let key = c.key();
    let cms = cms::active();
    SEPARATED.with(|s| {
        let kept = &mut *s.borrow_mut();
        let i = match kept.iter().position(|(owner, _)| Arc::ptr_eq(owner, &cms)) {
            Some(i) => i,
            None => {
                if kept.len() >= KEPT_TABLES {
                    kept.remove(0);
                }
                kept.push((cms.clone(), HashMap::new()));
                kept.len() - 1
            }
        };
        let seen = &mut kept[i].1;
        // Large enough for the many colours of gradient meshes and blends, which otherwise cleared
        // it over and over and separated every colour through the profile again.
        if seen.len() >= 1 << 16 {
            seen.clear();
        }
        *seen.entry(key).or_insert_with(|| cms.to_cmyk(c, cms.settings().intent))
    })
}

/// Separated colours, for each of the colour settings they were separated with, the newest last.
type Separated = Vec<(Arc<Cms>, HashMap<[u32; 5], [f32; 4]>)>;

thread_local! {
    static SEPARATED: RefCell<Separated> = RefCell::default();
}

/// Inks → display sRGB through the working CMYK profile: a 17⁴ lookup table of XYZ, interpolated
/// quadrilinearly (inks mix close to linearly in light, and out-of-gamut colours are clipped
/// after interpolating, not before).
pub(crate) struct InkLut(CmykLut);

impl InkLut {
    fn build(cms: &Cms) -> Self {
        Self(CmykLut::build(|inks| {
            let [x, y, z] = lab::lab_to_xyz(cms.cmyk_display_lab(inks));
            [x, y, z, 0.0]
        }))
    }

    fn apply(&self, inks: [f32; 4]) -> [f32; 3] {
        let [x, y, z, _] = self.0.apply(inks);
        lab::xyz_to_srgb([x, y, z])
    }
}

/// Tables built for the colour settings they were built with, and their generations, the newest
/// last (see [`cached`]).
type Cached<T> = Mutex<Vec<(Arc<Cms>, Arc<T>, u64)>>;

/// How many tables each [`Cached`] keeps: documents drawn side by side through their own profiles
/// don't make them again and again.
const KEPT_TABLES: usize = 4;

/// The last generation handed out: images made with a table are cached under its generation (see
/// [`crate::images`]), and none is ever given to other colour settings or another profile.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// A conversion keeps its identity while its CMS is alive, even if a bounded LUT cache
/// evicts its tables. Derived pixels must remain addressable after such an eviction.
pub(crate) fn conversion_identity() -> u64 {
    identity_of(&cms::active())
}

/// [`conversion_identity`] of `cms`.
fn identity_of(cms: &Arc<Cms>) -> u64 {
    static OWNERS: Mutex<Vec<(Weak<Cms>, u64)>> = Mutex::new(Vec::new());
    let owner = Arc::downgrade(cms);
    let mut owners = OWNERS.lock().unwrap_or_else(|e| e.into_inner());
    owners.retain(|(c, _)| c.strong_count() > 0);
    if let Some((_, id)) = owners.iter().find(|(c, _)| c.ptr_eq(&owner)) {
        return *id;
    }
    let id = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    owners.push((owner, id));
    id
}

static DISPLAY: Cached<InkLut> = Mutex::new(Vec::new());
/// Screen colours → [`Ink::Cmy`] and [`Ink::K`] values (placed images).
static SEPARATE: Cached<[ProofLut; 2]> = Mutex::new(Vec::new());

/// The table in `slot` for the active colour settings, built by `build` when none is kept for
/// them, and its generation ([`identity_of`] those settings): a table built again for the same
/// settings gives the same pixels, so it keeps its generation.
fn cached<T>(slot: &Cached<T>, build: impl FnOnce(&Cms) -> T) -> (Arc<T>, u64) {
    let cms = cms::active();
    let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, t, g)) = s.iter().find(|(owner, _, _)| Arc::ptr_eq(owner, &cms)) {
        return (t.clone(), *g);
    }
    let t = Arc::new(build(&cms));
    let g = identity_of(&cms);
    if s.len() >= KEPT_TABLES {
        s.remove(0);
    }
    s.push((cms, t.clone(), g));
    (t, g)
}

/// A table [`proofed_lut`] made, with the color settings, proof setup and profiles generation it
/// was made for.
type ProofedLut = (Arc<Cms>, vectorcraft_color::cms::ProofSetup, u64, Arc<InkLut>);

/// The tables [`proofed_lut`] made last, the newest last.
static PROOFED: Mutex<Vec<ProofedLut>> = Mutex::new(Vec::new());

/// Ink amounts → their display sRGB as `proof` shows a CMYK color of those inks
/// ([`Cms::proof_color`]), for the active color settings and loaded profiles. Cached.
fn proofed_lut(proof: &vectorcraft_color::cms::ProofSetup) -> Arc<InkLut> {
    let (c, profiles) = (cms::active(), cms::profiles_generation());
    let mut kept = PROOFED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((.., t)) = kept.iter().find(|(o, p, g, _)| Arc::ptr_eq(o, &c) && p == proof && *g == profiles) {
        return t.clone();
    }
    let t = Arc::new(InkLut(CmykLut::build(|[cy, m, y, k]| {
        let [px, py, pz] = lab::srgb_to_xyz(c.proof_color(&Color::Cmyk { c: cy, m, y, k }, proof));
        [px, py, pz, 0.0]
    })));
    if kept.len() >= KEPT_TABLES {
        kept.remove(0);
    }
    kept.push((c, proof.clone(), profiles, t.clone()));
    t
}

/// Parallel ink conversion puts at least this many pixels in each band but the last.
const BAND_PIXELS: usize = 1 << 16;

/// Writes disjoint output bands, using the caller for the first band and any worker that could not start.
fn write_bands<T: Send>(out: &mut [T], size: usize, write: impl Fn(usize, &mut [T]) + Sync) -> usize {
    if size >= out.len() {
        write(0, out);
        return 1;
    }
    let mut unstarted = Vec::new();
    let used = std::thread::scope(|scope| {
        let mut parts = out.chunks_mut(size).enumerate();
        let first = parts.next();
        let write = &write;
        let mut used = 1;
        for (index, part) in parts {
            let at = index * size;
            match std::thread::Builder::new().spawn_scoped(scope, move || write(at, part)) {
                Ok(_) => used += 1,
                Err(_) => unstarted.push(at),
            }
        }
        if let Some((_, part)) = first {
            write(0, part);
        }
        used
    });
    for at in unstarted {
        let end = (at + size).min(out.len());
        write(at, &mut out[at..end]);
    }
    used
}

/// Proofs preserve their device's black instead of substituting vector black.
pub(crate) fn needs_black_coverage(opts: &RenderOptions) -> bool {
    opts.rich_black && crate::proof::preserving(opts).is_none()
}

/// Whether a pixel of the ink planes `cmy` and `k` holds black ink alone at 100%: the only pixels
/// [`compose`] darkens by their black coverage, so a picture without one needs no coverage pass.
pub(crate) fn holds_pure_black(cmy: &[u8], k: &[u8]) -> bool {
    let mut planes = cmy.as_chunks::<4>().0.iter().zip(k.as_chunks::<4>().0);
    planes.any(|(p, q)| p[3] > 0 && p[..3].iter().all(|v| *v >= p[3]) && q[3] > 0 && q[0] == 0)
}

/// The coverage pass paints complemented eligibility, with the same alpha and compositing as
/// the artwork: black for vector paints with pure black ink, white for other paints and all image pixels.
pub(crate) fn black_coverage(pixels: &[u8]) -> Vec<u8> {
    pixels.as_chunks::<4>().0.iter().map(|p| p[3].saturating_sub(p[0])).collect()
}

/// The picture of a CMYK document from its ink planes (premultiplied RGBA8 drawn with
/// [`Ink::Cmy`] and [`Ink::K`]): each pixel's inks shown through the working CMYK profile (pure
/// vector black as RGB black with [`RenderOptions::rich_black`]). Where only the `background` of `opts`
/// shows it keeps its exact screen colour. The pixels are split into bands of one size (the last can
/// be smaller): `threads` of them, or one per [`BAND_PIXELS`] pixels in the frame when that makes
/// fewer, and at least one. This thread composes the first band, and a thread of its own composes
/// each other band (this thread does when that one can't start). Returns the picture and the number
/// of threads that composed it.
pub(crate) fn compose(cmy: &[u8], k: &[u8], rich: &[u8], opts: &RenderOptions, threads: u16) -> (Vec<u8>, usize) {
    compose_as(cmy, k, rich, opts, threads)
}

/// Compose the ink planes straight into the requested frame pixel storage.
pub(crate) fn compose_as<P: crate::renderer::FramePixels>(cmy: &[u8], k: &[u8], rich: &[u8], opts: &RenderOptions, threads: u16) -> (P, usize) {
    // With a proof that preserves the numbers, the inks show as the proof's device shows them,
    // and the background as it shows white paper.
    let lut = match crate::proof::preserving(opts) {
        Some(p) => proofed_lut(p),
        None => cached(&DISPLAY, InkLut::build).0,
    };
    // Match the premultiplied bytes written beneath an empty pixel on each plane.
    let premultiplied = |rgba| {
        let mut pixel = [0; 4];
        crate::renderer::over_background(&mut pixel, rgba);
        pixel
    };
    let bg = opts
        .background
        .map(|b| (premultiplied(Ink::Cmy.fixed8(b)), premultiplied(Ink::K.fixed8(b)), premultiplied(crate::proof::under_art(opts, b))));
    let pixels = cmy.len().min(k.len()) / 4;
    let mut out = P::blank(pixels);
    let bands = (pixels / BAND_PIXELS).clamp(1, usize::from(threads).max(1));
    // A proof shows its device's black, not Appearance of Black's rich black.
    let rich_black = needs_black_coverage(opts);
    let size = pixels.div_ceil(bands).max(1) * 4;
    let used = write_bands(out.bytes_mut(), size, |at, part| {
        let end = at + part.len();
        let coverage = if rich_black { rich.get(at / 4..).unwrap_or_default() } else { &[] };
        compose_band(part, &cmy[at..end], &k[at..end], &lut, bg, coverage);
    });
    (out, used)
}

/// [`compose`] for one band: the pixels of `cmy` and `k` into `out`. `bg` is the background as
/// the [`Ink::Cmy`] and [`Ink::K`] planes paint it, and its screen color.
fn compose_band(out: &mut [u8], cmy: &[u8], k: &[u8], lut: &InkLut, bg: Option<([u8; 4], [u8; 4], [u8; 4])>, rich: &[u8]) {
    // Runs of one colour convert once.
    let mut last: Option<([u8; 9], [u8; 4])> = None;
    for (i, ((o, p), q)) in out.as_chunks_mut::<4>().0.iter_mut().zip(cmy.as_chunks::<4>().0).zip(k.as_chunks::<4>().0).enumerate() {
        let cover = rich.get(i).copied().unwrap_or(0);
        let key = [p[0], p[1], p[2], p[3], q[0], q[1], q[2], q[3], cover];
        *o = match (&last, &bg) {
            _ if p[3] == 0 => [0; 4],
            (Some((k0, v)), _) if *k0 == key => *v,
            (_, Some((bc, bk, b))) if cover == 0 && p == bc && q == bk => *b,
            _ => {
                let un = |v: u8, a: u8| if a == 0 { 1.0 } else { (v as f32 / a as f32).min(1.0) };
                let a = p[3];
                let inks = planes_cmyk([un(p[0], a), un(p[1], a), un(p[2], a)], un(q[0], q[3]));
                let rgb = lut.apply(inks);
                let rgb = if is_pure_black(inks) && a > 0 { rgb.map(|v| v * (1.0 - f32::from(cover.min(a)) / f32::from(a))) } else { rgb };
                let pm = |v: f32| (v.clamp(0.0, 1.0) * a as f32).round() as u8;
                let v = [pm(rgb[0]), pm(rgb[1]), pm(rgb[2]), a];
                last = Some((key, v));
                v
            }
        };
    }
}

/// Each pixel's ink amounts (C, M, Y, K bytes, 0 = no ink) from its ink planes (premultiplied
/// RGBA8 drawn with [`Ink::Cmy`] and [`Ink::K`]): a plane holds the complement of its inks, so
/// the ink is coverage minus plane value (partly covered pixels carry that much ink).
pub(crate) fn amounts(cmy: &[u8], k: &[u8]) -> Vec<u8> {
    cmy.as_chunks::<4>()
        .0
        .iter()
        .zip(k.as_chunks::<4>().0)
        .flat_map(|(p, q)| [p[3].saturating_sub(p[0]), p[3].saturating_sub(p[1]), p[3].saturating_sub(p[2]), q[3].saturating_sub(q[0])])
        .collect()
}

/// Converts opaque inks through `lut`, reusing the last color for runs of equal inks.
fn opaque_ink_pixel(lut: &InkLut) -> impl FnMut([u8; 4]) -> PremulRgba8 + '_ {
    let mut last: Option<([u8; 4], PremulRgba8)> = None;
    move |inks| {
        if let Some((_, pixel)) = last.filter(|(previous, _)| *previous == inks) {
            return pixel;
        }
        let [r, g, b] = lut.apply(inks.map(|v| v as f32 / 255.0)).map(q);
        let pixel = PremulRgba8 { r, g, b, a: 255 };
        last = Some((inks, pixel));
        pixel
    }
}

/// Straight ink amounts shown through `lut`, premultiplied by optional source alpha.
fn ink_pixels<'a>(inks: &'a [[u8; 4]], alpha: Option<&'a [u8]>, lut: &'a InkLut) -> impl Iterator<Item = PremulRgba8> + 'a {
    inks.iter().copied().map(opaque_ink_pixel(lut)).enumerate().map(move |(i, p)| {
        let a = alpha.map_or(255, |v| v[i]);
        if a == 255 {
            return p;
        }
        let premul = |v: u8| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
        PremulRgba8 { r: premul(p.r), g: premul(p.g), b: premul(p.b), a }
    })
}

/// Replaces inks with the opaque RGBA pixels they show through `lut`.
pub(crate) fn show_inks(inks: &mut [[u8; 4]], lut: &InkLut) {
    let threads = if cfg!(target_arch = "wasm32") { 1 } else { usize::from(crate::default_threads()).max(1) };
    let band = inks.len().div_ceil((inks.len() / BAND_PIXELS).clamp(1, threads)).max(1);
    write_bands(inks, band, |_, part| {
        let mut show = opaque_ink_pixel(lut);
        for inks in part {
            let p = show(*inks);
            *inks = [p.r, p.g, p.b, p.a];
        }
    });
}

/// Large native images use the renderer's worker setting. Workers all use the same immutable
/// transform, so the result is the same as converting the entire image on one thread.
fn inks_pixmap(inks: &Inks, alpha: Option<&[u8]>, lut: &InkLut, threads: u16) -> Option<Pixmap> {
    let (w, h) = (u16::try_from(inks.width).ok()?, u16::try_from(inks.height).ok()?);
    let inks = inks.data.as_chunks::<4>().0;
    let bands = if cfg!(target_arch = "wasm32") { 1 } else { (inks.len() / BAND_PIXELS).clamp(1, usize::from(threads).max(1)) };
    let data = if bands == 1 {
        ink_pixels(inks, alpha, lut).collect()
    } else {
        let mut data = vec![PremulRgba8 { r: 0, g: 0, b: 0, a: 0 }; inks.len()];
        let band = inks.len().div_ceil(bands);
        write_bands(&mut data, band, |at, part| {
            let end = at + part.len();
            for (out, pixel) in part.iter_mut().zip(ink_pixels(&inks[at..end], alpha.map(|a| &a[at..end]), lut)) {
                *out = pixel;
            }
        });
        data
    };
    Some(Pixmap::from_parts(data, w, h))
}

/// The working CMYK profile's display table (what CMYK images show through) and its generation.
pub(crate) fn display_lut() -> (Arc<InkLut>, u64) {
    cached(&DISPLAY, InkLut::build)
}

/// An image's content key and the key of the CMYK profile it embeds
/// ([`vectorcraft_doc::links::hash_bytes`] and length; none when it embeds none).
type EmbeddedProfile = (Arc<str>, Option<Arc<str>>);

/// What [`source_profile`] found in images, the newest last.
static EMBEDDED: Mutex<Vec<EmbeddedProfile>> = Mutex::new(Vec::new());

/// How many images [`EMBEDDED`] remembers.
const KEPT_EMBEDDED: usize = 256;

/// A source conversion retained by image keys, independently of table residency.
/// Equality and hashing use its unique generation; the registry shares it for a profile and CMS.
pub(crate) struct SourceProfile {
    active: Arc<Cms>,
    profile: Arc<str>,
    own: Cms,
    generation: u64,
}

impl std::fmt::Debug for SourceProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SourceProfile").field(&self.generation).finish()
    }
}

impl PartialEq for SourceProfile {
    fn eq(&self, other: &Self) -> bool {
        self.generation == other.generation
    }
}
impl Eq for SourceProfile {}
impl std::hash::Hash for SourceProfile {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&self.generation, state);
    }
}

/// Weak entries do not keep profiles alive after their image keys have gone.
static SOURCES: Mutex<Vec<Weak<SourceProfile>>> = Mutex::new(Vec::new());
/// Failed conversions are bounded too, and do not keep inactive color settings alive.
#[derive(Default)]
struct FailedSources(Vec<(Weak<Cms>, Arc<str>)>);

impl FailedSources {
    fn contains(&self, active: &Arc<Cms>, profile: &Arc<str>) -> bool {
        let active = Arc::downgrade(active);
        self.0.iter().any(|(c, p)| c.ptr_eq(&active) && p == profile)
    }

    fn insert(&mut self, active: &Arc<Cms>, profile: Arc<str>) {
        self.0.retain(|(c, _)| c.strong_count() != 0);
        if self.contains(active, &profile) {
            return;
        }
        if self.0.len() >= KEPT_EMBEDDED {
            self.0.remove(0);
        }
        self.0.push((Arc::downgrade(active), profile));
    }
}

static FAILED_SOURCES: Mutex<FailedSources> = Mutex::new(FailedSources(Vec::new()));

#[cfg(test)]
thread_local! {
    static SOURCE_VALIDATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Only the most recent sampled tables are retained; keys retain the conversion, not the table.
static SOURCE: Mutex<Vec<(u64, Arc<InkLut>)>> = Mutex::new(Vec::new());

impl SourceProfile {
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// The CMS address and profile used to find this conversion in the registry.
    pub(crate) fn registry_key(&self) -> (*const Cms, &str) {
        (Arc::as_ptr(&self.active), &self.profile)
    }

    pub(crate) fn table(&self) -> Arc<InkLut> {
        let find = |kept: &[(u64, Arc<InkLut>)]| kept.iter().find(|(g, _)| *g == self.generation).map(|(_, t)| t.clone());
        if let Some(t) = find(&SOURCE.lock().unwrap_or_else(|e| e.into_inner())) {
            return t;
        }
        let made = Arc::new(InkLut::build(&self.own));
        let mut kept = SOURCE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = find(&kept) {
            return t;
        }
        if kept.len() >= KEPT_TABLES {
            kept.remove(0);
        }
        kept.push((self.generation, made.clone()));
        made
    }
}

/// Select the embedded conversion once per profile and active CMS. Image keys keep its identity
/// alive across table evictions. Merely looking up retained pixels does not sample a table.
/// Missing or unusable profiles use the working conversion instead.
pub(crate) fn source_profile(blob: &ImageBlob, content: &Arc<str>) -> Option<Arc<SourceProfile>> {
    let known = EMBEDDED.lock().unwrap_or_else(|e| e.into_inner()).iter().rev().find(|(c, _)| c == content).map(|(_, p)| p.clone());
    let (profile, icc) = match known {
        Some(profile) => (profile?, None),
        None => {
            // Read outside the lock.
            let icc = blob.cmyk_icc_profile();
            let profile: Option<Arc<str>> = icc.as_ref().map(|b| format!("{}:{}", vectorcraft_doc::links::hash_bytes(b), b.len()).into());
            let mut kept = EMBEDDED.lock().unwrap_or_else(|e| e.into_inner());
            if kept.len() >= KEPT_EMBEDDED {
                kept.remove(0);
            }
            kept.push((content.clone(), profile.clone()));
            drop(kept);
            (profile?, icc)
        }
    };
    let active = cms::active();
    let find = |kept: &[Weak<SourceProfile>]| kept.iter().filter_map(Weak::upgrade).find(|s| Arc::ptr_eq(&s.active, &active) && s.profile == profile);
    if let Some(s) = find(&SOURCES.lock().unwrap_or_else(|e| e.into_inner())) {
        return Some(s);
    }
    if FAILED_SOURCES.lock().unwrap_or_else(|e| e.into_inner()).contains(&active, &profile) {
        return None;
    }
    // Parse outside the registry lock. Sampling is deferred until pixels need conversion.
    let icc = icc.or_else(|| blob.cmyk_icc_profile())?;
    #[cfg(test)]
    SOURCE_VALIDATIONS.with(|count| count.set(count.get() + 1));
    let own = match active.with_cmyk_icc(&icc) {
        Ok(own) => own,
        Err(_) => {
            FAILED_SOURCES.lock().unwrap_or_else(|e| e.into_inner()).insert(&active, profile);
            return None;
        }
    };
    let mut kept = SOURCES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = find(&kept) {
        return Some(s);
    }
    kept.retain(|s| s.strong_count() != 0);
    let source = Arc::new(SourceProfile { active, profile, own, generation: GENERATION.fetch_add(1, Ordering::Relaxed) + 1 });
    kept.push(Arc::downgrade(&source));
    Some(source)
}

/// Recover the exact conversion retained by the key, even after its table was evicted or the
/// active CMS changed. Working-profile images continue to use the working display table.
fn shown_lut(key: &ImageKey) -> Arc<InkLut> {
    key.source.as_ref().map_or_else(|| display_lut().0, |s| s.table())
}

/// The table that the CMYK image of pixels `key` is shown through; `None` for any other image.
pub(crate) fn key_lut(key: &ImageKey) -> Option<Arc<InkLut>> {
    (key.luts.0 != 0).then(|| shown_lut(key))
}

/// The key of the inks behind image pixels `key`, C, M, Y and K in place of red, green, blue and alpha.
/// They are kept for an image whose inks are read in parts ([`vectorcraft_doc::cmyk::InkRows`]): every
/// way it is shown uses the same ones.
pub(crate) fn raw_key(key: &ImageKey) -> ImageKey {
    ImageKey { raw_inks: true, tint: None, ink: Ink::Display, luts: (0, 0), source: None, plates: 0, ..key.clone() }
}

/// The inks behind image pixels ([`sized_key_inks`]).
#[derive(Debug)]
pub(crate) enum KeyInks {
    /// Read from the image for these pixels.
    Read(Inks),
    /// Kept with the images ([`raw_key`]).
    Kept(Arc<Pixmap>),
}

impl KeyInks {
    /// Their width and height.
    pub(crate) fn size(&self) -> (u32, u32) {
        match self {
            Self::Read(inks) => (inks.width, inks.height),
            Self::Kept(pm) => (pm.width().into(), pm.height().into()),
        }
    }

    /// The inks of pixel `i`, counted along the rows.
    fn get(&self, i: usize) -> Option<[u8; 4]> {
        match self {
            Self::Read(inks) => inks.data.as_chunks::<4>().0.get(i).copied(),
            Self::Kept(pm) => pm.data().get(i).map(|p| [p.r, p.g, p.b, p.a]),
        }
    }

    /// The inks of each pixel, row by row.
    pub(crate) fn iter(&self) -> impl Iterator<Item = [u8; 4]> + '_ {
        (0..).map_while(|i| self.get(i))
    }
}

/// [`key_inks`] of CMYK image `blob` when its inks are read in parts: those kept for a tile of its file,
/// or the inks at [`crate::paint::reduced_size`], read now if they aren't kept, halved to `key`'s mip.
/// `None` for an image whose inks are read whole. An error when a tile's inks aren't kept, or when those
/// of the image can't be read now; it is recorded for the output key `want`.
fn part_inks(key: &ImageKey, blob: &ImageBlob, want: &ImageKey) -> Option<Result<Arc<Pixmap>, TooLarge>> {
    let raw = raw_key(key);
    if let Some(inks) = crate::blobs::lookup(&raw, true) {
        return Some(Ok(inks));
    }
    // Only files read in parts have tiles of their own.
    if key.tile.is_some() {
        return key.own_grid.then(|| {
            crate::paint::refuse_inks_for_room(want);
            Err(TooLarge)
        });
    }
    let full = ImageKey { mip: 0, ..raw.clone() };
    let mut inks = match crate::blobs::lookup(&full, true) {
        Some(inks) => inks,
        None => match crate::paint::decode_inks(&blob.bytes, None)? {
            Ok(inks) => images::store().insert(full, Arc::new(inks)),
            Err(why) => {
                crate::paint::note_undecoded_inks(want, why);
                return Some(Err(TooLarge));
            }
        },
    };
    if key.mip == 0 {
        return Some(Ok(inks));
    }
    // The first half, and the half made of it while both are held.
    let half = u64::from(inks.width().div_ceil(2)) * u64::from(inks.height().div_ceil(2));
    if !crate::paint::fits_beside_pinned(half * 5) {
        crate::paint::refuse_inks_for_room(want);
        return Some(Err(TooLarge));
    }
    for _ in 0..key.mip {
        inks = Arc::new(images::half(&inks));
    }
    Some(Ok(images::store().insert(raw, inks)))
}

/// An image's straight inks, with their alpha when its file has one.
type StraightInks = (Inks, Option<Vec<u8>>);

/// The [`StraightInks`] of CMYK image `blob`. `None` for other images and inks that can't be read;
/// an error when there isn't enough memory for them.
fn straight_inks(blob: &ImageBlob) -> Result<Option<StraightInks>, TooLarge> {
    match vectorcraft_doc::cmyk::extra_samples_tiff_inks(&blob.bytes) {
        Ok(Some((inks, alpha))) => Ok(Some((inks, Some(alpha)))),
        Ok(None) => Ok(blob.try_cmyk()?.map(|inks| (inks, None))),
        Err(TooLarge::MESSAGE) => Err(TooLarge),
        Err(_) => Ok(None),
    }
}

/// The pixels of CMYK image `blob`: its inks shown through `lut`. `None` for other images, and an
/// error when there isn't enough memory for the inks.
pub(crate) fn cmyk_pixmap(blob: &ImageBlob, lut: &InkLut, threads: u16) -> Result<Option<Pixmap>, TooLarge> {
    Ok(straight_inks(blob)?.and_then(|(inks, alpha)| inks_pixmap(&inks, alpha.as_deref(), lut, threads)))
}

thread_local! {
    /// The conversions kept for each [`CmykProfiles`] in force on this thread, the innermost last.
    static KEPT_SOURCES: RefCell<Vec<Vec<Arc<SourceProfile>>>> = const { RefCell::new(Vec::new()) };
}

/// While it lives, [`cmyk_rgba`] keeps the conversions of the last few embedded profiles it used on
/// this thread, so the images of an export that embed the same profile don't each read it, and find
/// its table while that is among the last few sampled ([`keep_cmyk_profiles`]).
#[must_use = "the profiles are kept until this is dropped"]
pub struct CmykProfiles(std::marker::PhantomData<*const ()>);

/// Keep the embedded CMYK profiles of the images an export converts until the result is dropped.
pub fn keep_cmyk_profiles() -> CmykProfiles {
    KEPT_SOURCES.with_borrow_mut(|kept| kept.push(Vec::new()));
    CmykProfiles(std::marker::PhantomData)
}

impl Drop for CmykProfiles {
    fn drop(&mut self) {
        KEPT_SOURCES.with_borrow_mut(Vec::pop);
    }
}

/// Keep `source` for the innermost [`CmykProfiles`], for as many conversions as tables are kept.
fn keep_source(source: &Arc<SourceProfile>) {
    KEPT_SOURCES.with_borrow_mut(|kept| {
        if let Some(kept) = kept.last_mut().filter(|kept| !kept.contains(source)) {
            if kept.len() >= KEPT_TABLES {
                kept.remove(0);
            }
            kept.push(source.clone());
        }
    });
}

/// The width and height of an image, and its pixels as straight RGBA8.
type SizedRgba = (u32, u32, Vec<u8>);

/// CMYK image `blob` as the canvas shows it without a proof: its size and its pixels as straight
/// RGBA8 in sRGB. Its inks show through the working CMYK profile, or with `embedded` through the
/// profile the image embeds when that one is usable, as an RGB document draws an image with
/// [`vectorcraft_doc::NodeExtras::embedded_profile`]. `None` for other images and for inks that can't be read;
/// an error when there isn't enough memory for them.
pub fn cmyk_rgba(blob: &ImageBlob, embedded: bool) -> Result<Option<SizedRgba>, TooLarge> {
    if !blob.is_cmyk() {
        return Ok(None);
    }
    let source = embedded.then(|| source_profile(blob, &images::blob_id(blob).content)).flatten();
    let own = source.is_some();
    if let Some(source) = &source {
        keep_source(source);
    }
    let lut = source.map_or_else(|| display_lut().0, |s| s.table());
    let Some((inks, alpha)) = straight_inks(blob)? else { return Ok(None) };
    // The pixels take the place of the inks, so a large image is held once.
    let Inks { width, height, mut data } = inks;
    let pixels = data.len() / 4;
    let threads = if cfg!(target_arch = "wasm32") { 1 } else { usize::from(crate::default_threads()).max(1) };
    let band = pixels.div_ceil((pixels / BAND_PIXELS).clamp(1, threads)).max(1) * 4;
    write_bands(&mut data, band, |at, part| {
        // Runs of one color convert once.
        let mut last: Option<([u8; 4], [u8; 3])> = None;
        for (i, px) in part.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let [r, g, b] = match last {
                Some((inks, rgb)) if inks == *px => rgb,
                _ => {
                    let rgb = lut.apply(px.map(|v| f32::from(v) / 255.0)).map(q);
                    last = Some((*px, rgb));
                    rgb
                }
            };
            *px = [r, g, b, alpha.as_ref().map_or(255, |a| a.get(at / 4 + i).copied().unwrap_or(255))];
        }
    });
    vectorcraft_doc::source_icc::note_ink_preview(own);
    Ok(Some((width, height, data)))
}

/// CMYK image `blob` with a preview of the pixels [`cmyk_rgba`] gives it, which takes the place of
/// the one it has ([`ImageBlob::with_shown_proxy`]). `None` for other images, a DCS file's plates, an
/// image no larger than a preview and inks that can't be read, those of a TIFF that passes the limit
/// for one image with its alpha included; an error when there isn't enough memory for them.
pub fn with_ink_preview(blob: &ImageBlob, embedded: bool) -> Result<Option<ImageBlob>, TooLarge> {
    let larger = blob.header_size().is_some_and(|(w, h)| w.max(h) > vectorcraft_doc::links::PROXY_SIZE);
    if !larger || !blob.is_cmyk() || blob.is_separated() {
        return Ok(None);
    }
    let Some(shown) = cmyk_rgba(blob, embedded)? else { return Ok(None) };
    let previewed = ImageBlob { proxy: None, ..blob.clone() }.with_shown_proxy(shown);
    Ok(previewed.proxy.is_some().then_some(previewed))
}

/// Whether image pixels `key` are a CMYK image's inks as shown (not adjusted or greyscale), so
/// they paint those inks ([`key_inks`]).
pub(crate) fn shows_own_inks(key: &ImageKey) -> bool {
    key.luts.0 != 0 && key.adjust.is_none() && !key.grey
}

/// The ink amounts behind image pixels `key` when they are CMYK image `blob`'s inks as shown (not
/// adjusted or greyscale): its straight inks, halved as its pixels are to `key`'s mip.
/// Alpha weights the reduction; opaque images use [`images::half_inks`]. `None` for other pixels,
/// and an error when there isn't enough memory for the inks.
pub(crate) fn key_inks(key: &ImageKey, blob: Option<&ImageBlob>) -> Result<Option<Inks>, TooLarge> {
    let Some(blob) = blob.filter(|_| shows_own_inks(key)) else { return Ok(None) };
    let Some(straight) = straight_inks(blob)? else { return Ok(None) };
    let halved = (0..key.mip).try_fold(straight, |(inks, alpha), _| match alpha {
        Some(alpha) => half_alpha_inks(&inks, &alpha).map(|(inks, alpha)| (inks, Some(alpha))),
        None => images::half_inks(&inks).map(|inks| (inks, None)),
    });
    Ok(halved.map(|(inks, _)| inks))
}

/// Reduce straight inks with the same repeated edge pixels as image mips. Invisible inks
/// carry no weight; alpha is averaged separately, as it is for premultiplied display pixels.
fn half_alpha_inks(inks: &Inks, alpha: &[u8]) -> Option<(Inks, Vec<u8>)> {
    let (w, h) = (inks.width as usize, inks.height as usize);
    let (ow, oh) = (w.div_ceil(2), h.div_ceil(2));
    let mut data = Vec::with_capacity(ow * oh * 4);
    let mut opacity = Vec::with_capacity(ow * oh);
    for y in 0..oh {
        for x in 0..ow {
            let indices =
                [(2 * x, 2 * y), (2 * x + 1, 2 * y), (2 * x, 2 * y + 1), (2 * x + 1, 2 * y + 1)].map(|(x, y)| y.min(h - 1) * w + x.min(w - 1));
            let weight: u32 = indices.iter().map(|&i| u32::from(alpha[i])).sum();
            for c in 0..4 {
                let sum: u32 = indices.iter().map(|&i| u32::from(inks.data[4 * i + c]) * u32::from(alpha[i])).sum();
                data.push((sum + weight / 2).checked_div(weight).unwrap_or(0) as u8);
            }
            opacity.push(((weight + 2) / 4) as u8);
        }
    }
    Some((Inks::new(ow as u32, oh as u32, data)?, opacity))
}

/// The separation tables of placed images ([`Ink::Cmy`], [`Ink::K`]) and their generation.
fn separation() -> (Arc<[ProofLut; 2]>, u64) {
    cached(&SEPARATE, |cms| {
        let intent = cms.settings().intent;
        [Ink::Cmy, Ink::K].map(|ink| ProofLut::build(|rgb| ink.plane(cms.srgb_to_cmyk(rgb, intent))))
    })
}

/// The key of image pixels `key` painted as `plane` with the separation tables of `generation`.
fn plane_key(key: &ImageKey, plane: Ink, generation: u64) -> ImageKey {
    ImageKey { ink: plane, luts: (key.luts.0, generation), ..key.clone() }
}

/// The key [`ink_image`] gives image pixels `key` painted with `ink`.
pub(crate) fn ink_key(key: &ImageKey, ink: Ink) -> ImageKey {
    if ink.darkness().is_some() {
        let generation = if matches!(ink.base(), Ink::Display | Ink::RichBlack | Ink::Proofed(_)) { 0 } else { separation().1 };
        plane_key(key, ink, generation)
    } else if matches!(ink, Ink::Display | Ink::RichBlack | Ink::Proofed(_)) {
        key.clone()
    } else {
        plane_key(key, ink, separation().1)
    }
}

/// [`key_inks`] for pixels of `size`. `None` when the inks have another size (pixels decoded
/// reduced), read from the file's header without reading them. An error when there isn't enough
/// memory for the inks: the image then counts as one there was no room for, since separating its
/// display pixels instead would change its inks. The refusal is recorded for the output key `want`.
pub(crate) fn sized_key_inks(key: &ImageKey, blob: Option<&ImageBlob>, size: (u16, u16), want: &ImageKey) -> Result<Option<KeyInks>, TooLarge> {
    let size = (u32::from(size.0), u32::from(size.1));
    if let Some(inks) = blob.filter(|_| shows_own_inks(key)).and_then(|blob| part_inks(key, blob, want)) {
        return Ok(Some(KeyInks::Kept(inks?)).filter(|inks| inks.size() == size));
    }
    let halved = |side: u32| (0..key.mip).fold(side, |side, _| side.div_ceil(2));
    if blob.and_then(ImageBlob::header_size).is_some_and(|(w, h)| (halved(w), halved(h)) != size) {
        return Ok(None);
    }
    if !blob.filter(|_| shows_own_inks(key)).is_none_or(|blob| crate::blobs::deep_inks_fit(blob, 1)) {
        crate::paint::refuse_inks_for_room(want);
        return Err(TooLarge);
    }
    let inks = key_inks(key, blob).inspect_err(|_| crate::paint::refuse_inks(&key.content))?;
    Ok(inks.map(KeyInks::Read).filter(|inks| inks.size() == size))
}

/// Color-adjusted image pixels, cached separately for each source adjustment and output plane.
/// `None` when there isn't enough memory for the inks behind them ([`sized_key_inks`]).
fn darkened_image(key: &ImageKey, pm: &Arc<Pixmap>, ink: Ink, amount: f32, blob: Option<&ImageBlob>, touch: bool) -> Option<(ImageKey, Arc<Pixmap>)> {
    let want = ink_key(key, ink);
    let hit = {
        let mut s = images::store();
        if touch { s.get(&want) } else { s.peek(&want) }
    };
    if let Some(p) = hit {
        return Some((want, p));
    }
    let base = ink.base();
    let display = matches!(base, Ink::Display | Ink::RichBlack | Ink::Proofed(_));
    // Fully darkened pixels are black whatever their inks.
    let raw_cmyk = if ink.black_endpoint() { None } else { sized_key_inks(key, blob, (pm.width(), pm.height()), &want).ok()? };
    let sep = (!display).then(separation);
    // Through the table the pixels were shown with: the image's own profile's, or the working one.
    let shown = (display && raw_cmyk.is_some()).then(|| shown_lut(key));
    let mut out = Pixmap::new(pm.width(), pm.height());
    for (i, (o, p)) in out.data_mut().iter_mut().zip(pm.data()).enumerate() {
        if p.a == 0 {
            continue;
        }
        let rgb = if ink.black_endpoint() {
            // Like the other pixels, a proofed black stays in display space; the plates proof it.
            if display { Ink::Display } else { base }.rgb(&Color::gray(1.0))
        } else if let Some(raw) = raw_cmyk.as_ref().and_then(|inks| inks.get(i)) {
            let mut inks = raw.map(|v| f32::from(v) / 255.0);
            inks[3] = (inks[3] + amount).min(1.0);
            if base == Ink::RichBlack && is_pure_black(inks) {
                [0.0; 3]
            } else if let Some(lut) = &shown {
                lut.apply(inks)
            } else {
                base.plane(inks)
            }
        } else {
            let rgb = [p.r, p.g, p.b].map(|v| (f32::from(v) / f32::from(p.a) - amount).clamp(0.0, 1.0));
            if let Some((luts, _)) = &sep { luts[(base == Ink::K) as usize].apply(rgb) } else { rgb }
        };
        let [r, g, b] = rgb.map(|v| (v.clamp(0.0, 1.0) * f32::from(p.a)).round() as u8);
        *o = PremulRgba8 { r, g, b, a: p.a };
    }
    let out = images::store().insert(want.clone(), Arc::new(out));
    Some((want, out))
}

/// Image pixels `pm` (cached as `key`, from `blob` when it is a document's image as it is) as
/// painted with `ink`, cached with the images, and their key. `None` when there isn't enough memory
/// for the inks behind them ([`sized_key_inks`]).
pub(crate) fn ink_image(key: &ImageKey, pm: &Arc<Pixmap>, ink: Ink, blob: Option<&ImageBlob>, touch: bool) -> Option<(ImageKey, Arc<Pixmap>)> {
    if ink.base() == Ink::BlackCoverage {
        let want = ink_key(key, ink);
        let hit = {
            let mut store = images::store();
            if touch { store.get(&want) } else { store.peek(&want) }
        };
        if let Some(pixels) = hit {
            return Some((want, pixels));
        }
        let mut pixels = Pixmap::new(pm.width(), pm.height());
        for (out, source) in pixels.data_mut().iter_mut().zip(pm.data()) {
            *out = PremulRgba8 { r: source.a, g: source.a, b: source.a, a: source.a };
        }
        let pixels = images::store().insert(want.clone(), Arc::new(pixels));
        return Some((want, pixels));
    }
    if let Some(amount) = ink.darkness() {
        return darkened_image(key, pm, ink, amount, blob, touch);
    }
    if matches!(ink, Ink::Display | Ink::RichBlack | Ink::Proofed(_)) {
        return Some((key.clone(), pm.clone()));
    }
    let (luts, generation) = separation();
    let keyed = |plane: Ink| plane_key(key, plane, generation);
    let want = keyed(ink);
    let hit = {
        let mut s = images::store();
        if touch { s.get(&want) } else { s.peek(&want) }
    };
    if let Some(p) = hit {
        return Some((want, p));
    }
    // CMYK images (shown through the display table) paint their own inks; the others are separated.
    let inks = sized_key_inks(key, blob, (pm.width(), pm.height()), &want).ok()?;
    let planes = [Ink::Cmy, Ink::K].map(|plane| {
        let mut out = Pixmap::new(pm.width(), pm.height());
        if let Some(inks) = &inks {
            for ((o, p), source) in out.data_mut().iter_mut().zip(inks.iter()).zip(pm.data()) {
                let a = source.a;
                let [r, g, b] = plane.plane(p.map(|v| v as f32 / 255.0)).map(|v| (v.clamp(0.0, 1.0) * f32::from(a)).round() as u8);
                *o = PremulRgba8 { r, g, b, a };
            }
            return Arc::new(out);
        }
        let lut = &luts[(plane == Ink::K) as usize];
        for (o, s) in out.data_mut().iter_mut().zip(pm.data()) {
            let a = s.a;
            if a == 0 {
                continue;
            }
            let un = |v: u8| (v as f32 / a as f32).min(1.0);
            let [r, g, b] = lut.apply([un(s.r), un(s.g), un(s.b)]).map(|v| (v.clamp(0.0, 1.0) * a as f32).round() as u8);
            *o = PremulRgba8 { r, g, b, a };
        }
        Arc::new(out)
    });
    let [cmy, k] = planes;
    let mut s = images::store();
    let cmy = s.insert(keyed(Ink::Cmy), cmy);
    let k = s.insert(keyed(Ink::K), k);
    Some((want, if ink == Ink::K { k } else { cmy }))
}

/// Composited working CMYK inks as display sRGB, using the canvas's cached lookup table
/// for the active color settings. Rich-black eligibility is applied by the caller.
pub fn display_inks(inks: [f32; 4]) -> [f32; 3] {
    display_lut().0.apply(inks)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shadow darkened from an RGB or Lab color shows that much less of each display channel,
    /// also under a working RGB space other than sRGB.
    #[test]
    fn a_darkened_color_shows_as_worked_out_under_a_wide_working_space() {
        use vectorcraft_color::cms;
        let settings = cms::ColorSettings { rgb: cms::PROPHOTO_RGB.into(), ..Default::default() };
        cms::with_active(std::sync::Arc::new(Cms::new(&settings).unwrap()), || {
            for c in [Color::rgb(0.5, 0.3, 0.4), Color::lab(60.0, 30.0, 20.0)] {
                let want = c.to_rgb().map(|v| (v - 0.2).max(0.0));
                let got = Ink::darkened_color(&c, 0.2, false).to_rgb();
                assert!((0..3).all(|i| (got[i] - want[i]).abs() < 1.0 / 255.0), "{c:?}: {got:?}, not {want:?}");
            }
        });
    }

    #[test]
    fn parallel_cmyk_conversion_matches_serial_with_and_without_alpha() {
        let (w, h) = (673u32, 355u32);
        let pixels = (w * h) as usize;
        let mut data = Vec::with_capacity(pixels * 4);
        let mut alpha = Vec::with_capacity(pixels);
        for i in 0..pixels {
            let group = i / 7;
            data.extend([group as u8, (3 * group) as u8, (group / 13) as u8, (group / 97) as u8]);
            alpha.push((i * 17) as u8);
        }
        let inks = Inks::new(w, h, data).unwrap();
        let lut = InkLut::build(&cms::active());
        for alpha in [None, Some(alpha.as_slice())] {
            let serial = inks_pixmap(&inks, alpha, &lut, 0).unwrap();
            let parallel = inks_pixmap(&inks, alpha, &lut, 3).unwrap();
            assert_eq!((parallel.width(), parallel.height()), (w as u16, h as u16));
            assert_eq!(parallel.data(), serial.data());
        }
    }

    fn tagged_image(icc: Option<&[u8]>) -> Result<ImageBlob, String> {
        use crate::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
        let data = [0, 255, 0, 0].repeat(16 * 16);
        let image = Image { width: 16, height: 16, data: &data, photometric: Photometric::Separated, samples: 4, bits: 8, alpha: false };
        let bytes = write(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc, xmp: None })?;
        Ok(ImageBlob::new("image/tiff", bytes))
    }

    /// Synthetic CMYK TIFFs exercise both alpha associations and the native ink planes.
    #[test]
    fn cmyk_canvas_preserves_alpha_in_display_planes_and_mips() {
        use crate::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
        for associated in [false, true] {
            let data = [255, 0, 0, 0, 9, 0, 0, 0, 0, 128, 9, 128, 0, 0, 0, 255, 9, 255];
            let image = Image { width: 3, height: 1, data: &data, photometric: Photometric::Separated, samples: 6, bits: 8, alpha: true };
            let mut bytes =
                write(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None }).unwrap();
            // An unused extra sample followed by named alpha, matching native retained inks.
            let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
            let count = u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()) as usize;
            let at = (0..count).map(|i| ifd + 2 + i * 12).find(|&i| u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap()) == 338).unwrap();
            bytes[at + 4..at + 8].copy_from_slice(&2u32.to_le_bytes());
            bytes[at + 8..at + 10].copy_from_slice(&0u16.to_le_bytes());
            bytes[at + 10..at + 12].copy_from_slice(&(if associated { 1u16 } else { 2 }).to_le_bytes());
            let blob = ImageBlob::new("image/tiff", bytes);
            let (key, pm) = crate::blobs::blob_pixmap_with(&blob, false, false, 0).unwrap();
            assert_eq!(pm.data().iter().map(|p| p.a).collect::<Vec<_>>(), [0, 128, 255]);
            let raw = key_inks(&key, Some(&blob)).unwrap().unwrap();
            assert_eq!(raw.data[7], if associated { 255 } else { 128 });
            for plane in [Ink::Cmy, Ink::K, Ink::K.darkened(0.2)] {
                let (_, pixels) = ink_image(&key, &pm, plane, Some(&blob), false).unwrap();
                assert_eq!(pixels.data().iter().map(|p| p.a).collect::<Vec<_>>(), [0, 128, 255]);
                assert_eq!(pixels.data().len(), 3);
                assert!(pixels.data().iter().all(|p| p.r <= p.a && p.g <= p.a && p.b <= p.a));
            }
            let proof = cms::ProofSetup { target: cms::ProofTarget::WorkingCmyk, preserve_numbers: true, ..Default::default() };
            let lut = crate::proof::plate_lut(&RenderOptions { proof: Some(proof), ..Default::default() }, &Document::new(3.0, 1.0)).unwrap();
            let (_, proofed) = crate::proof::plate_image(&lut, &key, &pm, Some(&blob), false).unwrap();
            assert_eq!(proofed.data().iter().map(|p| p.a).collect::<Vec<_>>(), [0, 128, 255]);
            assert_eq!(proofed.data().len(), 3);
            assert!(proofed.data().iter().all(|p| p.r <= p.a && p.g <= p.a && p.b <= p.a));
            let mip = ImageKey { mip: 1, ..key.clone() };
            let small = Arc::new(images::half(&pm));
            let raw = key_inks(&mip, Some(&blob)).unwrap().unwrap();
            assert_eq!(&raw.data[..4], &[0, 0, 0, if associated { 255 } else { 128 }], "clear cyan cannot tint the black mip");
            let (_, plate) = ink_image(&mip, &small, Ink::K, Some(&blob), false).unwrap();
            assert_eq!(plate.data().iter().map(|p| p.a).collect::<Vec<_>>(), small.data().iter().map(|p| p.a).collect::<Vec<_>>());
            let (_, warm) = ink_image(&key, &pm, Ink::K, Some(&blob), true).unwrap();
            assert_eq!(warm.data()[0].a, 0, "cached plates keep transparency");
            let broken = ImageBlob::new("image/tiff", blob.bytes[..blob.bytes.len() - 8].to_vec());
            assert!(vectorcraft_doc::cmyk::extra_samples_tiff_inks(&broken.bytes).is_err());
            assert!(cmyk_pixmap(&broken, &InkLut::build(&cms::active()), 0).unwrap().is_none(), "unreadable alpha is refused");
            assert!(key_inks(&key, Some(&broken)).unwrap().is_none());
        }
        let clear = Inks::new(3, 1, [255, 0, 0, 0].repeat(3)).unwrap();
        let (clear, alpha) = half_alpha_inks(&clear, &[0; 3]).unwrap();
        assert_eq!(clear.data.len(), 8);
        assert!(clear.data.iter().all(|v| *v == 0));
        assert_eq!(alpha, [0; 2]);
        let (clear, alpha) = half_alpha_inks(&clear, &alpha).unwrap();
        assert_eq!((clear.width, clear.height), (1, 1));
        assert_eq!(alpha, [0]);
        let opaque = tagged_image(None).unwrap();
        let lut = InkLut::build(&cms::active());
        let opaque_pixels = cmyk_pixmap(&opaque, &lut, 0).unwrap().unwrap();
        assert_eq!(opaque_pixels.data().len(), 16 * 16);
        assert!(opaque_pixels.data().iter().all(|p| p.a == 255));
        assert!(cmyk_pixmap(&ImageBlob::new("image/tiff", b"broken".to_vec()), &lut, 0).unwrap().is_none());
    }

    #[test]
    fn embedded_profile_eviction_keeps_pixels_and_mips() {
        let active = Arc::new(Cms::new(&cms::ColorSettings::default()).unwrap());
        cms::with_active(active, || {
            let mut icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap().to_vec();
            let mut retained = Vec::new();
            // Distinct profile IDs, identical transforms. More profiles than the table cache holds.
            for id in 0..=KEPT_TABLES {
                icc[84] = id as u8;
                let blob = tagged_image(Some(&icc)).unwrap();
                let (key, pm) = crate::blobs::blob_pixmap_with(&blob, true, false, 0).unwrap();
                let (mip, half) = crate::blobs::image_mip(key.clone(), pm.clone(), craft_geom::Affine::scale(4.0));
                assert!(mip.mip > 0);
                retained.push((blob, key, pm, mip, half));
            }
            assert_eq!(retained.len(), KEPT_TABLES + 1);
            for (blob, key, pm, mip, half) in &retained {
                SOURCE.lock().unwrap().retain(|(g, _)| *g != key.luts.0);
                let again = crate::blobs::blob_key_with(blob, true).0;
                assert_eq!(&again, key, "table eviction must not change pixel identity");
                assert!(Arc::ptr_eq(&crate::blobs::lookup(&again, false).unwrap(), pm));
                let again_mip = ImageKey { mip: mip.mip, ..again };
                assert!(Arc::ptr_eq(&crate::blobs::lookup(&again_mip, false).unwrap(), half));
                assert_ne!(crate::blobs::blob_key_with(blob, false).0, *key);
                assert!(!SOURCE.lock().unwrap().iter().any(|(g, _)| *g == key.luts.0), "key lookup must not rebuild an evicted table");
                let mut doc = Document::new(16.0, 16.0);
                doc.images.insert("img".into(), blob.clone());
                let image = vectorcraft_doc::ImageObject {
                    key: "img".into(),
                    width: 16,
                    height: 16,
                    xf: craft_geom::Affine::IDENTITY,
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                let mut node = vectorcraft_doc::Node::new(doc.alloc_id(), vectorcraft_doc::NodeKind::Image(Box::new(image)));
                node.extras_mut().embedded_profile = true;
                doc.insert(Some(doc.layers[0].id), 0, node).unwrap();
                let opts = RenderOptions { image_mips: true, ..Default::default() };
                let expected = Renderer::new().render(&doc, 4, 4, craft_geom::Affine::scale(0.25), &opts).pixels;
                let kept = RenderOptions { kept_images_only: true, ..opts };
                let drawn = Renderer::new().render(&doc, 4, 4, craft_geom::Affine::scale(0.25), &kept).pixels;
                assert_eq!(drawn, expected, "retained mips must draw instead of pending boxes");
                assert!(!SOURCE.lock().unwrap().iter().any(|(g, _)| *g == key.luts.0), "retained rendering must not resample the table");
            }
            let (blob, key, _, _, _) = &retained[0];
            let changed = Arc::new(Cms::new(&cms::ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() }).unwrap());
            cms::with_active(changed, || assert_ne!(crate::blobs::blob_key_with(blob, true).0, *key));
        });
    }

    #[test]
    fn embedded_profile_darkening_recovers_an_evicted_table() {
        let active = Arc::new(Cms::new(&cms::ColorSettings::default()).unwrap());
        cms::with_active(active, || {
            let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
            let blob = tagged_image(Some(&icc)).unwrap();
            let (key, pm) = crate::blobs::blob_pixmap_with(&blob, true, false, 0).unwrap();
            // Deterministically evict this conversion between key selection and darkening.
            SOURCE.lock().unwrap().retain(|(g, _)| *g != key.luts.0);
            let changed = Arc::new(Cms::new(&cms::ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() }).unwrap());
            cms::with_active(changed, || {
                let (_, dark) = ink_image(&key, &pm, Ink::Display.darkened(0.25), Some(&blob), false).unwrap();
                let want = cms::active().with_cmyk_icc(&icc).unwrap().cmyk_to_srgb([0.0, 1.0, 0.0, 0.25], false).map(q);
                let got = dark.data()[0];
                for (g, w) in [got.r, got.g, got.b].into_iter().zip(want) {
                    assert!(g.abs_diff(w) <= 3, "embedded conversion lost: {g} vs {w}");
                }
                let (_, warm) = ink_image(&key, &pm, Ink::Display.darkened(0.25), Some(&blob), false).unwrap();
                assert!(Arc::ptr_eq(&dark, &warm));
                let (working_key, working) = crate::blobs::blob_pixmap_with(&blob, false, false, 0).unwrap();
                let (_, working_dark) = ink_image(&working_key, &working, Ink::Display.darkened(0.25), Some(&blob), false).unwrap();
                assert_ne!(dark.data(), working_dark.data());
            });
        });
    }

    #[test]
    fn embedded_profile_registry_shares_live_conversions_without_retaining_them() {
        let active = Arc::new(Cms::new(&cms::ColorSettings::default()).unwrap());
        cms::with_active(active, || {
            let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
            let blob = tagged_image(Some(&icc)).unwrap();
            let content = images::blob_id(&blob).content;
            let source = source_profile(&blob, &content).unwrap();
            let duplicate_blob = tagged_image(Some(&icc)).unwrap();
            let duplicate = source_profile(&duplicate_blob, &images::blob_id(&duplicate_blob).content).unwrap();
            assert!(Arc::ptr_eq(&source, &duplicate));
            let other_icc = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
            let other_blob = tagged_image(Some(&other_icc)).unwrap();
            let other = source_profile(&other_blob, &images::blob_id(&other_blob).content).unwrap();
            assert_ne!(source.generation, other.generation, "different profiles must not share conversion identity");
            let magenta = [0.0, 1.0, 0.0, 0.0];
            assert_ne!(source.own.cmyk_to_srgb(magenta, false), other.own.cmyk_to_srgb(magenta, false));
            let generation = source.generation;
            let weak = Arc::downgrade(&source);
            let _table = source.table();
            drop(duplicate);
            drop(source);
            assert!(weak.upgrade().is_none(), "neither registry nor sampled tables retain conversions");
            let recreated = source_profile(&blob, &content).unwrap();
            assert_ne!(recreated.generation, generation, "an expired conversion cannot reuse unrelated pixel keys");
        });
    }

    #[test]
    fn image_key_id_survives_embedded_conversion_recreation() {
        let active = Arc::new(Cms::new(&cms::ColorSettings::default()).unwrap());
        cms::with_active(active, || {
            let mut icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap().to_vec();
            icc[84..96].copy_from_slice(b"image-key-id");
            let blob = tagged_image(Some(&icc)).unwrap();
            let (id, generation) = {
                let key = crate::blobs::blob_key_with(&blob, true).0;
                (key.id(), key.source.as_ref().unwrap().generation())
            };
            let key = crate::blobs::blob_key_with(&blob, true).0;
            assert_ne!(key.source.as_ref().unwrap().generation(), generation);
            assert_eq!(key.id(), id);

            let other_icc = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
            let other_blob = tagged_image(Some(&other_icc)).unwrap();
            let other = source_profile(&other_blob, &images::blob_id(&other_blob).content).unwrap();
            let other_profile = ImageKey { luts: (other.generation(), key.luts.1), source: Some(other), ..key.clone() };
            let no_source = ImageKey { luts: (0, key.luts.1), source: None, ..key };
            assert_ne!(other_profile.id(), id);
            assert_ne!(no_source.id(), id);
        });
    }

    /// Images that embed the same profile share its conversion while an export keeps the profiles,
    /// and it is released with them.
    #[test]
    fn an_export_reads_a_profile_its_images_share_once() {
        let active = Arc::new(Cms::new(&cms::ColorSettings::default()).unwrap());
        cms::with_active(active, || {
            let icc = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
            let image = |inks: [u8; 4]| ImageBlob::cmyk_tiff_with_icc(&Inks::new(1, 1, inks.to_vec()).unwrap(), Some(&icc)).unwrap();
            let read = |inks: [[u8; 4]; 2]| {
                let before = SOURCE_VALIDATIONS.get();
                for inks in inks {
                    assert!(cmyk_rgba(&image(inks), true).unwrap().is_some());
                }
                SOURCE_VALIDATIONS.get() - before
            };
            let kept = keep_cmyk_profiles();
            assert_eq!(read([[10, 0, 0, 0], [20, 0, 0, 0]]), 1);
            assert_eq!(read([[30, 0, 0, 0], [40, 0, 0, 0]]), 0);
            drop(kept);
            assert_eq!(read([[50, 0, 0, 0], [60, 0, 0, 0]]), 2, "nothing stays behind");
        });
    }

    fn unusable_profile() -> Vec<u8> {
        let mut broken = vec![0u8; 400];
        broken[..4].copy_from_slice(&400u32.to_be_bytes());
        broken[12..16].copy_from_slice(b"prtr");
        broken[16..20].copy_from_slice(b"CMYK");
        broken[20..24].copy_from_slice(b"Lab ");
        broken[36..40].copy_from_slice(b"acsp");
        broken
    }

    #[test]
    fn embedded_profile_failure_skips_revalidation_for_cached_pixels() {
        let active = Arc::new(Cms::new(&cms::ColorSettings::default()).unwrap());
        let blob = tagged_image(Some(&unusable_profile())).unwrap();
        cms::with_active(active, || {
            SOURCE_VALIDATIONS.with(|count| count.set(0));
            let (key, pixels) = crate::blobs::blob_pixmap_with(&blob, true, false, 0).unwrap();
            assert_eq!(SOURCE_VALIDATIONS.with(std::cell::Cell::get), 1);
            for image in [&blob, &tagged_image(Some(&unusable_profile())).unwrap()] {
                let again = crate::blobs::blob_key_with(image, true).0;
                assert_eq!(again, key);
                assert!(Arc::ptr_eq(&crate::blobs::lookup(&again, false).unwrap(), &pixels));
            }
            assert_eq!(SOURCE_VALIDATIONS.with(std::cell::Cell::get), 1, "cached fallback pixels must not revalidate their failed profile");
            let other = Arc::new(Cms::new(&cms::ColorSettings::default()).unwrap());
            cms::with_active(other, || {
                assert!(crate::blobs::blob_key_with(&blob, true).0.source.is_none());
            });
            assert_eq!(SOURCE_VALIDATIONS.with(std::cell::Cell::get), 2, "a different CMS must validate independently");
            crate::blobs::blob_key_with(&blob, true);
            assert_eq!(SOURCE_VALIDATIONS.with(std::cell::Cell::get), 2, "returning to the original CMS must reuse its failure");
            let mut different = unusable_profile();
            different[84] = 1;
            let different = tagged_image(Some(&different)).unwrap();
            assert!(crate::blobs::blob_key_with(&different, true).0.source.is_none());
            assert_eq!(SOURCE_VALIDATIONS.with(std::cell::Cell::get), 3, "a different profile must validate independently");
            crate::blobs::blob_key_with(&blob, true);
            assert_eq!(SOURCE_VALIDATIONS.with(std::cell::Cell::get), 3);
        });
    }

    #[test]
    fn embedded_profile_failures_are_bounded_and_release_settings() {
        let active = Arc::new(Cms::new(&cms::ColorSettings::default()).unwrap());
        let weak = Arc::downgrade(&active);
        let mut failed = FailedSources::default();
        let first: Arc<str> = "first".into();
        failed.insert(&active, first.clone());
        for _ in 0..KEPT_EMBEDDED {
            failed.insert(&active, first.clone());
        }
        assert_eq!(failed.0.len(), 1, "duplicate failures must not evict other profiles");
        for i in 0..KEPT_EMBEDDED {
            failed.insert(&active, i.to_string().into());
        }
        assert!(!failed.contains(&active, &first), "the oldest failure must be evicted");
        assert!(failed.0.len() <= KEPT_EMBEDDED);
        assert!(failed.contains(&active, &Arc::from((KEPT_EMBEDDED - 1).to_string())));
        drop(active);
        assert!(weak.upgrade().is_none(), "negative results must not retain color settings");
        let active = Arc::new(Cms::new(&cms::ColorSettings::default()).unwrap());
        failed.insert(&active, first);
        assert_eq!(failed.0.len(), 1, "expired settings must be pruned");
    }

    #[test]
    fn embedded_profile_missing_or_unusable_uses_working_pixels() {
        let broken = unusable_profile();
        let malformed = tagged_image(Some(&broken)).unwrap();
        assert_eq!(malformed.cmyk_icc_profile().as_deref(), Some(broken.as_slice()));
        for icc in [None, Some(broken.as_slice())] {
            let blob = tagged_image(icc).unwrap();
            let (selected, pixels) = crate::blobs::blob_pixmap_with(&blob, true, false, 0).unwrap();
            let (working, expected) = crate::blobs::blob_pixmap_with(&blob, false, false, 0).unwrap();
            assert_eq!(selected, working);
            assert!(selected.source.is_none());
            assert!(Arc::ptr_eq(&pixels, &expected));
        }
    }

    /// Equal plane values do not make eligible vector ink part of the screen background.
    #[test]
    fn background_shortcut_keeps_vector_black_coverage() {
        let cmy = [255; 4];
        let k = [0, 0, 0, 255];
        let background = [40, 40, 40, 255];
        let lut = InkLut::build(&cms::active());
        let mut out = vec![0; 12];
        compose_band(&mut out, &cmy.repeat(3), &k.repeat(3), &lut, Some((cmy, k, background)), &[0, 255, 0]);
        assert_eq!(&out[..4], &background, "screen background stays exact");
        assert_eq!(&out[4..8], &[0, 0, 0, 255], "vector ink still gets rich black");
        assert_eq!(&out[8..], &background, "the next background pixel keeps its own source");
    }

    #[test]
    fn image_black_eligibility_preserves_alpha_without_claiming_vector_coverage() {
        let key = ImageKey {
            content: Arc::from("image-black-eligibility"),
            adjust: None,
            grey: false,
            tint: None,
            ink: Ink::Display,
            source: None,
            luts: (0, 0),
            plates: 0,
            mip: 0,
            tile: None,
            stack: 0,
            own_grid: false,
            raw_inks: false,
        };
        let source = Arc::new(Pixmap::from_parts(
            vec![PremulRgba8 { r: 200, g: 80, b: 40, a: 255 }, PremulRgba8 { r: 100, g: 40, b: 20, a: 128 }, PremulRgba8 { r: 0, g: 0, b: 0, a: 0 }],
            3,
            1,
        ));
        for ink in [Ink::BlackCoverage, Ink::BlackCoverage.darkened(1.0)] {
            let (cold_key, cold) = ink_image(&key, &source, ink, None, false).unwrap();
            let (warm_key, warm) = ink_image(&key, &source, ink, None, true).unwrap();
            assert_eq!(cold_key, warm_key);
            assert!(Arc::ptr_eq(&cold, &warm), "cached eligibility is reused");
            for (pixel, original) in cold.data().iter().zip(source.data()) {
                assert_eq!(pixel.a, original.a, "image alpha survives");
                assert_eq!([pixel.r, pixel.g, pixel.b], [original.a; 3], "an image never contributes eligible vector black");
            }
            let coverage = black_coverage(cold.data_as_u8_slice());
            assert_eq!(coverage.len(), source.data().len(), "one coverage value per source pixel");
            assert!(coverage.iter().all(|v| *v == 0));
        }
        assert_ne!(source.data()[0].r, source.data()[0].a, "the original pixels stay colored");
    }

    #[test]
    fn darkness_image_cache_keeps_amount_and_coverage() {
        let key = ImageKey {
            content: Arc::from("darkness-rgb-cache-regression"),
            adjust: None,
            grey: false,
            tint: None,
            ink: Ink::Display,
            source: None,
            luts: (0, 0),
            plates: 0,
            mip: 0,
            tile: None,
            stack: 0,
            own_grid: false,
            raw_inks: false,
        };
        let pm =
            Arc::new(Pixmap::from_parts(vec![PremulRgba8 { r: 204, g: 102, b: 51, a: 255 }, PremulRgba8 { r: 102, g: 51, b: 26, a: 128 }], 2, 1));
        let (k25, p25) = ink_image(&key, &pm, Ink::Display.darkened(0.25), None, false).unwrap();
        let (k50, p50) = ink_image(&key, &pm, Ink::Display.darkened(0.5), None, false).unwrap();
        assert_ne!(k25, k50);
        assert_eq!((p25.data()[0].r, p25.data()[0].g, p25.data()[0].b), (140, 38, 0));
        assert_eq!((p25.data()[1].r, p25.data()[1].g, p25.data()[1].b, p25.data()[1].a), (70, 19, 0, 128));
        assert_eq!((p50.data()[0].r, p50.data()[0].g, p50.data()[0].b), (77, 0, 0));
        let (_, warm) = ink_image(&key, &pm, Ink::Display.darkened(0.25), None, false).unwrap();
        assert_eq!(p25.data(), warm.data());
        assert_eq!(pm.data()[0].r, 204, "source pixels remain unchanged");
    }

    /// A fully darkened image drawn with a proof that preserves the colors' numbers shows black as
    /// that proof shows it: proofed once, as its other darkened pixels are.
    #[test]
    fn a_proofed_black_endpoint_image_is_proofed_once() {
        // Simulate Black Ink shows black as a gray, so a second proof would lighten it again.
        let proof = cms::ProofSetup { target: cms::ProofTarget::WorkingCmyk, preserve_numbers: true, simulate_black: true, ..Default::default() };
        let (ink, _hold) = proofed_ink(&proof);
        let dark = ink.darkened(1.0);
        assert!(dark.black_endpoint());
        let key = ImageKey {
            content: Arc::from("proofed-black-endpoint-regression"),
            adjust: None,
            grey: false,
            tint: None,
            ink: Ink::Display,
            source: None,
            luts: (0, 0),
            plates: 0,
            mip: 0,
            tile: None,
            stack: 0,
            own_grid: false,
            raw_inks: false,
        };
        let pm = Arc::new(Pixmap::from_parts(vec![PremulRgba8 { r: 204, g: 102, b: 51, a: 255 }], 1, 1));
        let (k, p) = ink_image(&key, &pm, dark, None, false).unwrap();
        let doc = Document::new(10.0, 10.0);
        let Some(lut) = crate::proof::ink_plate_lut(dark, &doc) else { panic!("a preserving proof has plate tables") };
        let (_, shown) = crate::proof::plate_image(&lut, &k, &p, None, false).unwrap();
        // A pixel darkened to black in display space, proofed once.
        let want = cms::active().proof_srgb([0.0; 3], &proof).map(|v| (v * 255.0).round() as i32);
        let px = shown.data()[0];
        let got = [px.r, px.g, px.b].map(i32::from);
        // test-lint: allow all-unguarded both sides are three-element arrays
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() <= 2), "{got:?} vs {want:?}");
    }

    /// Documents drawn in turn through their own settings each keep their table. One made again,
    /// after the tables of other settings took its place, keeps its generation, so images made with
    /// the first one are found under the same keys.
    #[test]
    fn tables_of_color_settings_are_kept_side_by_side_and_keep_their_generations() {
        // Tables of this test alone, each the number of tables made so far.
        let slot: Cached<usize> = Mutex::new(Vec::new());
        let made = std::cell::Cell::new(0);
        let table = |c: &Arc<Cms>| {
            cms::with_active(c.clone(), || {
                let (table, generation) = cached(&slot, |_| {
                    made.set(made.get() + 1);
                    made.get()
                });
                (*table, generation)
            })
        };
        let settings: Vec<_> = (0..=KEPT_TABLES).map(|_| Arc::new(Cms::new(&cms::ColorSettings::default()).unwrap())).collect();
        let (a, b) = (&settings[0], &settings[1]);
        let (first_a, first_b) = (table(a), table(b));
        assert_eq!((first_a.0, first_b.0), (1, 2), "each settings get their own table");
        assert_ne!(first_a.1, first_b.1);
        assert_eq!((table(a), table(b)), (first_a, first_b), "neither is made again");
        for other in &settings[2..] {
            table(other);
        }
        assert_eq!(table(a), (KEPT_TABLES + 2, first_a.1), "made again, with its generation");
    }

    #[test]
    fn the_ink_table_matches_the_profile() {
        let cms = cms::active();
        let lut = InkLut::build(&cms);
        let (mut worst, mut worst_dark) = (0.0f32, 0.0f32);
        // Between the grid points (where interpolation errs most) and on them.
        for i in 0..=20 {
            for j in 0..=20 {
                let inks = [i as f32 / 20.0, j as f32 / 20.0, ((i * 7 + j * 3) % 21) as f32 / 20.0, ((i + j * 5) % 21) as f32 / 20.0];
                let (a, b) = (lut.apply(inks), cms.cmyk_to_srgb(inks, false));
                let err = (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max);
                // Builds darker than the press's black point clip at 0 in one or more XYZ channels,
                // so the grid interpolates across that clip in the darkest levels.
                if b.iter().all(|v| *v < 0.05) {
                    worst_dark = worst_dark.max(err);
                } else {
                    worst = worst.max(err);
                }
            }
        }
        // Within two 8-bit levels: far below a visible difference.
        assert!(worst * 255.0 < 2.5, "worst error {} levels", worst * 255.0);
        assert!(worst_dark * 255.0 < 5.0, "worst error near black {} levels", worst_dark * 255.0);
    }

    #[test]
    fn cmyk_images_show_through_the_profile_and_paint_their_own_inks() {
        use craft_geom::{Affine, Rect, shapes};
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{Appearance, ImageObject, Node, NodeKind};

        use crate::Renderer;

        let ink = [0u8, 102, 255, 25];
        let mut d = Document::new_with_mode(20.0, 10.0, ColorMode::Cmyk);
        d.images.insert("img".into(), ImageBlob::cmyk_tiff(&Inks::new(2, 2, ink.repeat(4)).unwrap()).unwrap());
        let l = d.layers[0].id;
        let im =
            ImageObject { key: "img".into(), width: 2, height: 2, xf: Affine::scale(5.0), link: None, placement: Default::default(), pixels: None };
        let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        d.insert(Some(l), 0, n).unwrap();
        // The same inks as a fill beside it.
        let fill = Color::cmyk(0.0, 0.4, 1.0, 25.0 / 255.0);
        let n =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 0.0, 20.0, 10.0)), Appearance::basic(Paint::solid(fill), Paint::None, 0.0));
        d.insert(Some(l), 1, n).unwrap();
        let mut r = Renderer::new();
        let region = Rect::new(0.0, 0.0, 20.0, 10.0);
        let shown = r.render_region(&d, region, 1.0, true).pixels;
        let at = |px: &[u8], x: usize| px[(5 * 20 + x) * 4..][..4].to_vec();
        let (image, fill) = (at(&shown, 5), at(&shown, 15));
        let diffs: Vec<u8> = image.iter().zip(&fill).map(|(a, b)| a.abs_diff(*b)).collect();
        assert_eq!(diffs.len(), 4, "{image:?} vs {fill:?}");
        assert!(diffs.iter().all(|&g| g <= 2), "{image:?} vs {fill:?}");
        // CMYK exports draw ink amounts: the image's own.
        let inks = r.render_region_inks(&d, region, 1.0, &RenderOptions::default());
        let drawn = at(&inks, 5);
        let diffs: Vec<u8> = drawn.iter().zip(ink).map(|(a, b)| a.abs_diff(b)).collect();
        assert_eq!(diffs.len(), 4, "{drawn:?}");
        assert!(diffs.iter().all(|&g| g <= 1), "{drawn:?}");
    }

    #[test]
    fn fixed_colours_and_paper() {
        // White is paper on both planes; the display plane keeps screen colours exactly.
        assert_eq!(Ink::Cmy.fixed8([255; 4]), [255; 4]);
        assert_eq!(Ink::K.fixed8([255; 4]), [255; 4]);
        assert_eq!(Ink::Display.fixed8([12, 34, 56, 78]), [12, 34, 56, 78]);
        assert_eq!(Ink::K.rgb(&Color::gray(0.25)), [0.75; 3]);
        assert_eq!(Ink::Cmy.rgb(&Color::cmyk(0.1, 0.2, 0.3, 0.4)), [0.9, 0.8, 0.7]);
    }
}
