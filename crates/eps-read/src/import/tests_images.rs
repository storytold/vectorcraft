//! Image data read as the PostScript Language Reference (3rd ed.) defines it: several data sources
//! read in turn (§4.10 "Images", `image` and `colorimage` in chapter 8), rows padded to a whole
//! byte at every bit depth and odd widths (§4.10), and Flate predictors undone row by row (§3.13,
//! `FlateDecode` parameters) (#498). CMYK images keep their ink amounts, as the Decode array
//! reads their samples, and their transparent pixels become an opacity mask. CCITT fax data
//! (`CCITTFaxDecode`: ITU-T T.4 Group 3 and T.6 Group 4) decodes to rows of 1-bit samples.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use fax::{BitWriter, Bits};
use vectorcraft_color::Paint;
use vectorcraft_doc::cmyk::Inks;
use vectorcraft_doc::coarse_images::NEAREST_SIZE;
use vectorcraft_doc::{ColorMode, Document, ImageBlob, Node, NodeKind};

use super::data::LOST_CMYK;
use super::import;
use super::tests::{all, eps, fastest_png, fill, objects, read};
use super::tests_generators::pixel;

/// Each pixel of the first image, row by row.
pub(super) fn pixels(r: &crate::Imported, w: u32, h: u32) -> Vec<[u8; 4]> {
    assert!(!r.preview && r.warnings.is_empty(), "{:?}", r.warnings);
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| pixel(&r.document, x, y)).collect()
}

/// The first image object.
pub(super) fn first_image(r: &crate::Imported) -> Arc<Node> {
    assert!(!r.preview && r.warnings.is_empty(), "{:?}", r.warnings);
    all(&r.document).into_iter().find(|n| matches!(n.kind, NodeKind::Image(_))).expect("an image")
}

/// The blob of image object `n`.
pub(super) fn blob<'d>(r: &'d crate::Imported, n: &Node) -> &'d ImageBlob {
    let NodeKind::Image(im) = &n.kind else { panic!("an image: {n:?}") };
    &r.document.images[&im.key]
}

/// The ink amounts of the first image, a CMYK TIFF.
pub(super) fn inks(r: &crate::Imported) -> Inks {
    let b = blob(r, &first_image(r));
    assert_eq!(b.mime, "image/tiff");
    b.cmyk().expect("CMYK samples")
}

/// A CMYK image whose four data sources are procedures reading one file, a row of one ink each:
/// the image operator calls them in turn, so each gets its own rows. Read one after the other,
/// the cyan source took the first four rows of all four inks and the image came out in
/// horizontal bands (#498).
#[test]
fn procedures_reading_one_file_are_read_in_turn() {
    // 3 × 2 pixels; rows: C M Y K of row 0, then of row 1.
    let rows = ["ff0000", "00ff00", "000000", "000000", "000000", "000000", "ffff00", "0000ff"];
    let r = read(&format!(
        "/DeviceCMYK setcolorspace 30 20 scale /f currentfile /ASCIIHexDecode filter def \
         << /ImageType 1 /Width 3 /Height 2 /BitsPerComponent 8 /Decode [0 1 0 1 0 1 0 1] /ImageMatrix [3 0 0 -2 0 2] \
         /MultipleDataSources true /DataSource [ {{f 3 string readstring pop}} {{f 3 string readstring pop}} \
         {{f 3 string readstring pop}} {{f 3 string readstring pop}} ] >> image\n{}>",
        rows.concat()
    ));
    let (cyan, magenta, yellow, black, white) = ([255, 0, 0, 0], [0, 255, 0, 0], [0, 0, 255, 0], [0, 0, 0, 255], [0, 0, 0, 0]);
    let want = [cyan, magenta, white, yellow, yellow, black].concat();
    assert_eq!(inks(&r).data, want);

    // The operand form: `{r} {g} {b} true 3 colorimage`, procedures reading one file.
    let r = read(
        "30 20 scale /f currentfile /ASCIIHexDecode filter def \
         3 2 8 [3 0 0 -2 0 2] {f 3 string readstring pop} {f 3 string readstring pop} {f 3 string readstring pop} true 3 colorimage\n\
         ff0000 00ff00 0000ff 102030 405060 708090>",
    );
    assert_eq!(pixels(&r, 3, 2), [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [16, 64, 112, 255], [32, 80, 128, 255], [48, 96, 144, 255]]);
}

/// Separate strings and files as the sources: each is read for its own plane, whatever the row.
#[test]
fn separate_sources_keep_their_planes() {
    let r = read("30 20 scale 3 2 8 [3 0 0 -2 0 2] <ff0000102030> <00ff00405060> <0000ff708090> true 3 colorimage");
    assert_eq!(pixels(&r, 3, 2), [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [16, 64, 112, 255], [32, 80, 128, 255], [48, 96, 144, 255]]);
}

/// An image of indexes into a table of tints of inks without plates takes the colors of the tint transform,
/// with a warning about the spot inks.
#[test]
fn an_indexed_image_over_inks_goes_through_the_tint_transform() {
    let r = read(
        "[/Indexed [/DeviceN [/One /Two] /DeviceRGB { 0 }] 1 <ff0000ff>] setcolorspace 30 20 scale \
         << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent 8 /Decode [0 255] /ImageMatrix [2 0 0 -1 0 1] /DataSource <0001> >> image",
    );
    assert!(matches!(&r.warnings[..], [w] if w.contains("mix spot inks")), "{:?}", r.warnings);
    assert_eq!([0, 1].map(|x| pixel(&r.document, x, 0)), [[255, 0, 0, 255], [0, 255, 0, 255]]);
}

/// A program run from a file (`filter cvx exec`, as Ghostscript's `eps2write` runs each page's
/// content) reads data through `currentfile` from that file, right after the operator that reads
/// it (PLRM 3rd ed., `currentfile`, <https://www.adobe.com/jp/print/postscript/pdfs/PLRM.pdf>): an image's
/// samples, kept after it as an inline image keeps them, plain or up to `~>` through
/// `SubFileDecode` and `ASCII85Decode`.
#[test]
fn image_data_comes_from_the_file_being_run() {
    let r = read(
        "currentfile 0 (endstream) /SubFileDecode filter cvx exec\n\
         30 20 scale 3 2 8 [3 0 0 -2 0 2] currentfile /ASCIIHexDecode filter false 3 colorimage\n\
         ff0000 00ff00 0000ff 102030 405060 708090>\n\
         endstream\n",
    );
    assert_eq!(pixels(&r, 3, 2), [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [16, 32, 48, 255], [64, 80, 96, 255], [112, 128, 144, 255]]);
    let r = read(
        "/ID { 3 1 8 [3 0 0 -1 0 1] currentfile 0 (~>) /SubFileDecode filter /ASCII85Decode filter false 3 colorimage } def\n\
         currentfile 0 (endstream) /SubFileDecode filter cvx exec\n\
         30 20 scale ID\n\
         rr<$!rr<$!rr~>\n\
         endstream\n",
    );
    assert_eq!(pixels(&r, 3, 1), [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]);
    super::tests::check(
        "/ok false def currentfile 0 (endstream) /SubFileDecode filter cvx exec\n\
         currentfile 4 string readstring WXYZ pop (WXYZ) eq /ok exch def\n\
         endstream\nok",
    );
}

/// An image whose procedure reads its rows with `readhexstring` comes out with the same pixels as
/// the same samples given as one hexadecimal string, with the digits broken by CR LF, LF, tabs,
/// spaces and characters that are not digits, read from the program's own file and from a file
/// being run.
#[test]
fn hex_rows_read_by_a_procedure_match_a_hexadecimal_string() {
    let rgb: Vec<u8> = (0..36u32).map(|i| (i * 37 % 256) as u8).collect();
    let digits = hex(&rgb);
    let breaks = ["\r\n", "\n", "\t", " z", "%"];
    let broken: String = digits.as_bytes().chunks(5).zip(breaks.iter().cycle()).map(|(d, b)| format!("{}{b}", String::from_utf8_lossy(d))).collect();
    let want = pixels(&read(&format!("10 10 scale 4 3 8 [4 0 0 -3 0 3] <{digits}> false 3 colorimage")), 4, 3);
    assert_eq!(want, rgb.chunks(3).map(|p| [p[0], p[1], p[2], 255]).collect::<Vec<_>>());
    let image = "10 10 scale 4 3 8 [4 0 0 -3 0 3] {currentfile 12 string readhexstring pop} false 3 colorimage";
    assert_eq!(pixels(&read(&format!("{image}\r\n{broken}\n")), 4, 3), want);
    assert_eq!(pixels(&read(&format!("currentfile 0 (endstream) /SubFileDecode filter cvx exec\n{image}\n{broken}\nendstream\n")), 4, 3), want);
}

/// A filter waits until it is first read, then reads the file it was made over, wherever the
/// program runs by then: one over the program's own file, read in a file being run, and one over
/// a file being run, read in a file that one runs.
#[test]
fn filters_read_the_file_they_were_made_over() {
    super::tests::check(
        "/f currentfile /ASCIIHexDecode filter def\n\
         currentfile 0 (endstream) /SubFileDecode filter cvx exec\n\
         /s f 3 string readstring pop def\n\
         endstream\n\
         616263>\n\
         s (abc) eq",
    );
    super::tests::check(
        "currentfile 0 (endstream) /SubFileDecode filter cvx exec\n\
         /g currentfile /ASCIIHexDecode filter def\n\
         currentfile 0 (endinner) /SubFileDecode filter cvx exec\n\
         /t g 3 string readstring pop def\n\
         endinner\n\
         78797A>\n\
         endstream\n\
         t (xyz) eq",
    );
}

/// LZW data (`LZWDecode`, `EarlyChange` 1, PDF 32000 §7.4.4.2) decodes: the specification's
/// example, whose third code is the entry that code adds; data long enough that the table grows
/// past 511, 1023 and 2047 entries (9-, 10-, 11- and 12-bit codes) and is cleared and grown again;
/// and a code past the end of the table is an `ioerror`, the art after it left out.
#[test]
fn lzw_data_decodes_at_every_code_width() {
    super::tests::check("<800B6050220C0C8501> /LZWDecode filter 20 string readstring pop (-----A---B) eq");
    let mut x = 0x2545_F491_u32;
    let data: Vec<u8> = (0..12_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 24) as u8
        })
        .collect();
    let lzw = craft_stream_codecs::lzw::encode(&data, true);
    super::tests::check(&format!(
        "/f <{}> /LZWDecode filter def f {} string readstring exch <{}> eq and f read {{ pop false }} {{ true }} ifelse and",
        hex(&lzw),
        data.len(),
        hex(&data)
    ));
    // A clear-table code, then code 300 while the table ends at 257.
    let r = read("0 0 10 10 rectfill <804B00> /LZWDecode filter 4 string readstring 20 20 10 10 rectfill");
    assert_eq!(super::tests::objects(&r.document).len(), 1, "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("ioerror") && w.contains("LZWDecode")), "{:?}", r.warnings);
}

/// CMYK samples keep their ink amounts in a CMYK TIFF: in the operand and dictionary forms, from
/// hex and binary data, from one source or one a component, at 4, 8 and 16 bits, read through
/// the Decode array. Gray and RGB images stay PNGs.
#[test]
fn cmyk_images_keep_their_ink_amounts() {
    let want = [10, 20, 30, 40, 0, 102, 127, 8];
    let r = read("30 20 scale 2 1 8 [2 0 0 -1 0 1] <0a141e28 00667f08> false 4 colorimage");
    assert_eq!(inks(&r), Inks::new(2, 1, want.to_vec()).unwrap());
    assert!(first_image(&r).extras().mask.is_none(), "an opaque image has no mask");
    let r = read("30 20 scale 2 1 8 [2 0 0 -1 0 1] <0a00> <1466> <1e7f> <2808> true 4 colorimage");
    assert_eq!(inks(&r).data, want, "one source a component");
    let wide: String = want.iter().map(|v| format!("{:04x}", u16::from(*v) * 257)).collect();
    let r = read(&format!("30 20 scale 2 1 16 [2 0 0 -1 0 1] <{wide}> false 4 colorimage"));
    assert_eq!(inks(&r).data, want, "16 bits");
    let r = read("30 20 scale 2 1 4 [2 0 0 -1 0 1] <f0800f0f> false 4 colorimage");
    assert_eq!(inks(&r).data, [255, 0, 136, 0, 0, 255, 0, 255], "4 bits");
    // Binary data after the operator, with a Decode array that inverts the samples.
    let samples: String = want.iter().map(|v| char::from(*v)).collect();
    let r = read(&format!(
        "/DeviceCMYK setcolorspace 30 20 scale << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent 8 /Decode [1 0 1 0 1 0 1 0] \
         /ImageMatrix [2 0 0 -1 0 1] /DataSource currentfile >> image\n{samples}"
    ));
    assert_eq!(inks(&r).data, want.map(|v| 255 - v), "binary, inverted");
    let r = read(
        "[/ICCBased << /N 4 >>] setcolorspace 30 20 scale << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent 8 \
         /ImageMatrix [2 0 0 -1 0 1] /DataSource <0a141e28 00667f08> >> image",
    );
    assert_eq!(inks(&r).data, want, "ICC-based with four components");
    for program in ["30 20 scale 2 1 8 [2 0 0 -1 0 1] <0a141e 00667f> false 3 colorimage", "30 20 scale 2 1 8 [2 0 0 -1 0 1] <0a14> image"] {
        let r = read(program);
        assert_eq!(blob(&r, &first_image(&r)).mime, "image/png", "{program}");
    }
}

/// The transparent pixels of a CMYK image (`MaskColor`, an ImageType 3 mask) become its opacity
/// mask, a grayscale image over it as in PDF import, and the inks stay as they are. A key color
/// that no pixel has adds no mask.
#[test]
fn masked_cmyk_images_keep_their_inks_and_carry_the_mask_as_an_opacity_mask() {
    let data = "/Width 2 /Height 1 /BitsPerComponent 8 /Decode [0 1 0 1 0 1 0 1] /ImageMatrix [2 0 0 -1 0 1] /DataSource <0a141e28 00667f08>";
    let keyed = format!("/DeviceCMYK setcolorspace 30 20 scale << /ImageType 4 {data} /MaskColor [10 20 30 40] >> image");
    let stencil = format!(
        "/DeviceCMYK setcolorspace 30 20 scale << /ImageType 3 /InterleaveType 3 /DataDict << /ImageType 1 {data} >> \
         /MaskDict << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent 1 /Decode [0 1] /ImageMatrix [2 0 0 -1 0 1] /DataSource <40> >> >> image"
    );
    for (program, alpha) in [(&keyed, [0, 255]), (&stencil, [255, 0])] {
        let r = read(program);
        assert_eq!(inks(&r).data, [10, 20, 30, 40, 0, 102, 127, 8], "the inks as they were: {program}");
        let n = first_image(&r);
        let mask = n.extras().mask.as_ref().expect("an opacity mask");
        let gray = craft_image_codecs::decode(&blob(&r, &mask.art).bytes)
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
            .to_luma8();
        assert_eq!(gray.into_raw(), alpha, "the mask's values: {program}");
        assert_eq!(n.geometric_bounds(), mask.art.geometric_bounds(), "the mask covers the image");
    }
    let r = read(&keyed.replace("[10 20 30 40]", "[1 2 3 4]"));
    assert!(first_image(&r).extras().mask.is_none());
}

/// Images come in as PNGs written with fast compression, which keeps a file with large images
/// quick to open: an RGB image, and the opacity mask of a masked CMYK image.
#[test]
fn images_and_their_masks_are_stored_with_fast_compression() {
    let r = read("30 20 scale 3 2 8 [3 0 0 -2 0 2] <ff0000102030> <00ff00405060> <0000ff708090> true 3 colorimage");
    let b = blob(&r, &first_image(&r));
    assert_eq!(b.mime, "image/png");
    assert!(fastest_png(&b.bytes), "the RGB image");
    let r = read(
        "/DeviceCMYK setcolorspace 30 20 scale << /ImageType 4 /Width 2 /Height 1 /BitsPerComponent 8 /Decode [0 1 0 1 0 1 0 1] \
         /ImageMatrix [2 0 0 -1 0 1] /DataSource <0a141e28 00667f08> /MaskColor [10 20 30 40] >> image",
    );
    let n = first_image(&r);
    let mask = blob(&r, &n.extras().mask.as_ref().expect("an opacity mask").art);
    assert_eq!(mask.mime, "image/png");
    assert!(fastest_png(&mask.bytes), "the opacity mask");
}

