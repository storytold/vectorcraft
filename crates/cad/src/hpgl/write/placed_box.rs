//! How far the art of placed files reaches past the boxes that the files were placed by, and which files
//! have too many objects to be drawn.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use craft_geom::{Affine, Rect};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, PlacedDocument, SymbolBoxes};

use super::left_out::{MAX_INSTANCE_COPIES, members};
use super::{MAX_NEST, max_generated, shown, skips_plot_paint};

/// How far past the box of a placed file its art may reach by rounding alone, in points.
const ROUNDING: f64 = 1e-6;

/// The boxes of the art that the placed files of one document show. Each file is measured once, for all
/// the plots of an export. The art is copied to measure it. A file with too many objects to be drawn
/// ([`Self::never_fits`]) is skipped when copying art and counts by the box it was placed by.
pub(super) struct PlacedBoxes {
    /// Does the document hold a placed file?
    any: bool,
    /// By the key of the file. `None` means its art is not read, has too many objects to be drawn, or
    /// is being measured.
    kept: RefCell<HashMap<String, Option<Rc<FileArt>>>>,
    /// By the key of the file: does its art have too many objects to be drawn ([`Self::never_fits`])?
    oversized: RefCell<HashMap<String, bool>>,
    /// By the name of the symbol: is there nothing but such files in its art ([`Self::only_oversized`])?
    /// `false` while its art is looked at.
    oversized_symbols: RefCell<HashMap<String, bool>>,
}

/// What the art of one file reaches, in the coordinates of the file.
struct FileArt {
    /// The artboard or box that the file was placed by.
    frame: Rect,
    /// The box round all the art can paint, its type included.
    reach: Option<Rect>,
    /// Can the art draw past `reach`: with geometry effects that are not applied yet, or with what
    /// [`PlacedBoxes::hides_art`] finds in it?
    unmeasured: bool,
    /// The symbols that the art shows instances of.
    symbols: HashSet<String>,
    /// What the art shows without its hidden objects.
    visible: Visible,
    /// Is there nothing in the art but files with too many objects to be drawn
    /// ([`PlacedBoxes::only_oversized`])?
    only_oversized: bool,
}

/// What visible art shows, that of the files placed in it included and that of symbols not.
#[derive(Default)]
struct Visible {
    /// Is there a file with too many objects to be drawn ([`PlacedBoxes::never_fits`])?
    oversized: bool,
    /// The symbols of its instances, without those in `instances`.
    symbols: HashSet<String>,
    /// Its instances with overrides, which can each show other art than the symbol, up to
    /// [`MAX_INSTANCE_COPIES`] of them.
    instances: Vec<Node>,
}

impl Visible {
    /// Add instance `n` of `symbol`.
    fn add_instance(&mut self, n: &Node, symbol: &str) {
        if n.extras().symbol_overrides.is_empty() || self.instances.len() >= MAX_INSTANCE_COPIES {
            self.symbols.insert(symbol.to_string());
        } else {
            self.instances.push(n.clone());
        }
    }

    /// Add what `other`, the art of a placed file, shows.
    fn add(&mut self, other: &Visible) {
        self.oversized |= other.oversized;
        self.symbols.extend(other.symbols.iter().cloned());
        for n in &other.instances {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                self.add_instance(n, symbol);
            }
        }
    }
}

impl PlacedBoxes {
    pub(super) fn new(doc: &Document) -> Self {
        Self { any: doc.has_placed(), kept: RefCell::default(), oversized: RefCell::default(), oversized_symbols: RefCell::default() }
    }

