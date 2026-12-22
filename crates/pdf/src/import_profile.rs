//! The CMYK profile a PDF's `ICCBased` CMYK spaces carry: when every such space in the file uses
//! the same profile, the imported document is tagged with it, so its CMYK colours show through it
//! and the open policies (Edit › Color Settings) apply to it. The profile's bytes are registered
//! as the document's own ([`cms::register_document_icc`]) and owned by the document
//! ([`vectorcraft_doc::Document::profile_owners`]), so a native save carries them.

use std::collections::HashSet;

use sha2::{Digest, Sha256};

use craft::pdf::interpret::font::Glyph;
use craft::pdf::interpret::pattern::Pattern;
use craft::pdf::interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, InterpreterSettings, Paint, PathDrawMode, SoftMask,
};
use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::object::{Array, Name, Object, ObjectIdentifier, Stream};
use kurbo::{Affine, BezPath};
use vectorcraft_color::cms::{self, ProfileKind};
use vectorcraft_doc::Document;

use crate::import_color::{direct, is_icc_cmyk, items, paints_icc_cmyk, values};
use crate::import_scan::Ocgs;

/// The deepest nesting searched for colour spaces: the deepest direct nesting the parser reads.
/// A scan cut off deeper can't tell the profiles are one, and leaves the document untagged.
const MAX_DEPTH: u32 = 64;
/// The deepest soft masks, patterns and type 3 glyphs are looked into within each other, as an
/// import reads them.
const MAX_NESTED: u32 = 8;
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

/// What the file's `ICCBased` CMYK spaces hold.
#[derive(Debug, PartialEq)]
enum CmykProfiles {
    /// None.
    None,
    /// One profile (the bytes of every such space are the same).
    One(Vec<u8>),
    /// Different profiles, or one that can't be read.
    Mixed,
}

/// The profiles of every `[/ICCBased stream]` space of four components in `pdf`.
fn cmyk_profiles(pdf: &Pdf) -> CmykProfiles {
    let mut walk = Walk { seen: HashSet::new(), found: CmykProfiles::None };
    for o in pdf.objects() {
        walk.visit(o, 0);
        if walk.found == CmykProfiles::Mixed {
            break;
        }
    }
    walk.found
}

struct Walk {
    seen: HashSet<ObjectIdentifier>,
    found: CmykProfiles,
}

