//! Symbol instances that draw nothing, because the art of their symbol is hidden, missing, on
//! template layers or made only of such instances: [`EmptyInstances`] hides them, so that a
//! measurement of the art that shows leaves them out ([`super::without_hidden_members`]). An
//! instance of a symbol with such instances, template layers or guides in its art gets a symbol of
//! its own, where they are hidden. So does an instance whose overrides take a paint away, which can
//! draw less than its symbol does: the art of its own symbol has the overrides. The instances in a
//! blend, envelope or repeat keep their symbols, whose whole boxes place what it draws.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_color::Paint;

use super::{SymbolBoxes, without_hidden_members};
use crate::document_ext::{add_shown_symbol_names, symbol_names};
use crate::symbol_overrides::{PaintKey, paint_key};
use crate::{Document, Node, NodeKind, Symbol, SymbolOverride};

/// Finds the symbol instances in objects, and in the art of a document's symbols, that draw nothing.
pub struct EmptyInstances<'a> {
    boxes: SymbolBoxes<'a>,
    /// The objects to measure, which may not be in the document.
    objects: &'a [Node],
    /// Each symbol's art with the empty instances, the template layers and the guides in it hidden,
    /// by symbol name.
    arts: HashMap<String, Arc<Node>>,
    /// Whether the symbol draws something, by symbol name and the paints overridden in it.
    shows: HashMap<(String, PaintKey), bool>,
    /// The name of the symbol made for instances, by symbol name and the paints overridden in it
    /// (none when no override of theirs takes a paint away). Its art is in `arts`.
    own: HashMap<(String, PaintKey), String>,
    /// The number tried last for the name of such a symbol.
    named: usize,
    /// The names such a symbol can't have: those of the document's symbols, of the symbols that
    /// instances show, which may be missing, and of the symbols made so far. Read for the first
    /// symbol made.
    taken: Option<HashSet<String>>,
}

impl<'a> EmptyInstances<'a> {
    /// For `objects`, whose instances show the symbols of `doc`. No symbol made for an instance gets
    /// the name of a missing symbol that an instance in them shows.
    pub fn new(doc: &'a Document, objects: &'a [Node]) -> Self {
        let boxes = doc.symbol_boxes().quick().with_drawn_envelopes();
        Self { boxes, objects, arts: HashMap::new(), shows: HashMap::new(), own: HashMap::new(), named: 0, taken: None }
    }

