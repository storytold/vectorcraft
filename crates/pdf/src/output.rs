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
//!   by pixel. When CMYK numbers are kept, an image with a different CMYK profile is converted
//!   to the destination ([`ColorOut::recode_cmyk_image`]). When they are converted, an image that
//!   an RGB document shows through its own CMYK profile is converted from that one
//!   ([`InkReading::own_profile`]). Printer's marks retain their values.
//!   With `destination` and an sRGB destination, a gray or RGB image that carries an ICC profile
//!   is converted from it to sRGB with the same intent and written
//!   without it ([`ColorOut::image_srgb_intent`]); with `destination` and a destination its
//!   pixels are converted to (CMYK, another RGB space), a colour image is converted from its
//!   profile to sRGB and then to the destination. With `preserveNumbers` (and PDF/X-1a), which
//!   keeps the numbers of untagged colours only, such an image is converted from its profile
//!   whatever the destination: to sRGB, and then to a CMYK or other RGB destination
//!   ([`ColorOut::tagged_pixels`]). Without conversion it keeps its profile. The
//!   destination is a profile name; empty, the document's profile for its colour mode.
//! - Profiles ([`ProfileInclusion`]): with `all`, with `destination`, and with `taggedSource` on a
//!   document that was assigned profiles, colours are written in ICC-based colour spaces: CMYK
//!   with the CMYK profile in effect (the destination when converting to CMYK, else the
//!   document's), RGB with sRGB (colours of another RGB space as their sRGB equivalents) and grey
//!   with the sRGB tone curve. Otherwise they are device colours. PDF/A, PDF/X-3 and PDF/X-4
//!   always tag them, whatever `profiles` says; PDF/X-1a never does, and always converts to a
//!   CMYK destination (see [`crate::pdfx`]). In PDF/X-3 and PDF/X-4, CMYK colors in the profile
//!   of a CMYK output intent are DeviceCMYK, and so are all CMYK colors with `none`, unless
//!   colors are converted to a CMYK destination of another profile ([`ColorOut::device_cmyk`]).
//!   Beside them, grays are black ink in DeviceCMYK, not tagged, and gray images without a profile
//!   of their own are DeviceGray ([`crate::gray_images`]).
//!   A CMYK image that keeps
//!   its numbers is tagged with the CMYK profile it carries, if any, with `all` and
//!   `taggedSource`, and in PDF/A, PDF/X-3 and PDF/X-4 unless `profiles` is `destination`
//!   ([`ColorOut::cmyk_tag`]); not when that profile is a DeviceCMYK output intent's. When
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

use std::borrow::Cow;
use std::sync::{Arc, Mutex, OnceLock};

use craft::pdf::write::backend as krilla;
use krilla::image::ImageColorspace;
use sha2::{Digest, Sha256};
use vectorcraft_color::Color;
use vectorcraft_color::cms::{self, Cms, CmykLut, Intent, Model, ProfileKind, ProofLut};
use vectorcraft_doc::cmyk::{Inks, TooLarge};
use vectorcraft_doc::{ColorMode, Document};

use crate::patch::{Patch, Xref};
use crate::{ColorConversion, Compatibility, PdfError, PdfSettings, ProfileCatalog, ProfileInclusion, Standard};

/// Most characters of an output intent's text entries written.
const MAX_TEXT: usize = 255;

/// Most results for CMYK images' own profiles kept at once
/// ([`ColorOut::recode_cmyk_image`]).
const MAX_OWN_CMYK_TABLES: usize = 8;

/// What a CMYK image's own profile makes of its inks at the destination.
#[derive(Clone)]
enum OwnCmyk {
    /// It is the destination's press under other bytes: the inks stay as they are.
    SamePress,
    Converted(Arc<CmykPixels>),
    /// The color engine can't convert from it.
    Failed,
}

/// How an export reads the inks of a CMYK image ([`ColorOut::recode_cmyk_image`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct InkReading {
    /// They are not separated again ([`ColorOut::separate_images`]): the image is written for
    /// opacity mask art, which keeps its source colors.
    pub keep_inks: bool,
    /// They are in the CMYK profile the image embeds instead of the document's, as the canvas shows
    /// them ([`vectorcraft_doc::NodeExtras::embedded_profile`]).
    pub own_profile: bool,
}

/// Results by the SHA-256 of the image profile they are for, the least recently used first.
type ByProfile<T> = Mutex<Vec<([u8; 32], T)>>;

/// The result for profile `icc` in `cache`, made when it isn't there. A full cache discards its
/// least recently used entry.
fn by_profile<T: Clone>(cache: &ByProfile<T>, icc: &[u8], make: impl FnOnce() -> T) -> T {
    let key: [u8; 32] = Sha256::digest(icc).into();
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    let entry = match cache.iter().position(|(cached, _)| *cached == key) {
        Some(index) => cache.remove(index),
        None => (key, make()),
    };
    if cache.len() >= MAX_OWN_CMYK_TABLES {
        cache.remove(0);
    }
    let result = entry.1.clone();
    cache.push(entry);
    result
}

/// The warning for a CMYK image whose numbers are kept because the colour engine can't use the
/// CMYK profile it carries ([`ColorOut::recode_cmyk_image`]).
pub(crate) const CMYK_PROFILE_UNUSED: &str =
    "a CMYK image carries a color profile that could not be used for the selected conversion, so its numbers were kept";

const CMYK_PROFILE_UNEMBEDDABLE: &str = "a CMYK image's numbers were kept because its color profile could not be used for the selected conversion. \
    The source profile was omitted because this PDF version cannot embed it, so the colors may change";

/// The warning for a PSD image with spot plates whose CMYK profile colors don't convert out of and into.
pub(crate) const PSD_PROFILE_UNUSED: &str =
    "the PSD's embedded CMYK profile could not be used: its inks are interpreted in the document's CMYK space";

/// The warning that the CMYK output profile `name` lacks the colorimetric tables `tables`
/// ([`cms::IccProfile::missing_output_tables`]); `None` when it has both.
fn incomplete_profile(name: &str, tables: &[&str]) -> Option<String> {
    let tables = Some(tables.join(" or ")).filter(|tables| !tables.is_empty())?;
    Some(format!("the CMYK profile “{name}” has no {tables} table, which an output profile needs for the colorimetric intents"))
}

