//! PSD export: the header, the layer records (names, bounds, opacity, blend modes, groups,
//! hidden layers), the merged image, the colour models, the slices, and a reader's view of the
//! file.

use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_color::{BlendMode, Color};
use vectorcraft_doc::{Document, LayerColor, Node, NodeId, Slice, SliceKind, SliceOptions};
use vectorcraft_testkit::fixtures::DocBuilder;

use super::jpeg::ColorModel;
use super::psd::{MAX_APART, MAX_SIDE, MAX_SLICE_TEXT, PsdOptions, room};
use super::*;

/// A 100 × 60 pt document: a red square on Layer 1, and on "Top" a half-opaque blue multiply
/// square overlapping it, a hidden green one and a sublayer "Inner" holding a grey "Corner".
fn doc() -> Document {
    let mut b = DocBuilder::new(100.0, 60.0);
    b.rect(Rect::new(10.0, 10.0, 40.0, 40.0), Color::rgb8(255, 0, 0), |_| {});
    let top = b.layer("Top");
    b.rect(Rect::new(30.0, 20.0, 60.0, 50.0), Color::rgb8(0, 0, 255), |n: &mut Node| {
        n.opacity = 0.5;
        n.blend = BlendMode::Multiply;
    });
    b.rect(Rect::new(70.0, 5.0, 90.0, 25.0), Color::rgb8(0, 255, 0), |n: &mut Node| n.visible = false);
    let corner = b.rect_node(Rect::new(0.0, 0.0, 6.0, 6.0), Color::rgb8(128, 128, 128));
    let corner = Node { name: Some("Corner".into()), ..corner };
    let inner = Node::layer(b.alloc(), "Inner", LayerColor::Preset(2));
    let inner = b.doc.insert(Some(top), usize::MAX, inner).unwrap();
    b.doc.insert(Some(inner), usize::MAX, corner).unwrap();
    b.build()
}

fn opts(psd: PsdOptions) -> RasterExportOptions {
    RasterExportOptions { psd: PsdOptions { embed_icc: false, ..psd }, ..RasterExportOptions::default() }
}

fn export(doc: &Document, o: &RasterExportOptions) -> Vec<u8> {
    Renderer::new().export_region(doc, doc.artboards[0].rect, RasterFormat::Psd, o).unwrap()
}

fn u16_at(f: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(f[at..at + 2].try_into().unwrap())
}

fn u32_at(f: &[u8], at: usize) -> usize {
    u32::from_be_bytes(f[at..at + 4].try_into().unwrap()) as usize
}

/// A layer record as written.
#[derive(Debug)]
struct Rec {
    name: String,
    /// Top, left, bottom, right.
    rect: [i32; 4],
    channels: usize,
    /// The bytes of its channels' data.
    data: usize,
    blend: [u8; 4],
    opacity: u8,
    hidden: bool,
    divider: Option<usize>,
    /// The type tool object of a type layer.
    type_tool: Option<Vec<u8>>,
}

/// The file: header channels, colour mode, image resources, layer count and records.
struct Parsed<'a> {
    channels: u16,
    mode: u16,
    resources: &'a [u8],
    count: i16,
    records: Vec<Rec>,
    /// Where the merged image starts.
    image: usize,
}

fn parse(f: &[u8]) -> Parsed<'_> {
    assert_eq!(&f[..6], b"8BPS\0\x01");
    let (channels, mode) = (u16_at(f, 12), u16_at(f, 24));
    let mut at = 26;
    at += 4 + u32_at(f, at);
    let resources = &f[at + 4..at + 4 + u32_at(f, at)];
    at += 4 + resources.len();
    let image = at + 4 + u32_at(f, at);
    let mut out = Parsed { channels, mode, resources, count: 0, records: vec![], image };
    if u32_at(f, at) == 0 {
        return out;
    }
    out.count = u16_at(f, at + 8) as i16;
    let mut p = at + 10;
    for _ in 0..out.count.unsigned_abs() {
        let rect: [i32; 4] = std::array::from_fn(|i| u32_at(f, p + i * 4) as i32);
        let channels = u16_at(f, p + 16) as usize;
        let data = (0..channels).map(|c| u32_at(f, p + 20 + c * 6)).sum();
        p += 18 + channels * 6;
        assert_eq!(&f[p..p + 4], b"8BIM");
        let blend: [u8; 4] = f[p + 4..p + 8].try_into().unwrap();
        let (opacity, flags) = (f[p + 8], f[p + 10]);
        let end = p + 16 + u32_at(f, p + 12);
        let mut q = p + 16 + 8;
        q += (1 + f[q] as usize).next_multiple_of(4);
        let (mut name, mut divider, mut type_tool) = (String::new(), None, None);
        while q < end {
            assert_eq!(&f[q..q + 4], b"8BIM");
            let len = u32_at(f, q + 8);
            let data = &f[q + 12..q + 12 + len];
            match &f[q + 4..q + 8] {
                b"luni" => name = String::from_utf16(&(0..u32_at(data, 0)).map(|i| u16_at(data, 4 + i * 2)).collect::<Vec<_>>()).unwrap(),
                b"lsct" => divider = Some(u32_at(data, 0)),
                b"TySh" => type_tool = Some(data.to_vec()),
                _ => {}
            }
            q += 12 + len;
        }
        out.records.push(Rec { name, rect, channels, data, blend, opacity, hidden: flags & 2 != 0, divider, type_tool });
        p = end;
    }
    out
}

/// The merged image's planes (`channels` planes of `w` × `h`), unpacked.
fn merged_planes(f: &[u8], channels: usize, w: usize, h: usize) -> Vec<Vec<u8>> {
    let data = &f[parse(f).image..];
    assert_eq!(u16_at(data, 0), 1, "PackBits");
    let mut q = 2 + channels * h * 2;
    (0..channels)
        .map(|c| {
            let mut plane = vec![];
            for row in 0..h {
                let n = u16_at(data, 2 + (c * h + row) * 2) as usize;
                unpack(&data[q..q + n], &mut plane);
                q += n;
            }
            assert_eq!(plane.len(), w * h);
            plane
        })
        .collect()
}

fn unpack(mut src: &[u8], out: &mut Vec<u8>) {
    while let Some((&n, rest)) = src.split_first() {
        if n < 128 {
            out.extend(&rest[..n as usize + 1]);
            src = &rest[n as usize + 1..];
        } else {
            out.extend(std::iter::repeat_n(rest[0], 257 - n as usize));
            src = &rest[1..];
        }
    }
}

/// The stored composite: RGB stays white-matted, with its original alpha.
fn merged(f: &[u8]) -> Vec<u8> {
    let psd = craft_psd::PsdFile::from_bytes(f).expect("a PSD a reader takes");
    if psd.header.color_mode != craft_psd::ColorMode::Rgb {
        return psd.composite_rgba8().expect("composite").data;
    }
    assert_eq!(psd.header.depth, 8);
    let samples = psd.decode_merged().expect("stored composite planes");
    let count = psd.header.width as usize * psd.header.height as usize;
    (0..count)
        .flat_map(|i| [samples[i], samples[count + i], samples[2 * count + i], if psd.merged_has_alpha() { samples[3 * count + i] } else { 255 }])
        .collect()
}

fn pixel(px: &[u8], width: usize, x: usize, y: usize) -> [u8; 4] {
    px[(y * width + x) * 4..][..4].try_into().unwrap()
}

#[test]
fn layers_are_the_top_level_layers_and_the_merged_image_is_the_render() {
    // The blend mode and opacity on the layer instead of the square.
    let mut doc = doc();
    let top = Arc::make_mut(&mut doc.layers[1]);
    (top.opacity, top.blend) = (0.5, BlendMode::Multiply);
    let square = Arc::make_mut(&mut top.children_mut().unwrap()[0]);
    (square.opacity, square.blend) = (1.0, BlendMode::Normal);
    let file = export(&doc, &opts(PsdOptions::default()));
    let p = parse(&file);
    assert_eq!((p.channels, p.mode), (4, 3), "RGB with the merged image's transparency");
    assert_eq!(p.count, -2, "two layers; negative: the merged alpha is its transparency");
    let names: Vec<&str> = p.records.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Layer 1", "Top"], "bottom first");
    let red = &p.records[0];
    assert_eq!(red.rect, [10, 10, 40, 40], "cropped to what the layer paints");
    assert_eq!((red.channels, red.blend, red.opacity, red.hidden, red.divider), (4, *b"norm", 255, false, None));
    let top = &p.records[1];
    assert_eq!(top.rect, [0, 0, 50, 60], "the blue square and the corner");
    assert_eq!((top.blend, top.opacity), (*b"mul ", 128), "the layer's own blend mode and opacity");

    // A reader decodes it: the layers, in place, and the merged image.
    let psd = craft_psd::PsdFile::from_bytes(&file).unwrap();
    assert_eq!((psd.header.width, psd.header.height, psd.layers().len()), (100, 60, 2));
    let layer = psd.iter_layers().find(|l| l.name() == "Layer 1").unwrap();
    assert_eq!(layer.record.rect, craft_psd::layer::Rect { top: 10, left: 10, bottom: 40, right: 40 });
    let red = layer.rgba8().unwrap().data;
    assert_eq!(pixel(&red, 30, 10, 10), [255, 0, 0, 255]);

    // The merged image is the flat render: colours on white where transparent, alpha apart.
    let img = Renderer::new().render_region_with(&doc, doc.artboards[0].rect, 1.0, &opts(PsdOptions::default()).render_options(RasterFormat::Psd));
    let want: Vec<u8> = img.to_straight().as_chunks::<4>().0.iter().flat_map(|p| [on_white(p), [p[3]; 3]].concat()[..4].to_vec()).collect();
    assert_eq!(merged(&file), want);
    let mixed = pixel(&want, 100, 35, 30);
    assert!(mixed[0].abs_diff(128) <= 1 && mixed[1] == 0 && mixed[2] == 0, "red under half-opaque blue multiply: {mixed:?}");
    assert_eq!(pixel(&want, 100, 5, 50), [255, 255, 255, 0]);
}

#[test]
fn flat_writes_the_merged_image_alone_on_white() {
    let doc = doc();
    let o = opts(PsdOptions { layers: false, ..PsdOptions::default() });
    let file = export(&doc, &o);
    let p = parse(&file);
    assert_eq!((p.channels, p.mode, p.count), (3, 3, 0));
    assert!(p.records.is_empty());
    // The resolution resource: 72 ppi in 16.16 fixed point.
    assert_eq!(&p.resources[..6], b"8BIM\x03\xed");
    assert_eq!(u32_at(p.resources, 12), 72 << 16);
    let img = Renderer::new().render_region_with(&doc, doc.artboards[0].rect, 1.0, &o.render_options(RasterFormat::Psd));
    assert_eq!(merged(&file), img.to_straight(), "the composite is the flat render");
    // The same flat file from a rendered image.
    assert_eq!(o.encode(&img, RasterFormat::Psd).unwrap(), file);
    let file = export(&doc, &RasterExportOptions { ppi: 150.0, ..o });
    assert_eq!(u32_at(parse(&file).resources, 12), 150 << 16);
    assert_eq!(craft_psd::PsdFile::from_bytes(&file).unwrap().header.width, 208);
}

#[test]
fn maximum_editability_writes_groups_and_an_object_per_layer() {
    let doc = doc();
    let o = opts(PsdOptions { max_editability: true, ..PsdOptions::default() });
    let file = export(&doc, &o);
    let p = parse(&file);
    let rows: Vec<(&str, Option<usize>)> = p.records.iter().map(|r| (r.name.as_str(), r.divider)).collect();
    let rect = doc.layers[0].children().unwrap()[0].display_name();
    assert_eq!(
        rows,
        [
            ("</Layer group>", Some(3)),
            (rect.as_str(), None),
            ("Layer 1", Some(1)),
            ("</Layer group>", Some(3)),
            (rect.as_str(), None),
            ("</Layer group>", Some(3)),
            ("Corner", None),
            ("Inner", Some(1)),
            ("Top", Some(1)),
        ],
        "groups end below their layers and open above them; the hidden square is left out"
    );
    // The object keeps its opacity and blending in its record; groups pass through.
    assert_eq!((p.records[4].opacity, p.records[4].blend, p.records[4].rect), (128, *b"mul ", [20, 30, 50, 60]));
    assert_eq!((p.records[8].blend, p.records[8].opacity), (*b"pass", 255));
    assert_eq!(p.records[6].rect, [0, 0, 6, 6]);
    let psd = craft_psd::PsdFile::from_bytes(&file).unwrap();
    let content_layers = psd.layers().iter().filter(|l| matches!(l.section_type(), craft_psd::SectionType::Other)).count();
    let groups =
        psd.layers().iter().filter(|l| matches!(l.section_type(), craft_psd::SectionType::OpenFolder | craft_psd::SectionType::ClosedFolder)).count();
    assert_eq!((content_layers, groups), (3, 3));
    assert_eq!(merged(&file), merged(&export(&doc, &opts(PsdOptions::default()))), "the same merged image");

    // Hidden layers: written hidden, drawn as if visible, instead of left out.
    let o = opts(PsdOptions { max_editability: true, hidden_layers: true, ..PsdOptions::default() });
    let file = export(&doc, &o);
    let p = parse(&file);
    let hidden: Vec<&Rec> = p.records.iter().filter(|r| r.hidden).collect();
    assert_eq!(hidden.len(), 1);
    assert_eq!(hidden[0].rect, [5, 70, 25, 90]);
}

