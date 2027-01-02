//! EPS as other apps write it: for each common generator, a short hand-written program with the
//! constructs its files typically use (its prolog's kind of procedures, how it sets colour, fills
//! with gradients and patterns, places images and sets type), each read as vectors without a
//! fallback to the preview. No generator's files or prologs are copied: these reproduce the
//! PostScript constructs only.

use craft_geom::{FillRule, Point, Rect};
use vectorcraft_color::{Color, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::{ColorMode, Document, Node, NodeKind};

use super::tests::{all, bounds, fill, near, objects, read, stroke};
use crate::import::{Imported, import};
use crate::ps::{ascii85, deflate};

/// An EPS file of a 200 × 150 pt page made by `creator`.
fn file(creator: &str, program: &str) -> Vec<u8> {
    format!("%!PS-Adobe-3.0 EPSF-3.0\n%%Creator: {creator}\n%%BoundingBox: 0 0 200 150\n%%LanguageLevel: 3\n%%EndComments\n{program}\n%%EOF\n")
        .into_bytes()
}

/// `r` came in as vectors, without a warning of an error or of art left out.
fn clean(r: &Imported) {
    assert!(!r.preview, "{:?}", r.warnings);
    let bad = ["error", "couldn't", "left out", "mid-grey", "middle colour", "unknown"];
    assert!(r.warnings.iter().all(|w| !bad.iter().any(|b| w.contains(b))), "{:?}", r.warnings);
}

fn open(creator: &str, program: &str) -> Imported {
    let r = import(&file(creator, program)).unwrap();
    clean(&r);
    r
}

/// The objects of `kind` (`Node::kind_label`), down through groups.
fn of_kind(d: &Document, kind: &str) -> Vec<std::sync::Arc<Node>> {
    all(d).into_iter().filter(|n| n.kind_label() == kind).collect()
}

/// ASCII85 of Flate-compressed `data`, as inline data after an operator.
fn a85_flate(data: &[u8]) -> String {
    ascii85(&deflate(data))
}

/// Pixel `(x, y)` (straight RGBA) of the first image in `d`.
pub(super) fn pixel(d: &Document, x: u32, y: u32) -> [u8; 4] {
    let im = all(d)
        .into_iter()
        .find_map(|n| match &n.kind {
            NodeKind::Image(im) => Some(im.key.clone()),
            _ => None,
        })
        .unwrap();
    let img = craft_image_codecs::decode(&d.images[&im].bytes)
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
    img.get_pixel(x, y).0
}

/// A Coons or tensor patch (type 7: sixteen points) in the packed form of a mesh shading with
/// 8-bit flags, 32-bit coordinates over `[0 200 0 150]` and 16-bit colour components.
fn patch(points: &[(f64, f64)], colors: &[[f64; 3]]) -> Vec<u8> {
    let mut v = vec![0u8];
    for (x, y) in points {
        v.extend(((x / 200.0 * f64::from(u32::MAX)).round() as u32).to_be_bytes());
        v.extend(((y / 150.0 * f64::from(u32::MAX)).round() as u32).to_be_bytes());
    }
    for c in colors {
        for k in c {
            v.extend(((k * 65535.0).round() as u16).to_be_bytes());
        }
    }
    v
}

/// The twelve boundary points of the square patch `(x0, y0)`–`(x1, y1)` in shading order (up its
/// left side, along its top, down its right side, back along its bottom).
fn square(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<(f64, f64)> {
    let (dx, dy) = ((x1 - x0) / 3.0, (y1 - y0) / 3.0);
    vec![
        (x0, y0),
        (x0, y0 + dy),
        (x0, y0 + 2.0 * dy),
        (x0, y1),
        (x0 + dx, y1),
        (x0 + 2.0 * dx, y1),
        (x1, y1),
        (x1, y0 + 2.0 * dy),
        (x1, y0 + dy),
        (x1, y0),
        (x0 + 2.0 * dx, y0),
        (x0 + dx, y0),
    ]
}

/// cairo (Inkscape's EPS and PostScript export, and other GTK apps): a prolog of PDF-like
/// operator procedures, `rectclip` and `cm`, gradients as `shfill` with stitched functions whose
/// `Encode` a loop builds, tiling patterns, a Type 42 font with text set through `Tm`/`Tf`/`Tj`,
/// images with a 1-bit mask interleaved by row (`ImageType 3`), stencil masks, images flushed with
/// `status`/`flushfile`, and mesh gradients from a reusable stream. The Type 42 font has no
/// outlines, so it names a font that every build carries.
#[test]
fn cairo_files_read_as_vectors() {
    // Mask rows (1: paint, `Decode [1 0]`) before each image row.
    let image = a85_flate(&[0b1000_0000, 255, 0, 0, 0, 255, 0, 0b0100_0000, 0, 0, 255, 255, 255, 255]);
    let mut points = square(150.0, 10.0, 190.0, 50.0);
    points.extend([(160.0, 20.0), (160.0, 40.0), (180.0, 40.0), (180.0, 20.0)]);
    let mesh = a85_flate(&patch(&points, &[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 1.0, 0.0]]));
    let program = format!(
        r##"%%BeginProlog
50 dict begin
/q {{ gsave }} bind def /Q {{ grestore }} bind def
/cm {{ 6 array astore concat }} bind def
/w {{ setlinewidth }} bind def /J {{ setlinecap }} bind def /j {{ setlinejoin }} bind def
/M {{ setmiterlimit }} bind def /d {{ setdash }} bind def
/m {{ moveto }} bind def /l {{ lineto }} bind def /c {{ curveto }} bind def /h {{ closepath }} bind def
/re {{ 4 2 roll moveto 1 index 0 rlineto 0 exch rlineto neg 0 rlineto closepath }} bind def
/S {{ stroke }} bind def /f {{ fill }} bind def /f* {{ eofill }} bind def /n {{ newpath }} bind def
/W {{ clip }} bind def /W* {{ eoclip }} bind def /BT {{ }} bind def /ET {{ }} bind def
/BDC {{ mark 3 1 roll /BDC pdfmark }} bind def /EMC {{ mark /EMC pdfmark }} bind def
/cairo_store_point {{ /cairo_point_y exch def /cairo_point_x exch def }} def
/Tj {{ show currentpoint cairo_store_point }} bind def
/cairo_selectfont {{ cairo_font_matrix aload pop pop pop 0 0 6 array astore
  cairo_font exch selectfont cairo_point_x cairo_point_y moveto }} bind def
/Tf {{ pop /cairo_font exch def /cairo_font_matrix where {{ pop cairo_selectfont }} if }} bind def
/Tm {{ 2 copy 8 2 roll 6 array astore /cairo_font_matrix exch def cairo_store_point
  /cairo_font where {{ pop cairo_selectfont }} if }} bind def
/g {{ setgray }} bind def /rg {{ setrgbcolor }} bind def /d1 {{ setcachedevice }} bind def
/cairo_flush_ascii85_file {{ cairo_ascii85_file status {{ cairo_ascii85_file flushfile }} if }} def
/cairo_image {{ image cairo_flush_ascii85_file }} def
/cairo_imagemask {{ imagemask cairo_flush_ascii85_file }} def
%%EndProlog
%%BeginSetup
11 dict begin
/FontType 42 def /FontName /SourceSans3-Regular def /PaintType 0 def
/FontMatrix [ 1 0 0 1 0 0 ] def /FontBBox [ 0 0 0 0 ] def
/Encoding 256 array def 0 1 255 {{ Encoding exch /.notdef put }} for
Encoding 72 /H put Encoding 105 /i put
/CharStrings 3 dict dup begin /.notdef 0 def /H 1 def /i 2 def end readonly def
/sfnts [ <00010000000100000000000000> ] def
/f-0-0 currentdict end definefont pop
%%EndSetup
%%Page: 1 1
q 0 0 200 150 rectclip
1 0 0 -1 0 150 cm q
0.8 0.2 0.2 rg 10 10 40 30 re f
0 g 1.5 w 1 J 0 j [ 4 2] 0 d 10 60 m 40 45 60 90 90 60 c S [] 0.0 d
/BDC where {{ pop /Artifact << >> BDC EMC }} if
q 100 10 60 30 re W n
/CairoFunction << /FunctionType 3 /Domain [ 0 1 ] /Functions [
  << /FunctionType 2 /Domain [ 0 1 ] /C0 [ 1 0 0 ] /C1 [ 0 1 0 ] /N 1 >>
  << /FunctionType 2 /Domain [ 0 1 ] /C0 [ 0 1 0 ] /C1 [ 0 0 1 ] /N 1 >> ]
  /Bounds [ 0.5 ] /Encode [ 1 1 2 {{ pop 0 1 }} for ] >> def
<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [ 100 0 160 0 ] /Extend [ true true ] /Function CairoFunction >> shfill
Q
/CairoPattern {{ q 0 0 10 10 rectclip q 0.8 0 0.8 rg 0 0 5 5 re f Q Q }} bind def
<< /PatternType 1 /PaintType 1 /TilingType 1 /XStep 10 /YStep 10 /BBox [0 0 10 10]
   /PaintProc {{ pop CairoPattern }} >> [ 1 0 0 1 0 0 ] makepattern setpattern
10 90 40 40 re f
0 0.2 0.4 rg BT 12 0 0 -12 60 140 Tm /f-0-0 1 Tf (Hi)Tj ET
q [ 20 0 0 -20 110 110 ] concat
/cairo_ascii85_file currentfile /ASCII85Decode filter def
/DeviceRGB setcolorspace
<< /ImageType 3 /InterleaveType 2
  /DataDict << /ImageType 1 /Width 2 /Height 2 /Interpolate false /BitsPerComponent 8
    /Decode [ 0 1 0 1 0 1 ] /DataSource cairo_ascii85_file /FlateDecode filter /ImageMatrix [ 2 0 0 -2 0 2 ] >>
  /MaskDict << /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 1 /Decode [ 1 0 ] /ImageMatrix [ 2 0 0 -2 0 2 ] >>
>> cairo_image
{image}
Q
q 0 0 1 rg [ 20 0 0 -10 150 140 ] concat
/cairo_ascii85_file currentfile /ASCII85Decode filter def
8 1 true [ 8 0 0 -1 0 1 ] cairo_ascii85_file cairo_imagemask
{mask}
Q
q currentfile /ASCII85Decode filter /FlateDecode filter /ReusableStreamDecode filter
{mesh}
/CairoData exch def
<< /ShadingType 7 /ColorSpace /DeviceRGB /DataSource CairoData /BitsPerCoordinate 32
   /BitsPerComponent 16 /BitsPerFlag 8 /Decode [ 0 200 0 150 0 1 0 1 0 1 ] >> shfill
currentdict /CairoData undef
Q
Q Q
showpage
%%Trailer
end"##,
        mask = ascii85(&[0xF0]),
    );
    let r = open("cairo 1.18.4 (https://cairographics.org)", &program);
    let d = &r.document;
    // The tiling pattern is a pattern swatch of its cell.
    assert_eq!(d.patterns.len(), 1);
    let pat = &d.patterns[0];
    assert!(near(pat.tile, Rect::new(0.0, 0.0, 10.0, 10.0)), "{:?}", pat.tile);
    assert!(d.swatch(&pat.name).is_some_and(|s| matches!(s.paint, Paint::Pattern { .. })));
    assert!(all(d).iter().any(|n| matches!(fill(n), Some(Paint::Pattern { .. }))));
    // The stitched gradient, the dashed curve, the type, the masked image, the stencil and the mesh.
    assert!(all(d).iter().any(|n| matches!(fill(n), Some(Paint::Gradient(_)))));
    assert!(all(d).iter().any(|n| stroke(n).is_some_and(|s| s.dash.is_some())));
    assert_eq!(of_kind(d, "Type").len(), 1);
    assert_eq!(of_kind(d, "Image").len(), 2);
    let im = all(d).into_iter().find(|n| matches!(&n.kind, NodeKind::Image(im) if im.width == 2)).unwrap();
    let NodeKind::Image(im) = &im.kind else { panic!() };
    let img = craft_image_codecs::decode(&d.images[&im.key].bytes)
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
    // Painted where the mask is 1, transparent where it is 0.
    assert_eq!([img.get_pixel(0, 0).0, img.get_pixel(1, 0).0], [[255, 0, 0, 255], [0, 255, 0, 0]]);
    assert_eq!([img.get_pixel(0, 1).0, img.get_pixel(1, 1).0], [[0, 0, 255, 0], [255, 255, 255, 255]]);
    let mesh = of_kind(d, "Mesh");
    assert_eq!(mesh.len(), 1);
    // `cm` turned user space y down, as the document is.
    assert!(near(bounds(&mesh[0]), Rect::new(150.0, 10.0, 190.0, 50.0)), "{:?}", bounds(&mesh[0]));
}

/// cairo's Type 3 fonts (fonts it can't embed otherwise): glyph procedures in an array, picked
/// through `CharStrings` by `BuildGlyph`, widths from `d1`: the glyphs are drawn as their
/// outlines, one group per string.
#[test]
fn type3_fonts_draw_their_glyph_procedures() {
    let program = r##"/d1 { setcachedevice } bind def
8 dict begin
/FontType 3 def
/FontMatrix [ 0.001 0 0 0.001 0 0 ] def
/FontBBox [ 0 0 1000 1000 ] def
/Encoding 256 array def 0 1 255 { Encoding exch /.notdef put } for
Encoding 65 /g1 put
/Glyphs [ { } { 600 0 0 0 500 700 d1 0 0 moveto 500 0 lineto 250 700 lineto closepath fill } ] def
/CharStrings 2 dict dup begin /.notdef 0 def /g1 1 def end readonly def
/BuildGlyph { exch dup /Glyphs get exch /CharStrings get 3 -1 roll 2 copy known not { pop /.notdef } if get get exec } bind def
/BuildChar { 1 index /Encoding get exch get 1 index /BuildGlyph get exec } bind def
currentdict end /f-1-0 exch definefont pop
1 0 0 setrgbcolor
/f-1-0 findfont 20 scalefont setfont 10 10 moveto (AA) show
currentpoint 2 copy translate
% `stringwidth` measures them without drawing.
(A) stringwidth pop 12 eq { 0 0 1 setrgbcolor } if 0 0 moveto 3 0 65 2 0 (AA) awidthshow
showpage"##;
    let r = open("cairo", program);
    let d = &r.document;
    let groups = of_kind(d, "Group");
    assert_eq!(groups.len(), 2, "{:?}", all(d).iter().map(|n| n.kind_label()).collect::<Vec<_>>());
    assert_eq!(groups[0].name.as_deref(), Some("AA"));
    let glyphs: Vec<Rect> = groups[0].children().unwrap().iter().map(|n| bounds(n)).collect();
    // 500 × 700 units at 20 pt (0.02 pt a unit) on the baseline 10 pt up the page; the second glyph
    // after the first one's width (600 units).
    assert!(near(glyphs[0], Rect::new(10.0, 126.0, 20.0, 140.0)), "{glyphs:?}");
    assert!(near(glyphs[1], Rect::new(22.0, 126.0, 32.0, 140.0)), "{glyphs:?}");
    assert_eq!(fill(&groups[0].children().unwrap()[0]).and_then(Paint::color), Some(Color::rgb(1.0, 0.0, 0.0)));
    // `awidthshow` spaces them (2 more, 3 more after an "A"), in blue: the width measured right.
    let second: Vec<Rect> = groups[1].children().unwrap().iter().map(|n| bounds(n)).collect();
    assert!((second[1].x0 - second[0].x0 - 17.0).abs() < 1e-6, "{second:?}");
    assert_eq!(fill(&groups[1].children().unwrap()[0]).and_then(Paint::color), Some(Color::rgb(0.0, 0.0, 1.0)));
}

/// matplotlib's PostScript backend: a `mpldict` of short procedures defined with `_d`, Type 3
/// fonts converted from TrueType (`CharStrings` of glyph procedures with `sc`, `BuildGlyph` and
/// `BuildChar`) shown glyph by glyph with `glyphshow`, `clipbox`, marker procedures, and images as
/// `colorimage` reading hexadecimal data with `readhexstring`.
#[test]
fn matplotlib_files_read_as_vectors() {
    let program = r##"%%BeginProlog
/mpldict 11 dict def
mpldict begin
/_d { bind def } bind def
/m { moveto } _d
/l { lineto } _d
/r { rlineto } _d
/c { curveto } _d
/cl { closepath } _d
/ce { closepath eofill } _d
/box { m 1 index 0 r 0 exch r neg 0 r cl } _d
/clipbox { box clip newpath } _d
/sc { setcachedevice } _d
%!PS-Adobe-3.0 Resource-Font
10 dict begin
/FontName /DejaVuSans def
/PaintType 0 def
/FontMatrix [ 0.00048828125 0 0 0.00048828125 0 0 ] def
/FontBBox [ -2090 -948 3673 2524 ] def
/FontType 3 def
/Encoding [ /A /V ] def
/CharStrings 3 dict dup begin
/.notdef 0 def
/A { 1401 0 16 0 1384 1493 sc 16 0 m 700 1493 l 1384 0 l ce } _d
/V { 1401 0 16 0 1384 1493 sc 16 1493 m 700 0 l 1384 1493 l ce } _d
end readonly def
/BuildGlyph { exch begin CharStrings exch 2 copy known not { pop /.notdef } if get exec end } _d
/BuildChar { 1 index /Encoding get exch get 1 index /BuildGlyph get exec } _d
FontName currentdict end definefont pop
end
%%EndProlog
mpldict begin
0 0 translate
0 0 200 150 rectclip
gsave
0 0 m 200 0 l 200 150 l 0 150 l cl
1 setgray fill
grestore
gsave
10 10 180 130 clipbox
0.122 0.467 0.706 setrgbcolor 1.5 setlinewidth 1 setlinejoin 2 setlinecap [] 0 setdash
newpath 10 10 m 50 60 l 90 30 l stroke
/o { gsave newpath translate 3 0 m 0 0 3 0 360 arc cl gsave 1 0 0 setrgbcolor fill grestore stroke grestore } bind def
10 10 o 50 60 o
grestore
0 setgray
gsave 20 100 translate 0 rotate
/DejaVuSans 20.0 selectfont 0 0 m /A glyphshow 13.68 0 m /V glyphshow
grestore
gsave 120 20 translate 40 40 scale
/DataString 6 string def
2 2 8 [ 2 0 0 -2 0 2 ] { currentfile DataString readhexstring pop } bind false 3 colorimage
ff000000ff00
0000ffffffff
grestore
end
showpage"##;
    let r = open("Matplotlib v3.9.0, https://matplotlib.org/", program);
    let d = &r.document;
    // The two glyphs are their outlines (even-odd, as `ce` fills them), at 20 pt.
    let glyphs: Vec<_> = all(d).into_iter().filter(|n| matches!(n.kind, NodeKind::Path { rule: FillRule::EvenOdd, .. })).collect();
    assert_eq!(glyphs.len(), 2);
    let a = bounds(&glyphs[0]);
    assert!(near(a, Rect::new(20.16, 150.0 - 100.0 - 14.58, 33.52, 50.0)), "{a:?}");
    // Each marker is one object, filled and stroked; the image is its four pixels.
    let markers = all(d).into_iter().filter(|n| fill(n).is_some() && stroke(n).is_some()).count();
    assert_eq!(markers, 2);
    assert_eq!([pixel(d, 0, 0), pixel(d, 1, 0), pixel(d, 0, 1)], [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]);
}

/// CorelDRAW: a `wCorel…Dict` procset of `@` procedures defined with `bd`, `ld` and `xd`,
/// `currentscreen` kept and `setscreen` replaced, CMYK colour kept in `$c $m $y $k`, a document
/// in `save`/`restore` blocks, `showpage` redefined, fonts reencoded by copying their dictionary
/// without its `FID`, and type set with `ashow` through `makefont`.
#[test]
fn coreldraw_files_read_as_vectors() {
    let program = r##"%%BeginProlog
%%BeginResource: procset wCorel3Dict 3.0 0
/wCorel3Dict 300 dict def wCorel3Dict begin
/bd{bind def}bind def/ld{load def}bd/xd{exch def}bd/_ null def/rp{{pop}repeat}bd
/@cp/closepath ld/@gs/gsave ld/@gr/grestore ld/@np/newpath ld/Tl/translate ld
/$sv 0 def/@sv{/$sv save def}bd/@rs{$sv restore}bd/spg/showpage ld/showpage{}bd
currentscreen/@dsp xd/$dsp/@dsp def/$dsa xd/$dsf xd/$sdf false def/$SDF false def
/$Scra 0 def/SetScr/setscreen ld/@ss{2 index 0 eq{$dsf 3 1 roll 4 -1 roll pop}if exch $Scra add exch SetScr}bd
/$c 0 def/$m 0 def/$y 0 def/$k 0 def/$t 1 def/$n _ def/$o 0 def/$fil 0 def/$fm 0 def
/$ctm matrix currentmatrix def/$ptm matrix def
/L2? false/languagelevel where{pop languagelevel 2 ge{pop true}if}if def
/@BeginSysCorelDict{systemdict/Corel30Dict known{systemdict/Corel30Dict get exec}if}bd
/@EndSysCorelDict{systemdict/Corel30Dict known{systemdict/Corel30Dict get exec}if}bd
/@sm{/$ctm $ctm currentmatrix def}bd/@rm{$ctm setmatrix}bd
/k{/$k xd/$y xd/$m xd/$c xd/$n _ def}bd
/@k{$c $m $y $k L2?{setcmykcolor}{4 rp 0 setgray}ifelse}bd
/m/moveto ld/L/lineto ld/C/curveto ld/@c/closepath ld
/F{@gs @k $fil 0 eq{fill}{eofill}ifelse @gr @np}bd
/S{@k stroke}bd/@w{setlinewidth}bd
/CorelDrawReencodeVect[16#80/Euro 16#e9/eacute]def
/@reencode{findfont dup length dict begin{1 index/FID ne{def}{pop pop}ifelse}forall
/Encoding Encoding 256 array copy def CorelDrawReencodeVect aload length 2 idiv{Encoding 3 1 roll put}repeat
currentdict end definefont pop}bd
/@F{/$fm xd findfont $fm makefont setfont}bd
end
%%EndResource
%%EndProlog
%%BeginSetup
wCorel3Dict begin
@BeginSysCorelDict
2.6131 setmiterlimit 1.00 setflat
/$fst 128 def
0 45 {dup mul exch dup mul add 1 exch sub} @ss
/_Helvetica/Helvetica @reencode
%%EndSetup
%%Page: 1 1
@sv
@sm
@sv
0 1 1 0 k
10 10 m 90 10 L 90 60 L 10 60 L 10 10 L @c
F
@rs
@sv
1 @w 1 0 0 0 k
10 70 m 50 90 70 90 90 70 C
S
@rs
@sv
0 0 0 1 k @k
/_Helvetica [12 0 0 12 0 0] @F
10 120 m 1 0 (Corel) ashow
@rs
@rs
@EndSysCorelDict
end
showpage
spg"##;
    let r = open("CorelDRAW 2024", program);
    let d = &r.document;
    assert_eq!(d.color_mode, ColorMode::Cmyk);
    let rect = all(d).into_iter().find(|n| fill(n).and_then(Paint::color) == Some(Color::cmyk(0.0, 1.0, 1.0, 0.0))).unwrap();
    assert!(near(bounds(&rect), Rect::new(10.0, 90.0, 90.0, 140.0)), "{:?}", bounds(&rect));
    assert!(all(d).iter().any(|n| stroke(n).is_some_and(|s| s.paint.color() == Some(Color::cmyk(1.0, 0.0, 0.0, 0.0)))));
    let NodeKind::Text(t) = &of_kind(d, "Type")[0].kind else { panic!() };
    assert!(t.plain_text().starts_with("Corel"));
}

/// Affinity Designer (and other PDF-engine exporters): PDF-like procedures, gradients as shading
/// patterns (`makepattern setpattern`) with sampled functions, spot colours (`Separation`) and
/// `DeviceN` inks with tint transforms, and images compressed with Flate and a PNG predictor.
#[test]
fn affinity_files_read_as_vectors() {
    // Two rows of two RGB pixels, PNG-filtered: Sub, then Up.
    let rows = [[1u8, 255, 0, 0, 1, 255, 0], [2, 0, 0, 255, 0, 0, 255]];
    let image = a85_flate(&rows.concat());
    let program = format!(
        r##"%%BeginProlog
/AFDict 40 dict def AFDict begin
/languagelevel where {{ pop languagelevel }} {{ 1 }} ifelse 3 lt {{ (This file needs PostScript Level 3) print quit }} if
/bd {{ bind def }} bind def
/q {{ gsave }} bd /Q {{ grestore }} bd /cm {{ [ 7 1 roll ] concat }} bd
/re {{ 4 2 roll moveto 1 index 0 rlineto 0 exch rlineto neg 0 rlineto closepath }} bd
/f {{ fill }} bd /f* {{ eofill }} bd /W {{ clip }} bd /n {{ newpath }} bd
/rg {{ setrgbcolor }} bd /k {{ setcmykcolor }} bd
end
%%EndProlog
%%BeginSetup
/setpagedevice where {{ pop << /PageSize [ 200 150 ] >> setpagedevice }} if
%%EndSetup
%%Page: 1 1
AFDict begin
q
<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [ 0 0 100 0 ]
  /Function << /FunctionType 0 /Domain [ 0 1 ] /Range [ 0 1 0 1 0 1 ] /Size [ 3 ] /BitsPerSample 8
    /DataSource <ff000000ff000000ff> >> /Extend [ true true ] >> >> matrix makepattern setpattern
10 10 100 40 re f
[ /Separation (PANTONE 185 C) /DeviceCMYK {{ dup 0.91 mul exch 0.76 mul 0 exch 0 4 1 roll }} ] setcolorspace
0.5 setcolor 10 60 40 40 re f
[ /DeviceN [ /Cyan /Magenta ] /DeviceCMYK {{ 0 0 }} ] setcolorspace
0.3 0.7 setcolor 60 60 40 40 re f
q 40 0 0 40 120 60 cm /DeviceRGB setcolorspace
<< /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 8 /Decode [ 0 1 0 1 0 1 ] /ImageMatrix [ 2 0 0 -2 0 2 ]
   /DataSource currentfile /ASCII85Decode filter << /Predictor 15 /Colors 3 /Columns 2 /BitsPerComponent 8 >> /FlateDecode filter >> image
{image}
Q
Q
end
showpage"##
    );
    let r = open("Affinity Designer 2", &program);
    let d = &r.document;
    let Some(Paint::Gradient(g)) = all(d).into_iter().find_map(|n| fill(&n).cloned()) else { panic!("no gradient") };
    // The sampled function's colours, not its middle one: red, green, blue.
    let at = |t: f32| g.gradient.stops.iter().find(|s| (s.offset - t).abs() < 1e-3).map(|s| s.color.to_rgb_uncalibrated());
    assert_eq!([at(0.0), at(0.5), at(1.0)], [Some([1.0, 0.0, 0.0]), Some([0.0, 1.0, 0.0]), Some([0.0, 0.0, 1.0])]);
    assert!(d.swatch("PANTONE 185 C").is_some_and(|s| s.spot));
    assert!(all(d).iter().any(|n| matches!(fill(n), Some(Paint::Solid { swatch: Some(s), .. }) if s == "PANTONE 185 C")));
    assert!(all(d).iter().any(|n| fill(n).and_then(Paint::color) == Some(Color::cmyk(0.3, 0.7, 0.0, 0.0))));
    assert_eq!(
        [pixel(d, 0, 0), pixel(d, 1, 0), pixel(d, 0, 1), pixel(d, 1, 1)],
        [[255, 0, 0, 255], [0, 255, 0, 255], [255, 0, 255, 255], [0, 255, 255, 255]]
    );
}

/// LibreOffice and OpenOffice: a prolog that keeps the operand and dictionary stack depths and a
/// `save` to restore at the end, coordinates negated in its procedures, fonts reencoded to
/// ISO Latin-1 and defined again under one name, and type stretched to a width with
/// `stringwidth`.
#[test]
fn libreoffice_files_read_as_vectors() {
    let program = r##"%%BeginProlog
%%BeginResource: procset SDRes-Prolog 1.0 0
/b4_inc_state save def
/dict_count countdictstack def
/op_count count 1 sub def
userdict begin
0 setgray 0 setlinecap 1 setlinewidth 0 setlinejoin 10 setmiterlimit [] 0 setdash newpath
/languagelevel where {pop languagelevel 1 ne {false setstrokeadjust false setoverprint} if} if
/bdef {bind def} bind def
/c {setrgbcolor} bdef
/l {neg lineto} bdef
/rl {neg rlineto} bdef
/lw {setlinewidth} bdef
/m {neg moveto} bdef
/ct {6 2 roll neg 6 2 roll neg 6 2 roll neg curveto} bdef
/t {neg translate} bdef
/s {scale} bdef
/gs {gsave} bdef
/gr {grestore} bdef
/f {findfont dup length dict begin {1 index /FID ne {def} {pop pop} ifelse} forall /Encoding ISOLatin1Encoding def
currentdict end /NFont exch definefont pop /NFont findfont} bdef
/p {closepath} bdef
/sf {scalefont setfont} bdef
/ef {eofill} bdef
/ps {stroke} bdef
/pum {matrix currentmatrix} bdef
/pom {setmatrix} bdef
/bs {/aString exch def /nXOfs exch def /nWidth exch def currentpoint nXOfs 0 rmoveto pum nWidth aString stringwidth pop div 1 scale aString show pom moveto} bdef
%%EndResource
%%EndProlog
%%BeginSetup
%%EndSetup
%%Page: 1 1
%%BeginPageSetup
%%EndPageSetup
pum
0.1 0.1 s
0 -1500 t
/tm matrix currentmatrix def
gs
tm setmatrix
0.2 0.4 0.8 c 100 100 m 900 100 l 900 600 l 100 600 l 100 100 l p ef
gr
gs
tm setmatrix
10 lw 0 0 0 c 100 800 m 400 700 600 900 900 800 ct ps
gr
gs
tm setmatrix
/Helvetica f 120 sf 0 0 0 c 100 1300 m 800 0 (Office) bs
gr
pom
count op_count sub {pop} repeat countdictstack dict_count sub {end} repeat b4_inc_state restore
%%PageTrailer
%%Trailer
showpage"##;
    let r = open("LibreOffice 24.2", program);
    let d = &r.document;
    let rect = all(d).into_iter().find(|n| fill(n).and_then(Paint::color) == Some(Color::rgb(0.2, 0.4, 0.8))).unwrap();
    assert!(near(bounds(&rect), Rect::new(10.0, 10.0, 90.0, 60.0)), "{:?}", bounds(&rect));
    assert!(all(d).iter().any(|n| stroke(n).is_some_and(|s| (s.width - 1.0).abs() < 1e-9)));
    let NodeKind::Text(t) = &of_kind(d, "Type")[0].kind else { panic!() };
    assert_eq!(t.plain_text(), "Office");
}

/// Ghostscript's `ps2write` and `eps2write`: a procset that captures dictionaries with `//name`
/// (resolved when read, used after their dictionary is gone), probes the interpreter (`gcheck`,
/// `currentglobal`, `/currentdistillerparams where`, an unguarded `pdfmark`), defines resources,
/// and runs page content kept between `stream` and `endstream` through `SubFileDecode`, with
/// `selectfont`, `xshow`, `rectfill`, `execform`, half-tone dictionaries and a triangle mesh.
#[test]
fn ghostscript_files_read_as_vectors() {
    let program = r##"%%BeginProlog
save
countdictstack
mark
newpath
/showpage {} def
/setpagedevice {pop} def
%%EndProlog
%%Page: 1 1
%%BeginProlog
10 dict begin
/this currentdict def
/ebuf 200 string def
/prnt { //ebuf cvs pop } bind def
/knownget { 2 copy known { get true } { pop pop false } ifelse } bind def
end
20 dict begin
/PDFR_GLOBAL false def
/cp2g { dup gcheck not { dup type /dicttype eq { dup length dict copy } if } if } bind def
/DefaultSwitch { dup where { pop pop } { false def } ifelse } bind def
/PDFR_DEBUG DefaultSwitch
/currentdistillerparams where { pop currentdistillerparams /CoreDistVersion get 5000 lt } { true } ifelse
{ /setdistillerparams {pop} def } if
[ /Title (gs) /DOCINFO pdfmark
currentglobal true setglobal
/PDFReader 10 dict def
setglobal
/OPDF << /Run { cvx exec } >> /ProcSet defineresource pop
/q { gsave } bind def /Q { grestore } bind def
/cm { [ 7 1 roll ] concat } bind def
/rg { setrgbcolor } bind def
/re { rectfill } bind def
/Tf { selectfont } bind def
/Td { moveto } bind def
/stream { currentfile 0 (endstream) /SubFileDecode filter /OPDF /ProcSet findresource /Run get exec } bind def
%%EndProlog
<< /HalftoneType 1 /Frequency 60 /Angle 45 /SpotFunction { dup mul exch dup mul add 1 exch sub } >> sethalftone
/Form1 << /FormType 1 /BBox [ 0 0 20 20 ] /Matrix [ 1 0 0 1 0 0 ] /PaintProc { pop 0 0 1 rg 0 0 20 20 re } >> def
stream
q 1 0 0 rg 10 10 80 40 re
Q /Helvetica 50 Tf 20 100 Td (gs) [ 25 0 ] xshow
endstream
q 120 100 translate Form1 execform Q
<< /ShadingType 4 /ColorSpace /DeviceRGB /DataSource [ 0 120 10 1 0 0  0 180 10 0 1 0  0 150 60 0 0 1  1 190 60 1 1 0 ] >> shfill
end
cleartomark countdictstack exch sub { end } repeat restore
showpage"##;
    let r = open("GPL Ghostscript 10.04.0 (eps2write)", program);
    let d = &r.document;
    let red = all(d).into_iter().find(|n| fill(n).and_then(Paint::color) == Some(Color::rgb(1.0, 0.0, 0.0))).unwrap();
    assert!(near(bounds(&red), Rect::new(10.0, 100.0, 90.0, 140.0)), "{:?}", bounds(&red));
    let form = all(d).into_iter().find(|n| fill(n).and_then(Paint::color) == Some(Color::rgb(0.0, 0.0, 1.0))).unwrap();
    assert!(near(bounds(&form), Rect::new(120.0, 30.0, 140.0, 50.0)), "{:?}", bounds(&form));
    assert_eq!(of_kind(d, "Type").len(), 1);
    // Two triangles of a free-form mesh, the second on the first one's edge.
    let meshes = of_kind(d, "Mesh");
    assert_eq!(meshes.len(), 2);
    assert!(near(bounds(&meshes[1]), Rect::new(150.0, 90.0, 190.0, 140.0)), "{:?}", bounds(&meshes[1]));
}

/// Ghostscript 9's `eps2write` copies the initial graphics state (`currenthalftone`,
/// `currentcolortransfer`) into global VM before it draws, with a copier for each composite type.
/// It copies only what `gcheck` says is in local VM: `gcheck` is true for every simple object
/// (PLRM 3rd ed., `gcheck`), so the halftone's numbers stay as they are. Written from the PLRM.
#[test]
fn gcheck_is_true_for_simple_objects() {
    super::tests::check("1 gcheck 2.5 gcheck and /n gcheck and true gcheck and null gcheck and /add load gcheck and mark gcheck and");
    super::tests::check("(s) gcheck not 1 dict gcheck not and {} gcheck not and 1 scheck and (s) scheck not and");
    super::tests::check(
        "/copiers << /dicttype { << exch { cp2g } forall >> } /arraytype { [ exch { cp2g } forall ] } >> def \
         /cp2g { dup gcheck not { copiers 1 index type get exec } if } bind def \
         currenthalftone cp2g /Frequency get 60 eq [ currentcolortransfer ] cp2g length 4 eq and",
    );
}

/// A header that works around a fault of one printer asks statusdict for the product's name and
/// compares its start, whatever `version` answers. It also keeps the packing mode, tries the transfer
/// function, looks for a page device setting and a font, and counts the process colors where there
/// are any. The file opens as its art, with a TIFF preview or without one.
#[test]
fn a_header_asking_for_the_product_name_reads_as_vectors() {
    let program = r##"%%BeginProlog
/ExampleHeader 40 dict def ExampleHeader begin
/has { where { pop true } { false } ifelse } bind def
/unless { 1 index where { pop pop pop } { def } ifelse } bind def
/oldpacking currentpacking def true setpacking
/inks 1 statusdict begin /processcolors has { pop processcolors } if end def
/negative 0 currenttransfer exec 0.5 ge def
/enhanced currentpagedevice /PreRenderingEnhance known def
/hasfont { /Font resourcestatus { pop pop true } { false } ifelse } bind def
/listed /ExampleMissingFont hasfont def
/tint { 0 0 0 4 -1 roll setcmykcolor }
version cvr 47.1 le
statusdict /product get (Example) anchorsearch { pop pop true } { pop false } ifelse
and { userdict begin def end } { unless } ifelse
oldpacking setpacking
end
%%EndProlog
ExampleHeader begin
negative enhanced or listed or { 0.5 } { 1 } ifelse tint
20 30 moveto 120 30 lineto 120 110 lineto 20 110 lineto closepath fill
end
showpage"##;
    let ps = file("a drawing program", program);
    let preview = crate::Raster { width: 4, height: 3, rgba: [0, 128, 0, 255].repeat(12) };
    let tiff = crate::tiff::encode(&preview, false, false).unwrap();
    for bytes in [ps.clone(), crate::dos_eps(&ps, &tiff).unwrap()] {
        let r = import(&bytes).unwrap();
        assert!(!r.preview && r.warnings.is_empty(), "{:?}", r.warnings);
        let art = objects(&r.document);
        assert_eq!(art.len(), 1);
        assert_eq!(fill(&art[0]).and_then(Paint::color), Some(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
        assert!(near(bounds(&art[0]), Rect::new(20.0, 40.0, 120.0, 120.0)), "{:?}", bounds(&art[0]));
    }
}

/// A procset written as the PostScript Language Reference (3rd ed.) describes the Level 2 and 3
/// facilities programs probe before drawing: a resource category made from `Generic` and
/// resources defined and found in it (§3.9), local and global VM (`currentglobal`, `setglobal`,
/// `gcheck`, §3.7.2), `internaldict` (§8.2), a halftone dictionary (§7.4), the font cache
/// (`cachestatus`), `rootfont` and the colour rendering dictionary (§7.1), each guarded or
/// probed through `stopped` (§3.10), saving the state they change and drawing with procedures of
/// their own.
#[test]
fn level_2_and_3_probes_read_as_vectors() {
    let program = r##"%%BeginProlog
/ExampleKit 40 dict def ExampleKit begin
/defp { bind def } bind def
% A category of our own, implemented by a copy of Generic's dictionary (§3.9.2).
/Generic /Category findresource dup length dict copy /ExampleShapes exch /Category defineresource pop
/Card << /W 80 /H 50 >> /ExampleShapes defineresource pop
% VM: a dictionary made in global VM, then the VM mode put back.
/wasglobal currentglobal def true setglobal /Shared 4 dict def wasglobal setglobal
/vm Shared gcheck { (global) } { (local) } ifelse def
% Probes that fail on some interpreters, inside stopped.
/hasinternal { 1183615869 internaldict } stopped { false } { pop true } ifelse def
/screen << /HalftoneType 1 /Frequency 85 /Angle 15 /SpotFunction { 180 mul cos exch 180 mul cos add 2 div } >> def
/oldscreen currenthalftone def
/rendering currentcolorrendering def
/cache [ cachestatus ] def
/frame { /h exch def /w exch def moveto w 0 rlineto 0 h rlineto w neg 0 rlineto closepath } defp
end
%%EndProlog
%%BeginSetup
ExampleKit begin
screen sethalftone
/Helvetica 12 selectfont
/face rootfont /FontName get def
%%EndSetup
%%Page: 1 1
gsave
0 0.94 0.94 0.12 setcmykcolor
10 90 /Card /ExampleShapes findresource dup /W get exch /H get frame fill
0.2 0.4 0.8 setrgbcolor 2 setlinewidth 100 20 moveto 150 80 180 0 190 60 curveto stroke
grestore
% Each probe answered as the reference says: draw only when it did.
vm length 5 eq hasinternal and rendering type /dicttype eq and cache length 7 eq and face /Helvetica eq and
{ 0 setgray 10 30 moveto (Art) show } if
oldscreen sethalftone
end
showpage"##;
    let r = open("Example Generator 1.0", program);
    let d = &r.document;
    let rect = all(d).into_iter().find(|n| fill(n).and_then(Paint::color) == Some(Color::cmyk(0.0, 0.94, 0.94, 0.12))).unwrap();
    assert!(near(bounds(&rect), Rect::new(10.0, 10.0, 90.0, 60.0)), "{:?}", bounds(&rect));
    assert!(all(d).iter().any(|n| stroke(n).is_some_and(|s| s.width == 2.0)));
    assert_eq!(of_kind(d, "Type").len(), 1);
}

/// Shadings other apps paint with: function-based ones (type 1) over a sampled two-input
/// function, free-form triangles packed in bits (type 4), lattices (type 5), Coons patches sharing
/// an edge (type 6), and a mesh as a shading pattern's fill; all as gradient meshes.
#[test]
fn mesh_and_function_shadings_become_gradient_meshes() {
    // Type 1: a 2 × 2 sampled function, red to green across, to blue down.
    let r = read(
        "<< /ShadingType 1 /ColorSpace /DeviceRGB /Domain [0 1 0 1] /Matrix [50 0 0 50 10 10] \
         /Function << /FunctionType 0 /Domain [0 1 0 1] /Range [0 1 0 1 0 1] /Size [2 2] /BitsPerSample 8 \
         /DataSource <ff000000ff000000ff000000> >> >> shfill",
    );
    clean(&r);
    let m = &of_kind(&r.document, "Mesh")[0];
    assert!(near(bounds(m), Rect::new(10.0, 40.0, 60.0, 90.0)), "{:?}", bounds(m));
    let NodeKind::Mesh(g) = &m.kind else { panic!() };
    // Its first corner (the domain's origin) is the first sample.
    assert_eq!(g.points[0].color, Color::rgb(1.0, 0.0, 0.0));
    // Between the samples it is interpolated (PLRM 3rd ed. §3.10.1, type 0 functions), not the
    // nearest sample: the middle of the 17 × 17 grid is the average of red, green, blue and black.
    let mid = g.points[8 * 17 + 8].color.to_rgb_uncalibrated();
    assert!(mid.iter().all(|c| (c - 0.25).abs() < 1e-3), "{mid:?}");

    // Type 4 packed: 8-bit flags, coordinates and components; a triangle and one on its edge.
    let tri = [[0u8, 0, 0, 255, 0, 0], [0, 255, 0, 0, 255, 0], [0, 0, 255, 0, 0, 255], [1, 255, 255, 255, 255, 0]].concat();
    let r = read(&format!(
        "<< /ShadingType 4 /ColorSpace /DeviceRGB /BitsPerCoordinate 8 /BitsPerComponent 8 /BitsPerFlag 8 \
         /Decode [0 255 0 255 0 1 0 1 0 1] /DataSource <{}> >> [0.2 0 0 0.2 0 0] concat shfill",
        tri.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ));
    clean(&r);
    assert_eq!(of_kind(&r.document, "Mesh").len(), 2);

    // Type 5: a 2 × 2 lattice is two triangles.
    let r = read(
        "<< /ShadingType 5 /ColorSpace /DeviceGray /VerticesPerRow 2 \
         /DataSource [10 10 0  50 10 1  10 50 0.5  50 50 1] >> shfill",
    );
    clean(&r);
    assert_eq!(of_kind(&r.document, "Mesh").len(), 2);

    // Type 6: a patch, then one sharing its right side (flag 2).
    let first: Vec<String> = square(10.0, 10.0, 40.0, 40.0).iter().map(|(x, y)| format!("{x} {y}")).collect();
    let right = "40 40 50 40 60 40 70 40 70 30 70 20 70 10 60 10 50 10";
    let r = read(&format!(
        "<< /ShadingType 6 /ColorSpace /DeviceRGB /DataSource [0 {} 1 0 0 0 1 0 0 0 1 1 1 0  2 {right} 1 0 1 0 1 1] >> shfill",
        first.join(" ")
    ));
    clean(&r);
    let patches = of_kind(&r.document, "Mesh");
    assert_eq!(patches.len(), 2);
    assert!(near(bounds(&patches[1]), Rect::new(40.0, 60.0, 70.0, 90.0)), "{:?}", bounds(&patches[1]));

    // A mesh through a shading pattern fills the path it paints, clipped to it.
    let r = read(
        "<< /PatternType 2 /Shading << /ShadingType 5 /ColorSpace /DeviceGray /VerticesPerRow 2 \
         /DataSource [0 0 0  100 0 1  0 100 0.5  100 100 1] >> >> matrix makepattern setpattern \
         newpath 20 20 30 0 360 arc fill",
    );
    clean(&r);
    let o = objects(&r.document);
    assert!(matches!(o[0].kind, NodeKind::Group { clip: true, .. }), "{:?}", o[0].kind_label());
    assert_eq!(of_kind(&r.document, "Mesh").len(), 2);
}

/// Images with a mask (`ImageType 3`) interleaved by sample, and with the mask in its own source.
#[test]
fn masked_images_in_every_interleaving() {
    // By sample: mask bit, then three colour bits, 1 bit each (two pixels a row, padded).
    let r = read(
        "/DeviceRGB setcolorspace 20 20 scale << /ImageType 3 /InterleaveType 1 \
         /DataDict << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent 1 /Decode [0 1 0 1 0 1] /ImageMatrix [2 0 0 1 0 0] \
         /DataSource <c600> >> /MaskDict << /ImageType 1 /Width 2 /Height 1 /BitsPerComponent 1 /Decode [1 0] /ImageMatrix [2 0 0 1 0 0] >> >> image",
    );
    clean(&r);
    // 1100 0110: painted red, then masked out.
    assert_eq!((pixel(&r.document, 0, 0), pixel(&r.document, 1, 0)[3]), ([255, 0, 0, 255], 0));
    // Separate sources, the mask at twice the resolution.
    let r = read(
        "/DeviceGray setcolorspace 20 20 scale << /ImageType 3 /InterleaveType 3 \
         /DataDict << /ImageType 1 /Width 1 /Height 1 /BitsPerComponent 8 /Decode [0 1] /ImageMatrix [1 0 0 1 0 0] /DataSource <80> >> \
         /MaskDict << /ImageType 1 /Width 2 /Height 2 /BitsPerComponent 1 /Decode [0 1] /ImageMatrix [2 0 0 2 0 0] /DataSource <4000> >> >> image",
    );
    clean(&r);
    assert_eq!(pixel(&r.document, 0, 0), [128, 128, 128, 255]);
}

/// The warning for a file read only up to an error names the error, the operator that raised it
/// and the procedures it ran in, innermost first; an error a program catches with `stopped` is
/// not reported.
#[test]
fn errors_name_the_operator_and_the_procedures() {
    let r = read("{ 1 (a) add } stopped pop 0 0 10 10 rectfill /inner { 1 (a) add } def /outer { inner } def outer");
    assert!(r.warnings[0].contains("(typecheck in `add`; a value has the wrong type for the operator), in `inner` in `outer`"), "{:?}", r.warnings);
    let r = read("0 0 10 10 rectfill /p { frobnicate } def p");
    assert!(r.warnings[0].contains("it uses `frobnicate`, which VectorCraft's PostScript reader doesn't know, in `p`"), "{:?}", r.warnings);
    let r = read("0 0 10 10 rectfill 0 0 moveto (x) cvn moveto");
    assert!(r.warnings[0].contains("typecheck in `moveto`: a number"), "{:?}", r.warnings);
}

/// The warning for a file read only up to an error says what the error's name means in the
/// reader, after the name, which stays as PostScript spells it.
#[test]
fn errors_say_what_the_postscript_error_means() {
    for (program, want) in [
        ("1 (a) add", "(typecheck in `add`; a value has the wrong type for the operator)"),
        ("[1 2] 5 get", "(rangecheck in `get`; a value is outside the range the operator takes)"),
        ("add", "(stackunderflow in `add`; the operator needs more values than the stack holds)"),
        ("1 0 div", "(undefinedresult in `div`; a calculation has no result, as in a division by zero)"),
        ("newpath 10 10 lineto", "(nocurrentpoint in `lineto`; the path has no point to continue from)"),
        ("cleartomark", "(unmatchedmark in `cleartomark`; the operator looks for a mark on the stack and finds none)"),
        ("save dup restore restore", "(invalidrestore in `restore`; the program restores a saved state that was already restored)"),
        ("(x) (r) file", "(invalidfileaccess in `file`; the program opens a file, which the reader can't do)"),
        ("(x) run", "(undefinedfilename in `run`; the program runs, deletes or renames a file, which the reader can't do)"),
        ("/Nope /ProcSet findresource", "(undefinedresource in `findresource`: Nope; the program asks for a resource that isn't defined)"),
        ("<12", "(syntaxerror in `<`; part of the program isn't valid PostScript text)"),
    ] {
        let r = read(&format!("0 0 10 10 rectfill {program}"));
        assert!(r.warnings[0].contains(want), "{program}: {:?}", r.warnings);
    }
}

/// Every PostScript error the reader raises has a meaning in [`crate::POSTSCRIPT_ERRORS`] but
/// `undefined`, which the warning words on its own.
#[test]
fn every_postscript_error_the_reader_raises_has_a_meaning() {
    let dir = vectorcraft_testkit::crate_dir(env!("CARGO_MANIFEST_DIR")).join("src").join("import");
    let mut raised = std::collections::BTreeSet::new();
    let mut stack = vec![dir];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if !name.ends_with(".rs") || name.starts_with("tests") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for marker in ["Ps(\"", "ps_err(\""] {
                for (at, _) in text.match_indices(marker) {
                    let rest = &text[at + marker.len()..];
                    raised.insert(rest[..rest.find('"').unwrap()].to_string());
                }
            }
        }
    }
    assert!(raised.len() >= 15 && raised.contains("typecheck"), "{raised:?}");
    let missing: Vec<_> = raised.iter().filter(|n| *n != "undefined" && !crate::POSTSCRIPT_ERRORS.iter().any(|(e, _)| e == n)).collect();
    assert!(missing.is_empty(), "no meaning for {missing:?}");
    let unused: Vec<_> = crate::POSTSCRIPT_ERRORS.iter().filter(|(e, _)| !raised.contains(*e)).collect();
    assert!(unused.is_empty(), "never raised: {unused:?}");
}

/// Operators programs use to probe the interpreter or measure things: file `status`, `token`,
/// `bytesavailable`, `pathforall`, `strokepath`, `nulldevice`, `currenthsbcolor`, the cache and
/// device parameter queries.
#[test]
fn probing_operators_answer() {
    super::tests::check("currentfile status (no such file) status not and");
    super::tests::check("(12 /x {a}) token { 12 eq exch (/x {a}) eq and } { false } ifelse");
    super::tests::check("() token not");
    super::tests::check(
        "/n 0 def 0 0 moveto 10 0 lineto { pop pop /n n 1 add def } { pop pop /n n 2 add def } { 6 { pop } repeat } {} pathforall n 3 eq",
    );
    super::tests::check("1 0 0 setrgbcolor currenthsbcolor 1 eq exch 1 eq and exch 0 eq and");
    // Green largest: hue (2 + (b - r) / d) / 6 = 5/12; blue largest: (4 + (r - g) / d) / 6 = 9/12;
    // each with saturation 0.8 and brightness 1. Gray has no hue and no saturation.
    super::tests::check("0.2 1 0.6 setrgbcolor currenthsbcolor 1 eq exch 0.8 sub abs 1e-6 lt and exch 12 mul 5 sub abs 1e-5 lt and");
    super::tests::check("0.6 0.2 1 setrgbcolor currenthsbcolor 1 eq exch 0.8 sub abs 1e-6 lt and exch 12 mul 9 sub abs 1e-5 lt and");
    super::tests::check("0.5 setgray currenthsbcolor 0.5 sub abs 1e-6 lt exch 0 eq and exch 0 eq and");
    super::tests::check("currentcacheparams counttomark 2 eq exch pop exch pop exch pop");
    super::tests::check("cachestatus 7 { pop } repeat true");
    super::tests::check("currentcolorrendering /ColorRenderingType known");
    super::tests::check("[ (x) /y ] gcheck not");
    // `strokepath` makes the stroke's outline the path; `nulldevice` paints nothing.
    let r = read("4 setlinewidth 10 50 moveto 90 50 lineto strokepath fill gsave nulldevice 0 0 100 100 rectfill grestore");
    clean(&r);
    let o = objects(&r.document);
    assert_eq!(o.len(), 1);
    assert!(near(bounds(&o[0]), Rect::new(10.0, 48.0, 90.0, 52.0)), "{:?}", bounds(&o[0]));
}

/// A file whose PostScript can't be read opens its Windows metafile preview (vectors) when its
/// binary header has one, else its EPSI bitmap preview.
#[test]
fn metafile_and_epsi_previews_stand_in() {
    // A placeable metafile of one red rectangle over its 1000-unit frame.
    let r = import(&with_wmf(&wmf_rectangle(None))).unwrap();
    assert!(r.preview);
    assert_eq!(r.document.layers[0].extras().auto_layer_name, Some(1));
    assert!(r.warnings[0].contains("frobnicate") && r.warnings[0].contains("metafile"), "{:?}", r.warnings);
    let paths: Vec<_> = all(&r.document).into_iter().filter(|n| n.kind_label() == "Path").collect();
    assert!(!paths.is_empty());
    assert!(near(bounds(&paths[0]), Rect::new(10.0, 10.0, 90.0, 90.0)), "{:?}", bounds(&paths[0]));

    // An EPSI preview: 4 × 2 pixels, 1 bit, black on the left.
    let epsi = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n%%BeginPreview: 4 2 1 2\n% C0\n% C0\n%%EndPreview\nfrobnicate\n";
    let r = import(epsi.as_bytes()).unwrap();
    assert!(r.preview, "{:?}", r.warnings);
    assert_eq!(r.document.layers[0].extras().auto_layer_name, Some(1));
    assert_eq!([pixel(&r.document, 0, 0), pixel(&r.document, 3, 1)], [[0, 0, 0, 255], [255, 255, 255, 255]]);
}

/// A hatch in a metafile preview is stretched over the bounding box with the shape it fills.
#[test]
fn a_hatched_metafile_preview_keeps_its_hatch_on_the_art() {
    let r = import(&with_wmf(&wmf_rectangle(Some(4)))).unwrap();
    assert!(r.preview);
    let tiles: Vec<_> = all(&r.document)
        .into_iter()
        .filter_map(|n| match n.appearance.fill_paint() {
            Paint::Pattern { xf, .. } => Some((bounds(&n), xf.as_coeffs())),
            _ => None,
        })
        .collect();
    let [(shape, tile)] = &tiles[..] else { panic!("one hatched shape: {tiles:?}") };
    assert!(near(*shape, Rect::new(10.0, 10.0, 90.0, 90.0)), "{shape:?}");
    // The picture's inch, 72 points, goes to the 100 points of the box.
    let k = 100.0 / 72.0;
    for (a, b) in tile.iter().zip([k, 0.0, 0.0, k, 0.0, 0.0]) {
        assert!((a - b).abs() < 1e-3, "{tile:?}");
    }
}

/// An EPS file whose PostScript can't be read, over a box of 100 × 100 points, with `wmf` as its
/// preview.
fn with_wmf(wmf: &[u8]) -> Vec<u8> {
    let ps = super::tests::eps("0 0 10 10 rectfill frobnicate");
    let mut bytes = vec![0xC5, 0xD0, 0xD3, 0xC6];
    let words = [30u32, ps.len() as u32, 30 + ps.len() as u32, wmf.len() as u32, 0, 0];
    for w in words {
        bytes.extend(w.to_le_bytes());
    }
    bytes.extend(0xFFFFu16.to_le_bytes());
    bytes.extend(&ps);
    bytes.extend(wmf);
    bytes
}

/// A placeable Windows metafile (1000 units an inch) of a rectangle from (100, 100) to (900, 900)
/// on a frame of 1000 × 1000 units, solid red or with a red hatch.
fn wmf_rectangle(hatch: Option<u16>) -> Vec<u8> {
    // CreateBrushIndirect: style, color and hatch.
    wmf_rectangle_with(1000, vec![0x02FC, if hatch.is_some() { 2 } else { 0 }, 0x00FF, 0, hatch.unwrap_or(0)])
}

/// The metafile of [`wmf_rectangle`] at `inch` units an inch, its rectangle drawn with the brush or
/// pen that the record `object` makes.
pub(super) fn wmf_rectangle_with(inch: u16, object: Vec<u16>) -> Vec<u8> {
    let mut v = vec![];
    let w16 = |v: &mut Vec<u8>, x: u16| v.extend(x.to_le_bytes());
    let w32 = |v: &mut Vec<u8>, x: u32| v.extend(x.to_le_bytes());
    w32(&mut v, 0x9AC6_CDD7);
    for x in [0u16, 0, 0, 1000, 1000, inch] {
        w16(&mut v, x);
    }
    w32(&mut v, 0);
    let sum = v.chunks(2).fold(0u16, |a, c| a ^ u16::from_le_bytes([c[0], c[1]]));
    w16(&mut v, sum);
    let records: Vec<Vec<u16>> = vec![
        vec![0x020B, 0, 0],       // SetWindowOrg
        vec![0x020C, 1000, 1000], // SetWindowExt
        object,
        vec![0x012D, 0],                  // SelectObject
        vec![0x041B, 900, 900, 100, 100], // Rectangle (bottom, right, top, left)
        vec![0x0000],                     // EOF
    ];
    let longest = records.iter().map(|r| r.len() + 2).max().unwrap_or(0);
    let size: usize = 9 + records.iter().map(|r| r.len() + 2).sum::<usize>();
    for x in [1u16, 9, 0x0300] {
        w16(&mut v, x);
    }
    w32(&mut v, size as u32);
    w16(&mut v, 1);
    w32(&mut v, longest as u32);
    w16(&mut v, 0);
    for r in records {
        w32(&mut v, r.len() as u32 + 2);
        for x in r {
            w16(&mut v, x);
        }
    }
    v
}

/// Immediately evaluated names (`//name`) are their values when read: inside a procedure that
/// runs after the dictionary that defined them is gone, and as an operand at the top.
#[test]
fn immediately_evaluated_names_are_read_as_their_values() {
    super::tests::check("2 dict begin /v 7 def /p { //v } def currentdict end /d exch def d /p get exec 7 eq");
    super::tests::check("/w 3 def //w 3 eq");
    let r = read("/p { 0 0 10 10 } def //p rectfill");
    clean(&r);
    let r = read("0 0 10 10 rectfill /q { //nosuchname } def");
    assert!(r.warnings[0].contains("nosuchname"), "{:?}", r.warnings);
    let _ = Point::ZERO;
}

/// User paths (`ufill`, `ustroke`, `uappend`, `upath`, as procedures and in the encoded form),
/// and reading a file byte by byte (`read`) with its position.
#[test]
fn user_paths_and_file_reads() {
    let r = read(
        "{ 0 0 50 50 setbbox 10 10 moveto 40 10 lineto 40 40 lineto closepath } ufill \
         [ [0 0 50 50 60 60 90 60 90 90] <00010303> ] ustroke \
         newpath 0 0 moveto 5 5 lineto",
    );
    clean(&r);
    let o = objects(&r.document);
    assert_eq!(o.len(), 2);
    assert!(near(bounds(&o[0]), Rect::new(10.0, 60.0, 40.0, 90.0)), "{:?}", bounds(&o[0]));
    assert!(stroke(&o[1]).is_some() && near(bounds(&o[1]), Rect::new(60.0, 10.0, 90.0, 40.0)), "{:?}", bounds(&o[1]));
    super::tests::check(
        "(ab) /ASCIIHexDecode filter pop (4142) /ASCIIHexDecode filter dup read pop 65 eq exch dup 0 setfileposition read pop 65 eq and",
    );
    super::tests::check("{ (x) deletefile } stopped revision 1 eq and");
    // The bounding box, then each point with its operator.
    super::tests::check("newpath 0 0 moveto 5 5 lineto false upath length 11 eq");
}

/// Programs that would run away through what this reader adds end at its limits: a pattern
/// whose cell paints with itself, a Type 3 glyph that shows itself, a sampled function or mesh
/// too large, a dash pattern too fine for `strokepath`.
#[test]
fn hostile_patterns_glyphs_and_shadings_end() {
    let r = read(
        "/P << /PatternType 1 /PaintType 1 /XStep 5 /YStep 5 /BBox [0 0 5 5] \
         /PaintProc { pop P setpattern 0 0 5 5 rectfill } >> matrix makepattern def \
         P setpattern 0 0 50 50 rectfill",
    );
    assert!(!r.preview && r.warnings.iter().any(|w| w.contains("nested too deeply")), "{:?}", r.warnings);
    let r = import(&super::tests::eps(
        "0 0 1 1 rectfill /T << /FontType 3 /FontMatrix [1 0 0 1 0 0] /Encoding [/a] \
         /BuildChar { pop pop 0 0 moveto (a) show } >> definefont setfont 0 0 moveto (a) show",
    ))
    .unwrap();
    assert!(r.warnings[0].contains("error"), "{:?}", r.warnings);
    let r = read(
        "0 0 1 1 rectfill << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 1 0] \
         /Function << /FunctionType 0 /Domain [0 1] /Range [0 1] /Size [99999999] /BitsPerSample 8 /DataSource () >> >> shfill",
    );
    assert!(r.warnings[0].contains("rangecheck in `shfill`: a sampled function"), "{:?}", r.warnings);
    // A sampled function of two inputs may hold 2^24 samples (4096 × 4096), and no more.
    let sized = |size: &str| {
        read(&format!(
            "0 0 1 1 rectfill << /ShadingType 1 /ColorSpace /DeviceGray \
             /Function << /FunctionType 0 /Domain [0 1 0 1] /Range [0 1] /Size [{size}] /BitsPerSample 8 /DataSource () >> >> shfill"
        ))
    };
    let r = sized("4096 4096");
    assert!(!r.warnings.iter().any(|w| w.contains("error")), "{:?}", r.warnings);
    let r = sized("4096 4097");
    assert!(r.warnings[0].contains("limitcheck in `shfill`: Size"), "{:?}", r.warnings);
    // Procedures nesting through operators that run them end at the nesting limit.
    for body in ["/f { { f } exec } def f", "/f { true { f } if } def f", "/f { 1 { f } repeat } def f", "/f { { f } stopped } def f"] {
        assert!(import(&super::tests::eps(body)).is_err(), "{body}");
    }
    let r = read("[1e-9] 0 setdash 0 0 moveto 1000 1000 lineto strokepath fill");
    clean(&r);
    assert_eq!(objects(&r.document).len(), 1);
}

/// The stops of the gradient `body` draws, after asserting it came in cleanly as one gradient.
fn stitch_stops(body: &str) -> Vec<f32> {
    let r = read(body);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let o = objects(&r.document);
    let [node] = o.as_slice() else { panic!("{o:?}") };
    let Some(Paint::Gradient(g)) = fill(node) else { panic!("{node:?}") };
    g.gradient.stops.iter().map(|s| s.offset).collect()
}

/// A gradient stitched from linear pieces keeps their bounds as its stops up to the cap, and is
/// sampled past it. The cap is on the pieces; a well-formed stitch has one more piece than bounds.
#[test]
fn gradients_stitched_from_linear_pieces_keep_or_sample_their_stops() {
    // `bounds` interior bounds at i / (bounds + 1), with one linear piece more than that.
    let stitched = |bounds: usize| {
        let pieces = bounds + 1;
        format!(
            "/F << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> def \
             << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function << /FunctionType 3 /Domain [0 1] \
             /Functions [ {pieces} {{ F }} repeat ] /Bounds [ 1 1 {bounds} {{ {pieces} div }} for ] >> >> shfill"
        )
    };
    // A few pieces: the bounds are kept exactly as stops. Each piece runs from 0 to 1, so at every
    // bound the colour jumps: two stops there (three bounds -> eight stops with the ends).
    assert_eq!(stitch_stops(&stitched(3)), vec![0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0]);
    // At the cap (1024 bounds, 1025 pieces) the 1024 bounds (two stops each) and the two ends are
    // all kept.
    assert_eq!(stitch_stops(&stitched(1024)).len(), 2 * 1024 + 2);
    // One past it (1025 bounds, 1026 pieces) the function is sampled instead.
    assert_eq!(stitch_stops(&stitched(1025)).len(), 33);
}

/// The colors between the stops of a gradient in two inks have a budget of their own. A tint
/// transform that runs longer between the stops than the whole program may costs the gradient
/// those colors, and the rest of the page is still read.
#[test]
fn a_tint_transform_that_runs_too_long_between_the_stops_of_a_gradient_keeps_the_rest_of_the_page() {
    let r = read(
        "<< /ShadingType 2 /ColorSpace [/DeviceN [(Navy Ink) cvn (Moss Ink) cvn] /DeviceRGB \
         { pop dup 0.4 gt 1 index 0.6 lt and { 1000000000 { 0 pop } repeat } if 0 0 }] /Coords [0 0 100 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0] /C1 [0 1] /N 1 >> >> shfill 0 0 10 10 rectfill",
    );
    assert!(r.warnings.iter().any(|w| w == super::graphics::CURVES_CUT), "{:?}", r.warnings);
    let o = objects(&r.document);
    let [gradient, rect] = o.as_slice() else { panic!("the gradient and the rectangle: {o:?}") };
    let size = bounds(rect).size();
    assert!((size.width - 10.0).abs() < 1e-6 && (size.height - 10.0).abs() < 1e-6, "{size:?}");
    let Some(Paint::Gradient(g)) = fill(gradient) else { panic!("{gradient:?}") };
    let colors: Vec<Color> = g.gradient.stops.iter().map(|s| s.color).collect();
    assert_eq!(colors, [Color::rgb(1.0, 0.0, 0.0), Color::rgb(0.0, 0.0, 0.0)]);
}

/// `shfill` of a gradient in two inks whose tint transform runs `middle` for the colors in the
/// middle, not for those of the two ends.
fn shfill_with(middle: &str) -> String {
    format!(
        "<< /ShadingType 2 /ColorSpace [/DeviceN [(Navy Ink) cvn (Moss Ink) cvn] /DeviceRGB \
         {{ pop dup 0.4 gt 1 index 0.6 lt and {{ {middle} }} if 0 0 }}] /Coords [0 0 100 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0] /C1 [0 1] /N 1 >> >> shfill"
    )
}

/// The width of the last object of `program`, whose gradient warned that its colors may differ.
fn last_width_after_a_cut_gradient(program: &str) -> f64 {
    let r = read(program);
    assert!(r.warnings.iter().any(|w| w == super::graphics::CURVES_CUT), "{program}: {:?}", r.warnings);
    bounds(objects(&r.document).last().unwrap()).width()
}

/// The colors between the stops are extra work of the reader, so what a tint transform does for
/// them beyond working out a color doesn't happen: it draws nothing, also when it catches errors,
/// and leaves the operands and the open `save` of the program alone.
#[test]
fn a_tint_transform_draws_nothing_and_leaves_operands_and_saves_for_the_colors_between_the_stops() {
    let forever = "1000000000 { 0 pop } repeat";
    let kept = "/kept 1 array def kept 0 save put";
    for program in [
        format!("{} 0 0 10 10 rectfill", shfill_with(&format!("75 10 20 20 rectfill {forever}"))),
        format!("{} 0 0 10 10 rectfill", shfill_with("75 10 20 20 rectfill")),
        format!("{} 0 0 10 10 rectfill", shfill_with("{ 75 10 20 20 rectfill } stopped pop")),
        format!("0 0 10 10 {} rectfill", shfill_with(&format!("clear {forever}"))),
        format!("{kept} {} kept 0 get restore 0 0 10 10 rectfill", shfill_with(&format!("kept 0 get restore {forever}"))),
        format!("{kept} {} kept 0 get restore 0 0 10 10 rectfill", shfill_with("kept 0 get restore")),
    ] {
        let r = read(&program);
        assert!(r.warnings.iter().any(|w| w == super::graphics::CURVES_CUT), "{program}: {:?}", r.warnings);
        clean(&r);
        let widths: Vec<f64> = objects(&r.document).iter().skip(1).map(|n| bounds(n).width()).collect();
        assert!(matches!(widths[..], [w] if (w - 10.0).abs() < 1e-6), "{program}: only the rectangle after the gradient: {widths:?}");
    }
}

/// A tint transform that gets to its end for the colors between the stops leaves nothing behind
/// either: dictionaries, arrays, strings, the operands and the numbers `rand` gives are what they
/// were. `cond` is true after the gradient only then.
#[test]
fn a_tint_transform_leaves_values_as_they_were_after_the_colors_between_the_stops() {
    for (before, middle, cond) in [
        ("/n 10 def", "/n n 1 add def", "n 10 eq"),
        ("/n 10 def", "/m 1 def", "/m where { pop false } { true } ifelse"),
        ("/a [10 20] def", "a 0 a 0 get 1 add put a 1 [7] putinterval", "a 0 get 10 eq a 1 get 20 eq and"),
        ("/a [10 20] def", "1 2 a astore pop [3 4] a copy pop", "a 0 get 10 eq a 1 get 20 eq and"),
        ("/s (abc) def", "s 0 65 put s 1 (Z) putinterval 12 s cvs pop (xyz) s copy pop", "s (abc) eq"),
        // It does so for each color: the second one doesn't find what the first one changed.
        ("/n 10 def", "/n n 1 add def n 11 ne { stop } if", "n 10 eq"),
        // The room a dictionary has shows too.
        ("/d 1 dict def d 0 1 put /room d maxlength def", "0 1 99 { d exch 1 put } for", "d maxlength room eq"),
        ("/seed 5 srand rrand def", "rand pop", "rrand seed eq"),
        ("1 2", "clear 8 9 0", "2 eq exch 1 eq and"),
        // The operands of the program are under the transform's own, as they are at the stops.
        ("1 2", "1 index 2 ne { stop } if", "2 eq exch 1 eq and"),
    ] {
        let program = format!("{before} {} {cond} {{ 0 0 10 10 rectfill }} if", shfill_with(middle));
        let r = read(&program);
        clean(&r);
        assert!(!r.warnings.iter().any(|w| w == super::graphics::CURVES_CUT), "{program}: {:?}", r.warnings);
        assert_eq!(objects(&r.document).len(), 2, "{program}");
    }
}

/// A tint transform doesn't read the program's own file for the colors between the stops: the
/// program would go on after the part that was read.
#[test]
fn a_tint_transform_does_not_read_the_file_for_the_colors_between_the_stops() {
    let program = format!("{} 0 0 10 10 rectfill", shfill_with("currentfile 20 string readstring pop pop"));
    let width = last_width_after_a_cut_gradient(&program);
    assert!((width - 10.0).abs() < 1e-6, "{width}");
}

/// Nor does the function of the shading, when the tint transform gives it samples that wait in the
/// program's own file: the transform does so at the last stop, and the rectangle after the gradient
/// is part of those samples.
#[test]
fn a_function_does_not_read_the_file_for_the_colors_between_the_stops() {
    let program = "/pending currentfile 0 (%end) /SubFileDecode filter def \
                   /fn << /FunctionType 0 /Domain [0 1] /Range [0 1 0 1] /Size [2] /BitsPerSample 8 /DataSource <FF0000FF> >> def \
                   << /ShadingType 2 /ColorSpace [/DeviceN [(Navy Ink) cvn (Moss Ink) cvn] /DeviceRGB \
                   { pop dup 0 eq { fn /DataSource pending put } if 0 0 }] /Coords [0 0 100 0] /Function fn >> shfill\n\
                   0 0 10 10 rectfill\n%end\n";
    let width = last_width_after_a_cut_gradient(program);
    assert!((width - 10.0).abs() < 1e-6, "{width}");
}

/// What a tint transform makes for the colors between the stops counts against the memory they
/// have, whichever operator makes it: each of these asks for more than there is.
#[test]
fn a_tint_transform_that_makes_too_much_keeps_the_stops_of_the_gradient() {
    for (before, middle) in [
        ("/zeros [ 65536 { 0 } repeat ] def", "64 { [ zeros aload pop ] pop } repeat"),
        ("/zeros [ 65536 { 0 } repeat ] def", "64 { zeros aload pop 65536 packedarray pop } repeat"),
        ("/zeros [ 65536 { 0 } repeat ] def", "100 { << zeros aload pop >> pop } repeat"),
        ("/text 4194304 string def", "32 { text { pop exit } forall } repeat"),
        ("/table 8192 dict def 0 1 8191 { table exch 0 put } for", "400 { table { pop pop exit } forall } repeat"),
        ("/table 8192 dict def 0 1 8191 { table exch 0 put } for 0 1 8191 { table exch undef } for", "400 { table 1 dict copy pop } repeat"),
        // The keys that strings make, in a dictionary and in `<< >>`.
        ("/text 4194304 string def", "32 { text 0 def } repeat"),
        ("/text 4194304 string def", "32 { << text 0 >> pop } repeat"),
        // A string that runs stops at once here.
        ("/text 4194304 string def text 0 (stop ) putinterval", "32 { text cvx stopped pop } repeat"),
    ] {
        let width = last_width_after_a_cut_gradient(&format!("{before} {} 0 0 10 10 rectfill", shfill_with(middle)));
        assert!((width - 10.0).abs() < 1e-6, "{middle}: {width}");
    }
}

/// Each copy of a string of 4 MiB counts once against that memory: two of them for each of the seven
/// colors in the middle fit.
#[test]
fn a_string_copied_between_the_stops_of_a_gradient_counts_once() {
    for middle in ["text 0 def", "<< text 0 >> pop", "text cvx stopped pop", "text { pop exit } forall"] {
        let program = format!("/text 4194304 string def text 0 (stop ) putinterval {}", shfill_with(&format!("2 {{ {middle} }} repeat")));
        let r = read(&program);
        assert!(!r.warnings.iter().any(|w| w == super::graphics::CURVES_CUT), "{middle}: {:?}", r.warnings);
    }
}

/// A full dictionary moves all its entries to a larger table for one more, and back for the next
/// color, so that counts too. The program stops filling it when its table has no room left.
#[test]
fn a_tint_transform_that_grows_a_full_dictionary_for_each_color_runs_out_of_its_budget() {
    let program = format!(
        "/table 1 dict def /n 0 def {{ table n 0 put /n n 1 add def n 200000 ge table length table maxlength eq and {{ exit }} if }} loop \
         {} 0 0 10 10 rectfill",
        shfill_with("table (new) 0 put")
    );
    let width = last_width_after_a_cut_gradient(&program);
    assert!((width - 10.0).abs() < 1e-6, "{width}");
}

/// Painting a gradient reads the arrays of the shading and of its function, so long ones count
/// against the operations a program may run: a Domain of 16,384 numbers as about 1,000 for each paint.
#[test]
fn the_long_arrays_of_a_gradient_count_against_the_operation_budget() {
    for (shading, function) in [("[0 1]", "wide"), ("wide", "[0 1]")] {
        let r = super::interp::with_ops_limit(20_000, || {
            read(&format!(
                "/wide 16384 array def wide 0 0 put wide 1 1 put /sh << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] \
                 /Domain {shading} /Function << /FunctionType 2 /Domain {function} /C0 [0] /C1 [1] /N 1 >> >> def 60 {{ sh shfill }} repeat"
            ))
        });
        assert!(r.warnings.iter().any(|w| w.contains("the program runs too long")), "{shading} {function}: {:?}", r.warnings);
    }
}

/// A tint transform that changes the graphics state or takes a dictionary off the stack leaves
/// them as they were before the gradient, also when it is stopped before it puts them back.
#[test]
fn a_stopped_tint_transform_leaves_the_graphics_state_and_the_dictionary_stack() {
    let forever = "1000000000 { 0 pop } repeat";
    let scaled = shfill_with(&format!("2 2 scale {forever} 0.5 0.5 scale"));
    // The states saved before the gradient are there for the program's own `grestore`.
    let all = shfill_with(&format!("grestoreall {forever}"));
    let ended = shfill_with(&format!("end {forever} mine begin"));
    for program in [
        format!("{scaled} 0 0 10 10 rectfill"),
        format!("gsave 2 2 scale gsave 2 2 scale {all} grestore 0 0 5 5 rectfill"),
        format!("/mine 1 dict def mine begin /w 10 def {ended} 0 0 w 10 rectfill"),
    ] {
        let width = last_width_after_a_cut_gradient(&program);
        assert!((width - 10.0).abs() < 1e-6, "{program}: {width}");
    }
}

/// A `def` that finds no memory left to note the old value changes nothing, so a tint transform
/// stopped there leaves the dictionaries as they were.
#[test]
fn a_tint_transform_that_runs_out_of_memory_in_a_def_leaves_the_dictionaries() {
    // The strings leave room for some of the entries only.
    let fill = shfill_with("15 { 4194304 string pop } repeat 0 { dup 1 def 1 add } loop");
    let program = format!("/before 0 def /before userdict length def {fill} 0 0 userdict length before sub 1 add 10 rectfill");
    let width = last_width_after_a_cut_gradient(&program);
    assert!((width - 1.0).abs() < 1e-6, "{width}");
}

/// A gradient that a tint transform draws while its own gradient is sampled is not made, so it
/// can't take from the budget a second time: `n` counts the colors worked out for it.
#[test]
fn a_gradient_drawn_by_a_tint_transform_does_not_spend_the_budget_again() {
    let inner = shfill_with("/n n 1 add def");
    let program = format!("/n 0 def {} 0 0 n 1 add 10 rectfill", shfill_with(&inner));
    let width = last_width_after_a_cut_gradient(&program);
    assert!((width - 1.0).abs() < 1e-6, "{width}");
}

/// A malformed stitching function with a single piece but thousands of bounds is sampled, not
/// turned into thousands of stops. This is the one case the stop-count `.filter` catches on its
/// own: the one piece is under the Functions-length guard, so only the bound count is out of range.
#[test]
fn a_stitching_function_with_one_piece_but_many_bounds_is_sampled() {
    let stops = stitch_stops(
        "/F << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> def \
         << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function << /FunctionType 3 /Domain [0 1] \
         /Functions [ F ] /Bounds [ 1 1 2000 { 2001 div } for ] >> >> shfill",
    );
    // Base keeps all 2000 bounds (2002 stops); the fix samples.
    assert_eq!(stops.len(), 33);
}

/// A short `Bounds` with a `Functions` array one past the cap is sampled: without the length
/// guard each of the ~1000 stops would read through the whole array to find its piece.
#[test]
fn a_gradient_with_a_functions_array_past_the_cap_is_sampled() {
    let stops = stitch_stops(
        "/F << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> def \
         << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function << /FunctionType 3 /Domain [0 1] \
         /Functions [ 1026 { F } repeat ] /Bounds [ 1 1 1000 { 1001 div } for ] >> >> shfill",
    );
    // Base keeps the 1000 bounds (1002 stops); the fix samples.
    assert_eq!(stops.len(), 33);
}

/// A stitching function (type 3) whose `Functions` array holds the function itself must not
/// recurse without end: `linear_points` (depth- and visit-bounded) and `eval` (depth-bounded)
/// both stop, so the shading raises an error instead of overflowing the stack (an abort
/// `vectorcraft_engine::guard` can't catch, and on wasm there is no net at all).
#[test]
fn a_stitching_function_that_refers_to_itself_is_rejected_not_crashed() {
    let r = read(
        "0 0 10 10 rectfill \
         /F 5 dict def F /FunctionType 3 put F /Domain [0 1] put F /Bounds [] put F /Encode [0 1] put F /Functions [ F ] put \
         << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function F >> shfill",
    );
    // Not an abort: the reader stops at the error, keeps the rectangle drawn before it, and leaves
    // the rest of the program unread (see `import`: what follows the error is left out).
    assert_eq!(objects(&r.document).len(), 1);
    assert!(r.warnings.iter().any(|w| w.contains("read up to an error") && w.contains("Function")), "{:?}", r.warnings);
}

/// A stitching function need not point at itself to blow up: a `Functions` array of 1025
/// references to a child that holds 1025 references to a child ... is a tree of 1025^levels nodes
/// though it is tiny in memory (the children are shared). The shared visit counter stops
/// `linear_points` after about 2 * (MAX_STITCH_STOPS + 1) nodes, so it is sampled at once instead
/// of being walked; on the unmodified reader this explores ~1025^3 nodes.
#[test]
fn a_deeply_shared_stitching_function_is_sampled_not_walked() {
    // leaf (linear) <- mid2[1025 leaf] <- mid1[1025 mid2] <- top[1025 mid1] (1000 bounds).
    let stops = stitch_stops(
        "/leaf << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> def \
         /mid2 << /FunctionType 3 /Domain [0 1] /Bounds [] /Functions [ 1025 { leaf } repeat ] >> def \
         /mid1 << /FunctionType 3 /Domain [0 1] /Bounds [] /Functions [ 1025 { mid2 } repeat ] >> def \
         /top  << /FunctionType 3 /Domain [0 1] /Bounds [ 1 1 1000 { 1001 div } for ] /Functions [ 1025 { mid1 } repeat ] >> def \
         << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function top >> shfill",
    );
    assert_eq!(stops.len(), 33);
}

/// Executable strings and keys other than names (#474): `cvx` makes a string executable, and
/// running it runs its text (PLRM 3rd ed. §3.3.1, `cvx`, `exec`); `load` takes any key (§8.2).
/// A program closes its shading dictionaries with an executable string (`>>` at Level 2 and up,
/// else a dictionary built with `counttomark`), and runs procedures it keeps under integer keys
/// through `stopped`.
#[test]
fn executable_strings_and_integer_keys() {
    let program = r##"%%BeginProlog
/ShadeKit 12 dict def ShadeKit begin
% A Level 1 way to make a dictionary of the pairs above a mark.
/pairs (counttomark 2 idiv dict begin { counttomark 0 eq { exit } if def } loop pop currentdict end) cvx def
/close /languagelevel where { pop languagelevel 2 ge } { false } ifelse { (>>) } { (pairs) } ifelse cvx def
/open /mark load def
/actions 3 dict def actions begin 0 { 0 1 0 setrgbcolor } def 1 { 1 0 0 setrgbcolor } def end
/act { actions 1 index known { actions begin load end stopped pop } { pop } ifelse } bind def
end
%%EndProlog
ShadeKit begin
open /ShadingType 3 /ColorSpace /DeviceRGB
  /Function open /FunctionType 2 /Domain [0 1] /C0 [1 1 0] /C1 [0 0.5 0] /N 1 close
  /Extend [true true] /Coords [50 50 0 50 50 40] close
gsave 10 10 80 80 rectclip shfill grestore
mark /Width 3 pairs /Width get 3 eq { 0 act 10 10 20 20 rectfill } if
2 act
end
(x) cvx xcheck (x) cvx cvlit xcheck not and { 50 50 10 10 rectfill } if
showpage"##;
    let r = open("Example Generator 1.0", program);
    let d = &r.document;
    let Some(Paint::Gradient(g)) = all(d).into_iter().find_map(|n| fill(&n).cloned()) else { panic!("no gradient") };
    assert_eq!(g.gradient.kind, vectorcraft_color::GradientKind::Radial);
    // `act` ran the procedure under key 0 (green); there is none under key 2.
    assert!(all(d).iter().any(|n| fill(n).and_then(Paint::color) == Some(Color::rgb(0.0, 1.0, 0.0))));
    assert_eq!(objects(d).len(), 3);
}

/// `restore` puts local VM back as it was at the `save` (PLRM 3rd ed., §3.7.3 "Save and
/// Restore"): dictionaries get back the entries they had, whatever changed them. A program that
/// keeps a count of the saves it has open in a dictionary, and refuses to go past a depth, reads
/// to its end only if each `restore` puts the count back (part of #505: files with many images,
/// each drawn between `save` and `restore`).
#[test]
fn restore_puts_dictionaries_back() {
    let r = read(
        "/Depth 2 dict def Depth /open 0 put \
         /enter { save Depth /open get 1 add dup 8 gt { rangecheck } if Depth exch /open exch put } def \
         1 1 100 { pop enter 0 0 1 1 rectfill restore } for Depth /open get 0 eq { 10 10 5 5 rectfill } if",
    );
    clean(&r);
    assert_eq!(objects(&r.document).len(), 101);
    // `def`, `store`, `put`, `undef` and dictionary `copy` are undone, newest first.
    super::tests::check(
        "/a 1 def /d 2 dict def d /k 1 put save /a 2 def /b 3 def d /k 2 put d /k undef 1 dict dup /z 9 put d copy pop \
         /a 4 store restore a 1 eq /b where not and d /k get 1 eq and d /z known not and",
    );
    // A save restored (itself, or through an outer one) is no longer valid: `invalidrestore`.
    super::tests::check("save dup restore { restore } stopped");
    super::tests::check("save save exch restore { restore } stopped");
    // Nor does a later `save` make it valid: an array keeps it, as `restore` leaves arrays alone.
    super::tests::check("/kept 1 array def kept 0 save put kept 0 get restore save pop { kept 0 get restore } stopped");
    // `cachestatus` gives a device's cache sizes; its last, the most bytes one cached glyph may
    // take, is positive (chapter 8), and programs divide by it.
    super::tests::check("cachestatus 7 1 roll 6 { pop } repeat 0 gt");
}

/// #3567: what a `filter` decodes counts against the memory budget, not just its input. A
/// small string that inflates to 16 MiB, decoded over and over (each result dropped), ends
/// the program; a single one does not.
#[test]
fn filter_output_counts_against_the_memory_budget() {
    fn hex(data: &[u8]) -> String {
        data.iter().map(|b| format!("{b:02x}")).collect()
    }
    let z = hex(&deflate(&vec![0u8; 16 << 20]));
    let once = import(&file("t", &format!("/z <{z}> def z /FlateDecode filter pop 0 0 1 1 rectfill"))).unwrap();
    assert!(once.warnings.iter().all(|w| !w.contains("memory")), "{:?}", once.warnings);
    let many = import(&file("t", &format!("/z <{z}> def 100 {{ z /FlateDecode filter pop }} repeat 0 0 1 1 rectfill")));
    let Err(err) = many else { panic!("the budget ends the program") };
    assert!(err.contains("too much memory"), "{err}");
}

/// A shading painted with `shfill` and not extended paints only between its ends: an axial one
/// between the lines through them across its axis, a radial one from a point over its circles
/// (PLRM 3rd ed. §4.9.3: `Extend` is `[false false]` by default). Extended both ways it paints
/// the whole clip.
#[test]
fn shadings_not_extended_paint_only_between_their_ends() {
    let shade = |kind: u8, coords: &str, extend: &str| {
        let r = read(&format!(
            "<< /ShadingType {kind} /ColorSpace /DeviceRGB /Coords [{coords}] {extend} \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill"
        ));
        let n = all(&r.document).into_iter().find(|n| matches!(fill(n), Some(Paint::Gradient(_)))).expect("a gradient fill");
        bounds(&n)
    };
    // Axial, from x 10 to 90 (and its reflection in y: the document's y runs down).
    let b = shade(2, "10 0 90 0", "");
    assert!(near(b, Rect::new(10.0, 0.0, 90.0, 100.0)), "{b:?}");
    let b = shade(2, "10 0 90 0", "/Extend [false true]");
    assert!(near(b, Rect::new(10.0, 0.0, 100.0, 100.0)), "{b:?}");
    let b = shade(2, "10 0 90 0", "/Extend [true true]");
    assert!(near(b, Rect::new(0.0, 0.0, 100.0, 100.0)), "{b:?}");
    // Radial from the centre point to a circle of radius 30.
    let b = shade(3, "50 50 0 50 50 30", "");
    assert!((b.width() - 60.0).abs() < 0.5 && (b.height() - 60.0).abs() < 0.5 && (b.center().x - 50.0).abs() < 0.5, "{b:?}");
    // Its circle is cut to a polygon whose sides lie within 0.01 pt of it, also for a large one.
    let r = read(
        "<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [50 50 0 50 50 45] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill",
    );
    let n = all(&r.document).into_iter().find(|n| matches!(fill(n), Some(Paint::Gradient(_)))).expect("a gradient fill");
    let NodeKind::Path { path, .. } = &n.kind else { panic!("{n:?}") };
    let ring: Vec<Point> = path.subpaths.iter().flat_map(|s| s.anchors.iter().map(|a| a.p)).collect();
    let centre = Point::new(50.0, 50.0);
    for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        assert!((a.distance(centre) - 45.0).abs() < 1e-6, "{a:?}");
        assert!(a.midpoint(*b).distance(centre) > 45.0 - 0.01, "{a:?} {b:?}");
    }
    // Stretched 4 times across and squashed to a quarter down (areas unchanged), the sides still
    // lie within 0.01 pt of the ellipse it becomes.
    let r = read(
        "50 50 translate 4 0.25 scale << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [0 0 0 0 0 10] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill",
    );
    let n = all(&r.document).into_iter().find(|n| matches!(fill(n), Some(Paint::Gradient(_)))).expect("a gradient fill");
    let NodeKind::Path { path, .. } = &n.kind else { panic!("{n:?}") };
    let sides = path.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>();
    // A side of a regular polygon in the circle lies 1 - cos(pi / sides) of the radius inside it;
    // stretched to 40 pt across, that is at most 0.01 pt.
    assert!(40.0 * (1.0 - (std::f64::consts::PI / sides as f64).cos()) <= 0.01 + 1e-9, "{sides} sides");
    let b = shade(3, "50 50 0 50 50 30", "/Extend [true true]");
    assert!(near(b, Rect::new(0.0, 0.0, 100.0, 100.0)), "{b:?}");

    // Axial along y, and extended at its start only.
    let b = shade(2, "0 20 0 70", "");
    assert!(near(b, Rect::new(0.0, 30.0, 100.0, 80.0)), "{b:?}");
    let b = shade(2, "10 0 90 0", "/Extend [true false]");
    assert!(near(b, Rect::new(0.0, 0.0, 90.0, 100.0)), "{b:?}");
    // Diagonal: from (60, 60) to (90, 90) it paints where x + y lies from 120 to 180, a strip
    // across the square's top-right corner whose own corners are cut off.
    let r = read(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [60 60 90 90] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill",
    );
    let n = all(&r.document).into_iter().find(|n| matches!(fill(n), Some(Paint::Gradient(_)))).expect("a gradient fill");
    assert!(near(bounds(&n), Rect::new(20.0, 0.0, 100.0, 80.0)), "{:?}", bounds(&n));
    let NodeKind::Path { path, .. } = &n.kind else { panic!("{n:?}") };
    for a in path.subpaths.iter().flat_map(|s| s.anchors.iter()) {
        // Back in PostScript's y-up space.
        let s = a.p.x + (100.0 - a.p.y);
        assert!((120.0 - 1e-6..=180.0 + 1e-6).contains(&s), "{a:?}");
    }
    // The current transformation turns the axis: rotated a quarter turn about the centre, an axis
    // from -40 to 40 along x runs up the page from y 10 to 90.
    let r = read(
        "50 50 translate 90 rotate << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [-40 0 40 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill",
    );
    let n = all(&r.document).into_iter().find(|n| matches!(fill(n), Some(Paint::Gradient(_)))).expect("a gradient fill");
    assert!(near(bounds(&n), Rect::new(0.0, 10.0, 100.0, 90.0)), "{:?}", bounds(&n));
    // Radial from a point off the circle's centre covers the hull of that point and the circle.
    let b = shade(3, "20 50 0 60 50 30", "");
    assert!((b.x0 - 20.0).abs() < 0.5 && (b.x1 - 90.0).abs() < 0.5 && (b.y0 - 20.0).abs() < 0.5 && (b.y1 - 80.0).abs() < 0.5, "{b:?}");
}

/// A radial shading between two circles paints a ring where they hold one another and their cone
/// where they don't, and goes on at each end it extends at (#14500): with `shfill`, and as the
/// pattern of a fill.
#[test]
fn a_radial_shading_between_two_circles_paints_only_its_circles() {
    // Whether the even-odd or non-zero path `n` holds point (`x`, `y`) of the page, y up.
    let holds = |n: &Node, (x, y): (f64, f64)| {
        let NodeKind::Path { path, rule, .. } = &n.kind else { panic!("{n:?}") };
        let turns = kurbo::Shape::winding(&path.to_bezpath(), Point::new(x, 100.0 - y));
        if *rule == FillRule::EvenOdd { turns % 2 != 0 } else { turns != 0 }
    };
    let (center, ring, out) = ((50.0, 50.0), (70.0, 50.0), (95.0, 50.0));
    for (coords, extend, painted, bare) in [
        ("50 50 10 50 50 30", "", &[ring][..], &[center, out][..]),
        ("50 50 30 50 50 10", "", &[ring], &[center, out]),
        ("50 50 10 50 50 30", "/Extend [true false]", &[ring, center], &[out]),
        ("50 50 10 50 50 30", "/Extend [false true]", &[ring, out], &[center]),
        ("50 50 30 50 50 10", "/Extend [true false]", &[ring, out], &[center]),
        ("50 50 0 50 50 30", "/Extend [true false]", &[ring, center], &[out]),
        ("50 50 0 50 50 30", "/Extend [false true]", &[ring, center, out], &[]),
        // Apart from each other: the cone runs on past the circles only where it extends.
        ("30 50 5 60 50 10", "", &[center], &[(20.0, 50.0), (50.0, 70.0), out]),
        ("30 50 5 60 50 10", "/Extend [false true]", &[center, out], &[(20.0, 50.0), (50.0, 70.0)]),
        ("30 50 5 60 50 10", "/Extend [true true]", &[center, out, (20.0, 50.0)], &[(50.0, 70.0)]),
    ] {
        let entries = format!("/Coords [{coords}] {extend}");
        let shading = format!(
            "<< /ShadingType 3 /ColorSpace /DeviceRGB {entries} /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill"
        );
        for program in [shading, format!("{} 0 0 100 100 rectfill", shading_pattern(3, &entries, "matrix"))] {
            let r = read(&program);
            let nodes = all(&r.document);
            // The clip at its ends, or the art itself.
            let clip = nodes.iter().find(|n| matches!(n.kind, NodeKind::Path { clipping: true, .. }));
            let art = nodes.iter().find(|n| matches!(fill(n), Some(Paint::Gradient(_)))).expect("a gradient fill");
            let area = clip.unwrap_or(art);
            let b = bounds(art);
            assert!(near(b.union(Rect::new(0.0, 0.0, 100.0, 100.0)), Rect::new(0.0, 0.0, 100.0, 100.0)), "{program}: past the page: {b:?}");
            for p in painted {
                assert!(holds(area, *p), "{program}: {p:?} is painted: {area:?}");
            }
            for p in bare {
                assert!(!holds(area, *p), "{program}: {p:?} is not painted: {area:?}");
            }
        }
    }
    // Inside as many clips as are kept, it is cut by those, and still paints only its ring.
    let r = read(
        "1 1 200 { pop 0 0 50 50 rectclip } for << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [50 25 5 50 25 20] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill",
    );
    let nodes = all(&r.document);
    let art = nodes.iter().find(|n| matches!(fill(n), Some(Paint::Gradient(_)))).expect("a gradient fill");
    assert!(holds(art, (35.0, 25.0)) && !holds(art, (10.0, 25.0)) && !holds(art, (48.0, 25.0)), "{art:?}");
    // A large circle is as exact as a small one: this one reaches 0.5 pt into the page, past a line
    // between points far apart on it.
    for (width, cut) in [("0.4", 0), ("0.6", 1)] {
        let r = read(&format!(
            "{} 0 50 {width} 0.1 rectfill 0 setgray 50 50 1 1 rectfill",
            shading_pattern(3, "/Coords [-1000000 50 1 -1000000 50 1000000.5]", "matrix")
        ));
        let (clips, art) = clips_and_art(&r);
        assert_eq!((clips.len(), art.len()), (cut, 2), "{width}: {:#?}", objects(&r.document));
    }
    // A thin strip along the edge of the page is painted; one that only touches the edge isn't there.
    for (start, strips) in [("99.98", 1), ("99.995", 1), ("100", 0)] {
        let r = read(&format!(
            "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [{start} 0 110 0] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill 0 setgray 50 50 1 1 rectfill"
        ));
        let nodes = all(&r.document);
        let found: Vec<_> = nodes.iter().filter(|n| matches!(fill(n), Some(Paint::Gradient(_)))).collect();
        assert_eq!(found.len(), strips, "{start}: {found:?}");
        assert!(found.iter().all(|n| (bounds(n).x0 - start.parse::<f64>().unwrap()).abs() < 1e-6), "{start}: {found:?}");
    }
    // Circles too large to outline leave it unbounded.
    let r = read(&format!("{} 0 0 100 100 rectfill", shading_pattern(3, "/Coords [0 0 1e200 0 0 2e200]", "matrix")));
    assert_eq!(objects(&r.document).len(), 1);
}

/// Sets the color to a shading pattern of `kind` from red to blue, placed by `matrix`.
fn shading_pattern(kind: u8, entries: &str, matrix: &str) -> String {
    format!(
        "<< /PatternType 2 /Shading << /ShadingType {kind} /ColorSpace /DeviceRGB {entries} \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> >> {matrix} makepattern setpattern"
    )
}

/// The clipping paths `r` holds, and its other art that isn't a group.
fn clips_and_art(r: &Imported) -> (Vec<Rect>, Vec<Node>) {
    let (clips, art): (Vec<_>, Vec<_>) = all(&r.document)
        .iter()
        .filter(|n| !matches!(n.kind, NodeKind::Group { .. }))
        .map(|n| (**n).clone())
        .partition(|n| matches!(n.kind, NodeKind::Path { clipping: true, .. }));
    (clips.iter().map(bounds).collect(), art)
}

/// A shading pattern that isn't extended paints a fill, a stroke and type only between its ends
/// too (#14500): the art keeps its shape and its gradient, in a clip at those ends.
#[test]
fn shading_patterns_not_extended_paint_only_between_their_ends() {
    let square = "10 10 80 80 rectfill";
    let stroked = "4 setlinewidth 10 10 80 80 rectstroke";
    let stroke_from_30_to_60 = "30 setlinewidth 10 50 moveto 90 50 lineto stroke";
    let typed = "/Helvetica findfont 60 scalefont setfont 5 30 moveto (HHH) show";
    let charpath = "/Helvetica findfont 60 scalefont setfont 5 30 moveto (HHH) false charpath fill";
    for art in [square, stroked, stroke_from_30_to_60, typed, charpath] {
        let (whole, plain) = clips_and_art(&read(&format!("{} {art}", shading_pattern(2, "/Coords [30 0 60 0] /Extend [true true]", "matrix"))));
        assert_eq!((whole.len(), plain.len()), (0, 1), "{art}: extended, it paints everything");
        // Which of its ends cut the art: both by default, or the one it doesn't extend past.
        for (extend, from, to) in
            [("", true, true), ("/Extend [false false]", true, true), ("/Extend [true false]", false, true), ("/Extend [false true]", true, false)]
        {
            let r = read(&format!("{} {art}", shading_pattern(2, &format!("/Coords [30 0 60 0] {extend}"), "matrix")));
            let (clips, drawn) = clips_and_art(&r);
            let ([clip], [n]) = (clips.as_slice(), drawn.as_slice()) else {
                panic!("{art} {extend}: one object in one clip: {:#?}", objects(&r.document))
            };
            assert_eq!((&n.kind, &n.appearance), (&plain[0].kind, &plain[0].appearance), "{art} {extend}: the object is the same");
            let reach = n.visual_bounds().unwrap();
            assert!(if from { (clip.x0 - 30.0).abs() < 1e-6 } else { clip.x0 < reach.x0 }, "{art} {extend}: {clip:?}");
            assert!(if to { (clip.x1 - 60.0).abs() < 1e-6 } else { clip.x1 > reach.x1 }, "{art} {extend}: {clip:?}");
            assert!(clip.y0 < reach.y0 && clip.y1 > reach.y1, "{art} {extend}: only the ends cut it: {clip:?}");
        }
    }
    // Along the pattern's own axis: here down the page, at an end that a slanted space tilts.
    let r = read(&format!("{} {square}", shading_pattern(2, "/Coords [0 0 1 0]", "[0 30 50 10 0 40]")));
    let clip = all(&r.document).into_iter().find(|n| matches!(n.kind, NodeKind::Path { clipping: true, .. })).expect("a clip");
    let NodeKind::Path { path, .. } = &clip.kind else { panic!("{clip:?}") };
    let corners: Vec<Point> = path.subpaths.iter().flat_map(|s| s.anchors.iter().map(|a| a.p)).collect();
    assert_eq!(corners.len(), 4);
    // In the document (y down) its ends are the lines y = 60 - x / 5 and y = 30 - x / 5.
    assert!(corners.iter().all(|p| [60.0, 30.0].iter().any(|y| (p.y - (y - p.x / 5.0)).abs() < 1e-6)), "{corners:?}");
    // A line that a stretched space makes wider one way than the other is an outline, cut the same.
    let r = read(&format!(
        "{} 1 4 scale 8 setlinewidth 10 5 moveto 50 20 lineto 90 5 lineto stroke",
        shading_pattern(2, "/Coords [30 0 60 0]", "matrix")
    ));
    let (clips, art) = clips_and_art(&r);
    let ([clip], [outline]) = (clips.as_slice(), art.as_slice()) else { panic!("{:#?}", objects(&r.document)) };
    assert!((clip.x0 - 30.0).abs() < 1e-6 && (clip.x1 - 60.0).abs() < 1e-6, "{clip:?}");
    assert!(matches!(fill(outline), Some(Paint::Gradient(_))), "{outline:?}");
    // An entry of `Coords` that isn't a number is no part of its ends, as it is none of the gradient.
    let r = read(&format!("{} {square}", shading_pattern(2, "/Coords [30 0 /a /b /c /d 60 0]", "matrix")));
    let (clips, _) = clips_and_art(&r);
    let [clip] = clips.as_slice() else { panic!("{clips:?}") };
    assert!((clip.x0 - 30.0).abs() < 1e-6 && (clip.x1 - 60.0).abs() < 1e-6, "{clip:?}");
    // From a point to a circle it paints the circle.
    let r = read(&format!("{} {square}", shading_pattern(3, "/Coords [50 50 0 50 50 30]", "matrix")));
    let (clips, _) = clips_and_art(&r);
    assert_eq!(clips.len(), 1);
    assert!((clips[0].width() - 60.0).abs() < 0.5 && (clips[0].height() - 60.0).abs() < 0.5, "{clips:?}");
}

/// Art outside the ends of a shading pattern isn't drawn, art inside them needs no clip of its
/// own, and a stroke of another color on the art stays whole.
#[test]
fn the_ends_of_a_shading_pattern_cut_nothing_else() {
    let pattern = shading_pattern(2, "/Coords [30 0 60 0]", "matrix");
    for art in
        ["70 10 20 80 rectfill", "2 setlinewidth 80 10 moveto 80 90 lineto stroke", "/Helvetica findfont 12 scalefont setfont 80 30 moveto (H) show"]
    {
        assert_eq!(objects(&read(&format!("{pattern} {art} 0 setgray 0 0 5 5 rectfill")).document).len(), 1, "{art}");
    }
    for art in ["40 10 10 80 rectfill", "30 10 30 80 rectfill"] {
        let (clips, art) = clips_and_art(&read(&format!("{pattern} {art}")));
        assert_eq!((clips.len(), art.len()), (0, 1), "it lies between the ends");
    }
    // Ends around the whole page still cut art that reaches past it.
    let (clips, _) = clips_and_art(&read(&format!("{} 90 10 30 80 rectfill", shading_pattern(2, "/Coords [0 0 110 0]", "matrix"))));
    let [clip] = clips.as_slice() else { panic!("{clips:?}") };
    assert!((clip.x1 - 110.0).abs() < 1e-6, "{clip:?}");
    let r = read(&format!("{pattern} 10 10 moveto 90 10 lineto 90 90 lineto closepath gsave fill grestore 0 setgray 6 setlinewidth stroke"));
    let o = objects(&r.document);
    let [filled, stroked] = o.as_slice() else { panic!("{o:#?}") };
    assert!(matches!(filled.kind, NodeKind::Group { clip: true, .. }), "{filled:?}");
    assert!(stroke(stroked).is_some(), "the stroke is not in the clip: {stroked:?}");
}

/// A gradient that lies off the page and the art paints none of it.
#[test]
fn art_in_a_gradient_off_the_page_is_not_drawn() {
    for entries in ["/Coords [300 0 400 0]", "/Coords [-400 0 -300 0]"] {
        let pattern = shading_pattern(2, entries, "matrix");
        for art in
            ["10 10 80 80 rectfill", "4 setlinewidth 10 10 80 80 rectstroke", "/Helvetica findfont 12 scalefont setfont 10 30 moveto (Hi) show"]
        {
            let r = read(&format!("{pattern} {art} 0 setgray 0 0 5 5 rectfill"));
            assert_eq!(objects(&r.document).len(), 1, "{entries} {art}: the square alone");
        }
    }
}

/// A program can change a shading it has painted with and set the pattern again: the art painted
/// next is cut at the new ends.
#[test]
fn a_changed_shading_cuts_at_its_new_ends() {
    let r = read(
        "/s << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [10 0 30 0] /Extend [false false] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> def \
         /p { << /PatternType 2 /Shading s >> matrix makepattern setpattern } def \
         p 5 10 90 10 rectfill s /Coords [60 0 80 0] put p 5 30 90 10 rectfill s /Extend get 1 true put p 5 50 90 10 rectfill",
    );
    let (clips, art) = clips_and_art(&r);
    assert_eq!((clips.len(), art.len()), (3, 3), "{:#?}", objects(&r.document));
    for (clip, (from, to)) in clips.iter().zip([(10.0, Some(30.0)), (60.0, Some(80.0)), (60.0, None)]) {
        assert!((clip.x0 - from).abs() < 1e-6, "{clip:?} from {from}");
        assert!(to.map_or(clip.x1 > 95.0, |to| (clip.x1 - to).abs() < 1e-6), "{clip:?} to {to:?}");
    }
    // The gradient `grestore` brings back has the ends it was set with.
    for change in ["s /Coords [60 0 80 0] put", "s /Coords get dup 0 60 put 2 80 put"] {
        let r = read(&format!(
            "/s << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [10 0 30 0] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> def \
             /p {{ << /PatternType 2 /Shading s >> matrix makepattern setpattern }} def \
             p gsave {change} p 5 10 90 10 rectfill grestore 5 30 90 10 rectfill"
        ));
        let (clips, _) = clips_and_art(&r);
        let [new, old] = clips.as_slice() else { panic!("{change}: {clips:?}") };
        assert!((new.x0 - 60.0).abs() < 1e-6 && (new.x1 - 80.0).abs() < 1e-6, "{change}: {new:?}");
        assert!((old.x0 - 10.0).abs() < 1e-6 && (old.x1 - 30.0).abs() < 1e-6, "{change}: {old:?}");
    }
}

/// Art painted with a shading pattern in a row shares the clip at its ends: a fill and a stroke of
/// one path stay one object, and the glyphs of a Type 3 font one group.
#[test]
fn art_in_one_shading_pattern_shares_the_clip_at_its_ends() {
    let pattern = shading_pattern(2, "/Coords [30 0 60 0]", "matrix");
    let r = read(&format!("{pattern} 10 10 moveto 90 10 lineto 90 90 lineto closepath gsave fill grestore 6 setlinewidth stroke"));
    let (clips, art) = clips_and_art(&r);
    assert_eq!((clips.len(), art.len()), (1, 1), "{:#?}", objects(&r.document));
    assert!(fill(&art[0]).is_some() && stroke(&art[0]).is_some());
    let font = "/T3 << /FontType 3 /FontMatrix [0.001 0 0 0.001 0 0] /FontBBox [0 0 1000 1000] /Encoding 256 array \
                /BuildGlyph { pop pop 1000 0 0 0 1000 1000 setcachedevice 0 0 900 900 rectfill } >> \
                dup /Encoding get 0 1 255 { 1 index exch /a put } for pop definefont pop /T3 findfont 20 scalefont setfont";
    // The first glyph and the last reach past the ends; the one between them doesn't.
    let r = read(&format!("{font} {pattern} 15 30 moveto (abc) show"));
    let o = objects(&r.document);
    let [clipped] = o.as_slice() else { panic!("{o:#?}") };
    let [_, glyphs] = clipped.children().expect("a clipping group").as_slice() else { panic!("{clipped:#?}") };
    assert_eq!((glyphs.name.as_deref(), glyphs.children().map(Vec::len)), (Some("abc"), Some(3)));
    // Each glyph draws a black bar too, which the ends of the gradient don't cut.
    let barred =
        font.replace("setcachedevice 0 0 900 900 rectfill", "pop pop pop pop setcharwidth 0 0 900 900 rectfill 0 setgray 0 0 900 100 rectfill");
    let (_, art) = clips_and_art(&read(&format!("{barred} {pattern} 15 30 moveto (abc) show")));
    assert_eq!(art.len(), 6);
    let o = objects(&read(&format!("{barred} {pattern} 15 30 moveto (abc) show")).document);
    assert_eq!(o.iter().filter(|n| fill(n).is_some_and(|p| matches!(p, Paint::Solid { .. }))).count(), 3, "the bars are in no clip: {o:#?}");
    // The same when the other color is on type.
    let lettered = font.replace(
        "setcachedevice 0 0 900 900 rectfill",
        "pop pop pop pop setcharwidth 0 0 900 900 rectfill 0 setgray /Helvetica findfont 900 scalefont setfont 0 0 moveto (H) show",
    );
    let o = objects(&read(&format!("{lettered} {pattern} 15 30 moveto (abc) show")).document);
    assert_eq!(o.iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).count(), 3, "the letters are in no clip: {o:#?}");
    // And when it is another gradient of the same colors, or an image mask.
    let elsewhere = shading_pattern(2, "/Coords [0 0 200 0] /Extend [true true]", "matrix");
    let o = objects(&read(&format!("{} {pattern} 15 30 moveto (abc) show", lettered.replace("0 setgray", &elsewhere))).document);
    assert_eq!(o.iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).count(), 3, "the letters are in no clip: {o:#?}");
    // Also when the glyph shows it before it paints in the string's own gradient. Only the last glyph
    // is cut, so all that is cut is in one clip.
    let shown = format!("gsave {elsewhere} /Helvetica findfont 900 scalefont setfont 0 0 moveto (H) show grestore 0 0 900 900 rectfill");
    let first = font.replace("setcachedevice 0 0 900 900 rectfill", &format!("pop pop pop pop setcharwidth {shown}"));
    let o = objects(&read(&format!("{first} {pattern} 35 30 moveto (ab) show")).document);
    assert_eq!(o.iter().filter(|n| matches!(n.kind, NodeKind::Text(_))).count(), 2, "the letters are in no clip: {o:#?}");
    let clipped: Vec<_> = o.iter().filter(|n| matches!(n.kind, NodeKind::Group { clip: true, .. })).collect();
    let [clipped] = clipped.as_slice() else { panic!("one clip: {o:#?}") };
    let [ends, last] = clipped.children().expect("a clipping group").as_slice() else { panic!("{clipped:#?}") };
    let (ends, b) = (bounds(ends), bounds(last));
    assert!((ends.x0 - 30.0).abs() < 1e-6 && (ends.x1 - 60.0).abs() < 1e-6, "{ends:?}");
    assert!((b.x0 - 55.0).abs() < 1e-6 && (b.x1 - 73.0).abs() < 1e-6, "the last glyph's square alone is in it: {last:#?}");
    let masked = barred.replace("0 0 900 100 rectfill", "900 100 scale 8 1 true [8 0 0 1 0 0] <aa> imagemask");
    let o = objects(&read(&format!("{masked} {pattern} 15 30 moveto (abc) show")).document);
    assert_eq!(o.iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).count(), 3, "the masks are in no clip: {o:#?}");
}

