//! The `bare-decoder` rule: a decoder that gets the bytes of an image file as they are, though the file can be a
//! TIFF.
//!
//! A TIFF file can hold several images, and the first of them can be a small preview. `cmyk::shown_image` of
//! `vectorcraft_doc` gives the bytes of a file with the image that the app shows first, and nothing for a TIFF
//! whose size or tags ask for too much memory. `cmyk::image_reader` makes an `ImageReader` of them, which also
//! reads a BigTIFF.
//!
//! The rule reads the code that ships. It reports these calls, which can open a TIFF:
//!
//! - `image::load_from_memory(…)`, which finds the format itself;
//! - `ImageReader::new(…)`, `TiffDecoder::new(…)` and `tiff::decoder::Decoder::new(…)` on a `Cursor::new(…)`;
//! - `image::load_from_memory_with_format(…)`, `image::load(…)` and `ImageReader::with_format(…)` with
//!   `ImageFormat::Tiff`, the last two on a `Cursor::new(…)`.
//!
//! A function of `image` and the `Decoder` of `tiff` also count when a `use` of the file imports them and no `use`
//! takes the name from another crate. The rule misses imports under another name or inside a `use {…}`
//! group without a crate before the braces. It also misses a cursor or format passed in from a local or
//! another function. It skips explicit non-TIFF formats, including one set on a local reader with
//! `set_format` later in the same block, when no `set_format` of that reader can make it a TIFF and nothing uses
//! the reader before its format is set, other than to set or ask for its limits or its format.

use super::flow::{arguments, is_declared, path_start, plain_let, receiver};
use super::loops::shipped;
use super::{
    File, Hit, Rule, block_close, calls_at, contains, enclosing_open, imports, is_ident, matching, name_at, norm, skip_ws, statement_end,
    statement_start, words,
};

/// What the code has when it can have such a call.
const NAMES: [&[u8]; 3] = [b"load", b"ImageReader", b"Decoder"];

/// The functions that the rule knows.
const CALLS: [&str; 5] = ["load_from_memory", "load_from_memory_with_format", "load", "new", "with_format"];

/// The methods of a reader that leave its image unread.
const SETS: [&str; 4] = ["format", "limits", "no_limits", "set_format"];

/// Whether a `use` of `m` names `name`, and each one that does starts with the crate `krate`.
fn imported(m: &[u8], krate: &[u8], name: &str) -> bool {
    let spans = imports(m).into_iter().map(|at| (skip_ws(m, at + "use".len()), statement_end(m, at)));
    let named: Vec<_> = spans.filter(|&(from, end)| !words(m, name.as_bytes(), from, end).is_empty()).collect();
    !named.is_empty() && named.into_iter().all(|(from, end)| words(m, krate, from, end).first() == Some(&from))
}

/// Where the path that ends with the name at `at` starts, also when a line ends after a `::` of it.
fn whole_path_start(m: &[u8], at: usize) -> usize {
    let mut start = path_start(m, at);
    loop {
        let before = m[..start].trim_ascii_end();
        if before.len() == start || !before.ends_with(b"::") {
            return start;
        }
        start = path_start(m, before.len());
    }
}

