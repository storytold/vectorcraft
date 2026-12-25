use super::build::answers_style;
use super::names::norm;
#[cfg(not(target_arch = "wasm32"))]
use super::scan::{file_face_names_counted, is_font_file, opened_face_names};
use super::traits::FaceStyle;
use super::{FontFace, HashMap, OpenedFont, Path};

/// A font a document names that isn't available, to look for in font files ([`WantedFonts`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WantedFont {
    pub family: String,
    pub style: String,
    /// When the family is installed but not the style ([`FontMatch::Style`]): the family of the
    /// face [`FontDb::resolve`] gives instead. `None` when the family is missing.
    pub installed: Option<String>,
}

/// Fonts to look for in font files: [`WantedFonts::provided_by`] tells which of them a file
/// provides.
#[derive(Debug, Default)]
pub struct WantedFonts {
    fonts: Vec<WantedFont>,
    /// The indexes of the fonts by every name a face could answer to them by: the family as given
    /// and the installed family (ASCII-lowercased), and the family normalized ([`norm`]).
    by_name: HashMap<String, Vec<usize>>,
}

/// What a look at a file finds ([`WantedFonts::look_at`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LookedAt {
    /// The indexes of the fonts the file provides ([`WantedFonts::provided_by`]).
    pub fonts: Vec<usize>,
    /// Whether the file has a face whose names could be read and that has outlines to draw.
    pub readable: bool,
    /// Whether the resource fork exceeds the per-file search limit.
    pub too_long: bool,
    /// The bytes read. A resource fork skipped because of its length contributes zero bytes.
    /// A fork that grows after the length check can contribute one byte past [`WantedFonts::SEARCH_READ`].
    pub bytes: u64,
}

impl WantedFonts {
    /// The most faces of one file a search reads.
    #[cfg(not(target_arch = "wasm32"))]
    const SEARCH_FACES: u32 = 64;
    /// The most bytes of one file a search reads.
    pub const SEARCH_READ: u64 = 8 << 20;

