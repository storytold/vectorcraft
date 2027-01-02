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
//! An image of gray samples and the plates of a DCS or spot PSD file stay as they are. The RGB numbers
//! of an image file without a profile that File › Place, Replace Image or a link brings in are read in
//! the document's RGB space under every policy ([`RasterImage::untagged`]), unless the file says in
//! another way which space they are in. So are those of the layers that File › Place reads from a PSD
//! or PSB file without a profile.
//!
//! A linked image has the colors an embedded one gets. When these differ from the ones the file's own
//! pixels show, its link says how to make them ([`ImagePolicies::link_pixels`]), and each read of the
//! file makes them again ([`linked_colors`]). Convert to Working Space leaves the pixels of the others
//! alone until they are embedded, because they show the colors of the file's profile already.
//!
//! The answer to the question File › Open asks about the profile an image file embeds, or doesn't
//! ([`ImageProfile`]), stands in for the policy of the image's colors ([`ImageAnswer`]).
//!
//! The solid color shapes of a PSD or PSB file's layers follow the policies too ([`shapes`]).

mod shapes;

use std::borrow::Borrow;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, Mutex};

use craft_geom::FillRule;
use image::DynamicImage;
use vectorcraft_color::Color;
use vectorcraft_color::cms::{self, Cms, CmykLut, ColorSettings, IccProfile, Intent, Policy, ProfileKind};
use vectorcraft_doc::cmyk::{jpeg_with_icc, jpeg_without_icc, untagged_cmyk_tiff, valid_icc};
use vectorcraft_doc::named_space::{NamedSpace, named_rgb_space};
use vectorcraft_doc::source::Source;
use vectorcraft_doc::{ColorMode, Document, ImageBlob, LinkedPixels, Node, NodeKind};

use super::load::{CLIP_KEYWORD, MAX_PNG_CLIP, RasterImage, as_png, image_clip, png_with_clip, stored};
use super::psdlayers::{ShapeColor, ShapeColors};
use super::psdread::{NOT_CMYK, NOT_RGB};
use super::{pcxread, psdread, pxrread, tgaread};
use crate::cancel;
use crate::cmd::Result;
use crate::cmd::colormgmt::{CMYK_BPC_WARNING, Grays, ProfileChoice, ProfileQuestion};

const UNUSABLE_CMYK_NOTE_PREFIX: &str = "the CMYK profile the image embeds can't be used (";

/// Suppress the unusable CMYK policy note when the PSD reader already warned about the profile.
pub(crate) fn keep_policy_note(note: &str, warnings: &[String]) -> bool {
    !note.starts_with(UNUSABLE_CMYK_NOTE_PREFIX) || !warnings.iter().any(|warning| warning.contains(psdread::CMYK_PROFILE_NOTE_PREFIX))
}

/// The note for an image that keeps its colors because the `space` profile it embeds can't be used, and `why`.
fn unusable_note(space: &str, why: &str) -> String {
    if space == "CMYK" {
        format!("{UNUSABLE_CMYK_NOTE_PREFIX}{why}), so its colors were not converted")
    } else {
        format!("the RGB profile the image embeds can't be used ({why}), so its colors were not converted")
    }
}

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

/// What a raster image file says about the profile of its image's colors, for the question File ›
/// Open asks ([`ProfileQuestion`]).
pub(crate) enum ImageProfile {
    /// There is nothing to ask. These are VectorCraft's own rules: an image of gray samples, or a
    /// BMP or PCX one whose palette holds only grays, has no gray working space to compare with, and
    /// an image that was, or may have been, read into other colors than its file stores, or without
    /// the profile its file has, says nothing about that file. An image whose file says without a
    /// profile that its numbers are sRGB lacks none, and neither do layers whose colors all became
    /// sRGB as they were read ([`takes_rgb_profile`]).
    Unasked,
    /// The image has colors of this model and no profile that can be used for them.
    Missing(ColorMode),
    /// The image embeds this profile: its bytes, and as it was read.
    Embedded { model: ColorMode, icc: Vec<u8>, own: Arc<IccProfile> },
}

impl ImageProfile {
    /// That of the images of `d`, the document that `file`, a raster image file of format `format`,
    /// was read into, and of its solid color `shapes`: those of a layered file share one profile, and
    /// any with inks make it a CMYK one. `None` for a file without either. `stores_rgb` is what the
    /// reader of the file says ([`super::Reading::stores_rgb`]). Decodes no pixels. Without
    /// `stores_rgb`, a file on disk is one of a format whose first bytes tell about its colors, of
    /// which this reads the parts that do, or whose image was read from the whole file.
    pub(super) fn of(d: &Document, shapes: &ShapeColors, format: &str, source: Source<'_>, stores_rgb: Option<bool>) -> Result<Option<Self>> {
        let shape = shapes.fills.values().next();
        if d.images.is_empty() && shape.is_none() {
            return Ok(None);
        }
        let blobs = || d.images.values().filter(|blob| !blob.is_separated());
        let inked_shape = matches!(shape, Some(ShapeColor::Cmyk(_)));
        let mut cmyk = blobs().filter(|blob| blob.is_cmyk()).peekable();
        if cmyk.peek().is_some() || inked_shape {
            let of_shape = (inked_shape && !shapes.icc.is_empty()).then(|| shapes.icc.clone());
            let embedded = cmyk.filter_map(ImageBlob::cmyk_icc_profile).chain(of_shape).find_map(|icc| {
                // An image shows its inks through the profile, which takes a transform to its inks too.
                let used = |own: &IccProfile| converts(own) && own.usable();
                let own = IccProfile::from_bytes(None, &icc).ok().filter(used)?;
                Some(Self::Embedded { model: ColorMode::Cmyk, icc, own: Arc::new(own) })
            });
            return Ok(Some(embedded.unwrap_or(Self::Missing(ColorMode::Cmyk))));
        }
        let of_shape = shape.map(|_| shapes.icc.clone());
        let mut rgb = blobs().filter_map(|blob| rgb_icc(&blob.bytes)).chain(of_shape).peekable();
        if rgb.peek().is_none() {
            return Ok(Some(Self::Unasked));
        }
        let embedded = rgb.find_map(|icc| {
            let own = usable_rgb(&icc).ok().filter(converts)?;
            Some(Self::Embedded { model: ColorMode::Rgb, icc, own: Arc::new(own) })
        });
        if embedded.is_some() {
            return Ok(embedded);
        }
        // Numbers in another space that the file names show as sRGB, so the image can be given its profile.
        let missing =
            takes_rgb_profile(d, shapes) && named_color_space(source)? != Some(NamedSpace::Srgb) && stores_untagged_rgb(format, source, stores_rgb)?;
        Ok(Some(if missing { Self::Missing(ColorMode::Rgb) } else { Self::Unasked }))
    }

