//! Document Raster Effects Settings › Preserve Spot Colors: the images of raster effects on art
//! painted with spot inks, each ink in an image of its own colorized with its swatch
//! ([`vectorcraft_doc::NodeExtras::colorize`]), multiplied over an image of the process colors.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use craft_image_codecs::{ChannelLayout, SampleType};
use serde_json::{Map, Value, json};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientMethod, GradientStop, Paint, Swatch, cms};
use vectorcraft_doc::cmyk::Inks;
use vectorcraft_doc::inks::{StopPlates, spot_color, swatch_ink, tree_blends_on_spot_ink, visit_node_colors};
use vectorcraft_doc::live::GradientMesh;
use vectorcraft_doc::overprint::DiscardWhite;
use vectorcraft_doc::placed_document::{MAX_PLACED_READS, ReadDocument};
use vectorcraft_doc::separated::{InkPlate, MAX_PLATES, MAX_SAMPLES, Separated};
use vectorcraft_doc::swatches::{node_paints, override_paints};
use vectorcraft_doc::symbol_overrides::root_shown;
use vectorcraft_doc::{Appearance, AppearanceItem, ColorMode, Document, Effect, ImageBlob, Node, NodeKind, OpacityMask, RasterColorModel};
use vectorcraft_render::effects::{self, PixelFx, RasterFx};

use definitions::{Definitions, Question};
pub(crate) use definitions::{own_symbols, walk_with_enabled_masks};
use repainted::{copy_symbols, leaves_mixes};

use crate::apply::{MAX_STEP_NODES, any_drawn_member};
use crate::inks::{InkPixels, divided};
use crate::options::FlattenOptions;

mod definitions;
mod mixes;
pub(crate) mod opened;
pub(crate) mod repainted;

/// The most inks a DeviceN color space has in PDF and PostScript, which write an image with spot
/// plates in one.
const MAX_DEVICE_N: usize = 32;

/// The most spot inks of some art that are looked for in an image of a part of it. Each takes a draw.
const MAX_TRIED_INKS: usize = 128;

/// Finds the inks of some [`Spots`] of the art of a document that print in an image of a part of it, and
/// stops at the number given last. `None` when it can't tell. It sets [`Spots::overprints`] to those that
/// the image shows.
pub(crate) type PrintingInks<'a> = dyn FnMut(&Document, &Node, &mut Spots, usize) -> Option<Vec<String>> + 'a;

/// A spot ink that a job prints on a plate of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct SpotPlate {
    /// The name that art has for its swatch: a private one for the swatch of a placed file.
    pub name: String,
    /// The name of that swatch in its own file, which the plate has.
    pub plate: String,
    pub color: Color,
}

/// The spot plates of a job.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpotPlates {
    pub inks: Vec<SpotPlate>,
    /// Whether a plate is missing from `inks`, as placed files define its ink differently.
    pub conflict: bool,
}

/// The spot inks of art that flattening draws as an image.
pub enum FlattenedSpots {
    None,
    /// Each prints on a plate of its own.
    Kept(Spots),
    /// They print in process inks: the art has raster effects, which keep none by the document's
    /// settings.
    Process(Spots),
    /// They print in process inks: the art has effects, blending modes or gradients around the hue
    /// wheel that mix the inks, an image whose plates can't be read, or more inks than an image holds.
    Mixed,
}

impl FlattenedSpots {
    /// The spot inks of `art` in `d`, the spot plates of its images included, but those of
    /// `converted`, which print in process inks.
    pub fn of(d: &Document, art: &Node, converted: &BTreeSet<String>) -> FlattenedSpots {
        Self::for_plates(d, art, converted, &SpotPlates::default()).0
    }

    /// [`Self::of`] for a job that prints the plates `separated`, and the Registration of `art` when a
    /// plate goes without it ([`SpotPlates::conflict`]). Art in Registration prints on all of them.
    pub fn for_plates(d: &Document, art: &Node, converted: &BTreeSet<String>, separated: &SpotPlates) -> (FlattenedSpots, FlattenedSpots) {
        Self::where_printing(d, art, converted, separated, &mut |_, _, _, _| None)
    }

