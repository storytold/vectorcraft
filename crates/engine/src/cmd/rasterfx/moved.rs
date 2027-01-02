//! The Rasterize images that Transform effects move, made before the transparency of a file is
//! flattened. The flattener applies geometry effects to the path first, so an image it makes of an
//! object with Rasterize before Transform would show the turned path upright.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use craft_geom::Rect;
use craft_image_codecs::PngCompression;
use vectorcraft_doc::symbol_overrides::{scales_art_strokes, stain};
use vectorcraft_doc::{Document, Node, NodeKind, Symbol};
use vectorcraft_render::effects;

use super::report::{Definition, FlattenReport, Target};
use super::{
    BLENDS_LOST, LostImages, Which, holds_shown_stage, is_container, keep_shown_reductions, keep_written_losses, scoped_for_images,
    staged_before_effects, symbol_roots_shown,
};
use crate::cmd::fileio::{HiddenArtwork, shown_art, writes_blend_loss};

/// Restore live art where a shared image cannot show the instance or its symbol's appearance.
/// Plain instances in the layers and in the art of symbols can still share a staged copy.
fn keep_recolored_symbols(source: &Document, made: &mut Document, report: &mut FlattenReport) {
    let mounted = source.with_placed_art();
    let art: HashMap<&str, &Arc<Node>> = mounted.symbols.iter().rev().map(|s| (s.name.as_str(), &s.art)).collect();
    let to = Target::of(&mounted, report);
    let containers: BTreeSet<String> = made
        .symbols
        .iter()
        .filter_map(|s| {
            let live = *art.get(s.name.as_str())?;
            (!Arc::ptr_eq(live, &s.art) && has_staged_members(live, &s.art, to)).then(|| s.name.clone())
        })
        .collect();
    let names = recolored_symbols(&mounted, containers.clone());
    let mut shared: HashMap<String, Shared> = HashMap::new();
    for symbol in &mut made.symbols {
        if !names.contains(&symbol.name) {
            continue;
        }
        if let Some(&live) = art.get(symbol.name.as_str()) {
            if containers.contains(&symbol.name) {
                symbol.art = Arc::clone(live);
            }
            let staged = !Arc::ptr_eq(live, &symbol.art);
            shared.entry(symbol.name.clone()).or_insert_with(|| Shared { symbol: symbol.clone(), staged });
            symbol.art = Arc::clone(live);
        }
    }
    let staged: BTreeSet<String> = shared.iter().filter(|(_, kept)| kept.staged).map(|(name, _)| name.clone()).collect();
    let mut copies = keep_plain_instances(&mounted, made, &names, shared);
    // The other copies hold no images of their own.
    copies.retain(|name, _| staged.contains(name));
    let shows = |definition: &Definition| {
        let (pattern, name) = &definition.key;
        *pattern || !names.contains(name) || copies.contains_key(name)
    };
    report.keep_reductions(|_, definition| definition.is_none_or(shows), |_| true);
    report.use_staged_symbol_copies(&copies);
}

/// Whether a container keeps the appearance that needs its staged members as paths.
fn has_staged_members(live: &Node, staged: &Node, to: Target) -> bool {
    if let (Some(a), Some(b)) = (&live.extras().mask, &staged.extras().mask)
        && !Arc::ptr_eq(&a.art, &b.art)
        && has_staged_members(&a.art, &b.art, to)
    {
        return true;
    }
    let (Some(before), Some(after)) = (live.children(), staged.children()) else { return false };
    if live.appearance != staged.appearance || before.len() != after.len() {
        return false;
    }
    let paths = needs_paths(live);
    before.iter().zip(after).any(|(a, b)| !Arc::ptr_eq(a, b) && ((paths && holds_shown_stage(a, to)) || has_staged_members(a, b, to)))
}

/// Whether `n` draws with the paths of its members, or of its symbol: a blend, an envelope or an
/// intertwined group, or an object whose geometry effects, Pathfinder effect or own paints apply to them.
fn needs_paths(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Intertwine { .. })
        || effects::has_geometry(&n.appearance.effects)
        || effects::has_pathfinder(n)
        || (n.children().is_some() && n.appearance.items.iter().any(effects::draws))
}

/// Does instance `n` change the art of its symbol: parts of it, its colors or the width of its strokes?
pub(super) fn changes_symbol_art(n: &Node) -> bool {
    let extras = n.extras();
    !extras.symbol_overrides.is_empty() || extras.repeater_color.is_some() || stain(n).is_some() || scales_art_strokes(n)
}

/// A symbol whose definition stays live, as ordinary instances can draw it.
struct Shared {
    symbol: Symbol,
    /// Whether its own art holds the images. Otherwise only symbols nested in it can.
    staged: bool,
}

