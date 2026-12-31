//! Programs that are read from disk in order as they run, against the same programs in memory.

use craft_geom::{Affine, Rect};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::source::{OpenFile, SPARE_MEMORY, Source, SourceError, with_free};
use vectorcraft_doc::{Document, NodeKind};
use vectorcraft_testkit::TempDir;
use vectorcraft_testkit::type1::{OWN, font};

use super::data::with_data_limit;
use super::graphics::{GState, Out};
use super::interp::Interp;
use super::lex::Lexer;
use super::tests::{eps, fill, objects};
use super::tests_images::{fax_data, picture};
use super::{Dsc, Imported, NOT_POSTSCRIPT, NameEncoding, Program, import_file, import_names, run_within};
use crate::file::{EpsFile, ReadError};
use crate::ps::{ascii85, deflate};
use crate::{BEGIN_DATA, Raster};

/// `bytes` in a file on disk.
fn on_disk(bytes: &[u8]) -> (TempDir, OpenFile) {
    let dir = TempDir::new("eps-parts");
    let path = dir.join("art.eps");
    std::fs::write(&path, bytes).unwrap();
    let file = OpenFile::open(&path).unwrap();
    (dir, file)
}

/// What the program of `file` draws when `step` bytes of it are read at a time.
fn drawn_by(file: &OpenFile, step: usize) -> (Result<(), String>, Document, Vec<String>) {
    let eps = EpsFile::open(Source::File(file)).unwrap();
    let dsc = Dsc::read(&eps.program().unwrap());
    let mut parts = eps.parts();
    parts.step = step;
    drawn(Program::Parts(parts), &dsc)
}

/// What `program`, whose header is `dsc`, draws.
fn drawn(program: Program<'_>, dsc: &Dsc) -> (Result<(), String>, Document, Vec<String>) {
    let page = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, 100.0]);
    let ran = run_within(program, dsc, page, Rect::new(0.0, 0.0, 100.0, 100.0), super::interp::STACK_ROOM);
    assert!(ran.unread.is_none());
    let result = ran.result.clone();
    let Imported { document, warnings, .. } = *ran.finish();
    (result, document, warnings)
}

/// Each way a program reads itself: objects, strings and procedures, its lines and its hexadecimal,
/// binary and filtered data, data it skips, and an encrypted font. A step can end in any of them.
fn reads_of_every_kind() -> Vec<u8> {
    let pixels = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]].concat();
    let image = "<< /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [2 0 0 2 0 0] /DataSource";
    let mut body = b"/box { 1 index 1 index 4 4 rectfill pop pop } bind def % a comment\n10 10 box 16#1e 2.5e1 box\n\
        /line 80 string def currentfile line readline\r\n40 40 box\r\npop cvx exec\n\
        /three 3 string def currentfile three readhexstring\n0a 1b\r\n2c\npop 0 get 50 box\n\
        currentfile three readstring\n%){pop 0 get 60 box\n\
        currentfile 11 string readstring\n/abc(<<[{%~pop pop\n\
        currentfile 0 (END) /SubFileDecode filter flushfile\nany ( thing } here END\n"
        .to_vec();
    body.extend(
        format!(
            "gsave 20 20 translate 20 20 scale /DeviceRGB setcolorspace\n{image} currentfile /ASCII85Decode filter /FlateDecode filter >> image\n"
        )
        .bytes(),
    );
    body.extend(ascii85(&deflate(&pixels)).bytes());
    body.extend(format!("\n{image} currentfile /ASCIIHexDecode filter >> image\n").bytes());
    body.extend(pixels.iter().flat_map(|b| format!("{b:02x}\n").into_bytes()));
    body.extend(b">\ngrestore\n");
    for hex in [true, false] {
        body.extend(font(OWN, hex));
    }
    body.extend(b"/TestOne findfont 20 scalefont setfont 10 70 moveto (AB) show\n70 70 box\nshowpage\n%%EOF\n");
    [b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n".as_slice(), &body].concat()
}

#[test]
fn a_program_read_in_steps_draws_what_it_draws_from_memory() {
    let program = reads_of_every_kind();
    let expected = drawn(Program::Held(&program), &Dsc::read(&program));
    assert_eq!(expected.0, Ok(()), "the program runs to its end");
    let (_dir, file) = on_disk(&program);
    for step in [1, 2, 7, 64, 1000, program.len() + 1] {
        assert_eq!(drawn_by(&file, step), expected, "{step} bytes at a time");
    }
}

