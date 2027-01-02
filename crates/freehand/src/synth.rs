//! Synthetic FreeHand 8–11 files for tests and fuzz seeds. This is not a FreeHand writer: it only
//! emits the few records the reader is tested against. Version 8 uses the raw stream and the
//! layout deltas in the format description; 9–11 use zlib.

use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;

struct Buf(Vec<u8>);

impl Buf {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend(v.to_be_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend(v.to_be_bytes());
    }
    fn fixed(&mut self, v: f64) {
        let n = (v * 65536.0).round();
        let n = if n.is_finite() { n.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32 } else { 0 };
        self.u32(n as u32);
    }
    fn id(&mut self, v: u32) {
        // Past 0xFF00 the id is a negative 32-bit number that counts from there.
        if v <= 0xFF00 {
            self.u16(v as u16);
        } else {
            self.u32(0xFF00u32.wrapping_sub(v));
        }
    }
    fn zeros(&mut self, n: usize) {
        self.0.resize(self.0.len() + n, 0);
    }
}

fn mname(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let size = u16::try_from(bytes.len().div_ceil(4).max(1)).unwrap_or(1);
    let mut w = Buf(Vec::new());
    w.u16(size);
    w.u16(u16::try_from(bytes.len()).unwrap_or(0));
    w.0.extend_from_slice(bytes);
    let total = (usize::from(size) + 1) * 4;
    w.0.resize(total, 0);
    w.0
}

fn color6(r: u16, g: u16, b: u16) -> Vec<u8> {
    color6_at(r, g, b, 9)
}

fn color6_at(r: u16, g: u16, b: u16, version: u8) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.u16(3);
    w.id(0);
    w.u16(r);
    w.u16(g);
    w.u16(b);
    w.u32(0);
    if version >= 10 {
        w.id(0);
    }
    w.zeros(12);
    w.0
}

fn basic_fill(color: u32) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(color);
    w.u32(0);
    w.0
}

fn line_pat(a: f64, b: f64) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.u16(2);
    w.zeros(8);
    w.fixed(a);
    w.fixed(b);
    w.0
}

fn basic_line(color: u32, dashes: u32, width: f64) -> Vec<u8> {
    arrow_line(color, dashes, width, [0, 0])
}

/// A stroke that names the arrowheads `arrows` for the first and the last point of its path.
fn arrow_line(color: u32, dashes: u32, width: f64, arrows: [u32; 2]) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(color);
    w.id(dashes);
    for id in arrows {
        w.id(id);
    }
    w.fixed(4.0);
    w.fixed(width);
    w.u32(0);
    w.0
}

/// Arrowhead art with straight sides, and room for one point more than it has. Only version 8 stores
/// the empty room.
fn arrow_path(kind: u16, art: &[[f64; 2]], version: u8) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    let count = u16::try_from(art.len()).unwrap_or(0);
    let room = count.saturating_add(1);
    w.u16(room);
    w.id(0);
    w.id(0);
    w.u32(0);
    w.zeros(8);
    w.u16(1);
    w.u16(count);
    w.fixed(3.8637);
    w.u16(kind);
    w.zeros(2);
    for p in art.iter().take(usize::from(count)) {
        node(&mut w, p[0], p[1]);
    }
    if version <= 8 {
        // Unused room can hold old bytes. A full count leaves none.
        w.0.extend(std::iter::repeat_n(0x5A, 27 * usize::from(room - count)));
    }
    w.0
}

fn elem(pairs: &[(u32, u32)]) -> Vec<u8> {
    elem_at(pairs, 9)
}

/// An attribute list with room for one pair more than it holds. Only version 8 stores the empty
/// room.
fn elem_at(pairs: &[(u32, u32)], version: u8) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    let count = u16::try_from(pairs.len()).unwrap_or(0);
    let room = count.saturating_add(1);
    w.u16(room);
    w.u16(count);
    w.u16(room);
    w.id(0);
    w.id(0);
    for (name, value) in pairs {
        w.id(*name);
        w.id(*value);
    }
    if version <= 8 {
        w.zeros(4 * usize::from(room - count));
    }
    w.0
}

fn node(w: &mut Buf, x: f64, y: f64) {
    w.zeros(3);
    w.fixed(x);
    w.fixed(y);
    w.fixed(x);
    w.fixed(y);
    w.fixed(x);
    w.fixed(y);
}

fn path(style: u32, flags: u8, pts: &[[f64; 2]]) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.u16(u16::try_from(pts.len()).unwrap_or(0));
    w.id(style);
    w.id(0);
    w.u32(0);
    w.zeros(9);
    w.u8(flags);
    w.u16(u16::try_from(pts.len()).unwrap_or(0));
    for p in pts {
        node(&mut w, p[0], p[1]);
    }
    w.0
}

/// A translation. Version 9 and later add an identity inverse the reader skips.
fn xform_at(x: f64, y: f64, version: u8) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    if version <= 8 {
        w.zeros(2);
        w.fixed(1.0);
        w.fixed(0.0);
        w.fixed(0.0);
        w.fixed(1.0);
        w.fixed(x);
        w.fixed(y);
        w.zeros(26);
        return w.0;
    }
    w.u8(0x33);
    w.u8(0x00);
    w.fixed(x);
    w.fixed(y);
    w.u8(0x04);
    w.u8(0);
    w.0
}

fn composite(style: u32, elements: u32) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(style);
    w.id(0);
    w.u32(0);
    w.u32(0);
    w.id(elements);
    w.0
}

fn group(elements: u32, xform: u32) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(0);
    w.id(0);
    w.u32(0);
    w.u32(0);
    w.id(elements);
    w.id(xform);
    w.0
}

fn graphic_style(parent: u32, attrs: u32, pairs: &[(u32, u32)]) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.u16(0);
    w.u16(u16::try_from(pairs.len()).unwrap_or(0));
    w.u16(0);
    w.id(parent);
    w.id(attrs);
    for (name, value) in pairs {
        w.id(*name);
        w.id(*value);
    }
    w.0
}

fn attribute_holder(value: u32) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(0);
    w.id(value);
    w.0
}

fn list(ids: &[u32]) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    let n = u16::try_from(ids.len()).unwrap_or(0);
    w.u16(n);
    w.u16(n);
    w.zeros(6);
    w.u16(0);
    for id in ids {
        w.id(*id);
    }
    w.0
}

fn rectangle_at(style: u32, b: [f64; 4], version: u8) -> Vec<u8> {
    let mut w = Buf(box_shape(style, b, Some((0.0, 0.0))));
    if version >= 11 {
        // Four extra corners, then the 9-byte tail. Zero keeps one sharp rectangle.
        w.zeros(6 * 4 + 9);
    }
    w.0
}

fn oval_at(style: u32, b: [f64; 4], version: u8) -> Vec<u8> {
    let mut w = Buf(box_shape(style, b, None));
    if version >= 11 {
        w.fixed(0.0);
        w.fixed(0.0);
        w.u8(0);
        w.u8(0);
    }
    w.0
}

fn box_shape(style: u32, b: [f64; 4], radii: Option<(f64, f64)>) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(style);
    w.id(0);
    w.u32(0);
    w.zeros(8);
    w.id(0);
    for v in b {
        w.fixed(v);
    }
    if let Some((rx, ry)) = radii {
        w.fixed(rx);
        w.fixed(ry);
    }
    w.0
}

fn stops(a: u32, b: u32) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.u16(2);
    w.u16(0);
    w.id(a);
    w.fixed(0.0);
    w.u32(0);
    w.id(b);
    w.fixed(1.0);
    w.u32(0);
    w.0
}

fn gradient(c1: u32, c2: u32, angle: f64, stops: u32) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(c1);
    w.id(c2);
    w.fixed(angle);
    w.zeros(8);
    w.id(stops);
    w.0
}

fn page(x: f64, y: f64, wdt: f64, hgt: f64) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.u32(0);
    w.u16(4);
    w.u16(0);
    for (id, v) in [(0x1C24, x), (0x1C2C, y), (0x1C34, wdt), (0x1C3C, hgt)] {
        w.u16(0);
        w.u16(id);
        w.fixed(v);
    }
    w.0
}

fn prop_list(name: u32, value: u32) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.u16(1);
    w.u16(1);
    w.u32(0);
    w.id(name);
    w.id(value);
    w.0
}

fn layer(elements: u32, name: u32) -> Vec<u8> {
    layer_vis(elements, name, 3)
}

fn layer_vis(elements: u32, name: u32, visibility: u16) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(0);
    w.u32(0);
    w.zeros(6);
    w.id(elements);
    w.id(name);
    w.u16(visibility);
    w.u16(0);
    w.0
}

fn block(layers: u32) -> Vec<u8> {
    block_at(layers, 0, 9)
}

