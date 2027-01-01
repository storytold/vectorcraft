//! Whether the art of a brush paints anything besides white.

use std::collections::HashSet;
use std::ops::ControlFlow;
use std::sync::Arc;

use vectorcraft_color::Paint;
use vectorcraft_doc::blend::any_blend_step_from_undrawn;
use vectorcraft_doc::cancel::{CancelToken, scope};
use vectorcraft_doc::{AppearanceItem, BlendSpacing, Document, Effect, Node, NodeKind, TextObject};
use vectorcraft_text::{FontDb, decorations, laid_out};

use crate::{frame_paint_items, instance_art, stain};

/// How many objects [`has_ink`] looks at and copies in all.
pub(crate) const MAX_OBJECTS: usize = 10_000;

/// Whether `art`, tiles or pieces of a brush that a stroke of `doc` draws with, paints anything but the whites that
/// `discards_white` accepts. The art of its symbols, inline graphics and patterns is looked at too, and type counts as
/// it is laid out. Gradients, color glyphs, images, placed files, copies in sampled colors and visible effects count as
/// ink, and a mesh does with a point in another color. A root of `art` is drawn when it is hidden.
///
/// The steps of a blend count as they are drawn at the size of `art`: between a hidden or clear key and a white one, they
/// can show ink that neither key does.
///
/// Art counts as ink too when more than 10,000 objects would have to be looked at or copied. A symbol that an instance
/// changes is copied whole, with its hidden objects, and the objects of the copy that show are looked at after that. So
/// is each step that is looked at, and its blend counts once more, hidden objects included, since all of it goes into
/// making steps.
pub fn has_ink<'a>(doc: &Document, art: impl IntoIterator<Item = &'a Node>, discards_white: &mut dyn FnMut(&Paint) -> bool) -> bool {
    let mut search = Search { doc, discards_white, seen: HashSet::new(), left: MAX_OBJECTS, blends: Vec::new() };
    art.into_iter().any(|root| search.finds_ink(Arc::new(root.clone()))) || search.finds_ink_in_steps()
}

/// Whether `art` holds a blend with Specified Distance, which has more steps the larger it is drawn, and another number
/// of them at another angle.
pub(crate) fn has_spaced_blend(art: &Node) -> bool {
    let spaced = |n: &Node| matches!(&n.kind, NodeKind::Blend { spec, .. } if matches!(spec.spacing, BlendSpacing::Distance(_)));
    art.try_walk(&mut |n| if spaced(n) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_break()
}

/// What [`has_ink`] goes by, and how far it is.
struct Search<'a> {
    doc: &'a Document,
    /// Whether a paint is a white that knocks out.
    discards_white: &'a mut dyn FnMut(&Paint) -> bool,
    /// The names of the symbols (`false`) and the patterns (`true`) looked at.
    seen: HashSet<(bool, String)>,
    /// How many more objects can be looked at or copied.
    left: usize,
    /// The blends that draw, whose steps are looked at after everything else.
    blends: Vec<Arc<Node>>,
}

