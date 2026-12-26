/// One layer record of a synthetic file.
#[derive(Clone)]
struct L {
    name: &'static str,
    /// Top, left, bottom, right.
    rect: [i32; 4],
    /// Red, green, blue and alpha, the same for every pixel.
    rgba: [u8; 4],
    /// Raw bytes written at the end of the record's extra data, after its tagged blocks.
    extra_tail: &'static [u8],
    /// The alpha of each pixel, in place of `rgba`'s, stored raw.
    alpha: Option<Vec<u8>>,
    blend: &'static [u8; 4],
    opacity: u8,
    clipped: bool,
    hidden: bool,
    divider: Option<u32>,
    /// Rect, default color, flags and the mask's pixels.
    mask: Option<([i32; 4], u8, u8, Vec<u8>)>,
    /// What the mask data holds after the flags.
    mask_tail: Vec<u8>,
    /// The pixels of channel −3, the user mask on its own.
    user_mask: Option<Vec<u8>>,
    /// Extra tagged blocks.
    blocks: Vec<([u8; 4], Vec<u8>)>,
    /// Zipped channels: with prediction when `true`.
    zip: Option<bool>,
    /// The record lists no channels, whatever its rect.
    bare: bool,
    /// The Pascal name's bytes, with no Unicode name block.
    legacy: Option<&'static [u8]>,
    /// In a CMYK file, the C, M, Y and K samples as stored (255 − ink amount), the same for every
    /// pixel, in place of `rgba`'s colors.
    inks: Option<[u8; 4]>,
    /// In a 16-bit CMYK file, the C, M, Y and K samples as stored, the same for every pixel, raw, in
    /// place of `inks`.
    wide_inks: Option<[u16; 4]>,
}

fn layer(name: &'static str, rect: [i32; 4], rgba: [u8; 4]) -> L {
    L {
        name,
        rect,
        rgba,
        extra_tail: &[],
        alpha: None,
        blend: b"norm",
        opacity: 255,
        clipped: false,
        hidden: false,
        divider: None,
        mask: None,
        mask_tail: vec![0, 0],
        user_mask: None,
        blocks: vec![],
        zip: None,
        bare: false,
        legacy: None,
        inks: None,
        wide_inks: None,
    }
}

fn group_end() -> L {
    L { divider: Some(3), ..layer("</Layer group>", [0; 4], [0; 4]) }
}

fn group(name: &'static str, blend: &'static [u8; 4]) -> L {
    L { divider: Some(1), blend, ..layer(name, [0; 4], [0; 4]) }
}

/// A tagged block, its length padded to even.
fn block(key: &[u8; 4], data: &[u8], psb: bool) -> Vec<u8> {
    let mut data = data.to_vec();
    data.resize(data.len().next_multiple_of(2), 0);
    let mut b = b"8BIM".to_vec();
    b.extend(key);
    if psb && matches!(key, b"Lr16" | b"Lr32" | b"cinf") {
        b.extend((data.len() as u64).to_be_bytes());
    } else {
        b.extend((data.len() as u32).to_be_bytes());
    }
    b.extend(data);
    b
}

/// One row of a zipped channel with prediction: each sample stored as the difference from the one
/// before it, and in 32 bits the row's first bytes, then its second bytes and so on, each byte the
/// difference from the byte before it.
fn predict(row: &[u8], depth: u16) -> Vec<u8> {
    let bytewise = |b: &[u8]| -> Vec<u8> { b.iter().scan(0u8, |prev, &v| Some(v.wrapping_sub(std::mem::replace(prev, v)))).collect() };
    match depth {
        16 => {
            let mut prev = 0u16;
            row.chunks(2)
                .flat_map(|s| {
                    let v = u16::from_be_bytes([s[0], s[1]]);
                    v.wrapping_sub(std::mem::replace(&mut prev, v)).to_be_bytes()
                })
                .collect()
        }
        32 => bytewise(&(0..4).flat_map(|k| row.chunks(4).map(move |s| s[k])).collect::<Vec<_>>()),
        _ => bytewise(row),
    }
}

