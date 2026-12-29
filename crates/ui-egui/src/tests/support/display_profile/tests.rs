/// Display P3's ICC file as a display profile.
pub(crate) fn p3() -> Vec<u8> {
    let mut b = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::DISPLAY_P3).unwrap().to_vec();
    b[12..16].copy_from_slice(b"mntr");
    b
}