/// A CMYK JPEG gives its samples as stored, for the Decode array to read: Adobe's inverted
/// samples with `[1 0 1 0 1 0 1 0]`, the ink amounts themselves with `[0 1 0 1 0 1 0 1]`.
#[test]
fn cmyk_jpegs_keep_their_ink_amounts() {
    use vectorcraft_render::encode::jpeg::{ColorModel, JpegOptions, encode};
    let want: Vec<u8> = [[0, 0, 0, 0], [255, 0, 0, 0], [10, 20, 30, 40], [0, 102, 255, 0]].concat();
    // The encoder stores Adobe's inverted samples of the ink amounts it is given.
    let jpeg = |inks: &[u8]| {
        let o = JpegOptions { color_model: ColorModel::Cmyk, embed_icc: false, ..JpegOptions::default() };
        encode(inks, 2, 2, 100, None, &o).unwrap().iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let inverted: Vec<u8> = want.iter().map(|v| 255 - v).collect();
    for (decode, data) in [("[1 0 1 0 1 0 1 0]", jpeg(&want)), ("[0 1 0 1 0 1 0 1]", jpeg(&inverted))] {
        let r = read(&format!(
            "/DeviceCMYK setcolorspace 30 30 scale << /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 8 /Decode {decode} \
             /ImageMatrix [2 0 0 -2 0 2] /DataSource currentfile /ASCIIHexDecode filter /DCTDecode filter >> image\n{data}>"
        ));
        let got = inks(&r).data;
        assert_eq!(got.len(), want.len(), "{decode}: {got:?}");
        assert!(got.iter().zip(&want).all(|(a, b)| a.abs_diff(*b) <= 3), "{decode}: {got:?}");
    }
}

/// The bits a fax encoder writes, in order.
#[derive(Clone, Default)]
struct Written(Rc<RefCell<Vec<Bits>>>);

impl BitWriter for Written {
    type Error = std::convert::Infallible;

    fn write(&mut self, bits: Bits) -> Result<(), Self::Error> {
        self.0.borrow_mut().push(bits);
        Ok(())
    }
}

/// A 70 × 7 picture, `true` for black: a white row and a black row (runs past 63 take a make-up
/// code), then runs of several lengths.
pub(super) fn picture() -> Vec<Vec<bool>> {
    (0..7).map(|y| (0..70).map(|x| if y < 2 { y == 1 } else { (x * (y + 2) / 5 + y) % 3 == 0 }).collect()).collect()
}

/// `row` as one-dimensional runs (modified Huffman), white and black in turn from a white one
/// (ITU-T T.4 §4.1.1).
fn runs(row: &[bool]) -> Vec<Bits> {
    let mut out = vec![];
    let (mut x, mut black) = (0, false);
    while x < row.len() {
        let n = row[x..].iter().take_while(|b| **b == black).count();
        let code = |n: usize| if black { fax::maps::black::encode(n as u16) } else { fax::maps::white::encode(n as u16) }.unwrap();
        if n >= 64 {
            out.push(code(n & !63));
        }
        out.push(code(n % 64));
        (x, black) = (x + n, !black);
    }
    out
}

/// `rows` as CCITT data. With `k` below 0 it is Group 4 (each row coded against the one above,
/// ITU-T T.6), ending with EOFB. Otherwise it is Group 3 (T.4): one-dimensional rows, and with `k`
/// above 0 every `k`th row from the first one-dimensional and the others coded against the row
/// above, each after its tag bit. Group 3 rows follow an EOL when `eol`, and six end the data.
/// With `aligned`, each row (its EOL first) and the six EOLs at the end start at a byte.
pub(super) fn fax_data(rows: &[Vec<bool>], k: i32, eol: bool, aligned: bool) -> Vec<u8> {
    let written = Written::default();
    let mut encoder = fax::encoder::Encoder::new(written.clone());
    let mut bits: Vec<Bits> = vec![];
    let align = |bits: &mut Vec<Bits>| {
        let used: usize = bits.iter().map(|b| usize::from(b.len)).sum();
        if aligned && !used.is_multiple_of(8) {
            bits.push(Bits { data: 0, len: (8 - used % 8) as u8 });
        }
    };
    for (i, row) in rows.iter().enumerate() {
        let at = written.0.borrow().len();
        encoder.encode_line(row.iter().map(|b| if *b { fax::Color::Black } else { fax::Color::White }), row.len() as u16).unwrap();
        let two_d = written.0.borrow()[at..].to_vec();
        align(&mut bits);
        if k < 0 {
            bits.extend(two_d);
            continue;
        }
        if eol {
            bits.push(fax::maps::EOL);
        }
        let one_d = k == 0 || i % k as usize == 0;
        if k > 0 {
            bits.push(Bits { data: u16::from(one_d), len: 1 });
        }
        bits.extend(if one_d { runs(row) } else { two_d });
    }
    if k < 0 {
        bits.extend([fax::maps::EOL, fax::maps::EOL]);
    } else if eol {
        align(&mut bits);
        let end: &[Bits] = if k > 0 { &[fax::maps::EOL, Bits { data: 1, len: 1 }] } else { &[fax::maps::EOL] };
        bits.extend(end.repeat(6));
    }
    let mut w = fax::VecWriter::new();
    for b in bits {
        w.write(b).unwrap();
    }
    w.finish()
}

/// Bytes as hexadecimal digits.
fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

/// Images read through `CCITTFaxDecode` draw: Group 4, Group 3 one-dimensional and Group 3 mixed
/// one- and two-dimensional (ITU-T T.4 and T.6), with and without EOLs, with rows starting at a
/// byte, ended by a row count (`EndOfBlock false`) or by the end-of-block code, which overrides
/// `Rows`. `BlackIs1` gives black as 1 bits, so the image comes out inverted unless a Decode array
/// of `[1 0]` reads it.
#[test]
fn ccitt_fax_images_draw() {
    let rows = picture();
    let want: Vec<u8> = rows.concat().iter().map(|black| if *black { 0 } else { 255 }).collect();
    let cases = [
        (-1, false, false, "/K -1 /Columns 70"),
        (-1, false, false, "/K -1 /Columns 70 /Rows 4"),
        (-1, false, false, "/K -1 /Columns 70 /Rows 7 /EndOfBlock false"),
        (-1, false, true, "/K -1 /Columns 70 /EncodedByteAlign true"),
        (0, false, false, "/Columns 70 /Rows 7"),
        (0, true, false, "/Columns 70 /EndOfLine true"),
        (0, true, false, "/Columns 70 /Rows 4 /EndOfLine true"),
        (0, true, true, "/Columns 70 /Rows 7 /EndOfLine true /EncodedByteAlign true"),
        (2, true, false, "/K 2 /Columns 70 /Rows 7 /EndOfLine true"),
        (3, true, false, "/K 3 /Columns 70 /EndOfLine true"),
    ];
    for (k, eol, aligned, params) in cases {
        let data = hex(&fax_data(&rows, k, eol, aligned));
        for (black_is_1, decode, inverted) in [("", "", false), (" /BlackIs1 true", "", true), (" /BlackIs1 true", " /Decode [1 0]", false)] {
            let r = read(&format!(
                "30 20 scale << /ImageType 1 /Width 70 /Height 7 /BitsPerComponent 1{decode} /ImageMatrix [70 0 0 -7 0 7] \
                 /DataSource currentfile /ASCIIHexDecode filter << {params}{black_is_1} >> /CCITTFaxDecode filter >> image\n{data}>"
            ));
            let got: Vec<u8> = pixels(&r, 70, 7).iter().map(|p| if inverted { 255 - p[0] } else { p[0] }).collect();
            assert_eq!(got, want, "{params}{black_is_1}{decode}");
        }
    }
}

/// Binary CCITT data right after the operator that reads it: an image mask paints its black
/// pixels, and the program goes on after the data's end-of-block code (EOFB in Group 4, RTC in
/// Group 3, its EOLs followed by tag bits in two-dimensional data).
#[test]
fn ccitt_fax_data_in_the_program_ends_at_its_end_of_block() {
    let rows = picture();
    for (k, eol, aligned, params) in [
        (-1, false, false, "/K -1 /Columns 70"),
        (0, true, false, "/Columns 70 /EndOfLine true"),
        (0, true, true, "/Columns 70 /EndOfLine true /EncodedByteAlign true"),
        (2, true, false, "/K 2 /Columns 70 /Rows 7 /EndOfLine true"),
        (3, true, true, "/K 3 /Columns 70 /EndOfLine true /EncodedByteAlign true"),
    ] {
        let mut file = eps("");
        file.truncate(file.len() - "\nshowpage\n%%EOF\n".len());
        file.extend_from_slice(
            format!("gsave 30 20 scale 70 7 false [70 0 0 -7 0 7] currentfile << {params} >> /CCITTFaxDecode filter imagemask\n").as_bytes(),
        );
        file.extend(fax_data(&rows, k, eol, aligned));
        file.extend_from_slice(b"\ngrestore 1 0 0 setrgbcolor 50 50 10 10 rectfill\nshowpage\n%%EOF\n");
        let r = import(&file).unwrap();
        assert!(first_image(&r).extras().colorize.is_some(), "{params}");
        // Black where it paints, in the grayscale image the fill color colorizes.
        let painted: Vec<bool> = pixels(&r, 70, 7).iter().map(|p| p[0] == 0).collect();
        assert_eq!(painted, rows.concat(), "{params}");
        assert!(all(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Path { .. })), "the rectangle after the data is drawn: {params}");
    }
}

/// Damaged CCITT data keeps the rows decoded before the damage, and damage in the first row
/// stops the program. Parameters past the limits are refused.
#[test]
fn damaged_or_oversized_ccitt_fax_data() {
    let rows = picture();
    // Four rows, then an end-of-block code read as a fifth row: the four rows draw.
    let data = hex(&fax_data(&rows[..4], -1, false, false));
    let r = read(&format!(
        "30 20 scale 70 7 1 [70 0 0 -7 0 7] currentfile /ASCIIHexDecode filter << /K -1 /Columns 70 /Rows 7 /EndOfBlock false >> \
         /CCITTFaxDecode filter image\n{data}>"
    ));
    let got: Vec<u8> = pixels(&r, 70, 7).iter().map(|p| p[0]).collect();
    let want: Vec<u8> = rows[..4].concat().iter().map(|black| if *black { 0 } else { 255 }).collect();
    assert_eq!(got[..4 * 70], want);
    for (params, why) in [
        ("/K -1 /Columns 70 /Rows 7", "ioerror in `filter`: CCITTFaxDecode"),
        ("/K -1 /Columns 65535 /Rows 100000 /EndOfBlock false", "decoded data is too large"),
        ("/K -1 /Columns 65536", "rangecheck in `filter`: CCITTFaxDecode"),
        ("/K -1 /Columns 0", "rangecheck in `filter`: CCITTFaxDecode"),
        ("/K -1 /Columns 70 /Rows -1", "rangecheck in `filter`: CCITTFaxDecode"),
    ] {
        let program = format!("0 0 10 10 rectfill 30 20 scale 70 7 1 [70 0 0 -7 0 7] <0000000000> << {params} >> /CCITTFaxDecode filter image");
        let r = import(&eps(&program)).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains(why)), "{params}: {:?}", r.warnings);
        assert!(!all(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Image(_))), "{params}");
    }
}

/// Rows of an odd width at 1, 2, 4, 12 and 16 bits a sample start at a byte (their last byte
/// padded), in one source and in several.
#[test]
fn rows_of_every_depth_start_at_a_byte() {
    // 3 pixels a row, two rows: 0, max, mid / max, 0, 0 (grey), each row padded.
    let cases = [
        (1, "a0 80"),                  // 101(00000) 100(00000)
        (2, "cc c0"),                  // 11 00 11 (00), 11 00 00 (00)
        (4, "f0 80 f0 00"),            // f 0 8 (0), f 0 0 (0)
        (12, "fff0008000 fff0000000"), // fff 000 800 (0), fff 000 000 (0)
        (16, "ffff00008000 ffff00000000"),
    ];
    for (bpc, data) in cases {
        let data = data.replace(' ', "");
        let r = read(&format!("30 20 scale 3 2 {bpc} [3 0 0 -2 0 2] <{data}> image"));
        let px: Vec<u8> = pixels(&r, 3, 2).iter().map(|p| p[0]).collect();
        let want: &[u8] = match bpc {
            1 => &[255, 0, 255, 255, 0, 0],
            2 => &[255, 0, 255, 255, 0, 0],
            4 => &[255, 0, 136, 255, 0, 0],
            12 => &[255, 0, 128, 255, 0, 0],
            _ => &[255, 0, 128, 255, 0, 0],
        };
        assert_eq!(px, want, "{bpc} bits");
    }
    // Several 4-bit sources, odd width: each plane's rows padded on their own.
    let r = read("30 20 scale 3 2 4 [3 0 0 -2 0 2] <f0f000f0> <0f00f000> <00f00ff0> true 3 colorimage");
    let (on, off) = (255, 0);
    let want = [[on, off, off], [off, on, off], [on, off, on], [off, on, off], [off, off, on], [on, off, on]];
    assert_eq!(pixels(&r, 3, 2), want.map(|[r, g, b]| [r, g, b, 255]));
}

/// A PNG-predicted Flate image of an odd width: every row filter (None, Sub, Up, Average, Paeth)
/// undone on its own row.
#[test]
fn predicted_rows_of_an_odd_width() {
    // 3 RGB pixels a row, five rows; each row predicted with its own filter.
    let raw: Vec<[u8; 9]> = (0..5u8).map(|y| std::array::from_fn(|i| (i as u8).wrapping_mul(29).wrapping_add(y.wrapping_mul(53)))).collect();
    let mut encoded = vec![];
    let mut prev = [0u8; 9];
    for (kind, row) in raw.iter().enumerate() {
        encoded.push(kind as u8);
        for i in 0..9 {
            let a = if i >= 3 { row[i - 3] } else { 0 };
            let b = prev[i];
            let c = if i >= 3 { prev[i - 3] } else { 0 };
            let pred = match kind {
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => {
                    let p = i16::from(a) + i16::from(b) - i16::from(c);
                    let (pa, pb, pc) = ((p - i16::from(a)).abs(), (p - i16::from(b)).abs(), (p - i16::from(c)).abs());
                    if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    }
                }
                _ => 0,
            };
            encoded.push(row[i].wrapping_sub(pred));
        }
        prev = *row;
    }
    let r = read(&format!(
        "/DeviceRGB setcolorspace 30 50 scale << /ImageType 1 /Width 3 /Height 5 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [3 0 0 -5 0 5] \
         /DataSource currentfile /ASCII85Decode filter << /Predictor 15 /Colors 3 /Columns 3 >> /FlateDecode filter >> image\n{}",
        crate::ps::ascii85(&crate::ps::deflate(&encoded))
    ));
    let want: Vec<[u8; 4]> = raw.iter().flat_map(|row| (0..3).map(move |x| [row[3 * x], row[3 * x + 1], row[3 * x + 2], 255])).collect();
    assert_eq!(pixels(&r, 3, 5), want);
}

/// Rows of `bpc`-bit samples packed from the high bit (16-bit ones big-endian), each row padded to
/// a whole byte.
fn packed(rows: &[Vec<u32>], bpc: usize) -> Vec<u8> {
    let mut out = vec![];
    for row in rows {
        let mut bytes = vec![0u8; (row.len() * bpc).div_ceil(8)];
        for (k, v) in row.iter().enumerate() {
            if bpc == 16 {
                bytes[2 * k..2 * k + 2].copy_from_slice(&(*v as u16).to_be_bytes());
            } else {
                let bit = k * bpc;
                bytes[bit / 8] |= (*v as u8) << (8 - bpc - bit % 8);
            }
        }
        out.extend(bytes);
    }
    out
}

