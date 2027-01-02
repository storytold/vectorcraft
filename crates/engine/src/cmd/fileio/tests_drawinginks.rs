//! The images of CDR, FreeHand, Affinity, SVG and EPS drawings and of Word files whose inks can't be
//! kept, and the inks of a PDF's soft mask that become grays: the color settings that convert them when
//! the file opens, and when it is read into another document.

use std::collections::BTreeSet;
use std::sync::Arc;

use craft_cdr::synth::{self as cdr_synth, V, chunk, list};
use serde_json::{Value, json};
use vectorcraft_affinity::synth::{self as affinity_synth, F, Method, tag};
use vectorcraft_color::cms;

use super::*;

/// Magenta at 100%, the other inks at none.
const MAGENTA: [u8; 4] = [0, 255, 0, 0];

/// [`MAGENTA`] in the uncalibrated CMYK space, where each ink takes all of the light of its complement.
const SHOWN: [u8; 3] = [255, 0, 255];

/// A drawing of a 3 × 2 magenta bitmap, half transparent or opaque.
fn cdr(see_through: bool) -> Vec<u8> {
    let v = V(1300);
    let bitmap = |model, bpp, row: Vec<u8>| cdr_synth::Bitmap { model, bpp, width: 3, height: 2, palette: vec![], rows: vec![row.clone(), row] };
    // Model 3 holds four inks of a byte each, model 99 the opacity of a bitmap.
    let (inks, alpha) = (bitmap(3, 32, MAGENTA.repeat(3)), bitmap(99, 8, vec![128; 3]));
    let picture = cdr_synth::bmp(v, 1, &inks, see_through.then_some(&alpha));
    let object = cdr_synth::bitmap_object(v, 1, (0.0, 2.0), (3.0, 0.0), None);
    cdr_file(vec![list(b"bmpt", vec![picture])], object)
}

/// A drawing of a 1-bit bitmap whose 0 bits show a magenta outline color, on a clear ground.
fn cdr_1_bit() -> Vec<u8> {
    let v = V(1300);
    let rows = vec![vec![0b1010_0000], vec![0b0110_0000]];
    let mono = cdr_synth::Bitmap { model: 6, bpp: 1, width: 3, height: 2, palette: vec![], rows };
    let pen = cdr_synth::Pen { line_type: 2, width: 0.5, cap: 0, join: 0 };
    // Color model 2 holds four inks in percent.
    let paints = list(b"doc ", vec![chunk(b"outl", v.outline(3, pen, &cdr_synth::color(2, [0, 100, 0, 0]), &[]))]);
    let id = |n: u32| n.to_le_bytes().to_vec();
    let object = cdr_synth::bitmap_object_with(v, 1, (0.0, 2.0), (3.0, 0.0), None, &[(20, id(0)), (10, id(3))]);
    cdr_file(vec![list(b"bmpt", vec![paints, cdr_synth::bmp(v, 1, &mono, None)])], object)
}

/// A version 13 drawing of `object` on one page, with the lists `before` the page.
fn cdr_file(before: Vec<cdr_synth::Node>, object: cdr_synth::Node) -> Vec<u8> {
    let mut body = vec![chunk(b"vrsn", 1300u16.to_le_bytes().to_vec())];
    body.extend(before);
    body.push(cdr_synth::page(false, vec![cdr_synth::layer(V(1300), [0, 0, 0, 0x98], "Art", vec![object])]));
    cdr_synth::riff(1300, &body)
}

/// A FreeHand drawing that places the TIFF [`tiff`] gives.
fn freehand(see_through: bool) -> Vec<u8> {
    vectorcraft_freehand::synth::placed_image(&tiff(see_through), 9)
}

