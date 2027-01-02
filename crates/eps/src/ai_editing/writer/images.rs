//! Images: embedded ones as a raster with its samples, linked ones as a placed file with a preview
//! (see [`crate::ai_editing`] for the form).

use std::borrow::Cow;
#[cfg(test)]
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, FillRule, PathData, Rect, Shape};
use vectorcraft_color::cms::{self, IccProfile, ProfileKind};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::cmyk::{Inks, TooLarge};
use vectorcraft_doc::source_icc::{SampleProfile, Scratch, rgba_in_srgb, source_profile};
use vectorcraft_doc::{Document, FillLayer, ImageBlob, ImageObject, LinkInfo, Node, NodeKind};
use vectorcraft_eps_read::ai_editing::OPAQUE_INK_KEY;

use super::super::program::{PAYLOAD, Payloads};
use super::copies::link_text;
use super::{Writer, Xy};
use crate::ai_ops::{self, matrix};
use crate::ps;

pub(in crate::ai_editing) const IMAGES: &str = "images that can't be decoded or have more than 33,554,432 pixels are written as their outlines filled mid gray in the editing data for other apps";
pub(in crate::ai_editing) const IMAGE_DEPTH: &str = "images of 16 bits a channel are written at 8 bits a channel in the editing data for other apps";
pub(in crate::ai_editing) const IMAGE_INKS: &str =
    "CMYK images whose inks there isn't enough memory for are written in RGB in the editing data for other apps";
pub(in crate::ai_editing) const COLORIZED: &str =
    "some images colorized with a process color are written as images of that color, no longer colorized, in the editing data for other apps";
pub(in crate::ai_editing) const COLORIZED_OVERPRINT: &str =
    "the overprint of images written in the process color that colorizes them is left out of the editing data for other apps";
pub(in crate::ai_editing) const COLORIZED_LINKS: &str = "linked colorized images are written without that color in the editing data for other apps";
pub(in crate::ai_editing) const LINKS_EMBEDDED_OLDER: &str =
    "linked images are written as embedded images in the editing data for other apps in the form of versions 14 to 16";
pub(in crate::ai_editing) const LINKS_EMBEDDED: &str =
    "linked images in opacity masks, pattern tiles and symbols are written as embedded images in the editing data for other apps";

pub(in crate::ai_editing) const IMAGE_DATA: &str = "copies of images past 512 MB of image data in all are left out of the editing data for other apps, with the opacity masks they are in, and fills of patterns that hold them are written mid gray";

/// The most bytes of image data (samples and placed files' previews) the copies of images may bring
/// the data to: half of what the reader decompresses. The first copy of each image is written past
/// it too.
const MAX_IMAGE_DATA: usize = 512 << 20;
/// What ends the `XI` line before an image's samples.
const RASTER_LEAD: &[u8] = b"\r\n";

/// The most pixels an image is written with: as many as the reader reads.
pub(super) const MAX_PIXELS: u64 = 1 << 25;
/// The longer side of a placed file's preview at most (a smaller image's preview is its own
/// pixels): the files users sent have previews 256 pixels wide.
const PREVIEW_SIDE: u32 = 256;
/// What starts the line of an image's samples: `XI` and its payload, then `%%EndData`.
pub(super) const SAMPLES_LINE: &str = "XI\u{1}";

/// An image's pixels as the data holds them, and what they lost of the image's ([`Samples::of`]).
pub(super) type Read = Arc<(Samples, Lost)>;

/// What the pixels the data holds of an image lost.
#[derive(Clone, Copy, Default)]
pub(super) struct Lost {
    /// The image had 16 bits a channel ([`IMAGE_DEPTH`]).
    depth: bool,
    /// There wasn't enough memory for a CMYK image's inks, so they are RGB ([`IMAGE_INKS`]).
    inks: bool,
}

/// The most bytes of samples a save keeps read ([`SampleCache`]): color and alpha together.
const KEPT_SAMPLE_BYTES: usize = 256 << 20;
/// The part of [`KEPT_SAMPLE_BYTES`] past which an image is let go of once it is written whole in its
/// own colors (64 MiB): most images are placed once, and the pixels of one that comes again are
/// taken back from the program ([`Whole::read`]).
const PLACED_ONCE_PART: usize = 4;
/// The most images whose samples a save keeps read ([`SampleCache`]), those that can't be read
/// included.
const KEPT_IMAGES: usize = 256;

#[cfg(test)]
thread_local! {
    /// How many times [`Samples::of`] has read an image on this thread.
    pub(in crate::ai_editing) static SAMPLE_READS: Cell<usize> = const { Cell::new(0) };
    /// Whether [`Writer::samples`] keeps only the image read last on this thread, to compare its
    /// file with the one [`SampleCache`] gives.
    pub(in crate::ai_editing) static LAST_SAMPLES_ONLY: Cell<bool> = const { Cell::new(false) };
    /// The bytes of samples and the images [`SampleCache`] keeps at most on this thread.
    pub(in crate::ai_editing) static SAMPLE_LIMITS: Cell<(usize, usize)> = const { Cell::new((KEPT_SAMPLE_BYTES, KEPT_IMAGES)) };
    /// The most bytes of samples and images a [`SampleCache`] kept on this thread, and whether one
    /// held an image beside them.
    pub(in crate::ai_editing) static SAMPLES_KEPT: Cell<(usize, usize, bool)> = const { Cell::new((0, 0, false)) };
    /// The bytes of image data copies of images may bring the data to on this thread.
    pub(in crate::ai_editing) static IMAGE_DATA_LIMIT: Cell<usize> = const { Cell::new(MAX_IMAGE_DATA) };
}

/// The bytes of image data copies of images may bring the data to.
#[cfg(not(test))]
pub(super) const fn max_image_data() -> usize {
    MAX_IMAGE_DATA
}

#[cfg(test)]
pub(super) fn max_image_data() -> usize {
    IMAGE_DATA_LIMIT.with(Cell::get)
}

/// The bytes of samples and the images [`SampleCache`] keeps at most.
#[cfg(not(test))]
const fn sample_limits() -> (usize, usize) {
    (KEPT_SAMPLE_BYTES, KEPT_IMAGES)
}

#[cfg(test)]
fn sample_limits() -> (usize, usize) {
    SAMPLE_LIMITS.with(Cell::get)
}

/// The images read during a save and their pixels ([`Samples::of`], `None` when they can't be
/// read), so that an image placed again is read once: up to [`KEPT_IMAGES`] images and
/// [`KEPT_SAMPLE_BYTES`] of samples, and beside them the image read last that they have no room
/// for. An image is known by the address of its data and its MIME type; each entry keeps the
/// image, so no other data takes that address while the entry is kept. An image whose own pixels
/// are written in one place and those in the document's RGB profile in another is read for each.
#[derive(Default)]
pub(super) struct SampleCache {
    /// By the address of the image's data, each image with that data and its pixels.
    kept: HashMap<usize, Vec<Kept>>,
    /// How many images `kept` holds.
    images: usize,
    /// The bytes of samples `kept` holds.
    bytes: usize,
    /// The image read last that `kept` had no room for, and its pixels.
    last: Option<Kept>,
}

/// The profiles that `doc` is assigned, or the active ones when it has none.
pub(super) fn image_profiles(doc: &Document) -> Arc<cms::Cms> {
    let [rgb, cmyk] = [&doc.color_profiles.rgb, &doc.color_profiles.cmyk].map(|name| name.as_deref().map(cms::canonical_name));
    if rgb.is_some() || cmyk.is_some() { cms::for_document(rgb, cmyk) } else { cms::active() }
}

/// An image a [`SampleCache`] keeps.
struct Kept {
    blob: ImageBlob,
    /// Its pixels were read into the document's RGB profile.
    in_profile: bool,
    read: Option<Read>,
}

