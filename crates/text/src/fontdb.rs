//! Font database: bundled OFL fonts, user fonts, the installed system fonts (cataloged once, loaded
//! on demand), outline cache.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use kurbo::BezPath;
use skrifa::instance::{Location, LocationRef, Size};
use skrifa::outline::OutlinePen;
use skrifa::raw::FileRef;
use skrifa::string::StringId;
use skrifa::{GlyphId, MetadataProvider, Tag};

use crate::GlyphImage;
use crate::colr::ColourContent;
use vectorcraft_doc::color::Color;

mod added;
mod alternates;
mod build;
mod cache;
mod candidates;
mod composite;
mod css_face;
mod db;
mod demand;
mod dirs;
mod document;
mod face;
#[cfg(not(target_arch = "wasm32"))]
mod file_coverage;
mod glyph_pen;
mod gsub;
mod host;
mod installed;
mod kern_order;
mod lookup;
mod mark_sets;
mod names;
mod opened;
mod scan;
mod stylistic_sets;
mod traits;
#[cfg(not(target_arch = "wasm32"))]
mod type1;
mod unavailable;
mod wait;
mod wanted;

#[cfg(test)]
pub(crate) use added::recently_added_of;
pub use added::{RECENTLY_ADDED_WITHIN, RecentlyAdded};
pub use alternates::GlyphAlternate;
pub(crate) use alternates::listed;
pub use build::{css_style_name, style_weight};
#[cfg(test)]
use cache::GlyphCache;
use cache::{CanonicalNames, GlyphColours, GlyphImages};
pub use candidates::PostscriptCandidates;
pub use composite::{CompositeCoverage, LentCompositeFonts, try_with_deep_stack, with_deep_stack};
use craft::font_catalog::Catalog;
#[cfg(test)]
use craft::font_catalog::LocalizedName;
pub use css_face::{CssFace, CssFaceGap};
pub use dirs::{
    PlatformFontFiles, SavedFontDirs, app_font_dir, save_user_font_dirs, set_app_font_dir, set_platform_font_files, set_platform_font_files_complete,
    set_saved_font_list_dir, set_user_font_dirs, set_user_font_dirs_confined, system_font_dirs, take_back_user_font_dirs, user_font_dirs,
};
#[cfg(test)]
pub(crate) use dirs::{sfnt_of, uses_font_service};
pub use document::{DocumentFont, DocumentFontFile};
use face::Instances;
pub(crate) use face::PathAlignHeights;
pub(crate) use face::inter_regular;
pub use face::{DecorationMetrics, FALLBACK_FAMILY, FontFace, IcfMargins, OutlineFormat};
#[cfg(test)]
pub(crate) use face::{MAX_LIVE_INSTANCES, MAX_OUTLINE_VISITS, outline_glyphs_read};
pub(crate) use glyph_pen::FlipPen;
pub use gsub::{
    FeatureGlyph, FeatureGlyphs, GlyphCategory, GlyphCategoryKind, GlyphOrigin, JoiningPosition, LigatureText, Substitution, SubstitutionKind,
};
pub use host::{FaceRequest, HostIndexError, Refusal, Settled};
pub use installed::{InstalledFace, UnloadedFile};
#[cfg(not(target_arch = "wasm32"))]
use names::SysFallback;
#[cfg(test)]
pub use names::THAI_FAMILIES;
#[cfg(test)]
use names::{family_names, norm, pick_native_label};
pub use opened::OpenedFont;
pub(crate) use scan::MAX_FACES;
#[cfg(test)]
use scan::enumerate_faces;
#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) use scan::file_face_names_within;
pub use scan::{is_font_file, is_suitcase};
pub use stylistic_sets::StylisticSet;
#[cfg(test)]
use traits::{Alias, FaceKeys, face_names};
pub use traits::{FontClass, FontLikeness, FontMatch, FontTraits, GENERIC_FAMILIES, is_generic_family};
#[cfg(test)]
pub(crate) use traits::{alias_lists, face_styles, on_faces_published};
pub use unavailable::{
    CARRIED_FONTS_NOTE, CARRIED_STYLES_NOTE, LACKING_GLYPHS_NOTE, MISSING_FONTS_NOTE, MISSING_STYLES_NOTE, OTHER_FACES_NOTE, TYPE1_FONTS_NOTE,
    UnavailableFonts, for_each_text,
};
pub use wait::{FontWait, FontWaitGuard};
pub use wanted::{LookedAt, WantedFont, WantedFonts};

/// Weak indexes of live file-font resources, by content hash (collisions checked by bytes) and id.
#[derive(Default)]
pub(super) struct FileFaces {
    pub(super) by_key: HashMap<String, Vec<std::sync::Weak<FontFace>>>,
    pub(super) by_id: HashMap<u32, std::sync::Weak<FontFace>>,
    /// Only each admitted face's own byte allocation, never an unbounded list of alias owners.
    pub(super) by_blob: HashMap<usize, std::sync::Weak<FontFace>>,
}

