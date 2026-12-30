//! The page's type that painted patterns draw from their tiles. A page has the repeats of a pattern as
//! text objects of its own, and the layers have the type once, in the tile.

use std::collections::{HashMap, HashSet};

use vectorcraft_color::Paint;
use vectorcraft_doc::pattern::art_size;
use vectorcraft_doc::{Appearance, AppearanceItem, PatternDef, SymbolBoxes};

use super::build::{MAX_PLACED_DEPTH, moved_by_effects, paint_shows};
use super::compare::{non_printing_in, on_page};
use super::slots::{MAX_PAIRS, OUTLINE_REACH};
use super::{Affine, Arc, Document, Node, NodeKind, Rect};

/// How much [`TilePlaces`] looks at: the objects passed, those in symbols once for each instance, and
/// the size of those that a pattern paints.
const MAX_TILE_SEARCH: usize = 4_000_000;

/// The most that text of the page is higher or wider than the type of a tile that draws it, as a
/// multiple: their fonts can differ.
const MAX_LARGER: f64 = 1.5;

/// The most positions of a tile looked at around the middle of a text of the page.
const MAX_REPEATS: f64 = 10_000.0;

/// Type that shows in a tile: its words ([`whole_words`]) and its box in the tile's art.
struct TileText {
    words: HashSet<String>,
    bounds: Rect,
}

/// A pattern whose tile has type that shows.
struct Tile<'a> {
    def: &'a PatternDef,
    texts: Vec<TileText>,
    /// The size of the tile's art, which finding the repeats measures.
    size: usize,
    /// The box that the tile and its art take up.
    reach: Rect,
}

impl<'a> Tile<'a> {
    /// `None` when no type shows in the tile of `def`.
    fn of(def: &'a PatternDef) -> Option<Self> {
        let mut texts = vec![];
        def.art.iter().for_each(|a| shown_texts(a, None, 0, &mut texts));
        if texts.is_empty() {
            return None;
        }
        let size = def.art.iter().map(|a| art_size(a)).fold(0, usize::saturating_add);
        let reach = def.art_bounds().map_or(def.tile, |b| b.union(def.tile));
        Some(Self { def, texts, size, reach })
    }

    /// About how much work [`PatternDef::offsets_placed`] does for `region` with the placement `at`.
    /// `None` for a placement that draws no type to read: tiles flattened to a line, or so small that
    /// more than [`MAX_REPEATS`] of them can be there.
    fn search_cost(&self, at: Affine, region: Rect) -> Option<usize> {
        let region = at.inverse().transform_rect_bbox(region);
        let (w, h) = (self.def.width(), self.def.height());
        let (across, down) = self.def.tile_type.steps(w, h);
        let columns = (region.width() + self.reach.width() + 2.0 * w) / across + 5.0;
        let rows = (region.height() + self.reach.height() + 2.0 * h) / down + 5.0;
        let repeats = columns * rows;
        (repeats <= MAX_REPEATS).then(|| self.size.saturating_add(repeats as usize))
    }
}

/// An object, on the layers or in the art of a symbol placed there, that a pattern paints.
struct Place<'a> {
    /// The object's box, cut to the clips it is in.
    bounds: Rect,
    pattern: &'a str,
    /// The pattern's space → the document.
    at: Affine,
}

/// Where patterns draw the type of their tiles on the layers of a document.
struct TilePlaces<'a> {
    /// The patterns with type in their tiles, by name.
    tiles: HashMap<&'a str, Tile<'a>>,
    symbols: HashMap<&'a str, &'a Node>,
    boxes: SymbolBoxes<'a>,
    places: Vec<Place<'a>>,
    /// How much more is looked at ([`MAX_TILE_SEARCH`]).
    left: usize,
}

