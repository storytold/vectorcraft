use craft::font_catalog::LocalizedName;
use craft_font_cmap::CharacterMap;

use super::build::base_values;
use super::names::{all_names, localized, name, norm};
use super::traits::{FaceKeys, FontTraits};
use super::{Arc, GlyphId, HashMap, Location, LocationRef, MetadataProvider, Size, StringId};
use crate::craft_fonts::StaticFont;

/// The most glyphs one [`outline_points`] lookup reads, composite components included.
pub(crate) const MAX_OUTLINE_VISITS: usize = 65_536;

#[cfg(test)]
thread_local! {
    /// How many glyphs [`outline_points`] read on this thread ([`outline_glyphs_read`]).
    static OUTLINE_GLYPHS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many glyphs [`outline_points`] lookups have read on this thread, composite components
/// included.
#[cfg(test)]
pub(crate) fn outline_glyphs_read() -> usize {
    OUTLINE_GLYPHS_READ.get()
}

/// Unhinted TrueType contour points in glyph order, including transformed composite components.
/// A point cap, a depth bound and `visits`, the number of glyphs the whole lookup may still read,
/// keep damaged fonts from making caret lookup unbounded. Callers start `visits` at
/// [`MAX_OUTLINE_VISITS`].
fn outline_points(font: &skrifa::FontRef<'_>, gid: GlyphId, depth: usize, visits: &mut usize) -> Option<Vec<(f64, f64)>> {
    use skrifa::raw::TableProvider;
    use skrifa::raw::tables::glyf::{Anchor, CompositeGlyphFlags, Glyph};

    const MAX_DEPTH: usize = 16;
    const MAX_POINTS: usize = 65_536;
    if depth >= MAX_DEPTH {
        return None;
    }
    *visits = visits.checked_sub(1)?;
    #[cfg(test)]
    OUTLINE_GLYPHS_READ.set(OUTLINE_GLYPHS_READ.get() + 1);
    let glyph = font.loca(None).ok()?.get(gid, &font.glyf().ok()?)?.into_glyph()?;
    match glyph {
        Glyph::Simple(simple) => {
            if simple.num_points() > MAX_POINTS {
                return None;
            }
            let points: Vec<_> = simple.points().map(|p| (f64::from(p.x), f64::from(p.y))).collect();
            (points.len() == simple.num_points()).then_some(points)
        }
        Glyph::Composite(composite) => {
            let mut points = Vec::new();
            for component in composite.components() {
                let child = outline_points(font, GlyphId::new(component.glyph.to_u32()), depth + 1, visits)?;
                let t = component.transform;
                let xx = f64::from(t.xx.to_f32());
                let xy = f64::from(t.xy.to_f32());
                let yx = f64::from(t.yx.to_f32());
                let yy = f64::from(t.yy.to_f32());
                let transformed: Vec<_> = child.into_iter().map(|(x, y)| (xx * x + xy * y, yx * x + yy * y)).collect();
                let (dx, dy) = match component.anchor {
                    Anchor::Offset { x, y } => {
                        let (x, y) = (f64::from(x), f64::from(y));
                        // Each axis of a scaled offset scales by the length of its basis vector, as
                        // in skrifa's outline loader. UNSCALED_COMPONENT_OFFSET turns the scaling off.
                        let offset_flags = CompositeGlyphFlags::SCALED_COMPONENT_OFFSET | CompositeGlyphFlags::UNSCALED_COMPONENT_OFFSET;
                        if component.flags & offset_flags == CompositeGlyphFlags::SCALED_COMPONENT_OFFSET {
                            (x * xx.hypot(xy), y * yx.hypot(yy))
                        } else {
                            (x, y)
                        }
                    }
                    Anchor::Point { base, component } => {
                        let (bx, by) = *points.get(usize::from(base))?;
                        let (cx, cy) = *transformed.get(usize::from(component))?;
                        (bx - cx, by - cy)
                    }
                };
                if transformed.len() > MAX_POINTS.saturating_sub(points.len()) {
                    return None;
                }
                points.extend(transformed.into_iter().map(|(x, y)| (x + dx, y + dy)));
            }
            Some(points)
        }
    }
}

/// The family used when a requested family is unknown (Illustrator's Myriad Pro analogue).
pub const FALLBACK_FAMILY: &str = "Source Sans 3";

/// Inter Regular from the font folder, one of the [`BUNDLED`] fonts, which the interface's font stack
/// uses too. `None` when the folder lacks it or its face can't be read, and in a build that compiles
/// it in ([`crate::craft_fonts::packed_interface_faces`]).
#[cfg(all(feature = "bundled-fonts", not(target_arch = "wasm32")))]
pub(crate) fn inter_regular() -> Option<&'static [u8]> {
    crate::font_folder::FOLDER.bundled("Inter-Regular.ttf")
}

/// Without `bundled-fonts` there is no bundled Inter, and the web has no font folder.
#[cfg(not(all(feature = "bundled-fonts", not(target_arch = "wasm32"))))]
pub(crate) fn inter_regular() -> Option<&'static [u8]> {
    None
}

/// The fonts every database starts with (feature `bundled-fonts`, on by default): the `assets/fonts`
/// faces compiled in (Source Sans 3 Regular, the [`FALLBACK_FAMILY`], in every build), then those the
/// font folder holds and that can be read.
///
/// Without `bundled-fonts` a database starts with none: the embedder adds its fonts
/// ([`FontDb::add_font`]); until then text has no glyphs.
pub(super) static BUNDLED: std::sync::LazyLock<Vec<StaticFont>> = std::sync::LazyLock::new(|| {
    let compiled_in = crate::craft_fonts::BUNDLED_FONTS.iter().map(|face| StaticFont::Packed(&face.font));
    #[cfg(all(feature = "bundled-fonts", not(target_arch = "wasm32")))]
    return compiled_in
        .chain(crate::font_folder::list::BUNDLED_FONTS.iter().filter_map(|name| crate::font_folder::FOLDER.bundled(name)).map(StaticFont::File))
        .collect();
    #[cfg(not(all(feature = "bundled-fonts", not(target_arch = "wasm32"))))]
    compiled_in.collect()
});

/// An axis setting of a variable font: the axis tag (`wght`) and its value in user units (700).
pub type Variation = ([u8; 4], f32);

/// Caps on what a (possibly damaged) variable font can make the database read: axes per font and
/// named instances listed per face.
pub(super) const MAX_AXES: usize = 64;

pub(super) const MAX_INSTANCES: usize = 512;

/// The most shaping plans a face keeps ([`FontFace::shape_plan`]); past it the oldest is dropped.
const MAX_PLANS: usize = 32;

/// One axis of a variable font's design space, as its `fvar` table lists it: the tag (`wght`), its
/// name in the font's name table (`Weight`; the tag when it has none) and its range and default,
/// in the axis's own units.
#[derive(Clone, Debug, PartialEq)]
pub struct VariationAxis {
    pub tag: [u8; 4],
    pub name: String,
    pub min: f32,
    pub default: f32,
    pub max: f32,
    /// The font asks for the axis not to be shown to users (the `fvar` hidden flag).
    pub hidden: bool,
}

/// Faces of variable fonts instanced at axis settings their named instances don't have
/// ([`FontDb::instance`]). Each setting of a face keeps its id while the face is loaded, so a
/// laid-out glyph's face can be found again ([`FontDb::face_by_id`]) after the built face was
/// dropped to bound the memory the cache holds. A rescan that drops the face drops its settings
/// too, and the settings of the faces instanced from them ([`FontDb::load_system_fonts`]).
#[derive(Default)]
pub(super) struct Instances {
    /// The id of each face and setting.
    pub(super) ids: HashMap<InstanceKey, u32>,
    /// What each id is: the face it was instanced from and its axis settings.
    pub(super) recipes: HashMap<u32, (u32, Vec<Variation>)>,
    /// The instanced faces built, by id; dropped all at once when [`MAX_LIVE_INSTANCES`] are held.
    pub(super) live: HashMap<u32, Arc<FontFace>>,
}

/// A face instanced at axis settings: the id of the face, and the settings by tag, as bits.
pub(super) type InstanceKey = (u32, Vec<([u8; 4], u32)>);

