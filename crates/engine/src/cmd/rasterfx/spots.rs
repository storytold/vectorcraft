//! Document Raster Effects Settings › Preserve Spot Colors: the images of raster effects on art
//! painted with spot inks, each ink in an image of its own colorized with its swatch
//! ([`vectorcraft_doc::NodeExtras::colorize`]), multiplied over an image of the process colors.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use craft_image_codecs::{ChannelLayout, SampleType};
use serde_json::{Map, Value, json};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, GradientKind, Paint, cms};
use vectorcraft_doc::inks::{StopPlates, spot_color, tree_blends_on_spot_ink, visit_node_colors};
use vectorcraft_doc::live::GradientMesh;
use vectorcraft_doc::overprint::DiscardWhite;
use vectorcraft_doc::separated::MAX_PLATES;
use vectorcraft_doc::symbol_overrides::root_shown;
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, Document, Effect, ImageBlob, Node, NodeKind, OpacityMask, RasterColorModel};
use vectorcraft_render::effects::{self, PixelFx, RasterFx};

use repainted::{Stain, copy_symbols};

mod repainted;

/// The spot inks some art is painted with.
pub(super) struct Spots {
    /// Their swatches' names: at least one, at most [`MAX_PLATES`].
    inks: Vec<String>,
    /// The symbols and patterns the art shows, by name.
    symbols: BTreeSet<String>,
    patterns: BTreeSet<String>,
    /// Whether the art has a mode that [`blends_inks`] refuses: its process image then differs from
    /// what the art shows without its plates.
    pub needs_plates: bool,
    /// Discard White Overprint for art that overprints, in a job that prints every ink on a plate of
    /// its own: its images show the overprints ([`Self::overprints`]).
    overprints: Option<DiscardWhite>,
}

impl Spots {
    /// The spot inks of `art` in `d`, when its raster effect images keep them: with Preserve Spot
    /// Colors and the document's color model, for art whose raster effects and blending modes treat
    /// every ink alike ([`keeps_inks`], [`blends_inks`]). `None` for other art and for art without
    /// spot inks.
    pub fn of(d: &Document, art: &Node) -> Option<Spots> {
        Self::for_plates(d, art, None)
    }

    /// [`Self::of`] for a job that prints the spot inks named in `separate` on plates of their own.
    /// Art whose spot inks are all among them keeps them whatever its blending modes: the plates of
    /// spot inks are drawn with the modes that spot inks blend with ([`BlendMode::on_spot_ink`]), and
    /// the process colors with the art's. The images then also show the overprints of the art
    /// ([`Self::overprints`]).
    pub fn for_plates(d: &Document, art: &Node, separate: Option<&BTreeSet<String>>) -> Option<Spots> {
        let look = &d.raster_effects;
        if !look.preserve_spot_colors || look.color_model != RasterColorModel::Document {
            return None;
        }
        let mut found = Found { any_mode: separate.is_some_and(|s| !s.is_empty()), ..Default::default() };
        found.visit(d, art, true).then_some(())?;
        let separate = separate.filter(|s| found.inks.is_subset(s));
        if found.needs_plates && separate.is_none() {
            return None;
        }
        let overprints = separate.filter(|_| found.overprints).map(|s| DiscardWhite::printing(d, |name| s.contains(name)));
        let Found { inks, symbols, patterns, needs_plates, .. } = found;
        let inks: Vec<String> = inks.into_iter().collect();
        (1..=MAX_PLATES).contains(&inks.len()).then_some(Spots { inks, symbols, patterns, needs_plates, overprints })
    }

    /// Whether the documents of [`Self::plate`] and [`Self::process`] are drawn as Overprint Preview
    /// draws them. Overprinting paint then leaves the ink below it on a spot plate, where only a solid
    /// tint of that ink replaces it, and the process colors below it when it has no process ink.
    pub fn overprints(&self) -> bool {
        self.overprints.is_some()
    }

