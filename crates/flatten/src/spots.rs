//! Document Raster Effects Settings › Preserve Spot Colors: the images of raster effects on art
//! painted with spot inks, each ink in an image of its own colorized with its swatch
//! ([`vectorcraft_doc::NodeExtras::colorize`]), multiplied over an image of the process colors.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use craft_image_codecs::{ChannelLayout, SampleType};
use serde_json::{Map, Value, json};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientMethod, GradientStop, Paint, cms};
use vectorcraft_doc::cmyk::Inks;
use vectorcraft_doc::inks::{StopPlates, spot_color, tree_blends_on_spot_ink, visit_node_colors};
use vectorcraft_doc::live::GradientMesh;
use vectorcraft_doc::overprint::DiscardWhite;
use vectorcraft_doc::placed_document::{MAX_PLACED_READS, ReadDocument};
use vectorcraft_doc::separated::MAX_PLATES;
use vectorcraft_doc::swatches::{node_paints, override_paints};
use vectorcraft_doc::symbol_overrides::root_shown;
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, Document, Effect, ImageBlob, Node, NodeKind, OpacityMask, RasterColorModel};
use vectorcraft_render::effects::{self, PixelFx, RasterFx};

use repainted::{Stain, copy_symbols};

use crate::inks::{InkPixels, divided};

mod repainted;

/// The most inks a DeviceN color space has in PDF and PostScript, which write an image with spot
/// plates in one.
const MAX_DEVICE_N: usize = 32;

/// The spot inks of art that flattening draws as an image.
pub enum FlattenedSpots {
    None,
    /// Each prints on a plate of its own.
    Kept(Spots),
    /// They print in process inks: the art has raster effects, which keep none by the document's
    /// settings.
    Process(Spots),
    /// They print in process inks: the art has effects, blending modes or gradients around the hue
    /// wheel that mix the inks, an image whose plates can't be read, or too many inks.
    Mixed,
}

impl FlattenedSpots {
    /// The spot inks of `art` in `d`, the spot plates of its images included, but those of
    /// `converted`, which print in process inks.
    pub fn of(d: &Document, art: &Node, converted: &BTreeSet<String>) -> FlattenedSpots {
        let mut found = Found { converted: Some(converted), ..Default::default() };
        if !found.visit(d, art, true) {
            // The visit stopped before it saw all of the art.
            return if paints_spots(d, art, converted) { FlattenedSpots::Mixed } else { FlattenedSpots::None };
        }
        let (mut inks, mut shared) = (Vec::<String>::new(), BTreeMap::new());
        for ink in found.inks.into_iter().filter(|ink| !converted.contains(ink)) {
            let plate = inks.iter().find(|other| same_placed_ink(d, other, &ink)).cloned();
            if let Some(plate) = plate {
                shared.insert(ink, plate);
            } else {
                inks.push(ink);
                if inks.len() + cms::PROCESS_PLATES.len() > MAX_DEVICE_N {
                    return FlattenedSpots::Mixed;
                }
            }
        }
        if inks.is_empty() {
            return FlattenedSpots::None;
        }
        let look = &d.raster_effects;
        let kept = !found.raster_effects || (look.preserve_spot_colors && look.color_model == RasterColorModel::Document);
        let (symbols, patterns) = (found.symbols, found.patterns);
        let spots = Spots { inks, shared, symbols, patterns, needs_plates: false, overprints: None, image_plates: true };
        if kept { FlattenedSpots::Kept(spots) } else { FlattenedSpots::Process(spots) }
    }

    /// These inks with plates that show the overprints of the art, as [`Spots::overprints`] says.
    pub fn overprinting(mut self, overprints: Option<DiscardWhite>) -> Self {
        if let Self::Kept(spots) | Self::Process(spots) = &mut self {
            spots.overprints = overprints;
        }
        self
    }
}

/// Whether `a` and `b` are the private names ([`Document::private_placed_swatches`]) of one spot ink
/// that two files placed in `d` define in the same way: it has one plate, so the art of both blends
/// on it. An ink that `d` defines in that way too has the name it has in `d`.
fn same_placed_ink(d: &Document, a: &str, b: &str) -> bool {
    let placed = d.private_placed_swatches();
    placed.get(a).zip(placed.get(b)).is_some_and(|(a, b)| a == b) && spot_color(d, a) == spot_color(d, b)
}