    /// The question about it under the working settings `working` (whether or not they ask it): none
    /// when the image embeds the working space of its model.
    pub(super) fn question(&self, working: &Cms) -> Option<ProfileQuestion> {
        match self {
            Self::Unasked => None,
            Self::Missing(model) => Some(ProfileQuestion::about(*model, None, working.settings())),
            Self::Embedded { model, icc, own } => {
                let same = match model {
                    ColorMode::Rgb => is_rgb_space(working, own, icc),
                    ColorMode::Cmyk => is_cmyk_space(working, icc),
                };
                (!same).then(|| ProfileQuestion::about(*model, Some(own.name.as_str()), working.settings()))
            }
        }
    }
}

/// Whether `d` has an image, other than those of opacity masks, or one of the solid color `shapes` a
/// color, that an RGB profile can be assigned to: an image that names sRGB as its space and a shape
/// without numbers of the file's take none.
fn takes_rgb_profile(d: &Document, shapes: &ShapeColors) -> bool {
    let mut takes = shapes.fills.values().any(|color| matches!(color, ShapeColor::Rgb { numbers: Some(_), .. }));
    for layer in &d.layers {
        layer.walk(&mut |n| {
            if !takes && let NodeKind::Image(im) = &n.kind {
                takes = d.images.get(&im.key).is_some_and(|blob| named_rgb_space(&blob.bytes) != Some(NamedSpace::Srgb));
            }
        });
    }
    takes
}

/// Whether an image without a profile that was read from `source`, a file of format `format`, has the
/// RGB numbers the file stores, and the file doesn't say that they have a profile. `stores_rgb` is what
/// the reader of the file says ([`super::Reading::stores_rgb`]).
fn stores_untagged_rgb(format: &str, source: Source<'_>, stores_rgb: Option<bool>) -> Result<bool> {
    let file = source.head();
    Ok(match format {
        _ if let Some(stores_rgb) = stores_rgb => stores_rgb,
        // An image without a profile from these readers may have been converted to sRGB from the
        // colors its file stores.
        "heif" | "avif" | "jpeg2000" | "jxl" => false,
        // Grays that are read as RGB, and a BMP's profile, which its reader leaves out. Only in a BMP or PCX
        // file does a palette of grays make a gray image; the palette of any other file counts as RGB.
        "bmp" => !bmp_names_profile(file) && !bmp_is_gray(file).unwrap_or(false),
        "pcx" => !pcxread::is_gray(source)?,
        "pxr" => !pxrread::is_gray(file),
        "tga" => !tgaread::is_gray(file),
        _ => true,
    })
}

/// Set [`RasterImage::untagged`] of `img`, which was read from `source`, a file of format `format`,
/// with what its reader says in `stores_rgb`. An image whose file names the space of its numbers is not
/// untagged.
pub(crate) fn note_untagged(img: &mut RasterImage, format: &str, source: Source<'_>, stores_rgb: Option<bool>) -> Result<()> {
    let blob = &img.blob;
    let no_profile = || rgb_icc(&blob.bytes).is_some_and(|icc| !usable_rgb(&icc).is_ok_and(|own| converts(&own)));
    img.untagged = !blob.is_cmyk()
        && !blob.is_separated()
        && no_profile()
        && named_color_space(source)?.is_none()
        && stores_untagged_rgb(format, source, stores_rgb)?;
    Ok(())
}

/// The space that the PNG, JPEG, WebP or BMP file `source` names for its RGB numbers without an ICC
/// profile: a BMP in its header, the others as [`named_rgb_space`] says. `None` for a TIFF file, whose
/// reader looks for it ([`super::tiffread::untagged_rgb`]).
fn named_color_space(source: Source<'_>) -> Result<Option<NamedSpace>> {
    use craft_image_codecs::Format;
    let head = source.head();
    if head.starts_with(b"BM") {
        return Ok(bmp_rgb_space(head));
    }
    // A file of these formats on disk is in memory already: its image was read from all of it.
    let held = matches!(craft_image_codecs::detect(head), Some(Format::Png | Format::Jpeg | Format::WebP));
    Ok(if held { named_rgb_space(source.whole()?.head()) } else { None })
}

/// What the answer to the [`ProfileQuestion`] about an image file does with its image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageAnswer {
    /// The images of this model come in by this policy.
    Treat(ColorMode, Policy),
    /// The RGB images without a profile have their numbers read in the profile the document was
    /// assigned. (The inks of an image without a profile always show through the document's.)
    AssignRgb,
}

