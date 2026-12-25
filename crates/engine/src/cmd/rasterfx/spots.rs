//! Document Raster Effects Settings › Preserve Spot Colors: the images of raster effects on art
//! painted with spot inks, each ink in an image of its own colorized with its swatch
//! ([`vectorcraft_doc::NodeExtras::colorize`]), multiplied over an image of the process colors.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use craft_image_codecs::{ChannelLayout, SampleType};
use serde_json::{Map, Value, json};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, Paint, cms};
use vectorcraft_doc::inks::{spot_color, visit_node_colors};
use vectorcraft_doc::placed_document::{MAX_PLACED_READS, ReadDocument};
use vectorcraft_doc::separated::MAX_PLATES;
use vectorcraft_doc::swatches::{node_paints, override_paints};
use vectorcraft_doc::symbol_overrides::root_shown;
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, Document, Effect, ImageBlob, Node, NodeKind, OpacityMask, RasterColorModel};
use vectorcraft_render::effects::{self, PixelFx, RasterFx};

use super::inks::{InkPixels, divided};

/// The most inks a DeviceN color space has in PDF and PostScript, which write an image with spot
/// plates in one.
const MAX_DEVICE_N: usize = 32;

/// The spot inks of art that flattening draws as an image.
pub(in crate::cmd) enum FlattenedSpots {
    None,
    /// Each prints on a plate of its own.
    Kept(Spots),
    /// They print in process inks: the art has raster effects, which keep none by the document's
    /// settings.
    Process(Spots),
    /// They print in process inks: the art has effects or blending modes that mix the inks, or too
    /// many inks.
    Mixed,
}

impl FlattenedSpots {
    /// The spot inks of `art` in `d` but those of `converted`, which print in process inks.
    pub(in crate::cmd) fn of(d: &Document, art: &Node, converted: &BTreeSet<String>) -> FlattenedSpots {
        let mut found = Found::default();
        if !found.visit(d, art, true) {
            // The visit stopped before it saw all of the art.
            return if paints_spots(d, art, converted) { FlattenedSpots::Mixed } else { FlattenedSpots::None };
        }
        let inks: Vec<String> = found.inks.into_iter().filter(|ink| !converted.contains(ink)).collect();
        if inks.is_empty() {
            return FlattenedSpots::None;
        }
        if inks.len() + cms::PROCESS_PLATES.len() > MAX_DEVICE_N {
            return FlattenedSpots::Mixed;
        }
        let look = &d.raster_effects;
        let kept = !found.raster_effects || (look.preserve_spot_colors && look.color_model == RasterColorModel::Document);
        let spots = Spots { inks, symbols: found.symbols, patterns: found.patterns };
        if kept { FlattenedSpots::Kept(spots) } else { FlattenedSpots::Process(spots) }
    }
}

/// Whether `art` of `d`, or a symbol, pattern, brush or placed document it draws, is painted in a
/// spot ink but those of `converted`.
fn paints_spots(d: &Document, art: &Node, converted: &BTreeSet<String>) -> bool {
    // The files placed in the art, and those placed in them.
    let mut files = vec![];
    let mut found = Drawn::new(d).paints_spots(art, converted, &mut files);
    let mut next = 0;
    while let Some(file) = files.get(next).filter(|_| !found).cloned() {
        found = Drawn::new(&file.doc).paints_spots(&file.art, converted, &mut files);
        next += 1;
    }
    found
}

/// The definitions of `doc` that art of it draws, each looked at once.
struct Drawn<'a> {
    doc: &'a Document,
    brushes: vectorcraft_brush::BrushLookup,
    symbols: BTreeSet<String>,
    patterns: BTreeSet<String>,
    /// Brushes by the placement they are from and their name.
    brushed: BTreeSet<(Option<Arc<str>>, Option<String>)>,
}

impl<'a> Drawn<'a> {
    fn new(doc: &'a Document) -> Self {
        Drawn { doc, brushes: Default::default(), symbols: BTreeSet::new(), patterns: BTreeSet::new(), brushed: BTreeSet::new() }
    }