    /// Whether the process image differs from what the art shows drawn at once, so that it stays
    /// where no plate holds any ink.
    pub fn keeps_process(&self) -> bool {
        self.needs_plates || self.overprints()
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
        // Whether a color overprints depends on the paint it shows.
        let copies = if self.overprints() { copy_symbols(d, self, &mut out, &mut art) } else { BTreeMap::new() };
        let mut white = BTreeMap::new();
        let mut change = |n: &mut Node, stain: Option<&Stain>| {
            if let Some(discard_white) = &self.overprints {
                keep_overprints(n, &|p, place| {
                    let shown = Stain::mixed(stain.filter(|_| place == Place::Row), p);
                    !shown.iter().all(|p| discard_white.discards(p))
                        && match ink {
                            Some(ink) => place == Place::Image || !shown.iter().any(|p| solid_in_ink(p, ink)),
                            None => shown.iter().all(|p| no_process_ink(d, p, discard_white)),
                        }
                });
            }
            recolor(d, n, ink, &mut white);
        };
        for s in &mut out.symbols {
            let copy = copies.get(&s.name);
            if copy.is_some() || self.symbols.contains(&s.name) {
                change(Arc::make_mut(&mut s.art), copy.and_then(Option::as_ref));
            }
        }
        for n in out.patterns.iter_mut().filter(|p| self.patterns.contains(&p.name)).flat_map(|p| &mut p.art) {
            change(Arc::make_mut(n), None);
        }
        change(&mut art, None);
        if self.overprints.is_some() {
            // The setting has been applied to the art's own colors: white is now where an ink is absent.
            out.setup.discard_white_overprint = false;
        }
        out.images.extend(white);
        (out, art)
    }
}

/// What [`Spots::of`] finds in some art.
#[derive(Default)]
struct Found {
    inks: BTreeSet<String>,
    symbols: BTreeSet<String>,
    patterns: BTreeSet<String>,
    /// Whether modes that [`blends_inks`] refuses are taken, noting in `needs_plates` that there is
    /// one: they work only where every spot ink prints on a plate of its own.
    any_mode: bool,
    needs_plates: bool,
    /// Whether a fill, stroke, character or image color overprints.
    overprints: bool,
}

impl Found {
    /// Can art that blends with `mode` be made ink by ink?
    fn takes(&mut self, mode: BlendMode) -> bool {
        let every_job = blends_inks(mode);
        self.needs_plates |= !every_job;
        every_job || self.any_mode
    }

    /// Can art with `effects` be made ink by ink ([`keeps_inks`])?
    fn takes_effects(&mut self, effects: &[Effect]) -> bool {
        effects.iter().all(|e| keeps_inks(e, &mut |mode| self.takes(mode)))
    }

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
            self.overprints |= n.has_overprint();
        }
        if !n.visible || n.is_guide() {
            return true;
        }
        let e = n.extras();
        let own = self.takes(n.blend)
            && e.color_mask.is_none()
            && e.mask.as_ref().is_none_or(|m| plain(&m.art))
            && self.takes_effects(&n.appearance.effects)
            && n.appearance.items.iter().all(|i| self.item(d, i));
        let shown = own
            && match &n.kind {
                NodeKind::PlacedDocument(_) => false,
                NodeKind::Text(t) => {
                    self.overprints |= t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke);
                    n.type_path_shape().is_none_or(|frame| self.visit(d, &frame, false))
                        && t.runs.iter().all(|r| self.paint(d, &r.style.fill) && self.paint(d, &r.style.stroke))
                }
                NodeKind::SymbolInstance { symbol, .. } => {
                    e.symbol_overrides
                        .iter()
                        .all(|o| o.blend.is_none_or(|mode| self.takes(mode)) && [&o.fill, &o.stroke].into_iter().flatten().all(|p| self.paint(d, p)))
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
            AppearanceItem::Fill(l) => {
                if let Some((corners, _)) = l.mesh_inks.as_ref().and_then(|inks| inks.of(&l.paint)) {
                    self.inks.extend(
                        corners
                            .iter()
                            .filter_map(|(_, swatch, tint)| swatch.as_ref().filter(|name| *tint > 0.0 && spot_color(d, name).is_some()).cloned()),
                    );
                }
                (l.blend, false)
            }
            AppearanceItem::Stroke(l) => (l.blend, l.brush.is_some()),
        };
        // A brush's art has colors of its own.
        !brushed && self.takes(blend) && self.takes_effects(item.effects()) && self.paint(d, item.paint())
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
/// either change that ink or combine channels, so their art falls back to process colors, except
/// where its spot inks print on plates of their own ([`Spots::for_plates`]).
fn blends_inks(mode: BlendMode) -> bool {
    matches!(mode, BlendMode::Normal | BlendMode::Multiply | BlendMode::Darken | BlendMode::ColorBurn)
}

