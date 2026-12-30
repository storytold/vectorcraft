//! Overprinting pattern fills and strokes on PostScript plates.
//!
//! The finished tiling of such a pattern overprints what is below it, while the objects of its tiles
//! cover each other. A PDF plate draws the whole pattern with Darken. PostScript has no blending
//! modes: there the art of the tiles that has none of the plate's ink is marked
//! ([`super::plates::Separator`]), and the writer cuts it out of the tile instead of painting it
//! white. The same pattern without overprint knocks out, so overprinting uses get their own copy.
//!
//! The art of a brush is made while a plate is drawn, and its patterns overprint where the stroke
//! does. It gets the names of the copies then ([`use_copies`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use vectorcraft_brush::BrushLookup;
use vectorcraft_color::Paint;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind, PatternDef, StrokeLayer};

/// The most objects drawn for the symbol instances in the tiles. An instance past it keeps knocking
/// out the art below.
const MAX_INSTANCE_ART: usize = 100_000;

/// The copies that [`overprinting_tiles`] made.
#[derive(Default)]
pub(super) struct OverprintingTiles {
    /// The names of the patterns' copies, by those of the patterns.
    pub(super) patterns: BTreeMap<String, String>,
    /// The keys of the copies of placed files that the tiles show.
    pub(super) files: BTreeSet<String>,
}

/// `doc` with copies of overprinting patterns, including ones in placed files and brush art, and
/// of the placed files in their tiles. `None` when no copy is made.
pub(super) fn overprinting_tiles(doc: &Document) -> Option<(Document, OverprintingTiles)> {
    if doc.patterns.is_empty() {
        return None;
    }
    let placed = super::plates::used_placed_art_with_brushes(doc);
    let art = doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(doc.patterns.iter().flat_map(|p| &p.art));
    let roots: Vec<Arc<Node>> = art.chain(placed.iter().map(|(_, art)| art)).cloned().collect();
    let mut brushed = false;
    roots.iter().for_each(|root| root.walk(&mut |n| brushed |= brushed_strokes(n).next().is_some()));
    if !brushed && !roots.iter().any(uses_overprinting_pattern) {
        return None;
    }
    let mut symbols = BTreeMap::new();
    for s in &doc.symbols {
        symbols.entry(s.name.as_str()).or_insert_with(|| (&*s.art, s.art.count()));
    }
    // A copy doesn't take the name of a missing pattern that some art uses.
    let mut taken: BTreeSet<String> = doc.patterns.iter().map(|p| p.name.clone()).chain(doc.images.keys().cloned()).collect();
    for root in &roots {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| super::plates::reserve_node_names(n, &mut taken));
    }
    if brushed {
        super::plates::reserve_brush_names(doc, &mut taken);
    }
    let mut copies = Copies {
        doc,
        symbols,
        names: BTreeMap::new(),
        taken,
        pending: vec![],
        left: MAX_INSTANCE_ART,
        stamp_symbols: BTreeSet::new(),
        files: BTreeMap::new(),
        pending_files: vec![],
        brushes: BrushLookup::default(),
        stamped: BTreeSet::new(),
    };
    for root in &roots {
        root.walk(&mut |n| brushed_strokes(n).for_each(|st| copies.brush(st, st.overprint)));
    }
    let mut d = doc.clone();
    let symbols = d.symbols.iter_mut().map(|s| &mut s.art);
    for n in d.layers.iter_mut().chain(symbols).chain(d.patterns.iter_mut().flat_map(|p| p.art.iter_mut())) {
        if uses_overprinting_pattern(n) {
            copies.node(Arc::make_mut(n), false, 0);
        }
    }
    if placed.iter().any(|(_, art)| uses_overprinting_pattern(art)) {
        // Updating a child clears its parents' baked art, so store their prepared art too.
        d.change_placed_art(placed, |_, art| {
            if uses_overprinting_pattern(art) {
                copies.node(Arc::make_mut(art), false, 0);
            }
        });
    }
    loop {
        if let Some(mut tile) = copies.pending.pop() {
            for n in &mut tile.art {
                copies.node(Arc::make_mut(n), true, 0);
            }
            d.patterns.push(tile);
        } else if let Some((key, copy, mut art)) = copies.pending_files.pop() {
            copies.node(Arc::make_mut(&mut art), true, 0);
            d.copy_placed_art(&key, &copy, art);
        } else {
            break;
        }
    }
    let made = OverprintingTiles { patterns: copies.names, files: copies.files.into_values().collect() };
    (!made.patterns.is_empty()).then_some((d, made))
}

