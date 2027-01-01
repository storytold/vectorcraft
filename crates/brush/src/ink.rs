//! Whether the art of a brush paints anything besides white.

use std::collections::HashSet;
use std::ops::ControlFlow;
use std::sync::Arc;

use vectorcraft_color::Paint;
use vectorcraft_doc::{AppearanceItem, Document, Effect, Node, NodeKind, TextObject};
use vectorcraft_text::{FontDb, layout};

use crate::{frame_paint_items, instance_art, stain};

/// How many objects [`has_ink`] looks at, with those of the symbols it copies. Art of more objects counts as art with
/// ink.
const MAX_OBJECTS: usize = 10_000;

/// Whether `art`, tiles or pieces of a brush that a stroke of `doc` draws with, paints anything but the whites that
/// `discards_white` accepts. The art of its symbols, inline graphics and patterns is looked at too. Gradients, color
/// glyphs, images, placed files, copies in sampled colors and visible effects count as ink, and a mesh does with a
/// point in another color. So does art of more than 10,000 objects. A root of `art` is drawn when it is hidden.
pub fn has_ink<'a>(doc: &Document, art: impl IntoIterator<Item = &'a Node>, discards_white: &mut dyn FnMut(&Paint) -> bool) -> bool {
    let (mut seen, mut left) = (HashSet::new(), MAX_OBJECTS);
    art.into_iter().any(|root| {
        // What is left to look at, and whether it is drawn when it is hidden.
        let mut stack = vec![(Arc::new(root.clone()), true)];
        while let Some((n, forced)) = stack.pop() {
            if !(forced || n.visible) || n.opacity <= 0.0 {
                continue;
            }
            if left == 0 || paints_ink(&n, discards_white) {
                return true;
            }
            left -= 1;
            if push_art(doc, &n, &mut seen, &mut stack, &mut left).is_break() {
                return true;
            }
        }
        false
    })
}

/// The paints that `n` draws itself, apart from its members and the art it draws by name, each with the effects of its
/// fill or stroke: those of its own fills and strokes, of the frame of its type and of its characters.
fn drawn_paints(n: &Node) -> impl Iterator<Item = (&Paint, &[Effect])> {
    let drawn = |item: &&AppearanceItem| {
        item.visible() && item.opacity() > 0.0 && !item.paint().is_none() && !matches!(item, AppearanceItem::Stroke(s) if s.width <= 0.0)
    };
    // The fill of a symbol instance only changes its art.
    let items = if matches!(n.kind, NodeKind::SymbolInstance { .. }) { &[][..] } else { &n.appearance.items[..] };
    let rows = items.iter().chain(frame_paint_items(n)).filter(drawn).map(|item| (item.paint(), item.effects().as_slice()));
    let runs = match &n.kind {
        NodeKind::Text(t) => t.runs.as_slice(),
        _ => &[],
    };
    let characters = runs.iter().filter(|r| r.inline.is_none()).flat_map(|r| {
        let c = &r.style;
        let fill = (c.fill_opacity > 0.0 && !c.fill.is_none()).then_some(&c.fill);
        let stroke = (c.has_stroke() && c.stroke_opacity > 0.0).then_some(&c.stroke);
        fill.into_iter().chain(stroke).map(|paint| (paint, &[][..]))
    });
    rows.chain(characters)
}

/// Whether `n` paints such ink itself, apart from its members and the art it draws by name.
fn paints_ink(n: &Node, discards_white: &mut dyn FnMut(&Paint) -> bool) -> bool {
    let shown = |effects: &[Effect]| effects.iter().any(|e| e.visible);
    if shown(&n.appearance.effects) || drawn_paints(n).any(|(paint, effects)| shown(effects) || is_ink(paint, discards_white)) {
        return true;
    }
    match &n.kind {
        NodeKind::Text(t) => has_color_glyphs(t),
        NodeKind::Mesh(mesh) => mesh.points.iter().any(|p| is_ink(&p.paint(), discards_white)),
        NodeKind::Repeat(spec) => spec.samples_colors(),
        NodeKind::Path { .. } | NodeKind::SymbolInstance { .. } => false,
        _ => n.children().is_none(),
    }
}