/// How many live fonts files carried the database admits at most (each shares its document's bytes).
pub const MAX_FILE_FACES: usize = 4096;

/// Process-wide font database.
pub struct FontDb {
    faces: RwLock<Vec<Arc<FontFace>>>,
    bundled: std::sync::OnceLock<()>,
    /// Optional craft-font subset for tests that model the web's selected `WEB_FONTS` rows.
    #[cfg(test)]
    test_craft_fonts: Option<Vec<crate::craft_fonts::StaticFont>>,
    outlines: Mutex<HashMap<(u32, u32), Arc<BezPath>>>,
    /// The glyphs Retype has read from the loaded faces.
    pub(crate) kept_glyphs: Mutex<crate::retype::KeptGlyphs>,
    /// [`FontDb::glyph_image`]'s answers per (face, glyph), misses too.
    images: Mutex<GlyphImages>,
    colours: Mutex<GlyphColours>,
    /// The installed fonts: the system font scan's faces, found by any of their names
    /// ([`FontDb::catalog`]). Lookups by family name wait for its first scan, so what they find
    /// never depends on what ran before them. The first lookup registers the bundled faces,
    /// read from the binary in place.
    catalog: Arc<Catalog>,
    /// A catalog without fonts, for lookups that don't wait for the first scan ([`FontWait`]).
    no_installed: std::sync::OnceLock<Arc<Catalog>>,
    /// Whether a lookup was answered without the installed fonts ([`FontDb::answers_without_installed`]).
    stood_in: std::sync::atomic::AtomicBool,
    /// Whether the first scan was started in the background ([`FontDb::scan_in_background`]).
    #[cfg(not(target_arch = "wasm32"))]
    scan_asked: std::sync::atomic::AtomicBool,
    /// The faces open documents use from font files where they are ([`FontDb::use_document_fonts`]).
    documents: RwLock<Vec<document::DocumentFace>>,
    /// Fonts files carried for their type ([`vectorcraft_doc::FileFonts`]): apart from the faces,
    /// so no family name, font menu, fallback or PostScript name lookup finds them.
    pub(super) file_faces: RwLock<FileFaces>,
    /// Keeps [`FontDb::canonical`]'s answers for names other than the loaded and installed
    /// families until fonts are added or rescanned.
    canonical_cache: Mutex<CanonicalNames>,
    /// Non-empty axis ranges of cataloged font faces.
    file_axes: Mutex<css_face::FileAxes>,
    /// Families (lowercased) whose installed files were all loaded to find other versions of their
    /// faces (see [`FontDb::versions`]), or a face nearer a style than a loaded one standing in for
    /// it; a rescan forgets them.
    #[cfg(not(target_arch = "wasm32"))]
    version_scanned: RwLock<std::collections::HashSet<String>>,
    /// [`FontDb::family_list`] with the catalog's family list it was built from, built on demand
    /// and dropped when fonts are added or rescanned.
    family_cache: Mutex<Option<MenuFamilies>>,
    menu_cache: Mutex<Option<MenuFamilies>>,
    generation: AtomicU64,
    /// This database's [`FontDb::id`].
    id: u64,
    /// System fallback state: characters no system font covers.
    #[cfg(not(target_arch = "wasm32"))]
    sys: Mutex<SysFallback>,
    /// Faces instanced at the axis settings of type's Variable Font sliders ([`FontDb::instance`]).
    instances: Mutex<Instances>,
    /// Composite fonts (Type › Composite Fonts…) by lowercased name ([`FontDb::set_composite_font`]):
    /// type naming one as its family is set in its parts' fonts. A thread's guards can lend others
    /// in their place ([`FontDb::lend_composite_fonts`]).
    composites: RwLock<HashMap<String, Arc<vectorcraft_doc::CompositeFont>>>,
    /// The lookups of the custom character sets of the composite fonts held or lent, each built
    /// when first used.
    custom_classes: Mutex<composite::CustomClasses>,
    /// The font indexes a host gave and the faces of them type asked for (RFC-0034, [`host`]).
    host: Mutex<host::HostFonts>,
    /// Whether a host's indexes list any family: layout asks nothing of the host, and takes no
    /// lock for it, until one does.
    host_families_given: std::sync::atomic::AtomicBool,
    /// The faces a web build serves for documents on demand, and the ones type asked for
    /// ([`demand`]). `None` in a build that serves none.
    demand: Option<Mutex<demand::DemandFaces>>,
    /// The folders and files whose Type 1 fonts [`FontDb::unavailable_fonts`] names
    /// ([`type1`]): those its scan reads when it was made for tests or with
    /// [`FontDb::with_font_dirs`], else [`system_font_dirs`].
    #[cfg(not(target_arch = "wasm32"))]
    type1_dirs: Option<Vec<PathBuf>>,
    /// The last Type 1 search ([`FontDb::unavailable_fonts`]).
    #[cfg(not(target_arch = "wasm32"))]
    type1_cache: Mutex<Option<Type1Search>>,
}