/// A TIFF-predicted Flate stream (Predictor 2, horizontal differencing: ISO 32000-1 §7.4.4.4) at
/// 1, 2, 4, 8 and 16 bits a component, gray and RGB, five pixels a row: each component is the
/// difference from the same component of the pixel to its left, within its bit width, and each
/// row starts again. The filter gives back the samples before differencing, read here as 8-bit
/// gray pixels one byte each.
#[test]
fn tiff_predicted_rows_at_every_depth() {
    let columns = 5;
    let mut wrong = vec![];
    for bpc in [1, 2, 4, 8, 16] {
        for colors in [1, 3] {
            let max = (1u32 << bpc) - 1;
            let rows: Vec<Vec<u32>> =
                (0..3u32).map(|y| (0..(columns * colors) as u32).map(|i| (i * i * 40_503 + i * 7 + y * 12_345 + 1) & max).collect()).collect();
            let differenced: Vec<Vec<u32>> = rows
                .iter()
                .map(|row| (0..row.len()).map(|i| if i < colors { row[i] } else { row[i].wrapping_sub(row[i - colors]) & max }).collect())
                .collect();
            let (want, data) = (packed(&rows, bpc), packed(&differenced, bpc));
            let width = want.len() / 3;
            let r = read(&format!(
                "30 30 scale << /ImageType 1 /Width {width} /Height 3 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [{width} 0 0 -3 0 3] \
                 /DataSource currentfile /ASCII85Decode filter << /Predictor 2 /Colors {colors} /BitsPerComponent {bpc} /Columns {columns} >> \
                 /FlateDecode filter >> image\n{}",
                crate::ps::ascii85(&crate::ps::deflate(&data))
            ));
            let got: Vec<u8> = pixels(&r, width as u32, 3).iter().map(|p| p[0]).collect();
            if got != want {
                wrong.push(format!("{bpc} bits, {colors} colors: {got:?}, not {want:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An image over the reader's pixel cap is read at a lower resolution, or when its data is too
/// large to hold left out with its data skipped; either way the program goes on after the data,
/// as reading the whole image would leave it: the art after it is read, not the data as
/// PostScript. Here the data ends at its `~>` (an inline image of a content stream run as a file,
/// as PDF-reading prologs write it), at a `SubFileDecode` end string, and at the end of
/// compressed data that is read whole.
#[test]
fn the_data_of_an_image_too_large_to_read_is_skipped() {
    let after = "0 0 1 setrgbcolor 10 10 80 80 rectfill";
    let packed = crate::ps::ascii85(&crate::ps::deflate(&[0u8; 64]));
    for program in [
        format!(
            "/ID {{ << /ImageType 1 /Width 10000 /Height 10000 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [1 0 0 1 0 0] \
             /DataSource currentfile 0 (~>) /SubFileDecode filter /ASCII85Decode filter /FlateDecode filter >> \
             /DeviceRGB setcolorspace image }} def\n\
             currentfile 0 (endstream) /SubFileDecode filter cvx exec\nID\n{packed}\n{after}\nendstream\n"
        ),
        format!("10000 10000 8 [1 0 0 1 0 0] currentfile /ASCIIHexDecode filter false 3 colorimage\n0a1b 2c3d 4e5f>\n{after}"),
        format!(
            "10000 10000 8 [1 0 0 1 0 0] currentfile 0 (%%EndData) /SubFileDecode filter /ASCII85Decode filter /FlateDecode filter image\n\
             {packed}\n%%EndData\n{after}"
        ),
        format!("10000 10000 true [1 0 0 1 0 0] currentfile /ASCII85Decode filter imagemask\n{packed}\n{after}"),
    ] {
        let r = read(&program);
        assert!(r.warnings.iter().any(|w| w.contains("too large to read") || w.contains("lower resolution")), "{program}: {:?}", r.warnings);
        let o = super::tests::objects(&r.document);
        let last = o.last().expect("the art after the image");
        assert_eq!(super::tests::fill(last), Some(&vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0))), "{program}");
    }
}

/// An image of more pixels than the reader's cap (2^26) is read at a lower resolution, every
/// second sample of every second row here, over the same area, with a note; not left out.
#[test]
fn an_image_over_the_pixel_cap_is_read_at_a_lower_resolution() {
    // 9000 × 8000 one-bit samples, every row the same: its left half ones, painted.
    let row = format!("{}{}", "ff".repeat(563), "00".repeat(562));
    let r = read(&format!("0 0 1 setrgbcolor 13500 12000 scale 9000 8000 true [9000 0 0 -8000 0 8000] <{row}> imagemask"));
    assert!(r.warnings.iter().any(|w| w.contains("lower resolution")), "{:?}", r.warnings);
    let image = all(&r.document).into_iter().find(|n| matches!(n.kind, NodeKind::Image(_))).expect("an image");
    assert!(image.extras().colorize.is_some());
    let NodeKind::Image(im) = &image.kind else { panic!("an image") };
    assert_eq!((im.width, im.height), (4500, 4000));
    // Its 4500 × 4000 pixels cover the 13,500 × 12,000 points the image does.
    let corner = im.xf * kurbo::Point::new(4500.0, 4000.0);
    let origin = im.xf * kurbo::Point::ZERO;
    assert!(((corner - origin).x.abs() - 13500.0).abs() < 1e-6 && ((corner - origin).y.abs() - 12000.0).abs() < 1e-6, "{:?}", im.xf);
    // Its own samples are 1.5 points across, too fine for hard pixels, though those read are 3.
    assert!(!image.extras().pixelated);
    // Left half painted (black in the grayscale image the fill color colorizes), right half not.
    assert_eq!(pixel(&r.document, 100, 2000)[0], 0);
    assert_eq!(pixel(&r.document, 4400, 2000)[0], 255);
}

/// An image over the pixel cap whose samples are more data than the reader holds (9500 × 9500
/// RGB is 270 MB) is read at a lower resolution too when Flate or LZW compresses it last: only
/// the rows it reads are kept as they are decoded.
#[test]
fn an_image_of_more_data_than_the_reader_holds_keeps_only_the_rows_it_reads() {
    let (w, h) = (9500usize, 9500usize);
    let mut samples = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        let px: [u8; 3] = if y < h / 2 { [255, 0, 0] } else { [0, 0, 255] };
        samples.extend(std::iter::repeat_n(px, w).flatten());
    }
    let data = crate::ps::ascii85(&crate::ps::deflate(&samples));
    drop(samples);
    let r = read(&format!(
        "95 95 scale {w} {h} 8 [{w} 0 0 -{h} 0 {h}] currentfile /ASCII85Decode filter /FlateDecode filter false 3 colorimage\n{data}\n\
         0 1 0 setrgbcolor 0 0 0.1 0.1 rectfill"
    ));
    assert!(r.warnings.iter().any(|w| w.contains("lower resolution")), "{:?}", r.warnings);
    let NodeKind::Image(im) = &all(&r.document).into_iter().find(|n| matches!(n.kind, NodeKind::Image(_))).expect("an image").kind else {
        panic!("an image")
    };
    assert_eq!((im.width, im.height), (4750, 4750));
    // The rows read from the top half are red, from the bottom half blue.
    assert_eq!(pixel(&r.document, 10, 10), [255, 0, 0, 255]);
    assert_eq!(pixel(&r.document, 10, 4740), [0, 0, 255, 255]);
    // The art after the data is read.
    assert_eq!(super::tests::objects(&r.document).len(), 2);
}

/// An image too large to read even at a lower resolution (its samples are more data than the
/// reader holds) is left out, and its data is skipped: when a procedure reads it, the procedure
/// is called until the data ends; when its first filter decompresses to more than the reader
/// holds (and can't be read a row at a time), the compressed data (Flate, LZW or run-length) is
/// measured without keeping it. The reader holds 1 MiB here, and each filter's data decompresses
/// to 2 MiB: Flate and LZW data is measured in full (run-length data is measured by its run
/// lengths, without decoding it).
#[test]
fn the_data_of_an_image_too_large_to_hold_is_skipped() {
    const LIMIT: usize = 1 << 20;
    const DECODED: usize = 2 * LIMIT;
    let after = "0 0 1 setrgbcolor 10 10 80 80 rectfill";
    let zeros = crate::ps::deflate(&vec![0u8; DECODED]);
    // Predicted rows aren't decoded a row at a time: such an image is left out.
    let mut flate =
        b"10000 10000 8 [1 0 0 1 0 0] currentfile << /Predictor 15 /Colors 3 /Columns 10000 >> /FlateDecode filter false 3 colorimage\n".to_vec();
    flate.extend(&zeros);
    flate.extend(format!("\n{after}").as_bytes());
    // The same through LZW, which counts the codes up to its end-of-data code.
    let mut lzw =
        b"10000 10000 8 [1 0 0 1 0 0] currentfile << /Predictor 15 /Colors 3 /Columns 10000 >> /LZWDecode filter false 3 colorimage\n".to_vec();
    lzw.extend(craft_stream_codecs::lzw::encode(&vec![0u8; DECODED], true));
    lzw.extend(format!("\n{after}").as_bytes());
    // Run-length data isn't decoded a row at a time either: a literal run of three bytes, runs of
    // 128 bytes, and the end-of-data byte (128) after which the art follows. The literal ends in
    // 200 and every run repeats 200, so a count that lands on a wrong byte reads each 200 as a
    // run's length and stays off by one.
    let mut run_length = b"10000 10000 8 [1 0 0 1 0 0] currentfile /RunLengthDecode filter false 3 colorimage\n".to_vec();
    run_length.extend([2, 200, 200, 200]);
    run_length.extend([129u8, 200].repeat(DECODED / 128));
    run_length.push(128);
    run_length.extend(format!("\n{after}").as_bytes());
    for (program, measured) in [
        (
            format!(
                "/F currentfile 0 (%%EndData) /SubFileDecode filter def \
                 10000 10000 8 [1 0 0 1 0 0] {{ F 4096 string readstring pop }} false 3 colorimage\n@@@@ not PostScript @@@@\n%%EndData\n{after}"
            )
            .into_bytes(),
            0,
        ),
        (flate, DECODED as u64),
        (lzw, DECODED as u64),
        (run_length, 0),
    ] {
        let text = String::from_utf8_lossy(program.get(..120).unwrap_or(&program)).into_owned();
        let mut file = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".to_vec();
        file.extend(&program);
        file.extend(b"\nshowpage\n%%EOF\n");
        let before = crate::import::data::measured();
        let r = crate::import::data::with_data_limit(LIMIT, || import(&file)).unwrap();
        assert_eq!(crate::import::data::measured() - before, measured, "{text}");
        assert!(r.warnings.iter().any(|w| w.contains("too large to read")), "{text}: {:?}", r.warnings);
        let o = super::tests::objects(&r.document);
        assert_eq!(o.len(), 1, "{text}: {:?}", r.warnings);
        assert_eq!(super::tests::fill(&o[0]), Some(&vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0))), "{text}");
    }
}

/// Once an image is left out because the program's memory is used up, the memory budget refuses
/// every byte asked for: the operators and names read after it ask for none, so the art they draw
/// still opens. The strings leave less of the 1 GiB than the rows of the image need.
#[test]
fn art_after_an_image_left_out_for_memory_still_opens() {
    let packed = crate::ps::ascii85(&crate::ps::deflate(&[0u8; 64]));
    let r = read(&format!(
        "250 {{ 4194304 string pop }} repeat\n\
         10000 10000 8 [1 0 0 1 0 0] currentfile /ASCII85Decode filter /FlateDecode filter image\n{packed}\n\
         1 dict 1 dict copy {{ pop pop }} forall 0 0 1 setrgbcolor /X 10 def X X 80 80 rectfill"
    ));
    assert!(r.warnings.iter().any(|w| w.contains("too large to read")), "{:?}", r.warnings);
    assert!(!r.warnings.iter().any(|w| w.contains("too much memory")), "{:?}", r.warnings);
    let o = super::tests::objects(&r.document);
    assert_eq!(o.len(), 1, "{:?}", r.warnings);
    assert_eq!(super::tests::fill(&o[0]), Some(&vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0))));
}

/// Measuring the data of an image too large to hold decompresses it, and that is charged to the
/// operation budget: a program kept in a reusable stream, whose image over compressed zeros is
/// left out and measured again each time a loop runs the stream from its start, runs out of the
/// budget after it measured the data in full more than once and at most five times. The reader
/// holds 1 MiB here, the zeros decompress to 4 MiB, and the budget a file has whatever its length
/// pays for measuring them twice.
#[test]
fn measuring_data_too_large_to_hold_in_a_loop_runs_out_of_the_budget() {
    const LIMIT: usize = 1 << 20;
    const DECODED: usize = 4 * LIMIT;
    let mut program =
        b"10000 10000 8 [1 0 0 1 0 0] currentfile << /Predictor 15 /Colors 3 /Columns 10000 >> /FlateDecode filter false 3 colorimage\n".to_vec();
    program.extend(crate::ps::deflate(&vec![0u8; DECODED]));
    let hex: String = program.iter().map(|b| format!("{b:02x}")).collect();
    let body = format!("/P <{hex}> /ReusableStreamDecode filter def {{ P 0 setfileposition P cvx exec }} loop");
    let measured = super::interp::with_ops_limit(DECODED as u64 / 8, || {
        crate::import::data::with_data_limit(LIMIT, || super::tests::runs_out_of_budget_measuring(&body))
    });
    assert!((DECODED as u64 + 1..=5 * DECODED as u64).contains(&measured), "{measured} bytes measured");
}

/// When an image too large to read is left out, the data of its mask (`InterleaveType` 3) is
/// skipped too: unfiltered from the program's own file by its byte count, and through a filter
/// shared with later reads, which then find the file past the data (here the second filter fails
/// on what the first decoded) rather than decoding the program after it.
#[test]
fn the_mask_data_of_an_image_left_out_is_skipped() {
    let after = "0 0 1 setrgbcolor 10 10 80 80 rectfill";
    let masked = |source: &str| {
        format!(
            "<< /ImageType 3 /InterleaveType 3 /DataDict << /ImageType 1 /Width 10000 /Height 10000 /BitsPerComponent 8 \
             /Decode [0 1 0 1 0 1] /ImageMatrix [1 0 0 1 0 0] /DataSource (x) >> \
             /MaskDict << /ImageType 1 /Width 10 /Height 10 /BitsPerComponent 1 /Decode [0 1] /ImageMatrix [1 0 0 1 0 0] \
             /DataSource {source} >> >> /DeviceRGB setcolorspace image"
        )
    };
    for program in [
        // 10 rows of 2 bytes, not PostScript.
        format!("{}\n{}\n{after}", masked("currentfile"), "@".repeat(20)),
        format!("/F currentfile /ASCIIHexDecode filter /ASCII85Decode filter def {}\n7676>\nF read {{ pop }} if {after}", masked("F")),
    ] {
        let r = read(&program);
        assert!(r.warnings.iter().any(|w| w.contains("too large to read")), "{program}: {:?}", r.warnings);
        let o = super::tests::objects(&r.document);
        assert_eq!(o.len(), 1, "{program}: {:?}", r.warnings);
        assert_eq!(super::tests::fill(&o[0]), Some(&vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0))), "{program}");
    }
}

/// An ImageType 3 of `w` × `h` RGB pixels with `bpc`-bit samples, its mask of the same size
/// interleaved with them as `InterleaveType` `interleave` says, read from `source`.
fn interleaved(interleave: u8, size: (u32, u32), bpc: u8, source: &str) -> String {
    interleaved_with(interleave, (size, bpc), (size, bpc), source)
}

/// [`interleaved`], with the size and the bit depth of the image and of the mask each its own.
fn interleaved_with(interleave: u8, image: ((u32, u32), u8), mask: ((u32, u32), u8), source: &str) -> String {
    let of = |((w, h), bpc): ((u32, u32), u8)| format!("/ImageType 1 /Width {w} /Height {h} /BitsPerComponent {bpc} /ImageMatrix [{w} 0 0 {h} 0 0]");
    format!(
        "/DeviceRGB setcolorspace << /ImageType 3 /InterleaveType {interleave} \
         /DataDict << {} /Decode [0 1 0 1 0 1] /DataSource {source} >> /MaskDict << {} /Decode [0 1] >> >> image",
        of(image),
        of(mask)
    )
}

/// The one object of `r` is the blue square the program paints when it goes on after an image.
fn assert_blue_square_alone(r: &crate::Imported, what: &str) {
    let o = super::tests::objects(&r.document);
    assert_eq!(o.len(), 1, "{what}: {:?}", r.warnings);
    let blue = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
    assert_eq!(super::tests::fill(&o[0]), Some(&blue), "{what}");
}

/// An image whose mask is interleaved with it, by sample (`InterleaveType` 1) or by row (2), and
/// whose samples and the mask's are more than the reader holds together is refused before its
/// data is read and split: left out with its data skipped, so that the art after it is read. The
/// read stops with the limit when the samples alone are more and it is within the pixel cap.
#[test]
fn interleaved_data_too_large_to_hold_is_refused_before_it_is_split() {
    use crate::import::data::{last_split, with_data_limit};
    const LIMIT: usize = 1 << 20;
    last_split();
    let (large, small) = ((10000, 10000), (64, 64));
    for (what, limit, image) in [
        // Over the pixel cap: 37.5 MB of 1-bit samples and 12.5 MB of mask. The reader holds
        // less than the samples, then the samples but not the mask besides them.
        ("by sample, samples too large", LIMIT, interleaved(1, large, 1, "currentfile /ASCIIHexDecode filter")),
        ("by row, samples too large", LIMIT, interleaved(2, large, 1, "currentfile /ASCIIHexDecode filter")),
        ("by sample, too large with the mask", 40_000_000, interleaved(1, large, 1, "currentfile /ASCIIHexDecode filter")),
        ("by row, too large with the mask", 40_000_000, interleaved(2, large, 1, "currentfile /ASCIIHexDecode filter")),
        // Within the pixel cap: 960 KiB of 8-bit samples and 320 KiB of mask.
        ("by sample, small, too large with the mask", LIMIT, interleaved(1, (640, 512), 8, "currentfile /ASCIIHexDecode filter")),
        ("by row, small, too large with the mask", LIMIT, interleaved(2, (640, 512), 8, "currentfile /ASCIIHexDecode filter")),
        // The mask alone is over the pixel cap.
        ("by row, mask too large", LIMIT, interleaved_with(2, (small, 1), (large, 1), "currentfile /ASCIIHexDecode filter")),
    ] {
        let program = format!("{image}\n0a1b 2c3d 4e5f>\n0 0 1 setrgbcolor 10 10 80 80 rectfill");
        let r = with_data_limit(limit, || read(&program));
        assert_eq!(last_split(), None, "{what}: no samples are made for an image left out");
        assert!(r.warnings.iter().any(|w| w.contains("too large to read")), "{what}: {:?}", r.warnings);
        assert_blue_square_alone(&r, what);
    }
    for interleave in [1, 2] {
        // Within the cap: 3 MiB of 8-bit samples and 1 MiB of mask.
        let stops = eps(&interleaved(interleave, (1024, 1024), 8, "(x)"));
        let e = with_data_limit(LIMIT, || import(&stops)).unwrap_err();
        assert_eq!(last_split(), None, "InterleaveType {interleave}: no samples are made for an image refused");
        assert!(e.contains("too large"), "InterleaveType {interleave}: {e}");
    }
    // A bit depth no image has is an error the program can catch, whatever size it would give.
    let square = (1024, 1024);
    for (what, image) in [
        ("by sample, wrong bit depth", interleaved(1, square, 32, "(x)")),
        ("by row, wrong bit depth", interleaved(2, square, 32, "(x)")),
        ("by row, wrong bit depth of the mask", interleaved_with(2, (square, 1), (square, 32), "(x)")),
    ] {
        let caught = format!("{{ {image} }} stopped pop 0 0 1 setrgbcolor 10 10 80 80 rectfill");
        let r = with_data_limit(LIMIT, || read(&caught));
        assert_eq!(last_split(), None, "{what}: no samples are made");
        assert_blue_square_alone(&r, what);
    }
}

/// The buffer for interleaved data stops counting against the memory budget when reading the data
/// fails with an error the program catches: eight images of 256 MiB of data each, whose procedure
/// stops, leave the 1 GiB budget as it was, and the art after them is read.
#[test]
fn interleaved_data_that_fails_to_read_stops_counting() {
    for interleave in [1, 2] {
        let image = interleaved(interleave, (8192, 8192), 8, "{ stop }");
        let r = read(&format!("8 {{ {{ {image} }} stopped pop }} repeat 0 0 1 setrgbcolor 10 10 80 80 rectfill"));
        assert_blue_square_alone(&r, &format!("InterleaveType {interleave}"));
    }
}

/// What a data procedure gives before it stops the read is charged to the operation budget: twenty
/// images whose procedure gives 3 of their 4 MiB and then stops run out of a budget of 100,000
/// operations (and 64 for each byte of the program), which their few operators alone don't use up.
#[test]
fn interleaved_data_that_fails_to_read_in_a_loop_runs_out_of_the_budget() {
    for interleave in [1, 2] {
        let image = interleaved(interleave, (1024, 1024), 8, "{ k 48 lt { /k k 1 add def s } { stop } ifelse }");
        let body = format!("/s 65535 string def 20 {{ /k 0 def {{ {image} }} stopped pop }} repeat");
        super::interp::with_ops_limit(100_000, || super::tests::runs_out_of_budget(&body));
    }
}

