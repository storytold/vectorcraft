//! Blending in symbol art: whether it reaches the art below an instance or an inline graphic that
//! shows the art ([`Node::blends_through_in`]).

use std::collections::{HashMap, HashSet};

use vectorcraft_color::BlendMode;

use super::{Reads, SymbolBoxes};
use crate::{Node, NodeKind};

#[cfg(test)]
thread_local! {
    /// How many objects of symbol art [`SymbolBoxes::own_art_blends`] has looked at on this thread.
    static OBJECTS_SEARCHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl SymbolBoxes<'_> {
    /// Whether blending in the art that `n` shows by name reaches the art below `n` unless `n`
    /// isolates it: the art of the symbol of an instance, with the instance's overrides, and that of
    /// the symbols of type's inline graphics. False for every other object. An instance whose
    /// overrides take the symbol's blend modes away counts as if they were still there, which draws
    /// the same picture.
    pub fn shown_art_blends(&self, n: &Node) -> bool {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => self.art_blends(symbol) || self.overrides_blend(n, symbol),
            NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|g| self.art_blends(&g.symbol)),
            _ => false,
        }
    }

    /// Whether the overrides of instance `inst` of the symbol named `name` add a blend mode to its art.
    fn overrides_blend(&self, inst: &Node, name: &str) -> bool {
        let overrides = &inst.extras().symbol_overrides;
        !overrides.is_empty() && self.symbol_art(name).is_some_and(|art| crate::symbol_overrides::adds_blend(art, overrides))
    }

    /// Whether blending in the art of the symbol named `name`, or in the art of the symbols that art
    /// shows at any depth, reaches the art below an instance without overrides. The art of each
    /// symbol is searched once for these boxes, however many symbols show it and also when symbols
    /// hold each other.
    fn art_blends(&self, name: &str) -> bool {
        self.note(Reads::Symbols);
        if let Some(known) = self.blending.borrow().get(name) {
            return *known;
        }
        // The symbols reached so far, the symbols whose art shows each of them, and those that blend.
        let mut found: HashMap<String, bool> = HashMap::new();
        let mut shown_in: HashMap<String, Vec<String>> = HashMap::new();
        let mut blending = Vec::new();
        let mut to_search = vec![name.to_string()];
        while let Some(name) = to_search.pop() {
            if found.contains_key(&name) {
                continue;
            }
            found.insert(name.clone(), false);
            let known = self.blending.borrow().get(&name).copied();
            let mut shows = HashSet::new();
            // An instance shows its symbol's art whatever the visibility of the art's root.
            let blends = known.unwrap_or_else(|| {
                let art = self.symbol_art(&name);
                art.is_some_and(|art| art.blend != BlendMode::Normal || (!art.isolate && self.own_art_blends(art, &mut shows)))
            });
            if blends {
                blending.push(name);
                continue;
            }
            for shown in shows {
                shown_in.entry(shown.clone()).or_default().push(name.clone());
                to_search.push(shown);
            }
        }
        // A symbol whose art shows one that blends does too.
        while let Some(name) = blending.pop() {
            blending.extend(shown_in.remove(&name).unwrap_or_default());
            found.insert(name, true);
        }
        let blends = found.get(name).is_some_and(|blends| *blends);
        self.blending.borrow_mut().extend(found);
        blends
    }

    /// [`Node::blends_through`] of `n`, an object of symbol art, with the overrides of the instances
    /// in it. When it is false, `shows` holds the symbols whose art can make it true.
    fn own_art_blends(&self, n: &Node, shows: &mut HashSet<String>) -> bool {
        #[cfg(test)]
        OBJECTS_SEARCHED.with(|c| c.set(c.get() + 1));
        if n.blends_through_with(&mut |c| self.own_art_blends(c, shows)) {
            return true;
        }
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                if self.overrides_blend(n, symbol) {
                    return true;
                }
                if !shows.contains(symbol) {
                    shows.insert(symbol.clone());
                }
            }
            NodeKind::Text(t) => shows.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|g| g.symbol.clone())),
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Paint};

    use super::*;
    use crate::{Appearance, Document, InlineArt, Symbol, SymbolOverride, TextObject, TextRun};

    fn square(d: &mut Document, blend: BlendMode) -> Node {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        n.blend = blend;
        n
    }

    fn group(d: &mut Document, members: Vec<Node>) -> Node {
        Node::group(d.alloc_id(), members.into_iter().map(Arc::new).collect())
    }

    fn instance(d: &mut Document, name: &str) -> Node {
        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
    }

    /// Symbol `name` holding `members` in a group.
    fn symbol(d: &mut Document, name: &str, members: Vec<Node>) {
        let art = Arc::new(group(d, members));
        d.symbols.push(Symbol { dynamic: true, name: name.into(), art });
    }

    fn searched(run: impl FnOnce()) -> usize {
        let before = OBJECTS_SEARCHED.with(std::cell::Cell::get);
        run();
        OBJECTS_SEARCHED.with(std::cell::Cell::get) - before
    }

    /// A group around an instance blends through where the group with the symbol's art itself does.
    #[test]
    fn instances_blend_through_as_their_symbols_art_does() {
        let mut d = Document::new(100.0, 100.0);
        let (plain, multiply) = (square(&mut d, BlendMode::Normal), square(&mut d, BlendMode::Multiply));
        let mut hidden = multiply.clone();
        hidden.visible = false;
        let mut inside = group(&mut d, vec![multiply.clone()]);
        symbol(&mut d, "Blends inside", vec![inside.clone()]);
        inside.isolate = true;
        for (name, member) in [("Plain", plain), ("Blends", multiply), ("Hidden", hidden), ("Isolated", inside)] {
            symbol(&mut d, name, vec![member]);
        }
        for (name, blends) in [("Plain", false), ("Blends", true), ("Hidden", false), ("Isolated", false), ("Blends inside", true)] {
            let shown = instance(&mut d, name);
            let around = group(&mut d, vec![shown.clone()]);
            let art = d.symbol(name).unwrap().art.clone();
            assert_eq!(art.blends_through(), blends, "{name}: its art");
            let nested = format!("Holds {name}");
            symbol(&mut d, &nested, vec![shown.clone()]);
            let deeper = instance(&mut d, &nested);
            let boxes = d.symbol_boxes();
            assert_eq!(shown.blends_through_in(&boxes), blends, "{name}");
            assert_eq!(around.blends_through_in(&boxes), blends, "{name} in a group");
            assert_eq!(deeper.blends_through_in(&boxes), blends, "{name} in another symbol");
            assert!(!around.blends_through(), "{name}: the art is left out without the symbols");
        }
        let mut alone = instance(&mut d, "Blends");
        alone.isolate = true;
        let around = group(&mut d, vec![alone]);
        assert!(!around.blends_through_in(&d.symbol_boxes()), "an instance that isolates");
        let missing = instance(&mut d, "Missing");
        assert!(!missing.blends_through_in(&d.symbol_boxes()), "no such symbol");
    }

    /// The root of a symbol's art counts as its instances draw it: with its own blend mode and
    /// isolation, and shown when it is hidden.
    #[test]
    fn instances_blend_through_as_the_root_of_the_art_says() {
        let mut d = Document::new(100.0, 100.0);
        let mut root = square(&mut d, BlendMode::Multiply);
        root.visible = false;
        d.symbols.push(Symbol { dynamic: false, name: "Root".into(), art: Arc::new(root) });
        let blending = square(&mut d, BlendMode::Multiply);
        let mut isolated = group(&mut d, vec![blending]);
        isolated.isolate = true;
        d.symbols.push(Symbol { dynamic: false, name: "Isolated root".into(), art: Arc::new(isolated) });
        for (name, blends) in [("Root", true), ("Isolated root", false)] {
            let n = instance(&mut d, name);
            assert_eq!(n.blends_through_in(&d.symbol_boxes()), blends, "{name}");
        }
    }

    #[test]
    fn inline_graphics_blend_through_as_their_symbols_art_does() {
        let mut d = Document::new(100.0, 100.0);
        for (name, blend) in [("Plain", BlendMode::Normal), ("Blends", BlendMode::Screen)] {
            let art = square(&mut d, blend);
            symbol(&mut d, name, vec![art]);
            let mut t = TextObject::point((10.0, 40.0).into(), "A", Default::default());
            t.runs.push(TextRun::inline(InlineArt::new(name), Default::default()));
            let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            let around = group(&mut d, vec![text.clone()]);
            symbol(&mut d, &format!("Holds {name}"), vec![text]);
            let deeper = instance(&mut d, &format!("Holds {name}"));
            let blends = blend != BlendMode::Normal;
            assert_eq!(around.blends_through_in(&d.symbol_boxes()), blends, "{name}");
            assert_eq!(deeper.blends_through_in(&d.symbol_boxes()), blends, "{name} in another symbol");
        }
    }

    /// An override that adds a blend mode, or paints a fill that has one, makes the instance blend
    /// through. One on an object of a group that isolates or is hidden does not.
    #[test]
    fn overrides_can_make_an_instance_blend_through() {
        let mut d = Document::new(100.0, 100.0);
        let plain = square(&mut d, BlendMode::Normal);
        let mut unpainted = square(&mut d, BlendMode::Normal);
        let fill = unpainted.appearance.fill_mut().unwrap();
        (fill.paint, fill.blend) = (Paint::None, BlendMode::Multiply);
        let mut isolated = group(&mut d, vec![plain.clone(), unpainted.clone()]);
        isolated.isolate = true;
        let mut hidden = group(&mut d, vec![plain.clone()]);
        hidden.visible = false;
        symbol(&mut d, "S", vec![plain, unpainted, isolated, hidden]);

        let blend = |path: Vec<u32>, blend| SymbolOverride { path, blend: Some(blend), ..Default::default() };
        let fill = |path: Vec<u32>, paint| SymbolOverride { path, fill: Some(paint), ..Default::default() };
        let red = Paint::solid(Color::rgb8(255, 0, 0));
        let cases = [
            ("a blend mode", blend(vec![0], BlendMode::Multiply), true),
            ("Normal", blend(vec![0], BlendMode::Normal), false),
            ("the root's blend mode", blend(vec![], BlendMode::Multiply), true),
            ("a blend mode on the group that isolates", blend(vec![2], BlendMode::Multiply), true),
            ("a blend mode in the group that isolates", blend(vec![2, 0], BlendMode::Multiply), false),
            ("a blend mode in the hidden group", blend(vec![3, 0], BlendMode::Multiply), false),
            ("a blend mode on no object", blend(vec![9], BlendMode::Multiply), false),
            ("paint for a plain fill", fill(vec![0], red.clone()), false),
            ("paint for a fill that multiplies", fill(vec![1], red.clone()), true),
            ("no paint for that fill", fill(vec![1], Paint::None), false),
            ("paint for one in the group that isolates", fill(vec![2, 1], red), false),
        ];
        for (what, change, blends) in cases {
            let mut n = instance(&mut d, "S");
            n.extras_mut().symbol_overrides = vec![change];
            let drawn = crate::symbol_overrides::instance_art(&d.symbols[0].art, &n);
            assert_eq!(drawn.blend != BlendMode::Normal || drawn.blends_through(), blends, "{what}: the art it draws");
            let around = group(&mut d, vec![n]);
            assert_eq!(around.blends_through_in(&d.symbol_boxes()), blends, "{what}");
        }
    }

    /// Symbols that hold each other are searched once each, and all of them blend when one does.
    #[test]
    fn symbols_that_hold_each_other_are_searched_once() {
        for blend in [BlendMode::Normal, BlendMode::Multiply] {
            let mut d = Document::new(100.0, 100.0);
            for (name, holds) in [("A", "B"), ("B", "C"), ("C", "A")] {
                let held = instance(&mut d, holds);
                symbol(&mut d, name, vec![held]);
            }
            // In the art of the last symbol reached from A.
            let member = square(&mut d, blend);
            let holder = (*d.symbols[2].art).clone();
            let art = group(&mut d, vec![holder, member]);
            d.symbols[2].art = Arc::new(art);
            let instances: Vec<Node> = ["A", "B", "C"].map(|name| instance(&mut d, name)).into();
            let boxes = d.symbol_boxes();
            let objects = searched(|| {
                for n in &instances {
                    assert_eq!(n.blends_through_in(&boxes), blend != BlendMode::Normal, "{:?} with {blend:?}", n.kind);
                }
            });
            // Two objects in A and in B, and four in C. The square's own blend mode is read from C.
            let read = if blend == BlendMode::Normal { 8 } else { 7 };
            assert_eq!(objects, read, "{blend:?}");
        }
    }

    /// Each symbol's art is searched once, though it holds the one below it twice.
    #[test]
    fn nested_symbols_are_searched_once_each() {
        let mut d = Document::new(100.0, 100.0);
        let art = square(&mut d, BlendMode::Normal);
        symbol(&mut d, "S 0", vec![art]);
        for i in 1..200 {
            let below = format!("S {}", i - 1);
            let twice = vec![instance(&mut d, &below), instance(&mut d, &below)];
            symbol(&mut d, &format!("S {i}"), twice);
        }
        let top = instance(&mut d, "S 199");
        let boxes = d.symbol_boxes();
        // The group and its members: two objects in the lowest symbol and three in each other one.
        assert_eq!(searched(|| assert!(!top.blends_through_in(&boxes))), 2 + 199 * 3);
        assert_eq!(searched(|| assert!(!top.blends_through_in(&boxes))), 0, "asked again");
    }
}