fn kshow_type3_font(shown: &str) -> String {
    format!(
        "/T3 << /FontType 3 /FontMatrix [1 0 0 1 0 0] /FontBBox [0 0 20 20] /Encoding 256 array \
             /BuildChar {{ exch pop 30 0 setcharwidth {shown} {{ 0 0 20 20 rectfill }} if }} >> \
             dup /Encoding get 0 1 255 {{ 1 index exch /a put }} for pop definefont pop /T3 findfont setfont"
    )
}

/// Art drawn by `kshow`'s procedure goes after the Type 3 glyph group.
#[test]
fn art_a_kshow_procedure_draws_stays_out_of_the_group_of_type3_glyphs() {
    let all_shown = kshow_type3_font("pop true");
    let r = read(&format!("{all_shown} 30 30 moveto {{ pop pop currentpoint 2 2 rectfill }} (abc) kshow"));
    let o = objects(&r.document);
    let [glyphs, first, second] = o.as_slice() else { panic!("{o:#?}") };
    assert_eq!((glyphs.name.as_deref(), glyphs.children().map(Vec::len)), (Some("abc"), Some(3)), "{o:#?}");
    assert_eq!([first, second].map(|n| bounds(n).width()), [2.0, 2.0], "{o:#?}");
    assert!(bounds(first).x0 < bounds(second).x0, "in the order drawn: {o:#?}");

    // A stroke along a path just filled joins the fill, but not between a glyph and the procedure.
    let stroked = all_shown.replace("rectfill", "rectstroke");
    for (font, art, glyphs_filled) in [(&all_shown, "30 30 20 20 rectstroke", true), (&stroked, "60 30 20 20 rectfill", false)] {
        let r = read(&format!("{font} 30 30 moveto {{ pop pop {art} }} (ab) kshow"));
        let o = objects(&r.document);
        let [glyphs, drawn] = o.as_slice() else { panic!("{art}: {o:#?}") };
        let glyphs: Vec<_> = glyphs.children().expect("a group").iter().map(|n| (fill(n).is_some(), stroke(n).is_some())).collect();
        assert_eq!(glyphs, [(glyphs_filled, !glyphs_filled); 2], "{art}: {o:#?}");
        assert_eq!((fill(drawn).is_some(), stroke(drawn).is_some()), (!glyphs_filled, glyphs_filled), "{art}: {o:#?}");
    }

    let only_a = kshow_type3_font("97 eq");
    for show in ["(a) show", "{ pop pop 5 0 rmoveto } (ab) kshow"] {
        let r = read(&format!("{only_a} 30 30 moveto {show} 30 30 20 20 rectstroke"));
        let o = objects(&r.document);
        let [joined] = o.as_slice() else { panic!("{show}: the stroke joins the glyph: {o:#?}") };
        assert!(fill(joined).is_some() && stroke(joined).is_some(), "{show}: {o:#?}");
    }
    let r = read(&format!("{only_a} 30 30 moveto {{ pop pop -30 0 rmoveto 100 100 2 2 rectfill }} (ba) kshow 30 30 20 20 rectstroke"));
    let o = objects(&r.document);
    let [glyph, square, line] = o.as_slice() else { panic!("{o:#?}") };
    assert_eq!([glyph, square, line].map(|n| bounds(n).width()), [20.0, 2.0, 20.0], "{o:#?}");
    assert_eq!([glyph, square, line].map(|n| stroke(n).is_some()), [false, false, true], "{o:#?}");

    let r = read(&format!("{only_a} 30 30 moveto {{ {{ pop pop 1 (a) add }} (aa) kshow }} stopped {{ 30 30 20 20 rectstroke }} if"));
    let o = objects(&r.document);
    let [joined] = o.as_slice() else { panic!("the stroke joins the glyph: {o:#?}") };
    assert!(fill(joined).is_some() && stroke(joined).is_some(), "{joined:#?}");

    let r = read(&format!("{only_a} 30 30 moveto {{ {{ pop pop 70 70 2 2 rectfill 1 (a) add }} (ab) kshow }} stopped {{ 70 70 2 2 rectstroke }} if"));
    let o = objects(&r.document);
    let [_, square, line] = o.as_slice() else { panic!("{o:#?}") };
    assert!(fill(square).is_some() && stroke(square).is_none(), "{square:#?}");
    assert!(fill(line).is_none() && stroke(line).is_some(), "{line:#?}");
}

