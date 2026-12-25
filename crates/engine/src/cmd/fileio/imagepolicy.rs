//! Color Settings' RGB and CMYK policies for the images a document takes in: a raster image file
//! that File › Open or New from Template reads, File › Place, a pasted bitmap, Replace Image and
//! Embed Image. A policy acts on an image whose embedded ICC profile is not the document's:
//!
//! * Off (and Preserve Numbers for CMYK) keeps the image's color numbers and leaves its profile
//!   out, so they are read as the document's.
//! * Convert to Working Space converts the pixels from the profile into the document's space with
//!   the rendering intent and black-point compensation of Color Settings.
//! * Preserve Embedded Profiles keeps the image as its file has it. A CMYK image, a linked one too,
//!   shows its inks through its own profile in an RGB document.
//!
//! An image without a profile, one of gray samples and a DCS file's plates are kept as they are. A
//! linked image shows its file, so it keeps the file's pixels until it is embedded; that is
//! VectorCraft's own rule.

use std::borrow::Borrow;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use craft_geom::FillRule;
use image::DynamicImage;
use vectorcraft_color::Color;
use vectorcraft_color::cms::{self, Cms, CmykLut, ColorSettings, IccProfile, Policy, ProfileKind};
use vectorcraft_doc::cmyk::{jpeg_with_icc, jpeg_without_icc, untagged_cmyk_tiff, valid_icc};
use vectorcraft_doc::{ColorMode, Document, ImageBlob, Node, NodeKind};

use super::load::{CLIP_KEYWORD, MAX_PNG_CLIP, MAX_RASTER_ALLOC, RasterImage, as_png, image_clip, png_with_clip, stored};
use crate::cancel;
use crate::cmd::Result;
use crate::cmd::colormgmt::CMYK_BPC_WARNING;

/// The converter processes this many pixels at a time.
const RUN: usize = 4096;

/// A CMYK image of more pixels than this converts through a [`CmykLut`], which samples as many
/// colors.
const EXACT_CMYK_PIXELS: u64 = 17 * 17 * 17 * 17;

/// A table's samples between two looks for a cancel.
const CMYK_SAMPLES: usize = 256;

/// The reasons an image keeps its own colors.
const NOT_REWRITTEN: &str = "it is too large, or its pixels can't be written again";
const NO_TRANSFORM: &str = "its profile can't convert with the rendering intent of Color Settings";

/// Why the profile of an RGB or a CMYK image can't be used.
const NOT_RGB: &str = "it is damaged or isn't a profile of RGB colors";
const NOT_CMYK: &str = "it is damaged or isn't a profile of CMYK colors";

/// An image written again, or why it keeps its own colors.
type Remade = std::result::Result<RasterImage, &'static str>;

/// The color policies in force and the color settings of the document that takes images in.
pub struct ImagePolicies {
    cms: Arc<Cms>,
    rgb: Policy,
    cmyk: Policy,
    /// A CMYK image shows its inks through the profile it embeds: the CMYK policy is Preserve
    /// Embedded Profiles and the document is RGB. A CMYK document shows them through its own.
    own_profiles: bool,
    /// The last profile large CMYK images converted from: the layers of a file mostly share one.
    cmyk_table: Mutex<Option<CmykTable>>,
}

/// The conversion from a CMYK profile into the document's, for large images.
#[derive(Clone)]
struct CmykTable {
    /// The profile's bytes.
    icc: Vec<u8>,
    table: Arc<CmykLut>,
    /// Whether it goes without the black-point compensation Color Settings ask for.
    bpc_skipped: bool,
}