/// How many instanced faces [`Instances::live`] holds at most.
pub(crate) const MAX_LIVE_INSTANCES: usize = 256;

/// A font file's size in bytes (a suitcase font's resource fork's) and its modification time, or
/// `None` for the time when the file system does not give one ([`FontFace::file_stamp`]).
pub(super) type FileStamp = (u64, Option<std::time::SystemTime>);

/// The [`FileStamp`] of the file at `path` now; `None` when its metadata cannot be read.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn file_stamp(path: &std::path::Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    // A suitcase font has nothing in its data fork: its fonts are in the resource fork.
    let len = if meta.len() == 0 { crate::suitcase::fork_len(path) } else { meta.len() };
    Some((len, meta.modified().ok()))
}

/// Whether a face read from `path` when it had `stamp` may join the loaded faces: true without a
/// path or a stamp (a rescan checks a face without a stamp, [`FontDb::load_system_fonts`]), else
/// whether the file's [`FileStamp`] is still `stamp`. Called with the faces' write lock held, so a
/// rescan ([`FontDb::load_system_fonts`]) runs either before the check or after the face joins.
/// Always true on wasm.
pub(super) fn stamp_current(path: Option<&std::path::Path>, stamp: Option<FileStamp>) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        match (path, stamp) {
            (Some(p), Some(s)) => file_stamp(p) == Some(s),
            _ => true,
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (path, stamp);
        true
    }
}

#[derive(Clone)]
pub(super) enum FontBytes {
    Static(StaticFont),
    Owned(Arc<Vec<u8>>),
    Shared(Arc<[u8]>),
}

impl FontBytes {
    /// The file's bytes. A packed font is unpacked now if it has not been, and gives no bytes when its
    /// stored data is damaged.
    pub(super) fn as_slice(&self) -> &[u8] {
        match self {
            Self::Static(font) => font.bytes().unwrap_or_else(|error| {
                static LOGGED: std::sync::Once = std::sync::Once::new();
                LOGGED.call_once(|| log::error!("a built-in font is unavailable: {error}"));
                &[]
            }),
            Self::Owned(v) => v.as_slice(),
            Self::Shared(b) => b,
        }
    }

    /// A font with the file's names, metrics, axes and character map, without unpacking a packed font
    /// ([`StaticFont::metadata`]).
    pub(super) fn metadata(&self) -> &[u8] {
        match self {
            Self::Static(font) => font.metadata(),
            Self::Owned(_) | Self::Shared(_) => self.as_slice(),
        }
    }

    /// Whether the font is stored deflated.
    pub(super) fn is_packed(&self) -> bool {
        matches!(self, Self::Static(StaticFont::Packed(_)))
    }
}

/// What shapes text in a face, made from its whole font file.
pub(crate) struct Shaping {
    /// The shaper's data, read from the bytes [`FontFace::hb`] gives (`sorted_kern`'s when there is one).
    pub(crate) shaper: harfrust::ShaperData,
    /// [`FontFace::variations`] for the shaper (advances, kerning, feature variations).
    pub(crate) instance: Option<harfrust::ShaperInstance>,
    /// The copy of the font file the face is shaped from when its tables or its `kern` table's pairs
    /// are out of order. Everything else (outlines, embedding, packaging) reads the font's own bytes.
    sorted_kern: Option<Arc<super::kern_order::SortedKern>>,
}

impl Shaping {
    /// For face `index` of `bytes` at the settings `variations`; `None` when it can't be read, or
    /// its mark glyph sets are past the limit ([`super::mark_sets`]).
    pub(super) fn of(bytes: &FontBytes, index: u32, variations: &[Variation]) -> Option<Self> {
        let data = bytes.as_slice();
        let sorted_kern = super::kern_order::for_shaping(bytes, &skrifa::FontRef::from_index(data, index).ok()?);
        let shaped = sorted_kern.as_ref().map_or(data, |copy| copy.data());
        if !super::mark_sets::mark_sets_within_limit(&skrifa::FontRef::from_index(shaped, index).ok()?) {
            return None;
        }
        let hb = harfrust::FontRef::from_index(shaped, index).ok()?;
        let settings = variations.iter().map(|(t, v)| (harfrust::Tag::new(t), *v));
        let instance = (!variations.is_empty()).then(|| harfrust::ShaperInstance::from_variations(&hb, settings));
        Some(Self { shaper: harfrust::ShaperData::new(&hb), instance, sorted_kern })
    }
}

/// One loaded font face.
pub struct FontFace {
    /// Every name the face answers to (normalized), in every language its name table has.
    pub(super) keys: FaceKeys,
    /// Its kind, for font menus' filters.
    pub traits: FontTraits,
    pub(super) id: u32,
    /// Typographic family name (e.g. "Source Sans 3").
    pub family: String,
    /// The family's names in every language of the name table (`ヒラギノ角ゴシック`), for font menus
    /// when Preferences › Type › Show Font Names in English is off.
    pub(super) family_names: Arc<[LocalizedName]>,
    /// Typographic style name (e.g. "Semibold", "Italic").
    pub style: String,
    /// The font's version string (name ID 5, e.g. "Version 7.200"; empty when it has none). Two
    /// installed versions of one family and style are told apart by it (see [`FontDb::face_version`]).
    pub version: String,
    /// usWeightClass-style weight (400 = regular).
    pub weight: f32,
    pub italic: bool,
    pub(super) bytes: FontBytes,
    pub(super) index: u32,
    /// The file the face was read from (cataloged system fonts); `None` for the bundled fonts and
    /// fonts added as bytes.
    pub(super) path: Option<std::path::PathBuf>,
    /// The [`FileStamp`] [`Self::path`] had just before the face's bytes were read from it; `None`
    /// without a path, or when the file's metadata could not be read then. A rescan drops a face
    /// whose file now has another stamp, or whose metadata can no longer be read, and a face
    /// without a stamp whose file's metadata can now be read ([`FontDb::load_system_fonts`]).
    pub(super) file_stamp: Option<FileStamp>,
    /// The real path of the open file the bytes were read from ([`FontDb::read_opened_file`]), when
    /// the system named it; `None` for a face read by its path.
    pub(super) real_path: Option<std::path::PathBuf>,
    /// The TrueType programs of a font whose glyphs need them, read once ([`FontDb::outline`]). A face that a document
    /// carries ([`FontDb::keep_file_font`]) or uses from a file of its own ([`FontDb::use_document_fonts`]) has none and
    /// draws its stored points: the instructions of a hostile font can take seconds for each glyph.
    pub(super) programs: std::sync::OnceLock<craft::font_instructions::FontPrograms>,
    /// Has only some glyphs of the font it is named after: a font kept with a document
    /// ([`FontDb::keep_file_font`]), built from the glyphs its file shows.
    pub(crate) partial: bool,
    pub(crate) upem: f64,
    /// Ascender in font units (positive = up).
    pub(crate) ascent: f64,
    /// Descender in font units (positive = down).
    pub(crate) descent: f64,
    /// Cap height and x height in font units (estimated from the ascent when the font has no OS/2
    /// values).
    pub(crate) cap_height: f64,
    pub(crate) x_height: f64,
    /// Underline and strikeout: (offset from the baseline up to the line's top, thickness), in
    /// font units (the `post` and OS/2 tables', else a common placement).
    pub(crate) underline: (f64, f64),
    pub(crate) strikeout: (f64, f64),
    /// [`Self::shaping`]: made with the face, or for a packed font the first time text is shaped in it.
    pub(super) shaping: std::sync::OnceLock<Option<Shaping>>,
    /// The axis settings of the variable font's named instance this face is (user units: `wght`
    /// 700); empty for a static face or a variable font's default instance.
    pub(super) variations: Vec<Variation>,
    /// [`Self::variations`] in the font's normalized design space (outlines and metrics).
    pub(super) location: Location,
    /// The shaping plans made for this face, newest last ([`Self::shape_plan`]).
    pub(super) plans: std::sync::Mutex<Vec<Arc<harfrust::ShapePlan>>>,
    /// [`Self::ideographic_centre`], read once: layout asks for it per glyph.
    pub(super) ideographic_centre: std::sync::OnceLock<f64>,
    /// [`Self::icf_margins`], read once.
    pub(super) icf_margins: std::sync::OnceLock<IcfMargins>,
    /// [`Self::path_align_heights`], read once.
    pub(super) path_align: std::sync::OnceLock<PathAlignHeights>,
    /// [`Self::letter_heights`], read once: layout asks for them per glyph.
    pub(super) letter_heights: std::sync::OnceLock<LetterHeights>,
    /// Has `sbix` or `CBDT` strikes: colour bitmap glyphs ([`FontDb::glyph_image`]).
    pub(super) colour_bitmaps: bool,
    /// Has `COLR` colour glyphs ([`FontDb::glyph_colour`]).
    pub(super) colour_layers: bool,
    /// Has an `SVG ` table: OpenType SVG glyphs ([`FontDb::glyph_colour`]).
    pub(super) svg_glyphs: bool,
    /// What the `GSUB` table substitutes ([`Self::substitutions`]), read the first time it is asked
    /// for.
    pub(super) gsub: std::sync::OnceLock<super::gsub::GsubIndex>,
    /// [`Self::unencoded_glyphs`], read once.
    pub(super) unencoded: std::sync::OnceLock<std::sync::Arc<[u32]>>,
    /// [`Self::mapped_chars`], read once.
    pub(super) char_list: std::sync::OnceLock<Arc<[(char, u32)]>>,
    /// [`Self::name_owner`]'s glyph names to characters, read once.
    pub(super) named_chars: std::sync::OnceLock<std::collections::HashMap<String, char>>,
    /// [`Self::glyph_name`]'s names by glyph id, read once.
    pub(super) glyph_names: std::sync::OnceLock<Vec<Option<Box<str>>>>,
}