/// The document block. `layers` is the layer list. Version 10 also stores `current`, the current
/// layer, right after it, and an id in the first slot, as FreeHand 10 files do.
fn block_at(layers: u32, current: u32, version: u8) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    if version == 10 {
        for i in 0..22 {
            w.id(match i {
                // Any record that is not a list.
                0 => 1,
                5 => layers,
                6 => current,
                _ => 0,
            });
        }
        w.u8(0);
        w.id(0);
        w.id(0);
        return w.0;
    }
    if version <= 8 {
        for i in 0..11 {
            w.id(if i == 5 { layers } else { 0 });
        }
        // A negative number, which starts like a four-byte id.
        w.fixed(-1.0);
        w.zeros(12);
        return w.0;
    }
    for i in 0..12 {
        w.id(if i == 5 { layers } else { 0 });
    }
    w.zeros(14);
    w.id(0);
    w.id(0);
    w.id(0);
    w.u8(0);
    let trailing = if version >= 11 { 4 } else { 1 };
    for _ in 0..trailing {
        w.id(0);
    }
    w.0
}

fn pack<S: AsRef<str>>(records: &[(S, Vec<u8>)], block_id: u32, props_id: u32) -> Vec<u8> {
    pack_at(records, block_id, props_id, 9)
}

fn pack_at<S: AsRef<str>>(records: &[(S, Vec<u8>)], block_id: u32, props_id: u32, version: u8) -> Vec<u8> {
    let mut names: Vec<&str> = Vec::new();
    for (name, _) in records {
        let name = name.as_ref();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let mut body = Vec::new();
    for (_, rec) in records {
        body.extend_from_slice(rec);
    }
    let mut tail = Buf(Vec::new());
    tail.id(block_id);
    tail.id(props_id);
    tail.id(0);
    tail.zeros(20);
    // A trailer page size that must lose to the real page record.
    tail.fixed(50.0);
    tail.fixed(50.0);
    body.extend_from_slice(&tail.0);

    let payload = if version <= 8 {
        body
    } else {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        if enc.write_all(&body).is_err() {
            return Vec::new();
        }
        let Ok(compressed) = enc.finish() else { return Vec::new() };
        compressed
    };
    let data_len = u32::try_from(12 + payload.len()).unwrap_or(0);
    let digit = b'0'.saturating_add(version.saturating_sub(5));

    let mut file = Vec::new();
    file.extend_from_slice(&[b'A', b'G', b'D', digit]);
    file.extend(0u32.to_be_bytes());
    file.extend(data_len.to_be_bytes());
    file.extend_from_slice(&payload);

    let mut dict = Buf(Vec::new());
    dict.u16(u16::try_from(names.len()).unwrap_or(0));
    dict.u16(0);
    for (i, name) in names.iter().enumerate() {
        dict.u16(u16::try_from(i + 1).unwrap_or(0));
        if version <= 8 {
            dict.u16(0);
        }
        dict.0.extend_from_slice(name.as_bytes());
        dict.u8(0);
        if version <= 8 {
            dict.u8(0);
            dict.u8(0);
        }
    }
    file.extend_from_slice(&dict.0);
    file.extend(u32::try_from(records.len()).unwrap_or(0).to_be_bytes());
    for (name, _) in records {
        let name = name.as_ref();
        let id = names.iter().position(|n| *n == name).and_then(|i| u16::try_from(i + 1).ok()).unwrap_or(0);
        file.extend(id.to_be_bytes());
    }
    file
}

fn symbol_class(group: u32) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(0);
    w.id(group);
    w.id(0);
    w.id(0);
    w.id(0);
    w.0
}

fn symbol_instance(class: u32, reflected: bool) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(0);
    w.id(0);
    w.zeros(8);
    w.id(class);
    if reflected {
        // Only the horizontal scale differs from identity.
        w.u8(0x20);
        w.u8(0);
        w.fixed(-1.0);
    } else {
        w.u8(0x04);
        w.u8(0);
    }
    w.0
}

/// A page, a layer, and `levels` groups inside one another, the innermost holding one path.
/// `levels` above a few tens of thousands would overflow the trailer's 16-bit block id.
pub fn nested_groups(levels: u32) -> Vec<u8> {
    let levels = levels.clamp(1, 20_000);
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    records.push(("Path".into(), path(0, 1, &[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]])));
    let mut child = 3u32;
    for _ in 0..levels {
        let list_id = u32::try_from(records.len()).unwrap_or(0).saturating_add(1);
        records.push(("MList".into(), list(&[child])));
        child = u32::try_from(records.len()).unwrap_or(0).saturating_add(1);
        records.push(("Group".into(), group(list_id, 0)));
    }
    let top = child;
    let layer_list = push(&mut records, "MList", list(&[top]));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 100.0, 100.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block(layers));
    pack(&records, block_id, props)
}

/// `paths` separate closed paths on one layer. Each path has `nodes` corners (2…64). One path
/// is modest; the cubics add up across the layer, about `paths * nodes`.
pub fn many_paths(paths: u32, nodes: u32) -> Vec<u8> {
    let paths = paths.clamp(1, 20_000);
    let nodes = nodes.clamp(2, 64);
    let pts: Vec<[f64; 2]> = (0..nodes).map(|i| [f64::from(i), if i % 2 == 0 { 0.0 } else { 4.0 }]).collect();
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    let mut ids = Vec::with_capacity(usize::try_from(paths).unwrap_or(0));
    for i in 0..paths {
        let dx = f64::from(i % 64) * 8.0;
        let dy = f64::from(i / 64) * 8.0;
        let shifted: Vec<[f64; 2]> = pts.iter().map(|p| [p[0] + dx, p[1] + dy]).collect();
        records.push(("Path".into(), path(0, 1, &shifted)));
        ids.push(u32::try_from(records.len()).unwrap_or(0));
    }
    let layer_list = push(&mut records, "MList", list(&ids));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 100.0, 100.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block(layers));
    pack(&records, block_id, props)
}

/// One compound path whose child list names the same closed path `children` times.
/// `nodes` is that path's corner count. The file stores the path once; each child builds it again.
pub fn compound_children(children: u32, nodes: u32) -> Vec<u8> {
    repeated_compound(children, nodes, 1)
}

/// `copies` of one compound path on the layer. The compound's child list names one closed path
/// `children` times, and `nodes` is that path's corner count. The path record is stored once.
/// Naming the compound more than once walks those children again.
pub fn repeated_compound(children: u32, nodes: u32, copies: u32) -> Vec<u8> {
    let children = children.clamp(1, 20_000);
    let nodes = nodes.clamp(2, 64);
    let copies = copies.clamp(1, 64);
    let pts: Vec<[f64; 2]> = (0..nodes).map(|i| [f64::from(i), 0.0]).collect();
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    records.push(("Path".into(), path(0, 1, &pts)));
    let path_id = 3u32;
    let ids = vec![path_id; usize::try_from(children).unwrap_or(0)];
    let list_id = push(&mut records, "MList", list(&ids));
    let comp = push(&mut records, "CompositePath", composite(0, list_id));
    let tops = vec![comp; usize::try_from(copies).unwrap_or(0)];
    let layer_list = push(&mut records, "MList", list(&tops));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 100.0, 100.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block(layers));
    pack(&records, block_id, props)
}

/// `copies` groups on one layer, each naming the same list of `entries` zero ids.
/// The list is stored once. Walking it again spends the object budget for every zero.
pub fn repeated_zero_list(entries: u32, copies: u32) -> Vec<u8> {
    let entries = entries.clamp(1, 4_096);
    let copies = copies.clamp(1, 64);
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    let zeros = vec![0u32; usize::try_from(entries).unwrap_or(0)];
    let list_id = push(&mut records, "MList", list(&zeros));
    let mut groups = Vec::new();
    for _ in 0..copies {
        groups.push(push(&mut records, "Group", group(list_id, 0)));
    }
    let layer_list = push(&mut records, "MList", list(&groups));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 100.0, 100.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block(layers));
    pack(&records, block_id, props)
}

/// One text block, named `paras` times from one story, on one text column.
/// FreeHand 8, so the record stream is stored raw. The paragraph is stored once.
pub fn repeated_paragraph(text: &str, paras: u32) -> Vec<u8> {
    let paras = paras.clamp(1, 64);
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    let block = push(&mut records, "TextBlok", text_blok(text));
    let para = push(&mut records, "Paragraph", paragraph(block));
    let ids = vec![para; usize::try_from(paras).unwrap_or(0)];
    let story = push(&mut records, "TString", tstring(&ids));
    let column = push(&mut records, "TextColumn", text_column(story));
    let layer_list = push(&mut records, "MList", list(&[column]));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 200.0, 200.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block_at(layers, layer, 8));
    pack_at(&records, block_id, props, 8)
}

