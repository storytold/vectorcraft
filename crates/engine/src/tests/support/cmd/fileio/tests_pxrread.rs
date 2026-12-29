/// The header fields a test sets: the picture's (width, height), the tile's (width, height), the
/// channel bits (R 8, G 4, B 2, A 1), the storage mode, the blocking factor and the alpha mode.
#[derive(Clone, Copy)]
struct Head {
    size: (u16, u16),
    tile: (u16, u16),
    format: u16,
    storage: u16,
    block: u16,
    alpha: u16,
}

/// A one-tile picture of `w` × `h` pixels.
fn head(w: u16, h: u16, format: u16, storage: u16) -> Head {
    Head { size: (w, h), tile: (w, h), format, storage, block: 0, alpha: 1 }
}

/// A Pixar picture file of `version` with header `h`, whose tiles' data `tiles` (`None` for a
/// null tile) follow one another from byte `start` (at least the end of the tile pointer table).
fn pxr(version: u16, h: Head, start: usize, tiles: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut f = vec![0x80, 0xe8, 0, 0];
    f.extend(version.to_le_bytes());
    f.extend(b"a test picture");
    f.resize(416, 0);
    for v in [h.size.1, h.size.0, h.tile.1, h.tile.0, h.format, h.storage, h.block, h.alpha, 7, 9] {
        f.extend(v.to_le_bytes());
    }
    f.resize(512, 0);
    let mut at = start;
    let mut data: Vec<u8> = vec![];
    for tile in tiles {
        match tile {
            Some(bytes) => {
                f.extend((at as u32).to_le_bytes());
                f.extend((bytes.len() as i32).to_le_bytes());
                data.extend(bytes);
                at += bytes.len();
            }
            None => f.extend([0; 8]),
        }
    }
    assert!(f.len() <= start, "the tile data starts inside the table");
    f.resize(start, 0);
    f.extend(data);
    f
}

/// A one-tile picture whose tile data follows the table.
fn one(h: Head, data: &[u8]) -> Vec<u8> {
    pxr(0, h, 520, &[Some(data.to_vec())])
}

/// A packet header: `kind` in the top four bits, `count` less one in the low twelve.
fn packet(kind: u16, count: u16) -> [u8; 2] {
    ((kind << 12) | (count - 1)).to_le_bytes()
}

/// The pixels `raster_image` stores for `f`, row by row.
fn pixels(f: &[u8]) -> Vec<[u8; 4]> {
    let img = raster_image(f).unwrap();
    craft_image_codecs::decode(&img.blob.bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8()
        .pixels()
        .map(|p| p.0)
        .collect()
}

const RGBA: u16 = 15;
const RGB: u16 = 14;
const R: u16 = 8;