impl Search<'_> {
    /// Whether `root`, which is drawn when it is hidden, or anything in it paints ink. The steps of its blends are left
    /// for [`Self::finds_ink_in_steps`].
    fn finds_ink(&mut self, root: Arc<Node>) -> bool {
        // What is left to look at, and whether it is drawn when it is hidden.
        let mut stack = vec![(root, true)];
        while let Some((n, forced)) = stack.pop() {
            if !(forced || n.visible) || n.opacity <= 0.0 {
                continue;
            }
            if self.left == 0 {
                return true;
            }
            self.left -= 1;
            let drawn = Drawn::of(self.doc, &n);
            if paints_ink(&n, &drawn, self.discards_white) || self.push_art(&n, &drawn, &mut stack).is_break() {
                return true;
            }
        }
        false
    }

    /// Whether a step of the blends found so far paints ink, or one of the blends in these steps. Canceled work makes no
    /// steps, but the answer can be kept for later work, so the steps are made in a scope of their own.
    fn finds_ink_in_steps(&mut self) -> bool {
        while let Some(blend) = self.blends.pop() {
            let NodeKind::Blend { children: keys, spec } = &blend.kind else { continue };
            let found = self.take(&blend).is_break()
                || scope(&CancelToken::new(), None, || {
                    let shows = |step: Node| self.take(&step).is_break() || self.finds_ink(Arc::new(step));
                    any_blend_step_from_undrawn(keys, spec, |_| true, |_| false, shows)
                });
            if found {
                return true;
            }
        }
        false
    }

    /// Adds the members of `n`, which draws `drawn`, and the art it draws by name to `stack`. A symbol or pattern looked
    /// at before is left out, since one look at it is enough, but for a symbol that `n` changes, which is copied. Breaks
    /// when that copy has more objects than are left.
    fn push_art(&mut self, n: &Arc<Node>, drawn: &Drawn<'_>, stack: &mut Vec<(Arc<Node>, bool)>) -> ControlFlow<()> {
        // A compound path paints its members with its own fills and strokes.
        if !matches!(n.kind, NodeKind::Compound { .. }) {
            stack.extend(n.children().into_iter().flatten().map(|c| (c.clone(), false)));
        }
        if matches!(n.kind, NodeKind::Blend { .. }) {
            self.blends.push(n.clone());
        }
        let doc = self.doc;
        let instance = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => Some((false, symbol.as_str())),
            _ => None,
        };
        let changes = instance.is_some() && (!n.extras().symbol_overrides.is_empty() || n.extras().repeater_color.is_some() || stain(n).is_some());
        let graphics = drawn.graphics.iter().map(|&name| (false, name));
        let patterns = drawn.paints.iter().filter_map(|&(paint, _)| match paint {
            Paint::Pattern { pattern, .. } => Some((true, pattern.as_str())),
            _ => None,
        });
        for (pattern, name) in instance.into_iter().chain(patterns).chain(graphics) {
            let symbol = if pattern { None } else { doc.symbol(name) };
            if let Some(symbol) = symbol.filter(|_| changes) {
                // The copy has the hidden objects too, which are not looked at.
                self.take(&symbol.art)?;
                stack.push((Arc::new(instance_art(&symbol.art, n)), true));
            } else if self.seen.insert((pattern, name.to_owned())) {
                let tile = if pattern { doc.pattern(name) } else { None };
                stack.extend(tile.into_iter().flat_map(|p| &p.art).map(|c| (c.clone(), false)));
                stack.extend(symbol.map(|symbol| (symbol.art.clone(), true)));
            }
        }
        ControlFlow::Continue(())
    }

    /// Takes the objects of `art`, the hidden ones too, off those that are left. Breaks when it has more.
    fn take(&mut self, art: &Node) -> ControlFlow<()> {
        art.try_walk(&mut |_| {
            let Some(left) = self.left.checked_sub(1) else { return ControlFlow::Break(()) };
            self.left = left;
            ControlFlow::Continue(())
        })
    }
}

/// What a node draws itself, apart from its members, and the symbols that its type shows.
struct Drawn<'a> {
    /// The paints that show of its fills and strokes, of the frame of its type and of its characters, each with the
    /// effects of its fill or stroke.
    paints: Vec<(&'a Paint, &'a [Effect])>,
    /// The symbols of its inline graphics.
    graphics: Vec<&'a str>,
    /// Whether its type has color glyphs, which have colors of their own.
    color_glyphs: bool,
}

impl<'a> Drawn<'a> {
    /// What `n` in the art of `doc` draws.
    fn of(doc: &Document, n: &'a Node) -> Self {
        let visible = |item: &&AppearanceItem| {
            item.visible() && item.opacity() > 0.0 && !item.paint().is_none() && !matches!(item, AppearanceItem::Stroke(s) if s.width <= 0.0)
        };
        // The fill of a symbol instance only changes its art.
        let items = if matches!(n.kind, NodeKind::SymbolInstance { .. }) { &[][..] } else { &n.appearance.items[..] };
        let paints = items.iter().chain(frame_paint_items(n)).filter(visible).map(|item| (item.paint(), item.effects().as_slice())).collect();
        let mut drawn = Self { paints, graphics: Vec::new(), color_glyphs: false };
        if let NodeKind::Text(t) = &n.kind {
            drawn.add_type(doc, t);
        }
        drawn
    }