impl<'a> TilePlaces<'a> {
    /// The places on `doc`'s layers, on a page that draws the layers that don't print where
    /// `non_printing`; `None` when no tile has type that shows.
    fn of(doc: &'a Document, non_printing: bool) -> Option<Self> {
        // Paints name the first of the patterns with one name.
        let named: HashMap<&str, &PatternDef> = doc.patterns.iter().rev().map(|p| (p.name.as_str(), p)).collect();
        let tiles: HashMap<&str, Tile<'_>> = named.into_iter().filter_map(|(name, p)| Some((name, Tile::of(p)?))).collect();
        if tiles.is_empty() {
            return None;
        }
        let mut symbols = HashMap::new();
        for s in &doc.symbols {
            symbols.entry(s.name.as_str()).or_insert(&*s.art);
        }
        let mut found = Self { tiles, symbols, boxes: doc.symbol_boxes(), places: vec![], left: MAX_TILE_SEARCH };
        for l in &doc.layers {
            found.look(l, Affine::IDENTITY, (non_printing, None), 0);
        }
        Some(found)
    }

    /// Adds the places of `n`, `depth` deep in the document, and of the objects in it. `at` places the
    /// art `n` is in, `non_printing` follows [`on_page`], and `clip` is the box that the clips around `n`
    /// have in common in the document. The art of a symbol that `n` gives other paints isn't looked at.
    fn look(&mut self, n: &'a Node, at: Affine, (non_printing, clip): (bool, Option<Rect>), depth: usize) {
        if depth > MAX_PLACED_DEPTH || self.left == 0 || !on_page(n, non_printing) || !draws(n) {
            return;
        }
        self.left -= 1;
        let cut = |b: Rect| {
            let b = at.transform_rect_bbox(b);
            clip.map_or(b, |clip| clip.intersect(b))
        };
        let painting = self.painting(n);
        if !painting.is_empty() {
            self.left = self.left.saturating_sub(painting.len().saturating_add(art_size(n)));
            if let Some(bounds) = n.visual_bounds_with(&self.boxes).map(cut).filter(|b| !b.is_zero_area()) {
                self.places.extend(painting.into_iter().map(|(pattern, xf)| Place { bounds, pattern, at: at * xf }));
            }
        }
        let inside = match n.clipping_path() {
            Some(path) => {
                let Some(own) = path.geometric_bounds() else { return };
                Some(cut(own))
            }
            None => clip,
        };
        let inner = (non_printing_in(n, non_printing), inside);
        if let NodeKind::SymbolInstance { symbol, xf } = &n.kind
            && n.extras().symbol_overrides.is_empty()
            && n.extras().repeater_color.is_none()
            && let Some(art) = self.symbols.get(symbol.as_str()).copied()
        {
            self.look(art, at * *xf, inner, depth + 1);
        }
        for c in own_members(n) {
            self.look(c, at, inner, depth + 1);
        }
    }

    /// The patterns of `tiles` that paint `n` itself, with its own fills and strokes or as its
    /// characters' or its type path's, and where each is placed in the art `n` is in.
    fn painting(&self, n: &'a Node) -> Vec<(&'a str, Affine)> {
        let mut found = vec![];
        let mut add = |paint: &'a Paint, space: Affine| {
            if let Paint::Pattern { pattern, xf } = paint
                && self.tiles.contains_key(pattern.as_str())
            {
                found.push((pattern.as_str(), space * *xf));
            }
        };
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. } => {
                drawn_paints(&n.appearance).for_each(|p| add(p, Affine::IDENTITY));
            }
            NodeKind::Text(t) => {
                drawn_paints(&n.appearance).for_each(|p| add(p, Affine::IDENTITY));
                if let Some(path) = t.type_path_paint.as_deref() {
                    drawn_paints(path).for_each(|p| add(p, Affine::IDENTITY));
                }
                // The characters' patterns are placed in the type's own space.
                for style in t.runs.iter().filter(|r| !r.text.is_empty()).map(|r| &r.style) {
                    add(&style.fill, t.xf);
                    if style.has_stroke() {
                        add(&style.stroke, t.xf);
                    }
                }
            }
            _ => {}
        }
        found
    }

    /// Does a pattern draw page text with the words `words` and the box `b`: is a repeat of type in its
    /// tile that has every one of them there, on the object it paints? `false` once `work`, the
    /// comparisons left, runs out.
    fn draws(&self, words: &[String], b: Rect, work: &mut usize) -> bool {
        let middle = Rect::from_center_size(b.center(), (0.0, 0.0)).inflate(OUTLINE_REACH, OUTLINE_REACH);
        let mut spend = |cost: usize| match work.checked_sub(cost) {
            Some(left) => {
                *work = left;
                true
            }
            None => {
                *work = 0;
                false
            }
        };
        for place in &self.places {
            if !spend(1) {
                return false;
            }
            if place.bounds.intersect(b).is_zero_area() {
                continue;
            }
            let Some(tile) = self.tiles.get(place.pattern) else { continue };
            if !spend(words.len().saturating_mul(tile.texts.len())) {
                return false;
            }
            let texts: Vec<Rect> = tile.texts.iter().filter(|t| words.iter().all(|w| t.words.contains(w))).map(|t| t.bounds).collect();
            if texts.is_empty() {
                continue;
            }
            let Some(cost) = tile.search_cost(place.at, middle) else { continue };
            if !spend(cost) {
                return false;
            }
            let repeats = tile.def.offsets_placed(place.at, middle);
            if !spend(repeats.len().saturating_mul(texts.len())) {
                return false;
            }
            let there = |drawn: Rect| {
                drawn.inflate(OUTLINE_REACH, OUTLINE_REACH).contains(b.center())
                    && b.width() <= drawn.width() * MAX_LARGER
                    && b.height() <= drawn.height() * MAX_LARGER
                    && !drawn.intersect(place.bounds).is_zero_area()
            };
            if repeats.iter().any(|o| {
                let at = place.at * tile.def.instance_xf(*o);
                texts.iter().any(|t| there(at.transform_rect_bbox(*t)))
            }) {
                return true;
            }
        }
        false
    }
}