/// An SVG drawing that holds the TIFF [`tiff`] gives.
fn svg(see_through: bool) -> Vec<u8> {
    let data = vectorcraft_format::base64_encode(&tiff(see_through));
    let image = format!(r#"<image width="40" height="40" href="data:image/tiff;base64,{data}"/>"#);
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40">{image}</svg>"#).into_bytes()
}

/// The parts of a Word file whose text holds the TIFF [`tiff`] gives as a picture.
fn docx_parts(see_through: bool) -> Vec<(&'static str, Vec<u8>)> {
    let draw = "http://schemas.openxmlformats.org/drawingml/2006";
    let office = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let size = r#"cx="508000" cy="508000""#;
    let fill = r#"<pic:blipFill><a:blip r:embed="rId1"/><a:stretch/></pic:blipFill>"#;
    let picture = format!(r#"<pic:pic>{fill}<pic:spPr><a:xfrm><a:ext {size}/></a:xfrm></pic:spPr></pic:pic>"#);
    let graphic = format!("<a:graphic><a:graphicData>{picture}</a:graphicData></a:graphic>");
    let drawing = format!(r#"<w:drawing><wp:inline><wp:extent {size}/><wp:docPr id="1" name="Drawing"/>{graphic}</wp:inline></w:drawing>"#);
    let main = format!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:wp="{draw}/wordprocessingDrawing" xmlns:a="{draw}/main" xmlns:pic="{draw}/picture" xmlns:r="{office}"><w:body><w:p><w:r><w:t>Ink</w:t></w:r><w:r>{drawing}</w:r></w:p></w:body></w:document>"#
    );
    let image = format!(r#"<Relationship Id="rId1" Type="{office}/image" Target="media/image1.tif"/>"#);
    let rels = format!(r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{image}</Relationships>"#);
    vec![("word/document.xml", main.into_bytes()), ("word/_rels/document.xml.rels", rels.into_bytes()), ("word/media/image1.tif", tiff(see_through))]
}

/// A Word file of [`docx_parts`].
fn docx(see_through: bool) -> Vec<u8> {
    zip::store(&docx_parts(see_through)).unwrap()
}

/// An EPS drawing of a 1-bit image whose 1 bits, which it holds alone, show the palette's magenta, and
/// of a path filled with the same inks. The palette has tints of the ink None too, which has no plate, so
/// the image can't keep its inks.
fn eps_1_bit() -> Vec<u8> {
    let image = "<< /ImageType 1 /Width 8 /Height 2 /BitsPerComponent 1 /Decode [0 1] /ImageMatrix [8 0 0 -2 0 2] /DataSource <ffff> >> image";
    let palette = "[/Indexed [/DeviceN [/Magenta /None] /DeviceCMYK {pop 0 exch 0 0}] 1 <0000ff00>]";
    let art = format!("gsave 20 20 scale {palette} setcolorspace {image} grestore\n0 1 0 0 setcmykcolor 40 40 10 10 rectfill");
    format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n{art}\nshowpage\n%%EOF\n").into_bytes()
}

/// A 4 × 4 magenta TIFF without a profile, half transparent or opaque.
fn tiff(see_through: bool) -> Vec<u8> {
    use vectorcraft_render::encode::tiff::{ByteOrder, Compression, Image, Layout, Photometric, write};
    let samples = if see_through { 5 } else { 4 };
    let data = [0u8, 255, 0, 0, 128][..usize::from(samples)].repeat(16);
    let image = Image { width: 4, height: 4, data: &data, photometric: Photometric::Separated, samples, bits: 8, alpha: see_through };
    write(&image, &Layout { byte_order: ByteOrder::Little, compression: Compression::None, ppi: 72.0, icc: None, xmp: None }).unwrap()
}

/// An Affinity document without a profile that holds a 2 × 2 magenta pixel layer, half transparent or
/// opaque.
fn affinity(see_through: bool) -> Vec<u8> {
    // The format is 8-bit CMYK with an opacity channel.
    let mut bitmap = vec![(tag(b"Frmt"), F::Enum(4, 0)), (tag(b"BmpW"), F::I32(2)), (tag(b"BmpH"), F::I32(2))];
    // Each channel is one tile: of zeros (1), of 255 (2) or stored (4).
    let alpha = if see_through { 4 } else { 2 };
    for (state, across, down, tiles) in [
        (1, b"TWi1", b"THi1", b"Sta1"),
        (2, b"TWi2", b"THi2", b"Sta2"),
        (1, b"TWi3", b"THi3", b"Sta3"),
        (1, b"TWi4", b"THi4", b"Sta4"),
        (alpha, b"TWi5", b"THi5", b"Sta5"),
    ] {
        bitmap.extend([(tag(across), F::I32(1)), (tag(down), F::I32(1)), (tag(tiles), F::U8s(vec![state]))]);
    }
    bitmap.push((tag(b"Idx5"), F::Shared(vec![F::Def(20, vec![tag(b"Blck")], vec![(tag(b"Data"), F::Entry("d/5".into()))])])));
    let layer = F::Def(10, vec![tag(b"Rstr")], vec![(tag(b"Bitm"), F::Obj(tag(b"DyBm"), bitmap))]);
    let spread = F::Def(2, vec![tag(b"Sprd")], vec![(tag(b"SprB"), F::F64s(vec![0.0, 0.0, 40.0, 40.0])), (tag(b"Chld"), F::Shared(vec![layer]))]);
    let doc = affinity_synth::stream(&[(tag(b"DocR"), F::Def(1, vec![tag(b"DocN")], vec![(tag(b"Chld"), F::Shared(vec![spread]))]))]);
    let tile = vec![128; 256 * 256];
    affinity_synth::container(&[("doc.dat", &doc, Method::Zlib), ("d/5", &tile, Method::Zlib)], None)
}

/// The files whose inks become RGB as they are read, with their names.
fn converted() -> [(&'static str, Vec<u8>); 7] {
    [
        ("picture.cdr", cdr(true)),
        ("line-art.cdr", cdr_1_bit()),
        ("picture.fh9", freehand(true)),
        ("picture.af", affinity(true)),
        ("picture.svg", svg(true)),
        ("picture.docx", docx(true)),
        ("line-art.eps", eps_1_bit()),
    ]
}

/// Color settings with the working CMYK space `cmyk`.
fn under(cmyk: &str) -> Arc<cms::Cms> {
    Arc::new(cms::Cms::new(&cms::ColorSettings { cmyk: cmyk.into(), ..Default::default() }).unwrap())
}

/// The color settings in force while a document assigned the uncalibrated CMYK space is in front.
fn uncalibrated_in_front() -> Arc<cms::Cms> {
    cms::for_document(None, Some(cms::DEVICE_CMYK))
}

/// The colors of the visible pixels of the images `doc` stores.
fn colors(doc: &vectorcraft_doc::Document) -> BTreeSet<[u8; 3]> {
    let mut found = BTreeSet::new();
    for blob in doc.images.values() {
        let pixels = craft_image_codecs::decode(&blob.bytes).unwrap().to_rgba8();
        found.extend(pixels.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).map(|p| [p[0], p[1], p[2]]));
    }
    found
}

/// The drawing `file` read for Open as the color settings `through` are in force.
fn read(name: &str, file: &[u8], through: Arc<cms::Cms>) -> load::ReadFile {
    cms::with_active(through, || read_for_open(name, file, None, &json!({}), false, false)).unwrap()
}

/// A drawing whose inks became RGB as it was read opens in the working CMYK space in force, not in the
/// one it was read under, with the notes of a read under it. It is decoded once more for that, and not
/// again.
#[test]
fn a_drawing_whose_inks_became_rgb_opens_in_the_cmyk_space_in_force() {
    for (name, file) in converted() {
        load::DECODES.set(0);
        let mut read_before = read(name, &file, under(cms::GENERIC_CMYK));
        let first = colors(read_before.document());
        assert_eq!(first.len(), 1, "{name}: one color, {first:?}");
        assert!(!first.contains(&SHOWN), "{name}: {first:?}");
        assert_eq!(load::DECODES.get(), 1, "{name}");
        let (r, want) = cms::with_active(under(cms::DEVICE_CMYK), || {
            assert!(read_before.read_left(), "{name}: to decode again");
            read_before.finish_read().unwrap();
            assert!(!read_before.read_left(), "{name}: done");
            read_before.finish_read().unwrap();
            assert_eq!(load::DECODES.get(), 2, "{name}");
            assert_eq!(colors(read_before.document()), BTreeSet::from([SHOWN]), "{name}");
            let at_once = read_for_open(name, &file, None, &json!({}), false, false).unwrap();
            (open_read(&mut Session::new(), read_before).unwrap(), open_read(&mut Session::new(), at_once).unwrap())
        });
        assert_eq!(r["warnings"], want["warnings"], "{name}");
    }
}

/// An SVG or SVGZ read from disk whose inks became RGB is decoded again for another working CMYK space
/// from the bytes it had, also when the file is gone by then.
#[test]
fn an_svg_read_from_disk_is_decoded_again_without_its_file() {
    let dir = vectorcraft_testkit::TempDir::new("svg-inks-on-disk");
    for (name, bytes) in [("picture.svg", svg(true)), ("picture.svgz", vectorcraft_svg::compress_bytes(&svg(true)))] {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let file = OpenFile::open(&path).unwrap();
        let open = || read_input_for_open(name, file.into(), ReadFrom::default(), &json!({}), false, false, false);
        let mut read = cms::with_active(under(cms::GENERIC_CMYK), open).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(!colors(read.document()).contains(&SHOWN), "{name}");
        cms::with_active(under(cms::DEVICE_CMYK), || read.finish_read()).unwrap();
        assert_eq!(colors(read.document()), BTreeSet::from([SHOWN]), "{name}");
    }
}

/// A CDR drawing left on disk goes through the color settings that one in memory goes through, and is
/// decoded again when they change before it opens.
#[test]
fn a_drawing_on_disk_whose_inks_became_rgb_opens_in_the_cmyk_space_in_force() {
    let dir = vectorcraft_testkit::TempDir::new("drawing-inks-on-disk");
    let path = dir.join("picture.cdr");
    std::fs::write(&path, cdr(true)).unwrap();
    let name = path.to_string_lossy();
    let read = || {
        let file = OpenFile::open(&path).unwrap();
        assert!(file_opens_in_parts(&name, &file, &json!({})).unwrap());
        load::read_input_for_open(&name, file.into(), load::ReadFrom::default(), &json!({}), false, false, false).unwrap()
    };
    let mut read_before = cms::with_active(under(cms::GENERIC_CMYK), read);
    let first = colors(read_before.document());
    assert!(first.len() == 1 && !first.contains(&SHOWN), "{first:?}");
    cms::with_active(under(cms::DEVICE_CMYK), || {
        assert!(read_before.read_left());
        read_before.finish_read().unwrap();
    });
    assert_eq!(colors(read_before.document()), BTreeSet::from([SHOWN]));
}

/// Drawings and a Word file of more than [`MAX_HELD_DRAWING`] bytes whose inks become RGB, with their names.
fn large_converted() -> [(&'static str, Vec<u8>); 4] {
    let unused = MAX_HELD_DRAWING as usize;
    let (cdr, svg, eps) = (cdr(true), String::from_utf8(svg(true)).unwrap(), String::from_utf8(eps_1_bit()).unwrap());
    // A chunk that no reader uses, before the others.
    let mut large_cdr = [&cdr[..12], b"JUNK", &(unused as u32).to_le_bytes()].concat();
    large_cdr.resize(large_cdr.len() + unused, 0);
    large_cdr.extend(&cdr[12..]);
    let size = u32::try_from(large_cdr.len() - 8).unwrap();
    large_cdr[4..8].copy_from_slice(&size.to_le_bytes());
    let svg = svg.replace("</svg>", &format!("<desc>{}</desc></svg>", "x".repeat(unused)));
    let eps = eps.replace("showpage\n", &format!("showpage\n{}", "%x\n".repeat(unused / 3 + 1)));
    let mut docx = docx_parts(true);
    docx.push(("word/unused.bin", vec![0; unused]));
    let docx = zip::store(&docx).unwrap();
    [("picture.cdr", large_cdr), ("picture.svg", svg.into_bytes()), ("line-art.eps", eps.into_bytes()), ("picture.docx", docx)]
}

/// A large file whose inks became RGB is not held whole for the second decode, which reads the file on
/// disk again. One that was changed or removed by then keeps the colors it was read in, with a note. One
/// that is in memory already is decoded from there.
#[test]
fn a_large_file_whose_inks_became_rgb_is_not_held_whole() {
    let dir = vectorcraft_testkit::TempDir::new("large-drawing-inks");
    for (name, bytes) in large_converted() {
        assert!(bytes.len() as u64 > MAX_HELD_DRAWING, "{name}: {} bytes", bytes.len());
        let path = dir.join(name);
        for (then, held) in [("kept", false), ("changed", false), ("removed", false), ("removed", true)] {
            std::fs::write(&path, &bytes).unwrap();
            let file = OpenFile::open(&path).unwrap();
            if held {
                reader::Source::File(&file).whole().unwrap();
            }
            let open = || load::read_open_file_for_open(name, &file, load::ReadFrom::default(), &json!({}), false, false, false);
            let mut read = cms::with_active(under(cms::GENERIC_CMYK), open).unwrap();
            assert_eq!(file.is_held_whole(), held, "{name}");
            let first = colors(read.document());
            assert!(first.len() == 1 && !first.contains(&SHOWN), "{name}: {first:?}");
            match then {
                // The same art in another version of the file.
                "changed" => std::fs::write(&path, [bytes.as_slice(), b"\n"].concat()).unwrap(),
                "removed" => std::fs::remove_file(&path).unwrap(),
                _ => {}
            }
            let decoded_again = held || then == "kept";
            cms::with_active(under(cms::DEVICE_CMYK), || {
                assert!(read.read_left(), "{name}, {then}, held {held}: to decode again");
                read.finish_read().unwrap();
                let want = if decoded_again { BTreeSet::from([SHOWN]) } else { first };
                assert_eq!(colors(read.document()), want, "{name}, {then}, held {held}");
                let r = open_read(&mut Session::new(), read).unwrap();
                let notes = r["warnings"].as_array().map_or(0, |all| all.iter().filter(|w| *w == load::OLD_INK_COLORS).count());
                assert_eq!(notes, usize::from(!decoded_again), "{name}, {then}, held {held}: {r}");
            });
        }
    }
}

/// A drawing whose bitmaps keep their inks is decoded once, whatever the working CMYK space becomes
/// before it opens.
#[test]
fn a_drawing_whose_bitmaps_keep_their_inks_is_decoded_once() {
    for (name, file) in [
        ("picture.cdr", cdr(false)),
        ("picture.fh9", freehand(false)),
        ("picture.af", affinity(false)),
        ("picture.svg", svg(false)),
        ("picture.docx", docx(false)),
    ] {
        load::DECODES.set(0);
        let mut read = read(name, &file, under(cms::GENERIC_CMYK));
        let blobs: Vec<_> = read.document().images.values().map(|blob| (blob.mime.clone(), blob.is_cmyk())).collect();
        assert_eq!(blobs, [("image/tiff".to_string(), true)], "{name}: the inks are kept");
        cms::with_active(under(cms::DEVICE_CMYK), || {
            assert!(!read.read_left(), "{name}");
            read.finish_read().unwrap();
        });
        assert_eq!(load::DECODES.get(), 1, "{name}");
    }
}

/// The CMYK profile of the document in front does not color a drawing that opens as a document of its
/// own. One read into that document takes its colors.
#[test]
fn only_a_drawing_read_into_the_front_document_takes_its_cmyk_profile() {
    for (name, file) in converted() {
        let alone = colors(read(name, &file, under(cms::GENERIC_CMYK)).document());
        assert_eq!(alone.len(), 1, "{name}: {alone:?}");
        assert!(!alone.contains(&SHOWN), "{name}: {alone:?}");
        assert_eq!(colors(read(name, &file, uncalibrated_in_front()).document()), alone, "{name}");
        let placed = cms::with_active(uncalibrated_in_front(), || {
            // A Word file is read as text, which `load_with` doesn't take.
            let options = LoadOptions::default();
            match crate::cmd::place::text_document(name, reader::Source::Borrowed(&file), &json!({}), &options).unwrap() {
                Some((read, _)) => read.doc,
                None => load::load_with(name, &file, &options).unwrap().doc,
            }
        });
        assert_eq!(colors(&placed), BTreeSet::from([SHOWN]), "{name}");
    }
}

/// A PDF of a red square through a luminosity mask of a square filled with cyan ink, whose transfer
/// function squares its values.
fn masked_pdf() -> Vec<u8> {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let art = "1 0 0 0 k 0 0 50 100 re f";
    let form = "/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Group << /S /Transparency /CS /DeviceRGB >>";
    let group = format!("<< {form} /Length {} >>\nstream\n{art}\nendstream", art.len());
    let mask = format!("/Type /Mask /S /Luminosity /TR << /FunctionType 2 /Domain [0 1] /N 2 >> /G {} 0 R", first_extra(1));
    let resources = format!("/ExtGState << /GS0 << /SMask << {mask} >> >> >>");
    let page = PdfPage { resources, ..PdfPage::new(100.0, 100.0, "/GS0 gs 1 0 0 rg 0 0 100 100 re f") };
    pdf_with(&[page], &[&group], None)
}

/// The inks of a PDF's soft mask that become grays go through the working CMYK space when the file opens,
/// whatever document is in front, and are read again once that space changed. Those of one read into the
/// front document take its profile.
#[test]
fn a_pdf_s_mask_opens_with_the_grays_of_the_working_cmyk_space() {
    let file = masked_pdf();
    let gray = |doc: &vectorcraft_doc::Document| {
        let mut art = None;
        doc.walk(|n| art = art.take().or_else(|| n.extras().mask.as_ref().map(|m| Arc::clone(&m.art))));
        let mut rgb = None;
        vectorcraft_doc::swatches::node_colors(&art.expect("a mask"), &mut |c, _| rgb = rgb.or(Some(c.to_rgb()[0])));
        rgb.expect("a gray in the mask")
    };
    let mut alone = read("art.pdf", &file, under(cms::GENERIC_CMYK));
    let first = gray(alone.document());
    assert_eq!(gray(read("art.pdf", &file, uncalibrated_in_front()).document()), first);
    let placed = cms::with_active(uncalibrated_in_front(), || load::load_with("art.pdf", &file, &LoadOptions::default()).unwrap().doc);
    let shown = gray(&placed);
    assert!((shown - first).abs() > 0.02, "{shown} and {first}");
    cms::with_active(under(cms::DEVICE_CMYK), || {
        assert!(alone.read_left());
        alone.finish_read().unwrap();
        assert!(!alone.read_left());
    });
    assert_eq!(gray(alone.document()), shown);
}

/// File › Place takes the images of an SVG, Word or EPS file whose inks can't be kept into a document
/// through the CMYK profile that document is assigned, also when another document is in front while the
/// file is read.
#[test]
fn a_placed_file_s_images_take_the_cmyk_profile_of_the_document() {
    // An assigned profile becomes the process-wide active one: assign it in a separate test process.
    if !crate::tests::in_own_process("cmd::fileio::tests_drawinginks::a_placed_file_s_images_take_the_cmyk_profile_of_the_document") {
        return;
    }
    for (name, file) in [("picture.svg", svg(true)), ("picture.docx", docx(true)), ("line-art.eps", eps_1_bit())] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        let data = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&file)});
        let job = s.prepare_place(&data).unwrap();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        assert_eq!(cms::active_settings().cmyk, cms::GENERIC_CMYK, "{name}: the document in front has no profile");
        let read = job.read().unwrap();
        s.execute("document.activate", &json!({"index": 0})).unwrap();
        s.place_read(read).unwrap();
        assert_eq!(colors(&s.doc().unwrap().doc), BTreeSet::from([SHOWN]), "{name}");
    }
}

/// An SVG file in `dir` that links to the half transparent TIFF [`tiff`] gives → the paths of both.
fn linked_svg(dir: &std::path::Path) -> (String, std::path::PathBuf) {
    let (path, image) = (dir.join("linked.svg"), dir.join("ink.tif"));
    let art = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><image width="40" height="40" href="ink.tif"/></svg>"#;
    std::fs::write(&image, tiff(true)).unwrap();
    std::fs::write(&path, art).unwrap();
    (path.to_string_lossy().into_owned(), image)
}

/// How many of the warnings of `reply` say that images keep the colors they were read with.
fn old_color_notes(reply: &Value) -> usize {
    reply["warnings"].as_array().map_or(0, |all| all.iter().filter(|w| *w == load::OLD_INK_COLORS).count())
}

/// An SVG, Word or EPS file whose inks became RGB is read again when its document is assigned another
/// CMYK profile before the art goes in. An image the SVG links to stays as it was first read, with a
/// note, when its file is gone by then.
#[test]
fn a_placed_file_is_read_again_for_the_cmyk_profile_its_document_has_by_then() {
    // An assigned profile becomes the process-wide active one: assign it in a separate test process.
    if !crate::tests::in_own_process("cmd::fileio::tests_drawinginks::a_placed_file_is_read_again_for_the_cmyk_profile_its_document_has_by_then") {
        return;
    }
    let place = |params: &Value, once_read: &dyn Fn()| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let read = s.prepare_place(params).unwrap().read().unwrap();
        once_read();
        s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        let r = s.place_read(read).unwrap();
        (colors(&s.doc().unwrap().doc), old_color_notes(&r))
    };
    let shown = BTreeSet::from([SHOWN]);
    for (name, file) in [("picture.svg", svg(true)), ("picture.docx", docx(true)), ("line-art.eps", eps_1_bit())] {
        let data = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&file)});
        assert_eq!(place(&data, &|| {}), (shown.clone(), 0), "{name}");
    }

    let dir = vectorcraft_testkit::TempDir::new("drawing-inks");
    let (path, image) = linked_svg(&dir);
    assert_eq!(place(&json!({"path": path}), &|| {}), (shown.clone(), 0), "the linked file is there");
    let first = colors(read("picture.svg", &svg(true), under(cms::GENERIC_CMYK)).document());
    assert_ne!(first, shown);
    let gone = place(&json!({"path": path}), &|| std::fs::remove_file(&image).unwrap());
    assert_eq!(gone, (first, 1), "the linked file is gone");
}