/// One sample of `v` at `depth` (in 32 bits, `v` / 255 as a float).
fn sample_of(v: u8, depth: u16) -> Vec<u8> {
    if depth == 32 { (f32::from(v) / 255.0).to_be_bytes().to_vec() } else { vec![v; usize::from(depth / 8)] }
}

/// A channel of `n` samples of `v` (see [`sample_of`]) at `depth`, raw, zipped (with prediction
/// when `zip` is `Some(true)`) or PackBits rows of `width` when `rle`.
fn channel(v: u8, n: usize, width: usize, depth: u16, rle: bool, psb: bool, zip: Option<bool>) -> Vec<u8> {
    let sample = sample_of(v, depth);
    let row: Vec<u8> = std::iter::repeat_n(sample.as_slice(), width).flatten().copied().collect();
    if let Some(predicted) = zip {
        let rows = n.checked_div(width).unwrap_or(0);
        let one = if predicted { predict(&row, depth) } else { row };
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        for _ in 0..rows {
            std::io::Write::write_all(&mut z, &one).unwrap();
        }
        let mut d = vec![0, if predicted { 3 } else { 2 }];
        d.extend(z.finish().unwrap());
        return d;
    }
    if !rle || n == 0 {
        let mut d = vec![0, 0];
        d.extend(std::iter::repeat_n(sample.as_slice(), n).flatten());
        return d;
    }
    // Each row as literal runs of at most 128 bytes.
    let mut packed = vec![];
    for run in row.chunks(128) {
        packed.push((run.len() - 1) as u8);
        packed.extend(run);
    }
    let rows = n / width;
    let mut d = vec![0, 1];
    for _ in 0..rows {
        if psb {
            d.extend((packed.len() as u32).to_be_bytes());
        } else {
            d.extend((packed.len() as u16).to_be_bytes());
        }
    }
    for _ in 0..rows {
        d.extend(&packed);
    }
    d
}

