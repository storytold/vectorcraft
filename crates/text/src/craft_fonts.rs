//! Fonts from the optional craft-fonts build input (<https://github.com/storytold/craft-fonts>).
//!
//! Built with `CRAFT_FONTS_DIR=<craft-fonts checkout>`, [`CRAFT_FONTS`] holds every font in its
//! manifest (Japanese UI and document fonts, Arabic fonts and Noto Sans Thai); built without it,
//! it is empty and that text falls back to the installed system fonts. Release builds always set it. See `build.rs`.
//! Desktop builds read those faces from the font folder installed beside the program
//! (`font_folder.rs`) and embed only the tab-title face; web builds embed BIZ UDPGothic Regular.
//! The program stores the fonts compiled into it deflated ([`PACKED_FONTS`]) and unpacks each in
//! memory once, when its glyphs are first used.

use std::sync::LazyLock;

pub use craft_fonts_build::{EmbeddedFace, PackedFace, ServedFace};
use craft_fonts_build::{PackedFont, UnpackError};

/// The craft-fonts faces compiled in, deflated: the tab-title face on the desktop, BIZ UDPGothic
/// Regular on the web, and every face in a build made with `VECTORCRAFT_EMBED_FONTS=1`.
pub static PACKED_FONTS: &[PackedFace] = include!(concat!(env!("OUT_DIR"), "/craft_fonts.rs"));

/// The `assets/fonts` faces compiled in, deflated: Source Sans 3 Regular first. Empty without the
/// `bundled-fonts` feature.
pub(crate) static BUNDLED_FONTS: &[PackedFace] = include!(concat!(env!("OUT_DIR"), "/bundled_fonts.rs"));

/// The craft-fonts faces of the font folder, in manifest order, with the bytes of their mapped
/// files; none on the web and in a build that compiles every face in. The first use finds the folder
/// and maps its craft-fonts files; a file the folder lacks leaves its faces out.
pub static FOLDER_FONTS: LazyLock<Vec<EmbeddedFace>> = LazyLock::new(|| {
    #[cfg(not(target_arch = "wasm32"))]
    return crate::font_folder::FOLDER.craft_faces();
    #[cfg(target_arch = "wasm32")]
    Vec::new()
});

/// The names, scripts and roles of the craft-fonts faces of the build (empty unless built with
/// `CRAFT_FONTS_DIR`): [`FOLDER_FONTS`], then [`PACKED_FONTS`]. The `bytes` of a packed face are
/// empty here; [`with_bytes`] unpacks them.
pub static CRAFT_FONTS: LazyLock<Vec<EmbeddedFace>> =
    LazyLock::new(|| FOLDER_FONTS.iter().copied().chain(PACKED_FONTS.iter().map(PackedFace::described)).collect());

/// The font file of `face`, one of [`CRAFT_FONTS`].
pub(crate) fn font_of(face: &EmbeddedFace) -> StaticFont {
    let same = |packed: &&PackedFace| (packed.family, packed.style, packed.index) == (face.family, face.style, face.index);
    match PACKED_FONTS.iter().find(same) {
        Some(packed) if face.bytes.is_empty() => StaticFont::Packed(&packed.font),
        _ => StaticFont::File(face.bytes),
    }
}

/// `face`, one of [`CRAFT_FONTS`], with the bytes of its font file, unpacked now if it is packed. They
/// stay empty when a packed file is damaged.
pub fn with_bytes(face: &EmbeddedFace) -> EmbeddedFace {
    EmbeddedFace { bytes: font_of(face).bytes().unwrap_or_default(), ..*face }
}

/// A font file in the program or its font folder.
#[derive(Clone, Copy)]
pub(crate) enum StaticFont {
    /// The file's bytes.
    File(&'static [u8]),
    /// A file stored deflated, unpacked once and kept.
    Packed(&'static PackedFont),
}

impl StaticFont {
    /// A font with the file's names, metrics, axes and character map. Reading it unpacks nothing: a
    /// packed file's outlines, layout and glyph metrics are left empty in it.
    pub(crate) fn metadata(self) -> &'static [u8] {
        match self {
            Self::File(bytes) => bytes,
            Self::Packed(font) => font.metadata(),
        }
    }

    /// The file's bytes, unpacked now if they have not been.
    pub(crate) fn bytes(self) -> Result<&'static [u8], UnpackError> {
        match self {
            Self::File(bytes) => Ok(bytes),
            Self::Packed(font) => font.bytes(),
        }
    }
}

