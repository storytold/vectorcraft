//! Separations: the inks of a job ([`print_inks`]) and the document as one ink's plate, every
//! colour (and image pixel) replaced by the grey of that ink's coverage. An image placed from a
//! DCS file prints its own plates ([`vectorcraft_doc::separated`]).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_color::cms::{self, Cms, Model, ProfileKind};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, GradientKind, GradientStop, Paint};
use vectorcraft_doc::inks::{Link, StopPlates, inks, plates, spot_color, stop_inks, visit_node_colors};
use vectorcraft_doc::overprint::{
    DiscardWhite, colorized_shown_key, darken_overprints, image_overprints_whole, image_row_draws, is_black_ink, is_colorized_image, refuses_colorize,
};
use vectorcraft_doc::{AppearanceItem, ColorMode, Document, ImageBlob, Node, NodeKind, PatternDef, SYMBOL_SIZES, Symbol, cancel};

use super::{DEFAULT_FREQUENCY, InkSettings, PrintInk, PrintSettings};

/// The options of [`super::PrintOutput::inks`] by ink name, the first for a name winning: looked
/// up, not searched for each ink.
fn ink_options(set: &PrintSettings) -> HashMap<&str, &InkSettings> {
    let mut options = HashMap::new();
    for o in &set.output.inks {
        options.entry(o.name.as_str()).or_insert(o);
    }
    options
}

/// The inks of a separation of `doc`: the process inks, then one per spot swatch (none for a spot
/// ink that prints as process, [`document_inks`]), with the options of
/// [`super::PrintOutput::inks`]; and the notes of [`document_inks`].
pub fn print_inks(doc: &Document, set: &PrintSettings) -> (Vec<PrintInk>, Vec<String>) {
    let (mut list, notes) = document_inks(doc, set);
    list.retain(|p| !p.convert_to_process);
    (list, notes)
}

/// Every ink of `doc` as a separation lists it: the process inks, then one per spot swatch, with
/// the options of [`super::PrintOutput::inks`]. A spot ink prints as process inks
/// ([`PrintInk::convert_to_process`]) with Convert All Spot Colors to Process or its own
/// `convertToProcess`; its other options are kept for when it prints as a spot ink again. Notes:
/// one warning naming the options that name no ink, and one naming the process inks whose
/// options ask for a conversion they don't take.
pub fn document_inks(doc: &Document, set: &PrintSettings) -> (Vec<PrintInk>, Vec<String>) {
    let out = &set.output;
    let options = ink_options(set);
    let list: Vec<PrintInk> = plates(doc)
        .into_iter()
        .map(|p| {
            let o = options.get(p.name.as_str()).copied();
            PrintInk {
                print: o.is_none_or(|o| o.print),
                frequency: o.and_then(|o| o.frequency).unwrap_or(DEFAULT_FREQUENCY),
                angle: o.and_then(|o| o.angle).unwrap_or_else(|| PrintInk::default_angle(&p.name)),
                convert_to_process: p.spot && (out.spots_to_process || o.is_some_and(|o| o.convert_to_process)),
                spot: p.spot,
                name: p.name,
            }
        })
        .collect();
    let few = |all: Vec<&str>| {
        let more = all.len().saturating_sub(MAX_NAMED);
        let shown = all.into_iter().take(MAX_NAMED).map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ");
        if more > 0 { format!("{shown} and {more} more") } else { shown }
    };
    // One warning for all the options naming no ink, each list cut short: the options and the
    // inks both come from the file. A spot ink printing as process is still an ink of the job.
    let names: BTreeSet<&str> = list.iter().map(|p| p.name.as_str()).collect();
    let unknown: Vec<&str> = out.inks.iter().map(|i| i.name.as_str()).filter(|n| !names.contains(n)).collect();
    let mut notes = vec![];
    if !unknown.is_empty() {
        let inks = few(list.iter().map(|p| p.name.as_str()).collect());
        notes.push(format!("there is no ink named {} to print (inks: {inks})", few(unknown)));
    }
    let process: Vec<&str> =
        list.iter().filter(|p| !p.spot && options.get(p.name.as_str()).is_some_and(|o| o.convert_to_process)).map(|p| p.name.as_str()).collect();
    if !process.is_empty() {
        notes.push(format!("{} print as process inks already: only spot inks convert to process", few(process)));
    }
    (list, notes)
}

/// The most names a warning of [`print_inks`] lists.
const MAX_NAMED: usize = 10;

/// The colour settings separations of `doc` convert with: the document's colour spaces
/// ([`crate::output::document_cms`]), with the printer profile as their CMYK profile when it is a
/// CMYK one.
fn separation_cms(doc: &Document, set: &PrintSettings) -> Arc<Cms> {
    let (own, _) = crate::output::document_cms(doc);
    match cms::profile(set.color.profile.trim()) {
        Some(p) if p.kind == ProfileKind::Cmyk && cms::canonical_name(&own.settings().cmyk) != p.name => {
            let settings = cms::ColorSettings { cmyk: p.name, ..own.settings().clone() };
            Cms::new(&settings).map_or(own, Arc::new)
        }
        _ => own,
    }
}

/// Separates colours into inks as the job's colour options say.
pub(crate) struct Separator<'a> {
    pub doc: &'a Document,
    cms: Arc<Cms>,
    set: &'a PrintSettings,
    mask_brushes: MaskBrushes,
    /// The inks whose own options convert them to process ([`InkSettings::convert_to_process`]).
    converted: HashSet<&'a str>,
    /// The plates are written as PostScript, which has no blending modes.
    postscript: bool,
}

impl<'a> Separator<'a> {
    pub fn new(doc: &'a Document, set: &'a PrintSettings, postscript: bool) -> Self {
        let converted = ink_options(set).into_iter().filter(|(_, o)| o.convert_to_process).map(|(name, _)| name).collect();
        Self { doc, cms: separation_cms(doc, set), set, converted, postscript, mask_brushes: MaskBrushes::new(doc) }
    }

    /// Whether colors linked to swatch `name` print as process inks: every swatch but
    /// Registration with Convert All Spot Colors to Process, else the inks converted one by one.
    /// A link to a process swatch separates as its color either way.
    fn converts(&self, name: &str) -> bool {
        name != REGISTRATION && (self.set.output.spots_to_process || self.converted.contains(name))
    }

    /// How much of ink `plate` colour `c` (with swatch link `link`) prints, 0..1.
    fn ink(&self, plate: &str, c: &Color, link: Link) -> f32 {
        let color = &self.set.color;
        // Spot colors as process lose their link; Registration always keeps its.
        let link = link.filter(|(name, _)| !self.converts(name));
        // Without Preserve Numbers, CMYK colours are separated again from their appearance.
        let lab;
        let c = if !color.preserve_numbers && matches!(c, Color::Cmyk { .. }) {
            lab = self.cms.convert(c, Model::Lab, color.intent);
            &lab
        } else {
            c
        };
        inks(self.doc, &self.cms, c, link, color.intent).on_plate(plate)
    }