#[test]
fn a_clip_repeated_during_or_after_kshow_can_leave_an_unpainted_path() {
    let around = "newpath -500 -500 moveto 500 -500 lineto 500 500 lineto -500 500 lineto clip";
    let all_shown = kshow_type3_font("pop true");
    let only_a = kshow_type3_font("97 eq");
    // The second square prevents a repeat of the first run's clip.
    for (font, inside, after, glyph_count, unpainted_count) in
        [(&all_shown, around, "", 3, 0), (&only_a, around, "", 2, 1), (&only_a, "", around, 2, 1)]
    {
        let r =
            read(&format!("{font} gsave 30 30 moveto {{ pop pop 70 70 2 2 rectfill {around} {inside} 60 30 moveto }} (aab) kshow {after} grestore"));
        let o = objects(&r.document);
        let [glyphs, first, second, unpainted @ ..] = o.as_slice() else { panic!("{o:#?}") };
        assert_eq!(glyphs.children().map(Vec::len), Some(glyph_count), "{o:#?}");
        assert_eq!([first, second].map(|n| bounds(n).width()), [2.0, 2.0], "{o:#?}");
        assert_eq!(unpainted.len(), unpainted_count, "{o:#?}");
        if let [node] = unpainted {
            let NodeKind::Path { path, clipping: false, .. } = &node.kind else { panic!("{node:#?}") };
            let [subpath] = path.subpaths.as_slice() else { panic!("{node:#?}") };
            assert!(!subpath.closed && node.appearance.items.is_empty(), "{node:#?}");
        }
    }
}

