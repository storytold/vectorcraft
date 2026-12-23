//! Color Settings' RGB and CMYK policies for the images a document takes in: File › Place, a pasted
//! bitmap, Replace Image and Embed Image. A policy acts on an image whose embedded ICC profile is
//! not the document's:
//!
//! * Off (and Preserve Numbers for CMYK) keeps the image's color numbers and leaves its profile
//!   out, so they are read as the document's.
//! * Convert to Working Space converts the pixels from the profile into the document's space with
//!   the rendering intent and black-point compensation of Color Settings.
//! * Preserve Embedded Profiles keeps the image as its file has it.
//!
//! An image without a profile, one of gray samples and a DCS file's plates are kept as they are. A
//! linked image shows its file, so it keeps the file's pixels until it is embedded; that is
//! VectorCraft's own rule.

use std::cell::Cell;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use image::DynamicImage;
use vectorcraft_color::Color;
use vectorcraft_color::cms::{self, Cms, CmykLut, ColorSettings, IccProfile, Policy};
use vectorcraft_doc::cmyk::{jpeg_with_icc, jpeg_without_icc, untagged_cmyk_tiff, valid_icc};
use vectorcraft_doc::{Document, ImageBlob};

use super::load::{CLIP_KEYWORD, MAX_PNG_CLIP, MAX_RASTER_ALLOC, RasterImage, as_png, png_with_clip, stored};
use crate::cancel;
use crate::cmd::Result;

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

/// An image written again, or why it keeps its own colors.
type Remade = std::result::Result<RasterImage, &'static str>;

/// The color policies in force and the color settings of the document that takes images in.
pub(crate) struct ImagePolicies {
    cms: Arc<Cms>,
    rgb: Policy,
    cmyk: Policy,
    /// The last profile large CMYK images converted from, with its table: the layers of a file
    /// mostly share one.
    cmyk_table: Mutex<Option<(Vec<u8>, Arc<CmykLut>)>>,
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
    /// Convert to Working Space, but the profile for these colors ("RGB", "CMYK") can't be read:
    /// the reason.
    Unusable(&'static str, String),
}

impl ImagePolicies {
    /// The policies for an image document `d` takes in.
    pub(crate) fn of(d: &Document) -> Self {
        Self::with(crate::cmd::colormgmt::doc_cms(d))
    }

    /// The policies for an image taken in through the color settings `cms`.
    pub(crate) fn with(cms: Arc<Cms>) -> Self {
        let working = cms::working_settings();
        Self { cms, rgb: working.rgb_policy, cmyk: working.cmyk_policy, cmyk_table: Mutex::default() }
    }

    /// Reads only the image's headers and profile.
    fn plan(&self, blob: &ImageBlob) -> Plan {
        if (self.rgb == Policy::PreserveEmbedded && self.cmyk == Policy::PreserveEmbedded) || blob.is_separated() {
            return Plan::Keep;
        }
        if blob.is_cmyk() {
            return self.plan_cmyk(blob);
        }
        if self.rgb == Policy::PreserveEmbedded {
            return Plan::Keep;
        }
        let Some(icc) = rgb_icc(&blob.bytes) else { return Plan::Keep };
        match IccProfile::from_bytes(None, &icc) {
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
            Err(e) if self.rgb == Policy::Convert => Plan::Unusable("RGB", e.to_string()),
            Err(_) => Plan::RgbNumbers,
        }
    }