/// Does effect `e` treat every ink alike? Those that move geometry, shadows, glows, Feather,
/// nonlinear Gaussian Blur, Radial Blur, and Rasterize in the document's color model do. Linear
/// Gaussian Blur, the other raster effects, 3D and color adjustments work on the mixed colors.
/// `takes` says whether the mode of a shadow or glow is one the images can be made with.
fn keeps_inks(e: &Effect, takes: &mut dyn FnMut(BlendMode) -> bool) -> bool {
    if !e.visible || effects::is_geometry(&e.id) {
        return !e.visible || vectorcraft_plugins::effect::plugin_id(&e.id).is_none();
    }
    effects::is_raster(&e.id)
        && effects::raster_effects(std::slice::from_ref(e)).iter().all(|fx| match fx {
            RasterFx::Feather { .. } | RasterFx::Pixel(PixelFx::RadialBlur { .. }) => true,
            RasterFx::GaussianBlur { linear, .. } => !linear,
            RasterFx::Rasterize(r) => r.color_model == RasterColorModel::Document,
            RasterFx::Pixel(_) => false,
            shadow_or_glow => shadow_or_glow.mode().is_none_or(&mut *takes),
        })
}

/// Whether paint `p` is a solid tint of spot ink `ink` above 0%, which covers all it paints.
fn solid_in_ink(p: &Paint, ink: &str) -> bool {
    matches!(p, Paint::Solid { swatch: Some(name), tint, .. } if (name == ink || name == REGISTRATION) && *tint > 0.0)
}

/// Whether paint `p` puts down no process ink: a solid color or a gradient in spot inks of `d`, or
/// paper white.
fn no_process_ink(d: &Document, p: &Paint, discard_white: &DiscardWhite) -> bool {
    match p {
        Paint::Solid { swatch, .. } => swatch.as_deref().is_some_and(|name| spot_color(d, name).is_some()) || discard_white.paper_white(p),
        Paint::Gradient(g) if g.gradient.kind != GradientKind::Freeform && !g.gradient.stops.is_empty() => g.gradient.stops.iter().all(|s| {
            let solid = Paint::Solid { color: s.color, swatch: s.swatch.clone(), tint: s.tint };
            s.plates.is_none_or(|p| p.iter().all(|v| *v <= 0.0)) && no_process_ink(d, &solid, discard_white)
        }),
        _ => false,
    }
}

/// Where [`keep_overprints`] finds a paint.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// A fill, stroke or character, which a symbol instance's stain changes.
    Row,
    /// A fill or stroke of an area type frame or a type path.
    Frame,
    /// The color of an image.
    Image,
}

