//! The process inks of a PostScript separation as one CMYK page. Flattening this page composites the cyan,
//! magenta, yellow and black of the art together, and the plates of these inks are then made from the result.

use std::collections::BTreeMap;
use std::sync::Arc;

use vectorcraft_color::cms::{self, PROCESS_PLATES};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::cmyk::has_cmyk_alpha;
use vectorcraft_doc::inks::visit_node_colors;
use vectorcraft_doc::overprint::{DiscardWhite, any_overprints};
use vectorcraft_doc::swatches::node_paints;
use vectorcraft_doc::{AppearanceItem, BrushPlate, ColorMode, Document, FILE_FONT_MIME, ImageBlob, Node, NotCmyk, bilevel_coverage, cancel};

use super::{
    MaskArt, MaskBrushes, PlateColors, PrintSettings, Separator, holds_mask, keep_brush_paints, keep_colorized_pixels, keep_mask_pixels,
    override_paints, plate_image, swatch_document,
};
use crate::PdfError;

/// The art of a PostScript separation in the CMYK amounts that its process plates print. Flattened once, it
/// gives the art of all these plates ([`Self::plate`]). Art in a spot ink prints none of these amounts, so it
/// covers the art below it with paper, as it does on a process plate.
pub struct ProcessPage {
    art: Document,
    colors: Arc<PlateColors>,
}

impl ProcessPage {
    /// The page of `doc`, the document that the plates of a separation of `set` are made from
    /// ([`crate::PrintPlan::doc`]). `None` when each of its process plates has to be flattened by itself: they
    /// differ in more than the amounts of their colors and images, or an image can't hold these amounts.
    pub fn of(doc: &Document, set: &PrintSettings) -> Result<Option<Self>, PdfError> {
        cancel::check().map_err(|_| PdfError::Cancelled)?;
        let separator = Separator::new(doc, set, true);
        let brushes = MaskBrushes::new(doc);
        let mut placed = brushes.used_placed_art(doc);
        if !share_flattening(&separator, &brushes, &placed) {
            return Ok(None);
        }
        let colors = separator.colors.clone();
        let mut d = doc.clone();
        // The steps are those of a plate in the same order, so that the copies made for opacity masks and
        // colorized images have the names that they have there.
        let mut colorized = BTreeMap::new();
        let mut masks = MaskArt::new(doc, &brushes, placed.iter().map(|(_, art)| art));
        let keep_stamp_symbols = brushes.uses_symbols();
        let mut brush_symbols = BTreeMap::new();
        let layers = d.layers.iter_mut().map(|n| (None, n));
        let symbols = d.symbols.iter_mut().map(|s| (Some(s.name.as_str()), &mut s.art));
        let tiles = d.patterns.iter_mut().flat_map(|p| p.color_roots_mut()).map(|n| (None, n));
        for (symbol, n) in layers.chain(symbols).chain(tiles).chain(placed.iter_mut().map(|(_, n)| (None, n))) {
            keep_mask_pixels(n, &mut masks);
            if keep_stamp_symbols && let Some(name) = symbol {
                brush_symbols.entry(name.to_owned()).or_insert_with(|| {
                    let mut art = n.clone();
                    keep_colorized_pixels(&mut art, &d.images, &mut colorized, &mut masks.taken);
                    art
                });
            }
            keep_brush_paints(Arc::make_mut(n), false);
            // No piece of a mesh has a plate of its own here, so this only removes the inks noted on the pieces.
            colors.mesh_pieces(doc, PROCESS_PLATES[0], Arc::make_mut(n), &mut None);
            colors.process(doc, Arc::make_mut(n));
            keep_colorized_pixels(n, &d.images, &mut colorized, &mut masks.taken);
        }
        for (key, art) in placed {
            d.set_placed_art(&key, art);
        }
        for (key, blob) in &mut d.images {
            cancel::check().map_err(|_| PdfError::Cancelled)?;
            if !take_amounts(&separator, key, blob) {
                return Ok(None);
            }
        }
        masks.finish(&mut d, colorized);
        d.color_mode = ColorMode::Cmyk;
        let discard_white = DiscardWhite::printing(doc, |name| !colors.converts(name));
        let (swatches, of_pieces) = (swatch_document(doc), colors.clone());
        d.brush_plate = Some(BrushPlate::postscript(
            move |piece| {
                of_pieces.process(&swatches, piece);
                vectorcraft_effects::hide_adjustments(piece);
            },
            discard_white,
            brush_symbols,
        ));
        Ok(Some(Self { art: d, colors }))
    }

    /// The page to flatten.
    pub fn art(&self) -> &Document {
        &self.art
    }

    /// Whether the plates can be made from `flat`, this page after flattening: its art uses no definitions that
    /// the plates lack, and every image made for it holds ink amounts.
    pub fn gives_plates(&self, flat: &Document) -> bool {
        same_definitions(flat, &self.art) && flat.images.iter().all(|(key, blob)| self.art.images.contains_key(key) || blob.is_cmyk())
    }