    /// [`paints_spots`] without the files placed in `art`, which `files` gets.
    fn paints_spots(&mut self, art: &Node, converted: &BTreeSet<String>, files: &mut Vec<Arc<ReadDocument>>) -> bool {
        let mut waiting = vec![art.clone()];
        while let Some(mut art) = waiting.pop() {
            let mut found = false;
            visit_node_colors(&mut art, &mut |_, swatch, _, _| {
                found |= swatch.as_ref().is_some_and(|name| !converted.contains(name) && spot_color(self.doc, name).is_some());
            });
            if found {
                return true;
            }
            art.walk(&mut |n| {
                self.definitions(n, &mut waiting);
                if let NodeKind::PlacedDocument(p) = &n.kind
                    && files.len() < MAX_PLACED_READS
                    && let Some(read) = p.art_read(Some(self.doc)).0
                    && !files.iter().any(|f| Arc::ptr_eq(f, &read))
                {
                    files.push(read);
                }
            });
        }
        false
    }

    /// Adds the art of the symbols, patterns and brushes that `n` itself draws to `waiting`.
    fn definitions(&mut self, n: &Node, waiting: &mut Vec<Node>) {
        let symbols: Vec<&String> = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => vec![symbol],
            NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|a| &a.symbol).collect(),
            _ => vec![],
        };
        for name in symbols {
            if self.symbols.insert(name.clone()) {
                waiting.extend(self.doc.symbols.iter().find(|s| s.name == *name).map(|s| (*s.art).clone()));
            }
        }
        for p in node_paints(n).chain(override_paints(n)) {
            if let Paint::Pattern { pattern, .. } = p
                && self.patterns.insert(pattern.clone())
            {
                waiting.extend(self.doc.patterns.iter().find(|p| p.name == *pattern).into_iter().flat_map(|p| &p.art).map(|n| (**n).clone()));
            }
        }
        for item in &n.appearance.items {
            if let AppearanceItem::Stroke(l) = item
                && l.brush.is_some()
                && self.brushed.insert((l.brush_placement.clone(), l.brush.clone()))
                && let Some(brush) = self.brushes.stroke(self.doc, l)
            {
                waiting.extend(brush.art().into_iter().cloned());
            }
        }
    }
}

/// The spot inks some art is painted with.
pub(in crate::cmd) struct Spots {
    /// Their swatches' names: at least one, at most [`MAX_PLATES`].
    inks: Vec<String>,
    /// The symbols and patterns the art shows, by name.
    symbols: BTreeSet<String>,
    patterns: BTreeSet<String>,
}

impl Spots {
    /// The spot inks of `art` in `d`, when its raster effect images keep them: with Preserve Spot
    /// Colors and the document's color model, for art whose raster effects and blending modes treat
    /// every ink alike ([`keeps_inks`], [`blends_inks`]). `None` for other art and for art without
    /// spot inks.
    pub fn of(d: &Document, art: &Node) -> Option<Spots> {
        let look = &d.raster_effects;
        if !look.preserve_spot_colors || look.color_model != RasterColorModel::Document {
            return None;
        }
        let mut found = Found::default();
        found.visit(d, art, true).then_some(())?;
        let inks: Vec<String> = found.inks.into_iter().collect();
        (1..=MAX_PLATES).contains(&inks.len()).then_some(Spots { inks, symbols: found.symbols, patterns: found.patterns })
    }

    /// How many images the art's raster effects make at most: each ink's, the process colors' and
    /// the opacity mask's.
    pub fn images(&self) -> u32 {
        u32::try_from(self.inks.len()).unwrap_or(u32::MAX).saturating_add(2)
    }

    pub fn inks(&self) -> impl Iterator<Item = &str> {
        self.inks.iter().map(String::as_str)
    }

    /// `art` with `d`'s resources, as it prints on the plate of spot ink `ink`: black where the ink
    /// is solid, white where there is none.
    pub fn plate(&self, d: &Document, art: &Node, ink: &str) -> (Document, Node) {
        // Grays go to the plate as they are.
        let (mut out, art) = self.recolored(d, art, Some(ink));
        out.color_mode = ColorMode::Rgb;
        (out, art)
    }

    /// `art` with `d`'s resources, in its process colors: white where it is in a spot ink.
    pub fn process(&self, d: &Document, art: &Node) -> (Document, Node) {
        self.recolored(d, art, None)
    }

    fn recolored(&self, d: &Document, art: &Node, ink: Option<&str>) -> (Document, Node) {
        let (mut out, mut art) = (d.clone(), art.clone());
        let mut white = BTreeMap::new();
        for s in out.symbols.iter_mut().filter(|s| self.symbols.contains(&s.name)) {
            self.recolor(d, Arc::make_mut(&mut s.art), ink, &mut white);
        }
        for n in out.patterns.iter_mut().filter(|p| self.patterns.contains(&p.name)).flat_map(|p| &mut p.art) {
            self.recolor(d, Arc::make_mut(n), ink, &mut white);
        }
        self.recolor(d, &mut art, ink, &mut white);
        out.images.extend(white);
        (out, art)
    }

