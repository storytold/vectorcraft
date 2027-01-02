//! Whether the art of a brush paints anything besides white.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use craft_geom::Affine;
use vectorcraft_color::Paint;
use vectorcraft_doc::blend::any_blend_step_from_undrawn;
use vectorcraft_doc::cancel::{CancelToken, scope};
use vectorcraft_doc::{
    AppearanceItem, BlendSpacing, Document, Effect, InlinePlacement, Node, NodeKind, RepeatSpec, Symbol, TextObject, search_shown,
};
use vectorcraft_text::{FontDb, decorations, laid_out};

use crate::{frame_paint_items, instance_art, stain};

/// How many objects [`has_ink`] looks at and copies in all.
pub(crate) const MAX_OBJECTS: usize = 10_000;

#[cfg(test)]
thread_local! {
    /// How many copies of repeats [`Search::push_copies`] had placed.
    static PLACED_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether `art`, tiles or pieces of a brush that a stroke of `doc` draws with, paints anything but the whites that
/// `discards_white` accepts. The art of its symbols, inline graphics and patterns is looked at too, and type counts as
/// it is laid out. Gradients, color glyphs, images, placed files, copies in sampled colors and visible effects count as
/// ink, and a mesh does with a point in another color. A root of `art` is drawn when it is hidden.
///
/// The steps of a blend count as they are drawn at the size of `art`, and those in a symbol, an inline graphic or a repeat
/// at the size and angle that it has there: between a hidden or clear key and a white one, they can show ink that neither
/// key does.
///
/// Art counts as ink too when more than 10,000 objects would have to be looked at or copied. What is copied counts whole,
/// with its hidden objects, and the objects of the copy that show are looked at after that:
/// - A symbol, where an instance changes it or where it holds a blend with Specified Distance.
/// - The source of a repeat that holds such a blend, once for all of its copies of one size and angle. Each of its copies
///   counts as an object too.
/// - Each step that is looked at. Its blend counts once more, since all of it goes into making steps.
pub fn has_ink<'a>(doc: &Document, art: impl IntoIterator<Item = &'a Node>, discards_white: &mut dyn FnMut(&Paint) -> bool) -> bool {
    let spaced = SpacedBlends::of(doc);
    let mut search = Search { doc, discards_white, seen: HashSet::new(), left: MAX_OBJECTS, blends: Vec::new(), spaced };
    // Canceled work makes no steps, but the answer can be kept for later work, so it is found in a scope of its own.
    scope(&CancelToken::new(), None, || art.into_iter().any(|root| search.finds_ink(Arc::new(root.clone()))) || search.finds_ink_in_steps())
}

/// Finds blends with Specified Distance in art. Such a blend has more steps the larger it is drawn, and another number of
/// them at another angle.
pub(crate) struct SpacedBlends<'a> {
    doc: &'a Document,
    /// Whether each symbol asked about holds one, in its own art or in the symbols that this draws.
    symbols: HashMap<&'a str, bool>,
}

impl<'a> SpacedBlends<'a> {
    /// No symbol of `doc` is searched yet.
    pub(crate) fn of(doc: &'a Document) -> Self {
        Self { doc, symbols: HashMap::new() }
    }

    /// Whether `art` or a symbol that it draws holds one.
    pub(crate) fn are_in(&mut self, art: &Node) -> bool {
        let doc = self.doc;
        let mut drawn = Vec::new();
        holds_spaced_blend(art, &mut drawn) || drawn.into_iter().filter_map(|name| doc.symbol(name)).any(|symbol| self.are_in_symbol(symbol))
    }

    /// Whether `symbol` or a symbol that it draws holds one. The art of each symbol is searched once.
    fn are_in_symbol(&mut self, symbol: &'a Symbol) -> bool {
        let doc = self.doc;
        let known = |name: &'a str| self.symbols.get(name).copied();
        let own = |name: &'a str, drawn: &mut Vec<&'a str>| doc.symbol(name).is_some_and(|symbol| holds_spaced_blend(&symbol.art, drawn));
        let found = search_shown(symbol.name.as_str(), known, own);
        self.symbols.extend(found);
        self.symbols.get(symbol.name.as_str()) == Some(&true)
    }
}