impl Kept {
    /// Whether this is the image `blob`, the same data and MIME type, read `in_profile` or not.
    fn is(&self, blob: &ImageBlob, in_profile: bool) -> bool {
        Arc::ptr_eq(&self.blob.bytes, &blob.bytes) && self.blob.mime == blob.mime && self.in_profile == in_profile
    }
}

impl SampleCache {
    /// The pixels kept for `blob`, when it was read, `in_profile` or not.
    fn get(&self, blob: &ImageBlob, in_profile: bool) -> Option<Option<Read>> {
        let kept = self.kept.get(&(Arc::as_ptr(&blob.bytes) as usize)).and_then(|v| v.iter().find(|k| k.is(blob, in_profile)));
        kept.or(self.last.as_ref().filter(|k| k.is(blob, in_profile))).map(|k| k.read.clone())
    }

    /// Keep `read`, the pixels of `blob`, read `in_profile` or not: with the others while both limits
    /// allow, else beside them in place of the image read last.
    fn keep(&mut self, blob: &ImageBlob, in_profile: bool, read: Option<Read>) {
        let size = sample_bytes(&read);
        let (most_bytes, most_images) = sample_limits();
        let new = Kept { blob: blob.clone(), in_profile, read };
        match self.bytes.checked_add(size).filter(|b| *b <= most_bytes) {
            Some(bytes) if self.images < most_images => {
                self.bytes = bytes;
                self.images += 1;
                self.kept.entry(Arc::as_ptr(&blob.bytes) as usize).or_default().push(new);
            }
            _ => self.last = Some(new),
        }
        #[cfg(test)]
        SAMPLES_KEPT.with(|k| {
            let (b, n, last) = k.get();
            k.set((b.max(self.bytes), n.max(self.images), last || self.last.is_some()));
        });
    }

    /// Drops the pixels of `blob`, read `in_profile` or not, which the program holds now, when much is
    /// kept ([`PLACED_ONCE_PART`]). The image read last stays.
    fn let_go(&mut self, blob: &ImageBlob, in_profile: bool) {
        if self.bytes <= sample_limits().0 / PLACED_ONCE_PART {
            return;
        }
        let Some(same_data) = self.kept.get_mut(&(Arc::as_ptr(&blob.bytes) as usize)) else { return };
        let Some(i) = same_data.iter().position(|k| k.is(blob, in_profile)) else { return };
        let kept = same_data.swap_remove(i);
        self.bytes = self.bytes.saturating_sub(sample_bytes(&kept.read));
        self.images = self.images.saturating_sub(1);
    }
}

/// The bytes of samples `read` holds: color and alpha together.
fn sample_bytes(read: &Option<Read>) -> usize {
    read.as_deref().map_or(0, |(s, _)| s.bytes())
}

/// An image written whole ([`Writer::image`]).
pub(super) struct Whole {
    /// The image's data, kept so that no other data takes its address.
    data: Arc<Vec<u8>>,
    /// The indices of its copies' samples in [`Writer::payloads`].
    copies: Vec<usize>,
    /// A copy that holds the image's own colors.
    own: Option<OwnColors>,
}

/// A copy of an image whose samples in the program are the image's own, or those in the document's
/// RGB profile ([`Whole::own`]).
struct OwnColors {
    /// The index of its samples in [`Writer::payloads`].
    payload: usize,
    /// They were read into the document's RGB profile ([`Samples::of`]).
    in_profile: bool,
    mime: String,
    /// The image's pixels without their bytes, with an empty alpha channel when they have one.
    like: Samples,
    /// What the pixels lost of the image's.
    lost: Lost,
}

impl Whole {
    /// The pixels of `blob`, read `in_profile` or not, as `payloads` holds them, when a copy is that
    /// image in its own colors.
    fn read(&self, blob: &ImageBlob, in_profile: bool, payloads: &Payloads) -> Option<Read> {
        let same = |own: &&OwnColors| Arc::ptr_eq(&self.data, &blob.bytes) && own.mime == blob.mime && own.in_profile == in_profile;
        let own = self.own.as_ref().filter(same)?;
        let like = &own.like;
        let pixels = like.width as usize * like.height as usize;
        let colors = pixels * usize::from(channels(like.kind));
        // As `raster` lays them out: the lead, the colors, the alpha channel.
        let lead = RASTER_LEAD.len();
        let mut color = payloads.bytes(own.payload)?;
        if color.len() != lead + colors + if like.alpha.is_some() { pixels } else { 0 } {
            return None;
        }
        let alpha = color.split_off(lead + colors);
        color.drain(..lead);
        let samples = Samples { color, alpha: like.alpha.is_some().then_some(alpha), ..like.without_bytes() };
        Some(Arc::new((samples, own.lost)))
    }

    /// Takes the copies whose samples are `emptied` out. Is one left?
    pub(super) fn keeps_a_copy(&mut self, emptied: &HashSet<usize>) -> bool {
        self.copies.retain(|i| !emptied.contains(i));
        self.own = self.own.take().filter(|own| !emptied.contains(&own.payload));
        !self.copies.is_empty()
    }
}

/// Images written as placed files, by the address of their data: the data and the indices of their
/// copies in [`Writer::payloads`].
pub(super) type Written = HashMap<usize, (Arc<Vec<u8>>, Vec<usize>)>;

/// A copy of an image written as the part of it that its regions show ([`Writer::image`]).
pub(super) struct Windowed {
    /// Where its raster is in the body.
    at: std::ops::Range<usize>,
    /// The index of its samples in [`Writer::payloads`].
    payload: usize,
    /// The image's pixels.
    samples: Read,
    /// What places the image's whole pixel grid in the document.
    xf: Affine,
}

/// An image's pixels as the data holds them.
pub(super) struct Samples {
    /// `/DeviceGray`, `/DeviceRGB` or `/DeviceCMYK`.
    space: &'static str,
    /// The image type of `XI` (§8.1): 1 gray, 3 RGB, 4 CMYK.
    kind: u8,
    width: u32,
    height: u32,
    /// The color samples, 8 bits each, rows from the top.
    color: Vec<u8>,
    /// The alpha channel, a byte a pixel, when a pixel isn't opaque.
    alpha: Option<Vec<u8>>,
    form: Form,
    /// The profile the file embeds, when the samples written are converted from it to sRGB
    /// ([`Self::shown`]): not sRGB, nor for RGB samples the working RGB space. Colorized samples and
    /// those read into the document's RGB profile have none.
    profile: Option<Arc<IccProfile>>,
    /// The profile the file embeds, when it is the working RGB space and not sRGB: RGB samples are
    /// written as they are, and a preview, which carries no profile, in sRGB ([`preview`]).
    working: Option<Arc<IccProfile>>,
}

/// What an image's samples stand for in the data.
#[derive(Clone)]
enum Form {
    /// The image's own colors.
    Plain,
    /// The tints of one ink ([`Samples::tints`]): the operands of `XC` that put them in its
    /// Separation space (`1 [… (name) /Separation]`).
    Ink(String),
    /// Where the fill color shows ([`Samples::flat`]): 0 where it paints and 255 where the image is
    /// clear, written as an image mask of 1 bit a pixel.
    Mask,
}

/// What an embedded image is colorized with, as [`Writer::colorized`] writes it.
#[derive(Clone, PartialEq)]
pub(super) enum Colorize {
    /// An ink: the operands of `XC` and the tint of it.
    Ink(String, f32),
    /// Another color, and whether the image is opaque ([`Node::colorize_opaque`]).
    Color(Color, bool),
}

/// How dark a gray or RGB pixel is, as a colorize color covers it: 255 less its luminance
/// ([`ImageBlob::coverage`]).
fn darkness(pixel: &[u8]) -> f32 {
    let luma = match pixel {
        [g] => f32::from(*g),
        [r, g, b] => 0.2126 * f32::from(*r) + 0.7152 * f32::from(*g) + 0.0722 * f32::from(*b),
        _ => 255.0,
    };
    (255.0 - luma).clamp(0.0, 255.0)
}

