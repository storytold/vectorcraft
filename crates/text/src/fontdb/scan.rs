use super::build::{style_italic, style_weight};
#[cfg(not(target_arch = "wasm32"))]
use super::dirs::sfnt_of;
use super::face::{MAX_AXES, MAX_INSTANCES};
use super::names::{all_names, name, norm};
#[cfg(not(target_arch = "wasm32"))]
use super::traits::may_set_thai;
use super::traits::{FaceKeys, FaceStyle, FontTraits, face_styles};
use super::{FileRef, MetadataProvider, Path, StringId, Tag};

/// The named instances of a variable font face (its `fvar` table) as styles of the face's family,
/// named by their subfamily names, without the default instance (the face itself) and without
/// names already taken. The default instance's name, when it isn't the face's style name (a face
/// `Regular` whose default instance is `Book`), names the face too (`keys`). Damaged tables give
/// fewer instances or none; the counts read are capped.
pub(super) fn named_instances(
    f: &skrifa::FontRef<'_>,
    family: &str,
    style: &str,
    keys: &mut FaceKeys,
    native_family: Option<String>,
) -> (Vec<FaceStyle>, Option<String>) {
    let axes = f.axes();
    if axes.is_empty() || axes.len() > MAX_AXES {
        return (vec![], None);
    }
    let tags: Vec<Tag> = axes.iter().map(|a| a.tag()).collect();
    let defaults: Vec<f32> = axes.iter().map(|a| a.default_value()).collect();
    let is_default = |coords: &[f32]| coords.len() == defaults.len() && coords.iter().zip(&defaults).all(|(c, d)| (c - d).abs() < 1e-3);
    // The face renders as its default instance. When that instance is another weight than the
    // name table says (`Light` face, Regular default instance), the instance names the face.
    let renamed = tags.iter().any(|t| t.to_be_bytes() == *b"wght").then(|| {
        f.named_instances()
            .iter()
            .take(MAX_INSTANCES)
            .filter(|inst| is_default(&inst.user_coords().take(MAX_AXES).collect::<Vec<f32>>()))
            .find_map(|inst| name(f, &[inst.subfamily_name_id()]))
            .filter(|d| style_weight(d) != style_weight(style))
    });
    let renamed = renamed.flatten();
    // Instances without a PostScript name of their own are named `<prefix>-<style>` (Adobe
    // Technical Note #5902), as PDF and `.ai` files name them.
    let prefix = name(f, &[StringId::VARIATIONS_POSTSCRIPT_NAME_PREFIX]).unwrap_or_else(|| family.to_string());
    if let Some(new) = &renamed {
        let old = norm(style);
        keys.styles.retain(|k| *k != old);
        keys.styles.push(norm(new));
    }
    let mut taken = vec![norm(renamed.as_deref().unwrap_or(style))];
    let mut out = Vec::new();
    for inst in f.named_instances().iter().take(MAX_INSTANCES) {
        let coords: Vec<f32> = inst.user_coords().take(MAX_AXES).collect();
        if coords.len() != tags.len() || coords.iter().any(|c| !c.is_finite()) {
            continue;
        }
        let Some(style) = name(f, &[inst.subfamily_name_id()]) else { continue };
        let ns = norm(&style);
        let at_default = coords.iter().zip(&defaults).all(|(c, d)| (c - d).abs() < 1e-3);
        if at_default {
            // A default instance's own PostScript names are the face's, whatever its style is
            // called; `FontFace::postscript_names` gives them too.
            keys.postscript
                .extend(inst.postscript_name_id().map(|id| all_names(f, id)).unwrap_or_default().iter().map(|n| norm(n)).filter(|k| !k.is_empty()));
        }
        if ns.is_empty() || taken.contains(&ns) {
            continue;
        }
        // The default instance is the face itself.
        if at_default {
            keys.styles.push(ns.clone());
            keys.postscript.push(norm(&format!("{prefix}{style}")));
            taken.push(ns);
            continue;
        }
        taken.push(ns);
        let axis = |tag: &[u8; 4]| tags.iter().zip(&coords).find(|(t, _)| t.to_be_bytes() == *tag).map(|(_, v)| *v);
        let weight = axis(b"wght").map(|w| w.clamp(1.0, 1000.0));
        let italic = style_italic(&style) || axis(b"ital").is_some_and(|v| v >= 0.5) || axis(b"slnt").is_some_and(|v| v != 0.0);
        let mut styles: Vec<String> = std::iter::once(style.clone()).chain(all_names(f, inst.subfamily_name_id())).map(|s| norm(&s)).collect();
        let mut postscript: Vec<String> = inst.postscript_name_id().map(|id| all_names(f, id)).unwrap_or_default().iter().map(|n| norm(n)).collect();
        postscript.push(norm(&format!("{prefix}{style}")));
        for v in [&mut styles, &mut postscript] {
            v.retain(|k| !k.is_empty());
            v.sort();
            v.dedup();
        }
        // Name ID 4 describes the default face, not every named instance of its variable font.
        let keys = FaceKeys { families: keys.families.clone(), styles, legacy: vec![], full_names: vec![], postscript };
        let variations = tags.iter().zip(&coords).map(|(t, v)| (t.to_be_bytes(), *v)).collect();
        out.push(FaceStyle {
            family: family.to_string(),
            native_family: native_family.clone(),
            style,
            keys,
            variations,
            weight,
            italic,
            traits: FontTraits::default(),
        });
    }
    (out, renamed)
}