    fn plan_cmyk(&self, blob: &ImageBlob) -> Plan {
        if self.cmyk == Policy::PreserveEmbedded {
            return Plan::Keep;
        }
        let Some(icc) = blob.cmyk_icc_profile() else { return Plan::Keep };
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
    /// keeps its own colors though they ask for a change. An image whose pixels can't be read comes
    /// back as it is. An error when the work is canceled.
    pub(crate) fn embedded(&self, img: RasterImage) -> Result<(RasterImage, Option<String>)> {
        let (space, made) = match self.plan(&img.blob) {
            Plan::Keep => return Ok((img, None)),
            Plan::Unusable(space, why) => {
                let note = format!("the {space} profile the image embeds can't be used ({why}), so its colors were not converted");
                return Ok((img, Some(note)));
            }
            Plan::RgbNumbers => ("RGB", self.with_rgb_numbers(&img)),
            Plan::CmykNumbers => ("CMYK", without_cmyk_icc(&img)),
            Plan::ConvertRgb(own) => ("RGB", self.converted_rgb(&img, &own)),
            Plan::ConvertCmyk(own, icc) => ("CMYK", self.converted_cmyk(&img, &own, &icc)),
        };
        // A cancel stops a conversion part way.
        cancel::check()?;
        Ok(match made {
            Ok(made) => (RasterImage { note: img.note, ..made }, None),
            Err(why) => (img, Some(format!("Color Settings' {space} policy did not change the image: {why}"))),
        })
    }

    /// The color settings the policies follow, with the policies.
    pub(crate) fn settings(&self) -> ColorSettings {
        ColorSettings { rgb_policy: self.rgb, cmyk_policy: self.cmyk, ..self.cms.settings().clone() }
    }

    /// Can an image come in otherwise by these policies than by `other`?
    pub(crate) fn differ_from(&self, other: &Self) -> bool {
        let keeps = |p: &Self| p.rgb == Policy::PreserveEmbedded && p.cmyk == Policy::PreserveEmbedded;
        !(keeps(self) && keeps(other)) && self.settings() != other.settings()
    }

    /// The 8-bit RGB `colors` picked from the pixels of `blob`, as [`Self::embedded`] converts those
    /// pixels. `None` when it does not change their numbers.
    pub(crate) fn picked_colors(&self, blob: &ImageBlob, colors: &[[u8; 3]]) -> Option<Vec<[u8; 3]>> {
        let Plan::ConvertRgb(own) = self.plan(blob) else { return None };
        let color = |c: &[u8; 3]| Some(self.cms.tagged_to_rgb(&own, &c.map(|v| f32::from(v) / 255.0))?.map(|v| (v * 255.0).round() as u8));
        colors.iter().map(color).collect()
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
        let (to8, to16) = (|v: f32| (v * 255.0).round() as u8, |v: f32| (v * 65_535.0).round() as u16);
        let (from8, from16) = (|v: u8| f32::from(v) / 255.0, |v: u16| f32::from(v) / 65_535.0);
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

    /// `icc`: the bytes of `own`.
    fn converted_cmyk(&self, img: &RasterImage, own: &Arc<IccProfile>, icc: &[u8]) -> Remade {
        let exact = |inks: [f32; 4]| match self.cms.tagged_cmyk(own, inks)? {
            Color::Cmyk { c, m, y, k, .. } => Some([c, m, y, k]),
            _ => None,
        };
        exact([0.0; 4]).ok_or(NO_TRANSFORM)?;
        let table = if u64::from(img.width) * u64::from(img.height) > EXACT_CMYK_PIXELS {
            let mut last = self.cmyk_table.lock().unwrap_or_else(|e| e.into_inner());
            if last.as_ref().is_none_or(|(of, _)| of != icc) {
                let table = cmyk_table(exact).ok_or(NO_TRANSFORM)?;
                *last = Some((icc.to_vec(), Arc::new(table)));
            }
            last.as_ref().map(|(_, table)| table.clone())
        } else {
            None
        };
        let mut done = 0_usize;
        untagged_tiff(img, |inks| {
            done += 1;
            if done.is_multiple_of(RUN) {
                cancel::check().ok()?;
            }
            table.as_ref().map_or_else(|| exact(inks), |table| Some(table.apply(inks)))
        })
    }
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

/// The RGB profile the PNG, JPEG or WebP image `bytes` embeds for its RGB samples. Reads only the
/// file's headers.
fn rgb_icc(bytes: &[u8]) -> Option<Vec<u8>> {
    use image::ImageDecoder as _;
    let mut decoder = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?.into_decoder().ok()?;
    if !decoder.color_type().has_color() {
        return None;
    }
    decoder.icc_profile().ok().flatten().filter(|icc| valid_icc(icc, *b"RGB "))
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
