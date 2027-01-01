//! The CMYK profile a PDF's `ICCBased` CMYK spaces carry: when every such space in the file uses
//! the same profile, the imported document is tagged with it, so its CMYK colours show through it
//! and the open policies (Edit › Color Settings) apply to it. The profile's bytes are registered
//! as the document's own ([`cms::register_document_icc`]) and owned by the document
//! ([`vectorcraft_doc::Document::profile_owners`]), so a native save carries them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sha2::{Digest, Sha256};

use craft::pdf::interpret::font::Glyph;
use craft::pdf::interpret::pattern::Pattern;
use craft::pdf::interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, InterpreterSettings, MaskType, Paint, PathDrawMode,
    SoftMask,
};
use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Array, Name, Object, ObjectIdentifier, Stream};
use kurbo::{Affine, BezPath};
use vectorcraft_color::cms::{self, ProfileKind};
use vectorcraft_doc::cmyk::valid_icc;
use vectorcraft_doc::source_icc::{cmyk_source_of, source_profile};
use vectorcraft_doc::{ColorMode, Document};

use crate::import_color::{direct, is_icc_cmyk, items, paints_icc_cmyk, values};
use crate::import_scan::Ocgs;

/// The deepest nesting searched for colour spaces: the deepest direct nesting the parser reads.
/// A scan cut off deeper can't tell the profiles are one, and leaves the document untagged.
const MAX_DEPTH: u32 = 64;
/// The deepest soft masks, patterns and type 3 glyphs are looked into within each other, as an
/// import reads them.
const MAX_NESTED: u32 = 8;
/// The most times one uncoloured cell is read for the colours it is used with.
const MAX_SETTINGS: u32 = 64;
/// The most `ICCBased` CMYK profile streams read.
const MAX_STREAMS: usize = 64;

/// Warning when the file's CMYK `ICCBased` spaces use profiles of their own that differ.
pub const MIXED_CMYK_PROFILES: &str = "CMYK colours in the file use different ICC profiles: they show through the working CMYK space";
/// Warning when the file's one CMYK profile can't be used.
fn unusable(e: &cms::CmsError) -> String {
    format!("{UNUSABLE} ({e}): they show through the working CMYK space")
}
/// How the warning that the file's one CMYK profile can't be used starts.
const UNUSABLE: &str = "the CMYK ICC profile the file's colours use can't be used";

/// Whether `w` is a warning on the CMYK profile of the file's `ICCBased` spaces (they differ, or
/// the one can't be used), which holds for a document read from the file another way too.
pub fn is_cmyk_profile_note(w: &str) -> bool {
    w == MIXED_CMYK_PROFILES || w.starts_with(UNUSABLE)
}

/// The profile of the file's `ICCBased` RGB spaces, those of images too, when they all hold the same
/// one.
pub(crate) fn rgb_profile(pdf: &Pdf) -> Option<IccDigest> {
    match profiles(pdf, 3, crate::import_image::rgb_profile) {
        Profiles::One(bytes) => Some(IccDigest::of(&bytes)),
        Profiles::None | Profiles::Mixed => None,
    }
}

/// A digest of the bytes of an ICC profile, at the size its header gives ([`cms::icc::sized`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IccDigest([u8; 32]);

impl IccDigest {
    pub fn of(icc: &[u8]) -> Self {
        Self(Sha256::digest(cms::icc::sized(icc)).into())
    }
}

/// What the file's `ICCBased` spaces of one color model hold.
#[derive(Debug, PartialEq)]
enum Profiles {
    /// None.
    None,
    /// One profile (the bytes of every such space are the same).
    One(Vec<u8>),
    /// Different profiles, or one that can't be read.
    Mixed,
}