#[test]
fn a_kshow_clip_change_keeps_type3_glyphs_separate_and_the_marker_last() {
    let font = kshow_type3_font("pop true");
    let r = read(&format!("{font} 30 30 moveto {{ pop pop currentpoint 55 20 40 70 rectclip moveto 85 70 2 2 rectfill }} (ab) kshow"));
    let o = objects(&r.document);
    let [first, group] = o.as_slice() else { panic!("{o:#?}") };
    let NodeKind::Group { children, clip: true } = &group.kind else { panic!("{group:#?}") };
    let [mask, second, marker] = children.as_slice() else { panic!("{group:#?}") };
    assert!(matches!(mask.kind, NodeKind::Path { clipping: true, .. }), "{mask:#?}");
    assert!([first, second, marker].iter().all(|n| matches!(n.kind, NodeKind::Path { clipping: false, .. }) && fill(n).is_some()), "{o:#?}");
    assert_eq!([first, second, marker].map(|n| bounds(n).x0), [30.0, 60.0, 85.0], "{o:#?}");
}

/// Each letter keeps its paint. The gradient cuts only the letter painted with it.
#[test]
fn a_color_set_by_kshow_cuts_no_type_shown_before_it() {
    let set = "/Helvetica findfont 40 scalefont setfont 10 30 moveto";
    let (off, across) = (shading_pattern(2, "/Coords [300 0 400 0]", "matrix"), shading_pattern(2, "/Coords [30 0 60 0]", "matrix"));
    let (clips, art) = clips_and_art(&read(&format!("0 setgray {set} {{ pop pop {off} }} (HH) kshow")));
    assert_eq!((clips.len(), art.len()), (0, 1), "black type");
    let (clips, art) = clips_and_art(&read(&format!("{across} {set} {{ pop pop 0 setgray }} (HH) kshow")));
    assert_eq!((clips.len(), art.len()), (1, 2), "one gradient letter and one black letter");
    let extended = shading_pattern(2, "/Coords [30 0 60 0] /Extend [true true]", "matrix");
    let (clips, art) = clips_and_art(&read(&format!("{across} {set} {{ pop pop {extended} }} (HH) kshow")));
    assert_eq!((clips.len(), art.len()), (1, 2), "only the first gradient letter is clipped");
}