/// Stop the fills, strokes, characters and image colors of `n` and its members overprinting where
/// `keeps` refuses their paint. Those in opacity masks all stop, as a mask draws without overprints.
fn keep_overprints(n: &mut Node, keeps: &dyn Fn(&Paint, Place) -> bool) {
    let frame = match &mut n.kind {
        NodeKind::Text(t) => {
            for r in &mut t.runs {
                r.style.overprint_fill &= keeps(&r.style.fill, Place::Row);
                r.style.overprint_stroke &= keeps(&r.style.stroke, Place::Row);
            }
            t.type_path_paint.as_deref_mut()
        }
        _ => None,
    };
    let rows = n.appearance.items.iter_mut().map(|item| (item, Place::Row));
    for (item, place) in rows.chain(frame.into_iter().flat_map(|a| &mut a.items).map(|item| (item, Place::Frame))) {
        let kept = keeps(item.paint(), place);
        *item.overprint_mut() &= kept;
    }
    if n.colorize_overprints() && !n.extras().colorize.as_deref().is_some_and(|p| keeps(p, Place::Image)) {
        n.extras_mut().colorize_overprint = false;
    }
    if n.extras().mask.is_some()
        && let Some(mask) = &mut n.extras_mut().mask
    {
        keep_overprints(Arc::make_mut(&mut mask.art), &|_, _| false);
    }
    for c in n.children_mut().into_iter().flatten() {
        keep_overprints(Arc::make_mut(c), keeps);
    }
}

/// Recolor `n` and its members as the plate of spot ink `ink`, or in process colors
/// (`None`). `white` takes the images a plate shows in white (no ink), by key.
fn recolor(d: &Document, n: &mut Node, ink: Option<&str>, white: &mut BTreeMap<String, ImageBlob>) {
    recolor_mesh_pieces(d, n, ink);
    let c = cms::active();
    visit_node_colors(n, &mut |color, swatch, tint, plates| {
        let name = swatch.as_deref();
        *color = match ink {
            Some(ink) => {
                let gray = 1.0 - plate_amount(d, ink, name, *tint);
                let [r, g, b] = c.srgb_to_rgb([gray; 3]);
                Color::Rgb { r, g, b }
            }
            None => {
                let Some(process) = process_for_spot(d, name, *plates) else { return };
                process
            }
        };
        (*swatch, *tint, *plates) = (None, 1.0, None);
    });
    if ink.is_some() {
        uncolor(d, n, white);
        // Changes no mode that `blends_inks` takes.
        tree_blends_on_spot_ink(n);
    }
}

/// How much of spot ink `ink` a color linked to `name` at `tint` prints, 0..1.
fn plate_amount(d: &Document, ink: &str, name: Option<&str>, tint: f32) -> f32 {
    let prints = name == Some(REGISTRATION) || (name == Some(ink) && spot_color(d, ink).is_some());
    if prints && tint.is_finite() { tint.clamp(0.0, 1.0) } else { 0.0 }
}

/// The process colors of a color linked to spot ink `name`: a gradient stop's `plates`, which print
/// with its tint, or none. `None` for another color, which stays as it is.
fn process_for_spot(d: &Document, name: Option<&str>, plates: StopPlates) -> Option<Color> {
    spot_color(d, name?)?;
    Some(plates.map_or(Color::WHITE, |[c, m, y, k]| Color::cmyk(c, m, y, k)))
}