    /// The box round all `n` can paint ([`Node::reach_bounds_with`]). A placed file is measured by its art,
    /// which can lie past the box it was placed by. When its art is not read or has too many objects to
    /// be drawn, it is measured by that box. Hidden or fully transparent members of a layer or group
    /// without a clipping path are left out.
    pub(super) fn reach(&self, symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
        match &n.kind {
            NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. } => {
                let o = n.appearance.outset();
                let members = shown(n.editing_children()).filter_map(|c| self.reach(symbols, c));
                members.reduce(|a, b| a.union(b)).map(|b| b.inflate(o, o))
            }
            NodeKind::PlacedDocument(p) => self.drawn_box(symbols, p).or_else(|| n.reach_bounds_with(symbols)),
            _ => n.reach_bounds_with(symbols),
        }
    }

    /// How far type in `n` can paint past the box that [`Self::reach`] gives for `n`
    /// ([`vectorcraft_effects::type_reach_within`]). Nothing past the box of a placed file that is measured
    /// by its art, as that box holds the type in the art too.
    pub(super) fn type_reach(&self, symbols: &SymbolBoxes, n: &Node) -> f64 {
        match &n.kind {
            NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. } if self.any && !vectorcraft_effects::has_pathfinder(n) => {
                shown(n.editing_children()).map(|c| self.type_reach(symbols, c)).fold(0.0, f64::max)
            }
            NodeKind::PlacedDocument(p) if self.drawn_box(symbols, p).is_some() => 0.0,
            _ => vectorcraft_effects::type_reach_within(symbols, n),
        }
    }

    /// Does `n` hold a placed file that draws past its box where [`Self::reach`] does not measure that: in
    /// a live object, under a clipping path, or in the art of another placed file that holds one so?
    pub(super) fn hides_art(&self, symbols: &SymbolBoxes, n: &Node) -> bool {
        if !self.any {
            return false;
        }
        let mut members = n.children().into_iter().flatten();
        match &n.kind {
            NodeKind::PlacedDocument(p) => self.file_art(symbols, p).is_some_and(|art| art.unmeasured),
            NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. } => members.any(|c| self.hides_art(symbols, c)),
            _ => members.any(|c| self.draws_past_box(symbols, c)),
        }
    }

    /// Does the visible art of the document show a placed file with too many objects to be drawn, wherever
    /// it lies? Symbols without a visible instance do not count. An instance with overrides counts by the art
    /// it shows, while the objects copied for that stay within [`MAX_INSTANCE_COPIES`]. One whose art does
    /// not fit counts by the art of its symbol.
    pub(super) fn shows_oversized(&self, symbols: &SymbolBoxes) -> bool {
        if !self.any {
            return false;
        }
        let doc = symbols.document();
        let mut found = Visible::default();
        doc.layers.iter().for_each(|l| self.add_visible(symbols, l, false, &mut found));
        let mut looked = HashSet::new();
        let mut left = MAX_INSTANCE_COPIES;
        let mut sizes: HashMap<String, usize> = HashMap::new();
        for _ in 0..MAX_NEST {
            let instances = std::mem::take(&mut found.instances);
            let mut names: Vec<String> = found.symbols.drain().filter(|name| looked.insert(name.clone())).collect();
            if found.oversized || (names.is_empty() && instances.is_empty()) {
                break;
            }
            for n in &instances {
                let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { continue };
                let Some(s) = symbols.symbol(symbol) else { continue };
                let size = *sizes.entry(symbol.clone()).or_insert_with(|| s.art.count_with_masks().max(1));
                if size <= left {
                    left -= size;
                    self.add_visible(symbols, &vectorcraft_brush::instance_art(&s.art, n), true, &mut found);
                } else if looked.insert(symbol.clone()) {
                    names.push(symbol.clone());
                }
            }
            for art in names.iter().filter_map(|name| symbols.symbol(name)).map(|s| &s.art) {
                self.add_visible(symbols, art, true, &mut found);
            }
        }
        found.oversized
    }

    /// Add what `n` shows to `found`. With `force`, `n` counts as visible, as the root of a symbol's art
    /// does in every instance.
    fn add_visible(&self, symbols: &SymbolBoxes, n: &Node, force: bool, found: &mut Visible) {
        if skips_plot_paint(n, force) || n.is_template() || matches!(n.kind, NodeKind::Layer { printable: false, .. }) {
            return;
        }
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => found.add_instance(n, symbol),
            NodeKind::PlacedDocument(p) if self.never_fits(symbols.document(), p) => found.oversized = true,
            NodeKind::PlacedDocument(p) => {
                if let Some(art) = self.file_art(symbols, p) {
                    found.add(&art.visible);
                }
            }
            _ => members(n).for_each(|c| self.add_visible(symbols, c, false, found)),
        }
    }

    /// Is `n` a placed file with too many objects to be drawn, or does it show nothing but such files: in a
    /// group, a live object, a symbol or another placed file? A clipping path counts only when it paints.
    /// What has Crop Marks shows the marks as well, except a file that is not drawn itself. Hidden members
    /// of a live object count, because it can draw them, and an instance with overrides can show other art
    /// than its symbol.
    pub(super) fn only_oversized(&self, symbols: &SymbolBoxes, n: &Node) -> bool {
        if !self.any {
            return false;
        }
        match &n.kind {
            NodeKind::PlacedDocument(p) if self.never_fits(symbols.document(), p) => true,
            _ if vectorcraft_effects::has_crop_marks(n) => false,
            NodeKind::SymbolInstance { .. } if !n.extras().symbol_overrides.is_empty() => false,
            NodeKind::PlacedDocument(p) => self.file_art(symbols, p).is_some_and(|art| art.only_oversized),
            NodeKind::SymbolInstance { symbol, .. } => {
                let known = self.oversized_symbols.borrow().get(symbol).copied();
                known.unwrap_or_else(|| {
                    self.oversized_symbols.borrow_mut().insert(symbol.clone(), false);
                    let only = symbols.symbol(symbol).is_some_and(|s| self.only_oversized(symbols, &s.art));
                    self.oversized_symbols.borrow_mut().insert(symbol.clone(), only);
                    only
                })
            }
            _ => {
                let plain = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
                let clip = n.clipping_path_index().and_then(|i| n.children()?.get(i));
                if clip.is_some_and(|clip| clip.paints_as_clip()) {
                    return false;
                }
                let mut visible = members(n).filter(|c| !plain || !skips_plot_paint(c, false)).peekable();
                visible.peek().is_some() && visible.all(|c| self.only_oversized(symbols, c))
            }
        }
    }

    /// Is `n`, or does it hold, a placed file that draws past its box?
    pub(super) fn draws_past_box(&self, symbols: &SymbolBoxes, n: &Node) -> bool {
        if !self.any {
            return false;
        }
        match &n.kind {
            NodeKind::PlacedDocument(p) => {
                let held = p.bounds().inflate(ROUNDING, ROUNDING);
                self.hides_art(symbols, n) || self.drawn_box(symbols, p).is_some_and(|b| held.union(b) != held)
            }
            _ => n.children().into_iter().flatten().any(|c| self.draws_past_box(symbols, c)),
        }
    }

    /// Does the art of placed file `p` show an instance of one of `names`?
    pub(super) fn shows_instance_of(&self, symbols: &SymbolBoxes, p: &PlacedDocument, names: &HashSet<String>) -> bool {
        self.file_art(symbols, p).is_some_and(|art| !art.symbols.is_disjoint(names))
    }

    /// The box of the art that placed file `p` shows, where it is placed.
    fn drawn_box(&self, symbols: &SymbolBoxes, p: &PlacedDocument) -> Option<Rect> {
        let art = self.file_art(symbols, p)?;
        Some(p.art_xf(art.frame)?.transform_rect_bbox(art.reach?))
    }

    /// What the art of placed file `p` reaches, from the first time it was asked for.
    fn file_art(&self, symbols: &SymbolBoxes, p: &PlacedDocument) -> Option<Rc<FileArt>> {
        let kept = self.kept.borrow().get(&p.key).cloned();
        if let Some(kept) = kept {
            return kept;
        }
        // Kept from here on, so that a file that is placed in itself is not measured without end.
        self.kept.borrow_mut().insert(p.key.clone(), None);
        let measured = self.measure(symbols, p).map(Rc::new);
        self.kept.borrow_mut().insert(p.key.clone(), measured.clone());
        measured
    }

    fn measure(&self, symbols: &SymbolBoxes, p: &PlacedDocument) -> Option<FileArt> {
        let doc = symbols.document();
        if self.never_fits(doc, p) {
            return None;
        }
        let frame = p.art_read(Some(doc)).0?.frame;
        // Placed at its own size and place, the art keeps the coordinates of the file.
        let xf = Affine::translate(frame.origin().to_vec2());
        let own = PlacedDocument { width: frame.width(), height: frame.height(), xf, ..p.clone() };
        let art = own.art_in(&Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(own.clone()))), Some(doc));
        let mut names = HashSet::new();
        art.iter().for_each(|n| self.add_symbols(symbols, n, &mut names));
        let reach = art.iter().filter_map(|n| {
            let type_reach = self.type_reach(symbols, n);
            self.reach(symbols, n).map(|b| b.inflate(type_reach, type_reach))
        });
        let reach = reach.reduce(|a, b| a.union(b));
        let unmeasured = art.iter().any(|n| vectorcraft_effects::needs_bake(n) || self.hides_art(symbols, n));
        let mut visible = Visible::default();
        art.iter().for_each(|n| self.add_visible(symbols, n, false, &mut visible));
        let only_oversized = !art.is_empty() && art.iter().all(|n| self.only_oversized(symbols, n));
        Some(FileArt { frame, reach, unmeasured, symbols: names, visible, only_oversized })
    }

    /// Does the art of placed file `p` of `doc` have more objects than [`max_generated`], both as the file
    /// has it and as baking made it? The objects of each file are counted once.
    fn never_fits(&self, doc: &Document, p: &PlacedDocument) -> bool {
        let over = |count: usize| count as u64 > max_generated();
        let count = || doc.baked_placed_count(&p.key).is_none_or(over) && p.art_read(Some(doc)).0.is_some_and(|read| over(read.shown_art().count()));
        *self.oversized.borrow_mut().entry(p.key.clone()).or_insert_with(count)
    }

    /// Add the symbols that `n` shows instances of to `names`, with those in the files placed in it.
    fn add_symbols(&self, symbols: &SymbolBoxes, n: &Node, names: &mut HashSet<String>) {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                names.insert(symbol.clone());
            }
            NodeKind::PlacedDocument(p) => {
                if let Some(art) = self.file_art(symbols, p) {
                    names.extend(art.symbols.iter().cloned());
                }
            }
            _ => n.children().into_iter().flatten().for_each(|c| self.add_symbols(symbols, c, names)),
        }
    }
}