impl vectorcraft_doc::FileFontFace for FontFace {
    fn id(&self) -> u32 {
        self.id
    }

    fn bytes(&self) -> &[u8] {
        self.data()
    }
}

/// Where the ideographic character face (ICF) lies inside the ideographic em box: its distance
/// from each edge of the em box, in ems. `top` and `bottom` along a horizontal line, `right` and
/// `left` across a vertical one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct IcfMargins {
    pub top: f64,
    pub bottom: f64,
    pub right: f64,
    pub left: f64,
}

/// The lines under and through type in a face as the canvas draws them ([`crate::decorations`]), in
/// ems of the type's height (its size at its Vertical Scale).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecorationMetrics {
    /// From the baseline down to the underline's top edge.
    pub underline_offset: f64,
    pub underline_thickness: f64,
    pub strikethrough_thickness: f64,
}

/// The heights above the baseline, in ems, that Type on a Path's Align to Path runs along the
/// path ([`FontFace::path_align_heights`]). These are VectorCraft's own values.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PathAlignHeights {
    /// Ascender: the top of the face's em box ([`FontFace::em_box_top`]).
    pub(crate) top: f64,
    /// Descender (negative): the bottom of the font's bounding box (`head`), else the face's
    /// descent.
    pub(crate) bottom: f64,
    /// Center: half the height of the top of the H above the baseline in whole thousandths of an
    /// em, else half the OS/2 cap height, else the middle of the em box.
    pub(crate) center: f64,
}

/// The heights above the baseline, in ems, that Area Type Options › First Baseline takes from a face
/// for type measured by its letters ([`vectorcraft_doc::FirstBaselineMeasure::Letters`],
/// [`FontFace::letter_heights`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LetterHeights {
    /// Ascent: the top of the letter d, else the face's ascent.
    pub(crate) d_top: f64,
    /// Em Box Height: half an em above the center of an ideograph's cell in the face's vertical
    /// metrics, else the top of
    /// its em box ([`FontFace::em_box_top`]), else 0.88 em.
    pub(crate) box_top: f64,
}

/// The characters whose ink an ideographic face's em box is centered on, the first the face has.
const EM_BOX_IDEOGRAPHS: [char; 4] = ['永', '鬱', '곬', '・'];

/// A box-drawing character whose ink, in an ideographic face, is one em tall: the em box.
const EM_BOX_CROSS: char = '┼';

impl std::fmt::Debug for FontFace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FontFace({} {})", self.family, self.style)
    }
}

