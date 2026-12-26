/// A Photoshop document built from its parts: `version` 1 (PSD) or 2 (PSB), the header's fields,
/// then the colour mode data, resources, layer and mask section and image data as given.
#[allow(clippy::too_many_arguments)]
fn psd(
    version: u16,
    channels: u16,
    (w, h): (u32, u32),
    depth: u16,
    mode: u16,
    palette: &[u8],
    resources: &[u8],
    layers: &[u8],
    image: &[u8],
) -> Vec<u8> {
    let mut f = b"8BPS".to_vec();
    f.extend(version.to_be_bytes());
    f.extend([0; 6]);
    f.extend(channels.to_be_bytes());
    f.extend(h.to_be_bytes());
    f.extend(w.to_be_bytes());
    f.extend(depth.to_be_bytes());
    f.extend(mode.to_be_bytes());
    for part in [palette, resources] {
        f.extend((part.len() as u32).to_be_bytes());
        f.extend(part);
    }
    if version == 2 {
        f.extend((layers.len() as u64).to_be_bytes());
    } else {
        f.extend((layers.len() as u32).to_be_bytes());
    }
    f.extend(layers);
    f.extend(image);
    f
}

/// Raw image data: the compression method (0), then the planes.
fn raw(planes: &[&[u8]]) -> Vec<u8> {
    let mut d = vec![0, 0];
    planes.iter().for_each(|p| d.extend(*p));
    d
}

/// A layer and mask section whose layer info holds just the layer `count` (negative: the merged
/// image's first extra channel is its transparency).
fn layer_count(count: i16, psb: bool) -> Vec<u8> {
    let mut s = if psb { 2u64.to_be_bytes().to_vec() } else { 2u32.to_be_bytes().to_vec() };
    s.extend(count.to_be_bytes());
    s
}

/// Straight sRGB through a naive CMYK conversion (tests don't depend on colour settings).
fn naive(c: [f32; 4]) -> [f32; 3] {
    [0, 1, 2].map(|i| (1.0 - c[i]) * (1.0 - c[3]))
}

/// A synthetic layered TIFF whose merged RGB image is the supplied composite and whose
/// Photoshop layer data is built independently from the layer pixels.
fn layered_tiff(layer: &[u8], composite: &[u8]) -> Vec<u8> {
    layered_tiff_with_resources(layer, composite, None)
}

fn layered_tiff_with_resources(layer: &[u8], composite: &[u8], resources: Option<&[u8]>) -> Vec<u8> {
    use craft_psd::{LayerSpec, PixelData, PsdBuilder};

    assert!(layer.len().is_multiple_of(4));
    let layer_width = (layer.len() / 4) as u32;
    let width = layer_width + 1;
    assert_eq!(composite.len(), width as usize * 4);
    let mut psd = PsdBuilder::new(width, 1);
    psd.push_layer(LayerSpec::new("Synthetic layer", 1, 0, layer_width, 1, PixelData::Rgba8(layer.to_vec())));
    psd.composite(PixelData::Rgba8(composite.to_vec()));
    let mut psd = psd.build().unwrap();
    let source = craft_psd::tiff::ImageSourceData::take_from_psd(&mut psd);
    let (source, warnings) = source.into_bytes(craft_psd::tiff::ByteOrder::Little).unwrap();
    assert!(warnings.is_empty());

    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut encoder = tiff::encoder::TiffEncoder::new(&mut cursor).unwrap();
        let mut image = encoder.new_image::<tiff::encoder::colortype::RGB8>(width, 1).unwrap();
        image.encoder().write_tag(tiff::tags::Tag::Unknown(37724), source.as_slice()).unwrap();
        if let Some(resources) = resources {
            image.encoder().write_tag(tiff::tags::Tag::Unknown(34377), resources).unwrap();
        }
        let rgb: Vec<_> = composite.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect();
        image.write_data(&rgb).unwrap();
    }
    cursor.into_inner()
}

