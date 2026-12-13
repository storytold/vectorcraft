//! Save PDF › Output: colours converted to a destination profile, the ICC profiles that tag them,
//! and the output intent and Trapped entries.
//!
//! A document's colours are in its own colour spaces ([`document_cms`]): the profiles assigned to
//! it (Edit › Assign Profile), which it keeps when saved and opened again, else the working spaces.
//!
//! - Conversion ([`ColorConversion`]): `destination` converts every colour to the destination
//!   profile's model (CMYK or RGB) with the colour settings' intent, also colours already in that
//!   model when their profile differs from the destination; `preserveNumbers` converts only the
//!   colours of the other model (and Lab ones), keeping the numbers of those already in it.
//!   Grey stays grey. Images (and freeform gradients' images) are converted the same way, pixel
//!   by pixel (CMYK images too: they keep their numbers unless converted, see [`CmykPixels`]);
//!   printer's marks are not. With `destination` and an sRGB destination, a gray or RGB image
//!   that carries an ICC profile is converted from it to sRGB with the same intent and written
//!   without it ([`ColorOut::image_srgb_intent`]); with `destination` and a destination its
//!   pixels are converted to (CMYK, another RGB space), a colour image is converted from its
//!   profile to sRGB and then to the destination. With `preserveNumbers` (and PDF/X-1a), which
//!   keeps the numbers of untagged colours only, such an image is converted from its profile
//!   whatever the destination: to sRGB, and then to a CMYK or other RGB destination
//!   ([`ColorOut::tagged_pixels`]). A non-sRGB destination equal to the document's RGB space
//!   also converts from a different embedded RGB profile when the export removes it. CMYK images
//!   converting to CMYK without profiles likewise use their own profile when present. Without
//!   conversion an image keeps its profile if Profiles allows it. A named destination resolves
//!   from the catalog. A blank destination uses the document's
//!   profile for its colour mode, except in PDF/X-1a. Document CMYK uses the document's CMYK profile.
//! - Profiles ([`ProfileInclusion`]): with `all`, with `destination`, and with `taggedSource` on a
//!   document that was assigned profiles, colours are written in ICC-based colour spaces: CMYK
//!   with the CMYK profile in effect (the destination when converting to CMYK, else the
//!   document's), RGB with sRGB (colours of another RGB space as their sRGB equivalents) and grey
//!   with the sRGB tone curve. Otherwise they are device colours. PDF/A, PDF/X-3 and PDF/X-4
//!   always tag them, whatever `profiles` says; PDF/X-1a never does, and always converts to a
//!   CMYK destination (see [`crate::pdfx`]). In PDF/X-3 and PDF/X-4, CMYK colors in the profile
//!   of a CMYK output intent are DeviceCMYK, and so are all CMYK colors with `none`, unless
//!   colors are converted to a CMYK destination of another profile ([`ColorOut::device_cmyk`]).
//!   A CMYK image that keeps
//!   its numbers is tagged with the CMYK profile it carries, if any, with `all` and
//!   `taggedSource`, and in PDF/A, PDF/X-3 and PDF/X-4 unless `profiles` is `destination`
//!   ([`ColorOut::cmyk_image_icc`]); not when that profile is a DeviceCMYK output intent's. When
//!   `profiles` isn't set, colors are written as with `none` and gray and RGB images keep the
//!   profiles they carry (but in PDF/X-1a); when it is set to `none`, no image keeps its own
//!   profile, a JPEG's `ICC_PROFILE` segments included, except in PDF/A, PDF/X-3 and PDF/X-4,
//!   where CMYK images lose theirs only when CMYK colors are DeviceCMYK
//!   ([`ColorOut::source_profiles`]).
//! - Output intent: the profile `outputIntent` names, embedded as the `/GTS_PDFX` output intent
//!   of the catalog with the condition, identifier and registry; Trapped goes in the document
//!   information (`/False` when an output intent is written untrapped). PDF/A files carry their
//!   own output intent: neither is written there. PDF/X files always have one: blank, the CMYK
//!   profile in effect. A profile that also tags colours is embedded once, shared by both.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use craft::pdf::write::backend as krilla;
use krilla::image::ImageColorspace;
use vectorcraft_color::Color;
use vectorcraft_color::cms::{self, Cms, CmykLut, Intent, Model, ProfileKind, ProofLut};
use vectorcraft_doc::{ColorMode, Document};

use crate::images::{CmykTag, Recoded, recode_cmyk};
use crate::patch::{Patch, Xref};
use crate::{ColorConversion, CompressionSettings, PdfError, PdfSettings, ProfileCatalog, ProfileInclusion, Standard};

/// Most characters of an output intent's text entries written.
const MAX_TEXT: usize = 255;
/// Each table holds more than a megabyte; exports with many profiles must release old tables.
const EMBEDDED_CMYK_CACHE: usize = 8;

/// The destination colours are converted to.
struct Dest {
    cms: Cms,
    model: Model,
    /// The destination was chosen by its catalog name.
    named: bool,
    /// Colours already in the destination's model keep their numbers (Preserve Numbers, or the
    /// destination is their own profile).
    keep: bool,
    /// The destination is sRGB (what images are).
    srgb: bool,
    /// Convert to Destination was asked for (not Preserve Numbers, nor PDF/X-1a's own conversion).
    destination: bool,
}

