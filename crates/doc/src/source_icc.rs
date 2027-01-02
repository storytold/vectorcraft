//! Gray and RGB image samples converted to sRGB from the ICC profile their file embeds: the
//! renderer draws them so, linked-image previews store them so, and the Eyedropper samples them so.
//! CMYK images are drawn from their inks, and an image without a usable gray or RGB profile keeps
//! its samples as they are.

use std::cell::RefCell;
use std::sync::Arc;

use image::DynamicImage;
use vectorcraft_color::cms::{Cms, IccProfile, Intent, ProfileKind};

/// The converter processes this many pixels at a time.
const RUN: usize = 4096;

/// The bytes [`convert`]'s buffers take: up to three values a pixel in, three out, as `f32`.
pub const RUN_BYTES: u64 = (RUN * 6 * 4) as u64;

/// The bytes converting the rows of an image `width` pixels wide, of gray (`color` false) or RGB
/// samples, from ICC profile `icc` takes besides the rows themselves: the color engine's copy of
/// the profile, a converted 16-bit RGBA row and [`RUN_BYTES`]. 0 without a profile of the samples'
/// color space ([`crate::cmyk::valid_icc`]), which leaves the rows as they are.
pub fn row_scratch(icc: Option<&[u8]>, color: bool, width: u32) -> u64 {
    let space = if color { *b"RGB " } else { *b"GRAY" };
    icc.filter(|icc| crate::cmyk::valid_icc(icc, space))
        .map_or(0, |icc| (icc.len() as u64).saturating_add(u64::from(width) * 8).saturating_add(RUN_BYTES))
}

/// The profile the gray (`color` false) or RGB samples of an image are converted from: `icc` when
/// it is a well-formed profile of their color space ([`crate::cmyk::valid_icc`], at most
/// [`crate::cmyk::MAX_ICC`] bytes) that the CMS reads and that is not sRGB ([`is_srgb`]). `None`
/// leaves the samples as they are.
pub fn source_profile(icc: Option<&[u8]>, color: bool) -> Option<IccProfile> {
    let (icc, profile) = read_profile(icc, color)?;
    (!is_srgb(icc, &profile, color)).then_some(profile)
}

/// The profile gray (`color` false) or RGB samples are in: `icc` when it is one [`source_profile`]
/// can read, an sRGB one included.
pub fn sample_profile(icc: Option<&[u8]>, color: bool) -> Option<IccProfile> {
    read_profile(icc, color).map(|(_, profile)| profile)
}

/// Whether RGB samples can be stored as they are beside `icc`, which `profile` was read from: a
/// well-formed RGB profile an image can be tagged with ([`crate::cmyk::valid_icc`]) that converts
/// with the relative colorimetric intent, as the image's readers convert it.
pub fn carries_rgb(icc: &[u8], profile: &IccProfile) -> bool {
    crate::cmyk::valid_icc(icc, *b"RGB ") && profile.to_srgb(&[1.0; 3], Intent::RelativeColorimetric).is_some()
}

/// The RGB profile `icc` that the pixels of an AVIF or a HEIC image are in. `None` for one that can't
/// be read, isn't of RGB colors or converts nothing, where the image's `nclx` color description counts.
pub fn rgb_source(icc: &[u8]) -> Option<IccProfile> {
    let profile = IccProfile::from_bytes(None, icc).ok().filter(|p| p.kind == ProfileKind::Rgb)?;
    profile.to_srgb(&[1.0; 3], Intent::RelativeColorimetric).is_some().then_some(profile)
}

fn read_profile(icc: Option<&[u8]>, color: bool) -> Option<(&[u8], IccProfile)> {
    let space = if color { *b"RGB " } else { *b"GRAY" };
    let icc = icc.filter(|icc| crate::cmyk::valid_icc(icc, space))?;
    Some((icc, IccProfile::from_bytes(None, icc).ok()?))
}

/// The color settings that turn the inks of a file into RGB: the active ones, with `icc`, the
/// profile the file embeds, as their CMYK space when it is a well-formed CMYK profile
/// ([`crate::cmyk::valid_icc`]) with a usable transform. The active ones alone otherwise.
pub fn cmyk_source(icc: Option<&[u8]>) -> Arc<Cms> {
    let own = icc.filter(|icc| crate::cmyk::valid_icc(icc, *b"CMYK")).and_then(|icc| IccProfile::from_bytes(None, icc).ok());
    cmyk_source_of(own.map(Arc::new))
}

/// [`cmyk_source`] of a file whose well-formed CMYK profile `profile` has been read.
pub fn cmyk_source_of(profile: Option<Arc<IccProfile>>) -> Arc<Cms> {
    let active = vectorcraft_color::cms::active();
    let own = profile.and_then(|profile| active.with_cmyk_profile(profile).ok());
    note(Noted { inks: Some(InkSource::of(&active, own.is_some())), previews: None });
    own.map_or(active, Arc::new)
}