/// Whether `art` itself holds a blend with Specified Distance. When it does not, the names of the symbols that it draws
/// are added to `drawn`.
fn holds_spaced_blend<'n>(art: &'n Node, drawn: &mut Vec<&'n str>) -> bool {
    let searched = art.try_walk(&mut |n| {
        match &n.kind {
            NodeKind::Blend { spec, .. } if matches!(spec.spacing, BlendSpacing::Distance(_)) => return ControlFlow::Break(()),
            NodeKind::SymbolInstance { symbol, .. } => drawn.push(symbol.as_str()),
            NodeKind::Text(text) => drawn.extend(text.runs.iter().filter_map(|run| Some(run.inline.as_ref()?.symbol.as_str()))),
            _ => {}
        }
        ControlFlow::Continue(())
    });
    searched.is_break()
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
    /// Tells which symbols and repeats have to be looked at where they are placed.
    spaced: SpacedBlends<'a>,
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

    /// Whether a step of the blends found so far paints ink, or one of the blends in these steps.
    fn finds_ink_in_steps(&mut self) -> bool {
        while let Some(blend) = self.blends.pop() {
            let NodeKind::Blend { children: keys, spec } = &blend.kind else { continue };
            if self.take(&blend).is_break() {
                return true;
            }
            let shows = |step: Node| self.take(&step).is_break() || self.finds_ink(Arc::new(step));
            if any_blend_step_from_undrawn(keys, spec, |_| true, |_| false, shows) {
                return true;
            }
        }
        false
    }

    /// Adds the members of `n`, which draws `drawn`, and the art it draws by name to `stack`. A symbol or pattern looked
    /// at before is left out, since one look at it is enough. But a symbol is copied where `n` changes it, or where it
    /// holds a blend whose steps go by its size there, and so is what a repeat with such a blend draws. Breaks when such
    /// a copy has more objects than are left.
    fn push_art(&mut self, n: &Arc<Node>, drawn: &Drawn<'_>, stack: &mut Vec<(Arc<Node>, bool)>) -> ControlFlow<()> {
        let doc = self.doc;
        match &n.kind {
            // A compound path paints its members with its own fills and strokes.
            NodeKind::Compound { .. } => {}
            NodeKind::Repeat(repeat) if self.spaced.are_in(n) => self.push_copies(repeat, stack)?,
            _ => stack.extend(n.children().into_iter().flatten().map(|c| (c.clone(), false))),
        }
        if matches!(n.kind, NodeKind::Blend { .. }) {
            self.blends.push(n.clone());
        }
        let patterns = drawn.paints.iter().filter_map(|&(paint, _)| match paint {
            Paint::Pattern { pattern, .. } => doc.pattern(pattern),
            _ => None,
        });
        for pattern in patterns {
            if self.seen.insert((true, pattern.name.clone())) {
                stack.extend(pattern.art.iter().map(|c| (c.clone(), false)));
            }
        }
        let instance = match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => Some((symbol.as_str(), Placing::Instance(*xf))),
            _ => None,
        };
        let changes = instance.is_some() && (!n.extras().symbol_overrides.is_empty() || n.extras().repeater_color.is_some() || stain(n).is_some());
        for (name, placing) in instance.into_iter().chain(drawn.graphics.iter().copied()) {
            let Some(symbol) = doc.symbol(name) else { continue };
            let spaced = self.spaced.are_in_symbol(symbol);
            if changes || spaced {
                // The copy has the hidden objects too, which are not looked at.
                self.take(&symbol.art)?;
                let art = if changes { instance_art(&symbol.art, n) } else { (*symbol.art).clone() };
                let art = if spaced { self.placed(name, art, placing) } else { Some(art) };
                let Some(art) = art else { return ControlFlow::Break(()) };
                stack.push((Arc::new(art), true));
            } else if self.seen.insert((false, name.to_owned())) {
                stack.push((symbol.art.clone(), true));
            }
        }
        ControlFlow::Continue(())
    }

    /// Adds what `repeat` draws to `stack` where its copies place it, once for all of them that have one size and angle.
    /// Breaks when it has more copies than objects are left, or these have more objects.
    fn push_copies(&mut self, repeat: &RepeatSpec, stack: &mut Vec<(Arc<Node>, bool)>) -> ControlFlow<()> {
        let sources = repeat.repeated();
        let mut looked_at = HashSet::new();
        // One copy more than objects are left tells that there are too many.
        let placed = repeat.first_transforms_by_source(Some(self.doc), self.left + 1);
        #[cfg(test)]
        PLACED_COPIES.set(PLACED_COPIES.get() + placed.len());
        for (xf, source) in placed {
            self.take_one()?;
            let [a, b, c, d, ..] = xf.as_coeffs();
            if !looked_at.insert(([a, b, c, d].map(f64::to_bits), source)) {
                continue;
            }
            for art in source.map_or(sources, |i| sources.get(i..=i).unwrap_or_default()) {
                self.take(art)?;
                let mut copy = (**art).clone();
                copy.transform(xf, false);
                stack.push((Arc::new(copy), false));
            }
        }
        ControlFlow::Continue(())
    }

    /// `art`, made of the symbol named `name`, where `placing` draws it. `None` when 9-slice guides can cut it into more
    /// objects than are left.
    fn placed(&self, name: &str, mut art: Node, placing: Placing) -> Option<Node> {
        match placing {
            Placing::Instance(xf) => self.doc.place_symbol_art_reserving(name, &art, xf, |most| most <= self.left as u64),
            Placing::Graphic(placement) => {
                placement.place(&mut art);
                Some(art)
            }
        }
    }

    /// Takes the objects of `art`, the hidden ones too, off those that are left. Breaks when it has more.
    fn take(&mut self, art: &Node) -> ControlFlow<()> {
        art.try_walk(&mut |_| self.take_one())
    }

    /// Takes one object off those that are left. Breaks when none is.
    fn take_one(&mut self) -> ControlFlow<()> {
        let Some(left) = self.left.checked_sub(1) else { return ControlFlow::Break(()) };
        self.left = left;
        ControlFlow::Continue(())
    }
}