/// How an export writes colours (see the module documentation).
pub(crate) struct ColorOut {
    /// The colour settings colours come from: the document's colour spaces ([`document_cms`]).
    source: Arc<Cms>,
    /// Why colours aren't in a profile assigned to the document (warnings).
    pub profile_notes: Vec<String>,
    dest: Option<Dest>,
    /// Colours are written in ICC-based colour spaces.
    pub tagged: bool,
    /// CMYK images that keep their numbers are tagged with the CMYK profile they carry
    /// ([`Self::cmyk_image_icc`]).
    image_icc: bool,
    /// Don't Include Profiles was set, in a file that doesn't tag every color: no image keeps its
    /// own ICC profile, a JPEG's `ICC_PROFILE` segments included ([`Self::source_profiles`]).
    no_profiles: bool,
    /// The CMYK profile that tags CMYK colours.
    cmyk_profile: String,
    /// CMYK colors are written as DeviceCMYK although colors are tagged
    /// ([`Self::device_cmyk`]): the profile of the CMYK output intent they are in, embedded once
    /// as its `DestOutputProfile`.
    device_icc: Option<Arc<[u8]>>,
    /// With [`Self::device_icc`], CMYK images are untagged too, whatever profile they carry
    /// (`profiles` is `none`).
    untag_cmyk_images: bool,
    /// Tagged RGB colours are written as their sRGB equivalents: why (a warning), when their RGB
    /// space isn't sRGB.
    pub srgb_note: Option<String>,
    /// The image transform, built when the first image needs it.
    pixels: OnceLock<Option<Pixels>>,
    /// The transform of images converted from their profile, when it isn't `pixels`
    /// ([`Self::tagged_pixels`]).
    tagged_pixels: OnceLock<Option<Pixels>>,
    /// The CMYK image transform, built when the first CMYK image needs it.
    cmyk_pixels: OnceLock<Option<CmykPixels>>,
    /// Per-export embedded sources and tables, including failed transforms.
    embedded_cmyk: Mutex<VecDeque<EmbeddedCmykEntry>>,
    intent: Intent,
    /// The output intent and Trapped entries to write.
    catalog: Option<Catalog>,
    /// The standard the file conforms to.
    pub standard: Standard,
}

struct EmbeddedCmykEntry {
    icc: Vec<u8>,
    converted: Option<EmbeddedCmyk>,
}

struct EmbeddedCmyk {
    _source: Cms,
    pixels: Arc<CmykPixels>,
}

/// An output intent dictionary's entries.
struct OutputIntent {
    /// `/OutputConditionIdentifier`.
    id: String,
    /// `/OutputCondition`, `/RegistryName` and `/Info` (left out when empty).
    condition: String,
    registry: String,
    info: String,
    /// The profile to embed (`/DestOutputProfile`).
    profile: Option<IntentProfile>,
}

struct IntentProfile {
    bytes: Result<Arc<[u8]>, cms::CmsError>,
    components: u8,
}

/// The output intent and Trapped entries of the catalog and document information.
struct Catalog {
    intent: Option<OutputIntent>,
    /// `/Trapped`, when it is written.
    trapped: Option<bool>,
}

impl Default for ColorOut {
    /// Colours as they are, device colours, nothing in the catalog.
    fn default() -> Self {
        let source = cms::active();
        let cmyk_profile = source.settings().cmyk.clone();
        let intent = source.settings().intent;
        Self {
            source,
            profile_notes: vec![],
            dest: None,
            tagged: false,
            image_icc: false,
            no_profiles: false,
            cmyk_profile,
            device_icc: None,
            untag_cmyk_images: false,
            srgb_note: None,
            pixels: OnceLock::new(),
            tagged_pixels: OnceLock::new(),
            cmyk_pixels: OnceLock::new(),
            embedded_cmyk: Mutex::new(VecDeque::new()),
            intent,
            catalog: None,
            standard: Standard::None,
        }
    }
}

/// The colour settings `doc`'s colours are in: the active ones, with the profiles assigned to the
/// document (Edit › Assign Profile) as its RGB and CMYK spaces. The document keeps them when it
/// is saved and opened again, while the working spaces are the app's (a new session starts with
/// the defaults), so the two can differ. An assigned profile that isn't available leaves its
/// working space, with a warning in the second value.
pub(crate) fn document_cms(doc: &Document) -> (Arc<Cms>, Vec<String>) {
    doc.retain_carried_profiles();
    let mut source = cms::active();
    let mut notes = vec![];
    let assigned = [(&doc.color_profiles.rgb, ProfileKind::Rgb, "RGB"), (&doc.color_profiles.cmyk, ProfileKind::Cmyk, "CMYK")];
    for (name, kind, label) in assigned {
        let Some(name) = name else { continue };
        let current = if kind == ProfileKind::Rgb { &source.settings().rgb } else { &source.settings().cmyk };
        if current == cms::canonical_name(name) {
            continue;
        }
        match source.with_source_profile(name, kind) {
            Ok(own) => source = Arc::new(own),
            Err(_) => {
                let name = cms::document_profile_name(name).unwrap_or(name);
                let space = if kind == ProfileKind::Rgb { &source.settings().rgb } else { &source.settings().cmyk };
                let space = cms::document_profile_name(space).unwrap_or(space);
                notes.push(format!(
                    "the document's {label} profile “{name}” isn't available: its {label} colours are written in the working {label} space, {space}"
                ));
            }
        }
    }
    (source, notes)
}

/// The destination's resolved profile and model. Document-derived choices retain the source
/// space. For PDF/X-1a a blank choice uses the named CMYK output intent when available.
fn destination(set: &PdfSettings, mode: ColorMode, source: &Cms) -> Result<Option<Dest>, PdfError> {
    let o = &set.output;
    let cmyk_only = set.standard.cmyk_only();
    if o.conversion == ColorConversion::None && !cmyk_only {
        return Ok(None);
    }

    let name = o.destination.trim();
    let document_cmyk = name.eq_ignore_ascii_case(crate::DOCUMENT_CMYK);
    let profile = if !name.is_empty() && !document_cmyk {
        Some(
            cms::profile(name)
                .filter(|p| p.kind != ProfileKind::Gray)
                .ok_or_else(|| PdfError::BadSetting(format!("output.destination: no RGB or CMYK profile is called “{name}”")))?,
        )
    } else if cmyk_only && name.is_empty() {
        cms::profile(o.output_intent.trim()).filter(|p| p.kind == ProfileKind::Cmyk)
    } else {
        None
    };
    let named = profile.is_some();
    let (cms, kind) = if let Some(profile) = profile {
        let kind = profile.kind;
        if cmyk_only && kind != ProfileKind::Cmyk {
            return Err(PdfError::BadSetting(format!(
                "output.destination: {} files are CMYK, and “{}” is an RGB profile",
                set.standard.label(),
                profile.name
            )));
        }
        let cms = source.with_source_profile(&profile.name, kind).map_err(|e| PdfError::BadSetting(format!("output.destination: {e}")))?;
        (cms, kind)
    } else {
        let kind = if document_cmyk || cmyk_only || mode == ColorMode::Cmyk { ProfileKind::Cmyk } else { ProfileKind::Rgb };
        (source.clone(), kind)
    };
    let model = if kind == ProfileKind::Cmyk { Model::Cmyk } else { Model::Rgb };
    // PDF/X-1a converts without being asked, keeping numbers as Preserve Numbers does.
    let destination = o.conversion == ColorConversion::Destination;
    let keep = !destination || source.same_source_profile(&cms, kind);
    Ok(Some(Dest { srgb: model == Model::Rgb && cms.rgb_is_srgb(), cms, model, named, keep, destination }))
}

