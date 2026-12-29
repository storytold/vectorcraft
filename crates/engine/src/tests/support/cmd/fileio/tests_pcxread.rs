/// A PCX file of `version`, `bits` per pixel in `planes` planes, `w` × `h` pixels from (`x0`, 0),
/// `line` bytes per plane line, `dpi` both ways, the header palette `colors` (up to 16 entries),
/// then the encoded image data `data`.
#[allow(clippy::too_many_arguments)]
fn pcx(version: u8, bits: u8, planes: u8, x0: u16, (w, h): (u16, u16), line: u16, dpi: u16, colors: &[[u8; 3]], data: &[u8]) -> Vec<u8> {
    let mut f = vec![0x0a, version, 1, bits];
    for v in [x0, 0, x0.wrapping_add(w).wrapping_sub(1), h.wrapping_sub(1), dpi, dpi] {
        f.extend(v.to_le_bytes());
    }
    let mut palette = [0; 48];
    for (i, c) in colors.iter().take(16).enumerate() {
        palette[i * 3..i * 3 + 3].copy_from_slice(c);
    }
    f.extend(palette);
    f.extend([0, planes]);
    f.extend(line.to_le_bytes());
    f.extend(1u16.to_le_bytes());
    f.resize(128, 0);
    f.extend(data);
    f
}

/// `raw` run-length encoded as the manual describes: runs of up to 63 bytes, and single bytes with
/// their top two bits set written as runs of one.
fn rle(raw: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    let mut i = 0;
    while i < raw.len() {
        let n = raw[i..].iter().take(63).take_while(|b| **b == raw[i]).count();
        if n > 1 || raw[i] >= 0xc0 {
            out.extend([0xc0 | n as u8, raw[i]]);
        } else {
            out.push(raw[i]);
        }
        i += n;
    }
    out
}

/// The 16 colors of a header palette: entry `i` is (16 i, 255 − 16 i, i).
fn header_colors() -> Vec<[u8; 3]> {
    (0..16u8).map(|i| [i * 16, 255 - i * 16, i]).collect()
}