/// A placed SVG accepts the same file found beside it and keeps the first image over a different file of the same name.
#[test]
fn a_placed_svg_keeps_its_image_over_a_same_name_substitute() {
    if !crate::tests::in_own_process("cmd::fileio::tests_drawinginks::a_placed_svg_keeps_its_image_over_a_same_name_substitute") {
        return;
    }
    let dir = vectorcraft_testkit::TempDir::new("placed-svg-link-substitute");
    let assets = dir.join("assets");
    std::fs::create_dir(&assets).unwrap();
    let path = dir.join("linked.svg");
    let image = assets.join("ink.tif");
    std::fs::write(
        &path,
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><image width="40" height="40" href="assets/ink.tif"/></svg>"#,
    )
    .unwrap();
    let first = colors(read("picture.svg", &svg(true), under(cms::GENERIC_CMYK)).document());
    let shown = BTreeSet::from([SHOWN]);
    assert_ne!(first, shown);
    for same in [false, true] {
        std::fs::write(&image, tiff(true)).unwrap();
        std::fs::write(dir.join("ink.tif"), tiff(same)).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        s.execute("edit.assignProfile", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
        let placed = s.prepare_place(&json!({"path": path})).unwrap().read().unwrap();
        std::fs::remove_file(&image).unwrap();
        s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        let r = s.place_read(placed).unwrap();
        assert_eq!(&colors(&s.doc().unwrap().doc), if same { &shown } else { &first }, "{r}");
        assert_eq!(old_color_notes(&r), usize::from(!same), "{r}");
    }
}

/// An opened SVG file keeps the image it links to, in the colors it was read with and with a note, when
/// the image's file is gone before the drawing is read again for another working CMYK space.
#[test]
fn an_opened_svg_keeps_a_linked_image_whose_file_is_gone_by_the_second_read() {
    let dir = vectorcraft_testkit::TempDir::new("drawing-inks");
    let (path, image) = linked_svg(&dir);
    let file = std::fs::read(&path).unwrap();
    let open = || read_for_open(&path, &file, Some(path.clone()), &json!({}), false, false);
    let mut read = cms::with_active(under(cms::GENERIC_CMYK), open).unwrap();
    let first = colors(read.document());
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(!first.contains(&SHOWN), "{first:?}");
    std::fs::remove_file(&image).unwrap();
    cms::with_active(under(cms::DEVICE_CMYK), || {
        assert!(read.read_left(), "to decode again");
        read.finish_read().unwrap();
        assert!(!read.read_left(), "it isn't tried again");
        assert_eq!(colors(read.document()), first);
        let r = open_read(&mut Session::new(), read).unwrap();
        assert_eq!(old_color_notes(&r), 1, "{r}");
    });
}

/// The decoded bytes of each image object, in visiting order, with `None` for previews and missing images.
fn image_bytes(doc: &vectorcraft_doc::Document) -> Vec<Option<Arc<Vec<u8>>>> {
    let mut bytes = Vec::new();
    doc.visit_images(|_, image| {
        bytes.push(doc.images.get(&image.key).filter(|blob| !blob.is_proxy()).map(|blob| Arc::clone(&blob.bytes)));
    });
    bytes
}

/// An opened SVG keeps both images when the linked TIFF found by name is gone before the second read.
#[test]
fn an_opened_svg_keeps_a_linked_image_found_by_name_on_the_first_read() {
    let dir = vectorcraft_testkit::TempDir::new("drawing-inks");
    let (path, image) = (dir.join("linked.svg"), dir.join("ink.tif"));
    let path = path.to_str().unwrap();
    let tiff = tiff(true);
    let data = vectorcraft_format::base64_encode(&tiff);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40">
        <image width="40" height="40" href="data:image/tiff;base64,{data}"/>
        <image x="40" width="40" height="40" href="assets/ink.tif"/>
    </svg>"#
    );
    std::fs::write(path, &svg).unwrap();
    std::fs::write(&image, tiff).unwrap();

    let open = || read_for_open(path, svg.as_bytes(), Some(path.to_owned()), &json!({}), false, false);
    let mut read = cms::with_active(under(cms::GENERIC_CMYK), open).unwrap();
    let first = image_bytes(read.document());
    assert!(matches!(first.as_slice(), [Some(_), Some(_)]));

    std::fs::remove_file(image).unwrap();
    cms::with_active(under(cms::DEVICE_CMYK), || {
        assert!(read.read_left());
        read.finish_read().unwrap();
        assert_eq!(image_bytes(read.document()), first);
        assert!(!read.read_left());
        let r = open_read(&mut Session::new(), read).unwrap();
        assert_eq!(old_color_notes(&r), 1, "{r}");
    });
}

