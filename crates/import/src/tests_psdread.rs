//! PSD and PSB files' merged image, by color mode, depth and compression, its transparency and profile,
//! and damaged files refused without a panic.

use super::load::raster_image;
use super::psdread::decode;
use super::psdsource::{Part, PsdSource};
use super::*;
use vectorcraft_doc::ImageBlob;

include!("../../engine/src/tests/support/cmd/fileio/tests_psdread_readers.rs");
include!("../../engine/src/tests/support/cmd/fileio/tests_psdread_public.rs");
include!("../../engine/src/tests/support/cmd/fileio/tests_psdread_import.rs");

#[test]
fn layered_tiff_resource_scan_respects_allocation_allowance() {
    let bytes = layered_tiff(&[240, 32, 16, 128], &[255, 255, 255, 255, 247, 143, 135, 255]);
    let tiff = vectorcraft_doc::decode::decode_tiff_with_photoshop_layers(&bytes, 1 << 30).unwrap();
    assert!(!tiff.cut_short);
    let flat = tiff.image.0.to_rgb8();
    let tags = tiff.photoshop.unwrap();
    let resources = tiff_resource(true, 2000, b"Path", &[1, 2, 3]);
    let recover = |layers: &[u8], resources: Option<&[u8]>, allowance| psdread::tiff_layer_transparency(&flat, layers, resources, allowance);
    let recovered = recover(&tags.layers, Some(&resources), 1 << 30).unwrap();
    assert_eq!(recovered.get_pixel(1, 0).0, [240, 32, 16, 128]);
    assert!(recover(&tags.layers, Some(&resources), 0).is_none());
    // Leave enough room for the canvas and tags, but none for decoded layer planes.
    let used = flat.len() as u64 / 3 * 7 + resources.len() as u64 + tags.layers.len() as u64 * 32;
    assert!(recover(&tags.layers, Some(&resources), used).is_none());
    assert!(recover(b"cut short", Some(&resources), 1 << 30).is_none());
}

/// The count of a compressed row says how far the next one is, not how much of it is read.
#[test]
fn a_row_count_of_many_bytes_reads_what_the_row_needs() {
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::source::{OpenFile, Source};
    let count = 8usize << 20;
    let dir = tempfile::tempdir().unwrap();
    // Bytes that give no pixels may also come first, and are read then.
    for (before, few) in [(0, true), (3 << 20, false)] {
        let mut image = [&[0, 1][..], &(count as u32).to_be_bytes()].concat();
        image.resize(6 + before, 0x80);
        image.extend([3, 10, 20, 30, 40]);
        image.resize(6 + count, 0x80);
        let bytes = psd(2, 1, (4, 1), 8, 1, &[], &[], &[], &image);
        let path = dir.path().join(format!("{before}.psb"));
        std::fs::write(&path, &bytes).unwrap();
        let open = OpenFile::open(&path).unwrap();
        let read = std::rc::Rc::new(std::cell::Cell::new(0));
        let seen = std::rc::Rc::clone(&read);
        let sink: ProgressSink = std::rc::Rc::new(move |done, _, _| seen.set(done));
        let shown = scope(&CancelToken::new(), Some(sink), || decode(Source::File(&open), 1 << 30, naive)).unwrap();
        let pixels: Vec<_> = shown.pixels().map(|p| p.0).collect();
        assert_eq!(pixels, [10, 20, 30, 40].map(|v| [v, v, v, 255]), "{before} bytes first");
        assert_eq!(read.get() < 3 << 20, few, "{} bytes read, {before} bytes first", read.get());
    }
}

/// A profile too large to use is not held whole, and the file opens as it does from memory.
#[test]
fn a_profile_too_large_to_use_stays_on_disk() {
    use vectorcraft_doc::cmyk::MAX_ICC;
    use vectorcraft_doc::source::{OpenFile, Source};
    let dir = tempfile::tempdir().unwrap();
    for extra in [1, 2, 3, (8 << 20) + 1] {
        // The block after the profile is still found.
        let resources = [icc_resource(&vec![0; MAX_ICC + extra]), resource(1077, b"", &[7; 6])].concat();
        let bytes = red_psd(&resources);
        let path = dir.path().join(format!("{extra}.psd"));
        std::fs::write(&path, &bytes).unwrap();
        let open = OpenFile::open(&path).unwrap();
        let file = PsdSource::from(Source::File(&open));
        let (id, _, after) = super::psdread::resources(&file.header().unwrap().resources, false).nth(1).unwrap();
        assert_eq!((id, after), (1077, &[7; 6][..]), "{extra} bytes past the limit");
        let small = [icc_resource(&[]), resource(1077, b"", &[7; 6])].concat().len();
        assert_eq!(file.header().unwrap().resources.len(), small + MAX_ICC + 2, "{extra} bytes past the limit");

        let shown = |file: &PsdSource<'_>| super::psdread::decode_tagged(file, 1 << 30).map(|img| img.note);
        assert_eq!(shown(&file), shown(&PsdSource::from(&bytes)), "{extra} bytes past the limit");
    }
}

/// A merged image that ends early, in its last channel here, is told in the image's note. A file whose
/// merged image is whole, or that ends before it, has none.
#[test]
fn a_merged_image_cut_short_is_noted() {
    use super::psdread::{MERGED_CUT_SHORT, merged_cut_short};
    let plain = raw(&[&[200; 4], &[100; 4], &[50; 4], &[255; 4]]);
    // PackBits: the length of each of the 8 rows, then each row as one run.
    let mut packed = vec![0, 1];
    packed.extend([0, 2].repeat(8));
    [200, 100, 50, 255].iter().for_each(|v| packed.extend([255, *v].repeat(2)));
    // Zipped, with bytes that don't compress, so that a cut near the end leaves the colors whole.
    use std::io::Write as _;
    let mut encoder = flate2::write::ZlibEncoder::new(vec![0, 2], flate2::Compression::none());
    encoder.write_all(&plain[2..]).unwrap();
    encoder.flush().unwrap();
    // Without the end of the stream, whose checksum isn't a part of the picture.
    let mut zipped = encoder.get_ref().clone();
    zipped.truncate(zipped.windows(4).rposition(|w| w == [255; 4]).unwrap() + 4);
    for (what, image) in [("raw", &plain), ("PackBits", &packed), ("zip", &zipped)] {
        let whole = psd(1, 4, (2, 2), 8, 3, &[], &[], &[], image);
        assert_eq!(raster_image(&whole).unwrap().note, None, "{what}");
        let cut = &whole[..whole.len() - 1];
        assert_eq!(raster_image(cut).unwrap().note.as_deref(), Some(MERGED_CUT_SHORT), "{what}");
        assert!(super::load::is_loss(MERGED_CUT_SHORT));
        let none = &whole[..whole.len() - image.len()];
        assert!(!merged_cut_short(none).unwrap(), "{what}");
    }
    // Zipped data that ends early in a picture larger than decoding may take, which is not decoded.
    let huge = psd(1, 4, (30_000, 30_000), 8, 3, &[], &[], &[], &zipped);
    assert!(u64::from(30_000u32).pow(2) * 4 > PsdSource::from(&huge).raster_allowance());
    assert!(merged_cut_short(&huge).unwrap());

    // Cut inside the row lengths.
    let whole = psd(1, 4, (2, 2), 8, 3, &[], &[], &[], &packed);
    assert!(merged_cut_short(&whole[..whole.len() - packed.len() + 6]).unwrap());

    let token = vectorcraft_doc::cancel::CancelToken::new();
    let zipped = psd(1, 4, (2, 2), 8, 3, &[], &[], &[], &zipped);
    let file = PsdSource::from(&zipped);
    token.cancel();
    let result = vectorcraft_doc::cancel::scope(&token, None, || merged_cut_short(&file));
    assert!(matches!(result, Err(vectorcraft_doc::cancel::Cancelled)));
    assert!(matches!(file.check(), Err(vectorcraft_doc::source::SourceError::Cancelled)));
}

