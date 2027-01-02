//! The files the cases of [`crate::cases`] read. Each builder takes the number of repeated parts
//! and gives a whole file of the format, so its length grows with that number.

use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::Arc;

use craft_cdr::synth::{self as cdr, V};
use craft_cdr::synth_cmx as cmx;
use craft_geom::Rect;
use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
use serde_json::json;
use vectorcraft_color::Color;
use vectorcraft_doc::{Document, Node};
use vectorcraft_engine::cmd::fileio;
use vectorcraft_testkit::ai;
use vectorcraft_testkit::ase::{self, Block};
use vectorcraft_testkit::fixtures::DocBuilder;

use crate::affinity_docs;

/// Every value of `0..n`, written with `part` one after another.
pub fn list(n: usize, part: impl Fn(usize) -> String) -> String {
    (0..n).fold(String::new(), |mut s, i| {
        s.push_str(&part(i));
        s
    })
}

/// The place of part `i` on a page 100 parts wide.
fn at(i: usize) -> (usize, usize) {
    (i % 100, i / 100 % 100)
}

// ---------- SVG ----------

fn svg(body: &str) -> Vec<u8> {
    format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"200\" height=\"200\">{body}</svg>").into_bytes()
}

pub fn svg_paths(n: usize) -> Vec<u8> {
    svg(&list(n, |i| format!("<path id=\"p{i}\" d=\"M{} {}h5v5z\" fill=\"#{:06x}\"/>", at(i).0, at(i).1, i & 0xff_ffff)))
}

pub fn svg_long_path(n: usize) -> Vec<u8> {
    svg(&format!("<path d=\"M0 0{}\"/>", list(n, |i| format!("L{} {}", at(i).0, at(i).1))))
}

/// `n` stacks of 60 groups inside one another, each holding a rectangle.
pub fn svg_nested_groups(n: usize) -> Vec<u8> {
    let stack = format!("{}<rect width=\"3\" height=\"3\"/>{}", "<g>".repeat(60), "</g>".repeat(60));
    svg(&stack.repeat(n))
}

pub fn svg_uses(n: usize) -> Vec<u8> {
    let uses = list(n, |i| format!("<use href=\"#a\" x=\"{}\" y=\"{}\"/>", at(i).0, at(i).1));
    svg(&format!("<defs><path id=\"a\" d=\"M0 0h5v5z\"/></defs>{uses}"))
}

/// `n` gradients, each filling a rectangle of its own.
pub fn svg_gradients(n: usize) -> Vec<u8> {
    let stops = "<stop offset=\"0\" stop-color=\"red\"/><stop offset=\"1\" stop-color=\"blue\"/>";
    let gradients = list(n, |i| format!("<linearGradient id=\"g{i}\" x2=\"0.{}\">{stops}</linearGradient>", i % 9 + 1));
    let rects = list(n, |i| format!("<rect x=\"{}\" width=\"5\" height=\"5\" fill=\"url(#g{i})\"/>", at(i).0));
    svg(&format!("<defs>{gradients}</defs>{rects}"))
}

/// `n` patterns, each filling a rectangle of its own.
pub fn svg_patterns(n: usize) -> Vec<u8> {
    let tile = "width=\"4\" height=\"4\" patternUnits=\"userSpaceOnUse\"><rect width=\"2\" height=\"2\"/>";
    let patterns = list(n, |i| format!("<pattern id=\"p{i}\" {tile}</pattern>"));
    let rects = list(n, |i| format!("<rect x=\"{}\" width=\"5\" height=\"5\" fill=\"url(#p{i})\"/>", at(i).0));
    svg(&format!("<defs>{patterns}</defs>{rects}"))
}

/// A diagram with `n` editable two-line labels.
pub fn svg_html_labels(n: usize) -> Vec<u8> {
    svg(&list(n, |i| {
        format!(
            r#"<foreignObject width="100" height="40"><div xmlns="http://www.w3.org/1999/xhtml"><span>{i}</span><br/>Label</div></foreignObject>"#
        )
    }))
}

/// One text object of `n` spans, each with its own size.
pub fn svg_text_spans(n: usize) -> Vec<u8> {
    svg(&format!("<text y=\"20\">{}</text>", list(n, |i| format!("<tspan font-size=\"{}\">ab</tspan>", 5 + i % 7))))
}

/// `n` layers of one rectangle, each named with 200 characters followed by the layer number.
pub fn svg_long_names(n: usize) -> Vec<u8> {
    let name = "n".repeat(200);
    svg(&list(n, |i| format!("<g id=\"{name}{i}\"><rect width=\"5\" height=\"5\"/></g>")))
}

/// The most rectangles of [`svg_style_rules`].
pub const STYLED_RECTS: usize = 20;