impl FontFace {
    pub(crate) fn data(&self) -> &[u8] {
        self.bytes.as_slice()
    }
    pub(crate) fn skrifa(&self) -> Option<skrifa::FontRef<'_>> {
        skrifa::FontRef::from_index(self.data(), self.index).ok()
    }
    /// Does the face have a table of glyphs with colours of their own: colour bitmaps, COLR layers or
    /// SVG documents?
    pub fn has_colour_glyphs(&self) -> bool {
        self.colour_bitmaps || self.colour_layers || self.svg_glyphs
    }
    /// Does glyph `gid` have COLR layers, an SVG document or a PNG bitmap within the size limits?
    /// Read from the face's tables without drawing the glyph, so [`crate::FontDb::colour_content`]
    /// can still give none, for a bitmap, layers or a document that do not read.
    pub fn is_colour_glyph(&self, gid: u32) -> bool {
        self.has_colour_glyphs()
            && self.skrifa().is_some_and(|f| {
                self.colour_layers && crate::colr::has_colour_glyph(&f, gid)
                    || self.svg_glyphs && crate::svg_glyph::has_document(&f, gid)
                    || self.colour_bitmaps && crate::bitmap::has_image(&f, gid)
            })
    }
    /// The face's nominal map from Unicode characters to glyphs: from a Unicode or symbol table, or
    /// from the Mac Roman table of a font with neither. Empty for a font with no table it reads,
    /// `None` when the font cannot be read. Reading it does not unpack a packed font.
    pub(crate) fn character_map(&self) -> Option<CharacterMap<'_>> {
        self.metadata().map(|font| CharacterMap::new(&font))
    }
    /// The face's names, metrics, axes and character map. Reading it does not unpack a packed font, whose
    /// outlines, layout and glyph metrics are left empty in it ([`FontBytes::metadata`]); [`Self::skrifa`]
    /// has those.
    pub(crate) fn metadata(&self) -> Option<skrifa::FontRef<'_>> {
        skrifa::FontRef::from_index(self.bytes.metadata(), self.index).ok()
    }
    /// What shapes text in the face; `None` when its font can't be read.
    pub(crate) fn shaping(&self) -> Option<&Shaping> {
        self.shaping.get_or_init(|| Shaping::of(&self.bytes, self.index, &self.variations)).as_ref()
    }
    /// The face as the shaper reads it: from the sorted copy ([`Shaping`]) when it has one, as
    /// [`Self::shaping`] and the shaping plans were made.
    pub(crate) fn hb(&self) -> Option<harfrust::FontRef<'_>> {
        let sorted_kern = self.shaping()?.sorted_kern.as_ref();
        harfrust::FontRef::from_index(sorted_kern.map_or_else(|| self.data(), |copy| copy.data()), self.index).ok()
    }
    /// The shaping plan for a buffer of `direction`, `script` and `language` shaped with
    /// `features` by `shaper` (made from this face's [`Self::shaping`]): the plan made earlier for
    /// the same properties, else a new one, which the face keeps for later (at most [`MAX_PLANS`]).
    /// A plan depends on these properties alone, so text shaped with it comes out as with a plan
    /// made for it.
    pub(crate) fn shape_plan(
        &self,
        shaper: &harfrust::Shaper<'_>,
        direction: harfrust::Direction,
        script: Option<harfrust::Script>,
        language: Option<&harfrust::Language>,
        features: &[harfrust::Feature],
    ) -> Arc<harfrust::ShapePlan> {
        #[cfg(any(test, feature = "test-fonts"))]
        if !crate::test_fonts::keeps_shape_plans() {
            return Arc::new(harfrust::ShapePlan::new(shaper, direction, script, language, features));
        }
        let instance = self.shaping().and_then(|shaping| shaping.instance.as_ref());
        let key = harfrust::ShapePlanKey::new(script, direction).language(language).instance(instance).features(features);
        let kept = |plans: &[Arc<harfrust::ShapePlan>]| plans.iter().rev().find(|p| key.matches(p)).cloned();
        if let Some(plan) = kept(&self.plans.lock().unwrap_or_else(|e| e.into_inner())) {
            return plan;
        }
        // Made without the lock held: other threads keep shaping with this face meanwhile.
        let plan = Arc::new(harfrust::ShapePlan::new(shaper, direction, script, language, features));
        let mut plans = self.plans.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(made) = kept(&plans) {
            return made;
        }
        if plans.len() >= MAX_PLANS {
            plans.remove(0);
        }
        plans.push(plan.clone());
        plan
    }
    /// Tests: how many shaping plans the face holds.
    #[cfg(test)]
    pub(crate) fn plans_kept(&self) -> usize {
        self.plans.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
    /// The face's index in its font file (collections hold several).
    pub(crate) fn index(&self) -> u32 {
        self.index
    }
    /// Where in a variable font's design space the face's outlines and metrics are taken (the
    /// default location for a static face).
    pub(crate) fn location(&self) -> LocationRef<'_> {
        LocationRef::from(&self.location)
    }
    /// The axis settings of the variable font's named instance this face is (`wght` 700 for
    /// Bold), in user units; empty for a static face and a variable font's default instance.
    /// The face's file holds the whole variable font: exporters that embed it pass these on.
    pub fn variations(&self) -> &[Variation] {
        &self.variations
    }
    /// The variation axes of the face's font (its `fvar` table, at most 64); none for a static
    /// face.
    pub fn axes(&self) -> Vec<VariationAxis> {
        let Some(f) = self.metadata() else { return vec![] };
        f.axes()
            .iter()
            .take(MAX_AXES)
            .map(|a| {
                let tag = a.tag().to_be_bytes();
                let fallback = || String::from_utf8_lossy(&tag).trim().to_string();
                let name = name(&f, &[a.name_id()]).unwrap_or_else(fallback);
                VariationAxis { tag, name, min: a.min_value(), default: a.default_value(), max: a.max_value(), hidden: a.is_hidden() }
            })
            .collect()
    }
    /// The face's setting of axis `tag`: its named instance's ([`Self::variations`]), else the
    /// axis default. `None` when the font has no such axis.
    pub fn axis_value(&self, tag: [u8; 4]) -> Option<f32> {
        let axis = self.axes().into_iter().find(|a| a.tag == tag)?;
        Some(self.variations.iter().find(|(t, _)| *t == tag).map_or(axis.default, |(_, v)| *v))
    }
    /// Unique id of this face within the process.
    pub fn id(&self) -> u32 {
        self.id
    }
    /// Does the face map `c` to a glyph?
    pub fn covers(&self, c: char) -> bool {
        self.character_map().is_some_and(|m| m.map(c).is_some())
    }
    /// Does the face map every character that `font` maps?
    pub(super) fn covers_font(&self, font: &skrifa::FontRef<'_>) -> bool {
        self.character_map().is_some_and(|own| CharacterMap::new(font).mappings().all(|(c, _)| own.map(c).is_some()))
    }
    /// Units per em.
    pub fn units_per_em(&self) -> f64 {
        self.upem
    }
    /// The underline and strikethrough of type in the face.
    pub fn decoration_metrics(&self) -> DecorationMetrics {
        let (offset, thickness) = self.underline;
        DecorationMetrics {
            underline_offset: -offset / self.upem,
            underline_thickness: thickness / self.upem,
            strikethrough_thickness: self.strikeout.1 / self.upem,
        }
    }
    /// (ascent, descent) in font units, both positive.
    pub fn vertical_metrics(&self) -> (f64, f64) {
        (self.ascent, self.descent)
    }
    /// The height of the lowercase letters in font units, positive (estimated from the ascent
    /// when the font has no OS/2 value).
    pub fn x_height(&self) -> f64 {
        self.x_height
    }
    /// The height of the capital letters in font units, positive (estimated from the ascent when
    /// the font has no OS/2 value).
    pub fn cap_height(&self) -> f64 {
        self.cap_height
    }
    /// The line gap the font asks for between lines, in font units (from the same table as
    /// [`vertical_metrics`](Self::vertical_metrics); 0 when it has none).
    pub fn line_gap(&self) -> f64 {
        self.metadata().map_or(0.0, |f| f64::from(f.metrics(Size::unscaled(), self.location()).leading)).max(0.0)
    }
    /// The height of the face's character cell on Windows (the OS/2 table's `usWinAscent` plus
    /// `usWinDescent`, at the face's location in a variable font), in font units; `None` when the
    /// font has no OS/2 table or the sum isn't positive.
    pub fn win_cell_height(&self) -> Option<f64> {
        self.win_ascent_descent().map(|(a, d)| a + d)
    }
    /// The face's character cell on Windows above and below the baseline (the OS/2 table's
    /// `usWinAscent` and `usWinDescent`, at the face's location in a variable font), in font
    /// units; `None` when the font has no OS/2 table or the sum isn't positive.
    pub fn win_ascent_descent(&self) -> Option<(f64, f64)> {
        use skrifa::raw::TableProvider;
        let f = self.metadata()?;
        let o = f.os2().ok()?;
        // A variable font's MVAR table moves usWinAscent (`hcla`) and usWinDescent (`hcld`):
        // https://learn.microsoft.com/en-us/typography/opentype/spec/mvar
        let varied = |tag: &[u8; 4]| {
            f.mvar().ok().and_then(|m| m.metric_delta(skrifa::Tag::new(tag), self.location().coords()).ok()).map_or(0.0, |d| d.to_f64())
        };
        let (a, d) = (f64::from(o.us_win_ascent()) + varied(b"hcla"), f64::from(o.us_win_descent()) + varied(b"hcld"));
        (a + d > 0.0 && (a + d).is_finite()).then_some((a, d))
    }
    /// The average width of the face's characters (the OS/2 table's `xAvgCharWidth`), in font
    /// units; `None` when the font has no OS/2 table or gives no positive width.
    pub fn average_char_width(&self) -> Option<f64> {
        use skrifa::raw::TableProvider;
        let w = f64::from(self.metadata()?.os2().ok()?.x_avg_char_width());
        (w > 0.0).then_some(w)
    }
    /// Every mapped character and its glyph id, sorted by code point (the Glyphs panel).
    pub fn chars(&self) -> Vec<(char, u32)> {
        self.mapped_chars().to_vec()
    }
    /// [`Self::chars`], read from the font once for the face and shared by every caller. Empty when
    /// the font cannot be read or maps no character.
    pub fn mapped_chars(&self) -> Arc<[(char, u32)]> {
        self.char_list
            .get_or_init(|| {
                let Some(map) = self.character_map() else { return Arc::from([]) };
                let mut v: Vec<(char, u32)> = map.mappings().filter_map(|(cp, g)| char::from_u32(cp).map(|c| (c, g.to_u32()))).collect();
                v.sort_unstable_by_key(|x| x.0);
                v.dedup_by_key(|x| x.0);
                v.into()
            })
            .clone()
    }
    /// Advance width of glyph `gid` in font units.
    pub fn advance(&self, gid: u32) -> f64 {
        self.skrifa()
            .and_then(|f| f.glyph_metrics(Size::unscaled(), self.location()).advance_width(GlyphId::new(gid)))
            .map(|a| a as f64)
            .unwrap_or(self.upem * 0.5)
    }
    /// Advance width of glyph `gid` in font units with its variation delta unrounded: at a variable
    /// font's non-default location, the `hmtx` advance plus the `HVAR` delta, or, without `HVAR`, the
    /// `gvar` delta of the advance phantom point. [`advance`](Self::advance) rounds that delta to a
    /// whole unit. The same as [`advance`](Self::advance) at the default location and when the font
    /// has neither table.
    pub fn unrounded_advance(&self, gid: u32) -> f64 {
        use skrifa::raw::TableProvider;
        let coords = self.location.coords();
        if coords.iter().all(|c| c.to_f32() == 0.0) {
            return self.advance(gid);
        }
        let Some(f) = self.skrifa() else { return self.advance(gid) };
        let g = GlyphId::new(gid);
        let Some(base) = f.glyph_metrics(Size::unscaled(), LocationRef::default()).advance_width(g) else { return self.advance(gid) };
        let delta = if let Ok(hvar) = f.hvar() {
            hvar.advance_delta(g, coords).map_or(0.0, |d| d.to_f64())
        } else if let (Ok(gvar), Ok(glyf), Ok(loca)) = (f.gvar(), f.glyf(), f.loca(None)) {
            // The phantom points are the left side bearing's, the advance's, the top's and the bottom's.
            gvar.phantom_point_deltas(&glyf, &loca, coords, g).ok().flatten().map_or(0.0, |d| (d[1].x - d[0].x).to_f64())
        } else {
            return self.advance(gid);
        };
        f64::from(base) + delta
    }
    /// The coordinates of the carets inside ligature glyph `gid`, in font units, in the order the
    /// font lists them: the font's ligature caret list (`GDEF` `LigCaretList`,
    /// <https://learn.microsoft.com/en-us/typography/opentype/spec/gdef>), one between each two
    /// characters the glyph stands for, each an x in horizontal text and a y (up from the baseline)
    /// in vertical text. A coordinate with a variation index (format 3 in a variable font) takes its
    /// delta from the `GDEF` item variation store at the face's location. Format 2 uses the
    /// unhinted outline point at the font's default variation location. Device-table adjustments
    /// for pixel sizes are not applied. `None` when the font lists no carets for the glyph, lists
    /// a number other than `count`, or gives a coordinate that cannot be resolved.
    fn ligature_caret_coordinates(&self, gid: u32, count: usize, vertical: bool) -> Option<Vec<f64>> {
        use skrifa::raw::TableProvider;
        use skrifa::raw::tables::gdef::CaretValue;
        use skrifa::raw::tables::layout::DeviceOrVariationIndex;
        use skrifa::raw::tables::variations::DeltaSetIndex;
        let font = self.skrifa()?;
        let gdef = font.gdef().ok()?;
        let list = gdef.lig_caret_list()?.ok()?;
        let index = list.coverage().ok()?.get(GlyphId::new(gid))?;
        let glyph = list.lig_glyphs().get(usize::from(index)).ok()?;
        if usize::from(glyph.caret_count()) != count {
            return None;
        }
        let carets = glyph
            .caret_values()
            .iter()
            .map(|c| match c.ok()? {
                CaretValue::Format1(v) => Some(f64::from(v.coordinate())),
                CaretValue::Format3(v) => {
                    let coordinate = f64::from(v.coordinate());
                    if v.device_offset().is_null() {
                        return Some(coordinate);
                    }
                    match v.device().ok()? {
                        DeviceOrVariationIndex::Device(_) => Some(coordinate),
                        DeviceOrVariationIndex::VariationIndex(ix) => {
                            let store = gdef.item_var_store()?.ok()?;
                            let index = DeltaSetIndex { outer: ix.delta_set_outer_index(), inner: ix.delta_set_inner_index() };
                            Some(coordinate + store.compute_delta(index, self.location.coords()).ok()?.to_f64())
                        }
                    }
                }
                CaretValue::Format2(v) => {
                    // Raw glyf points have no variation deltas applied. Do not use one at a
                    // non-default location, where it could put the caret in the wrong place.
                    if self.location.coords().iter().any(|c| c.to_f32() != 0.0) {
                        return None;
                    }
                    let mut visits = MAX_OUTLINE_VISITS;
                    let point = outline_points(&font, GlyphId::new(gid), 0, &mut visits)?.get(usize::from(v.caret_value_point_index())).copied()?;
                    Some(if vertical { point.1 } else { point.0 })
                }
            })
            .collect::<Option<Vec<f64>>>()?;
        (!carets.is_empty()).then_some(carets)
    }
    /// The caret positions inside ligature glyph `gid` set across, in font units from its left
    /// edge, left to right: the x coordinates of the font's ligature caret list. `None` when the
    /// font lists no carets for the glyph, lists a number other than `count`, or gives positions
    /// that are not increasing inside the glyph's advance with its variation delta unrounded
    /// ([`unrounded_advance`](Self::unrounded_advance)).
    pub fn ligature_carets(&self, gid: u32, count: usize) -> Option<Vec<f64>> {
        self.ligature_carets_and_advance(gid, count).map(|(carets, _)| carets)
    }
    /// [`ligature_carets`](Self::ligature_carets) with the [`unrounded_advance`](Self::unrounded_advance)
    /// they were checked against.
    pub(crate) fn ligature_carets_and_advance(&self, gid: u32, count: usize) -> Option<(Vec<f64>, f64)> {
        let carets = self.ligature_caret_coordinates(gid, count, false)?;
        let advance = self.unrounded_advance(gid);
        let inside = carets.iter().all(|x| *x > 0.0 && *x < advance) && carets.windows(2).all(|w| w[0] < w[1]);
        inside.then_some((carets, advance))
    }
    /// The caret positions inside ligature glyph `gid` standing upright in vertical type, in font
    /// units down from the top of its cell, top to bottom: the y coordinates of the font's ligature
    /// caret list, for a cell `cell` long whose top is `top` above the baseline. `None` when the
    /// font lists no carets for the glyph, lists a number other than `count`, or gives positions
    /// that are not increasing inside the cell.
    pub fn vertical_ligature_carets(&self, gid: u32, count: usize, top: f64, cell: f64) -> Option<Vec<f64>> {
        let carets = self.ligature_caret_coordinates(gid, count, true)?;
        let inside = carets.iter().all(|y| *y < top && *y > top - cell) && carets.windows(2).all(|w| w[0] < w[1]);
        inside.then(|| carets.iter().rev().map(|y| top - y).collect())
    }
    /// Glyph `gid` set upright in vertical type, from the font's vertical metrics: (its advance down
    /// the column, the height above the baseline of its vertical origin, which is the top of its
    /// cell), in font units. The origin is the `VORG` table's, else the glyph's top plus its top side bearing.
    /// At a variable font's non-default location both take their variation deltas unrounded. The
    /// advance takes the `VVAR` table's advance height delta. The origin takes `VVAR`'s origin delta
    /// with `VORG`, else the glyph's top at the location plus its top side bearing and `VVAR`'s
    /// delta for it. A font without `VVAR` takes the advance delta from the `gvar` deltas of the
    /// glyph's top and bottom phantom points, and a font whose `VVAR` has no top side bearing deltas
    /// takes the origin from the top phantom point: the default top plus the top side bearing, moved
    /// by its delta. A font with neither top side bearing deltas nor phantom points (`CFF2`
    /// outlines) takes the glyph's top at the location plus its top side bearing
    /// (<https://learn.microsoft.com/en-us/typography/opentype/spec/vvar>,
    /// <https://learn.microsoft.com/en-us/typography/opentype/spec/gvar>).
    /// `None` when the font has no vertical metrics (`vhea`/`vmtx`), or they make no sense.
    pub fn vertical_glyph(&self, gid: u32) -> Option<(f64, f64)> {
        use skrifa::raw::TableProvider;
        let f = self.skrifa()?;
        let vmtx = f.vmtx().ok()?;
        let g = GlyphId::new(gid);
        let coords = self.location.coords();
        let varied = coords.iter().any(|c| c.to_f32() != 0.0);
        let vvar = f.vvar().ok().filter(|_| varied);
        // The deltas of the phantom points: the left side bearing's, the advance's, the top's and the
        // bottom's, none for a glyph with no variation data (whose phantom points stay where they
        // are while its components' outlines may move). Read once, and only when `VVAR` leaves a
        // value out.
        let phantom_deltas = std::cell::OnceCell::new();
        let phantom = || {
            *phantom_deltas.get_or_init(|| match (varied, f.gvar(), f.glyf(), f.loca(None)) {
                (true, Ok(gvar), Ok(glyf), Ok(loca)) => {
                    gvar.phantom_point_deltas(&glyf, &loca, coords, g).ok().map(|d| d.unwrap_or([Default::default(); 4]))
                }
                _ => None,
            })
        };
        let advance_delta = match &vvar {
            Some(v) => v.advance_delta(g, coords).map_or(0.0, |d| d.to_f64()),
            None => phantom().map_or(0.0, |p| (p[2].y - p[3].y).to_f64()),
        };
        let advance = f64::from(vmtx.advance(g)?) + advance_delta;
        let top_at = |location| f.glyph_metrics(Size::unscaled(), location).bounds(g).map_or(self.ascent, |b| f64::from(b.y_max));
        let origin = match f.vorg() {
            Ok(vorg) => f64::from(vorg.vertical_origin_y(g)) + vvar.as_ref().and_then(|v| v.v_origin_y_delta(g, coords)).map_or(0.0, |d| d.to_f64()),
            Err(_) => {
                let side_bearing = f64::from(vmtx.side_bearing(g)?);
                match vvar.as_ref().and_then(|v| v.tsb_delta(g, coords)) {
                    Some(d) => top_at(self.location()) + side_bearing + d.to_f64(),
                    None => match phantom() {
                        Some(p) => top_at(LocationRef::default()) + side_bearing + p[2].y.to_f64(),
                        None => top_at(self.location()) + side_bearing,
                    },
                }
            }
        };
        let em = self.upem;
        // A glyph's cell is somewhere between a tenth of an em and a few ems, its top within a few
        // ems of the baseline: anything else is a damaged table.
        (advance > em * 0.1 && advance < em * 4.0 && origin.abs() < em * 4.0).then_some((advance, origin))
    }
    /// Height above the baseline of the centre of the face's ideographic em box, in ems: from its
    /// vertical metrics (an ideograph's cell), else the usual 0.38 (the box running from 0.12 em
    /// below the baseline to 0.88 em above it).
    pub fn ideographic_centre(&self) -> f64 {
        *self.ideographic_centre.get_or_init(|| self.ideograph_cell_centre().unwrap_or(0.38))
    }
    /// The centre of an ideograph's cell in the face's vertical metrics, in ems above the baseline.
    /// `None` for a face without an ideograph or without vertical metrics.
    fn ideograph_cell_centre(&self) -> Option<f64> {
        let gid = ['国', 'あ', '一'].into_iter().map(|c| self.glyph_for(c)).find(|g| *g != 0)?;
        self.vertical_glyph(gid).map(|(advance, origin)| (origin - advance * 0.5) / self.upem)
    }
    /// Give the face `centre` as its [`Self::ideographic_centre`], which nothing has read yet.
    #[cfg(test)]
    pub(crate) fn set_ideographic_centre(&self, centre: f64) {
        assert_eq!(self.ideographic_centre.set(centre), Ok(()), "the face's own centre was read before");
    }
    /// The ideographic character face as margins inside the em box ([`IcfMargins`]): from the
    /// font's BASE table as the OpenType baseline tags define it (`icfb`, `icft` against `ideo`,
    /// `idtp`), else, as that definition allows, from the bounds of some ideographs and kana
    /// averaged, else none (the ICF is the em box).
    /// <https://learn.microsoft.com/en-us/typography/opentype/spec/baselinetags>
    pub fn icf_margins(&self) -> IcfMargins {
        *self.icf_margins.get_or_init(|| self.icf_from_base().or_else(|| self.icf_from_glyphs()).unwrap_or_default())
    }

    /// The lines Type on a Path's Align to Path runs along the path, in ems above the baseline
    /// ([`PathAlignHeights`]): the top of the em box ([`Self::em_box_top`], else 0.88 em), the
    /// bottom of the font's bounding box, and half the height of the top of the H.
    pub(crate) fn path_align_heights(&self) -> PathAlignHeights {
        *self.path_align.get_or_init(|| {
            use skrifa::raw::TableProvider;
            let em = self.upem;
            let top = self.em_box_top().unwrap_or(0.88);
            let bottom =
                self.metadata().and_then(|f| f.head().ok()).map(|h| f64::from(h.y_min()) / em).filter(|b| b.is_finite() && *b <= 0.0 && *b > -4.0);
            // Measured from the baseline to the top of the H, as a cap height is, wherever its ink starts.
            let cap = self.glyph_ink('H').map(|(_, top)| top / em).or_else(|| self.os2_cap_height()).filter(|c| c.is_finite() && *c < 2.0);
            PathAlignHeights {
                top,
                bottom: bottom.unwrap_or(-self.descent / em),
                center: cap.map_or(top - 0.5, |cap| (cap * 1000.0).round() / 2000.0),
            }
        })
    }

    /// What First Baseline takes from the face for type measured by its letters ([`LetterHeights`]).
    /// A letter d whose top is not within four ems above the baseline doesn't count.
    pub(crate) fn letter_heights(&self) -> LetterHeights {
        *self.letter_heights.get_or_init(|| {
            let d = self.glyph_ink('d').map(|(_, top)| top / self.upem).filter(|top| *top > 0.0 && *top < 4.0);
            LetterHeights {
                d_top: d.unwrap_or(self.ascent / self.upem),
                box_top: self.ideograph_cell_centre().map(|centre| centre + 0.5).or_else(|| self.em_box_top()).unwrap_or(0.88),
            }
        })
    }

    /// The top of the face's em box, in ems above the baseline. A `BASE` table with an `ideo`
    /// baseline gives it: its `idtp`, else one em above `ideo`. In a face whose OS/2 code pages
    /// include Chinese, Japanese or Korean, it is the typographic ascender of the typographic box
    /// (else, in a TrueType face, of the `hhea` box) when that box holds the ink of the first of 永,
    /// 鬱, 곬 and ・ the face has, and is one em tall or leaves equal margins above and below the
    /// ink; a face with none of them needs the box to be one em tall. Else it is the top of a ┼
    /// one em tall, else the top of an em box centered on the ink. In any other face the em box is
    /// centered on the cap height: the OS/2 value, else the lower of the tops of H and O in whole
    /// thousandths of an em. `None` when none of these applies.
    pub(crate) fn em_box_top(&self) -> Option<f64> {
        use skrifa::raw::TableProvider;
        let f = self.skrifa()?;
        let em = self.upem;
        let sane = |v: f64| (v.is_finite() && v.abs() < 4.0).then_some(v);
        // A roman baseline below the ideographic one is a damaged table: the baselines are ignored.
        if let Some(h) = f.base().ok().and_then(|b| b.horiz_axis()).and_then(Result::ok).and_then(base_values)
            && let Some(&ideo) = h.get(b"ideo")
            && h.get(b"romn").is_none_or(|&romn| romn >= ideo)
        {
            return sane(h.get(b"idtp").copied().unwrap_or(ideo + em) / em);
        }
        // ulCodePageRange1 bits 17 to 21: JIS/Japan, Chinese Simplified, Korean Wansung, Chinese
        // Traditional and Korean Johab.
        let cjk = f.os2().ok().and_then(|o| o.ul_code_page_range_1()).is_some_and(|r| r & (0b1_1111 << 17) != 0);
        if !cjk {
            let lower_top = || {
                let ((_, h), (_, o)) = (self.glyph_ink('H')?, self.glyph_ink('O')?);
                Some((h.min(o) / em * 1000.0).round() / 1000.0)
            };
            let cap = self.os2_cap_height().or_else(lower_top).filter(|c| c.is_finite() && *c > 0.0 && *c < 2.0)?;
            return Some((cap + 1.0) * 0.5);
        }
        // Heights in 65,536ths of an em, as the em box is kept.
        let units = |v: f64| (v / em * 65536.0).round();
        let ink = EM_BOX_IDEOGRAPHS.into_iter().find_map(|c| self.glyph_ink(c));
        // A variable font's MVAR table moves the OS/2 typographic ascender (`hasc`) and descender
        // (`hdsc`); it has no tags for the `hhea` ascender and descender, which do not vary:
        // https://learn.microsoft.com/en-us/typography/opentype/spec/mvar
        let varied = |tag: &[u8; 4]| {
            f.mvar().ok().and_then(|m| m.metric_delta(skrifa::Tag::new(tag), self.location().coords()).ok()).map_or(0.0, |d| d.to_f64())
        };
        let typo = f
            .os2()
            .ok()
            .map(|o| (f64::from(o.s_typo_ascender()) + varied(b"hasc"), f64::from(o.s_typo_descender()) + varied(b"hdsc")))
            .filter(|(ascent, descent)| ascent > descent)
            .or_else(|| {
                let truetype = f.table_data(skrifa::Tag::new(b"glyf")).is_some();
                f.hhea().ok().filter(|_| truetype).map(|h| (f64::from(h.ascender().to_i16()), f64::from(h.descender().to_i16())))
            })
            .filter(|(ascent, descent)| ascent > descent);
        if let Some((ascent, descent)) = typo {
            let one_em = units(ascent - descent) == 65536.0;
            let holds = match ink {
                None => one_em,
                Some((lo, hi)) => hi <= ascent && lo >= descent && (one_em || units((ascent - hi) - (lo - descent)).abs() <= 197.0),
            };
            if holds {
                return sane(ascent / em);
            }
        }
        if let Some((lo, hi)) = self.glyph_ink(EM_BOX_CROSS)
            && (65535.0..=65537.0).contains(&units(hi - lo))
        {
            return sane(hi / em);
        }
        ink.and_then(|(lo, hi)| sane((lo + hi) / em * 0.5 + 0.5))
    }

    /// The bottom and top of the ink of `c`'s glyph, in font units; `None` when the face has no
    /// glyph for it, or the glyph has no ink.
    fn glyph_ink(&self, c: char) -> Option<(f64, f64)> {
        let g = self.glyph_for(c);
        if g == 0 {
            return None;
        }
        let b = self.skrifa()?.glyph_metrics(Size::unscaled(), self.location()).bounds(GlyphId::new(g))?;
        Some((f64::from(b.y_min), f64::from(b.y_max))).filter(|(lo, hi)| hi > lo)
    }

    /// The cap height of the OS/2 table, in ems; `None` without one.
    fn os2_cap_height(&self) -> Option<f64> {
        self.metadata()?.metrics(Size::unscaled(), self.location()).cap_height.map(|c| f64::from(c) / self.upem).filter(|c| *c > 0.0)
    }

    /// The height of the face that a font size measures with `reference`, in ems: 1 for the em
    /// box; the cap height or x height of its OS/2 table; the height of its ideographic character
    /// face ([`Self::icf_margins`]), or across a `vertical` line its width. None for a face whose
    /// font has no such value (an OS/2 table without the heights, no ICF), or one outside 0.1 to
    /// 2 ems.
    pub fn font_height(&self, reference: vectorcraft_doc::FontHeightReference, vertical: bool) -> Option<f64> {
        use vectorcraft_doc::FontHeightReference as R;
        let units = |v: Option<f32>| v.map(f64::from).map(|v| v / self.upem);
        let h = match reference {
            R::EmBox => Some(1.0),
            R::CapHeight => units(self.metadata()?.metrics(Size::unscaled(), self.location()).cap_height),
            R::XHeight => units(self.metadata()?.metrics(Size::unscaled(), self.location()).x_height),
            R::IcfBox => {
                let m = self.icf_margins();
                (m != IcfMargins::default()).then_some(if vertical { 1.0 - m.left - m.right } else { 1.0 - m.top - m.bottom })
            }
        };
        h.filter(|h| (0.1..=2.0).contains(h))
    }

    /// [`Self::icf_margins`] from the BASE table: the ICF's bottom edge `icfb` (top edge `icft`, else
    /// as far below the em box top) against the em box `ideo` .. `idtp` (else the OS/2 typographic
    /// descender, and one em above it); across vertical lines, `icfb` and `icft` of the vertical
    /// axis against 0 .. `idtp` (else the horizontal margin, and one em).
    pub(crate) fn icf_from_base(&self) -> Option<IcfMargins> {
        use skrifa::raw::TableProvider;
        let f = self.skrifa()?;
        let base = f.base().ok()?;
        let em = self.upem;
        let h = base_values(base.horiz_axis()?.ok()?)?;
        let icfb = *h.get(b"icfb")?;
        let em_bottom = match h.get(b"ideo") {
            Some(v) => *v,
            None => f64::from(f.os2().ok()?.s_typo_descender()),
        };
        let em_top = h.get(b"idtp").copied().unwrap_or(em_bottom + em);
        let margin = icfb - em_bottom;
        let icf_top = h.get(b"icft").copied().unwrap_or(em_top - margin);
        let v = base.vert_axis().and_then(Result::ok).and_then(base_values).unwrap_or_default();
        let icf_left = v.get(b"icfb").copied().unwrap_or(margin);
        let em_right = v.get(b"idtp").copied().unwrap_or(em);
        let icf_right = v.get(b"icft").copied().unwrap_or(em_right - icf_left);
        let m = IcfMargins { top: (em_top - icf_top) / em, bottom: margin / em, right: (em_right - icf_right) / em, left: icf_left / em };
        // Inside the em box, short of its middle: anything else is a damaged table.
        [m.top, m.bottom, m.right, m.left].iter().all(|x| (0.0..0.5).contains(x)).then_some(m)
    }

    /// [`Self::icf_margins`] from the ink of some ideographs and kana: each edge's margin to the em
    /// box (its centre [`Self::ideographic_centre`], one em high and wide), averaged.
    pub(crate) fn icf_from_glyphs(&self) -> Option<IcfMargins> {
        let f = self.skrifa()?;
        let metrics = f.glyph_metrics(Size::unscaled(), self.location());
        let em = self.upem;
        let (em_bottom, em_top) = ((self.ideographic_centre() - 0.5) * em, (self.ideographic_centre() + 0.5) * em);
        let boxes: Vec<_> = ['国', '東', '永', '書', 'あ', 'ア']
            .into_iter()
            .map(|c| self.glyph_for(c))
            .filter(|g| *g != 0)
            .filter_map(|g| metrics.bounds(GlyphId::new(g)))
            .collect();
        if boxes.is_empty() {
            return None;
        }
        let n = boxes.len() as f64;
        let mean = |v: &dyn Fn(&skrifa::metrics::BoundingBox) -> f32| boxes.iter().map(|b| f64::from(v(b))).sum::<f64>() / n;
        let m = IcfMargins {
            top: (em_top - mean(&|b| b.y_max)) / em,
            bottom: (mean(&|b| b.y_min) - em_bottom) / em,
            right: (em - mean(&|b| b.x_max)) / em,
            left: mean(&|b| b.x_min) / em,
        };
        [m.top, m.bottom, m.right, m.left].iter().all(|x| (0.0..0.5).contains(x)).then_some(m)
    }

    /// Glyph id for `c` (0 = .notdef).
    pub fn glyph_for(&self, c: char) -> u32 {
        self.character_map().and_then(|m| m.map(c)).map(|g| g.to_u32()).unwrap_or(0)
    }
    /// The file the face was read from (cataloged system fonts).
    pub fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }
    /// The real path the face's file had when its bytes were read from it, as the system named the
    /// open file ([`FontDb::read_opened_file`]). A file put at [`Self::path`] since doesn't change it.
    pub fn real_path(&self) -> Option<&std::path::Path> {
        self.real_path.as_deref()
    }
    /// Is the face's file unchanged since the face was read from it: the same size and
    /// modification time, as [`FontDb::load_read_face`] requires? True for a face without a file or
    /// without a stamp.
    pub fn file_unchanged(&self) -> bool {
        stamp_current(self.path.as_deref(), self.file_stamp)
    }
    /// The bytes of the face's font file (a collection holds several faces). A built-in font stored
    /// deflated is unpacked now; they are empty when its data is damaged.
    pub fn file_data(&self) -> &[u8] {
        self.data()
    }
    /// A font file with the face's names, metrics, axes and character map, at the same index as in
    /// [`Self::file_data`]. Reading it unpacks nothing: for a built-in font stored deflated, tables
    /// such as the outlines, layout and glyph metrics can be empty in it. For any other font it is the whole file.
    pub fn metadata_data(&self) -> &[u8] {
        self.bytes.metadata()
    }
    /// The embedding permissions of the OS/2 table (`fsType`; 0, installable, when it has none).
    pub fn fs_type(&self) -> u16 {
        self.metadata().and_then(|f| crate::embed::fs_type_of(&f)).unwrap_or(0)
    }
    /// May the font file be copied along with a document? Its license allows embedding its
    /// outlines, as exports check it ([`Self::embedding`]).
    pub fn embeddable(&self) -> bool {
        self.embedding() != crate::embed::Embedding::Forbidden
    }
    /// The face's index in its font file ([`Self::file_data`]; collections hold several).
    pub fn face_index(&self) -> u32 {
        self.index
    }
    /// The face's PostScript name, as PostScript files name fonts (`SourceSans3-Bold`): name ID 6;
    /// for a named instance of a variable font (whose name ID 6 is the default instance's), its
    /// prefix and style (`SourceSans3-Semibold`). Without one, its family and style.
    pub fn postscript_name(&self) -> String {
        let squeeze = |s: &str| -> String { s.chars().filter(|c| c.is_ascii_graphic() && !"[](){}<>/%".contains(*c)).collect() };
        let own = self.metadata().and_then(|f| localized(&f, StringId::POSTSCRIPT_NAME).into_iter().map(|(_, s)| s).next()).map(|s| squeeze(&s));
        match own.filter(|s| !s.is_empty()) {
            Some(name) if self.variations.is_empty() => name,
            own => {
                let prefix = own.as_deref().and_then(|n| n.split('-').next()).map_or_else(|| squeeze(&self.family), str::to_string);
                format!("{prefix}-{}", squeeze(&self.style))
            }
        }
    }
    /// The face's PostScript names with their original case and punctuation: name ID 6 for a
    /// static face or a variable font's default face, and [`Self::postscript_name`] for a face
    /// with instance coordinates. Variable faces also have `<prefix>-<style>` (the variations
    /// PostScript name prefix, else the family, without spaces) and the matching `fvar` record's
    /// names. The default face includes each default-coordinate instance's synthesized name and
    /// PostScript name strings.
    pub fn postscript_names(&self) -> Vec<String> {
        let Some(font) = self.metadata() else { return vec![] };
        let at_default = self.variations.is_empty();
        let mut names = if at_default { all_names(&font, StringId::POSTSCRIPT_NAME) } else { vec![self.postscript_name()] };
        let axes = font.axes();
        if !axes.is_empty() && axes.len() <= MAX_AXES {
            let style = norm(&self.style);
            let squeeze = |s: &str| -> String { s.chars().filter(|c| c.is_ascii_graphic() && !"[](){}<>/%".contains(*c)).collect() };
            let prefix = name(&font, &[StringId::VARIATIONS_POSTSCRIPT_NAME_PREFIX]).unwrap_or_else(|| self.family.clone());
            let push_alias = |names: &mut Vec<String>, style: &str| {
                let alias = format!("{}-{}", squeeze(&prefix), squeeze(style));
                if !prefix.is_ascii() || !style.is_ascii() {
                    // The scanner's normalized key keeps non-ASCII letters and digits.
                    let original = format!("{prefix}-{style}");
                    let key = norm(&original);
                    if key != norm(&alias) && self.keys.postscript.contains(&key) && !names.contains(&original) {
                        names.push(original);
                    }
                }
                if !names.contains(&alias) {
                    names.push(alias);
                }
            };
            let mut ids = Vec::new();
            for inst in font.named_instances().iter().take(MAX_INSTANCES) {
                let mut coords = inst.user_coords();
                let matches = axes.iter().all(|axis| {
                    let tag = axis.tag().to_be_bytes();
                    coords.next().is_some_and(|coord| {
                        if at_default {
                            (coord - axis.default_value()).abs() < 1e-3
                        } else {
                            self.variations.iter().any(|&(t, value)| t == tag && value == coord)
                        }
                    })
                });
                if !matches || coords.next().is_some() {
                    continue;
                }
                let subfamily = name(&font, &[inst.subfamily_name_id()]);
                if at_default {
                    if let Some(subfamily) = subfamily {
                        push_alias(&mut names, &subfamily);
                    }
                } else if !subfamily.is_some_and(|s| norm(&s) == style) {
                    continue;
                }
                if let Some(id) = inst.postscript_name_id().filter(|id| !ids.contains(id)) {
                    names.extend(all_names(&font, id));
                    if !at_default {
                        break;
                    }
                    ids.push(id);
                }
            }
            push_alias(&mut names, &self.style);
        }
        names
    }
    /// The other PostScript names of a font built from several of a file's fonts
    /// ([`crate::build_merged_file_font`]); none for a font built from one.
    pub fn merged_postscript_names(&self) -> Vec<String> {
        let Some(f) = self.metadata() else { return vec![] };
        (crate::file_font::MERGED_NAME_ID..)
            .take(crate::file_font::MAX_MERGED_NAMES)
            .map_while(|id| localized(&f, StringId::new(id)).into_iter().map(|(_, name)| name).next())
            .collect()
    }
    /// Glyph IDs mapped only to supply characters of ligatures in a synthesized file font.
    pub fn file_ligature_components(&self) -> Option<std::ops::Range<u32>> {
        use skrifa::raw::TableProvider;
        let face = self.metadata()?;
        let table = face.table_data(skrifa::Tag::new(crate::file_font::LIGATURE_COMPONENTS_TAG))?;
        let &[first_hi, first_lo, end_hi, end_lo] = table.as_bytes() else { return None };
        let first = u16::from_be_bytes([first_hi, first_lo]);
        let end = u16::from_be_bytes([end_hi, end_lo]);
        (first != 0 && first < end && end <= face.maxp().ok()?.num_glyphs()).then_some(u32::from(first)..u32::from(end))
    }
    /// Are the face's outlines TrueType (`glyf`), not PostScript (`CFF `)?
    pub fn is_truetype(&self) -> bool {
        self.metadata().is_some_and(|f| f.table_data(skrifa::Tag::new(b"glyf")).is_some())
    }
    /// The kind of outlines the face's glyphs are drawn from ([`outline_format_of`]).
    pub fn outline_format(&self) -> Option<OutlineFormat> {
        self.metadata().and_then(|f| outline_format_of(&f))
    }
}

