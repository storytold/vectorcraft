//! Writes `crates/engine/data/letter-shapes.bin.gz`, the table `type.retypeSimilar` finds similar fonts in:
//! `cargo run -p vectorcraft-text --example letter_shapes -- INDEX_DIR FONTS_DIR OUT`.
//! INDEX_DIR holds the built-in font list's `google-fonts.json.gz` and `noto.json.gz` (`crates/font-store/index/indexes`
//! in craft-libs), and FONTS_DIR the fonts' files, each named by its sha256 with its own extension. A file that isn't
//! there is left out, and so is a file over 20 MB. The same input writes the same bytes.
// Example (dev tool): unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Write as _;
use std::path::{Path, PathBuf};

use craft_font_store::{Family, FontFile, Index};
use kurbo::BezPath;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, MetadataProvider as _};
use vectorcraft_text::letter_shapes::{CHARS, LetterShape, LetterShapes, ShapedFace};

/// Larger files (most are Chinese, Japanese and Korean fonts) are left out.
const MAX_FILE: u64 = 20_000_000;
/// The faces measured of a family: the ones nearest these weights, upright and italic.
const WEIGHTS: [u16; 2] = [400, 700];
/// A face with fewer of the characters sets no Latin text.
const MIN_LETTERS: usize = 20;

/// Draws y down, as documents do.
struct Pen(BezPath);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((f64::from(x), -f64::from(y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((f64::from(x), -f64::from(y)));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.quad_to((f64::from(cx), -f64::from(cy)), (f64::from(x), -f64::from(y)));
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.curve_to((f64::from(ax), -f64::from(ay)), (f64::from(bx), -f64::from(by)), (f64::from(x), -f64::from(y)));
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}

/// A face to measure: its file, its style's name and where it lies on the file's axes.
struct Wanted<'a> {
    file: &'a FontFile,
    style: String,
    at: Vec<(String, f32)>,
}

fn style_name(weight: u16, italic: bool) -> String {
    let name = match weight {
        100 => "Thin",
        200 => "ExtraLight",
        300 => "Light",
        500 => "Medium",
        600 => "SemiBold",
        700 => "Bold",
        800 => "ExtraBold",
        900 => "Black",
        _ => "Regular",
    };
    match (name, italic) {
        ("Regular", true) => "Italic".to_string(),
        (name, true) => format!("{name} Italic"),
        (name, false) => name.to_string(),
    }
}

/// The style of `family`'s static `file` as the app finds it in the font list: the end of its PostScript name after the
/// family's name (`Geo-Oblique`), and the name of its weight where it has none.
fn static_style(family: &Family, file: &FontFile) -> String {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let usual = style_name(file.weight, file.is_italic());
    let mut ends = file.postscript.iter().filter_map(|name| {
        let (start, end) = name.split_once('-')?;
        // The family's name can hold the hyphen: `PTSans-NarrowBold`.
        let family = plain(&family.family);
        let mut inside = family.strip_prefix(&plain(start)).filter(|rest| plain(end).starts_with(*rest)).map_or(0, |rest| rest.chars().count());
        let end = end.trim_start_matches(|c: char| {
            let skip = !c.is_alphanumeric() || inside > 0;
            inside = inside.saturating_sub(usize::from(c.is_alphanumeric()));
            skip
        });
        Some(end).filter(|end| !end.is_empty())
    });
    let first = ends.next();
    if first.is_none() || first.into_iter().chain(ends).any(|end| plain(end) == plain(&usual)) {
        return usual;
    }
    // `BoldOblique` is Bold Oblique.
    let mut spaced = String::new();
    for c in first.unwrap().chars() {
        if c == '-' || c.is_uppercase() && spaced.ends_with(char::is_lowercase) {
            spaced.push(' ');
        }
        if c != '-' {
            spaced.push(c);
        }
    }
    spaced
}

/// The faces of `family` nearest [`WEIGHTS`], upright and italic, at normal width where it has one.
fn wanted(family: &Family) -> Vec<Wanted<'_>> {
    let mut out: Vec<Wanted> = vec![];
    for italic in [false, true] {
        for weight in WEIGHTS {
            let far = |w: f32| (w - f32::from(weight)).abs();
            let mut faces: Vec<(f32, f32, Wanted)> = vec![];
            for file in family.files.iter().filter(|f| f.size <= MAX_FILE && f.is_italic() == italic) {
                if !file.is_variable() {
                    let style = static_style(family, file);
                    faces.push(((file.width - 100.0).abs(), far(f32::from(file.weight)), Wanted { file, style, at: vec![] }));
                }
                for i in &file.instances {
                    let at = |tag: &str| i.coordinates.get(tag).copied();
                    let coordinates = i.coordinates.iter().map(|(tag, v)| (tag.clone(), *v)).collect();
                    faces.push((
                        (at("wdth").unwrap_or(file.width) - 100.0).abs(),
                        far(at("wght").unwrap_or(f32::from(file.weight))),
                        Wanted { file, style: i.name.clone(), at: coordinates },
                    ));
                }
            }
            // The first of equal ones, in the list's order.
            let Some((_, _, face)) = faces.into_iter().min_by(|a, b| (a.0, a.1).partial_cmp(&(b.0, b.1)).unwrap()) else { continue };
            if !out.iter().any(|o| o.file.sha256 == face.file.sha256 && o.style == face.style) {
                out.push(face);
            }
        }
    }
    out
}