#[test]
fn hidden_top_level_layers_are_optional() {
    let mut doc = doc();
    Arc::make_mut(&mut doc.layers[1]).visible = false;
    let names = |o: PsdOptions| parse(&export(&doc, &opts(o))).records.iter().map(|r| (r.name.clone(), r.hidden)).collect::<Vec<_>>();
    assert_eq!(names(PsdOptions::default()), [("Layer 1".to_string(), false)]);
    // Hidden as a group: its multiply square blends with the red one when the layer is shown.
    let shown = names(PsdOptions { hidden_layers: true, ..PsdOptions::default() });
    assert_eq!((shown.first(), shown.last()), (Some(&("Layer 1".to_string(), false)), Some(&("Top".to_string(), true))));
    assert_eq!(shown.iter().filter(|(_, hidden)| *hidden).count(), 1, "the group alone is hidden: {shown:?}");

    // Nothing left to write as a layer: no transparency plane either (it would read as a channel).
    Arc::make_mut(&mut doc.layers[0]).visible = false;
    let file = export(&doc, &opts(PsdOptions::default()));
    let p = parse(&file);
    assert_eq!((p.channels, p.count), (3, 0));
}

#[test]
fn guides_are_not_layers() {
    let mut b = DocBuilder::new(20.0, 20.0);
    b.rect(Rect::new(0.0, 0.0, 5.0, 5.0), Color::rgb8(0, 0, 0), |_| {});
    b.rect(Rect::new(0.0, 10.0, 20.0, 10.0), Color::rgb8(0, 0, 0), |n: &mut Node| {
        if let vectorcraft_doc::NodeKind::Path { guide, .. } = &mut n.kind {
            *guide = true;
        }
    });
    let o = opts(PsdOptions { max_editability: true, ..PsdOptions::default() });
    assert_eq!(parse(&export(&b.build(), &o)).count, -3, "the group and the square");
}

/// A 1 pt line down from `x`, `y0` to `y1` for `d`, whose 20 pt round nib paints 10 pt past it on
/// each side.
fn nib_line(d: &mut Document, x: f64, y0: f64, y1: f64) -> Node {
    let mut lib = vectorcraft_brush::library(d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 20.0;
    vectorcraft_brush::store(d, &lib);
    let mut look = vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    Node::path(d.alloc_id(), craft_geom::shapes::line((x, y0).into(), (x, y1).into()), look)
}

/// The layer of a brushed stroke holds all of its brush art: a 1 pt line from 50, 40 to 50, 60 whose
/// 20 pt nib paints from 40, 30 to 60, 70.
#[test]
fn a_layer_holds_the_brush_art_of_its_strokes() {
    let mut d = Document::new(100.0, 100.0);
    let (line, layer) = (nib_line(&mut d, 50.0, 40.0, 60.0), d.layers[0].id);
    d.insert(Some(layer), 0, line).unwrap();
    let f = export(&d, &opts(PsdOptions::default()));
    let rect = parse(&f).records[0].rect;
    assert!(rect.iter().zip([30, 40, 70, 60]).all(|(got, want)| (got - want).abs() <= 1), "{rect:?}");
}

/// Ruler guides on a layer and a sublayer change nothing in the export: the same file with and
/// without Maximum Editability, the same drawn bounds and the same cached size of each layer.
#[test]
fn ruler_guides_are_not_exported() {
    use vectorcraft_doc::{NodeId, NodeKind};
    let plain = doc();
    let mut guided = plain.clone();
    let guide = |id, vertical, pos| Node::new(NodeId(id), NodeKind::RulerGuide { vertical, pos, angle: 0.0, artboard: None });
    let (bottom, inner) = (guided.layers[0].id, guided.layers[1].children().unwrap().last().unwrap().id);
    guided.insert(Some(bottom), usize::MAX, guide(900, true, 20.0)).unwrap();
    guided.insert(Some(bottom), usize::MAX, guide(901, false, 15.0)).unwrap();
    guided.insert(Some(inner), usize::MAX, guide(902, true, 3.0)).unwrap();
    for psd in [PsdOptions::default(), PsdOptions { max_editability: true, ..PsdOptions::default() }] {
        assert_eq!(export(&guided, &opts(psd.clone())), export(&plain, &opts(psd)));
    }
    assert_eq!(art_bounds(&guided), art_bounds(&plain));
    for (g, p) in guided.layers.iter().zip(&plain.layers) {
        assert_eq!(crate::drawn_bounds(&guided, g), crate::drawn_bounds(&plain, p));
        assert_eq!(crate::lru::node_bytes(g), crate::lru::node_bytes(p));
    }
}

#[test]
fn a_background_colour_is_the_bottom_layer() {
    let doc = doc();
    let file = export(&doc, &RasterExportOptions { background: Some([0, 0, 255]), ..opts(PsdOptions::default()) });
    let p = parse(&file);
    assert_eq!((p.channels, p.count), (3, 8), "opaque: no merged alpha");
    assert_eq!((p.records[0].name.as_str(), p.records[0].rect), ("Background", [0, 0, 60, 100]));
    let psd = craft_psd::PsdFile::from_bytes(&file).unwrap();
    let background = psd.iter_layers().find(|l| l.name() == "Background").unwrap().rgba8().unwrap().data;
    assert_eq!(background.len(), 100 * 60 * 4);
    assert!(background.chunks(4).all(|p| p == [0, 0, 255, 255]));
    assert_eq!(pixel(&merged(&file), 100, 5, 50), [0, 0, 255, 255]);
}

#[test]
fn cmyk_planes_hold_the_inks_inverted_and_gray_is_one_plane() {
    let doc = doc();
    let cmyk = export(&doc, &opts(PsdOptions { color_model: ColorModel::Cmyk, ..PsdOptions::default() }));
    let p = parse(&cmyk);
    assert_eq!((p.channels, p.mode, p.count, p.records[0].channels), (5, 4, -5, 5));
    assert!(p.records.iter().any(|r| r.blend == *b"mul " && r.opacity == 128), "the multiply square is a layer of its own in CMYK too");

    let gray = export(&doc, &opts(PsdOptions { color_model: ColorModel::Gray, layers: false, ..PsdOptions::default() }));
    let p = parse(&gray);
    assert_eq!((p.channels, p.mode), (1, 1));
    let px = merged(&gray);
    assert_eq!(pixel(&px, 100, 5, 50), [255, 255, 255, 255], "white paper");
    assert!((100..160).contains(&px[(20 * 100 + 20) * 4]), "red is a middle grey");

    // A CMYK black is black ink alone; no ink is 255.
    let mut b = DocBuilder::new(10.0, 10.0);
    b.rect(Rect::new(0.0, 0.0, 5.0, 10.0), Color::cmyk(0.0, 0.0, 0.0, 1.0), |_| {});
    let doc = b.build();
    let file = export(&doc, &opts(PsdOptions { color_model: ColorModel::Cmyk, layers: false, ..PsdOptions::default() }));
    let planes = merged_planes(&file, 4, 10, 10);
    assert_eq!(planes.iter().map(|p| p[0]).collect::<Vec<_>>(), [255, 255, 255, 0], "black ink");
    assert_eq!(planes.iter().map(|p| p[9]).collect::<Vec<_>>(), [255; 4], "no ink");
    // Layered: the layer's inks are the same under its alpha.
    let file = export(&doc, &opts(PsdOptions { color_model: ColorModel::Cmyk, ..PsdOptions::default() }));
    assert_eq!(merged_planes(&file, 5, 10, 10)[3][0], 0);
}

#[test]
fn the_profile_and_the_size_limit() {
    let doc = doc();
    let file = export(&doc, &RasterExportOptions::default());
    let resources = parse(&file).resources;
    let icc = resources.windows(6).position(|w| w == b"8BIM\x04\x0f").expect("the profile resource");
    assert!(u32_at(resources, icc + 8) > 100);
    let o = RasterExportOptions { ppi: 72.0 * 301.0, ..RasterExportOptions::default() };
    let err = Renderer::new().export_region(&doc, doc.artboards[0].rect, RasterFormat::Psd, &o).unwrap_err();
    assert!(err.contains(&MAX_SIDE.to_string()), "{err}");
}

/// The XMP packet is image resource 1060 as UTF-8, its length without the padding of an odd one,
/// layered or flat and in every color model. The rest of the file is what it is without the packet.
#[test]
fn an_xmp_packet_is_image_resource_1060() {
    let doc = doc();
    let packet = "<x>Zo\u{eb}</x>";
    // 11 bytes and one of padding.
    let padded = [&b"8BIM\x04\x24\0\0\0\0\0\x0b"[..], packet.as_bytes(), &[0]].concat();
    for (color_model, layers) in [(ColorModel::Rgb, true), (ColorModel::Rgb, false), (ColorModel::Cmyk, true), (ColorModel::Gray, false)] {
        let plain = opts(PsdOptions { color_model, layers, ..PsdOptions::default() });
        let with = RasterExportOptions { xmp: Some(packet.into()), ..plain.clone() };
        let (without, file) = (export(&doc, &plain), export(&doc, &with));
        let (p, q) = (parse(&without), parse(&file));
        assert_eq!(q.resources, [p.resources, &padded].concat(), "{color_model:?}, layers {layers}");
        // The layers' section comes after the resources, and ends where the merged image starts.
        assert_eq!(file.len(), without.len() + padded.len(), "{color_model:?}, layers {layers}");
        assert_eq!(file[q.image..], without[p.image..], "{color_model:?}, layers {layers}");
        let psd = craft_psd::PsdFile::from_bytes(&file).unwrap();
        assert_eq!(psd.resource(1060).map(|r| r.data.as_slice()), Some(packet.as_bytes()), "{color_model:?}, layers {layers}");
        assert_eq!(psd.layers().len(), p.records.len(), "{color_model:?}, layers {layers}");
    }
    // A flat file of a rendered image holds it too.
    let o = RasterExportOptions { xmp: Some(packet.into()), ..opts(PsdOptions { layers: false, ..PsdOptions::default() }) };
    let img = Renderer::new().render_region_with(&doc, doc.artboards[0].rect, 1.0, &o.render_options(RasterFormat::Psd));
    assert_eq!(o.encode(&img, RasterFormat::Psd).unwrap(), export(&doc, &o));
}

/// The limit is given, so the test needs no picture of 4 GB.
#[test]
fn layers_past_the_limit_are_an_error_when_they_are_added() {
    let doc = doc();
    let o = opts(PsdOptions { max_editability: true, ..PsdOptions::default() });
    let within =
        |o: &RasterExportOptions, limit: u64| psd::export_within(&mut Renderer::new(), &doc, doc.artboards[0].rect, o, limit).map(|(file, _)| file);
    let records = parse(&export(&doc, &o)).records;
    let held: u64 = records.iter().map(|r| r.data as u64).sum();
    assert!(records.len() > 1, "the document has several layers");
    assert!(records.iter().all(|r| (r.data as u64) < held), "no record alone holds it all");
    assert_eq!(within(&o, held).ok(), Some(export(&doc, &o)), "what fits is written as before");
    let e = within(&o, held - 1).err().unwrap_or_default();
    assert!(e.contains("4 GB"), "{e}");
    // Without layers there is nothing to count.
    let flat = opts(PsdOptions { layers: false, ..PsdOptions::default() });
    assert_eq!(within(&flat, 0).ok(), Some(export(&doc, &flat)));
}

/// A descriptor value as the format's specification lays it out.
#[derive(Debug, PartialEq)]
enum Item {
    Text(String),
    Enum(String, String),
    Long(i32),
    Doub(f64),
    Unit(String, f64),
    Object(String, Vec<(String, Item)>),
    Raw(Vec<u8>),
}

/// Reads an id (a four-character code after a zero length, else a length and its bytes) at `at`.
fn read_id(d: &[u8], at: &mut usize) -> String {
    let n = u32_at(d, *at);
    let len = if n == 0 { 4 } else { n };
    let s = String::from_utf8(d[*at + 4..*at + 4 + len].to_vec()).unwrap();
    *at += 4 + len;
    s
}

fn read_unicode(d: &[u8], at: &mut usize) -> String {
    let n = u32_at(d, *at);
    let units: Vec<u16> = (0..n).map(|i| u16_at(d, *at + 4 + i * 2)).collect();
    *at += 4 + n * 2;
    String::from_utf16(&units).unwrap().trim_end_matches('\0').to_string()
}

/// Reads a descriptor at `at`: its class and items.
fn read_descriptor(d: &[u8], at: &mut usize) -> (String, Vec<(String, Item)>) {
    read_unicode(d, at);
    let class = read_id(d, at);
    let count = u32_at(d, *at);
    *at += 4;
    let mut items = vec![];
    for _ in 0..count {
        let key = read_id(d, at);
        let ty = d[*at..*at + 4].to_vec();
        *at += 4;
        let f64_at = |at: usize| f64::from_be_bytes(d[at..at + 8].try_into().unwrap());
        let v = match &ty[..] {
            b"TEXT" => Item::Text(read_unicode(d, at)),
            b"enum" => Item::Enum(read_id(d, at), read_id(d, at)),
            b"long" => {
                *at += 4;
                Item::Long(u32_at(d, *at - 4) as i32)
            }
            b"doub" => {
                *at += 8;
                Item::Doub(f64_at(*at - 8))
            }
            b"UntF" => {
                let unit = String::from_utf8(d[*at..*at + 4].to_vec()).unwrap();
                *at += 12;
                Item::Unit(unit, f64_at(*at - 8))
            }
            b"Objc" => {
                let (class, items) = read_descriptor(d, at);
                Item::Object(class, items)
            }
            b"tdta" => {
                let n = u32_at(d, *at);
                *at += 4 + n;
                Item::Raw(d[*at - n..*at].to_vec())
            }
            other => panic!("unexpected item type {other:?}"),
        };
        items.push((key, v));
    }
    (class, items)
}

/// A type tool object: its transform, its text descriptor and its warp descriptor.
struct TypeTool {
    transform: [f64; 6],
    text: Vec<(String, Item)>,
    warp: (String, Vec<(String, Item)>),
}

fn type_tool(d: &[u8]) -> TypeTool {
    assert_eq!(u16_at(d, 0), 1, "version");
    let transform = std::array::from_fn(|i| f64::from_be_bytes(d[2 + i * 8..10 + i * 8].try_into().unwrap()));
    assert_eq!((u16_at(d, 50), u32_at(d, 52)), (50, 16), "text and descriptor versions");
    let mut at = 56;
    let (class, text) = read_descriptor(d, &mut at);
    assert_eq!(class, "TxLr");
    assert_eq!((u16_at(d, at), u32_at(d, at + 2)), (1, 16), "warp and descriptor versions");
    at += 6;
    let warp = read_descriptor(d, &mut at);
    assert_eq!(d.len(), (at + 16).next_multiple_of(2), "the four warped bounds end the block (padded to an even length)");
    TypeTool { transform, text, warp }
}

fn item<'a>(items: &'a [(String, Item)], key: &str) -> &'a Item {
    &items.iter().find(|(k, _)| k == key).unwrap_or_else(|| panic!("no {key}")).1
}