    /// [`Self::ink`] of a colour that prints process plates `plates` with its spot tint
    /// ([`stop_inks`]): the spot plate prints the tint and the process plates print `plates`. When
    /// its spot ink prints as process, each process plate prints `plates` layered with the spot
    /// tint's process equivalent, as a separated image's plates layer
    /// ([`vectorcraft_doc::separated::Separated::coverage_as`]).
    fn stop_ink(&self, plate: &str, c: &Color, link: Link, plates: StopPlates) -> f32 {
        let own = stop_inks(self.doc, &self.cms, c, link, plates, self.set.color.intent);
        let (Some(_), Some((name, tint))) = (plates, own.spot.as_ref()) else {
            return self.ink(plate, c, link);
        };
        if !self.converts(name) {
            return own.on_plate(plate);
        }
        let Some(i) = cms::PROCESS_PLATES.iter().position(|p| *p == plate) else {
            return 0.0;
        };
        let spot = spot_color(self.doc, name).map_or(0.0, |s| self.ink(plate, &s.tinted(*tint), None));
        1.0 - (1.0 - own.cmyk[i]) * (1.0 - spot)
    }

    /// Recolour `n`'s subtree as plate `plate`: the grey of each colour's coverage, unlinked and
    /// without process plates.
    pub fn node(&self, plate: &str, n: &mut Node) {
        visit_node_colors(n, &mut |c, swatch, tint, plates| {
            *c = Color::Gray { k: self.stop_ink(plate, c, swatch.as_deref().map(|s| (s, *tint)), *plates) };
            *swatch = None;
            *tint = 1.0;
            *plates = None;
        });
    }

    /// Whether paint `p` puts none of ink `plate` down: a solid color, a gradient whose every stop
    /// does, or a freeform gradient with color points whose every point does (points carry no
    /// swatch link). Any ink above zero puts ink down, except on PostScript plates for a color that
    /// counts as 100% black ([`vectorcraft_doc::overprint::is_black_ink`], as
    /// [`vectorcraft_doc::overprint::OverprintBlack::default`] judges it) and is not linked to a
    /// spot swatch or to Registration: up to the half a percent of another ink such a black may
    /// carry counts as none. A link to a swatch the document lacks separates as the color's own
    /// values, so such a black counts as unlinked.
    fn no_ink(&self, plate: &str, p: &Paint) -> bool {
        match p {
            Paint::Solid { color, swatch, tint } => {
                self.none(color, self.process(swatch.as_deref()), self.ink(plate, color, swatch.as_deref().map(|s| (s, *tint))))
            }
            Paint::Gradient(g) => match g.freeform.as_ref().filter(|f| g.gradient.kind == GradientKind::Freeform && !f.points.is_empty()) {
                Some(f) => f.points.iter().all(|pt| self.point_none(plate, &pt.color)),
                None => !g.gradient.stops.is_empty() && g.gradient.stops.iter().all(|s| self.stop_none(plate, s)),
            },
            _ => false,
        }
    }

    /// Whether a color linked to swatch `swatch` separates as process inks: no link, or a link
    /// to a process swatch or to one the document lacks, other than Registration.
    fn process(&self, swatch: Option<&str>) -> bool {
        swatch.is_none_or(|n| n != REGISTRATION && self.doc.swatch(n).is_none_or(|w| !w.spot))
    }

    /// Whether `ink` of color `c` (separating as process inks when `process` is true) counts as
    /// none, as [`Self::no_ink`] says.
    fn none(&self, c: &Color, process: bool, ink: f32) -> bool {
        ink <= 0.0 || (self.postscript && process && ink <= 0.005 && is_black_ink(c, 1.0, false))
    }

    /// Whether gradient stop `s` puts none of ink `plate` down, as [`Self::no_ink`] says.
    fn stop_none(&self, plate: &str, s: &GradientStop) -> bool {
        let ink = self.stop_ink(plate, &s.color, s.swatch.as_deref().map(|n| (n, s.tint)), s.plates);
        self.none(&s.color, s.plates.is_none() && self.process(s.swatch.as_deref()), ink)
    }

    /// Whether a freeform gradient's point of color `c` puts none of ink `plate` down, as
    /// [`Self::no_ink`] says.
    fn point_none(&self, plate: &str, c: &Color) -> bool {
        self.none(c, true, self.ink(plate, c, None))
    }

    /// On a PostScript plate, make paper white the stops and points of overprinting gradient `p`
    /// that put none of ink `plate` down while others do ([`Self::no_ink`]'s rule for each): the
    /// writer leaves the plate below as it is where the gradient is paper white.
    fn clear_inkless_stops(&self, plate: &str, p: &mut Paint) {
        let Paint::Gradient(g) = p else { return };
        if !self.postscript {
            return;
        }
        let paper = Color::Gray { k: 0.0 };
        match g.freeform.as_mut().filter(|f| g.gradient.kind == GradientKind::Freeform && !f.points.is_empty()) {
            Some(f) => {
                for pt in f.points.iter_mut().filter(|pt| self.point_none(plate, &pt.color)) {
                    pt.color = paper;
                }
            }
            None => {
                for s in g.gradient.stops.iter_mut().filter(|s| self.stop_none(plate, s)) {
                    *s = GradientStop { color: paper, swatch: None, tint: 1.0, plates: None, ..s.clone() };
                }
            }
        }
    }

    /// Overprinting fills and strokes of `a`'s subtree with a Normal blending mode, and
    /// overprinting character fills and strokes, that put none of ink `plate` down leave its plate
    /// as it is: they are drawn as nothing on it. Paper white ones that `discard_white` knocks out
    /// ([`DiscardWhite::discards`]) stop overprinting instead, and knock out the ink below them on
    /// the plate as in composite output. A writer without blending modes (PostScript) then keeps the ink below them,
    /// where it would draw their Darken as a knockout. One that puts any ink down is drawn, and on
    /// a PostScript plate its ink replaces the ink below, as a nonzero component of an overprinting
    /// color replaces the backdrop's with overprint mode 1 (ISO 32000-1, 11.7.4.2). On a
    /// PostScript plate, the stops and points of such a gradient that put none of the ink down
    /// become paper white ([`Self::clear_inkless_stops`]), which the writer leaves out there. A
    /// colorized image that overprints as a whole ([`image_overprints_whole`]) and whose color puts
    /// none of the ink down is hidden on the plate once none of its rows draws there; while a row
    /// draws, the PostScript writer leaves out the image's paper-white pixels and draws the row.
    /// A colorized image that does not overprint as a whole, or whose pixels don't take its color
    /// ([`refuses_colorize`]) and so print as they are, knocks out on the plate.
    fn clear_inkless_overprints(&self, plate: &str, a: &mut Arc<Node>, discard_white: &DiscardWhite) {
        let inkless = |overprint: bool, p: &Paint| overprint && !p.is_none() && !discard_white.discards(p) && self.no_ink(plate, p);
        let n = Arc::make_mut(a);
        let whole = image_overprints_whole(n, discard_white, &self.doc.images);
        if n.colorize_overprints() && !whole {
            n.extras_mut().colorize_overprint = false;
        }
        let image = whole && n.extras().colorize.as_deref().is_some_and(|p| self.no_ink(plate, p));
        for it in &mut n.appearance.items {
            if it.overprint() && discard_white.discards(it.paint()) {
                *it.overprint_mut() = false;
            }
            let normal = match it {
                AppearanceItem::Fill(l) => l.blend == BlendMode::Normal,
                AppearanceItem::Stroke(l) => l.blend == BlendMode::Normal,
            };
            if normal && inkless(it.overprint(), it.paint()) {
                *it.paint_mut() = Paint::None;
            } else if normal && it.overprint() {
                self.clear_inkless_stops(plate, it.paint_mut());
            }
        }
        if image && !n.appearance.items.iter().any(image_row_draws) {
            n.visible = false;
        }
        if let NodeKind::Text(t) = &mut n.kind {
            for r in &mut t.runs {
                r.style.overprint_fill &= !discard_white.discards(&r.style.fill);
                r.style.overprint_stroke &= !discard_white.discards(&r.style.stroke);
                if inkless(r.style.overprint_fill, &r.style.fill) {
                    r.style.fill = Paint::None;
                } else if r.style.overprint_fill {
                    self.clear_inkless_stops(plate, &mut r.style.fill);
                }
                if inkless(r.style.overprint_stroke, &r.style.stroke) {
                    r.style.stroke = Paint::None;
                } else if r.style.overprint_stroke {
                    self.clear_inkless_stops(plate, &mut r.style.stroke);
                }
            }
        }
        for c in n.children_mut().into_iter().flatten() {
            self.clear_inkless_overprints(plate, c, discard_white);
        }
    }