/// What the data procedure of an image left out does is the program's, as when the image is read:
/// an error or `stop` in it is caught by the `stopped` around the image, and its `quit` ends the
/// program, as does one that calls itself without end. One that reads more than the reader holds
/// only ends the skipping.
#[test]
fn a_data_procedure_that_stops_or_quits_while_an_image_is_left_out_does_so_for_the_program() {
    const LIMIT: usize = 1 << 20;
    let large = (10000, 10000);
    let images = |source: &str| {
        [
            ("by sample", interleaved(1, large, 8, source)),
            ("by row", interleaved(2, large, 8, source)),
            (
                "the mask's own source",
                format!(
                    "/DeviceRGB setcolorspace << /ImageType 3 /InterleaveType 3 /DataDict << /ImageType 1 /Width 10000 /Height 10000 \
                     /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [1 0 0 1 0 0] /DataSource (x) >> \
                     /MaskDict << /ImageType 1 /Width 10 /Height 10 /BitsPerComponent 1 /Decode [0 1] /ImageMatrix [1 0 0 1 0 0] \
                     /DataSource {source} >> >> image"
                ),
            ),
            ("no mask", format!("10000 10000 8 [1 0 0 1 0 0] {source} false 3 colorimage")),
        ]
    };
    for source in ["{ stop }", "{ 1 0 idiv }"] {
        for (what, image) in images(source) {
            let r = read(&format!("{{ {image} }} stopped {{ 0 0 1 setrgbcolor 10 10 80 80 rectfill }} if"));
            assert!(r.warnings.iter().any(|w| w.contains("too large to read")), "{what}, {source}: {:?}", r.warnings);
            assert_blue_square_alone(&r, &format!("{what}, {source}"));
        }
    }
    for (what, image) in images("{ quit }") {
        let r = read(&format!("0 0 1 setrgbcolor 10 10 80 80 rectfill {image} 1 0 0 setrgbcolor 0 0 5 5 rectfill"));
        assert_blue_square_alone(&r, &format!("{what}, quit"));
    }
    for (what, image) in images("{ p }") {
        let r = read(&format!("/p {{ p }} def 0 0 1 setrgbcolor 10 10 80 80 rectfill {image} 1 0 0 setrgbcolor 0 0 5 5 rectfill"));
        assert!(r.warnings.iter().any(|w| w.contains("procedures nest too deeply")), "{what}, endless calls: {:?}", r.warnings);
        assert_blue_square_alone(&r, &format!("{what}, endless calls"));
    }
    // The file the procedure reads decodes to twice what the reader holds.
    let packed = crate::ps::ascii85(&crate::ps::deflate(&vec![0u8; 2 * LIMIT]));
    for (what, image) in images("{ F 4096 string readstring pop }") {
        let program =
            format!("/F currentfile /ASCII85Decode filter /FlateDecode filter def {image}\n{packed}\n0 0 1 setrgbcolor 10 10 80 80 rectfill");
        let r = crate::import::data::with_data_limit(LIMIT, || read(&program));
        assert!(r.warnings.iter().any(|w| w.contains("too large to read")), "{what}, too much data: {:?}", r.warnings);
        assert_blue_square_alone(&r, &format!("{what}, too much data"));
    }
}

/// The data procedures of an image left out, one for each component, are called in turn, as when
/// the image is read: here each stops the program when it is called out of its turn.
#[test]
fn the_data_procedures_of_an_image_left_out_are_called_in_turn() {
    let turn = |i: u32| format!("{{ k {i} ne {{ stop }} if /k k 1 add 3 mod def s }}");
    let program = format!(
        "/k 0 def /s 65535 string def {{ 10000 10000 1 [1 0 0 1 0 0] {} {} {} true 3 colorimage }} stopped not \
         {{ 0 0 1 setrgbcolor 10 10 80 80 rectfill }} if",
        turn(0),
        turn(1),
        turn(2)
    );
    let r = crate::import::data::with_data_limit(1 << 20, || read(&program));
    assert!(r.warnings.iter().any(|w| w.contains("too large to read")), "{:?}", r.warnings);
    assert_blue_square_alone(&r, "in turn");
}

/// An image left out with a file and data procedures as its sources has the file's data skipped
/// before a procedure is called, as the image decodes the file first: a procedure that stops
/// leaves the program past that data. The data decompresses to twice what the reader holds.
#[test]
fn the_file_of_an_image_left_out_is_skipped_before_its_procedures_are_called() {
    const LIMIT: usize = 1 << 20;
    let mut file = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n\
        /source currentfile /FlateDecode filter def \
        { 10000 10000 8 [1 0 0 1 0 0] source { stop } { stop } true 3 colorimage } stopped\n"
        .to_vec();
    file.extend(crate::ps::deflate(&vec![0u8; 2 * LIMIT]));
    file.extend(b"\n{ 0 0 1 setrgbcolor 10 10 80 80 rectfill } if\nshowpage\n%%EOF\n");
    let r = crate::import::data::with_data_limit(LIMIT, || import(&file)).unwrap();
    assert!(r.warnings.iter().any(|w| w.contains("too large to read")), "{:?}", r.warnings);
    assert_blue_square_alone(&r, "a file and procedures");
}

/// An image whose first filter reads its data to the end before a later one fails leaves the program
/// past that data: the first filter isn't run again over what follows, which `SubFileDecode` would
/// read to the end of the file. When the first filter itself fails, its data is still skipped if the
/// image is left out, and an error the program catches leaves nothing to read in the filtered file.
/// The reader holds 12 MiB here, which the rows read of the image fit in, and the data that is too
/// large decompresses to twice that.
#[test]
fn the_art_after_an_image_whose_filters_fail_is_read() {
    const LIMIT: usize = 12 << 20;
    let after = "0 0 1 setrgbcolor 10 10 80 80 rectfill";
    let source = "currentfile 0 (%%EndData) /SubFileDecode filter";
    // An image of 10000 × 10000 one-bit samples is read at a lower resolution.
    let left_out = |filters: &str| {
        let mut program = format!("10000 10000 1 [1 0 0 1 0 0] {filters} image\n").into_bytes();
        program.extend(crate::ps::deflate(&vec![0u8; 2 * LIMIT]));
        program.extend(format!("%%EndData\n{after}").as_bytes());
        program
    };
    // An image whose error the program catches, with `data` after it. The program then paints only when
    // the file the image was read from is at its end.
    let caught = |filters: &str, data: &str| {
        format!(
            "/F {filters} def {{ 10000 10000 1 [1 0 0 1 0 0] F image }} stopped\n\
             {data}{{ F read {{ pop }} {{ {after} }} ifelse }} if"
        )
        .into_bytes()
    };
    let predicted = left_out(&format!("{source} << /Predictor 15 /Columns 10000 >> /FlateDecode filter"));
    let hex: String = predicted.iter().map(|b| format!("{b:02x}")).collect();
    for (what, program, too_large) in [
        ("decoded whole", predicted, true),
        ("from a file being run", format!("<{hex}> /ReusableStreamDecode filter cvx exec").into_bytes(), true),
        ("decoded a row at a time", left_out(&format!("{source} /FlateDecode filter /FlateDecode filter")), true),
        ("the first filter past the limit", left_out("currentfile /FlateDecode filter /FlateDecode filter"), true),
        ("damaged data", caught(&format!("{source} /FlateDecode filter /FlateDecode filter"), "not compressed%%EndData\n"), false),
        // The braces after the image are no hexadecimal digits.
        ("no data for the first filter", caught("currentfile /ASCIIHexDecode filter /FlateDecode filter", ""), false),
    ] {
        let mut file = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".to_vec();
        file.extend(program);
        file.extend(b"\nshowpage\n%%EOF\n");
        let r = crate::import::data::with_data_limit(LIMIT, || import(&file)).unwrap();
        assert_eq!(r.warnings.iter().any(|w| w.contains(crate::import::data::TOO_LARGE)), too_large, "{what}: {:?}", r.warnings);
        assert_blue_square_alone(&r, what);
    }
}

/// The samples made from interleaved data count against the memory budget besides the data they
/// are split from, while both are held.
#[test]
fn samples_split_from_interleaved_data_count_against_the_memory_budget() {
    // 256 × 256 pixels of three 8-bit samples and a mask's.
    const SAMPLES: usize = 256 * 256 * 4;
    for interleave in [1, 2] {
        let r = read(&interleaved(interleave, (256, 256), 8, "(x)"));
        let (held, counted) = crate::import::data::last_split().expect("interleaved data is split");
        assert_eq!(held, SAMPLES, "InterleaveType {interleave}");
        assert!((2 * SAMPLES..3 * SAMPLES).contains(&counted), "InterleaveType {interleave}: {counted} bytes counted");
        // Every sample is an `x` (120), the mask's too, which paints below one half.
        assert!(r.warnings.is_empty(), "InterleaveType {interleave}: {:?}", r.warnings);
        assert_eq!(pixel(&r.document, 255, 255), [120, 120, 120, 255], "InterleaveType {interleave}");
    }
}

/// A JPEG whose header claims far more pixels than an image may have is refused before the decoder
/// allocates for them.
#[test]
fn a_jpeg_with_a_huge_header_is_refused_before_it_is_decoded() {
    let cimg = craft_image_codecs::Image::from_raw(8, 8, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, vec![128; 64])
        .unwrap();
    let mut jpeg = craft_image_codecs::encode(&cimg, craft_image_codecs::Format::Jpeg, &craft_image_codecs::EncodeOptions::default()).unwrap();
    // The frame header (marker, length, precision, height, width) now says 65535 × 65535.
    let sof = jpeg.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
    jpeg[sof + 5..sof + 9].fill(0xFF);
    let jpeg: String = jpeg.iter().map(|b| format!("{b:02x}")).collect();
    let e = import(&eps(&format!(
        "/DeviceGray setcolorspace << /ImageType 1 /Width 1 /Height 1 /BitsPerComponent 8 /ImageMatrix [1 0 0 1 0 0] \
         /DataSource currentfile /ASCIIHexDecode filter /DCTDecode filter >> image\n{jpeg}>"
    )))
    .unwrap_err();
    assert!(e.contains("too large"), "{e}");
}

/// The gray samples of image `n` (a grayscale PNG), row by row.
pub(super) fn gray_samples(r: &crate::Imported, n: &Node) -> Vec<u8> {
    let img = craft_image_codecs::decode(&blob(r, n).bytes).expect("an image");
    assert_eq!(img.layout(), craft_image_codecs::ChannelLayout::Gray, "a grayscale image");
    img.into_data()
}

/// An image mask painted in a solid color comes in as a grayscale image of what it paints (black,
/// the rest white) colorized by that color, as the PDF and `.ai` readers open one: the paint a fill
/// in the same color gets, so a spot ink stays a spot ink (at its tint) and the overprint in force
/// goes with it. It came in as an RGBA image with the color written into its pixels, which Fill
/// and Recolor Artwork couldn't reach and which printed in process inks.
#[test]
fn an_image_mask_comes_in_colorized_by_the_color_that_paints_it() {
    let spot = "[/Separation (PMS 185 C) /DeviceCMYK {0 exch dup 0.91 mul exch 0.76 mul 0}] setcolorspace";
    let (full, half) = (format!("{spot} 1 setcolor"), format!("{spot} 0.5 setcolor"));
    for (color, overprint) in [("0 setgray", false), ("1 0 0 setrgbcolor", false), ("0 1 1 0 setcmykcolor", true), (&*full, true), (&*half, false)] {
        // 8 × 2, its 1 bits painted: 1100 0011 / 0011 1100.
        let r = read(&format!(
            "{color} {overprint} setoverprint gsave 10 10 translate 80 20 scale 8 2 true [8 0 0 -2 0 2] <c33c> imagemask grestore \
             0 0 10 10 rectfill"
        ));
        let image = first_image(&r);
        let rect = all(&r.document).into_iter().find(|n| matches!(n.kind, NodeKind::Path { .. })).expect("the rectangle");
        assert_eq!(image.extras().colorize.as_deref(), super::tests::fill(&rect), "{color}");
        assert_eq!(image.extras().colorize_overprint, overprint, "{color}");
        assert_eq!(gray_samples(&r, &image), [0, 0, 255, 255, 255, 255, 0, 0, 255, 255, 0, 0, 0, 0, 255, 255], "{color}");
    }
    let r = read(&format!("{spot} 1 setcolor 8 1 true [8 0 0 1 0 0] <f0> imagemask"));
    let image = first_image(&r);
    assert!(matches!(image.extras().colorize.as_deref(), Some(vectorcraft_color::Paint::Solid { swatch: Some(s), .. }) if s == "PMS 185 C"));
    assert!(r.document.swatch("PMS 185 C").is_some_and(|s| s.spot), "the ink is a spot swatch");
}

/// An image mask paints its 1 bits when its Decode array is [1 0] or its operand is `true`, and
/// its 0 bits when the array is [0 1] or the operand is `false`.
#[test]
fn an_image_mask_paints_the_bits_its_decode_array_says() {
    let ones = [0, 0, 0, 0, 255, 255, 255, 255];
    let zeros = [255, 255, 255, 255, 0, 0, 0, 0];
    let dict = |decode: &str| {
        format!(
            "0 1 1 0 setcmykcolor 8 1 scale << /ImageType 1 /Width 8 /Height 1 /BitsPerComponent 1 /ImageMatrix [8 0 0 1 0 0] /Decode {decode} /DataSource <f0> >> imagemask"
        )
    };
    let operands = |polarity: &str| format!("0 1 1 0 setcmykcolor 8 1 scale 8 1 {polarity} [8 0 0 1 0 0] <f0> imagemask");
    for (program, painted) in [(dict("[1 0]"), ones), (dict("[0 1]"), zeros), (operands("true"), ones), (operands("false"), zeros)] {
        let r = read(&program);
        let image = first_image(&r);
        assert!(image.extras().colorize.is_some(), "{program}");
        assert_eq!(gray_samples(&r, &image), painted, "{program}");
    }
}

/// The opacity mask of `n`: the gray samples of the image it is, which is shown in white.
fn mask_samples(r: &crate::Imported, n: &Node) -> Vec<u8> {
    let m = n.extras().mask.as_deref().expect("an opacity mask");
    assert!(m.clip && !m.invert);
    let white = m.art.extras().colorize.as_deref().and_then(vectorcraft_color::Paint::color);
    assert_eq!(white.map(|c| c.to_rgb()), Some([1.0; 3]));
    gray_samples(r, &m.art)
}

/// `setcolor` of a shading pattern from red at x `x0` to blue at `x1`, extended or not.
fn axial(x0: u32, x1: u32, extend: bool) -> String {
    format!(
        "/Pattern setcolorspace << /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [{x0} 0 {x1} 0] /Extend [{extend} {extend}] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> matrix makepattern setcolor"
    )
}

/// An image mask painted with a gradient or a pattern is the paint a fill gets, seen through the
/// mask. It came in black.
#[test]
fn an_image_mask_shows_the_gradient_or_pattern_that_paints_it() {
    let tile = |kind: u32, color: &str| {
        format!(
            "<< /PatternType 1 /PaintType {kind} /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 /PaintProc {{ pop {color} 0 0 2 2 rectfill }} >> \
             matrix makepattern setpattern"
        )
    };
    let uncolored = format!("[/Pattern /DeviceRGB] setcolorspace 1 0 0 {}", tile(2, ""));
    for paint in [axial(0, 100, true), tile(1, "1 0 0 setrgbcolor"), uncolored] {
        let r = read(&format!(
            "{paint} 0 0 9 9 rectfill gsave 10 10 translate 80 20 scale 8 1 true [8 0 0 1 0 0] <f0> imagemask grestore \
             gsave 50 50 translate 45 rotate 20 10 scale 8 1 false [8 0 0 1 0 0] <0f> imagemask grestore"
        ));
        let objs = all(&r.document);
        let [rect, mask, turned] = objs.as_slice() else { panic!("{paint}: three objects: {objs:#?}") };
        for n in [mask, turned] {
            assert_eq!(super::tests::fill(n), super::tests::fill(rect), "{paint}");
            assert_eq!(mask_samples(&r, n), [0, 0, 0, 0, 255, 255, 255, 255], "{paint}");
        }
        assert_eq!(r.document.images.len(), 1, "they share the image");
    }
}

/// A mask painted with a gradient that lies off the page and the mask draws nothing.
#[test]
fn an_image_mask_in_a_gradient_off_the_page_is_not_drawn() {
    let mask = "gsave 10 10 translate 80 20 scale 8 1 true [8 0 0 1 0 0] <f0> imagemask grestore";
    let r = read(&format!("{} {mask} 0 setgray 0 0 5 5 rectfill", axial(300, 400, false)));
    assert_eq!(all(&r.document).len(), 1, "the square alone");
}

/// The gradient's own area counts: one that isn't extended stops at its ends, a mesh at its
/// edges. A mask that paints all of its pixels (1 × 1, as files draw rectangles) is the area
/// itself, and one that paints none, or paints with an empty pattern, is nothing.
#[test]
fn an_image_mask_shows_only_what_its_paint_covers() {
    let draw = |w: u32, bits: &str| format!("gsave 10 10 translate 80 20 scale {w} 1 true [{w} 0 0 1 0 0] <{bits}> imagemask grestore");
    let r = read(&format!("{} {}", axial(30, 70, false), draw(8, "f0")));
    let objs = all(&r.document);
    let band = objs.iter().find(|n| matches!(n.kind, NodeKind::Path { clipping: true, .. })).expect("the gradient's own area");
    let b = band.geometric_bounds().unwrap();
    assert!((b.x0 - 30.0).abs() < 0.1 && (b.x1 - 70.0).abs() < 0.1, "{b:?}");
    let filled = objs.iter().find(|n| super::tests::fill(n).is_some()).unwrap();
    assert_eq!(mask_samples(&r, filled), [0, 0, 0, 0, 255, 255, 255, 255]);

    let mesh = "/Pattern setcolorspace << /PatternType 2 /Shading << /ShadingType 4 /ColorSpace /DeviceRGB \
                /DataSource [0 0 0 1 0 0 0 100 0 0 1 0 0 0 100 0 0 1] >> >> matrix makepattern setcolor";
    let r = read(&format!("{mesh} {}", draw(8, "f0")));
    let objs = all(&r.document);
    let [n] = objs.as_slice() else { panic!("one object: {objs:#?}") };
    assert!(matches!(n.kind, NodeKind::Mesh(_)), "{n:?}");
    assert_eq!(mask_samples(&r, n), [0, 0, 0, 0, 255, 255, 255, 255]);
    // Without an opacity mask the image's area cuts the mesh.
    let r = read(&format!("{mesh} {}", draw(1, "80")));
    assert!(all(&r.document).iter().any(|n| matches!(n.kind, NodeKind::Path { clipping: true, .. })));

    let r = read(&format!("{} {}", axial(0, 100, true), draw(1, "80")));
    let objs = all(&r.document);
    let [n] = objs.as_slice() else { panic!("one object: {objs:#?}") };
    assert!(matches!(super::tests::fill(n), Some(vectorcraft_color::Paint::Gradient(_))) && n.extras().mask.is_none());
    assert!(r.document.images.is_empty());

    let empty = "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 /PaintProc { pop } >> matrix makepattern setpattern";
    let r = read(&format!("{} {} {empty} {}", axial(0, 100, true), draw(8, "00"), draw(8, "f0")));
    assert!(all(&r.document).is_empty() && r.document.images.is_empty(), "{:#?}", all(&r.document));
}

