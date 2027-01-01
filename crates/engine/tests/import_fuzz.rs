//! Untrusted files never crash the app: garbage, truncated, mutated and hostile SVG, PDF, DXF and HP-GL input,
//! mutated raster images (Photoshop documents and JPEG XL images among them) placed with File → Place, Photoshop documents' slices (damaged or cut short) opened and placed, and swatch (`.vcswatches`, `.gpl`, `.ase`), graphic style (`.vcstyles`), flattener preset
//! (`.vcflattener`) and export preset (`.vcexportpresets`) libraries, shortcut sets and action sets other apps save as text (`.kys`, `.aia`), and native files (compressed, damaged, saved for older versions,
//! also as their embedded preview is read for thumbnails),
//! must load as an error or as a document that then renders and exports, without a panic; nor may
//! bitmaps, PDF and text pasted from other apps, nor EMF and WMF pictures (damaged files, records
//! of every kind with random contents) opened, placed or pasted, nor PICT pictures (damaged files,
//! opcodes with random contents) opened or placed, nor binary CGM files (damaged files, elements
//! with random contents) opened or placed, nor EPS and PostScript files
//! (damaged ones, hostile programs) read by the PostScript interpreter, nor the editing data of
//! Illustrator EPS and `.ai` files (the layers they carry, damaged or hostile), nor the widths a
//! `.ai`'s PDF part gives its fonts' characters (hostile font dictionaries), nor Affinity documents
//! (mutated object streams, archives and indexed PNG previews, hostile image dimensions), nor
//! `.cdr` drawings (mutated and cut short, plain, compressed and packaged, opened and placed),
//! nor `.cmx` files (mutated, cut short and garbage after the header, opened and placed),
//! nor layered raster `.pcraft` documents (mutated and cut short archives and manifests, opened and placed),
//! nor the font files a folder search reads (damaged fonts, collections whose headers give any count of
//! faces), nor scripts written for the reference app checked without running them (garbage,
//! generated script text and mutated scripts).
//!
//! `PROPTEST_CASES=20000 cargo test -p vectorcraft-engine --test import_fuzz` runs a deeper search.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use proptest::prelude::*;
use serde_json::{Value, json};
use vectorcraft_doc::Document;
use vectorcraft_engine::cmd::clipboard;
use vectorcraft_testkit::catch_quiet;
use vectorcraft_testkit::fixtures::rich_session;

/// 64 cases each, unless `PROPTEST_CASES` asks for more.
fn config() -> ProptestConfig {
    let mut c = ProptestConfig { failure_persistence: None, ..ProptestConfig::default() };
    if std::env::var_os("PROPTEST_CASES").is_none() {
        c.cases = 64;
    }
    c
}

// ---------- Affinity previews ----------

/// Original pixels in a synthetic container envelope, not an Affinity document writer.
fn affinity_preview_sample() -> Vec<u8> {
    let im = image::RgbaImage::from_pixel(2, 1, image::Rgba([220, 40, 60, 255]));
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = im.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let mut b = vec![0; 72];
    b[..4].copy_from_slice(vectorcraft_affinity::MAGIC);
    b[4..6].copy_from_slice(&12u16.to_le_bytes());
    b[8..12].copy_from_slice(b"nsrP");
    b[12..16].copy_from_slice(b"#Inf");
    b[24..32].copy_from_slice(&72u64.to_le_bytes());
    b[64..68].copy_from_slice(b"Prot");
    b.extend(b"\xff\xff\xff\xffThmb");
    b.extend(1u32.to_le_bytes());
    b.extend((png.len() as u32 + 13).to_le_bytes());
    b.extend(29u32.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.extend((png.len() as u32).to_le_bytes());
    b.push(1);
    b.extend(png);
    b
}

/// A synthetic native document exercising the reader's paths: curves (with live corners), every
/// parametric shape it knows, a compound, gradients, a stroke, text, a mask and an artboard. Not
/// an Affinity writer: the layout is the one the reader accepts.
fn affinity_native_stream() -> Vec<u8> {
    use vectorcraft_affinity::synth::{self, F, tag};
    let f32s = |v: &[f32]| F::Struct(v.iter().flat_map(|x| x.to_le_bytes()).collect());
    let rec = |x: f64, y: f64, role: u8| {
        let mut r = x.to_le_bytes().to_vec();
        r.extend(y.to_le_bytes());
        r.extend([1, role]);
        r
    };
    let mut id = 100;
    let mut next = || {
        id += 1;
        id
    };
    let colour = |id: u32| F::Def(id, vec![tag(b"RGBA")], vec![(tag(b"_col"), f32s(&[0.2, 0.4, 0.6, 0.8]))]);
    let gradient = |a: u32, b: u32, c: u32, kind: u16| {
        F::Def(
            a,
            vec![tag(b"FDsc")],
            vec![
                (
                    tag(b"FDeF"),
                    F::Def(
                        b,
                        vec![tag(b"FilG")],
                        vec![
                            (tag(b"Type"), F::Enum(kind, 0)),
                            (tag(b"Grad"), F::Obj(tag(b"Grad"), vec![(tag(b"Cols"), F::Shared(vec![colour(c), F::Ref(c)]))])),
                        ],
                    ),
                ),
                (tag(b"FDeX"), F::F64s(vec![10.0, 0.0, 5.0, 0.0, 20.0, 5.0])),
            ],
        )
    };
    let curve = F::Obj(
        tag(b"PCvD"),
        vec![(
            tag(b"Data"),
            F::Pos(vec![
                F::U8(0),
                F::U32(1),
                F::Bool(true),
                F::Records(18, vec![rec(0.0, 0.0, 0), rec(5.0, 0.0, 1), rec(10.0, 5.0, 2), rec(10.0, 10.0, 0), rec(0.0, 10.0, 0), rec(0.0, 0.0, 0)]),
            ]),
        )],
    );
    let mut kids = vec![F::Def(
        next(),
        vec![tag(b"PCrv")],
        vec![(tag(b"Crvs"), curve.clone()), (tag(b"BFFl"), F::Shared(vec![gradient(next(), next(), next(), 0)]))],
    )];
    for (i, class) in [b"ShNR", b"ShpE", b"ShPy", b"ShSt", b"ShSS", b"ShPi", b"ShpT", b"ShTz", b"ShCl"].into_iter().enumerate() {
        let fields = vec![
            (tag(b"Side"), F::U32(6)),
            (tag(b"Smth"), F::Bool(i % 2 == 0)),
            (tag(b"Curv"), F::F32(0.5)),
            (tag(b"CTyp"), F::Raw(vec![0xaa, b'p', b'y', b'T', b'C', 4, 0, 0, 0, 0, 0, 0, 0, 4, 0, 4, 0, 4, 0])),
            (tag(b"ShCR"), f32s(&[0.25, 0.0, 0.0, 0.0])),
            (tag(b"AngE"), F::F32(1.0)),
        ];
        kids.push(F::Def(
            next(),
            vec![tag(b"ShpN")],
            vec![
                (tag(b"Shpe"), F::Def(next(), vec![tag(class)], fields)),
                (tag(b"ShpB"), F::F64s(vec![0.0, 0.0, 40.0 + i as f64, 30.0])),
                (tag(b"Xfrm"), F::F64s(vec![1.0, 0.2, i as f64 * 10.0, 0.0, 1.0, 5.0])),
                (tag(b"BFFl"), F::Shared(vec![gradient(next(), next(), next(), (i % 4) as u16)])),
                (tag(b"AdCh"), F::Shared(vec![F::Def(next(), vec![tag(b"PCrv")], vec![(tag(b"Crvs"), curve.clone())])])),
            ],
        ));
    }
    kids.push(F::Def(
        next(),
        vec![tag(b"Comp")],
        vec![(tag(b"Chld"), F::Shared(vec![F::Def(next(), vec![tag(b"PCrv")], vec![(tag(b"Crvs"), curve.clone()), (tag(b"ComO"), F::Enum(2, 0))])]))],
    ));
    let run = F::Def(
        next(),
        vec![tag(b"GAtt")],
        vec![(tag(b"Doub"), F::Raw(vec![0x8a, b'b', b'u', b'o', b'D', 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x28, 0x40]))],
    );
    let block = F::Def(
        next(),
        vec![tag(b"StBl")],
        vec![
            (tag(b"Glyp"), F::Obj(tag(b"GStr"), vec![(tag(b"Utf8"), F::Str("Hi\u{2029}there\0".into()))])),
            (
                tag(b"GAtt"),
                F::Obj(tag(b"GlAS"), vec![(tag(b"Runs"), F::Objs(tag(b"GlAR"), vec![vec![(tag(b"Indx"), F::I32(9)), (tag(b"Item"), run)]]))]),
            ),
        ],
    );
    kids.push(F::Def(
        next(),
        vec![tag(b"TxtA")],
        vec![
            (tag(b"StSt"), F::Def(next(), vec![tag(b"Stry")], vec![(tag(b"Blok"), F::Shared(vec![block]))])),
            (
                tag(b"TxtH"),
                F::Def(next(), vec![tag(b"ArFr")], vec![(tag(b"FrmB"), F::F64s(vec![0.0, -10.0, 30.0, 0.0])), (tag(b"ArtV"), F::F64(10.0))]),
            ),
        ],
    ));
    let board = F::Def(
        next(),
        vec![tag(b"ShpN")],
        vec![
            (tag(b"ABEn"), F::Bool(true)),
            (tag(b"Shpe"), F::Def(next(), vec![tag(b"ShNR")], vec![])),
            (tag(b"ShpB"), F::F64s(vec![0.0, 0.0, 200.0, 100.0])),
            (tag(b"Chld"), F::Shared(kids)),
        ],
    );
    synth::stream(&[
        (tag(b"UVCn"), F::Obj(tag(b"UVCn"), vec![(tag(b"UPPI"), F::F64(96.0))])),
        (
            tag(b"DocR"),
            F::Def(
                1,
                vec![tag(b"DocN")],
                vec![(tag(b"Chld"), F::Shared(vec![F::Def(2, vec![tag(b"Sprd")], vec![(tag(b"Chld"), F::Shared(vec![board]))])]))],
            ),
        ),
    ])
}

fn affinity_native(stream: &[u8], method: vectorcraft_affinity::synth::Method) -> Vec<u8> {
    vectorcraft_affinity::synth::container(&[("doc.dat", stream, method)], None)
}

#[test]
fn the_native_affinity_sample_reaches_every_reader_path() {
    let bytes = affinity_native(&affinity_native_stream(), vectorcraft_affinity::synth::Method::Zstd);
    let l = vectorcraft_engine::cmd::fileio::load("x.af", &bytes).unwrap();
    assert!(!l.preview_only, "{:?}", l.warnings);
    let kinds = l.doc.layers.iter().flat_map(|l| l.children().into_iter().flatten()).count();
    assert!(kinds > 0);
    let all = format!("{:?}", l.doc.layers);
    for want in ["Path", "Text", "Compound"].iter().take(2) {
        assert!(all.contains(want), "{want} missing");
    }
    assert_eq!(l.doc.artboards.len(), 1);
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn affinity_native_documents_with_mutated_streams_render_and_export(
        cut in 0usize..4096,
        edits in prop::collection::vec((0usize..4096, any::<u8>()), 0..24),
    ) {
        let mut stream = affinity_native_stream();
        let n = stream.len();
        for (at, b) in edits { stream[at % n] = b; }
        stream.truncate(cut.max(16));
        let bytes = affinity_native(&stream, vectorcraft_affinity::synth::Method::Stored);
        survive("Affinity native stream", || vectorcraft_engine::cmd::fileio::load("x.af", &bytes).ok().map(|l| l.doc))?;
    }

    #[test]
    fn affinity_native_containers_with_mutated_bytes_render_and_export(
        edits in prop::collection::vec((0usize..8192, any::<u8>()), 1..16),
        method in 0u8..3,
    ) {
        use vectorcraft_affinity::synth::Method;
        let m = [Method::Stored, Method::Zlib, Method::Zstd][usize::from(method)];
        let mut bytes = affinity_native(&affinity_native_stream(), m);
        let n = bytes.len();
        for (at, b) in edits { bytes[at % n] = b; }
        survive("Affinity native container", || vectorcraft_engine::cmd::fileio::load("x.af", &bytes).ok().map(|l| l.doc))?;
    }

    #[test]
    fn affinity_garbage_never_panics(tail in prop::collection::vec(any::<u8>(), 0..2048)) {
        let mut bytes = vectorcraft_affinity::MAGIC.to_vec();
        bytes.extend(tail);
        survive("Affinity garbage", || vectorcraft_engine::cmd::fileio::load("x.af", &bytes).ok().map(|l| l.doc))?;
    }

    #[test]
    fn affinity_mutated_previews_render_and_export_without_panicking(
        cut in 0usize..400,
        edits in prop::collection::vec((0usize..400, any::<u8>()), 0..16),
    ) {
        let mut bytes = affinity_preview_sample();
        for (at, b) in edits {
            if let Some(byte) = bytes.get_mut(at) { *byte = b; }
        }
        bytes.truncate(cut);
        survive("Affinity preview", || vectorcraft_engine::cmd::fileio::load("x.af", &bytes).ok().map(|l| l.doc))?;
    }

    #[test]
    fn affinity_placement_is_rejected_without_panicking(tail in prop::collection::vec(any::<u8>(), 0..2048)) {
        let mut bytes = vectorcraft_affinity::MAGIC.to_vec();
        bytes.extend(tail);
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
            let p = json!({"name":"renamed.png", "dataBase64":vectorcraft_format::base64_encode(&bytes)});
            for cmd in ["file.place", "file.place.info"] { assert!(no_panic(s.execute(cmd, &p)).is_err()); }
            assert!(no_panic(s.execute("file.place.queue", &json!({"files":[p]}))).is_err());
        });
        prop_assert!(r.is_ok(), "Affinity placement panicked: {:?}", r.err());
    }
}

// ---------- .cdr drawings ----------

proptest! {
    #![proptest_config(config())]

    #[test]
    fn cdr_mutated_drawings_render_and_export(
        version in prop::sample::select(vec![300u16, 400, 500, 600, 700, 800, 900, 1000, 1100, 1200, 1300]),
        compress: bool,
        features: bool,
        cut in 12usize..8192,
        edits in prop::collection::vec((0usize..8192, any::<u8>()), 0..24),
    ) {
        // The feature sample adds a style table, a clipping container and a lens to the shapes.
        let compress = compress && version >= 700;
        let mut bytes =
            if features { craft_cdr::synth::feature_sample(version, compress) } else { craft_cdr::synth::sample(version, compress) };
        let n = bytes.len();
        for (at, b) in edits { bytes[at % n] = b; }
        bytes.truncate(cut);
        survive("CDR drawing", || vectorcraft_engine::cmd::fileio::load("x.cdr", &bytes).ok().map(|l| l.doc))?;
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
            let p = json!({"name":"x.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "CDR drawing placement panicked: {:?}", r.err());
    }

    #[test]
    fn cdr_mutated_packages_render_and_export(
        version in prop::sample::select(vec![1400u16, 1500, 1600, 2000, 2700]),
        cut in prop::option::of(22usize..16384),
        edits in prop::collection::vec((any::<usize>(), 0usize..8192, any::<u8>()), 0..24),
    ) {
        // The members are edited before they are zipped, so that the edits reach the drawing
        // rather than stop at the CRC-32; the archive may then be cut short.
        let mut members = if version < 1600 {
            vec![craft_cdr::synth::Member { name: "content/riffData.cdr".into(), data: craft_cdr::synth::sample(version, true), deflate: false }]
        } else {
            let mut body = vec![craft_cdr::synth::chunk(b"vrsn", version.to_le_bytes().to_vec())];
            body.extend(craft_cdr::synth::sample_content(version));
            craft_cdr::synth::package16_members(version, &body, false, &[])
        };
        for (m, at, b) in edits {
            let k = m % members.len();
            let data = &mut members[k].data;
            if !data.is_empty() {
                let n = data.len();
                data[at % n] = b;
            }
        }
        let mut bytes = craft_cdr::synth::zip(&members, b"");
        if let Some(cut) = cut {
            bytes.truncate(cut);
        }
        survive("CDR package", || vectorcraft_engine::cmd::fileio::load("x.cdr", &bytes).ok().map(|l| l.doc))?;
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
            let p = json!({"name":"x.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "CDR package placement panicked: {:?}", r.err());
    }

    #[test]
    fn cdr_mutated_bitmaps_open_and_place_without_panicking(
        model in 0usize..6,
        alpha: bool,
        cut in 64usize..4096,
        edits in prop::collection::vec((0usize..4096, any::<u8>()), 0..24),
    ) {
        use craft_cdr::synth::{self, Bitmap, V, chunk};
        // Gray, RGB, CMYK, 1-bit, indexed and Lab bitmaps, shown twice, once inside a container.
        let (m, bpp, bytes_per_row) = [(5u32, 8u32, 3usize), (1, 24, 9), (3, 32, 12), (6, 1, 1), (10, 8, 3), (11, 24, 9)][model];
        let palette = if m == 10 { vec![[10, 20, 30], [40, 50, 60]] } else { vec![] };
        let rows = vec![(0..bytes_per_row as u8).collect(), (0..bytes_per_row as u8).rev().collect()];
        let color = Bitmap { model: m, bpp, width: 3, height: 2, palette, rows };
        let mask = Bitmap { model: 99, bpp: 8, width: 3, height: 2, palette: vec![], rows: vec![vec![0, 128, 255], vec![255, 128, 0]] };
        let v = V(1300);
        let shown = || synth::bitmap_object(v, 1, (0.0, 20.0), (30.0, 0.0), None);
        let container = synth::object(v, 1, &[(30, v.rect(40.0, 40.0, 0.0)), synth::container(0x77)], None);
        let body = vec![
            chunk(b"vrsn", 1300u16.to_le_bytes().to_vec()),
            synth::list(b"bmpt", vec![synth::bmp(v, 1, &color, alpha.then_some(&mask)), synth::clpt(vec![(0x77, vec![shown()])])]),
            synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "Art", vec![shown(), container])]),
        ];
        let mut bytes = synth::riff(1300, &body);
        let n = bytes.len();
        for (at, b) in edits { bytes[at % n] = b; }
        bytes.truncate(cut);
        survive("CDR drawing with bitmaps", || vectorcraft_engine::cmd::fileio::load("x.cdr", &bytes).ok().map(|l| l.doc))?;
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
            let p = json!({"name":"x.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "placing a CDR drawing with bitmaps panicked: {:?}", r.err());
    }

    #[test]
    fn cdr_mutated_tile_fills_open_and_place_without_panicking(
        two_color: bool,
        size in prop::array::uniform2(prop_oneof![Just(0i32), Just(1), 200i32..200_000, Just(i32::MAX), any::<i32>()]),
        start in prop::array::uniform2(0u16..120),
        flags: u8,
        inside: bool,
        cut in 512usize..4096,
        edits in prop::collection::vec((0usize..4096, any::<u8>()), 0..16),
    ) {
        use craft_cdr::synth::{self, Bitmap, V, chunk, list};
        // Two shapes filled with the tiles of one two-color pattern or one bitmap.
        let v = V(1300);
        let inks = [synth::color(2, [0, 100, 0, 0]), synth::color(5, [0, 0, 255, 0])];
        let fill = v.tiles(1, synth::Tile { picture: 9, size, start, stagger: 0, flags }, two_color.then_some(inks));
        let picture = if two_color {
            synth::bmpf(9, 8, &[vec![0b1010_0000], vec![0b0000_1111]])
        } else {
            synth::bmp(v, 9, &Bitmap { model: 5, bpp: 8, width: 3, height: 2, palette: vec![], rows: vec![vec![0, 128, 255], vec![1, 2, 3]] }, None)
        };
        let shape = |extra: Option<(u32, Vec<u8>)>, matrix| {
            let mut args = vec![(20, 1u32.to_le_bytes().to_vec()), (30, v.rect(40.0, 40.0, 0.0))];
            args.extend(extra);
            synth::object(v, 1, &args, matrix)
        };
        let shapes = vec![shape(inside.then(|| synth::container(0x77)), None), shape(None, Some([0.0, 2.0, -2.0, 0.0, 10.0, 10.0]))];
        let body = vec![
            chunk(b"vrsn", 1300u16.to_le_bytes().to_vec()),
            list(b"doc ", vec![list(b"filt", vec![chunk(b"fild", fill)]), list(b"bmpt", vec![picture]), synth::clpt(vec![(0x77, vec![shape(None, None)])])]),
            synth::page(false, vec![synth::layer(v, [0, 0, 0, 0x98], "Art", shapes)]),
        ];
        let mut bytes = synth::riff(1300, &body);
        let n = bytes.len();
        for (at, b) in edits { bytes[at % n] = b; }
        bytes.truncate(cut);
        survive("CDR drawing with tile fills", || vectorcraft_engine::cmd::fileio::load("x.cdr", &bytes).ok().map(|l| l.doc))?;
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
            let p = json!({"name":"x.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "placing a CDR drawing with tile fills panicked: {:?}", r.err());
    }

    #[test]
    fn cdr_garbage_opens_and_places_without_panicking(tail in prop::collection::vec(any::<u8>(), 0..2048)) {
        let mut bytes = b"RIFF".to_vec();
        bytes.extend(((4 + tail.len()) as u32).to_le_bytes());
        bytes.extend(b"CDRB");
        bytes.extend(tail);
        survive("CDR garbage", || vectorcraft_engine::cmd::fileio::load("x.cdr", &bytes).ok().map(|l| l.doc))?;
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
            let p = json!({"name":"x.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "CDR placement panicked: {:?}", r.err());
    }

    // Drawings of versions 1 and 2 are not RIFF files: a header of offsets, then records.
    #[test]
    fn cdr_mutated_wl_drawings_render_and_export(
        marker in prop::sample::select(vec![b'e', b'l', b'm']),
        cut in prop::option::of(0usize..1024),
        edits in prop::collection::vec((0usize..8192, any::<u8>()), 0..24),
    ) {
        let mut bytes = craft_cdr::synth::wl_sample(marker);
        let n = bytes.len();
        for (at, b) in edits { bytes[at % n] = b; }
        if let Some(cut) = cut {
            bytes.truncate(cut);
        }
        survive("CDR drawing of version 1 or 2", || vectorcraft_engine::cmd::fileio::load("x.cdr", &bytes).ok().map(|l| l.doc))?;
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
            let p = json!({"name":"x.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "placing a CDR drawing of version 1 or 2 panicked: {:?}", r.err());
    }

    #[test]
    fn cdr_garbage_after_a_wl_header_opens_and_places_without_panicking(
        marker in prop::sample::select(vec![b'e', b'l', b'm']),
        tail in prop::collection::vec(any::<u8>(), 0..2048),
    ) {
        // Offsets that fit the file, so the garbage is walked as records.
        let mut bytes = vec![b'W', b'L', marker, 0];
        bytes.extend(28u32.to_le_bytes());
        bytes.extend(28u32.to_le_bytes());
        bytes.extend((28 + tail.len() as u32).to_le_bytes());
        bytes.extend([0; 12]);
        bytes.extend(tail);
        survive("CDR garbage of version 1 or 2", || vectorcraft_engine::cmd::fileio::load("x.cdr", &bytes).ok().map(|l| l.doc))?;
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
            let p = json!({"name":"x.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "placing CDR garbage of version 1 or 2 panicked: {:?}", r.err());
    }
}

// ---------- .cmx files ----------

proptest! {
    #![proptest_config(config())]

    #[test]
    fn cmx_mutated_files_render_and_export(
        cut in prop::option::of(12usize..4096),
        edits in prop::collection::vec((0usize..8192, any::<u8>()), 0..24),
    ) {
        let mut bytes = craft_cdr::synth_cmx::sample();
        let n = bytes.len();
        for (at, b) in edits { bytes[at % n] = b; }
        if let Some(cut) = cut {
            bytes.truncate(cut);
        }
        survive("CMX file", || vectorcraft_engine::cmd::fileio::load("x.cmx", &bytes).ok().map(|l| l.doc))?;
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
            let p = json!({"name":"x.cmx", "dataBase64":vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "CMX placement panicked: {:?}", r.err());
    }

    #[test]
    fn cmx_garbage_opens_and_places_without_panicking(tail in prop::collection::vec(any::<u8>(), 0..2048)) {
        // A 32-bit header, so the garbage is walked as chunks, tables and instructions.
        let mut bytes = b"RIFF".to_vec();
        let cont = craft_cdr::synth_cmx::cont(b'4', 1e-7);
        bytes.extend(((4 + cont.len() + tail.len()) as u32).to_le_bytes());
        bytes.extend(b"CMX1");
        bytes.extend(cont);
        bytes.extend(tail);
        survive("CMX garbage", || vectorcraft_engine::cmd::fileio::load("x.cmx", &bytes).ok().map(|l| l.doc))?;
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
            let p = json!({"name":"x.cmx", "dataBase64":vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "CMX placement panicked: {:?}", r.err());
    }
}

// ---------- layered raster .pcraft documents ----------

/// A `.pcraft` manifest of a 40 × 30 canvas with two visible raster layers, one under a layer mask,
/// that can be combined, and a hidden one.
fn pcraft_manifest() -> String {
    let surface = |mode: &str, pixel: &str| {
        let alpha = mode == "Rgb";
        format!(r#"{{"format":{{"mode":"{mode}","sample":"U8","alpha":{alpha}}},"default":"{pixel}","tiles":[]}}"#)
    };
    let layer = |visible: bool, pixel: &str, mask: &str| {
        format!(
            r#"{{"id":1,"name":"L","visible":{visible},"locks":{{}},"blend":"Normal","opacity":0.5,"fill_opacity":1.0,"clipped":false,"mask":{mask},
                "effects":{{"enabled":false,"items":[],"psd_raw":null}},"label":"None","content":{{"kind":"raster","surface":{}}},
                "psd_blocks":[],"psd_id":null,"fill_cache":null}}"#,
            surface("Rgb", pixel)
        )
    };
    let mask = format!(r#"{{"surface":{},"enabled":true,"linked":true,"density":0.75,"feather":0.0}}"#, surface("Grayscale", "40"));
    format!(
        r#"{{"format_version":1,"generator":"test 0.1.0","document":{{"id":1,"name":"U","size":{{"width":40,"height":30}},"resolution_dpi":72.0,
            "mode":"Rgb","depth":"U8","icc_profile":null,"layers":[{},{},{}],"channels":[],"guides":{{}},"selection":null,"metadata":{{}},
            "global_light":{{}}}},"thumbnail":null,"composite":"composite/preview.png"}}"#,
        layer(true, "ff000080", "null"),
        layer(true, "0000ffff", &mask),
        layer(false, "00ff00ff", "null"),
    )
}

/// A `.pcraft` bundle of `manifest` with a 4 × 3 preview.
fn pcraft_bundle(manifest: &[u8]) -> Vec<u8> {
    let mut preview = vec![];
    image::RgbaImage::new(4, 3).write_to(&mut std::io::Cursor::new(&mut preview), image::ImageFormat::Png).unwrap();
    vectorcraft_engine::cmd::fileio::zip::store(&[("manifest.json", manifest), ("composite/preview.png", &preview)]).unwrap()
}

/// Open and place `.pcraft` file `bytes`: neither may panic.
fn pcraft_survives(what: &str, bytes: &[u8]) -> Result<(), TestCaseError> {
    survive(what, || vectorcraft_engine::cmd::fileio::load("x.pcraft", bytes).ok().map(|l| l.doc))?;
    let r = catch_quiet(|| {
        let mut s = vectorcraft_engine::Session::new();
        s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
        let p = json!({"name":"x.pcraft", "dataBase64":vectorcraft_format::base64_encode(bytes)});
        let _ = no_panic(s.execute("file.place", &p));
    });
    prop_assert!(r.is_ok(), "{what}: placement panicked: {:?}", r.err());
    Ok(())
}

#[test]
fn the_pcraft_sample_combines_its_layers() {
    let l = vectorcraft_engine::cmd::fileio::load("x.pcraft", &pcraft_bundle(pcraft_manifest().as_bytes())).unwrap();
    assert!(l.warnings.is_empty(), "{:?}", l.warnings);
    assert_eq!(l.doc.artboards[0].rect.width(), 40.0, "the canvas, not the preview");
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn pcraft_mutated_bundles_open_and_place(
        cut in prop::option::of(4usize..4096),
        edits in prop::collection::vec((0usize..8192, any::<u8>()), 0..24),
    ) {
        let mut bytes = pcraft_bundle(pcraft_manifest().as_bytes());
        let n = bytes.len();
        for (at, b) in edits { bytes[at % n] = b; }
        if let Some(cut) = cut {
            bytes.truncate(cut);
        }
        pcraft_survives(".pcraft bundle", &bytes)?;
    }

    #[test]
    fn pcraft_mutated_manifests_open_and_place(
        cut in prop::option::of(1usize..2048),
        edits in prop::collection::vec((0usize..4096, any::<u8>()), 1..16),
    ) {
        let mut manifest = pcraft_manifest().into_bytes();
        let n = manifest.len();
        for (at, b) in edits { manifest[at % n] = b; }
        if let Some(cut) = cut {
            manifest.truncate(cut);
        }
        pcraft_survives(".pcraft manifest", &pcraft_bundle(&manifest))?;
    }
}

// ---------- Affinity documents with every feature the reader maps ----------

#[path = "support/affinity_docs.rs"]
mod affinity_docs;
#[path = "../../affinity/tests/support/text_fixture.rs"]
mod text_fixture;

/// One sample document: its object stream and, for embedded content, the embedded document's.
struct AffinitySample {
    name: &'static str,
    stream: Vec<u8>,
    embedded: Option<Vec<u8>>,
}

/// Original synthetic documents (not an Affinity writer) reaching what the reader maps beyond
/// [`affinity_native_stream`]: layer effects and colour overlays (also over tables), stroke
/// styles, dashes and brushes, paragraph alignment, frame text, underline, strikethrough and
/// line breaks inside a paragraph, tables with merged and two-line cells, master pages, CMYK
/// pixel layers with and without the document's CMYK profile, and embedded documents.
fn affinity_feature_samples() -> Vec<AffinitySample> {
    use affinity_docs::*;
    let identity = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let fx = vec![shadow(), effect(b"OutG", 6.0), effect(b"InnS", 3.0), effect(b"BevE", 4.0), outline(0, 3.0), outline(2, 4.0), colour_overlay(0.5)];
    let canvas = canvas_stream(vec![
        with_effects(stroked(10, 1, &[]), fx),
        stroked(11, 0, &[]),
        stroked(12, 2, &[4.0, 2.0]),
        stroked(13, 3, &[]),
        mixed_alignment(1, 2),
        two_line_frame(150.0),
        decorated_text(70),
        with_effects(table_with(30, identity, ["A", "B\u{2028}two", "C", "D", "E"]), vec![colour_overlay(1.0)]),
    ]);
    let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GENERIC_CMYK).unwrap();
    let inner = canvas_stream(vec![with_effects(rectangle(10, (0.0, 0.0), (50.0, 50.0)), vec![colour_overlay(1.0)]), artistic_text(20, "Hi", 40.0)]);
    vec![
        AffinitySample { name: "effects, strokes, text and tables", stream: canvas, embedded: None },
        AffinitySample { name: "master pages", stream: master_stream(3), embedded: None },
        AffinitySample { name: "CMYK pixels with a profile", stream: cmyk_stream(false, Some(&icc)), embedded: None },
        AffinitySample { name: "CMYK pixels with transparency", stream: cmyk_stream(true, None), embedded: None },
        AffinitySample { name: "embedded document", stream: canvas_stream(vec![embedded_node(20)]), embedded: Some(inner) },
    ]
}

/// A sample's file: its streams stored uncompressed, so mutations reach the object graph
/// instead of failing a decompressor's checks.
fn affinity_sample_file(stream: &[u8], embedded: Option<&[u8]>) -> Vec<u8> {
    use vectorcraft_affinity::synth::Method;
    let inner = embedded.map(|e| affinity_docs::packed(e, None, Method::Stored));
    affinity_docs::packed(stream, inner.as_deref(), Method::Stored)
}

#[test]
fn the_affinity_feature_samples_reach_what_they_are_for() {
    use vectorcraft_doc::NodeKind;
    let samples = affinity_feature_samples();
    let open = |i: usize| {
        let s: &AffinitySample = &samples[i];
        let l = vectorcraft_engine::cmd::fileio::load("x.af", &affinity_sample_file(&s.stream, s.embedded.as_deref())).unwrap();
        assert!(!l.preview_only, "{}: {:?}", s.name, l.warnings);
        l
    };
    fn all(d: &Document) -> Vec<&vectorcraft_doc::Node> {
        fn walk<'a>(nodes: &'a [std::sync::Arc<vectorcraft_doc::Node>], out: &mut Vec<&'a vectorcraft_doc::Node>) {
            for n in nodes {
                out.push(n);
                if let Some(c) = n.children() {
                    walk(c, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&d.layers, &mut out);
        out
    }
    let l = open(0);
    let nodes = all(&l.doc);
    let runs: Vec<&vectorcraft_doc::text::TextRun> =
        nodes.iter().filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some(t.runs.iter()) } else { None }).flatten().collect();
    assert!(runs.iter().any(|r| r.style.underline) && runs.iter().any(|r| r.style.strikethrough));
    assert!(runs.iter().any(|r| r.text.contains("two")), "the table's two-line cell");
    assert!(nodes.iter().any(|n| n.appearance.effects.iter().any(|e| e.id == "stylize.dropShadow")));
    assert!(l.warnings.iter().any(|w| w.contains("bevel")), "{:?}", l.warnings);
    // Line styles: solid, None (no stroke), dashed and brush.
    use vectorcraft_doc::appearance::{AppearanceItem, StrokeLayer};
    let strokes = |n: &vectorcraft_doc::Node| -> Vec<StrokeLayer> {
        n.appearance.items.iter().filter_map(|i| if let AppearanceItem::Stroke(s) = i { Some(s.clone()) } else { None }).collect()
    };
    let boxes: Vec<_> = nodes.iter().filter(|n| n.name.as_deref() == Some("Magenta box")).collect();
    assert_eq!(boxes.len(), 4);
    assert_eq!(boxes.iter().filter(|b| strokes(b).is_empty()).count(), 1, "line style None");
    assert!(boxes.iter().any(|b| strokes(b).iter().any(|s| s.dash.is_some())), "dashed");
    let l = open(1);
    assert_eq!(l.doc.artboards.len(), 3);
    assert!(l.doc.layers.iter().any(|n| n.name.as_deref() == Some("Master A")));
    for i in [2, 3] {
        assert!(all(&open(i).doc).iter().any(|n| matches!(n.kind, NodeKind::Image(_))), "{}", samples[i].name);
    }
    assert!(all(&open(4).doc).iter().any(|n| n.name.as_deref() == Some("Magenta box")));
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn affinity_feature_documents_with_mutated_streams_render_and_export(
        sample in 0usize..5,
        inner in any::<bool>(),
        cut in 0usize..8192,
        edits in prop::collection::vec((0usize..8192, any::<u8>()), 0..24),
    ) {
        let samples = affinity_feature_samples();
        let s = &samples[sample % samples.len()];
        let (mut stream, mut embedded) = (s.stream.clone(), s.embedded.clone());
        // Mutate the embedded document's stream instead, where there is one.
        let target = match embedded.as_mut() {
            Some(e) if inner => e,
            _ => &mut stream,
        };
        let n = target.len();
        for (at, b) in edits { target[at % n] = b; }
        target.truncate(cut.max(16));
        let bytes = affinity_sample_file(&stream, embedded.as_deref());
        survive(s.name, || vectorcraft_engine::cmd::fileio::load("x.af", &bytes).ok().map(|l| l.doc))?;
    }
    #[test]
    fn freehand_garbage_never_panics(tail in prop::collection::vec(any::<u8>(), 0..2048)) {
        let mut bytes = b"AGD4".to_vec();
        bytes.extend(tail);
        prop_assert_ne!(freehand_artboards("FreeHand garbage", &bytes)?, Some(0));
    }

    #[test]
    fn freehand_mutated_files_render_and_export(
        edits in prop::collection::vec((0usize..4000, any::<u8>()), 0..16),
        cut in 0usize..4000,
    ) {
        let mut bytes = vectorcraft_freehand::synth::demo();
        let n = bytes.len().max(1);
        for (at, b) in edits {
            if let Some(slot) = bytes.get_mut(at % n) {
                *slot = b;
            }
        }
        let keep = cut.max(8).min(bytes.len());
        bytes.truncate(keep);
        prop_assert_ne!(freehand_artboards("FreeHand mutated", &bytes)?, Some(0));
    }

    // Shallow shared records through the importer: group A_k names List[A_{k-1}, A_{k-1}].
    // Depth stays under 8 so the default work budget is not asked to build millions of items.
    #[test]
    fn freehand_shared_records_render_and_export(levels in 1u32..8) {
        let bytes = vectorcraft_freehand::synth::shared_groups(levels);
        prop_assert_eq!(freehand_artboards("FreeHand shared records", &bytes)?, Some(1));
    }

    // A few modest paths, and a short compound-path child list, through the importer.
    // The counts stay under the default geometry and work budgets.
    #[test]
    fn freehand_many_paths_render_and_export(paths in 1u32..6, nodes in 2u32..6) {
        let bytes = vectorcraft_freehand::synth::many_paths(paths, nodes);
        prop_assert_eq!(freehand_artboards("FreeHand many paths", &bytes)?, Some(1));
    }

    #[test]
    fn freehand_compound_children_render_and_export(children in 1u32..6, nodes in 2u32..6) {
        let bytes = vectorcraft_freehand::synth::compound_children(children, nodes);
        prop_assert_eq!(freehand_artboards("FreeHand compound children", &bytes)?, Some(1));
    }

    #[test]
    fn freehand_mutated_blends_render_and_export(edits in prop::collection::vec((0usize..4000, any::<u8>()), 0..16)) {
        // Version 8 stores its records uncompressed, so an edit changes a record.
        let mut bytes = vectorcraft_freehand::synth::blend_of_groups(8);
        let n = bytes.len().max(1);
        for (at, b) in edits {
            if let Some(slot) = bytes.get_mut(at % n) {
                *slot = b;
            }
        }
        prop_assert_ne!(freehand_artboards("FreeHand mutated blend", &bytes)?, Some(0));
    }

    #[test]
    fn freehand_mutated_shapes_in_text_render_and_export(
        edits in prop::collection::vec((0usize..4000, any::<u8>()), 0..16),
        on_path in any::<bool>(),
    ) {
        // Version 8 stores its records uncompressed, so an edit changes a record.
        let mut bytes = vectorcraft_freehand::synth::shapes_in_text(8, on_path, vectorcraft_freehand::synth::ShapeDamage::None);
        let n = bytes.len().max(1);
        for (at, b) in edits {
            if let Some(slot) = bytes.get_mut(at % n) {
                *slot = b;
            }
        }
        prop_assert_ne!(freehand_artboards("FreeHand mutated shapes in text", &bytes)?, Some(0));
    }

    #[test]
    fn freehand_mutated_perspective_renders_and_exports(edits in prop::collection::vec((0usize..4000, any::<u8>()), 0..16)) {
        // Version 8 stores its records uncompressed, so an edit changes a record.
        let mut bytes = vectorcraft_freehand::synth::perspective_envelope(8);
        let n = bytes.len().max(1);
        for (at, b) in edits {
            if let Some(slot) = bytes.get_mut(at % n) {
                *slot = b;
            }
        }
        prop_assert_ne!(freehand_artboards("FreeHand mutated perspective", &bytes)?, Some(0));
    }

    #[test]
    fn freehand_path_text_renders_and_exports(text in "\\PC{0,12}", version in 8u8..=11) {
        let bytes = vectorcraft_freehand::synth::text_on_path(&text, version);
        prop_assert_eq!(freehand_artboards("FreeHand text on a path", &bytes)?, Some(1));
        // The text itself opens as one line of type on a path, or as nothing when it is empty.
        let doc = vectorcraft_engine::cmd::fileio::load("x.fh9", &bytes).unwrap().doc;
        let mut lines: Vec<String> = Vec::new();
        doc.walk(|n| {
            if let vectorcraft_doc::NodeKind::Text(t) = &n.kind
                && matches!(t.kind, vectorcraft_doc::TextKind::OnPath { .. })
            {
                lines.push(t.runs.iter().map(|r| r.text.as_str()).collect());
            }
        });
        let pdf = vectorcraft_engine::export_pdf(&doc, &vectorcraft_pdf::PdfOptions::default());
        prop_assert!(pdf.is_ok(), "{:?}", pdf.err());
        prop_assert_eq!(lines, if text.is_empty() { vec![] } else { vec![text] });
    }

    // Arrowhead art of any kind and size, some of it past the limits of an arrowhead.
    #[test]
    fn freehand_arrowheads_render_and_export(
        kind in 0u16..8,
        art in prop::collection::vec([-300.0f64..300.0, -300.0f64..300.0], 0..8),
        shrink in any::<bool>(),
        version in 8u8..=11,
    ) {
        let scale = if shrink { 0.005 } else { 1.0 };
        let art: Vec<[f64; 2]> = art.iter().map(|p| p.map(|v| v * scale)).collect();
        let bytes = vectorcraft_freehand::synth::arrow_lines(kind, &art, version);
        prop_assert_eq!(freehand_artboards("FreeHand arrowheads", &bytes)?, Some(1));
    }

    // Whatever the placed file holds, the drawing around it opens.
    #[test]
    fn freehand_placed_files_render_and_export(file in prop::collection::vec(any::<u8>(), 0..256), bmp in any::<bool>(), version in 8u8..=11) {
        let mut file = file;
        if bmp {
            file.splice(0..0, *b"BM");
        }
        let bytes = vectorcraft_freehand::synth::placed_image(&file, version);
        prop_assert_eq!(freehand_artboards("FreeHand placed file", &bytes)?, Some(1));
    }

    // Whatever name and path a linked file has, the drawing around it opens.
    #[test]
    fn freehand_linked_files_render_and_export(name in any::<String>(), path in prop::collection::vec(any::<u8>(), 0..64), version in 8u8..=11) {
        let bytes = vectorcraft_freehand::synth::linked_image(&name, &path, version);
        prop_assert_eq!(freehand_artboards("FreeHand linked file", &bytes)?, Some(1));
    }

    // Tiles of any size and place, from ones too small to draw to ones larger than the page.
    #[test]
    fn freehand_tile_fills_render_and_export(
        matrix in [freehand_number(), freehand_number(), freehand_number(), freehand_number()],
        scale in [freehand_number(), freehand_number()],
        offset in [freehand_number(), freehand_number()],
        turn in freehand_number(),
        version in 8u8..=11,
    ) {
        let tiling = vectorcraft_freehand::synth::Tiling { matrix, scale, offset, turn, ..Default::default() };
        let bytes = vectorcraft_freehand::synth::tile_fill(tiling, version);
        prop_assert_eq!(freehand_artboards("FreeHand tile fill", &bytes)?, Some(1));
    }
}

/// Tiles stretched to the ends of the range one way and squeezed to the smallest steps the other
/// way, and turned: a pixel of the page crosses thousands of them.
#[test]
fn freehand_tile_fills_squeezed_one_way_render_and_export() {
    const SMALL: f64 = 1.0 / 65_536.0;
    for (matrix, scale, turn) in
        [([SMALL, 32_767.0, 0.0, 0.0], [32_767.0, SMALL], 2.32086617752952), ([32_767.0, SMALL, 0.0, 0.0], [32_767.0, SMALL], -2.701959104106116)]
    {
        let tiling = vectorcraft_freehand::synth::Tiling { matrix, scale, turn, ..Default::default() };
        let bytes = vectorcraft_freehand::synth::tile_fill(tiling, 8);
        assert_eq!(freehand_artboards("FreeHand tile fill", &bytes).unwrap(), Some(1), "{tiling:?}");
    }
}

/// A number a FreeHand record can store: ordinary, the smallest steps, or the ends of the range.
fn freehand_number() -> impl Strategy<Value = f64> {
    prop_oneof![-3.0..3.0, -400.0..400.0, Just(0.0), Just(1.0 / 65_536.0), Just(-1.0 / 65_536.0), Just(32_767.0), Just(-32_768.0)]
}

/// Run the same import, render and export checks for every input. Damaged files
/// may be refused, but each intact fixture must actually open its one page.
fn freehand_artboards(what: &str, bytes: &[u8]) -> Result<Option<usize>, TestCaseError> {
    let mut count = None;
    survive(what, || {
        let loaded = vectorcraft_engine::cmd::fileio::load("x.fh9", bytes).ok()?;
        count = Some(loaded.doc.artboards.len());
        Some(loaded.doc)
    })?;
    Ok(count)
}

#[test]
fn deeply_nested_freehand_groups_and_cycles_are_read_within_the_cap() {
    let deep = vectorcraft_freehand::synth::nested_groups(10_000);
    let cycle = vectorcraft_freehand::synth::cyclic_groups();
    let symbol = vectorcraft_freehand::synth::cyclic_symbol();
    on_a_small_stack(move || {
        let (doc, warnings) = open_deep("deep.fh9", &deep).expect("10_000 groups open or the reader refuses them before they overflow");
        assert!(merged(&warnings) || warnings.iter().any(|w| w.contains("deeply nested")), "{warnings:?}");
        assert!(!doc.too_deep(None));
        open_deep("cycle.fh9", &cycle).expect("a group cycle opens");
        open_deep("symbol.fh9", &symbol).expect("a symbol cycle opens");
    });
}

/// Group `A_k` names `List[A_{k-1}, A_{k-1}]` for k = 1..=63, with one path at the bottom.
/// About 130 records, and about 2^63 visits if sharing is walked again. The reader's work
/// budget is tightened here (the importer's default `max_items` is 2_000_000) so the test
/// stops quickly, without a panic, and the built tree stays inside that budget.
#[test]
fn shared_freehand_records_sixty_three_deep_stay_inside_the_work_budget() {
    let bytes = vectorcraft_freehand::synth::shared_groups(63);
    assert!(vectorcraft_freehand::is_freehand(&bytes));
    let limits = vectorcraft_freehand::Limits { max_items: 4_096, ..vectorcraft_freehand::Limits::default() };
    let read = vectorcraft_freehand::read(&bytes, limits);
    let err = read.expect_err("refuse a drawing that cannot be fully built within the work budget");
    assert_eq!(err.to_string(), "the FreeHand file claims more objects than can be read");
}

/// Thousands of modest paths. Each one is a few cubics; together they pass the object budget
/// and miss the geometry budget. The read must fail quickly, before that geometry is built.
#[test]
fn many_modest_freehand_paths_stop_at_the_geometry_budget() {
    let bytes = vectorcraft_freehand::synth::many_paths(4_000, 8);
    assert!(vectorcraft_freehand::is_freehand(&bytes));
    let limits = vectorcraft_freehand::Limits { max_geometry: 256, ..vectorcraft_freehand::Limits::default() };
    let err = vectorcraft_freehand::read(&bytes, limits).expect_err("many paths over the geometry budget");
    assert_eq!(err.to_string(), "the FreeHand file claims more path geometry than can be read");
    let kept = vectorcraft_freehand::read(&vectorcraft_freehand::synth::many_paths(4, 4), limits).expect("four paths fit");
    let n: usize = kept.layers.iter().map(|layer| freehand_cubics(&layer.items)).sum();
    assert!(n <= limits.max_geometry, "built {n} cubics, budget {}", limits.max_geometry);
}

/// One compound path whose child list repeats a single path. The children have to spend the
/// object budget and the geometry budget. Either cap, tightened, fails the read quickly.
#[test]
fn compound_freehand_children_stop_at_the_work_and_geometry_budgets() {
    // One child list fits in the object cap. Two copies of the compound walk it again and do not.
    let bytes = vectorcraft_freehand::synth::repeated_compound(3_000, 8, 2);
    assert!(vectorcraft_freehand::is_freehand(&bytes));
    let work = vectorcraft_freehand::Limits { max_items: 4_096, ..vectorcraft_freehand::Limits::default() };
    let err = vectorcraft_freehand::read(&bytes, work).expect_err("compound children over the work budget");
    assert_eq!(err.to_string(), "the FreeHand file claims more objects than can be read");

    let geometry = vectorcraft_freehand::Limits { max_geometry: 40, ..vectorcraft_freehand::Limits::default() };
    let err = vectorcraft_freehand::read(&vectorcraft_freehand::synth::compound_children(4_000, 8), geometry)
        .expect_err("compound children over the geometry budget");
    assert_eq!(err.to_string(), "the FreeHand file claims more path geometry than can be read");
    let kept = vectorcraft_freehand::read(&vectorcraft_freehand::synth::compound_children(3, 4), geometry).expect("three children fit");
    let n: usize = kept.layers.iter().map(|layer| freehand_cubics(&layer.items)).sum();
    assert!(n <= geometry.max_geometry, "built {n} cubics, budget {}", geometry.max_geometry);
}

fn freehand_cubics(items: &[vectorcraft_freehand::Item]) -> usize {
    items
        .iter()
        .map(|item| match item {
            vectorcraft_freehand::Item::Group(kids) => freehand_cubics(kids),
            vectorcraft_freehand::Item::ClipGroup { clip, children } => freehand_path_cubics(clip) + freehand_cubics(children),
            vectorcraft_freehand::Item::Blend { ends, .. } => freehand_cubics(&ends[..]),
            vectorcraft_freehand::Item::Path(path) | vectorcraft_freehand::Item::Compound(path) => freehand_path_cubics(path),
            vectorcraft_freehand::Item::Text(_) | vectorcraft_freehand::Item::Image(_) => 0,
        })
        .sum()
}

fn freehand_path_cubics(path: &vectorcraft_freehand::Path) -> usize {
    path.subpaths.iter().map(|sub| sub.cubics.len()).sum()
}

/// Import must not panic; whatever comes back must render and export without panicking either.
fn survive(what: &str, import: impl FnOnce() -> Option<Document>) -> Result<(), TestCaseError> {
    let r = catch_quiet(|| {
        if let Some(d) = import() {
            let mut r = vectorcraft_render::Renderer::new();
            if let Some(ab) = d.artboards.first() {
                let scale = (256.0 / ab.rect.width().max(ab.rect.height()).max(1.0)).min(1.0);
                if vectorcraft_render::raster_size(ab.rect, scale).is_ok() {
                    let _ = r.render_region(&d, ab.rect, scale, true).to_png();
                }
            }
            let _ = vectorcraft_svg::export(&d, &vectorcraft_svg::ExportOptions::default());
            let _ = vectorcraft_engine::export_pdf(&d, &vectorcraft_pdf::PdfOptions::default());
            let _ = vectorcraft_format::save_file(&d);
        }
    });
    prop_assert!(r.is_ok(), "{what}: panicked: {}", r.err().unwrap_or_default());
    Ok(())
}

fn rich_doc() -> Document {
    (*rich_session().doc().unwrap().doc).clone()
}

fn rich_svg() -> String {
    vectorcraft_svg::export(&rich_doc(), &vectorcraft_svg::ExportOptions::default())
}

fn rich_pdf() -> Vec<u8> {
    vectorcraft_engine::export_pdf(&rich_doc(), &vectorcraft_pdf::PdfOptions::uncompressed()).unwrap()
}

/// Numbers that tend to break arithmetic: zero, negatives, huge, tiny, exponents, junk.
fn arb_num() -> impl Strategy<Value = String> {
    prop_oneof![
        (-1000.0f64..1000.0).prop_map(|v| format!("{v:.2}")),
        Just("0".to_string()),
        Just("-0".to_string()),
        Just("1e308".to_string()),
        Just("-1e308".to_string()),
        Just("1e-308".to_string()),
        Just("1e15".to_string()),
        Just("4294967296".to_string()),
        Just("-2147483649".to_string()),
        Just("NaN".to_string()),
        Just("inf".to_string()),
        Just("".to_string()),
        Just("1e".to_string()),
        Just("--1".to_string()),
    ]
}

// ---------- SVG ----------

fn arb_svg_attr() -> impl Strategy<Value = String> {
    let names = prop::sample::select(vec![
        "x",
        "y",
        "width",
        "height",
        "rx",
        "ry",
        "r",
        "cx",
        "cy",
        "x1",
        "y1",
        "x2",
        "y2",
        "dx",
        "dy",
        "font-size",
        "stroke-width",
        "stroke-dasharray",
        "stroke-dashoffset",
        "stroke-miterlimit",
        "opacity",
        "fill-opacity",
        "offset",
        "startOffset",
        "letter-spacing",
        "rotate",
        "textLength",
        "fx",
        "fy",
        "fr",
        "points",
        "viewBox",
        "transform",
        "d",
        "fill",
        "stroke",
        "stop-color",
        "mask-type",
        "data-vectorcraft-mask",
        "href",
        "baseline-shift",
        "word-spacing",
        "kerning",
        "writing-mode",
        "font-weight",
        "font-variation-settings",
        "font-feature-settings",
        "text-anchor",
        "side",
        "path",
        // Filters, spreads, hidden objects and linked images.
        "spreadMethod",
        "display",
        "filter",
        "clip-path",
        "stdDeviation",
        "flood-color",
        "flood-opacity",
        "in",
        "in2",
        "result",
        "operator",
        "values",
        "tableValues",
        "type",
        "preserveAspectRatio",
        "overflow",
        "data-vc-blend",
        "data-vc-glow-gain",
        "data-vc-from-outline",
        "data-vc-face",
        // SVG Interactivity: event attributes, kept as text.
        "onclick",
        "onload",
    ]);
    let tags = prop::sample::select(vec!["wght", "wdth", "opsz", "liga", "case", "salt", "fwid", "wd", "slnt!", ""]);
    let value = prop_oneof![
        arb_num(),
        prop::collection::vec(arb_num(), 0..7).prop_map(|v| v.join(" ")),
        prop::collection::vec(arb_num(), 0..7).prop_map(|v| format!("matrix({})", v.join(" "))),
        prop::collection::vec(arb_num(), 0..3).prop_map(|v| format!("rotate({}) scale({})", v.join(" "), v.join(","))),
        prop::collection::vec((prop::sample::select(vec!["M", "L", "C", "Q", "A", "Z", "H", "V", "S", "T", "m", "a"]), arb_num()), 0..12)
            .prop_map(|v| v.iter().map(|(c, n)| format!("{c}{n} {n}")).collect::<Vec<_>>().join(" ")),
        prop::collection::vec(arb_num(), 0..2).prop_map(|v| format!("{}%", v.join(""))),
        // Variable font axis settings and font features, well formed or not.
        prop::collection::vec((tags, arb_num()), 0..5).prop_map(|v| v.iter().map(|(t, n)| format!("'{t}' {n}")).collect::<Vec<_>>().join(", ")),
        prop::sample::select(vec!["normal", "initial", "unset"]).prop_map(str::to_string),
        // Colours (Lab too), mask options and links.
        prop::collection::vec(arb_num(), 0..4).prop_map(|v| format!("lab({})", v.join(" "))),
        prop::sample::select(vec!["noclip invert", "invert", "noclip", "alpha", "luminance", "url(#e)", "#e", "#zz", "none", "currentColor"])
            .prop_map(str::to_string),
        prop::sample::select(vec![
            "reflect",
            "repeat",
            "SourceAlpha",
            "SourceGraphic",
            "e",
            "over",
            "in",
            "table",
            "1 0",
            "multiply",
            "img/x%2.png",
            "file:///C:/nope.png",
            "https://x/y.png",
            "data:image/svg+xml;base64,PHN2Zy8+",
        ])
        .prop_map(str::to_string),
    ];
    (names, value).prop_map(|(n, v)| format!(" {n}=\"{v}\""))
}

fn arb_svg_element(depth: u32) -> BoxedStrategy<String> {
    let tag = prop::sample::select(vec![
        "rect",
        "circle",
        "ellipse",
        "line",
        "polyline",
        "polygon",
        "path",
        "text",
        "tspan",
        "textPath",
        "g",
        "use",
        "image",
        "linearGradient",
        "radialGradient",
        "stop",
        "pattern",
        "clipPath",
        "mask",
        "symbol",
        "defs",
        "svg",
        "marker",
        "a",
        "filter",
        "feGaussianBlur",
        "feOffset",
        "feFlood",
        "feComposite",
        "feMerge",
        "feMergeNode",
        "feColorMatrix",
        "feDropShadow",
        "feComponentTransfer",
        "feFuncA",
        "script",
    ]);
    let attrs = || prop::collection::vec(arb_svg_attr(), 0..6).prop_map(|v| v.concat());
    let leaf = (tag.clone(), attrs(), "[a-z ]{0,6}").prop_map(|(t, a, txt)| format!("<{t} id=\"e\"{a} href=\"#e\">{txt}</{t}>"));
    if depth == 0 {
        return leaf.boxed();
    }
    prop_oneof![
        leaf,
        (tag, attrs(), prop::collection::vec(arb_svg_element(depth - 1), 0..4)).prop_map(|(t, a, ch)| format!("<{t}{a}>{}</{t}>", ch.concat()))
    ]
    .boxed()
}

/// A character-level edit that keeps the string valid UTF-8 (the importer takes `&str`).
fn mutate_text(src: &str, cut: usize, edits: &[(usize, char)]) -> String {
    let mut chars: Vec<char> = src.chars().collect();
    for &(i, c) in edits {
        if !chars.is_empty() {
            let n = chars.len();
            chars[i % n] = c;
        }
    }
    chars.truncate(cut.min(chars.len()));
    chars.into_iter().collect()
}

/// Type shifted two billion points down exports to PDF: an input of
/// `svg_hostile_markup_never_panics`, cut down to its type.
#[test]
fn svg_type_shifted_two_billion_points_exports_to_pdf() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><text baseline-shift="-2147483649">f</text></svg>"#;
    let d = vectorcraft_svg::import(svg).unwrap();
    // The type opens with its shift, so the export below meets a glyph that far out.
    let mut shifts = Vec::new();
    d.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            shifts.extend(t.runs.iter().map(|r| r.style.baseline_shift));
        }
    });
    assert!(shifts.iter().any(|&s| s.abs() > 2e9), "baseline shifts read: {shifts:?}");
    let pdf = vectorcraft_engine::export_pdf(&d, &vectorcraft_pdf::PdfOptions::default()).unwrap();
    // The PDF leaves the type out: reading it back finds no type.
    let back = vectorcraft_pdf::import(&pdf).unwrap();
    let mut text = 0;
    back.walk(|n| text += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Text(_))));
    assert_eq!(text, 0, "type left out of the page");
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn svg_garbage_never_panics(s in ".{0,300}") {
        survive("svg garbage", || vectorcraft_svg::import(&s).ok())?;
    }

    #[test]
    fn svg_hostile_markup_never_panics(
        root in prop::collection::vec(arb_svg_attr(), 0..4),
        body in prop::collection::vec(arb_svg_element(2), 0..6),
    ) {
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"{}>{}</svg>", root.concat(), body.concat());
        survive(&svg, || vectorcraft_svg::import(&svg).ok())?;
    }

    /// The linked `<rect>` gets an id from the importer, so attribute selectors in `sheet` reach the
    /// pass that copies style sheet matches into the elements' styles.
    #[test]
    fn svg_hostile_css_never_panics(
        sheet in r#"[a-z#.>*\[\]=:;{}@ !"'/,-]{0,160}"#,
        decls in r#"[a-z0-9.%: ;!-]{0,60}"#,
        body in prop::collection::vec(arb_svg_element(1), 0..3),
    ) {
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\"><style>{sheet}</style><g class=\"a b\"><text id=\"t\" class=\"a\" x=\"1 2 3\" y=\"9\" rotate=\"5\" style=\"{decls}\">ab<tspan dy=\"3\">c</tspan></text></g><a href=\"#t\"><rect width=\"5\" height=\"5\"/></a>{}</svg>",
            body.concat()
        );
        survive(&svg, || vectorcraft_svg::import(&svg).ok())?;
    }

    /// Style sheets of descendant, child, sibling and `:not()` selectors over nested groups and the
    /// `<use>` copies of a rectangle inside them, in an SVG and in an SVG image it shows: the import
    /// measures their matching before its own cascade and the SVG reader run.
    #[test]
    fn svg_hostile_selectors_over_copies_never_panic(
        sheet in r#"([a-z.#:()>+* ]{1,24}\{fill:red\} ?){1,6}"#,
        depth in 1usize..12,
        copies in 0usize..4,
    ) {
        let groups = format!("{}<rect id=\"r\" class=\"a\" width=\"1\" height=\"1\"/>{}", "<g class=\"a\">".repeat(depth), "</g>".repeat(depth));
        let inner = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"><style>{sheet}</style>{groups}{}</svg>",
            "<use href=\"#r\"/>".repeat(copies)
        );
        let image = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"><image href=\"data:image/svg+xml;base64,{}\" width=\"4\" height=\"4\"/></svg>",
            vectorcraft_svg::base64_encode(inner.as_bytes())
        );
        for svg in [inner, image] {
            survive(&svg, || vectorcraft_svg::import(&svg).ok())?;
        }
    }

    /// Clip paths made of text, of `<use>` elements showing text, and of both with shapes, each with
    /// hostile attributes, clipping art that may clip by them in turn.
    #[test]
    fn svg_text_clip_paths_never_panic(
        text in prop::collection::vec(arb_svg_attr(), 0..5),
        used in prop::collection::vec(arb_svg_attr(), 0..5),
        clip in prop::collection::vec(arb_svg_attr(), 0..3),
        body in prop::collection::vec(arb_svg_element(1), 0..3),
    ) {
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\"><defs><text id=\"t\" font-size=\"20\"{}>ab<tspan dy=\"3\">c</tspan></text></defs><clipPath id=\"e\"{}><text y=\"30\"{}>Clip<tspan x=\"5\" y=\"60\">it</tspan></text><use href=\"#t\"{}/><rect width=\"5\" height=\"5\"/></clipPath><clipPath id=\"f\" clip-path=\"url(#e)\"><use xlink:href=\"#t\" x=\"9\"/></clipPath><rect width=\"90\" height=\"90\" clip-path=\"url(#e)\"/><g clip-path=\"url(#f)\">{}</g></svg>",
            text.concat(),
            clip.concat(),
            text.concat(),
            used.concat(),
            body.concat()
        );
        survive(&svg, || vectorcraft_svg::import(&svg).ok())?;
    }

    #[test]
    fn svg_mutated_export_never_panics(
        cut in 0usize..20_000,
        edits in prop::collection::vec((0usize..20_000, prop::sample::select(vec!['<', '>', '"', '/', '-', '9', 'e', '.', ' ', '#', '%', '&', ';', 'x'])), 0..10),
    ) {
        let svg = mutate_text(&rich_svg(), cut, &edits);
        survive("mutated svg", || vectorcraft_svg::import(&svg).ok())?;
    }
}

// ---------- PDF ----------

fn handmade_pdf(content: &str, resources: &str, media: &str) -> Vec<u8> {
    handmade_pdf_with(content, resources, media, &[])
}

/// The same, followed by the objects `more` (numbered from 5).
fn handmade_pdf_with(content: &str, resources: &str, media: &str, more: &[Vec<u8>]) -> Vec<u8> {
    let page = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox {media} /Contents 4 0 R /Resources {resources} >>"),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len() + 1),
    ];
    pdf_of(&page.into_iter().map(String::into_bytes).chain(more.iter().cloned()).collect::<Vec<_>>())
}

/// The PDF of the objects `objs` (numbered from 1, the catalog first).
fn pdf_of(objs: &[Vec<u8>]) -> Vec<u8> {
    pdf_of_with_xref(objs, false)
}

/// Writes the given objects with a classic cross-reference table or a cross-reference stream.
fn pdf_of_with_xref(objs: &[Vec<u8>], stream: bool) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = vec![];
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    if stream {
        let own = offsets.len() + 1;
        let size = own + 1;
        out.extend_from_slice(
            format!("{own} 0 obj\n<< /Type /XRef /Size {size} /Root 1 0 R /W [1 4 2] /Length {} >>\nstream\n", size * 7).as_bytes(),
        );
        out.extend_from_slice(&[0, 0, 0, 0, 0, 255, 255]);
        for offset in offsets.into_iter().chain([xref]) {
            out.push(1);
            out.extend_from_slice(&u32::try_from(offset).unwrap().to_be_bytes());
            out.extend_from_slice(&[0, 0]);
        }
        out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes());
        return out;
    }
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

/// A two-page PDF with an uncompressed image of more than 1 MiB drawn only on the second page.
fn pdf_for_picked_page(stream: bool) -> Vec<u8> {
    let body = |dict: &str, data: &[u8]| [format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes(), data, b"\nendstream"].concat();
    let objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R >>".to_vec(),
        body("", b"0 0 5 5 re f"),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 6 0 R /Resources << /XObject << /Im 7 0 R >> >> >>".to_vec(),
        body("", b"q 50 0 0 50 0 0 cm /Im Do Q"),
        body("/Type /XObject /Subtype /Image /Width 1100 /Height 1000 /ColorSpace /DeviceGray /BitsPerComponent 8", &vec![b'a'; 1_100_000]),
    ];
    pdf_of_with_xref(&objects, stream)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: config().cases.min(32), ..config() })]

    /// Mutates the structure and image bytes of both types of on-disk PDF.
    #[test]
    fn pdf_mutated_picked_page_never_panics(
        cut in prop::sample::select(vec![0usize, 0, 0, 1, 12, 64, 128]),
        flips in prop::collection::vec((0usize..1536, any::<u8>()), 0..10),
    ) {
        use vectorcraft_engine::cmd::fileio::{OpenFile, ReadFrom, open_read, read_input_for_open};

        let dir = vectorcraft_testkit::TempDir::new("pdf-picked-page-fuzz");
        let path = dir.join("picked.pdf");
        for stream in [false, true] {
            let mut bytes = pdf_for_picked_page(stream);
            let len = bytes.len();
            for &(i, c) in &flips {
                let at = match i {
                    0..512 => i,
                    512..1024 => len - 1024 + i,
                    _ => len / 2 + i,
                };
                bytes[at] = c;
            }
            bytes.truncate(len - cut);
            std::fs::write(&path, &bytes).unwrap();
            let file = OpenFile::open(&path).unwrap();
            let from = ReadFrom { path: Some(path.to_string_lossy().into_owned()), stamp: None };
            survive(if stream { "mutated xref stream" } else { "mutated xref table" }, || {
                let read = read_input_for_open("picked.pdf", file.into(), from, &json!({"page": 1}), false, false, false).ok()?;
                let mut session = vectorcraft_engine::Session::new();
                open_read(&mut session, read).ok()?;
                Some((*session.doc().ok()?.doc).clone())
            })?;
        }
    }
}

/// A file filling thousands of paths with function-based shadings, each a long PostScript
/// calculator function of fine stripes, opens in bounded time: each shading is read once, and all
/// of them within one budget of function evaluations per import (#3621 review). One shading
/// filling 5,000 paths takes no more evaluations than filling one, and twenty no more than the
/// budget.
#[test]
fn pdf_many_paths_filled_with_long_function_shadings_open_in_bounded_time() {
    let shadings = 20;
    // Five hundred no-op steps, then stripes: red, then white, along x.
    let program = format!("{{ pop {}dup truncate sub 0.5 le {{ 1 0 0 }} {{ 1 1 1 }} ifelse }}", "1 mul ".repeat(500));
    let patterns: String = (0..shadings)
        .map(|i| format!("/P{i} << /PatternType 2 /Shading << /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 {} 0 1] /Matrix [1 0 0 100 0 0] /Function {} 0 R >> >> ", 200 + i, 5 + i))
        .collect();
    let functions: Vec<Vec<u8>> = (0..shadings)
        .map(|i| {
            format!("<< /FunctionType 4 /Domain [0 {} 0 1] /Range [0 1 0 1 0 1] /Length {} >>\nstream\n{program}\nendstream", 200 + i, program.len())
                .into_bytes()
        })
        .collect();
    // The evaluations an import of a file filling `paths` paths with the first `used` shadings takes.
    let evaluations = |used: usize, paths: usize| {
        let content: String = (0..paths).map(|i| format!("/Pattern cs /P{} scn {} {} 2 2 re f\n", i % used, i % 100 * 2, i / 100 * 2)).collect();
        let pdf = handmade_pdf_with(&content, &format!("<< /Pattern << {patterns}>> >>"), "[0 0 200 100]", &functions);
        let before = vectorcraft_pdf::function_evaluations_of(&pdf);
        let d = vectorcraft_pdf::import(&pdf).unwrap();
        assert!(!d.layers.is_empty());
        vectorcraft_pdf::function_evaluations_of(&pdf) - before
    };
    let limit = vectorcraft_pdf::function_evaluation_limit();
    let (one, one_many) = (evaluations(1, 1), evaluations(1, 5000));
    assert!(one > 0 && one < limit, "one path: {one} evaluations, the budget {limit}");
    assert!(one_many <= one, "one shading: 5,000 paths took {one_many} evaluations, one path {one}");
    let all = evaluations(shadings, 5000);
    assert!(all <= limit, "{shadings} shadings: {all} evaluations, the budget {limit}");
}

/// One content-stream operation with junk operands.
fn arb_pdf_op() -> impl Strategy<Value = String> {
    let op = prop::sample::select(vec![
        "m", "l", "c", "v", "y", "h", "re", "f", "f*", "F", "S", "s", "B", "B*", "b", "n", "W", "W*", "q", "Q", "cm", "w", "J", "j", "M", "d", "ri",
        "i", "gs", "g", "G", "rg", "RG", "k", "K", "cs", "CS", "sc", "SC", "scn", "SCN", "sh", "Do", "BT", "ET", "Tf", "Td", "TD", "Tm", "T*", "Tc",
        "Tw", "Tz", "TL", "Tr", "Ts", "Tj", "TJ", "'", "\"", "BMC", "BDC", "EMC", "d0", "d1",
    ]);
    let operand = prop_oneof![
        arb_num(),
        prop::collection::vec(arb_num(), 0..5).prop_map(|v| format!("[{}]", v.join(" "))),
        Just("/F1".to_string()),
        Just("/Sh0".to_string()),
        Just("/Im0".to_string()),
        Just("/GS0".to_string()),
        Just("/DeviceRGB".to_string()),
        Just("/CS0".to_string()),
        Just("/CS1".to_string()),
        Just("/P0".to_string()),
        Just("/DeviceCMYK".to_string()),
        Just("/Pattern".to_string()),
        Just("(Hi)".to_string()),
        Just("<00ff>".to_string()),
        Just("[(a) -250 (b)]".to_string()),
    ];
    (prop::collection::vec(operand, 0..7), op).prop_map(|(args, op)| format!("{} {op}", args.join(" ")))
}

fn arb_resources() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "<< >>".to_string(),
        "<< /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>".to_string(),
        "<< /ExtGState << /GS0 << /CA 0.5 /ca -3 /BM /Multiply /SMask /None >> >> >>".to_string(),
        "<< /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 1e308 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> >>".to_string(),
        "<< /Shading << /Sh0 << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [0 0 0 0 0 -5] /Function << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [] /N -1 >> >> >> >>".to_string(),
        "<< /XObject << /Im0 << /Type /XObject /Subtype /Image /Width 4294967295 /Height 0 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Length 3 >> >> >>".to_string(),
        "<< /Pattern << /P0 << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 0 0] /XStep 0 /YStep -0 /Resources << >> >> >> >>".to_string(),
        // Ink colour spaces with junk names, alternates and tint transforms (spot swatch import).
        "<< /ColorSpace << /CS0 [/Separation /All /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [1 1 1 1] /N 1 >>] >> >>".to_string(),
        "<< /ColorSpace << /CS0 [/Separation /#00 /Lab << /FunctionType 2 /Domain [0 1] /C0 [1e308] /C1 [NaN 5] /N -1 >>] >> >>".to_string(),
        "<< /ColorSpace << /CS0 [/DeviceN [] /DeviceGray << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>] >> >>".to_string(),
        "<< /ColorSpace << /CS0 [/DeviceN [/A /None /Cyan /All] [/ICCBased << /N 4 >>] << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>] >> >>".to_string(),
        "<< /Shading << /Sh0 << /ShadingType 2 /ColorSpace [/Separation /Ink /DeviceCMYK << /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>] /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> >>".to_string(),
        // Inks with the same values and other names, as color spaces, a shading pattern and a
        // shading (the page's walk tells them apart).
        "<< /ColorSpace << /CS0 [/Separation /A /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 1] /N 1 >>] /CS1 [/Separation /B /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 1] /N 1 >>] >> /Pattern << /P0 << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace [/Separation /B /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 1] /N 1 >>] /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> >> /Shading << /Sh0 << /ShadingType 2 /ColorSpace [/Separation /A /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 1] /N 1 >>] /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> >>".to_string(),
    ])
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn pdf_garbage_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..600)) {
        let mut b = b"%PDF-1.7\n".to_vec();
        b.extend(bytes);
        survive("pdf garbage", || vectorcraft_pdf::import(&b).ok())?;
    }

    #[test]
    fn pdf_hostile_content_never_panics(
        ops in prop::collection::vec(arb_pdf_op(), 0..40),
        resources in arb_resources(),
        media in prop::sample::select(vec!["[0 0 100 100]", "[0 0 0 0]", "[0 0 1e308 1e308]", "[100 100 0 0]", "[-5 -5 -1 -1]", "[0 0 14400 14400]", "[]", "[0 0 NaN 5]"]),
    ) {
        let pdf = handmade_pdf(&ops.join("\n"), &resources, media);
        survive(&ops.join(" "), || vectorcraft_pdf::import(&pdf).ok())?;
    }

    #[test]
    fn pdf_mutated_export_never_panics(
        cut in 0usize..40_000,
        flips in prop::collection::vec((0usize..40_000, prop::sample::select(vec![b'0', b'9', b'-', b'.', b' ', b'[', b']', b'<', b'>', b'/', b'(', b'e', 0u8, 0xff])), 0..10),
    ) {
        let mut b = rich_pdf();
        for (i, c) in flips {
            let n = b.len();
            b[i % n] = c;
        }
        b.truncate(cut.min(b.len()).max(9));
        survive("mutated pdf", || vectorcraft_pdf::import(&b).ok())?;
    }
}

/// A font dictionary whose widths are hostile, for [`vectorcraft_pdf::Opened::page_widths`]: any
/// subtype, encoding and first code, widths that are huge, negative or not numbers, a composite
/// font's `W` of any shape, and the `ToUnicode` map of object 5.
fn arb_width_font() -> impl Strategy<Value = String> {
    (
        prop::sample::select(vec!["/TrueType", "/Type1", "/Type0", "/Type3", "/MMType1", "7"]),
        prop::sample::select(vec!["/WinAnsiEncoding", "/Identity-H", "/Identity-V", "/MacRomanEncoding", "<< /Differences [65 /A] >>", "null"]),
        prop::sample::select(vec!["0", "65", "-5", "255", "256", "4294967295", "1e30", "/X"]),
        prop::collection::vec(prop::sample::select(vec!["500", "0", "-1", "1e40", "NaN", "null", "[1 2]", "/W"]), 0..12),
        prop::collection::vec(prop::sample::select(vec!["1", "[500 600]", "65", "4294967295", "300", "-1", "[]", "1e9", "0 65535 7"]), 0..10),
        prop::sample::select(vec!["/ABCDEF+Fuzz", "/Fuzz", "/ABCDEF+", "/+", "()", "/Fuzz-Identity-H"]),
        any::<bool>(),
    )
        .prop_map(|(subtype, encoding, first, widths, w, name, mapped)| {
            let map = if mapped { "/ToUnicode 5 0 R" } else { "" };
            format!(
                "<< /Type /Font /Subtype {subtype} /BaseFont {name} /Encoding {encoding} /FirstChar {first} /Widths [{}] {map} \
                 /DescendantFonts [<< /Subtype /CIDFontType2 /BaseFont {name} /W [{}] >>] >>",
                widths.join(" "),
                w.join(" ")
            )
        })
}

proptest! {
    #![proptest_config(config())]

    /// The widths a page's fonts give their characters (read for a `.ai`'s text document) are read
    /// without a panic from hostile font dictionaries, `ToUnicode` maps of any text, and forms that
    /// draw themselves.
    #[test]
    // test-lint: allow only-weak fuzz test; is_ok on catch_quiet's result is the check that reading the widths did not panic
    fn pdf_font_widths_never_panic(
        fonts in prop::collection::vec(arb_width_font(), 1..4),
        cmap in prop::collection::vec(prop::sample::select(vec![
            "begincmap", "1 begincodespacerange", "<0000> <FFFF>", "<00> <FF>", "endcodespacerange", "2 beginbfchar", "<0001> <0041>",
            "<0002> <D800>", "<41> <FFFD>", "1 beginbfrange", "<0000> <FFFF> <0000>", "<FFFF> <0000> <0041>", "<0001> <0003> [<0041> <0042>]",
            "endbfrange", "endbfchar", "endcmap", "/Identity-H usecmap", "99999999999 beginbfchar",
        ]), 0..12),
    ) {
        let list: Vec<String> = fonts.iter().enumerate().map(|(i, f)| format!("/F{i} {f}")).collect();
        let map = cmap.join("\n");
        let form = format!(
            "<< /Type /XObject /Subtype /Form /BBox [0 0 1 1] /Resources << /Font << /F0 {} >> /XObject << /X0 6 0 R >> >> /Length 0 >>\nstream\n\nendstream",
            fonts[0]
        );
        let more = [format!("<< /Length {} >>\nstream\n{map}\nendstream", map.len() + 1).into_bytes(), form.into_bytes()];
        let pdf = handmade_pdf_with("", &format!("<< /Font << {} >> /XObject << /X0 6 0 R >> >>", list.join(" ")), "[0 0 100 100]", &more);
        let read = catch_quiet(|| vectorcraft_pdf::open_pdf(&pdf, None).ok().map(|o| o.page_widths()));
        prop_assert!(read.is_ok(), "{fonts:?} {cmap:?}: {read:?}");
    }
}

/// A dictionary value: one the reader reads, or one it skips over but can't parse (a name with a
/// broken `#` escape, a number with a stray `-`).
fn arb_dict_value() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec!["/Fine", "/#zz", "12-.5"])
}

/// A page's resources: `space` in the color space dictionary before a Separation space, `font`
/// in the font dictionary before a font, and a calculator function (`function`: plain, with
/// decode parameters the reader can't apply, or decoding past the cap) written as the shading's
/// function, or inside an array or a dictionary under `/Properties` (`held`). Returns the
/// resources and whether a file with them is refused.
fn unreadable_resources(space: &str, font: &str, function: &str, held: &str) -> (String, bool) {
    let program = deflated(b"{ dup 1 exch sub 0 }");
    let (function, refused) = match function {
        "Columns 0" => (calculator(&program, "/DecodeParms [null << /Predictor 2 /Columns 0 >>]"), true),
        "a huge Columns" => (calculator(&program, "/DecodeParms [null << /Predictor 12 /Colors 4 /Columns 99999999999 >>]"), true),
        "spaces past the cap" => (spaces_past_the_cap_once().to_string(), true),
        _ => (calculator(&program, ""), false),
    };
    let ramp = "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>";
    let (shaded, other) = match held {
        "in an array" => (ramp, format!("/Properties << /P0 [{function}] >>")),
        "in a dictionary" => (ramp, format!("/Properties << /P0 << /K {function} >> >>")),
        _ => (function.as_str(), String::new()),
    };
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 0 1 0] /N 1 >>";
    let resources = format!(
        "<< /ColorSpace << /A {space} /CS0 [/Separation /Gold /DeviceCMYK {tint}] >> \
         /Font << /A {font} /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
         /Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function {shaded} >> >> {other} >>"
    );
    (resources, refused)
}

proptest! {
    #![proptest_config(config())]

    /// A page that paints with each of [`unreadable_resources`] is imported without a panic. The
    /// file opens with its art, or is refused when its calculator function decodes past the cap or
    /// has decode parameters the reader can't apply.
    #[test]
    fn pdf_resources_the_reader_cannot_parse_never_panic(
        space in arb_dict_value(),
        font in arb_dict_value(),
        function in prop::sample::select(vec!["plain", "Columns 0", "a huge Columns", "spaces past the cap"]),
        held in prop::sample::select(vec!["as the shading's function", "in an array", "in a dictionary"]),
    ) {
        let (resources, refused) = unreadable_resources(space, font, function, held);
        let pdf = handmade_pdf("/CS0 cs 1 scn 0 0 50 50 re f BT /F1 12 Tf 10 60 Td (Hi) Tj ET /Sh0 sh", &resources, "[0 0 100 100]");
        let what = format!("{space} and {font}, a function ({function}) {held}");
        let mut read = None;
        survive(&what, || {
            let r = vectorcraft_pdf::import(&pdf);
            read = Some(r.as_ref().map(|d| d.layers.iter().any(|l| l.children().is_some_and(|c| !c.is_empty()))).map_err(ToString::to_string));
            r.ok()
        })?;
        // A function written in the page's resources goes by the page's object (#4366).
        let why = if function == "spaces past the cap" {
            "a stream in it (object 3) would decode to more than 256 MB"
        } else {
            "a stream in it (object 3) has decode parameters that can't be applied"
        };
        match read.expect("the import ran") {
            Ok(art) => prop_assert!(!refused && art, "{what}: opened (its art read: {art})"),
            Err(e) => prop_assert!(refused && e.contains(why), "{what}: {e}"),
        }
    }
}

/// A 4 × 4 gray (`n` 1) or RGB JPEG.
fn small_jpeg(n: usize) -> Vec<u8> {
    use vectorcraft_render::encode::jpeg::{ColorModel, JpegOptions, encode};
    let color_model = if n == 1 { ColorModel::Gray } else { ColorModel::Rgb };
    let px: Vec<u8> = (0..16 * n).map(|i| (i * 37) as u8).collect();
    encode(&px, 4, 4, 80, None, &JpegOptions { color_model, embed_icc: false, ..JpegOptions::default() }).unwrap()
}

proptest! {
    #![proptest_config(config())]

    /// A `DCTDecode` image in any color space, with or without a profile, mask or Decode array,
    /// holding a JPEG of either component count or a cut-short one, is imported and saved again
    /// without a panic.
    #[test]
    fn pdf_jpeg_images_in_any_color_space_never_panic(
        space in prop::sample::select(vec![
            "/DeviceRGB", "/DeviceGray", "/DeviceCMYK", "[/CalRGB << /WhitePoint [0.95 1 1.09] >>]", "[/CalGray << /WhitePoint [0.95 1 1.09] >>]",
            "[/ICCBased 6 0 R]", "[/Lab << /WhitePoint [0.95 1 1.09] >>]", "[/Indexed /DeviceRGB 1 <ff000000ff00>]", "/Nonsense", "[]",
        ]),
        n in prop::sample::select(vec![1u8, 3, 4, 0]),
        profile in prop::sample::select(vec!["gray", "rgb", "cut short", "garbage", "empty"]),
        components in prop::sample::select(vec![1usize, 3]),
        cut in prop::option::of(0usize..400),
        extra in prop::sample::select(vec!["", "/SMask 7 0 R", "/SMask 8 0 R", "/Mask [0 255 0 255 0 255]", "/Mask 7 0 R", "/Decode [1 0 1 0 1 0]", "/Decode [1 0]", "/SMask 5 0 R"]),
    ) {
        let icc = match profile {
            "gray" => vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GRAY).unwrap().to_vec(),
            "rgb" => vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap().to_vec(),
            "cut short" => vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap()[..200].to_vec(),
            "garbage" => (0..300u32).map(|i| (i * 7) as u8).collect(),
            _ => vec![],
        };
        let mut jpeg = small_jpeg(components);
        if let Some(c) = cut {
            jpeg.truncate(c);
        }
        let stream = |dict: &str, data: &[u8]| {
            let mut s = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
            s.extend_from_slice(data);
            s.extend_from_slice(b"\nendstream");
            s
        };
        let mask = "/Type /XObject /Subtype /Image /Width 2 /Height 2 /BitsPerComponent 8 /ColorSpace /DeviceGray";
        let more = [
            stream(&format!("/Type /XObject /Subtype /Image /Width 4 /Height 4 /BitsPerComponent 8 /Filter /DCTDecode /ColorSpace {space} {extra}"), &jpeg),
            stream(&format!("/N {n}"), &icc),
            stream(mask, &[0, 128, 255, 64]),
            stream(&format!("{mask} /Matte [0 0 0]"), &[0, 128, 255, 64]),
        ];
        let pdf = handmade_pdf_with("q 50 0 0 50 10 10 cm /Im0 Do Q q 20 0 0 20 70 70 cm /Im0 Do Q", "<< /XObject << /Im0 5 0 R >> >>", "[0 0 100 100]", &more);
        let what = format!("{space} N {n} ({profile}), a {components}-component JPEG cut at {cut:?}, {extra}");
        survive(&what, || vectorcraft_pdf::import(&pdf).ok())?;
    }
}

/// A page box with junk in it: inverted, empty, huge, NaN or outside the media box.
fn arb_box() -> impl Strategy<Value = Option<[f64; 4]>> {
    prop_oneof![
        Just(None),
        Just(Some([10.0, 10.0, 90.0, 90.0])),
        Just(Some([90.0, 90.0, 10.0, 10.0])),
        Just(Some([0.0, 0.0, 0.0, 0.0])),
        Just(Some([-1e308, -1e308, 1e308, 1e308])),
        Just(Some([f64::NAN, 0.0, 50.0, f64::INFINITY])),
        Just(Some([200.0, 200.0, 300.0, 300.0])),
    ]
}

proptest! {
    #![proptest_config(config())]

    /// Every page box, rotation, `UserUnit`, page pick, password and Crop To, through
    /// `document.open` and `document.pdfInfo` (with a thumbnail).
    #[test]
    fn pdf_import_options_never_panic(
        boxes in prop::collection::vec(arb_box(), 5),
        rotate in prop::sample::select(vec![0, 90, 180, 270, 45, -90, 1_000_000_000]),
        unit in prop::sample::select(vec!["", "10", "2.5", "1", "0", "-10", "0.001", "99999999999999999999", "/Ten", "(10)", "99 0 R", "huge"]),
        encrypt in any::<bool>(),
        password in prop::sample::select(vec!["", "pw", "wrong", "\u{0}\u{ff}"]),
        pages in prop::sample::select(vec!["1", "2", "1-2", "2-1", "0", "-", "1-", "all", "1,1,2", "99999999999999999999"]),
        crop in prop::sample::select(vec!["bounding", "art", "crop", "trim", "bleed", "media", "nope"]),
    ) {
        use vectorcraft_testkit::pdf::{PdfPage, pdf};
        // A `UserUnit` of 1 followed by 308 zeros (a PDF number has no exponent).
        let unit = if unit == "huge" { format!("1{}", "0".repeat(308)) } else { unit.to_string() };
        let page = PdfPage {
            media: boxes[0].unwrap_or([0.0, 0.0, 100.0, 100.0]),
            crop: boxes[1],
            bleed: boxes[2],
            trim: boxes[3],
            art: boxes[4],
            rotate,
            entries: if unit.is_empty() { String::new() } else { format!("/UserUnit {unit}") },
            ..PdfPage::new(0.0, 0.0, "0 0 1 rg 20 20 50 50 re f")
        };
        let bytes = pdf(&[page.clone(), page], encrypt.then_some("pw"));
        let b64 = vectorcraft_format::base64_encode(&bytes);
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            let p = json!({"name": "x.pdf", "dataBase64": b64, "pages": pages, "cropTo": crop, "password": password, "thumbnail": 1, "thumbnailSize": 64});
            let _ = no_panic(s.execute("document.pdfInfo", &p));
            if no_panic(s.execute("document.open", &p)).is_ok() {
                let d = (*s.doc().unwrap().doc).clone();
                survive("pdf options", || Some(d)).unwrap();
            }
        });
        r.map_err(|msg| TestCaseError::fail(format!("{pages} {crop} {rotate} {unit}: panicked: {msg}")))?;
    }
}

/// An XMP packet with every property File Info reads: arrays, language alternatives, attributes,
/// a qualified value, a URI value and dates.
const RICH_XMP: &str = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
    <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" \
    xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" \
    xmlns:xmpRights=\"http://ns.adobe.com/xap/1.0/rights/\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\" \
    xmlns:q=\"urn:example:qualifiers\" xmpRights:Marked=\"True\" xmp:ModifyDate=\"2026-10-06T09:00:00.5+05:30\">\
    <dc:creator><rdf:Seq><rdf:li rdf:parseType=\"Resource\"><rdf:value>Ada</rdf:value><q:role>Author</q:role></rdf:li><rdf:li>Grace</rdf:li></rdf:Seq></dc:creator>\
    <dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">A poster</rdf:li><rdf:li xml:lang=\"de\">Ein Plakat</rdf:li></rdf:Alt></dc:description>\
    <dc:subject><rdf:Bag><rdf:li>fair</rdf:li><rdf:li>print</rdf:li></rdf:Bag></dc:subject><pdf:Keywords>a, b; c</pdf:Keywords>\
    <dc:rights><rdf:Alt><rdf:li xml:lang=\"x-default\">(c) 2026 Ada</rdf:li></rdf:Alt></dc:rights>\
    <xmpRights:WebStatement rdf:resource=\"https://example.com/rights\"/><xmp:CreateDate>2026-10-05T14:03:00Z</xmp:CreateDate>\
    </rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>";

/// A PDF whose trailer names an information dictionary with the entries `info` and whose catalog's
/// metadata stream holds `xmp`.
fn file_info_pdf(info: &str, xmp: &str) -> Vec<u8> {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};
    let x = first_extra(1);
    let stream = format!("<< /Type /Metadata /Subtype /XML /Length {} >>\nstream\n{xmp}\nendstream", xmp.len());
    let dict = format!("<< {info} >>");
    let pdf = pdf_with_catalog(&[PdfPage::new(100.0, 100.0, "0 0 1 rg 10 10 50 50 re f")], &[&stream, &dict], &format!("/Metadata {x} 0 R "), None);
    // The trailer follows the cross-reference table, so a longer trailer moves no object.
    String::from_utf8(pdf).unwrap().replacen("/Root 1 0 R", &format!("/Root 1 0 R /Info {} 0 R", x + 1), 1).into_bytes()
}

/// The sample `pdf_file_info_never_panics` mutates opens with the File Info of its packet.
#[test]
fn the_file_info_sample_reaches_the_reader() {
    let pdf = file_info_pdf("/Author (Info author) /Subject (Info subject)", RICH_XMP);
    let mut s = vectorcraft_engine::Session::new();
    s.execute("document.open", &json!({"name": "x.ai", "dataBase64": vectorcraft_format::base64_encode(&pdf)})).unwrap();
    let info = s.execute("file.info", &json!({})).unwrap();
    assert_eq!((info["author"].as_str(), info["description"].as_str()), (Some("Ada, Grace"), Some("A poster")));
    assert_eq!((info["copyrightStatus"].as_str(), info["keywords"].clone()), (Some("copyrighted"), json!(["fair", "print"])));
    assert_eq!(info["copyrightUrl"].as_str(), Some("https://example.com/rights"));
}

proptest! {
    #![proptest_config(config())]

    /// File Info read on open: mutated XMP packets, some with elements nested deeply, and junk
    /// information dictionaries, opened as a PDF and as a `.ai`.
    #[test]
    fn pdf_file_info_never_panics(
        cut in 0usize..2_000,
        edits in prop::collection::vec((0usize..2_000, prop::sample::select(vec!['<', '>', '"', '/', ':', '-', '+', 'T', 'Z', '9', '0', '.', ' ', '&', ';', '=', '#'])), 0..10),
        info in prop::sample::select(vec![
            "",
            "/Author (Ada) /Subject (A poster) /Keywords (a;b,,c ;) /CreationDate (D:2026) /ModDate (D:20261005140300-08'30')",
            "/CreationDate (D:99999999999999+99'99') /ModDate (D:20261301) /Author 5 /Keywords [(a)]",
            "/Subject <FEFF00> /Author <FEFFD800> /Keywords <EFBBBF> /Title (\\377\\376)",
            "/CreationDate (D:00000101000000Z) /ModDate (D:99991231235959+23'59')",
        ]),
        nest in prop::sample::select(vec![0usize, 0, 0, 251, 100_000]),
    ) {
        // `nest` elements nested in one another around the packet.
        let xmp = format!("{}{}{}", "<a>".repeat(nest), mutate_text(RICH_XMP, cut, &edits), "</a>".repeat(nest));
        let pdf = file_info_pdf(info, &xmp);
        let b64 = vectorcraft_format::base64_encode(&pdf);
        let r = catch_quiet(|| {
            let _ = vectorcraft_pdf::file_info(&pdf, None);
            let mut s = vectorcraft_engine::Session::new();
            for name in ["x.pdf", "x.ai"] {
                let _ = no_panic(s.execute("document.open", &json!({"name": name, "dataBase64": b64})));
                let _ = no_panic(s.execute("file.info", &json!({})));
            }
        });
        r.map_err(|msg| TestCaseError::fail(format!("{info}: panicked: {msg}")))?;
    }
}

/// Hostile content over layers (optional content, one group off), soft masks, tiling patterns,
/// a patch mesh, an unextended shading and fonts: the import's own readings of the file.
fn rich_resources_pdf(content: &str, config: &str) -> Vec<u8> {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with_catalog};
    let x = first_extra(1);
    let stream = |dict: &str, data: &str| format!("<< {dict} /Length {} >>\nstream\n{data}\nendstream", data.len());
    let extra = [
        "<< /Type /OCG /Name (A) >>".to_string(),
        "<< /Type /OCG /Name <FEFF> /Usage << /Print << /PrintState /OFF >> >> >>".to_string(),
        stream(
            "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB /I true /K true >>",
            "1 g 0 0 50 50 re f /OC /MC0 BDC 0 g 0 0 5 5 re f EMC",
        ),
        stream(
            "/PatternType 1 /PaintType 2 /TilingType 1 /BBox [0 0 1e-9 10] /XStep 0.001 /YStep 10 /Resources << >>",
            "0 0 5 5 re f /P0 scn 0 0 1 1 re f",
        ),
        stream(
            "/ShadingType 6 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 255 0 255 0 1 0 1 0 1] /Filter /ASCIIHexDecode",
            "000A0A0A250A3F0A5A255A3F5A5A5A5A3F5A255A0A3F0A250AFF000000FF000000FFFFFFFF>",
        ),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /OC 6 0 R", "/X0 Do"),
    ];
    let (a, b, form, pat, mesh, hidden) = (x, x + 1, x + 2, x + 3, x + 4, x + 5);
    let resources = format!(
        "/Properties << /MC0 {a} 0 R /MC1 {b} 0 R >> /XObject << /X0 {form} 0 R /X1 {hidden} 0 R >> /Pattern << /P0 {pat} 0 R >> /Shading << /Sh0 {mesh} 0 R /Sh1 << /ShadingType 3 /ColorSpace /DeviceGray /Coords [50 50 0 50 50 40] /Extend [false false] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >> /ExtGState << /GS0 << /OP true /OPM 1 /SMask << /Type /Mask /S /Luminosity /G {form} 0 R /BC [1] /TR << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> >> >> /GS1 << /OP true /op false /SMask << /Type /Mask /S /Alpha /G {form} 0 R >> >> /GS2 << /OP 7 /op (x) /OPM -3 >> /GS3 << /op true >> >> /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /ABCDEF+Odd-Name,Bold >> >> /ColorSpace << /CS0 [/Pattern /DeviceRGB] /CS1 [/Separation /A /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 1] /N 1 >>] /CS2 [/Separation /B /DeviceRGB << /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 1] /N 1 >>] >>"
    );
    let catalog = format!("/OCProperties << /OCGs [{a} 0 R {b} 0 R 99 0 R] /D << {} >> >> ", config.replace("{B}", &format!("{b} 0 R")));
    let extra: Vec<&str> = extra.iter().map(String::as_str).collect();
    pdf_with_catalog(&[PdfPage { resources, ..PdfPage::new(100.0, 100.0, content) }], &extra, &catalog, None)
}

fn arb_rich_op() -> impl Strategy<Value = String> {
    prop_oneof![
        arb_pdf_op(),
        prop::sample::select(vec![
            "/OC /MC0 BDC",
            "/OC /MC1 BDC",
            "/OC /Nope BDC",
            "/Span << /MCID 3 >> BDC",
            "/X BMC",
            "EMC",
            "/X0 Do",
            "/X1 Do",
            "/GS0 gs",
            "/GS1 gs",
            // Overprint (#1388): set, malformed, and for fills alone.
            "/GS2 gs",
            "/GS3 gs",
            "/CS0 cs 1 0 0 /P0 scn",
            "/Pattern cs /P0 scn",
            // Inks with the same values and other names: set, and a pattern set in one.
            "/CS1 cs 1 scn",
            "/CS2 cs 0.5 scn",
            "/CS2 CS 1 SCN",
            "/CS1 cs /P0 scn",
            "/Sh0 sh",
            "/Sh1 sh",
            "BT /F1 12 Tf 10 10 Td (Hi there) Tj [(a) -900 (b)] TJ ET",
            // Lines wrapped in a frame, digits set apart by gaps, glyph outlines stroked (#508).
            "BT /F1 10 Tf 10 80 Td (Wrapped line ) Tj 0 -12 Td (and its next ) Tj 0 -12 Td (end.) Tj ET",
            "BT /F1 10 Tf 10 40 Td (3) Tj 20 0 Td (5331) Tj 40 0 Td (0106) Tj ET",
            "0.5 w 10 10 m 14 18 l 18 10 l h S",
            "7 Tr",
            "q 10 10 50 50 re W n",
            "Q",
            "0 0 100 100 re f",
            "10 10 20 20 re B",
        ])
        .prop_map(String::from),
    ]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn pdf_layers_masks_patterns_and_text_never_panic(
        ops in prop::collection::vec(arb_rich_op(), 0..40),
        config in prop::sample::select(vec!["/OFF [{B}]", "/BaseState /OFF", "/BaseState /Unchanged /ON [{B}] /Locked [{B}]", "", "/OFF {B}"]),
        layers in any::<bool>(),
        outlines in any::<bool>(),
    ) {
        let bytes = rich_resources_pdf(&ops.join("\n"), config);
        let opts = vectorcraft_pdf::ImportOptions {
            layers,
            text_as: if outlines { vectorcraft_pdf::TextAs::Outlines } else { vectorcraft_pdf::TextAs::Text },
            ..Default::default()
        };
        survive(&ops.join(" "), || vectorcraft_pdf::import_with_report(&bytes, &opts).ok().map(|r| r.document))?;
    }
}

// ---------- library files ----------

/// The `data` of a library file `cmd` writes for the rich document.
fn saved(cmd: &str, params: Value) -> String {
    rich_session().execute(cmd, &params).unwrap()["data"].as_str().unwrap().to_string()
}

/// `r`, after failing the case if the command panicked. The engine's guard reports a panic as
/// `EngineError::Internal`.
fn no_panic(r: Result<Value, vectorcraft_engine::EngineError>) -> Result<Value, vectorcraft_engine::EngineError> {
    if let Err(vectorcraft_engine::EngineError::Internal { cmd, msg }) = &r {
        panic!("{cmd} panicked: {msg}");
    }
    r
}

/// Library file `data` loaded with `load`; what it holds is then used on the rich document
/// (`then`, given the load's result), which renders and exports.
fn survive_library(what: &str, load: &str, data: &str, then: impl FnOnce(&mut vectorcraft_engine::Session, &Value)) -> Result<(), TestCaseError> {
    survive(what, || {
        let mut s = rich_session();
        let r = no_panic(s.execute(load, &json!({"data": data, "name": "fuzz"}))).ok()?;
        then(&mut s, &r);
        Some((*s.doc().ok()?.doc).clone())
    })
}

fn swatches(what: &str, data: &str) -> Result<(), TestCaseError> {
    survive_library(what, "swatch.library.load", data, |s, r| {
        let _ = no_panic(s.execute("swatch.library.add", &json!({"library": r["library"], "apply": "fill"})));
    })
}

fn styles(what: &str, data: &str) -> Result<(), TestCaseError> {
    survive_library(what, "graphicStyle.loadLibrary", data, |s, r| {
        let _ = no_panic(s.execute("select.all", &json!({})));
        let _ = no_panic(s.execute("graphicStyle.addFromLibrary", &json!({"library": r["library"], "apply": true})));
    })
}

/// A document with type and a character and a paragraph style, saved as pretty native text: what
/// Load All Styles reads.
fn saved_text_styles() -> String {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let mut s = vectorcraft_engine::Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Styled"})).unwrap();
        s.execute("charStyle.new", &json!({"name": "Lead", "attrs": {"size": 30, "tracking": 50, "underline": true, "leading": 36}})).unwrap();
        s.execute("paraStyle.new", &json!({"name": "Centered", "attrs": {"justify": "Center", "space_after": 6, "hyphenate": true}})).unwrap();
        let options = vectorcraft_format::SaveOptions { version: 2, pretty: true, ..vectorcraft_format::SaveOptions::default() };
        let text = String::from_utf8(vectorcraft_format::save_with(&s.doc().unwrap().doc, &options).unwrap()).unwrap();
        // Undamaged, it loads both styles.
        let r = rich_session().execute("textStyle.loadAll", &json!({"data": text, "name": "fuzz.vectorcraft"})).unwrap();
        assert_eq!((&r["charStyles"]["added"], &r["paraStyles"]["added"]), (&json!(["Lead"]), &json!(["Centered"])));
        text
    })
    .clone()
}

/// Native file text `data`'s styles loaded into the rich document by Load All Styles, and each
/// style it added applied to all of its type.
fn text_styles(what: &str, data: &str) -> Result<(), TestCaseError> {
    survive(what, || {
        let mut s = rich_session();
        let r = no_panic(s.execute("textStyle.loadAll", &json!({"data": data, "name": "fuzz.vectorcraft"}))).ok()?;
        let _ = no_panic(s.execute("select.all", &json!({})));
        for (list, kind) in [("charStyles", "charStyle"), ("paraStyles", "paraStyle")] {
            for name in r[list]["added"].as_array().into_iter().flatten() {
                let _ = no_panic(s.execute(&format!("{kind}.apply"), &json!({"name": name})));
            }
        }
        Some((*s.doc().ok()?.doc).clone())
    })
}

/// Libraries panel library file `data` imported, then each kind's first item used on the rich
/// document, moved into its first group and next to its kind's last item, two color themes added
/// to the swatches, a colour and the selection added into that group next to the first ones, the
/// group moved and deleted, the library exported (#926), and all its items copied and moved to
/// other libraries.
fn libraries(what: &str, data: &str) -> Result<(), TestCaseError> {
    survive_library(what, "library.import", data, |s, r| {
        let lib = r["id"].clone();
        let Ok(got) = no_panic(s.execute("library.get", &json!({"library": lib}))) else { return };
        let _ = no_panic(s.execute("select.all", &json!({})));
        for (list, kind, key) in [
            ("graphics", "graphic", "id"),
            ("colors", "fillColor", "name"),
            ("colorThemes", "colorTheme", "name"),
            ("gradients", "fillGradient", "name"),
            ("patterns", "fillPattern", "name"),
            ("charStyles", "charStyle", "name"),
            ("paraStyles", "paraStyle", "name"),
            ("texts", "text", "name"),
        ] {
            if let Some(item) = got[list].get(0) {
                let _ = no_panic(s.execute("library.use", &json!({"library": lib, "kind": kind, "item": item[key]})));
                // Opened for editing, changed and saved back into the library, then closed.
                let edit = match kind {
                    "graphic" => Some(("library.editGraphic", "shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5}))),
                    "text" => Some(("library.editText", "text.setText", json!({"text": "Edited"}))),
                    _ => None,
                };
                if let Some((open, change, params)) = edit
                    && no_panic(s.execute(open, &json!({"library": lib, "item": item[key]}))).is_ok()
                {
                    let _ = no_panic(s.execute("select.all", &json!({})));
                    let _ = no_panic(s.execute(change, &params));
                    let _ = no_panic(s.execute("document.save", &json!({})));
                    let closed = no_panic(s.execute("file.close", &json!({})));
                    assert!(closed.is_ok(), "the {kind}'s document closes: {closed:?}");
                }
                let to = json!({"library": lib, "kind": kind, "item": item[key], "group": got["groups"][0]["name"]});
                let _ = no_panic(s.execute("library.moveItem", &to));
                // Next to the last item of its kind, whatever group that is in.
                let last = got[list].as_array().and_then(|a| a.last()).map(|v| v[key].clone()).unwrap_or_default();
                for side in ["before", "after"] {
                    let _ = no_panic(s.execute("library.moveItem", &json!({"library": lib, "kind": kind, "item": item[key], side: last})));
                }
            }
        }
        for theme in got["colorThemes"].as_array().into_iter().flatten().take(2) {
            let _ = no_panic(s.execute("library.addToSwatches", &json!({"library": lib, "item": theme["name"]})));
        }
        // Added where the panel drops it: into the first group, next to the first colour and graphic.
        let group = &got["groups"][0]["name"];
        let to = json!({"library": lib, "kind": "fillColor", "color": "#123456", "group": group, "after": got["colors"][0]["name"]});
        let _ = no_panic(s.execute("library.add", &to));
        let _ = no_panic(s.execute("library.add", &json!({"library": lib, "kind": "graphic", "group": group, "before": got["graphics"][0]["id"]})));
        if let Some(g) = got["groups"].get(0) {
            for to in [0, 1, 1_000_000] {
                let _ = no_panic(s.execute("library.moveGroup", &json!({"library": lib, "group": g["name"], "to": to})));
            }
            let _ = no_panic(s.execute("library.deleteGroup", &json!({"library": lib, "group": g["name"]})));
        }
        let _ = no_panic(s.execute("library.export", &json!({"library": lib})));
        // Every item copied to another library, twice, then moved to a third one and deleted there.
        let items = [
            ("graphics", "graphic", "id"),
            ("colors", "color", "name"),
            ("colorThemes", "colorTheme", "name"),
            ("gradients", "gradient", "name"),
            ("patterns", "pattern", "name"),
            ("charStyles", "charStyle", "name"),
            ("paraStyles", "paraStyle", "name"),
        ];
        let items: Vec<Value> = items
            .into_iter()
            .flat_map(|(list, kind, key)| got[list].as_array().into_iter().flatten().map(move |v| json!({"kind": kind, "item": v[key]})))
            .collect();
        let mut made = [Value::Null, Value::Null];
        for made in &mut made {
            *made = s.execute("library.create", &json!({"name": "To"})).map(|r| r["id"].clone()).unwrap_or_default();
        }
        for (command, to) in [("library.copyItems", 0), ("library.copyItems", 0), ("library.moveItems", 1)] {
            let _ = no_panic(s.execute(command, &json!({"library": lib, "items": items, "to": made[to]})));
        }
        let _ = no_panic(s.execute("library.removeItem", &json!({"library": made[1], "items": items})));
    })
}

/// A Libraries panel library of the rich document's first object (a graphic) and its gradient, a
/// colour, a color theme with a tint of a spot ink, a pattern, its type's character and paragraph
/// styles, a text item and a group, exported, made once.
fn saved_library() -> String {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        let mut s = rich_session();
        s.execute("library.create", &json!({"name": "Fuzz"})).unwrap();
        let first = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id.0;
        let g = s.execute("library.add", &json!({"kind": "graphic", "ids": [first]})).unwrap()["id"].clone();
        s.execute("library.add", &json!({"kind": "fillColor", "color": "#336699"})).unwrap();
        s.execute("swatch.new", &json!({"name": "Fuzz ink", "color": "#cc3300", "spot": true})).unwrap();
        s.execute("swatch.newGroup", &json!({"name": "Theme", "colors": ["#336699", {"swatch": "Fuzz ink", "tint": 40}]})).unwrap();
        s.execute("library.add", &json!({"kind": "colorTheme", "colorGroup": "Theme"})).unwrap();
        s.execute("library.add", &json!({"kind": "fillGradient", "ids": [first]})).unwrap();
        s.execute("select.set", &json!({"ids": [first]})).unwrap();
        s.execute("object.pattern.make", &json!({"name": "Tiles", "width": 200, "height": 150})).unwrap();
        s.execute("object.pattern.done", &json!({})).unwrap();
        s.execute("library.add", &json!({"kind": "fillPattern", "swatch": "Tiles"})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
        for kind in ["charStyle", "paraStyle"] {
            s.execute("library.add", &json!({"kind": kind})).unwrap();
        }
        let type_object = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Fuzz\ntext"})).unwrap()["id"].clone();
        s.execute("library.add", &json!({"kind": "text", "ids": [type_object]})).unwrap();
        s.execute(
            "library.createGroup",
            &json!({"name": "Logos", "items": [{"kind": "graphic", "item": g}, {"kind": "fillColor", "item": "#336699"}]}),
        )
        .unwrap();
        s.execute("library.export", &json!({})).unwrap()["data"].as_str().unwrap().to_string()
    })
    .clone()
}

fn flattener_presets(what: &str, data: &str) -> Result<(), TestCaseError> {
    survive_library(what, "flattener.presets.import", data, |s, r| {
        let _ = no_panic(s.execute("select.all", &json!({})));
        if let Some(name) = r["imported"].get(0) {
            let _ = no_panic(s.execute("flattener.preview", &json!({"preset": name, "highlight": "allAffected"})));
            let _ = no_panic(s.execute("object.flattenTransparency", &json!({"preset": name, "lineArtPpi": 36, "gradientPpi": 36})));
        }
    })
}

fn export_presets(what: &str, data: &str) -> Result<(), TestCaseError> {
    survive_library(what, "document.exportPresets.import", data, |s, r| {
        if let Some(name) = r["imported"].get(0) {
            let _ = no_panic(s.execute("assets.settings.set", &json!({"exportPreset": name})));
            let _ = no_panic(s.execute("document.exportPresets.export", &json!({"names": [name]})));
            let _ = no_panic(s.execute("document.exportForScreens", &json!({"exportPreset": name, "range": "1"})));
        }
    })
}

/// Swatch exchange (`.ase`) bytes loaded as a swatch library, then added to the rich document.
fn swatch_exchange(what: &str, bytes: &[u8]) -> Result<(), TestCaseError> {
    survive(what, || {
        let mut s = rich_session();
        let load = json!({"dataBase64": vectorcraft_format::base64_encode(bytes), "name": "fuzz.ase"});
        let r = no_panic(s.execute("swatch.library.load", &load)).ok()?;
        let _ = no_panic(s.execute("swatch.library.add", &json!({"library": r["library"], "apply": "fill"})));
        Some((*s.doc().ok()?.doc).clone())
    })
}

/// The rich document's swatches with a CMYK spot color and a global Lab color added, saved as a
/// swatch exchange file, made once.
fn saved_ase() -> Vec<u8> {
    static ASE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    ASE.get_or_init(|| {
        let mut s = rich_session();
        s.execute("swatch.new", &json!({"name": "Ink", "color": {"c": 1, "m": 0.5, "y": 0, "k": 0.2}, "spot": true})).unwrap();
        s.execute("swatch.new", &json!({"name": "Clay", "color": {"l": 50, "a": 20, "b": -30}, "global": true})).unwrap();
        let r = s.execute("swatch.library.save", &json!({"format": "ase"})).unwrap();
        vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
    })
    .clone()
}

/// A random swatch exchange block (type, body). The body holds a name, a color model when the block
/// is a color, and random bytes for the rest.
fn arb_ase_block() -> impl Strategy<Value = (u16, Vec<u8>)> {
    let kind = prop::sample::select(vec![0xC001u16, 0xC002, 0x0001, 0x0042]);
    let model = prop::sample::select(vec![*b"RGB ", *b"CMYK", *b"LAB ", *b"Gray", *b"HSB "]);
    (kind, "[ -~]{0,8}", model, prop::collection::vec(any::<u8>(), 0..24)).prop_map(|(kind, name, model, rest)| {
        let units: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let mut body = (units.len() as u16).to_be_bytes().to_vec();
        body.extend(units.iter().flat_map(|u| u.to_be_bytes()));
        if kind == 0x0001 {
            body.extend(model);
        }
        body.extend(rest);
        (kind, body)
    })
}

/// Characters that break JSON and GPL palettes.
fn arb_edit() -> impl Strategy<Value = (usize, char)> {
    (0usize..20_000, prop::sample::select(vec!['{', '}', '[', ']', '"', ':', ',', '-', '9', 'e', '.', ' ', '\n', '#', 'n', 'x', '\t']))
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn library_garbage_never_panics(s in ".{0,300}", head in prop::sample::select(vec!["", "GIMP Palette\n","{\"format\": \"vcswatches\", ", "{\"format\": \"vcstyles\", ", "{\"format\": \"vcflattener\", ", "{\"format\": \"vcexportpresets\", ", "{\"name\": \"L\", "])) {
        let data = format!("{head}{s}");
        swatches("swatch library garbage", &data)?;
        styles("style library garbage", &data)?;
        flattener_presets("flattener preset garbage", &data)?;
        export_presets("export preset garbage", &data)?;
        libraries("library garbage", &data)?;
    }

    #[test]
    fn mutated_swatch_libraries_never_panic(cut in 0usize..20_000, edits in prop::collection::vec(arb_edit(), 0..10), gpl in any::<bool>()) {
        let text = saved("swatch.library.save", json!({"format": if gpl { "gpl" } else { "vcswatches" }}));
        swatches("mutated swatch library", &mutate_text(&text, cut, &edits))?;
    }

    #[test]
    fn mutated_style_libraries_never_panic(cut in 0usize..20_000, edits in prop::collection::vec(arb_edit(), 0..10)) {
        let text = saved("graphicStyle.saveLibrary", json!({}));
        styles("mutated style library", &mutate_text(&text, cut, &edits))?;
    }

    #[test]
    fn mutated_text_style_files_never_panic(cut in 0usize..20_000, edits in prop::collection::vec(arb_edit(), 0..10)) {
        text_styles("mutated text styles", &mutate_text(&saved_text_styles(), cut, &edits))?;
    }

    #[test]
    fn mutated_flattener_presets_never_panic(cut in 0usize..5_000, edits in prop::collection::vec(arb_edit(), 0..10)) {
        let text = saved("flattener.presets.export", json!({"names": ["high", "medium", "low"]}));
        flattener_presets("mutated flattener presets", &mutate_text(&text, cut, &edits))?;
    }

    #[test]
    fn mutated_export_presets_never_panic(cut in 0usize..5_000, edits in prop::collection::vec(arb_edit(), 0..10)) {
        let text = saved("document.exportPresets.export", json!({"names": ["Logo Package", "Print-Ready PDF"]}));
        export_presets("mutated export presets", &mutate_text(&text, cut, &edits))?;
    }

    #[test]
    fn mutated_libraries_never_panic(keep in 0.0f64..1.2, edits in prop::collection::vec(arb_edit(), 0..10)) {
        // Cut anywhere in the file (whole most of the time), the edits anywhere in it.
        let text = saved_library();
        let cut = (text.chars().count() as f64 * keep) as usize;
        libraries("mutated library", &mutate_text(&text, cut, &edits))?;
    }

    #[test]
    fn swatch_exchange_garbage_never_panics(blocks in prop::collection::vec(arb_ase_block(), 0..12), tail in prop::collection::vec(any::<u8>(), 0..16)) {
        let mut bytes = b"ASEF\0\x01\0\0".to_vec();
        bytes.extend((blocks.len() as u32).to_be_bytes());
        for (kind, body) in &blocks {
            bytes.extend(kind.to_be_bytes());
            bytes.extend((body.len() as u32).to_be_bytes());
            bytes.extend(body);
        }
        bytes.extend(tail);
        swatch_exchange("swatch exchange garbage", &bytes)?;
    }

    #[test]
    fn mutated_swatch_exchange_files_never_panic(cut in prop::option::of(0usize..200), edits in prop::collection::vec((0usize..200, any::<u8>()), 0..12)) {
        let mut bytes = vectorcraft_testkit::ase::sample();
        for (at, b) in edits {
            let n = bytes.len();
            bytes[at % n] = b;
        }
        if let Some(cut) = cut {
            bytes.truncate(cut);
        }
        swatch_exchange("mutated swatch exchange file", &bytes)?;
    }

    #[test]
    fn mutated_saved_swatch_exchange_files_never_panic(cut in prop::option::of(0usize..4_000), edits in prop::collection::vec((0usize..4_000, any::<u8>()), 0..12)) {
        let mut bytes = saved_ase();
        for (at, b) in edits {
            let n = bytes.len();
            bytes[at % n] = b;
        }
        if let Some(cut) = cut {
            bytes.truncate(cut);
        }
        swatch_exchange("mutated saved swatch exchange file", &bytes)?;
    }
}

// ---------- data set CSV files ----------

/// A document with a text, a visibility and a graph variable, each bound to an object, and two
/// data sets.
fn merge_session() -> vectorcraft_engine::Session {
    let mut s = vectorcraft_engine::Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = |r: Value| r["id"].as_u64().unwrap();
    let t = id(s.execute("text.create", &json!({"x": 10, "y": 10, "text": "One"})).unwrap());
    let r = id(s.execute("shape.rectangle", &json!({"x": 10, "y": 40, "width": 50, "height": 40})).unwrap());
    let graph = json!({"type": "column", "x": 80, "y": 10, "width": 100, "height": 80, "csv": ",Sales\nA,1\nB,2"});
    let g = id(s.execute("graph.create", &graph).unwrap());
    for (name, kind, object) in [("Title", "text", t), ("Show", "visibility", r), ("Chart", "graph", g)] {
        s.execute("variable.define", &json!({"name": name, "kind": kind})).unwrap();
        s.execute("variable.bind", &json!({"variable": name, "ids": [object]})).unwrap();
    }
    s.execute("dataset.new", &json!({"name": "A", "values": {"Title": "Two, \"quoted\"\nlines", "Show": true, "Chart": ",Q\nX,3"}})).unwrap();
    s.execute("dataset.new", &json!({"name": "B", "values": {"Title": " padded ", "Show": false}})).unwrap();
    s
}

/// [`merge_session`]'s data sets exported as CSV, made once.
fn saved_datasets() -> String {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| merge_session().execute("dataset.export", &json!({})).unwrap()["csv"].as_str().unwrap().to_string()).clone()
}

/// `dataset.import` with `params` on [`merge_session`]'s document, the first three data sets it
/// read selected in turn and every data set exported again; the document then renders and exports.
fn datasets(what: &str, params: Value) -> Result<(), TestCaseError> {
    survive(what, || {
        let mut s = merge_session();
        if let Ok(r) = no_panic(s.execute("dataset.import", &params)) {
            for name in r["names"].as_array().into_iter().flatten().take(3) {
                let _ = no_panic(s.execute("dataset.select", &json!({"name": name})));
            }
        }
        let _ = no_panic(s.execute("dataset.export", &json!({})));
        Some((*s.doc().ok()?.doc).clone())
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn dataset_csv_garbage_never_panics(s in ".{0,300}", head in prop::sample::select(vec!["", "name,Title,Show,Chart\n", "Title\tShow\tChart\n", "name\tTitle\n", "Show,Chart\n", "name,#Show,@Photo,New\n", "#Shown\t@Title\tChart\n", "name,%Chart,#\n"])) {
        datasets("data set CSV garbage", json!({"csv": format!("{head}{s}")}))?;
    }

    #[test]
    fn prefixed_dataset_headers_never_panic(
        cells in prop::collection::vec((prop::sample::select(vec!["", "#", "@", "%", "#@", " # "]), "[A-Za-z #@%\"]{0,8}"), 1..8),
        tabs in any::<bool>(),
        body in ".{0,200}",
    ) {
        let sep = if tabs { "\t" } else { "," };
        let header: Vec<String> = cells.iter().map(|(prefix, name)| format!("{prefix}{name}")).collect();
        datasets("prefixed data set CSV header", json!({"csv": format!("{}\n{body}", header.join(sep))}))?;
    }

    #[test]
    fn dataset_csv_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        datasets("data set CSV bytes", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes)}))?;
    }

    #[test]
    fn mutated_dataset_csvs_never_panic(cut in 0usize..200, edits in prop::collection::vec(arb_edit(), 0..10), tabs in any::<bool>()) {
        let text = saved_datasets();
        let text = if tabs { text.replace(',', "\t") } else { text };
        datasets("mutated data set CSV", json!({"csv": mutate_text(&text, cut, &edits)}))?;
    }
}

// ---------- variable library XML files ----------

/// A variable library written from its public grammar: two text variables (`Title` is a
/// variable of [`merge_session`]'s document), a variable of another kind and two data sets.
const VARIABLE_LIBRARY: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
<!DOCTYPE svg [\n<!ENTITY ns_vars \"http://ns.adobe.com/Variables/1.0/\">\n<!ENTITY ns_custom \"http://ns.adobe.com/GenericCustomNamespace/1.0/\">\n]>\n\
<svg>\n<variableSets xmlns=\"&ns_vars;\">\n<variableSet varSetName=\"binding1\" locked=\"none\">\n<variables>\n\
<variable varName=\"Title\" trait=\"textcontent\"></variable>\n<variable varName=\"Note\" trait=\"textcontent\"></variable>\n\
<variable varName=\"Show\" trait=\"other\"></variable>\n</variables>\n\
<v:sampleDataSets xmlns:v=\"&ns_vars;\" xmlns=\"&ns_custom;\">\n\
<v:sampleDataSet dataSetName=\"A\">\n<Title><p>One</p><p>Two &amp; three</p></Title>\n<Note><p>x</p></Note>\n<Show><p>true</p></Show>\n</v:sampleDataSet>\n\
<v:sampleDataSet dataSetName=\"C\">\n<Title><p>Four</p></Title>\n<Note></Note>\n</v:sampleDataSet>\n\
</v:sampleDataSets>\n</variableSet>\n</variableSets>\n</svg>\n";

/// `variable.loadLibrary` with `params` on [`merge_session`]'s document, the first three data sets
/// it read selected in turn and every data set exported; the document then renders and exports.
fn variable_library(what: &str, params: Value) -> Result<(), TestCaseError> {
    survive(what, || {
        let mut s = merge_session();
        if let Ok(r) = no_panic(s.execute("variable.loadLibrary", &params)) {
            for name in r["names"].as_array().into_iter().flatten().take(3) {
                let _ = no_panic(s.execute("dataset.select", &json!({"name": name})));
            }
        }
        let _ = no_panic(s.execute("dataset.export", &json!({})));
        Some((*s.doc().ok()?.doc).clone())
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    // test-lint: allow no-assertion fuzz test; variable_library fails the case when loading, selecting, rendering or exporting panics
    fn variable_library_garbage_never_panics(s in ".{0,300}", head in prop::sample::select(vec![
        "",
        "<variableSets>",
        "<variableSets><variableSet><variables><variable varName=\"Title\" trait=\"textcontent\"/></variables><sampleDataSets><sampleDataSet dataSetName=\"A\">",
        "<variableSets><variableSet><variables><variable varName=\"Title\" trait=\"textcontent\"/></variables><sampleDataSets><sampleDataSet dataSetName=\"A\"><Title><p>",
        "<!DOCTYPE svg [<!ENTITY a \"",
    ])) {
        variable_library("variable library garbage", json!({"xml": format!("{head}{s}")}))?;
    }

    #[test]
    // test-lint: allow no-assertion fuzz test; variable_library fails the case when loading, selecting, rendering or exporting panics
    fn variable_library_bytes_never_panic(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        variable_library("variable library bytes", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes)}))?;
    }

    /// The library cut short and with characters replaced, then with `nest` elements nested in one
    /// another inside its `svg` element.
    #[test]
    // test-lint: allow no-assertion fuzz test; variable_library fails the case when loading, selecting, rendering or exporting panics
    fn mutated_variable_libraries_never_panic(
        cut in 0usize..1_200,
        edits in prop::collection::vec((0usize..1_200, prop::sample::select(vec!['<', '>', '"', '/', '=', '&', ';', '!', '[', ']', 'p', 'x', ' '])), 0..10),
        nest in prop::sample::select(vec![0usize, 0, 0, 240, 100_000]),
    ) {
        let xml = mutate_text(VARIABLE_LIBRARY, cut, &edits);
        let xml = xml.replacen("<svg>", &format!("<svg>{}", "<a>".repeat(nest)), 1).replacen("</svg>", &format!("{}</svg>", "</a>".repeat(nest)), 1);
        variable_library("mutated variable library", json!({"xml": xml}))?;
    }
}

// ---------- shortcut sets ----------

/// Shortcut set `bytes` read with `shortcutSet.read`, with import matches saved to annotate it: an
/// error, or a set within the caps.
fn shortcut_set(bytes: &[u8]) -> Result<(), TestCaseError> {
    let mut s = vectorcraft_engine::Session::new();
    let matches = json!([
        {"kind": "name", "name": "A", "target": "edit.undo"},
        {"kind": "key", "name": "1", "target": "K"},
        {"kind": "modifiers", "name": "-1", "target": "Cmd"},
    ]);
    s.execute("importMatches.set", &json!({ "matches": matches })).unwrap();
    let read = json!({"dataBase64": vectorcraft_format::base64_encode(bytes), "name": "fuzz.kys"});
    if let Ok(r) = no_panic(s.execute("shortcutSet.read", &read)) {
        prop_assert!(r["entries"].as_array().map_or(0, Vec::len) <= 20_000);
        prop_assert!(r["unread"].as_array().map_or(0, Vec::len) <= 1000);
    }
    Ok(())
}

/// A token of a text shortcut set: a name (escaped spaces), a field, an integer of any size and sign,
/// a brace, a lone backslash, a line end, NUL or bytes that aren't UTF-8.
fn arb_kys_token() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        "[A-Za-z ]{0,12}".prop_map(|n| format!("/{}", n.replace(' ', "\\ ")).into_bytes()),
        prop::sample::select(vec!["/Key", "/Modifiers", "/Context", "/Represent"]).prop_map(|f| f.as_bytes().to_vec()),
        any::<i64>().prop_map(|n| n.to_string().into_bytes()),
        Just(b"99999999999999999999999".to_vec()),
        prop::sample::select(vec!["{", "}", "\\", "\r\n", "\r", "\n"]).prop_map(|t| t.as_bytes().to_vec()),
        prop::sample::select(vec![vec![0u8], vec![0xFF, 0xFE], vec![0xC3]]),
    ]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn shortcut_set_garbage_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..600), head in any::<bool>()) {
        let mut data = if head { b"/Menus {".to_vec() } else { vec![] };
        data.extend(bytes);
        shortcut_set(&data)?;
    }

    #[test]
    fn hostile_shortcut_sets_never_panic(tokens in prop::collection::vec(arb_kys_token(), 0..200), sep in prop::sample::select(vec![" ", "", "\t"])) {
        let mut data = b"/Menus {".to_vec();
        for t in tokens {
            data.extend(sep.as_bytes());
            data.extend(t);
        }
        shortcut_set(&data)?;
    }
}

/// A shortcut set past any cap (nesting, entries, name length, file size) is read up to it and
/// marked truncated.
#[test]
fn shortcut_sets_past_the_caps_are_truncated() {
    let read = |text: String| vectorcraft_engine::Session::new().execute("shortcutSet.read", &json!({ "data": text })).unwrap();
    let deep = format!("/Menus {{ {} /K {{ /Key 1 }} }}", "/A { ".repeat(40));
    let many = format!("/Menus {{ {} }}", "/E { /Key 1 } ".repeat(20_001));
    let long = format!("/Menus {{ /{} {{ /Key 1 }} }}", "n".repeat(2000));
    let big = format!("/Menus {{ /E {{ /Key 1 }} {} }}", " ".repeat(4 << 20));
    for text in [deep, many, long, big] {
        assert_eq!(read(text)["truncated"], true);
    }
}

// ---------- action sets ----------

/// Action set `bytes` read with `actionSet.read`: an error, or a set within the caps.
fn action_set(bytes: &[u8]) -> Result<(), TestCaseError> {
    let read = json!({"dataBase64": vectorcraft_format::base64_encode(bytes), "name": "fuzz.aia"});
    if let Ok(r) = no_panic(vectorcraft_engine::Session::new().execute("actionSet.read", &read)) {
        let actions = r["actions"].as_array().cloned().unwrap_or_default();
        prop_assert!(actions.len() <= 1000);
        prop_assert!(actions.iter().all(|a| a["steps"].as_array().map_or(0, Vec::len) <= 10_000));
        prop_assert!(actions.iter().map(|a| a["steps"].as_array().map_or(0, Vec::len)).sum::<usize>() <= 100_000);
        prop_assert!(r["unread"].as_array().map_or(0, Vec::len) <= 1000);
        let steps = || actions.iter().flat_map(|a| a["steps"].as_array().cloned().unwrap_or_default());
        prop_assert!(steps().all(|s| s["values"].as_array().map_or(0, Vec::len) as u64 <= s["params"].as_u64().unwrap_or(0)));
        prop_assert!(steps().map(|s| s["values"].as_array().map_or(0, Vec::len)).sum::<usize>() <= 100_000);
    }
    Ok(())
}

/// A token of a text action set: a block or field name, a number of any size and sign, text in
/// parentheses (unclosed, nested or escaped too), bracketed or angled hexadecimal, a brace, a line
/// end, NUL or bytes that aren't UTF-8.
fn arb_aia_token() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        prop::sample::select(vec![
            "/action-1",
            "/event-2",
            "/parameter-1",
            "/name",
            "/internalName",
            "/localizedName",
            "/isOn",
            "/value",
            "/key",
            "/type",
            "/unit",
            "/useRulersIn1stQuadrant",
            "/showDialog",
            "/x",
            "/version",
        ])
        .prop_map(|t| t.as_bytes().to_vec()),
        any::<i64>().prop_map(|n| n.to_string().into_bytes()),
        Just(b"99999999999999999999999".to_vec()),
        "[a-z ()\\\\]{0,12}".prop_map(|t| format!("({t})").into_bytes()),
        prop::sample::select(vec!["(", ")", "\\", "[ 2 4142 ]", "[ 3 41 4", "[ 1 zz ]", "[", "]", "< 2 0a0b >", "<", ">", "2.5"])
            .prop_map(|t| t.as_bytes().to_vec()),
        prop::sample::select(vec!["-0.5", "1.5e2", "1e999", "inf", "1.2.3", "-"]).prop_map(|t| t.as_bytes().to_vec()),
        prop::sample::select(vec!["[ 2 c328 ]", "(ustring)", "(boolean)", "(unit real)"]).prop_map(|t| t.as_bytes().to_vec()),
        prop::sample::select(vec!["{", "}", "\r\n", "\r", "\n"]).prop_map(|t| t.as_bytes().to_vec()),
        prop::sample::select(vec![vec![0u8], vec![0xFF, 0xFE], vec![0xC3]]),
    ]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn action_set_garbage_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..600), head in any::<bool>()) {
        let mut data = if head { b"/version 3 ".to_vec() } else { vec![] };
        data.extend(bytes);
        action_set(&data)?;
    }

    #[test]
    fn hostile_action_sets_never_panic(tokens in prop::collection::vec(arb_aia_token(), 0..200), sep in prop::sample::select(vec![" ", "", "\t"])) {
        let mut data = b"/version 3".to_vec();
        for t in tokens {
            data.extend(sep.as_bytes());
            data.extend(t);
        }
        action_set(&data)?;
    }
}

/// An action set past any cap (nesting, actions, steps, name length, file size) is read up to it
/// and marked truncated.
#[test]
fn action_sets_past_the_caps_are_truncated() {
    let read = |text: String| vectorcraft_engine::Session::new().execute("actionSet.read", &json!({ "data": text })).unwrap();
    let deep = format!("/version 3 /action-1 {{ {} }}", "/x { ".repeat(40));
    let actions = format!("/version 3 {}", "/action-1 { } ".repeat(1001));
    let steps = format!("/version 3 /action-1 {{ {} }}", "/event-1 { } ".repeat(10_001));
    let action = format!("/action-1 {{ {} }} ", "/event-1 { } ".repeat(10_000));
    let all_steps = format!("/version 3 {}", action.repeat(11));
    let long = format!("/version 3 /name [ 2000 {} ]", "6e".repeat(2000));
    let big = format!("/version 3 /action-1 {{ }} {}", " ".repeat(8 << 20));
    let uncapped: Vec<&str> = [("deep", deep), ("actions", actions), ("steps", steps), ("long", long), ("big", big)]
        .into_iter()
        .filter(|(_, text)| read(text.clone())["truncated"] != true)
        .map(|(name, _)| name)
        .collect();
    assert!(uncapped.is_empty(), "{uncapped:?}");
    let r = read(all_steps);
    assert_eq!(r["truncated"], true);
    assert_eq!(r["actions"].as_array().unwrap().iter().map(|a| a["steps"].as_array().unwrap().len()).sum::<usize>(), 100_000);
}

/// A small image of each raster format Place reads, with resolution metadata where it has some.
fn raster_samples() -> Vec<(&'static str, Vec<u8>)> {
    let img = image::RgbImage::from_pixel(5, 3, image::Rgb([200, 40, 10]));
    let mut out = vec![];
    for (name, f) in [
        ("a.png", craft_image_codecs::Format::Png),
        ("a.jpg", craft_image_codecs::Format::Jpeg),
        ("a.tif", craft_image_codecs::Format::Tiff),
        ("a.bmp", craft_image_codecs::Format::Bmp),
    ] {
        let mut b = vec![];
        {
            let __dyn: image::DynamicImage = img.clone().into();
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, f, &craft_image_codecs::EncodeOptions::default()).map(|__b| b.extend_from_slice(&__b))
        }
        .unwrap();
        out.push((name, b));
    }
    out[0].1 = vectorcraft_engine::cmd::fileio::ppi::with_png_resolution(&out[0].1, (300.0, 150.0));
    // TIFFs that store one plane per channel: CMYK with a channel after the inks, and gray with
    // alpha, 16 bits a sample.
    let plane = |v: u16| vec![v; 15];
    let cmyk = [plane(200), plane(40), plane(10), plane(0), plane(90)];
    let cmyk =
        vectorcraft_testkit::tiff::Tiff { width: 5, height: 3, photometric: 5, bits: 8, extra: &[0], planar: true, ppi: Some(300), channels: &cmyk };
    out.push(("planar-cmyk.tif", vectorcraft_testkit::tiff::tiff(&cmyk)));
    let gray = [plane(30_000), plane(65_535)];
    let gray =
        vectorcraft_testkit::tiff::Tiff { width: 5, height: 3, photometric: 1, bits: 16, extra: &[2], planar: true, ppi: None, channels: &gray };
    out.push(("planar-gray.tif", vectorcraft_testkit::tiff::tiff(&gray)));
    // A layered PSD with transparency (as VectorCraft exports it), and a PackBits PSB by hand.
    let mut s = rich_session();
    let r = s.execute("document.export", &json!({"format": "psd", "ppi": 2})).unwrap();
    out.push(("a.psd", vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()));
    let mut psb = b"8BPS\0\x02\0\0\0\0\0\0\0\x04\0\0\0\x02\0\0\0\x03\0\x08\0\x03".to_vec();
    psb.extend([0; 8]);
    psb.extend(10u64.to_be_bytes());
    psb.extend(2u64.to_be_bytes());
    psb.extend((-1i16).to_be_bytes());
    psb.extend([0, 1]);
    psb.extend((0..8).flat_map(|_| 2u32.to_be_bytes()));
    psb.extend((0..8u8).flat_map(|v| [0xfe, v * 30]));
    out.push(("a.psb", psb));
    // JPEG XL: an 8-bit RGBA codestream, and a 16-bit gray one in the container.
    use craft_jxl::{EncodeOptions, ImageRef, Layout, Samples};
    let opts = EncodeOptions { lossless: true, ..EncodeOptions::default() };
    let rgba: Vec<u8> = (0..60).map(|i| (i * 17) as u8).collect();
    out.push((
        "a.jxl",
        craft_jxl::encode(
            &ImageRef { width: 5, height: 3, layout: Layout::Rgba, samples: Samples::U8(&rgba) },
            opts,
            &craft_jxl::Metadata::default(),
        )
        .unwrap(),
    ));
    let gray_u16: Vec<u16> = (0..15).map(|i| u16::from_ne_bytes([(i * 2 * 41) as u8, ((i * 2 + 1) * 41) as u8])).collect();
    let gray = craft_jxl::encode(
        &ImageRef { width: 5, height: 3, layout: Layout::Gray, samples: Samples::U16(&gray_u16) },
        opts,
        &craft_jxl::Metadata::default(),
    )
    .unwrap();
    let mut boxed = vec![0, 0, 0, 0x0c, b'J', b'X', b'L', b' ', 0x0d, 0x0a, 0x87, 0x0a];
    boxed.extend(20u32.to_be_bytes());
    boxed.extend(b"ftypjxl \0\0\0\0jxl ");
    boxed.extend((8 + gray.len() as u32).to_be_bytes());
    boxed.extend(b"jxlc");
    boxed.extend(gray);
    out.push(("b.jxl", boxed));
    out
}

proptest! {
    #![proptest_config(config())]

    /// Mutated image headers (resolution metadata, chunk and segment lengths) never crash reading
    /// their resolution or placing them.
    #[test]
    fn mutated_images_place_without_panics(which in 0usize..8, cut in 0usize..4000, edits in prop::collection::vec((0usize..120, any::<u8>()), 0..12)) {
        let (name, mut bytes) = raster_samples().swap_remove(which);
        for (at, b) in edits {
            if let Some(x) = bytes.get_mut(at) {
                *x = b;
            }
        }
        bytes.truncate(cut.max(8));
        let r = catch_quiet(|| {
            let _ = vectorcraft_engine::cmd::fileio::ppi::resolution(&bytes);
            let _ = vectorcraft_engine::cmd::fileio::ppi::with_png_resolution(&bytes, (72.0, 72.0));
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes), "thumbnail": 8});
            let _ = no_panic(s.execute("file.place.info", &p));
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "{name}: panicked: {:?}", r.err());
    }

    /// Mutated copies of the PSD and PSB samples never crash opening them with their layers, hidden
    /// ones too: the PSD's layer records, channel lengths and data, and the PSB's layer count.
    /// (Masks, clipping and groups are covered by `tests_psdlayers::damaged_layers_never_panic`, and
    /// Invert, Threshold and Posterize layers by `tests_psdlayers::damaged_adjustment_layers_never_panic`.)
    /// Neither does `document.psdInfo`, nor placing them with their layers as objects.
    #[test]
    fn mutated_layered_psds_open_without_panics(which in 6usize..8, cut in 0usize..1_000_000, edits in prop::collection::vec((0usize..1_000_000, any::<u8>()), 0..12)) {
        let (name, mut bytes) = raster_samples().swap_remove(which);
        let len = bytes.len();
        for (at, b) in edits {
            if let Some(x) = bytes.get_mut(at % len) {
                *x = b;
            }
        }
        bytes.truncate((cut % (len + 1)).max(8));
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            let p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes), "hiddenLayers": true});
            let _ = no_panic(s.execute("document.open", &p));
            let _ = no_panic(s.execute("document.psdInfo", &p));
            let _ = no_panic(s.execute("file.new", &json!({})));
            let p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes), "layers": true, "hiddenLayers": true});
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "{name}: panicked: {:?}", r.err());
    }
}

/// A 4 × 2 pixel RGB PSD file whose clipping path resource (2999) names its saved path "P"
/// (resource 2000): a closed subpath of a linked and two unlinked knots, an open subpath, and the
/// initial fill record saying the fill starts with all pixels.
fn clipped_psd() -> Vec<u8> {
    let record = |selector: u16, body: &[i32]| {
        let mut r = selector.to_be_bytes().to_vec();
        r.extend(body.iter().flat_map(|v| v.to_be_bytes()));
        r.resize(26, 0);
        r
    };
    let one = 1 << 24;
    let mut path = record(6, &[]);
    path.extend(record(8, &[1 << 16]));
    path.extend(record(0, &[3 << 16]));
    path.extend(record(1, &[0, 0, 0, one / 2, 0, one]));
    path.extend(record(2, &[one, one, one, one, one, one]));
    path.extend(record(2, &[one, 0, one, 0, one, 0]));
    path.extend(record(3, &[2 << 16]));
    path.extend(record(5, &[-one, -one, 0, 0, 2 * one, 2 * one]));
    path.extend(record(4, &[one / 4, one / 4, one / 4, one / 4, one / 4, one / 4]));
    let mut res = b"8BIM\x07\xd0\x01P".to_vec();
    res.extend((path.len() as u32).to_be_bytes());
    res.extend(path);
    res.extend(b"8BIM\x0b\xb7\0\0");
    res.extend(8u32.to_be_bytes());
    res.extend([1, b'P', 0, 0, 0, 0, 0, 0]);
    let mut f = b"8BPS\0\x01\0\0\0\0\0\0\0\x03\0\0\0\x02\0\0\0\x04\0\x08\0\x03".to_vec();
    f.extend([0; 4]);
    f.extend((res.len() as u32).to_be_bytes());
    f.extend(res);
    f.extend([0; 4]);
    f.extend([0, 0]);
    f.extend((0..24u8).map(|v| v * 10));
    f
}

#[test]
fn the_clipped_psd_sample_places_in_a_clip_group() {
    let path = vectorcraft_engine::cmd::fileio::psdread::clipping_path(&clipped_psd()).unwrap();
    assert_eq!(path.subpaths.iter().map(|s| (s.anchors.len(), s.closed)).collect::<Vec<_>>(), [(4, true), (3, true), (2, false)]);
    let mut s = vectorcraft_engine::Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let r = s.execute("file.place", &json!({"name": "c.psd", "dataBase64": vectorcraft_format::base64_encode(&clipped_psd())})).unwrap();
    assert!(r["image"].is_u64(), "{r}");
}

proptest! {
    #![proptest_config(config())]

    /// Mutated copies of a PSD file with a clipping path (its resources: the path records, their
    /// selectors, counts and points, and the names) never crash reading the path, placing the file
    /// or opening its merged image.
    #[test]
    fn mutated_psd_clipping_paths_never_panic(cut in 0usize..1000, edits in prop::collection::vec((0usize..300, any::<u8>()), 0..12)) {
        let mut bytes = clipped_psd();
        let len = bytes.len();
        for (at, b) in edits {
            if let Some(x) = bytes.get_mut(at % len) {
                *x = b;
            }
        }
        bytes.truncate((cut % (len + 1)).max(8));
        let r = catch_quiet(|| {
            let _ = vectorcraft_engine::cmd::fileio::psdread::clipping_path(&bytes);
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let p = json!({"name": "c.psd", "dataBase64": vectorcraft_format::base64_encode(&bytes), "thumbnail": 8});
            let _ = no_panic(s.execute("file.place", &p));
            let _ = no_panic(s.execute("document.open", &json!({"name": "c.psd", "dataBase64": vectorcraft_format::base64_encode(&bytes), "layers": false})));
        });
        prop_assert!(r.is_ok(), "panicked: {:?}", r.err());
    }
}

// ---------- PSD slices ----------

/// A Unicode string as a PSD file stores it: a count of UTF-16 units, then the units.
fn psd_unicode(s: &str) -> Vec<u8> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut b = (units.len() as u32).to_be_bytes().to_vec();
    b.extend(units.iter().flat_map(|u| u.to_be_bytes()));
    b
}

/// A descriptor key or class ID: length 0 and its four characters, or its length and its characters.
fn psd_key(k: &str) -> Vec<u8> {
    let mut b = if k.len() == 4 { 0u32 } else { k.len() as u32 }.to_be_bytes().to_vec();
    b.extend(k.as_bytes());
    b
}

/// A descriptor's class (an empty name and the ID `null`), then the count of its items.
fn psd_class(count: usize) -> Vec<u8> {
    let mut b = psd_unicode("");
    b.extend(psd_key("null"));
    b.extend((count as u32).to_be_bytes());
    b
}

/// A descriptor of `items`, each a key and a typed value.
fn psd_descriptor(items: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut b = psd_class(items.len());
    for (k, v) in items {
        b.extend(psd_key(k));
        b.extend(v);
    }
    b
}

/// A typed descriptor value: its four-character type, then `body`.
fn psd_value(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [kind.as_slice(), body].concat()
}

fn psd_long(v: i32) -> Vec<u8> {
    psd_value(b"long", &v.to_be_bytes())
}

fn psd_text(t: &str) -> Vec<u8> {
    psd_value(b"TEXT", &psd_unicode(t))
}

fn psd_enum(kind: &str, v: &str) -> Vec<u8> {
    psd_value(b"enum", &[psd_key(kind), psd_key(v)].concat())
}

/// A bounds object: left, top, right and bottom (px), stored top, left, bottom, right.
fn psd_bounds([l, t, r, b]: [i32; 4]) -> Vec<u8> {
    psd_value(b"Objc", &psd_descriptor(&[("Top ", psd_long(t)), ("Left", psd_long(l)), ("Btom", psd_long(b)), ("Rght", psd_long(r))]))
}

/// The slices of the samples: origin (0: generated automatically, 1: follows a layer, 2: made by
/// the user), name, and left, top, right and bottom on the 12 × 10 px canvas. Two come in; the
/// automatic one between them is left out.
const PSD_SLICES: [(u32, &str, [i32; 4]); 3] = [(2, "a", [1, 2, 5, 6]), (0, "auto", [0, 0, 12, 1]), (1, "b", [6, 3, 11, 9])];

/// The data of an image resource 1050 holding [`PSD_SLICES`].
struct SliceSample {
    version: u32,
    data: Vec<u8>,
    /// Where the slice count starts in `data`.
    count_at: usize,
}

/// Version 6: the bounds of all the slices, the group's name, the count and one record per slice.
/// The first record is followed by a Photoshop 7 descriptor (version 16) with a nested object, which
/// the reader reads past to the second record.
fn psd_slices_v6() -> SliceSample {
    let mut b = 6u32.to_be_bytes().to_vec();
    b.extend([0i32, 0, 10, 12].iter().flat_map(|v| v.to_be_bytes()));
    b.extend(psd_unicode("group"));
    let count_at = b.len();
    b.extend((PSD_SLICES.len() as u32).to_be_bytes());
    for (i, (origin, name, rect)) in PSD_SLICES.iter().enumerate() {
        // The ID, the group ID and the origin; a slice that follows a layer gives the layer's ID.
        b.extend((i as u32 + 1).to_be_bytes());
        b.extend(0u32.to_be_bytes());
        b.extend(origin.to_be_bytes());
        if *origin == 1 {
            b.extend(4u32.to_be_bytes());
        }
        b.extend(psd_unicode(name));
        // An Image slice: its rectangle, link, target, message, alternative text, plain cell text,
        // alignment and background color (alpha, red, green, blue).
        b.extend(1u32.to_be_bytes());
        b.extend(rect.iter().flat_map(|v| v.to_be_bytes()));
        for t in ["https://example.com/", "_blank", "", "alt"] {
            b.extend(psd_unicode(t));
        }
        b.push(0);
        b.extend(psd_unicode(""));
        b.extend([0u8; 8]);
        b.extend([255, 10, 20, 30]);
        if i == 0 {
            b.extend(16u32.to_be_bytes());
            let color = psd_value(b"Objc", &psd_descriptor(&[("Rd  ", psd_value(b"doub", &128f64.to_be_bytes()))]));
            b.extend(psd_descriptor(&[("topOutset", psd_long(0)), ("bgColor", color)]));
        }
    }
    SliceSample { version: 6, data: b, count_at }
}

/// Versions 7 and 8: a version 16 descriptor with the slices' bounds, base name and `slices` list,
/// each slice an object with a nested bounds and background color object.
fn psd_slices_descriptor(version: u32) -> SliceSample {
    let mut b = version.to_be_bytes().to_vec();
    b.extend(16u32.to_be_bytes());
    b.extend(psd_class(3));
    b.extend(psd_key("bounds"));
    b.extend(psd_bounds([0, 0, 12, 10]));
    b.extend(psd_key("baseName"));
    b.extend(psd_text("sheet"));
    b.extend(psd_key("slices"));
    b.extend(b"VlLs");
    let count_at = b.len();
    b.extend((PSD_SLICES.len() as u32).to_be_bytes());
    for (i, (origin, name, rect)) in PSD_SLICES.iter().enumerate() {
        let origin = match origin {
            0 => "autoGenerated",
            1 => "layerGenerated",
            _ => "userGenerated",
        };
        let doub = |v: f64| psd_value(b"doub", &v.to_be_bytes());
        let color = psd_value(b"Objc", &psd_descriptor(&[("Rd  ", doub(10.0)), ("Grn ", doub(20.0)), ("Bl  ", doub(30.0))]));
        b.extend(psd_value(
            b"Objc",
            &psd_descriptor(&[
                ("sliceID", psd_long(i as i32 + 1)),
                ("groupID", psd_long(0)),
                ("origin", psd_enum("ESliceOrigin", origin)),
                ("Type", psd_enum("ESliceType", "Img ")),
                ("bounds", psd_bounds(*rect)),
                ("Nm  ", psd_text(name)),
                ("url", psd_text("https://example.com/")),
                ("bgColorType", psd_enum("ESliceBGColorType", "Clr ")),
                ("bgColor", color),
            ]),
        ));
    }
    SliceSample { version, data: b, count_at }
}

/// Resource 1050 in versions 6, 7 and 8.
fn psd_slice_samples() -> Vec<SliceSample> {
    vec![psd_slices_v6(), psd_slices_descriptor(7), psd_slices_descriptor(8)]
}

/// A flat 12 × 10 px RGB PSD file whose one image resource is 1050 holding `data`, and where
/// `data` lies in it.
fn sliced_psd(data: &[u8]) -> (Vec<u8>, std::ops::Range<usize>) {
    // The signature, version 1, reserved bytes, 3 channels, 10 rows, 12 columns, 8 bits, RGB, and
    // no color mode data.
    let mut f = b"8BPS\0\x01\0\0\0\0\0\0\0\x03".to_vec();
    f.extend(10u32.to_be_bytes());
    f.extend(12u32.to_be_bytes());
    f.extend([0, 8, 0, 3]);
    f.extend([0; 4]);
    let mut block = b"8BIM".to_vec();
    block.extend(1050u16.to_be_bytes());
    block.extend([0, 0]);
    block.extend((data.len() as u32).to_be_bytes());
    let start = f.len() + 4 + block.len();
    block.extend(data);
    block.resize(block.len().next_multiple_of(2), 0);
    f.extend((block.len() as u32).to_be_bytes());
    f.extend(block);
    // No layer and mask information, then the merged image, raw.
    f.extend([0; 4]);
    f.extend([0, 0]);
    f.extend((0..360u32).map(|v| (v * 7) as u8));
    (f, start..start + data.len())
}

/// PSD file `f` opened (the names of the document's slices, and the open's warnings), counted by
/// `document.psdInfo`, and placed embedded in a new document (the count of the slices it brings in).
fn sliced_psd_imports(f: &[u8]) -> (Vec<String>, Value, Value, usize) {
    let mut s = vectorcraft_engine::Session::new();
    let p = json!({"name": "sheet.psd", "dataBase64": vectorcraft_format::base64_encode(f)});
    let r = s.execute("document.open", &p).unwrap();
    let names = s.doc().unwrap().doc.slices.iter().map(|x| x.options.name.clone()).collect();
    let info = s.execute("document.psdInfo", &p).unwrap();
    s.execute("file.new", &json!({})).unwrap();
    let placed = s.execute("file.place", &json!({"name": "sheet.psd", "dataBase64": vectorcraft_format::base64_encode(f), "link": false})).unwrap();
    (names, r["warnings"].clone(), info["slices"].clone(), placed["slices"].as_array().map_or(0, Vec::len))
}

/// Each sample reaches the slice reader: its two user slices open and place, without a warning,
/// and `document.psdInfo` counts them; the automatic one is left out.
#[test]
fn the_sliced_psd_samples_bring_in_their_user_slices() {
    for sample in psd_slice_samples() {
        let (names, warnings, info, placed) = sliced_psd_imports(&sliced_psd(&sample.data).0);
        assert_eq!(names, ["a", "b"], "version {}: {warnings}", sample.version);
        assert_eq!(warnings.as_array().map_or(0, Vec::len), 0, "version {}: {warnings}", sample.version);
        assert_eq!((info, placed), (json!(2), 2), "version {}", sample.version);
    }
}

/// A slice count past the 10,000 read, or one larger than the slices stored, and resource data cut
/// short, open and place the file without its slices, with a warning, and `document.psdInfo`
/// counts none.
#[test]
fn sliced_psd_samples_with_huge_counts_or_cut_short_come_in_without_their_slices() {
    for sample in psd_slice_samples() {
        let mut damaged = vec![];
        for count in [10_001u32, 0x7fff_ffff, u32::MAX] {
            let mut d = sample.data.clone();
            d[sample.count_at..sample.count_at + 4].copy_from_slice(&count.to_be_bytes());
            damaged.push((format!("count {count}"), d));
        }
        damaged.push(("one byte short".into(), sample.data[..sample.data.len() - 1].to_vec()));
        damaged.push(("cut in the count".into(), sample.data[..sample.count_at + 2].to_vec()));
        for (what, d) in damaged {
            let (names, warnings, info, placed) = sliced_psd_imports(&sliced_psd(&d).0);
            let warned = warnings.as_array().is_some_and(|w| w.iter().any(|w| w.as_str().is_some_and(|w| w.contains("the slices can't be read"))));
            assert!(warned, "version {}, {what}: {warnings}", sample.version);
            assert_eq!((names.len(), info, placed), (0, json!(0), 0), "version {}, {what}", sample.version);
        }
    }
}

proptest! {
    #![proptest_config(config())]

    /// Mutated copies of the slice samples never crash opening the file, `document.psdInfo` or
    /// placing it embedded: the resource's data mutated, then kept whole, cut short with the
    /// resource's length saying so, or with the file cut short in the resource's block.
    #[test]
    fn mutated_psd_slices_never_panic(which in 0usize..3, mode in 0u8..3, cut in any::<usize>(), edits in prop::collection::vec((any::<usize>(), any::<u8>()), 0..12)) {
        let SliceSample { version, mut data, .. } = psd_slice_samples().swap_remove(which);
        let len = data.len();
        for (at, b) in edits {
            data[at % len] = b;
        }
        let bytes = match mode {
            0 => sliced_psd(&data).0,
            1 => {
                data.truncate(cut % (len + 1));
                sliced_psd(&data).0
            }
            _ => {
                let (mut f, at) = sliced_psd(&data);
                f.truncate(at.start - 12 + cut % (len + 13));
                f
            }
        };
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            let p = json!({"name": "sheet.psd", "dataBase64": vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("document.open", &p));
            let _ = no_panic(s.execute("document.psdInfo", &p));
            let _ = no_panic(s.execute("file.new", &json!({})));
            let p = json!({"name": "sheet.psd", "dataBase64": vectorcraft_format::base64_encode(&bytes), "link": false});
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "version {version}, mode {mode}: panicked: {:?}", r.err());
    }
}

/// 1-bit TIFFs compressed with CCITT Group 3: modified Huffman (Compression 2) in three strips, T.4
/// (Compression 3) with two-dimensional rows, fill bits, six EOLs at the end and each byte's lowest
/// bit first, and T.4 two-dimensional rows in 16 × 16 tiles.
fn group3_samples() -> Vec<Vec<u8>> {
    let rows: Vec<Vec<bool>> = (0..6).map(|y| (0..40).map(|x| (x * (y + 1) / 3 + y) % 4 < 2).collect()).collect();
    let tiff = |compression, t4_options, fill_order, rows_per_strip, tile| {
        let rtc = compression == 3;
        let g = vectorcraft_testkit::tiff::Group3 { rows: &rows, compression, t4_options, photometric: 0, fill_order, rows_per_strip, tile, rtc };
        vectorcraft_testkit::tiff::group3(&g)
    };
    vec![tiff(2, 0, 1, 2, None), tiff(3, 5, 2, 6, None), tiff(3, 1, 1, 6, Some((16, 16)))]
}

/// [`group3_samples`] place as images.
#[test]
fn the_group3_samples_place() {
    for bytes in group3_samples() {
        let mut s = vectorcraft_engine::Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        s.execute("file.place", &json!({"name": "fax.tif", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
    }
}

proptest! {
    #![proptest_config(config())]

    /// Mutated Group 3 TIFFs (directory values, strip offsets and counts, the coded rows) never
    /// crash reading or placing them.
    #[test]
    fn mutated_group3_tiffs_place_without_panics(which in 0usize..3, cut in 0usize..400, edits in prop::collection::vec((0usize..400, any::<u8>()), 0..12)) {
        let mut bytes = group3_samples().swap_remove(which);
        for (at, b) in edits {
            if let Some(x) = bytes.get_mut(at) {
                *x = b;
            }
        }
        bytes.truncate(cut.max(8));
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let p = json!({"name": "fax.tif", "dataBase64": vectorcraft_format::base64_encode(&bytes), "thumbnail": 8});
            let _ = no_panic(s.execute("file.place.info", &p));
            let _ = no_panic(s.execute("file.place", &p));
        });
        prop_assert!(r.is_ok(), "panicked: {:?}", r.err());
    }
}

/// Targa files, which start with no signature: run-length encoded 24 bits (as the `image` crate
/// writes them), a 16-bit export with a one-bit alpha, and by hand a 16-bit run-length encoded file
/// stored right to left and top down, a run-length encoded color-mapped one with 16-bit entries,
/// and a 32-bit one with an extension area.
fn targa_samples() -> Vec<(&'static str, Vec<u8>)> {
    let mut rle = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbImage::from_pixel(5, 3, image::Rgb([200, 40, 10]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Tga, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| rle.extend_from_slice(&__b))
    }
    .unwrap();
    let mut s = rich_session();
    let r = s.execute("document.export", &json!({"format": "tga", "depth": 16, "ppi": 2})).unwrap();
    let export = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let mut alpha = vec![0, 0, 10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 2, 0, 16, 0x31, 0x02, 0x00, 0xfc, 0x1f, 0x80, 0x00, 0x00];
    alpha.extend([0x82, 0xe0, 0x83]);
    let mut mapped = vec![0, 1, 9, 5, 0, 2, 0, 16, 0, 0, 0, 0, 3, 0, 2, 0, 8, 0x21, 0x00, 0x00, 0x00, 0xfc];
    mapped.extend([0x80, 6, 0x00, 5, 0x83, 6]);
    let mut extended = vec![0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 32, 0x28, 50, 50, 50, 128];
    let mut area = vec![0; 495];
    area[..2].copy_from_slice(&495u16.to_le_bytes());
    area[494] = 4;
    extended.extend(area);
    extended.extend(22u32.to_le_bytes());
    extended.extend([0; 4]);
    extended.extend(b"TRUEVISION-XFILE.\0");
    vec![("a.tga", rle), ("b.tga", export), ("c.tga", alpha), ("d.vda", mapped), ("e.vst", extended)]
}

proptest! {
    #![proptest_config(config())]

    /// Mutated Targa files (headers, run-length packets, color maps, the extension area and the
    /// footer) never crash placing them.
    #[test]
    fn mutated_targa_files_place_without_panics(which in 0usize..5, cut in 0usize..600, edits in prop::collection::vec((0usize..560, any::<u8>()), 0..12)) {
        let (name, mut bytes) = targa_samples().swap_remove(which);
        for (at, b) in edits {
            if let Some(x) = bytes.get_mut(at) {
                *x = b;
            }
        }
        bytes.truncate(cut.max(8));
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes), "thumbnail": 8});
            let _ = no_panic(s.execute("file.place.info", &p));
            let _ = no_panic(s.execute("file.place", &p));
            let _ = no_panic(s.execute("clipboard.importImage", &json!({"dataBase64": vectorcraft_format::base64_encode(&bytes)})));
        });
        prop_assert!(r.is_ok(), "{name}: panicked: {:?}", r.err());
    }
}

/// PCX files of each layout, 3 × 2 pixels at 150 dpi: 1 bit in two colors, 1 bit in four planes,
/// 2 bits with CGA palette settings, 4 bits with the header palette, 8 bits with the 256-color palette after the image data,
/// and 24 bits in three planes, with runs that cross a scan line.
fn pcx_samples() -> Vec<(&'static str, Vec<u8>)> {
    let pcx = |bits: u8, planes: u8, line: u16, data: &[u8]| {
        let mut f = vec![0x0a, 5, 1, bits, 0, 0, 0, 0, 2, 0, 1, 0, 150, 0, 150, 0];
        f.extend((0..48u8).map(|i| i.wrapping_mul(37)));
        f.extend([0, planes]);
        f.extend(line.to_le_bytes());
        f.extend(1u16.to_le_bytes());
        f.resize(128, 0);
        f.extend(data);
        f
    };
    let mut paletted = pcx(8, 1, 4, &[0xc5, 7, 0xc1, 0xff, 1, 2]);
    paletted.push(0x0c);
    paletted.extend((0..=255u8).flat_map(|i| [i, 255 - i, i / 2]));
    vec![
        ("a.pcx", pcx(1, 1, 2, &[0xa0, 0, 0x40, 0])),
        ("b.pcx", pcx(1, 4, 2, &[0xc8, 0xe0, 0x20, 0, 0x60, 0, 0xc4, 0x80])),
        ("c.pcx", pcx(2, 1, 2, &[0x1b, 0, 0xc2, 0xe4])),
        ("d.pcx", pcx(4, 1, 2, &[0xf1, 0x70, 0x23, 0x40])),
        ("e.pcx", paletted),
        ("f.pcx", pcx(8, 3, 4, &[0xc9, 200, 0xcf, 40])),
    ]
}

proptest! {
    #![proptest_config(config())]

    /// Mutated PCX files (header fields, run-length bytes and the palette after the image data)
    /// never crash placing, opening or pasting them.
    #[test]
    fn mutated_pcx_files_place_without_panics(which in 0usize..6, cut in 0usize..960, edits in prop::collection::vec((0usize..960, any::<u8>()), 0..12)) {
        let (name, mut bytes) = pcx_samples().swap_remove(which);
        for (at, b) in edits {
            if let Some(x) = bytes.get_mut(at) {
                *x = b;
            }
        }
        bytes.truncate(cut.max(4));
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes), "thumbnail": 8});
            let _ = no_panic(s.execute("file.place.info", &p));
            let _ = no_panic(s.execute("file.place", &p));
            let _ = no_panic(s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)})));
            let _ = no_panic(s.execute("clipboard.importImage", &json!({"dataBase64": vectorcraft_format::base64_encode(&bytes)})));
        });
        prop_assert!(r.is_ok(), "{name}: panicked: {:?}", r.err());
    }
}

/// Pixar picture files, 3 × 2 pixels: RGBA dumped in 8 bits, RGB dumped in 12 bits, RGBA encoded
/// with every packet kind and a block end, and gray in 2 × 1 tiles with a null tile.
fn pxr_samples() -> Vec<(&'static str, Vec<u8>)> {
    let pxr = |tile: (u16, u16), format: u16, storage: u16, tiles: &[Option<Vec<u8>>]| {
        let mut f = vec![0x80, 0xe8, 0, 0];
        f.resize(416, 0);
        for v in [2, 3, tile.1, tile.0, format, storage, 16, 1, 0, 0] {
            f.extend(u16::to_le_bytes(v));
        }
        f.resize(512, 0);
        let mut at = (512 + tiles.len() * 8).next_multiple_of(16);
        let mut data: Vec<u8> = vec![];
        for t in tiles {
            match t {
                Some(bytes) => {
                    f.extend((at as u32).to_le_bytes());
                    f.extend((bytes.len() as u32).to_le_bytes());
                    data.extend(bytes);
                    at += bytes.len();
                }
                None => f.extend([0; 8]),
            }
        }
        f.resize((512 + tiles.len() * 8).next_multiple_of(16), 0);
        f.extend(data);
        f
    };
    let rgba: Vec<u8> = (0..24u8).map(|i| i.wrapping_mul(41)).collect();
    let wide: Vec<u8> = (0..18u16).flat_map(|i| (i * 300).to_le_bytes()).collect();
    let mut packets = vec![0x01, 0x10, 1, 2, 3, 4, 5, 6, 7, 8, 0x00, 0x20, 0, 9, 9, 9, 9];
    packets.extend([0x00, 0x00]);
    packets.resize(32, 0);
    packets.extend([0x00, 0x30, 200, 1, 2, 3, 0x01, 0x40, 100, 0, 4, 5, 6, 0, 7, 8, 9]);
    vec![
        ("a.pxr", pxr((3, 2), 15, 2, &[Some(rgba)])),
        ("b.pxr", pxr((3, 2), 14, 3, &[Some(wide)])),
        ("c.pxr", pxr((3, 2), 15, 0, &[Some(packets)])),
        ("d.pxr", pxr((2, 1), 8, 2, &[Some(vec![1, 2]), Some(vec![3, 4]), None, Some(vec![5, 6])])),
    ]
}

proptest! {
    #![proptest_config(config())]

    /// Mutated Pixar picture files (header fields, the tile pointer table, samples and packets)
    /// never crash placing, opening or pasting them.
    #[test]
    fn mutated_pxr_files_place_without_panics(which in 0usize..4, cut in 0usize..640, edits in prop::collection::vec((400usize..640, any::<u8>()), 0..12)) {
        let (name, mut bytes) = pxr_samples().swap_remove(which);
        for (at, b) in edits {
            if let Some(x) = bytes.get_mut(at) {
                *x = b;
            }
        }
        bytes.truncate(cut.max(4));
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes), "thumbnail": 8});
            let _ = no_panic(s.execute("file.place.info", &p));
            let _ = no_panic(s.execute("file.place", &p));
            let _ = no_panic(s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)})));
            let _ = no_panic(s.execute("clipboard.importImage", &json!({"dataBase64": vectorcraft_format::base64_encode(&bytes)})));
        });
        prop_assert!(r.is_ok(), "{name}: panicked: {:?}", r.err());
    }
}

// ---------- SVG saved with hidden layers and editing data ----------

proptest! {
    #![proptest_config(config())]

    /// Mutated JP2 boxes and raw codestream markers must return errors rather than unwind.
    #[test]
    fn mutated_jpeg2000_files_do_not_panic(raw in any::<bool>(), cut in 0usize..300, edits in prop::collection::vec((0usize..300, any::<u8>()), 0..8)) {
        let (name, mut bytes) = if raw {
            ("a.j2k", include_bytes!("fixtures/jpeg2000/checker-raw.j2k").to_vec())
        } else {
            ("a.jp2", include_bytes!("fixtures/jpeg2000/checker.jp2").to_vec())
        };
        for (at, byte) in edits {
            if let Some(slot) = bytes.get_mut(at) { *slot = byte; }
        }
        bytes.truncate(cut);
        let result = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            let params = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("document.open", &params));
            let _ = no_panic(s.execute("file.place", &params));
        });
        prop_assert!(result.is_ok(), "{name}: panicked: {:?}", result.err());
    }
}

proptest! {
    #![proptest_config(config())]

    /// Mutated HEIF boxes and HEVC data must return errors rather than unwind.
    #[test]
    fn mutated_heif_files_do_not_panic(which in 0usize..4, cut in 0usize..1300, edits in prop::collection::vec((0usize..1300, any::<u8>()), 0..8)) {
        let mut bytes = match which {
            0 => include_bytes!("fixtures/heif/quadrants.heic").to_vec(),
            1 => include_bytes!("fixtures/heif/quadrants-alpha.heic").to_vec(),
            2 => include_bytes!("fixtures/heif/quadrants-grid.heic").to_vec(),
            // Its stream's VUI gives the color description.
            _ => include_bytes!("fixtures/heif/tones-p3-icc-only.heic").to_vec(),
        };
        for (at, byte) in edits {
            if let Some(slot) = bytes.get_mut(at) { *slot = byte; }
        }
        bytes.truncate(cut);
        let result = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            let params = json!({"name": "a.heic", "dataBase64": vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("document.open", &params));
            // A document to place in, also when the open failed.
            no_panic(s.execute("file.new", &json!({"width": 100, "height": 100}))).unwrap();
            let _ = no_panic(s.execute("file.place", &params));
        });
        prop_assert!(result.is_ok(), "a.heic: panicked: {:?}", result.err());
    }
}

proptest! {
    #![proptest_config(config())]

    /// Mutated AVIF boxes and AV1 data must return errors rather than unwind.
    #[test]
    fn mutated_avif_files_do_not_panic(which in 0usize..4, cut in 0usize..700, edits in prop::collection::vec((0usize..700, any::<u8>()), 0..8)) {
        let mut bytes = match which {
            0 => include_bytes!("fixtures/avif/quadrants.avif").to_vec(),
            1 => include_bytes!("fixtures/avif/quadrants-alpha.avif").to_vec(),
            2 => include_bytes!("fixtures/avif/quadrants-grid.avif").to_vec(),
            // Its EXIF item and `irot` are read for the resolution.
            _ => include_bytes!("fixtures/avif/wide-rotated-300x150.avif").to_vec(),
        };
        for (at, byte) in edits {
            if let Some(slot) = bytes.get_mut(at) { *slot = byte; }
        }
        bytes.truncate(cut);
        let result = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            let params = json!({"name": "a.avif", "dataBase64": vectorcraft_format::base64_encode(&bytes)});
            let _ = no_panic(s.execute("document.open", &params));
            // A document to place in, also when the open failed.
            no_panic(s.execute("file.new", &json!({"width": 100, "height": 100}))).unwrap();
            let _ = no_panic(s.execute("file.place", &params));
        });
        prop_assert!(result.is_ok(), "a.avif: panicked: {:?}", result.err());
    }
}

/// The rich document with a hidden layer, saved as SVG with its editing data.
fn saved_svg() -> String {
    let mut d = rich_doc();
    if let Some(l) = d.layers.first_mut() {
        std::sync::Arc::make_mut(l).visible = false;
    }
    let opts = vectorcraft_svg::ExportOptions { hidden_layers: true, preserve_editing: true, ..Default::default() };
    vectorcraft_svg::export_full(&d, &opts, Some(&vectorcraft_format::save(&d, false))).svg
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn svg_mutated_save_never_panics(
        cut in 0usize..40_000,
        edits in prop::collection::vec((0usize..40_000, prop::sample::select(vec!['<', '>', '"', '/', '-', '9', 'e', '.', ' ', '#', '%', '&', ';', 'x', ']', 'A'])), 0..10),
    ) {
        let svg = mutate_text(&saved_svg(), cut, &edits);
        survive("mutated saved svg", || vectorcraft_engine::cmd::fileio::load("saved.svg", svg.as_bytes()).ok().map(|l| l.doc))?;
    }
}

// ---------- PDF saved with editing data ----------

/// The rich document saved as a PDF-compatible .ai (the native document embedded, uncompressed).
fn saved_ai() -> Vec<u8> {
    static AI: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    AI.get_or_init(|| {
        let r = rich_session().execute("document.save", &json!({"format": "ai", "compression": {"compressText": false}})).unwrap();
        vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
    })
    .clone()
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn ai_mutated_save_never_panics(
        cut in 0usize..200_000,
        flips in prop::collection::vec((0usize..200_000, prop::sample::select(vec![b'0', b'9', b'-', b'.', b' ', b'[', b']', b'<', b'>', b'/', b'(', b'{', b'"', 0u8, 0xff])), 0..10),
    ) {
        let mut b = saved_ai();
        for (i, c) in flips {
            let n = b.len();
            b[i % n] = c;
        }
        b.truncate(cut.min(b.len()).max(9));
        survive("mutated ai", || vectorcraft_engine::cmd::fileio::load("saved.ai", &b).ok().map(|l| l.doc))?;
    }
}

// ---------- PDF presets files ----------

/// Import PDF presets from `data`, then export with each one imported (and save the .ai).
fn pdf_presets(what: &str, data: &str) -> Result<(), TestCaseError> {
    survive_library(what, "pdf.preset.import", data, |s, r| {
        for name in r["imported"].as_array().into_iter().flatten() {
            let _ = no_panic(s.execute("document.exportPdf", &json!({"preset": name})));
            let _ = no_panic(s.execute("document.save", &json!({"format": "ai", "preset": name})));
        }
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn pdf_presets_garbage_never_panics(s in ".{0,300}", head in prop::sample::select(vec!["", "{\"format\": \"vcpdfpresets\", ", "{\"format\": \"vcpdfpresets\", \"presets\": [{\"name\": \"x\", \"settings\": "])) {
        pdf_presets("pdf presets garbage", &format!("{head}{s}"))?;
    }

    #[test]
    fn mutated_pdf_presets_never_panic(cut in 0usize..20_000, edits in prop::collection::vec(arb_edit(), 0..10)) {
        let text = saved("pdf.preset.export", json!({"names": ["VectorCraft Default", "Smallest File Size", "PDF/X-4:2010"]}));
        pdf_presets("mutated pdf presets", &mutate_text(&text, cut, &edits))?;
    }
}

// ---------- what Paste takes from other apps ----------

/// Load `p` into the clipboard with `cmd`, then paste it into a new document: neither may panic.
fn paste_from_elsewhere(cmd: &str, p: Value) -> Result<(), TestCaseError> {
    let r = catch_quiet(|| {
        let mut s = vectorcraft_engine::Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        if no_panic(s.execute(cmd, &p)).is_ok() {
            // Paste may refuse what it was given, e.g. a damaged PDF whose art spans more than the
            // canvas ("result would exceed the canvas"): an error is a fine outcome, a panic isn't.
            let _ = no_panic(s.execute("edit.paste", &json!({"center": [50, 50]})));
        }
    });
    prop_assert!(r.is_ok(), "{cmd}: panicked: {:?}", r.err());
    Ok(())
}

/// [`rich_pdf`], made once.
fn rich_pdf_once() -> Vec<u8> {
    static PDF: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    PDF.get_or_init(rich_pdf).clone()
}

/// `bytes` with `edits` (positions wrap around) cut to `cut` bytes, as base64.
fn mutated_b64(mut bytes: Vec<u8>, cut: usize, edits: &[(usize, u8)]) -> String {
    let n = bytes.len().max(1);
    for (at, b) in edits {
        if let Some(x) = bytes.get_mut(at % n) {
            *x = *b;
        }
    }
    bytes.truncate(cut.max(8));
    vectorcraft_format::base64_encode(&bytes)
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn pasted_bitmaps_never_panic(which in 0usize..4, cut in 0usize..400, edits in prop::collection::vec((0usize..120, any::<u8>()), 0..12)) {
        let (_, image) = raster_samples().swap_remove(which);
        paste_from_elsewhere("clipboard.importImage", json!({"dataBase64": mutated_b64(image, cut, &edits), "mime": "image/png"}))?;
    }

    #[test]
    fn pasted_pdf_never_panics(cut in 0usize..40_000, edits in prop::collection::vec((0usize..40_000, any::<u8>()), 0..12)) {
        paste_from_elsewhere("clipboard.importPdf", json!({"dataBase64": mutated_b64(rich_pdf_once(), cut, &edits)}))?;
    }

    // ASCII with control characters and line breaks, a mark and multi-byte characters (characters
    // no font has would send every layout to the slow font fallback).
    #[test]
    fn pasted_text_never_panics(text in r"[\x00-\x7f\u{300}\u{feff}\u{fffd}é€]{0,200}") {
        paste_from_elsewhere("clipboard.importText", json!({ "text": text }))?;
    }
}

// ---------- native files: compressed, and saved for older versions ----------

/// The rich document saved compressed, as v1 and as v2 (pretty).
fn native_samples() -> &'static [Vec<u8>] {
    use vectorcraft_format::{SaveOptions, save_with};
    static SAMPLES: std::sync::OnceLock<Vec<Vec<u8>>> = std::sync::OnceLock::new();
    SAMPLES.get_or_init(|| {
        let d = rich_doc();
        [
            SaveOptions { compress: true, ..SaveOptions::default() },
            SaveOptions { version: 1, ..SaveOptions::default() },
            SaveOptions { version: 2, pretty: true, ..SaveOptions::default() },
        ]
        .iter()
        .map(|o| save_with(&d, o).unwrap())
        .collect()
    })
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(bytes).unwrap();
    gz.finish().unwrap()
}

proptest! {
    #![proptest_config(config())]

    /// Damaged native files of every kind: flipped bytes and cuts in the compressed stream, in v1
    /// and v2 text, and in the text inside an intact compressed stream.
    #[test]
    fn native_mutated_files_never_panic(which in 0usize..4, cut in 0usize..80_000, edits in prop::collection::vec((0usize..80_000, any::<u8>()), 0..10)) {
        let samples = native_samples();
        let mut bytes = samples.get(which).cloned().unwrap_or_else(|| {
            let mut f = vectorcraft_format::save(&rich_doc(), false);
            f.truncate(cut.max(16));
            f
        });
        for &(at, b) in &edits {
            let n = bytes.len();
            bytes[at % n] = b;
        }
        if which < samples.len() {
            bytes.truncate(cut.max(2));
        } else {
            bytes = gzip(&bytes);
        }
        let _ = vectorcraft_format::sniff(&bytes);
        let _ = vectorcraft_format::preview(&bytes);
        preview_thumbnail(&bytes)?;
        survive("mutated native file", || vectorcraft_engine::cmd::fileio::load("x.vectorcraft", &bytes).ok().map(|l| l.doc))?;
    }

    /// Damaged native files carrying a preview, as their thumbnail is read from it: flipped bytes
    /// and cuts anywhere, the embedded PNG's included (inline, and after the JSON in v4).
    #[test]
    fn preview_thumbnails_read_mutated_files_without_panicking(which in 0usize..5, cut in 0usize..40_000, edits in prop::collection::vec((0usize..40_000, any::<u8>()), 0..10), tail in any::<bool>()) {
        let mut bytes = previewed_samples()[which].clone();
        let n = bytes.len();
        for &(at, b) in &edits {
            // Half the cases hit the end of the file: the PNG after the JSON.
            let at = if tail { n - 1 - at % n.min(16_000) } else { at % n };
            bytes[at] = b;
        }
        // The tail cases keep the whole file, so the damaged PNG is what gets read.
        if !tail {
            bytes.truncate(cut.max(2));
        }
        preview_thumbnail(&bytes)?;
    }
}

/// The rich document saved with an embedded preview: a small one and a large one, in the JSON as
/// VectorCraft writes it (uncompressed and compressed), and the large one kept after the JSON as
/// another writer may keep it (v4, uncompressed and compressed).
fn previewed_samples() -> &'static [Vec<u8>; 5] {
    use vectorcraft_format::{BLOB_MAGIC, SaveOptions, save_with};
    static SAMPLES: std::sync::OnceLock<[Vec<u8>; 5]> = std::sync::OnceLock::new();
    SAMPLES.get_or_init(|| {
        let png = |w: u32, h: u32| {
            // Noise, so the PNG stays large (past INLINE_MAX) when it is the big one.
            let img = image::RgbImage::from_fn(w, h, |x, y| {
                let v = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(2_246_822_519);
                image::Rgb([(v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8])
            });
            let mut out = Vec::new();
            img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
            out
        };
        let (small, big) = (png(16, 8), png(96, 96));
        assert!(big.len() > vectorcraft_format::INLINE_MAX);
        let d = rich_doc();
        let save =
            |preview: &Vec<u8>, compress| save_with(&d, &SaveOptions { preview: Some(preview.clone()), compress, ..SaveOptions::default() }).unwrap();
        // Saved without a preview, then given one after the data that follows the JSON.
        let mut after = save_with(&d, &SaveOptions { version: 4, ..SaveOptions::default() }).unwrap();
        let tail = match after.windows(BLOB_MAGIC.len()).position(|w| w == BLOB_MAGIC) {
            Some(at) => after.len() - at - BLOB_MAGIC.len(),
            None => {
                after.extend_from_slice(BLOB_MAGIC);
                0
            }
        };
        let field = format!("{{\"preview\":{{\"mime\":\"image/png\",\"blob\":[{tail},{}]}},", big.len());
        assert_eq!(after.first(), Some(&b'{'));
        after.splice(0..1, field.bytes());
        after.extend_from_slice(&big);
        assert_eq!(vectorcraft_format::preview_checked(&after).unwrap(), Some(big.clone()));
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, &after).unwrap();
        let after_gz = gz.finish().unwrap();
        assert_eq!(vectorcraft_format::preview_checked(&after_gz).unwrap(), Some(big.clone()));
        [save(&small, false), save(&big, false), save(&big, true), after, after_gz]
    })
}

/// A thumbnail read from the embedded preview with the bounded extractor.
fn preview_thumbnail(bytes: &[u8]) -> Result<(), TestCaseError> {
    catch_quiet(|| {
        let _ = vectorcraft_quicklook::thumbnail(bytes, 128.0, 96.0);
    })
    .map_err(|msg| TestCaseError::fail(format!("preview thumbnail: panicked: {msg}")))
}

// ---------- generated art objects' saved fields ----------

/// A native document holding one generated art object (a square drawn by plug-in
/// `org.example.gen`), as pretty JSON text.
fn generated_sample() -> Value {
    use std::sync::Arc;
    use vectorcraft_doc::generated::GeneratedArt;
    use vectorcraft_doc::{Node, NodeId};
    let mut d = Document::new(200.0, 200.0);
    let layer = d.layers.first().map(|l| l.id);
    let square = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 60.0, 60.0)), Default::default());
    let mut g = Node::group(NodeId(0), vec![Arc::new(square)]);
    g.id = d.alloc_id();
    let mut params = serde_json::Map::new();
    params.insert("size".into(), json!(50));
    g.extras_mut().generated = Some(Box::new(GeneratedArt::new("org.example.gen", "Squares", params)));
    d.insert(layer, usize::MAX, g).unwrap();
    serde_json::from_slice(&vectorcraft_format::save(&d, true)).unwrap()
}

/// The object of `v` (a native file's JSON) that holds a `generated` field.
fn generated_node(v: &mut Value) -> Option<&mut Value> {
    match v {
        Value::Object(o) if o.contains_key("generated") => Some(v),
        Value::Object(o) => o.values_mut().find_map(generated_node),
        Value::Array(a) => a.iter_mut().find_map(generated_node),
        _ => None,
    }
}

/// Any JSON a damaged or hand-made file may hold in a saved field: strings (empty, long, with NUL,
/// control, bidi and path characters), numbers, booleans, null, lists and objects.
fn arb_saved_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<f64>().prop_map(|f| serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number)),
        ".{0,80}".prop_map(Value::from),
        prop::sample::select(vec!["org.example.gen", "org.example.gen ", "../x", "a\u{0}b", "\u{202e}gen", "", "x.y-z_1"]).prop_map(Value::from),
        (0usize..200_000).prop_map(|n| Value::from("p".repeat(n))),
    ];
    leaf.prop_recursive(3, 24, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(Value::from),
            prop::collection::btree_map("[a-z_]{0,8}", inner, 0..6).prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

proptest! {
    #![proptest_config(config())]

    /// A generated art object's saved plug-in id, name, parameters, transforms, scales and hash
    /// replaced by anything, and the whole field too: the file opens without running a plug-in and
    /// keeps the art, or is refused; an id is kept only when it is a plug-in id. It then renders,
    /// exports and saves.
    #[test]
    fn generated_art_saved_fields_never_panic_and_keep_the_art(field in 0usize..9, value in arb_saved_value()) {
        let mut v = generated_sample();
        let node = generated_node(&mut v).unwrap();
        let art = node["kind"].clone();
        let id = vectorcraft_doc::NodeId(node["id"].as_u64().unwrap());
        match ["plugin", "name", "params", "transform", "strokeScale", "effectScale", "patternTransform", "hash"].get(field) {
            Some(key) => node["generated"][*key] = value,
            None => node["generated"] = value,
        }
        let bytes = serde_json::to_vec(&v).unwrap();
        let loaded = vectorcraft_engine::cmd::fileio::load("x.vectorcraft", &bytes);
        if let Ok(l) = &loaded {
            // The group keeps its art whatever was read of its generated art fields.
            let group = l.doc.node(id);
            prop_assert!(group.is_some(), "the group is gone");
            prop_assert_eq!(group.map(|n| serde_json::to_value(&n.kind).unwrap()), Some(art));
            let mut plugins = vec![];
            l.doc.walk(|n| {
                if let Some(g) = n.extras().generated.as_deref() {
                    plugins.push(g.plugin.clone());
                }
            });
            for plugin in &plugins {
                prop_assert!(plugin.is_empty() || vectorcraft_doc::generated::valid_id(plugin), "{plugin:?}");
            }
        }
        survive("generated art fields", || loaded.ok().map(|l| l.doc))?;
    }
}

/// A native file whose area type has 2^60 rows, 2^60 columns, or 2^32 of each (their product
/// overflows) opens with 100 in place of each count over 100, and renders and exports.
#[test]
fn native_area_type_with_2_to_the_60_rows_or_columns_opens_renders_and_exports() {
    let mut s = vectorcraft_engine::Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let made = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "word ".repeat(40), "area": {"width": 300, "height": 120}})).unwrap();
    let id = vectorcraft_doc::NodeId(made["id"].as_u64().unwrap());
    let mut d = (*s.doc().unwrap().doc).clone();
    for (rows, columns) in [(1 << 60, 1), (1, 1 << 60), (1 << 32, 1 << 32)] {
        let Some(vectorcraft_doc::NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("area type") };
        t.area.rows = rows;
        t.area.columns = columns;
        let file = vectorcraft_format::base64_encode(&vectorcraft_format::save(&d, false));
        s.execute("document.open", &json!({"name": "x.vectorcraft", "dataBase64": file})).unwrap();
        let opened = (*s.doc().unwrap().doc).clone();
        let Some(vectorcraft_doc::NodeKind::Text(t)) = opened.node(id).map(|n| &n.kind) else { panic!("area type") };
        assert_eq!((t.area.rows, t.area.columns), (rows.min(100), columns.min(100)));
        survive("area type in 2^60 rows or columns", || Some(opened)).unwrap();
    }
}

/// The rich document as EPS (with a preview, a thumbnail and the document it carries), and the
/// document read back from it.
fn eps_sample() -> Vec<u8> {
    let mut s = rich_session();
    let r = s.execute("document.export", &json!({"format": "eps", "useArtboards": false})).unwrap();
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
}

proptest! {
    #![proptest_config(config())]

    /// Damaged EPS files: their sections, embedded document and thumbnail read as nothing, or as
    /// a document that renders and exports.
    #[test]
    fn eps_mutated_files_never_panic(cut in 0usize..400_000, edits in prop::collection::vec((0usize..400_000, any::<u8>()), 0..12)) {
        static SAMPLE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let mut bytes = SAMPLE.get_or_init(eps_sample).clone();
        for &(at, b) in &edits {
            let n = bytes.len();
            bytes[at % n] = b;
        }
        bytes.truncate(cut.max(4));
        let _ = vectorcraft_eps::sections(&bytes);
        let _ = vectorcraft_eps::thumbnail(&bytes);
        survive("mutated EPS file", || vectorcraft_eps::native(&bytes).and_then(|n| vectorcraft_format::load(&n).ok()))?;
    }

    /// Damaged EPS files without the document: the PostScript interpreter (or the preview
    /// fallback) reads them as an error or a document.
    #[test]
    fn eps_mutated_postscript_never_panics(cut in 0usize..400_000, edits in prop::collection::vec((0usize..400_000, any::<u8>()), 0..12)) {
        static SAMPLE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let mut bytes = SAMPLE.get_or_init(foreign_eps_sample).clone();
        for &(at, b) in &edits {
            let n = bytes.len();
            bytes[at % n] = b;
        }
        bytes.truncate(cut.max(4));
        survive("mutated EPS PostScript", || vectorcraft_eps::import(&bytes).ok().map(|r| r.document))?;
    }

    /// A damaged EPS another app copied: Paste reads it as an error or as objects.
    #[test]
    fn pasted_eps_never_panics(cut in 0usize..400_000, edits in prop::collection::vec((0usize..400_000, any::<u8>()), 0..12)) {
        static SAMPLE: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        paste_from_elsewhere("clipboard.importEps", json!({"dataBase64": mutated_b64(SAMPLE.get_or_init(foreign_eps_sample).clone(), cut, &edits)}))?;
    }

    /// Damaged FreeHand clipboard data: Paste reads it as an error or as objects.
    #[test]
    fn pasted_freehand_data_never_panics(version in 8u8..=11, cut in 0usize..8_000, edits in prop::collection::vec((0usize..8_000, any::<u8>()), 0..12)) {
        let bytes = vectorcraft_freehand::synth::demo_at(version);
        paste_from_elsewhere("clipboard.importFreeHand", json!({"dataBase64": mutated_b64(bytes, cut, &edits)}))?;
    }

    /// Any bytes read on a paste's thread as a type of art another app copies: an error or objects,
    /// and the checks of what was read hold.
    #[test]
    fn art_read_from_any_bytes_never_panics(
        mime in prop::sample::select(vec![clipboard::FREEHAND_9, clipboard::AICB, clipboard::EPS, clipboard::EMF]),
        head in prop::sample::select(vec![&b""[..], b"AGD4", b"%!PS-Adobe-3.0\n%AI3_TemplateBox: 0 0 0 0\n%%EndComments\n%%EndSetup\n", b"\xC5\xD0\xD3\xC6"]),
        tail in prop::collection::vec(any::<u8>(), 0..512),
    ) {
        let bytes = [head, &tail].concat();
        let r = catch_quiet(|| {
            // The read turns a reader's panic into an internal error.
            let _ = no_panic(clipboard::read_art(mime, &bytes).map(|read| json!([read.is_preview(), read.is_picture()])));
        });
        prop_assert!(r.is_ok(), "{mime}: panicked: {:?}", r.err());
    }

    /// Hostile PostScript programs: operators in any order with any operands, opened and placed;
    /// as files in the legacy Illustrator format too (the creator line is what turns on its
    /// documented `u` … `U` groups), the groups unbalanced, deep and among clips; in a layer, which
    /// the editing data reader reads from the program too, or after a setup without a layer, which
    /// it reads with the art on one layer.
    #[test]
    fn eps_hostile_programs_never_panic(tokens in prop::collection::vec(arb_ps_token(), 0..60), illustrator in any::<bool>(), layers in any::<bool>()) {
        let head = if illustrator { "%%Creator: Adobe Illustrator(R) 8.0\n%%EndComments\n/u {} def /U {} def\n%%BeginSetup\n%%EndSetup" } else { "%%EndComments" };
        let (open, close) = if layers {
            ("/Lb {10 {pop} repeat} def /Ln {pop} def /LB {} def\n%AI5_BeginLayer\n1 1 1 1 0 0 -1 0 0 0 Lb\n(L) Ln\n", "\nLB\n%AI5_EndLayer--")
        } else {
            ("", "")
        };
        let ps = format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 200 200\n{head}\n{open}{}{close}\nshowpage\n", tokens.join(" "));
        survive("hostile PostScript", || vectorcraft_engine::cmd::fileio::load("x.eps", ps.as_bytes()).ok().map(|l| l.doc))?;
        let r = catch_quiet(|| {
            let mut s = rich_session();
            let _ = no_panic(s.execute("file.place", &json!({"name": "x.eps", "dataBase64": vectorcraft_format::base64_encode(ps.as_bytes())})));
        });
        r.map_err(|msg| TestCaseError::fail(format!("placing hostile PostScript panicked: {msg}")))?;
    }

    /// Hostile PostScript programs in `.ps` files whose header is only `%!`: opened, placed, and
    /// pasted as a copied file is.
    #[test]
    fn ps_hostile_programs_never_panic(tokens in prop::collection::vec(arb_ps_token(), 0..60)) {
        let ps = format!("%!\n{}\nshowpage\n", tokens.join(" "));
        survive("hostile .ps", || vectorcraft_engine::cmd::fileio::load("x.ps", ps.as_bytes()).ok().map(|l| l.doc))?;
        let r = catch_quiet(|| {
            let mut s = rich_session();
            let _ = no_panic(s.execute("file.place", &json!({"name": "x.ps", "dataBase64": vectorcraft_format::base64_encode(ps.as_bytes())})));
        });
        r.map_err(|msg| TestCaseError::fail(format!("placing a hostile .ps panicked: {msg}")))?;
        paste_from_elsewhere("clipboard.importEps", json!({"dataBase64": vectorcraft_format::base64_encode(ps.as_bytes())}))?;
    }

    /// Any bytes read by `readhexstring` or `readline` into strings of any length, from the
    /// program's own file, through a filter decoded when first read, or from a file being run:
    /// read as data, or as an error.
    #[test]
    fn eps_readhexstring_and_readline_data_never_panic(
        data in prop::collection::vec(prop::sample::select(vec![b'0', b'9', b'a', b'F', b'g', b' ', b'\t', b'\r', b'\n', b'>', b'%', b'(', 0u8, 0xff]), 0..300),
        len in 0usize..40,
        line in any::<bool>(),
        source in 0usize..3,
    ) {
        let op = if line { "readline" } else { "readhexstring" };
        let file = if source == 1 { "currentfile /ASCIIHexDecode filter" } else { "currentfile" };
        let reads = format!("/s {len} string def /f {file} def 30 {{ f s {op} pop pop }} repeat");
        let mut bytes = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".to_vec();
        if source == 2 {
            bytes.extend_from_slice(format!("currentfile 0 (endstream) /SubFileDecode filter cvx exec\n{reads}\n").as_bytes());
            bytes.extend_from_slice(&data);
            bytes.extend_from_slice(b"\nendstream\nshowpage\n");
        } else {
            bytes.extend_from_slice(format!("{reads}\n").as_bytes());
            bytes.extend_from_slice(&data);
            bytes.extend_from_slice(b"\nshowpage\n");
        }
        survive("readhexstring and readline data", || vectorcraft_eps::import(&bytes).ok().map(|r| r.document))?;
    }

    /// Damaged or hostile CMYK images (a CMYK JPEG, an image with a key color): read as images,
    /// or as an error.
    #[test]
    fn eps_cmyk_images_never_panic(cut in 0usize..2_500, edits in prop::collection::vec((0usize..2_500, prop::sample::select(vec!['0', '9', 'f', 'a', ' ', '\n', '<', '>', '/', '[', ']', '(', ')', '-'])), 0..12)) {
        let text = mutate_text(&cmyk_images_eps(), cut, &edits);
        survive("mutated EPS CMYK images", || vectorcraft_eps::import(text.as_bytes()).ok().map(|r| r.document))?;
    }

    /// Damaged or hostile CCITT fax images (Group 4 and Group 3 data, their parameters): read as
    /// images, or as an error.
    #[test]
    fn eps_ccitt_images_never_panic(cut in 0usize..800, edits in prop::collection::vec((0usize..800, prop::sample::select(vec!['0', '1', '9', 'f', '8', ' ', '\n', '<', '>', '/', '-', 't', 'e'])), 0..12)) {
        let text = mutate_text(&ccitt_images_eps(), cut, &edits);
        survive("mutated EPS CCITT images", || vectorcraft_eps::import(text.as_bytes()).ok().map(|r| r.document))?;
    }

    /// TIFF-predicted Flate data (Predictor 2) at every depth the filter accepts, with any bytes, 1 to 5
    /// colors and 1 to 39 columns, read by images of up to 23 × 7 pixels at 1, 2, 4, 8, 12 or 16 bits:
    /// read as an image, or as an error.
    #[test]
    fn eps_tiff_predicted_images_never_panic(
        data in prop::collection::vec(any::<u8>(), 0..300),
        bpc in prop::sample::select(vec![1u8, 2, 4, 8, 16]),
        colors in 1u8..6,
        columns in 1u16..40,
        image_bpc in prop::sample::select(vec![1u8, 2, 4, 8, 12, 16]),
        (width, height) in (1u8..24, 1u8..8),
    ) {
        let hex: String = deflated(&data).iter().map(|b| format!("{b:02x}")).collect();
        let text = format!(
            "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n40 30 scale {width} {height} {image_bpc} [{width} 0 0 -{height} 0 {height}] \
             currentfile /ASCIIHexDecode filter << /Predictor 2 /Colors {colors} /BitsPerComponent {bpc} /Columns {columns} >> /FlateDecode filter image\n\
             {hex}>\nshowpage\n%%EOF\n"
        );
        survive("TIFF-predicted EPS images", || vectorcraft_eps::import(text.as_bytes()).ok().map(|r| r.document))?;
    }

    /// Damaged or hostile TrueType data in a Type 42 font that a composite font shows (its table
    /// directory and its glyphs), any glyph index: drawn, measured and outlined, or left out.
    #[test]
    fn eps_type42_glyphs_never_panic(
        head in prop::collection::vec((0usize..2048, any::<u8>()), 0..12),
        body in prop::collection::vec((0usize..TYPE42_FONT.len(), any::<u8>()), 0..12),
        gid in 0u32..70_000,
    ) {
        let mut font = TYPE42_FONT.to_vec();
        for (at, b) in head.into_iter().chain(body) {
            if let Some(x) = font.get_mut(at) {
                *x = b;
            }
        }
        let text = type42_composite_eps(&font, gid);
        survive("damaged Type 42 glyphs", || vectorcraft_eps::import(text.as_bytes()).ok().map(|r| r.document))?;
    }

    /// CID-keyed fonts with hostile CMaps (codespace ranges of any length, mappings past them)
    /// and Type 0 CIDFonts with damaged binary data (offset table, charstrings, subroutine table,
    /// any FDBytes and GDBytes), shown with any bytes: drawn, measured and outlined, or refused.
    #[test]
    fn eps_cid_fonts_never_panic(
        space in prop::collection::vec((prop::collection::vec(any::<u8>(), 0..6), prop::collection::vec(any::<u8>(), 0..6)), 0..4),
        cids in prop::collection::vec((prop::collection::vec(any::<u8>(), 1..5), any::<u16>()), 0..6),
        data in prop::collection::vec(any::<u8>(), 0..200),
        fd_bytes in 0u8..6,
        gd_bytes in 0u8..6,
        len_iv in -2i8..8,
        shown in prop::collection::vec(any::<u8>(), 0..24),
    ) {
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let ranges: String = space.iter().map(|(lo, hi)| format!("<{}> <{}>\n", hex(lo), hex(hi))).collect();
        let maps: String = cids.iter().map(|(c, cid)| format!("<{}> <{}> {cid}\n", hex(c), hex(c))).collect();
        let text = format!(
            "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n\
             /CIDInit /ProcSet findresource begin 20 dict begin /CIDFontName /F def /CIDFontType 0 def\n\
             /FDArray [4 dict begin /FontMatrix [0.001 0 0 0.001 0 0] def /Private 4 dict dup begin /lenIV {len_iv} def\n\
             /SubrMapOffset 3 def /SDBytes 2 def /SubrCount 4 def end def currentdict end] def\n\
             /CIDMapOffset 0 def /FDBytes {fd_bytes} def /GDBytes {gd_bytes} def /CIDCount 40 def\n\
             (Hex) {} StartData\n{}\n\
             /CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /M def\n\
             {} begincodespacerange\n{ranges}endcodespacerange\n{} begincidrange\n{maps}endcidrange\n\
             endcmap CMapName currentdict /CMap defineresource pop end end\n\
             /C /M [/F] composefont 40 scalefont setfont 10 20 moveto <{}> show <{}> stringwidth pop pop\n\
             10 60 moveto <{}> true charpath fill\nshowpage\n%%EOF\n",
            data.len(), hex(&data), space.len(), cids.len(), hex(&shown), hex(&shown), hex(&shown)
        );
        survive("hostile CID-keyed fonts", || vectorcraft_eps::import(text.as_bytes()).ok().map(|r| r.document))?;
    }

    /// Embedded Type 1 fonts whose encrypted part is damaged or hostile (any bytes, binary or
    /// hexadecimal), shown, measured and outlined: drawn, or left out.
    #[test]
    fn eps_type1_programs_never_panic(
        part in prop::collection::vec(any::<u8>(), 0..400),
        hex in any::<bool>(),
        shown in prop::collection::vec(any::<u8>(), 0..12),
    ) {
        let hexed = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        // Bytes that would end the part early are left out, as `cleartomark` ends it.
        let part: Vec<u8> = part.into_iter().filter(|b| *b != b'c').collect();
        let mut bytes = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n\
            12 dict begin /FontName /T1 def /FontType 1 def /FontMatrix [0.001 0 0 0.001 0 0] def /FontBBox [0 0 1000 1000] def\n\
            /Encoding StandardEncoding def currentdict end currentfile eexec\n"
            .to_vec();
        if hex {
            bytes.extend(hexed(&part).into_bytes());
        } else {
            bytes.extend(part);
        }
        bytes.extend(format!("\n{}\ncleartomark\n/T1 findfont 40 scalefont setfont 10 20 moveto <{}> show <{}> stringwidth pop pop\n\
            10 60 moveto <{}> true charpath fill\nshowpage\n%%EOF\n", "0".repeat(512), hexed(&shown), hexed(&shown), hexed(&shown)).into_bytes());
        survive("hostile Type 1 programs", || vectorcraft_eps::import(&bytes).ok().map(|r| r.document))?;
    }
}

/// The TrueType font [`type42_composite_eps`] carries.
const TYPE42_FONT: &[u8] = include_bytes!("../../../assets/fonts/SourceSans3-Regular.ttf");

/// An EPS showing glyph `gid` of TrueType font `font` through a Type 42 font and a composite font
/// over it, and measuring and outlining it.
fn type42_composite_eps(font: &[u8], gid: u32) -> String {
    let sfnts: String = font.chunks(32_000).map(|c| format!("<{}>\n", c.iter().map(|b| format!("{b:02x}")).collect::<String>())).collect();
    format!(
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n\
         10 dict begin /FontName /T42 def /FontType 42 def /FontMatrix [1 0 0 1 0 0] def /FontBBox [0 0 1 1] def /PaintType 0 def\n\
         /Encoding 256 array def 0 1 255 {{ Encoding exch /.notdef put }} for Encoding 1 /c01 put\n\
         /CharStrings 2 dict def CharStrings begin /.notdef 0 def /c01 {gid} def end /sfnts [\n{sfnts}] def FontName currentdict end definefont pop\n\
         16 dict begin /FontName /Comp def /FontType 0 def /FontMatrix [1 0 0 1 0 0] def /FMapType 2 def /Encoding [0] def\n\
         /FDepVector [/T42 findfont] def FontName currentdict end definefont pop\n\
         /Comp findfont 40 scalefont setfont 10 20 moveto (\\000\\001\\000\\001) show (\\000\\001) stringwidth pop pop\n\
         10 60 moveto (\\000\\001) true charpath fill\nshowpage\n%%EOF\n"
    )
}

/// [`type42_composite_eps`] as it is: the glyph draws as filled outlines, not as type.
#[test]
fn the_type42_fixture_draws_its_glyphs() {
    let r = vectorcraft_eps::import(type42_composite_eps(TYPE42_FONT, 9).as_bytes()).unwrap();
    assert!(r.warnings.is_empty() && !r.preview, "{:?}", r.warnings);
    let mut kinds = vec![];
    r.document.walk(|n| kinds.push(n.kind_label()));
    assert!(!kinds.contains(&"Text") && kinds.iter().filter(|k| **k == "Path").count() >= 3, "{kinds:?}");
}

/// An EPS with two 8 × 3 CCITT fax images that the PostScript interpreter reads, coded by hand from
/// ITU-T T.4 and T.6: two rows of white 2, black 4, white 2 over a black row. The first is Group 4
/// (horizontal, vertical 0 and vertical ±2 modes, then EOFB), the second Group 3 one-dimensional
/// with an EOL before each row and six at the end, drawn as an image mask.
fn ccitt_images_eps() -> String {
    "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\ngsave 40 30 scale \
     8 3 1 [8 0 0 -3 0 3] currentfile /ASCIIHexDecode filter << /K -1 /Columns 8 /Rows 3 >> /CCITTFaxDecode filter image\n\
     2efc20c0040040>\ngrestore 50 50 translate 40 30 scale \
     8 3 false [8 0 0 -3 0 3] currentfile /ASCIIHexDecode filter << /Columns 8 /EndOfLine true /BlackIs1 false >> /CCITTFaxDecode filter imagemask\n\
     00176e002edc004d45001001001001001001>\nshowpage\n%%EOF\n"
        .to_string()
}

/// [`ccitt_images_eps`] as it is: both images draw their rows (`B` black, `w` white), without a
/// warning. The image comes in as it is; the image mask as a grayscale image of what it paints
/// (black, the rest white) that its fill color colorizes (`colorized:`).
#[test]
fn the_ccitt_images_fixture_reads_both_images() {
    let r = vectorcraft_eps::import(ccitt_images_eps().as_bytes()).unwrap();
    assert!(r.warnings.is_empty() && !r.preview, "{:?}", r.warnings);
    let d = &r.document;
    let shade = |p: &image::Rgba<u8>| match p.0 {
        [_, _, _, 0] => '.',
        [r, ..] if r < 128 => 'B',
        _ => 'w',
    };
    let mut found = vec![];
    d.walk(|n| {
        if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
            let px = craft_image_codecs::decode(&d.images[&im.key].bytes)
                .map(|__cimg| {
                    let (__w, __h) = __cimg.dimensions();
                    match (__cimg.layout(), __cimg.sample_type()) {
                        (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                            image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                        }
                        (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                            image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                        }
                        (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                            image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                        }
                        _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
                    }
                })
                .unwrap()
                .to_rgba8();
            let rows = px.pixels().map(shade).collect::<String>();
            found.push(if n.extras().colorize.is_some() { format!("colorized:{rows}") } else { rows });
        }
    });
    assert_eq!(found, ["wwBBBBwwwwBBBBwwBBBBBBBB", "colorized:wwBBBBwwwwBBBBwwBBBBBBBB"]);
}

/// An EPS with CMYK images that the PostScript interpreter reads: a CMYK JPEG through `DCTDecode`
/// (Adobe's inverted samples), and an image whose key color hides a pixel.
fn cmyk_images_eps() -> String {
    use vectorcraft_render::encode::jpeg::{ColorModel, JpegOptions, encode};
    let o = JpegOptions { color_model: ColorModel::Cmyk, embed_icc: false, ..JpegOptions::default() };
    let jpeg = encode(&[0, 102, 255, 0].repeat(16), 4, 4, 90, None, &o).unwrap();
    let hex: String = jpeg.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n/DeviceCMYK setcolorspace gsave 40 40 scale \
         << /ImageType 1 /Width 4 /Height 4 /BitsPerComponent 8 /Decode [1 0 1 0 1 0 1 0] /ImageMatrix [4 0 0 -4 0 4] \
         /DataSource currentfile /ASCIIHexDecode filter /DCTDecode filter >> image\n{hex}>\ngrestore 50 50 translate 40 40 scale \
         << /ImageType 4 /Width 2 /Height 1 /BitsPerComponent 8 /Decode [0 1 0 1 0 1 0 1] /ImageMatrix [2 0 0 -1 0 1] \
         /MaskColor [10 20 30 40] /DataSource <0a141e28 00667f08> >> image\nshowpage\n%%EOF\n"
    )
}

/// [`cmyk_images_eps`] as it is: both images keep their ink amounts, the keyed one with its mask.
#[test]
fn the_cmyk_images_fixture_reads_its_inks_and_mask() {
    let r = vectorcraft_eps::import(cmyk_images_eps().as_bytes()).unwrap();
    assert!(r.warnings.is_empty() && !r.preview, "{:?}", r.warnings);
    let d = &r.document;
    let mut found = vec![];
    d.walk(|n| {
        if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
            found.push((d.images[&im.key].cmyk().map(|i| i.data.len()), n.extras().mask.is_some()));
        }
    });
    assert_eq!(found, [(Some(64), false), (Some(8), true)]);
}

/// [`eps_sample`] as another app would write it: without the document it carries, so its
/// PostScript is read.
fn foreign_eps_sample() -> Vec<u8> {
    let mut bytes = eps_sample();
    let marker = b"%VectorCraft_BeginData: native";
    let at = bytes.windows(marker.len()).position(|w| w == marker).unwrap();
    bytes[at + marker.len() - 1] = b'x';
    bytes
}

/// The operators and operands of a hostile PostScript program.
fn arb_ps_token() -> impl Strategy<Value = String> {
    prop_oneof![
        arb_num(),
        prop::sample::select(vec![
            "moveto", "lineto", "curveto", "rlineto", "rmoveto", "closepath", "fill", "eofill", "stroke", "clip", "eoclip", "newpath",
            "gsave", "grestore", "save", "restore", "concat", "translate", "scale", "rotate", "setlinewidth", "setdash", "setgray",
            "setrgbcolor", "setcmykcolor", "sethsbcolor", "setcolorspace", "setcolor", "setpattern", "makepattern", "shfill", "arc", "arcn",
            "arct", "arcto", "rectfill", "rectclip", "rectstroke", "image", "imagemask", "colorimage", "currentfile", "filter",
            "readhexstring", "readstring", "readline", "show", "stringwidth", "charpath", "findfont", "scalefont", "makefont", "setfont", "selectfont",
            "def", "bind", "load", "dup", "exch", "pop", "roll", "index", "copy", "for", "repeat", "loop", "exit", "if", "ifelse", "exec",
            "stopped", "begin", "end", "dict", "array", "string", "get", "put", "getinterval", "putinterval", "aload", "astore", "forall",
            "[", "]", "<<", ">>", "{", "}", "matrix", "currentmatrix", "setmatrix", "transform", "itransform", "invertmatrix", "pathbbox",
            "clippath", "initclip", "currentpoint", "eexec", "cleartomark", "mark", "counttomark", "showpage", "gstate", "setgstate",
            "clipsave", "cliprestore", "languagelevel", "cvx", "findresource", "defineresource", "undefineresource", "resourcestatus",
            "resourceforall", "/Category", "/Generic", "/ProcSet", "(*)", "(G?n*\\\\*?)", "{pop}", "8 string",
            "(*) {pop} 8 string /Category resourceforall", "/Generic /Category findresource dup length dict copy /Category defineresource",
            "dictstack", "8 array", "1183615869 internaldict", "cshow", "currentsystemparams", "currentuserparams", "flushfile", "xcheck",
            "systemdict", "/userdict", "SharedFontDirectory", "(1 2 add) 0 () /SubFileDecode filter cvx exec", "currentfile cvx exec",
            "/p { (p) 0 () /SubFileDecode filter cvx exec } def p", "currentfile 0 () /SubFileDecode filter cvx exec", "cvlit", "{ (a) cshow }",
            "/ASCII85Decode", "/ASCIIHexDecode", "/FlateDecode", "/RunLengthDecode", "/LZWDecode", "/DCTDecode", "/SubFileDecode",
            "/CCITTFaxDecode", "<< /K -1 /Columns 8 /Rows 3 >> /CCITTFaxDecode", "<< /K 2 /Columns 99999 /EndOfLine true /EncodedByteAlign true /BlackIs1 true >>",
            "/DeviceRGB", "/DeviceCMYK", "/DeviceGray", "/Pattern", "/x", "x", "/Helvetica", "(abc)", "<ff00>", "<~87cURD]i,\"Ebo80~>",
            "true", "false", "null", "[/Separation (S) /DeviceCMYK {dup dup dup}]", "[/Indexed /DeviceRGB 1 <ff000000ff00>]",
            "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 1 1] /Function << /FunctionType 2 /C0 [0 0 0] /C1 [1 1 1] /N 1 >> >>",
            "<< /PatternType 2 /Shading << /ShadingType 3 /ColorSpace /DeviceGray /Coords [0 0 0 9 9 9] /Function << /FunctionType 3 /Functions [] /Bounds [] /Encode [] >> >> >>",
            "<< /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 8 /ImageMatrix [2 0 0 2 0 0] /DataSource (abcdefghijkl) >>",
            "u", "U", "u u u", "U U", "{ u } 300 repeat", "1 1 300 { pop u 0 0 9 9 rectclip } for",
            // Probing, files, forms and devices.
            "status", "token", "bytesavailable", "resetfile", "pdfmark", "execform", "nulldevice", "strokepath", "pathforall",
            "currenthsbcolor", "currentcolorrendering", "gcheck", "rootfont", "setcachedevice2", "writestring", "(%stdout) (w) file",
            "//x", "{ //dup }", "/ReusableStreamDecode", "currentfile /ASCII85Decode filter /ReusableStreamDecode filter",
            "<< /Predictor 12 /Columns 2 /Colors 1 >> /FlateDecode", "<< /Predictor 2 /Colors 3 /BitsPerComponent 4 /Columns 3 >> /LZWDecode",
            "<< /Predictor 2 /BitsPerComponent 16 /Columns 5 >> /FlateDecode", "<< /FormType 1 /BBox [0 0 9 9] /PaintProc { pop 0 0 5 5 rectfill } >>",
            // Tiling patterns, uncoloured ones and patterns drawing patterns.
            "<< /PatternType 1 /PaintType 1 /XStep 5 /YStep 5 /BBox [0 0 5 5] /PaintProc { pop 0 0 3 3 rectfill } >> matrix makepattern",
            "<< /PatternType 1 /PaintType 2 /XStep 5 /YStep 5 /BBox [0 0 5 5] /PaintProc { pop dup setpattern 0 0 3 3 rectfill } >>",
            "[/Pattern /DeviceRGB] setcolorspace", "1 0 0", "setpattern",
            // Mesh and function shadings, sampled functions.
            "<< /ShadingType 4 /ColorSpace /DeviceGray /DataSource [0 0 0 0 0 9 0 1 0 0 9 1 1 9 9 0] >>",
            "<< /ShadingType 5 /ColorSpace /DeviceGray /VerticesPerRow 2 /DataSource [0 0 0 9 0 1 0 9 1 9 9 0] >>",
            "<< /ShadingType 6 /ColorSpace /DeviceGray /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 9 0 9 0 1] /DataSource <00ff10ff20ff30> >>",
            "<< /ShadingType 7 /ColorSpace /DeviceRGB /BitsPerCoordinate 32 /BitsPerComponent 16 /BitsPerFlag 8 /Decode [0 9 0 9 0 1 0 1 0 1] /DataSource (abc) >>",
            "<< /ShadingType 1 /ColorSpace /DeviceGray /Function << /FunctionType 0 /Domain [0 1 0 1] /Range [0 1] /Size [2 2] /BitsPerSample 8 /DataSource <00ff00ff> >> >>",
            "<< /FunctionType 0 /Domain [0 1] /Range [0 1 0 1 0 1] /Size [99999999] /BitsPerSample 32 /DataSource () >>",
            // Masked images.
            "<< /ImageType 3 /InterleaveType 1 /DataDict << /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 8 /ImageMatrix [2 0 0 2 0 0] /DataSource (abcdefghijklmnop) >> /MaskDict << /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 1 /ImageMatrix [2 0 0 2 0 0] >> >>",
            "<< /ImageType 3 /InterleaveType 2 /DataDict << /ImageType 1 /Width 3 /Height 1 /BitsPerComponent 8 /ImageMatrix [3 0 0 1 0 0] /DataSource (abcdefghijklmnop) >> /MaskDict << /ImageType 1 /Width 3 /Height 5 /BitsPerComponent 1 /ImageMatrix [3 0 0 5 0 0] >> >>",
            "<< /ImageType 3 /InterleaveType 1 /DataDict << /ImageType 1 /Width 65535 /Height 65535 /BitsPerComponent 16 /ImageMatrix [1 0 0 1 0 0] /DataSource (ab) >> /MaskDict << /ImageType 1 /Width 1 /Height 1 /BitsPerComponent 1 /ImageMatrix [1 0 0 1 0 0] >> >>",
            "<< /ImageType 4 /Width 2 /Height 2 /BitsPerComponent 8 /Decode [0 1 0 1 0 1 0 1] /ImageMatrix [2 0 0 2 0 0] /MaskColor [97 98 99 100] /DataSource (abcdefghijklmnop) >>",
            "2 2 8 [2 0 0 2 0 0] (abcdefghijklmnop) false 4 colorimage",
            // Type 3 fonts and the show operators that space their glyphs.
            "/T3 << /FontType 3 /FontMatrix [0.1 0 0 0.1 0 0] /FontBBox [0 0 9 9] /Encoding [/a /b] /BuildChar { pop pop 9 0 setcharwidth 0 0 5 5 rectfill } >> definefont setfont",
            "/T4 << /FontType 3 /FontMatrix [1 0 0 1 0 0] /BuildGlyph { pop pop (x) show } /Encoding [/a] >> definefont setfont",
            "glyphshow", "xshow", "xyshow", "awidthshow", "kshow", "/a", "[1 2 3]",
            // Several data sources reading one file in turn, and sources of uneven lengths.
            "/f currentfile /ASCIIHexDecode filter def", "{f 3 string readstring pop}", "{f 0 string readstring pop}", "true 3 colorimage",
            "3 2 8 [3 0 0 2 0 0] {f 5 string readstring pop} {(ab)} {f 1 string readstring pop} true 3 colorimage",
            "<< /ImageType 1 /Width 3 /Height 2 /BitsPerComponent 4 /Decode [0 1 0 1 0 1 0 1] /ImageMatrix [3 0 0 2 0 0] /MultipleDataSources true /DataSource [(a) (bc) {f 2 string readstring pop} (d)] >>",
            // Local VM restored: dictionary changes undone, saves restored twice.
            "/a 1 def save /a 2 def", "restore", "save dup restore", "1 dict save exch /k 1 put", "cachestatus", "/n 0 def save /n n 1 add store",
            // Executable strings and keys other than names (PLRM 3rd ed., `cvx`, `load`).
            "(>>) cvx", "(1 2 add) cvx exec", "(x) cvx dup exec", "0 load", "1 { } def", "(mark) cvx cvlit",
            // What the interpreter is, run by name and looked up.
            "statusdict", "/product", "/revision", "/version", "product", "version", "revision", "serialnumber", "known", "anchorsearch",
            "statusdict /product get (V) anchorsearch", "systemdict /version get cvr", "statusdict begin",
            // CID-keyed fonts found by name over predefined CMaps, horizontal and vertical.
            "/Ryumin-Light-90ms-RKSJ-H", "/Ryumin-Light-EUC-V", "/Ryumin-Light-H", "/GBT-EUC-H", "/KSCms-UHC-V", "/UniJIS-UTF16-V",
            "[/Ryumin-Light]", "composefont", "<93fa967b8540fd0d41>", "<c7d1a4a4467c>",
            // CID-keyed fonts the file only names over Identity CMaps, and their character collections.
            "/Ryumin-Light-Identity-H", "/STSong-Light--Identity-V", "/Identity-H", "<0cd4ffff0022005f>", "/CIDSystemInfo",
            "<< /Registry (Adobe) /Ordering (Japan1) /Supplement 0 >>", "/CIDFontType", "/CIDFont", "defineresource"
        ])
        .prop_map(str::to_string),
    ]
}

proptest! {
    #![proptest_config(config())]

    /// Damaged password-protected PDFs, opened with the open password, the permissions password
    /// (which reads the encryption dictionary to find the open password) or a wrong one.
    #[test]
    fn mutated_encrypted_pdfs_never_panic(
        cut in 0usize..2_000,
        edits in prop::collection::vec((0usize..2_000, any::<u8>()), 0..12),
        password in prop::sample::select(vec!["pw", "pw-owner", "wrong", ""]),
    ) {
        use vectorcraft_testkit::pdf::{PdfPage, pdf};
        let bytes = pdf(&[PdfPage::new(100.0, 100.0, "0 0 1 rg 20 20 50 50 re f")], Some("pw"));
        let b64 = mutated_b64(bytes, cut, &edits);
        let r = catch_quiet(|| {
            let mut s = vectorcraft_engine::Session::new();
            let p = json!({"name": "x.pdf", "dataBase64": b64, "password": password});
            let _ = no_panic(s.execute("document.pdfInfo", &p));
            if no_panic(s.execute("document.open", &p)).is_ok() {
                let d = (*s.doc().unwrap().doc).clone();
                survive("encrypted pdf", || Some(d)).unwrap();
            }
        });
        r.map_err(|msg| TestCaseError::fail(format!("{password}: panicked: {msg}")))?;
    }
}

// ---------- DXF ----------

/// The rich document exported as DXF (2018: hatches, splines, text, images; R12: polylines).
fn rich_dxf(version: &str) -> Vec<u8> {
    vectorcraft_engine::cmd::fileio::encode(&rich_doc(), "dxf", &json!({"version": version, "preserve": "editability"})).unwrap()
}

/// Group-code pairs as DXF text.
fn dxf_text(pairs: &[(i32, String)]) -> String {
    pairs.iter().map(|(c, v)| format!("{c:>3}\n{v}\n")).collect()
}

/// One entity: a type and a run of groups with hostile numbers and names.
fn arb_dxf_entity() -> impl Strategy<Value = Vec<(i32, String)>> {
    let kind = prop::sample::select(vec![
        "LINE",
        "CIRCLE",
        "ARC",
        "ELLIPSE",
        "LWPOLYLINE",
        "POLYLINE",
        "VERTEX",
        "SEQEND",
        "SPLINE",
        "SOLID",
        "3DFACE",
        "HATCH",
        "TEXT",
        "MTEXT",
        "INSERT",
        "ATTRIB",
        "DIMENSION",
        "VIEWPORT",
        "REGION",
        "POINT",
        "LEADER",
        "MULTILEADER",
        "MLINE",
        "HELIX",
        "ATTDEF",
    ]);
    let code = prop::sample::select(vec![
        1, 2, 3, 6, 7, 8, 10, 11, 12, 13, 20, 21, 22, 23, 40, 41, 42, 43, 44, 45, 48, 50, 51, 60, 62, 66, 67, 70, 71, 72, 73, 74, 75, 76, 90, 91, 92,
        93, 94, 95, 96, 97, 170, 171, 172, 210, 211, 220, 221, 230, 300, 301, 302, 303, 304, 305, 330, 341, 342, 344, 345, 370, 420, 440, 450,
    ]);
    let value = prop_oneof![
        arb_num(),
        Just("B".to_string()),
        Just("*U1".to_string()),
        Just(r"{\fA;x}\P%%c^".to_string()),
        Just("700 0 1 0".to_string()),
        Just("body $-1 -1 $-1 $0 $-1 $-1 #".to_string()),
        prop::sample::select(vec!["CONTEXT_DATA{", "LEADER{", "LEADER_LINE{", "}"]).prop_map(str::to_string),
    ];
    (kind, prop::collection::vec((code, value), 0..24)).prop_map(|(k, g)| std::iter::once((0, k.to_string())).chain(g).collect())
}

/// A drawing whose block "B" holds `block` (it may insert itself) and whose entities are `body`.
fn hostile_dxf(block: &[Vec<(i32, String)>], body: &[Vec<(i32, String)>]) -> Vec<u8> {
    let head: Vec<(i32, String)> =
        [(0, "SECTION"), (2, "BLOCKS"), (0, "BLOCK"), (2, "B"), (10, "0"), (20, "0")].iter().map(|(c, v)| (*c, v.to_string())).collect();
    let mid: Vec<(i32, String)> = [(0, "ENDBLK"), (0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES")].iter().map(|(c, v)| (*c, v.to_string())).collect();
    let tail = vec![(0, "ENDSEC".to_string()), (0, "EOF".to_string())];
    let all: Vec<(i32, String)> = head.into_iter().chain(block.concat()).chain(mid).chain(body.concat()).chain(tail).collect();
    dxf_text(&all).into_bytes()
}

/// A region's solid-modeler text data: one face whose loop is two lines and a quarter circle,
/// (0, 0) to (100, 0), round to (0, 100) and back.
const REGION_SAT: &str = "700 0 1 0
4 Fuzz 3 ASM 4 none
1 9.9999999999999995e-07 1e-10
body $-1 -1 $-1 $1 $-1 $-1 #
lump $-1 -1 $-1 $-1 $2 $0 #
shell $-1 -1 $-1 $-1 $-1 $3 $-1 $1 #
face $-1 -1 $-1 $-1 $4 $2 $-1 $-1 forward single #
loop $-1 -1 $-1 $-1 $5 $3 #
coedge $-1 -1 $-1 $6 $7 $-1 $8 forward $4 $-1 #
coedge $-1 -1 $-1 $7 $5 $-1 $9 forward $4 $-1 #
coedge $-1 -1 $-1 $5 $6 $-1 $10 forward $4 $-1 #
edge $-1 -1 $-1 $11 0 $12 1 $5 $-1 forward @7 unknown #
edge $-1 -1 $-1 $12 0 $13 1 $6 $17 forward @7 unknown #
edge $-1 -1 $-1 $13 0 $11 1 $7 $-1 forward @7 unknown #
vertex $-1 -1 $-1 $8 $14 #
vertex $-1 -1 $-1 $9 $15 #
vertex $-1 -1 $-1 $10 $16 #
point $-1 -1 $-1 0 0 0 #
point $-1 -1 $-1 100 0 0 #
point $-1 -1 $-1 0 100 0 #
ellipse-curve $-1 -1 $-1 0 0 0 0 0 1 100 0 0 1 I I #
End-of-ACIS-data
";

/// [`REGION_SAT`]'s records as binary data: tagged values, type names in parts.
fn region_sab() -> Vec<u8> {
    let mut b = b"ACIS BinaryFile".to_vec();
    for v in [700u32, 0, 1, 0] {
        b.extend(v.to_le_bytes());
    }
    let string = |b: &mut Vec<u8>, tag: u8, s: &str| {
        b.push(tag);
        b.push(u8::try_from(s.len()).unwrap_or(0));
        b.extend(s.as_bytes());
    };
    for line in REGION_SAT.lines().skip(3).take_while(|l| !l.starts_with("End-of")) {
        let mut words = line.split_whitespace();
        let parts: Vec<&str> = words.next().unwrap_or_default().split('-').collect();
        for (i, p) in parts.iter().enumerate() {
            string(&mut b, if i + 1 == parts.len() { 0x0D } else { 0x0E }, p);
        }
        while let Some(w) = words.next() {
            match w {
                "#" => {}
                "forward" => b.push(0x0B),
                "reversed" => b.push(0x0A),
                w if w.starts_with('$') => {
                    b.push(0x0C);
                    b.extend(w[1..].parse::<i32>().unwrap_or(-1).to_le_bytes());
                }
                w if w.starts_with('@') => string(&mut b, 0x07, words.next().unwrap_or_default()),
                w => match w.parse::<f64>() {
                    Ok(v) => {
                        b.push(0x06);
                        b.extend(v.to_le_bytes());
                    }
                    Err(_) => string(&mut b, 0x07, w),
                },
            }
        }
        b.push(0x11);
    }
    b
}

/// A drawing with one REGION: `text` as its data in groups 1 (DXF 2000), or `binary` in the
/// ACDSDATA section (DXF 2013).
fn region_dxf(text: &str, binary: Option<&[u8]>) -> Vec<u8> {
    let version = if binary.is_some() { "AC1027" } else { "AC1015" };
    let mut p: Vec<(i32, String)> =
        [(0, "SECTION"), (2, "HEADER"), (9, "$ACADVER"), (1, version), (0, "ENDSEC"), (0, "SECTION"), (2, "ENTITIES"), (0, "REGION"), (5, "2A")]
            .iter()
            .map(|(c, v)| (*c, v.to_string()))
            .collect();
    p.extend([(8, "0".to_string()), (100, "AcDbEntity".into()), (100, "AcDbModelerGeometry".into()), (70, "1".into())]);
    p.extend(text.lines().map(|l| (1, l.to_string())));
    p.push((0, "ENDSEC".into()));
    if let Some(bytes) = binary {
        p.extend([(0, "SECTION"), (2, "ACDSDATA"), (0, "ACDSRECORD"), (320, "2A"), (2, "ASM_Data")].iter().map(|(c, v)| (*c, v.to_string())));
        p.push((94, bytes.len().to_string()));
        p.extend(bytes.chunks(127).map(|c| (310, c.iter().map(|b| format!("{b:02X}")).collect())));
        p.push((0, "ENDSEC".into()));
    }
    p.push((0, "EOF".into()));
    dxf_text(&p).into_bytes()
}

#[test]
fn region_seeds_open_as_a_filled_path() {
    let o = vectorcraft_cad::ImportOptions::default();
    for bytes in [region_dxf(REGION_SAT, None), region_dxf("", Some(&region_sab()))] {
        let r = vectorcraft_cad::import(&bytes, &o).expect("opens");
        assert!(!r.warnings.iter().any(|w| w.contains("REGION")), "{:?}", r.warnings);
        let mut paths = 0;
        r.document.walk(|n: &vectorcraft_doc::Node| paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })));
        assert_eq!(paths, 1);
    }
}

/// Import with every option at once, and place it; whatever comes back must render and export.
fn survive_dxf(what: &str, bytes: &[u8], fit: bool) -> Result<(), TestCaseError> {
    let o = vectorcraft_cad::ImportOptions { fit, center: !fit, merge_layers: fit, ..Default::default() };
    survive(what, || vectorcraft_cad::import(bytes, &o).ok().map(|r| r.document))?;
    let _ = vectorcraft_cad::info(bytes);
    let _ = vectorcraft_cad::is_dxf(bytes);
    survive(what, || {
        let mut s = vectorcraft_engine::Session::new();
        no_panic(s.execute("file.new", &json!({"width": 300, "height": 200}))).ok()?;
        let p = json!({"name": "x.dxf", "dataBase64": vectorcraft_format::base64_encode(bytes), "dxf": {"fit": fit}, "thumbnail": 8});
        let _ = no_panic(s.execute("file.place.info", &p));
        let _ = no_panic(s.execute("file.place", &p));
        let _ = no_panic(s.execute("document.dxfInfo", &p));
        Some((*s.doc().ok()?.doc).clone())
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn dxf_garbage_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..400), section in any::<bool>()) {
        let mut b = if section { b"  0\nSECTION\n  2\nENTITIES\n".to_vec() } else { vec![] };
        b.extend(bytes);
        survive_dxf("dxf garbage", &b, section)?;
    }

    #[test]
    fn dxf_hostile_entities_never_panic(
        block in prop::collection::vec(arb_dxf_entity(), 0..4),
        body in prop::collection::vec(arb_dxf_entity(), 0..8),
        fit in any::<bool>(),
    ) {
        let bytes = hostile_dxf(&block, &body);
        survive_dxf("hostile dxf", &bytes, fit)?;
    }

    #[test]
    fn dxf_mutated_export_never_panics(
        r12 in any::<bool>(),
        cut in 0usize..60_000,
        edits in prop::collection::vec((0usize..60_000, prop::sample::select(vec![b'0', b'1', b'9', b'-', b'.', b'e', b'\n', b' ', b'A', b'^', b'\\', 0xC3])), 0..12),
    ) {
        static SAMPLES: std::sync::OnceLock<[Vec<u8>; 2]> = std::sync::OnceLock::new();
        let samples = SAMPLES.get_or_init(|| [rich_dxf("2018"), rich_dxf("R12")]);
        let mut bytes = samples[usize::from(r12)].clone();
        for &(at, b) in &edits {
            let n = bytes.len();
            bytes[at % n] = b;
        }
        bytes.truncate(cut.max(8));
        survive_dxf("mutated dxf", &bytes, cut % 2 == 0)?;
    }

    #[test]
    fn dxf_mutated_regions_never_panic(
        binary in any::<bool>(),
        cut in 0usize..2_000,
        edits in prop::collection::vec((0usize..2_000, prop::sample::select(vec![b'0', b'1', b'9', b'-', b'.', b'e', b'$', b'#', b' ', b'@', 0xFF, 0x0C])), 0..12),
    ) {
        let mut data = if binary { region_sab() } else { REGION_SAT.as_bytes().to_vec() };
        for &(at, b) in &edits {
            let n = data.len();
            // Text stays ASCII, as group values are.
            data[at % n] = if binary || (b' '..0x80).contains(&b) { b } else { b' ' };
        }
        data.truncate(cut.max(8));
        let bytes = if binary { region_dxf("", Some(&data)) } else { region_dxf(&String::from_utf8_lossy(&data), None) };
        survive_dxf("mutated region", &bytes, cut % 2 == 0)?;
    }
}

// ---------- Windows metafiles: opened, placed and pasted ----------

/// The rich document as EMF and as WMF.
fn metafile_samples() -> &'static [Vec<u8>] {
    static SAMPLES: std::sync::OnceLock<Vec<Vec<u8>>> = std::sync::OnceLock::new();
    SAMPLES.get_or_init(|| {
        let mut s = rich_session();
        ["emf", "wmf"]
            .iter()
            .map(|f| {
                let r = s.execute("document.export", &json!({ "format": f })).unwrap();
                vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
            })
            .collect()
    })
}

/// An EMF of a 100 × 100 mm frame on a device of 10 pixels a millimetre holding `records`.
fn emf_of(records: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut b: Vec<u8> = vec![];
    let mut head = vec![0u8; 108];
    head[..4].copy_from_slice(&1u32.to_le_bytes());
    head[4..8].copy_from_slice(&108u32.to_le_bytes());
    for (at, v) in [(32, 10_000i32), (36, 10_000), (72, 1000), (76, 1000), (80, 100), (84, 100), (100, 100_000), (104, 100_000)] {
        head[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    head[40..44].copy_from_slice(b" EMF");
    b.extend(head);
    for (kind, body) in records {
        let mut body = body.clone();
        body.resize(body.len().div_ceil(4) * 4, 0);
        b.extend(kind.to_le_bytes());
        b.extend((8 + body.len() as u32).to_le_bytes());
        b.extend(body);
    }
    b.extend([14, 0, 0, 0, 20, 0, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 20, 0, 0, 0]);
    b
}

/// A placeable WMF of a 1 × 1 inch box holding `records`.
fn wmf_of(records: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut b: Vec<u8> = vec![0xD7, 0xCD, 0xC6, 0x9A, 0, 0, 0, 0, 0, 0, 0xA0, 0x05, 0xA0, 0x05, 0xA0, 0x05, 0, 0, 0, 0];
    let sum = b.as_chunks::<2>().0.iter().fold(0u16, |a, w| a ^ u16::from_le_bytes(*w));
    b.extend(sum.to_le_bytes());
    b.extend([1, 0, 9, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for (function, body) in records {
        let mut body = body.clone();
        body.resize(body.len().div_ceil(2) * 2, 0);
        b.extend((3 + body.len() as u32 / 2).to_le_bytes());
        b.extend(function.to_le_bytes());
        b.extend(body);
    }
    b.extend([3, 0, 0, 0, 0, 0]);
    b
}

/// Open the bytes as `name`, and place them: neither may panic.
fn survive_metafile(what: &str, name: &str, bytes: &[u8]) -> Result<(), TestCaseError> {
    survive(what, || vectorcraft_engine::cmd::fileio::load(name, bytes).ok().map(|l| l.doc))?;
    let r = catch_quiet(|| {
        let mut s = vectorcraft_engine::Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let _ = no_panic(s.execute("file.place", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)})));
    });
    prop_assert!(r.is_ok(), "{what}: placing panicked: {:?}", r.err());
    Ok(())
}

/// A record body: random bytes, or small numbers (coordinates, counts and offsets that land).
fn arb_body() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        prop::collection::vec(any::<u8>(), 0..96),
        prop::collection::vec(prop_oneof![Just(0i32), Just(1), Just(-1), 0i32..200, Just(i32::MAX), Just(i32::MIN)], 0..24)
            .prop_map(|v| v.iter().flat_map(|x| x.to_le_bytes()).collect()),
    ]
}

/// WMF record functions VectorCraft reads, and one it doesn't.
const WMF_FUNCTIONS: [u16; 35] = [
    0x0324, 0x0325, 0x0538, 0x041B, 0x0418, 0x061C, 0x0817, 0x081A, 0x0830, 0x0416, 0x0415, 0x02FA, 0x02FC, 0x02FB, 0x012D, 0x01F0, 0x0521, 0x0A32,
    0x0F43, 0x0B41, 0x0940, 0x061D, 0x0213, 0x0214, 0x001E, 0x0127, 0x0106, 0x0209, 0x012E, 0x00F7, 0x01F9, 0x0142, 0x0103, 0x0104, 0x0999,
];

proptest! {
    #![proptest_config(config())]

    #[test]
    fn mutated_metafiles_never_panic(which in 0usize..2, cut in 0usize..200_000, edits in prop::collection::vec((0usize..200_000, any::<u8>()), 0..16)) {
        let mut bytes = metafile_samples()[which].clone();
        let n = bytes.len();
        for &(at, b) in &edits {
            bytes[at % n] = b;
        }
        bytes.truncate(cut.max(8));
        survive_metafile("mutated metafile", ["x.emf", "x.wmf"][which], &bytes)?;
    }

    #[test]
    fn random_emf_records_never_panic(records in prop::collection::vec((0u32..124, arb_body()), 0..32)) {
        survive_metafile("EMF records", "x.emf", &emf_of(&records))?;
    }

    #[test]
    fn random_wmf_records_never_panic(records in prop::collection::vec((prop::sample::select(WMF_FUNCTIONS.to_vec()), arb_body()), 0..32)) {
        survive_metafile("WMF records", "x.wmf", &wmf_of(&records))?;
    }

    #[test]
    fn random_headerless_wmf_records_never_panic(records in prop::collection::vec((prop::sample::select(WMF_FUNCTIONS.to_vec()), arb_body()), 0..32)) {
        // Without the placeable header, the map and mix modes the records set decide the scale.
        survive_metafile("headerless WMF records", "x.wmf", &wmf_of(&records)[22..])?;
    }

    #[test]
    fn random_emf_plus_records_never_panic(records in prop::collection::vec((0x4001u16..0x403B, any::<u16>(), arb_body()), 0..32)) {
        // One comment of EMF+ records (type, flags, data) after an EmfPlusHeader.
        let mut plus = vec![];
        let header = (0x4001u16, 0u16, [0xDBC0_1002u32, 0, 96, 96].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>());
        for (kind, flags, data) in std::iter::once(&header).chain(&records) {
            plus.extend(kind.to_le_bytes());
            plus.extend(flags.to_le_bytes());
            plus.extend((12 + data.len() as u32).to_le_bytes());
            plus.extend((data.len() as u32).to_le_bytes());
            plus.extend(data);
        }
        let mut comment = (4 + plus.len() as u32).to_le_bytes().to_vec();
        comment.extend(b"EMF+");
        comment.extend(plus);
        survive_metafile("EMF+ records", "x.emf", &emf_of(&[(70, comment)]))?;
    }

    #[test]
    fn pasted_metafiles_never_panic(which in 0usize..2, cut in 0usize..200_000, edits in prop::collection::vec((0usize..200_000, any::<u8>()), 0..12)) {
        paste_from_elsewhere("clipboard.importEmf", json!({"dataBase64": mutated_b64(metafile_samples()[which].clone(), cut, &edits)}))?;
    }

    #[test]
    fn pasted_cad_files_never_panic(r12 in any::<bool>(), cut in 0usize..60_000, edits in prop::collection::vec((0usize..60_000, any::<u8>()), 0..12)) {
        static SAMPLES: std::sync::OnceLock<[Vec<u8>; 2]> = std::sync::OnceLock::new();
        let samples = SAMPLES.get_or_init(|| [rich_dxf("2018"), rich_dxf("R12")]);
        let dxf = mutated_b64(samples[usize::from(r12)].clone(), cut, &edits);
        paste_from_elsewhere("clipboard.importCad", json!({"dataBase64": dxf, "format": "dxf"}))?;
        let plot = mutated_b64(b"IN;SP1;PA0,0;PD1016,0,1016,1016,0,1016,0,0;PU;LBText\x03;".to_vec(), cut % 64, &edits);
        paste_from_elsewhere("clipboard.importCad", json!({"dataBase64": plot, "format": "hpgl"}))?;
    }
}

// ---------- PICT pictures: opened and placed ----------

fn be16(v: &[i16]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

/// A version 2 PICT file of a 200 × 100 pt frame holding `ops`, each padded to an even length.
fn pict_of(ops: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut b = vec![0; 512];
    b.extend(be16(&[0, 0, 0, 100, 200]));
    b.extend([0x00, 0x11, 0x02, 0xFF, 0x0C, 0x00]);
    b.extend(be16(&[-1, 0]));
    b.extend([0; 20]);
    for (op, data) in ops {
        b.extend(op.to_be_bytes());
        b.extend(data);
        if b.len() % 2 == 1 {
            b.push(0);
        }
    }
    b.extend([0x00, 0xFF]);
    b
}

/// The data of a picture's `CompressedQuickTime` opcode: a 4 × 4 image at 1:1, in the QuickTime
/// format `codec`, that holds `data`.
fn quicktime(codec: &[u8; 4], depth: i16, data: &[u8]) -> Vec<u8> {
    let matrix = be16(&[1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0x4000, 0]);
    // The matte and its rectangle, the transfer mode, the source rectangle, accuracy and mask.
    let place = be16(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 4, 0, 0, 0, 0]);
    let start = [be16(&[0, 86]), codec.to_vec(), vec![0; 24], be16(&[4, 4]), vec![0; 8], (data.len() as u32).to_be_bytes().to_vec()].concat();
    let description = [start, vec![0; 34], be16(&[depth, -1])].concat();
    let image = [vec![0; 2], matrix, place, description, data.to_vec()].concat();
    [(image.len() as u32).to_be_bytes().to_vec(), image].concat()
}

/// A picture with shapes, one of them inverted and one in a mode that adds its color, a region,
/// text, a pattern, a packed pixel map and QuickTime images.
fn pict_sample() -> Vec<u8> {
    let region = [be16(&[36, 0, 0, 20, 20]), be16(&[0, 0, 20, 0x7FFF, 10, 10, 20, 0x7FFF, 20, 0, 10, 0x7FFF, 0x7FFF])].concat();
    let table = be16(&[0, 0, 0, 1, 0, -1, 0, 0, 1, 0, 0, -1]);
    let pixmap = [
        be16(&[0x8008u16 as i16, 0, 0, 2, 8]),
        be16(&[0, 0, 0, 0, 72, 0, 72, 0, 0, 8, 1, 8, 0, 0, 0, 0, 0, 0]),
        table,
        be16(&[0, 0, 2, 8, 10, 20, 14, 36, 0]),
        vec![2, 0xF9, 0, 9, 7, 1, 0, 1, 0, 1, 0, 1, 0],
    ]
    .concat();
    pict_of(&[
        (0x1A, be16(&[-1, 0, 0])),
        (0x07, be16(&[2, 2])),
        (0x31, be16(&[10, 20, 50, 80])),
        (0x30, be16(&[10, 20, 50, 80])),
        (0x0B, be16(&[8, 8])),
        (0x41, be16(&[0, 100, 40, 160])),
        (0x51, be16(&[50, 100, 90, 160])),
        (0x61, be16(&[0, 0, 60, 60, 30, 120])),
        (0x71, be16(&[22, 0, 0, 40, 40, 0, 0, 40, 40, 0, 40])),
        (0x81, region.clone()),
        (0x01, region),
        (0x20, be16(&[70, 10, 70, 190])),
        (0x21, be16(&[90, 100])),
        (0x0A, vec![0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55]),
        (0x34, be16(&[0, 0, 10, 10])),
        (0x2C, [be16(&[9, 3]), vec![6], b"Geneva".to_vec()].concat()),
        (0x0D, be16(&[12])),
        (0x28, [be16(&[80, 10]), vec![3], b"abc".to_vec()].concat()),
        (0x98, pixmap),
        (0x33, be16(&[0, 0, 10, 10])),
        (0x1F, be16(&[0x4000, 0x4000, 0x4000])),
        (0x08, be16(&[41])),
        (0x31, be16(&[0, 0, 10, 10])),
        // One color; four units of two bytes a line; one color.
        (0x8200, quicktime(b"rpza", 16, &[0xE1, 0, 0, 7, 0xA0, 0x7C, 0])),
        (0x8200, quicktime(b"rle ", 16, &[&[0; 6][..], &[1, 0xFC, 0x7C, 0, 0xFF].repeat(4)].concat())),
        (0x8200, quicktime(b"smc ", 8, &[0xE1, 0, 0, 6, 0x60, 255])),
    ])
}

/// The sample the mutations start from opens with art and its images.
#[test]
fn the_pict_sample_opens() {
    let l = vectorcraft_engine::cmd::fileio::load("x.pct", &pict_sample()).unwrap();
    assert_eq!(l.format.id, "pict");
    let (mut paths, mut images, mut texts) = (0, 0, 0);
    l.doc.walk(|n| match n.kind {
        vectorcraft_doc::NodeKind::Path { .. } => paths += 1,
        vectorcraft_doc::NodeKind::Image(_) => images += 1,
        vectorcraft_doc::NodeKind::Text(_) => texts += 1,
        _ => {}
    });
    assert!(paths > 8 && images == 4 && texts == 1, "{paths} paths, {images} images, {texts} texts, warnings {:?}", l.warnings);
}

/// PICT opcodes VectorCraft reads, and reserved ones it skips.
const PICT_OPS: [u16; 50] = [
    0x01, 0x03, 0x04, 0x05, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x12, 0x13, 0x14, 0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23,
    0x28, 0x29, 0x2A, 0x2B, 0x2C, 0x30, 0x31, 0x33, 0x38, 0x41, 0x51, 0x61, 0x71, 0x73, 0x81, 0x83, 0x90, 0x91, 0x98, 0x99, 0x9A, 0x9B, 0xA1, 0x8200,
    0x8201, 0x0024,
];

proptest! {
    #![proptest_config(config())]

    #[test]
    fn mutated_pict_pictures_never_panic(cut in 0usize..4096, edits in prop::collection::vec((0usize..4096, any::<u8>()), 0..16)) {
        let mut bytes = pict_sample();
        let n = bytes.len();
        for &(at, b) in &edits {
            bytes[512 + at % (n - 512)] = b;
        }
        bytes.truncate(cut.max(512));
        survive_metafile("mutated PICT", "x.pct", &bytes)?;
    }

    #[test]
    fn random_pict_opcodes_never_panic(ops in prop::collection::vec((prop::sample::select(PICT_OPS.to_vec()), arb_body()), 0..32)) {
        survive_metafile("PICT opcodes", "x.pct", &pict_of(&ops))?;
    }
}

// ---------- Binary CGM files: opened and placed ----------

/// One CGM element, in the long form past 30 bytes, padded to an even length.
fn cgm_el(class: u16, id: u16, data: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    if data.len() < 31 {
        b.extend(((class << 12) | (id << 5) | data.len() as u16).to_be_bytes());
    } else {
        b.extend(((class << 12) | (id << 5) | 31).to_be_bytes());
        b.extend((data.len() as u16).to_be_bytes());
    }
    b.extend(data);
    if data.len() % 2 == 1 {
        b.push(0);
    }
    b
}

/// A metafile of one picture holding `body`.
fn cgm_of(body: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut b = cgm_el(0, 1, b"\x01x");
    b.extend(cgm_el(1, 1, &be16(&[3])));
    b.extend(cgm_el(1, 13, b"\x09Helvetica"));
    b.extend(cgm_el(0, 3, b"\x01p"));
    b.extend(cgm_el(2, 6, &be16(&[0, 0, 1000, 500])));
    b.extend(cgm_el(0, 4, &[]));
    for (class, id, data) in body {
        b.extend(cgm_el(*class, *id, data));
    }
    b.extend(cgm_el(0, 5, &[]));
    b.extend(cgm_el(0, 2, &[]));
    b
}

/// A picture with lines, shapes, arcs, a figure, markers, text, a cell array and a clip.
fn cgm_sample() -> Vec<u8> {
    cgm_of(&[
        (5, 34, vec![8, 10, 20, 30, 40, 50, 60]),
        (5, 3, be16(&[3])),
        (5, 2, be16(&[2])),
        (4, 1, be16(&[0, 0, 100, 100, 200, 0])),
        (4, 2, be16(&[0, 10, 50, 10, 60, 10, 90, 10])),
        (5, 22, be16(&[1])),
        (5, 30, be16(&[1])),
        (4, 7, be16(&[300, 0, 400, 0, 350, 80])),
        (4, 8, be16(&[0, 200, 1, 100, 200, 1, 100, 300, 3])),
        (4, 11, be16(&[500, 0, 600, 100])),
        (4, 12, be16(&[700, 100, 50])),
        (4, 14, be16(&[800, 0, 850, 50, 900, 0, 0])),
        (4, 16, be16(&[100, 400, 1, 0, 0, 1, 50, 1])),
        (4, 19, be16(&[300, 400, 350, 400, 300, 420, 1, 0, 0, 1, 0])),
        (4, 26, be16(&[2, 0, 0, 10, 20, 30, 20, 40, 0])),
        (0, 8, vec![]),
        (4, 1, be16(&[500, 300, 600, 300])),
        (4, 15, be16(&[600, 350, 0, -1, 0, 1, 50])),
        (3, 10, vec![]),
        (0, 9, vec![]),
        (5, 6, be16(&[3])),
        (4, 3, be16(&[900, 400, 950, 450])),
        (3, 5, be16(&[0, 0, 500, 250])),
        (5, 15, be16(&[40])),
        (4, 4, [be16(&[100, 100, 0]), b"\x03abc".to_vec()].concat()),
        (4, 6, [be16(&[1]), b"\x02de".to_vec()].concat()),
        (4, 9, [be16(&[0, 0, 200, 100, 200, 0, 2, 2, 4, 1]), vec![0x12, 0, 0x34, 0]].concat()),
    ])
}

/// The sample the mutations start from opens with art, type and an image.
#[test]
fn the_cgm_sample_opens() {
    let l = vectorcraft_engine::cmd::fileio::load("x.cgm", &cgm_sample()).unwrap();
    assert_eq!(l.format.id, "cgm");
    let (mut paths, mut images, mut texts) = (0, 0, 0);
    l.doc.walk(|n| match n.kind {
        vectorcraft_doc::NodeKind::Path { .. } => paths += 1,
        vectorcraft_doc::NodeKind::Image(_) => images += 1,
        vectorcraft_doc::NodeKind::Text(_) => texts += 1,
        _ => {}
    });
    assert!(paths > 10 && images == 1 && texts == 1, "{paths} paths, {images} images, {texts} texts, warnings {:?}", l.warnings);
}

/// CGM elements VectorCraft reads, and some it skips: the class in the high byte, the id in the
/// low one.
const CGM_ELEMENTS: [u16; 44] = [
    0x0008, 0x0009, 0x0103, 0x0104, 0x0105, 0x0107, 0x010A, 0x010C, 0x010D, 0x0113, 0x0201, 0x0202, 0x0203, 0x0207, 0x0301, 0x0302, 0x0305, 0x0306,
    0x030A, 0x0401, 0x0402, 0x0403, 0x0404, 0x0405, 0x0406, 0x0407, 0x0408, 0x0409, 0x040B, 0x040C, 0x040D, 0x040F, 0x0411, 0x0412, 0x0414, 0x0418,
    0x041A, 0x0503, 0x0504, 0x050F, 0x0510, 0x0512, 0x0522, 0x0801,
];

proptest! {
    #![proptest_config(config())]

    #[test]
    fn mutated_cgm_pictures_never_panic(cut in 0usize..4096, edits in prop::collection::vec((0usize..4096, any::<u8>()), 0..16)) {
        let mut bytes = cgm_sample();
        let n = bytes.len();
        for &(at, b) in &edits {
            bytes[at % n] = b;
        }
        bytes.truncate(cut);
        survive_metafile("mutated CGM", "x.cgm", &bytes)?;
    }

    #[test]
    fn random_cgm_elements_never_panic(els in prop::collection::vec((prop::sample::select(CGM_ELEMENTS.to_vec()), arb_body()), 0..32)) {
        let body: Vec<(u16, u16, Vec<u8>)> = els.into_iter().map(|(e, d)| (e >> 8, e & 0xFF, d)).collect();
        survive_metafile("CGM elements", "x.cgm", &cgm_of(&body))?;
    }
}

// ---------- HP-GL plot files: opened and placed ----------

/// A plot file with every kind of instruction the reader plays, printer escapes around it.
const HPGL_SAMPLE: &[u8] = b"\x1b%-12345X@PJL ENTER LANGUAGE=HPGL2\r\n\x1bE\x1b%0BIN;BP1,\"job\";CO\"sample\";NP16;PC9,10,20,30;CR0,100,0,100,0,100;\
SP1;PW0.5;WU0;LA1,4,2,4,3,7;LT2,5,1;PA0,0;PD1000,0,1000,1000;PU;LT;PR;PD-500,0,0,-500;PA2000,2000;CI300,5;AA2000,2500,120;AR0,100,-90;\
AT2500,2500,3000,2000;RT100,100,200,0;BZ0,100,100,100,100,0;BR10,10,20,10,30,0;UL3,1,2,1;LT-3,2;EA3000,3000;ER100,-100;FT10,40;RA3500,3500;\
RR200,200;WG400,30,120;EW-400,0,360;PM0;PD4000,4000,4500,4000,4500,4500;PM1;PU4100,4100;PD4200,4100,4200,4200;PM2;FP1;EP;FT3,10,45;FP;\
IP0,0,10160,7620;SC0,100,0,100,1,20,80;PU10,10;PD20,20;SC0,10,0,10,2;PD5,5;SC;RO90;PD100,100;RO;IR10,10,90,90;IW0,0,5000,5000;\
DT*,1;LBlabel*SMx;PA0,0;SM;PE:\xc1<=\xbf\xc0\xc2\xc2;LB\x03PG;\x1b%0A\x1b*r1A\x1b*b4W\x01\x02\x03\x04\x1b*rC\x1b%1BPD1,1;\x1b%-12345X";

/// The sample the mutations start from opens as a plot with art.
#[test]
fn the_hpgl_sample_opens() {
    let l = vectorcraft_engine::cmd::fileio::load("x.plt", HPGL_SAMPLE).unwrap();
    assert_eq!(l.format.id, "hpgl");
    let mut paths = 0;
    l.doc.walk(|n| paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })));
    assert!(paths > 15, "{paths} paths, warnings {:?}", l.warnings);
}

/// A wedge drawn with the adaptive line type `LT-1` and a near-zero radius (a case the fuzz test
/// found) opens and places without a panic.
#[test]
fn an_adaptive_line_type_wedge_of_almost_no_radius_opens() {
    survive_metafile("HP-GL tiny adaptive wedge", "x.plt", b"IN;SP1;LT-1;EW0.000001,0,0;").unwrap();
}

/// A random instruction: a mnemonic the reader plays (or one it doesn't) with hostile numbers.
fn arb_hpgl_instruction() -> impl Strategy<Value = String> {
    let op = prop::sample::select(vec![
        "IN", "DF", "PU", "PD", "PA", "PR", "SP", "PW", "WU", "NP", "PC", "CR", "LT", "UL", "LA", "FT", "SC", "IP", "IR", "RO", "CI", "AA", "AR",
        "AT", "RT", "BZ", "BR", "EA", "ER", "RA", "RR", "EW", "WG", "PM", "FP", "EP", "LB", "DT", "SM", "CO", "PG", "IW", "PE", "ZZ",
    ]);
    let number = prop_oneof![
        Just("0".to_string()),
        Just("-1".to_string()),
        (-3000i32..3000).prop_map(|v| v.to_string()),
        Just("99999999999999999999999".to_string()),
        Just("0.000001".to_string()),
        Just("32767".to_string()),
        Just("-32768".to_string()),
        Just("360".to_string()),
    ];
    (op, prop::collection::vec(number, 0..8)).prop_map(|(o, n)| format!("{o}{};", n.join(",")))
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn random_hpgl_instructions_never_panic(instructions in prop::collection::vec(arb_hpgl_instruction(), 0..40)) {
        let bytes = format!("IN;SP1;{}", instructions.concat()).into_bytes();
        survive_metafile("HP-GL instructions", "x.plt", &bytes)?;
    }

    #[test]
    fn mutated_hpgl_files_never_panic(cut in 0usize..1200, edits in prop::collection::vec((0usize..1200, any::<u8>()), 0..16)) {
        let mut bytes = HPGL_SAMPLE.to_vec();
        let n = bytes.len();
        for &(at, b) in &edits {
            bytes[at % n] = b;
        }
        bytes.truncate(cut.max(4));
        survive_metafile("mutated HP-GL", "x.plt", &bytes)?;
    }

    #[test]
    fn hpgl_garbage_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..400)) {
        let mut b = b"IN;SP1;PD".to_vec();
        b.extend(bytes);
        survive_metafile("HP-GL garbage", "x.hpgl", &b)?;
    }
}

// ---------- print presets files ----------

/// Import print presets from `data`, then lay out (and print, when short) the rich document with
/// each one imported, by its settings and by its name.
fn print_presets(what: &str, data: &str) -> Result<(), TestCaseError> {
    survive_library(what, "print.presets.import", data, |s, r| {
        let list = no_panic(s.execute("print.presets.list", &json!({}))).unwrap_or_default();
        for name in r["imported"].as_array().into_iter().flatten() {
            let Some(p) = list["presets"].as_array().into_iter().flatten().find(|p| &p["name"] == name) else { continue };
            let _ = no_panic(s.execute("print.preview", &json!({ "preset": name })));
            let settings = json!({ "settings": p["settings"] });
            let pages = no_panic(s.execute("print.preview", &settings)).ok().and_then(|v| v["pages"].as_u64());
            let _ = no_panic(s.execute("print.setup", &settings));
            if pages.is_some_and(|n| n <= 8) {
                let _ = no_panic(s.execute("file.print", &settings));
            }
        }
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn print_presets_garbage_never_panics(s in ".{0,300}", head in prop::sample::select(vec!["", "{\"format\": \"vcprintpresets\", ", "{\"format\": \"vcprintpresets\", \"presets\": [{\"name\": \"x\", \"settings\": "])) {
        print_presets("print presets garbage", &format!("{head}{s}"))?;
    }

    #[test]
    fn mutated_print_presets_never_panic(cut in 0usize..20_000, edits in prop::collection::vec(arb_edit(), 0..10)) {
        let mut s = rich_session();
        s.execute("print.presets.save", &json!({"name": "Tiles", "settings": {"scaling": "tileFull", "scale": {"width": 300, "height": 300}, "marks": {"trim": true}}})).unwrap();
        s.execute("print.presets.save", &json!({"name": "Seps", "settings": {"output": {"mode": "separations", "inks": [{"name": "Cyan", "print": false}]}}})).unwrap();
        let text = s.execute("print.presets.export", &json!({"names": ["Tiles", "Seps", "[Default]"]})).unwrap()["data"].as_str().unwrap().to_string();
        print_presets("mutated print presets", &mutate_text(&text, cut, &edits))?;
    }
}

// ---------- PostScript Printer Descriptions ----------

/// A PPD with quoted values over several lines, translations, comments and an imageable area.
const PPD_SAMPLE: &str = "*PPD-Adobe: \"4.3\"\n*% A comment\n*NickName: \"Fuzz Setter\"\n*LanguageLevel: \"2\"\n*DefaultResolution: 600x1200dpi\n\
    *OpenUI *PageSize/Media Size: PickOne\n*DefaultPageSize: Letter\n*PageSize Letter/US Letter: \"<</PageSize[612 792]>>\nsetpagedevice\"\n*End\n\
    *PageSize A4/A4: \"<</PageSize [595 842]>>setpagedevice\"\n*CloseUI: *PageSize\n*ImageableArea Letter/US Letter: \"18 36 570 720\"\n\
    *ImageableArea A4: \"12 12 583 830\"\n*PaperDimension Letter/US Letter: \"612 792\"\n";

/// Read the PPD `bytes`; when it reads, lay out and print a job on each of its page sizes.
fn ppd(what: &str, bytes: &[u8]) -> Result<(), TestCaseError> {
    let read = catch_quiet(|| vectorcraft_eps::parse_ppd(bytes).ok()).map_err(|msg| TestCaseError::fail(format!("{what}: panicked: {msg}")))?;
    let Some(read) = read else { return Ok(()) };
    let dir = vectorcraft_testkit::TempDir::new("fuzz-ppd");
    let path = dir.join("fixture.ppd");
    std::fs::write(&path, bytes).unwrap();
    let path = path.to_string_lossy().into_owned();
    let mut s = rich_session();
    let _ = no_panic(s.execute("print.ppd", &json!({"path": path})));
    for size in read.page_sizes.iter().take(4) {
        let settings = json!({"ppd": {"path": path, "pageSize": size.name}, "scaling": "fit"});
        let _ = no_panic(s.execute("print.preview", &json!({"settings": settings})));
        let _ = no_panic(s.execute("file.print", &json!({"format": "postscript", "dataFormat": "binary", "settings": settings})));
    }
    Ok(())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn ppd_garbage_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..600), head in prop::sample::select(vec!["", "*PPD-Adobe: \"4.3\"\n", "*PPD-Adobe: \"4.3\"\n*PageSize X/Y: \""])) {
        let mut data = head.as_bytes().to_vec();
        data.extend(bytes);
        ppd("ppd garbage", &data)?;
    }

    #[test]
    fn mutated_ppds_never_panic(
        cut in 0usize..2_000,
        edits in prop::collection::vec((0usize..2_000, prop::sample::select(vec!['"', '*', '%', ':', '/', '\n', '\r', ' ', '[', ']', '-', '0', '9', '.', 'e', 'x'])), 0..12),
    ) {
        ppd("mutated ppd", mutate_text(PPD_SAMPLE, cut, &edits).as_bytes())?;
    }
}

// ---------- perspective grid presets files ----------

/// Import perspective grid presets from `data`, then apply each one and draw on its grid.
fn perspective_presets(what: &str, data: &str) -> Result<(), TestCaseError> {
    survive_library(what, "perspective.presets.import", data, |s, r| {
        for name in r["imported"].as_array().into_iter().flatten() {
            let _ = no_panic(s.execute("perspective.grid.preset", &json!({"name": name})));
            let _ = no_panic(s.execute("perspective.grid.define", &json!({"name": name, "gridline": 3})));
            let _ = no_panic(
                s.execute("perspective.draw", &json!({"command": "shape.rectangle", "params": {"x": 300, "y": 400, "width": 40, "height": 30}})),
            );
        }
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn perspective_presets_garbage_never_panics(s in ".{0,300}", head in prop::sample::select(vec!["", "{\"format\": \"vcperspective\", ", "{\"format\": \"vcperspective\", \"presets\": [{\"name\": \"x\", \"kind\": 3, \"scale\": "])) {
        perspective_presets("perspective presets garbage", &format!("{head}{s}"))?;
    }

    #[test]
    fn mutated_perspective_presets_never_panic(cut in 0usize..20_000, edits in prop::collection::vec(arb_edit(), 0..10)) {
        let mut s = rich_session();
        s.execute("perspective.presets.save", &json!({"name": "Tall", "kind": 3, "units": "inches", "scale": [1, 4], "angle": 25, "thirdVp": [1, 30]})).unwrap();
        s.execute("perspective.presets.save", &json!({"name": "Flat", "preset": "[1P-Low View]", "gridline": 4, "groundColor": "#00ff00"})).unwrap();
        let text = s.execute("perspective.presets.export", &json!({"names": ["Tall", "Flat", "[2P-High View]"]})).unwrap()["data"].as_str().unwrap().to_string();
        perspective_presets("mutated perspective presets", &mutate_text(&text, cut, &edits))?;
    }
}

// ---------- the editing data of Illustrator files ----------

/// `data` as ASCII85, up to the `~>`.
fn ascii85(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(4) {
        let mut x = chunk.iter().enumerate().fold(0u32, |v, (i, b)| v | u32::from(*b) << (24 - 8 * i));
        let mut d = [0u8; 5];
        for c in d.iter_mut().rev() {
            *c = (x % 85) as u8 + b'!';
            x /= 85;
        }
        out.extend(d.iter().take(chunk.len() + 1).map(|c| char::from(*c)));
    }
    out.push_str("~>");
    out
}

/// A pattern's definition in editing data: its name and tile, its art on `%_` lines, its end.
const PATTERN: &str = "%AI3_BeginPattern: (Dots)\n(Dots) 0 0 6 6\n%_0 A\n%_0 Ae\n%_u\n%_0 0 m\n%_0 6 L\n%_6 6 L\n%_6 0 L\n%_n\n%_0 0 0 1 K\n%_1 J 1 w\n%_3 3 m\n%_3 3 L\n%_S\n%_U\n%_9 () XW\nE\n%AI3_EndPattern\n";

/// The swatches in editing data: process, spot (one the art doesn't use), global, a gradient that
/// isn't defined and a pattern, a colour group, versioned content read once, and the None swatch
/// and a swatch without a name, as version 7 files write them.
const PALETTE: &str = "%AI5_BeginPalette\n0 0 Pb\nPn\nPc\n%AI17_Begin_Content_if_version_gt:24 15\n1 1 1 1 ([Registration]) 0 Xs\n([Registration])\nPc\n\
     0 0 0 1 k\n(Black)\nPc\n0.1 0.9 0.8 0 (Unused ink) 0 x\n(Unused ink)\nPc\n0 0 0 1 0 0 0 (Black global) 0 1 Xk\n(Black global)\nPc\n\
     Bb\n2 (G) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB\n(G)\nPc\n(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n(Dots)\nPc\n\
     %AI17_Alternate_Content\n0 0 0 1 k\n(Black)\nPc\n%AI17_End_Versioned_Content\n1 (Greys) 1 Pg\n0 0 0 0.5 k\n(K50)\nPc\n0.75 g\nPc\nPB\n%AI5_EndPalette\n";

/// The editing data of a file with every sort of object the layers reader knows, and some it doesn't.
fn editing_text() -> String {
    let square = |x: u32| format!("0 0 1 0 k\n{x} 10 m\n{} 10 L\n{} 14 L\n{x} 14 L\nf", x + 4, x + 4);
    let body = [
        "u".to_string(),
        square(10),
        "U".into(),
        "*u".into(),
        square(20),
        square(30),
        "*U".into(),
        "q".into(),
        square(40),
        "50 10 m 60 10 L 60 20 L 50 20 L h W f".into(),
        "Q".into(),
        // Transparency: a path's, a group's state block, and an object's opacity mask.
        "0 0 1 0 k\n2 0.5 0 0 1 Xy".into(),
        square(86),
        "0 Ae\nu".into(),
        square(90),
        "U\n0 0.4 1 1 1 Xy\n0 0 Xd\n6 () XW".into(),
        square(94),
        "%_/ArtDictionary :\n%_/Mask :\n%_X=\n%_0 g\n%_94 10 m\n%_98 10 L\n%_98 14 L\n%_f\n%_X+\n%_(Art) ,\n%_1 /Bool (Clipping) ,\n\
         %_0 /Bool (Inverted) ,\n%_0 /Bool (Disabled) ,\n%_1 /Bool (Linked) ,\n%_; (AI9_Mask) ,\n%_;"
            .into(),
        // Smooth and corner anchors by the case of each segment's operator, back to the start.
        "10 50 m 20 60 30 50 40 50 c 45 50 50 55 v 55 60 60 60 Y 60 50 l 50 40 30 40 10 50 C s".into(),
        "70 50 m 80 50 l 80 60 L 70 60 y h S".into(),
        "1 Xw".into(),
        "u".into(),
        "/AI11Text :\n0 /FreeUndo ,\n;".into(),
        "/AI11Text :\n1 /FreeUndo ,\n;\n1 (Style) XW".into(),
        "U".into(),
        "0 Xw".into(),
        "1 0 0 0 1 0 Bg".into(),
        "Bb\n1 (G) 0 0 0 1 1 0 0 1 0 0 1 Bg\n1 0 0 1 0 0 Xm\n0 0 0 0 0 0 Bm\n1 0 0 1 5 5 Bm\n0 BB".into(),
        "0 1 w 2 J 0 j 4 M [3 2]0 d 1 D".into(),
        "0 0 0 1 (Black global) 0.4 0 Xk".into(),
        "0 0 0 0 0 0 0 ([Registration]) 0.1 1 Xz".into(),
        "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p".into(),
        square(60),
        // A 2 × 1 CMYK image with an alpha channel, its samples in hex.
        "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceCMYK XN\n[ 4 0 0 4 10 30 ] 2 1 0 Xh\n[ 4 0 0 4 10 30 ] 0 0 2 1 2 1 8 4 1 0 0 0 4 4 0 0\n\
         %%BeginData: 18\rXI\nff000000000000ff80ff\n%%EndData\nXH\n%AI5_EndRaster\nN"
            .into(),
        // A 9 × 2 1-bit image mask (ImageMask 1) colorized by the global fill before it, in hex: it
        // ends with `F`, as Illustrator writes a mask it colorizes (`N` leaves one black).
        "0 0 0 1 (Black global) 0.4 0 Xk\n%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceGray XN\n[ 4 0 0 4 10 30 ] 9 2 0 Xh\n\
         [ 4 0 0 4 10 30 ] 0 0 9 2 9 2 1 1 0 0 0 1 4 4 0 0\n%%BeginData: 8\rXI\n6080ff00\n%%EndData\nXH\n%AI5_EndRaster\nF"
            .into(),
    ]
    .join("\n");
    let layer = |name: &str, visible: u8, body: &str| {
        format!("%AI5_BeginLayer\n{visible} 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n({name}) Ln\n{body}\nLB\n%AI5_EndLayer--\n")
    };
    format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n{PATTERN}{PALETTE}{}{}%%Trailer\n",
        layer("One", 1, &format!("{body}\n{}", layer("Sub", 1, &square(70)))),
        // A layer's own state block after its last compound path.
        layer("Two", 0, &format!("{}\n*u\n{}\n{}\n*U\n1 0.6 1 2 1 Xy\n0 0 Xd\n7 () XW", square(80), square(84), square(88)))
    )
}

/// The range of [`ai_written_meshes_never_panic`]'s cuts and edits: past the end of [`meshes_text`].
const MESHES_FUZZ_CHARS: usize = 24_000;

/// The editing data VectorCraft writes for a document with two gradient meshes: 2 × 3 patches whose
/// rows of points are RGB, CMYK and gray, at half opacity and named; a 1 × 1 mesh with a point at
/// 40% opacity; and an instance of a symbol whose art is a 2 × 1 mesh.
fn meshes_text() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        use craft_geom::Rect;
        use vectorcraft_color::Color;
        use vectorcraft_doc::live::{GradientMesh, MeshPoint, grid_points, smooth_handles};
        use vectorcraft_doc::{Node, NodeKind};
        let mesh = |r: Rect, rows: u32, cols: u32, color: &dyn Fn(usize) -> Color| {
            let pts = grid_points(r, rows, cols);
            let handles = smooth_handles(rows, cols, &pts);
            let width = cols as usize + 1;
            let points = pts.iter().zip(handles).enumerate().map(|(i, (p, h))| MeshPoint::new(*p, color(i / width), 1.0, h)).collect();
            GradientMesh { rows, cols, points }
        };
        let mut doc = Document::new(300.0, 200.0);
        let layer = doc.layers[0].id;
        let sheet = mesh(Rect::new(20.0, 20.0, 200.0, 120.0), 2, 3, &|row| match row {
            0 => Color::rgb(1.0, 0.5, 0.0),
            1 => Color::cmyk(0.1, 0.6, 0.2, 0.05),
            _ => Color::gray(0.4),
        });
        let mut sheet = Node::new(doc.alloc_id(), NodeKind::Mesh(sheet));
        (sheet.name, sheet.opacity) = (Some("Sheet".into()), 0.5);
        doc.insert(Some(layer), usize::MAX, sheet).unwrap();
        let mut small = mesh(Rect::new(220.0, 20.0, 280.0, 80.0), 1, 1, &|row| Color::rgb(0.0, 0.3, 0.3 + 0.5 * row as f32));
        small.points[1].opacity = 0.4;
        let small = Node::new(doc.alloc_id(), NodeKind::Mesh(small));
        doc.insert(Some(layer), usize::MAX, small).unwrap();
        let patch = mesh(Rect::new(0.0, 0.0, 40.0, 30.0), 2, 1, &|row| Color::rgb(0.2 * row as f32, 0.6, 0.1));
        let patch = Node::new(doc.alloc_id(), NodeKind::Mesh(patch));
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Patch".into(), art: std::sync::Arc::new(patch) });
        let instance =
            Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Patch".into(), xf: craft_geom::Affine::translate((20.0, 140.0)) });
        doc.insert(Some(layer), usize::MAX, instance).unwrap();
        let out = vectorcraft_eps::export_ai_editing(&doc, &vectorcraft_eps::AiEditingOptions::default()).unwrap();
        String::from_utf8(out.program).unwrap()
    })
}

/// The data [`ai_written_meshes_never_panic`] damages, as it is, opens with both meshes, the symbol
/// with its mesh and its instance, and the property's cuts and edits reach all of it.
#[test]
fn the_written_meshes_fuzz_data_opens_as_meshes() {
    use vectorcraft_doc::NodeKind;
    let text = meshes_text();
    assert!(text.chars().count() < MESHES_FUZZ_CHARS, "{}", text.chars().count());
    for mark in ["%AI14_BeginSymbol", "%AI5_BeginLayer", "/Mesh X!", "%_[2 3] /Size X#", "%_/DeviceCMYK /CS X#", "/End X!", "/SymbolInstance :"] {
        assert!(text.replace("\r\n", "\n").contains(mark), "{mark}");
    }
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(text)].concat();
    let (d, warnings, layered) = vectorcraft_eps::layered_ai(&private, Document::new(300.0, 200.0), vec![], false, true, 1.0).unwrap();
    assert!(layered, "{warnings:?}");
    let art = d.layers[0].children().unwrap();
    let kinds: Vec<&str> = art
        .iter()
        .map(|n| match n.kind {
            NodeKind::Mesh(_) => "mesh",
            NodeKind::SymbolInstance { .. } => "instance",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["mesh", "mesh", "instance"], "{warnings:?}");
    let patch = d.symbols.iter().find(|s| s.name == "Patch").map(|s| &s.art.kind);
    assert!(matches!(patch, Some(NodeKind::Mesh(_))), "{patch:?}");
}

fn zstd(text: &str) -> Vec<u8> {
    ruzstd::encoding::compress_to_vec(text.as_bytes(), ruzstd::encoding::CompressionLevel::Fastest)
}

/// A one-page `.ai` whose page's content stream has decode parameters the import refuses (#4366),
/// carrying `private` in one stream with the entries `filter`, under the key `{key}1` of its
/// `PieceInfo`; with an object stream of entries `object_stream` when they aren't empty.
fn refused_ai(private: &[u8], key: &str, filter: &str, object_stream: &str) -> Vec<u8> {
    let stream = |dict: &str, data: &[u8]| [format!("<< {dict} /Length {} >>\nstream\n", data.len()).as_bytes(), data, b"\nendstream"].concat();
    let mut objects: Vec<Vec<u8>> = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /PieceInfo << /Illustrator << /Private << /{key}1 5 0 R /NumBlock 1 >> >> >> >>")
            .into_bytes(),
        stream("/DecodeParms << /Predictor 12 /Columns 0 >>", b"0 g 10 10 20 20 re f"),
        stream(filter, private),
    ];
    if !object_stream.is_empty() {
        objects.push(stream(object_stream, b"8 0 << >>"));
    }
    let mut out = b"%PDF-1.5\n".to_vec();
    let mut offsets = vec![];
    for (i, o) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for off in offsets {
        out.extend(format!("{off:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).bytes());
    out
}

/// An EPS drawing a square whose private data holds `editing`.
fn editing_eps(editing: &str) -> Vec<u8> {
    let lines: Vec<String> = ascii85(&zstd(editing)).as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    format!(
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n0 0 1 0 setcmykcolor 10 10 moveto 14 10 lineto 14 14 lineto closepath fill\nshowpage\n%%EOF\n%AI9_PrivateDataBegin\n%AI24_DataStream\n{}\n%AI9_PrivateDataEnd\n",
        lines.join("\n")
    )
    .into_bytes()
}

/// The fuzzed editing data, as it is, opens with its palette's swatches in its order and groups,
/// the spot colour the art doesn't use included (the gradient isn't defined: left out).
#[test]
fn the_editing_fixture_reads_its_palette() {
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&editing_text())].concat();
    let (doc, warnings, layers) = vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap();
    assert!(layers, "{warnings:?}");
    let swatches: Vec<&str> = doc.swatches.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(swatches, ["[None]", "Black", "Unused ink", "Black global", "Dots"]);
    assert!(doc.swatch("Unused ink").is_some_and(|s| s.spot && s.global));
    let groups: Vec<(&str, Vec<&str>)> =
        doc.swatch_groups.iter().map(|g| (g.name.as_str(), g.swatches.iter().map(|s| s.name.as_str()).collect())).collect();
    assert_eq!(groups, [("Greys", vec!["K50", "Gray K=25"])], "the swatch without a name is named by its values");
}

/// The fuzzed editing data, as it is, reads its CMYK image with its ink amounts and its alpha
/// channel as an opacity mask.
#[test]
fn the_editing_fixture_reads_its_cmyk_image_with_its_mask() {
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&editing_text())].concat();
    let (doc, warnings, layers) = vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap();
    let mut found = vec![];
    doc.visit_images(|n, im| found.push((doc.images[&im.key].cmyk().map(|i| i.data), n.extras().mask.is_some())));
    assert!(layers && found.contains(&(Some(vec![255, 0, 0, 0, 0, 0, 0, 255]), true)), "{found:?} {warnings:?}");
}

/// The fuzzed editing data, as it is, reads its 1-bit image mask as an image colorized with the
/// global color before it.
#[test]
fn the_editing_fixture_reads_its_image_mask_colorized() {
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&editing_text())].concat();
    let (doc, warnings, layers) = vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap();
    let mut found = vec![];
    doc.visit_images(|n, im| {
        if let Some(vectorcraft_color::Paint::Solid { swatch, .. }) = n.extras().colorize.as_deref() {
            found.push((swatch.clone(), im.width, im.height, doc.images[&im.key].coverage().map(|c| c.2)));
        }
    });
    // Clear bits (black) show the color; set bits (white) are transparent.
    let cover = vec![255, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255];
    assert!(layers && found == [(Some("Black global".to_string()), 9, 2, Some(cover))], "{found:?} {warnings:?}");
}

/// The text document of a story of centred type with two styles, as an editing copy keeps it: its
/// type is superscript (key 13), at the proportions of the text settings (keys 3 to 7), and its
/// paragraph takes the first of the document's Mojikumi sets (key 28).
fn text_document_text() -> String {
    "/0 << /1 << /0 [ << /0 << /0 << /0 (Helvetica) >> >> >> ] >> /3 << /0 [ << /0 << /0 (GyomatsuYakumonoHankaku) >> >> << /0 << /0 (TsumeGumi) >> >> ] >> \
     /8 << /0 [ << /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 3 4 ] >> >> >> ] >> >>\n\
     /1 << /0 << /3 0.5 /4 0.25 /5 0.4 /6 0.125 /7 0.8 >> /1 [ << /0 << /0 (Hi\\rthere\\r) /5 << /0 [ << /0 << /0 << /0 () /5 << /0 2 /28 0 >> /6 0 >> >> /1 9 >> ] >> \
     /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /0 0 /1 14.0 /13 1 /53 << /99 /CAITextPaint /0 << /0 2 /1 [ 1.0 0.0 1.0 0.0 0.0 ] >> >> >> >> >> /1 9 >> ] >> >> \
     /1 << /0 [ << /0 0 >> ] /2 [ << /99 /PC /6 [ << /99 /F /0 << /0 [ 8200.0 8180.0 ] >> /6 [ << /99 /R /6 [ << /99 /R /6 [ << /99 /L /6 [ \
     << /99 /S /0 << /0 [ -5.0 0.0 ] >> /15 << /0 3 >> >> ] >> << /99 /L /0 << /0 [ 0.0 16.8 ] >> /6 [ << /99 /S /0 << /0 [ -9.0 0.0 ] >> /15 << /0 6 >> >> ] >> ] >> ] >> ] >> ] >> ] >> >> ] /2 << /1 12.0 >> >>\n"
        .to_string()
}

/// The text document of area type threaded through two frames and of type on a path, as an
/// editing copy keeps it (frames on the canvas, y down).
fn frames_document_text() -> String {
    let area = |x0: f64, x1: f64| {
        let (y0, y1) = (8201.5, 8221.5);
        let corners = [(x0, y0), (x0, y1), (x1, y1), (x1, y0), (x0, y0)];
        let segments: Vec<String> = corners.windows(2).map(|w| format!("{0} {1} {0} {1} {2} {3} {2} {3}", w[0].0, w[0].1, w[1].0, w[1].1)).collect();
        format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {} ] >> /2 << /0 1 /7 18 >> >> >>", segments.join(" "))
    };
    let path = "<< /0 << /0 [ 0 0 ] /1 << /0 [ 8151.5 8171.5 8151.5 8171.5 8191.5 8161.5 8191.5 8171.5 8191.5 8171.5 8211.5 8181.5 8231.5 8171.5 8231.5 8171.5 ] >> /2 << /0 2 /6 [ 0.5 2.0 ] >> >> >>";
    let story = |text: &str, frames: &str, style: &str| {
        let n = text.chars().count() - text.matches('\\').count();
        format!(
            "<< /0 << /0 ({text}) /5 << /0 [ << /0 << /0 << /0 () /5 << /0 2 /1 4 /2 6 >> /6 0 >> >> /1 {n} >> ] >> \
             /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << {style} >> >> >> /1 {n} >> ] >> >> /1 << /0 [ {frames} ] >> >>"
        )
    };
    format!(
        "/0 << /1 << /0 [ << /0 << /0 << /0 (Helvetica) >> >> >> ] >> /8 << /0 [ {} {} {path} ] >> >>\n/1 << /1 [ {} {} ] /2 << /1 12.0 >> >>\n",
        area(8151.5, 8201.5),
        area(8211.5, 8241.5),
        story(
            "A story in two frames\\rand more\\r",
            "<< /0 0 >> << /0 1 >>",
            "/1 9.0 /8 50 /53 << /99 /CAITextPaint /0 << /0 1 /1 [ 1.0 1.0 0.0 0.0 ] >> >>"
        ),
        story("On a path\\r", "<< /0 2 >>", "/1 8.0"),
    )
}

/// The text document of vertical type (key 1 of what each frame carries at 2) as an editing copy
/// keeps it: point type in two columns with a Tate-chu-yoko run (key 35 at 3), area type and type
/// on a path.
fn vertical_document_text() -> String {
    let area = "<< /0 << /0 [ 0 0 ] /1 << /0 [ 8151.5 8171.5 8151.5 8171.5 8201.5 8171.5 8201.5 8171.5 8201.5 8171.5 8201.5 8171.5 8201.5 8221.5 8201.5 8221.5 8201.5 8221.5 8201.5 8221.5 8151.5 8221.5 8151.5 8221.5 8151.5 8221.5 8151.5 8221.5 8151.5 8171.5 8151.5 8171.5 ] >> /2 << /0 1 /1 2 >> >> >>";
    let path = "<< /0 << /0 [ 0 0 ] /1 << /0 [ 8151.5 8171.5 8151.5 8171.5 8191.5 8161.5 8191.5 8171.5 8191.5 8171.5 8211.5 8181.5 8231.5 8171.5 8231.5 8171.5 ] >> /2 << /0 2 /1 2 /6 [ 0.5 2.0 ] >> >> >>";
    let point = "<< /0 << /0 [ 0 0 ] /2 << /1 2 /2 [ 1 0 0 1 3 4 ] >> >> >>";
    let run = |n: usize, own: &str| format!("<< /0 << /0 << /0 () /5 0 /6 << /0 0 /1 12.0 {own}>> >> >> /1 {n} >>");
    let story = |text: &str, frame: usize, runs: &str, layout: &str| {
        format!("<< /0 << /0 ({text}) /6 << /0 [ {runs} ] >> >> /1 << /0 [ << /0 {frame} >> ] {layout}>> >>")
    };
    let columns = "/2 [ << /99 /PC /6 [ << /99 /F /0 << /0 [ 8200.0 8180.0 ] >> /6 [ << /99 /R /6 [ << /99 /R /6 [ \
                   << /99 /L /6 [ << /99 /S /0 << /0 [ 0.0 0.0 ] >> >> ] >> << /99 /L /0 << /0 [ -6.0 14.4 ] >> /6 [ << /99 /S /0 << /0 [ 0.0 0.0 ] >> >> ] >> \
                   ] >> ] >> ] >> ] >> ] ";
    format!(
        "/0 << /1 << /0 [ << /0 << /0 << /0 (Helvetica) >> >> >> ] >> /8 << /0 [ {point} {area} {path} ] >> >>\n\
         /1 << /1 [ {} {} {} ] /2 << /1 12.0 /35 1 /47 0 /48 0 >> >>\n",
        story("Day 12\\rnext\\r", 0, &format!("{} {} {}", run(4, ""), run(2, "/35 3 /47 -2 /48 3 "), run(6, "/35 2 ")), columns),
        story("Vertical area type wraps\\r", 1, &run(25, ""), ""),
        story("On a path\\r", 2, &run(10, "/35 3 "), ""),
    )
}

/// The text objects of [`vertical_document_text`]: one per story.
const VERTICAL_OBJECTS: &str = "/AI11Text :\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n/AI11Text :\n0 /FrameIndex ,\n1 /StoryIndex ,\n;\n/AI11Text :\n0 /FrameIndex ,\n2 /StoryIndex ,\n;\n";

/// The fuzzed vertical fixture, as it is, reads as vertical point, area and path type, with the
/// Tate-chu-yoko run marked.
#[test]
fn the_vertical_fixture_reads_as_vertical_type() {
    let l = vectorcraft_engine::cmd::fileio::load("x.eps", &text_eps_of(&vertical_document_text(), VERTICAL_OBJECTS)).unwrap();
    let mut found = vec![];
    l.doc.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            let tcy: Vec<&str> = t.runs.iter().filter(|r| r.style.tate_chu_yoko).map(|r| r.text.as_str()).collect();
            let roman: Vec<&str> = t.runs.iter().filter(|r| r.style.standard_vertical_roman).map(|r| r.text.as_str()).collect();
            found.push((t.plain_text(), t.vertical, tcy.join("|"), roman.join("|")));
        }
    });
    // Key 35 at 1 in the defaults: Standard Vertical Roman Alignment, except where a run has 3 or 2.
    let want = [
        ("Day 12\nnext", true, "12", "Day "),
        ("Vertical area type wraps", true, "", "Vertical area type wraps"),
        ("On a path", true, "On a path", ""),
    ];
    assert_eq!(found, want.map(|(a, b, c, d)| (a.to_string(), b, c.to_string(), d.to_string())), "{:?}", l.warnings);
}

/// The text objects of [`frames_document_text`]: story 0 in its two frames, story 1 in its one (a
/// text object names its frame among its story's).
const FRAME_OBJECTS: &str = "/AI11Text :\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n/AI11Text :\n1 /FrameIndex ,\n0 /StoryIndex ,\n;\n/AI11Text :\n0 /FrameIndex ,\n1 /StoryIndex ,\n;\n";

/// The fuzzed fixture, as it is, reads as area type in two threaded frames and type on a path.
#[test]
fn the_frames_fixture_reads_as_threaded_area_type_and_type_on_a_path() {
    let l = vectorcraft_engine::cmd::fileio::load("x.eps", &text_eps_of(&frames_document_text(), FRAME_OBJECTS)).unwrap();
    let mut kinds = vec![];
    l.doc.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            kinds.push(match t.kind {
                vectorcraft_doc::TextKind::Area { .. } => "area",
                vectorcraft_doc::TextKind::OnPath { .. } => "path",
                _ => "point",
            });
        }
    });
    assert_eq!(kinds, ["area", "area", "path"], "{:?}", l.warnings);
    assert_eq!(l.doc.text_threads.len(), 1);
}

/// The smallest failing input `eps_text_frames_never_panic` found: the first frame's bottom edge
/// has a control point at x = 8e115 (`8e0115`). That frame holds no text, and the story flows on
/// into the second frame.
#[test]
fn a_text_frame_with_a_control_point_at_8e115_opens_with_its_story_in_the_next_frame() {
    let text = mutate_text(&frames_document_text(), 1397, &[(191, '1'), (1586, 'e')]);
    assert!(text.contains(" 8e0115 "));
    let l = vectorcraft_engine::cmd::fileio::load("x.eps", &text_eps_of(&text, FRAME_OBJECTS)).unwrap();
    let mut texts = vec![];
    l.doc.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            texts.push(t.plain_text());
        }
    });
    assert_eq!(texts, ["", "A story in two frames\nand more", "On a path"], "{:?}", l.warnings);
    survive("a frame with a control point at 8e115 pt", || Some(l.doc)).unwrap();
}

/// An EPS with a hidden text object whose story is in `document`.
fn text_eps(document: &str) -> Vec<u8> {
    text_eps_of(document, "/AI11Text :\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n")
}

/// An EPS with the text `objects` on a hidden layer, their stories in `document`.
fn text_eps_of(document: &str, objects: &str) -> Vec<u8> {
    editing_eps(&text_editing_of(document, objects))
}

/// The editing data of [`text_eps_of`].
fn text_editing_of(document: &str, objects: &str) -> String {
    let lines: Vec<String> = ascii85(document.as_bytes()).as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n%AI3_TemplateBox: 50 50 50 50\n\
         %AI5_BeginLayer\n0 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n(Spare) Ln\n{objects}LB\n%AI5_EndLayer--\n\
         %AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n%%Trailer\n",
        lines.join("\n")
    )
}

/// Area Type Options as an area frame's data may keep them: rows, columns, gutters and the first
/// baseline, and keys besides, each with a value of any kind, in or out of range.
/// A paragraph's attributes as a text document might keep them: an alignment (key 0), auto leading
/// (7), hyphenation options (10 to 15) and tab stops (30) of any value or type, the stops a list of
/// any length whose entries may be anything.
fn arb_paragraph_attributes() -> impl Strategy<Value = String> {
    let values = prop::sample::select(vec![
        "0",
        "1",
        "2",
        "3",
        "6",
        "7",
        "-1",
        "2.5",
        "1e400",
        "-1e400",
        "NaN",
        "inf",
        "1e9",
        "(x)",
        "true",
        "false",
        "/nil",
        "[ 1 ]",
        "<< /0 1 >>",
    ]);
    let keys = prop::sample::select(vec!["0", "7", "10", "11", "12", "13", "14", "15"]);
    let stop = (values.clone(), values.clone(), 0usize..3).prop_map(|(at, align, shape)| match shape {
        0 => format!("<< /0 {at} /1 {align} >>"),
        1 => format!("<< /1 {align} >>"),
        _ => at.to_string(),
    });
    let tabs = (prop::collection::vec(stop, 0..40), 0usize..4).prop_map(|(stops, shape)| match shape {
        0 => format!("/30 << /0 [ {} ] >>", stops.join(" ")),
        1 => "/30 << /0 7 >>".to_string(),
        2 => "/30 [ 1 2 ]".to_string(),
        _ => String::new(),
    });
    (prop::collection::vec((keys, values), 0..8), tabs).prop_map(|(kv, tabs)| {
        let mut attrs: Vec<String> = kv.iter().map(|(k, v)| format!("/{k} {v}")).collect();
        attrs.push(tabs);
        attrs.join(" ")
    })
}

fn arb_area_options() -> impl Strategy<Value = String> {
    let keys = prop::sample::select(vec!["3", "4", "5", "7", "8", "10", "13", "14"]);
    let values = prop::sample::select(vec![
        "0",
        "1",
        "2",
        "3",
        "2.5",
        "-3",
        "1e9",
        "1e400",
        "NaN",
        "inf",
        "-inf",
        "(x)",
        "true",
        "/Name",
        "[ 1 2 ]",
        "<< /0 0 /1 30 >>",
        "<< /0 3 /1 NaN >>",
        "<< /0 4 /1 -inf >>",
        "<< /0 99 /1 1e300 >>",
        "<< /0 << /0 1 >> /1 [ ] >>",
        "<< /1 30 >>",
    ]);
    prop::collection::vec((keys, values), 0..8).prop_map(|kv| kv.iter().map(|(k, v)| format!("/{k} {v}")).collect::<Vec<_>>().join(" "))
}

/// Type on a Path Options as a frame might keep them at key 11: nothing, a value that isn't a
/// dictionary, or a dictionary of codes and flags of any value or type.
fn arb_path_options() -> impl Strategy<Value = String> {
    let keys = prop::sample::select(vec!["0", "1", "2", "3", "4", "6", "7", "18", "22"]);
    let values = prop::sample::select(vec![
        "0",
        "1",
        "2",
        "3",
        "4",
        "5",
        "-1",
        "2.5",
        "1e400",
        "NaN",
        "inf",
        "(x)",
        "true",
        "false",
        "/Name",
        "[ 1 ]",
        "<< /0 1 >>",
    ]);
    (prop::collection::vec((keys, values), 0..6), 0usize..3).prop_map(|(kv, shape)| match shape {
        0 => format!("/11 << {} >>", kv.iter().map(|(k, v)| format!("/{k} {v}")).collect::<Vec<_>>().join(" ")),
        1 => "/11 3".to_string(),
        _ => String::new(),
    })
}

/// A text document of `kinds.len()` stories, story `i` in frame `i` of kind `kinds[i]` (0 point type,
/// 1 area type, 2 type on a path, others a kind the reader doesn't know), with a line break inside
/// its paragraph (`\x03`) at each of `soft` (by character, wrapping, the story's end included) and
/// its paragraph runs `runs` characters long (the whole story when there are none).
fn stories_document_text(kinds: &[u8], soft: &[usize], runs: &[usize]) -> String {
    let frames: Vec<String> = kinds
        .iter()
        .enumerate()
        .map(|(i, kind)| {
            // Six rows 15 apart on the page (the canvas is y down), then the same rows again a little
            // to the right.
            let (x, y) = (8150.0 + (i / 6) as f64 * 5.0, 8150.0 + (i % 6) as f64 * 15.0);
            match kind {
                0 => format!("<< /0 << /0 [ 0 0 ] /2 << /2 [ 1 0 0 1 {x} {y} ] >> >> >>"),
                1 => format!(
                    "<< /0 << /0 [ 0 0 ] /1 << /0 [ {x} {y} {x} {y} {0} {y} {0} {y} {0} {y} {0} {y} {0} {1} {0} {1} {0} {1} {0} {1} {x} {1} {x} {1} ] >> /2 << /0 1 >> >> >>",
                    x + 70.0,
                    y + 12.0
                ),
                2 => format!("<< /0 << /0 [ 0 0 ] /1 << /0 [ {x} {y} {x} {y} {0} {y} {0} {y} ] >> /2 << /0 2 /6 [ 0 0.9 ] >> >> >>", x + 70.0),
                k => format!("<< /0 << /0 [ 0 0 ] /2 << /0 {k} /2 [ 1 0 0 1 {x} {y} ] >> >> >>"),
            }
        })
        .collect();
    let stories: Vec<String> = (0..kinds.len())
        .map(|i| {
            let mut chars: Vec<char> = format!("Line {i} one two\rand three\r").chars().collect();
            for at in soft {
                chars.insert(at % (chars.len() + 1), '\x03');
            }
            let n = chars.len();
            let text: String = chars.iter().map(|c| match c {
                '\r' => "\\r".to_string(),
                '\x03' => "\\003".to_string(),
                c => c.to_string(),
            }).collect();
            let lengths: Vec<usize> = if runs.is_empty() { vec![n] } else { runs.to_vec() };
            let paras: String = lengths
                .iter()
                .enumerate()
                .map(|(j, len)| format!("<< /0 << /0 << /0 () /5 << /0 {} /2 2 /4 {j} >> /6 0 >> >> /1 {len} >> ", j % 3))
                .collect();
            format!(
                "<< /0 << /0 ({text}) /5 << /0 [ {paras}] >> /6 << /0 [ << /0 << /0 << /0 () /5 0 /6 << /1 8.0 >> >> >> /1 {n} >> ] >> >> /1 << /0 [ << /0 {i} >> ] >> >>"
            )
        })
        .collect();
    format!(
        "/0 << /1 << /0 [ << /0 << /0 << /0 (Helvetica) >> >> >> ] >> /8 << /0 [ {} ] >> >>\n/1 << /1 [ {} ] /2 << /1 12.0 >> >>\n",
        frames.join(" "),
        stories.join(" ")
    )
}

/// An EPS whose page draws `page` (PostScript), with the text `objects` on a layer that shows and
/// the stories in `document`.
fn shown_text_eps(document: &str, objects: &str, page: &str) -> Vec<u8> {
    let lines: Vec<String> = ascii85(document.as_bytes()).as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    let editing = format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n%AI3_TemplateBox: 50 50 50 50\n\
         %AI5_BeginLayer\n1 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n(Words) Ln\n{objects}LB\n%AI5_EndLayer--\n\
         %AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n{}\n%AI11_EndTextDocument\n%%Trailer\n",
        lines.join("\n")
    );
    let stream = ascii85(&zstd(&editing));
    let private: Vec<String> = stream.as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    format!(
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n0 0 0 1 setcmykcolor /Helvetica findfont 8 scalefont setfont {page}\nshowpage\n%%EOF\n%AI9_PrivateDataBegin\n%AI24_DataStream\n{}\n%AI9_PrivateDataEnd\n",
        private.join("\n")
    )
    .into_bytes()
}

/// The page of [`stories_document_text`]'s first story's first line, at its place.
const FIRST_LINE: &str = "8.5 91.5 moveto (Line 0 one two) show";

/// The text objects of `pairs` (story, frame among the story's).
fn story_objects(pairs: &[(u32, u32)]) -> String {
    pairs.iter().map(|(story, frame)| format!("/AI11Text :\n{frame} /FrameIndex ,\n{story} /StoryIndex ,\n;\n")).collect()
}

/// The fixture, as it is (point type, area type and type on a path, a line break inside each
/// paragraph), opens with its layers and every story's type from its text document.
#[test]
fn the_shown_stories_fixture_opens_with_its_layers() {
    let doc = stories_document_text(&[0, 1, 2], &[4], &[]);
    // Each story's first line where the page draws it: the area type's below its frame's top, the
    // type on a path on its path.
    let page = format!("{FIRST_LINE} 8.5 69.5 moveto (Line 1) show 8.5 61.5 moveto (Line 2) show");
    let l = vectorcraft_engine::cmd::fileio::load("x.eps", &shown_text_eps(&doc, &story_objects(&[(0, 0), (1, 0), (2, 0)]), &page)).unwrap();
    let names: Vec<_> = l.doc.layers.iter().map(|l| l.name.clone()).collect();
    assert_eq!(names, [Some("Words".to_string())], "{:?}", l.warnings);
    let mut texts = vec![];
    l.doc.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            texts.push(t.plain_text());
        }
    });
    assert_eq!(texts.len(), 3, "{texts:?} {:?}", l.warnings);
    assert!(texts.iter().all(|t| t.contains('\u{2028}') && t.contains('\n')), "{texts:?}");
}

/// The fuzzed editing data with its layer, pattern and global colour named in code page 949 opens
/// with those names, read in that encoding, from its layers.
#[test]
fn the_editing_fixture_reads_names_in_a_legacy_encoding() {
    // 레이어 1, then 빨강.
    let text = editing_text()
        .replace("(One) Ln", r"(\267\271\300\314\276\356 1) Ln")
        .replace("(Dots)", r"(\273\241\260\255)")
        .replace("(Black global)", r"(\273\241\260\255 global)");
    let bytes = editing_eps(&text);
    let r = vectorcraft_eps::import_names(&bytes, true, true, vectorcraft_eps::NameEncoding::Korean).unwrap();
    let names: Vec<_> = r.document.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
    assert_eq!(names, ["레이어 1", "Two"], "{:?}", r.warnings);
    assert!(r.document.pattern("빨강").is_some(), "{:?}", r.warnings);
    assert!(r.document.swatch("빨강 global").is_some_and(|s| s.global), "{:?}", r.warnings);
}

proptest! {
    #![proptest_config(config())]

    /// An Illustrator EPS with text objects that show, in frames of every kind and some the reader
    /// doesn't know, naming stories and frames that may not exist, with line breaks inside their
    /// paragraphs and paragraph runs of any length: read as its layers, or as its page.
    #[test]
    fn eps_shown_stories_never_panic(
        kinds in prop::collection::vec(0u8..4, 1..20),
        pairs in prop::collection::vec((0u32..24, 0u32..3), 1..24),
        soft in prop::collection::vec(0usize..40, 0..5),
        runs in prop::collection::vec(0usize..40, 0..5),
    ) {
        let kinds: Vec<u8> = kinds.into_iter().map(|k| if k == 3 { 9 } else { k }).collect();
        let bytes = shown_text_eps(&stories_document_text(&kinds, &soft, &runs), &story_objects(&pairs), FIRST_LINE);
        survive("EPS with shown stories", || vectorcraft_engine::cmd::fileio::load("x.eps", &bytes).ok().map(|l| l.doc))?;
    }

    /// An Illustrator EPS whose text document is damaged or hostile: read as its type, or without it.
    #[test]
    fn eps_text_document_never_panics(cut in 0usize..1_500, edits in prop::collection::vec((0usize..1_500, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '/', '[', ']', '<', '>', '\\', 'e', '1'])), 0..12)) {
        let text = mutate_text(&text_document_text(), cut, &edits);
        let bytes = text_eps(&text);
        survive("mutated EPS text document", || vectorcraft_eps::import(&bytes).ok().map(|r| r.document))?;
    }

    /// The same for area type threaded through frames and type on a path, opened as a document
    /// (its threads flow).
    #[test]
    fn eps_text_frames_never_panic(cut in 0usize..2_500, edits in prop::collection::vec((0usize..2_500, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '/', '[', ']', '<', '>', '\\', 'e', '1', '2'])), 0..12)) {
        let text = mutate_text(&frames_document_text(), cut, &edits);
        let bytes = text_eps_of(&text, FRAME_OBJECTS);
        survive("mutated EPS text frames", || vectorcraft_engine::cmd::fileio::load("x.eps", &bytes).ok().map(|l| l.doc))?;
    }

    /// The threaded area type of the same text document with hostile Area Type Options in each of its
    /// frames, opened as an EPS document and as a `.ai`'s editing data.
    #[test]
    fn text_frames_with_hostile_area_options_never_panic(first in arb_area_options(), second in arb_area_options()) {
        let text = frames_document_text().replacen("/0 1 /7 18", &format!("/0 1 {first}"), 1).replacen("/0 1 /7 18", &format!("/0 1 {second}"), 1);
        let editing = text_editing_of(&text, FRAME_OBJECTS);
        let bytes = editing_eps(&editing);
        survive("EPS text frames with hostile area options", || vectorcraft_engine::cmd::fileio::load("x.eps", &bytes).ok().map(|l| l.doc))?;
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&editing)].concat();
        survive(".ai text frames with hostile area options", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// The same text document with hostile paragraph attributes: an alignment, auto leading,
    /// hyphenation options and tab stops of any value, type or size.
    #[test]
    fn text_frames_with_hostile_paragraph_attributes_never_panic(attrs in arb_paragraph_attributes()) {
        let text = frames_document_text().replace("/5 << /0 2 /1 4 /2 6 >>", &format!("/5 << /1 4 /2 6 {attrs} >>"));
        let editing = text_editing_of(&text, FRAME_OBJECTS);
        let bytes = editing_eps(&editing);
        survive("EPS text frames with hostile paragraph attributes", || vectorcraft_engine::cmd::fileio::load("x.eps", &bytes).ok().map(|l| l.doc))?;
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&editing)].concat();
        survive(".ai text frames with hostile paragraph attributes", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// The type on a path of the same text document with hostile Type on a Path Options, opened as
    /// an EPS document and as a `.ai`'s editing data.
    #[test]
    fn text_frames_with_hostile_path_options_never_panic(options in arb_path_options()) {
        let text = frames_document_text().replacen("/6 [ 0.5 2.0 ]", &format!("/6 [ 0.5 2.0 ] {options}"), 1);
        let editing = text_editing_of(&text, FRAME_OBJECTS);
        let bytes = editing_eps(&editing);
        survive("EPS text frames with hostile path options", || vectorcraft_engine::cmd::fileio::load("x.eps", &bytes).ok().map(|l| l.doc))?;
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&editing)].concat();
        survive(".ai text frames with hostile path options", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// The same for vertical type and Tate-chu-yoko runs: orientations and baseline directions of
    /// any value, type or size.
    #[test]
    fn eps_vertical_text_never_panics(cut in 0usize..2_000, edits in prop::collection::vec((0usize..2_000, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '/', '[', ']', '<', '>', '\\', 'e', '1', '2', '3'])), 0..12)) {
        let text = mutate_text(&vertical_document_text(), cut, &edits);
        let bytes = text_eps_of(&text, VERTICAL_OBJECTS);
        survive("mutated EPS vertical text", || vectorcraft_engine::cmd::fileio::load("x.eps", &bytes).ok().map(|l| l.doc))?;
    }

    /// An Illustrator EPS whose editing data is damaged or hostile: read as its layers, or as its page.
    #[test]
    fn eps_editing_data_never_panics(cut in 0usize..3_000, edits in prop::collection::vec((0usize..3_000, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '/', ':', ';', '[', ']', '%', 'q', 'Q', 'W', 'u', 'U', 'L', 'l', 'c', 'C', 'v', 'V', 'y', 'Y', 'k', 'x'])), 0..12)) {
        let text = mutate_text(&editing_text(), cut, &edits);
        let bytes = editing_eps(&text);
        survive("mutated EPS editing data", || vectorcraft_eps::import(&bytes).ok().map(|r| r.document))?;
    }

    /// Names of any bytes (a layer's, a pattern's, a global colour's) read in any legacy name
    /// encoding: each byte written as an octal escape, so every code page sees bytes it doesn't
    /// define, cut sequences and UTF-8 alike.
    #[test]
    fn eps_editing_data_names_in_any_encoding_never_panic(
        name in prop::collection::vec(any::<u8>(), 0..24),
        encoding in prop::sample::select(vectorcraft_eps::NameEncoding::LABELS.to_vec()),
    ) {
        let escaped: String = name.iter().map(|b| format!("\\{b:03o}")).collect();
        let text = editing_text()
            .replace("(One) Ln", &format!("({escaped}) Ln"))
            .replace("(Dots)", &format!("({escaped})"))
            .replace("(Black global)", &format!("({escaped} global)"));
        let bytes = editing_eps(&text);
        let encoding = vectorcraft_eps::NameEncoding::from_label(encoding).unwrap();
        survive("EPS editing data names in a legacy encoding", || {
            vectorcraft_eps::import_names(&bytes, true, false, encoding).ok().map(|r| r.document)
        })?;
    }

    /// A `.ai` whose envelopes are damaged or hostile: any kind, warp style, options word,
    /// Fidelity and grid size, corners out of range or repeated, the contents block cut short.
    #[test]
    fn ai_envelope_never_panics(
        kind in prop::sample::select(vec![0i64, 1, 2, 3, 4, -1, 1 << 40]),
        style in prop::sample::select(vec![0i64, 1, 8, 15, 16, -3, i64::MAX]),
        word in prop::sample::select(vec![0i64, 1, 131073, 65536, 0x2_0007, 1 << 18, -1, i64::MAX]),
        fidelity in prop::sample::select(vec!["50", "0", "100", "101", "-1", "1e308", "nan"]),
        size in prop::sample::select(vec!["[1 1]", "[3 2]", "[0 0]", "[51 1]", "[100000 100000]", "[-1 2]", "[1e308 1]"]),
        corner in prop::sample::select(vec!["10 10", "1e308 -1e308", "nan 0", "10 10 10 10", "0"]),
        art_width in prop::sample::select(vec!["81", "80", "0", "-5", "1e308", "nan"]),
        art_height in prop::sample::select(vec!["81", "80", "0", "-5", "1e308", "nan"]),
        weight in prop::sample::select(vec!["1", "0", "1e308", "-1"]),
        edit in 0i64..2,
        cut in 0usize..2_000,
        edits in prop::collection::vec((0usize..2_000, prop::sample::select(vec!['0', '9', '-', ' ', '\n', '(', ')', '/', ':', ';', ',', '[', ']', '%', '_', 'X', 'u', 'U'])), 0..8),
    ) {
        use vectorcraft_testkit::ai;
        let n = |x: &str, y: &str| format!("%_[0.5 1 {x} {y} {x} {y} 1 {x} {y} 1] /N X#\n");
        let mesh = format!(
            "%_/Mesh X!\n%_2 /Version X#\n%_/Cartesian /Type X#\n%_{size} /Size X#\n%_/Data X#\n%_[0 0] /P X#\n{}{}{}%_[{corner}] /N X#\n%_/E X#\n%_[0 0] /P X#\n%_/E X#\n%_/End X!\n",
            n("10", "10"),
            n("10", "90"),
            n("90", "90")
        );
        let content = format!("%_u\n%_1 0 0 1 0 0 Xa\n%_0 1 1 0 1 0 0 XA\n%_{weight} w\n%_10 10 m\n%_10 90 L\n%_90 90 L\n%_90 10 L\n%_b\n%_U\n");
        let keys = format!(
            "%_{word} /Int (AIDeformOptionsKey) ,\n%_{fidelity} /Int (AIDeformFidelityKey) ,\n%_{edit} /Bool (AIDeformEditModeKey) ,\n%_{style} /Int (DeformStyle) ,\n%_0.5 /Real (DeformValue) ,\n%_1 /Bool (Rotate) ,\n%_{art_width} /Real (AIDeformArtWidthKey) ,\n%_{art_height} /Real (AIDeformArtHeightKey) ,\n"
        );
        let art = format!(
            "%_u\n{mesh}%_U\n%_/ArtDictionary :\n{keys}%_X=\n{content}%_X+\n%_ (AIDeformArtKey) ,\n%_{kind} /Int (AIDeformStyle) ,\n%_;\n%_\nu\n1 0 0 1 0 0 Xa\n12 12 m\n12 88 L\n88 88 L\nf\nU\n(Adobe Deform Plugin) 1 0 0 XP\n0 0 1 1 0 0 Xa\n0 0 m\n5 5 L\nf\n"
        );
        let data = mutate_text(&ai::editing_data(100.0, 100.0, &ai::layer("L", &art)), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&data)].concat();
        survive("hostile .ai envelope", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose warped type is damaged or hostile: any warp style and settings, on the object or
    /// on a fill, a look that reaches far away or holds type of its own, the text cut short.
    #[test]
    fn ai_warped_type_never_panics(
        style in prop::sample::select(vec![0i64, 1, 8, 15, 16, -3, i64::MAX]),
        bend in prop::sample::select(vec!["0.5", "0", "1", "-1", "2", "1e308", "-1e308", "nan"]),
        distort in prop::sample::select(vec!["0", "0.4", "-1", "1e308", "nan"]),
        reach in prop::sample::select(vec!["90", "16000", "1e7", "1e308", "-1e308", "nan"]),
        on_fill in any::<bool>(),
        look_type in any::<bool>(),
        objects in 1usize..4,
        cut in 0usize..3_000,
        edits in prop::collection::vec((0usize..3_000, prop::sample::select(vec!['0', '9', '-', ' ', '\n', '(', ')', '/', ':', ';', ',', '[', ']', '%', '_', 'X', 'u', 'U'])), 0..8),
    ) {
        let basic = |name: &str, body: &str| format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n");
        let chain = |kids: &[String]| format!("/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat());
        let fill = basic("Fill Style Filter", "/FillStyle : 0 O\n0 1 1 0 1 0 0 Xa\n0 1 0 0 0 Xy\n0 1 Xd\n/Def ;\n (FillStyle) ,\n");
        let warp = basic("Adobe Deform", &format!("{style} /Int (DeformStyle) ,\n{bend} /Real (DeformValue) ,\n{distort} /Real (DeformHoriz) ,\n{distort} /Real (DeformVert) ,\n0 /Bool (Rotate) ,\n"));
        let root = if on_fill {
            let stack = format!("/CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n{}{};\n /Part ,\n", chain(&[warp, fill]), basic("Conduit Filter", ""));
            chain(&[stack])
        } else {
            chain(&[fill, warp])
        };
        let styles = format!("%AI9_BeginArtStyles\n/KnownStyle :\n(Warped) /Name ,\n/ActiveStyle :\n{root}%AI9_EndArtStyles\n");
        let slot = if look_type { "/AI11Text :\n1 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n;\n" } else { "" };
        let object = format!(
            "u\n{slot}0 1 1 0 1 0 0 Xa\n10 10 m\n{reach} 10 L\n{reach} {reach} L\n10 90 L\nf\nU\n9 () XW\n%_/AI11Text :\n%_0 /FreeUndo ,\n%_0 /FrameIndex ,\n%_0 /StoryIndex ,\n%_;\n1 (Warped) XW\n"
        );
        let data = mutate_text(&text_editing_of(&vertical_document_text(), &(styles + &object.repeat(objects))), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&data)].concat();
        survive("hostile .ai warped type", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose freeform gradient is damaged or hostile: any counts, colors, places and turn, on
    /// an object of any size, the text cut short.
    #[test]
    fn ai_freeform_gradients_never_panic(
        counts in (0usize..4, 0usize..3, 0usize..4),
        said in (0i64..5, -1i64..4, 0i64..5),
        numbers in prop::collection::vec(prop_oneof![arb_num(), Just("1".to_string()), Just("0.5".to_string()), Just("nan".to_string())], 8),
        color in prop::sample::select(vec!["0 1 1 0 1 0 0 Xa", "0 1 1 0 (Ink) 0.5 0 Xx", "", "(Dots) p", "1 g"]),
        reach in prop::sample::select(vec!["90", "10", "1e308", "nan"]),
        turn in prop::sample::select(vec!["0.5", "nan", "1e308", "", "left"]),
        cut in 0usize..3_000,
        edits in prop::collection::vec((0usize..3_000, prop::sample::select(vec!['0', '9', '-', ' ', '\n', '(', ')', '/', ':', ';', ',', '[', ']', '%', '_', 'X', 'a'])), 0..8),
    ) {
        use vectorcraft_testkit::ai;
        let point = format!("{color}\n1 {} {} {} {}\n/ColorPoint ,\n", numbers[0], numbers[1], numbers[2], numbers[3]);
        let segment = format!("{color}\n{} 0 {} {} 0 0 {} {}\n/ColorSegment ,\n", numbers[0], numbers[4], numbers[5], numbers[6], numbers[7]);
        let curve = format!("1 {} /ColorSegments ,\n{}/ColorCurve ,\n", said.2, segment.repeat(counts.2));
        // One time in five the counts are the true ones.
        let (points, curves) = if said.0 == 4 { (counts.0 as i64, counts.1 as i64) } else { (said.0, said.1) };
        let header = format!(
            "%AI9_BeginArtStyles\n/KnownStyle :\n(Fade) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /BasicFilter :\n(Smooth Shading Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/SmoothShadingStyle : (S) {points} /ColorPoints ,\n{}\
             {curves} /ColorCurves ,\n{}0 /InterpolationType ,\n;\n (SmoothShadingStyle) ,\n; /Dict ;\n /Part ,\n;\n /Part ,\n%AI9_EndArtStyles\n",
            point.repeat(counts.0),
            curve.repeat(counts.1),
        );
        let object = format!(
            "u\n10 10 m\n{reach} 10 L\n{reach} {reach} L\nf\nU\n6 () XW\n%_10 10 m\n%_{reach} 10 L\n%_{reach} {reach} L\n%_n\n\
             %_/ArtDictionary :\n%_({turn}) /String (BBAccumRotation) ,\n%_;\n%_\n1 (Fade) XW\n"
        );
        let text = ai::editing_data(200.0, 100.0, &format!("{header}%AI5_BeginLayer\n1 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n(L) Ln\n{object}LB\n%AI5_EndLayer--\n"));
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&mutate_text(&text, cut, &edits))].concat();
        let mut broken = vec![];
        survive("hostile .ai freeform gradient", || {
            let d = vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0;
            d.walk(|n| {
                if let Some(vectorcraft_color::Paint::Gradient(g)) = n.appearance.fill().map(|f| &f.paint)
                    && let Some(f) = &g.freeform
                    && (f.points.is_empty() || f.points.iter().any(|p| !p.at.is_finite() || !(0.0..=1.0).contains(&p.spread)))
                {
                    broken.push(f.clone());
                }
            });
            Some(d)
        })?;
        prop_assert_eq!(broken, vec![], "a gradient that was read has points, at finite places, with spreads that are fractions");
    }

    /// A `.ai` whose editing data is damaged or hostile.
    #[test]
    fn ai_editing_data_never_panics(cut in 0usize..3_000, edits in prop::collection::vec((0usize..3_000, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '/', ':', ';', '[', ']', '%', 'q', 'Q', 'W', 'u', 'U', 'L', 'l', 'c', 'C', 'v', 'V', 'y', 'Y', 'k', 'x'])), 0..12), damage in prop::collection::vec((0usize..4_000, any::<u8>()), 0..4)) {
        let text = mutate_text(&editing_text(), cut, &edits);
        let mut private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        for (at, b) in damage {
            let n = private.len();
            if let Some(x) = private.get_mut(at % n) {
                *x = b;
            }
        }
        survive("mutated .ai editing data", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose gradient meshes, as the writer writes them, are damaged: the record's type,
    /// size, places, color spaces and corners on `%_` lines, its `/Mesh X!` and `/End X!`, and the
    /// mesh's transparency and name, cut short or edited.
    #[test]
    fn ai_written_meshes_never_panic(cut in 0usize..MESHES_FUZZ_CHARS, edits in prop::collection::vec((0usize..MESHES_FUZZ_CHARS, prop::sample::select(vec!['0', '1', '2', '9', '-', '.', 'e', ' ', '\n', '[', ']', '(', ')', '/', '%', '_', 'X', '!', '#', 'N', 'P', 'E'])), 0..12)) {
        let text = mutate_text(meshes_text(), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        survive("mutated .ai meshes", || Some(vectorcraft_eps::layered_ai(&private, Document::new(300.0, 200.0), vec![], false, false, 1.0).unwrap().0))?;
        survive("mutated .ai meshes, trusted", || Some(vectorcraft_eps::layered_ai(&private, Document::new(300.0, 200.0), vec![], false, true, 1.0).unwrap().0))?;
    }

    /// The active artboard that a restored `.ai` opens on, read from damaged or hostile editing data.
    #[test]
    fn ai_active_artboard_never_panics(cut in 0usize..600, edits in prop::collection::vec((0usize..600, prop::sample::select(vec!['0', '9', '-', ' ', '\n', '/', ':', ';', ',', '%', '_'])), 0..12)) {
        let board = |x: u32| format!("%_/Dictionary :\n%_{x} 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_{} 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n", x + 100);
        let text = format!(
            "%AI9_BeginDocumentData\n%_/Document :\n%_/Dictionary :\n%_/Array :\n{}{}%_; (ArtboardArray) ,\n%_1 /Int (CropAreaActive) ,\n%_; /Recorded ,\n%_;\n%AI9_EndDocumentData\n",
            board(0),
            board(150)
        );
        let private = mutate_text(&text, cut, &edits).into_bytes();
        survive("hostile CropAreaActive", || {
            let mut doc = Document::new(100.0, 100.0);
            doc.opened_artboard = vectorcraft_eps::ai_opened_artboard(&private, &doc);
            Some(doc)
        })?;
    }

    /// A `.ai` whose PDF part can't be read (#4366), its private data damaged or hostile, under
    /// any key and filter: it opens from its editing data, or with the error of its PDF part.
    #[test]
    fn ai_whose_pdf_part_cant_be_read_never_panics(
        cut in 0usize..3_000,
        edits in prop::collection::vec((0usize..3_000, prop::sample::select(vec!['0', '9', '-', ' ', '\n', '(', ')', '/', '%', 'u', 'U', 'L'])), 0..8),
        junk in prop::collection::vec(any::<u8>(), 0..64),
        key in prop::sample::select(vec!["AIPrivateData", "AIPDFPrivateData", "AIPrivateData2", "Other"]),
        filter in prop::sample::select(vec!["", "/Filter /FlateDecode", "/Filter /Bogus", "/Filter [/FlateDecode /FlateDecode]", "/DP << /Predictor 2 >>", "/Filter 7"]),
    ) {
        let text = mutate_text(&editing_text(), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text), &junk].concat();
        let bytes = refused_ai(&private, key, filter, "");
        let plain = vectorcraft_engine::cmd::fileio::LoadOptions { editing_data: false, ..Default::default() };
        let page_error = vectorcraft_engine::cmd::fileio::load_with("x.ai", &bytes, &plain).err().map(|e| e.to_string());
        prop_assert!(page_error.is_some());
        let _ = catch_quiet(|| vectorcraft_pdf::illustrator_data_without_pdf_part(&bytes, None)).expect("the private data read panicked");
        let mut opened = None;
        survive("a .ai whose PDF part can't be read", || {
            let l = vectorcraft_engine::cmd::fileio::load("x.ai", &bytes);
            opened = Some(l.as_ref().map(|l| l.editing_data).map_err(|e| e.to_string()));
            l.ok().map(|l| l.doc)
        })?;
        match opened {
            Some(Ok(editing)) => prop_assert!(editing),
            // The page's error, followed by why the editing data couldn't be read when it says.
            Some(Err(e)) => prop_assert!(page_error.as_deref().is_some_and(|p| e == p || e.starts_with(&format!("{p}; its editing data couldn't be read either ("))), "{e}"),
            None => {}
        }
    }

    /// The same file with a damaged table of objects and an object stream the reader would fail
    /// on: refused, as before.
    #[test]
    fn ai_with_a_hostile_object_stream_is_refused(damage in prop::collection::vec((0usize..200, any::<u8>()), 0..6)) {
        let private = [&b"%AI12_CompressedData"[..], &deflated(&vectorcraft_testkit::ai::sample_data())].concat();
        let mut bytes = refused_ai(&private, "AIPrivateData", "/Filter /FlateDecode", "/Type /ObjStm /N 1 /First 4 /DecodeParms << /Predictor 12 /Columns 0 >>");
        let table = bytes.windows(5).rposition(|w| w == b"xref\n").unwrap_or(0);
        for (at, b) in damage {
            let n = bytes.len() - table;
            if let Some(x) = bytes.get_mut(table + at % n) {
                *x = b;
            }
        }
        let read = catch_quiet(|| vectorcraft_pdf::illustrator_data_without_pdf_part(&bytes, None)).expect("the private data read panicked");
        prop_assert!(read.is_none());
        let opened = catch_quiet(|| vectorcraft_engine::cmd::fileio::load("x.ai", &bytes).is_ok()).expect("the open panicked");
        prop_assert!(!opened);
    }

    /// A `.ai` whose private data is cut into streams anywhere, each deflated or not and some
    /// damaged, opens or is refused without a panic, and its streams read one after the other give
    /// what joining them gives.
    #[test]
    fn ai_private_data_cut_into_streams_anywhere_never_panics(
        sizes in prop::collection::vec(1usize..400, 1..6),
        damage in prop::collection::vec((0usize..4_000, any::<u8>()), 0..4),
        deflate in any::<bool>(),
    ) {
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&editing_text())].concat();
        let mut parts: Vec<Vec<u8>> = vec![];
        let mut rest = private.as_slice();
        for size in sizes.iter().cycle() {
            if rest.is_empty() {
                break;
            }
            let (part, after) = rest.split_at((*size).min(rest.len()));
            parts.push(if deflate { deflated(part) } else { part.to_vec() });
            rest = after;
        }
        let total: usize = parts.iter().map(Vec::len).sum();
        for (at, b) in damage {
            let mut at = at % total.max(1);
            for part in &mut parts {
                if let Some(x) = part.get_mut(at) {
                    *x = b;
                    break;
                }
                at -= part.len();
            }
        }
        let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        let filter = if deflate { "/Filter /FlateDecode " } else { "" };
        let bytes = vectorcraft_testkit::ai::ai_with_parts(&parts, vectorcraft_testkit::ai::page_pdf(), "", filter);
        let read_all = |r: &mut dyn std::io::Read| {
            let mut data = vec![];
            r.read_to_end(&mut data).map(|_| data).map_err(|e| e.to_string())
        };
        let (joined, streamed) = catch_quiet(|| {
            let opened = vectorcraft_pdf::open_pdf(&bytes, None).ok();
            (opened.as_ref().and_then(|o| o.illustrator_data()), opened.as_ref().and_then(|o| o.read_illustrator_data(read_all)))
        })
        .expect("the private data read panicked");
        prop_assert_eq!(streamed, joined.map(Ok));
        survive("a .ai whose private data is cut into streams", || vectorcraft_engine::cmd::fileio::load("x.ai", &bytes).ok().map(|l| l.doc))?;
    }

    /// A `.ai` whose strokes have any width (0, which draws a hairline, negative, huge, not a number) on a
    /// path, on a gradient-filled path that `1 BB` strokes and on type in any rendering mode,
    /// damaged or hostile.
    #[test]
    fn ai_line_widths_never_panic(
        width in prop::sample::select(vec!["0", "0.0", "-0", "-1", "1e308", "1e-308", "nan", "inf", "2"]),
        render in prop::sample::select(vec!["0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "4.5", "-1", "99"]),
        cut in 0usize..2_000,
        edits in prop::collection::vec((0usize..2_000, prop::sample::select(vec!['0', '1', '-', '.', ' ', '\n', '(', ')', 'w', 'B', 'S', 'T'])), 0..8),
    ) {
        use vectorcraft_testkit::ai;
        let gradient = "%AI5_BeginGradient: (G)\n(G) 0 2 Bd\n[\n<00FF>\n0\n%_0 0 0 0 1 0 0 2 1 6 50 0 Bs\n%_0 0 0 0 0 0 1 2 1 6 50 100 Bs\nBD\n%AI5_EndGradient\n";
        let art = format!(
            "0 1 1 0 1 0 0 XA\n{width} w\n10 10 m\n90 90 L\nS\n{}Bb\n1 (G) 0 0 0 1 1 0 0 1 0 0 1 Bg\nf\n1 BB\n\
             0 To\n1 0 0 1 10 50 0 Tp\nTP\n{render} Tr\n/_Helvetica 9 Tf\n(hi) Tx\nTO\n",
            ai::rect(20.0, 20.0, 80.0, 80.0)
        );
        let data = mutate_text(&ai::editing_data(100.0, 100.0, &format!("{gradient}{}", ai::layer("L", &art))), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&data)].concat();
        survive("hostile .ai line widths", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose legacy type is set in a CJK composite font (a predefined CMap the reader
    /// carries, one it reads through another, one it can't read, a Unicode CMap, or a name that
    /// only looks like one), with any bytes in its strings.
    #[test]
    fn ai_legacy_type_in_cjk_fonts_never_panics(
        cmap in prop::sample::select(vec![
            "83pv-RKSJ-H", "90ms-RKSJ-V", "90pv-RKSJ-V", "H", "V", "EUC-H", "GBK2K-H", "CNS-EUC-V", "KSCpc-EUC-H", "KSCms-UHC-HW-V",
            "78-RKSJ-H", "GB-H", "KSC-V", "HKdlb-B5-H", "GBT-H", "UniJIS-UCS2-H", "UniGB-UTF8-V", "UniKS-UTF32-H", "UniAKR-UTF16-H",
            "Identity-H", "UniFoo-UTF8-H", "-H", "RKSJ",
        ]),
        strings in prop::collection::vec(prop::collection::vec(any::<u8>(), 0..24), 1..4),
    ) {
        use vectorcraft_testkit::ai;
        let tx: String = strings.iter().map(|s| format!("({}) Tx\n", s.iter().map(|b| format!("\\{b:03o}")).collect::<String>())).collect();
        let art = format!("0 To\n1 0 0 1 10 50 0 Tp\nTP\n0 Tr\n/_Test-W3-{cmap} 9 Tf\n{tx}(\\r) TX\nTO\n");
        let data = ai::editing_data(100.0, 100.0, &ai::layer("L", &art));
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&data)].concat();
        survive("legacy type in CJK fonts", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose pattern definition (a marked tile box, a gradient placed by `Bg`'s matrix) and
    /// pattern fill are damaged or hostile.
    #[test]
    fn ai_pattern_definitions_never_panic(
        cut in 0usize..2_000,
        edits in prop::collection::vec((0usize..2_000, prop::sample::select(vec!['0', '1', '-', '.', ' ', '\n', '(', ')', '[', ']', '%', '_', 'n', 'E', 'p', 'B'])), 0..12),
    ) {
        use vectorcraft_testkit::ai;
        let gradient = "%AI5_BeginGradient: (G)\n(G) 1 2 Bd\n[\n%_0 0 0 0 1 0 0 2 1 6 50 0 Bs\n%_0 0 0 0 0 0 1 2 1 6 50 100 Bs\nBD\n%AI5_EndGradient\n";
        let pattern = "%AI3_BeginPattern: (P)\n(P) 0 -10 10 0\n%_0 A\n%_0 Xw\n%_0 XR\n%_0 0 m\n%_10 0 L\n%_10 -10 L\n%_0 -10 L\n%_0 0 L\n%_n\n\
                       %_/ArtDictionary :\n%_1 /Bool (AIPattern_Editor_Backing_Tile_Rect) ,\n%_;\n%_\n%_2 -2 m\n%_8 -2 L\n%_8 -8 L\n%_2 -8 L\n%_Bb\n\
                       %_0.1 0.2 45 0.3 Bh\n%_1 (G) 0.1 0.2 0 1.5 3 0 0 3 0 0 1 Bg\n%_3 0 0 3 -8000 8000 Bm\n%_f\n%_0 BB\nE\n%AI3_EndPattern\n";
        let art = format!("(P) 0 0 1 1 0 0 0 0 0 [0.5 0.2 -0.2 0.5 3 -4] p\n{}f\n", ai::rect(20.0, 20.0, 80.0, 80.0));
        let data = mutate_text(&ai::editing_data(100.0, 100.0, &format!("{gradient}{pattern}{}", ai::layer("L", &art))), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&data)].concat();
        survive("hostile .ai patterns", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose gradients and patterns have names with newlines (blank before one, several,
    /// repeated, one shown like another's numbered name), used by fills and a palette, damaged or
    /// hostile.
    #[test]
    fn ai_global_names_with_newlines_never_panic(
        names in prop::collection::vec(prop::sample::select(vec!["Sky\\n1", "Sky\\n2", "Sky", "Sky 2", "\\n3", "\\n", "Sky\\n\\n1", "\\012x"]), 1..6),
        cut in 0usize..3_000,
        edits in prop::collection::vec((0usize..3_000, prop::sample::select(vec!['\\', 'n', '(', ')', ' ', '\n', 'B', 'p', 'E', '%'])), 0..10),
    ) {
        use vectorcraft_testkit::ai;
        let mut setup = String::new();
        let mut art = String::new();
        let mut cells = String::new();
        for name in &names {
            setup.push_str(&format!(
                "%AI5_BeginGradient: ({name})\n({name}) 0 2 Bd\n[\n%_1 0 50 0 Bs\n%_0 0 50 100 Bs\nBD\n%AI5_EndGradient\n\
                 %AI3_BeginPattern: ({name})\n({name}) 0 0 6 6\n%_0 A\n%_0 0 m\n%_0 6 L\n%_6 6 L\n%_6 0 L\n%_0 0 0 1 k\n%_f\nE\n%AI3_EndPattern\n"
            ));
            art.push_str(&format!("Bb\n1 ({name}) 0 0 0 50 1 0 0 1 0 0 Bg\n{}f\n0 BB\n", ai::rect(10.0, 10.0, 40.0, 40.0)));
            art.push_str(&format!("({name}) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}f\n", ai::rect(50.0, 50.0, 90.0, 90.0)));
            cells.push_str(&format!("Bb\n2 ({name}) 0 0 0 1 1 0 0 1 0 0 1 Bg\n0 BB\nPc\n({name}) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\nPc\n"));
        }
        setup.push_str(&format!("%AI5_BeginPalette\n0 0 Pb\n{cells}PB\n%AI5_EndPalette\n"));
        let data = mutate_text(&ai::editing_data(100.0, 100.0, &format!("{setup}{}", ai::layer("L", &art))), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&data)].concat();
        survive("hostile .ai global names", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose images (binary samples with an alpha channel, the operators that end a raster,
    /// then a name and an opacity mask) and placed file (an empty relative folder, a preview) are
    /// damaged or hostile, bytes of the samples included.
    #[test]
    fn ai_images_and_placed_files_never_panic(
        cut in 0usize..3_000,
        edits in prop::collection::vec((0usize..3_000, prop::sample::select(vec![b'0', b'1', b'9', b' ', b'\r', b'\n', b'(', b')', b'[', b']', b'%', b'_', b'N', b'X', b'~', 0u8, 255u8])), 0..12),
    ) {
        use vectorcraft_testkit::ai;
        let raster = "%AI5_File:\n%AI5_BeginRaster\n() 1 XG\n/DeviceRGB XN\n[10 0 0 10 20 -30] 2 1 0 Xh\n[10 0 0 10 20 -30] 0 0 2 1 2 1 8 3 1 17 1 0 4 4 0 0\n%%BeginData: 10\nXI\n@@%%EndData\nXH\n\
                      %AI17_Begin_Content_if_version_gt:24 17\n72 72 Xr\n%AI17_End_Versioned_Content\n%AI5_EndRaster\nN\n\
                      %_/ArtDictionary :\n%_/Mask :\n%_X=\n%_0 g\n%_0 0 m\n%_5 0 l\n%_5 -5 l\n%_f\n%_X+\n%_ (Art) ,\n%_; (AI9_Mask) ,\n%_/XMLUID : (Photo) ; (AI10_ArtUID) ,\n%_;\n%_\n";
        let place = "%AI5_BeginPlace\n%%FileType: 1\n[1 0 0 -1 -8000 8000] 8000 8000 8002 8001 4 4 0\n(/tmp/p.png)`\n%%IncludeFile:/tmp/p.png\n\
                     %AI17_Begin_Content_if_version_gt:24 12\n%AI28_BeginPlacedRelativePath\n()\n%AI28_EndPlacedRelativePath\n%AI17_Alternate_Content\n%AI17_End_Versioned_Content\n\
                     %AI17_Begin_Content_if_version_gt:24 5\n%AI26_BeginPlacedObjectPreview\n2 1 8 32 17 @@\n%AI26_EndPlacedObjectPreview\n%AI17_End_Versioned_Content\n~\n%AI5_EndPlace\n\
                     %_/ArtDictionary :\n%_2 /Int (AI11 PlacedPDFPageIndex) ,\n%_4 /Int (AI11 PlacedPDFCropTo) ,\n%_;\n%_\n";
        let text = ai::editing_data(100.0, 100.0, &ai::layer("L", &format!("{raster}{place}")));
        let samples: &[u8] = &[255, 0, 0, 0, 0, 255, 128, 0];
        let preview: &[u8] = &[255, 255, 0, 0, 0, 0, 0, 0];
        let mut data = Vec::new();
        for (i, part) in text.split("@@").enumerate() {
            if i > 0 {
                data.extend_from_slice(if i == 1 { samples } else { preview });
            }
            data.extend_from_slice(part.as_bytes());
        }
        for &(i, b) in &edits {
            let n = data.len();
            if n > 0 {
                data[i % n] = b;
            }
        }
        data.truncate(cut.min(data.len()));
        let private = [b"%AI24_ZStandard_Data".as_slice(), &ruzstd::encoding::compress_to_vec(data.as_slice(), ruzstd::encoding::CompressionLevel::Fastest)].concat();
        survive("hostile .ai images and placed files", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose placed EPS files have their bytes included between `%%BeginDocument:` and
    /// `%%EndDocument` (one on `%_` lines, one with a nested document and counted data in it),
    /// damaged, opened and drawn: their bytes are read as an EPS file when drawn.
    #[test]
    fn ai_placed_eps_files_with_included_bytes_never_panic(
        cut in 0usize..4_000,
        edits in prop::collection::vec((0usize..4_000, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '[', ']', '%', '_', '`', '~', 'E', 'D'])), 0..12),
    ) {
        use vectorcraft_testkit::ai;
        let eps = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 60 40\n%%EndComments\n0 0 1 setrgbcolor\n0 0 60 40 rectfill\n%%EOF\n";
        let nested = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 9 9\n%%BeginDocument: c.eps\nnewpath\n%%EndDocument\n%%BeginData: 14 Binary Bytes\n%%EndDocument\n%%EOF\n";
        let place = |path: &str, matrix: &str, doc: &str| {
            format!(
                "%AI5_BeginPlace\n%%FileType: 0\n{matrix} 0 0 60 40 4 4 0\n({path})`\n%%BeginDocument: {path}\n{doc}\n%%EndDocument\n\
                 %AI17_Begin_Content_if_version_gt:24 12\n%AI28_BeginPlacedRelativePath\n(src/)\n%AI28_EndPlacedRelativePath\n%AI17_Alternate_Content\n%AI17_End_Versioned_Content\n~\n%AI5_EndPlace\n"
            )
        };
        let hidden: String = place("/tmp/b.eps", "[1 0 0 1 20 20]", eps).lines().map(|l| format!("%_{l}\n")).collect();
        let body = format!("{}{hidden}{}", place("/tmp/a.eps", "[1 0 0 1 20 20]", eps), place("/tmp/c.eps", "[1 0 0 1 0 0]", nested));
        let fixture = ai::editing_data(200.0, 100.0, &ai::layer("L", &body));
        // A session reads placed documents' files when they are drawn.
        let _ = vectorcraft_engine::Session::new();
        let whole = vectorcraft_engine::cmd::fileio::load("x.ai", &ai::ai(fixture.as_bytes(), "0 0 1 rg 20 20 60 40 re f"));
        let mut placed = 0;
        whole.iter().for_each(|l| l.doc.visit_placed(|_, _| placed += 1));
        prop_assert!(placed == 3 && fixture.len() < 4_000, "{placed} placed documents, {} bytes: {:?}", fixture.len(), whole.map(|l| l.warnings));
        let text = mutate_text(&fixture, cut, &edits);
        let file = ai::ai(text.as_bytes(), "0 0 1 rg 20 20 60 40 re f");
        survive("hostile .ai placed EPS files with included bytes", || vectorcraft_engine::cmd::fileio::load("x.ai", &file).ok().map(|l| l.doc))?;
    }

    /// A `.ai` whose type (point type turned, vertical type, area type, threaded area type and type
    /// on a path, their stubs with the frames' paths, and the text document they name, as the `.ai`
    /// writer writes them) is damaged: read from its editing data alone and beside a page.
    #[test]
    fn ai_text_documents_never_panic(
        cut in 0usize..30_000,
        edits in prop::collection::vec((0usize..30_000, prop::sample::select(vec!['0', '1', '9', ' ', '\n', '(', ')', '[', ']', '<', '>', '/', '%', '_', 'n', 'f', 'z', '~'])), 0..16),
    ) {
        use vectorcraft_doc::{CharStyle, Node, NodeKind, TextKind, TextObject};
        use craft_geom::{Affine, Point, Rect, shapes};
        let mut doc = Document::new(200.0, 100.0);
        let layer = doc.layers[0].id;
        let mut point = TextObject::point(Point::new(10.0, 30.0), "Turned\ntype", CharStyle::default());
        point.xf *= Affine::rotate(0.4);
        let mut area = TextObject::point(Point::ZERO, "Area type", CharStyle::default());
        area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 40.0, 90.0, 90.0)) };
        area.xf = Affine::IDENTITY;
        let mut on_path = TextObject::point(Point::ZERO, "On a path", CharStyle::default());
        on_path.kind = TextKind::OnPath { path: shapes::ellipse(Rect::new(100.0, 20.0, 180.0, 80.0)), start: 0.25, end: None };
        on_path.xf = Affine::IDENTITY;
        let mut down = TextObject::point(Point::new(190.0, 10.0), "Down", CharStyle::default());
        down.vertical = true;
        let mut down_area = area.clone();
        down_area.vertical = true;
        down_area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(150.0, 40.0, 180.0, 90.0)) };
        let mut first = area.clone();
        first.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(20.0, 5.0, 50.0, 35.0)) };
        first.runs = vec![vectorcraft_doc::TextRun::new("A story through two frames", CharStyle::default())];
        let mut second = first.clone();
        second.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(60.0, 5.0, 90.0, 35.0)) };
        second.runs = vec![vectorcraft_doc::TextRun::new("", CharStyle::default())];
        for t in [point, area, on_path, down, down_area] {
            let n = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
            doc.insert(Some(layer), usize::MAX, n).unwrap();
        }
        let (first, second) = (Node::new(doc.alloc_id(), NodeKind::Text(Box::new(first))), Node::new(doc.alloc_id(), NodeKind::Text(Box::new(second))));
        doc.text_threads.push(vec![first.id, second.id]);
        doc.insert(Some(layer), usize::MAX, first).unwrap();
        doc.insert(Some(layer), usize::MAX, second).unwrap();
        let program = vectorcraft_eps::export_ai_editing(&doc, &vectorcraft_eps::AiEditingOptions::default()).unwrap().program;
        let written = String::from_utf8_lossy(&program);
        prop_assert_eq!(written.matches("/AI11Text :").count(), 7, "every text object is written as text");
        let text = mutate_text(&written, cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        survive("hostile .ai type", || vectorcraft_eps::ai_alone(&private).ok().map(|r| r.0))?;
        survive("hostile .ai type beside a page", || Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose perspective grid, or the plane its art is on, is damaged or hostile. A grid that
    /// opens is one the app can draw.
    #[test]
    fn ai_perspective_grid_never_panics(
        kind in prop::sample::select(vec!["1", "2", "3", "0", "1e308", "nan"]),
        key in prop::sample::select(vec!["StationPoint", "LeftVanishingPoint", "RightVanishingPoint", "LeftPlaneBottomPoint", "LeftPlaneTopPoint", "LeftPlaneCellExtent", "FloorVanishingPoint"]),
        (x, y) in (prop::sample::select(vec![-1e308, -1e6, 0.0, 30.0, 80.0, 100.0, 1e6, 1e308]), prop::sample::select(vec![-1e308, -1e6, 0.0, 30.0, 80.0, 180.0, 1e6, 1e308])),
        (length, value) in (prop::sample::select(vec!["LeftFaceAngle", "HorizonHeight", "CellSize", "CellCount", "FloorOffset", "LeftOpacity"]), prop::sample::select(vec!["0", "-1", "1e-300", "45", "1e6", "1e308", "-1e308", "nan"])),
        moved in prop::sample::select(vec![0.0, 50.0, -50.0, 1e7, 1e308, -1e308]),
        cut in 0usize..4_000,
        edits in prop::collection::vec((0usize..4_000, prop::sample::select(vec!['0', '9', '-', ' ', '\n', '(', ')', '/', ':', ';', ',', '%', '_', 'u', 'U'])), 0..8),
    ) {
        use vectorcraft_testkit::ai;
        use vectorcraft_tools::distort::perspective::PerspectiveGrid;
        let mut grid = ai::two_point_grid();
        grid.retain(|(k, _)| *k != "Type" && *k != key && *k != length);
        grid.extend([("Type", format!("{kind} /Int")), (key, ai::grid_point(x, y)), (length, format!("{value} /Real"))]);
        let square = format!("0 g\n{}f\n", ai::rect(20.0, 20.0, 40.0, 40.0));
        let art: String = (0..3).map(|plane| format!("u\n{square}{}U\n", ai::on_plane(plane, moved))).collect();
        let text = mutate_text(&ai::perspective_file(&grid, &art), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        let mut invalid = None;
        survive("hostile .ai perspective grid", || {
            let doc = vectorcraft_eps::ai_alone(&private).ok().map(|r| r.0);
            invalid = doc.as_ref().and_then(PerspectiveGrid::from_doc).and_then(|g| g.validate().err());
            doc
        })?;
        prop_assert!(invalid.is_none(), "{invalid:?}");
    }

    /// A `.ai` whose variable library is damaged or hostile: the library is counted for the warning
    /// whether the layers are read or not (an inserted `Z` can make an operator the reader doesn't
    /// handle, and then the layers aren't read).
    #[test]
    fn ai_variable_library_never_panics(cut in 0usize..12_000, edits in prop::collection::vec((0usize..12_000, prop::sample::select(vec!['0', '9', ' ', '\n', '(', ')', '/', ':', ';', ',', '%', '_', 'Z'])), 0..12)) {
        use vectorcraft_testkit::ai;
        let library = ai::variable_library(&["Name", "Number"], &["One", "Two"]);
        let data = ai::editing_data(100.0, 100.0, &format!("{library}{}", ai::layer("L", "0 g\n10 10 m\n20 20 L\nS\n")));
        let text = mutate_text(&data, cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        survive("mutated .ai variable library", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose variable library holds values of every kind, values of the wrong type, elements
    /// nested deep, and more variables and data sets than are read, then is damaged: its layers are
    /// read, or it comes in as its PDF part (an unknown operator), with or without layers.
    #[test]
    fn ai_variable_library_values_never_panic(
        cut in 0usize..40_000,
        edits in prop::collection::vec((0usize..40_000, prop::sample::select(vec!['0', '1', '2', '3', '9', ' ', '\n', '(', ')', '\\', '/', ':', ';', ',', '%', '_', 'Z'])), 0..16),
        locked in prop::sample::select(vec!["none", "variableAndTypes", "", "other"]),
        extra_variables in 0usize..300,
        extra_rows in 0usize..1_100,
        depth in 0usize..300,
        bad in prop::sample::select(vec![0u8, 1, 2, 3, 4]),
        layers in prop::sample::select(vec![0u8, 1, 2]),
    ) {
        use vectorcraft_testkit::ai::{self, XmlValue};
        let mut nested = ai::xml_text(XmlValue::Str("deep"));
        for _ in 0..depth {
            nested = ai::xml_element("p", &[], &[nested]);
        }
        // A value of the wrong type, a second value, a value for no variable, wrong-typed children.
        let wrong = match bad {
            0 => ai::xml_element("v_visible", &[], &[ai::xml_text(XmlValue::Str("true"))]),
            1 => ai::xml_element("v_text", &[], &[ai::xml_text(XmlValue::Bool(true))]),
            2 => ai::xml_element("v_nope", &[], &[ai::xml_text(XmlValue::Raw("5 /Int"))]),
            3 => ai::xml_element("v_graph", &[], &[ai::xml_text(XmlValue::Str("a,b\n1,2"))]),
            _ => ai::xml_element("v_file", &[], &[]).replacen("%_/Array :", "%_/Dictionary :", 1),
        };
        let mut library = ai::sample_variable_sets(locked, &[ai::xml_element("v_text", &[], &[nested]), wrong]);
        if extra_variables + extra_rows > 0 {
            let declared: Vec<String> = (0..extra_variables).map(|i| ai::xml_element("variable", &[("varName", &format!("x{i}")), ("trait", "textcontent")], &[])).collect();
            let rows: Vec<String> = (0..extra_rows).map(|i| ai::xml_element("v:sampleDataSet", &[("dataSetName", &format!("r{}", i % 900))], &[])).collect();
            let set = ai::xml_element("variableSet", &[], &[ai::xml_element("variables", &[], &declared), ai::xml_element("v:sampleDataSets", &[], &rows)]);
            library = ai::xml_element("variableSets", &[], &[set]);
        }
        let art = match layers {
            0 => ai::layer("L", "0 g\n10 10 m\n20 20 L\nS\n"),
            1 => ai::layer("L", "1 Zz\n"),
            _ => String::new(),
        };
        let data = ai::editing_data(100.0, 100.0, &format!("{}{art}", ai::variable_library_data(&library)));
        let text = mutate_text(&data, cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        survive("hostile .ai variable library values", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose variable library holds a graph value of rows of any length, with cells that are
    /// labels, numbers, blanks or neither, then is damaged and, half the time, cut short.
    #[test]
    fn ai_graph_values_never_panic(
        cut in prop::option::of(0usize..60_000),
        edits in prop::collection::vec((0usize..60_000, prop::sample::select(vec!['0', '1', '9', ' ', '\n', '(', ')', '\\', '/', ':', ';', ',', '%', '_', 'Z'])), 0..4),
        header in prop::collection::vec(prop::sample::select(vec!["", "Sales", "a \"b\",\n", "2025"]), 0..6),
        cells in prop::collection::vec(prop::collection::vec(prop::sample::select(vec!["", "1", "-2.5e300", "nan", "a \"b\",\n", " 7 "]), 0..6), 0..6),
    ) {
        use vectorcraft_testkit::ai;
        let rows: Vec<&[&str]> = cells.iter().map(Vec::as_slice).collect();
        let library = ai::sample_variable_sets("none", &[ai::xml_element("v_graph", &[], &[ai::graph_data(&header, &rows)])]);
        let data = ai::editing_data(100.0, 100.0, &format!("{}{}", ai::variable_library_data(&library), ai::layer("L", "0 g\n10 10 m\n20 20 L\nS\n")));
        let text = mutate_text(&data, cut.unwrap_or(usize::MAX), &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        survive("hostile .ai graph value", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose variable library binds objects by XML ids that repeat, name nothing, are empty
    /// or are shared by several objects (a group and its path), with traits of every kind, then is
    /// damaged: every object bound is one of the opened document's.
    #[test]
    fn ai_variable_bindings_never_panic(
        cut in 0usize..20_000,
        edits in prop::collection::vec((0usize..20_000, prop::sample::select(vec!['0', '1', ' ', '\n', '(', ')', '/', ':', ';', ',', '%', '_', 'Z', 'u', 'U'])), 0..12),
        refs in prop::collection::vec((0usize..5, 0usize..5), 0..40),
        art in prop::collection::vec(0usize..5, 0..12),
    ) {
        use vectorcraft_testkit::ai::{self, XmlValue};
        let names = ["a", "b", "a_x5F_1", "", "missing"];
        let traits = ["textcontent", "visibility", "fileref", "graphdata", "other"];
        let declared: Vec<String> = refs
            .iter()
            .map(|&(t, n)| {
                let uid = format!("/XMLUIDREF : ({}) ;", names[n]);
                let attributes = [("trait", XmlValue::Str(traits[t])), ("varName", XmlValue::Unicode(traits[t])), ("docRef", XmlValue::Raw(&uid))];
                ai::xml_node(1, "variable", XmlValue::Str(""), &attributes, &[])
            })
            .collect();
        let set = ai::xml_element("variableSet", &[], &[ai::xml_element("variables", &[], &declared)]);
        let library = ai::variable_library_data(&ai::xml_element("variableSets", &[], &[set]));
        let art: String = art.iter().map(|&n| format!("u\n0 g\n10 10 m\n20 20 L\nS\n{}U\n{}", ai::named(names[n]), ai::named(names[(n + 1) % 5]))).collect();
        let data = ai::editing_data(100.0, 100.0, &format!("{library}{}", ai::layer("L", &art)));
        let text = mutate_text(&data, cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        let mut bound = true;
        survive("hostile .ai variable bindings", || {
            let d = vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap().0;
            bound = d.variables.bindings.keys().all(|id| d.node(*id).is_some());
            Some(d)
        })?;
        prop_assert!(bound, "a binding names an object the document doesn't have");
    }

    /// A `.ai` whose Objects on Path record and group are damaged or hostile.
    #[test]
    fn ai_objects_on_path_never_panics(cut in 0usize..4_000, edits in prop::collection::vec((0usize..4_000, prop::sample::select(vec!['0', '1', '9', '-', '.', 'e', ' ', '\n', '(', ')', '/', ':', ';', ',', '%', '_', 'u', 'U'])), 0..12)) {
        let text = mutate_text(&on_path_data(&ON_PATH_IDS, &ON_PATH_IDS, 4, "4", "0.5", "", ["0", "1", "2"], true, 0), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        // Trusted, so that the layers read are built whatever the empty page shows.
        survive("mutated .ai Objects on Path", || Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap().0))?;
    }

    /// Style lists (`%AI9_BeginArtStyleList`) of any entries, repeated, empty, malformed or not
    /// defined, with or without their end, and objects whose `XW` has any code and any style name.
    #[test]
    fn ai_style_lists_and_style_links_never_panic(
        listed in prop::collection::vec(prop_oneof![
            prop::sample::select(vec!["(A)", "(B)", "()", "(Caf\\303\\251)", "(A(B))", "(x\\)", "(", ")", "<41>", "/A", "1"]).prop_map(str::to_string),
            "[ -~]{0,12}",
        ], 0..12),
        ended in any::<bool>(),
        objects in prop::collection::vec((prop_oneof![arb_num(), prop::sample::select(vec!["1".to_string(), "6".into(), "9".into()])], prop::sample::select(vec!["A", "B", "", "Caf\u{e9}", "Missing"]), any::<bool>()), 0..6),
        unit in prop::sample::select(vec![1.0, 2.0, 0.0, -1.0, f64::NAN, f64::INFINITY]),
    ) {
        use vectorcraft_testkit::ai;
        let style = |name: &str| {
            format!(
                "/KnownStyle :\n({name}) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
                 /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/FillStyle : 0 O\n0 0 0 0 1 0 0 Xa\n0 1 Xd\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n\
                 /BasicFilter :\n(Adobe Drop Shadow) 1 0 /Filter ,\n1 /Visible ,\n; /Part ,\n;\n"
            )
        };
        let end = if ended { "%AI9_EndArtStyleList\n" } else { "" };
        let header = format!(
            "%AI9_BeginArtStyles\n{}{}{}%AI9_EndArtStyles\n%AI9_BeginArtStyleList\n{}\n{end}",
            style("A"),
            style("B"),
            style("Caf\u{e9}"),
            listed.join("\n")
        );
        let art: String = objects
            .iter()
            .map(|(code, name, group)| {
                let object = if *group { "%_0 Ae\n%_u\n%_0 0 m\n%_0 9 L\n%_9 9 L\n%_f\n%_U\n" } else { "%_0 0 m\n%_0 9 L\n%_9 9 L\n%_f\n" };
                format!("0 Ae\nu\n0 0 m\n0 9 L\n9 9 L\nf\nU\n{object}{code} ({name}) XW\n")
            })
            .collect();
        let data = ai::editing_data(200.0, 100.0, &format!("{header}%AI5_BeginLayer\n1 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n(L) Ln\n{art}LB\n%AI5_EndLayer--\n"));
        survive("style lists and links", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        let eps = ai::eps(data.as_bytes(), ai::page_ps());
        survive("style lists and links in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
        // A graphic style library: the styles and their list, no layers.
        let library = ai::editing_data(200.0, 100.0, &header);
        survive("style library", || Some(vectorcraft_eps::layered_ai(library.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, unit).unwrap().0))?;
        let eps = ai::eps(library.as_bytes(), ai::page_ps());
        survive("style library in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
    }

    /// Graphic style libraries whose styles are one paint (`/SimpleStyle`): any paint operators in
    /// any order, with any operands or none, `Xd` missing or repeated, and the paint left open. The
    /// library is also loaded in the Graphic Style Libraries panel and its styles applied to artwork.
    #[test]
    fn ai_style_libraries_of_one_paint_styles_never_panic(
        // Each operator, and whether it is a paint operator rather than any text.
        ops in prop::collection::vec(prop_oneof![
            prop::sample::select(vec![
                "0 R", "0 O", "0 1 1 0 K", "1 0 0 0 k", "0 0 0 0 1 0 0 Xa", "0 0 0 0 1 0 0 XA", "0.5 G", "0 g", "K", "Xa",
                "0 J 0 j 2 w 10 M []0 d", "-1 w", "1e400 w", "0 M", "[3 -1]0 d", "[]0 d",
                "1 0 Xd", "0 1 Xd", "1 1 Xd", "0 0 Xd", "1 Xd", "Xd", "0 1 0 0 0 Xy", "1 0.5 1 1 0 Xy", "Xy",
                "0 Bb", "1 Bb", "2 (Sky) 0 0 0 100 1 0 0 1 0 0 Bg", "2 (Sky) 0 0 1e400 100 1 0 0 1 0 0 Bg", "2 (Dusk) 0 0 0 100 1 0 0 1 0 0 Bg",
                "0 BB", "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p",
                "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] P", "0 XR",
            ]).prop_map(|op| (op.to_string(), true)),
            "[ -~]{0,12}".prop_map(|text| (text, false)),
        ], 0..12),
        closed in any::<bool>(),
    ) {
        use vectorcraft_testkit::ai;
        let close = if closed { "/Paint ;\n/Def ;\n" } else { "" };
        // C, a red 2 pt stroke, comes first, so that it reads whatever A holds. The file defines the
        // gradient Sky, which a gradient paint of A may name.
        let header = format!(
            "%AI5_BeginGradient: (Sky)\n(Sky) 0 2 Bd\n[\n%_0 0 0 0 0 1 0 2 1 6 50 0 Bs\n%_0 0 0 0 1 1 1 2 1 6 50 100 Bs\nBD\n%AI5_EndGradient\n\
             %AI9_BeginArtStyles\n/KnownStyle :\n(C) /Name ,\n/SimpleStyle :\n0 R\n0 1 1 0 K\n2 w\n1 0 Xd\n/Paint ;\n/Def ;\n\
             /KnownStyle :\n(A) /Name ,\n/SimpleStyle :\n{}\n{close}/KnownStyle :\n(B) /Name ,\n/SimpleStyle :\n1 0 Xd\n/Paint ;\n/Def ;\n\
             %AI9_EndArtStyles\n%AI9_BeginArtStyleList\n(A)\n(B)\n(C)\n%AI9_EndArtStyleList\n",
            ops.iter().map(|(op, _)| op.as_str()).collect::<Vec<_>>().join("\n")
        );
        let library = ai::editing_data(200.0, 100.0, &header);
        survive("one-paint style library", || Some(vectorcraft_eps::layered_ai(library.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        let file = ai::ai(library.as_bytes(), ai::page_pdf());
        // How many objects C's look reached, what applying it answered, and whether that look is
        // C's red 2 pt stroke with no fill.
        let (mut styled, mut applied, mut red_stroke) = (0, Value::Null, false);
        let expects_pattern = ops.iter().any(|(op, paint)| *paint && (op.ends_with(" p") || op.ends_with(" P")));
        let mut rejected_incomplete_pattern = false;
        let mut load_error = None;
        survive("one-paint styles applied", || {
            let mut s = rich_session();
            let p = json!({"dataBase64": vectorcraft_format::base64_encode(&file), "name": "fuzz.ai"});
            let before = s.doc().ok()?.doc.clone();
            let library = match no_panic(s.execute("graphicStyle.loadLibrary", &p)) {
                Ok(loaded) => loaded["library"].clone(),
                Err(error) => {
                    rejected_incomplete_pattern = expects_pattern
                        && matches!(&error, vectorcraft_engine::EngineError::BadParams { cmd, msg }
                            if cmd == "graphicStyle.loadLibrary" && msg.contains("`A`") && vectorcraft_eps::is_graphic_style_tile_loss(msg))
                        && std::sync::Arc::ptr_eq(&before, &s.doc().ok()?.doc);
                    load_error = Some(error);
                    return None;
                }
            };
            no_panic(s.execute("select.all", &json!({}))).ok()?;
            // Every style is added and the first one, A when it reads, applied; then C is applied.
            let _ = no_panic(s.execute("graphicStyle.addFromLibrary", &json!({"library": library, "apply": true})));
            applied = no_panic(s.execute("graphicStyle.addFromLibrary", &json!({"library": library, "names": ["C"], "apply": true}))).ok()?;
            let d = (*s.doc().ok()?.doc).clone();
            if let Some(look) = applied["applied"].as_str().and_then(|name| d.graphic_style(name)).map(|g| &g.appearance) {
                let strokes = look.items.iter().filter(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(_))).count();
                red_stroke = look.fill().is_none()
                    && strokes == 1
                    && look.stroke().is_some_and(|s| (s.paint.color(), s.width) == (Some(vectorcraft_color::Color::cmyk(0.0, 1.0, 1.0, 0.0)), 2.0));
                d.walk(|n| styled += usize::from(n.appearance == *look));
            }
            Some(d)
        })?;
        // Unreadable patterns must be reported when loading a library. Other paint-only libraries
        // must still apply C. Arbitrary text may leave a string or comment open over the style list.
        if ops.iter().all(|(_, paint)| *paint) && !rejected_incomplete_pattern {
            prop_assert!(applied["applied"].is_string() && red_stroke && styled > 0, "the stroke style wasn't applied: {applied}; load error: {load_error:?}");
        }
    }

    /// Objects on Path records of any shape: ids in any order, repeated or missing, any number of
    /// objects, pivots and angles out of range or not finite, spacings, order tags that disagree,
    /// groups nested or cut short, and versioned content left open.
    #[test]
    fn ai_objects_on_path_records_never_panic(
        listed in prop::collection::vec(prop::sample::select(ON_PATH_IDS.to_vec()), 0..7),
        drawn in prop::collection::vec(prop::sample::select(ON_PATH_IDS.to_vec()), 0..7),
        members in 0usize..7,
        pivot in prop::sample::select(vec!["0", "4", "8", "9", "-1", "2.5", "1e400"]),
        rotation in prop::sample::select(vec!["0", "0.5235987755982988", "-3.2", "1e400", "-1e400", "1e300"]),
        spacing in prop::sample::select(vec!["", "%_56.5 /Real (Spacing) ,\n", "%_0 /Bool (IsEquiSpaced) ,\n", "%_1 /Bool (Flip) ,\n"]),
        tags in prop::array::uniform3(prop::sample::select(vec!["0", "1", "2", "-1", "7", "(x)", "1e400"])),
        versioned in any::<bool>(),
        nest in 0usize..3,
        cut in 0usize..2_000,
    ) {
        let data = on_path_data(&listed, &drawn, members, pivot, rotation, spacing, tags, versioned, nest);
        let cut_at = data.len().saturating_sub(cut);
        let cut_at = (0..=cut_at).rev().find(|i| data.is_char_boundary(*i)).unwrap_or(0);
        for data in [data.as_str(), &data[..cut_at]] {
            let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(data)].concat();
            survive("hostile Objects on Path", || Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap().0))?;
        }
    }

    /// A `.ai` whose Art brushed path is damaged or hostile: the brush's object and art, the style's
    /// entries and the path, cut short or edited, read and drawn.
    #[test]
    fn ai_art_brushed_paths_never_panic(cut in 0usize..1_600, edits in prop::collection::vec((0usize..1_600, prop::sample::select(vec!['0', '9', '-', '.', 'e', ' ', '\n', '(', ')', '/', ':', ';', ',', '%', 'u', 'U', 'A', 'Z'])), 0..12)) {
        let text = mutate_text(&art_brushed_text(), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        survive("mutated .ai Art brushed path", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
    }

    /// [`styled_definitions_text`] (objects with an art style in a pattern's art and in a brush's
    /// art), damaged or hostile.
    #[test]
    fn ai_styled_definitions_never_panic(cut in 0usize..2_400, edits in prop::collection::vec((0usize..2_400, prop::sample::select(vec!['0', '1', '-', '.', ' ', '\n', '(', ')', '/', ':', ';', ',', '%', '_', 'u', 'U', 'X', 'W', 'E'])), 0..12)) {
        let text = mutate_text(&styled_definitions_text(), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        survive("mutated .ai styled definitions", || {
            let d = vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0;
            let _ = vectorcraft_brush::library(&d);
            Some(d)
        })?;
    }

    /// Brush objects of every kind with any parameters, the brush manager's order with any names,
    /// and brush art sections nested or cut short, their art alone or in a group after a frame of
    /// any corners, painted or not, open or closed, the group ended or not: read with the layers,
    /// or as a library without them, the brushes kept within their ranges.
    #[test]
    fn ai_brushes_never_panic(
        kind in 0usize..7,
        params in prop::collection::vec(prop_oneof![arb_num(), Just("/".to_string()), Just(" / ".to_string()), Just("nan".to_string()), Just("inf".to_string()), "[A-Za-z ]{0,6}"], 0..40),
        order in "[ -~]{0,80}",
        nest in 0usize..6,
        cut in any::<bool>(),
        layers in any::<bool>(),
        frame in prop::option::of((prop::collection::vec(prop_oneof![arb_num(), Just("0".to_string()), Just("4".to_string())], 4), prop::sample::select(vec!["n", "N", "f", "S"]), any::<bool>())),
    ) {
        use vectorcraft_testkit::ai;
        let kinds = ["Adobe Calligraphic Brush Tool", "Adobe Scatter Brush Tool", "Adobe ArtOnPath Brush Tool", "Adobe PatternOnPath Brush Tool", "Adobe dBrush Brush Tool", "Adobe Brush Manager Order", "Other"];
        let object = |k: &str, name: &str, p: &str| {
            let chars: Vec<char> = p.chars().collect();
            let lines: String = chars.chunks(12).map(|c| format!("({}) -\n", c.iter().collect::<String>())).collect();
            format!("%AI8_BeginPluginObject\n({k})\n({name})\n{lines}() .\n%AI8_EndPluginObject\n")
        };
        let p = params.join(" ");
        let mut art = String::new();
        for _ in 0..nest {
            art.push_str("%AI8_BeginBrushPattern\n(A)\n");
        }
        match &frame {
            Some((c, op, ended)) => {
                let (x0, y0, x1, y1) = (&c[0], &c[1], &c[2], &c[3]);
                let end = if *ended { "U\n" } else { "" };
                art.push_str(&format!("u\n{x0} {y0} m\n{x1} {y0} L\n{x1} {y1} L\n{x0} {y1} L\n{x0} {y0} L\n{op}\n0 g\n0 0 m\n4 0 L\n4 4 L\nf\n{end}"));
            }
            None => art.push_str("0 g\n0 0 m\n4 0 L\n4 4 L\nf\n"),
        }
        for _ in 0..nest.saturating_sub(usize::from(cut)) {
            art.push_str("%AI8_EndBrushPattern\n");
        }
        let records = format!("{art}{}{}", object(kinds[kind], "B", &p), object(kinds[5], kinds[5], &order.replace(['(', ')', '\\'], "")));
        let body = if layers { format!("{records}{}", ai::layer("L", "0 g\n10 10 m\n20 20 L\nS\n")) } else { records };
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&ai::editing_data(100.0, 100.0, &body))].concat();
        survive("hostile .ai brushes", || {
            let d = vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, false, 1.0).unwrap().0;
            let _ = vectorcraft_brush::library(&d);
            Some(d)
        })?;
    }

    /// A `.ai` whose symbols are damaged or hostile: their definitions, the symbol list and the
    /// instances (on the page and in a symbol's art), cut short or edited.
    #[test]
    fn ai_symbols_never_panic(cut in 0usize..2_000, edits in prop::collection::vec((0usize..2_000, prop::sample::select(vec!['0', '9', '-', '.', 'e', ' ', '\n', '(', ')', '/', ':', ';', ',', '%', 'u', 'U', 'A', 'Z'])), 0..12)) {
        let text = mutate_text(&symbols_text(), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        survive("mutated .ai symbols", || Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        survive("mutated .ai symbols, trusted", || Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap().0))?;
        // The same symbols as files of versions 10 to 13 place them, by a `TransformMatrix`.
        let older = mutate_text(&older_symbols_text(), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&older)].concat();
        survive("mutated older .ai symbols", || Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        // A symbol library: the same symbols and list, no layers.
        let library = mutate_text(&symbol_library_text(), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&library)].concat();
        survive("mutated .ai symbol library", || Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        let eps = vectorcraft_testkit::ai::eps(library.as_bytes(), vectorcraft_testkit::ai::page_ps());
        survive("mutated symbol library in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
    }

    /// A `.ai` whose art styles, as the writer writes them, are damaged: the styles, the style
    /// list, a styled object's drawn look, the object on `%_` lines and its `1 (style) XW`, cut
    /// short or edited.
    #[test]
    fn ai_written_styles_never_panic(cut in 0usize..STYLES_FUZZ_CHARS, edits in prop::collection::vec((0usize..STYLES_FUZZ_CHARS, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '/', ':', ';', ',', '%', '_', 'u', 'U', 'X', 'W'])), 0..12)) {
        let text = mutate_text(styles_text(), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        survive("mutated .ai art styles", || Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        survive("mutated .ai art styles, trusted", || Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose brushes, as the writer writes them, are damaged: the brush art with its frame,
    /// the brush manager's order, the brushes' parameters, a brushed path's style and its object, cut
    /// short or edited.
    #[test]
    fn ai_written_brushes_never_panic(cut in 0usize..BRUSHES_FUZZ_CHARS, edits in prop::collection::vec((0usize..BRUSHES_FUZZ_CHARS, prop::sample::select(vec!['0', '1', '9', '-', '.', ' ', '\n', '(', ')', '/', ':', ';', ',', '%', '_', 'u', 'U', 'n', 'X', 'W'])), 0..12)) {
        let text = mutate_text(brushes_text(), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        survive("mutated .ai brushes", || Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        survive("mutated .ai brushes, trusted", || Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap().0))?;
    }

    /// A `.ai` whose blends, as the writer writes them, are damaged: the keys and spine on `%_`
    /// lines with their dictionaries, the drawn steps, the record's `XP` and its hex, and the
    /// blend's transparency, cut short or edited.
    #[test]
    fn ai_written_blends_never_panic(cut in 0usize..BLENDS_FUZZ_CHARS, edits in prop::collection::vec((0usize..BLENDS_FUZZ_CHARS, prop::sample::select(vec!['0', '1', '2', '8', '9', 'A', 'F', '-', '.', ' ', '\n', '(', ')', '/', ',', ';', '%', '_', 'u', 'U', 'K', 'S', 'X', 'P'])), 0..12)) {
        let text = mutate_text(blends_text(), cut, &edits);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
        survive("mutated .ai blends", || Some(vectorcraft_eps::layered_ai(&private, Document::new(300.0, 200.0), vec![], false, false, 1.0).unwrap().0))?;
        survive("mutated .ai blends, trusted", || Some(vectorcraft_eps::layered_ai(&private, Document::new(300.0, 200.0), vec![], false, true, 1.0).unwrap().0))?;
    }
}

/// The range of [`ai_written_blends_never_panic`]'s cuts and edits: past the end of [`blends_text`].
const BLENDS_FUZZ_CHARS: usize = 24_000;

/// The editing data VectorCraft writes for a document with two blends: red to blue squares with
/// three steps and no spine of its own, at half opacity; and three squares 25 pt apart on a spine
/// edited on the canvas, aligned to the path.
fn blends_text() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        use craft_geom::{PathData, Point, Rect, SubPath, shapes};
        use std::sync::Arc;
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::live::{BlendOrientation, BlendSpacing, BlendSpec};
        use vectorcraft_doc::{Appearance, Node, NodeKind};
        let mut doc = Document::new(300.0, 200.0);
        let layer = doc.layers[0].id;
        let square = |doc: &mut Document, x: f64, y: f64, c: Color| {
            Arc::new(Node::path(
                doc.alloc_id(),
                shapes::rectangle(Rect::new(x, y, x + 20.0, y + 20.0)),
                Appearance::basic(Paint::solid(c), Paint::None, 0.0),
            ))
        };
        let (red, blue, green) = (Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 1.0), Color::rgb(0.0, 1.0, 0.0));
        let keys = vec![square(&mut doc, 20.0, 20.0, red), square(&mut doc, 120.0, 20.0, blue)];
        let mut fade = Node::new(
            doc.alloc_id(),
            NodeKind::Blend { children: keys, spec: Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..BlendSpec::default() }) },
        );
        fade.opacity = 0.5;
        doc.insert(Some(layer), usize::MAX, fade).unwrap();
        let keys = vec![square(&mut doc, 20.0, 80.0, red), square(&mut doc, 120.0, 80.0, blue), square(&mut doc, 170.0, 80.0, green)];
        let centers: Vec<Point> = [30.0, 130.0, 180.0].iter().map(|x| Point::new(*x, 90.0)).collect();
        let spec = BlendSpec {
            spacing: BlendSpacing::Distance(25.0),
            orientation: BlendOrientation::AlignToPath,
            spine: Some(PathData::single(SubPath::polyline(&centers, false))),
            key_anchors: vec![0, 1, 2],
            ..BlendSpec::default()
        };
        let path = Node::new(doc.alloc_id(), NodeKind::Blend { children: keys, spec: Box::new(spec) });
        doc.insert(Some(layer), usize::MAX, path).unwrap();
        let out = vectorcraft_eps::export_ai_editing(&doc, &vectorcraft_eps::AiEditingOptions::default()).unwrap();
        String::from_utf8(out.program).unwrap()
    })
}

/// The data [`ai_written_blends_never_panic`] damages, as it is, opens with both blends live, and
/// the property's cuts and edits reach all of it.
#[test]
fn the_written_blends_fuzz_data_opens_live() {
    use vectorcraft_doc::NodeKind;
    let text = blends_text();
    assert!(text.chars().count() < BLENDS_FUZZ_CHARS, "{}", text.chars().count());
    for mark in ["%AI5_BeginLayer", "%_(K) /String (ShapeBlendPathType) ,", "%_(S) /String (ShapeBlendPathType) ,", "1 0 92 XP", "1 0 116 XP"] {
        assert!(text.replace("\r\n", "\n").contains(mark), "{mark}");
    }
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(text)].concat();
    let (d, warnings, layered) = vectorcraft_eps::layered_ai(&private, Document::new(300.0, 200.0), vec![], false, true, 1.0).unwrap();
    assert!(layered, "{warnings:?}");
    let art = d.layers[0].children().unwrap();
    assert_eq!(art.iter().map(|n| matches!(n.kind, NodeKind::Blend { .. })).collect::<Vec<_>>(), [true, true], "{warnings:?}");
}

/// The range of [`ai_written_styles_never_panic`]'s cuts and edits: past the end of [`styles_text`].
const STYLES_FUZZ_CHARS: usize = 64_000;

/// The editing data VectorCraft writes for a document with a drop shadow on a path, a gradient fill
/// and a width profile on others, a stroked even-odd path with an opacity mask, Pathfinder › Add on
/// a group and a graphic style of its own with effects on one of its fills.
fn styles_text() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        use craft_geom::{FillRule, Rect, shapes};
        use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
        use vectorcraft_doc::{Appearance, AppearanceItem, FillLayer, GraphicStyle, Node, NodeKind, OpacityMask, StrokeLayer, WidthProfile};
        let mut doc = Document::new(200.0, 100.0);
        let layer = doc.layers[0].id;
        let fx = |id: &str| vectorcraft_render::effects::new_effect(id, &json!({})).unwrap();
        let mut ap = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::WHITE), 2.0);
        ap.effects = vec![fx("stylize.dropShadow")];
        let shaded = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 40.0)), ap.clone());
        doc.insert(Some(layer), usize::MAX, shaded).unwrap();
        let ramp = Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::WHITE), GradientStop::new(1.0, Color::BLACK)]);
        let mut graded = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(ramp))), Paint::None, 0.0);
        graded.effects = vec![fx("stylize.outerGlow")];
        let n = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10.0, 50.0, 50.0, 90.0)), graded);
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        let mut tapered = StrokeLayer::new(Paint::solid(Color::BLACK), 4.0);
        tapered.profile = Some(WidthProfile { points: vec![(0.0, 1.0, 0.5), (1.0, 0.0, 1.0)] });
        let profiled = Appearance { items: vec![AppearanceItem::Stroke(tapered)], effects: vec![fx("stylize.roundCorners")], contents_index: None };
        let n = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(100.0, 10.0, 150.0, 40.0)), profiled);
        doc.insert(Some(layer), usize::MAX, n).unwrap();
        let mut stroked = Appearance::basic(Paint::None, Paint::solid(Color::WHITE), 2.0);
        stroked.effects = vec![fx("stylize.dropShadow")];
        let mut odd = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(100.0, 50.0, 150.0, 90.0)), stroked);
        if let NodeKind::Path { rule, .. } = &mut odd.kind {
            *rule = FillRule::EvenOdd;
        }
        let mask_art = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(100.0, 50.0, 150.0, 70.0)),
            Appearance::basic(Paint::solid(Color::gray(0.0)), Paint::None, 0.0),
        );
        odd.extras_mut().mask = Some(Box::new(OpacityMask::new(mask_art, false)));
        doc.insert(Some(layer), usize::MAX, odd).unwrap();
        let square = |doc: &mut Document, x: f64| {
            Node::path(
                doc.alloc_id(),
                shapes::rectangle(Rect::new(x, 50.0, x + 30.0, 80.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            )
        };
        let (a, b) = (square(&mut doc, 60.0), square(&mut doc, 80.0));
        let mut merged = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(a), std::sync::Arc::new(b)]);
        merged.appearance = Appearance { effects: vec![fx("pathfinder.add")], ..Appearance::default() }.into();
        doc.insert(Some(layer), usize::MAX, merged).unwrap();
        doc.graphic_styles.push(GraphicStyle::new("Shaded", ap));
        let chained = FillLayer { opacity: 0.5, effects: vec![fx("distort.twist")], ..FillLayer::new(Paint::solid(Color::WHITE)) };
        let chained = Appearance { items: vec![AppearanceItem::Fill(chained)], ..Appearance::default() };
        doc.graphic_styles.push(GraphicStyle::new("Chained", chained));
        let out = vectorcraft_eps::export_ai_editing(&doc, &vectorcraft_eps::AiEditingOptions::default()).unwrap();
        String::from_utf8(out.program).unwrap()
    })
}

/// The data [`ai_written_styles_never_panic`] damages, as it is, opens with its styles live, and the
/// property's cuts and edits reach all of it.
#[test]
fn the_written_styles_fuzz_data_opens_live() {
    let text = styles_text();
    assert!(text.chars().count() < STYLES_FUZZ_CHARS, "{}", text.chars().count());
    for mark in [
        "%AI9_BeginArtStyles",
        "%AI9_BeginArtStyleList",
        "%AI5_BeginLayer",
        "\n6 () XW",
        "\n1 (Anon",
        "(BSLeftWidthsArray)",
        "0 /Bool (UseEvenOdd)",
        "(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/BasicFilter",
        "Bb",
    ] {
        assert!(text.replace("\r\n", "\n").contains(mark), "{mark}");
    }
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(text)].concat();
    let (d, warnings, layered) = vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap();
    assert!(layered, "{warnings:?}");
    let art = d.layers[0].children().unwrap();
    assert_eq!(art.iter().map(|n| n.appearance.effects.len()).collect::<Vec<_>>(), [1, 1, 1, 1, 1]);
    assert!(d.graphic_style("Shaded").is_some() && d.graphic_style("Chained").is_some());
}

/// [`symbols_text`] without its layer: a symbol library.
fn symbol_library_text() -> String {
    let full = symbols_text();
    match (full.find("%AI5_BeginLayer"), full.find("%AI5_EndLayer--\n")) {
        (Some(a), Some(b)) if a < b => format!("{}{}", &full[..a], &full[b + "%AI5_EndLayer--\n".len()..]),
        _ => full,
    }
}

/// The library [`ai_symbols_never_panic`] damages, as it is, opens with its symbols.
#[test]
fn the_symbol_library_fuzz_data_opens_with_its_symbols() {
    let text = symbol_library_text();
    assert!(!text.contains("%AI5_BeginLayer"));
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
    let (doc, warnings, layered) = vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap();
    assert!(!layered, "{warnings:?}");
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["S2", "S1"], "{warnings:?}");
}

/// The range of [`ai_written_brushes_never_panic`]'s cuts and edits: past the end of [`brushes_text`].
const BRUSHES_FUZZ_CHARS: usize = 48_000;

/// The editing data VectorCraft writes for a document whose brushes are a Calligraphic brush, a
/// Scatter brush in Tints and an Art brush in Tints (each art a wide block over a narrow one), with a
/// path drawn with the Calligraphic brush and one with the Art brush.
fn brushes_text() -> &'static str {
    static TEXT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TEXT.get_or_init(|| {
        use craft_geom::{Rect, shapes};
        use std::sync::Arc;
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Calligraphic, Colorization, Scatter, Variation};
        use vectorcraft_color::{Color, Paint};
        use vectorcraft_doc::{Appearance, Node, NodeId};
        let block = |id: u64, r: Rect| {
            Arc::new(Node::path(NodeId(id), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
        };
        let art = || Node::group(NodeId(1), vec![block(2, Rect::new(0.0, 0.0, 40.0, 4.0)), block(3, Rect::new(0.0, 4.0, 10.0, 8.0))]);
        let nib = Calligraphic {
            angle: 30.0,
            roundness: 40.0,
            size: 6.0,
            variation: [20.0, 10.0, 2.0],
            modes: Some([Variation::Rotation, Variation::Fixed, Variation::Pressure]),
        };
        let lib = [
            Brush { name: "Nib".into(), kind: BrushKind::Calligraphic(nib) },
            Brush { name: "Spray".into(), kind: BrushKind::Scatter(Scatter { art: art(), colorization: Colorization::Tints, ..Scatter::default() }) },
            Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art: art(), colorization: Colorization::Tints, ..ArtBrush::default() }) },
        ];
        let mut doc = Document::new(200.0, 100.0);
        vectorcraft_brush::store(&mut doc, &lib);
        let layer = doc.layers[0].id;
        for (brush, y) in [("Nib", 30.0), ("Ribbon", 70.0)] {
            let mut line = Node::path(
                doc.alloc_id(),
                shapes::line((10.0, y).into(), (190.0, y).into()),
                Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0),
            );
            line.appearance.stroke_mut().unwrap().brush = Some(brush.into());
            doc.insert(Some(layer), usize::MAX, line).unwrap();
        }
        let out = vectorcraft_eps::export_ai_editing(&doc, &vectorcraft_eps::AiEditingOptions::default()).unwrap();
        String::from_utf8(out.program).unwrap()
    })
}

/// The data [`ai_written_brushes_never_panic`] damages, as it is, opens with its brushes and its
/// brushed paths live, and the property's cuts and edits reach all of it.
#[test]
fn the_written_brushes_fuzz_data_opens_live() {
    let text = brushes_text();
    assert!(text.chars().count() < BRUSHES_FUZZ_CHARS, "{}", text.chars().count());
    for mark in ["%AI8_BeginBrushPattern", "%AI8_BeginPluginObject", "%AI9_BeginArtStyles", "/GObjRef :", "%AI5_BeginLayer", "\n1 (Anon"] {
        assert!(text.replace("\r\n", "\n").contains(mark), "{mark}");
    }
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(text)].concat();
    let (d, warnings, layered) = vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap();
    assert!(layered, "{warnings:?}");
    let names: Vec<String> = vectorcraft_brush::library(&d).into_iter().map(|b| b.name).collect();
    assert_eq!(names, ["Nib", "Spray", "Ribbon"]);
    let art = d.layers[0].children().unwrap();
    let brushes: Vec<Option<&str>> = art.iter().map(|n| n.appearance.stroke().and_then(|s| s.brush.as_deref())).collect();
    assert_eq!(brushes, [Some("Nib"), Some("Ribbon")]);
}

/// Editing data with symbols (S2's art holds an instance of S1, F's holds non-native art, S1 is a
/// Graphic symbol with 9-slice guides), the
/// symbol list and a layer of instances, as the format writes them.
fn symbols_text() -> String {
    use vectorcraft_testkit::ai;
    let def = |name: &str, art: &str, reg: u32| {
        format!(
            "%AI14_BeginSymbol\n({name})\n0 A\n0 Xw\n0 Ae\nu\n{art}U\n%_/ArtDictionary :\n%_{reg} /Int (AI13PatternRegistrationType) ,\n%_;\n%_\n9 () XW\n%AI10_EndSymbol\n"
        )
    };
    let inst = |name: &str, m: &str| format!("/SymbolInstance :\n({name}) /SymbolRef ,\n{m} /RTransformMatrix\n;\n9 () XW\n");
    // Non-native art keeps ASCII85 data in comment lines, some of them `%_` lines holding a `(`.
    let foreign = "/ForeignObject :\n1 /Version ,\n2 0 0 2 10 20  /RTransform ,\n10 20  /Origin ,\n1 2 5 8  /Bounds ,\n/Data ,\n\
                   %,u@!!/MSk8%41#ocdN=10d&\n%_O%*mGn(RduU.]4`[u[.f\n%_;(]<[%\n%1H@<P2`V<S,pbuU7L]\\~>\n;\n";
    let options = "%_1 /Int (AI13PatternExportType) ,\n%_1 /Bool (AI13PatternEnableGuides) ,\n\
                   %_1 3 3 1 0 0 /RealMatrix\n%_ (AI13Pattern9SliceScalingGridKey) ,\n%_;\n";
    let defs = def("F", &format!("{foreign}-2 -2 m\n2 -2 L\n2 2 L\nf\n"), 5)
        + &def("S1", "0 1 1 0 1 0 0 Xa\n-2 -2 m\n2 -2 L\n2 2 L\n-2 2 L\nf\n", 5).replacen("%_;\n", options, 1)
        + &def("S2", &inst("S1", "1 0 0 -1 -8081 8237"), 1);
    let list = "%AI24_BeginSymbolList\n(S2)\n(S1)\n%AI24_EndSymbolList\n";
    let page = ai::layer(
        "L",
        &format!(
            "1 Xw\n{}0 Xw\n{}1 0.5 0 2 0 Xy\n0 0 Xd\n6 () XW\n0 Ae\nq\n{}10 10 m\n30 10 L\n30 30 L\nh\nW\nn\nQ\n",
            inst("S1", "1 0 0 -1 20 50"),
            inst("S2", "2 0 0 -2 100 50"),
            inst("S1", "1 0 0 -1 20 20")
        ),
    );
    let data = ai::editing_data(
        200.0,
        100.0,
        &format!("%AI5_Begin_NonPrinting\n{defs}%AI5_End_NonPrinting--\n%AI5_Begin_NonPrinting\n{list}%AI5_End_NonPrinting--\n{page}"),
    );
    data.replacen("%%EndComments", "%AI3_TemplateBox: 100.5 50.5 100.5 50.5\n%%EndComments", 1)
}

/// The data [`ai_symbols_never_panic`] damages, as it is, opens with its symbols and instances live.
#[test]
fn the_symbols_fuzz_data_opens_live() {
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&symbols_text())].concat();
    let (doc, warnings, layered) = vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap();
    assert!(layered, "{warnings:?}");
    let names: Vec<&str> = doc.symbols.iter().map(|s| s.name.as_str()).filter(|n| *n != "F").collect();
    assert_eq!(names, ["S2", "S1"]);
    assert_eq!(doc.symbol_nine_slice("S1"), Some(vectorcraft_doc::SymbolNineSlice::default()));
    assert_eq!(doc.symbol_export_type("S1"), vectorcraft_doc::SymbolExportType::Graphic);
    let mut instances = 0;
    doc.walk(|n| instances += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::SymbolInstance { .. })));
    assert_eq!(instances, 3);
}

/// [`symbols_text`] with its instances placed by a `TransformMatrix`, as files of versions 10 to
/// 13 write them. Art space's origin is at canvas (8091, 8242), from the template box: on the page
/// the matrix takes the symbol's art to the canvas (y down), and in S2's art to S2's space.
fn older_symbols_text() -> String {
    let mut text = symbols_text();
    for (newer, older) in [
        ("1 0 0 -1 -8081 8237 /RTransformMatrix", "1 0 0 1 10 5 /TransformMatrix"),
        ("1 0 0 -1 20 50 /RTransformMatrix", "1 0 0 1 8111 8192 /TransformMatrix"),
        ("2 0 0 -2 100 50 /RTransformMatrix", "2 0 0 2 8191 8192 /TransformMatrix"),
        ("1 0 0 -1 20 20 /RTransformMatrix", "1 0 0 1 8111 8222 /TransformMatrix"),
    ] {
        assert!(text.contains(newer), "{newer}");
        text = text.replace(newer, older);
    }
    text
}

/// The older data [`ai_symbols_never_panic`] damages, as it is, opens with its instances live and
/// placed as [`symbols_text`] places them, on the page and in S2's art.
#[test]
fn the_older_symbols_fuzz_data_opens_live() {
    use vectorcraft_doc::{Node, NodeKind};
    fn xfs(n: &Node, out: &mut Vec<[f64; 6]>) {
        match &n.kind {
            NodeKind::SymbolInstance { xf, .. } => out.push(xf.as_coeffs()),
            _ => n.children().into_iter().flatten().for_each(|c| xfs(c, out)),
        }
    }
    let open = |text: &str| {
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(text)].concat();
        let (doc, warnings, layered) = vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap();
        assert!(layered, "{warnings:?}");
        let (mut page, mut nested) = (vec![], vec![]);
        doc.layers.iter().for_each(|l| xfs(l, &mut page));
        let s2 = doc.symbols.iter().find(|s| s.name == "S2").expect("S2");
        xfs(&s2.art, &mut nested);
        (page, nested)
    };
    let text = older_symbols_text();
    assert!(!text.contains("/RTransformMatrix"));
    let (older, newer) = (open(&text), open(&symbols_text()));
    assert_eq!((older.0.len(), older.1.len()), (3, 1));
    let same = |a: &[[f64; 6]], b: &[[f64; 6]]| a.len() == b.len() && a.iter().flatten().zip(b.iter().flatten()).all(|(x, y)| (x - y).abs() < 1e-9);
    assert!(same(&older.0, &newer.0), "{older:?} {newer:?}");
    assert!(same(&older.1, &newer.1), "{older:?} {newer:?}");
}

/// Symbols the reader must stop at: sections that don't end, references and matrices it can't
/// use, definitions nested deeper than it reads, and symbols that hold each other.
#[test]
fn ai_symbol_limits_never_panic() {
    use vectorcraft_testkit::ai;
    let inst = |name: &str, m: &str| format!("/SymbolInstance :\n{name} /SymbolRef ,\n{m} /RTransformMatrix\n;\n");
    let def = |name: &str, art: &str| format!("%AI14_BeginSymbol\n({name})\n0 A\n0 Xw\n0 Ae\nu\n{art}U\n%AI10_EndSymbol\n");
    let mut nested = String::new();
    for i in 0..400 {
        nested.push_str(&format!("%AI14_BeginSymbol\n(N{i})\n0 Ae\nu\n"));
    }
    for _ in 0..400 {
        nested.push_str("U\n%AI10_EndSymbol\n");
    }
    let mut chain = String::new();
    for i in 0..300 {
        chain.push_str(&def(&format!("C{i}"), &inst(&format!("(C{})", i + 1), "1 0 0 -1 0 0")));
    }
    let cases = [
        format!("%AI14_BeginSymbol\n(Open)\n0 Ae\nu\n{}", ai::layer("L", &inst("(Open)", "1 0 0 -1 20 50"))),
        format!("%AI24_BeginSymbolList\n(A)\n(B)\n{}", ai::layer("L", "")),
        format!(
            "{}{}",
            def("S", "-2 -2 m\n2 2 L\nS\n"),
            ai::layer("L", &(inst("", "1 0 0 -1 20 50") + &inst("/SymbolRef", "1 0 0 -1 20 50") + &inst("(S)", "")))
        ),
        format!(
            "{}{}",
            def("S", "-2 -2 m\n2 2 L\nS\n"),
            ai::layer(
                "L",
                &(inst("(S)", "1 0 0") + &inst("(S)", "1 0 0 -1 20 50 7") + &inst("(S)", "1e400 0 0 -1 20 50") + &inst("(S)", "0 0 0 0 20 50"))
            )
        ),
        format!("{nested}{}", ai::layer("L", &inst("(N0)", "1 0 0 -1 20 50"))),
        format!("{chain}{}", ai::layer("L", &inst("(C0)", "1 0 0 -1 20 50"))),
        format!(
            "{}{}{}",
            def("S1", &inst("(S2)", "1 0 0 -1 0 0")),
            def("S2", &inst("(S1)", "1 0 0 -1 0 0")),
            ai::layer("L", &inst("(S1)", "1 0 0 -1 20 50"))
        ),
        format!("{}{}", def("S1", &inst("(S2)", "1 0 0 -1 0 0")), def("S2", &inst("(S1)", "1 0 0 -1 0 0"))),
        // Symbol libraries without layers: definitions nested too deep and a long chain.
        nested,
        chain,
    ];
    for body in cases {
        let data = ai::editing_data(200.0, 100.0, &body).replacen("%%EndComments", "%AI3_TemplateBox: 100.5 50.5 100.5 50.5\n%%EndComments", 1);
        let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&data)].concat();
        survive("hostile .ai symbols", || {
            Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0)
        })
        .unwrap();
        survive("hostile .ai symbols, trusted", || {
            Some(vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap().0)
        })
        .unwrap();
    }
}

/// The data [`ai_objects_on_path_never_panics`] damages, as it is, opens with its Objects on Path group.
#[test]
fn the_objects_on_path_fuzz_data_opens_live() {
    let text = on_path_data(&ON_PATH_IDS, &ON_PATH_IDS, 4, "4", "0.5", "", ["0", "1", "2"], true, 0);
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&text)].concat();
    // Trusted: the empty page it is read beside isn't compared with its art.
    let (doc, warnings, _) = vectorcraft_eps::layered_ai(&private, Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap();
    let g = doc.layers.first().and_then(|l| l.children()).and_then(|c| c.first()).unwrap_or_else(|| panic!("{warnings:?}"));
    assert!(g.extras().objects_on_path.is_some(), "{g:?}");
}

/// Editing data with an Art brush, its art, and a path with its drawn look and the brush in its art
/// style, as the format writes them.
fn art_brushed_text() -> String {
    use vectorcraft_testkit::ai;
    let tool = "Adobe ArtOnPath Brush Tool";
    let object = format!(
        "%AI8_BeginPluginObject\n({tool})\n(R)\n(2 / A/ / / / / 0 0/ 5 0 0 0 /  1) -\n( 1 1 0 1 0 0 0 1 1 0 0 0 0 1) .\n%AI8_EndPluginObject\n"
    );
    let art = "%AI8_BeginBrushPattern\n(A)\n0 A\n0 g\n0 0 m\n40 0 L\n40 8 L\nf\n%AI8_EndBrushPattern\n";
    let style = format!(
        "%AI9_BeginArtStyles\n/KnownStyle :\n(S) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
         /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/BasicFilter :\n({tool}) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n\
         0 /Bool (Proportional) ,\n0 /Bool (Segmented) ,\n1 /Real (Scaling) ,\n1 /Real (MinScaling) ,\n1 /Real (MaxScaling) ,\n1 /Int (Adjustment) ,\n1 /Bool (FoldAdjustment) ,\n1 /Int (Colorization) ,\n\
         /StrokeStyle : 0 R\n0 0 0 1 K\n0 1 0 0 0 Xy\n0 J 0 j 2 w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n/GObjRef : (R) ({tool}) /PluginObject ; (Brush) ,\n; /Dict ;\n /Part ,\n;\n /Part ,\n;\n%AI9_EndArtStyles\n"
    );
    let path = "0 Ae\nu\n0 g\n10 10 m\n90 10 L\n90 30 L\nf\nU\n0 0 Xd\n6 () XW\n%_10 20 m\n%_90 20 L\n%_90 80 L\n%_n\n1 (S) XW\n";
    ai::editing_data(100.0, 100.0, &format!("{object}{art}{style}{}", ai::layer("L", path)))
}

/// The data [`ai_art_brushed_paths_never_panic`] damages, as it is, opens with its path live and the
/// brush on its stroke.
#[test]
fn the_art_brushed_fuzz_data_opens_live() {
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&art_brushed_text())].concat();
    // Trusted: the empty page it is read beside isn't compared with its art.
    let (doc, warnings, _) = vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap();
    let n = doc.layers.first().and_then(|l| l.children()).and_then(|c| c.first()).unwrap_or_else(|| panic!("{warnings:?}"));
    assert_eq!(n.appearance.stroke().and_then(|s| s.brush.as_deref()), Some("R"), "{warnings:?} {n:?}");
}

/// Editing data with an art style (a blue fill and a drop shadow), a pattern, a pattern in the
/// version 7 form (its tile string) and a Scatter brush's art each holding a square with its drawn
/// look and that style, and a path filled with the first pattern.
fn styled_definitions_text() -> String {
    use vectorcraft_testkit::ai;
    let style = "%AI9_BeginArtStyles\n/KnownStyle :\n(S) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
                 /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
                 /BasicFilter :\n(Fill Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/FillStyle : 0 O\n0 0 0 0 0 0 1 Xa\n0 1 Xd\n/Def ;\n (FillStyle) ,\n; /Dict ;\n /Part ,\n\
                 /BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n;\n /Part ,\n\
                 /BasicFilter :\n(Adobe Drop Shadow) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n1 /Int (blnd) ,\n0.75 /Real (opac) ,\n5 /Real (blur) ,\n\
                 0 /Int (csrc) ,\n/FillStyle : 0 O\n0 0 0 1 0 0 0 Xa\n0 1 Xd\n/Def ;\n (sclr) ,\n3 /Real (horz) ,\n4 /Real (vert) ,\n; /Dict ;\n /Part ,\n;\n%AI9_EndArtStyles\n";
    let square = "0 Ae\nu\n1 0 0 0 0 0 0 Xa\n0 0 m\n10 0 L\n10 10 L\n0 10 L\nf\nU\n%_0 0 m\n%_10 0 L\n%_10 10 L\n%_0 10 L\n%_f\n1 (S) XW\n";
    let pattern = format!("%AI3_BeginPattern: (P)\n(P) 0 0 10 10\n0 A\n0 Xw\n{square}E\n%AI3_EndPattern\n");
    let tile = square.replace('\n', "\r");
    let legacy = format!("%AI3_BeginPattern: (Q)\n(Q) 0 0 20 20 [\n%AI3_Tile\n(0 O 0 R 0 0 0 1 k 0 0 0 1 K) @\n(\r{tile}) &\n] E\n%AI3_EndPattern\n");
    let art = format!("%AI8_BeginBrushPattern\n(D)\n0 A\n{square}%AI8_EndBrushPattern\n");
    let object = "%AI8_BeginPluginObject\n(Adobe Scatter Brush Tool)\n(B)\n(2 /D/ 5 1 0 0 / 0 0.5 1.5 1) -\n( 1.2 2 0 -0.25 0.25 2 -45 30 1 1 0) .\n%AI8_EndPluginObject\n";
    let path = format!("(P) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n{}f\n", ai::rect(20.0, 20.0, 80.0, 80.0));
    ai::editing_data(100.0, 100.0, &format!("{style}{pattern}{legacy}{art}{object}{}", ai::layer("L", &path)))
}

/// The data [`ai_styled_definitions_never_panic`] damages, as it is, opens with the patterns' and
/// the brush's squares live.
#[test]
fn the_styled_definitions_fuzz_data_opens_live() {
    let private = [b"%AI24_ZStandard_Data".as_slice(), &zstd(&styled_definitions_text())].concat();
    // Trusted: the empty page it is read beside isn't compared with its art.
    let (doc, warnings, _) = vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap();
    let live = |n: &vectorcraft_doc::Node| matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. }) && n.appearance.effects.len() == 1;
    for name in ["P", "Q"] {
        let tile = doc.pattern(name).map(|p| p.art.clone()).unwrap_or_else(|| panic!("{name}: {warnings:?}"));
        assert_eq!(tile.len(), 1, "{name}: {warnings:?} {tile:?}");
        let vectorcraft_doc::NodeKind::Group { clip: true, children } = &tile[0].kind else { panic!("{name}: {warnings:?} {tile:?}") };
        assert!(
            matches!(children.as_slice(), [clip, n] if matches!(clip.kind, vectorcraft_doc::NodeKind::Path { clipping: true, .. }) && live(n)),
            "{name}: {warnings:?} {tile:?}"
        );
    }
    let lib = vectorcraft_brush::library(&doc);
    let brush = lib.iter().find(|b| b.name == "B").unwrap_or_else(|| panic!("{warnings:?}"));
    assert!(matches!(brush.art().as_slice(), [n] if live(n)), "{warnings:?} {brush:?}");
}

/// The ids of the objects of an Objects on Path group in the fuzz cases.
const ON_PATH_IDS: [&str; 5] = ["f-0001", "f-0002", "f-0003", "f-0004", "f-0005"];

/// Editing data with an Objects on Path record naming `listed` for `members` objects (Pivot
/// `pivot`, Rotation `rotation`, then the entries `more`) and a group of a path and squares whose
/// dictionaries give the ids `drawn` (the first the path's, the others with the order tags `tags`
/// in turn), inside `nest` more groups, in versioned content with a copy after it when `versioned`
/// is set.
#[allow(clippy::too_many_arguments)]
fn on_path_data(
    listed: &[&str],
    drawn: &[&str],
    members: usize,
    pivot: &str,
    rotation: &str,
    more: &str,
    tags: [&str; 3],
    versioned: bool,
    nest: usize,
) -> String {
    use vectorcraft_testkit::ai;
    let options = ai::on_path_options(members, 0, 0.0, more)
        .replace("%_0 /Int (PivotPosition)", &format!("%_{pivot} /Int (PivotPosition)"))
        .replace("%_0 /Real (Rotation)", &format!("%_{rotation} /Real (Rotation)"));
    let record = ai::on_path_record("Adobe Align On Path", listed, &options); // brand-ok: the record's name in the files
    let mut group = String::from("0 Ae\nu\n/ConstraintGroup :\n128 /GroupType ,\n;\n0 0 1 0 0 0 1 XA\n20 20 m\n100 80 L\n180 20 L\nS\n");
    for (i, id) in drawn.iter().enumerate() {
        if i == 0 {
            group += &ai::on_path_member(id, None, 0.0);
        } else {
            let x = 10.0 + 30.0 * i as f64;
            let tag = tags.get(i - 1).map_or_else(|| (i - 1).to_string(), |t| t.to_string());
            group += &format!(
                "0 1 1 0 1 0 0 Xa\n{}f\n%_/ArtDictionary :\n%_{tag} /Int (ConstraintArtOrderId) ,\n%_({id}) /String (Persistent ID) ,\n%_({rotation}) /String (BBAccumRotation) ,\n%_;\n%_\n",
                ai::rect(x, 40.0, x + 10.0, 46.0)
            );
        }
    }
    group += "U\n";
    for _ in 0..nest {
        group = format!("0 Ae\nu\n{group}U\n");
    }
    let art = if versioned {
        format!("%AI17_Begin_Content_if_version_gt:24 14\n{group}%AI17_Alternate_Content\n{group}%AI17_End_Versioned_Content\n")
    } else {
        group
    };
    ai::editing_data(200.0, 100.0, &format!("{record}{}", ai::layer("L", &art)))
}

/// A `.ai` in PostScript form as other apps write it: the procsets that define its operators named,
/// not included, so its program can't be run and its layers are read from it.
const NAMED_PROLOG_AI: &str = "%!PS-Adobe-3.0\n%%BoundingBox: 0 0 200 100\n%%DocumentNeededResources: procset Adobe_packedarray 2.0 0\n%AI3_TemplateBox: 288 384 288 384\n%%EndComments\n\
    %%BeginProlog\n%%IncludeResource: procset Adobe_packedarray 2.0 0\nAdobe_packedarray /initialize get exec\n%%EndProlog\n%%BeginSetup\n%AI5_Begin_NonPrinting\nNp\n%AI5_End_NonPrinting--\n%%EndSetup\n\
    %AI5_BeginLayer\n1 1 1 1 0 0 -1 191 63 255 Lb\n(A::B) Ln\n0 A\n0 R\n0 0 0 1 K\n0 i 1 J 1 j 0.8 w 4 M [2 1]0 d\n0 D\n%AI3_Note:a (note)\n%AI5_NoteMore:more\n1 Ap\n10 10 m\n90 10 L\n90 90 L\n10 90 L\n10 10 L\nS\n%%Note:\n0 Ap\n\
    u\n0.5 g\n20 20 m\n40 20 L\n40 40 L\nf\nU\n%AI5_BeginLayer\n0 1 1 1 0 0 3 0 0 0 Lb\n(Sub) Ln\n110 10 m\n190 90 L\nS\nLB\n%AI5_EndLayer--\nLB\n%AI5_EndLayer--\n\
    %%PageTrailer\ngsave annotatepage grestore showpage\n%%Trailer\n%%EOF\n";

/// The fixture, as it is, opens with its layer and sublayer.
#[test]
fn the_named_prolog_fixture_opens_with_its_layers() {
    let l = vectorcraft_engine::cmd::fileio::load("x.ai", NAMED_PROLOG_AI.as_bytes()).unwrap();
    let names: Vec<_> = l.doc.layers.iter().map(|l| l.name.clone()).collect();
    assert_eq!(names, [Some("A::B".to_string())], "{:?}", l.warnings);
    assert_eq!(l.doc.layers[0].children().unwrap().len(), 3);
}

proptest! {
    #![proptest_config(config())]

    /// A `.ai` in PostScript form whose prolog is named, not included, damaged: read from its
    /// layers, or refused.
    #[test]
    fn ps_form_ai_never_panics(cut in 0usize..1_200, edits in prop::collection::vec((0usize..1_200, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '/', '[', ']', '%', 'u', 'U', 'L', 'b', 'B', 'i', 'A', 'K', 'p', ':', '\u{e9}'])), 0..12)) {
        let text = mutate_text(NAMED_PROLOG_AI, cut, &edits);
        survive("mutated PostScript-form .ai", || vectorcraft_engine::cmd::fileio::load("x.ai", text.as_bytes()).ok().map(|l| l.doc))?;
    }

    /// Multi-layer masks (`Mb` <path> `W n` `Md` … `MB`) over any number of layers, with tokens
    /// dropped or put anywhere (the mask operators, layer ends, groups, clipping paths) and the
    /// data cut short.
    #[test]
    fn ai_multi_layer_masks_never_panic(
        layers in 1usize..5,
        aliases in any::<bool>(),
        edits in prop::collection::vec((0usize..64, prop::sample::select(vec!["", "Mb", "Md", "MB", "Mi", "LB", "u", "U", "q", "Q", "W n", "h W n"])), 0..4),
        cut in prop::option::of(0usize..64),
    ) {
        use vectorcraft_testkit::ai;
        let (begin, define) = if aliases { ("Mv", "ME") } else { ("Mb", "Md") };
        let mut tokens: Vec<String> = vec![];
        for i in 0..layers {
            if i > 0 {
                tokens.push(format!("LB\n%AI5_EndLayer--\n%AI5_BeginLayer\n1 1 1 1 0 1 1 79 128 255 Lb\n(L{i}) Ln\n"));
            } else {
                tokens.extend([begin.to_string(), "40 40 m 120 40 L 120 120 L 40 120 L h W n".into(), define.to_string()]);
            }
            let x = 10 * i;
            tokens.push(format!("0.5 0 0 0 k {x} {x} m {} {x} L {} {} L f", x + 140, x + 140, x + 140));
        }
        tokens.extend(["MB".to_string(), "150 150 m 190 150 L 190 190 L f".into()]);
        for (at, with) in &edits {
            let at = at % (tokens.len() + 1);
            if with.is_empty() {
                if at < tokens.len() {
                    tokens.remove(at);
                }
            } else {
                tokens.insert(at, with.to_string());
            }
        }
        if let Some(cut) = cut {
            tokens.truncate(cut);
        }
        let data = ai::editing_data(200.0, 100.0, &format!("%AI5_BeginLayer\n1 1 1 1 0 1 1 79 128 255 Lb\n(L0) Ln\n{}\nLB\n", tokens.join("\n")));
        survive("multi-layer masks", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        let eps = ai::eps(data.as_bytes(), ai::page_ps());
        survive("multi-layer masks in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
    }

    /// The same file with placed EPS files in the version 7 form (no `%AI5_BeginPlace`), one
    /// linked and one included whole with a nested document and counted data in it, damaged.
    #[test]
    fn ps_form_ai_with_placed_files_never_panics(cut in 0usize..1_600, edits in prop::collection::vec((0usize..1_600, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '[', ']', '%', '`', '~', 'E', 'D'])), 0..12)) {
        let placed = "[1 0 0 1 10 20] 10 20 50 50 (a.eps) `\n%%IncludeFile: a.eps\n~\n\
            [-1 0 0 1 100 0] 10 20 50 50 4 4 0 (b.eps) `\n%%BeginDocument: b.eps\n%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 10 20 50 50\n\
            %%BeginDocument: c.eps\n~\n%%EndDocument\n%%BeginData: 14 Binary Bytes\n%%EndDocument\n0 0 1 setrgbcolor 10 20 40 30 rectfill\n%%EndDocument\n~\n";
        let fixture = NAMED_PROLOG_AI.replacen("0 Ap\nu\n", &format!("0 Ap\n{placed}u\n"), 1);
        prop_assert!(fixture.contains("(b.eps)"));
        let text = mutate_text(&fixture, cut, &edits);
        survive("mutated PostScript-form .ai with placed files", || vectorcraft_engine::cmd::fileio::load("x.ai", text.as_bytes()).ok().map(|l| l.doc))?;
    }

    /// The same file with linked images in the version 7 form (`XG`, then `XF` with no samples),
    /// one with an embedded image between its `XG` and `XF`, damaged.
    #[test]
    fn ps_form_ai_with_linked_images_never_panics(cut in 0usize..1_400, edits in prop::collection::vec((0usize..1_400, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '[', ']', '%', 'X', 'F', 'G'])), 0..12)) {
        let linked = "%AI5_File:\n%AI5_BeginRaster\n(a.tif) 0 XG\n[ 2 0 0 3 10 80 ] 0 0 10 20 10 20 8 3 0 0 0 0 XF\n%AI5_EndRaster\n\
            %AI5_File:\n%AI5_BeginRaster\n(b.tif) 1 XG\n[ 1 0 0 1 0 100 ] 0 0 1 1 1 1 8 3 0 0 0 0 XI\n%FF0000\n%AI5_EndRaster\n\
            [ 0 1 -1 0 50 50 ] 0 0 4 4 4 4 8 3 0 0 0 0 XF\n";
        let fixture = NAMED_PROLOG_AI.replacen("0 Ap\nu\n", &format!("0 Ap\n{linked}u\n"), 1);
        prop_assert!(fixture.contains("(a.tif)"));
        let text = mutate_text(&fixture, cut, &edits);
        survive("mutated PostScript-form .ai with linked images", || vectorcraft_engine::cmd::fileio::load("x.ai", text.as_bytes()).ok().map(|l| l.doc))?;
    }
}

/// A `.ai` in the legacy format without layers (Illustrator 3) whose prolog is included: its
/// program runs, and its art is read on one layer.
const LAYERLESS_AI: &str = "%!PS-Adobe-3.0 EPSF-3.0\n%%Creator: a script\n%%BoundingBox: 0 0 200 100\n%AI3_Cropmarks: 0 0 200 100\n%%EndComments\n\
    %%BeginProlog\n/m {moveto} def /L {lineto} def /f {closepath fill} def /S {stroke} def /A {pop} def /k {setcmykcolor} def /u {} def /U {} def\n\
    %%EndProlog\n%%BeginSetup\n%%EndSetup\n1 A\n0 0 0 1 k\n10 10 m\n90 10 L\n90 90 L\nf\n0 A\nu\n110 10 m\n190 90 L\n150 90 L\nf\nU\n\
    %%PageTrailer\nshowpage\n%%Trailer\n%%EOF\n";

/// The fixture, as it is, opens through the reader: its first path keeps its lock.
#[test]
fn the_layerless_fixture_opens_through_the_reader() {
    let l = vectorcraft_engine::cmd::fileio::load("x.ai", LAYERLESS_AI.as_bytes()).unwrap();
    assert_eq!(l.doc.layers.len(), 1, "{:?}", l.warnings);
    let art = l.doc.layers[0].children().unwrap();
    assert_eq!(art.len(), 2, "{:?}", l.warnings);
    assert!(art[0].locked && !art[1].locked);
}

proptest! {
    #![proptest_config(config())]

    /// A `.ai` in the legacy format without layers, damaged: read through the reader, as its page,
    /// or refused.
    #[test]
    fn layerless_ai_never_panics(cut in 0usize..800, edits in prop::collection::vec((0usize..800, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '/', '{', '}', '%', 'u', 'U', 'L', 'f', 'A', 'k'])), 0..12)) {
        let text = mutate_text(LAYERLESS_AI, cut, &edits);
        survive("mutated layerless .ai", || vectorcraft_engine::cmd::fileio::load("x.ai", text.as_bytes()).ok().map(|l| l.doc))?;
    }
}

/// A pattern's definition in the version 7 form (§3.4): a layer whose `_ &` fills the tile's box,
/// and one whose tile string has CR-separated lines, comments and escapes.
const LEGACY_PATTERN: &str = "%AI3_BeginPattern: (P)\n(P) 0 0 10 10 [\n%AI3_Tile\n(0 O 0 R 0 0 0 0.5 k) @ _ &\n\
    (0 O 1 R 0 0 0 1 \\(Ink\\) 0 X) @ (\r%AI6_BeginPatternLayer\r1 w u\r0 5 m\\r10 5 L\rS\rU\r%AI6_EndPatternLayer\r) &\n] E\n%AI3_EndPattern\n";

/// [`NAMED_PROLOG_AI`] with `pattern` in its setup, filling the square.
fn legacy_pattern_ai(pattern: &str) -> String {
    NAMED_PROLOG_AI
        .replace("%AI5_Begin_NonPrinting", &format!("{pattern}%AI5_Begin_NonPrinting"))
        .replace("\n10 10 m\n", "\n(P) 5 5 1 1 0 0 0 0 0 [1 0 0 1 0 0] p\n10 10 m\n")
        .replace("10 10 L\nS\n", "10 10 L\nB\n")
}

/// The fixture, as it is, opens with the pattern filling the square.
#[test]
fn the_legacy_pattern_fixture_opens_with_its_pattern() {
    let l = vectorcraft_engine::cmd::fileio::load("x.ai", legacy_pattern_ai(LEGACY_PATTERN).as_bytes()).unwrap();
    assert_eq!(l.doc.pattern("P").map(|p| p.art.len()), Some(2), "{:?}", l.warnings);
    let square = &l.doc.layers[0].children().unwrap()[0];
    assert!(matches!(square.appearance.fill().map(|f| &f.paint), Some(vectorcraft_color::Paint::Pattern { .. })));
}

proptest! {
    #![proptest_config(config())]

    /// That `.ai` with its pattern's definition damaged (its strings, `@`, `&`, `_`, the list's
    /// brackets and its `E`): read, without the pattern where it can't be read whole, or refused.
    #[test]
    fn ps_form_ai_legacy_pattern_never_panics(cut in 0usize..500, edits in prop::collection::vec((0usize..500, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '\r', '(', ')', '\\', '[', ']', '%', '@', '&', '_', 'E', 'u', 'U', 'q', 'Q', 'm', 'f', 'S', 'k', 'X'])), 0..12)) {
        let text = legacy_pattern_ai(&mutate_text(LEGACY_PATTERN, cut, &edits));
        survive("PostScript-form .ai with a damaged version 7 pattern", || vectorcraft_engine::cmd::fileio::load("x.ai", text.as_bytes()).ok().map(|l| l.doc))?;
    }
}

/// Area type in the version 7 form (§15.5.3) whose story flows through two linked areas: a small
/// one, and one a quarter turn round, each area's characters after its `TP`.
const LINKED_AREAS: &str = "1 To\n1 0 0 1 120 90 0 Tp\n120 60 m\n120 90 L\n180 90 L\n180 60 L\n120 60 L\nn\nTP\n0 Tr\n0 g\n/_Helvetica 9 Tf\n\
    (one two three four five six seven eight nine ten ) Tx\n0 1 -1 0 190 10 0 Tp\n130 10 m\n130 55 L\n190 55 L\n190 10 L\n130 10 L\nn\nTP\n\
    (eleven twelve thirteen fourteen fifteen) Tx\n(\\r) TX\nTO\n";

/// [`NAMED_PROLOG_AI`] with `text` on its layer.
fn linked_areas_ai(text: &str) -> String {
    NAMED_PROLOG_AI.replace("u\n0.5 g\n", &format!("{text}u\n0.5 g\n"))
}

/// The fixture, as it is, opens with its area type as two threaded frames, the story flowing from
/// the first into the second.
#[test]
fn the_linked_areas_fixture_opens_as_threaded_frames() {
    let l = vectorcraft_engine::cmd::fileio::load("x.ai", linked_areas_ai(LINKED_AREAS).as_bytes()).unwrap();
    let [thread] = &l.doc.text_threads[..] else { panic!("one thread: {:?} {:?}", l.doc.text_threads, l.warnings) };
    let texts: Vec<String> = thread
        .iter()
        .map(|id| match &l.doc.node(*id).unwrap().kind {
            vectorcraft_doc::NodeKind::Text(t) => t.plain_text(),
            k => panic!("type: {k:?}"),
        })
        .collect();
    let [first, second] = texts.as_slice() else { panic!("two frames: {texts:?}") };
    assert!(!first.is_empty() && !second.is_empty(), "the story flows on into the second frame: {texts:?}");
    assert_eq!(format!("{first}{second}"), "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen");
}

/// The linked areas as a mask (rendering mode 7, §5.7) of a square in a clipping group.
fn linked_mask() -> String {
    format!("q\n{}0.5 g\n100 0 m\n100 100 L\n200 100 L\n200 0 L\nf\nQ\n", LINKED_AREAS.replace("0 Tr\n", "7 Tr\n"))
}

/// The linked areas used as a mask open as the clipping path of the square: a group of both frames, with the story flowing
/// from the first into the second, so the letters in both clip.
#[test]
fn linked_areas_used_as_a_mask_open_as_one_clipping_path() {
    use vectorcraft_doc::NodeKind;
    let l = vectorcraft_engine::cmd::fileio::load("x.ai", linked_areas_ai(&linked_mask()).as_bytes()).unwrap();
    let [thread] = &l.doc.text_threads[..] else { panic!("one thread: {:?} {:?}", l.doc.text_threads, l.warnings) };
    let kids = l.doc.layers[0].children().unwrap();
    let Some(group) = kids.iter().find(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })) else { panic!("a clipping group: {kids:?}") };
    let [clip, _square] = group.children().unwrap().as_slice() else { panic!("the type and the square: {group:?}") };
    let texts: Vec<_> = clip
        .clip_objects()
        .into_iter()
        .rev()
        .filter_map(|n| if let NodeKind::Text(t) = &n.kind { Some((n.id, t.plain_text())) } else { None })
        .collect();
    assert_eq!(texts.iter().map(|(id, _)| *id).collect::<Vec<_>>(), *thread);
    let [(_, first), (_, second)] = texts.as_slice() else { panic!("two frames: {texts:?}") };
    assert!(!first.is_empty() && !second.is_empty(), "the story flows on into the second frame: {texts:?}");
}

/// One line of large type in each of two linked areas, in rendering mode `mode` with a red fill and a green stroke. `framed`:
/// the areas are filled yellow.
fn painted_linked_areas(mode: u8, framed: bool) -> String {
    let paint = if framed { "f" } else { "n" };
    let area = |x: u8, y: u8| {
        let (right, top) = (x + 90, y + 45);
        format!(
            "1 0 0 1 {x} {top} 0 Tp\n1 1 0 Xa\n{x} {y} m\n{x} {top} L\n{right} {top} L\n{right} {y} L\n{x} {y} L\n{paint}\nTP\n{mode} Tr\n1 0 0 Xa\n/_Helvetica 30 Tf\n"
        )
    };
    format!("[]0 d\n0.9 w\n0 1 0 XA\n1 To\n{}(HEM ) Tx\n{}(WIN) Tx\nTO\n", area(10, 50), area(100, 5))
}

/// Painted type in linked areas used as a mask (rendering modes 4 to 6, §5.7 and §15.3.2) clips the square to its letters and
/// paints: its frames and its fill show under the square, and its stroke over it. The picture is checked against pictures of
/// the same type that isn't a mask, of the frames and of the square, on the canvas and in the SVG and PDF files of the
/// document. The type stays linked type.
#[test]
fn painted_linked_areas_used_as_a_mask_clip_and_paint_in_every_output() {
    use vectorcraft_doc::{ColorMode, NodeKind};

    const RED: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const YELLOW: [u8; 3] = [255, 255, 0];
    const WHITE: [u8; 3] = [255; 3];
    let square = "0 0 1 Xa\n30 0 m\n30 100 L\n150 100 L\n150 0 L\n30 0 L\nf\n";
    // The art after `art` is stroked black in every file.
    let open = |art: &str| {
        let mut l = vectorcraft_engine::cmd::fileio::load("x.ai", linked_areas_ai(&format!("{art}0.8 w\n0 G\n")).as_bytes()).unwrap();
        l.doc.color_mode = ColorMode::Rgb;
        l
    };
    // Rows of `doc` on white, three pixels to a point, from the place of (0, 100) in the file, which is
    // (18, 680) on the page.
    let picture = |doc: &Document| -> Vec<[u8; 3]> {
        let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), ..Default::default() };
        let view = craft_geom::Affine::scale(3.0) * craft_geom::Affine::translate((-18.0, -680.0));
        let r = vectorcraft_render::Renderer::new().render(doc, 600, 300, view, &opts);
        (0..300).flat_map(|y| (0..600).map(move |x| (x, y))).map(|(x, y)| r.pixel(x, y)).map(|p| [p[0], p[1], p[2]]).collect()
    };
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 48);
    let (letters, strokes) = (picture(&open(&painted_linked_areas(0, false)).doc), picture(&open(&painted_linked_areas(1, false)).doc));
    // Spaces have no letters, so only the frames show.
    let blank = painted_linked_areas(0, true).replace("(HEM )", "(   )").replace("(WIN)", "(  )");
    let (frames, art) = (picture(&open(&blank).doc), picture(&open(square).doc));
    for (mode, framed) in [(4, false), (5, false), (6, false), (7, false), (6, true)] {
        let l = open(&format!("q\n{}{square}Q\n", painted_linked_areas(mode, framed)));
        let what = format!("mode {mode}, framed {framed}");
        assert!(!l.warnings.iter().any(|w| w.contains("used as a mask")), "{what}: {:?}", l.warnings);
        let [thread] = &l.doc.text_threads[..] else { panic!("{what}: one thread: {:?}", l.doc.text_threads) };
        let kids = l.doc.layers[0].children().unwrap();
        let Some(group) = kids.iter().find(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })) else { panic!("{what}: {kids:?}") };
        let clip = &group.children().unwrap()[0];
        let texts: Vec<_> = clip.children().unwrap().iter().rev().filter(|n| matches!(n.kind, NodeKind::Text(_))).map(|n| n.id).collect();
        assert_eq!(texts, *thread, "{what}");

        let svg = vectorcraft_svg::import(&vectorcraft_svg::export(&l.doc, &Default::default())).unwrap();
        let pdf = vectorcraft_engine::export_pdf(&l.doc, &vectorcraft_pdf::PdfOptions::default()).unwrap();
        let mut pdf = vectorcraft_pdf::import(&pdf).unwrap();
        // The file has black in process colors, and a document of process colors shows another blue.
        pdf.color_mode = ColorMode::Rgb;
        for (output, doc) in [("canvas", &l.doc), ("SVG", &svg), ("PDF", &pdf)] {
            // How many pixels show the stroke, the square in a letter, the fill or nothing in a letter, and what is around.
            let (mut seen, mut wrong) = ([0_usize; 4], [0_usize; 4]);
            for (i, shown) in picture(doc).into_iter().enumerate() {
                let behind = if framed && near(frames[i], YELLOW) { YELLOW } else { WHITE };
                let (stroked, bare) = (near(strokes[i], GREEN), near(strokes[i], WHITE));
                let (inside, outside) = (near(letters[i], RED), near(letters[i], WHITE));
                let (kind, want) = if stroked && matches!(mode, 5 | 6) {
                    (0, GREEN)
                } else if bare && inside && near(art[i], BLUE) {
                    (1, BLUE)
                } else if bare && inside && near(art[i], WHITE) {
                    (2, if matches!(mode, 4 | 6) { RED } else { behind })
                } else if bare && outside && (near(frames[i], WHITE) || near(frames[i], YELLOW)) {
                    (3, behind)
                } else {
                    // An edge.
                    continue;
                };
                seen[kind] += 1;
                wrong[kind] += usize::from(!near(shown, want));
            }
            assert_eq!(seen.map(|n| n > 200), [matches!(mode, 5 | 6), true, true, true], "{what}, {output}: {seen:?}");
            // The letters of a file read again can be a part of a pixel away.
            let share = if output == "canvas" { 50 } else { 5 };
            for (wrong, seen) in wrong.into_iter().zip(seen) {
                assert!(wrong * share <= seen, "{what}, {output}: {wrong} of {seen} pixels");
            }
        }
    }
}

/// The linked areas as a mask in a compound path (§5.3.5), with a rectangle over a part of both areas.
fn linked_compound_mask() -> String {
    let rect = "140 20 m\n140 80 L\n160 80 L\n160 20 L\n140 20 L\nh\nW\nn\n";
    linked_mask().replacen("q\n", "q\n*u\n", 1).replacen("TO\n", &format!("TO\n{rect}*U\n"), 1)
}

/// The linked areas used as a mask in a compound path open as one clipping path with its rectangle: the letters that the
/// story puts in each frame clip outside the rectangle and are cut out of it, as in one compound path of their outlines.
#[test]
fn linked_areas_used_as_a_mask_in_a_compound_path_clip_in_every_frame() {
    use craft_geom::FillRule;
    use kurbo::Shape;
    use vectorcraft_doc::NodeKind;
    use vectorcraft_render::effects::clip_outline;

    let l = vectorcraft_engine::cmd::fileio::load("x.ai", linked_areas_ai(&linked_compound_mask()).as_bytes()).unwrap();
    let [thread] = &l.doc.text_threads[..] else { panic!("one thread: {:?} {:?}", l.doc.text_threads, l.warnings) };
    let kids = l.doc.layers[0].children().unwrap();
    let Some(group) = kids.iter().find(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })) else { panic!("a clipping group: {kids:?}") };
    let [clip, _square] = group.children().unwrap().as_slice() else { panic!("the clipping path and the square: {group:?}") };
    let [frames, rect] = clip.children().unwrap().as_slice() else { panic!("the type and the rectangle: {clip:?}") };
    let ids: Vec<_> = frames.children().unwrap().iter().rev().map(|n| n.id).collect();
    assert_eq!(ids, *thread);
    let covers = |outline: &Option<(kurbo::BezPath, FillRule)>, p: kurbo::Point| {
        outline.as_ref().is_some_and(|(path, rule)| {
            let winding = path.winding(p);
            if matches!(rule, FillRule::EvenOdd) { winding % 2 != 0 } else { winding != 0 }
        })
    };
    let (area, rect) = (clip_outline(clip), clip_outline(rect));
    for (i, frame) in frames.children().unwrap().iter().enumerate() {
        let letters = clip_outline(frame);
        let Some(bounds) = letters.as_ref().map(|(path, _)| path.bounding_box()) else { panic!("frame {i} has no letters: {frame:?}") };
        // How many points of the letters clip, outside the rectangle, and how many are cut, in it.
        let mut counts = [0; 2];
        let steps = |from: f64, to: f64| (0..100).map(move |i| from + (to - from) * (f64::from(i) + 0.5) / 100.0);
        for p in steps(bounds.x0, bounds.x1).flat_map(|x| steps(bounds.y0, bounds.y1).map(move |y| kurbo::Point::new(x, y))) {
            let inside = |outline| [(0.05, 0.0), (-0.05, 0.0), (0.0, 0.05), (0.0, -0.05)].map(|d| covers(outline, p + d));
            let (lettered, over) = (inside(&letters), inside(&rect));
            // Points beside an edge of a letter or of the rectangle are left out.
            if lettered != [true; 4] || over != [over[0]; 4] {
                continue;
            }
            assert_eq!(covers(&area, p), !over[0], "frame {i}, {p:?}");
            counts[usize::from(over[0])] += 1;
        }
        assert!(counts[0] > 0 && counts[1] > 0, "frame {i}: {counts:?}");
    }
}

proptest! {
    #![proptest_config(config())]

    /// That `.ai` with its mask of linked areas damaged (its groups, text paths, rendering mode and characters), alone or in
    /// a compound path: read, with the frames of every thread in the document, or refused.
    #[test]
    fn ps_form_ai_linked_areas_used_as_a_mask_never_panic(compound in any::<bool>(), cut in 0usize..500, edits in prop::collection::vec((0usize..500, prop::sample::select(vec!['0', '1', '7', '-', '.', ' ', '\n', '(', ')', '\\', 'T', 'p', 'P', 'O', 'o', 'r', 'x', 'q', 'Q', 'u', 'U', 'W', 'm', 'L', 'n'])), 0..12)) {
        let mask = if compound { linked_compound_mask() } else { linked_mask() };
        let text = linked_areas_ai(&mutate_text(&mask, cut, &edits));
        let mut threads = vec![];
        survive("PostScript-form .ai with a damaged mask of linked areas", || {
            let doc = vectorcraft_engine::cmd::fileio::load("x.ai", text.as_bytes()).ok()?.doc;
            let is_type = |id| matches!(doc.node(id).map(|n| &n.kind), Some(vectorcraft_doc::NodeKind::Text(_)));
            threads = doc.text_threads.iter().map(|t| (t.len(), t.iter().filter(|id| is_type(**id)).count())).collect();
            Some(doc)
        })?;
        for (listed, found) in threads {
            prop_assert!(listed >= 2 && found == listed, "a thread of {listed} frames with {found} in the document");
        }
    }

    /// That `.ai` with its linked areas damaged (their text paths, frames and characters): read, or
    /// refused.
    #[test]
    fn ps_form_ai_linked_areas_never_panic(cut in 0usize..400, edits in prop::collection::vec((0usize..400, prop::sample::select(vec!['0', '1', '-', '.', ' ', '\n', '(', ')', '\\', 'T', 'p', 'P', 'O', 'o', 'x', 'X', 'm', 'L', 'n'])), 0..12)) {
        let text = linked_areas_ai(&mutate_text(LINKED_AREAS, cut, &edits));
        survive("PostScript-form .ai with damaged linked areas", || vectorcraft_engine::cmd::fileio::load("x.ai", text.as_bytes()).ok().map(|l| l.doc))?;
    }
}

/// An operand of a layer's options (`Lb`): a flag, a colour index or component, a percentage, or
/// anything else.
fn arb_layer_operand() -> impl Strategy<Value = String> {
    prop_oneof![Just("0".to_string()), Just("1".to_string()), (-2i32..300).prop_map(|v| v.to_string()), arb_num()]
}

/// A coordinate of a guide path: the ends of the canvas around the template box's centre (100 50),
/// the edges of the artboards, near them, or anything else.
fn arb_guide_coord() -> impl Strategy<Value = String> {
    prop_oneof![
        prop::sample::select(vec!["-8091.5", "8291.5", "-8141.5", "8241.5", "0", "50", "100", "200", "-8091.505", "8291.5001", "1e308"])
            .prop_map(str::to_string),
        arb_num(),
    ]
}

/// A value of a `/Document` setting: a number of any type, several numbers, a string or a
/// dictionary.
fn arb_ai_setting() -> impl Strategy<Value = String> {
    prop_oneof![
        (arb_num(), prop::sample::select(vec!["/Int", "/Real", "/Bool", "/String", ""])).prop_map(|(n, t)| format!("{n} {t}")),
        (arb_num(), arb_num()).prop_map(|(a, b)| format!("{a} {b} /RealPoint\n%_")),
        Just("(text) /String".to_string()),
        Just("/Dictionary :\n%_1 /Int (x) ,\n%_;\n%_".to_string()),
    ]
}

/// The operators, operands and section comments of hostile editing data.
fn arb_ai_token() -> impl Strategy<Value = String> {
    prop_oneof![
        arb_num(),
        prop::sample::select(vec![
            "m",
            "l",
            "L",
            "c",
            "C",
            "v",
            "V",
            "y",
            "Y",
            "h",
            "H",
            "N",
            "n",
            "F",
            "f",
            "S",
            "s",
            "B",
            "b",
            "W",
            "(b) *",
            "(N) *",
            "(S) *",
            "-8091.5 50 m 8291.5 50 L (N) *",
            "u",
            "U",
            "*u",
            "*U",
            "q",
            "Q",
            // Several clipping paths in one clipping group or layer clip to their intersection (AI7 spec §5.6.2), each
            // nesting a clipping group.
            "0 0 m 9 0 L 9 9 L h W n 1 1 m 8 1 L 8 8 L h W f",
            "q 0 0 m 9 0 L 9 9 L h W n 1 1 m 8 1 L 8 8 L h W n 0 0 m 5 5 L 0 5 L f Q",
            "u 0 0 m 9 0 L 9 9 L h W n 1 1 m 8 1 L 8 8 L h W n U",
            "q 0 0 m 9 0 L 9 9 L h W n 0 0 m 9 0 L 9 9 L h W n 0 0 m 9 0 L 9 9 L h W n 0 0 m 9 0 L 9 9 L h W n 0 0 m 9 0 L 9 9 L h W n 0 0 m 9 0 L 9 9 L h W n 0 0 m 9 0 L 9 9 L h W n 0 0 m 9 0 L 9 9 L h W n",
            "LB",
            "Lb",
            "Ln",
            "(name) Ln",
            "\n%AI5_BeginLayer\n1 1 1 1 0 1 1 79 128 255 Lb\n",
            "Mb",
            "Mv",
            "Md",
            "ME",
            "Mi",
            "MB",
            "g",
            "G",
            "k",
            "K",
            "x",
            "X",
            "Xa",
            "XA",
            "Xx",
            "XX",
            "(Ink) 0.5 x",
            "O",
            "R",
            "XR",
            // A path's note and Show Center (version 7 §5.3.1, §12).
            "Ap",
            "1 Ap",
            "\n%AI3_Note: a (note) \n",
            "\n%AI3_Note:\n",
            "\n%AI5_NoteMore:more\n",
            "\n%%Note:old\n",
            // Object tags (version 7 §7).
            "XT",
            "/AdobeURL (https://example.com) XT",
            "/tag () XT",
            "/ (x) XT",
            "(x) (y) XT",
            "w",
            "J",
            "j",
            "M",
            "d",
            "[6 3] 0 d",
            "[]0 d",
            "Xy",
            "2 0.5 1 1 1 Xy",
            "99 -4 Xy",
            "Xw",
            "1 Xw",
            "A",
            "1 A",
            "Ae",
            "XW",
            "1 (style) XW",
            "9 () XW",
            "Bd",
            "(G) 1 3 Bd",
            "Bs",
            "0 0 0 0 1 0 0 2 1 6 50 0 Bs",
            "BD",
            "Bb",
            "1 Bb",
            "BB",
            "2 BB",
            "1 (G) 0 0 0 1 1 0 0 1 0 0 1 Bg",
            "Bg",
            "Bm",
            "1e308 0 0 1e-308 0 0 Bm",
            "Bh",
            "XN",
            "/DeviceCMYK XN",
            "/DeviceGray XN",
            "[ 1 0 0 1 0 0 ] 0 0 2 2 2 2 8 3 1 0 1 0",
            "[ 1 0 0 1 0 0 ] 0 0 3 2 3 2 1 4 1 0 1 0",
            "[ 1 0 0 1 0 0 ] 0 0 99999 99999 99999 99999 1 1 0 0 0 0",
            // A linked image in the version 7 form (§8.2, §8.3): `(path) modified XG`, then `XF`.
            "XG",
            "(a.tif) 0 XG",
            "XF",
            "[ 1 0 0 1 0 0 ] 0 0 2 2 2 2 8 3 0 0 0 0 XF",
            "[ 1e308 0 0 1e308 0 0 ] 0 0 1e6 1e6 1e6 1e6 8 3 0 0 0 0 XF",
            "[",
            "]",
            "/Name",
            "(text)",
            "<ff00>",
            ":",
            ";",
            ",",
            "/ArtDictionary :",
            "/XMLUID : (A_x41_) ; (AI10_ArtUID) ,",
            "(n) /String (AIArtName) ,",
            "/Document :",
            "/Array :",
            "/Dictionary :",
            "0 0 /RealPoint (PositionPoint1) ,",
            "/AI11Text :",
            "0 /StoryIndex ,",
            "1 /FreeUndo ,",
            "6 () XW",
            "\n%_/AI11Text :\n%_0 /StoryIndex ,\n%_;\n",
            "/SymbolInstance :",
            "/Binary : /ASCII85Decode ,",
            "/AI11TextDocument : /ASCII85Decode ,",
            "~>",
            "p",
            "P",
            "(Dots) 0 0 1 1 0 0 0 0 0 [1 0 0 1 0 0] p",
            "(Dots) 0 0 1 1 0 0 0 0 0 [0 0 0 0 1e308 0] P",
            "Xk",
            "XK",
            "0 0 0 1 (Global) 0.4 0 Xk",
            "1 0.5 0 (Global) 0 1 XK",
            "E",
            "\n%AI3_BeginPattern: (Dots)\n(Dots) 0 0 6 6\n",
            "\n%AI3_EndPattern\n",
            "To",
            // Legacy type (version 7 §15): text objects, their paths, attributes and strings.
            "0 To",
            "1 To",
            "2 To",
            "1e308 To",
            "TO",
            "1 0 0 1 10 10 0 Tp",
            "0 0 0 0 1e308 -1e308 1e308 Tp",
            "-1 0 0 -1 5 5 99.5 Tp",
            "TP",
            "/_Helvetica 12 9 3 Tf",
            "/_ 1e308 Tf",
            "-5 Tf",
            "(H\\351llo\\r) Tx",
            "(\\r) TX",
            "() Tj",
            "(x) Tx",
            "(\\t) 1 TS",
            "() /x TS",
            "Te",
            "0 0 1e308 -1e308 Te",
            "TM",
            "7 Tr",
            "4 Tr",
            "9 Tr",
            "4.5 Tr",
            "*w",
            "*W",
            "-1e308 Ts",
            "1e308 0 Tz",
            "1e308 Tt",
            "0 TA",
            "1e308 -1e308 Tl",
            "9 Ta",
            "1e308 -1e308 1e308 Ti",
            "0 1 Tk",
            "-1e308 0 1e308 TC",
            "1e308 -1 5 TW",
            "/x 100 200 TW",
            "1 Tq",
            "7 Tq",
            "1 TV",
            "7 TV",
            "1 Tv",
            "/x Tv",
            "1 Ty",
            "1e308 Ty",
            "1 TY",
            "(x) TY",
            "3 Tg",
            "1e308 Tg",
            "1 1 1e308 -1e308 4e9 Th",
            "1 1 (2) 3 4 Th",
            "36 2 Xb",
            "Xb",
            "0 0 4 1e308 Xe",
            "0 0 2 -1e308 Xe",
            "0 0 3 72 Xe",
            "0 0 1e308 72 Xe",
            "(x) /y Xe",
            "XB",
            "[39/quotesingle 128/Euro/eacute/nosuch 300/x TE",
            "[1e308/a -1/b TE",
            "\n%AI3_BeginEncoding: _Helvetica Helvetica\n[/_Helvetica/Helvetica 0 0 1 TZ\n%AI3_EndEncoding AdobeType\n",
            "\n%AI3_BeginEncoding:\n",
            "[ 39/quotesingle 1e308/a -1/b 200/eacute\n/_Helvetica/Helvetica 0 0 1 [0.5 1e308] TZ",
            "/_ 0 TZ",
            "[ ] ] [ /a /b (c) TZ",
            "\n%AI3_EndEncoding AdobeType\n",
            "\n%%BeginEncoding: _x x\n[ 39/grave\n/_x/x 0 1 TZ\n%%EndEncoding\n",
            "800 Ar",
            "frobnicate",
            "\n%AI5_BeginLayer\n",
            "\n%AI5_EndLayer--\n",
            "\n%_",
            "\n%AI5_BeginRaster\n",
            "\n%AI5_EndRaster\n",
            "\n%_%AI5_BeginRaster\n",
            "\n%_%AI5_EndRaster\n",
            "\n%%BeginData: 12\rXI\n",
            // Image operands past 2^25 pixels, of odd 1-bit rows, and past the hard limits: as
            // many pixels as a u32 side allows, more samples than the bytes allowed, sizes that
            // overflow when multiplied out, and a matrix that maps the box to nothing.
            "[1 0 0 1 0 0] 0 0 6000 6000 6000 6000 1 1 0 0 1 0 4 4 0 0 ",
            "[1 0 0 1 0 0] 0 0 17 13 17 13 1 1 0 0 1 0 4 4 0 0 ",
            "[1 0 0 1 0 0] 0 0 9 9 65536 32769 1 1 0 0 1 0 4 4 0 0 ",
            "[1 0 0 1 0 0] 0 0 9 9 23171 23171 8 4 1 0 1 0 4 4 0 0 ",
            "[1 0 0 1 0 0] 0 0 9 9 4294967295 4294967295 8 4 1 0 1 0 4 4 0 0 ",
            "[1 0 0 1 0 0] 0 0 9 9 1e308 1e308 8 3 1 0 0 0 4 4 0 0 ",
            "[0 0 0 0 0 0] 0 0 9 9 46341 46341 1 1 0 0 1 0 4 4 0 0 ",
            "\n%%EndData\n",
            "\n%AI5_BeginGradient: (G)\n",
            "\n%AI14_BeginSymbol\n",
            "\n%AI10_EndSymbol\n",
            "\n%AI17_Begin_Content_if_version_gt:24 4\n",
            "\n%AI17_Alternate_Content\n",
            "\n%AI17_End_Versioned_Content\n",
            "\n%AI3_Cropmarks: 0 0 1e308 -1e308\n",
            "\n%AI5_ArtSize: 0 0\n",
            "\n%AI9_ColorModel: 2\n",
            "\n%AI5_BeginPlace\n",
            "\n%AI26_BeginPlacedObjectPreview\n",
            "\n%AI26_BeginPlacedObjectPreview\n2 1 8 32 17 abcdefgh",
            "\n%AI26_BeginPlacedObjectPreview\n4096 4096 1e9 32 17 ",
            "\n%AI26_EndPlacedObjectPreview\n",
            "[1 0 0 -1 0 0] 0 0 2 1 4 4 0 (a.png) `",
            "[1e308 0 0 1e308 0 0] 0 0 -1e308 1e308 4 4 0 (a.png) `",
            "\n%_/ArtDictionary :\n%_2 /Int (AI11 PlacedPDFPageIndex) ,\n%_4 /Int (AI11 PlacedPDFCropTo) ,\n%_;\n%_\n",
            "\n%_/ArtDictionary :\n%_-1e308 /Real (AI11 PlacedPDFPageIndex) ,\n%_99 /Int (AI11 PlacedPDFCropTo) ,\n%_;\n%_\n",
            "\n%_/ArtDictionary :\n%_(2) /String (AI11 PlacedPDFPageIndex) ,\n%_5 /Int (AI11 PlacedPDFCropTo) ,\n%_;\n%_\n",
            // Image Trace objects: a source image on `%_` lines with its options, one with hostile
            // options, the drawn art's counts, and the plug-in's `XP`.
            "\n%_u\n%_[1 0 0 1 0 0] 0 0 1 1 1 1 8 3 0 0 0 0 XI\n%FF0000\n%_U\n%_/ArtDictionary :\n%_/Dictionary :\n\
             %_0 /Int (adobe/vectorize/mode) ,\n%_; (adobe/vectorize/options) ,\n%_;\nu 0 0 m 5 5 L f U\n(Adobe Vectorized Object) 1 0 0 XP\n",
            "\n%_u\n%_U\n%_/ArtDictionary :\n%_/Dictionary :\n%_1e308 /Int (adobe/vectorize/mode) ,\n%_-1 /Real (adobe/vectorize/ip/PathFidelity) ,\n\
             %_1 /Bool (adobe/vectorize/output/shouldIgnoreColors) ,\n%_/Array :\n%_/Array :\n%_-1e308 /Int ,\n%_; ,\n%_; (adobe/vectorize/output/ignoreColors) ,\n\
             %_; (adobe/vectorize/options) ,\n%_;\n",
            "\n%_/ArtDictionary :\n%_/Dictionary : /NotRecorded ,\n%_1e308 /Int (adobe/vectorize/statistics/pathcount) ,\n%_; (adobe/vectorize/statistics) ,\n%_;\n",
            "\n(Adobe Vectorized Object) 1 0 0 XP\n",
            "\n%AI28_BeginPlacedRelativePath\n",
            "\n%AI28_BeginPlacedRelativePath\n(src/)\n%AI28_EndPlacedRelativePath\n",
            "\n%AI28_BeginPlacedRelativePath\n(..\\\\..\\\\art\\\\)\n%AI28_EndPlacedRelativePath\n",
            "\n%AI28_BeginPlacedRelativePath\n(C:\\\\x\\001)\n%AI28_EndPlacedRelativePath\n",
            "\n%_%AI28_BeginPlacedRelativePath\n%_(src/)\n%_%AI28_EndPlacedRelativePath\n",
            "\n%AI28_EndPlacedRelativePath\n",
            "`",
            "~",
            // The version 7 form (§16): an 11-value `` ` `` with no `%AI5_BeginPlace`, its file
            // linked or included whole, a nested document and counted data in that.
            "[1 0 0 1 10 20] 10 20 50 50 (a.eps) `",
            "[0 0 0 0 0 0] 0 0 0 0 (a.eps) `",
            "\n%%IncludeFile: a.eps\n",
            "\n%%BeginDocument: a.eps\n",
            "\n%%EndDocument\n",
            "\n%%BeginData: 14 Binary Bytes\n",
            "\n%%BeginBinary: 99999999999\n",
            "\n%%BeginData: 3 Hex Lines\n",
            // A placed EPS file's bytes included in the data: one drawn, one with a box it can't
            // take, one on `%_` lines.
            "\n%%BeginDocument: a.eps\n%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 9 9\n0 0 1 setrgbcolor 0 0 9 9 rectfill\n%%EndDocument\n",
            "\n%%BeginDocument: a.eps\n%!PS\n%%BoundingBox: 0 0 1e308 -5\n%%EndDocument\n",
            "\n%_%%BeginDocument: a.eps\n%_%!PS\n%_0 0 9 9 rectfill\n%_%%EndDocument\n",
            "[1 0 0 1 0 0] 0 0 1e308 1e308 4 4 0 (a.eps) `",
            "\n%AI5_EndPlace\n",
            "Xm",
            "50 -50 -100 -100 5000 -2000 Xm",
            "0 0 0 0 1e308 -1e308 Xm",
            "Xd",
            "0 1 Xd",
            "1 0 Xd",
            "XD",
            "(00800080) Xt 0 XD",
            "X!",
            "/Mesh X!",
            "/End X!",
            "X#",
            "(DeviceRGB) /CS X#",
            "[0 0] /P X#",
            "[1 0 0 1 0 0 10 10 12 10 1 8 10 1] /N X#",
            "[1e308 -1e308 0] /N X#",
            "0 /E X#",
            "[2 2] /Size X#",
            "/Cartesian /Type X#",
            "[1 1] /P X#",
            "(Adobe Path Blends) 1 0 92 XP",
            "(Adobe Path Blends) 1 0 999999 XP",
            "(Adobe Deform Plugin) 1 0 0 XP",
            "%_/ArtDictionary :\n%_131073 /Int (AIDeformOptionsKey) ,\n%_X=\n",
            "%_X+\n%_ (AIDeformArtKey) ,\n%_2 /Int (AIDeformStyle) ,\n%_;\n",
            "%_1 /Int (AIDeformStyle) ,\n%_9 /Int (DeformStyle) ,\n%_1e308 /Real (DeformValue) ,\n%_;\n",
            "%_1 /Bool (AIDeformEditModeKey) ,",
            "[1e308 1e308] /Size X#",
            "\n%44434241010000000000000000000000\n",
            "\n%0200000041000000000000000000000000000000\n",
            "\n%4G\n",
            "%_/ArtDictionary :\n%_(A) /String (ShapeBlendPathID) ,\n%_(K) /String (ShapeBlendPathType) ,\n%_;\n",
            "%_/ArtDictionary :\n%_(S) /String (ShapeBlendPathType) ,\n%_;\n",
            "9 () XW",
            "\n%AI9_BeginArtStyles\n",
            "\n%AI9_EndArtStyles\n",
            "\n%AI9_BeginArtStyleList\n",
            "\n%AI9_EndArtStyleList\n",
            "(style)\n",
            "(st\\)y(le)\n",
            "(\\303\\251",
            "(style) XW",
            "1 () XW",
            "6 (style) XW",
            "7 (style) XW",
            "-1 (style) XW",
            "1e308 (style) XW",
            "1 (Caf\\351) XW",
            "/KnownStyle :",
            "(style) /Name ,",
            "/ActiveStyle :",
            "/CompoundFilter :",
            "/BasicFilter :",
            "(Stroke Style Filter) 0 0 /Filter ,",
            "(Fill Style Filter) 0 0 /Filter ,",
            "(Adobe Outer Glow) 1 0 /Filter ,",
            "(Adobe Drop Shadow) 1 0 /Filter ,",
            "(PSAdapter_plugin_BsRl) 1 0 /Filter ,",
            "/Binary : /ASCII85Decode ,",
            "/Binary : /ASCII85Decode ,\n%!!!!\"z~>\n; (data) ,",
            "\n%zzzz~>\n",
            "; (data) ,",
            "8 /Int (dataSize) ,",
            "8 /Real (dataSize) ,",
            "(Adobe Pathfinder) 1 0 /Filter ,",
            "0 /Int (Command) ,",
            "0.5 /Real (Mix) ,",
            "(Op) /UnicodeString (DisplayString) ,",
            "(Adobe Transform) 1 0 /Filter ,",
            "(Adobe Free Distort) 1 0 /Filter ,",
            "(Adobe Punk and Bloat) 1 0 /Filter ,",
            "(Adobe Roughen) 1 0 /Filter ,",
            "(Adobe Scribble and Tweak) 1 0 /Filter ,",
            "(Adobe Twirl) 1 0 /Filter ,",
            "(Adobe Zigzag) 1 0 /Filter ,",
            "1e308 /Real (scaleH_Factor) ,",
            "-1e308 /Real (rotate_Radians) ,",
            "1000 /Int (numCopies) ,",
            "8 /Int (pinPoint) ,",
            "0 /Bool (scaleLines) ,",
            "0 /Bool (transformPatterns) ,",
            "0 /Real (src0h) ,",
            "1e-300 /Real (src1h) ,",
            "-1 /Real (src2v) ,",
            "1e308 /Real (dst3v) ,",
            "-200 /Real (d_factor) ,",
            "3600 /Real (angle) ,",
            "1 /Real (absoluteness) ,",
            "100 /Real (ridges) ,",
            "1e4 /Real (amount) ,",
            "0 /Bool (anch) ,",
            "(Adobe Inner Glow) 1 0 /Filter ,",
            "(Adobe Fuzzy Mask) 1 0 /Filter ,",
            "(Adobe PSL Gaussian Blur) 1 0 /Filter ,",
            "(Adobe Round Corners) 1 0 /Filter ,",
            "(Adobe Scribble Fill) 1 0 /Filter ,",
            "(Chain Style Filter) 0 0 /Filter ,",
            "/Dictionary : /NotRecorded ,",
            "; /Dict ;",
            "2.5 /Int (blnd) ,",
            "99 /Int (csrc) ,",
            "1e308 /Int (gtyp) ,",
            "1 /Int (gtyp) ,",
            "-13 /Real (vert) ,",
            "14 /Real (Radius) ,",
            "-1e308 /Real (radius) ,",
            "67 /Real (Angle) ,",
            "0.17 /Real (Scribbliness) ,",
            "1e308 /Real (Spacing) ,",
            "(x) /String (note) ,",
            "1 /Bool (usePSLBlur) ,",
            "16 /Int (Adobe Effect Expand Before Version) ,",
            "/FillStyle : 0 O\n0 0 0 0 1 0 0 Xa\n0 1 Xd\n/Def ;\n (sclr) ,",
            "/FillStyle : 0 O\nBb\n2 (G) 0 0 0 1 1 0 0 1 0 0 Bg\n0 BB\n/Def ;\n (gclr) ,",
            "(sclr) ,",
            "(Adobe Offset Path) 1 0 /Filter ,",
            "(Adobe Outline Type) 1 0 /Filter ,",
            "(Adobe Outline Stroke) 1 0 /Filter ,",
            "(Chain Style Filter) 0 0 /Filter ,",
            "-1e308 /Real (ofst) ,",
            "1e999 /Real (ofst) ,",
            "2 /Int (jntp) ,",
            "7 /Int (jntp) ,",
            "NaN /Real (mlim) ,",
            "(x) /UnicodeString (mlim) ,",
            "0 /Visible ,",
            "1 /Visible ,",
            "2 /FillOrStroke ,",
            "1 /Bool (BSDashAdj) ,",
            "0.75 /Real (opac) ,",
            "1e308 /Real (blur) ,",
            "1 /Int (csrc) ,",
            "-1e308 /Real (dark) ,",
            "0 /Real ,",
            "; (BSVariableWidthTValuesArray) ,",
            "; (BSCenteredWidthsArray) ,",
            "/StrokeStyle : 0 R",
            "/FillStyle : 0 O",
            "/Def ;",
            "/Execution ;",
            "[5 5] 1e308 d",
            "(Adobe Shape Effects) 1 0 /Filter ,",
            "0 /Visible ,",
            "(Rectangle) /UnicodeString (DisplayString) ,",
            "2 /Int (Shape) ,",
            "1e999 /Int (Shape) ,",
            "1 /Real (Absolute) ,",
            "-1e308 /Real (RelWidth) ,",
            "1e5 /Real (RelHeight) ,",
            "NaN /Real (AbsWidth) ,",
            "0 /Real (AbsHeight) ,",
            "-9 /Real (CornerRadius) ,",
            "1 /Bool (Absolute) ,",
            "-0.5 /Real ,",
            "0.5 /Real ,",
            "1 /Real ,",
            "1e308 /Real ,",
            "1.5 /Real ,",
            "-2 /Real ,",
            "; (BSLeftWidthsArray) ,",
            "; (BSRightWidthsArray) ,",
            "[0.5 1e308 0 0 0 0 1 0 0 1] /N X#",
            "(DeviceGray) /CS X#",
            "\n%\n",
            "\n%AI5_EndPlace\n",
            "\n%%PageTrailer\n",
            "\n%AI14_BeginSymbol\n(S1)\n0 A 0 Xw 0 Ae\n",
            "\n%AI10_EndSymbol\n",
            "\n%AI24_BeginSymbolList\n(S1)\n",
            "\n%AI24_EndSymbolList\n",
            "/SymbolInstance :",
            "(S1) /SymbolRef ,",
            "/RTransformMatrix",
            "5 /Int (AI13PatternRegistrationType) ,",
            "; (AI19SymbolAppearanceMap) ,",
            "; (AI19SymbolOverriddenSymbolMap) ,",
            "1 /Bool (AI19SymbolAppearanceOverride) ,",
            "%_/ArtDictionary :",
            "/Dictionary :",
            "(P1) /String (AI19SymbolIDKey) ,",
            "/GObjRef : (Look) /ArtStyle ; (P1) ,",
        ])
        .prop_map(str::to_string),
    ]
}

/// Text wrap in editing data: an object's dictionary with the wrap options in any order, missing,
/// repeated or of the wrong type, with numbers that aren't finite, nested dictionaries and the kept
/// outline's art; and wraparound groups (`*w` … `*W`), unmatched or nested.
fn arb_ai_wrap_entry() -> impl Strategy<Value = String> {
    let value = prop_oneof![
        arb_num(),
        Just("nan".to_string()),
        Just("inf".to_string()),
        Just("-1e999".to_string()),
        Just("1e-999".to_string()),
        Just("(far)".to_string()),
        Just("/Name".to_string()),
        Just("[ 1 2 ]".to_string()),
    ];
    let ty = prop::sample::select(vec!["/Real", "/Bool", "/Int", "/String", ""]);
    let key = prop::sample::select(vec!["AI11TextWrapOffset", "AI11TextWrapInvert", "AI11TextWrapPath", "AI11TextWrapBeingComputed"]);
    let entry = (value, ty, key).prop_map(|(v, t, k)| format!("%_{v} {t} ({k}) ,"));
    let art = prop::sample::select(vec![
        "%_X=\n%_0 0 m\n%_0 9 L\n%_9 9 L\n%_f\n%_X+\n%_ (AI11TextWrapPath) ,",
        "%_X=\n%_X=\n%_0 0 m\n%_f\n%_X+\n%_ (AI11TextWrapPath) ,",
        "%_X+\n%_ (AI11TextWrapPath) ,",
        "%_/Dictionary :\n%_6 /Real (AI11TextWrapOffset) ,\n%_; (Nested) ,",
        "%_/Dictionary :\n%_1 /Bool (AI11TextWrapInvert) ,",
    ])
    .prop_map(str::to_string);
    let dictionary = prop::collection::vec(prop_oneof![3 => entry, 1 => art], 0..6)
        .prop_map(|entries| format!("\n%_/ArtDictionary :\n{}\n%_;\n%_\n", entries.join("\n")));
    let group = prop::sample::select(vec!["*w", "*W", "*w *w", "*W *W", "*w u", "U *W", "*w 1 To", "TO *W"]).prop_map(str::to_string);
    prop_oneof![2 => dictionary, 1 => group]
}

/// The testkit's sample editing data, compressed as older `.ai` files compress it.
fn ai_sample_compressed() -> Vec<u8> {
    [&b"%AI12_CompressedData"[..], &deflated(&vectorcraft_testkit::ai::sample_data())].concat()
}

/// `data` compressed (zlib).
fn deflated(data: &[u8]) -> Vec<u8> {
    use std::io::Write as _;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

proptest! {
    #![proptest_config(config())]

    /// Art styles with Convert to Shape whose dictionary holds any of its entries, and unknown ones,
    /// as any kind, with any value (huge, tiny, not a number, a string), repeated or left out, shown
    /// or hidden, on a path, a group and type, on the whole object or on its fill.
    #[test]
    fn ai_convert_to_shape_never_panics(
        entries in prop::collection::vec((
            prop::sample::select(vec![
                "Shape", "Absolute", "AbsWidth", "AbsHeight", "RelWidth", "RelHeight", "CornerRadius", "DisplayString", "futureKey",
            ]),
            prop::sample::select(vec!["Int", "Real", "Bool", "UnicodeString", "String"]),
            prop_oneof![
                (-1e4f64..1e4).prop_map(|v| v.to_string()),
                prop::sample::select(vec!["0", "1", "2", "3", "-1", "0.5", "1e-300", "1e308", "-1e308", "1e999", "NaN", "(x)", ""]).prop_map(str::to_string),
            ],
        ), 0..16),
        visible in any::<bool>(),
        on_fill in any::<bool>(),
    ) {
        use vectorcraft_testkit::ai;
        let keys: String = entries.iter().map(|(k, kind, v)| format!("{v} /{kind} ({k}) ,\n")).collect();
        let basic = |name: &str, body: &str| format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n");
        let compound = |name: &str, kids: &[String]| format!("/CompoundFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat());
        let fill = basic("Fill Style Filter", "/FillStyle : 0 O\n0 0 0 0 0 0 1 Xa\n0 1 Xd\n/Def ;\n (FillStyle) ,\n");
        let effect = basic("Adobe Shape Effects", &keys).replacen("1 /Visible", if visible { "1 /Visible" } else { "0 /Visible" }, 1);
        let bare = compound("Chain Style Filter", &[effect.clone(), basic("Conduit Filter", "")]);
        let root = if on_fill {
            compound("Chain Style Filter", &[compound("Stack Style Filter", &[compound("Chain Style Filter", &[fill, effect]), basic("Conduit Filter", "")])])
        } else {
            compound("Chain Style Filter", &[effect, compound("Stack Style Filter", &[fill, basic("Conduit Filter", "")])])
        };
        let styles = format!("%AI9_BeginArtStyles\n/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{root}/KnownStyle :\n(Bare) /Name ,\n/ActiveStyle :\n{bare}%AI9_EndArtStyles\n");
        let hidden = ai::rect(20.0, 20.0, 80.0, 60.0).replace('\n', "\n%_");
        let art = format!(
            "0 Ae\nu\n0 0 1 0 k\n{}f\nU\n%_{hidden}f\n1 (Fx) XW\n0 Ae\nu\n0 0 1 0 k\n{}f\nU\n%_0 Ae\n%_u\n%_{hidden}f\n%_U\n1 (Bare) XW\nu\n/AI11Text :\n1 /FreeUndo ,\n;\n0 0 1 0 k\n{}f\nU\n1 (Fx) XW\n",
            ai::rect(20.0, 20.0, 80.0, 60.0),
            ai::rect(20.0, 20.0, 80.0, 60.0),
            ai::rect(100.0, 20.0, 180.0, 60.0)
        );
        let data = ai::editing_data(200.0, 100.0, &format!("{styles}{}", ai::layer("L", &art)));
        survive("Convert to Shape art style", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        let eps = ai::eps(data.as_bytes(), ai::page_ps());
        survive("Convert to Shape art style in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
    }

    /// Hostile editing data in Illustrator EPS and `.ai` files: operators in any order with any
    /// operands, sections and dictionaries left open, images of any size.
    #[test]
    fn ai_hostile_editing_data_never_panics(tokens in prop::collection::vec(prop_oneof![8 => arb_ai_token(), 1 => arb_ai_wrap_entry()], 0..80)) {
        use vectorcraft_testkit::ai;
        let data = ai::editing_data(200.0, 100.0, &format!("%AI5_BeginLayer\n1 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n(L) Ln\n{}\nLB\n", tokens.join(" ")));
        survive("hostile editing data", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        survive("hostile editing data, type as outlines", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], true, false, 1.0).unwrap().0))?;
        survive("hostile editing data, trusted", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, true, 1.0).unwrap().0))?;
        // A PDF part read from a user space of 10 points a unit: the layers are read in its units and scaled.
        survive("hostile editing data in units of 10 points", || {
            Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(2000.0, 1000.0), vec![], false, false, 10.0).unwrap().0)
        })?;
        let eps = ai::eps(data.as_bytes(), ai::page_ps());
        survive("hostile editing data in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
        // An EPS whose page is its art's box, not its artboard: what prints outside it is compared too.
        let boxed = ai::eps(data.replace("%AI3_Cropmarks: 0 0 200 100", "%AI3_Cropmarks: -50 -50 300 200").as_bytes(), ai::page_ps());
        survive("hostile editing data in an EPS of its art's box", || vectorcraft_engine::cmd::fileio::load("x.eps", &boxed).ok().map(|l| l.doc))?;
    }

    /// A group with an Effect › Pathfinder style whose dictionary is hostile: any `Command`, keys of
    /// any type and value (missing, repeated, unknown, not finite), shown or hidden, the style cut
    /// short anywhere; in editing data, an EPS and a `.ai`. The dictionary may also start with every
    /// Trap setting at the value read, and any `Mix` and Pathfinder Options. A `Command` other than 0
    /// to 11 never becomes a live effect, a live Soft Mix's Mixing Rate is a number from 1 to 100, and
    /// a live effect's precision is from 0.001 to 10.
    #[test]
    fn ai_pathfinder_styles_never_panic(
        command in prop_oneof![(-3i64..16).prop_map(|c| c.to_string()), Just("11".to_string()), arb_num()],
        defaults in any::<bool>(),
        bare in any::<bool>(),
        mix in prop_oneof![arb_num(), prop::sample::select(vec!["0.5", "0.3", "0.01", "0.0099", "1", "1.0001", "NaN", "1e999"]).prop_map(str::to_string)],
        // Remove Redundant Points and Divide and Outline Will Remove Unpainted Artwork.
        switches in (0u8..3, 0u8..3),
        precision in prop_oneof![
            arb_num(),
            (0.0f64..4_000.0).prop_map(|v| v.to_string()),
            prop::sample::select(vec!["10", "0.35", "0.3528", "3527.7778", "3528", "-1", "NaN", "1e999"]).prop_map(str::to_string),
        ],
        keys in prop::collection::vec(
            (
                prop::sample::select(vec!["Mix", "Precision", "RemovePoints", "ExtractUnpainted", "ConvertCustom", "TrapTint", "TrapThickness", "Command", "Extra"]),
                prop::sample::select(vec!["Int", "Real", "Bool", "String"]),
                arb_num(),
            ),
            0..16,
        ),
        hidden in any::<bool>(),
        cut in 0usize..4_000,
    ) {
        use vectorcraft_testkit::ai;
        let (points, unpainted) = switches;
        let options = if defaults {
            format!(
                "1 /Bool (ConvertCustom) ,\n{unpainted} /Bool (ExtractUnpainted) ,\n{mix} /Real (Mix) ,\n\
                 {precision} /Real (Precision) ,\n{points} /Bool (RemovePoints) ,\n\
                 1 /Real (TrapAspect) ,\n0 /Bool (TrapConvertCustom) ,\n1 /Real (TrapMaxTint) ,\n0 /Bool (TrapReverse) ,\n0.25 /Real (TrapThickness) ,\n\
                 0.4 /Real (TrapTint) ,\n0.05 /Real (TrapTintTolerance) ,\n"
            )
        } else {
            String::new()
        };
        // With every option there, the random keys are left out half the time, so the style can be read.
        let keys = if defaults && bare { &keys[..0] } else { &keys[..] };
        let dict: String = keys.iter().map(|(k, kind, v)| format!("{v} /{kind} ({k}) ,\n")).collect();
        let dict = format!("{options}{dict}");
        let styles = format!(
            "%AI9_BeginArtStyles\n/KnownStyle :\n(PF) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /BasicFilter :\n(Adobe Pathfinder) 1 0 /Filter ,\n{} /Visible ,\n/Dictionary : /NotRecorded ,\n{command} /Int (Command) ,\n{dict}; /Dict ;\n /Part ,\n\
             /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n;\n /Part ,\n;\n\
             %AI9_EndArtStyles\n",
            u8::from(!hidden)
        );
        let styles: String = styles.chars().take(cut.max(1)).collect();
        let group = "0 Ae\nu\n1 0 0 1 0 0 Xa\n10 10 m\n10 60 L\n80 60 L\n80 10 L\nf\nU\n\
                     %_0 Ae\n%_u\n%_1 0 0 1 0 0 Xa\n%_10 10 m\n%_10 50 L\n%_50 50 L\n%_50 10 L\n%_f\n%_0 0 1 0 0 0 1 Xa\n%_40 20 m\n%_40 60 L\n%_80 60 L\n%_80 20 L\n%_f\n%_U\n1 (PF) XW\n";
        let data = ai::editing_data(200.0, 100.0, &format!("{styles}{}", ai::layer("L", group)));
        let live = command.parse::<f64>().is_ok_and(|c| (0.0..=11.0).contains(&c) && c.fract() == 0.0);
        let check = |d: Option<Document>| {
            if let Some(d) = &d {
                d.walk(|n| {
                    let effects = &n.appearance.effects;
                    assert!(live || !effects.iter().any(|e| e.id.starts_with("pathfinder.")), "Command {command}: {effects:?}");
                    for e in effects.iter().filter(|e| e.id == "pathfinder.softMix") {
                        let rate = e.params.get("mixingRate").and_then(Value::as_f64);
                        assert!(rate.is_some_and(|r| (1.0..=100.0).contains(&r)), "Mix {mix}: {effects:?}");
                    }
                    for p in effects.iter().filter(|e| e.id.starts_with("pathfinder.")).filter_map(|e| e.params.get("precision")) {
                        assert!(p.as_f64().is_some_and(|p| (0.001..=10.0).contains(&p)), "Precision {precision}: {effects:?}");
                    }
                });
            }
            d
        };
        survive("hostile Pathfinder style", || check(Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0)))?;
        let eps = ai::eps(data.as_bytes(), ai::page_ps());
        survive("hostile Pathfinder style in an EPS", || check(vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc)))?;
        let file = ai::ai(data.as_bytes(), ai::page_pdf());
        survive("hostile Pathfinder style in a .ai", || check(vectorcraft_engine::cmd::fileio::load("x.ai", &file).ok().map(|l| l.doc)))?;
    }

    /// Art styles with Offset Path, Outline Object and Outline Stroke, in any order, shown or hidden,
    /// whose dictionaries hold any of Offset Path's entries and unknown ones, as any kind, with any
    /// value (huge, tiny, not a number, a string), repeated or left out, on the whole object, a fill
    /// or a stroke, of a path, a group and type.
    #[test]
    fn ai_path_effects_never_panic(
        effects in prop::collection::vec((
            prop::sample::select(vec!["Adobe Offset Path", "Adobe Outline Type", "Adobe Outline Stroke"]),
            prop::collection::vec((
                prop::sample::select(vec!["ofst", "jntp", "mlim", "width", "DisplayString"]),
                prop::sample::select(vec!["Int", "Real", "Bool", "UnicodeString"]),
                prop_oneof![
                    (-2e5f64..2e5).prop_map(|v| v.to_string()),
                    prop::sample::select(vec!["0", "1", "2", "3", "-1", "0.5", "1e-300", "1e308", "-1e308", "1e999", "NaN", "(x)", ""]).prop_map(str::to_string),
                ],
            ), 0..6),
            any::<bool>(),
        ), 0..5),
        target in 0..3usize,
    ) {
        use vectorcraft_testkit::ai;
        let basic = |name: &str, body: &str| format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n");
        let compound = |name: &str, kids: &[String]| format!("/CompoundFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat());
        let filters: Vec<String> = effects
            .iter()
            .map(|(name, entries, visible)| {
                let keys: String = entries.iter().map(|(k, kind, v)| format!("{v} /{kind} ({k}) ,\n")).collect();
                basic(name, &keys).replacen("1 /Visible", if *visible { "1 /Visible" } else { "0 /Visible" }, 1)
            })
            .collect();
        let fill = basic("Fill Style Filter", "/FillStyle : 0 O\n0 0 0 0 0 0 1 Xa\n0 1 Xd\n/Def ;\n (FillStyle) ,\n");
        let stroke = basic("Stroke Style Filter", "/StrokeStyle : 0 R\n0 0 0 0 0 0 1 XA\n0 J 0 j 4 w 10 M []0 d0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n");
        let conduit = basic("Conduit Filter", "");
        let chain = |item: String| compound("Chain Style Filter", &[filters.concat(), item, filters.concat()]);
        let root = match target {
            0 => compound("Chain Style Filter", &[filters.concat(), compound("Stack Style Filter", &[stroke, fill, conduit])]),
            1 => compound("Chain Style Filter", &[compound("Stack Style Filter", &[stroke, chain(fill), conduit])]),
            _ => compound("Chain Style Filter", &[compound("Stack Style Filter", &[chain(stroke), fill, conduit])]),
        };
        let styles = format!("%AI9_BeginArtStyles\n/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{root}%AI9_EndArtStyles\n");
        let hidden = ai::rect(20.0, 20.0, 80.0, 60.0).replace('\n', "\n%_");
        let art = format!(
            "0 Ae\nu\n0 0 1 0 k\n{}f\nU\n%_{hidden}f\n1 (Fx) XW\n0 Ae\nu\n0 0 1 0 k\n{}f\nU\n%_0 Ae\n%_u\n%_{hidden}f\n%_U\n1 (Fx) XW\nu\n/AI11Text :\n1 /FreeUndo ,\n;\n0 0 1 0 k\n{}f\nU\n1 (Fx) XW\n",
            ai::rect(20.0, 20.0, 80.0, 60.0),
            ai::rect(20.0, 20.0, 80.0, 60.0),
            ai::rect(100.0, 20.0, 180.0, 60.0)
        );
        let data = ai::editing_data(200.0, 100.0, &format!("{styles}{}", ai::layer("L", &art)));
        survive("Path effect art style", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        let eps = ai::eps(data.as_bytes(), ai::page_ps());
        survive("Path effect art style in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
    }

    /// Art styles with a Distort & Transform effect (Transform, Free Distort, Pucker & Bloat, Roughen,
    /// Tweak, Twist, Zig Zag) whose dictionary holds any of its entries, and unknown ones, as any kind,
    /// with any value (huge, tiny, not a number, a string), repeated or left out, on a path, on type and
    /// on a group nested any number of levels around a curved path, stroked or not, on the whole object
    /// or on its fill.
    #[test]
    fn ai_distort_effects_never_panic(
        name in prop::sample::select(vec![
            "Adobe Transform",
            "Adobe Free Distort",
            "Adobe Punk and Bloat",
            "Adobe Roughen",
            "Adobe Scribble and Tweak",
            "Adobe Twirl",
            "Adobe Zigzag",
        ]),
        entries in prop::collection::vec((
            prop::sample::select(vec![
                "scaleH_Factor", "scaleV_Factor", "scaleH_Percent", "rotate_Radians", "rotate_Degrees", "moveH_Pts", "moveV_Pts",
                "numCopies", "pinPoint", "reflectX", "reflectY", "randomize", "transformObjects", "transformPatterns", "scaleLines",
                "src0h", "src0v", "src1h", "src1v", "src2h", "src2v", "src3h", "src3v", "dst0h", "dst0v", "dst1h", "dst1v", "dst2h",
                "dst2v", "dst3h", "dst3v", "d_factor", "absoluteness", "size", "asiz", "dtal", "roundness", "horz", "vert", "ahor",
                "aver", "anch", "in", "out", "angle", "amount", "relAmount", "ridges", "futureKey",
            ]),
            prop::sample::select(vec!["Int", "Real", "Bool"]),
            prop_oneof![
                (-1e4f64..1e4).prop_map(|v| v.to_string()),
                prop::sample::select(vec!["0", "1", "-1", "0.5", "1e-300", "1e308", "-1e308", "1e999", "NaN", "(x)", ""]).prop_map(str::to_string),
            ],
        ), 0..24),
        on_fill in any::<bool>(),
        depth in 0usize..300,
        stroked in any::<bool>(),
    ) {
        use vectorcraft_testkit::ai;
        let keys: String = entries.iter().map(|(k, kind, v)| format!("{v} /{kind} ({k}) ,\n")).collect();
        let basic = |name: &str, body: &str| format!("/BasicFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{body}; /Dict ;\n /Part ,\n");
        let compound = |name: &str, kids: &[String]| format!("/CompoundFilter :\n({name}) 0 0 /Filter ,\n1 /Visible ,\n{};\n /Part ,\n", kids.concat());
        let fill = basic("Fill Style Filter", "/FillStyle : 0 O\n0 0 0 0 0 0 1 Xa\n0 1 Xd\n/Def ;\n (FillStyle) ,\n");
        let effect = basic(name, &keys);
        let root = if on_fill {
            compound("Chain Style Filter", &[compound("Stack Style Filter", &[compound("Chain Style Filter", &[fill, effect]), basic("Conduit Filter", "")])])
        } else {
            compound("Chain Style Filter", &[compound("Stack Style Filter", &[fill, basic("Conduit Filter", "")]), effect])
        };
        let styles = format!("%AI9_BeginArtStyles\n/KnownStyle :\n(Fx) /Name ,\n/ActiveStyle :\n{root}%AI9_EndArtStyles\n");
        let hidden = ai::rect(20.0, 20.0, 80.0, 60.0).replace('\n', "\n%_");
        let paint = if stroked { "0 0 1 0 K\n2 w\nB\n" } else { "f\n" };
        let curve = format!("0 0 1 0 k\n20 70 m\n20 90 80 90 80 70 c\n80 50 20 50 20 70 c\n{paint}");
        let nested = format!("0 Ae\n{}{curve}{}", "u\n".repeat(depth + 1), "U\n".repeat(depth + 1)).replace('\n', "\n%_");
        let art = format!(
            "0 Ae\nu\n0 0 1 0 k\n{}f\nU\n%_{hidden}f\n1 (Fx) XW\nu\n/AI11Text :\n1 /FreeUndo ,\n;\n0 0 1 0 k\n{}f\nU\n1 (Fx) XW\n\
             0 Ae\nu\n0 0 1 0 k\n{}f\nU\n%_{nested}1 (Fx) XW\n",
            ai::rect(20.0, 20.0, 80.0, 60.0),
            ai::rect(100.0, 20.0, 180.0, 60.0),
            ai::rect(20.0, 50.0, 80.0, 90.0)
        );
        let data = ai::editing_data(200.0, 100.0, &format!("{styles}{}", ai::layer("L", &art)));
        survive("distort art style", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        let eps = ai::eps(data.as_bytes(), ai::page_ps());
        survive("distort art style in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
    }

    /// Layer options (`Lb`) of any number of operands with any values, and guide paths (`(N) *`,
    /// `(S) *`) of any points, among them ones across the whole canvas or from edge to edge of
    /// artboards that overlap or are the same, on layers and sublayers.
    #[test]
    fn ai_layer_options_and_ruler_guides_never_panic(
        options in prop::collection::vec(arb_layer_operand(), 0..17),
        guides in prop::collection::vec((prop::collection::vec((arb_guide_coord(), arb_guide_coord()), 0..5), any::<bool>(), any::<bool>()), 0..12),
        boards in prop::collection::vec(prop::sample::select(vec![[0.0, 100.0, 200.0, 0.0], [0.0, 100.0, 100.0, 0.0], [50.0, 100.0, 200.0, 0.0]]), 0..4),
    ) {
        use vectorcraft_testkit::ai;
        let board = |b: &[f64; 4]| {
            format!(
                "%_/Dictionary :\n%_{} {} /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_{} {} /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n",
                b[0], b[1], b[2], b[3]
            )
        };
        let array: String = boards.iter().map(board).collect();
        let document = format!("%_/Document :\n%_/Dictionary :\n%_/Array :\n{array}%_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n");
        let paths: Vec<String> = guides
            .iter()
            .map(|(points, ruler, sub)| {
                let ops: String = points.iter().enumerate().map(|(i, (x, y))| format!("{x} {y} {}\n", if i == 0 { "m" } else { "L" })).collect();
                let path = format!("{ops}({}) *\n", if *ruler { "N" } else { "S" });
                if *sub { format!("%AI5_BeginLayer\n{} Lb\n(Sub) Ln\n{path}LB\n%AI5_EndLayer--\n", options.join(" ")) } else { path }
            })
            .collect();
        let body = format!("{document}%AI5_BeginLayer\n{} Lb\n(L) Ln\n{}\nLB\n%AI5_EndLayer--\n", options.join(" "), paths.concat());
        let data = ai::editing_data(200.0, 100.0, &body).replacen("%%EndComments", "%AI3_TemplateBox: 100 50 100 50\n%%EndComments", 1);
        survive("layer options and ruler guides", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        survive("layer options and ruler guides in units of 10 points", || {
            Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(2000.0, 1000.0), vec![], false, false, 10.0).unwrap().0)
        })?;
        let eps = ai::eps(data.as_bytes(), ai::page_ps());
        survive("layer options and ruler guides in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
    }

    /// Artboard display options and Document Raster Effects Settings of any type and value, and
    /// header comments (`%%For`, custom colors and their `%%+` lines, `%%TemplateBox`) with any
    /// operands.
    #[test]
    fn ai_document_settings_never_panic(
        boards in prop::collection::vec(prop::collection::vec((prop::sample::select(vec!["DisplayMark", "PAR"]), arb_ai_setting()), 0..4), 0..4),
        raster in prop::collection::vec((prop::sample::select(vec!["dpi.", "mask", "alis", "spot", "padd", "colr"]), arb_ai_setting()), 0..8),
        header in prop::collection::vec(
            (
                prop::sample::select(vec!["%%For:", "%%CMYKCustomColor:", "%%RGBCustomColor:", "%%+", "%%TemplateBox:", "%%DocumentCustomColors:"]),
                prop::collection::vec(prop_oneof![arb_num(), "\\(?[ -~]{0,12}\\)?".prop_map(|s| s)], 0..6),
            ),
            0..10,
        ),
    ) {
        use vectorcraft_testkit::ai;
        let entries = |e: &[(&str, String)]| e.iter().map(|(k, v)| format!("%_{v} ({k}) ,\n")).collect::<String>();
        let array: String = boards
            .iter()
            .enumerate()
            .map(|(i, e)| {
                format!(
                    "%_/Dictionary :\n{}%_{} 100 /RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_{} 0 /RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_; ,\n",
                    entries(e),
                    i * 100,
                    i * 100 + 100
                )
            })
            .collect();
        let document = format!(
            "%_/Document :\n%_/Dictionary :\n%_/Dictionary :\n{}%_; (AI Auto Rasterize) ,\n%_/Array :\n{array}%_; (ArtboardArray) ,\n%_; /NotRecorded ,\n%_;\n",
            entries(&raster)
        );
        let comments: String = header.iter().map(|(c, ops)| format!("{c} {}\n", ops.join(" "))).collect();
        let body = format!("{document}{}", ai::layer("L", &format!("{}f\n", ai::rect(0.0, 0.0, 10.0, 10.0))));
        let data = ai::editing_data(200.0, 100.0, &body).replacen("%%EndComments", &format!("{comments}%%EndComments"), 1);
        survive("document settings", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        let eps = ai::eps(data.as_bytes(), ai::page_ps());
        survive("document settings in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
        // The same comments in the EPS's own header.
        let at = eps.windows(13).position(|w| w == b"%%EndComments").unwrap_or(0);
        let outer = [&eps[..at], comments.as_bytes(), &eps[at..]].concat();
        survive("document settings in an EPS's header", || vectorcraft_engine::cmd::fileio::load("x.eps", &outer).ok().map(|l| l.doc))?;
    }

    /// The testkit's sample damaged, as it is and compressed, in EPS, `.ai` and PDF files.
    #[test]
    fn ai_mutated_sample_never_panics(cut in 0usize..4_000, edits in prop::collection::vec((0usize..4_000, any::<u8>()), 0..12)) {
        use vectorcraft_testkit::ai;
        static PLAIN: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        static PACKED: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        for (what, sample) in [("editing data", PLAIN.get_or_init(ai::sample_data)), ("compressed editing data", PACKED.get_or_init(ai_sample_compressed))] {
            let mut bytes = sample.clone();
            for &(at, b) in &edits {
                let n = bytes.len();
                bytes[at % n] = b;
            }
            bytes.truncate(cut.max(4));
            let file = ai::ai(&bytes, ai::page_pdf());
            survive(what, || vectorcraft_engine::cmd::fileio::load("x.ai", &file).ok().map(|l| l.doc))?;
            let file = ai::pdf(&bytes, ai::page_pdf());
            survive(what, || vectorcraft_engine::cmd::fileio::load("x.pdf", &file).ok().map(|l| l.doc))?;
            let file = ai::eps(&bytes, ai::page_ps());
            survive(what, || vectorcraft_engine::cmd::fileio::load("x.eps", &file).ok().map(|l| l.doc))?;
        }
    }

    /// A filter-gallery effect's settings block in an art style: fields of any key, marker, type and
    /// value, objects nested in objects, any version and `dataSize`, and its ASCII85 lines damaged or cut.
    #[test]
    fn ai_filter_gallery_settings_never_panic(
        fields in prop::collection::vec(arb_settings_field(), 0..8),
        inner in prop::collection::vec(arb_settings_field(), 0..4),
        nesting in 0usize..4,
        version in prop_oneof![Just(1u32), any::<u32>()],
        size in prop_oneof![Just(None), any::<i64>().prop_map(Some)],
        cut in 0usize..600,
        edits in prop::collection::vec((0usize..600, prop::sample::select(vec!['%', '~', '>', 'z', 'v', '!', 'u', '\n', ';', ' '])), 0..6),
    ) {
        use vectorcraft_testkit::ai;
        let object = |body: Vec<u8>| [&b"Objc"[..], &0x8000_0000u32.to_be_bytes(), b"Clss", &(body.len() as u32 + 4).to_be_bytes(), &1u32.to_be_bytes(), &body].concat();
        let mut nested = inner.concat();
        for _ in 0..nesting {
            nested = object(nested);
        }
        let data = [version.to_be_bytes().to_vec(), fields.concat(), nested].concat();
        let lines: String = ascii85(&data).as_bytes().chunks(60).map(|c| format!("%{}\n", String::from_utf8_lossy(c))).collect();
        let size = size.unwrap_or(data.len() as i64);
        let block = mutate_text(&format!("/Binary : /ASCII85Decode ,\n{lines}; (data) ,\n{size} /Int (dataSize) ,\n"), cut, &edits);
        let styles = format!(
            "%AI9_BeginArtStyles\n/KnownStyle :\n(R) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /BasicFilter :\n(PSAdapter_plugin_BsRl) 1 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n{block}; /Dict ;\n /Part ,\n;\n%AI9_EndArtStyles\n"
        );
        let hidden = ai::rect(0.0, 0.0, 10.0, 10.0).replace('\n', "\n%_");
        let art = format!("0 Ae\nu\n0 1 1 0 1 0 0 Xa\n{}f\nU\n%_{hidden}f\n1 (R) XW\n", ai::rect(0.0, 0.0, 10.0, 10.0));
        let data = ai::editing_data(200.0, 100.0, &format!("{styles}{}", ai::layer("L", &art)));
        survive("filter-gallery settings", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        let eps = ai::eps(data.as_bytes(), ai::page_ps());
        survive("filter-gallery settings in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
    }
}

/// A field of a filter-gallery settings descriptor: a key, a marker, a type and a value, each one
/// that is read or anything else.
fn arb_settings_field() -> impl Strategy<Value = Vec<u8>> {
    let key = prop_oneof![prop::sample::select(vec![*b"GEfk", *b"Dtl ", *b"Smth", *b"LghD", *b"Xtra"]), any::<[u8; 4]>()];
    let marker = prop_oneof![Just(0u32), Just(0x2000), Just(0x8000_0000), any::<u32>()];
    let kind = prop_oneof![prop::sample::select(vec![*b"long", *b"doub", *b"bool", *b"LghD", *b"GEft"]), any::<[u8; 4]>()];
    let value = prop_oneof![
        prop::sample::select(vec![b"LDBt".to_vec(), b"BsRl".to_vec(), 8i32.to_be_bytes().to_vec(), vec![1], f64::NAN.to_be_bytes().to_vec()]),
        prop::collection::vec(any::<u8>(), 0..12),
    ];
    (key, marker, kind, value).prop_map(|(k, m, t, v)| [&k[..], &m.to_be_bytes(), &t, &v].concat())
}

// ---------- font files a folder search reads ----------

/// A small font file holding what a folder search reads: an outline table's tag, the `name` and
/// `OS/2` tables of the bundled Source Sans 3 renamed "Findme Sans 3", and an `fvar` table with a
/// weight axis and three named instances (named by name ids 2, 1 and 4).
fn search_font() -> Vec<u8> {
    let font = vectorcraft_testkit::fonts::renamed("Findme Sans 3");
    let be32 = |at: usize| u32::from_be_bytes(font[at..at + 4].try_into().unwrap()) as usize;
    let table = |tag: &[u8; 4]| {
        let n = u16::from_be_bytes([font[4], font[5]]) as usize;
        let r = (0..n).map(|i| 12 + 16 * i).find(|&r| &font[r..r + 4] == tag).unwrap();
        font[be32(r + 8)..be32(r + 8) + be32(r + 12)].to_vec()
    };
    // fvar 1.0: the axis array at 16, one axis of 20 bytes, three instances of 8.
    let mut fvar = vec![];
    for v in [1u16, 0, 16, 2, 1, 20, 3, 8] {
        fvar.extend(v.to_be_bytes());
    }
    fvar.extend(b"wght");
    for v in [100i32, 400, 900] {
        fvar.extend((v << 16).to_be_bytes());
    }
    fvar.extend([0, 0, 1, 0]);
    for (name, weight) in [(2u16, 300i32), (1, 600), (4, 900)] {
        fvar.extend(name.to_be_bytes());
        fvar.extend(0u16.to_be_bytes());
        fvar.extend((weight << 16).to_be_bytes());
    }
    let tables: [(&[u8; 4], Vec<u8>); 4] = [(b"OS/2", table(b"OS/2")), (b"fvar", fvar), (b"glyf", vec![0; 4]), (b"name", table(b"name"))];
    let mut out = 0x0001_0000_u32.to_be_bytes().to_vec();
    for v in [tables.len() as u16, 0, 0, 0] {
        out.extend(v.to_be_bytes());
    }
    let mut offset = 12 + 16 * tables.len();
    for (tag, data) in &tables {
        out.extend(*tag);
        for v in [0, offset as u32, data.len() as u32] {
            out.extend(v.to_be_bytes());
        }
        offset += data.len().next_multiple_of(4);
    }
    for (_, data) in &tables {
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    out
}

/// `font` as a collection of `faces % 5` faces that all read it, whose header gives `faces` as the
/// count.
fn search_collection(font: &[u8], faces: u32) -> Vec<u8> {
    let k = (faces % 5) as usize;
    let base = 12 + 4 * k;
    let mut out = b"ttcf".to_vec();
    out.extend(0x0001_0000_u32.to_be_bytes());
    out.extend(faces.to_be_bytes());
    for _ in 0..k {
        out.extend((base as u32).to_be_bytes());
    }
    // The tables' offsets count from the start of the collection.
    let mut f = font.to_vec();
    let n = u16::from_be_bytes([f[4], f[5]]) as usize;
    for i in 0..n {
        let at = 12 + 16 * i + 8;
        let offset = u32::from_be_bytes(f[at..at + 4].try_into().unwrap()) + base as u32;
        f[at..at + 4].copy_from_slice(&offset.to_be_bytes());
    }
    out.extend(f);
    out
}

/// The fonts a search for "Findme Sans 3" looks for: the face, and a style of the family as if the
/// family were installed.
fn findme_wanted() -> vectorcraft_text::WantedFonts {
    use vectorcraft_text::WantedFont;
    vectorcraft_text::WantedFonts::new(&[
        WantedFont { family: "Findme Sans 3".into(), style: "Regular".into(), installed: None },
        WantedFont { family: "FINDME SANS 3".into(), style: "Black".into(), installed: Some("Findme Sans 3".into()) },
        WantedFont { family: "SourceSans3-Regular".into(), style: "Bold".into(), installed: None },
    ])
}

/// Whether reading `bytes` as a font file a search reads panics.
fn search_reads(what: &str, bytes: &[u8]) -> Result<Vec<usize>, TestCaseError> {
    let dir = vectorcraft_testkit::TempDir::new("font-search-fuzz");
    let path = dir.join("font.ttc");
    std::fs::write(&path, bytes).unwrap();
    catch_quiet(|| findme_wanted().provided_by(&path)).map_err(|e| TestCaseError::fail(format!("{what}: a search reading the file panicked: {e}")))
}

/// The samples the fuzz properties mutate reach the matching: each provides the face it names.
#[test]
fn the_search_font_samples_are_read_whole() {
    let font = search_font();
    assert_eq!(search_reads("font", &font).unwrap(), [0, 2]);
    assert_eq!(search_reads("collection", &search_collection(&font, 3)).unwrap(), [0, 2]);
    // Two faces, and a header that gives seven.
    assert_eq!(search_reads("collection claiming more faces", &search_collection(&font, 7)).unwrap(), [0, 2]);
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn font_files_a_search_reads_never_panic(
        faces in prop::option::of(any::<u32>()),
        cut in prop::option::of(0usize..12_000),
        edits in prop::collection::vec((0usize..12_000, any::<u8>()), 0..12),
    ) {
        let font = search_font();
        let mut bytes = match faces {
            Some(n) => search_collection(&font, n),
            None => font,
        };
        for (at, b) in edits {
            let n = bytes.len();
            bytes[at % n] = b;
        }
        if let Some(cut) = cut {
            bytes.truncate(cut);
        }
        search_reads("mutated font file", &bytes)?;
    }
}

// ---------- scripts checked without running them ----------

/// A script written for these tests, with invented names: directives in both forms, member chains,
/// files, a dialog, menu commands, E4X, an operator and a message to another app.
const SCRIPT_SAMPLE: &str = concat!(
    "#target acme_2-12-en_US\n",
    "#targetengine session\n",
    "//@include \"lib/util.jsxinc\"\n",
    "#includepath \"lib;shared\"\n",
    "var doc = app.activeDocument;\n",
    "var w = new Window(\"dialog { text: 'Tidy' }\");\n",
    "var f = File.saveDialog('Save'); f.open('w'); f.write(doc.acmeName); f.close();\n",
    "app.executeMenuCommand('acmecopyall');\n",
    "var x = <root><item id=\"1\">{doc.acmeName}</item></root>;\n",
    "for each (var i in x..item) { $.writeln(i.@id); }\n",
    "Vec.prototype['+'] = function (o) { return o; };\n",
    "var bt = new BridgeTalk(); bt.target = 'acme'; bt.send();\n",
    "if (item.typename == 'AcmeShape') { alert(/a[/]b/g.test(s) ? 'yes' : \"no\"); }\n",
);

/// The pieces generated scripts are made of.
const SCRIPT_PIECES: &[&str] = &[
    "#target acme",
    "//@include 'a.jsxinc'",
    "#includepath 'x;..'",
    "#engine '$lib'",
    "#pragma",
    "app",
    "activeDocument",
    "selection",
    "var doc = ",
    ".",
    ".acmeItems",
    "(",
    ")",
    "[",
    "]",
    "{",
    "}",
    ";",
    "=",
    "'str'",
    "\"open",
    "/re[/]x/g",
    "/",
    "<a b=\"{v}\">",
    "</a>",
    "<!--",
    ".@",
    "..",
    "`t",
    "=>",
    "\n",
    "\r",
    "\u{2028}",
    "@JSXBIN@",
    "executeMenuCommand",
    "new File(p)",
    "Window(",
    "import",
    "/*",
    "\\",
    "0x1F",
    " ",
];

/// `script.check` with `p`, which mustn't panic, and whose lists keep to their limit.
fn checked(what: &str, p: Value) -> Result<(), TestCaseError> {
    let r = catch_quiet(|| no_panic(vectorcraft_engine::Session::new().execute("script.check", &p)))
        .map_err(|e| TestCaseError::fail(format!("{what}: script.check panicked: {e}")))?;
    if let Ok(r) = r {
        for list in [&r["targets"], &r["directives"], &r["includes"], &r["problems"], &r["dom"]["members"], &r["menuCommands"]["strings"]] {
            prop_assert!(list.as_array().is_some_and(|l| l.len() <= 1000), "{}: {}", what, list);
        }
    }
    Ok(())
}

/// The sample the properties mutate reaches every part of the check.
#[test]
fn the_script_sample_is_checked_whole() {
    let r = vectorcraft_engine::Session::new().execute("script.check", &json!({"data": SCRIPT_SAMPLE})).unwrap();
    assert_eq!(r["kind"], "script");
    assert_eq!(r["needs"], json!(["language", "dom", "files", "menuCommands", "dialogs", "hostOnly"]));
    assert_eq!(r["problems"], json!([]));
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn script_garbage_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..2_000), compiled in any::<bool>()) {
        let name = if compiled { "garbage.jsxbin" } else { "garbage.jsx" };
        checked("script garbage", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": name}))?;
    }

    #[test]
    fn generated_scripts_never_panic(pieces in prop::collection::vec(prop::sample::select(SCRIPT_PIECES.to_vec()), 0..120)) {
        checked("generated script", json!({"data": pieces.concat()}))?;
    }

    #[test]
    fn mutated_scripts_never_panic(cut in 0usize..1_200, edits in prop::collection::vec((0usize..1_200, any::<u8>()), 0..12)) {
        let mut bytes = SCRIPT_SAMPLE.as_bytes().to_vec();
        for (at, b) in edits {
            let n = bytes.len();
            bytes[at % n] = b;
        }
        bytes.truncate(cut);
        checked("mutated script", json!({"dataBase64": vectorcraft_format::base64_encode(&bytes), "name": "sample.jsx"}))?;
    }
}

// ---------- deep nesting ----------
//
// The tree is walked by recursion, so a file nested deeply enough overflowed the stack: an abort,
// which nothing catches. Every reader caps what it reads, and no document is deeper than
// `MAX_DEPTH`. These run on a thread with the stack of a Windows main thread (1 MB) or, on the other
// systems, with less, where an overflow ends the test run.

use vectorcraft_doc::MAX_DEPTH;

/// `f` on a thread with a 1 MB stack on Windows, and with less on the other systems
/// ([`vectorcraft_testkit::with_stack`]).
fn on_a_small_stack(f: impl FnOnce() + Send) {
    vectorcraft_testkit::with_stack(1 << 20, f);
}

/// Open `bytes` as the file `name`: an error, or a document within the cap that renders and
/// exports. Returns the document and the import's warnings.
fn open_deep(name: &str, bytes: &[u8]) -> Option<(Document, Vec<String>)> {
    let loaded = vectorcraft_engine::cmd::fileio::load(name, bytes).ok()?;
    assert!(!loaded.doc.too_deep(None), "{name}: deeper than the cap");
    let doc = loaded.doc.clone();
    survive(name, move || Some(doc)).unwrap();
    Some((loaded.doc, loaded.warnings))
}

fn merged(warnings: &[String]) -> bool {
    warnings.iter().any(|w| w.contains("nested more than"))
}

fn paths_in(doc: &Document) -> usize {
    let mut paths = 0;
    doc.walk(|n| paths += usize::from(n.path_data().is_some()));
    paths
}

const SVG_NS: &str = "xmlns=\"http://www.w3.org/2000/svg\"";

/// `n` groups in one another, each named (so it is kept) and with a rectangle beside the next.
fn nested_svg(n: usize) -> String {
    let open: String = (0..n).map(|i| format!("<g id=\"g{i}\"><rect width=\"5\" height=\"5\"/>")).collect();
    format!("<svg {SVG_NS} width=\"100\" height=\"100\">{open}<rect width=\"10\" height=\"10\"/>{}</svg>", "</g>".repeat(n))
}

#[test]
fn deeply_nested_svg_is_refused_or_merged() {
    on_a_small_stack(|| {
        // Within what the reader takes: opened, the groups past the cap merged into the last.
        let (doc, warnings) = open_deep("deep.svg", nested_svg(40).as_bytes()).expect("40 groups open");
        assert!(merged(&warnings), "{warnings:?}");
        assert_eq!(paths_in(&doc), 41, "no art is lost");
        let (_, warnings) = open_deep("shallow.svg", nested_svg(20).as_bytes()).expect("20 groups open");
        assert!(!merged(&warnings), "{warnings:?}");
        // As deep as the reader goes (on a stack of its own): opened and merged the same.
        let most = vectorcraft_svg::MAX_ELEMENT_DEPTH;
        let (doc, warnings) = open_deep("deepest.svg", nested_svg(most - 2).as_bytes()).expect("opens at the reader's cap");
        assert!(merged(&warnings), "{warnings:?}");
        assert_eq!(paths_in(&doc), most - 1, "no art is lost");
        // Past it: an error that says why, whatever the depth.
        for n in [most, 2 * most, 200_000] {
            let e = vectorcraft_engine::cmd::fileio::load("deep.svg", nested_svg(n).as_bytes()).err().expect("refused").to_string();
            assert!(e.contains(&format!("nested more than {most} deep")), "{n}: {e}");
        }
        // Unnamed groups of one object aren't kept, but usvg walks them all the same.
        let plain = format!(
            "<svg {SVG_NS} width=\"9\" height=\"9\">{}<rect width=\"1\" height=\"1\"/>{}</svg>",
            "<g>".repeat(2 * most),
            "</g>".repeat(2 * most)
        );
        assert!(open_deep("plain.svg", plain.as_bytes()).is_none());
        // A chain of `<use>`: shallow XML, a deep tree.
        let links: String = (0..3000).map(|i| format!("<g id=\"u{i}\"><use href=\"#u{}\"/></g>", i + 1)).collect();
        let chain = format!(
            "<svg {SVG_NS} width=\"9\" height=\"9\"><defs>{links}<rect id=\"u3000\" width=\"1\" height=\"1\"/></defs><use href=\"#u0\"/></svg>"
        );
        assert!(open_deep("chain.svg", chain.as_bytes()).is_none());
        // SVG images in SVG images, read on the same stack: each too deep, of a type that is read
        // as SVG too (`text/plain`), or each within the cap but not all together (#3562). What is
        // past the cap is left out.
        let images = [nested_images(3, 1000), nested_images(12, most - 4)];
        for (i, file) in images.iter().enumerate() {
            let (_, warnings) = open_deep("images.svg", file.as_bytes()).expect("opens");
            assert!(warnings.iter().any(|w| w.contains("SVG images were left out")), "{i}: {warnings:?}");
        }
        // Placed and pasted, as opened.
        let mut s = vectorcraft_engine::Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        for svg in [nested_svg(40), nested_svg(2 * most)].iter().chain(&images) {
            let p = json!({"name": "deep.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())});
            let _ = no_panic(s.execute("file.place", &p));
            let _ = no_panic(s.execute("clipboard.importSvg", &json!({"svg": svg})));
            let _ = no_panic(s.execute("edit.paste", &json!({})));
            assert!(!s.doc().unwrap().doc.too_deep(None));
        }
    });
}

/// An SVG showing a chain of `levels` SVG images from `text/plain` data URLs, each `n` groups
/// deep around the next.
fn nested_images(levels: usize, n: usize) -> String {
    let image = |svg: &str| {
        format!("<image href=\"data:text/plain;base64,{}\" width=\"9\" height=\"9\"/>", vectorcraft_format::base64_encode(svg.as_bytes()))
    };
    let mut svg = nested_svg(0);
    for _ in 0..levels {
        svg = format!("<svg {SVG_NS} width=\"9\" height=\"9\">{}{}{}</svg>", "<g>".repeat(n), image(&svg), "</g>".repeat(n));
    }
    format!("<svg {SVG_NS} width=\"9\" height=\"9\">{}</svg>", image(&svg))
}

/// A page whose content is `content`, with `resources`.
fn deep_pdf(content: &str, resources: &str) -> Vec<u8> {
    handmade_pdf(content, resources, "[0 0 100 100]")
}

/// A stream object with the entries `dict`, its `data` compressed.
fn packed(dict: &str, data: &str) -> Vec<u8> {
    packed_as_is(dict, &deflated(data.as_bytes()))
}

/// A stream object with the entries `dict`, its data `z` compressed already.
fn packed_as_is(dict: &str, z: &[u8]) -> Vec<u8> {
    // (A length the test gives stands.)
    let length = if dict.contains("/Length") { String::new() } else { format!(" /Length {}", z.len()) };
    [format!("<< {dict} /Filter /FlateDecode{length} >>\nstream\n").as_bytes(), z, b"\nendstream"].concat()
}

/// A page whose content is `content`, with `resources` and the objects `more` (numbered from 5).
fn pdf_with(content: &str, resources: &str, more: &[Vec<u8>]) -> Vec<u8> {
    handmade_pdf_with(content, resources, "[0 0 100 100]", more)
}

/// Arrays in arrays, and dictionaries in dictionaries, far deeper than any reader goes: as the
/// operands of content.
fn nested_operands() -> [String; 2] {
    let (n, d) = (100_000, 50_000);
    [format!("BT {}{} TJ ET 0 0 5 5 re f", "[".repeat(n), "]".repeat(n)), format!("/P {}{} DP 0 0 5 5 re f", "<< /A ".repeat(d), ">> ".repeat(d))]
}

/// A page drawing through the compressed stream that `container` makes of each of
/// [`nested_operands`] (object 5), one file each.
fn nested_in(content: &str, resources: &str, container: impl Fn(&str) -> Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    nested_operands().iter().map(|deep| pdf_with(content, resources, &container(deep))).collect()
}

const FORM: &str = "/Type /XObject /Subtype /Form /BBox [0 0 100 100]";

/// A Type 3 font (object 5) whose glyph `a` is object 6.
fn type3_font(resources: &str) -> Vec<u8> {
    format!(
        "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 10 10] /FontMatrix [0.1 0 0 0.1 0 0] /CharProcs << /a 6 0 R >> \
         /Encoding << /Type /Encoding /Differences [97 /a] >> /FirstChar 97 /LastChar 97 /Widths [10] /Resources {resources} >>"
    )
    .into_bytes()
}

/// A page whose box is object 6, kept with object 7 (a number) in a compressed object stream
/// (object 5, with the entries `stream`): a file with a cross-reference stream, as it must be.
fn pdf_with_object_stream(boxed: &str, stream: &str) -> Vec<u8> {
    let content = "0 0 5 5 re f";
    let inside = format!("{boxed} 77");
    let index = format!("6 0 7 {} ", boxed.len() + 1);
    let objs = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox 6 0 R /Contents 4 0 R /Resources << >> >>".to_vec(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len() + 1).into_bytes(),
        packed(&format!("/Type /ObjStm /N 2 /First {} {stream}", index.len()), &format!("{index}{inside}")),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    // One entry an object: its kind, then where it is (an offset, or the stream it is in and its
    // place there).
    let mut entries = vec![[0u8, 0, 0, 0, 0, 255, 255]];
    let at = |kind: u8, a: usize, b: u16| {
        let (a, b) = ((a as u32).to_be_bytes(), b.to_be_bytes());
        [kind, a[0], a[1], a[2], a[3], b[0], b[1]]
    };
    for (i, o) in objs.iter().enumerate() {
        entries.push(at(1, out.len(), 0));
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    entries.extend([at(2, 5, 0), at(2, 5, 1), at(1, out.len(), 0)]);
    let xref = out.len();
    out.extend_from_slice(format!("8 0 obj\n<< /Type /XRef /Size 9 /Root 1 0 R /W [1 4 2] /Length {} >>\nstream\n", entries.len() * 7).as_bytes());
    out.extend_from_slice(&entries.concat());
    out.extend_from_slice(format!("\nendstream\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

/// `n` objects from object 5 on, each made by `link` of the number of the next, then `last`.
fn chain(n: usize, link: impl Fn(usize) -> String, last: &str) -> Vec<Vec<u8>> {
    (0..n).map(|i| link(i + 6).into_bytes()).chain([last.as_bytes().to_vec()]).collect()
}

/// A page painting with the shading whose function is object 5.
fn pdf_with_function(more: &[Vec<u8>]) -> Vec<u8> {
    let shading = "/Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function 5 0 R >> >>";
    pdf_with("/S sh", &format!("<< {shading} >>"), more)
}

/// A page filling in the colour space that is object 5.
fn pdf_with_color_space(more: &[Vec<u8>]) -> Vec<u8> {
    pdf_with("/C cs 0 sc 0 0 5 5 re f /C CS 0 SC 0 0 5 5 re S", "<< /ColorSpace << /C 5 0 R >> >>", more)
}

/// Every hostile PDF here opens as an error or as a document within the cap, on a small stack.
fn open_each(name: &str, files: impl IntoIterator<Item = Vec<u8>> + Send + 'static) {
    let name = name.to_string();
    on_a_small_stack(move || {
        for (i, bytes) in files.into_iter().enumerate() {
            open_deep(&format!("{name}-{i}.pdf"), &bytes);
            // As `.ai` (the PDF part of one) and placed, too.
            open_deep(&format!("{name}-{i}.ai"), &bytes);
            let mut s = vectorcraft_engine::Session::new();
            s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
            let _ = no_panic(s.execute("file.place", &json!({"name": "deep.pdf", "dataBase64": vectorcraft_format::base64_encode(&bytes)})));
            assert!(!s.doc().unwrap().doc.too_deep(None));
        }
    });
}

// Nesting where only the reader of the decoded data sees it: inside each kind of compressed
// stream a page draws through.

#[test]
fn pdf_nesting_inside_a_compressed_form() {
    open_each("form", nested_in("/F Do", "<< /XObject << /F 5 0 R >> >>", |deep| vec![packed(FORM, deep)]));
}

#[test]
fn pdf_nesting_inside_a_compressed_pattern() {
    let tile = "/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>";
    open_each("pattern", nested_in("/Pattern cs /P scn 0 0 50 50 re f", "<< /Pattern << /P 5 0 R >> >>", |deep| vec![packed(tile, deep)]));
}

#[test]
fn pdf_nesting_inside_a_compressed_glyph() {
    let glyph = |deep: &str| vec![type3_font("<< >>"), packed("", &format!("10 0 d0 {deep}"))];
    open_each("glyph", nested_in("BT /F1 12 Tf 10 10 Td (aa) Tj ET", "<< /Font << /F1 5 0 R >> >>", glyph));
}

#[test]
fn pdf_nesting_inside_a_compressed_soft_mask() {
    let group = format!("{FORM} /Group << /S /Transparency /CS /DeviceGray >>");
    let state = "<< /ExtGState << /G << /Type /ExtGState /SMask << /S /Luminosity /G 5 0 R >> >> >> >>";
    open_each("mask", nested_in("/G gs 0 0 50 50 re f", state, move |deep| vec![packed(&group, deep)]));
}

#[test]
fn pdf_nesting_inside_a_compressed_annotation() {
    let annots = "<< >> /Annots [<< /Type /Annot /Subtype /Square /Rect [0 0 50 50] /AP << /N 5 0 R >> >>]";
    open_each("annotation", nested_in("0 0 5 5 re f", annots, |deep| vec![packed(FORM, deep)]));
}

#[test]
fn pdf_nesting_inside_compressed_page_content() {
    let files = nested_operands().map(|deep| {
        let mut objs: Vec<Vec<u8>> = ["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>"].map(Vec::from).into();
        objs.push(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents [4 0 R 4 0 R] /Resources << >> >>".to_vec());
        objs.push(packed("", &deep));
        pdf_of(&objs)
    });
    open_each("content", files);
}

#[test]
fn pdf_nesting_inside_an_object_stream() {
    let (n, d) = (100_000, 50_000);
    open_each(
        "objects",
        [
            // A plain one first: the file is read as it should be.
            pdf_with_object_stream("[0 0 100 100]", ""),
            pdf_with_object_stream(&format!("{}0 0 100 100{}", "[".repeat(n), "]".repeat(n)), ""),
            pdf_with_object_stream(&format!("{}{}", "<< /A ".repeat(d), ">> ".repeat(d)), ""),
            // Its length is an object kept in the stream itself.
            pdf_with_object_stream("[0 0 100 100]", "/Length 7 0 R"),
            // It extends itself.
            pdf_with_object_stream("[0 0 100 100]", "/Extends 5 0 R"),
        ],
    );
    let plain = vectorcraft_engine::cmd::fileio::load("plain.pdf", &pdf_with_object_stream("[0 0 120 80]", "")).expect("an object stream is read");
    assert_eq!(plain.doc.artboards[0].rect.width(), 120.0);
}

// What refers to itself, or to the next of its kind without end.

#[test]
fn pdf_page_trees_that_hold_themselves() {
    let page = |parent: usize| format!("<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << >> >>");
    let content = "<< /Length 13 >>\nstream\n0 0 5 5 re f\nendstream";
    let own = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [2 0 R 3 0 R 2 0 R] /Count 1 >>".to_string(),
        page(2),
        content.to_string(),
    ];
    // Thousands of nodes, each holding the next; the page is the last.
    let n = 30_000;
    let mut deep = vec!["<< /Type /Catalog /Pages 5 0 R >>".to_string(), "null".to_string(), "null".to_string(), content.to_string()];
    deep.extend((0..n).map(|i| format!("<< /Type /Pages /Kids [{} 0 R] /Count 1 >>", i + 6)));
    deep.push(page(n + 4));
    // Two nodes holding each other.
    let pair = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [5 0 R] /Count 1 >>".to_string(),
        page(5),
        content.to_string(),
        "<< /Type /Pages /Kids [2 0 R 3 0 R] /Count 1 >>".to_string(),
    ];
    let bytes = |objs: &[String]| pdf_of(&objs.iter().map(|o| o.clone().into_bytes()).collect::<Vec<_>>());
    open_each("pages", [bytes(&own), bytes(&deep), bytes(&pair)]);
}

#[test]
fn pdf_functions_that_hold_themselves() {
    let stitch = |next: usize| format!("<< /FunctionType 3 /Domain [0 1] /Functions [{next} 0 R] /Bounds [] /Encode [0 1] >>");
    let ramp = "<< /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >>";
    let calculator = "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1]";
    let n = 100_000;
    open_each(
        "functions",
        [
            pdf_with_function(&[stitch(5).into_bytes()]),
            pdf_with_function(&[stitch(6).into_bytes(), stitch(5).into_bytes()]),
            pdf_with_function(&chain(20_000, stitch, ramp)),
            // A calculator function of procedures in procedures.
            pdf_with_function(&[packed(calculator, &format!("{}{}", "{".repeat(n), "}".repeat(n)))]),
            pdf_with_function(&[packed(calculator, &format!("{{ {} 0 0 0 {} }}", "true {".repeat(n), "} if ".repeat(n)))]),
        ],
    );
}

#[test]
fn pdf_color_spaces_that_hold_themselves() {
    let indexed = |next: usize| format!("[/Indexed {next} 0 R 1 <000000ffffff>]");
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [1 1 1] /C1 [0 0 0] /N 1 >>";
    let profile = |alternate: &str| format!("<< /N 3 /Alternate {alternate} /Length 4 >>\nstream\njunk\nendstream").into_bytes();
    open_each(
        "spaces",
        [
            pdf_with_color_space(&[indexed(5).into_bytes()]),
            pdf_with_color_space(&[indexed(6).into_bytes(), indexed(5).into_bytes()]),
            pdf_with_color_space(&chain(20_000, indexed, "/DeviceRGB")),
            pdf_with_color_space(&[b"[/Separation /Ink 5 0 R 6 0 R]".to_vec(), tint.as_bytes().to_vec()]),
            pdf_with_color_space(&[b"[/DeviceN [/Ink] 5 0 R 6 0 R]".to_vec(), tint.as_bytes().to_vec()]),
            pdf_with_color_space(&[b"[/Pattern 5 0 R]".to_vec()]),
            pdf_with_color_space(&[b"[/ICCBased 6 0 R]".to_vec(), profile("5 0 R")]),
            pdf_with_color_space(&[b"[/ICCBased 6 0 R]".to_vec(), profile("[/ICCBased 6 0 R]")]),
            // As the space of a shading and of an image.
            pdf_with(
                "/S sh",
                "<< /Shading << /S << /ShadingType 2 /ColorSpace 5 0 R /Coords [0 0 9 0] /Function 6 0 R >> >> >>",
                &[indexed(5).into_bytes(), tint.as_bytes().to_vec()],
            ),
            pdf_with(
                "q 50 0 0 50 0 0 cm /I Do Q",
                "<< /XObject << /I 6 0 R >> >>",
                &[
                    indexed(5).into_bytes(),
                    b"<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace 5 0 R /Length 1 >>\nstream\n0\nendstream"
                        .to_vec(),
                ],
            ),
        ],
    );
}

/// Spaces past what a stream may decode to (256 MB), compressed (about 260 kB).
fn spaces_past_the_cap() -> Vec<u8> {
    use std::io::Write as _;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    for _ in 0..257 {
        e.write_all(&[b' '; 1 << 20]).unwrap();
    }
    e.finish().unwrap()
}

/// [`calculator`] of [`spaces_past_the_cap`], made once.
fn spaces_past_the_cap_once() -> &'static str {
    static FUNCTION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FUNCTION.get_or_init(|| calculator(&spaces_past_the_cap(), ""))
}

/// A calculator function with the deflated program `z` and the decode parameters `dp`, to write
/// inside another object. Its data is in hexadecimal digits with spaces between them, so the
/// object around it still reads.
fn calculator(z: &[u8], dp: &str) -> String {
    let data: String = z.iter().map(|b| format!("{:X} {:X} ", b >> 4, b & 15)).collect();
    let dict = format!("/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1] /Filter [/ASCIIHexDecode /FlateDecode] {dp}");
    format!("<< {dict} /Length {} >>\nstream\n{data}\nendstream", data.len())
}

// Streams the reader would fail on (#1700, #1701): it applies a predictor before checking its
// parameters (`Columns 0` divides by zero, a huge `Columns` allocates a row that large), and
// inflates without a ceiling.

#[test]
fn pdf_streams_the_reader_would_fail_on_are_refused() {
    let zero = "/DecodeParms << /Predictor 2 /Columns 0 >>";
    let huge = "/DecodeParms << /Predictor 12 /Colors 4 /Columns 99999999999 >>";
    // An inline image whose data is deflated, written in hexadecimal so the content stays text.
    let inline = |dp: &str| {
        let data: String = deflated(&[0; 8]).iter().map(|b| format!("{b:02x}")).collect();
        format!("q 10 0 0 10 0 0 cm BI /W 2 /H 2 /CS /G /BPC 8 /F [/AHx /Fl] /DP [null {dp}] ID {data}> EI Q")
    };
    let form = |dict: &str, content: &str| pdf_with("/F Do", "<< /XObject << /F 5 0 R >> >>", &[packed(&format!("{FORM} {dict}"), content)]);
    let held = |object: String| pdf_with("0 0 5 5 re f", "<< >>", &[object.into_bytes()]);
    let shaded = |function: &str| {
        let shading = format!("<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function {function} >>");
        pdf_with("/S sh", "<< /Shading << /S 5 0 R >> >>", &[shading.into_bytes()])
    };
    let spaces = calculator(&spaces_past_the_cap(), "");
    let program = deflated(b"{ dup 1 exch sub 0 }");
    // The message names the stream, so a report of a file that can't be shared says which (#4366).
    let (parameters, cap) = ("has decode parameters that can't be applied", "would decode to more than 256 MB");
    let files = [
        ("a form with Columns 0", form(zero, "0 0 5 5 re f"), format!("a form in it (object 5) {parameters}")),
        ("a form with a huge Columns", form(huge, "0 0 5 5 re f"), format!("a form in it (object 5) {parameters}")),
        (
            "an inline image with Columns 0",
            deep_pdf(&inline("<< /Predictor 2 /Columns 0 >>"), "<< >>"),
            format!("an inline image in the content of object 4 {parameters}"),
        ),
        (
            "an inline image with a huge Columns",
            deep_pdf(&inline("<< /Predictor 15 /Columns 99999999999 >>"), "<< >>"),
            format!("an inline image in the content of object 4 {parameters}"),
        ),
        (
            "an inline image in a compressed form",
            form("", &inline("<< /Predictor 2 /Columns 0 >>")),
            format!("an inline image in the content of object 5 {parameters}"),
        ),
        // Read as the file opens, before its objects can be looked at one by one.
        (
            "an object stream with Columns 0",
            pdf_with_object_stream("[0 0 100 100]", zero),
            format!("a stream in it {cap}, or its decode parameters can't be applied"),
        ),
        (
            "a form of spaces past the cap",
            pdf_with("/F Do", "<< /XObject << /F 5 0 R >> >>", &[packed_as_is(FORM, &spaces_past_the_cap())]),
            format!("a form in it (object 5) {cap}"),
        ),
        // A function written inside object 5 goes by it.
        ("a function of spaces past the cap in an array", held(format!("[{spaces}]")), format!("a stream in it (object 5) {cap}")),
        ("a function of spaces past the cap in a dictionary", held(format!("<< /K {spaces} >>")), format!("a stream in it (object 5) {cap}")),
        ("a function of spaces past the cap in a shading", shaded(&spaces), format!("a stream in it (object 5) {cap}")),
        (
            "a function with Columns 0 in an array",
            held(format!("[{}]", calculator(&program, "/DecodeParms [null << /Predictor 2 /Columns 0 >>]"))),
            format!("a stream in it (object 5) {parameters}"),
        ),
    ];
    on_a_small_stack(move || {
        for (what, bytes, why) in &files {
            for name in ["hostile.pdf", "hostile.ai"] {
                let e = vectorcraft_engine::cmd::fileio::load(name, bytes).err().map(|e| e.to_string());
                assert!(e.as_deref().is_some_and(|e| e.contains(why.as_str())), "{what} as {name}: {e:?}");
            }
        }
    });
    // Within range, the same files open.
    let fine = "/DecodeParms << /Predictor 1 /Columns 0 >>";
    let function = calculator(&program, "");
    for bytes in [form(fine, "0 0 5 5 re f"), deep_pdf(&inline("<< /Predictor 1 >>"), "<< >>"), held(format!("[{function}]")), shaded(&function)] {
        vectorcraft_engine::cmd::fileio::load("fine.pdf", &bytes).expect("opens");
    }
}

/// A page drawing a thousand times one form that decodes to 64 MiB (of spaces, then a square):
/// each drawing reads the form again, so the import stops at the page's form content instead of
/// decoding 64 GB (#3569, which hung). The scan walks no more than the page's limit and the form
/// that passes it.
#[test]
fn pdf_a_huge_form_drawn_over_and_over_is_refused_in_bounded_time() {
    use std::io::Write as _;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    for _ in 0..64 {
        e.write_all(&[b' '; 1 << 20]).unwrap();
    }
    let square = b"0 0 5 5 re f";
    e.write_all(square).unwrap();
    let form = packed_as_is(FORM, &e.finish().unwrap());
    let bytes = pdf_with(&"/F Do ".repeat(1000), "<< /XObject << /F 5 0 R >> >>", &[form]);
    let before = vectorcraft_pdf::form_content_of(&bytes);
    let e = vectorcraft_engine::cmd::fileio::load("repeated.pdf", &bytes).err().map(|e| e.to_string());
    let walked = vectorcraft_pdf::form_content_of(&bytes) - before;
    let one_form = (64 << 20) + square.len();
    assert!(walked > 0, "the page's scan reads the form");
    assert!(walked <= vectorcraft_pdf::form_content_limit() + one_form, "{walked} bytes of form content walked");
    let limit = format!("the forms a page draws have more than {} bytes of content", vectorcraft_pdf::form_content_limit());
    assert!(e.as_deref().is_some_and(|e| e.contains(&limit) && e.contains("no document was imported")), "{e:?}");
}

// A large file the reader would fail on says which stream (#4366): an image with its size in
// pixels, a page's content, or the editing data an `.ai` keeps in its first page's `PieceInfo`.
#[test]
fn a_stream_past_the_cap_is_named() {
    let image = "/Type /XObject /Subtype /Image /Width 10 /Height 10 /ColorSpace /DeviceRGB /BitsPerComponent 8";
    let page = |contents: &str, entries: &str| {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents {contents} /Resources << /XObject << /Im 5 0 R >> >> {entries} >>")
            .into_bytes()
    };
    let plain = |content: &str| format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len() + 1).into_bytes();
    let pdf = |page: Vec<u8>, more: Vec<Vec<u8>>| {
        let head = [b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(), b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(), page];
        pdf_of(&head.into_iter().chain(more).collect::<Vec<_>>())
    };
    let spaces = spaces_past_the_cap();
    let editing = "/PieceInfo << /Illustrator << /Private << /AIPrivateData1 6 0 R /NumBlock 1 >> >> >>";
    let files = [
        (
            "an image",
            pdf(page("4 0 R", ""), vec![plain("q 10 0 0 10 0 0 cm /Im Do Q"), packed_as_is(image, &spaces)]),
            "an image of 10 × 10 px in it (object 5) would decode to more than 256 MB",
        ),
        (
            "a page's content",
            pdf(page("4 0 R", ""), vec![packed_as_is("", &spaces), packed(image, "\0\0\0")]),
            "a page's content in it (object 4) would decode to more than 256 MB",
        ),
        (
            "a page's content in an array",
            pdf(page("[4 0 R]", ""), vec![packed_as_is("", &spaces), packed(image, "\0\0\0")]),
            "a page's content in it (object 4) would decode to more than 256 MB",
        ),
        (
            "a page's content in an array of its own",
            pdf(page("6 0 R", ""), vec![packed_as_is("", &spaces), packed(image, "\0\0\0"), b"[4 0 R]".to_vec()]),
            "a page's content in it (object 4) would decode to more than 256 MB",
        ),
        (
            "the editing data",
            pdf(page("4 0 R", editing), vec![plain("0 0 5 5 re f"), packed(image, "\0\0\0"), packed_as_is("", &spaces)]),
            "its editing data (object 6) would decode to more than 256 MB",
        ),
    ];
    on_a_small_stack(move || {
        for (what, bytes, why) in &files {
            for name in ["large.pdf", "large.ai"] {
                let e = vectorcraft_engine::cmd::fileio::load(name, bytes).err().map(|e| e.to_string());
                assert!(e.as_deref().is_some_and(|e| e.contains(why)), "{what} as {name}: {e:?}");
            }
        }
    });
}

// Pages that share one `Contents` array, the array an object of its own: its stream is named as
// a page's content, and a refused stream elsewhere is still found past the pages (#4612 review).
#[test]
fn pages_sharing_a_contents_array_name_its_stream() {
    let image = "/Type /XObject /Subtype /Image /Width 10 /Height 10 /ColorSpace /DeviceRGB /BitsPerComponent 8";
    let plain = |content: &str| format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len() + 1).into_bytes();
    let spaces = spaces_past_the_cap();
    // 1 catalog, 2 pages, 3 the shared array, 4 its stream, 5 to 7 the pages, 8 an image they draw.
    let pdf = |content: Vec<u8>, image: Vec<u8>| {
        let page = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 3 0 R /Resources << /XObject << /Im 8 0 R >> >> >>";
        let head = [
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [5 0 R 6 0 R 7 0 R] /Count 3 >>".to_vec(),
            b"[4 0 R]".to_vec(),
            content,
        ];
        pdf_of(&head.into_iter().chain([page.to_vec(), page.to_vec(), page.to_vec(), image]).collect::<Vec<_>>())
    };
    let files = [
        (pdf(packed_as_is("", &spaces), packed(image, "\0\0\0")), "a page's content in it (object 4) would decode to more than 256 MB"),
        (
            pdf(plain("q 10 0 0 10 0 0 cm /Im Do Q"), packed_as_is(image, &spaces)),
            "an image of 10 × 10 px in it (object 8) would decode to more than 256 MB",
        ),
    ];
    on_a_small_stack(move || {
        for (bytes, why) in &files {
            let e = vectorcraft_engine::cmd::fileio::load("shared.pdf", bytes).err().map(|e| e.to_string());
            assert!(e.as_deref().is_some_and(|e| e.contains(why)), "{why}: {e:?}");
        }
    });
}

#[test]
fn pdf_art_that_draws_itself() {
    let own = "<< /XObject << /F 5 0 R >> /Pattern << /P 5 0 R >> /Font << /F1 5 0 R >> /ExtGState << /G << /SMask << /S /Alpha /G 5 0 R >> >> >> >>";
    let tile = format!("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources {own}");
    let group = format!("{FORM} /Group << /S /Transparency >> /Resources {own}");
    open_each(
        "itself",
        [
            // A form drawing itself twice, a pattern painting its own tile, a glyph showing
            // itself, and a mask masked by itself.
            pdf_with("/F Do", own, &[packed(&format!("{FORM} /Resources {own}"), "0 0 5 5 re f /F Do 1 0 0 1 3 3 cm /F Do")]),
            pdf_with("/Pattern cs /P scn 0 0 50 50 re f", own, &[packed(&tile, "/Pattern cs /P scn 0 0 5 5 re f")]),
            pdf_with("BT /F1 12 Tf (a) Tj ET", own, &[type3_font(own), packed("", "10 0 d0 0 0 5 5 re f BT /F1 1 Tf (a) Tj ET")]),
            pdf_with("/G gs 0 0 50 50 re f", own, &[packed(&group, "/G gs 0 0 5 5 re f")]),
            // An image that is its own mask, and objects that are only a reference to each other.
            pdf_with("q 50 0 0 50 0 0 cm /F Do Q", own, &[
                b"<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /SMask 5 0 R /Length 1 >>\nstream\n0\nendstream".to_vec(),
            ]),
            handmade_pdf_with("0 0 5 5 re f", "5 0 R", "6 0 R", &[b"6 0 R".to_vec(), b"5 0 R".to_vec()]),
            handmade_pdf_with("0 0 5 5 re f", "<< >>", "[0 0 9 9]", &[b"<< /Length 5 0 R >>\nstream\nx\nendstream".to_vec()]),
        ],
    );
}

/// An EPS whose program is `body`.
fn deep_eps(body: &str) -> Vec<u8> {
    format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{body}\nshowpage\n%%EOF\n").into_bytes()
}

/// A test for each file: it opens as an error or as a document within the cap, on a small stack.
macro_rules! deep_files {
    ($($test:ident: $name:literal, $bytes:expr;)*) => {$(
        #[test]
        fn $test() {
            on_a_small_stack(|| {
                open_deep($name, &$bytes);
            });
        }
    )*};
}

deep_files! {
    // PDF: clips inside clips (saved states never restored); arrays in arrays as an operand and as
    // an object; dictionaries in dictionaries as a resource and inline; marked content never ended.
    pdf_clips_in_clips: "clips.pdf", deep_pdf(&format!("{} 0 0 5 5 re f", "q 0 0 50 50 re W n ".repeat(20_000)), "<< >>");
    pdf_clips_in_clips_of_a_knockout_group: "knockout.pdf", {
        let clips = "-20 0 m 120 0 l 50 140 l h W n ".repeat(20_000);
        let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /K true >>";
        handmade_pdf_with("/X0 Do", "<< /XObject << /X0 5 0 R >> >>", "[0 0 100 100]", &[packed(form, &format!("0 0 100 100 re f {clips} 40 40 5 5 re f"))])
    };
    pdf_arrays_in_an_operand: "arrays.pdf", deep_pdf(&format!("BT {}{} TJ ET 0 0 5 5 re f", "[".repeat(100_000), "]".repeat(100_000)), "<< >>");
    pdf_arrays_in_an_object: "boxes.pdf", handmade_pdf("0 0 5 5 re f", "<< >>", &format!("{}0 0 100 100{}", "[".repeat(100_000), "]".repeat(100_000)));
    pdf_dictionaries_in_resources: "dicts.pdf", deep_pdf("0 0 5 5 re f", &format!("{}{}", "<< /A ".repeat(50_000), ">> ".repeat(50_000)));
    pdf_dictionaries_in_content: "inline.pdf", deep_pdf(&format!("/P {}{} DP 0 0 5 5 re f", "<< /A ".repeat(50_000), ">> ".repeat(50_000)), "<< >>");
    pdf_marked_content_never_ended: "marked.pdf", deep_pdf(&format!("{} 0 0 5 5 re f", "/Span << /MCID 0 >> BDC ".repeat(50_000)), "<< >>");
    // PostScript: clips inside clips; procedures in procedures; arrays in arrays; a procedure that
    // calls itself; dictionaries never ended.
    eps_clips_in_clips: "clips.eps", deep_eps(&format!("{} 0 0 5 5 rectfill", "gsave 0 0 50 50 rectclip ".repeat(20_000)));
    eps_procedures_in_procedures: "procs.eps", deep_eps(&format!("{}{} 0 0 5 5 rectfill", "{".repeat(100_000), "}".repeat(100_000)));
    eps_arrays_in_arrays: "arrays.eps", deep_eps(&format!("{}{} pop 0 0 5 5 rectfill", "[".repeat(100_000), "]".repeat(100_000)));
    eps_a_procedure_calling_itself: "runaway.eps", deep_eps("/f { 0 0 5 5 rectfill f } def f");
    eps_dictionaries_never_ended: "dicts.eps", deep_eps(&format!("{} 0 0 5 5 rectfill", "1 dict begin ".repeat(100_000)));
}

/// A see-through form in a knockout group holds two objects, one of them in clips deeper than a document
/// can nest. That one counts as see-through, so the import says that the green below the form may show.
#[test]
fn pdf_clips_in_clips_of_a_see_through_form_in_a_knockout_group() {
    on_a_small_stack(|| {
        let clips = "-20 0 m 120 0 l 50 140 l h W n ".repeat(20_000);
        let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency";
        let forms = [
            packed(
                &format!("{form} /K true >> /Resources << /XObject << /X1 6 0 R >> /ExtGState << /H << /ca 0.5 >> >> >>"),
                "0 0.5 0 rg 0 0 100 100 re f /H gs /X1 Do",
            ),
            packed(&format!("{form} >>"), &format!("0 g 0 0 5 5 re f {clips} 40 40 5 5 re f")),
        ];
        let bytes = handmade_pdf_with("/X0 Do", "<< /XObject << /X0 5 0 R >> >>", "[0 0 100 100]", &forms);
        let (_, warnings) = open_deep("form.pdf", &bytes).expect("opens");
        assert!(warnings.iter().any(|w| w.contains("the art below the group, which it should hide")), "{warnings:?}");
    });
}

/// Procedures that run one another through operators that take much stack for each: the file gives
/// an error that says why, opened or placed.
#[test]
fn eps_procedures_nested_through_operators_are_refused() {
    on_a_small_stack(|| {
        let mut s = vectorcraft_engine::Session::new();
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        for body in ["/f { 1 1 8 [1 0 0 1 0 0] { f (a) } image } def f", "/f { 0 0 moveto { pop pop f } { } { } { } pathforall } def f"] {
            let bytes = deep_eps(body);
            let opened = vectorcraft_engine::cmd::fileio::load("nested.eps", &bytes).err().expect("refused").to_string();
            let p = json!({"name": "nested.eps", "dataBase64": vectorcraft_format::base64_encode(&bytes)});
            let placed = no_panic(s.execute("file.place", &p)).expect_err("refused").to_string();
            for e in [opened, placed] {
                assert!(e.contains("nest too deeply"), "{body}: {e}");
            }
        }
    });
}

#[test]
fn deeply_nested_dxf_blocks_are_read_within_the_cap() {
    on_a_small_stack(|| {
        // Block `B0` inserts `B1`, which inserts `B2`, and so on; the last one holds a line.
        let pair = |c: i32, v: &str| (c, v.to_string());
        let mut pairs = vec![pair(0, "SECTION"), pair(2, "BLOCKS")];
        for i in 0..2_000 {
            pairs.extend([pair(0, "BLOCK"), pair(2, &format!("B{i}")), pair(10, "0"), pair(20, "0")]);
            if i + 1 < 2_000 {
                pairs.extend([pair(0, "INSERT"), pair(2, &format!("B{}", i + 1)), pair(10, "1"), pair(20, "1")]);
            } else {
                pairs.extend([pair(0, "LINE"), pair(10, "0"), pair(20, "0"), pair(11, "5"), pair(21, "5")]);
            }
            pairs.push(pair(0, "ENDBLK"));
        }
        pairs.extend([pair(0, "ENDSEC"), pair(0, "SECTION"), pair(2, "ENTITIES"), pair(0, "INSERT"), pair(2, "B0"), pair(10, "0"), pair(20, "0")]);
        pairs.extend([pair(0, "LINE"), pair(10, "0"), pair(20, "0"), pair(11, "9"), pair(21, "9"), pair(0, "ENDSEC"), pair(0, "EOF")]);
        open_deep("blocks.dxf", dxf_text(&pairs).as_bytes()).expect("opens");
    });
}

#[test]
fn placed_eps_files_included_in_each_other_open_on_a_small_stack() {
    // A session reads placed documents' files when they are drawn.
    let _ = vectorcraft_engine::Session::new();
    on_a_small_stack(|| {
        let (doc, _) = open_deep("deep.eps", vectorcraft_testkit::ai::nested_included_eps(300).as_bytes()).expect("opens");
        let mut placed = 0;
        doc.visit_placed(|_, _| placed += 1);
        assert_eq!(placed, 1);
    });
}

#[test]
fn dxf_blocks_inserting_themselves_are_left_out() {
    on_a_small_stack(|| {
        let pair = |c: i32, v: &str| (c, v.to_string());
        // A line, then an insert of `inserts`.
        let block = |name: &str, inserts: &str| {
            let line = [pair(0, "LINE"), pair(10, "0"), pair(20, "0"), pair(11, "5"), pair(21, "5")];
            let insert = [pair(0, "INSERT"), pair(2, inserts), pair(10, "1"), pair(20, "1"), pair(0, "ENDBLK")];
            [pair(0, "BLOCK"), pair(2, name), pair(10, "0"), pair(20, "0")].into_iter().chain(line).chain(insert).collect::<Vec<_>>()
        };
        let mut pairs = vec![pair(0, "SECTION"), pair(2, "BLOCKS")];
        pairs.extend([block("SELF", "SELF"), block("A", "B"), block("B", "A")].concat());
        pairs.extend([pair(0, "ENDSEC"), pair(0, "SECTION"), pair(2, "ENTITIES")]);
        for name in ["SELF", "A"] {
            pairs.extend([pair(0, "INSERT"), pair(2, name), pair(10, "0"), pair(20, "0")]);
        }
        pairs.extend([pair(0, "ENDSEC"), pair(0, "EOF")]);
        let (_, warnings) = open_deep("self.dxf", dxf_text(&pairs).as_bytes()).expect("opens");
        assert!(warnings.iter().any(|w| w.contains("inside themselves")), "{warnings:?}");
    });
}

#[test]
fn deeply_nested_affinity_groups_are_read_within_the_cap() {
    use vectorcraft_affinity::synth::{self, F, Method, tag};
    // Groups in groups: within what the reader takes, past its cap on layers (128), past its cap
    // on the stream's own nesting (384), and far past both.
    let files: Vec<Vec<u8>> = [20u32, 120, 180, 370, 2000]
        .into_iter()
        .map(|levels| {
            let group = |id: u32, fields| F::Def(id, vec![tag(b"Grup")], fields);
            let inner = (0..levels).fold(group(10, vec![]), |inner, i| group(11 + i, vec![(tag(b"Chld"), F::Shared(vec![inner]))]));
            let spread = F::Def(2, vec![tag(b"Sprd")], vec![(tag(b"Chld"), F::Shared(vec![inner]))]);
            let stream = synth::stream(&[(tag(b"DocR"), F::Def(1, vec![tag(b"DocN")], vec![(tag(b"Chld"), F::Shared(vec![spread]))]))]);
            affinity_native(&stream, Method::Stored)
        })
        .collect();
    on_a_small_stack(move || {
        for bytes in &files {
            open_deep("deep.afdesign", bytes);
        }
    });
}

#[test]
fn metafiles_saving_states_without_end_are_read_within_the_cap() {
    on_a_small_stack(|| {
        // A saved state, a clip and a rectangle, over and over (nothing is ever restored).
        let longs = |v: [i32; 4]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let emf: Vec<(u32, Vec<u8>)> = (0..50_000).flat_map(|_| [(33, vec![]), (30, longs([0, 0, 500, 500])), (43, longs([0, 0, 50, 50]))]).collect();
        open_deep("deep.emf", &emf_of(&emf));
        let shorts = |v: [i16; 4]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let wmf: Vec<(u16, Vec<u8>)> =
            (0..20_000).flat_map(|_| [(0x001E, vec![]), (0x0416, shorts([500, 500, 0, 0])), (0x041B, shorts([50, 50, 0, 0]))]).collect();
        open_deep("deep.wmf", &wmf_of(&wmf));
    });
}

#[test]
fn deeply_nested_plugin_manifests_and_output_are_errors() {
    on_a_small_stack(|| {
        // (A manifest may be 64 kB.)
        let deep = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        assert!(vectorcraft_plugins::Manifest::parse(deep(30_000).as_bytes()).is_err());
        assert!(vectorcraft_plugins::Manifest::parse(format!("{{\"params\": {}}}", deep(30_000)).as_bytes()).is_err());
        let deep = deep(100_000);
        for output in [deep.clone(), format!("{{\"objects\": {deep}}}"), format!("{{\"objects\": [{{\"kind\": \"path\", \"path\": {deep}}}]}}")] {
            assert!(vectorcraft_plugins::objects::decode(output.as_bytes()).is_err());
        }
    });
}

/// A document whose symbol `s0` and pattern `p0` are each a line stroked with the brush `loop`,
/// with an instance of the symbol and a square painted with the pattern on the layer. The brush
/// is the `kind`th of those that hold art (art, scatter, pattern), and its art is the `art`th of:
/// an instance of the symbol; that instance inside as many groups as a file holds; a square
/// painted with the pattern. So what the brush draws is drawn with the brush.
fn brushed_document(kind: usize, art: usize) -> Document {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, PatternBrush, Scatter};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, AppearanceItem, Node, NodeKind, PatternDef, Symbol};
    let mut doc = nested_document(1);
    let square = || craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 60.0, 20.0));
    let brushed = |doc: &mut Document| {
        let mut look = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::rgb8(0, 0, 0)), 4.0);
        for item in &mut look.items {
            if let AppearanceItem::Stroke(s) = item {
                s.brush = Some("loop".into());
            }
        }
        Node::path(doc.alloc_id(), square(), look)
    };
    let instance = |doc: &mut Document| Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "s0".into(), xf: craft_geom::Affine::IDENTITY });
    let painted = |doc: &mut Document| {
        let fill = Paint::Pattern { pattern: "p0".into(), xf: craft_geom::Affine::IDENTITY };
        Node::path(doc.alloc_id(), square(), Appearance::basic(fill, Paint::None, 0.0))
    };
    let (in_symbol, in_pattern) = (brushed(&mut doc), brushed(&mut doc));
    doc.symbols.push(Symbol { dynamic: false, name: "s0".into(), art: std::sync::Arc::new(in_symbol) });
    doc.patterns.push(PatternDef::new("p0", vec![std::sync::Arc::new(in_pattern)]));
    let art = match art {
        0 => instance(&mut doc),
        1 => (0..MAX_DEPTH + 4).fold(instance(&mut doc), |inner, _| Node::group(doc.alloc_id(), vec![std::sync::Arc::new(inner)])),
        _ => painted(&mut doc),
    };
    let kind = match kind {
        0 => BrushKind::Art(ArtBrush { art, ..Default::default() }),
        1 => BrushKind::Scatter(Scatter { art, ..Default::default() }),
        _ => BrushKind::Pattern(PatternBrush { side: art.clone(), start: Some(art), ..Default::default() }),
    };
    vectorcraft_brush::store(&mut doc, &[Brush { name: "loop".into(), kind }]);
    let layer = doc.layers[0].id;
    for on_layer in [instance(&mut doc), painted(&mut doc), brushed(&mut doc)] {
        doc.insert(Some(layer), usize::MAX, on_layer).unwrap();
    }
    doc
}

/// `doc` saved, opened again, drawn, exported and edited: nothing overflows.
fn art_by_name_survives(what: &str, doc: Document) {
    let (back, _) = open_deep("named.vectorcraft", &vectorcraft_format::save_file(&doc)).expect("opens");
    let mut s = vectorcraft_engine::Session::new();
    s.add_document(back, None);
    for (cmd, p) in [
        ("select.all", json!({})),
        ("document.inspect", json!({})),
        ("brush.expand", json!({})),
        ("edit.undo", json!({})),
        ("object.expand", json!({})),
        ("edit.undo", json!({})),
        ("object.outlineStroke", json!({})),
        ("edit.undo", json!({})),
        ("graph.design", json!({"paste": "deep"})),
        ("graph.create", json!({"type": "line", "x": 10, "y": 10, "width": 80, "height": 60})),
        ("graph.marker", json!({"design": "deep"})),
        ("graph.create", json!({"type": "column", "x": 10, "y": 10, "width": 80, "height": 60})),
        ("graph.column", json!({"design": "deep", "columnType": "repeating", "each": 1})),
        ("graph.design", json!({"new": "again"})),
        ("edit.copy", json!({})),
        ("edit.paste", json!({})),
    ] {
        let _ = no_panic(s.execute(cmd, &p));
        assert!(!s.doc().unwrap().doc.too_deep(None), "{what}: {cmd}");
    }
    for format in ["svg", "pdf", "eps", "png", "dxf", "emf"] {
        let _ = no_panic(s.execute("document.export", &json!({"format": format})));
    }
}

/// A test for each brush whose art is drawn with the brush itself ([`brushed_document`]).
macro_rules! brushes_drawn_with_themselves {
    ($($test:ident: $kind:literal, $art:literal;)*) => {$(
        #[test]
        fn $test() {
            on_a_small_stack(|| art_by_name_survives(stringify!($test), brushed_document($kind, $art)));
        }
    )*};
}

brushes_drawn_with_themselves! {
    an_art_brush_of_its_own_symbol: 0, 0;
    an_art_brush_of_its_own_symbol_in_deep_art: 0, 1;
    an_art_brush_painted_with_its_own_pattern: 0, 2;
    a_scatter_brush_of_its_own_symbol: 1, 0;
    a_scatter_brush_of_its_own_symbol_in_deep_art: 1, 1;
    a_scatter_brush_painted_with_its_own_pattern: 1, 2;
    a_pattern_brush_of_its_own_symbol: 2, 0;
    a_pattern_brush_of_its_own_symbol_in_deep_art: 2, 1;
    a_pattern_brush_painted_with_its_own_pattern: 2, 2;
}

#[test]
fn a_graph_design_of_deep_art_and_of_a_symbol_holding_itself_is_drawn() {
    use vectorcraft_doc::{GraphDesign, Node, NodeKind};
    on_a_small_stack(|| {
        let mut doc = symbols_document(1, 1, "s0");
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "s0".into(), xf: craft_geom::Affine::IDENTITY });
        let art = (0..MAX_DEPTH + 4).fold(instance, |inner, _| Node::group(doc.alloc_id(), vec![std::sync::Arc::new(inner)]));
        doc.graph_designs.push(GraphDesign { name: "deep".into(), art: std::sync::Arc::new(art) });
        // Nothing else in the file is nested past the cap, so the note is for the design.
        let (_, warnings) = open_deep("design.vectorcraft", &vectorcraft_format::save_file(&doc)).expect("opens");
        assert!(merged(&warnings), "{warnings:?}");
        art_by_name_survives("a graph design of deep art", doc);
    });
}

/// A layer holding `levels` groups in one another around a rectangle, each with a second
/// rectangle beside the next: `levels + 2` deep.
fn nested_document(levels: usize) -> Document {
    use vectorcraft_doc::Node;
    use vectorcraft_testkit::fixtures::DocBuilder;
    let mut b = DocBuilder::new(100.0, 100.0);
    let rect = |b: &mut DocBuilder, x: f64| b.rect_node(craft_geom::Rect::new(x, 0.0, x + 10.0, 10.0), vectorcraft_color::Color::rgb8(200, 0, 0));
    let mut inner = rect(&mut b, 0.0);
    for _ in 0..levels {
        let beside = rect(&mut b, 20.0);
        inner = Node::group(b.alloc(), vec![std::sync::Arc::new(inner), std::sync::Arc::new(beside)]);
        inner.opacity = 0.9;
    }
    b.add(inner);
    b.build()
}

#[test]
fn a_document_at_the_cap_saves_opens_and_exports() {
    on_a_small_stack(|| {
        let doc = nested_document(MAX_DEPTH - 2);
        assert!(!doc.too_deep(None));
        let back = vectorcraft_format::load_file(&vectorcraft_format::save_file(&doc)).expect("what can be made opens again");
        assert!(back.depth_notes.is_empty());
        assert_eq!(back.doc.layers, doc.layers);
        survive("at the cap", || Some(doc.clone())).unwrap();
        // Every format that keeps the nesting reads its own file back within the cap.
        let mut s = vectorcraft_engine::Session::new();
        s.add_document(doc, None);
        for format in ["svg", "pdf", "eps", "ai"] {
            let r = s.execute("document.export", &json!({"format": format})).unwrap();
            let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
            open_deep(&format!("cap.{format}"), &bytes).unwrap_or_else(|| panic!("{format} opens"));
        }
        for cmd in ["select.all", "document.inspect", "document.info", "edit.copy", "edit.paste", "object.ungroup", "edit.undo"] {
            no_panic(s.execute(cmd, &json!({}))).unwrap_or_else(|e| panic!("{cmd}: {e}"));
        }
    });
}

#[test]
fn a_native_file_nested_too_deep_is_merged_or_refused() {
    on_a_small_stack(|| {
        // Saved before the cap by a version that could still open it: opened, the deepest merged.
        let old = vectorcraft_format::save_file(&nested_document(MAX_DEPTH + 2));
        let (doc, warnings) = open_deep("old.vectorcraft", &old).expect("opens");
        assert!(merged(&warnings), "{warnings:?}");
        assert_eq!(paths_in(&doc), MAX_DEPTH + 3, "no art is lost");
        // Deeper than any version could open, and a hostile file: an error that says why. Written
        // by hand: a tree this deep can't be built and saved.
        let text = String::from_utf8(vectorcraft_format::save(&nested_document(0), false)).unwrap();
        let (open, close) = ("{\"id\":900000,\"kind\":{\"type\":\"group\",\"children\":[", "]}}");
        let at = text.find("\"children\":[").expect("the layer's children") + "\"children\":[".len();
        for levels in [100, 50_000] {
            let deep = format!("{}{}{},{}", &text[..at], open.repeat(levels), close.repeat(levels), &text[at..]);
            let e = vectorcraft_engine::cmd::fileio::load("deep.vectorcraft", deep.as_bytes()).err().expect("refused").to_string();
            assert!(e.contains("nested too deep"), "{levels}: {e}");
        }
    });
}

#[test]
fn commands_cannot_nest_deeper_than_the_cap() {
    on_a_small_stack(|| {
        let mut s = vectorcraft_engine::Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
        let mut grouped = 0;
        for _ in 0..10_000 {
            match no_panic(s.execute("object.group", &json!({}))) {
                Ok(_) => grouped += 1,
                Err(e) => assert!(e.to_string().contains(vectorcraft_engine::TOO_DEEP), "after {grouped} groups: {e}"),
            }
        }
        // The layer, the groups and the rectangle.
        assert_eq!(grouped, MAX_DEPTH - 2);
        assert!(!s.doc().unwrap().doc.too_deep(None));
        // Other ways down: a clipping mask, a copy pasted, a symbol made of it.
        for (cmd, p) in [
            ("object.clippingMask.make", json!({})),
            ("edit.copy", json!({})),
            ("edit.pasteInFront", json!({})),
            ("symbol.new", json!({"name": "deep"})),
        ] {
            let _ = no_panic(s.execute(cmd, &p));
            assert!(!s.doc().unwrap().doc.too_deep(None), "{cmd}");
        }
        survive("grouped to the cap", || Some((*s.doc().unwrap().doc).clone())).unwrap();
    });
}

/// A document whose one object is an instance of the first of `count` symbols: each symbol's art
/// is `levels` groups around an instance of the next symbol, the last one of `last`.
fn symbols_document(count: usize, levels: usize, last: &str) -> Document {
    use vectorcraft_doc::{Node, NodeKind, Symbol};
    let instance =
        |doc: &mut Document, of: String| Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: of, xf: craft_geom::Affine::IDENTITY });
    let mut doc = nested_document(1);
    for i in 0..count {
        let mut art = instance(&mut doc, if i + 1 < count { format!("s{}", i + 1) } else { last.to_string() });
        for _ in 0..levels {
            art = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(art)]);
        }
        doc.symbols.push(Symbol { dynamic: false, name: format!("s{i}"), art: std::sync::Arc::new(art) });
    }
    let first = instance(&mut doc, "s0".into());
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, first).unwrap();
    doc
}

/// `doc` saved (as an older version, or a hostile file, could have) and opened again: within the
/// caps (`kept`: as it was), drawn, exported and edited.
fn symbols_survive(what: &str, doc: Document, kept: bool) {
    let (back, warnings) = open_deep("symbols.vectorcraft", &vectorcraft_format::save_file(&doc)).expect("opens");
    assert_eq!(!warnings.iter().any(|w| w.contains("symbol instances")), kept, "{what}: {warnings:?}");
    let mut s = vectorcraft_engine::Session::new();
    s.add_document(back, None);
    for cmd in [
        "select.all",
        "document.inspect",
        "document.info",
        "object.expand",
        "symbol.breakLink",
        "object.flattenTransparency",
        "edit.copy",
        "edit.paste",
    ] {
        let _ = no_panic(s.execute(cmd, &json!({})));
        assert!(!s.doc().unwrap().doc.too_deep(None), "{what}: {cmd}");
    }
    for format in ["svg", "pdf", "eps", "png"] {
        let _ = no_panic(s.execute("document.export", &json!({"format": format})));
    }
}

#[test]
fn a_symbol_holding_itself_opens_without_the_instance() {
    on_a_small_stack(|| {
        symbols_survive("a symbol holding itself", symbols_document(1, 1, "s0"), false);
        symbols_survive("symbols holding one another", symbols_document(3, 2, "s0"), false);
    });
}

#[test]
fn symbols_in_symbols_are_drawn_only_so_deep() {
    on_a_small_stack(|| {
        // As deep as symbols draw: each one's art as deep as art goes.
        symbols_survive("symbols at the cap", symbols_document(3, MAX_DEPTH - 2, "none"), true);
        symbols_survive("symbols in symbols", symbols_document(40, MAX_DEPTH - 1, "none"), false);
        // A symbol can't be made to hold itself, or one that holds it, by editing either.
        let mut s = vectorcraft_engine::Session::new();
        s.add_document(symbols_document(2, 1, "none"), None);
        s.execute("select.all", &json!({})).unwrap();
        for (cmd, p) in [
            ("symbol.new", json!({"name": "s1"})),
            ("symbol.update", json!({"name": "s1"})),
            ("symbol.update", json!({"name": "s0"})),
            ("symbol.replace", json!({"name": "s1"})),
        ] {
            let _ = no_panic(s.execute(cmd, &p));
            assert!(!s.doc().unwrap().doc.too_deep(None), "{cmd} {p}");
        }
    });
}

/// Documents with art as deep as it is drawn, each with the name of what is nested in it. Only the deepest
/// object of each is green.
fn art_as_deep_as_it_is_drawn() -> Vec<(&'static str, Document)> {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
    use vectorcraft_doc::{Appearance, CharStyle, InlineArt, Knockout, MAX_INLINE_DEPTH, Node, NodeKind, PatternDef, Symbol, TextObject, TextRun};
    fn square(doc: &mut Document, fill: Paint) -> Node {
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
        Node::path(doc.alloc_id(), square, Appearance::basic(fill, Paint::None, 0.0))
    }
    fn red() -> Paint {
        Paint::solid(Color::rgb8(200, 0, 0))
    }
    fn green() -> Paint {
        Paint::solid(Color::rgb8(0, 255, 0))
    }
    let instance =
        |doc: &mut Document, of: String| Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: of, xf: craft_geom::Affine::IDENTITY });
    let pattern = |of: String| Paint::Pattern { pattern: of, xf: craft_geom::Affine::IDENTITY };
    // Symbols in one another, each one's art `levels` groups of a kind around the next instance.
    let nested = |levels: usize, group: &dyn Fn(&mut Document, Node) -> Node| {
        let mut doc = nested_document(1);
        // Under the layer and the first instance.
        let symbols = (MAX_DRAWN_DEPTH - 2) / (levels + 1);
        for i in 0..symbols {
            let inner = if i + 1 < symbols { instance(&mut doc, format!("s{}", i + 1)) } else { square(&mut doc, green()) };
            let art = (0..levels).fold(inner, |inner, _| group(&mut doc, inner));
            doc.symbols.push(Symbol { dynamic: false, name: format!("s{i}"), art: std::sync::Arc::new(art) });
        }
        let first = instance(&mut doc, "s0".into());
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, first).unwrap();
        doc
    };
    let plain = |doc: &mut Document, inner: Node| Node::group(doc.alloc_id(), vec![std::sync::Arc::new(inner)]);
    let clipped = |doc: &mut Document, inner: Node| {
        let children = vec![std::sync::Arc::new(square(doc, red())), std::sync::Arc::new(inner)];
        Node::new(doc.alloc_id(), NodeKind::Group { children, clip: true })
    };
    let knockout = |doc: &mut Document, inner: Node| {
        let children = vec![std::sync::Arc::new(inner), std::sync::Arc::new(square(doc, red()))];
        let mut group = Node::group(doc.alloc_id(), children);
        group.knockout = Knockout::On;
        group
    };
    // An effect on the deepest object, so the export bakes it and places every symbol before it writes.
    let around_an_effect = |doc: &mut Document, mut inner: Node| {
        if matches!(inner.kind, NodeKind::Path { .. }) {
            let offset = vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 1.0}), visible: true };
            inner.appearance.effects.push(offset);
        }
        plain(doc, inner)
    };
    // As many patterns in one another's tiles as are drawn, each one's art 29 groups around a square.
    let mut patterns = nested_document(1);
    for i in 1..=vectorcraft_doc::pattern::MAX_TILE_DEPTH {
        let fill = if i < vectorcraft_doc::pattern::MAX_TILE_DEPTH { pattern(format!("p{}", i + 1)) } else { green() };
        let inner = square(&mut patterns, fill);
        let tile = (0..29).fold(inner, |inner, _| plain(&mut patterns, inner));
        patterns.patterns.push(PatternDef::new(&format!("p{i}"), vec![std::sync::Arc::new(tile)]));
    }
    let painted = square(&mut patterns, pattern("p1".into()));
    let layer = patterns.layers[0].id;
    patterns.insert(Some(layer), usize::MAX, painted).unwrap();
    // As many symbols as are drawn in the type of one another, each one's art 28 groups around its type. No
    // symbol is deep by itself.
    let typed = |doc: &mut Document, symbol: String| {
        let mut text = TextObject::point(craft_geom::Point::new(0.0, 20.0), "", CharStyle::default());
        text.runs.push(TextRun::inline(InlineArt::new(symbol), CharStyle::default()));
        Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)))
    };
    let mut lines = nested_document(1);
    for i in 1..=MAX_INLINE_DEPTH {
        let inner = if i < MAX_INLINE_DEPTH { typed(&mut lines, format!("t{}", i + 1)) } else { square(&mut lines, green()) };
        let art = (0..28).fold(inner, |inner, _| plain(&mut lines, inner));
        lines.symbols.push(Symbol { dynamic: false, name: format!("t{i}"), art: std::sync::Arc::new(art) });
    }
    let first = typed(&mut lines, "t1".into());
    let layer = lines.layers[0].id;
    lines.insert(Some(layer), usize::MAX, first).unwrap();
    lines.resolve_inline_art();
    let documents = vec![
        ("instances", nested(0, &plain)),
        // Six symbols, each one's art 21 deep, under the layer and an instance: all 128 levels.
        ("groups", nested(20, &plain)),
        ("groups around an effect", nested(20, &around_an_effect)),
        ("clipping groups", nested(20, &clipped)),
        ("knockout groups", nested(20, &knockout)),
        ("patterns", patterns),
        ("symbols in lines of type", lines),
    ];
    for (what, doc) in &documents {
        assert!(!doc.clone().limit_depth(), "{what}: within the caps");
    }
    documents
}

/// Whether `pdf` paints the green object of [`art_as_deep_as_it_is_drawn`].
fn paints_green(pdf: &[u8]) -> bool {
    String::from_utf8_lossy(pdf).contains(" 0 1 0 rg ")
}

/// A document that draws deeper than a small stack is sized for is exported on a thread of its own with room
/// for its recursion (the engine's `on_deep_stack`), so its export takes little of the stack of the thread
/// that asks for it.
#[test]
fn art_as_deep_as_it_is_drawn_exports_to_pdf_on_a_small_stack() {
    let opts = vectorcraft_pdf::PdfOptions::uncompressed();
    for (what, doc) in art_as_deep_as_it_is_drawn() {
        let pdf = vectorcraft_testkit::with_stack(640 << 10, || vectorcraft_engine::export_pdf(&doc, &opts).unwrap());
        assert!(paints_green(&pdf), "{what}: the deepest object is written");
    }
}

/// Object › Flatten Transparency and the Flattener Preview plan on a thread of their own with room for the
/// recursion, so they take little of the stack of the thread that asks for them.
#[test]
fn art_as_deep_as_it_is_drawn_is_flattened_on_a_small_stack() {
    use std::sync::Arc;
    use vectorcraft_doc::{Knockout, Node, NodeKind};
    let documents = art_as_deep_as_it_is_drawn();
    let (_, mut doc) = documents.into_iter().find(|(what, _)| *what == "groups").expect("symbols in groups");
    let children = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
    let instance = children.last().unwrap().id;
    Arc::make_mut(children.last_mut().unwrap()).opacity = 0.5;
    // The instance in a plain group of a knockout group, above art that hides what is below it in another way:
    // the group is opened, which plans its objects first.
    let mut knockout = doc.clone();
    let (plain, around) = (knockout.alloc_id(), knockout.alloc_id());
    let children = Arc::make_mut(&mut knockout.layers[0]).children_mut().unwrap();
    let above = children.pop().unwrap();
    let mut below = children.pop().unwrap();
    let shaped = Arc::make_mut(&mut below);
    (shaped.opacity, shaped.knockout_shape) = (0.5, true);
    let mut group = Node::group(around, vec![Arc::new(Node::group(plain, vec![below, above]))]);
    group.knockout = Knockout::On;
    children.push(Arc::new(group));
    // The first symbol has two groups less, for the two around its instance.
    for _ in 0..2 {
        let inner = knockout.symbols[0].art.children().unwrap()[0].clone();
        knockout.symbols[0].art = inner;
    }
    assert!(!knockout.clone().limit_depth(), "the instance is kept in the knockout group");
    // The pixel in the middle of the green object.
    let drawn = |doc: &Document| {
        vectorcraft_testkit::raster::render_region(doc, craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0), 1.0).over_white(15, 15).map(i32::from)
    };
    for (what, doc, id) in [("an instance", doc, instance), ("a group of a knockout group", knockout, plain)] {
        let before = drawn(&doc);
        assert!(before[1] > before[0] && before[1] > before[2], "{what}: {before:?} is green");
        let flat = vectorcraft_testkit::with_stack(480 << 10, || {
            let mut s = Box::new(vectorcraft_engine::Session::new());
            s.add_document(doc, None);
            let mut regions = |params: Value| s.execute("flattener.preview", &params).unwrap()["regions"].as_array().unwrap().clone();
            let given = regions(json!({"ids": [id.0], "highlight": "transparentObjects"}));
            assert!(given.iter().any(|region| region["id"] == json!(instance.0)), "{what}: {given:?}");
            let whole = regions(json!({"highlight": "transparentObjects"}));
            assert!(!whole.is_empty(), "{what}: the whole document has transparent objects");
            s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
            s.doc().unwrap().doc.clone()
        });
        assert!(flat.node(instance).is_none_or(|n| n.opacity >= 1.0), "{what}: the instance is flat");
        let mut instances = 0;
        flat.layers.iter().for_each(|layer| {
            vectorcraft_doc::swatches::walk_with_masks(layer, &mut |n| {
                instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. }));
            });
        });
        assert_eq!(instances, 0, "{what}: the symbols are flat art");
        let after = drawn(&flat);
        assert!(before.iter().zip(after).all(|(b, a)| (b - a).abs() <= 2), "{what}: {before:?} is drawn as {after:?} when flat");
    }
}

/// Whether the layers of `doc` lead to a green object, also through the symbols and patterns that they use.
fn leads_to_green(doc: &Document) -> bool {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Node, NodeKind};
    let mut green = false;
    let mut left: Vec<&Node> = doc.layers.iter().map(|layer| &**layer).collect();
    let mut seen = std::collections::HashSet::new();
    while let Some(next) = left.pop() {
        vectorcraft_doc::swatches::walk_with_masks(next, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && seen.insert((false, symbol.as_str()))
            {
                left.extend(doc.symbol(symbol).map(|symbol| &*symbol.art));
            }
            for paint in vectorcraft_doc::swatches::node_paints(n) {
                match paint {
                    Paint::Solid { color, .. } => {
                        let [r, g, b] = color.to_rgb();
                        green |= r < 0.01 && g > 0.99 && b < 0.01;
                    }
                    Paint::Pattern { pattern, .. } if seen.insert((true, pattern.as_str())) => {
                        left.extend(doc.pattern(pattern).into_iter().flat_map(|pattern| &pattern.art).map(|art| &**art));
                    }
                    _ => {}
                }
            }
        });
    }
    green
}

/// The writers of PDF and of editable art run on the stack of the thread that calls them, so what they need for
/// each level of the art stays small. Symbols in lines of type are drawn deeper than other art
/// ([`vectorcraft_doc::MAX_INLINE_DEPTH`]), so the engine alone exports them, on a thread with more room.
#[test]
fn art_as_deep_as_it_is_drawn_is_written_on_a_small_stack() {
    let opts = vectorcraft_pdf::PdfOptions::uncompressed();
    for (what, doc) in art_as_deep_as_it_is_drawn().into_iter().filter(|(what, _)| *what != "symbols in lines of type") {
        let pdf = vectorcraft_testkit::with_stack(640 << 10, || vectorcraft_pdf::export(&doc, &opts).unwrap());
        assert!(paints_green(&pdf), "{what}: the deepest object is written");
        let editable = vectorcraft_testkit::with_stack(640 << 10, || vectorcraft_eps::export_ai_editing(&doc, &Default::default()).unwrap());
        let program = String::from_utf8_lossy(&editable.program);
        assert!(program.lines().any(|line| line.ends_with(" 0 1 0 Xa")), "{what}: the deepest object is written as editable art");
        // The program holds the symbols and patterns that no layer uses too, so the green object also has to be
        // reached from the layers. The writer follows only so many symbols in one another, and "instances" has
        // more of them.
        if what != "instances" {
            let (data, _) = vectorcraft_eps::ai_private_data(&doc, &Default::default()).unwrap();
            let (read, _) = vectorcraft_eps::ai_alone(&data.data).unwrap();
            assert!(leads_to_green(&read), "{what}: the layers lead to the deepest object");
        }
    }
}

#[test]
fn a_pattern_painting_its_own_tile_opens_without_the_paint() {
    on_a_small_stack(|| {
        use vectorcraft_color::Paint;
        use vectorcraft_doc::{Appearance, PatternDef};
        let painted = |doc: &mut Document, with: &str| {
            let fill = Paint::Pattern { pattern: with.into(), xf: craft_geom::Affine::IDENTITY };
            let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0));
            vectorcraft_doc::Node::path(doc.alloc_id(), square, Appearance::basic(fill, Paint::None, 0.0))
        };
        // One pattern painting its own tile, and two painting each other's.
        for names in [["p", "p"], ["p", "q"]] {
            let mut doc = nested_document(1);
            let (first, second) = (painted(&mut doc, names[1]), painted(&mut doc, names[0]));
            doc.patterns.push(PatternDef::new(names[0], vec![std::sync::Arc::new(first)]));
            if names[0] != names[1] {
                doc.patterns.push(PatternDef::new(names[1], vec![std::sync::Arc::new(second)]));
            }
            let on_layer = painted(&mut doc, "p");
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), usize::MAX, on_layer).unwrap();
            symbols_survive("a pattern painting its own tile", doc, false);
        }
    });
}

/// A .ai cut short inside an array or dictionary of its PDF part (found by
/// `ai_mutated_save_never_panics`): a value can't be read whole, and hayro's iterators over the
/// array's items or the dictionary's entries would panic on it.
#[test]
fn ai_cut_inside_an_array_or_dictionary_opens_without_panicking() {
    for flip in [None, Some((12262, b'/'))] {
        let mut b = saved_ai();
        if let Some((at, c)) = flip {
            b[at] = c;
        }
        b.truncate(44902.min(b.len()));
        survive("ai cut inside an array or dictionary", || vectorcraft_engine::cmd::fileio::load("saved.ai", &b).ok().map(|l| l.doc)).unwrap();
    }
}

/// Found by the fuzzer above: a shape 3.3 million points long and 50 high, with a drop shadow,
/// made the PDF export rasterise its shadow wider than the renderer can address (within the
/// effect image's area limit, past any side), which panicked.
#[test]
fn a_long_thin_shape_with_a_shadow_renders_and_exports() {
    use affinity_docs::*;
    let stream = canvas_stream(vec![with_effects(rectangle(10, (0.0, 0.0), (3_276_800.0, 50.0)), vec![shadow()])]);
    let bytes = affinity_sample_file(&stream, None);
    let doc = vectorcraft_engine::cmd::fileio::load("long.af", &bytes).unwrap().doc;
    // The shape opens whole, with its shadow, so the exports below draw the shadow that far out.
    let mut shadowed = Vec::new();
    doc.walk(|n| {
        if n.appearance.effects.iter().any(|e| e.id == "stylize.dropShadow") {
            shadowed.push(n.id);
        }
    });
    assert_eq!(shadowed.len(), 1, "one shape with a drop shadow");
    let width = doc.bounds_of(&shadowed, false).map(|r| r.width());
    assert!(width.is_some_and(|w| w > 3_000_000.0), "the shape is {width:?} pt wide");
    survive("long shape", || Some(doc)).unwrap();
}

/// A blend in `.ai` editing data, written by hand: two keys (10 pt squares, red on the left, blue on
/// the right) on a straight spine, `steps` steps drawn between them as the blend lays them out, and
/// the record (`DCBA`, Specified Steps, two keys `A` and `B`, see `vectorcraft_eps`' AI blend
/// reader).
fn blend_text(steps: usize) -> String {
    blend_text_spaced(steps, [1, 0, 0])
}

/// [`blend_text`] with the record's spacing words `spacing`: the spacing (word 1), the bits of the
/// distance (word 2, a 32-bit float) and word 4.
fn blend_text_spaced(steps: usize, spacing: [u32; 3]) -> String {
    use std::fmt::Write;
    let square = |x: f64, hidden: bool, t: f64| {
        let p = if hidden { "%_" } else { "" };
        format!("{p}0 0 0 0 {} 0 {} Xa\n{p}{x} 40 m\n{p}{x} 50 L\n{p}{} 50 L\n{p}{} 40 L\n{p}f\n", 1.0 - t, t, x + 10.0, x + 10.0)
    };
    let part = |kind: &str, id: Option<&str>| {
        let id = id.map(|i| format!("%_({i}) /String (ShapeBlendPathID) ,\n")).unwrap_or_default();
        format!("%_/ArtDictionary :\n{id}%_({kind}) /String (ShapeBlendPathType) ,\n%_;\n")
    };
    let span = 10.0 * (steps as f64 + 1.0);
    let mut s = String::from("%_0 Ae\n%_u\n");
    s += &square(0.0, true, 0.0);
    s += &part("K", Some("A"));
    s += &square(span, true, 1.0);
    s += &part("K", Some("B"));
    let _ = write!(s, "%_5 45 m\n%_{} 45 L\n%_N\n", span + 5.0);
    s += &part("S", None);
    s += "%_U\n%_9 () XW\nu\n";
    for i in 0..steps + 2 {
        let t = i as f64 / (steps as f64 + 1.0);
        s += &square(t * span, false, t);
    }
    s += "U\n9 () XW\n0 Ae\n";
    let [kind, distance, count] = spacing;
    let mut words: Vec<u32> = vec![u32::from_le_bytes(*b"DCBA"), kind, distance, 0, count, 0, 0, 0, 0, 0, 2];
    for id in ['A', 'B'] {
        words.extend([id as u32, 0, 0, 0, 0, 0]);
    }
    let hex: String = words.iter().flat_map(|w| w.to_le_bytes()).map(|b| format!("{b:02X}")).collect();
    let _ = write!(s, "(Adobe Path Blends) 1 0 {} XP\n%{hex}\n", hex.len() / 2);
    s
}

/// `.ai` editing data holding `layer_art` on one layer, compressed as the private data is.
fn ai_private(layer_art: &str) -> Vec<u8> {
    use vectorcraft_testkit::ai;
    let data = ai::editing_data(4000.0, 200.0, &ai::layer("L", layer_art));
    [b"%AI24_ZStandard_Data".as_slice(), &zstd(&data)].concat()
}

/// A blend of many steps doesn't stall the import: one within the limits (a thousand steps between
/// two keys) is checked and made live with no more measuring per object than a blend of three
/// steps, one past them keeps its drawn steps without being laid out.
#[test]
fn large_ai_blends_import_in_bounded_time() {
    // The objects laid out and the laid objects measured against drawn steps, reading `steps`.
    let work = |steps: usize, live: bool| {
        let private = ai_private(&blend_text(steps));
        let before = vectorcraft_eps::blend_work();
        let (doc, notes, read) = vectorcraft_eps::layered_ai(&private, Document::new(4000.0, 200.0), vec![], false, true, 1.0).unwrap();
        let after = vectorcraft_eps::blend_work();
        assert!(read, "{steps} steps: read from the layers ({notes:?})");
        let mut blends = 0;
        doc.walk(|n| blends += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Blend { .. })));
        assert_eq!(blends == 1, live, "{steps} steps: live {live}");
        (after.0 - before.0, after.1 - before.1)
    };
    let (small_laid, small_measured) = work(3, true);
    let (laid, measured) = work(998, true);
    assert!(small_laid > 0 && laid > small_laid, "laid out: {small_laid} for 3 steps, {laid} for 998");
    assert!(
        measured * small_laid <= 2 * small_measured * laid,
        "998 steps: {measured} measured for {laid} laid out; 3 steps: {small_measured} for {small_laid}"
    );
    assert_eq!(work(1_500, false), (0, 0), "a blend past the limits isn't laid out");
}

proptest! {
    #![proptest_config(config())]

    /// A `.ai` blend whose record, parts or drawn steps are damaged or hostile: read live, as its
    /// drawn steps, or not at all, never panicking.
    #[test]
    fn ai_blend_never_panics(steps in 1usize..6, cut in 0usize..2_500, edits in prop::collection::vec((0usize..2_500, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '/', ':', ';', '%', '_', 'K', 'S', 'A', 'B', 'u', 'U', 'F', 'X'])), 0..12)) {
        let text = mutate_text(&blend_text(steps), cut, &edits);
        let private = ai_private(&text);
        // Far-out coordinates: the check's grid saturates instead of overflowing.
        let far = ai_private(&blend_text(steps).replace(" 40 m\n", " 1e300 m\n").replace(" 50 L\n", " -1e300 L\n"));
        survive("a .ai blend far out", || Some(vectorcraft_eps::layered_ai(&far, Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap().0))?;
        survive("mutated .ai blend", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap().0))?;
    }

    /// A `.ai` blend whose record holds any spacing, distance bits (zero, negative, tiny, NaN,
    /// infinite) and step count: read live, as its drawn steps, or not at all, never panicking.
    #[test]
    fn ai_blend_spacing_never_panics(steps in 1usize..6, kind in prop_oneof![0u32..4, any::<u32>()], distance in prop_oneof![any::<u32>(), prop::sample::select(vec![0u32, 0x8000_0000, 1, 0x7f80_0000, 0xff80_0000, 0x7fc0_0000, 0x7f7f_ffff, 0x41c8_0000])], count in prop_oneof![0u32..1_100, any::<u32>()]) {
        let private = ai_private(&blend_text_spaced(steps, [kind, distance, count]));
        survive("a .ai blend's spacing", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap().0))?;
    }
}

/// A graph in `.ai` editing data, written by hand from the version 7 specification's chapter 17:
/// its data and settings on `%_` lines (cells, strings, an array, a name), then its drawn art, a bar
/// with its `Go` tag and an empty group, in a group.
fn graph_text() -> String {
    "%_Gs\n%_10 10 110 90 Gb\n%_3 0 0 12 1 1 0 0 2 30 0 Gy\n%_6 1 1 0 80 70 0 50 60 80 70 Gd\n%_0 1 Gj\n\
     %_1 () Ga 0 12 0 0 0 0 0 () 0 0 GA\n%_40 Gw\n%_2 2 1 1 Gz\n%_() Gc (East) Gc (Q1) Gc 7 Gc GC\n\
     %_Gt\n%_(Bars) GD [1 2 3] 0 Ge\n%_/Name 1 Gi\n%_0.5 G\n%_0 g\n%_GT\n\
     u\n0 0 0 1 k\n10 10 m\n10 50 L\n30 50 L\n30 10 L\nf\n%_2 0 0 0 Go\nu\nU\nU\n%_GS\n"
        .to_string()
}

proptest! {
    #![proptest_config(config())]

    /// A `.ai` graph whose records are damaged, cut or hostile never panics. With only the numbers
    /// in its records changed, the records keep their shape, and the bar still comes in.
    #[test]
    fn ai_graph_never_panics(cut in 0usize..700, edits in prop::collection::vec((0usize..700, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '[', ']', '/', '%', '_', 'G', 's', 'S', 't', 'T', 'u', 'U'])), 0..12), digits in prop::collection::vec((0usize..600, 0u8..10), 0..12)) {
        let text = mutate_text(&graph_text(), cut, &edits);
        let private = ai_private(&text);
        survive("mutated .ai graph", || Some(vectorcraft_eps::layered_ai(&private, Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap().0))?;
        let src = graph_text();
        let records = src.find("u\n0 0 0 1 k").unwrap_or(0).max(1);
        let mut kept: Vec<char> = src.chars().collect();
        for (at, d) in digits {
            if let Some(c) = kept.get_mut(at % records).filter(|c| c.is_ascii_digit()) {
                *c = char::from(b'0' + d);
            }
        }
        let (doc, notes, read) = vectorcraft_eps::layered_ai(&ai_private(&kept.into_iter().collect::<String>()), Document::new(4000.0, 200.0), vec![], false, true, 1.0).unwrap();
        prop_assert!(read, "{:?}", notes);
        let mut paths = 0;
        doc.walk(|n| paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })));
        prop_assert_eq!(paths, 1, "{:?}", notes);
        prop_assert!(notes.iter().any(|n| n.contains("graphs come in as plain art")), "{:?}", notes);
        prop_assert!(!notes.iter().any(|n| n.contains("art this can't read")), "the records aren't art: {:?}", notes);
    }
}

/// A graph in `.ai` editing data whose records read whole (version 7 specification, appendix A), of
/// a table `rows` × `cols` (its label row and column included): a series group tagged by its
/// column, and the axes on the plot's edges.
fn live_graph_text(rows: &str, cols: &str) -> String {
    format!(
        "%_Gs\n%_10 90 110 10 Gb\n%_5 0 0 14 0 1 0 0 6 44 Gy\n%_10 2 0 0 90 80 0 Gd\n\
         %_1 () Ga\n%_0 13 0 0 0 0 0 () GA\n%_2 () Ga\n%_0 14 0 0 0 0 0 () GA\n%_4 () Ga\n%_0 14 0 0 0 0 0 () GA\n\
         %_{rows} {cols} 1 1 Gz\n%_() Gc (East) Gc (Q1) Gc 5 Gc GC\n\
         u\nu\n0 0 0 1 k\n20 10 m\n20 50 L\n40 50 L\n40 10 L\nf\nU\n%_2 1 0 0 Go\nu\n0 0 0 1 K\n10 90 m\n10 10 L\n110 10 L\nS\nU\nU\n%_GS\n"
    )
}

/// [`live_graph_text`] as a pie graph with its legend in its wedge, a whole circle.
fn live_pie_text() -> String {
    live_graph_text("2", "2").replace("%_5 0 0 14", "%_8 0 0 15").replace(
        "20 10 m\n20 50 L\n40 50 L\n40 10 L\n",
        "60 50 m\n60 80 L\n76.57 80 90 66.57 90 50 C\n90 33.43 76.57 20 60 20 C\n43.43 20 30 33.43 30 50 C\n30 66.57 43.43 80 60 80 C\n60 50 L\n",
    )
}

/// [`live_graph_text`] as a scatter graph of one point: a y column and an x column.
fn live_scatter_text() -> String {
    live_graph_text("2", "3")
        .replace("%_5 0 0 14", "%_9 0 0 14")
        .replace("%_0 13", "%_0 14")
        .replace("(East) Gc (Q1) Gc 5", "(East) Gc () Gc (Q1) Gc 5 4")
}

proptest! {
    #![proptest_config(config())]

    /// A `.ai` graph that reads whole, then cut or damaged, or with a table of any size (zero, past
    /// the limits, past what memory holds), never panics, and its drawn art always comes in.
    #[test]
    fn ai_live_graph_never_panics(cut in 0usize..800, edits in prop::collection::vec((0usize..800, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '/', '%', '_', 'G', 'c', 'C', 'o', 's', 'S', 'u', 'U'])), 0..12), rows in prop_oneof![Just(2u64), 0u64..20_000, Just(u64::MAX)], cols in prop_oneof![Just(2u64), 0u64..400, Just(4_000_000_000u64)]) {
        let text = mutate_text(&live_graph_text("2", "2"), cut, &edits);
        survive("mutated live .ai graph", || Some(vectorcraft_eps::layered_ai(&ai_private(&text), Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap().0))?;
        let sized = live_graph_text(&rows.to_string(), &cols.to_string());
        let (doc, notes, read) = vectorcraft_eps::layered_ai(&ai_private(&sized), Document::new(4000.0, 200.0), vec![], false, true, 1.0).unwrap();
        prop_assert!(read, "{:?}", notes);
        let mut paths = 0;
        doc.walk(|n| paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. })));
        prop_assert_eq!(paths, 2, "{:?}", notes);
    }

    /// A `.ai` pie or scatter graph that reads whole, then cut or damaged, with any numbers for its
    /// wedge's center, its table's size and its series' column, never panics and opens as one graph at most.
    #[test]
    fn ai_live_pie_and_scatter_graphs_never_panic(cut in 0usize..800, edits in prop::collection::vec((0usize..800, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '%', '_', 'G', 'C', 'L', 'm', 'o', 's', 'S', 'u', 'U'])), 0..12), numbers in prop::array::uniform4(arb_num())) {
        let [x, y, cols, column] = &numbers;
        let (pie, scatter) = (live_pie_text(), live_scatter_text());
        let hostile = [
            pie.replace("60 50 m", &format!("{x} {y} m")).replace("60 50 L", &format!("{x} {y} L")),
            pie.replace("Gc 5 Gc", &format!("Gc {x} Gc")),
            scatter.replace("%_2 3 1 1 Gz", &format!("%_2 {cols} 1 1 Gz")),
            scatter.replace("%_2 1 0 0 Go", &format!("%_2 {column} 0 0 Go")),
        ];
        for text in [mutate_text(&pie, cut, &edits), mutate_text(&scatter, cut, &edits)].into_iter().chain(hostile) {
            let mut live = 0;
            survive("pie or scatter .ai graph", || {
                let doc = vectorcraft_eps::layered_ai(&ai_private(&text), Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap().0;
                doc.walk(|n| live += usize::from(n.extras().graph.is_some()));
                Some(doc)
            })?;
            prop_assert!(live <= 1, "{live} live graphs from a file of one");
        }
    }
}

/// The setup's definition of the design `(Bar)` that [`designed_graph_text`] draws, on the tile
/// `0 0 20 20`.
const GRAPH_DESIGN: &str = "%AI3_BeginPattern: (Bar)\n(Bar) 0 0 20 20 [\n(0 O 0 R 0 0 0 1 k) @\n(2 2 m 2 18 L 18 18 L 18 2 L f) &\n\
    (0 O 0 R 0 0 0 1 K) @\n(1 w 10 18 m 10 30 L S) &\n] E\n%AI3_EndPattern\n";

/// [`live_graph_text`] with its series drawn as a copy of the design [`GRAPH_DESIGN`], repeated.
fn designed_graph_text() -> String {
    live_graph_text("2", "2")
        .replace("Gc 5 Gc GC\n", "Gc 5 Gc GC\n%_2 Gt\n%_0 Gl\n%_(Bar) 8 16 0 GD\n%_2 Ge\n%_2 2 Gx\n%_GX\n%_GT\n")
        .replace("u\n0 0 0 1 k\n20 10 m\n20 50 L\n40 50 L\n40 10 L\nf\nU\n", "u\nu\n0 0 0 1 k\n20 10 m\n20 50 L\n40 50 L\n40 10 L\nf\nU\nU\n")
}

/// [`ai_private`] with `setup` in the setup of its editing data.
fn ai_private_with(setup: &str, layer_art: &str) -> Vec<u8> {
    use vectorcraft_testkit::ai;
    let data = ai::editing_data(4000.0, 200.0, &format!("{setup}{}", ai::layer("L", layer_art)));
    [b"%AI24_ZStandard_Data".as_slice(), &zstd(&data)].concat()
}

proptest! {
    #![proptest_config(config())]

    /// A `.ai` graph drawn with a graph design, then its definition or its records cut or damaged, with
    /// any numbers for the tile, the value a copy stands for, the design's type and the customization's
    /// column and target, never panics and opens as one graph with one design at most.
    #[test]
    fn ai_graph_designs_never_panic(cut in 0usize..900, edits in prop::collection::vec((0usize..900, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '[', ']', '@', '&', '%', '_', 'G', 'D', 'X', 'E', 'e', 't', 'T', 'u', 'U'])), 0..12), numbers in prop::array::uniform4(arb_num())) {
        let [a, b, c, d] = &numbers;
        let graph = designed_graph_text();
        for (setup, text) in [
            (mutate_text(GRAPH_DESIGN, cut, &edits), graph.clone()),
            (GRAPH_DESIGN.to_string(), mutate_text(&graph, cut, &edits)),
            (GRAPH_DESIGN.replace("(Bar) 0 0 20 20 [", &format!("(Bar) {a} {b} {c} {d} [")), graph.clone()),
            (GRAPH_DESIGN.to_string(), graph.replace("%_2 Ge", &format!("%_{a} Ge")).replace("Gc 5 Gc", &format!("Gc {b} Gc"))),
            (GRAPH_DESIGN.to_string(), graph.replace("%_0 Gl", &format!("%_{a} Gl")).replace("8 16 0 GD", &format!("{b} {c} 0 GD")).replace("%_2 2 Gx", &format!("%_{d} 2 Gx"))),
        ] {
            let (mut live, mut designs) = (0, 0);
            survive(".ai graph design", || {
                let doc = vectorcraft_eps::layered_ai(&ai_private_with(&setup, &text), Document::new(100.0, 100.0), vec![], false, true, 1.0).unwrap().0;
                doc.walk(|n| live += usize::from(n.extras().graph.is_some()));
                designs = doc.graph_designs.len();
                Some(doc)
            })?;
            prop_assert!(live <= 1 && designs <= live, "{live} live graphs and {designs} designs from a file of one");
        }
    }
}

/// The graph the fuzz test above starts from reads whole, with its design.
#[test]
fn the_fuzzed_graph_with_a_design_is_live() {
    let data = ai_private_with(GRAPH_DESIGN, &designed_graph_text());
    let (doc, notes, read) = vectorcraft_eps::layered_ai(&data, Document::new(4000.0, 200.0), vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let mut used = vec![];
    doc.walk(|n| used.extend(n.extras().graph.iter().flat_map(|g| g.series_columns.iter().flatten().map(|c| (c.design.clone(), c.each)))));
    assert_eq!(used, [("Bar".to_string(), 2.0)], "{notes:?}");
    assert_eq!(doc.graph_designs.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Bar"]);
}

/// [`live_graph_text`] with a second series, a line on the right axis, painted axis lines, and a paint for the first
/// series.
fn customized_graph_text() -> String {
    live_graph_text("2", "3")
        .replace(
            "(East) Gc (Q1) Gc 5 Gc GC\n",
            "(East) Gc (West) Gc (Q1) Gc 5 3 Gc GC\n%_2 Gt\n%_1 Gl\n%_7 0 0 14 0 1 0 0 6 45 Gy\n%_2 1 Gx\n%_GX\n\
             %_0 0 0 1 K\n%_1 w\n%_0 1 0 1 0 Gf\n%_1 Gp\n%_2 Gi\n%_17 0 Gx\n%_GX\n\
             %_0 Gl\n%_0 1 1 0 k\n%_[4 2] 1 d\n%_1 1 1 1 0 Gf\n%_2 0 Gx\n%_GX\n%_GT\n",
        )
        .replace("%_2 1 0 0 Go\n", "%_2 1 0 0 Go\nu\n0 0 0 1 K\n50 10 m\n70 50 L\nS\nU\n%_2 2 0 4 Go\n")
}

proptest! {
    #![proptest_config(config())]

    /// A `.ai` graph with a series of another type and axis and painted axis lines, then its records cut or
    /// damaged, with any numbers for the customizations' column, axis, targets and parts and for the series'
    /// style, never panics, opens as one graph at most and keeps its three drawn paths.
    #[test]
    fn ai_customized_graphs_never_panic(cut in 0usize..1200, edits in prop::collection::vec((0usize..1200, prop::sample::select(vec!['0', '9', '-', '.', ' ', '\n', '(', ')', '%', '_', 'G', 'K', 'X', 'x', 'y', 'l', 'p', 't', 'T', 'u', 'U'])), 0..12), numbers in prop::array::uniform4(arb_num())) {
        let [a, b, c, d] = &numbers;
        let graph = customized_graph_text();
        let damaged = mutate_text(&graph, cut, &edits);
        let hostile = [
            graph.replace("%_1 Gl", &format!("%_{a} Gl")).replace("%_2 1 Gx", &format!("%_{b} 1 Gx")),
            graph.replace("%_7 0 0 14 0 1 0 0 6 45 Gy", &format!("%_{a} 0 0 14 0 {b} 1 0 {c} {d} Gy")),
            graph.replace("%_1 Gp", &format!("%_{a} Gp")).replace("%_2 Gi", &format!("%_{b} Gi")).replace("%_17 0 Gx", &format!("%_{c} {d} Gx")),
            graph.replace("%_1 w", &format!("%_{a} w")).replace("%_2 2 0 4 Go", &format!("%_2 {b} {c} {d} Go")),
        ];
        for (whole, text) in std::iter::once((false, damaged)).chain(hostile.into_iter().map(|t| (true, t))) {
            let (mut live, mut paths) = (0, 0);
            survive("customized .ai graph", || {
                let doc = vectorcraft_eps::layered_ai(&ai_private(&text), Document::new(4000.0, 200.0), vec![], false, true, 1.0).unwrap().0;
                doc.walk(|n| {
                    live += usize::from(n.extras().graph.is_some());
                    paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. }));
                });
                Some(doc)
            })?;
            prop_assert!(live <= 1, "{live} live graphs from a file of one");
            prop_assert!(!whole || paths == 3, "{paths} paths: {text}");
        }
    }
}

/// The graph the fuzz test above starts from reads whole, with its series' types and axes and the paint of
/// its axis lines.
#[test]
fn the_fuzzed_graph_with_customizations_is_live() {
    let data = ai_private(&customized_graph_text());
    let (doc, notes, read) = vectorcraft_eps::layered_ai(&data, Document::new(4000.0, 200.0), vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let mut graphs = vec![];
    doc.walk(|n| graphs.extend(n.extras().graph.as_deref().cloned()));
    assert_eq!(graphs.len(), 1, "{notes:?}");
    let g = &graphs[0];
    assert_eq!([g.series_kind(0).id(), g.series_kind(1).id()], ["column", "line"]);
    assert_eq!((g.right_series.as_slice(), g.label_styles.axis_rows.is_some()), (&[1][..], true));
    let slot = &g.series_paints[0];
    assert_eq!(slot.fill, Some(vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 1.0, 1.0, 0.0))));
    let dashes = slot.stroke_style.as_ref().and_then(|s| s.dash.as_ref()).map(|d| d.pattern.clone());
    assert_eq!((slot.stroke_width, dashes), (Some(1.0), Some(vec![4.0, 2.0])));
}

/// [`live_graph_text`] with every series on the right axis, `useBothAxis` 1, set values on both value axes, and
/// both of them drawn.
fn right_axis_graph_text() -> String {
    live_graph_text("2", "2")
        .replace("0 6 44 Gy", "0 6 45 Gy")
        .replace("%_10 2 0 0 90 80 0 Gd", "%_10 2 0 1 90 80 0 Gd")
        .replace("%_2 () Ga\n%_0 14 0 0 0", "%_2 () Ga\n%_1 14 0 10 5")
        .replace("%_4 () Ga\n%_0 14 0 0 0", "%_4 () Ga\n%_1 14 0 8 2")
        .replace("%_2 1 0 0 Go", "%_2 1 0 4 Go")
        .replace("110 10 L\nS\n", "110 10 L\n110 90 L\nS\n")
}

proptest! {
    #![proptest_config(config())]

    /// A `.ai` graph with its value axis on the right or on both sides, cut or damaged, or with any numbers for
    /// `whichAxis`, `useBothAxis`, the axes' values and the tag's axis, never panics, opens as one graph at
    /// most, whose set values are finite with 100 divisions at most, and keeps its two drawn paths.
    #[test]
    fn ai_right_axis_graphs_never_panic(cut in 0usize..800, edits in prop::collection::vec((0usize..800, prop::sample::select(vec!['0', '1', '4', '5', '9', '-', '.', ' ', '\n', '(', ')', '%', '_', 'G', 'a', 'A', 'd', 'y', 'o', 'u', 'U'])), 0..12), numbers in prop::array::uniform4(arb_num())) {
        let [a, b, c, d] = &numbers;
        let graph = right_axis_graph_text();
        let hostile = [
            graph.replace("0 6 45 Gy", &format!("0 6 {a} Gy")).replace("%_10 2 0 1 ", &format!("%_10 2 0 {b} ")),
            graph.replace("%_1 14 0 8 2", &format!("%_1 14 {a} {b} {c}")).replace("%_2 1 0 4 Go", &format!("%_2 1 0 {d} Go")),
            graph.replace("%_10 2 0 1 ", "%_10 2 0 0 ").replace("%_1 14 0 10 5", &format!("%_1 14 {a} {b} {c}")),
        ];
        for (whole, text) in std::iter::once((false, mutate_text(&graph, cut, &edits))).chain(hostile.into_iter().map(|t| (true, t))) {
            let (mut graphs, mut paths) = (vec![], 0);
            survive("right axis .ai graph", || {
                let doc = vectorcraft_eps::layered_ai(&ai_private(&text), Document::new(4000.0, 200.0), vec![], false, true, 1.0).unwrap().0;
                doc.walk(|n| {
                    graphs.extend(n.extras().graph.as_deref().cloned());
                    paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. }));
                });
                Some(doc)
            })?;
            prop_assert!(graphs.len() <= 1, "{} live graphs from a file of one", graphs.len());
            for g in &graphs {
                prop_assert!(g.ticks <= 100 && g.right_ticks <= 100, "{} and {} divisions: {text}", g.ticks, g.right_ticks);
                for v in [g.axis_min, g.axis_max, g.right_axis_min, g.right_axis_max].into_iter().flatten() {
                    prop_assert!(v.is_finite(), "{v}: {text}");
                }
            }
            prop_assert!(!whole || paths == 2, "{paths} paths: {text}");
        }
    }
}

/// The graph the fuzz test above starts from reads whole, with the right axis' values on both sides.
#[test]
fn the_fuzzed_graph_on_the_right_axis_is_live() {
    let data = ai_private(&right_axis_graph_text());
    let (doc, notes, read) = vectorcraft_eps::layered_ai(&data, Document::new(4000.0, 200.0), vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let mut graphs = vec![];
    doc.walk(|n| graphs.extend(n.extras().graph.as_deref().cloned()));
    assert_eq!(graphs.len(), 1, "{notes:?}");
    let g = &graphs[0];
    assert_eq!((g.value_axis, g.separate_scales, g.right_series.as_slice()), (vectorcraft_doc::ValueAxisSide::Both, true, &[0][..]));
    assert_eq!([(g.ticks, g.axis_max), (g.right_ticks, g.right_axis_max)], [(2, Some(10.0)), (4, Some(8.0))]);
}

/// [`live_graph_text`] with two value labels, a category's name and a series' name, and the customizations that
/// give each kind of label a paint style and a character style.
fn styled_labels_graph_text() -> String {
    let label =
        |x: f64, y: f64, text: &str, size: f64| format!("0 To\n1 0 0 1 {x} {y} 0 Tp\nTP\n0 Tr\n0 1 0 0 k\n/_Helvetica {size} Tf\n({text}) Tx\nTO\n");
    let labels = [label(2.0, 10.0, "0", 7.0), label(2.0, 50.0, "5", 7.0), label(30.0, 2.0, "Q1", 8.0), label(120.0, 80.0, "East", 9.0)].concat();
    live_graph_text("2", "2")
        .replace(
            " Gc GC\n",
            " Gc GC\n%_2 Gt\n%_0 1 0 0 k\n%_1 0 1 0 0 Gf\n%_/_Helvetica 7 5 2 Tf\n%_0 0 Tl\n\
             %_1 Gp\n%_2 Gi\n%_13 0 Gx\n%_GX\n%_10 Gp\n%_14 0 Gx\n%_GX\n%_5 Gv\n%_20 0 Gx\n%_GX\n%_15 0 Gx\n%_GX\n%_GT\n",
        )
        .replace("110 10 L\nS\n", &format!("110 10 L\nS\n{labels}"))
}

proptest! {
    #![proptest_config(config())]

    /// A `.ai` graph with customized labels, cut or damaged, or with any values for the customizations' part,
    /// axis, target and value and for a label's size, place and color, never panics and opens as one graph at
    /// most, whose label styles have sizes from 0.1 to 1,296 points. Values on its `%_` lines leave it its two
    /// drawn paths. One in its drawn art can be an operator the reader doesn't know, which leaves the graph out.
    #[test]
    fn ai_graphs_with_label_styles_never_panic(cut in 0usize..1500, edits in prop::collection::vec((0usize..1500, prop::sample::select(vec!['0', '1', '5', '9', '-', '.', ' ', '\n', '(', ')', '%', '_', 'G', 'T', 'X', 'f', 'i', 'k', 'o', 'p', 'v', 'x'])), 0..12), numbers in prop::array::uniform4(arb_num())) {
        let [a, b, c, d] = &numbers;
        let graph = styled_labels_graph_text();
        // Whether the drawn art is as written, and the text.
        let hostile = [
            (false, mutate_text(&graph, cut, &edits)),
            (true, graph.replace("%_10 Gp", &format!("%_{a} Gp")).replace("%_2 Gi", &format!("%_{b} Gi")).replace("%_5 Gv", &format!("%_{c} Gv"))),
            (true, graph.replace("%_14 0 Gx", &format!("%_{a} {b} Gx")).replace("%_15 0 Gx", &format!("%_{c} {d} Gx"))),
            (false, graph.replace("Helvetica 8 Tf", &format!("Helvetica {a} Tf")).replace(" 30 2 0 Tp", &format!(" {b} {c} 0 Tp"))),
            (false, graph.replace("0 1 0 0 k", &format!("{a} {b} {c} {d} k"))),
        ];
        for (whole, text) in hostile {
            let (mut graphs, mut paths) = (vec![], 0);
            survive(".ai graph with label styles", || {
                let doc = vectorcraft_eps::layered_ai(&ai_private(&text), Document::new(4000.0, 200.0), vec![], false, true, 1.0).unwrap().0;
                doc.walk(|n| {
                    graphs.extend(n.extras().graph.as_deref().cloned());
                    paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. }));
                });
                Some(doc)
            })?;
            prop_assert!(graphs.len() <= 1, "{} live graphs from a file of one", graphs.len());
            for g in &graphs {
                let styles = &g.label_styles;
                for st in [&styles.values, &styles.categories, &styles.legend].into_iter().flatten() {
                    prop_assert!((0.1..=1296.0).contains(&st.size), "{}: {text}", st.size);
                }
            }
            prop_assert!(!whole || paths == 2, "{paths} paths: {text}");
        }
    }
}

/// The graph the fuzz test above starts from reads whole, with a style for each kind of label.
#[test]
fn the_fuzzed_graph_with_label_styles_is_live() {
    let data = ai_private(&styled_labels_graph_text());
    let (doc, notes, read) = vectorcraft_eps::layered_ai(&data, Document::new(4000.0, 200.0), vec![], false, true, 1.0).unwrap();
    assert!(read, "{notes:?}");
    let mut graphs = vec![];
    doc.walk(|n| graphs.extend(n.extras().graph.as_deref().cloned()));
    assert_eq!(graphs.len(), 1, "{notes:?}");
    let styles = &graphs[0].label_styles;
    assert_eq!([&styles.values, &styles.categories, &styles.legend].map(|st| st.as_ref().map(|st| st.size)), [Some(7.0), Some(8.0), Some(9.0)]);
}

/// The pie and scatter graphs the fuzz test above starts from read whole.
#[test]
fn the_fuzzed_pie_and_scatter_graphs_are_live() {
    let pie = live_pie_text();
    let scatter = live_scatter_text();
    for (what, text) in [("pie", pie), ("scatter", scatter)] {
        let (doc, notes, read) = vectorcraft_eps::layered_ai(&ai_private(&text), Document::new(4000.0, 200.0), vec![], false, true, 1.0).unwrap();
        assert!(read, "{what}: {notes:?}");
        let mut kinds = vec![];
        doc.walk(|n| kinds.extend(n.extras().graph.as_deref().map(|g| g.kind.id())));
        assert_eq!(kinds, [what], "{notes:?}");
    }
}

proptest! {
    #![proptest_config(config())]

    /// A stroke's arrowheads (#8188): its arrowhead entries with any scale of any kind, naming a
    /// symbol the file defines, one it doesn't or one named in Chinese, the symbol's art any run of
    /// paths (frames, samples of the line, heads, open and closed, filled, stroked or neither), at
    /// any weight, the style section cut anywhere, the line drawn as any look. Read as a `.ai` and
    /// as an EPS, then rendered.
    #[test]
    fn ai_arrowhead_strokes_never_panic(
        scale in prop_oneof![arb_num(), Just("50".to_string())],
        kind in prop::sample::select(vec!["Real", "Int", "Bool"]),
        named in prop::sample::select(vec!["W", "Missing", "\u{6954}"]),
        both in any::<bool>(),
        art in prop::collection::vec(prop::sample::select(vec![
            "-10 5 m\n10 5 L\n10 -5 L\n-10 -5 L\nn\n",
            "0 G\n1 w\n-9 0 m\n4 0 l\nS\n",
            "0 G\n0.5 w\n-9 0 m\n4 0 l\nS\n",
            "0 g\n2 3 m\n8 0 l\n2 -3 l\nf\n",
            "0 G\n1 w\n2 3 m\n8 0 l\n2 -3 l\nS\n",
            "0 g\n1e300 0 m\n-1e300 1 l\nf\n",
            "0 g\n0 0 m\n0 0 l\nf\n",
        ]), 0..6),
        width in arb_num(),
        cut in 0usize..2000,
        look in prop::sample::select(vec!["0 G\n2 w\n0 50 m\n96 50 l\nS\n0 g\n94 53 m\n100 50 l\n94 47 l\nf\n", "0 G\n2 w\n0 50 m\n100 50 l\nS\n", ""]),
    ) {
        use vectorcraft_testkit::ai;
        let symbol = format!("%AI5_Begin_NonPrinting\n%AI14_BeginSymbol\n(W)\n0 A\n0 Xw\n0 Ae\nu\n{}U\n%AI10_EndSymbol\n%AI5_End_NonPrinting--\n", art.concat());
        let start = if both { format!("{scale} /{kind} (BSArrowBeginScale) ,\n/GObjRef : ({named}) /SymbolArt ; (BSArrowBeginSymbol) ,\n") } else { String::new() };
        let styles = format!(
            "%AI9_BeginArtStyles\n/KnownStyle :\n(Arrowed) /Name ,\n/ActiveStyle :\n/CompoundFilter :\n(Chain Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /CompoundFilter :\n(Stack Style Filter) 0 0 /Filter ,\n1 /Visible ,\n\
             /BasicFilter :\n(Stroke Style Filter) 0 0 /Filter ,\n1 /Visible ,\n/Dictionary : /NotRecorded ,\n/Dictionary : /NotRecorded ,\n\
             {start}{scale} /{kind} (BSArrowEndScale) ,\n/GObjRef : ({named}) /SymbolArt ; (BSArrowEndSymbol) ,\n; (kAIBeautifulStrokesParamsDictKey) ,\n\
             /StrokeStyle : 0 R\n0 0 0 1 0 0 0 XA\n0 J 0 j {width} w 10 M []0 d\n0 XR\n1 0 Xd\n/Def ;\n (StrokeStyle) ,\n; /Dict ;\n /Part ,\n\
             /BasicFilter :\n(Conduit Filter) 0 0 /Filter ,\n1 /Visible ,\n;\n /Part ,\n;\n /Part ,\n;\n%AI9_EndArtStyles\n\
             %AI9_BeginArtStyleList\n(Arrowed)\n%AI9_EndArtStyleList\n"
        );
        let styles: String = styles.chars().take(cut).collect();
        let line = format!("0 Ae\nu\n{look}U\n%_0 50 m\n%_100 50 L\n%_N\n1 (Arrowed) XW\n");
        let data = ai::editing_data(200.0, 100.0, &format!("{symbol}{styles}{}", ai::layer("L", &line)));
        survive("arrowhead strokes", || Some(vectorcraft_eps::layered_ai(data.as_bytes(), Document::new(200.0, 100.0), vec![], false, false, 1.0).unwrap().0))?;
        let eps = ai::eps(data.as_bytes(), ai::page_ps());
        survive("arrowhead strokes in an EPS", || vectorcraft_engine::cmd::fileio::load("x.eps", &eps).ok().map(|l| l.doc))?;
    }
}