#[test]
fn packbits_psb_reports_a_cut_in_the_last_row() {
    use super::psdread::{MERGED_CUT_SHORT, merged_cut_short};

    let mut image = 1u16.to_be_bytes().to_vec();
    image.extend(2u32.to_be_bytes().repeat(8));
    for v in [200, 100, 50, 255] {
        image.extend([255, v].repeat(2));
    }
    let whole = psd(2, 4, (2, 2), 8, 3, &[], &[], &[], &image);
    let cut = &whole[..whole.len() - 1];
    assert!(!merged_cut_short(whole.as_slice()).unwrap());
    assert!(merged_cut_short(cut).unwrap());
    assert_eq!(raster_image(&whole).unwrap().note, None);
    assert_eq!(raster_image(cut).unwrap().note.as_deref(), Some(MERGED_CUT_SHORT));
}

/// PackBits image data: the length of each of `rows`, then the rows as they are stored.
fn packed_rows(rows: &[&[u8]]) -> Vec<u8> {
    let lengths = rows.iter().flat_map(|row| (row.len() as u16).to_be_bytes());
    [0, 1].into_iter().chain(lengths).chain(rows.iter().flat_map(|row| row.iter().copied())).collect()
}

/// The pixels that a PackBits row lacks are the paper in every color mode and depth, and transparent in the
/// transparency channel. The image's note says so.
#[test]
fn pixels_missing_from_rows_of_a_merged_image_are_blank() {
    use super::psdread::{MERGED_ROWS_SHORT, MULTICHANNEL_NOTE};
    let paper = [255u8; 4];
    let transparent = layer_count(-1, false);
    let mut palette = vec![0u8; 768];
    for (i, rgb) in [(0, [10, 20, 40]), (3, [250, 251, 252]), (5, [255, 0, 0])] {
        (palette[i], palette[256 + i], palette[512 + i]) = (rgb[0], rgb[1], rgb[2]);
    }
    let image = |mode, depth, (width, channels), layers: &[u8], rows: &[&[u8]]| {
        psd(1, channels, (width, 1), depth, mode, if mode == 2 { &palette } else { &[] }, &[], layers, &packed_rows(rows))
    };
    // The first and the last pixel. The data of a row that is too short gives the first one.
    let cases = [
        ("bitmap", image(0, 1, (16, 1), &[], &[&[0, 255]]), [[0, 0, 0, 255], paper]),
        ("gray", image(1, 8, (2, 1), &[], &[&[0, 10]]), [[10, 10, 10, 255], paper]),
        ("indexed", image(2, 8, (2, 1), &[], &[&[0, 0]]), [[10, 20, 40, 255], [250, 251, 252, 255]]),
        ("RGB", image(3, 8, (2, 3), &[], &[&[0, 10], &[1, 20, 30], &[1, 40, 50]]), [[10, 20, 40, 255], [255, 30, 50, 255]]),
        // The data of the red row ends inside its second sample.
        (
            "16-bit RGB",
            image(3, 16, (2, 3), &[], &[&[2, 10, 10, 0], &[255, 20, 255, 30], &[255, 40, 255, 50]]),
            [[10, 20, 40, 255], [255, 30, 50, 255]],
        ),
        ("32-bit RGB", image(3, 32, (2, 3), &[], &[&[253, 0], &[249, 0], &[249, 0]]), [[0, 0, 0, 255], [255, 0, 0, 255]]),
        ("transparency", image(3, 8, (2, 4), &transparent, &[&[1, 10, 20], &[1, 20, 30], &[1, 40, 50], &[0, 255]]), [[10, 20, 40, 255], [0; 4]]),
        // A set bit is transparent.
        ("bitmap transparency", image(0, 1, (16, 2), &transparent, &[&[1, 0, 0], &[0, 0]]), [paper, [0; 4]]),
        ("multichannel", image(7, 8, (2, 2), &[], &[&[0, 255], &[255, 255]]), [paper, paper]),
    ];
    let multichannel = format!("{MERGED_ROWS_SHORT}. {MULTICHANNEL_NOTE}");
    for (what, file, expected) in cases {
        let shown = decode(&file, 1 << 20, naive).unwrap();
        assert_eq!([0, shown.width() - 1].map(|x| shown.get_pixel(x, 0).0), expected, "{what}");
        let note = raster_image(&file).unwrap().note.unwrap();
        assert_eq!(note, if what == "multichannel" { multichannel.as_str() } else { MERGED_ROWS_SHORT }, "{what}");
        assert!(super::load::is_loss(&note), "{what}");
    }
    // Lab white has no color: a and b are in the middle of their axes.
    let eight = [[&[0, 0][..], &[0, 128], &[0, 128]], [&[1, 0, 255][..], &[1, 128, 128], &[1, 128, 128]]];
    let sixteen = [[&[1, 0, 0][..], &[1, 128, 128], &[1, 128, 128]], [&[3, 0, 0, 255, 255][..], &[253, 128], &[253, 128]]];
    for (depth, rows) in [(8, eight), (16, sixteen)] {
        let [short, whole] = rows.map(|rows| raster_image(&image(9, depth, (2, 3), &[], &rows)).unwrap());
        assert_eq!((short.blob, short.note.as_deref()), (whole.blob, Some(MERGED_ROWS_SHORT)), "{depth} bits");
        assert_eq!(whole.note, None, "{depth} bits");
    }
}

/// No ink is printed where a row of a CMYK file lacks its samples, and the inks are kept.
#[test]
fn short_rows_of_a_cmyk_file_print_no_ink() {
    use super::psdread::MERGED_ROWS_SHORT;
    // Stored as 255 − amount.
    let eight = packed_rows(&[&[0, 55], &[1, 155, 205], &[255, 255], &[0, 255]]);
    let sixteen = packed_rows(&[&[2, 55, 55, 0], &[255, 155, 255, 205], &[253, 255], &[1, 255, 255]]);
    for (depth, data) in [(8, eight), (16, sixteen)] {
        let img = raster_image(&psd(1, 4, (2, 1), depth, 4, &[], &[], &[], &data)).unwrap();
        let samples = [200, 100, 0, 0, 0, 50, 0, 0].map(|ink| vec![ink; usize::from(depth / 8)]).concat();
        assert_eq!(craft_image_codecs::decode(&img.blob.bytes).unwrap().data(), samples, "{depth} bits");
        assert!(img.blob.is_cmyk(), "{depth} bits");
        assert_eq!(img.note.as_deref(), Some(MERGED_ROWS_SHORT), "{depth} bits");
    }
}