/// The background of a shading pattern shows past the ends it doesn't extend at (PLRM 3rd ed.
/// §4.9.3), as part of the gradient. An extended one leaves none of it to see.
#[test]
fn the_background_of_a_shading_pattern_shows_past_its_ends() {
    let (red, blue, green) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]);
    let color = |g: &GradientPaint, x: f64| {
        let t = g.geom.expect("placed").param_at(g.gradient.kind, Point::new(x, 50.0));
        g.gradient.sample(t.clamp(0.0, 1.0) as f32).0.to_rgb()
    };
    // Where it shows, and points between its ends.
    let axial = [31.0, 45.0, 52.0, 59.0];
    for (kind, entries, at, between) in [
        (2, "/Coords [30 0 60 0]", [(5.0, green), (29.0, green), (61.0, green), (95.0, green)], axial),
        (2, "/Coords [30 0 60 0] /Extend [true false]", [(5.0, red), (29.0, red), (61.0, green), (95.0, green)], axial),
        (2, "/Coords [30 0 60 0] /Extend [false true]", [(5.0, green), (29.0, green), (61.0, blue), (95.0, blue)], axial),
        (2, "/Coords [30 0 60 0] /Extend [true true]", [(5.0, red), (29.0, red), (61.0, blue), (95.0, blue)], axial),
        (3, "/Coords [50 50 0 50 50 30]", [(5.0, green), (19.0, green), (81.0, green), (95.0, green)], axial),
        // One that shrinks to a point, rings, and a ring off center.
        (3, "/Coords [50 50 30 50 50 0]", [(5.0, green), (19.0, green), (81.0, green), (95.0, green)], axial),
        (3, "/Coords [50 50 10 50 50 30]", [(19.0, green), (41.0, green), (50.0, green), (95.0, green)], [21.0, 31.0, 62.0, 79.0]),
        (3, "/Coords [50 50 30 50 50 10]", [(19.0, green), (41.0, green), (50.0, green), (95.0, green)], [21.0, 31.0, 62.0, 79.0]),
        (3, "/Coords [50 50 10 50 50 30] /Extend [true false]", [(19.0, green), (41.0, red), (50.0, red), (95.0, green)], [21.0, 31.0, 62.0, 79.0]),
        (3, "/Coords [50 50 10 50 50 30] /Extend [false true]", [(19.0, blue), (41.0, green), (50.0, green), (95.0, blue)], [21.0, 31.0, 62.0, 79.0]),
        (3, "/Coords [40 50 5 50 50 30]", [(19.0, green), (36.0, green), (44.0, green), (81.0, green)], [21.0, 34.0, 46.0, 79.0]),
    ] {
        let r = read(&format!("{} 0 0 100 100 rectfill", shading_pattern(kind, &format!("{entries} /Background [0 1 0]"), "matrix")));
        let (clips, art) = clips_and_art(&r);
        assert_eq!((clips.len(), art.len()), (0, 1), "{entries}: nothing is cut");
        let Some(Paint::Gradient(g)) = fill(&art[0]) else { panic!("{art:?}") };
        for (x, want) in at {
            assert_eq!(color(g, x), want, "{entries} at {x}");
        }
        // Between its ends it is as it is without a background.
        let r = read(&format!("{} 0 0 100 100 rectfill", shading_pattern(kind, &format!("{entries} /Extend [true true]"), "matrix")));
        let Some(Paint::Gradient(plain)) = all(&r.document).iter().find_map(|n| fill(n).cloned()) else { panic!("no gradient") };
        for x in between {
            let (got, want) = (color(g, x), color(&plain, x));
            for (a, b) in got.iter().zip(want) {
                assert!((a - b).abs() < 0.01, "{entries} at {x}: {got:?} for {want:?}");
            }
        }
    }
}