/// A Type 1 search kept: the catalog's completed scans and the changes of VectorCraft's own font
/// folders then, and the fonts found.
#[cfg(not(target_arch = "wasm32"))]
type Type1Search = ((u64, u64), Arc<Vec<type1::Type1Names>>);

static NEXT_ID: AtomicU32 = AtomicU32::new(1);
const OUTLINE_CACHE_MAX: usize = 50_000;
/// The most glyph images [`FontDb::glyph_image`] keeps (each a PNG of some 10–60 KB).
const IMAGE_CACHE_MAX: usize = 4_096;
/// The most PNG bytes it keeps: a font can make each one up to [`crate::bitmap::MAX_PNG_BYTES`].
const IMAGE_CACHE_BYTES: usize = 64 << 20;
/// How many answers [`FontDb::canonical`] keeps at most. When it has kept that many, it clears
/// them before it keeps the next one.
const CANONICAL_CACHE_MAX: usize = 4_096;

/// A family list with the list it was built from: [`FontDb::family_list`] with the catalog's
/// families, [`FontDb::menu_family_list`] with [`FontDb::family_list`].
type MenuFamilies = (Arc<[String]>, Arc<[String]>);

#[cfg(test)]
mod alias_tests {
    use super::*;

    /// A one-table font holding a name table from (platform, language, name id, string) records:
    /// Windows Unicode (UTF-16) or Mac Roman (ASCII here).
    fn name_font(records: &[(u16, u16, u16, &str)]) -> Vec<u8> {
        let (mut head, mut strings) = (vec![], vec![]);
        let n = records.len() as u16;
        for v in [0, n, 6 + 12 * n] {
            head.extend_from_slice(&v.to_be_bytes());
        }
        for &(platform, lang, id, s) in records {
            let bytes: Vec<u8> = if platform == 3 { s.encode_utf16().flat_map(u16::to_be_bytes).collect() } else { s.as_bytes().to_vec() };
            let encoding = if platform == 3 { 1 } else { 0 };
            for v in [platform, encoding, lang, id, bytes.len() as u16, strings.len() as u16] {
                head.extend_from_slice(&v.to_be_bytes());
            }
            strings.extend(bytes);
        }
        head.extend(strings);
        let mut font = vec![0, 1, 0, 0, 0, 1, 0, 16, 0, 0, 0, 0];
        font.extend_from_slice(b"name");
        for v in [0u32, 28, head.len() as u32] {
            font.extend_from_slice(&v.to_be_bytes());
        }
        font.extend(head);
        font
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_file_search_for_uncovered_characters_stops_at_its_budget() {
        let db = FontDb::with_font_dirs(vec![]);
        // The first search scans the font folders, which starts the count again.
        db.system_fallback('\u{E001}');
        db.sys.lock().unwrap().file_searches = names::MAX_FILE_SEARCHES;
        assert!(!db.system_fallback('\u{E000}'));
        let sys = db.sys.lock().unwrap();
        assert_eq!(sys.file_searches, names::MAX_FILE_SEARCHES);
        assert!(!sys.misses.contains(&'\u{E000}'), "an unsearched character is not a remembered miss");
    }

    /// The file search for a character no loaded font covers skips font files over 40 MiB
    /// without reading them, and loads the same font at its own length.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_file_search_skips_font_files_over_40_mib() {
        use crate::{FileFontInfo, FileGlyph, build_file_font};
        use kurbo::Shape;
        let pua = '\u{E123}';
        let info = FileFontInfo { family: "Fallback Size Limit Regression".into(), style: "Regular".into(), ..Default::default() };
        let glyph = FileGlyph { ch: pua, outline: kurbo::Rect::new(0.0, 0.0, 500.0, 700.0).to_path(0.1), advance: 600.0 };
        let font = build_file_font(&info, &[glyph]).unwrap();
        // Removes the folder when dropped, so a panic part way through does not leave the 41 MiB file behind.
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let search = |name: &str, bytes: &[u8]| {
            let dir = TempDir(std::env::temp_dir().join(format!("vc-fallback-size-{}-{name}", std::process::id())));
            let _ = std::fs::remove_dir_all(&dir.0);
            std::fs::create_dir(&dir.0).unwrap();
            std::fs::write(dir.0.join("Pua.ttf"), bytes).unwrap();
            let db = FontDb::with_font_dirs(vec![dir.0.clone()]);
            let found = db.system_fallback(pua);
            std::fs::remove_dir_all(&dir.0).unwrap();
            found
        };
        assert!(search("small", &font), "a font at its own length is loaded");
        let mut padded = font.clone();
        padded.resize(41 << 20, 0);
        assert!(!search("padded", &padded), "the same font padded to 41 MiB is skipped");
    }