/// The layer info: the count (negative: the merged image has transparency), the records, then
/// their channels.
fn layer_info(layers: &[L], depth: u16, rle: bool, psb: bool) -> Vec<u8> {
    let mut records: Vec<u8> = vec![];
    let mut data: Vec<u8> = vec![];
    for l in layers {
        let [t, lf, b, r] = l.rect;
        let (w, h) = ((r - lf).max(0) as usize, (b - t).max(0) as usize);
        let colors: Vec<(i16, u8)> = match l.inks {
            Some([c, m, y, k]) => vec![(0, c), (1, m), (2, y), (3, k)],
            None => vec![(0, l.rgba[0]), (1, l.rgba[1]), (2, l.rgba[2])],
        };
        let mut channels: Vec<(i16, Vec<u8>)> = std::iter::once((-1, l.rgba[3]))
            .chain(colors)
            .filter(|_| !l.bare)
            .map(|(id, v)| (id, channel(v, w * h, w, depth, rle, psb, l.zip)))
            .collect();
        if let Some(wide) = l.wide_inks {
            for ((_, d), v) in channels.iter_mut().skip(1).zip(wide) {
                *d = vec![0, 0];
                d.extend(std::iter::repeat_n(v.to_be_bytes(), w * h).flatten());
            }
        }
        if let (Some(pixels), Some((_, d))) = (&l.alpha, channels.first_mut()) {
            *d = vec![0, 0];
            for &p in pixels {
                d.extend(sample_of(p, depth));
            }
        }
        let mut mask = vec![];
        if let Some(([mt, ml, mb, mr], default, flags, pixels)) = &l.mask {
            let mut d = vec![0, 0];
            for &p in pixels {
                d.extend(sample_of(p, depth));
            }
            channels.push((-2, d));
            for v in [mt, ml, mb, mr] {
                mask.extend(v.to_be_bytes());
            }
            mask.extend([*default, *flags]);
            mask.extend(&l.mask_tail);
            mask.resize(mask.len().next_multiple_of(4), 0);
        }
        if let Some(pixels) = &l.user_mask {
            let mut d = vec![0, 0];
            d.extend(pixels.iter().flat_map(|&p| sample_of(p, depth)));
            channels.push((-3, d));
        }
        for v in l.rect {
            records.extend(v.to_be_bytes());
        }
        records.extend((channels.len() as u16).to_be_bytes());
        for (id, d) in &channels {
            records.extend(id.to_be_bytes());
            if psb {
                records.extend((d.len() as u64).to_be_bytes());
            } else {
                records.extend((d.len() as u32).to_be_bytes());
            }
            data.extend(d);
        }
        records.extend(b"8BIM");
        records.extend(l.blend);
        records.extend([l.opacity, u8::from(l.clipped), 0x08 | if l.hidden { 2 } else { 0 }, 0]);
        let mut extra = (mask.len() as u32).to_be_bytes().to_vec();
        extra.extend(mask);
        extra.extend(0u32.to_be_bytes());
        let ascii = l.legacy.unwrap_or(l.name.as_bytes());
        extra.push(ascii.len() as u8);
        extra.extend(ascii);
        // The Pascal string padded to a multiple of 4 (what comes before it is too).
        extra.resize(extra.len().next_multiple_of(4), 0);
        if l.legacy.is_none() {
            let units: Vec<u16> = l.name.encode_utf16().collect();
            let mut luni = (units.len() as u32).to_be_bytes().to_vec();
            luni.extend(units.iter().flat_map(|u| u.to_be_bytes()));
            extra.extend(block(b"luni", &luni, psb));
        }
        if let Some(kind) = l.divider {
            extra.extend(block(b"lsct", &[&kind.to_be_bytes()[..], b"8BIM", l.blend].concat(), psb));
        }
        for (key, d) in &l.blocks {
            extra.extend(block(key, d, psb));
        }
        extra.extend(l.extra_tail);
        records.extend((extra.len() as u32).to_be_bytes());
        records.extend(extra);
    }
    let mut info = (-(layers.len() as i16)).to_be_bytes().to_vec();
    info.extend(records);
    info.extend(data);
    info.resize(info.len().next_multiple_of(2), 0);
    info
}

/// An RGB document of `w` × `h` pixels at 72 ppi holding `layers` (bottom first). 16- and 32-bit
/// documents keep their layers in an `Lr16` or `Lr32` block.
fn file(w: u32, h: u32, layers: &[L], depth: u16, rle: bool, psb: bool) -> Vec<u8> {
    file_in(w, h, layers, depth, (rle, psb), 3, &[])
}

/// A document in color mode `mode` (1 Grayscale, 3 RGB, 4 CMYK, 8 Duotone) as [`file`] describes,
/// with image resources `resources`. The red of a layer is its gray in a gray document, which has no
/// use for the green and blue channels its records also list.
fn file_in(w: u32, h: u32, layers: &[L], depth: u16, (rle, psb): (bool, bool), mode: u16, resources: &[u8]) -> Vec<u8> {
    let colors = match mode {
        1 | 8 => 1,
        4 => 4,
        _ => 3,
    };
    let info = layer_info(layers, depth, rle, psb);
    let length = |n: usize, out: &mut Vec<u8>| {
        if psb {
            out.extend((n as u64).to_be_bytes());
        } else {
            out.extend((n as u32).to_be_bytes());
        }
    };
    let mut section = vec![];
    if depth == 8 {
        length(info.len(), &mut section);
        section.extend(info);
        section.extend(0u32.to_be_bytes());
    } else {
        length(0, &mut section);
        section.extend(0u32.to_be_bytes());
        section.extend(block(if depth == 32 { b"Lr32" } else { b"Lr16" }, &info, psb));
    }
    let mut f = b"8BPS".to_vec();
    f.extend(if psb { 2u16 } else { 1 }.to_be_bytes());
    f.extend([0; 6]);
    f.extend((colors as u16 + 1).to_be_bytes());
    f.extend(h.to_be_bytes());
    f.extend(w.to_be_bytes());
    f.extend(depth.to_be_bytes());
    f.extend(mode.to_be_bytes());
    f.extend(0u32.to_be_bytes());
    f.extend((resources.len() as u32).to_be_bytes());
    f.extend(resources);
    length(section.len(), &mut f);
    f.extend(section);
    // The merged image: raw, mid gray, opaque.
    f.extend([0, 0]);
    let n = (w * h) as usize * usize::from(depth / 8);
    f.extend(std::iter::repeat_n(128, n * colors));
    f.extend(std::iter::repeat_n(255, n));
    f
}