fn text_blok(text: &str) -> Vec<u8> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let len = units.len().min(usize::from(u16::MAX));
    let size = len.div_ceil(2).max(1);
    let body = size.saturating_mul(4);
    let mut w = Buf(Vec::new());
    w.u16(u16::try_from(size).unwrap_or(1));
    w.u16(u16::try_from(len).unwrap_or(0));
    for u in units.iter().take(len) {
        w.u16(*u);
    }
    let used = len.saturating_mul(2);
    if body > used {
        w.zeros(body - used);
    }
    w.0
}

fn paragraph(block: u32) -> Vec<u8> {
    styled_paragraph(block, &[])
}

/// A paragraph with character styles, each from a UTF-16 position on.
fn styled_paragraph(block: u32, runs: &[(u16, u32)]) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    let n = u16::try_from(runs.len()).unwrap_or(0);
    w.u16(n);
    w.u16(n);
    w.u16(0);
    w.id(0);
    w.id(block);
    for (start, style) in runs {
        w.u16(*start);
        w.id(*style);
        w.zeros(20);
    }
    w.0
}

fn tstring(paras: &[u32]) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    let n = u16::try_from(paras.len()).unwrap_or(0);
    w.u16(n);
    w.u16(n);
    w.zeros(16);
    for id in paras {
        w.id(*id);
    }
    w.0
}

fn text_column(story: u32) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.zeros(4);
    w.u16(2);
    w.u16(0);
    w.id(0);
    w.id(0);
    w.zeros(8);
    w.id(0);
    w.id(story);
    w.id(0);
    for (id, value) in [(0x140C, 90.0), (0x131C, 60.0)] {
        w.u16(0);
        w.u16(id);
        w.fixed(value);
    }
    w.0
}

/// One text on a path and, stored after its letter placement, one triangle, in the layout of
/// FreeHand `version` (8, 9, 10 or 11). The path runs from (20, 50) to (120, 50) and the text's
/// own transform moves it by (30, 40) on a page of 200 by 200.
pub fn text_on_path(text: &str, version: u8) -> Vec<u8> {
    path_text(text, version, true)
}

/// [`text_on_path`] in FreeHand 9, with the path's id naming the text's story.
pub fn text_off_its_path(text: &str) -> Vec<u8> {
    path_text(text, 9, false)
}

fn path_text(text: &str, version: u8, has_path: bool) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    let block = push(&mut records, "TextBlok", text_blok(text));
    let para = push(&mut records, "Paragraph", paragraph(block));
    let story = push(&mut records, "TString", tstring(&[para]));
    let placement = push(&mut records, "PathTextLineInfo", path_text_line_info(5));
    let moved = push(&mut records, "Xform", xform_at(30.0, 40.0, version));
    let track = push(&mut records, "Path", path(0, 0, &[[20.0, 50.0], [120.0, 50.0]]));
    let line = push(&mut records, "TFOnPath", path_text_object(moved, story, placement, if has_path { track } else { story }));
    let triangle = push(&mut records, "Path", path(0, 1, &[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]));
    let layer_list = push(&mut records, "MList", list(&[line, triangle]));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 200.0, 200.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block_at(layers, layer, version));
    pack_at(&records, block_id, props, version)
}

/// What is wrong with the first shape of [`shapes_in_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeDamage {
    None,
    /// The character style names no shape.
    NoProperty,
    /// The character style names a color as the holder of the shape.
    WrongHolder,
    /// The holder names the rectangle in the group instead of the group.
    WrongGroup,
    /// The holder stores no height.
    NoHeight,
    /// The holder stores a width of 0.
    NoWidth,
    /// The group has no objects.
    NoArt,
    /// The group also holds the text that the shape stands in.
    HoldsText,
    /// The stored height is far less than the art is tall.
    TooLow,
}

/// The text "◆◆-12" at 20 points, where each ◆ is a shape, in the layout of FreeHand `version` (8, 9,
/// 10 or 11). The two shapes are the same red square of 30 points, stored twice as 32 wide and 40
/// high. Its group moves it to 0, 0. The text is in the box of [`one_line_box`], or on the path of
/// [`text_on_path`].
pub fn shapes_in_text(version: u8, on_path: bool, damage: ShapeDamage) -> Vec<u8> {
    shapes_in_text_of("", version, on_path, damage)
}

/// [`shapes_in_text`] in the font `font`, or without a font name when it is empty.
pub fn shapes_in_text_of(font: &str, version: u8, on_path: bool, damage: ShapeDamage) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    for name in ["fill", "pages", "Ink"] {
        records.push(("MName".into(), mname(name)));
    }
    let font = if font.is_empty() { vec![] } else { vec![(0x1739, push(&mut records, "MName", mname(font)))] };
    let red = push(&mut records, "Color6", color6_at(65535, 0, 0, version));
    let fill = push(&mut records, "BasicFill", basic_fill(red));
    let paint = push(&mut records, "ElemPropLst", elem_at(&[(1, fill)], version));
    let to_zero = push(&mut records, "Xform", xform_at(-100.0, -200.0, version));
    let plain = push(&mut records, "VMpObj", bag(&[(0x1734, 20.0)], &font));
    let mut styles = [0; 2];
    let mut first_art = 0;
    for (style, damage) in styles.iter_mut().zip([damage, ShapeDamage::None]) {
        let square = push(&mut records, "Rectangle", rectangle_at(paint, [100.0, 200.0, 130.0, 230.0], version));
        let art = push(&mut records, "MList", list(if damage == ShapeDamage::NoArt { &[] } else { std::slice::from_ref(&square) }));
        if first_art == 0 {
            first_art = art;
        }
        let group = push(&mut records, "Group", group(art, to_zero));
        let width = if damage == ShapeDamage::NoWidth { 0.0 } else { 32.0 };
        let sizes = match damage {
            ShapeDamage::NoHeight => vec![(0x1774, width)],
            ShapeDamage::TooLow => vec![(0x1774, width), (0x177C, 0.125)],
            _ => vec![(0x1774, width), (0x177C, 40.0)],
        };
        let shape = if damage == ShapeDamage::WrongGroup { square } else { group };
        let holder = push(&mut records, "VMpObj", bag(&sizes, &[(0x16C9, shape)]));
        let named: &[(u16, u32)] = match damage {
            ShapeDamage::NoProperty => &[],
            ShapeDamage::WrongHolder => &[(0x16C9, red)],
            _ => &[(0x16C9, holder)],
        };
        *style = push(&mut records, "VMpObj", bag(&[(0x1734, 20.0)], &[&font, named].concat()));
    }
    let block = push(&mut records, "TextBlok", text_blok("\u{F005}\u{F005}-12"));
    let para = push(&mut records, "Paragraph", styled_paragraph(block, &[(0, styles[0]), (1, styles[1]), (2, plain)]));
    let story = push(&mut records, "TString", tstring(&[para]));
    let text = if on_path {
        let placement = push(&mut records, "PathTextLineInfo", path_text_line_info(5));
        let moved = push(&mut records, "Xform", xform_at(30.0, 40.0, version));
        let track = push(&mut records, "Path", path(0, 0, &[[20.0, 50.0], [120.0, 50.0]]));
        push(&mut records, "TFOnPath", path_text_object(moved, story, placement, track))
    } else {
        one_line_column(&mut records, story, 6, version)
    };
    if damage == ShapeDamage::HoldsText
        && let Some((_, art)) = usize::try_from(first_art).ok().and_then(|id| records.get_mut(id - 1))
    {
        // The square is the record before its list.
        *art = list(&[first_art - 1, text]);
    }
    let layer_list = push(&mut records, "MList", list(&[text]));
    let layer = push(&mut records, "Layer", layer(layer_list, 3));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 200.0, 200.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(2, pages));
    let block_id = push(&mut records, "Block", block_at(layers, layer, version));
    pack_at(&records, block_id, props, version)
}

/// `text` at 20 points in the box that FreeHand `version` (8, 9, 10 or 11) draws around one line: as
/// wide as the line and 21 points tall. On a page of 200 by 200, its top left corner is 100 points
/// from the left and from the top, and the baseline is 16 points below the top. The stored line shows
/// `shown` UTF-16 units, where the end of the paragraph is one more than the text has.
pub fn one_line_box(text: &str, shown: u16, version: u8) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    for name in ["pages", "Ink"] {
        records.push(("MName".into(), mname(name)));
    }
    let style = push(&mut records, "VMpObj", bag(&[(0x1734, 20.0)], &[]));
    let block = push(&mut records, "TextBlok", text_blok(text));
    let para = push(&mut records, "Paragraph", styled_paragraph(block, &[(0, style)]));
    let story = push(&mut records, "TString", tstring(&[para]));
    let column = one_line_column(&mut records, story, shown, version);
    let layer_list = push(&mut records, "MList", list(&[column]));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 200.0, 200.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block_at(layers, layer, version));
    pack_at(&records, block_id, props, version)
}

