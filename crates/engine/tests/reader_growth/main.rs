//! The time and memory a file reader takes grow in proportion to the file.
//!
//! `cases.rs` lists files made of repeated parts for the readers. `cargo xtask reader-growth`
//! (`xtask/src/reader_growth.rs`) reads each of them at several sizes in release mode, with the
//! ignored test `row` in a process of its own for each read, and compares the times and the memory.
//!
//! A time says nothing in a test run beside others, so the test here compares only what doesn't
//! depend on the machine: the bytes each reader allocates for a file and for one four times as
//! large. The memory a native export to a file holds is checked here too, where bytes are counted.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/affinity_docs.rs"]
mod affinity_docs;
mod cases;
mod counting;
mod files;
#[path = "../../../affinity/tests/support/text_fixture.rs"]
mod text_fixture;

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cases::{Case, Output, Reader, SVG_FILTERS};
use counting::Counts;
use craft_geom::Affine;
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind};

/// The time the process has spent on the processor, all its threads together. Other programs that
/// keep the machine busy hardly change it, unlike the time on the clock.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn processor_time() -> Duration {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::ProcessCPUTime);
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

/// The time on the clock, where the process's own isn't asked for.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn processor_time() -> Duration {
    static START: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed()
}

/// The counts are the process's: one test measures at a time.
static MEASURING: Mutex<()> = Mutex::new(());

/// Waits until no other test measures. One that failed before doesn't fail this one too.
fn measuring() -> MutexGuard<'static, ()> {
    MEASURING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What one read took.
struct Read<T = Output> {
    output: Result<T, String>,
    file_bytes: usize,
    /// The time on the processor ([`processor_time`]).
    ms: f64,
    /// The most bytes held at once, less those held before the read (the file's own among them).
    peak: usize,
    /// All the bytes asked for in successful requests.
    total: usize,
}

/// Runs `read` of a file of `file_bytes`.
fn measure<T>(file_bytes: usize, read: impl FnOnce() -> Result<T, String>) -> Read<T> {
    let counts = Counts::start();
    let start = processor_time();
    let output = read();
    let ms = (processor_time() - start).as_secs_f64() * 1000.0;
    Read { output, file_bytes, ms, peak: counts.peak(), total: counts.total() }
}

/// Reads the file of `case` with `parts` parts.
fn read(case: &Case, parts: usize) -> Read {
    let bytes = (case.file)(parts);
    measure(bytes.len(), case.reader.prepare(bytes))
}

/// Uses only the fonts the program holds, so a machine's own fonts change nothing, and reads DWG
/// files in this process, whose memory is counted.
fn set_up() {
    vectorcraft_text::FontDb::global().set_system_fallback(false);
    vectorcraft_engine::dwg::allow_in_process();
}

#[test]
#[ignore = "cargo xtask reader-growth runs it for the list of cases and once for each read"]
fn row() {
    // test-lint: allow env-gate-unset cargo xtask reader-growth sets it for each read it starts
    let Ok(name) = std::env::var("VECTORCRAFT_READER_GROWTH_CASE") else {
        let cases = cases::available().map(|c| json!({"name": c.name, "start": c.start, "most": c.most, "memory": c.memory, "limit": c.limit}));
        println!("reader-growth-row {}", cases.collect::<serde_json::Value>());
        return;
    };
    // test-lint: allow env-gate-unset cargo xtask reader-growth sets it for each read it starts
    let parts = std::env::var("VECTORCRAFT_READER_GROWTH_PARTS").unwrap().parse().unwrap();
    // test-lint: allow env-gate-unset cargo xtask reader-growth sets it for each read it starts
    let most: usize = std::env::var("VECTORCRAFT_READER_GROWTH_MOST_BYTES").unwrap().parse().unwrap();
    let case = cases::available().find(|c| c.name == name).unwrap();
    set_up();
    let bytes = (case.file)(parts);
    let file_bytes = bytes.len();
    if file_bytes > most {
        println!("reader-growth-row {}", json!({"tooLarge": file_bytes}));
        return;
    }
    // What the process makes once (tables, fonts, the thread pool) isn't part of a read. No size
    // compared has two parts, so nothing kept from this file serves the next one.
    drop(read(case, 2));
    let reader = case.reader.prepare(bytes);
    // The time limit of the read counts from this line.
    println!("reader-growth-ready");
    let r = measure(file_bytes, reader);
    let line = json!({"ms": r.ms, "bytes": r.file_bytes, "peak": r.peak, "total": r.total, "error": r.output.err()});
    println!("reader-growth-row {line}");
}