impl ImageAnswer {
    /// `None` when `choice` leaves the image to the policies, or doesn't answer `question`.
    pub(super) fn of(question: Option<&ProfileQuestion>, choice: Option<&ProfileChoice>) -> Option<Self> {
        let (question, choice) = (question?, choice?);
        if question.issue != choice.issue() {
            return None;
        }
        match choice {
            ProfileChoice::AssignWorking | ProfileChoice::Assign(_) => (question.model == ColorMode::Rgb).then_some(Self::AssignRgb),
            _ => choice.policy().map(|policy| Self::Treat(question.model, policy)),
        }
    }
}

/// The color policies in force and the color settings of the document that takes images in.
pub struct ImagePolicies {
    cms: Arc<Cms>,
    rgb: Policy,
    cmyk: Policy,
    /// The color mode of that document.
    mode: ColorMode,
    /// The answer that took the place of a policy, for the one file it was given for.
    answer: Option<ImageAnswer>,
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
    /// The image has no profile that can be used, and its RGB numbers stay with the document's
    /// assigned one: why the profile it embeds can't be used, when the policy asks to convert from it.
    AssignRgb(Option<String>),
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
pub(super) const DOCUMENT_PROFILE: &str = "document's CMYK profile";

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

/// Set the images of `d`, a document that opens, for which `own` holds to show their inks through the
/// CMYK profile their file embeds ([`vectorcraft_doc::NodeExtras::embedded_profile`]) → the notes of
/// [`shown_through_own_profile`] for the profiles that can't convert.
pub(super) fn show_opened_through_own_profile(d: &mut Document, own: impl Fn(&String, &ImageBlob) -> bool) -> Vec<String> {
    let other = if d.color_profiles.cmyk.is_some() { DOCUMENT_PROFILE } else { "working CMYK profile" };
    let (keys, notes) = shown_through_own_profile(other, d.images.iter().filter(|(key, blob)| own(key, blob)));
    if !keys.is_empty() {
        d.edit_nodes_where(|n| matches!(&n.kind, NodeKind::Image(im) if keys.contains(&im.key)), |n| n.extras_mut().embedded_profile = true);
    }
    notes
}

/// The note for image `img`, which an RGB document is to show through the CMYK profile its file
/// embeds, when that profile can't convert and the inks show through the document's instead.
pub(crate) fn unusable_profile_note(img: &RasterImage) -> Option<String> {
    shown_through_own_profile(DOCUMENT_PROFILE, [(&img.key, &img.blob)]).1.into_iter().next()
}

/// Set whether the inks of `img` show through the CMYK profile its file embeds: with `own`, when that
/// profile can convert → the note for one that can't.
fn show_through(img: &mut RasterImage, own: bool) -> Option<String> {
    let blobs = own.then_some((&img.key, &img.blob));
    let (own, notes) = shown_through_own_profile(DOCUMENT_PROFILE, blobs);
    img.embedded_profile = Some(!own.is_empty());
    notes.into_iter().next()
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
        Self { cms, rgb: working.rgb_policy, cmyk: working.cmyk_policy, mode, answer: None, cmyk_table: Mutex::default() }
    }

    /// These policies for a document that opens in color mode `mode`, which it may not be converted
    /// to yet.
    pub(super) fn opening_in(mut self, mode: ColorMode) -> Self {
        self.mode = mode;
        self
    }

    /// These policies with `answer` in the place of the one it is about.
    pub(super) fn answered(mut self, answer: Option<ImageAnswer>) -> Self {
        match answer {
            Some(ImageAnswer::Treat(ColorMode::Rgb, policy)) => self.rgb = policy,
            Some(ImageAnswer::Treat(ColorMode::Cmyk, policy)) => self.cmyk = policy,
            Some(ImageAnswer::AssignRgb) | None => {}
        }
        self.answer = answer;
        self
    }

    /// The answer these policies were given ([`Self::answered`]).
    pub(super) fn answer(&self) -> Option<ImageAnswer> {
        self.answer
    }

    /// Whether CMYK images keep the profiles they embed, the answer counted.
    pub(super) fn keeps_cmyk_profiles(&self) -> bool {
        self.cmyk == Policy::PreserveEmbedded
    }

    /// Whether a CMYK image shows its inks through the profile it embeds: it keeps that profile and
    /// the document is RGB. A CMYK document shows them through its own.
    pub(crate) fn own_profiles(&self) -> bool {
        self.keeps_cmyk_profiles() && self.mode != ColorMode::Cmyk
    }

    /// Whether a linked CMYK image shows its inks through the profile it embeds. Convert to Working
    /// Space keeps the colors that profile gives them, and in an RGB document a linked image keeps its
    /// file's inks, so under that policy an RGB document shows them through the profile too.
    pub(crate) fn linked_own_profiles(&self) -> bool {
        self.own_profiles() || (self.cmyk == Policy::Convert && self.mode != ColorMode::Cmyk)
    }

    /// The color settings of the document that takes the images in.
    pub(crate) fn color_settings(&self) -> &Arc<Cms> {
        &self.cms
    }

    /// Whether the answer, not Color Settings, decides about RGB images, or CMYK ones with `cmyk`.
    pub(super) fn chosen(&self, cmyk: bool) -> bool {
        let model = if cmyk { ColorMode::Cmyk } else { ColorMode::Rgb };
        matches!(self.answer, Some(ImageAnswer::Treat(about, _)) if about == model)
    }

