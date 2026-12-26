const QUADRANTS: &[u8] = include_bytes!("../../../../../tests/fixtures/heif/quadrants.heic");

const ALPHA: &[u8] = include_bytes!("../../../../../tests/fixtures/heif/quadrants-alpha.heic");

const TEN_BIT: &[u8] = include_bytes!("../../../../../tests/fixtures/heif/quadrants-10bit.heic");

const GRID: &[u8] = include_bytes!("../../../../../tests/fixtures/heif/quadrants-grid.heic");

const GRID16: &[u8] = include_bytes!("../../../../../tests/fixtures/heif/quadrants-grid16.heic");

const ROTATED: &[u8] = include_bytes!("../../../../../tests/fixtures/heif/wide-rotated.heic");

const ROTATED_300X150: &[u8] = include_bytes!("../../../../../tests/fixtures/heif/wide-rotated-300x150.heic");

const TONES: &[u8] = include_bytes!("../../../../../tests/fixtures/heif/tones.heic");

const TONES_P3_NCLX: &[u8] = include_bytes!("../../../../../tests/fixtures/heif/tones-p3-nclx.heic");

const TONES_P3_ICC: &[u8] = include_bytes!("../../../../../tests/fixtures/heif/tones-p3-icc.heic");

const TONES_P3_ICC_ONLY: &[u8] = include_bytes!("../../../../../tests/fixtures/heif/tones-p3-icc-only.heic");

/// Red, green, blue and white: the top-left, top-right, bottom-left and bottom-right quadrants.
#[cfg(feature = "heif")]
const COLORS: [[u8; 4]; 4] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4]];

/// The centers of the four quadrants of a square image `side` pixels wide.
#[cfg(feature = "heif")]
fn centers(side: u32) -> [(u32, u32); 4] {
    let (a, b) = (side / 4, side * 3 / 4);
    [(a, a), (b, a), (a, b), (b, b)]
}

/// The numbers of the image `bytes` is stored as, without its profile.
#[cfg(feature = "heif")]
fn decoded(bytes: &[u8]) -> image::RgbaImage {
    let raster = load::raster_image(bytes).unwrap();
    image::load_from_memory(&raster.blob.bytes).unwrap().to_rgba8()
}

#[cfg(feature = "heif")]
fn close(got: [u8; 4], want: [u8; 4], tolerance: u8) -> bool {
    got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= tolerance)
}

#[cfg(feature = "heif")]
fn assert_quadrants(img: &image::RgbaImage, side: u32, what: &str) {
    assert_eq!(img.dimensions(), (side, side), "{what}");
    for ((x, y), want) in centers(side).into_iter().zip(COLORS) {
        let got = img.get_pixel(x, y).0;
        assert!(close(got, want, 8), "{what} at ({x}, {y}): {got:?} != {want:?}");
    }
}