/// The colour profiles the settings checks ask about: the app's colour settings in effect and the
/// profiles it knows by name.
pub struct ActiveProfiles(Arc<Cms>);

impl Default for ActiveProfiles {
    fn default() -> Self {
        Self(cms::active())
    }
}

impl ProfileCatalog for ActiveProfiles {
    fn kind(&self, name: &str) -> Option<craft::pdf::settings::ProfileKind> {
        use craft::pdf::settings::ProfileKind as Kind;
        cms::profile(name).map(|p| match p.kind {
            ProfileKind::Rgb => Kind::Rgb,
            ProfileKind::Cmyk => Kind::Cmyk,
            ProfileKind::Gray => Kind::Gray,
        })
    }

    // The shared checks probe these names for their model on document-derived choices.
    // Use a built-in for that probe if the catalog no longer describes the retained slot.
    // The writer gets the profile itself from the document context.
    fn rgb(&self) -> &str {
        let name = &self.0.settings().rgb;
        if self.kind(name) == Some(craft::pdf::settings::ProfileKind::Rgb) { name } else { cms::SRGB }
    }

    fn cmyk(&self) -> &str {
        let name = &self.0.settings().cmyk;
        if self.kind(name) == Some(craft::pdf::settings::ProfileKind::Cmyk) { name } else { cms::GENERIC_CMYK }
    }
}

impl ColorOut {
    /// How `set` writes the colours of `doc` (its colour spaces, [`document_cms`], are the source).
    pub(crate) fn new(doc: &Document, set: &PdfSettings) -> Result<Self, PdfError> {
        let (source, profile_notes) = document_cms(doc);
        let cmyk_profile = source.settings().cmyk.clone();
        let mut out = Self { source, profile_notes, cmyk_profile, ..Self::default() };
        let source = out.source.clone();
        let st = source.settings();
        if let Some(dest) = destination(set, doc.color_mode, &source)? {
            if dest.model == Model::Cmyk {
                if !dest.cms.can_separate(out.intent) {
                    return Err(PdfError::BadSetting(format!("output.destination: no CMYK transform for the {} intent", out.intent.id())));
                }
                out.cmyk_profile.clone_from(&dest.cms.settings().cmyk);
            }
            out.dest = Some(dest);
        }
        let profiles = set.output.profiles.unwrap_or_default();
        let tags_all = matches!(set.standard, Standard::PdfA2b | Standard::PdfX3 | Standard::PdfX4);
        out.tagged = tags_all
            || (!set.standard.cmyk_only()
                && match profiles {
                    ProfileInclusion::None => false,
                    ProfileInclusion::All | ProfileInclusion::Destination => true,
                    ProfileInclusion::TaggedSource => !doc.color_profiles.is_empty(),
                });
        // Source profiles: with `all` and `taggedSource`, and in the files that tag every colour
        // unless only the destination profile is asked for; never in PDF/X-1a.
        out.image_icc = !set.standard.cmyk_only()
            && match profiles {
                ProfileInclusion::All | ProfileInclusion::TaggedSource => true,
                ProfileInclusion::None => tags_all,
                ProfileInclusion::Destination => false,
            };
        // A set Don't Include Profiles leaves out every image's own profile, outside the files
        // that tag every color.
        out.no_profiles = set.output.profiles == Some(ProfileInclusion::None) && !tags_all;
        let rgb = match &out.dest {
            Some(d) if d.model == Model::Rgb => (d.srgb, d.cms.settings().rgb.clone()),
            _ => (source.rgb_is_srgb(), st.rgb.clone()),
        };
        if out.tagged && !rgb.0 {
            out.srgb_note = Some(format!("RGB colours are tagged with the sRGB profile: those of {} are written as their sRGB equivalents", rgb.1));
        }
        out.catalog = catalog(set, &out);
        out.standard = set.standard;
        // In PDF/X-3 and PDF/X-4 the CMYK output intent characterizes DeviceCMYK: CMYK colors in
        // its profile are written as DeviceCMYK, and with `none` every CMYK color is, unless
        // colors are converted to a CMYK destination of another profile. Files without a standard
        // keep the tags that `profiles` asks for.
        let intent_cmyk = out.catalog.as_ref().and_then(|c| c.intent.as_ref()?.profile.as_ref()).filter(|p| p.components == 4);
        let none = set.output.profiles == Some(ProfileInclusion::None);
        let to_cmyk = out.dest.as_ref().is_some_and(|d| d.model == Model::Cmyk);
        if out.tagged
            && set.standard.is_pdfx()
            && let Some(intent) = intent_cmyk.and_then(|p| p.bytes.as_ref().ok())
            && ((none && !to_cmyk) || out.cmyk_icc_bytes().is_ok_and(|own| own == *intent))
        {
            out.device_icc = Some(intent.clone());
            out.untag_cmyk_images = none;
        }
        Ok(out)
    }