/// Canceling stops the read of a spot PSD before its plates are made, whatever its colors, and the file says
/// why it can't be read any further.
#[test]
fn a_canceled_read_makes_no_plates_of_a_spot_psd() {
    use super::psdread::SpotError;
    use vectorcraft_doc::cancel::{CancelToken, scope};
    let display = [&1u32.to_be_bytes()[..], &[0; 10], &100u16.to_be_bytes(), &[2]].concat();
    let resources = [resource(1077, b"", &display), resource(1006, b"", b"\x04Spot")].concat();
    let plane = [0; 2];
    for (mode, colors) in [(1, 1), (3, 3), (4, 4)] {
        let planes = vec![plane.as_slice(); colors + 1];
        let bytes = psd(1, planes.len() as u16, (2, 1), 8, mode, &[], &resources, &[], &raw(&planes));
        let file = PsdSource::from(&bytes);
        let token = CancelToken::new();
        token.cancel();
        let read = || super::load::psd_spot_image(&file, &vectorcraft_color::cms::active());
        assert!(matches!(scope(&token, None, read), Err(SpotError::Unavailable(_))), "mode {mode}");
        assert!(matches!(file.check(), Err(vectorcraft_doc::source::SourceError::Cancelled)), "mode {mode}");
        let plates = read().unwrap().unwrap().blob.separated().unwrap();
        assert_eq!(plates.coverage("Spot", &|_| true), [255, 255], "mode {mode}");
    }
}