/// `s` as the text engine stores a string: UTF-16BE after a byte order mark.
fn engine_string(s: &str) -> Vec<u8> {
    [0xFE, 0xFF].into_iter().chain(s.encode_utf16().flat_map(u16::to_be_bytes)).collect()
}

fn type_node(b: &mut DocBuilder, origin: (f64, f64), text: &str, f: impl FnOnce(&mut vectorcraft_doc::TextObject)) -> Node {
    use vectorcraft_doc::{CharStyle, NodeKind, TextObject};
    let style = CharStyle { size: 12.0, fill: vectorcraft_color::Paint::solid(Color::rgb8(0, 0, 0)), ..CharStyle::default() };
    let mut t = TextObject::point(craft_geom::Point::new(origin.0, origin.1), text, style);
    f(&mut t);
    Node::new(b.alloc(), NodeKind::Text(Box::new(t)))
}

/// Layer 1: a red square, point type, a blue square.
fn type_doc() -> Document {
    let mut b = DocBuilder::new(100.0, 60.0);
    b.rect(Rect::new(0.0, 0.0, 30.0, 30.0), Color::rgb8(255, 0, 0), |_| {});
    let t = type_node(&mut b, (20.0, 40.0), "Hi\nyou", |_| {});
    b.add(t);
    b.rect(Rect::new(60.0, 10.0, 90.0, 40.0), Color::rgb8(0, 0, 255), |_| {});
    b.build()
}

#[test]
fn preserve_text_writes_point_type_as_a_type_layer_between_pixel_layers() {
    let doc = type_doc();
    let o = RasterExportOptions { ppi: 144.0, ..opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }) };
    let file = export(&doc, &o);
    let p = parse(&file);
    let rows: Vec<(&str, Option<usize>, bool)> = p.records.iter().map(|r| (r.name.as_str(), r.divider, r.type_tool.is_some())).collect();
    assert_eq!(
        rows,
        [
            ("</Layer group>", Some(3), false),
            ("Layer 1", None, false),
            ("Hi\nyou", None, true),
            ("Layer 1", None, false),
            ("Layer 1", Some(1), false),
        ],
        "the layer becomes a group: the art below the type, the type layer, the art above it"
    );
    assert_eq!(p.records[1].rect, [0, 0, 60, 60], "the red square alone, at 2 pixels a point");
    assert_eq!(p.records[3].rect, [20, 120, 80, 180], "the blue square alone");
    assert_ne!(p.records[2].rect, [0; 4], "the type layer keeps its pixels");

    let t = type_tool(p.records[2].type_tool.as_deref().unwrap());
    assert_eq!(t.transform, [1.0, 0.0, 0.0, 1.0, 40.0, 80.0], "the first baseline's start, in pixels");
    assert_eq!(item(&t.text, "Txt "), &Item::Text("Hi\ryou".into()));
    assert_eq!(item(&t.text, "Ornt"), &Item::Enum("Ornt".into(), "Hrzn".into()));
    let Item::Object(_, bounds) = item(&t.text, "bounds") else { panic!("bounds") };
    let [l, top, r, bottom] = ["Left", "Top ", "Rght", "Btom"].map(|k| match item(bounds, k) {
        Item::Unit(_, v) => *v,
        other => panic!("{other:?}"),
    });
    assert!(l < 4.0 && top < 0.0 && r > l && bottom > 24.0, "the ink around the baselines: {l} {top} {r} {bottom}");
    assert_eq!(t.warp.0, "warp");
    assert_eq!(item(&t.warp.1, "warpStyle"), &Item::Enum("warpStyle".into(), "warpNone".into()));

    let Item::Raw(engine) = item(&t.text, "EngineData") else { panic!("EngineData") };
    let has = |needle: &[u8]| engine.windows(needle.len()).any(|w| w == needle);
    assert!(has(&engine_string("Hi\ryou\r")), "the text ends with a paragraph break");
    assert!(has(b"/FontSize 24.0"), "the size in pixels at 144 ppi");
    assert!(has(b"/RunLengthArray [ 3 4 ]"), "a paragraph run per paragraph, breaks counted");
    assert!(has(b"/RunLengthArray [ 7 ]"), "one style run over the text and the closing break");
    assert!(has(b"/Values [ 1.0 0.0 0.0 0.0 ]"), "black");
    assert!(has(b"/ShapeType 0"), "point type");
    assert!(has(b"/UseFractionalGlyphWidths true"), "Fractional Widths on");

    // A reader takes the file, and the merged image is the same render.
    assert_eq!(craft_psd::PsdFile::from_bytes(&file).unwrap().layers().len(), p.records.len());
    let plain = export(&doc, &RasterExportOptions { ppi: 144.0, ..opts(PsdOptions::default()) });
    assert_eq!(merged(&file), merged(&plain));
    assert_eq!(parse(&plain).records.iter().filter(|r| r.type_tool.is_some()).count(), 0, "off: no type layers");
}

#[test]
fn a_type_layer_keeps_a_forced_line_break_inside_its_paragraph() {
    let mut b = DocBuilder::new(100.0, 60.0);
    let t = type_node(&mut b, (20.0, 20.0), "Hi\u{2028}you", |_| {});
    b.add(t);
    let file = export(&b.build(), &opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }));
    let p = parse(&file);
    let t = type_tool(p.records.iter().find_map(|r| r.type_tool.as_deref()).expect("a type layer"));
    assert_eq!(item(&t.text, "Txt "), &Item::Text("Hi\u{3}you".into()));
    let Item::Raw(engine) = item(&t.text, "EngineData") else { panic!("EngineData") };
    let has = |needle: &[u8]| engine.windows(needle.len()).any(|w| w == needle);
    assert!(has(&engine_string("Hi\u{3}you\r")), "one paragraph break, at the end");
}

#[test]
fn type_a_type_layer_cant_draw_stays_pixels() {
    use craft_geom::PathData;
    use vectorcraft_doc::{NodeKind, TextKind};
    let mut b = DocBuilder::new(100.0, 60.0);
    let area = type_node(&mut b, (10.0, 20.0), "Area", |t| {
        t.kind = TextKind::Area { frame: PathData::from_bezpath(&craft_geom::Shape::to_path(&Rect::new(5.0, 5.0, 60.0, 50.0), 0.1)) };
    });
    b.add(area);
    let stroked = type_node(&mut b, (10.0, 50.0), "Stroked", |t| {
        t.runs[0].style.stroke = vectorcraft_color::Paint::solid(Color::rgb8(255, 0, 0));
        t.runs[0].style.stroke_width = 1.0;
    });
    b.add(stroked);
    let kerned = type_node(&mut b, (40.0, 50.0), "Kerned", |t| t.runs[0].style.kerning = Some(50.0));
    b.add(kerned);
    let indented = type_node(&mut b, (70.0, 50.0), "Indented", |t| t.para.first_line_indent = 4.0);
    b.add(indented);
    let listed = type_node(&mut b, (10.0, 35.0), "Listed", |t| t.para.list = Some(vectorcraft_doc::text::ParaList::default()));
    b.add(listed);
    let system = type_node(&mut b, (40.0, 35.0), "System", |t| t.system_layout = true);
    b.add(system);
    let hanging = type_node(&mut b, (70.0, 35.0), "\"Hung\"", |t| t.optical_margin = true);
    b.add(hanging);
    let tabbed = type_node(&mut b, (10.0, 10.0), "a\tb", |t| {
        t.para.tabs = vec![vectorcraft_doc::TabStop { position: 30.0, align: Default::default(), leader: String::new(), align_on: '.' }];
    });
    b.add(tabbed);
    let leading = type_node(&mut b, (40.0, 10.0), "Auto", |t| t.para.justification.auto_leading = 150.0);
    b.add(leading);
    let balanced = type_node(&mut b, (40.0, 20.0), "Std", |t| t.para.composer = vectorcraft_doc::Composer::StandardBalanced);
    b.add(balanced);
    // Hebrew: right to left from its first strong character, so Auto alignment is right. In an
    // installed font that covers it when there is one; otherwise its font lacks it.
    let hebrew_face = vectorcraft_text::FontDb::global().face_covering('ש');
    let hebrew = type_node(&mut b, (70.0, 10.0), "שלום", |t| {
        if let Some(f) = &hebrew_face {
            (t.runs[0].style.font_family, t.runs[0].style.font_style) = (f.family.clone(), f.style.clone());
        }
    });
    b.add(hebrew);
    let tracked = type_node(&mut b, (10.0, 58.0), "Tracked", |t| t.runs[0].style.tracking = 0.5);
    b.add(tracked);
    let british = type_node(&mut b, (70.0, 58.0), "Colour", |t| t.runs[0].style.language = Some("en-GB".into()));
    b.add(british);
    // Drawn partly with a fallback font: the bundled fonts have no 縦.
    let fallback = type_node(&mut b, (40.0, 58.0), "A縦", |_| {});
    b.add(fallback);
    // Drawn wholly with a fallback font: its own isn't available.
    let missing = type_node(&mut b, (70.0, 20.0), "Ab", |t| t.runs[0].style.font_family = "Nonexistent Sans Probe".into());
    b.add(missing);
    let mut doc = b.build();
    let with = |o: PsdOptions| export(&doc, &opts(o));
    assert_eq!(with(PsdOptions { preserve_text: true, ..PsdOptions::default() }), with(PsdOptions::default()), "one pixel layer either way");

    // An empty point type object has no text to edit.
    let empty =
        Node::new(doc.alloc_id(), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "", Default::default()))));
    doc.insert(Some(doc.layers[0].id), usize::MAX, empty).unwrap();
    let file = export(&doc, &opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }));
    let records = parse(&file).records;
    assert!(!records.is_empty());
    assert!(records.iter().all(|r| r.type_tool.is_none()));
}

/// All Caps type is a type layer when its font has the capitals it is drawn in, whether or not the
/// font has the letters as typed; with a capital from another font it stays pixels.
#[test]
fn all_caps_type_is_a_type_layer_when_its_font_has_the_capitals() {
    let style = vectorcraft_doc::CharStyle::default();
    let face = vectorcraft_text::FontDb::global().face(&style.font_family, &style.font_style).unwrap();
    let find = |typed: bool, capital: bool| {
        (0x80..0x3000u32)
            .filter_map(char::from_u32)
            .find(|&c| {
                let mut up = c.to_uppercase();
                up.len() == 1 && face.covers(c) == typed && up.next().is_some_and(|u| u != c && face.covers(u) == capital)
            })
            .unwrap_or_else(|| panic!("no letter with typed {typed} and capital {capital} in {}", face.family))
    };
    for (c, all_caps, editable) in
        [(find(false, true), true, true), (find(false, true), false, false), (find(true, false), true, false), (find(true, false), false, true)]
    {
        let mut b = DocBuilder::new(100.0, 60.0);
        let t = type_node(&mut b, (20.0, 40.0), &c.to_string(), |t| t.runs[0].style.all_caps = all_caps);
        b.add(t);
        let file = export(&b.build(), &opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }));
        assert_eq!(parse(&file).records.iter().any(|r| r.type_tool.is_some()), editable, "{c:?}, All Caps {all_caps}");
    }
}

/// A letter typed with a combining mark is drawn with its font's composed letter, so it is a type
/// layer without a glyph for the mark. A mark in a color of its own is drawn with another font.
#[test]
fn a_letter_with_a_mark_is_a_type_layer_when_its_font_has_the_composed_letter() {
    use vectorcraft_doc::{CharStyle, TextRun};

    const FAMILY: &str = "Type Layer Accents Test";
    let font = vectorcraft_text::test_fonts::limited_font(FAMILY, "TypeLayerAccentsTest-Regular", "eé").expect("the test font builds");
    assert_eq!(vectorcraft_text::FontDb::global().add_font(font), 1);
    let red = vectorcraft_color::Paint::solid(Color::rgb8(255, 0, 0));
    for (letter, colored_mark, editable) in [("e\u{301}", None, true), ("e\u{302}", None, false), ("e", Some("\u{301}"), false)] {
        let mut b = DocBuilder::new(100.0, 60.0);
        let t = type_node(&mut b, (20.0, 40.0), letter, |t| {
            (t.runs[0].style.font_family, t.runs[0].style.font_style) = (FAMILY.into(), "Regular".into());
            let style = CharStyle { fill: red.clone(), ..t.runs[0].style.clone() };
            t.runs.extend(colored_mark.map(|mark| TextRun::new(mark, style)));
        });
        b.add(t);
        let file = export(&b.build(), &opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }));
        assert_eq!(parse(&file).records.iter().any(|r| r.type_tool.is_some()), editable, "{letter:?} and {colored_mark:?}");
    }
}

/// Type in a Standard composer is a type layer when that composer sets all its characters as the Middle
/// Eastern & South Asian ones do. With a character of a script it leaves unshaped, the type stays pixels.
#[test]
fn standard_composer_type_is_a_type_layer_without_complex_scripts() {
    use vectorcraft_doc::Composer;
    use vectorcraft_text::test_fonts::{MATRA_FAMILY, matra_font};

    // It has the Devanagari letter Ka.
    vectorcraft_text::FontDb::global().add_font(matra_font().expect("the test font builds"));
    for (text, composer, editable) in [
        ("Ab", Composer::StandardSingleLine, true),
        ("Ab", Composer::StandardEveryLine, true),
        ("Ab", Composer::StandardBalanced, false),
        ("क", Composer::EveryLine, true),
        ("क", Composer::StandardEveryLine, false),
    ] {
        let mut b = DocBuilder::new(100.0, 60.0);
        let t = type_node(&mut b, (20.0, 40.0), text, |t| {
            if text == "क" {
                (t.runs[0].style.font_family, t.runs[0].style.font_style) = (MATRA_FAMILY.into(), "Regular".into());
            }
            t.para.composer = composer;
        });
        b.add(t);
        let file = export(&b.build(), &opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }));
        assert_eq!(parse(&file).records.iter().any(|r| r.type_tool.is_some()), editable, "{text:?} in {composer:?}");
    }
}

