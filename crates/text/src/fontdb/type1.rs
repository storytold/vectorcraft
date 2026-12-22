//! Installed Type 1 fonts (`.pfb`, `.pfa` and `.t1` files). The font engine reads only OpenType
//! and TrueType fonts, so the font scan leaves these out and type can't be set in them (#6311).
//! Their names are read here only so that a warning can say why type in one shows in another font.
//! Not on the web, which has no font folders.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::names::norm;

/// The names of an installed Type 1 font, from its font dictionary.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Type1Names {
    /// `/FontName`.
    pub(super) postscript: String,
    /// `/FamilyName`, empty when the font has none.
    pub(super) family: String,
    /// `/FullName`, empty when the font has none.
    pub(super) full: String,
}

/// The deepest folder read below a font folder.
const MAX_DEPTH: usize = 16;
/// The most folder entries listed in all.
const MAX_ENTRIES: usize = 1 << 17;
/// The most Type 1 files read.
const MAX_FONTS: usize = 2048;
/// The longest Type 1 file read.
const MAX_FONT_BYTES: u64 = 4 << 20;

/// Whether `path` names a Type 1 font file by its extension (`.pfb`, `.pfa` or `.t1`, in any case).
fn is_type1_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["pfb", "pfa", "t1"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The Type 1 fonts in `paths` (folders, read with their subfolders at most [`MAX_DEPTH`] deep,
/// and files), sorted. The paths are followed when they are links; links inside the folders are
/// not. At most [`MAX_ENTRIES`] folder entries are listed and [`MAX_FONTS`] Type 1 files read;
/// files that aren't Type 1 fonts, or are longer than [`MAX_FONT_BYTES`], are skipped.
pub(super) fn installed_type1_fonts(paths: &[PathBuf]) -> Vec<Type1Names> {
    let mut out = Vec::new();
    let (mut entries, mut fonts) = (0, 0);
    let mut seen = HashSet::new();
    let mut stack: Vec<(PathBuf, usize)> = paths.iter().rev().map(|p| (p.clone(), 0)).collect();
    while let Some((path, depth)) = stack.pop() {
        let meta = if depth == 0 { std::fs::metadata(&path) } else { std::fs::symlink_metadata(&path) };
        let Ok(meta) = meta else { continue };
        if meta.is_dir() {
            // A folder named twice, or inside another one named, is read once.
            if depth > MAX_DEPTH || entries >= MAX_ENTRIES || !seen.insert(std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone())) {
                continue;
            }
            let listed = std::fs::read_dir(&path).into_iter().flatten().flatten().take(MAX_ENTRIES - entries);
            for entry in listed {
                entries += 1;
                stack.push((entry.path(), depth + 1));
            }
        } else if meta.is_file() && is_type1_file(&path) && meta.len() <= MAX_FONT_BYTES {
            fonts += 1;
            if fonts > MAX_FONTS {
                break;
            }
            out.extend(std::fs::read(&path).ok().and_then(|data| type1_names(&data)));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The names of the Type 1 font `data` (PFB or PFA), when it can be read and has a `/FontName`.
fn type1_names(data: &[u8]) -> Option<Type1Names> {
    let font = skrifa::raw::ps::type1::Type1Font::new(data).ok()?;
    let postscript = font.name().filter(|n| !n.is_empty())?.to_string();
    Some(Type1Names { postscript, family: font.family_name().unwrap_or_default().into(), full: font.full_name().unwrap_or_default().into() })
}

/// The font of `fonts` that type in `family` and `style`, whose font a file named `postscript`,
/// asks for. In this order: the one of that PostScript name (ignoring ASCII case); else one whose
/// full name is the family and style, or the family alone for a regular style; else one whose
/// PostScript name splits at a hyphen into the family (or whose family name is the family) and the
/// style (`CharterBT-Roman` for Charter BT Regular, as PDF import names a font from its PostScript
/// name), or, without a hyphen, is the family itself for a regular style. Names are compared
/// without case, spaces and punctuation.
pub(super) fn type1_for<'a>(fonts: &'a [Type1Names], family: &str, style: &str, postscript: Option<&str>) -> Option<&'a Type1Names> {
    let regular = |s: &str| ["", "regular", "roman", "normal", "plain"].contains(&norm(s).as_str());
    let (family_key, style_key) = (norm(family), norm(style));
    if family_key.is_empty() {
        return None;
    }
    let by_name = || postscript.and_then(|name| fonts.iter().find(|f| f.postscript.eq_ignore_ascii_case(name)));
    let by_full = || {
        fonts.iter().find(|f| {
            let full = norm(&f.full);
            !full.is_empty() && (full == format!("{family_key}{style_key}") || (regular(style) && full == family_key))
        })
    };
    let by_split = || {
        fonts.iter().find(|f| match f.postscript.split_once('-') {
            Some((ps_family, ps_style)) => {
                [f.family.as_str(), ps_family].iter().any(|n| norm(n) == family_key)
                    && (norm(ps_style) == style_key || (regular(ps_style) && regular(style)))
            }
            None => regular(style) && norm(&f.postscript) == family_key,
        })
    };
    by_name().or_else(by_full).or_else(by_split)
}