/// Does `n` show where its own settings and place say: visible, not fully transparent, without an
/// opacity mask or effects that move it, and not a guide?
fn draws(n: &Node) -> bool {
    n.visible
        && n.opacity > 0.0
        && n.extras().mask.as_deref().is_none_or(|m| m.disabled)
        && !matches!(n.kind, NodeKind::Path { guide: true, .. })
        && !moved_by_effects(n)
}

/// The objects in `n` that paint themselves: a compound path and a compound shape paint their members.
fn own_members(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    n.children().filter(|_| !matches!(n.kind, NodeKind::Compound { .. }) && !n.is_compound_shape()).into_iter().flatten()
}

/// The paints of the fills and strokes of `a` that draw.
fn drawn_paints(a: &Appearance) -> impl Iterator<Item = &Paint> {
    let weightless = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0);
    a.items.iter().filter(move |i| i.visible() && i.opacity() > 0.0 && !weightless(i)).map(AppearanceItem::paint)
}

/// Adds the type that shows in `n`, an object `depth` deep in a tile's art, to `out`. `clip` is the box
/// that the clips around `n` have in common.
fn shown_texts(n: &Node, clip: Option<Rect>, depth: usize, out: &mut Vec<TileText>) {
    if depth > MAX_PLACED_DEPTH || !draws(n) {
        return;
    }
    if matches!(n.kind, NodeKind::Text(_))
        && paint_shows(n) == Some(true)
        && let Some(bounds) = n.visual_bounds()
        && clip.is_none_or(|clip| !clip.intersect(bounds).is_zero_area())
    {
        let words: HashSet<String> = whole_words(n).into_iter().collect();
        if !words.is_empty() {
            out.push(TileText { words, bounds });
        }
    }
    let inside = match n.clipping_path() {
        Some(path) => {
            let Some(own) = path.geometric_bounds() else { return };
            Some(clip.map_or(own, |clip| clip.intersect(own)))
        }
        None => clip,
    };
    own_members(n).for_each(|c| shown_texts(c, inside, depth + 1, out));
}