/// Whether any characters of `t` are color glyphs, which have colors of their own.
fn has_color_glyphs(t: &TextObject) -> bool {
    t.runs.iter().any(|r| r.inline.is_none() && !r.text.is_empty())
        && layout(FontDb::global(), t).glyphs.iter().any(|g| g.image.is_some() || g.colour.is_some())
}

/// Whether `p` is a solid paint that `discards_white` does not accept, or a gradient: only a solid white knocks out. The
/// art of a pattern is looked at on its own ([`push_art`]).
fn is_ink(p: &Paint, discards_white: &mut dyn FnMut(&Paint) -> bool) -> bool {
    match p {
        Paint::None | Paint::Pattern { .. } => false,
        Paint::Solid { .. } => !discards_white(p),
        Paint::Gradient(_) => true,
    }
}

/// Adds the members of `n` and the art it draws by name to `stack`. A symbol or pattern in `seen` is left out, since
/// one look at it is enough, but for a symbol that `n` changes: the objects of its copy are taken off `left`. Breaks
/// when more of them than that are to be copied.
fn push_art(doc: &Document, n: &Node, seen: &mut HashSet<(bool, String)>, stack: &mut Vec<(Arc<Node>, bool)>, left: &mut usize) -> ControlFlow<()> {
    // A compound path paints its members with its own fills and strokes. The steps of a blend can show a hidden object.
    if !matches!(n.kind, NodeKind::Compound { .. }) {
        let steps = matches!(n.kind, NodeKind::Blend { .. });
        stack.extend(n.children().into_iter().flatten().map(|c| (c.clone(), steps)));
    }
    let instance = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => Some((false, symbol.as_str())),
        _ => None,
    };
    let changes = instance.is_some() && (!n.extras().symbol_overrides.is_empty() || n.extras().repeater_color.is_some() || stain(n).is_some());
    let runs = if let NodeKind::Text(t) = &n.kind { &t.runs[..] } else { &[][..] };
    let graphics = runs.iter().filter_map(|r| r.inline.as_ref()).map(|graphic| (false, graphic.symbol.as_str()));
    let patterns = drawn_paints(n).filter_map(|(paint, _)| match paint {
        Paint::Pattern { pattern, .. } => Some((true, pattern.as_str())),
        _ => None,
    });
    for (pattern, name) in instance.into_iter().chain(patterns).chain(graphics) {
        let symbol = if pattern { None } else { doc.symbol(name) };
        if let Some(symbol) = symbol.filter(|_| changes) {
            // The copy has the hidden objects too, which are not looked at.
            symbol.art.try_walk(&mut |_| {
                let Some(remaining) = left.checked_sub(1) else { return ControlFlow::Break(()) };
                *left = remaining;
                ControlFlow::Continue(())
            })?;
            stack.push((Arc::new(instance_art(&symbol.art, n)), true));
        } else if seen.insert((pattern, name.to_owned())) {
            let tile = if pattern { doc.pattern(name) } else { None };
            stack.extend(tile.into_iter().flat_map(|p| &p.art).map(|c| (c.clone(), false)));
            stack.extend(symbol.map(|symbol| (symbol.art.clone(), true)));
        }
    }
    ControlFlow::Continue(())
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Point, Rect, shapes};
    use serde_json::json;
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop};
    use vectorcraft_doc::{Appearance, CharStyle, InlineArt, NodeId, PatternDef, StrokeLayer, Symbol, TextRun};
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
        let graphic = |name: &str| type_of(TextRun::inline(InlineArt::new(name), CharStyle::default()));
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
            ("a white inline graphic", graphic("White"), false),
            ("a black inline graphic", graphic("Black"), true),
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
