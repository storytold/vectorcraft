//! A saved default palette and only the resources its paints need.
//!
//! The ordered panel records remain authoritative. Clipboard resource placement may rename
//! patterns, images and other definitions, but must not merge or number the panel's swatches.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::json;
use vectorcraft_brush::Brush;
use vectorcraft_color::cms::{self, ColorSettings};
use vectorcraft_color::{Color, Gradient, GradientPaint, Paint, Swatch, SwatchGroup};
use vectorcraft_doc::{Appearance, CompositeFont, Document, LayerColor, Node, NodeId, NodeKind};
use vectorcraft_geom::{Rect, shapes};
use vectorcraft_text::FontDb;

use super::clipboard::Clipboard;
use super::clipboard::resources::SwatchChoices;
use super::compositefonts::{check_composites, each_family, family_names, plan_import};
use super::{EngineError, Result, Session};
use crate::SavedSwatchDefaults;

/// file.new calls apply before add_document activates its assigned profiles. Resource and brush
/// helpers use cms::active too, so bind the whole local operation and restore its caller's context.
/// use_document_profiles changes ACTIVE only; it leaves the working settings untouched.
struct ProfileScope {
    previous: ColorSettings,
}

impl ProfileScope {
    fn enter(d: &Document) -> Self {
        let previous = cms::active_settings();
        let (rgb, cmyk) = super::colormgmt::doc_profiles(d);
        cms::use_document_profiles(rgb.as_deref(), cmyk.as_deref());
        Self { previous }
    }
}

impl Drop for ProfileScope {
    fn drop(&mut self) {
        cms::use_document_profiles(Some(&self.previous.rgb), Some(&self.previous.cmyk));
    }
}

/// Private capture sessions can register imported aliases; restore the complete caller preimage.
struct FontScope {
    previous: Vec<CompositeFont>,
}

impl FontScope {
    fn enter() -> Self {
        let db = FontDb::global();
        let previous = db.composite_font_names().into_iter().filter_map(|name| db.composite_font(&name).map(|font| (*font).clone())).collect();
        Self { previous }
    }
}

impl Drop for FontScope {
    fn drop(&mut self) {
        let db = FontDb::global();
        for name in db.composite_font_names() {
            if CompositeFont::named(&self.previous, &name).is_none() {
                let _ = db.remove_composite_font(&name);
            }
        }
        for font in &self.previous {
            let _ = db.set_composite_font(font);
        }
    }
}

#[derive(Clone)]
struct Palette {
    swatches: Vec<Swatch>,
    groups: Vec<SwatchGroup>,
}

impl Palette {
    fn of(d: &Document) -> Self {
        Self { swatches: d.swatches.to_vec(), groups: d.swatch_groups.to_vec() }
    }

    fn iter(&self) -> impl Iterator<Item = &Swatch> {
        self.swatches.iter().chain(self.groups.iter().flat_map(|g| g.swatches.iter()))
    }

    fn install(&self, d: &mut Document) {
        d.swatches = self.swatches.clone().into();
        d.swatch_groups = self.groups.clone().into();
    }

    /// One independent seed per Paint also covers swatch-definition edges when the resource
    /// import deliberately leaves Clipboard.swatches empty.
    fn carriers(&self) -> Vec<Node> {
        self.iter()
            .map(|w| Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), Appearance::basic(w.paint.clone(), Paint::None, 0.0)))
            .collect()
    }

    fn rename_patterns(&mut self, renamed: &[serde_json::Value]) {
        let names: BTreeMap<&str, &str> =
            renamed.iter().filter(|r| r["kind"] == "pattern").filter_map(|r| Some((r["from"].as_str()?, r["to"].as_str()?))).collect();
        for w in self.swatches.iter_mut().chain(self.groups.iter_mut().flat_map(|g| g.swatches.iter_mut())) {
            if let Paint::Pattern { pattern, .. } = &mut w.paint
                && let Some(to) = names.get(pattern.as_str())
            {
                *pattern = (*to).to_string();
            }
        }
    }
}