    /// CMYK colors are written as DeviceCMYK although colors are tagged, in PDF/X-3 and PDF/X-4
    /// with a CMYK output intent: its profile is the one they are in, or `profiles` is `none` and
    /// there is no CMYK destination of another profile. RGB and gray colors stay tagged, and
    /// so does a CMYK image that carries another profile, except with `none`.
    pub(crate) fn device_cmyk(&self) -> bool {
        self.device_icc.is_some()
    }

    /// Transparency blends in CMYK: converting to CMYK, or (without conversion) in a CMYK
    /// document (`cmyk`).
    pub(crate) fn blends_cmyk(&self, cmyk: bool) -> bool {
        self.dest.as_ref().map_or(cmyk, |d| d.model == Model::Cmyk)
    }

    /// The ICC profile that tags CMYK colours (when they are tagged).
    pub(crate) fn cmyk_icc(&self) -> Option<krilla::icc::ICCProfile<4>> {
        krilla::icc::ICCProfile::new(&self.cmyk_icc_bytes().ok()?)
    }

    /// Bytes for the CMYK color space used by this export.
    pub(crate) fn cmyk_icc_bytes(&self) -> Result<Arc<[u8]>, cms::CmsError> {
        let context = self.dest.as_ref().filter(|d| d.model == Model::Cmyk).map_or(&*self.source, |d| &d.cms);
        context.cmyk_icc_bytes()
    }

    /// The name of that profile.
    pub(crate) fn cmyk_profile(&self) -> &str {
        &self.cmyk_profile
    }

    /// Colour `c` as it is written with `intent`: converted to the destination (with `convert`;
    /// printer's marks aren't), else RGB and Lab colours of a CMYK document (`cmyk_doc`)
    /// separated into CMYK; tagged RGB colours as their sRGB equivalents.
    pub(crate) fn color(&self, c: &Color, intent: Intent, cmyk_doc: bool, convert: bool) -> Color {
        let s = &self.source;
        let c = match &self.dest {
            Some(d) if convert => d.convert(s, c, intent),
            _ if cmyk_doc && matches!(c, Color::Rgb { .. } | Color::Lab { .. }) => {
                let [c, m, y, k] = s.to_cmyk(c, intent);
                Color::Cmyk { c, m, y, k }
            }
            _ => *c,
        };
        match c {
            Color::Rgb { r, g, b } if self.srgb_note.is_some() => {
                let space = self.dest.as_ref().filter(|d| convert && d.model == Model::Rgb).map_or(&**s, |d| &d.cms);
                let [r, g, b] = space.rgb_to_srgb([r, g, b]);
                Color::Rgb { r, g, b }
            }
            c => c,
        }
    }

    /// Ink values of `c` in the CMYK space of the output (a spot colour's alternate).
    pub(crate) fn cmyk(&self, c: &Color, intent: Intent) -> [f32; 4] {
        match &self.dest {
            Some(d) if d.model == Model::Cmyk => d.cms.to_cmyk(&d.convert(&self.source, c, intent), intent),
            _ => self.source.to_cmyk(c, intent),
        }
    }

    /// How colour images' pixels are converted; `None` when they are written as they are.
    pub(crate) fn pixels(&self) -> Option<&Pixels> {
        self.pixels
            .get_or_init(|| {
                let d = self.dest.as_ref()?;
                let intent = self.intent;
                match d.model {
                    Model::Cmyk => {
                        let plane = |k: bool| {
                            ProofLut::build(|rgb| {
                                let v = d.cms.srgb_to_cmyk(rgb, intent);
                                if k { [v[3], 0.0, 0.0] } else { [v[0], v[1], v[2]] }
                            })
                        };
                        Some(Pixels::Cmyk(Box::new([plane(false), plane(true)])))
                    }
                    // Images are sRGB: converted unless the destination is sRGB, they keep their
                    // numbers or RGB is tagged as sRGB.
                    _ if d.srgb || d.keep || self.tagged => None,
                    _ => Some(Pixels::Rgb(Box::new(ProofLut::build(|rgb| d.cms.srgb_to_rgb(rgb))))),
                }
            })
            .as_ref()
    }

    /// The intent a gray or RGB image that carries an ICC profile is converted from it to sRGB
    /// with ([`crate::images::recode`]): the colour settings' intent, with Convert to Destination
    /// and an sRGB destination, also when the document's RGB space is sRGB, or a destination
    /// colour images' pixels are then converted to ([`Self::pixels`]: CMYK, another RGB space);
    /// and with Preserve Numbers (and PDF/X-1a's own conversion), whatever the destination, as
    /// only untagged colours of the destination's model keep their numbers. If the destination
    /// matches the document's RGB profile, tagged images still need a transform when their
    /// profile differs and would be removed. [`Self::tagged_pixels`] handles the second step.
    pub(crate) fn image_srgb_intent(&self) -> Option<Intent> {
        let d = self.dest.as_ref()?;
        let rgb = d.model == Model::Rgb && (d.srgb || !d.destination);
        (rgb || self.tagged_rgb_dest().is_some() || self.pixels().is_some()).then_some(self.intent)
    }

    /// Are gray images that carry an ICC profile converted from it to sRGB grays too
    /// ([`Self::image_srgb_intent`])? Only with an sRGB destination; in the others, RGB tagged as
    /// sRGB included, grey pixels are not converted and keep their profile.
    pub(crate) fn converts_grey_images(&self) -> bool {
        self.dest.as_ref().is_some_and(|d| d.model == Model::Rgb && d.srgb)
    }

    /// The destination a colour image converted from its ICC profile to sRGB
    /// ([`Self::image_srgb_intent`]) is then converted to when other colour images are not
    /// ([`Self::pixels`]): an untagged non-sRGB destination with Preserve Numbers or one that
    /// matches the document's RGB profile and removes the embedded profiles.
    fn tagged_rgb_dest(&self) -> Option<&Dest> {
        self.dest.as_ref().filter(|d| d.keep && (!d.destination || self.no_profiles) && d.model == Model::Rgb && !d.srgb && !self.tagged)
    }