    /// Adds what type `t` draws as it is laid out. A run paints the outlines of its characters, the bars of its
    /// decorations and the list marker of a paragraph that it starts, which one with an inline graphic can do too.
    fn add_type(&mut self, doc: &Document, t: &'a TextObject) {
        let resolved = doc.inline_resolved(t);
        let layout = laid_out(&resolved);
        let glyphs = layout.glyphs.iter().filter(|g| !g.off_path);
        self.color_glyphs = glyphs.clone().any(|g| g.image.is_some() || g.colour.is_some());
        let outlines = glyphs.chain(&layout.ruby).filter(|g| !g.outline.elements().is_empty()).map(|g| g.run);
        let bars = decorations(&layout, FontDb::global(), &resolved);
        let painted: HashSet<_> = outlines.chain(bars.into_iter().map(|(run, _)| run)).collect();
        for (_, run) in t.runs.iter().enumerate().filter(|(i, _)| painted.contains(i)) {
            let c = &run.style;
            if c.fill_opacity > 0.0 && !c.fill.is_none() {
                self.paints.push((&c.fill, &[]));
            }
            if c.has_stroke() && c.stroke_opacity > 0.0 {
                self.paints.push((&c.stroke, &[]));
            }
        }
        self.graphics = layout.inlines.iter().filter_map(|g| t.runs.get(g.run)?.inline.as_ref().map(|graphic| graphic.symbol.as_str())).collect();
    }
}

/// Whether `n`, which draws `drawn`, paints such ink itself, apart from its members and the art it draws by name.
fn paints_ink(n: &Node, drawn: &Drawn<'_>, discards_white: &mut dyn FnMut(&Paint) -> bool) -> bool {
    let shown = |effects: &[Effect]| effects.iter().any(|e| e.visible);
    if shown(&n.appearance.effects) || drawn.paints.iter().any(|&(paint, effects)| shown(effects) || is_ink(paint, discards_white)) {
        return true;
    }
    match &n.kind {
        NodeKind::Text(_) => drawn.color_glyphs,
        NodeKind::Mesh(mesh) => mesh.points.iter().any(|p| is_ink(&p.paint(), discards_white)),
        NodeKind::Repeat(spec) => spec.samples_colors(),
        NodeKind::Path { .. } | NodeKind::SymbolInstance { .. } => false,
        _ => n.children().is_none(),
    }
}