/// Bottom, a pass-through group of a multiply layer at 50 % and a hidden layer, a screen group, and
/// a layer at 40 % fill opacity.
fn stack() -> Vec<L> {
    let mut fill = layer("Faded", [1, 1, 3, 3], [0, 0, 255, 255]);
    fill.blocks.push((*b"iOpa", vec![102]));
    vec![
        layer("Bottom", [0, 0, 8, 8], [255, 0, 0, 255]),
        group_end(),
        L { blend: b"mul ", opacity: 128, ..layer("Inner A", [0, 0, 4, 4], [0, 255, 0, 255]) },
        L { hidden: true, ..layer("Inner B", [4, 4, 8, 8], [0, 0, 255, 255]) },
        group("Folder", b"pass"),
        group_end(),
        layer("Lit", [2, 2, 6, 6], [10, 20, 30, 128]),
        group("Screens", b"scrn"),
        fill,
    ]
}

/// A descriptor value of a synthetic layer comps resource or `cmls` item.
#[derive(Clone)]
enum D {
    Long(i32),
    Bool(bool),
    Text(&'static str),
    /// A unit double: the unit, then the value.
    Unit(&'static [u8; 4], f64),
    Enum(&'static str, &'static str),
    Obj(Vec<(&'static str, D)>),
    List(Vec<D>),
}

/// A key or class ID: a length of 0 and four characters, else the length and the characters.
fn desc_key(k: &str) -> Vec<u8> {
    let mut b = if k.len() == 4 { 0u32 } else { k.len() as u32 }.to_be_bytes().to_vec();
    b.extend(k.as_bytes());
    b
}

/// A Unicode string: a count of UTF-16 units, then the units.
fn desc_text(s: &str) -> Vec<u8> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut b = (units.len() as u32).to_be_bytes().to_vec();
    b.extend(units.iter().flat_map(|u| u.to_be_bytes()));
    b
}

/// A descriptor: an empty class name, the class ID, the count, then each item's key, type and value.
fn desc(items: &[(&'static str, D)]) -> Vec<u8> {
    let mut b = desc_text("");
    b.extend(desc_key("null"));
    b.extend((items.len() as u32).to_be_bytes());
    for (k, v) in items {
        b.extend(desc_key(k));
        b.extend(desc_value(v));
    }
    b
}

fn desc_value(v: &D) -> Vec<u8> {
    let mut b = vec![];
    match v {
        D::Long(n) => {
            b.extend(b"long");
            b.extend(n.to_be_bytes());
        }
        D::Bool(on) => {
            b.extend(b"bool");
            b.push(u8::from(*on));
        }
        D::Text(t) => {
            b.extend(b"TEXT");
            b.extend(desc_text(t));
        }
        D::Unit(unit, value) => {
            b.extend(b"UntF");
            b.extend(*unit);
            b.extend(value.to_be_bytes());
        }
        D::Enum(t, e) => {
            b.extend(b"enum");
            b.extend(desc_key(t));
            b.extend(desc_key(e));
        }
        D::Obj(items) => {
            b.extend(b"Objc");
            b.extend(desc(items));
        }
        D::List(items) => {
            b.extend(b"VlLs");
            b.extend((items.len() as u32).to_be_bytes());
            for i in items {
                b.extend(desc_value(i));
            }
        }
    }
    b
}

/// Image resource 1065 listing `comps`: (id, name, comment, what it records: 1 visibility, 2
/// position, 4 appearance).
fn comps_resource(comps: &[(i32, &'static str, &'static str, i32)]) -> Vec<u8> {
    let list = comps
        .iter()
        .map(|&(id, name, comment, captured)| {
            D::Obj(vec![("Nm  ", D::Text(name)), ("compID", D::Long(id)), ("capturedInfo", D::Long(captured)), ("comment", D::Text(comment))])
        })
        .collect();
    comp_descriptor_resource(&[("list", D::List(list))])
}

fn comp_descriptor_resource(items: &[(&'static str, D)]) -> Vec<u8> {
    let mut data = 16u32.to_be_bytes().to_vec();
    data.extend(desc(items));
    let mut b = b"8BIM".to_vec();
    b.extend(1065u16.to_be_bytes());
    b.extend([0, 0]);
    b.extend((data.len() as u32).to_be_bytes());
    b.extend(&data);
    b.resize(b.len().next_multiple_of(2), 0);
    b
}

/// One layer's settings for the comps: the comps it applies to, then its other items.
fn comp_setting(comps: &[i32], items: Vec<(&'static str, D)>) -> D {
    let mut items = items;
    items.push(("compList", D::List(comps.iter().map(|&id| D::Long(id)).collect())));
    D::Obj(items)
}

/// `l` with a `shmd` block holding a `cmls` item of `settings`.
fn with_comps(mut l: L, settings: Vec<D>) -> L {
    let mut cmls = 16u32.to_be_bytes().to_vec();
    cmls.extend(desc(&[("LyrI", D::Long(1)), ("layerSettings", D::List(settings))]));
    let mut shmd = 1u32.to_be_bytes().to_vec();
    shmd.extend(b"8BIMcmls");
    shmd.extend([0; 4]);
    shmd.extend((cmls.len() as u32).to_be_bytes());
    shmd.extend(cmls);
    l.blocks.push((*b"shmd", shmd));
    l
}

/// Two layers and three comps on a 16 × 16 canvas: "Hide Two" (id 1, visibility) hides Two and
/// stores a move of One it doesn't record; "Move One" (id 2, visibility and position) shows both
/// and moves One 10 px right and 2 px down; "Dim One" (id 3, appearance) gives One 50 % opacity,
/// 25 % fill and Multiply.
fn comps_file() -> Vec<u8> {
    let offset = |x: i32, y: i32| D::Obj(vec![("Hrzn", D::Long(x)), ("Vrtc", D::Long(y))]);
    let one = with_comps(
        layer("One", [0, 0, 4, 4], [255, 0, 0, 255]),
        vec![
            comp_setting(&[1], vec![("enab", D::Bool(true)), ("Ofst", offset(5, 5))]),
            comp_setting(&[2], vec![("enab", D::Bool(true)), ("Ofst", offset(10, 2))]),
            comp_setting(
                &[3],
                vec![(
                    "blendOptions",
                    D::Obj(vec![("Opct", D::Unit(b"#Prc", 50.0)), ("fillOpacity", D::Unit(b"#Prc", 25.0)), ("Md  ", D::Enum("BlnM", "Mltp"))]),
                )],
            ),
        ],
    );
    let two = with_comps(
        layer("Two", [8, 8, 12, 12], [0, 255, 0, 255]),
        vec![comp_setting(&[1], vec![("enab", D::Bool(false))]), comp_setting(&[2, 3], vec![("enab", D::Bool(true))])],
    );
    let resources = comps_resource(&[(1, "Hide Two", "", 1), (2, "Move One", "for the poster", 3), (3, "Dim One", "", 4)]);
    file_in(16, 16, &[one, two], 8, (false, false), 3, &resources)
}