    /// An RGB image already in this destination can drop its tag without changing samples.
    pub(crate) fn keeps_tagged_rgb_samples(&self, profile: &cms::IccProfile) -> bool {
        self.untagged_rgb_destination().is_some_and(|d| d.cms.uses_rgb_icc(profile))
    }

    fn untagged_rgb_destination(&self) -> Option<&Dest> {
        self.dest.as_ref().filter(|d| self.no_profiles && !self.tagged && d.destination && d.model == Model::Rgb)
    }

    /// The output settings used to recode tagged RGB images and remove their profiles.
    pub(crate) fn tagged_rgb_output(&self) -> Option<&Self> {
        (self.tagged_rgb_dest().is_some() || self.untagged_rgb_destination().is_some()).then_some(self)
    }

    /// How a colour image converted from its ICC profile to sRGB is then converted into that
    /// destination's RGB space ([`Self::tagged_rgb_dest`]), built when the first such image
    /// needs it; `None` when there is no such destination.
    pub(crate) fn tagged_pixels(&self) -> Option<&Pixels> {
        self.tagged_pixels
            .get_or_init(|| {
                let d = self.tagged_rgb_dest()?;
                Some(Pixels::Rgb(Box::new(ProofLut::build(|rgb| d.cms.srgb_to_rgb(rgb)))))
            })
            .as_ref()
    }

    /// Recode a placed CMYK image, including one whose opacity mask is on its pixel grid. When
    /// conversion drops its embedded profile, interpret the samples in that profile before writing.
    pub(crate) fn recode_cmyk_image(
        &self,
        blob: &vectorcraft_doc::ImageBlob,
        size: (f64, f64),
        compression: &CompressionSettings,
        interpolate: bool,
        alpha: Option<Vec<u8>>,
    ) -> Recoded {
        if self.no_profiles
            && let Some(dest) = self.dest.as_ref().filter(|d| d.destination && d.model == Model::Cmyk)
            && crate::images::has_cmyk_profile_tag(&blob.bytes)
        {
            let Some(icc) = blob.cmyk_icc_profile() else {
                return Recoded { unconverted: true, ..Recoded::default() };
            };
            if dest.cms.cmyk_icc_bytes().is_ok_and(|bytes| *bytes == icc) {
                return recode_cmyk(blob, size, compression, interpolate, None, alpha, CmykTag::Removed);
            }
            let pixels = self.embedded_cmyk_pixels(&icc, dest);
            let Some(pixels) = pixels else {
                return Recoded { unconverted: true, ..Recoded::default() };
            };
            return recode_cmyk(blob, size, compression, interpolate, Some(&pixels), alpha, CmykTag::Removed);
        }
        let icc = self.cmyk_image_icc(blob);
        recode_cmyk(blob, size, compression, interpolate, self.cmyk_pixels(), alpha, self.cmyk_tag(icc.as_deref()))
    }

    /// The CMYK profile CMYK image `blob` is tagged with ([`crate::images::cmyk_icc`]): the one it
    /// carries, when its numbers are kept and the Profiles setting or the standard includes source
    /// profiles. `None` otherwise, and in PDF/X-1a, whose images are untagged CMYK. When CMYK
    /// colors are DeviceCMYK ([`Self::device_cmyk`]), an image that carries the output intent's
    /// profile is untagged too, and so is every CMYK image with `none`.
    fn cmyk_image_icc(&self, blob: &vectorcraft_doc::ImageBlob) -> Option<Vec<u8>> {
        if !self.image_icc || self.cmyk_pixels().is_some() {
            return None;
        }
        let icc = crate::images::cmyk_icc(blob)?;
        match &self.device_icc {
            Some(intent) if self.untag_cmyk_images || icc == **intent => None,
            _ => Some(icc),
        }
    }

    fn embedded_cmyk_pixels(&self, icc: &[u8], dest: &Dest) -> Option<Arc<CmykPixels>> {
        let mut cache = self.embedded_cmyk.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.iter().find(|entry| entry.icc == icc) {
            return entry.converted.as_ref().map(|entry| entry.pixels.clone());
        }
        let converted = (|| {
            let source = self.source.with_cmyk_icc(icc).ok()?;
            if !dest.cms.can_separate(self.intent) {
                return None;
            }
            let lut = CmykLut::build(|[c, m, y, k]| dest.cmyk_ink(&source, &Color::Cmyk { c, m, y, k }, self.intent));
            Some(EmbeddedCmyk { _source: source, pixels: Arc::new(CmykPixels { lut, cmyk: true }) })
        })();
        let pixels = converted.as_ref().map(|entry| entry.pixels.clone());
        if cache.len() >= EMBEDDED_CMYK_CACHE {
            let _ = cache.pop_front();
        }
        cache.push_back(EmbeddedCmykEntry { icc: icc.to_vec(), converted });
        pixels
    }