/// What the policies do with an image.
enum Plan {
    Keep,
    /// RGB numbers stay, the profile goes.
    RgbNumbers,
    /// Ink amounts stay, the profile goes.
    CmykNumbers,
    ConvertRgb(Arc<IccProfile>),
    /// From the profile, with its bytes.
    ConvertCmyk(Arc<IccProfile>, Vec<u8>),
    /// Convert to Working Space, but the profile for these colors ("RGB", "CMYK") can't be used:
    /// the reason.
    Unusable(&'static str, String),
}

/// The profile the inks of an image taken into a document show through when its own can't be used.
const DOCUMENT_PROFILE: &str = "document's CMYK profile";

/// The images of `blobs` whose inks can show through the CMYK profile their file embeds: those that
/// embed one that can convert, DCS plates left out → their keys, and a note for each profile that
/// can't, each once, saying that the inks show through `other` instead. Reads only the images'
/// headers and profiles.
pub(super) fn shown_through_own_profile<'a>(
    other: &str,
    blobs: impl IntoIterator<Item = (&'a String, &'a ImageBlob)>,
) -> (BTreeSet<String>, Vec<String>) {
    let (mut own, mut notes) = (BTreeSet::new(), vec![]);
    let working = cms::working();
    // The layers of a file mostly share one profile.
    let mut last: Option<(Vec<u8>, bool)> = None;
    for (key, blob) in blobs {
        let Some(icc) = blob.cmyk_icc_profile().filter(|_| !blob.is_separated()) else { continue };
        let usable = match last.take_if(|(checked, _)| *checked == icc) {
            Some((_, usable)) => usable,
            None => match working.with_cmyk_icc(&icc) {
                Ok(_) => true,
                Err(e) => {
                    let note = format!("the CMYK profile the image embeds can't be used ({e}), so its inks show through the {other}");
                    if !notes.contains(&note) {
                        notes.push(note);
                    }
                    false
                }
            },
        };
        if usable {
            own.insert(key.clone());
        }
        last = Some((icc, usable));
    }
    (own, notes)
}

/// Set whether image object `n` shows its inks through the CMYK profile its image embeds
/// ([`vectorcraft_doc::NodeExtras::embedded_profile`]).
pub(crate) fn set_shown_profile(n: &mut Node, own: bool) {
    if n.extras().embedded_profile != own {
        n.extras_mut().embedded_profile = own;
    }
}

impl ImagePolicies {
    /// The policies for an image document `d` takes in.
    pub fn of(d: &Document) -> Self {
        Self::of_settings(d, &cms::working_settings())
    }

    /// The policies for an image an RGB document takes in through the color settings `cms`.
    pub(crate) fn with(cms: Arc<Cms>) -> Self {
        Self::with_settings(cms, &cms::working_settings(), ColorMode::Rgb)
    }

    /// The policies `working`, read from the working settings, has for an image document `d` takes in.
    pub(super) fn of_settings(d: &Document, working: &ColorSettings) -> Self {
        Self::with_settings(crate::cmd::colormgmt::doc_cms(d), working, d.color_mode)
    }

    fn with_settings(cms: Arc<Cms>, working: &ColorSettings, mode: ColorMode) -> Self {
        let own_profiles = working.cmyk_policy == Policy::PreserveEmbedded && mode != ColorMode::Cmyk;
        Self { cms, rgb: working.rgb_policy, cmyk: working.cmyk_policy, own_profiles, cmyk_table: Mutex::default() }
    }

    /// Whether every image comes in as its file has it.
    pub(crate) fn keep_all(&self) -> bool {
        self.rgb == Policy::PreserveEmbedded && self.cmyk == Policy::PreserveEmbedded
    }

    /// Whether [`Self::embedded`] writes the image of `blob` again. Reads only its headers and
    /// profile.
    pub(crate) fn rewrites(&self, blob: &ImageBlob) -> bool {
        !matches!(self.plan(blob), Plan::Keep | Plan::Unusable(..))
    }