/// A style sheet of `n` rules, each for a class of its own. A rectangle for every 100 rules, up to
/// [`STYLED_RECTS`], takes one of the last of them. Each rule is tested against each element, so with
/// a rectangle for every rule the tests would grow with the square of `n`, up to the reader's limit.
pub fn svg_style_rules(n: usize) -> Vec<u8> {
    let rules = list(n, |i| format!(".c{i}{{fill:#{:06x}}}", i & 0xff_ffff));
    let rects = list((n / 100).clamp(1, STYLED_RECTS), |i| format!("<rect class=\"c{}\" x=\"{i}\" width=\"5\" height=\"5\"/>", n - 1 - i));
    svg(&format!("<style>{rules}</style>{rects}"))
}

/// A style sheet of one rule, which gives a rectangle a stroke of `n` dashes and gaps.
pub fn svg_long_style(n: usize) -> Vec<u8> {
    let dashes = list(n, |i| format!("{} ", i % 9 + 1));
    svg(&format!("<style>rect{{stroke:red;stroke-dasharray:{dashes}}}</style><rect width=\"5\" height=\"5\"/>"))
}

pub fn svgz_paths(n: usize) -> Vec<u8> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&svg_paths(n)).unwrap();
    gz.finish().unwrap()
}

/// `n` SVG filters, each of 64 primitives, the most one has, of 200 numbers. A filter has at most
/// 64 KB.
pub fn svg_filters(n: usize) -> Vec<u8> {
    let table = list(200, |i| format!("0.{} ", i % 9));
    let primitives = list(64, |_| format!("<feComponentTransfer><feFuncR type=\"table\" tableValues=\"{table}\"/></feComponentTransfer>"));
    svg(&list(n, |i| format!("<filter id=\"f{i}\">{primitives}</filter>")))
}

// ---------- VectorCraft documents and the files it exports ----------

/// `doc` as a file without indentation, which a saved file has only up to a number of objects: files
/// of all sizes have one layout.
fn native(doc: &Document) -> Vec<u8> {
    vectorcraft_format::save(doc, false)
}

/// A 200 × 200 pt document with a rectangle for each part.
fn rects(n: usize) -> DocBuilder {
    let mut b = DocBuilder::new(200.0, 200.0);
    for i in 0..n {
        let (x, y) = at(i);
        b.rect(Rect::new(x as f64, y as f64, x as f64 + 5.0, y as f64 + 5.0), Color::rgb8(i as u8, 40, 90), |_| {});
    }
    b
}

pub fn native_rects(n: usize) -> Vec<u8> {
    native(&rects(n).build())
}

/// A layer for each part, with a rectangle.
pub(super) fn layered(n: usize) -> Document {
    let mut b = DocBuilder::new(64.0, 64.0);
    for i in 0..n {
        b.layer(&format!("Layer {i}"));
        let x = (i % 50) as f64;
        b.rect(Rect::new(x, x, x + 8.0, x + 8.0), Color::rgb8(i as u8, (i >> 8) as u8, 90), |_| {});
    }
    b.build()
}

pub fn native_layers(n: usize) -> Vec<u8> {
    native(&layered(n))
}

/// `n` stacks of groups, each holding a rectangle as deep as a document goes: under the layer and
/// the outermost group.
pub fn native_nested_groups(n: usize) -> Vec<u8> {
    let mut b = DocBuilder::new(200.0, 200.0);
    for _ in 0..n {
        let mut node = b.rect_node(Rect::new(0.0, 0.0, 5.0, 5.0), Color::rgb8(9, 9, 9));
        for _ in 0..vectorcraft_doc::MAX_DEPTH - 3 {
            let id = b.alloc();
            node = Node::group(id, vec![Arc::new(node)]);
        }
        b.group(vec![node], false);
    }
    native(&b.build())
}

/// A document with `n` more swatches or graphic styles: copies of its first one under other names.
fn copies(n: usize, add: impl Fn(&mut Document, usize)) -> Vec<u8> {
    let mut doc = Document::new(100.0, 100.0);
    (0..n).for_each(|i| add(&mut doc, i));
    native(&doc)
}

pub fn native_swatches(n: usize) -> Vec<u8> {
    copies(n, |doc, i| {
        let mut w = doc.swatches[0].clone();
        w.name = format!("Swatch {i}");
        doc.swatches.push(w);
    })
}

pub fn native_brushes(n: usize) -> Vec<u8> {
    let mut doc = Document::new(100.0, 100.0);
    let mut brush = serde_json::to_value(vectorcraft_brush::find(&doc, "3 pt. Round").unwrap()).unwrap();
    let brushes = (0..n).map(|i| {
        brush["name"] = json!(format!("Brush {i}"));
        brush.clone()
    });
    doc.unknown.insert(vectorcraft_brush::DOC_KEY.into(), brushes.collect());
    native(&doc)
}

pub fn native_styles(n: usize) -> Vec<u8> {
    copies(n, |doc, i| {
        let mut g = doc.graphic_styles[0].clone();
        g.name = format!("Style {i}");
        g.id = 0;
        doc.graphic_styles.push(g);
    })
}

pub fn psd_layers(n: usize) -> Vec<u8> {
    fileio::encode(&layered(n), "psd", &json!({"layers": true})).unwrap()
}

// ---------- PDF ----------

