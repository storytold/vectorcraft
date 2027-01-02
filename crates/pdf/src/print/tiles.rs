//! Overprinting pattern fills and strokes on PostScript plates.
//!
//! The finished tiling of such a pattern overprints what is below it, while the objects of its tiles
//! cover each other. A PDF plate draws the whole pattern with Darken. PostScript has no blending
//! modes: there the art of the tiles that has none of the plate's ink is marked
//! ([`super::plates::Separator`]), and the writer cuts it out of the tile instead of painting it
//! white. The same pattern without overprint knocks out, so overprinting uses get their own copy.
//!
//! The art of a brush is made while a plate is drawn, and its patterns overprint where the stroke
//! does. It gets the names of the copies then ([`use_copies`]). Each fill, stroke and character of the
//! files that an overprinting brush stamps overprints too, while the files' other placements keep their
//! own settings. Those files also get copies, which the brush places when it draws
//! ([`vectorcraft_doc::BrushPlate::overprinting_file`]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use vectorcraft_brush::BrushLookup;
use vectorcraft_color::Paint;
use vectorcraft_doc::swatches::{ShownArt as Shown, overrides_with_pattern, shown_art_members as art_members, symbols_repainted_with_patterns};
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind, PatternDef, StrokeLayer};

/// The most objects drawn for the symbol instances in the tiles and in the stamped files, and for those
/// with patterns of their own. An instance past it keeps knocking out the art below.
const MAX_INSTANCE_ART: usize = 100_000;

/// The copies that [`overprinting_tiles`] made.
#[derive(Default)]
pub(super) struct OverprintingTiles {
    /// The names of the patterns' copies, by those of the patterns.
    pub(super) patterns: BTreeMap<String, String>,
    /// The keys of the copies of placed files that the tiles show.
    pub(super) files: BTreeSet<String>,
    /// The keys of the copies of placed files that overprinting brushes stamp, by those of the files.
    pub(super) stamps: BTreeMap<String, String>,
    /// Some symbol instances were past the limits on what they draw ([`SYMBOLS_KNOCK_OUT`]).
    pub(super) limited: bool,
    /// An expanded Repeater lost its distortion.
    pub(super) undistorted: bool,
}

/// The warning for symbol instances that [`overprinting_tiles`] left as they are.
pub(super) const SYMBOLS_KNOCK_OUT: &str =
    "some symbols may knock out what is below them instead of overprinting because their art exceeds the symbol expansion limit";

/// What a node that [`Copies::node`] looks at is in.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    /// The art of the document or of a file placed in it: each paint overprints where it is set to.
    Own,
    /// The tiles of an overprinting pattern: all the patterns there overprint.
    Tile,
    /// A placed file that an overprinting brush stamps: every paint in Normal mode overprints.
    Stamp,
}

/// `doc` with copies of overprinting patterns, including ones in placed files and brush art, and
/// of the placed files in their tiles and in the art of overprinting brushes. `None` when no copy is
/// made.
pub(super) fn overprinting_tiles(doc: &Document) -> Option<(Document, OverprintingTiles)> {
    tiles_within(doc, MAX_INSTANCE_ART)
}

/// [`overprinting_tiles`], with at most `limit` objects drawn for symbol instances.
fn tiles_within(doc: &Document, limit: usize) -> Option<(Document, OverprintingTiles)> {
    let placed = super::plates::used_placed_art_with_brushes(doc);
    if doc.patterns.is_empty() && placed.is_empty() {
        return None;
    }
    let definitions = doc.symbols.iter().map(|s| &s.art).chain(doc.patterns.iter().flat_map(|p| &p.art));
    let roots: Vec<_> = doc.layers.iter().chain(definitions).chain(placed.iter().map(|(_, art)| art)).collect();
    let mut brushed = false;
    for root in &roots {
        Shown::Root.walk_where(root, Shown::includes_definition, &mut |n| brushed |= brushed_strokes(n).next().is_some());
    }
    let repainted = symbols_repainted_with_patterns(doc.symbols.iter().map(|s| (s.name.as_str(), &*s.art)));
    let uses_overprinting_pattern = |n: &Arc<Node>| can_overprint_patterns(n, &repainted);
    if !brushed && !roots.iter().any(|n| uses_overprinting_pattern(n)) {
        return None;
    }
    // Definitions that nothing printed uses get no copies, so they neither warn nor take from the limit.
    let drawn = super::plates::DrawnArt::of(doc, doc);
    let mut symbols = BTreeMap::new();
    for s in &doc.symbols {
        symbols.entry(s.name.as_str()).or_insert_with(|| (&*s.art, s.art.count_with_masks()));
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
        repainted: &repainted,
        names: BTreeMap::new(),
        taken,
        pending: vec![],
        left: limit,
        limited: false,
        undistorted: false,
        keeps_instances: false,
        drawn: &drawn,
        in_definition: false,
        stamp_symbols: BTreeSet::new(),
        files: BTreeMap::new(),
        pending_files: vec![],
        brushes: BrushLookup::default(),
        stamped: BTreeSet::new(),
    };
    copies.drawn_brushes(&placed);
    let mut d = doc.clone();
    // Keep instances in symbol definitions so enclosing instances can override their art.
    (copies.keeps_instances, copies.in_definition) = (true, true);
    for s in d.symbols.iter_mut().filter(|s| drawn.symbols.contains(&s.name)) {
        if uses_overprinting_pattern(&s.art) {
            copies.node(&mut s.art, Place::Own, 0, Shown::Root);
        }
    }
    (copies.keeps_instances, copies.in_definition) = (false, false);
    for n in &mut d.layers {
        if uses_overprinting_pattern(n) {
            copies.node(n, Place::Own, 0, Shown::Normally);
        }
    }
    if placed.iter().any(|(_, art)| uses_overprinting_pattern(art)) {
        // Updating a child clears its parents' baked art, so store their prepared art too.
        d.change_placed_art(placed, |_, art| {
            if uses_overprinting_pattern(art) {
                copies.node(art, Place::Own, 0, Shown::Normally);
            }
        });
    }
    copies.finish_pending(&mut d);
    // Give printed art and its copies first use of the budget.
    let tiles = d.patterns.iter_mut().take(doc.patterns.len()).filter(|p| drawn.patterns.contains(&p.name));
    for n in tiles.flat_map(|p| &mut p.art) {
        if uses_overprinting_pattern(n) {
            copies.node(n, Place::Own, 0, Shown::Normally);
        }
    }
    copies.finish_pending(&mut d);
    let mut made = OverprintingTiles { patterns: copies.names, limited: copies.limited, undistorted: copies.undistorted, ..Default::default() };
    for ((place, key), copy) in copies.files {
        if place == Place::Stamp {
            made.stamps.insert(key, copy);
        } else {
            made.files.insert(copy);
        }
    }
    (!made.patterns.is_empty() || !made.stamps.is_empty() || made.limited).then_some((d, made))
}