/// Whether `art` of `d`, or a symbol, pattern, brush or placed document it draws, is painted in a
/// spot ink but those of `converted`, or shows an image with a plate of one.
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
                found = found || plate_inks(self.doc, n).0.iter().any(|ink| !converted.contains(ink));
                self.definitions(n, &mut waiting);
                if let NodeKind::PlacedDocument(p) = &n.kind
                    && files.len() < MAX_PLACED_READS
                    && let Some(read) = p.art_read(Some(self.doc)).0
                    && !files.iter().any(|f| Arc::ptr_eq(f, &read))
                {
                    files.push(read);
                }
            });
            if found {
                return true;
            }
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
pub struct Spots {
    /// Their swatches' names: at least one, at most [`MAX_PLATES`].
    pub inks: Vec<String>,
    /// The other names of those inks, with the name among `inks` whose plate each prints on
    /// ([`same_placed_ink`]).
    pub shared: BTreeMap<String, String>,
    /// The symbols and patterns the art shows, by name.
    pub symbols: BTreeSet<String>,
    pub patterns: BTreeSet<String>,
    /// Whether the art has a mode that [`blends_inks`] refuses: its process image then differs from
    /// what the art shows without its plates.
    pub needs_plates: bool,
    /// Discard White Overprint for art that overprints, in a job that prints every ink on a plate of
    /// its own: its images show the overprints ([`Self::overprints`]).
    pub overprints: Option<DiscardWhite>,
    /// Whether images print their own spot plates in these inks, or their composite colors.
    pub image_plates: bool,
}

impl Spots {
    /// The spot inks of `art` in `d`, when its raster effect images keep them: with Preserve Spot
    /// Colors and the document's color model, for art whose raster effects, blending modes and
    /// gradients treat every ink alike ([`keeps_inks`], [`blends_inks`], [`Found::mixes_hues`]).
    /// `None` for other art and for art without spot inks.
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
        (1..=MAX_PLATES).contains(&inks.len()).then_some(Spots {
            inks,
            shared: BTreeMap::new(),
            symbols,
            patterns,
            needs_plates,
            overprints,
            image_plates: false,
        })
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
        let mut images = BTreeMap::new();
        let mut change = |n: &mut Node, stain: Option<&Stain>| {
            if let Some(discard_white) = &self.overprints {
                keep_overprints(n, &|p, place| {
                    let shown = Stain::mixed(stain.filter(|_| place == Place::Row), p);
                    !shown.iter().all(|p| discard_white.discards(p))
                        && match ink {
                            Some(ink) => place == Place::Image || !shown.iter().any(|p| self.solid_in_ink(p, ink)),
                            // Flattened art holds what it covers, so its process inks print over those below.
                            None => self.image_plates || shown.iter().all(|p| no_process_ink(d, p, discard_white)),
                        }
                });
            }
            self.recolor(d, n, ink, &mut images);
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
        out.images.extend(images);
        (out, art)
    }

    /// Recolor `n` and its members as the plate of spot ink `ink`, or in process colors
    /// (`None`). `images` takes the images made for them, by key.
    fn recolor(&self, d: &Document, n: &mut Node, ink: Option<&str>, images: &mut BTreeMap<String, ImageBlob>) {
        self.recolor_mesh_pieces(n, ink);
        let c = cms::active();
        visit_node_colors(n, &mut |color, swatch, tint, plates| {
            let name = swatch.as_deref();
            *color = match ink {
                Some(ink) => {
                    let gray = 1.0 - self.plate_amount(ink, name, *tint);
                    let [r, g, b] = c.srgb_to_rgb([gray; 3]);
                    Color::Rgb { r, g, b }
                }
                None => {
                    let Some(process) = self.process_for_spot(name, *plates) else { return };
                    process
                }
            };
            (*swatch, *tint, *plates) = (None, 1.0, None);
        });
        match ink {
            Some(ink) => {
                uncolor(d, n, self.image_plates.then_some(ink), images);
                // Changes no mode that `blends_inks` takes.
                tree_blends_on_spot_ink(n);
            }
            None if self.image_plates => self.leave_plates_out(d, n, images),
            None => {}
        }
    }

    /// The name of the ink that a color linked to `name` prints ([`Self::shared`]).
    fn ink_name<'a>(&'a self, name: Option<&'a str>) -> Option<&'a str> {
        name.map(|name| self.shared.get(name).map_or(name, String::as_str))
    }

    /// How much of spot ink `ink` a color linked to `name` at `tint` prints, 0..1.
    fn plate_amount(&self, ink: &str, name: Option<&str>, tint: f32) -> f32 {
        let name = self.ink_name(name);
        let prints = name == Some(REGISTRATION) || name == Some(ink);
        if prints && tint.is_finite() { tint.clamp(0.0, 1.0) } else { 0.0 }
    }

