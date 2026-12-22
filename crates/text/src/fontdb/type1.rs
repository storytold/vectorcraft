//! Installed Type 1 fonts (`.pfb`, `.pfa` and `.t1` files). The font engine reads only OpenType
//! and TrueType fonts, so the font scan leaves these out and type can't be set in them (#6311).
//! Their names are read here only so that a warning can name the Type 1 font type asks for.
//! Not on the web, which has no font folders.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::build::{answers_style, is_regular_style};
use super::names::norm;

/// The names of an installed Type 1 font, from its font dictionary, with the keys
/// [`type1_for`] compares (normalized once, [`norm`]).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Type1Names {
    /// `/FontName`.
    pub(super) postscript: String,
    /// `/FamilyName`, normalized; empty when the font has none.
    family: String,
    /// `/FullName`, normalized; empty when the font has none.
    full: String,
    /// The PostScript name, normalized.
    bare: String,
    /// The PostScript name split at each of its hyphens: the part before, normalized, and the part
    /// after as a style name ([`style_name`]).
    splits: Vec<(String, String)>,
}

/// The deepest folder read below a font folder.
const MAX_DEPTH: usize = 16;
/// The most folder entries listed in all.
const MAX_ENTRIES: usize = 1 << 17;
/// The most Type 1 files read.
const MAX_FONTS: usize = 2048;
/// The longest Type 1 file read.
const MAX_FONT_BYTES: u64 = 4 << 20;
/// The longest `/FontName`, `/FamilyName` or `/FullName` kept, in bytes (PostScript names are at most 63 characters, Adobe
/// Technical Note #5088); a font with a longer one is skipped, since its name is split at each
/// hyphen ([`Type1Names::splits`]).
const MAX_NAME_BYTES: usize = 127;