/// A run without text draws nothing, so its font need not be available.
#[test]
fn an_empty_run_in_a_missing_font_does_not_keep_type_from_a_type_layer() {
    use vectorcraft_doc::{CharStyle, TextRun};

    for (text, tracking, editable) in [("", 0.0, true), ("", 0.5, true), ("\n", 0.0, false), ("x", 0.0, false)] {
        let mut b = DocBuilder::new(100.0, 60.0);
        let t = type_node(&mut b, (20.0, 40.0), "Hi", |t| {
            let missing = CharStyle { font_family: "Missing Family 28665".into(), tracking, ..t.runs[0].style.clone() };
            t.runs.push(TextRun::new(text, missing));
        });
        b.add(t);
        let file = export(&b.build(), &opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }));
        assert_eq!(parse(&file).records.iter().any(|r| r.type_tool.is_some()), editable, "{text:?} with tracking {tracking}");
    }
}

#[test]
fn vertical_type_and_maximum_editability() {
    let mut b = DocBuilder::new(100.0, 60.0);
    b.rect(Rect::new(0.0, 0.0, 10.0, 10.0), Color::rgb8(255, 0, 0), |_| {});
    let t = type_node(&mut b, (50.0, 10.0), "Up", |t| t.vertical = true);
    b.add(t);
    let hidden = type_node(&mut b, (10.0, 50.0), "Hidden", |_| {});
    b.add(Node { visible: false, ..hidden });
    let doc = b.build();
    let o = opts(PsdOptions { preserve_text: true, max_editability: true, hidden_layers: true, ..PsdOptions::default() });
    let file = export(&doc, &o);
    let p = parse(&file);
    let rows: Vec<(&str, bool, bool)> = p.records.iter().map(|r| (r.name.as_str(), r.type_tool.is_some(), r.hidden)).collect();
    let square = doc.layers[0].children().unwrap()[0].display_name();
    assert_eq!(
        rows,
        [("</Layer group>", false, false), (square.as_str(), false, false), ("Up", true, false), ("Hidden", true, true), ("Layer 1", false, false)],
        "each object a layer of its own; hidden type is a hidden type layer"
    );
    let t = type_tool(p.records[2].type_tool.as_deref().unwrap());
    assert_eq!(item(&t.text, "Ornt"), &Item::Enum("Ornt".into(), "Vrtc".into()));
    let Item::Raw(engine) = item(&t.text, "EngineData") else { panic!("EngineData") };
    assert!(engine.windows(19).any(|w| w == b"/WritingDirection 2"), "vertical writing");
}

/// Type whose file draws its letters apart where the font could join them has ligatures off in its type
/// layer, in the text's style run and in the normal style. Other type leaves them as they are by default.
#[test]
fn type_drawn_without_ligatures_has_them_off_in_its_type_layer() {
    for (separate, count) in [(true, 2), (false, 0)] {
        let mut b = DocBuilder::new(100.0, 60.0);
        let t = type_node(&mut b, (10.0, 30.0), "office", |t| t.keep_source_spacing(None, separate));
        b.add(t);
        let file = export(&b.build(), &opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }));
        let p = parse(&file);
        let record = p.records.iter().find(|r| r.type_tool.is_some()).expect("a type layer");
        let t = type_tool(record.type_tool.as_deref().unwrap());
        let Item::Raw(engine) = item(&t.text, "EngineData") else { panic!("EngineData") };
        let needle = b"/Ligatures false";
        assert_eq!(engine.windows(needle.len()).filter(|w| *w == needle).count(), count, "separate letters: {separate}");
    }
}

#[test]
fn type_layer_keeps_fractional_widths_off() {
    let mut b = DocBuilder::new(100.0, 60.0);
    let t = type_node(&mut b, (10.0, 30.0), "Whole", |t| t.fractional_widths = false);
    b.add(t);
    let file = export(&b.build(), &opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }));
    let p = parse(&file);
    let record = p.records.iter().find(|r| r.type_tool.is_some()).expect("a type layer");
    let t = type_tool(record.type_tool.as_deref().unwrap());
    let Item::Raw(engine) = item(&t.text, "EngineData") else { panic!("EngineData") };
    let needle = b"/UseFractionalGlyphWidths false";
    assert!(engine.windows(needle.len()).any(|w| w == needle), "whole-point advances, as the pixels are drawn");
    // A type layer has no place for another width than 1 pt.
    let mut b = DocBuilder::new(100.0, 60.0);
    let t = type_node(&mut b, (10.0, 30.0), "Whole", |t| (t.fractional_widths, t.whole_width) = (false, 1.5));
    b.add(t);
    let file = export(&b.build(), &opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }));
    assert!(parse(&file).records.iter().all(|r| r.type_tool.is_none()));
}

/// The language type was made with, which a style replaced, is no part of its look.
#[test]
fn type_made_in_another_language_is_a_type_layer_once_a_style_replaced_it() {
    use vectorcraft_doc::text::NewTypeDefaults;
    let mut b = DocBuilder::new(100.0, 60.0);
    let made = NewTypeDefaults { language: Some("de"), char_align: None };
    let t = type_node(&mut b, (10.0, 30.0), "Styled", |t| t.runs[0].style.new_type = made);
    b.add(t);
    let file = export(&b.build(), &opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }));
    assert_eq!(parse(&file).records.iter().filter(|r| r.type_tool.is_some()).count(), 1);
}

#[test]
fn type_layer_keeps_the_anti_aliasing_method() {
    use vectorcraft_doc::text::TypeAntiAlias;
    let engine_anti_alias = |doc: &Document, o: &RasterExportOptions| {
        let file = export(doc, o);
        let p = parse(&file);
        let t = type_tool(p.records.iter().find_map(|r| r.type_tool.as_deref()).expect("a type layer"));
        let Item::Raw(engine) = item(&t.text, "EngineData") else { panic!("EngineData") };
        let at = engine.windows(11).position(|w| w == b"/AntiAlias ").expect("AntiAlias");
        let Item::Enum(_, method) = item(&t.text, "AntA") else { panic!("AntA") };
        (method.clone(), engine[at + 11])
    };
    let o = opts(PsdOptions { preserve_text: true, ..PsdOptions::default() });
    for (aa, key, number) in [
        (TypeAntiAlias::None, "Anno", b'0'),
        (TypeAntiAlias::Sharp, "AnSh", b'4'),
        (TypeAntiAlias::Crisp, "AnCr", b'1'),
        (TypeAntiAlias::Strong, "AnSt", b'2'),
    ] {
        let mut b = DocBuilder::new(100.0, 60.0);
        let t = type_node(&mut b, (10.0, 30.0), "Edges", |t| t.anti_alias = aa);
        b.add(t);
        let doc = b.build();
        assert_eq!(engine_anti_alias(&doc, &o), (key.to_string(), number), "{aa:?}");
        let hard = RasterExportOptions { anti_alias: crate::AntiAlias::None, ..o.clone() };
        assert_eq!(engine_anti_alias(&doc, &hard), ("Anno".to_string(), b'0'), "{aa:?} exported without anti-aliasing");
    }
}

#[test]
fn variation_selectors_and_joiners_need_no_glyph() {
    let mut b = DocBuilder::new(100.0, 60.0);
    // In English: USA, the default language, given by its tag.
    let t = type_node(&mut b, (10.0, 30.0), "A\u{FE0F}\u{200D}B\u{E0100}", |t| t.runs[0].style.language = Some("en-US".into()));
    b.add(t);
    let file = export(&b.build(), &opts(PsdOptions { preserve_text: true, ..PsdOptions::default() }));
    assert_eq!(parse(&file).records.iter().filter(|r| r.type_tool.is_some()).count(), 1);
}

#[test]
fn hidden_type_left_out_keeps_its_layer_whole() {
    let mut b = DocBuilder::new(100.0, 60.0);
    b.rect(Rect::new(0.0, 0.0, 30.0, 30.0), Color::rgb8(255, 0, 0), |_| {});
    let t = type_node(&mut b, (20.0, 40.0), "Hidden", |_| {});
    b.add(Node { visible: false, ..t });
    b.rect(Rect::new(60.0, 10.0, 90.0, 40.0), Color::rgb8(0, 0, 255), |_| {});
    let doc = b.build();
    let with = |o: PsdOptions| export(&doc, &opts(o));
    assert_eq!(with(PsdOptions { preserve_text: true, ..PsdOptions::default() }), with(PsdOptions::default()), "one pixel layer either way");
    let shown = parse(&with(PsdOptions { preserve_text: true, hidden_layers: true, ..PsdOptions::default() }))
        .records
        .iter()
        .filter(|r| r.type_tool.is_some() && r.hidden)
        .count();
    assert_eq!(shown, 1, "with hidden layers: a hidden type layer");
}

/// The records of `file` as `(name, blend mode, divider)`, bottom first.
fn rows(file: &[u8]) -> Vec<(String, [u8; 4], Option<usize>)> {
    parse(file).records.into_iter().map(|r| (r.name, r.blend, r.divider)).collect()
}

/// The PSD of `doc`'s first artboard, and the names of the objects whose blending it lost.
fn export_lost(doc: &Document, psd: PsdOptions) -> (Vec<u8>, Vec<String>) {
    let (file, report) = Renderer::new().export_psd(doc, doc.artboards[0].rect, &opts(psd)).unwrap();
    (file, report.lost.into_iter().map(|l| l.name).collect())
}

fn named(n: Node, name: &str) -> Node {
    Node { name: Some(name.into()), ..n }
}

fn multiply(n: Node) -> Node {
    Node { blend: BlendMode::Multiply, ..n }
}

/// Orange over the left half of the page on Layer 1, and on "Shading" what `f` adds.
fn shaded(f: impl FnOnce(&mut DocBuilder)) -> Document {
    let mut b = DocBuilder::new(100.0, 60.0);
    b.rect(Rect::new(0.0, 0.0, 50.0, 60.0), Color::rgb8(255, 128, 0), |_| {});
    b.layer("Shading");
    f(&mut b);
    b.build()
}

/// A grey square over the orange.
fn grey(b: &mut DocBuilder, name: &str) -> Node {
    named(b.rect_node(Rect::new(10.0, 10.0, 30.0, 30.0), Color::rgb8(200, 200, 200)), name)
}

#[test]
fn art_that_blends_with_the_layers_below_is_a_layer_of_its_own() {
    let doc = shaded(|b| {
        for (name, blend) in [("Under", BlendMode::Normal), ("Shade", BlendMode::Multiply), ("Over", BlendMode::Normal)] {
            let n = grey(b, name);
            b.add(Node { blend, ..n });
        }
    });
    let (file, lost) = export_lost(&doc, PsdOptions::default());
    let want = [
        ("Layer 1", *b"norm", None),
        ("</Layer group>", *b"norm", Some(3)),
        ("Shading", *b"norm", None),
        ("Shade", *b"mul ", None),
        ("Shading", *b"norm", None),
        ("Shading", *b"pass", Some(1)),
    ];
    assert_eq!(rows(&file), want.map(|(n, b, d)| (n.to_string(), b, d)), "the art under it, the square, the art over it");
    assert!(lost.is_empty(), "{lost:?}");
    assert_eq!(merged(&file), merged(&export(&doc, &opts(PsdOptions { max_editability: true, ..PsdOptions::default() }))));
}

/// A blending line beside the orange, whose nib alone paints over it, is a layer of its own too.
#[test]
fn brush_art_that_blends_with_the_layer_below_is_a_layer_of_its_own() {
    let doc = shaded(|b| {
        let line = nib_line(&mut b.doc, 57.0, 20.0, 40.0);
        b.add(multiply(named(line, "Shade")));
    });
    let (file, lost) = export_lost(&doc, PsdOptions::default());
    let layers: Vec<_> = rows(&file).into_iter().filter(|r| r.2 != Some(3)).map(|(n, b, _)| (n, b)).collect();
    assert_eq!(layers, [("Layer 1", *b"norm"), ("Shade", *b"mul "), ("Shading", *b"pass")].map(|(n, b)| (n.to_string(), b)));
    assert!(lost.is_empty(), "{lost:?}");
}

#[test]
fn blending_art_in_a_sublayer_or_a_group_is_split_out_of_it() {
    let doc = shaded(|b| {
        let (deep, plain) = (grey(b, "Deep"), grey(b, "Plain"));
        let group = named(Node::group(b.alloc(), vec![Arc::new(multiply(deep)), Arc::new(plain)]), "Group");
        let (shading, inner) = (b.layer, b.alloc());
        let inner = b.doc.insert(Some(shading), usize::MAX, Node::layer(inner, "Inner", LayerColor::Preset(2))).unwrap();
        b.doc.insert(Some(inner), usize::MAX, group).unwrap();
    });
    let (file, lost) = export_lost(&doc, PsdOptions::default());
    let groups: Vec<_> = rows(&file).into_iter().filter(|r| r.2 != Some(3)).map(|(n, b, d)| (n, b, d.is_some())).collect();
    let want = [
        ("Layer 1", *b"norm", false),
        ("Deep", *b"mul ", false),
        ("Group", *b"norm", false),
        ("Group", *b"pass", true),
        ("Inner", *b"pass", true),
        ("Shading", *b"pass", true),
    ];
    assert_eq!(groups, want.map(|(n, b, d)| (n.to_string(), b, d)));
    assert!(lost.is_empty(), "{lost:?}");

    // Maximum Editability writes a group as one layer, and splits it for the same reason.
    let (file, lost) = export_lost(&doc, PsdOptions { max_editability: true, ..PsdOptions::default() });
    assert!(rows(&file).contains(&("Deep".to_string(), *b"mul ", None)) && lost.is_empty(), "{lost:?}");
}