/// A cancel in any read of the PackBits samples of a spot PSD on disk is no damage: the plates are
/// unavailable, and the file says why it can't be read any further.
#[test]
fn a_canceled_packbits_spot_read_reports_unavailable() {
    use super::psdread::{SpotError, decode_spots};
    use std::cell::Cell;
    use std::rc::Rc;
    use vectorcraft_doc::cancel::{CancelToken, Cancelled, ProgressSink, scope};
    use vectorcraft_doc::source::{OpenFile, READ_STEP, Source, SourceError};

    let display = [&1u32.to_be_bytes()[..], &[0; 10], &100u16.to_be_bytes(), &[2]].concat();
    let resources = [resource(1077, b"", &display), resource(1006, b"", b"\x04Spot")].concat();
    let packed = packed_rows(&[&[255, 255], &[255, 255], &[255, 0], &[255, 0]]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("spot.psd");
    std::fs::write(&path, psd(1, 2, (2, 2), 8, 1, &[], &resources, &[], &packed)).unwrap();
    let cms = vectorcraft_color::cms::active();

    // Counts the reads and cancels the job in read `last`, counted from 1.
    let progress = |token: &CancelToken, last: usize| {
        let reads = Rc::new(Cell::new(0));
        let (stop, seen) = (token.clone(), reads.clone());
        let sink: ProgressSink = Rc::new(move |_, _, what| {
            if what == READ_STEP {
                seen.set(seen.get() + 1);
                if seen.get() == last {
                    stop.cancel();
                }
            }
        });
        (reads, sink)
    };
    let open = OpenFile::open(&path).unwrap();
    let file = PsdSource::from(Source::File(&open));
    let token = CancelToken::new();
    let (reads, sink) = progress(&token, 0);
    let plates = scope(&token, Some(sink), || decode_spots(&file, file.raster_allowance(), &cms)).unwrap().unwrap().plates;
    assert_eq!(plates.coverage("Spot", &|_| true), [255; 4]);
    assert!(reads.get() > 0);

    for last in 1..=reads.get() {
        let open = OpenFile::open(&path).unwrap();
        let file = PsdSource::from(Source::File(&open));
        let token = CancelToken::new();
        let (_, sink) = progress(&token, last);
        let read = scope(&token, Some(sink), || super::load::psd_spot_image(&file, &cms));
        assert!(matches!(read, Err(SpotError::Unavailable(reason)) if reason == Cancelled.to_string()), "canceled in read {last}");
        assert!(matches!(file.check(), Err(SourceError::Cancelled)), "canceled in read {last}");
    }
}

/// A cancel while the colors of an RGB spot PSD become inks leaves the process plates without ink.
#[test]
fn canceling_rgb_conversion_leaves_the_process_plates_blank() {
    use super::psdread::rgb_to_inks;
    use std::cell::Cell;
    use vectorcraft_doc::cancel::{CancelToken, Cancelled, scope};
    use vectorcraft_doc::separated::InkPlate;

    let rgb = [&[32, 64][..], &[64, 128], &[128, 192]];
    let bytes = psd(1, 3, (1, 2), 8, 3, &[], &[], &[], &raw(&rgb));
    let file = PsdSource::from(&bytes);
    let header = file.header().unwrap();
    for cancel in [false, true] {
        let token = CancelToken::new();
        let calls = Cell::new(0);
        let mut inks = vectorcraft_color::cms::PROCESS_PLATES.map(|name| InkPlate { name: name.into(), cmyk: [0.0; 4], data: vec![0; 2] });
        let convert = |_| {
            calls.set(calls.get() + 1);
            if cancel {
                token.cancel();
            }
            [0.4; 4]
        };
        let result = scope(&token, None, || rgb_to_inks(header, rgb, convert, &mut inks));
        let (expected, ink) = if cancel { (Err(Cancelled.to_string()), 0) } else { (Ok(()), 102) };
        assert_eq!(result, expected);
        if cancel {
            assert_eq!(calls.get(), 1);
        }
        for plate in inks {
            assert_eq!(plate.data, [ink; 2], "{}, canceled: {cancel}", plate.name);
        }
    }
}

/// A cancel while the samples of a file on disk are read stops their decoding, whatever their compression, and
/// the file says why it can't be read any further.
#[test]
fn a_cancel_while_samples_are_read_stops_their_decoding() {
    use std::cell::Cell;
    use std::rc::Rc;
    use vectorcraft_doc::cancel::{CancelToken, Cancelled, ProgressSink, scope};
    use vectorcraft_doc::source::{OpenFile, Source, SourceError};
    let zip = |method: u8, samples: &[u8]| {
        let mut z = flate2::write::ZlibEncoder::new(vec![0, method], flate2::Compression::default());
        std::io::Write::write_all(&mut z, samples).unwrap();
        z.finish().unwrap()
    };
    // Zipped data is unpacked 1 MiB at a time, and its prediction is undone row by row.
    let sevens = vec![7; 2 << 20];
    let cases = [
        ("PackBits", [2, 2], packed_rows(&[&[1, 10, 20], &[1, 30, 40]]), vec![10, 20, 30, 40]),
        ("zip", [2048, 1024], zip(2, &sevens), sevens),
        ("zip with prediction", [2, 2], zip(3, &[10, 10, 30, 10]), vec![10, 20, 30, 40]),
    ];
    let dir = tempfile::tempdir().unwrap();
    for (what, [rows, row], image, whole) in cases {
        let path = dir.path().join(format!("{what}.psd"));
        std::fs::write(&path, psd(1, 1, (row as u32, rows as u32), 8, 1, &[], &[], &[], &image)).unwrap();
        let open = OpenFile::open(&path).unwrap();
        // The samples when the read with the number `last` cancels, the number of reads, and what the file says.
        let read = |last: usize| {
            let file = PsdSource::from(Source::File(&open));
            let (token, reads) = (CancelToken::new(), Rc::new(Cell::new(0)));
            let (stop, seen) = (token.clone(), Rc::clone(&reads));
            let sink: ProgressSink = Rc::new(move |_, _, _| {
                seen.set(seen.get() + 1);
                if seen.get() == last {
                    stop.cancel();
                }
            });
            let merged = &file.header().unwrap().merged;
            let samples = scope(&token, Some(sink), || super::psdread::layer_channel(merged, rows, row, false, 8));
            (samples, reads.get(), file.check())
        };
        let (samples, reads, readable) = read(0);
        assert!(readable.is_ok(), "{what}: {:?}", readable.err());
        assert!(samples == Ok(whole), "{what}");
        // The last read is the one of the samples.
        let (samples, _, readable) = read(reads);
        assert_eq!(samples, Err(Cancelled.to_string()), "{what}");
        assert!(matches!(readable, Err(SourceError::Cancelled)), "{what}");
    }
}

#[test]
fn a_precanceled_raw_psd_in_memory_stops_before_copying_samples() {
    use vectorcraft_doc::cancel::{CancelToken, Cancelled, scope};
    use vectorcraft_doc::source::SourceError;

    let samples = [10, 20, 30, 40];
    let bytes = psd(1, 1, (2, 2), 8, 1, &[], &[], &[], &raw(&[&samples]));
    let file = PsdSource::from(&bytes);
    let merged = &file.header().unwrap().merged;
    let read = || super::psdread::layer_channel(merged, 2, 2, false, 8);
    assert_eq!(read(), Ok(samples.to_vec()));

    let token = CancelToken::new();
    token.cancel();
    assert_eq!(scope(&token, None, read), Err(Cancelled.to_string()));
    let fault = file.check();
    assert!(matches!(fault, Err(SourceError::Cancelled)), "{fault:?}");
}

#[test]
fn cmyk_psd_native_budget_keeps_the_rgba_fallback_available() {
    let bytes = psd(1, 4, (2, 1), 16, 4, &[], &[], &[], &raw(&[&[0xff; 4], &[0xff; 4], &[0xff; 4], &[0; 4]]));
    assert!(super::psdread::decode_cmyk(&PsdSource::from(&bytes), 24).unwrap().is_none());
    assert_eq!(decode(&bytes, 24, naive).unwrap().into_raw(), [0, 0, 0, 255, 0, 0, 0, 255]);
    assert!(decode(&bytes, 1, naive).is_err());
}

/// The inks of a CMYK PSD are read within the limit one image has now: two 16-bit pixels of four
/// inks take 32 bytes, their planes and the samples put together. Within less they are read in RGB.
#[test]
fn a_cmyk_psd_keeps_its_inks_within_the_current_limit() {
    let file = psd(1, 4, (2, 1), 16, 4, &[], &[], &[], &raw(&[&[0xff; 4], &[0xff; 4], &[0xff; 4], &[0; 4]]));
    let inks = |max: u64| vectorcraft_doc::with_max_raster_alloc(max, || raster_image(&file)).unwrap().blob.is_cmyk();
    assert!(inks(32));
    assert!(!inks(31));
    assert!(super::psdread::opaque_cmyk(&PsdSource::from(&file)));
    let gray = psd(1, 1, (2, 1), 8, 1, &[], &[], &[], &raw(&[&[10, 200]]));
    assert!(!super::psdread::opaque_cmyk(&PsdSource::from(&gray)));
}

/// PSD files and their layers are refused as too large when there isn't enough memory for their
/// samples, however they are compressed, or for the RGBA pixels made of them. A CMYK one isn't
/// read as RGB, without its inks.
#[test]
fn a_psd_without_the_memory_for_its_samples_is_refused() {
    use vectorcraft_doc::cmyk::with_image_room;
    // Two pixels of four inks: a sample is a row of its own.
    let samples = [191u8, 255, 127, 0, 63, 127, 223, 0];
    let zipped = {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut z, &samples).unwrap();
        z.finish().unwrap()
    };
    // PackBits: every row's byte count, 2, then its rows of one literal byte.
    let packed = [[0u8, 2].repeat(8), samples.iter().flat_map(|&v| [0, v]).collect()].concat();
    for (method, data) in [(0u16, samples.to_vec()), (1, packed), (2, zipped)] {
        let data = [method.to_be_bytes().to_vec(), data].concat();
        let file = psd(1, 4, (1, 2), 8, 4, &[], &[], &[], &data);
        let e = with_image_room(7, || raster_image(&file)).err().expect("refused");
        assert_eq!(e.to_string(), "the image is too large to read", "compression {method}");
        let read = with_image_room(8, || raster_image(&file)).unwrap();
        assert_eq!(read.blob.cmyk().unwrap().data, [64, 128, 192, 32, 0, 255, 128, 255], "compression {method}");
        let layer = |room| with_image_room(room, || super::psdread::layer_channel(&Part::from(&data[..]), 8, 1, false, 8));
        assert_eq!(layer(7), Err("the image is too large to read".to_string()), "layer, compression {method}");
        assert_eq!(layer(8), Ok(samples.to_vec()), "layer, compression {method}");
        // The layer reader tries a plane again after a lack of memory, not after damaged data.
        assert!(super::psdread::no_memory(&layer(7).unwrap_err()), "compression {method}");
        let cut = super::psdread::layer_channel(&Part::from(&data[..6]), 8, 1, false, 8);
        assert!(cut.is_err_and(|e| !super::psdread::no_memory(&e)), "compression {method}");
    }
    // Two gray pixels take 2 bytes, their RGBA pixels 8.
    let gray = psd(1, 1, (2, 1), 8, 1, &[], &[], &[], &raw(&[&[10, 200]]));
    let e = with_image_room(7, || raster_image(&gray)).err().expect("refused");
    assert_eq!(e.to_string(), "the PSD image is too large to read (2 × 1 pixels)");
    assert!(with_image_room(8, || raster_image(&gray)).is_ok());
}