/// The bundled Inter Regular of the font folder, as a fallback face of the interface's font stack: it
/// draws the Latin, Greek and Cyrillic letters and the symbols (▲ ▼) that the framework's subset of
/// Inter leaves out. Empty without the `bundled-fonts` feature, when the font folder lacks it, and in
/// a build that compiles it in ([`packed_interface_faces`]).
pub static INTERFACE_FACES: LazyLock<Vec<EmbeddedFace>> = LazyLock::new(|| {
    let inter = |bytes| EmbeddedFace { family: "Inter", style: "Regular", scripts: &["Latn", "Grek", "Cyrl"], index: 0, bytes, role: None };
    crate::fontdb::inter_regular().map(inter).into_iter().collect()
});

/// The bundled Inter Regular in a build that compiles it in, for the same use as [`INTERFACE_FACES`].
pub fn packed_interface_faces() -> &'static [PackedFace] {
    let inter = BUNDLED_FONTS.iter().find(|face| (face.family, face.style) == ("Inter", "Regular"));
    inter.map(std::slice::from_ref).unwrap_or_default()
}

/// The craft-fonts faces the web build's interface font stack fetches from beside the wasm when its
/// text needs them: the `startup`, `demand` and `background+interface` lines of
/// `crates/text/web-fonts.txt` (empty unless built with `CRAFT_FONTS_DIR`). Documents take the
/// `demand` ones from here too ([`crate::FontDb::take_demand_faces`]).
#[cfg(target_arch = "wasm32")]
pub static SERVED_FONTS: &[ServedFace] = include!(concat!(env!("OUT_DIR"), "/craft_fonts_served.rs"));

/// A small face with the characters of 简体中文 and 한국어 that BIZ UDPGothic Regular lacks, cut from
/// Noto Sans CJK SC by `build.rs`. The web build's interface font stack adds it after
/// `SERVED_FONTS`, so that listing the languages does not fetch the whole Chinese or Korean face.
/// Empty unless built with a `CRAFT_FONTS_DIR` that has the Chinese face.
pub static LANGUAGE_NAME_FACES: &[EmbeddedFace] = include!(concat!(env!("OUT_DIR"), "/language_name_faces.rs"));

/// A craft-fonts face the web (wasm32) build fetches from beside the wasm instead of embedding,
/// listed in `crates/text/web-fonts.txt` (empty unless built with `CRAFT_FONTS_DIR`).
/// `apps/vectorcraft-web/src/fonts.rs` fetches it into the document font database, a `demand` one when
/// type needs it. `cargo xtask web-fonts` copies the files into the site.
pub struct WebFont {
    /// The family name in the face's craft-fonts manifest row.
    pub family: &'static str,
    /// The style name in the face's craft-fonts manifest row.
    pub style: &'static str,
    /// Fetched before the app starts (a fallback the first frame needs).
    pub startup: bool,
    /// Fetched only when it is needed. The interface font stack needs it for text in one of the face's
    /// scripts ([`SERVED_FONTS`]). Type in a document needs it when its own font lacks a character of
    /// such a script and no other loaded font draws and shapes it, or when it names the face as its
    /// font ([`crate::FontDb::take_demand_faces`]). With neither this nor `startup`, fetched in the
    /// background.
    pub demand: bool,
    /// Included in the web interface stack, even when loaded in the background for documents.
    pub interface: bool,
    /// ISO 15924 scripts the face is for (its craft-fonts manifest row), e.g. `"Hang"`.
    pub scripts: &'static [&'static str],
    /// Site-relative URL, `fonts/<first 16 hex digits of the SHA-256>/<file name>`. `SERVED_FONTS` has
    /// the same URL for an `interface` face.
    pub url: &'static str,
    /// Subresource Integrity value, `sha256-<base64>`; the app rejects other bytes.
    pub integrity: &'static str,
}

/// The faces of `web-fonts.txt` (empty unless built with `CRAFT_FONTS_DIR`).
pub static WEB_FONTS: &[WebFont] = include!(concat!(env!("OUT_DIR"), "/web_fonts.rs"));

/// A serif (Mincho) family, for document text.
fn is_mincho(f: &EmbeddedFace) -> bool {
    f.family.contains("Mincho")
}

/// A sans (Gothic) family, for UI text.
fn is_gothic(f: &EmbeddedFace) -> bool {
    f.family.contains("Gothic")
}

/// A bold face.
fn is_bold(f: &EmbeddedFace) -> bool {
    f.weight() >= 600
}