fn failure(message: impl Into<String>) -> EngineError {
    EngineError::Other(message.into())
}

/// Build a minimal native capsule directly: importing here would resolve swatch colors/names
/// instead of preserving the original panel records.
fn capsule(source: &Document, palette: &Palette) -> Result<Document> {
    let copy = Clipboard::gather(source, palette.carriers());
    let mut d = Document::new_with_mode(1.0, 1.0, source.color_mode);
    // Keep the empty native layer/sentinel style; no source canvas art is copied.
    d.graphic_styles.retain(|style| style.id == 0);
    d.spot_use_lab = source.spot_use_lab;
    // The private Session activates its document. Keep the source's assigned context there;
    // apply imports only palette/resources and never assigns these profiles to the target.
    d.color_profiles = source.color_profiles.clone();
    d.images = copy.images;
    d.symbols = copy.symbols;
    d.patterns = copy.patterns;
    d.graphic_styles.extend(copy.graphic_styles);
    d.char_styles = copy.char_styles.into();
    d.para_styles = copy.para_styles.into();
    for (name, options) in copy.symbol_options {
        super::brushsym::set_natural_size(&mut d, &name, options.size);
        d.set_symbol_registration(&name, options.registration);
        d.set_symbol_export_type(&name, options.export_type);
        d.set_symbol_nine_slice(&name, options.nine_slice);
        d.set_symbol_pixel_aligned(&name, options.pixel_aligned);
    }
    vectorcraft_brush::store(&mut d, &copy.brushes);
    palette.install(&mut d);
    d.fix_next_id();
    keep_used_composites(source, &mut d)?;
    Ok(d)
}

/// The initial capsule keeps exact source definitions; linked expansion may add aliases.
fn keep_used_composites(source: &Document, gathered: &mut Document) -> Result<()> {
    if source.composite_fonts.is_empty() {
        return Ok(());
    }
    let used = family_names(gathered)?;
    let fonts: Vec<CompositeFont> = source.composite_fonts.iter().filter(|font| used.contains(&font.name.to_lowercase())).cloned().collect();
    check_composites(&fonts, false, "the default palette and profile")?;
    gathered.composite_fonts = fonts.into();
    Ok(())
}

/// Plan aliases before resource comparison/import and never rename existing target users.
fn import_composites(saved: &mut Document, target: &mut Document) -> Result<()> {
    if saved.composite_fonts.is_empty() {
        return Ok(());
    }
    let plan = plan_import(saved, target, "the default palette and profile", "a palette")?;
    each_family(saved, &mut |family| {
        plan.rename(family);
    })?;
    saved.composite_fonts = plan.incoming.into();
    target.composite_fonts = plan.combined.into();
    Ok(())
}

/// Brush art is not in Document::visit_stored. Stage copies on one temporary layer so the
/// existing links.embed command can materialize its linked images/placed documents too.
fn stage_brushes(d: &mut Document, brushes: &[Brush]) -> Result<Vec<Vec<NodeId>>> {
    let mut ids = Vec::new();
    let mut nodes = Vec::new();
    for brush in brushes {
        let mut roots = Vec::new();
        for art in brush.art() {
            let copy = d.reid(art);
            roots.push(copy.id);
            nodes.push(Arc::new(copy));
        }
        ids.push(roots);
    }
    if !nodes.is_empty() {
        let mut layer = Node::layer(d.alloc_id(), "Palette resource copies", LayerColor::Preset(0));
        layer.children_mut().ok_or_else(|| failure("the palette resource layer has no children"))?.extend(nodes);
        d.layers.push(Arc::new(layer));
    }
    Ok(ids)
}