/// Name the pattern copies in brush art for a plate, after symbol overrides are applied.
pub(super) fn use_copies(n: &mut Node, names: &BTreeMap<String, String>) {
    if names.is_empty() {
        return;
    }
    each_paint(n, &mut |p, overprint| {
        if overprint
            && let Paint::Pattern { pattern, .. } = p
            && let Some(copy) = names.get(pattern)
        {
            pattern.clone_from(copy);
        }
    });
    for c in n.children_mut().into_iter().flatten() {
        use_copies(Arc::make_mut(c), names);
    }
}

/// The rows of `n` and, for type on a path, those of its path.
fn rows(n: &Node) -> impl Iterator<Item = &AppearanceItem> {
    let frame = match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref(),
        _ => None,
    };
    n.appearance.items.iter().chain(frame.into_iter().flat_map(|a| &a.items))
}

/// The strokes of `n` that name a brush.
fn brushed_strokes(n: &Node) -> impl Iterator<Item = &StrokeLayer> {
    rows(n).filter_map(|i| match i {
        AppearanceItem::Stroke(st) if st.brush.is_some() => Some(st),
        _ => None,
    })
}

/// Call `f` with each paint of `n` itself, its characters included, and whether it overprints.
fn each_paint(n: &mut Node, f: &mut impl FnMut(&mut Paint, bool)) {
    let frame = match &mut n.kind {
        NodeKind::Text(t) => {
            for r in &mut t.runs {
                f(&mut r.style.fill, r.style.overprint_fill);
                f(&mut r.style.stroke, r.style.overprint_stroke);
            }
            t.type_path_paint.as_deref_mut()
        }
        _ => None,
    };
    for i in n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|a| &mut a.items)) {
        let overprint = i.overprint();
        f(i.paint_mut(), overprint);
    }
}

/// The patterns that the fills, strokes and characters of `n` itself paint with, and whether they
/// overprint.
fn patterns(n: &Node) -> impl Iterator<Item = (&str, bool)> {
    let runs = match &n.kind {
        NodeKind::Text(t) => t.runs.as_slice(),
        _ => &[],
    };
    let characters = runs.iter().flat_map(|r| [(&r.style.fill, r.style.overprint_fill), (&r.style.stroke, r.style.overprint_stroke)]);
    characters.chain(rows(n).map(|i| (i.paint(), i.overprint()))).filter_map(|(p, overprint)| match p {
        Paint::Pattern { pattern, .. } => Some((pattern.as_str(), overprint)),
        _ => None,
    })
}

fn uses_overprinting_pattern(n: &Arc<Node>) -> bool {
    patterns(n).any(|(_, overprint)| overprint) || n.children().is_some_and(|c| c.iter().any(uses_overprinting_pattern))
}

struct Copies<'a> {
    doc: &'a Document,
    /// The art of each symbol and how many objects it has.
    symbols: BTreeMap<&'a str, (&'a Node, usize)>,
    /// The copy of each pattern used so far.
    names: BTreeMap<String, String>,
    /// The names of all patterns.
    taken: BTreeSet<String>,
    /// Copies whose art hasn't been looked at yet.
    pending: Vec<PatternDef>,
    /// Objects that the symbol instances in the tiles may still draw.
    left: usize,
    /// Symbols already checked for patterns, keyed by whether the whole stamp overprints.
    stamp_symbols: BTreeSet<(&'a str, bool)>,
    /// The key of the copy of each placed file used so far.
    files: BTreeMap<String, String>,
    /// The keys of those files and copies whose art hasn't been looked at yet, and that art.
    pending_files: Vec<(String, String, Arc<Node>)>,
    brushes: BrushLookup,
    /// The brushes looked at: the placed file each is from, its name, and whether its strokes overprint.
    stamped: BTreeSet<(Option<Arc<str>>, Option<String>, bool)>,
}