    #[test]
    fn a_collection_lists_at_most_max_faces() {
        let mut font = name_font(&[(3, 0x0409, 1, "Fam"), (3, 0x0409, 2, "Regular")]);
        let n = 1000u32;
        let base = 12 + 4 * n;
        let table = u32::from_be_bytes(font[20..24].try_into().unwrap()) + base;
        font[20..24].copy_from_slice(&table.to_be_bytes());
        let mut ttc = b"ttcf".to_vec();
        for v in [0x0001_0000, n] {
            ttc.extend_from_slice(&u32::to_be_bytes(v));
        }
        for _ in 0..n {
            ttc.extend_from_slice(&base.to_be_bytes());
        }
        ttc.extend(font);
        let faces = enumerate_faces(&ttc);
        assert!(!faces.is_empty());
        assert!(faces.len() <= MAX_FACES as usize, "{} faces", faces.len());
    }

    fn keys(records: &[(u16, u16, u16, &str)]) -> (String, String, FaceKeys) {
        let font = name_font(records);
        let f = skrifa::FontRef::new(&font).unwrap();
        let (family, style) = face_names(&f).unwrap();
        let k = FaceKeys::of(&f, &family, &style);
        (family, style, k)
    }

    const EN: u16 = 0x0409;
    const JA: u16 = 0x0411;

    /// Laid out like the name table of Hiragino Sans W3.
    const HIRAGINO_W3: &[(u16, u16, u16, &str)] = &[
        (1, 0, 1, "Hiragino Sans"),
        (1, 0, 2, "W3"),
        (3, EN, 1, "Hiragino Sans W3"),
        (3, EN, 2, "Regular"),
        (3, JA, 1, "ヒラギノ角ゴシック W3"),
        (3, JA, 2, "Regular"),
        (3, EN, 6, "HiraginoSans-W3"),
        (3, EN, 16, "Hiragino Sans"),
        (3, JA, 16, "ヒラギノ角ゴシック"),
        (3, EN, 17, "W3"),
        (3, JA, 17, "W3"),
    ];

    #[test]
    fn a_face_answers_to_its_names_in_every_language() {
        let (family, style, k) = keys(HIRAGINO_W3);
        assert_eq!((family.as_str(), style.as_str()), ("Hiragino Sans", "W3"));
        let aliases = Alias::of(&family, &style, &k);
        let find = |name: &str| aliases.iter().filter(|(n, _)| *n == norm(name)).map(|(_, a)| a.clone()).collect::<Vec<_>>();
        assert!(find("ヒラギノ 角ゴシック").iter().any(|a| a.family == "Hiragino Sans" && a.style.is_none()), "a family name in Japanese");
        let legacy = find("Hiragino Sans W3");
        assert!(legacy.iter().any(|a| a.style.as_deref() == Some("W3") && a.paired.as_deref() == Some("regular")), "{legacy:?}");
        assert!(!legacy.iter().any(|a| a.paired.as_deref() == Some("w3")), "Mac family + Windows style is no pair");
        assert!(find("HiraginoSans-W3").iter().any(|a| a.style.as_deref() == Some("W3") && a.paired.is_none()), "the PostScript name");
    }

    /// #394 Preferences › Type › Show Font Names in English: pick the non-English name-table label.
    #[test]
    fn pick_native_label_prefers_a_non_english_name_record() {
        let named = |language: &str, name: &str| LocalizedName { language: Some(language.into()), name: name.into() };
        assert_eq!(
            pick_native_label("Hiragino Sans", "en", &[named("en", "Hiragino Sans"), named("ja", "ヒラギノ角ゴシック")]).as_deref(),
            Some("ヒラギノ角ゴシック")
        );
        assert!(pick_native_label("Source Sans 3", "en", &[named("en", "Source Sans 3")]).is_none());
        let font = name_font(HIRAGINO_W3);
        let f = skrifa::FontRef::new(&font).unwrap();
        let (family, _) = face_names(&f).unwrap();
        assert_eq!(family, "Hiragino Sans");
        assert_eq!(pick_native_label(&family, "ja", &family_names(&f)).as_deref(), Some("ヒラギノ角ゴシック"));
    }

    /// Of names in several languages, the label is the one nearest the interface language: its own,
    /// for Chinese in the same characters before the others, else the first the font lists.
    #[test]
    fn pick_native_label_follows_the_interface_language() {
        let names: Vec<LocalizedName> =
            [(None, "Untagged"), (Some("ja"), "日本語名"), (Some("zh-Hans"), "简体名"), (Some("zh-TW"), "繁體名"), (Some("ko"), "한국어 이름")]
                .into_iter()
                .map(|(language, name)| LocalizedName { language: language.map(str::to_owned), name: name.to_owned() })
                .collect();
        let pick = |language: &str, names: &[LocalizedName]| pick_native_label("Example Sans", language, names);
        for (language, expected) in
            [("ja", "日本語名"), ("ko", "한국어 이름"), ("zh-hans", "简体名"), ("zh-hant", "繁體名"), ("de", "Untagged"), ("en", "Untagged")]
        {
            assert_eq!(pick(language, &names).as_deref(), Some(expected), "{language}");
        }
        assert_eq!(pick("zh-hant", &names[..3]).as_deref(), Some("简体名"), "Chinese in the other characters comes before another language");
        assert_eq!(pick("ja", &[]), None);
        let german = [LocalizedName { language: Some("de-DE".into()), name: "Example Sans".into() }, names[1].clone()];
        assert_eq!(pick("de", &german).as_deref(), Some("Example Sans"), "a German name that is the same as the English one");
    }