/// The text object of [`one_line_box`], stored after its line.
fn one_line_column(records: &mut Vec<(String, Vec<u8>)>, story: u32, shown: u16, version: u8) -> u32 {
    let mut table = Buf(Vec::new());
    table.u16(5);
    table.u16(1);
    for value in [100.0, 84.0, 58.0] {
        table.fixed(value);
    }
    table.u16(0);
    table.u16(shown);
    table.zeros(34);
    // Versions 8 and 9 store the four rows that are not used too.
    table.zeros(if version < 10 { 4 * 50 } else { 0 });
    let table = push(records, "LineTable", table.0);
    let mut w = Buf(Vec::new());
    w.zeros(4);
    w.u16(5);
    w.u16(0);
    w.id(0);
    w.id(0);
    w.zeros(8);
    w.id(0);
    w.id(story);
    w.id(0);
    for (id, value) in [(0x134C, 100.0), (0x13DC, 100.0), (0x140C, 58.0), (0x131C, 21.0)] {
        w.u16(0);
        w.u16(id);
        w.fixed(value);
    }
    w.u16(2);
    w.u16(0x1369);
    w.id(table);
    push(records, "TextColumn", w.0)
}

/// A property bag with numbers and record ids.
fn bag(numbers: &[(u16, f64)], records: &[(u16, u32)]) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.u32(0);
    w.u16(u16::try_from(numbers.len() + records.len()).unwrap_or(0));
    w.u16(0);
    for (id, value) in numbers {
        w.u16(0);
        w.u16(*id);
        w.fixed(*value);
    }
    for (id, record) in records {
        w.u16(2);
        w.u16(*id);
        w.id(*record);
    }
    w.0
}

/// The stored letter placement of a text on a path, with `rows` rows.
pub(crate) fn path_text_line_info(rows: u16) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.u16(rows);
    // No byte is zero, so a reader that takes a different size misreads the next record.
    w.0.extend(std::iter::repeat_n(0x5A, 4 + 8 * usize::from(rows)));
    w.0
}

/// A path text object with the ids of its letter placement and its path, and no frame.
fn path_text_object(xform: u32, story: u32, placement: u32, track: u32) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.zeros(4);
    w.u16(2);
    w.u16(0);
    w.id(0);
    w.id(0);
    w.zeros(8);
    w.id(xform);
    w.id(story);
    w.id(0);
    // Kind 2 is a record id.
    for (id, record) in [(0x1399, placement), (0x13D1, track)] {
        w.u16(2);
        w.u16(id);
        w.id(record);
    }
    w.0
}

/// `levels` groups. Group `A_k` names the list `[A_{k-1}, A_{k-1}]`, and the bottom list names
/// one path twice. The file stays small. Walking the sharing builds about `2^levels` objects.
pub fn shared_groups(levels: u32) -> Vec<u8> {
    let levels = levels.clamp(1, 64);
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    records.push(("Path".into(), path(0, 1, &[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]])));
    let mut child = 3u32;
    for _ in 0..levels {
        let list_id = u32::try_from(records.len()).unwrap_or(0).saturating_add(1);
        records.push(("MList".into(), list(&[child, child])));
        child = u32::try_from(records.len()).unwrap_or(0).saturating_add(1);
        records.push(("Group".into(), group(list_id, 0)));
    }
    let top = child;
    let layer_list = push(&mut records, "MList", list(&[top]));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 100.0, 100.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block(layers));
    pack(&records, block_id, props)
}

/// A graphic style whose attribute list names that same style twice, with a red solid fill.
/// Applying both edges without a seen-set walks the style again at every depth.
pub fn doubled_style() -> Vec<u8> {
    // 6 is the style, 9 is the list of two holders that both point at 6.
    let records: Vec<(&str, Vec<u8>)> = vec![
        ("MName", mname("pages")),                                     // 1
        ("MName", mname("Ink")),                                       // 2
        ("MName", mname("fill")),                                      // 3
        ("Color6", color6(65535, 0, 0)),                               // 4
        ("BasicFill", basic_fill(4)),                                  // 5
        ("GraphicStyle", graphic_style(0, 9, &[(3, 5)])),              // 6
        ("AttributeHolder", attribute_holder(6)),                      // 7
        ("AttributeHolder", attribute_holder(6)),                      // 8
        ("MList", list(&[7, 8])),                                      // 9
        ("Path", path(6, 1, &[[0.0, 0.0], [12.0, 0.0], [12.0, 8.0]])), // 10
        ("MList", list(&[10])),                                        // 11
        ("Layer", layer(11, 2)),                                       // 12
        ("MList", list(&[12])),                                        // 13
        ("VMpObj", page(0.0, 0.0, 40.0, 30.0)),                        // 14
        ("MList", list(&[14])),                                        // 15
        ("PropLst", prop_list(1, 15)),                                 // 16
        ("Block", block(13)),                                          // 17
    ];
    pack(&records, 17, 16)
}

/// Two groups whose child lists point at each other.
pub fn cyclic_groups() -> Vec<u8> {
    // 1 pages, 2 Ink, 3 path, 4 list→group B, 5 list→group A, 6 group A, 7 group B.
    let records: Vec<(&str, Vec<u8>)> = vec![
        ("MName", mname("pages")),
        ("MName", mname("Ink")),
        ("Path", path(0, 1, &[[0.0, 0.0], [8.0, 0.0], [8.0, 8.0]])),
        ("MList", list(&[7])),
        ("MList", list(&[6, 3])),
        ("Group", group(4, 0)),
        ("Group", group(5, 0)),
        ("MList", list(&[6])),
        ("Layer", layer(8, 2)),
        ("MList", list(&[9])),
        ("VMpObj", page(0.0, 0.0, 100.0, 100.0)),
        ("MList", list(&[11])),
        ("PropLst", prop_list(1, 12)),
        ("Block", block(10)),
    ];
    pack(&records, 14, 13)
}

/// A symbol instance whose master group contains that same instance.
pub fn cyclic_symbol() -> Vec<u8> {
    // 3 class→group 6, 4 instance→class 3, 5 list of the instance, 6 the group.
    let records: Vec<(&str, Vec<u8>)> = vec![
        ("MName", mname("pages")),
        ("MName", mname("Ink")),
        ("SymbolClass", symbol_class(6)),
        ("SymbolInstance", symbol_instance(3, false)),
        ("MList", list(&[4])),
        ("Group", group(5, 0)),
        ("MList", list(&[6])),
        ("Layer", layer(7, 2)),
        ("MList", list(&[8])),
        ("VMpObj", page(0.0, 0.0, 100.0, 100.0)),
        ("MList", list(&[10])),
        ("PropLst", prop_list(1, 11)),
        ("Block", block(9)),
    ];
    pack(&records, 13, 12)
}

/// One empty group beside a path whose style names a content fill (a group) and a zero paint id.
pub fn empty_group_and_content_fill() -> Vec<u8> {
    let records: Vec<(&str, Vec<u8>)> = vec![
        ("MName", mname("pages")),                                    // 1
        ("MName", mname("Ink")),                                      // 2
        ("MName", mname("fill")),                                     // 3
        ("MName", mname("contents")),                                 // 4
        ("Color6", color6(0, 65535, 0)),                              // 5
        ("BasicFill", basic_fill(5)),                                 // 6
        ("MList", list(&[])),                                         // 7 empty
        ("Group", group(7, 0)),                                       // 8
        ("Group", group(7, 0)),                                       // 9 content drawing, referenced as a fill
        ("ElemPropLst", elem(&[(3, 6), (4, 9), (4, 0)])),             // 10 fill, content, and a zero id
        ("Path", path(10, 1, &[[1.0, 1.0], [4.0, 1.0], [4.0, 4.0]])), // 11
        ("MList", list(&[8, 11])),                                    // 12
        ("Layer", layer(12, 2)),                                      // 13
        ("MList", list(&[13])),                                       // 14
        ("VMpObj", page(0.0, 0.0, 80.0, 40.0)),                       // 15
        ("MList", list(&[15])),                                       // 16
        ("PropLst", prop_list(1, 16)),                                // 17
        ("Block", block(14)),                                         // 18
    ];
    pack(&records, 18, 17)
}

fn push(records: &mut Vec<(String, Vec<u8>)>, name: &str, body: Vec<u8>) -> u32 {
    records.push((name.into(), body));
    u32::try_from(records.len()).unwrap_or(0)
}

/// A one-page FreeHand 9 drawing: a translated closed path, a rectangle, an oval with a gradient.
pub fn demo() -> Vec<u8> {
    demo_at(9)
}