/// How many times as large `large` is as `small`, each less `once`: what a file of one part takes.
fn growth(once: usize, small: usize, large: usize) -> f64 {
    large.saturating_sub(once) as f64 / small.saturating_sub(once).max(1) as f64
}

/// Reads `case` at its smallest size and at four times that: why it fails, if it does. The larger
/// file must give more, or its parts weren't read, may ask for at most 8 times the bytes (in
/// proportion is 4, a square 16), and may hold at once what the case allows.
fn problem(case: &Case) -> Option<String> {
    // What the process makes once isn't part of a read.
    drop(read(case, 2));
    let (one, small, large) = (read(case, 1), read(case, case.start), read(case, case.start * 4));
    let (less, more) = match (&one.output, &small.output, &large.output) {
        (Ok(_), Ok(a), Ok(b)) => (a.size(), b.size()),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return Some(format!("not read: {e}")),
    };
    if more <= less {
        return Some(format!("the smaller file gave {less} bytes and the larger one {more}"));
    }
    let total = growth(one.total, small.total, large.total);
    let held = large.peak.saturating_sub(one.peak) as f64 / large.file_bytes as f64;
    (total > 8.0 || held > case.memory as f64)
        .then(|| format!("four times the file asked for {total:.1} times the memory; {held:.1} bytes were held for each byte of the file"))
}