/// [`incomplete_profile`] of the CMYK space of `cms`.
pub(crate) fn incomplete_cmyk_space(cms: &Cms) -> Option<String> {
    let name = &cms.settings().cmyk;
    incomplete_profile(cms::document_profile_name(name).unwrap_or(name), &cms.missing_cmyk_tables())
}

/// [`incomplete_profile`] of the profile `icc` that a CMYK image embeds. `None` when it has the table
/// that takes inks to colors, the only one an image uses unless spot plates are mixed into it
/// (`mixes`), and when it can't be used at all.
pub(crate) fn incomplete_image_profile(icc: &[u8], mixes: bool) -> Option<String> {
    let own = cms::IccProfile::from_bytes(None, icc).ok().filter(cms::IccProfile::converts_to_srgb)?;
    let tables = own.missing_output_tables();
    incomplete_profile(&own.name, &tables).filter(|_| mixes || tables.contains(&"A2B1"))
}

/// The destination colours are converted to.
struct Dest {
    cms: Cms,
    model: Model,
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
    /// ([`Self::cmyk_tag`]).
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
    /// CMYK images without a profile, or with the destination's, are separated again although CMYK
    /// numbers are kept ([`Self::separate_images`]).
    separates_cmyk_images: bool,
    /// The transform of those images ([`Self::separated_cmyk_pixels`]).
    separated_cmyk_pixels: OnceLock<Option<CmykPixels>>,
    /// What the CMYK profiles that images carry make of their inks, for a CMYK destination whose
    /// numbers are kept and for images shown through their own profile
    /// ([`Self::recode_cmyk_image`]). Each result is made on demand.
    own_cmyk_pixels: ByProfile<OwnCmyk>,
    /// Whether an image's CMYK profile is that of `device_icc`.
    intent_press: ByProfile<bool>,
    /// The warnings for images' CMYK profiles without a colorimetric table
    /// ([`incomplete_image_profile`]).
    incomplete_images: ByProfile<Option<String>>,
    intent: Intent,
    /// The output intent and Trapped entries to write.
    catalog: Option<Catalog>,
    /// The standard the file conforms to.
    pub standard: Standard,
    /// Effective PDF version used by the writer.
    compatibility: Compatibility,
}

/// An output intent dictionary's entries.
struct OutputIntent {
    /// `/OutputConditionIdentifier`.
    id: String,
    /// `/OutputCondition`, `/RegistryName` and `/Info` (left out when empty).
    condition: String,
    registry: String,
    info: String,
    /// The profile to embed (`/DestOutputProfile`): its name and number of components.
    profile: Option<(String, u8)>,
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
            separates_cmyk_images: false,
            separated_cmyk_pixels: OnceLock::new(),
            own_cmyk_pixels: Mutex::default(),
            intent_press: Mutex::default(),
            incomplete_images: Mutex::default(),
            intent,
            catalog: None,
            standard: Standard::None,
            compatibility: Compatibility::Pdf17,
        }
    }
}

/// The colour settings `doc`'s colours are in: the working ones, with the profiles assigned to the
/// document (Edit › Assign Profile) as its RGB and CMYK spaces. The document keeps them when it
/// is saved and opened again, while the working spaces are the app's (a new session starts with
/// the defaults), so the two can differ. An assigned profile that isn't available leaves its
/// working space, with a warning in the second value.
pub(crate) fn document_cms(doc: &Document) -> (Arc<Cms>, Vec<String>) {
    let working = cms::working();
    let mut settings = working.settings().clone();
    let mut notes = vec![];
    let assigned = [(&doc.color_profiles.rgb, ProfileKind::Rgb, "RGB"), (&doc.color_profiles.cmyk, ProfileKind::Cmyk, "CMYK")];
    for (name, kind, label) in assigned {
        let Some(name) = name else { continue };
        let space = if kind == ProfileKind::Rgb { &mut settings.rgb } else { &mut settings.cmyk };
        match cms::profile(name).filter(|p| p.kind == kind) {
            Some(p) => *space = p.name,
            None => notes.push(format!(
                "the document's {label} profile “{name}” isn't available: its {label} colours are written in the working {label} space, {space}"
            )),
        }
    }
    if settings == *working.settings() {
        return (working, notes);
    }
    match Cms::new(&settings) {
        Ok(own) => (Arc::new(own), notes),
        Err(e) => {
            notes.push(format!("the document's colour profiles can't be used ({e}): its colours are written in the working spaces"));
            (working, notes)
        }
    }
}

/// Run `write` (a whole PDF of `doc`) with `doc`'s color spaces ([`document_cms`]) as the active
/// ones, so colors worked out while it writes, as between two gradient stops, are in the space
/// [`ColorOut`] reads them in.
pub(crate) fn in_document_spaces<T>(doc: &Document, write: impl FnOnce() -> T) -> T {
    cms::with_active(document_cms(doc).0, write)
}

/// The profile of `set`'s destination and its colour model; `None` without conversion. A blank
/// destination is the profile of a document in colour mode `mode`. PDF/X-1a files always convert,
/// to a CMYK destination: blank, their output intent's profile ([`crate::pdfx::cmyk_destination`]).
fn destination(set: &PdfSettings, mode: ColorMode, source: &Cms) -> Result<Option<(String, Model)>, PdfError> {
    let o = &set.output;
    let cmyk_only = set.standard.cmyk_only();
    if o.conversion == ColorConversion::None && !cmyk_only {
        return Ok(None);
    }
    let name = o.destination.trim();
    let fallback = if cmyk_only { crate::pdfx::cmyk_destination(set, source) } else { String::new() };
    let name = match (name.is_empty(), mode) {
        // Document CMYK: the CMYK profile in effect, in an RGB document too (#2950).
        (false, _) if name.eq_ignore_ascii_case(crate::DOCUMENT_CMYK) => source.settings().cmyk.as_str(),
        (false, _) => name,
        (true, _) if cmyk_only => fallback.as_str(),
        (true, ColorMode::Cmyk) => source.settings().cmyk.as_str(),
        (true, ColorMode::Rgb) => source.settings().rgb.as_str(),
    };
    let unknown = || PdfError::BadSetting(format!("output.destination: no RGB or CMYK profile is called “{name}”"));
    let info = cms::profile(name).ok_or_else(unknown)?;
    let model = match info.kind {
        ProfileKind::Rgb => Model::Rgb,
        ProfileKind::Cmyk => Model::Cmyk,
        ProfileKind::Gray => return Err(unknown()),
    };
    if cmyk_only && model != Model::Cmyk {
        return Err(PdfError::BadSetting(format!("output.destination: {} files are CMYK, and “{name}” is an RGB profile", set.standard.label())));
    }
    Ok(Some((info.name, model)))
}

