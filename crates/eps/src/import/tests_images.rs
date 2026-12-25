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
use vectorcraft_doc::cmyk::Inks;
use vectorcraft_doc::{ImageBlob, Node, NodeKind};

use super::import;
use super::tests::{all, eps, fastest_png, read};
use super::tests_generators::pixel;

/// Each pixel of the first image, row by row.
fn pixels(r: &crate::Imported, w: u32, h: u32) -> Vec<[u8; 4]> {
    assert!(!r.preview && r.warnings.is_empty(), "{:?}", r.warnings);
    (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| pixel(&r.document, x, y)).collect()
}

/// The first image object.
fn first_image(r: &crate::Imported) -> Arc<Node> {
    assert!(!r.preview && r.warnings.is_empty(), "{:?}", r.warnings);
    all(&r.document).into_iter().find(|n| matches!(n.kind, NodeKind::Image(_))).expect("an image")
}

/// The blob of image object `n`.
fn blob<'d>(r: &'d crate::Imported, n: &Node) -> &'d ImageBlob {
    let NodeKind::Image(im) = &n.kind else { panic!("an image: {n:?}") };
    &r.document.images[&im.key]
}

/// The ink amounts of the first image, a CMYK TIFF.
fn inks(r: &crate::Imported) -> Inks {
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

/// An image of indexes into a table of ink tints takes the colors of the tint transform.
#[test]
fn an_indexed_image_over_inks_goes_through_the_tint_transform() {
    let r = read(
        "[/Indexed [/DeviceN [/One /Two] /DeviceRGB { 0 }] 1 <ff0000ff>] setcolorspace 30 20 scale \
         << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent 8 /Decode [0 255] /ImageMatrix [2 0 0 -1 0 1] /DataSource <0001> >> image",
    );
    assert_eq!(pixels(&r, 2, 1), [[255, 0, 0, 255], [0, 255, 0, 255]]);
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
fn picture() -> Vec<Vec<bool>> {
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
fn fax_data(rows: &[Vec<bool>], k: i32, eol: bool, aligned: bool) -> Vec<u8> {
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
    let r = read(&format!("0 0 1 setrgbcolor 90 80 scale 9000 8000 true [9000 0 0 -8000 0 8000] <{row}> imagemask"));
    assert!(r.warnings.iter().any(|w| w.contains("lower resolution")), "{:?}", r.warnings);
    let image = all(&r.document).into_iter().find(|n| matches!(n.kind, NodeKind::Image(_))).expect("an image");
    assert!(image.extras().colorize.is_some());
    let NodeKind::Image(im) = &image.kind else { panic!("an image") };
    assert_eq!((im.width, im.height), (4500, 4000));
    // Its 4500 × 4000 pixels cover the 90 × 80 points the image does.
    let corner = im.xf * kurbo::Point::new(4500.0, 4000.0);
    let origin = im.xf * kurbo::Point::ZERO;
    assert!(((corner - origin).x.abs() - 90.0).abs() < 1e-6 && ((corner - origin).y.abs() - 80.0).abs() < 1e-6, "{:?}", im.xf);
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
fn gray_samples(r: &crate::Imported, n: &Node) -> Vec<u8> {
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