    /// Whether paint `p` is a solid tint of spot ink `ink` above 0%, which covers all it paints.
    fn solid_in_ink(&self, p: &Paint, ink: &str) -> bool {
        matches!(p, Paint::Solid { swatch, tint, .. } if self.plate_amount(ink, swatch.as_deref(), *tint) > 0.0)
    }

    /// The process colors of a color linked to `name`, one of these spot inks: a gradient stop's
    /// `plates`, which print with its tint, or none. `None` for another color, which stays as it is.
    fn process_for_spot(&self, name: Option<&str>, plates: StopPlates) -> Option<Color> {
        let name = self.ink_name(name)?;
        self.inks.iter().any(|ink| ink == name).then(|| plates.map_or(Color::WHITE, |[c, m, y, k]| Color::cmyk(c, m, y, k)))
    }

    /// [`Self::recolor`] the pieces of `n` and its members that mix inks
    /// ([`vectorcraft_doc::FillLayer::mesh_inks`]) by the inks at the corners of their mesh patch.
    fn recolor_mesh_pieces(&self, n: &mut Node, ink: Option<&str>) {
        for item in &mut n.appearance.items {
            let AppearanceItem::Fill(fill) = item else { continue };
            let Some(inks) = fill.mesh_inks.take() else { continue };
            let Some((corners, weights)) = inks.of(&fill.paint) else { continue };
            fill.paint = if let Some(ink) = ink {
                let tint = corners.iter().zip(weights).map(|((_, name, tint), w)| self.plate_amount(ink, name.as_deref(), *tint) * w).sum();
                // Registration carries the mixed coverage through the regular plate recolor.
                Paint::Solid { color: Color::BLACK, swatch: Some(REGISTRATION.into()), tint }
            } else {
                // A corner in a spot ink adds no process ink: no CMYK ink, so that CMYK corners mix as inks.
                let no_ink = Color::cmyk(0.0, 0.0, 0.0, 0.0);
                let colors = corners.each_ref().map(|(color, name, tint)| {
                    let name = name.as_deref();
                    self.process_for_spot(name, None).map_or((*color, name, *tint), |_| (no_ink, None, 1.0))
                });
                Paint::solid(GradientMesh::mix_colors(colors, weights.map(f64::from)).0)
            };
        }
        for child in n.children_mut().into_iter().flatten() {
            self.recolor_mesh_pieces(Arc::make_mut(child), ink);
        }
    }

    /// Leave the plates of these spot inks out of the images of `n` and its members. `images` takes
    /// the images this makes, by key.
    fn leave_plates_out(&self, d: &Document, n: &mut Node, images: &mut BTreeMap<String, ImageBlob>) {
        let colorized = colorized(d, n);
        if let NodeKind::Image(im) = &mut n.kind
            && !colorized
            && let Some(source) = d.image_blob(im)
        {
            let key = format!("{}\u{0}process", source.content_key());
            if let Some(process) = images.get(&key).cloned().or_else(|| self.process_image(d, source)) {
                images.insert(key.clone(), process);
                im.key = key;
                im.pixels = None;
            }
        }
        for c in n.children_mut().into_iter().flatten() {
            self.leave_plates_out(d, Arc::make_mut(c), images);
        }
    }

    /// Image `blob` of `d` in CMYK without its plates of these spot inks. Its other spot plates are in
    /// process inks ([`Document::plate_equivalent`]). `None` when it has no such plate.
    fn process_image(&self, d: &Document, blob: &ImageBlob) -> Option<ImageBlob> {
        let own = |name: &str| self.inks.iter().any(|ink| ink == name);
        if !blob.spot_plates().iter().any(|(name, _)| own(name)) {
            return None;
        }
        let image = blob.separated()?;
        let cms = cms::active();
        let [c, m, y, k] = cms::PROCESS_PLATES.map(|plate| image.coverage_as(plate, &own, &|p| d.plate_equivalent(p, &cms)));
        let data = c.iter().zip(&m).zip(y.iter().zip(&k)).flat_map(|((c, m), (y, k))| [*c, *m, *y, *k]).collect();
        Inks::new(image.width, image.height, data)?.into_cmyk_tiff(None, None)
    }
}