/// The profiles of every `[/ICCBased stream]` space of `components` components in `pdf`, each as
/// `read` gives it.
fn profiles(pdf: &Pdf, components: u8, read: fn(&Stream<'_>) -> Option<Vec<u8>>) -> Profiles {
    let mut walk = Walk { components, read, seen: HashSet::new(), found: Profiles::None };
    for o in pdf.objects() {
        walk.visit(o, 0);
        if walk.found == Profiles::Mixed {
            break;
        }
    }
    walk.found
}

struct Walk {
    components: u8,
    read: fn(&Stream<'_>) -> Option<Vec<u8>>,
    seen: HashSet<ObjectIdentifier>,
    found: Profiles,
}

impl Walk {
    fn visit(&mut self, o: Object<'_>, depth: u32) {
        if depth > MAX_DEPTH {
            self.found = Profiles::Mixed;
        }
        if self.found == Profiles::Mixed {
            return;
        }
        match o {
            Object::Array(a) => {
                self.icc_space(&a);
                for item in items(&a).filter_map(direct) {
                    self.visit(item, depth + 1);
                }
            }
            Object::Dict(d) => {
                for v in values(&d).filter_map(direct) {
                    self.visit(v, depth + 1);
                }
            }
            Object::Stream(s) => self.visit(Object::Dict(s.dict().clone()), depth + 1),
            _ => {}
        }
    }

    /// Note the profile of `a` when it is an `[/ICCBased stream]` space of `components` components.
    fn icc_space(&mut self, a: &Array<'_>) {
        let mut it = a.flex_iter();
        if it.next::<Name<'_>>().is_none_or(|n| n.as_ref() != b"ICCBased") {
            return;
        }
        let Some(stream) = it.next::<Stream<'_>>() else { return };
        if stream.dict().get::<u8>(b"N") != Some(self.components) {
            return;
        }
        if let Some(id) = stream.dict().obj_id()
            && !self.seen.insert(id)
        {
            return;
        }
        if self.seen.len() > MAX_STREAMS {
            self.found = Profiles::Mixed;
            return;
        }
        self.found = match ((self.read)(&stream), std::mem::replace(&mut self.found, Profiles::None)) {
            (Some(bytes), Profiles::None) => Profiles::One(bytes),
            (Some(bytes), Profiles::One(first)) if bytes == first => Profiles::One(first),
            _ => Profiles::Mixed,
        };
    }
}

/// Whether the 0-based `pages` of `pdf` (`None`: all of them) paint any colour in an `ICCBased` CMYK
/// space: what an import of them notes in [`crate::import_color::Colors::icc_cmyk`], without importing
/// them. `all_layers`: on layers that are off too, which an import that keeps them as hidden layers
/// reads. Images don't count: they keep their own profile. `false` when the read is cancelled.
pub(crate) fn paints_in_icc_cmyk(pdf: &Pdf, pages: Option<&[usize]>, all_layers: bool) -> bool {
    let mut settings = InterpreterSettings {
        warning_sink: std::sync::Arc::new(|_| {}),
        extended_warning_sink: std::sync::Arc::new(|_| {}),
        render_annotations: false,
        ..Default::default()
    };
    let ocgs = Ocgs::read(pdf);
    if all_layers {
        ocgs.show_all(&mut settings);
        if pages_paint_in_icc_cmyk(pdf, pages, &settings) {
            return true;
        }
        // Every group on hides the art shown while a group is off (an `AnyOff` or `AllOff`
        // membership): an import has it as the file shows it.
        if ocgs.list.is_empty() {
            return false;
        }
    }
    ocgs.set_interpreter_visibility(&mut settings, false);
    pages_paint_in_icc_cmyk(pdf, pages, &settings)
}

/// [`paints_in_icc_cmyk`] of the art the interpreter draws with `settings`.
fn pages_paint_in_icc_cmyk(pdf: &Pdf, pages: Option<&[usize]>, settings: &InterpreterSettings) -> bool {
    let cache = InterpreterCache::new();
    let mut probe = Probe::default();
    let all = pdf.pages();
    let picked: Vec<usize> = pages.map_or_else(|| (0..all.len()).collect(), <[usize]>::to_vec);
    for page in picked.into_iter().filter_map(|n| all.get(n)) {
        if vectorcraft_doc::cancel::is_cancelled() {
            return false;
        }
        let (to_page, frame) = crate::pages::frame(page, crate::CropTo::Trim);
        let mut ctx = Context::new(to_page, frame, &cache, pdf.xref(), settings.clone());
        // A page that can't be read in full counts with what it drew.
        let _ = craft::pdf::interpret_page(page, &mut ctx, &mut probe);
        if probe.found {
            return true;
        }
    }
    false
}

/// A mask, pattern cell or type 3 glyph as it is used: uses that are equal paint the same.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Nested {
    /// The mask, cell or glyph.
    art: u128,
    /// The paint a type 3 glyph is drawn in, and whether it is an `ICCBased` CMYK colour.
    paint: (u128, bool),
    /// For an uncoloured cell, which setting of the pattern (`scn` or `SCN`) gives its colour.
    setting: Option<u64>,
    /// Whether an uncoloured cell takes the stroke's colour.
    stroke: bool,
    /// Whether stencils in it paint no colour of their own ([`Probe::white_images`]).
    white_images: bool,
}