    /// A legacy name, which can name one weight, labels the family only in a language that the
    /// typographic names leave out.
    #[test]
    fn family_names_prefer_the_typographic_name_of_a_language() {
        const DE: u16 = 0x0407;
        const ZH_TW: u16 = 0x0404;
        const ZH_HK: u16 = 0x0C04;
        const ZH_MO: u16 = 0x1404;
        let names_of = |records| family_names(&skrifa::FontRef::new(&name_font(records)).unwrap());
        let names = names_of(&[
            (1, 0, 1, "Example Sans"),
            (3, EN, 1, "Example Sans Light"),
            (3, EN, 16, "Example Sans"),
            (3, DE, 1, "Example Sans Light"),
            (3, JA, 1, "例ゴシック Light"),
            (3, ZH_TW, 16, "範例黑體"),
            (3, ZH_MO, 1, "範例黑體 Light"),
            (3, ZH_TW, 16, "範例黑體"),
            (3, ZH_HK, 16, "範例黑體"),
        ]);
        let labels: Vec<&str> = names.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(labels, ["Example Sans", "範例黑體", "Example Sans", "例ゴシック Light"], "each once in a language, whatever the regions");
        assert_eq!(pick_native_label("Example Sans", "de", &names).as_deref(), Some("Example Sans"), "not the weight's name");
        let names = names_of(&[(3, EN, 16, "Example Sans"), (3, JA, 16, "Example Sans"), (3, JA, 1, "例ゴシック Light")]);
        assert_eq!(pick_native_label("Example Sans", "en", &names), None, "the font's Japanese name is its English one, not that of a weight");
        let named = |language: &str, name: &str| LocalizedName { language: Some(language.into()), name: name.into() };
        let label = pick_native_label("Example Sans", "zh-hant", &[named("zh-TW", "範例黑體"), named("zh-Hant", "範例黑體 Light")]);
        assert_eq!(label.as_deref(), Some("範例黑體"), "the typographic name is first, whatever the regions");
    }

    #[test]
    fn without_typographic_names_the_legacy_ones_are_the_familys() {
        let (family, style, k) = keys(&[(3, EN, 1, "Example Serif"), (3, EN, 2, "Bold Italic"), (3, JA, 1, "例セリフ"), (3, JA, 2, "太字斜体")]);
        assert_eq!((family.as_str(), style.as_str()), ("Example Serif", "Bold Italic"));
        assert!(k.families.contains(&norm("例セリフ")) && k.styles.contains(&norm("太字斜体")) && k.legacy.is_empty());
    }

    #[test]
    fn resolve_says_how_a_font_matched() {
        let db = FontDb::with_font_dirs(vec![]);
        let m = |f: &str, s: &str| db.resolve(f, s).map(|(face, m)| (face.family.clone(), face.style.clone(), m)).unwrap();
        assert_eq!(m("Source Sans 3", "Semibold"), ("Source Sans 3".into(), "Semibold".into(), FontMatch::Exact));
        assert_eq!(m("Source Sans 3", "Black").2, FontMatch::Style);
        assert_eq!(m("No Such Family", "Regular"), (FALLBACK_FAMILY.into(), "Regular".into(), FontMatch::Missing));
        // A PostScript name names its face, whatever style is asked for (text opened from a PDF).
        assert_eq!(m("SourceSans3-Semibold", "Regular"), ("Source Sans 3".into(), "Semibold".into(), FontMatch::Exact));
        let semi = db.find_postscript("sourcesans3-semibold").unwrap();
        assert_eq!(semi.style, "Semibold");
        assert!(db.find_postscript("NoSuchFont-Regular").is_none());
        assert!(db.has_family("SourceSans3-Regular"));
    }

