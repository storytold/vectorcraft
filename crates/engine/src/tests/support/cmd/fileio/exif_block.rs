/// A little-endian EXIF block (a TIFF header and directory, as a PNG `eXIf` chunk or a WebP
/// `EXIF` chunk holds it) with an Orientation of `orientation` and an XResolution and YResolution
/// of `x` and `y` pixels per inch.
pub(super) fn exif_block(orientation: u16, (x, y): (u32, u32)) -> Vec<u8> {
    let entry = |tag: u16, kind: u16, value: u32| [&tag.to_le_bytes()[..], &kind.to_le_bytes(), &1u32.to_le_bytes(), &value.to_le_bytes()].concat();
    // Orientation, XResolution, YResolution, ResolutionUnit inches; the two rationals follow.
    [
        b"II".as_slice(),
        &[0x2a, 0, 8, 0, 0, 0],
        &4u16.to_le_bytes(),
        &entry(0x0112, 3, u32::from(orientation)),
        &entry(0x011a, 5, 62),
        &entry(0x011b, 5, 70),
        &entry(0x0128, 3, 2),
        &[0, 0, 0, 0],
        &[x.to_le_bytes(), 1u32.to_le_bytes(), y.to_le_bytes(), 1u32.to_le_bytes()].concat(),
    ]
    .concat()
}
