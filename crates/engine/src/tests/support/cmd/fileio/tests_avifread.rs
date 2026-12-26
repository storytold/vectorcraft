const QUADRANTS: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/quadrants.avif");

const ROTATED: &[u8] = include_bytes!("../../../../../tests/fixtures/avif/wide-rotated.avif");

/// Red, green, blue and white: the top-left, top-right, bottom-left and bottom-right quadrants.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
const COLORS: [[u8; 4]; 4] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4]];

/// The centers of the four quadrants of a square image `side` pixels wide.
#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn centers(side: u32) -> [(u32, u32); 4] {
    let (a, b) = (side / 4, side * 3 / 4);
    [(a, a), (b, a), (a, b), (b, b)]
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn close(got: [u8; 4], want: [u8; 4], tolerance: u8) -> bool {
    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= tolerance)
}

#[cfg(all(feature = "avif", not(target_arch = "wasm32")))]
fn assert_quadrants(img: &image::RgbaImage, side: u32, tolerance: u8, what: &str) {
    assert_eq!(img.dimensions(), (side, side), "{what}");
    for ((x, y), want) in centers(side).into_iter().zip(COLORS) {
        let got = img.get_pixel(x, y).0;
        assert!(close(got, want, tolerance), "{what} at ({x}, {y}): {got:?} != {want:?}");
    }
}
