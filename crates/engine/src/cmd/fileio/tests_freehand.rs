//! FreeHand documents opened through `document.open`: pages, layers, paths and paints.

use super::*;
use serde_json::json;

#[test]
fn a_freehand_drawing_in_a_macbinary_file_opens_by_any_name() {
    let file = vectorcraft_freehand::synth::macbinary(b"Drawing", &vectorcraft_freehand::synth::demo_at(11));
    for name in ["drawing.fh11", "renamed.bin"] {
        let mut s = Session::new();
        let opened = open_bytes(&mut s, name, &file, None).unwrap();
        assert_eq!(opened["format"], "freehand", "{name}");
    }
    // The same wrapper around something else is not taken for a drawing.
    let other = vectorcraft_freehand::synth::macbinary(b"FreeHand11 notes", b"plain text");
    assert!(detect("renamed.bin", &other).is_none());
}

#[test]
fn incomplete_freehand_tails_stop_at_the_probe_even_with_a_pict_frame() {
    use std::io::Cursor;
    let frame = [0, 0, 0, 0, 0, 0, 0, 100, 0, 100, 0x11, 1, 0xff];
    let bare = vectorcraft_freehand::synth::with_pict_header(&frame).unwrap();
    let offset = u32::from_be_bytes(bare[8..12].try_into().unwrap()) as usize;
    assert!(vectorcraft_metafile::is_pict(&bare));
    // Include every possible cut in the dictionary, type count and type IDs.
    for cut in 512 + frame.len()..bare.len() {
        let mut input = Cursor::new(&bare);
        let result = read_document_stream("drawing.bin", &mut input, cut - 1);
        assert_eq!(input.position(), cut as u64, "read beyond {cut}, dictionary at {offset}");
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    }
    // The same prefix as a complete file can still be a picture.
    assert_eq!(detect("picture.pct", &bare[..=offset]).unwrap().id, "pict");
    let encoded = vectorcraft_format::base64_encode(&bare);
    assert!(check_document_data("drawing.bin", &encoded, offset).is_err());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn place_and_open_refuse_oversized_freehand_before_handing_bytes_to_the_reader() {
    use std::io::Write;
    let dir = vectorcraft_testkit::TempDir::new("freehand-oversized");
    let path = dir.join("renamed.bin");
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(b"AGD6").unwrap();
    file.set_len(freehand_input_limit() as u64 + 32).unwrap();
    drop(file);
    let name = path.to_str().unwrap();
    let p = json!({"path": name});
    let placed = importer::place_source(&p, "file.place", None).err().unwrap();
    let opened = importer::read_path(name, &p).unwrap_err();
    let scoped = with_read_limit(4, || read_document_file(name)).unwrap_err();
    for error in [placed, opened] {
        assert!(error.to_string().ends_with("the FreeHand file is larger than can be read"), "{error}");
    }
    assert_eq!(scoped.to_string(), READ_TOO_LARGE);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_freehand_drawing_read_whole_has_no_limit_where_the_free_memory_is_known() {
    let drawing = vectorcraft_freehand::synth::demo_at(11);
    let dir = vectorcraft_testkit::TempDir::new("freehand-whole");
    let path = dir.join("renamed.bin");
    std::fs::write(&path, &drawing).unwrap();
    let name = path.to_str().unwrap();
    let p = json!({"path": name});
    vectorcraft_doc::source::with_free(Some(8 << 30), None, || {
        let limit = freehand_input_limit();
        assert_eq!(limit, usize::MAX);
        assert_eq!(read_document_stream(name, drawing.as_slice(), limit).unwrap(), drawing);
        assert!(check_document_data(name, &vectorcraft_format::base64_encode(&drawing), limit).is_ok());
        assert_eq!(*importer::place_source(&p, "file.place", None).unwrap().bytes, drawing);
        assert_eq!(importer::read_path(name, &p).unwrap(), drawing);
        let scoped = with_read_limit(4, || read_document_file(name)).unwrap_err();
        assert_eq!(scoped.to_string(), READ_TOO_LARGE);
    });
}

#[test]
fn inline_freehand_checks_decoded_bytes_including_padding_and_whitespace() {
    let encoded = |bytes: &[u8]| vectorcraft_format::base64_encode(bytes).replace('Q', " Q\n");
    let data = encoded(b"AGD6.....more");
    let error = check_document_data("renamed.bin", &data, 8).unwrap_err();
    assert_eq!(error.to_string(), "the FreeHand file is larger than can be read");
    assert!(check_document_data("exact.fh11", &encoded(b"AGD6...."), 8).is_ok());
    assert!(check_document_data("renamed.fh11", &encoded(b"%PDF-1.7 data"), 8).is_ok());
}

/// The state of a drawing opened before the installed fonts were read: its type has the name the
/// file gives the font, and its shapes stand where another font puts them. `measured`: whether the
/// shapes have their bounds, which they do not in a recovered document.
#[test]
fn shapes_in_text_are_on_the_baseline_once_the_font_is_found() {
    use crate::session::each_text_where;
    use vectorcraft_freehand::synth::{ShapeDamage, shapes_in_text_of};

    const MONO: &str = "JetBrainsMono-Regular";
    for measured in [true, false] {
        let (mut doc, _) = freehand::import(&shapes_in_text_of(MONO, 9, false, ShapeDamage::None)).unwrap();
        doc.unresolved_fonts.insert((MONO.into(), "Regular".into()));
        each_text_where(&mut doc.layers[0], &mut |_| true, &mut |text| {
            for run in &mut text.runs {
                (run.style.font_family, run.style.font_style) = (MONO.into(), "Regular".into());
                if let Some(art) = &mut run.inline {
                    art.baseline_shift += 3.0;
                    art.bounds = art.bounds.filter(|_| measured);
                }
            }
        });
        assert!(Session::resolve_fonts_if_read(&mut doc));
        let mut bottoms = Vec::new();
        each_text_where(&mut doc.layers[0], &mut |_| true, &mut |text| {
            assert_eq!(text.runs[0].style.font_family, "JetBrains Mono");
            let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), text);
            bottoms.extend(laid.inlines.iter().map(|art| text.xf.transform_rect_bbox(art.bounds).y1));
        });
        assert!(bottoms.len() == 2 && bottoms.iter().all(|y| (y - 116.0).abs() < 0.01), "{measured}: {bottoms:?}");
    }
}