    /// Reads only the image's headers and profile.
    fn plan(&self, blob: &ImageBlob) -> Plan {
        if self.keep_all() || blob.is_separated() {
            return Plan::Keep;
        }
        if blob.is_cmyk() {
            return self.plan_cmyk(blob);
        }
        if self.rgb == Policy::PreserveEmbedded {
            return Plan::Keep;
        }
        let Some(icc) = rgb_icc(&blob.bytes) else { return Plan::Keep };
        let own = if valid_icc(&icc, *b"RGB ") { IccProfile::from_bytes(None, &icc).map_err(|e| e.to_string()) } else { Err(NOT_RGB.to_owned()) };
        match own {
            Ok(own) => {
                let both_srgb = || self.cms.rgb_is_srgb() && vectorcraft_doc::source_icc::source_profile(Some(&icc), true).is_none();
                if self.cms.uses_rgb_icc(&own) || both_srgb() {
                    Plan::Keep
                } else if self.rgb == Policy::Convert {
                    Plan::ConvertRgb(Arc::new(own))
                } else {
                    Plan::RgbNumbers
                }
            }
            Err(why) if self.rgb == Policy::Convert => Plan::Unusable("RGB", why),
            // The image shows as one without a profile does.
            Err(_) => Plan::Keep,
        }
    }

    fn plan_cmyk(&self, blob: &ImageBlob) -> Plan {
        if self.cmyk == Policy::PreserveEmbedded {
            return Plan::Keep;
        }
        let Some(icc) = blob.cmyk_icc_profile() else {
            // A profile of other colors says nothing about the inks.
            let other = self.cmyk == Policy::Convert && blob.icc_of_cmyk_image().is_some_and(|icc| !icc.is_empty());
            return if other { Plan::Unusable("CMYK", NOT_CMYK.to_owned()) } else { Plan::Keep };
        };
        if self.cms.cmyk_icc_bytes().is_ok_and(|own| cms::same_cmyk_profile(&own, &icc)) {
            return Plan::Keep;
        }
        if self.cmyk != Policy::Convert {
            return Plan::CmykNumbers;
        }
        match IccProfile::from_bytes(None, &icc) {
            Ok(own) => Plan::ConvertCmyk(Arc::new(own), icc),
            Err(e) => Plan::Unusable("CMYK", e.to_string()),
        }
    }

    /// `img` as the policies take it into the document as an embedded image, with a note when it
    /// keeps its own colors though they ask for a change, or when it converts without the
    /// black-point compensation Color Settings ask for. An image whose pixels can't be read comes
    /// back as it is. An error when the work is canceled. The image says which profile its inks show
    /// through ([`Self::choose_shown_profile`]).
    pub(crate) fn embedded(&self, img: RasterImage) -> Result<(RasterImage, Option<String>)> {
        let (mut img, note) = self.recolored(img)?;
        let shown = self.choose_shown_profile(&mut img);
        Ok((img, note.or(shown)))
    }

    /// Set `img` ([`RasterImage::embedded_profile`]) to show its inks through the CMYK profile its
    /// file embeds when the CMYK policy is Preserve Embedded Profiles, the document is RGB and that
    /// profile can convert, else through the document's → the note for a profile that can't. The
    /// pixels stay as they are, so this also applies to a linked image.
    pub(crate) fn choose_shown_profile(&self, img: &mut RasterImage) -> Option<String> {
        let blobs = self.own_profiles.then_some((&img.key, &img.blob));
        let (own, notes) = shown_through_own_profile(DOCUMENT_PROFILE, blobs);
        img.embedded_profile = Some(!own.is_empty());
        notes.into_iter().next()
    }

    /// [`Self::choose_shown_profile`] for the image objects in `nodes`, opacity masks included, with
    /// the pixels `blobs` holds → its notes, each once.
    pub(crate) fn show_profiles(&self, nodes: &mut [Node], blobs: &BTreeMap<String, ImageBlob>) -> Vec<String> {
        let blobs = self.own_profiles.then_some(blobs).into_iter().flatten();
        let (own, notes) = shown_through_own_profile(DOCUMENT_PROFILE, blobs);
        for n in nodes {
            crate::cmd::place::adopt::each_mut(n, &mut |n| {
                if let NodeKind::Image(im) = &n.kind {
                    let own = own.contains(&im.key);
                    set_shown_profile(n, own);
                }
            });
        }
        notes
    }