#[test]
fn an_error_in_a_program_read_in_steps_is_the_one_from_memory() {
    for body in
        ["10 10 5 5 rectfill (never closed", "10 10 5 5 rectfill { 1 2", "10 10 5 5 rectfill frobnicate", "currentfile 9999 string readstring pop"]
    {
        let program = eps(body);
        let expected = drawn(Program::Held(&program), &Dsc::read(&program));
        let (_dir, file) = on_disk(&program);
        for step in [1, 7, 1000] {
            assert_eq!(drawn_by(&file, step), expected, "{body}, {step} bytes at a time");
        }
    }
}

/// The document, warnings and preview flag of `file` from disk are those of `bytes` from memory.
fn agrees(bytes: &[u8], editing_data: bool) -> Result<bool, String> {
    let (_dir, file) = on_disk(bytes);
    let source = Source::File(&file);
    let disk = EpsFile::open(source).and_then(|file| import_file(&file, editing_data, false, NameEncoding::default(), false));
    let memory = import_names(bytes, editing_data, false, NameEncoding::default());
    assert!(!file.is_held_whole());
    match (disk, memory) {
        (Ok(disk), Ok(memory)) => {
            assert_eq!(serde_json::to_value(&disk.document).unwrap(), serde_json::to_value(&memory.document).unwrap());
            assert_eq!((&disk.warnings, disk.preview), (&memory.warnings, memory.preview));
            Ok(disk.preview)
        }
        (disk, memory) => {
            let disk = disk.map(|_| ()).map_err(|e| e.to_string());
            assert_eq!(disk, memory.map(|_| ()));
            disk.map(|()| false)
        }
    }
}

#[test]
fn a_file_on_disk_imports_as_it_does_from_memory() {
    let art = eps("0 0 10 10 rectfill");
    let broken = eps("0 0 10 10 rectfill frobnicate");
    let tiff = crate::tiff::encode(&Raster { width: 4, height: 4, rgba: [0, 128, 0, 255].repeat(16) }, false, false).unwrap();
    assert_eq!(agrees(&art, true), Ok(false));
    assert_eq!(agrees(&crate::dos_eps(&art, &tiff).unwrap(), true), Ok(false), "the preview isn't shown when the program can be");
    assert_eq!(agrees(&crate::dos_eps(&broken, &tiff).unwrap(), true), Ok(true));
    let bitmap =
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n%%BeginPreview: 8 2 1 2\n% f0\n% 0f\n%%EndPreview\nfrobnicate\n";
    assert_eq!(agrees(bitmap.as_bytes(), true), Ok(true), "the bitmap in the program's comments");
    assert!(agrees(b"%PDF-1.4", true).unwrap_err().contains(NOT_POSTSCRIPT));
    assert!(agrees(&eps("frobnicate"), true).unwrap_err().contains("frobnicate"));
}

/// A file with layers in the legacy format gives them, or its page when the editing data isn't read.
#[test]
fn the_layers_of_a_file_on_disk_are_read_only_when_asked_for() {
    let layers = "%AI5_BeginLayer\n1 1 1 1 0 0 0 79 128 255 Lb\n(Sketch) Ln\n0 0 m 10 0 L 10 10 L f\nLB\n%AI5_EndLayer--\n";
    let program =
        eps(&format!("0 0 10 10 rectfill\n/m{{pop pop}}def/L{{pop pop}}def/f{{}}def/Lb{{10{{pop}}repeat}}def/Ln{{pop}}def/LB{{}}def\n{layers}"));
    for editing_data in [true, false] {
        assert_eq!(agrees(&program, editing_data), Ok(false), "editing data: {editing_data}");
        let read = import_names(&program, editing_data, false, NameEncoding::default()).unwrap();
        assert_eq!(read.document.layers.iter().any(|layer| layer.name.as_deref() == Some("Sketch")), editing_data);
    }
}