/// An opened SVG keeps the image it read first when that link goes missing and another becomes available on the second read.
#[test]
fn an_opened_svg_keeps_its_first_image_when_a_different_link_becomes_available() {
    let dir = vectorcraft_testkit::TempDir::new("drawing-inks");
    let (path, a, b) = (dir.join("linked.svg"), dir.join("a.tif"), dir.join("b.tif"));
    let path = path.to_str().unwrap();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40">
        <image width="40" height="40" href="a.tif"/>
        <image x="40" width="40" height="40" href="b.tif"/>
    </svg>"#;
    std::fs::write(path, svg).unwrap();
    let tiff = tiff(true);
    std::fs::write(&a, &tiff).unwrap();

    let open = || read_for_open(path, svg, Some(path.to_owned()), &json!({}), false, false);
    let mut read = cms::with_active(under(cms::GENERIC_CMYK), open).unwrap();
    let first = image_bytes(read.document());
    assert!(matches!(first.as_slice(), [Some(_), None]));

    std::fs::remove_file(a).unwrap();
    std::fs::write(b, tiff).unwrap();
    cms::with_active(under(cms::DEVICE_CMYK), || {
        assert!(read.read_left());
        read.finish_read().unwrap();
        assert_eq!(image_bytes(read.document()), first);
        let r = open_read(&mut Session::new(), read).unwrap();
        assert_eq!(old_color_notes(&r), 1, "{r}");
    });
}