/// The PDF of the objects `objs` (numbered from 1, the catalog first).
fn pdf_of(objs: &[String]) -> Vec<u8> {
    let mut out = String::from("%PDF-1.7\n");
    let mut table = String::new();
    for (i, o) in objs.iter().enumerate() {
        writeln!(table, "{:010} 00000 n ", out.len()).unwrap();
        write!(out, "{} 0 obj\n{o}\nendobj\n", i + 1).unwrap();
    }
    let (size, xref) = (objs.len() + 1, out.len());
    write!(out, "xref\n0 {size}\n0000000000 65535 f \n{table}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").unwrap();
    out.into_bytes()
}

fn stream(entries: &str, data: &str) -> String {
    format!("<< {entries} /Length {} >>\nstream\n{data}\nendstream", data.len() + 1)
}

/// A page of 200 × 200 pt with `content`, followed by the objects `more` (numbered from 5).
fn pdf_page(content: &str, resources: &str, more: Vec<String>) -> Vec<u8> {
    let page = [
        "<< /Type /Catalog /Pages 2 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << {resources} >> >>"),
        stream("", content),
    ];
    pdf_of(&page.into_iter().chain(more).collect::<Vec<String>>())
}

pub fn pdf_paths(n: usize) -> Vec<u8> {
    pdf_page(&list(n, |i| format!("0.{} g {} {} 5 5 re f\n", i % 10, at(i).0, at(i).1)), "", vec![])
}

pub fn pdf_long_path(n: usize) -> Vec<u8> {
    pdf_page(&format!("0 0 m {} f", list(n, |i| format!("{} {} l\n", at(i).0, at(i).1))), "", vec![])
}

/// One form drawn `n` times.
pub fn pdf_forms(n: usize) -> Vec<u8> {
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 9 9]", "0 0 5 5 re f");
    pdf_page(&list(n, |i| format!("q 1 0 0 1 {} {} cm /F Do Q\n", at(i).0, at(i).1)), "/XObject << /F 5 0 R >>", vec![form])
}

/// `n` forms, each drawn once.
pub fn pdf_many_forms(n: usize) -> Vec<u8> {
    let forms = (0..n).map(|i| stream("/Type /XObject /Subtype /Form /BBox [0 0 99 99]", &format!("{} 0 5 5 re f", i % 90))).collect();
    let names = list(n, |i| format!("/F{i} {} 0 R ", i + 5));
    pdf_page(&list(n, |i| format!("/F{i} Do\n")), &format!("/XObject << {names} >>"), forms)
}

pub fn pdf_text(n: usize) -> Vec<u8> {
    let font = "/Font << /T << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    pdf_page(&list(n, |i| format!("BT /T 5 Tf {} {} Td (ab) Tj ET\n", at(i).0, at(i).1)), font, vec![])
}

/// `n` stacks of 20 saved graphics states, each clipping to a rectangle.
pub fn pdf_nested_clips(n: usize) -> Vec<u8> {
    let stack = format!("{}0 0 5 5 re f\n{}", "q 0 0 90 90 re W n\n".repeat(20), "Q ".repeat(20));
    pdf_page(&stack.repeat(n), "", vec![])
}

pub fn pdf_pages(n: usize) -> Vec<u8> {
    let kids = list(n, |i| format!("{} 0 R ", i + 4));
    let head = ["<< /Type /Catalog /Pages 2 0 R >>".into(), format!("<< /Type /Pages /Kids [{kids}] /Count {n} >>"), stream("", "0 0 5 5 re f")];
    let page = "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 90 90] /Contents 3 0 R >>";
    pdf_of(&head.into_iter().chain((0..n).map(|_| page.to_string())).collect::<Vec<String>>())
}

// ---------- one image ----------

/// An uncompressed TIFF at 300 ppi of the 8-bit RGB `samples`, `side` pixels wide and high.
pub fn tiff_image(side: u32, samples: &[u8]) -> Vec<u8> {
    let mut img = Image::from_raw(side, side, ChannelLayout::Rgb, SampleType::U8, samples.to_vec()).unwrap();
    img.meta.dpi = Some((300.0, 300.0));
    craft_image_codecs::encode(&img, Format::Tiff, &EncodeOptions::default()).unwrap()
}

/// A page that draws the 8-bit RGB `samples`,`side` pixels wide and high, as one uncompressed image.
pub fn pdf_image(side: u32, samples: &[u8]) -> Vec<u8> {
    let entries = format!("/Type /XObject /Subtype /Image /Width {side} /Height {side} /ColorSpace /DeviceRGB /BitsPerComponent 8");
    let blank = " ".repeat(samples.len());
    let mut file = pdf_page("200 0 0 200 0 0 cm /I Do", "/XObject << /I 5 0 R >>", vec![stream(&entries, &blank)]);
    // The objects are text, so the samples take the place of the spaces afterwards. The image is the
    // last stream.
    let end = file.windows(10).rposition(|w| w == b"\nendstream").unwrap();
    file[end - samples.len()..end].copy_from_slice(samples);
    file
}

// ---------- editing data and PostScript ----------