/// A picture placed with a text can have the name of a missing font of the drawing. Its raise is its own.
#[test]
fn a_picture_in_text_keeps_its_raise_once_the_font_is_found() {
    use crate::session::each_text_where;
    use vectorcraft_freehand::synth::{ShapeDamage, shapes_in_text_of};

    const MONO: &str = "JetBrainsMono-Regular";
    let (mut doc, _) = freehand::import(&shapes_in_text_of(MONO, 9, false, ShapeDamage::None)).unwrap();
    doc.unresolved_fonts.insert((MONO.into(), "Regular".into()));
    // The art of the drawing's only shape stands in for the picture.
    doc.symbols[0].name = "Picture".into();
    each_text_where(&mut doc.layers[0], &mut |_| true, &mut |text| {
        for run in &mut text.runs {
            (run.style.font_family, run.style.font_style) = (MONO.into(), "Regular".into());
            if let Some(art) = &mut run.inline {
                (art.symbol, art.baseline_shift) = ("Picture".into(), 42.0);
            }
        }
    });
    assert!(Session::resolve_fonts_if_read(&mut doc));
    let mut raises = Vec::new();
    each_text_where(&mut doc.layers[0], &mut |_| true, &mut |text| {
        assert_eq!(text.runs[0].style.font_family, "JetBrains Mono");
        raises.extend(text.runs.iter().filter_map(|run| run.inline.as_ref()).map(|art| art.baseline_shift));
    });
    assert_eq!(raises, [42.0; 2]);
}
