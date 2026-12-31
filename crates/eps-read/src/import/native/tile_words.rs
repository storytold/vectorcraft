//! The page's type that painted patterns draw from their tiles. A page has the repeats of a pattern as
//! text objects of its own, and the layers have the type once, in the tile.

use std::collections::{HashMap, HashSet};

use craft_geom::Vec2;
use vectorcraft_color::Paint;
use vectorcraft_doc::pattern::art_size;
use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Effect, PatternDef, SymbolBoxes};
use vectorcraft_effects::moves_patterns;

use super::build::{MAX_PLACED_DEPTH, effects_move, moved_by_effects};
use super::compare::{non_printing_in, on_page};
use super::slots::{MAX_PAIRS, OUTLINE_REACH};
use super::{Affine, Arc, Document, Node, NodeId, NodeKind, Rect};

/// How much [`TilePlaces`] looks at: the objects passed with their paints, effects and runs of type
/// ([`cost_of`]), those in symbols once for each instance, and the size of the clipping paths and of
/// the objects that a pattern paints.
const MAX_TILE_SEARCH: usize = 4_000_000;

/// The bytes of a name or a word that count as much as an object in a limit.
const BYTES_AS_ONE: usize = 64;

/// The most that text of the page is higher or wider than the type of a tile that draws it, as a
/// multiple: their fonts can differ.
const MAX_LARGER: f64 = 1.5;

/// The sine of the most that the lines of two repeats on one line can turn from each other.
const MAX_TURN: f64 = 0.03;

/// The most positions of a tile looked at for a text of the page.
const MAX_REPEATS: f64 = 10_000.0;

/// How far (points) type can reach past the area it shows in and still count as whole.
const EDGE: f64 = 1.0;

/// Type that shows in a tile: its words ([`drawn_words`]) and its box in the tile's art.
struct TileText {
    words: HashSet<String>,
    bounds: Rect,
    /// The box that the clips around it have in common in the tile's art.
    clip: Option<Rect>,
    /// The tile's art turned so that the lines of the type run across → the tile's art.
    level: Affine,
    /// Its box in the turned art.
    level_box: Rect,
}

impl TileText {
    /// The way the lines of this type run on the page where `at` places the pattern.
    fn along(&self, at: Affine) -> Vec2 {
        let [x, y, ..] = (at * self.level).as_coeffs();
        Vec2::new(x, y)
    }
}

/// The turn after which lines that run along `along` run across.
fn leveling(along: Vec2) -> Affine {
    craft_geom::rotate_deg(-along.y.atan2(along.x).to_degrees())
}