    /// [`Self::for_plates`] for an image of a part of `art`. When `art` has more spot inks than an image
    /// holds, the image has those that `printing` finds in that part.
    pub(crate) fn where_printing(
        d: &Document,
        art: &Node,
        converted: &BTreeSet<String>,
        separated: &SpotPlates,
        printing: &mut PrintingInks<'_>,
    ) -> (FlattenedSpots, FlattenedSpots) {
        let SpotPlates { inks: separated, conflict } = separated;
        let conflicting_plates = *conflict;
        let registration = conflicting_plates || !separated.is_empty();
        let on_process_plates = registration.then(|| REGISTRATION.to_owned()).into_iter().collect();
        let mut found = Found { converted: Some(converted), on_process_plates, ..Default::default() };
        if !found.visit(d, art, true) {
            // The visit stopped before it saw all of the art.
            let mixed = paints_spots(d, art, Some(converted), !separated.is_empty());
            let missed = conflicting_plates && (found.registration || paints_spots(d, art, None, true));
            let mixed_if = |mixed: bool| if mixed { Self::Mixed } else { Self::None };
            return (mixed_if(mixed), mixed_if(missed));
        }
        let missed = if conflicting_plates && found.registration {
            let (symbols, patterns) = (found.symbols.clone(), found.patterns.clone());
            Self::Kept(Spots { inks: vec![REGISTRATION.to_owned()], symbols, patterns, image_plates: true, ..Default::default() })
        } else {
            Self::None
        };
        let (mut inks, mut shared) = (Vec::<String>::new(), BTreeMap::new());
        for ink in found.inks.into_iter().filter(|ink| !converted.contains(ink)) {
            let plate = inks.iter().find(|other| same_placed_ink(d, other, &ink)).cloned();
            if let Some(plate) = plate {
                shared.insert(ink, plate);
            } else {
                inks.push(ink);
                if inks.len() > MAX_TRIED_INKS {
                    return (Self::Mixed, missed);
                }
            }
        }
        if found.registration && !separated.is_empty() {
            let own: BTreeSet<&str> = inks.iter().map(|ink| output_name(d, d.private_placed_swatches(), ink)).collect();
            let others = separated.iter().filter(|ink| !own.contains(ink.plate.as_str())).map(|ink| ink.name.clone());
            // This many are more than are looked for in an image.
            let others: Vec<String> = others.take(MAX_TRIED_INKS + 1).collect();
            inks.extend(others);
            if inks.len() > MAX_TRIED_INKS {
                return (Self::Mixed, missed);
            }
        }
        if inks.is_empty() {
            return (Self::None, missed);
        }
        let look = &d.raster_effects;
        let kept = !found.raster_effects || (look.preserve_spot_colors && look.color_model == RasterColorModel::Document);
        let (symbols, patterns) = (found.symbols, found.patterns);
        let mut spots = Spots { inks, shared, symbols, patterns, image_plates: true, ..Default::default() };
        let most = MAX_DEVICE_N - cms::PROCESS_PLATES.len();
        if spots.inks.len() > most {
            match printing(d, art, &mut spots, most + 1) {
                Some(inks) if inks.is_empty() => return (Self::None, missed),
                Some(inks) if inks.len() <= most => spots.inks = inks,
                _ => return (Self::Mixed, missed),
            }
        }
        (if kept { Self::Kept(spots) } else { Self::Process(spots) }, missed)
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
    let same = placed.get(a).zip(placed.get(b)).is_some_and(|(a, b)| a == b || public_links(placed, a) == public_links(placed, b));
    same && spot_color(d, a) == spot_color(d, b)
}

/// Swatch `w` of a placed file with its links to the swatches `placed`, by private name, under the
/// names that those have in their files.
fn public_links(placed: &BTreeMap<String, Swatch>, w: &Swatch) -> Swatch {
    let mut w = w.clone();
    w.paint.map_links(&mut |_, link, _| {
        let Some(target) = link.as_ref().and_then(|name| placed.get(name)) else { return false };
        *link = Some(target.name.clone());
        true
    });
    w
}

/// The name that swatch `name` of `d` has in the flattened document, where the swatches of the placed
/// files, by private name in `placed`, have the names they have in those files. One that `d` defines
/// differently keeps its private name here: the flattened document has no plate for it.
pub(crate) fn output_name<'a>(d: &Document, placed: &'a BTreeMap<String, Swatch>, name: &'a str) -> &'a str {
    let Some(own) = placed.get(name) else { return name };
    if d.swatch(&own.name).is_none_or(|host| public_links(placed, own) == *host) { &own.name } else { name }
}

/// The spot inks of `d` and those of `private`, the swatches of the files placed in it by private name,
/// that the output of `o` prints on plates of their own: all but [`FlattenOptions::converted_spots`] and
/// [`FlattenOptions::unprinted_plates`]. None in other output than separations that keep spot inks. Of the
/// inks that have one name in the flattened document, those of a placed file are left out when `d` has
/// such a swatch or two files define it differently.
pub(crate) fn printed_spots(d: &Document, private: &BTreeMap<String, Swatch>, o: &FlattenOptions) -> SpotPlates {
    let Some(hidden) = o.unprinted_plates.as_ref().filter(|_| o.keeps_spots()) else { return SpotPlates::default() };
    let converted = &o.converted_spots;
    let prints = |w: &Swatch| w.name != REGISTRATION && !converted.contains(&w.name) && !hidden.contains(&w.name) && swatch_ink(w).is_some();
    let spot = |name: &str, w: &Swatch| {
        swatch_ink(w).map(|color| SpotPlate { name: name.to_owned(), plate: w.name.clone(), color: d.linked_color(color, true) })
    };
    let mut own = BTreeSet::new();
    let mut inks = vec![];
    for w in d.swatches_iter().filter(|w| !private.contains_key(&w.name)) {
        if own.insert(w.name.as_str()) && prints(w) {
            inks.extend(spot(&w.name, w));
        }
    }
    let mut conflict = false;
    let mut placed: BTreeMap<&str, Option<(&String, &Swatch)>> = BTreeMap::new();
    for (key, w) in private.iter().filter(|(key, w)| !own.contains(w.name.as_str()) && !converted.contains(*key) && prints(w)) {
        let same = placed.entry(&w.name).or_insert(Some((key, w)));
        if same.is_some_and(|(_, first)| first != w && public_links(private, first) != public_links(private, w)) {
            *same = None;
            conflict = true;
        }
    }
    inks.extend(placed.into_values().flatten().filter_map(|(key, w)| spot(key, w)));
    SpotPlates { inks, conflict }
}

/// Whether `art` of `d`, or a symbol, pattern, brush or placed document it draws, is painted in a
/// spot ink but those of `converted`, or in Registration when `registration`, or shows an image with a
/// plate of such an ink. A missing `converted` checks Registration alone.
fn paints_spots(d: &Document, art: &Node, converted: Option<&BTreeSet<String>>, registration: bool) -> bool {
    // The files placed in the art, and those placed in them.
    let mut files = vec![];
    let mut found = Drawn::new(d, registration).paints_spots(art, converted, &mut files);
    let mut next = 0;
    while let Some(file) = files.get(next).filter(|_| !found).cloned() {
        found = Drawn::new(&file.doc, registration).paints_spots(&file.art, converted, &mut files);
        next += 1;
    }
    found
}

/// The definitions of `doc` that art of it draws, each looked at once.
struct Drawn<'a> {
    doc: &'a Document,
    /// Whether Registration counts as a spot ink.
    registration: bool,
    brushes: vectorcraft_brush::BrushLookup,
    symbols: BTreeSet<String>,
    patterns: BTreeSet<String>,
    /// Brushes by the placement they are from and their name.
    brushed: BTreeSet<(Option<Arc<str>>, Option<String>)>,
}