/// What [`Spots::of`] and [`FlattenedSpots::of`] find in some art.
#[derive(Default)]
struct Found<'a> {
    /// The inks that print in process inks, for art that flattening draws. `None` for raster effects.
    converted: Option<&'a BTreeSet<String>>,
    inks: BTreeSet<String>,
    symbols: BTreeSet<String>,
    patterns: BTreeSet<String>,
    /// Whether raster effects draw in the art.
    raster_effects: bool,
    /// Whether modes that [`blends_inks`] refuses are taken, noting in `needs_plates` that there is
    /// one: they work only where every spot ink prints on a plate of its own.
    any_mode: bool,
    needs_plates: bool,
    /// Whether a fill, stroke, character or image color overprints.
    overprints: bool,
}

impl Found<'_> {
    /// Can art that blends with `mode` be made ink by ink?
    fn takes(&mut self, mode: BlendMode) -> bool {
        let every_job = blends_inks(mode);
        self.needs_plates |= !every_job;
        every_job || self.any_mode
    }

    /// Can art with `effects` be made ink by ink ([`keeps_inks`])?
    fn takes_effects(&mut self, effects: &[Effect]) -> bool {
        self.raster_effects |= effects.iter().any(|e| e.visible && effects::is_raster(&e.id));
        effects.iter().all(|e| keeps_inks(e, &mut |mode| self.takes(mode)))
    }

    /// Note the spot inks, symbols and patterns of `n` and what it shows. `false` when it can't be
    /// drawn ink by ink. The members of `n` follow it unless it is not the `top`.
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
                        && t.runs.iter().all(|r| {
                            self.paint(d, &r.style.fill)
                                && self.paint(d, &r.style.stroke)
                                && r.inline.as_ref().is_none_or(|a| self.symbol(d, &a.symbol))
                        })
                }
                NodeKind::SymbolInstance { symbol, .. } => {
                    e.symbol_overrides
                        .iter()
                        .all(|o| o.blend.is_none_or(|mode| self.takes(mode)) && [&o.fill, &o.stroke].into_iter().flatten().all(|p| self.paint(d, p)))
                        && self.symbol(d, symbol)
                }
                NodeKind::Image(_) => self.image(d, n),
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
        match p {
            Paint::Gradient(g) => !self.mixes_hues(d, &g.gradient),
            Paint::Pattern { pattern, .. } => {
                !self.patterns.insert(pattern.clone())
                    || d.patterns.iter().find(|p| p.name == *pattern).is_none_or(|p| p.art.iter().all(|n| self.visit(d, n, true)))
            }
            _ => true,
        }
    }

    /// Whether a hue segment touching a kept spot ink or Registration needs a color mix beyond
    /// the stop inks. Freeform gradients ignore the interpolation method.
    fn mixes_hues(&self, d: &Document, g: &Gradient) -> bool {
        let kept = |name: &str| spot_color(d, name).is_some() && self.converted.is_none_or(|converted| !converted.contains(name));
        let linked = |s: &GradientStop| s.swatch.as_deref().is_some_and(|name| name == REGISTRATION || kept(name));
        g.method.is_hue()
            && g.kind != GradientKind::Freeform
            && g.stops.windows(2).any(|w| w.iter().any(linked) && stops_need_color_mix(g.method, &w[0], &w[1]))
    }

    /// Note the resources of symbol `name` and what its art shows, as [`Self::visit`] does.
    fn symbol(&mut self, d: &Document, name: &str) -> bool {
        !self.symbols.insert(name.to_owned()) || d.symbols.iter().find(|s| s.name == name).is_none_or(|s| self.visit(d, &root_shown(&s.art), true))
    }

    /// Note the spot inks of image `n`'s own plates for flattening; `false` when they can't be read,
    /// but for those of inks that are converted. Raster effects draw such an image in its composite
    /// colors.
    fn image(&mut self, d: &Document, n: &Node) -> bool {
        let Some(converted) = self.converted else { return true };
        let (inks, read) = plate_inks(d, n);
        let kept: Vec<String> = inks.into_iter().filter(|ink| !converted.contains(ink)).collect();
        let readable = read || kept.is_empty();
        self.inks.extend(kept);
        readable
    }
}

/// Whether a non-Classic segment needs a color curve when only linear plate interpolation is available.
/// Hard stops have no interval to mix, and equal colors stay constant. With a hue method,
/// exact display grays have zero saturation and interpolate linearly in brightness. Colors
/// with even a small display RGB spread can still interpolate saturation as well.
pub fn stops_need_color_mix(method: GradientMethod, a: &GradientStop, b: &GradientStop) -> bool {
    let display_gray = |color: Color| {
        let [r, g, b] = color.to_rgb();
        r == g && g == b && (0.0..=1.0).contains(&r)
    };
    a.offset != b.offset && a.color != b.color && !(method.is_hue() && display_gray(a.color) && display_gray(b.color))
}