/// Whether `set` writes the CMYK colours of `doc` with their own numbers as DeviceCMYK, so each
/// one prints only on the process plates it uses: no conversion, or a CMYK destination whose
/// numbers are kept, with colours untagged or CMYK written as DeviceCMYK in the output intent's
/// profile ([`ColorOut::device_cmyk`]). False when they are converted (to another CMYK profile or
/// to RGB), when CMYK colours are tagged with an ICC profile (a RIP can convert them to the output
/// intent), or when the destination can't be used.
pub fn keeps_process_numbers(doc: &Document, set: &PdfSettings) -> bool {
    ColorOut::new(doc, set).is_ok_and(|o| (!o.tagged || o.device_cmyk()) && o.dest.as_ref().is_none_or(|d| d.model == Model::Cmyk && d.keep))
}

/// Whether `set` writes the RGB images of `doc`, in either color mode, in the inks that the color
/// settings give them: a CMYK destination in the document's own CMYK profile, with the same rendering
/// intent and black point compensation.
pub fn separates_images_as_shown(doc: &Document, set: &PdfSettings) -> bool {
    let own = |out: &ColorOut, dest: &Cms| {
        let profiles = out.source.cmyk_icc_bytes().ok().zip(dest.cmyk_icc_bytes().ok());
        let same = profiles.is_some_and(|(a, b)| cms::same_cmyk_profile(&a, &b));
        same && out.intent == out.source.settings().intent && dest.settings().bpc == out.source.settings().bpc
    };
    let separates = |out: &ColorOut| out.dest.as_ref().is_some_and(|d| d.model == Model::Cmyk && own(out, &d.cms));
    ColorOut::new(doc, set).is_ok_and(|out| separates(&out))
}

/// Whether `set` converts the CMYK images of `doc` that carry the document's CMYK profile while the
/// ones without a profile keep their ink amounts: the file keeps CMYK numbers in a CMYK destination
/// of another profile ([`ColorOut::recode_cmyk_image`]).
pub fn converts_profiled_images(doc: &Document, set: &PdfSettings) -> bool {
    let another = |source: &Cms, dest: &Cms| {
        let profiles = source.cmyk_icc_bytes().ok().zip(dest.cmyk_icc_bytes().ok());
        profiles.is_some_and(|(a, b)| !cms::same_cmyk_profile(&a, &b))
    };
    let converts = |out: &ColorOut| out.dest.as_ref().is_some_and(|d| d.keep && d.model == Model::Cmyk && another(&out.source, &d.cms));
    ColorOut::new(doc, set).is_ok_and(|out| converts(&out))
}

/// Whether `set` writes the images of `doc` with their spot plates: with process inks, so not when
/// colors are converted to RGB, nor in a PDF/A file.
pub fn keeps_spot_plates(doc: &Document, set: &PdfSettings) -> bool {
    set.standard != Standard::PdfA2b && ColorOut::new(doc, set).is_ok_and(|o| o.dest.as_ref().is_none_or(|d| d.model == Model::Cmyk))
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

    fn rgb(&self) -> &str {
        &self.0.settings().rgb
    }

    fn cmyk(&self) -> &str {
        &self.0.settings().cmyk
    }
}