#[test]
fn a_file_on_disk_needs_room_to_hold_its_editing_copy() {
    let line = "% padding\n";
    let padding = line.repeat((craft_eps::MAX_EXTENDED_HEADER + craft_eps::MAX_TRAILER) / line.len() + 1);
    let read = |marker: &str| {
        let bytes = eps(&format!("0 0 10 10 rectfill\n{padding}{marker}"));
        let (_dir, file) = on_disk(&bytes);
        let eps = EpsFile::open(Source::File(&file)).unwrap();
        with_free(Some(SPARE_MEMORY), None, || import_file(&eps, true, false, NameEncoding::default(), false))
    };
    let err = read("%AI5_BeginLayer\n%AI5_EndLayer--").err().unwrap();
    assert!(matches!(&err, ReadError::Source(SourceError::Memory)));
    assert_eq!(err.to_string(), SourceError::Memory.to_string());
    assert_eq!(objects(&read("").unwrap().document).len(), 1);
}

/// A file cut short while its program is read gives an error, not the art before the cut.
#[test]
fn a_file_cut_short_imports_nothing() {
    let program = eps(&format!("0 0 10 10 rectfill\n%{}\n20 20 10 10 rectfill", "x".repeat(9 << 20)));
    let (dir, file) = on_disk(&program);
    std::fs::File::options().write(true).open(dir.join("art.eps")).unwrap().set_len(6 << 20).unwrap();
    let eps = EpsFile::open(Source::File(&file)).unwrap();
    // Without the editing data the program is read only as it runs.
    let parts = eps.parts();
    let ran = run_within(Program::Parts(parts), &Dsc::read(&program), Affine::IDENTITY, Rect::new(0.0, 0.0, 100.0, 100.0), super::interp::STACK_ROOM);
    assert!(matches!(ran.unread, Some(SourceError::Changed)), "{:?}", ran.unread);
    let read = import_file(&eps, true, false, NameEncoding::default(), false);
    assert!(matches!(read, Err(ReadError::Source(SourceError::Changed))), "{:?}", read.map(|r| r.warnings));
}

/// An image in the program reads its data to where it ends or is damaged, whatever a step ends in, and
/// leaves the rest of the program on disk.
#[test]
fn an_image_does_not_hold_what_follows_its_data() {
    let rest = b"0 pop\n".repeat(20_000);
    let fax = |params: &str| format!("30 20 scale 70 7 false [70 0 0 -7 0 7] currentfile << {params} >> /CCITTFaxDecode filter imagemask\n");
    let flate = "30 20 scale 64 64 8 [64 0 0 64 0 0] currentfile /FlateDecode filter image\n";
    let data = |k, eol| fax_data(&picture(), k, eol, false);
    let mut damaged = deflate(&[9; 64 * 64]);
    damaged[2] = 0xFF;
    let cases = [
        (fax("/K -1 /Columns 70"), data(-1, false)),
        (fax("/K -1 /Columns 70 /Rows 7 /EndOfBlock false"), data(-1, false)),
        (fax("/Columns 70 /EndOfLine true"), data(0, true)),
        (fax("/K 2 /Columns 70 /EndOfLine true"), data(2, true)),
        (flate.to_string(), deflate(&[9; 64 * 64])),
        (flate.to_string(), damaged),
        (flate.replace("Flate", "ASCIIHex"), b"0a zz>".to_vec()),
        (flate.replace("Flate", "ASCII85"), b"{{{{{~>".to_vec()),
        (flate.replace("Flate", "DCT"), vec![0xFF, 0xD8, 0, 0xFF, 0xD9]),
    ];
    for (operators, data) in cases {
        let head = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n5 5 9 9 rectfill\n";
        let program = [head.as_slice(), operators.as_bytes(), &data, b"\nquit\n", &rest].concat();
        let (_dir, file) = on_disk(&program);
        let expected = drawn(Program::Held(&program), &Dsc::read(&program));
        for step in [1, 50, 300] {
            assert_eq!(drawn_by(&file, step), expected, "{operators}{step} bytes at a time");
            let mut parts = EpsFile::open(Source::File(&file)).unwrap().parts();
            parts.step = step;
            let page = Out::new(Document::new(100.0, 100.0), Affine::IDENTITY, Rect::new(0.0, 0.0, 100.0, 100.0));
            let mut it = Interp::over(Lexer::in_parts(parts), GState::default(), page);
            assert_eq!(it.run().is_ok(), expected.0.is_ok(), "{operators}");
            let on_disk = it.lex.left() - it.lex.rest().len();
            assert!(on_disk > rest.len() / 2, "{operators}{on_disk} bytes are left on disk");
            it.release();
        }
    }
}