    /// `img` with its pixels and profile as the policies take them, and the note
    /// [`Self::embedded`] gives for them.
    fn recolored(&self, img: RasterImage) -> Result<(RasterImage, Option<String>)> {
        let mut bpc_skipped = false;
        let (space, made) = match self.plan(&img.blob) {
            Plan::Keep => {
                let note = self.left_out_note(img.icc_left_out, img.blob.is_cmyk());
                return Ok((img, note));
            }
            Plan::Unusable(space, why) => {
                let note = format!("the {space} profile the image embeds can't be used ({why}), so its colors were not converted");
                return Ok((img, Some(note)));
            }
            Plan::RgbNumbers => ("RGB", self.with_rgb_numbers(&img)),
            Plan::CmykNumbers => ("CMYK", without_cmyk_icc(&img)),
            Plan::ConvertRgb(own) => ("RGB", self.converted_rgb(&img, &own)),
            Plan::ConvertCmyk(own, icc) => ("CMYK", self.converted_cmyk(&img, &own, &icc, &mut bpc_skipped)),
        };
        // A cancel stops a conversion part way.
        cancel::check()?;
        Ok(match made {
            Ok(made) => (RasterImage { note: img.note, ..made }, bpc_skipped.then(|| CMYK_BPC_WARNING.to_owned())),
            Err(why) => (img, Some(format!("Color Settings' {space} policy did not change the image: {why}"))),
        })
    }

    /// The note for an RGB image, or a CMYK one with `cmyk`, whose file embeds a profile that is not
    /// one of those colors (`left_out`: [`RasterImage::icc_left_out`]) when the policy asks to
    /// convert from it. The image shows as one without a profile does.
    fn left_out_note(&self, left_out: bool, cmyk: bool) -> Option<String> {
        let (space, policy, why) = if cmyk { ("CMYK", self.cmyk, NOT_CMYK) } else { ("RGB", self.rgb, NOT_RGB) };
        (left_out && policy == Policy::Convert)
            .then(|| format!("the profile the image embeds can't be used for its {space} colors ({why}), so they were not converted"))
    }

    /// The images `nodes` show, opacity masks included, with the pixels `blobs` holds, as
    /// [`Self::embedded`] takes in their pixels → those it changed, by the key they had, and its
    /// notes, each once. Which profile their inks show through is left to [`Self::show_profiles`].
    pub(crate) fn images_of<'a, N: Borrow<Node> + 'a>(
        &self,
        nodes: impl IntoIterator<Item = &'a N>,
        blobs: &BTreeMap<String, ImageBlob>,
    ) -> Result<(BTreeMap<String, RasterImage>, Vec<String>)> {
        let mut images = vec![];
        for n in nodes {
            vectorcraft_doc::swatches::walk_with_masks(n.borrow(), &mut |n| {
                if let NodeKind::Image(im) = &n.kind {
                    images.push(im);
                }
            });
        }
        let (mut made, mut notes) = (BTreeMap::new(), vec![]);
        for im in images {
            let Some(blob) = blobs.get(&im.key).filter(|_| !made.contains_key(&im.key)) else { continue };
            let (key, blob, ppi) = (im.key.clone(), blob.clone(), super::ppi::resolution(&blob.bytes));
            let clip = image_clip(&blob).map(|path| (path, FillRule::EvenOdd));
            let img =
                RasterImage { key, blob, width: im.width, height: im.height, ppi, clip, note: None, icc_left_out: false, embedded_profile: None };
            let (img, note) = self.recolored(img)?;
            notes.extend(note.filter(|note| !notes.contains(note)));
            made.insert(im.key.clone(), img);
        }
        made.retain(|key, img| *key != img.key);
        Ok((made, notes))
    }