/// Image masks don't count toward the color mode the document opens in, as the PDF reader's
/// images don't: a CMYK mask alone leaves it as the same program without the mask makes it.
#[test]
fn an_image_mask_leaves_the_color_mode_alone() {
    let without = read("0 0 0 1 setcmykcolor").document.color_mode;
    let with = read("0 0 0 1 setcmykcolor 8 1 scale 8 1 true [8 0 0 1 0 0] <f0> imagemask");
    assert!(first_image(&with).extras().colorize.is_some());
    assert_eq!(with.document.color_mode, without);
    assert_eq!(without, vectorcraft_doc::ColorMode::Rgb);
}

/// A 1-bit `image` isn't a mask: its white pixels paint white, so it comes in as it is, opaque
/// and not colorized.
#[test]
fn a_one_bit_image_stays_an_opaque_image() {
    let r = read("1 0 0 setrgbcolor 8 1 scale 8 1 1 [8 0 0 1 0 0] <f0> image");
    let image = first_image(&r);
    assert_eq!(image.extras().colorize, None);
    let px = pixels(&r, 8, 1);
    assert_eq!((px[0], px[7]), ([255, 255, 255, 255], [0, 0, 0, 255]));
}

/// Whether image `n` and its opacity mask, when it has one, are drawn with hard pixels.
fn hard_pixels(n: &Node) -> (bool, Option<bool>) {
    (n.extras().pixelated, n.extras().mask.as_ref().map(|m| m.art.extras().pixelated))
}

/// Without `Interpolate` (PLRM 3rd ed. §4.10: false by default) an image enlarged to coarse
/// pixels is drawn with hard pixels, as PostScript paints it; with `Interpolate true`, or finer
/// pixels (a photo), it is smoothed as placed images are. A coarse CMYK image's opacity mask
/// keeps the same hard edges.
#[test]
fn coarse_images_without_interpolate_draw_hard_pixels() {
    let pixelated = |program: &str| hard_pixels(&first_image(&read(program)));
    let dict = |extra: &str, (w, h): (f64, f64)| {
        format!(
            "{w} {h} scale /DeviceGray setcolorspace << /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 8 {extra} \
             /Decode [0 1] /ImageMatrix [2 0 0 -2 0 2] /DataSource <00ff ff00> >> image"
        )
    };
    // 2 × 2 pixels over 100 points: 50 points a pixel.
    let large = (100.0, 100.0);
    assert_eq!(pixelated(&dict("", large)), (true, None));
    assert_eq!(pixelated(&dict("/Interpolate false", large)), (true, None));
    assert_eq!(pixelated(&dict("/Interpolate true", large)), (false, None));
    // The operand forms, which have no such entry, and an image mask, colorized or the opacity mask
    // of the area it paints with a pattern.
    assert_eq!(pixelated("100 100 scale 2 2 1 [2 0 0 -2 0 2] {<40c0>} image"), (true, None));
    let stencil = "100 100 scale 2 2 true [2 0 0 -2 0 2] {<40c0>} imagemask";
    assert_eq!(pixelated(stencil), (true, None));
    let pattern = "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 \
                   /PaintProc { pop 1 0 0 setrgbcolor 0 0 2 2 rectfill } >> matrix makepattern setpattern";
    let r = read(&format!("{pattern} {stencil}"));
    let marks: Vec<_> = all(&r.document).iter().filter_map(|n| n.extras().mask.as_ref()).map(|m| hard_pixels(&m.art)).collect();
    assert_eq!(marks, [(true, None)]);
    // At exactly 2 points a pixel it is coarse; just under, or coarse one way only, it isn't.
    assert_eq!(pixelated(&dict("", (4.0, 4.0))), (true, None));
    // 61 samples over 122 points: 2 points each, a hair less once the matrix is inverted.
    assert_eq!(pixelated(&format!("122 122 scale 61 61 1 [61 0 0 -61 0 61] <{}> image", "a5".repeat(8 * 61))), (true, None));
    assert_eq!(pixelated(&dict("", (3.98, 3.98))), (false, None));
    assert_eq!(pixelated(&dict("", (100.0, 3.98))), (false, None));
    // The size counts as drawn, turned a quarter turn here.
    assert_eq!(pixelated(&format!("50 50 translate 90 rotate {}", dict("", (4.0, 4.0)))), (true, None));
    // A CMYK image with transparent pixels: its mask too.
    let cmyk = "100 100 scale /DeviceCMYK setcolorspace << /ImageType 4 /Width 2 /Height 1 /BitsPerComponent 8 \
                /MaskColor [0 0 0 0] /Decode [0 1 0 1 0 1 0 1] /ImageMatrix [2 0 0 -1 0 1] /DataSource <00000000 ff000000> >> image";
    assert_eq!(pixelated(cmyk), (true, Some(true)));
}

/// An image in a tiling pattern's cell is as coarse as the pattern draws it, not as its size in
/// the cell's own space; a pattern in the cell of another is measured through both.
#[test]
fn an_image_in_a_pattern_cell_is_coarse_as_the_pattern_draws_it() {
    let marks = |program: &str| -> Vec<bool> {
        let r = read(program);
        let images = r.document.patterns.iter().flat_map(|p| &p.art).filter(|n| matches!(n.kind, NodeKind::Image(_)));
        images.map(|n| n.extras().pixelated).collect()
    };
    // A 2 × 2 image over the whole cell, `size` units across.
    let cell = |size: f64| {
        format!(
            "/P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 {size} {size}] /XStep {size} /YStep {size} \
             /PaintProc {{ pop {size} {size} scale 2 2 8 [2 0 0 -2 0 2] {{<00ffff00>}} image }} >> def "
        )
    };
    let paint = |k: f64| format!("P [{k} 0 0 {k} 0 0] makepattern setpattern 0 0 100 100 rectfill");
    assert_eq!(marks(&format!("{}{}", cell(1.0), paint(20.0))), [true], "10 points a pixel, half a unit in the cell");
    assert_eq!(marks(&format!("{}{}", cell(1000.0), paint(0.002))), [false], "1 point a pixel, 500 units in the cell");
    // The cell of an outer pattern, itself drawn 10 times larger, painted with the inner one.
    let outer = "/Q << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 \
                 /PaintProc { pop P [2 0 0 2 0 0] makepattern setpattern 0 0 4 4 rectfill } >> def \
                 Q [10 0 0 10 0 0] makepattern setpattern 0 0 100 100 rectfill";
    assert_eq!(marks(&format!("{}{outer}", cell(1.0))), [true], "10 points a pixel through both");
}

/// A pattern set again at another size has a swatch of its own where its image is coarse at one of
/// the sizes and not at the other, whichever comes first, also when the image is in the cell of
/// another pattern. Sizes that draw it alike share one swatch.
#[test]
fn a_pattern_set_again_at_another_size_measures_its_image_again() {
    /// Whether the image in pattern `name`, or in the pattern its art is filled with, has hard pixels.
    fn sharp(d: &Document, name: &str) -> bool {
        let art = &d.patterns.iter().find(|p| p.name == name).unwrap().art;
        let own = art.iter().find(|n| matches!(n.kind, NodeKind::Image(_))).map(|n| n.extras().pixelated);
        own.unwrap_or_else(|| {
            let inner = art.iter().find_map(|n| match fill(n) {
                Some(Paint::Pattern { pattern, .. }) => Some(pattern),
                _ => None,
            });
            sharp(d, inner.expect("a pattern in the cell"))
        })
    }
    // P: a 2 × 2 image over a cell 1 unit across. Q: a cell 4 units across painted with P at twice
    // its size.
    let patterns = "/P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
                    /PaintProc { pop 2 2 8 [2 0 0 -2 0 2] {<00ffff00>} image } >> def \
                    /Q << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 \
                    /PaintProc { pop P [2 0 0 2 0 0] makepattern setpattern 0 0 4 4 rectfill } >> def ";
    // Each square's pattern, numbered in the order of first use, and whether its image has hard
    // pixels, for the pattern and matrix it is painted with.
    let painted = |uses: &[(&str, &str)]| -> Vec<(usize, bool)> {
        let squares = uses.iter().enumerate().map(|(i, (p, m))| format!("{p} [{m}] makepattern setpattern {} 0 8 8 rectfill ", 10 * i));
        let r = read(&format!("{patterns}{}", squares.collect::<String>()));
        let names: Vec<String> = objects(&r.document)
            .iter()
            .map(|n| match fill(n) {
                Some(Paint::Pattern { pattern, .. }) => pattern.clone(),
                p => panic!("{p:?}"),
            })
            .collect();
        let mut seen: Vec<&String> = vec![];
        let number = |name| {
            let at = seen.iter().position(|n| *n == name).unwrap_or(seen.len());
            if at == seen.len() {
                seen.push(name);
            }
            at
        };
        let numbers: Vec<usize> = names.iter().map(number).collect();
        numbers.into_iter().zip(&names).map(|(n, name)| (n, sharp(&r.document, name))).collect()
    };
    // 10, 0.5, 4 (turned a quarter) and 1 points a pixel.
    let (large, small, turned, smaller) = ("20 0 0 20 0 0", "1 0 0 1 0 0", "0 8 -8 0 0 0", "2 0 0 2 0 0");
    assert_eq!(painted(&[("P", large), ("P", small), ("P", turned), ("P", smaller)]), [(0, true), (1, false), (0, true), (1, false)]);
    assert_eq!(painted(&[("P", small), ("P", large), ("P", smaller), ("P", turned)]), [(0, false), (1, true), (0, false), (1, true)]);
    // 10 × 0.5 points a pixel is not coarse, nor is 15 × 0.5: the two share a swatch.
    let (wide, wider) = ("20 0 0 1 0 0", "30 0 0 1 0 0");
    assert_eq!(painted(&[("P", large), ("P", wide), ("P", wider)]), [(0, true), (1, false), (1, false)]);
    // Through Q: 20, 1 and 8 points a pixel. In the second, Q's first cell takes the swatch P has.
    assert_eq!(painted(&[("Q", large), ("Q", small), ("Q", turned)]), [(0, true), (1, false), (0, true)]);
    assert_eq!(painted(&[("P", large), ("Q", large), ("Q", small)]), [(0, true), (1, true), (2, false)]);
}

/// The colors in a pattern's cell count once toward the document's color mode, however many
/// swatches its images make of it.
#[test]
fn a_pattern_with_two_swatches_counts_its_colors_once() {
    let r = read(
        "/P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
         /PaintProc { pop 1 0 0 setrgbcolor 0 0 0.2 0.2 rectfill 0 0 1 setrgbcolor 0.5 0 0.2 0.2 rectfill \
         2 2 8 [2 0 0 -2 0 2] {<00ffff00>} image } >> def \
         1 0 0 0 setcmykcolor 0 20 8 8 rectfill 0 1 0 0 setcmykcolor 10 20 8 8 rectfill 0 0 1 0 setcmykcolor 20 20 8 8 rectfill \
         P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill",
    );
    assert_eq!(r.document.patterns.len(), 2);
    assert_eq!(r.document.color_mode, ColorMode::Cmyk, "3 CMYK fills, 2 RGB fills in the cell");
}

/// After `D begin 42`, whether 42 is still the one operand and `D` the current dictionary.
const STACKS_KEPT: &str = "count 1 eq exch 42 eq and currentdict D eq and";

/// A pattern whose `PaintProc` raises an error, draws nothing or finds its image's file at or near
/// the end when it runs again for another size keeps the swatch it has, with a warning, and the
/// program goes on with its stacks as they were. It isn't run a third time for one more use at that
/// size.
#[test]
fn a_pattern_that_draws_once_only_keeps_the_swatch_it_has() {
    let image = "2 2 8 [2 0 0 -2 0 2]";
    let once = |again: &str| ("00ffff00", format!("runs 1 eq {{ {image} {{<00ffff00>}} image }} {{ {again} }} ifelse"));
    // The file has 4 bytes for the image, then none, or 2 of the 4.
    let file = |data| (data, format!("{image} data image"));
    // An `ImageType 3` whose image and mask share the file, a row at a time.
    let masked = "/DeviceGray setcolorspace << /ImageType 3 /InterleaveType 2 \
                  /DataDict << /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [2 0 0 -2 0 2] /DataSource data >> \
                  /MaskDict << /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 1 /Decode [0 1] /ImageMatrix [2 0 0 -2 0 2] >> >> image";
    let cases = [
        once("1 dict begin 5 6 (abc) 9 get"),
        once("stop"),
        once("exit"),
        once(""),
        // Nothing is drawn, with an operand or a dictionary left behind or replaced.
        once("5"),
        once("pop 5"),
        once("pop 5 stop"),
        once("end 1 dict begin"),
        once("end 1 dict begin stop"),
        file("00ffff00"),
        file("00ffff0000ff"),
        ("0000ff00ff0000ff", masked.to_string()),
        // Two images, the first of the file and the second of a procedure that has its data the
        // second time only: each run is short of 4 bytes, but not of the same image's.
        ("00ffff00", format!("{image} data image {image} {{ runs 1 eq {{ () }} {{ <00ffff00> }} ifelse }} image")),
    ];
    for (data, proc) in cases {
        let r = read(&format!(
            "/runs 0 def /data ({data}>) /ASCIIHexDecode filter def \
             /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop userdict /runs runs 1 add put {proc} }} >> def /D 1 dict def D begin 42 \
             P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill \
             P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill \
             P [1 0 0 1 0 0] makepattern setpattern 20 0 8 8 rectfill \
             1 0 0 setrgbcolor {STACKS_KEPT} runs 2 eq and {{ 30 0 8 8 rectfill }} if"
        ));
        assert_eq!(r.warnings, [NEAREST_SIZE], "{proc}");
        assert_eq!(r.document.patterns.len(), 1, "{proc}");
        let squares = objects(&r.document);
        // The last square is there only when the stacks are as they were and the `PaintProc` ran
        // twice.
        assert_eq!(squares.len(), 4, "{proc}");
        for square in &squares[..3] {
            let kept = matches!(fill(square), Some(Paint::Pattern { pattern, .. }) if *pattern == r.document.patterns[0].name);
            assert!(kept, "{proc}: {:?}", fill(square));
        }
    }
}

/// A pattern whose image is short of data every time its `PaintProc` runs is drawn again for
/// another size, as one that has all its data is. What the second run leaves on the stacks or takes
/// from them doesn't reach the program.
#[test]
fn a_pattern_drawn_again_may_be_short_of_data_and_leaves_the_stacks_alone() {
    let image = "2 2 8 [2 0 0 -2 0 2] (00ff>) /ASCIIHexDecode filter image";
    for again in ["", "5", "pop 5", "end 1 dict begin"] {
        let r = read(&format!(
            "/runs 0 def /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop userdict /runs runs 1 add put {image} runs 2 eq {{ {again} }} if }} >> def /D 1 dict def D begin 42 \
             P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill \
             1 0 0 setrgbcolor {STACKS_KEPT} {{ 20 0 8 8 rectfill }} if"
        ));
        let marks: Vec<bool> = r.document.patterns.iter().map(|p| p.art[0].extras().pixelated).collect();
        assert_eq!(marks, [true, false], "{again}");
        assert_eq!(objects(&r.document).len(), 3, "{again}: the stacks");
    }
}

/// A pattern whose cell has images of more sizes than are measured is drawn again at every other
/// size, so its last image has hard pixels just where it is coarse. It shares a swatch with one
/// that is only moved, turned or reflected. The same goes for a pattern that paints with it.
#[test]
fn a_pattern_with_images_of_many_sizes_measures_them_all() {
    // 64 images of a pixel 0.001 to 0.064 units across, then one of 0.5 units.
    let patterns = "/dot { gsave dup scale 1 1 8 [1 0 0 -1 0 1] {<80>} image grestore } def \
                    /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
                    /PaintProc { pop 1 1 64 { 1000 div dot } for 0.5 dot } >> def \
                    /Q << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 \
                    /PaintProc { pop P matrix makepattern setpattern 0 0 4 4 rectfill } >> def ";
    for (name, swatches) in [("P", 2), ("Q", 4)] {
        let r = read(&format!(
            "{patterns} {name} [1 0 0 1 0 0] makepattern setpattern 0 0 8 8 rectfill \
             {name} [5 0 0 5 0 0] makepattern setpattern 10 0 8 8 rectfill {name} [5 0 0 5 3 0] makepattern setpattern 20 0 8 8 rectfill \
             {name} [3 4 -4 3 0 0] makepattern setpattern 30 0 8 8 rectfill {name} [5 0 0 -5 0 0] makepattern setpattern 40 0 8 8 rectfill"
        ));
        let d = &r.document;
        // 0.5 and 2.5 points a pixel.
        let last: Vec<bool> = d.patterns.iter().filter(|p| p.art.len() == 65).map(|p| p.art[64].extras().pixelated).collect();
        assert_eq!(last, [false, true], "{name}");
        assert_eq!(d.patterns.len(), swatches, "{name}");
        assert_eq!(objects(d).len(), 5, "{name}");
    }
    // Stretched far one way, the last image is 0.5 or 2.5 points a pixel the other way. The third
    // is the second one turned.
    let r = read(&format!(
        "{patterns} P [200000 0 0 1 0 0] makepattern setpattern 0 0 8 8 rectfill \
         P [200000 0 0 5 0 0] makepattern setpattern 10 0 8 8 rectfill P [120000 160000 -4 3 0 0] makepattern setpattern 20 0 8 8 rectfill"
    ));
    let last: Vec<bool> = r.document.patterns.iter().map(|p| p.art[64].extras().pixelated).collect();
    assert_eq!(last, [false, true], "stretched");
    // Set at 20 sizes, it is drawn for the first 16 and keeps the swatch of the 16th, the nearest,
    // for the larger ones.
    let r = read(&format!("{patterns} 1 1 20 {{ /k exch def P [k 0 0 k 0 0] makepattern setpattern 0 0 8 8 rectfill }} for"));
    assert_eq!(r.warnings, [NEAREST_SIZE]);
    let d = &r.document;
    let names: Vec<&String> = objects(d)
        .iter()
        .map(|n| match fill(n) {
            Some(Paint::Pattern { pattern, .. }) => d.patterns.iter().map(|p| &p.name).find(|name| *name == pattern).unwrap(),
            p => panic!("{p:?}"),
        })
        .collect();
    let made: Vec<&String> = d.patterns.iter().map(|p| &p.name).collect();
    assert_eq!(made.len(), 16);
    assert_eq!(names[..16], made[..]);
    assert!(names[16..].len() == 4 && names[16..].iter().all(|name| *name == made[15]), "{names:?}");
}