    /// The plate of process ink `ink` with the art of `flat`, this page after flattening. `plate` is the same
    /// plate before flattening, with the images, symbols, patterns, brushes and placed files that the art uses.
    /// Refused when there isn't enough memory for an image of `flat`.
    pub fn plate(&self, flat: &Document, plate: &Document, ink: &str) -> Result<Document, PdfError> {
        cancel::check().map_err(|_| PdfError::Cancelled)?;
        let i = PROCESS_PLATES.iter().position(|name| *name == ink);
        let mut d = plate.clone();
        // Type shows each symbol at the size that it has on the page.
        d.keep_inline_sizes_of(flat);
        d.layers = flat.layers.iter().map(|n| self.gray(n, i)).collect();
        // Flattening leaves art at 0% opacity out of symbols and patterns.
        for ((symbol, made), page) in d.symbols.iter_mut().zip(&flat.symbols).zip(&self.art.symbols) {
            if !Arc::ptr_eq(&made.art, &page.art) {
                symbol.art = self.gray(&made.art, i);
            }
        }
        for ((pattern, made), page) in d.patterns.iter_mut().zip(&flat.patterns).zip(&self.art.patterns) {
            if !made.art.iter().map(Arc::as_ptr).eq(page.art.iter().map(Arc::as_ptr)) {
                pattern.art = made.art.iter().map(|n| self.gray(n, i)).collect();
            }
        }
        let made = flat.images.iter().filter(|(key, _)| !self.art.images.contains_key(*key));
        add_plate_images(&mut d, ink, made)?;
        d.raise_next_id(flat.peek_next_id());
        Ok(d)
    }

    /// `art` of the page in the gray of ink `i` of the process inks: white for any other ink, as in
    /// [`plate_image`].
    fn gray(&self, art: &Arc<Node>, i: Option<usize>) -> Arc<Node> {
        let mut art = art.clone();
        visit_node_colors(Arc::make_mut(&mut art), &mut |c, swatch, tint, plates| {
            let inks = match *c {
                Color::Cmyk { c, m, y, k } => [c, m, y, k],
                _ => self.colors.process_inks(c),
            };
            *c = Color::Gray { k: i.and_then(|i| inks.get(i)).copied().unwrap_or(0.0) };
            *swatch = None;
            *tint = 1.0;
            *plates = None;
        });
        art
    }
}

/// Convert the images made during flattening to the gray of this plate.
fn add_plate_images<'a>(plate: &mut Document, ink: &str, images: impl Iterator<Item = (&'a String, &'a ImageBlob)>) -> Result<(), PdfError> {
    for (key, blob) in images {
        cancel::check().map_err(|_| PdfError::Cancelled)?;
        let image = blob.cmyk().and_then(|inks| plate_image(ink, &inks)).ok_or(PdfError::NoPlateMemory)?;
        plate.images.insert(key.clone(), image);
    }
    Ok(())
}

/// Whether two documents have the same symbols, patterns and graph designs in the same order, and the same
/// composite fonts and brushes.
fn same_definitions(a: &Document, b: &Document) -> bool {
    a.symbols.iter().map(|s| &s.name).eq(b.symbols.iter().map(|s| &s.name))
        && a.patterns.iter().map(|p| &p.name).eq(b.patterns.iter().map(|p| &p.name))
        && a.graph_designs.iter().map(|g| &g.name).eq(b.graph_designs.iter().map(|g| &g.name))
        && a.composite_fonts == b.composite_fonts
        && a.unknown.get(vectorcraft_brush::DOC_KEY) == b.unknown.get(vectorcraft_brush::DOC_KEY)
}

