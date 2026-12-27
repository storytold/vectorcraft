//! Installed Type 1 fonts (`.pfb`, `.pfa` and `.t1` files). The font engine reads only OpenType
//! and TrueType fonts, so the font scan leaves these out and type can't be set in them (#6311).
//! Their names are read here only so that a warning can name the Type 1 font type asks for.
//! Not on the web, which has no font folders.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::build::answers_style;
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
    /// The PostScript name, normalized, as it is and without a trailing `PS`, `MT` or `PSMT`
    /// ([`strip_ps`]; the same twice without one).
    bare: [String; 2],
    /// The PostScript name split at each of its hyphens.
    splits: Vec<Split>,
}

/// A PostScript name split at one of its hyphens, each part as it is and without a trailing `PS`,
/// `MT` or `PSMT` ([`strip_ps`]).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Split {
    /// The part before.
    family_raw: [String; 2],
    /// The part before, normalized.
    family: [String; 2],
    /// The part after as a style name ([`style_name`]).
    style: [String; 2],
    /// `style` normalized.
    style_key: [String; 2],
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
pub(super) fn is_type1_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["pfb", "pfa", "t1"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The Type 1 fonts in `paths` (folders, read with their subfolders at most [`MAX_DEPTH`] deep,
/// and files), sorted. The paths are followed when they are links; links inside the folders are
/// not (the font scan follows them). A path given with a real path is a confined folder
/// ([`super::set_user_font_dirs_confined`]) found there when it was set: it is skipped once its
/// real path is another, and what is below it once its real path is outside that one, each
/// folder checked before it is listed and each file once it is open ([`read_font`]), so a link put
/// in the place of the folder or of one in it gives no font from outside. At most [`MAX_ENTRIES`] folder entries are listed and
/// [`MAX_FONTS`] Type 1 files read; files that aren't Type 1 fonts, or are longer than
/// [`MAX_FONT_BYTES`], are skipped. A cancel of the work on this thread
/// ([`vectorcraft_doc::cancel`]) ends the walk with the fonts read so far.
pub(super) fn installed_type1_fonts(paths: &[(PathBuf, Option<PathBuf>)]) -> Vec<Type1Names> {
    let mut out = Vec::new();
    let (mut entries, mut fonts) = (0, 0);
    let mut seen = HashSet::new();
    let mut stack: Vec<(PathBuf, usize, Option<&Path>)> = paths.iter().rev().map(|(p, real)| (p.clone(), 0, real.as_deref())).collect();
    let confined: Vec<&Path> = paths.iter().filter_map(|(_, real)| real.as_deref()).collect();
    while let Some((path, depth, real)) = stack.pop() {
        if vectorcraft_doc::cancel::check().is_err() {
            break;
        }
        let meta = if depth == 0 { std::fs::metadata(&path) } else { std::fs::symlink_metadata(&path) };
        let Ok(meta) = meta else { continue };
        let font = meta.is_file() && is_type1_file(&path) && meta.len() <= MAX_FONT_BYTES;
        if !meta.is_dir() && !font {
            continue;
        }
        let Ok(canonical) = std::fs::canonicalize(&path) else { continue };
        match real {
            Some(real) if !(if depth == 0 { canonical == real } else { canonical.starts_with(real) }) => continue,
            // A confined folder, or what is in one, reached from a folder that isn't is read from
            // its own root, with its checks.
            None if confined.iter().any(|dir| canonical.starts_with(dir)) => continue,
            _ => {}
        }
        if meta.is_dir() {
            // A folder named twice, or inside another one named, is read once.
            if depth > MAX_DEPTH || entries >= MAX_ENTRIES || !seen.insert(canonical) {
                continue;
            }
            let listed = std::fs::read_dir(&path).into_iter().flatten().flatten().take(MAX_ENTRIES - entries);
            for entry in listed {
                entries += 1;
                stack.push((entry.path(), depth + 1, real));
            }
        } else {
            fonts += 1;
            if fonts > MAX_FONTS {
                break;
            }
            out.extend(read_font(&path, real).and_then(|data| type1_names(&data)));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The bytes of the regular file `path`, at most [`MAX_FONT_BYTES`]. It is opened without
/// waiting, so a FIFO put in the place of the file can't hold the search. With `real`, the real
/// path of the confined folder it was found in, only when the file opened is inside that folder,
/// by the path the system gives the opened file, as the font catalog checks one: on Linux and
/// Android through `/proc/self/fd`, on Apple systems through `F_GETPATH`. Other systems (Windows,
/// the BSDs) can't be asked for it here, so there a confined folder's files aren't read.
fn read_font(path: &Path, real: Option<&Path>) -> Option<Vec<u8>> {
    use std::io::Read;
    #[cfg(unix)]
    let file = {
        use rustix::fs::{Mode, OFlags};
        std::fs::File::from(rustix::fs::open(path, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC, Mode::empty()).ok()?)
    };
    #[cfg(not(unix))]
    let file = std::fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    if let Some(real) = real {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let opened = {
            use std::os::fd::AsRawFd;
            let opened = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()?;
            // A file removed meanwhile is named with ` (deleted)` after its path.
            if opened.as_os_str().as_encoded_bytes().ends_with(b" (deleted)") {
                return None;
            }
            opened
        };
        #[cfg(target_vendor = "apple")]
        let opened = {
            use std::os::unix::ffi::OsStringExt;
            PathBuf::from(std::ffi::OsString::from_vec(rustix::fs::getpath(&file).ok()?.into_bytes()))
        };
        #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
        if !opened.starts_with(real) {
            return None;
        }
        #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
        {
            let _ = real;
            return None;
        }
    }
    let mut data = Vec::new();
    file.take(MAX_FONT_BYTES + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= MAX_FONT_BYTES).then_some(data)
}

/// The names of the Type 1 font `data` (PFB or PFA), when it can be read and has a `/FontName` of
/// at most [`MAX_NAME_BYTES`].
fn type1_names(data: &[u8]) -> Option<Type1Names> {
    let font = skrifa::raw::ps::type1::Type1Font::new(data).ok()?;
    let postscript = font.name().filter(|n| !n.is_empty() && n.len() <= MAX_NAME_BYTES)?.to_string();
    // A longer family or full name is no name a file gives a font.
    let within = |name: Option<&str>| name.filter(|n| n.len() <= MAX_NAME_BYTES).map(norm).unwrap_or_default();
    let both = |part: &str, key: fn(&str) -> String| [key(part), key(strip_ps(part))];
    let splits = postscript
        .char_indices()
        .filter(|(_, c)| *c == '-')
        .map(|(i, _)| {
            let style = both(&postscript[i + 1..], style_name);
            Split {
                family_raw: both(&postscript[..i], str::to_string),
                family: both(&postscript[..i], norm),
                style_key: [norm(&style[0]), norm(&style[1])],
                style,
            }
        })
        .collect();
    Some(Type1Names { family: within(font.family_name()), full: within(font.full_name()), bare: both(&postscript, norm), splits, postscript })
}

/// `name` without a PostScript name's trailing `PSMT`, `MT` or `PS`, which PDF and EPS import
/// leave out of the family and style they take from a font's name (`FooPS-BoldMT` is Foo Bold);
/// a file that names the family itself can keep it (Gill Sans MT), so both are compared. Their
/// copies are in crates above this one.
fn strip_ps(name: &str) -> &str {
    ["PSMT", "MT", "PS"].iter().find_map(|s| name.strip_suffix(s).filter(|r| !r.is_empty())).unwrap_or(name)
}

/// The style a PostScript name's part after a hyphen, or a style name, names: its words (split at
/// hyphens, spaces and where a capital follows a small letter) with the short names PostScript
/// names use spelled out, in any case (`BoldIt` and PDF import's `Bold It` are Bold Italic, `Cn`
/// Condensed), the common all-capital pairs of them (`BDCN`, `BDIT` and a few more) too, and
/// `Plain` as Regular.
pub(super) fn style_name(part: &str) -> String {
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
/// full name is the family and style, or the family alone for Regular ([`names_regular`]: not
/// Book, which a Regular face doesn't answer); else one whose PostScript name splits at one of its
/// hyphens into the family and a style that answers the style ([`answers_style`], both spelled out
/// by [`style_name`]), or at its first hyphen when its family name is the family, what the part
/// before adds to the family then counting as style (`FooCondensed-Bold` of Foo is Foo Condensed
/// Bold): `CharterBT-Roman` for Charter BT Regular, `Sans-Serif-Roman` for Sans Serif Regular, as
/// PDF and EPS import name a font from its PostScript name; or, without a hyphen, whose PostScript
/// name is the family, for Regular. Each way tries the exact style before another name of a
/// regular style. Names are compared without case, spaces and
/// punctuation. With `name_only`, only the PostScript name counts: for type set in an installed
/// face of its family and style, whose kept PostScript name is another font's. With the font,
/// whether the PostScript name found it.
pub(super) fn type1_for<'a>(
    fonts: &'a [Type1Names],
    family: &str,
    style: &str,
    postscript: Option<&str>,
    name_only: bool,
) -> Option<(&'a Type1Names, bool)> {
    let by_name = || postscript.and_then(|name| fonts.iter().find(|f| f.postscript.eq_ignore_ascii_case(name)));
    if let Some(font) = by_name() {
        return Some((font, true));
    }
    if name_only {
        return None;
    }
    let family_key = norm(family);
    if family_key.is_empty() {
        return None;
    }
    let asked = style_name(style);
    let (asked_key, regular) = (norm(&asked), names_regular(&asked));
    // Each way by the exact style over every font first, then by another name of a regular style,
    // so `Foo-Regular` wins over `Foo-Book` for Foo Regular whatever their order.
    let by_full = |exact: bool| {
        let wanted = format!("{family_key}{}", norm(style));
        fonts.iter().find(|f| !f.full.is_empty() && if exact { f.full == wanted } else { regular && f.full == family_key })
    };
    let by_split = |exact: bool| {
        fonts.iter().find(|f| {
            if f.splits.is_empty() {
                return !exact && regular && f.bare.contains(&family_key);
            }
            let answers = |key: &str, style: &str| if exact { key == asked_key } else { answers_style(style, &asked) };
            f.splits.iter().enumerate().any(|(i, split)| {
                if split.family.contains(&family_key) {
                    return (0..2).any(|k| answers(&split.style_key[k], &split.style[k]));
                }
                i == 0
                    && f.family == family_key
                    && (0..2).any(|k| match after_key(&split.family_raw[k], &family_key) {
                        // `FooCn-Bold` of Foo is Foo Condensed Bold, `FooCondensed-Roman` Foo Condensed.
                        Some(extra) => {
                            let style =
                                if names_regular(&split.style[k]) { style_name(extra) } else { style_name(&format!("{extra} {}", split.style[k])) };
                            answers(&norm(&style), &style)
                        }
                        None => answers(&split.style_key[k], &split.style[k]),
                    })
            })
        })
    };
    by_full(true).or_else(|| by_full(false)).or_else(|| by_split(true)).or_else(|| by_split(false)).map(|font| (font, false))
}

/// What `raw` adds after the letters and digits it starts with being `key` ([`norm`]ed, as a
/// family's): `Cn` of `FooCn` for `foo`. `None` when it doesn't start with them or adds no letter
/// or digit.
fn after_key<'a>(raw: &'a str, key: &str) -> Option<&'a str> {
    let mut want = key.chars().peekable();
    for (i, c) in raw.char_indices() {
        if want.peek().is_none() {
            return Some(&raw[i..]).filter(|rest| rest.chars().any(|c| c.is_ascii_alphanumeric()));
        }
        if c.is_ascii_alphanumeric() && want.next() != Some(c.to_ascii_lowercase()) {
            return None;
        }
    }
    None
}

/// Whether `style` names Regular itself (none, Regular, Roman, Normal), which a font with no style
/// of its own in its names answers; not Book, a face apart in some families ([`answers_style`]).
pub(super) fn names_regular(style: &str) -> bool {
    matches!(norm(style).as_str(), "" | "regular" | "roman" | "normal")
}

/// A Type 1 font named `postscript`, `family` and `full`, written here: one empty `.notdef`
/// glyph in its encrypted part (Adobe Type 1 Font Format, chapters 6 and 7). A PFB file, its
/// encrypted part binary in segments (Adobe Technical Note #5040, §3.3), when `pfb`; else PFA,
/// its encrypted part in hexadecimal.
#[cfg(test)]
pub(super) fn type1_font(postscript: &str, family: &str, full: &str, pfb: bool) -> Vec<u8> {
    let encrypt = |plain: &[u8], mut r: u16| -> Vec<u8> {
        [0u8; 4]
            .iter()
            .chain(plain)
            .map(|&p| {
                let c = p ^ (r >> 8) as u8;
                r = u16::from(c).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
                c
            })
            .collect()
    };
    // `0 250 hsbw endchar` (§6.2).
    let notdef = encrypt(&[139, 247, 142, 13, 14], 4330);
    let mut private = b"dup /Private 8 dict dup begin\n/RD {string currentfile exch readstring pop} executeonly def\n\
        /ND {noaccess def} executeonly def\n/NP {noaccess put} executeonly def\n/lenIV 4 def\n/Subrs 0 array\nreadonly def\n\
        2 index /CharStrings 1 dict dup begin\n"
        .to_vec();
    private.extend(format!("/.notdef {} RD ", notdef.len()).into_bytes());
    private.extend(notdef);
    private.extend(b" ND\nend\nend\nreadonly put\nnoaccess put\ndup /FontName get exch definefont pop\nmark currentfile closefile\n");
    let clear = format!(
        "%!PS-AdobeFont-1.0: {postscript} 001\n12 dict begin\n/FontInfo 4 dict dup begin\n/FullName ({full}) readonly def\n\
         /FamilyName ({family}) readonly def\nend readonly def\n/FontName /{postscript} def /FontType 1 def /PaintType 0 def\n\
         /FontMatrix [0.001 0 0 0.001 0 0] readonly def /FontBBox {{0 0 1000 1000}} readonly def\n\
         /Encoding StandardEncoding def\ncurrentdict end\ncurrentfile eexec\n"
    )
    .into_bytes();
    let encrypted = encrypt(&private, 55665);
    let trailer = [b"0".repeat(64), b"\n".to_vec()].concat().repeat(8).into_iter().chain(b"cleartomark\n".iter().copied()).collect::<Vec<u8>>();
    if pfb {
        let segment = |kind: u8, data: &[u8]| [&[0x80, kind][..], &(data.len() as u32).to_le_bytes(), data].concat();
        return [segment(1, &clear), segment(2, &encrypted), segment(1, &trailer), vec![0x80, 3]].concat();
    }
    let mut out = clear;
    for line in encrypted.chunks(32) {
        out.extend(line.iter().map(|b| format!("{b:02x}")).collect::<String>().into_bytes());
        out.push(b'\n');
    }
    out.extend(trailer);
    out
}