    /// The document as plate `plate`: art, symbols, pattern tiles and images in the grey of the
    /// ink's coverage. Overprinting fills and strokes darken, so where they have none of this
    /// ink the plate below shows through instead of being knocked out.
    pub fn plate(&self, plate: &str) -> Document {
        self.plate_inner(plate, false)
    }

    /// Print planning stops between native plane reads and returns no partial document.
    pub fn plate_cancellable(&self, plate: &str) -> Result<Document, cancel::Cancelled> {
        cancel::check()?;
        let document = self.plate_inner(plate, true);
        cancel::check()?;
        Ok(document)
    }

    fn plate_inner(&self, plate: &str, cancellable: bool) -> Document {
        let mut d = self.doc.clone();
        let discard_white = DiscardWhite::printing(&d, |n| !self.converts(n));
        let mut colorized = BTreeMap::new();
        let mut masks = MaskArt::new(self.doc, &self.mask_brushes);
        let nodes = d.layers.iter_mut().chain(d.symbols.iter_mut().map(|s| &mut s.art)).chain(d.patterns.iter_mut().flat_map(|p| p.art.iter_mut()));
        for n in nodes {
            keep_mask_pixels(n, &mut masks);
            self.clear_inkless_overprints(plate, n, &discard_white);
            darken_overprints(n, &discard_white, &d.images);
            self.node(plate, Arc::make_mut(n));
            keep_colorized_pixels(n, &d.images, &mut colorized, &mut masks.taken);
        }
        // A colorized image's pixels say where its color prints, on every plate, and a mask's say
        // where its object shows: they are kept under their own key, and only the color is
        // separated.
        let mut kept = BTreeMap::new();
        for (source, key) in colorized {
            if let Some(blob) = d.images.get(&source) {
                kept.insert(key, blob.clone());
            }
        }
        // A DCS file's image prints its own plates: a spot plate on its ink when the job prints
        // that ink as a spot ink, else as its process equivalent.
        let spots: BTreeSet<String> = plates(self.doc).into_iter().filter(|p| p.spot && !self.converts(&p.name)).map(|p| p.name).collect();
        let own = |name: &str| spots.contains(name);
        // A spot plate printing as process prints as the document's swatch of its ink does, when
        // there is one; else as the process equivalent its file gives.
        let equivalent = |p: &vectorcraft_doc::separated::InkPlate| match self.doc.swatch(&p.name).and_then(|w| Some((w.paint.color()?, w.spot))) {
            Some((c, spot)) => {
                let c = self.doc.linked_color(c, spot);
                cms::PROCESS_PLATES.map(|q| self.ink(q, &c, None))
            }
            None => p.cmyk,
        };
        for blob in d.images.values_mut() {
            let separated = if cancellable {
                match blob.separated_cancellable() {
                    Ok(planes) => planes,
                    // The wrapper checks cancellation and discards this unfinished document.
                    Err(_) => return d,
                }
            } else {
                blob.separated()
            };
            if let Some(s) = separated {
                if let Some(gray) = s.plate_png(plate, &own, &equivalent) {
                    *blob = gray;
                }
                continue;
            }
            let gray = blob.map_rgb(|[r, g, b]| {
                let rgb = |v: u8| v as f32 / 255.0;
                let v = (255.0 * (1.0 - self.ink(plate, &Color::rgb(rgb(r), rgb(g), rgb(b)), None))).round() as u8;
                [v; 3]
            });
            if let Some(gray) = gray {
                *blob = gray;
            }
        }
        d.images.extend(kept);
        masks.finish(&mut d);
        // Every colour is a grey now: nothing to separate on the way out.
        d.color_mode = ColorMode::Rgb;
        d
    }
}

/// Point the colorized images in `n`'s subtree at private keys, collecting the mapping in
/// `keys`. A colorized image with a color mask is separated as it shows: its masked pixels
/// ([`Document::shown_image`]). An image whose pixels it shows in `images` don't take its colorize
/// paint ([`ImageBlob::takes_colorize`]) loses the paint instead, and is separated as the image it
/// shows.
/// Those in an opacity mask's art ([`keep_mask_pixels`]) are kept too.
fn keep_colorized_pixels(n: &mut Arc<Node>, images: &BTreeMap<String, ImageBlob>, keys: &mut BTreeMap<String, String>, taken: &mut BTreeSet<String>) {
    if !is_colorized_image(n) && n.children().is_none_or(|ch| ch.is_empty()) {
        return;
    }
    let node = Arc::make_mut(n);
    let shown = colorized_shown_key(node, images);
    if refuses_colorize(node, images) {
        node.extras_mut().colorize = None;
    }
    if let Some(key) = shown.filter(|key| is_colorized_image(node) && images.contains_key(key)) {
        if let Some(e) = node.extras_if_any() {
            e.color_mask = None;
        }
        if let NodeKind::Image(im) = &mut node.kind {
            let private = keys.entry(key).or_insert_with_key(|source| {
                let name = private_key(source, "colorized", |n| taken.contains(n));
                taken.insert(name.clone());
                name
            });
            im.key.clone_from(private);
        }
    }
    if let Some(ch) = node.children_mut() {
        for c in ch.iter_mut() {
            keep_colorized_pixels(c, images, keys, taken);
        }
    }
}