/// A line 7 pt beside the orange blends with it where its brush art, which reaches 10 pt from the
/// line, paints over the orange.
#[test]
fn a_brushed_stroke_blends_with_a_layer_that_only_its_brush_art_reaches() {
    let doc = shaded(|b| {
        let line = named(nib_line(&mut b.doc, 57.0, 20.0, 40.0), "Shade");
        b.add(multiply(line));
    });
    let (file, lost) = export_lost(&doc, PsdOptions::default());
    assert!(rows(&file).contains(&("Shade".to_string(), *b"mul ", None)), "{:?}", rows(&file));
    assert!(lost.is_empty(), "{lost:?}");
}

/// A layer stays one pixel layer, without a warning, when its blending art meets no layer below.
#[test]
fn a_layer_that_blends_with_nothing_below_stays_whole() {
    let whole = |doc: &Document| {
        let (file, lost) = export_lost(doc, PsdOptions::default());
        assert!(lost.is_empty(), "{lost:?}");
        assert!(parse(&file).records.iter().all(|r| r.divider.is_none()), "{:?}", rows(&file));
    };
    // The bottom layer: the squares blend with each other alone.
    let mut b = DocBuilder::new(100.0, 60.0);
    for name in ["Under", "Shade"] {
        let n = grey(&mut b, name);
        b.add(multiply(n));
    }
    whole(&b.build());
    // Beside the orange, and off the artboard.
    for x in [70.0, 400.0] {
        whole(&shaded(|b| _ = b.rect(Rect::new(x, 10.0, x + 20.0, 30.0), Color::rgb8(9, 9, 9), |n| n.blend = BlendMode::Multiply)));
    }
    // Isolated blending, a hidden object, a template sublayer.
    let mut isolated = shaded(|b| {
        let n = grey(b, "Shade");
        b.add(multiply(n));
    });
    let blending = isolated.clone();
    Arc::make_mut(&mut isolated.layers[1]).isolate = true;
    whole(&isolated);
    let mut hidden = blending.clone();
    Arc::make_mut(&mut Arc::make_mut(&mut hidden.layers[1]).children_mut().unwrap()[0]).visible = false;
    whole(&hidden);
    whole(&shaded(|b| {
        let n = grey(b, "Traced");
        let mut template = Node::layer(b.alloc(), "Template", LayerColor::Preset(2));
        if let vectorcraft_doc::NodeKind::Layer { template, children, .. } = &mut template.kind {
            *template = true;
            children.push(Arc::new(multiply(n)));
        }
        b.add(template);
    }));
    // Fully transparent, or over a layer that is.
    let mut clear = blending.clone();
    Arc::make_mut(&mut Arc::make_mut(&mut clear.layers[1]).children_mut().unwrap()[0]).opacity = 0.0;
    whole(&clear);
    let mut over_clear = blending.clone();
    Arc::make_mut(&mut over_clear.layers[0]).opacity = 0.0;
    whole(&over_clear);
    // Over a hidden layer, and on a page that is a knockout group.
    let mut over_hidden = blending.clone();
    Arc::make_mut(&mut over_hidden.layers[0]).visible = false;
    let (file, _) = export_lost(&over_hidden, PsdOptions { hidden_layers: true, ..PsdOptions::default() });
    assert_eq!(parse(&file).records.len(), 2);
    let mut knockout = blending;
    knockout.page_knockout = true;
    whole(&knockout);
}

/// The render puts the background color under the finished art: layers with blend modes go in a
/// group of their own over it, in normal blending, and other layers stay as they are.
#[test]
fn a_background_color_does_not_blend_with_the_art() {
    let o = RasterExportOptions { background: Some([0, 128, 255]), ..opts(PsdOptions::default()) };
    let mut doc = shaded(|b| {
        let n = grey(b, "Shade");
        b.add(multiply(n));
    });
    let got = rows(&export(&doc, &o));
    let want = [("Background", *b"norm", None), ("</Layer group>", *b"norm", Some(3)), ("Layer 1", *b"norm", None)];
    assert_eq!(got[..3], want.map(|(n, b, d)| (n.to_string(), b, d)));
    assert!(got.contains(&("Shade".to_string(), *b"mul ", None)), "{got:?}");
    assert_eq!(got.last(), Some(&("Artwork".to_string(), *b"norm", Some(1))));
    // Alone on the page, the square blends with nothing.
    doc.layers.remove(0);
    let names: Vec<String> = rows(&export(&doc, &o)).into_iter().map(|r| r.0).collect();
    assert_eq!(names, ["Background", "Shading"]);
}

/// The layers a blend mode splits off, and the group over the background, count toward the limit.
/// Past it no layer is split, and the file is still written when whole layers fit.
#[test]
fn layers_split_for_blend_modes_past_the_limit_stay_whole() {
    let doc = shaded(|b| {
        let n = grey(b, "Shade");
        b.add(multiply(n));
    });
    let o = RasterExportOptions { background: Some([0, 128, 255]), ..opts(PsdOptions::default()) };
    let within = |limit: u64| psd::export_within(&mut Renderer::new(), &doc, doc.artboards[0].rect, &o, limit);
    let held = |file: &[u8]| -> u64 { parse(file).records.iter().map(|r| r.data as u64).sum() };
    let split = export(&doc, &o);
    assert_eq!(rows(&split).last(), Some(&("Artwork".to_string(), *b"norm", Some(1))));
    let (fits, report) = within(held(&split)).unwrap();
    assert_eq!((fits, report.lost), (split.clone(), vec![]), "what fits is written as before");
    let (whole, report) = within(held(&split) - 1).unwrap();
    let names: Vec<String> = rows(&whole).into_iter().map(|r| r.0).collect();
    assert_eq!(names, ["Background", "Layer 1", "Shading"]);
    assert_eq!(report.art.iter().map(|n| n.display_name()).collect::<Vec<_>>(), ["Layer 1", "Shading"], "the art of the written layers only");
    assert_eq!(report.lost.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Shading"]);
    // Whole layers that don't fit are an error.
    let e = within(held(&whole) - 1).err().unwrap_or_default();
    assert!(e.contains("4 GB"), "{e}");
}

/// Blending that no PSD layer can hold: the layer stays one pixel layer, as it is drawn alone, and
/// the export names it.
#[test]
fn blending_that_cant_be_split_out_is_reported() {
    use vectorcraft_doc::{AppearanceItem, Effect, Knockout, OpacityMask};
    let shade = |b: &mut DocBuilder| {
        let n = grey(b, "Shade");
        b.add(multiply(n));
    };
    let with = |f: &dyn Fn(&mut Node)| {
        let mut doc = shaded(shade);
        f(Arc::make_mut(&mut doc.layers[1]));
        doc
    };
    let mask = DocBuilder::new(100.0, 60.0).rect_node(Rect::new(0.0, 0.0, 60.0, 60.0), Color::rgb8(255, 255, 255));
    let clipped = shaded(|b| {
        let clip = b.rect_node(Rect::new(0.0, 0.0, 20.0, 60.0), Color::rgb8(255, 255, 255));
        let n = grey(b, "Shade");
        b.group(vec![clip, multiply(n)], true);
    });
    // Over members in normal blending.
    let mut layer_fill = shaded(|b| {
        let n = grey(b, "Plain");
        b.add(n);
    });
    let layer = Arc::make_mut(&mut layer_fill.layers[1]);
    layer.appearance.items = layer.children().unwrap()[0].appearance.items.clone();
    if let Some(AppearanceItem::Fill(f)) = layer.appearance.items.first_mut() {
        f.blend = BlendMode::Multiply;
    }
    let mut unpainted = layer_fill.clone();
    if let Some(item) = Arc::make_mut(&mut unpainted.layers[1]).appearance.items.first_mut() {
        *item.paint_mut() = vectorcraft_color::Paint::None;
    }
    assert!(export_lost(&unpainted, PsdOptions::default()).1.is_empty(), "a fill of None blends nothing");
    // The layer's fill paints the shapes of its members, and a symbol instance gives it none.
    let mut shapeless = layer_fill.clone();
    let member = &mut Arc::make_mut(&mut shapeless.layers[1]).children_mut().unwrap()[0];
    let kind = vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Plain".into(), xf: craft_geom::Affine::IDENTITY };
    let square = std::mem::replace(member, Arc::new(Node::new(vectorcraft_doc::NodeId(901), kind)));
    let art = Arc::new(Node::group(vectorcraft_doc::NodeId(900), vec![square.clone()]));
    shapeless.symbols.push(vectorcraft_doc::Symbol { name: "Plain".into(), art, dynamic: false });
    assert!(export_lost(&shapeless, PsdOptions::default()).1.is_empty(), "a fill with no shape to paint blends nothing");
    // These effects work on what the fill has painted: none of them gives it a shape.
    for id in ["blur.gaussian", "stylize.dropShadow", "cropMarks", "addon.color.halftone"] {
        let mut doc = shapeless.clone();
        let effect = Effect { id: id.into(), params: serde_json::json!({}), visible: true };
        Arc::make_mut(&mut doc.layers[1]).appearance.effects.push(effect);
        assert!(export_lost(&doc, PsdOptions::default()).1.is_empty(), "{id} gives a fill no shape to paint");
    }
    // Pathfinder makes shapes of the instances, which the fill then paints.
    let mut added = shapeless.clone();
    let add = Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true };
    Arc::make_mut(&mut added.layers[1]).appearance.effects.push(add);
    assert_eq!(export_lost(&added, PsdOptions::default()).1, ["Shading"], "a Pathfinder effect over an instance");
    // A clipping layer's fill paints the outline of its clipping path, a hidden one too.
    if let vectorcraft_doc::NodeKind::Layer { clip, children, .. } = &mut Arc::make_mut(&mut shapeless.layers[1]).kind {
        *clip = true;
        let mut outline = Node::clone(&square);
        outline.visible = false;
        if let vectorcraft_doc::NodeKind::Path { clipping, .. } = &mut outline.kind {
            *clipping = true;
        }
        children.insert(0, Arc::new(outline));
    }
    assert_eq!(export_lost(&shapeless, PsdOptions::default()).1, ["Shading"], "a hidden clipping path");
    let mut clip_layer = shaded(|b| {
        let clip = b.rect_node(Rect::new(0.0, 0.0, 20.0, 60.0), Color::rgb8(255, 255, 255));
        b.add(clip);
        shade(b);
    });
    if let vectorcraft_doc::NodeKind::Layer { clip, children, .. } = &mut Arc::make_mut(&mut clip_layer.layers[1]).kind {
        *clip = true;
        if let vectorcraft_doc::NodeKind::Path { clipping, .. } = &mut Arc::make_mut(&mut children[0]).kind {
            *clipping = true;
        }
    }
    let filled = shaded(|b| {
        let mut n = grey(b, "Shade");
        if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
            f.blend = BlendMode::Multiply;
        }
        b.add(n);
    });
    // An instance of a symbol that holds an instance of the one with the multiply square.
    let mut symbols = shaded(|b| {
        let square = grey(b, "Shade");
        let instance = |b: &mut DocBuilder, symbol: &str| {
            let kind = vectorcraft_doc::NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY };
            Node::new(b.alloc(), kind)
        };
        for (name, art) in [("Outer", instance(b, "Inner")), ("Inner", multiply(square))] {
            let art = Arc::new(Node::group(b.alloc(), vec![Arc::new(art)]));
            b.doc.symbols.push(vectorcraft_doc::Symbol { name: name.into(), art, dynamic: false });
        }
        let placed = instance(b, "Outer");
        b.add(placed);
    });
    assert_eq!(export_lost(&symbols, PsdOptions::default()).1, ["Shading"]);
    Arc::make_mut(&mut symbols.symbols[0].art).isolate = true;
    assert!(export_lost(&symbols, PsdOptions::default()).1.is_empty(), "an isolated symbol blends with nothing below");
    // The instance's own blend mode for an object of its symbol's art.
    let mut dynamic = symbols.clone();
    Arc::make_mut(&mut dynamic.symbols[0].art).isolate = false;
    let inner = Arc::make_mut(&mut dynamic.symbols[1].art);
    Arc::make_mut(&mut inner.children_mut().unwrap()[0]).blend = BlendMode::Normal;
    assert!(export_lost(&dynamic, PsdOptions::default()).1.is_empty(), "no blend mode is left");
    let placed = Arc::make_mut(&mut Arc::make_mut(&mut dynamic.layers[1]).children_mut().unwrap()[0]);
    let over = vectorcraft_doc::SymbolOverride { path: vec![0], blend: Some(BlendMode::Multiply), ..Default::default() };
    placed.extras_mut().symbol_overrides.push(over);
    assert_eq!(export_lost(&dynamic, PsdOptions::default()).1, ["Shading"]);
    // The instance's own paint for a fill in Multiply that has none. At 0% it draws nothing.
    for (painted, opacity) in [(false, 1.0), (true, 1.0), (true, 0.0)] {
        let doc = shaded(|b| {
            let mut square = grey(b, "Shade");
            let Some(AppearanceItem::Fill(fill)) = square.appearance.items.first_mut() else { panic!("a filled square") };
            (fill.blend, fill.opacity, fill.paint) = (BlendMode::Multiply, opacity, vectorcraft_color::Paint::None);
            let art = Arc::new(Node::group(b.alloc(), vec![Arc::new(square)]));
            b.doc.symbols.push(vectorcraft_doc::Symbol { name: "Mark".into(), art, dynamic: true });
            let kind = vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY };
            let mut placed = Node::new(b.alloc(), kind);
            if painted {
                let fill = Some(vectorcraft_color::Paint::solid(Color::rgb8(200, 200, 200)));
                placed.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { path: vec![0], fill, ..Default::default() });
            }
            b.add(placed);
        });
        let want: &[&str] = if painted && opacity > 0.0 { &["Shading"] } else { &[] };
        assert_eq!(export_lost(&doc, PsdOptions::default()).1, want, "the instance paints the fill: {painted}, at {opacity}");
    }
    let effect = Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true };
    for (what, doc) in [
        ("an opacity mask", with(&|l| l.extras_mut().mask = Some(Box::new(OpacityMask::new(mask.clone(), true))))),
        ("knockout", with(&|l| l.knockout = Knockout::On)),
        ("a Pathfinder effect", with(&|l| l.appearance.effects.push(effect.clone()))),
        ("the layer's own blend mode", with(&|l| l.blend = BlendMode::Screen)),
        ("the layer's own fill", layer_fill),
        ("a clip layer", clip_layer),
        ("a clip group", clipped),
        ("a fill's blend mode", filled),
    ] {
        let (file, lost) = export_lost(&doc, PsdOptions::default());
        assert_eq!(lost, ["Shading"], "{what}");
        assert_eq!(parse(&file).records.len(), 2, "{what}: one pixel layer");
        // Nothing is lost while the layer is hidden.
        let mut hidden = doc;
        Arc::make_mut(&mut hidden.layers[1]).visible = false;
        assert!(export_lost(&hidden, PsdOptions { hidden_layers: true, ..PsdOptions::default() }).1.is_empty(), "{what}, hidden");
    }
}