/// The craft-fonts faces for Japanese text, best for document text first: Mincho (serif) families,
/// then the others, regular weights before bold. Empty when built without craft-fonts.
/// For a packed face, `bytes` is empty. Use [`with_bytes`] to read the font file.
pub fn japanese_document_fonts() -> Vec<&'static EmbeddedFace> {
    japanese_document_fonts_from(&CRAFT_FONTS)
}

fn japanese_document_fonts_from(fonts: &[EmbeddedFace]) -> Vec<&EmbeddedFace> {
    let mut v: Vec<_> = fonts.iter().filter(|f| f.has_script("Jpan")).collect();
    v.sort_by_key(|f| (!is_mincho(f), is_bold(f)));
    v
}

/// The craft-fonts faces the document font database loads: the Japanese ones in
/// [`japanese_document_fonts`] order, then the Arabic ones in manifest order (Noto Sans Arabic
/// first: the fallback for Arabic text; the other families are picked by name), then the Thai ones
/// (Noto Sans Thai: the fallback for Thai text where no Thai font is installed, and on the web),
/// then the Georgian ones (Noto Sans Georgian, the same for Georgian). Remaining faces follow in manifest order, so every explicitly supplied family can be selected.
/// The tab-title face (role `tab`), which only document tab titles draw in, is left out.
/// Empty when built without craft-fonts.
/// For a packed face, `bytes` is empty. Use [`with_bytes`] to read the font file.
pub fn document_fonts() -> Vec<&'static EmbeddedFace> {
    document_fonts_from(&CRAFT_FONTS)
}

fn document_fonts_from(fonts: &[EmbeddedFace]) -> Vec<&EmbeddedFace> {
    let mut v = japanese_document_fonts_from(fonts);
    let rest = |f: &&EmbeddedFace, earlier: &[&str]| {
        f.role != Some(craft_fonts_build::TAB_ROLE) && !f.has_script("Jpan") && !earlier.iter().any(|s| f.has_script(s))
    };
    v.extend(fonts.iter().filter(|f| f.has_script("Arab") && rest(f, &[])));
    v.extend(fonts.iter().filter(|f| f.has_script("Thai") && rest(f, &["Arab"])));
    v.extend(fonts.iter().filter(|f| f.has_script("Geor") && rest(f, &["Arab", "Thai"])));
    v.extend(fonts.iter().filter(|f| rest(f, &["Arab", "Thai", "Geor"])));
    v
}

/// Whether the build embeds the condensed tab-title face (role `tab`) that document tab titles draw in. False when
/// built without craft-fonts and in web builds.
pub fn has_tab_title_face() -> bool {
    has_tab_title_face_in(&CRAFT_FONTS)
}

fn has_tab_title_face_in(fonts: &[EmbeddedFace]) -> bool {
    fonts.iter().any(|f| f.role == Some(craft_fonts_build::TAB_ROLE))
}