    /// Take in the images of `d`, the document a raster image file opens as (`icc_left_out`:
    /// [`RasterImage::icc_left_out`] of the file's image) → what became of their colors and what the
    /// policies warn of, and whether an image changed. An error, with `d` as it was, when the work
    /// is canceled.
    pub(super) fn open(&self, d: &mut Document, icc_left_out: bool) -> Result<(Vec<String>, bool)> {
        if self.keep_all() {
            return Ok((vec![], false));
        }
        let (made, warned) = self.images_of(&d.layers, &d.images)?;
        let mut notes = vec![];
        for (space, policy, to, cmyk) in [("RGB", self.rgb, &self.cms.settings().rgb, false), ("CMYK", self.cmyk, &self.cms.settings().cmyk, true)] {
            if !made.values().any(|img| img.blob.is_cmyk() == cmyk) {
                continue;
            }
            notes.push(if policy == Policy::Convert {
                let to = cms::canonical_name(to);
                format!("the {space} colors were converted from the profile the file embeds into the profile “{to}”")
            } else {
                format!("the {space} profile the file embeds was not used: Color Settings' {space} policy is {}", policy.label())
            });
        }
        notes.extend(warned);
        // The file has one image.
        notes.extend(self.left_out_note(icc_left_out, d.images.values().any(ImageBlob::is_cmyk)));
        if made.is_empty() {
            return Ok((notes, false));
        }
        d.edit_nodes_where(
            |n| matches!(&n.kind, NodeKind::Image(im) if made.contains_key(&im.key)),
            |n| {
                if let NodeKind::Image(im) = &mut n.kind
                    && let Some(img) = made.get(&im.key)
                {
                    im.key.clone_from(&img.key);
                }
            },
        );
        d.images.retain(|key, _| !made.contains_key(key));
        d.images.extend(made.into_values().map(|img| (img.key, img.blob)));
        Ok((notes, true))
    }

    /// Can an image come in otherwise by these policies than by `other`? The profiles count, not
    /// only their names: a profile file loaded again can hold another profile under the same name.
    pub(crate) fn differ_from(&self, other: &Self) -> bool {
        if self.own_profiles != other.own_profiles {
            return true;
        }
        if self.keep_all() && other.keep_all() {
            return false;
        }
        let settings = |p: &Self| ColorSettings { rgb_policy: p.rgb, cmyk_policy: p.cmyk, ..p.cms.settings().clone() };
        let same_profile = |kind| self.cms.same_source_profile(&other.cms, kind);
        settings(self) != settings(other) || !same_profile(ProfileKind::Rgb) || !same_profile(ProfileKind::Cmyk)
    }

    /// The 8-bit RGB `colors` picked from the pixels of `blob`, as [`Self::embedded`] converts those
    /// pixels. `None` when it does not change their numbers.
    pub(crate) fn picked_colors(&self, blob: &ImageBlob, colors: &[[u8; 3]]) -> Option<Vec<[u8; 3]>> {
        let Plan::ConvertRgb(own) = self.plan(blob) else { return None };
        let mut colors = colors.to_vec();
        self.convert(colors.as_flattened_mut(), 3, &own, from8, to8)?;
        Some(colors)
    }

    /// The note for an image that stays linked although the policies would change it embedded.
    pub(crate) fn linked_note(&self, blob: &ImageBlob) -> Option<String> {
        let (space, policy) = match self.plan(blob) {
            Plan::Keep | Plan::Unusable(..) => return None,
            Plan::RgbNumbers | Plan::ConvertRgb(_) => ("RGB", self.rgb),
            Plan::CmykNumbers | Plan::ConvertCmyk(..) => ("CMYK", self.cmyk),
        };
        let policy = policy.label();
        Some(format!("the linked image keeps its file's pixels: Color Settings' {space} policy ({policy}) applies when it is embedded"))
    }