#[test]
fn readers_allocate_in_proportion_to_the_file() {
    let _one = measuring();
    set_up();
    let failed: Vec<String> = cases::available().filter_map(|c| problem(c).map(|why| format!("{}: {why}", c.name))).collect();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A command that takes a file and leaves parts of it out hasn't read them, so its time and memory
/// say nothing about them: it counts as a refusal.
#[test]
fn a_file_whose_parts_a_command_leaves_out_counts_as_refused() {
    let _one = measuring();
    // A document holds 64 SVG filters.
    let import = |filters: usize| SVG_FILTERS.prepare(files::svg_filters(filters))().err();
    assert_eq!(import(64), None);
    assert_eq!(import(65).as_deref(), Some("svgFilter.import left parts of the file out"));
}

/// A file that opens as its PDF page says nothing about the reader of its editing data.
#[test]
fn an_ai_file_that_opens_as_its_page_counts_as_refused() {
    let _one = measuring();
    let open = |file: Vec<u8>| Reader::Open("a.ai").prepare(file)().err();
    assert_eq!(open(files::ai_paths(3)), None);
    let refused = open(files::pdf_paths(3)).unwrap();
    assert!(refused.starts_with("a.ai opened from another part of the file"), "{refused}");
}

/// A PSD file that opens as its merged image says nothing about the reader of its layers.
#[test]
fn a_psd_file_that_opens_as_its_merged_image_counts_as_refused() {
    let _one = measuring();
    let open = |file: Vec<u8>| Reader::Open("a.psd").prepare(file)().err();
    assert_eq!(open(files::psd_layers(3)), None);
    let flat = vectorcraft_engine::cmd::fileio::encode(&files::layered(3), "psd", &json!({"layers": false})).unwrap();
    let refused = open(flat).unwrap();
    assert!(refused.starts_with("a.psd opened from another part of the file"), "{refused}");
}

/// The rectangles of the style rule case alone make its document grow, so this checks that they open
/// with the colors of the last rules: the style sheet is read to its end.
#[test]
fn the_svg_of_many_style_rules_opens_with_the_last_of_them() {
    let _one = measuring();
    let Ok(Output::Document(doc)) = Reader::Open("a.svg").prepare(files::svg_style_rules(2000))() else { panic!("not read") };
    let mut fills = vec![];
    doc.walk(|n| {
        if let Paint::Solid { color, .. } = n.appearance.fill_paint() {
            fills.push(color.to_hex());
        }
    });
    let last: Vec<String> = (0..files::STYLED_RECTS).map(|i| Color::rgb8(0, 7, (0xcf - i) as u8).to_hex()).collect();
    assert_eq!(fills, last);
}

/// The one stroke of the long style case opens with all its dashes and gaps in their order, each as
/// long against the first as in the file.
#[test]
fn the_svg_of_one_long_style_opens_with_all_of_it() {
    let _one = measuring();
    let Ok(Output::Document(doc)) = Reader::Open("a.svg").prepare(files::svg_long_style(2000))() else { panic!("not read") };
    let mut dashes = vec![];
    doc.walk(|n| dashes.extend(n.appearance.stroke().and_then(|s| s.dash.clone()).map(|d| d.pattern)));
    let [pattern] = &dashes[..] else { panic!("{} dashed strokes", dashes.len()) };
    let lengths: Vec<f64> = pattern.iter().map(|v| (v / pattern[0] * 1000.0).round() / 1000.0).collect();
    let written: Vec<f64> = (0..2000).map(|i| f64::from(i % 9 + 1)).collect();
    assert_eq!(lengths, written);
}

/// The rectangles of the gradient case alone make its document grow, so this checks that each of them
/// opens with its gradient, in a file as large as the larger one compared here.
#[test]
fn the_svg_of_many_gradients_opens_with_all_of_them() {
    let _one = measuring();
    let Ok(Output::Document(doc)) = Reader::Open("a.svg").prepare(files::svg_gradients(2000))() else { panic!("not read") };
    let mut fills = 0;
    doc.walk(|n| fills += usize::from(matches!(n.appearance.fill_paint(), Paint::Gradient(_))));
    assert_eq!(fills, 2000);
}

/// Exporting a native file to a path writes the document's images into it as they are held, without
/// a copy of the file in memory.
#[test]
fn a_native_export_to_a_file_holds_no_copy_of_it() {
    const IMAGE: usize = 32 << 20;
    let _one = measuring();
    set_up();
    let mut png = files::png_rows(1);
    // Bytes after a PNG's end are left alone, and are saved with it.
    png.resize(IMAGE, 0);
    let mut doc = Document::new(100.0, 100.0);
    doc.images.insert("large".into(), ImageBlob::png(png));
    let (layer, id) = (doc.default_layer().unwrap(), doc.alloc_id());
    let xf = Affine::IDENTITY;
    let picture = ImageObject { key: "large".into(), width: 256, height: 1, xf, link: None, placement: Default::default(), pixels: None };
    doc.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(picture)))).unwrap();
    let mut s = vectorcraft_engine::Session::new();
    s.add_document(doc, None);
    s.execute("select.all", &json!({})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("native-export-memory");
    for (command, name) in
        [("document.export", "all.vectorcraft"), ("document.export", "all.vctemplate"), ("document.exportSelection", "selection.vectorcraft")]
    {
        let path = dir.join(name);
        let params = json!({"path": path, "preview": false, "pdfCompatible": false});
        let r = measure(IMAGE, || s.execute(command, &params).map_err(|e| e.to_string()));
        let reply = r.output.unwrap();
        assert!(r.peak < IMAGE, "{command} to {name} held {} bytes more", r.peak);
        let written = std::fs::read(&path).unwrap();
        assert_eq!(reply["bytes"], json!(written.len()), "{command} to {name}");
        let read = vectorcraft_format::load(&written).unwrap();
        assert!(read.images.values().any(|b| b.bytes.len() == IMAGE), "{command} to {name} left the image out");
        assert_eq!(read.template, name.ends_with(".vctemplate"), "{name}");
    }
    // A frontend that writes the selection's file itself holds no copy either.
    let path = dir.join("streamed.vectorcraft");
    let params = json!({"format": "vectorcraft", "preview": false, "pdfCompatible": false});
    let r = measure(IMAGE, || s.export_native_selection(&params, || std::fs::File::create(&path)).map_err(|e| e.to_string()));
    let (reply, writer) = r.output.unwrap();
    assert!(writer.is_some(), "{reply}");
    assert!(reply.get("dataBase64").is_none() && reply["format"] == "vectorcraft", "{reply}");
    assert!(r.peak < IMAGE, "the streamed selection held {} bytes more", r.peak);
    let written = std::fs::read(&path).unwrap();
    assert_eq!(reply["bytes"], json!(written.len()));
    let read = vectorcraft_format::load(&written).unwrap();
    assert!(read.images.values().any(|b| b.bytes.len() == IMAGE), "the streamed selection left the image out");
    // Nor does one that knows the file and gives a writer for it.
    let path = dir.join("known.vectorcraft").to_string_lossy().into_owned();
    let r = measure(IMAGE, || {
        let (_, selection) = s.prepare_native_selection(&params).map_err(|e| e.to_string())?;
        let selection = selection.ok_or("the native selection is not prepared")?;
        selection.write_with(&path, &mut |p, fill| vectorcraft_engine::cmd::fileio::write_file_with(p, fill), &|| Ok(())).map_err(|e| e.to_string())
    });
    let reply = r.output.unwrap();
    assert!(r.peak < IMAGE, "the selection written to a known file held {} bytes more", r.peak);
    let known = std::fs::read(&path).unwrap();
    assert_eq!(reply["bytes"], json!(known.len()), "{reply}");
    let read = vectorcraft_format::load(&known).unwrap();
    assert!(read.images.values().any(|b| b.bytes.len() == IMAGE), "the selection written to a known file left the image out");
}