/// The shapes of [`CHARS`] in `face`, or `None` for a file that is no font.
fn letters(data: &[u8], face: &Wanted) -> Option<Vec<Option<LetterShape>>> {
    let font = FontRef::from_index(data, 0).ok()?;
    let location = font.axes().location(face.at.iter().map(|(tag, v)| (tag.as_str(), *v)));
    let (outlines, chars) = (font.outline_glyphs(), font.charmap());
    let shape = |c: char| {
        let mut pen = Pen(BezPath::new());
        let glyph = outlines.get(chars.map(c)?)?;
        glyph.draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::from(&location)), &mut pen).ok()?;
        LetterShape::of(&pen.0, true)
    };
    Some(CHARS.chars().map(shape).collect())
}

fn path_of(dir: &Path, file: &FontFile) -> PathBuf {
    dir.join(format!("{}.{}", file.sha256, file.file_name().rsplit('.').next().unwrap()))
}

fn main() {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [indexes, fonts, out] = args.as_slice() else { panic!("usage: letter_shapes INDEX_DIR FONTS_DIR OUT") };
    let read = |name: &str| Index::from_gzip(&std::fs::read(indexes.join(name)).unwrap()).unwrap();
    let index = Index::merge(["google-fonts.json.gz", "noto.json.gz"].map(read));
    // Many families borrow the Latin letters of another one. The family made for Latin text comes first, then the one
    // with the shortest name: Noto Sans before the families of other scripts that share its letters.
    let mut families: Vec<&Family> = index.families().iter().collect();
    families.sort_by_key(|f| (f.sample_script.as_deref() != Some("Latn"), f.family.chars().count(), &f.family, &f.source));
    let (mut table, mut measured, mut absent) = (LetterShapes::default(), 0, 0);
    for family in families {
        for face in wanted(family) {
            let Ok(data) = std::fs::read(path_of(fonts, face.file)) else {
                absent += 1;
                continue;
            };
            let Some(letters) = letters(&data, &face) else { continue };
            if letters.iter().flatten().count() < MIN_LETTERS {
                continue;
            }
            measured += 1;
            table.add(ShapedFace { source: family.source.clone(), family: family.family.clone(), style: face.style }, &letters);
        }
    }
    let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::best());
    gz.write_all(&table.to_bytes()).unwrap();
    let bytes = gz.finish().unwrap();
    std::fs::write(out, &bytes).unwrap();
    println!("{measured} faces measured, {} written in {} bytes, {absent} not in the folder", table.len(), bytes.len());
}