/// A pattern whose `PaintProc` takes much of the operations a program may run is not run again for
/// another size: it keeps the swatch it has, and the art after it is read.
#[test]
fn a_pattern_too_costly_to_draw_again_keeps_the_swatch_it_has() {
    let program = "/P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
                   /PaintProc { pop 1 1 100000 { pop } for 2 2 8 [2 0 0 -2 0 2] {<00ffff00>} image } >> def \
                   P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill \
                   1 0 0 setrgbcolor 20 0 8 8 rectfill";
    // The loop takes at least one operation a turn, and more than a quarter of the limit.
    let r = super::interp::with_ops_limit(320_000, || read(program));
    assert_eq!(r.warnings, [NEAREST_SIZE]);
    assert_eq!((r.document.patterns.len(), objects(&r.document).len()), (1, 3));
}

/// Nor is one whose image needs more memory while it is read than is left of the half: what the
/// image no longer has once it is read counts as the cell's cost too.
#[test]
fn a_pattern_whose_image_needs_too_much_memory_is_not_drawn_again() {
    // 127 strings of 4 MiB leave 4 MiB of the half. The cell's image keeps 1 MB, and reading it
    // takes 4 MB for the pixels of its mask alone.
    let program = "127 { 4194304 string pop } repeat /DeviceGray setcolorspace \
                   /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
                   /PaintProc { pop << /ImageType 3 /InterleaveType 3 \
                   /DataDict << /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [2 0 0 -2 0 2] /DataSource <c0> >> \
                   /MaskDict << /ImageType 1 /Width 1000 /Height 1000 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [1000 0 0 -1000 0 1000] \
                   /DataSource <00> >> >> image } >> def \
                   P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill";
    // A cell that reaches the limit leaves none of the half of the operations.
    let found = super::tests::run_looking(program, |it| (it.out.doc.patterns.len(), it.affords((0, 1))));
    assert_eq!(found, (1, true));
}

/// A pattern whose `PaintProc` reaches a limit of the reader, or ends the page, only when it runs
/// again for another size keeps the swatch it has, with a warning. The program goes on with half of
/// the operations and memory it may use, and its stacks as they were. What the second run changed
/// since a `save` it left open is undone, a pattern or a spot ink it used first has no swatch, and
/// what it warned of isn't told: that art isn't used.
#[test]
fn a_pattern_that_runs_away_when_drawn_again_keeps_the_swatch_it_has() {
    let cases = [
        "{ } loop",
        "{ 4000000 string pop } loop",
        "{ 1 dict begin } loop",
        "showpage",
        "save userdict /rectfill { pop pop pop pop } put showpage",
        "2000000 0 1 1 rectfill showpage",
        "Q matrix makepattern setpattern 0 0 1 1 rectfill showpage",
        "[/Separation /Foil /DeviceGray { 1 exch sub }] setcolorspace 1 setcolor 0 0 1 1 rectfill showpage",
    ];
    for again in cases {
        let program = format!(
            "/runs 0 def /Q << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop 0 0 0.5 0.5 rectfill }} >> def \
             /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop userdict /runs runs 1 add put 2 2 8 [2 0 0 -2 0 2] {{<00ffff00>}} image runs 2 eq {{ {again} }} if }} >> def \
             /D 1 dict def D begin 42 P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill \
             P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 20 0 8 8 rectfill \
             1 1 50000 {{ pop }} for 100 {{ 4000000 string pop }} repeat \
             1 0 0 setrgbcolor {STACKS_KEPT} runs 2 eq and {{ 30 0 8 8 rectfill }} if"
        );
        // The last loops take over a quarter of the operations and of the memory, so they end only
        // when the pattern has left half.
        let r = super::interp::with_ops_limit(320_000, || read(&program));
        assert_eq!(r.warnings, [NEAREST_SIZE], "{again}");
        assert_eq!((r.document.patterns.len(), objects(&r.document).len()), (1, 4), "{again}");
        assert!(r.document.swatches.iter().all(|s| s.name != "Foil"), "{again}");
    }
}

/// Nor does the second run fill the memory for what the program holds: what it stored in a
/// dictionary stays there, and the program goes on with the other half.
#[test]
fn a_pattern_that_stores_much_when_drawn_again_leaves_half_of_the_memory() {
    let program = "/runs 0 def /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
                   /PaintProc { pop userdict /runs runs 1 add put 2 2 8 [2 0 0 -2 0 2] {<00ffff00>} image \
                   runs 2 eq { 0 1 399 { userdict exch 10000 array put } for } if } >> def \
                   P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill \
                   1 0 0 setrgbcolor runs 2 eq { 20 0 8 8 rectfill } if";
    // The 400 arrays take several times the limit.
    let r = super::interp::with_live_limit(16 << 20, || read(program));
    assert_eq!(r.warnings, [NEAREST_SIZE]);
    assert_eq!((r.document.patterns.len(), objects(&r.document).len()), (1, 3));
}

/// Nor with its last operator: a copy of a large dictionary that goes past half of the memory, and
/// not past all of it.
#[test]
fn a_pattern_that_goes_past_half_of_the_memory_at_its_end_keeps_its_swatch() {
    let program = "/runs 0 def /from 56000 dict def 0 1 55999 { from exch 0 put } for /to 1 dict def \
                   /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
                   /PaintProc { pop userdict /runs runs 1 add put 2 2 8 [2 0 0 -2 0 2] {<00ffff00>} image \
                   runs 2 eq { from to copy } if } >> def \
                   P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill \
                   1 0 0 setrgbcolor runs 2 eq { 20 0 8 8 rectfill } if";
    let r = super::interp::with_live_limit(8 << 20, || read(program));
    assert_eq!(r.warnings, [NEAREST_SIZE]);
    assert_eq!((r.document.patterns.len(), objects(&r.document).len()), (1, 3));
}

/// An image left out of a pattern's cell because the data of its file is too large to hold, and
/// whose file is at its end when the cell is drawn for another size, isn't drawn there as zeros:
/// the pattern keeps the swatch it has. The reader holds 12 MiB here.
#[test]
fn an_image_left_out_of_a_pattern_stays_out_at_another_size() {
    const LIMIT: usize = 12 << 20;
    // 9000 × 9000 one-bit samples, 10 MB, are read at a lower resolution and not a row at a time
    // through a predictor. The file decodes to 24 MiB, more than the image has.
    let mut file = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n\
        /data currentfile << /Predictor 15 /Columns 10000 >> /FlateDecode filter def \
        /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
        /PaintProc { pop 9000 9000 1 [9000 0 0 -9000 0 9000] data image 2 2 8 [2 0 0 -2 0 2] {<00ffff00>} image } >> def \
        P [20 0 0 20 0 0] makepattern setpattern\n"
        .to_vec();
    file.extend(crate::ps::deflate(&vec![0u8; 2 * LIMIT]));
    file.extend(b"\n0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill\nshowpage\n%%EOF\n");
    let r = crate::import::data::with_data_limit(LIMIT, || import(&file)).unwrap();
    assert_eq!(objects(&r.document).len(), 2, "{:?}", r.warnings);
    assert!(r.warnings.iter().any(|w| w.contains("too large to read")), "{:?}", r.warnings);
    let art: Vec<usize> = r.document.patterns.iter().map(|p| p.art.len()).collect();
    assert_eq!(art, [1], "the small image alone, in one swatch");
}

/// A pattern whose image is short of data is drawn again for another size when it lacks less of it
/// then: the new swatch shows more of the image.
#[test]
fn a_pattern_whose_image_lacks_less_when_drawn_again_gets_another_swatch() {
    // The image has 1 of its 4 bytes, then 3.
    let r = read(
        "/runs 0 def /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
         /PaintProc { pop userdict /runs runs 1 add put \
         2 2 8 [2 0 0 -2 0 2] runs 1 eq { (00>) } { (00ffff>) } ifelse /ASCIIHexDecode filter image } >> def \
         P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill",
    );
    let marks: Vec<bool> = r.document.patterns.iter().map(|p| p.art[0].extras().pixelated).collect();
    assert_eq!(marks, [true, false]);
}

/// A `save` that a pattern's cell leaves open when it is drawn again is forgotten with the rest of
/// what the cell left on the stack. What the program changed since an older `save` is still put
/// back. One that the cell put in a dictionary or an array stays: the program can restore it.
#[test]
fn a_save_left_open_in_a_pattern_drawn_again_is_forgotten() {
    let uses = |again: &str| {
        format!(
            "/P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop userdict /runs runs 1 add put 2 2 8 [2 0 0 -2 0 2] {{<00ffff00>}} image runs 2 eq {{ {again} }} if }} >> def \
             P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill"
        )
    };
    let (left, named, listed) = (uses("save"), uses("userdict /inner save put"), uses("list 0 save put"));
    let put_back = "restore x 1 eq not { x_was_not_put_back } if";
    for (body, open) in [
        (format!("/runs 0 def {left}"), 0),
        (format!("/runs 0 def /outer save def {left}"), 1),
        (format!("/runs 0 def /x 1 def /outer save def /x 2 def {left} outer {put_back}"), 0),
        (format!("/runs 0 def /x 1 def {named} /x 2 def inner {put_back}"), 0),
        (format!("/runs 0 def /x 1 def /list 1 array def {listed} /x 2 def list 0 get {put_back}"), 0),
    ] {
        let found = super::tests::run_looking(&body, |it| (it.open_saves(), it.out.doc.patterns.len()));
        assert_eq!(found, (open, 2), "{body}");
    }
}

/// A pattern's cell that is drawn again can't restore a `save` the program made before it: the
/// program restores it afterwards, and its art after that is read. A `save` of its own it can.
#[test]
fn a_pattern_drawn_again_leaves_the_saves_of_the_program_alone() {
    for (again, swatches) in [("dup restore stop", 1), ("dup restore", 1), ("{ dup restore } stopped pop", 2), ("save restore", 2)] {
        // The `save` is under the pattern's dictionary on the stack.
        let r = read(&format!(
            "/runs 0 def /x 1 def /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop userdict /runs runs 1 add put 2 2 8 [2 0 0 -2 0 2] {{<00ffff00>}} image runs 2 eq {{ {again} }} if }} >> def \
             save /x 2 def P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill \
             restore x 1 eq {{ 20 0 8 8 rectfill }} if"
        ));
        let warnings: &[&str] = if swatches == 1 { &[NEAREST_SIZE] } else { &[] };
        assert_eq!(r.warnings.as_slice(), warnings, "{again}");
        assert_eq!((r.document.patterns.len(), objects(&r.document).len()), (swatches, 3), "{again}");
    }
}

/// The colors between the stops of a gradient in two inks have a budget of their own, also in a
/// pattern's cell that is drawn again: they don't make the cell too costly to draw again, and the
/// gradient has as many stops in the second swatch as in the first.
#[test]
fn a_pattern_drawn_again_keeps_the_colors_between_the_stops_of_its_gradients() {
    let r = read(
        "/P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
         /PaintProc { pop 2 2 8 [2 0 0 -2 0 2] {<00ffff00>} image \
         << /ShadingType 2 /ColorSpace [/DeviceN [(Navy Ink) cvn (Moss Ink) cvn] /DeviceRGB { mul 0 0 }] /Coords [0 0 1 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0] /C1 [0 1] /N 1 >> >> shfill } >> def \
         P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill",
    );
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let stops = |art: &[Arc<Node>]| {
        art.iter().find_map(|n| match fill(n) {
            Some(Paint::Gradient(g)) => Some(g.gradient.stops.len()),
            _ => None,
        })
    };
    let stops: Vec<Option<usize>> = r.document.patterns.iter().map(|p| stops(&p.art)).collect();
    assert!(matches!(stops[..], [Some(first), Some(again)] if first > 2 && first == again), "{stops:?}");
}

/// A graphics state made in a pattern's cell that is drawn again and not used still paints with
/// the pattern or the spot ink it was made with, when the program sets it later. The art of that
/// pattern still counts as drawn.
#[test]
fn a_graphics_state_made_in_a_cell_not_used_keeps_its_swatches() {
    let drawn = |again: &str| {
        let body = format!(
            "/runs 0 def /Q << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop 0 0 0.5 0.5 rectfill }} >> def \
             /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop userdict /runs runs 1 add put 2 2 8 [2 0 0 -2 0 2] {{<00ffff00>}} image runs 2 eq {{ {again} }} if }} >> def \
             P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill"
        );
        super::tests::run_looking(&body, |it| (it.out.doc.patterns.len(), it.out.elements))
    };
    let (without, with) = (drawn("Q matrix makepattern setpattern stop"), drawn("Q matrix makepattern setpattern gstate stop"));
    assert_eq!((without.0, with.0), (1, 2));
    assert!(with.1 > without.1, "{with:?}, {without:?}");
    // The cell's own art doesn't count.
    assert_eq!(drawn("0 0 1 1 rectfill Q matrix makepattern setpattern gstate stop"), with);
    let read_with = |paint: &str| {
        read(&format!(
            "/pattern {{ 7 dict begin /PaintProc exch def /PatternType 1 def /PaintType 1 def /TilingType 1 def /BBox [0 0 1 1] def \
             /XStep 1 def /YStep 1 def currentdict end }} bind def /runs 0 def \
             /Q {{ pop 1 0 0 setrgbcolor 0 0 0.5 0.5 rectfill }} pattern def /R {{ pop 0 0 0.25 0.25 rectfill }} pattern def \
             /P {{ pop userdict /runs runs 1 add put 2 2 8 [2 0 0 -2 0 2] {{<00ffff00>}} image \
             runs 2 eq {{ {paint} userdict /GS gstate put stop }} if }} pattern def \
             P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill \
             R matrix makepattern setpattern 20 0 8 8 rectfill GS setgstate 30 0 8 8 rectfill"
        ))
    };
    let r = read_with("Q matrix makepattern setpattern");
    assert_eq!(r.warnings, [NEAREST_SIZE]);
    let squares = objects(&r.document);
    let art: Vec<Option<&Paint>> = squares
        .iter()
        .map(|n| match fill(n) {
            Some(Paint::Pattern { pattern, .. }) => fill(&r.document.patterns.iter().find(|p| p.name == *pattern).expect("its swatch").art[0]),
            p => panic!("{p:?}"),
        })
        .collect();
    let red = Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    let is_red: Vec<bool> = art.iter().map(|p| *p == Some(&red)).collect();
    assert_eq!(is_red, [false, false, false, true]);
    let r = read_with("[/Separation /Foil /DeviceGray { 1 exch sub }] setcolorspace 1 setcolor");
    assert_eq!(r.warnings, [NEAREST_SIZE]);
    let squares = objects(&r.document);
    assert!(matches!(squares.last().and_then(|n| fill(n)), Some(Paint::Solid { swatch: Some(ink), .. }) if ink == "Foil"));
    assert!(r.document.swatches.iter().any(|s| s.name == "Foil"));
}

/// A swatch first made in a pattern's cell that is drawn again and not used keeps the colors and
/// warnings of its art when a graphics state object keeps the swatch. Those of the cell's own art go
/// with it. The colors of a swatch made in a second swatch's cell count too. A cell not used gives one
/// warning more: its pattern keeps the swatch of another size.
#[test]
fn a_swatch_kept_from_a_cell_not_used_keeps_its_colors_and_warnings() {
    // Gray, which counts as neither color.
    const FAR: &str = "0 setgray 2000000 0 1 1 rectfill";
    let drawn = |inner: &str, again: &str, then: &str| {
        let body = format!(
            "/runs 0 def /Q << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop 1 0 0 setrgbcolor 0 0 0.2 0.2 rectfill 0.5 0 0.2 0.2 rectfill {inner} }} >> def \
             /P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop userdict /runs runs 1 add put 2 2 8 [2 0 0 -2 0 2] {{<00ffff00>}} image runs 2 eq {{ {again} }} if }} >> def \
             1 0 0 0 setcmykcolor 20 0 8 8 rectfill \
             P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill P [1 0 0 1 0 0] makepattern setpattern 10 0 8 8 rectfill {then}"
        );
        super::tests::run_looking(&body, |it| (it.out.colors.paints, it.out.warnings.len()))
    };
    let set = "Q matrix makepattern setpattern";
    let own = format!("0 0 1 setrgbcolor 0 0 1 1 rectfill {FAR}");
    for (inner, again, found) in [
        // Not kept: only the page's own cyan square counts.
        (FAR, format!("{own} {set} stop"), ((1, 0), 1)),
        // Kept: its two red squares count, and its warning stays, also when the cell gave it before.
        (FAR, format!("{set} gstate stop"), ((1, 2), 2)),
        (FAR, format!("{own} {set} gstate stop"), ((1, 2), 2)),
        ("", format!("{own} {set} gstate stop"), ((1, 2), 1)),
        // The cell is used: its own blue square doesn't count again, and its warning stays.
        ("", format!("{own} {set}"), ((1, 2), 1)),
    ] {
        assert_eq!(drawn(inner, &again, ""), found, "{inner} | {again}");
    }
    // Set on the page after that, the pattern has the swatch that was kept: its colors count once.
    assert_eq!(drawn("", &format!("{set} gstate stop"), &format!("{set} 30 0 8 8 rectfill")), ((1, 2), 1));
}