/// A placed document or a brushed stroke whose art blends can't be split into layers that blend as it
/// does, directly or in a symbol. One whose art does not blend, or that a group isolates, loses nothing.
#[test]
fn blending_in_a_placed_file_or_brush_art_is_reported() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, ImageBlob, LinkInfo, NodeKind, PlacedDocument, Symbol, placed_document};

    /// A 100 × 60 file with `art`, placed over the page. The file holds the images and brushes that `b` holds
    /// so far.
    fn placed(b: &mut DocBuilder, key: &str, art: Node) -> Node {
        let mut file = Document::new(100.0, 60.0);
        file.images = b.doc.images.clone();
        file.unknown = b.doc.unknown.clone();
        let p = PlacedDocument {
            link: LinkInfo::new("/art/card.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 60.0,
            xf: craft_geom::Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        placed_document::prime(&p, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 100.0, 60.0)));
        b.doc.images.insert(key.into(), blob);
        Node::new(b.alloc(), NodeKind::PlacedDocument(Box::new(p)))
    }
    fn brushed(b: &mut DocBuilder, art: Node, paint: Paint) -> Node {
        store(&mut b.doc, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut look = Appearance::basic(Paint::None, paint, 1.0);
        look.stroke_mut().unwrap().brush = Some("Brush".into());
        Node::path(b.alloc(), craft_geom::shapes::line((10.0, 20.0).into(), (90.0, 20.0).into()), look)
    }
    let black = Paint::solid(Color::BLACK);
    for file in [true, false] {
        let lost = |blend: BlendMode, how: &str| {
            let doc = shaded(|b| {
                let art = Node { blend, ..grey(b, "Shade") };
                let n = if file {
                    let art = Node::group(b.alloc(), vec![Arc::new(art)]);
                    placed(b, &format!("psd-blending {blend:?}, {how}"), art)
                } else {
                    brushed(b, art, black.clone())
                };
                let n = match how {
                    "symbol" => {
                        let art = Arc::new(Node::group(b.alloc(), vec![Arc::new(n)]));
                        b.doc.symbols.push(Symbol { name: "Mark".into(), art, dynamic: false });
                        Node::new(b.alloc(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY })
                    }
                    "isolated" => Node { isolate: true, ..Node::group(b.alloc(), vec![Arc::new(n)]) },
                    _ => n,
                };
                b.add(n);
            });
            export_lost(&doc, PsdOptions::default()).1
        };
        for how in ["direct", "symbol"] {
            assert_eq!(lost(BlendMode::Multiply, how), ["Shading"], "{how}, file {file}");
            assert!(lost(BlendMode::Normal, how).is_empty(), "{how}, file {file}: the art does not blend");
        }
        assert!(lost(BlendMode::Multiply, "isolated").is_empty(), "file {file}");
    }
    let unpainted = shaded(|b| {
        let art = multiply(grey(b, "Shade"));
        let n = brushed(b, art, Paint::None);
        b.add(n);
    });
    assert!(export_lost(&unpainted, PsdOptions::default()).1.is_empty(), "a stroke of None draws no brush art");
    let preview = first_artboard_png(&doc(), 32).unwrap().unwrap();
    // Whether the file is in a brush, in another file, and that file in a brush.
    for how in [[false; 3], [true, false, false], [false, true, false], [true, true, false], [false, true, true]] {
        let [in_brush, in_file, file_in_brush] = how;
        let build = |state: &str| {
            shaded(|b| {
                let art = multiply(grey(b, "Shade"));
                let art = Node::group(b.alloc(), vec![Arc::new(art)]);
                let mut n = placed(b, "psd-blending preview", art);
                if state != "read" {
                    let NodeKind::PlacedDocument(mut p) = n.kind else { panic!("a placed document") };
                    p.key = format!("psd-blending {state}");
                    assert!(p.preview_image(&preview).is_some(), "the preview is a picture");
                    let mut blob = ImageBlob::new("image/png", preview.clone());
                    blob.proxy = Some(blob.bytes.clone());
                    // The document holds only the preview of a linked file that has not been read, and an embedded
                    // file that cannot be read beside its preview.
                    if state == "embedded" {
                        blob.mime = "application/json".into();
                        blob.bytes = Arc::new(b"not a document".to_vec());
                    }
                    b.doc.images.insert(p.key.clone(), blob);
                    n = Node::new(b.alloc(), NodeKind::PlacedDocument(p));
                }
                if in_brush {
                    n = brushed(b, n, black.clone());
                }
                if in_file {
                    n = placed(b, &format!("psd-blending around, {how:?}, {state}"), n);
                }
                if file_in_brush {
                    n = brushed(b, n, black.clone());
                }
                b.add(n);
            })
        };
        let lost = |state: &str| export_lost(&build(state), PsdOptions::default()).1;
        assert_eq!(lost("read"), ["Shading"], "a file that is read, {how:?}");
        for state in ["linked", "embedded"] {
            assert!(lost(state).is_empty(), "a file that is not read draws no blend mode, {state}, {how:?}");
        }
    }
}

/// The brush art of a group's own stroke counts as the group paints it: an opaque stroke blends as the brush
/// does, a translucent one only over several shapes, and one without a shape to paint not at all.
#[test]
fn blending_in_the_brush_art_of_a_groups_own_stroke_is_reported() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, AppearanceItem, NodeKind, StrokeLayer, Symbol};

    // The shapes in the group, the opacity of its stroke, the blend mode in the brush, and whether it is lost.
    for (shapes, opacity, blend, lost) in [
        (1, 1.0, BlendMode::Multiply, true),
        (1, 1.0, BlendMode::Normal, false),
        (1, 0.5, BlendMode::Multiply, false),
        (2, 0.5, BlendMode::Multiply, true),
        (0, 1.0, BlendMode::Multiply, false),
    ] {
        let doc = shaded(|b| {
            let art = Node { blend, ..grey(b, "Dot") };
            store(&mut b.doc, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            // An instance gives its group no shape to paint.
            let plain = Arc::new(grey(b, "Plain"));
            b.doc.symbols.push(Symbol { name: "Mark".into(), art: plain, dynamic: false });
            let kind = NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY };
            let mut members = vec![Arc::new(Node::new(b.alloc(), kind))];
            members.extend((0..shapes).map(|_| Arc::new(grey(b, "Member"))));
            let mut group = Node::group(b.alloc(), members);
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
            (stroke.brush, stroke.opacity) = (Some("Brush".into()), opacity);
            group.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }.into();
            b.add(group);
        });
        let want: &[&str] = if lost { &["Shading"] } else { &[] };
        assert_eq!(export_lost(&doc, PsdOptions::default()).1, want, "{shapes} shapes at {opacity}, {blend:?}");
    }
}

/// For paths and type paths drawn as stored, only open paths use the start tile. A malformed entry
/// takes no number from the two brushes stored under the same name.
#[test]
fn blending_in_a_brush_tile_that_no_stroke_draws_is_not_reported() {
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush, store};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, CharStyle, NodeKind, TextKind, TextObject};

    for (closed, type_path, want) in [(true, false, None), (false, false, Some("Shading")), (true, true, None), (false, true, Some("Shading"))] {
        let doc = shaded(|b| {
            let (side, start) = (grey(b, "Side"), multiply(grey(b, "Start")));
            let kind = BrushKind::Pattern(PatternBrush { side, start: Some(start), ..Default::default() });
            let plain = Brush { name: "Ink".into(), kind: BrushKind::Pattern(PatternBrush { side: grey(b, "Plain"), ..Default::default() }) };
            store(&mut b.doc, &[plain.clone(), plain, Brush { name: "Ink".into(), kind }]);
            b.doc.unknown.get_mut(vectorcraft_brush::DOC_KEY).unwrap()[0]["scale"] = serde_json::json!("invalid");
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.1);
            look.stroke_mut().unwrap().brush = Some("Ink 2".into());
            let mut path = craft_geom::shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 50.0));
            path.subpaths[0].closed = closed;
            let n = if type_path {
                let mut t = TextObject::point(craft_geom::Point::ZERO, "Type", CharStyle { size: 8.0, ..CharStyle::default() });
                t.kind = TextKind::OnPath { path, start: 0.0, end: None };
                t.type_path_paint = Some(Box::new(look));
                Node::new(b.alloc(), NodeKind::Text(Box::new(t)))
            } else {
                Node::path(b.alloc(), path, look)
            };
            b.add(n);
        });
        let lost = export_lost(&doc, PsdOptions::default()).1;
        assert_eq!(lost, want.into_iter().collect::<Vec<&str>>(), "closed {closed}, type path {type_path}");
    }
}

/// A stroke draws nothing of a brush tile at no opacity, and leaves out an instance in a tile whose own
/// art draws with a brush. Their blend modes are not lost, and type in the layer stays editable.
#[test]
fn blending_that_a_stroke_leaves_out_of_its_brush_tile_is_not_reported() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, NodeKind, Symbol};

    for (nested_brush, opacity, blend, lost) in [
        (false, 1.0, BlendMode::Normal, true),
        (true, 1.0, BlendMode::Normal, false),
        (false, 0.0, BlendMode::Normal, false),
        (false, 0.0, BlendMode::Multiply, false),
    ] {
        let doc = shaded(|b| {
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some("Brush".into());
            let line = Node::path(b.alloc(), craft_geom::shapes::line((10.0, 20.0).into(), (90.0, 20.0).into()), look);
            let mut members = vec![Arc::new(multiply(grey(b, "Shade")))];
            if nested_brush {
                members.push(Arc::new(line.clone()));
            }
            let art = Arc::new(Node::group(b.alloc(), members));
            b.doc.symbols.push(Symbol { name: "Mark".into(), art, dynamic: false });
            let mark = Node::new(b.alloc(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: craft_geom::Affine::IDENTITY });
            let plain = grey(b, "Plain");
            let mut art = Node::group(b.alloc(), vec![Arc::new(plain), Arc::new(mark)]);
            (art.opacity, art.blend) = (opacity, blend);
            store(&mut b.doc, &[Brush { name: "Brush".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            b.add(line);
            let typed = type_node(b, (10.0, 55.0), "Type", |_| {});
            b.add(typed);
        });
        let what = format!("a brush in the symbol: {nested_brush}, the tile in {blend:?} at {opacity}");
        let want: &[&str] = if lost { &["Shading"] } else { &[] };
        let (file, reported) = export_lost(&doc, PsdOptions { preserve_text: true, ..PsdOptions::default() });
        assert_eq!(reported, want, "{what}");
        let records = parse(&file).records;
        assert_eq!(records.iter().filter(|r| r.type_tool.is_some()).count(), usize::from(!lost), "{what}: type layers");
    }
}

/// An instance that stretches its symbol turns a shallow bend into a corner, and the corner tile that
/// the brush then draws multiplies.
#[test]
fn blending_in_a_corner_tile_of_a_stretched_symbol_is_reported() {
    use craft_geom::{Affine, BezPath, PathData};
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush, store};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, NodeKind, Symbol};

    let doc = shaded(|b| {
        let side = grey(b, "Side");
        let inner_corner = Some(multiply(grey(b, "Corner")));
        let kind = BrushKind::Pattern(PatternBrush { side, inner_corner, ..Default::default() });
        store(&mut b.doc, &[Brush { name: "Ink".into(), kind }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.1);
        look.stroke_mut().unwrap().brush = Some("Ink".into());
        let path = BezPath::from_svg("M10 3 L25 1 L40 3").unwrap();
        let art = Arc::new(Node::path(b.alloc(), PathData::from_bezpath(&path), look));
        b.doc.symbols.push(Symbol { name: "Bend".into(), art, dynamic: false });
        let n = Node::new(b.alloc(), NodeKind::SymbolInstance { symbol: "Bend".into(), xf: Affine::scale_non_uniform(1.0, 10.0) });
        b.add(n);
    });
    assert_eq!(export_lost(&doc, PsdOptions::default()).1, ["Shading"]);
}

/// The flipped copy in a repeat uses the multiplying corner tile that the source path skips.
#[test]
fn blending_in_a_corner_tile_of_a_flipped_repeat_is_reported() {
    use craft_geom::{BezPath, PathData};
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush, store};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, NodeKind, RepeatKind, RepeatSpec, TileType};

    for repeated in [false, true] {
        let doc = shaded(|b| {
            let kind = BrushKind::Pattern(PatternBrush {
                side: grey(b, "Side"),
                inner_corner: Some(grey(b, "Inner")),
                outer_corner: Some(multiply(grey(b, "Outer"))),
                ..Default::default()
            });
            store(&mut b.doc, &[Brush { name: "Ink".into(), kind }]);
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.05);
            look.stroke_mut().unwrap().brush = Some("Ink".into());
            let path = BezPath::from_svg("M5 10 H15 V20 H5 Z").unwrap();
            let art = Node::path(b.alloc(), PathData::from_bezpath(&path), look);
            let art = if repeated {
                let kind = RepeatKind::Grid {
                    h_spacing: 4.0,
                    v_spacing: 0.0,
                    rows: 1,
                    cols: 2,
                    grid_type: TileType::Grid,
                    flip_rows: false,
                    flip_cols: true,
                };
                Node::new(b.alloc(), NodeKind::Repeat(RepeatSpec { kind, source: vec![art.into()] }))
            } else {
                art
            };
            b.add(art);
        });
        let want: &[&str] = if repeated { &["Shading"] } else { &[] };
        assert_eq!(export_lost(&doc, PsdOptions::default()).1, want, "repeated {repeated}");
    }
}

