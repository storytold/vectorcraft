fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": {"c": 0, "m": 100, "y": 100, "k": 0}, "spot": true})).unwrap();
    s
}

fn png(img: image::DynamicImage) -> ImageBlob {
    let mut out = Vec::new();
    {
        let __dyn: image::DynamicImage = img;
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    ImageBlob::png(out)
}

/// A gray 2 × 1 image (black, white), with an alpha channel when `alpha`.
fn gray(alpha: bool) -> ImageBlob {
    if alpha {
        png(image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(2, 1, vec![0, 255, 255, 128]).unwrap()))
    } else {
        png(image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap()))
    }
}

/// A selected embedded 2 × 1 image of `blob`.
fn image(s: &mut Session, key: &str, blob: ImageBlob) -> NodeId {
    let key = key.to_string();
    s.edit("Place", |d, sel| {
        d.images.insert(key.clone(), blob);
        let id = d.alloc_id();
        let im = vectorcraft_doc::ImageObject {
            key,
            width: 2,
            height: 1,
            xf: Default::default(),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
        sel.set([id]);
        Ok(id)
    })
    .unwrap()
}

fn colorize(s: &Session, id: NodeId) -> Option<Paint> {
    s.doc().unwrap().doc.node(id).unwrap().extras().colorize.as_deref().cloned()
}

/// The colorized images of `flat`: each one's id, whether its color overprints and whether it is
/// opaque.
fn colorized_images(flat: &vectorcraft_doc::Document) -> Vec<(NodeId, bool, bool)> {
    let mut found = vec![];
    flat.walk(|n| {
        if matches!(n.kind, NodeKind::Image(_)) && n.extras().colorize.is_some() {
            found.push((n.id, n.colorize_overprints(), n.colorize_opaque()));
        }
    });
    found
}

/// A selected grayscale image colorized with the Ink swatch, overprinting.
fn overprinting_image(s: &mut Session) -> NodeId {
    let id = image(s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    id
}
