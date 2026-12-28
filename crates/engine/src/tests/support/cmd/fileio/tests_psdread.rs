include!("tests_psdread_readers.rs");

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

/// The clip group a PSD file comes in as: its clipping path's anchors (pt), whether that path
/// uses the even-odd rule, and the image it clips.
fn clip_group(d: &Document, id: NodeId) -> (Vec<[f64; 2]>, bool, NodeId) {
    let Some(NodeKind::Group { children, clip: true }) = d.node(id).map(|n| &n.kind) else { panic!("not a clip group: {:?}", d.node(id)) };
    let (path, image) = match &children[..] {
        [a, b] if a.is_clipping_path() => (a, b),
        [a, b] => (b, a),
        _ => panic!("{} children", children.len()),
    };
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

/// `bytes` written as `name` in `dir`, by its path.
fn write_file(dir: &std::path::Path, name: &str, bytes: &[u8]) -> String {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p.to_string_lossy().into_owned()
}