    pub fn new(fonts: &[WantedFont]) -> Self {
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, w) in fonts.iter().enumerate() {
            let mut names = vec![w.family.to_ascii_lowercase(), norm(&w.family), joined(w)];
            names.extend(w.installed.as_ref().map(|c| c.to_ascii_lowercase()));
            names.sort();
            names.dedup();
            for n in names.into_iter().filter(|n| !n.is_empty()) {
                by_name.entry(n).or_default().push(i);
            }
        }
        Self { fonts: fonts.to_vec(), by_name }
    }

    pub fn len(&self) -> usize {
        self.fonts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.fonts.is_empty()
    }

    /// The indexes of the fonts that the font file at `path` provides: copied into a folder the
    /// font scan reads, the file makes [`FontDb::resolve`] find each of them exactly, in one of its
    /// faces or a variable font's named instances. The file is read as the scan reads it (its
    /// table directories and its `name`, `fvar` and `OS/2` tables), at most 64 faces and 8 MB of
    /// it, when it is a font file by its extension ([`is_font_file`]) or a suitcase font whose
    /// resource fork is at most 8 MB long. Sorted; none on the web.
    pub fn provided_by(&self, path: &Path) -> Vec<usize> {
        self.look_at(path).fonts
    }

    /// [`Self::provided_by`], with whether the file could be read as a font, whether its resource
    /// fork exceeds the search limit, and how much was read.
    pub fn look_at(&self, path: &Path) -> LookedAt {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if !is_font_file(path) && !crate::suitcase::is_suitcase(path) {
                return LookedAt::default();
            }
            self.looked_at(file_face_names_counted(path, Self::SEARCH_FACES, Self::SEARCH_READ))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = path;
            LookedAt::default()
        }
    }

    /// [`Self::look_at`] for an open file. It moves the file's read position, so only one thread at a
    /// time may read `font`.
    pub fn look_at_opened(&self, font: &OpenedFont) -> LookedAt {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if !is_font_file(&font.path) && font.fork.is_none() {
                return LookedAt::default();
            }
            self.looked_at(opened_face_names(font, Self::SEARCH_FACES, Self::SEARCH_READ))
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = font;
            LookedAt::default()
        }
    }

    /// The look at a file with `faces`, of which `bytes` were read.
    #[cfg(not(target_arch = "wasm32"))]
    fn looked_at(&self, (faces, bytes, too_long): (Vec<FaceStyle>, u64, bool)) -> LookedAt {
        LookedAt { fonts: self.provided_by_faces(&faces), readable: !faces.is_empty(), too_long, bytes }
    }

    /// Whether `face` alone provides one of the fonts, as [`Self::provided_by`] tells of a file. A
    /// face that has no outlines or bitmaps to draw provides none.
    pub fn wants_face(&self, face: &FontFace) -> bool {
        let drawable = face.skrifa().is_some_and(|font| {
            [b"glyf", b"CFF ", b"CFF2", b"VARC"].iter().any(|tag| font.table_data(skrifa::Tag::new(tag)).is_some())
                || crate::bitmap::has_colour_bitmaps(&font)
        });
        let names = FaceStyle {
            family: face.family.clone(),
            native_family: face.native_family.clone(),
            style: face.style.clone(),
            keys: face.keys.clone(),
            variations: Vec::new(),
            weight: Some(face.weight),
            italic: face.italic,
            traits: face.traits,
        };
        drawable && !self.provided_by_faces(&[names]).is_empty()
    }

    /// [`Self::provided_by`] for the faces of a file.
    fn provided_by_faces(&self, faces: &[FaceStyle]) -> Vec<usize> {
        let mut candidates: Vec<usize> = Vec::new();
        for f in faces {
            let names = std::iter::once(f.family.to_ascii_lowercase())
                .chain(f.keys.families.iter().cloned())
                .chain(f.keys.legacy.iter().map(|(family, _)| family.clone()))
                .chain(f.keys.full_names.iter().cloned())
                .chain(f.keys.postscript.iter().cloned());
            for n in names {
                candidates.extend(self.by_name.get(&n).into_iter().flatten());
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        candidates.retain(|i| self.fonts.get(*i).is_some_and(|w| provides(w, faces)));
        candidates
    }
}

/// Whether the faces of a font file, cataloged by a rescan, make [`FontDb::resolve`] find `w`
/// exactly in one of them: [`FontDb::canonical`] and [`FontDb::find`] over these faces, as they
/// would run once the file is cataloged.
fn provides(w: &WantedFont, faces: &[FaceStyle]) -> bool {
    let sk = norm(&w.style);
    // A face of `family` that answers the style (Book answers Regular) or has it among its style
    // names, as `resolve` takes it once the family's files are loaded.
    let styled = |family: &str| {
        faces.iter().any(|f| f.family.eq_ignore_ascii_case(family) && (answers_style(&f.style, &w.style) || f.keys.styles.contains(&sk)))
    };
    let named_as_given = faces.iter().any(|f| f.family.eq_ignore_ascii_case(&w.family));
    if let Some(installed) = &w.installed {
        // A family cataloged by the name as given is found by it.
        if named_as_given && !w.family.eq_ignore_ascii_case(installed) {
            return styled(&w.family);
        }
        // The installed family is loaded: a face of it is loaded from the file when its own style
        // answers the style asked for. By name it always is (`is_cataloged`); a face that answers
        // as Book answers Regular is loaded when it ranks nearer than the loaded stand-in
        // (`nearer_installed`), which the search doesn't know, so it may offer a file that leaves
        // a nearer stand-in in place.
        return faces.iter().any(|f| f.family.eq_ignore_ascii_case(installed) && answers_style(&f.style, &w.style));
    }
    if named_as_given {
        return styled(&w.family);
    }
    let key = norm(&w.family);
    if key.is_empty() {
        return false;
    }
    // Another of a family's names keeps the style asked for.
    if let Some(f) = faces.iter().find(|f| f.keys.families.contains(&key)) {
        return styled(&f.family);
    }
    // A legacy family with its legacy style, a full name or a PostScript name names its face
    // whatever style is asked for.
    if faces.iter().any(|f| {
        f.keys.legacy.iter().any(|(family, style)| *family == key && *style == sk)
            || f.keys.full_names.contains(&key)
            || f.keys.postscript.contains(&key)
    }) {
        return true;
    }
    // A legacy family with another style: that style of the family, among every face of the
    // legacy family (in a collection they can be of different families). Once installed, the
    // legacy family resolves the name, and `FontDb::canonical` doesn't join it.
    let mut legacy = faces.iter().filter(|f| f.keys.legacy.iter().any(|(family, _)| *family == key)).peekable();
    if legacy.peek().is_some() {
        return legacy.any(|f| styled(&f.family));
    }
    // A family and style split from a PostScript name by an importer that didn't have the font
    // (`Gilroy-Black` → Gilroy, Black), as `FontDb::canonical` joins them again: a face whose
    // PostScript name is that name, whatever family and style the file gives it. Of a cataloged
    // face, `canonical` reads the PostScript name only, so a full name alone isn't enough.
    let joined = joined(w);
    !sk.is_empty() && faces.iter().any(|f| f.keys.postscript.contains(&joined))
}

/// The family and style of `w` as one normalized name (`Gilroy` and `Black` → `gilroyblack`).
fn joined(w: &WantedFont) -> String {
    format!("{}{}", norm(&w.family), norm(&w.style))
}