/// The sRGB color of each level from 0 to 255, given as equal samples in `profile`. The resulting
/// channels can differ. If the profile cannot be converted, each level keeps its original value.
fn gray_levels(profile: &IccProfile) -> Vec<[u8; 3]> {
    let mut levels: Vec<[u8; 4]> = (0..=255u8).map(|g| [g, g, g, 255]).collect();
    let _ = rgba_in_srgb(&mut levels, profile, profile.kind == ProfileKind::Gray, &mut Scratch::default());
    levels.into_iter().map(|[r, g, b, _]| [r, g, b]).collect()
}

/// The source profile for gray samples, or `Some(None)` when the samples need no conversion.
/// Returns `None` if the pixels have unequal RGB samples or the profile gives any level a tint
/// beyond one step of rounding.
fn gray_sample_profile(rgba: &image::RgbaImage, icc: Option<&[u8]>, has_color: bool) -> Option<Option<IccProfile>> {
    if !rgba.pixels().all(|p| p.0[0] == p.0[1] && p.0[1] == p.0[2]) {
        return None;
    }
    let profile = source_profile(icc, has_color);
    let neutral = profile.as_ref().is_none_or(|profile| gray_levels(profile).into_iter().all(|[r, g, b]| r.max(g).max(b) - r.min(g).min(b) <= 1));
    neutral.then_some(profile)
}

/// The display RGB of a CMYK pixel, worked out once for each color that `memo` has room for.
fn cmyk_rgb(memo: &mut HashMap<[u8; 4], [u8; 3]>, inks: [u8; 4]) -> [u8; 3] {
    if memo.len() > 1 << 16 {
        memo.clear();
    }
    *memo.entry(inks).or_insert_with(|| {
        let [c, m, y, k] = inks.map(|v| f32::from(v) / 255.0);
        let [r, g, b, _] = Color::cmyk(c, m, y, k).to_rgba8(1.0);
        [r, g, b]
    })
}

/// `color` as an image's samples: their color space, the image type of `XI` and one pixel. CMYK
/// keeps its inks and Gray its level; another color is its display RGB, or with `in_profile` its
/// numbers in the document's RGB profile ([`Samples::of`]).
fn color_samples(color: Color, in_profile: bool) -> (&'static str, u8, Vec<u8>) {
    let byte = |v: f32| (ai_ops::unit(v) * 255.0).round() as u8;
    match color {
        Color::Gray { k } => ("/DeviceGray", 1, vec![255 - byte(k)]),
        Color::Cmyk { c, m, y, k } => ("/DeviceCMYK", 4, [c, m, y, k].map(byte).to_vec()),
        other => {
            let rgb = if in_profile { ai_ops::rgb_values(other) } else { other.to_rgb() };
            ("/DeviceRGB", 3, rgb.map(byte).to_vec())
        }
    }
}

impl Samples {
    /// The pixels of `blob` and what they lost, with an alpha channel when needed. CMYK images keep
    /// their ink amounts. Gray samples require equal channels in every pixel and neutral levels in
    /// the source profile ([`gray_sample_profile`]). Other images use RGB samples, which are the
    /// image's own numbers, or with `in_profile` numbers in the document's RGB profile, the active RGB
    /// space ([`SampleProfile::convert_to_working_rgb`]). Gray samples are read without a profile, so they
    /// are written in sRGB also where the image's own profile is the document's. `None` when the pixels
    /// can't be decoded or are more than [`MAX_PIXELS`].
    fn of(blob: &ImageBlob, in_profile: bool) -> Option<(Samples, Lost)> {
        #[cfg(test)]
        SAMPLE_READS.with(|n| n.set(n.get() + 1));
        let mut lost = Lost::default();
        // The header's size is checked before the inks are decoded.
        if blob.is_cmyk() && blob.header_size().is_some_and(|(w, h)| u64::from(w) * u64::from(h) <= MAX_PIXELS) {
            match blob.try_cmyk() {
                Ok(Some(Inks { width, height, data })) if u64::from(width) * u64::from(height) <= MAX_PIXELS => {
                    let s = Samples {
                        space: "/DeviceCMYK",
                        kind: 4,
                        width,
                        height,
                        color: data,
                        alpha: None,
                        form: Form::Plain,
                        profile: None,
                        working: None,
                    };
                    return Some((s, Lost { depth: blob.is_cmyk16(), ..lost }));
                }
                Ok(_) => {}
                Err(TooLarge) => lost.inks = true,
            }
        }
        let img = super::decode_bounded(&blob.bytes, MAX_PIXELS)?;
        lost.depth = matches!(
            img.color(),
            image::ColorType::L16
                | image::ColorType::La16
                | image::ColorType::Rgb16
                | image::ColorType::Rgba16
                | image::ColorType::Rgb32F
                | image::ColorType::Rgba32F
        );
        let has_color = img.color().has_color();
        let rgba = img.into_rgba8();
        let (width, height) = rgba.dimensions();
        if width == 0 || height == 0 {
            return None;
        }
        let icc = super::icc_profile(&blob.bytes);
        let gray_profile = gray_sample_profile(&rgba, icc.as_deref(), has_color);
        let gray = gray_profile.is_some();
        let opaque = rgba.pixels().all(|p| p.0[3] == 255);
        let alpha = (!opaque).then(|| rgba.pixels().map(|p| p.0[3]).collect());
        let mut color: Vec<u8> =
            if gray { rgba.pixels().map(|p| p.0[0]).collect() } else { rgba.pixels().flat_map(|p| [p.0[0], p.0[1], p.0[2]]).collect() };
        let (space, kind) = if gray { ("/DeviceGray", 1) } else { ("/DeviceRGB", 3) };
        let (profile, working) = if let Some(profile) = gray_profile {
            // The data holds gray samples without a profile, beside the document's RGB profile too.
            (profile, None)
        } else {
            let own = SampleProfile::resolve(icc.as_deref(), has_color);
            if in_profile {
                own.convert_to_working_rgb(color.as_chunks_mut::<3>().0);
                (None, None)
            } else if own.uses_working_rgb() {
                // Only a placed file has a preview, and its pixels aren't read into the document's profile.
                (None, source_profile(icc.as_deref(), true))
            } else {
                (own.into_source(), None)
            }
        };
        let [profile, working] = [profile, working].map(|p| p.map(Arc::new));
        Some((Samples { space, kind, width, height, color, alpha, form: Form::Plain, profile, working }, lost))
    }

    /// What `level` makes of each pixel's index and [`darkness`], rounded: the darkness of its color in
    /// sRGB, converted from the profile the file embeds; a CMYK pixel's is its display RGB's.
    fn dark(&self, level: impl Fn(usize, f32) -> f32) -> Vec<u8> {
        let level = |(i, dark): (usize, f32)| level(i, dark).round() as u8;
        if self.kind == 4 {
            let mut memo = HashMap::new();
            return self.color.as_chunks::<4>().0.iter().map(|inks| darkness(&cmyk_rgb(&mut memo, *inks))).enumerate().map(level).collect();
        }
        let Some(profile) = self.profile.as_deref().or(self.working.as_deref()) else {
            return self.color.chunks_exact(usize::from(channels(self.kind))).map(darkness).enumerate().map(level).collect();
        };
        if self.kind == 1 {
            let levels: Vec<f32> = gray_levels(profile).iter().map(|rgb| darkness(rgb)).collect();
            return self.color.iter().map(|g| levels.get(usize::from(*g)).copied().unwrap_or(0.0)).enumerate().map(level).collect();
        }
        let pixels = self.color.as_chunks::<3>().0;
        let (mut dark, mut run, mut scratch) = (Vec::with_capacity(pixels.len()), Vec::new(), Scratch::default());
        for part in pixels.chunks(4096) {
            run.clear();
            run.extend(part.iter().map(|[r, g, b]| [*r, *g, *b, 255]));
            // A failed conversion leaves the pixels as they are.
            let _ = rgba_in_srgb(&mut run, profile, profile.kind == ProfileKind::Gray, &mut scratch);
            for [r, g, b, _] in &run {
                dark.push(level((dark.len(), darkness(&[*r, *g, *b]))));
            }
        }
        dark
    }