/// A file whose editing data holds `layers` and whose page draws `page`: the same art, since the
/// page is read instead when the two look different.
fn editing(layers: &str, page: &str) -> Vec<u8> {
    ai::ai(ai::editing_data(200.0, 100.0, layers).as_bytes(), page)
}

fn editing_rect(i: usize) -> String {
    let (x, y) = (at(i).0 as f64, at(i).1 as f64);
    format!("0 0 0.{} 1 k\n{}f\n", i % 10, ai::rect(x, y, x + 5.0, y + 5.0))
}

/// The page's drawing of [`editing_rect`].
fn page_rect(i: usize) -> String {
    format!("0 0 0.{} 1 k {} {} 5 5 re f\n", i % 10, at(i).0, at(i).1)
}

pub fn ai_paths(n: usize) -> Vec<u8> {
    editing(&ai::layer("Art", &list(n, editing_rect)), &list(n, page_rect))
}

pub fn ai_long_path(n: usize) -> Vec<u8> {
    let points = |line: &str| list(n, |i| format!("{} {} {line}\n", at(i).0, at(i).1));
    let art = format!("0 0 0 1 k\n0 0 m\n{}0 0 L\nf\n", points("L"));
    editing(&ai::layer("Art", &art), &format!("0 0 0 1 k 0 0 m\n{}0 0 l f", points("l")))
}

pub fn ai_layers(n: usize) -> Vec<u8> {
    editing(&list(n, |i| ai::layer(&format!("Layer {i}"), &editing_rect(i))), &list(n, page_rect))
}

/// `n` stacks of 40 groups inside one another, each holding a rectangle.
pub fn ai_nested_groups(n: usize) -> Vec<u8> {
    let stack = |i| format!("{}{}{}", "u\n".repeat(40), editing_rect(i), "U\n".repeat(40));
    editing(&ai::layer("Art", &list(n, stack)), &list(n, page_rect))
}

/// A legacy `.ai` file with layers encoded as PostScript operators.
/// The reader starts to run the program, stops at the first operator the prolog doesn't define,
/// and then reads the layers.
fn legacy_ai(layers: &str) -> Vec<u8> {
    ai::editing_data(200.0, 200.0, layers).into_bytes()
}

/// Builds a legacy `.ai` file with `n` paths in one layer.
pub fn legacy_ai_paths(n: usize) -> Vec<u8> {
    legacy_ai(&ai::layer("Art", &list(n, editing_rect)))
}

/// Builds a legacy `.ai` file with `n` layers of one path each.
pub fn legacy_ai_layers(n: usize) -> Vec<u8> {
    legacy_ai(&list(n, |i| ai::layer(&format!("Layer {i}"), &editing_rect(i))))
}

/// A legacy `.ai` file whose prolog defines the operators, so its program is run too.
pub fn legacy_ai_run(n: usize) -> Vec<u8> {
    let operators = "/m {moveto} def /L {lineto} def /f {closepath fill} def /k {setcmykcolor} def /Lb {clear} def /Ln {pop} def\n\
                     /LB {} def /A {pop} def /Xw {pop} def /annotatepage {} def\n";
    let program = ai::editing_data(200.0, 200.0, &ai::layer("Art", &list(n, editing_rect)));
    program.replacen("%%BeginProlog\n", &format!("%%BeginProlog\n{operators}"), 1).into_bytes()
}

/// A legacy `.ai` file as this app writes it.
pub fn legacy_ai_written(n: usize) -> Vec<u8> {
    fileio::encode(&rects(n).build(), "ai", &json!({"aiVersion": "7"})).unwrap()
}

fn eps(program: &str) -> Vec<u8> {
    format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 200 200\n%%EndComments\n{program}\nshowpage\n%%EOF\n").into_bytes() // brand-ok: the PostScript header comment
}

pub fn eps_paths(n: usize) -> Vec<u8> {
    eps(&list(n, |i| format!("0.{} setgray {} {} 5 5 rectfill\n", i % 10, at(i).0, at(i).1)))
}

pub fn eps_long_path(n: usize) -> Vec<u8> {
    eps(&format!("newpath 0 0 moveto\n{}closepath fill", list(n, |i| format!("{} {} lineto\n", at(i).0, at(i).1))))
}

/// One procedure called `n` times.
pub fn eps_calls(n: usize) -> Vec<u8> {
    eps(&format!("/r {{ 5 5 rectfill }} bind def\n{}", list(n, |i| format!("{} {} r\n", at(i).0, at(i).1))))
}

/// `n` names defined and then used once each.
pub fn eps_names(n: usize) -> Vec<u8> {
    let defs = list(n, |i| format!("/w{i} {} def\n", at(i).0));
    eps(&format!("{defs}{}", list(n, |i| format!("w{i} 0 5 5 rectfill\n"))))
}

// ---------- EMF, WMF, PICT and CGM ----------