fn restore_brushes(d: &mut Document, brushes: &[Brush], ids: Vec<Vec<NodeId>>) -> Result<()> {
    if brushes.len() != ids.len() {
        return Err(failure("the staged palette brush count changed"));
    }
    // Embedding can adopt new brushes. Restore only the staged art into the current library,
    // retaining those imported definitions and all post-adoption brush metadata.
    let mut current = vectorcraft_brush::library(d);
    for (brush, roots) in brushes.iter().zip(ids) {
        let restored = current.iter_mut().find(|b| b.name == brush.name).ok_or_else(|| failure("the embedded palette brush is missing"))?;
        let art = restored.art_mut();
        if roots.len() != brush.art().len() || art.len() != roots.len() {
            return Err(failure("the staged palette brush art count changed"));
        }
        for (art, id) in art.into_iter().zip(roots) {
            let (copy, _) = d.stored_node(id).ok_or_else(|| failure("the embedded palette brush art is missing"))?;
            *art = (**copy).clone();
        }
    }
    vectorcraft_brush::store(d, &current);
    d.layers.clear();
    Ok(())
}

/// Capture is a query: every edit and link embedding happens in a private document/session.
/// The source's document, selection, undo journal and saved state are never changed.
pub(crate) fn capture(s: &Session) -> Result<String> {
    let source = s.doc()?;
    let _fonts = FontScope::enter();
    let _profiles = ProfileScope::enter(&source.doc);
    let palette = Palette::of(&source.doc);
    let d = capsule(&source.doc, &palette)?;
    let mut private = Session::new();
    private.prefs = s.prefs.clone();
    private.add_document(d, source.path.clone());
    private.doc_mut()?.links_from = source.links_from.clone();
    let mut passes = 0;
    let mut document_passes = 0;
    loop {
        // Expansion may import brushes or nested placed art. Stage the current library again
        // so every newly introduced dependency goes through the same embedding route.
        let brushes = vectorcraft_brush::library(&private.doc()?.doc);
        let staged = stage_brushes(Arc::make_mut(&mut private.doc_mut()?.doc), &brushes)?;
        let mut linked = Vec::new();
        let mut documents = false;
        private.doc()?.doc.visit_stored(|n, _| match &n.kind {
            NodeKind::Image(im) if im.link.is_some() => linked.push(n.id.0),
            NodeKind::PlacedDocument(_) => {
                linked.push(n.id.0);
                documents = true;
            }
            _ => {}
        });
        if linked.is_empty() {
            restore_brushes(Arc::make_mut(&mut private.doc_mut()?.doc), &brushes, staged)?;
            break;
        }
        // Sequential expansions do not share the native reader's recursion guard. Bound the
        // document waves by its supported depth, allowing one final image-only leaf wave.
        let depth = vectorcraft_doc::placed_document::MAX_DEPTH;
        if passes > depth || (documents && document_passes >= depth) {
            return Err(failure("the default swatches have cyclic or too deeply nested linked documents"));
        }
        let result = private.execute("links.embed", &json!({"ids": linked}))?;
        if result.get("missing").and_then(serde_json::Value::as_array).is_some_and(|missing| !missing.is_empty()) {
            return Err(failure("the default swatches need a linked file whose full contents are unavailable"));
        }
        passes += 1;
        document_passes += usize::from(documents);
        restore_brushes(Arc::make_mut(&mut private.doc_mut()?.doc), &brushes, staged)?;
    }
    let mut embedded = (*private.doc()?.doc).clone();
    // Embedding a placed document can introduce palette links of its own. Only names in the
    // captured panel remain global: removed definitions follow the normal unlink convention.
    palette.install(&mut embedded);
    refresh_references(&mut embedded, &palette)?;
    palette.install(&mut embedded);
    let d = capsule(&embedded, &palette)?;
    if d.images.values().any(vectorcraft_doc::ImageBlob::is_proxy) {
        return Err(failure("the default swatches need full image data, not a linked preview"));
    }
    let options = vectorcraft_format::SaveOptions { include_linked: true, precision: None, ..Default::default() };
    let bytes = vectorcraft_format::save_with(&d, &options).map_err(|e| failure(e.to_string()))?;
    Ok(vectorcraft_format::base64_encode(&bytes))
}