impl ColorOut {
    /// How `set` writes the colours of `doc` (its colour spaces, [`document_cms`], are the source).
    pub(crate) fn new(doc: &Document, set: &PdfSettings) -> Result<Self, PdfError> {
        let (source, profile_notes) = document_cms(doc);
        let cmyk_profile = source.settings().cmyk.clone();
        let mut out = Self { source, profile_notes, cmyk_profile, compatibility: set.compatibility, ..Self::default() };
        let source = out.source.clone();
        let st = source.settings();
        if let Some((name, model)) = destination(set, doc.color_mode, &source)? {
            let mut settings = st.clone();
            let own = match model {
                Model::Cmyk => std::mem::replace(&mut settings.cmyk, name.clone()),
                _ => std::mem::replace(&mut settings.rgb, name.clone()),
            };
            let cms = Cms::new(&settings).map_err(|e| PdfError::BadSetting(format!("output.destination: {e}")))?;
            // PDF/X-1a converts without being asked: as Preserve Numbers does.
            let destination = set.output.conversion == ColorConversion::Destination;
            let keep = !destination || cms::canonical_name(&own) == name;
            if model == Model::Cmyk {
                out.cmyk_profile = name.clone();
            }
            out.dest = Some(Dest { srgb: name == cms::SRGB, cms, model, keep, destination });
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
        out.catalog = catalog(set, &out.cmyk_profile);
        out.standard = set.standard;
        // In PDF/X-3 and PDF/X-4 the CMYK output intent characterizes DeviceCMYK: CMYK colors in
        // its profile are written as DeviceCMYK, and with `none` every CMYK color is, unless
        // colors are converted to a CMYK destination of another profile. Files without a standard
        // keep the tags that `profiles` asks for.
        let intent_cmyk = out.catalog.as_ref().and_then(|c| c.intent.as_ref()?.profile.as_ref()).filter(|(_, n)| *n == 4);
        let none = set.output.profiles == Some(ProfileInclusion::None);
        let to_cmyk = out.dest.as_ref().is_some_and(|d| d.model == Model::Cmyk);
        if out.tagged
            && set.standard.is_pdfx()
            && let Some(intent) = intent_cmyk.and_then(|(name, _)| cms::icc_bytes(name).ok())
            && ((none && !to_cmyk) || cms::icc_bytes(&out.cmyk_profile).is_ok_and(|own| cms::same_cmyk_profile(&own, &intent)))
        {
            out.device_icc = Some(intent);
            out.untag_cmyk_images = none;
        }
        Ok(out)
    }

    /// CMYK colors are written as DeviceCMYK although colors are tagged, in PDF/X-3 and PDF/X-4
    /// with a CMYK output intent: its profile is the one they are in, or `profiles` is `none` and
    /// there is no CMYK destination of another profile. RGB colors stay tagged, and so does a CMYK
    /// image that carries another profile, except with `none`. Grays are black ink alone.
    pub(crate) fn device_cmyk(&self) -> bool {
        self.device_icc.is_some()
    }

    /// Images of RGB colors stay RGB where every pixel is grey: beside DeviceCMYK colors, grey ones print
    /// with black ink alone ([`crate::gray_images`]), and an RGB black beside them does not.
    pub(crate) fn keeps_neutral_rgb(&self) -> bool {
        self.device_cmyk()
    }

    /// Transparency blends in CMYK: converting to CMYK, or (without conversion) in a CMYK
    /// document (`cmyk`).
    pub(crate) fn blends_cmyk(&self, cmyk: bool) -> bool {
        self.dest.as_ref().map_or(cmyk, |d| d.model == Model::Cmyk)
    }

    /// The ICC profile that tags CMYK colours (when they are tagged).
    pub(crate) fn cmyk_icc(&self) -> Option<krilla::icc::ICCProfile<4>> {
        krilla::icc::ICCProfile::new(&cms::icc_bytes(&self.cmyk_profile).ok()?)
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

    /// Color `c` in the inks of the document's CMYK space (a gray is black ink).
    pub(crate) fn in_inks(&self, c: &Color, intent: Intent) -> Color {
        let [c, m, y, k] = self.source.to_cmyk(c, intent);
        Color::Cmyk { c, m, y, k }
    }

    /// Color `c`, as [`Self::color`] gives it (with the same `convert`), in the RGB that writes
    /// among the RGB colors beside it: sRGB when those are tagged with it, else the destination's
    /// or the source's own numbers.
    pub(crate) fn in_rgb(&self, c: &Color, convert: bool) -> Color {
        if matches!(c, Color::Rgb { .. }) {
            return *c;
        }
        let dest = self.dest.as_ref().filter(|_| convert).map(|d| &d.cms);
        let srgb = dest.unwrap_or(&self.source).display_rgb(c);
        let [r, g, b] = if self.srgb_note.is_some() { srgb } else { dest.unwrap_or(&self.source).srgb_to_rgb(srgb) };
        Color::Rgb { r, g, b }
    }

    /// Ink values of `c` in the CMYK space of the output (a spot colour's alternate).
    pub(crate) fn cmyk(&self, c: &Color, intent: Intent) -> [f32; 4] {
        match &self.dest {
            Some(d) if d.model == Model::Cmyk => d.cms.to_cmyk(&d.convert(&self.source, c, intent), intent),
            _ => self.source_cmyk(c, intent),
        }
    }

    /// Ink values in the document's CMYK space, before any Output conversion.
    pub(crate) fn source_cmyk(&self, c: &Color, intent: Intent) -> [f32; 4] {
        self.source.to_cmyk(c, intent)
    }

    /// The color a spot ink of color `c` has as its RGB alternate: `c` as a plain fill is written.
    /// `None` when its alternate is CMYK: `c` isn't RGB, the document is CMYK (`cmyk_doc`), colors
    /// are converted to a CMYK destination, or the file is PDF/X, which is made for a press.
    pub(crate) fn rgb_alternate(&self, c: &Color, intent: Intent, cmyk_doc: bool) -> Option<[f32; 3]> {
        if cmyk_doc || self.standard.is_pdfx() || !matches!(c, Color::Rgb { .. }) {
            return None;
        }
        match self.color(c, intent, cmyk_doc, true) {
            Color::Rgb { r, g, b } => Some([r, g, b]),
            _ => None,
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
    /// only untagged colours of the destination's model keep their numbers. The pixels are then
    /// converted by [`Self::tagged_pixels`]. `None` otherwise, an RGB destination that is the
    /// document's own RGB profile with Convert to Destination (which leaves RGB colours and RGB
    /// images as they are) included: such an image keeps its profile.
    pub(crate) fn image_srgb_intent(&self) -> Option<Intent> {
        let d = self.dest.as_ref()?;
        let rgb = d.model == Model::Rgb && (d.srgb || !d.destination);
        (rgb || self.pixels().is_some()).then_some(self.intent)
    }

    /// Are gray images that carry an ICC profile converted from it to sRGB grays too
    /// ([`Self::image_srgb_intent`])? Only with an sRGB destination; in the others, RGB tagged as
    /// sRGB included, grey pixels are not converted and keep their profile.
    pub(crate) fn converts_grey_images(&self) -> bool {
        self.dest.as_ref().is_some_and(|d| d.model == Model::Rgb && d.srgb)
    }

    /// The destination a colour image converted from its ICC profile to sRGB
    /// ([`Self::image_srgb_intent`]) is then converted to when other colour images are not
    /// ([`Self::pixels`]): with Preserve Numbers, an RGB destination other than sRGB, whose
    /// untagged RGB images keep their numbers (unless RGB is tagged as sRGB).
    fn tagged_rgb_dest(&self) -> Option<&Dest> {
        self.dest.as_ref().filter(|d| !d.destination && d.model == Model::Rgb && !d.srgb && !self.tagged)
    }

    /// Are colour images converted from their ICC profile then converted by
    /// [`Self::tagged_pixels`]?
    pub(crate) fn converts_tagged_pixels(&self) -> bool {
        self.tagged_rgb_dest().is_some()
    }

    /// How a colour image converted from its ICC profile to sRGB is then converted into that
    /// destination's RGB space ([`Self::converts_tagged_pixels`]), built when the first such image
    /// needs it; `None` when there is no such destination.
    pub(crate) fn tagged_pixels(&self) -> Option<&Pixels> {
        self.tagged_pixels
            .get_or_init(|| {
                let d = self.tagged_rgb_dest()?;
                Some(Pixels::Rgb(Box::new(ProofLut::build(|rgb| d.cms.srgb_to_rgb(rgb)))))
            })
            .as_ref()
    }

    /// Convert images as a separations job does whose other colors are in its inks already: with its
    /// intent, and with `cmyk` (no Preserve CMYK Numbers) CMYK images without a profile, or with the
    /// destination's, too.
    pub(crate) fn separate_images(&mut self, intent: Intent, cmyk: bool) {
        self.intent = intent;
        self.separates_cmyk_images = cmyk;
    }

    /// Whether CMYK images are separated again although CMYK numbers are kept
    /// ([`Self::separate_images`]).
    pub(crate) fn separates_cmyk_images(&self) -> bool {
        self.separates_cmyk_images
    }

    /// The warnings for the CMYK output profiles without a colorimetric table that the layers `written`
    /// of `doc` are written with ([`incomplete_cmyk_space`]), each once: the document's, when colors are
    /// read in it ([`crate::print::reads_cmyk_profile`]), the destination's and the output intent's.
    pub(crate) fn incomplete_profiles(&self, doc: &Document, written: vectorcraft_effects::WrittenLayers) -> Vec<String> {
        let own = incomplete_cmyk_space(&self.source).filter(|_| crate::print::reads_cmyk_profile(doc, written));
        let dest = self.dest.as_ref().filter(|d| d.model == Model::Cmyk).and_then(|d| incomplete_cmyk_space(&d.cms));
        let intent = self.catalog.as_ref().and_then(|c| c.intent.as_ref()?.profile.as_ref()).filter(|(_, n)| *n == 4);
        let intent = intent.and_then(|(name, _)| incomplete_cmyk_space(&self.source.with_source_profile(name, ProfileKind::Cmyk).ok()?));
        let mut warnings = vec![];
        for warning in [own, dest, intent].into_iter().flatten() {
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
        warnings
    }

    /// Recode both plain and masked CMYK images. When the destination keeps CMYK numbers, convert
    /// images with a different embedded profile using the selected intent, and separate the others
    /// again after [`Self::separate_images`] asked for it, except those that hold the plates of
    /// their file and, with [`InkReading::keep_inks`], those of opacity mask art. A failed transform
    /// or invalid profile keeps the samples and adds a warning if the image is written, and so does a
    /// profile without the table its inks are converted with ([`Self::cmyk_image_note`]). A
    /// destination that converts every CMYK image converts one with [`InkReading::own_profile`]
    /// from its own profile ([`Self::own_shown_pixels`]) and the others, one whose own profile
    /// can't be used included, from the document's. An image to convert whose inks can't be read is
    /// left out ([`crate::images::Recoded::unconverted`]).
    pub(crate) fn recode_cmyk_image(
        &self,
        blob: &vectorcraft_doc::ImageBlob,
        size: (f64, f64),
        compression: &crate::CompressionSettings,
        interpolate: bool,
        alpha: Option<Vec<u8>>,
        reading: InkReading,
    ) -> crate::images::Recoded {
        use crate::images::{CmykTag, SourceProfiles};
        let preserve = self.dest.as_ref().filter(|d| d.keep && d.model == Model::Cmyk);
        let converting = self.converting_dest();
        let shown = converting.filter(|_| reading.own_profile).and_then(|d| {
            // The canvas also reads a profile whose header or tag table keeps it out of a file.
            let icc = blob.cmyk_icc_profile()?;
            Some((self.own_shown_pixels(d, &icc)?, icc))
        });
        let shared = if shown.is_none() { self.cmyk_pixels() } else { None };
        let shown_note = shown.as_ref().and_then(|(_, icc)| self.cmyk_image_note(icc));
        let (shown, icc) = match shown {
            Some((pixels, icc)) => (pixels, Some(icc).filter(|icc| vectorcraft_doc::cmyk::valid_icc(icc, *b"CMYK"))),
            None => (None, (preserve.is_some() || self.image_icc && converting.is_none()).then(|| crate::images::cmyk_icc(blob)).flatten()),
        };
        let malformed = preserve.is_some() && icc.is_none() && crate::images::declares_icc(blob);
        let own = match (preserve, icc.as_deref()) {
            (Some(d), Some(icc)) => self.profile_cmyk_pixels(d, icc),
            _ => Ok(shown),
        };
        let separate = self.separates_cmyk_images && !reading.keep_inks && own.is_ok() && !malformed && !blob.is_separated();
        let separated = if separate { self.separated_cmyk_pixels() } else { None };
        let cmyk = shared.or(own.as_ref().ok().and_then(Option::as_deref)).or(separated);
        let tag = self.cmyk_tag(icc.as_deref());
        let profile_lost = own.is_err() && matches!(tag, CmykTag::Profile(icc) if !self.supports_image_icc(icc));
        let tag = if malformed || profile_lost { CmykTag::Removed } else { tag };
        let mut recoded = crate::images::recode_cmyk(blob, size, compression, interpolate, cmyk, alpha, tag);
        // Inks in the destination's own profile need no conversion, but a TIFF whose inks can't be
        // read would be written in RGB. A JPEG is written with its inks as they are.
        if converting.is_some() && recoded.image.is_none() && vectorcraft_doc::cmyk::jpeg_components(&blob.bytes).is_none() {
            recoded.unconverted = true;
        }
        recoded.fallback_profiles = Some(match tag {
            CmykTag::Profile(_) => SourceProfiles::Keep,
            CmykTag::Untagged => SourceProfiles::Untag,
            CmykTag::Removed => SourceProfiles::Remove,
        });
        recoded.note = if profile_lost {
            Some(CMYK_PROFILE_UNEMBEDDABLE.into())
        } else if malformed || own.is_err() {
            Some(CMYK_PROFILE_UNUSED.into())
        } else {
            let used = matches!(own, Ok(Some(_))) || matches!(tag, CmykTag::Profile(icc) if self.supports_image_icc(icc));
            shown_note.or_else(|| self.cmyk_image_note(icc.as_deref().filter(|_| used)?))
        };
        recoded
    }

    /// Whether Krilla writes image tags of the version in the ICC header.
    pub(crate) fn supports_image_icc(&self, icc: &[u8]) -> bool {
        let Some(&[major, minor]) = icc.get(8..10) else { return false };
        let minor = minor >> 4;
        match self.compatibility {
            Compatibility::Pdf13 | Compatibility::Pdf14 => major <= 2 && minor <= 2,
            Compatibility::Pdf15 => major <= 4,
            Compatibility::Pdf16 => major <= 4 && minor <= 1,
            Compatibility::Pdf17 | Compatibility::Pdf20 => major <= 4 && minor <= 2,
        }
    }

    /// The note on an image whose CMYK profile `icc` converts its inks or tags them: the profile is an
    /// output profile without a colorimetric table ([`incomplete_image_profile`]). Images that share a
    /// profile share the answer.
    fn cmyk_image_note(&self, icc: &[u8]) -> Option<Cow<'static, str>> {
        by_profile(&self.incomplete_images, icc, || incomplete_image_profile(icc, false)).map(Cow::Owned)
    }

    /// Source profile inclusion for CMYK images whose numbers are kept. Remove embedded JPEG
    /// profile segments when Don't Include Profiles was set or CMYK colors are DeviceCMYK.
    fn cmyk_tag<'a>(&self, icc: Option<&'a [u8]>) -> crate::images::CmykTag<'a> {
        use crate::images::CmykTag;
        let source = icc.filter(|icc| {
            self.image_icc && self.device_icc.as_ref().is_none_or(|intent| !self.untag_cmyk_images && !self.in_intent_press(icc, intent))
        });
        match source {
            Some(icc) => CmykTag::Profile(icc),
            None if self.no_profiles || self.device_cmyk() => CmykTag::Removed,
            None => CmykTag::Untagged,
        }
    }

    /// Apply the usual CMYK source-profile inclusion rule to a mixed PSD base image.
    pub(crate) fn psd_cmyk_tag<'a>(&self, icc: Option<&'a [u8]>) -> Option<&'a [u8]> {
        match self.cmyk_tag(icc.filter(|icc| vectorcraft_doc::cmyk::valid_icc(icc, *b"CMYK"))) {
            crate::images::CmykTag::Profile(icc) => Some(icc),
            _ => None,
        }
    }