impl Walk {
    fn visit(&mut self, o: Object<'_>, depth: u32) {
        if depth > MAX_DEPTH {
            self.found = CmykProfiles::Mixed;
        }
        if self.found == CmykProfiles::Mixed {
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

    /// Note the profile of `a` when it is an `[/ICCBased stream]` space of four components.
    fn icc_space(&mut self, a: &Array<'_>) {
        let mut it = a.flex_iter();
        if it.next::<Name<'_>>().is_none_or(|n| n.as_ref() != b"ICCBased") {
            return;
        }
        let Some(stream) = it.next::<Stream<'_>>() else { return };
        if stream.dict().get::<u8>(b"N") != Some(4) {
            return;
        }
        if let Some(id) = stream.dict().obj_id()
            && !self.seen.insert(id)
        {
            return;
        }
        if self.seen.len() > MAX_STREAMS {
            self.found = CmykProfiles::Mixed;
            return;
        }
        self.found = match (crate::import_image::cmyk_profile(&stream), std::mem::replace(&mut self.found, CmykProfiles::None)) {
            (Some(bytes), CmykProfiles::None) => CmykProfiles::One(bytes),
            (Some(bytes), CmykProfiles::One(first)) if bytes == first => CmykProfiles::One(first),
            _ => CmykProfiles::Mixed,
        };
    }
}

/// Whether the pages of `pdf` paint any colour in an `ICCBased` CMYK space, on layers that are off
/// too: what an import of them notes in [`crate::import_color::Colors::icc_cmyk`], without
/// importing them. Images don't count: they keep their own profile. `false` when the read is
/// cancelled.
pub(crate) fn paints_in_icc_cmyk(pdf: &Pdf) -> bool {
    let mut settings = InterpreterSettings {
        warning_sink: std::sync::Arc::new(|_| {}),
        extended_warning_sink: std::sync::Arc::new(|_| {}),
        render_annotations: false,
        ..Default::default()
    };
    let ocgs = Ocgs::read(pdf);
    ocgs.show_all(&mut settings);
    if pages_paint_in_icc_cmyk(pdf, &settings) {
        return true;
    }
    // Every group on hides the art shown while a group is off (an `AnyOff` or `AllOff`
    // membership): an import has it as the file shows it.
    if ocgs.list.is_empty() {
        return false;
    }
    ocgs.set_interpreter_visibility(&mut settings, false);
    pages_paint_in_icc_cmyk(pdf, &settings)
}

/// [`paints_in_icc_cmyk`] of the art the interpreter draws with `settings`.
fn pages_paint_in_icc_cmyk(pdf: &Pdf, settings: &InterpreterSettings) -> bool {
    let cache = InterpreterCache::new();
    let mut probe = Probe { seen: HashSet::new(), nested: 0, found: false };
    for page in pdf.pages().iter() {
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

/// Looks for a colour painted in an `ICCBased` CMYK space, where [`crate::import`] takes colours.
struct Probe {
    /// The masks, pattern cells and type 3 glyphs looked into.
    seen: HashSet<u128>,
    nested: u32,
    found: bool,
}

impl Probe {
    /// Look into the art of a mask, pattern cell or type 3 glyph (`read`), once each.
    fn nested(&mut self, key: u128, read: impl FnOnce(&mut Self)) {
        if self.found || self.nested >= MAX_NESTED || !self.seen.insert(key) {
            return;
        }
        self.nested += 1;
        read(self);
        self.nested -= 1;
    }

    fn mask(&mut self, mask: Option<SoftMask<'_>>) {
        if let Some(m) = mask {
            self.nested(m.cache_key(), |p| m.interpret(p));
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
                // A cell whose content can't be decoded is empty.
                Pattern::Tiling(t) => self.nested(t.cache_key(), |p| {
                    let _ = t.interpret(p, Affine::IDENTITY, stroke);
                }),
            },
        }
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
                self.nested(t3.cache_key() ^ paint.cache_key(), |p| t3.interpret(p, transform, glyph_transform, paint));
            }
        }
    }
    fn draw_image(&mut self, image: Image<'a, '_>, _: Affine) {
        if let Image::Stencil(s) = image {
            s.with_stencil(|_, paint| self.found |= matches!(paint, Paint::Color(c) if paints_icc_cmyk(c)), Some((1, 1)));
        }
    }
    fn pop_clip_path(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

/// When colours were painted in `ICCBased` CMYK spaces (`painted`, asked only of a file that has
/// such spaces), tag `doc` with the profile those spaces in `pdf` hold, if they all hold the same
/// one; a warning in `warnings` when they don't or it can't be used.
pub(crate) fn adopt_cmyk(pdf: &Pdf, painted: impl FnOnce() -> bool, doc: &mut Document, warnings: &mut Vec<String>) {
    let profiles = cmyk_profiles(pdf);
    if profiles == CmykProfiles::None || !painted() {
        return;
    }
    let warning = match profiles {
        CmykProfiles::One(bytes) => tag_cmyk(doc, &bytes).err(),
        CmykProfiles::Mixed => Some(MIXED_CMYK_PROFILES.to_string()),
        CmykProfiles::None => None,
    };
    if let Some(w) = warning.filter(|w| !warnings.contains(w)) {
        warnings.push(w);
    }
}

/// Tag `doc` with the CMYK profile `bytes` (registered as the document's own unless a profile
/// already available has those bytes) and keep it with the document → a warning when it can't
/// be used.
fn tag_cmyk(doc: &mut Document, bytes: &[u8]) -> Result<(), String> {
    let mut name = cms::IccProfile::from_bytes(None, bytes).map_err(|e| unusable(&e))?.name;
    // A profile already available under the description, with other bytes, is not the file's: the
    // file's is the document's own, named with its digest.
    if cms::profile(&name).is_some() && cms::icc_bytes(&name).ok().is_none_or(|known| *known != *bytes) {
        name = format!("{name} (document ICC {:x})", Sha256::digest(bytes));
    }
    let (info, owner) = cms::register_document_icc(bytes, &name).map_err(|e| unusable(&e))?;
    if info.kind != ProfileKind::Cmyk {
        return Err(unusable(&cms::CmsError::Unsupported(format!("{name} is not a CMYK profile"))));
    }
    doc.profile_owners.extend(owner);
    doc.color_profiles.cmyk = Some(info.name);
    Ok(())
}