    /// The profile RGB pixels in the document's space carry. Pixels without one are drawn as sRGB.
    fn rgb_tag(&self) -> std::result::Result<Option<Vec<u8>>, &'static str> {
        if self.cms.rgb_is_srgb() {
            return Ok(None);
        }
        self.cms.rgb_icc_bytes().map(|icc| Some(icc.to_vec())).map_err(|_| "the document's profile can't be written")
    }

    fn with_rgb_numbers(&self, img: &RasterImage) -> Remade {
        let tag = self.rgb_tag()?;
        // A JPEG keeps its compressed pixels.
        if img.blob.mime == "image/jpeg" {
            let jpeg = match &tag {
                Some(icc) => jpeg_with_icc(&img.blob.bytes, icc),
                None => jpeg_without_icc(&img.blob.bytes),
            };
            if let Some(jpeg) = jpeg {
                return stored(jpeg, "image/jpeg", (img.width, img.height), img.ppi).map_err(|_| NOT_REWRITTEN);
            }
        }
        rgb_png(img, rgb_pixels(&img.blob)?, tag)
    }

    fn converted_rgb(&self, img: &RasterImage, own: &IccProfile) -> Remade {
        let tag = self.rgb_tag()?;
        let mut pixels = rgb_pixels(&img.blob)?;
        let (from16, to16) = (|v: u16| f32::from(v) / 65_535.0, |v: f32| (v * 65_535.0).round() as u16);
        match &mut pixels {
            DynamicImage::ImageRgb8(b) => self.convert(b, 3, own, from8, to8),
            DynamicImage::ImageRgba8(b) => self.convert(b, 4, own, from8, to8),
            DynamicImage::ImageRgb16(b) => self.convert(b, 3, own, from16, to16),
            DynamicImage::ImageRgba16(b) => self.convert(b, 4, own, from16, to16),
            _ => return Err(NOT_REWRITTEN),
        }
        .ok_or(NO_TRANSFORM)?;
        rgb_png(img, pixels, tag)
    }

    /// Convert `samples`, `stride` to a pixel with its RGB first, from `own` into the document's
    /// RGB space. `None` without a transform, and when the work is canceled.
    fn convert<T: Copy>(&self, samples: &mut [T], stride: usize, own: &IccProfile, from: impl Fn(T) -> f32, to: impl Fn(f32) -> T) -> Option<()> {
        let (mut src, mut dst) = (Vec::with_capacity(RUN * 3), vec![0.0; RUN * 3]);
        for run in samples.chunks_mut(RUN * stride) {
            cancel::check().ok()?;
            src.clear();
            src.extend(run.chunks_exact(stride).flat_map(|px| px.iter().take(3)).map(|v| from(*v)));
            let dst = dst.get_mut(..src.len())?;
            self.cms.tagged_to_rgb_pixels(own, &src, dst)?;
            for (px, rgb) in run.chunks_exact_mut(stride).zip(dst.as_chunks::<3>().0) {
                px.iter_mut().zip(rgb).for_each(|(sample, v)| *sample = to(*v));
            }
        }
        Some(())
    }

    /// `icc`: the bytes of `own`. `bpc_skipped` tells whether the inks converted without the
    /// black-point compensation asked for, because a profile's black point can't be measured.
    fn converted_cmyk(&self, img: &RasterImage, own: &Arc<IccProfile>, icc: &[u8], bpc_skipped: &mut bool) -> Remade {
        let skipped = Cell::new(false);
        let exact = |inks: [f32; 4]| match self.cms.tagged_cmyk_with_status(own, inks)? {
            (Color::Cmyk { c, m, y, k, .. }, without) => {
                skipped.set(skipped.get() || without);
                Some([c, m, y, k])
            }
            _ => None,
        };
        exact([0.0; 4]).ok_or(NO_TRANSFORM)?;
        let table = if u64::from(img.width) * u64::from(img.height) > EXACT_CMYK_PIXELS {
            let mut last = self.cmyk_table.lock().unwrap_or_else(|e| e.into_inner());
            if last.as_ref().is_none_or(|last| last.icc != icc) {
                let table = Arc::new(cmyk_table(exact).ok_or(NO_TRANSFORM)?);
                *last = Some(CmykTable { icc: icc.to_vec(), table, bpc_skipped: skipped.get() });
            }
            last.clone()
        } else {
            None
        };
        let mut done = 0_usize;
        let made = untagged_tiff(img, |inks| {
            done += 1;
            if done.is_multiple_of(RUN) {
                cancel::check().ok()?;
            }
            table.as_ref().map_or_else(|| exact(inks), |to| Some(to.table.apply(inks)))
        });
        *bpc_skipped = skipped.get() || table.is_some_and(|to| to.bpc_skipped);
        made
    }
}