#[test]
fn cmyk_psd_depth_and_compression_preserve_exact_samples() {
    for version in [1, 2] {
        for depth in [8, 16] {
            let values = if depth == 8 { [191u16, 127, 63, 223] } else { [0xcdef, 0x89ab, 0x4567, 0x0123] };
            let planes: Vec<Vec<u8>> = values.iter().map(|v| if depth == 8 { vec![*v as u8] } else { v.to_be_bytes().to_vec() }).collect();
            let uncompressed = planes.concat();
            for method in 0..=3u16 {
                let mut data = method.to_be_bytes().to_vec();
                match method {
                    0 => data.extend(&uncompressed),
                    1 => {
                        for p in &planes {
                            let count = (p.len() + 1) as u32;
                            if version == 2 { data.extend(count.to_be_bytes()) } else { data.extend((count as u16).to_be_bytes()) }
                        }
                        for p in &planes {
                            data.push((p.len() - 1) as u8);
                            data.extend(p);
                        }
                    }
                    _ => {
                        // One sample per row has the same bytes with or without prediction.
                        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                        std::io::Write::write_all(&mut z, &uncompressed).unwrap();
                        data.extend(z.finish().unwrap());
                    }
                }
                let bytes = psd(version, 4, (1, 1), depth, 4, &[], &[], &[], &data);
                let img = raster_image(&bytes).unwrap();
                assert!(img.blob.is_cmyk(), "version {version}, depth {depth}, compression {method}");
                assert_eq!(img.blob.is_cmyk16(), depth == 16);
                let decoded = craft_image_codecs::decode(&img.blob.bytes).unwrap();
                let expected: Vec<u8> =
                    values.iter().flat_map(|v| if depth == 8 { vec![255 - *v as u8] } else { (65535 - v).to_ne_bytes().to_vec() }).collect();
                assert_eq!(decoded.data(), expected);
                assert!(super::psdread::decode_cmyk(&PsdSource::from(&bytes), 1).unwrap().is_none());
                let cut = &bytes[..bytes.len() - data.len() + 2];
                assert!(super::psdread::decode_cmyk(&PsdSource::from(cut), 1 << 30).is_err());
            }
        }
    }
    let planes: [&[u8]; 5] = [&[255], &[255], &[255], &[255], &[128]];
    let saved = psd(1, 5, (1, 1), 8, 4, &[], &[], &[], &raw(&planes));
    assert!(raster_image(&saved).unwrap().blob.is_cmyk(), "a saved selection is not transparency");
    let alpha = psd(1, 5, (1, 1), 8, 4, &[], &[], &layer_count(-1, false), &raw(&planes));
    let img = raster_image(&alpha).unwrap();
    assert!(!img.blob.is_cmyk());
    assert_eq!(craft_image_codecs::decode(&img.blob.bytes).unwrap().to_rgba8()[3], 128);
}

/// The PNG a PSD file's merged image is kept as holds the clipping path the file names, and only a
/// text chunk within the size limit that reads as a path gives one back.
#[test]
fn the_kept_png_holds_the_clipping_path_within_bounds() {
    let img = raster_image(&red_psd(&triangle_resources())).unwrap();
    let (path, rule) = img.clip.clone().expect("the file's clipping path");
    assert_eq!(rule, craft_geom::FillRule::EvenOdd);
    assert_eq!(super::load::png_clip(&img.blob.bytes), Some(path));
    let plain = raster_image(&red_psd(&[])).unwrap();
    assert!(plain.clip.is_none() && super::load::png_clip(&plain.blob.bytes).is_none());
    let with = |text: String| vectorcraft_render::encode::png::with_text(plain.blob.bytes.to_vec(), &[("VectorCraft clip", text.into())]);
    assert_eq!(super::load::png_clip(&with("not a path".into())), None);
    assert_eq!(super::load::png_clip(&with(" ".repeat((16 << 20) + 1))), None, "a chunk past the limit is not read");
}

/// Versions of the app up to 0.27 stored the merged image of a file as a PNG of 8-bit RGBA pixels without the
/// profile, written in one piece. Versions up to 0.24 left out the clipping path, and stored opaque CMYK that
/// way too, with its inks converted by the color settings.
#[test]
fn the_older_keys_of_a_merged_image_are_those_of_its_untagged_png() {
    use super::load::{older_psd_composite_keys, psd_composite};
    use super::ppi::with_png_resolution;
    use vectorcraft_color::cms::{Cms, ColorSettings, DEVICE_CMYK, with_active};
    use vectorcraft_render::encode::png::with_text;

    let untagged = |(w, h): (u32, u32), pixel: [u8; 4]| {
        let mut png = vec![];
        image::RgbaImage::from_pixel(w, h, image::Rgba(pixel)).write_with_encoder(image::codecs::png::PngEncoder::new(&mut png)).unwrap();
        png
    };
    let dpi = [&(300u32 << 16).to_be_bytes()[..], &[0, 1, 0, 1], &(150u32 << 16).to_be_bytes(), &[0, 1, 0, 1]].concat();
    let resources = [icc_resource(&swapped_rgb_profile()), resource(1005, b"", &dpi), triangle_resources()].concat();
    let rgb = psd(1, 3, (100, 50), 8, 3, &[], &resources, &[], &raw(&[&[200; 5000], &[40; 5000], &[90; 5000]]));
    let clip = serde_json::to_string(&super::psdread::clipping_path(&rgb).unwrap()).unwrap();
    let rgb_png = with_png_resolution(&untagged((100, 50), [200, 40, 90, 255]), (300.0, 150.0));
    let gray = psd(1, 1, (2, 1), 8, 1, &[], &icc_resource(&gray_profile(&[461])), &[], &raw(&[&[90; 2]]));
    // Without a profile, only the size of the image makes its PNG another one: a large image is written in parts.
    let large = psd(1, 1, (4096, 2048), 8, 1, &[], &[], &[], &raw(&[&vec![90; 4096 * 2048]]));
    // The uncalibrated inks show solid cyan as (0, 255, 255).
    let cyan = psd(1, 4, (2, 1), 8, 4, &[], &[], &[], &raw(&[&[0; 2], &[255; 2], &[255; 2], &[255; 2]]));
    let settings = ColorSettings { cmyk: DEVICE_CMYK.into(), ..Default::default() };
    let cms = std::sync::Arc::new(Cms::new(&settings).unwrap());
    for (what, file, older) in [
        ("RGB", rgb, vec![rgb_png.clone(), with_text(rgb_png, &[("VectorCraft clip", clip.into())])]),
        ("grayscale", gray, vec![untagged((2, 1), [90, 90, 90, 255])]),
        ("large", large, vec![untagged((4096, 2048), [90, 90, 90, 255])]),
        ("CMYK", cyan, vec![untagged((2, 1), [0, 255, 255, 255])]),
    ] {
        let older: Vec<_> = older.into_iter().map(|png| ImageBlob::png(png).content_key()).collect();
        let (now, keys) = with_active(cms.clone(), || (psd_composite(&file).unwrap().key, older_psd_composite_keys(&file).unwrap()));
        assert_eq!(keys, older, "{what}");
        assert!(!older.contains(&now), "{what}: the image is stored in another form now");
    }
}