    /// Recolor `n` and its members as the plate of spot ink `ink`, or in process colors
    /// (`None`). `white` takes the images a plate shows in white (no ink), by key.
    fn recolor(&self, d: &Document, n: &mut Node, ink: Option<&str>, white: &mut BTreeMap<String, ImageBlob>) {
        let c = cms::active();
        visit_node_colors(n, &mut |color, swatch, tint, plates| {
            let name = swatch.as_deref();
            let spot = name.is_some_and(|s| self.inks.iter().any(|ink| ink == s));
            *color = match ink {
                Some(ink) => {
                    let amount = if name == Some(ink) || name == Some(REGISTRATION) { *tint } else { 0.0 };
                    let gray = if amount.is_finite() { 1.0 - amount.clamp(0.0, 1.0) } else { 1.0 };
                    let [r, g, b] = c.srgb_to_rgb([gray; 3]);
                    Color::Rgb { r, g, b }
                }
                // A gradient stop's process plates print with its spot tint.
                None if spot => plates.map_or(Color::WHITE, |[c, m, y, k]| Color::cmyk(c, m, y, k)),
                None => return,
            };
            (*swatch, *tint, *plates) = (None, 1.0, None);
        });
        if ink.is_some() {
            uncolor(d, n, white);
        }
    }
}

/// What [`Spots::of`] finds in some art.
#[derive(Default)]
struct Found {
    inks: BTreeSet<String>,
    symbols: BTreeSet<String>,
    patterns: BTreeSet<String>,
    /// Whether raster effects draw in the art.
    raster_effects: bool,
}

impl Found {
    /// Note the spot inks, symbols and patterns of `n` and what it shows. `false` when its raster
    /// effects can't be made ink by ink. The members of `n` follow it unless it is not the `top`.
    fn visit(&mut self, d: &Document, n: &Node, top: bool) -> bool {
        if top {
            // Every color of the art, members included.
            visit_node_colors(&mut n.clone(), &mut |_, swatch, _, _| {
                if let Some(name) = swatch.as_ref().filter(|s| spot_color(d, s).is_some()) {
                    self.inks.insert(name.clone());
                }
            });
        }
        if !n.visible || n.is_guide() {
            return true;
        }
        let e = n.extras();
        let own = blends_inks(n.blend)
            && e.color_mask.is_none()
            && e.mask.as_ref().is_none_or(|m| plain(&m.art))
            && self.effects(&n.appearance.effects)
            && n.appearance.items.iter().all(|i| self.item(d, i));
        let shown = own
            && match &n.kind {
                NodeKind::PlacedDocument(_) => false,
                NodeKind::Text(t) => {
                    n.type_path_shape().is_none_or(|frame| self.visit(d, &frame, false))
                        && t.runs.iter().all(|r| self.paint(d, &r.style.fill) && self.paint(d, &r.style.stroke))
                }
                NodeKind::SymbolInstance { symbol, .. } => {
                    e.symbol_overrides
                        .iter()
                        .all(|o| o.blend.is_none_or(blends_inks) && [&o.fill, &o.stroke].into_iter().flatten().all(|p| self.paint(d, p)))
                        && (!self.symbols.insert(symbol.clone())
                            || d.symbols.iter().find(|s| s.name == *symbol).is_none_or(|s| self.visit(d, &root_shown(&s.art), true)))
                }
                _ => true,
            };
        shown && n.children().is_none_or(|ch| ch.iter().all(|c| self.visit(d, c, false)))
    }

    fn item(&mut self, d: &Document, item: &AppearanceItem) -> bool {
        if !effects::paints(item) {
            return true;
        }
        let (blend, brushed) = match item {
            AppearanceItem::Fill(l) => (l.blend, false),
            AppearanceItem::Stroke(l) => (l.blend, l.brush.is_some()),
        };
        // A brush's art has colors of its own.
        !brushed && blends_inks(blend) && self.effects(item.effects()) && self.paint(d, item.paint())
    }

    /// Whether all of `effects` treat every ink alike ([`keeps_inks`]).
    fn effects(&mut self, effects: &[Effect]) -> bool {
        self.raster_effects |= effects.iter().any(|e| e.visible && effects::is_raster(&e.id));
        effects.iter().all(keeps_inks)
    }

    fn paint(&mut self, d: &Document, p: &Paint) -> bool {
        let Paint::Pattern { pattern, .. } = p else { return true };
        !self.patterns.insert(pattern.clone())
            || d.patterns.iter().find(|p| p.name == *pattern).is_none_or(|p| p.art.iter().all(|n| self.visit(d, n, true)))
    }
}