/// Looks for a colour painted in an `ICCBased` CMYK space, where [`crate::import`] takes colours.
#[derive(Default)]
struct Probe {
    /// The shallowest nesting each mask, pattern cell and type 3 glyph was looked into at: art
    /// nested in it may have been too deep to read there.
    read: HashMap<Nested, u32>,
    /// How many times each art was read for the setting that colours it.
    settings: HashMap<u128, u32>,
    nested: u32,
    /// Inside an alpha soft mask, where an import reads stencils as white, and the area of a pattern that paints one.
    white_images: bool,
    found: bool,
}

impl Probe {
    /// Look into the art of a mask, pattern cell or type 3 glyph (`read`), again only where it is
    /// nested less deeply than before. So each is read at most [`MAX_NESTED`] times, and for the
    /// settings that colour it at most [`MAX_SETTINGS`] times, however often the file uses it.
    fn nested(&mut self, key: Nested, read: impl FnOnce(&mut Self)) {
        if self.found || self.nested >= MAX_NESTED || self.read.get(&key).is_some_and(|depth| *depth <= self.nested) {
            return;
        }
        if key.setting.is_some() {
            let reads = self.settings.entry(key.art).or_default();
            if *reads >= MAX_SETTINGS {
                return;
            }
            *reads += 1;
        }
        self.read.insert(key, self.nested);
        self.nested += 1;
        read(self);
        self.nested -= 1;
    }

    fn mask(&mut self, mask: Option<SoftMask<'_>>) {
        if let Some(m) = mask {
            let outer = std::mem::replace(&mut self.white_images, m.mask_type() == MaskType::Alpha);
            let key = Nested { art: m.cache_key(), paint: (0, false), setting: None, stroke: false, white_images: self.white_images };
            self.nested(key, |p| {
                p.found |= crate::import_mask::gray_backdrop(&m).is_some() && paints_icc_cmyk(&m.background_color());
                m.interpret(p);
            });
            self.white_images = outer;
        }
    }

    fn paint(&mut self, paint: &Paint<'_>, stroke: bool) {
        if self.found {
            return;
        }
        match paint {
            Paint::Color(c) => self.found = paints_icc_cmyk(c),
            Paint::Pattern(p) => match p.as_ref() {
                Pattern::Shading(sp) => self.found = is_icc_cmyk(&sp.shading.color_space),
                Pattern::Tiling(t) => {
                    let setting = setting(paint);
                    let key = Nested {
                        art: t.cache_key(),
                        paint: (0, false),
                        setting,
                        stroke: stroke && setting.is_some(),
                        white_images: self.white_images,
                    };
                    // A cell whose content can't be decoded is empty.
                    self.nested(key, |p| {
                        let _ = t.interpret(p, Affine::IDENTITY, stroke);
                    });
                }
            },
        }
    }
}

/// Which setting of an uncoloured tiling pattern `paint` is; `None` for other paints.
fn setting(paint: &Paint<'_>) -> Option<u64> {
    match paint {
        Paint::Pattern(p) => match p.as_ref() {
            Pattern::Tiling(t) if !t.is_coloured() => Some(t.instance()),
            _ => None,
        },
        Paint::Color(_) => None,
    }
}