    /// `n` hidden when it is an empty instance, a template layer, or a blend, envelope or repeat of
    /// those only; otherwise with the ones among its members hidden, at any depth of its groups. Members
    /// keep their places, which instance overrides name them by. An instance that draws less than the
    /// whole art of its symbol becomes one of the symbol made for it ([`Self::into_symbols`]). The
    /// sources of blends, envelopes and repeats stay as they are.
    pub fn hidden_in<'n>(&mut self, n: &'n Node) -> Cow<'n, Node> {
        if self.is_empty(n) { Cow::Owned(hidden(n)) } else { self.with_hidden_members(n).map_or(Cow::Borrowed(n), Cow::Owned) }
    }

    /// The geometric box of `n` with each symbol instance in it measured by the box of its symbol's
    /// art, as [`Node::geometric_bounds_with`] measures it in quick boxes ([`SymbolBoxes::quick`]):
    /// the art of a symbol is measured once for all calls, and again only where it decides how a
    /// repeat lays out its copies. A turned instance has the box around that turned box, which can be
    /// larger than the box of the turned art. The box of a symbol that draws something holds the
    /// guides and empty instances in its art too. An envelope of instances
    /// is measured where it draws their art, which can be past its surface, also inside `n` and in
    /// symbol art ([`SymbolBoxes::with_drawn_envelopes`]). The copies of a repeat are laid out where
    /// they are drawn, whatever was measured before, and those that turn or flip their source, or
    /// shrink a Grid in it toward its minimum pitch, are measured as they are placed, up to a limit
    /// past which their boxes can be larger. The art of an instance that shrinks a Grid toward that
    /// pitch is measured as it is placed too, up to the same limit. `None` for an empty instance, and
    /// for a blend, envelope or repeat of those only.
    pub fn drawn_box(&mut self, n: &Node) -> Option<Rect> {
        if self.is_empty(n) { None } else { self.boxes.with_all_copy_work(|| n.geometric_bounds_with(&self.boxes)) }
    }

    /// The symbols of the document as they are, and after them the symbols made for instances, with
    /// the empty instances, the template layers and the guides in their art hidden. The second list
    /// names each of those with the symbol it was made from, whose options it needs.
    pub fn into_symbols(mut self) -> (Vec<Symbol>, Vec<(String, String)>) {
        let mut symbols: Vec<Symbol> = self.boxes.document().symbols.clone();
        let mut made = vec![];
        for ((of, _), name) in self.own {
            let Some(art) = self.arts.remove(&name) else { continue };
            symbols.push(Symbol { name: name.clone(), art, dynamic: false });
            made.push((name, of));
        }
        (symbols, made)
    }

    /// Instance `inst` of the symbol named `name` as an instance of a symbol with [`Self::art`], made
    /// once for each symbol and [`PaintKey`]. When an override takes a paint away, the art has the
    /// overrides instead of the instance. All of the art stays in it, so the symbol's 9-slice guides
    /// cut the same box. `None` when neither changes the symbol's art, and when it can't be measured.
    fn with_own_symbol(&mut self, inst: &Node, name: &str) -> Option<Node> {
        let overrides = &inst.extras().symbol_overrides;
        let takes = takes_paint(overrides);
        let key = (name.to_string(), if takes { paint_key(overrides) } else { PaintKey::new() });
        let own = match self.own.get(&key) {
            Some(own) => own.clone(),
            None => {
                let art = self.art(name)?;
                if !takes && self.boxes.symbol_art(name).is_some_and(|whole| Arc::ptr_eq(whole, &art)) {
                    return None;
                }
                let mut art = Arc::unwrap_or_clone(art);
                if takes {
                    crate::symbol_overrides::apply(&mut art, overrides);
                }
                let taken = self.taken.get_or_insert_with(|| {
                    let mut names = symbol_names(self.boxes.document());
                    for n in self.objects {
                        add_shown_symbol_names(n, &mut names);
                    }
                    names
                });
                let own = loop {
                    self.named += 1;
                    let own = format!("{name} {}", self.named);
                    if taken.insert(own.clone()) {
                        break own;
                    }
                };
                self.arts.insert(own.clone(), Arc::new(art));
                self.own.insert(key, own.clone());
                own
            }
        };
        let mut n = inst.clone();
        if takes {
            n.extras_mut().symbol_overrides.clear();
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &mut n.kind {
            *symbol = own;
        }
        Some(n)
    }

    /// `n`, a group, layer or intertwine, with its empty members, template layers and guides hidden,
    /// and the instances in it, or `n` itself when it is one, given symbols of their own
    /// ([`Self::with_own_symbol`]). A clipping path, and the stored shape or source image of a live
    /// object, stay as they are. `None` when nothing changes.
    fn with_hidden_members(&mut self, n: &Node) -> Option<Node> {
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            return self.with_own_symbol(n, symbol);
        }
        if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Intertwine { .. }) {
            return None;
        }
        let children = n.children()?;
        let source = n.extras().shaper.is_some() || n.extras().trace.is_some();
        let kept = n.clipping_path_index().or(source.then_some(0));
        let mut changed: Option<Vec<Arc<Node>>> = None;
        for (i, c) in children.iter().enumerate().filter(|(i, c)| kept != Some(*i) && c.visible) {
            let new = if c.is_guide() || self.is_empty(c) { Some(hidden(c)) } else { self.with_hidden_members(c) };
            if let Some(new) = new
                && let Some(slot) = changed.get_or_insert_with(|| children.clone()).get_mut(i)
            {
                *slot = Arc::new(new);
            }
        }
        let changed = changed?;
        let mut out = n.clone();
        *out.children_mut()? = changed;
        Some(out)
    }

    /// Whether `n` is an instance that draws nothing, a template layer, which exports leave out, or a
    /// blend, envelope or repeat that has only those, or groups of them, to draw. Hidden sources of a
    /// blend are drawn in its steps, so they are not empty.
    fn is_empty(&mut self, n: &Node) -> bool {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => !self.instance_shows(n, symbol),
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } => self.all_empty(n.editing_children()),
            NodeKind::Repeat(r) => self.all_empty(r.repeated()),
            _ => n.is_template(),
        }
    }

    fn all_empty(&mut self, sources: &[Arc<Node>]) -> bool {
        !sources.is_empty()
            && sources.iter().all(|c| match c.kind {
                NodeKind::Group { .. } | NodeKind::Intertwine { .. } => self.all_empty(c.editing_children()),
                _ => self.is_empty(c),
            })
    }

    /// Whether instance `inst` of the symbol named `name` draws something, with its overrides. An
    /// instance of a symbol that holds itself or nests too deep to be measured counts as drawn.
    fn instance_shows(&mut self, inst: &Node, name: &str) -> bool {
        let overrides = &inst.extras().symbol_overrides;
        // Only an override that takes a paint away can hide art that shows without overrides.
        if !overrides.is_empty() && !takes_paint(overrides) && self.symbol_shows(name, &[]) {
            return true;
        }
        self.symbol_shows(name, overrides)
    }

    /// Whether the symbol named `name` draws something with `overrides`. Measured once for each symbol
    /// and [`PaintKey`].
    fn symbol_shows(&mut self, name: &str, overrides: &[SymbolOverride]) -> bool {
        let key = (name.to_string(), paint_key(overrides));
        if let Some(&shows) = self.shows.get(&key) {
            return shows;
        }
        let shows = match self.art(name) {
            Some(art) if key.1.is_empty() => self.art_shows(&art),
            Some(art) => {
                let mut own = Node::clone(&art);
                crate::symbol_overrides::apply(&mut own, overrides);
                self.art_shows(&own)
            }
            None => self.boxes.symbol(name).is_some(),
        };
        self.shows.insert(key, shows);
        shows
    }

    /// Whether symbol art `art`, whose empty instances are hidden, draws something. Its root is drawn
    /// whatever its own visibility.
    fn art_shows(&mut self, art: &Node) -> bool {
        !self.is_empty(art) && art.shows_drawn_art() && without_hidden_members(art, false).as_ref().unwrap_or(art).geometric_bounds().is_some()
    }

    /// The art of the symbol named `name` with the empty instances, the template layers and the guides
    /// in it hidden, or the symbol's own art when it has none. `None` when there is no such symbol, and when it holds itself or nests too deep.
    fn art(&mut self, name: &str) -> Option<Arc<Node>> {
        if let Some(art) = self.arts.get(name) {
            return Some(Arc::clone(art));
        }
        self.boxes.depth(name)?;
        let art = self.boxes.symbol_art(name)?;
        let art = self.with_hidden_members(art).map_or_else(|| Arc::clone(art), Arc::new);
        self.arts.insert(name.to_string(), Arc::clone(&art));
        Some(art)
    }
}