/// Adds `inks` to what [`watch_inks`] notes on this thread: art read earlier, used now in place of a
/// new read, whose inks became RGB through them. Nothing outside a watch.
pub fn note_inks(inks: &InkSource) {
    note(Noted { inks: Some(inks.clone()), previews: None });
}

/// Notes, for [`watch_inks_and_previews`], that a CMYK image's inks were converted to the colors shown
/// with the active settings, through the profile its file embeds with `own`.
pub fn note_ink_preview(own: bool) {
    note(Noted { inks: None, previews: Some(InkSource::of(&vectorcraft_color::cms::active(), own)) });
}

/// Adds `more` to what the read watched on this thread noted, if one is.
fn note(more: Noted) {
    WATCHED.with(|watched| {
        if let Some(noted) = watched.borrow_mut().as_mut() {
            add(&mut noted.inks, more.inks);
            add(&mut noted.previews, more.previews);
        }
    });
}

fn add(inks: &mut Option<InkSource>, more: Option<InkSource>) {
    if let Some(more) = more {
        inks.get_or_insert_default().add(more);
    }
}

/// The color settings a read turned ink amounts into RGB with ([`watch_inks`]).
#[derive(Clone, Debug, Default)]
pub struct InkSource {
    /// The settings whose CMYK space inks went through. `None` when none did.
    settings: Option<Arc<Cms>>,
    /// The black-point compensation inks went through a profile their own file embeds with. `None`
    /// when none did.
    own_bpc: Option<bool>,
}

impl InkSource {
    /// Inks that went through `cms`, both through its CMYK space and through a profile of their file.
    pub fn through(cms: Arc<Cms>) -> Self {
        Self { own_bpc: Some(cms.settings().bpc), settings: Some(cms) }
    }

    /// The settings whose CMYK space inks went through, if any did.
    pub fn settings(&self) -> Option<&Cms> {
        self.settings.as_deref()
    }

    /// Inks that went through the CMYK space of the settings `active`, or with `own` through a profile
    /// their file embeds.
    fn of(active: &Arc<Cms>, own: bool) -> Self {
        Self { settings: (!own).then(|| Arc::clone(active)), own_bpc: own.then_some(active.settings().bpc) }
    }

    /// Adds the inks of `more`. One read can turn the inks of several files into RGB, each through a space
    /// of its own: the first of each kind is kept.
    pub fn add(&mut self, more: Self) {
        self.settings = self.settings.take().or(more.settings);
        self.own_bpc = self.own_bpc.or(more.own_bpc);
    }

    /// Would some of the inks become other colors in the color settings `now`? For those that went
    /// through their file's own profile, only black-point compensation counts.
    pub fn changed(&self, now: &Cms) -> bool {
        self.settings.as_ref().is_some_and(|through| !through.shows_inks_as(now)) || self.own_bpc.is_some_and(|bpc| bpc != now.settings().bpc)
    }
}

/// What a watched read noted so far.
#[derive(Default)]
struct Noted {
    /// The color settings of the inks it turned into RGB.
    inks: Option<InkSource>,
    /// The color settings of the previews it made of CMYK images, which keep their inks.
    previews: Option<InkSource>,
}

std::thread_local! {
    /// `None` when no read is watched.
    static WATCHED: RefCell<Option<Noted>> = const { RefCell::new(None) };
}

/// Runs `read` → its result, and the color settings [`cmyk_source`] gave it on this thread, or
/// [`note_inks`] added: `None` when it turned no inks into RGB. When it used both the CMYK space of
/// the settings and a profile of a file, both are noted. A watch around this one is not told.
pub fn watch_inks<R>(read: impl FnOnce() -> R) -> (R, Option<InkSource>) {
    let (r, noted) = watch(read);
    (r, noted.inks)
}

/// Like [`watch_inks`], with the settings used for linked image previews also counted.
pub fn watch_inks_and_previews<R>(read: impl FnOnce() -> R) -> (R, Option<InkSource>) {
    let (r, Noted { mut inks, previews }) = watch(read);
    add(&mut inks, previews);
    (r, inks)
}