impl<'a> Drawn<'a> {
    fn new(doc: &'a Document, registration: bool) -> Self {
        Drawn { doc, registration, brushes: Default::default(), symbols: BTreeSet::new(), patterns: BTreeSet::new(), brushed: BTreeSet::new() }
    }

    /// [`paints_spots`] without the files placed in `art`, which `files` gets.
    fn paints_spots(&mut self, art: &Node, converted: Option<&BTreeSet<String>>, files: &mut Vec<Arc<ReadDocument>>) -> bool {
        let mut waiting = vec![art.clone()];
        while let Some(mut art) = waiting.pop() {
            let mut found = false;
            visit_node_colors(&mut art, &mut |_, swatch, _, _| {
                found |= swatch.as_ref().is_some_and(|name| {
                    (self.registration && name == REGISTRATION)
                        || converted.is_some_and(|inks| !inks.contains(name) && spot_color(self.doc, name).is_some())
                });
            });
            if found {
                return true;
            }
            art.walk(&mut |n| {
                found = found || converted.is_some_and(|inks| plate_inks(self.doc, n).0.iter().any(|ink| !inks.contains(ink)));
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
                let def = self.doc.patterns.iter().find(|p| p.name == *pattern);
                waiting.extend(def.into_iter().flat_map(|p| p.color_roots()).map(|n| (**n).clone()));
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

/// How many spot plates that only Registration prints on ([`Spots::other_spots`]) one image of `pixels`
/// pixels holds beside the four process plates ([`Separated::fits`]): at least one.
pub fn other_plates(pixels: u64) -> usize {
    let plates = usize::try_from(MAX_SAMPLES / pixels.max(1)).unwrap_or(MAX_PLATES).min(MAX_PLATES);
    plates.saturating_sub(cms::PROCESS_PLATES.len()).max(1)
}

/// The spot inks some art is painted with.
#[derive(Default)]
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
    /// Whether no job separates the art, so that its process image keeps the document's colors: in an
    /// RGB document it holds no ink amounts, also under the spot plates of images.
    pub document_colors: bool,
    /// The spot swatches in the art that are named like a process ink. Each prints its tint on the
    /// plate of that ink.
    pub process_plates: BTreeSet<String>,
    /// Those of [`Self::process_plates`] that overprinting art uses.
    pub overprinting_plates: BTreeSet<String>,
    /// Whether the art has Registration, which prints its tint on every plate.
    pub registration: bool,
    /// The job's spot plates that only Registration prints on: the art has none of these inks.
    pub other_spots: Vec<String>,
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
    /// ([`Self::overprints`]). Registration and the spot swatches named like a process ink print on
    /// their plates ([`Self::plates`]) when `separate` has them, also in art without another spot ink.
    /// With an empty `separate`, for the art of an opacity mask and a job without spot plates, images
    /// in `art` show their composite colors, and art painted in a spot ink keeps it as in [`Self::of`].
    pub fn for_plates(d: &Document, art: &Node, separate: Option<&BTreeSet<String>>) -> Option<Spots> {
        let look = &d.raster_effects;
        if !look.preserve_spot_colors || look.color_model != RasterColorModel::Document {
            return None;
        }
        let on_process_plates: BTreeSet<String> = separate.into_iter().flatten().filter(|name| spot_color(d, name).is_none()).cloned().collect();
        let definitions = (!on_process_plates.is_empty()).then(|| Definitions::new(d));
        let separates = separate.is_some_and(|s| !s.is_empty());
        let mut found = Found { separate, any_mode: separates, on_process_plates, definitions, ..Default::default() };
        found.visit(d, art, true).then_some(())?;
        let mut other_spots: Vec<String> = vec![];
        if found.registration {
            let unused = separate.into_iter().flatten().filter(|name| !found.inks.contains(*name) && spot_color(d, name).is_some());
            other_spots.extend(unused.cloned());
        }
        let separate = separate.filter(|s| found.inks.is_subset(s));
        if found.needs_plates && separate.is_none() {
            return None;
        }
        let overprints = separate.filter(|_| found.overprints).map(|s| DiscardWhite::printing(d, |name| s.contains(name)));
        let Found { inks, image_plates, symbols, patterns, needs_plates, process_plates, overprinting_plates, registration, .. } = found;
        let inks: Vec<String> = inks.into_iter().collect();
        let fits = inks.len() <= MAX_PLATES;
        let spots = Spots {
            inks,
            symbols,
            patterns,
            needs_plates,
            overprints,
            image_plates,
            document_colors: !separates,
            process_plates,
            overprinting_plates,
            registration,
            other_spots,
            ..Default::default()
        };
        (fits && (!spots.inks.is_empty() || spots.holds_inks())).then_some(spots)
    }

    /// Whether the art prints amounts of its own on the process plates ([`Self::plates`]).
    pub fn fixes_process(&self) -> bool {
        self.registration || !self.process_plates.is_empty()
    }

    /// Whether the art's process image has to hold ink amounts, in an RGB document too: it prints
    /// amounts of its own on the process plates, or images in it do beside their spot plates
    /// ([`Self::document_colors`]).
    pub fn holds_inks(&self) -> bool {
        self.fixes_process() || (self.image_plates && !self.document_colors)
    }

    /// Whether `name` is Registration or a spot swatch named like a process ink, with amounts of its
    /// own on the process plates.
    fn on_process_plates(&self, name: &str) -> bool {
        (self.registration && name == REGISTRATION) || self.process_plates.contains(name)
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
        self.needs_plates || self.overprints() || self.image_plates
    }

    /// How many images the art's raster effects make at most: each ink's, the process colors', the
    /// opacity mask's, and those of Registration and the swatches named like a process ink. `pixels`
    /// gives the pixels of one image, which limit its plates.
    pub fn images(&self, pixels: impl FnOnce() -> u64) -> u32 {
        let fixed = match self.other_spots.len() {
            _ if !self.fixes_process() => 0,
            0 => 1,
            others => others.div_ceil(other_plates(pixels())),
        };
        u32::try_from(self.inks.len().saturating_add(fixed)).unwrap_or(u32::MAX).saturating_add(2)
    }

    pub fn inks(&self) -> impl Iterator<Item = &str> {
        self.inks.iter().map(String::as_str)
    }

    /// `art` with `d`'s resources, as it prints on the plate of spot ink `ink`: black where the ink
    /// is solid, white where there is none.
    pub fn plate(&self, d: &Document, art: &Node, ink: &str) -> (Document, Node) {
        // Grays go to the plate as they are.
        let (mut out, art) = self.recolored(d, self.with_copies(d, art), Some(ink));
        out.color_mode = ColorMode::Rgb;
        (out, art)
    }

    /// `art` with `d`'s resources, in its process colors: white where it is in a spot ink. In a CMYK
    /// document when that image has to hold ink amounts ([`Self::holds_inks`]).
    pub fn process(&self, d: &Document, art: &Node) -> (Document, Node) {
        let (mut out, art) = self.recolored(d, self.with_copies(d, art), None);
        if self.holds_inks() {
            out.color_mode = ColorMode::Cmyk;
        }
        (out, art)
    }

    /// What `art` of `d` prints besides its process colors. `draw` gives the [`coverage`] of a plate
    /// ([`Self::plate`]). `None` when it does, or when the job is canceled.
    pub fn plates(&self, d: &Document, art: &Node, draw: &mut dyn FnMut((Document, Node)) -> Option<Vec<u8>>) -> Option<Plates> {
        let mut amounts = |ink: &str| {
            vectorcraft_doc::cancel::check().ok()?;
            draw(self.plate(d, art, ink))
        };
        let mut spots = vec![];
        for ink in self.inks() {
            spots.push((ink.to_string(), amounts(ink)?));
        }
        if !self.fixes_process() {
            return Some(Plates { spots, fixed: None });
        }
        let every_plate = if self.registration { amounts(REGISTRATION)? } else { vec![] };
        let mut process: [Vec<u8>; 4] = Default::default();
        for (plate, name) in process.iter_mut().zip(cms::PROCESS_PLATES) {
            *plate = if self.process_plates.contains(name) { amounts(name)? } else { every_plate.clone() };
        }
        // Where such a swatch overprints the process ink of the same name, the plate has the larger
        // amount. One that knocks out adds to what is left of that ink along a soft edge.
        let mut overprinting: [Vec<u8>; 4] = Default::default();
        for ((part, plate), name) in overprinting.iter_mut().zip(&process).zip(cms::PROCESS_PLATES) {
            if self.overprints() && self.overprinting_plates.contains(name) {
                *part = match self.overprinting_plate(d, art, name) {
                    Some(overprinting) => {
                        vectorcraft_doc::cancel::check().ok()?;
                        draw(overprinting)?
                    }
                    None => plate.clone(),
                };
            }
        }
        Some(Plates { spots, fixed: Some(FixedPlates { process, overprinting, others: self.other_spots.clone(), every_plate }) })
    }

    /// [`Self::plate`] of the paints that overprint: those that knock out print nothing on it. `None` when
    /// no paint that knocks out prints on the plate of `ink`.
    pub fn overprinting_plate(&self, d: &Document, art: &Node, ink: &str) -> Option<(Document, Node)> {
        // A stain gives its paint to the objects of the art that overprint and to those that knock out.
        let mut copied = self.with_copies(d, art);
        let prints = |name: &str| self.plate_amount(ink, Some(name), 1.0) > 0.0;
        let mut definitions = Definitions::new(d);
        let overprinting: BTreeSet<&str> =
            self.symbols.iter().map(String::as_str).filter(|name| definitions.any(name, Question::Overprints)).collect();
        let mut left_out = false;
        self.change_shown(&mut copied, &mut |n| left_out |= leave_knockouts_out(n, &prints, &overprinting));
        if !left_out {
            return None;
        }
        let (mut out, art) = self.recolored(d, copied, Some(ink));
        out.color_mode = ColorMode::Rgb;
        Some((out, art))
    }

    /// `art` with `d`'s resources, where instances, those in the steps of blends too, show copies of their
    /// symbols in the paints they give them ([`copy_symbols`]): the plates of a color depend on the paint it
    /// shows.
    fn with_copies(&self, d: &Document, art: &Node) -> Copied {
        let (mut out, mut art) = (d.clone(), art.clone());
        let names = copy_symbols(d, self, &mut out, &mut art);
        Copied { out, art, names }
    }

    /// Whether the images of `art` mix a partial stain with the art of its symbol by the amounts of each
    /// ink. A spot ink can then print where the mixed color has none. Instances past the limit on copied
    /// symbols and blend steps do this. The job prints the spot swatches `converted` in process colors.
    pub fn mixes_ink_amounts(&self, d: &Document, art: &Node, converted: &BTreeSet<String>) -> bool {
        !self.symbols.is_empty() && leaves_mixes(d, self, art, converted)
    }

    /// Change the art of `copied` and that of the symbols and patterns it shows with `change`.
    fn change_shown(&self, copied: &mut Copied, change: &mut dyn FnMut(&mut Node)) {
        let Copied { out, art, names } = copied;
        for s in out.symbols.iter_mut().filter(|s| names.contains(&s.name) || self.symbols.contains(&s.name)) {
            change(Arc::make_mut(&mut s.art));
        }
        for n in out.patterns.iter_mut().filter(|p| self.patterns.contains(&p.name)).flat_map(|p| p.color_roots_mut()) {
            change(Arc::make_mut(n));
        }
        change(art);
    }

    /// The document and art of `copied`, made of `d`, on the plate of `ink` or in process colors (`None`).
    fn recolored(&self, d: &Document, mut copied: Copied, ink: Option<&str>) -> (Document, Node) {
        let mut images = BTreeMap::new();
        let mut change = |n: &mut Node| {
            if let Some(discard_white) = &self.overprints {
                keep_overprints(n, &|p, place| {
                    !discard_white.discards(p)
                        && match ink {
                            Some(ink) => place == Place::Image || !self.solid_in_ink(p, ink),
                            // Flattened art holds what it covers, so its process inks print over those below.
                            None => self.image_plates || self.no_process_ink(d, p, discard_white),
                        }
                });
            }
            self.recolor(d, n, ink, &mut images);
        };
        self.change_shown(&mut copied, &mut change);
        let Copied { mut out, art, .. } = copied;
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
                    let Some(process) = self.process_for_spot(name, *tint, *plates) else { return };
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

    /// The process colors of a color linked to `name` at `tint`, one of these spot inks: a gradient
    /// stop's `plates`, which print with its tint, or none. On a plate that the color has an amount of
    /// its own on ([`Self::plates`]), what that amount leaves uncovered of them. `None` for another
    /// color, which stays as it is.
    fn process_for_spot(&self, name: Option<&str>, tint: f32, plates: StopPlates) -> Option<Color> {
        let name = self.ink_name(name)?;
        if !self.on_process_plates(name) && !self.inks.iter().any(|ink| ink == name) {
            return None;
        }
        let Some(mut plates) = plates else { return Some(Color::WHITE) };
        if self.on_process_plates(name) {
            for (amount, plate) in plates.iter_mut().zip(cms::PROCESS_PLATES) {
                *amount *= 1.0 - self.plate_amount(plate, Some(name), tint);
            }
        }
        let [c, m, y, k] = plates;
        Some(Color::cmyk(c, m, y, k))
    }

    /// Whether paint `p` puts down no process ink: a solid color or a gradient in spot inks of `d`, a
    /// swatch named like a process ink, which prints on that plate apart, or paper white.
    fn no_process_ink(&self, d: &Document, p: &Paint, discard_white: &DiscardWhite) -> bool {
        match p {
            Paint::Solid { swatch, .. } => {
                swatch.as_deref().is_some_and(|name| spot_color(d, name).is_some() || self.process_plates.contains(name))
                    || discard_white.paper_white(p)
            }
            Paint::Gradient(g) if g.gradient.kind != GradientKind::Freeform && !g.gradient.stops.is_empty() => g.gradient.stops.iter().all(|s| {
                let solid = Paint::Solid { color: s.color, swatch: s.swatch.clone(), tint: s.tint };
                s.plates.is_none_or(|p| p.iter().all(|v| *v <= 0.0)) && self.no_process_ink(d, &solid, discard_white)
            }),
            _ => false,
        }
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
                    self.process_for_spot(name, *tint, None).map_or((*color, name, *tint), |_| (no_ink, None, 1.0))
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
        let icc = blob.cmyk_icc_profile();
        // The process plates keep their amounts and their profile, so the added inks go into that space.
        // Without a profile that can be used, the amounts are in the working space.
        let in_source_space = icc.as_ref().and_then(|icc| {
            let working_space = cms.has_cmyk_icc(icc);
            let embedded = std::cell::LazyCell::new(|| cms.with_cmyk_icc(icc).ok());
            image
                .spots()
                .filter(|p| !own(&p.name) && p.data.iter().any(|&v| v != 0))
                .map(|p| {
                    let swatch = d.swatch(&p.name).and_then(|w| Some(d.linked_color(w.paint.color()?, w.spot)));
                    let recorded = image.psd_equivalent(&p.name).filter(|_| swatch.is_none());
                    let amounts = match recorded {
                        Some(amounts) => amounts,
                        None if working_space => d.plate_equivalent(p, &cms),
                        None => {
                            let [c, m, y, k] = p.cmyk;
                            let color = swatch.unwrap_or(Color::cmyk(c, m, y, k));
                            cms.inks_in(embedded.as_ref()?, &color, cms.settings().intent)
                        }
                    };
                    Some((p.name.as_str(), amounts))
                })
                .collect::<Option<BTreeMap<_, _>>>()
        });
        let inks = image.process_inks(&own, &|p| match &in_source_space {
            Some(amounts) => amounts.get(p.name.as_str()).copied().unwrap_or([0.0; 4]),
            None => d.plate_equivalent(p, &cms),
        });
        Inks::new(inks.width, inks.height, inks.data)?.into_cmyk_tiff(icc.as_deref().filter(|_| in_source_space.is_some()), None)
    }
}

/// Some art and a document with its resources and the copies of symbols it shows ([`copy_symbols`]).
struct Copied {
    out: Document,
    art: Node,
    /// The names of the copies.
    names: BTreeSet<String>,
}

/// How many more objects [`Found::members`] looks at in the steps of blends.
#[derive(Clone)]
struct StepObjectsLeft(Rc<Cell<usize>>);

impl Default for StepObjectsLeft {
    fn default() -> Self {
        Self(Rc::new(Cell::new(MAX_STEP_NODES)))
    }
}

/// What [`Spots::of`] and [`FlattenedSpots::of`] find in some art.
#[derive(Default)]
struct Found<'a> {
    /// The inks that print in process inks, for art that flattening draws. `None` for raster effects.
    converted: Option<&'a BTreeSet<String>>,
    /// The inks that a job prints on plates of their own, for the art of its raster effects.
    separate: Option<&'a BTreeSet<String>>,
    /// Whether some of `inks` are on spot plates of images, or an RGB document has an image with
    /// process plates in the art.
    image_plates: bool,
    /// Registration and the spot swatches named like a process ink, where the job prints them on their
    /// plates.
    on_process_plates: BTreeSet<String>,
    inks: BTreeSet<String>,
    /// Those of `on_process_plates` in the art ([`Spots::process_plates`], [`Spots::registration`]).
    process_plates: BTreeSet<String>,
    overprinting_plates: BTreeSet<String>,
    /// The symbols of the document, to find those whose art overprints ([`Self::symbol_overprints`]).
    /// `None` when the art of a raster effect has no swatch in `on_process_plates` to note, and for
    /// flattening, which does not read `overprinting_plates`.
    definitions: Option<Definitions<'a>>,
    registration: bool,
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
    step_objects_left: StepObjectsLeft,
}

impl Found<'_> {
    /// Note swatch `name` of `d`, which colors some of the art, when it is a spot ink or prints on the
    /// process plates.
    fn ink(&mut self, d: &Document, name: &str) {
        if spot_color(d, name).is_some() {
            self.inks.insert(name.to_owned());
        } else if self.on_process_plates.contains(name) {
            if name == REGISTRATION {
                self.registration = true;
            } else {
                self.process_plates.insert(name.to_owned());
            }
        }
    }

    /// Note the swatches named like a process ink in `p`, a paint that overprints.
    fn overprinting(&mut self, p: &Paint) {
        let mut note = |name: Option<&str>| {
            if let Some(name) = name.filter(|name| self.on_process_plates.contains(*name)) {
                self.overprinting_plates.insert(name.to_owned());
            }
        };
        match p {
            Paint::Solid { swatch, .. } => note(swatch.as_deref()),
            Paint::Gradient(g) => g.gradient.stops.iter().for_each(|s| note(s.swatch.as_deref())),
            _ => {}
        }
    }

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
                if let Some(name) = swatch.as_deref() {
                    self.ink(d, name);
                }
            });
            self.overprints |= n.has_overprint();
        }
        if !n.visible || n.is_guide() {
            return true;
        }
        let e = n.extras();
        if let Some(color) = e.colorize.as_deref().filter(|_| n.colorize_overprints()) {
            self.overprinting(color);
        }
        let own = self.takes(n.blend)
            && e.color_mask.is_none()
            && e.mask.as_ref().is_none_or(|m| m.disabled || plain(&m.art))
            && self.takes_effects(&n.appearance.effects)
            && n.appearance.items.iter().all(|i| self.item(d, i));
        let shown = own
            && match &n.kind {
                NodeKind::PlacedDocument(_) => false,
                NodeKind::Text(t) => {
                    self.overprints |= t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke);
                    for style in t.runs.iter().map(|r| &r.style) {
                        for (_, paint) in [(style.overprint_fill, &style.fill), (style.overprint_stroke, &style.stroke)].into_iter().filter(|p| p.0) {
                            self.overprinting(paint);
                        }
                    }
                    n.type_path_shape().is_none_or(|frame| self.visit(d, &frame, false))
                        && t.runs.iter().all(|r| {
                            self.paint(d, &r.style.fill)
                                && self.paint(d, &r.style.stroke)
                                && r.inline.as_ref().is_none_or(|a| self.symbol(d, &a.symbol))
                        })
                }
                NodeKind::SymbolInstance { symbol, .. } => {
                    // The paints of the instance overprint only as the art that they color does.
                    if self.symbol_overprints(symbol) {
                        n.appearance.items.iter().for_each(|i| self.overprinting(i.paint()));
                        e.symbol_overrides.iter().flat_map(|o| [&o.fill, &o.stroke]).flatten().for_each(|p| self.overprinting(p));
                    }
                    e.symbol_overrides
                        .iter()
                        .all(|o| o.blend.is_none_or(|mode| self.takes(mode)) && [&o.fill, &o.stroke].into_iter().flatten().all(|p| self.paint(d, p)))
                        && self.symbol(d, symbol)
                }
                NodeKind::Image(_) => self.image(d, n),
                _ => true,
            };
        shown && self.members(d, n)
    }

    /// [`Self::visit`] for the members of `n`. The steps of a blend also draw the hidden objects and the
    /// guides in its keys ([`any_drawn_member`]). `false` too past [`Self::step_objects_left`].
    fn members(&mut self, d: &Document, n: &Node) -> bool {
        if !matches!(n.kind, NodeKind::Blend { .. }) {
            return n.children().is_none_or(|ch| ch.iter().all(|c| self.visit(d, c, false)));
        }
        let StepObjectsLeft(left) = self.step_objects_left.clone();
        let found = RefCell::new(self);
        !any_drawn_member(n, |c| !found.borrow_mut().visit(d, c, false), &left)
    }

    fn item(&mut self, d: &Document, item: &AppearanceItem) -> bool {
        if !effects::paints(item) {
            return true;
        }
        if item.overprint() {
            self.overprinting(item.paint());
        }
        let (blend, brushed) = match item {
            AppearanceItem::Fill(l) => {
                if let Some((corners, _)) = l.mesh_inks.as_ref().and_then(|inks| inks.of(&l.paint)) {
                    for name in corners.iter().filter_map(|(_, swatch, tint)| swatch.as_deref().filter(|_| *tint > 0.0)) {
                        self.ink(d, name);
                        if l.overprint && self.on_process_plates.contains(name) {
                            self.overprinting_plates.insert(name.to_owned());
                        }
                    }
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
                    || d.patterns.iter().find(|p| p.name == *pattern).is_none_or(|p| p.color_roots().all(|n| self.visit(d, n, true)))
            }
            _ => true,
        }
    }

    /// Whether a hue segment touching a kept spot ink or Registration needs a color mix beyond
    /// the stop inks. Freeform gradients ignore the interpolation method.
    fn mixes_hues(&self, d: &Document, g: &Gradient) -> bool {
        let kept = |name: &str| spot_color(d, name).is_some() && self.converted.is_none_or(|converted| !converted.contains(name));
        let linked =
            |s: &GradientStop| s.swatch.as_deref().is_some_and(|name| name == REGISTRATION || kept(name) || self.on_process_plates.contains(name));
        g.method.is_hue()
            && g.kind != GradientKind::Freeform
            && g.stops.windows(2).any(|w| w.iter().any(linked) && stops_need_color_mix(g.method, &w[0], &w[1]))
    }

    /// Whether a fill, stroke, character or image color in the art of symbol `name`, or of a symbol in
    /// it, overprints. False without [`Self::definitions`].
    fn symbol_overprints(&mut self, name: &str) -> bool {
        self.definitions.as_mut().is_some_and(|definitions| definitions.any(name, Question::Overprints))
    }

    /// Note the resources of symbol `name` and what its art shows, as [`Self::visit`] does.
    fn symbol(&mut self, d: &Document, name: &str) -> bool {
        !self.symbols.insert(name.to_owned()) || d.symbols.iter().find(|s| s.name == name).is_none_or(|s| self.visit(d, &root_shown(&s.art), true))
    }

    /// Note the spot inks of image `n`'s own plates; `false` when flattening can't read them, but for
    /// those of inks that are converted. Raster effects draw an image in its composite colors when its
    /// plates can't be read, or when `separate` has none of their inks.
    fn image(&mut self, d: &Document, n: &Node) -> bool {
        if self.separate.is_some_and(BTreeSet::is_empty) {
            return true;
        }
        let (inks, read) = plate_inks(d, n);
        let Some(converted) = self.converted else {
            let kept: Vec<String> = inks.into_iter().filter(|ink| read && self.separate.is_none_or(|s| s.contains(ink))).collect();
            // The colors of an RGB document can't hold the amounts that an image's process plates print.
            let separated = || matches!(&n.kind, NodeKind::Image(im) if d.image_blob(im).is_some_and(ImageBlob::is_separated)) && !colorized(d, n);
            self.image_plates |= !kept.is_empty() || (self.separate.is_some() && d.color_mode == ColorMode::Rgb && separated());
            self.inks.extend(kept);
            return true;
        };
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
    walk_with_enabled_masks(n, &mut |n| {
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

/// Unlink the paints of `n` and its members that knock out from the swatches that `prints` accepts.
/// The paints of a symbol instance that has no copy of its symbol ([`copy_symbols`]) overprint when its
/// symbol is in `overprinting`. Returns whether there was one that knocks out.
fn leave_knockouts_out(n: &mut Node, prints: &dyn Fn(&str) -> bool, overprinting: &BTreeSet<&str>) -> bool {
    let unlink = |swatch: &mut Option<String>| swatch.take_if(|name| prints(name)).is_some();
    let unlink_paint = |p: &mut Paint| match p {
        Paint::Solid { swatch, .. } => unlink(swatch),
        Paint::Gradient(g) => {
            let mut found = false;
            for s in &mut g.gradient.stops {
                found |= unlink(&mut s.swatch);
            }
            found
        }
        _ => false,
    };
    let shows_overprints = matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if overprinting.contains(symbol.as_str()));
    let mut found = false;
    let frame = match &mut n.kind {
        NodeKind::Text(t) => {
            for r in &mut t.runs {
                found |= !r.style.overprint_fill && unlink_paint(&mut r.style.fill);
                found |= !r.style.overprint_stroke && unlink_paint(&mut r.style.stroke);
            }
            t.type_path_paint.as_deref_mut()
        }
        NodeKind::Mesh(m) => {
            m.points.iter_mut().for_each(|p| found |= unlink(&mut p.swatch));
            None
        }
        _ => None,
    };
    for item in n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|a| &mut a.items)) {
        if shows_overprints || item.overprint() {
            continue;
        }
        if let AppearanceItem::Fill(fill) = item
            && let Some((corners, _)) = fill.mesh_inks.as_ref().and_then(|inks| inks.of(&fill.paint))
            && corners.iter().any(|(_, name, _)| name.as_deref().is_some_and(prints))
        {
            fill.mesh_inks = None;
            found = true;
        }
        found |= unlink_paint(item.paint_mut());
    }
    if !shows_overprints && !n.extras().symbol_overrides.is_empty() {
        for o in &mut n.extras_mut().symbol_overrides {
            for p in [&mut o.fill, &mut o.stroke].into_iter().flatten() {
                found |= unlink_paint(p);
            }
        }
    }
    if n.extras().colorize.is_some() && !n.colorize_overprints() {
        found |= n.extras_mut().colorize.as_deref_mut().is_some_and(unlink_paint);
    }
    for c in n.children_mut().into_iter().flatten() {
        found |= leave_knockouts_out(Arc::make_mut(c), prints, overprinting);
    }
    found
}

/// Where [`keep_overprints`] finds a paint.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// A fill, stroke or character, also of an area type frame or a type path.
    Row,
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
    for item in n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|a| &mut a.items)) {
        let kept = keeps(item.paint(), Place::Row);
        *item.overprint_mut() &= kept;
    }
    if n.colorize_overprints() && !n.extras().colorize.as_deref().is_some_and(|p| keeps(p, Place::Image)) {
        n.extras_mut().colorize_overprint = false;
    }
    if n.extras().mask.as_ref().is_some_and(|m| !m.disabled)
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