/// Whether `p` is a solid paint that `discards_white` does not accept, or a gradient: only a solid white knocks out. The
/// art of a pattern is looked at on its own ([`Search::push_art`]).
fn is_ink(p: &Paint, discards_white: &mut dyn FnMut(&Paint) -> bool) -> bool {
    match p {
        Paint::None | Paint::Pattern { .. } => false,
        Paint::Solid { .. } => !discards_white(p),
        Paint::Gradient(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Point, Rect, Vec2, shapes};
    use serde_json::json;
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::repeater::BackdropMode;
    use vectorcraft_doc::text::{Bullet, ParaList};
    use vectorcraft_doc::{
        Appearance, BlendSpec, CharStyle, GradientMesh, InlineArt, MeshPoint, NodeId, PatternDef, RepeatKind, RepeatSpec, StrokeLayer, Symbol,
        TextRun,
    };
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colr_alpha_font};

    use super::*;

    fn white() -> Paint {
        Paint::solid(Color::gray(0.0))
    }

    fn black() -> Paint {
        Paint::solid(Color::gray(1.0))
    }

    fn mark(fill: Paint) -> Node {
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), Appearance::basic(fill, Paint::None, 0.0))
    }

    fn both(a: Node, b: Node) -> Node {
        Node::group(NodeId(0), vec![Arc::new(a), Arc::new(b)])
    }

    /// An instance of symbol `name`, its art painted over with `stain`.
    fn instance(name: &str, stain: Paint) -> Node {
        let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        n.appearance = Appearance::basic(stain, Paint::None, 0.0).into();
        n
    }

    fn type_of(run: TextRun) -> Node {
        let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
        text.runs = vec![run];
        Node::new(NodeId(0), NodeKind::Text(Box::new(text)))
    }

    /// A blend between `keys`.
    fn blend(keys: Vec<Node>, spacing: BlendSpacing) -> Node {
        let children = keys.into_iter().map(Arc::new).collect();
        Node::new(NodeId(0), NodeKind::Blend { children, spec: Box::new(BlendSpec { spacing, ..Default::default() }) })
    }

    /// A document with the symbols and patterns Black and White, each a mark in that color.
    fn document() -> Document {
        let mut doc = Document::new(100.0, 100.0);
        for (name, fill) in [("Black", black()), ("White", white())] {
            doc.symbols.push(Symbol { name: name.into(), art: Arc::new(mark(fill.clone())), dynamic: true });
            doc.patterns.push(PatternDef::new(name, vec![Arc::new(mark(fill))]));
        }
        doc
    }

    #[test]
    fn art_has_ink_where_it_draws_anything_but_white() {
        let doc = document();
        let changed = |change: &dyn Fn(&mut Node)| {
            let mut n = mark(black());
            change(&mut n);
            n
        };
        let shadowed = |visible: bool| {
            let mut n = mark(white());
            n.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible });
            n
        };
        let stroked = |width: f64| {
            let mut n = mark(white());
            n.appearance.items.push(AppearanceItem::Stroke(StrokeLayer::new(black(), width)));
            n
        };
        let fade = |to: Color| {
            let stops = [(0.0, Color::gray(0.0)), (1.0, to)].map(|(at, color)| GradientStop::new(at, color));
            mark(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops.to_vec())))))
        };
        let pattern = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
        let mut hidden_pattern = mark(white());
        let mut hidden_fill = vectorcraft_doc::FillLayer::new(pattern("Black"));
        hidden_fill.visible = false;
        hidden_pattern.appearance.items.push(AppearanceItem::Fill(hidden_fill));
        let clear_letter = type_of(TextRun::new("i", CharStyle { fill: pattern("Black"), fill_opacity: 0.0, ..Default::default() }));
        let letter = |fill: Paint| type_of(TextRun::new("i", CharStyle { fill, ..Default::default() }));
        let graphic = |name: &str, listed: bool, empty_run: bool| {
            let mut text = TextObject::point(Point::ZERO, "", CharStyle::default());
            let style = CharStyle { fill: black(), ..Default::default() };
            text.runs = vec![TextRun::inline(InlineArt::new(name), style.clone())];
            text.para.list = listed.then(|| ParaList::bulleted(Bullet::Dot));
            if empty_run {
                text.runs.push(TextRun::new("", style));
            }
            Node::new(NodeId(0), NodeKind::Text(Box::new(text)))
        };
        let spaces = |underline| type_of(TextRun::new("   ", CharStyle { fill: black(), underline, ..Default::default() }));
        let mesh = |corner| {
            let points = [(0.0, 0.0), (4.0, 0.0), (0.0, 4.0), (4.0, 4.0)]
                .into_iter()
                .zip([corner, Color::gray(0.0), Color::gray(0.0), Color::gray(0.0)])
                .map(|(p, color)| MeshPoint::new(p.into(), color, 1.0, [Vec2::ZERO; 4]))
                .collect();
            Node::new(NodeId(0), NodeKind::Mesh(GradientMesh { rows: 1, cols: 1, points }))
        };
        let repeater = |samples| {
            let boundary =
                Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
            let mut spec = RepeatSpec::repeater(vec![Arc::new(mark(white()))], Arc::new(boundary));
            if samples && let RepeatKind::Repeater(grid) = &mut spec.kind {
                grid.backdrop.colorizer = BackdropMode::BackdropContent;
            }
            Node::new(NodeId(0), NodeKind::Repeat(spec))
        };
        for (name, art, ink) in [
            ("black", mark(black()), true),
            ("white", mark(white()), false),
            ("no paint", mark(Paint::None), false),
            ("a hidden root", changed(&|n| n.visible = false), true),
            ("a clear root", changed(&|n| n.opacity = 0.0), false),
            ("a clear fill", changed(&|n| n.appearance.fill_mut().unwrap().opacity = 0.0), false),
            ("black in a group", both(mark(black()), mark(white())), true),
            ("hidden black in a group", both(changed(&|n| n.visible = false), mark(white())), false),
            ("a black stroke", stroked(1.0), true),
            ("a stroke without width", stroked(0.0), false),
            ("a shadow", shadowed(true), true),
            ("a hidden shadow", shadowed(false), false),
            ("a white gradient", fade(Color::gray(0.0)), true),
            ("a gradient to black", fade(Color::gray(1.0)), true),
            ("a white pattern", mark(pattern("White")), false),
            ("a black pattern", mark(pattern("Black")), true),
            ("a hidden black pattern above white", hidden_pattern, false),
            ("a clear black pattern on a letter", clear_letter, false),
            ("a white letter", letter(white()), false),
            ("a black letter", letter(black()), true),
            ("a white inline graphic with a black fill", graphic("White", false, false), false),
            ("a white inline graphic with a black bullet", graphic("White", true, false), true),
            ("a white inline graphic before an empty black run", graphic("White", false, true), false),
            ("a black inline graphic", graphic("Black", false, false), true),
            ("black spaces", spaces(false), false),
            ("underlined black spaces", spaces(true), true),
            ("a white mesh", mesh(Color::gray(0.0)), false),
            ("a mesh with one black point", mesh(Color::gray(1.0)), true),
            ("a repeater of a white mark", repeater(false), false),
            ("a repeater of a white mark with sampled colors", repeater(true), true),
            ("a white symbol", instance("White", Paint::None), false),
            ("a black symbol", instance("Black", Paint::None), true),
            ("a black symbol made white", instance("Black", white()), false),
            ("a white symbol made black", instance("White", black()), true),
            ("a white symbol and one made black", both(instance("White", Paint::None), instance("White", black())), true),
            ("an unknown symbol", instance("Gone", Paint::None), false),
        ] {
            assert_eq!(has_ink(&doc, [&art], &mut |p| *p == white()), ink, "{name}");
        }
    }

    #[test]
    fn color_glyphs_have_ink_with_a_white_character_fill() {
        let family = "Brush Ink Color Glyph";
        let fonts = FontDb::global();
        assert!(fonts.add_font(colr_alpha_font(family, 1.0).unwrap()) > 0);
        let doc = Document::new(100.0, 100.0);
        let style = CharStyle { font_family: family.into(), fill: white(), ..Default::default() };
        for (letter, ink) in [('W', false), (COLOUR_CHAR, true)] {
            let art = type_of(TextRun::new(letter.to_string(), style.clone()));
            assert_eq!(has_ink(&doc, [&art], &mut |p| *p == white()), ink, "{letter}");
        }
    }

    /// The steps between a key that shows no ink and a white one can show some. What no step draws is not ink.
    #[test]
    fn the_steps_of_a_blend_have_ink_where_they_are_drawn() {
        let doc = document();
        let black_mark = |change: &dyn Fn(&mut Node)| {
            let mut n = mark(black());
            change(&mut n);
            n
        };
        let clear = || black_mark(&|n| n.opacity = 0.0);
        let hidden = || black_mark(&|n| n.visible = false);
        let clear_fill = black_mark(&|n| n.appearance.fill_mut().unwrap().opacity = 0.0);
        let hidden_fill = black_mark(&|n| n.appearance.fill_mut().unwrap().visible = false);
        let stroked = |stroke: Paint, width: f64| {
            let look = Appearance::basic(white(), stroke, width);
            Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), look)
        };
        for (name, keys, ink) in [
            ("a clear black key", vec![clear(), mark(white())], true),
            ("a hidden black key", vec![hidden(), mark(white())], true),
            ("a clear black fill", vec![clear_fill, mark(white())], true),
            ("a hidden black fill", vec![hidden_fill, mark(white())], true),
            ("a hidden black mark in a key", vec![both(hidden(), mark(white())), both(mark(white()), mark(white()))], true),
            ("a black stroke without width", vec![stroked(black(), 0.0), stroked(white(), 4.0)], true),
            ("white keys", vec![mark(white()), mark(white())], false),
            ("two clear black keys", vec![clear(), clear()], false),
            ("one hidden black key", vec![hidden()], false),
        ] {
            for spacing in [BlendSpacing::Steps(1), BlendSpacing::Steps(10), BlendSpacing::SmoothColor] {
                let art = blend(keys.clone(), spacing);
                assert_eq!(has_ink(&doc, [&art], &mut |p| *p == white()), ink, "{name}, {spacing:?}");
            }
        }
        let without_steps = blend(vec![hidden(), mark(white())], BlendSpacing::Distance(1_000.0));
        assert!(!has_ink(&doc, [&without_steps], &mut |p| *p == white()), "the keys are closer than the distance");
    }

    /// White blends count as ink once their steps are more objects than are looked at. A step is copied whole and then
    /// looked at, and the keys count with their hidden objects.
    #[test]
    fn the_steps_of_a_white_blend_are_looked_at_up_to_a_limit() {
        let doc = document();
        let whites = |count: usize| Node::group(NodeId(0), (0..count).map(|_| Arc::new(mark(white()))).collect());
        // The blend takes 2,403 objects to look at and as many to make steps from, and each step takes 2,402.
        for (steps, ink) in [(2, false), (3, true)] {
            let art = blend(vec![whites(1_200), whites(1_200)], BlendSpacing::Steps(steps));
            assert_eq!(has_ink(&doc, [&art], &mut |p| *p == white()), ink, "{steps} steps");
        }
        let hidden = |count: usize| {
            let mut key = whites(count);
            key.visible = false;
            key
        };
        for (count, ink) in [(10, false), (10_000, true)] {
            let art = blend(vec![hidden(count), mark(white())], BlendSpacing::Steps(1));
            assert_eq!(has_ink(&doc, [&art], &mut |p| *p == white()), ink, "{count} hidden objects");
        }
    }

    /// What the steps of a blend show does not depend on whether the work that asks is canceled.
    #[test]
    fn the_steps_of_a_blend_are_looked_at_in_canceled_work() {
        let doc = document();
        let mut hidden = mark(black());
        hidden.visible = false;
        let token = CancelToken::new();
        token.cancel();
        for (name, key, ink) in [("a hidden black key", hidden, true), ("a white key", mark(white()), false)] {
            let art = blend(vec![key, mark(white())], BlendSpacing::Steps(1));
            assert_eq!(scope(&token, None, || has_ink(&doc, [&art], &mut |p| *p == white())), ink, "{name}");
        }
    }

    /// White symbols that nest count as ink once they hold more objects than are looked at. One that no instance
    /// changes is looked at once, also where it holds itself. The copy of one that an instance changes counts with its
    /// hidden objects.
    #[test]
    fn nested_white_symbols_are_looked_at_up_to_a_limit() {
        let mut doc = document();
        let nest = |doc: &mut Document, name: &str, inner: &str, stain: Paint| {
            let members = (0..30).map(|_| Arc::new(instance(inner, stain.clone()))).collect();
            doc.symbols.push(Symbol { name: name.into(), art: Arc::new(Node::group(NodeId(0), members)), dynamic: true });
        };
        for (name, inner) in [("30", "White"), ("900", "30"), ("27,000", "900")] {
            nest(&mut doc, name, inner, white());
        }
        for (name, inner) in [("Plain 30", "White"), ("Plain 900", "Plain 30"), ("Plain 27,000", "Plain 900"), ("Itself", "Itself")] {
            nest(&mut doc, name, inner, Paint::None);
        }
        // For 900, 1,862 objects are looked at and 1,830 are copied.
        for (name, ink) in [("900", false), ("27,000", true), ("Plain 27,000", false), ("Itself", false)] {
            assert_eq!(has_ink(&doc, [&instance(name, Paint::None)], &mut |p| *p == white()), ink, "{name}");
        }
        let mut hidden = mark(white());
        hidden.visible = false;
        let hidden = Arc::new(hidden);
        doc.symbols.push(Symbol { name: "Hidden".into(), art: Arc::new(Node::group(NodeId(0), vec![hidden; 10_000])), dynamic: true });
        for (name, stain, ink) in [("unchanged", Paint::None, false), ("changed", white(), true)] {
            assert_eq!(has_ink(&doc, [&instance("Hidden", stain)], &mut |p| *p == white()), ink, "{name}");
        }
    }
}