/// Whether `path` names a Type 1 font file by its extension (`.pfb`, `.pfa` or `.t1`, in any case).
fn is_type1_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["pfb", "pfa", "t1"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The Type 1 fonts in `paths` (folders, read with their subfolders at most [`MAX_DEPTH`] deep,
/// and files), sorted. The paths are followed when they are links; links inside the folders are
/// not (the font scan follows them). At most [`MAX_ENTRIES`] folder entries are listed and
/// [`MAX_FONTS`] Type 1 files read; files that aren't Type 1 fonts, or are longer than
/// [`MAX_FONT_BYTES`], are skipped. A cancel of the work on this thread
/// ([`vectorcraft_doc::cancel`]) ends the walk with the fonts read so far.
pub(super) fn installed_type1_fonts(paths: &[PathBuf]) -> Vec<Type1Names> {
    let mut out = Vec::new();
    let (mut entries, mut fonts) = (0, 0);
    let mut seen = HashSet::new();
    let mut stack: Vec<(PathBuf, usize)> = paths.iter().rev().map(|p| (p.clone(), 0)).collect();
    while let Some((path, depth)) = stack.pop() {
        if vectorcraft_doc::cancel::check().is_err() {
            break;
        }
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

/// The names of the Type 1 font `data` (PFB or PFA), when it can be read and has a `/FontName` of
/// at most [`MAX_NAME_BYTES`].
fn type1_names(data: &[u8]) -> Option<Type1Names> {
    let font = skrifa::raw::ps::type1::Type1Font::new(data).ok()?;
    let postscript = font.name().filter(|n| !n.is_empty() && n.len() <= MAX_NAME_BYTES)?.to_string();
    // A longer family or full name is no name a file gives a font.
    let within = |name: Option<&str>| name.filter(|n| n.len() <= MAX_NAME_BYTES).map(norm).unwrap_or_default();
    let splits =
        postscript.char_indices().filter(|(_, c)| *c == '-').map(|(i, _)| (norm(&postscript[..i]), style_name(&postscript[i + 1..]))).collect();
    Some(Type1Names { family: within(font.family_name()), full: within(font.full_name()), bare: norm(&postscript), splits, postscript })
}

/// The style a PostScript name's part after a hyphen, or a style name, names: its words (split at
/// hyphens, spaces and where a capital follows a small letter) with the short names PostScript
/// names use spelled out, in any case (`BoldIt` and PDF import's `Bold It` are Bold Italic, `Cn`
/// Condensed), the common all-capital pairs of them (`BDCN`, `BDIT` and a few more) too, and
/// `Plain` as Regular.
fn style_name(part: &str) -> String {
    let mut words = vec![String::new()];
    let mut prev_lower = false;
    for ch in part.chars() {
        let gap = ch == '-' || ch.is_whitespace();
        if gap || (ch.is_ascii_uppercase() && prev_lower) {
            words.push(String::new());
        }
        prev_lower = ch.is_ascii_lowercase();
        if !gap && let Some(word) = words.last_mut() {
            word.push(ch);
        }
    }
    let spelled: Vec<&str> = words
        .iter()
        .filter(|w| !w.is_empty())
        .map(|w| match w.to_ascii_lowercase().as_str() {
            "lt" => "Light",
            "md" | "med" => "Medium",
            "bd" => "Bold",
            "xbd" => "Extra Bold",
            "blk" => "Black",
            "hv" => "Heavy",
            "th" => "Thin",
            "bk" => "Book",
            "rg" | "reg" | "plain" => "Regular",
            "sb" | "smbd" => "Semibold",
            "cn" | "cond" => "Condensed",
            "ext" | "ex" => "Extended",
            "it" | "ital" => "Italic",
            "obl" => "Oblique",
            "bdcn" => "Bold Condensed",
            "bdit" => "Bold Italic",
            "bdobl" => "Bold Oblique",
            "ltit" => "Light Italic",
            "mdit" => "Medium Italic",
            "sbit" => "Semibold Italic",
            "blkit" => "Black Italic",
            "cnit" => "Condensed Italic",
            _ => w,
        })
        .collect();
    spelled.join(" ")
}

/// The font of `fonts` that type in `family` and `style`, whose font a file named `postscript`,
/// asks for. In this order: the one of that PostScript name (ignoring ASCII case); else one whose
/// full name is the family and style, or the family alone for a regular style; else one whose
/// PostScript name splits at one of its hyphens into the family and a style that answers the
/// style ([`answers_style`], both spelled out by [`style_name`]), or at its first hyphen when its
/// family name is the family: `CharterBT-Roman` for Charter BT Regular, `Sans-Serif-Roman` for
/// Sans Serif Regular, as PDF and EPS import name a font from its PostScript name; or, without a
/// hyphen, whose PostScript name is the family, for a regular style. Each way tries the exact
/// style before another name of a regular style. Names are compared without case, spaces and
/// punctuation. With `name_only`, only the PostScript name counts: for type set in an installed
/// face of its family and style, whose kept PostScript name is another font's.
pub(super) fn type1_for<'a>(fonts: &'a [Type1Names], family: &str, style: &str, postscript: Option<&str>, name_only: bool) -> Option<&'a Type1Names> {
    let by_name = || postscript.and_then(|name| fonts.iter().find(|f| f.postscript.eq_ignore_ascii_case(name)));
    if name_only {
        return by_name();
    }
    let family_key = norm(family);
    if family_key.is_empty() {
        return None;
    }
    let asked = style_name(style);
    let (asked_key, regular) = (norm(&asked), is_regular_style(&asked));
    // Each way by the exact style over every font first, then by another name of a regular style,
    // so `Foo-Regular` wins over `Foo-Book` for Foo Regular whatever their order.
    let by_full = |exact: bool| {
        let wanted = format!("{family_key}{}", norm(style));
        fonts.iter().find(|f| !f.full.is_empty() && if exact { f.full == wanted } else { regular && f.full == family_key })
    };
    let by_split = |exact: bool| {
        fonts.iter().find(|f| {
            if f.splits.is_empty() {
                return !exact && regular && f.bare == family_key;
            }
            f.splits.iter().enumerate().any(|(i, (ps_family, ps_style))| {
                (*ps_family == family_key || (i == 0 && f.family == family_key))
                    && if exact { norm(ps_style) == asked_key } else { answers_style(ps_style, &asked) }
            })
        })
    };
    by_name().or_else(|| by_full(true)).or_else(|| by_full(false)).or_else(|| by_split(true)).or_else(|| by_split(false))
}