/// A background that isn't a color of the shading's space is left out, and the file still opens.
#[test]
fn a_shading_pattern_with_a_wrong_background_opens_without_it() {
    for background in ["[1]", "[1 /x 0 0]"] {
        let r = read(&format!("{} 10 10 80 80 rectfill", shading_pattern(2, &format!("/Coords [30 0 60 0] /Background {background}"), "matrix")));
        let (clips, art) = clips_and_art(&r);
        assert_eq!((clips.len(), art.len()), (1, 1), "{background}");
    }
    // One whose tint transform takes the program's own operands and fails leaves them, and the next
    // error is told as its own.
    let r = read(
        "10 10 80 80 << /PatternType 2 /Shading << /ShadingType 2 /Coords [30 0 60 0] /Background [1 1] \
         /ColorSpace [/DeviceN [/A /B] /DeviceRGB { dup 0.9 gt { pop pop pop pop (x) 1 add } { 0 } ifelse }] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0] /C1 [0.5 0.5] /N 1 >> >> >> matrix makepattern setpattern rectfill 1 0 div",
    );
    let (clips, art) = clips_and_art(&r);
    assert_eq!((clips.len(), art.len()), (1, 1));
    assert!(near(bounds(&art[0]), Rect::new(10.0, 10.0, 90.0, 90.0)), "{:?}", art[0]);
    assert!(r.warnings.iter().any(|w| w.contains("undefinedresult in `div`")), "{:?}", r.warnings);
}