    /// These pixels as the tints of the ink `ink` (the operands of `XC`) at `tint`: how much of the
    /// ink each pixel lays, 255 at 100 %, as a colorize color covers it ([`darkness`]). The alpha
    /// channel stays as it is.
    fn tints(&self, ink: String, tint: f32) -> Samples {
        let (width, height) = (self.width, self.height);
        let tint = tint.clamp(0.0, 1.0);
        let color = self.dark(|_, dark| dark * tint);
        Samples { space: "/DeviceGray", kind: 1, width, height, color, alpha: self.alpha.clone(), form: Form::Ink(ink), profile: None, working: None }
    }

    /// These pixels colorized with `color`. When each pixel shows all of the color or none of it, an
    /// image mask ([`Form::Mask`]); else plain samples of the color, with how much of it each pixel
    /// shows ([`ImageBlob::coverage`]) as the alpha channel. With `opaque`, plain samples of the color
    /// at each pixel's darkness, over white, and the image's own alpha channel. `in_profile`: RGB
    /// samples of the color are numbers in the document's RGB profile ([`color_samples`]).
    fn flat(&self, color: Color, opaque: bool, in_profile: bool) -> Samples {
        let (width, height, profile, working) = (self.width, self.height, None, None);
        let (space, kind, pixel) = color_samples(color, in_profile);
        if opaque {
            let dark = self.dark(|_, dark| dark);
            // Each darkness's color, made once.
            let levels: Vec<_> = (0..=255u8).map(|d| color_samples(color.tinted(f32::from(d) / 255.0), in_profile).2).collect();
            let color = dark.iter().filter_map(|d| levels.get(usize::from(*d))).flatten().copied().collect();
            return Samples { space, kind, width, height, color, alpha: self.alpha.clone(), form: Form::Plain, profile, working };
        }
        let alpha = |i: usize| self.alpha.as_ref().and_then(|a| a.get(i)).copied().unwrap_or(255);
        let cover = self.dark(|i, dark| dark * f32::from(alpha(i)) / 255.0);
        if cover.iter().all(|c| matches!(c, 0 | 255)) {
            let color = cover.into_iter().map(|c| 255 - c).collect();
            return Samples { space: "/DeviceGray", kind: 1, width, height, color, alpha: None, form: Form::Mask, profile, working };
        }
        Samples { space, kind, width, height, color: pixel.repeat(cover.len()), alpha: Some(cover), form: Form::Plain, profile, working }
    }

    /// The color samples in the colors the image shows: converted from [`Self::profile`] to sRGB.
    fn shown(&self) -> Cow<'_, [u8]> {
        self.in_srgb(self.profile.as_deref())
    }

    /// The color samples converted from `profile` to sRGB. They stay as they are without a usable
    /// profile, as on the canvas. Gray samples average the channels of each converted level to
    /// round it to one value ([`gray_levels`]).
    fn in_srgb(&self, profile: Option<&IccProfile>) -> Cow<'_, [u8]> {
        const RUN: usize = 4096;
        let Some(profile) = profile else { return (&self.color).into() };
        if self.kind == 1 {
            let mean = |[r, g, b]: [u8; 3]| ((u16::from(r) + u16::from(g) + u16::from(b) + 1) / 3) as u8;
            let levels: Vec<u8> = gray_levels(profile).into_iter().map(mean).collect();
            return self.color.iter().map(|g| levels.get(usize::from(*g)).copied().unwrap_or(*g)).collect::<Vec<_>>().into();
        }
        let mut color = self.color.clone();
        let (mut run, mut scratch) = (Vec::with_capacity(RUN), Scratch::default());
        for samples in color.as_chunks_mut::<3>().0.chunks_mut(RUN) {
            run.clear();
            run.extend(samples.iter().map(|[r, g, b]| [*r, *g, *b, 255]));
            // A failed conversion fails on the first run, before any sample changed.
            if rgba_in_srgb(&mut run, profile, profile.kind == ProfileKind::Gray, &mut scratch).is_none() {
                break;
            }
            for (px, [r, g, b, _]) in samples.iter_mut().zip(&run) {
                *px = [*r, *g, *b];
            }
        }
        color.into()
    }

    /// The color samples as the data holds them: 8 bits each ([`Self::shown`]), or for an image
    /// mask 1 bit a pixel from the high bit down, each row padded to a whole byte.
    fn color_bytes(&self) -> Cow<'_, [u8]> {
        if !matches!(self.form, Form::Mask) {
            return self.shown();
        }
        let pack = |bits: &[u8]| bits.iter().enumerate().fold(0u8, |byte, (i, v)| byte | (*v & (0x80u8 >> i)));
        self.color.chunks(self.width.max(1) as usize).flat_map(|row| row.chunks(8).map(pack)).collect::<Vec<u8>>().into()
    }

    /// The bytes of these samples as read, color and alpha together.
    fn bytes(&self) -> usize {
        self.color.len().saturating_add(self.alpha.as_ref().map_or(0, Vec::len))
    }

    /// The bytes that `width` × `height` pixels of these samples take in the data
    /// ([`Writer::raster`]).
    fn raster_bytes(&self, width: u32, height: u32) -> usize {
        let (width, height) = (width as usize, height as usize);
        let row = match self.form {
            Form::Mask => width.div_ceil(8),
            _ => width.saturating_mul(usize::from(self.kind) + usize::from(self.alpha.is_some())),
        };
        RASTER_LEAD.len().saturating_add(row.saturating_mul(height))
    }

    /// Whether every pixel is opaque.
    pub(super) fn opaque(&self) -> bool {
        self.alpha.is_none()
    }

    /// The pixels of `window` (`[x0, y0, x1, y1]`, within the image) alone.
    fn window(&self, window: [u32; 4]) -> Samples {
        let [x0, y0, x1, y1] = window;
        Samples {
            space: self.space,
            kind: self.kind,
            width: x1 - x0,
            height: y1 - y0,
            color: ai_ops::window_samples(&self.color, self.width, usize::from(self.kind), window),
            alpha: self.alpha.as_ref().map(|a| ai_ops::window_samples(a, self.width, 1, window)),
            form: self.form.clone(),
            profile: self.profile.clone(),
            working: self.working.clone(),
        }
    }

    /// These pixels without their bytes ([`Whole::own`]).
    fn without_bytes(&self) -> Samples {
        Samples {
            space: self.space,
            kind: self.kind,
            width: self.width,
            height: self.height,
            color: vec![],
            alpha: self.alpha.as_ref().map(|_| vec![]),
            form: self.form.clone(),
            profile: self.profile.clone(),
            working: self.working.clone(),
        }
    }

    /// `XI`'s fourth flag as the files users sent have it: 0 gray, 1 RGB, 2 CMYK, 16 more with an
    /// alpha channel.
    fn reserved(&self) -> u8 {
        let space = match self.kind {
            1 => 0,
            4 => 2,
            _ => 1,
        };
        space + if self.alpha.is_some() { 16 } else { 0 }
    }
}