fn watch<R>(read: impl FnOnce() -> R) -> (R, Noted) {
    /// Puts back what was noted around this call, when it returns or unwinds.
    struct Restore(Option<Noted>);
    impl Drop for Restore {
        fn drop(&mut self) {
            WATCHED.with(|watched| *watched.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(WATCHED.with(|watched| watched.borrow_mut().replace(Noted::default())));
    let r = read();
    let noted = WATCHED.with(|watched| watched.borrow_mut().take()).unwrap_or_default();
    (r, noted)
}

/// [`watch_inks`] for one file of a larger read: what it notes, the previews included, counts for a watch
/// around this call too.
pub fn watch_inks_within<R>(read: impl FnOnce() -> R) -> (R, Option<InkSource>) {
    let (r, noted) = watch(read);
    let inks = noted.inks.clone();
    note(noted);
    (r, inks)
}

/// The color settings in effect on a thread that hands work over to another one
/// ([`crate::depth::with_deep_stack`]), and whether it watches the inks that become RGB.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Handed {
    /// The settings of [`vectorcraft_color::cms::with_active`], if the thread is inside it.
    settings: Option<Arc<Cms>>,
    watched: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Handed {
    /// Those of this thread.
    pub(crate) fn over() -> Self {
        Self { settings: vectorcraft_color::cms::scoped(), watched: WATCHED.with(|watched| watched.borrow().is_some()) }
    }

    /// Runs `work` on the other thread under them → its result, and the [`HandedInks`] noted there for
    /// [`Self::take_back`].
    pub(crate) fn run<R>(self, work: impl FnOnce() -> R) -> (R, HandedInks) {
        let work = || match self.settings {
            Some(settings) => vectorcraft_color::cms::with_active(settings, work),
            None => work(),
        };
        let (r, noted) = if self.watched { watch(work) } else { (work(), Noted::default()) };
        (r, HandedInks(noted))
    }

    /// Notes, on the thread that handed the work over, the inks [`Self::run`] noted.
    pub(crate) fn take_back(HandedInks(noted): HandedInks) {
        note(noted);
    }
}

/// What [`Handed::run`] noted on the other thread.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct HandedInks(Noted);

/// How image-derived artwork reads RGB or gray samples in the active document. A matching
/// working RGB profile keeps its own components. Other profiles use the same display conversion
/// as the renderer, and untagged or unusable profiles already contain display samples.
pub struct SampleProfile {
    working: bool,
    source: Option<IccProfile>,
}

impl SampleProfile {
    pub fn resolve(icc: Option<&[u8]>, color: bool) -> Self {
        let Some((icc, source)) = read_profile(icc, color) else { return Self { working: false, source: None } };
        let working = color && vectorcraft_color::cms::active().uses_rgb_icc(&source);
        let source = (!working && !is_srgb(icc, &source, color)).then_some(source);
        Self { working, source }
    }

    pub fn uses_working_rgb(&self) -> bool {
        self.working
    }

    /// Whether the source has a nonmatching profile that needs display conversion.
    pub fn needs_conversion(&self) -> bool {
        self.source.is_some()
    }

    /// The profile the samples are converted from to sRGB, when they need it.
    pub fn into_source(self) -> Option<IccProfile> {
        self.source
    }

    /// Convert a bounded run in place, keeping its alpha. If no transform is available, the
    /// pixels stay as they were, as in the renderer.
    pub fn convert_rgba(&self, rgba: &mut [[u8; 4]], scratch: &mut Scratch) {
        if let Some(source) = &self.source {
            let _ = rgba_in_srgb(rgba, source, source.kind == vectorcraft_color::cms::ProfileKind::Gray, scratch);
        }
    }

    /// Convert RGB pixels in place to the active document's RGB space, from the profile they are in
    /// and not through sRGB, so that colors outside sRGB keep their place. Pixels that are in that
    /// space already stay as they are. Pixels without a usable profile, and those that can't be
    /// converted from theirs, are taken as sRGB, as the renderer shows them.
    pub fn convert_to_working_rgb(&self, rgb: &mut [[u8; 3]]) {
        let cms = vectorcraft_color::cms::active();
        if self.working || (self.source.is_none() && cms.rgb_is_srgb()) {
            return;
        }
        let (mut src, mut dst) = (Vec::with_capacity(RUN * 3), vec![0.0; RUN * 3]);
        let mut convert = |source: Option<&IccProfile>, rgb: &mut [[u8; 3]]| {
            for run in rgb.chunks_mut(RUN) {
                src.clear();
                src.extend(run.as_flattened().iter().map(|v| f32::from(*v) / 255.0));
                let dst = dst.get_mut(..src.len())?;
                // A failed conversion fails on its first run, before any sample changed.
                cms.rgb_pixels_to_rgb(source, &src, dst)?;
                run.as_flattened_mut().iter_mut().zip(dst).for_each(|(v, x)| *v = (*x * 255.0).round() as u8);
            }
            Some(())
        };
        if self.source.as_ref().and_then(|source| convert(Some(source), rgb)).is_none() && !cms.rgb_is_srgb() {
            let _ = convert(None, rgb);
        }
    }
}

/// The largest change, as a fraction of a sample's full scale, that converting with an sRGB
/// profile may make: 16 steps of a 16-bit sample.
const SRGB_TOLERANCE: f32 = 16.0 / 65_535.0;

/// Whether gray (`color` false) or RGB profile `p`, read from `icc`, is sRGB. It must be a
/// tone-curve profile (with an RGB matrix), with no lookup-table tag (`A2B*` or `D2B*`), and
/// converting from it to sRGB must move no sample by more than [`SRGB_TOLERANCE`] over 1,024 gray
/// levels, and for RGB over 1,024 levels of each primary as well. A tone-curve profile converts
/// with its curves and matrix alone, and the ramps cover each curve with its matrix column. The
/// profile's data decides, not its name.
fn is_srgb(icc: &[u8], p: &IccProfile, color: bool) -> bool {
    const RAMP: u16 = 1024;
    let be = |at: usize| icc.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
    let tags = be(128).unwrap_or(0) as usize;
    let lut = (0..tags).any(|i| icc.get(132 + i * 12..135 + i * 12).is_some_and(|sig| sig == b"A2B" || sig == b"D2B"));
    if lut {
        return false;
    }
    let level = |i: u16| f32::from(i) / f32::from(RAMP - 1);
    let (n, src): (usize, Vec<f32>) = if color {
        // RUN pixels: the probe's buffers take RUN_BYTES, as a converted run's do.
        let ramps = (0..RAMP).flat_map(|i| {
            let v = level(i);
            [v, 0.0, 0.0, 0.0, v, 0.0, 0.0, 0.0, v, v, v, v]
        });
        (3, ramps.collect())
    } else {
        (1, (0..RAMP).map(level).collect())
    };
    let mut dst = vec![0.0; src.len() / n * 3];
    p.to_srgb_pixels(&src, &mut dst, Intent::RelativeColorimetric).is_some()
        && src
            .chunks_exact(n)
            .zip(dst.as_chunks::<3>().0)
            .all(|(s, d)| d.iter().enumerate().all(|(i, v)| (v - s.get(i).or(s.first()).copied().unwrap_or(0.0)).abs() <= SRGB_TOLERANCE))
}

/// `img` with its samples converted from ICC profile `icc` ([`source_profile`]) to sRGB, a gray
/// image staying gray. Alpha is left as it is. `img` comes back unchanged without a usable
/// profile, when the CMS can't convert from it, and for an image of another kind of samples.
pub fn in_srgb(mut img: DynamicImage, icc: Option<&[u8]>) -> DynamicImage {
    if let Some(profile) = source_profile(icc, img.color().has_color()) {
        convert_image(&mut img, &profile);
    }
    img
}

/// Decoded image `img` as straight 8-bit RGBA in sRGB, its gray or RGB samples converted from the
/// ICC profile it carries by the rules of [`in_srgb`]. The samples the renderer reads at 16 bits
/// ([`converts_deep`]) are converted before they are rounded, as it draws them.
pub fn shown_rgba8(img: &craft_image_codecs::Image) -> Vec<u8> {
    let gray = img.layout().is_gray();
    let Some(profile) = source_profile(img.icc.as_deref(), !gray) else { return img.to_rgba8() };
    let deep = if converts_deep(img) { deep_in_srgb(img, &profile, gray) } else { None };
    deep.unwrap_or_else(|| shown_rgba8_by_number(img))
}

/// [`shown_rgba8`] with every sample rounded to 8 bits before it is converted: pixels with the same
/// 8-bit numbers, which a color picked from the image names, get the same color.
pub fn shown_rgba8_by_number(img: &craft_image_codecs::Image) -> Vec<u8> {
    let gray = img.layout().is_gray();
    let mut rgba = img.to_rgba8();
    if let Some(profile) = source_profile(img.icc.as_deref(), !gray) {
        // A failed conversion fails on its first run, before any sample changed.
        let _converted = rgba_in_srgb(rgba.as_chunks_mut::<4>().0, &profile, gray, &mut Scratch::default());
    }
    rgba
}

/// Whether the samples of `img` are converted from its profile at 16 bits: 16-bit integers, and the
/// floating-point gray samples that [`crate::decode::decode_image`] makes 16-bit.
pub fn converts_deep(img: &craft_image_codecs::Image) -> bool {
    img.sample_type() == craft_image_codecs::SampleType::U16 || (img.layout().is_gray() && img.sample_type().is_float())
}

/// `img` as RGBA, converted from `profile` to sRGB at 16 bits, a run of pixels at a time, and then
/// rounded to 8 bits. `None` when the CMS can't convert from `profile`.
fn deep_in_srgb(img: &craft_image_codecs::Image, profile: &IccProfile, gray: bool) -> Option<Vec<u8>> {
    use craft_image_codecs::{ChannelLayout, SampleType, convert_samples};

    let from = (img.layout(), img.sample_type());
    let pixel = from.0.channels() * from.1.bytes();
    let mut out = Vec::with_capacity(img.pixel_count() * 4);
    let mut scratch = Scratch::default();
    let mut run: Vec<[u16; 4]> = Vec::with_capacity(RUN);
    for pixels in img.data().chunks(RUN * pixel) {
        let width = u32::try_from(pixels.len() / pixel).ok()?;
        let rgba = convert_samples(pixels, width, 1, from, (ChannelLayout::Rgba, SampleType::U16)).ok()?;
        run.clear();
        run.extend(rgba.as_chunks::<8>().0.iter().map(|&[r0, r1, g0, g1, b0, b1, a0, a1]| {
            [u16::from_ne_bytes([r0, r1]), u16::from_ne_bytes([g0, g1]), u16::from_ne_bytes([b0, b1]), u16::from_ne_bytes([a0, a1])]
        }));
        rgba16_in_srgb(&mut run, profile, gray, &mut scratch)?;
        out.extend(run.as_flattened().iter().map(|&v| crate::cmyk::rounded(v)));
    }
    Some(out)
}

/// Converts an image in place using the same rules as [`in_srgb`].
pub(crate) fn convert_image(img: &mut DynamicImage, p: &IccProfile) {
    let (to8, to16) = (|v: f32| v.round() as u8, |v: f32| v.round() as u16);
    // A failed conversion fails on its first run, before any sample changed.
    let _converted = match img {
        DynamicImage::ImageLuma8(b) => convert(b, 1, 1, 1, p, 255.0, to8),
        DynamicImage::ImageLumaA8(b) => convert(b, 1, 2, 1, p, 255.0, to8),
        DynamicImage::ImageRgb8(b) => convert(b, 3, 3, 3, p, 255.0, to8),
        DynamicImage::ImageRgba8(b) => convert(b, 3, 4, 3, p, 255.0, to8),
        DynamicImage::ImageLuma16(b) => convert(b, 1, 1, 1, p, 65_535.0, to16),
        DynamicImage::ImageLumaA16(b) => convert(b, 1, 2, 1, p, 65_535.0, to16),
        DynamicImage::ImageRgb16(b) => convert(b, 3, 3, 3, p, 65_535.0, to16),
        DynamicImage::ImageRgba16(b) => convert(b, 3, 4, 3, p, 65_535.0, to16),
        DynamicImage::ImageRgb32F(b) => convert(b, 3, 3, 3, p, 1.0, |v| v),
        DynamicImage::ImageRgba32F(b) => convert(b, 3, 4, 3, p, 1.0, |v| v),
        _ => None,
    };
}

/// Straight (not premultiplied) RGBA pixels `rgba` with their colors converted from `p` to sRGB.
/// With `gray`, the pixels are gray (red, green and blue alike) and `p` is a gray profile: each
/// stays gray. `None`, with the pixels unchanged, when the CMS can't convert from `p`.
pub fn rgba_in_srgb(rgba: &mut [[u8; 4]], p: &IccProfile, gray: bool, scratch: &mut Scratch) -> Option<()> {
    let n = if gray { 1 } else { 3 };
    scratch.convert(rgba.as_flattened_mut(), [n, 4, 3], p, 255.0, |v| v.round() as u8)
}

/// [`rgba_in_srgb`] of 16-bit pixels.
pub fn rgba16_in_srgb(rgba: &mut [[u16; 4]], p: &IccProfile, gray: bool, scratch: &mut Scratch) -> Option<()> {
    let n = if gray { 1 } else { 3 };
    scratch.convert(rgba.as_flattened_mut(), [n, 4, 3], p, 65_535.0, |v| v.round() as u16)
}

/// 16-bit samples `data`, given as their bytes in this computer's order with `channels` samples a
/// pixel (gray or RGB, with or without alpha), converted from `profile` to sRGB when there is one and
/// then rounded to 8 bits. They stay in the buffer they came in, whose spare half is given back.
/// When the CMS can't convert from `profile`, they are only rounded.
pub(crate) fn eight_bit_srgb(mut data: Vec<u8>, channels: usize, mut profile: Option<&IccProfile>) -> Vec<u8> {
    let colors = if channels < 3 { 1 } else { 3 };
    let mut scratch = Scratch::default();
    let mut run: Vec<u16> = Vec::with_capacity(RUN * channels);
    let samples = data.len() / 2;
    let mut done = 0;
    while done < samples {
        let end = samples.min(done + RUN * channels);
        run.clear();
        run.extend(data.get(done * 2..end * 2).unwrap_or_default().as_chunks::<2>().0.iter().map(|&s| u16::from_ne_bytes(s)));
        // A failed conversion fails on its first run, before any sample changed.
        if profile.is_some_and(|p| scratch.convert(&mut run, [colors, channels, colors], p, 65_535.0, |v| v.round() as u16).is_none()) {
            profile = None;
        }
        // Each sample goes to half its own offset or before it, so none is written over unread.
        for (to, &s) in data.get_mut(done..end).unwrap_or_default().iter_mut().zip(&run) {
            *to = crate::cmyk::rounded(s);
        }
        done = end;
    }
    data.truncate(samples);
    data.shrink_to_fit();
    data
}

/// The mean of the sRGB channels, used to keep a converted gray sample neutral.
pub fn neutral_srgb(rgb: &[f32; 3]) -> f32 {
    rgb.iter().sum::<f32>() / 3.0
}

/// Convert the first `n` samples (1: gray, 3: RGB) of each pixel of `samples`, `stride` samples a
/// pixel, from ICC profile `p` to sRGB with the relative colorimetric intent, a run of pixels at a
/// time. The sRGB values go into the first `out` samples of each pixel: a gray pixel takes the mean
/// of its sRGB values in each. `max` is a sample's largest value, and `back` turns a value of 0 to
/// `max` into a sample. `None` when the transform fails, which it does on the first run, before
/// any sample changed.
fn convert<T: Copy + Into<f32>>(
    samples: &mut [T],
    n: usize,
    stride: usize,
    out: usize,
    p: &IccProfile,
    max: f32,
    back: impl Fn(f32) -> T,
) -> Option<()> {
    Scratch::default().convert(samples, [n, stride, out], p, max, back)
}

/// The float buffers [`rgba_in_srgb`] and [`rgba16_in_srgb`] convert with, kept from one row of an
/// image to the next.
#[derive(Default)]
pub struct Scratch {
    src: Vec<f32>,
    dst: Vec<f32>,
}

impl Scratch {
    fn convert<T: Copy + Into<f32>>(
        &mut self,
        samples: &mut [T],
        [n, stride, out]: [usize; 3],
        p: &IccProfile,
        max: f32,
        back: impl Fn(f32) -> T,
    ) -> Option<()> {
        self.src.clear();
        self.src.reserve(RUN * n);
        self.dst.resize(RUN * 3, 0.0);
        for run in samples.chunks_mut(RUN * stride) {
            self.src.clear();
            self.src.extend(run.chunks_exact(stride).flat_map(|px| px.iter().take(n).map(|v| (*v).into() / max)));
            let rgb = self.dst.get_mut(..self.src.len() / n * 3)?;
            p.to_srgb_pixels(&self.src, rgb, Intent::RelativeColorimetric)?;
            for (px, rgb) in run.chunks_exact_mut(stride).zip(rgb.as_chunks::<3>().0) {
                let gray = neutral_srgb(rgb);
                for (i, v) in px.iter_mut().take(out).enumerate() {
                    let c = if n == 1 { gray } else { rgb.get(i).copied().unwrap_or(gray) };
                    *v = back(c.clamp(0.0, 1.0) * max);
                }
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_color::cms;

    /// An sRGB profile is not converted from, and a wide-gamut RGB profile is.
    #[test]
    fn an_srgb_profile_leaves_the_samples_as_they_are() {
        let srgb = cms::icc_bytes(cms::SRGB).unwrap();
        assert!(source_profile(Some(&srgb), true).is_none(), "sRGB");
        let wide = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap();
        assert!(source_profile(Some(&wide), true).is_some(), "wide-gamut RGB");
    }

    /// A read of several files depends on the CMYK space of the settings when one of them has no
    /// profile, and on black-point compensation when one has its own, in either order. The device
    /// space doesn't use black-point compensation.
    #[test]
    fn a_read_of_several_files_notes_each_way_their_inks_became_rgb() {
        let settings = |cmyk: &str, bpc| Arc::new(Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), bpc, ..Default::default() }).unwrap());
        let own = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        let (untagged, tagged) = (None, Some(&own[..]));
        /// The profiles of the files, and whether their inks change with the compensation and with the CMYK space.
        type Case<'a> = (&'a [Option<&'a [u8]>], [bool; 2]);
        let cases: [Case; 4] =
            [(&[untagged], [false, true]), (&[tagged], [true, false]), (&[untagged, tagged], [true, true]), (&[tagged, untagged], [true, true])];
        for (files, changes) in cases {
            let read = || files.iter().for_each(|icc| drop(cmyk_source(*icc)));
            let ((), noted) = cms::with_active(settings(cms::DEVICE_CMYK, true), || watch_inks(read));
            let noted = noted.unwrap();
            let tags: Vec<_> = files.iter().map(|icc| icc.is_some()).collect();
            assert!(!noted.changed(&settings(cms::DEVICE_CMYK, true)), "{tags:?}: the same settings");
            let changed = [(cms::DEVICE_CMYK, false), (cms::FOGRA51_CMYK, true)].map(|(cmyk, bpc)| noted.changed(&settings(cmyk, bpc)));
            assert_eq!(changed, changes, "{tags:?}");
        }
    }

    /// Work moved to a thread with a deep stack turns inks into RGB with the color settings in effect
    /// where it was moved from, and what it notes of them is noted there.
    #[test]
    fn a_deep_stack_thread_keeps_the_color_settings_and_the_watch_of_the_inks() {
        let settings = |cmyk: &str| Arc::new(Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap());
        let magenta = || cmyk_source(None).cmyk_to_srgb([0.0, 1.0, 0.0, 0.0], false).map(|v| (v * 255.0).round() as u8);
        let moved = || crate::depth::with_deep_stack(magenta);
        let (shown, noted) = cms::with_active(settings(cms::DEVICE_CMYK), || watch_inks(moved));
        assert_eq!(shown, [255, 0, 255]);
        let noted = noted.expect("noted where the work was moved from");
        assert!(!noted.changed(&settings(cms::DEVICE_CMYK)) && noted.changed(&settings(cms::GENERIC_CMYK)));
        let (read, noted) = watch_inks(|| crate::depth::with_deep_stack(|| 1));
        assert!(read == 1 && noted.is_none(), "no inks became RGB");
    }

    /// Art read earlier depends on the same settings where it is used again: a watch told of its inks
    /// notes the CMYK space and the compensation they went through, and only its own watch does.
    #[test]
    fn a_watch_told_of_inks_read_earlier_notes_their_settings() {
        let settings = |cmyk: &str, bpc| Arc::new(Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), bpc, ..Default::default() }).unwrap());
        let own = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        for (icc, changes) in [(None, [false, true]), (Some(&own[..]), [true, false])] {
            let read = || watch_inks(|| drop(cmyk_source(icc))).1;
            let (kept, around) = cms::with_active(settings(cms::DEVICE_CMYK, true), || watch_inks(read));
            let kept = kept.unwrap();
            assert!(around.is_none(), "a watch around another is not told");
            let ((), told) = cms::with_active(settings(cms::GENERIC_CMYK, true), || watch_inks(|| note_inks(&kept)));
            let told = told.unwrap();
            let changed = [(cms::DEVICE_CMYK, false), (cms::FOGRA51_CMYK, true)].map(|(cmyk, bpc)| told.changed(&settings(cmyk, bpc)));
            assert_eq!(changed, changes, "its own profile: {}", icc.is_some());
        }
    }

    /// The watch of one file gives the inks that became RGB, not those of a preview, and a watch around it
    /// counts both, also when the preview is made on a thread with a deep stack.
    #[test]
    fn a_watch_within_another_passes_the_previews_on() {
        let settings = |cmyk: &str| Arc::new(Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap());
        let preview = || crate::depth::with_deep_stack(|| note_ink_preview(false));
        let one_file = || watch_inks_within(preview).1;
        let (within, noted) = cms::with_active(settings(cms::DEVICE_CMYK), || watch_inks_and_previews(one_file));
        assert!(within.is_none(), "the image keeps its inks");
        let noted = noted.expect("the preview counts around it");
        assert!(!noted.changed(&settings(cms::DEVICE_CMYK)) && noted.changed(&settings(cms::GENERIC_CMYK)));
        let (_, noted) = watch_inks(one_file);
        assert!(noted.is_none(), "a watch of the inks alone leaves previews out");
    }

    /// Only a well-formed RGB profile is stored beside RGB samples.
    #[test]
    fn rgb_samples_are_stored_beside_an_rgb_profile_alone() {
        let carried = |icc: &[u8]| carries_rgb(icc, &IccProfile::from_bytes(None, icc).unwrap());
        let wide = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        assert!(carried(&wide) && carried(&cms::icc_bytes(cms::SRGB).unwrap()));
        assert!(!carried(&cms::icc_bytes(cms::GRAY).unwrap()), "gray");
        // Bytes past the size the header declares.
        assert!(!carries_rgb(&[&wide[..], &[0; 4]].concat(), &IccProfile::from_bytes(None, &wide).unwrap()), "padded");
    }

    /// The pixels an image shows are converted from its profile, their alpha kept, and are its
    /// numbers without one.
    #[test]
    fn shown_pixels_are_converted_from_the_embedded_profile() {
        use craft_image_codecs::{ChannelLayout, Image};
        let numbers = vec![200u8, 40, 90, 128, 255, 255, 255, 0];
        let img = Image::from_u8(2, 1, ChannelLayout::Rgba, numbers.clone()).unwrap();
        assert_eq!(shown_rgba8(&img), numbers);
        let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        let shown = shown_rgba8(&img.with_icc(Some(icc.clone())));
        let rgba = image::RgbaImage::from_raw(2, 1, numbers.clone()).unwrap();
        assert_eq!(shown, in_srgb(DynamicImage::ImageRgba8(rgba), Some(&icc)).into_bytes());
        assert_ne!(shown[..3], numbers[..3]);
        assert_eq!((shown[3], shown[7]), (128, 0));
    }

    /// A profile with a lookup-table tag is not taken as sRGB, though its curves match sRGB's.
    #[test]
    fn a_lookup_table_profile_is_not_taken_as_srgb() {
        let srgb = cms::icc_bytes(cms::SRGB).unwrap().to_vec();
        let p = IccProfile::from_bytes(None, &srgb).unwrap();
        assert!(is_srgb(&srgb, &p, true), "the tone-curve profile");
        for lut in [b"A2B0", b"A2B1", b"D2B0"] {
            let mut icc = srgb.clone();
            let desc = (0..u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize)
                .map(|i| 132 + i * 12)
                .find(|e| &icc[*e..*e + 4] == b"desc")
                .unwrap();
            icc[desc..desc + 4].copy_from_slice(lut);
            assert!(!is_srgb(&icc, &p, true), "with an {} tag", String::from_utf8_lossy(lut));
        }
    }

    /// Every 16-bit sample of an image tagged sRGB comes back unchanged.
    #[test]
    fn a_16_bit_srgb_image_keeps_every_sample() {
        let samples: Vec<u16> = (0..=u16::MAX).flat_map(|v| [v, v.wrapping_add(21_845), v.wrapping_add(43_690)]).collect();
        let img = image::ImageBuffer::<image::Rgb<u16>, _>::from_raw(256, 256, samples.clone()).unwrap();
        let srgb = cms::icc_bytes(cms::SRGB).unwrap();
        let out = in_srgb(DynamicImage::ImageRgb16(img), Some(&srgb));
        let out = out.as_rgb16().expect("still 16-bit RGB");
        assert!(out.as_raw() == &samples, "samples changed");
    }

    /// #13965: an image tagged with the file a built-in space exports as is in that working space,
    /// so its samples stay as they are. In another working space they convert to sRGB.
    #[test]
    fn an_image_in_the_builtin_working_space_keeps_its_samples() {
        for name in [cms::DISPLAY_P3, cms::PROPHOTO_RGB, cms::WIDE_GAMUT_RGB] {
            let icc = cms::icc_bytes(name).unwrap();
            let sampled = |working: &str| {
                let settings = cms::ColorSettings { rgb: working.into(), ..Default::default() };
                cms::with_active(std::sync::Arc::new(cms::Cms::new(&settings).unwrap()), || {
                    let profile = SampleProfile::resolve(Some(&icc), true);
                    let mut px = [[200u8, 40, 90, 128]];
                    profile.convert_rgba(&mut px, &mut Scratch::default());
                    (profile.uses_working_rgb(), px)
                })
            };
            assert_eq!(sampled(name), (true, [[200, 40, 90, 128]]), "{name}");
            let (working, px) = sampled(cms::SRGB);
            assert!(!working && px != [[200, 40, 90, 128]], "{name}: {px:?}");
        }
    }

    /// Pixels converted to the document's RGB space show as they did: through that space's profile
    /// they give the sRGB color of their own profile, or their own numbers without a usable one.
    /// Those already in that space, sRGB included, keep their numbers.
    #[test]
    fn pixels_converted_to_the_working_space_show_the_same() {
        let icc = |name: &str| Some(cms::icc_bytes(name).unwrap().to_vec());
        let from = [[200u8, 60, 40], [90, 120, 100], [0, 0, 0], [255, 255, 255]];
        for (own, working, kept) in [
            (None, cms::DISPLAY_P3, false),
            (Some(vec![7; 200]), cms::DISPLAY_P3, false),
            (icc(cms::SRGB), cms::DISPLAY_P3, false),
            (icc(cms::WIDE_GAMUT_RGB), cms::DISPLAY_P3, false),
            (icc(cms::WIDE_GAMUT_RGB), cms::SRGB, false),
            (icc(cms::DISPLAY_P3), cms::DISPLAY_P3, true),
            (None, cms::SRGB, true),
            (icc(cms::SRGB), cms::SRGB, true),
        ] {
            cms::with_active(cms::for_document(Some(working), None), || {
                let profile = SampleProfile::resolve(own.as_deref(), true);
                // More pixels than one run.
                let mut px = from.repeat(RUN / 4 + 1);
                profile.convert_to_working_rgb(&mut px);
                assert_eq!(px[..4], px[RUN..], "{working}: the last run converts as the first");
                assert_eq!(px[..4] == from, kept, "{working}: {:?}", &px[..4]);
                let own = own.as_deref().and_then(|icc| IccProfile::from_bytes(None, icc).ok());
                for (px, from) in px.iter().zip(from) {
                    let unit = |px: [u8; 3]| px.map(|v| f32::from(v) / 255.0);
                    let shown = cms::active().rgb_to_srgb(unit(*px));
                    let want = own.as_ref().map_or(unit(from), |own| own.to_srgb(&unit(from), Intent::RelativeColorimetric).unwrap());
                    assert_eq!(
                        [0, 1, 2].map(|i| (shown[i] - want[i]).abs() < 0.02),
                        [true; 3],
                        "{working}: {from:?} as {px:?}, {shown:?} for {want:?}"
                    );
                }
            });
        }
    }
}