/// What some art prints besides its process colors ([`Spots::plates`]).
pub struct Plates {
    /// Each spot ink with its [`coverage`].
    spots: Vec<(String, Vec<u8>)>,
    fixed: Option<FixedPlates>,
}

/// The amounts of Registration and of the spot swatches named like a process ink. An empty plate has
/// none.
struct FixedPlates {
    /// The [`coverage`] of the cyan, magenta, yellow and black plates.
    process: [Vec<u8>; 4],
    /// How much of each of those overprints: of that part and the art's process ink the larger prints,
    /// not the sum.
    overprinting: [Vec<u8>; 4],
    /// The spot plates with nothing else of the art, by name, and the [`coverage`] of each of them.
    others: Vec<String>,
    every_plate: Vec<u8>,
}

impl FixedPlates {
    /// The images that print these amounts over the process colors `px` of the same art, which it
    /// leaves only the rest of each process ink in: one, and more for the spot plates that the first has
    /// no room for ([`other_plates`]). `None` when an image can't be made.
    fn over(self, px: &mut InkPixels) -> Option<Vec<ImageBlob>> {
        let (width, height) = px.size();
        let samples = px.alpha().len();
        let within = |mut cover: Vec<u8>, alpha: &[u8]| {
            cover.resize(samples, 0);
            cover.iter_mut().zip(alpha).for_each(|(c, a)| *c = divided(*c, *a));
            cover
        };
        let process = self.process.map(|cover| within(cover, px.alpha()));
        let overprinting = self.overprinting.map(|cover| within(cover, px.alpha()));
        px.leave_room(&process, &overprinting);
        let every_plate = within(self.every_plate, px.alpha());
        let image = |process: [Vec<u8>; 4], others: &[String]| {
            let process = cms::PROCESS_PLATES.into_iter().map(str::to_owned).zip(process);
            let others = others.iter().map(|name| (name.clone(), every_plate.clone()));
            let plates = process.chain(others).map(|(name, data)| InkPlate { name, cmyk: [0.0; 4], data }).collect();
            ImageBlob::separated_tiff(&Separated::new(width, height, plates)?, None, &[])
        };
        let mut others = self.others.chunks(other_plates(samples as u64));
        let mut images = vec![image(process, others.next().unwrap_or_default())?];
        for others in others {
            vectorcraft_doc::cancel::check().ok()?;
            images.push(image(std::array::from_fn(|_| vec![0; samples]), others)?);
        }
        Some(images)
    }