    /// A PDF names a font by PostScript name; when it isn't installed the importer splits the name
    /// (`Honoka-Mincho` → Honoka, Mincho). Once a font of that PostScript name is installed, under
    /// a family name of its own (ほのか明朝), the split pair finds it.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_family_and_style_split_from_a_postscript_name_find_its_face() {
        // An installed face whose family name shares nothing with its PostScript name: Source
        // Sans 3 Semibold as the family Honoka Gothic, its PostScript name HonokaMinch-Semibold
        // (each name as long as the one it replaces, in the name table's UTF-16 and ASCII records).
        let mut data = std::fs::read(crate::tests::font_dir().join("SourceSans3-Semibold.ttf")).unwrap();
        for (from, to) in [("Source Sans 3", "Honoka Gothic"), ("SourceSans3", "HonokaMinch")] {
            let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
            for (from, to) in [(utf16(from), utf16(to)), (from.as_bytes().to_vec(), to.as_bytes().to_vec())] {
                let mut i = 0;
                while let Some(at) = data[i..].windows(from.len()).position(|w| w == from) {
                    data[i + at..i + at + to.len()].copy_from_slice(&to);
                    i += at + to.len();
                }
            }
        }
        let dir = std::env::temp_dir().join(format!("vc-fontdb-{}-split-postscript", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("HonokaGothic-Semibold.ttf"), data).unwrap();
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        // A PDF names it HonokaMinch-Semibold; an importer without the font split the name.
        let m = db.resolve("HonokaMinch", "Semibold").map(|(face, m)| (face.family.clone(), face.style.clone(), m)).unwrap();
        assert_eq!(m, ("Honoka Gothic".into(), "Semibold".into(), FontMatch::Exact));
        // Unknown names still fall back.
        assert_eq!(db.resolve("HonokaMinch", "Gothic").unwrap().1, FontMatch::Missing);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The database keeps at most [`CANONICAL_CACHE_MAX`] answers, and names asked for past that
    /// many still get the same answers.
    #[test]
    fn the_answers_kept_for_names_are_capped() {
        let db = FontDb::with_font_dirs(vec![]);
        for i in 0..=CANONICAL_CACHE_MAX {
            let name = format!("No Such Family {i}");
            assert_eq!(db.canonical(&name, "Regular"), (name.clone(), "Regular".into()));
        }
        assert!(db.canonical_cache.lock().unwrap().len() <= CANONICAL_CACHE_MAX);
        assert_eq!(db.canonical("SourceSans3-Semibold", "Regular"), ("Source Sans 3".into(), "Semibold".into()));
    }
}

#[cfg(test)]
mod race_tests {
    use super::*;

    #[test]
    fn a_family_loaded_by_another_thread_meanwhile_is_still_found() {
        // Two threads ask for the same installed family at once: each must get it, not the
        // fallback (the second one's load finds every face already added).
        let db: &'static FontDb = Box::leak(Box::new(FontDb::with_font_dirs(vec![crate::tests::font_dir()])));
        // Only the catalog knows Inter (the bundled faces are dropped).
        db.write_faces().retain(|f| f.family != "Inter");
        let threads: Vec<_> = (0..8).map(|_| std::thread::spawn(move || db.face("Inter", "Regular").map(|f| f.family.clone()))).collect();
        for t in threads {
            assert_eq!(t.join().unwrap().as_deref(), Some("Inter"));
        }
    }
}

#[cfg(test)]
mod no_hyphen_tests {
    use kurbo::Shape;
    use vectorcraft_doc::{CharStyle, TextKind, TextObject};

    use super::*;