/// A sampled function of one input in an axial shading: interpolated linearly, its gradient has a
/// stop at every sample (exact, not sampled evenly); with `Order 3` it is a cubic through the
/// samples (PLRM 3rd ed. §3.10.1, Table 3.36), kept in its range.
#[test]
fn sampled_functions_interpolate_linearly_or_by_cubics() {
    let shading = |order: &str| {
        let r = read(&format!(
            "<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 100 0] /Function << /FunctionType 0 /Domain [0 1] \
             /Range [0 1] /Size [4] /BitsPerSample 8 {order} /DataSource <00ffff00> >> >> shfill"
        ));
        let Some(Paint::Gradient(g)) = all(&r.document).into_iter().find_map(|n| fill(&n).cloned()) else { panic!("no gradient") };
        g.gradient.stops.iter().map(|s| (s.offset, s.color.to_rgb_uncalibrated()[0])).collect::<Vec<_>>()
    };
    let linear = shading("");
    assert_eq!(linear.len(), 4, "{linear:?}");
    for ((t, v), (et, ev)) in linear.iter().zip([(0.0, 0.0), (1.0 / 3.0, 1.0), (2.0 / 3.0, 1.0), (1.0, 0.0)]) {
        assert!((t - et).abs() < 1e-4 && (v - ev).abs() < 1e-3, "{linear:?}");
    }
    // Sampled evenly; at 3/32 (0.28 of the way from the first sample to the second) the cubic
    // through 0, 0, 1 and 1 (the first sample repeated before it) is 0.237, where a straight line
    // would be 0.281. Between the two white samples it would overshoot past 1, and is kept at 1.
    let cubic = shading("/Order 3");
    let at = |t: f32| cubic.iter().find(|s| (s.0 - t).abs() < 1e-4).map(|s| s.1);
    assert!(at(3.0 / 32.0).is_some_and(|v| (v - 0.237).abs() < 0.01), "{cubic:?}");
    assert!(cubic.iter().all(|s| (0.0..=1.0).contains(&s.1)), "{cubic:?}");
    assert!(cubic.iter().any(|s| s.1 == 1.0), "{cubic:?}");
}

