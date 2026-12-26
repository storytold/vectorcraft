const COLORS: [[u8; 4]; 4] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4]];

fn pixels(bytes: &[u8]) -> Vec<[u8; 4]> {
    let raster = load::raster_image(bytes).unwrap();
    craft_image_codecs::decode(&raster.blob.bytes)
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

/// The checker with `icc` as its color space.
fn with_profile(icc: &[u8]) -> Vec<u8> {
    with_color_box(&[&[2, 0, 0][..], icc].concat(), &[])
}

/// The checker with `colr` as the data of its color specification box, and the boxes `extra` at the
/// end of its header.
fn with_color_box(colr: &[u8], extra: &[Vec<u8>]) -> Vec<u8> {
    let header = super::jp2read::boxes(JP2).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)).unwrap();
    let mut children = super::jp2read::boxes(header)
        .map(|(ty, data)| if ty == b"colr" { boxed(b"colr", colr) } else { boxed(ty.try_into().unwrap(), data) })
        .collect::<Vec<_>>();
    children.extend_from_slice(extra);
    super::jp2read::boxes(JP2)
        .map(|(ty, data)| if ty == b"jp2h" { boxed(b"jp2h", &children.concat()) } else { boxed(ty.try_into().unwrap(), data) })
        .collect::<Vec<_>>()
        .concat()
}

/// sRGB with its red and green primaries exchanged.
fn exchanged_srgb() -> Vec<u8> {
    let mut icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).unwrap().to_vec();
    let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    for entry in icc[132..132 + tags * 12].as_chunks_mut::<12>().0 {
        match &entry[..4] {
            b"rXYZ" => entry[0] = b'g',
            b"gXYZ" => entry[0] = b'r',
            _ => {}
        }
    }
    icc
}
