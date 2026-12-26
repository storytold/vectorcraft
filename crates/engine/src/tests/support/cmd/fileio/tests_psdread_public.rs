/// A synthetic layered TIFF whose merged RGB image is the supplied composite and whose
/// Photoshop layer data is built independently from the layer pixels.
fn layered_tiff(layer: &[u8], composite: &[u8]) -> Vec<u8> {
    layered_tiff_with_resources(layer, composite, None)
}

fn layered_tiff_with_resources(layer: &[u8], composite: &[u8], resources: Option<&[u8]>) -> Vec<u8> {
    use craft_psd::{LayerSpec, PixelData, PsdBuilder};

    assert!(layer.len().is_multiple_of(4));
    let layer_width = (layer.len() / 4) as u32;
    let width = layer_width + 1;
    assert_eq!(composite.len(), width as usize * 4);
    let mut psd = PsdBuilder::new(width, 1);
    psd.push_layer(LayerSpec::new("Synthetic layer", 1, 0, layer_width, 1, PixelData::Rgba8(layer.to_vec())));
    psd.composite(PixelData::Rgba8(composite.to_vec()));
    let mut psd = psd.build().unwrap();
    let source = craft_psd::tiff::ImageSourceData::take_from_psd(&mut psd);
    let (source, warnings) = source.into_bytes(craft_psd::tiff::ByteOrder::Little).unwrap();
    assert!(warnings.is_empty());

    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut encoder = tiff::encoder::TiffEncoder::new(&mut cursor).unwrap();
        let mut image = encoder.new_image::<tiff::encoder::colortype::RGB8>(width, 1).unwrap();
        image.encoder().write_tag(tiff::tags::Tag::Unknown(37724), source.as_slice()).unwrap();
        if let Some(resources) = resources {
            image.encoder().write_tag(tiff::tags::Tag::Unknown(34377), resources).unwrap();
        }
        let rgb: Vec<_> = composite.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, _]| [r, g, b]).collect();
        image.write_data(&rgb).unwrap();
    }
    cursor.into_inner()
}

// These resource blocks are synthetic, with byte order encoded independently of the TIFF writer.
fn tiff_resource(little: bool, id: u16, name: &[u8], data: &[u8]) -> Vec<u8> {
    let mut bytes = if little { b"MIB8".to_vec() } else { b"8BIM".to_vec() };
    bytes.extend(if little { id.to_le_bytes() } else { id.to_be_bytes() });
    bytes.push(name.len() as u8);
    bytes.extend(name);
    bytes.resize(bytes.len() + (name.len() + 1) % 2, 0);
    let size = data.len() as u32;
    bytes.extend(if little { size.to_le_bytes() } else { size.to_be_bytes() });
    bytes.extend(data);
    bytes.resize(bytes.len() + data.len() % 2, 0);
    bytes
}

/// A layer and mask section with a layer info of just the layer `count` (none for 0), an empty
/// global layer mask info and tagged `blocks`: each one's signature, key and data. In a PSB,
/// `Patt` and `MTrn` use 4-byte lengths. The other test blocks use 8-byte lengths.
fn tagged_layers(count: i16, blocks: &[(&[u8; 4], &[u8; 4], &[u8])], psb: bool) -> Vec<u8> {
    let length = |n: usize, long: bool| if long { (n as u64).to_be_bytes().to_vec() } else { (n as u32).to_be_bytes().to_vec() };
    let mut s = if count == 0 { length(0, psb) } else { layer_count(count, psb) };
    s.extend([0; 4]);
    for (signature, key, data) in blocks {
        s.extend(*signature);
        s.extend(*key);
        s.extend(length(data.len(), psb && !matches!(*key, b"Patt" | b"MTrn")));
        s.extend(*data);
        s.resize(s.len() + data.len().next_multiple_of(4) - data.len(), 0);
    }
    s
}