    /// How CMYK image `blob` is tagged ([`crate::images::recode_cmyk`]): with the profile
    /// [`Self::cmyk_image_icc`] gives (`icc`), else untagged, without a JPEG's own `ICC_PROFILE`
    /// segments when Don't Include Profiles was set or CMYK colors are DeviceCMYK
    /// ([`Self::device_cmyk`]).
    fn cmyk_tag<'a>(&self, icc: Option<&'a [u8]>) -> CmykTag<'a> {
        match icc {
            Some(icc) => CmykTag::Profile(icc),
            None if self.no_profiles || self.device_cmyk() => CmykTag::Removed,
            None => CmykTag::Untagged,
        }
    }

    /// What happens to the ICC profile a gray or RGB image carries ([`crate::images::recode`]):
    /// left out with its JPEG segments when Don't Include Profiles was set (not in PDF/A, PDF/X-3
    /// and PDF/X-4), left out of the color space in PDF/X-1a, which allows no ICC-based color
    /// spaces, and kept otherwise, also when the Profiles setting isn't set.
    pub(crate) fn source_profiles(&self) -> crate::images::SourceProfiles {
        use crate::images::SourceProfiles;
        if self.no_profiles {
            SourceProfiles::Remove
        } else if self.standard.cmyk_only() {
            SourceProfiles::Untag
        } else {
            SourceProfiles::Keep
        }
    }

    /// How CMYK images' ink amounts are converted; `None` when they keep their numbers (no
    /// conversion, or to a CMYK destination that keeps them).
    pub(crate) fn cmyk_pixels(&self) -> Option<&CmykPixels> {
        self.cmyk_pixels
            .get_or_init(|| {
                let d = self.dest.as_ref().filter(|d| !(d.keep && d.model == Model::Cmyk))?;
                let cmyk = d.model == Model::Cmyk;
                // Each ink combination as a CMYK colour is written.
                let lut = CmykLut::build(|[c, m, y, k]| {
                    let out = self.color(&Color::Cmyk { c, m, y, k }, self.intent, false, true);
                    if cmyk {
                        return d.cms.to_cmyk(&out, self.intent);
                    }
                    let [r, g, b] = match out {
                        Color::Rgb { r, g, b } => [r, g, b],
                        other => d.cms.srgb_to_rgb(d.cms.display_rgb(&other)),
                    };
                    [r, g, b, 0.0]
                });
                Some(CmykPixels { lut, cmyk })
            })
            .as_ref()
    }

    /// `pdf` with the output intent and Trapped entries, and a PDF/X file's identification
    /// ([`crate::pdfx`]) → (the file, notes on the output intent asked for).
    pub(crate) fn write_catalog(&self, pdf: Vec<u8>, display_doc_title: bool) -> Result<(Vec<u8>, Vec<String>), PdfError> {
        let cat = self.catalog.as_ref();
        if cat.is_none() && !display_doc_title {
            return Ok((pdf, vec![]));
        }
        let xref = Xref::read(&pdf).ok_or_else(|| PdfError::Write("the written PDF has no cross-reference table".into()))?;
        let mut patch = Patch::new(&xref);
        let mut warnings = vec![];
        let root = xref.trailer_ref(&pdf, b"/Root").and_then(|n| xref.dict(&pdf, n));
        let Some(root) = root else { return Err(PdfError::Write("the written PDF has no catalog".into())) };
        if let Some(OutputIntent { id, condition, registry, info, profile }) = cat.and_then(|c| c.intent.as_ref()) {
            if crate::lab_spot::find(pdf.get(root.0..root.1).unwrap_or_default(), b"/OutputIntents", 0).is_some() {
                warnings.push("the file has an output intent already: the one asked for is left out".into());
            } else {
                let mut dict = format!("<</Type/OutputIntent/S/GTS_PDFX/OutputConditionIdentifier{}", text_string(id));
                for (key, v) in [("OutputCondition", condition), ("RegistryName", registry), ("Info", info)] {
                    if !v.is_empty() {
                        dict.push_str(&format!("/{key}{}", text_string(v)));
                    }
                }
                if let Some(IntentProfile { bytes, components }) = profile {
                    let icc = bytes.as_ref().map_err(|e| PdfError::Write(format!("output intent profile: {e}")))?;
                    // The profile tagging the colours is often this one: both share its stream.
                    let shared = if self.tagged { tagging_stream(&pdf, &xref, icc) } else { None };
                    let stream = match shared {
                        Some(s) => s,
                        None => {
                            let data = deflate(icc).map_err(|e| PdfError::Write(format!("output intent profile: {e}")))?;
                            let mut stream = format!("<</N {components}/Length {}/Filter/FlateDecode>>\nstream\n", data.len()).into_bytes();
                            stream.extend_from_slice(&data);
                            stream.extend_from_slice(b"\nendstream");
                            patch.add_object(stream)
                        }
                    };
                    dict.push_str(&format!("/DestOutputProfile {stream} 0 R"));
                }
                dict.push_str(">>");
                let oi = patch.add_object(dict.into_bytes());
                patch.replace(root.0, root.0, format!("/OutputIntents[{oi} 0 R]").into_bytes());
            }
        }
        if display_doc_title && crate::lab_spot::find(pdf.get(root.0..root.1).unwrap_or_default(), b"/ViewerPreferences", 0).is_none() {
            patch.replace(root.0, root.0, b"/ViewerPreferences<</DisplayDocTitle true>>".to_vec());
        }
        let info = xref.trailer_ref(&pdf, b"/Info").and_then(|n| xref.dict(&pdf, n));
        let mut entries = String::new();
        if let Some(trapped) = cat.and_then(|c| c.trapped)
            && info.is_none_or(|(s, e)| crate::lab_spot::find(pdf.get(s..e).unwrap_or_default(), b"/Trapped", 0).is_none())
        {
            entries.push_str(if trapped { "/Trapped/True" } else { "/Trapped/False" });
        }
        entries.push_str(&crate::pdfx::info_entries(self.standard));
        match info {
            _ if entries.is_empty() => {}
            Some((at, _)) => patch.replace(at, at, entries.into_bytes()),
            None => {
                let n = patch.add_object(format!("<<{entries}>>").into_bytes());
                patch.trailer_entry(format!("/Info {n} 0 R").as_bytes());
            }
        }
        crate::pdfx::xmp(&pdf, &xref, root, &mut patch, self.standard, cat.and_then(|c| c.trapped) == Some(true))?;
        Ok((patch.apply(&pdf, &xref)?, warnings))
    }
}

impl Dest {
    /// Separate a color read in `source` into this destination's CMYK inks.
    fn cmyk_ink(&self, source: &Cms, c: &Color, intent: Intent) -> [f32; 4] {
        match c {
            Color::Rgb { .. } => self.cms.srgb_to_cmyk(source.display_rgb(c), intent),
            _ => self.cms.lab_to_cmyk(source.lab(c), intent),
        }
    }

