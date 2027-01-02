/// A CMYK document of `w` × `h` pixels at 72 ppi holding `layers` (bottom first, their inks in
/// [`L::inks`]), with image resources `resources`.
fn cmyk_file(w: u32, h: u32, layers: &[L], depth: u16, resources: &[u8]) -> Vec<u8> {
    file_in(w, h, layers, depth, (false, false), 4, resources)
}

/// The warning for one hidden layer left out.
const HIDDEN_1: &str = "1 layer was left out (hidden layers and the layers clipped to them)";

fn name(n: &Node) -> &str {
    n.name.as_deref().unwrap_or("")
}

/// A layer with a Knockout value of `knko` and a fill opacity of `fill`.
fn knockout(l: L, knko: u8, fill: u8) -> L {
    let mut l = l;
    l.blocks.push((*b"knko", vec![knko, 0, 0, 0]));
    l.blocks.push((*b"iOpa", vec![fill]));
    l
}

/// An adjustment layer of key `key` with `data`, storing no pixels.
fn adjustment(name: &'static str, key: &[u8; 4], data: &[u8]) -> L {
    L { blocks: vec![(*key, data.to_vec())], ..layer(name, [0, 0, 0, 0], [0; 4]) }
}

/// The layer of a pass-through group's sublayers whose name ends with `end`.
fn sublayer<'d>(folder: &'d Node, end: &str) -> &'d Node {
    let children = folder.children().map(Vec::as_slice).unwrap_or_default();
    let names: Vec<&str> = children.iter().map(|c| name(c)).collect();
    children.iter().find(|c| name(c).ends_with(end)).unwrap_or_else(|| panic!("no sublayer ending with {end} in {names:?}"))
}

/// `layers` in `levels` groups, one inside the other, each with a layer mask that shows only column
/// 1, below Invert in a pass-through group over an opaque layer. A layer in a mode VectorCraft lacks
/// on top merges it all.
fn in_masked_groups(levels: usize, layers: impl IntoIterator<Item = L>) -> Vec<L> {
    let mut all = vec![layer("Under", [0, 0, 1, 3], [10, 20, 30, 255])];
    all.extend(std::iter::repeat_n(group_end(), levels + 1));
    all.extend(layers);
    let masked = L { mask: Some(([0, 1, 1, 2], 0, 0, vec![255])), ..group("Masked", b"norm") };
    all.extend(std::iter::repeat_n(masked, levels));
    all.push(adjustment("Invert", b"nvrt", &[]));
    all.push(group("Folder", b"pass"));
    all.push(L { blend: b"lddg", ..layer("Dodge", [0, 0, 1, 3], [0, 0, 0, 255]) });
    all
}

/// A descriptor's numbers: each key (a 4-character key after a length of 0, a longer one after its
/// length), then `doub` and the value, or for `H   `, `UntF`, `#Ang` and the value.
fn descriptor(values: &[(&[u8], f64)]) -> Vec<u8> {
    let mut d = vec![0; 8];
    for (key, v) in values {
        d.extend(if key.len() == 4 { 0u32 } else { key.len() as u32 }.to_be_bytes());
        d.extend(*key);
        d.extend(if *key == b"H   " { &b"UntF#Ang"[..] } else { b"doub" });
        d.extend(v.to_be_bytes());
    }
    d
}

/// The CMYK image blob `n`, an image object, refers to.
fn cmyk_blob<'d>(d: &'d vectorcraft_doc::Document, n: &Node) -> &'d vectorcraft_doc::ImageBlob {
    let NodeKind::Image(img) = &n.kind else { panic!("{} isn't an image", name(n)) };
    &d.images[&img.key]
}

/// The generic CMYK profile, and the image resources that embed it in a file (resource 1039).
fn cmyk_profile_resource() -> (std::sync::Arc<[u8]>, Vec<u8>) {
    profile_resource(vectorcraft_color::cms::GENERIC_CMYK)
}

/// The built-in CMYK profile `name`, and the image resources that embed it in a file.
fn profile_resource(name: &str) -> (std::sync::Arc<[u8]>, Vec<u8>) {
    let profile = vectorcraft_color::cms::icc_bytes(name).unwrap();
    let resources = image_resource(&profile);
    (profile, resources)
}

/// The image resources that embed ICC profile `profile` in a file.
fn image_resource(profile: &[u8]) -> Vec<u8> {
    let mut resources = b"8BIM".to_vec();
    resources.extend(1039u16.to_be_bytes());
    resources.extend([0, 0]);
    resources.extend((profile.len() as u32).to_be_bytes());
    resources.extend(profile);
    resources.resize(resources.len().next_multiple_of(2), 0);
    resources
}

/// A closed rectangle of a vector mask, its edges as fractions of the canvas, combined with what
/// is before it by `operation` (1 add, 2 subtract, 3 intersect, 0 exclude, −1 the same component).
fn square(operation: i16, left: f64, top: f64, right: f64, bottom: f64) -> PsdSubpath {
    let knots = [(left, top), (right, top), (right, bottom), (left, bottom)].map(|p| PsdKnot { linked: true, pre: p, anchor: p, post: p });
    PsdSubpath { closed: true, operation, knots: knots.to_vec() }
}

/// The data of a `vmsk` block: its flags (1 invert, 2 not linked, 4 disabled), whether it starts
/// filled, and its subpaths.
fn vector_mask(flags: u32, full: bool, subpaths: &[PsdSubpath]) -> Vec<u8> {
    VectorMaskBlock { version: 3, flags, path: craft_psd::path::PathData::from_subpaths(subpaths, full) }.to_bytes()
}

/// A solid red fill layer that stores no pixels, shaped by a vector mask.
fn solid_shape(name: &'static str, flags: u32, subpaths: &[PsdSubpath]) -> L {
    let mut l = layer(name, [0; 4], [0; 4]);
    l.blocks.push((*b"SoCo", red()));
    l.blocks.push((*b"vmsk", vector_mask(flags, false, subpaths)));
    l
}

fn red() -> Vec<u8> {
    descriptor(&[(b"redFloat", 1.0), (b"greenFloat", 0.0), (b"blueFloat", 0.0)])
}

/// The mask data fields of the user mask on its own: its flags, default color, and its place as
/// top, left, bottom, right.
fn user_place(rect: [i32; 4], default: u8, flags: u8) -> Vec<u8> {
    let mut d = vec![flags, default];
    d.extend(rect.iter().flat_map(|v| v.to_be_bytes()));
    d
}

/// The box of `n`, a path, as left, top, right, bottom, and its fill color.
fn path_of(n: &Node) -> ([f64; 4], vectorcraft_color::Color) {
    assert!(matches!(n.kind, NodeKind::Path { .. }), "{} isn't a path", name(n));
    let b = n.geometric_bounds().unwrap();
    ([b.x0, b.y0, b.x1, b.y1], n.appearance.fill().and_then(|f| f.paint.color()).unwrap())
}