fn le16(v: &[i16]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn be16(v: &[i16]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

fn le32(v: &[i32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// An EMF of a 100 × 100 mm frame holding `records`.
fn emf(records: impl Iterator<Item = (u32, Vec<u8>)>) -> Vec<u8> {
    let mut b = vec![0u8; 108];
    for (at, v) in [(0, 1i32), (4, 108), (32, 10_000), (36, 10_000), (72, 1000), (76, 1000), (80, 100), (84, 100), (100, 100_000), (104, 100_000)] {
        b[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    b[40..44].copy_from_slice(b" EMF");
    for (kind, body) in records {
        b.extend(kind.to_le_bytes());
        b.extend((8 + body.len() as u32).to_le_bytes());
        b.extend(body);
    }
    b.extend(le32(&[14, 20, 0, 16, 20]));
    b
}

fn emf_rect(i: usize) -> (u32, Vec<u8>) {
    let (x, y) = (at(i).0 as i32, at(i).1 as i32);
    (43, le32(&[x, y, x + 9, y + 9]))
}

pub fn emf_rects(n: usize) -> Vec<u8> {
    emf((0..n).map(emf_rect))
}

/// `n` rectangles, each with a brush made, chosen and deleted for it.
pub fn emf_brushes(n: usize) -> Vec<u8> {
    emf((0..n).flat_map(|i| {
        let color = i as i32 & 0xff_ffff;
        [(39, le32(&[1, 0, color, 0])), (37, le32(&[1])), emf_rect(i), (40, le32(&[1]))]
    }))
}

/// One line of `n` points.
pub fn emf_long_line(n: usize) -> Vec<u8> {
    let points: Vec<i16> = (0..n).flat_map(|i| [at(i).0 as i16, at(i).1 as i16]).collect();
    emf(std::iter::once((87, [le32(&[0, 0, 99, 99, n as i32]), le16(&points)].concat())))
}

/// `n` rectangles drawn by EMF+ records, which one comment of the EMF holds.
pub fn emf_plus_rects(n: usize) -> Vec<u8> {
    let record = |kind: u16, flags: u16, data: &[u8]| {
        let sizes = [12 + data.len() as u32, data.len() as u32];
        [&kind.to_le_bytes()[..], &flags.to_le_bytes(), &sizes[0].to_le_bytes(), &sizes[1].to_le_bytes(), data].concat()
    };
    // The header: its version, no flags, and 96 pixels per inch both ways.
    let mut records = [&b"EMF+"[..], &record(0x4001, 0, &le32(&[0xdbc0_1002_u32 as i32, 0, 96, 96]))].concat();
    for i in 0..n {
        let place = [at(i).0 as f32, at(i).1 as f32, 9.0, 9.0];
        // FillRects with a color of its own and one rectangle.
        let color = 0xff00_0000 | (i as u32 & 0xff_ffff);
        let data = [&le32(&[color as i32, 1])[..], &place.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()].concat();
        records.extend(record(0x400a, 0x8000, &data));
    }
    records.extend(record(0x4002, 0, &[]));
    emf(std::iter::once((70, [le32(&[records.len() as i32]), records].concat())))
}

/// A placeable WMF of a 1 × 1 inch box holding `records`.
fn wmf(records: impl Iterator<Item = (u16, Vec<u8>)>) -> Vec<u8> {
    let mut b: Vec<u8> = vec![0xD7, 0xCD, 0xC6, 0x9A, 0, 0, 0, 0, 0, 0, 0xA0, 0x05, 0xA0, 0x05, 0xA0, 0x05, 0, 0, 0, 0];
    let sum = b.as_chunks::<2>().0.iter().fold(0u16, |a, w| a ^ u16::from_le_bytes(*w));
    b.extend(sum.to_le_bytes());
    b.extend([1, 0, 9, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    for (function, body) in records {
        b.extend((3 + body.len() as u32 / 2).to_le_bytes());
        b.extend(function.to_le_bytes());
        b.extend(body);
    }
    b.extend([3, 0, 0, 0, 0, 0]);
    b
}

fn wmf_rect(i: usize) -> (u16, Vec<u8>) {
    let (x, y) = (at(i).0 as i16 * 9, at(i).1 as i16 * 9);
    (0x041B, le16(&[y + 40, x + 40, y, x]))
}

pub fn wmf_rects(n: usize) -> Vec<u8> {
    wmf((0..n).map(wmf_rect))
}

/// `n` rectangles, each with a brush made, chosen and deleted for it.
pub fn wmf_brushes(n: usize) -> Vec<u8> {
    wmf((0..n).flat_map(|i| [(0x02FC, le16(&[0, i as i16, 90, 0])), (0x012D, le16(&[0])), wmf_rect(i), (0x01F0, le16(&[0]))]))
}

/// A version 2 PICT file of a 200 × 200 pt frame that paints a rectangle for each part.
pub fn pict_rects(n: usize) -> Vec<u8> {
    let mut b = vec![0; 512];
    b.extend(be16(&[0, 0, 0, 200, 200, 0x0011, 0x02FF, 0x0C00, -1, 0]));
    b.extend([0; 20]);
    for i in 0..n {
        let (x, y) = (at(i).0 as i16, at(i).1 as i16);
        b.extend(be16(&[0x0031, y, x, y + 5, x + 5]));
    }
    b.extend([0x00, 0xFF]);
    b
}

/// One CGM element of at most 30 bytes.
fn cgm_element(class: u16, id: u16, data: &[u8]) -> Vec<u8> {
    let mut b = ((class << 12) | (id << 5) | data.len() as u16).to_be_bytes().to_vec();
    b.extend(data);
    b.resize(b.len().next_multiple_of(2), 0);
    b
}

/// A binary CGM picture with a line of two points for each part.
pub fn cgm_lines(n: usize) -> Vec<u8> {
    let mut b = [
        cgm_element(0, 1, b"\x01x"),
        cgm_element(1, 1, &be16(&[3])),
        cgm_element(0, 3, b"\x01p"),
        cgm_element(2, 6, &be16(&[0, 0, 1000, 500])),
        cgm_element(0, 4, &[]),
    ]
    .concat();
    for i in 0..n {
        let (x, y) = (at(i).0 as i16, at(i).1 as i16);
        b.extend(cgm_element(4, 1, &be16(&[x, y, x + 50, y + 9])));
    }
    b.extend([cgm_element(0, 5, &[]), cgm_element(0, 2, &[])].concat());
    b
}

// ---------- CDR, CMX, FreeHand and Affinity ----------

/// A drawing of version 13 with one layer of `n` rectangles.
pub fn cdr_rects(n: usize) -> Vec<u8> {
    let v = V(1300);
    let rect = |i: usize| cdr::object(v, 1, &[(30, v.rect(10.0, 10.0, 0.0))], Some([1.0, 0.0, 0.0, 1.0, at(i).0 as f64, at(i).1 as f64]));
    cdr_page((0..n).map(rect).collect())
}

/// `n` stacks of 20 groups inside one another, each holding a rectangle.
pub fn cdr_nested_groups(n: usize) -> Vec<u8> {
    let v = V(1300);
    let stack = || {
        let rect = cdr::object(v, 1, &[(30, v.rect(10.0, 10.0, 0.0))], None);
        (0..20).fold(rect, |inner, _| cdr::list(b"grp ", vec![cdr::chunk(b"flgs", vec![0, 0, 0, 0x10]), inner]))
    };
    cdr_page((0..n).map(|_| stack()).collect())
}

fn cdr_page(objects: Vec<cdr::Node>) -> Vec<u8> {
    let v = V(1300);
    let doc = cdr::list(b"doc ", vec![cdr::mcfg(v, 612.0, 792.0)]);
    let page = cdr::page(false, vec![cdr::layer(v, [0, 0, 0, 0x98], "Art", objects)]);
    cdr::file_of(1300, vec![doc, page])
}

pub fn cmx_squares(n: usize) -> Vec<u8> {
    let mut art = vec![cmx::begin_page(Some((2_100_000, 2_970_000))), cmx::begin_layer("Art", None)];
    art.extend((0..n).map(|i| cmx::square(&cmx::attrs(Some(1), Some(1), false), at(i).0 as i32 * 1000, at(i).1 as i32 * 1000, 10_000)));
    art.extend([cmx::end_layer(), cmx::end_page()]);
    let children: Vec<Vec<u8>> = [cmx::cont(b'4', 1e-7), cmx::page(&art)].into_iter().chain(cmx::tables()).collect();
    cmx::riff(&children)
}

/// `n` paths of 64 points.
pub fn freehand_paths(n: usize) -> Vec<u8> {
    vectorcraft_freehand::synth::many_paths(n as u32, 64)
}

/// One path of 16 points that a compound path's list names `n` times.
pub fn freehand_shared_path(n: usize) -> Vec<u8> {
    vectorcraft_freehand::synth::compound_children(n as u32, 16)
}

/// A paragraph of `n` words, which a story names 64 times.
pub fn freehand_long_text(n: usize) -> Vec<u8> {
    vectorcraft_freehand::synth::repeated_paragraph(&"word ".repeat(n), 64)
}

fn affinity(nodes: Vec<vectorcraft_affinity::synth::F>) -> Vec<u8> {
    affinity_docs::packed(&affinity_docs::canvas_stream(nodes), None, vectorcraft_affinity::synth::Method::Stored)
}

pub fn affinity_rects(n: usize) -> Vec<u8> {
    // A rectangle's shape is an object of its own, numbered 10,000 past it.
    let id = |i: usize| (100 + i + i / 10_000 * 10_000) as u32;
    affinity((0..n).map(|i| affinity_docs::rectangle(id(i), (at(i).0 as f64, at(i).1 as f64), (20.0, 20.0))).collect())
}

pub fn affinity_long_text(n: usize) -> Vec<u8> {
    affinity(vec![affinity_docs::artistic_text(100, &"word ".repeat(n), 20.0)])
}

// ---------- DXF, DWG and plotter files ----------

/// A drawing with `tables`, `blocks` and `entities`, each the group-code lines of its section.
fn dxf(tables: &str, blocks: &str, entities: &str) -> Vec<u8> {
    let section = |name: &str, body: &str| if body.is_empty() { String::new() } else { format!("0\nSECTION\n2\n{name}\n{body}0\nENDSEC\n") };
    format!("{}{}{}0\nEOF\n", section("TABLES", tables), section("BLOCKS", blocks), section("ENTITIES", entities)).into_bytes()
}

fn dxf_line(i: usize, layer: &str) -> String {
    let (x, y) = at(i);
    format!("0\nLINE\n8\n{layer}\n10\n{x}\n20\n{y}\n11\n{}\n21\n{}\n", x + 9, y + 3)
}

pub fn dxf_lines(n: usize) -> Vec<u8> {
    dxf("", "", &list(n, |i| dxf_line(i, "0")))
}

pub fn dxf_long_polyline(n: usize) -> Vec<u8> {
    dxf("", "", &format!("0\nLWPOLYLINE\n8\n0\n90\n{n}\n70\n0\n{}", list(n, |i| format!("10\n{}\n20\n{}\n", at(i).0, at(i).1))))
}

/// `n` layers with a line on each.
pub fn dxf_layers(n: usize) -> Vec<u8> {
    let layers = list(n, |i| format!("0\nLAYER\n2\nL{i}\n70\n0\n62\n{}\n6\nCONTINUOUS\n", i % 200 + 1));
    dxf(&format!("0\nTABLE\n2\nLAYER\n70\n{n}\n{layers}0\nENDTAB\n"), "", &list(n, |i| dxf_line(i, &format!("L{i}"))))
}

/// One block inserted `n` times.
pub fn dxf_inserts(n: usize) -> Vec<u8> {
    let block = format!("0\nBLOCK\n8\n0\n2\nB\n70\n0\n10\n0\n20\n0\n{}0\nENDBLK\n", dxf_line(1, "0"));
    dxf("", &block, &list(n, |i| format!("0\nINSERT\n8\n0\n2\nB\n10\n{}\n20\n{}\n", at(i).0, at(i).1)))
}

pub fn dxf_text(n: usize) -> Vec<u8> {
    dxf("", "", &list(n, |i| format!("0\nTEXT\n8\n0\n10\n{}\n20\n{}\n40\n3\n1\nab\n", at(i).0, at(i).1)))
}

pub fn dwg_lines(n: usize) -> Vec<u8> {
    craft_dwg::dxf_to_dwg_as(&dxf_lines(n), "AC1018").unwrap()
}

pub fn dwg_inserts(n: usize) -> Vec<u8> {
    craft_dwg::dxf_to_dwg_as(&dxf_inserts(n), "AC1018").unwrap()
}

pub fn hpgl_lines(n: usize) -> Vec<u8> {
    format!("IN;SP1;{}SP0;", list(n, |i| format!("PU{},{};PD{},{};", at(i).0, at(i).1, at(i).0 + 400, at(i).1 + 90))).into_bytes()
}

/// One line through `n` points that starts and ends at the origin.
pub fn hpgl_long_line(n: usize) -> Vec<u8> {
    format!("IN;SP1;PU0,0;PD{}0,0;SP0;", list(n, |i| format!("{},{},", at(i).0 * 40, at(i).1 * 40))).into_bytes()
}

// ---------- text ----------

pub fn plain_text(n: usize) -> Vec<u8> {
    "a few words\n".repeat(n).into_bytes()
}

pub fn rtf_paragraphs(n: usize) -> Vec<u8> {
    format!("{{\\rtf1\\ansi {}}}", list(n, |i| format!("{{\\fs{} words}}\\par\n", 10 + i % 9))).into_bytes()
}

/// `n` runs in one paragraph.
pub fn rtf_runs(n: usize) -> Vec<u8> {
    format!("{{\\rtf1\\ansi {}\\par}}", list(n, |i| format!("{{\\fs{} ab}}", 10 + i % 9))).into_bytes()
}

fn docx(body: &str, styles: &str) -> Vec<u8> {
    let w = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";
    let document = format!("<w:document {w}><w:body>{body}</w:body></w:document>");
    let styles = format!("<w:styles {w}>{styles}</w:styles>");
    fileio::zip::store(&[("word/document.xml", document.as_bytes()), ("word/styles.xml", styles.as_bytes())]).unwrap()
}

pub fn docx_paragraphs(n: usize) -> Vec<u8> {
    docx(&"<w:p><w:r><w:t>words</w:t></w:r></w:p>".repeat(n), "")
}

/// `n` runs in one paragraph.
pub fn docx_runs(n: usize) -> Vec<u8> {
    let runs = list(n, |i| format!("<w:r><w:rPr><w:sz w:val=\"{}\"/></w:rPr><w:t>ab</w:t></w:r>", 10 + i % 9));
    docx(&format!("<w:p>{runs}</w:p>"), "")
}

/// `n` paragraph styles with a paragraph in each.
pub fn docx_styles(n: usize) -> Vec<u8> {
    let styles = list(n, |i| {
        format!("<w:style w:type=\"paragraph\" w:styleId=\"S{i}\"><w:name w:val=\"S{i}\"/><w:rPr><w:sz w:val=\"{}\"/></w:rPr></w:style>", 10 + i % 9)
    });
    docx(&list(n, |i| format!("<w:p><w:pPr><w:pStyle w:val=\"S{i}\"/></w:pPr><w:r><w:t>ab</w:t></w:r></w:p>")), &styles)
}

// ---------- swatches, shortcuts, action sets, variables, graph data and words ----------

pub fn ase_colors(n: usize) -> Vec<u8> {
    let names: Vec<String> = (0..n).map(|i| format!("Color {i}")).collect();
    let values: Vec<[f32; 3]> = (0..n).map(|i| [(i % 256) as f32 / 255.0, (i / 256 % 256) as f32 / 255.0, 0.5]).collect();
    ase::ase(&names.iter().zip(&values).map(|(name, v)| Block::Color(name, b"RGB ", v, 0)).collect::<Vec<_>>())
}

/// `n` groups of one color.
pub fn ase_groups(n: usize) -> Vec<u8> {
    let names: Vec<String> = (0..n).map(|i| format!("Group {i}")).collect();
    let group = |name| [Block::GroupStart(name), Block::Color(name, b"Gray", &[0.5], 2), Block::GroupEnd];
    ase::ase(&names.iter().flat_map(|n| group(n)).collect::<Vec<_>>())
}

pub fn gpl_colors(n: usize) -> Vec<u8> {
    format!("GIMP Palette\nName: Many\n#\n{}", list(n, |i| format!("{} {} 9\tColor {i}\n", i % 256, i / 256 % 256))).into_bytes()
}

/// The rest of a name, where the reader takes too few parts for parts with short names to fill a file
/// that takes a while to read.
const LONG_NAME: &str = "of the many parts with names as long as this one that make a file large enough to measure how it is read";

pub fn acb_colors(n: usize) -> Vec<u8> {
    let text = |s: &str| {
        let units: Vec<u16> = s.encode_utf16().collect();
        [(units.len() as u32).to_be_bytes().to_vec(), units.iter().flat_map(|u| u.to_be_bytes()).collect()].concat()
    };
    let mut b = b"8BCB\0\x01\x0b\xb8".to_vec();
    ["Many", "", "", ""].iter().for_each(|s| b.extend(text(s)));
    b.extend((n as u16).to_be_bytes());
    b.extend([0, 7, 0, 0, 0, 0]);
    for i in 0..n {
        b.extend(text(&format!("Color {i} {LONG_NAME} {LONG_NAME}")));
        b.extend(b"TST001");
        b.extend([i as u8, (i >> 8) as u8, 9]);
    }
    b.extend(b"spflspot");
    b
}

pub fn shortcut_entries(n: usize) -> Vec<u8> {
    let rest = LONG_NAME.replace(' ', "-");
    format!("/Menus {{ {} }}", list(n, |i| format!("/Entry{i}-{rest} {{ /Key {} }} ", 65 + i % 20))).into_bytes()
}

pub fn action_steps(n: usize) -> Vec<u8> {
    let step = "/event-1 { /internalName (step) /parameterCount 1 /parameter-1 { /key 1 /type (integer) /value 3 } } ";
    let actions = list(n.div_ceil(100), |_| format!("/action-1 {{ {} }} ", step.repeat(n.min(100))));
    format!("/version 3 {actions}").into_bytes()
}

/// `n` data sets of 200 variables, close to the most bytes the reader takes.
pub fn data_set_rows(n: usize) -> Vec<u8> {
    let header = list(199, |v| format!(",V{v}"));
    format!("Name{header}\n{}", list(n, |i| format!("n{i}{}\n", format!(",{i}x").repeat(199)))).into_bytes()
}

/// `n` data sets of 100 variables.
pub fn variable_library(n: usize) -> Vec<u8> {
    let values = |i: usize| list(100, |v| format!("<V{v}><p>words {i}</p></V{v}>"));
    let sets = list(n, |i| format!("<sampleDataSet dataSetName=\"Set {i}\">{}</sampleDataSet>", values(i)));
    let variables = list(100, |v| format!("<variable varName=\"V{v}\" trait=\"textcontent\" category=\"text\"/>"));
    let body = format!("<variables>{variables}</variables><sampleDataSets>{sets}</sampleDataSets>");
    format!("<svg><variableSets><variableSet varSetName=\"b\" locked=\"none\">{body}</variableSet></variableSets></svg>").into_bytes()
}

/// `n` rows of a label and 31 values, at most a little less than the 1 MB that a graph data file has.
pub fn graph_rows(n: usize) -> Vec<u8> {
    let series = list(31, |s| format!(",S{s}"));
    format!("{series}\n{}", list(n, |i| format!("row{i}{}\n", format!(",{}", i % 90 + 10).repeat(31)))).into_bytes()
}

/// `n` words of about 60 letters. A word has at most 64.
pub fn dictionary_words(n: usize) -> Vec<u8> {
    // Letters only: a word with a digit is refused.
    let word = |mut i: usize| {
        let mut w = "longword".repeat(7);
        while i > 0 {
            w.push(char::from(b'a' + (i % 26) as u8));
            i /= 26;
        }
        w
    };
    list(n, |i| format!("{}\n", word(i * 7 + 1))).into_bytes()
}