/// The merged image of an RGB file, PSD and PSB, 8 and 16 bits, with and without transparency, and
/// of an Indexed one keeps the file's color numbers and carries the profile the file embeds.
#[test]
fn rgb_merged_images_carry_the_embedded_profile() {
    let icc = swapped_rgb_profile();
    let r = icc_resource(&icc);
    let flat: [&[u8]; 3] = [&[200], &[40], &[90]];
    let wide: [&[u8]; 3] = [&[200, 200], &[40, 40], &[90, 90]];
    let clear: [&[u8]; 4] = [&[200], &[40], &[90], &[255]];
    let mut palette = vec![0; 768];
    (palette[1], palette[257], palette[513]) = (200, 40, 90);
    let files = [
        ("PSD", psd(1, 3, (1, 1), 8, 3, &[], &r, &[], &raw(&flat))),
        ("PSB", psd(2, 3, (1, 1), 8, 3, &[], &r, &[], &raw(&flat))),
        ("16 bits", psd(1, 3, (1, 1), 16, 3, &[], &r, &[], &raw(&wide))),
        ("transparency", psd(1, 4, (1, 1), 8, 3, &[], &r, &layer_count(-1, false), &raw(&clear))),
        ("Indexed", psd(1, 1, (1, 1), 8, 2, &palette, &r, &[], &raw(&[&[1]]))),
    ];
    for (what, f) in files {
        let (stored, px) = tagged_png(&raster_image(&f).unwrap().blob);
        assert!(stored.as_ref() == Some(&icc), "{what}: carries the profile");
        assert_eq!(px.get_pixel(0, 0).0, [200, 40, 90, 255], "{what}: keeps the numbers");
    }
}

/// The merged image of a Grayscale file, PSD and PSB, 8 and 16 bits, with and without transparency,
/// and of a Duotone one keeps the file's gray numbers and carries the gray profile the file embeds.
#[test]
fn gray_merged_images_carry_the_embedded_profile() {
    let icc = gray_profile(&[461]);
    let r = icc_resource(&icc);
    let flat: [&[u8]; 1] = [&[90, 200]];
    // Half transparent, 90 is stored on white as 90 × 128 / 255 + 127 = 172.
    let clear: [&[u8]; 2] = [&[172, 200], &[128, 255]];
    let files = [
        ("PSD", psd(1, 1, (2, 1), 8, 1, &[], &r, &[], &raw(&flat)), 255),
        ("PSB", psd(2, 1, (2, 1), 8, 1, &[], &r, &[], &raw(&flat)), 255),
        ("16 bits", psd(1, 1, (2, 1), 16, 1, &[], &r, &[], &raw(&[&[90, 90, 200, 200]])), 255),
        ("transparency", psd(1, 2, (2, 1), 8, 1, &[], &r, &layer_count(-1, false), &raw(&clear)), 128),
        ("Duotone", psd(1, 1, (2, 1), 8, 8, &[7; 40], &r, &[], &raw(&flat)), 255),
    ];
    for (what, f, alpha) in files {
        let blob = raster_image(&f).unwrap().blob;
        let (stored, px) = tagged_png(&blob);
        assert!(stored.as_ref() == Some(&icc), "{what}: carries the profile");
        let [left, right] = [0, 1].map(|x| px.get_pixel(x, 0).0);
        assert!(near(left, [90, 90, 90, alpha], 1), "{what}: keeps the numbers: {left:?}");
        assert_eq!(right, [200, 200, 200, 255], "{what}: keeps the numbers");
        // An opaque image has no alpha channel, so any color can colorize it.
        assert_eq!(blob.gray_source().map(|gray| gray.alpha), Some(alpha < 255), "{what}");
    }
}

/// The linear colors of a 32-bit RGB file get sRGB's curve, and the image carries a profile of that
/// curve and the primaries of the one the file embeds, here ProPhoto RGB, whose own gamma is 1.8,
/// and Display P3. Those of a Grayscale file and of a file whose profile has sRGB's primaries come
/// in as they do without one.
#[test]
fn thirty_two_bit_colors_keep_the_primaries_of_the_profile() {
    use vectorcraft_color::cms::{self, IccProfile, Intent};
    let resource_of = |name: &str| icc_resource(&cms::icc_bytes(name).unwrap());
    let [half, quarter] = [0.5f32, 0.25].map(f32::to_be_bytes);
    let rgb = |r: &[u8]| psd(1, 3, (1, 1), 32, 3, &[], r, &[], &raw(&[&half, &quarter, &quarter]));
    let read = |f: &[u8]| {
        let (stored, px) = tagged_png(&raster_image(f).unwrap().blob);
        (stored.map(|icc| IccProfile::from_bytes(None, &icc).unwrap()), px.get_pixel(0, 0).0)
    };
    let shown = |p: &IccProfile, [r, g, b, a]: [u8; 4]| {
        let [r, g, b] = p.to_srgb(&[r, g, b].map(|v| f32::from(v) / 255.0), Intent::RelativeColorimetric).unwrap();
        let [r, g, b] = [r, g, b].map(|v| (v * 255.0).round() as u8);
        [r, g, b, a]
    };
    // sRGB's curve gives 188 for a half and 137 for a quarter.
    let plain = [188, 137, 137, 255];
    let (none, px) = read(&rgb(&[]));
    assert!(none.is_none() && px == plain, "{px:?}");
    let (none, px) = read(&rgb(&resource_of(cms::SRGB)));
    assert!(none.is_none() && px == plain, "sRGB's primaries: {px:?}");
    let (p3, px) = read(&rgb(&resource_of(cms::DISPLAY_P3)));
    assert_eq!(px, plain, "Display P3: the numbers");
    // In sRGB's primaries, the linear color is (0.556, 0.240, 0.245).
    let got = shown(&p3.expect("a profile"), px);
    assert!(near(got, [197, 134, 136, 255], 1), "{got:?}");
    let (wide, px) = read(&rgb(&resource_of(cms::PROPHOTO_RGB)));
    assert_eq!(px, plain, "ProPhoto RGB: the numbers");
    let gray = shown(&wide.expect("a profile"), [188, 188, 188, 255]);
    assert!(near(gray, [188, 188, 188, 255], 1), "sRGB's curve, not a gamma of 1.8: {gray:?}");

    // The profile keeps the swapped colorants and uses a perceptual lookup table in place of the tone curves.
    let mut icc = swapped_rgb_profile();
    let lut = lookup_table(3, 3, vec![0; 24]);
    let count = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    let mut tags = Vec::new();
    for tag in icc[132..132 + count * 12].as_chunks::<12>().0 {
        if !matches!(&tag[..4], b"rTRC" | b"gTRC" | b"bTRC") {
            tags.extend_from_slice(tag);
        }
    }
    tags.extend_from_slice(b"A2B0");
    tags.extend((icc.len() as u32).to_be_bytes());
    tags.extend((lut.len() as u32).to_be_bytes());
    icc[128..132].copy_from_slice(&((tags.len() / 12) as u32).to_be_bytes());
    icc[132..132 + tags.len()].copy_from_slice(&tags);
    icc.extend(lut);
    let len = icc.len() as u32;
    icc[..4].copy_from_slice(&len.to_be_bytes());
    let original = IccProfile::from_bytes(None, &icc).unwrap();
    assert!(original.to_srgb(&[1.0; 3], Intent::RelativeColorimetric).is_none(), "the perceptual table cannot serve the relative intent");
    let (rebuilt, px) = read(&rgb(&icc_resource(&icc)));
    assert_eq!(px, plain, "the encoded samples");
    let got = shown(&rebuilt.expect("a profile rebuilt from the colorants"), px);
    assert!(near(got, [137, 188, 137, 255], 1), "the swapped primaries: {got:?}");

    let gray = |r: &[u8]| raster_image(&psd(1, 1, (1, 1), 32, 1, &[], r, &[], &raw(&[&half]))).unwrap().blob;
    assert!(gray(&icc_resource(&gray_profile(&[461]))).bytes == gray(&[]).bytes, "linear grays");
}