/// An object's fill with a blend mode is reported only when the object paints it: a fill of None or
/// at no opacity paints nothing on any object, and an image's fill needs an effect that gives it a
/// shape.
#[test]
fn a_fill_that_an_object_does_not_paint_blends_nothing() {
    use vectorcraft_color::Paint;
    use vectorcraft_doc::text::CharStyle;
    use vectorcraft_doc::{Appearance, AppearanceItem, Effect, ImageObject, NodeKind, TextKind, TextObject};
    let area = Rect::new(10.0, 10.0, 30.0, 30.0);
    let line = craft_geom::shapes::rectangle(area);
    let square = Arc::new(Node::path(NodeId(910), line.clone(), Appearance::default()));
    let mut typed = TextObject::point(craft_geom::Point::ZERO, "Type", CharStyle { size: 8.0, ..CharStyle::default() });
    typed.kind = TextKind::OnPath { path: line.clone(), start: 0.0, end: None };
    let image = ImageObject {
        key: "image".into(),
        width: 20,
        height: 20,
        xf: craft_geom::Affine::translate((10.0, 10.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    // The names the export reports for `kind` with a fill in Multiply that `f` changes, in a clip
    // group with a square in normal blending.
    let lost = |kind: &NodeKind, f: &dyn Fn(&mut AppearanceItem)| {
        let doc = shaded(|b| {
            let mut n = Node::new(b.alloc(), kind.clone());
            n.appearance = Appearance::basic(Paint::solid(Color::rgb8(200, 200, 200)), Paint::None, 0.0).into();
            n.appearance.items.retain(AppearanceItem::is_fill);
            for item in &mut n.appearance.items {
                if let AppearanceItem::Fill(fill) = item {
                    fill.blend = BlendMode::Multiply;
                }
                f(item);
            }
            let clip = b.rect_node(Rect::new(0.0, 0.0, 40.0, 60.0), Color::rgb8(255, 255, 255));
            let plain = grey(b, "Plain");
            b.group(vec![clip, plain, n], true);
        });
        export_lost(&doc, PsdOptions::default()).1
    };
    let compound = NodeKind::Compound { children: vec![square], rule: Default::default() };
    let instance = NodeKind::SymbolInstance { symbol: "Plain".into(), xf: craft_geom::Affine::IDENTITY };
    let image = NodeKind::Image(Box::new(image));
    let path = Node::path(NodeId(911), line, Appearance::default()).kind;
    for (what, kind, paints) in [
        ("an image", &image, false),
        ("a symbol instance", &instance, false),
        ("a path", &path, true),
        ("a compound path", &compound, true),
        ("type on a path", &NodeKind::Text(Box::new(typed)), true),
    ] {
        assert!(lost(kind, &|i| *i.paint_mut() = Paint::None).is_empty(), "{what}, a fill of None");
        let clear = |i: &mut AppearanceItem| {
            if let AppearanceItem::Fill(fill) = i {
                fill.opacity = 0.0;
            }
        };
        assert!(lost(kind, &clear).is_empty(), "{what}, a fill at no opacity");
        let want: &[&str] = if paints { &["Shading"] } else { &[] };
        assert_eq!(lost(kind, &|_| {}), want, "{what}, a gray fill");
    }
    let outlined = |i: &mut AppearanceItem| {
        if let AppearanceItem::Fill(fill) = i {
            fill.effects.push(Effect { id: "path.outlineObject".into(), params: serde_json::json!({}), visible: true });
        }
    };
    assert_eq!(lost(&image, &outlined), ["Shading"], "an image with Outline Object on its fill");
}

/// With Don't Fill Open Paths, the Multiply fill of a group with an Offset Path effect blends when a
/// Pathfinder effect of a nested group makes a closed area of open paths, or a member is closed, and
/// not when the Offset Path effect is what closes the member.
#[test]
fn a_group_fill_of_closed_paths_blends_over_what_a_nested_pathfinder_effect_closes() {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, AppearanceItem, Effect};
    let gray = || Appearance::basic(Paint::solid(Color::rgb8(200, 200, 200)), Paint::None, 0.0);
    let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let corner = |b: &mut DocBuilder, x: f64, closed: bool| {
        let points = [Point::new(x, 10.0), Point::new(x + 20.0, 10.0), Point::new(x + 20.0, 30.0)];
        Node::path(b.alloc(), PathData::new(vec![SubPath::polyline(&points, closed)]), gray())
    };
    let lost = |member: &dyn Fn(&mut DocBuilder) -> Node| {
        let mut doc = shaded(|b| {
            let (member, open) = (member(b), corner(b, 12.0, false));
            let mut group = Node::group(b.alloc(), vec![Arc::new(member), Arc::new(open)]);
            group.appearance = gray().into();
            group.appearance.items.retain(AppearanceItem::is_fill);
            group.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
            group.appearance.effects.push(effect("path.offsetPath", serde_json::json!({"offset": 1})));
            let clip = b.rect_node(Rect::new(0.0, 0.0, 40.0, 60.0), Color::rgb8(255, 255, 255));
            let plain = grey(b, "Plain");
            b.group(vec![clip, plain, group], true);
        });
        doc.setup.dont_fill_open_paths = true;
        export_lost(&doc, PsdOptions::default()).1
    };
    let joined = |b: &mut DocBuilder| {
        let paths = vec![Arc::new(corner(b, 10.0, false)), Arc::new(corner(b, 14.0, false))];
        let mut group = Node::group(b.alloc(), paths);
        group.appearance.effects.push(effect("pathfinder.add", serde_json::json!({})));
        group
    };
    assert_eq!(lost(&joined), ["Shading"], "open paths that Add joins");
    assert_eq!(lost(&|b| corner(b, 10.0, true)), ["Shading"], "a closed path");
    assert!(lost(&|b| corner(b, 10.0, false)).is_empty(), "an open path that Offset Path closes");
}

/// An inline graphic in Multiply past the end of its type's frame isn't drawn: no blending is
/// lost, and point type in its layer stays editable. The same type in a taller frame draws it.
#[test]
fn an_inline_graphic_past_the_frame_blends_nothing() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    use vectorcraft_doc::text::{InlineArt, TextRun};
    use vectorcraft_doc::{Appearance, AreaFit, NodeKind, Symbol, TextKind};
    // Two lines of 12 pt type, the graphic on the second, in a frame of `height`: on the layer
    // itself, or in the art of a symbol or a brush shown there.
    let build = |height: f64, fit: AreaFit, on: &str| {
        let mut doc = shaded(|b| {
            let square = grey(b, "Shade");
            let art = Arc::new(Node::group(b.alloc(), vec![Arc::new(multiply(square))]));
            b.doc.symbols.push(Symbol { name: "Mark".into(), art, dynamic: false });
            let mut area = type_node(b, (0.0, 0.0), "A\n", |t| {
                let frame = craft_geom::shapes::rectangle(Rect::new(10.0, 5.0, 45.0, 5.0 + height));
                t.kind = TextKind::Area { frame };
                t.area.fit = fit;
                let style = t.runs[0].style.clone();
                t.runs.push(TextRun::inline(InlineArt::new("Mark"), style));
            });
            if on == "a symbol" {
                let art = Arc::new(Node::group(b.alloc(), vec![Arc::new(area)]));
                b.doc.symbols.push(Symbol { name: "Card".into(), art, dynamic: false });
                let kind = NodeKind::SymbolInstance { symbol: "Card".into(), xf: craft_geom::Affine::IDENTITY };
                area = Node::new(b.alloc(), kind);
            } else if on == "a brush" {
                store(&mut b.doc, &[Brush { name: "Card".into(), kind: BrushKind::Scatter(Scatter { art: area, ..Default::default() }) }]);
                let mut look = Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(Color::BLACK), 1.0);
                look.stroke_mut().unwrap().brush = Some("Card".into());
                area = Node::path(b.alloc(), craft_geom::shapes::line((10.0, 20.0).into(), (90.0, 20.0).into()), look);
            }
            b.add(area);
            let typed = type_node(b, (10.0, 55.0), "Type", |_| {});
            b.add(typed);
        });
        doc.resolve_inline_art_with(&mut |t| {
            t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
        });
        doc
    };
    for on in ["the layer", "a symbol", "a brush"] {
        for (height, want, type_layers) in [(20.0, &[][..], 1), (45.0, &["Shading"][..], 0)] {
            let doc = build(height, AreaFit::None, on);
            let what = format!("a frame of {height} pt on {on}");
            assert_eq!(export_lost(&doc, PsdOptions::default()).1, want, "{what}");
            let (file, lost) = export_lost(&doc, PsdOptions { preserve_text: true, ..PsdOptions::default() });
            assert_eq!(lost, want, "{what}, with Preserve Text");
            let records = parse(&file).records;
            assert_eq!(records.iter().filter(|r| r.type_tool.is_some()).count(), type_layers, "{what}: type layers");
        }
    }
    // Shrink Text still has no room for the second line at half size. It fits the type in document
    // points, so in a symbol or a brush, whose art can be drawn larger, the graphic counts.
    let shrink = AreaFit::ShrinkText { min_percent: 50.0 };
    assert!(export_lost(&build(10.0, shrink, "the layer"), PsdOptions::default()).1.is_empty(), "Shrink Text on the layer");
    for on in ["a symbol", "a brush"] {
        assert_eq!(export_lost(&build(10.0, shrink, on), PsdOptions::default()).1, ["Shading"], "Shrink Text in {on}");
    }
}

/// Maximum Editability names the object that can't blend, and a layer with a blend mode of its own
/// (a group that blends only what is in it).
#[test]
fn maximum_editability_reports_the_blending_it_loses() {
    let max = || PsdOptions { max_editability: true, ..PsdOptions::default() };
    let clipped = shaded(|b| {
        let clip = b.rect_node(Rect::new(0.0, 0.0, 20.0, 60.0), Color::rgb8(255, 255, 255));
        let n = grey(b, "Shade");
        let id = b.group(vec![clip, multiply(n)], true);
        b.doc.node_mut(id).unwrap().name = Some("Clipped".into());
    });
    assert_eq!(export_lost(&clipped, max()).1, ["Clipped"]);
    let mut screened = shaded(|b| {
        let n = grey(b, "Shade");
        b.add(multiply(n));
    });
    assert!(export_lost(&screened, max()).1.is_empty());
    Arc::make_mut(&mut screened.layers[1]).blend = BlendMode::Screen;
    assert_eq!(export_lost(&screened, max()).1, ["Shading"]);
}

/// A layer with a blend mode of its own blends as a whole, one pixel layer or a group: its type
/// stays editable, and the export names it either way.
#[test]
fn preserved_type_in_a_layer_with_a_blend_mode_is_a_type_layer() {
    let build = |typed: bool| {
        let mut doc = shaded(|b| {
            let n = grey(b, "Shade");
            b.add(multiply(n));
            if typed {
                let t = type_node(b, (10.0, 30.0), "Type", |_| {});
                b.add(t);
            }
        });
        Arc::make_mut(&mut doc.layers[1]).blend = BlendMode::Screen;
        doc
    };
    let o = || PsdOptions { preserve_text: true, ..PsdOptions::default() };
    let (file, lost) = export_lost(&build(true), o());
    assert_eq!(lost, ["Shading"]);
    let records = parse(&file).records;
    assert_eq!(records.iter().filter(|r| r.type_tool.is_some()).count(), 1);
    let group = records.last().unwrap();
    assert_eq!((group.blend, group.divider), (*b"scrn", Some(1)));
    let (file, lost) = export_lost(&build(false), o());
    assert_eq!((parse(&file).records.len(), lost), (2, vec!["Shading".to_string()]));
}

/// Splitting a layer never costs a file its last records: the layers stay whole when only whole ones
/// are few enough.
#[test]
fn split_layers_past_the_most_records_stay_whole() {
    let mut doc = shaded(|b| {
        let n = grey(b, "Shade");
        b.add(multiply(n));
    });
    let most = i16::MAX as usize;
    let empty: Vec<Arc<Node>> = (doc.layers.len()..most).map(|_| Arc::new(Node::layer(doc.alloc_id(), "Empty", LayerColor::Preset(0)))).collect();
    doc.layers.extend(empty);
    let (file, lost) = export_lost(&doc, PsdOptions::default());
    assert_eq!((parse(&file).records.len(), lost), (most, vec!["Shading".to_string()]));
}

/// A split layer whose type passes the limit before its first blending object stays whole too.
#[test]
fn preserved_type_past_the_limit_below_blending_art_is_drawn_in_its_layer() {
    let doc = shaded(|b| {
        for y in [20.0, 35.0, 50.0] {
            let t = type_node(b, (5.0, y), "Covered type", |_| {});
            b.add(t);
        }
        // Drawn whole, the layer holds the cover instead of the type under it.
        b.rect(Rect::new(0.0, 0.0, 100.0, 60.0), Color::rgb8(255, 255, 255), |_| {});
        let n = grey(b, "Shade");
        b.add(multiply(n));
    });
    let o = opts(PsdOptions { preserve_text: true, ..PsdOptions::default() });
    let within = |limit: u64| psd::export_within(&mut Renderer::new(), &doc, doc.artboards[0].rect, &o, limit).unwrap().0;
    let held = |records: &[Rec]| -> u64 { records.iter().map(|r| r.data as u64).sum() };
    let split = parse(&export(&doc, &o)).records;
    let whole = within(held(&split) - 1);
    let limit = held(&parse(&whole).records);
    let last_type = split.iter().rposition(|r| r.type_tool.is_some()).unwrap();
    assert!(held(&split[..=last_type]) > limit, "the type alone passes the limit");
    assert_eq!(rows(&within(limit)).into_iter().map(|r| r.0).collect::<Vec<_>>(), ["Layer 1", "Shading"]);
}