/// Is opacity mask art `n` free of the document's symbols, those in text included, patterns and
/// brushes? Plates recolor those, which would change the mask.
fn plain(n: &Node) -> bool {
    let mut plain = true;
    vectorcraft_doc::swatches::walk_with_masks(n, &mut |n| {
        plain &= !matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
            && !matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()))
            && !vectorcraft_doc::swatches::node_paints(n).any(|p| matches!(p, Paint::Pattern { .. }))
            && !n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(l) if l.brush.is_some()));
    });
    plain
}

/// Does blending mode `mode` work with the white that replaces colors absent from a plate?
/// Normal knocks out the ink below; Multiply, Darken and Color Burn leave it there. Other modes
/// either change that ink or combine channels, so their art falls back to process colors, except
/// where its spot inks print on plates of their own ([`Spots::for_plates`]).
pub fn blends_inks(mode: BlendMode) -> bool {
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

/// Does image `n` show its colorize paint in place of its own colors?
fn colorized(d: &Document, n: &Node) -> bool {
    n.extras().colorize.as_deref().and_then(Paint::color).is_some()
        && match &n.kind {
            NodeKind::Image(im) => d.image_blob(im).is_some_and(ImageBlob::takes_colorize),
            _ => false,
        }
}

/// The spot inks of `d` that image `n` prints with its own spot plates, and whether those plates
/// can be read; every spot ink it has a plate for when they can't, or when the job is canceled. None
/// for another object.
fn plate_inks(d: &Document, n: &Node) -> (Vec<String>, bool) {
    let NodeKind::Image(im) = &n.kind else { return (vec![], true) };
    let Some(blob) = d.image_blob(im) else { return (vec![], true) };
    let mut inks: Vec<String> = blob.spot_plates().into_iter().map(|(name, _)| name).filter(|name| spot_color(d, name).is_some()).collect();
    if inks.is_empty() || colorized(d, n) {
        return (vec![], true);
    }
    let Ok(Some(image)) = blob.separated_cancellable() else { return (inks, false) };
    inks.retain(|ink| image.spots().any(|p| p.name == *ink && p.data.iter().any(|v| *v > 0)));
    (inks, true)
}

/// Make the shadows, glows and images of `n` and its members leave no ink on a spot plate, except for
/// an image's own plate of `ink`, which is drawn in gray. Only images with that plate in their
/// headers have their separations decoded. `images` takes the images this makes, by key.
pub fn uncolor(d: &Document, n: &mut Node, ink: Option<&str>, images: &mut BTreeMap<String, ImageBlob>) {
    uncolor_appearance(&mut n.appearance);
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(frame) = &mut t.type_path_paint
    {
        uncolor_appearance(frame);
    }
    let colorized = colorized(d, n);
    if let NodeKind::Image(im) = &mut n.kind
        && !colorized
    {
        // Match the renderer's source, including pixels carried by the image itself.
        let source = d.image_blob(im);
        let key = format!("{}\u{0}plate", source.map_or_else(|| im.key.clone(), ImageBlob::content_key));
        let plate = images.get(&key).cloned().or_else(|| {
            let source = source?;
            let own_ink = ink.filter(|&ink| source.spot_plates().iter().any(|(name, _)| name == ink));
            match own_ink.and_then(|ink| source.separated().map(|image| (ink, image))) {
                Some((ink, image)) => image.plate_png(ink, &|_| true, &|p| p.cmyk),
                None => source.map_rgb(|_| [255; 3]),
            }
        });
        // One that is white already, or can't be decoded, stays as it is.
        if let Some(plate) = plate {
            images.insert(key.clone(), plate);
            im.key = key;
            im.pixels = None;
        }
        n.extras_mut().colorize = None;
    }
    for c in n.children_mut().into_iter().flatten() {
        uncolor(d, Arc::make_mut(c), ink, images);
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
pub fn coverage(plate: &[u8]) -> Vec<u8> {
    plate.as_chunks::<4>().0.iter().map(|p| p[3].saturating_sub(p[0])).collect()
}

/// The process colors under the spot inks of [`group`].
pub enum Process {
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
/// the art as it is. `place` makes the image node of the pixels it is given. Where no plate holds any
/// ink, the process colors alone when `keeps_process`, for art that looks different when drawn at
/// once ([`Spots::keeps_process`]), else `None`. `None` too when an image can't be made.
pub fn group(
    d: &mut Document,
    process: &Process,
    mut plates: Vec<(String, Vec<u8>)>,
    keeps_process: bool,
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
        [] if !keeps_process => return None,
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