fn linked_palette_colors(d: &Document, palette: &Palette) -> BTreeMap<String, Color> {
    let mut first: BTreeMap<&str, &Swatch> = BTreeMap::new();
    for w in d.swatches_iter() {
        // An ineligible first record still shadows a later global solid of the same name.
        first.entry(w.name.as_str()).or_insert(w);
    }
    palette
        .iter()
        .filter_map(|requested| {
            let w = first.get(requested.name.as_str()).copied().filter(|w| w.global)?;
            let Paint::Solid { color, swatch: None, .. } = &w.paint else { return None };
            Some((requested.name.clone(), d.linked_color(*color, w.spot)))
        })
        .collect()
}

/// Refresh the cached appearance of a stop which still prints process plates beside its spot ink.
/// The CMYK alternate mixes the same ink coverages as DeviceN output and `Separated::composite`:
/// each channel is `1 - (1 - process) * (1 - spot_tint * spot_alternate)`. Links, tints and plates
/// stay authoritative; this only refreshes their display cache in the document's assigned profiles.
fn refresh_plated_stops(paint: &mut Paint, alternates: &BTreeMap<String, [f32; 4]>) -> bool {
    let Paint::Gradient(g) = paint else { return false };
    let amount = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let mut changed = false;
    for stop in &mut g.gradient.stops {
        let Some(plates) = stop.plates else { continue };
        let Some(ink) = stop.swatch.as_deref().and_then(|name| alternates.get(name)) else { continue };
        let tint = amount(stop.tint);
        let mixed: [f32; 4] = std::array::from_fn(|i| 1.0 - (1.0 - amount(plates[i])) * (1.0 - tint * amount(ink[i])));
        let color = Color::cmyk(mixed[0], mixed[1], mixed[2], mixed[3]);
        changed |= stop.color != color;
        stop.color = color;
    }
    changed
}

/// Refresh existing profile resources against their replacement palette, while keeping the
/// palette's own raw Color values separate for final restoration.
fn refresh_references(d: &mut Document, palette: &Palette) -> Result<()> {
    let mut colors = linked_palette_colors(d, palette);
    let registration = vectorcraft_color::swatch::REGISTRATION;
    if let Some(color) = d.global_color(registration) {
        colors.insert(registration.into(), color);
    }
    let cms = cms::active();
    let intent = cms.settings().intent;
    let alternates: BTreeMap<String, [f32; 4]> = colors
        .iter()
        .filter_map(|(name, base)| {
            // Use the canonical separator to identify actual spot links (including the special case
            // of a spot named Cyan/Magenta/Yellow/Black); a process or shadowed swatch is not a spot.
            let ink = vectorcraft_doc::inks::stop_inks(d, &cms, base, Some((name, 1.0)), None, intent);
            ink.spot.as_ref()?;
            let equivalent = if cms::PROCESS_PLATES.contains(&name.as_str()) { ink.cmyk } else { cms.to_cmyk(base, intent) };
            Some((name.clone(), equivalent))
        })
        .collect();
    let mut color_link = |color: &mut Color, link: &mut Option<String>, tint: &mut f32| {
        let Some(name) = link.as_deref() else { return false };
        match colors.get(name) {
            Some(base) => {
                let new = base.tinted(*tint);
                let changed = *color != new;
                *color = new;
                changed
            }
            None => {
                *link = None;
                true
            }
        }
    };
    let mut gradients: BTreeMap<String, Option<Gradient>> = BTreeMap::new();
    for swatch in palette.iter() {
        // The first named row shadows later rows even when it is not a gradient.
        gradients.entry(swatch.name.clone()).or_insert_with(|| {
            let Paint::Gradient(gradient) = &swatch.paint else { return None };
            let mut expected = Paint::Gradient(Box::new(GradientPaint::new(gradient.gradient.clone())));
            // Cached linked-stop colors must use the same document context as the art.
            expected.map_links(&mut color_link);
            refresh_plated_stops(&mut expected, &alternates);
            match expected {
                Paint::Gradient(gradient) => Some(gradient.gradient),
                _ => None,
            }
        });
    }
    let mut gradient_source = |paint: &Paint| {
        let mut next = paint.clone();
        let mut changed = refresh_plated_stops(&mut next, &alternates);
        if let Paint::Gradient(g) = &mut next
            && g.swatch.as_ref().is_some_and(|name| {
                let Some(Some(expected)) = gradients.get(name) else { return true };
                let actual = &g.gradient;
                actual.kind != expected.kind
                    || actual.stops != expected.stops
                    || actual.dither != expected.dither
                    || actual.method != expected.method
                    || actual.painted_spread() != expected.painted_spread()
            })
        {
            g.swatch = None;
            changed = true;
        }
        changed.then_some(next)
    };
    // This existing walker also keeps a Hue Shift brush's colorization key in step with its art.
    super::swatch::map_swatch_links(d, &mut color_link);
    super::swatch::map_all_paints(d, &mut gradient_source);
    // Document's paint walker visits character style attrs, not paragraph style attrs.
    for style in &mut d.para_styles {
        for key in ["fill", "stroke"] {
            let Some(value) = style.attrs.get(key) else { continue };
            let Ok(mut paint) = serde_json::from_value::<Paint>(value.clone()) else { continue };
            let changed = paint.map_links(&mut color_link);
            let source = gradient_source(&paint);
            if changed || source.is_some() {
                let next = source.unwrap_or(paint);
                style.attrs.insert(key.into(), serde_json::to_value(next).map_err(|e| failure(e.to_string()))?);
            }
        }
    }
    Ok(())
}