/// The box of `n`, whose own box is `b`, once `turn` turns it.
fn turned_box(n: &Node, b: Rect, turn: Affine) -> Option<Rect> {
    let [cos, sin, ..] = turn.as_coeffs();
    if cos.abs().min(sin.abs()) < 1e-6 {
        return Some(turn.transform_rect_bbox(b));
    }
    let mut turned = n.clone();
    turned.transform(turn, false);
    turned.visual_bounds()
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

/// A tile and a place it paints, with the part of the page text's box that the page shows there.
type OnPage<'t> = (&'t Tile<'t>, &'t Place<'t>, Rect);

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
    /// `non_printing`, found by looking at `left` at most; `None` when no tile has type that shows.
    fn of(doc: &'a Document, non_printing: bool, left: usize) -> Option<Self> {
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
        let mut found = Self { tiles, symbols, boxes: doc.symbol_boxes(), places: vec![], left };
        for l in &doc.layers {
            found.look(l, Affine::IDENTITY, (non_printing, None), 0);
        }
        Some(found)
    }

    /// Adds the places of `n`, `depth` deep in the document, and of the objects in it. `at` places the
    /// art `n` is in, `non_printing` follows [`on_page`], and `clip` is the box that the clips around `n`
    /// have in common in the document. The art of a symbol that `n` gives other paints isn't looked at, nor
    /// are an object whose effects move patterns and the objects in it.
    fn look(&mut self, n: &'a Node, at: Affine, (non_printing, clip): (bool, Option<Rect>), depth: usize) {
        if depth > MAX_PLACED_DEPTH || self.left == 0 || !spend(&mut self.left, cost_of(n)) || !on_page(n, non_printing) || !draws(n) {
            return;
        }
        if moves_patterns(&n.appearance.effects) {
            return;
        }
        let cut = |b: Rect| {
            let b = at.transform_rect_bbox(b);
            clip.map_or(b, |clip| clip.intersect(b))
        };
        let painting = self.painting(n);
        if !painting.is_empty() {
            if !spend(&mut self.left, painting.len().saturating_add(art_size(n))) {
                return;
            }
            if let Some(bounds) = n.visual_bounds_with(&self.boxes).map(cut).filter(|b| !b.is_zero_area()) {
                self.places.extend(painting.into_iter().map(|(pattern, xf)| Place { bounds, pattern, at: at * xf }));
            }
        }
        let inside = match n.clipping_path() {
            Some(path) => {
                if !spend(&mut self.left, art_size(path)) {
                    return;
                }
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
                if let Some(path) = t.type_path_appearance() {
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

    /// Does a pattern draw the page text `n` with the words `words` and the box `b` on the object it paints,
    /// as one repeat of type in its tile ([`drawn_alone`]) or as several on a line ([`drawn_together`])? The
    /// page shows the part `seen` of `b`. `false` once `work`, the comparisons left, runs out.
    fn draws(&self, (n, words): (&Node, &[String]), (b, seen): (Rect, Rect), work: &mut usize) -> bool {
        let compared = words.iter().map(|w| bytes_cost(w)).fold(0, usize::saturating_add);
        for place in &self.places {
            if !spend(work, 1) {
                return false;
            }
            if place.bounds.intersect(b).is_zero_area() {
                continue;
            }
            let Some(tile) = self.tiles.get(place.pattern) else { continue };
            if !spend(work, compared.saturating_mul(tile.texts.len())) {
                return false;
            }
            let texts: Vec<&TileText> = tile.texts.iter().filter(|t| words.iter().any(|w| t.words.contains(w))).collect();
            if words.iter().any(|w| !texts.iter().any(|t| t.words.contains(w))) {
                continue;
            }
            let on = (tile, place, seen);
            if drawn_alone(on, &texts, (words, b), work) || drawn_together(on, &texts, (n, words, b), work) {
                return true;
            }
        }
        false
    }
}

/// Is a repeat of one of `texts` that has every one of `words` where the page has them, in the box `b`,
/// about as large, and with all that the page shows of them ([`each_repeat`])?
fn drawn_alone(on: OnPage<'_>, texts: &[&TileText], (words, b): (&[String], Rect), work: &mut usize) -> bool {
    let whole: Vec<&TileText> = texts.iter().copied().filter(|t| words.iter().all(|w| t.words.contains(w))).collect();
    let middle = Rect::from_center_size(b.center(), (0.0, 0.0)).inflate(OUTLINE_REACH, OUTLINE_REACH);
    let mut found = false;
    each_repeat(on, &whole, middle, work, |_, drawn, _, complete| found |= complete && about_there(b, drawn));
    found
}

/// Do two or more repeats of `texts` whose middles are on the page text `n` have every one of `words`
/// between them, and take up about as much as `n`, which is one line of them? `b` is the box of `n`. The
/// page can have the repeats on a line as one text. Each has all that the page shows of it
/// ([`each_repeat`]). The line can run as any of `texts` does.
fn drawn_together(on: OnPage<'_>, texts: &[&TileText], page: (&Node, &[String], Rect), work: &mut usize) -> bool {
    // The angles of the lines looked at, in whole degrees: less apart than MAX_TURN allows.
    let mut tried = HashSet::new();
    texts.iter().any(|t| {
        let along = t.along(on.1.at);
        let degrees = along.y.atan2(along.x).to_degrees().rem_euclid(180.0).round() as i64;
        tried.insert(degrees % 180) && joined_along(along, on, texts, page, work)
    })
}

/// [`drawn_together`] for repeats on a line that runs along `along`, which is measured with the page turned
/// so that it runs across.
fn joined_along(along: Vec2, on: OnPage<'_>, texts: &[&TileText], (n, words, b): (&Node, &[String], Rect), work: &mut usize) -> bool {
    let at = on.1.at;
    // Type that runs that way makes the line, and is as thick as one repeat of it.
    let parallel = |t: &TileText| {
        let own = t.along(at);
        own.cross(along).abs() <= MAX_TURN * own.hypot() * along.hypot()
    };
    let turn = leveling(along);
    if !spend(work, cost_of(n).saturating_add(type_length(n))) {
        return false;
    }
    let Some(line) = turned_box(n, b, turn) else { return false };
    let (mut joined, mut all, mut thickest) = (0_usize, None::<Rect>, 0.0_f64);
    let mut used: Vec<Option<bool>> = texts.iter().map(|t| parallel(t).then_some(false)).collect();
    let mut cut = false;
    each_repeat(on, texts, b, work, |i, _, at, complete| {
        let (Some(text), Some(Some(used))) = (texts.get(i), used.get_mut(i)) else { return };
        let drawn = (turn * at * text.level).transform_rect_bbox(text.level_box);
        if line.contains(drawn.center()) {
            *used = true;
            cut |= !complete;
            joined += 1;
            all = Some(all.map_or(drawn, |all| all.union(drawn)));
            thickest = thickest.max(drawn.height());
        }
    });
    joined > 1
        && !cut
        && line.height() <= thickest * MAX_LARGER
        && all.is_some_and(|all| about_there(line, all))
        && words.iter().all(|w| texts.iter().zip(&used).any(|(t, used)| *used == Some(true) && t.words.contains(w)))
}

/// Is the middle of the page text's box `b` in `drawn`, and is `b` not much larger ([`MAX_LARGER`])?
fn about_there(b: Rect, drawn: Rect) -> bool {
    drawn.inflate(OUTLINE_REACH, OUTLINE_REACH).contains(b.center())
        && b.width() <= drawn.width() * MAX_LARGER
        && b.height() <= drawn.height() * MAX_LARGER
}

/// Calls `f` with the index and the box of each repeat of `texts`, type in the tile, whose tile can reach
/// `region`, with where the tile's art is placed for it, and with whether all that the page shows of it is
/// drawn: the repeat is whole in the area that the object at the place and the clips in the tile leave, or
/// `seen`, the part of the page's text that shows, is in that area. A repeat that neither the page nor the
/// object shows is passed over. Calls `f` for none when `work` runs out or [`Tile::search_cost`] gives nothing.
fn each_repeat((tile, place, seen): OnPage<'_>, texts: &[&TileText], region: Rect, work: &mut usize, mut f: impl FnMut(usize, Rect, Affine, bool)) {
    if texts.is_empty() {
        return;
    }
    let Some(cost) = tile.search_cost(place.at, region) else { return };
    if !spend(work, cost) {
        return;
    }
    let repeats = tile.def.offsets_placed(place.at, region);
    if !spend(work, repeats.len().saturating_mul(texts.len())) {
        return;
    }
    for o in repeats {
        let at = place.at * tile.def.instance_xf(o);
        for (i, text) in texts.iter().enumerate() {
            let drawn = at.transform_rect_bbox(text.bounds);
            let area = text.clip.map_or(place.bounds, |clip| place.bounds.intersect(at.transform_rect_bbox(clip)));
            let around = area.inflate(EDGE, EDGE);
            let complete = seen.is_zero_area() || around.contains_rect(seen) || around.contains_rect(drawn);
            if !complete || !drawn.intersect(area).is_zero_area() {
                f(i, drawn, at, complete);
            }
        }
    }
}

/// Takes `cost` off `left`. `false`, with nothing left, when it is more than that.
fn spend(left: &mut usize, cost: usize) -> bool {
    let rest = left.checked_sub(cost);
    *left = rest.unwrap_or(0);
    rest.is_some()
}

/// What reading the name or the word `text` counts in a limit.
fn bytes_cost(text: &str) -> usize {
    1 + text.len() / BYTES_AS_ONE
}

/// What looking at `n` counts in [`MAX_TILE_SEARCH`], without the objects in it: the object, its fills,
/// strokes, effects and runs of type, and the names of its patterns and its symbol.
fn cost_of(n: &Node) -> usize {
    let paint = |p: &Paint| if let Paint::Pattern { pattern, .. } = p { bytes_cost(pattern) } else { 1 };
    let look = |a: &Appearance| {
        let rows = a.items.iter().map(|i| paint(i.paint()).saturating_add(i.effects().len()));
        rows.fold(a.effects.len(), usize::saturating_add)
    };
    let own = match &n.kind {
        NodeKind::Text(t) => {
            let runs = t.runs.iter().map(|r| paint(&r.style.fill).saturating_add(paint(&r.style.stroke)));
            runs.fold(t.type_path_paint.as_deref().map_or(0, look), usize::saturating_add)
        }
        NodeKind::SymbolInstance { symbol, .. } => bytes_cost(symbol),
        _ => 0,
    };
    look(&n.appearance).saturating_add(own).saturating_add(1)
}

/// The bytes of the characters of `n`, which laying it out again reads.
fn type_length(n: &Node) -> usize {
    if let NodeKind::Text(t) = &n.kind { t.runs.iter().map(|r| r.text.len()).sum() } else { 0 }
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

/// The paints of the fills and strokes of `a` that draw, without those whose effects, or those of `a`, move
/// what they draw or their patterns.
fn drawn_paints(a: &Appearance) -> impl Iterator<Item = &Paint> {
    let weightless = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0);
    let moves = |effects: &[Effect]| effects_move(effects) || moves_patterns(effects);
    let rows: &[AppearanceItem] = if moves(&a.effects) { &[] } else { &a.items };
    rows.iter().filter(move |i| i.visible() && i.opacity() > 0.0 && !weightless(i) && !moves(i.effects())).map(AppearanceItem::paint)
}

/// Adds the type that shows in `n`, an object `depth` deep in a tile's art, to `out`. `clip` is the box
/// that the clips around `n` have in common.
fn shown_texts(n: &Node, clip: Option<Rect>, depth: usize, out: &mut Vec<TileText>) {
    if depth > MAX_PLACED_DEPTH || !draws(n) {
        return;
    }
    if let NodeKind::Text(t) = &n.kind
        && let Some(bounds) = n.visual_bounds()
        && clip.is_none_or(|clip| !clip.intersect(bounds).is_zero_area())
    {
        let words: HashSet<String> = drawn_words(n).into_iter().collect();
        let [a, b, c, d, ..] = t.xf.as_coeffs();
        let turn = leveling(if t.vertical { Vec2::new(c, d) } else { Vec2::new(a, b) });
        if !words.is_empty()
            && let Some(level_box) = turned_box(n, bounds, turn)
        {
            out.push(TileText { words, bounds, clip, level: turn.inverse(), level_box });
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

/// Does `c` stand between words?
fn separates(c: char) -> bool {
    c.is_whitespace() || c.is_control()
}

/// The words that `n` draws, when it is text, in lower case and with every character they have, those with
/// no meaning of their own (a symbol font's) included. A fill or stroke of the object draws all of its type.
/// Without one, a run without paint draws nothing and ends a word.
fn drawn_words(n: &Node) -> Vec<String> {
    let NodeKind::Text(t) = &n.kind else { return vec![] };
    let all = drawn_paints(&n.appearance).any(|p| !p.is_none());
    let draws = |style: &CharStyle| all || !style.fill.is_none() || style.has_stroke();
    let text: String = t.runs.iter().map(|r| if draws(&r.style) { r.text.as_str() } else { " " }).collect();
    text.to_lowercase().split(separates).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// Is `n` text with a word in it, drawn or not?
fn has_words(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| !r.text.chars().all(separates)))
}

/// The part that shows of each text on `page` in clips, by the text's id and measured from the top left
/// corner of its box: what the boxes of the clips have in common with it.
fn clipped_texts(page: &Document) -> HashMap<NodeId, Rect> {
    let mut found = HashMap::new();
    let mut left: Vec<(&Node, Option<Rect>)> = page.layers.iter().map(|l| (&**l, None)).collect();
    while let Some((n, clip)) = left.pop() {
        if let Some(clip) = clip
            && matches!(n.kind, NodeKind::Text(_))
            && let Some(b) = n.visual_bounds()
        {
            found.insert(n.id, clip.intersect(b) - b.origin().to_vec2());
        }
        let own = n.clipping_path().and_then(|path| path.geometric_bounds());
        let inside = own.map(|own| clip.map_or(own, |clip| clip.intersect(own))).or(clip);
        left.extend(n.children().into_iter().flatten().map(|c| (&**c, inside)));
    }
    found
}

/// Takes the page's type that patterns' tiles draw on `doc`'s layers out of `objects`, the text objects of
/// `page` moved there: text where an object that shows is painted with a repeat of type that has
/// every word of the text, or with several on a line that have them together. Text that the page shows
/// more of than the object does isn't taken: without `page`, each text counts as one that shows whole. The
/// rest of a text object that also has other type stays. `non_printing` follows [`on_page`]. Patterns in the
/// art of brushes and in the tiles of other patterns aren't looked for. Nothing more is taken past
/// [`MAX_PAIRS`] comparisons.
pub(super) fn take_tile_words(
    objects: &mut Vec<Vec<Arc<Node>>>,
    doc: &Document,
    (page, non_printing): (Option<&Document>, bool),
) -> Vec<Vec<Arc<Node>>> {
    take_within(objects, doc, (page, non_printing), (MAX_TILE_SEARCH, MAX_PAIRS))
}

/// [`take_tile_words`] that looks at `search` of the layers and does `work` comparisons at most.
fn take_within(
    objects: &mut Vec<Vec<Arc<Node>>>,
    doc: &Document,
    (page, non_printing): (Option<&Document>, bool),
    (search, mut work): (usize, usize),
) -> Vec<Vec<Arc<Node>>> {
    if objects.is_empty() {
        return vec![];
    }
    let Some(tiles) = TilePlaces::of(doc, non_printing, search).filter(|t| !t.places.is_empty()) else { return vec![] };
    let clipped = page.map(clipped_texts).unwrap_or_default();
    let mut taken = vec![];
    for object in std::mem::take(objects) {
        let (mut drawn, mut rest, mut type_left) = (vec![], vec![], false);
        for n in object {
            let words = drawn_words(&n);
            let seen = |b: Rect| clipped.get(&n.id).map_or(b, |part| *part + b.origin().to_vec2());
            if !words.is_empty() && n.visual_bounds().is_some_and(|b| tiles.draws((&n, &words), (b, seen(b)), &mut work)) {
                drawn.push(n);
            } else {
                type_left |= has_words(&n);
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
    use super::*;

    use vectorcraft_color::Color;
    use vectorcraft_doc::pattern::pattern_paint;
    use vectorcraft_doc::{OpacityMask, Symbol, SymbolOverride, TextKind, TextObject, TextRun};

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
        taken_from(None, n, doc)
    }

    /// [`taken`] for the text `n` of `page`, which is where the layers have it.
    fn taken_from(page: Option<&Document>, n: Arc<Node>, doc: &Document) -> bool {
        let mut left = vec![vec![n]];
        let taken = take_tile_words(&mut left, doc, (page, false));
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
            let taken = take_tile_words(&mut left, &plain(), (None, false));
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
        fn warp(n: &mut Node, visible: bool) {
            n.appearance.effects.push(Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 40.0}), visible });
        }
        fn make_guide(n: &mut Node) {
            if let NodeKind::Path { guide, .. } = &mut n.kind {
                *guide = true;
            }
        }
        let changes: [(&str, Change, bool); _] = [
            ("as it is", |_| {}, true),
            ("a guide", make_guide, false),
            ("warped", |n| warp(n, true), false),
            ("with a hidden warp", |n| warp(n, false), true),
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

    /// Template layers draw nothing on the page, and layers with Print off only on a page that holds them.
    #[test]
    fn page_text_is_a_tiles_only_on_layers_that_the_page_has() {
        for (is_template, prints, non_printing, found) in
            [(false, true, false, 1), (true, true, true, 0), (false, false, false, 0), (false, false, true, 1)]
        {
            let mut doc = plain();
            if let NodeKind::Layer { template, printable, .. } = &mut Arc::make_mut(&mut doc.layers[0]).kind {
                (*template, *printable) = (is_template, prints);
            }
            let mut left = vec![vec![typed("Words", 10.0, 100.0)]];
            let taken = take_tile_words(&mut left, &doc, (None, non_printing));
            assert_eq!(taken.len(), found, "template: {is_template}, prints: {prints}, page with such layers: {non_printing}");
        }
    }

    /// The patterns of type are placed from the type's own origin, and those of its type path from the
    /// document's. Point type has no type path to paint.
    #[test]
    fn page_text_is_a_tiles_on_type_and_type_paths() {
        type Change = fn(&mut TextObject);
        fn style(t: &mut TextObject) -> &mut CharStyle {
            &mut t.runs[0].style
        }
        fn frame(t: &mut TextObject) {
            t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, -40.0, 150.0, 0.0)) };
        }
        fn paint_path(t: &mut TextObject) {
            t.type_path_paint = Some(Box::new(Appearance::basic(pattern_paint("Words"), Paint::None, 0.0)));
        }
        let changes: [(&str, Change, [bool; 2]); _] = [
            ("nothing", frame, [false, false]),
            (
                "the characters' fill",
                |t| {
                    frame(t);
                    style(t).fill = pattern_paint("Words");
                },
                [false, true],
            ),
            (
                "the characters' stroke",
                |t| {
                    frame(t);
                    (style(t).stroke, style(t).stroke_width) = (pattern_paint("Words"), 1.0);
                },
                [false, true],
            ),
            (
                "the type path",
                |t| {
                    frame(t);
                    paint_path(t);
                },
                [true, false],
            ),
            ("the type path of point type", paint_path, [false, false]),
        ];
        for (what, change, found) in changes {
            let mut doc = plain();
            // The type's origin is at (5, 105): the tile's words are at (15, 85) from there.
            let mut text = TextObject::point(craft_geom::Point::new(5.0, 105.0), "WWWW", CharStyle { size: 40.0, ..Default::default() });
            change(&mut text);
            *members(&mut doc) = vec![Arc::new(Node::new(NodeId(906), NodeKind::Text(Box::new(text))))];
            assert_eq!([(10.0, 100.0), (15.0, 85.0)].map(|(x, y)| taken(typed("Words", x, y), &doc)), found, "{what}");
        }
    }

    /// A tile that repeats along a line can be several texts of the page, or one with the words of some
    /// of the repeats, or of several texts of the tile.
    #[test]
    fn repeats_on_a_line_are_the_tiles_apart_and_as_one_text() {
        let width = |spelled: &str| typed(spelled, 0.0, 0.0).visual_bounds().unwrap().width();
        // As far from each other as the words of one text.
        let step = width("Words Words") - width("Words");
        let repeated = |art: Vec<Arc<Node>>, across: f64| {
            let mut doc = tiled(art, &|_| {});
            doc.patterns[0].tile = Rect::new(0.0, 0.0, across, 12.0);
            doc
        };
        let one = repeated(vec![typed("Words", 10.0, 40.0)], step);
        let two = repeated(vec![typed("Words", 10.0, 40.0), typed("Other", 10.0 + step, 40.0)], step * 2.0);
        let long = repeated(vec![typed("Words of the tile", 10.0, 40.0)], width("Words of the tile "));
        let mut slanted = Node::clone(&typed("Words", 0.0, 0.0));
        slanted.transform(Affine::translate((10.0, 40.0)) * craft_geom::rotate_deg(-30.0), false);
        let beside = repeated(vec![Arc::new(slanted), typed("Words", 10.0, 40.0)], step);
        for (what, text, doc, found) in [
            ("the second repeat", typed("Words", 10.0 + step, 100.0), &one, true),
            ("two repeats", typed("Words Words", 10.0, 100.0), &one, true),
            ("three repeats", typed("Words Words Words", 10.0, 100.0), &one, true),
            ("another word after a repeat", typed("Words Other", 10.0, 100.0), &one, false),
            ("repeats past the box", typed("Words Words", 10.0, 160.0), &one, false),
            ("over the repeats of several lines, larger", sized("Words", 24.0, 10.0, 104.0), &one, false),
            ("over several lines of long type, larger", sized("Words", 24.0, 10.0, 104.0), &long, false),
            ("two texts of the tile", typed("Words Other", 10.0, 100.0), &two, true),
            ("two repeats of type after slanted type in the tile", typed("Words Words", 10.0, 100.0), &beside, true),
        ] {
            assert_eq!(taken(text, doc), found, "{what}");
        }
        // The box, its pattern and the text of the page turned together: the line runs down, up or at an angle.
        for degrees in [90.0, -90.0, 180.0, 45.0, -30.0, 160.0] {
            let turn = craft_geom::rotate_deg(degrees);
            let mut turned = one.clone();
            let mut painted = Node::clone(&members(&mut turned)[0]);
            painted.transform(turn, false);
            let placed = Paint::Pattern { pattern: "Words".into(), xf: turn };
            painted.appearance = Appearance::basic(placed, Paint::None, 0.0).into();
            *members(&mut turned) = vec![Arc::new(painted)];
            for (what, text, found) in [
                ("three repeats", typed("Words Words Words", 10.0, 100.0), true),
                ("another word after a repeat", typed("Words Other", 10.0, 100.0), false),
                ("over several lines, larger", sized("Words Words", 24.0, 10.0, 104.0), false),
            ] {
                let mut text = Node::clone(&text);
                text.transform(turn, false);
                assert_eq!(taken(Arc::new(text), &turned), found, "{what}, turned by {degrees}");
            }
        }
    }

    /// Repeats of type that runs up in its tile are joined along the line that the page draws, and a text
    /// that runs across them is not theirs.
    #[test]
    fn repeats_of_turned_type_are_joined_along_its_line() {
        let turn = craft_geom::rotate_deg(-60.0);
        let turned = |spelled: &str, size: f64| {
            let mut n = Node::clone(&sized(spelled, size, 0.0, 0.0));
            n.transform(Affine::translate((40.0, 40.0)) * turn, false);
            Arc::new(n)
        };
        let width = |spelled: &str| typed(spelled, 0.0, 0.0).visual_bounds().unwrap().width();
        let step = width("Words Words") - width("Words");
        // Two texts of the tile, one after the other on a line.
        let mut second = Node::clone(&turned("Other", 8.0));
        let along = turn * craft_geom::Point::new(step, 0.0);
        second.transform(Affine::translate(along.to_vec2()), false);
        let doc = tiled(vec![turned("Words", 8.0), Arc::new(second)], &|n| {
            *n = {
                let mut whole = rectangle(0.0, 0.0, 200.0, 200.0);
                whole.appearance = n.appearance.clone();
                whole
            }
        });
        // What is at (x, 40) in the tile is at (x, 40) on the page too, one tile up.
        assert!(taken(turned("Words Other", 8.0), &doc), "the two texts as one");
        assert!(!taken(turned("Words Other", 24.0), &doc), "as large as several lines");
        let mut across = Node::clone(&turned("Words Other", 8.0));
        let middle = across.visual_bounds().unwrap().center();
        across.transform(Affine::translate(middle.to_vec2()) * craft_geom::rotate_deg(75.0) * Affine::translate(-middle.to_vec2()), false);
        assert!(!taken(Arc::new(across), &doc), "across their line");
    }

    /// Tiles so small that a great many of them reach the text aren't searched.
    #[test]
    fn a_tile_with_too_many_repeats_is_not_searched() {
        for (side, found) in [(60.0, true), (0.1, false)] {
            let mut doc = plain();
            doc.patterns[0].tile = Rect::new(0.0, 0.0, side, side);
            assert_eq!(taken(typed("Words", 10.0, 100.0), &doc), found, "a tile of {side} points");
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

    /// Text that the page shows whole isn't a tile's where the object, a clip around it or a clip in the tile
    /// cuts the repeat. Text that the page shows cut in the same place is, and one text of several repeats
    /// follows the same rule.
    #[test]
    fn page_text_that_shows_more_than_a_cut_repeat_is_not_the_tiles() {
        let bounds = |spelled: &str| typed(spelled, 10.0, 100.0).visual_bounds().unwrap();
        let (one, two) = (bounds("Words"), bounds("Words Words"));
        let in_object = |right: f64| {
            tiled(vec![typed("Words", 10.0, 40.0)], &move |n| {
                n.kind = rectangle(5.0, 85.0, right, 105.0).kind;
            })
        };
        let in_clip = |right: f64| {
            let mut doc = plain();
            let painted = members(&mut doc).remove(0);
            members(&mut doc).push(clipped(painted, 5.0, 85.0, right, 105.0));
            doc
        };
        let in_tile = |right: f64| tiled(vec![clipped(typed("Words", 10.0, 40.0), 0.0, 0.0, right, 60.0)], &|_| {});
        // The repeats are as far from each other as the words of one text.
        let repeated = |right: f64| {
            let mut doc = in_object(right);
            doc.patterns[0].tile = Rect::new(0.0, 0.0, two.width() - one.width(), 12.0);
            doc
        };
        let cut = |b: Rect| b.x1 - one.width() / 3.0;
        for (what, spelled, right, doc) in [
            ("the object", "Words", cut(one), in_object(cut(one))),
            ("a clip around it", "Words", cut(one), in_clip(cut(one))),
            ("a clip in the tile", "Words", cut(one), in_tile(cut(one))),
            ("the object, on the second repeat", "Words Words", cut(two), repeated(cut(two))),
        ] {
            let text = typed(spelled, 10.0, 100.0);
            for (shown, found) in [(right, true), (right + one.width(), false)] {
                let mut page = Document::new(200.0, 200.0);
                members(&mut page).push(clipped(text.clone(), 5.0, 85.0, shown, 105.0));
                assert_eq!(taken_from(Some(&page), text.clone(), &doc), found, "{what} cuts it at {right}, the page at {shown}");
            }
            assert!(!taken(text, &doc), "{what} cuts it at {right}, the page doesn't");
        }
    }

    /// The words that a run without a fill and stroke has aren't drawn, unless a fill of the text object
    /// paints them.
    #[test]
    fn words_without_paint_in_the_tile_are_not_drawn() {
        let label = |second: Paint, own: Paint, y: f64| {
            let style = |fill: Paint| CharStyle { size: 8.0, fill, ..Default::default() };
            let mut text = TextObject::point(craft_geom::Point::new(10.0, y), "", style(Paint::None));
            text.runs = vec![TextRun::new("Words ", style(Paint::solid(Color::BLACK))), TextRun::new("Other", style(second))];
            let mut n = Node::new(NodeId(900), NodeKind::Text(Box::new(text)));
            n.appearance = Appearance::basic(own, Paint::None, 0.0).into();
            Arc::new(n)
        };
        let black = || Paint::solid(Color::BLACK);
        for (what, second, own, both) in [
            ("both words painted", black(), Paint::None, true),
            ("the second without paint", Paint::None, Paint::None, false),
            ("a fill of the object", Paint::None, black(), true),
        ] {
            let doc = tiled(vec![label(second.clone(), own.clone(), 40.0)], &|_| {});
            assert_eq!(taken(typed("Words Other", 10.0, 100.0), &doc), both, "{what}");
            // The page has the same label, with the same word without paint.
            assert!(taken(label(second, own, 100.0), &doc), "{what}, on the page too");
        }
    }

    /// A Transform that moves only patterns, on the object, on a group around it or on its fill, draws the
    /// tile elsewhere, and so does one that moves a fill beside another that stays.
    #[test]
    fn page_text_is_not_a_tiles_where_a_transform_moves_the_pattern() {
        let transform = |params: serde_json::Value, visible: bool| Effect { id: "distort.transform".into(), params, visible };
        let patterns = || serde_json::json!({"moveH": 90.0, "objects": false, "patterns": true});
        for (what, effect, found) in [
            ("patterns", transform(patterns(), true), false),
            ("patterns, hidden", transform(patterns(), false), true),
            ("nothing", transform(serde_json::json!({"moveH": 90.0, "objects": false, "patterns": false}), true), true),
        ] {
            let on_object = tiled(vec![typed("Words", 10.0, 40.0)], &|n| n.appearance.effects.push(effect.clone()));
            assert_eq!(taken(typed("Words", 10.0, 100.0), &on_object), found, "{what}, on the object");
            let on_fill = tiled(vec![typed("Words", 10.0, 40.0)], &|n| n.appearance.items[0].effects_mut().push(effect.clone()));
            assert_eq!(taken(typed("Words", 10.0, 100.0), &on_fill), found, "{what}, on its fill");
            let mut around = plain();
            let mut group = Node::group(NodeId(903), std::mem::take(members(&mut around)));
            group.appearance.effects.push(effect);
            members(&mut around).push(Arc::new(group));
            assert_eq!(taken(typed("Words", 10.0, 100.0), &around), found, "{what}, on a group around it");
        }
        let beside = |n: &mut Node| {
            let plain = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).items;
            n.appearance.items.extend(plain);
            let away = serde_json::json!({"moveH": 90.0, "objects": true, "patterns": false});
            n.appearance.items[0].effects_mut().push(transform(away, true));
        };
        assert!(!taken(typed("Words", 10.0, 100.0), &tiled(vec![typed("Words", 10.0, 40.0)], &beside)), "a fill moved from the object");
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

    /// The art of a symbol instance that gives its symbol other colors isn't looked at.
    #[test]
    fn an_instance_that_changes_its_symbols_colors_is_not_looked_at() {
        type Change = fn(&mut Node);
        let changes: [(&str, Change, bool); _] = [
            ("as it is", |_| {}, true),
            (
                "a part in another color",
                |n| n.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(Paint::solid(Color::BLACK)), ..Default::default() }),
                false,
            ),
            ("a color of a repeater", |n| n.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK))), false),
        ];
        for (what, change, found) in changes {
            let mut doc = plain();
            let mut instance = Node::new(NodeId(904), NodeKind::SymbolInstance { symbol: "Badge".into(), xf: Affine::IDENTITY });
            change(&mut instance);
            let art = std::mem::replace(members(&mut doc), vec![Arc::new(instance)]).remove(0);
            doc.symbols.push(Symbol { name: "Badge".into(), art, dynamic: true });
            assert_eq!(taken(typed("Words", 10.0, 100.0), &doc), found, "{what}");
        }
    }

    /// The search of the layers counts what it reads of an object each time a symbol places it: the
    /// anchors of a clipping path, the runs of type, and fills with their effects. Past the limit it finds
    /// nothing more.
    #[test]
    fn the_search_of_the_layers_is_bounded() {
        const MANY: u32 = 1000;
        let group = |children: Vec<Arc<Node>>, clip: bool| Arc::new(Node::new(NodeId(907), NodeKind::Group { children, clip }));
        let place = |symbol: String| {
            let xf = Affine::IDENTITY;
            Arc::new(Node::new(NodeId(904), NodeKind::SymbolInstance { symbol, xf }))
        };
        let round = craft_geom::shapes::polygon(craft_geom::Point::new(50.0, 50.0), 40.0, MANY, 0.0);
        let mut clip = Node::path(NodeId(908), round, Appearance::default());
        clip.set_clipping_path(true);
        let mut runs = TextObject::point(craft_geom::Point::new(10.0, 20.0), "", CharStyle::default());
        runs.runs = (0..MANY).map(|_| TextRun::new("a", CharStyle::default())).collect();
        let mut fills = rectangle(0.0, 0.0, 9.0, 9.0);
        let hidden = Effect { id: "warp.arc".into(), params: serde_json::json!({"bend": 40.0}), visible: false };
        fills.appearance.effects = vec![hidden; MANY as usize];
        for (what, art) in [
            ("a clipping path", group(vec![Arc::new(clip)], true)),
            ("runs of type", Arc::new(Node::new(NodeId(909), NodeKind::Text(Box::new(runs))))),
            ("effects", Arc::new(fills)),
        ] {
            let mut doc = plain();
            // Each symbol places the one before it twice, so that the last one has 256 of the first.
            doc.symbols.push(Symbol { name: "0".into(), art, dynamic: false });
            for i in 1..=8 {
                let art = group(vec![place((i - 1).to_string()), place((i - 1).to_string())], false);
                doc.symbols.push(Symbol { name: i.to_string(), art, dynamic: false });
            }
            members(&mut doc).insert(0, place("8".to_string()));
            for (search, found) in [(100_000, 0), (MAX_TILE_SEARCH, 1)] {
                let mut left = vec![vec![typed("Words", 10.0, 100.0)]];
                assert_eq!(take_within(&mut left, &doc, (None, false), (search, MAX_PAIRS)).len(), found, "{what}, {search} at most");
            }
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
            assert_eq!(take_within(&mut left, &doc, (None, false), (MAX_TILE_SEARCH, work)).len(), found, "{work} comparisons");
            assert_eq!(left.len(), 2 - found, "{work} comparisons");
        }
    }
}