/// An 8-bit sample as 0..1.
fn from8(v: u8) -> f32 {
    f32::from(v) / 255.0
}

/// `v` (0..1) as an 8-bit sample.
fn to8(v: f32) -> u8 {
    (v * 255.0).round() as u8
}

/// `exact` as a table. `None` when it has no color for some inks, and when the work is canceled.
fn cmyk_table(exact: impl Fn([f32; 4]) -> Option<[f32; 4]>) -> Option<CmykLut> {
    let (whole, sampled) = (Cell::new(true), Cell::new(0_usize));
    let table = CmykLut::build(|inks| {
        sampled.set(sampled.get() + 1);
        if whole.get() && sampled.get().is_multiple_of(CMYK_SAMPLES) && cancel::check().is_err() {
            whole.set(false);
        }
        let made = whole.get().then(|| exact(inks)).flatten();
        whole.set(made.is_some());
        made.unwrap_or(inks)
    });
    whole.get().then_some(table)
}

/// The profile the PNG, JPEG or WebP image `bytes` embeds for its RGB samples, whether it can be
/// used or not. Reads only the file's headers.
pub(crate) fn rgb_icc(bytes: &[u8]) -> Option<Vec<u8>> {
    use image::ImageDecoder as _;
    let mut decoder = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?.into_decoder().ok()?;
    if !decoder.color_type().has_color() {
        return None;
    }
    decoder.icc_profile().ok().flatten().filter(|icc| !icc.is_empty())
}

/// The RGB pixels of `blob`, as its file stores them.
fn rgb_pixels(blob: &ImageBlob) -> std::result::Result<DynamicImage, &'static str> {
    match vectorcraft_doc::decode::decode_within(&blob.bytes, MAX_RASTER_ALLOC) {
        Ok(Some((pixels, _))) if pixels.color().has_color() => Ok(pixels),
        _ => Err(NOT_REWRITTEN),
    }
}

/// `pixels` in the place of those of `img`, tagged with `icc`, at its resolution and with its
/// clipping path.
fn rgb_png(img: &RasterImage, pixels: DynamicImage, icc: Option<Vec<u8>>) -> Remade {
    let png = as_png(pixels, icc, img.ppi).map_err(|_| NOT_REWRITTEN)?;
    Ok(png_with_clip(png, img.clip.as_ref().map(|(path, _)| path.clone())))
}

fn without_cmyk_icc(img: &RasterImage) -> Remade {
    if img.blob.mime == "image/jpeg"
        && let Some(jpeg) = jpeg_without_icc(&img.blob.bytes)
    {
        return stored(jpeg, "image/jpeg", (img.width, img.height), img.ppi).map_err(|_| NOT_REWRITTEN);
    }
    untagged_tiff(img, Some)
}

/// CMYK image `img` written again as a CMYK TIFF without a profile, its inks as `map` gives them,
/// at its resolution and with its clipping path.
fn untagged_tiff(img: &RasterImage, map: impl FnMut([f32; 4]) -> Option<[f32; 4]>) -> Remade {
    let clip = img.clip.as_ref().and_then(|(path, _)| serde_json::to_string(path).ok()).filter(|json| json.len() <= MAX_PNG_CLIP);
    let clip = clip.map(|json| format!("{CLIP_KEYWORD}\n{json}"));
    let tiff = untagged_cmyk_tiff(&img.blob.bytes, img.ppi, clip.as_deref(), map).ok_or(NOT_REWRITTEN)?;
    stored(tiff, "image/tiff", (img.width, img.height), img.ppi).map_err(|_| NOT_REWRITTEN)
}