    /// Whether an image's CMYK profile `icc` is that of the output intent, `intent`. Comparing reads
    /// both profiles, so images that share a profile share the answer.
    fn in_intent_press(&self, icc: &[u8], intent: &[u8]) -> bool {
        icc == intent || by_profile(&self.intent_press, icc, || cms::same_cmyk_profile(icc, intent))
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

    /// The document context used for swatches and untagged CMYK pixels.
    pub(crate) fn source(&self) -> &Cms {
        &self.source
    }

    /// The mixed PSD samples use the image profile before the requested output conversion.
    pub(crate) fn psd_cmyk_pixels(&self, source: &Cms, icc: &[u8]) -> Option<Arc<CmykPixels>> {
        let d = self.dest.as_ref()?;
        let cmyk = d.model == Model::Cmyk;
        if cmyk {
            if d.cms.has_cmyk_icc(icc) {
                return None;
            }
            if d.keep {
                return self.profile_cmyk_pixels(d, icc).ok().flatten();
            }
        }
        let rgb_destination = (!cmyk).then(|| d.cms.with_cmyk_icc(icc).ok()).flatten();
        let lut = CmykLut::build(|inks @ [c, m, y, k]| {
            if let Some(space) = &rgb_destination {
                let rgb = space.cmyk_to_rgb(inks, self.intent);
                let [r, g, b] = if self.srgb_note.is_some() { space.rgb_to_srgb(rgb) } else { rgb };
                [r, g, b, 0.0]
            } else if cmyk {
                source.inks_in(&d.cms, &Color::cmyk(c, m, y, k), self.intent)
            } else {
                let [r, g, b] = d.cms.srgb_to_rgb(source.cmyk_to_srgb(inks, self.intent == Intent::AbsoluteColorimetric));
                [r, g, b, 0.0]
            }
        });
        Some(Arc::new(CmykPixels { lut, cmyk }))
    }

    /// The destination, when it converts every CMYK image: not a CMYK one that keeps their numbers.
    fn converting_dest(&self) -> Option<&Dest> {
        self.dest.as_ref().filter(|d| !(d.keep && d.model == Model::Cmyk))
    }

    /// Whether the destination converts every CMYK image, so that the profile its inks are read in
    /// ([`InkReading::own_profile`]) matters.
    pub(crate) fn converts_cmyk_images(&self) -> bool {
        self.converting_dest().is_some()
    }

    /// How CMYK images' ink amounts are converted; `None` when they keep their numbers (no
    /// conversion, or to a CMYK destination that keeps them).
    pub(crate) fn cmyk_pixels(&self) -> Option<&CmykPixels> {
        self.cmyk_pixels
            .get_or_init(|| {
                let d = self.converting_dest()?;
                if d.model != Model::Cmyk {
                    return Some(self.rgb_of_inks(&d.cms));
                }
                // Each ink combination as a CMYK colour is written.
                let lut = CmykLut::build(|[c, m, y, k]| {
                    let out = self.color(&Color::Cmyk { c, m, y, k }, self.intent, false, true);
                    d.cms.to_cmyk(&out, self.intent)
                });
                Some(CmykPixels { lut, cmyk: true })
            })
            .as_ref()
    }

    /// Ink amounts in the CMYK space of `cms`, converted to its RGB space, the destination's, as
    /// [`Self::color`] writes CMYK colors there: as their sRGB equivalents when RGB is tagged as
    /// sRGB.
    fn rgb_of_inks(&self, cms: &Cms) -> CmykPixels {
        let lut = CmykLut::build(|inks| {
            let rgb = cms.cmyk_to_rgb(inks, self.intent);
            let [r, g, b] = if self.srgb_note.is_some() { cms.rgb_to_srgb(rgb) } else { rgb };
            [r, g, b, 0.0]
        });
        CmykPixels { lut, cmyk: false }
    }

    /// How the inks of an image shown through the CMYK profile `icc` it embeds are converted to
    /// `d`: from that profile, or not at all (the inner `None`) when they are in `d`'s own CMYK
    /// profile already. `None` when the color engine can't read the profile, as the canvas then
    /// shows the inks through the document's.
    fn own_shown_pixels(&self, d: &Dest, icc: &[u8]) -> Option<Option<Arc<CmykPixels>>> {
        let own = by_profile(&self.own_cmyk_pixels, icc, || {
            let pixels = if d.model == Model::Cmyk {
                let dest_icc = d.cms.cmyk_icc_bytes().ok();
                if dest_icc.as_deref().is_some_and(|dest| cms::same_cmyk_profile(icc, dest)) {
                    return OwnCmyk::SamePress;
                }
                self.source.with_cmyk_icc(icc).map(|own| {
                    let to = dest_icc.and_then(|dest| self.source.with_cmyk_icc(&dest).ok());
                    // A profile with no table that converts with the intent converts from the colors
                    // it shows, as the document's CMYK colors do.
                    let lut = to
                        .and_then(|to| own.cmyk_icc_lut(&to, self.intent))
                        .unwrap_or_else(|| CmykLut::build(|inks| d.cms.lab_to_cmyk(own.cmyk_display_lab(inks), self.intent)));
                    CmykPixels { lut, cmyk: true }
                })
            } else {
                d.cms.with_cmyk_icc(icc).map(|own| self.rgb_of_inks(&own))
            };
            pixels.map_or(OwnCmyk::Failed, |pixels| OwnCmyk::Converted(Arc::new(pixels)))
        });
        match own {
            OwnCmyk::Converted(pixels) => Some(Some(pixels)),
            OwnCmyk::SamePress => Some(None),
            OwnCmyk::Failed => None,
        }
    }

    /// How ink amounts are separated again for the CMYK destination, from their appearance in its
    /// profile, as a CMYK color of a separations job without Preserve CMYK Numbers is; `None`
    /// without a CMYK destination.
    fn separated_cmyk_pixels(&self) -> Option<&CmykPixels> {
        self.separated_cmyk_pixels
            .get_or_init(|| {
                let d = self.dest.as_ref().filter(|d| d.model == Model::Cmyk)?;
                Some(separated_again(&d.cms, self.intent))
            })
            .as_ref()
    }

    /// [`from_own_profile`] to the destination.
    fn profile_cmyk_pixels(&self, d: &Dest, icc: &[u8]) -> Result<Option<Arc<CmykPixels>>, &'static str> {
        from_own_profile(&self.own_cmyk_pixels, &self.source, &d.cms, icc, self.intent)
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
                if let Some((name, n)) = profile {
                    let icc = cms::icc_bytes(name).map_err(|e| PdfError::Write(format!("output intent profile: {e}")))?;
                    // The profile tagging the colours is often this one: both share its stream.
                    let shared = if self.tagged { tagging_stream(&pdf, &xref, &icc) } else { None };
                    let stream = match shared {
                        Some(s) => s,
                        None => {
                            let data = deflate(&icc).map_err(|e| PdfError::Write(format!("output intent profile: {e}")))?;
                            let mut stream = format!("<</N {n}/Length {}/Filter/FlateDecode>>\nstream\n", data.len()).into_bytes();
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
                let [c, m, y, k] = match c {
                    Color::Rgb { .. } => self.cms.srgb_to_cmyk(source.display_rgb(c), intent),
                    _ => self.cms.lab_to_cmyk(source.lab(c), intent),
                };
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
fn catalog(set: &PdfSettings, cmyk_profile: &str) -> Option<Catalog> {
    let o = &set.output;
    if set.standard == Standard::PdfA2b {
        return None;
    }
    let (mut name, id) = (o.output_intent.trim(), o.output_condition_id.trim());
    if name.is_empty() && set.standard.is_pdfx() {
        name = cmyk_profile;
    }
    let intent = (!name.is_empty() || !id.is_empty()).then(|| {
        let profile = cms::profile(name).and_then(|p| match p.kind {
            ProfileKind::Rgb => Some((p.name, 3)),
            ProfileKind::Cmyk => Some((p.name, 4)),
            ProfileKind::Gray => None,
        });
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
    pub(crate) cmyk: bool,
}

impl CmykPixels {
    /// Do the ink amounts stay ink amounts (of the destination's CMYK), not become RGB values?
    pub(crate) fn keeps_inks(&self) -> bool {
        self.cmyk
    }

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

/// Ink amounts separated again in the CMYK space of `cms`, from their appearance in it.
pub(crate) fn separated_again(cms: &Cms, intent: Intent) -> CmykPixels {
    let lut = CmykLut::build(|[c, m, y, k]| cms.lab_to_cmyk(cms.lab(&Color::Cmyk { c, m, y, k }), intent));
    CmykPixels { lut, cmyk: true }
}

/// The transform from the CMYK profile `icc` of an image to the CMYK space of `dest`, through
/// ProPhoto RGB with the settings of `source`; `None` when `icc` is the profile of the same press.
/// `cache` keeps transforms, failures and profiles that need no transform.
fn from_own_profile(
    cache: &ByProfile<OwnCmyk>,
    source: &Cms,
    dest: &Cms,
    icc: &[u8],
    intent: Intent,
) -> Result<Option<Arc<CmykPixels>>, &'static str> {
    let dest_icc = dest.cmyk_icc_bytes().map_err(|_| CMYK_PROFILE_UNUSED)?;
    if &*dest_icc == icc {
        return Ok(None);
    }
    let build = || {
        let from = source.with_cmyk_icc(icc).ok()?;
        let to = source.with_cmyk_icc(&dest_icc).ok()?;
        Some(Arc::new(CmykPixels { lut: from.cmyk_icc_lut(&to, intent)?, cmyk: true }))
    };
    // Each table uses about 1.3 MiB.
    let own = by_profile(cache, icc, || {
        if cms::same_cmyk_profile(icc, &dest_icc) { OwnCmyk::SamePress } else { build().map_or(OwnCmyk::Failed, OwnCmyk::Converted) }
    });
    match own {
        OwnCmyk::SamePress => Ok(None),
        OwnCmyk::Converted(pixels) => Ok(Some(pixels)),
        OwnCmyk::Failed => Err(CMYK_PROFILE_UNUSED),
    }
}

/// The ink amounts that a separations job or a PostScript file writes CMYK images in: those the
/// images hold, converted from another CMYK profile that an image carries, and without Preserve
/// CMYK Numbers separated again as a CMYK color is.
pub struct CmykImages {
    cms: Arc<Cms>,
    intent: Intent,
    /// Preserve CMYK Numbers is off.
    separate: bool,
    separated: OnceLock<CmykPixels>,
    own: ByProfile<OwnCmyk>,
}

impl CmykImages {
    /// Images printed in the CMYK space of `cms`, separated again when `separate` is true.
    pub fn new(cms: Arc<Cms>, intent: Intent, separate: bool) -> Self {
        Self { cms, intent, separate, separated: OnceLock::new(), own: Mutex::default() }
    }

    /// The inks that `blob` prints in, and the warning ([`CMYK_PROFILE_UNUSED`]) when it holds a
    /// profile that can't be used, which keeps its amounts. So does an image that holds the plates
    /// of its file. `None` for an image that holds no ink amounts or whose amounts can't be read
    /// ([`vectorcraft_doc::ImageBlob::try_cmyk`]), and for one with transparency; an error when
    /// there isn't enough memory for the amounts.
    pub fn read(&self, blob: &vectorcraft_doc::ImageBlob) -> Result<Option<(Inks, Option<&'static str>)>, TooLarge> {
        // A TIFF can name its alpha after other extra samples, which `is_cmyk` doesn't look at.
        if !blob.is_cmyk() {
            return Ok(None);
        }
        match vectorcraft_doc::cmyk::extra_samples_tiff_inks(&blob.bytes) {
            Ok(None) => {}
            // Its RGB pixels need the memory too.
            Err(TooLarge::MESSAGE) => return Err(TooLarge),
            Ok(Some(_)) | Err(_) => return Ok(None),
        }
        let Some(mut inks) = blob.try_cmyk()? else { return Ok(None) };
        let own = match crate::images::cmyk_icc(blob) {
            Some(icc) => from_own_profile(&self.own, &self.cms, &self.cms, &icc, self.intent),
            None if crate::images::declares_icc(blob) => Err(CMYK_PROFILE_UNUSED),
            None => Ok(None),
        };
        let pixels = match &own {
            Ok(Some(pixels)) => Some(&**pixels),
            Ok(None) if self.separate && !blob.is_separated() => Some(self.separated.get_or_init(|| separated_again(&self.cms, self.intent))),
            _ => None,
        };
        if let Some(pixels) = pixels {
            (inks.data, _) = pixels.convert(&inks.data);
        }
        Ok(Some((inks, own.err())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::images::CmykTag;

    #[test]
    fn cmyk_image_profile_cache_reuses_transforms_and_evicts_the_oldest_entry() {
        let mut settings = PdfSettings::default();
        settings.output.conversion = ColorConversion::PreserveNumbers;
        settings.output.destination = cms::FOGRA51_CMYK.into();
        let out = ColorOut::new(&Document::new_with_mode(10.0, 10.0, ColorMode::Cmyk), &settings).unwrap();
        let dest = out.dest.as_ref().unwrap();
        let profile = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        let first = out.profile_cmyk_pixels(dest, &profile).unwrap().unwrap();
        let failed = |i| assert!(matches!(out.profile_cmyk_pixels(dest, &[i]), Err(CMYK_PROFILE_UNUSED)));

        for i in 1..MAX_OWN_CMYK_TABLES {
            failed(i as u8);
        }
        failed(1); // A failed transform also refreshes its entry.
        let reused = out.profile_cmyk_pixels(dest, &profile).unwrap().unwrap();
        assert!(Arc::ptr_eq(&first, &reused));
        failed(0);
        {
            let cache = out.own_cmyk_pixels.lock().unwrap();
            let failure_key: [u8; 32] = Sha256::digest([1]).into();
            let evicted_key: [u8; 32] = Sha256::digest([2]).into();
            assert!(cache.iter().any(|(key, pixels)| *key == failure_key && matches!(pixels, OwnCmyk::Failed)));
            assert!(!cache.iter().any(|(key, _)| *key == evicted_key));
        }

        for i in 1..=MAX_OWN_CMYK_TABLES {
            failed(i as u8);
        }
        let rebuilt = out.profile_cmyk_pixels(dest, &profile).unwrap().unwrap();
        assert!(!Arc::ptr_eq(&first, &rebuilt));

        // The destination's press under other bytes: a result of its own, found again.
        let other = by_another_version(&cms::icc_bytes(cms::FOGRA51_CMYK).unwrap());
        let same_key: [u8; 32] = Sha256::digest(&other).into();
        for _ in 0..2 {
            assert!(matches!(out.profile_cmyk_pixels(dest, &other), Ok(None)));
            let cache = out.own_cmyk_pixels.lock().unwrap();
            let same: Vec<_> = cache.iter().filter(|(key, _)| *key == same_key).collect();
            assert!(matches!(same[..], [(_, OwnCmyk::SamePress)]));
        }
        // Found, not made again: later images take what the cache holds.
        out.own_cmyk_pixels.lock().unwrap().last_mut().unwrap().1 = OwnCmyk::Failed;
        assert!(matches!(out.profile_cmyk_pixels(dest, &other), Err(CMYK_PROFILE_UNUSED)));
    }

    /// Images that carry the output intent's press under other bytes compare it once.
    #[test]
    fn images_share_the_comparison_with_the_output_intents_press() {
        let mut settings = PdfSettings { standard: Standard::PdfX3, ..PdfSettings::default() };
        settings.output.output_intent = cms::FOGRA51_CMYK.into();
        let mut doc = Document::new_with_mode(10.0, 10.0, ColorMode::Cmyk);
        doc.color_profiles.cmyk = Some(cms::FOGRA51_CMYK.into());
        let out = ColorOut::new(&doc, &settings).unwrap();
        let other = by_another_version(&cms::icc_bytes(cms::FOGRA51_CMYK).unwrap());
        assert!(matches!(out.cmyk_tag(Some(&other)), CmykTag::Removed));
        let compared = std::mem::replace(&mut out.intent_press.lock().unwrap()[0].1, false);
        assert!(compared);
        // The next image takes what the cache holds.
        assert!(matches!(out.cmyk_tag(Some(&other)), CmykTag::Profile(_)));
        assert_eq!(out.intent_press.lock().unwrap().len(), 1);

        // A profile of another press is remembered as one too.
        let another = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        assert!(matches!(out.cmyk_tag(Some(&another)), CmykTag::Profile(_)));
        let compared = std::mem::replace(&mut out.intent_press.lock().unwrap()[1].1, true);
        assert!(!compared);
        assert!(matches!(out.cmyk_tag(Some(&another)), CmykTag::Removed));
        assert_eq!(out.intent_press.lock().unwrap().len(), 2);
    }

    fn by_another_version(icc: &[u8]) -> Vec<u8> {
        let mut icc = icc.to_vec();
        // The creator signature, in the header.
        icc[80] ^= 1;
        icc
    }
}