/// The craft-fonts faces for Japanese text, best for UI text first: Gothic (sans) families, then
/// the others; `bold` puts bold faces before regular ones. Empty when built without craft-fonts.
/// For a packed face, `bytes` is empty. Use [`with_bytes`] to read the font file.
pub fn japanese_ui_fonts(bold: bool) -> Vec<&'static EmbeddedFace> {
    let mut v: Vec<&'static EmbeddedFace> = CRAFT_FONTS.iter().filter(|f| f.has_script("Jpan")).collect();
    v.sort_by_key(|f| (!is_gothic(f), is_bold(f) != bold));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_fonts_keep_script_priority_and_include_every_face_once() {
        let font = |family, style, scripts| EmbeddedFace { family, style, scripts, index: 0, bytes: &[], role: None };
        let fonts = [
            font("Chinese", "Regular", &["Hans"]),
            font("Thai", "Regular", &["Thai", "Arab"]),
            font("Gothic", "Regular", &["Jpan"]),
            font("Mincho", "Bold", &["Jpan"]),
            font("Arabic", "Regular", &["Arab"]),
            font("Mincho", "Regular", &["Jpan", "Hans"]),
            font("Thai only", "Regular", &["Thai"]),
            font("Georgian", "Regular", &["Geor"]),
            font("Latin", "Regular", &["Latn"]),
        ];
        let ordered: Vec<_> = document_fonts_from(&fonts).into_iter().map(|f| (f.family, f.style)).collect();
        assert_eq!(
            ordered,
            [
                ("Mincho", "Regular"),
                ("Mincho", "Bold"),
                ("Gothic", "Regular"),
                ("Thai", "Regular"),
                ("Arabic", "Regular"),
                ("Thai only", "Regular"),
                ("Georgian", "Regular"),
                ("Chinese", "Regular"),
                ("Latin", "Regular"),
            ]
        );
        assert!(document_fonts_from(&[]).is_empty());
    }

    #[test]
    fn document_fonts_leave_out_the_tab_title_face() {
        let latin = EmbeddedFace { family: "Latin", style: "Regular", scripts: &["Latn"], index: 0, bytes: &[], role: None };
        let tab = EmbeddedFace { family: "Noto Sans", style: "Condensed SemiBold", role: Some(craft_fonts_build::TAB_ROLE), ..latin };
        let listed: Vec<_> = document_fonts_from(&[latin, tab]).into_iter().map(|f| f.family).collect();
        assert_eq!(listed, ["Latin"]);
    }

    #[test]
    fn the_tab_title_face_is_found_only_by_its_role() {
        let latin = EmbeddedFace { family: "Latin", style: "Regular", scripts: &["Latn"], index: 0, bytes: &[], role: None };
        let named_alike = EmbeddedFace { family: "Noto Sans", style: "Condensed SemiBold", ..latin };
        let tab = EmbeddedFace { role: Some(craft_fonts_build::TAB_ROLE), ..named_alike };
        assert!(!has_tab_title_face_in(&[]), "no faces");
        assert!(!has_tab_title_face_in(&[latin, named_alike]), "a condensed face without the tab role");
        assert!(has_tab_title_face_in(&[latin, tab]), "the tab-role face");
    }

    /// The commands of an outline, each with its points.
    #[derive(Debug, Default, PartialEq)]
    struct Commands(Vec<(&'static str, Vec<f32>)>);

    impl skrifa::outline::OutlinePen for Commands {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.push(("move", vec![x, y]));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.push(("line", vec![x, y]));
        }
        fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
            self.0.push(("quad", vec![cx0, cy0, x, y]));
        }
        fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
            self.0.push(("curve", vec![cx0, cy0, cx1, cy1, x, y]));
        }
        fn close(&mut self) {
            self.0.push(("close", vec![]));
        }
    }

    /// A font cut to a few characters keeps their outlines and widths and its license record, and
    /// maps nothing else. A character the font lacks, or a file that is no font, is an error.
    #[test]
    fn a_cut_face_draws_its_characters_alone() {
        use skrifa::MetadataProvider;
        use skrifa::instance::{LocationRef, Size};
        use skrifa::string::StringId;
        let font = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");
        let cut = crate::language_names_build::cut(font, 0, "gAA").unwrap();
        assert!(cut.len() * 20 < font.len(), "{} of {} bytes", cut.len(), font.len());
        assert!(crate::language_names_build::cut(font, 0, "A简").is_err());
        assert!(crate::language_names_build::cut(b"not a font", 0, "A").is_err());
        let (whole, cut) = (skrifa::FontRef::new(font).unwrap(), skrifa::FontRef::new(&cut).unwrap());
        assert_eq!(cut.charmap().mappings().map(|(c, _)| c).collect::<Vec<_>>(), [u32::from('A'), u32::from('g')]);
        for c in ['A', 'g'] {
            let measure = |font: &skrifa::FontRef<'_>| {
                let glyph = font.charmap().map(c).unwrap();
                let metrics = font.glyph_metrics(Size::unscaled(), LocationRef::default());
                let mut outline = Commands::default();
                font.outline_glyphs().get(glyph).unwrap().draw((Size::unscaled(), LocationRef::default()), &mut outline).unwrap();
                assert!(outline.0.len() > 4, "{c} has an outline");
                (metrics.advance_width(glyph), metrics.bounds(glyph), outline)
            };
            assert_eq!(measure(&cut), measure(&whole), "{c}");
        }
        let license = |font: &skrifa::FontRef<'_>| font.localized_strings(StringId::LICENSE_DESCRIPTION).english_or_first().map(|s| s.to_string());
        assert!(license(&whole).is_some_and(|text| text.contains("Open Font License")));
        assert_eq!(license(&cut), license(&whole));
    }

    /// The build's face for the language names has its characters and costs the web build little.
    #[test]
    fn the_language_name_face_is_small_and_has_its_characters() {
        use skrifa::MetadataProvider;
        if !CRAFT_FONTS.iter().any(|f| f.family == crate::language_names_build::SOURCE.0) {
            eprintln!("skipping: built without craft-fonts, or one without a Simplified Chinese face");
            return;
        }
        let [face] = LANGUAGE_NAME_FACES else { panic!("{} faces", LANGUAGE_NAME_FACES.len()) };
        assert!(face.bytes.len() < 32 << 10, "{} bytes", face.bytes.len());
        let charmap = skrifa::FontRef::new(face.bytes).unwrap().charmap();
        for c in crate::language_names_build::CHARS.chars() {
            assert!(charmap.map(c).is_some(), "{c}");
        }
        assert!(document_fonts().iter().all(|f| f.family != face.family), "documents do not list it");
    }

    #[test]
    fn web_fonts_follow_the_list() {
        if CRAFT_FONTS.is_empty() {
            eprintln!("skipping: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout)");
            return;
        }
        // The listed faces this craft-fonts checkout has (an older one lacks some; build.rs leaves
        // those out with a warning).
        let listed: Vec<_> = crate::web_fonts_build::parse_list(include_str!("../web-fonts.txt"))
            .unwrap()
            .into_iter()
            .filter(|l| CRAFT_FONTS.iter().any(|f| f.family == l.family && f.style == l.style))
            .collect();
        assert_eq!(WEB_FONTS.len(), listed.len());
        for (l, w) in listed.iter().zip(WEB_FONTS) {
            assert_eq!((l.family, l.style, l.startup, l.demand, l.interface), (w.family, w.style, w.startup, w.demand, w.interface));
            let face = CRAFT_FONTS.iter().find(|f| f.family == w.family && f.style == w.style);
            assert_eq!(face.map(|f| f.scripts), Some(w.scripts), "{} {}: the manifest's scripts", w.family, w.style);
            let (dir, name) = w.url.strip_prefix("fonts/").and_then(|r| r.split_once('/')).unwrap();
            assert!(dir.len() == 16 && dir.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{}", w.url);
            assert!(name.ends_with(".ttf") || name.ends_with(".otf"), "{}", w.url);
            assert!(w.integrity.starts_with("sha256-") && w.integrity.len() == "sha256-".len() + 44, "{}", w.integrity);
        }
        // The fallbacks the first frame may need: Noto Sans Arabic, Noto Sans Thai and Noto Sans
        // Georgian, where the checkout has them.
        let startup: Vec<_> = WEB_FONTS.iter().filter(|w| w.startup).map(|w| w.family).collect();
        let expected: Vec<_> =
            ["Noto Sans Arabic", "Noto Sans Thai", "Noto Sans Georgian"].into_iter().filter(|n| CRAFT_FONTS.iter().any(|f| f.family == *n)).collect();
        assert_eq!(startup, expected);
        if CRAFT_FONTS.iter().any(|f| f.family == "NanumGothic" && f.style == "Regular") {
            let korean = WEB_FONTS.iter().find(|w| w.family == "NanumGothic" && w.style == "Regular").expect("the listed Korean face");
            assert!(!korean.startup && !korean.demand, "Korean document fallback loads in the background");
            assert!(korean.interface, "the Korean interface can request the same face");
        }
        // Other demand faces stay out of both startup and background document loading.
        let demand: Vec<_> = WEB_FONTS.iter().filter(|w| w.demand).map(|w| w.family).collect();
        let expected: Vec<_> = [
            "Noto Sans Devanagari",
            "Noto Sans Gujarati",
            "Noto Sans Lao",
            "Noto Sans Hebrew",
            "Noto Sans Tamil",
            "Noto Sans Bengali",
            "Noto Sans Gurmukhi",
            "Noto Sans Oriya",
            "Noto Sans Telugu",
            "Noto Sans Kannada",
            "Noto Sans Malayalam",
            "Noto Sans Symbols",
            "Noto Sans Symbols 2",
            "Noto Sans CJK SC",
        ]
        .into_iter()
        .filter(|n| CRAFT_FONTS.iter().any(|f| f.family == *n))
        .collect();
        assert_eq!(demand, expected);
        assert!(WEB_FONTS.iter().all(|w| !(w.startup && w.demand)));
    }

    #[test]
    fn korean_document_fallback_stays_background_loaded_and_in_interface_stack() {
        let list = include_str!("../web-fonts.txt");
        let faces = crate::web_fonts_build::parse_list(list).unwrap();
        let korean = faces.iter().find(|face| face.family == "NanumGothic" && face.style == "Regular").map(|f| (f.startup, f.demand, f.interface));
        assert_eq!(korean, Some((false, false, true)));
    }
}