// These resource blocks are synthetic, with byte order encoded independently of the TIFF writer.
fn tiff_resource(little: bool, id: u16, name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut bytes = if little { b"MIB8".to_vec() } else { b"8BIM".to_vec() };
    bytes.extend(if little { id.to_le_bytes() } else { id.to_be_bytes() });
    bytes.push(name.len() as u8);
    bytes.extend(name);
    bytes.resize(bytes.len() + (name.len() + 1) % 2, 0);
    let size = data.len() as u32;
    bytes.extend(if little { size.to_le_bytes() } else { size.to_be_bytes() });
    bytes.extend(data);
    bytes.resize(bytes.len() + data.len() % 2, 0);
    bytes
}

/// A channel's display information: a color space and its four components, a solidity in percent
/// and the channel's kind (2: a spot ink, 0 and 1: a saved selection).
type Display = (u16, [u16; 4], u16, u8);

const FULL: u16 = u16::MAX;
const CYAN: Display = (0, [0, FULL, FULL, 0], 0, 2);
const MAGENTA: Display = (0, [FULL, 0, FULL, 0], 0, 2);

/// Channel display information, each record followed by `pad` zero bytes.
fn display_records(channels: &[Display], pad: usize) -> Vec<u8> {
    let mut d = vec![];
    for &(space, components, solidity, kind) in channels {
        d.extend(space.to_be_bytes());
        d.extend(components.iter().flat_map(|c| c.to_be_bytes()));
        d.extend(solidity.to_be_bytes());
        d.push(kind);
        d.resize(d.len() + pad, 0);
    }
    d
}

/// Resource 1077: a version, then a record a channel.
fn display_info(channels: &[Display]) -> Vec<u8> {
    resource(1077, b"", &[&1u32.to_be_bytes()[..], &display_records(channels, 0)].concat())
}

/// A one-row, 8-bit Multichannel document of raw `planes` (0 is solid ink).
fn multichannel(resources: &[u8], planes: &[&[u8]]) -> Vec<u8> {
    psd(1, planes.len() as u16, (planes[0].len() as u32, 1), 8, 7, &[], resources, &[], &raw(planes))
}

/// A 60 × 40 pt document: a red square on a transparent page, and a half-transparent blue one.
fn art() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 60, "height": 40})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 30, "height": 40})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 40, "y": 0, "width": 20, "height": 40})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s
}

fn exported(s: &mut Session, p: Value) -> Vec<u8> {
    let r = s.execute("document.export", &p).unwrap();
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
}

/// An image resource block: `8BIM`, `id`, `name` as a Pascal string padded to an even size, then
/// `data` padded to an even size.
fn resource(id: u16, name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut r = b"8BIM".to_vec();
    r.extend(id.to_be_bytes());
    r.push(name.len() as u8);
    r.extend(name);
    if name.len().is_multiple_of(2) {
        r.push(0);
    }
    r.extend((data.len() as u32).to_be_bytes());
    r.extend(data);
    if !data.len().is_multiple_of(2) {
        r.push(0);
    }
    r
}

/// A path point record's 8 bytes: `[x, y]` as fractions of the image's width and height, stored
/// vertical first as signed 8.24 fixed-point numbers.
fn point([x, y]: [f64; 2]) -> Vec<u8> {
    [y, x].iter().flat_map(|v| ((v * f64::from(1 << 24)).round() as i32).to_be_bytes()).collect()
}

/// A saved path's records: the fill rule record, an initial fill record saying whether the fill
/// starts with all pixels, then each subpath (closed or not) of corner knots without handles.
fn saved_path(all_pixels: bool, subpaths: &[(bool, &[[f64; 2]])]) -> Vec<u8> {
    let record = |selector: u16, body: Vec<u8>| {
        let mut r = selector.to_be_bytes().to_vec();
        r.extend(body);
        r.resize(26, 0);
        r
    };
    let mut d = record(6, vec![]);
    d.extend(record(8, vec![0, u8::from(all_pixels)]));
    for (closed, knots) in subpaths {
        d.extend(record(if *closed { 0 } else { 3 }, (knots.len() as u16).to_be_bytes().to_vec()));
        for k in *knots {
            d.extend(record(if *closed { 2 } else { 5 }, [point(*k), point(*k), point(*k)].concat()));
        }
    }
    d
}