/// The kind of outlines a face's glyphs are drawn from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutlineFormat {
    /// Quadratic outlines in a `glyf` table.
    TrueType,
    /// PostScript outlines in a `CFF ` or `CFF2` table.
    Cff,
}

/// The kind of outlines `font`'s glyphs are drawn from: TrueType when it has a `glyf` table, else
/// CFF when it has a `CFF ` or `CFF2` table. None for a font with neither (outlines in `VARC`
/// alone, color bitmaps only).
pub(crate) fn outline_format_of(font: &skrifa::FontRef<'_>) -> Option<OutlineFormat> {
    let has = |tag: &[u8; 4]| font.table_data(skrifa::Tag::new(tag)).is_some();
    if has(b"glyf") {
        Some(OutlineFormat::TrueType)
    } else if has(b"CFF ") || has(b"CFF2") {
        Some(OutlineFormat::Cff)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The outline format comes from the tables the font holds.
    #[test]
    fn outline_format_follows_the_outline_tables() {
        let format = |tables: &[(&[u8; 4], &[u8])]| {
            let font = crate::fontdb::sfnt_of(tables).unwrap_or_default();
            outline_format_of(&skrifa::FontRef::new(&font).unwrap())
        };
        let table = [0_u8; 4];
        assert_eq!(format(&[(b"glyf", &table), (b"loca", &table)]), Some(OutlineFormat::TrueType));
        assert_eq!(format(&[(b"CFF ", &table)]), Some(OutlineFormat::Cff));
        assert_eq!(format(&[(b"CFF2", &table)]), Some(OutlineFormat::Cff));
        assert_eq!(format(&[(b"VARC", &table)]), None);
        assert_eq!(format(&[(b"sbix", &table)]), None);
        // The built-in faces are TrueType.
        let face = crate::FontDb::global().resolve("Source Sans 3", "Regular").map(|(f, _)| f).unwrap();
        assert_eq!(face.outline_format(), Some(OutlineFormat::TrueType));
    }
}
