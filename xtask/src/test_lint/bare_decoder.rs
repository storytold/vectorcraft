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
//! A function of `image` and the `Decoder` of `tiff` also count when a `use` of the file imports them. A call that
//! names another format is not reported, as it refuses a TIFF. The rule does not find a cursor or a format that
//! comes from a local or from another function, or an import under another name.

use super::flow::{arguments, is_declared, path_start};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, imports, norm, skip_ws, statement_end, words};

/// What the code has when it can have such a call.
const NAMES: [&[u8]; 4] = [b"load_from_memory", b"image::load", b"ImageReader", b"Decoder"];

/// The functions that the rule knows.
const CALLS: [&str; 5] = ["load_from_memory", "load_from_memory_with_format", "load", "new", "with_format"];

/// Whether a `use` of `m` that starts with the crate `krate` names `name`.
fn imported(m: &[u8], krate: &[u8], name: &str) -> bool {
    imports(m).into_iter().any(|at| {
        let (from, end) = (skip_ws(m, at + "use".len()), statement_end(m, at));
        words(m, krate, from, end).first() == Some(&from) && !words(m, name.as_bytes(), from, end).is_empty()
    })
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
        let start = path_start(&m, at);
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
            ("new", "ImageReader" | "TiffDecoder") => bytes,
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
        ] {
            assert_eq!(hits_in(FILE, &with(call)).iter().map(|h| h.line).collect::<Vec<_>>(), [2], "{call}");
        }
    }

    #[test]
    fn an_imported_decoder_is_reported() {
        for (import, call) in [
            ("use image::load_from_memory;", "load_from_memory(bytes)"),
            ("use image::{ImageFormat, load_from_memory_with_format};", "load_from_memory_with_format(bytes, ImageFormat::Tiff)"),
            ("use tiff::decoder::{Decoder, Limits};", "Decoder::new(Cursor::new(bytes))"),
        ] {
            let src = format!("{import}\n{}", with(call));
            assert_eq!(hits_in(FILE, &src).iter().map(|h| h.line).collect::<Vec<_>>(), [3], "{import}");
            // The function or the type of another crate.
            let other = src.replace("use image::", "use fonts::").replace("use tiff::", "use png::");
            assert_ne!(other, src);
            assert_eq!(hits_in(FILE, &other), [], "{import}");
        }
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