/// A gray profile that is cut short, or one of another color space, is left out of a Grayscale file,
/// whose grays come in as sRGB ones.
#[test]
fn unusable_profiles_leave_gray_images_untagged() {
    let icc = gray_profile(&[461]);
    let make = |r: &[u8]| psd(1, 1, (1, 1), 8, 1, &[], r, &[], &raw(&[&[90]]));
    let plain = raster_image(&make(&[])).unwrap().blob;
    assert!(raster_image(&make(&icc_resource(&icc))).unwrap().blob.bytes != plain.bytes, "the profile is used");
    for (what, bad) in [("cut short", icc[..icc.len() - 1].to_vec()), ("RGB", swapped_rgb_profile()), ("CMYK", black_ink_only_profile())] {
        let blob = raster_image(&make(&icc_resource(&bad))).unwrap().blob;
        assert!(blob.bytes == plain.bytes, "{what}: the image without a profile");
    }
}

/// A profile that is cut short, of another class or color space, without its signature or too large
/// is left out, as are a grayscale file's RGB profile and, in a 32-bit file, one that has its colors
/// in a table alone: the image comes in as it does without a profile.
#[test]
fn unusable_profiles_leave_the_merged_image_untagged() {
    let icc = swapped_rgb_profile();
    let with = |at: usize, v: &[u8]| {
        let mut p = icc.clone();
        p[at..at + v.len()].copy_from_slice(v);
        p
    };
    let sized = |len: usize| {
        let mut p = icc.clone();
        p.resize(len, 0);
        p[..4].copy_from_slice(&(len as u32).to_be_bytes());
        p
    };
    let flat: [&[u8]; 3] = [&[200], &[40], &[90]];
    let rgb = |r: &[u8]| psd(1, 3, (1, 1), 8, 3, &[], r, &[], &raw(&flat));
    let bad = [
        ("cut short", icc[..icc.len() - 1].to_vec()),
        ("header only", icc[..100].to_vec()),
        ("empty", vec![]),
        ("device link", with(12, b"link")),
        ("abstract", with(12, b"abst")),
        ("CMYK", with(16, b"CMYK")),
        ("GRAY", with(16, b"GRAY")),
        ("no signature", with(36, b"none")),
        ("no tags", with(128, &[0; 4])),
        ("10 MiB", sized(10 << 20)),
        ("over 16 MiB", sized((16 << 20) + 1)),
    ];
    let plain = raster_image(&rgb(&[])).unwrap().blob;
    for (what, p) in bad {
        let blob = raster_image(&rgb(&icc_resource(&p))).unwrap_or_else(|e| panic!("{what}: {e}")).blob;
        assert!(blob.bytes == plain.bytes, "{what}: the image without a profile");
    }
    let half = 0.5f32.to_be_bytes();
    for (what, icc, make) in [
        ("grayscale", icc, &(|r: &[u8]| psd(1, 1, (1, 1), 8, 1, &[], r, &[], &raw(&[&[90]]))) as &dyn Fn(&[u8]) -> Vec<u8>),
        ("32 bits", one_way_rgb_profile(), &|r: &[u8]| psd(1, 3, (1, 1), 32, 3, &[], r, &[], &raw(&[&half, &half, &half]))),
    ] {
        let [tagged, plain] = [icc_resource(&icc), vec![]].map(|r| raster_image(&make(&r)).unwrap().blob);
        assert!(tagged.bytes == plain.bytes, "{what}: the image without a profile");
    }
}

#[test]
fn a_cmyk_file_with_tagged_transparency_is_not_read_as_opaque_inks() {
    let planes: [&[u8]; 5] = [&[255], &[255], &[255], &[255], &[128]];
    let file = |layers: &[u8]| psd(1, 5, (1, 1), 8, 4, &[], &[], layers, &raw(&planes));
    let read = |f: &[u8]| super::psdread::decode_cmyk(&PsdSource::from(f), 1 << 30).unwrap();
    assert!(read(&file(&tagged_layers(1, &[(b"8BIM", b"Mt32", &[])], false))).is_none());
    // The fifth channel of a file without the tag is a saved selection.
    assert!(read(&file(&tagged_layers(1, &[], false))).is_some());
}

/// The merged image of a CMYK file with transparency converts its inks through the CMYK profile the
/// file embeds, and through the active color settings with a damaged one or none.
#[test]
fn cmyk_with_transparency_converts_through_the_embedded_profile() {
    let icc = black_ink_only_profile();
    // All cyan, then black ink at 128 of 255 (L 49.8, sRGB gray 118), then nothing.
    let planes: [&[u8]; 5] = [&[0, 255, 255], &[255; 3], &[255; 3], &[255, 127, 255], &[255, 255, 0]];
    let make = |r: &[u8]| psd(1, 5, (3, 1), 8, 4, &[], r, &layer_count(-1, false), &raw(&planes));
    let read = |r: &[u8]| tagged_png(&raster_image(&make(r)).unwrap().blob);
    let (stored, px) = read(&icc_resource(&icc));
    assert_eq!(stored, None, "the pixels are sRGB");
    let [cyan, gray, clear] = [0, 1, 2].map(|x| px.get_pixel(x, 0).0);
    assert!(near(cyan, [255; 4], 1), "the profile's cyan prints nothing: {cyan:?}");
    assert!(near(gray, [118, 118, 118, 255], 2), "{gray:?}");
    assert_eq!(clear[3], 0);
    let (_, active) = read(&[]);
    assert!(active.get_pixel(0, 0).0[0] < 128, "cyan in the active settings: {:?}", active.get_pixel(0, 0));
    let mut broken = icc.clone();
    broken[36] = b'x';
    for (what, bad) in [("no signature", broken), ("cut short", icc[..icc.len() - 1].to_vec()), ("RGB", swapped_rgb_profile())] {
        assert!(read(&icc_resource(&bad)).1 == active, "{what}: the active settings");
    }
}

