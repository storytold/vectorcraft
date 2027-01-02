//! `thumbnail` and the Linux `.thumbnailer` entry that runs it for file managers.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const THUMBNAILER: &str = include_str!("../../../../packaging/linux/ai.storyteller.vectorcraft.thumbnailer");
const MIME: &str = include_str!("../../../../packaging/linux/ai.storyteller.vectorcraft.mime.xml");
const PACKAGE: &str = include_str!("../../../../packaging/linux/package.sh");

/// Returns a new empty folder in the temp folder, removed with everything in it when the guard drops.
fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn cli(args: &[&str]) -> Output {
    Command::new(crate::bin()).args(args).output().unwrap()
}

/// Saves a `width`×`height` document with a rectangle on its artboard as `name` in `dir` and returns its path.
fn document(dir: &Path, name: &str, width: u32, height: u32) -> PathBuf {
    save(dir, name, width, height, &["--cmd", "shape.rectangle", "--params", r#"{"x":10,"y":10,"width":40,"height":20}"#])
}

/// Saves a new `width`×`height` document as `name` in `dir` after the `run` arguments `steps`.
fn save(dir: &Path, name: &str, width: u32, height: u32, steps: &[&str]) -> PathBuf {
    let path = dir.join(name);
    let size = format!(r#"{{"width":{width},"height":{height}}}"#);
    let mut args = vec!["run", "--cmd", "file.new", "--params", &size];
    args.extend_from_slice(steps);
    args.extend(["--export", path.to_str().unwrap()]);
    let out = cli(&args);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    path
}

/// The width and height in a PNG's IHDR chunk, after checking that it is the 8-bit, non-interlaced
/// RGBA a thumbnail must be (<https://specifications.freedesktop.org/thumbnail-spec/latest/creation.html>).
fn png_size(png: &[u8]) -> (u32, u32) {
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n") && &png[12..16] == b"IHDR", "not a PNG");
    assert_eq!((png[24], png[25], png[28]), (8, 6, 0), "bit depth, color type (RGBA) and interlacing");
    let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    (be(&png[16..20]), be(&png[20..24]))
}

/// The value of `key` in the entry's `[Thumbnailer Entry]` group.
fn entry(key: &str) -> &'static str {
    assert_eq!(THUMBNAILER.lines().next(), Some("[Thumbnailer Entry]"));
    THUMBNAILER.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).unwrap_or_else(|| panic!("no {key} key"))
}

/// The file manager's command for the entry: `Exec` split at spaces, `%s` the size, `%i` the
/// input path and `%o` the output path (the codes the thumbnail factories expand).
fn exec(size: u32, input: &Path, output: &Path) -> Vec<String> {
    entry("Exec")
        .split(' ')
        .map(|arg| match arg {
            "%s" => size.to_string(),
            "%i" => input.to_string_lossy().into_owned(),
            "%o" => output.to_string_lossy().into_owned(),
            other => {
                assert!(!other.contains('%'), "a field code the CLI doesn't take: {other}");
                other.to_string()
            }
        })
        .collect()
}

/// The entry runs the CLI with the size, the document and the PNG to write, as a file manager
/// does: with no environment, and the PNG is the first artboard at that size, drawn by the
/// renderer that embeds a native file's preview (the document is saved without one).
#[test]
fn the_thumbnailer_entry_writes_the_first_artboard() {
    let dir = tmp();
    let doc = document(dir.path(), "wide.vectorcraft", 200, 100);
    without_preview(&doc);
    let out = dir.path().join("wide.png");
    let command = exec(128, &doc, &out);
    assert_eq!(command[0], entry("TryExec"));
    assert_eq!(command[0], "vectorcraft-cli");
    let run = Command::new(crate::bin()).args(&command[1..]).env_clear().output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let png = std::fs::read(&out).unwrap();
    assert_eq!(png_size(&png), (128, 64));
    let saved = vectorcraft_format::load(&std::fs::read(&doc).unwrap()).unwrap();
    assert_eq!(Some(png), vectorcraft_render::encode::first_artboard_png(&saved, 128).unwrap(), "the renderer's picture");
}

/// Each type the entry lists is a native document type the app's MIME package declares, and the
/// packages install the entry where the thumbnail factories look.
#[test]
fn the_thumbnailer_entry_covers_the_native_types() {
    let types: Vec<&str> = entry("MimeType").split(';').filter(|t| !t.is_empty()).collect();
    assert_eq!(types, ["application/x-vectorcraft", "application/x-vectorcraft-template"]);
    for t in types {
        assert!(MIME.contains(&format!("<mime-type type=\"{t}\">")), "the MIME package doesn't declare {t}");
    }
    assert!(
        PACKAGE.contains(r#"install -Dm644 "$HERE/$APP_ID.thumbnailer" "$STAGE/usr/share/thumbnailers/$APP_ID.thumbnailer""#),
        "package.sh doesn't install the entry"
    );
}

/// `path`'s document saved again without the preview native saves embed by default.
fn without_preview(path: &Path) {
    let doc = vectorcraft_format::load(&std::fs::read(path).unwrap()).unwrap();
    assert!(vectorcraft_format::preview(&std::fs::read(path).unwrap()).is_some(), "the CLI's save embeds a preview");
    std::fs::write(path, vectorcraft_format::save_with(&doc, &vectorcraft_format::SaveOptions::default()).unwrap()).unwrap();
}

/// `path`'s document saved again with a `width`×`height` preview of opaque red embedded.
fn with_red_preview(path: &Path, width: u32, height: u32) {
    let doc = vectorcraft_format::load(&std::fs::read(path).unwrap()).unwrap();
    let preview = vectorcraft_render::Rendered { width, height, pixels: [255, 0, 0, 255].repeat((width * height) as usize) };
    let options = vectorcraft_format::SaveOptions { preview: Some(preview.to_png().unwrap()), ..Default::default() };
    std::fs::write(path, vectorcraft_format::save_with(&doc, &options).unwrap()).unwrap();
}

/// A native file whose embedded preview is at least the asked size gets that preview scaled down,
/// not a new rendering of the document; a smaller preview is not scaled up, and the document is
/// rendered instead.
#[test]
fn thumbnail_scales_a_large_enough_embedded_preview_down() {
    let dir = tmp();
    let doc = document(dir.path(), "previewed.vectorcraft", 200, 100);
    let saved = vectorcraft_format::load(&std::fs::read(&doc).unwrap()).unwrap();
    let rendered = vectorcraft_render::encode::first_artboard_png(&saved, 128).unwrap();
    with_red_preview(&doc, 1024, 512);
    let out = dir.path().join("previewed.png");
    let run = cli(&["thumbnail", "--size", "128", doc.to_str().unwrap(), out.to_str().unwrap()]);
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    let png = std::fs::read(&out).unwrap();
    assert_eq!(png_size(&png), (128, 64));
    let red = vectorcraft_quicklook::Picture { width: 128, height: 64, rgba: [255, 0, 0, 255].repeat(128 * 64) };
    assert_eq!(png, red.to_png().unwrap(), "the preview, scaled");
    // A 64-pixel preview is smaller than the 128 pixels asked for.
    with_red_preview(&doc, 64, 32);
    let run = cli(&["thumbnail", "--size", "128", doc.to_str().unwrap(), out.to_str().unwrap()]);
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    assert_eq!(Some(std::fs::read(&out).unwrap()), rendered, "the renderer's picture");
}

/// The size defaults to 256 pixels on the longer side, and a tall artboard is fitted by its height.
#[test]
fn thumbnail_fits_the_longer_side() {
    let dir = tmp();
    let doc = document(dir.path(), "tall.vectorcraft", 100, 400);
    let out = dir.path().join("tall.png");
    let run = cli(&["thumbnail", doc.to_str().unwrap(), out.to_str().unwrap()]);
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    assert_eq!(png_size(&std::fs::read(&out).unwrap()), (64, 256));
}

/// A size outside 1 to 1024 pixels, a missing file name and an unknown option are errors, and no
/// PNG is written.
#[test]
fn thumbnail_refuses_bad_arguments() {
    let dir = tmp();
    let doc = document(dir.path(), "args.vectorcraft", 100, 100);
    let out = dir.path().join("args.png");
    let (d, o) = (doc.to_str().unwrap(), out.to_str().unwrap());
    for (args, says) in [
        (vec!["thumbnail", "--size", "0", d, o], "--size"),
        (vec!["thumbnail", "--size", "1025", d, o], "--size"),
        (vec!["thumbnail", "--size", "big", d, o], "--size"),
        (vec!["thumbnail", "--size"], "--size"),
        (vec!["thumbnail", d], "IN and OUT"),
        (vec!["thumbnail", "--quality", "9", d, o], "--quality"),
    ] {
        let run = cli(&args);
        assert!(!run.status.success(), "{args:?}");
        assert!(String::from_utf8_lossy(&run.stderr).contains(says), "{args:?}: {}", String::from_utf8_lossy(&run.stderr));
        assert!(!out.exists(), "{args:?} wrote a PNG");
    }
}

/// `thumbnail`, `convert` and the export of `run` refuse an OUT written as a folder and one that is a folder. The
/// error names OUT, and nothing is written.
#[test]
fn out_is_not_the_path_of_a_folder() {
    let dir = tmp();
    let doc = document(dir.path(), "drawing.vectorcraft", 100, 100);
    let there = dir.path().join("there");
    std::fs::create_dir(&there).unwrap();
    let (d, there) = (doc.to_str().unwrap(), there.to_str().unwrap());
    let missing = format!("{}/", dir.path().join("missing").to_str().unwrap());
    for out in [missing.as_str(), &format!("{there}/"), there] {
        for args in [vec!["thumbnail", d, out], vec!["convert", d, out], vec!["run", "--cmd", "file.new", "--export", out]] {
            let run = cli(&args);
            let err = String::from_utf8_lossy(&run.stderr).into_owned();
            assert!(!run.status.success(), "{args:?}");
            assert!(err.contains(&format!("{out}: {}", vectorcraft_engine::cmd::fileio::NAMES_A_FOLDER)), "{args:?}: {err}");
            let mut names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
            names.sort();
            assert_eq!(names, ["drawing.vectorcraft", "there"], "{args:?}");
            assert_eq!(std::fs::read_dir(there).unwrap().count(), 0, "{args:?}");
        }
    }
}

/// Runs `thumbnail` in `dir` with OUT another name of the drawing `input`, which has to stay as it is.
fn refuses_to_replace(dir: &Path, input: &str, output: &str) {
    let saved = std::fs::read(dir.join(input)).unwrap();
    let names = || {
        let mut names: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        names
    };
    let before = names();
    let run = Command::new(crate::bin()).current_dir(dir).args(["thumbnail", input, output]).output().unwrap();
    assert_eq!(std::fs::read(dir.join(input)).unwrap(), saved, "{input} to {output} changed the drawing");
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(!run.status.success(), "{input} to {output}");
    assert!(err.contains(output) && err.contains("same file"), "{input} to {output}: {err}");
    assert_eq!(names(), before, "{input} to {output}");
}

/// OUT that is IN is refused and the drawing stays as it is, whether its embedded preview or a
/// rendering would be written, and however OUT names it.
#[test]
fn thumbnail_never_replaces_the_drawing_it_reads() {
    let dir = tmp();
    let at = dir.path();
    std::fs::create_dir(at.join("folder")).unwrap();
    for name in ["drawing.vectorcraft", "drawing.svg"] {
        let path = document(at, name, 200, 100);
        refuses_to_replace(at, name, name);
        refuses_to_replace(at, name, path.to_str().unwrap());
        refuses_to_replace(at, path.to_str().unwrap(), &format!("./folder/../{name}"));
        let hard = format!("hard-{name}.png");
        std::fs::hard_link(&path, at.join(&hard)).unwrap();
        refuses_to_replace(at, name, &hard);
        #[cfg(unix)]
        {
            let link = format!("link-{name}.png");
            std::os::unix::fs::symlink(&path, at.join(&link)).unwrap();
            refuses_to_replace(at, name, &link);
            refuses_to_replace(at, &link, name);
        }
        // Another letter case names the drawing only where the file system ignores case.
        let upper = name.to_uppercase();
        if at.join(&upper).exists() {
            refuses_to_replace(at, name, &upper);
        }
    }
}

/// A thumbnail that is already there is replaced, also when it has the drawing's file name in
/// another folder.
#[test]
fn thumbnail_replaces_an_earlier_thumbnail() {
    let dir = tmp();
    let doc = document(dir.path(), "drawing.vectorcraft", 200, 100);
    let saved = std::fs::read(&doc).unwrap();
    std::fs::create_dir(dir.path().join("cache")).unwrap();
    for out in [dir.path().join("drawing.png"), dir.path().join("cache/drawing.vectorcraft")] {
        std::fs::write(&out, b"an earlier thumbnail").unwrap();
        let run = cli(&["thumbnail", "--size", "64", doc.to_str().unwrap(), out.to_str().unwrap()]);
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        assert_eq!(png_size(&std::fs::read(&out).unwrap()), (64, 32), "{out:?}");
        assert_eq!(std::fs::read(&doc).unwrap(), saved, "{out:?}");
    }
}

/// A file that isn't a document, a damaged one, one larger than the CLI opens, a missing one and
/// an empty document get an error and no PNG, so the file manager shows the file's icon.
#[test]
fn thumbnail_writes_nothing_for_files_it_cannot_read() {
    let dir = tmp();
    let text = dir.path().join("notes.vectorcraft");
    std::fs::write(&text, b"not a document").unwrap();
    let saved = std::fs::read(document(dir.path(), "whole.vectorcraft", 100, 100)).unwrap();
    let damaged = dir.path().join("damaged.vectorcraft");
    std::fs::write(&damaged, &saved[..saved.len() / 2]).unwrap();
    // Sparse where the file system allows it: its size is checked before anything is read.
    let large = dir.path().join("large.vectorcraft");
    std::fs::File::create(&large).unwrap().set_len((256 << 20) + 1).unwrap();
    let missing = dir.path().join("missing.vectorcraft");
    let empty = save(dir.path(), "empty.vectorcraft", 100, 100, &[]);
    for (input, says) in
        [(&text, None), (&damaged, None), (&large, Some("larger than 256 MiB")), (&missing, None), (&empty, Some("the document shows nothing"))]
    {
        let out = dir.path().join("unreadable.png");
        let run = cli(&["thumbnail", input.to_str().unwrap(), out.to_str().unwrap()]);
        assert!(!run.status.success(), "{input:?}");
        let err = String::from_utf8_lossy(&run.stderr);
        assert!(err.contains(input.to_str().unwrap()), "{input:?}: {err}");
        assert!(says.is_none_or(|s| err.contains(s)), "{input:?}: {err}");
        assert!(!out.exists(), "{input:?} wrote a PNG");
    }
}
