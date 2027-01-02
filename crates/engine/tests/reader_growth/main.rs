//! The time and memory a file reader takes grow in proportion to the file.
//!
//! `cases.rs` lists files made of repeated parts for the readers. `cargo xtask reader-growth`
//! (`xtask/src/reader_growth.rs`) reads each of them at several sizes in release mode, with the
//! ignored test `row` in a process of its own for each read, and compares the times and the memory.
//!
//! A time says nothing in a test run beside others, so the test here compares only what doesn't
//! depend on the machine: the bytes each reader allocates for a file and for one four times as
//! large, once it has read all of both. The memory a native export to a file holds is checked here
//! too, where bytes are counted, and so are the objects and memory that every writer takes for art that
//! multiplies (`writers.rs`).
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/affinity_docs.rs"]
mod affinity_docs;
mod cases;
mod counting;
mod files;
mod pictures;
mod presets;
#[path = "../../../affinity/tests/support/text_fixture.rs"]
mod text_fixture;
mod word;
mod writers;

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cases::{Case, Output, Reader, SVG_FILTERS};
use counting::Counts;
use craft_geom::Affine;
use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::Justify;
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
    let few = read_few(case);
    let reader = case.reader.prepare(bytes);
    // The time limit of the read counts from this line.
    println!("reader-growth-ready");
    let r = measure(file_bytes, reader);
    let error = not_read(parts, r.output.map(|o| o.size()), few);
    let line = json!({"ms": r.ms, "bytes": r.file_bytes, "peak": r.peak, "total": r.total, "error": error});
    println!("reader-growth-row {line}");
}

/// The part counts used to estimate how much each part adds to the output. No case compares files of
/// these counts. Both are even: an SVG repeats a list of an odd number of dashes.
const FEW: [usize; 2] = [2, 6];

/// Warms up the reader and records the output sizes for [`FEW`].
fn read_few(case: &Case) -> Result<[usize; 2], String> {
    let mut sizes = [0; 2];
    for (size, parts) in sizes.iter_mut().zip(FEW) {
        let output = read(case, parts).output.map_err(|e| format!("baseline read with {parts} parts failed: {e}"))?;
        *size = output.size();
    }
    Ok(sizes)
}

/// Reports read errors and outputs below half the size estimated from `few`.
/// A measured read error takes priority over a baseline error.
/// The estimate applies to files with more parts than either baseline file. There is none for a
/// command that returns only a count: each part then adds less than one byte.
fn not_read(parts: usize, output: Result<usize, String>, few: Result<[usize; 2], String>) -> Option<String> {
    let (size, few) = match (output, few) {
        (Err(e), _) | (_, Err(e)) => return Some(e),
        (Ok(size), Ok(few)) => (size, few),
    };
    let (added, added_parts) = (few[1].saturating_sub(few[0]), FEW[1] - FEW[0]);
    let expected = few[0] + parts.saturating_sub(FEW[0]) * added / added_parts;
    (parts > FEW[1] && added >= added_parts && size < expected.div_ceil(2))
        .then(|| format!("parts of the file were left out: it gave a size of {size}, not about {expected}"))
}

#[test]
fn a_file_that_gives_less_than_its_parts_is_not_read() {
    let _one = measuring();
    let open = |parts: usize| Reader::Open("a.svg").prepare(files::svg_paths(parts))().map(|o| o.size());
    let few = FEW.map(|parts| open(parts).unwrap());
    assert_eq!(not_read(500, open(500), Ok(few)), None);
    let left_out = not_read(500, open(200), Ok(few)).unwrap();
    assert!(left_out.starts_with("parts of the file were left out: it gave "), "{left_out}");
    assert_eq!(not_read(500, Err("not a drawing".into()), Ok(few)).as_deref(), Some("not a drawing"));
    // A count, whose length changes by a digit.
    assert_eq!(not_read(128_000, Ok(105), Ok([100, 101])), None);
}

/// A document without a picture, and a picture whose pixels are damaged, give no pixels to measure.
#[test]
fn a_file_without_pixels_to_decode_counts_as_refused() {
    let _one = measuring();
    let pixels = |name: &'static str, file: Vec<u8>| Reader::Pixels(name).prepare(file)().map(|o| o.size());
    assert_eq!(pixels("a.png", pictures::png_rows(4)), Ok(256 * 4 * 4));
    assert_eq!(pixels("a.svg", files::svg_paths(3)), Err("the document has no picture".into()));
    let mut damaged = pictures::png_rows(4);
    // The compressed pixels start 8 bytes after the header chunk, which ends at byte 33.
    damaged[41..61].fill(0xff);
    assert_eq!(pixels("a.png", damaged), Err("the picture's pixels weren't decoded".into()));
}