/// Past [`MAX_APART`] blending objects a layer stays whole, so the file can still be written.
#[test]
fn a_layer_with_too_many_blending_objects_stays_whole() {
    let build = |count: usize| {
        shaded(|b| {
            for _ in 0..count {
                b.rect(Rect::new(1.0, 1.0, 3.0, 3.0), Color::rgb8(250, 250, 250), |n| n.blend = BlendMode::Multiply);
            }
        })
    };
    let (file, lost) = export_lost(&build(MAX_APART + 1), PsdOptions::default());
    assert_eq!((parse(&file).records.len(), lost), (2, vec!["Shading".to_string()]));
    let (file, lost) = export_lost(&build(MAX_APART), PsdOptions::default());
    assert_eq!((parse(&file).records.len(), lost.len()), (MAX_APART + 3, 0), "Layer 1, the group's two records and each object");
}

#[test]
fn preserved_type_and_blending_art_share_a_layer() {
    use vectorcraft_doc::AppearanceItem;
    // The square's blend mode, on the object (`fill`: false) or on its fill.
    let build = |blend: BlendMode, above: bool, fill: bool| {
        let mut b = DocBuilder::new(100.0, 60.0);
        let square = |b: &mut DocBuilder| {
            b.rect(Rect::new(0.0, 0.0, 60.0, 40.0), Color::rgb8(255, 0, 0), |n| {
                if !fill {
                    n.blend = blend;
                } else if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
                    f.blend = blend;
                }
            });
        };
        if !above {
            square(&mut b);
        }
        let t = type_node(&mut b, (10.0, 30.0), "Type", |_| {});
        b.add(t);
        if above {
            square(&mut b);
        }
        b.build()
    };
    let o = opts(PsdOptions { preserve_text: true, ..PsdOptions::default() });
    for (above, fill) in [(true, false), (false, false), (true, true)] {
        let normal = export(&build(BlendMode::Normal, above, fill), &o);
        assert_eq!(parse(&normal).records.iter().filter(|r| r.type_tool.is_some()).count(), 1, "normal art (above: {above}): a type layer");
        let doc = build(BlendMode::Multiply, above, fill);
        let file = export(&doc, &o);
        let records = parse(&file).records;
        if fill {
            assert!(records.iter().all(|r| r.type_tool.is_none()), "a multiplied fill (above: {above}): one pixel layer");
            assert_eq!(file, export(&doc, &opts(PsdOptions::default())));
        } else {
            assert_eq!(records.iter().filter(|r| r.type_tool.is_some()).count(), 1, "a multiplied square (above: {above}): a type layer");
            // Below the type nothing is under the square; above it, it blends with the type.
            assert_eq!(records.iter().any(|r| r.blend == *b"mul "), above);
            // On a knockout page the layer keeps its blending by staying whole.
            let mut doc = doc;
            doc.page_knockout = true;
            assert_eq!(parse(&export(&doc, &o)).records.len(), 1, "above: {above}");
        }
    }
}

/// The pixel layer of a layer whose Pathfinder effect reads a template sublayer holds all that the
/// document given draws, as the merged image does.
#[test]
fn a_pixel_layer_holds_what_a_pathfinder_effect_makes_of_a_template_sublayer() {
    let rect = |template: bool| {
        let mut b = DocBuilder::new(100.0, 60.0);
        let art = b.layer("Art");
        b.rect(Rect::new(10.0, 10.0, 30.0, 30.0), Color::rgb8(255, 0, 0), |_| {});
        let square = b.rect_node(Rect::new(70.0, 30.0, 90.0, 50.0), Color::rgb8(0, 0, 255));
        let mut notes = Node::layer(b.alloc(), "Notes", LayerColor::Preset(2));
        if let vectorcraft_doc::NodeKind::Layer { children, template: is_template, .. } = &mut notes.kind {
            *is_template = template;
            children.push(Arc::new(square));
        }
        b.doc.insert(Some(art), usize::MAX, notes).unwrap();
        let united = vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: serde_json::json!({}), visible: true };
        b.doc.node_mut(art).unwrap().appearance.effects.push(united);
        let file = export(&b.build(), &opts(PsdOptions::default()));
        parse(&file).records.iter().find(|r| r.name == "Art").expect("the layer").rect
    };
    let [top, left, bottom, right] = rect(true);
    assert!(top <= 10 && left <= 10 && bottom >= 50 && right >= 90, "both squares: {:?}", [top, left, bottom, right]);
    assert_eq!(rect(true), rect(false));
}

#[test]
fn long_unicode_name_is_cut_on_a_character_boundary() {
    let mut b = DocBuilder::new(100.0, 60.0);
    b.layer(&("a".repeat(254) + "😀"));
    b.rect(Rect::new(0.0, 0.0, 5.0, 5.0), Color::rgb8(0, 0, 0), |_| {});
    let file = export(&b.build(), &opts(PsdOptions::default()));
    assert_eq!(parse(&file).records.last().unwrap().name, "a".repeat(254));
}

/// `doc()` with a user slice over (20, 5)–(50, 15) and the red square made an object slice.
fn sliced() -> Document {
    let mut d = doc();
    let red = d.layers[0].children().unwrap()[0].id;
    let user = SliceOptions {
        name: "banner".into(),
        url: "https://example.com/".into(),
        target: "_blank".into(),
        message: "Go".into(),
        alt: "Banner".into(),
        background: "#123456".into(),
        ..SliceOptions::default()
    };
    let id = d.alloc_id();
    d.slices.push(Slice { id, rect: Rect::new(20.0, 5.0, 50.0, 15.0), options: user });
    let cell = SliceOptions { kind: SliceKind::NoImage, text: "<b>Hi</b>".into(), background: "matte".into(), ..SliceOptions::default() };
    d.node_mut(red).unwrap().extras_mut().slice = Some(Box::new(cell));
    d
}

/// The slices resource of `file` as an independent reader reads it.
fn slices_of(file: &[u8]) -> Option<craft_psd::slices::SlicesResource> {
    let psd = craft_psd::PsdFile::from_bytes(file).expect("a PSD a reader takes");
    psd.resource(1050).map(|r| craft_psd::slices::SlicesResource::from_bytes(&r.data).expect("a slices resource a reader takes"))
}

#[test]
fn slices_are_written_with_or_without_layers() {
    let d = sliced();
    for layers in [true, false] {
        let file = export(&d, &opts(PsdOptions { layers, ..PsdOptions::default() }));
        let res = slices_of(&file).expect("the slices resource");
        assert_eq!((res.version, res.bounds, res.group_name.as_str()), (6, [5, 10, 40, 50], "Untitled-1"));
        let s = &res.slices;
        assert_eq!(s.len(), 2, "{s:?}");
        // Laid out top to bottom: the user slice, then the object slice, both written as made by
        // the user.
        let user = &s[0];
        assert_eq!((user.id, user.origin, user.layer_id, user.kind, user.rect), (1, 2, None, 1, [20, 5, 50, 15]));
        assert_eq!(
            (user.name.as_str(), user.url.as_str(), user.target.as_str(), user.message.as_str(), user.alt.as_str()),
            ("banner", "https://example.com/", "_blank", "Go", "Banner")
        );
        assert_eq!(user.color, [255, 0x12, 0x34, 0x56]);
        let cell = &s[1];
        assert_eq!((cell.id, cell.origin, cell.kind, cell.rect), (2, 2, 0, [10, 10, 40, 40]));
        assert_eq!((cell.name.as_str(), cell.cell_text.as_str(), cell.cell_text_is_html), ("", "<b>Hi</b>", true));
        assert_eq!((cell.color[0], cell.color[1..].iter().any(|c| *c != 0)), (0, true), "the matte");
        assert_eq!((cell.horizontal_align, cell.vertical_align), (0, 0));
    }
    // A document without slices has no slices resource.
    assert!(slices_of(&export(&doc(), &opts(PsdOptions::default()))).is_none());
}

#[test]
fn slices_are_cut_to_the_exported_region_in_its_pixels() {
    let doc = sliced();
    // The right part at 2 px a point: the user slice is cut at the region's left edge, and the red
    // square's slice ends at that edge.
    let o = RasterExportOptions { ppi: 144.0, ..opts(PsdOptions::default()) };
    let file = Renderer::new().export_region(&doc, Rect::new(40.0, 0.0, 100.0, 60.0), RasterFormat::Psd, &o).unwrap();
    let res = slices_of(&file).unwrap();
    assert_eq!(res.slices.iter().map(|s| s.rect).collect::<Vec<_>>(), [[0, 10, 20, 30]]);
    assert_eq!(res.bounds, [10, 0, 30, 20]);
    // A region no slice reaches has none.
    let file = Renderer::new().export_region(&doc, Rect::new(60.0, 30.0, 100.0, 60.0), RasterFormat::Psd, &o).unwrap();
    assert!(slices_of(&file).is_none());
    // A slice thinner than a pixel keeps one pixel.
    let mut thin = doc.clone();
    thin.slices[0].rect = Rect::new(20.0, 5.0, 20.2, 15.0);
    let res = slices_of(&export(&thin, &opts(PsdOptions::default()))).unwrap();
    assert_eq!(res.slices[0].rect, [20, 5, 21, 15]);
    // The overlap is found before the region is rounded to whole pixels: a slice inside a region
    // that ends at 10.4 keeps its last pixel, and one past a region that ends at 10.6 isn't written.
    let o = opts(PsdOptions::default());
    let mut edge = doc.clone();
    edge.slices[0].rect = Rect::new(10.1, 5.0, 10.3, 15.0);
    edge.node_mut(edge.layers[0].children().unwrap()[0].id).unwrap().extras_mut().slice = None;
    let file = Renderer::new().export_region(&edge, Rect::new(0.0, 0.0, 10.4, 60.0), RasterFormat::Psd, &o).unwrap();
    assert_eq!(slices_of(&file).unwrap().slices.iter().map(|s| s.rect).collect::<Vec<_>>(), [[9, 5, 10, 15]]);
    edge.slices[0].rect = Rect::new(10.7, 5.0, 10.9, 15.0);
    let file = Renderer::new().export_region(&edge, Rect::new(0.0, 0.0, 10.6, 60.0), RasterFormat::Psd, &o).unwrap();
    assert!(slices_of(&file).is_none());
}

#[test]
fn an_html_text_slice_writes_one_break_for_each_line_ending() {
    use craft_geom::Point;
    use vectorcraft_doc::{CharStyle, NodeKind, TextObject};
    let mut d = DocBuilder::new(100.0, 60.0).build();
    let t = TextObject::point(Point::new(10.0, 30.0), "A\r\nB\rC\nD\u{2029}E\u{2028}F", CharStyle { size: 12.0, ..CharStyle::default() });
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    n.extras_mut().slice = Some(Box::new(SliceOptions { kind: SliceKind::HtmlText, ..SliceOptions::default() }));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    let res = slices_of(&export(&d, &opts(PsdOptions::default()))).unwrap();
    assert_eq!(res.slices[0].cell_text, "A<br>B<br>C<br>D<br>E<br>F");
}

#[test]
fn slice_ids_count_from_1_and_the_limits_are_errors() {
    let mut doc = doc();
    for i in 0..20 {
        let id = doc.alloc_id();
        let x = f64::from(i) * 5.0;
        doc.slices.push(Slice { id, rect: Rect::new(x, 0.0, x + 5.0, 5.0), options: SliceOptions::default() });
    }
    let res = slices_of(&export(&doc, &opts(PsdOptions::default()))).unwrap();
    let ids: Vec<u32> = res.slices.iter().map(|s| s.id).collect();
    assert_eq!(ids, (1..=20).collect::<Vec<_>>());
    let export_err = |d: &Document| {
        Renderer::new().export_region(d, d.artboards[0].rect, RasterFormat::Psd, &opts(PsdOptions::default())).err().unwrap_or_default()
    };
    let mut long = doc.clone();
    long.slices[0].options.alt = "a".repeat(MAX_SLICE_TEXT + 1);
    let e = export_err(&long);
    assert!(e.contains("characters"), "{e}");
    let mut many = doc.clone();
    // More than the 10,000 that a reader takes at a time.
    many.slices =
        (0..10_001).map(|i| Slice { id: NodeId(1_000_000 + i), rect: Rect::new(0.0, 0.0, 5.0, 5.0), options: SliceOptions::default() }).collect();
    let res = slices_of(&export(&many, &opts(PsdOptions::default()))).unwrap();
    assert_eq!(res.slices.len(), 10_001);
    // Not clipped to the artboard, a slice keeps bounds that aren't finite.
    let mut bad = doc;
    bad.slices_clip_to_artboard = false;
    bad.slices[0].rect = Rect::new(f64::NAN, 0.0, 5.0, 5.0);
    let e = export_err(&bad);
    assert!(e.contains("finite"), "{e}");
}

#[test]
fn slices_past_4_gb_are_an_error_before_they_are_written() {
    let max = u32::MAX as usize;
    assert_eq!(room(0, MAX_SLICE_TEXT), Ok(()));
    assert_eq!(room(max - 4 - 2 * 10, 10), Ok(()));
    let e = room(max - 4 - 2 * 10, 11).err().unwrap_or_default();
    assert!(e.contains("4 GB"), "{e}");
    assert!(room(max, 0).is_err());
    assert!(room(0, usize::MAX).is_err());
}