    /// `c` converted from `source` (see the module documentation).
    fn convert(&self, source: &Cms, c: &Color, intent: Intent) -> Color {
        match (self.model, c) {
            (_, Color::Gray { .. }) | (Model::Cmyk, Color::Cmyk { .. }) | (Model::Rgb, Color::Rgb { .. })
                if self.keep || matches!(c, Color::Gray { .. }) =>
            {
                *c
            }
            (Model::Cmyk, _) => {
                // Through Lab (CMYK of another profile, Lab) or the display colour (RGB).
                let [c, m, y, k] = self.cmyk_ink(source, c, intent);
                Color::Cmyk { c, m, y, k }
            }
            // CMYK straight into the destination RGB (the destination shares the source's CMYK).
            (_, Color::Cmyk { c, m, y, k }) => {
                let [r, g, b] = self.cms.cmyk_to_rgb([*c, *m, *y, *k], intent);
                Color::Rgb { r, g, b }
            }
            _ => {
                let [r, g, b] = self.cms.srgb_to_rgb(source.display_rgb(c));
                Color::Rgb { r, g, b }
            }
        }
    }
}

/// The catalog entries `set` asks for (none in PDF/A files, which carry their own); a PDF/X file's
/// output intent profile is `cmyk_profile` (the CMYK profile in effect) unless `set` names one.
/// When the settings leave the condition identifier blank, a profile computed for a registered
/// printing condition ([`cms::characterization`]) gives the condition's name as the identifier,
/// and its registry when the settings leave the registry blank too. An identifier set in the
/// settings is written as given, with the settings' registry.
fn catalog(set: &PdfSettings, out: &ColorOut) -> Option<Catalog> {
    let o = &set.output;
    if set.standard == Standard::PdfA2b {
        return None;
    }
    let (name, id) = (o.output_intent.trim(), o.output_condition_id.trim());
    let implicit = name.is_empty() && set.standard.is_pdfx();
    let name = if implicit { &out.cmyk_profile } else { name };
    let intent = (!name.is_empty() || !id.is_empty()).then(|| {
        // A blank PDF/X intent describes the CMYK output. A named intent follows the catalog just
        // like a named destination. When both select the same name, share the resolved bytes.
        let named_destination = out.dest.as_ref().is_some_and(|d| d.named && d.model == Model::Cmyk && cms::canonical_name(name) == out.cmyk_profile);
        let profile = if implicit || named_destination {
            Some(IntentProfile { bytes: out.cmyk_icc_bytes(), components: 4 })
        } else {
            cms::profile(name).and_then(|p| {
                let components = match p.kind {
                    ProfileKind::Rgb => 3,
                    ProfileKind::Cmyk => 4,
                    ProfileKind::Gray => return None,
                };
                Some(IntentProfile { bytes: cms::icc_bytes(&p.name), components })
            })
        };
        let text = |s: &str| s.trim().chars().take(MAX_TEXT).collect::<String>();
        // Without a condition identifier, a profile computed for a registered printing condition
        // names that condition and, unless the settings name one, the registry it belongs to.
        let (id, registry) = match cms::characterization(name) {
            Some((reference, registry)) if id.is_empty() => (reference, if o.registry.trim().is_empty() { registry } else { o.registry.as_str() }),
            _ => (if id.is_empty() { name } else { id }, o.registry.as_str()),
        };
        OutputIntent { id: text(id), condition: text(&o.output_condition), registry: text(registry), info: text(name), profile }
    });
    let trapped = (o.trapped || intent.is_some()).then_some(o.trapped);
    (intent.is_some() || trapped.is_some()).then_some(Catalog { intent, trapped })
}

/// The object number of the stream of an ICC-based colour space of `pdf` that holds profile `icc`
/// (its data as it is, or Flate-compressed); `None` when no colour space uses that profile.
pub(crate) fn tagging_stream(pdf: &[u8], xref: &Xref, icc: &[u8]) -> Option<u32> {
    use std::io::Read;
    const ICC: &[u8] = b"[/ICCBased ";
    let mut from = 0;
    while let Some(at) = crate::lab_spot::find(pdf, ICC, from) {
        from = at + ICC.len();
        let Some(n) = crate::patch::number(pdf, from).and_then(|(n, _)| u32::try_from(n).ok()) else { continue };
        let Some(obj) = xref.dict(pdf, n).and_then(|(s, e)| pdf.get(s..e)) else { continue };
        let Some(length) = crate::lab_spot::find(obj, b"/Length", 0).and_then(|i| crate::patch::number(obj, i + b"/Length".len())) else {
            continue;
        };
        let Some(data) = crate::lab_spot::find(obj, b"stream", length.1).map(|i| i + b"stream".len()) else { continue };
        let data = data + obj.get(data..).map_or(0, |r| r.iter().take(2).take_while(|b| matches!(b, b'\r' | b'\n')).count());
        let Some(raw) = data.checked_add(length.0).and_then(|e| obj.get(data..e)) else { continue };
        let same = if crate::lab_spot::find(obj.get(..data).unwrap_or_default(), b"/FlateDecode", 0).is_some() {
            let mut out = vec![];
            // One byte more than the profile is enough to tell a longer one apart.
            flate2::read::ZlibDecoder::new(raw).take(icc.len() as u64 + 1).read_to_end(&mut out).is_ok() && out == icc
        } else {
            raw == icc
        };
        if same {
            return Some(n);
        }
    }
    None
}

/// `s` as a PDF text string: a literal string when it is printable ASCII, else UTF-16BE (with its
/// byte order mark) in hex.
pub(crate) fn text_string(s: &str) -> String {
    if s.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        let mut out = String::with_capacity(s.len() + 2);
        out.push('(');
        for c in s.chars() {
            if matches!(c, '(' | ')' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push(')');
        out
    } else {
        let mut out = String::from("<FEFF");
        for u in s.encode_utf16() {
            out.push_str(&format!("{u:04X}"));
        }
        out.push('>');
        out
    }
}

pub(crate) fn deflate(data: &[u8]) -> std::io::Result<Vec<u8>> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data)?;
    e.finish()
}