    /// Whether RGB images without a profile are written again with the document's. Pixels without
    /// one are sRGB already.
    fn assigns_rgb(&self) -> bool {
        self.answer == Some(ImageAnswer::AssignRgb) && !self.cms.rgb_is_srgb()
    }

    /// Whether every image comes in as its file has it.
    pub(crate) fn keep_all(&self) -> bool {
        self.rgb == Policy::PreserveEmbedded && self.cmyk == Policy::PreserveEmbedded && !self.assigns_rgb()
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
        if self.rgb == Policy::PreserveEmbedded && !self.assigns_rgb() {
            return Plan::Keep;
        }
        rgb_icc(&blob.bytes).map_or(Plan::Keep, |icc| self.plan_rgb(&icc))
    }

    /// What the policies do with RGB numbers in the profile `icc`, empty for none.
    fn plan_rgb(&self, icc: &[u8]) -> Plan {
        let assigns = self.assigns_rgb();
        if icc.is_empty() {
            return if assigns { Plan::AssignRgb(None) } else { Plan::Keep };
        }
        match usable_rgb(icc) {
            Ok(own) if assigns && !converts(&own) => Plan::AssignRgb((self.rgb == Policy::Convert).then(|| NO_TRANSFORM.to_owned())),
            Ok(_) if self.rgb == Policy::PreserveEmbedded => Plan::Keep,
            Ok(own) => {
                if is_rgb_space(&self.cms, &own, icc) {
                    Plan::Keep
                } else if self.rgb == Policy::Convert {
                    Plan::ConvertRgb(Arc::new(own))
                } else {
                    Plan::RgbNumbers
                }
            }
            Err(why) if assigns => Plan::AssignRgb((self.rgb == Policy::Convert).then_some(why)),
            Err(why) if self.rgb == Policy::Convert => Plan::Unusable("RGB", why),
            // The image shows as one without a profile does.
            Err(_) => Plan::Keep,
        }
    }