/// `grestore` and `grestoreall` go back to the graphics state an open `save` saved and leave it
/// saved, so `restore` still finds it (PLRM 3rd ed., chapter 8).
#[test]
fn a_restore_finds_its_graphics_state_after_grestoreall() {
    for (body, found) in [
        ("2 setlinewidth save 4 setlinewidth grestoreall gsave 6 setlinewidth restore", (2.0, 0)),
        ("2 setlinewidth save 4 setlinewidth grestore gsave 6 setlinewidth restore", (2.0, 0)),
        ("2 setlinewidth save gsave gsave 4 setlinewidth grestoreall", (2.0, 1)),
        // Without a `save` open, each goes back past it.
        ("2 setlinewidth gsave 3 setlinewidth save restore 4 setlinewidth grestore", (2.0, 0)),
        ("2 setlinewidth gsave 3 setlinewidth gsave 4 setlinewidth grestoreall", (2.0, 0)),
        // A form that restores more than it saved doesn't take the program's `gsave`.
        (
            "/F << /FormType 1 /BBox [0 0 1 1] /Matrix [1 0 0 1 0 0] /PaintProc { pop grestore } >> def \
             2 setlinewidth gsave 3 setlinewidth F execform",
            (3.0, 1),
        ),
    ] {
        assert_eq!(super::tests::run_looking(body, |it| (it.g.width, it.saved.len())), found, "{body}");
    }
}

/// A `save` made in art drawn on its own (a pattern's cell, a form), which the program restores
/// after that art, leaves the graphics states the program saved around it alone. One the program
/// saved after it goes, as `restore` undoes that too.
#[test]
fn a_save_made_in_a_cell_leaves_the_graphics_states_around_it_alone() {
    let keep = "userdict /inner save put";
    let cell = |run: u32| {
        format!(
            "/P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
             /PaintProc {{ pop userdict /runs runs 1 add put 2 2 8 [2 0 0 -2 0 2] {{<00ffff00>}} image runs {run} eq {{ {keep} }} if }} >> def \
             /art {{ P [20 0 0 20 0 0] makepattern setpattern P [1 0 0 1 0 0] makepattern setpattern }} def"
        )
    };
    let form = format!("/F << /FormType 1 /BBox [0 0 1 1] /Matrix [1 0 0 1 0 0] /PaintProc {{ pop {keep} }} >> def /art {{ F execform }} def");
    // Kept from the first drawing of the cell, from the second, and from a form.
    for art in [cell(1), cell(2), form] {
        for (after, found) in [
            // Two graphics states saved, one before the art and one after it.
            ("gsave 4 setlinewidth inner restore", (4.0, 2)),
            // The `save` after the art goes with the graphics state it saved, of width 3.
            ("3 setlinewidth save pop gsave 4 setlinewidth inner restore", (3.0, 1)),
        ] {
            let body = format!("/runs 0 def {art} 2 setlinewidth gsave art {after}");
            assert_eq!(super::tests::run_looking(&body, |it| (it.g.width, it.saved.len())), found, "{body}");
        }
    }
}

/// The mask of an `ImageType 3` stops counting once the image has it: the image counts its own
/// pixels (4 bytes each), and a mask finer than it 1 byte for each of the mask's.
#[test]
fn a_mask_stops_counting_once_its_image_has_it() {
    let used = |size: u32| {
        let body = format!(
            "/DeviceGray setcolorspace << /ImageType 3 /InterleaveType 3 \
             /DataDict << /ImageType 1 /Width {size} /Height {size} /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [{size} 0 0 -{size} 0 {size}] \
             /DataSource <c0> >> \
             /MaskDict << /ImageType 1 /Width 1000 /Height 1000 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [1000 0 0 -1000 0 1000] \
             /DataSource <c0> >> >> image"
        );
        super::tests::run_looking(&body, |it| it.used().0)
    };
    // Counted on, the mask's own pixels would be 4 MB more.
    for (size, pixels) in [(1000, 4_000_000), (10, 1_000_000)] {
        let used = used(size);
        assert!((pixels..pixels + 100_000).contains(&used), "{size}: {used} bytes");
    }
}

/// The samples of an image stop counting before its mask's data is read, so the two fit where the image fits
/// alone, with transfer functions too unless a procedure gives that data.
#[test]
fn the_samples_of_an_image_stop_counting_before_its_mask_is_read() {
    const PIXELS: usize = 512 * 512;
    let masked = "/DeviceRGB setcolorspace gsave 80 80 scale << /ImageType 3 /InterleaveType 3 \
         /DataDict << /ImageType 1 /Width 512 /Height 512 /BitsPerComponent 16 /Decode [0 1 0 1 0 1] /ImageMatrix [512 0 0 -512 0 512] \
         /DataSource <ffff00000000> >> \
         /MaskDict << /ImageType 1 /Width 512 /Height 512 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [512 0 0 -512 0 512] \
         /DataSource <00> >> >> image grestore ";
    for set in ["", "{0 add} settransfer"] {
        // A pixel takes 6 bytes of samples and 4 of RGBA. The mask's sample, one byte more, doesn't fit besides them.
        let (used, image, warnings) = run_with_memory(&format!("{set} {masked}"), 10 * PIXELS + PIXELS / 2);
        assert_eq!(image.mime, "image/png", "{set}");
        assert!(warnings.is_empty(), "{set}: {warnings:?}");
        assert!((4 * PIXELS..4 * PIXELS + PIXELS / 2).contains(&used), "{set}: {used} bytes");
    }
}

/// An image that fails while it is read stops counting the buffers it was read into, so the
/// program goes on with the memory it had.
#[test]
fn an_image_that_fails_stops_counting_its_buffers() {
    const M: &str = "[1000 0 0 -1000 0 1000]";
    let masked = |interleave: u32, image: &str, mask: &str| {
        format!(
            "<< /ImageType 3 /InterleaveType {interleave} \
             /DataDict << /ImageType 1 /Width 1000 /Height 1000 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix {M} /DataSource {image} >> \
             /MaskDict << /ImageType 1 /Width 1000 /Height 1000 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix {M} /DataSource {mask} >> >> image"
        )
    };
    let cases = [
        // The source fails, in an image and in one interleaved with its mask by sample and by row.
        format!("1000 1000 8 {M} {{ stop }} image"),
        masked(1, "{ stop }", "<00>"),
        masked(2, "{ stop }", "<00>"),
        // The mask's own source fails once the image is read, or once its samples are when it has transfer
        // functions, which wait for the data that a procedure gives.
        masked(3, "<c0>", "{ stop }"),
        format!("{{1 exch sub}} settransfer {}", masked(3, "<c0>", "{ stop }")),
        // The tint transform fails once the pixels are counted.
        format!(
            "[/DeviceN [/A /B] /DeviceGray {{ bad {{ stop }} if pop }}] setcolorspace /bad true def \
             << /ImageType 1 /Width 1000 /Height 1000 /BitsPerComponent 8 /Decode [0 1 0 1] /ImageMatrix {M} /DataSource <c0> >> image"
        ),
        // The same with transfer functions, once the mask's samples, which a procedure gives, are counted too.
        format!(
            "{{1 exch sub}} settransfer /s 1000 string def [/DeviceN [/A /B] /DeviceGray {{ bad {{ stop }} if pop }}] setcolorspace \
             /bad true def {}",
            masked(3, "<c0>", "{ s }")
        ),
        // The same once the image's ink amounts are counted too: no ink at all fails, each ink alone
        // doesn't.
        format!(
            "[/DeviceN [/A /B] /DeviceCMYK {{ 2 copy add 0 eq {{ stop }} if pop 0 0 0 }}] setcolorspace \
             << /ImageType 1 /Width 1000 /Height 1000 /BitsPerComponent 8 /Decode [0 1 0 1] /ImageMatrix {M} /DataSource <c0000000> >> image"
        ),
        // The rows of an image read at a lower resolution, from data that isn't compressed.
        "9000 9000 1 [9000 0 0 -9000 0 9000] currentfile /FlateDecode filter image".to_string(),
    ];
    for image in cases {
        // Each buffer is 1 MB or more.
        let used = super::tests::run_looking(&format!("/bad false def {{ {image} }} stopped not {{ the_image_was_read }} if"), |it| it.used().0);
        assert!(used < 100_000, "{image}: {used} bytes");
    }
}

/// A pattern set where art is nested too deep to draw its cell keeps the swatch it has, also when
/// its image would be smoothed there and has hard pixels in that swatch.
#[test]
fn a_pattern_nested_too_deep_keeps_the_swatch_it_has() {
    // P, then P at a twentieth of the size in the innermost of 8 patterns, each in the cell of the
    // next.
    let around: String = (1..=8)
        .map(|i| {
            let inner = if i == 1 { "P".to_string() } else { format!("Q{}", i - 1) };
            format!(
                "/Q{i} << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 4 4] /XStep 4 /YStep 4 \
                 /PaintProc {{ pop {inner} matrix makepattern setpattern 0 0 4 4 rectfill }} >> def "
            )
        })
        .collect();
    let r = read(&format!(
        "/P << /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 1 1] /XStep 1 /YStep 1 \
         /PaintProc {{ pop 2 2 8 [2 0 0 -2 0 2] {{<00ffff00>}} image }} >> def {around} \
         P [20 0 0 20 0 0] makepattern setpattern 0 0 8 8 rectfill Q8 matrix makepattern setpattern 10 0 8 8 rectfill"
    ));
    assert_eq!(r.warnings, [NEAREST_SIZE]);
    let d = &r.document;
    assert_eq!(d.patterns.len(), 9, "P and the 8 around it");
    let innermost = d.patterns[1].art.iter().find_map(|n| fill(n));
    assert!(matches!(innermost, Some(Paint::Pattern { pattern, .. }) if *pattern == d.patterns[0].name), "{innermost:?}");
}

/// The image and the mask of an ImageType 3 each have their own `Interpolate`. A CMYK image's mask
/// is always its opacity mask; an RGB image keeps its transparent pixels in itself, and has an
/// opacity mask only when one of the two is smoothed and the other isn't.
#[test]
fn a_masked_image_and_its_mask_are_each_smoothed_by_their_own_interpolate() {
    let masked = |space: &str, n: usize, image: bool, mask: bool, scale: f64| {
        let (decode, data) = ("0 1 ".repeat(n), "c0".repeat(2 * n));
        read(&format!(
            "/{space} setcolorspace {scale} {scale} scale << /ImageType 3 /InterleaveType 3 \
             /DataDict << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent 8 /Decode [{decode}] /ImageMatrix [2 0 0 -1 0 1] \
             /DataSource <{data}> /Interpolate {image} >> \
             /MaskDict << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent 1 /Decode [0 1] /ImageMatrix [2 0 0 -1 0 1] \
             /DataSource <40> /Interpolate {mask} >> >> image"
        ))
    };
    for (image, mask) in [(false, false), (false, true), (true, false), (true, true)] {
        let cmyk = first_image(&masked("DeviceCMYK", 4, image, mask, 50.0));
        assert_eq!(hard_pixels(&cmyk), (!image, Some(!mask)), "CMYK, image {image}, mask {mask}");
        let r = masked("DeviceRGB", 3, image, mask, 50.0);
        let rgb = first_image(&r);
        let own = (image != mask).then_some(!mask);
        assert_eq!(hard_pixels(&rgb), (!image, own), "RGB, image {image}, mask {mask}");
        // The first pixel paints, the second is masked out: by the image itself or by its mask.
        let alpha: Vec<u8> = pixels(&r, 2, 1).iter().map(|p| p[3]).collect();
        match &rgb.extras().mask {
            Some(m) => assert_eq!((alpha, gray_samples(&r, &m.art)), (vec![255, 255], vec![255, 0])),
            None => assert_eq!(alpha, [255, 0]),
        }
    }
    // Fine pixels: neither is drawn hard, so the transparent pixels stay in the image.
    assert_eq!(hard_pixels(&first_image(&masked("DeviceRGB", 3, false, true, 1.0))), (false, None));
}

/// The mask of an ImageType 3 that is finer than its image keeps its own resolution as the image's
/// opacity mask, over the same area. It was read at the image's, which cut the outline of a photo's
/// silhouette into the image's pixels.
#[test]
fn a_mask_finer_than_its_image_keeps_its_own_resolution() {
    // Two 50-point pixels cut out by a mask of 100 samples of 1 point: the first 30 paint.
    let bits: Vec<u8> = (0..100).map(|i| if i < 30 { 0 } else { 255 }).collect();
    let mask: String = bits.iter().map(|v| format!("{v:02x}")).collect();
    for (space, data) in [("DeviceRGB", "c0".repeat(6)), ("DeviceCMYK", "c0".repeat(8))] {
        let decode = "0 1 ".repeat(data.len() / 4);
        let r = read(&format!(
            "/{space} setcolorspace 100 100 scale << /ImageType 3 /InterleaveType 3 \
             /DataDict << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent 8 /Decode [{decode}] /ImageMatrix [2 0 0 -1 0 1] /DataSource <{data}> >> \
             /MaskDict << /ImageType 1 /Width 100 /Height 1 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [100 0 0 -1 0 1] \
             /DataSource <{mask}> >> >> image"
        ));
        let n = first_image(&r);
        assert_eq!(hard_pixels(&n), (true, Some(false)), "{space}: the image's squares, the mask's fine outline");
        let art = &n.extras().mask.as_ref().unwrap().art;
        assert_eq!(gray_samples(&r, art), bits.iter().map(|v| 255 - v).collect::<Vec<_>>(), "{space}");
        let (a, b) = (n.geometric_bounds().unwrap(), art.geometric_bounds().unwrap());
        assert!((a.x0 - b.x0).abs() < 1e-6 && (a.x1 - b.x1).abs() < 1e-6 && (a.y0 - b.y0).abs() < 1e-6 && (a.y1 - b.y1).abs() < 1e-6, "{space}");
    }
}

/// A file VectorCraft wrote (a legacy `.ai` by its prolog, an EPS by its creator) says
/// `Interpolate false` for the images its document draws with hard pixels, so its other images
/// stay smooth however coarse, as they were; the same program from elsewhere draws hard pixels.
#[test]
fn coarse_images_of_a_file_vectorcraft_wrote_stay_smooth() {
    let pixelated = |header: &str, image: &str| {
        let file = format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n{header}%%EndComments\n100 100 scale {image}\nshowpage\n%%EOF\n");
        first_image(&import(file.as_bytes()).unwrap()).extras().pixelated
    };
    let operands = "2 2 8 [2 0 0 -2 0 2] {<00ffff00>} image";
    let dict = |extra: &str| {
        format!(
            "/DeviceGray setcolorspace << /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [2 0 0 -2 0 2] \
             {extra} /DataSource <00ffff00> >> image"
        )
    };
    let legacy = format!("%%DocumentSuppliedResources: procset {}\n", crate::legacy_ai::PROCSET);
    for own in [&*legacy, "%%Creator: VectorCraft 0.25.2\n"] {
        assert!(!pixelated(own, operands), "{own}");
        assert!(!pixelated(own, &dict("")), "{own}");
        assert!(pixelated(own, &dict("/Interpolate false")), "{own}");
        // The entry marks a fine image too: half a point a pixel.
        assert!(pixelated(own, &format!("0.01 0.01 scale {}", dict("/Interpolate false"))), "{own}");
    }
    for other in ["", "%%DocumentSuppliedResources: procset Another_Prolog 1.0 0\n", "%%Creator: Another App 1.0\n"] {
        assert!(pixelated(other, operands), "{other}");
        assert!(pixelated(other, &dict("")), "{other}");
    }
}

/// An image in the DeviceN space `space`, `w` pixels wide and `h` high, its samples `data` in
/// hexadecimal, with the entries `more` in its dictionary.
fn devicen_image(space: &str, inks: usize, (w, h): (u32, u32), more: &str, data: &str) -> String {
    format!(
        "{space} setcolorspace gsave 80 80 scale << /ImageType 1 /Width {w} /Height {h} /BitsPerComponent 8 /Decode [{}] \
         /ImageMatrix [{w} 0 0 -{h} 0 {h}] {more} /DataSource <{data}> >> image grestore ",
        "0 1 ".repeat(inks)
    )
}

/// Black and the spot ink S, which stands for magenta.
const BLACK_AND_S: &str = "[/DeviceN [/Black (S) cvn] /DeviceCMYK { 0 exch 0 4 -1 roll }]";
/// The same inks, S shown by the square of its tint.
const SQUARED_S: &str = "[/DeviceN [/Black (S) cvn] /DeviceCMYK { dup mul 0 exch 0 4 -1 roll }]";

/// An image whose matrix has no area is left out, and its pixels stop counting.
#[test]
fn a_skipped_devicen_image_releases_its_pixel_bytes() {
    let image = devicen_image(BLACK_AND_S, 2, (2, 2), "", "8080").replace("[2 0 0 -2 0 2]", "[2 0 0 0 0 2]");
    let without_image = image.replace(">> image", ">> pop");
    let used = |body: &str| super::tests::run_looking(body, |it| it.used().0);
    assert_eq!(used(&image), used(&without_image));
}

/// The image EPS export writes for art flattened with its spot inks, a DeviceN image whose tint
/// transform adds its inks up: it opens as a separated image with each ink's plate, and each spot
/// ink as a swatch of its color. It came in as RGB, its inks lost.
#[test]
fn a_devicen_image_keeps_a_plate_for_each_of_its_inks() {
    let space = "[/DeviceN [/Magenta (Spot Orange) cvn (Foil Blue) cvn] /DeviceCMYK {3 array astore 0 1 index 2 get 1 mul add \
                 0 2 index 0 get 1 mul add 2 index 1 get 0.6 mul add 2 index 2 get 0.45 mul add \
                 0 3 index 1 get 1 mul add 0 4 index 2 get 0.2 mul add 5 -1 roll pop}]";
    let (orange, blue) = ([0.0, 0.6, 1.0, 0.0], [1.0, 0.45, 0.0, 0.2]);
    let r = read(&devicen_image(space, 3, (2, 2), "", "8040ff 00ff80 ff0000 000000"));
    let n = first_image(&r);
    let image = blob(&r, &n).separated().expect("a separated image");
    assert_eq!((image.width, image.height), (2, 2));
    let plates: Vec<_> = image.plates.iter().map(|p| (p.name.as_str(), p.cmyk, p.data.as_slice())).collect();
    assert_eq!(
        plates,
        [
            ("Magenta", [0.0, 1.0, 0.0, 0.0], &[0x80, 0, 0xff, 0][..]),
            ("Spot Orange", orange, &[0x40, 0xff, 0, 0][..]),
            ("Foil Blue", blue, &[0xff, 0x80, 0, 0][..])
        ]
    );
    assert!(n.extras().mask.is_none());
    for (name, [c, m, y, k]) in [("Spot Orange", orange), ("Foil Blue", blue)] {
        let swatch = r.document.swatch(name).expect("a swatch of the ink");
        assert!(swatch.spot && swatch.paint == Paint::solid(vectorcraft_color::Color::cmyk(c, m, y, k)), "{swatch:?}");
    }
}