#[test]
fn a_failed_baseline_read_fails_the_case() {
    let _one = measuring();
    let case = Case {
        name: "svg: unreadable baseline",
        reader: Reader::Open("a.svg"),
        file: |parts| if parts == FEW[1] { Vec::new() } else { files::svg_paths(parts) },
        start: 7,
        most: 28,
        memory: 1_000,
        limit: None,
    };
    let error = read(&case, FEW[1]).output.err().unwrap();
    let baseline = format!("baseline read with {} parts failed: {error}", FEW[1]);
    assert_eq!(problem(&case).as_deref(), Some(baseline.as_str()));
    let output = read(&case, case.start).output.map(|o| o.size());
    assert_eq!(not_read(case.start, output, read_few(&case)), Some(baseline));
    assert_eq!(not_read(case.start, Err("not a drawing".into()), read_few(&case)).as_deref(), Some("not a drawing"));
}

/// How many times as large `large` is as `small`, each less `once`: what a file of one part takes.
fn growth(once: usize, small: usize, large: usize) -> f64 {
    large.saturating_sub(once) as f64 / small.saturating_sub(once).max(1) as f64
}

/// Reads `case` at its smallest size and at four times that: why it fails, if it does. Both files
/// must be read whole, the larger one must give more and may ask for at most 8 times the bytes (in
/// proportion is 4, a square 16), and it may hold at once what the case allows.
fn problem(case: &Case) -> Option<String> {
    let few = match read_few(case) {
        Ok(few) => few,
        Err(e) => return Some(e),
    };
    let (small_parts, large_parts) = (case.start, case.start * 4);
    let (one, small, large) = (read(case, 1), read(case, small_parts), read(case, large_parts));
    let (less, more) = match (&one.output, &small.output, &large.output) {
        (Ok(_), Ok(a), Ok(b)) => (a.size(), b.size()),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => return Some(format!("not read: {e}")),
    };
    if let Some(why) = not_read(small_parts, Ok(less), Ok(few)).or_else(|| not_read(large_parts, Ok(more), Ok(few))) {
        return Some(format!("not read: {why}"));
    }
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
    // The program of the second one runs, with an operator of its own that the layers can't be read with.
    assert_eq!(open(files::legacy_ai_run(3)), None);
    let program = String::from_utf8(files::legacy_ai_run(3)).unwrap();
    let program = program.replace("%%EndProlog\n", "/frobnicate {} def\n%%EndProlog\n").replace("\nLB\n", "\nfrobnicate\nLB\n");
    for page in [files::pdf_paths(3), program.into_bytes()] {
        let refused = open(page).unwrap();
        assert!(refused.starts_with("a.ai opened from another part of the file"), "{refused}");
    }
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

/// A reader that stops partway keeps what it has read, and the time that took says nothing about the
/// parts it left.
#[test]
fn a_file_that_opens_in_part_counts_as_refused() {
    let _one = measuring();
    let files: [(&str, Vec<u8>); 3] = [("a.pict", files::pict_rects(30)), ("a.emf", files::emf_rects(30)), ("a.wmf", files::wmf_rects(30))];
    for (name, mut file) in files {
        assert_eq!(Reader::Open(name).prepare(file.clone())().err(), None);
        file.truncate(file.len() - 20);
        let refused = Reader::Open(name).prepare(file)().err().unwrap();
        assert!(refused.starts_with(&format!("{name} opened in part: ")), "{refused}");
    }
}

/// A font collection of which some faces aren't added isn't read.
#[test]
fn a_font_whose_faces_are_not_all_read_counts_as_refused() {
    let _one = measuring();
    let mut file = pictures::font_faces(3);
    // The last byte of the number of faces.
    file[11] = 4;
    assert_eq!(Reader::Font.prepare(file)().err().as_deref(), Some("3 of 4 faces were added"));
}

/// A legacy `.ai` file opens with the layers and the rectangles of its program, whether the program
/// runs to its end or not.
#[test]
fn the_legacy_ai_files_open_with_all_their_layers_and_paths() {
    let _one = measuring();
    let layers = |file: Vec<u8>| {
        let Ok(Output::Document(doc)) = Reader::Open("a.ai").prepare(file)() else { panic!("not read") };
        let layer = |l: &std::sync::Arc<Node>| (l.name.clone().unwrap_or_default(), l.children().map_or(0, Vec::len));
        doc.layers.iter().map(layer).collect::<Vec<_>>()
    };
    let named: Vec<(String, usize)> = (0..30).map(|i| (format!("Layer {i}"), 1)).collect();
    assert_eq!(layers(files::legacy_ai_layers(30)), named);
    assert_eq!(layers(files::legacy_ai_paths(300)), [("Art".to_string(), 300)]);
    assert_eq!(layers(files::legacy_ai_run(300)), [("Art".to_string(), 300)]);
    assert_eq!(layers(files::legacy_ai_written(300)), [("Layer 1".to_string(), 300)]);
}

/// The text of the `.doc` cases is placed with the size of each part, over several pages of
/// properties and to the last one, and with the alignment of each paragraph.
#[test]
fn the_word_documents_of_many_parts_are_read_to_the_last_one() {
    let _one = measuring();
    set_up();
    let place = Reader::Command("file.place", r#"{"name": "a.doc"}"#);
    let read = |file: Vec<u8>| {
        let Ok(Output::Result(s, _)) = place.prepare(file)() else { panic!("not read") };
        let (mut sizes, mut aligned) = (vec![], vec![]);
        s.doc().unwrap().doc.walk(|n| {
            let NodeKind::Text(text) = &n.kind else { return };
            for run in &text.runs {
                // Each part has one "w".
                sizes.extend(run.text.matches('w').map(|_| run.style.size));
            }
            aligned.extend(text.paragraph_styles().iter().map(|p| p.justify));
        });
        (sizes, aligned)
    };
    let written: Vec<f64> = (0..130).map(|i| word::size(i) as f64).collect();
    let (sizes, aligned) = read(word::paragraphs(130));
    assert_eq!(sizes, written);
    let turns = [Justify::Left, Justify::Center, Justify::Right];
    assert_eq!(aligned, turns.into_iter().cycle().take(130).collect::<Vec<_>>());
    let (sizes, aligned) = read(word::runs(130));
    assert_eq!(sizes, written);
    assert_eq!(aligned, [Justify::Left]);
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

/// The pictures written here byte by byte open at their full size, and their last row or tile has the
/// pixels the file gives it.
#[test]
fn the_pictures_of_many_parts_open_with_all_of_them() {
    let _one = measuring();
    set_up();
    let opened = |name: &'static str, file: Vec<u8>| {
        let Ok(Output::Document(doc)) = Reader::Open(name).prepare(file)() else { panic!("{name} is not read") };
        let (w, h, pixels) = doc.images.values().next().unwrap().rgba().unwrap();
        ((w, h), pixels.as_chunks::<4>().0.to_vec())
    };
    let written = pictures::noise(256 * 300 * 3);
    let last_row = written.as_chunks::<768>().0[299];

    let (size, pixels) = opened("a.pcx", pictures::pcx_rows(300));
    let planes: Vec<[u8; 4]> = (0..256).map(|x| [last_row[x], last_row[256 + x], last_row[512 + x], 255]).collect();
    assert_eq!((size, &pixels[299 * 256..]), ((256, 300), &planes[..]));

    let (size, pixels) = opened("a.pxr", pictures::pxr_rows(300));
    let rgb: Vec<[u8; 4]> = last_row.as_chunks::<3>().0.iter().map(|[r, g, b]| [*r, *g, *b, 255]).collect();
    assert_eq!((size, &pixels[299 * 256..]), ((256, 300), &rgb[..]));

    // A row of the wide picture has a color for each of its runs. This one has more than 32 MiB of
    // samples, so it is stored a band of rows at a time.
    const ROWS: usize = 1400;
    let row = pictures::WIDE / pictures::RUN;
    let colors = pictures::noise(row * ROWS * 3);
    let last: Vec<[u8; 4]> = colors.as_chunks::<3>().0[row * (ROWS - 1)..].iter().flat_map(|[b, g, r]| [[*r, *g, *b, 255]; pictures::RUN]).collect();
    let (size, pixels) = opened("a.tga", pictures::tga_wide_rows(ROWS));
    assert_eq!((size, &pixels[(ROWS - 1) * pictures::WIDE..]), ((pictures::WIDE as u32, ROWS as u32), &last[..]));

    let (size, pixels) = opened("a.pcraft", pictures::pcraft_tiles(3));
    assert_eq!((size, pixels.last()), ((256, 768), Some(&[128; 4])));

    // The 64 × 64 pixels at the right end of the bottom row of tiles.
    let last_tile = |(w, h): (u32, u32), pixels: &[[u8; 4]]| {
        let (w, h) = (w as usize, h as usize);
        (h - 64..h).flat_map(|y| pixels[(y + 1) * w - 64..(y + 1) * w].to_vec()).collect::<Vec<_>>()
    };
    // The bytes of each of these tiles decode to many grays.
    let (size, pixels) = opened("a.j2k", pictures::jp2_tiles(3));
    let tile = last_tile(size, &pixels);
    assert_eq!((size, tile.iter().any(|p| *p != tile[0])), ((256, 192), true));

    // The tile centers show red at the start and green at the end.
    type MakeFile = fn(usize) -> Vec<u8>;
    let grids: [(&str, bool, MakeFile); 2] =
        [("a.heic", cfg!(feature = "heif"), pictures::heif_tiles), ("a.avif", cfg!(feature = "avif"), pictures::avif_tiles)];
    let close = |got: [u8; 4], want: [u8; 4]| got.into_iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 8);
    for (name, _, file) in grids.into_iter().filter(|(_, decodes, _)| *decodes) {
        for rows in [1, 3] {
            let (size, pixels) = opened(name, file(rows));
            assert_eq!(size, (512, rows as u32 * 64), "{name}, {rows} rows");
            let (w, h) = (size.0 as usize, size.1 as usize);
            let first = pixels[32 * w + 32];
            let last = pixels[(h - 32) * w + w - 32];
            assert!(close(first, [255, 0, 0, 255]), "{name}, {rows} rows: first tile pixel {first:?}");
            assert!(close(last, [0, 255, 0, 255]), "{name}, {rows} rows: last tile pixel {last:?}");
        }
    }
}

/// Each face of the collection is added under its own style.
#[test]
fn the_font_of_many_faces_is_read_to_its_last_one() {
    let _one = measuring();
    let Ok(Output::Faces(added, fonts)) = Reader::Font.prepare(pictures::font_faces(20))() else { panic!("not read") };
    assert_eq!(added, 20);
    let mut styles = fonts.styles(pictures::FACES);
    styles.sort();
    let mut written: Vec<String> = (0..20).map(pictures::face_style).collect();
    written.sort();
    assert_eq!(styles, written);
}

/// Exporting a native file to a path writes the document's images into it as they are held, without
/// a copy of the file in memory.
#[test]
fn a_native_export_to_a_file_holds_no_copy_of_it() {
    const IMAGE: usize = 32 << 20;
    let _one = measuring();
    set_up();
    let mut png = pictures::png_rows(1);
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

/// The check of the options that an app command passes on to an export copies none of the values, whether the export takes
/// them or not.
#[test]
fn the_check_of_passed_export_options_copies_no_values() {
    const SIZE: usize = 4 << 20;
    const DOC: &str = "{path?, …options as document.exportPdf}";
    let _one = measuring();
    let check = |params: &serde_json::Value| vectorcraft_engine::cmd::params::check_passed_options(DOC, params).map_err(|error| error.to_string());
    for (key, refused) in [("path", false), ("dataBase64", true)] {
        // What the process makes once isn't part of the check.
        assert_eq!(check(&json!({key: "a"})).is_err(), refused, "{key}");
        let params = json!({key: "a".repeat(SIZE)});
        let checked = measure(SIZE, || check(&params));
        assert_eq!(checked.output.is_err(), refused, "{key}: {:?}", checked.output);
        let error = checked.output.err().unwrap_or_default();
        assert_eq!(error.contains("unknown parameter `dataBase64`"), refused, "{key}: {error}");
        assert!(checked.total < SIZE / 2, "{key}: {} bytes asked for", checked.total);
    }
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
    let samples = pictures::noise(SIDE as usize * SIDE as usize * 3);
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
