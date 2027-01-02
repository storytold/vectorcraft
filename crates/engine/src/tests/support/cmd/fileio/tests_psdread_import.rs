/// An RGB profile of sRGB's curves with its red and green primaries swapped: the numbers (200, 40,
/// 90) are the sRGB color (40, 200, 90).
pub(super) fn swapped_rgb_profile() -> Vec<u8> {
    let mut icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).unwrap().to_vec();
    let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    let mut swapped = 0;
    for tag in icc[132..132 + tags * 12].as_chunks_mut::<12>().0 {
        let to: &[u8; 4] = match &tag[..4] {
            b"rXYZ" => b"gXYZ",
            b"gXYZ" => b"rXYZ",
            _ => continue,
        };
        tag[..4].copy_from_slice(to);
        swapped += 1;
    }
    assert_eq!(swapped, 2);
    icc
}

/// An 8-bit ICC lookup table from `inputs` to `outputs` channels with two grid points each, `clut`
/// the output of every corner, the last input channel varying fastest.
fn lookup_table(inputs: u8, outputs: u8, clut: Vec<u8>) -> Vec<u8> {
    let mut lut = [b"mft1\0\0\0\0".as_slice(), &[inputs, outputs, 2, 0]].concat();
    for v in [1u32, 0, 0, 0, 1, 0, 0, 0, 1] {
        lut.extend((v << 16).to_be_bytes());
    }
    let ramp: Vec<u8> = (0..=255).collect();
    lut.extend(ramp.repeat(usize::from(inputs)));
    assert_eq!(clut.len(), (1 << inputs) * usize::from(outputs));
    lut.extend(clut);
    lut.extend(ramp.repeat(usize::from(outputs)));
    lut.resize(lut.len().next_multiple_of(4), 0);
    lut
}

/// A profile whose header names `spaces` (class, color space, connection space) and whose
/// `tables`, each under its two tags, stand before a D50 white point.
fn table_profile(spaces: &[u8; 12], tables: &[([&[u8; 4]; 2], Vec<u8>)]) -> Vec<u8> {
    let d50 = [0x0000_F6D6u32, 0x0001_0000, 0x0000_D32D].map(u32::to_be_bytes).concat();
    let mut icc = vec![0; 128];
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..24].copy_from_slice(spaces);
    icc[36..40].copy_from_slice(b"acsp");
    icc[68..80].copy_from_slice(&d50);
    let tags = tables.len() * 2 + 1;
    icc.extend((tags as u32).to_be_bytes());
    let mut at = 132 + tags * 12;
    let mut data = vec![];
    let mut tag = |sig: &[u8; 4], at: usize, len: usize| {
        icc.extend(sig);
        icc.extend((at as u32).to_be_bytes());
        icc.extend((len as u32).to_be_bytes());
    };
    for (sigs, table) in tables {
        for sig in sigs {
            tag(sig, at, table.len());
        }
        at += table.len();
        data.extend_from_slice(table);
    }
    tag(b"wtpt", at, 20);
    icc.extend([data, b"XYZ \0\0\0\0".to_vec(), d50].concat());
    let len = icc.len() as u32;
    icc[..4].copy_from_slice(&len.to_be_bytes());
    icc
}

/// A CMYK profile of 8-bit lookup tables whose lightness is 100 × (1 − K), neutral, whatever the
/// other inks are; from Lab, it prints 1 − L / 100 of black ink alone.
pub(super) fn black_ink_only_profile() -> Vec<u8> {
    // L, a and b of no black ink, then of all of it.
    let to_lab = lookup_table(4, 3, [255, 128, 128, 0, 128, 128].repeat(8));
    // C, M, Y and K of L 0 (each a and b), then of L 100.
    let to_inks = lookup_table(3, 4, [[0, 0, 0, 255].repeat(4), vec![0; 16]].concat());
    table_profile(b"prtrCMYKLab ", &[([b"A2B0", b"A2B1"], to_lab), ([b"B2A0", b"B2A1"], to_inks)])
}

/// A well-formed CMYK profile at the color engine's 10 MiB size limit.
pub(super) fn large_ink_profile() -> Vec<u8> {
    let len = 10 << 20;
    let mut icc = black_ink_only_profile();
    icc.resize(len, 0);
    icc[..4].copy_from_slice(&(len as u32).to_be_bytes());
    icc
}