/// The most faces read from a (possibly damaged) collection.
pub(super) const MAX_FACES: u32 = 256;

/// Parse every face in `data` (a font file or collection) and the named instances of its variable
/// ones. Returns each style with the index of its face.
pub(super) fn enumerate_faces(data: &[u8]) -> Vec<(u32, FaceStyle)> {
    enumerate_faces_with_status(data).0
}

/// The styles of the readable faces and whether any faces could not be read.
pub(super) fn enumerate_faces_with_status(data: &[u8]) -> (Vec<(u32, FaceStyle)>, bool) {
    let count = match FileRef::new(data) {
        Ok(FileRef::Font(_)) => 1,
        Ok(FileRef::Collection(c)) => c.len().min(MAX_FACES),
        Err(_) => 0,
    };
    let mut unreadable = count == 0;
    let mut styles = Vec::new();
    for i in 0..count {
        let Ok(face) = skrifa::FontRef::from_index(data, i) else {
            unreadable = true;
            continue;
        };
        let face_styles = face_styles(&face);
        unreadable |= face_styles.is_empty();
        styles.extend(face_styles.into_iter().map(|style| (i, style)));
    }
    (styles, unreadable)
}

/// The font files held by the file at `path`: its contents, or for a suitcase font the fonts in
/// its resource fork ([`crate::suitcase`]). None when it can't be read.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn font_files(path: &Path) -> Vec<Vec<u8>> {
    if crate::suitcase::is_suitcase(path) {
        return crate::suitcase::read_fonts(path);
    }
    std::fs::read(path).into_iter().collect()
}

/// The tables holding glyphs the font engine draws: TrueType, CFF, CFF2 and VARC outlines, and
/// `sbix` and `CBDT` colour bitmaps. A face with none of them (outlines in Apple's `hvgl` table,
/// monochrome bitmaps only) draws nothing.
#[cfg(not(target_arch = "wasm32"))]
const OUTLINE_TABLES: [&[u8; 4]; 6] = [b"glyf", b"CFF ", b"CFF2", b"VARC", b"sbix", b"CBDT"];

/// The styles of every face in the font file at `path` ([`face_styles`]), reading only its table
/// directories and `name`, `fvar` and `OS/2` tables (and the `cmap` table of a face that may set
/// Thai, [`may_set_thai`]): a scan opens hundreds of font files, many of
/// them megabytes long. Faces without outlines the font engine draws (no [`OUTLINE_TABLES`] table)
/// are left out.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn file_face_names(path: &Path) -> Vec<FaceStyle> {
    file_face_names_reading(path, MAX_FACES, u64::MAX, true).0
}

