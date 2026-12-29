/// A surface of one `pixel` (hex of its bytes) everywhere, in `sample` (U8 or U16).
fn surface(sample: &str, mode: &str, alpha: bool, pixel: &str) -> String {
    format!(r#"{{"format":{{"mode":"{mode}","sample":"{sample}","alpha":{alpha}}},"default":"{pixel}","tiles":[]}}"#)
}

/// An 8-bit RGBA surface of one pixel everywhere.
fn rgba8(p: [u8; 4]) -> String {
    surface("U8", "Rgb", true, &p.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// Effects that are on, with none in the list.
const NO_EFFECTS: &str = r#"{"enabled":true,"items":[],"psd_raw":null}"#;

/// A layer: `visible`, `blend`, `opacity`, `content`, its `mask` and `effects` (JSON), and `extra`
/// members (each `,"key":value`).
fn layer_with(visible: bool, blend: &str, opacity: f32, content: &str, mask: &str, effects: &str, extra: &str) -> String {
    format!(
        r#"{{"id":1,"name":"L","visible":{visible},"locks":{{}},"blend":"{blend}","opacity":{opacity},"fill_opacity":1.0,"clipped":false,
            "mask":{mask},"effects":{effects},"label":"None","content":{content},"psd_blocks":[],"psd_id":null,"fill_cache":null{extra}}}"#
    )
}

/// [`layer_with`] without a mask or effects.
fn layer(visible: bool, blend: &str, opacity: f32, content: &str, extra: &str) -> String {
    layer_with(visible, blend, opacity, content, "null", NO_EFFECTS, extra)
}

fn raster(surface: &str) -> String {
    format!(r#"{{"kind":"raster","surface":{surface}}}"#)
}

/// A visible Normal raster layer of `pixel` at `opacity`.
fn plain(pixel: [u8; 4], opacity: f32) -> String {
    layer(true, "Normal", opacity, &raster(&rgba8(pixel)), "")
}

/// A `w` × `h` PNG of `pixel`.
fn png(w: u32, h: u32, pixel: [u8; 4]) -> Vec<u8> {
    let mut out = vec![];
    image::RgbaImage::from_pixel(w, h, image::Rgba(pixel)).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

/// What a test bundle holds besides its layers.
struct Bundle<'a> {
    size: (u32, u32),
    dpi: f32,
    mode: &'a str,
    depth: &'a str,
    /// The document's `icc_profile` member (JSON).
    icc: &'a str,
    version: u32,
    layers: Vec<String>,
    /// The full-size composite's entry, when the manifest names it (`None` bytes: not in the archive).
    full: Option<Option<Vec<u8>>>,
    /// The preview's entry, likewise.
    preview: Option<Option<Vec<u8>>>,
}

impl Bundle<'_> {
    fn new(layers: Vec<String>) -> Self {
        let preview = Some(Some(png(30, 20, [9, 9, 9, 255])));
        Bundle { size: (300, 200), dpi: 150.0, mode: "Rgb", depth: "U8", icc: "null", version: 1, layers, full: None, preview }
    }

    fn bytes(&self) -> Vec<u8> {
        let (w, h) = self.size;
        let named = |m: &Option<Option<Vec<u8>>>, path: &str| if m.is_some() { format!(r#""{path}""#) } else { "null".into() };
        let mut manifest = format!(
            r#"{{"format_version":{},"generator":"test 0.1.0",
                "document":{{"id":1,"name":"Untitled","size":{{"width":{w},"height":{h}}},"resolution_dpi":{},"mode":"{}","depth":"{}",
                  "icc_profile":{},"layers":[{}],"channels":[],"guides":{{}},"selection":null,"metadata":{{}},"global_light":{{}}}},
                "thumbnail":null,"composite":{}"#,
            self.version,
            self.dpi,
            self.mode,
            self.depth,
            self.icc,
            self.layers.join(","),
            named(&self.preview, "composite/preview.png"),
        );
        if self.full.is_some() {
            manifest.push_str(r#","full_composite":"composite/full.png""#);
        }
        manifest.push('}');
        let mut files: Vec<(&str, Vec<u8>)> = vec![("manifest.json", manifest.into_bytes())];
        if let Some(Some(b)) = &self.preview {
            files.push(("composite/preview.png", b.clone()));
        }
        if let Some(Some(b)) = &self.full {
            files.push(("composite/full.png", b.clone()));
        }
        super::zip::store(&files).unwrap()
    }
}