/// Whether the process plates of the document of `separator` differ only in the amounts of their colors and
/// images. `placed` is the art of its placed files. Each of these makes them differ in more than that:
///
/// - an overprint, which depends on the inks that a plate has;
/// - live effects in the art of a brush or in the symbols that brushes stamp;
/// - an opacity mask in a job that converts colors with other settings than the active ones, in which masks are
///   drawn;
/// - an image with plates of its own, CMYK amounts with transparency, or RGB pixels that a CMYK page converts in
///   another way than a plate;
/// - a gradient with a method other than Classic, whose mixes depend on the color model of the stops;
/// - a piece of a mesh that mixes a color with a plate of its own.
fn share_flattening(separator: &Separator<'_>, brushes: &MaskBrushes, placed: &[(String, Arc<Node>)]) -> bool {
    let (doc, colors) = (separator.doc, &separator.colors);
    let symbols = doc.symbols.iter().map(|s| &s.art);
    let tiles = doc.patterns.iter().flat_map(|p| p.color_roots());
    let stored = doc.layers.iter().chain(symbols).chain(tiles).chain(placed.iter().map(|(_, art)| art));
    let roots: Vec<&Node> = stored.map(Arc::as_ref).chain(brushes.art()).collect();
    if roots.iter().any(|n| any_overprints(n)) || brushes.stamps_with_effects(doc) || brushes.art().any(vectorcraft_effects::needs_bake) {
        return false;
    }
    let printer = cms::ColorSettings { intent: colors.intent, ..colors.cms.settings().clone() };
    if printer != *cms::active().settings() && roots.iter().any(|n| holds_mask(n)) {
        return false;
    }
    // The RGB conversion reads pixels in the same color space that separates them.
    let separates_rgb = colors.cms.rgb_is_srgb() && !colors.cms.cmyk_is_device();
    let alike =
        |blob: &ImageBlob| !blob.is_separated() && !blob.is_psd_separated() && !has_cmyk_alpha(&blob.bytes) && (blob.is_cmyk() || separates_rgb);
    if !doc.images.iter().all(|(key, blob)| holds_no_pixels(doc, key, blob) || alike(blob)) {
        return false;
    }
    let own_plate = |name: &str| colors.has_plate(doc, name);
    let mut same = true;
    for root in roots {
        root.walk(&mut |n| {
            let mixes_spot = |item: &AppearanceItem| {
                matches!(item, AppearanceItem::Fill(fill) if fill.mesh_inks.as_ref().is_some_and(|inks| inks.links(own_plate)))
            };
            let mixes_by_model = |paint: &Paint| matches!(paint, Paint::Gradient(g) if !g.gradient.method.is_classic());
            same &= !n.appearance.items.iter().any(mixes_spot) && !node_paints(n).chain(override_paints(n)).any(mixes_by_model);
        });
    }
    same
}

/// Whether entry `key` of the images of `doc` is a file without pixels that the art draws: the source of a
/// placed document, which draws its art and not a saved preview, or a font.
fn holds_no_pixels(doc: &Document, key: &str, blob: &ImageBlob) -> bool {
    blob.mime == FILE_FONT_MIME || (doc.prepared_placement(key) && !doc.is_placed_preview(key))
}

/// Gives image `blob` the ink amounts that the process plates print. A file without pixels keeps its bytes.
/// An RGB image keeps its bytes when it fails to decode or has partly transparent pixels that cause
/// flattening to composite the whole image. Returns false for a CMYK image to convert that can't be read, for
/// an opaque RGB image that decodes but has too many pixels, and for one whose alpha is only clear or opaque
/// at 8 bits.
fn take_amounts(separator: &Separator<'_>, key: &str, blob: &mut ImageBlob) -> bool {
    if holds_no_pixels(separator.doc, key, blob) {
        return true;
    }
    let printed = if !blob.is_cmyk() {
        let inks = |c: Color| {
            let [c, m, y, k] = separator.colors.process_inks(&c);
            Color::cmyk(c, m, y, k)
        };
        match cms::with_active(separator.colors.cms.clone(), || blob.convert_to_cmyk(false, inks)) {
            Ok(printed) => printed,
            Err(NotCmyk) => {
                let partly_clear = |(_, _, pixels): (u32, u32, Vec<u8>)| !bilevel_coverage(pixels.into_iter().skip(3).step_by(4));
                return blob.rgba().is_none_or(partly_clear);
            }
        }
    } else if separator.cmyk_images.keeps_amounts(blob) {
        return true;
    } else {
        separator.cmyk_images.read(blob).ok().flatten().and_then(|(inks, _)| inks.into_cmyk_tiff(None, None))
    };
    let Some(printed) = printed else { return false };
    *blob = printed;
    true
}

impl PlateColors {
    /// Recolor the art to the CMYK amounts that its colors print on the process plates.
    fn process(&self, doc: &Document, n: &mut Node) {
        visit_node_colors(n, &mut |c, swatch, tint, plates| {
            let link = swatch.as_deref().map(|s| (s, *tint));
            let [cyan, m, y, k] = PROCESS_PLATES.map(|plate| self.stop_ink(doc, plate, c, link, *plates));
            *c = Color::cmyk(cyan, m, y, k);
            *swatch = None;
            *tint = 1.0;
            *plates = None;
        });
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Rect, shapes};
    use serde_json::json;
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_color::cms::{Cms, ColorSettings};
    use vectorcraft_color::{Gradient, GradientKind, GradientMethod, GradientPaint, GradientStop, Swatch};
    use vectorcraft_doc::cmyk::Inks;
    use vectorcraft_doc::live::{GradientMesh, MeshAppearance, mesh_quad_nodes};
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::separated::{InkPlate, Separated};
    use vectorcraft_doc::{
        Appearance, CompositeFont, Effect, GraphDesign, ImageObject, NodeKind, OpacityMask, PatternDef, Symbol, SymbolOverride, with_mesh_inks,
    };
    use vectorcraft_testkit::tiff::{Tiff, tiff, with_damaged_strips};