/// How colour images' pixels are converted to the destination.
pub(crate) enum Pixels {
    /// To another RGB space.
    Rgb(Box<ProofLut>),
    /// To CMYK: the cyan, magenta and yellow plane, and the black one.
    Cmyk(Box<[ProofLut; 2]>),
}

impl Pixels {
    /// Convert the RGB samples of straight RGBA pixels `rgba` in place (RGB destinations).
    pub(crate) fn rgb_in_place(&self, rgba: &mut [u8]) {
        if let Self::Rgb(lut) = self {
            for p in rgba.as_chunks_mut::<4>().0 {
                let [r, g, b] = lut.apply8([p[0], p[1], p[2]]);
                (p[0], p[1], p[2]) = (r, g, b);
            }
        }
    }

    /// The CMYK samples of straight RGBA pixels `rgba` (CMYK destinations).
    pub(crate) fn cmyk(&self, rgba: &[u8]) -> Option<Vec<u8>> {
        let Self::Cmyk(luts) = self else { return None };
        let [cmy, k] = &**luts;
        Some(
            rgba.as_chunks::<4>()
                .0
                .iter()
                .flat_map(|p| {
                    let rgb = [p[0], p[1], p[2]];
                    let [c, m, y] = cmy.apply8(rgb);
                    [c, m, y, k.apply8(rgb)[0]]
                })
                .collect(),
        )
    }
}

/// How CMYK images' ink amounts are converted to the destination: a lookup table to its RGB
/// values, or to its CMYK ones (another profile).
pub(crate) struct CmykPixels {
    lut: CmykLut,
    /// The destination is CMYK.
    cmyk: bool,
}

impl CmykPixels {
    /// Ink amounts `inks` (four bytes a pixel) converted → (the samples, their colour space).
    pub(crate) fn convert(&self, inks: &[u8]) -> (Vec<u8>, ImageColorspace) {
        let n = if self.cmyk { 4 } else { 3 };
        let mut out = Vec::with_capacity(inks.len() / 4 * n);
        // Runs of one colour convert once.
        let mut last: Option<([u8; 4], [u8; 4])> = None;
        for p in inks.as_chunks::<4>().0 {
            let v = match last {
                Some((k, v)) if k == *p => v,
                _ => self.lut.apply8(*p),
            };
            last = Some((*p, v));
            out.extend_from_slice(v.get(..n).unwrap_or_default());
        }
        (out, if self.cmyk { ImageColorspace::Cmyk } else { ImageColorspace::Rgb })
    }
}

#[cfg(test)]
mod embedded_tests {
    use super::*;

    #[test]
    fn embedded_cmyk_tables_reuse_identical_profiles_and_keep_other_profiles_separate() {
        let out = ColorOut::default();
        let dest = Dest {
            cms: Cms::new(&cms::ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() }).unwrap(),
            model: Model::Cmyk,
            named: false,
            keep: false,
            srgb: false,
            destination: true,
        };
        let first = cms::icc_bytes(cms::GENERIC_CMYK).unwrap();
        let second = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
        let table = out.embedded_cmyk_pixels(&first, &dest).unwrap();
        let separate_copy = first.to_vec();
        let again = out.embedded_cmyk_pixels(&separate_copy, &dest).unwrap();
        assert!(Arc::ptr_eq(&table, &again), "different images sharing ICC bytes reuse one table");
        let other = out.embedded_cmyk_pixels(&second, &dest).unwrap();
        let ink = [0.2, 0.5, 0.7, 0.1];
        assert_ne!(table.lut.apply(ink), other.lut.apply(ink), "distinct sources keep their conversions");
        assert!(out.embedded_cmyk_pixels(b"invalid", &dest).is_none());
        assert!(out.embedded_cmyk_pixels(b"invalid", &dest).is_none());
        assert!(Arc::ptr_eq(&table, &out.embedded_cmyk_pixels(&first, &dest).unwrap()), "a failure does not displace successful tables");
    }

    #[test]
    fn embedded_cmyk_tables_release_older_sources_at_the_cache_limit() {
        let out = ColorOut::default();
        let dest = Dest {
            cms: Cms::new(&cms::ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() }).unwrap(),
            model: Model::Cmyk,
            named: false,
            keep: false,
            srgb: false,
            destination: true,
        };
        let original = cms::icc_bytes(cms::GENERIC_CMYK).unwrap();
        let first = out.embedded_cmyk_pixels(&original, &dest).unwrap();
        let mut recent = None;
        for index in 0..EMBEDDED_CMYK_CACHE {
            let mut bytes = original.to_vec();
            // Synthetic manufacturer signatures distinguish otherwise identical ICC files.
            bytes[48..52].copy_from_slice(format!("V{index:03X}").as_bytes());
            let table = out.embedded_cmyk_pixels(&bytes, &dest).unwrap();
            recent = Some((bytes, table));
        }
        let (bytes, table) = recent.unwrap();
        assert!(Arc::ptr_eq(&table, &out.embedded_cmyk_pixels(&bytes, &dest).unwrap()), "recent entries still share their tables");
        let rebuilt = out.embedded_cmyk_pixels(&original, &dest).unwrap();
        assert!(!Arc::ptr_eq(&first, &rebuilt), "old entries release their source and table when the cache fills");
        for index in 0..EMBEDDED_CMYK_CACHE {
            assert!(out.embedded_cmyk_pixels(format!("invalid {index}").as_bytes(), &dest).is_none());
        }
        let recovered = out.embedded_cmyk_pixels(&original, &dest).unwrap();
        assert!(!Arc::ptr_eq(&rebuilt, &recovered), "failed sources also obey the cache limit");
        let ink = [0.2, 0.5, 0.7, 0.1];
        assert_eq!(first.lut.apply(ink), recovered.lut.apply(ink), "eviction does not change conversion results");
    }
}