    /// When no font has a hyphen, a line may still end at a soft hyphen, with nothing drawn and no
    /// room left there, and automatic hyphenation breaks no word.
    #[test]
    fn type_has_no_hyphen_and_no_gap_when_no_font_has_one() {
        const FAMILY: &str = "Lonely Sans";
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(crate::test_fonts::limited_font(FAMILY, "LonelySans-Regular", "internatolz ").expect("the test font builds")), 1);
        db.set_system_fallback(false);
        db.write_faces().retain(|f| f.family == FAMILY);
        let point = |text: &str| {
            let style = CharStyle { font_family: FAMILY.into(), size: 20.0, ..CharStyle::default() };
            TextObject::point(kurbo::Point::ZERO, text, style)
        };
        // Wide enough for "internationa", one letter past the hyphenation point after "internation".
        let area = |text: &str, hyphenate: bool, tracking: f64| {
            let mut t = point(text);
            t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&kurbo::Rect::new(0.0, 0.0, 105.0, 300.0).to_path(0.1)) };
            t.xf = kurbo::Affine::IDENTITY;
            t.para.justify = vectorcraft_doc::Justify::Center;
            t.para.hyphenate = hyphenate;
            t.runs[0].style.tracking = tracking;
            crate::layout(&db, &t)
        };
        let soft = area("internation\u{AD}alization", true, 0.0);
        assert_eq!(soft.lines.len(), 2, "{:?}", soft.lines);
        assert_eq!(soft.lines[0].end, "internation\u{AD}".len(), "the line ends at the soft hyphen");
        assert!(!soft.glyphs.iter().any(|g| g.len == 0), "no hyphen is drawn at the soft hyphen");
        let word = &crate::layout(&db, &point("internation")).lines[0];
        let (width, want) = (soft.lines[0].x1 - soft.lines[0].x0, word.x1 - word.x0);
        assert!((width - want).abs() < 1e-6, "no gap at the soft hyphen: {width} against {want}");
        // The tracking after the last letter (25/1000 of a 20 pt em) stays out of an aligned line.
        let tracked = area("internation\u{AD}alization", true, 25.0);
        let trailing: Vec<f64> = tracked.lines.iter().map(|l| l.trailing).collect();
        assert_eq!(trailing.len(), 2);
        assert!((trailing[0] - 0.5).abs() < 1e-9, "the line that ends at the soft hyphen: {trailing:?}");
        // Automatic hyphenation: the word breaks where it does with Hyphenate off.
        let [on, off] = [true, false].map(|hyphenate| area("internationalization", hyphenate, 0.0));
        let ends = |l: &crate::TextLayout| l.lines.iter().map(|l| l.end).collect::<Vec<_>>();
        assert_eq!(ends(&off), ["internationa".len(), "internationalization".len()]);
        assert_eq!(ends(&on), ends(&off));
        assert!(!on.glyphs.iter().any(|g| g.len == 0), "automatic hyphenation draws no hyphen");
    }

    #[test]
    fn a_blank_fallback_hyphen_does_not_hide_a_later_visible_hyphen() {
        let db = FontDb::with_font_dirs(vec![]);
        db.set_system_fallback(false);
        db.write_faces().clear();
        assert_eq!(db.add_font(crate::test_fonts::limited_font("Source Only", "SourceOnly-Regular", "a").unwrap()), 1);
        assert_eq!(db.add_font(crate::test_fonts::blank_hyphen_font("Blank Dash", "BlankDash-Regular").unwrap()), 1);
        assert_eq!(db.add_font(crate::test_fonts::limited_font("Visible Dash", "VisibleDash-Regular", "-").unwrap()), 1);
        let source = db.face("Source Only", "Regular").unwrap();
        let (face, gid) = crate::shape::find_hyphen(&db, &source, false).expect("a visible fallback hyphen");
        assert_eq!(face.family, "Visible Dash");
        assert!(!db.outline(&face, gid).elements().is_empty());
    }

    /// A loaded fallback font with a blank hyphen does not hide the visible one of a font that is
    /// installed and not loaded, nor does an installed font with a blank hyphen that is read first. A
    /// loaded font with a visible U+2010 comes before the installed one.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_blank_loaded_hyphen_does_not_hide_an_installed_visible_hyphen() {
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let blank = |family: &str, postscript: &str| crate::test_fonts::blank_hyphen_font(family, postscript).expect("the test font builds");
        let limited = |family: &str, postscript: &str, characters: &str| {
            crate::test_fonts::limited_font(family, postscript, characters).expect("the test font builds")
        };
        for (visible, unicode, expected) in [(true, false, Some("Installed Dash")), (false, false, None), (true, true, Some("Loaded Unicode Dash"))] {
            let dir = TempDir(std::env::temp_dir().join(format!("vc-installed-hyphen-{}-{visible}-{unicode}", std::process::id())));
            let _ = std::fs::remove_dir_all(&dir.0);
            std::fs::create_dir(&dir.0).unwrap();
            std::fs::write(dir.0.join("a-blank.ttf"), blank("Installed Blank Dash", "InstalledBlankDash-Regular")).unwrap();
            if visible {
                std::fs::write(dir.0.join("b-visible.ttf"), limited("Installed Dash", "InstalledDash-Regular", "-")).unwrap();
            }
            let db = FontDb::with_font_dirs(vec![dir.0.clone()]);
            db.write_faces().clear();
            // The first search scans the font folders, and a search the scan overtakes records no miss.
            assert!(!db.system_fallback('\u{E001}'));
            assert_eq!(db.add_font(limited("Source Only", "SourceOnly-Regular", "a")), 1);
            assert_eq!(db.add_font(blank("Blank Dash", "BlankDash-Regular")), 1);
            if unicode {
                assert_eq!(db.add_font(limited("Loaded Unicode Dash", "LoadedUnicodeDash-Regular", "\u{2010}")), 1);
            }
            let source = db.face("Source Only", "Regular").unwrap();
            let found = crate::shape::find_hyphen(&db, &source, false);
            assert_eq!(found.map(|(face, _)| face.family.clone()).as_deref(), expected);
            assert_eq!(db.sys.lock().unwrap().misses.contains(&'-'), expected.is_none(), "a search that finds no visible hyphen is made once");
        }
    }

    /// Color art that draws nothing is not a hyphen, though the glyph has an outline: it is drawn in
    /// place of the outline.
    #[test]
    fn a_fallback_hyphen_with_empty_color_art_is_passed_over() {
        use crate::test_fonts::{ClearArt, clear_color_hyphen_font};
        for art in [ClearArt::Empty, ClearArt::Transparent, ClearArt::Clipped] {
            let family = &format!("{art:?} Color Dash");
            let db = FontDb::with_font_dirs(vec![]);
            db.set_system_fallback(false);
            db.write_faces().clear();
            assert_eq!(db.add_font(crate::test_fonts::limited_font("Source Only", "SourceOnly-Regular", "a").expect("the test font builds")), 1);
            assert_eq!(db.add_font(clear_color_hyphen_font(family, art).expect("the test font builds")), 1);
            assert_eq!(db.add_font(crate::test_fonts::limited_font("Visible Dash", "VisibleDash-Regular", "-").expect("the test font builds")), 1);
            let clear = db.face(family, "Regular").unwrap();
            let gid = clear.glyph_for('-');
            assert!(!db.outline(&clear, gid).elements().is_empty(), "{family}: the glyph has an outline");
            assert!(db.glyph_colour(&clear, gid, Color::BLACK.into(), None).is_some(), "{family}: the glyph has color art");
            let source = db.face("Source Only", "Regular").unwrap();
            let (face, _) = crate::shape::find_hyphen(&db, &source, false).expect("a visible fallback hyphen");
            assert_eq!(face.family, "Visible Dash", "{family}");
        }
    }

    /// A fallback font that has U+2010 and no `-` gives the hyphen too.
    #[test]
    fn a_fallback_font_with_only_u2010_gives_the_hyphen() {
        let (own, other) = ("Lonely Sans", "Dash Sans");
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(crate::test_fonts::limited_font(own, "LonelySans-Regular", "a").expect("the test font builds")), 1);
        assert_eq!(db.add_font(crate::test_fonts::limited_font(other, "DashSans-Regular", "\u{2010}").expect("the test font builds")), 1);
        db.set_system_fallback(false);
        db.write_faces().retain(|f| f.family == own || f.family == other);
        let face = db.face(own, "Regular").expect("the font is loaded");
        let (hyphen, gid) = crate::shape::find_hyphen(&db, &face, false).expect("the other font has a hyphen");
        assert_eq!(hyphen.family, other);
        assert_ne!(gid, 0);
        assert_eq!(gid, hyphen.glyph_for('\u{2010}'));
    }
}