/// [`recolor`] the pieces of `n` and its members that mix inks ([`vectorcraft_doc::FillLayer::mesh_inks`])
/// by the inks at the corners of their mesh patch.
fn recolor_mesh_pieces(d: &Document, n: &mut Node, ink: Option<&str>) {
    for item in &mut n.appearance.items {
        let AppearanceItem::Fill(fill) = item else { continue };
        let Some(inks) = fill.mesh_inks.take() else { continue };
        let Some((corners, weights)) = inks.of(&fill.paint) else { continue };
        fill.paint = if let Some(ink) = ink {
            let tint = corners.iter().zip(weights).map(|((_, name, tint), w)| plate_amount(d, ink, name.as_deref(), *tint) * w).sum();
            // Registration carries the mixed coverage through the regular plate recolor.
            Paint::Solid { color: Color::BLACK, swatch: Some(REGISTRATION.into()), tint }
        } else {
            let colors = corners.each_ref().map(|(color, name, tint)| {
                let name = name.as_deref();
                process_for_spot(d, name, None).map_or((*color, name, *tint), |color| (color, None, 1.0))
            });
            Paint::solid(GradientMesh::mix_colors(colors, weights.map(f64::from)).0)
        };
    }
    for child in n.children_mut().into_iter().flatten() {
        recolor_mesh_pieces(d, Arc::make_mut(child), ink);
    }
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
pub(super) fn coverage(plate: &[u8]) -> Vec<u8> {
    plate.as_chunks::<4>().0.iter().map(|p| p[3].saturating_sub(p[0])).collect()
}

/// The images of raster effects that keep spot inks, as a group: the process colors (`pixels`,
/// straight RGBA8, `width` pixels a row) at the bottom, then each ink of `plates` (its name and
/// [`coverage`]) multiplied over them. Art in one solid ink only needs that ink's image. Where the
/// art is see-through, the images are opaque and an opacity mask holds the art's alpha: multiplied
/// over the process colors alone, an ink leaves what is below the art as it is. `place` makes the
/// image node of the pixels it is given. Where no plate holds any ink, the process colors alone when
/// `keeps_process`, for art that looks different when drawn at once ([`Spots::keeps_process`]), else
/// `None`. `None` too when an image can't be made.
pub(super) fn group(
    d: &mut Document,
    (pixels, width): (&[u8], u32),
    mut plates: Vec<(String, Vec<u8>)>,
    keeps_process: bool,
    place: &dyn Fn(&mut Document, ImageBlob) -> Node,
) -> Option<Node> {
    plates.retain(|(_, cover)| cover.iter().any(|c| *c > 0));
    let px = pixels.as_chunks::<4>().0;
    let height = u32::try_from(px.len()).ok()?.checked_div(width)?;
    let image = |layout: ChannelLayout, data: Vec<u8>| -> Option<ImageBlob> {
        let img = craft_image_codecs::Image::from_raw(width, height, layout, SampleType::U8, data).ok()?;
        craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).ok().map(ImageBlob::png)
    };
    let alone = match &plates[..] {
        [] if !keeps_process => return None,
        // Nothing but that ink, solid wherever the art is: no process ink, and no paper white to
        // knock out what is below.
        [(_, cover)] => px.iter().zip(cover).all(|(p, c)| {
            let a = u32::from(p[3]);
            p[..3].iter().all(|v| u32::from(*v) * a / 255 + 2 >= a) && u32::from(*c) + 2 >= a
        }),
        _ => false,
    };
    let mut children = vec![];
    if !alone {
        // Where there is no art the mask shows nothing; white keeps the edges of a smoothed image
        // free of color.
        let process = px.iter().flat_map(|p| if p[3] == 0 { [255; 3] } else { [p[0], p[1], p[2]] }).collect();
        children.push(Arc::new(place(d, image(ChannelLayout::Rgb, process)?)));
    }
    for (name, cover) in plates {
        let color = spot_color(d, &name)?;
        let data = cover.iter().zip(px).flat_map(|(c, p)| [0, if alone { *c } else { share(*c, p[3]) }]).collect();
        let mut node = place(d, image(ChannelLayout::GrayA, data)?);
        colorize(&mut node, &Paint::Solid { color, swatch: Some(name), tint: 1.0 });
        if !alone {
            node.blend = BlendMode::Multiply;
        }
        children.push(Arc::new(node));
    }
    let mut images = Node::group(d.alloc_id(), children);
    if !alone && px.iter().any(|p| p[3] < 255) {
        let mask = place(d, image(ChannelLayout::Gray, px.iter().map(|p| p[3]).collect())?);
        images.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
        // The object that takes the group's members keeps a mask of its own.
        images = Node::group(d.alloc_id(), vec![Arc::new(images)]);
    }
    Some(images)
}

/// How much of `cover` the part of a pixel that `alpha` covers holds.
fn share(cover: u8, alpha: u8) -> u8 {
    let (c, a) = (u32::from(cover), u32::from(alpha));
    (c * 255 + a / 2).checked_div(a).map_or(0, |v| v.min(255) as u8)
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