impl Writer<'_> {
    /// Whether [`Self::image`] can read `im`'s pixels, rather than write its gray outline.
    pub(super) fn image_readable(&mut self, im: &ImageObject) -> bool {
        let doc = self.doc;
        // As it is most likely read when it is written, so that it is read once.
        let in_profile = self.images_in_profile && !self.image_placed(im);
        doc.image_blob(im).and_then(|b| self.samples(b, in_profile)).is_some()
    }

    /// Whether the pixels of image `blob` of node `n` are written as numbers in the document's RGB
    /// profile, when they are RGB: not those of one `placed` as a file, whose preview is in sRGB
    /// ([`preview`]), nor those a color covers by how dark they are.
    pub(super) fn image_in_profile(&self, n: &Node, blob: &ImageBlob, placed: bool) -> bool {
        self.images_in_profile && !placed && colorize(n, blob).is_none()
    }

    /// Whether a linked image is written as a placed file where the art is being written ([`Self::image`]).
    pub(super) fn places_links(&self) -> bool {
        let embedded = self.in_symbol || (self.envelope_look && self.images_in_profile);
        self.version.number().is_none() && (self.hidden == 0 || self.at_styled_copy()) && !embedded
    }

    /// Whether image `im` is linked and written as a placed file where the art is being written.
    pub(super) fn image_placed(&self, im: &ImageObject) -> bool {
        im.link.is_some() && self.places_links()
    }

    /// The bytes of one copy of image `im` of node `n`, as [`Self::image`] writes it, when the image
    /// can be written with an art style whose drawn look holds the image too
    /// ([`Self::styled_object`]): its pixels can be read. `None` for an image whose alpha channel
    /// opens as an opacity mask, as that of CMYK pixels and of an ink's tints does: the mask would
    /// hide the effects around the image, and Warps and Transforms don't bend or move it.
    pub(super) fn style_image_bytes(&mut self, n: &Node, im: &ImageObject) -> Option<usize> {
        self.written_image_bytes(n, im).and_then(|(bytes, masked)| (!masked).then_some(bytes))
    }

    /// The bytes of one copy of image `im` of node `n`, as [`Self::image`] writes it, and whether its
    /// alpha channel opens as an opacity mask. `None` when its pixels can't be read.
    pub(super) fn written_image_bytes(&mut self, n: &Node, im: &ImageObject) -> Option<(usize, bool)> {
        let doc = self.doc;
        let blob = doc.image_blob(im)?;
        let placed = self.image_placed(im);
        let read = self.samples(blob, self.image_in_profile(n, blob, placed))?;
        let written = self.colorized(n, blob, &read, placed).unwrap_or(read);
        let samples = &written.0;
        let masked = !placed && samples.alpha.is_some() && (samples.kind == 4 || matches!(samples.form, Form::Ink(_)));
        let bytes = if placed { preview_bytes(samples) } else { samples.raster_bytes(samples.width, samples.height) };
        Some((bytes, masked))
    }

    /// Image object `im` of node `n`, of transparency `xy`: embedded, a raster ([`Self::raster`]); linked, a
    /// placed file with a preview ([`Self::placed_file`]), except in an older version's data, in a part of the
    /// data written on `%_` lines (other than a styled object's copy on the layers or an image in
    /// one, [`Self::styled_object`]), in a symbol's art and in what an envelope beside the document's
    /// RGB profile draws. One whose pixels can't be read is its outline filled mid gray. Where the art is
    /// cut to a clipping path, the image is in a clipping group of that path; a raster of pixels
    /// written whole already is then the part of them that the path shows ([`ai_ops::image_window`]).
    /// An embedded image colorized with a spot ink or Registration is written in that ink's
    /// Separation space, one colorized with another color as an image mask or in that color
    /// ([`Self::colorized`]); an ink image and a mask keep the overprint of the color. An opaque ink
    /// image's dictionary says so ([`OPAQUE_INK_KEY`]). Beside the document's RGB profile
    /// ([`Self::images_in_profile`]), the RGB samples of a raster are numbers in it
    /// ([`Self::image_in_profile`]).
    /// A copy of an image written already is left out where its pixels would go past the limit on
    /// image data ([`Self::image_data_fits`]), except in a styled image, which is written or left
    /// out as a whole ([`Self::styled_object`]).
    /// True when the image is written as an image.
    pub(super) fn image(&mut self, n: &Node, im: &ImageObject, xy: Xy) -> bool {
        let doc = self.doc;
        let blob = doc.image_blob(im);
        let older = self.version.number().is_some();
        let placed = self.image_placed(im);
        let in_profile = blob.is_some_and(|b| self.image_in_profile(n, b, placed));
        let read = blob.and_then(|b| self.samples(b, in_profile));
        let colorized = match (&read, blob) {
            (Some(read), Some(blob)) => self.colorized(n, blob, read, placed),
            _ => None,
        };
        let own_colors = colorized.is_none();
        let read = colorized.or(read);
        let Some((samples, lost)) = read.as_deref() else {
            let bounds = PathData::from_bezpath(&(im.xf * Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)).to_path(0.1)));
            self.warn(IMAGES);
            self.fill_object(&bounds, FillRule::NonZero, &FillLayer::new(Paint::solid(Color::gray(0.5))), xy);
            return false;
        };
        // A region that has nothing left hides the image.
        if self.clip.as_ref().is_some_and(|c| c.subpaths.iter().all(|sp| sp.anchors.is_empty())) {
            return false;
        }
        // The object places the image's own pixel grid (its width × height) wherever the file's is.
        let fit =
            Affine::scale_non_uniform(f64::from(im.width.max(1)) / f64::from(samples.width), f64::from(im.height.max(1)) / f64::from(samples.height));
        let data = blob.map(|b| &b.bytes);
        let copied = self.image_written(data, placed);
        // An image written whole already: the part its region shows, placed where it is in the image
        // (the pieces of a warped image each show a small part of the same one). An object's
        // editable original (on `%_` lines) and an image in an opacity mask's art or a pattern's
        // tile are written whole, but the pieces of a warped or distorted image are not: each of
        // them would hold all of the image's pixels.
        let piece = self.in_piece || n.extras().warp_piece;
        let window = (copied && !placed && (self.hidden == 0 || piece))
            .then(|| {
                let clips: Vec<_> = self.shown.iter().cloned().chain(self.clip.iter().map(PathData::to_bezpath)).collect();
                ai_ops::image_window(&clips, im.xf * fit, (samples.width, samples.height))
            })
            .flatten();
        let bytes = match window {
            _ if placed => preview_bytes(samples),
            Some([x0, y0, x1, y1]) => samples.raster_bytes(x1 - x0, y1 - y0),
            None => samples.raster_bytes(samples.width, samples.height),
        };
        if copied && !self.images_fit && !self.image_data_fits(bytes) {
            return false;
        }
        // The image, and where it is cut, the clipping group and its clipping path.
        let (clipping, anchors) = self.clip.as_ref().map_or((0, 0), |c| (Self::cut_objects(c), super::copies::anchor_count(&c.subpaths)));
        // The texts written with it: the file's path and folder, and the color of an ink image or a mask.
        let file = im.link.as_ref().filter(|_| placed).map_or(0, link_text);
        let color = n.extras().colorize.as_deref().filter(|_| !matches!(samples.form, Form::Plain)).map_or(0, |p| self.paint_text(p));
        let text = file.saturating_add(color);
        self.image_text_made(text);
        if !self.take_art(1 + clipping, anchors.saturating_add(text)) {
            self.image_bytes_left_out = self.image_bytes_left_out.saturating_add(bytes);
            return false;
        }
        if lost.depth {
            self.warn(IMAGE_DEPTH);
        }
        if lost.inks {
            self.warn(IMAGE_INKS);
        }
        let cut = self.clip.take();
        // `Q` sets the locked and hidden state back, not the transparency.
        let at_q = self.state;
        if cut.is_some() {
            self.line("q");
        }
        self.set_object_xy(xy.object());
        // The reader takes a mask's color from the fill in force, and its overprint and an ink
        // image's from the fill's (`O`).
        if let (Form::Mask, Some(paint)) = (&samples.form, n.extras().colorize.as_deref()) {
            self.color(paint, false);
        }
        if matches!(samples.form, Form::Plain) {
            self.warn_unmarked_art();
        } else {
            self.line(if self.image_overprints(n) { "1 O" } else { "0 O" });
        }
        match &im.link {
            Some(link) if placed => {
                // Cut to a region, the placed file is in a clipping group.
                self.placed = cut.is_none();
                if let Some(d) = data {
                    // `placed_file` adds the preview as the next payload.
                    let next = self.payloads.len();
                    self.placed_images.entry(Arc::as_ptr(d) as usize).or_insert_with(|| (d.clone(), vec![])).1.push(next);
                }
                let shown = self.linked_preview(n, blob, samples);
                self.placed_file(link, shown, (im.width.max(1), im.height.max(1)), im.xf);
            }
            other => {
                if other.is_some() {
                    self.warn(if older { LINKS_EMBEDDED_OLDER } else { LINKS_EMBEDDED });
                }
                match (window, &read) {
                    (Some(window), Some(read)) => {
                        self.rebound();
                        let at = self.body.len();
                        self.raster(&samples.window(window), im.xf * fit * Affine::translate((f64::from(window[0]), f64::from(window[1]))));
                        self.windowed =
                            Some(Windowed { at: at..self.body.len(), payload: self.payloads.len() - 1, samples: read.clone(), xf: im.xf * fit });
                    }
                    _ => {
                        if let Some(b) = blob {
                            // `raster` adds the samples as the next payload. Those converted from the
                            // file's profile to sRGB aren't the image's own any more.
                            let payload = self.payloads.len();
                            let whole = self.whole_images.entry(Arc::as_ptr(&b.bytes) as usize).or_insert_with(|| Whole {
                                data: b.bytes.clone(),
                                copies: vec![],
                                own: None,
                            });
                            whole.copies.push(payload);
                            if own_colors && samples.profile.is_none() && whole.own.is_none() {
                                whole.own = Some(OwnColors { payload, in_profile, mime: b.mime.clone(), like: samples.without_bytes(), lost: *lost });
                                self.read_samples.let_go(b, in_profile);
                            }
                        }
                        self.raster(samples, im.xf * fit);
                    }
                }
            }
        }
        // Right after the image, inside the clipping group: a dictionary after `Q` is the group's.
        if matches!(samples.form, Form::Ink(_)) && n.colorize_opaque() {
            let kind = if n.colorize_clear_on_screen() { 2 } else { 1 };
            let _ = writeln!(self.body, "%_/ArtDictionary :\n%_{kind} /Int ({OPAQUE_INK_KEY}) ,\n%_;\n%_");
        }
        if let Some(region) = &cut {
            self.end_cut(region, at_q);
        }
        self.clip = cut;
        true
    }

    /// The objects the clipping group of `region` counts: the group and its clipping path
    /// ([`Self::take_objects`]).
    pub(super) fn cut_objects(region: &PathData) -> usize {
        1 + super::object_count(region.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).count())
    }

    /// End the clipping group (`q`) an image or a gradient mesh cut to `region` is in: the region as
    /// its clipping path, then `Q`, which sets the locked and hidden state back to `at_q`.
    pub(super) fn end_cut(&mut self, region: &PathData, at_q: Option<(bool, bool)>) {
        self.line("0 XR");
        // Several subpaths clip as one compound path (`*u` … `*U`), as a clipping group's do.
        let subpaths: Vec<_> = region.subpaths.iter().filter(|sp| !sp.anchors.is_empty()).collect();
        let several = subpaths.len() > 1;
        if several {
            self.line("*u");
        }
        for sp in subpaths {
            crate::ai_ops::subpath(&mut self.body, self.to_art, sp);
            self.line("h\nW\nn");
        }
        if several {
            self.line("*U");
        }
        self.state = at_q;
        self.end_group("Q", Xy::PLAIN);
    }

    /// An embedded image whose pixels `xf` places in the document: `%AI5_File:`,
    /// `%AI5_BeginRaster`, `() 1 XG` (no file), the color space `XN`, `[matrix] w h 0 Xh`,
    /// `[matrix] 0 0 w h w h 8 type alpha reserved 1 0 4 4 0 0`, or for an ink's tints its
    /// Separation space `XC` and 3 in place of both zeros (in the files users sent, 3 marks samples
    /// that are the ink's tints, 255 at 100 %, and 2 the gray the ink shows; a reader that reads
    /// every `XC` image as tints and one that tells 2 from 3 both read these back the same way), or
    /// for an image mask 1 bit a pixel in place of 8 and 1 (§8.1's ImageMask) in place of the second
    /// zero,
    /// `%%BeginData:` counting `XI`, its
    /// line end and the color samples, `XI`, the color samples then the alpha channel in binary,
    /// `%%EndData`, `XH`, `%AI5_EndRaster`, `N` (`F` for a mask, which the fill color set before it
    /// colorizes). The matrix is an art-space matrix applied to the
    /// pixels with their rows running downwards, `(u, -v)`, as §8.1's image matrix; in a symbol's
    /// art (outside a pattern's tile in it), a matrix in the canvas's space turned y up about art
    /// space's origin there, as an instance's matrix in it is. In a pattern's tile it is in the
    /// canvas's space turned y up about art space's origin as well, reached from the tile's own y-down
    /// space ([`Self::tile_grad_space`], followed by the placement of the tiles of patterns nested in
    /// it), as the reader takes it.
    fn raster(&mut self, s: &Samples, xf: Affine) {
        let space = if !self.defining.is_empty() {
            self.grad_space
        } else if self.in_symbol {
            self.instance_space
        } else {
            self.to_art
        };
        let m = matrix(space * xf * Affine::FLIP_Y);
        let (w, h) = (s.width, s.height);
        let alpha = u8::from(s.alpha.is_some());
        let color = s.color_bytes();
        let mut payload = Vec::with_capacity(RASTER_LEAD.len() + color.len() + s.alpha.as_ref().map_or(0, Vec::len));
        payload.extend_from_slice(RASTER_LEAD);
        payload.extend_from_slice(&color);
        if let Some(a) = &s.alpha {
            payload.extend_from_slice(a);
        }
        let mark = self.payload(payload);
        let (space, bits, flag, image_mask, end) = match &s.form {
            Form::Ink(ink) => (format!("{ink} XC"), 8, 3, 3, 'N'),
            Form::Plain => (format!("{} XN", s.space), 8, 0, 0, 'N'),
            Form::Mask => (format!("{} XN", s.space), 1, 0, 1, 'F'),
        };
        let _ = writeln!(
            self.body,
            "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n{space}\n{m} {w} {h} {flag} Xh\n{m} 0 0 {w} {h} {w} {h} {bits} {} {alpha} {} 1 {image_mask} 4 4 0 0\n%%BeginData: {}\nXI{mark}%%EndData\nXH\n%AI5_EndRaster\n{end}",
            s.kind,
            s.reserved(),
            // `XI`, CR LF.
            4 + color.len(),
        );
    }

    /// The pixels `read` of image `blob` of node `n` as the color that colorizes `n` shows them, when
    /// they take it ([`ImageBlob::takes_colorize`]): colorized with a spot ink or Registration, as the
    /// ink's tints ([`Samples::tints`]), as the PDF part writes the image in it; with another color, as an image mask of the color or, with a warning, in the color itself
    /// ([`Samples::flat`]). `None` for an image not colorized; also, with a warning, for one `placed`
    /// as a linked file, which keeps no color. The last one made is kept for the next copy of the same
    /// pixels in the same color.
    fn colorized(&mut self, n: &Node, blob: &ImageBlob, read: &Read, placed: bool) -> Option<Read> {
        let (paint, color) = colorize(n, blob)?;
        if placed {
            self.warn(COLORIZED_LINKS);
            return None;
        }
        let with = match self.separation(paint) {
            Some((ink, tint)) => Colorize::Ink(ink, tint),
            None => Colorize::Color(color, n.colorize_opaque()),
        };
        let last = self.last_colorized.as_ref().filter(|(from, key, _)| Arc::ptr_eq(from, read) && *key == with);
        let colorized = match last {
            Some((.., colorized)) => colorized.clone(),
            None => {
                let samples = cms::with_active(self.image_cms.clone(), || match &with {
                    Colorize::Ink(ink, tint) => read.0.tints(ink.clone(), *tint),
                    Colorize::Color(color, opaque) => read.0.flat(*color, *opaque, self.images_in_profile),
                });
                let colorized = Arc::new((samples, read.1));
                self.last_colorized = Some((read.clone(), with, colorized.clone()));
                colorized
            }
        };
        if matches!(colorized.0.form, Form::Plain) {
            self.warn(COLORIZED);
            if self.image_overprints(n) {
                self.warn(COLORIZED_OVERPRINT);
            }
        }
        Some(colorized)
    }

    /// The operands of `XC` for solid paint `p`'s ink (`1 [c m y k /DeviceCMYK (name) /Separation]`
    /// for a CMYK spot color, the RGB values with `/DeviceRGB` for another, Registration's in every
    /// process ink) and the tint of it `p` paints. `None` for a color that isn't a spot color or
    /// Registration.
    fn separation(&self, p: &Paint) -> Option<(String, f32)> {
        let Paint::Solid { swatch: Some(name), tint, .. } = p else { return None };
        let mut s = String::from("1 [");
        if name == REGISTRATION {
            s.push_str("1 1 1 1 /DeviceCMYK ");
        } else {
            let sw = self.doc.swatch(name).filter(|s| s.spot)?;
            let Paint::Solid { color: full, swatch: None, .. } = sw.paint else { return None };
            match ai_ops::as_written(full) {
                Color::Cmyk { c, m, y, k } => {
                    ps::push_nums(&mut s, &[c, m, y, k].map(|v| f64::from(v.clamp(0.0, 1.0))));
                    s.push_str("/DeviceCMYK ");
                }
                other => {
                    ps::push_nums(&mut s, &ai_ops::rgb_values(other).map(f64::from));
                    s.push_str("/DeviceRGB ");
                }
            }
        }
        s.push_str(&ps::bytes(name.as_bytes()));
        s.push_str(" /Separation]");
        Some((s, *tint))
    }

    /// The [`preview`] of linked image `n`, of the pixels `s` of `blob`. CMYK pixels have the colors the
    /// document shows them in: through the profile the file embeds where the image shows its inks
    /// through it ([`vectorcraft_render::shows_embedded_profile`]).
    fn linked_preview(&self, n: &Node, blob: Option<&ImageBlob>, s: &Samples) -> (u32, u32, Vec<u8>) {
        let own = blob.filter(|_| s.kind == 4 && vectorcraft_render::shows_embedded_profile(self.doc, n)).and_then(ImageBlob::cmyk_icc_profile);
        let through = own.and_then(|icc| cms::active().with_cmyk_icc(&icc).ok());
        let made = || preview(s, !self.envelope_look);
        match through {
            Some(through) => cms::with_active(Arc::new(through), made),
            None => made(),
        }
    }

    /// A linked image whose pixels `xf` places in the document: `%AI5_BeginPlace`,
    /// `%%FileType: 1`, `[matrix] llx lly urx ury 4 4 0` and the file's path with `` ` ``,
    /// `%%IncludeFile:` and the path, the folder relative to the document's between
    /// `%AI28_BeginPlacedRelativePath` and its end (`()` for the document's own folder), the preview between
    /// `%AI26_BeginPlacedObjectPreview` and its end (`w h rowBytes 32 17 ` and rows of ARGB with straight
    /// alpha, the top one first: `shown`, as [`preview`] gives them), `~`, `%AI5_EndPlace`. The box is
    /// as large as the file has pixels (`w` × `h`, the object's pixel grid, which `xf` places in the
    /// document), at art space's origin on the canvas (y down); the matrix takes it from there into
    /// art space. Each marked part newer releases read is in versioned content, as in the files
    /// users sent. The header says that the alpha is straight ([`Self::places_files`]).
    fn placed_file(&mut self, link: &LinkInfo, shown: (u32, u32, Vec<u8>), (w, h): (u32, u32), xf: Affine) {
        let (x, y) = self.canvas_origin;
        let m = matrix(self.to_art * xf * Affine::translate((-x, -y)));
        let (w, h) = (f64::from(w), f64::from(h));
        let path = ps::bytes(link.path.as_bytes());
        let _ = write!(self.body, "%AI5_BeginPlace\n%%FileType: 1\n{m} ");
        ps::push_nums(&mut self.body, &[x, y, x + w, y + h, 4.0, 4.0, 0.0]);
        self.body.pop();
        let _ = writeln!(self.body, "\n{path}`");
        if !link.path.chars().any(char::is_control) {
            let _ = writeln!(self.body, "%%IncludeFile:{}", link.path);
        }
        if let Some(folder) = placed_folder(link) {
            let _ = writeln!(
                self.body,
                "%AI17_Begin_Content_if_version_gt:24 12\n%AI28_BeginPlacedRelativePath\n{}\n%AI28_EndPlacedRelativePath\n%AI17_Alternate_Content\n%AI17_End_Versioned_Content",
                ps::bytes(folder.replace('\\', "/").as_bytes())
            );
        }
        let (pw, ph, rows) = shown;
        let mark = self.payload(rows);
        let _ = writeln!(
            self.body,
            "%AI17_Begin_Content_if_version_gt:24 5\n%AI26_BeginPlacedObjectPreview\n{pw} {ph} {} 32 17 {mark}\n%AI26_EndPlacedObjectPreview\n%AI17_End_Versioned_Content\n~\n%AI5_EndPlace",
            pw * 4
        );
    }

    /// Does the data hold a placed file, and with it a [`preview`]?
    pub(in crate::ai_editing) fn places_files(&self) -> bool {
        !self.placed_images.is_empty()
    }

    /// The pixels of `blob` ([`Samples::of`]), read once in a save for each image the
    /// [`SampleCache`] has room for and each written whole in its own colors, whose samples the
    /// payloads hold, `in_profile` or not.
    pub(super) fn samples(&mut self, blob: &ImageBlob, in_profile: bool) -> Option<Read> {
        let image_cms = self.image_cms.clone();
        let read_own = || cms::with_active(image_cms.clone(), || Samples::of(blob, in_profile)).map(Arc::new);
        #[cfg(test)]
        if LAST_SAMPLES_ONLY.with(Cell::get) {
            if let Some(last) = self.read_samples.last.as_ref().filter(|last| last.is(blob, in_profile)) {
                return last.read.clone();
            }
            let read = read_own();
            self.read_samples.last = Some(Kept { blob: blob.clone(), in_profile, read: read.clone() });
            return read;
        }
        if let Some(read) = self.read_samples.get(blob, in_profile) {
            return read;
        }
        let whole = self.whole_images.get(&(Arc::as_ptr(&blob.bytes) as usize)).and_then(|w| w.read(blob, in_profile, &self.payloads));
        let read = whole.or_else(read_own);
        self.read_samples.keep(blob, in_profile, read.clone());
        read
    }

    /// Is `n` an image whose data is written already ([`Self::image_written`])?
    pub(super) fn object_image_written(&self, n: &Node) -> bool {
        let NodeKind::Image(im) = &n.kind else { return false };
        let im = self.doc.shown_image(n, im);
        let placed = self.image_placed(&im);
        self.image_written(self.doc.image_blob(&im).map(|b| &b.bytes), placed)
    }

    /// Whether the image whose data is `data` is written already: whole ([`Writer::whole_images`]),
    /// or when `placed`, as a placed file ([`Writer::placed_images`]).
    pub(super) fn image_written(&self, data: Option<&Arc<Vec<u8>>>, placed: bool) -> bool {
        data.map(|d| Arc::as_ptr(d) as usize)
            .is_some_and(|at| if placed { self.placed_images.contains_key(&at) } else { self.whole_images.contains_key(&at) })
    }

    /// Whether one more copy of an image, of `bytes`, stays within [`MAX_IMAGE_DATA`] with the image
    /// data written so far. Past it the copy is left out, with a warning: the art it is in is not
    /// whole ([`Writer::left_out_since`]).
    fn image_data_fits(&mut self, bytes: usize) -> bool {
        if self.payload_bytes.saturating_add(bytes) <= max_image_data() {
            return true;
        }
        self.warn(IMAGE_DATA);
        self.left_out += 1;
        self.objects_left_out = self.objects_left_out.saturating_add(1);
        self.image_left_out = true;
        self.image_bytes_left_out = self.image_bytes_left_out.saturating_add(bytes);
        false
    }

    /// Replace the window `w` with the whole image and empty the window's samples.
    /// Return false if the whole copy exceeds the image data limit. [`Self::image_data_fits`] counts
    /// one missing image object and the additional bytes. The caller discards the window and
    /// counts its bytes and clipping objects with [`Self::discard_image_window`].
    #[inline(never)]
    pub(super) fn write_whole(&mut self, w: &Windowed) -> bool {
        let window = self.payloads.size(w.payload);
        let samples = &w.samples.0;
        if !self.image_data_fits(samples.raster_bytes(samples.width, samples.height).saturating_sub(window)) {
            return false;
        }
        let tail = self.body.split_off(w.at.end);
        self.body.truncate(w.at.start);
        self.payload_bytes -= window;
        self.payloads.empty(w.payload);
        self.raster(&w.samples.0, w.xf);
        self.body.push_str(&tail);
        true
    }

    /// Keep `bytes` to go in the program where the mark this returns is.
    fn payload(&mut self, bytes: Vec<u8>) -> String {
        self.payload_bytes += bytes.len();
        self.payloads.push(bytes);
        format!("{PAYLOAD}{}{PAYLOAD}", self.payloads.len() - 1)
    }
}