/// A sound CMYK profile under the size limit whose two tags share a table of 41⁴ colors, which
/// together hold more values than the color engine takes.
fn large_table_ink_profile() -> Vec<u8> {
    let mut lut = lookup_table(4, 3, vec![128; 48]);
    // The table's points along each ink, and its colors after the four 256-byte input ramps.
    lut[10] = 41;
    lut.splice(48 + 1024..48 + 1024 + 48, vec![128; 41usize.pow(4) * 3]);
    lut.resize(lut.len().next_multiple_of(4), 0);
    let icc = table_profile(b"prtrCMYKLab ", &[([b"A2B0", b"A2B1"], lut)]);
    assert!(icc.len() < 10 << 20);
    icc
}

/// The CMYK profile a file embeds is read once: the conversion of its inks holds the profile that the
/// warnings and the images are made from.
#[test]
fn the_embedded_cmyk_profile_is_read_once() {
    let planes: [&[u8]; 4] = [&[0], &[255], &[255], &[255]];
    let bytes = psd(1, 4, (1, 1), 8, 4, &[], &icc_resource(&black_ink_only_profile()), &[], &raw(&planes));
    let file = PsdSource::from(&bytes);
    let h = file.header().unwrap();
    let convert = psdread::ink_converter(h);
    let cyan = convert([1.0, 0.0, 0.0, 0.0]);
    assert_eq!(cyan.map(|v| v > 0.99), [true; 3], "the profile's cyan prints nothing: {cyan:?}");
    let profile = psdread::cmyk_profile(h).unwrap().unwrap().read.profile.unwrap();
    let held = std::sync::Arc::strong_count(&profile);
    drop(convert);
    assert_eq!(std::sync::Arc::strong_count(&profile), held - 1);
}

/// A CMYK profile that nothing converts into can't show the inks of a merged image that comes in as
/// RGB, and the image says so. A readable profile with trailing padding also gives a note on
/// conversion. An image that keeps its inks carries either profile with no note. Even under Convert
/// to Working Space, the reader keeps a well-formed profile that exceeds the color engine's size
/// limit and warns about it.
/// A damaged profile is left out with a note, also one whose only fault is a tag listed twice.
#[test]
fn a_cmyk_profile_that_cannot_convert_the_inks_is_noted() {
    use vectorcraft_color::cms::{Cms, ColorSettings, Policy, with_active};

    let planes: [&[u8]; 5] = [&[0], &[255], &[255], &[255], &[128]];
    let make = |icc: &[u8]| psd(1, 5, (1, 1), 8, 4, &[], &icc_resource(icc), &layer_count(-1, false), &raw(&planes));
    assert_eq!(raster_image(&make(&one_way_ink_profile())).unwrap().note.as_deref(), Some(psdread::UNUSABLE_INK_PROFILE));
    assert_eq!(raster_image(&make(&black_ink_only_profile())).unwrap().note, None);
    let opaque = |icc: &[u8]| psd(1, 4, (1, 1), 8, 4, &[], &icc_resource(icc), &[], &raw(&planes[..4]));
    let img = raster_image(&opaque(&one_way_ink_profile())).unwrap();
    assert_eq!((img.blob.is_cmyk(), img.blob.icc_of_cmyk_image().is_some(), img.note), (true, true, None));
    let mut padded = black_ink_only_profile();
    padded.extend_from_slice(&[0; 4]);
    let img = raster_image(&opaque(&padded)).unwrap();
    assert!(img.blob.is_cmyk());
    assert_eq!(img.blob.icc_of_cmyk_image().as_deref(), Some(padded.as_slice()));
    assert_eq!(img.note, None);
    assert_eq!(raster_image(&make(&padded)).unwrap().note.as_deref(), Some(psdread::DAMAGED_INK_PROFILE));
    let large = large_ink_profile();
    let settings = ColorSettings { cmyk_policy: Policy::Convert, ..Default::default() };
    let cms = std::sync::Arc::new(Cms::new(&settings).unwrap());
    let img = with_active(cms, || raster_image(&opaque(&large))).unwrap();
    assert!(img.blob.is_cmyk());
    assert!(img.blob.icc_of_cmyk_image().as_deref() == Some(large.as_slice()), "the image keeps its profile");
    let why = "invalid ICC profile: it takes 10 MB or more";
    let want = format!("the profile the file embeds can't be used for its CMYK colors ({why}), so they show as those of a file without one");
    assert_eq!(img.note.as_deref(), Some(want.as_str()));
    let tables = large_table_ink_profile();
    let img = raster_image(&opaque(&tables)).unwrap();
    assert!(img.blob.icc_of_cmyk_image().as_deref() == Some(tables.as_slice()), "the image keeps a sound profile");
    let note = img.note.expect("a note");
    assert!(note.contains("its lookup tables are too large"), "{note}");
    let plain = raster_image(&psd(1, 4, (1, 1), 8, 4, &[], &[], &[], &raw(&planes[..4]))).unwrap();
    let mut large_and_repeated = large;
    large_and_repeated[144..148].copy_from_slice(b"A2B0");
    let not = "it is damaged or isn't a profile of CMYK colors";
    let twice = "its tag table lists the `A2B0` tag more than once";
    for (icc, why) in [(b"\0\0\0\0not a profile".to_vec(), not), (repeated_tag_ink_profile(), twice), (large_and_repeated, twice)] {
        let bad = opaque(&icc);
        let native = psdread::decode_cmyk(&PsdSource::from(&bad), 1 << 30).unwrap().unwrap();
        let img = raster_image(&bad).unwrap();
        assert_eq!((img.blob.is_cmyk(), img.blob.icc_of_cmyk_image().is_some()), (true, false));
        assert!(img.blob.bytes == plain.blob.bytes, "the image without a profile");
        assert_eq!(img.note, native.note);
        let note = img.note.expect("a note");
        assert!(note.starts_with("the profile the file embeds can't be used for its CMYK colors") && note.contains(why), "{note}");
    }
}

/// A profile whose resource block says it is longer than the resources are is a damaged one, and an
/// empty block, or another block cut short, is a file without a profile.
#[test]
fn a_cut_short_profile_block_is_noted() {
    let note = |r: &[u8]| raster_image(&psd(1, 3, (1, 1), 8, 3, &[], r, &[], &raw(&[&[200], &[40], &[90]]))).unwrap().note;
    let whole = icc_resource(&swapped_rgb_profile());
    let said = note(&whole[..whole.len() - 40]).expect("a note");
    assert!(said.contains("it is damaged or isn't a profile of RGB colors"), "{said}");
    let other = resource(1005, b"", &[0; 16]);
    for (what, r) in [("whole", whole), ("empty", icc_resource(&[])), ("another block", other[..other.len() - 4].to_vec())] {
        assert_eq!(note(&r), None, "{what}");
    }
}