fn apply_custom(d: &mut Document, data: &str) -> Result<()> {
    let bytes = vectorcraft_format::base64_decode(data).ok_or_else(|| failure("the saved default swatches are not valid base64"))?;
    let mut saved = vectorcraft_format::load_file(&bytes).map_err(|e| failure(e.to_string()))?.doc;
    import_composites(&mut saved, d)?;
    let mut palette = Palette::of(&saved);
    palette.install(d);
    let mut copy = Clipboard::gather(&saved, palette.carriers());
    // All swatch paints are independent carrier seeds. Their dependency edges are already
    // covered, so resource import can leave the authoritative panel and its raw colors alone.
    copy.swatches.clear();
    let imported = copy.import_into(d, &SwatchChoices::default(), false)?;
    palette.rename_patterns(&imported.renamed);
    refresh_references(d, &palette)?;
    palette.install(d);
    d.fix_next_id();
    Ok(())
}

fn apply_factory(d: &mut Document) -> Result<()> {
    let (swatches, groups) = vectorcraft_color::default_swatches(d.color_mode.model());
    let palette = Palette { swatches, groups };
    palette.install(d);
    refresh_references(d, &palette)?;
    palette.install(d);
    Ok(())
}

/// The caller owns a newly constructed document. Replace only its palette/resources, after
/// its category/profile settings have been applied. On error even that local document is intact.
pub(crate) fn apply(d: &mut Document, defaults: &SavedSwatchDefaults) -> Result<()> {
    let _profiles = ProfileScope::enter(d);
    let mut next = d.clone();
    match defaults {
        SavedSwatchDefaults::Factory => apply_factory(&mut next)?,
        SavedSwatchDefaults::Custom { data } => apply_custom(&mut next, data)?,
    }
    *d = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use vectorcraft_doc::{ImageBlob, ImageObject, PatternDef};
    use vectorcraft_geom::Affine;

    fn review_598487_image_palette() -> Document {
        let mut random = 0x6d2b_79f5u32;
        let pixels = image::RgbaImage::from_fn(448, 448, |_, _| {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            image::Rgba(random.to_le_bytes())
        });
        let mut out = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(pixels).write_to(&mut out, image::ImageFormat::Png).unwrap();
        let bytes = out.into_inner();
        let mut d = Document::new(1.0, 1.0);
        d.images.insert("pixels".into(), ImageBlob { mime: "image/png".into(), bytes: Arc::new(bytes), proxy: None, file_font: Default::default() });
        let image = Node::new(
            d.alloc_id(),
            NodeKind::Image(Box::new(ImageObject {
                key: "pixels".into(),
                width: 448,
                height: 448,
                xf: Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        d.patterns.push(PatternDef::new("Inline budget image", vec![Arc::new(image)]));
        d.swatches.push(Swatch {
            name: "Inline budget image".into(),
            paint: Paint::Pattern { pattern: "Inline budget image".into(), xf: Affine::IDENTITY },
            global: false,
            spot: false,
        });
        d.fix_next_id();
        d
    }

    #[test]
    fn review_598487_encoded_limit_uses_actual_capsule_bytes() {
        if !crate::tests::in_own_process("cmd::swatchdefaults::tests::review_598487_encoded_limit_uses_actual_capsule_bytes") {
            return;
        }
        let mut s = Session::new();
        s.add_document(Document::new(1.0, 1.0), None);
        s.execute("swatch.defaults.save", &json!({})).unwrap();
        let previous = s.prefs.to_json();
        assert!(previous["defaultSwatches"]["data"].as_str().unwrap().len() < 1024 * 1024, "CONTROL: an ordinary palette saves");
        s.add_document(review_598487_image_palette(), None);
        let encoded = capture(&s).unwrap();
        let native = vectorcraft_format::base64_decode(&encoded).unwrap();
        assert!(native.len() < 1024 * 1024, "the actual captured native palette stays below the decoded-byte limit: {}", native.len());
        assert!(encoded.len() > 1024 * 1024, "the actual encoded capture exceeds the preference limit: {}", encoded.len());
        let capsule = vectorcraft_format::load_file(&native).unwrap();
        assert!(capsule.doc.pattern("Inline budget image").is_some(), "CONTROL: actual capture contains the embedded pattern");
        let error = s.execute("swatch.defaults.save", &json!({})).unwrap_err().to_string();
        assert!(error.contains("1048576 encoded bytes") && error.contains("previous default palette was kept"), "{error}");
        assert_eq!(s.prefs.to_json(), previous, "encoded-limit rejection preserves the previous successful choice");
    }

    #[test]
    fn review_4618109692_refresh_keeps_spot_and_process_plates_in_one_display_mix() {
        if !crate::tests::in_own_process("cmd::swatchdefaults::tests::review_4618109692_refresh_keeps_spot_and_process_plates_in_one_display_mix") {
            return;
        }
        use vectorcraft_color::{GradientKind, GradientStop};
        use vectorcraft_doc::separated::{InkPlate, Separated};
        use vectorcraft_doc::{GraphicStyle, TextStyleDef};

        let mut d = Document::new(40.0, 30.0);
        d.spot_use_lab = false;
        d.color_profiles.cmyk = Some(cms::DEVICE_CMYK.into());
        let _profiles = ProfileScope::enter(&d);
        let base = Color::cmyk(0.8, 0.25, 0.0, 0.1);
        let tint = 128.0 / 255.0;
        let plates = [51.0 / 255.0, 0.0, 102.0 / 255.0, 0.0];
        let mut stop = GradientStop::new(0.0, Color::rgb8(255, 0, 255));
        stop.swatch = Some("Brand".into());
        stop.tint = tint;
        stop.plates = Some(plates);
        let mut plain = GradientStop::new(1.0, Color::rgb8(255, 0, 255));
        plain.swatch = Some("Brand".into());
        plain.tint = tint;
        let gradient = Gradient::new(GradientKind::Linear, vec![stop, plain]);
        let palette_paint = Paint::Gradient(Box::new(GradientPaint::new(gradient.clone())));
        d.swatches = vec![
            Swatch { name: "Brand".into(), paint: Paint::solid(base), global: true, spot: true },
            Swatch { name: "Brand ramp".into(), paint: palette_paint, global: false, spot: false },
        ]
        .into();
        let mut resource = GradientPaint::new(gradient);
        resource.swatch = Some("Brand ramp".into());
        let resource = Paint::Gradient(Box::new(resource));
        d.graphic_styles.push(GraphicStyle::new("Plated resource", Appearance::basic(resource.clone(), Paint::None, 0.0)));
        for styles in [&mut d.char_styles, &mut d.para_styles] {
            styles.push(TextStyleDef { name: "Plated text".into(), attrs: json!({"fill": resource}).as_object().unwrap().clone() });
        }
        let palette = Palette::of(&d);
        refresh_references(&mut d, &palette).unwrap();
        let Paint::Gradient(cached) = &d.swatch("Brand ramp").unwrap().paint else { panic!("gradient") };
        let refreshed = &cached.gradient.stops[0];
        assert_eq!((refreshed.swatch.as_deref(), refreshed.tint, refreshed.plates), (Some("Brand"), tint, Some(plates)));
        assert_ne!(refreshed.color, base.tinted(tint), "process ink must remain visible beside the spot tint");
        let c = cms::active();
        let ink = vectorcraft_doc::inks::stop_inks(&d, &c, &refreshed.color, Some(("Brand", tint)), refreshed.plates, c.settings().intent);
        assert_eq!(ink.cmyk, plates, "refresh preserves the exact process separation amounts");
        assert_eq!(ink.spot, Some(("Brand".into(), tint)), "refresh preserves the spot plate and its tint");
        // Independent existing separated-image compositor: the same physical plate mix, quantized to one pixel.
        let equivalent = c.to_cmyk(&base, c.settings().intent);
        let separated = Separated::new(
            1,
            1,
            vec![
                InkPlate { name: "Cyan".into(), cmyk: [1.0, 0.0, 0.0, 0.0], data: vec![51] },
                InkPlate { name: "Yellow".into(), cmyk: [0.0, 0.0, 1.0, 0.0], data: vec![102] },
                InkPlate { name: "Brand".into(), cmyk: equivalent, data: vec![128] },
            ],
        )
        .unwrap()
        .composite();
        let Color::Cmyk { c, m, y, k } = refreshed.color else { panic!("mixed CMYK display cache") };
        for (channel, byte) in [c, m, y, k].into_iter().zip(&separated.data) {
            assert!((channel - f32::from(*byte) / 255.0).abs() <= 0.5 / 255.0 + 1e-6, "display uses the canonical ink composition");
        }
        assert_eq!(cached.gradient.stops[1].color, base.tinted(tint), "unplated stops retain ordinary linked tint behavior");
        for styles in [&d.char_styles, &d.para_styles] {
            let paint: Paint = serde_json::from_value(styles[0].attrs["fill"].clone()).unwrap();
            let Paint::Gradient(g) = paint else { panic!("text gradient") };
            assert_eq!(g.swatch.as_deref(), Some("Brand ramp"), "mixed stop refresh does not detach an otherwise matching gradient resource");
            assert_eq!(g.gradient, cached.gradient);
        }
        let style = d.graphic_styles.iter().find(|style| style.name == "Plated resource").expect("plated resource");
        let Some(vectorcraft_doc::AppearanceItem::Fill(fill)) = style.appearance.items.first() else { panic!("style fill") };
        let Paint::Gradient(g) = &fill.paint else { panic!("style gradient") };
        assert_eq!(g.swatch.as_deref(), Some("Brand ramp"));
        assert_eq!(g.gradient, cached.gradient, "graphic styles use the same mixed display cache as text resources");
        let before = d.clone();
        refresh_references(&mut d, &palette).unwrap();
        assert_eq!(d, before, "refresh is idempotent and does not modify authoritative plate/link data");
    }
}