/// A 200 by 200 pt page with the image file `file` placed twice, and one triangle stored after the
/// image, in the layout of FreeHand `version` (8, 9, 10 or 11). The picture is 40 by 30 pt and
/// turned a quarter to the left: its top-left corner is 50 pt from the left of the page and 170 pt
/// from the top. A group repeats it 60 pt to the right. The file is cut into pieces of 32 bytes,
/// or longer ones when a data list cannot count that many, stored last piece first.
pub fn placed_image(file: &[u8], version: u8) -> Vec<u8> {
    placed_image_with(file, version, false)
}

/// [`placed_image`], with the Transparent setting of the picture on or off.
pub fn placed_image_with(file: &[u8], version: u8, transparent: bool) -> Vec<u8> {
    let mut records = image_names();
    let size = file.len().div_ceil(usize::from(u16::MAX)).max(32);
    let mut pieces: Vec<u32> = file.rchunks(size).map(|piece| push(&mut records, "Data", data(piece))).collect();
    pieces.reverse();
    let data = push(&mut records, "DataList", data_list(&pieces, file.len()));
    image_page(records, [data, 0], version, transparent)
}

/// The page of [`placed_image`] with the image linked to a file outside the drawing. Its record holds
/// the file name `name` and the bytes of its full path, `path`.
pub fn linked_image(name: &str, path: &[u8], version: u8) -> Vec<u8> {
    linked_image_with(name, path, version, false)
}

/// [`linked_image`], with the Transparent setting of the picture on or off.
pub fn linked_image_with(name: &str, path: &[u8], version: u8, transparent: bool) -> Vec<u8> {
    let mut records = image_names();
    let name = push(&mut records, "UString", ustring(name));
    let link = push(&mut records, "FileDescriptor", file_descriptor(name, path));
    image_page(records, [0, link], version, transparent)
}

fn image_names() -> Vec<(String, Vec<u8>)> {
    vec![("MName".into(), mname("pages")), ("MName".into(), mname("Ink"))]
}

/// The rest of the drawing of [`placed_image`], after the `records` of the image's file. `file` is the
/// list of its pieces and the record that names it, one of them 0.
fn image_page(mut records: Vec<(String, Vec<u8>)>, file: [u32; 2], version: u8, transparent: bool) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let turn = push(&mut records, "Xform", matrix_at([0.0, -1.0, 100.0, 1.0, 0.0, 20.0], version));
    let image = push(&mut records, "ImageImport", image_import(file, turn, [10.0, 20.0, 40.0, 30.0], version, transparent));
    let triangle = push(&mut records, "Path", path(0, 1, &[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]));
    let shift = push(&mut records, "Xform", xform_at(60.0, 0.0, version));
    let again = push(&mut records, "MList", list(&[image]));
    let group = push(&mut records, "Group", group(again, shift));
    let layer_list = push(&mut records, "MList", list(&[image, group, triangle]));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 200.0, 200.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block_at(layers, layer, version));
    pack_at(&records, block_id, props, version)
}

/// A 200 by 100 pt page with five red 2 pt strokes and an unpainted triangle, stored in that order
/// after the arrowhead art. Four strokes are on level lines from 20 to 120 pt across, 80, 70, 60 and
/// 50 pt from the top. The first has the arrowhead `art` at its start, the second at its end and the
/// third at both. The fourth names arrowheads without a point. The fifth is on a closed path and names
/// `art` for both ends. `art` is in FreeHand's units for an `ArrowPath` of `kind`.
pub fn arrow_lines(kind: u16, art: &[[f64; 2]], version: u8) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    records.push(("MName".into(), mname("stroke")));
    let red = push(&mut records, "Color6", color6_at(65535, 0, 0, version));
    let head = push(&mut records, "ArrowPath", arrow_path(kind, art, version));
    let empty = push(&mut records, "ArrowPath", arrow_path(kind, &[], version));
    let mut drawn = Vec::new();
    for (arrows, y) in [([head, 0], 20.0), ([0, head], 30.0), ([head, head], 40.0), ([empty, empty], 50.0)] {
        let line = push(&mut records, "BasicLine", arrow_line(red, 0, 2.0, arrows));
        let style = push(&mut records, "ElemPropLst", elem_at(&[(3, line)], version));
        drawn.push(push(&mut records, "Path", path(style, 0, &[[20.0, y], [120.0, y]])));
    }
    let line = push(&mut records, "BasicLine", arrow_line(red, 0, 2.0, [head, head]));
    let style = push(&mut records, "ElemPropLst", elem_at(&[(3, line)], version));
    drawn.push(push(&mut records, "Path", path(style, 1, &[[20.0, 60.0], [40.0, 60.0], [40.0, 80.0]])));
    drawn.push(push(&mut records, "Path", path(0, 1, &[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]])));
    let layer_list = push(&mut records, "MList", list(&drawn));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 200.0, 100.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block_at(layers, layer, version));
    pack_at(&records, block_id, props, version)
}

/// `piece` in a Data record, which is padded to whole 4-byte blocks.
fn data(piece: &[u8]) -> Vec<u8> {
    let blocks = piece.len().div_ceil(4);
    let mut w = Buf(Vec::new());
    w.u16(u16::try_from(blocks).unwrap_or(0));
    w.u32(u32::try_from(piece.len()).unwrap_or(0));
    w.0.extend_from_slice(piece);
    w.zeros(blocks * 4 - piece.len());
    w.0
}

fn data_list(pieces: &[u32], size: usize) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.u16(u16::try_from(pieces.len()).unwrap_or(0));
    w.u32(u32::try_from(size).unwrap_or(0));
    w.u32(0);
    for id in pieces {
        w.id(*id);
    }
    w.0
}

/// `m11, m12, m13, m21, m22, m23` with all six numbers stored.
fn matrix_at([a, b, x, c, d, y]: [f64; 6], version: u8) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    if version <= 8 {
        w.zeros(2);
    } else {
        w.u8(0x03);
        w.u8(0x60);
    }
    for v in [a, c, b, d, x, y] {
        w.fixed(v);
    }
    if version <= 8 {
        w.zeros(26);
    } else {
        // The reader skips the inverse, so an identity stands in for it.
        w.u8(0x04);
        w.u8(0);
    }
    w.0
}

fn ustring(text: &str) -> Vec<u8> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let size = units.len().div_ceil(2).max(1);
    let mut w = Buf(Vec::new());
    w.u16(u16::try_from(size).unwrap_or(0));
    w.u16(u16::try_from(units.len()).unwrap_or(0));
    for unit in units {
        w.u16(unit);
    }
    w.0.resize((size + 1) * 4, 0);
    w.0
}

fn file_descriptor(name: u32, path: &[u8]) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(name);
    w.id(0);
    w.zeros(5);
    let bytes = [b"Windows\0".as_slice(), path, b"\0\x5A\x5A"].concat();
    w.u16(u16::try_from(bytes.len()).unwrap_or(0));
    w.0.extend(bytes);
    w.0
}

/// `file` is the list of the pieces of the image file and the record of the file it links to.
fn image_import(file: [u32; 2], xform: u32, b: [f64; 4], version: u8, transparent: bool) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.id(0);
    w.id(0);
    w.zeros(8);
    if version > 8 {
        w.id(0);
    }
    for id in file {
        w.id(id);
    }
    w.id(xform);
    for v in b {
        w.fixed(v);
    }
    // No byte is zero, so a reader that takes a different size misreads the next record.
    // Only the lowest bit of the first two is Transparent.
    w.u16(if transparent { 0x5A5B } else { 0x5A5A });
    w.0.extend_from_slice(&[0x5A; 16]);
    if version > 8 {
        w.0.extend_from_slice(b"BMP\0");
    }
    if version >= 11 {
        w.0.extend_from_slice(&[0x5A; 2]);
    }
    w.0
}

/// A FreeHand 8 Data record whose opaque bytes match the positional PICT probe.
/// Returns an error when the supplied picture cannot fit the record's 16-bit block count.
pub fn with_pict_header(picture: &[u8]) -> Result<Vec<u8>, &'static str> {
    // The picture starts at file offset 512, after the AGD header and Data length fields.
    let picture_end = (512usize - 12 - 6).checked_add(picture.len()).ok_or("picture is too large for a Data record")?;
    let blocks = u16::try_from(picture_end.max(512).div_ceil(4)).map_err(|_| "picture is too large for a Data record")?;
    let size = u32::from(blocks) * 4;
    let mut data = Buf(Vec::new());
    data.u16(blocks);
    data.u32(size);
    data.zeros(usize::from(blocks) * 4);
    let at: usize = 512 - 12;
    data.0[at..at + picture.len()].copy_from_slice(picture);
    Ok(pack_at(&[("Data", data.0)], 0, 0, 8))
}