/// The paint that colorizes the image `blob` of node `n`, and its color; `None` when the image
/// isn't colorized or doesn't take it ([`ImageBlob::takes_colorize`]).
fn colorize<'n>(n: &'n Node, blob: &ImageBlob) -> Option<(&'n Paint, Color)> {
    let paint = n.extras().colorize.as_deref().filter(|_| blob.takes_colorize())?;
    Some((paint, paint.color()?))
}

/// The folder relative to the document's that the placed file of `link` is written with. The section
/// it is in holds a folder only, the file's name comes from the path: a relative path to a file of
/// another name isn't written. On Windows and macOS, whose file names ignore letter case, names that
/// differ only in case are the same file. The folder is empty when the file is in the document's own,
/// and ends with a separator otherwise (`src/checker.png` → `src/`), `/` or `\` as in the path.
pub(super) fn placed_folder(link: &LinkInfo) -> Option<&str> {
    let (name, relative) = (link.name(), link.relative.as_deref()?);
    let (folder, file) = relative.split_at_checked(file_name_start(relative, name.len())?)?;
    same_file_name(file, name).then_some(if folder.len() > 1 { folder } else { "" })
}

/// Where the file name of the path `relative` starts, or `None` when it is too long to be the same
/// ([`same_file_name`]) as a name of `len` bytes. No more of the path is read than tells that, as the
/// path of an image is read again for each copy of it.
pub(in crate::ai_editing) fn file_name_start(relative: &str, len: usize) -> Option<usize> {
    // A letter of up to 3 bytes becomes a lowercase letter of 1 byte, and one of 2 bytes becomes one
    // of 3: names that differ only in case differ by less than 5 times in length.
    let tail = relative.len().saturating_sub(len.saturating_mul(5).saturating_add(1));
    match relative.as_bytes().get(tail..)?.iter().rposition(|b| matches!(b, b'/' | b'\\')) {
        Some(separator) => Some(tail + separator + 1),
        None => (tail == 0).then_some(0),
    }
}