/// Where the art of a symbol is drawn.
#[derive(Clone, Copy)]
enum Placing {
    /// Where an instance with this transform shows it, through the symbol's 9-slice guides when it has them.
    Instance(Affine),
    /// Where type shows it as an inline graphic.
    Graphic(InlinePlacement),
}

/// What a node draws itself, apart from its members, and the symbols that its type shows.
struct Drawn<'a> {
    /// The paints that show of its fills and strokes, of the frame of its type and of its characters, each with the
    /// effects of its fill or stroke.
    paints: Vec<(&'a Paint, &'a [Effect])>,
    /// The symbols of its inline graphics, and where it shows them.
    graphics: Vec<(&'a str, Placing)>,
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
        let graphics = layout.inlines.iter().filter_map(|g| {
            let name = t.runs.get(g.run)?.inline.as_ref()?.symbol.as_str();
            Some((name, Placing::Graphic(doc.inline_placement(name, t.xf * g.xf))))
        });
        self.graphics = graphics.collect();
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
    use craft_geom::{Point, Rect, Vec2, shapes};
    use serde_json::json;
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::repeater::BackdropMode;
    use vectorcraft_doc::text::{Bullet, ParaList};
    use vectorcraft_doc::{
        Appearance, BlendSpec, CharStyle, GradientMesh, InlineArt, MeshPoint, NodeId, PatternDef, RepeatKind, StrokeLayer, SymbolNineSlice, TextRun,
        TileType,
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

    /// Symbols, inline graphics and the copies of a repeat are placed before the blends in them make steps, so the steps of
    /// Specified Distance count at that size and angle.
    #[test]
    fn the_steps_of_a_blend_count_where_symbols_and_repeats_place_it() {
        let mut doc = document();
        // From a hidden black mark to a white one, `height` high and 10 pt beside it.
        let spaced = |height: f64, distance: f64| {
            let mut first = mark(black());
            first.visible = false;
            let look = Appearance::basic(white(), Paint::None, 0.0);
            let second = Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 0.0, 14.0, height)), look);
            blend(vec![first, second], BlendSpacing::Distance(distance))
        };
        let sized = |name: &str, size: f64, stain: Paint| {
            let mut n = instance(name, stain);
            n.transform(Affine::scale(size), false);
            n
        };
        for (name, art) in [("Blend", spaced(4.0, 10.0)), ("Guides", spaced(4.0, 10.0)), ("Half", sized("Blend", 0.5, Paint::None))] {
            doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: true });
        }
        doc.set_symbol_nine_slice("Guides", Some(SymbolNineSlice::default()));
        let graphic = |size: f64| type_of(TextRun::inline(InlineArt::new("Blend"), CharStyle { size, ..Default::default() }));
        // The edges of these keys are 18.9 pt apart, and 19.7 pt when they are turned by 45 degrees.
        let uneven = || vec![Arc::new(spaced(20.0, 13.0))];
        let repeat = |spec: RepeatSpec| Node::new(NodeId(0), NodeKind::Repeat(spec));
        for (name, art, ink) in [
            ("an instance", sized("Blend", 1.0, Paint::None), false),
            ("a larger instance", sized("Blend", 2.0, Paint::None), true),
            ("a larger instance made white", sized("Blend", 2.0, white()), false),
            ("an instance at 140%", sized("Blend", 1.4, Paint::None), false),
            ("an instance at 140%, 180% between 9-slice guides", sized("Guides", 1.4, Paint::None), true),
            ("an instance at 200% of one at 50%", sized("Half", 2.0, Paint::None), false),
            ("an instance at 400% of one at 50%", sized("Half", 4.0, Paint::None), true),
            ("an inline graphic", graphic(4.0), false),
            ("a larger inline graphic", graphic(8.0), true),
            ("a grid", repeat(RepeatSpec::grid(uneven(), 5.0, 5.0)), false),
            ("four copies around a point", repeat(RepeatSpec::radial(uneven(), 4, None)), false),
            ("eight copies around a point", repeat(RepeatSpec::radial(uneven(), 8, None)), true),
        ] {
            assert_eq!(has_ink(&doc, [&art], &mut |p| *p == white()), ink, "{name}");
        }
    }

    /// White blends count as ink once their steps are more objects than are looked at. A step is copied whole and then
    /// looked at, and the keys count with their hidden objects. So do the copies of a repeat with Specified Distance, but
    /// those of one size and angle are looked at once.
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
        // 9,801, 10,201 and 250,000 copies. No more of them are placed than objects are looked at.
        for (side, placed, ink) in [(99, 9_801, false), (101, 10_000, true), (500, 10_000, true)] {
            let (h_spacing, v_spacing, flip_rows, flip_cols) = (5.0, 5.0, false, false);
            let kind = RepeatKind::Grid { h_spacing, v_spacing, rows: side, cols: side, grid_type: TileType::Grid, flip_rows, flip_cols };
            let source = vec![Arc::new(blend(vec![mark(white()), mark(white())], BlendSpacing::Distance(10.0)))];
            let art = Node::new(NodeId(0), NodeKind::Repeat(RepeatSpec { kind, source }));
            PLACED_COPIES.set(0);
            assert_eq!(has_ink(&doc, [&art], &mut |p| *p == white()), ink, "a grid of {side} by {side}");
            assert_eq!(PLACED_COPIES.get(), placed, "the copies placed of a grid of {side} by {side}");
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