/// Masks retain their source pixels under separate keys, even when artwork shares a blob.
fn keep_mask_pixels(n: &mut Arc<Node>, masks: &mut MaskArt<'_>) {
    let node = Arc::make_mut(n);
    if let Some(mask) = node.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        keep_mask_art(&mut mask.art, masks);
    }
    for child in node.children_mut().into_iter().flatten() {
        keep_mask_pixels(child, masks);
    }
}

/// Copies referenced definitions once, preserving sharing and cycles without expanding art.
struct MaskArt<'a> {
    doc: &'a Document,
    taken: BTreeSet<String>,
    symbol_defs: BTreeMap<&'a str, &'a Symbol>,
    pattern_defs: BTreeMap<&'a str, &'a PatternDef>,
    brush_resources: &'a MaskBrushes,
    images: BTreeMap<String, ImageBlob>,
    image_keys: BTreeMap<String, String>,
    symbols: BTreeMap<String, String>,
    pending: Vec<String>,
    patterns: BTreeMap<String, String>,
    pending_patterns: Vec<String>,
    brushes: BTreeMap<String, String>,
    pending_brushes: Vec<String>,
}

struct MaskBrushes {
    definitions: Vec<vectorcraft_brush::Brush>,
    stored_slots: Vec<usize>,
    indices: BTreeMap<String, usize>,
    masked: Vec<usize>,
}

impl MaskBrushes {
    fn new(doc: &Document) -> Self {
        let (definitions, stored_slots) =
            doc.unknown.get(vectorcraft_brush::DOC_KEY).map(vectorcraft_brush::parse_library_with_slots).unwrap_or_default();
        let mut indices = BTreeMap::new();
        let mut masked = vec![];
        for (index, brush) in definitions.iter().enumerate() {
            indices.insert(brush.name.clone(), index);
            let mut has_mask = false;
            for root in brush.art() {
                root.walk(&mut |node| has_mask |= node.extras().mask.is_some());
            }
            if has_mask {
                masked.push(index);
            }
        }
        Self { definitions, stored_slots, indices, masked }
    }
}

impl<'a> MaskArt<'a> {
    fn new(doc: &'a Document, brush_resources: &'a MaskBrushes) -> Self {
        let mut symbol_defs = BTreeMap::new();
        for symbol in &doc.symbols {
            symbol_defs.entry(symbol.name.as_str()).or_insert(symbol);
        }
        let mut pattern_defs = BTreeMap::new();
        for pattern in &doc.patterns {
            pattern_defs.entry(pattern.name.as_str()).or_insert(pattern);
        }
        // Reserve references as well as definitions: allocating a missing resource's name
        // would silently make it resolve to unrelated art in the returned document.
        let mut taken: BTreeSet<String> =
            doc.images.keys().cloned().chain(doc.symbols.iter().map(|s| s.name.clone())).chain(doc.patterns.iter().map(|p| p.name.clone())).collect();
        if let Some(sizes) = doc.unknown.get(SYMBOL_SIZES).and_then(|value| value.as_object()) {
            taken.extend(sizes.keys().cloned());
        }
        let brushes = &brush_resources.definitions;
        taken.extend(brushes.iter().map(|brush| brush.name.clone()));
        let roots = doc
            .layers
            .iter()
            .chain(doc.symbols.iter().map(|s| &s.art))
            .chain(doc.patterns.iter().flat_map(|p| &p.art))
            .chain(doc.graph_designs.iter().map(|g| &g.art))
            .chain(doc.mounted_art.iter().map(|(art, _)| art))
            .map(Arc::as_ref)
            .chain(brushes.iter().flat_map(|brush| brush.art()));
        for root in roots {
            vectorcraft_doc::swatches::walk_with_masks(root, &mut |node| {
                match &node.kind {
                    NodeKind::Image(image) => {
                        taken.insert(image.key.clone());
                    }
                    NodeKind::PlacedDocument(placed) => {
                        taken.insert(placed.key.clone());
                    }
                    NodeKind::SymbolInstance { symbol, .. } => {
                        taken.insert(symbol.clone());
                    }
                    NodeKind::Text(text) => {
                        taken.extend(text.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.clone()));
                    }
                    _ => {}
                }
                if let Some(mask) = &node.extras().color_mask {
                    taken.insert(mask.key.clone());
                }
                for item in &node.appearance.items {
                    if let AppearanceItem::Stroke(stroke) = item
                        && let Some(brush) = &stroke.brush
                    {
                        taken.insert(brush.clone());
                    }
                }
                for paint in vectorcraft_doc::swatches::node_paints(node).chain(vectorcraft_doc::swatches::override_paints(node)) {
                    if let Paint::Pattern { pattern, .. } = paint {
                        taken.insert(pattern.clone());
                    }
                }
            });
        }
        Self {
            doc,
            taken,
            symbol_defs,
            pattern_defs,
            brush_resources,
            images: BTreeMap::new(),
            image_keys: BTreeMap::new(),
            symbols: BTreeMap::new(),
            pending: vec![],
            patterns: BTreeMap::new(),
            pending_patterns: vec![],
            brushes: BTreeMap::new(),
            pending_brushes: vec![],
        }
    }

    fn symbol(&mut self, name: &mut String) {
        if !self.symbol_defs.contains_key(name.as_str()) {
            return;
        }
        if !self.symbols.contains_key(name) {
            let key = private_key(name, "opacity-mask", |n| self.taken.contains(n));
            self.taken.insert(key.clone());
            self.symbols.insert(name.clone(), key);
            self.pending.push(name.clone());
        }
        *name = self.symbols[name].clone();
    }

    fn paint(&mut self, paint: &mut Paint) {
        let Paint::Pattern { pattern, .. } = paint else { return };
        if !self.pattern_defs.contains_key(pattern.as_str()) {
            return;
        }
        if !self.patterns.contains_key(pattern) {
            let key = private_key(pattern, "opacity-mask", |n| self.taken.contains(n));
            self.taken.insert(key.clone());
            self.patterns.insert(pattern.clone(), key);
            self.pending_patterns.push(pattern.clone());
        }
        *pattern = self.patterns[pattern].clone();
    }

    fn brush(&mut self, name: &mut String) {
        let Some(&index) = self.brush_resources.indices.get(name.as_str()) else { return };
        if self.brush_resources.definitions[index].art().is_empty() {
            return;
        }
        let private = self.brushes.entry(name.clone()).or_insert_with(|| {
            let key = private_key(name, "opacity-mask", |key| self.taken.contains(key));
            self.taken.insert(key.clone());
            self.pending_brushes.push(name.clone());
            key
        });
        name.clone_from(private);
    }

    fn finish(mut self, d: &mut Document) {
        let mut updated_brushes = BTreeMap::new();
        for &index in &self.brush_resources.masked {
            let mut brush = self.brush_resources.definitions[index].clone();
            for node in brush.art_mut() {
                let mut art = Arc::new(node.clone());
                keep_mask_pixels(&mut art, &mut self);
                *node = Arc::unwrap_or_clone(art);
            }
            updated_brushes.insert(index, brush);
        }
        let mut private_brushes = vec![];
        while !self.pending.is_empty() || !self.pending_patterns.is_empty() || !self.pending_brushes.is_empty() {
            if let Some(source) = self.pending.pop()
                && let Some(&original) = self.symbol_defs.get(source.as_str())
            {
                let mut symbol = original.clone();
                symbol.name = self.symbols[&source].clone();
                keep_mask_art(&mut symbol.art, &mut self);
                // Keep the original 9-slice guides and instance settings.
                d.set_symbol_registration(&symbol.name, self.doc.symbol_registration(&source));
                d.set_symbol_export_type(&symbol.name, self.doc.symbol_export_type(&source));
                d.set_symbol_nine_slice(&symbol.name, self.doc.symbol_nine_slice(&source));
                d.set_symbol_pixel_aligned(&symbol.name, self.doc.symbol_pixel_aligned(&source));
                if let Some(sizes) = d.unknown.get_mut(SYMBOL_SIZES).and_then(|value| value.as_object_mut())
                    && let Some(size) = sizes.get(&source).cloned()
                {
                    sizes.insert(symbol.name.clone(), size);
                }
                d.symbols.push(symbol);
            } else if let Some(source) = self.pending_patterns.pop()
                && let Some(&original) = self.pattern_defs.get(source.as_str())
            {
                let mut pattern = original.clone();
                pattern.name = self.patterns[&source].clone();
                for art in &mut pattern.art {
                    keep_mask_art(art, &mut self);
                }
                d.patterns.push(pattern);
            } else if let Some(source) = self.pending_brushes.pop() {
                let mut brush = self.brush_resources.definitions[self.brush_resources.indices[&source]].clone();
                brush.name.clone_from(&self.brushes[&source]);
                for node in brush.art_mut() {
                    let mut art = Arc::new(node.clone());
                    keep_mask_art(&mut art, &mut self);
                    *node = Arc::unwrap_or_clone(art);
                }
                private_brushes.push(brush);
            }
        }
        if (!updated_brushes.is_empty() || !private_brushes.is_empty())
            && let Some(entries) = d.unknown.get_mut(vectorcraft_brush::DOC_KEY).and_then(|value| value.as_array_mut())
        {
            use vectorcraft_brush::serde_json::to_value;
            for (index, brush) in updated_brushes {
                if let (Some(entry), Ok(value)) = (entries.get_mut(self.brush_resources.stored_slots[index]), to_value(&brush)) {
                    *entry = value;
                }
            }
            entries.extend(private_brushes.into_iter().filter_map(|brush| to_value(brush).ok()));
            vectorcraft_brush::stored_art::StoredArt::persist_ids(d);
            vectorcraft_brush::keep_stroke_seed_names(d, &self.brushes);
        }
        d.images.extend(self.images);
    }
}