/// [`black_ink_only_profile`] with its second tag, `A2B1`, named `A2B0` like the first one.
fn repeated_tag_ink_profile() -> Vec<u8> {
    let mut icc = black_ink_only_profile();
    assert_eq!((&icc[132..136], &icc[144..148]), (b"A2B0".as_slice(), b"A2B1".as_slice()));
    icc[144..148].copy_from_slice(b"A2B0");
    icc
}

/// [`black_ink_only_profile`] without its table from Lab, so nothing converts into it.
pub(super) fn one_way_ink_profile() -> Vec<u8> {
    let to_lab = lookup_table(4, 3, [255, 128, 128, 0, 128, 128].repeat(8));
    table_profile(b"prtrCMYKLab ", &[([b"A2B0", b"A2B1"], to_lab)])
}

/// [`black_ink_only_profile`] without its table to Lab, so its inks have no colors.
pub(super) fn colorless_ink_profile() -> Vec<u8> {
    let to_inks = lookup_table(3, 4, [[0, 0, 0, 255].repeat(4), vec![0; 16]].concat());
    table_profile(b"prtrCMYKLab ", &[([b"B2A0", b"B2A1"], to_inks)])
}

/// A scanner's RGB profile whose lightness is 100 × red, neutral, whatever green and blue are. It
/// has no table from Lab, so nothing converts into it.
pub(crate) fn one_way_rgb_profile() -> Vec<u8> {
    let to_lab = lookup_table(3, 3, [[0, 128, 128].repeat(4), [255, 128, 128].repeat(4)].concat());
    table_profile(b"scnrRGB Lab ", &[([b"A2B0", b"A2B1"], to_lab)])
}

/// `icc` with the tag of its colorimetric table renamed, which leaves it the perceptual one.
pub(crate) fn perceptual_only(mut icc: Vec<u8>) -> Vec<u8> {
    let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    let tag = (0..tags).map(|i| 132 + i * 12).find(|at| icc[*at..].starts_with(b"A2B1")).unwrap();
    icc[tag..tag + 4].copy_from_slice(b"none");
    icc
}

/// A gray profile whose light for a gray number is `curve`: the gamma in 256ths when it holds one
/// value, else samples (0 to 65535) at even steps from black to white.
pub(super) fn gray_profile(curve: &[u16]) -> Vec<u8> {
    let mut icc = table_profile(b"mntrGRAYXYZ ", &[]);
    let mut trc = [b"curv\0\0\0\0".as_slice(), &(curve.len() as u32).to_be_bytes()].concat();
    trc.extend(curve.iter().flat_map(|v| v.to_be_bytes()));
    trc.resize(trc.len().next_multiple_of(4), 0);
    // A second tag before the data, which moves the white point 12 bytes on.
    let (at, len) = (icc.len() as u32 + 12, trc.len() as u32);
    icc[128..132].copy_from_slice(&2u32.to_be_bytes());
    let white = u32::from_be_bytes(icc[136..140].try_into().unwrap()) + 12;
    icc[136..140].copy_from_slice(&white.to_be_bytes());
    icc.splice(144..144, [b"kTRC".as_slice(), &at.to_be_bytes(), &len.to_be_bytes()].concat());
    icc.extend(trc);
    let len = icc.len() as u32;
    icc[..4].copy_from_slice(&len.to_be_bytes());
    icc
}

/// The image resource that embeds `icc`.
pub(super) fn icc_resource(icc: &[u8]) -> Vec<u8> {
    resource(1039, b"", icc)
}

/// The ICC profile and the pixels of the PNG `blob` holds.
pub(super) fn tagged_png(blob: &ImageBlob) -> (Option<Vec<u8>>, image::RgbaImage) {
    use image::ImageDecoder as _;
    assert_eq!(blob.mime, "image/png");
    let mut d = image::codecs::png::PngDecoder::new(std::io::Cursor::new(blob.bytes.as_slice())).unwrap();
    let icc = d.icc_profile().unwrap();
    (icc, image::DynamicImage::from_decoder(d).unwrap().to_rgba8())
}

/// Whether each channel of `a` is within `by` of the same channel of `b`.
pub(super) fn near(a: [u8; 4], b: [u8; 4], by: u8) -> bool {
    a[0].abs_diff(b[0]) <= by && a[1].abs_diff(b[1]) <= by && a[2].abs_diff(b[2]) <= by && a[3].abs_diff(b[3]) <= by
}