/// Is opacity mask art `n` free of the document's symbols, patterns and brushes? Plates recolor
/// those, which would change the mask.
fn plain(n: &Node) -> bool {
    let mut plain = true;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
        plain &= !matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
            && !vectorcraft_doc::swatches::node_paints(n).any(|p| matches!(p, Paint::Pattern { .. }))
            && !n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(l) if l.brush.is_some()));
    });
    plain
}

/// Does blending mode `mode` work with the white that replaces colors absent from a plate?
/// Normal knocks out the ink below; Multiply, Darken and Color Burn leave it there. Other modes
/// either change that ink or combine channels, so their art falls back to process colors.
pub(in crate::cmd) fn blends_inks(mode: BlendMode) -> bool {
    matches!(mode, BlendMode::Normal | BlendMode::Multiply | BlendMode::Darken | BlendMode::ColorBurn)
}

/// Does effect `e` treat every ink alike? Those that move geometry, shadows, glows, Feather,
/// nonlinear Gaussian Blur, Radial Blur, and Rasterize in the document's color model do. Linear
/// Gaussian Blur, the other raster effects, 3D and color adjustments work on the mixed colors.
fn keeps_inks(e: &Effect) -> bool {
    if !e.visible || effects::is_geometry(&e.id) {
        return !e.visible || vectorcraft_plugins::effect::plugin_id(&e.id).is_none();
    }
    effects::is_raster(&e.id)
        && effects::raster_effects(std::slice::from_ref(e)).iter().all(|fx| match fx {
            RasterFx::Feather { .. } | RasterFx::Pixel(PixelFx::RadialBlur { .. }) => true,
            RasterFx::GaussianBlur { linear, .. } => !linear,
            RasterFx::Rasterize(r) => r.color_model == RasterColorModel::Document,
            RasterFx::Pixel(_) => false,
            shadow_or_glow => shadow_or_glow.mode().is_none_or(blends_inks),
        })
}

/// Make the shadows, glows and images of `n` and its members leave no ink on a spot plate.
fn uncolor(d: &Document, n: &mut Node, white: &mut BTreeMap<String, ImageBlob>) {
    uncolor_appearance(&mut n.appearance);
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(frame) = &mut t.type_path_paint
    {
        uncolor_appearance(frame);
    }
    let colorized = n.extras().colorize.as_deref().and_then(Paint::color).is_some()
        && match &n.kind {
            NodeKind::Image(im) => d.image_blob(im).is_some_and(ImageBlob::takes_colorize),
            _ => false,
        };
    if let NodeKind::Image(im) = &mut n.kind
        && !colorized
    {
        // Match the renderer's source, including pixels carried by the image itself.
        let source = d.image_blob(im);
        let key = format!("{}\u{0}white", source.map_or_else(|| im.key.clone(), ImageBlob::content_key));
        let blank = white.get(&key).cloned().or_else(|| source?.map_rgb(|_| [255; 3]));
        // One that is white already, or can't be decoded, stays as it is.
        if let Some(blank) = blank {
            white.insert(key.clone(), blank);
            im.key = key;
            im.pixels = None;
        }
        n.extras_mut().colorize = None;
    }
    for c in n.children_mut().into_iter().flatten() {
        uncolor(d, Arc::make_mut(c), white);
    }
}

fn uncolor_appearance(appearance: &mut Appearance) {
    appearance.effects.iter_mut().for_each(uncolor_effect);
    for item in &mut appearance.items {
        item.effects_mut().iter_mut().for_each(uncolor_effect);
    }
}

/// A shadow or glow in white; a Darkness shadow in the object's own ink, with no black added.
fn uncolor_effect(e: &mut Effect) {
    if !matches!(e.id.as_str(), "stylize.dropShadow" | "stylize.innerGlow" | "stylize.outerGlow") {
        return;
    }
    if !e.params.is_object() {
        e.params = Value::Object(Map::new());
    }
    e.params["color"] = json!("#ffffff");
    if e.id == "stylize.dropShadow" {
        e.params["darkness"] = json!(0.0);
    }
}

/// How much spot ink each pixel of a plate rendered as premultiplied RGBA8 holds.
pub(in crate::cmd) fn coverage(plate: &[u8]) -> Vec<u8> {
    plate.as_chunks::<4>().0.iter().map(|p| p[3].saturating_sub(p[0])).collect()
}