/// A MacBinary II file called `name` (at most 63 bytes are kept) that holds `data` and a short
/// resource fork, each padded to 128 bytes.
pub fn macbinary(name: &[u8], data: &[u8]) -> Vec<u8> {
    let name = &name[..name.len().min(63)];
    let resources = [0x5A; 40];
    let mut file = vec![0; 128];
    file[1] = name.len() as u8;
    file[2..2 + name.len()].copy_from_slice(name);
    file[65..73].copy_from_slice(b"AGD6FH11");
    file[83..87].copy_from_slice(&(data.len() as u32).to_be_bytes());
    file[87..91].copy_from_slice(&(resources.len() as u32).to_be_bytes());
    // The version that wrote the file and the oldest one that can read it.
    file[122..124].fill(129);
    let checksum = crate::macbinary::crc16(&file[..124]);
    file[124..126].copy_from_slice(&checksum.to_be_bytes());
    for fork in [data, &resources] {
        file.extend_from_slice(fork);
        file.resize(file.len().next_multiple_of(128), 0);
    }
    file
}

/// The same drawing as [`demo`], stored with the layout of FreeHand `version` (8, 9, 10 or 11).
pub fn demo_at(version: u8) -> Vec<u8> {
    let version = version.clamp(8, 11);
    pack_at(&demo_records(version), 26, 25, version)
}

/// A drawing whose records come after `filler` records that nothing names, so that their ids can
/// need the four-byte form. It has a compound path of two squares. The first square is filled with
/// a red tint of a blue color, and the second is in a compound path of its own.
pub fn far_ids(filler: u32, version: u8) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    records.push(("MName".into(), mname("fill")));
    for _ in 0..filler.min(300_000) {
        records.push(("MName".into(), mname("x")));
    }
    let base = push(&mut records, "Color6", color6_at(0, 0, 65535, version));
    let tint = push(&mut records, "TintColor6", tint6_at([65535, 0, 0], base, version));
    let fill = push(&mut records, "BasicFill", basic_fill(tint));
    let style = push(&mut records, "ElemPropLst", elem_at(&[(3, fill)], version));
    let square = |at: f64| [[at, at], [at + 10.0, at], [at + 10.0, at + 10.0], [at, at + 10.0]];
    let outer = push(&mut records, "Path", path(style, 1, &square(10.0)));
    let inner = push(&mut records, "Path", path(0, 1, &square(50.0)));
    let inner_list = push(&mut records, "MList", list(&[inner]));
    let nested = push(&mut records, "CompositePath", composite(0, inner_list));
    let both = push(&mut records, "MList", list(&[outer, nested]));
    let compound = push(&mut records, "CompositePath", composite(0, both));
    let layer_list = push(&mut records, "MList", list(&[compound]));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 200.0, 100.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block_at(layers, layer, version));
    pack_at(&records, block_id, props, version)
}

/// A 100 percent tint of `base` with four ink amounts.
pub(crate) fn tint6_at([r, g, b]: [u16; 3], base: u32, version: u8) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    w.u16(4);
    w.id(0);
    w.u16(r);
    w.u16(g);
    w.u16(b);
    w.zeros(if version >= 10 { 6 } else { 4 });
    w.id(base);
    w.u16(0xFFFF);
    // No byte is zero, so a reader that takes a different size misreads the next record.
    w.0.extend(std::iter::repeat_n(0x5A, 2 + 4 * 4));
    w.0
}

/// A blend of two groups with three steps, and a triangle on top of it. As in a FreeHand file, the
/// record names the two groups, then the paths of the first group and those of the second, and has
/// an entry for each of those paths. The triangle and the layer are stored after the blend.
pub fn blend_of_groups(version: u8) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    let square = |x: f64, y: f64| path(0, 1, &[[x, y], [x + 10.0, y], [x + 10.0, y + 10.0], [x, y + 10.0]]);
    let mut groups = Vec::new();
    let mut paths = Vec::new();
    for x in [10.0, 100.0] {
        let own = [20.0, 40.0].map(|y| push(&mut records, "Path", square(x, y)));
        let children = push(&mut records, "MList", list(&own));
        groups.push(push(&mut records, "Group", group(children, 0)));
        let copies = [20.0, 40.0].map(|y| push(&mut records, "Path", square(x, y)));
        paths.push(push(&mut records, "List", list(&copies)));
    }
    let objects = push(&mut records, "MList", list(&groups));
    let blend = push(&mut records, "MultiBlend", blend(1, [objects, paths[0], paths[1]], Some(4), (3, [25.0, 75.0])));
    let triangle = push(&mut records, "Path", path(0, 1, &[[0.0, 0.0], [30.0, 0.0], [15.0, 40.0]]));
    let layer_list = push(&mut records, "MList", list(&[blend, triangle]));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 200.0, 100.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block_at(layers, layer, version));
    pack_at(&records, block_id, props, version)
}

/// A `MultiBlend` record with an entry for each of `paths`, or a `NewBlend` record without them.
/// It has `steps` steps, the first and the last at the percentages in `range`.
pub(crate) fn blend(parent: u32, lists: [u32; 3], paths: Option<u16>, (steps, range): (u32, [f64; 2])) -> Vec<u8> {
    let mut w = Buf(Vec::new());
    if let Some(paths) = paths {
        w.u16(paths);
    }
    w.id(0);
    w.id(parent);
    w.zeros(8);
    for id in lists {
        w.id(id);
    }
    w.u32(steps);
    // No filler byte is zero, so a reader that takes a different size misreads the next record.
    let filler = |n| std::iter::repeat_n(0x5A, n);
    w.0.extend(filler(4));
    for percent in range {
        w.fixed(percent);
    }
    w.0.extend(filler(10));
    if let Some(paths) = paths {
        w.0.extend(filler(6 + 6 * usize::from(paths)));
    }
    w.0
}

/// Four squares in a group, 10 pt wide and together 20 by 20 pt, in a perspective envelope. The
/// left side of the envelope is 80 pt high and the right side 40 pt. A triangle is on top of it.
/// The triangle and the layer are stored after the envelope.
pub fn perspective_envelope(version: u8) -> Vec<u8> {
    let squares = [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0], [10.0, 10.0]]
        .map(|[x, y]| ("Path", path(0, 1, &[[x, y], [x + 10.0, y], [x + 10.0, y + 10.0], [x, y + 10.0]])));
    in_perspective(&squares, [[50.0, 10.0], [150.0, 30.0], [150.0, 70.0], [50.0, 90.0]], version)
}

/// `art`, whose record ids start at 3, as one group in a perspective envelope with `corners`, and
/// a triangle on top of it, on a page of 200 by 100 pt.
pub(crate) fn in_perspective(art: &[(&str, Vec<u8>)], corners: [[f64; 2]; 4], version: u8) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    let shown: Vec<u32> = art.iter().map(|(name, body)| push(&mut records, name, body.clone())).collect();
    let children = push(&mut records, "MList", list(&shown));
    let art = push(&mut records, "Group", group(children, 0));
    let envelope = push(&mut records, "PerspectiveEnvelope", perspective(0, art, &corners, [0, 1, 2, 3]));
    let triangle = push(&mut records, "Path", path(0, 1, &[[0.0, 0.0], [30.0, 0.0], [15.0, 40.0]]));
    let layer_list = push(&mut records, "MList", list(&[envelope, triangle]));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 200.0, 100.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block_at(layers, layer, version));
    pack_at(&records, block_id, props, version)
}

/// A `Path` record of a square of 20 by 20 pt with its lower left corner at 5, 5.
#[cfg(test)]
pub(crate) fn perspective_test_square() -> Vec<u8> {
    path(0, 1, &[[5.0, 5.0], [25.0, 5.0], [25.0, 25.0], [5.0, 25.0]])
}

/// A `PerspectiveEnvelope` record around the object `art`. Its outline has `nodes`, and `corners`
/// are the numbers of the four that the corners of the art go to.
pub(crate) fn perspective(parent: u32, art: u32, nodes: &[[f64; 2]], corners: [u32; 4]) -> Vec<u8> {
    let count = u16::try_from(nodes.len()).unwrap_or(0);
    let mut w = Buf(Vec::new());
    w.u16(count);
    w.id(0);
    w.id(parent);
    w.zeros(4);
    w.u32(0xffff);
    w.zeros(4);
    w.u16(1);
    w.u16(count);
    w.id(art);
    for corner in corners {
        w.u32(corner);
    }
    w.zeros(3);
    w.u16(count.saturating_add(1));
    for _ in nodes {
        w.fixed(1.0);
    }
    w.fixed(0.0);
    // No byte is zero, so a reader that takes a different size misreads the next record.
    w.u32(0x5A5A_5A5A);
    for [x, y] in nodes {
        node(&mut w, *x, *y);
    }
    w.0
}