/// The words of `n`, when it is text, in lower case and with every character they have, those with no
/// meaning of their own (a symbol font's) included.
fn whole_words(n: &Node) -> Vec<String> {
    let NodeKind::Text(t) = &n.kind else { return vec![] };
    let text = t.plain_text().to_lowercase();
    text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// Takes the page's type that patterns' tiles draw on `doc`'s layers out of `objects`, the page's text
/// objects moved there: text where an object that shows is painted with a repeat of type that has
/// every word of the text. The rest of a text object that also has other type stays. `non_printing`
/// follows [`on_page`]. Patterns in the art of brushes and in the tiles of other patterns aren't looked
/// for. Nothing more is taken past [`MAX_PAIRS`] comparisons.
pub(super) fn take_tile_words(objects: &mut Vec<Vec<Arc<Node>>>, doc: &Document, non_printing: bool) -> Vec<Vec<Arc<Node>>> {
    take_within(objects, doc, non_printing, MAX_PAIRS)
}

/// [`take_tile_words`] with at most `work` comparisons.
fn take_within(objects: &mut Vec<Vec<Arc<Node>>>, doc: &Document, non_printing: bool, mut work: usize) -> Vec<Vec<Arc<Node>>> {
    if objects.is_empty() {
        return vec![];
    }
    let Some(tiles) = TilePlaces::of(doc, non_printing).filter(|t| !t.places.is_empty()) else { return vec![] };
    let mut taken = vec![];
    for object in std::mem::take(objects) {
        let (mut drawn, mut rest, mut type_left) = (vec![], vec![], false);
        for n in object {
            let words = whole_words(&n);
            if !words.is_empty() && n.visual_bounds().is_some_and(|b| tiles.draws(&words, b, &mut work)) {
                drawn.push(n);
            } else {
                type_left |= !words.is_empty();
                rest.push(n);
            }
        }
        if drawn.is_empty() || type_left {
            objects.push(rest);
        } else {
            // What is left is the outlines of the type's strokes.
            drawn.extend(rest);
        }
        if !drawn.is_empty() {
            taken.push(drawn);
        }
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::super::NodeId;
    use super::*;

    use vectorcraft_color::Color;
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::{CharStyle, OpacityMask, Symbol, TextObject};

    /// The text `spelled` in black, of `size` points, from (`x`, `y`).
    fn sized(spelled: &str, size: f64, x: f64, y: f64) -> Arc<Node> {
        let style = CharStyle { size, fill: Paint::solid(Color::BLACK), ..Default::default() };
        let text = TextObject::point(craft_geom::Point::new(x, y), spelled, style);
        Arc::new(Node::new(NodeId(900), NodeKind::Text(Box::new(text))))
    }

    /// The text `spelled` in black, of 8 points, from (`x`, `y`).
    fn typed(spelled: &str, x: f64, y: f64) -> Arc<Node> {
        sized(spelled, 8.0, x, y)
    }

    fn rectangle(x0: f64, y0: f64, x1: f64, y1: f64) -> Node {
        Node::path(NodeId(901), craft_geom::shapes::rectangle(Rect::new(x0, y0, x1, y1)), Appearance::default())
    }

    /// `art` clipped to the box from (`x0`, `y0`) to (`x1`, `y1`).
    fn clipped(art: Arc<Node>, x0: f64, y0: f64, x1: f64, y1: f64) -> Arc<Node> {
        let mut clip = rectangle(x0, y0, x1, y1);
        clip.set_clipping_path(true);
        Arc::new(Node::new(NodeId(902), NodeKind::Group { children: vec![Arc::new(clip), art], clip: true }))
    }

    /// A box from (5, 85) to (155, 105), painted with the pattern Words and then changed by `change`.
    /// The pattern's tile, 200 wide and 60 high from the origin, has the art `art`: what is at (x, 40)
    /// there is drawn at (x, 100) on the box.
    fn tiled(art: Vec<Arc<Node>>, change: &dyn Fn(&mut Node)) -> Document {
        let mut doc = Document::new(200.0, 200.0);
        let mut def = PatternDef::new("Words", art);
        def.tile = Rect::new(0.0, 0.0, 200.0, 60.0);
        doc.patterns.push(def);
        let mut n = rectangle(5.0, 85.0, 155.0, 105.0);
        n.appearance = Appearance::basic(pattern_paint("Words"), Paint::None, 0.0).into();
        change(&mut n);
        *members(&mut doc) = vec![Arc::new(n)];
        doc
    }

    /// [`tiled`] with the text Words in the tile and the box as it is.
    fn plain() -> Document {
        tiled(vec![typed("Words", 10.0, 40.0)], &|_| {})
    }

    fn members(doc: &mut Document) -> &mut Vec<Arc<Node>> {
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap()
    }

    /// Is `n`, alone in a text object of the page, drawn by a tile of `doc`?
    fn taken(n: Arc<Node>, doc: &Document) -> bool {
        let mut left = vec![vec![n]];
        let taken = take_tile_words(&mut left, doc, false);
        assert_eq!(taken.len() + left.len(), 1);
        !taken.is_empty()
    }

    fn spelled(objects: &[Vec<Arc<Node>>]) -> Vec<Vec<String>> {
        let text = |n: &Arc<Node>| if let NodeKind::Text(t) = &n.kind { t.plain_text() } else { String::new() };
        objects.iter().map(|o| o.iter().map(text).collect()).collect()
    }

    /// Text of the page is a tile's when the tile's type has each of its words whole, in any letter case
    /// and any script, private-use characters included.
    #[test]
    fn page_text_with_every_word_in_a_tile_is_the_tiles() {
        let doc = tiled(vec![typed("Größe Österreich 東京 letters \u{E001}", 10.0, 40.0)], &|_| {});
        for (spelled, found) in [
            ("Größe", true),
            ("GRÖßE letters", true),
            ("東京 Größe", true),
            ("Größe \u{E001}", true),
            ("Größe \u{E002}", false),
            ("\u{E002}", false),
            ("Gr", false),
            ("Größen", false),
            ("Grüße", false),
            ("東", false),
            ("letters more", false),
            ("letters!", false),
            ("  ", false),
        ] {
            assert_eq!(taken(typed(spelled, 10.0, 100.0), &doc), found, "{spelled:?}");
        }
    }

    /// The rest of a text object that also has other type stays, a symbol font's characters included.
    #[test]
    fn other_type_beside_a_tiles_words_stays() {
        for other in ["Other", "\u{E001}"] {
            let mut left = vec![vec![typed("Words", 10.0, 100.0), typed(other, 60.0, 100.0)]];
            let taken = take_tile_words(&mut left, &plain(), false);
            assert_eq!((spelled(&taken), spelled(&left)), (vec![vec!["Words".to_string()]], vec![vec![other.to_string()]]));
        }
    }

    /// Text of the page is a tile's only where a repeat of the tile's type is, about as large.
    #[test]
    fn page_text_away_from_the_tiles_repeats_is_not_the_tiles() {
        for (what, text, found) in [
            ("on the repeat", typed("Words", 10.0, 100.0), true),
            ("beside the repeat", typed("Words", 100.0, 100.0), false),
            ("on a repeat past the box", typed("Words", 10.0, 160.0), false),
            ("over the repeat, larger", sized("Words", 20.0, 10.0, 104.0), false),
        ] {
            assert_eq!(taken(text, &plain()), found, "{what}");
        }
        let moved = |n: &mut Node| {
            let placed = Paint::Pattern { pattern: "Words".into(), xf: Affine::translate((90.0, 0.0)) };
            n.appearance = Appearance::basic(placed, Paint::None, 0.0).into();
        };
        let doc = tiled(vec![typed("Words", 10.0, 40.0)], &moved);
        assert_eq!([10.0, 100.0].map(|x| taken(typed("Words", x, 100.0), &doc)), [false, true], "the pattern moved by 90");
    }

    /// A pattern counts only where it paints an object that shows, in the box of that object and of the
    /// clip around it.
    #[test]
    fn page_text_is_a_tiles_only_where_the_pattern_shows() {
        type Change = fn(&mut Node);
        fn hide_fill(n: &mut Node) {
            if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
                f.visible = false;
            }
        }
        let changes: [(&str, Change, bool); 6] = [
            ("as it is", |_| {}, true),
            ("hidden", |n| n.visible = false, false),
            ("fully transparent", |n| n.opacity = 0.0, false),
            ("its fill hidden", hide_fill, false),
            ("elsewhere", |n| n.transform(Affine::translate((0.0, 60.0)), false), false),
            ("a stroke without weight", |n| n.appearance = Appearance::basic(Paint::None, pattern_paint("Words"), 0.0).into(), false),
        ];
        let text = || vec![typed("Words", 10.0, 40.0)];
        for (what, change, found) in changes {
            assert_eq!(taken(typed("Words", 10.0, 100.0), &tiled(text(), &change)), found, "{what}");
        }
        for disabled in [false, true] {
            let mask = |n: &mut Node| {
                let art = rectangle(0.0, 0.0, 9.0, 9.0);
                n.extras_mut().mask = Some(Box::new(OpacityMask { disabled, ..OpacityMask::new(art, true) }));
            };
            assert_eq!(taken(typed("Words", 10.0, 100.0), &tiled(text(), &mask)), disabled, "a mask that is disabled: {disabled}");
        }
        for (right, found) in [(60.0, true), (8.0, false)] {
            let mut doc = plain();
            let painted = members(&mut doc).remove(0);
            members(&mut doc).push(clipped(painted, 5.0, 85.0, right, 105.0));
            assert_eq!(taken(typed("Words", 10.0, 100.0), &doc), found, "clipped at {right}");
        }
    }

    /// Type that a clip in the tile's art hides isn't drawn.
    #[test]
    fn type_clipped_away_in_the_tile_is_not_drawn() {
        for (right, found) in [(60.0, true), (8.0, false)] {
            let doc = tiled(vec![clipped(typed("Words", 10.0, 40.0), 0.0, 0.0, right, 60.0)], &|_| {});
            assert_eq!(taken(typed("Words", 10.0, 100.0), &doc), found, "clipped at {right}");
        }
    }

    /// A compound shape is painted with its own fills: a pattern that a member has draws nothing.
    #[test]
    fn a_pattern_on_a_member_of_a_compound_shape_draws_nothing() {
        for (compound, found) in [(false, true), (true, false)] {
            let mut doc = plain();
            let painted = members(&mut doc).remove(0);
            let mut group = Node::new(NodeId(903), NodeKind::Group { children: vec![painted], clip: false });
            group.extras_mut().compound_shape = compound;
            members(&mut doc).push(Arc::new(group));
            assert_eq!(taken(typed("Words", 10.0, 100.0), &doc), found, "a compound shape: {compound}");
        }
    }

    /// The pattern can be in the art of a symbol that an instance on the layers places, also through
    /// another symbol, and moves with the instance. A symbol that places itself ends the search.
    #[test]
    fn page_text_is_a_tiles_in_the_art_of_a_placed_symbol() {
        let place = |symbol: &str, y: f64| {
            let xf = Affine::translate((0.0, y));
            Arc::new(Node::new(NodeId(904), NodeKind::SymbolInstance { symbol: symbol.into(), xf }))
        };
        for (placed, y, at, found) in [
            ("Badge", 0.0, 100.0, true),
            ("Holder", 0.0, 100.0, true),
            ("Badge", 25.0, 125.0, true),
            ("Badge", 25.0, 100.0, false),
            ("Loop", 0.0, 100.0, false),
            ("Missing", 0.0, 100.0, false),
        ] {
            let mut doc = plain();
            let badge = std::mem::replace(members(&mut doc), vec![place(placed, y)]).remove(0);
            // Art far from the painted box, which the instance's box takes in.
            let far = Arc::new(rectangle(0.0, 0.0, 200.0, 200.0));
            let badge = Arc::new(Node::new(NodeId(905), NodeKind::Group { children: vec![far, badge], clip: false }));
            for (name, art) in [("Badge", badge), ("Holder", place("Badge", 0.0)), ("Loop", place("Loop", 0.0))] {
                doc.symbols.push(Symbol { name: name.into(), art, dynamic: false });
            }
            assert_eq!(taken(typed("Words", 10.0, at), &doc), found, "{placed} moved by {y}, text at {at}");
        }
    }

    /// No text is taken to be a tile's once the comparisons run out, and text found before stays taken.
    #[test]
    fn the_search_for_a_tiles_words_is_bounded() {
        let mut doc = plain();
        let far = Arc::new({
            let mut n = Node::clone(&members(&mut doc)[0]);
            n.transform(Affine::translate((0.0, 90.0)), false);
            n
        });
        let painted = members(&mut doc).remove(0);
        members(&mut doc).extend(std::iter::repeat_n(far, 5000).chain([painted]));
        let one = vec![typed("Words", 10.0, 100.0)];
        for (work, found) in [(0, 0), (5000, 0), (6000, 1), (MAX_PAIRS, 2)] {
            let mut left = vec![one.clone(), one.clone()];
            assert_eq!(take_within(&mut left, &doc, false, work).len(), found, "{work} comparisons");
            assert_eq!(left.len(), 2 - found, "{work} comparisons");
        }
    }
}