/// Runs an inline image followed by a blue square, from memory and in steps smaller than its data.
fn inline_image(operators: &str, data: &[u8], limit: usize, size: Option<(u32, u32)>, warning: &str) {
    let head = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n";
    let after = b"\n0 0 1 setrgbcolor 10 10 80 80 rectfill\nshowpage\n%%EOF\n";
    let program = [head.as_slice(), operators.as_bytes(), b"\n", data, after].concat();
    let (_dir, file) = on_disk(&program);
    with_data_limit(limit, || {
        let expected = drawn(Program::Held(&program), &Dsc::read(&program));
        assert_eq!(expected.0, Ok(()));
        assert!(expected.2.iter().any(|w| w.contains(warning)), "{:?}", expected.2);
        let art = objects(&expected.1);
        assert_eq!(art.len(), 1 + usize::from(size.is_some()));
        let image = art.iter().find_map(|n| match &n.kind {
            NodeKind::Image(im) => Some((im.width, im.height)),
            _ => None,
        });
        assert_eq!(image, size);
        assert_eq!(fill(art.last().unwrap()), Some(&Paint::solid(Color::rgb(0.0, 0.0, 1.0))));
        for step in [64, 257] {
            assert!(data.len() > 2 * step);
            assert_eq!(drawn_by(&file, step), expected, "{step} bytes at a time");
        }
    });
}

#[test]
fn a_reduced_image_reads_its_inline_flate_data_in_steps() {
    let mut samples = vec![0; 1125 * 8000];
    samples[1125 * 4000..].fill(255);
    let data = deflate(&samples);
    inline_image(
        "9000 8000 true [100 0 0 -100 0 100] currentfile /FlateDecode filter imagemask",
        &data,
        1125 * 4000,
        Some((4500, 4000)),
        "lower resolution",
    );
}

#[test]
fn an_image_skips_its_unfiltered_inline_data_in_steps() {
    let plane = "/ImageType 1 /Width 32 /Height 16 /BitsPerComponent 8 /ImageMatrix [32 0 0 16 0 0] /Decode [0 1]";
    let image = format!(
        "/DeviceGray setcolorspace << /ImageType 3 /InterleaveType 1 \
         /DataDict << {plane} /DataSource currentfile >> /MaskDict << {plane} >> >> image"
    );
    inline_image(&image, &[255; 2 * 32 * 16], 32 * 16, None, "too large to read");
}

/// Skipping an image with a filter that cannot be measured leaves the rest of the program on disk.
#[test]
fn an_image_with_an_unmeasurable_filter_leaves_the_program_on_disk() {
    let rest = b"0 pop\n".repeat(20_000);
    let head = b"%!PS\n16384 16384 false [16384 0 0 -16384 0 16384]\n\
        currentfile << /Columns 65535 /Rows 1000000 /EndOfBlock false >> /CCITTFaxDecode filter imagemask\nquit\n";
    let program = [head.as_slice(), &rest].concat();
    let (_dir, file) = on_disk(&program);
    let mut parts = EpsFile::open(Source::File(&file)).unwrap().parts();
    parts.step = 256;
    let page = Out::new(Document::new(100.0, 100.0), Affine::IDENTITY, Rect::new(0.0, 0.0, 100.0, 100.0));
    let mut it = Interp::over(Lexer::in_parts(parts), GState::default(), page);
    assert!(it.run().is_ok());
    let on_disk = it.lex.left() - it.lex.rest().len();
    assert!(on_disk > rest.len() / 2, "{on_disk} bytes are left on disk");
    it.release();
}

/// The document section of our files is comments to the program, whatever a step ends in.
#[test]
fn a_program_goes_past_the_data_it_carries() {
    let mut program = format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n5 5 9 9 rectfill\n{BEGIN_DATA}other\n");
    crate::ps::push_ascii85_comments(&mut program, &[7; 500]);
    program.push_str("%VectorCraft_EndData\n30 30 9 9 rectfill\nshowpage\n%%EOF\n");
    let expected = drawn(Program::Held(program.as_bytes()), &Dsc::read(program.as_bytes()));
    let (_dir, file) = on_disk(program.as_bytes());
    assert_eq!(drawn_by(&file, 5), expected);
}