/// A compound path that names itself.
pub fn cyclic_compound() -> Vec<u8> {
    let mut records: Vec<(String, Vec<u8>)> = Vec::new();
    records.push(("MName".into(), mname("pages")));
    records.push(("MName".into(), mname("Ink")));
    let corner = push(&mut records, "Path", path(0, 1, &[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]));
    // The compound path is the record after this list.
    let children = push(&mut records, "MList", list(&[corner, 5]));
    let compound = push(&mut records, "CompositePath", composite(0, children));
    let layer_list = push(&mut records, "MList", list(&[compound]));
    let layer = push(&mut records, "Layer", layer(layer_list, 2));
    let layers = push(&mut records, "MList", list(&[layer]));
    let page_id = push(&mut records, "VMpObj", page(0.0, 0.0, 100.0, 100.0));
    let pages = push(&mut records, "MList", list(&[page_id]));
    let props = push(&mut records, "PropLst", prop_list(1, pages));
    let block_id = push(&mut records, "Block", block(layers));
    pack(&records, block_id, props)
}

/// Named synthetic inputs for the reader fuzz target.
pub fn fuzz_seeds() -> Vec<(String, Vec<u8>)> {
    let mut seeds: Vec<_> = (8..=11).map(|v| (format!("demo-v{v}.fh"), demo_at(v))).collect();
    seeds.extend([
        ("hidden.fh".into(), hidden_layer()),
        ("macbinary.fh".into(), macbinary(b"Drawing", &demo_at(11))),
        ("content.fh".into(), content_fill()),
        ("empty-group.fh".into(), empty_group_and_content_fill()),
        ("nested.fh".into(), nested_groups(4)),
        ("shared-63.fh".into(), shared_groups(63)),
        ("many-paths.fh".into(), many_paths(32, 4)),
        ("compound-children.fh".into(), compound_children(32, 4)),
        ("text-on-path.fh".into(), text_on_path("Curved", 9)),
        ("one-line-box.fh".into(), one_line_box("One line", 9, 9)),
        ("shapes-in-text.fh".into(), shapes_in_text(9, false, ShapeDamage::None)),
        ("shape-with-its-text.fh".into(), shapes_in_text(9, true, ShapeDamage::HoldsText)),
        ("placed-image.fh".into(), placed_image(b"any image file", 9)),
        ("linked-image.fh".into(), linked_image("logo.tif", b"C:\\art\\logo.tif", 9)),
        ("near-ids.fh".into(), far_ids(0, 10)),
        ("far-ids.fh".into(), far_ids(65_300, 9)),
        ("blend-of-groups.fh".into(), blend_of_groups(9)),
        ("perspective-envelope.fh".into(), perspective_envelope(9)),
        ("cyclic-compound.fh".into(), cyclic_compound()),
        ("tile-fill.fh".into(), tile_fill(Tiling { scale: [0.5, 0.75], turn: 30.0, ..Tiling::default() }, 10)),
        ("contour-v10.fh".into(), contour_gradient(10)),
        ("arrow-lines.fh".into(), arrow_lines(5, &[[-0.25, 0.5], [1.0, 0.0], [-0.25, -0.5]], 9)),
    ]);
    seeds
}

fn demo_records(version: u8) -> Vec<(&'static str, Vec<u8>)> {
    // Record ids are the 1-based positions in this list.
    vec![
        ("MName", mname("fill")),                                           // 1
        ("MName", mname("stroke")),                                         // 2
        ("MName", mname("pages")),                                          // 3
        ("MName", mname("Ink")),                                            // 4
        ("Color6", color6_at(65535, 0, 0, version)),                        // 5 red
        ("Color6", color6_at(0, 0, 65535, version)),                        // 6 blue
        ("BasicFill", basic_fill(5)),                                       // 7
        ("LinePat", line_pat(8.0, 4.0)),                                    // 8
        ("BasicLine", basic_line(6, 8, 2.0)),                               // 9
        ("ElemPropLst", elem_at(&[(1, 7), (2, 9)], version)),               // 10
        ("Path", path(10, 3, &[[10.0, 10.0], [30.0, 20.0]])),               // 11
        ("Xform", xform_at(5.0, 6.0, version)),                             // 12
        ("MList", list(&[11])),                                             // 13
        ("Group", group(13, 12)),                                           // 14
        ("Rectangle", rectangle_at(10, [40.0, 10.0, 60.0, 30.0], version)), // 15
        ("MultiColorList", stops(5, 6)),                                    // 16
        ("TaperedFillX", gradient(5, 6, 0.0, 16)),                          // 17
        ("ElemPropLst", elem_at(&[(1, 17)], version)),                      // 18
        ("Oval", oval_at(18, [70.0, 10.0, 90.0, 30.0], version)),           // 19
        ("MList", list(&[14, 15, 19])),                                     // 20
        ("Layer", layer(20, 4)),                                            // 21
        ("MList", list(&[21])),                                             // 22
        ("VMpObj", page(0.0, 0.0, 200.0, 100.0)),                           // 23
        ("MList", list(&[23])),                                             // 24
        ("PropLst", prop_list(3, 24)),                                      // 25
        ("Block", block_at(22, 21, version)),                               // 26
    ]
}

/// The [`demo_at`] drawing whose oval has a contour gradient, red at the outline and blue at its
/// center. Versions below 11 store it as FreeHand 10 does, and version 11 as MX does.
pub fn contour_gradient(version: u8) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let (name, tail) = if version == 11 { ("NewContourFill", 14) } else { ("ContourFill", 2) };
    let mut fill = Buf(Vec::new());
    fill.id(5);
    fill.id(6);
    fill.fixed(0.25);
    fill.fixed(0.625);
    for word in [0, 1, 0, 0] {
        fill.u16(word);
    }
    fill.id(16);
    // No byte is zero, so a reader that takes a different size misreads the next record.
    fill.0.extend(std::iter::repeat_n(0x5A, tail));
    let mut records = demo_records(version);
    records[16] = (name, fill.0);
    pack_at(&records, 26, 25, version)
}

/// The [`demo_at`] drawing with a layer where the block should name the layer list.
pub fn without_layer_list(version: u8) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let mut records = demo_records(version);
    records[25] = ("Block", block_at(21, 21, version));
    pack_at(&records, 26, 25, version)
}

/// A FreeHand MX group with two gradients and a reflected symbol instance of the same art.
pub fn grouped_gradients([a, b, c, d]: [f64; 4], angle: f64) -> Vec<u8> {
    let mut transform = Buf(Vec::new());
    transform.u8(0x03);
    transform.u8(0x60);
    for v in [a, c, b, d, 80.0, 5.0] {
        transform.fixed(v);
    }
    transform.u8(0x04);
    transform.u8(0);
    let mut radial = Buf(Vec::new());
    radial.id(5);
    radial.id(6);
    radial.fixed(0.25);
    radial.fixed(0.625);
    radial.zeros(4);

    let mut records = demo_records(11);
    records[11] = ("Xform", transform.0);
    records[12] = ("MList", list(&[19, 15]));
    records[14] = ("Rectangle", rectangle_at(28, [10.0, 10.0, 50.0, 30.0], 11));
    records[16] = ("TaperedFillX", gradient(5, 6, angle, 16));
    records[18] = ("Rectangle", rectangle_at(18, [0.0, 0.0, 10.0, 10.0], 11));
    records[19] = ("MList", list(&[14, 30]));
    records.push(("RadialFill", radial.0)); // 27
    records.push(("ElemPropLst", elem_at(&[(1, 27)], 11))); // 28
    records.push(("SymbolClass", symbol_class(14))); // 29
    records.push(("SymbolInstance", symbol_instance(29, true))); // 30
    pack_at(&records, 26, 25, 11)
}

/// A shown layer and a hidden layer that still holds a path.
pub fn hidden_layer() -> Vec<u8> {
    let records: Vec<(&str, Vec<u8>)> = vec![
        ("MName", mname("pages")),                                     // 1
        ("MName", mname("Ink")),                                       // 2
        ("MName", mname("Guides")),                                    // 3
        ("Path", path(0, 1, &[[2.0, 2.0], [12.0, 2.0], [12.0, 8.0]])), // 4
        ("MList", list(&[4])),                                         // 5
        ("Layer", layer_vis(5, 3, 11)),                                // 6 hidden
        ("Path", path(0, 1, &[[0.0, 0.0], [6.0, 0.0], [6.0, 6.0]])),   // 7
        ("MList", list(&[7])),                                         // 8
        ("Layer", layer_vis(8, 2, 3)),                                 // 9 shown
        ("MList", list(&[6, 9])),                                      // 10
        ("VMpObj", page(0.0, 0.0, 40.0, 40.0)),                        // 11
        ("MList", list(&[11])),                                        // 12
        ("PropLst", prop_list(1, 12)),                                 // 13
        ("Block", block(10)),                                          // 14
    ];
    pack(&records, 14, 13)
}