/// The styles [`file_face_names_counted`] finds within the limits.
#[cfg(all(not(target_arch = "wasm32"), test))]
pub(crate) fn file_face_names_within(path: &Path, max_faces: u32, max_read: u64) -> Vec<FaceStyle> {
    file_face_names_counted(path, max_faces, max_read).0
}

/// Like [`file_face_names`], but limits the scan to `max_faces` faces and `max_read` bytes. Returns the
/// styles and the number of bytes read. Skips the `cmap` table, so [`FontTraits::thai`] is false.
/// For a suitcase font, skips a resource fork whose length exceeds `max_read`, returning no styles,
/// zero bytes, and true. Otherwise, reads the fork with a one-byte check for growth past the limit
/// and applies the limits to each font in a fork that fits.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn file_face_names_counted(path: &Path, max_faces: u32, max_read: u64) -> (Vec<FaceStyle>, u64, bool) {
    file_face_names_reading(path, max_faces, max_read, false)
}

/// [`file_face_names_counted`], reading the `cmap` table of a face that may set Thai when
/// `read_cmap` is true.
#[cfg(not(target_arch = "wasm32"))]
fn file_face_names_reading(path: &Path, max_faces: u32, max_read: u64, read_cmap: bool) -> (Vec<FaceStyle>, u64, bool) {
    if crate::suitcase::is_suitcase(path) {
        if crate::suitcase::fork_len(path) > max_read {
            return (vec![], 0, true);
        }
        return fork_face_names(crate::suitcase::read_fonts_within(path, max_read), max_faces, max_read, read_cmap);
    }
    let mut read = 0;
    let faces = match std::fs::File::open(path) {
        Ok(file) => reader_face_names_within(file, max_faces, max_read, read_cmap, &mut read),
        Err(_) => vec![],
    };
    (faces, read, false)
}

/// [`file_face_names_counted`] for an open file.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn opened_face_names(font: &super::OpenedFont, max_faces: u32, max_read: u64) -> (Vec<FaceStyle>, u64, bool) {
    if let Some(fork) = &font.fork {
        if fork.metadata().is_ok_and(|m| m.len() > max_read) {
            return (vec![], 0, true);
        }
        return fork_face_names(crate::suitcase::fonts_within(fork, max_read), max_faces, max_read, false);
    }
    let mut read = 0;
    let faces = reader_face_names_within(&font.file, max_faces, max_read, false, &mut read);
    (faces, read, false)
}

/// The styles of the `fonts` read from a resource fork, with the bytes read and whether the fork is
/// too long, as [`file_face_names_reading`] gives them.
#[cfg(not(target_arch = "wasm32"))]
fn fork_face_names(
    (fonts, bytes, too_long): (Vec<Vec<u8>>, u64, bool),
    max_faces: u32,
    max_read: u64,
    read_cmap: bool,
) -> (Vec<FaceStyle>, u64, bool) {
    let names = |font| reader_face_names_within(std::io::Cursor::new(font), max_faces, max_read, read_cmap, &mut 0);
    (fonts.into_iter().flat_map(names).collect(), bytes, too_long)
}