/// The process colors under the spot inks of [`group`].
pub(super) enum Process {
    /// Straight RGBA8, with the number of pixels a row.
    Rgba(Vec<u8>, u32),
    /// Ink amounts, in a CMYK document.
    Inks(InkPixels),
}

impl Process {
    /// Width and height; `None` for a size that isn't one.
    fn size(&self) -> Option<(u32, u32)> {
        match self {
            Self::Rgba(px, width) => Some((*width, u32::try_from(px.len() / 4).ok()?.checked_div(*width)?)),
            Self::Inks(px) => Some(px.size()),
        }
    }

    fn alpha(&self) -> Vec<u8> {
        match self {
            Self::Rgba(px, _) => px.as_chunks::<4>().0.iter().map(|p| p[3]).collect(),
            Self::Inks(px) => px.alpha().to_vec(),
        }
    }

    /// Do they leave no process ink, but for a rounding error?
    fn is_blank(&self) -> bool {
        match self {
            Self::Rgba(px, _) => px.as_chunks::<4>().0.iter().all(|p| {
                let a = u32::from(p[3]);
                p[..3].iter().all(|v| u32::from(*v) * a / 255 + 2 >= a)
            }),
            Self::Inks(px) => px.is_blank(),
        }
    }
}

/// The images of raster effects that keep spot inks, as a group: the process colors at the bottom,
/// then each ink of `plates` (its name and [`coverage`]) multiplied over them. Art in one solid ink
/// only needs that ink's image. Where the art is see-through, the images are opaque and an opacity
/// mask holds the art's alpha: multiplied over the process colors alone, an ink leaves what is below
/// the art as it is. `place` makes the image node of the pixels it is given. `None` when no plate
/// holds any ink or an image can't be made.
pub(super) fn group(
    d: &mut Document,
    process: &Process,
    mut plates: Vec<(String, Vec<u8>)>,
    place: &dyn Fn(&mut Document, ImageBlob) -> Node,
) -> Option<Node> {
    plates.retain(|(_, cover)| cover.iter().any(|c| *c > 0));
    let (width, height) = process.size()?;
    let alpha = process.alpha();
    let image = |layout: ChannelLayout, data: Vec<u8>| -> Option<ImageBlob> {
        let img = craft_image_codecs::Image::from_raw(width, height, layout, SampleType::U8, data).ok()?;
        craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).ok().map(ImageBlob::png)
    };
    let alone = match &plates[..] {
        [] => return None,
        // Nothing but that ink, solid wherever the art is: no process ink, and no paper white to
        // knock out what is below.
        [(_, cover)] => process.is_blank() && alpha.iter().zip(cover).all(|(a, c)| u32::from(*c) + 2 >= u32::from(*a)),
        _ => false,
    };
    let mut children = vec![];
    if !alone {
        // Where there is no art the mask shows nothing; paper white there keeps the edges of a
        // smoothed image free of color.
        let blob = match process {
            Process::Rgba(px, _) => {
                let opaque = px.as_chunks::<4>().0.iter().flat_map(|p| if p[3] == 0 { [255; 3] } else { [p[0], p[1], p[2]] }).collect();
                image(ChannelLayout::Rgb, opaque)?
            }
            Process::Inks(px) => px.image()?,
        };
        children.push(Arc::new(place(d, blob)));
    }
    for (name, cover) in plates {
        let color = spot_color(d, &name)?;
        let data = cover.iter().zip(&alpha).flat_map(|(c, a)| [0, if alone { *c } else { divided(*c, *a) }]).collect();
        let mut node = place(d, image(ChannelLayout::GrayA, data)?);
        colorize(&mut node, &Paint::Solid { color, swatch: Some(name), tint: 1.0 });
        if !alone {
            node.blend = BlendMode::Multiply;
        }
        children.push(Arc::new(node));
    }
    let mut images = Node::group(d.alloc_id(), children);
    if !alone && alpha.iter().any(|a| *a < 255) {
        let mask = place(d, image(ChannelLayout::Gray, alpha)?);
        images.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        // The object that takes the group's members keeps a mask of its own.
        images = Node::group(d.alloc_id(), vec![Arc::new(images)]);
    }
    Some(images)
}

/// Colorize `n`, an image or a clip group of one, with `paint`.
fn colorize(n: &mut Node, paint: &Paint) {
    if matches!(n.kind, NodeKind::Image(_)) {
        n.extras_mut().colorize = Some(Box::new(paint.clone()));
    }
    for c in n.children_mut().into_iter().flatten() {
        colorize(Arc::make_mut(c), paint);
    }
}

#[cfg(test)]
mod tests;