/// Whether `format`, an argument without its space, names a format of `ImageFormat` other than TIFF.
fn names_other_format(format: &str) -> bool {
    let mut parts = format.rsplit("::");
    let variant = parts.next().unwrap_or_default();
    parts.next() == Some("ImageFormat") && variant != "Tiff" && !variant.is_empty() && variant.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Whether `reader` names another value at `at` than at `from`: a `let` between the two, in a block around `at`,
/// gives the name a value that is not made from the reader.
fn names_another(m: &[u8], reader: &str, from: usize, at: usize) -> bool {
    words(m, b"let", from, at).into_iter().any(|again| {
        let other =
            plain_let(m, again).is_some_and(|(name, (from, to))| name == reader && to < at && words(m, reader.as_bytes(), from, to).is_empty());
        other && enclosing_open(m, again).and_then(|open| matching(m, open)).is_some_and(|close| close > at)
    })
}

/// Whether the reader made at `start..at` is the value of a `let`, as it is or after `with_guessed_format`, that is
/// followed in its block by a `set_format` with a format other than TIFF, and by none with another argument. Nothing
/// can read the image before such a call in the same block or in one around the use.
fn sets_other_format(m: &[u8], start: usize, at: usize) -> bool {
    let Some(block) = enclosing_open(m, start).filter(|&open| m[open] == b'{') else { return false };
    let Some(end) = matching(m, block) else { return false };
    let binding = skip_ws(m, statement_start(m, block + 1, start));
    if words(m, b"let", binding, start).first() != Some(&binding) {
        return false;
    }
    let Some((reader, (from, to))) = plain_let(m, binding) else { return false };
    let Some(close) = matching(m, skip_ws(m, at + "new".len())) else { return false };
    if from != start || close >= to || to >= end {
        return false;
    }
    let chain = norm(&m[close + 1..to]);
    if !["", ".with_guessed_format()?", ".with_guessed_format().ok()?", ".with_guessed_format().unwrap()"].contains(&chain.as_str()) {
        return false;
    }
    let setters: Vec<usize> = calls_at(m, to + 1, end)
        .into_iter()
        .filter(|&(call, ref name, method)| {
            let (from, to) = receiver(m, call);
            method && name == "set_format" && &m[from..to] == reader.as_bytes()
        })
        .filter(|&(call, _, _)| !names_another(m, &reader, to + 1, call))
        .map(|(call, _, _)| call)
        .collect();
    let other = |call: usize| {
        let args = arguments(m, call);
        matches!(args.as_slice(), [(from, to)] if names_other_format(&norm(&m[*from..*to])))
    };
    let is_set = |at: usize| setters.iter().any(|&call| call < at && at < block_close(m, call));
    let used_before = words(m, reader.as_bytes(), to + 1, end)
        .into_iter()
        .any(|used| can_read(m, &reader, used) && !is_set(used) && !names_another(m, &reader, to + 1, used));
    setters.iter().any(|&call| enclosing_open(m, call) == Some(block)) && setters.iter().all(|&call| other(call)) && !used_before
}

/// Whether the name `reader` at `at` can read the image: it is no field of another value, no label of a field, no
/// name that a `let` declares again, and no receiver of a method of [`SETS`].
fn can_read(m: &[u8], reader: &str, at: usize) -> bool {
    let before = m[..at].trim_ascii_end();
    let is_field = before.ends_with(b".") && !before.ends_with(b"..");
    let binding = before.strip_suffix(b"mut").map_or(before, <[u8]>::trim_ascii_end);
    let is_declared_again = binding.strip_suffix(b"let").is_some_and(|before| !before.last().copied().is_some_and(is_ident));
    let dot = skip_ws(m, at + reader.len());
    let (from, to) = name_at(m, dot + 1);
    let is_setting = m.get(dot) == Some(&b'.') && SETS.iter().any(|name| name.as_bytes() == &m[from..to]);
    // `Size { reader: 1 }`, and not `Size { reader }`.
    let is_label = m[dot..].starts_with(b":") && !m[dot..].starts_with(b"::");
    !is_field && !is_label && !is_declared_again && !is_setting
}

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !NAMES.iter().any(|name| contains(&file.m, name)) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let mut hits = vec![];
    for (at, name, method) in calls_at(&m, 0, m.len()) {
        if method || !CALLS.contains(&name.as_str()) || is_declared(&m, at) {
            continue;
        }
        let start = whole_path_start(&m, at);
        let path = norm(&m[start..at]);
        let owner = path.trim_end_matches("::").rsplit("::").next().unwrap_or_default();
        let args: Vec<String> = arguments(&m, at).into_iter().map(|(from, to)| norm(&m[from..to])).collect();
        let bytes = args.first().is_some_and(|arg| arg.contains("Cursor::new("));
        let tiff = args.get(1).is_some_and(|arg| arg.ends_with("ImageFormat::Tiff"));
        let of_image = || owner == "image" || owner.is_empty() && imported(&m, b"image", &name);
        let of_tiff = || path.ends_with("tiff::decoder::Decoder::") || path == "Decoder::" && imported(&m, b"tiff", "Decoder");
        let bare = match (name.as_str(), owner) {
            ("load_from_memory", _) => of_image(),
            ("load_from_memory_with_format", _) => tiff && of_image(),
            ("load", _) => bytes && tiff && of_image(),
            ("with_format", "ImageReader") => bytes && tiff,
            ("new", "ImageReader") => bytes && !sets_other_format(&m, start, at),
            ("new", "TiffDecoder") => bytes,
            ("new", "Decoder") => bytes && of_tiff(),
            _ => false,
        };
        if bare {
            let note = format!("`{path}{name}` reads a TIFF from its first image and without a check of its size");
            let mut hit = file.hit(start, Rule::BareDecoder, "", note);
            // The path can have a line break in it.
            hit.last = file.lines.of(at);
            hits.push(hit);
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/engine/src/cmd/size.rs";

    /// The size of an image file.
    const PLAIN: &str =
        "fn size(bytes: &[u8]) -> Option<(u32, u32)> {\n    let img = image::load_from_memory(bytes).ok()?;\n    Some(img.dimensions())\n}\n";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "bare-decoder").collect()
    }

    fn with(call: &str) -> String {
        let src = PLAIN.replace("image::load_from_memory(bytes)", call);
        assert_ne!(src, PLAIN);
        src
    }

    #[test]
    fn a_decoder_that_can_open_a_tiff_as_it_is_is_reported() {
        assert_eq!(hits_in(FILE, PLAIN).iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
        for call in [
            "image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()",
            "ImageReader::new(BufReader::new(Cursor::new(&bytes[..])))",
            "tiff::decoder::Decoder::new(Cursor::new(bytes))",
            "image::codecs::tiff::TiffDecoder::new(Cursor::new(bytes))",
            "image::load_from_memory_with_format(bytes, image::ImageFormat::Tiff)",
            "ImageReader::with_format(Cursor::new(bytes), ImageFormat::Tiff)",
            "image::load(Cursor::new(bytes), ImageFormat::Tiff)",
            "image::ImageReader::new(\n        Cursor::new(bytes),\n    )",
            "image::ImageReader::\n        new(Cursor::new(bytes))",
        ] {
            assert_eq!(hits_in(FILE, &with(call)).iter().map(|h| h.line).collect::<Vec<_>>(), [2], "{call}");
        }
    }

    #[test]
    fn an_imported_decoder_is_reported() {
        for (import, call) in [
            ("use image::load_from_memory;", "load_from_memory(bytes)"),
            ("use image::{ImageFormat, load_from_memory_with_format};", "load_from_memory_with_format(bytes, ImageFormat::Tiff)"),
            ("use image::load;", "load(Cursor::new(bytes), format::ImageFormat::Tiff)"),
            ("use tiff::decoder::{Decoder, Limits};", "Decoder::new(Cursor::new(bytes))"),
        ] {
            let src = format!("{import}\n{}", with(call));
            assert_eq!(hits_in(FILE, &src).iter().map(|h| h.line).collect::<Vec<_>>(), [3], "{import}");
            // The function or the type of another crate.
            let other = src.replace("use image::", "use fonts::").replace("use tiff::", "use png::");
            assert_ne!(other, src);
            assert_eq!(hits_in(FILE, &other), [], "{import}");
        }
        // Another module of the file has the name from another crate.
        let png = format!("mod a {{\n    use tiff::decoder::Decoder;\n}}\nuse png::Decoder;\n{}", with("Decoder::new(Cursor::new(bytes))"));
        assert_eq!(hits_in(FILE, &png), []);
    }

    #[test]
    fn a_reader_with_a_format_set_in_the_same_block() {
        let src = PLAIN.replace("let img = image::load_from_memory(bytes).ok()?;", "let mut img = image::ImageReader::new(Cursor::new(bytes));");
        assert_eq!(hits_in(FILE, &src).iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
        let png = src.replace("    Some(", "    img.set_format(image::ImageFormat::Png);\n    Some(");
        assert_eq!(hits_in(FILE, &png), []);
        let tiff = png.replace("ImageFormat::Png", "ImageFormat::Tiff");
        assert_eq!(hits_in(FILE, &tiff).iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
        for end in ["?", ".ok()?", ".unwrap()"] {
            let guessed = png.replace("Cursor::new(bytes));", &format!("Cursor::new(bytes))\n        .with_guessed_format(){end};"));
            assert_ne!(guessed, png);
            assert_eq!(hits_in(FILE, &guessed), [], "{end}");
        }
        for again in [
            "    img.set_format(ImageFormat::Tiff);\n",
            "    if deep {\n        img.set_format(ImageFormat::Tiff);\n    }\n",
            "    img.set_format(found);\n",
            "    let mut img = img;\n    img.set_format(ImageFormat::Tiff);\n",
            "    {\n        let mut img = ImageReader::open(path)?;\n    }\n    img.set_format(ImageFormat::Tiff);\n",
        ] {
            let changed = png.replace("    Some(", &format!("{again}    Some("));
            assert_eq!(hits_in(FILE, &changed).iter().map(|h| h.line).collect::<Vec<_>>(), [2], "{again}");
        }
        // The reader in the block is another one with the same name.
        let shadowed = png.replace(
            "    Some(",
            "    {\n        let mut img = ImageReader::open(path)?;\n        img.set_format(ImageFormat::Tiff);\n    }\n    Some(",
        );
        assert_ne!(shadowed, png);
        assert_eq!(hits_in(FILE, &shadowed), []);
        // What stands between the reader and its format.
        let before = |code: &str| {
            let src = png.replace("    img.set_format", &format!("{code}    img.set_format"));
            assert_ne!(src, png);
            hits_in(FILE, &src).len()
        };
        for code in [
            "    if !png_only {\n        return img.decode();\n    }\n",
            "    show(&mut img);\n",
            "    let size = Size { img };\n",
            "    let size = Size { img: img };\n",
            "    if png_only {\n        img.set_format(ImageFormat::Png);\n    }\n    show(&mut img);\n",
        ] {
            assert_eq!(before(code), 1, "{code}");
        }
        for code in [
            "    img.limits(limits);\n",
            "    if jpeg {\n        img.set_format(ImageFormat::Jpeg);\n        return img.decode();\n    }\n",
            "    {\n        let mut img = ImageReader::open(path)?;\n        img.decode()?;\n    }\n",
            "    self.img.decode()?;\n",
            "    let size = Size { img: 1 };\n",
        ] {
            assert_eq!(before(code), 0, "{code}");
        }
        let other = png.replace("img.set_format", "other.set_format");
        assert_eq!(hits_in(FILE, &other).iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
        let outside = format!("{src}\nfn another() {{ img.set_format(ImageFormat::Png); }}");
        assert_eq!(hits_in(FILE, &outside).iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn a_checked_file_and_another_format_are_not_reported() {
        for call in [
            "vectorcraft_doc::cmyk::image_reader(bytes)",
            "image::ImageReader::new(vectorcraft_doc::cmyk::shown_image(bytes)?)",
            "tiff::decoder::Decoder::new(shown_image(bytes)?)",
            "image::load_from_memory_with_format(bytes, image::ImageFormat::Png)",
            "ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg)",
            "png::Decoder::new(Cursor::new(bytes))",
            "craft_eps::ascii85::Decoder::new(Cursor::new(bytes))",
            "BmpDecoder::new(Cursor::new(bytes))",
            "store.load_from_memory(bytes)",
            "fonts::load_from_memory(bytes)",
            // The path of a file, which is no part of a document yet.
            "ImageReader::open(path)",
        ] {
            assert_eq!(hits_in(FILE, &with(call)), [], "{call}");
        }
        let text =
            PLAIN.replace("let img", "// Not image::load_from_memory(bytes).\n    let note = \"image::load_from_memory(bytes)\";\n    let img");
        assert_eq!(hits_in(FILE, &text).iter().map(|h| h.line).collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn tests_are_not_read() {
        for path in ["crates/engine/src/cmd/size/tests.rs", "crates/engine-tests-files/src/size.rs", "crates/import/fuzz/size.rs"] {
            assert_eq!(hits_in(path, PLAIN), [], "{path}");
        }
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{PLAIN}}}\n")), []);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, PLAIN);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[3].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("bare-decoder") && failed.contains("image_reader"), "{failed}");
        let allowed = PLAIN.replace("    let img", "    // test-lint: allow bare-decoder the app made these bytes\n    let img");
        assert_ne!(allowed, PLAIN);
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