/// Point the ordinary instances of the `shared` symbols at definitions with the images: those in the
/// layers and in the art of other symbols, however deep. `live` names the symbols that keep their live
/// art. Returns the name of the added definition by the name of its symbol.
fn keep_plain_instances(
    source: &Document,
    made: &mut Document,
    live: &BTreeSet<String>,
    mut shared: HashMap<String, Shared>,
) -> HashMap<String, String> {
    let drawn = symbols_with_images(&shared);
    if drawn.is_empty() {
        return HashMap::new();
    }
    shared.retain(|name, _| drawn.contains(name));
    let count = made.symbols.len();
    let mut layers = std::mem::take(&mut made.layers);
    let mut copies = SymbolCopies { source, made, shared, names: HashMap::new(), unread: vec![] };
    for i in 0..count {
        if !live.contains(&copies.made.symbols[i].name) {
            copies.use_in_symbol(i);
        }
    }
    for layer in &mut layers {
        if let Some(replaced) = copies.used_in(layer) {
            *layer = replaced;
        }
    }
    while let Some(i) = copies.unread.pop() {
        copies.use_in_symbol(i);
    }
    copies.made.layers = layers;
    copies.names
}

/// The names of the `shared` symbols whose art holds images, or an ordinary instance of such a symbol.
fn symbols_with_images(shared: &HashMap<String, Shared>) -> BTreeSet<String> {
    let mut users: HashMap<String, Vec<&str>> = HashMap::new();
    for (name, kept) in shared {
        let user = name.as_str();
        let mut note = |used: &str| -> Option<String> {
            users.entry(used.to_owned()).or_default().push(user);
            None
        };
        use_plain_copy(&kept.symbol.art, &mut note);
    }
    let mut found: BTreeSet<String> = shared.iter().filter(|(_, kept)| kept.staged).map(|(name, _)| name.clone()).collect();
    let mut pending: Vec<String> = found.iter().cloned().collect();
    while let Some(name) = pending.pop() {
        for &user in users.get(&name).into_iter().flatten() {
            if found.insert(user.to_owned()) {
                pending.push(user.to_owned());
            }
        }
    }
    found
}

/// The definitions that [`keep_plain_instances`] adds to `made`, each when the first instance uses it.
struct SymbolCopies<'a> {
    source: &'a Document,
    made: &'a mut Document,
    shared: HashMap<String, Shared>,
    names: HashMap<String, String>,
    /// The places in `made.symbols` of the added definitions whose own instances are not looked at yet.
    unread: Vec<usize>,
}

impl SymbolCopies<'_> {
    fn copy_for(&mut self, name: &str) -> Option<String> {
        if let Some(Shared { mut symbol, .. }) = self.shared.remove(name) {
            symbol.name = self.made.unique_symbol_name(&format!("Rasterized {name}"));
            self.made.copy_symbol_placement(self.source, name, &symbol.name);
            self.names.insert(name.to_owned(), symbol.name.clone());
            self.unread.push(self.made.symbols.len());
            self.made.symbols.push(symbol);
        }
        self.names.get(name).cloned()
    }

    fn used_in(&mut self, art: &Arc<Node>) -> Option<Arc<Node>> {
        use_plain_copy(art, &mut |name: &str| self.copy_for(name))
    }

    fn use_in_symbol(&mut self, i: usize) {
        let art = Arc::clone(&self.made.symbols[i].art);
        if let Some(replaced) = self.used_in(&art) {
            self.made.symbols[i].art = replaced;
        }
    }
}

fn use_plain_copy(n: &Arc<Node>, copy_for: &mut impl FnMut(&str) -> Option<String>) -> Option<Arc<Node>> {
    if n.extras().mask.is_some() || n.appearance.effects.iter().any(|e| e.visible) {
        return None;
    }
    if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
        if changes_symbol_art(n) {
            return None;
        }
        let symbol = copy_for(symbol)?;
        let mut replaced = (**n).clone();
        replaced.kind = NodeKind::SymbolInstance { symbol, xf: *xf };
        return Some(Arc::new(replaced));
    }
    if !ordinary_container(n) {
        return None;
    }
    let mut replaced = None;
    let clip = n.clipping_path_index();
    for (i, child) in n.children()?.iter().enumerate() {
        if clip == Some(i) {
            continue;
        }
        if let Some(child) = use_plain_copy(child, copy_for) {
            replaced.get_or_insert_with(|| (**n).clone()).children_mut()?[i] = child;
        }
    }
    replaced.map(Arc::new)
}

fn ordinary_container(n: &Node) -> bool {
    let extras = n.extras();
    is_container(n)
        && !effects::has_container_appearance(n)
        && !vectorcraft_tools::builder::is_live_group(n)
        && !extras.clip_intersect
        && !extras.repeater_copies
        && extras.mockup.is_none()
}