/// A Type 3 radial shading whose start circle is larger than its end circle (`r0 > r1`) uses the
/// outer circle for its gradient extent and `shading_extent`, places the focal point at the cone
/// apex when off-center with a non-zero inner radius, and orders stops monotonically from inner
/// (`t = 1`) to outer (`t = 0`), including stitched hard color transitions.
#[test]
fn decreasing_radial_shading_uses_outer_extent_cone_apex_and_monotonic_stops() {
    // 1. Circle (50, 50, r=30) shrinking to point (50, 50, r=0), unextended.
    let r = read(
        "<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [50 50 30 50 50 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill",
    );
    let n = all(&r.document).into_iter().find(|n| matches!(fill(n), Some(Paint::Gradient(_)))).expect("a gradient fill");
    let b = bounds(&n);
    assert!((b.width() - 60.0).abs() < 0.5 && (b.height() - 60.0).abs() < 0.5 && (b.center().x - 50.0).abs() < 0.5, "extent {b:?}");
    let Some(Paint::Gradient(g)) = fill(&n) else { panic!("expected gradient fill") };
    let geom = g.geom.as_ref().expect("radial geom");
    assert!((geom.start.distance(Point::new(50.0, 50.0))) < 1e-4, "start {:?}", geom.start);
    assert!((geom.end.distance(geom.start) - 30.0).abs() < 1e-4, "radius {:?}", geom.end);
    assert_eq!(g.gradient.stops.len(), 2);
    assert!((g.gradient.stops[0].offset - 0.0).abs() < 1e-4 && g.gradient.stops[0].color.to_rgb_uncalibrated()[2] > 0.99);
    assert!((g.gradient.stops[1].offset - 1.0).abs() < 1e-4 && g.gradient.stops[1].color.to_rgb_uncalibrated()[0] > 0.99);

    // 2. Non-concentric decreasing shading: outer (50, 50, r=40), inner (60, 50, r=10).
    // Cone apex = (60, 50) + (10, 0) * (10 / 30) = (63.3333..., 50); stops run from 0.25 to 1.0.
    let r = read(
        "<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [50 50 40 60 50 10] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill",
    );
    let Some(Paint::Gradient(g)) = all(&r.document).into_iter().find_map(|n| fill(&n).cloned()) else { panic!("no gradient") };
    let geom = g.geom.as_ref().expect("radial geom");
    assert!((geom.start.distance(Point::new(50.0, 50.0))) < 1e-4, "start {:?}", geom.start);
    assert!((geom.end.distance(geom.start) - 40.0).abs() < 1e-4, "radius {:?}", geom.end);
    let focal = geom.focal_point();
    assert!((focal.x - (60.0 + 10.0 / 3.0)).abs() < 1e-3 && (focal.y - 50.0).abs() < 1e-3, "focal {focal:?}");
    assert_eq!(g.gradient.stops.len(), 2);
    assert!((g.gradient.stops[0].offset - 0.25).abs() < 1e-4 && g.gradient.stops[0].color.to_rgb_uncalibrated()[2] > 0.99);
    assert!((g.gradient.stops[1].offset - 1.0).abs() < 1e-4 && g.gradient.stops[1].color.to_rgb_uncalibrated()[0] > 0.99);

    // 3. Stitched decreasing shading: red on t in [0, 0.5) (outer), blue on t in [0.5, 1] (inner).
    // In monotonic outer-going order, stops at 0.5 must place blue (inner side) ahead of red (outer side).
    let r = read(
        "<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [50 50 40 50 50 0] \
         /Function << /FunctionType 3 /Domain [0 1] /Bounds [0.5] /Encode [0 1 0 1] \
           /Functions [ \
             << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [1 0 0] /N 1 >> \
             << /FunctionType 2 /Domain [0 1] /C0 [0 0 1] /C1 [0 0 1] /N 1 >> \
           ] >> >> shfill",
    );
    let Some(Paint::Gradient(g)) = all(&r.document).into_iter().find_map(|n| fill(&n).cloned()) else { panic!("no gradient") };
    let stops: Vec<(f32, [f32; 3])> = g.gradient.stops.iter().map(|s| (s.offset, s.color.to_rgb_uncalibrated())).collect();
    assert_eq!(stops.len(), 4, "{stops:?}");
    assert!((stops[0].0 - 0.0).abs() < 1e-4 && stops[0].1[2] > 0.99, "{stops:?}");
    assert!((stops[1].0 - 0.5).abs() < 1e-4 && stops[1].1[2] > 0.99, "{stops:?}");
    assert!((stops[2].0 - 0.5).abs() < 1e-4 && stops[2].1[0] > 0.99, "{stops:?}");
    assert!((stops[3].0 - 1.0).abs() < 1e-4 && stops[3].1[0] > 0.99, "{stops:?}");
}

/// The first gradient fill `program` paints, and the bounds of the art it fills.
fn shaded(program: &str) -> (GradientPaint, Rect) {
    let r = read(program);
    let n = all(&r.document).into_iter().find(|n| matches!(fill(n), Some(Paint::Gradient(_)))).expect("a gradient fill");
    let Some(Paint::Gradient(g)) = fill(&n) else { panic!("{n:?}") };
    ((**g).clone(), bounds(&n))
}

/// The coordinates of an axial shading are its two points (`[x0 y0 x1 y1]`), not a radial one's
/// circles: the gradient runs from the first point to the second.
#[test]
fn an_axial_shading_runs_between_its_two_points() {
    let (g, _) = shaded(
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [10 20 90 70] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill",
    );
    let geom = g.geom.expect("a placed gradient");
    // The document's y runs down from the top of the 100 pt page.
    assert!(geom.start.distance(Point::new(10.0, 80.0)) < 1e-6, "{geom:?}");
    assert!(geom.end.distance(Point::new(90.0, 30.0)) < 1e-6, "{geom:?}");
}

/// The circles of a radial shading come in either order: drawn from its outer circle inwards with
/// its colors turned around, it gives the gradient and the painted area it gives from its inner
/// circle outwards.
#[test]
fn a_radial_shading_reads_the_same_from_either_circle() {
    // Red to blue over the first quarter from the inner circle, then green.
    let outwards = "/Bounds [0.25] /Encode [0 1 0 1] /Functions [ \
        << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> \
        << /FunctionType 2 /Domain [0 1] /C0 [0 1 0] /C1 [0 1 0] /N 1 >> ]";
    let inwards = "/Bounds [0.75] /Encode [0 1 0 1] /Functions [ \
        << /FunctionType 2 /Domain [0 1] /C0 [0 1 0] /C1 [0 1 0] /N 1 >> \
        << /FunctionType 2 /Domain [0 1] /C0 [0 0 1] /C1 [1 0 0] /N 1 >> ]";
    let shade = |from: &str, to: &str, function: &str| {
        shaded(&format!(
            "<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [{from} {to}] \
             /Function << /FunctionType 3 /Domain [0 1] {function} >> >> shfill"
        ))
    };
    // A point at the center, a point off it, a point outside the circle, and a ring off center.
    for (inner, outer) in [("50 50 0", "50 50 40"), ("60 50 0", "50 50 40"), ("5 50 0", "60 50 30"), ("60 50 10", "50 50 40")] {
        let ((a, a_area), (b, b_area)) = (shade(inner, outer, outwards), shade(outer, inner, inwards));
        let (ga, gb) = (a.geom.expect("a placed gradient"), b.geom.expect("a placed gradient"));
        assert!(ga.start.distance(gb.start) < 1e-6 && ga.end.distance(gb.end) < 1e-6, "{inner}: {ga:?} {gb:?}");
        assert!(ga.focal_point().distance(gb.focal_point()) < 1e-6, "{inner}: {ga:?} {gb:?}");
        assert!(near(a_area, b_area), "{inner}: {a_area:?} {b_area:?}");
        assert_eq!(a.gradient.stops.len(), 4, "{inner}: {:?}", a.gradient.stops);
        assert_eq!(b.gradient.stops.len(), 4, "{inner}: {:?}", b.gradient.stops);
        for (s, t) in a.gradient.stops.iter().zip(&b.gradient.stops) {
            assert!((s.offset - t.offset).abs() < 1e-5, "{inner}: {s:?} {t:?}");
            assert!(s.color.to_rgb().iter().zip(t.color.to_rgb()).all(|(x, y)| (x - y).abs() < 1e-3), "{inner}: {s:?} {t:?}");
        }
    }
    // A growing ring off center has its focal point at the apex of its cone too, not at the
    // center of its inner circle.
    let (g, _) = shade("60 50 10", "50 50 40", outwards);
    let focal = g.geom.expect("a placed gradient").focal_point();
    assert!(focal.distance(Point::new(60.0 + 10.0 / 3.0, 50.0)) < 1e-6, "{focal:?}");
}

/// A radial shading that extends past the smaller of two circles that don't hold each other colors
/// the tip of their cone like that circle: it runs along the cone, between the trailing edges of
/// the start and the end circle. It stays radial when it doesn't extend past its end circle, or
/// when the smaller circle is inside the larger one but for its rim.
#[test]
fn a_radial_shading_extended_to_the_tip_of_its_cone_runs_along_it() {
    let shade = |coords: &str, extend: &str| {
        let (g, _) = shaded(&format!(
            "<< /ShadingType 3 /ColorSpace /DeviceRGB /Coords [{coords}] /Extend [{extend}] \
             /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill"
        ));
        g
    };
    for (coords, extend, start, end) in [("30 50 20 60 50 10", "false true", 10.0, 50.0), ("60 50 10 30 50 20", "true true", 70.0, 50.0)] {
        let g = shade(coords, extend);
        assert_eq!(g.gradient.kind, GradientKind::Linear, "{coords}");
        let geom = g.geom.expect("a placed gradient");
        assert!(geom.start.distance(Point::new(start, 50.0)) < 1e-6 && geom.end.distance(Point::new(end, 50.0)) < 1e-6, "{coords}: {geom:?}");
        let blue: Vec<(f32, bool)> = g.gradient.stops.iter().map(|s| (s.offset, s.color.to_rgb_uncalibrated()[2] > 0.99)).collect();
        assert_eq!(blue, [(0.0, false), (1.0, true)], "{coords}");
    }
    for (coords, extend) in [("30 50 20 60 50 10", "true false"), ("60 50 10 30 50 20", "true false"), ("30 50 20 49.1 50 1", "false true")] {
        assert_eq!(shade(coords, extend).gradient.kind, GradientKind::Radial, "{coords} {extend}");
    }
    // Its colors stay in the bands the matrix maps them to: here the cone runs up at 45 degrees
    // and is flattened, and the gradient's vector is square to the flattened bands.
    let (g, _) = shaded(
        "[1 0 0 0.5 0 0] concat << /ShadingType 3 /ColorSpace /DeviceRGB /Coords [30 30 20 60 60 10] /Extend [false true] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill",
    );
    let geom = g.geom.expect("a placed gradient");
    let (along, band) = (geom.end - geom.start, craft_geom::Vec2::new(1.0, 0.5));
    assert!(along.hypot() > 1.0 && along.dot(band).abs() < 1e-6, "{geom:?}");
}