/// The linked files of an SVG that the import doesn't find are read once more when the drawing is read again,
/// so that the images checked are the ones it opens with.
#[test]
fn an_opened_svg_reads_its_links_once_for_each_read_of_the_drawing() {
    let dir = vectorcraft_testkit::TempDir::new("drawing-inks");
    let path = dir.join("linked.svg");
    let path = path.to_str().unwrap();
    let tiff = tiff(true);
    let data = vectorcraft_format::base64_encode(&tiff);
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="40">
        <image width="40" height="40" href="data:image/tiff;base64,{data}"/>
        <image x="40" width="40" height="40" href="assets/ink.tif"/>
    </svg>"#
    );
    std::fs::write(path, &svg).unwrap();
    std::fs::write(dir.join("ink.tif"), tiff).unwrap();

    let open = || read_for_open(path, svg.as_bytes(), Some(path.to_owned()), &json!({}), false, false);
    load::LINK_READS.set(0);
    let mut read = cms::with_active(under(cms::GENERIC_CMYK), open).unwrap();
    assert_eq!(load::LINK_READS.get(), 1);
    cms::with_active(under(cms::DEVICE_CMYK), || {
        read.finish_read().unwrap();
        assert_eq!(load::LINK_READS.get(), 2, "one more");
        assert!(matches!(image_bytes(read.document()).as_slice(), [Some(_), Some(_)]));
        assert_eq!(colors(read.document()), BTreeSet::from([SHOWN]));
        assert!(!read.read_left());
        let r = open_read(&mut Session::new(), read).unwrap();
        assert_eq!(old_color_notes(&r), 0, "{r}");
    });
}