/// A path whose `contents` paint is a group that holds another path.
pub fn content_fill() -> Vec<u8> {
    let records: Vec<(&str, Vec<u8>)> = vec![
        ("MName", mname("pages")),                                       // 1
        ("MName", mname("contents")),                                    // 2
        ("MName", mname("fill")),                                        // 3
        ("Color6", color6(0, 65535, 0)),                                 // 4
        ("BasicFill", basic_fill(4)),                                    // 5
        ("ElemPropLst", elem(&[(3, 5)])),                                // 6 style of the content path
        ("Path", path(6, 1, &[[2.0, 2.0], [8.0, 2.0], [8.0, 8.0]])),     // 7
        ("MList", list(&[7])),                                           // 8
        ("Group", group(8, 0)),                                          // 9 content drawing
        ("ElemPropLst", elem(&[(2, 9)])),                                // 10 contents → group
        ("Path", path(10, 1, &[[0.0, 0.0], [20.0, 0.0], [20.0, 16.0]])), // 11
        ("MList", list(&[11])),                                          // 12
        ("Layer", layer(12, 0)),                                         // 13
        ("MList", list(&[13])),                                          // 14
        ("VMpObj", page(0.0, 0.0, 40.0, 30.0)),                          // 15
        ("MList", list(&[15])),                                          // 16
        ("PropLst", prop_list(1, 16)),                                   // 17
        ("Block", block(14)),                                            // 18
    ];
    pack(&records, 18, 17)
}

/// The numbers of the tile fill in [`tile_fill`].
#[derive(Debug, Clone, Copy)]
pub struct Tiling {
    /// The transform: scale across and up, then the move across and up.
    pub matrix: [f64; 4],
    /// The two numbers whose meaning is not known.
    pub unknown: [u32; 2],
    pub scale: [f64; 2],
    pub offset: [f64; 2],
    /// Degrees counterclockwise.
    pub turn: f64,
}

impl Default for Tiling {
    fn default() -> Self {
        Self { matrix: [1.0, 1.0, 0.0, 0.0], unknown: [0; 2], scale: [1.0; 2], offset: [0.0; 2], turn: 0.0 }
    }
}

/// A 100 by 80 page covered by a rectangle with a tile fill, and a triangle stored after it. The
/// tile is 10 wide and 20 high: a red square with sides of 4 in the lower left corner of an
/// unpainted rectangle.
pub fn tile_fill(tiling: Tiling, version: u8) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let [across, up, x, y] = tiling.matrix;
    let mut matrix = Buf(Vec::new());
    if version <= 8 {
        matrix.zeros(2);
    } else {
        matrix.u8(0x03);
        matrix.u8(0x60);
    }
    for v in [across, 0.0, 0.0, up, x, y] {
        matrix.fixed(v);
    }
    if version <= 8 {
        matrix.zeros(26);
    } else {
        matrix.u8(0x04);
        matrix.u8(0);
    }
    let mut fill = Buf(Vec::new());
    fill.id(10);
    fill.id(9);
    for v in tiling.unknown {
        fill.u32(v);
    }
    for v in [tiling.scale[0], tiling.scale[1], tiling.offset[0], tiling.offset[1], tiling.turn] {
        fill.fixed(v);
    }
    let records: Vec<(&str, Vec<u8>)> = vec![
        ("MName", mname("fill")),                                          // 1
        ("MName", mname("pages")),                                         // 2
        ("Color6", color6_at(65535, 0, 0, version)),                       // 3
        ("BasicFill", basic_fill(3)),                                      // 4
        ("ElemPropLst", elem_at(&[(1, 4)], version)),                      // 5
        ("Rectangle", rectangle_at(5, [10.0, 20.0, 14.0, 24.0], version)), // 6
        ("Rectangle", rectangle_at(0, [10.0, 20.0, 20.0, 40.0], version)), // 7
        ("MList", list(&[6, 7])),                                          // 8
        ("Group", group(8, 0)),                                            // 9
        ("Xform", matrix.0),                                               // 10
        ("TileFill", fill.0),                                              // 11
        ("ElemPropLst", elem_at(&[(1, 11)], version)),                     // 12
        ("Rectangle", rectangle_at(12, [0.0, 0.0, 100.0, 80.0], version)), // 13
        ("Path", path(0, 1, &[[1.0, 2.0], [9.0, 2.0], [9.0, 8.0]])),       // 14
        ("MList", list(&[13, 14])),                                        // 15
        ("Layer", layer(15, 0)),                                           // 16
        ("MList", list(&[16])),                                            // 17
        ("VMpObj", page(0.0, 0.0, 100.0, 80.0)),                           // 18
        ("MList", list(&[18])),                                            // 19
        ("PropLst", prop_list(2, 19)),                                     // 20
        ("Block", block_at(17, 0, version)),                               // 21
    ];
    pack_at(&records, 21, 20, version)
}

/// An AGD container around `stream` (raw for version 8, zlib otherwise) followed by `after`.
pub fn envelope(version: u8, stream: &[u8], after: &[u8]) -> Vec<u8> {
    let version = version.clamp(8, 11);
    let payload = if version <= 8 {
        stream.to_vec()
    } else {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        if enc.write_all(stream).is_err() {
            return Vec::new();
        }
        match enc.finish() {
            Ok(bytes) => bytes,
            Err(_) => return Vec::new(),
        }
    };
    let data_len = u32::try_from(12 + payload.len()).unwrap_or(0);
    let digit = b'0'.saturating_add(version.saturating_sub(5));
    let mut file = Vec::new();
    file.extend_from_slice(&[b'A', b'G', b'D', digit]);
    file.extend(0u32.to_be_bytes());
    file.extend(data_len.to_be_bytes());
    file.extend_from_slice(&payload);
    file.extend_from_slice(after);
    file
}

/// A small file whose fields are chosen from `input`, then truncated. Counts stay inside the
/// bytes this builder allocates; the reader still has to survive the hostile values written
/// into the count, id and fixed-point slots.
pub fn fuzz_file(input: &[u8]) -> Vec<u8> {
    let b = |i: usize| input.get(i).copied().unwrap_or(0);
    let version = 8 + (b(0) % 4);
    let nest = u32::from(b(1) % 24).max(1);
    // `b(6) == 0` is the 63-level shared-record shape: group A_k names List[A_{k-1}, A_{k-1}].
    // Other shared files stay shallow so a mutated read at the default budget stays small.
    let shared_levels = if b(6) == 0 { 63 } else { u32::from(b(1) % 6).max(1) };
    // `b(7) == 0` is many modest paths (the combined geometry is the large part).
    // `b(8) == 0` is one compound path whose child list repeats one path thousands of times.
    // Other files of those shapes stay small so a mutated read at the default budget stays small.
    let many = if b(7) == 0 { 4_000 } else { u32::from(b(1) % 6).max(1) };
    let repeated = if b(8) == 0 { 4_000 } else { u32::from(b(1) % 6).max(1) };
    // In structured mode vary a real transform and paint before encoding the container.
    if b(2) % 5 == 0 {
        let mut records = demo_records(version);
        for (kind, bytes) in &mut records {
            match *kind {
                "Xform" => *bytes = xform_at(f64::from(b(3)), f64::from(b(4)), version),
                "Color6" => *bytes = color6_at(u16::from(b(5)) * 257, u16::from(b(6)) * 257, u16::from(b(7)) * 257, version),
                _ => {}
            }
        }
        return pack_at(&records, 26, 25, version);
    }
    let mut file = match b(2) % 5 {
        1 => nested_groups(nest),
        2 => shared_groups(shared_levels),
        3 => many_paths(many, 8),
        _ => compound_children(repeated, 8),
    };
    if file.is_empty() {
        return file;
    }
    let n = file.len();
    // Exercise damage to the packed container separately.
    for i in 0..16 {
        let at = usize::from(b(3 + i)).wrapping_mul(17).wrapping_add(i * 13) % n;
        if let Some(slot) = file.get_mut(at) {
            *slot = b(20 + i);
        }
    }
    // Also replace a four-byte window in the packed file.
    let patterns: [u32; 4] = [0x7fc0_0000, 0x7f80_0000, 0xff80_0000, 0x8000_0000];
    let which = patterns[usize::from(b(2) % 4)];
    let at = 12 + (usize::from(b(4)) % n.saturating_sub(16).max(1));
    if let Some(slot) = file.get_mut(at..at + 4) {
        slot.copy_from_slice(&which.to_be_bytes());
    }
    let keep = usize::from(b(5));
    let end = if keep == 0 { n } else { (keep.saturating_mul(n)) / 255 };
    file.truncate(end.max(1).min(n));
    file
}