/// The transparent pixels of such an image become its opacity mask, and its Decode array is read.
#[test]
fn a_devicen_image_with_transparent_pixels_keeps_its_plates_under_a_mask() {
    let image = devicen_image(BLACK_AND_S, 2, (3, 1), "/MaskColor [0 255]", "ff40 00ff 8000")
        .replace("/ImageType 1", "/ImageType 4")
        .replace("/Decode [0 1 0 1 ]", "/Decode [1 0 0 1]");
    let r = read(&image);
    let n = first_image(&r);
    let plates: Vec<_> = blob(&r, &n).separated().expect("a separated image").plates.iter().map(|p| p.data.clone()).collect();
    assert_eq!(plates, [vec![0, 0xff, 0x7f], vec![0x40, 0xff, 0]]);
    assert_eq!(gray_samples(&r, &n.extras().mask.as_ref().expect("an opacity mask").art), [255, 0, 255]);
}

/// A DeviceN image of process inks alone is a CMYK image, whatever order the space names them in.
#[test]
fn a_devicen_image_of_process_inks_is_a_cmyk_image() {
    let space = "[/DeviceN [/Black /Cyan] /DeviceCMYK { exch 0 0 3 -1 roll }]";
    let r = read(&devicen_image(space, 2, (2, 1), "", "80ff 0040"));
    assert_eq!(inks(&r).data, [0xff, 0, 0, 0x80, 0x40, 0, 0, 0]);
    assert!(!blob(&r, &first_image(&r)).is_separated());
}

/// A spot ink as a color space.
const ONE_INK: &str = "[/Separation (Spot Red) /DeviceCMYK {0 exch dup 0.91 mul exch 0.76 mul 0}]";

/// An image in one ink comes in as a grayscale image colorized by all of the ink, the paint of a fill in it:
/// its spot swatch stays and the overprint in force goes with it. The image is black in all of the ink and
/// white without it, where it shows paper. It came in as RGB, the ink lost.
#[test]
fn an_image_in_one_ink_comes_in_colorized_by_the_ink() {
    let devicen = ONE_INK.replace("/Separation (Spot Red)", "/DeviceN [(Spot Red) cvn]");
    let indexed = format!("[/Indexed {ONE_INK} 2 <0080ff>]");
    for (space, decode, data) in
        [(ONE_INK, "0 1", "0080ff"), (&*devicen, "0 1", "0080ff"), (ONE_INK, "1 0", "ff7f00"), (&*indexed, "0 255", "000102")]
    {
        let image = devicen_image(space, 1, (3, 1), "", data).replace("/Decode [0 1 ]", &format!("/Decode [{decode}]"));
        let r = read(&format!("true setoverprint {image} {ONE_INK} setcolorspace 1 setcolor 0 0 5 5 rectfill"));
        let image = first_image(&r);
        let square = all(&r.document).into_iter().find(|n| matches!(n.kind, NodeKind::Path { .. })).expect("the square");
        let look = image.extras();
        assert_eq!(look.colorize.as_deref(), fill(&square), "{space}");
        assert!(look.colorize_opaque && look.colorize_overprint && look.mask.is_none(), "{space}: {look:?}");
        assert_eq!(gray_samples(&r, &image), [255, 127, 0], "{space} {decode}");
        assert!(r.document.swatch("Spot Red").is_some_and(|s| s.spot), "{space}");
    }
}

/// The clear pixels of an image in one ink become its opacity mask.
#[test]
fn an_image_in_one_ink_with_clear_pixels_has_a_mask() {
    let r = read(&devicen_image(ONE_INK, 1, (3, 1), "/MaskColor [128]", "0080ff").replace("/ImageType 1", "/ImageType 4"));
    let n = first_image(&r);
    assert_eq!(gray_samples(&r, &n), [255, 127, 0]);
    assert_eq!(gray_samples(&r, &n.extras().mask.as_ref().expect("an opacity mask").art), [255, 0, 255]);
}

/// An image in the ink None paints nothing, as a fill in it does, and one in All is colorized by Registration.
#[test]
fn an_image_in_a_reserved_ink_paints_what_a_fill_in_it_does() {
    let image = |ink: &str| devicen_image(&format!("[/Separation /{ink} /DeviceCMYK {{dup dup dup}}]"), 1, (2, 1), "", "00ff");
    let r = read(&format!("0 0 5 5 rectfill {}", image("None")));
    assert_eq!(all(&r.document).len(), 1, "the square alone: {:?}", all(&r.document));
    assert!(r.document.images.is_empty());
    let r = read(&image("All"));
    let colorize = first_image(&r).extras().colorize.clone();
    assert!(
        matches!(colorize.as_deref(), Some(Paint::Solid { swatch: Some(s), .. }) if s == vectorcraft_color::swatch::REGISTRATION),
        "{colorize:?}"
    );
}

/// An image of indexes into a table of CMYK colors keeps their ink amounts at any bit depth, and one into a
/// table of tints of several inks keeps a plate for each. An index past the last one has the last color.
#[test]
fn an_indexed_image_keeps_the_inks_of_its_table() {
    let image = |space: &str, bits: u32, decode: &str, data: &str| {
        read(&format!(
            "{space} setcolorspace 20 10 scale << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent {bits} /Decode [{decode}] \
             /ImageMatrix [2 0 0 -1 0 1] /DataSource <{data}> >> image"
        ))
    };
    for (bits, decode, data) in [(8, "0 255", "0001"), (1, "0 1", "40"), (2, "0 3", "30")] {
        let r = image("[/Indexed /DeviceCMYK 1 <0a141e2800667f08>]", bits, decode, data);
        assert_eq!(inks(&r).data, [10, 20, 30, 40, 0, 102, 127, 8], "{bits} bits");
    }
    let r = image(&format!("[/Indexed {BLACK_AND_S} 1 <ff408000>]"), 8, "0 255", "0001");
    let plates: Vec<_> = blob(&r, &first_image(&r)).separated().expect("a separated image").plates.iter().map(|p| p.data.clone()).collect();
    assert_eq!(plates, [vec![0xff, 0x80], vec![0x40, 0]]);
}

/// The samples of a JPEG with a channel for each component of the image's color space are in that space, read
/// through the Decode array: the tints of an ink here, and gray the other way around.
#[test]
fn a_jpeg_is_read_in_the_color_space_of_the_image() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
    let gray = Image::from_raw(8, 8, ChannelLayout::Gray, SampleType::U8, vec![64; 64]).unwrap();
    let jpeg = hex(&encode(&gray, Format::Jpeg, &EncodeOptions::default()).unwrap());
    for (space, decode, shown, one_ink) in
        [("/DeviceGray", "0 1", 64u8, false), ("/DeviceGray", "1 0", 191, false), (ONE_INK, "0 1", 191, true), (ONE_INK, "1 0", 64, true)]
    {
        let r = read(&format!(
            "{space} setcolorspace 30 30 scale << /ImageType 1 /Width 8 /Height 8 /BitsPerComponent 8 /Decode [{decode}] \
             /ImageMatrix [8 0 0 -8 0 8] /DataSource currentfile /ASCIIHexDecode filter /DCTDecode filter >> image\n{jpeg}>"
        ));
        let [shade, ..] = pixels(&r, 1, 1)[0];
        assert!(shade.abs_diff(shown) <= 2, "{space} {decode}: {shade}");
        assert_eq!(first_image(&r).extras().colorize.is_some(), one_ink, "{space} {decode}");
    }
}

/// An image whose tint transform doesn't show its inks mixed, gives a spot ink another color than
/// the program gave it before, or cannot be probed opens in its pixel colors with a warning.
/// The program keeps its operand stack and reads the art after the image.
#[test]
fn a_devicen_image_whose_plates_would_show_other_colors_stays_rgb() {
    let cyan_s = "[/Separation (S) /DeviceCMYK { 0 0 0 }] setcolorspace 1 setcolor 90 90 5 5 rectfill ";
    let fails = "[/DeviceN [/Black (S) cvn] /DeviceCMYK { 2 copy add 1 eq { pop pop pop stop } if 0 exch 0 4 -1 roll }]";
    let full_tint_loop = "[/DeviceN [/Black (S) cvn] /DeviceCMYK { 2 copy add 1 eq { 10000000 { 0 pop } repeat } if 0 exch 0 4 -1 roll }]";
    for (case, before, space, listed) in [
        ("squared", "", SQUARED_S, false),
        ("another color", cyan_s, BLACK_AND_S, true),
        ("an ink alone fails", "", fails, false),
        ("a loop at a full tint absent from the pixels", "", full_tint_loop, false),
    ] {
        let image = devicen_image(space, 2, (2, 1), "", "0080 8000");
        let r = super::interp::with_ops_limit(100_000, || {
            read(&format!("{before} 7 {image} count 1 eq {{ 7 eq {{ 0 setgray 95 0 5 5 rectfill }} if }} if"))
        });
        assert!(matches!(&r.warnings[..], [w] if w.contains("mix spot inks")), "{case}: {:?}", r.warnings);
        let image = all(&r.document).into_iter().find(|n| matches!(n.kind, NodeKind::Image(_))).expect("an image");
        let kept = blob(&r, &image);
        assert!(!kept.is_separated() && !kept.is_cmyk(), "{case}");
        assert_eq!(r.document.swatch("S").is_some(), listed, "{case}");
        let magenta = pixel(&r.document, 0, 0);
        assert!(magenta[1] < magenta[0] && magenta[1] < magenta[2], "{case}: {magenta:?}");
        assert_eq!(objects(&r.document).len(), if listed { 3 } else { 2 }, "{case}: the operand stack is as it was");
    }
}

/// An additive transform can differ from the stored plates after tint rounding.
#[test]
fn a_devicen_image_whose_rounded_plates_would_show_other_colors_stays_rgb() {
    let space = "[/DeviceN [/S1 /S2 /S3 /S4 /S5] /DeviceCMYK { add add add add 0 exch 0 0 }]";
    let image = |data| devicen_image(space, 5, (1, 1), "", data).replace("/BitsPerComponent 8", "/BitsPerComponent 12");
    let zero = read(&image("000 000 000 000 000 0"));
    assert!(blob(&zero, &first_image(&zero)).is_separated());

    // Each 8/4095 tint is about 0.498 of an 8-bit step and rounds to zero.
    // Together they give 40/4095 magenta, about 2.49 steps above the stored mix.
    let r = read(&image("008 008 008 008 008 0"));
    assert!(!r.preview);
    assert!(matches!(&r.warnings[..], [w] if w.contains("mix spot inks")), "{:?}", r.warnings);
    let image = all(&r.document).into_iter().find(|n| matches!(n.kind, NodeKind::Image(_))).expect("an image");
    assert_eq!(blob(&r, &image).mime, "image/png");
}

/// What a transform allocates while its inks are probed stops counting once they are known.
#[test]
fn a_devicen_image_releases_the_arrays_allocated_by_its_probes() {
    let space = "[/DeviceN [/Black /S] /DeviceCMYK { 1 array pop pop pop 0 0 0 0 }]";
    let image = devicen_image(space, 2, (1, 1), "", "8080");
    let count = |image: &str| super::tests::run_looking(&format!("/make /array load def {image}"), |it| it.used().0);
    // Both transforms run the same operators for pixels. The alias prevents full-tint probes.
    assert_eq!(count(&image), count(&image.replace("1 array", "1 make")));
}

/// A tint transform that changes the program's dictionaries, itself or through an operator the
/// program defined again, is run for the colors of the pixels only: the image stays RGB.
#[test]
fn a_devicen_image_runs_a_stateful_transform_only_for_its_pixel_colors() {
    for (setup, count) in
        [("/Calls 0 def", "/Calls Calls 1 add def"), ("/Calls 0 def /dup { /Calls Calls 1 add def systemdict /dup get exec } def", "dup pop")]
    {
        let space = format!("[/DeviceN [/Black /S] /DeviceCMYK {{ {count} 0 exch 0 4 -1 roll }}]");
        let image = devicen_image(&space, 2, (3, 1), "", "0080 8000 0080").replace("setcolorspace gsave", "setcolorspace /Calls 0 def gsave");
        let r = read(&format!("{setup} {image} Calls 2 eq {{ 0 setgray 95 0 5 5 rectfill }} if"));
        assert!(!r.preview);
        assert!(matches!(&r.warnings[..], [w] if w.contains("mix spot inks")), "{:?}", r.warnings);
        let image = all(&r.document).into_iter().find(|n| matches!(n.kind, NodeKind::Image(_))).expect("an image");
        let kept = blob(&r, &image);
        assert!(!kept.is_separated() && !kept.is_cmyk());
        assert_eq!(objects(&r.document).len(), 2, "the program counted two distinct pixel colors");
    }
}

/// The plates an image keeps count against the memory its program may use, a byte per ink a pixel,
/// and those it can't keep stop counting.
#[test]
fn the_plates_of_a_devicen_image_are_counted_while_it_keeps_them() {
    for (space, bytes) in [(BLACK_AND_S, 6_000_000), (SQUARED_S, 4_000_000)] {
        let used = super::tests::run_looking(&devicen_image(space, 2, (1000, 1000), "", "8080"), |it| it.used().0);
        assert!((bytes..bytes + 100_000).contains(&used), "{space}: {used} bytes");
    }
}

/// The memory a program has.
const MEMORY_LIMIT: usize = 1 << 30;

/// What `program` leaves when it has `left` bytes of its memory: the bytes it uses, its image and the warnings.
fn run_with_memory(program: &str, left: usize) -> (usize, ImageBlob, Vec<String>) {
    use craft_geom::{Affine, Rect};

    use super::graphics::{GState, Out};
    use super::interp::Interp;

    let charged = MEMORY_LIMIT - left;
    let page = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
    let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
    let mut it = Interp::new(program.as_bytes(), GState::default(), Out::new(Document::new(100.0, 100.0), page, frame));
    it.alloc(charged).unwrap();
    it.run().unwrap();
    let used = it.used().0 - charged;
    let image = it.out.doc.images.values().next().expect("an image").clone();
    let warnings = std::mem::take(&mut it.out.warnings);
    it.release();
    (used, image, warnings)
}

/// An image falls back to RGB when two sets of plate bytes cannot fit together.
#[test]
fn a_devicen_image_stays_rgb_when_its_temporary_planes_do_not_fit() {
    const SIDE: u32 = 512;
    const PIXELS: usize = SIDE as usize * SIDE as usize;
    let program = devicen_image(BLACK_AND_S, 2, (SIDE, SIDE), "", "55").replace("/BitsPerComponent 8", "/BitsPerComponent 1");
    let (with_plates, image, warnings) = run_with_memory(&program, MEMORY_LIMIT);
    assert!(image.is_separated() && warnings.is_empty(), "{warnings:?}");

    // Decoding needs 4 RGBA bytes, 2 ink bytes, and 1/4 sample byte per pixel.
    // Splitting the plates needs 8 bytes per pixel, beyond the 7 left here.
    let (rgb_only, image, warnings) = run_with_memory(&program, 7 * PIXELS);
    assert_eq!(image.mime, "image/png");
    assert!(matches!(&warnings[..], [w] if w.contains("mix spot inks")), "{warnings:?}");
    // Only the image with plates lists the spot ink.
    assert_eq!(with_plates - rgb_only, 2 * PIXELS + super::graphics::spot_bytes("S"));
}

/// A CMYK image falls back to RGB when its inks exceed the import memory or raster size limit. The color
/// settings that the RGB comes from are noted then, and aren't for an image that keeps its inks.
#[test]
fn a_cmyk_image_stays_rgb_when_its_ink_amounts_do_not_fit() {
    use vectorcraft_doc::source_icc::{InkSource, watch_inks};

    const SIDE: u32 = 512;
    const PIXELS: usize = SIDE as usize * SIDE as usize;
    let left = 6 * PIXELS;
    let through_settings = |noted: Option<InkSource>| noted.is_some_and(|inks| inks.settings().is_some());
    for (space, components) in [("[/Indexed /DeviceCMYK 1 <0a141e2800667f08>]", 1), ("/DeviceCMYK", 4)] {
        let program = devicen_image(space, components, (SIDE, SIDE), "", "55").replace("/BitsPerComponent 8", "/BitsPerComponent 1");
        let ((with_inks, image, warnings), noted) = watch_inks(|| run_with_memory(&program, MEMORY_LIMIT));
        assert!(image.is_cmyk() && warnings.is_empty(), "{space}: {warnings:?}");
        assert!(noted.is_none(), "{space}: {noted:?}");

        let ((rgb_only, image, warnings), noted) = watch_inks(|| run_with_memory(&program, left));
        assert_eq!(image.mime, "image/png", "{space}");
        assert_eq!(warnings, [LOST_CMYK], "{space}");
        assert!(through_settings(noted), "{space}");
        // Decoding holds 4 RGBA bytes per pixel and one sample bit per component.
        let samples = PIXELS * components / 8;
        assert!(rgb_only + samples <= left && with_inks + samples > left, "{space}");
        assert_eq!(with_inks - rgb_only, 4 * PIXELS, "{space}");

        let raster_limit = 4 * (PIXELS as u64 - 1);
        let ((rgb_only, image, warnings), noted) =
            watch_inks(|| vectorcraft_doc::with_max_raster_alloc(raster_limit, || run_with_memory(&program, MEMORY_LIMIT)));
        assert_eq!(image.mime, "image/png", "{space} at the raster limit");
        assert_eq!(warnings, [LOST_CMYK], "{space} at the raster limit");
        assert!(through_settings(noted), "{space} at the raster limit");
        assert_eq!(with_inks - rgb_only, 4 * PIXELS, "{space} at the raster limit");
    }
}