impl Copies<'_> {
    /// Give the overprinting patterns of `n`'s subtree their copies. `all`: `n` is in one of those,
    /// so all the patterns it paints with overprint.
    fn node(&mut self, n: &mut Node, all: bool, depth: usize) {
        if all && let Some(art) = self.symbol(n, depth) {
            n.appearance.effects = vectorcraft_doc::symbol_overrides::art_effects(n);
            // The symbol's other instances knock out: this one is drawn as its art.
            n.kind = NodeKind::Group { children: vec![Arc::new(Node { visible: true, ..art })], clip: false };
            n.appearance.items.clear();
            if let Some(e) = n.extras_if_any() {
                e.symbol_overrides.clear();
                e.repeater_color = None;
            }
            return self.members(n, all, depth + 1);
        }
        if all && let NodeKind::PlacedDocument(placed) = &mut n.kind {
            // The file's other placements knock out.
            self.file(&mut placed.key);
        }
        each_paint(n, &mut |p, overprint| {
            if (overprint || all)
                && let Paint::Pattern { pattern, .. } = p
                && let Some(copy) = self.copy(pattern)
            {
                *pattern = copy;
            }
        });
        if all {
            brushed_strokes(n).for_each(|st| self.brush(st, true));
        }
        self.members(n, all, depth);
    }

    fn members(&mut self, n: &mut Node, all: bool, depth: usize) {
        for c in n.children_mut().into_iter().flatten() {
            self.node(Arc::make_mut(c), all, depth);
        }
    }

    /// Point `key` at the copy of the placed file under it. A file that wasn't read keeps its key.
    fn file(&mut self, key: &mut String) {
        if let Some(copy) = self.files.get(key) {
            key.clone_from(copy);
        } else if let Some(art) = self.doc.placed_art_of(key) {
            let copy = super::plates::private_key(key, "overprint", |name| self.taken.contains(name));
            self.taken.insert(copy.clone());
            self.files.insert(key.clone(), copy.clone());
            self.pending_files.push((std::mem::replace(key, copy.clone()), copy, art));
        }
    }

    /// The name of the copy of pattern `name`, `None` for a missing pattern.
    fn copy(&mut self, name: &str) -> Option<String> {
        if let Some(copy) = self.names.get(name) {
            return Some(copy.clone());
        }
        let def = self.doc.pattern(name)?;
        let base = format!("{name}.overprint");
        let copy = std::iter::once(base.clone()).chain((2..).map(|i| format!("{base}.{i}"))).find(|n| !self.taken.contains(n)).unwrap_or(base);
        self.taken.insert(copy.clone());
        self.names.insert(name.to_owned(), copy.clone());
        self.pending.push(PatternDef { name: copy.clone(), ..def.clone() });
        Some(copy)
    }

    /// Make the copies that the art of the brush of `st` uses ([`use_copies`]). `all`: the stroke
    /// overprints or is in a tile that does, so all the patterns in that art overprint.
    fn brush(&mut self, st: &StrokeLayer, all: bool) {
        if self.stamped.insert((st.brush_placement.clone(), st.brush.clone(), all))
            && let Some(brush) = self.brushes.stroke(self.doc, st)
        {
            brush.art().into_iter().for_each(|art| self.stamp(art, all));
        }
    }

    /// [`Self::brush`] for the art `n` of a brush.
    fn stamp(&mut self, n: &Node, all: bool) {
        let mut pending = vec![n];
        while let Some(n) = pending.pop() {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                let mut has_override = false;
                for paint in super::plates::override_paints(n) {
                    if let Paint::Pattern { pattern, .. } = paint {
                        self.copy(pattern);
                        has_override = true;
                    }
                }
                if (all || has_override)
                    && let Some((&name, &(art, _))) = self.symbols.get_key_value(symbol.as_str())
                    && self.stamp_symbols.insert((name, all))
                {
                    pending.push(art);
                }
                if all {
                    continue;
                }
            }
            for (name, overprint) in patterns(n) {
                if overprint || all {
                    self.copy(name);
                }
            }
            pending.extend(n.children().into_iter().flatten().rev().map(Arc::as_ref));
        }
    }

    /// The art that instance `n` of a symbol draws, `None` for other objects and past the limits on
    /// what instances draw.
    fn symbol(&mut self, n: &Node, depth: usize) -> Option<Node> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        if depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
            return None;
        }
        // The count comes off before the art is copied, so that nothing is copied past the limit.
        let (art, count) = *self.symbols.get(symbol.as_str())?;
        self.left = self.left.checked_sub(count)?;
        let art = vectorcraft_doc::symbol_overrides::instance_art(art, n);
        let mut room = Some(self.left);
        let placed = self.doc.place_symbol_art_reserving(symbol, &art, *xf, |pieces| {
            room = usize::try_from(pieces).ok().and_then(|pieces| self.left.checked_sub(pieces));
            room.is_some()
        });
        self.left = room?;
        placed
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, shapes};
    use vectorcraft_color::Color;
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::placed_document::{PageBox, RESOURCE_PREFIX, prime};
    use vectorcraft_doc::{Appearance, ImageBlob, LinkInfo, NodeId, PlacedDocument};

    use super::*;

    fn place(doc: &mut Document, key: &str, file: Document, art: Node) -> Node {
        let frame = file.artboards[0].rect;
        let p = PlacedDocument {
            link: LinkInfo::new(format!("{key}.vectorcraft")),
            key: key.into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: frame.width(),
            height: frame.height(),
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", key.as_bytes().to_vec());
        prime(&p, blob.bytes.clone(), (file, art, frame));
        doc.images.insert(key.into(), blob);
        Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(p)))
    }

    #[test]
    fn rewriting_a_nested_files_pattern_keeps_its_parents_baked_art() {
        let (outer, inner) = ("overprinting-tile-parent", "overprinting-tile-child");
        let mut file = Document::new(40.0, 40.0);
        let frame = file.artboards[0].rect;
        let solid = Appearance::basic(Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), Paint::None, 0.0);
        let tile = Node::path(NodeId(1), shapes::rectangle(frame), solid);
        file.patterns.push(PatternDef::new("Magenta", vec![Arc::new(tile)]));
        let mut look = Appearance::basic(pattern_paint("Magenta"), Paint::None, 0.0);
        look.fill_mut().unwrap().overprint = true;
        let fill = Node::path(NodeId(2), shapes::rectangle(frame), look);
        let art = Node::group(NodeId(0), vec![Arc::new(fill)]);
        let mut parent = Document::new(40.0, 40.0);
        let nested = place(&mut parent, inner, file.clone(), art.clone());
        let NodeKind::PlacedDocument(p) = &nested.kind else { panic!("a placed document") };
        let nested_key = format!("{RESOURCE_PREFIX}{outer}/{inner}");
        let mounted = PlacedDocument { key: nested_key.clone(), ..(**p).clone() };
        prime(&mounted, parent.images[inner].bytes.clone(), (file, art, frame));

        let mut doc = Document::new(40.0, 40.0);
        let placed = place(&mut doc, outer, parent, Node::group(NodeId(0), vec![Arc::new(nested)]));
        doc.insert(doc.default_layer(), 0, placed).unwrap();
        vectorcraft_brush::scope_placed_brushes(&mut doc);
        let mut doc = doc.with_placed_art().into_owned();
        let mut baked = doc.placed_file_art(outer).unwrap();
        baked.opacity = 0.5;
        doc.bake_placed_art(outer, baked);
        let before = doc.baked_placed_art(outer).unwrap();
        let child = doc.placed_art_of(&nested_key).unwrap();
        let (name, _) = patterns(&child.children().unwrap()[0]).next().unwrap();

        let (copied, tiles) = overprinting_tiles(&doc).unwrap();
        let child = copied.placed_art_of(&nested_key).unwrap();
        let (rewritten, _) = patterns(&child.children().unwrap()[0]).next().unwrap();
        assert_eq!(rewritten, tiles.patterns[name].as_str());
        assert_ne!(rewritten, name);
        assert!(Arc::ptr_eq(before, &copied.placed_art_of(outer).unwrap()));
    }
}