/// Name the pattern copies in brush art or a stamped file for a plate, after symbol overrides are
/// applied and blend modes have become those of the plate's ink.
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

/// The patterns that `n` itself draws with: those of its shown rows and its characters, and, where it is a symbol
/// instance, those of the shown rows of the shown objects in the art of its symbol that its overrides change. `symbol`
/// finds that art. Fills and strokes at 0% opacity count only with `clear`.
pub(super) fn drawn_patterns<'a>(n: &Node, clear: bool, symbol: impl FnOnce(&str) -> Option<&'a Node>) -> BTreeSet<String> {
    let counts = |opacity: f32| clear || opacity > 0.0;
    let add = |n: &Node, names: &mut BTreeSet<String>| {
        let runs = if let NodeKind::Text(t) = &n.kind { t.runs.as_slice() } else { &[] };
        let characters = runs.iter().map(|r| &r.style).flat_map(|style| {
            let stroked = style.has_stroke() && counts(style.stroke_opacity);
            [counts(style.fill_opacity).then_some(&style.fill), stroked.then_some(&style.stroke)]
        });
        let extras = [&n.extras().colorize, &n.extras().repeater_color].into_iter().filter_map(|p| p.as_deref());
        let own = rows(n).filter(|i| i.visible() && counts(i.opacity())).map(AppearanceItem::paint);
        for paint in own.chain(characters.flatten()).chain(extras) {
            if let Paint::Pattern { pattern, .. } = paint {
                names.insert(pattern.clone());
            }
        }
    };
    let mut names = BTreeSet::new();
    add(n, &mut names);
    if let NodeKind::SymbolInstance { symbol: name, .. } = &n.kind
        && overrides_with_pattern(n)
        && let Some(art) = symbol(name)
    {
        for o in n.extras().symbol_overrides.iter().filter(|o| shows_part(art, &o.path)) {
            for part in vectorcraft_doc::symbol_overrides::changed_parts(art, std::slice::from_ref(o)) {
                add(&part, &mut names);
            }
        }
    }
    names
}

/// Does an instance of a symbol with the art `art` draw the object at `path` in it: is neither that object nor a group
/// around it hidden? The root of the art is drawn whether or not it is shown.
fn shows_part(art: &Node, path: &[u32]) -> bool {
    let part = |end| vectorcraft_doc::symbol_overrides::part(art, &path[..end]);
    (1..=path.len()).all(|end| part(end).is_some_and(|n| n.visible))
}

