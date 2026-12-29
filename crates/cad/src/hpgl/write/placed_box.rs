//! How far the art of placed files reaches past the boxes that the files were placed by.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use craft_geom::{Affine, Rect};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, PlacedDocument, SymbolBoxes};

use super::shown;

/// How far past the box of a placed file its art may reach by rounding alone, in points.
const ROUNDING: f64 = 1e-6;

/// The boxes of the art that the placed files of one document show. Each file is measured once, for all
/// the plots of an export.
pub(super) struct PlacedBoxes {
    /// Does the document hold a placed file?
    any: bool,
    /// By the key of the file. `None`: its art is not read, or is being measured.
    kept: RefCell<HashMap<String, Option<Rc<FileArt>>>>,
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
}

impl PlacedBoxes {
    pub(super) fn new(doc: &Document) -> Self {
        Self { any: doc.has_placed(), kept: RefCell::default() }
    }

    /// The box round all `n` can paint ([`Node::reach_bounds_with`]). A placed file is measured by its art,
    /// which can lie past the box it was placed by, and by that box when its art is not read. The members of a layer or group without a clipping path that are hidden or
    /// at 0% opacity are left out of it.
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
        let frame = p.art_read(Some(doc)).0?.frame;
        // Placed at its own size and place, the art keeps the coordinates of the file.
        let xf = Affine::translate(frame.origin().to_vec2());
        let own = PlacedDocument { width: frame.width(), height: frame.height(), xf, ..p.clone() };
        let art = own.art_in(&Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(own.clone()))), Some(doc));
        let mut names = HashSet::new();
        art.iter().for_each(|n| self.add_symbols(symbols, n, &mut names));
        let reach = art.iter().filter_map(|n| {
            let type_reach = vectorcraft_effects::type_reach_within(symbols, n);
            self.reach(symbols, n).map(|b| b.inflate(type_reach, type_reach))
        });
        let unmeasured = art.iter().any(|n| vectorcraft_effects::needs_bake(n) || self.hides_art(symbols, n));
        Some(FileArt { frame, reach: reach.reduce(|a, b| a.union(b)), unmeasured, symbols: names })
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