    /// [`Self::plan`] for `img`, whose file can store RGB numbers without a profile
    /// ([`RasterImage::untagged`]): they are read in the document's RGB space.
    fn plan_of(&self, img: &RasterImage) -> Plan {
        let plan = self.plan(&img.blob);
        if !img.untagged || self.cms.rgb_is_srgb() {
            return plan;
        }
        match plan {
            Plan::Keep => Plan::AssignRgb(None),
            Plan::Unusable("RGB", why) => Plan::AssignRgb(Some(why)),
            plan => plan,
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
        self.plan_inks(icc)
    }

    /// What the policies do with ink amounts in the CMYK profile `icc`, empty for none.
    fn plan_inks(&self, icc: Vec<u8>) -> Plan {
        if icc.is_empty() || self.cmyk == Policy::PreserveEmbedded || is_cmyk_space(&self.cms, &icc) {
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
    /// profile can convert, else through the document's → the note for a profile that can't. An image
    /// that Convert to Working Space could not convert, which still has the profile, shows them
    /// through it too.
    fn choose_shown_profile(&self, img: &mut RasterImage) -> Option<String> {
        let own = self.shows_embedded_through_own(&img.blob);
        show_through(img, own)
    }

    /// Whether the image of `blob`, as these policies took it in embedded, shows its inks through the
    /// CMYK profile it has, if that profile can convert ([`Self::choose_shown_profile`]).
    fn shows_embedded_through_own(&self, blob: &ImageBlob) -> bool {
        self.own_profiles() || self.unconverted(blob)
    }

    /// Whether `blob`, an image these policies took in embedded for an RGB document, has the CMYK profile
    /// that Convert to Working Space converts from: it could not be converted.
    fn unconverted(&self, blob: &ImageBlob) -> bool {
        self.linked_own_profiles() && blob.is_cmyk() && matches!(self.plan(blob), Plan::ConvertCmyk(..))
    }

    /// [`Self::choose_shown_profile`] for `img` as a linked image, with the pixels of its file: its
    /// inks also show through the profile its file embeds under Convert to Working Space
    /// ([`Self::linked_own_profiles`]). That policy leaves an image of printing plates as it is.
    pub(crate) fn choose_linked_profile(&self, img: &mut RasterImage) -> Option<String> {
        let own = self.linked_own_profiles() && (self.keeps_cmyk_profiles() || !img.blob.is_separated());
        show_through(img, own)
    }

    /// How linked image `img`, as its file has it, makes its colors when a document takes it in by these
    /// policies: what its link says from then on. It is the same whatever profile the file embeds now,
    /// because each read makes the colors again and the file can have another one by then.
    pub(crate) fn link_pixels(&self, img: &RasterImage) -> LinkedPixels {
        let settings = self.cms.settings();
        let name = |profile: &str| cms::canonical_name(profile).to_owned();
        if img.blob.is_separated() {
            LinkedPixels::File
        } else if img.blob.is_cmyk() {
            if self.cmyk == Policy::Convert && self.mode == ColorMode::Cmyk {
                LinkedPixels::Converted { cmyk: name(&settings.cmyk), intent: settings.intent, bpc: settings.bpc }
            } else {
                LinkedPixels::File
            }
        } else if self.rgb == Policy::Off {
            LinkedPixels::Numbers { rgb: name(&settings.rgb) }
        } else if self.cms.rgb_is_srgb() {
            LinkedPixels::File
        } else {
            LinkedPixels::Untagged { rgb: name(&settings.rgb) }
        }
    }

    /// [`Self::choose_shown_profile`] for the image objects in `nodes`, opacity masks included, with
    /// the pixels `blobs` holds → its notes, each once.
    pub(crate) fn show_profiles(&self, nodes: &mut [Node], blobs: &BTreeMap<String, ImageBlob>) -> Vec<String> {
        let blobs = blobs.iter().filter(|(_, blob)| self.shows_embedded_through_own(blob));
        let (own, notes) = shown_through_own_profile(DOCUMENT_PROFILE, blobs);
        for n in nodes {
            vectorcraft_engine_art::each_mut(n, &mut |n| {
                if let NodeKind::Image(im) = &n.kind {
                    let own = own.contains(&im.key);
                    set_shown_profile(n, own);
                }
            });
        }
        // An image that could not be converted has the note of [`Self::images_of`] that says why.
        if self.own_profiles() { notes } else { vec![] }
    }

    /// `img` with its pixels and profile as the policies take them, and the note
    /// [`Self::embedded`] gives for them.
    fn recolored(&self, img: RasterImage) -> Result<(RasterImage, Option<String>)> {
        let mut bpc_skipped = false;
        let (space, made) = match self.plan_of(&img) {
            Plan::Keep => {
                let note = self.spot_profile_note(&img.blob).or_else(|| self.left_out_note(img.icc_left_out, img.blob.is_cmyk()));
                return Ok((img, note));
            }
            Plan::Unusable(space, why) => return Ok((img, Some(unusable_note(space, &why)))),
            Plan::AssignRgb(why) => {
                let made = self.with_rgb_numbers(&img);
                cancel::check()?;
                let left_out = self.left_out_note(img.icc_left_out, false);
                return Ok(match made {
                    Ok(made) => (RasterImage { note: img.note, gray: img.gray, ..made }, why.map(|why| unusable_note("RGB", &why)).or(left_out)),
                    Err(why) if self.assigns_rgb() => (img, Some(format!("the image was not given the assigned profile: {why}"))),
                    Err(why) => (img, Some(format!("the image was not given the document's RGB profile: {why}"))),
                });
            }
            Plan::RgbNumbers => ("RGB", self.with_rgb_numbers(&img)),
            Plan::CmykNumbers => ("CMYK", without_cmyk_icc(&img)),
            Plan::ConvertRgb(own) => ("RGB", self.converted_rgb(&img, &own)),
            Plan::ConvertCmyk(own, icc) => ("CMYK", self.converted_cmyk(&img, &own, &icc, &mut bpc_skipped)),
        };
        // A cancel stops a conversion part way.
        cancel::check()?;
        Ok(match made {
            Ok(made) => (RasterImage { note: img.note, gray: img.gray, ..made }, bpc_skipped.then(|| CMYK_BPC_WARNING.to_owned())),
            Err(why) => (img, Some(self.unchanged_note(space, why))),
        })
    }

    /// The note for an image that keeps its `space` colors ("RGB", "CMYK") though a policy or an answer
    /// asks for others, and `why`.
    fn unchanged_note(&self, space: &str, why: &str) -> String {
        let what = if self.chosen(space == "CMYK") {
            "the choice made when the file was opened".to_owned()
        } else {
            format!("Color Settings' {space} policy")
        };
        format!("{what} did not change the image: {why}")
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
    /// Those of opacity masks hold amounts of coverage, so they are not given a profile that was
    /// assigned. With `untagged_rgb`, the RGB pixels without a profile, except those of opacity masks,
    /// are read in the document's RGB space ([`RasterImage::untagged`]). Neither changes an image that
    /// names sRGB as its space, whose colors the reader of a file without a profile converted.
    pub(crate) fn images_of<'a, N: Borrow<Node> + 'a>(
        &self,
        nodes: impl IntoIterator<Item = &'a N>,
        blobs: &BTreeMap<String, ImageBlob>,
        untagged_rgb: bool,
    ) -> Result<(BTreeMap<String, RasterImage>, Vec<String>)> {
        let mut images = vec![];
        let assigns = untagged_rgb || self.assigns_rgb();
        let mut found = |n: &'a Node| {
            if let NodeKind::Image(im) = &n.kind {
                images.push(im);
            }
        };
        for n in nodes {
            let n: &'a Node = n.borrow();
            if assigns { n.walk(&mut found) } else { vectorcraft_doc::swatches::walk_with_masks(n, &mut found) }
        }
        let (mut made, mut notes) = (BTreeMap::new(), vec![]);
        for im in images {
            let Some(blob) = blobs.get(&im.key).filter(|_| !made.contains_key(&im.key)) else { continue };
            if assigns && named_rgb_space(&blob.bytes) == Some(NamedSpace::Srgb) {
                continue;
            }
            let (key, blob, ppi) = (im.key.clone(), blob.clone(), super::ppi::resolution(&blob.bytes));
            let clip = image_clip(&blob).map(|path| (path, FillRule::EvenOdd));
            let untagged = untagged_rgb && rgb_icc(&blob.bytes).is_some_and(|icc| icc.is_empty());
            let img = RasterImage {
                key,
                blob,
                width: im.width,
                height: im.height,
                ppi,
                clip,
                note: None,
                icc_left_out: false,
                untagged,
                embedded_profile: None,
                gray: false,
                spot_swatches: false,
            };
            let (img, note) = self.recolored(img)?;
            notes.extend(note.filter(|note| !notes.contains(note)));
            made.insert(im.key.clone(), img);
        }
        made.retain(|key, img| *key != img.key);
        Ok((made, notes))
    }

    /// What became of the RGB and of the CMYK colors of a file that opens: a note for each of the two
    /// that `changed` holds for (CMYK with `true`).
    fn changed_notes(&self, changed: impl Fn(bool) -> bool) -> Vec<String> {
        let mut notes = vec![];
        for (space, policy, to, cmyk) in [("RGB", self.rgb, &self.cms.settings().rgb, false), ("CMYK", self.cmyk, &self.cms.settings().cmyk, true)] {
            // An assigned profile has its note from the document it was assigned to.
            if (!cmyk && self.assigns_rgb()) || !changed(cmyk) {
                continue;
            }
            notes.push(if policy == Policy::Convert {
                let to = cms::canonical_name(to);
                format!("the {space} colors were converted from the profile the file embeds into the profile “{to}”")
            } else if self.chosen(cmyk) {
                format!("the {space} profile the file embeds was discarded, as chosen when it was opened")
            } else {
                format!("the {space} profile the file embeds was not used: Color Settings' {space} policy is {}", policy.label())
            });
        }
        notes
    }

    /// Take in the images of `d`, the document a raster image file opens as (`icc_left_out`:
    /// [`RasterImage::icc_left_out`] of the file's image), and the paths of its solid color `shapes`
    /// ([`Self::color_shapes`], with `grays`) → what became of their colors and what the policies warn
    /// of, and whether a policy changed an image or a shape. An image that could not be converted shows
    /// its inks through its own profile. An error, with `d` as it was, when the work is canceled.
    pub(super) fn open(&self, d: &mut Document, icc_left_out: bool, shapes: &ShapeColors, grays: Grays) -> Result<(Vec<String>, bool)> {
        let mut shapes = self.shapes_of(shapes, false)?;
        if self.keep_all() {
            self.color_shapes(d, &mut shapes, grays);
            return Ok((vec![], false));
        }
        let (made, warned) = self.images_of(&d.layers, &d.images, false)?;
        self.color_shapes(d, &mut shapes, grays);
        let shape_changed = |cmyk| shapes.changed.is_some_and(|mode| (mode == ColorMode::Cmyk) == cmyk);
        let mut notes = self.changed_notes(|cmyk| shape_changed(cmyk) || made.values().any(|img| img.blob.is_cmyk() == cmyk));
        notes.extend(warned);
        notes.extend(shapes.note.take().filter(|note| !notes.contains(note)));
        // The file has one image.
        notes.extend(self.left_out_note(icc_left_out, d.images.values().any(ImageBlob::is_cmyk)));
        // Each of these images has the note that says why it was not converted.
        let _repeated = show_opened_through_own_profile(d, |key, blob| !made.contains_key(key) && self.unconverted(blob));
        if made.is_empty() {
            return Ok((notes, shapes.changed.is_some()));
        }
        let changed = |n: &Node| matches!(&n.kind, NodeKind::Image(im) if made.contains_key(&im.key));
        let show_made = |n: &mut Node| {
            if let NodeKind::Image(im) = &mut n.kind
                && let Some(img) = made.get(&im.key)
            {
                im.key.clone_from(&img.key);
            }
        };
        if self.assigns_rgb() {
            // An opacity mask whose image has the pixels of a layer's shares its blob, and keeps it.
            for n in &mut d.layers {
                edit_outside_masks(n, &changed, &show_made);
            }
        } else {
            d.edit_nodes_where(changed, show_made);
        }
        retain_layer_images(&d.layers, &mut d.images, &made);
        d.images.extend(made.into_values().map(|img| (img.key, img.blob)));
        Ok((notes, true))
    }

    /// Can an image come in otherwise by these policies than by `other`? The profiles count, not
    /// only their names: a profile file loaded again can hold another profile under the same name.
    pub(crate) fn differ_from(&self, other: &Self) -> bool {
        if self.linked_own_profiles() != other.linked_own_profiles() {
            return true;
        }
        if self.keep_all() && other.keep_all() {
            return false;
        }
        !self.same_settings(other)
    }

    /// Are the RGB numbers of an image without a profile read in the same profile by these policies as by
    /// `other`?
    pub(crate) fn same_rgb_space(&self, other: &Self) -> bool {
        self.cms.same_source_profile(&other.cms, ProfileKind::Rgb)
    }

    /// Are these the policies, the color settings and the color mode of `other`? Then a file is read the
    /// same way for both, also one whose inks become RGB.
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        self.mode == other.mode && self.same_settings(other)
    }

    fn same_settings(&self, other: &Self) -> bool {
        let settings = |p: &Self| ColorSettings { rgb_policy: p.rgb, cmyk_policy: p.cmyk, ..p.cms.settings().clone() };
        let same_profile = |kind| self.cms.same_source_profile(&other.cms, kind);
        settings(self) == settings(other) && same_profile(ProfileKind::Rgb) && same_profile(ProfileKind::Cmyk)
    }

    /// The 8-bit RGB `colors` picked from the pixels of `blob`, as [`Self::embedded`] converts those
    /// pixels. `None` when it does not change their numbers.
    pub(crate) fn picked_colors(&self, blob: &ImageBlob, colors: &[[u8; 3]]) -> Option<Vec<[u8; 3]>> {
        let Plan::ConvertRgb(own) = self.plan(blob) else { return None };
        let mut colors = colors.to_vec();
        self.convert(colors.as_flattened_mut(), 3, &own, from8, to8)?;
        Some(colors)
    }

    /// Rewriting a separated image as an ordinary CMYK TIFF would discard its named plates.
    /// Keep their source profile and say when the policy would have changed it.
    fn spot_profile_note(&self, blob: &ImageBlob) -> Option<String> {
        if self.cmyk == Policy::PreserveEmbedded || !blob.is_psd_separated() {
            return None;
        }
        let icc = blob.cmyk_icc_profile()?;
        if is_cmyk_space(&self.cms, &icc) {
            return None;
        }
        Some(format!("the PSD keeps its embedded CMYK profile with its spot plates despite the CMYK policy ({})", self.cmyk.label()))
    }

    /// The note for a linked image whose pixels change when the policies apply to it embedded. One that
    /// has the colors of an embedded one already has none: a CMYK image under a policy that keeps the
    /// ink amounts, which shows them through the document's profile, and an image whose link makes its
    /// colors ([`Self::link_pixels`]).
    pub(crate) fn linked_note(&self, blob: &ImageBlob) -> Option<String> {
        let (space, policy) = match self.plan(blob) {
            Plan::Keep => return self.spot_profile_note(blob),
            Plan::Unusable(..) | Plan::CmykNumbers | Plan::RgbNumbers | Plan::AssignRgb(_) => return None,
            Plan::ConvertCmyk(..) if self.mode == ColorMode::Cmyk => return None,
            Plan::ConvertRgb(_) => ("RGB", self.rgb),
            Plan::ConvertCmyk(..) => ("CMYK", self.cmyk),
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

/// The note for a linked image whose recorded intent and black-point compensation could not be used.
fn other_intent_note() -> String {
    "the linked image was converted with the rendering intent and black-point compensation of the document's color settings: its own could not be used".into()
}

/// The note for a linked image that keeps its file's colors because those of its link could not be made, and `why`.
fn file_colors_note(why: &str) -> String {
    format!("the linked image keeps its file's colors: {why}")
}

/// `cms` with the rendering intent `intent` and black-point compensation `bpc`. `cms` itself when it
/// has them already, or when its profiles can't be loaded again.
fn converting(cms: Arc<Cms>, intent: Intent, bpc: bool) -> Arc<Cms> {
    let settings = cms.settings();
    if (settings.intent, settings.bpc) == (intent, bpc) {
        return cms;
    }
    Cms::new(&ColorSettings { intent, bpc, ..settings.clone() }).map_or(cms, Arc::new)
}

/// The note for `img`, a linked image that has a profile or lacks the one its numbers need, when `cms`
/// has the working space in the place of the profile that `pixels` names, which is not loaded.
fn unloaded_profile_note(cms: &Cms, pixels: &LinkedPixels, img: &RasterImage) -> Option<String> {
    let (space, used) = match pixels {
        LinkedPixels::Converted { .. } => ("CMYK", &cms.settings().cmyk),
        _ => ("RGB", &cms.settings().rgb),
    };
    let named = cms::canonical_name(pixels.profile()?);
    if cms::canonical_name(used) == named {
        return None;
    }
    let takes = if img.blob.is_cmyk() {
        img.blob.cmyk_icc_profile().is_some()
    } else {
        img.untagged || rgb_icc(&img.blob.bytes).is_some_and(|icc| !icc.is_empty())
    };
    takes.then(|| format!("the {space} profile “{named}” of the linked image is not loaded: its colors were made with the working {space} space"))
}

/// `img`, the image of a linked file as the file has it, with the colors that `pixels`, what its link
/// says, makes from it → a note when they could not be made, so that the image has its file's pixels,
/// when the profile the link names is not loaded, or when its inks converted without the rendering
/// intent or black-point compensation the link asks for. An error when the work is canceled.
pub(crate) fn linked_colors(img: RasterImage, pixels: &LinkedPixels) -> Result<(RasterImage, Option<String>)> {
    let as_file = |img: RasterImage| RasterImage { untagged: false, ..img };
    let cmyk = img.blob.is_cmyk();
    let cms = match pixels {
        LinkedPixels::Untagged { rgb } if img.untagged && !cmyk => cms::for_document(Some(rgb), None),
        LinkedPixels::Numbers { rgb } if !cmyk => cms::for_document(Some(rgb), None),
        LinkedPixels::Converted { cmyk: to, intent, bpc } if cmyk => converting(cms::for_document(None, Some(to)), *intent, *bpc),
        _ => return Ok((as_file(img), None)),
    };
    let unloaded = unloaded_profile_note(&cms, pixels, &img);
    let used = (cms.settings().intent, cms.settings().bpc);
    let other_intent = matches!(pixels, LinkedPixels::Converted { intent, bpc, .. } if used != (*intent, *bpc));
    let policies = ImagePolicies { rgb: Policy::Off, cmyk: Policy::Convert, ..ImagePolicies::with(cms) };
    let mut bpc_skipped = false;
    let made = match policies.plan_of(&img) {
        Plan::RgbNumbers | Plan::AssignRgb(_) => policies.with_rgb_numbers(&img),
        Plan::ConvertCmyk(own, icc) => policies.converted_cmyk(&img, &own, &icc, &mut bpc_skipped),
        Plan::Unusable("CMYK", why) => return Ok((as_file(img), Some(unusable_note("CMYK", &why)))),
        _ => return Ok((as_file(img), unloaded)),
    };
    cancel::check()?;
    Ok(match made {
        Ok(made) => {
            let made = RasterImage { note: img.note, gray: img.gray, embedded_profile: img.embedded_profile, ..made };
            let note = unloaded.or_else(|| other_intent.then(other_intent_note));
            (made, note.or_else(|| bpc_skipped.then(|| CMYK_BPC_WARNING.to_owned())))
        }
        Err(why) => (as_file(img), Some(file_colors_note(why))),
    })
}

/// Remove replaced images that the layers and their opacity masks no longer use.
pub(crate) fn retain_layer_images<'a, N: Borrow<Node> + 'a>(
    nodes: impl IntoIterator<Item = &'a N>,
    blobs: &mut BTreeMap<String, ImageBlob>,
    made: &BTreeMap<String, RasterImage>,
) {
    let mut shown = HashSet::new();
    for n in nodes {
        vectorcraft_doc::swatches::walk_with_masks(n.borrow(), &mut |n| {
            if let NodeKind::Image(im) = &n.kind {
                shown.insert(im.key.as_str());
            }
        });
    }
    blobs.retain(|key, _| !made.contains_key(key) || shown.contains(key.as_str()));
}

/// Change with `f` the nodes of `n`'s tree for which `wants` holds, except those of opacity masks.
/// Copies out of the shared art only the branches that hold one.
pub(crate) fn edit_outside_masks(n: &mut Arc<Node>, wants: &impl Fn(&Node) -> bool, f: &impl Fn(&mut Node)) {
    let mut any = false;
    n.walk(&mut |c| any |= wants(c));
    if !any {
        return;
    }
    let node = Arc::make_mut(n);
    if wants(node) {
        f(node);
    }
    for c in node.children_mut().into_iter().flatten() {
        edit_outside_masks(c, wants, f);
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

/// The RGB profile `icc`, or why it can't be used.
fn usable_rgb(icc: &[u8]) -> std::result::Result<IccProfile, String> {
    if !valid_icc(icc, *b"RGB ") {
        return Err(NOT_RGB.to_owned());
    }
    IccProfile::from_bytes(None, icc).map_err(|e| e.to_string())
}

/// Can colors in the RGB or CMYK profile `own` be converted from it?
fn converts(own: &IccProfile) -> bool {
    let colors: &[f32] = if own.kind == ProfileKind::Cmyk { &[0.0; 4] } else { &[0.0; 3] };
    own.to_srgb(colors, Intent::RelativeColorimetric).is_some()
}

/// Is `own`, read from `icc`, the RGB space of `cms`?
fn is_rgb_space(cms: &Cms, own: &IccProfile, icc: &[u8]) -> bool {
    cms.uses_rgb_icc(own) || (cms.rgb_is_srgb() && vectorcraft_doc::source_icc::source_profile(Some(icc), true).is_none())
}

/// Is the CMYK profile `icc` the CMYK space of `cms`?
fn is_cmyk_space(cms: &Cms, icc: &[u8]) -> bool {
    cms.cmyk_icc_bytes().is_ok_and(|own| cms::same_cmyk_profile(&own, icc))
}

/// The profile the PNG, JPEG or WebP image `bytes` embeds for its RGB samples, whether it can be
/// used or not: empty when it embeds none. `None` for an image without RGB samples, and for one that
/// can't be read. Reads only the file's headers.
pub(crate) fn rgb_icc(bytes: &[u8]) -> Option<Vec<u8>> {
    use image::ImageDecoder as _;
    let mut decoder = vectorcraft_doc::cmyk::image_reader(bytes)?.into_decoder().ok()?;
    if !decoder.color_type().has_color() {
        return None;
    }
    Some(decoder.icc_profile().ok().flatten().unwrap_or_default())
}

/// Does BMP `file` embed an ICC profile or link to one? A 124-byte header has the color space type
/// `MBED` or `LINK` then, stored with its last letter first.
fn bmp_names_profile(file: &[u8]) -> bool {
    file.get(14..18) == Some(&124u32.to_le_bytes()[..]) && matches!(file.get(70..74), Some(b"DEBM" | b"KNIL"))
}

/// The space that the header of BMP `file`, of 108 bytes or more, names for its colors: sRGB (the type
/// `sRGB`, stored with its last letter first), or the calibrated RGB that it describes (the type 0).
fn bmp_rgb_space(file: &[u8]) -> Option<NamedSpace> {
    let size = u32::from_le_bytes(file.get(14..18)?.try_into().ok()?);
    match file.get(70..74)? {
        b"BGRs" if size >= 108 => Some(NamedSpace::Srgb),
        b"\0\0\0\0" if size >= 108 => Some(NamedSpace::Other),
        _ => None,
    }
}

/// Is every color in the color table of BMP `file` a gray? The format has no gray type, so that is
/// how it stores a gray image, which is read as RGB. `None` for a file without a color table, or
/// with one cut short.
fn bmp_is_gray(file: &[u8]) -> Option<bool> {
    let short = |at: usize| file.get(at..at + 2)?.try_into().ok().map(u16::from_le_bytes);
    let long = |at: usize| file.get(at..at + 4)?.try_into().ok().map(u32::from_le_bytes);
    let header = usize::try_from(long(14)?).ok()?;
    // A core header (12 bytes) is followed by colors of three bytes, the others by colors of four
    // and most of them count the colors; a count of 0 means as many as the bits can pick.
    let (bits, counted, size) = match header {
        12 => (short(24)?, 0, 3),
        16..40 => (short(28)?, 0, 4),
        _ => (short(28)?, usize::try_from(long(46)?).ok()?, 4),
    };
    if !(1..=8).contains(&bits) {
        return None;
    }
    let most = 1usize << bits;
    let colors = if counted == 0 { most } else { counted.min(most) };
    let start = header.checked_add(14)?;
    let table = file.get(start..start.checked_add(colors * size)?)?;
    Some(table.chunks_exact(size).all(|color| color[0] == color[1] && color[1] == color[2]))
}

/// The RGB pixels of `blob`, as its file stores them.
fn rgb_pixels(blob: &ImageBlob) -> std::result::Result<DynamicImage, &'static str> {
    match vectorcraft_doc::decode::decode_within(&blob.bytes, vectorcraft_doc::raster_allowance(&blob.bytes)) {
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