    use super::*;
    use crate::{OutputMode, PrintOptions, PrintPlan, plan};

    const CYAN: Color = Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 };
    const GOLD: Color = Color::Cmyk { c: 0.0, m: 0.3, y: 1.0, k: 0.1 };

    /// Makes an object in a document, with the definitions and images that it is drawn with.
    type Draw = fn(&mut Document) -> Node;

    /// The settings of a job that prints separations.
    fn separations() -> PrintSettings {
        let mut set = PrintSettings::default();
        set.output.mode = OutputMode::Separations;
        set
    }

    fn planned<'a>(d: &'a Document, set: &PrintSettings) -> PrintPlan<'a> {
        plan(d, &PrintOptions { settings: set.clone(), postscript: true, ..Default::default() }).unwrap()
    }

    /// The process plates of `job`, each with its ink.
    fn process_plates<'a>(job: &'a PrintPlan<'_>) -> Vec<(&'a str, &'a Document)> {
        let plates = job.sheets.iter().filter_map(|sheet| sheet.ink.as_ref().zip(sheet.plate));
        plates.filter(|(ink, _)| !ink.spot).map(|(ink, plate)| (ink.name.as_str(), &job.plates[plate])).collect()
    }

    /// A CMYK document with the spot ink Gold.
    fn document() -> Document {
        let mut d = Document::new_with_mode(200.0, 100.0, ColorMode::Cmyk);
        d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(GOLD), global: true, spot: true });
        d
    }

    fn add(d: &mut Document, n: Node) {
        d.insert(d.default_layer(), 0, n).unwrap();
    }

    fn gold(tint: f32) -> Paint {
        Paint::Solid { color: GOLD.tinted(tint), swatch: Some("Gold".into()), tint }
    }

    /// A gradient from an RGB color to Gold, which prints there together with process inks.
    fn gradient(method: GradientMethod) -> Paint {
        let end = GradientStop { swatch: Some("Gold".into()), plates: Some([0.0, 0.2, 0.0, 0.1]), ..GradientStop::new(1.0, GOLD) };
        let stops = vec![GradientStop::new(0.0, Color::rgb(0.1, 0.5, 0.9)), end];
        Paint::Gradient(Box::new(GradientPaint::new(Gradient { method, ..Gradient::new(GradientKind::Linear, stops) })))
    }

    fn square(d: &mut Document, fill: Paint) -> Node {
        let path = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
        Node::path(d.alloc_id(), path, Appearance::basic(fill, Paint::None, 0.0))
    }

    /// A square that overprints.
    fn overprint(d: &mut Document) -> Node {
        let mut n = square(d, Paint::solid(CYAN));
        n.appearance.fill_mut().unwrap().overprint = true;
        n
    }

    /// A square with a live effect.
    fn larger(d: &mut Document) -> Node {
        let mut n = square(d, Paint::solid(CYAN));
        n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"scaleH": 150.0}), visible: true });
        n
    }

    /// An instance of the symbol Mark.
    fn instance(d: &mut Document) -> Node {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY })
    }

    /// An instance of Mark, a new symbol of what `draw` makes.
    fn in_symbol(d: &mut Document, draw: Draw) -> Node {
        let art = Arc::new(draw(d));
        d.symbols.push(Symbol { name: "Mark".into(), art, dynamic: false });
        instance(d)
    }

    /// An instance that paints the square of its symbol with a gradient that isn't Classic.
    fn repainted_instance(d: &mut Document) -> Node {
        let mut n = in_symbol(d, |d| square(d, Paint::solid(CYAN)));
        d.symbols[0].dynamic = true;
        let fill = Some(gradient(GradientMethod::Perceptual));
        n.extras_mut().symbol_overrides.push(SymbolOverride { fill, ..Default::default() });
        n
    }

    /// A square filled with Tile, a new pattern of what `draw` makes.
    fn in_pattern(d: &mut Document, draw: Draw) -> Node {
        let art = vec![Arc::new(draw(d))];
        d.patterns.push(PatternDef::new("Tile", art));
        square(d, pattern_paint("Tile"))
    }

    /// A square with an opacity mask of what `draw` makes.
    fn in_mask(d: &mut Document, draw: Draw) -> Node {
        let mask = OpacityMask::new(draw(d), true);
        square(d, Paint::solid(CYAN)).with_mask(Some(Box::new(mask)))
    }

    /// A square whose stroke a new brush draws with copies of what `draw` makes.
    fn in_brush(d: &mut Document, draw: Draw) -> Node {
        let kind = BrushKind::Scatter(Scatter { art: draw(d), ..Default::default() });
        vectorcraft_brush::store(d, &[Brush { name: "Stamp".into(), kind }]);
        let mut n = square(d, Paint::None);
        n.appearance = Appearance::basic(Paint::None, Paint::solid(CYAN), 1.0).into();
        n.appearance.stroke_mut().unwrap().brush = Some("Stamp".into());
        n
    }

    /// A mesh in cyan with one corner in `paint`.
    fn mesh(paint: &Paint) -> GradientMesh {
        let path = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
        let mut mesh = GradientMesh::for_path(&path, 1, 1, CYAN, MeshAppearance::Flat, 0.0).unwrap();
        mesh.points[0].set_paint(paint);
        mesh
    }

    /// The pieces that [`mesh`] is cut into while a job that prints a plate for Gold is prepared.
    fn cut_mesh(d: &mut Document, paint: &Paint) -> Node {
        let pieces = with_mesh_inks(|name| name == "Gold", || mesh_quad_nodes(&mesh(paint), 2));
        let numbered = |mut piece: Node| {
            piece.id = d.alloc_id();
            Arc::new(piece)
        };
        let pieces = pieces.into_iter().map(numbered).collect();
        Node::group(d.alloc_id(), pieces)
    }

    /// An object that shows the one pixel of `blob`, which the document stores as `key`.
    fn pixel(d: &mut Document, key: &str, blob: ImageBlob) -> Node {
        d.images.insert(key.into(), blob);
        let xf = Affine::scale(20.0);
        let image = ImageObject { key: key.into(), width: 1, height: 1, xf, link: None, placement: Default::default(), pixels: None };
        Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)))
    }

    fn inks(amounts: [u8; 4]) -> Inks {
        Inks::new(1, 1, amounts.to_vec()).unwrap()
    }

    fn rgb_pixel(alpha: u8) -> ImageBlob {
        let mut png = vec![];
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([200, 40, 90, alpha]));
        pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        ImageBlob::png(png)
    }

    /// [`rgb_pixel`] with 16 bits for each channel.
    fn deep_rgb_pixel(alpha: u16) -> ImageBlob {
        let mut png = vec![];
        let pixels = image::ImageBuffer::from_pixel(1, 1, image::Rgba([51_400_u16, 10_280, 23_130, alpha]));
        image::DynamicImage::ImageRgba16(pixels).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        ImageBlob::png(png)
    }

    /// A CMYK pixel with the profile of another printing condition than the job's.
    fn uncoated_pixel() -> ImageBlob {
        let profile = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        ImageBlob::cmyk_tiff_with_icc(&inks([60, 120, 30, 10]), Some(&profile[..])).unwrap()
    }

    /// A CMYK pixel that is half transparent.
    fn see_through_pixel() -> ImageBlob {
        let channels = [60, 120, 30, 10, 128].map(|sample| vec![sample]);
        let file = tiff(&Tiff { width: 1, height: 1, photometric: 5, bits: 8, extra: &[2], channels: &channels, ..Default::default() });
        ImageBlob::new("image/tiff", file)
    }

    /// A pixel with a plate for black and one for Gold.
    fn separated_pixel() -> ImageBlob {
        let plate = |name: &str, cmyk, ink| InkPlate { name: name.into(), cmyk, data: vec![ink] };
        let plates = vec![plate("Black", [0.0, 0.0, 0.0, 1.0], 255), plate("Gold", [0.0, 0.3, 1.0, 0.1], 128)];
        ImageBlob::separated_tiff(&Separated::new(1, 1, plates).unwrap(), None, &[]).unwrap()
    }

    /// A page gives the plates that the job has without flattening: in every color model and kind of paint, in
    /// symbols, patterns and brushed strokes, and with the images that opacity masks and colorized images copy.
    #[test]
    fn a_page_gives_the_process_plates_of_its_art() {
        let mut d = document();
        let pair = |d: &mut Document| [CYAN, GOLD].map(|color| Arc::new(square(d, Paint::solid(color)))).to_vec();
        let members = pair(&mut d);
        let art = Arc::new(Node::group(d.alloc_id(), members));
        d.symbols.push(Symbol { name: "Mark".into(), art, dynamic: false });
        let tile = pair(&mut d);
        d.patterns.push(PatternDef::new("Tile", tile));
        let paints: [Paint; _] = [
            Paint::solid(Color::cmyk(0.2, 0.4, 0.6, 0.1)),
            Paint::solid(Color::rgb(0.8, 0.3, 0.1)),
            Paint::solid(Color::gray(0.3)),
            Paint::solid(Color::lab(40.0, 30.0, -20.0)),
            gold(0.5),
            Paint::registration(),
            gradient(GradientMethod::Classic),
            pattern_paint("Tile"),
        ];
        let mut art = paints.map(|paint| square(&mut d, paint)).to_vec();
        art.extend([instance(&mut d), in_brush(&mut d, instance)]);
        art.push(Node::new(d.alloc_id(), NodeKind::Mesh(mesh(&gold(1.0)))));
        art.push(pixel(&mut d, "press", uncoated_pixel()));
        art.push(pixel(&mut d, "screen", rgb_pixel(255)));
        // One image that is shown as it is, colorized and in an opacity mask.
        let photo = pixel(&mut d, "photo", plate_image("Black", &inks([0, 0, 0, 120])).unwrap());
        let copied = |d: &mut Document| {
            let mut n = photo.clone();
            n.id = d.alloc_id();
            n
        };
        let mut colorized = copied(&mut d);
        colorized.extras_mut().colorize = Some(Box::new(Paint::solid(CYAN)));
        let mask = vec![Arc::new(copied(&mut d)), Arc::new(instance(&mut d))];
        let mask = Box::new(OpacityMask::new(Node::group(d.alloc_id(), mask), true));
        let masked = square(&mut d, Paint::solid(CYAN)).with_mask(Some(mask));
        art.extend([photo, colorized, masked]);
        for n in art {
            add(&mut d, n);
        }

        // Flattening leaves art at 0% opacity out of symbols and patterns.
        let leave_out = |d: &mut Document| {
            Arc::make_mut(&mut d.symbols[0].art).children_mut().unwrap().remove(1);
            d.patterns[0].art.remove(1);
        };
        for (spots_to_process, preserve_numbers) in [(false, true), (true, false)] {
            let mut set = separations();
            set.output.spots_to_process = spots_to_process;
            set.color.preserve_numbers = preserve_numbers;
            let job = planned(&d, &set);
            let page = ProcessPage::of(&job.doc, &set).unwrap().unwrap();
            let pressed = page.art().images["press"].cmyk().unwrap();
            assert_ne!(pressed.data, [60, 120, 30, 10], "the image is converted from its own profile");
            let separated = page.art().images["screen"].cmyk().unwrap();
            let mut flat = page.art().clone();
            leave_out(&mut flat);
            let plates = process_plates(&job);
            assert_eq!(plates.iter().map(|(ink, _)| *ink).collect::<Vec<_>>(), PROCESS_PLATES);
            for (ink, plate) in plates {
                let what = format!("{ink}, spots to process: {spots_to_process}, CMYK numbers preserved: {preserve_numbers}");
                let made = page.plate(&flat, plate, ink).unwrap();
                let mut want = plate.clone();
                leave_out(&mut want);
                assert_eq!(made.layers, want.layers, "{what}");
                assert_eq!(made.symbols, want.symbols, "{what}");
                assert_eq!(made.patterns, want.patterns, "{what}");
                assert_eq!(plate_image(ink, &pressed).unwrap().bytes, plate.images["press"].bytes, "{what}");
                assert_eq!(plate_image(ink, &separated).unwrap().rgba(), plate.images["screen"].rgba(), "{what}");
            }
        }
    }

    /// The names of those `cases` whose process plates a job of `set` makes from one page.
    fn sharing(cases: &[(&'static str, Draw)], set: &PrintSettings) -> Vec<&'static str> {
        let shares = |draw: &Draw| {
            let mut d = document();
            let n = draw(&mut d);
            add(&mut d, n);
            let job = planned(&d, set);
            ProcessPage::of(&job.doc, set).unwrap().is_some()
        };
        cases.iter().filter(|(_, draw)| shares(draw)).map(|(name, _)| *name).collect()
    }

    /// Process plates that differ only in the amounts of their colors and images share a page. Those that differ
    /// in more have none, wherever the document holds what makes them differ.
    #[test]
    fn process_plates_that_differ_only_in_amounts_share_a_page() {
        let alike: [(&'static str, Draw); _] = [
            ("a color", |d| square(d, Paint::solid(CYAN))),
            ("a spot ink", |d| square(d, gold(0.5))),
            ("a Classic gradient", |d| square(d, gradient(GradientMethod::Classic))),
            ("a brush", |d| in_brush(d, |d| square(d, gold(1.0)))),
            ("an opacity mask", |d| in_mask(d, |d| square(d, Paint::solid(Color::WHITE)))),
            ("an RGB image", |d| pixel(d, "photo", rgb_pixel(255))),
            ("a see-through RGB image", |d| pixel(d, "photo", rgb_pixel(128))),
            ("a see-through 16-bit RGB image", |d| pixel(d, "photo", deep_rgb_pixel(32_768))),
            ("a CMYK image", |d| pixel(d, "photo", ImageBlob::cmyk_tiff(&inks([60, 120, 30, 10])).unwrap())),
            ("a CMYK image with a profile", |d| pixel(d, "photo", uncoated_pixel())),
            ("a mesh with a spot ink", |d| Node::new(d.alloc_id(), NodeKind::Mesh(mesh(&gold(1.0))))),
            ("the pieces of a mesh in process inks", |d| cut_mesh(d, &Paint::solid(GOLD))),
        ];
        let different: [(&'static str, Draw); _] = [
            ("an overprint", overprint),
            ("an overprint in a symbol", |d| in_symbol(d, overprint)),
            ("an overprint in a pattern", |d| in_pattern(d, overprint)),
            ("an overprint in a brush", |d| in_brush(d, overprint)),
            ("a live effect in a brush", |d| in_brush(d, larger)),
            ("a live effect in a symbol that a brush draws", |d| in_brush(d, |d| in_symbol(d, larger))),
            ("a Perceptual gradient", |d| square(d, gradient(GradientMethod::Perceptual))),
            ("a Perceptual gradient that an instance sets", repainted_instance),
            ("a CMYK image with transparency", |d| pixel(d, "photo", see_through_pixel())),
            ("an RGB image with clear pixels", |d| pixel(d, "photo", rgb_pixel(0))),
            ("a 16-bit RGB image that is clear at 8 bits", |d| pixel(d, "photo", deep_rgb_pixel(50))),
            ("a 16-bit RGB image that is opaque at 8 bits", |d| pixel(d, "photo", deep_rgb_pixel(u16::MAX - 1))),
            ("an image with plates of its own", |d| pixel(d, "photo", separated_pixel())),
            ("the pieces of a mesh with a spot ink", |d| cut_mesh(d, &gold(1.0))),
        ];
        let names = alike.map(|(name, _)| name);
        let without = |left_out: &[&str]| names.into_iter().filter(|name| !left_out.contains(name)).collect::<Vec<_>>();
        let set = separations();
        assert_eq!((sharing(&alike, &set), sharing(&different, &set)), (without(&[]), vec![]));

        // A spot ink that prints as process inks has no plate of its own.
        let mut converted = separations();
        converted.output.spots_to_process = true;
        assert_eq!(sharing(&different, &converted), ["the pieces of a mesh with a spot ink"]);

        // The page is flattened with the settings of the job, and opacity masks are drawn with the active ones.
        let mut printer = separations();
        printer.color.profile = cms::FOGRA51_CMYK.into();
        assert_eq!(sharing(&alike, &printer), without(&["an opacity mask"]));
        // A page converts RGB pixels from sRGB with the profile of its CMYK space.
        printer.color.profile = cms::DEVICE_CMYK.into();
        let from_srgb = ["an opacity mask", "an RGB image", "a see-through RGB image", "a see-through 16-bit RGB image"];
        assert_eq!(sharing(&alike, &printer), without(&from_srgb));

        let mut d = document();
        let key = "placed-square";
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect x="10" y="10" width="20" height="20" fill="cyan"/></svg>"#;
        let blob = ImageBlob::new("image/svg+xml", svg.to_vec());
        let placed = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("square.svg"),
            key: key.into(),
            bounding: false,
            page_box: vectorcraft_doc::PageBox::Crop,
            width: 40.0,
            height: 40.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut source = document();
        let art = square(&mut source, Paint::solid(CYAN));
        d.keep_placed_read(&placed, blob.bytes.clone(), (source, art, Rect::new(0.0, 0.0, 40.0, 40.0)));
        d.images.insert(key.into(), blob);
        d.images.insert("font".into(), ImageBlob::new(FILE_FONT_MIME, vec![0]));
        let _reads = d.use_prepared_placed_reads();
        d.mount_placed_resources([placed.clone()]);
        let n = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
        add(&mut d, n);
        d.placed_as_groups_awaiting_faces();
        assert!(!d.has_placed());
        assert_eq!(d.images.len(), 2);
        let check_placed = |set: &PrintSettings| {
            let page = ProcessPage::of(&d, set).unwrap().unwrap();
            assert_eq!(page.art().images, d.images);
        };
        check_placed(&printer);

        let wide = Cms::new(&ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() }).unwrap();
        let shared = cms::with_active(Arc::new(wide), || {
            check_placed(&set);
            sharing(&alike, &set)
        });
        assert_eq!(shared, without(&["an RGB image", "a see-through RGB image", "a see-through 16-bit RGB image"]));
    }

    /// A CMYK image that has to be converted and doesn't decode leaves each plate by itself.
    #[test]
    fn an_image_that_does_not_decode_leaves_no_page() {
        let damaged = ImageBlob::new("image/tiff", with_damaged_strips(&uncoated_pixel().bytes, &[0]));
        let made = [uncoated_pixel(), damaged].map(|blob| {
            let mut d = document();
            let n = pixel(&mut d, "press", blob);
            add(&mut d, n);
            ProcessPage::of(&d, &separations()).unwrap().is_some()
        });
        assert_eq!(made, [true, false]);
    }

    #[test]
    fn rgb_images_separate_the_same_under_different_active_profiles() {
        let mut d = document();
        d.color_profiles.rgb = Some(cms::SRGB.into());
        let n = pixel(&mut d, "screen", rgb_pixel(255));
        add(&mut d, n);
        let mut set = separations();
        set.color.profile = cms::FOGRA51_CMYK.into();
        let make = |rgb: &str| {
            let settings = ColorSettings { rgb: rgb.into(), ..Default::default() };
            cms::with_active(Arc::new(Cms::new(&settings).unwrap()), || {
                let page = ProcessPage::of(&d, &set).unwrap().unwrap();
                page.art().images["screen"].cmyk().unwrap().data
            })
        };
        assert_eq!(make(cms::DISPLAY_P3), make(cms::SRGB));
    }

    /// An image that flattening makes for the page gives each plate the amounts of its ink. A page with art that
    /// the plates can't show gives none.
    #[test]
    fn images_made_for_a_page_give_each_plate_the_amounts_of_its_ink() {
        let mut d = document();
        let n = square(&mut d, Paint::solid(CYAN));
        add(&mut d, n);
        let set = separations();
        let job = planned(&d, &set);
        let page = ProcessPage::of(&job.doc, &set).unwrap().unwrap();
        let amounts = [10, 70, 140, 250];
        let made = ImageBlob::cmyk_tiff(&inks(amounts)).unwrap();
        let mut flat = page.art().clone();
        let n = pixel(&mut flat, "made", made.clone());
        add(&mut flat, n);
        assert!(page.gives_plates(&flat));
        let plates = process_plates(&job);
        let found = plates.iter().map(|(ink, plate)| {
            let plate = page.plate(&flat, plate, ink).unwrap();
            let gray = image::load_from_memory(&plate.images["made"].bytes).unwrap().to_luma8();
            (gray.into_raw(), plate.peek_next_id())
        });
        assert_eq!(found.collect::<Vec<_>>(), amounts.map(|amount| (vec![255 - amount], flat.peek_next_id())));

        type Change = fn(&mut Document);
        let changes: [(&str, Change); _] = [
            ("an image in screen colors", |d| {
                d.images.insert("screen".into(), rgb_pixel(255));
            }),
            ("a symbol", |d| {
                in_symbol(d, overprint);
            }),
            ("a pattern", |d| {
                in_pattern(d, overprint);
            }),
            ("a graph design", |d| {
                let art = Arc::new(overprint(d));
                d.graph_designs.push(GraphDesign { name: "Bar".into(), art });
            }),
            ("a composite font", |d| d.composite_fonts.push(CompositeFont::new("Mixed", "Inter", "Regular"))),
            ("a brush", |d| {
                in_brush(d, overprint);
            }),
        ];
        let accepted = changes.iter().filter(|(_, change)| {
            let mut flat = flat.clone();
            change(&mut flat);
            page.gives_plates(&flat)
        });
        assert_eq!(accepted.map(|(name, _)| *name).collect::<Vec<_>>(), [""; 0]);

        let (ink, plate) = plates[0];
        flat.images.insert("made".into(), ImageBlob::new("image/tiff", with_damaged_strips(&made.bytes, &[0])));
        assert_eq!(page.plate(&flat, plate, ink).err(), Some(PdfError::NoPlateMemory));
    }

    /// A job that is cancelled makes no page, and no plate from the page that it has.
    #[test]
    fn a_cancelled_job_makes_no_page_and_no_plate() {
        let mut d = document();
        let n = square(&mut d, Paint::solid(CYAN));
        add(&mut d, n);
        let set = separations();
        let job = planned(&d, &set);
        let page = ProcessPage::of(&job.doc, &set).unwrap().unwrap();
        let (ink, plate) = process_plates(&job)[0];
        let token = cancel::CancelToken::new();
        token.cancel();
        let stopped = cancel::scope(&token, None, || [ProcessPage::of(&job.doc, &set).err(), page.plate(page.art(), plate, ink).err()]);
        assert_eq!(stopped, [Some(PdfError::Cancelled), Some(PdfError::Cancelled)]);
    }

    #[test]
    fn a_plate_stops_converting_images_when_the_job_is_cancelled() {
        let image = ImageBlob::cmyk_tiff(&inks([10, 70, 140, 250])).unwrap();
        let images = [("first".to_owned(), image.clone()), ("second".to_owned(), image)];
        let token = cancel::CancelToken::new();
        let incoming = images.iter().map(|(key, blob)| (key, blob)).inspect(|(key, _)| {
            if key.as_str() == "second" {
                token.cancel();
            }
        });
        let mut plate = document();
        let stopped = cancel::scope(&token, None, || add_plate_images(&mut plate, "Cyan", incoming));
        assert_eq!(stopped, Err(PdfError::Cancelled));
        assert!(plate.images.contains_key("first"));
        assert!(!plate.images.contains_key("second"));
    }
}