    fn is_blank(&self) -> bool {
        // A process plate without a swatch of its own holds what `every_plate` does.
        self.process.iter().flatten().all(|c| *c == 0)
    }
}

/// The images of raster effects that keep spot inks, as a group: the process colors at the bottom,
/// then each ink of `plates` multiplied over them, and images with plates of their own for what
/// Registration and the swatches named like a process ink print. Art in one solid ink
/// only needs that ink's image. Where the art is see-through, the images are opaque and an opacity
/// mask holds the art's alpha: multiplied over the process colors alone, an ink leaves what is below
/// the art as it is. `place` makes the image node of the pixels it is given. Where no plate holds any
/// ink, the process colors alone when `keeps_process`, for art that looks different when drawn at
/// once ([`Spots::keeps_process`]), else `None`. `None` too when an image can't be made.
pub fn group(
    d: &mut Document,
    mut process: Process,
    plates: Plates,
    keeps_process: bool,
    place: &dyn Fn(&mut Document, ImageBlob) -> Node,
) -> Option<Node> {
    let Plates { spots: mut plates, fixed } = plates;
    plates.retain(|(_, cover)| cover.iter().any(|c| *c > 0));
    let fixed = match fixed.filter(|fixed| !fixed.is_blank()) {
        Some(fixed) => {
            let Process::Inks(px) = &mut process else { return None };
            fixed.over(px)?
        }
        None => vec![],
    };
    let (width, height) = process.size()?;
    let alpha = process.alpha();
    let image = |layout: ChannelLayout, data: Vec<u8>| -> Option<ImageBlob> {
        let img = craft_image_codecs::Image::from_raw(width, height, layout, SampleType::U8, data).ok()?;
        craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).ok().map(ImageBlob::png)
    };
    let alone = match &plates[..] {
        _ if !fixed.is_empty() => false,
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
        let blob = match &process {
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
    for blob in fixed {
        let mut node = place(d, blob);
        node.blend = BlendMode::Multiply;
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
mod tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeId};

    use super::*;

    /// The blends in some art share the limit on the objects in the steps that they make from hidden keys.
    /// Art past it is not drawn ink by ink.
    #[test]
    fn blends_share_the_limit_on_step_objects() {
        let blend = |id: u64| {
            let key = |id| {
                let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                let mut key = Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
                key.visible = false;
                Arc::new(key)
            };
            let spec = BlendSpec { spacing: BlendSpacing::Steps(1), no_spine: true, ..Default::default() };
            Arc::new(Node::new(NodeId(id), NodeKind::Blend { children: vec![key(id + 1), key(id + 2)], spec: Box::new(spec) }))
        };
        let (d, art) = (Document::new(20.0, 20.0), Node::group(NodeId(1), vec![blend(10), blend(20)]));
        let visits = |step_objects_left| Found { step_objects_left, ..Default::default() }.visit(&d, &art, true);
        let left = |count| StepObjectsLeft(Rc::new(Cell::new(count)));
        assert_eq!([visits(left(2)), visits(left(1))], [true, false]);
        assert!(visits(StepObjectsLeft::default()), "a new search");
    }
}