/// The shown strokes of `n` that name a brush.
pub(super) fn brushed_strokes(n: &Node) -> impl Iterator<Item = &StrokeLayer> {
    rows(n).filter_map(|i| match i {
        AppearanceItem::Stroke(st) if st.visible && st.brush.is_some() => Some(st),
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

/// Whether symbol instance `n`, or an instance in the art of its symbol, gives its symbol's art a pattern.
/// `repainted`: the symbols with such an instance in their art.
fn repaints_with_pattern(n: &Node, repainted: &BTreeSet<String>) -> bool {
    matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if overrides_with_pattern(n) || repainted.contains(symbol))
}

/// Whether a pattern of `n`'s subtree overprints, or can where a symbol instance gives its symbol's art one
/// ([`repaints_with_pattern`]).
fn can_overprint_patterns(n: &Node, repainted: &BTreeSet<String>) -> bool {
    patterns(n).any(|(_, overprint)| overprint)
        || repaints_with_pattern(n, repainted)
        || n.children().is_some_and(|c| c.iter().any(|c| can_overprint_patterns(c, repainted)))
}

struct Copies<'a> {
    doc: &'a Document,
    /// The art of each symbol and how many objects it has.
    symbols: BTreeMap<&'a str, (&'a Node, usize)>,
    /// The symbols whose art holds an instance that gives its symbol's art a pattern.
    repainted: &'a BTreeSet<String>,
    /// The copy of each pattern used so far.
    names: BTreeMap<String, String>,
    /// The names of all patterns.
    taken: BTreeSet<String>,
    /// Copies whose art hasn't been looked at yet.
    pending: Vec<PatternDef>,
    /// Objects that the symbol instances may still draw.
    left: usize,
    /// An instance was past that or too deep.
    limited: bool,
    /// An expanded Repeater lost its distortion.
    undistorted: bool,
    /// Keep instances in symbol definitions and in blends or repeats that draw their own copies.
    keeps_instances: bool,
    /// What the printed art uses.
    drawn: &'a super::plates::DrawnArt,
    /// The art looked at is a symbol's own, whose transparent objects an instance can show.
    in_definition: bool,
    /// Symbols already checked for patterns, keyed by whether the whole stamp overprints.
    stamp_symbols: BTreeSet<(&'a str, bool)>,
    /// The key of the copy of each placed file used so far, by where the copy goes and the file's key.
    files: BTreeMap<(Place, String), String>,
    /// Those copies whose art hasn't been looked at yet.
    pending_files: Vec<FileCopy>,
    brushes: BrushLookup,
    /// The brushes looked at: the placed file each is from, its name, and whether its strokes overprint.
    stamped: BTreeSet<(Option<Arc<str>>, Option<String>, bool)>,
}

/// A copy of a placed file, whose art goes to `place`.
struct FileCopy {
    key: String,
    copy: String,
    art: Arc<Node>,
    place: Place,
}

impl<'a> Copies<'a> {
    /// Make the copies that the art of the brushes of printed art uses. `placed`: the art of the placed
    /// files that print.
    fn drawn_brushes(&mut self, placed: &[(String, Arc<Node>)]) {
        let (doc, drawn) = (self.doc, self.drawn);
        let mut brushes = |n: &Node| brushed_strokes(n).for_each(|st| self.brush(st, st.overprint));
        let tiles = doc.patterns.iter().filter(|p| drawn.patterns.contains(&p.name)).flat_map(|p| &p.art);
        for n in doc.layers.iter().chain(tiles).chain(placed.iter().map(|(_, art)| art)) {
            Shown::Normally.walk(n, &mut brushes);
        }
        for s in doc.symbols.iter().filter(|s| drawn.symbols.contains(&s.name)) {
            Shown::Root.walk_where(&s.art, |shown, n| drawn.shows(shown, n), &mut brushes);
        }
    }

    fn finish_pending(&mut self, d: &mut Document) {
        loop {
            if let Some(mut tile) = self.pending.pop() {
                for n in &mut tile.art {
                    self.node(n, Place::Tile, 0, Shown::Normally);
                }
                d.patterns.push(tile);
            } else if let Some(mut file) = self.pending_files.pop() {
                self.node(&mut file.art, file.place, 0, Shown::Normally);
                d.copy_placed_art(&file.key, &file.copy, file.art);
            } else {
                break;
            }
        }
    }

    /// Give the overprinting patterns of `n`'s subtree, which is in `place`, their copies, and mark what
    /// overprints in the copy of a stamped file.
    fn node(&mut self, n: &mut Arc<Node>, place: Place, depth: usize, shown: Shown) {
        let included = if self.in_definition { self.drawn.shows(shown, n) } else { shown.includes(n) };
        if !included {
            return;
        }
        let n = Arc::make_mut(n);
        let copied = place != Place::Own;
        let outer = self.keeps_instances;
        let mut members = shown.members(n);
        if copied && !outer && matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_)) && self.holds_instance(n, shown) {
            match self.arrangement(n) {
                Some(group) => {
                    *n = group;
                    members = Shown::Normally;
                }
                None => (self.limited, self.keeps_instances) = (true, true),
            }
        }
        // A pattern that an instance gives its symbol's art overprints where the paint it replaces does.
        let drawn = !self.keeps_instances && (copied || repaints_with_pattern(n, self.repainted));
        if drawn && let Some(art) = self.symbol(n, depth) {
            n.appearance.effects = vectorcraft_doc::symbol_overrides::art_effects(n);
            // The symbol's other instances knock out: this one is drawn as its art.
            n.kind = NodeKind::Group { children: vec![Arc::new(Node { visible: true, ..art })], clip: false };
            n.appearance.items.clear();
            if let Some(e) = n.extras_if_any() {
                e.symbol_overrides.clear();
                e.repeater_color = None;
            }
            return self.members(n, place, depth + 1, Shown::Root);
        }
        self.paints(n, place);
        self.keeps_instances |= !copied && matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_));
        self.members(n, place, depth, members);
        self.keeps_instances = outer;
    }

    fn paints(&mut self, n: &mut Node, place: Place) {
        let copied = place != Place::Own;
        if copied
            && let NodeKind::PlacedDocument(placed) = &mut n.kind
            // The file's other placements knock out.
            && let Some(copy) = self.file(&placed.key, place)
        {
            placed.key = copy;
        }
        if place == Place::Stamp {
            // A blend mode that becomes Normal on a spot plate overprints only there ([`use_copies`]).
            for (name, _) in patterns(n) {
                self.copy(name);
            }
            vectorcraft_brush::mark_own_overprints(n);
        }
        each_paint(n, &mut |p, overprint| {
            if (overprint || place == Place::Tile)
                && let Paint::Pattern { pattern, .. } = p
                && let Some(copy) = self.copy(pattern)
            {
                *pattern = copy;
            }
        });
        if copied {
            brushed_strokes(n).for_each(|st| self.brush(st, true));
        }
    }

    /// Lay out the copies before replacing symbol instances with their art.
    fn arrangement(&mut self, n: &Node) -> Option<Node> {
        let (doc, left) = (self.doc, &mut self.left);
        let mut group = vectorcraft_doc::with_mesh_sources(|| {
            vectorcraft_doc::symbol_overrides::with_source_inks(|| {
                let (mut g, _) = vectorcraft_effects::expanded_live_group_charged(Some(doc), n, left)?;
                g.visible = true;
                vectorcraft_effects::paint_groups_charged_where(doc, &mut g, left, |c| Shown::Normally.includes(c)).then_some(g)
            })
        })?;
        let written = vectorcraft_effects::WrittenArt { clear: false, masks: false, ..Default::default() };
        self.undistorted |= vectorcraft_effects::holds_distorted_repeater(doc, n, written);
        group.visible = n.visible;
        group.take_effects_as_group(n);
        if vectorcraft_doc::live::draws_as_one_element(n) {
            group.knockout = vectorcraft_doc::Knockout::Off;
        }
        group.extras_mut().attrs = n.extras().attrs.clone();
        Some(group)
    }

    fn members(&mut self, n: &mut Node, place: Place, depth: usize, shown: Shown) {
        let len = art_members(n).len();
        for c in n.children_mut().into_iter().flatten().take(len) {
            self.node(c, place, depth, shown);
        }
    }

    /// The key of the copy for `place` of the placed file under `key`. `None` for a file that wasn't read.
    fn file(&mut self, key: &str, place: Place) -> Option<String> {
        let used = (place, key.to_owned());
        if let Some(copy) = self.files.get(&used) {
            return Some(copy.clone());
        }
        let art = self.doc.placed_art_of(key)?;
        let copy = super::plates::private_key(key, "overprint", |name| self.taken.contains(name));
        self.taken.insert(copy.clone());
        self.files.insert(used, copy.clone());
        self.pending_files.push(FileCopy { key: key.to_owned(), copy: copy.clone(), art, place });
        Some(copy)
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
    /// overprints or is in a tile that does, so all the patterns and placed files in that art overprint.
    fn brush(&mut self, st: &StrokeLayer, all: bool) {
        if self.stamped.insert((st.brush_placement.clone(), st.brush.clone(), all))
            && let Some(brush) = self.brushes.stroke(self.doc, st)
        {
            brush.art().into_iter().for_each(|art| self.stamp(art, all));
        }
    }

    /// [`Self::brush`] for the art `n` of a brush.
    fn stamp(&mut self, n: &Node, all: bool) {
        let mut pending = vec![(n, Shown::Root, Shown::includes as fn(Shown, &Node) -> bool)];
        while let Some((n, shown, includes)) = pending.pop() {
            if !includes(shown, n) {
                continue;
            }
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                for paint in super::plates::override_paints(n) {
                    if let Paint::Pattern { pattern, .. } = paint {
                        self.copy(pattern);
                    }
                }
                if (all || repaints_with_pattern(n, self.repainted))
                    && let Some((&name, &(art, _))) = self.symbols.get_key_value(symbol.as_str())
                    && self.stamp_symbols.insert((name, all))
                {
                    pending.push((art, Shown::Root, Shown::includes_definition));
                }
                if all {
                    continue;
                }
            }
            if all && let NodeKind::PlacedDocument(placed) = &n.kind {
                self.file(&placed.key, Place::Stamp);
            }
            for (name, overprint) in patterns(n) {
                if overprint || all {
                    self.copy(name);
                }
            }
            let shown = shown.members(n);
            pending.extend(art_members(n).iter().rev().map(|c| (c.as_ref(), shown, includes)));
        }
    }

    /// Whether `n`'s subtree shows an instance that draws ([`Self::drawn_symbol`]).
    fn holds_instance(&self, n: &Node, shown: Shown) -> bool {
        shown.includes(n) && (self.drawn_symbol(n).is_some() || art_members(n).iter().any(|c| self.holds_instance(c, shown.members(n))))
    }

    /// The art of the symbol of instance `n` and how many objects it has. `None` for other objects and
    /// for an instance that shows nothing, also when its opacity override hides the art.
    fn drawn_symbol(&self, n: &Node) -> Option<(&'a Node, usize)> {
        let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
        let (art, count) = *self.symbols.get(symbol.as_str())?;
        let opacity = vectorcraft_doc::symbol_overrides::root_opacity(art, &n.extras().symbol_overrides);
        (Shown::Root.includes_definition(art) && opacity > 0.0).then_some((art, count))
    }

    /// The art that instance `n` of a symbol draws, `None` for other objects and past the limits on
    /// what instances draw.
    fn symbol(&mut self, n: &Node, depth: usize) -> Option<Node> {
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return None };
        let (art, count) = self.drawn_symbol(n)?;
        // The count comes off before the art is copied, so that nothing is copied past the limit.
        let left = self.left.checked_sub(count).filter(|_| depth < vectorcraft_doc::depth::MAX_DRAWN_DEPTH);
        self.limited |= left.is_none();
        self.left = left?;
        let art = vectorcraft_doc::symbol_overrides::instance_art(art, n);
        let mut room = Some(self.left);
        let placed = self.doc.place_symbol_art_reserving(symbol, &art, *xf, |pieces| {
            room = usize::try_from(pieces).ok().and_then(|pieces| self.left.checked_sub(pieces));
            room.is_some()
        });
        self.limited |= placed.is_none();
        self.left = room?;
        placed
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_brush::{Brush, BrushKind, Scatter, scope_placed_brushes, store};
    use vectorcraft_color::Color;
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::placed_document::{PageBox, RESOURCE_PREFIX, prime};
    use vectorcraft_doc::{Appearance, ImageBlob, LinkInfo, NodeId, OpacityMask, PlacedDocument, RepeatKind, RepeatSpec, Symbol, TileType};

    use super::*;

    /// An instance draws with the patterns of the parts that it changes, but not with those of a hidden part or of one
    /// in a hidden group. It draws the root of its symbol's art also when that is hidden.
    #[test]
    fn an_instance_draws_with_the_patterns_of_shown_parts() {
        use vectorcraft_doc::symbol_overrides::SymbolOverride;

        let tiles = |name: &str| Paint::Pattern { pattern: name.into(), xf: Default::default() };
        let drawn = |root: bool, group: bool, part: bool| {
            let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut path = Node::path(NodeId(1), square, Appearance::basic(tiles("Yellow"), Paint::solid(Color::BLACK), 1.0));
            path.visible = part;
            let mut inner = Node::group(NodeId(2), vec![Arc::new(path)]);
            inner.visible = group;
            let mut art = Node::group(NodeId(3), vec![Arc::new(inner)]);
            art.visible = root;
            let mut instance = Node::new(NodeId(4), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Default::default() });
            let change = SymbolOverride { path: vec![0, 0], stroke: Some(tiles("Black")), ..Default::default() };
            instance.extras_mut().symbol_overrides.push(change);
            drawn_patterns(&instance, true, |_| Some(&art)).into_iter().collect::<Vec<_>>()
        };
        let both = ["Black", "Yellow"];
        assert_eq!(drawn(true, true, true), both);
        assert_eq!(drawn(false, true, true), both);
        assert_eq!(drawn(true, false, true), [""; 0]);
        assert_eq!(drawn(true, true, false), [""; 0]);
    }

    /// An object draws with no pattern of a hidden row.
    #[test]
    fn an_object_draws_with_the_patterns_of_shown_rows() {
        let tiles = |name: &str| Paint::Pattern { pattern: name.into(), xf: Default::default() };
        for (shown, drawn) in [(true, vec!["Fill", "Stroke"]), (false, vec!["Stroke"])] {
            let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            let mut path = Node::path(NodeId(1), square, Appearance::basic(tiles("Fill"), tiles("Stroke"), 1.0));
            path.appearance.fill_mut().unwrap().visible = shown;
            let names: Vec<_> = drawn_patterns(&path, true, |_| None).into_iter().collect();
            assert_eq!(names, drawn, "fill shown: {shown}");
        }
    }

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

    fn square(bounds: Rect, paint: Paint, overprint: bool) -> Node {
        let mut look = Appearance::basic(paint, Paint::None, 0.0);
        look.fill_mut().unwrap().overprint = overprint;
        Node::path(NodeId(0), shapes::rectangle(bounds), look)
    }

    fn square_instance(id: NodeId) -> Node {
        Node::new(id, NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY })
    }

    fn pattern_instance_doc(art: Node) -> Document {
        let mut doc = Document::new(40.0, 40.0);
        let tile = square(doc.artboards[0].rect, Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0)), false);
        doc.patterns.push(PatternDef::new("Art", vec![Arc::new(tile)]));
        doc.symbols.push(Symbol { name: "Square".into(), art: Arc::new(art), dynamic: true });
        let mut instance = square_instance(doc.alloc_id());
        let fill = Some(pattern_paint("Art"));
        instance.extras_mut().symbol_overrides.push(vectorcraft_doc::SymbolOverride { fill, ..Default::default() });
        doc.insert(doc.default_layer(), 0, instance).unwrap();
        doc
    }

    /// An instance that gives an overprinting fill a pattern uses the pattern's copy.
    #[test]
    fn an_instance_with_a_pattern_of_its_own_is_drawn_up_to_the_limit() {
        let doc = pattern_instance_doc(square(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::solid(Color::BLACK), true));
        let (drawn, tiles) = overprinting_tiles(&doc).unwrap();
        assert!(!tiles.limited);
        let group = &drawn.layers[0].children().unwrap()[0];
        let (name, overprint) = patterns(&group.children().unwrap()[0]).next().unwrap();
        assert_eq!((name, overprint), (tiles.patterns["Art"].as_str(), true));

        let (left, tiles) = tiles_within(&doc, 0).unwrap();
        assert!(tiles.limited);
        assert!(matches!(left.layers[0].children().unwrap()[0].kind, NodeKind::SymbolInstance { .. }));
    }

    #[test]
    fn an_opacity_override_can_show_an_overprinting_pattern_override() {
        let mut art = square(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::solid(Color::BLACK), true);
        art.opacity = 0.0;
        let mut doc = pattern_instance_doc(art);
        let instance = &mut Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap()[0];
        Arc::make_mut(instance).extras_mut().symbol_overrides[0].opacity = Some(1.0);

        let (drawn, tiles) = overprinting_tiles(&doc).unwrap();
        let group = &drawn.layers[0].children().unwrap()[0];
        let painted = &group.children().unwrap()[0];
        assert!(painted.opacity > 0.0);
        assert_eq!(patterns(painted).next(), Some((tiles.patterns["Art"].as_str(), true)));
    }

    /// Let the instance of [`pattern_instance_doc`] change only the opacity of the object at `path` of its art.
    fn override_opacity_only(doc: &mut Document, path: &[u32], opacity: f32) {
        let instance = &mut Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap()[0];
        let own = vectorcraft_doc::SymbolOverride { path: path.to_vec(), opacity: Some(opacity), ..Default::default() };
        Arc::make_mut(instance).extras_mut().symbol_overrides = vec![own];
    }

    /// The definition stays an instance's source, so its transparent art takes the names of the copies.
    #[test]
    fn an_opacity_override_can_show_an_overprinting_pattern_of_the_definition() {
        let mut painted = square(Rect::new(0.0, 0.0, 40.0, 40.0), pattern_paint("Art"), true);
        painted.opacity = 0.0;
        let mut root = pattern_instance_doc(painted.clone());
        override_opacity_only(&mut root, &[], 1.0);
        let (drawn, tiles) = overprinting_tiles(&root).unwrap();
        assert_eq!(patterns(&drawn.symbols[0].art).next(), Some((tiles.patterns["Art"].as_str(), true)));

        let hidden = Node { opacity: 0.0, ..square(Rect::new(0.0, 0.0, 40.0, 40.0), pattern_paint("Hidden"), true) };
        let mut member = pattern_instance_doc(Node::group(NodeId(0), vec![Arc::new(painted), Arc::new(hidden)]));
        let tile = member.patterns[0].art.clone();
        member.patterns.push(PatternDef::new("Hidden", tile));
        override_opacity_only(&mut member, &[0], 1.0);
        let (drawn, tiles) = overprinting_tiles(&member).unwrap();
        let shown = &drawn.symbols[0].art.children().unwrap()[0];
        assert_eq!(patterns(shown).next(), Some((tiles.patterns["Art"].as_str(), true)));
        assert_eq!(tiles.patterns.keys().collect::<Vec<_>>(), ["Art"], "the other object stays hidden");

        override_opacity_only(&mut root, &[], 0.0);
        assert!(overprinting_tiles(&root).is_none(), "no instance shows the art");
    }

    #[test]
    fn an_opacity_override_can_show_an_overprinting_brush_of_the_definition() {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.overprint) = (Some("Stamp".into()), true);
        let mut line = Node::path(NodeId(0), shapes::line((0.0, 20.0).into(), (40.0, 20.0).into()), look);
        line.opacity = 0.0;
        let mut doc = pattern_instance_doc(line);
        let art = square(Rect::new(0.0, 0.0, 10.0, 10.0), pattern_paint("Art"), false);
        store(&mut doc, &[Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        override_opacity_only(&mut doc, &[], 1.0);

        let (drawn, tiles) = overprinting_tiles(&doc).unwrap();
        assert_eq!(tiles.patterns.keys().collect::<Vec<_>>(), ["Art"]);
        assert!(drawn.pattern(&tiles.patterns["Art"]).is_some());

        override_opacity_only(&mut doc, &[], 0.0);
        assert!(overprinting_tiles(&doc).is_none(), "no instance shows the stroke");
    }

    /// A hidden overprinting stroke makes no copy of a pattern in the art of its brush, beside a shown stroke of
    /// another brush too.
    #[test]
    fn a_hidden_stroke_makes_no_copies_for_its_brush() {
        let stroke = |brush: &str, visible: bool| {
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
            (stroke.brush, stroke.overprint, stroke.visible) = (Some(brush.into()), true, visible);
            AppearanceItem::Stroke(stroke)
        };
        let stamp = |name: &str, paint: Paint| {
            let art = square(Rect::new(0.0, 0.0, 10.0, 10.0), paint, false);
            Brush { name: name.into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }
        };
        for (case, visible, want) in [("shown", true, vec!["Art"]), ("hidden", false, vec![])] {
            let look = Appearance { items: vec![stroke("Plain", true), stroke("Stamp", visible)], ..Appearance::default() };
            let mut doc = pattern_instance_doc(square(Rect::new(0.0, 0.0, 10.0, 10.0), Paint::None, false));
            let line = Node::path(doc.alloc_id(), shapes::line((0.0, 20.0).into(), (40.0, 20.0).into()), look);
            store(&mut doc, &[stamp("Stamp", pattern_paint("Art")), stamp("Plain", Paint::solid(Color::BLACK))]);
            doc.insert(doc.default_layer(), 1, line).unwrap();
            let copied = overprinting_tiles(&doc).map(|(_, tiles)| tiles.patterns.into_keys().collect::<Vec<_>>());
            assert_eq!(copied.unwrap_or_default(), want, "a {case} stroke");
        }
    }

    #[test]
    fn an_instance_that_its_opacity_override_hides_leaves_the_budget() {
        let art = square(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::solid(Color::BLACK), true);
        let limit = art.count_with_masks();
        let mut doc = pattern_instance_doc(art);
        let mut hidden = (*doc.layers[0].children().unwrap()[0]).clone();
        hidden.id = doc.alloc_id();
        hidden.extras_mut().symbol_overrides[0].opacity = Some(0.0);
        doc.insert(doc.default_layer(), 0, hidden).unwrap();

        let (drawn, tiles) = tiles_within(&doc, limit).unwrap();
        assert!(!tiles.limited);
        let children = drawn.layers[0].children().unwrap();
        let kinds: Vec<_> = children.iter().map(|n| matches!(n.kind, NodeKind::SymbolInstance { .. })).collect();
        assert_eq!(kinds, [true, false], "only the visible instance is drawn as its art");
        let painted = &children[1].children().unwrap()[0];
        assert_eq!(patterns(painted).next(), Some((tiles.patterns["Art"].as_str(), true)));
    }

    /// The repeat has no art to lay out, so the budget of 0 is enough.
    #[test]
    fn a_repeat_of_an_instance_that_its_opacity_override_hides_stays_live() {
        let mut doc = pattern_instance_doc(square(Rect::new(0.0, 0.0, 5.0, 5.0), Paint::solid(Color::BLACK), true));
        override_opacity_only(&mut doc, &[], 0.0);
        let instance = doc.layers[0].children().unwrap()[0].id;
        let instance = doc.remove(instance).unwrap();
        let kind =
            RepeatKind::Grid { h_spacing: 3.0, v_spacing: 4.0, rows: 2, cols: 2, grid_type: TileType::Grid, flip_rows: false, flip_cols: false };
        let live = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source: vec![instance] })));
        doc.patterns.push(PatternDef::new("Outer", vec![live.clone()]));
        let mut fill = square(doc.artboards[0].rect, pattern_paint("Outer"), true);
        fill.id = doc.alloc_id();
        doc.insert(doc.default_layer(), 0, fill).unwrap();

        let (drawn, tiles) = tiles_within(&doc, 0).unwrap();
        assert!(!tiles.limited);
        assert_eq!(drawn.pattern(&tiles.patterns["Outer"]).unwrap().art[0], live);
    }

    #[test]
    fn an_instance_in_an_ordinary_tile_uses_the_overprinting_copy_of_its_fill() {
        let mut doc = pattern_instance_doc(square(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::solid(Color::BLACK), true));
        let instance = doc.layers[0].children().unwrap()[0].id;
        let instance = doc.remove(instance).unwrap();
        doc.patterns.push(PatternDef::new("Outer", vec![instance]));
        let mut fill = square(doc.artboards[0].rect, pattern_paint("Outer"), false);
        fill.id = doc.alloc_id();
        doc.insert(doc.default_layer(), 0, fill).unwrap();

        let (drawn, tiles) = overprinting_tiles(&doc).unwrap();
        let group = &drawn.pattern("Outer").unwrap().art[0];
        let painted = &group.children().unwrap()[0];
        let copy = &tiles.patterns["Art"];
        assert_eq!(patterns(painted).next(), Some((copy.as_str(), true)));
        assert!(drawn.pattern(copy).is_some());
    }

    #[test]
    fn an_overprinting_brush_copies_only_the_placed_art_that_was_read() {
        let mut doc = Document::new(40.0, 40.0);
        let file = Document::new(40.0, 40.0);
        let bounds = file.artboards[0].rect;
        let art = square(bounds, Paint::solid(Color::BLACK), false);
        let placed = place(&mut doc, "read-stamp", file, art);
        let NodeKind::PlacedDocument(p) = &placed.kind else { panic!("expected a placed document") };
        let missing = PlacedDocument { key: "unread-stamp".into(), ..(**p).clone() };
        let missing = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(missing)));
        let art = Node::group(doc.alloc_id(), vec![Arc::new(placed), Arc::new(missing)]);
        store(&mut doc, &[Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.overprint) = (Some("Stamp".into()), true);
        let line = Node::path(doc.alloc_id(), shapes::line((0.0, 20.0).into(), (40.0, 20.0).into()), look);
        doc.insert(doc.default_layer(), 0, line).unwrap();
        scope_placed_brushes(&mut doc);
        let doc = doc.with_placed_art();

        assert!(doc.placed_art_of("unread-stamp").is_none());
        let (drawn, tiles) = overprinting_tiles(&doc).unwrap();
        assert!(drawn.placed_art_of(&tiles.stamps["read-stamp"]).is_some());
        assert!(!tiles.stamps.contains_key("unread-stamp"));
    }

    #[test]
    fn an_image_with_the_key_of_a_placed_file_leaves_the_files_patterns_drawn() {
        let mut doc = Document::new(40.0, 40.0);
        let mut file = Document::new(40.0, 40.0);
        let bounds = file.artboards[0].rect;
        file.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(bounds, Paint::solid(Color::BLACK), false))]));
        let placed = place(&mut doc, "shared-key", file, square(bounds, pattern_paint("Tile"), false));
        let image = vectorcraft_doc::ImageObject {
            key: "shared-key".into(),
            width: 1,
            height: 1,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        // An image on each side of the file, so that one is found first in either order.
        let image = NodeKind::Image(Box::new(image));
        let (below, above) = (Node::new(doc.alloc_id(), image.clone()), Node::new(doc.alloc_id(), image));
        for n in [above, placed, below] {
            doc.insert(doc.default_layer(), 0, n).unwrap();
        }
        scope_placed_brushes(&mut doc);
        let doc = doc.with_placed_art();

        assert_eq!(doc.patterns.len(), 1);
        let drawn = crate::print::plates::DrawnArt::of(&doc, &doc);
        assert!(drawn.patterns.contains(&doc.patterns[0].name));
    }

    #[test]
    fn symbols_in_an_overprinting_tile_keep_the_live_grid_spacing() {
        let mut doc = Document::new(100.0, 100.0);
        let art = Arc::new(square(Rect::new(1.0, 3.0, 5.0, 8.0), Paint::solid(Color::BLACK), false));
        doc.symbols.push(Symbol { name: "Square".into(), art: art.clone(), dynamic: false });
        let mut instance = square_instance(doc.alloc_id());
        let color = Paint::solid(Color::cmyk(0.0, 1.0, 0.0, 0.0));
        instance.extras_mut().repeater_color = Some(Box::new(color.clone()));
        let kind =
            RepeatKind::Grid { h_spacing: 3.0, v_spacing: 4.0, rows: 2, cols: 2, grid_type: TileType::Grid, flip_rows: false, flip_cols: false };
        let repeat = RepeatSpec { kind, source: vec![Arc::new(instance)] };
        let expected: Vec<_> = repeat
            .expand(Some(&doc))
            .iter()
            .map(|copy| {
                let NodeKind::SymbolInstance { symbol, xf } = &copy.children().unwrap()[0].kind else { panic!("expected a symbol instance") };
                doc.place_symbol_art(symbol, &art, *xf).unwrap().geometric_bounds().unwrap()
            })
            .collect();
        assert!(expected.len() > 1);
        let live = Arc::new(Node::new(doc.alloc_id(), NodeKind::Repeat(repeat)));
        doc.patterns.push(PatternDef::new("Art", vec![live.clone()]));
        let mut fill = square(doc.artboards[0].rect, pattern_paint("Art"), true);
        fill.id = doc.alloc_id();
        doc.insert(doc.default_layer(), 0, fill).unwrap();

        let (drawn, tiles) = overprinting_tiles(&doc).unwrap();
        assert!(!tiles.limited);
        let group = &drawn.pattern(&tiles.patterns["Art"]).unwrap().art[0];
        let actual: Vec<_> = group
            .children()
            .unwrap()
            .iter()
            .map(|copy| {
                let instance = &copy.children().unwrap()[0];
                let painted = &instance.children().unwrap()[0];
                assert_eq!(painted.appearance.fill_paint(), color);
                painted.geometric_bounds().unwrap()
            })
            .collect();
        assert_eq!(actual, expected);

        let (left, tiles) = tiles_within(&doc, 0).unwrap();
        assert!(tiles.limited);
        assert_eq!(left.pattern(&tiles.patterns["Art"]).unwrap().art[0], live);
    }

    #[test]
    fn linked_masks_count_toward_the_symbol_expansion_limit() {
        let bounds = Rect::new(0.0, 0.0, 40.0, 40.0);
        let mask = OpacityMask::new(square(bounds, Paint::solid(Color::WHITE), false), true);
        let art = square(bounds, Paint::solid(Color::BLACK), true).with_mask(Some(Box::new(mask)));
        let (without_mask, with_mask) = (art.count(), art.count_with_masks());
        let doc = pattern_instance_doc(art);

        let (left, tiles) = tiles_within(&doc, without_mask).unwrap();
        assert!(tiles.limited);
        assert!(matches!(left.layers[0].children().unwrap()[0].kind, NodeKind::SymbolInstance { .. }));

        let (drawn, tiles) = tiles_within(&doc, with_mask).unwrap();
        assert!(!tiles.limited);
        let group = &drawn.layers[0].children().unwrap()[0];
        assert!(group.children().unwrap()[0].extras().mask.as_ref().unwrap().linked);
    }

    #[test]
    fn a_hidden_group_leaves_the_budget_for_a_visible_instance() {
        let mut art = square(Rect::new(0.0, 0.0, 40.0, 40.0), Paint::solid(Color::BLACK), true);
        art.visible = false;
        let limit = art.count_with_masks();
        let clear_art = Node { opacity: 0.0, ..art.clone() };
        let mut doc = pattern_instance_doc(art);
        let instance = doc.layers[0].children().unwrap()[0].clone();
        let mut skipped = Vec::new();
        for (visible, opacity) in [(false, 1.0), (true, 0.0), (true, f32::NAN)] {
            let copy = Arc::new(Node { id: doc.alloc_id(), ..(*instance).clone() });
            let group = Node::group(doc.alloc_id(), vec![copy]);
            skipped.push(Arc::new(Node { visible, opacity, ..group }));
        }
        let mut clear = Node { id: doc.alloc_id(), ..(*instance).clone() };
        clear.kind = NodeKind::SymbolInstance { symbol: "Clear".into(), xf: Affine::IDENTITY };
        doc.symbols.push(Symbol { name: "Clear".into(), art: Arc::new(clear_art), dynamic: true });
        let children = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
        children.splice(..0, skipped.iter().cloned().chain([Arc::new(clear)]));

        let (drawn, tiles) = tiles_within(&doc, limit).unwrap();
        assert!(!tiles.limited);
        let children = drawn.layers[0].children().unwrap();
        assert!(children.iter().zip(&skipped).all(|(actual, skipped)| Arc::ptr_eq(actual, skipped)));
        assert!(matches!(children[skipped.len()].kind, NodeKind::SymbolInstance { .. }));
        let painted = &children.last().unwrap().children().unwrap()[0];
        assert!(painted.visible);
        assert_eq!(patterns(painted).next(), Some((tiles.patterns["Art"].as_str(), true)));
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