impl<'a> Device<'a> for Probe {
    fn set_soft_mask(&mut self, mask: Option<SoftMask<'a>>) {
        self.mask(mask);
    }
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn draw_path(&mut self, path: &BezPath, _: Affine, paint: &Paint<'a>, mode: &PathDrawMode) {
        if !path.elements().is_empty() {
            self.paint(paint, matches!(mode, PathDrawMode::Stroke(_)));
        }
    }
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, mask: Option<SoftMask<'a>>, _: BlendMode) {
        self.mask(mask);
    }
    fn draw_glyph(&mut self, glyph: &Glyph<'a>, transform: Affine, glyph_transform: Affine, paint: &Paint<'a>, mode: &GlyphDrawMode) {
        let stroke = match mode {
            GlyphDrawMode::Fill => false,
            GlyphDrawMode::Stroke(_) => true,
            GlyphDrawMode::Clip | GlyphDrawMode::Invisible => return,
        };
        match glyph {
            Glyph::Outline(_) => self.paint(paint, stroke),
            // Its art is in the text's paint or in colours of its own.
            Glyph::Type3(t3) => {
                let icc_cmyk = matches!(paint, Paint::Color(c) if paints_icc_cmyk(c));
                let key = Nested {
                    art: t3.cache_key(),
                    paint: (paint.cache_key(), icc_cmyk),
                    setting: setting(paint),
                    stroke,
                    white_images: self.white_images,
                };
                self.nested(key, |p| t3.interpret(p, transform, glyph_transform, paint));
            }
        }
    }
    fn draw_image(&mut self, image: Image<'a, '_>, _: Affine) {
        if let Image::Stencil(s) = image {
            // Read as white, one painted in a colour takes nothing from it.
            s.with_stencil(
                |_, paint| {
                    if !self.white_images || matches!(paint, Paint::Pattern(_)) {
                        self.paint(paint, false);
                    }
                },
                Some((1, 1)),
            );
        }
    }
    fn pop_clip_path(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

/// When colours were painted in `ICCBased` CMYK spaces (`painted`, asked only of a file that has
/// such spaces), tag `doc` with the profile those spaces in `pdf` hold, if they all hold the same
/// one; a warning in `warnings` when they don't or it can't be used.
pub(crate) fn adopt_cmyk(pdf: &Pdf, painted: impl FnOnce() -> bool, doc: &mut Document, warnings: &mut Vec<String>) {
    let profiles = profiles(pdf, 4, crate::import_image::cmyk_profile);
    if profiles == Profiles::None || !painted() {
        return;
    }
    let warning = match profiles {
        Profiles::One(bytes) => tag_icc(doc, &bytes, ColorMode::Cmyk).err().map(|e| unusable(&e)),
        Profiles::Mixed => Some(MIXED_CMYK_PROFILES.to_string()),
        Profiles::None => None,
    };
    if let Some(w) = warning.filter(|w| !warnings.contains(w)) {
        warnings.push(w);
    }
}

/// The color settings in force with the profile that [`adopt_cmyk`] tags a document with as their CMYK
/// space, noted as settings that inks went through ([`cmyk_source_of`]). `None` when the `ICCBased` CMYK
/// spaces of `pdf` hold no profile, different ones or one that can't be used, and when the 0-based
/// `pages` that are imported (`None`: all of them) paint no color in them, on layers that are off too with
/// `all_layers`. `painted`: they are known to.
pub(crate) fn cmyk_settings(pdf: &Pdf, pages: Option<&[usize]>, all_layers: bool, painted: bool) -> Option<Arc<cms::Cms>> {
    let Profiles::One(bytes) = profiles(pdf, 4, crate::import_image::cmyk_profile) else { return None };
    if !painted && !vectorcraft_doc::depth::with_deep_stack(|| paints_in_icc_cmyk(pdf, pages, all_layers)) {
        return None;
    }
    let own = Some(&bytes[..]).filter(|icc| valid_icc(icc, *b"CMYK")).and_then(|icc| cms::IccProfile::from_bytes(None, icc).ok());
    // `tag_icc` refuses a profile that colors don't convert into.
    let through = cmyk_source_of(own.filter(cms::IccProfile::usable).map(Arc::new));
    (!Arc::ptr_eq(&through, &cms::active())).then_some(through)
}

/// Tag `doc` with the profile `bytes` a file holds for its colours of `model` (registered as the
/// document's own unless a profile already available has those bytes) and keep it with the document
/// → an error, `doc` left as it was, when the profile can't be used or is not one of that model.
/// Another file of the sRGB profile, one whose header gives another size included, tags `doc` with the
/// built-in one, whose colours are the same.
pub fn tag_icc(doc: &mut Document, bytes: &[u8], model: ColorMode) -> Result<(), cms::CmsError> {
    let mut name = cms::IccProfile::from_bytes(None, bytes)?.name;
    let sized = cms::icc::sized(bytes);
    if model == ColorMode::Rgb && valid_icc(&sized, *b"RGB ") && source_profile(Some(&sized), true).is_none() {
        doc.color_profiles.rgb = Some(cms::SRGB.to_string());
        return Ok(());
    }
    // A profile already available under the description, with other bytes, is not the file's: the
    // file's is the document's own, named with its digest.
    if cms::profile(&name).is_some() && cms::icc_bytes(&name).ok().is_none_or(|known| *known != *bytes) {
        name = format!("{name} (document ICC {:x})", Sha256::digest(bytes));
    }
    let (info, owner) = cms::register_document_icc(bytes, &name)?;
    match (model, info.kind) {
        (ColorMode::Rgb, ProfileKind::Rgb) => doc.color_profiles.rgb = Some(info.name),
        (ColorMode::Cmyk, ProfileKind::Cmyk) => doc.color_profiles.cmyk = Some(info.name),
        (ColorMode::Rgb, _) => return Err(cms::CmsError::Unsupported(format!("{name} is not an RGB profile"))),
        (ColorMode::Cmyk, _) => return Err(cms::CmsError::Unsupported(format!("{name} is not a CMYK profile"))),
    }
    doc.profile_owners.extend(owner);
    Ok(())
}