/// The clipping path resource (2999) naming the saved path `name`, with a flatness of 0 and the
/// fill rule left as it is.
fn clipping_name(name: &[u8]) -> Vec<u8> {
    let mut d = vec![name.len() as u8];
    d.extend(name);
    d.extend([0; 6]);
    resource(2999, b"", &d)
}

/// A 100 × 50 pixel red RGB document with `resources`, flat or with a layer count of 0.
fn red_psd(resources: &[u8]) -> Vec<u8> {
    psd(1, 3, (100, 50), 8, 3, &[], resources, &[], &raw(&[&[255; 5000], &[0; 5000], &[0; 5000]]))
}

/// The triangle saved as "Outline", another path saved as "Other", and the clipping path naming
/// "Outline".
fn triangle_resources() -> Vec<u8> {
    let other = saved_path(false, &[(true, &[[0.0, 0.0], [0.1, 0.0], [0.1, 0.1]])]);
    let outline = saved_path(false, &[(true, &[[0.5, 0.0], [1.0, 1.0], [0.0, 1.0]])]);
    [resource(2000, b"Other", &other), resource(2001, b"Outline", &outline), clipping_name(b"Outline")].concat()
}

/// The clip group a PSD file comes in as: its clipping path's anchors (pt), whether that path
/// uses the even-odd rule, and the image it clips.
fn clip_group(d: &Document, id: NodeId) -> (Vec<[f64; 2]>, bool, NodeId) {
    let Some(NodeKind::Group { children, clip: true }) = d.node(id).map(|n| &n.kind) else { panic!("not a clip group: {:?}", d.node(id)) };
    let [path, image] = &children[..] else { panic!("{} children", children.len()) };
    let NodeKind::Path { path: p, rule, clipping: true, .. } = &path.kind else { panic!("not a clipping path") };
    assert!(matches!(image.kind, NodeKind::Image(_)));
    let anchors = p.anchors().map(|(_, _, a)| [a.p.x, a.p.y]).collect();
    (anchors, *rule == craft_geom::FillRule::EvenOdd, image.id)
}

/// A square saved as "Square" and the clipping path naming it.
fn square_resources() -> Vec<u8> {
    let square = saved_path(false, &[(true, &[[0.25, 0.25], [0.75, 0.25], [0.75, 0.75], [0.25, 0.75]])]);
    [resource(2000, b"Square", &square), clipping_name(b"Square")].concat()
}

/// A layer and mask section with a layer info of just the layer `count` (none for 0), an empty
/// global layer mask info and tagged `blocks`: each one's signature, key and data. In a PSB,
/// `Patt` and `MTrn` use 4-byte lengths. The other test blocks use 8-byte lengths.
fn tagged_layers(count: i16, blocks: &[(&[u8; 4], &[u8; 4], &[u8])], psb: bool) -> Vec<u8> {
    let length = |n: usize, long: bool| if long { (n as u64).to_be_bytes().to_vec() } else { (n as u32).to_be_bytes().to_vec() };
    let mut s = if count == 0 { length(0, psb) } else { layer_count(count, psb) };
    s.extend([0; 4]);
    for (signature, key, data) in blocks {
        s.extend(*signature);
        s.extend(*key);
        s.extend(length(data.len(), psb && !matches!(*key, b"Patt" | b"MTrn")));
        s.extend(*data);
        s.resize(s.len() + data.len().next_multiple_of(4) - data.len(), 0);
    }
    s
}

/// `bytes` written as `name` in `dir`, by its path.
fn write_file(dir: &std::path::Path, name: &str, bytes: &[u8]) -> String {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p.to_string_lossy().into_owned()
}