fn private_key(source: &str, role: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = format!("{}.{role}", source.replace('%', "%25").replace('\0', "%00"));
    if !taken(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}.{n}")).find(|key| !taken(key)).unwrap_or(base)
}

fn keep_mask_art(n: &mut Arc<Node>, masks: &mut MaskArt<'_>) {
    let images = &masks.doc.images;
    let node = Arc::make_mut(n);
    let shown = match &node.kind {
        NodeKind::Image(im) => {
            let color_mask = Document::color_mask_of(node).filter(|m| m.made_for(im) && images.contains_key(&m.key));
            Some(color_mask.map_or(&im.key, |m| &m.key).clone())
        }
        _ => None,
    };
    if let Some(shown) = shown
        && let Some(blob) = images.get(&shown)
    {
        let key = masks
            .image_keys
            .entry(shown.clone())
            .or_insert_with(|| {
                let key = private_key(&shown, "opacity-mask", |n| masks.taken.contains(n));
                masks.taken.insert(key.clone());
                key
            })
            .clone();
        masks.images.insert(key.clone(), blob.clone());
        if let NodeKind::Image(im) = &mut node.kind {
            im.key = key;
        }
        if let Some(extras) = node.extras_if_any() {
            extras.color_mask = None;
        }
    }
    for paint in vectorcraft_doc::swatches::node_paints_mut(node) {
        masks.paint(paint);
    }
    for item in &mut node.appearance.items {
        if let AppearanceItem::Stroke(stroke) = item
            && let Some(brush) = &mut stroke.brush
        {
            masks.brush(brush);
        }
    }
    if let Some(extras) = node.extras_if_any() {
        for paint in extras.symbol_overrides.iter_mut().flat_map(|o| [&mut o.fill, &mut o.stroke]).flatten() {
            masks.paint(paint);
        }
    }
    match &mut node.kind {
        NodeKind::SymbolInstance { symbol, .. } => masks.symbol(symbol),
        NodeKind::Text(text) => {
            for inline in text.runs.iter_mut().filter_map(|r| r.inline.as_mut()) {
                masks.symbol(&mut inline.symbol);
            }
        }
        _ => {}
    }
    if let Some(mask) = node.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        keep_mask_art(&mut mask.art, masks);
    }
    for child in node.children_mut().into_iter().flatten() {
        keep_mask_art(child, masks);
    }
}