/// The faces [`file_face_names_reading`] gives for the font file `file` reads. `read`, 0 at first,
/// becomes the bytes read.
#[cfg(not(target_arch = "wasm32"))]
fn reader_face_names_within(
    mut file: impl std::io::Read + std::io::Seek,
    max_faces: u32,
    max_read: u64,
    read_cmap: bool,
    read: &mut u64,
) -> Vec<FaceStyle> {
    use std::io::SeekFrom;
    /// The largest table read from a (possibly damaged) file, other than `cmap`.
    const MAX_NAME_TABLE: u32 = 1 << 20;
    /// The largest `cmap` table read.
    const MAX_CMAP_TABLE: u32 = 16 << 20;
    /// The `post` table's header: version, italic angle, underline and fixed-pitch fields.
    const POST_HEADER: u32 = 32;
    let mut read_at = |offset: u64, len: usize| -> Option<Vec<u8>> {
        *read = read.checked_add(u64::try_from(len).ok()?).filter(|r| *r <= max_read)?;
        let mut buf = vec![0; len];
        file.seek(SeekFrom::Start(offset)).ok()?;
        file.read_exact(&mut buf).ok()?;
        Some(buf)
    };
    let be32 = |b: &[u8], at: usize| b.get(at..at + 4).and_then(|s| s.try_into().ok()).map(u32::from_be_bytes);
    let Some(head) = read_at(0, 12) else { return vec![] };
    // A collection lists where each face's table directory starts.
    let starts: Vec<u32> = if head.starts_with(b"ttcf") {
        let n = be32(&head, 8).unwrap_or(0).min(max_faces) as usize;
        read_at(12, n * 4).map(|b| b.as_chunks::<4>().0.iter().map(|c| u32::from_be_bytes(*c)).collect()).unwrap_or_default()
    } else {
        vec![0]
    };
    starts
        .into_iter()
        .filter_map(|start| {
            let dir = read_at(start.into(), 12)?;
            let tables = u16::from_be_bytes(dir.get(4..6)?.try_into().ok()?) as usize;
            let records = read_at(u64::from(start) + 12, tables * 16)?;
            if !records.as_chunks::<16>().0.iter().any(|r| OUTLINE_TABLES.iter().any(|t| r.starts_with(*t))) {
                return None;
            }
            // A table's first `most` bytes at most; a table read whole longer than `MAX_NAME_TABLE`
            // (`MAX_CMAP_TABLE` for `cmap`) gives nothing.
            let mut table_within = |tag: &[u8; 4], most: u32| -> Option<Vec<u8>> {
                let rec: &[u8] = records.as_chunks::<16>().0.iter().find(|r| r.starts_with(tag))?;
                let (offset, len) = (be32(rec, 8)?, be32(rec, 12)?.min(most));
                if len > if tag == b"cmap" { MAX_CMAP_TABLE } else { MAX_NAME_TABLE } {
                    return None;
                }
                read_at(offset.into(), len as usize)
            };
            let name = table_within(b"name", u32::MAX)?;
            // A variable font's named instances are styles too.
            let fvar = table_within(b"fvar", u32::MAX);
            // Its OS/2 table (the font's classification, for the menus' filters), when it has one.
            let os2 = table_within(b"OS/2", u32::MAX);
            // Its units per em and italic angle, for Show Similar Fonts ([`super::FontLikeness`]):
            // the `head` table and the `post` table's 32-byte header, as a version 3 table (one
            // without glyph names).
            let head = table_within(b"head", u32::MAX);
            let post = table_within(b"post", POST_HEADER).filter(|p| p.len() == POST_HEADER as usize).map(|mut p| {
                p[..4].copy_from_slice(&0x0003_0000_u32.to_be_bytes());
                p
            });
            // A font holding just these tables, to read them as the font itself would.
            let mut tables: Vec<(&[u8; 4], &[u8])> = vec![(b"name", &name)];
            for (tag, data) in [(b"fvar", &fvar), (b"OS/2", &os2), (b"head", &head), (b"post", &post)] {
                if let Some(data) = data {
                    tables.push((tag, data.as_slice()));
                }
            }
            let mut font = sfnt_of(&tables)?;
            // Its character map too when it may set Thai, to tell whether it does.
            let cmap = if read_cmap && may_set_thai(&skrifa::FontRef::new(&font).ok()?) { table_within(b"cmap", u32::MAX) } else { None };
            if let Some(cmap) = &cmap {
                tables.push((b"cmap", cmap.as_slice()));
                font = sfnt_of(&tables)?;
            }
            Some(face_styles(&skrifa::FontRef::new(&font).ok()?))
        })
        .flatten()
        .collect()
}

/// Whether the file at `path` is a font file by its extension (`.ttf`, `.otf`, `.ttc` or `.otc`,
/// in any case), as the font scan reads the files in a folder.
pub fn is_font_file(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["ttf", "otf", "ttc", "otc"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Whether the file at `path` is a suitcase font ([`crate::suitcase`]): on macOS, a file with
/// nothing in its data and its fonts in its resource fork. Never on the web.
pub fn is_suitcase(path: &Path) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::suitcase::is_suitcase(path)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
        false
    }
}