/// Do file names `a` and `b` name the same file in one folder: equal, or on Windows and macOS equal
/// but for letter case?
fn same_file_name(a: &str, b: &str) -> bool {
    a == b || (cfg!(any(windows, target_os = "macos")) && a.to_lowercase() == b.to_lowercase())
}

/// The width and height of a placed file's preview of `s` ([`preview`]).
fn preview_size(s: &Samples) -> (u32, u32) {
    let longer = s.width.max(s.height);
    if longer <= PREVIEW_SIDE {
        return (s.width, s.height);
    }
    let k = f64::from(PREVIEW_SIDE) / f64::from(longer);
    let side = |v: u32| ((f64::from(v) * k).round() as u32).clamp(1, PREVIEW_SIDE);
    (side(s.width), side(s.height))
}

/// The bytes of a placed file's preview of `s` ([`preview`]).
fn preview_bytes(s: &Samples) -> usize {
    let (w, h) = preview_size(s);
    4 * w as usize * h as usize
}

/// A placed file's preview of `s`: its width, height and rows of ARGB with straight alpha, as the files
/// users sent have them, the top one first; the image's own pixels when neither side is longer than
/// [`PREVIEW_SIDE`], else scaled down to it, each preview pixel the average of the pixels it covers,
/// their colors weighted by their alpha. One over clear pixels alone is all 0. With `srgb`, pixels
/// in the working RGB space are converted to sRGB, as those of other profiles always are: a preview has
/// no profile, and opens as sRGB.
fn preview(s: &Samples, srgb: bool) -> (u32, u32, Vec<u8>) {
    let (w, h) = (u64::from(s.width), u64::from(s.height));
    let (pw, ph) = preview_size(s);
    let n = usize::from(channels(s.kind));
    let color = s.in_srgb(s.profile.as_deref().or(s.working.as_deref().filter(|_| srgb)));
    let cmyk_memo = std::cell::RefCell::new(HashMap::new());
    // Pixel `i`: its color and its alpha.
    let pixel = |i: usize| -> ([u8; 3], u64) {
        let c = |k: usize| color.get(i * n + k).copied().unwrap_or(0);
        let rgb = match s.kind {
            1 => [c(0); 3],
            4 => cmyk_rgb(&mut cmyk_memo.borrow_mut(), [c(0), c(1), c(2), c(3)]),
            _ => [c(0), c(1), c(2)],
        };
        (rgb, u64::from(s.alpha.as_ref().and_then(|a| a.get(i)).copied().unwrap_or(255)))
    };
    let (pw64, ph64) = (u64::from(pw), u64::from(ph));
    let mut rows = Vec::with_capacity((pw64 * ph64 * 4) as usize);
    for py in 0..ph64 {
        let (y0, y1) = (py * h / ph64, ((py + 1) * h / ph64).max(py * h / ph64 + 1));
        for px in 0..pw64 {
            let (x0, x1) = (px * w / pw64, ((px + 1) * w / pw64).max(px * w / pw64 + 1));
            // The colors weighted by their alpha, and the alpha.
            let (mut sum, mut cover) = ([0u64; 3], 0u64);
            for y in y0..y1.min(h) {
                for x in x0..x1.min(w) {
                    let (rgb, a) = pixel((y * w + x) as usize);
                    for (t, v) in sum.iter_mut().zip(rgb) {
                        *t += u64::from(v) * a;
                    }
                    cover += a;
                }
            }
            let count = ((y1.min(h) - y0) * (x1.min(w) - x0)).max(1);
            let [r, g, b] = sum.map(|t| (t + cover / 2).checked_div(cover).unwrap_or(0).min(255) as u8);
            rows.extend_from_slice(&[((cover + count / 2) / count).min(255) as u8, r, g, b]);
        }
    }
    (pw, ph, rows)
}

/// The samples a pixel of image type `kind` has.
fn channels(kind: u8) -> u8 {
    match kind {
        1 => 1,
        4 => 4,
        _ => 3,
    }
}