/// `names` with the symbols whose instances change them or draw with their paths ([`needs_paths`]), and
/// with the symbols nested in all of these.
fn recolored_symbols(d: &Document, mut names: BTreeSet<String>) -> BTreeSet<String> {
    // Hidden art can still supply blend steps. Color-sampling repeats can also recolor instances.
    fn collect(n: &Node, in_live: bool, sampled: bool, names: &mut BTreeSet<String>) {
        let in_live = in_live || needs_paths(n);
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && (in_live || sampled || changes_symbol_art(n))
        {
            names.insert(symbol.clone());
        }
        if let Some(mask) = &n.extras().mask {
            collect(&mask.art, in_live, false, names);
        }
        let sampled = sampled || matches!(&n.kind, NodeKind::Repeat(repeat) if repeat.samples_colors());
        n.children().into_iter().flatten().for_each(|c| collect(c, in_live, sampled, names));
    }

    let art = d.layers.iter().chain(d.symbols.iter().map(|s| &s.art)).chain(d.patterns.iter().flat_map(|p| &p.art));
    art.for_each(|root| collect(root, false, false, &mut names));
    let mounted_brushes = vectorcraft_brush::mounted_libraries(d).flat_map(|(_, brushes)| brushes.into_values());
    for brush in vectorcraft_brush::library(d).into_iter().chain(mounted_brushes) {
        brush.art().into_iter().for_each(|root| collect(root, false, false, &mut names));
    }
    let art_of: HashMap<&str, &Node> = d.symbols.iter().rev().map(|s| (s.name.as_str(), &*s.art)).collect();
    let mut pending: Vec<String> = names.iter().cloned().collect();
    while let Some(name) = pending.pop() {
        let Some(&art) = art_of.get(name.as_str()) else { continue };
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && names.insert(symbol.clone())
            {
                pending.push(symbol.clone());
            }
        });
    }
    names
}

/// A document with the images that Transform effects move in their places, and what they lose.
pub(in crate::cmd) struct MovedImages {
    pub doc: Document,
    report: FlattenReport,
    lost: LostImages,
}

impl MovedImages {
    /// `doc` with each image that Transform effects move made of the art before those effects and
    /// placed by them, as the canvas draws it. `None` when it holds no such image, or when the
    /// operation is canceled: the caller has to check for that afterwards.
    pub fn of(doc: &Document) -> Option<Self> {
        if vectorcraft_doc::cancel::is_cancelled() {
            return None;
        }
        let _output = vectorcraft_doc::placed_document::OutputReads::begin();
        let scoped = scoped_for_images(doc, Which::All)?;
        let mut report = FlattenReport::new(Which::All, doc);
        // The flattener and the writers decode these temporary PNGs.
        report.stored.png = PngCompression::Fast;
        let before = vectorcraft_render::decode_failures();
        let shown = symbol_roots_shown(&scoped);
        let mut doc = staged_before_effects(&shown, &mut report)?;
        // Staging applied effects around the images, which the bake of the result does not see.
        effects::count_effects_left_incomplete(&shown);
        keep_recolored_symbols(&shown, &mut doc, &mut report);
        let lost = LostImages::take(&mut report, before);
        Some(Self { doc, report, lost })
    }

    /// Add the notes on images that couldn't be decoded, on lost blend modes and on objects with too many
    /// turned images to `warnings`, each once, for a file of `source`, the document the images were made
    /// of, that shows `regions` of it. `hidden` names the hidden objects the file holds.
    pub fn note_losses(&self, source: &Document, regions: &[Rect], hidden: HiddenArtwork, warnings: &mut Vec<String>) {
        self.lost.note_over(source, Some(regions), hidden, false, warnings);
        self.lost.note_unturned(source, Some(regions), hidden, false, warnings);
        if writes_blend_loss(&self.doc, regions, hidden, &self.lost.blends_lost) && !warnings.iter().any(|w| w == BLENDS_LOST) {
            warnings.push(BLENDS_LOST.into());
        }
    }

    /// The notes on images that have a lower resolution than they were asked for, for a file of `source`
    /// that shows `regions` of it and the hidden objects that `hidden` names. Each note is given once.
    pub fn take_reductions(&mut self, source: &Document, regions: &[Rect], hidden: HiddenArtwork) -> Vec<String> {
        let mut report = std::mem::replace(&mut self.report, FlattenReport::new(Which::All, source));
        // [`Self::note_losses`] tells of these.
        report.blends_lost.clear();
        keep_shown_reductions(&mut report, source, &self.doc, |d| shown_art(d, regions, hidden));
        report.warnings()
    }

    /// [`Self::note_losses`] for the pages of a PDF with `opts`: the notes, with those on images that have
    /// a lower resolution than they were asked for.
    pub fn pdf_warnings(
        self,
        source: &Document,
        regions: &[Rect],
        hidden: HiddenArtwork,
        opts: &vectorcraft_pdf::PdfOptions,
    ) -> std::result::Result<Vec<String>, vectorcraft_pdf::PdfError> {
        let Self { doc, mut report, lost } = self;
        keep_written_losses(&mut report, source, &doc, opts)?;
        let mut warnings = report.warnings();
        lost.note_over(source, Some(regions), hidden, false, &mut warnings);
        lost.note_unturned(source, Some(regions), hidden, false, &mut warnings);
        Ok(warnings)
    }
}