/// Whether an override of `overrides` takes a fill or stroke away.
fn takes_paint(overrides: &[SymbolOverride]) -> bool {
    overrides.iter().any(|o| [&o.fill, &o.stroke].into_iter().flatten().any(Paint::is_none))
}

fn hidden(n: &Node) -> Node {
    let mut n = n.clone();
    n.visible = false;
    n
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::Color;

    use super::*;
    use crate::Appearance;

    fn square(d: &mut Document, visible: bool) -> Arc<Node> {
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut n = Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        n.visible = visible;
        Arc::new(n)
    }

    fn instance(d: &mut Document, symbol: &str) -> Arc<Node> {
        Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }))
    }

    fn symbol(d: &mut Document, name: &str, art: Vec<Arc<Node>>, clip: bool) {
        let art = Arc::new(Node::new(d.alloc_id(), NodeKind::Group { children: art, clip }));
        d.symbols.push(Symbol { name: name.into(), art, dynamic: false });
    }

    /// Symbols: "Shown" and "Hidden" hold a shown and a hidden square, "Nested" only an instance of
    /// "Hidden", "Loop" an instance of itself and "Clipped" a clipping path around a hidden square.
    fn doc() -> Document {
        let mut d = Document::new(100.0, 100.0);
        for (name, visible) in [("Shown", true), ("Hidden", false)] {
            let art = vec![square(&mut d, visible)];
            symbol(&mut d, name, art, false);
        }
        for (name, of) in [("Nested", "Hidden"), ("Loop", "Loop")] {
            let art = vec![instance(&mut d, of)];
            symbol(&mut d, name, art, false);
        }
        let clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let art = vec![Arc::new(clip), square(&mut d, false)];
        symbol(&mut d, "Clipped", art, true);
        d
    }

    #[test]
    fn an_instance_is_hidden_when_its_symbol_draws_nothing() {
        let mut d = doc();
        for (name, shows) in [("Shown", true), ("Hidden", false), ("Nested", false), ("Loop", true), ("Clipped", false), ("Missing", false)] {
            let n = instance(&mut d, name);
            assert_eq!(EmptyInstances::new(&d, &[]).hidden_in(&n).visible, shows, "{name}");
        }
    }

    /// A template layer in a symbol's art is hidden in its place. A symbol with nothing else to draw,
    /// and one that holds only its instances, draw nothing.
    #[test]
    fn a_template_layer_in_a_symbol_draws_nothing() {
        let mut d = doc();
        let mut template = Node::layer(d.alloc_id(), "Template", crate::LayerColor::Preset(0));
        if let NodeKind::Layer { template, children, .. } = &mut template.kind {
            *template = true;
            children.push(square(&mut d, true));
        }
        let template = Arc::new(template);
        symbol(&mut d, "Traced", vec![template.clone()], false);
        let art = vec![template, square(&mut d, true)];
        symbol(&mut d, "Both", art, false);
        let held = vec![instance(&mut d, "Traced")];
        symbol(&mut d, "Holder", held, false);
        for (name, shows) in [("Traced", false), ("Holder", false), ("Both", true)] {
            let n = instance(&mut d, name);
            assert_eq!(EmptyInstances::new(&d, &[]).hidden_in(&n).visible, shows, "{name}");
        }
        let both = instance(&mut d, "Both");
        assert_eq!(members_shown(&d, &both), [false, true]);
        // A repeat of it spaces its copies by the whole symbol, which its instance keeps showing.
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(crate::RepeatSpec::grid(vec![both], 0.0, 0.0)));
        let objects = [Node::group(d.alloc_id(), vec![Arc::new(repeat)])];
        let mut empty = EmptyInstances::new(&d, &objects);
        assert!(matches!(empty.hidden_in(&objects[0]), Cow::Borrowed(_)));
        assert!(empty.into_symbols().1.is_empty());
    }

    /// Which members of its symbol's art instance `n` shows.
    fn members_shown(d: &Document, n: &Node) -> Vec<bool> {
        let mut empty = EmptyInstances::new(d, std::slice::from_ref(n));
        let out = empty.hidden_in(n).into_owned();
        let NodeKind::SymbolInstance { symbol, .. } = &out.kind else { panic!("an instance") };
        let symbols = empty.into_symbols().0;
        for (now, was) in symbols.iter().zip(&d.symbols) {
            assert!(now.name == was.name && Arc::ptr_eq(&now.art, &was.art), "{} stays whole", was.name);
        }
        let own = symbols.iter().find(|s| s.name == *symbol).unwrap();
        own.art.children().unwrap().iter().map(|n| n.visible).collect()
    }

    #[test]
    fn an_override_that_paints_a_clipping_path_shows_the_instance() {
        let mut d = doc();
        let mut n = Node::clone(&instance(&mut d, "Clipped"));
        for (paint, shows) in [(Paint::solid(Color::BLACK), true), (Paint::None, false)] {
            n.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], fill: Some(paint), ..Default::default() }];
            assert_eq!(EmptyInstances::new(&d, &[]).hidden_in(&n).visible, shows);
        }
    }

    #[test]
    fn instances_with_the_same_override_measure_their_symbol_once() {
        let mut d = doc();
        let mut n = Node::clone(&instance(&mut d, "Clipped"));
        n.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], fill: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let mut empty = EmptyInstances::new(&d, &[]);
        let _ = empty.hidden_in(&n);
        let known = empty.shows.len();
        for gray in [0.25, 0.5] {
            n.extras_mut().symbol_overrides[0].fill = Some(Paint::solid(Color::gray(gray)));
            assert!(empty.hidden_in(&n).visible);
        }
        assert_eq!(empty.shows.len(), known);
    }

    /// "Shown 1" is missing and shown by an object, and "Shown 2" by an instance in a symbol's art.
    /// Neither gets the art of the symbol made for the first object.
    #[test]
    fn a_symbol_made_for_an_instance_takes_no_missing_symbols_name() {
        let mut d = doc();
        let held = vec![instance(&mut d, "Shown 2")];
        symbol(&mut d, "Holder", held, false);
        let mut own = Node::clone(&instance(&mut d, "Shown"));
        own.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], fill: Some(Paint::None), ..Default::default() }];
        let missing = instance(&mut d, "Shown 1");
        let group = Node::group(d.alloc_id(), vec![missing]);
        let objects = [own, group, Node::clone(&instance(&mut d, "Holder"))];
        let mut empty = EmptyInstances::new(&d, &objects);
        assert!(empty.hidden_in(&objects[0]).visible);
        assert!(!empty.hidden_in(&objects[1]).children().unwrap()[0].visible, "the missing symbol of an object");
        assert!(!empty.hidden_in(&objects[2]).visible, "the missing symbol in a symbol's art");
        assert_eq!(empty.into_symbols().1, [("Shown 3".to_string(), "Shown".to_string())]);
    }

    #[test]
    fn empty_members_are_hidden_in_their_places() {
        let mut d = doc();
        let members = vec![instance(&mut d, "Hidden"), square(&mut d, true), instance(&mut d, "Shown")];
        let inner = Arc::new(Node::group(d.alloc_id(), members));
        let group = Node::group(d.alloc_id(), vec![inner]);
        let mut empty = EmptyInstances::new(&d, std::slice::from_ref(&group));
        let out = empty.hidden_in(&group);
        let inner = out.children().unwrap()[0].children().unwrap();
        assert_eq!(inner.iter().map(|n| n.visible).collect::<Vec<_>>(), [false, true, true]);
        // The same in a symbol's art, where a guide is hidden too.
        let mut guide = Node::clone(&square(&mut d, true));
        if let NodeKind::Path { guide, .. } = &mut guide.kind {
            *guide = true;
        }
        let art = vec![instance(&mut d, "Hidden"), Arc::new(guide), square(&mut d, true)];
        symbol(&mut d, "Mixed", art, false);
        let mixed = instance(&mut d, "Mixed");
        assert_eq!(members_shown(&d, &mixed), [false, false, true]);
    }

    /// A clip group keeps its clipping path as it is wherever it lies, here an instance that shows
    /// nothing, and an empty instance at the bottom of its art is hidden.
    #[test]
    fn a_clipping_path_on_top_stays_and_the_empty_art_below_it_is_hidden() {
        let mut d = doc();
        let mut mask = Node::clone(&instance(&mut d, "Hidden"));
        mask.set_clipping_path(true);
        let members = vec![instance(&mut d, "Hidden"), square(&mut d, true), Arc::new(mask)];
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: members, clip: true });
        let mut empty = EmptyInstances::new(&d, std::slice::from_ref(&group));
        let out = empty.hidden_in(&group);
        assert_eq!(out.children().unwrap().iter().map(|n| n.visible).collect::<Vec<_>>(), [false, true, true]);
    }

    /// A Repeater that draws its sources one at a time centers each on its cell by its turned art.
    /// Four such Repeaters of a symbol that costs a third of the measuring work a layout may use have
    /// the same boxes measured one after the other as each has on its own.
    #[test]
    fn a_repeats_box_does_not_depend_on_what_was_measured_before() {
        use crate::repeater_sources::SourceSelection;
        use crate::{OpacityMask, RepeatKind, RepeatSpec};
        let mut d = Document::new(100.0, 100.0);
        // The grids in the disabled mask count toward the work of placing the art and draw nothing.
        let tile = square(&mut d, true);
        let grids = (0..20)
            .map(|_| {
                let mut grid = RepeatSpec::grid(vec![tile.clone()], 0.0, 0.0);
                let RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a Grid") };
                (*rows, *cols) = (500, 500);
                Arc::new(Node::new(d.alloc_id(), NodeKind::Repeat(grid)))
            })
            .collect();
        let mut mask = OpacityMask::new(Node::group(d.alloc_id(), grids), true);
        mask.disabled = true;
        // An L, whose turned art has another center than its turned box.
        let mut bar = |width, height| {
            let path = shapes::rectangle(Rect::new(0.0, 0.0, width, height));
            Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let (mut across, down) = (bar(20.0, 2.0), bar(2.0, 20.0));
        across.extras_mut().mask = Some(Box::new(mask));
        symbol(&mut d, "Heavy", vec![Arc::new(across), Arc::new(down)], false);

        let repeats: Vec<Node> = [0.3, 0.5, 0.7, 0.9]
            .into_iter()
            .map(|turn| {
                let xf = Affine::rotate(turn);
                let source = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Heavy".into(), xf }));
                let boundary = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default());
                let mut repeat = RepeatSpec::repeater(vec![source.clone(), source], Arc::new(boundary));
                let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
                (grid.clipped, grid.source_selection) = (false, SourceSelection::Cycle);
                Node::new(d.alloc_id(), NodeKind::Repeat(repeat))
            })
            .collect();
        let mut one = EmptyInstances::new(&d, &[]);
        for (i, n) in repeats.iter().enumerate() {
            let alone = EmptyInstances::new(&d, &[]).drawn_box(n).unwrap();
            assert_eq!(one.drawn_box(n), Some(alone), "repeat {i}");
        }
    }
}