/// While one large image opens, its samples and the PNG the document keeps are held once each: a TIFF
/// takes less than three times its samples beside the file, and a PDF, whose reader may keep a copy of
/// the file, less than one time more. The image is past the 64 MiB the PDF reader keeps decoded.
#[test]
fn one_large_image_opens_without_a_second_copy_of_its_png() {
    type MakeFile = fn(u32, &[u8]) -> Vec<u8>;
    const SIDE: u32 = 5000;
    let _one = measuring();
    set_up();
    let samples = files::noise(SIDE);
    let files: [(&str, MakeFile, f64); 2] = [("a.tif", files::tiff_image, 3.0), ("a.pdf", files::pdf_image, 3.75)];
    for (name, file, most) in files {
        // What the process makes once isn't part of a read.
        Reader::Open(name).prepare(file(8, &samples[..8 * 8 * 3]))().map(drop).unwrap();
        let bytes = file(SIDE, &samples);
        let read = measure(bytes.len(), Reader::Open(name).prepare(bytes));
        let Ok(Output::Document(doc)) = read.output else { panic!("{name}: not read") };
        let sizes: Vec<_> = doc.images.values().map(|image| vectorcraft_doc::header_size(&image.bytes)).collect();
        assert_eq!(sizes, [Some((SIDE, SIDE))], "{name}");
        let held = read.peak as f64 / samples.len() as f64;
        assert!(held < most, "{name}: {held:.2} times the samples");
        let png = &doc.images.values().next().unwrap().bytes;
        let rgb = image::load_from_memory_with_format(png, image::ImageFormat::Png).unwrap().into_rgb8();
        assert!(rgb.as_raw() == &samples, "{name}: RGB pixels differ");
    }
}

/// The same for the pattern case: each rectangle opens with a pattern of its own.
#[test]
fn the_svg_of_many_patterns_opens_with_all_of_them() {
    let _one = measuring();
    let Ok(Output::Document(doc)) = Reader::Open("a.svg").prepare(files::svg_patterns(2000))() else { panic!("not read") };
    let mut fills = vec![];
    doc.walk(|n| {
        if let Paint::Pattern { pattern, .. } = n.appearance.fill_paint() {
            fills.push(pattern);
        }
    });
    let ids: Vec<String> = (0..2000).map(|i| format!("p{i}")).collect();
    assert_eq!(fills, ids);
    let made: Vec<&str> = doc.patterns.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(made, ids);
}

/// The counts show a reader that copies all it has read for each part.
#[test]
fn copying_what_was_read_for_each_part_shows_as_a_square() {
    let _one = measuring();
    let copying = |parts: usize| {
        let r = measure(parts, || {
            let copied = (0..parts).fold(Vec::new(), |held, i| [&held[..], &[i as u8; 16]].concat());
            Ok(copied)
        });
        r.total
    };
    let grew = growth(0, copying(500), copying(2000));
    assert!(grew > 15.0, "{grew}");
}