/// An SVG whose only inks are those of a linked file that the import doesn't find has that file read again
/// for another working CMYK space. A cancel leaves it to do. The first image stays, with a note, when the
/// file is gone by then.
#[test]
fn an_opened_svg_keeps_the_image_of_a_linked_file_that_is_gone_when_it_is_read_again() {
    use crate::cancel::{CancelToken, scope};
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><image width="40" height="40" href="assets/ink.tif"/></svg>"#;
    for gone in [false, true] {
        let dir = vectorcraft_testkit::TempDir::new("drawing-inks");
        let (path, image) = (dir.join("linked.svg"), dir.join("ink.tif"));
        let path = path.to_str().unwrap();
        std::fs::write(path, svg).unwrap();
        std::fs::write(&image, tiff(true)).unwrap();
        let open = || read_for_open(path, svg, Some(path.to_owned()), &json!({}), false, false);
        let mut read = cms::with_active(under(cms::GENERIC_CMYK), open).unwrap();
        let first = image_bytes(read.document());
        assert!(matches!(first.as_slice(), [Some(_)]), "gone: {gone}: found by its name");
        if gone {
            std::fs::remove_file(&image).unwrap();
        }
        cms::with_active(under(cms::DEVICE_CMYK), || {
            let token = CancelToken::new();
            token.cancel();
            assert!(matches!(scope(&token, None, || read.finish_read()), Err(crate::EngineError::Cancelled)), "gone: {gone}");
            assert_eq!(image_bytes(read.document()), first, "gone: {gone}: canceled");
            assert!(read.read_left(), "gone: {gone}: left to do");
            read.finish_read().unwrap();
            assert!(!read.read_left(), "gone: {gone}: done");
            if gone {
                assert_eq!(image_bytes(read.document()), first, "the first image");
            } else {
                assert_eq!(colors(read.document()), BTreeSet::from([SHOWN]));
            }
            let r = open_read(&mut Session::new(), read).unwrap();
            assert_eq!(old_color_notes(&r), usize::from(gone), "gone: {gone}: {r}");
        });
    }
}

/// The 1-bit image of an EPS file shows the color a path filled with the same inks does in the working
/// CMYK space, whatever profile the document in front is assigned.
#[test]
fn a_1_bit_image_opens_in_the_color_of_a_path_of_the_same_inks() {
    let file = read("line-art.eps", &eps_1_bit(), uncalibrated_in_front());
    let mut fills = vec![];
    file.document().walk(|n| {
        fills.extend(n.appearance.items.iter().filter_map(|item| match item {
            vectorcraft_doc::AppearanceItem::Fill(fill) => fill.paint.color(),
            _ => None,
        }));
    });
    assert_eq!(fills, [vectorcraft_color::Color::cmyk(0.0, 1.0, 0.0, 0.0)]);
    let [r, g, b, _] = cms::with_active(cms::working(), || fills[0].to_rgba8(1.0));
    assert_ne!([r, g, b], SHOWN);
    assert_eq!(colors(file.document()), BTreeSet::from([[r, g, b]]));
}