#[cfg(all(test, feature = "bundled-fonts"))]
mod bundled_catalog_tests {
    use super::*;

    fn bundled_in_catalog(catalog: &Catalog) -> usize {
        catalog.faces().iter().filter(|f| f.source == craft::font_catalog::Source::Bundled).count()
    }

    #[test]
    fn the_first_font_lookup_registers_the_bundled_faces() {
        let db = FontDb::with_font_dirs(Vec::new());
        assert_eq!(bundled_in_catalog(&db.catalog), 0, "creating the database does not inspect bundled fonts");
        assert!(!db.read_faces().is_empty(), "the first drawing lookup sees the bundled faces");
        let added = bundled_in_catalog(&db.catalog);
        assert!(added > 0, "the drawing lookup also registers the bundled faces for font pickers");
        // The catalog reads each bundled face from the file's one copy in memory, not from a copy of its own.
        let craft = crate::craft_fonts::document_fonts().into_iter().map(crate::craft_fonts::font_of);
        let files = super::face::BUNDLED.iter().copied().chain(craft);
        let embedded: Vec<*const u8> = files.map(|font| font.bytes().expect("the font unpacks").as_ptr()).collect();
        for face in db.catalog.faces().iter().filter(|f| f.source == craft::font_catalog::Source::Bundled) {
            let data = db.catalog.face_data(face).expect("a bundled face's bytes");
            let ptr = data.bytes().as_ptr();
            assert!(embedded.contains(&ptr), "{} {} is read from a copy of its font file", face.family, face.style);
        }
        // A lookup that only the catalog answers finds a bundled face.
        assert_eq!(db.by_postscript_name("SourceSans3-Bold"), Some(("Source Sans 3".to_string(), "Bold".to_string())));
        assert!(db.catalog().families().iter().any(|f| f == "Inter"), "font pickers list a bundled family");
        let document = crate::craft_fonts::document_fonts();
        assert!(!document.is_empty() || std::env::var_os("CRAFT_FONTS_REQUIRED").is_none(), "a required build has the folder's faces");
        for face in document {
            assert!(db.catalog().families().iter().any(|f| f == face.family), "font pickers list {} from the font folder", face.family);
        }
        assert_eq!(bundled_in_catalog(db.catalog()), added, "later reads add them no second time");
    }
}

#[cfg(test)]
mod image_cache_tests {
    use super::*;

    #[test]
    fn the_glyph_image_cache_keeps_its_bytes_within_its_budget() {
        // Images as large as a font may make them: no test font has enough of those to fill the
        // budget, so they're made here.
        let image = || {
            let blob = vectorcraft_doc::ImageBlob::png(vec![0; crate::bitmap::MAX_PNG_BYTES]);
            Some(Arc::new(GlyphImage { blob, width: 1, height: 1, xf: kurbo::Affine::IDENTITY, from_other_glyph: false }))
        };
        let mut cache = GlyphCache::default();
        for gid in 0..20 {
            cache.keep((1, gid), image());
            assert!(cache.bytes <= IMAGE_CACHE_BYTES, "{} bytes after {} images", cache.bytes, gid + 1);
        }
        // The same glyph again, as when two threads look it up at once, counts once.
        cache.keep((1, 19), image());
        assert_eq!(cache.bytes, cache.kept.values().flatten().map(|i: &Arc<GlyphImage>| i.blob.bytes.len()).sum::<usize>());
        // A glyph without an image costs nothing, and is still kept.
        cache.keep((1, 99), None);
        assert!(cache.kept.contains_key(&(1, 99)));
    }
}