#[cfg(test)]
mod mask_tests {
    use super::super::PrintSettings;
    use super::*;
    use crate::{ImportOptions, ImportReport, import_with_report};
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};

    #[test]
    fn preparing_a_brush_mask_keeps_unrecognized_library_entries() {
        use vectorcraft_brush::{Brush, BrushKind, DOC_KEY, Scatter};
        use vectorcraft_doc::{NodeId, OpacityMask};

        for scenario in ["untouched", "updated", "copied", "missing-image"] {
            let mut d = separation_report("/DeviceGray", 2, 8, "", "0080", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
            let mut image = None;
            d.walk(|node| {
                if matches!(node.kind, NodeKind::Image(_)) {
                    image = Some(node.clone());
                }
            });
            let image = image.unwrap();
            let NodeKind::Image(im) = &image.kind else { panic!("image") };
            let source_key = im.key.clone();
            let original = d.images[&source_key].clone();
            if scenario == "missing-image" {
                d.images.remove(&source_key);
            }
            let mut art = Node::group(NodeId(1), vec![]);
            if scenario != "untouched" {
                art.extras_mut().mask = Some(Box::new(OpacityMask::new(image, true)));
            }
            let brush = Brush { name: "Mask".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
            let other = serde_json::json!({"type": "future", "name": "Unrecognized", "data": [1, 2, 3]});
            let mut untouched = serde_json::to_value(Brush {
                name: "Plain".into(),
                kind: BrushKind::Scatter(Scatter { art: Node::group(NodeId(3), vec![]), ..Default::default() }),
            })
            .unwrap();
            untouched["futureField"] = serde_json::json!({"keep": true});
            let raw = serde_json::json!([other, untouched, null, brush, other]);
            d.unknown.insert(DOC_KEY.into(), raw.clone());
            if scenario == "copied" {
                let mut mask_art = Node::path(
                    d.alloc_id(),
                    craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)),
                    vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
                );
                for item in &mut mask_art.appearance.items {
                    if let AppearanceItem::Stroke(stroke) = item {
                        stroke.brush = Some("Mask".into());
                    }
                }
                let mut owner = Node::group(d.alloc_id(), vec![]);
                owner.extras_mut().mask = Some(Box::new(OpacityMask::new(mask_art, true)));
                d.insert(d.default_layer(), 0, owner).unwrap();
            }
            let settings = PrintSettings::default();
            let plate = Separator::new(&d, &settings, false).plate("SpotRed");
            let entries = plate.unknown[DOC_KEY].as_array().unwrap();
            for slot in [0, 1, 2, 4] {
                assert_eq!(entries[slot], raw[slot], "{scenario}: untouched slot {slot}");
            }
            assert_eq!(d.unknown[DOC_KEY], raw, "source library stays intact");
            let brushes = vectorcraft_brush::library(&plate);
            assert_eq!(brushes[1].name, "Mask", "updated brush keeps its slot");
            assert_eq!(entries.len(), if scenario == "copied" { 6 } else { 5 });
            if scenario == "untouched" {
                assert_eq!(plate.unknown[DOC_KEY], raw);
                continue;
            }
            for brush in &brushes[1..] {
                let mask = brush.art()[0].extras().mask.as_ref().unwrap();
                let NodeKind::Image(im) = &mask.art.kind else { panic!("image mask") };
                if scenario == "missing-image" {
                    assert_eq!(im.key, source_key);
                    assert!(!plate.images.contains_key(&im.key));
                } else {
                    assert_ne!(im.key, source_key);
                    assert_eq!(plate.images[&im.key], original);
                }
            }
        }
    }

    /// The imported images' blobs, in paint order.
    fn image_blobs(d: &Document) -> Vec<(ImageBlob, bool)> {
        let mut out = vec![];
        for l in &d.layers {
            l.walk(&mut |n| {
                if let NodeKind::Image(im) = &n.kind {
                    out.push((d.images[&im.key].clone(), n.extras().colorize.is_some()));
                }
            });
        }
        out
    }

    /// A synthetic image page with optional extra objects and its import diagnostics.
    fn separation_report(space: &str, w: u32, bpc: u8, more: &str, hex: &str, extra: &[&str], content: &str) -> ImportReport {
        let filter = if more.contains("/Filter") { "" } else { "/Filter /ASCIIHexDecode" };
        let image = format!(
            "<< /Type /XObject /Subtype /Image /Width {w} /Height 1 /ColorSpace {space} /BitsPerComponent {bpc} {more} {filter} /Length {} >>\nstream\n{hex}>\nendstream",
            hex.len() + 1
        );
        let resources = format!("/XObject << /Im1 {} 0 R >>", first_extra(1));
        let mut objects = vec![image.as_str()];
        objects.extend_from_slice(extra);
        let pdf = pdf_with(&[PdfPage { resources, ..PdfPage::new(100.0, 100.0, content) }], &objects, None);
        import_with_report(&pdf, &ImportOptions::default()).unwrap()
    }

    /// Mask instances use original pixels while ordinary instances still separate.
    #[test]
    fn symbol_opacity_masks_keep_private_pixels_and_nested_definitions() {
        use vectorcraft_doc::{NodeId, OpacityMask, Symbol};
        let instance = |name: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY });
        for scenario in ["shared", "cycle", "missing-image", "missing-symbol"] {
            let mut d = separation_report("/DeviceRGB", 2, 8, "", "FF00000000FF", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
            let mut source = None;
            d.walk(|n| {
                if matches!(n.kind, NodeKind::Image(_)) {
                    source = Some(n.clone());
                }
            });
            let source = source.unwrap();
            let NodeKind::Image(im) = &source.kind else { panic!("image") };
            let original = d.images[&im.key].clone();
            let collision = format!("{}.opacity-mask", im.key);
            d.images.insert(collision.clone(), original.clone());
            if scenario == "missing-image" {
                d.images.remove(&im.key);
            }
            d.symbols.push(Symbol { name: "Pixels".into(), art: Arc::new(source.clone()), dynamic: true });
            let mut children = vec![Arc::new(instance("Pixels")), Arc::new(instance("Pixels"))];
            if scenario == "cycle" {
                children.push(Arc::new(instance("Outer")));
            }
            let outer = Node::group(d.alloc_id(), children);
            d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(outer), dynamic: false });
            // An existing definition must not be overwritten by a private copy.
            d.symbols.push(Symbol { name: "Outer.opacity-mask".into(), art: Arc::new(source.clone()), dynamic: false });
            d.set_symbol_nine_slice("Outer", Some(Default::default()));
            d.unknown.insert(SYMBOL_SIZES.into(), serde_json::json!({"Outer": [60.0, 40.0]}));
            let target = if scenario == "missing-symbol" { "Absent" } else { "Outer" };
            let mut owner = Node::group(d.alloc_id(), vec![Arc::new(instance("Outer"))]);
            owner.extras_mut().mask = Some(Box::new(OpacityMask::new(instance(target), true)));
            d.insert(d.default_layer(), 0, owner).unwrap();
            let settings = PrintSettings::default();
            let plate = Separator::new(&d, &settings, false).plate("SpotRed");
            // Ordinary definitions still print as artwork, and the source document stays intact.
            if scenario != "missing-image" {
                assert_eq!(image::load_from_memory(&plate.images[&im.key].bytes).unwrap().into_rgb8().into_raw(), [255; 6]);
                assert_eq!(d.images[&im.key], original);
            }
            let mut target = None;
            plate.walk(|n| {
                if let Some(mask) = &n.extras().mask {
                    let NodeKind::SymbolInstance { symbol, .. } = &mask.art.kind else { panic!("instance") };
                    target = Some(symbol.clone());
                }
            });
            let target = target.unwrap();
            if scenario == "missing-symbol" {
                assert_eq!(target, "Absent");
                assert_eq!(plate.symbols.len(), d.symbols.len());
                continue;
            }
            assert_ne!(target, "Outer");
            assert_ne!(target, "Outer.opacity-mask");
            assert_eq!(plate.symbol_nine_slice(&target), d.symbol_nine_slice("Outer"));
            assert_eq!(plate.symbol_natural_xf(&target), d.symbol_natural_xf("Outer"));
            let outer = plate.symbols.iter().find(|s| s.name == target).unwrap();
            let children = outer.art.children().unwrap();
            let NodeKind::SymbolInstance { symbol: pixels, .. } = &children[0].kind else { panic!("nested instance") };
            let NodeKind::SymbolInstance { symbol: again, .. } = &children[1].kind else { panic!("nested instance") };
            assert_eq!(pixels, again, "shared definitions stay shared");
            let private = plate.symbols.iter().find(|s| s.name == *pixels).unwrap();
            assert!(private.dynamic);
            let NodeKind::Image(mask_image) = &private.art.kind else { panic!("private image") };
            if scenario == "missing-image" {
                assert_eq!(mask_image.key, im.key);
                assert!(!plate.images.contains_key(&mask_image.key));
            } else {
                assert_ne!(mask_image.key, collision);
                assert_eq!(plate.images[&mask_image.key], original);
            }
            if scenario == "cycle" {
                let NodeKind::SymbolInstance { symbol, .. } = &children[2].kind else { panic!("cycle") };
                assert_eq!(symbol, &target, "cycles refer to their private copy");
            }
            assert_eq!(plate.symbols.len(), d.symbols.len() + 2, "one private definition per referenced symbol");
        }
    }

    /// Pattern tiles and inline graphics in masks also retain their shared image dependencies.
    #[test]
    fn opacity_mask_patterns_and_inline_graphics_keep_private_resources() {
        use vectorcraft_doc::{Appearance, InlineArt, NodeId, OpacityMask, PatternDef, Symbol, TextObject, TextRun};
        for missing in [false, true] {
            let mut d = separation_report("/DeviceRGB", 2, 8, "", "FF00000000FF", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
            let mut source = None;
            d.walk(|n| {
                if matches!(n.kind, NodeKind::Image(_)) {
                    source = Some(n.clone());
                }
            });
            let source = source.unwrap();
            let NodeKind::Image(im) = &source.kind else { panic!("image") };
            let original = d.images[&im.key].clone();
            if !missing {
                d.symbols.push(Symbol { name: "Pixels".into(), art: Arc::new(source.clone()), dynamic: false });
                d.patterns.push(PatternDef::new("Tile", vec![Arc::new(source)]));
            }
            let pattern = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
            let rectangle = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
            let tile = Node::path(NodeId(0), rectangle, Appearance::basic(pattern.clone(), Paint::None, 0.0));
            if !missing {
                d.patterns[0].art.push(Arc::new(tile.clone()));
            }
            let mut text = TextObject::point(craft_geom::Point::ZERO, "", Default::default());
            text.runs = vec![TextRun::inline(InlineArt::new("Pixels"), Default::default())];
            let mut inline = Node::new(NodeId(0), NodeKind::Text(Box::new(text)));
            inline
                .extras_mut()
                .symbol_overrides
                .push(vectorcraft_doc::symbol_overrides::SymbolOverride { fill: Some(pattern), ..Default::default() });
            let art = Node::group(NodeId(0), vec![Arc::new(tile), Arc::new(inline)]);
            let mut owner = Node::group(d.alloc_id(), vec![]);
            owner.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
            d.insert(d.default_layer(), 0, owner).unwrap();
            let settings = PrintSettings::default();
            let plate = Separator::new(&d, &settings, false).plate("SpotRed");
            let mut checked = false;
            plate.walk(|n| {
                if let Some(mask) = &n.extras().mask {
                    let children = mask.art.children().unwrap();
                    let Paint::Pattern { pattern, .. } = children[0].appearance.fill_paint() else { panic!("pattern") };
                    let NodeKind::Text(text) = &children[1].kind else { panic!("text") };
                    let symbol = &text.runs[0].inline.as_ref().unwrap().symbol;
                    let Paint::Pattern { pattern: override_pattern, .. } = children[1].extras().symbol_overrides[0].fill.as_ref().unwrap() else {
                        panic!("override")
                    };
                    assert_eq!(&pattern, override_pattern, "all references share one private tile");
                    if missing {
                        assert_eq!(pattern, "Tile");
                        assert_eq!(symbol, "Pixels");
                        assert!(plate.patterns.is_empty());
                        assert!(plate.symbols.is_empty());
                    } else {
                        assert_ne!(pattern, "Tile");
                        assert_ne!(symbol, "Pixels");
                        let private = plate.pattern(&pattern).unwrap();
                        let Paint::Pattern { pattern: recursive, .. } = private.art[1].appearance.fill_paint() else { panic!("recursive tile") };
                        assert_eq!(&recursive, &private.name, "pattern cycles stay within the private definitions");
                        let NodeKind::Image(image) = &private.art[0].kind else { panic!("tile image") };
                        let tile_image = image.key.clone();
                        assert_eq!(plate.images[&image.key], original);
                        let private = plate.symbols.iter().find(|s| s.name == *symbol).unwrap();
                        let NodeKind::Image(image) = &private.art.kind else { panic!("inline image") };
                        assert_eq!(image.key, tile_image, "mask resources share preserved image bytes");
                        assert_eq!(plate.images[&image.key], original);
                    }
                    checked = true;
                }
            });
            assert!(checked);
        }
    }

    /// Private copies never fill a dangling image, symbol or pattern reference.
    #[test]
    fn opacity_mask_private_keys_reserve_dangling_references() {
        use vectorcraft_doc::{Appearance, NodeId, OpacityMask, PatternDef, Symbol};
        for dangling in [false, true] {
            let mut d = separation_report("/DeviceRGB", 2, 8, "", "FF00000000FF", &[], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
            let mut image = None;
            d.walk(|n| {
                if matches!(n.kind, NodeKind::Image(_)) {
                    image = Some(n.clone());
                }
            });
            let image = image.unwrap();
            let NodeKind::Image(im) = &image.kind else { panic!("image") };
            let source_key = im.key.clone();
            let original = d.images[&source_key].clone();
            d.symbols.push(Symbol { name: "Pixels".into(), art: Arc::new(image.clone()), dynamic: false });
            d.patterns.push(PatternDef::new("Tile", vec![Arc::new(image.clone())]));
            let symbol = |name: &str| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY });
            let tile = |name: &str| {
                Node::path(
                    NodeId(0),
                    craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)),
                    Appearance::basic(Paint::Pattern { pattern: name.into(), xf: craft_geom::Affine::IDENTITY }, Paint::None, 0.0),
                )
            };
            let missing_image = format!("{source_key}.opacity-mask");
            let missing_symbol = "Pixels.opacity-mask";
            let missing_pattern = "Tile.opacity-mask";
            let mut children = vec![Arc::new(image.clone()), Arc::new(symbol("Pixels")), Arc::new(tile("Tile"))];
            if dangling {
                let mut missing = image;
                let NodeKind::Image(im) = &mut missing.kind else { panic!("image") };
                im.key = missing_image.clone();
                children.extend([Arc::new(missing), Arc::new(symbol(missing_symbol)), Arc::new(tile(missing_pattern))]);
            }
            let mut owner = Node::group(d.alloc_id(), vec![]);
            owner.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(NodeId(0), children), true)));
            d.insert(d.default_layer(), 0, owner).unwrap();
            let settings = PrintSettings::default();
            let plate = Separator::new(&d, &settings, false).plate("SpotRed");
            let mut checked = false;
            plate.walk(|n| {
                if let Some(mask) = &n.extras().mask {
                    let children = mask.art.children().unwrap();
                    let NodeKind::Image(im) = &children[0].kind else { panic!("image") };
                    assert_ne!(im.key, source_key);
                    assert_eq!(plate.images[&im.key], original);
                    let NodeKind::SymbolInstance { symbol, .. } = &children[1].kind else { panic!("symbol") };
                    assert_ne!(symbol, "Pixels");
                    assert!(plate.symbols.iter().any(|s| s.name == *symbol));
                    let Paint::Pattern { pattern, .. } = children[2].appearance.fill_paint() else { panic!("pattern") };
                    assert_ne!(pattern, "Tile");
                    assert!(plate.pattern(&pattern).is_some());
                    if dangling {
                        assert!(!plate.images.contains_key(&missing_image));
                        assert!(!plate.symbols.iter().any(|s| s.name == missing_symbol));
                        assert!(plate.pattern(missing_pattern).is_none());
                        let NodeKind::Image(im) = &children[3].kind else { panic!("missing image") };
                        assert_eq!(im.key, missing_image);
                        let NodeKind::SymbolInstance { symbol, .. } = &children[4].kind else { panic!("missing symbol") };
                        assert_eq!(symbol, missing_symbol);
                        let Paint::Pattern { pattern, .. } = children[5].appearance.fill_paint() else { panic!("missing pattern") };
                        assert_eq!(pattern, missing_pattern);
                    }
                    checked = true;
                }
            });
            assert!(checked);
        }
    }

    /// Native separated and ordinary CMYK images retain mask samples on spot and process print plates.
    #[test]
    fn separated_and_cmyk_opacity_masks_keep_their_pixels_on_print_plates() {
        use vectorcraft_doc::separated::{InkPlate, Separated};

        let mask = "<< /Type /XObject /Subtype /Image /Width 2 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /ASCIIHexDecode /Length 5 >>\nstream\n0080>\nendstream";
        let more = format!("/SMask {} 0 R", first_extra(1) + 1);
        for native in [true, false] {
            let mut d = separation_report("/DeviceCMYK", 2, 8, &more, "FF0000000000FF00", &[mask], "q 80 0 0 10 10 20 cm /Im1 Do Q").document;
            let mut native_key = None;
            if native {
                let separated = Separated::new(
                    2,
                    1,
                    vec![
                        InkPlate { name: "Black".into(), cmyk: [0.0, 0.0, 0.0, 1.0], data: vec![64, 192] },
                        InkPlate { name: "SpotRed".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128, 32] },
                    ],
                )
                .unwrap();
                let mut key = None;
                d.walk(|n| {
                    if let NodeKind::Image(im) = &n.kind {
                        key = Some(im.key.clone());
                    }
                });
                let key = key.unwrap();
                d.images.insert(key.clone(), ImageBlob::separated_tiff(&separated, None, &[]).unwrap());
                native_key = Some(key);
                d.swatches.push(vectorcraft_color::Swatch {
                    name: "SpotRed".into(),
                    paint: Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)),
                    global: true,
                    spot: true,
                });
            }
            // The mask blob is also artwork: it must still separate in that role.
            let mut art = None;
            d.walk(|n| {
                if let Some(mask) = &n.extras().mask {
                    art = Some((*mask.art).clone());
                }
            });
            let mut art = art.unwrap();
            art.id = d.alloc_id();
            let layer = d.default_layer().unwrap();
            d.insert(Some(layer), 0, art).unwrap();
            for plate in ["SpotRed", "Black"] {
                let set = PrintSettings::default();
                let separated = Separator::new(&d, &set, false).plate(plate);
                let mut masks = 0;
                separated.walk(|n| {
                    if let Some(mask) = &n.extras().mask {
                        let NodeKind::Image(im) = &mask.art.kind else { panic!("image mask") };
                        assert_eq!(
                            image::load_from_memory(&separated.images[&im.key].bytes).unwrap().into_luma8().into_raw(),
                            [0, 128],
                            "native={native} {plate}"
                        );
                        masks += 1;
                    }
                });
                assert!(masks > 0);
                if plate == "SpotRed" {
                    if let Some(key) = &native_key {
                        assert_eq!(separated.images[key].coverage().unwrap().2, [128, 32]);
                    }
                    let images = image_blobs(&separated);
                    assert!(
                        images.iter().any(|(b, _)| image::load_from_memory(&b.bytes).unwrap().into_luma8().into_raw() == [255, 255]),
                        "shared mask used as artwork still separates"
                    );
                }
            }
            // Mask images can also sit inside groups and nested opacity masks.
            let mut grouped = d.clone();
            let group_id = grouped.alloc_id();
            let mut owner = None;
            grouped.walk(|n| {
                if n.extras().mask.is_some() {
                    owner = Some(n.id);
                }
            });
            let owner = grouped.node_mut(owner.unwrap()).unwrap();
            let owner_id = owner.id;
            let mask = owner.extras_if_any().unwrap().mask.as_deref_mut().unwrap();
            let mut group = Node::group(group_id, vec![mask.art.clone()]);
            group.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*mask.art).clone(), true)));
            mask.art = Arc::new(group);
            let set = PrintSettings::default();
            let plate = Separator::new(&grouped, &set, false).plate("SpotRed");
            let mut mask_images = 0;
            plate.walk(|n| {
                if let Some(mask) = &n.extras().mask {
                    vectorcraft_doc::swatches::walk_with_masks(&mask.art, &mut |n| {
                        if let NodeKind::Image(im) = &n.kind {
                            assert_eq!(image::load_from_memory(&plate.images[&im.key].bytes).unwrap().into_luma8().into_raw(), [0, 128]);
                            mask_images += 1;
                        }
                    });
                }
            });
            assert_eq!(mask_images, 2, "both mask references retain their samples");
            let mut missing = None;
            d.walk(|n| {
                if let Some(mask) = &n.extras().mask
                    && let NodeKind::Image(im) = &mask.art.kind
                {
                    missing = Some(im.key.clone());
                }
            });
            let missing = missing.unwrap();
            let pixels = d.images.remove(&missing).unwrap();
            let set = PrintSettings::default();
            let plate = Separator::new(&d, &set, false).plate("SpotRed");
            let mask = plate.node(owner_id).expect("masked owner").extras().mask.as_ref().expect("missing-source mask retained");
            let NodeKind::Image(im) = &mask.art.kind else { panic!("image mask") };
            assert_eq!(im.key, missing);
            assert!(!plate.images.contains_key(&im.key), "missing mask pixels are not fabricated");
            // A color mask can supply the shown pixels even when the original blob is missing.
            d.images.insert("masked-pixels".into(), pixels);
            let mut owner = None;
            d.walk(|n| {
                if n.extras().mask.is_some() {
                    owner = Some(n.id);
                }
            });
            let owner = d.node_mut(owner.unwrap()).unwrap();
            let mask = owner.extras_if_any().unwrap().mask.as_deref_mut().unwrap();
            Arc::make_mut(&mut mask.art).extras_mut().color_mask =
                Some(Box::new(serde_json::from_value(serde_json::json!({"key": "masked-pixels", "from": missing})).unwrap()));
            let plate = Separator::new(&d, &set, false).plate("SpotRed");
            let mask = plate.node(owner_id).expect("masked owner").extras().mask.as_ref().expect("replacement-source mask retained");
            let NodeKind::Image(im) = &mask.art.kind else { panic!("image mask") };
            assert_eq!(image::load_from_memory(&plate.images[&im.key].bytes).unwrap().into_luma8().into_raw(), [0, 128]);
        }
    }
}
